use std::{env, sync::Arc};

use aws_sdk_s3::Client as S3Client;
use sentry::integrations::tracing::BreadcrumbLayer;
use tera::Tera;
use tracing_subscriber::{
    filter::LevelFilter, layer::SubscriberExt, util::SubscriberInitExt, Layer,
};

use crate::database::{self, AppState};
use crate::stats_cache::StatsCache;
use crate::user::Auth;
use crate::webhook_crypto::WebhookCipher;
use crate::{media_tokens, pairing, passkey, webhook_worker};

fn build_tera() -> Tera {
    let mut tera = Tera::default();
    // Register filters that were moved from Tera core to tera-contrib in v2
    tera.register_filter("striptags", tera_contrib::regex::striptags);
    tera.register_filter("json_encode", tera_contrib::json::json_encode);
    match tera.load_from_glob("src/templates/**/*.html") {
        Ok(t) => t,
        Err(e) => {
            eprintln!("FATAL: Template parsing error(s): {e}");
            ::std::process::exit(1);
        }
    }

    tera.autoescape_on(vec![".html", ".sql", ".htm", ".xml"]);
    tera
}

async fn build_s3_client() -> S3Client {
    let s3_access_key_id = std::env::var("S3_ACCESS_KEY_ID").expect("S3_ACCESS_KEY_ID must be set");
    let s3_secret_access_key =
        std::env::var("S3_SECRET_ACCESS_KEY").expect("S3_SECRET_ACCESS_KEY must be set");
    let s3_domain = std::env::var("S3_DOMAIN").expect("S3_DOMAIN must be set");

    let credentials = aws_sdk_s3::config::Credentials::new(
        s3_access_key_id,
        s3_secret_access_key,
        None,
        None,
        "s3-credentials",
    );

    let region_provider =
        aws_config::meta::region::RegionProviderChain::default_provider().or_else("eu-central-1"); // Europe (Frankfurt)
    let s3_config = aws_config::from_env()
        .region(region_provider)
        .credentials_provider(aws_sdk_s3::config::SharedCredentialsProvider::new(
            credentials,
        ))
        .endpoint_url(&s3_domain)
        .load()
        .await;

    let s3_service_config = aws_sdk_s3::config::Builder::from(&s3_config)
        .force_path_style(true) // Contabo is <special>
        .build();

    S3Client::from_conf(s3_service_config)
}

pub(crate) async fn build_app_state() -> Arc<AppState> {
    let tera = build_tera();

    let pool = database::establish_pool_connection()
        .await
        .expect("Failed to establish database connection pool");

    let s3_client = build_s3_client().await;

    // Initialize media token service
    let media_token_secret =
        std::env::var("MEDIA_TOKEN_SECRET").expect("MEDIA_TOKEN_SECRET must be set");
    let media_token_service = media_tokens::MediaTokenService::new(
        media_token_secret.into_bytes(),
        std::time::Duration::from_mins(5), // 5 minutes
    )
    .expect("Failed to initialize media token service");

    // Fails the process rather than falling back to a default: an RP_ID/RP_ORIGIN
    // mismatch fails silently in the browser, so a misconfigured deployment must
    // not start. The resolved pair is logged once by webauthn_from_env.
    let (webauthn, site_origin) = passkey::webauthn_from_env();
    let webauthn = Arc::new(webauthn);

    // Per-address rate limiting for the unauthenticated passkey sign-in endpoints.
    let passkey_guard = Arc::new(passkey::PasskeyGuard::new());

    let webhook_cipher = WebhookCipher::from_env().map(Arc::new);
    let http_client = webhook_worker::build_http_client();
    let webhook_test_cooldown = Arc::new(webhook_worker::WebhookTestCooldown::new());

    Arc::new(database::AppState {
        db_pool: Arc::new(pool),
        tera: Arc::new(tera),
        s3_client,
        media_token_service,
        webauthn,
        site_origin,
        passkey_challenges: Arc::new(passkey::ChallengeStore::new()),
        passkey_guard,
        pairing_attempts: Arc::new(pairing::CodeGuessTracker::new()),
        stats_cache: Arc::new(StatsCache::new()),
        webhook_cipher,
        http_client,
        webhook_test_cooldown,
    })
}

pub(crate) fn init_tracing() {
    // Enable tracing.
    let env_filter = if cfg!(debug_assertions) {
        // Debug build
        tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
            format!(
                "{}=debug,tower_http=debug,axum=trace",
                env!("CARGO_CRATE_NAME")
            )
            .into()
        })
    } else {
        // Release build
        tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
            format!(
                "{}=info,tower_http=info,axum=info",
                env!("CARGO_CRATE_NAME")
            )
            .into()
        })
    };

    // Only capture breadcrumbs for context, not events.
    // Real errors are captured explicitly via sentry::capture_message in error.rs
    let sentry_layer = BreadcrumbLayer::new().with_filter(LevelFilter::WARN);

    tracing_subscriber::registry()
        .with(env_filter)
        .with(sentry_layer)
        .with(tracing_subscriber::fmt::layer().without_time())
        .init();
}

pub(crate) fn spawn_background_sweeps(state: &Arc<AppState>) {
    let challenge_store = state.passkey_challenges.clone();
    let passkey_guard = state.passkey_guard.clone();
    let pairing_attempts = state.pairing_attempts.clone();
    let stats_cache = state.stats_cache.clone();
    let webhook_test_cooldown = state.webhook_test_cooldown.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_mins(1));
        challenge_store.retain_recent();
        passkey_guard.sweep();
        pairing_attempts.retain_recent();
        stats_cache.prune_expired();
        webhook_test_cooldown.retain_recent();
        if !challenge_store.is_empty() {
            tracing::debug!(
                outstanding = challenge_store.len(),
                "pruned expired WebAuthn challenges"
            );
        }
    });
}

