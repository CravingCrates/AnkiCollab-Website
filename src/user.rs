use argon2::{
    password_hash::{phc::PasswordHash, PasswordHasher, PasswordVerifier},
    Argon2,
};

use axum::http::request::Parts;

use axum::extract::{FromRequestParts, OptionalFromRequestParts};
use axum_extra::extract::cookie::CookieJar;

use cookie::{Cookie as CookieBuilder, SameSite};
use hmac::{Hmac, KeyInit, Mac};
use jsonwebtoken::{decode, encode, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::net::IpAddr;
use std::sync::Arc;
use time::{Duration, OffsetDateTime};
use tokio_postgres::Client;

type HmacSha256 = Hmac<Sha256>;

use crate::error::AuthError;

const AUTH_COOKIE_NAME: &str = "__Host-ankicollabsession";
const COOKIE_MAX_AGE: i64 = 60 * 60 * 24 * 7; // 7 days in seconds

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct User {
    pub id: i32,
    pub username: String,
    pub is_admin: bool,
}

impl User {
    #[must_use]
    pub const fn id(&self) -> i32 {
        self.id
    }
    #[must_use]
    pub fn username(&self) -> String {
        self.username.clone()
    }
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Claims {
    sub: i32, // user id
    exp: i64, // expiration time
    iat: i64, // issued at
}

#[derive(Debug, Deserialize)]
pub struct Credentials {
    pub username: String,
    pub password: String,
    pub cookie: Option<String>,
    /// Where to go once signed in. Only the login form sends it, and it is never
    /// trusted as-is - the caller checks it is a same-site path first.
    #[serde(default)]
    pub next: Option<String>,
}
impl Clone for Credentials {
    fn clone(&self) -> Self {
        Self {
            username: self.username.clone(),
            password: self.password.clone(),
            cookie: self.cookie.clone(),
            next: self.next.clone(),
        }
    }
}

pub struct Auth {
    db: Arc<Client>,
    jwt_secret: String,
    cookie_secure: bool, // Should be true in production
}

impl Auth {
    #[must_use]
    pub const fn new(db: Arc<Client>, jwt_secret: String, cookie_secure: bool) -> Self {
        Self {
            db,
            jwt_secret,
            cookie_secure,
        }
    }

    pub async fn get_user_by_id(&self, user_id: i32) -> Result<User, AuthError> {
        if user_id == 0 {
            return Err(AuthError::InvalidCredentials);
        }

        let row = self
            .db
            .query_one(
                "SELECT id, username, is_admin
                 FROM users
                 WHERE id = $1 AND deleted_at IS NULL",
                &[&user_id],
            )
            .await?;
        Ok(User {
            id: row.get(0),
            username: row.get(1),
            is_admin: row.get(2),
        })
    }

    pub async fn signup(&self, creds: Credentials, ip: IpAddr) -> Result<User, AuthError> {
        // Normalize username to lowercase for case-insensitive comparison
        let normalized_username = creds.username.trim().to_lowercase();

        if normalized_username.is_empty() {
            return Err(AuthError::InvalidCredentials);
        }

        if !normalized_username
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
            || normalized_username.len() > 30
        {
            return Err(AuthError::InvalidCredentials);
        }

        // Check if username already exists (case insensitive)
        let exists = self
            .db
            .query_one(
                "SELECT EXISTS(SELECT 1 FROM users WHERE LOWER(username) = $1)",
                &[&normalized_username],
            )
            .await?
            .get::<_, bool>(0);

        if exists {
            return Err(AuthError::UsernameAlreadyExists);
        }

        // Validate password strength
        Self::validate_password(&creds.password)?;

        // Hash password off the async runtime worker thread
        let password_hash = hash_password_blocking(creds.password).await?;

        let row = self
            .db
            .query_one(
                "INSERT INTO users (username, password, signup_ip) 
         VALUES ($1, $2, $3::INET) 
         RETURNING id, username",
                &[&normalized_username, &password_hash, &ip],
            )
            .await?;

        Ok(User {
            id: row.get(0),
            username: row.get(1),
            is_admin: false,
        })
    }

    const fn validate_password(password: &str) -> Result<(), AuthError> {
        // Check password length
        if password.len() < 8 {
            return Err(AuthError::PasswordWeak);
        }

        // // Check password strength - we do that on the frontend so idc here
        // let password_regex = Regex::new(r"^(?=.*[a-z])(?=.*[A-Z])(?=.*\d).+$")
        //     .map_err(|_| AuthError::PasswordWeak)?;

        // if !password_regex.is_match(password) {
        //     return Err(AuthError::PasswordWeak);
        // }

        Ok(())
    }

    pub async fn login(&self, creds: Credentials, ip: IpAddr) -> Result<String, AuthError> {
        // Trimmed as well as lowercased, matching signup and the passkey path, so a
        // trailing space from a phone keyboard cannot fail an otherwise correct name.
        let normalized_username = creds.username.trim().to_lowercase();
        // Find user (exclude soft-deleted accounts)
        let row = self
            .db
            .query_opt(
                "SELECT id, password 
                 FROM users 
                 WHERE username = $1 AND deleted_at IS NULL",
                &[&normalized_username],
            )
            .await?
            .ok_or(AuthError::InvalidCredentials)?;

        let user_id: i32 = row.get(0);
        let password_hash: String = row.get(1);

        // Verify password off the async runtime worker thread
        verify_password_blocking(creds.password, password_hash).await?;

        self.complete_login(user_id, ip, creds.cookie.unwrap_or_default() == "on")
            .await
    }

    pub async fn complete_login(
        &self,
        user_id: i32,
        ip: IpAddr,
        persistent: bool,
    ) -> Result<String, AuthError> {
        let now = OffsetDateTime::now_utc();
        let claims = Claims {
            sub: user_id,
            iat: now.unix_timestamp(),
            exp: (now + Duration::days(7)).unix_timestamp(),
        };

        let token = encode(
            &Header::default(),
            &claims,
            &EncodingKey::from_secret(self.jwt_secret.as_bytes())?,
        )?;

        // Insert login log (best-effort)
        let _ = self
            .db
            .execute(
                "INSERT INTO login_logs (user_id, ip_address) VALUES ($1, $2::INET)",
                &[&user_id, &ip],
            )
            .await;

        let cookie = CookieBuilder::build((AUTH_COOKIE_NAME, token))
            .path("/")
            .secure(self.cookie_secure)
            .http_only(true)
            .same_site(SameSite::Lax);

        let cookie = if persistent {
            cookie.max_age(time::Duration::new(COOKIE_MAX_AGE, 0))
        } else {
            cookie
        };

        Ok(cookie.to_string())
    }

    #[must_use]
    pub fn logout(&self) -> String {
        // Create expired cookie to clear the session
        CookieBuilder::build((AUTH_COOKIE_NAME, ""))
            .expires(time::OffsetDateTime::now_utc() - time::Duration::days(1))
            .path("/")
            .secure(self.cookie_secure)
            .http_only(true)
            .same_site(SameSite::Lax)
            .to_string()
    }

    pub fn verify_token(&self, token: &str) -> Result<Claims, AuthError> {
        let token_data = decode::<Claims>(
            token,
            &DecodingKey::from_secret(self.jwt_secret.as_bytes())?,
            &Validation::default(),
        )?;

        Ok(token_data.claims)
    }
}

impl User {
    async fn extract_user<S>(parts: &mut Parts, state: &S) -> Result<Self, AuthError>
    where
        S: Send + Sync,
    {
        // Extract the cookies.
        let cookies = CookieJar::from_request_parts(parts, state)
            .await
            .map_err(|_| AuthError::InternalError)?;

        let auth_cookie = cookies
            .get(AUTH_COOKIE_NAME)
            .ok_or(AuthError::NotAuthenticated)?;

        // Retrieve the Auth extension.
        let auth = parts
            .extensions
            .get::<Arc<Auth>>()
            .ok_or(AuthError::InternalError)?;

        let user_id = auth
            .verify_token(auth_cookie.value())
            .map_err(|_| AuthError::InvalidToken)?
            .sub;

        // Retrieve the user from the database.
        auth.get_user_by_id(user_id)
            .await
            .map_err(|_| AuthError::UserNotFound)
    }
}

impl<S> FromRequestParts<S> for User
where
    S: Send + Sync,
{
    type Rejection = AuthError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        Self::extract_user(parts, state).await
    }
}

impl<S> OptionalFromRequestParts<S> for User
where
    S: Send + Sync,
{
    type Rejection = AuthError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &S,
    ) -> Result<Option<Self>, Self::Rejection> {
        match Self::extract_user(parts, state).await {
            Ok(user) => Ok(Some(user)),
            Err(_e) => Ok(None),
            //Err(e) => Err(e), we dont propagate the error here, we just return None if the user is not authenticated
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SessionAge(i64);

impl SessionAge {
    #[must_use]
    pub fn is_within(self, window: std::time::Duration) -> bool {
        u64::try_from(self.0).is_ok_and(|age| age <= window.as_secs())
    }
}

impl<S> FromRequestParts<S> for SessionAge
where
    S: Send + Sync,
{
    type Rejection = AuthError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let cookies = CookieJar::from_request_parts(parts, state)
            .await
            .map_err(|_| AuthError::InternalError)?;

        let auth_cookie = cookies
            .get(AUTH_COOKIE_NAME)
            .ok_or(AuthError::NotAuthenticated)?;

        let auth = parts
            .extensions
            .get::<Arc<Auth>>()
            .ok_or(AuthError::InternalError)?;

        let claims = auth
            .verify_token(auth_cookie.value())
            .map_err(|_| AuthError::InvalidToken)?;

        Ok(Self(
            OffsetDateTime::now_utc().unix_timestamp() - claims.iat,
        ))
    }
}

impl<S> OptionalFromRequestParts<S> for SessionAge
where
    S: Send + Sync,
{
    type Rejection = AuthError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &S,
    ) -> Result<Option<Self>, Self::Rejection> {
        // Same treatment as `User`: to a caller that is only deciding whether to ask for
        // a password, an unusable cookie is simply "no session".
        Ok(
            <Self as FromRequestParts<S>>::from_request_parts(parts, state)
                .await
                .ok(),
        )
    }
}

pub fn require_auth(user: Option<User>) -> Result<User, AuthError> {
    user.ok_or(AuthError::Redirect("/login".to_string()))
}

#[derive(Debug, Deserialize)]
pub struct ChangePasswordRequest {
    pub current_password: String,
    pub new_password: String,
    pub confirm_password: String,
}

impl Auth {
    pub async fn verify_password(&self, user_id: i32, password: &str) -> Result<(), AuthError> {
        let row = self
            .db
            .query_opt(
                "SELECT password FROM users WHERE id = $1 AND deleted_at IS NULL",
                &[&user_id],
            )
            .await?
            .ok_or(AuthError::UserNotFound)?;

        let password_hash: String = row.get(0);
        verify_password_blocking(password.to_owned(), password_hash).await
    }

    pub async fn change_password(
        &self,
        user_id: i32,
        current_password: &str,
        new_password: &str,
    ) -> Result<(), AuthError> {
        // Verify current password
        self.verify_password(user_id, current_password).await?;

        // Validate new password strength
        Self::validate_password(new_password)?;

        // Hash new password off the async runtime worker thread
        let new_password_hash = hash_password_blocking(new_password.to_owned()).await?;

        // Update password in database
        self.db
            .execute(
                "UPDATE users SET password = $1 WHERE id = $2",
                &[&new_password_hash, &user_id],
            )
            .await?;

        // Invalidate all auth tokens for third-party apps
        self.db
            .execute("DELETE FROM auth_tokens WHERE user_id = $1", &[&user_id])
            .await?;

        Ok(())
    }

    pub async fn soft_delete_account(&self, user_id: i32) -> Result<String, AuthError> {
        // Fetch username before we touch anything
        let row = self
            .db
            .query_opt("SELECT username FROM users WHERE id = $1", &[&user_id])
            .await?
            .ok_or(AuthError::UserNotFound)?;

        let username: String = row.get(0);

        // Invalidate the password so the account cannot be logged into anymore.
        // We also record the deletion timestamp for the background purge.
        self.db
            .execute(
                "UPDATE users SET password = '', deleted_at = NOW() WHERE id = $1",
                &[&user_id],
            )
            .await?;

        // Invalidate third-party auth tokens immediately
        let _ = self
            .db
            .execute("DELETE FROM auth_tokens WHERE user_id = $1", &[&user_id])
            .await;

        Ok(username)
    }
}

pub async fn purge_deleted_account_data<C: std::ops::Deref<Target = tokio_postgres::Client>>(
    db: &C,
    user_id: i32,
    username: &str,
) {
    // Calculate SHA256 hash of username (matching the user_hash format in note_stats)
    let mut hasher = Sha256::new();
    hasher.update(username.as_bytes());
    let user_hash = hex::encode(hasher.finalize());

    // Delete user's statistics by user_hash
    if let Err(e) = db
        .execute("DELETE FROM note_stats WHERE user_hash = $1", &[&user_hash])
        .await
    {
        tracing::error!(user_id, error = %e, "Failed to purge note_stats for deleted account");
    }

    // Delete user's subscriptions by user_hash
    if let Err(e) = db
        .execute(
            "DELETE FROM subscriptions WHERE user_hash = $1",
            &[&user_hash],
        )
        .await
    {
        tracing::error!(user_id, error = %e, "Failed to purge subscriptions for deleted account");
    }

    // Scrub deleted username from pending/historical webhook delivery payloads
    let normalized_username = username.trim().to_lowercase();
    if !normalized_username.is_empty() {
        if let Err(e) = db
            .execute(
                "UPDATE anki.webhook_deliveries
                 SET payload = (
                     SELECT COALESCE(
                         jsonb_object_agg(
                             kv.key,
                             CASE
                                 WHEN kv.key IN ('contributor', 'reviewer', 'author', 'actor', 'target')
                                      AND jsonb_typeof(kv.value) = 'string'
                                      AND LOWER(kv.value #>> '{}') = $1
                                 THEN to_jsonb('Anonymous'::text)
                                 ELSE kv.value
                             END
                         ),
                         '{}'::jsonb
                     )
                     FROM jsonb_each(payload) AS kv(key, value)
                 )
                 WHERE jsonb_typeof(payload) = 'object'
                   AND (
                       LOWER(payload->>'contributor') = $1
                       OR LOWER(payload->>'reviewer') = $1
                       OR LOWER(payload->>'author') = $1
                       OR LOWER(payload->>'actor') = $1
                       OR LOWER(payload->>'target') = $1
                   )",
                &[&normalized_username],
            )
            .await
        {
            let is_missing_table = e
                .code()
                .is_some_and(|code| *code == tokio_postgres::error::SqlState::UNDEFINED_TABLE);
            if !is_missing_table {
                tracing::error!(user_id, error = %e, "Failed to scrub webhook_deliveries for deleted account");
            }
        }
    }

    // Finally remove the user row (cascading deletes handle the rest)
    if let Err(e) = db
        .execute("DELETE FROM users WHERE id = $1", &[&user_id])
        .await
    {
        tracing::error!(user_id, error = %e, "Failed to delete user row for deleted account");
    }
}

/// Generates an HMAC token for a user ID so Discord never sees raw IDs
#[must_use]
pub fn hash_user_id(user_id: i32, secret_salt: &str) -> String {
    let mut mac =
        HmacSha256::new_from_slice(secret_salt.as_bytes()).expect("HMAC can take key of any size");
    mac.update(user_id.to_string().as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

pub async fn notify_offsite_deletion(webhook_url: &str, hashed_id: String) {
    let client = reqwest::Client::new();
    let payload = serde_json::json!({
        "content": format!("ACCOUNT_DELETED: `{}`", hashed_id)
    });

    if let Err(e) = client.post(webhook_url).json(&payload).send().await {
        eprintln!("Failed to send offsite deletion webhook: {e:?}");
    }
}

async fn hash_password_blocking(password: String) -> Result<String, AuthError> {
    tokio::task::spawn_blocking(move || {
        Argon2::default()
            .hash_password(password.as_bytes())
            .map(|h| h.to_string())
            .map_err(|e| AuthError::PasswordHash(e.to_string()))
    })
    .await
    .map_err(|_| AuthError::InternalError)?
}

async fn verify_password_blocking(
    password: String,
    password_hash: String,
) -> Result<(), AuthError> {
    tokio::task::spawn_blocking(move || {
        let parsed_hash = PasswordHash::new(&password_hash)
            .map_err(|e| AuthError::PasswordHash(e.to_string()))?;
        Argon2::default()
            .verify_password(password.as_bytes(), &parsed_hash)
            .map_err(|_| AuthError::InvalidCredentials)
    })
    .await
    .map_err(|_| AuthError::InternalError)?
}

#[cfg(test)]
mod tests {
    use super::{
        decode, encode, Claims, DecodingKey, EncodingKey, Header, OffsetDateTime, SessionAge,
        Validation,
    };
    use std::time::Duration;

    #[test]
    fn a_session_is_old_once_it_leaves_the_window() {
        let window = Duration::from_mins(10);

        assert!(SessionAge(0).is_within(window), "minted now is recent");
        assert!(
            SessionAge(600).is_within(window),
            "the boundary is inclusive"
        );
        assert!(
            !SessionAge(601).is_within(window),
            "past the window must not count as a fresh authentication"
        );
    }

    #[test]
    fn a_future_issue_time_is_never_recent() {
        // This server cannot mint one. Failing closed keeps a backwards clock
        // adjustment from waiving a step-up for every session at once.
        assert!(!SessionAge(-1).is_within(Duration::from_mins(10)));
    }

    #[test]
    fn jwt_claims_round_trip_with_integer_sub() {
        let secret = b"test-jwt-secret-with-sufficient-entropy";
        let now = OffsetDateTime::now_utc().unix_timestamp();
        let claims = Claims {
            sub: 42,
            iat: now,
            exp: now + 3600,
        };

        let encoding_key = EncodingKey::from_secret(secret).expect("non-empty secret");
        let decoding_key = DecodingKey::from_secret(secret).expect("non-empty secret");

        let token = encode(&Header::default(), &claims, &encoding_key).expect("encode succeeds");
        let decoded =
            decode::<Claims>(&token, &decoding_key, &Validation::default()).expect("decode passes");

        assert_eq!(decoded.claims.sub, claims.sub);
        assert_eq!(decoded.claims.iat, claims.iat);
        assert_eq!(decoded.claims.exp, claims.exp);
    }

    #[test]
    fn jwt_decode_rejects_wrong_secret() {
        let now = OffsetDateTime::now_utc().unix_timestamp();
        let claims = Claims {
            sub: 42,
            iat: now,
            exp: now + 3600,
        };

        let encoding_key = EncodingKey::from_secret(b"correct-secret").expect("non-empty secret");
        let wrong_key = DecodingKey::from_secret(b"wrong-secret").expect("non-empty secret");

        let token = encode(&Header::default(), &claims, &encoding_key).expect("encode succeeds");
        assert!(decode::<Claims>(&token, &wrong_key, &Validation::default()).is_err());
    }

    #[test]
    fn jwt_decode_rejects_expired_claims() {
        let secret = b"test-jwt-secret-with-sufficient-entropy";
        let now = OffsetDateTime::now_utc().unix_timestamp();
        let claims = Claims {
            sub: 42,
            iat: now - 240,
            exp: now - 120,
        };

        let encoding_key = EncodingKey::from_secret(secret).expect("non-empty secret");
        let decoding_key = DecodingKey::from_secret(secret).expect("non-empty secret");

        let token = encode(&Header::default(), &claims, &encoding_key).expect("encode succeeds");
        assert!(decode::<Claims>(&token, &decoding_key, &Validation::default()).is_err());
    }

    #[test]
    fn jwt_empty_secret_is_rejected() {
        assert!(EncodingKey::from_secret(b"").is_err());
        assert!(DecodingKey::from_secret(b"").is_err());
    }

    #[tokio::test]
    async fn password_hash_and_verify_blocking_round_trip() {
        let hash = super::hash_password_blocking("correct-horse-battery".to_string())
            .await
            .expect("hashing succeeds");
        assert!(
            super::verify_password_blocking("correct-horse-battery".to_string(), hash.clone())
                .await
                .is_ok()
        );
        assert!(matches!(
            super::verify_password_blocking("wrong-password".to_string(), hash).await,
            Err(super::AuthError::InvalidCredentials)
        ));
        assert!(matches!(
            super::verify_password_blocking("any".to_string(), "not-a-phc-hash".to_string()).await,
            Err(super::AuthError::PasswordHash(_))
        ));
    }
}
