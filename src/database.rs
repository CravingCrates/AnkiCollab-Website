use std::env;
use std::sync::Arc;
use std::time::Duration;

use bb8_postgres::bb8::{ErrorSink, Pool, PooledConnection};
use bb8_postgres::{tokio_postgres::NoTls, PostgresConnectionManager};

use crate::error::Error::{DatabaseConnection, Unauthorized};
use crate::{DeckHash, DeckId, Return, UserId};

use aws_sdk_s3::Client as S3Client;
use tera::Tera;

use crate::media_tokens::MediaTokenService;
use crate::pairing::CodeGuessTracker;
use crate::passkey::{ChallengeStore, PasskeyGuard};
use crate::stats_cache::StatsCache;
use crate::webhook_crypto::WebhookCipher;

use webauthn_rs::prelude::Webauthn;

#[derive(Debug)]
pub struct AppState {
    pub db_pool: Arc<Pool<PostgresConnectionManager<NoTls>>>,
    pub tera: Arc<Tera>,
    pub s3_client: S3Client,
    pub media_token_service: MediaTokenService,
    pub webauthn: Arc<Webauthn>,
    pub site_origin: String,
    pub passkey_challenges: Arc<ChallengeStore>,
    pub passkey_guard: Arc<PasskeyGuard>,
    pub pairing_attempts: Arc<CodeGuessTracker>,
    pub stats_cache: Arc<StatsCache>,
    pub webhook_cipher: Option<Arc<WebhookCipher>>,
    pub http_client: reqwest::Client,
    pub webhook_test_cooldown: Arc<crate::webhook_worker::WebhookTestCooldown>,
}

#[derive(Debug, Clone, Copy)]
struct TracingErrorSink;

impl ErrorSink<tokio_postgres::Error> for TracingErrorSink {
    fn sink(&self, error: tokio_postgres::Error) {
        tracing::warn!(error = %error, "Database pool connection error");
    }

    fn boxed_clone(&self) -> Box<dyn ErrorSink<tokio_postgres::Error>> {
        Box::new(*self)
    }
}

pub async fn establish_pool_connection() -> Result<
    Pool<PostgresConnectionManager<NoTls>>,
    Box<dyn std::error::Error + Send + Sync + 'static>,
> {
    let conn_manager = PostgresConnectionManager::new_from_stringlike(
        env::var("DATABASE_URL").expect("Expected DATABASE_URL to exist in the environment"),
        NoTls,
    )
    .unwrap();

    let pool = Pool::builder()
        .min_idle(Some(1))
        .max_size(12)
        .connection_timeout(Duration::from_secs(15))
        .error_sink(Box::new(TracingErrorSink))
        .build(conn_manager)
        .await?;
    Ok(pool)
}

pub async fn client(
    db_state: &AppState,
) -> Return<PooledConnection<'_, PostgresConnectionManager<NoTls>>> {
    match db_state.db_pool.get().await {
        Ok(pool) => Ok(pool),
        Err(err) => {
            let pool_state = db_state.db_pool.state();
            tracing::error!(
                error = %err,
                pool_connections = pool_state.connections,
                pool_idle = pool_state.idle_connections,
                "Failed to get database connection from pool"
            );
            Err(DatabaseConnection)
        }
    }
}

pub async fn owned_deck_id(
    db_state: &AppState,
    deck_hash: &DeckHash,
    user_id: UserId,
) -> Return<DeckId> {
    let owned_info = client(db_state)
        .await?
        .query(
            "Select id from decks where human_hash = $1 and owner = $2",
            &[&deck_hash, &user_id],
        )
        .await?;

    if owned_info.is_empty() {
        Err(Unauthorized)
    } else {
        Ok(owned_info[0].get(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracing_error_sink_clones_cleanly() {
        let sink = TracingErrorSink;
        let _cloned: Box<dyn ErrorSink<tokio_postgres::Error>> = sink.boxed_clone();
    }
}