pub(crate) fn spawn_webhook_workers(state: &Arc<AppState>) {
    if state.webhook_cipher.is_none() {
        return;
    }

    let delivery_state = Arc::clone(state);
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(10));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            let _ = webhook_worker::process_pending_deliveries(&delivery_state).await;
        }
    });

    let digest_state = Arc::clone(state);
    tokio::spawn(async move {
        let start = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
        let mut ticker = tokio::time::interval_at(start, std::time::Duration::from_mins(15));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            let _ = webhook_worker::process_due_digests(&digest_state).await;
        }
    });

    let prune_state = Arc::clone(state);
    tokio::spawn(async move {
        let start = tokio::time::Instant::now() + std::time::Duration::from_hours(1);
        let mut ticker = tokio::time::interval_at(start, std::time::Duration::from_hours(24));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            webhook_worker::prune_old_deliveries(&prune_state).await;
        }
    });
}

pub(crate) async fn build_auth() -> Arc<Auth> {
    // Second db connection for the auth. idk.. should prolly use the pool for this too
    let (client, connection) = tokio_postgres::connect(
        &env::var("DATABASE_URL").expect("DATABASE_URL must be set"),
        tokio_postgres::NoTls,
    )
    .await
    .expect("Failed to connect to database");
    // Spawn connection handling
    tokio::spawn(async move {
        if let Err(e) = connection.await {
            tracing::error!(error = %e, "Database connection error");
        }
    });
    let db = Arc::new(client);
    // Create Auth instance
    let jwt_secret = env::var("JWT_SECRET").expect("JWT_SECRET must be set");
    Arc::new(Auth::new(
        db.clone(),
        jwt_secret,
        env::var("COOKIE_SECURE").unwrap_or("false".to_string()) == "true",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contribution_manager::{
        CommunityHealth, ContributorRationale, ContributorRow, ContributorSummary, Funnel,
        MilestoneSummary, RationaleRow, ReviewSpeed, SubdeckBacklogRow, SubscriberSummary,
        SuggestionActivityBucket, SuggestionRow, TeamRow, TimelineBucket, TurnaroundBucket,
    };
    use crate::structs::{
        DeckBaseStatsInfo, DeckStatsInfo, NoteStatsInfo, NotetypeStatsInfo, RetentionBucket,
        RetentionTrendPoint, TagStatsInfo,
    };

    #[test]
    fn statistics_and_contributions_templates_compile_and_render() {
        let tera = build_tera();

        let base = DeckBaseStatsInfo {
            note_count: 120,
            total_reviewed_notes: 300,
            coverage_pct: 40.0,
            lapses_avg: 1.8,
            reps_avg: 7.4,
            retention_avg: 84.5,
            contributor_count: 18,
            median_sample_size: 9.0,
            leech_count: 4,
            recently_revised_struggling: 2,
            trend_delta_30d: Some(1.6),
        };
        let decks = vec![
            DeckStatsInfo {
                hash: "abc".to_string(),
                path: "Med::Anatomy".to_string(),
                prefix_path: "Med::".to_string(),
                leaf_name: "Anatomy".to_string(),
                depth: 1,
                retention: Some(86.2),
                tracked_notes: 80,
                total_notes: 120,
                coverage_pct: 66.7,
                lapses_avg: Some(1.5),
                reps_avg: Some(6.8),
                leech_count: 2,
            },
            DeckStatsInfo {
                hash: "def".to_string(),
                path: "Med::Embryology".to_string(),
                prefix_path: "Med::".to_string(),
                leaf_name: "Embryology".to_string(),
                depth: 1,
                retention: None,
                tracked_notes: 0,
                total_notes: 50,
                coverage_pct: 0.0,
                lapses_avg: None,
                reps_avg: None,
                leech_count: 0,
            },
        ];
        let notes = vec![NoteStatsInfo {
            id: 42,
            fields: "<b>Front</b> question".to_string(),
            lapses: 4.5,
            reps: 14.0,
            retention: 62.5,
            sample_size: 8,
            retention_stddev: Some(14.2),
            subdeck_path: "Med::Anatomy".to_string(),
            subdeck_prefix: "Med::".to_string(),
            subdeck_leaf: "Anatomy".to_string(),
            has_pending_suggestion: true,
            last_updated: Some("2026-11-10".to_string()),
            days_since_update: Some(11),
            revised_recently: true,
            is_leech: true,
        }];
        let buckets = vec![RetentionBucket {
            label: "85–90%".to_string(),
            range_key: "85_90".to_string(),
            all_count: 50,
            confident_count: 35,
            tone: "success".to_string(),
        }];
        let trend = vec![
            RetentionTrendPoint {
                captured_on: "2026-10-20".to_string(),
                avg_retention: 82.9,
                avg_lapses: 2.0,
                tracked_notes: 100,
            },
            RetentionTrendPoint {
                captured_on: "2026-11-20".to_string(),
                avg_retention: 84.5,
                avg_lapses: 1.8,
                tracked_notes: 120,
            },
        ];
        let tags = vec![TagStatsInfo {
            tag: "Med::Anatomy::Thorax".to_string(),
            prefix: "Med::Anatomy::".to_string(),
            leaf: "Thorax".to_string(),
            note_count: 15,
            avg_retention: 74.2,
            avg_lapses: 2.4,
            avg_reps: 8.1,
            leech_count: 3,
        }];
        let notetypes = vec![
            NotetypeStatsInfo {
                name: "Cloze".to_string(),
                note_count: 90,
                avg_retention: 85.0,
                avg_lapses: 1.6,
                avg_reps: 7.0,
            },
            NotetypeStatsInfo {
                name: "Basic".to_string(),
                note_count: 30,
                avg_retention: 82.1,
                avg_lapses: 2.1,
                avg_reps: 8.0,
            },
        ];

        let mut stats_ctx = tera::Context::new();
        stats_ctx.insert("user", &serde_json::json!({ "username": "alice" }));
        stats_ctx.insert("deck_hash", "abc");
        stats_ctx.insert("deck_name", "Anatomy");
        stats_ctx.insert("stats_enabled", &true);
        stats_ctx.insert("active_tab", "statistics");
        stats_ctx.insert("base", &base);
        stats_ctx.insert("decks", &decks);
        stats_ctx.insert("notes", &notes);
        stats_ctx.insert("retention_buckets", &buckets);
        stats_ctx.insert("confident_bucket_total", &35_i64);
        stats_ctx.insert("retention_trend", &trend);
        stats_ctx.insert("tag_stats", &tags);
        stats_ctx.insert("notetype_stats", &notetypes);
        stats_ctx.insert("count_all", &1_usize);
        stats_ctx.insert("count_attention", &0_usize);
        stats_ctx.insert("count_confident", &1_usize);
        stats_ctx.insert("count_leech", &1_usize);
        stats_ctx.insert("count_revised", &1_usize);
        stats_ctx.insert("hist_labels", &vec!["85–90%"]);
        stats_ctx.insert("hist_all", &vec![50_i64]);
        stats_ctx.insert("hist_confident", &vec![35_i64]);
        stats_ctx.insert("trend_labels", &vec!["2026-10-20", "2026-11-20"]);
        stats_ctx.insert("trend_retention", &vec![82.9_f32, 84.5_f32]);
        stats_ctx.insert("trend_lapses", &vec![2.0_f32, 1.8_f32]);
        stats_ctx.insert("is_deferred", &false);

        let rendered_stats = tera.render("statistics.html", &stats_ctx).unwrap();
        assert!(rendered_stats.contains("Anatomy"));
        assert!(rendered_stats.contains("Cards Needing Attention"));
        assert!(!rendered_stats.contains("data-stats-deferred-url="));
        assert!(!rendered_stats.contains("style=\""));

        let rendered_partial = tera
            .render("partials/statistics_body.html", &stats_ctx)
            .unwrap();
        assert!(rendered_partial.contains("Cards Needing Attention"));
        assert!(rendered_partial.contains("di-deferred-section"));
        assert!(!rendered_partial.contains("style=\""));

        let mut partial_empty_ctx = stats_ctx.clone();
        let mut empty_base = base.clone();
        empty_base.note_count = 0;
        partial_empty_ctx.insert("base", &empty_base);
        let rendered_partial_empty = tera
            .render("partials/statistics_body.html", &partial_empty_ctx)
            .unwrap();
        assert!(rendered_partial_empty.contains("No review statistics yet"));
        assert!(!rendered_partial_empty.contains("style=\""));

        let mut deferred_ctx = tera::Context::new();
        deferred_ctx.insert("user", &serde_json::json!({ "username": "alice" }));
        deferred_ctx.insert("deck_hash", "abc");
        deferred_ctx.insert("deck_name", "Anatomy");
        deferred_ctx.insert("stats_enabled", &true);
        deferred_ctx.insert("active_tab", "statistics");
        deferred_ctx.insert("is_deferred", &true);
        deferred_ctx.insert("shell_note_count", &120_i32);
        deferred_ctx.insert("shell_retention_avg", &84.5_f32);
        let rendered_deferred = tera.render("statistics.html", &deferred_ctx).unwrap();
        assert!(rendered_deferred.contains(r#"data-stats-deferred-url="/Statistics/abc/sections""#));
        assert!(rendered_deferred.contains("84.5%"));
        assert!(rendered_deferred.contains("di-skeleton"));
        assert!(!rendered_deferred.contains("style=\""));

        let rendered_empty = tera.render("empty_stats.html", &stats_ctx).unwrap();
        assert!(rendered_empty.contains("No review statistics yet"));

        let mut contrib_ctx = tera::Context::new();
        contrib_ctx.insert("user", &serde_json::json!({ "username": "alice" }));
        contrib_ctx.insert("deck_hash", "abc");
        contrib_ctx.insert("deck_name", "Anatomy");
        contrib_ctx.insert("stats_enabled", &true);
        contrib_ctx.insert("active_tab", "contributions");
        contrib_ctx.insert("digest", &["Line 1", "Line 2", "Line 3"]);
        contrib_ctx.insert(
            "funnel",
            &Funnel {
                submitted: 20,
                accepted: 12,
                declined: 4,
                pending: 3,
                unrecorded: 1,
                acceptance_ratio: Some(0.75),
            },
        );
        contrib_ctx.insert(
            "speed",
            &ReviewSpeed {
                median_hours: Some(12.5),
                p90_hours: Some(54.0),
                pending: 3,
                oldest_pending_days: Some(4),
            },
        );
        contrib_ctx.insert(
            "team",
            &vec![TeamRow {
                name: Some("alice".to_string()),
                name_url: Some("alice".to_string()),
                reviewed: 16,
                reviewed_30d: 6,
                accepted: 12,
                declined: 4,
                edited: 2,
                share_pct: 100.0,
            }],
        );
        contrib_ctx.insert(
            "contributors",
            &vec![ContributorRow {
                username: "bob".to_string(),
                username_url: "bob".to_string(),
                submitted: 7,
                accepted: 5,
                declined: 1,
                pending: 1,
                last_contribution: Some("2026-11-18".to_string()),
            }],
        );
        contrib_ctx.insert("top_contributors", &Vec::<ContributorRow>::new());
        contrib_ctx.insert("distinct_contributors", &6_i64);
        contrib_ctx.insert("contributors_cap", &100_i64);
        contrib_ctx.insert("breakdown_visible", &true);
        contrib_ctx.insert("tracking_since", &Some("2026-10-01"));
        contrib_ctx.insert("activity_tracked", &true);
        contrib_ctx.insert(
            "timeline",
            &vec![TimelineBucket {
                label: "2026-11-20".to_string(),
                total: 240,
                active_30d: 180,
                active_90d: 210,
                new: 4,
                unsubscribed: 1,
                net: 3,
            }],
        );
        contrib_ctx.insert(
            "subscriber_summary",
            &SubscriberSummary {
                total: 240,
                net_30d: Some(18),
                active_30d: Some(180),
                active_90d: Some(210),
                stickiness_30d_pct: Some(75.0),
                stickiness_90d_pct: Some(87.5),
            },
        );
        contrib_ctx.insert(
            "rationales",
            &vec![RationaleRow {
                rationale: "Content error".to_string(),
                submitted: 10,
                accepted: 8,
                declined: 1,
                pending: 1,
                share_pct: 50.0,
                acceptance_ratio: Some(8.0 / 9.0),
            }],
        );
        contrib_ctx.insert(
            "turnaround_buckets",
            &vec![TurnaroundBucket {
                label: "< 24 hours".to_string(),
                count: 10,
                share_pct: 62.5,
                tone: "success".to_string(),
            }],
        );
        contrib_ctx.insert("turnaround_total", &16_i64);
        contrib_ctx.insert(
            "subdeck_backlog",
            &vec![SubdeckBacklogRow {
                path: "Med::Anatomy".to_string(),
                prefix: "Med::".to_string(),
                leaf: "Anatomy".to_string(),
                pending: 2,
                oldest_days: Some(4),
            }],
        );
        contrib_ctx.insert(
            "community_health",
            &CommunityHealth {
                active_contributors_30d: 4,
                returning_contributors: 3,
                notes_improved: 42,
            },
        );
        contrib_ctx.insert(
            "suggestion_timeline",
            &vec![SuggestionActivityBucket {
                label: "2026-11-20".to_string(),
                submitted: 5,
                accepted: 4,
                declined: 1,
            }],
        );
        contrib_ctx.insert("bucket", "daily");
        contrib_ctx.insert("active_filter", "all");
        contrib_ctx.insert("window_days", &365_i64);
        contrib_ctx.insert("chart_labels", &vec!["2026-11-20"]);
        contrib_ctx.insert("chart_total", &vec![240_i64]);
        contrib_ctx.insert("chart_active_30d", &vec![180_i64]);
        contrib_ctx.insert("chart_active_90d", &vec![210_i64]);
        contrib_ctx.insert("chart_new", &vec![4_i64]);
        contrib_ctx.insert("chart_unsubscribed", &vec![1_i64]);
        contrib_ctx.insert("sugg_labels", &vec!["2026-11-20"]);
        contrib_ctx.insert("sugg_submitted", &vec![5_i64]);
        contrib_ctx.insert("sugg_accepted", &vec![4_i64]);
        contrib_ctx.insert("sugg_declined", &vec![1_i64]);

        let rendered_contrib = tera.render("contributions.html", &contrib_ctx).unwrap();
        assert!(rendered_contrib.contains("Suggestion Activity"));
        assert!(!rendered_contrib.contains("style=\""));

        let mut drill_ctx = tera::Context::new();
        drill_ctx.insert("user", &serde_json::json!({ "username": "alice" }));
        drill_ctx.insert("deck_hash", "abc");
        drill_ctx.insert("deck_name", "Anatomy");
        drill_ctx.insert("username", "bob");
        drill_ctx.insert("username_url", "bob");
        drill_ctx.insert("state", "open");
        drill_ctx.insert(
            "summary",
            &ContributorSummary {
                submitted: 7,
                accepted: 5,
                declined: 1,
                pending: 1,
                acceptance_ratio: Some(5.0 / 6.0),
                first_contribution: Some("2026-09-01".to_string()),
                last_contribution: Some("2026-11-18".to_string()),
                milestone: MilestoneSummary {
                    current_name: Some("Regular Contributor"),
                    next_name: Some("Trusted Contributor"),
                    remaining_to_next: Some(5),
                    progress_pct: 0,
                },
                top_rationales: vec![ContributorRationale {
                    rationale: "Content error".to_string(),
                    count: 5,
                }],
            },
        );
        drill_ctx.insert(
            "suggestions",
            &vec![SuggestionRow {
                commit_id: 99,
                info: Some("Fix diagram".to_string()),
                submitted_at: "2026-11-18 14:20".to_string(),
                rationale: "Content error".to_string(),
                open: true,
                accepted: false,
                declined: false,
            }],
        );
        drill_ctx.insert("suggestions_truncated", &false);

        let rendered_drill = tera
            .render("contributions_contributor.html", &drill_ctx)
            .unwrap();
        assert!(rendered_drill.contains("Regular Contributor"));
        assert!(!rendered_drill.contains("style=\""));
    }

    #[test]
    fn webhooks_and_edit_deck_templates_compile_and_render() {
        use crate::webhook_manager::{WebhookView, MAX_WEBHOOKS_PER_DECK};

        let tera = build_tera();

        let mut empty_ctx = tera::Context::new();
        empty_ctx.insert("user", &serde_json::json!({ "username": "alice" }));
        empty_ctx.insert("hash", "alpha-beta-gamma");
        empty_ctx.insert("deck_name", "Anatomy");
        empty_ctx.insert("webhooks", &Vec::<WebhookView>::new());
        empty_ctx.insert("webhooks_configured", &false);
        empty_ctx.insert("max_webhooks", &MAX_WEBHOOKS_PER_DECK);

        let rendered_empty = tera.render("webhooks.html", &empty_ctx).unwrap();
        assert!(rendered_empty.contains("Discord Webhooks"));
        assert!(rendered_empty.contains("WEBHOOK_ENCRYPTION_KEY"));
        assert!(!rendered_empty.contains("style=\""));
        assert!(!rendered_empty.contains("rounded-pill"));
        assert!(!rendered_empty.contains("class=\"badge"));
        assert!(rendered_empty.contains("<dialog id=\"wh-create-dialog\""));
        assert!(rendered_empty.contains("<dialog id=\"wh-delete-dialog\""));
        assert!(rendered_empty.contains("id=\"wh-create-error\""));
        assert!(rendered_empty.contains("autocorrect=\"off\""));
        assert!(!rendered_empty.contains("fa-plus"));
        assert!(!rendered_empty.contains("role=\"dialog\""));
        assert!(!rendered_empty.contains("aria-modal"));

        let populated_webhooks = vec![
            WebhookView {
                id: 1,
                label: "Review Queue".to_string(),
                url_preview: "discord.com/api/webhooks/1234…/••••abcd".to_string(),
                enabled: true,
                on_suggestion_submitted: true,
                on_suggestion_approved: false,
                on_suggestion_denied: true,
                on_direct_push: false,
                on_changelog_published: true,
                on_maintainer_changed: false,
                on_subscriber_milestone: true,
                active_event_count: 4,
                digest_frequency: "weekly".to_string(),
                digest_hour_utc: 9,
                digest_day_of_week: 1,
                skip_empty_digest: true,
                consecutive_failures: 0,
                last_error: None,
                last_delivered_at: Some("2026-11-26 09:00 UTC".to_string()),
                disabled_reason: None,
                created_at: "2026-11-20 12:00 UTC".to_string(),
            },
            WebhookView {
                id: 2,
                label: String::new(),
                url_preview: "discord.com/api/webhooks/9999…/••••wxyz".to_string(),
                enabled: false,
                on_suggestion_submitted: false,
                on_suggestion_approved: false,
                on_suggestion_denied: false,
                on_direct_push: false,
                on_changelog_published: false,
                on_maintainer_changed: false,
                on_subscriber_milestone: false,
                active_event_count: 0,
                digest_frequency: "none".to_string(),
                digest_hour_utc: 9,
                digest_day_of_week: 1,
                skip_empty_digest: true,
                consecutive_failures: 1,
                last_error: Some("Discord returned HTTP 404".to_string()),
                last_delivered_at: None,
                disabled_reason: Some("Auto-disabled: Discord returned HTTP 404".to_string()),
                created_at: "2026-11-21 12:00 UTC".to_string(),
            },
        ];

        let mut pop_ctx = tera::Context::new();
        pop_ctx.insert("user", &serde_json::json!({ "username": "alice" }));
        pop_ctx.insert("hash", "alpha-beta-gamma");
        pop_ctx.insert("deck_name", "Anatomy");
        pop_ctx.insert("webhooks", &populated_webhooks);
        pop_ctx.insert("webhooks_configured", &true);
        pop_ctx.insert("max_webhooks", &MAX_WEBHOOKS_PER_DECK);

        let rendered_pop = tera.render("webhooks.html", &pop_ctx).unwrap();
        assert!(rendered_pop.contains("Review Queue"));
        assert!(rendered_pop.contains("4 events"));
        assert!(rendered_pop.contains("Auto-disabled: Discord returned HTTP 404"));
        assert!(rendered_pop.contains("<details class=\"wh-item\""));
        assert!(rendered_pop.contains("wh-switch-input"));
        assert!(rendered_pop.contains("wh-triggers-fieldset"));
        assert!(rendered_pop.contains("<legend class=\"visually-hidden\">"));
        assert!(rendered_pop.contains("aria-labelledby=\"wh-title-1\""));
        assert!(!rendered_pop.contains("style=\""));
        assert!(!rendered_pop.contains("rounded-pill"));
        assert!(!rendered_pop.contains("class=\"badge"));

        let mut edit_ctx = tera::Context::new();
        edit_ctx.insert("user", &serde_json::json!({ "username": "alice" }));
        edit_ctx.insert("hash", "alpha-beta-gamma");
        edit_ctx.insert("description", "");
        edit_ctx.insert("custom_css", "");
        edit_ctx.insert("private", &false);
        edit_ctx.insert("prevent_subdecks", &false);
        edit_ctx.insert("restrict_notetypes", &true);
        edit_ctx.insert("changelogs", &Vec::<crate::structs::ChangelogInfo>::new());
        edit_ctx.insert("base_links", &Vec::<crate::structs::BasicDeckInfo>::new());

        let rendered_edit = tera.render("edit_deck.html", &edit_ctx).unwrap();
        assert!(rendered_edit.contains("/Webhooks/alpha-beta-gamma"));
        assert!(rendered_edit.contains("Discord Webhooks"));
    }

    #[test]
    fn history_and_maintainer_activity_templates_compile_and_render() {
        use crate::contribution_manager::{
            MaintainerCommitActivity, MaintainerDenialReason, MaintainerSuggestionEdit,
            MaintainerSummary,
        };
        use crate::structs::{
            CommitAuditEntry, CommitHistoryEvent, CommitHistoryNote, CommitHistorySummary,
            NoteHistoryEvent, NoteHistoryGroup, SnapshotField,
        };

        let tera = build_tera();

        let mut maint_ctx = tera::Context::new();
        maint_ctx.insert("user", &serde_json::json!({ "username": "owner" }));
        maint_ctx.insert("deck_hash", "abc");
        maint_ctx.insert("deck_name", "Anatomy");
        maint_ctx.insert("stats_enabled", &true);
        maint_ctx.insert("active_tab", "contributions");
        maint_ctx.insert("maintainer_username", "alice");
        maint_ctx.insert("maintainer_username_url", "alice");
        maint_ctx.insert("filter", "all");
        maint_ctx.insert(
            "summary",
            &MaintainerSummary {
                reviewed: 10,
                reviewed_30d: 4,
                accepted: 7,
                declined: 3,
                declined_with_reason: 2,
                declined_silent: 1,
                edited: 2,
                acceptance_ratio: Some(0.7),
                first_action: Some("2026-10-08".to_string()),
                last_action: Some("2026-12-16".to_string()),
            },
        );
        maint_ctx.insert(
            "activity",
            &vec![MaintainerCommitActivity {
                commit_id: 42,
                author_username: "bob".to_string(),
                deck_name: "Upper Limb".to_string(),
                rationale: "Content error".to_string(),
                info: Some("Fix spelling".to_string()),
                submitted_at: "2026-12-15 10:00".to_string(),
                last_acted_at: "2026-12-16 11:00".to_string(),
                open: false,
                accepted: false,
                declined: true,
                edited: true,
                silent_denial: true,
                denial_reasons: vec![MaintainerDenialReason {
                    reason: "Internal note".to_string(),
                    silent: true,
                    created_at: "2026-12-16 11:00".to_string(),
                }],
                edits: vec![MaintainerSuggestionEdit {
                    note_id: 99,
                    event_type: "suggestion_field_edited".to_string(),
                    label: "Edited field suggestion".to_string(),
                    field_name: Some("Front".to_string()),
                    before_content: Some("<b>Old</b>".to_string()),
                    after_content: Some("<b>New</b>".to_string()),
                    diff_html: Some(
                        "<b><del data-diff>Old</del><ins data-diff>New</ins></b>".to_string(),
                    ),
                    created_at: "2026-12-16 10:55".to_string(),
                }],
                edits_truncated: true,
            }],
        );
        maint_ctx.insert("activity_truncated", &false);

        let rendered_maint = tera
            .render("contributions_maintainer.html", &maint_ctx)
            .unwrap();
        assert!(rendered_maint.contains("Private Audit Log"));
        assert!(rendered_maint.contains("Internal note"));
        assert!(rendered_maint.contains("View full commit history"));
        assert!(rendered_maint.contains("di-page-wide"));
        assert!(rendered_maint.contains("di-col-actions"));
        assert!(!rendered_maint.contains("style=\""));

        let mut ch_ctx = tera::Context::new();
        ch_ctx.insert("user", &serde_json::json!({ "username": "owner" }));
        ch_ctx.insert("commit_id", &42_i32);
        ch_ctx.insert("can_view_maintainer_audit", &true);
        ch_ctx.insert("events_truncated", &true);
        ch_ctx.insert(
            "summary",
            &CommitHistorySummary {
                commit_id: 42,
                deck_id: 1,
                deck_hash: "abc".to_string(),
                deck_name: "Anatomy".to_string(),
                author_username: "bob".to_string(),
                author_user_id: Some(2),
                rationale: "Content error".to_string(),
                commit_info: "Typo".to_string(),
                submitted_at: "2026-12-15 10:00".to_string(),
                is_pending: false,
            },
        );
        ch_ctx.insert(
            "audit_entries",
            &vec![CommitAuditEntry {
                id: 1,
                event_type: "commit_denied".to_string(),
                label: "Commit Declined".to_string(),
                tone: "denied".to_string(),
                actor_username: Some("alice".to_string()),
                actor_username_url: Some("alice".to_string()),
                reason: Some("Missing source".to_string()),
                silent: false,
                affected_notes: 1,
                created_at: "2026-12-16 11:00:00".to_string(),
            }],
        );
        ch_ctx.insert(
            "notes",
            &vec![CommitHistoryNote {
                note_id: 99,
                note_exists: true,
                min_version: 1,
                max_version: 2,
                event_types: vec!["field_updated".to_string()],
                events: vec![CommitHistoryEvent {
                    id: 10,
                    version: 2,
                    event_type: "field_updated".to_string(),
                    actor_username: Some("alice".to_string()),
                    actor_username_url: Some("alice".to_string()),
                    created_at: "2026-12-16 11:00:00".to_string(),
                    approved: Some(true),
                    old_value: None,
                    new_value: None,
                    old_human: Some("<b>Old</b>".to_string()),
                    new_human: Some("<b>New</b>".to_string()),
                    diff_html: Some(
                        "<b><del data-diff>Old</del><ins data-diff>New</ins></b>".to_string(),
                    ),
                    field_name: Some("Front".to_string()),
                    denial_reason: None,
                    denial_silent: false,
                    snapshot_field_count: None,
                    snapshot_tags: None,
                    snapshot_fields: None,
                }],
                field_added: 0,
                field_updated: 1,
                field_removed: 0,
                tag_added: 0,
                tag_removed: 0,
                suggestion_edited: 0,
                denied_count: 0,
                moved: false,
                deleted: false,
                denied: false,
            }],
        );
        let rendered_ch = tera.render("commit_history.html", &ch_ctx).unwrap();
        assert!(rendered_ch.contains("Commit Impact #42"));
        assert!(rendered_ch.contains("Missing source"));
        assert!(rendered_ch.contains("Showing the first 1,000 recorded events"));
        assert!(!rendered_ch.contains("style=\""));

        let mut nh_ctx = tera::Context::new();
        nh_ctx.insert("user", &serde_json::json!({ "username": "owner" }));
        nh_ctx.insert("note_id", &99_i64);
        nh_ctx.insert("deck_hash", "abc");
        nh_ctx.insert("is_maintainer", &true);
        nh_ctx.insert("actors", &vec!["alice".to_string()]);
        let nh_event = NoteHistoryEvent {
            id: 10,
            version: 1,
            event_type: "note_created".to_string(),
            actor_user_id: Some(1),
            actor_username: Some("alice".to_string()),
            actor_username_url: Some("alice".to_string()),
            commit_id: Some(42),
            approved: Some(true),
            old_value: None,
            new_value: None,
            created_at: "2026-12-16 11:00:00".to_string(),
            old_human: None,
            new_human: None,
            snapshot_field_count: Some(1),
            snapshot_tags: Some(vec!["anatomy".to_string()]),
            snapshot_fields: Some(vec![SnapshotField {
                name: Some("Front".to_string()),
                content_html: "<b>Hello</b>".to_string(),
            }]),
            diff_html: None,
            field_name: None,
            denial_reason: None,
            denial_silent: false,
        };
        nh_ctx.insert("events", &vec![nh_event.clone()]);
        nh_ctx.insert(
            "groups",
            &vec![NoteHistoryGroup {
                commit_id: Some(42),
                approved: true,
                denied: true,
                reviewer_username: Some("alice".to_string()),
                commit_author: Some("bob".to_string()),
                commit_rationale: Some("Content error".to_string()),
                denial_reason: Some("Part declined".to_string()),
                denial_silent: false,
                events: vec![nh_event],
            }],
        );
        let rendered_nh = tera.render("note_history.html", &nh_ctx).unwrap();
        assert!(rendered_nh.contains("Note History #99"));
        assert!(rendered_nh.contains("Partially Reviewed"));
        assert!(!rendered_nh.contains("style=\""));
    }

    #[test]
    fn history_templates_render_cleanly_with_none_optional_fields() {
        use crate::contribution_manager::{
            MaintainerCommitActivity, MaintainerSuggestionEdit, MaintainerSummary,
        };
        use crate::structs::{
            CommitAuditEntry, CommitHistoryEvent, CommitHistoryNote, CommitHistorySummary,
            NoteHistoryEvent, NoteHistoryGroup,
        };

        let tera = build_tera();

        // Maintainer activity with None acceptance_ratio, dates, info, field_name, before/after/diff
        let mut maint_ctx = tera::Context::new();
        maint_ctx.insert("user", &serde_json::json!({ "username": "owner" }));
        maint_ctx.insert("deck_hash", "abc");
        maint_ctx.insert("deck_name", "Anatomy");
        maint_ctx.insert("stats_enabled", &false);
        maint_ctx.insert("active_tab", "contributions");
        maint_ctx.insert("maintainer_username", "alice");
        maint_ctx.insert("maintainer_username_url", "alice");
        maint_ctx.insert("filter", "all");
        maint_ctx.insert("summary", &MaintainerSummary::default());
        maint_ctx.insert(
            "activity",
            &vec![MaintainerCommitActivity {
                commit_id: 7,
                author_username: "Anonymous".to_string(),
                deck_name: "Anatomy".to_string(),
                rationale: "Other".to_string(),
                info: None,
                submitted_at: String::new(),
                last_acted_at: "2026-12-17 10:00".to_string(),
                open: true,
                accepted: false,
                declined: false,
                edited: true,
                silent_denial: false,
                denial_reasons: vec![],
                edits: vec![
                    MaintainerSuggestionEdit {
                        note_id: 0,
                        event_type: "suggestion_field_added".to_string(),
                        label: "Added field suggestion".to_string(),
                        field_name: None,
                        before_content: None,
                        after_content: None,
                        diff_html: None,
                        created_at: "2026-12-17 10:00".to_string(),
                    },
                    MaintainerSuggestionEdit {
                        note_id: 5,
                        event_type: "suggestion_tag_added".to_string(),
                        label: "Added tag suggestion".to_string(),
                        field_name: None,
                        before_content: None,
                        after_content: None,
                        diff_html: None,
                        created_at: "2026-12-17 10:00".to_string(),
                    },
                ],
                edits_truncated: false,
            }],
        );
        maint_ctx.insert("activity_truncated", &false);
        let rendered_maint = tera
            .render("contributions_maintainer.html", &maint_ctx)
            .unwrap();
        assert!(rendered_maint.contains("Added field suggestion"));

        // Commit history with None diff_html, old_human, new_human, actor_username, snapshot_*
        let none_commit_event = |etype: &str| CommitHistoryEvent {
            id: 1,
            version: 1,
            event_type: etype.to_string(),
            actor_username: None,
            actor_username_url: None,
            created_at: "2026-12-17 10:00:00".to_string(),
            approved: None,
            old_value: Some(serde_json::json!({"had_current": true})),
            new_value: None,
            old_human: None,
            new_human: None,
            diff_html: None,
            field_name: None,
            denial_reason: None,
            denial_silent: false,
            snapshot_field_count: None,
            snapshot_tags: None,
            snapshot_fields: None,
        };
        let mut ch_ctx = tera::Context::new();
        ch_ctx.insert("user", &serde_json::json!({ "username": "viewer" }));
        ch_ctx.insert("commit_id", &7_i32);
        ch_ctx.insert("can_view_maintainer_audit", &false);
        ch_ctx.insert("events_truncated", &false);
        ch_ctx.insert(
            "summary",
            &CommitHistorySummary {
                commit_id: 7,
                deck_id: 1,
                deck_hash: "abc".to_string(),
                deck_name: "Anatomy".to_string(),
                author_username: "Anonymous".to_string(),
                author_user_id: None,
                rationale: "Other".to_string(),
                commit_info: String::new(),
                submitted_at: String::new(),
                is_pending: false,
            },
        );
        ch_ctx.insert("audit_entries", &Vec::<CommitAuditEntry>::new());
        ch_ctx.insert(
            "notes",
            &vec![CommitHistoryNote {
                note_id: 0,
                note_exists: false,
                min_version: 1,
                max_version: 1,
                event_types: vec![],
                events: vec![
                    none_commit_event("field_updated"),
                    none_commit_event("field_added"),
                    none_commit_event("field_removed"),
                    none_commit_event("field_change_denied"),
                    none_commit_event("tag_removed"),
                    none_commit_event("note_created"),
                    none_commit_event("note_denied"),
                ],
                field_added: 0,
                field_updated: 0,
                field_removed: 0,
                tag_added: 0,
                tag_removed: 0,
                suggestion_edited: 0,
                denied_count: 0,
                moved: false,
                deleted: false,
                denied: false,
            }],
        );
        let rendered_ch = tera.render("commit_history.html", &ch_ctx).unwrap();
        assert!(rendered_ch.contains("Commit Impact #7"));
        assert!(rendered_ch.contains("comparison-side previous"));
        assert!(rendered_ch.contains("comparison-side updated"));
        assert!(rendered_ch.contains(">Previous<"));
        assert!(rendered_ch.contains(">Suggested<"));
        assert!(!rendered_ch.contains("comparison-side current"));
        assert!(!rendered_ch.contains("comparison-side denied"));

        // Note history with None optional fields
        let none_note_event = |etype: &str| NoteHistoryEvent {
            id: 1,
            version: 1,
            event_type: etype.to_string(),
            actor_user_id: None,
            actor_username: None,
            actor_username_url: None,
            commit_id: Some(7),
            approved: None,
            old_value: Some(serde_json::json!({"had_current": true})),
            new_value: None,
            created_at: "2026-12-17 10:00:00".to_string(),
            old_human: None,
            new_human: None,
            snapshot_field_count: None,
            snapshot_tags: None,
            snapshot_fields: None,
            diff_html: None,
            field_name: None,
            denial_reason: None,
            denial_silent: false,
        };
        let events = vec![
            none_note_event("field_updated"),
            none_note_event("field_added"),
            none_note_event("field_removed"),
            none_note_event("field_change_denied"),
            none_note_event("tag_removed"),
            none_note_event("note_created"),
        ];
        let mut nh_ctx = tera::Context::new();
        nh_ctx.insert("user", &serde_json::json!({ "username": "viewer" }));
        nh_ctx.insert("note_id", &5_i64);
        nh_ctx.insert("deck_hash", "abc");
        nh_ctx.insert("is_maintainer", &false);
        nh_ctx.insert("actors", &Vec::<String>::new());
        nh_ctx.insert("events", &events);
        nh_ctx.insert(
            "groups",
            &vec![NoteHistoryGroup {
                commit_id: Some(7),
                approved: false,
                denied: false,
                reviewer_username: None,
                commit_author: None,
                commit_rationale: None,
                denial_reason: None,
                denial_silent: false,
                events,
            }],
        );
        let rendered_nh = tera.render("note_history.html", &nh_ctx).unwrap();
        assert!(rendered_nh.contains("Note History #5"));
        assert!(rendered_nh.contains(r#"data-event-actor="Anonymous""#));
        assert!(rendered_nh.contains("comparison-side previous"));
        assert!(rendered_nh.contains("comparison-side updated"));
        assert!(rendered_nh.contains(">Previous<"));
        assert!(rendered_nh.contains(">Suggested<"));
        assert!(!rendered_nh.contains("comparison-side current"));
        assert!(!rendered_nh.contains("comparison-side denied"));
    }
}
