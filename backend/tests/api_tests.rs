use actix_web::http::header;
use actix_web::test as actix_test;
use actix_web::{web, App};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::net::SocketAddr;
use uuid::Uuid;

// ── Helpers ────────────────────────────────────────────────────

const PEER: &str = "127.0.0.1:12345";
const REFRESH_COOKIE_NAME: &str = "cinetrack_refresh";

fn peer_addr() -> SocketAddr {
    PEER.parse().unwrap()
}

fn refresh_cookie_from_response<B>(resp: &actix_web::dev::ServiceResponse<B>) -> String {
    let cookie = resp
        .headers()
        .get_all(header::SET_COOKIE)
        .filter_map(|value| value.to_str().ok())
        .find(|value| value.starts_with(&format!("{REFRESH_COOKIE_NAME}=")))
        .expect("refresh cookie should be set");

    cookie
        .split(';')
        .next()
        .and_then(|pair| pair.strip_prefix(&format!("{REFRESH_COOKIE_NAME}=")))
        .expect("refresh cookie should include a value")
        .to_string()
}

/// Mint a password reset token the way `forgot_password` does, and hand back the
/// plaintext the email would have carried.
///
/// The stored form is a hash, so a test cannot read a real one back out. This
/// writes the same row through the same hashing the service uses.
async fn issue_reset_token(pool: &PgPool, user_id: Uuid) -> String {
    let token = cinetrack::utils::jwt::generate_refresh_token();
    let token_hash = cinetrack::utils::jwt::hash_refresh_token(&token);
    sqlx::query(
        r#"INSERT INTO password_reset_tokens (user_id, token_hash, expires_at)
        VALUES ($1, $2, NOW() + INTERVAL '1 hour')
        ON CONFLICT (user_id) DO UPDATE
        SET token_hash = EXCLUDED.token_hash,
            expires_at = EXCLUDED.expires_at,
            consumed_at = NULL,
            created_at = NOW()"#,
    )
    .bind(user_id)
    .bind(token_hash)
    .execute(pool)
    .await
    .unwrap();
    token
}

fn test_db_url() -> String {
    std::env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| "postgres://test_user:test_pass@127.0.0.1:55433/cinetrack_test".into())
}

async fn setup_pool() -> PgPool {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(5)
        .connect(&test_db_url())
        .await
        .expect("Failed to connect to test DB");

    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("Failed to run migrations");

    pool
}

fn test_config() -> cinetrack::config::Config {
    cinetrack::config::Config {
        database_url: test_db_url(),
        // This suite drives many requests in a row from one peer address; the
        // limiter itself is covered by its own unit tests.
        rate_limit_rps: 100,
        rate_limit_burst: 200,
        ..cinetrack::config::Config::for_test()
    }
}

fn create_app(
    pool: PgPool,
) -> App<
    impl actix_web::dev::ServiceFactory<
        actix_web::dev::ServiceRequest,
        Config = (),
        Response = actix_web::dev::ServiceResponse<impl actix_web::body::MessageBody>,
        Error = actix_web::Error,
        InitError = (),
    >,
> {
    create_app_with_config(pool, test_config())
}

fn create_app_with_config(
    pool: PgPool,
    config: cinetrack::config::Config,
) -> App<
    impl actix_web::dev::ServiceFactory<
        actix_web::dev::ServiceRequest,
        Config = (),
        Response = actix_web::dev::ServiceResponse<impl actix_web::body::MessageBody>,
        Error = actix_web::Error,
        InitError = (),
    >,
> {
    // Disabled outside production, so it never contacts the breach API in tests.
    let breach_checker = cinetrack::services::password_breach::BreachChecker::new(&config);
    create_app_with_breach_checker(pool, config, breach_checker)
}

fn create_app_with_breach_checker(
    pool: PgPool,
    config: cinetrack::config::Config,
    breach_checker: cinetrack::services::password_breach::BreachChecker,
) -> App<
    impl actix_web::dev::ServiceFactory<
        actix_web::dev::ServiceRequest,
        Config = (),
        Response = actix_web::dev::ServiceResponse<impl actix_web::body::MessageBody>,
        Error = actix_web::Error,
        InitError = (),
    >,
> {
    let tmdb_service = cinetrack::services::tmdb::TmdbService::new(&config);
    let email_service = cinetrack::services::email::EmailService::new(&config);

    // No rate limiter in tests — actix-governor needs real peer_addr from TCP.
    // request_id + metrics mirror the production middleware stack.
    App::new()
        .wrap(actix_web::middleware::from_fn(
            cinetrack::middleware::request_id::request_id,
        ))
        .wrap(cinetrack::metrics::build())
        .app_data(web::Data::new(pool))
        .app_data(web::Data::new(config))
        .app_data(web::Data::new(tmdb_service))
        .app_data(web::Data::new(email_service))
        .app_data(web::Data::new(breach_checker))
        .app_data(web::Data::new(
            None::<cinetrack::services::storage::StorageService>,
        ))
        .configure(cinetrack::routes::configure)
}

async fn clean_db(pool: &PgPool) {
    sqlx::query("TRUNCATE moderation_audit_log")
        .execute(pool)
        .await
        .ok();
    sqlx::query("DELETE FROM moderators")
        .execute(pool)
        .await
        .ok();
    sqlx::query("DELETE FROM user_reports")
        .execute(pool)
        .await
        .ok();
    sqlx::query("DELETE FROM direct_messages")
        .execute(pool)
        .await
        .ok();
    sqlx::query("DELETE FROM user_blocks")
        .execute(pool)
        .await
        .ok();
    sqlx::query("TRUNCATE catalog_external_ids_staging")
        .execute(pool)
        .await
        .ok();
    sqlx::query("DELETE FROM catalog_sync_state")
        .execute(pool)
        .await
        .ok();
    sqlx::query("DELETE FROM catalog_external_ids")
        .execute(pool)
        .await
        .ok();
    sqlx::query("DELETE FROM provider_response_cache")
        .execute(pool)
        .await
        .ok();
    sqlx::query("DELETE FROM notifications")
        .execute(pool)
        .await
        .ok();
    sqlx::query("DELETE FROM list_items")
        .execute(pool)
        .await
        .ok();
    sqlx::query("DELETE FROM lists").execute(pool).await.ok();
    sqlx::query("DELETE FROM follows").execute(pool).await.ok();
    sqlx::query("DELETE FROM watch_history")
        .execute(pool)
        .await
        .ok();
    sqlx::query("DELETE FROM user_media")
        .execute(pool)
        .await
        .ok();
    sqlx::query("DELETE FROM episodes").execute(pool).await.ok();
    sqlx::query("DELETE FROM seasons").execute(pool).await.ok();
    sqlx::query("DELETE FROM media").execute(pool).await.ok();
    sqlx::query("DELETE FROM password_reset_tokens")
        .execute(pool)
        .await
        .ok();
    sqlx::query("DELETE FROM email_verification_tokens")
        .execute(pool)
        .await
        .ok();
    sqlx::query("DELETE FROM two_factor_recovery_codes")
        .execute(pool)
        .await
        .ok();
    sqlx::query("DELETE FROM refresh_tokens")
        .execute(pool)
        .await
        .ok();
    sqlx::query("DELETE FROM access_token_revocations")
        .execute(pool)
        .await
        .ok();
    sqlx::query("DELETE FROM oauth_accounts")
        .execute(pool)
        .await
        .ok();
    sqlx::query("DELETE FROM users").execute(pool).await.ok();
}

#[actix_web::test]
#[ignore = "requires PostgreSQL"]
async fn security_artifact_retention_preserves_active_refresh_families() {
    let pool = setup_pool().await;
    clean_db(&pool).await;

    let user_id: Uuid = sqlx::query_scalar(
        "INSERT INTO users (username, email, password_hash, email_verified)
         VALUES ('retention_user', 'retention@mailbox.dev', 'unused', TRUE)
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();

    let inactive_family = Uuid::new_v4();
    let active_family = Uuid::new_v4();
    let recent_family = Uuid::new_v4();

    sqlx::query(
        r#"INSERT INTO refresh_tokens
            (user_id, token_hash, expires_at, consumed_at, family_id)
        VALUES
            ($1, 'retention-expired', NOW() - INTERVAL '1 hour', NULL, $2),
            ($1, 'retention-old-consumed', NOW() + INTERVAL '1 day',
                NOW() - INTERVAL '8 days', $2),
            ($1, 'retention-active-parent', NOW() + INTERVAL '1 day',
                NOW() - INTERVAL '8 days', $3),
            ($1, 'retention-active-child', NOW() + INTERVAL '1 day', NULL, $3),
            ($1, 'retention-recent-revoked', NOW() + INTERVAL '1 day', NULL, $4)"#,
    )
    .bind(user_id)
    .bind(inactive_family)
    .bind(active_family)
    .bind(recent_family)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE refresh_tokens
         SET revoked_at = NOW() - INTERVAL '1 day'
         WHERE token_hash = 'retention-recent-revoked'",
    )
    .execute(&pool)
    .await
    .unwrap();

    sqlx::query(
        r#"INSERT INTO password_reset_tokens
            (user_id, token_hash, expires_at, consumed_at)
        VALUES ($1, 'retention-reset', NOW() - INTERVAL '9 days', NULL)"#,
    )
    .bind(user_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO email_verification_tokens
            (user_id, token_hash, expires_at, consumed_at)
        VALUES ($1, 'retention-verification', NOW() + INTERVAL '1 day',
                NOW() - INTERVAL '8 days')"#,
    )
    .bind(user_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO email_change_tokens
            (user_id, new_email, token_hash, expires_at, consumed_at)
        VALUES ($1, 'new-retention@mailbox.dev', 'retention-email-change',
                NOW() - INTERVAL '1 day', NULL)"#,
    )
    .bind(user_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO security_activity (user_id, event_type, created_at)
        VALUES
            ($1, 'login_succeeded', NOW() - INTERVAL '91 days'),
            ($1, 'password_changed', NOW() - INTERVAL '89 days')"#,
    )
    .bind(user_id)
    .execute(&pool)
    .await
    .unwrap();

    let old_report_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO user_reports (
            subject_user_id, target_type, target_id, reason, content_snapshot,
            status, resolved_at, created_at, updated_at
        )
        VALUES (
            $1, 'user', $1, 'spam', '{}'::jsonb, 'dismissed',
            NOW() - INTERVAL '731 days',
            NOW() - INTERVAL '731 days',
            NOW() - INTERVAL '731 days'
        )
        RETURNING id"#,
    )
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO moderation_audit_log (
            report_id, actor_id, old_status, new_status, note, created_at
        )
        VALUES (
            $1, $2, 'open', 'dismissed', 'Old resolved case',
            NOW() - INTERVAL '731 days'
        )"#,
    )
    .bind(old_report_id)
    .bind(user_id)
    .execute(&pool)
    .await
    .unwrap();

    let summary = cinetrack::services::retention::prune_security_artifacts(&pool)
        .await
        .unwrap();

    assert_eq!(summary.refresh_tokens, 2);
    assert_eq!(summary.password_reset_tokens, 1);
    assert_eq!(summary.email_verification_tokens, 1);
    assert_eq!(summary.email_change_tokens, 0);
    assert_eq!(summary.security_activity, 1);
    assert_eq!(summary.moderation_audit, 1);
    assert_eq!(summary.resolved_reports, 1);

    let remaining: Vec<String> = sqlx::query_scalar(
        "SELECT token_hash FROM refresh_tokens WHERE user_id = $1 ORDER BY token_hash",
    )
    .bind(user_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        remaining,
        vec![
            "retention-active-child".to_string(),
            "retention-active-parent".to_string(),
            "retention-recent-revoked".to_string(),
        ]
    );

    let email_change_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM email_change_tokens WHERE user_id = $1")
            .bind(user_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(email_change_count, 1);
    let security_activity_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM security_activity WHERE user_id = $1")
            .bind(user_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(security_activity_count, 1);

    clean_db(&pool).await;
}

/// Register an unverified user and return (access_token, refresh_token, user_id).
async fn register_unverified_user(
    app: &impl actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse<impl actix_web::body::MessageBody>,
        Error = actix_web::Error,
    >,
    username: &str,
    email: &str,
    password: &str,
) -> (String, String, String) {
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/register")
        .peer_addr(peer_addr())
        .set_json(json!({
            "username": username,
            "email": email,
            "password": password,
            "accepted_terms": true,
            "confirmed_minimum_age": true
        }))
        .peer_addr(peer_addr())
        .to_request();

    let resp = actix_test::call_service(app, req).await;
    assert_eq!(resp.status(), 201, "Register failed for {username}");
    let refresh_token = refresh_cookie_from_response(&resp);

    let body: Value = actix_test::read_body_json(resp).await;
    assert!(body.get("refresh_token").is_none());
    (
        body["access_token"].as_str().unwrap().to_string(),
        refresh_token,
        body["user"]["id"].as_str().unwrap().to_string(),
    )
}

/// Most integration tests exercise post-onboarding features. Mark their users
/// verified explicitly while keeping registration itself production-identical.
async fn register_user(
    app: &impl actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse<impl actix_web::body::MessageBody>,
        Error = actix_web::Error,
    >,
    username: &str,
    email: &str,
    password: &str,
) -> (String, String, String) {
    let session = register_unverified_user(app, username, email, password).await;
    let pool = PgPool::connect(&test_db_url())
        .await
        .expect("connect to mark test user verified");
    sqlx::query("UPDATE users SET email_verified = TRUE, is_public = TRUE WHERE id = $1")
        .bind(Uuid::parse_str(&session.2).expect("registered user id"))
        .execute(&pool)
        .await
        .expect("mark test user verified");
    pool.close().await;
    session
}

/// Resolve the `refresh_tokens` row id behind a raw refresh token.
///
/// Tests that revoke a specific session need to name one deterministically.
/// Reading `/api/auth/sessions` and taking an element by index does not: the
/// ordering is by last use, and `current` is derived from the refresh cookie,
/// which these requests deliberately do not send.
async fn session_id_for_refresh_token(pool: &PgPool, refresh_token: &str) -> String {
    sqlx::query_scalar::<_, Uuid>("SELECT id FROM refresh_tokens WHERE token_hash = $1")
        .bind(cinetrack::utils::jwt::hash_refresh_token(refresh_token))
        .fetch_one(pool)
        .await
        .expect("a refresh token row for the given token")
        .to_string()
}

async fn login_user(
    app: &impl actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse<impl actix_web::body::MessageBody>,
        Error = actix_web::Error,
    >,
    email: &str,
    password: &str,
) -> (String, String) {
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/login")
        .peer_addr(peer_addr())
        .set_json(json!({
            "email": email,
            "password": password
        }))
        .peer_addr(peer_addr())
        .to_request();

    let resp = actix_test::call_service(app, req).await;
    assert_eq!(resp.status(), 200, "Login failed for {email}");
    let refresh_token = refresh_cookie_from_response(&resp);

    let body: Value = actix_test::read_body_json(resp).await;
    assert!(body.get("refresh_token").is_none());
    (
        body["access_token"].as_str().unwrap().to_string(),
        refresh_token,
    )
}

// ── Auth Tests ────────────────────────────────────────────────

#[actix_web::test]
#[ignore = "requires test DB: docker compose -f docker-compose.test.yml up -d"]
async fn test_register_success() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (token, refresh, user_id) =
        register_unverified_user(&app, "testuser", "test@mailbox.dev", "Pass1234").await;

    assert!(!token.is_empty());
    assert!(!refresh.is_empty());
    assert!(!user_id.is_empty());
    let is_public: bool = sqlx::query_scalar("SELECT is_public FROM users WHERE id = $1")
        .bind(Uuid::parse_str(&user_id).unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(!is_public, "new accounts must start private");
    let accepted: (Option<String>, Option<chrono::DateTime<chrono::Utc>>) =
        sqlx::query_as("SELECT terms_accepted_version, terms_accepted_at FROM users WHERE id = $1")
            .bind(Uuid::parse_str(&user_id).unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        accepted.0.as_deref(),
        Some(cinetrack::services::legal::CURRENT_TERMS_VERSION)
    );
    assert!(accepted.1.is_some());
    let acceptance_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM user_terms_acceptances WHERE user_id = $1")
            .bind(Uuid::parse_str(&user_id).unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(acceptance_count, 1);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_register_requires_explicit_terms_acceptance() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    for include_false_field in [false, true] {
        let mut payload = json!({
            "username": "termsrequired",
            "email": "termsrequired@mailbox.dev",
            "password": "Pass1234"
        });
        if include_false_field {
            payload["accepted_terms"] = json!(false);
        }
        let req = actix_test::TestRequest::post()
            .uri("/api/auth/register")
            .set_json(payload)
            .peer_addr(peer_addr())
            .to_request();
        assert_eq!(actix_test::call_service(&app, req).await.status(), 400);
    }

    let user_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(user_count, 0);
}

/// The age attestation is a separate gate from accepting the Terms: direct
/// messages and public profiles put this service above the GDPR Art. 8 consent
/// age, and Play Console asks for the same declaration. Omitting the field is
/// refused as firmly as answering it with `false`, so an outdated client cannot
/// create accounts that never made the statement.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_registration_requires_the_minimum_age_attestation() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    for age_field in [None, Some(json!(false))] {
        let mut payload = json!({
            "username": "toyoung",
            "email": "toyoung@mailbox.dev",
            "password": "Pass1234",
            "accepted_terms": true
        });
        if let Some(value) = age_field {
            payload["confirmed_minimum_age"] = value;
        }
        let req = actix_test::TestRequest::post()
            .uri("/api/auth/register")
            .set_json(payload)
            .peer_addr(peer_addr())
            .to_request();
        assert_eq!(actix_test::call_service(&app, req).await.status(), 400);
    }

    let user_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        user_count, 0,
        "an account was created without the attestation"
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn current_terms_gate_community_writes_until_acceptance() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (access_token, _, user_id) =
        register_unverified_user(&app, "legacyterms", "legacyterms@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();

    sqlx::query(
        "UPDATE users SET terms_accepted_version = NULL, terms_accepted_at = NULL WHERE id = $1",
    )
    .bind(user_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("DELETE FROM user_terms_acceptances WHERE user_id = $1")
        .bind(user_id)
        .execute(&pool)
        .await
        .unwrap();

    let req = actix_test::TestRequest::post()
        .uri("/api/lists")
        .insert_header(("Authorization", format!("Bearer {access_token}")))
        .set_json(json!({"name": "Blocked until acceptance"}))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 403);

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/terms")
        .insert_header(("Authorization", format!("Bearer {access_token}")))
        .set_json(json!({"accepted_terms": false}))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 400);

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/terms")
        .insert_header(("Authorization", format!("Bearer {access_token}")))
        .set_json(json!({"accepted_terms": true}))
        .peer_addr(peer_addr())
        .to_request();
    let response = actix_test::call_service(&app, req).await;
    assert_eq!(response.status(), 200);
    let body: Value = actix_test::read_body_json(response).await;
    assert_eq!(body["terms_acceptance_required"], false);
    assert_eq!(
        body["terms_accepted_version"],
        cinetrack::services::legal::CURRENT_TERMS_VERSION
    );

    let req = actix_test::TestRequest::post()
        .uri("/api/lists")
        .insert_header(("Authorization", format!("Bearer {access_token}")))
        .set_json(json!({"name": "Allowed after acceptance"}))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 201);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn blocking_severs_relationships_and_hides_both_users() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (blocker_token, _, blocker_id) =
        register_unverified_user(&app, "blocker", "blocker@mailbox.dev", "Pass1234").await;
    let (blocked_token, _, blocked_id) =
        register_unverified_user(&app, "blocked", "blocked@mailbox.dev", "Pass1234").await;
    let blocker_id = Uuid::parse_str(&blocker_id).unwrap();
    let blocked_id = Uuid::parse_str(&blocked_id).unwrap();

    sqlx::query("UPDATE users SET is_public = TRUE, email_verified = TRUE WHERE id = ANY($1)")
        .bind(vec![blocker_id, blocked_id])
        .execute(&pool)
        .await
        .unwrap();
    let list_id: Uuid = sqlx::query_scalar(
        "INSERT INTO lists (user_id, name, is_public)
         VALUES ($1, 'Public target list', TRUE)
         RETURNING id",
    )
    .bind(blocked_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let follow = actix_test::TestRequest::post()
        .uri("/api/users/blocked/follow")
        .insert_header(("Authorization", format!("Bearer {blocker_token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, follow).await.status(), 200);
    let notification_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM notifications WHERE user_id = $1 AND actor_id = $2",
    )
    .bind(blocked_id)
    .bind(blocker_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(notification_count, 1);

    // Blocking is a safety escape hatch and remains available even when an
    // account has not verified email or accepted the current terms.
    sqlx::query(
        "UPDATE users
         SET email_verified = FALSE, terms_accepted_version = NULL, terms_accepted_at = NULL
         WHERE id = $1",
    )
    .bind(blocker_id)
    .execute(&pool)
    .await
    .unwrap();

    let block = actix_test::TestRequest::post()
        .uri("/api/users/blocked/block")
        .insert_header(("Authorization", format!("Bearer {blocker_token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, block).await.status(), 201);

    let relationship_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM follows
         WHERE (follower_id = $1 AND following_id = $2)
            OR (follower_id = $2 AND following_id = $1)",
    )
    .bind(blocker_id)
    .bind(blocked_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(relationship_count, 0);
    let notification_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM notifications
         WHERE (user_id = $1 AND actor_id = $2)
            OR (user_id = $2 AND actor_id = $1)",
    )
    .bind(blocker_id)
    .bind(blocked_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(notification_count, 0);

    for (token, uri) in [
        (&blocker_token, "/api/users/blocked"),
        (&blocked_token, "/api/users/blocker"),
        (&blocker_token, "/api/users/blocked/activity"),
    ] {
        let request = actix_test::TestRequest::get()
            .uri(uri)
            .insert_header(("Authorization", format!("Bearer {token}")))
            .peer_addr(peer_addr())
            .to_request();
        assert_eq!(actix_test::call_service(&app, request).await.status(), 404);
    }

    let search = actix_test::TestRequest::get()
        .uri("/api/users/search?q=blocked")
        .insert_header(("Authorization", format!("Bearer {blocker_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let response = actix_test::call_service(&app, search).await;
    assert_eq!(response.status(), 200);
    let body: Value = actix_test::read_body_json(response).await;
    assert!(body["results"].as_array().unwrap().is_empty());

    let list = actix_test::TestRequest::get()
        .uri(&format!("/api/lists/{list_id}"))
        .insert_header(("Authorization", format!("Bearer {blocker_token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, list).await.status(), 404);

    let blocked_list = actix_test::TestRequest::get()
        .uri("/api/users/me/blocks")
        .insert_header(("Authorization", format!("Bearer {blocker_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let response = actix_test::call_service(&app, blocked_list).await;
    assert_eq!(response.status(), 200);
    assert_eq!(
        response
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store")
    );
    let body: Value = actix_test::read_body_json(response).await;
    assert_eq!(body[0]["id"], blocked_id.to_string());

    sqlx::query(
        "UPDATE users
         SET email_verified = TRUE, terms_accepted_version = $2, terms_accepted_at = NOW()
         WHERE id = $1",
    )
    .bind(blocker_id)
    .bind(cinetrack::services::legal::CURRENT_TERMS_VERSION)
    .execute(&pool)
    .await
    .unwrap();

    let follow = actix_test::TestRequest::post()
        .uri("/api/users/blocked/follow")
        .insert_header(("Authorization", format!("Bearer {blocker_token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, follow).await.status(), 404);

    let self_block = actix_test::TestRequest::post()
        .uri("/api/users/blocker/block")
        .insert_header(("Authorization", format!("Bearer {blocker_token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(
        actix_test::call_service(&app, self_block).await.status(),
        400
    );

    let unblock = actix_test::TestRequest::delete()
        .uri("/api/users/blocked/block")
        .insert_header(("Authorization", format!("Bearer {blocker_token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, unblock).await.status(), 200);
    let profile = actix_test::TestRequest::get()
        .uri("/api/users/blocked")
        .insert_header(("Authorization", format!("Bearer {blocker_token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, profile).await.status(), 200);

    // Database triggers preserve the invariant even outside the HTTP layer.
    sqlx::query(
        "INSERT INTO follows (follower_id, following_id, status)
         VALUES ($1, $2, 'accepted')",
    )
    .bind(blocker_id)
    .bind(blocked_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO notifications (user_id, actor_id, kind)
         VALUES ($1, $2, 'new_follower')",
    )
    .bind(blocked_id)
    .bind(blocker_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO user_blocks (blocker_id, blocked_id) VALUES ($1, $2)")
        .bind(blocker_id)
        .bind(blocked_id)
        .execute(&pool)
        .await
        .unwrap();
    let remaining: i64 = sqlx::query_scalar(
        "SELECT
            (SELECT COUNT(*) FROM follows WHERE follower_id = $1 AND following_id = $2)
            + (SELECT COUNT(*) FROM notifications WHERE user_id = $2 AND actor_id = $1)",
    )
    .bind(blocker_id)
    .bind(blocked_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(remaining, 0);

    let error = sqlx::query(
        "INSERT INTO follows (follower_id, following_id, status)
         VALUES ($1, $2, 'accepted')",
    )
    .bind(blocker_id)
    .bind(blocked_id)
    .execute(&pool)
    .await
    .unwrap_err();
    assert!(matches!(
        error,
        sqlx::Error::Database(ref database_error)
            if database_error.code().as_deref() == Some("23514")
    ));
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn reports_are_validated_deduplicated_and_snapshot_server_content() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    // Reporting needs a confirmed address; the subject's state is irrelevant.
    let (reporter_token, _, reporter_id) =
        register_user(&app, "reporter", "reporter@mailbox.dev", "Pass1234").await;
    let (_, _, subject_id) =
        register_unverified_user(&app, "subject", "subject@mailbox.dev", "Pass1234").await;
    let reporter_id = Uuid::parse_str(&reporter_id).unwrap();
    let subject_id = Uuid::parse_str(&subject_id).unwrap();
    let list_id: Uuid = sqlx::query_scalar(
        "INSERT INTO lists (user_id, name, description, is_public)
         VALUES ($1, 'Evidence list', 'Original description', FALSE)
         RETURNING id",
    )
    .bind(subject_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let user_report = actix_test::TestRequest::post()
        .uri("/api/reports")
        .insert_header(("Authorization", format!("Bearer {reporter_token}")))
        .set_json(json!({
            "target_type": "user",
            "target_id": subject_id,
            "reason": "harassment",
            "details": "  Repeated unwanted contact  "
        }))
        .peer_addr(peer_addr())
        .to_request();
    let response = actix_test::call_service(&app, user_report).await;
    assert_eq!(response.status(), 201);
    let first_report: Value = actix_test::read_body_json(response).await;
    assert_eq!(first_report["details"], "Repeated unwanted contact");
    assert!(first_report.get("content_snapshot").is_none());

    let duplicate = actix_test::TestRequest::post()
        .uri("/api/reports")
        .insert_header(("Authorization", format!("Bearer {reporter_token}")))
        .set_json(json!({
            "target_type": "user",
            "target_id": subject_id,
            "reason": "spam"
        }))
        .peer_addr(peer_addr())
        .to_request();
    let response = actix_test::call_service(&app, duplicate).await;
    assert_eq!(response.status(), 200);
    let duplicate_report: Value = actix_test::read_body_json(response).await;
    assert_eq!(duplicate_report["id"], first_report["id"]);
    assert_eq!(duplicate_report["reason"], "harassment");

    let self_report = actix_test::TestRequest::post()
        .uri("/api/reports")
        .insert_header(("Authorization", format!("Bearer {reporter_token}")))
        .set_json(json!({
            "target_type": "user",
            "target_id": reporter_id,
            "reason": "other"
        }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(
        actix_test::call_service(&app, self_report).await.status(),
        400
    );

    let private_list_report = actix_test::TestRequest::post()
        .uri("/api/reports")
        .insert_header(("Authorization", format!("Bearer {reporter_token}")))
        .set_json(json!({
            "target_type": "list",
            "target_id": list_id,
            "reason": "spam"
        }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(
        actix_test::call_service(&app, private_list_report)
            .await
            .status(),
        404
    );
    sqlx::query("UPDATE lists SET is_public = TRUE WHERE id = $1")
        .bind(list_id)
        .execute(&pool)
        .await
        .unwrap();

    let list_report = actix_test::TestRequest::post()
        .uri("/api/reports")
        .insert_header(("Authorization", format!("Bearer {reporter_token}")))
        .set_json(json!({
            "target_type": "list",
            "target_id": list_id,
            "reason": "spam"
        }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(
        actix_test::call_service(&app, list_report).await.status(),
        201
    );

    let invalid = actix_test::TestRequest::post()
        .uri("/api/reports")
        .insert_header(("Authorization", format!("Bearer {reporter_token}")))
        .set_json(json!({
            "target_type": "user",
            "target_id": subject_id,
            "reason": "instant_ban",
            "status": "actioned"
        }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, invalid).await.status(), 400);

    let reports = actix_test::TestRequest::get()
        .uri("/api/reports/me")
        .insert_header(("Authorization", format!("Bearer {reporter_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let response = actix_test::call_service(&app, reports).await;
    assert_eq!(response.status(), 200);
    assert_eq!(
        response
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store")
    );
    let body: Value = actix_test::read_body_json(response).await;
    assert_eq!(body.as_array().unwrap().len(), 2);

    let snapshots: Vec<(String, Value)> = sqlx::query_as(
        "SELECT target_type, content_snapshot FROM user_reports
         WHERE reporter_id = $1 ORDER BY created_at, id",
    )
    .bind(reporter_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    let user_snapshot = &snapshots
        .iter()
        .find(|(target_type, _)| target_type == "user")
        .unwrap()
        .1;
    let list_snapshot = &snapshots
        .iter()
        .find(|(target_type, _)| target_type == "list")
        .unwrap()
        .1;
    assert_eq!(user_snapshot["username"], "subject");
    assert_eq!(list_snapshot["name"], "Evidence list");
    assert_eq!(list_snapshot["description"], "Original description");

    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(subject_id)
        .execute(&pool)
        .await
        .unwrap();
    let preserved: (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COUNT(subject_user_id)
         FROM user_reports WHERE reporter_id = $1",
    )
    .bind(reporter_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(preserved, (2, 0));
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_moderator_cannot_close_a_report_about_themselves() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (moderator_token, _, moderator_id) =
        register_user(&app, "selfmod", "selfmod@mailbox.dev", "Pass1234").await;
    let (reporter_token, _, _) =
        register_user(&app, "selfreporter", "selfreporter@mailbox.dev", "Pass1234").await;
    let moderator_id = Uuid::parse_str(&moderator_id).unwrap();
    sqlx::query("UPDATE users SET totp_enabled = TRUE WHERE id = $1")
        .bind(moderator_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO moderators (user_id, granted_by) VALUES ($1, 'integration-test')")
        .bind(moderator_id)
        .execute(&pool)
        .await
        .unwrap();

    let req = actix_test::TestRequest::post()
        .uri("/api/reports")
        .insert_header(("Authorization", format!("Bearer {reporter_token}")))
        .set_json(json!({
            "target_type": "user",
            "target_id": moderator_id,
            "reason": "harassment",
            "details": "Reported by another member"
        }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 201);
    let body: Value = actix_test::read_body_json(resp).await;
    let report_id = body["id"].as_str().unwrap().to_string();

    let req = actix_test::TestRequest::patch()
        .uri(&format!("/api/moderation/reports/{report_id}"))
        .insert_header(("Authorization", format!("Bearer {moderator_token}")))
        .set_json(json!({"status": "dismissed", "note": "Nothing to see here"}))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 403);
    let status: String = sqlx::query_scalar("SELECT status FROM user_reports WHERE id = $1::uuid")
        .bind(&report_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        status, "open",
        "the report stays open for another moderator"
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn moderation_queue_requires_database_role_two_factor_and_append_only_audit() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (moderator_token, _, moderator_id) =
        register_user(&app, "safetymod", "safetymod@mailbox.dev", "Pass1234").await;
    let (reporter_token, _, reporter_id) = register_user(
        &app,
        "safetyreporter",
        "safetyreporter@mailbox.dev",
        "Pass1234",
    )
    .await;
    let (_, _, subject_id) = register_user(
        &app,
        "safetysubject",
        "safetysubject@mailbox.dev",
        "Pass1234",
    )
    .await;
    let moderator_id = Uuid::parse_str(&moderator_id).unwrap();
    let reporter_id = Uuid::parse_str(&reporter_id).unwrap();
    let subject_id = Uuid::parse_str(&subject_id).unwrap();

    sqlx::query("UPDATE users SET totp_enabled = TRUE WHERE id = $1")
        .bind(moderator_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO moderators (user_id, granted_by)
         VALUES ($1, 'integration-test')",
    )
    .bind(moderator_id)
    .execute(&pool)
    .await
    .unwrap();

    let report_request = actix_test::TestRequest::post()
        .uri("/api/reports")
        .insert_header(("Authorization", format!("Bearer {reporter_token}")))
        .set_json(json!({
            "target_type": "user",
            "target_id": subject_id,
            "reason": "child_safety",
            "details": "Evidence requiring urgent review"
        }))
        .peer_addr(peer_addr())
        .to_request();
    let response = actix_test::call_service(&app, report_request).await;
    assert_eq!(response.status(), 201);
    let report: Value = actix_test::read_body_json(response).await;
    let report_id = report["id"].as_str().unwrap();

    cinetrack::metrics::refresh_moderation_queue(&pool)
        .await
        .expect("moderation queue metrics query should execute");

    let non_moderator_status = actix_test::TestRequest::get()
        .uri("/api/moderation/me")
        .insert_header(("Authorization", format!("Bearer {reporter_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let response = actix_test::call_service(&app, non_moderator_status).await;
    assert_eq!(response.status(), 200);
    let body: Value = actix_test::read_body_json(response).await;
    assert_eq!(body["is_moderator"], false);

    let denied_queue = actix_test::TestRequest::get()
        .uri("/api/moderation/reports")
        .insert_header(("Authorization", format!("Bearer {reporter_token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(
        actix_test::call_service(&app, denied_queue).await.status(),
        403
    );

    let queue = actix_test::TestRequest::get()
        .uri("/api/moderation/reports?status=active&page=1&limit=25")
        .insert_header(("Authorization", format!("Bearer {moderator_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let response = actix_test::call_service(&app, queue).await;
    assert_eq!(response.status(), 200);
    assert_eq!(
        response
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store")
    );
    let body: Value = actix_test::read_body_json(response).await;
    assert_eq!(body["counts"]["open"], 1);
    assert_eq!(body["items"][0]["reporter_id"], reporter_id.to_string());
    assert_eq!(body["items"][0]["subject_username"], "safetysubject");
    assert_eq!(
        body["items"][0]["content_snapshot"]["username"],
        "safetysubject"
    );

    let missing_note = actix_test::TestRequest::patch()
        .uri(&format!("/api/moderation/reports/{report_id}"))
        .insert_header(("Authorization", format!("Bearer {moderator_token}")))
        .set_json(json!({"status": "reviewing", "note": " "}))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(
        actix_test::call_service(&app, missing_note).await.status(),
        400
    );

    let review = actix_test::TestRequest::patch()
        .uri(&format!("/api/moderation/reports/{report_id}"))
        .insert_header(("Authorization", format!("Bearer {moderator_token}")))
        .set_json(json!({
            "status": "reviewing",
            "note": "Claimed for urgent evidence review"
        }))
        .peer_addr(peer_addr())
        .to_request();
    let response = actix_test::call_service(&app, review).await;
    assert_eq!(response.status(), 200);
    let body: Value = actix_test::read_body_json(response).await;
    assert_eq!(body["status"], "reviewing");
    assert_eq!(body["moderator_username"], "safetymod");

    let dismiss = actix_test::TestRequest::patch()
        .uri(&format!("/api/moderation/reports/{report_id}"))
        .insert_header(("Authorization", format!("Bearer {moderator_token}")))
        .set_json(json!({
            "status": "dismissed",
            "note": "Evidence reviewed; no policy violation found"
        }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, dismiss).await.status(), 200);

    // An appeal reopens a decided report for a second look, which is what the
    // Community Guidelines commit to. It goes back to review rather than
    // straight to the opposite outcome.
    let reopen = actix_test::TestRequest::patch()
        .uri(&format!("/api/moderation/reports/{report_id}"))
        .insert_header(("Authorization", format!("Bearer {moderator_token}")))
        .set_json(json!({
            "status": "reviewing",
            "note": "Reopened after the reported member appealed"
        }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, reopen).await.status(), 200);

    // Flipping a decision directly to its opposite is still refused.
    let flip = actix_test::TestRequest::patch()
        .uri(&format!("/api/moderation/reports/{report_id}"))
        .insert_header(("Authorization", format!("Bearer {moderator_token}")))
        .set_json(json!({
            "status": "reviewing",
            "note": "No-op transition onto the current status"
        }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, flip).await.status(), 409);

    // Reopening adds to the record instead of rewriting it: the dismissal and
    // the reopening both survive, so an appeal can be reconstructed.
    let audit_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM moderation_audit_log WHERE report_id = $1")
            .bind(Uuid::parse_str(report_id).unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(audit_count, 3);
    assert!(
        sqlx::query("UPDATE moderation_audit_log SET note = 'tampered' WHERE report_id = $1",)
            .bind(Uuid::parse_str(report_id).unwrap())
            .execute(&pool)
            .await
            .is_err()
    );

    sqlx::query("UPDATE users SET totp_enabled = FALSE WHERE id = $1")
        .bind(moderator_id)
        .execute(&pool)
        .await
        .unwrap();
    let disabled_status = actix_test::TestRequest::get()
        .uri("/api/moderation/me")
        .insert_header(("Authorization", format!("Bearer {moderator_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let response = actix_test::call_service(&app, disabled_status).await;
    let body: Value = actix_test::read_body_json(response).await;
    assert_eq!(body["is_moderator"], false);

    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(moderator_id)
        .execute(&pool)
        .await
        .expect("account deletion must detach, not rewrite, moderator audit identity");
    let detached_actor_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM moderation_audit_log
         WHERE report_id = $1 AND actor_id IS NULL",
    )
    .bind(Uuid::parse_str(report_id).unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(detached_actor_count, 3);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn report_submission_has_a_database_backed_daily_limit() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (reporter_token, _, reporter_id) =
        register_user(&app, "ratereporter", "ratereporter@mailbox.dev", "Pass1234").await;
    let (_, _, subject_id) =
        register_unverified_user(&app, "ratesubject", "ratesubject@mailbox.dev", "Pass1234").await;
    let reporter_id = Uuid::parse_str(&reporter_id).unwrap();
    let subject_id = Uuid::parse_str(&subject_id).unwrap();

    sqlx::query(
        r#"INSERT INTO user_reports (
            reporter_id, subject_user_id, target_type, target_id,
            reason, content_snapshot
        )
        SELECT $1, $2, 'user', gen_random_uuid(), 'spam', '{}'::jsonb
        FROM generate_series(1, $3)"#,
    )
    .bind(reporter_id)
    .bind(subject_id)
    .bind(cinetrack::services::community_safety::MAX_REPORTS_PER_24_HOURS)
    .execute(&pool)
    .await
    .unwrap();

    let report = actix_test::TestRequest::post()
        .uri("/api/reports")
        .insert_header(("Authorization", format!("Bearer {reporter_token}")))
        .set_json(json!({
            "target_type": "user",
            "target_id": subject_id,
            "reason": "spam"
        }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, report).await.status(), 429);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_mobile_auth_returns_rotating_tokens_without_cookies() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/mobile/register")
        .insert_header((header::USER_AGENT, "VazuteMobile/1.0 (integration test)"))
        .set_json(json!({
            "username": "mobileauth",
            "email": "mobileauth@mailbox.dev",
            "password": "Pass1234",
            "accepted_terms": true,
            "confirmed_minimum_age": true
        }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 201);
    assert_eq!(
        resp.headers()
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store")
    );
    assert!(resp.headers().get_all(header::SET_COOKIE).next().is_none());
    let registered: Value = actix_test::read_body_json(resp).await;
    let first_refresh = registered["refresh_token"].as_str().unwrap().to_string();
    assert_eq!(first_refresh.len(), 128);
    assert!(!registered["access_token"].as_str().unwrap().is_empty());

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/mobile/logout")
        .set_json(json!({ "refresh_token": first_refresh }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/mobile/login")
        .set_json(json!({
            "email": "mobileauth@mailbox.dev",
            "password": "Pass1234"
        }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    assert!(resp.headers().get_all(header::SET_COOKIE).next().is_none());
    let logged_in: Value = actix_test::read_body_json(resp).await;
    let second_refresh = logged_in["refresh_token"].as_str().unwrap().to_string();

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/mobile/refresh")
        .set_json(json!({ "refresh_token": second_refresh }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    assert!(resp.headers().get_all(header::SET_COOKIE).next().is_none());
    let refreshed: Value = actix_test::read_body_json(resp).await;
    let final_refresh = refreshed["refresh_token"].as_str().unwrap().to_string();
    let access_token = refreshed["access_token"].as_str().unwrap();
    assert_ne!(final_refresh, second_refresh);

    let req = actix_test::TestRequest::get()
        .uri("/api/auth/me")
        .insert_header(("Authorization", format!("Bearer {access_token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/mobile/logout")
        .set_json(json!({ "refresh_token": &final_refresh }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/mobile/refresh")
        .set_json(json!({ "refresh_token": final_refresh }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 401);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_mobile_logout_revokes_a_token_rotated_during_logout() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/mobile/register")
        .set_json(json!({
            "username": "logoutrotation",
            "email": "logoutrotation@mailbox.dev",
            "password": "Pass1234",
            "accepted_terms": true,
            "confirmed_minimum_age": true
        }))
        .peer_addr(peer_addr())
        .to_request();
    let registered: Value = actix_test::call_and_read_body_json(&app, req).await;
    let original_refresh = registered["refresh_token"].as_str().unwrap().to_string();

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/mobile/refresh")
        .set_json(json!({ "refresh_token": &original_refresh }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let refreshed: Value = actix_test::read_body_json(resp).await;
    let rotated_refresh = refreshed["refresh_token"].as_str().unwrap().to_string();

    // A client that started logout before the refresh response arrived only
    // knows the consumed token. Revoking its family must also revoke the child.
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/mobile/logout")
        .set_json(json!({ "refresh_token": original_refresh }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/mobile/refresh")
        .set_json(json!({ "refresh_token": rotated_refresh }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 401);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_mobile_session_list_identifies_current_refresh_token() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/mobile/register")
        .insert_header((header::USER_AGENT, "VazuteMobile/first"))
        .set_json(json!({
            "username": "mobilesessions",
            "email": "mobilesessions@mailbox.dev",
            "password": "Pass1234",
            "accepted_terms": true,
            "confirmed_minimum_age": true
        }))
        .peer_addr(peer_addr())
        .to_request();
    let registered: Value =
        actix_test::read_body_json(actix_test::call_service(&app, req).await).await;
    let first_refresh = registered["refresh_token"].as_str().unwrap();

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/mobile/login")
        .insert_header((header::USER_AGENT, "VazuteMobile/current"))
        .set_json(json!({
            "email": "mobilesessions@mailbox.dev",
            "password": "Pass1234"
        }))
        .peer_addr(peer_addr())
        .to_request();
    let logged_in: Value =
        actix_test::read_body_json(actix_test::call_service(&app, req).await).await;
    let current_refresh = logged_in["refresh_token"].as_str().unwrap();

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/mobile/sessions")
        .set_json(json!({ "refresh_token": current_refresh }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    assert_eq!(
        resp.headers()
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store")
    );
    let sessions: Value = actix_test::read_body_json(resp).await;
    let sessions = sessions.as_array().unwrap();
    assert_eq!(sessions.len(), 2);
    let current = sessions
        .iter()
        .find(|session| session["current"] == true)
        .expect("one mobile session should be current");
    assert_eq!(current["user_agent"], "VazuteMobile/current");
    assert_eq!(
        sessions
            .iter()
            .filter(|session| session["current"] == true)
            .count(),
        1
    );

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/mobile/sessions")
        .set_json(json!({ "refresh_token": first_refresh }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/mobile/sessions")
        .set_json(json!({ "refresh_token": "a".repeat(128) }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 401);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_register_duplicate_email() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    register_user(&app, "user1", "dup@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/register")
        .set_json(json!({
            "username": "user2",
            "email": "dup@mailbox.dev",
            "password": "Pass1234",
            "accepted_terms": true,
            "confirmed_minimum_age": true
        }))
        .peer_addr(peer_addr())
        .to_request();

    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 400);

    // Verify generic error (no user enumeration)
    let body: Value = actix_test::read_body_json(resp).await;
    let msg = body["message"].as_str().unwrap();
    assert!(
        !msg.contains("email"),
        "Error reveals email conflict: {msg}"
    );
    assert!(
        !msg.contains("username"),
        "Error reveals username conflict: {msg}"
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_register_duplicate_username_is_case_insensitive() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    register_user(&app, "CaseUser", "case-one@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/register")
        .set_json(json!({
            "username": "caseuser",
            "email": "case-two@mailbox.dev",
            "password": "Pass1234",
            "accepted_terms": true,
            "confirmed_minimum_age": true
        }))
        .peer_addr(peer_addr())
        .to_request();

    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 400);
    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(
        body["message"],
        "Unable to create account. Please check your details and try again."
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_register_weak_password() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/register")
        .set_json(json!({
            "username": "testuser",
            "email": "test@mailbox.dev",
            "password": "password",
            "accepted_terms": true,
            "confirmed_minimum_age": true
        }))
        .peer_addr(peer_addr())
        .to_request();

    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 400);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_register_short_password() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/register")
        .set_json(json!({
            "username": "testuser",
            "email": "test@mailbox.dev",
            "password": "Aa1",
            "accepted_terms": true,
            "confirmed_minimum_age": true
        }))
        .peer_addr(peer_addr())
        .to_request();

    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 400);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_login_success() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    register_user(&app, "testuser", "login@mailbox.dev", "Pass1234").await;
    let (token, refresh) = login_user(&app, "login@mailbox.dev", "Pass1234").await;

    assert!(!token.is_empty());
    assert!(!refresh.is_empty());
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_login_wrong_password() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    register_user(&app, "testuser", "wrong@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/login")
        .set_json(json!({
            "email": "wrong@mailbox.dev",
            "password": "WrongPass1"
        }))
        .peer_addr(peer_addr())
        .to_request();

    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_login_nonexistent_user() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/login")
        .set_json(json!({
            "email": "nobody@mailbox.dev",
            "password": "Pass1234"
        }))
        .peer_addr(peer_addr())
        .to_request();

    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_me_authenticated() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (token, _, _) = register_user(&app, "meuser", "me@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::get()
        .uri("/api/auth/me")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();

    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body["username"], "meuser");
    assert_eq!(body["email"], "me@mailbox.dev");
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_me_unauthenticated() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let req = actix_test::TestRequest::get()
        .uri("/api/auth/me")
        .peer_addr(peer_addr())
        .to_request();

    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_refresh_token_rotation() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (_, refresh, _) =
        register_user(&app, "refreshuser", "refresh@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/refresh")
        .set_json(json!({ "refresh_token": refresh }))
        .peer_addr(peer_addr())
        .to_request();

    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let new_refresh = refresh_cookie_from_response(&resp);

    let body: Value = actix_test::read_body_json(resp).await;
    let new_token = body["access_token"].as_str().unwrap();

    assert!(!new_token.is_empty());
    assert!(!new_refresh.is_empty());
    assert!(body.get("refresh_token").is_none());
    assert_ne!(new_refresh, refresh, "Refresh token should rotate");
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_cookie_refresh_requires_allowed_origin() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (_, refresh, _) = register_user(&app, "originuser", "origin@mailbox.dev", "Pass1234").await;
    let cookie = format!("{REFRESH_COOKIE_NAME}={refresh}");

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/refresh")
        .insert_header((header::COOKIE, cookie.clone()))
        .insert_header((header::ORIGIN, "https://attacker.example"))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 403);

    // The rejected request must not consume the token.
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/refresh")
        .insert_header((header::COOKIE, cookie))
        .insert_header((header::ORIGIN, "http://localhost:5173"))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_refresh_reuse_within_grace_reissues_without_nuking() {
    // The common cause of "signed out every time": a lost rotation response or two
    // refreshes racing on launch, so the client presents the token it just
    // rotated. Within the grace window on a healthy family that is a benign retry,
    // not theft: it re-issues, and the account's sessions survive.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (_, refresh, _) = register_user(&app, "graceref", "graceref@mailbox.dev", "Pass1234").await;

    // Rotate once.
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/refresh")
        .set_json(json!({ "refresh_token": &refresh }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let rotated = refresh_cookie_from_response(&resp);

    // Immediately present the already-rotated token again — a retry inside grace.
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/refresh")
        .set_json(json!({ "refresh_token": &refresh }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(
        resp.status(),
        200,
        "Reuse inside the grace window is a benign retry, not theft"
    );

    // The session is intact: the successor from the first rotation still works,
    // proving the account was not nuked.
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/refresh")
        .set_json(json!({ "refresh_token": &rotated }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(
        resp.status(),
        200,
        "The healthy family must survive the retry"
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_refresh_reuse_after_grace_is_theft() {
    // A token rotated longer ago than the grace window and then replayed is the
    // theft signal: reject it and revoke every session on the account.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (_, refresh, _) = register_user(&app, "theftref", "theftref@mailbox.dev", "Pass1234").await;

    // Rotate once, keeping the successor to prove it dies with the family.
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/refresh")
        .set_json(json!({ "refresh_token": &refresh }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let rotated = refresh_cookie_from_response(&resp);

    // Push the consumption past the grace window so the next reuse reads as theft.
    sqlx::query(
        "UPDATE refresh_tokens SET consumed_at = NOW() - INTERVAL '10 minutes'
         WHERE consumed_at IS NOT NULL",
    )
    .execute(&pool)
    .await
    .unwrap();

    // Replaying the old token now is rejected...
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/refresh")
        .set_json(json!({ "refresh_token": &refresh }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(
        resp.status(),
        401,
        "Reuse after the grace window must be rejected as theft"
    );

    // ...and it took the whole family with it: the live successor no longer works.
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/refresh")
        .set_json(json!({ "refresh_token": &rotated }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(
        resp.status(),
        401,
        "Detected theft must revoke every session on the account"
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_a_password_change_ends_a_session_that_is_refreshing_in_a_loop() {
    // A thief who keeps rotating a stolen refresh token is mid-rotation most of the
    // time. The revocation used to miss the successor that rotation was inserting,
    // so the session outlived the password change meant to end it.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    for trial in 0..20 {
        let password = format!("Pass{trial:04}xyz");
        let next_password = format!("Next{trial:04}xyz");
        let email = format!("racer{trial}@mailbox.dev");
        let (owner, _, _) = register_user(&app, &format!("racer{trial}"), &email, &password).await;

        let req = actix_test::TestRequest::post()
            .uri("/api/auth/mobile/login")
            .set_json(json!({ "email": &email, "password": &password }))
            .peer_addr(peer_addr())
            .to_request();
        let body: Value = actix_test::call_and_read_body_json(&app, req).await;
        let stolen = body["refresh_token"].as_str().unwrap().to_string();

        let done = std::cell::Cell::new(false);
        let thief = async {
            let mut current = stolen;
            while !done.get() {
                let req = actix_test::TestRequest::post()
                    .uri("/api/auth/mobile/refresh")
                    .set_json(json!({ "refresh_token": &current }))
                    .peer_addr(peer_addr())
                    .to_request();
                let resp = actix_test::call_service(&app, req).await;
                if resp.status() != 200 {
                    break;
                }
                let body: Value = actix_test::read_body_json(resp).await;
                current = body["refresh_token"].as_str().unwrap().to_string();
            }
            current
        };
        let owner_changes_password = async {
            // Let the thief get a few rotations in first.
            tokio::time::sleep(std::time::Duration::from_millis(5 + trial % 7)).await;
            let req = actix_test::TestRequest::patch()
                .uri("/api/auth/password")
                .insert_header(("Authorization", format!("Bearer {owner}")))
                .set_json(json!({ "current_password": &password, "new_password": &next_password }))
                .peer_addr(peer_addr())
                .to_request();
            let status = actix_test::call_service(&app, req).await.status();
            done.set(true);
            status
        };
        let (last_token, status) = tokio::join!(thief, owner_changes_password);
        assert_eq!(status, 200, "trial {trial}: the password change succeeds");

        let req = actix_test::TestRequest::post()
            .uri("/api/auth/mobile/refresh")
            .set_json(json!({ "refresh_token": &last_token }))
            .peer_addr(peer_addr())
            .to_request();
        assert_eq!(
            actix_test::call_service(&app, req).await.status(),
            401,
            "trial {trial}: the thief's session must not survive the password change"
        );
        let live: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM refresh_tokens t JOIN users u ON u.id = t.user_id
             WHERE u.email = $1 AND t.revoked_at IS NULL AND t.consumed_at IS NULL",
        )
        .bind(&email)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(live, 0, "trial {trial}: no live refresh token remains");
    }
}

/// Sign in with `password` back to back until `done` is set. Returns every
/// session that came back, and whether an attempt was in flight when `done` was
/// set: begun before the credential change finished, answered after.
///
/// Someone who knows the old password cannot see when the owner acts, so they
/// keep signing in; between attempts they are almost always inside one, which
/// is the moment a credential change used to miss.
async fn sign_in_until(
    app: &impl actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse<impl actix_web::body::MessageBody>,
        Error = actix_web::Error,
    >,
    email: &str,
    password: &str,
    done: &std::cell::Cell<bool>,
) -> (Vec<(String, String)>, bool) {
    let mut sessions = Vec::new();
    let mut straddled = false;
    while !done.get() {
        let req = actix_test::TestRequest::post()
            .uri("/api/auth/mobile/login")
            .set_json(json!({ "email": email, "password": password }))
            .peer_addr(peer_addr())
            .to_request();
        let resp = actix_test::call_service(app, req).await;
        straddled |= done.get();
        if resp.status() != 200 {
            break;
        }
        let body: Value = actix_test::read_body_json(resp).await;
        sessions.push((
            body["access_token"].as_str().unwrap().to_string(),
            body["refresh_token"].as_str().unwrap().to_string(),
        ));
    }
    (sessions, straddled)
}

/// Every session in `sessions` must be dead: its access token refused and its
/// refresh token unable to rotate.
async fn assert_sessions_refused(
    app: &impl actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse<impl actix_web::body::MessageBody>,
        Error = actix_web::Error,
    >,
    sessions: &[(String, String)],
    what: &str,
) {
    for (index, (access, refresh)) in sessions.iter().enumerate() {
        let req = actix_test::TestRequest::get()
            .uri("/api/auth/me")
            .insert_header(("Authorization", format!("Bearer {access}")))
            .peer_addr(peer_addr())
            .to_request();
        assert_eq!(
            actix_test::call_service(app, req).await.status(),
            401,
            "{what}: the access token of old-password sign-in #{index} must be refused"
        );
        let req = actix_test::TestRequest::post()
            .uri("/api/auth/mobile/refresh")
            .set_json(json!({ "refresh_token": refresh }))
            .peer_addr(peer_addr())
            .to_request();
        assert_eq!(
            actix_test::call_service(app, req).await.status(),
            401,
            "{what}: the refresh token of old-password sign-in #{index} must be refused"
        );
    }
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_a_password_change_ends_a_sign_in_that_was_in_flight() {
    // A sign-in read the account once, verified the password against that copy,
    // and inserted its session without looking again. One that had verified the
    // old password before a change committed, and inserted after, was outside
    // the revocation's snapshot and minted its access token after the cutoff: it
    // kept a working session through the change meant to end it. Measured on a
    // release build by the 2026-11-15 audit (VAZ-01): 3 in 30 changes from one
    // address, 12 in 30 from five.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let mut straddled_any = false;
    for trial in 0..6u64 {
        let password = format!("Old{trial:04}pass");
        let next_password = format!("New{trial:04}pass");
        let email = format!("inflight{trial}@mailbox.dev");
        let (owner, _, _) =
            register_user(&app, &format!("inflight{trial}"), &email, &password).await;

        let done = std::cell::Cell::new(false);
        let owner_changes_password = async {
            // Let the other side get a sign-in or two in first.
            tokio::time::sleep(std::time::Duration::from_millis(50 + 37 * trial)).await;
            let req = actix_test::TestRequest::patch()
                .uri("/api/auth/password")
                .insert_header(("Authorization", format!("Bearer {owner}")))
                .set_json(json!({ "current_password": &password, "new_password": &next_password }))
                .peer_addr(peer_addr())
                .to_request();
            let status = actix_test::call_service(&app, req).await.status();
            done.set(true);
            status
        };
        let ((sessions, in_flight), status) = tokio::join!(
            sign_in_until(&app, &email, &password, &done),
            owner_changes_password
        );
        assert_eq!(status, 200, "trial {trial}: the password change succeeds");
        straddled_any |= in_flight;
        assert_sessions_refused(&app, &sessions, &format!("change trial {trial}")).await;
    }
    assert!(
        straddled_any,
        "no sign-in was in flight across a password change, so the race was never run"
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_a_password_reset_ends_a_sign_in_that_was_in_flight() {
    // The same race against the recovery path: a reset is how an owner takes an
    // account back from someone who knows its password, so a sign-in that
    // straddles it must not come out the other side.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let mut straddled_any = false;
    for trial in 0..6u64 {
        let password = format!("Old{trial:04}pass");
        let email = format!("resetrace{trial}@mailbox.dev");
        let (_, _, user_id) =
            register_user(&app, &format!("resetrace{trial}"), &email, &password).await;
        let reset_token = issue_reset_token(&pool, Uuid::parse_str(&user_id).unwrap()).await;

        let done = std::cell::Cell::new(false);
        let owner_resets_password = async {
            tokio::time::sleep(std::time::Duration::from_millis(50 + 37 * trial)).await;
            let req = actix_test::TestRequest::post()
                .uri("/api/auth/password/reset")
                .set_json(json!({ "token": &reset_token, "new_password": format!("Reset{trial:04}pass") }))
                .peer_addr(peer_addr())
                .to_request();
            let status = actix_test::call_service(&app, req).await.status();
            done.set(true);
            status
        };
        let ((sessions, in_flight), status) = tokio::join!(
            sign_in_until(&app, &email, &password, &done),
            owner_resets_password
        );
        assert_eq!(status, 200, "trial {trial}: the reset succeeds");
        straddled_any |= in_flight;
        assert_sessions_refused(&app, &sessions, &format!("reset trial {trial}")).await;
    }
    assert!(
        straddled_any,
        "no sign-in was in flight across a password reset, so the race was never run"
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_second_factor_guesses_through_a_sensitive_action_lock_the_account() {
    // With a stolen session and a phished password, the email-change confirmation
    // was an unlimited oracle for the second factor.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (access, _, _) = register_user(&app, "guesser", "guesser@mailbox.dev", "Pass1234").await;
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/2fa/setup")
        .insert_header(("Authorization", format!("Bearer {access}")))
        .peer_addr(peer_addr())
        .set_json(json!({ "password": "Pass1234" }))
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);
    let secret = totp_secret_bytes(&pool, "guesser@mailbox.dev").await;
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/2fa/enable")
        .insert_header(("Authorization", format!("Bearer {access}")))
        .peer_addr(peer_addr())
        .set_json(json!({ "code": current_totp_code(&secret) }))
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    let change_email = |code: String| {
        actix_test::TestRequest::post()
            .uri("/api/auth/email/change")
            .insert_header(("Authorization", format!("Bearer {access}")))
            .peer_addr(peer_addr())
            .set_json(json!({
                "current_password": "Pass1234",
                "new_email": "taken-over@mailbox.dev",
                "totp_code": code
            }))
            .to_request()
    };
    for _ in 0..5 {
        let resp = actix_test::call_service(&app, change_email(wrong_totp_code(&secret))).await;
        assert_eq!(resp.status(), 401);
    }

    let resp = actix_test::call_service(&app, change_email(next_totp_code(&secret))).await;
    assert_eq!(
        resp.status(),
        429,
        "after the lock, even the right code is refused"
    );

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/login")
        .peer_addr(peer_addr())
        .set_json(json!({
            "email": "guesser@mailbox.dev",
            "password": "Pass1234",
            "totp_code": next_totp_code(&secret)
        }))
        .to_request();
    assert_eq!(
        actix_test::call_service(&app, req).await.status(),
        401,
        "the guesses count against the same lock sign-in uses"
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_password_guesses_through_a_sensitive_action_count_toward_the_lock() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (access, _, _) = register_user(&app, "pwguess", "pwguess@mailbox.dev", "Pass1234").await;
    let change_password = |current: &str| {
        actix_test::TestRequest::patch()
            .uri("/api/auth/password")
            .insert_header(("Authorization", format!("Bearer {access}")))
            .peer_addr(peer_addr())
            .set_json(json!({ "current_password": current, "new_password": "NewPass5678" }))
            .to_request()
    };
    for attempt in 0..5 {
        let resp =
            actix_test::call_service(&app, change_password(&format!("Wrong{attempt}pass"))).await;
        assert_eq!(resp.status(), 401);
    }
    let resp = actix_test::call_service(&app, change_password("Pass1234")).await;
    assert_eq!(
        resp.status(),
        429,
        "a locked account refuses the confirmation"
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_a_deleted_accounts_access_token_stops_working() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (token, _, _) = register_user(&app, "vanished", "vanished@mailbox.dev", "Pass1234").await;
    let req = actix_test::TestRequest::delete()
        .uri("/api/users/me")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({ "password": "Pass1234" }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    let req = actix_test::TestRequest::get()
        .uri("/api/stats/me")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(
        actix_test::call_service(&app, req).await.status(),
        401,
        "the token of a deleted account is refused at once"
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_grace_retries_do_not_sign_out_other_devices() {
    // Every retry inside the grace window mints a live token in the same family.
    // The per-account cap used to count rows, so a burst of retries on one device
    // pushed the account's other devices out. The cap counts sessions now.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (_, other_device, _) =
        register_user(&app, "gracecap", "gracecap@mailbox.dev", "Pass1234").await;
    let (_, retrying_device) = login_user(&app, "gracecap@mailbox.dev", "Pass1234").await;

    for _ in 0..8 {
        let req = actix_test::TestRequest::post()
            .uri("/api/auth/refresh")
            .set_json(json!({ "refresh_token": &retrying_device }))
            .peer_addr(peer_addr())
            .to_request();
        let resp = actix_test::call_service(&app, req).await;
        assert_eq!(resp.status(), 200, "Retries inside grace are answered");
    }

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/refresh")
        .set_json(json!({ "refresh_token": &other_device }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(
        resp.status(),
        200,
        "Another device's session must survive a burst of retries elsewhere"
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_a_sibling_orphaned_by_the_grace_window_is_reuse_when_presented() {
    // A thief holding a stolen pair knows from `exp` when the client will
    // refresh, and presents the refresh token just before it does. Inside the
    // grace window both get a successor. Whoever rotates next, more than a
    // minute later, used to delete the other side's row, which then answered
    // "Invalid refresh token": the owner was signed out as if the session had
    // expired, the thief kept it, and nothing was flagged. The orphan is now a
    // consumed row, so presenting it is reuse, and every session ends.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (_, first, _) = register_user(&app, "graceorph", "graceorph@mailbox.dev", "Pass1234").await;
    let (_, other_device) = login_user(&app, "graceorph@mailbox.dev", "Pass1234").await;

    let refresh = |token: &str| {
        actix_test::TestRequest::post()
            .uri("/api/auth/refresh")
            .set_json(json!({ "refresh_token": token }))
            .peer_addr(peer_addr())
            .to_request()
    };

    // The thief first, the owner's client a moment later: both inside grace.
    let mut successors = Vec::new();
    for _ in 0..2 {
        let resp = actix_test::call_service(&app, refresh(&first)).await;
        assert_eq!(resp.status(), 200);
        successors.push(refresh_cookie_from_response(&resp));
    }
    let (thief, owner) = (&successors[0], &successors[1]);

    // More than the window later, the thief rotates its copy.
    sqlx::query("UPDATE refresh_tokens SET created_at = NOW() - INTERVAL '5 minutes'")
        .execute(&pool)
        .await
        .unwrap();
    let resp = actix_test::call_service(&app, refresh(thief)).await;
    assert_eq!(resp.status(), 200, "the thief rotates normally");
    let thief_now = refresh_cookie_from_response(&resp);
    let body: Value = actix_test::read_body_json(resp).await;
    let thief_access = body["access_token"].as_str().unwrap().to_string();

    // The owner's client presents the copy it holds.
    let resp = actix_test::call_service(&app, refresh(owner)).await;
    assert_eq!(resp.status(), 401);
    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(
        body["message"], "Refresh token reuse detected",
        "the orphan must trip reuse detection, not read as an expired session"
    );

    // And that ends the thief's session along with every other.
    let resp = actix_test::call_service(&app, refresh(&thief_now)).await;
    assert_eq!(resp.status(), 401, "the thief can no longer refresh");
    let resp = actix_test::call_service(&app, refresh(&other_device)).await;
    assert_eq!(resp.status(), 401, "every session of the account ends");
    let req = actix_test::TestRequest::get()
        .uri("/api/auth/me")
        .insert_header(("Authorization", format!("Bearer {thief_access}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(
        actix_test::call_service(&app, req).await.status(),
        401,
        "the thief's access token is cut off too"
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_a_client_that_kept_one_grace_successor_keeps_its_session() {
    // The benign case the window exists for: a lost response, retried. The
    // client keeps the last token it received and never presents the other.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (_, first, _) = register_user(&app, "gracekeep", "gracekeep@mailbox.dev", "Pass1234").await;
    let refresh = |token: &str| {
        actix_test::TestRequest::post()
            .uri("/api/auth/refresh")
            .set_json(json!({ "refresh_token": token }))
            .peer_addr(peer_addr())
            .to_request()
    };
    let mut kept = String::new();
    for _ in 0..2 {
        let resp = actix_test::call_service(&app, refresh(&first)).await;
        assert_eq!(resp.status(), 200);
        kept = refresh_cookie_from_response(&resp);
    }
    for _ in 0..3 {
        sqlx::query("UPDATE refresh_tokens SET created_at = NOW() - INTERVAL '5 minutes'")
            .execute(&pool)
            .await
            .unwrap();
        let resp = actix_test::call_service(&app, refresh(&kept)).await;
        assert_eq!(resp.status(), 200, "the session the client kept refreshes");
        kept = refresh_cookie_from_response(&resp);
    }
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_logout_invalidates_refresh_token() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (_, refresh, _) = register_user(&app, "logoutuser", "logout@mailbox.dev", "Pass1234").await;

    // Logout
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/logout")
        .set_json(json!({ "refresh_token": &refresh }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    // Refresh should fail
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/refresh")
        .set_json(json!({ "refresh_token": &refresh }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_change_password_success() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (token, _, _) = register_user(&app, "pwuser", "pw@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::patch()
        .uri("/api/auth/password")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({ "current_password": "Pass1234", "new_password": "NewPass5678" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let password_event_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM security_activity
         WHERE user_id = (SELECT id FROM users WHERE email = 'pw@mailbox.dev')
           AND event_type = 'password_changed'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(password_event_count, 1);

    // Old password no longer works
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/login")
        .set_json(json!({ "email": "pw@mailbox.dev", "password": "Pass1234" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);

    // New password works
    login_user(&app, "pw@mailbox.dev", "NewPass5678").await;
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_change_password_wrong_current_rejected() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (token, _, _) = register_user(&app, "pwuser2", "pw2@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::patch()
        .uri("/api/auth/password")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({ "current_password": "WrongPass1", "new_password": "NewPass5678" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_change_password_revokes_refresh_tokens() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (token, refresh, _) = register_user(&app, "pwuser3", "pw3@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::patch()
        .uri("/api/auth/password")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({ "current_password": "Pass1234", "new_password": "NewPass5678" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    // The pre-change refresh token must no longer be usable
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/refresh")
        .set_json(json!({ "refresh_token": refresh }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_change_password_invalidates_existing_reset_token() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (token, _, _) = register_user(&app, "pwreset", "pwreset@mailbox.dev", "Pass1234").await;
    let reset_token = insert_reset_token(&pool, "pwreset@mailbox.dev", true).await;

    let req = actix_test::TestRequest::patch()
        .uri("/api/auth/password")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({ "current_password": "Pass1234", "new_password": "NewPass5678" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/password/reset")
        .set_json(json!({ "token": reset_token, "new_password": "AttackerPass9" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 400);
}

// ── Email Verification Tests ──────────────────────────────────

/// Overwrite the account's issued verification token with one whose raw value
/// we know, so the endpoint can be exercised without reading it from email.
async fn set_known_verification_token(pool: &PgPool, email: &str) -> String {
    let raw = cinetrack::utils::jwt::generate_refresh_token();
    let token_hash = cinetrack::utils::jwt::hash_refresh_token(&raw);
    sqlx::query(
        "UPDATE email_verification_tokens
         SET token_hash = $2, consumed_at = NULL, expires_at = NOW() + INTERVAL '1 hour'
         WHERE user_id = (SELECT id FROM users WHERE email = $1)",
    )
    .bind(email)
    .bind(&token_hash)
    .execute(pool)
    .await
    .expect("set verification token");
    raw
}

async fn fetch_email_verified(
    app: &impl actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse<impl actix_web::body::MessageBody>,
        Error = actix_web::Error,
    >,
    token: &str,
) -> bool {
    let req = actix_test::TestRequest::get()
        .uri("/api/auth/me")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    body["email_verified"]
        .as_bool()
        .expect("email_verified flag")
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_email_verification_flow() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (access, _, _) =
        register_unverified_user(&app, "verifyme", "verify@mailbox.dev", "Pass1234").await;

    // A new account starts unverified and has a pending token row.
    assert!(!fetch_email_verified(&app, &access).await);
    let pending = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM email_verification_tokens
         WHERE user_id = (SELECT id FROM users WHERE email = $1)",
    )
    .bind("verify@mailbox.dev")
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(pending, 1);

    let raw = set_known_verification_token(&pool, "verify@mailbox.dev").await;

    // Confirming with the token flips the flag.
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/email/verify")
        .set_json(json!({ "token": raw }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    assert!(fetch_email_verified(&app, &access).await);

    // The one-time token cannot be replayed.
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/email/verify")
        .set_json(json!({ "token": raw }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 400);

    // Resending for an already-verified account is a uniform no-op success.
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/email/resend")
        .insert_header(("Authorization", format!("Bearer {access}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_unverified_accounts_cannot_publish_or_use_social_and_two_factor() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (unverified_access, _, _) =
        register_unverified_user(&app, "unverified", "unverified@mailbox.dev", "Pass1234").await;
    let (verified_access, _, verified_id) =
        register_user(&app, "verifiedpeer", "verifiedpeer@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::post()
        .uri("/api/users/unverified/follow")
        .insert_header(("Authorization", format!("Bearer {verified_access}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 202);

    let forbidden_requests = [
        actix_test::TestRequest::post()
            .uri(&format!(
                "/api/users/me/follow-requests/{verified_id}/accept"
            ))
            .insert_header(("Authorization", format!("Bearer {unverified_access}")))
            .peer_addr(peer_addr())
            .to_request(),
        actix_test::TestRequest::post()
            .uri("/api/users/verifiedpeer/follow")
            .insert_header(("Authorization", format!("Bearer {unverified_access}")))
            .peer_addr(peer_addr())
            .to_request(),
        actix_test::TestRequest::patch()
            .uri("/api/users/me")
            .insert_header(("Authorization", format!("Bearer {unverified_access}")))
            .set_json(json!({ "is_public": true }))
            .peer_addr(peer_addr())
            .to_request(),
        actix_test::TestRequest::post()
            .uri("/api/lists")
            .insert_header(("Authorization", format!("Bearer {unverified_access}")))
            .set_json(json!({ "name": "Public before verification", "is_public": true }))
            .peer_addr(peer_addr())
            .to_request(),
        actix_test::TestRequest::post()
            .uri("/api/auth/2fa/setup")
            .insert_header(("Authorization", format!("Bearer {unverified_access}")))
            .set_json(json!({ "password": "Pass1234" }))
            .peer_addr(peer_addr())
            .to_request(),
    ];
    for req in forbidden_requests {
        let resp = actix_test::call_service(&app, req).await;
        assert_eq!(resp.status(), 403);
    }

    // Private organization remains usable before confirmation.
    let req = actix_test::TestRequest::post()
        .uri("/api/lists")
        .insert_header(("Authorization", format!("Bearer {unverified_access}")))
        .set_json(json!({ "name": "Private before verification", "is_public": false }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 201);

    let verification_token = set_known_verification_token(&pool, "unverified@mailbox.dev").await;
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/email/verify")
        .set_json(json!({ "token": verification_token }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let req = actix_test::TestRequest::post()
        .uri(&format!(
            "/api/users/me/follow-requests/{verified_id}/accept"
        ))
        .insert_header(("Authorization", format!("Bearer {unverified_access}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/2fa/setup")
        .insert_header(("Authorization", format!("Bearer {unverified_access}")))
        .set_json(json!({ "password": "Pass1234" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_email_verification_rejects_bad_token() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    // Well-formed but unknown token → generic 400 (no account probing).
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/email/verify")
        .set_json(json!({ "token": "a".repeat(128) }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 400);

    // Malformed token shape → 400 from validation.
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/email/verify")
        .set_json(json!({ "token": "too-short" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 400);
}

// ── Two-Factor (TOTP) Tests ───────────────────────────────────

async fn totp_secret_bytes(pool: &PgPool, email: &str) -> Vec<u8> {
    let (user_id, stored): (Uuid, String) =
        sqlx::query_as("SELECT id, totp_secret FROM users WHERE email = $1")
            .bind(email)
            .fetch_one(pool)
            .await
            .expect("totp secret present after setup");
    cinetrack::utils::totp_secret::decrypt(&test_config().totp_encryption_key, user_id, &stored)
        .expect("stored secret is authenticated ciphertext")
}

fn current_totp_code(secret: &[u8]) -> String {
    let now = chrono::Utc::now().timestamp().max(0) as u64;
    cinetrack::utils::totp::code_at(secret, now)
}

fn next_totp_code(secret: &[u8]) -> String {
    let next_step = chrono::Utc::now().timestamp().max(0) as u64 + 30;
    cinetrack::utils::totp::code_at(secret, next_step)
}

/// A 6-digit code guaranteed outside the ±2-step acceptance window, so the
/// "wrong code" assertions cannot flake near a time-step boundary.
fn wrong_totp_code(secret: &[u8]) -> String {
    let now = chrono::Utc::now().timestamp().max(0) as u64;
    let window: Vec<String> = (-2..=2)
        .map(|delta| {
            let t = (now as i64 + delta * 30).max(0) as u64;
            cinetrack::utils::totp::code_at(secret, t)
        })
        .collect();
    ["000000", "111111", "222222", "333333", "444444", "555555"]
        .into_iter()
        .find(|candidate| !window.iter().any(|c| c == candidate))
        .expect("a code outside the window exists")
        .to_string()
}

async fn login_json(
    app: &impl actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse<impl actix_web::body::MessageBody>,
        Error = actix_web::Error,
    >,
    payload: Value,
) -> (u16, Value) {
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/login")
        .set_json(payload)
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(app, req).await;
    let status = resp.status().as_u16();
    let body: Value = actix_test::read_body_json(resp).await;
    (status, body)
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_two_factor_enable_login_and_recovery() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (access, _, _) = register_user(&app, "mfauser", "mfa@mailbox.dev", "Pass1234").await;

    // Setup requires the account password: a stolen token alone cannot enroll.
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/2fa/setup")
        .insert_header(("Authorization", format!("Bearer {access}")))
        .set_json(json!({ "password": "WrongPass9" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);

    // Setup issues a pending secret + otpauth URI without activating 2FA.
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/2fa/setup")
        .insert_header(("Authorization", format!("Bearer {access}")))
        .set_json(json!({ "password": "Pass1234" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    assert!(body["otpauth_uri"]
        .as_str()
        .unwrap()
        .starts_with("otpauth://totp/"));
    assert!(body["secret"].as_str().unwrap().len() >= 16);

    let secret = totp_secret_bytes(&pool, "mfa@mailbox.dev").await;

    // Simulate a pre-encryption pending enrollment. Activation must migrate it.
    sqlx::query("UPDATE users SET totp_secret = $2 WHERE email = $1")
        .bind("mfa@mailbox.dev")
        .bind(hex::encode(&secret))
        .execute(&pool)
        .await
        .unwrap();

    // A wrong code cannot activate it.
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/2fa/enable")
        .insert_header(("Authorization", format!("Bearer {access}")))
        .set_json(json!({ "code": wrong_totp_code(&secret) }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 400);

    // The correct code activates it and returns one-time recovery codes.
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/2fa/enable")
        .insert_header(("Authorization", format!("Bearer {access}")))
        .set_json(json!({ "code": current_totp_code(&secret) }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    let recovery = body["recovery_codes"].as_array().unwrap().clone();
    assert_eq!(recovery.len(), 10);
    let first_recovery = recovery[0].as_str().unwrap().to_string();
    let stored_after_enable: String =
        sqlx::query_scalar("SELECT totp_secret FROM users WHERE email = $1")
            .bind("mfa@mailbox.dev")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(stored_after_enable.starts_with("v1:"));

    // A second setup is refused now that it is enabled.
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/2fa/setup")
        .insert_header(("Authorization", format!("Bearer {access}")))
        .set_json(json!({ "password": "Pass1234" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 409);

    // Password alone no longer logs in: the challenge flag appears.
    let (status, body) = login_json(
        &app,
        json!({ "email": "mfa@mailbox.dev", "password": "Pass1234" }),
    )
    .await;
    assert_eq!(status, 401);
    assert_eq!(body["two_factor_required"], true);

    // Simulate an enabled legacy account, then race the same TOTP twice. The
    // database counter must let exactly one login consume the time step.
    sqlx::query("UPDATE users SET totp_secret = $2, totp_last_used_step = NULL WHERE email = $1")
        .bind("mfa@mailbox.dev")
        .bind(hex::encode(&secret))
        .execute(&pool)
        .await
        .unwrap();
    let login_payload = json!({
        "email": "mfa@mailbox.dev",
        "password": "Pass1234",
        "totp_code": next_totp_code(&secret)
    });
    let (first_login, second_login) = tokio::join!(
        login_json(&app, login_payload.clone()),
        login_json(&app, login_payload.clone())
    );
    let statuses = [first_login.0, second_login.0];
    assert_eq!(statuses.iter().filter(|status| **status == 200).count(), 1);
    assert_eq!(statuses.iter().filter(|status| **status == 401).count(), 1);
    let stored_after_login: String =
        sqlx::query_scalar("SELECT totp_secret FROM users WHERE email = $1")
            .bind("mfa@mailbox.dev")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(stored_after_login.starts_with("v1:"));

    // A recovery code also completes it, and cannot be reused.
    let (status, _) = login_json(
        &app,
        json!({
            "email": "mfa@mailbox.dev",
            "password": "Pass1234",
            "totp_code": first_recovery
        }),
    )
    .await;
    assert_eq!(status, 200);
    let (status, body) = login_json(
        &app,
        json!({
            "email": "mfa@mailbox.dev",
            "password": "Pass1234",
            "totp_code": first_recovery
        }),
    )
    .await;
    assert_eq!(status, 401);
    assert_eq!(body["two_factor_required"], Value::Null);

    // Every sensitive account action requires a second-factor-aware step-up.
    // Missing codes return the same explicit challenge used by login and must
    // not change account state.
    for (method, uri, payload) in [
        (
            "POST",
            "/api/users/me/export",
            json!({ "password": "Pass1234" }),
        ),
        (
            "POST",
            "/api/auth/email/change",
            json!({
                "current_password": "Pass1234",
                "new_email": "mfa-next@mailbox.dev"
            }),
        ),
        (
            "PATCH",
            "/api/auth/password",
            json!({
                "current_password": "Pass1234",
                "new_password": "Pass5678"
            }),
        ),
        ("DELETE", "/api/users/me", json!({ "password": "Pass1234" })),
        (
            "POST",
            "/api/auth/2fa/disable",
            json!({ "password": "Pass1234" }),
        ),
    ] {
        let req = actix_test::TestRequest::default()
            .method(method.parse().unwrap())
            .uri(uri)
            .insert_header(("Authorization", format!("Bearer {access}")))
            .set_json(payload)
            .peer_addr(peer_addr())
            .to_request();
        let resp = actix_test::call_service(&app, req).await;
        assert_eq!(resp.status(), 401, "{method} {uri}");
        let body: Value = actix_test::read_body_json(resp).await;
        assert_eq!(body["two_factor_required"], true, "{method} {uri}");
    }

    // An invalid second factor cannot turn the protection off.
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/2fa/disable")
        .insert_header(("Authorization", format!("Bearer {access}")))
        .set_json(json!({
            "password": "Pass1234",
            "totp_code": wrong_totp_code(&secret)
        }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);

    // The earlier login intentionally consumed a future TOTP step to exercise
    // replay protection. Reset only the test fixture's counter so a current
    // authenticator code can prove the successful sensitive-action path.
    sqlx::query("UPDATE users SET totp_last_used_step = NULL WHERE email = $1")
        .bind("mfa@mailbox.dev")
        .execute(&pool)
        .await
        .unwrap();

    // Password + a valid second factor disables 2FA and restores
    // single-factor login.
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/2fa/disable")
        .insert_header(("Authorization", format!("Bearer {access}")))
        .set_json(json!({
            "password": "Pass1234",
            "totp_code": current_totp_code(&secret)
        }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let credential_events: Vec<String> = sqlx::query_scalar(
        "SELECT event_type FROM security_activity
         WHERE user_id = (SELECT id FROM users WHERE email = 'mfa@mailbox.dev')
           AND event_type IN ('two_factor_enabled', 'two_factor_disabled')
         ORDER BY created_at",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        credential_events,
        vec![
            "two_factor_enabled".to_string(),
            "two_factor_disabled".to_string(),
        ]
    );

    let (status, _) = login_json(
        &app,
        json!({ "email": "mfa@mailbox.dev", "password": "Pass1234" }),
    )
    .await;
    assert_eq!(status, 200);
}

/// Recovery codes are stored as unsalted SHA-256, so after a database leak the
/// code's own size is what keeps them out of reach. They were 64 bits of hex.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_recovery_codes_are_80_bits_and_old_ones_still_work() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (access, _, user_id) =
        register_user(&app, "codesize", "codesize@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/2fa/setup")
        .insert_header(("Authorization", format!("Bearer {access}")))
        .set_json(json!({ "password": "Pass1234" }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);
    let secret = totp_secret_bytes(&pool, "codesize@mailbox.dev").await;
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/2fa/enable")
        .insert_header(("Authorization", format!("Bearer {access}")))
        .set_json(json!({ "code": current_totp_code(&secret) }))
        .peer_addr(peer_addr())
        .to_request();
    let body: Value = actix_test::call_and_read_body_json(&app, req).await;
    let codes: Vec<String> = body["recovery_codes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|code| code.as_str().unwrap().to_string())
        .collect();
    assert_eq!(codes.len(), 10);
    for code in &codes {
        let chars: String = code.chars().filter(|ch| *ch != '-').collect();
        assert_eq!(chars.len(), 16, "{code}");
        assert!(
            chars.chars().all(|ch| matches!(ch, 'a'..='z' | '2'..='7')),
            "16 base32 characters are 80 bits: {code}"
        );
    }
    let stored: Vec<String> =
        sqlx::query_scalar("SELECT code_hash FROM two_factor_recovery_codes WHERE user_id = $1")
            .bind(Uuid::parse_str(&user_id).unwrap())
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(stored.len(), 10);
    assert!(
        stored
            .iter()
            .all(|hash| hash.len() == 64 && hash.chars().all(|ch| ch.is_ascii_hexdigit())),
        "stored as SHA-256 hex, never the code itself"
    );
    assert!(!stored.iter().any(|hash| codes.contains(hash)));

    // Typed the way people copy codes: upper case, no dashes.
    let typed = codes[0].replace('-', "").to_uppercase();
    let (status, _) = login_json(
        &app,
        json!({ "email": "codesize@mailbox.dev", "password": "Pass1234", "totp_code": typed }),
    )
    .await;
    assert_eq!(
        status, 200,
        "a code typed in capitals without dashes is accepted"
    );

    // A 64-bit hex code issued before the change still completes sign-in.
    let legacy = "0a1b-2c3d-4e5f-6789";
    sqlx::query("INSERT INTO two_factor_recovery_codes (user_id, code_hash) VALUES ($1, $2)")
        .bind(Uuid::parse_str(&user_id).unwrap())
        .bind(cinetrack::utils::jwt::hash_refresh_token(legacy))
        .execute(&pool)
        .await
        .unwrap();
    let (status, _) = login_json(
        &app,
        json!({ "email": "codesize@mailbox.dev", "password": "Pass1234", "totp_code": legacy }),
    )
    .await;
    assert_eq!(status, 200, "an existing code keeps working");
}

/// Four Argon2 workers and a two-second queue serve every sign-in. Each address
/// arrives with the edge's burst allowance, so a few dozen of them firing at once
/// used to fill that queue until real sign-ins answered 429. An address now holds
/// at most two places; the rest of its burst is refused before any hashing, and
/// another address is not held up by it.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_one_address_cannot_queue_more_than_its_share_of_sign_ins() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    register_user(&app, "pooled", "pooled@mailbox.dev", "Pass1234").await;

    // Through the trusted proxy, as nginx forwards in production.
    let sign_in = |client: &str| {
        actix_test::TestRequest::post()
            .uri("/api/auth/login")
            .peer_addr(peer_addr())
            .insert_header(("X-Forwarded-For", client.to_string()))
            .set_json(json!({ "email": "pooled@mailbox.dev", "password": "WrongPass9" }))
            .to_request()
    };
    let burst = futures_util::future::join_all(
        (0..6).map(|_| actix_test::call_service(&app, sign_in("203.0.113.9"))),
    );
    let elsewhere = actix_test::call_service(&app, sign_in("198.51.100.7"));
    let (burst, elsewhere) = tokio::join!(burst, elsewhere);

    let mut statuses: Vec<u16> = burst.iter().map(|resp| resp.status().as_u16()).collect();
    statuses.sort_unstable();
    assert_eq!(
        statuses,
        vec![401, 401, 429, 429, 429, 429],
        "one address gets two attempts at a time; the rest of its burst is turned away"
    );
    assert_eq!(
        elsewhere.status().as_u16(),
        401,
        "another address is answered normally while the first is at its share"
    );

    // The places are given back once those requests end.
    let resp = actix_test::call_service(&app, sign_in("203.0.113.9")).await;
    assert_eq!(resp.status().as_u16(), 401);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_account_login_throttle_survives_ips_and_resets_after_success() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    register_user(&app, "throttled", "throttled@mailbox.dev", "Pass1234").await;

    for _ in 0..5 {
        let (status, _) = login_json(
            &app,
            json!({ "email": "throttled@mailbox.dev", "password": "WrongPass9" }),
        )
        .await;
        assert_eq!(status, 401);
    }

    let (failed_attempts, locked): (i32, bool) = sqlx::query_as(
        "SELECT login_failed_attempts, login_locked_until > NOW()
         FROM users WHERE email = $1",
    )
    .bind("throttled@mailbox.dev")
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(failed_attempts, 5);
    assert!(locked);

    // The correct password must be refused exactly like a wrong one while the
    // account is locked. Answering 429 here used to tell an attacker that the
    // guess had landed, turning the lock into a confirmation channel.
    let (status, _) = login_json(
        &app,
        json!({ "email": "throttled@mailbox.dev", "password": "Pass1234" }),
    )
    .await;
    assert_eq!(status, 401);

    sqlx::query(
        "UPDATE users SET login_locked_until = NOW() - INTERVAL '1 second' WHERE email = $1",
    )
    .bind("throttled@mailbox.dev")
    .execute(&pool)
    .await
    .unwrap();
    let (status, _) = login_json(
        &app,
        json!({ "email": "throttled@mailbox.dev", "password": "Pass1234" }),
    )
    .await;
    assert_eq!(status, 200);

    let failed_attempts: i32 =
        sqlx::query_scalar("SELECT login_failed_attempts FROM users WHERE email = $1")
            .bind("throttled@mailbox.dev")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(failed_attempts, 0);
}

/// A locked account must answer identically whether or not the submitted
/// password is the real one. Any difference lets an attacker brute-force
/// through the lock and recognise the hit, then simply wait for it to expire.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_locked_account_does_not_reveal_a_correct_password() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    register_user(&app, "oracle", "oracle@mailbox.dev", "Pass1234").await;

    for _ in 0..5 {
        login_json(
            &app,
            json!({ "email": "oracle@mailbox.dev", "password": "WrongPass9" }),
        )
        .await;
    }

    let (wrong_status, wrong_body) = login_json(
        &app,
        json!({ "email": "oracle@mailbox.dev", "password": "WrongPass9" }),
    )
    .await;
    let (correct_status, correct_body) = login_json(
        &app,
        json!({ "email": "oracle@mailbox.dev", "password": "Pass1234" }),
    )
    .await;

    assert_eq!(wrong_status, 401);
    assert_eq!(
        correct_status, wrong_status,
        "status leaked the right password"
    );
    assert_eq!(
        correct_body["error"], wrong_body["error"],
        "error message leaked the right password"
    );
}

/// Attempts made while locked must change nothing.
///
/// This test asserted the opposite until the September 2026 audit, and the
/// reason it did is still good: if a lock simply expires on schedule, an
/// attacker collects a fresh batch of guesses every window, forever. Pushing
/// the lock forward stopped that.
///
/// It also handed anyone who knew the address an indefinite lockout of somebody
/// whose password was never wrong, at one guess every quarter of an hour, with
/// email recovery as the only way back. So the batches are held down by
/// escalation instead — each consecutive lock lasts twice as long, to a ceiling
/// — and the lock itself is no longer extendable by someone who knows nothing.
///
/// `a_locked_account_cannot_be_held_locked_by_more_wrong_guesses` covers the
/// escalation. This one covers the half that changed here.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_attempts_during_a_lock_do_not_extend_it() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    register_user(&app, "extend", "extend@mailbox.dev", "Pass1234").await;

    for _ in 0..5 {
        login_json(
            &app,
            json!({ "email": "extend@mailbox.dev", "password": "WrongPass9" }),
        )
        .await;
    }
    let first: chrono::DateTime<chrono::Utc> =
        sqlx::query_scalar("SELECT login_locked_until FROM users WHERE email = $1")
            .bind("extend@mailbox.dev")
            .fetch_one(&pool)
            .await
            .unwrap();

    assert!(
        first > chrono::Utc::now(),
        "five failures should have locked the account"
    );

    // Move the lock close to expiry, then knock again. This is the moment the
    // old behaviour reached for: one wrong guess here used to buy another
    // fifteen minutes, and repeating it held the owner out indefinitely.
    let near_expiry: chrono::DateTime<chrono::Utc> = sqlx::query_scalar(
        "UPDATE users SET login_locked_until = NOW() + INTERVAL '5 seconds'
         WHERE email = $1 RETURNING login_locked_until",
    )
    .bind("extend@mailbox.dev")
    .fetch_one(&pool)
    .await
    .unwrap();
    let (status, _) = login_json(
        &app,
        json!({ "email": "extend@mailbox.dev", "password": "WrongPass9" }),
    )
    .await;
    assert_eq!(status, 401);

    let extended: chrono::DateTime<chrono::Utc> =
        sqlx::query_scalar("SELECT login_locked_until FROM users WHERE email = $1")
            .bind("extend@mailbox.dev")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        extended, near_expiry,
        "a wrong guess against a locked account moved the unlock time"
    );
}

/// Because a lock can be extended indefinitely, proving control of the inbox
/// has to release it — otherwise anyone could keep a victim permanently out.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_password_reset_releases_the_sign_in_lock() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (_, _, user_id) = register_user(&app, "locked", "locked@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();

    for _ in 0..5 {
        login_json(
            &app,
            json!({ "email": "locked@mailbox.dev", "password": "WrongPass9" }),
        )
        .await;
    }

    let token = cinetrack::utils::jwt::generate_refresh_token();
    sqlx::query(
        "INSERT INTO password_reset_tokens (user_id, token_hash, expires_at)
         VALUES ($1, $2, NOW() + INTERVAL '1 hour')",
    )
    .bind(user_id)
    .bind(cinetrack::utils::jwt::hash_refresh_token(&token))
    .execute(&pool)
    .await
    .unwrap();

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/password/reset")
        .set_json(json!({ "token": token, "new_password": "NewPass5678" }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    let locked_until: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT login_locked_until FROM users WHERE email = $1")
            .bind("locked@mailbox.dev")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(locked_until.is_none(), "reset left the account locked");

    let (status, _) = login_json(
        &app,
        json!({ "email": "locked@mailbox.dev", "password": "NewPass5678" }),
    )
    .await;
    assert_eq!(status, 200, "the user could not sign in after resetting");
}

// ── Forgot / Reset Password Tests ─────────────────────────────

/// Insert a reset token directly (hashed, like the service does) and return the
/// raw token to use against the reset endpoint. `valid` controls expiry.
async fn insert_reset_token(pool: &PgPool, email: &str, valid: bool) -> String {
    let raw = cinetrack::utils::jwt::generate_refresh_token();
    let token_hash = cinetrack::utils::jwt::hash_refresh_token(&raw);
    // Two fixed statements rather than one interpolated: sqlx only accepts
    // 'static SQL, and the expiry here is a boolean toggle, not real input.
    let sql = if valid {
        "INSERT INTO password_reset_tokens (user_id, token_hash, expires_at) \
         VALUES ((SELECT id FROM users WHERE email = $1), $2, NOW() + INTERVAL '1 hour')"
    } else {
        "INSERT INTO password_reset_tokens (user_id, token_hash, expires_at) \
         VALUES ((SELECT id FROM users WHERE email = $1), $2, NOW() - INTERVAL '1 hour')"
    };
    sqlx::query(sql)
        .bind(email)
        .bind(&token_hash)
        .execute(pool)
        .await
        .expect("insert reset token");
    raw
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_forgot_password_always_ok() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    register_user(&app, "forgotuser", "forgot@mailbox.dev", "Pass1234").await;

    // Existing email → 200
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/password/forgot")
        .set_json(json!({ "email": "forgot@mailbox.dev" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let first_token = sqlx::query_as::<_, (Uuid, String, chrono::DateTime<chrono::Utc>)>(
        "SELECT id, token_hash, created_at
         FROM password_reset_tokens
         WHERE user_id = (SELECT id FROM users WHERE email = $1)",
    )
    .bind("forgot@mailbox.dev")
    .fetch_one(&pool)
    .await
    .expect("first reset token");

    // An immediate retry stays indistinguishable but reuses the active token.
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/password/forgot")
        .set_json(json!({ "email": "forgot@mailbox.dev" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let second_token = sqlx::query_as::<_, (Uuid, String, chrono::DateTime<chrono::Utc>)>(
        "SELECT id, token_hash, created_at
         FROM password_reset_tokens
         WHERE user_id = (SELECT id FROM users WHERE email = $1)",
    )
    .bind("forgot@mailbox.dev")
    .fetch_one(&pool)
    .await
    .expect("second reset token");
    assert_eq!(second_token, first_token);

    // Unknown email → still 200 (no user enumeration)
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/password/forgot")
        .set_json(json!({ "email": "nobody@mailbox.dev" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_concurrent_password_reset_requests_issue_one_token() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    register_user(&app, "reset-race", "reset-race@mailbox.dev", "Pass1234").await;

    let config = test_config();
    let email_service = cinetrack::services::email::EmailService::new(&config);
    let first = cinetrack::services::auth::forgot_password(
        &pool,
        &config,
        &email_service,
        "reset-race@mailbox.dev",
    );
    let second = cinetrack::services::auth::forgot_password(
        &pool,
        &config,
        &email_service,
        "reset-race@mailbox.dev",
    );
    let (first_result, second_result) = tokio::join!(first, second);
    first_result.expect("first request");
    second_result.expect("second request");

    let token_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)
         FROM password_reset_tokens
         WHERE user_id = (SELECT id FROM users WHERE email = $1)",
    )
    .bind("reset-race@mailbox.dev")
    .fetch_one(&pool)
    .await
    .expect("token count");
    assert_eq!(token_count, 1);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_consumed_password_reset_token_can_be_reissued_immediately() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    register_user(
        &app,
        "reset-reissue",
        "reset-reissue@mailbox.dev",
        "Pass1234",
    )
    .await;

    let config = test_config();
    let email_service = cinetrack::services::email::EmailService::new(&config);
    cinetrack::services::auth::forgot_password(
        &pool,
        &config,
        &email_service,
        "reset-reissue@mailbox.dev",
    )
    .await
    .expect("first request");
    let first_hash: String = sqlx::query_scalar(
        "UPDATE password_reset_tokens
         SET consumed_at = NOW()
         WHERE user_id = (SELECT id FROM users WHERE email = $1)
         RETURNING token_hash",
    )
    .bind("reset-reissue@mailbox.dev")
    .fetch_one(&pool)
    .await
    .expect("consume first token");

    cinetrack::services::auth::forgot_password(
        &pool,
        &config,
        &email_service,
        "reset-reissue@mailbox.dev",
    )
    .await
    .expect("second request");
    let (second_hash, consumed_at): (String, Option<chrono::DateTime<chrono::Utc>>) =
        sqlx::query_as(
            "SELECT token_hash, consumed_at
             FROM password_reset_tokens
             WHERE user_id = (SELECT id FROM users WHERE email = $1)",
        )
        .bind("reset-reissue@mailbox.dev")
        .fetch_one(&pool)
        .await
        .expect("reissued token");

    assert_ne!(second_hash, first_hash);
    assert!(consumed_at.is_none());
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_reset_password_success() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    register_user(&app, "resetuser", "reset@mailbox.dev", "Pass1234").await;
    let token = insert_reset_token(&pool, "reset@mailbox.dev", true).await;

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/password/reset")
        .set_json(json!({ "token": token, "new_password": "NewPass5678" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let reset_event_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM security_activity
         WHERE user_id = (SELECT id FROM users WHERE email = 'reset@mailbox.dev')
           AND event_type = 'password_reset'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(reset_event_count, 1);

    // Old password rejected
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/login")
        .set_json(json!({ "email": "reset@mailbox.dev", "password": "Pass1234" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);

    // New password works
    login_user(&app, "reset@mailbox.dev", "NewPass5678").await;
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_reset_password_invalid_token() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    register_user(&app, "badtoken", "badtoken@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/password/reset")
        .set_json(json!({ "token": "not-a-real-token", "new_password": "NewPass5678" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 400);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_reset_password_expired_token() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    register_user(&app, "expuser", "exp@mailbox.dev", "Pass1234").await;
    let token = insert_reset_token(&pool, "exp@mailbox.dev", false).await;

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/password/reset")
        .set_json(json!({ "token": token, "new_password": "NewPass5678" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 400);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_reset_password_token_single_use() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    register_user(&app, "onceuser", "once@mailbox.dev", "Pass1234").await;
    let token = insert_reset_token(&pool, "once@mailbox.dev", true).await;

    // First use succeeds
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/password/reset")
        .set_json(json!({ "token": &token, "new_password": "NewPass5678" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    // Reusing the same token fails
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/password/reset")
        .set_json(json!({ "token": &token, "new_password": "AnotherPass9" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 400);
}

// ── Session Management Tests ──────────────────────────────────

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_security_activity_is_owner_scoped_no_store_and_bounded() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (owner_access, _, owner_id) =
        register_user(&app, "activity_owner", "activity@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/login")
        .insert_header((header::USER_AGENT, "VazuteSecurityTest/1.0"))
        .set_json(json!({
            "email": "activity@mailbox.dev",
            "password": "Pass1234"
        }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let req = actix_test::TestRequest::get()
        .uri("/api/auth/security-activity")
        .insert_header(("Authorization", format!("Bearer {owner_access}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    assert_eq!(
        resp.headers()
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store")
    );
    let body: Value = actix_test::read_body_json(resp).await;
    let events = body.as_array().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["event_type"], "login_succeeded");
    assert_eq!(events[0]["user_agent"], "VazuteSecurityTest/1.0");
    assert_eq!(events[0]["ip_address"], "127.0.0.1");
    assert_eq!(events[1]["event_type"], "account_registered");
    assert!(events
        .iter()
        .all(|event| event.get("user_id").is_none() && event.get("token_hash").is_none()));

    let (other_access, _, _) = register_user(
        &app,
        "activity_other",
        "activity-other@mailbox.dev",
        "Pass1234",
    )
    .await;
    let req = actix_test::TestRequest::get()
        .uri("/api/auth/security-activity")
        .insert_header(("Authorization", format!("Bearer {other_access}")))
        .peer_addr(peer_addr())
        .to_request();
    let other_events: Value =
        actix_test::read_body_json(actix_test::call_service(&app, req).await).await;
    assert_eq!(other_events.as_array().unwrap().len(), 1);
    assert_eq!(other_events[0]["event_type"], "account_registered");

    let owner_id = Uuid::parse_str(&owner_id).unwrap();
    sqlx::query(
        "INSERT INTO security_activity (user_id, event_type, created_at)
         SELECT $1, 'session_revoked', NOW() - (n * INTERVAL '1 second')
         FROM generate_series(1, 205) AS n",
    )
    .bind(owner_id)
    .execute(&pool)
    .await
    .unwrap();
    let _ = login_user(&app, "activity@mailbox.dev", "Pass1234").await;
    let retained: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM security_activity WHERE user_id = $1")
            .bind(owner_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(retained, 200);

    let req = actix_test::TestRequest::get()
        .uri("/api/auth/security-activity")
        .insert_header(("Authorization", format!("Bearer {owner_access}")))
        .peer_addr(peer_addr())
        .to_request();
    let limited: Value =
        actix_test::read_body_json(actix_test::call_service(&app, req).await).await;
    assert_eq!(limited.as_array().unwrap().len(), 100);

    let req = actix_test::TestRequest::get()
        .uri("/api/auth/security-activity")
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 401);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_sessions_requires_auth() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let req = actix_test::TestRequest::get()
        .uri("/api/auth/sessions")
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_list_sessions_shows_current() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    // Register, then log in again → two active sessions.
    register_user(&app, "sessuser", "sess@mailbox.dev", "Pass1234").await;
    let (token2, refresh2) = login_user(&app, "sess@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::get()
        .uri("/api/auth/sessions")
        .insert_header(("Authorization", format!("Bearer {token2}")))
        .insert_header(("Cookie", format!("{REFRESH_COOKIE_NAME}={refresh2}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let body: Value = actix_test::read_body_json(resp).await;
    let sessions = body.as_array().unwrap();
    assert_eq!(sessions.len(), 2, "expected two active sessions");
    let current = sessions.iter().filter(|s| s["current"] == true).count();
    assert_eq!(current, 1, "exactly one session should be flagged current");
    // Token hashes must never be exposed in the session list.
    assert!(sessions.iter().all(|s| s.get("token_hash").is_none()));
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_revoke_one_session() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (_, refresh1, _) = register_user(&app, "revuser", "rev@mailbox.dev", "Pass1234").await;
    let (token2, _) = login_user(&app, "rev@mailbox.dev", "Pass1234").await;

    // Target the *first* session specifically, not whichever the listing
    // happens to return first. Revoking a session now also refuses its access
    // token, so revoking the caller's own session would make every later
    // request in this test a 401 and the assertions would stop meaning
    // anything. `current` cannot be used to tell them apart here: it is derived
    // from the refresh cookie, which these requests do not send.
    let session_id = session_id_for_refresh_token(&pool, &refresh1).await;

    // Revoke it.
    let req = actix_test::TestRequest::delete()
        .uri(&format!("/api/auth/sessions/{session_id}"))
        .insert_header(("Authorization", format!("Bearer {token2}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    // List now has one fewer; re-revoking the same id is a no-op 404.
    let req = actix_test::TestRequest::get()
        .uri("/api/auth/sessions")
        .insert_header(("Authorization", format!("Bearer {token2}")))
        .peer_addr(peer_addr())
        .to_request();
    let body: Value = actix_test::read_body_json(actix_test::call_service(&app, req).await).await;
    assert_eq!(body.as_array().unwrap().len(), 1);

    let req = actix_test::TestRequest::delete()
        .uri(&format!("/api/auth/sessions/{session_id}"))
        .insert_header(("Authorization", format!("Bearer {token2}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 404);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_revoke_session_not_owned() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (token_a, _, _) = register_user(&app, "owner_s", "owner_s@mailbox.dev", "Pass1234").await;
    let (token_b, _, _) = register_user(&app, "attacker_s", "att_s@mailbox.dev", "Pass1234").await;

    // A's session id
    let req = actix_test::TestRequest::get()
        .uri("/api/auth/sessions")
        .insert_header(("Authorization", format!("Bearer {token_a}")))
        .peer_addr(peer_addr())
        .to_request();
    let body: Value = actix_test::read_body_json(actix_test::call_service(&app, req).await).await;
    let a_session = body.as_array().unwrap()[0]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // B cannot revoke A's session → 404 (no enumeration)
    let req = actix_test::TestRequest::delete()
        .uri(&format!("/api/auth/sessions/{a_session}"))
        .insert_header(("Authorization", format!("Bearer {token_b}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 404);

    // A's session still works for refresh-derived listing
    let req = actix_test::TestRequest::get()
        .uri("/api/auth/sessions")
        .insert_header(("Authorization", format!("Bearer {token_a}")))
        .peer_addr(peer_addr())
        .to_request();
    let body: Value = actix_test::read_body_json(actix_test::call_service(&app, req).await).await;
    assert_eq!(body.as_array().unwrap().len(), 1);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_logout_all_sessions() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (_, refresh1, _) = register_user(&app, "alluser", "all@mailbox.dev", "Pass1234").await;
    let (token2, refresh2) = login_user(&app, "all@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/sessions/logout-all")
        .insert_header(("Authorization", format!("Bearer {token2}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    // Both refresh tokens are now revoked.
    for refresh in [refresh1, refresh2] {
        let req = actix_test::TestRequest::post()
            .uri("/api/auth/refresh")
            .set_json(json!({ "refresh_token": refresh }))
            .peer_addr(peer_addr())
            .to_request();
        let resp = actix_test::call_service(&app, req).await;
        assert_eq!(resp.status(), 401);
    }

    // And so is the access token that performed the sign-out. This is the
    // property "sign out everywhere" is named for: before access-token
    // revocation existed, this same request answered 200 with an empty session
    // list, because the token stayed valid until it expired on its own.
    let req = actix_test::TestRequest::get()
        .uri("/api/auth/sessions")
        .insert_header(("Authorization", format!("Bearer {token2}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn revoking_one_session_refuses_only_that_sessions_access_token() {
    // Revocation has to be precise in both directions: the revoked device
    // loses access at once, and every other device the account is signed in on
    // carries on working. A control that signs you out everywhere when you meant
    // to remove one phone is one nobody uses.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (first_token, first_refresh, _) =
        register_user(&app, "sessrev", "sessrev@mailbox.dev", "Pass1234").await;
    let (second_token, _) = login_user(&app, "sessrev@mailbox.dev", "Pass1234").await;

    // The session belonging to the first sign-in, so the token being revoked is
    // not the one making the request.
    let target = session_id_for_refresh_token(&pool, &first_refresh).await;

    let req = actix_test::TestRequest::delete()
        .uri(&format!("/api/auth/sessions/{target}"))
        .insert_header(("Authorization", format!("Bearer {second_token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    // The revoked device is out immediately.
    let req = actix_test::TestRequest::get()
        .uri("/api/auth/me")
        .insert_header(("Authorization", format!("Bearer {first_token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 401);

    // The device that did the revoking is untouched.
    let req = actix_test::TestRequest::get()
        .uri("/api/auth/me")
        .insert_header(("Authorization", format!("Bearer {second_token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn changing_a_password_refuses_access_tokens_issued_before_it() {
    // The reason someone changes a password mid-incident is to end somebody
    // else's access. Revoking only refresh tokens left the intruder's access
    // token working for the rest of its lifetime.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (stale_token, _, _) = register_user(&app, "pwrev", "pwrev@mailbox.dev", "Pass1234").await;
    let (active_token, _) = login_user(&app, "pwrev@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::patch()
        .uri("/api/auth/password")
        .insert_header(("Authorization", format!("Bearer {active_token}")))
        .set_json(json!({
            "current_password": "Pass1234",
            "new_password": "Pass5678"
        }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    // Every access token the account held, including the one that made the
    // change, is refused. A password change signs the whole account out.
    for token in [stale_token, active_token] {
        let req = actix_test::TestRequest::get()
            .uri("/api/auth/me")
            .insert_header(("Authorization", format!("Bearer {token}")))
            .peer_addr(peer_addr())
            .to_request();
        assert_eq!(actix_test::call_service(&app, req).await.status(), 401);
    }

    // Signing in again with the new password works, and its token is accepted:
    // the account-wide cutoff must not outlive the tokens it was meant to cut.
    let (fresh_token, _) = login_user(&app, "pwrev@mailbox.dev", "Pass5678").await;
    let req = actix_test::TestRequest::get()
        .uri("/api/auth/me")
        .insert_header(("Authorization", format!("Bearer {fresh_token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn rotating_a_session_keeps_its_identity_so_revocation_still_reaches_it() {
    // The access token carries the refresh family, not the individual refresh
    // token. If rotation minted a new identity, a token refreshed after a
    // revocation was recorded would slip past the check — which is exactly the
    // move an attacker holding a stolen refresh token would make.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (_, refresh, _) = register_user(&app, "rotrev", "rotrev@mailbox.dev", "Pass1234").await;

    // Rotate once: new access token, same session.
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/refresh")
        .set_json(json!({ "refresh_token": refresh }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let rotated_refresh = refresh_cookie_from_response(&resp);
    let body: Value = actix_test::read_body_json(resp).await;
    let rotated_token = body["access_token"].as_str().unwrap().to_string();

    // Signing out with the rotated refresh token ends the session.
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/logout")
        .set_json(json!({ "refresh_token": rotated_refresh }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    // The access token issued by that rotation is refused too.
    let req = actix_test::TestRequest::get()
        .uri("/api/auth/me")
        .insert_header(("Authorization", format!("Bearer {rotated_token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 401);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn revocations_survive_a_process_restart() {
    // The cache is in-process, so without the table behind it a restart would
    // silently un-revoke everything revoked in the preceding hour — at exactly
    // the moment an operator is most likely to restart, which is right after
    // handling an incident. Simulate the restart by clearing the cache and
    // rebuilding it from the database, which is what startup does.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (token, _, _) = register_user(&app, "restartrev", "restart@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/sessions/logout-all")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    cinetrack::services::revocation::clear_cache_for_test();
    // With the cache empty and nothing reloaded, the token would be accepted
    // again — the exact regression this test exists to catch.
    let req = actix_test::TestRequest::get()
        .uri("/api/auth/me")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(
        actix_test::call_service(&app, req).await.status(),
        200,
        "precondition: an empty cache accepts the token, so the reload below is what matters"
    );

    let loaded = cinetrack::services::revocation::load(&pool)
        .await
        .expect("reload revocations");
    assert!(loaded > 0, "the revocation must have been persisted");

    let req = actix_test::TestRequest::get()
        .uri("/api/auth/me")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 401);

    // Leave the shared cache clean for whatever test runs next.
    cinetrack::services::revocation::clear_cache_for_test();
}

// ── Access Control Tests ──────────────────────────────────────

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_tracking_requires_auth() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let req = actix_test::TestRequest::get()
        .uri("/api/tracking")
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);

    let req = actix_test::TestRequest::post()
        .uri("/api/tracking/lookup")
        .set_json(json!({
            "items": [{ "tmdb_id": 1, "media_type": "movie" }]
        }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn library_filters_sorts_and_facets_describe_the_same_list() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) = register_user(
        &app,
        "libraryfilters",
        "libraryfilters@mailbox.dev",
        "Pass1234",
    )
    .await;
    let user_id = Uuid::parse_str(&user_id).unwrap();
    let (_, _, other_id) =
        register_user(&app, "otherlibrary", "otherlibrary@mailbox.dev", "Pass1234").await;
    let other_id = Uuid::parse_str(&other_id).unwrap();

    struct Entry {
        tmdb_id: i32,
        media_type: &'static str,
        title: &'static str,
        original_title: Option<&'static str>,
        genres: Option<Value>,
        language: Option<&'static str>,
        release: Option<&'static str>,
        status: &'static str,
        rating: Option<i16>,
        favorite: bool,
        /// How long ago it was added (in days) and last changed (in hours).
        age: i32,
    }
    let entry = |tmdb_id, media_type, title, genres: Value, language, release, status| Entry {
        tmdb_id,
        media_type,
        title,
        original_title: None,
        genres: Some(genres),
        language: Some(language),
        release: Some(release),
        status,
        rating: None,
        favorite: false,
        age: tmdb_id - 881000,
    };
    let entries = [
        Entry {
            original_title: Some("呪術廻戦 0"),
            rating: Some(9),
            favorite: true,
            ..entry(
                881001,
                "movie",
                "Jujutsu Kaisen 0",
                json!([{"id": 16, "name": "Animation"}, {"id": 28, "name": "Action"}]),
                "ja",
                "2021-12-24",
                "completed",
            )
        },
        Entry {
            original_title: Some("NARUTO -ナルト-"),
            ..entry(
                881002,
                "tv",
                "Naruto",
                json!([{"id": 16, "name": "Animation"}, {"id": 10759, "name": "Action & Adventure"}]),
                "ja",
                "2002-10-03",
                "watching",
            )
        },
        Entry {
            rating: Some(10),
            ..entry(
                881003,
                "tv",
                "Arcane",
                json!([{"id": 16, "name": "Animation"}, {"id": 10765, "name": "Sci-Fi & Fantasy"}]),
                "en",
                "2021-11-06",
                "completed",
            )
        },
        entry(
            881004,
            "movie",
            "The Holdovers",
            json!([{"id": 18, "name": "Drama"}, {"id": 35, "name": "Comedy"}]),
            "en",
            "2023-10-27",
            "plan_to_watch",
        ),
        entry(
            881005,
            "tv",
            "Shōgun",
            json!([{"id": 18, "name": "Drama"}]),
            "en",
            "2024-02-27",
            "completed",
        ),
        // Refreshed before the language was stored, and with no genres.
        Entry {
            genres: None,
            language: None,
            release: None,
            ..entry(
                881006,
                "movie",
                "Mystery Box",
                json!([]),
                "en",
                "",
                "dropped",
            )
        },
    ];
    for entry in &entries {
        let media_id = sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO media (tmdb_id, media_type, title, original_title, genres, original_language, release_date)
            VALUES ($1, $2, $3, $4, $5, $6, $7::date)
            RETURNING id"#,
        )
        .bind(entry.tmdb_id)
        .bind(entry.media_type)
        .bind(entry.title)
        .bind(entry.original_title)
        .bind(&entry.genres)
        .bind(entry.language)
        .bind(entry.release)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO user_media (user_id, media_id, status, rating, is_favorite, created_at, updated_at)
            VALUES ($1, $2, $3, $4, $5,
                    NOW() - make_interval(days => $6), NOW() - make_interval(hours => $6))"#,
        )
        .bind(user_id)
        .bind(media_id)
        .bind(entry.status)
        .bind(entry.rating)
        .bind(entry.favorite)
        .bind(entry.age)
        .execute(&pool)
        .await
        .unwrap();
    }
    // Known in Romanian by a name the list does not show.
    sqlx::query(
        r#"INSERT INTO media_title_aliases (media_id, kind, language_code, region_code, title)
        SELECT id, 'translation', 'ro', '', 'Cei rămași în urmă' FROM media WHERE tmdb_id = 881004"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    // Someone else's anime stays theirs.
    sqlx::query(
        r#"WITH other AS (
            INSERT INTO media (tmdb_id, media_type, title, genres, original_language)
            VALUES (881099, 'tv', 'One Piece', '[{"id": 16, "name": "Animation"}]', 'ja')
            RETURNING id
        )
        INSERT INTO user_media (user_id, media_id, status, is_favorite)
        SELECT $1, id, 'completed', TRUE FROM other"#,
    )
    .bind(other_id)
    .execute(&pool)
    .await
    .unwrap();

    let get = |uri: String| {
        actix_test::TestRequest::get()
            .uri(&uri)
            .insert_header(("Authorization", format!("Bearer {token}")))
            .peer_addr(peer_addr())
            .to_request()
    };
    macro_rules! titles_for {
        ($query:expr) => {{
            let resp =
                actix_test::call_service(&app, get(format!("/api/tracking?{}", $query))).await;
            assert_eq!(resp.status(), 200, "{}", $query);
            let body: Value = actix_test::read_body_json(resp).await;
            body.as_array()
                .unwrap()
                .iter()
                .map(|item| item["title"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        }};
    }

    // The default order is still the last change first, and an old client's
    // query still means what it did.
    assert_eq!(
        titles_for!("page=1&limit=100"),
        [
            "Jujutsu Kaisen 0",
            "Naruto",
            "Arcane",
            "The Holdovers",
            "Shōgun",
            "Mystery Box"
        ]
    );
    assert_eq!(
        titles_for!("status=completed&page=1&limit=100"),
        ["Jujutsu Kaisen 0", "Arcane", "Shōgun"]
    );
    // Anime is Animation in Japanese: Arcane is animated, in English.
    assert_eq!(titles_for!("genre=anime"), ["Jujutsu Kaisen 0", "Naruto"]);
    assert_eq!(
        titles_for!("genre=16"),
        ["Jujutsu Kaisen 0", "Naruto", "Arcane"]
    );
    assert_eq!(titles_for!("genre=16&media_type=tv"), ["Naruto", "Arcane"]);
    assert_eq!(
        titles_for!("genre=anime&status=completed"),
        ["Jujutsu Kaisen 0"]
    );
    assert_eq!(titles_for!("favorite=true"), ["Jujutsu Kaisen 0"]);
    // Any name the title is known by, typed without its accents.
    assert_eq!(titles_for!("q=ramasi"), ["The Holdovers"]);
    assert_eq!(titles_for!("q=SHOGUN"), ["Shōgun"]);
    assert_eq!(titles_for!("q=%E5%91%AA%E8%A1%93"), ["Jujutsu Kaisen 0"]);
    assert_eq!(titles_for!("q=%20%20"), titles_for!("page=1"));
    assert!(titles_for!("q=one%20piece").is_empty());

    assert_eq!(
        titles_for!("sort=title"),
        [
            "Arcane",
            "Jujutsu Kaisen 0",
            "Mystery Box",
            "Naruto",
            "Shōgun",
            "The Holdovers"
        ]
    );
    assert_eq!(
        titles_for!("sort=rating"),
        [
            "Arcane",
            "Jujutsu Kaisen 0",
            "Naruto",
            "The Holdovers",
            "Shōgun",
            "Mystery Box"
        ]
    );
    assert_eq!(
        titles_for!("sort=release"),
        [
            "Shōgun",
            "The Holdovers",
            "Jujutsu Kaisen 0",
            "Arcane",
            "Naruto",
            "Mystery Box"
        ]
    );
    assert_eq!(
        titles_for!("sort=added"),
        titles_for!("sort=updated"),
        "added in the same order they last changed"
    );
    assert_eq!(
        titles_for!("sort=title&limit=2&page=2"),
        ["Mystery Box", "Naruto"]
    );

    let resp = actix_test::call_service(&app, get("/api/tracking?genre=anime".into())).await;
    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body[0]["release_date"], "2021-12-24");

    for rejected in [
        "genre=Animation",
        "genre=0",
        "media_type=anime",
        "sort=popularity",
        "favorite=yes",
    ] {
        let resp = actix_test::call_service(&app, get(format!("/api/tracking?{rejected}"))).await;
        assert_eq!(resp.status(), 400, "{rejected}");
        let resp =
            actix_test::call_service(&app, get(format!("/api/tracking/facets?{rejected}"))).await;
        assert_eq!(resp.status(), 400, "facets {rejected}");
    }

    // Each facet counts with every filter but its own, so the number beside
    // a choice is the length of the list that choice gives.
    let resp = actix_test::call_service(
        &app,
        get("/api/tracking/facets?status=completed&language=ro".into()),
    )
    .await;
    assert_eq!(resp.status(), 200);
    let facets: Value = actix_test::read_body_json(resp).await;
    assert_eq!(facets["total"], 3);
    assert_eq!(
        facets["statuses"],
        json!({"completed": 3, "dropped": 1, "plan_to_watch": 1, "watching": 1})
    );
    assert_eq!(facets["media_types"], json!({"movie": 1, "tv": 2}));
    assert_eq!(facets["anime"], 1);
    assert_eq!(facets["favorites"], 1);
    let genres = facets["genres"].as_array().unwrap();
    assert_eq!(genres[0], json!({"id": 16, "name": "Animație", "count": 2}));
    assert!(genres.contains(&json!({"id": 18, "name": "Dramă", "count": 1})));
    assert!(
        genres.iter().all(|genre| genre["id"] != 35),
        "only genres that would show something"
    );

    let resp = actix_test::call_service(&app, get("/api/tracking/facets?genre=anime".into())).await;
    let facets: Value = actix_test::read_body_json(resp).await;
    assert_eq!(facets["total"], 2);
    assert_eq!(facets["statuses"], json!({"completed": 1, "watching": 1}));
    assert_eq!(facets["media_types"], json!({"movie": 1, "tv": 1}));
    assert_eq!(
        facets["anime"], 2,
        "anime counts beside the other genres, not within itself"
    );
    assert_eq!(facets["favorites"], 1);
    assert_eq!(
        facets["genres"][0]["name"], "Animation",
        "English without a language"
    );

    let resp = actix_test::call_service(&app, get("/api/tracking/facets?q=ramasi".into())).await;
    let facets: Value = actix_test::read_body_json(resp).await;
    assert_eq!(facets["total"], 1);
    assert_eq!(facets["statuses"], json!({"plan_to_watch": 1}));

    let resp = actix_test::call_service(
        &app,
        actix_test::TestRequest::get()
            .uri("/api/tracking/facets")
            .peer_addr(peer_addr())
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 401);

    // The export is the same list: same filters, same order, every row.
    sqlx::query(
        r#"INSERT INTO watch_history (user_id, media_id, episode_id)
        SELECT $1, m.id, NULL::uuid FROM media m WHERE m.tmdb_id = 881001
        UNION ALL
        SELECT $1, m.id, NULL::uuid FROM media m WHERE m.tmdb_id = 881001"#,
    )
    .bind(user_id)
    .execute(&pool)
    .await
    .unwrap();
    let resp = actix_test::call_service(
        &app,
        get("/api/tracking/export?genre=16&sort=title&language=ro".into()),
    )
    .await;
    assert_eq!(resp.status(), 200);
    assert_eq!(
        resp.headers().get("content-type").unwrap(),
        "text/csv; charset=utf-8"
    );
    assert!(resp
        .headers()
        .get("content-disposition")
        .unwrap()
        .to_str()
        .unwrap()
        .starts_with("attachment; filename=\"vazute-library-"));
    assert_eq!(resp.headers().get("cache-control").unwrap(), "no-store");
    let body = actix_test::read_body(resp).await;
    let body = std::str::from_utf8(&body).unwrap();
    assert!(body.starts_with('\u{feff}'));
    let lines = body
        .trim_start_matches('\u{feff}')
        .trim_end()
        .split("\r\n")
        .collect::<Vec<_>>();
    assert_eq!(lines.len(), 4, "{body}");
    assert!(lines[0].starts_with("tmdb_id,type,title,original_title,year"));
    assert!(lines[1].starts_with("881003,tv,Arcane,,2021,2021-11-06,completed,10,no"));
    assert!(lines[2].starts_with("881001,movie,Jujutsu Kaisen 0,呪術廻戦 0,2021,"));
    assert!(
        lines[2].contains(",yes,,,,2,Animație; Acțiune,"),
        "{}",
        lines[2]
    );
    assert!(lines[3].starts_with("881002,tv,Naruto,"));
    assert!(lines[3].contains(",0,,Animație; "), "{}", lines[3]);

    let resp =
        actix_test::call_service(&app, get("/api/tracking/export?sort=popularity".into())).await;
    assert_eq!(resp.status(), 400);
    let resp = actix_test::call_service(
        &app,
        actix_test::TestRequest::get()
            .uri("/api/tracking/export")
            .peer_addr(peer_addr())
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 401);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_tracking_lookup_is_complete_beyond_first_list_page() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "lookupuser", "lookup@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();
    const TMDB_BASE: i32 = 1_310_000;

    sqlx::query(
        r#"INSERT INTO media (tmdb_id, media_type, title)
        SELECT $1 + value, 'movie', 'Lookup movie ' || value
        FROM generate_series(1, 150) AS value"#,
    )
    .bind(TMDB_BASE)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO user_media (user_id, media_id, status)
        SELECT $1, id, 'plan_to_watch'
        FROM media WHERE tmdb_id > $2 AND tmdb_id <= $2 + 150"#,
    )
    .bind(user_id)
    .bind(TMDB_BASE)
    .execute(&pool)
    .await
    .unwrap();

    let requested_tmdb_id = TMDB_BASE + 149;
    let req = actix_test::TestRequest::post()
        .uri("/api/tracking/lookup")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({
            "items": [
                { "tmdb_id": requested_tmdb_id, "media_type": "movie" },
                { "tmdb_id": requested_tmdb_id, "media_type": "movie" },
                { "tmdb_id": TMDB_BASE + 999, "media_type": "movie" }
            ]
        }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    let matches = body.as_array().unwrap();
    assert_eq!(
        matches.len(),
        1,
        "duplicates and untracked titles are omitted"
    );
    assert_eq!(matches[0]["tmdb_id"], requested_tmdb_id);
    assert_eq!(matches[0]["status"], "plan_to_watch");
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_tracking_status_transitions_only_record_completions() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "trackmovie", "trackmovie@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();

    let media_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title, runtime_minutes)
        VALUES (991001, 'movie', 'Tracking Test Movie', 120)
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();

    let req = actix_test::TestRequest::post()
        .uri("/api/tracking")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .set_json(json!({
            "tmdb_id": 991001,
            "media_type": "movie",
            "status": "plan_to_watch"
        }))
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 201);
    let body: Value = actix_test::read_body_json(resp).await;
    let tracking_id = body["id"].as_str().unwrap().to_string();
    assert!(body["completed_at"].is_null());

    let req = actix_test::TestRequest::patch()
        .uri(&format!("/api/tracking/{tracking_id}"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .set_json(json!({ "rating": 9, "review": "Very good" }))
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body["rating"], 9);
    assert_eq!(body["review"], "Very good");

    let req = actix_test::TestRequest::patch()
        .uri(&format!("/api/tracking/{tracking_id}"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .set_json(json!({ "is_favorite": true }))
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body["rating"], 9, "omitted rating must be preserved");
    assert_eq!(
        body["review"], "Very good",
        "omitted review must be preserved"
    );

    let req = actix_test::TestRequest::patch()
        .uri(&format!("/api/tracking/{tracking_id}"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .set_json(json!({ "rating": null, "review": null }))
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    assert!(body["rating"].is_null());
    assert!(body["review"].is_null());

    let history_count = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM watch_history WHERE user_id = $1 AND media_id = $2",
    )
    .bind(user_id)
    .bind(media_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(history_count, 0, "planning a title is not a watch event");

    let req = actix_test::TestRequest::patch()
        .uri(&format!("/api/tracking/{tracking_id}"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .set_json(json!({ "status": "completed" }))
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    assert!(body["completed_at"].is_string());

    let history_count = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM watch_history WHERE user_id = $1 AND media_id = $2 AND episode_id IS NULL",
    )
    .bind(user_id)
    .bind(media_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(history_count, 1);

    let req = actix_test::TestRequest::patch()
        .uri(&format!("/api/tracking/{tracking_id}"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .set_json(json!({ "status": "watching" }))
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    assert!(body["completed_at"].is_null());

    let req = actix_test::TestRequest::patch()
        .uri(&format!("/api/tracking/{tracking_id}"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .set_json(json!({ "status": "completed" }))
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let history_count = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM watch_history WHERE user_id = $1 AND media_id = $2",
    )
    .bind(user_id)
    .bind(media_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(history_count, 1, "re-completing must not invent a rewatch");

    let tomorrow = (chrono::Utc::now().date_naive() + chrono::Duration::days(1)).to_string();
    let req = actix_test::TestRequest::patch()
        .uri(&format!("/api/tracking/{tracking_id}"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .set_json(json!({ "completed_at": tomorrow }))
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 400);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_completing_show_records_cached_episodes_idempotently() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "trackshow", "trackshow@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();

    let media_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title, runtime_minutes)
        VALUES (991002, 'tv', 'Tracking Test Show', 45)
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let season_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO seasons (media_id, season_number, name, episode_count)
        VALUES ($1, 1, 'Season 1', 4)
        RETURNING id"#,
    )
    .bind(media_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO episodes
            (season_id, episode_number, name, runtime_minutes, air_date)
        VALUES
            ($1, 1, 'Unknown date', 42, NULL),
            ($1, 2, 'Already aired', 44, CURRENT_DATE - 1),
            ($1, 3, 'Airs today', 45, CURRENT_DATE),
            ($1, 4, 'Future episode', 46, CURRENT_DATE + 1)"#,
    )
    .bind(season_id)
    .execute(&pool)
    .await
    .unwrap();

    let req = actix_test::TestRequest::post()
        .uri("/api/tracking")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .set_json(json!({
            "tmdb_id": 991002,
            "media_type": "tv",
            "status": "completed"
        }))
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 201);
    let body: Value = actix_test::read_body_json(resp).await;
    let tracking_id = body["id"].as_str().unwrap().to_string();

    let counts = sqlx::query_as::<_, (i64, i64)>(
        r#"SELECT
            COUNT(*) FILTER (WHERE episode_id IS NOT NULL),
            COUNT(*) FILTER (WHERE episode_id IS NULL)
        FROM watch_history WHERE user_id = $1 AND media_id = $2"#,
    )
    .bind(user_id)
    .bind(media_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    // Two, not three: 'Already aired' and the pilot. 'Airs today' carries
    // today's date, and an episode's air date has to have fully elapsed before
    // it counts as aired — see the `origin_timezone` migration.
    assert_eq!(counts, (2, 0));

    let future_watches = sqlx::query_scalar::<_, i64>(
        r#"SELECT COUNT(*)
        FROM watch_history history
        JOIN episodes ON episodes.id = history.episode_id
        WHERE history.user_id = $1
          AND history.media_id = $2
          AND NOT episode_has_aired(episodes.air_date, NULL, false)"#,
    )
    .bind(user_id)
    .bind(media_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(future_watches, 0);

    for status in ["watching", "completed"] {
        let req = actix_test::TestRequest::patch()
            .uri(&format!("/api/tracking/{tracking_id}"))
            .insert_header(("Authorization", format!("Bearer {token}")))
            .peer_addr(peer_addr())
            .set_json(json!({ "status": status }))
            .to_request();
        let resp = actix_test::call_service(&app, req).await;
        assert_eq!(resp.status(), 200);
    }

    let history_count = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM watch_history WHERE user_id = $1 AND media_id = $2",
    )
    .bind(user_id)
    .bind(media_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    // Same two episodes as above: re-running the status change is idempotent,
    // and 'Airs today' still has not aired.
    assert_eq!(history_count, 2);

    let uncached_media_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title, runtime_minutes)
        VALUES (991003, 'tv', 'Uncached Tracking Test Show', 30)
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let req = actix_test::TestRequest::post()
        .uri("/api/tracking")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .set_json(json!({
            "tmdb_id": 991003,
            "media_type": "tv",
            "status": "completed"
        }))
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 201);

    let marker_count = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM watch_history WHERE user_id = $1 AND media_id = $2 AND episode_id IS NULL",
    )
    .bind(user_id)
    .bind(uncached_media_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(marker_count, 1);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_history_requires_auth() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let req = actix_test::TestRequest::get()
        .uri("/api/history")
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_history_lists_manual_rewatches_with_episode_context() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, _) = register_user(
        &app,
        "historycontext",
        "historycontext@mailbox.dev",
        "Pass1234",
    )
    .await;

    let media_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO media (id, tmdb_id, media_type, title) VALUES ($1, 771001, 'tv', 'History Show')",
    )
    .bind(media_id)
    .execute(&pool)
    .await
    .unwrap();
    let season_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO seasons (id, media_id, season_number, name) VALUES ($1, $2, 3, 'Season 3')",
    )
    .bind(season_id)
    .bind(media_id)
    .execute(&pool)
    .await
    .unwrap();
    let episode_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO episodes (id, season_id, episode_number, name) VALUES ($1, $2, 7, 'Again')",
    )
    .bind(episode_id)
    .bind(season_id)
    .execute(&pool)
    .await
    .unwrap();

    for watched_at in ["2026-07-10T20:00:00Z", "2026-07-12T20:00:00Z"] {
        let req = actix_test::TestRequest::post()
            .uri("/api/history")
            .insert_header(("Authorization", format!("Bearer {token}")))
            .set_json(json!({
                "media_id": media_id,
                "episode_id": episode_id,
                "watched_at": watched_at
            }))
            .peer_addr(peer_addr())
            .to_request();
        assert_eq!(actix_test::call_service(&app, req).await.status(), 201);
    }

    let req = actix_test::TestRequest::get()
        .uri("/api/history?limit=20&page=1")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let response: Value =
        actix_test::read_body_json(actix_test::call_service(&app, req).await).await;
    let items = response.as_array().unwrap();
    assert_eq!(items.len(), 2, "rewatches remain separate history events");
    assert_eq!(items[0]["tmdb_id"], 771001);
    assert_eq!(items[0]["season_number"], 3);
    assert_eq!(items[0]["episode_number"], 7);
    assert_eq!(items[0]["episode_name"], "Again");
    assert_eq!(items[0]["watched_at"], "2026-07-12T20:00:00Z");
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_persistent_storage_quotas_release_deleted_slots() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "storagequota", "storagequota@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();
    let tracking_max = cinetrack::services::quota::MAX_TRACKING_ITEMS_PER_USER;
    let history_max = cinetrack::services::quota::MAX_HISTORY_EVENTS_PER_USER;
    const TMDB_BASE: i32 = 1_200_000;

    sqlx::query(
        r#"INSERT INTO media (tmdb_id, media_type, title)
        SELECT $1 + value::integer, 'movie', 'Quota movie ' || value
        FROM generate_series(1, $2::bigint) AS value"#,
    )
    .bind(TMDB_BASE)
    .bind(tracking_max + 2)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO user_media (user_id, media_id, status)
        SELECT $1, id, 'plan_to_watch'
        FROM media
        WHERE tmdb_id > $2 AND tmdb_id <= $2 + $3::integer"#,
    )
    .bind(user_id)
    .bind(TMDB_BASE)
    .bind(i32::try_from(tracking_max).unwrap())
    .execute(&pool)
    .await
    .unwrap();

    let existing_tmdb_id = TMDB_BASE + 1;
    let new_tmdb_id = TMDB_BASE + i32::try_from(tracking_max).unwrap() + 1;
    let second_new_tmdb_id = new_tmdb_id + 1;
    let req = actix_test::TestRequest::post()
        .uri("/api/tracking")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .set_json(json!({
            "tmdb_id": new_tmdb_id,
            "media_type": "movie",
            "status": "plan_to_watch"
        }))
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 409);

    let req = actix_test::TestRequest::post()
        .uri("/api/tracking")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .set_json(json!({
            "tmdb_id": existing_tmdb_id,
            "media_type": "movie",
            "status": "watching"
        }))
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 201, "updates remain allowed at the quota");

    let tracking_id = sqlx::query_scalar::<_, Uuid>(
        r#"SELECT um.id FROM user_media um
        JOIN media m ON m.id = um.media_id
        WHERE um.user_id = $1 AND m.tmdb_id = $2 AND m.media_type = 'movie'"#,
    )
    .bind(user_id)
    .bind(existing_tmdb_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let req = actix_test::TestRequest::delete()
        .uri(&format!("/api/tracking/{tracking_id}"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let first_req = actix_test::TestRequest::post()
        .uri("/api/tracking")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .set_json(json!({
            "tmdb_id": new_tmdb_id,
            "media_type": "movie",
            "status": "plan_to_watch"
        }))
        .to_request();
    let second_req = actix_test::TestRequest::post()
        .uri("/api/tracking")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .set_json(json!({
            "tmdb_id": second_new_tmdb_id,
            "media_type": "movie",
            "status": "plan_to_watch"
        }))
        .to_request();
    let (first_resp, second_resp) = futures_util::future::join(
        actix_test::call_service(&app, first_req),
        actix_test::call_service(&app, second_req),
    )
    .await;
    let tracking_statuses = [first_resp.status(), second_resp.status()];
    assert_eq!(
        tracking_statuses
            .iter()
            .filter(|status| status.as_u16() == 201)
            .count(),
        1,
        "exactly one concurrent title can claim the released slot"
    );
    assert_eq!(
        tracking_statuses
            .iter()
            .filter(|status| status.as_u16() == 409)
            .count(),
        1,
        "the competing title must be rejected at the quota"
    );

    let tracking_count =
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM user_media WHERE user_id = $1")
            .bind(user_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(tracking_count, tracking_max);

    let history_media_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM media WHERE tmdb_id = $1 AND media_type = 'movie'",
    )
    .bind(new_tmdb_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO watch_history (user_id, media_id, watched_at)
        SELECT $1, $2, NOW() FROM generate_series(1, $3::bigint)"#,
    )
    .bind(user_id)
    .bind(history_media_id)
    .bind(history_max)
    .execute(&pool)
    .await
    .unwrap();

    let req = actix_test::TestRequest::post()
        .uri("/api/history")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .set_json(json!({ "media_id": history_media_id }))
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 409);

    let history_id =
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM watch_history WHERE user_id = $1 LIMIT 1")
            .bind(user_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let req = actix_test::TestRequest::delete()
        .uri(&format!("/api/history/{history_id}"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let first_req = actix_test::TestRequest::post()
        .uri("/api/history")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .set_json(json!({ "media_id": history_media_id }))
        .to_request();
    let second_req = actix_test::TestRequest::post()
        .uri("/api/history")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .set_json(json!({ "media_id": history_media_id }))
        .to_request();
    let (first_resp, second_resp) = futures_util::future::join(
        actix_test::call_service(&app, first_req),
        actix_test::call_service(&app, second_req),
    )
    .await;
    let history_statuses = [first_resp.status(), second_resp.status()];
    assert_eq!(
        history_statuses
            .iter()
            .filter(|status| status.as_u16() == 201)
            .count(),
        1,
        "exactly one concurrent history event can claim the released slot"
    );
    assert_eq!(
        history_statuses
            .iter()
            .filter(|status| status.as_u16() == 409)
            .count(),
        1,
        "the competing history event must be rejected at the quota"
    );

    let history_count =
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM watch_history WHERE user_id = $1")
            .bind(user_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(history_count, history_max);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_import_requires_auth() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let boundary = "cinetrack-import-boundary";
    let payload = format!(
        "--{boundary}\r\n\
         Content-Disposition: form-data; name=\"movies\"; filename=\"movies.json\"\r\n\
         Content-Type: application/json\r\n\r\n\
         []\r\n\
         --{boundary}--\r\n"
    );

    let req = actix_test::TestRequest::post()
        .uri("/api/import/tvtime")
        .insert_header((
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        ))
        .peer_addr(peer_addr())
        .set_payload(payload)
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_import_job_reservation_is_atomic() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "importuser", "importuser@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();
    sqlx::query("INSERT INTO import_jobs (user_id, status) VALUES ($1, 'completed')")
        .bind(user_id)
        .execute(&pool)
        .await
        .unwrap();

    let boundary = "cinetrack-import-boundary";
    let payload = format!(
        "--{boundary}\r\n\
         Content-Disposition: form-data; name=\"movies\"; filename=\"movies.json\"\r\n\
         Content-Type: application/json\r\n\r\n\
         [{{\"id\": {{\"imdb\": \"-1\"}}, \"title\": \"Import Test\"}}]\r\n\
         --{boundary}--\r\n"
    );
    let req = actix_test::TestRequest::post()
        .uri("/api/import/tvtime")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .insert_header((
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        ))
        .peer_addr(peer_addr())
        .set_payload(payload)
        .to_request();
    let resp = actix_test::call_service(&app, req).await;

    assert_eq!(resp.status(), 409);
    let job_count = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM import_jobs WHERE user_id = $1 AND status IN ('pending', 'running', 'completed')",
    )
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(job_count, 1);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_lists_requires_auth() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let req = actix_test::TestRequest::get()
        .uri("/api/lists/me")
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_stats_requires_auth() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let req = actix_test::TestRequest::get()
        .uri("/api/stats/me")
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_wrapped_year_scoped_recap() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (token, _, user_id_str) =
        register_user(&app, "wrapped", "wrapped@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id_str).unwrap();

    let movie_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title, runtime_minutes, genres)
        VALUES (881001, 'movie', 'Wrapped Movie', 120, '[{"name": "Action"}]')
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let show_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title, runtime_minutes, genres)
        VALUES (881002, 'tv', 'Wrapped Show', 30, '[{"name": "Drama"}]')
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();

    for (media_id, watched_at) in [
        (movie_id, "2023-03-15T20:00:00Z"),
        (show_id, "2023-06-01T20:00:00Z"),
        (show_id, "2023-06-02T20:00:00Z"), // consecutive day → streak of 2
        (show_id, "2023-07-10T20:00:00Z"),
        (movie_id, "2024-01-05T20:00:00Z"), // different year → excluded from 2023
    ] {
        sqlx::query(
            "INSERT INTO watch_history (user_id, media_id, watched_at) VALUES ($1, $2, $3::timestamptz)",
        )
        .bind(user_id)
        .bind(media_id)
        .bind(watched_at)
        .execute(&pool)
        .await
        .unwrap();
    }

    let req = actix_test::TestRequest::get()
        .uri("/api/stats/me/wrapped?year=2023")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;

    assert_eq!(body["year"], 2023);
    assert_eq!(body["total_watches"], 4); // the 2024 event is excluded
    assert_eq!(body["movies_watched"], 1);
    assert_eq!(body["episodes_watched"], 3);
    assert_eq!(body["distinct_titles"], 2);
    assert_eq!(body["total_hours"], 3.5); // (120 + 3*30) / 60
    assert_eq!(body["longest_streak"], 2);
    assert_eq!(body["first_watch"], "2023-03-15");
    assert_eq!(body["last_watch"], "2023-07-10");

    // Most-watched title first.
    assert_eq!(body["top_shows"][0]["title"], "Wrapped Show");
    assert_eq!(body["top_shows"][0]["count"], 3);
    assert_eq!(body["top_shows"][1]["title"], "Wrapped Movie");

    // Full 12-month series with June carrying two events.
    let monthly = body["monthly"].as_array().unwrap();
    assert_eq!(monthly.len(), 12);
    let june = monthly.iter().find(|m| m["month"] == 6).unwrap();
    assert_eq!(june["count"], 2);

    // Genres counted once per distinct title.
    let genres: Vec<&str> = body["top_genres"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["genre"].as_str().unwrap())
        .collect();
    assert!(genres.contains(&"Action") && genres.contains(&"Drama"));
}

/// Insert `count` watches of one title at the same moment, the way marking a
/// season or a whole series does.
async fn insert_watches(pool: &PgPool, user_id: Uuid, media_id: Uuid, at: &str, count: i32) {
    sqlx::query(
        r#"INSERT INTO watch_history (user_id, media_id, watched_at)
        SELECT $1, $2, $3::timestamptz FROM generate_series(1, $4)"#,
    )
    .bind(user_id)
    .bind(media_id)
    .bind(at)
    .bind(count)
    .execute(pool)
    .await
    .unwrap();
}

async fn insert_recap_title(
    pool: &PgPool,
    tmdb_id: i32,
    media_type: &str,
    title: &str,
    language: &str,
) -> Uuid {
    sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title, runtime_minutes, genres, original_language)
        VALUES ($1, $2, $3, 60, '[{"name": "Drama"}]', $4)
        RETURNING id"#,
    )
    .bind(tmdb_id)
    .bind(media_type)
    .bind(title)
    .bind(language)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Filling in an old series puts every episode on today. A day nobody could
/// have watched is left out of every figure, and the figures still agree.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_recap_leaves_out_days_that_hold_more_than_anyone_could_watch() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "recapper", "recapper@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();

    let show = insert_recap_title(&pool, 883001, "tv", "Watched Show", "ja").await;
    let old = insert_recap_title(&pool, 883002, "tv", "Filled In Show", "en").await;
    let film = insert_recap_title(&pool, 883003, "movie", "Watched Film", "en").await;
    // Animation is anime when it was made in Japanese, and only then.
    for media in [show, film] {
        sqlx::query(
            r#"UPDATE media SET genres = '[{"id": 16, "name": "Animation"}]' WHERE id = $1"#,
        )
        .bind(media)
        .execute(&pool)
        .await
        .unwrap();
    }

    // Seventeen hours on one day, then sixteen, which is still allowed.
    insert_watches(&pool, user_id, old, "2023-02-01T12:00:00Z", 17).await;
    insert_watches(&pool, user_id, show, "2023-05-06T20:00:00Z", 16).await;
    insert_watches(&pool, user_id, film, "2023-05-07T20:00:00Z", 1).await;
    for media in [show, old] {
        sqlx::query(
            r#"INSERT INTO user_media (user_id, media_id, status, completed_at)
            VALUES ($1, $2, 'completed', '2023-05-06')"#,
        )
        .bind(user_id)
        .bind(media)
        .execute(&pool)
        .await
        .unwrap();
    }

    let req = actix_test::TestRequest::get()
        .uri("/api/stats/me/wrapped?year=2023")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;

    assert_eq!(body["backfilled_watches"], 17);
    assert_eq!(body["total_watches"], 17);
    assert_eq!(body["total_hours"], 17.0);
    assert_eq!(body["distinct_titles"], 2);
    let monthly: i64 = body["monthly"]
        .as_array()
        .unwrap()
        .iter()
        .map(|month| month["count"].as_i64().unwrap())
        .sum();
    assert_eq!(monthly, 17);
    assert_eq!(body["top_shows"].as_array().unwrap().len(), 2);
    assert_eq!(body["top_shows"][0]["title"], "Watched Show");
    assert_eq!(
        body["top_genres"],
        json!([{"genre": "Animation", "count": 1}, {"genre": "Anime", "count": 1}])
    );

    assert_eq!(body["busiest_day"]["date"], "2023-05-06");
    assert_eq!(body["busiest_day"]["count"], 16);
    assert_eq!(body["busiest_day"]["hours"], 16.0);
    assert_eq!(body["peak_weekday"], 6); // a Saturday
    assert_eq!(body["peak_hour"], 20);
    // The filled-in series was completed that year too, but not watched.
    assert_eq!(body["shows_completed"], 1);
    assert_eq!(body["language_count"], 2);
    assert_eq!(body["longest_streak"], 2);
}

/// The link is off until asked for, says no name until asked to, and stops
/// answering, in every form, once switched off.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_recap_link_shows_only_what_its_owner_switched_on() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) = register_user(&app, "sharer", "sharer@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();
    let (other_token, _, _) =
        register_user(&app, "bystander", "bystander@mailbox.dev", "Pass1234").await;
    let film = insert_recap_title(&pool, 884001, "movie", "Shared Film", "en").await;
    let old = insert_recap_title(&pool, 884002, "tv", "Filled In Show", "en").await;
    insert_watches(&pool, user_id, film, "2023-05-07T20:00:00Z", 1).await;
    insert_watches(&pool, user_id, old, "2023-02-01T12:00:00Z", 30).await;

    macro_rules! send {
        ($method:ident, $uri:expr, $token:expr) => {{
            let req = actix_test::TestRequest::$method()
                .uri($uri)
                .insert_header(("Authorization", format!("Bearer {}", $token)))
                .peer_addr(peer_addr())
                .to_request();
            actix_test::call_service(&app, req).await
        }};
    }
    macro_rules! visit {
        ($uri:expr) => {{
            let req = actix_test::TestRequest::get()
                .uri($uri)
                .peer_addr(peer_addr())
                .to_request();
            actix_test::call_service(&app, req).await
        }};
    }
    macro_rules! share {
        ($body:expr) => {{
            let req = actix_test::TestRequest::put()
                .uri("/api/stats/me/wrapped/share")
                .insert_header(("Authorization", format!("Bearer {token}")))
                .peer_addr(peer_addr())
                .set_json($body)
                .to_request();
            actix_test::call_service(&app, req).await
        }};
    }
    const SHARE: &str = "/api/stats/me/wrapped/share?year=2023";

    let resp = send!(get, SHARE, token);
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    assert!(body.is_null(), "nothing is shared until asked for");

    assert_eq!(share!(json!({"year": 1700})).status(), 400);
    assert_eq!(
        share!(json!({"year": 2023, "utc_offset_minutes": 5000})).status(),
        400
    );

    let resp = share!(json!({"year": 2023, "utc_offset_minutes": 120, "locale": "ro"}));
    assert_eq!(resp.status(), 200);
    let created: Value = actix_test::read_body_json(resp).await;
    let id = created["id"].as_str().unwrap().to_string();
    assert_eq!(created["show_username"], false);

    let public = format!("/api/recaps/{id}");
    let resp = visit!(&public);
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.headers().get("Cache-Control").unwrap(), "no-store");
    let body: Value = actix_test::read_body_json(resp).await;
    assert!(body["username"].is_null());
    assert_eq!(body["recap"]["total_watches"], 1);
    assert_eq!(body["recap"]["backfilled_watches"], 0);
    assert!(!body.to_string().contains("sharer"));
    assert!(!body.to_string().contains(&user_id.to_string()));

    // Asking for the name keeps the address that was already sent.
    let resp = share!(json!({"year": 2023, "show_username": true}));
    let changed: Value = actix_test::read_body_json(resp).await;
    assert_eq!(changed["id"], created["id"]);
    let body: Value = actix_test::read_body_json(visit!(&public)).await;
    assert_eq!(body["username"], "sharer");

    let preview = format!("{public}/preview.png");
    let resp = visit!(&preview);
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.headers().get("Content-Type").unwrap(), "image/png");
    let png = actix_test::read_body(resp).await;
    assert!(png.starts_with(b"\x89PNG"));

    // Somebody else switching off their own link leaves this one alone.
    assert_eq!(send!(delete, SHARE, other_token).status(), 204);
    assert_eq!(visit!(&public).status(), 200);

    assert_eq!(send!(delete, SHARE, token).status(), 204);
    assert_eq!(visit!(&public).status(), 404);
    assert_eq!(visit!(&preview).status(), 404);

    // Switched on again, it is a new address: the old one stays dead.
    let resp = share!(json!({"year": 2023}));
    let again: Value = actix_test::read_body_json(resp).await;
    assert_ne!(again["id"], created["id"]);
    assert_eq!(visit!(&public).status(), 404);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_recap_card_is_the_members_own_picture() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) = register_user(&app, "carder", "carder@mailbox.dev", "Pass1234").await;
    let film = insert_recap_title(&pool, 885001, "movie", "Card Film", "en").await;
    insert_watches(
        &pool,
        Uuid::parse_str(&user_id).unwrap(),
        film,
        "2023-05-07T20:00:00Z",
        1,
    )
    .await;

    let card = |year: i32| {
        actix_test::TestRequest::get()
            .uri(&format!(
                "/api/stats/me/wrapped/card.png?year={year}&lang=ro"
            ))
            .peer_addr(peer_addr())
    };
    let resp = actix_test::call_service(&app, card(2023).to_request()).await;
    assert_eq!(resp.status(), 401);

    let signed_in = ("Authorization", format!("Bearer {token}"));
    let resp = actix_test::call_service(
        &app,
        card(2023).insert_header(signed_in.clone()).to_request(),
    )
    .await;
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.headers().get("Content-Type").unwrap(), "image/png");
    assert_eq!(
        resp.headers().get("Cache-Control").unwrap(),
        "private, no-store"
    );

    // Nothing watched, nothing to draw.
    let resp =
        actix_test::call_service(&app, card(2022).insert_header(signed_in).to_request()).await;
    assert_eq!(resp.status(), 404);
}

/// A picture of a title or an episode is drawn for whoever is signed in, from
/// what the catalogue holds, and is kept by nobody.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_title_and_episode_cards_are_drawn_for_the_member_who_asks() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) = register_user(&app, "sender", "sender@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();
    let show = insert_recap_title(&pool, 886001, "tv", "Card Show", "ja").await;
    sqlx::query(
        r#"INSERT INTO user_media (user_id, media_id, status, rating, completed_at)
        VALUES ($1, $2, 'completed', 9, '2023-05-06')"#,
    )
    .bind(user_id)
    .bind(show)
    .execute(&pool)
    .await
    .unwrap();
    let episode = sqlx::query_scalar::<_, Uuid>(
        r#"WITH season AS (
            INSERT INTO seasons (media_id, season_number, name, episode_count)
            VALUES ($1, 1, 'Season 1', 1) RETURNING id
        )
        INSERT INTO episodes (season_id, episode_number, name, air_date)
        SELECT id, 1, 'The Start', '2023-05-01' FROM season RETURNING id"#,
    )
    .bind(show)
    .fetch_one(&pool)
    .await
    .unwrap();

    let get = |path: &str| {
        actix_test::TestRequest::get()
            .uri(&format!("/api/media/{path}"))
            .peer_addr(peer_addr())
    };
    let bearer = ("Authorization", format!("Bearer {token}"));
    let title = "886001/card.png?type=tv&lang=ro&language=ro-RO".to_string();
    let episode_card = format!("episodes/{episode}/card.png?lang=en");

    for path in [&title, &episode_card] {
        let resp = actix_test::call_service(&app, get(path).to_request()).await;
        assert_eq!(resp.status(), 401, "{path}");

        let req = get(path).insert_header(bearer.clone()).to_request();
        let resp = actix_test::call_service(&app, req).await;
        assert_eq!(resp.status(), 200, "{path}");
        assert_eq!(resp.headers().get("Content-Type").unwrap(), "image/png");
        assert_eq!(
            resp.headers().get("Cache-Control").unwrap(),
            "private, no-store"
        );
        let png = actix_test::read_body(resp).await;
        assert_eq!(&png[..4], b"\x89PNG");
    }

    // The same number names a film nobody here has opened, and an episode that
    // does not exist has no picture.
    for path in [
        "886001/card.png?type=movie".to_string(),
        format!("episodes/{}/card.png", Uuid::new_v4()),
    ] {
        let req = get(&path).insert_header(bearer.clone()).to_request();
        let resp = actix_test::call_service(&app, req).await;
        assert_eq!(resp.status(), 404, "{path}");
    }
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_stats_count_events_rewatches_and_completed_show_gaps() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "statsuser", "statsuser@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();

    let show_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title, runtime_minutes, genres)
        VALUES (992001, 'tv', 'Completed Stats Show', 45, '[{"id": 1, "name": "Drama"}]')
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let season_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO seasons (media_id, season_number, name, episode_count)
        VALUES ($1, 1, 'Season 1', 3)
        RETURNING id"#,
    )
    .bind(show_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let episode_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO episodes (season_id, episode_number, name, runtime_minutes)
        VALUES ($1, 1, 'Episode 1', 40)
        RETURNING id"#,
    )
    .bind(season_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let planned_show_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title, runtime_minutes, genres)
        VALUES (992002, 'tv', 'Planned Stats Show', 30, '[{"id": 2, "name": "Comedy"}]')
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let movie_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title, runtime_minutes, genres)
        VALUES (992003, 'movie', 'Completed Stats Movie', 120, '[{"id": 3, "name": "Action"}]')
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();

    sqlx::query(
        r#"INSERT INTO user_media
            (user_id, media_id, status, started_at, completed_at, updated_at)
        VALUES
            ($1, $2, 'completed', '2026-02-01', '2026-02-03', '2026-02-03T08:00:00Z'),
            ($1, $3, 'plan_to_watch', NULL, NULL, '2026-02-03T08:00:00Z'),
            ($1, $4, 'completed', '2026-02-03', '2026-02-03', '2026-02-03T08:00:00Z')"#,
    )
    .bind(user_id)
    .bind(show_id)
    .bind(planned_show_id)
    .bind(movie_id)
    .execute(&pool)
    .await
    .unwrap();

    sqlx::query(
        r#"INSERT INTO watch_history (user_id, media_id, episode_id, watched_at)
        VALUES
            ($1, $2, $3, '2026-02-03T08:00:00Z'),
            ($1, $2, $3, '2026-02-03T09:00:00Z'),
            ($1, $2, NULL, '2026-02-03T10:00:00Z'),
            ($1, $4, NULL, '2026-02-03T11:00:00Z')"#,
    )
    .bind(user_id)
    .bind(show_id)
    .bind(episode_id)
    .bind(movie_id)
    .execute(&pool)
    .await
    .unwrap();

    let req = actix_test::TestRequest::get()
        .uri("/api/stats/me")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let stats: Value = actix_test::read_body_json(resp).await;
    assert_eq!(stats["total_movies"], 1);
    assert_eq!(stats["total_shows"], 1);
    assert_eq!(stats["total_episodes"], 4);
    assert!((stats["total_hours"].as_f64().unwrap() - (290.0 / 60.0)).abs() < 0.000_001);
    assert_eq!(stats["current_streak"], 0);
    assert_eq!(stats["longest_streak"], 1);

    let req = actix_test::TestRequest::get()
        .uri("/api/stats/me/heatmap?year=2026")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let heatmap: Value = actix_test::read_body_json(resp).await;
    assert_eq!(heatmap.as_array().unwrap().len(), 1);
    assert_eq!(heatmap[0]["date"], "2026-02-03");
    assert_eq!(heatmap[0]["count"], 4);

    let req = actix_test::TestRequest::get()
        .uri("/api/stats/me/genres")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let genres: Value = actix_test::read_body_json(resp).await;
    let genre_names: Vec<&str> = genres
        .as_array()
        .unwrap()
        .iter()
        .map(|genre| genre["genre"].as_str().unwrap())
        .collect();
    assert_eq!(genre_names.len(), 2);
    assert!(genre_names.contains(&"Drama"));
    assert!(genre_names.contains(&"Action"));
    assert!(!genre_names.contains(&"Comedy"));

    let req = actix_test::TestRequest::get()
        .uri("/api/stats/me/monthly")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let monthly: Value = actix_test::read_body_json(resp).await;
    assert_eq!(monthly.as_array().unwrap().len(), 1);
    assert_eq!(monthly[0]["month"], "2026-02");
    assert_eq!(monthly[0]["count"], 4);
    assert!((monthly[0]["hours"].as_f64().unwrap() - (245.0 / 60.0)).abs() < 0.000_001);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_media_search_requires_auth() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let req = actix_test::TestRequest::get()
        .uri("/api/media/search?q=test")
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_watch_providers_require_auth_and_serve_from_cache() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    // Unauthenticated access is rejected before any upstream call.
    let req = actix_test::TestRequest::get()
        .uri("/api/media/603/watch-providers?type=movie&region=RO")
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);

    let (token, _, _) = register_user(&app, "wpuser", "wp@mailbox.dev", "Pass1234").await;

    // Seed a fresh cache entry so the handler never contacts TMDB in tests.
    let payload = json!({
        "results": {
            "RO": {
                "link": "https://www.themoviedb.org/movie/603/watch",
                "flatrate": [
                    {"provider_id": 8, "provider_name": "Netflix", "logo_path": "/nf.jpg", "display_priority": 1}
                ],
                "rent": [
                    {"provider_id": 3, "provider_name": "Apple TV", "logo_path": "/apple.jpg", "display_priority": 0}
                ]
            }
        }
    });
    let cache_key = cinetrack::services::tmdb::TmdbService::provider_cache_key(
        "watch_providers",
        &["movie", "603"],
    );
    sqlx::query(
        "INSERT INTO provider_response_cache
            (provider, cache_key, endpoint, payload, fetched_at, expires_at, stale_until)
         VALUES ('tmdb', $1, 'watch/providers', $2, NOW(), NOW() + INTERVAL '1 hour', NOW() + INTERVAL '3 hours')",
    )
    .bind(&cache_key)
    .bind(&payload)
    .execute(&pool)
    .await
    .expect("seed watch providers cache");

    let req = actix_test::TestRequest::get()
        .uri("/api/media/603/watch-providers?type=movie&region=RO")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body["region"], "RO");
    assert_eq!(body["stream"][0]["name"], "Netflix");
    assert_eq!(body["rent"][0]["name"], "Apple TV");
    assert!(body["buy"].as_array().unwrap().is_empty());

    // An unknown region yields empty buckets, not an error.
    let req = actix_test::TestRequest::get()
        .uri("/api/media/603/watch-providers?type=movie&region=JP")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body["region"], "JP");
    assert!(body["stream"].as_array().unwrap().is_empty());
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_media_search_uses_fresh_and_stale_provider_cache() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let upstream = actix_web::rt::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = vec![0_u8; 4096];
        let read = stream.read(&mut request).await.unwrap();
        let request = String::from_utf8_lossy(&request[..read]);
        assert!(request.starts_with("GET /search/movie?"));
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let body = r#"{
            "page": 1,
            "total_pages": 1,
            "total_results": 1,
            "results": [{
                "id": 616161,
                "title": "Cache Me",
                "media_type": "movie",
                "vote_average": 7.4
            }]
        }"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    });

    let pool = setup_pool().await;
    clean_db(&pool).await;
    let mut config = test_config();
    config.tmdb_base_url = format!("http://{address}");
    config.tmdb_timeout_seconds = 1;
    let app = actix_test::init_service(create_app_with_config(pool.clone(), config)).await;
    let (token, _, _) =
        register_user(&app, "searchcache", "searchcache@mailbox.dev", "Pass1234").await;

    let search = |uri: &'static str| {
        actix_test::TestRequest::get()
            .uri(uri)
            .insert_header(("Authorization", format!("Bearer {token}")))
            .peer_addr(peer_addr())
            .to_request()
    };
    let first_request = search("/api/media/search?q=Cache%20Me&type=movie&page=1");
    let concurrent_request = search("/api/media/search?q=cache%20me&type=movie&page=1");
    let (first, concurrent) = futures_util::future::join(
        actix_test::call_service(&app, first_request),
        actix_test::call_service(&app, concurrent_request),
    )
    .await;
    assert_eq!(first.status(), 200);
    assert_eq!(concurrent.status(), 200);
    let body: Value = actix_test::read_body_json(first).await;
    assert_eq!(body["results"][0]["id"], 616161);
    upstream.await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT metadata_level FROM media WHERE tmdb_id = 616161 AND media_type = 'movie'",
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        "summary"
    );

    // Normalization collapses whitespace and case, so this is the same key.
    let fresh = actix_test::call_service(
        &app,
        search("/api/media/search?q=%20cache%20%20me%20&type=movie&page=1"),
    )
    .await;
    assert_eq!(fresh.status(), 200);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM provider_response_cache WHERE endpoint = 'search'",
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        1
    );

    sqlx::query(
        r#"UPDATE provider_response_cache
        SET fetched_at = NOW() - INTERVAL '2 hours',
            expires_at = NOW() - INTERVAL '1 hour',
            stale_until = NOW() + INTERVAL '1 hour'
        WHERE endpoint = 'search'"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    let stale = actix_test::call_service(
        &app,
        search("/api/media/search?q=Cache%20Me&type=movie&page=1"),
    )
    .await;
    assert_eq!(stale.status(), 200);
    let body: Value = actix_test::read_body_json(stale).await;
    assert_eq!(body["results"][0]["title"], "Cache Me");

    let metrics = actix_test::call_service(
        &app,
        actix_test::TestRequest::get()
            .uri("/metrics")
            .peer_addr(peer_addr())
            .to_request(),
    )
    .await;
    assert_eq!(metrics.status(), 200);
    let metrics = String::from_utf8(actix_test::read_body(metrics).await.to_vec()).unwrap();
    assert!(metrics.contains("cinetrack_tmdb_requests_total"));
    assert!(metrics.contains("cinetrack_tmdb_request_duration_seconds"));
    assert!(metrics.contains("cinetrack_tmdb_cache_events_total"));
    let successful_searches = metrics
        .lines()
        .find_map(|line| {
            line.strip_prefix("cinetrack_tmdb_requests_total{endpoint=\"search\",outcome=\"2xx\"} ")
        })
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or_default();
    assert!(successful_searches >= 1.0);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_media_search_does_not_let_fuzzy_catalog_results_hide_provider_matches() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let upstream = actix_web::rt::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = vec![0_u8; 4096];
        let read = stream.read(&mut request).await.unwrap();
        let request = String::from_utf8_lossy(&request[..read]);
        assert!(request.starts_with("GET /search/multi?"));
        assert!(request.contains("language=ro-RO"));
        let body = r#"{
            "page": 1,
            "total_pages": 1,
            "total_results": 1,
            "results": [{
                "id": 205050,
                "name": "Shangri-La Frontier",
                "original_name": "シャングリラ・フロンティア",
                "first_air_date": "2023-10-01",
                "media_type": "tv",
                "vote_average": 8.0
            }]
        }"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    });

    let pool = setup_pool().await;
    clean_db(&pool).await;
    sqlx::query(
        r#"INSERT INTO catalog_external_ids
            (media_type, tmdb_id, adult, video, popularity)
        VALUES
            ('tv', 205050, false, false, 17.0),
            ('tv', 89954, false, false, 20.0)"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO catalog_external_titles (media_type, tmdb_id, title)
        VALUES
            ('tv', 205050, 'シャングリラ・フロンティア'),
            ('tv', 89954, 'Shangri-La')"#,
    )
    .execute(&pool)
    .await
    .unwrap();

    let local = cinetrack::services::catalog::search_local(
        &pool,
        "shangri-la frontier",
        None,
        1,
        Some("ro-RO"),
    )
    .await
    .unwrap();
    assert!(local.results.iter().any(|result| result.id == 89954));
    assert!(!local.results.iter().any(|result| result.id == 205050));

    let mut config = test_config();
    config.tmdb_base_url = format!("http://{address}");
    let app = actix_test::init_service(create_app_with_config(pool.clone(), config)).await;
    let (token, _, _) = register_user(
        &app,
        "searchrelevance",
        "searchrelevance@mailbox.dev",
        "Pass1234",
    )
    .await;
    let request = actix_test::TestRequest::get()
        .uri("/api/media/search?q=shangri-la%20frontier&page=1&language=ro-RO")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let response = actix_test::call_service(&app, request).await;
    assert_eq!(response.status(), 200);
    let body: Value = actix_test::read_body_json(response).await;
    assert_eq!(body["total_results"], 1);
    assert_eq!(body["results"][0]["id"], 205050);
    assert_eq!(body["results"][0]["name"], "Shangri-La Frontier");
    upstream.await.unwrap();
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_local_catalog_search_replaces_unavailable_provider() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let mut config = test_config();
    config.tmdb_base_url = "http://127.0.0.1:9".to_string();
    config.tmdb_timeout_seconds = 1;
    let app = actix_test::init_service(create_app_with_config(pool.clone(), config)).await;
    let (token, _, _) =
        register_user(&app, "localsearch", "localsearch@mailbox.dev", "Pass1234").await;
    sqlx::query(
        r#"INSERT INTO media (tmdb_id, media_type, title, metadata_level)
        SELECT 620000 + value, 'movie', 'Offline Matrix ' || value, 'summary'
        FROM generate_series(1, 20) AS value"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    let fallback_media_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO media (tmdb_id, media_type, title, metadata_level) VALUES (620100, 'movie', 'Fallback Film', 'summary') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO media_title_aliases
            (media_id, kind, language_code, region_code, title)
        VALUES ($1, 'translation', 'ro', 'RO', 'Film de Rezerva')"#,
    )
    .bind(fallback_media_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO catalog_external_ids
            (media_type, tmdb_id, adult, video, popularity)
        VALUES ('tv', 620200, false, false, 999.0)"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO catalog_external_titles (media_type, tmdb_id, title)
        VALUES ('tv', 620200, 'Archive Needle')"#,
    )
    .execute(&pool)
    .await
    .unwrap();

    let request = |query: &'static str| {
        actix_test::TestRequest::get()
            .uri(query)
            .insert_header(("Authorization", format!("Bearer {token}")))
            .peer_addr(peer_addr())
            .to_request()
    };
    let full_page = actix_test::call_service(
        &app,
        request("/api/media/search?q=Offline%20Matrix&type=movie&page=1"),
    )
    .await;
    assert_eq!(full_page.status(), 200);
    let full_page: Value = actix_test::read_body_json(full_page).await;
    assert_eq!(full_page["results"].as_array().unwrap().len(), 20);

    let fallback = actix_test::call_service(
        &app,
        request("/api/media/search?q=Fallback%20Film&type=movie&page=1"),
    )
    .await;
    assert_eq!(fallback.status(), 200);
    let fallback: Value = actix_test::read_body_json(fallback).await;
    assert_eq!(fallback["results"][0]["title"], "Fallback Film");

    let localized = actix_test::call_service(
        &app,
        request("/api/media/search?q=Film%20de%20Rezerva&type=movie&page=1&language=ro-RO"),
    )
    .await;
    assert_eq!(localized.status(), 200);
    let localized: Value = actix_test::read_body_json(localized).await;
    assert_eq!(localized["results"][0]["id"], 620100);
    assert_eq!(localized["results"][0]["title"], "Film de Rezerva");

    let inventory = actix_test::call_service(
        &app,
        request("/api/media/search?q=Archive%20Needle&type=tv&page=1"),
    )
    .await;
    assert_eq!(inventory.status(), 200);
    let inventory: Value = actix_test::read_body_json(inventory).await;
    assert_eq!(inventory["results"].as_array().unwrap().len(), 1);
    assert_eq!(inventory["results"][0]["name"], "Archive Needle");
    assert_eq!(inventory["results"][0]["media_type"], "tv");
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM media WHERE tmdb_id = 620200")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0,
        "catalog-only searches must not inflate the hydrated media cache"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM provider_response_cache")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_local_discovery_personalizes_and_filters_catalog() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "discoveryuser", "discovery@mailbox.dev", "Pass1234").await;

    sqlx::query(
        r#"INSERT INTO media
            (tmdb_id, media_type, title, genres, poster_path, metadata_level,
             tmdb_vote_average)
        VALUES
            (670001, 'movie', 'Tracked Drama',
             '[{"id": 18, "name": "Drama"}]'::jsonb,
             '/tracked.jpg', 'detail', 8.8),
            (670002, 'movie', 'Drama Recommendation',
             '[{"id": 18, "name": "Drama"}]'::jsonb,
             '/drama.jpg', 'detail', 8.2),
            (670003, 'movie', 'Popular Comedy',
             '[{"id": 35, "name": "Comedy"}]'::jsonb,
             '/comedy.jpg', 'detail', 7.9),
            (670004, 'tv', 'Drama Series',
             '[{"id": 18, "name": "Drama"}]'::jsonb,
             '/series.jpg', 'detail', 8.0),
            (670005, 'movie', 'Adult Candidate',
             '[{"id": 18, "name": "Drama"}]'::jsonb,
             '/adult.jpg', 'detail', 9.0),
            (670006, 'movie', 'Video Candidate',
             '[{"id": 18, "name": "Drama"}]'::jsonb,
             '/video.jpg', 'detail', 9.0),
            (670007, 'movie', 'Summary Candidate',
             '[{"id": 18, "name": "Drama"}]'::jsonb,
             '/summary.jpg', 'summary', 9.0),
            (670008, 'movie', 'Posterless Candidate',
             '[{"id": 18, "name": "Drama"}]'::jsonb,
             NULL, 'detail', 9.0)"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO catalog_external_ids
            (media_type, tmdb_id, adult, video, popularity)
        VALUES
            ('movie', 670001, false, false, 100.0),
            ('movie', 670002, false, false, 90.0),
            ('movie', 670003, false, false, 500.0),
            ('tv', 670004, false, false, 80.0),
            ('movie', 670005, true, false, 10000.0),
            ('movie', 670006, false, true, 9000.0),
            ('movie', 670007, false, false, 8000.0),
            ('movie', 670008, false, false, 7000.0)"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO media_title_aliases
            (media_id, kind, language_code, region_code, title)
        SELECT id, 'translation', 'ro', 'RO', 'Alegerea dramatica'
        FROM media
        WHERE tmdb_id = 670002 AND media_type = 'movie'"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO user_media
            (user_id, media_id, status, rating, is_favorite)
        SELECT $1, id, 'completed', 9, TRUE
        FROM media
        WHERE tmdb_id = 670001 AND media_type = 'movie'"#,
    )
    .bind(Uuid::parse_str(&user_id).unwrap())
    .execute(&pool)
    .await
    .unwrap();

    let unauthenticated = actix_test::call_service(
        &app,
        actix_test::TestRequest::get()
            .uri("/api/media/discovery")
            .peer_addr(peer_addr())
            .to_request(),
    )
    .await;
    assert_eq!(unauthenticated.status(), 401);

    let invalid_locale = actix_test::call_service(
        &app,
        actix_test::TestRequest::get()
            .uri("/api/media/discovery?language=romanian")
            .insert_header(("Authorization", format!("Bearer {token}")))
            .peer_addr(peer_addr())
            .to_request(),
    )
    .await;
    assert_eq!(invalid_locale.status(), 400);

    let response = actix_test::call_service(
        &app,
        actix_test::TestRequest::get()
            .uri("/api/media/discovery?language=ro-RO")
            .insert_header(("Authorization", format!("Bearer {token}")))
            .peer_addr(peer_addr())
            .to_request(),
    )
    .await;
    assert_eq!(response.status(), 200);
    let body: Value = actix_test::read_body_json(response).await;
    assert_eq!(body["personalized"], true);
    assert_eq!(body["recommendation_basis"], json!(["Drama"]));

    let recommendations = body["recommendations"].as_array().unwrap();
    let recommendation_ids = recommendations
        .iter()
        .map(|item| item["id"].as_i64().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(recommendation_ids[..2], [670002, 670004]);
    assert_eq!(recommendations[0]["title"], "Alegerea dramatica");
    for excluded in [670001, 670005, 670006, 670007, 670008] {
        assert!(!recommendation_ids.contains(&excluded));
    }

    let popular_movie_ids = body["popular_movies"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_i64().unwrap())
        .collect::<Vec<_>>();
    // 670001 is "Tracked Drama": completed, favourited, rated 9. It used to be
    // asserted here *and* in the exclusion list eight lines above — the same
    // title dropped from recommendations for being tracked and kept in Popular
    // for being popular. That inconsistency was visible on the real site, where
    // a third of both popular rows were shows the member was already watching.
    assert_eq!(popular_movie_ids, [670003, 670002]);
    assert!(
        !popular_movie_ids.contains(&670001),
        "popular must not offer a title the member has already finished"
    );
    let popular_show_ids = body["popular_shows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_i64().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(popular_show_ids, [670004]);

    let (cold_token, _, _) =
        register_user(&app, "newdiscovery", "newdiscovery@mailbox.dev", "Pass1234").await;
    let cold_start = actix_test::call_service(
        &app,
        actix_test::TestRequest::get()
            .uri("/api/media/discovery?language=ro-RO")
            .insert_header(("Authorization", format!("Bearer {cold_token}")))
            .peer_addr(peer_addr())
            .to_request(),
    )
    .await;
    assert_eq!(cold_start.status(), 200);
    let cold_start: Value = actix_test::read_body_json(cold_start).await;
    assert_eq!(cold_start["personalized"], false);
    assert_eq!(cold_start["recommendation_basis"], json!([]));
    assert_eq!(cold_start["recommendations"][0]["id"], 670003);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM provider_response_cache")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_summary_media_is_hydrated_before_detail_response() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let upstream = actix_web::rt::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = vec![0_u8; 4096];
        let read = stream.read(&mut request).await.unwrap();
        let request = String::from_utf8_lossy(&request[..read]);
        assert!(request.starts_with("GET /movie/630001?"));
        assert!(request.contains("append_to_response=alternative_titles%2Ctranslations"));
        let body = r#"{
            "id": 630001,
            "title": "Hydrated Film",
            "overview": "Complete detail",
            "release_date": "2026-07-13",
            "status": "Released",
            "genres": [],
            "runtime": 101,
            "vote_average": 8.1,
            "alternative_titles": {
                "titles": [{"iso_3166_1": "RO", "title": "Filmul Hidratat"}]
            },
            "translations": {
                "translations": [{
                    "iso_3166_1": "RO",
                    "iso_639_1": "ro",
                    "data": {"title": "Film Hidratat", "overview": "Detaliu complet"}
                }, {
                    "iso_3166_1": "DE",
                    "iso_639_1": "de",
                    "data": {"title": "Hydrierter Film", "overview": "Vollständig"}
                }]
            }
        }"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    });

    let pool = setup_pool().await;
    clean_db(&pool).await;
    sqlx::query(
        "INSERT INTO media (tmdb_id, media_type, title, metadata_level) VALUES (630001, 'movie', 'Hydrated Film', 'summary')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let mut config = test_config();
    config.tmdb_base_url = format!("http://{address}");
    let app = actix_test::init_service(create_app_with_config(pool.clone(), config)).await;
    let (token, _, _) = register_user(&app, "hydrate", "hydrate@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::get()
        .uri("/api/media/630001?type=movie&language=ro-RO")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let response = actix_test::call_service(&app, req).await;
    assert_eq!(response.status(), 200);
    let detail: Value = actix_test::read_body_json(response).await;
    assert_eq!(detail["title"], "Film Hidratat");
    assert_eq!(detail["overview"], "Complete detail");
    assert_eq!(detail["runtime_minutes"], 101);
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT metadata_level FROM media WHERE tmdb_id = 630001")
            .fetch_one(&pool)
            .await
            .unwrap(),
        "detail"
    );
    assert_eq!(
        sqlx::query_as::<_, (String, bool, i64)>(
            r#"SELECT
                title,
                title_aliases_cached_at IS NOT NULL,
                (SELECT COUNT(*) FROM media_title_aliases WHERE media_id = media.id)
            FROM media
            WHERE tmdb_id = 630001"#,
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        ("Hydrated Film".to_string(), true, 3)
    );
    // The Romanian text is kept for the public pages; a language they are not
    // published in is not.
    assert_eq!(
        sqlx::query_as::<_, (String, Option<String>, Option<String>, bool)>(
            r#"SELECT l.language_code, l.title, l.overview, m.localizations_cached_at IS NOT NULL
            FROM media m
            JOIN media_localizations l ON l.media_id = m.id
            WHERE m.tmdb_id = 630001"#,
        )
        .fetch_all(&pool)
        .await
        .unwrap(),
        vec![(
            "ro".to_string(),
            Some("Film Hidratat".to_string()),
            Some("Detaliu complet".to_string()),
            true
        )]
    );
    upstream.await.unwrap();
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_browsing_tmdb_detail_persists_catalog_cache() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let upstream = actix_web::rt::spawn(async move {
        for _ in 0..3 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = vec![0_u8; 4096];
            let read = stream.read(&mut request).await.unwrap();
            let request = String::from_utf8_lossy(&request[..read]);
            let body = if request.starts_with("GET /movie/424242?") {
                r#"{
                    "id": 424242,
                    "title": "Read Only Detail",
                    "original_title": "Read Only Detail",
                    "overview": "Fetched without persistence",
                    "poster_path": "/poster.jpg",
                    "backdrop_path": "/backdrop.jpg",
                    "release_date": "2026-07-12",
                    "status": "Released",
                    "genres": [{"id": 18, "name": "Drama"}],
                    "runtime": 123,
                    "vote_average": 8.5
                }"#
            } else if request.starts_with("GET /tv/515151/season/1?") {
                r#"{
                    "episodes": [{
                        "episode_number": 1,
                        "name": "Pilot",
                        "overview": "Read-only episode",
                        "runtime": 47,
                        "air_date": "2026-07-12",
                        "still_path": "/still.jpg"
                    }]
                }"#
            } else {
                assert!(request.starts_with("GET /tv/515151?"));
                r#"{
                    "id": 515151,
                    "name": "Read Only Show",
                    "seasons": [{
                        "id": 9001,
                        "season_number": 1,
                        "name": "Season 1",
                        "episode_count": 8,
                        "air_date": "2026-07-12"
                    }]
                }"#
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });

    let pool = setup_pool().await;
    clean_db(&pool).await;
    let mut config = test_config();
    config.tmdb_base_url = format!("http://{address}");
    let app = actix_test::init_service(create_app_with_config(pool.clone(), config)).await;
    let (token, _, _) = register_user(
        &app,
        "readonlymedia",
        "readonlymedia@mailbox.dev",
        "Pass1234",
    )
    .await;

    let before = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM media")
        .fetch_one(&pool)
        .await
        .unwrap();
    let req = actix_test::TestRequest::get()
        .uri("/api/media/424242?type=movie")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body["id"], "424242");
    assert_eq!(body["tmdb_id"], 424242);
    assert_eq!(body["media_type"], "movie");
    assert_eq!(body["runtime_minutes"], 123);
    assert_eq!(body["vote_average"], 8.5);

    let req = actix_test::TestRequest::get()
        .uri("/api/media/515151/seasons")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    assert!(Uuid::parse_str(body[0]["id"].as_str().unwrap()).is_ok());
    assert_eq!(body[0]["episode_count"], 8);

    let req = actix_test::TestRequest::get()
        .uri("/api/media/515151/seasons/1/episodes")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    assert!(Uuid::parse_str(body[0]["id"].as_str().unwrap()).is_ok());
    assert_eq!(body[0]["runtime_minutes"], 47);

    let after = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM media")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(after, before + 2, "browsing should populate local catalog");
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM seasons s JOIN media m ON m.id = s.media_id WHERE m.tmdb_id = 515151",
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM episodes e JOIN seasons s ON s.id = e.season_id JOIN media m ON m.id = s.media_id WHERE m.tmdb_id = 515151",
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        1
    );
    upstream.await.unwrap();

    // The upstream listener is closed; all three responses must now come from
    // PostgreSQL without a network dependency.
    for uri in [
        "/api/media/424242?type=movie",
        "/api/media/515151/seasons",
        "/api/media/515151/seasons/1/episodes",
    ] {
        let req = actix_test::TestRequest::get()
            .uri(uri)
            .insert_header(("Authorization", format!("Bearer {token}")))
            .peer_addr(peer_addr())
            .to_request();
        let resp = actix_test::call_service(&app, req).await;
        assert_eq!(resp.status(), 200, "cache miss for {uri}");
    }
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_orphan_media_pruner_preserves_references_and_active_imports() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (_, _, user_id) =
        register_user(&app, "cachepruner", "cachepruner@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();

    let rows = sqlx::query_as::<_, (Uuid, i32)>(
        r#"INSERT INTO media (tmdb_id, media_type, title, tmdb_cached_at)
        VALUES
            (994001, 'tv', 'Old orphan', NOW() - INTERVAL '176 days'),
            (994002, 'movie', 'Recent orphan', NOW()),
            (994003, 'movie', 'Tracked media', NOW() - INTERVAL '176 days'),
            (994004, 'movie', 'History media', NOW() - INTERVAL '176 days'),
            (994005, 'movie', 'Listed media', NOW() - INTERVAL '176 days')
        RETURNING id, tmdb_id"#,
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE media SET last_accessed_at = tmdb_cached_at WHERE tmdb_id BETWEEN 994001 AND 994005",
    )
    .execute(&pool)
    .await
    .unwrap();
    let media_id = |tmdb_id| {
        rows.iter()
            .find(|(_, candidate)| *candidate == tmdb_id)
            .unwrap()
            .0
    };

    let orphan_season_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO seasons (media_id, season_number, name) VALUES ($1, 1, 'Season 1') RETURNING id",
    )
    .bind(media_id(994001))
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO episodes (season_id, episode_number, name) VALUES ($1, 1, 'Episode 1')",
    )
    .bind(orphan_season_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO user_media (user_id, media_id, status) VALUES ($1, $2, 'watching')")
        .bind(user_id)
        .bind(media_id(994003))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO watch_history (user_id, media_id) VALUES ($1, $2)")
        .bind(user_id)
        .bind(media_id(994004))
        .execute(&pool)
        .await
        .unwrap();
    let list_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO lists (user_id, name) VALUES ($1, 'Pruner list') RETURNING id",
    )
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO list_items (list_id, media_id) VALUES ($1, $2)")
        .bind(list_id)
        .bind(media_id(994005))
        .execute(&pool)
        .await
        .unwrap();
    let job_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO import_jobs (user_id, status) VALUES ($1, 'running') RETURNING id",
    )
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let deleted = cinetrack::services::media_cache::prune_orphaned_media(&pool)
        .await
        .unwrap();
    assert_eq!(deleted, 0, "active imports pause orphan cleanup");

    sqlx::query("UPDATE import_jobs SET status = 'failed' WHERE id = $1")
        .bind(job_id)
        .execute(&pool)
        .await
        .unwrap();
    let deleted = cinetrack::services::media_cache::prune_orphaned_media(&pool)
        .await
        .unwrap();
    assert_eq!(deleted, 1);

    let remaining = sqlx::query_scalar::<_, i32>(
        "SELECT tmdb_id FROM media WHERE tmdb_id BETWEEN 994001 AND 994005 ORDER BY tmdb_id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(remaining, vec![994002, 994003, 994004, 994005]);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM seasons WHERE id = $1")
            .bind(orphan_season_id)
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM episodes WHERE season_id = $1")
            .bind(orphan_season_id)
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_provider_response_pruner_removes_only_expired_entries() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    sqlx::query(
        r#"INSERT INTO provider_response_cache
            (provider, cache_key, endpoint, payload, fetched_at, expires_at, stale_until)
        VALUES
            ('tmdb', repeat('a', 64), 'search', '{}'::jsonb,
             NOW() - INTERVAL '3 hours', NOW() - INTERVAL '2 hours', NOW() - INTERVAL '1 hour'),
            ('tmdb', repeat('b', 64), 'trending', '{}'::jsonb,
             NOW(), NOW() + INTERVAL '30 minutes', NOW() + INTERVAL '1 day')"#,
    )
    .execute(&pool)
    .await
    .unwrap();

    let deleted = cinetrack::services::media_cache::prune_provider_response_cache(&pool)
        .await
        .unwrap();
    assert_eq!(deleted, 1);
    let keys = sqlx::query_scalar::<_, String>(
        "SELECT btrim(cache_key) FROM provider_response_cache ORDER BY cache_key",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(keys, vec!["b".repeat(64)]);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_catalog_inventory_is_compact_and_constrained() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    sqlx::query(
        r#"INSERT INTO catalog_external_ids
            (media_type, tmdb_id, adult, video, popularity)
        VALUES ('movie', 640001, false, false, 12.5)"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO catalog_external_ids
            (media_type, tmdb_id, adult, video, popularity)
        VALUES ('tv', 640002, false, false, 10.0)"#,
    )
    .execute(&pool)
    .await
    .unwrap();

    let invalid = sqlx::query(
        r#"INSERT INTO catalog_external_ids
            (media_type, tmdb_id, adult, video, popularity)
        VALUES ('person', -1, false, false, -1)"#,
    )
    .execute(&pool)
    .await;
    assert!(invalid.is_err());
    let unknown_adult_flag = sqlx::query(
        r#"INSERT INTO catalog_external_ids
            (media_type, tmdb_id, adult, video, popularity)
        VALUES ('tv', 640003, NULL, false, 8.0)"#,
    )
    .execute(&pool)
    .await;
    assert!(unknown_adult_flag.is_err());
    sqlx::query(
        r#"INSERT INTO catalog_external_titles (media_type, tmdb_id, title)
        VALUES ('movie', 640001, 'Indexed Catalog Film')"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    let invalid_title = sqlx::query(
        r#"INSERT INTO catalog_external_titles (media_type, tmdb_id, title)
        VALUES ('tv', 640002, E'Bad\nTitle')"#,
    )
    .execute(&pool)
    .await;
    assert!(invalid_title.is_err());
    let media_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO media (tmdb_id, media_type, title) VALUES (640010, 'movie', 'Alias Fixture') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let invalid_alias = sqlx::query(
        r#"INSERT INTO media_title_aliases
            (media_id, kind, language_code, region_code, title)
        VALUES ($1, 'translation', 'RO', 'ro', E'Bad\nAlias')"#,
    )
    .bind(media_id)
    .execute(&pool)
    .await;
    assert!(invalid_alias.is_err());
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT relpersistence::text FROM pg_class WHERE oid = 'catalog_external_ids_staging'::regclass",
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        "u"
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_popular_catalog_hydration_is_bounded_and_persistent() {
    use cinetrack::services::catalog_hydration::{
        hydrate_popular_catalog, HydrationOptions, HydrationSummary,
    };
    use cinetrack::services::tmdb::TmdbService;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let upstream = actix_web::rt::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = vec![0_u8; 4096];
        let read = stream.read(&mut request).await.unwrap();
        assert!(String::from_utf8_lossy(&request[..read]).starts_with("GET /movie/650001?"));
        let body = r#"{
            "id": 650001,
            "title": "Most Popular Fixture",
            "original_title": "Most Popular Fixture",
            "overview": "Hydrated by the bounded catalog worker",
            "release_date": "2026-07-13",
            "status": "Released",
            "genres": [],
            "runtime": 99,
            "vote_average": 7.5,
            "alternative_titles": {
                "titles": [{"iso_3166_1": "RO", "title": "Cel Mai Popular"}]
            },
            "translations": {
                "translations": [{
                    "iso_3166_1": "RO",
                    "iso_639_1": "ro",
                    "data": {"title": "Cel mai popular film"}
                }]
            }
        }"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    });

    let pool = setup_pool().await;
    clean_db(&pool).await;
    sqlx::query(
        r#"INSERT INTO catalog_external_ids
            (media_type, tmdb_id, adult, video, popularity)
        VALUES
            ('movie', 650001, false, false, 1000.0),
            ('movie', 650002, false, false, 10.0)"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO catalog_external_titles (media_type, tmdb_id, title)
        VALUES
            ('movie', 650001, 'Most Popular Fixture'),
            ('movie', 650002, 'Lower Popularity Fixture')"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO catalog_sync_state
            (provider, export_date, movie_rows, tv_rows, movie_sha256, tv_sha256,
             movie_object_key, tv_object_key)
        VALUES
            ('tmdb', CURRENT_DATE, 2, 1, repeat('a', 64), repeat('b', 64),
             'catalog/movie.gz', 'catalog/tv.gz')"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO media
            (tmdb_id, media_type, title, metadata_level, tmdb_cached_at)
        VALUES
            (650001, 'movie', 'Most Popular Fixture', 'detail', NOW())"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO catalog_hydration_state
            (media_type, tmdb_id, outcome, consecutive_failures,
             last_attempt_at, next_attempt_at, last_success_at)
        VALUES
            ('movie', 650001, 'success', 0,
             NOW(), NOW() + INTERVAL '30 days', NOW())"#,
    )
    .execute(&pool)
    .await
    .unwrap();

    let mut config = test_config();
    config.tmdb_base_url = format!("http://{address}");
    let tmdb = TmdbService::new(&config);
    let summary = hydrate_popular_catalog(
        &pool,
        &tmdb,
        HydrationOptions {
            budget: 1,
            request_delay: std::time::Duration::ZERO,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        summary,
        HydrationSummary {
            selected: 1,
            succeeded: 1,
            ..HydrationSummary::default()
        }
    );
    assert_eq!(
        sqlx::query_scalar::<_, i32>("SELECT tmdb_id FROM media WHERE metadata_level = 'detail'")
            .fetch_one(&pool)
            .await
            .unwrap(),
        650001
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            r#"SELECT COUNT(*)
            FROM media_title_aliases aliases
            JOIN media ON media.id = aliases.media_id
            WHERE media.tmdb_id = 650001"#,
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        2
    );
    assert!(sqlx::query_scalar::<_, bool>(
        r#"SELECT outcome = 'success'
                AND consecutive_failures = 0
                AND next_attempt_at >= NOW() + INTERVAL '29 days'
            FROM catalog_hydration_state
            WHERE media_type = 'movie' AND tmdb_id = 650001"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM media WHERE tmdb_id = 650002")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
    upstream.await.unwrap();
}

// The jobs used to hold their advisory lock in a transaction that sat idle for
// the whole run. Production roles end such a transaction after 60 seconds, so
// catalog hydration (minutes per run) could never finish and the release worker
// failed on its longer runs, both with a bare "Database error". This runs a
// hydration whose upstream answers slower than a one-second idle timeout.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_catalog_hydration_outlasts_the_idle_in_transaction_timeout() {
    use cinetrack::services::catalog_hydration::{
        hydrate_popular_catalog, HydrationOptions, HydrationSummary,
    };
    use cinetrack::services::tmdb::TmdbService;
    use sqlx::Executor;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let upstream = actix_web::rt::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = vec![0_u8; 4096];
        let _ = stream.read(&mut request).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
        let body = r#"{
            "id": 650101,
            "title": "Slow Upstream Fixture",
            "original_title": "Slow Upstream Fixture",
            "overview": "Answered after the lock connection would have been idle too long",
            "release_date": "2026-10-12",
            "status": "Released",
            "genres": [],
            "runtime": 90,
            "vote_average": 7.0,
            "alternative_titles": {"titles": []},
            "translations": {"translations": []}
        }"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    });

    let setup = setup_pool().await;
    clean_db(&setup).await;
    sqlx::query(
        "INSERT INTO catalog_external_ids (media_type, tmdb_id, adult, video, popularity)
         VALUES ('movie', 650101, false, false, 500.0)",
    )
    .execute(&setup)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO catalog_external_titles (media_type, tmdb_id, title)
         VALUES ('movie', 650101, 'Slow Upstream Fixture')",
    )
    .execute(&setup)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO catalog_sync_state
            (provider, export_date, movie_rows, tv_rows, movie_sha256, tv_sha256,
             movie_object_key, tv_object_key)
        VALUES
            ('tmdb', CURRENT_DATE, 1, 1, repeat('a', 64), repeat('b', 64),
             'catalog/movie.gz', 'catalog/tv.gz')"#,
    )
    .execute(&setup)
    .await
    .unwrap();

    // The same budget production roles get, scaled from a minute to a second.
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(5)
        .after_connect(|connection, _| {
            Box::pin(async move {
                connection
                    .execute("SET idle_in_transaction_session_timeout = '1s'")
                    .await?;
                Ok(())
            })
        })
        .connect(&test_db_url())
        .await
        .unwrap();

    let mut config = test_config();
    config.tmdb_base_url = format!("http://{address}");
    let summary = hydrate_popular_catalog(
        &pool,
        &TmdbService::new(&config),
        HydrationOptions {
            budget: 1,
            request_delay: std::time::Duration::ZERO,
        },
    )
    .await
    .expect("a run longer than the idle timeout must still complete");
    assert_eq!(
        summary,
        HydrationSummary {
            selected: 1,
            succeeded: 1,
            ..HydrationSummary::default()
        }
    );
    upstream.await.unwrap();
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_a_job_lock_excludes_a_second_run_until_released_or_dropped() {
    use cinetrack::services::job_lock::JobLock;

    let pool = setup_pool().await;
    let key = 0x7465_7374_6c6f_636b;

    let first = JobLock::try_acquire(&pool, key)
        .await
        .unwrap()
        .expect("a free lock is taken");
    assert!(
        JobLock::try_acquire(&pool, key).await.unwrap().is_none(),
        "a second run must see the lock held"
    );
    first.release().await.unwrap();

    // A run that fails part-way drops its guard without releasing it. The
    // connection closes with it, and Postgres frees the lock with the session.
    let abandoned = JobLock::try_acquire(&pool, key).await.unwrap().unwrap();
    drop(abandoned);
    let mut reacquired = None;
    for _ in 0..50 {
        reacquired = JobLock::try_acquire(&pool, key).await.unwrap();
        if reacquired.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    reacquired
        .expect("a dropped guard must not leave the lock held")
        .release()
        .await
        .unwrap();
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_tracked_release_schedule_sync_persists_episodes_and_cadence() {
    use cinetrack::services::release_schedule::{
        sync_tracked_release_schedules, ReleaseScheduleOptions, ReleaseScheduleSummary,
    };
    use cinetrack::services::tmdb::TmdbService;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let upstream = actix_web::rt::spawn(async move {
        let responses = [
            (
                "/tv/770001?",
                "200 OK",
                r#"{
                    "id": 770001,
                    "name": "Schedule Fixture",
                    "original_name": "Schedule Fixture",
                    "status": "Returning Series",
                    "genres": [],
                    "episode_run_time": [48],
                    "vote_average": 8.1,
                    "seasons": [{
                        "id": 771001,
                        "season_number": 1,
                        "name": "Season 1",
                        "episode_count": 2,
                        "air_date": "2026-07-01"
                    }, {
                        "id": 771002,
                        "season_number": 2,
                        "name": "Season 2",
                        "episode_count": 1,
                        "air_date": "2026-08-01"
                    }],
                    "next_episode_to_air": {"season_number": 2},
                    "last_episode_to_air": {"season_number": 1}
                }"#,
            ),
            ("/tv/770001/season/2?", "404 Not Found", r#"{}"#),
            (
                "/tv/770001/season/1?",
                "200 OK",
                r#"{
                    "episodes": [{
                        "episode_number": 1,
                        "name": "Fresh Episode",
                        "overview": "Synced without a request-time provider call.",
                        "runtime": 48,
                        "air_date": "2026-07-14",
                        "still_path": "/fresh.jpg"
                    }]
                }"#,
            ),
            (
                "/movie/770002/release_dates?",
                "200 OK",
                r#"{
                    "id": 770002,
                    "results": [{
                        "iso_3166_1": "RO",
                        "release_dates": [{
                            "release_date": "2026-09-01T00:00:00.000Z",
                            "type": 4
                        }]
                    }]
                }"#,
            ),
        ];

        for (expected_path, status, body) in responses {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = vec![0_u8; 4096];
            let read = stream.read(&mut request).await.unwrap();
            assert!(String::from_utf8_lossy(&request[..read])
                .starts_with(&format!("GET {expected_path}")));
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });

    let pool = setup_pool().await;
    clean_db(&pool).await;
    let user_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO users (username, email)
        VALUES ('scheduleuser', 'schedule@mailbox.dev')
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let media_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media
            (tmdb_id, media_type, title, status, metadata_level)
        -- Seeded as ended while the provider fixture below returns
        -- `Returning Series`. The two differing is the point: the cadence must
        -- come from what the refresh just wrote, not from the status the
        -- candidate was selected with.
        VALUES (770001, 'tv', 'Schedule Fixture', 'Ended', 'detail')
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO user_media (user_id, media_id, status)
        VALUES ($1, $2, 'watching')"#,
    )
    .bind(user_id)
    .bind(media_id)
    .execute(&pool)
    .await
    .unwrap();
    let movie_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media
            (tmdb_id, media_type, title, release_date, status, metadata_level)
        VALUES (770002, 'movie', 'Old Planned Movie', '2001-01-01', 'Released', 'detail')
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO user_media (user_id, media_id, status)
        VALUES ($1, $2, 'plan_to_watch')"#,
    )
    .bind(user_id)
    .bind(movie_id)
    .execute(&pool)
    .await
    .unwrap();

    let mut config = test_config();
    config.tmdb_base_url = format!("http://{address}");
    let tmdb = TmdbService::new(&config);
    let options = ReleaseScheduleOptions {
        budget: 10,
        request_delay: std::time::Duration::ZERO,
    };
    let summary = sync_tracked_release_schedules(&pool, &tmdb, options)
        .await
        .unwrap();

    assert_eq!(
        summary,
        ReleaseScheduleSummary {
            selected: 2,
            succeeded: 2,
            tv_titles: 1,
            movie_titles: 1,
            refreshed_seasons: 1,
            cached_movie_dates: 1,
            ..ReleaseScheduleSummary::default()
        }
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            r#"SELECT episodes.name
            FROM episodes
            JOIN seasons ON seasons.id = episodes.season_id
            WHERE seasons.media_id = $1 AND episodes.episode_number = 1"#,
        )
        .bind(media_id)
        .fetch_one(&pool)
        .await
        .unwrap(),
        "Fresh Episode"
    );
    assert!(sqlx::query_scalar::<_, bool>(
        // Upper bound as well as lower. Without it the seven-day ended-series
        // cadence also satisfies "at least five hours", and this assertion
        // passed against the defect it now catches: a series returning from
        // `Ended` was rescheduled a week out at the moment it started airing
        // again, so new episodes could reach the calendar days late.
        r#"SELECT outcome = 'success'
                AND consecutive_failures = 0
                AND next_attempt_at >= NOW() + INTERVAL '5 hours'
                AND next_attempt_at < NOW() + INTERVAL '12 hours'
            FROM release_schedule_sync_state
            WHERE media_id = $1"#,
    )
    .bind(media_id)
    .fetch_one(&pool)
    .await
    .unwrap());
    assert!(sqlx::query_scalar::<_, bool>(
        r#"SELECT EXISTS (
                SELECT 1 FROM media_release_dates
                WHERE media_id = $1
                  AND country_code = 'RO'
                  AND release_type = 4
                  AND release_date = '2026-09-01'
            ) AND EXISTS (
                SELECT 1 FROM release_schedule_sync_state
                WHERE media_id = $1
                  AND outcome = 'success'
                  AND next_attempt_at >= NOW() + INTERVAL '29 days'
            )"#,
    )
    .bind(movie_id)
    .fetch_one(&pool)
    .await
    .unwrap());

    let second = sync_tracked_release_schedules(&pool, &tmdb, options)
        .await
        .unwrap();
    assert_eq!(second, ReleaseScheduleSummary::default());
    upstream.await.unwrap();
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_calendar_lists_new_and_regional_upcoming_releases() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "calendar", "calendar@mailbox.dev", "Pass1234").await;
    let (_, _, other_user_id) = register_user(
        &app,
        "othercalendar",
        "othercalendar@mailbox.dev",
        "Pass1234",
    )
    .await;
    let user_id = Uuid::parse_str(&user_id).unwrap();
    let other_user_id = Uuid::parse_str(&other_user_id).unwrap();
    let today = chrono::Utc::now().date_naive();

    let show_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title, status)
        VALUES (780001, 'tv', 'Calendar Show', 'Returning Series')
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let season_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO seasons (media_id, season_number, name, episode_count)
        VALUES ($1, 1, 'Season 1', 4)
        RETURNING id"#,
    )
    .bind(show_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO user_media (user_id, media_id, status) VALUES ($1, $2, 'watching')")
        .bind(user_id)
        .bind(show_id)
        .execute(&pool)
        .await
        .unwrap();

    let newest_episode = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO episodes
            (season_id, episode_number, name, runtime_minutes, air_date, still_path)
        VALUES ($1, 1, 'Newest Episode', 45, $2, '/today.jpg')
        RETURNING id"#,
    )
    .bind(season_id)
    // Yesterday, not today: an air date has to have fully elapsed before the
    // episode counts as aired. See the `origin_timezone` migration.
    .bind(today - chrono::Duration::days(1))
    .fetch_one(&pool)
    .await
    .unwrap();
    let watched_episode = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO episodes (season_id, episode_number, name, air_date)
        VALUES ($1, 2, 'Already Watched', $2)
        RETURNING id"#,
    )
    .bind(season_id)
    .bind(today - chrono::Duration::days(2))
    .fetch_one(&pool)
    .await
    .unwrap();
    let old_planned_episode = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO episodes (season_id, episode_number, name, air_date)
        VALUES ($1, 3, 'Saved Earlier', $2)
        RETURNING id"#,
    )
    .bind(season_id)
    .bind(today - chrono::Duration::days(45))
    .fetch_one(&pool)
    .await
    .unwrap();
    let backlog_episode = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO episodes (season_id, episode_number, name, air_date)
        VALUES ($1, 5, 'Deep Backlog', $2)
        RETURNING id"#,
    )
    .bind(season_id)
    .bind(today - chrono::Duration::days(400))
    .fetch_one(&pool)
    .await
    .unwrap();
    let future_episode = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO episodes
            (season_id, episode_number, name, air_date, still_path)
        VALUES ($1, 4, 'Next Episode', $2, '/next.jpg')
        RETURNING id"#,
    )
    .bind(season_id)
    .bind(today + chrono::Duration::days(5))
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO watch_history (user_id, media_id, episode_id)
        VALUES ($1, $2, $3)"#,
    )
    .bind(user_id)
    .bind(show_id)
    .bind(watched_episode)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO episode_plans (user_id, episode_id) VALUES ($1, $2)")
        .bind(user_id)
        .bind(old_planned_episode)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        r#"INSERT INTO release_schedule_sync_state
            (media_id, outcome, consecutive_failures, last_attempt_at,
             next_attempt_at, last_success_at)
        VALUES ($1, 'success', 0, NOW(), NOW() + INTERVAL '6 hours', NOW())"#,
    )
    .bind(show_id)
    .execute(&pool)
    .await
    .unwrap();

    let movie_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title, release_date)
        VALUES (780002, 'movie', 'Regional Movie', $1)
        RETURNING id"#,
    )
    .bind(today + chrono::Duration::days(20))
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO user_media (user_id, media_id, status) VALUES ($1, $2, 'plan_to_watch')",
    )
    .bind(user_id)
    .bind(movie_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO media_release_dates
            (media_id, country_code, release_type, release_date)
        VALUES
            ($1, 'RO', 3, $2),
            ($1, 'RO', 4, $3),
            ($1, 'US', 3, $4)"#,
    )
    .bind(movie_id)
    .bind(today + chrono::Duration::days(3))
    .bind(today + chrono::Duration::days(7))
    .bind(today + chrono::Duration::days(9))
    .execute(&pool)
    .await
    .unwrap();

    let other_show_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title)
        VALUES (780003, 'tv', 'Private Other Show')
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let other_season_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO seasons (media_id, season_number) VALUES ($1, 1) RETURNING id"#,
    )
    .bind(other_show_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO user_media (user_id, media_id, status) VALUES ($1, $2, 'watching')")
        .bind(other_user_id)
        .bind(other_show_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        r#"INSERT INTO episodes (season_id, episode_number, name, air_date)
        VALUES ($1, 1, 'Must Not Leak', $2)"#,
    )
    .bind(other_season_id)
    .bind(today)
    .execute(&pool)
    .await
    .unwrap();

    let req = actix_test::TestRequest::get()
        .uri(&format!("/api/calendar/new?today={today}&limit=1"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let first_page: Value = actix_test::read_body_json(resp).await;
    assert_eq!(first_page["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        first_page["items"][0]["episode_id"],
        newest_episode.to_string()
    );
    assert!(first_page["next_cursor"].is_object());

    let cursor_date = first_page["next_cursor"]["before_date"].as_str().unwrap();
    let cursor_id = first_page["next_cursor"]["before_id"].as_str().unwrap();
    let req = actix_test::TestRequest::get()
        .uri(&format!(
            "/api/calendar/new?today={today}&limit=10&before_date={cursor_date}&before_id={cursor_id}"
        ))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let second_page: Value = actix_test::read_body_json(resp).await;
    assert_eq!(second_page["items"].as_array().unwrap().len(), 2);
    assert_eq!(
        second_page["items"][0]["episode_id"],
        old_planned_episode.to_string()
    );
    assert_eq!(second_page["items"][0]["is_planned"], true);
    assert_eq!(
        second_page["items"][1]["episode_id"],
        backlog_episode.to_string()
    );
    assert_eq!(second_page["next_cursor"], Value::Null);

    let req = actix_test::TestRequest::get()
        .uri(&format!("/api/calendar/up-next?today={today}&limit=6"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let up_next: Value = actix_test::call_and_read_body_json(&app, req).await;
    assert_eq!(up_next["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        up_next["items"][0]["episode_id"],
        newest_episode.to_string()
    );
    assert_eq!(up_next["items"][0]["is_planned"], false);
    assert_ne!(
        up_next["items"][0]["episode_id"],
        old_planned_episode.to_string()
    );
    assert!(up_next["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|item| item["title"] != "Private Other Show"));

    let req = actix_test::TestRequest::get()
        .uri(&format!("/api/calendar/summary?today={today}"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let summary: Value = actix_test::call_and_read_body_json(&app, req).await;
    assert_eq!(summary["new_count"], 1);
    assert_eq!(summary["planned_count"], 1);
    assert!(summary["last_synced_at"].is_string());

    let req = actix_test::TestRequest::get()
        .uri(&format!("/api/calendar/upcoming?today={today}&days=30"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let upcoming: Value = actix_test::read_body_json(resp).await;
    assert_eq!(upcoming["country_code"], "RO");
    assert_eq!(upcoming["items"].as_array().unwrap().len(), 3);
    assert_eq!(upcoming["items"][0]["release_type"], 3);
    assert_eq!(upcoming["items"][1]["item_id"], future_episode.to_string());
    assert_eq!(upcoming["items"][2]["release_type"], 4);
    assert!(upcoming["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|item| item["title"] != "Private Other Show"));

    let req = actix_test::TestRequest::put()
        .uri("/api/calendar/preferences")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .set_json(json!({"country_code": "us"}))
        .to_request();
    let preferences: Value = actix_test::call_and_read_body_json(&app, req).await;
    assert_eq!(preferences["country_code"], "US");

    let req = actix_test::TestRequest::get()
        .uri(&format!(
            "/api/calendar/upcoming?today={today}&days=30&type=movie"
        ))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let us_upcoming: Value = actix_test::call_and_read_body_json(&app, req).await;
    assert_eq!(us_upcoming["items"].as_array().unwrap().len(), 1);
    assert_eq!(us_upcoming["items"][0]["release_type"], 3);
}

// ── Encrypted message transport ───────────────────────────────

/// A real Ed25519 identity for tests that send encrypted messages.
///
/// The server verifies the franking signature before it stores a message, so a
/// literal like `"55".repeat(64)` no longer gets in — and should not: a test
/// that fabricates the signature proves only that the check can be bypassed.
/// These keys are generated per test, so nothing here is a credential.
struct TestSigner {
    pair: aws_lc_rs::signature::Ed25519KeyPair,
}

impl TestSigner {
    fn new() -> Self {
        let rng = aws_lc_rs::rand::SystemRandom::new();
        let pkcs8 = aws_lc_rs::signature::Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let pair = aws_lc_rs::signature::Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        Self { pair }
    }

    fn public_hex(&self) -> String {
        use aws_lc_rs::signature::KeyPair;
        hex::encode(self.pair.public_key().as_ref())
    }

    /// Sign exactly what the server will check: the label, the commitment, the
    /// client nonce and both account ids. Written out here rather than borrowed
    /// from `franking::signing_payload`, so the test restates the layout instead
    /// of agreeing with whatever the server happens to build.
    fn signature_hex(
        &self,
        commitment: &[u8],
        client_nonce: Uuid,
        sender_id: &str,
        recipient_id: &str,
    ) -> String {
        let mut payload = b"vazute/message-signature/v2".to_vec();
        payload.extend_from_slice(commitment);
        payload.extend_from_slice(client_nonce.as_bytes());
        payload.extend_from_slice(Uuid::parse_str(sender_id).unwrap().as_bytes());
        payload.extend_from_slice(Uuid::parse_str(recipient_id).unwrap().as_bytes());
        hex::encode(self.pair.sign(&payload).as_ref())
    }
}

/// The directory entry for a signer, so the key the server checks against is
/// the key that actually signed.
fn publish_keys_body_for(signer: &TestSigner, fingerprint: &str) -> Value {
    let mut body = publish_keys_body(fingerprint);
    body["signing_public_key"] = json!(signer.public_hex());
    body
}

/// Publish a signer's directory entry for `token`.
///
/// Sending encrypted now requires it: the server verifies the franking
/// signature before storing, and without the sender's public key there is
/// nothing to verify it against. A client that can encrypt has always had to
/// publish first, so this mirrors what one really does.
async fn publish_signer_keys(
    app: &impl actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse<impl actix_web::body::MessageBody>,
        Error = actix_web::Error,
    >,
    token: &str,
    signer: &TestSigner,
    fingerprint: &str,
) {
    // The password is ignored on a first publication and required on a
    // replacement, so sending it always keeps this helper usable for both. Every
    // account here registers with `Pass1234`; a rotation for one that did not
    // would be refused, which is the intended behaviour rather than a gap.
    let mut body = publish_keys_body_for(signer, fingerprint);
    body["current_password"] = json!("Pass1234");
    let req = actix_test::TestRequest::put()
        .uri("/api/encryption/keys")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(body)
        .peer_addr(peer_addr())
        .to_request();
    assert!(
        actix_test::call_service(app, req)
            .await
            .status()
            .is_success(),
        "publishing the sender's keys must succeed before an encrypted send"
    );
}

fn encrypted_body(
    signer: &TestSigner,
    client_nonce: Uuid,
    sender_id: &str,
    recipient_id: &str,
) -> Value {
    let commitment = vec![0x44_u8; 32];
    json!({
        "client_nonce": client_nonce,
        "ciphertext": "11".repeat(64),
        "nonce": "22".repeat(12),
        "sender_ephemeral_key": "33".repeat(32),
        "sender_copy": "66".repeat(48),
        "franking_commitment": hex::encode(&commitment),
        "franking_signature": signer.signature_hex(&commitment, client_nonce, sender_id, recipient_id),
    })
}

async fn make_mutual_followers(pool: &PgPool, first: Uuid, second: Uuid) {
    for (follower, following) in [(first, second), (second, first)] {
        sqlx::query(
            r#"INSERT INTO follows (follower_id, following_id, status)
            VALUES ($1, $2, 'accepted') ON CONFLICT DO NOTHING"#,
        )
        .bind(follower)
        .bind(following)
        .execute(pool)
        .await
        .unwrap();
    }
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn an_encrypted_message_round_trips_without_the_server_reading_it() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (sender_token, _, sender_id) =
        register_user(&app, "envsender", "envsender@mailbox.dev", "Pass1234").await;
    let (recipient_token, _, recipient_id) =
        register_user(&app, "envrecip", "envrecip@mailbox.dev", "Pass1234").await;
    make_mutual_followers(
        &pool,
        Uuid::parse_str(&sender_id).unwrap(),
        Uuid::parse_str(&recipient_id).unwrap(),
    )
    .await;

    let signer = TestSigner::new();
    publish_signer_keys(&app, &sender_token, &signer, &"7".repeat(64)).await;

    let client_nonce = Uuid::new_v4();
    let req = actix_test::TestRequest::post()
        .uri("/api/messages/envrecip")
        .insert_header(("Authorization", format!("Bearer {sender_token}")))
        .set_json(encrypted_body(
            &signer,
            client_nonce,
            &sender_id,
            &recipient_id,
        ))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 201);
    let sent: Value = actix_test::read_body_json(resp).await;
    // Nothing readable comes back, because there is nothing readable to return.
    assert!(sent["body"].is_null());
    assert_eq!(sent["ciphertext"], "11".repeat(64));

    // The recipient receives the envelope it needs to decrypt, including the
    // commitment it must check against what it decrypts.
    let req = actix_test::TestRequest::get()
        .uri("/api/messages/envsender")
        .insert_header(("Authorization", format!("Bearer {recipient_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let thread: Value = actix_test::call_and_read_body_json(&app, req).await;
    let message = &thread["messages"][0];
    assert!(message["body"].is_null());
    assert_eq!(message["nonce"], "22".repeat(12));
    assert_eq!(message["sender_ephemeral_key"], "33".repeat(32));
    assert_eq!(message["sender_copy"], "66".repeat(48));
    assert_eq!(message["franking_commitment"], "44".repeat(32));
    // The signature travels with the envelope, and so does everything needed to
    // check it. It used to be withheld, on the reasoning that a client
    // verifying its own mail only reassures itself — true of a *report*, where
    // the server is the party who must be convinced, and false of *display*.
    // Messages are sealed to a public exchange key, so anyone can produce one
    // that decrypts; the signature is the only field bound to an identity, and
    // a client that never sees it draws a forgery exactly like a real message.
    assert_eq!(
        message["franking_signature"],
        signer.signature_hex(&[0x44_u8; 32], client_nonce, &sender_id, &recipient_id)
    );
    // The nonce, because the sender signs before the row has an id and the
    // recipient cannot rebuild the signed bytes without it.
    assert_eq!(message["client_nonce"], client_nonce.to_string());
    // The key it was signed with, so a client can tell a rotation from
    // tampering. It verifies against the directory, never against this.
    assert_eq!(message["sender_signing_key"], signer.public_hex());

    // The conversation list carries the envelope instead of a plaintext
    // preview, so the client can show the real last message rather than a
    // padlock.
    let req = actix_test::TestRequest::get()
        .uri("/api/messages")
        .insert_header(("Authorization", format!("Bearer {recipient_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let conversations: Value = actix_test::call_and_read_body_json(&app, req).await;
    assert!(conversations[0]["last_message_body"].is_null());
    assert_eq!(conversations[0]["last_message_ciphertext"], "11".repeat(64));
    assert_eq!(conversations[0]["last_message_nonce"], "22".repeat(12));
    assert_eq!(
        conversations[0]["last_message_sender_ephemeral_key"],
        "33".repeat(32)
    );

    // And the stored row really is unreadable.
    let stored: (Option<String>, Option<Vec<u8>>) =
        sqlx::query_as("SELECT body, ciphertext FROM direct_messages WHERE id = $1")
            .bind(Uuid::parse_str(sent["id"].as_str().unwrap()).unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        stored.0, None,
        "an encrypted message must store no plaintext"
    );
    assert!(stored.1.is_some());
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_plaintext_message_still_sends_unchanged() {
    // Migration is gradual: a conversation where somebody has not published
    // keys keeps working exactly as before.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (sender_token, _, sender_id) =
        register_user(&app, "plainsender", "plainsender@mailbox.dev", "Pass1234").await;
    let (_, _, recipient_id) =
        register_user(&app, "plainrecip", "plainrecip@mailbox.dev", "Pass1234").await;
    make_mutual_followers(
        &pool,
        Uuid::parse_str(&sender_id).unwrap(),
        Uuid::parse_str(&recipient_id).unwrap(),
    )
    .await;

    let req = actix_test::TestRequest::post()
        .uri("/api/messages/plainrecip")
        .insert_header(("Authorization", format!("Bearer {sender_token}")))
        .set_json(json!({ "body": "  hello\r\nthere  ", "client_nonce": Uuid::new_v4() }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 201);
    let sent: Value = actix_test::read_body_json(resp).await;
    // Still trimmed and newline-normalised, as it always was.
    assert_eq!(sent["body"], "hello\nthere");
    assert!(sent["ciphertext"].is_null());
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_malformed_envelope_is_refused_with_a_client_error() {
    // Sizes are fixed by the algorithms. Catching a wrong one here turns what
    // would be a database constraint violation into a clear 400.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (sender_token, _, sender_id) =
        register_user(&app, "badenvsend", "badenv@mailbox.dev", "Pass1234").await;
    let (_, _, recipient_id) =
        register_user(&app, "badenvrecip", "badenvr@mailbox.dev", "Pass1234").await;
    make_mutual_followers(
        &pool,
        Uuid::parse_str(&sender_id).unwrap(),
        Uuid::parse_str(&recipient_id).unwrap(),
    )
    .await;

    let signer = TestSigner::new();
    publish_signer_keys(&app, &sender_token, &signer, &"6".repeat(64)).await;

    let mut body = encrypted_body(&signer, Uuid::new_v4(), &sender_id, &recipient_id);
    body["nonce"] = json!("22".repeat(11));

    let req = actix_test::TestRequest::post()
        .uri("/api/messages/badenvrecip")
        .insert_header(("Authorization", format!("Bearer {sender_token}")))
        .set_json(body)
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 400);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn resending_an_encrypted_message_is_idempotent() {
    // A retry after a dropped connection must not duplicate the message. The
    // ciphertext differs on every send by design, so the nonce is what
    // identifies the attempt.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (sender_token, _, sender_id) =
        register_user(&app, "idemsender", "idem@mailbox.dev", "Pass1234").await;
    let (_, _, recipient_id) =
        register_user(&app, "idemrecip", "idemr@mailbox.dev", "Pass1234").await;
    make_mutual_followers(
        &pool,
        Uuid::parse_str(&sender_id).unwrap(),
        Uuid::parse_str(&recipient_id).unwrap(),
    )
    .await;

    let signer = TestSigner::new();
    publish_signer_keys(&app, &sender_token, &signer, &"1".repeat(64)).await;

    let client_nonce = Uuid::new_v4();
    for expected in [201, 200] {
        let req = actix_test::TestRequest::post()
            .uri("/api/messages/idemrecip")
            .insert_header(("Authorization", format!("Bearer {sender_token}")))
            .set_json(encrypted_body(
                &signer,
                client_nonce,
                &sender_id,
                &recipient_id,
            ))
            .peer_addr(peer_addr())
            .to_request();
        assert_eq!(actix_test::call_service(&app, req).await.status(), expected);
    }

    let count = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM direct_messages WHERE client_nonce = $1",
    )
    .bind(client_nonce)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 1, "a retry created a second message");
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn plaintext_is_refused_once_both_sides_have_keys() {
    // The downgrade defence. A client decides plaintext-or-envelope by looking
    // up the peer's key; the server re-derives the same rule so that skipping
    // the lookup is not a way to have plaintext stored.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (sender_token, _, sender_id) =
        register_user(&app, "downsender", "down@mailbox.dev", "Pass1234").await;
    let (recipient_token, _, recipient_id) =
        register_user(&app, "downrecip", "downr@mailbox.dev", "Pass1234").await;
    make_mutual_followers(
        &pool,
        Uuid::parse_str(&sender_id).unwrap(),
        Uuid::parse_str(&recipient_id).unwrap(),
    )
    .await;

    let plaintext = |token: &str| {
        actix_test::TestRequest::post()
            .uri("/api/messages/downrecip")
            .insert_header(("Authorization", format!("Bearer {token}")))
            .set_json(json!({ "body": "hello", "client_nonce": Uuid::new_v4() }))
            .peer_addr(peer_addr())
            .to_request()
    };

    // Only the sender has keys: the recipient could not decrypt, so plaintext
    // is still the only thing that works.
    let signer = TestSigner::new();
    let req = actix_test::TestRequest::put()
        .uri("/api/encryption/keys")
        .insert_header(("Authorization", format!("Bearer {sender_token}")))
        .set_json(publish_keys_body_for(&signer, &"7".repeat(64)))
        .peer_addr(peer_addr())
        .to_request();
    assert!(actix_test::call_service(&app, req)
        .await
        .status()
        .is_success());
    assert_eq!(
        actix_test::call_service(&app, plaintext(&sender_token))
            .await
            .status(),
        201,
        "a one-sided key must not block the conversation"
    );

    // Now both do, and plaintext is no longer an option for either direction.
    let req = actix_test::TestRequest::put()
        .uri("/api/encryption/keys")
        .insert_header(("Authorization", format!("Bearer {recipient_token}")))
        .set_json(publish_keys_body(&"8".repeat(64)))
        .peer_addr(peer_addr())
        .to_request();
    assert!(actix_test::call_service(&app, req)
        .await
        .status()
        .is_success());
    assert_eq!(
        actix_test::call_service(&app, plaintext(&sender_token))
            .await
            .status(),
        400
    );

    // And the encrypted form is accepted in its place.
    let req = actix_test::TestRequest::post()
        .uri("/api/messages/downrecip")
        .insert_header(("Authorization", format!("Bearer {sender_token}")))
        .set_json(encrypted_body(
            &signer,
            Uuid::new_v4(),
            &sender_id,
            &recipient_id,
        ))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 201);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn rewrapping_the_backup_leaves_the_published_keys_alone() {
    // Rotating the recovery code re-seals the same key under a new secret.
    // Publishing replaces the key itself and bumps the generation so peers
    // re-verify — announcing that here would send everybody to check a safety
    // number that had not moved.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "rewrapper", "rewrap@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();

    let req = actix_test::TestRequest::put()
        .uri("/api/encryption/keys")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(publish_keys_body(&"a".repeat(64)))
        .peer_addr(peer_addr())
        .to_request();
    assert!(actix_test::call_service(&app, req)
        .await
        .status()
        .is_success());

    let before: (i32, Vec<u8>) = sqlx::query_as(
        "SELECT generation, exchange_public_key FROM user_identity_keys WHERE user_id = $1",
    )
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let req = actix_test::TestRequest::put()
        .uri("/api/encryption/keys/backup")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({
            "recovery_wrapped_key": "1a".repeat(64),
            "recovery_kdf_salt": "2b".repeat(16),
            "recovery_kdf": { "memory_kib": 19456, "iterations": 2, "parallelism": 1 },
            // Replacing the backup destroys the only copy there is, so it costs
            // more than a live token. See M16.
            "current_password": "Pass1234",
        }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 204);

    let after: (i32, Vec<u8>) = sqlx::query_as(
        "SELECT generation, exchange_public_key FROM user_identity_keys WHERE user_id = $1",
    )
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        after, before,
        "re-sealing must not look like a key rotation"
    );

    // The recovery copy moved, and no password copy appeared beside it.
    let backup: (Vec<u8>, Vec<u8>, Option<Vec<u8>>) = sqlx::query_as(
        "SELECT recovery_wrapped_key, recovery_kdf_salt, password_wrapped_key
         FROM user_key_backups WHERE user_id = $1",
    )
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(hex::encode(&backup.0), "1a".repeat(64));
    assert_eq!(hex::encode(&backup.1), "2b".repeat(16));
    assert!(
        backup.2.is_none(),
        "nothing here should write a copy the account password opens"
    );

    // And the change is visible to the person whose account it is.
    let kind: String = sqlx::query_scalar(
        "SELECT event_type FROM security_activity
         WHERE user_id = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(kind, "encryption_backup_rewrapped");
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn rewrapping_without_a_backup_is_refused() {
    // Creating one here would store a blob the server cannot inspect and
    // nothing can open — a backup in name only.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, _) = register_user(&app, "nobackup", "nobackup@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::put()
        .uri("/api/encryption/keys/backup")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({
            "recovery_wrapped_key": "1a".repeat(64),
            "recovery_kdf_salt": "2b".repeat(16),
            "recovery_kdf": { "memory_kib": 19456, "iterations": 2, "parallelism": 1 },
            // Replacing the backup destroys the only copy there is, so it costs
            // more than a live token. See M16.
            "current_password": "Pass1234",
        }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 404);
}

// ── Badges ────────────────────────────────────────────────────

/// Record `count` episodes of one show, spaced `minutes_apart`, ending now.
async fn seed_marathon(
    pool: &PgPool,
    user_id: Uuid,
    media_id: Uuid,
    count: i64,
    minutes_apart: i64,
) {
    let season_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO seasons (media_id, season_number, name, episode_count)
        VALUES ($1, 1, 'Season', $2) RETURNING id"#,
    )
    .bind(media_id)
    .bind(i32::try_from(count).unwrap())
    .fetch_one(pool)
    .await
    .unwrap();

    for index in 0..count {
        let episode_id = sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO episodes (season_id, episode_number, name, air_date)
            VALUES ($1, $2, 'Episode', CURRENT_DATE - 30) RETURNING id"#,
        )
        .bind(season_id)
        .bind(i32::try_from(index + 1).unwrap())
        .fetch_one(pool)
        .await
        .unwrap();

        sqlx::query(
            r#"INSERT INTO watch_history (user_id, media_id, episode_id, watched_at)
            VALUES ($1, $2, $3, NOW() - make_interval(mins => $4))"#,
        )
        .bind(user_id)
        .bind(media_id)
        .bind(episode_id)
        .bind(i32::try_from((count - index) * minutes_apart).unwrap())
        .execute(pool)
        .await
        .unwrap();
    }
}

/// A pool that acts as production's application role does.
///
/// Every other test connects as the test database's superuser, which passes
/// every privilege check. Production's `cinetrack_app` has only what
/// `scripts/provision_db_role.sh` grants: CONNECT, USAGE on `public`, row
/// access to the tables, the sequences, and EXECUTE on the functions — no
/// CREATE and no TEMP. Badge recomputation needed TEMP and failed in production
/// from August to October 2026 while every test here passed.
async fn app_role_pool() -> PgPool {
    use sqlx::Executor;

    let setup = setup_pool().await;
    let database: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(&setup)
        .await
        .unwrap();
    let grants = [
        "DO $$ BEGIN
            IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'cinetrack_app_probe') THEN
                CREATE ROLE cinetrack_app_probe NOLOGIN;
            END IF;
        END $$"
            .to_string(),
        // PUBLIC holds TEMP on every new database by default, and every role
        // inherits from PUBLIC; production revokes it.
        format!("REVOKE ALL PRIVILEGES ON DATABASE \"{database}\" FROM PUBLIC, cinetrack_app_probe"),
        format!("GRANT CONNECT ON DATABASE \"{database}\" TO cinetrack_app_probe"),
        "REVOKE ALL PRIVILEGES ON SCHEMA public FROM PUBLIC, cinetrack_app_probe".to_string(),
        "GRANT USAGE ON SCHEMA public TO cinetrack_app_probe".to_string(),
        "GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO cinetrack_app_probe"
            .to_string(),
        "GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO cinetrack_app_probe".to_string(),
        "GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA public TO cinetrack_app_probe".to_string(),
    ];
    for statement in grants {
        // Fixed statements; the only interpolation is the test database name.
        sqlx::query(sqlx::AssertSqlSafe(statement))
            .execute(&setup)
            .await
            .unwrap();
    }
    assert!(
        !sqlx::query_scalar::<_, bool>(
            "SELECT has_database_privilege('cinetrack_app_probe', current_database(), 'TEMP')
                 OR has_database_privilege('cinetrack_app_probe', current_database(), 'CREATE')",
        )
        .fetch_one(&setup)
        .await
        .unwrap(),
        "the probe role must be as narrow as production's"
    );

    sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .after_connect(|connection, _| {
            Box::pin(async move {
                connection.execute("SET ROLE cinetrack_app_probe").await?;
                Ok(())
            })
        })
        .connect(&test_db_url())
        .await
        .unwrap()
}

async fn badge_keys(pool: &PgPool, user_id: Uuid) -> Vec<String> {
    sqlx::query_scalar::<_, String>(
        "SELECT badge_key FROM user_badges WHERE user_id = $1 ORDER BY badge_key",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
    .unwrap()
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_run_of_episodes_earns_the_tiers_it_passes() {
    // Every tier crossed is earned, not only the highest. Awarding the top one
    // alone would leave a shelf that skips straight to the end.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (_, _, user_id) = register_user(&app, "marathoner", "mara@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();
    let media_id = seed_show_with_episodes(&pool, "Marathon Show", &[]).await;

    seed_marathon(&pool, user_id, media_id, 6, 30).await;
    cinetrack::services::badges::recompute(&pool, user_id, None)
        .await
        .unwrap();

    let keys = badge_keys(&pool, user_id).await;
    assert!(keys.contains(&"marathon-3".to_string()), "{keys:?}");
    assert!(keys.contains(&"marathon-5".to_string()), "{keys:?}");
    assert!(!keys.contains(&"marathon-10".to_string()), "{keys:?}");
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn badges_are_recomputed_under_the_production_app_role() {
    // Recomputing used to build its candidates in a temporary table, which the
    // application role may not create. Every recompute in production failed,
    // and `recompute_quietly` only logged it.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (_, _, user_id) = register_user(&app, "approle", "approle@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();
    let media_id = seed_show_with_episodes(&pool, "App Role Show", &[]).await;
    seed_marathon(&pool, user_id, media_id, 3, 30).await;

    let app_pool = app_role_pool().await;
    cinetrack::services::badges::recompute(&app_pool, user_id, None)
        .await
        .expect("the application role must be able to recompute badges");
    cinetrack::services::badges::recompute(&app_pool, user_id, Some(media_id))
        .await
        .expect("and to recompute one show");

    let keys = badge_keys(&pool, user_id).await;
    assert!(keys.contains(&"marathon-3".to_string()), "{keys:?}");

    // The catch-up run after the fix goes through the same role.
    sqlx::query("DELETE FROM user_badges WHERE user_id = $1")
        .bind(user_id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        cinetrack::services::badges::recompute_everyone(&app_pool)
            .await
            .expect("the catch-up run must work under the application role"),
        1
    );
    let keys = badge_keys(&pool, user_id).await;
    assert!(keys.contains(&"marathon-3".to_string()), "{keys:?}");
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn episodes_spread_over_days_are_not_a_marathon() {
    // The window is the whole point. Six episodes across a fortnight is not the
    // same behaviour as six in an evening, and a badge that cannot tell them
    // apart describes nothing.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (_, _, user_id) = register_user(&app, "steady", "steady@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();
    let media_id = seed_show_with_episodes(&pool, "Steady Show", &[]).await;

    // Three days apart, so no 24- or 48-hour window holds more than one.
    seed_marathon(&pool, user_id, media_id, 6, 60 * 24 * 3).await;
    cinetrack::services::badges::recompute(&pool, user_id, None)
        .await
        .unwrap();

    let keys = badge_keys(&pool, user_id).await;
    assert!(
        !keys.iter().any(|key| key.starts_with("marathon-")),
        "{keys:?}"
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_badge_goes_away_when_the_history_stops_supporting_it() {
    // The property the whole design rests on. A counter would keep the badge
    // after the episodes behind it were deleted, and nobody could explain why
    // it was there.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (_, _, user_id) = register_user(&app, "undone", "undone@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();
    let media_id = seed_show_with_episodes(&pool, "Undone Show", &[]).await;

    seed_marathon(&pool, user_id, media_id, 5, 30).await;
    cinetrack::services::badges::recompute(&pool, user_id, None)
        .await
        .unwrap();
    assert!(badge_keys(&pool, user_id)
        .await
        .contains(&"marathon-5".to_string()));

    sqlx::query(
        "DELETE FROM watch_history WHERE user_id = $1 AND episode_id IN (
            SELECT episode_id FROM watch_history WHERE user_id = $1 ORDER BY watched_at DESC LIMIT 3
        )",
    )
    .bind(user_id)
    .execute(&pool)
    .await
    .unwrap();
    cinetrack::services::badges::recompute(&pool, user_id, None)
        .await
        .unwrap();

    let keys = badge_keys(&pool, user_id).await;
    assert!(!keys.contains(&"marathon-5".to_string()), "{keys:?}");
    assert!(!keys.contains(&"marathon-3".to_string()), "{keys:?}");
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn narrowing_to_one_show_leaves_other_shows_alone() {
    // Marking one episode recomputes only that show, for speed. If the delete
    // were not scoped the same way, it would take every other show's badges
    // with it — a bug that would look like badges randomly disappearing.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (_, _, user_id) = register_user(&app, "scoped", "scoped@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();

    let first = seed_show_with_episodes(&pool, "First Show", &[]).await;
    let second = seed_show_with_episodes(&pool, "Second Show", &[]).await;
    seed_marathon(&pool, user_id, first, 5, 30).await;
    seed_marathon(&pool, user_id, second, 5, 30).await;
    cinetrack::services::badges::recompute(&pool, user_id, None)
        .await
        .unwrap();
    assert_eq!(
        badge_keys(&pool, user_id).await.len(),
        4,
        "two shows, two tiers each"
    );

    cinetrack::services::badges::recompute(&pool, user_id, Some(first))
        .await
        .unwrap();
    assert_eq!(
        badge_keys(&pool, user_id).await.len(),
        4,
        "a scoped recompute must not touch the other show"
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn the_shelf_aggregates_and_says_what_is_next() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) = register_user(&app, "shelf", "shelf@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();

    for title in ["Shelf One", "Shelf Two"] {
        let media_id = seed_show_with_episodes(&pool, title, &[]).await;
        seed_marathon(&pool, user_id, media_id, 3, 30).await;
    }
    cinetrack::services::badges::recompute(&pool, user_id, None)
        .await
        .unwrap();

    let req = actix_test::TestRequest::get()
        .uri("/api/badges")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let shelf: Value = actix_test::call_and_read_body_json(&app, req).await;

    // One entry for the tier, not one per show. Two hundred rows on a profile
    // is how a badge stops meaning anything.
    let marathon = shelf["earned"]
        .as_array()
        .unwrap()
        .iter()
        .find(|badge| badge["key"] == "marathon-3")
        .expect("marathon-3 should be earned");
    assert_eq!(marathon["count"], 2);
    assert_eq!(marathon["shows"].as_array().unwrap().len(), 2);

    // And the shelf says what to aim at next rather than only what is done.
    let next = shelf["progress"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["family"] == "marathon24")
        .expect("progress towards the next marathon tier");
    assert_eq!(next["next_key"], "marathon-5");
    assert_eq!(next["current"], 3);
}

// ── When an episode counts as having aired ────────────────────

/// Seed a show with the given `(season, episode, air_date)` rows.
///
/// `episode_count` is set to what is actually inserted. Up Next withholds a
/// show whose season looks incomplete, so a season claiming more episodes than
/// exist would make every test here pass for the wrong reason.
async fn seed_show_with_episodes(
    pool: &PgPool,
    title: &str,
    episodes: &[(i32, i32, Option<chrono::NaiveDate>)],
) -> Uuid {
    let tmdb_id = 900_000 + i32::from(title.bytes().map(u16::from).sum::<u16>() % 9_000);
    let media_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title, status)
        VALUES ($1, 'tv', $2, 'Returning Series')
        RETURNING id"#,
    )
    .bind(tmdb_id)
    .bind(title)
    .fetch_one(pool)
    .await
    .unwrap();

    for season_number in episodes
        .iter()
        .map(|(season, _, _)| *season)
        .collect::<std::collections::BTreeSet<_>>()
    {
        let in_season = episodes
            .iter()
            .filter(|(season, _, _)| *season == season_number)
            .count();
        let season_id = sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO seasons (media_id, season_number, name, episode_count)
            VALUES ($1, $2, 'Season', $3)
            RETURNING id"#,
        )
        .bind(media_id)
        .bind(season_number)
        .bind(i32::try_from(in_season).unwrap())
        .fetch_one(pool)
        .await
        .unwrap();

        for (_, episode_number, air_date) in episodes
            .iter()
            .filter(|(season, _, _)| *season == season_number)
        {
            sqlx::query(
                r#"INSERT INTO episodes (season_id, episode_number, name, air_date)
                VALUES ($1, $2, 'Episode', $3)"#,
            )
            .bind(season_id)
            .bind(episode_number)
            .bind(air_date)
            .execute(pool)
            .await
            .unwrap();
        }
    }

    media_id
}

/// Track the show and record the first episode as watched.
///
/// Up Next joins progress with an inner join, so a show with nothing watched
/// never appears at all — without this the assertions below would hold against
/// an empty queue no matter what the availability rule said.
async fn track_and_watch_first_episode(pool: &PgPool, user_id: Uuid, media_id: Uuid) {
    sqlx::query("INSERT INTO user_media (user_id, media_id, status) VALUES ($1, $2, 'watching')")
        .bind(user_id)
        .bind(media_id)
        .execute(pool)
        .await
        .unwrap();

    sqlx::query(
        r#"INSERT INTO watch_history (user_id, media_id, episode_id, watched_at)
        SELECT $1, $2, episodes.id, NOW()
        FROM episodes
        JOIN seasons ON seasons.id = episodes.season_id
        WHERE seasons.media_id = $2
        ORDER BY seasons.season_number, episodes.episode_number
        LIMIT 1"#,
    )
    .bind(user_id)
    .bind(media_id)
    .execute(pool)
    .await
    .unwrap();
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn the_availability_check_can_be_inlined() {
    // `episode_has_aired` sits in the Up Next query, which walks every episode
    // of every tracked show. A function Postgres cannot inline is a function
    // call per row: on production data that was 110ms against 13.6 seconds,
    // on the most-used screen in the product.
    //
    // A `SET` clause is what makes inlining impossible, so its absence is the
    // property worth pinning. Losing it again would be invisible in every
    // behavioural test and obvious to every user.
    let pool = setup_pool().await;
    let with_set_clause: Vec<String> = sqlx::query_scalar(
        "SELECT proname FROM pg_proc
         WHERE proname IN ('episode_has_aired', 'episode_available_at', 'country_timezone')
           AND proconfig IS NOT NULL",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(
        with_set_clause.is_empty(),
        "these cannot be inlined while they carry a SET clause: {with_set_clause:?}"
    );

    // The cheap path has to come first, or the expensive one runs anyway.
    let body: String =
        sqlx::query_scalar("SELECT prosrc FROM pg_proc WHERE proname = 'episode_has_aired'")
            .fetch_one(&pool)
            .await
            .unwrap();
    let fast = body.find("air_date <").expect("fast path missing");
    let slow = body.find("AT TIME ZONE").expect("exact path missing");
    assert!(fast < slow, "the cheap comparison must be tested first");
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn availability_follows_the_origin_network_clock() {
    // The same air date means different moments depending on where the show is
    // made. A Japanese broadcast has gone out ten hours before UTC agrees; a
    // Californian one has not gone out for hours after. Both used to be judged
    // by the same UTC midnight.
    let pool = setup_pool().await;

    let (japan, united_states): (chrono::DateTime<chrono::Utc>, chrono::DateTime<chrono::Utc>) =
        sqlx::query_as(
            "SELECT episode_available_at(DATE '2026-08-23', 'JP', false),
                    episode_available_at(DATE '2026-08-23', 'US', false)",
        )
        .fetch_one(&pool)
        .await
        .unwrap();

    // End of the 23rd in Tokyo is 15:00 UTC; in New York it is 04:00 on the
    // 24th. Thirteen hours apart, from one date.
    assert!(
        japan < united_states,
        "japan={japan} united_states={united_states}"
    );
    assert_eq!(japan.to_rfc3339(), "2026-08-23T15:00:00+00:00");
    assert_eq!(united_states.to_rfc3339(), "2026-08-24T04:00:00+00:00");

    // An unmapped country falls back to UTC, which is exactly the behaviour
    // this replaced — so an unknown origin is no worse off than before.
    let unmapped: chrono::DateTime<chrono::Utc> =
        sqlx::query_scalar("SELECT episode_available_at(DATE '2026-08-23', 'ZZ', false)")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(unmapped.to_rfc3339(), "2026-08-24T00:00:00+00:00");

    // And no date means nothing to withhold.
    let undated: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT episode_available_at(NULL, 'US', false)")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(undated.is_none());
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn an_episode_airing_today_is_not_offered_yet() {
    // `air_date` is the local date of the first broadcast on the origin
    // network, so an episode dated today has not aired anywhere the viewer can
    // reach until that date has run out. Offering it is the difference between
    // a queue and a wish.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) = register_user(&app, "airing", "airing@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();

    let media_id = seed_show_with_episodes(
        &pool,
        "Airing Today",
        &[
            (
                1,
                1,
                Some(chrono::Utc::now().date_naive() - chrono::Duration::days(7)),
            ),
            (1, 2, Some(chrono::Utc::now().date_naive())),
        ],
    )
    .await;
    track_and_watch_first_episode(&pool, user_id, media_id).await;

    let req = actix_test::TestRequest::get()
        .uri("/api/calendar/up-next")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let body: Value = actix_test::call_and_read_body_json(&app, req).await;
    assert_eq!(
        body["items"].as_array().map(Vec::len),
        Some(0),
        "an episode dated today must not be queued: {body}"
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn an_episode_whose_date_has_passed_is_offered() {
    // The other half of the rule. Without this the previous test would pass on
    // a queue that never offers anything.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) = register_user(&app, "aired", "aired@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();

    let media_id = seed_show_with_episodes(
        &pool,
        "Already Aired",
        &[
            (
                1,
                1,
                Some(chrono::Utc::now().date_naive() - chrono::Duration::days(7)),
            ),
            (
                1,
                2,
                Some(chrono::Utc::now().date_naive() - chrono::Duration::days(1)),
            ),
        ],
    )
    .await;
    track_and_watch_first_episode(&pool, user_id, media_id).await;

    let req = actix_test::TestRequest::get()
        .uri("/api/calendar/up-next")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let body: Value = actix_test::call_and_read_body_json(&app, req).await;
    assert_eq!(body["items"][0]["episode_number"], 2, "body was {body}");
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_streaming_release_is_offered_on_its_air_date() {
    // Dexter: Resurrection's second season came out on Paramount+ with
    // Showtime on 2026-11-01, and Up Next held it back until 05:00 UTC the
    // next day: waiting for the end of the air date is the rule for a
    // broadcast. A show carried only by streaming services is out from
    // midnight Pacific on its air date, the latest time those release.
    use cinetrack::services::release_schedule::{
        sync_tracked_release_schedules, ReleaseScheduleOptions,
    };
    use cinetrack::services::tmdb::TmdbService;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let pool = setup_pool().await;
    clean_db(&pool).await;

    let (streaming, broadcast): (chrono::DateTime<chrono::Utc>, chrono::DateTime<chrono::Utc>) =
        sqlx::query_as(
            "SELECT episode_available_at(DATE '2026-11-01', 'US', true),
                    episode_available_at(DATE '2026-11-01', 'US', false)",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(streaming.to_rfc3339(), "2026-11-01T07:00:00+00:00");
    assert_eq!(broadcast.to_rfc3339(), "2026-11-02T05:00:00+00:00");

    // Today where midnight Pacific has always already passed, so the episode
    // below is out under the streaming rule at any hour this test runs.
    let today: chrono::NaiveDate =
        sqlx::query_scalar("SELECT (NOW() AT TIME ZONE 'America/Los_Angeles')::date")
            .fetch_one(&pool)
            .await
            .unwrap();
    let week_ago = today - chrono::Duration::days(7);
    let detail = r#"{"id": 950101, "name": "Streamed", "original_name": "Streamed",
        "status": "Returning Series", "genres": [], "episode_run_time": [50],
        "vote_average": 8.0, "origin_country": ["US"],
        "networks": [{"id": 6631, "name": "Paramount+ with Showtime"}],
        "seasons": [{"id": 9501011, "season_number": 1, "name": "Season 1",
                     "episode_count": 2, "air_date": "2026-01-01"}],
        "next_episode_to_air": {"season_number": 1},
        "last_episode_to_air": {"season_number": 1}}"#
        .to_string();
    let season = format!(
        r#"{{"episodes": [
            {{"episode_number": 1, "name": "Before", "air_date": "{week_ago}"}},
            {{"episode_number": 2, "name": "Today", "air_date": "{today}"}}]}}"#
    );
    let responses = vec![
        ("/tv/950101?".to_string(), detail),
        ("/tv/950101/season/1?".to_string(), season),
    ];
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let upstream = actix_web::rt::spawn(async move {
        for (expected_path, body) in responses {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = vec![0_u8; 4096];
            let read = stream.read(&mut request).await.unwrap();
            let line = String::from_utf8_lossy(&request[..read]).to_string();
            assert!(
                line.starts_with(&format!("GET {expected_path}")),
                "expected {expected_path}, got {}",
                line.lines().next().unwrap_or_default()
            );
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });

    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "streamer", "streamer@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();
    let media_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title, status, metadata_level)
        VALUES (950101, 'tv', 'Streamed', 'Returning Series', 'detail') RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO user_media (user_id, media_id, status) VALUES ($1, $2, 'completed')")
        .bind(user_id)
        .bind(media_id)
        .execute(&pool)
        .await
        .unwrap();

    let mut config = test_config();
    config.tmdb_base_url = format!("http://{address}");
    let summary = sync_tracked_release_schedules(
        &pool,
        &TmdbService::new(&config),
        ReleaseScheduleOptions {
            budget: 1,
            request_delay: std::time::Duration::ZERO,
        },
    )
    .await
    .unwrap();
    upstream.await.unwrap();
    assert_eq!(summary.succeeded, 1);

    let streaming_only: bool = sqlx::query_scalar("SELECT streaming_only FROM media WHERE id = $1")
        .bind(media_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(
        streaming_only,
        "the network list must mark the show as streamed"
    );

    sqlx::query(
        r#"INSERT INTO watch_history (user_id, media_id, episode_id, watched_at)
        SELECT $1, $2, episodes.id, NOW() - INTERVAL '1 day'
        FROM episodes JOIN seasons ON seasons.id = episodes.season_id
        WHERE seasons.media_id = $2 AND episodes.episode_number = 1"#,
    )
    .bind(user_id)
    .bind(media_id)
    .execute(&pool)
    .await
    .unwrap();

    // Tracked as completed after the first season, as the show was.
    let req = actix_test::TestRequest::get()
        .uri("/api/calendar/up-next")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let body: Value = actix_test::call_and_read_body_json(&app, req).await;
    assert_eq!(body["items"][0]["episode_number"], 2, "body was {body}");
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_client_cannot_claim_tomorrow_to_unlock_an_episode() {
    // The bound used to be the date the caller reported. Anyone could send the
    // next day and pull an unaired episode into their queue.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "claimer", "claimer@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();

    let media_id = seed_show_with_episodes(
        &pool,
        "Not Yet",
        &[
            (
                1,
                1,
                Some(chrono::Utc::now().date_naive() - chrono::Duration::days(7)),
            ),
            (
                1,
                2,
                Some(chrono::Utc::now().date_naive() + chrono::Duration::days(1)),
            ),
        ],
    )
    .await;
    track_and_watch_first_episode(&pool, user_id, media_id).await;

    let tomorrow = (chrono::Utc::now() + chrono::Duration::days(1)).date_naive();
    let req = actix_test::TestRequest::get()
        .uri(&format!("/api/calendar/up-next?today={tomorrow}"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let body: Value = actix_test::call_and_read_body_json(&app, req).await;
    assert_eq!(
        body["items"].as_array().map(Vec::len),
        Some(0),
        "the caller's date must not decide what has aired: {body}"
    );
}

// ── Franking: moderation of messages the server cannot read ───

/// Build a franked encrypted message directly in the database, the way a client
/// will once encryption ships, and return what a reporter would later reveal.
///
/// Uses the same primitives the server verifies with, so the test proves the
/// two agree rather than restating one of them.
async fn insert_franked_message(
    pool: &PgPool,
    sender_id: Uuid,
    recipient_id: Uuid,
    plaintext: &str,
) -> (Uuid, Vec<u8>) {
    insert_franked_message_signed_for(pool, sender_id, recipient_id, recipient_id, plaintext).await
}

/// As `insert_franked_message`, with the signature naming `signed_for` as the
/// recipient: a message somebody re-sealed to a different account.
async fn insert_franked_message_signed_for(
    pool: &PgPool,
    sender_id: Uuid,
    recipient_id: Uuid,
    signed_for: Uuid,
    plaintext: &str,
) -> (Uuid, Vec<u8>) {
    use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};

    let rng = aws_lc_rs::rand::SystemRandom::new();
    let document = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    let key_pair = Ed25519KeyPair::from_pkcs8(document.as_ref()).unwrap();

    let franking_key = vec![42u8; 32];
    let commitment = cinetrack::services::franking::commit(&franking_key, plaintext).unwrap();
    let message_id = Uuid::new_v4();
    // Signed over the client nonce, which is what a real sender knows: the row
    // id does not exist until the INSERT. See `franking::signing_payload`.
    let client_nonce = Uuid::new_v4();
    let signature = key_pair
        .sign(&cinetrack::services::franking::signing_payload(
            &commitment,
            client_nonce,
            cinetrack::services::franking::Parties {
                sender: sender_id,
                recipient: signed_for,
            },
        ))
        .as_ref()
        .to_vec();

    sqlx::query(
        r#"INSERT INTO user_identity_keys
            (user_id, exchange_public_key, signing_public_key, key_fingerprint)
        VALUES ($1, $2, $3, $4)
        ON CONFLICT (user_id) DO UPDATE SET signing_public_key = EXCLUDED.signing_public_key"#,
    )
    .bind(sender_id)
    .bind(vec![1u8; 32])
    .bind(key_pair.public_key().as_ref().to_vec())
    .bind("a".repeat(64))
    .execute(pool)
    .await
    .unwrap();

    // The insert trigger enforces an unblocked mutual follow as a database
    // invariant, not just an application rule, so the relationship has to exist
    // even when a test writes the row directly.
    for (follower, following) in [(sender_id, recipient_id), (recipient_id, sender_id)] {
        sqlx::query(
            r#"INSERT INTO follows (follower_id, following_id, status)
            VALUES ($1, $2, 'accepted')
            ON CONFLICT DO NOTHING"#,
        )
        .bind(follower)
        .bind(following)
        .execute(pool)
        .await
        .unwrap();
    }

    sqlx::query(
        r#"INSERT INTO direct_messages
            (id, sender_id, recipient_id, client_nonce, ciphertext, nonce,
             sender_ephemeral_key, franking_commitment, franking_signature)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)"#,
    )
    .bind(message_id)
    .bind(sender_id)
    .bind(recipient_id)
    .bind(client_nonce)
    .bind(vec![9u8; 64])
    .bind(vec![8u8; 12])
    .bind(vec![7u8; 32])
    .bind(&commitment)
    .bind(&signature)
    .execute(pool)
    .await
    .unwrap();

    (message_id, franking_key)
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn an_encrypted_message_can_be_reported_with_verifiable_evidence() {
    // The property the whole scheme exists for: the server cannot read this
    // message, and can still hand a moderator text the sender provably wrote.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (_, _, sender_id) =
        register_user(&app, "frankingsend", "fsend@mailbox.dev", "Pass1234").await;
    let (reporter_token, _, reporter_id) =
        register_user(&app, "frankingrecv", "frecv@mailbox.dev", "Pass1234").await;
    let sender_id = Uuid::parse_str(&sender_id).unwrap();
    let reporter_id = Uuid::parse_str(&reporter_id).unwrap();

    let plaintext = "an abusive message the server cannot read";
    let (message_id, franking_key) =
        insert_franked_message(&pool, sender_id, reporter_id, plaintext).await;

    let req = actix_test::TestRequest::post()
        .uri("/api/reports")
        .insert_header(("Authorization", format!("Bearer {reporter_token}")))
        .set_json(json!({
            "target_type": "message",
            "target_id": message_id,
            "reason": "harassment",
            "revealed_plaintext": plaintext,
            "franking_key": hex::encode(&franking_key),
        }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 201, "honest evidence should be accepted");

    // The stored report carries the verified text, marked as verified.
    let (verified, revealed, snapshot): (Option<bool>, Option<String>, Value) = sqlx::query_as(
        "SELECT franking_verified, revealed_plaintext, content_snapshot
             FROM user_reports WHERE target_id = $1",
    )
    .bind(message_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(verified, Some(true));
    assert_eq!(revealed.as_deref(), Some(plaintext));
    assert_eq!(snapshot["encrypted"], true);
    assert_eq!(snapshot["verified_plaintext"], plaintext);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_fabricated_report_against_an_encrypted_message_is_refused() {
    // Without verification, reporting an encrypted message would mean the
    // moderator sees whatever the reporter typed. This is the check that makes
    // the report button evidence rather than an accusation.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (_, _, sender_id) =
        register_user(&app, "fabricsend", "fabsend@mailbox.dev", "Pass1234").await;
    let (reporter_token, _, reporter_id) =
        register_user(&app, "fabricrecv", "fabrecv@mailbox.dev", "Pass1234").await;
    let sender_id = Uuid::parse_str(&sender_id).unwrap();
    let reporter_id = Uuid::parse_str(&reporter_id).unwrap();

    let (message_id, franking_key) =
        insert_franked_message(&pool, sender_id, reporter_id, "something harmless").await;

    let req = actix_test::TestRequest::post()
        .uri("/api/reports")
        .insert_header(("Authorization", format!("Bearer {reporter_token}")))
        .set_json(json!({
            "target_type": "message",
            "target_id": message_id,
            "reason": "threatening",
            "revealed_plaintext": "I will find you — words the sender never wrote",
            "franking_key": hex::encode(&franking_key),
        }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 400, "fabricated evidence must be refused");

    let stored =
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM user_reports WHERE target_id = $1")
            .bind(message_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(stored, 0, "a refused report must not be recorded at all");
}

/// The re-addressing the November review found. A message is sealed to a public
/// key, so whoever knows its text and franking key can seal it to somebody
/// else, and the sender's signature used to come along and verify there too.
/// It names both accounts now, and the server checks them before storing.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_signature_made_for_another_recipient_is_refused_at_send() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (sender_token, _, sender_id) =
        register_user(&app, "readdrsend", "readdrs@mailbox.dev", "Pass1234").await;
    let (_, _, recipient_id) =
        register_user(&app, "readdrrecv", "readdrr@mailbox.dev", "Pass1234").await;
    let (_, _, third_id) =
        register_user(&app, "readdrthird", "readdrt@mailbox.dev", "Pass1234").await;
    make_mutual_followers(
        &pool,
        Uuid::parse_str(&sender_id).unwrap(),
        Uuid::parse_str(&recipient_id).unwrap(),
    )
    .await;

    let signer = TestSigner::new();
    publish_signer_keys(&app, &sender_token, &signer, &"e".repeat(64)).await;

    let send = |body: Value| {
        actix_test::TestRequest::post()
            .uri("/api/messages/readdrrecv")
            .insert_header(("Authorization", format!("Bearer {sender_token}")))
            .set_json(body)
            .peer_addr(peer_addr())
            .to_request()
    };

    let resp = actix_test::call_service(
        &app,
        send(encrypted_body(
            &signer,
            Uuid::new_v4(),
            &sender_id,
            &third_id,
        )),
    )
    .await;
    assert_eq!(
        resp.status(),
        400,
        "a signature naming another recipient must not be stored in this conversation"
    );

    let resp = actix_test::call_service(
        &app,
        send(encrypted_body(
            &signer,
            Uuid::new_v4(),
            &sender_id,
            &recipient_id,
        )),
    )
    .await;
    assert_eq!(
        resp.status(),
        201,
        "the same sender signing for this recipient is accepted"
    );
}

/// A report checks the same binding. A row holding a signature for another
/// recipient — what a re-sealed copy written straight into the table would look
/// like — cannot be turned into evidence against its sender.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_report_on_a_message_signed_for_somebody_else_is_refused() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (_, _, sender_id) =
        register_user(&app, "resealsend", "resealsend@mailbox.dev", "Pass1234").await;
    let (reporter_token, _, reporter_id) =
        register_user(&app, "resealrecv", "resealrecv@mailbox.dev", "Pass1234").await;
    let (_, _, third_id) =
        register_user(&app, "resealthird", "resealthird@mailbox.dev", "Pass1234").await;
    let sender_id = Uuid::parse_str(&sender_id).unwrap();
    let reporter_id = Uuid::parse_str(&reporter_id).unwrap();
    let third_id = Uuid::parse_str(&third_id).unwrap();

    let report = |message_id: Uuid, plaintext: &str, franking_key: &[u8]| {
        actix_test::TestRequest::post()
            .uri("/api/reports")
            .insert_header(("Authorization", format!("Bearer {reporter_token}")))
            .set_json(json!({
                "target_type": "message",
                "target_id": message_id,
                "reason": "threatening",
                "revealed_plaintext": plaintext,
                "franking_key": hex::encode(franking_key),
            }))
            .peer_addr(peer_addr())
            .to_request()
    };

    // Each report directly after its insert: the helper publishes a fresh key
    // for the sender every time, and the row records none of its own.
    let plaintext = "written to somebody else";
    let (resealed, key) =
        insert_franked_message_signed_for(&pool, sender_id, reporter_id, third_id, plaintext).await;
    let resp = actix_test::call_service(&app, report(resealed, plaintext, &key)).await;
    assert_eq!(
        resp.status(),
        400,
        "a signature for another recipient is not evidence here"
    );

    let plaintext = "written to you";
    let (genuine, key) = insert_franked_message(&pool, sender_id, reporter_id, plaintext).await;
    let resp = actix_test::call_service(&app, report(genuine, plaintext, &key)).await;
    assert_eq!(
        resp.status(),
        201,
        "the same evidence signed for the reporter is accepted"
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_report_verifies_against_evidence_the_sender_really_signed() {
    // The whole franking loop, with real keys rather than fixtures: publish,
    // send a signed commitment, report with the revealed plaintext and key, and
    // have the server verify something it never could read.
    //
    // This is the test that pins the binding to the *client nonce*. A scheme
    // signing over the database id cannot be satisfied by any client — the id
    // does not exist until the INSERT — and every report would fail here.
    use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
    use hmac::{Hmac, KeyInit, Mac};

    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (sender_token, _, sender_id) =
        register_user(&app, "franksender", "franks@mailbox.dev", "Pass1234").await;
    let (recipient_token, _, recipient_id) =
        register_user(&app, "frankrecip", "frankr@mailbox.dev", "Pass1234").await;
    make_mutual_followers(
        &pool,
        Uuid::parse_str(&sender_id).unwrap(),
        Uuid::parse_str(&recipient_id).unwrap(),
    )
    .await;

    let rng = aws_lc_rs::rand::SystemRandom::new();
    let document = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    let signing_key = Ed25519KeyPair::from_pkcs8(document.as_ref()).unwrap();

    let mut keys = publish_keys_body(&"9".repeat(64));
    keys["signing_public_key"] = json!(hex::encode(signing_key.public_key().as_ref()));
    let req = actix_test::TestRequest::put()
        .uri("/api/encryption/keys")
        .insert_header(("Authorization", format!("Bearer {sender_token}")))
        .set_json(keys)
        .peer_addr(peer_addr())
        .to_request();
    assert!(actix_test::call_service(&app, req)
        .await
        .status()
        .is_success());

    let plaintext = "the message a moderator will end up reading";
    let franking_key = vec![0x5au8; 32];
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(&franking_key).unwrap();
    mac.update(plaintext.as_bytes());
    let commitment = mac.finalize().into_bytes().to_vec();

    let client_nonce = Uuid::new_v4();
    let mut signed = b"vazute/message-signature/v2".to_vec();
    signed.extend_from_slice(&commitment);
    signed.extend_from_slice(client_nonce.as_bytes());
    signed.extend_from_slice(Uuid::parse_str(&sender_id).unwrap().as_bytes());
    signed.extend_from_slice(Uuid::parse_str(&recipient_id).unwrap().as_bytes());
    let signature = signing_key.sign(&signed);

    // Both crypto fields are replaced below with ones derived from this test's
    // own key pair, so the signer here only supplies the rest of the envelope.
    let mut body = encrypted_body(&TestSigner::new(), client_nonce, &sender_id, &recipient_id);
    body["franking_commitment"] = json!(hex::encode(&commitment));
    body["franking_signature"] = json!(hex::encode(signature.as_ref()));
    let req = actix_test::TestRequest::post()
        .uri("/api/messages/frankrecip")
        .insert_header(("Authorization", format!("Bearer {sender_token}")))
        .set_json(body)
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 201);
    let sent: Value = actix_test::read_body_json(resp).await;
    let message_id = sent["id"].as_str().unwrap().to_string();

    let report = |plaintext: &str, key: &str| {
        actix_test::TestRequest::post()
            .uri("/api/reports")
            .insert_header(("Authorization", format!("Bearer {recipient_token}")))
            .set_json(json!({
                "target_type": "message",
                "target_id": message_id,
                "reason": "harassment",
                "revealed_plaintext": plaintext,
                "franking_key": key,
            }))
            .peer_addr(peer_addr())
            .to_request()
    };

    // Text the sender did not write does not open the commitment, so it cannot
    // become a report — which is the entire point of the scheme.
    assert_eq!(
        actix_test::call_service(
            &app,
            report("something they never said", &hex::encode(&franking_key))
        )
        .await
        .status(),
        400
    );

    let resp = actix_test::call_service(&app, report(plaintext, &hex::encode(&franking_key))).await;
    assert_eq!(resp.status(), 201, "verified evidence must be accepted");

    let (verified, stored_plaintext): (Option<bool>, Option<String>) = sqlx::query_as(
        "SELECT franking_verified, revealed_plaintext FROM user_reports WHERE target_id = $1",
    )
    .bind(Uuid::parse_str(&message_id).unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(verified, Some(true));
    assert_eq!(stored_plaintext.as_deref(), Some(plaintext));
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_report_survives_the_sender_rotating_their_keys() {
    // Abuse was disposable. `user_identity_keys` keeps one row per user and
    // publishing new keys overwrites it, while report verification read the
    // sender's *current* signing key. So:
    //
    //   1. send the abusive message
    //   2. rotate your keys
    //   3. the victim reports it
    //   4. the signature no longer verifies against a key that never signed it
    //
    // The signature itself never changes. Only the question of which key to
    // check it against, which the message now records at send time.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (sender_token, _, sender_id) =
        register_user(&app, "rotsender", "rotsend@mailbox.dev", "Pass1234").await;
    let (reporter_token, _, reporter_id) =
        register_user(&app, "rotreport", "rotrep@mailbox.dev", "Pass1234").await;
    make_mutual_followers(
        &pool,
        Uuid::parse_str(&sender_id).unwrap(),
        Uuid::parse_str(&reporter_id).unwrap(),
    )
    .await;

    use hmac::{KeyInit, Mac};

    let original = TestSigner::new();
    publish_signer_keys(&app, &sender_token, &original, &"b".repeat(64)).await;

    let plaintext = "the message the sender will try to rotate away from";
    let franking_key = vec![0x7au8; 32];
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(&franking_key).unwrap();
    mac.update(plaintext.as_bytes());
    let commitment = mac.finalize().into_bytes().to_vec();

    let client_nonce = Uuid::new_v4();
    let mut body = encrypted_body(&original, client_nonce, &sender_id, &reporter_id);
    body["franking_commitment"] = json!(hex::encode(&commitment));
    body["franking_signature"] =
        json!(original.signature_hex(&commitment, client_nonce, &sender_id, &reporter_id));

    let req = actix_test::TestRequest::post()
        .uri("/api/messages/rotreport")
        .insert_header(("Authorization", format!("Bearer {sender_token}")))
        .set_json(body)
        .peer_addr(peer_addr())
        .to_request();
    let sent: Value = actix_test::call_and_read_body_json(&app, req).await;
    let message_id = sent["id"].as_str().unwrap().to_string();

    // The sender rotates. A different key pair entirely, published over the old
    // row exactly as the endpoint does in production.
    let replacement = TestSigner::new();
    publish_signer_keys(&app, &sender_token, &replacement, &"c".repeat(64)).await;
    let current: Vec<u8> =
        sqlx::query_scalar("SELECT signing_public_key FROM user_identity_keys WHERE user_id = $1")
            .bind(Uuid::parse_str(&sender_id).unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        hex::encode(&current),
        replacement.public_hex(),
        "the directory must be holding the new key, or this test proves nothing"
    );

    // And the report still verifies, against the key that actually signed.
    let req = actix_test::TestRequest::post()
        .uri("/api/reports")
        .insert_header(("Authorization", format!("Bearer {reporter_token}")))
        .set_json(json!({
            "target_type": "message",
            "target_id": message_id,
            "reason": "harassment",
            "revealed_plaintext": plaintext,
            "franking_key": hex::encode(&franking_key),
        }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(
        actix_test::call_service(&app, req).await.status(),
        201,
        "rotating keys must not make an already-sent message unreportable"
    );

    let verified: Option<bool> =
        sqlx::query_scalar("SELECT franking_verified FROM user_reports WHERE target_id = $1")
            .bind(Uuid::parse_str(&message_id).unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(verified, Some(true));
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_message_signed_with_a_key_the_server_cannot_check_is_refused() {
    // The signature used to go into storage unverified, so a client sending a
    // wrong one produced a message that displayed perfectly and could never be
    // reported — the evidence is only checked when a victim tries to use it, by
    // which time it is far too late to tell them.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (sender_token, _, sender_id) =
        register_user(&app, "badsigsend", "badsig@mailbox.dev", "Pass1234").await;
    let (_, _, recipient_id) =
        register_user(&app, "badsigrecv", "badsigr@mailbox.dev", "Pass1234").await;
    make_mutual_followers(
        &pool,
        Uuid::parse_str(&sender_id).unwrap(),
        Uuid::parse_str(&recipient_id).unwrap(),
    )
    .await;

    let published = TestSigner::new();
    publish_signer_keys(&app, &sender_token, &published, &"d".repeat(64)).await;

    // Signed by somebody else. Structurally valid, verifiably not theirs.
    let impostor = TestSigner::new();
    let client_nonce = Uuid::new_v4();
    let mut body = encrypted_body(&published, client_nonce, &sender_id, &recipient_id);
    body["franking_signature"] =
        json!(impostor.signature_hex(&[0x44_u8; 32], client_nonce, &sender_id, &recipient_id));

    let req = actix_test::TestRequest::post()
        .uri("/api/messages/badsigrecv")
        .insert_header(("Authorization", format!("Bearer {sender_token}")))
        .set_json(body)
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(
        actix_test::call_service(&app, req).await.status(),
        400,
        "a signature the server cannot verify must be refused at send"
    );

    let stored: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM direct_messages WHERE sender_id = $1")
            .bind(Uuid::parse_str(&sender_id).unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(stored, 0, "nothing unverifiable may reach storage");
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn reporting_an_encrypted_message_without_evidence_is_refused() {
    // An encrypted message reported with no evidence cannot be moderated, and
    // accepting it would produce a report a moderator can do nothing with.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (_, _, sender_id) =
        register_user(&app, "noevidsend", "nesend@mailbox.dev", "Pass1234").await;
    let (reporter_token, _, reporter_id) =
        register_user(&app, "noevidrecv", "nerecv@mailbox.dev", "Pass1234").await;
    let sender_id = Uuid::parse_str(&sender_id).unwrap();
    let reporter_id = Uuid::parse_str(&reporter_id).unwrap();

    let (message_id, _) =
        insert_franked_message(&pool, sender_id, reporter_id, "encrypted content").await;

    let req = actix_test::TestRequest::post()
        .uri("/api/reports")
        .insert_header(("Authorization", format!("Bearer {reporter_token}")))
        .set_json(json!({
            "target_type": "message",
            "target_id": message_id,
            "reason": "spam",
        }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 400);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_plaintext_message_is_still_reported_without_evidence() {
    // Migration is gradual, so the old path has to keep working unchanged for
    // every message sent before encryption.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (sender_token, _, sender_id) =
        register_user(&app, "plainsend", "psend@mailbox.dev", "Pass1234").await;
    let (reporter_token, _, reporter_id) =
        register_user(&app, "plainrecv", "precv@mailbox.dev", "Pass1234").await;
    let sender_id = Uuid::parse_str(&sender_id).unwrap();
    let reporter_id = Uuid::parse_str(&reporter_id).unwrap();
    let _ = sender_token;

    for (follower, following) in [(sender_id, reporter_id), (reporter_id, sender_id)] {
        sqlx::query(
            "INSERT INTO follows (follower_id, following_id, status) VALUES ($1, $2, 'accepted')",
        )
        .bind(follower)
        .bind(following)
        .execute(&pool)
        .await
        .unwrap();
    }

    let message_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO direct_messages (sender_id, recipient_id, client_nonce, body)
        VALUES ($1, $2, gen_random_uuid(), 'a plaintext message from before encryption')
        RETURNING id"#,
    )
    .bind(sender_id)
    .bind(reporter_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let req = actix_test::TestRequest::post()
        .uri("/api/reports")
        .insert_header(("Authorization", format!("Bearer {reporter_token}")))
        .set_json(json!({
            "target_type": "message",
            "target_id": message_id,
            "reason": "harassment",
        }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 201);

    let (verified, snapshot): (Option<bool>, Value) = sqlx::query_as(
        "SELECT franking_verified, content_snapshot FROM user_reports WHERE target_id = $1",
    )
    .bind(message_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    // Nothing to verify: the server read this one itself.
    assert_eq!(verified, None);
    assert_eq!(snapshot["encrypted"], false);
    assert_eq!(
        snapshot["body"],
        "a plaintext message from before encryption"
    );
}

// ── End-to-end encryption key directory ───────────────────────

/// A syntactically valid publish payload. Values are fixtures, not real keys:
/// the server validates shape and stores bytes, and every cryptographic meaning
/// belongs to the clients.
fn publish_keys_body(fingerprint: &str) -> Value {
    json!({
        "exchange_public_key": "aa".repeat(32),
        "signing_public_key": "bb".repeat(32),
        "key_fingerprint": fingerprint,
        "recovery_wrapped_key": "ee".repeat(64),
        "recovery_kdf_salt": "ff".repeat(16),
        "recovery_kdf": { "memory_kib": 19456, "iterations": 2, "parallelism": 1 },
    })
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn encryption_keys_publish_and_are_readable_by_a_peer() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (owner_token, _, _) =
        register_user(&app, "keyowner", "keyowner@mailbox.dev", "Pass1234").await;
    let (peer_token, _, _) =
        register_user(&app, "keypeer", "keypeer@mailbox.dev", "Pass1234").await;

    // Before publishing, the account knows it has no keys — this is what a
    // client uses to tell first-time setup from restoring a backup.
    let req = actix_test::TestRequest::get()
        .uri("/api/encryption/keys")
        .insert_header(("Authorization", format!("Bearer {owner_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let body: Value = actix_test::call_and_read_body_json(&app, req).await;
    assert_eq!(body["has_keys"], false);

    let fingerprint = "1".repeat(64);
    let req = actix_test::TestRequest::put()
        .uri("/api/encryption/keys")
        .insert_header(("Authorization", format!("Bearer {owner_token}")))
        .set_json(publish_keys_body(&fingerprint))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body["generation"], 1);

    // A peer can read the public half in order to encrypt to this account.
    let req = actix_test::TestRequest::get()
        .uri("/api/encryption/keys/keyowner")
        .insert_header(("Authorization", format!("Bearer {peer_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let body: Value = actix_test::call_and_read_body_json(&app, req).await;
    assert_eq!(body["exchange_public_key"], "aa".repeat(32));
    assert_eq!(body["key_fingerprint"], fingerprint);
    // The private half is never part of a peer response.
    assert!(body.get("password_wrapped_key").is_none());
    assert!(body.get("recovery_wrapped_key").is_none());

    // Publishing again rotates, and the generation is what lets a peer notice a
    // cached key has been replaced. It carries the account password because a
    // replacement destroys both wrapped copies of the old private key; see
    // `replacing_encryption_keys_needs_the_account_password`.
    let mut rotation = publish_keys_body(&"2".repeat(64));
    rotation["current_password"] = json!("Pass1234");
    let req = actix_test::TestRequest::put()
        .uri("/api/encryption/keys")
        .insert_header(("Authorization", format!("Bearer {owner_token}")))
        .set_json(rotation)
        .peer_addr(peer_addr())
        .to_request();
    let body: Value = actix_test::call_and_read_body_json(&app, req).await;
    assert_eq!(body["generation"], 2);

    // Publishing is security-relevant, so it appears in the owner's timeline.
    let req = actix_test::TestRequest::get()
        .uri("/api/auth/security-activity")
        .insert_header(("Authorization", format!("Bearer {owner_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let activity: Value = actix_test::call_and_read_body_json(&app, req).await;
    let kinds: Vec<&str> = activity
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| entry["event_type"].as_str())
        .collect();
    assert!(
        kinds.contains(&"encryption_keys_published"),
        "key publication should be visible to the owner: {kinds:?}"
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_key_backup_is_returned_only_to_its_owner() {
    // The backup is opaque, but it is still the material an attacker needs in
    // order to attack the password offline. It must never leave the account.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (owner_token, _, _) =
        register_user(&app, "backupowner", "backupowner@mailbox.dev", "Pass1234").await;
    let (other_token, _, _) =
        register_user(&app, "backupother", "backupother@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::put()
        .uri("/api/encryption/keys")
        .insert_header(("Authorization", format!("Bearer {owner_token}")))
        .set_json(publish_keys_body(&"3".repeat(64)))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    let req = actix_test::TestRequest::get()
        .uri("/api/encryption/keys/backup")
        .insert_header(("Authorization", format!("Bearer {owner_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let body: Value = actix_test::call_and_read_body_json(&app, req).await;
    assert_eq!(body["recovery_wrapped_key"], "ee".repeat(64));
    assert_eq!(body["recovery_kdf"]["memory_kib"], 19456);
    // Nothing sealed under the account password: an account set up now has one
    // copy, and it is the one this server cannot open.
    assert!(body["password_wrapped_key"].is_null());
    assert!(body["password_kdf"].is_null());

    // Another account has its own (absent) backup, never this one's.
    let req = actix_test::TestRequest::get()
        .uri("/api/encryption/keys/backup")
        .insert_header(("Authorization", format!("Bearer {other_token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 404);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_blocked_account_cannot_be_found_in_the_key_directory() {
    // A blocked peer is invisible everywhere else. The key directory must not
    // become the one endpoint that confirms the account still exists.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (blocker_token, _, _) =
        register_user(&app, "keyblocker", "keyblocker@mailbox.dev", "Pass1234").await;
    let (blocked_token, _, _) =
        register_user(&app, "keyblocked", "keyblocked@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::put()
        .uri("/api/encryption/keys")
        .insert_header(("Authorization", format!("Bearer {blocked_token}")))
        .set_json(publish_keys_body(&"4".repeat(64)))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    let req = actix_test::TestRequest::post()
        .uri("/api/users/keyblocked/block")
        .insert_header(("Authorization", format!("Bearer {blocker_token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert!(actix_test::call_service(&app, req)
        .await
        .status()
        .is_success());

    let req = actix_test::TestRequest::get()
        .uri("/api/encryption/keys/keyblocked")
        .insert_header(("Authorization", format!("Bearer {blocker_token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(
        actix_test::call_service(&app, req).await.status(),
        404,
        "the key directory leaked a blocked account"
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn weak_key_backup_parameters_are_refused() {
    // The KDF floor is what keeps a stolen copy of the backup table expensive
    // to attack offline. A client asking for less is refused, not trusted.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, _) = register_user(&app, "weakkdf", "weakkdf@mailbox.dev", "Pass1234").await;

    let mut body = publish_keys_body(&"5".repeat(64));
    body["recovery_kdf"] = json!({ "memory_kib": 1024, "iterations": 1, "parallelism": 1 });

    let req = actix_test::TestRequest::put()
        .uri("/api/encryption/keys")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(body)
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 400);

    // And nothing was stored: a rejected publish must not leave a directory
    // entry whose backup never arrived.
    let req = actix_test::TestRequest::get()
        .uri("/api/encryption/keys")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let status: Value = actix_test::call_and_read_body_json(&app, req).await;
    assert_eq!(status["has_keys"], false);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn an_announced_season_with_no_episodes_is_not_a_gap() {
    // A season announced before it is scheduled reports zero episodes, and we
    // hold zero of them. That is a complete answer, not a missing one.
    //
    // Treating it as a gap withheld every caught-up show that has a next season
    // announced, parking it behind "fetching season N" forever — the episodes
    // do not exist yet, so nothing would ever arrive to clear it.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "announced", "announced@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();
    let today = chrono::Utc::now().date_naive();

    let show_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title)
        VALUES (780040, 'tv', 'Renewed Series') RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();

    // Season one: aired, fetched, one episode still unwatched.
    let season_one = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO seasons (media_id, season_number, episode_count, episodes_cached_at)
        VALUES ($1, 1, 2, NOW()) RETURNING id"#,
    )
    .bind(show_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let watched_episode = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO episodes (season_id, episode_number, name, air_date)
        VALUES ($1, 1, 'Seen', $2) RETURNING id"#,
    )
    .bind(season_one)
    .bind(today - chrono::Duration::days(20))
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO episodes (season_id, episode_number, name, air_date)
        VALUES ($1, 2, 'Next', $2)"#,
    )
    .bind(season_one)
    .bind(today - chrono::Duration::days(13))
    .execute(&pool)
    .await
    .unwrap();

    // Season two: renewed, not yet scheduled. Fetched, and genuinely empty.
    sqlx::query(
        r#"INSERT INTO seasons (media_id, season_number, episode_count, episodes_cached_at)
        VALUES ($1, 2, 0, NOW())"#,
    )
    .bind(show_id)
    .execute(&pool)
    .await
    .unwrap();

    sqlx::query("INSERT INTO user_media (user_id, media_id, status) VALUES ($1, $2, 'watching')")
        .bind(user_id)
        .bind(show_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        r#"INSERT INTO watch_history (user_id, media_id, episode_id, watched_at)
        VALUES ($1, $2, $3, NOW())"#,
    )
    .bind(user_id)
    .bind(show_id)
    .bind(watched_episode)
    .execute(&pool)
    .await
    .unwrap();

    let req = actix_test::TestRequest::get()
        .uri(&format!("/api/calendar/up-next?today={today}&limit=10"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let body: Value = actix_test::call_and_read_body_json(&app, req).await;

    assert!(
        body["awaiting_catalog"].as_array().unwrap().is_empty(),
        "an announced empty season was mistaken for a missing one: {body}"
    );
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    assert_eq!(body["items"][0]["season_number"], 1);
    assert_eq!(body["items"][0]["episode_number"], 2);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn unmarking_an_episode_reopens_a_completed_show() {
    // Marking recomputed the completion badge on every path; removing a watch
    // recomputed nothing. A finished show therefore kept claiming to be
    // completed with an episode now unwatched, and the only way back was to
    // watch it again.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "unwatcher", "unwatcher@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();
    let today = chrono::Utc::now().date_naive();

    // A show TMDB reports as finished, so the completion badge can apply.
    let show_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title, status)
        VALUES (780030, 'tv', 'Finished Series', 'Ended')
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let season_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO seasons (media_id, season_number, episode_count, episodes_cached_at)
        VALUES ($1, 1, 2, NOW()) RETURNING id"#,
    )
    .bind(show_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    for episode_number in 1..=2 {
        sqlx::query(
            r#"INSERT INTO episodes (season_id, episode_number, name, air_date)
            VALUES ($1, $2, 'Episode', $3)"#,
        )
        .bind(season_id)
        .bind(episode_number)
        .bind(today - chrono::Duration::days(30))
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::query("INSERT INTO user_media (user_id, media_id, status) VALUES ($1, $2, 'watching')")
        .bind(user_id)
        .bind(show_id)
        .execute(&pool)
        .await
        .unwrap();

    // Watch both episodes; the show is promoted to completed.
    for episode_number in 1..=2 {
        let req = actix_test::TestRequest::post()
            .uri(&format!(
                "/api/history/tv/780030/seasons/1/episodes/{episode_number}/watched"
            ))
            .insert_header(("Authorization", format!("Bearer {token}")))
            .peer_addr(peer_addr())
            .to_request();
        // 201 for a watch that did not exist; the endpoint answers 200 only
        // when it is repeating an earlier one.
        assert_eq!(actix_test::call_service(&app, req).await.status(), 201);
    }
    let status = sqlx::query_scalar::<_, String>(
        "SELECT status FROM user_media WHERE user_id = $1 AND media_id = $2",
    )
    .bind(user_id)
    .bind(show_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        status, "completed",
        "precondition: the show should be completed"
    );

    // Now unmark one episode.
    let req = actix_test::TestRequest::delete()
        .uri("/api/history/tv/780030/seasons/1/episodes/2/watched")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body["removed_count"], 1);

    // The episode is no longer watched, and the show no longer claims to be
    // finished. `completed_at` must be cleared with it: a CHECK constraint ties
    // the date to the status, so leaving it would have failed the write.
    let (status, completed_at) = sqlx::query_as::<_, (String, Option<chrono::NaiveDate>)>(
        "SELECT status, completed_at FROM user_media WHERE user_id = $1 AND media_id = $2",
    )
    .bind(user_id)
    .bind(show_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(status, "watching");
    assert_eq!(completed_at, None);

    let req = actix_test::TestRequest::get()
        .uri("/api/history/tv/780030/seasons/1/episodes")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let watched: Value = actix_test::call_and_read_body_json(&app, req).await;
    assert_eq!(watched.as_array().unwrap(), &[serde_json::json!(1)]);

    // Unmarking again is not an error: a double tap, or a retry after a dropped
    // connection, answers 200 with nothing removed.
    let req = actix_test::TestRequest::delete()
        .uri("/api/history/tv/780030/seasons/1/episodes/2/watched")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body["removed_count"], 0);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn unmarking_an_episode_is_scoped_to_the_caller() {
    // The endpoint addresses an episode, not a history row id, so ownership is
    // not implied by the path. Another account's watch must survive.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (owner_token, _, owner_id) =
        register_user(&app, "watchowner", "watchowner@mailbox.dev", "Pass1234").await;
    let (other_token, _, _) =
        register_user(&app, "watchother", "watchother@mailbox.dev", "Pass1234").await;
    let owner_id = Uuid::parse_str(&owner_id).unwrap();
    let today = chrono::Utc::now().date_naive();

    let show_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title, status)
        VALUES (780031, 'tv', 'Shared Series', 'Ended') RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let season_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO seasons (media_id, season_number, episode_count, episodes_cached_at)
        VALUES ($1, 1, 1, NOW()) RETURNING id"#,
    )
    .bind(show_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO episodes (season_id, episode_number, name, air_date)
        VALUES ($1, 1, 'Only', $2)"#,
    )
    .bind(season_id)
    .bind(today - chrono::Duration::days(10))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO user_media (user_id, media_id, status) VALUES ($1, $2, 'watching')")
        .bind(owner_id)
        .bind(show_id)
        .execute(&pool)
        .await
        .unwrap();

    let req = actix_test::TestRequest::post()
        .uri("/api/history/tv/780031/seasons/1/episodes/1/watched")
        .insert_header(("Authorization", format!("Bearer {owner_token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 201);

    // The other account unmarks the same episode: allowed, but it removes
    // nothing, because it has nothing of its own to remove.
    let req = actix_test::TestRequest::delete()
        .uri("/api/history/tv/780031/seasons/1/episodes/1/watched")
        .insert_header(("Authorization", format!("Bearer {other_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let body: Value = actix_test::call_and_read_body_json(&app, req).await;
    assert_eq!(body["removed_count"], 0);

    let still_watched = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM watch_history WHERE user_id = $1 AND media_id = $2",
    )
    .bind(owner_id)
    .bind(show_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        still_watched, 1,
        "another account erased the owner's history"
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn up_next_withholds_a_show_whose_earlier_season_is_not_cached() {
    // The Silo case, exactly as it happened in production.
    //
    // Season one was fetched and watched. The hourly release worker then cached
    // season three, because that is the one currently airing. Season two had
    // never been opened, so it existed as a row with no episodes. The queue
    // picked the lowest *cached* unwatched episode and confidently answered
    // "season three, episode one" — and the viewer watched it, out of order.
    //
    // The queue may not name an episode while a season before it is missing.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "gapviewer", "gapviewer@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();
    let today = chrono::Utc::now().date_naive();

    let show_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title)
        VALUES (780020, 'tv', 'Gapped Series')
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();

    // Season one: fetched, and every episode watched.
    let season_one = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO seasons (media_id, season_number, episode_count, episodes_cached_at)
        VALUES ($1, 1, 2, NOW()) RETURNING id"#,
    )
    .bind(show_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    for episode_number in 1..=2 {
        let episode_id = sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO episodes (season_id, episode_number, name, air_date)
            VALUES ($1, $2, 'Watched', $3) RETURNING id"#,
        )
        .bind(season_one)
        .bind(episode_number)
        .bind(today - chrono::Duration::days(400))
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO watch_history (user_id, media_id, episode_id, watched_at)
            VALUES ($1, $2, $3, NOW())"#,
        )
        .bind(user_id)
        .bind(show_id)
        .bind(episode_id)
        .execute(&pool)
        .await
        .unwrap();
    }

    // Season two: the provider says it has episodes; we hold none of them.
    sqlx::query(
        r#"INSERT INTO seasons (media_id, season_number, episode_count, episodes_cached_at)
        VALUES ($1, 2, 10, NULL)"#,
    )
    .bind(show_id)
    .execute(&pool)
    .await
    .unwrap();

    // Season three: fetched by the release worker, because it is airing now.
    let season_three = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO seasons (media_id, season_number, episode_count, episodes_cached_at)
        VALUES ($1, 3, 1, NOW()) RETURNING id"#,
    )
    .bind(show_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let season_three_first = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO episodes (season_id, episode_number, name, air_date)
        VALUES ($1, 1, 'Spoiler', $2) RETURNING id"#,
    )
    .bind(season_three)
    .bind(today - chrono::Duration::days(1))
    .fetch_one(&pool)
    .await
    .unwrap();

    sqlx::query("INSERT INTO user_media (user_id, media_id, status) VALUES ($1, $2, 'watching')")
        .bind(user_id)
        .bind(show_id)
        .execute(&pool)
        .await
        .unwrap();

    let req = actix_test::TestRequest::get()
        .uri(&format!("/api/calendar/up-next?today={today}&limit=10"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let body: Value = actix_test::call_and_read_body_json(&app, req).await;

    // The season-three episode must not be offered.
    let offered: Vec<&str> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["episode_id"].as_str().unwrap())
        .collect();
    assert!(
        !offered.contains(&season_three_first.to_string().as_str()),
        "the queue offered a season-three episode while season two was missing: {offered:?}"
    );

    // Instead the show is reported as waiting on its catalogue, naming the gap.
    let awaiting = body["awaiting_catalog"].as_array().unwrap();
    assert_eq!(
        awaiting.len(),
        1,
        "expected the show to be withheld: {body}"
    );
    assert_eq!(awaiting[0]["tmdb_id"], 780020);
    assert_eq!(awaiting[0]["missing_season_number"], 2);

    // Once season two is cached, the queue answers with its first episode.
    let season_two = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM seasons WHERE media_id = $1 AND season_number = 2",
    )
    .bind(show_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    for episode_number in 1..=10 {
        sqlx::query(
            r#"INSERT INTO episodes (season_id, episode_number, name, air_date)
            VALUES ($1, $2, 'Filled', $3)"#,
        )
        .bind(season_two)
        .bind(episode_number)
        .bind(today - chrono::Duration::days(200))
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::query("UPDATE seasons SET episodes_cached_at = NOW() WHERE id = $1")
        .bind(season_two)
        .execute(&pool)
        .await
        .unwrap();

    let req = actix_test::TestRequest::get()
        .uri(&format!("/api/calendar/up-next?today={today}&limit=10"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let body: Value = actix_test::call_and_read_body_json(&app, req).await;

    assert!(
        body["awaiting_catalog"].as_array().unwrap().is_empty(),
        "the gap is filled, so nothing should still be withheld: {body}"
    );
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    assert_eq!(body["items"][0]["season_number"], 2);
    assert_eq!(body["items"][0]["episode_number"], 1);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_up_next_keeps_recent_activity_ahead_of_new_dormant_releases() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "upnextorder", "upnextorder@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();
    let today = chrono::Utc::now().date_naive();

    let dormant_show_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title)
        VALUES (780010, 'tv', 'Dormant Fresh Release')
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let dormant_season_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO seasons (media_id, season_number) VALUES ($1, 1) RETURNING id",
    )
    .bind(dormant_show_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let dormant_watched_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO episodes (season_id, episode_number, name, air_date)
        VALUES ($1, 1, 'Dormant Show Start', $2)
        RETURNING id"#,
    )
    .bind(dormant_season_id)
    .bind(today - chrono::Duration::days(100))
    .fetch_one(&pool)
    .await
    .unwrap();
    let dormant_next_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO episodes (season_id, episode_number, name, air_date)
        VALUES ($1, 2, 'Fresh Episode', $2)
        RETURNING id"#,
    )
    .bind(dormant_season_id)
    .bind(today - chrono::Duration::days(1))
    .fetch_one(&pool)
    .await
    .unwrap();

    let active_show_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title)
        VALUES (780011, 'tv', 'Active Older Series')
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let active_season_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO seasons (media_id, season_number) VALUES ($1, 1) RETURNING id",
    )
    .bind(active_show_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let active_watched_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO episodes (season_id, episode_number, name, air_date)
        VALUES ($1, 1, 'Active Show Start', $2)
        RETURNING id"#,
    )
    .bind(active_season_id)
    .bind(today - chrono::Duration::days(60))
    .fetch_one(&pool)
    .await
    .unwrap();
    let active_next_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO episodes (season_id, episode_number, name, air_date)
        VALUES ($1, 2, 'Old Episode', $2)
        RETURNING id"#,
    )
    .bind(active_season_id)
    .bind(today - chrono::Duration::days(30))
    .fetch_one(&pool)
    .await
    .unwrap();

    sqlx::query(
        r#"INSERT INTO user_media (user_id, media_id, status)
        VALUES ($1, $2, 'watching'), ($1, $3, 'watching')"#,
    )
    .bind(user_id)
    .bind(dormant_show_id)
    .bind(active_show_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO watch_history
            (user_id, media_id, episode_id, watched_at)
        VALUES
            ($1, $2, $3, NOW() - INTERVAL '90 days'),
            ($1, $4, $5, NOW())"#,
    )
    .bind(user_id)
    .bind(dormant_show_id)
    .bind(dormant_watched_id)
    .bind(active_show_id)
    .bind(active_watched_id)
    .execute(&pool)
    .await
    .unwrap();

    let req = actix_test::TestRequest::get()
        .uri(&format!("/api/calendar/up-next?today={today}&limit=1"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let body: Value = actix_test::call_and_read_body_json(&app, req).await;
    let items = body["items"].as_array().unwrap();

    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["episode_id"], active_next_id.to_string());
    assert_eq!(items[0]["title"], "Active Older Series");
    assert_ne!(items[0]["episode_id"], dormant_next_id.to_string());

    let req = actix_test::TestRequest::get()
        .uri(&format!("/api/calendar/up-next?today={today}&limit=2"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let body: Value = actix_test::call_and_read_body_json(&app, req).await;
    let items = body["items"].as_array().unwrap();
    assert_eq!(items[0]["episode_id"], active_next_id.to_string());
    assert_eq!(items[1]["episode_id"], dormant_next_id.to_string());
    assert!(
        items[0]["air_date"].as_str().unwrap() < items[1]["air_date"].as_str().unwrap(),
        "recent viewing activity must outrank a newer dormant release"
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_calendar_episode_actions_are_idempotent_and_owner_scoped() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "episodeplan", "episodeplan@mailbox.dev", "Pass1234").await;
    let (other_token, _, other_user_id) = register_user(
        &app,
        "episodeplanother",
        "episodeplanother@mailbox.dev",
        "Pass1234",
    )
    .await;
    let user_id = Uuid::parse_str(&user_id).unwrap();
    let other_user_id = Uuid::parse_str(&other_user_id).unwrap();

    let media_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title)
        VALUES (781001, 'tv', 'Episode Actions')
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let season_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO seasons (media_id, season_number) VALUES ($1, 1) RETURNING id",
    )
    .bind(media_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let episode_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO episodes (season_id, episode_number, name, air_date)
        VALUES ($1, 1, 'Action Episode', CURRENT_DATE - 1)
        RETURNING id"#,
    )
    .bind(season_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO user_media (user_id, media_id, status) VALUES ($1, $2, 'plan_to_watch')",
    )
    .bind(user_id)
    .bind(media_id)
    .execute(&pool)
    .await
    .unwrap();

    let req = actix_test::TestRequest::get()
        .uri("/api/calendar/new")
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 401);

    let req = actix_test::TestRequest::get()
        .uri("/api/calendar/up-next")
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 401);

    let plan_uri = format!("/api/calendar/episodes/{episode_id}/plan");
    for expected_status in [201, 200] {
        let req = actix_test::TestRequest::put()
            .uri(&plan_uri)
            .insert_header(("Authorization", format!("Bearer {token}")))
            .peer_addr(peer_addr())
            .to_request();
        assert_eq!(
            actix_test::call_service(&app, req).await.status(),
            expected_status
        );
    }

    let req = actix_test::TestRequest::delete()
        .uri(&plan_uri)
        .insert_header(("Authorization", format!("Bearer {other_token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM episode_plans WHERE user_id = $1 AND episode_id = $2",
        )
        .bind(user_id)
        .bind(episode_id)
        .fetch_one(&pool)
        .await
        .unwrap(),
        1
    );

    for (request_token, expected_status) in [(&other_token, 404), (&token, 201), (&token, 200)] {
        let req = actix_test::TestRequest::post()
            .uri(&format!("/api/calendar/episodes/{episode_id}/watched"))
            .insert_header(("Authorization", format!("Bearer {request_token}")))
            .peer_addr(peer_addr())
            .to_request();
        assert_eq!(
            actix_test::call_service(&app, req).await.status(),
            expected_status
        );
    }

    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM watch_history WHERE user_id = $1 AND episode_id = $2",
        )
        .bind(user_id)
        .bind(episode_id)
        .fetch_one(&pool)
        .await
        .unwrap(),
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT status FROM user_media WHERE user_id = $1 AND media_id = $2",
        )
        .bind(user_id)
        .bind(media_id)
        .fetch_one(&pool)
        .await
        .unwrap(),
        "watching"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM episode_plans WHERE user_id = $1 AND episode_id = $2",
        )
        .bind(user_id)
        .bind(episode_id)
        .fetch_one(&pool)
        .await
        .unwrap(),
        0
    );

    let trigger_episode_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO episodes (season_id, episode_number, name, air_date)
        VALUES ($1, 2, 'Trigger Episode', CURRENT_DATE)
        RETURNING id"#,
    )
    .bind(season_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO episode_plans (user_id, episode_id) VALUES ($1, $2)")
        .bind(user_id)
        .bind(trigger_episode_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        r#"INSERT INTO watch_history (user_id, media_id, episode_id)
        VALUES ($1, $2, $3)"#,
    )
    .bind(user_id)
    .bind(media_id)
    .bind(trigger_episode_id)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM episode_plans WHERE user_id = $1 AND episode_id = $2",
        )
        .bind(user_id)
        .bind(trigger_episode_id)
        .fetch_one(&pool)
        .await
        .unwrap(),
        0
    );

    let req = actix_test::TestRequest::put()
        .uri(&plan_uri)
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 409);

    let req = actix_test::TestRequest::put()
        .uri("/api/calendar/preferences")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .set_json(json!({"country_code": "../../../"}))
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 400);

    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM watch_history WHERE user_id = $1")
            .bind(other_user_id)
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_warm_episode_cache_avoids_upstream_request() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, _) =
        register_user(&app, "episodecache", "episodecache@mailbox.dev", "Pass1234").await;

    let media_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title)
        VALUES (993001, 'tv', 'Cached Episode Show')
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let season_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO seasons
            (media_id, season_number, name, episode_count, episodes_cached_at)
        VALUES ($1, 1, 'Season 1', 1, NOW())
        RETURNING id"#,
    )
    .bind(media_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO episodes (season_id, episode_number, name, runtime_minutes)
        VALUES ($1, 1, 'Cached Episode', 42)"#,
    )
    .bind(season_id)
    .execute(&pool)
    .await
    .unwrap();

    let req = actix_test::TestRequest::get()
        .uri(&format!("/api/media/{media_id}/seasons/1/episodes"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;

    assert_eq!(resp.status(), 200);
    let episodes: Value = actix_test::read_body_json(resp).await;
    assert_eq!(episodes.as_array().unwrap().len(), 1);
    assert_eq!(episodes[0]["name"], "Cached Episode");
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_refreshing_a_season_rewrites_only_changed_episodes() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let upstream = actix_web::rt::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = vec![0_u8; 4096];
        let read = stream.read(&mut request).await.unwrap();
        let request = String::from_utf8_lossy(&request[..read]);
        assert!(request.starts_with("GET /tv/993011/season/1?"));
        // Episode 1 is what the database holds, NULLs included. Episode 2 got an air date.
        let body = r#"{
            "episodes": [
                {"episode_number": 1, "name": "Same", "air_date": "2026-01-01"},
                {"episode_number": 2, "name": "Dated", "air_date": "2026-01-08"}
            ]
        }"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    });

    let pool = setup_pool().await;
    clean_db(&pool).await;
    let mut config = test_config();
    config.tmdb_base_url = format!("http://{address}");
    let app = actix_test::init_service(create_app_with_config(pool.clone(), config)).await;
    let (token, _, _) = register_user(&app, "sameeps", "sameeps@mailbox.dev", "Pass1234").await;

    let media_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title)
        VALUES (993011, 'tv', 'Unchanged Show')
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let season_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO seasons (media_id, season_number, name, episode_count)
        VALUES ($1, 1, 'Season 1', 2)
        RETURNING id"#,
    )
    .bind(media_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO episodes (season_id, episode_number, name, air_date)
        VALUES ($1, 1, 'Same', '2026-01-01'), ($1, 2, 'Dated', NULL)"#,
    )
    .bind(season_id)
    .execute(&pool)
    .await
    .unwrap();

    // `xmin` names the transaction that wrote a row version, so it shows a rewrite
    // that left every value as it was.
    let versions = || {
        sqlx::query_as::<_, (String, Option<chrono::NaiveDate>)>(
            "SELECT xmin::text, air_date FROM episodes WHERE season_id = $1 ORDER BY episode_number",
        )
        .bind(season_id)
        .fetch_all(&pool)
    };
    let before = versions().await.unwrap();

    let req = actix_test::TestRequest::get()
        .uri(&format!("/api/media/{media_id}/seasons/1/episodes"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    upstream.await.unwrap();

    let after = versions().await.unwrap();
    assert_eq!(
        after[0].0, before[0].0,
        "an unchanged episode was rewritten"
    );
    assert_ne!(after[1].0, before[1].0);
    assert_eq!(after[1].1, chrono::NaiveDate::from_ymd_opt(2026, 1, 8));
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_refreshing_a_season_drops_episodes_tmdb_no_longer_lists() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let upstream = actix_web::rt::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = vec![0_u8; 4096];
        let read = stream.read(&mut request).await.unwrap();
        let request = String::from_utf8_lossy(&request[..read]);
        assert!(request.starts_with("GET /tv/993010/season/1?"));
        // The season was renumbered upstream and now holds two episodes.
        let body = r#"{
            "episodes": [
                {"episode_number": 1, "name": "First", "air_date": "2026-01-01"},
                {"episode_number": 2, "name": "Second", "air_date": "2026-01-08"}
            ]
        }"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    });

    let pool = setup_pool().await;
    clean_db(&pool).await;
    let mut config = test_config();
    config.tmdb_base_url = format!("http://{address}");
    let app = actix_test::init_service(create_app_with_config(pool.clone(), config)).await;
    let (token, _, user_id) =
        register_user(&app, "staleeps", "staleeps@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();

    let media_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title)
        VALUES (993010, 'tv', 'Renumbered Show')
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    // No `episodes_cached_at`, so the request below refreshes from upstream.
    let season_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO seasons (media_id, season_number, name, episode_count)
        VALUES ($1, 1, 'Season 1', 4)
        RETURNING id"#,
    )
    .bind(media_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    for number in 1..=4 {
        sqlx::query(
            r#"INSERT INTO episodes (season_id, episode_number, name, air_date)
            VALUES ($1, $2, $3, '2026-01-01')"#,
        )
        .bind(season_id)
        .bind(number)
        .bind(format!("Episode {number}"))
        .execute(&pool)
        .await
        .unwrap();
    }

    // Episode 3 is gone upstream too, but the user watched it. Their history
    // outranks the catalog, so it has to survive the sweep; only the untouched
    // episode 4 may go.
    let watched_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM episodes WHERE season_id = $1 AND episode_number = 3",
    )
    .bind(season_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO watch_history (user_id, media_id, episode_id, watched_at) VALUES ($1, $2, $3, NOW())",
    )
    .bind(user_id)
    .bind(media_id)
    .bind(watched_id)
    .execute(&pool)
    .await
    .unwrap();

    let req = actix_test::TestRequest::get()
        .uri(&format!("/api/media/{media_id}/seasons/1/episodes"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let remaining = sqlx::query_scalar::<_, i32>(
        "SELECT episode_number FROM episodes WHERE season_id = $1 ORDER BY episode_number",
    )
    .bind(season_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(remaining, vec![1, 2, 3]);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM watch_history WHERE user_id = $1")
            .bind(user_id)
            .fetch_one(&pool)
            .await
            .unwrap(),
        1
    );
    upstream.await.unwrap();
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_stale_episode_cache_survives_upstream_failure() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let mut config = test_config();
    config.tmdb_base_url = "http://127.0.0.1:9".to_string();
    config.tmdb_timeout_seconds = 1;
    let app = actix_test::init_service(create_app_with_config(pool.clone(), config)).await;
    let (token, _, _) = register_user(
        &app,
        "staleepisodes",
        "staleepisodes@mailbox.dev",
        "Pass1234",
    )
    .await;

    let media_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title)
        VALUES (993002, 'tv', 'Stale Episode Show')
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let season_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO seasons
            (media_id, season_number, name, episode_count, episodes_cached_at)
        VALUES ($1, 1, 'Season 1', 1, NOW() - INTERVAL '2 days')
        RETURNING id"#,
    )
    .bind(media_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO episodes (season_id, episode_number, name, runtime_minutes)
        VALUES ($1, 1, 'Stale but available', 41)"#,
    )
    .bind(season_id)
    .execute(&pool)
    .await
    .unwrap();

    let req = actix_test::TestRequest::get()
        .uri(&format!("/api/media/{media_id}/seasons/1/episodes"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;

    assert_eq!(resp.status(), 200);
    let episodes: Value = actix_test::read_body_json(resp).await;
    assert_eq!(episodes[0]["name"], "Stale but available");
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_mark_episode_watched_is_idempotent_and_creates_tracking() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "episodewatch", "episodewatch@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();

    let media_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title, runtime_minutes)
        VALUES (991101, 'tv', 'Episode Watch Test', 45)
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let season_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO seasons
            (media_id, season_number, name, episode_count, episodes_cached_at)
        VALUES ($1, 1, 'Season 1', 2, NOW())
        RETURNING id"#,
    )
    .bind(media_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO episodes (season_id, episode_number, name, runtime_minutes)
        VALUES ($1, 1, 'Pilot', 42), ($1, 2, 'Second', 44)"#,
    )
    .bind(season_id)
    .execute(&pool)
    .await
    .unwrap();

    let uri = "/api/history/tv/991101/seasons/1/episodes/2/watched";
    let first_req = actix_test::TestRequest::post()
        .uri(uri)
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let second_req = actix_test::TestRequest::post()
        .uri(uri)
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let (first_resp, second_resp) = futures_util::future::join(
        actix_test::call_service(&app, first_req),
        actix_test::call_service(&app, second_req),
    )
    .await;
    let statuses = [first_resp.status(), second_resp.status()];
    assert_eq!(
        statuses
            .iter()
            .filter(|status| status.as_u16() == 201)
            .count(),
        1
    );
    assert_eq!(
        statuses
            .iter()
            .filter(|status| status.as_u16() == 200)
            .count(),
        1
    );

    let counts = sqlx::query_as::<_, (i64, i64)>(
        r#"SELECT
            (SELECT COUNT(*) FROM user_media WHERE user_id = $1 AND media_id = $2),
            (SELECT COUNT(*) FROM watch_history WHERE user_id = $1 AND media_id = $2)"#,
    )
    .bind(user_id)
    .bind(media_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(counts, (1, 1));

    let status = sqlx::query_scalar::<_, String>(
        "SELECT status FROM user_media WHERE user_id = $1 AND media_id = $2",
    )
    .bind(user_id)
    .bind(media_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(status, "watching");

    let req = actix_test::TestRequest::get()
        .uri("/api/history/tv/991101/seasons/1/episodes")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body, json!([2]));

    let req = actix_test::TestRequest::post()
        .uri("/api/history/tv/0/seasons/1/episodes/1/watched")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 400);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_bulk_episode_watch_is_idempotent_bounded_and_updates_progress() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "bulkwatch", "bulkwatch@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();

    let media_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media
            (tmdb_id, media_type, title, status, metadata_level, tmdb_cached_at)
        VALUES (991201, 'tv', 'Bulk Watch Test', 'Returning Series', 'detail', NOW())
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let season_one_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO seasons
            (media_id, season_number, name, episode_count, episodes_cached_at)
        VALUES ($1, 1, 'Season 1', 2, NOW())
        RETURNING id"#,
    )
    .bind(media_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let season_two_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO seasons
            (media_id, season_number, name, episode_count, episodes_cached_at)
        VALUES ($1, 2, 'Season 2', 4, NOW())
        RETURNING id"#,
    )
    .bind(media_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let season_one_episodes = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO episodes (season_id, episode_number, name, air_date)
        VALUES
            ($1, 1, 'S1 First', CURRENT_DATE - 20),
            ($1, 2, 'S1 Second', CURRENT_DATE - 10)
        RETURNING id"#,
    )
    .bind(season_one_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    let season_two_episodes = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO episodes (season_id, episode_number, name, air_date)
        VALUES
            ($1, 1, 'S2 First', CURRENT_DATE - 3),
            ($1, 2, 'S2 Second', CURRENT_DATE - 2),
            ($1, 3, 'S2 Third', CURRENT_DATE - 1),
            ($1, 4, 'S2 Future', CURRENT_DATE + 10)
        RETURNING id"#,
    )
    .bind(season_two_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO user_media (user_id, media_id, status)
        VALUES ($1, $2, 'on_hold')"#,
    )
    .bind(user_id)
    .bind(media_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO watch_history (user_id, media_id, episode_id)
        VALUES ($1, $2, $3)"#,
    )
    .bind(user_id)
    .bind(media_id)
    .bind(season_one_episodes[0])
    .execute(&pool)
    .await
    .unwrap();
    for episode_id in [season_one_episodes[1], season_two_episodes[0]] {
        sqlx::query("INSERT INTO episode_plans (user_id, episode_id) VALUES ($1, $2)")
            .bind(user_id)
            .bind(episode_id)
            .execute(&pool)
            .await
            .unwrap();
    }

    let through_uri = "/api/history/tv/991201/seasons/2/episodes/2/watched-through";
    let first_req = actix_test::TestRequest::post()
        .uri(through_uri)
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let second_req = actix_test::TestRequest::post()
        .uri(through_uri)
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let (first_resp, second_resp) = futures_util::future::join(
        actix_test::call_service(&app, first_req),
        actix_test::call_service(&app, second_req),
    )
    .await;
    assert_eq!(first_resp.status(), 200);
    assert_eq!(second_resp.status(), 200);
    let first_body: Value = actix_test::read_body_json(first_resp).await;
    let second_body: Value = actix_test::read_body_json(second_resp).await;
    assert_eq!(
        first_body["marked_count"].as_i64().unwrap()
            + second_body["marked_count"].as_i64().unwrap(),
        3
    );
    assert_eq!(first_body["candidate_count"], 4);
    assert_eq!(second_body["candidate_count"], 4);

    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT status FROM user_media WHERE user_id = $1 AND media_id = $2",
        )
        .bind(user_id)
        .bind(media_id)
        .fetch_one(&pool)
        .await
        .unwrap(),
        "watching"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM episode_plans WHERE user_id = $1",)
            .bind(user_id)
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );

    let req = actix_test::TestRequest::get()
        .uri("/api/history/tv/991201/progress")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let progress: Value = actix_test::call_and_read_body_json(&app, req).await;
    assert_eq!(progress[0]["season_number"], 1);
    assert_eq!(progress[0]["watched_count"], 2);
    assert_eq!(progress[1]["season_number"], 2);
    assert_eq!(progress[1]["watched_count"], 2);

    let req = actix_test::TestRequest::post()
        .uri("/api/history/tv/991201/seasons/2/watched")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body["candidate_count"], 3);
    assert_eq!(body["marked_count"], 1);
    assert_eq!(body["already_watched_count"], 2);

    assert_eq!(
        sqlx::query_scalar::<_, Vec<i32>>(
            r#"SELECT ARRAY_AGG(DISTINCT episodes.episode_number ORDER BY episodes.episode_number)
            FROM watch_history
            JOIN episodes ON episodes.id = watch_history.episode_id
            WHERE watch_history.user_id = $1
              AND episodes.season_id = $2"#,
        )
        .bind(user_id)
        .bind(season_two_id)
        .fetch_one(&pool)
        .await
        .unwrap(),
        vec![1, 2, 3]
    );

    for uri in [
        "/api/history/tv/991201/seasons/2/episodes/4/watched",
        "/api/history/tv/991201/seasons/2/episodes/4/watched-through",
    ] {
        let req = actix_test::TestRequest::post()
            .uri(uri)
            .insert_header(("Authorization", format!("Bearer {token}")))
            .peer_addr(peer_addr())
            .to_request();
        let resp = actix_test::call_service(&app, req).await;
        assert_eq!(resp.status(), 400, "{uri} must reject future episodes");
    }

    let req = actix_test::TestRequest::post()
        .uri(&format!(
            "/api/calendar/episodes/{}/watched",
            season_two_episodes[3]
        ))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 400);

    let future_watch_count = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM watch_history WHERE user_id = $1 AND episode_id = $2",
    )
    .bind(user_id)
    .bind(season_two_episodes[3])
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(future_watch_count, 0);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_episode_detail_is_authenticated_and_user_scoped() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) = register_user(
        &app,
        "episodedetail",
        "episodedetail@mailbox.dev",
        "Pass1234",
    )
    .await;
    let user_id = Uuid::parse_str(&user_id).unwrap();
    let (other_token, _, _) =
        register_user(&app, "episodeother", "episodeother@mailbox.dev", "Pass1234").await;

    let media_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media
            (tmdb_id, media_type, title, poster_path, backdrop_path)
        VALUES (991301, 'tv', 'Episode Detail Show', '/poster.jpg', '/backdrop.jpg')
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let season_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO seasons (media_id, season_number, name, episode_count)
        VALUES ($1, 2, 'Second Season', 1)
        RETURNING id"#,
    )
    .bind(media_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let episode_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO episodes
            (season_id, episode_number, name, overview, runtime_minutes, air_date, still_path)
        VALUES ($1, 3, 'The Detail', 'A complete synopsis', 52, CURRENT_DATE - 1, '/still.jpg')
        RETURNING id"#,
    )
    .bind(season_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO user_media (user_id, media_id, status) VALUES ($1, $2, 'watching')")
        .bind(user_id)
        .bind(media_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO episode_plans (user_id, episode_id) VALUES ($1, $2)")
        .bind(user_id)
        .bind(episode_id)
        .execute(&pool)
        .await
        .unwrap();

    let uri = format!("/api/media/episodes/{episode_id}");
    let req = actix_test::TestRequest::get()
        .uri(&uri)
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 401);

    let req = actix_test::TestRequest::get()
        .uri(&uri)
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body["episode_id"], episode_id.to_string());
    assert_eq!(body["tmdb_id"], 991301);
    assert_eq!(body["season_number"], 2);
    assert_eq!(body["episode_number"], 3);
    assert_eq!(body["tracking_status"], "watching");
    assert_eq!(body["is_available"], true);
    assert_eq!(body["is_planned"], true);
    assert_eq!(body["is_watched"], false);
    assert_eq!(body["watch_count"], 0);
    assert!(body["last_watched_at"].is_null());

    let req = actix_test::TestRequest::get()
        .uri(&uri)
        .insert_header(("Authorization", format!("Bearer {other_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let other_body: Value = actix_test::call_and_read_body_json(&app, req).await;
    assert!(other_body["tracking_status"].is_null());
    assert_eq!(other_body["is_planned"], false);
    assert_eq!(other_body["is_watched"], false);

    sqlx::query("INSERT INTO watch_history (user_id, media_id, episode_id) VALUES ($1, $2, $3)")
        .bind(user_id)
        .bind(media_id)
        .bind(episode_id)
        .execute(&pool)
        .await
        .unwrap();
    let req = actix_test::TestRequest::get()
        .uri(&uri)
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let watched_body: Value = actix_test::call_and_read_body_json(&app, req).await;
    assert_eq!(watched_body["is_planned"], false);
    assert_eq!(watched_body["is_watched"], true);
    assert_eq!(watched_body["watch_count"], 1);
    assert!(watched_body["last_watched_at"].is_string());

    let missing_uri = format!("/api/media/episodes/{}", Uuid::new_v4());
    let req = actix_test::TestRequest::get()
        .uri(&missing_uri)
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 404);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_media_rejects_invalid_upstream_parameters() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, _) =
        register_user(&app, "mediaparams", "mediaparams@mailbox.dev", "Pass1234").await;

    for uri in [
        "/api/media/-1?type=movie",
        "/api/media/1?type=person",
        "/api/media/1/seasons/10000/episodes",
        "/api/media/1/seasons/-1/episodes",
    ] {
        let req = actix_test::TestRequest::get()
            .uri(uri)
            .insert_header(("Authorization", format!("Bearer {token}")))
            .peer_addr(peer_addr())
            .to_request();
        let resp = actix_test::call_service(&app, req).await;
        assert_eq!(resp.status(), 400, "unexpected status for {uri}");
    }
}

// ── User Profile Tests ────────────────────────────────────────

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_public_profile_hides_email() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    register_user(&app, "pubuser", "pub@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::get()
        .uri("/api/users/pubuser")
        .peer_addr(peer_addr())
        .to_request();

    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body["username"], "pubuser");
    assert!(
        body.get("email").is_none() || body["email"].is_null(),
        "Public profile should not expose email"
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_profile_lookup_is_case_insensitive() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    register_user(&app, "CaseProfile", "case-profile@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::get()
        .uri("/api/users/caseprofile")
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;

    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body["username"], "CaseProfile");
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_update_profile() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (token, _, _) = register_user(&app, "edituser", "edit@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::patch()
        .uri("/api/users/me")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({ "bio": "Hello world" }))
        .peer_addr(peer_addr())
        .to_request();

    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body["bio"], "Hello world");
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_update_profile_rejects_direct_avatar_urls() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (token, _, _) = register_user(&app, "xssuser", "xss@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::patch()
        .uri("/api/users/me")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({ "avatar_url": "https://example.com/avatar.png" }))
        .peer_addr(peer_addr())
        .to_request();

    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 400);
}

// ── Account Deletion Tests ────────────────────────────────────

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_account_export_requires_password_and_excludes_credentials() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, refresh_token, _) =
        register_user(&app, "exportuser", "export@mailbox.dev", "Pass1234").await;

    let unauthenticated = actix_test::TestRequest::post()
        .uri("/api/users/me/export")
        .set_json(json!({ "password": "Pass1234" }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(
        actix_test::call_service(&app, unauthenticated)
            .await
            .status(),
        401
    );

    let wrong_password = actix_test::TestRequest::post()
        .uri("/api/users/me/export")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({ "password": "WrongPass1" }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(
        actix_test::call_service(&app, wrong_password)
            .await
            .status(),
        401
    );

    let request = actix_test::TestRequest::post()
        .uri("/api/users/me/export")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({ "password": "Pass1234" }))
        .peer_addr(peer_addr())
        .to_request();
    let response = actix_test::call_service(&app, request).await;
    assert_eq!(response.status(), 200);
    assert_eq!(
        response
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store")
    );
    assert_eq!(
        response
            .headers()
            .get(header::CONTENT_DISPOSITION)
            .and_then(|value| value.to_str().ok()),
        Some("attachment; filename=\"vazute-account-export.json\"")
    );

    let body: Value = actix_test::read_body_json(response).await;
    // 5, because the export gained the two sections below. The phone reads a
    // floor rather than an exact value, so a bump is not a breaking change any
    // more — see `scripts/tests/account_export_contract_test.py` for why it was
    // one before.
    assert_eq!(body["format_version"], 5);
    assert_eq!(body["account"]["email"], "export@mailbox.dev");
    assert_eq!(body["account"]["two_factor_enabled"], false);
    assert_eq!(
        body["account"]["terms_accepted_version"],
        cinetrack::services::legal::CURRENT_TERMS_VERSION
    );
    assert!(body["library"].is_array());
    assert!(body["watch_history"].is_array());
    assert!(body["sessions"].is_array());
    assert_eq!(body["security_activity"].as_array().unwrap().len(), 1);
    assert_eq!(body["terms_acceptances"].as_array().unwrap().len(), 1);
    assert!(body["blocks"].is_array());
    assert!(body["reports_submitted"].is_array());
    assert!(body["direct_messages"].is_array());
    // Both held member data and neither was exported until an audit compared
    // the tables holding it against the tables this handler reads.
    assert!(body["badges"].is_array());
    assert!(body["discovery_dismissals"].is_array());
    assert!(body["recap_shares"].is_array());
    assert!(body["streaming_services"].is_array());
    assert_eq!(
        body["security_activity"][0]["event_type"],
        "account_registered"
    );

    let export_event_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM security_activity
         WHERE user_id = (SELECT id FROM users WHERE email = 'export@mailbox.dev')
           AND event_type = 'account_data_exported'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(export_event_count, 1);

    let serialized = body.to_string();
    for forbidden in [
        "password_hash",
        "token_hash",
        "totp_secret",
        "code_hash",
        "unregister_secret_hash",
        "expo_push_token",
        refresh_token.as_str(),
    ] {
        assert!(
            !serialized.contains(forbidden),
            "export leaked forbidden value or field: {forbidden}"
        );
    }
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_delete_account_requires_auth() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let req = actix_test::TestRequest::delete()
        .uri("/api/users/me")
        .set_json(json!({ "password": "Pass1234" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_delete_account_wrong_password_rejected() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (token, _, _) = register_user(&app, "deluser", "del@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::delete()
        .uri("/api/users/me")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({ "password": "WrongPass1" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);

    // Account still exists.
    login_user(&app, "del@mailbox.dev", "Pass1234").await;
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_delete_account_success() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (token, _, _) = register_user(&app, "goneuser", "gone@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::delete()
        .uri("/api/users/me")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({ "password": "Pass1234" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    // Login no longer works and the profile is gone.
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/login")
        .set_json(json!({ "email": "gone@mailbox.dev", "password": "Pass1234" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);

    let req = actix_test::TestRequest::get()
        .uri("/api/users/goneuser")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 404);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_delete_account_keeps_account_when_stored_avatar_cannot_be_removed() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (token, _, user_id) =
        register_user(&app, "storedavatar", "storedavatar@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();
    sqlx::query("UPDATE users SET avatar_url = $2 WHERE id = $1")
        .bind(user_id)
        .bind("https://assets.example.com/avatars/storedavatar.png")
        .execute(&pool)
        .await
        .unwrap();

    let req = actix_test::TestRequest::delete()
        .uri("/api/users/me")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({ "password": "Pass1234" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 503);

    login_user(&app, "storedavatar@mailbox.dev", "Pass1234").await;
}

// ── Follow System Tests ───────────────────────────────────────

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_social_notifications_are_deduplicated_private_and_owner_scoped() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (follower_token, _, follower_id) = register_user(
        &app,
        "notifyfollower",
        "notifyfollower@mailbox.dev",
        "Pass1234",
    )
    .await;
    let (owner_token, _, owner_id) =
        register_user(&app, "notifyowner", "notifyowner@mailbox.dev", "Pass1234").await;
    let (public_token, _, _) =
        register_user(&app, "notifypublic", "notifypublic@mailbox.dev", "Pass1234").await;
    let (second_owner_token, _, second_owner_id) =
        register_user(&app, "notifysecond", "notifysecond@mailbox.dev", "Pass1234").await;

    for (id, avatar) in [
        (&follower_id, "https://example.com/private-follower.jpg"),
        (&owner_id, "https://example.com/private-owner.jpg"),
        (&second_owner_id, "https://example.com/private-second.jpg"),
    ] {
        sqlx::query("UPDATE users SET is_public = false, avatar_url = $2 WHERE id = $1")
            .bind(Uuid::parse_str(id).unwrap())
            .bind(avatar)
            .execute(&pool)
            .await
            .unwrap();
    }

    // Repeating an unchanged request must not create or refresh multiple rows.
    for _ in 0..2 {
        let req = actix_test::TestRequest::post()
            .uri("/api/users/notifyowner/follow")
            .insert_header(("Authorization", format!("Bearer {follower_token}")))
            .peer_addr(peer_addr())
            .to_request();
        let resp = actix_test::call_service(&app, req).await;
        assert_eq!(resp.status(), 202);
    }

    let req = actix_test::TestRequest::get()
        .uri("/api/notifications?limit=10")
        .insert_header(("Authorization", format!("Bearer {owner_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let owner_notifications: Value = actix_test::read_body_json(resp).await;
    assert_eq!(owner_notifications["unread_count"], 1);
    assert_eq!(owner_notifications["has_more"], false);
    let owner_items = owner_notifications["items"].as_array().unwrap();
    assert_eq!(owner_items.len(), 1);
    assert_eq!(owner_items[0]["kind"], "follow_request");
    assert_eq!(owner_items[0]["actor_username"], "notifyfollower");
    assert!(owner_items[0]["actor_avatar_url"].is_null());
    let request_notification_id = owner_items[0]["id"].as_str().unwrap();

    // Notification ownership is enforced independently from relationship IDs.
    let req = actix_test::TestRequest::post()
        .uri(&format!(
            "/api/notifications/{request_notification_id}/read"
        ))
        .insert_header(("Authorization", format!("Bearer {follower_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 404);

    let req = actix_test::TestRequest::post()
        .uri(&format!(
            "/api/notifications/{request_notification_id}/read"
        ))
        .insert_header(("Authorization", format!("Bearer {owner_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let req = actix_test::TestRequest::post()
        .uri(&format!(
            "/api/users/me/follow-requests/{follower_id}/accept"
        ))
        .insert_header(("Authorization", format!("Bearer {owner_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let req = actix_test::TestRequest::get()
        .uri("/api/notifications")
        .insert_header(("Authorization", format!("Bearer {owner_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    let owner_after_accept: Value = actix_test::read_body_json(resp).await;
    assert!(owner_after_accept["items"].as_array().unwrap().is_empty());
    assert_eq!(owner_after_accept["unread_count"], 0);

    let req = actix_test::TestRequest::get()
        .uri("/api/notifications")
        .insert_header(("Authorization", format!("Bearer {follower_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    let follower_notifications: Value = actix_test::read_body_json(resp).await;
    assert_eq!(follower_notifications["unread_count"], 1);
    assert_eq!(
        follower_notifications["items"][0]["kind"],
        "follow_accepted"
    );
    assert_eq!(
        follower_notifications["items"][0]["actor_avatar_url"],
        "https://example.com/private-owner.jpg"
    );

    // A private actor's avatar is not disclosed to a public account they follow.
    let req = actix_test::TestRequest::post()
        .uri("/api/users/notifypublic/follow")
        .insert_header(("Authorization", format!("Bearer {follower_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let req = actix_test::TestRequest::get()
        .uri("/api/notifications")
        .insert_header(("Authorization", format!("Bearer {public_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    let public_notifications: Value = actix_test::read_body_json(resp).await;
    assert_eq!(public_notifications["items"][0]["kind"], "new_follower");
    assert!(public_notifications["items"][0]["actor_avatar_url"].is_null());

    // Canceling a pending relationship removes its now-stale notification.
    let req = actix_test::TestRequest::post()
        .uri("/api/users/notifysecond/follow")
        .insert_header(("Authorization", format!("Bearer {follower_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 202);
    let req = actix_test::TestRequest::delete()
        .uri("/api/users/notifysecond/follow")
        .insert_header(("Authorization", format!("Bearer {follower_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let req = actix_test::TestRequest::get()
        .uri("/api/notifications")
        .insert_header(("Authorization", format!("Bearer {second_owner_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    let canceled_notifications: Value = actix_test::read_body_json(resp).await;
    assert!(canceled_notifications["items"]
        .as_array()
        .unwrap()
        .is_empty());

    let req = actix_test::TestRequest::post()
        .uri("/api/notifications/read-all")
        .insert_header(("Authorization", format!("Bearer {follower_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body["updated"], 1);

    let req = actix_test::TestRequest::get()
        .uri("/api/notifications")
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_the_block_list_hides_a_private_accounts_avatar() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (blocker_token, _, _) =
        register_user(&app, "listblocker", "listblocker@mailbox.dev", "Pass1234").await;
    let (_, _, private_id) = register_user(
        &app,
        "blockedprivate",
        "blockedprivate@mailbox.dev",
        "Pass1234",
    )
    .await;
    let (_, _, public_id) = register_user(
        &app,
        "blockedpublic",
        "blockedpublic@mailbox.dev",
        "Pass1234",
    )
    .await;
    for (id, is_public, avatar) in [
        (&private_id, false, "https://example.com/private.jpg"),
        (&public_id, true, "https://example.com/public.jpg"),
    ] {
        sqlx::query("UPDATE users SET is_public = $2, avatar_url = $3 WHERE id = $1")
            .bind(Uuid::parse_str(id).unwrap())
            .bind(is_public)
            .bind(avatar)
            .execute(&pool)
            .await
            .unwrap();
    }

    for username in ["blockedprivate", "blockedpublic"] {
        let req = actix_test::TestRequest::post()
            .uri(&format!("/api/users/{username}/block"))
            .insert_header(("Authorization", format!("Bearer {blocker_token}")))
            .peer_addr(peer_addr())
            .to_request();
        let resp = actix_test::call_service(&app, req).await;
        assert!(
            resp.status().is_success(),
            "block {username}: {}",
            resp.status()
        );
    }

    let req = actix_test::TestRequest::get()
        .uri("/api/users/me/blocks")
        .insert_header(("Authorization", format!("Bearer {blocker_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    let avatar_of = |username: &str| {
        body.as_array()
            .unwrap()
            .iter()
            .find(|row| row["username"] == username)
            .unwrap_or_else(|| panic!("{username} in the block list: {body}"))["avatar_url"]
            .clone()
    };
    assert_eq!(
        avatar_of("blockedprivate"),
        Value::Null,
        "a private account's avatar is for its approved followers"
    );
    assert_eq!(avatar_of("blockedpublic"), "https://example.com/public.jpg");
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_an_anonymous_caller_learns_no_id_or_join_date_of_a_private_account() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (viewer_token, _, _) = register_user(
        &app,
        "profileviewer",
        "profileviewer@mailbox.dev",
        "Pass1234",
    )
    .await;
    let (_, _, private_id) =
        register_user(&app, "quietaccount", "quietaccount@mailbox.dev", "Pass1234").await;
    let (_, _, public_id) =
        register_user(&app, "openaccount", "openaccount@mailbox.dev", "Pass1234").await;
    sqlx::query("UPDATE users SET is_public = false WHERE id = $1")
        .bind(Uuid::parse_str(&private_id).unwrap())
        .execute(&pool)
        .await
        .unwrap();

    let profile = |username: &str, token: Option<&str>| {
        let mut req = actix_test::TestRequest::get()
            .uri(&format!("/api/users/{username}"))
            .peer_addr(peer_addr());
        if let Some(token) = token {
            req = req.insert_header(("Authorization", format!("Bearer {token}")));
        }
        req.to_request()
    };

    let resp = actix_test::call_service(&app, profile("quietaccount", None)).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body["is_public"], false);
    assert!(body.get("id").is_none(), "account id leaked: {body}");
    assert!(body.get("created_at").is_none(), "join date leaked: {body}");

    // A signed-in viewer still gets the id, which reporting the account needs,
    // and a public account shows both to anyone.
    let resp = actix_test::call_service(&app, profile("quietaccount", Some(&viewer_token))).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body["id"], private_id.as_str());
    assert!(body["created_at"].is_string(), "{body}");

    let resp = actix_test::call_service(&app, profile("openaccount", None)).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body["id"], public_id.as_str());
    assert!(body["created_at"].is_string(), "{body}");
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_user_search_is_literal_paginated_and_privacy_safe() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (viewer_token, _, viewer_id) =
        register_user(&app, "searchviewer", "searchviewer@mailbox.dev", "Pass1234").await;
    let (_, _, public_id) =
        register_user(&app, "alpha_public", "alpha_public@mailbox.dev", "Pass1234").await;
    let (_, _, pending_id) = register_user(
        &app,
        "alpha_private",
        "alpha_private@mailbox.dev",
        "Pass1234",
    )
    .await;
    let (friend_token, _, friend_id) =
        register_user(&app, "alpha_friend", "alpha_friend@mailbox.dev", "Pass1234").await;
    register_user(&app, "alphaxother", "alphaxother@mailbox.dev", "Pass1234").await;

    sqlx::query("UPDATE users SET avatar_url = $2, bio = $3 WHERE id = $1")
        .bind(Uuid::parse_str(&public_id).unwrap())
        .bind("https://example.com/public.jpg")
        .bind("public bio")
        .execute(&pool)
        .await
        .unwrap();
    for (id, avatar, bio) in [
        (
            &pending_id,
            "https://example.com/pending.jpg",
            "pending bio",
        ),
        (&friend_id, "https://example.com/friend.jpg", "friend bio"),
    ] {
        sqlx::query("UPDATE users SET is_public = false, avatar_url = $2, bio = $3 WHERE id = $1")
            .bind(Uuid::parse_str(id).unwrap())
            .bind(avatar)
            .bind(bio)
            .execute(&pool)
            .await
            .unwrap();
    }

    for username in ["alpha_private", "alpha_friend"] {
        let req = actix_test::TestRequest::post()
            .uri(&format!("/api/users/{username}/follow"))
            .insert_header(("Authorization", format!("Bearer {viewer_token}")))
            .peer_addr(peer_addr())
            .to_request();
        let resp = actix_test::call_service(&app, req).await;
        assert_eq!(resp.status(), 202);
    }
    let req = actix_test::TestRequest::post()
        .uri(&format!("/api/users/me/follow-requests/{viewer_id}/accept"))
        .insert_header(("Authorization", format!("Bearer {friend_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let req = actix_test::TestRequest::get()
        .uri("/api/users/search?q=alpha_")
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);

    let req = actix_test::TestRequest::get()
        .uri("/api/users/search?q=%25admin")
        .insert_header(("Authorization", format!("Bearer {viewer_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 400);

    let req = actix_test::TestRequest::get()
        .uri("/api/users/search?q=alpha_&limit=2")
        .insert_header(("Authorization", format!("Bearer {viewer_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let first_page: Value = actix_test::read_body_json(resp).await;
    assert_eq!(first_page["page"], 1);
    assert_eq!(first_page["has_more"], true);
    assert_eq!(first_page["results"].as_array().unwrap().len(), 2);

    let req = actix_test::TestRequest::get()
        .uri("/api/users/search?q=alpha_&limit=2&page=2")
        .insert_header(("Authorization", format!("Bearer {viewer_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let second_page: Value = actix_test::read_body_json(resp).await;
    assert_eq!(second_page["page"], 2);
    assert_eq!(second_page["has_more"], false);

    let mut results = first_page["results"].as_array().unwrap().clone();
    results.extend(second_page["results"].as_array().unwrap().clone());
    assert_eq!(results.len(), 3);
    assert!(!results
        .iter()
        .any(|result| result["username"] == "alphaxother"));

    let public = results
        .iter()
        .find(|result| result["username"] == "alpha_public")
        .unwrap();
    assert_eq!(public["avatar_url"], "https://example.com/public.jpg");
    assert_eq!(public["bio"], "public bio");
    assert!(public["follow_status"].is_null());

    let pending = results
        .iter()
        .find(|result| result["username"] == "alpha_private")
        .unwrap();
    assert_eq!(pending["follow_status"], "pending");
    assert!(pending["avatar_url"].is_null());
    assert!(pending["bio"].is_null());
    // A private profile hides its follow-graph size from unapproved viewers.
    assert!(pending["followers_count"].is_null());

    let friend = results
        .iter()
        .find(|result| result["username"] == "alpha_friend")
        .unwrap();
    assert_eq!(friend["follow_status"], "accepted");
    assert_eq!(friend["avatar_url"], "https://example.com/friend.jpg");
    assert_eq!(friend["bio"], "friend bio");
    assert_eq!(friend["followers_count"], 1);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_activity_feed_only_includes_self_and_accepted_follows() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (viewer_token, _, viewer_id) =
        register_user(&app, "feedviewer", "feedviewer@mailbox.dev", "Pass1234").await;
    let (_, _, followed_id) =
        register_user(&app, "feedfollowed", "feedfollowed@mailbox.dev", "Pass1234").await;
    let (_, _, pending_id) =
        register_user(&app, "feedpending", "feedpending@mailbox.dev", "Pass1234").await;
    let (_, _, stranger_id) =
        register_user(&app, "feedstranger", "feedstranger@mailbox.dev", "Pass1234").await;

    sqlx::query("UPDATE users SET is_public = false WHERE id = $1")
        .bind(Uuid::parse_str(&pending_id).unwrap())
        .execute(&pool)
        .await
        .unwrap();

    for username in ["feedfollowed", "feedpending"] {
        let req = actix_test::TestRequest::post()
            .uri(&format!("/api/users/{username}/follow"))
            .insert_header(("Authorization", format!("Bearer {viewer_token}")))
            .peer_addr(peer_addr())
            .to_request();
        let resp = actix_test::call_service(&app, req).await;
        assert!(resp.status().is_success());
    }

    let viewer_media_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title)
        VALUES (501, 'movie', 'Viewer Movie') RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let followed_media_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title)
        VALUES (502, 'tv', 'Followed Show') RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let hidden_media_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title)
        VALUES (503, 'movie', 'Hidden Movie') RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let season_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO seasons (media_id, season_number, name)
        VALUES ($1, 2, 'Season 2') RETURNING id"#,
    )
    .bind(followed_media_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let episode_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO episodes (season_id, episode_number, name)
        VALUES ($1, 3, 'The Reveal') RETURNING id"#,
    )
    .bind(season_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let watched_at = chrono::DateTime::parse_from_rfc3339("2026-07-12T12:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    let viewer_event_id = Uuid::parse_str("ffffffff-ffff-4fff-8fff-ffffffffffff").unwrap();
    let followed_event_id = Uuid::parse_str("eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee").unwrap();
    for (event_id, user_id, media_id, event_episode_id) in [
        (viewer_event_id, &viewer_id, viewer_media_id, None),
        (
            followed_event_id,
            &followed_id,
            followed_media_id,
            Some(episode_id),
        ),
        (
            Uuid::parse_str("dddddddd-dddd-4ddd-8ddd-dddddddddddd").unwrap(),
            &pending_id,
            hidden_media_id,
            None,
        ),
        (
            Uuid::parse_str("cccccccc-cccc-4ccc-8ccc-cccccccccccc").unwrap(),
            &stranger_id,
            hidden_media_id,
            None,
        ),
    ] {
        sqlx::query(
            r#"INSERT INTO watch_history (id, user_id, media_id, episode_id, watched_at)
            VALUES ($1, $2, $3, $4, $5)"#,
        )
        .bind(event_id)
        .bind(Uuid::parse_str(user_id).unwrap())
        .bind(media_id)
        .bind(event_episode_id)
        .bind(watched_at)
        .execute(&pool)
        .await
        .unwrap();
    }

    let req = actix_test::TestRequest::get()
        .uri("/api/users/me/feed?limit=1")
        .insert_header(("Authorization", format!("Bearer {viewer_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let first_page: Value = actix_test::read_body_json(resp).await;
    assert_eq!(first_page.as_array().unwrap().len(), 1);
    assert_eq!(first_page[0]["id"], viewer_event_id.to_string());
    assert_eq!(first_page[0]["tmdb_id"], 501);

    let req = actix_test::TestRequest::get()
        .uri(&format!(
            "/api/users/me/feed?limit=10&before=2026-07-12T12%3A00%3A00Z&before_id={viewer_event_id}"
        ))
        .insert_header(("Authorization", format!("Bearer {viewer_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let second_page: Value = actix_test::read_body_json(resp).await;
    let events = second_page.as_array().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["id"], followed_event_id.to_string());
    assert_eq!(events[0]["username"], "feedfollowed");
    assert_eq!(events[0]["tmdb_id"], 502);
    assert_eq!(events[0]["season_number"], 2);
    assert_eq!(events[0]["episode_number"], 3);
    assert_eq!(events[0]["episode_name"], "The Reveal");

    let req = actix_test::TestRequest::get()
        .uri("/api/users/me/feed?before=2026-07-12T12%3A00%3A00Z")
        .insert_header(("Authorization", format!("Bearer {viewer_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 400);

    let req = actix_test::TestRequest::get()
        .uri("/api/users/me/feed")
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_follow_and_unfollow() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (token_a, _, user_a_id) =
        register_user(&app, "follower", "follower@mailbox.dev", "Pass1234").await;
    let (token_b, _, _user_b_id) =
        register_user(&app, "followed", "followed@mailbox.dev", "Pass1234").await;

    sqlx::query("UPDATE users SET is_public = false, avatar_url = $2, bio = $3 WHERE id = $1")
        .bind(Uuid::parse_str(&user_a_id).unwrap())
        .bind("https://example.com/private-avatar.jpg")
        .bind("private follower bio")
        .execute(&pool)
        .await
        .unwrap();

    // Follow (route takes username, not id)
    let req = actix_test::TestRequest::post()
        .uri("/api/users/followed/follow")
        .insert_header(("Authorization", format!("Bearer {token_a}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert!(resp.status().is_success());
    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body["status"], "accepted");

    // Check following list
    let req = actix_test::TestRequest::get()
        .uri("/api/users/me/following")
        .insert_header(("Authorization", format!("Bearer {token_a}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    let following = body.as_array().unwrap();
    assert_eq!(following.len(), 1);
    assert_eq!(following[0]["username"], "followed");

    // Following a public account does not grant that account access to the
    // private follower's profile details.
    let req = actix_test::TestRequest::get()
        .uri("/api/users/me/followers")
        .insert_header(("Authorization", format!("Bearer {token_b}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    let followers = body.as_array().unwrap();
    assert_eq!(followers.len(), 1);
    assert_eq!(followers[0]["username"], "follower");
    assert!(followers[0]["avatar_url"].is_null());
    assert!(followers[0]["bio"].is_null());

    // Unfollow
    let req = actix_test::TestRequest::delete()
        .uri("/api/users/followed/follow")
        .insert_header(("Authorization", format!("Bearer {token_a}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert!(resp.status().is_success());

    // Check empty
    let req = actix_test::TestRequest::get()
        .uri("/api/users/me/following")
        .insert_header(("Authorization", format!("Bearer {token_a}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body.as_array().unwrap().len(), 0);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_profile_connection_lists_enforce_privacy_and_blocks() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (_owner_token, _, owner_id) =
        register_user(&app, "privateowner", "owner@mailbox.dev", "Pass1234").await;
    let (viewer_token, _, viewer_id) =
        register_user(&app, "approvedviewer", "viewer@mailbox.dev", "Pass1234").await;
    let (stranger_token, _, _stranger_id) =
        register_user(&app, "stranger", "stranger@mailbox.dev", "Pass1234").await;
    let (_connection_token, _, connection_id) =
        register_user(&app, "privatefriend", "friend@mailbox.dev", "Pass1234").await;

    let owner_id = Uuid::parse_str(&owner_id).unwrap();
    let viewer_id = Uuid::parse_str(&viewer_id).unwrap();
    let connection_id = Uuid::parse_str(&connection_id).unwrap();

    sqlx::query("UPDATE users SET is_public = false, avatar_url = $2, bio = $3 WHERE id = $1")
        .bind(owner_id)
        .bind("https://example.com/owner.jpg")
        .bind("private owner")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE users SET is_public = false, avatar_url = $2, bio = $3 WHERE id = $1")
        .bind(connection_id)
        .bind("https://example.com/friend.jpg")
        .bind("private friend")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        r#"INSERT INTO follows (follower_id, following_id, status)
        VALUES ($1, $2, 'accepted'), ($3, $2, 'accepted'), ($2, $3, 'accepted')"#,
    )
    .bind(viewer_id)
    .bind(owner_id)
    .bind(connection_id)
    .execute(&pool)
    .await
    .unwrap();

    let req = actix_test::TestRequest::get()
        .uri("/api/users/privateowner/followers")
        .insert_header(("Authorization", format!("Bearer {stranger_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 403);

    let req = actix_test::TestRequest::get()
        .uri("/api/users/privateowner/followers")
        .insert_header(("Authorization", format!("Bearer {viewer_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    let private_friend = body
        .as_array()
        .unwrap()
        .iter()
        .find(|user| user["username"] == "privatefriend")
        .unwrap();
    assert!(private_friend["avatar_url"].is_null());
    assert!(private_friend["bio"].is_null());

    let req = actix_test::TestRequest::get()
        .uri("/api/users/privateowner/following")
        .insert_header(("Authorization", format!("Bearer {viewer_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body.as_array().unwrap().len(), 1);
    assert_eq!(body[0]["username"], "privatefriend");
    assert!(body[0]["avatar_url"].is_null());

    sqlx::query("INSERT INTO user_blocks (blocker_id, blocked_id) VALUES ($1, $2)")
        .bind(connection_id)
        .bind(viewer_id)
        .execute(&pool)
        .await
        .unwrap();

    let req = actix_test::TestRequest::get()
        .uri("/api/users/privateowner/following")
        .insert_header(("Authorization", format!("Bearer {viewer_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    assert!(body.as_array().unwrap().is_empty());

    let req = actix_test::TestRequest::get()
        .uri("/api/users/privateowner/followers")
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_private_follow_request_requires_owner_approval() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (follower_token, _, follower_id) =
        register_user(&app, "requester", "requester@mailbox.dev", "Pass1234").await;
    let (owner_token, _, _) =
        register_user(&app, "privateuser", "private@mailbox.dev", "Pass1234").await;
    let (other_token, _, _) =
        register_user(&app, "otheruser", "other@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::patch()
        .uri("/api/users/me")
        .insert_header(("Authorization", format!("Bearer {owner_token}")))
        .set_json(json!({ "is_public": false, "bio": "private bio" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let req = actix_test::TestRequest::post()
        .uri("/api/users/privateuser/follow")
        .insert_header(("Authorization", format!("Bearer {follower_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 202);
    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body["status"], "pending");

    let req = actix_test::TestRequest::get()
        .uri("/api/users/privateuser")
        .insert_header(("Authorization", format!("Bearer {follower_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body["follow_status"], "pending");
    assert_eq!(body["is_following"], false);
    assert_eq!(body["can_view_activity"], false);
    assert!(body["bio"].is_null());
    assert!(body["followers_count"].is_null());
    assert!(body["following_count"].is_null());

    let req = actix_test::TestRequest::get()
        .uri("/api/users/privateuser/activity")
        .insert_header(("Authorization", format!("Bearer {follower_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 403);

    let req = actix_test::TestRequest::get()
        .uri("/api/users/me/following")
        .insert_header(("Authorization", format!("Bearer {follower_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    let body: Value = actix_test::read_body_json(resp).await;
    assert!(body.as_array().unwrap().is_empty());

    // A different account cannot accept someone else's incoming request.
    let req = actix_test::TestRequest::post()
        .uri(&format!(
            "/api/users/me/follow-requests/{follower_id}/accept"
        ))
        .insert_header(("Authorization", format!("Bearer {other_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 404);

    let req = actix_test::TestRequest::get()
        .uri("/api/users/me/follow-requests")
        .insert_header(("Authorization", format!("Bearer {owner_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    let requests = body.as_array().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["user_id"], follower_id);
    assert_eq!(requests[0]["username"], "requester");

    let req = actix_test::TestRequest::post()
        .uri(&format!(
            "/api/users/me/follow-requests/{follower_id}/accept"
        ))
        .insert_header(("Authorization", format!("Bearer {owner_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let req = actix_test::TestRequest::get()
        .uri("/api/users/privateuser")
        .insert_header(("Authorization", format!("Bearer {follower_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body["follow_status"], "accepted");
    assert_eq!(body["is_following"], true);
    assert_eq!(body["can_view_activity"], true);
    assert_eq!(body["bio"], "private bio");
    assert_eq!(body["followers_count"], 1);

    let req = actix_test::TestRequest::get()
        .uri("/api/users/privateuser/activity")
        .insert_header(("Authorization", format!("Bearer {follower_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let req = actix_test::TestRequest::delete()
        .uri("/api/users/privateuser/follow")
        .insert_header(("Authorization", format!("Bearer {follower_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let req = actix_test::TestRequest::get()
        .uri("/api/users/privateuser")
        .insert_header(("Authorization", format!("Bearer {follower_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    let body: Value = actix_test::read_body_json(resp).await;
    assert!(body["follow_status"].is_null());
    assert_eq!(body["can_view_activity"], false);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_making_profile_public_accepts_pending_requests() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (follower_token, _, follower_id) =
        register_user(&app, "autofollower", "autofollower@mailbox.dev", "Pass1234").await;
    let (owner_token, _, owner_id) =
        register_user(&app, "autoowner", "autoowner@mailbox.dev", "Pass1234").await;

    sqlx::query("UPDATE users SET is_public = false WHERE id = $1")
        .bind(Uuid::parse_str(&owner_id).unwrap())
        .execute(&pool)
        .await
        .unwrap();

    let req = actix_test::TestRequest::post()
        .uri("/api/users/autoowner/follow")
        .insert_header(("Authorization", format!("Bearer {follower_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 202);

    let req = actix_test::TestRequest::patch()
        .uri("/api/users/me")
        .insert_header(("Authorization", format!("Bearer {owner_token}")))
        .set_json(json!({ "is_public": true }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let status = sqlx::query_scalar::<_, String>(
        "SELECT status FROM follows WHERE follower_id = $1 AND following_id = $2",
    )
    .bind(Uuid::parse_str(&follower_id).unwrap())
    .bind(Uuid::parse_str(&owner_id).unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(status, "accepted");

    let req = actix_test::TestRequest::get()
        .uri("/api/notifications")
        .insert_header(("Authorization", format!("Bearer {follower_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body["unread_count"], 1);
    assert_eq!(body["items"][0]["kind"], "follow_accepted");

    let req = actix_test::TestRequest::get()
        .uri("/api/notifications")
        .insert_header(("Authorization", format!("Bearer {owner_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    let body: Value = actix_test::read_body_json(resp).await;
    assert!(body["items"].as_array().unwrap().is_empty());
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_social_relationship_quotas_are_atomic_and_bound_pending_requests() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (token, _, user_id) =
        register_user(&app, "socialquota", "socialquota@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();
    let relationship_max = cinetrack::services::quota::MAX_SOCIAL_RELATIONSHIPS_PER_USER;
    let pending_max = cinetrack::services::quota::MAX_PENDING_FOLLOW_REQUESTS_PER_USER;
    let seeded_user_count = relationship_max.max(pending_max) + 2;

    sqlx::query(
        r#"INSERT INTO users (username, email, email_verified, is_public)
        SELECT 'socialtarget' || value, 'socialtarget' || value || '@mailbox.dev', TRUE, TRUE
        FROM generate_series(1, $1::bigint) AS value"#,
    )
    .bind(seeded_user_count)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO follows (follower_id, following_id, status)
        SELECT $1, u.id, 'accepted'
        FROM generate_series(1, $2::bigint) AS value
        JOIN users u ON u.username = 'socialtarget' || value"#,
    )
    .bind(user_id)
    .bind(relationship_max)
    .execute(&pool)
    .await
    .unwrap();

    let req = actix_test::TestRequest::post()
        .uri("/api/users/socialtarget1/follow")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(
        resp.status(),
        200,
        "an existing relationship stays idempotent"
    );

    let first_new_username = format!("socialtarget{}", relationship_max + 1);
    let second_new_username = format!("socialtarget{}", relationship_max + 2);
    let req = actix_test::TestRequest::post()
        .uri(&format!("/api/users/{first_new_username}/follow"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 409);

    let req = actix_test::TestRequest::delete()
        .uri("/api/users/socialtarget1/follow")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let first_req = actix_test::TestRequest::post()
        .uri(&format!("/api/users/{first_new_username}/follow"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let second_req = actix_test::TestRequest::post()
        .uri(&format!("/api/users/{second_new_username}/follow"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let (first_resp, second_resp) = futures_util::future::join(
        actix_test::call_service(&app, first_req),
        actix_test::call_service(&app, second_req),
    )
    .await;
    let statuses = [first_resp.status(), second_resp.status()];
    assert_eq!(
        statuses
            .iter()
            .filter(|status| status.as_u16() == 200)
            .count(),
        1,
        "exactly one concurrent follow can claim the released slot"
    );
    assert_eq!(
        statuses
            .iter()
            .filter(|status| status.as_u16() == 409)
            .count(),
        1,
        "the competing follow must be rejected at the quota"
    );

    let outgoing_count =
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM follows WHERE follower_id = $1")
            .bind(user_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(outgoing_count, relationship_max);

    let (_, _, owner_id) =
        register_user(&app, "pendingowner", "pendingowner@mailbox.dev", "Pass1234").await;
    let owner_id = Uuid::parse_str(&owner_id).unwrap();
    sqlx::query("UPDATE users SET is_public = false WHERE id = $1")
        .bind(owner_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        r#"INSERT INTO follows (follower_id, following_id, status)
        SELECT u.id, $1, 'pending'
        FROM generate_series(1, $2::bigint) AS value
        JOIN users u ON u.username = 'socialtarget' || value"#,
    )
    .bind(owner_id)
    .bind(pending_max)
    .execute(&pool)
    .await
    .unwrap();

    let (requester_token, _, _) =
        register_user(&app, "newrequester", "newrequester@mailbox.dev", "Pass1234").await;
    let req = actix_test::TestRequest::post()
        .uri("/api/users/pendingowner/follow")
        .insert_header(("Authorization", format!("Bearer {requester_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 409);
}

// ── Direct Message Tests ──────────────────────────────────────

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_direct_messages_enforce_relationships_idempotency_privacy_and_abuse_controls() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (alice_token, _, alice_id) =
        register_user(&app, "messagealice", "messagealice@mailbox.dev", "Pass1234").await;
    let (bob_token, _, bob_id) =
        register_user(&app, "messagebob", "messagebob@mailbox.dev", "Pass1234").await;
    let (stranger_token, _, _) = register_user(
        &app,
        "messagestranger",
        "messagestranger@mailbox.dev",
        "Pass1234",
    )
    .await;
    let alice_id = Uuid::parse_str(&alice_id).unwrap();
    let bob_id = Uuid::parse_str(&bob_id).unwrap();
    let client_nonce = Uuid::new_v4();

    let req = actix_test::TestRequest::post()
        .uri("/api/messages/messagebob")
        .insert_header(("Authorization", format!("Bearer {alice_token}")))
        .set_json(json!({
            "client_nonce": client_nonce,
            "body": "hello"
        }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 403);

    sqlx::query(
        r#"INSERT INTO follows (follower_id, following_id, status)
        VALUES ($1, $2, 'accepted'), ($2, $1, 'accepted')"#,
    )
    .bind(alice_id)
    .bind(bob_id)
    .execute(&pool)
    .await
    .unwrap();

    let req = actix_test::TestRequest::get()
        .uri("/api/users/messagebob")
        .insert_header(("Authorization", format!("Bearer {alice_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let mutual_profile: Value = actix_test::read_body_json(resp).await;
    assert_eq!(mutual_profile["is_following"], true);
    assert_eq!(mutual_profile["is_followed_by"], true);

    let req = actix_test::TestRequest::post()
        .uri("/api/messages/messagebob")
        .insert_header(("Authorization", format!("Bearer {alice_token}")))
        .set_json(json!({
            "client_nonce": client_nonce,
            "body": "  hello <script>alert(1)</script>\r\nworld  "
        }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 201);
    assert_eq!(
        resp.headers()
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store")
    );
    let sent: Value = actix_test::read_body_json(resp).await;
    let message_id = sent["id"].as_str().unwrap().to_string();
    assert_eq!(sent["body"], "hello <script>alert(1)</script>\nworld");
    assert_eq!(sent["sender_id"], alice_id.to_string());
    assert_eq!(sent["recipient_id"], bob_id.to_string());

    let tamper = sqlx::query("UPDATE direct_messages SET body = 'tampered' WHERE id = $1")
        .bind(Uuid::parse_str(&message_id).unwrap())
        .execute(&pool)
        .await;
    assert!(tamper.is_err(), "stored message content must be immutable");

    let req = actix_test::TestRequest::post()
        .uri("/api/messages/messagebob")
        .insert_header(("Authorization", format!("Bearer {alice_token}")))
        .set_json(json!({
            "client_nonce": client_nonce,
            "body": "hello <script>alert(1)</script>\nworld"
        }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let replayed: Value = actix_test::read_body_json(resp).await;
    assert_eq!(replayed["id"], message_id);

    let req = actix_test::TestRequest::post()
        .uri("/api/messages/messagebob")
        .insert_header(("Authorization", format!("Bearer {alice_token}")))
        .set_json(json!({
            "client_nonce": client_nonce,
            "body": "different message"
        }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 409);

    let req = actix_test::TestRequest::get()
        .uri("/api/messages/summary")
        .insert_header(("Authorization", format!("Bearer {bob_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let summary: Value = actix_test::read_body_json(resp).await;
    assert_eq!(summary["unread_count"], 1);

    let req = actix_test::TestRequest::get()
        .uri("/api/messages/messagealice?limit=50")
        .insert_header(("Authorization", format!("Bearer {bob_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let thread: Value = actix_test::read_body_json(resp).await;
    assert_eq!(thread["user"]["username"], "messagealice");
    assert_eq!(thread["can_message"], true);
    assert_eq!(thread["messages"].as_array().unwrap().len(), 1);
    assert_eq!(thread["messages"][0]["id"], message_id);

    let req = actix_test::TestRequest::get()
        .uri("/api/messages/messagealice")
        .insert_header(("Authorization", format!("Bearer {stranger_token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 403);

    let req = actix_test::TestRequest::get()
        .uri("/api/messages")
        .insert_header(("Authorization", format!("Bearer {bob_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let conversations: Value = actix_test::read_body_json(resp).await;
    assert_eq!(conversations.as_array().unwrap().len(), 1);
    assert_eq!(conversations[0]["username"], "messagealice");
    assert_eq!(conversations[0]["unread_count"], 1);

    let req = actix_test::TestRequest::post()
        .uri("/api/messages/messagealice/read")
        .insert_header(("Authorization", format!("Bearer {bob_token}")))
        .set_json(json!({ "through_id": message_id }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let read_result: Value = actix_test::read_body_json(resp).await;
    assert_eq!(read_result["updated_count"], 1);

    let req = actix_test::TestRequest::get()
        .uri("/api/messages/summary")
        .insert_header(("Authorization", format!("Bearer {bob_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    let summary: Value = actix_test::read_body_json(resp).await;
    assert_eq!(summary["unread_count"], 0);

    let req = actix_test::TestRequest::post()
        .uri("/api/reports")
        .insert_header(("Authorization", format!("Bearer {bob_token}")))
        .set_json(json!({
            "target_type": "message",
            "target_id": message_id,
            "reason": "harassment"
        }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 201);
    let report: Value = actix_test::read_body_json(resp).await;
    assert_eq!(report["target_type"], "message");
    let snapshot: Value =
        sqlx::query_scalar("SELECT content_snapshot FROM user_reports WHERE id = $1")
            .bind(Uuid::parse_str(report["id"].as_str().unwrap()).unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(snapshot["body"], "hello <script>alert(1)</script>\nworld");

    let req = actix_test::TestRequest::post()
        .uri("/api/reports")
        .insert_header(("Authorization", format!("Bearer {alice_token}")))
        .set_json(json!({
            "target_type": "message",
            "target_id": message_id,
            "reason": "harassment"
        }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 404);

    sqlx::query(
        r#"INSERT INTO direct_messages (sender_id, recipient_id, client_nonce, body)
        SELECT $1, $2, gen_random_uuid(), 'rate-limit seed ' || value
        FROM generate_series(1, 29) value"#,
    )
    .bind(alice_id)
    .bind(bob_id)
    .execute(&pool)
    .await
    .unwrap();
    let req = actix_test::TestRequest::post()
        .uri("/api/messages/messagebob")
        .insert_header(("Authorization", format!("Bearer {alice_token}")))
        .set_json(json!({
            "client_nonce": Uuid::new_v4(),
            "body": "one too many"
        }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 429);

    let req = actix_test::TestRequest::post()
        .uri("/api/users/messagebob/block")
        .insert_header(("Authorization", format!("Bearer {alice_token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 201);

    let req = actix_test::TestRequest::get()
        .uri("/api/messages/messagealice")
        .insert_header(("Authorization", format!("Bearer {bob_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let blocked_thread: Value = actix_test::read_body_json(resp).await;
    assert_eq!(blocked_thread["can_message"], false);

    let req = actix_test::TestRequest::post()
        .uri("/api/messages/messagealice")
        .insert_header(("Authorization", format!("Bearer {bob_token}")))
        .set_json(json!({
            "client_nonce": Uuid::new_v4(),
            "body": "blocked"
        }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 404);

    let direct_insert = sqlx::query(
        "INSERT INTO direct_messages (sender_id, recipient_id, client_nonce, body) VALUES ($1, $2, $3, 'blocked')",
    )
    .bind(bob_id)
    .bind(alice_id)
    .bind(Uuid::new_v4())
    .execute(&pool)
    .await;
    assert!(
        direct_insert.is_err(),
        "database invariant must reject blocked messages"
    );

    clean_db(&pool).await;
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_direct_message_daily_quota_ignores_expired_rows() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (sender_token, _, sender_id) =
        register_user(&app, "quotasender", "quotasender@mailbox.dev", "Pass1234").await;
    let (_, _, recipient_id) = register_user(
        &app,
        "quotarecipient",
        "quotarecipient@mailbox.dev",
        "Pass1234",
    )
    .await;
    let sender_id = Uuid::parse_str(&sender_id).unwrap();
    let recipient_id = Uuid::parse_str(&recipient_id).unwrap();

    sqlx::query(
        r#"INSERT INTO follows (follower_id, following_id, status)
        VALUES ($1, $2, 'accepted'), ($2, $1, 'accepted')"#,
    )
    .bind(sender_id)
    .bind(recipient_id)
    .execute(&pool)
    .await
    .unwrap();

    sqlx::query(
        r#"INSERT INTO direct_messages (
            sender_id, recipient_id, client_nonce, body, created_at
        )
        SELECT $1, $2, gen_random_uuid(), 'expired quota row',
               NOW() - INTERVAL '25 hours'
        FROM generate_series(1, $3::bigint)"#,
    )
    .bind(sender_id)
    .bind(recipient_id)
    .bind(cinetrack::routes::messages::MAX_MESSAGES_PER_DAY)
    .execute(&pool)
    .await
    .unwrap();

    let req = actix_test::TestRequest::post()
        .uri("/api/messages/quotarecipient")
        .insert_header(("Authorization", format!("Bearer {sender_token}")))
        .set_json(json!({
            "client_nonce": Uuid::new_v4(),
            "body": "expired rows do not consume today's quota"
        }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 201);

    sqlx::query(
        r#"INSERT INTO direct_messages (
            sender_id, recipient_id, client_nonce, body, created_at
        )
        SELECT $1, $2, gen_random_uuid(), 'daily quota row',
               NOW() - INTERVAL '2 hours'
        FROM generate_series(1, $3::bigint)"#,
    )
    .bind(sender_id)
    .bind(recipient_id)
    .bind(cinetrack::routes::messages::MAX_MESSAGES_PER_DAY - 1)
    .execute(&pool)
    .await
    .unwrap();

    let req = actix_test::TestRequest::post()
        .uri("/api/messages/quotarecipient")
        .insert_header(("Authorization", format!("Bearer {sender_token}")))
        .set_json(json!({
            "client_nonce": Uuid::new_v4(),
            "body": "one too many today"
        }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 429);

    clean_db(&pool).await;
}

// ── List CRUD Tests ───────────────────────────────────────────

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_create_list() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (token, _, _) = register_user(&app, "listuser", "list@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::post()
        .uri("/api/lists")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({
            "name": "My Favorites",
            "description": "Best movies",
            "is_public": true
        }))
        .peer_addr(peer_addr())
        .to_request();

    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 201);

    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body["name"], "My Favorites");
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_list_full_owner_flow_and_public_visibility() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, _) = register_user(&app, "listflow", "listflow@mailbox.dev", "Pass1234").await;
    let media_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title)
        VALUES (1200001, 'movie', 'List Flow Movie')
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();

    let req = actix_test::TestRequest::post()
        .uri("/api/lists")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({
            "name": "Shareable",
            "description": "Public collection",
            "is_public": true
        }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 201);
    let created: Value = actix_test::read_body_json(resp).await;
    let list_id = Uuid::parse_str(created["id"].as_str().unwrap()).unwrap();

    let req = actix_test::TestRequest::post()
        .uri(&format!("/api/lists/{list_id}/items"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({ "media_id": media_id }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 201);

    let req = actix_test::TestRequest::get()
        .uri("/api/lists/me?limit=50")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let mine: Value = actix_test::read_body_json(resp).await;
    assert_eq!(mine[0]["item_count"], 1);

    let req = actix_test::TestRequest::get()
        .uri(&format!("/api/lists/{list_id}"))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let public_detail: Value = actix_test::read_body_json(resp).await;
    assert_eq!(public_detail["list"]["name"], "Shareable");
    assert_eq!(public_detail["items"][0]["id"], media_id.to_string());

    let req = actix_test::TestRequest::patch()
        .uri(&format!("/api/lists/{list_id}"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({ "name": "Private now", "is_public": false }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let req = actix_test::TestRequest::get()
        .uri(&format!("/api/lists/{list_id}"))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 404);

    let req = actix_test::TestRequest::delete()
        .uri(&format!("/api/lists/{list_id}/items/{media_id}"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let req = actix_test::TestRequest::get()
        .uri(&format!("/api/lists/{list_id}"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let private_detail: Value = actix_test::read_body_json(resp).await;
    assert_eq!(private_detail["items"].as_array().unwrap().len(), 0);

    let req = actix_test::TestRequest::delete()
        .uri(&format!("/api/lists/{list_id}"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let remaining = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM lists WHERE id = $1")
        .bind(list_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(remaining, 0);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_lists_are_private_by_default_and_quota_bound() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "listquota", "listquota@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();

    let req = actix_test::TestRequest::post()
        .uri("/api/lists")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({ "name": "Private by default" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 201);
    let list: Value = actix_test::read_body_json(resp).await;
    assert_eq!(list["is_public"], false);
    let list_id = Uuid::parse_str(list["id"].as_str().unwrap()).unwrap();

    sqlx::query(
        r#"INSERT INTO lists (user_id, name)
        SELECT $1, 'Quota list ' || value
        FROM generate_series(1, 49) AS value"#,
    )
    .bind(user_id)
    .execute(&pool)
    .await
    .unwrap();

    let req = actix_test::TestRequest::post()
        .uri("/api/lists")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({ "name": "One too many" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 409);

    sqlx::query(
        r#"INSERT INTO media (tmdb_id, media_type, title)
        SELECT 1100000 + value, 'movie', 'Quota movie ' || value
        FROM generate_series(1, 501) AS value"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO list_items (list_id, media_id)
        SELECT $1, id FROM media
        WHERE tmdb_id BETWEEN 1100001 AND 1100500"#,
    )
    .bind(list_id)
    .execute(&pool)
    .await
    .unwrap();
    let existing_media_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM media WHERE tmdb_id = 1100001 AND media_type = 'movie'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let new_media_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM media WHERE tmdb_id = 1100501 AND media_type = 'movie'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();

    let req = actix_test::TestRequest::post()
        .uri(&format!("/api/lists/{list_id}/items"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({ "media_id": new_media_id }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 409);

    let req = actix_test::TestRequest::post()
        .uri(&format!("/api/lists/{list_id}/items"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({ "media_id": existing_media_id }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(
        resp.status(),
        200,
        "adding an existing item remains idempotent"
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_list_idor_protection() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (token_a, _, _) = register_user(&app, "owner", "owner@mailbox.dev", "Pass1234").await;
    let (token_b, _, _) = register_user(&app, "attacker", "attacker@mailbox.dev", "Pass1234").await;

    // User A creates a private list
    let req = actix_test::TestRequest::post()
        .uri("/api/lists")
        .insert_header(("Authorization", format!("Bearer {token_a}")))
        .set_json(json!({
            "name": "Private List",
            "is_public": false
        }))
        .peer_addr(peer_addr())
        .to_request();

    let resp = actix_test::call_service(&app, req).await;
    let body: Value = actix_test::read_body_json(resp).await;
    let list_id = body["id"].as_str().unwrap();

    // User B tries to update it
    let req = actix_test::TestRequest::patch()
        .uri(&format!("/api/lists/{list_id}"))
        .insert_header(("Authorization", format!("Bearer {token_b}")))
        .set_json(json!({ "name": "Hacked" }))
        .peer_addr(peer_addr())
        .to_request();

    let resp = actix_test::call_service(&app, req).await;
    assert!(
        resp.status() == 403 || resp.status() == 404,
        "IDOR: attacker could modify another user's list"
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_list_name_too_long_rejected() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (token, _, _) = register_user(&app, "longlist", "longlist@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::post()
        .uri("/api/lists")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({ "name": "x".repeat(201) }))
        .peer_addr(peer_addr())
        .to_request();

    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 400);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_client_error_reports_require_auth_and_validate_payloads() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let payload = json!({
        "error_name": "TypeError",
        "message": "Cannot read property",
        "stack": "TypeError: Cannot read property at App.tsx:10",
        "component_stack": "at App",
        "platform": "android",
        "app_version": "1.1.0",
        "is_fatal": false,
        "occurred_at": chrono::Utc::now().to_rfc3339(),
    });

    let req = actix_test::TestRequest::post()
        .uri("/api/client-errors")
        .set_json(&payload)
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);

    let (token, _, _) = register_user(
        &app,
        "crashreporter",
        "crashreporter@mailbox.dev",
        "Pass1234",
    )
    .await;
    let req = actix_test::TestRequest::post()
        .uri("/api/client-errors")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(&payload)
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 202);

    let invalid = json!({
        "error_name": "   ",
        "message": "x".repeat(1001),
        "platform": "desktop",
        "app_version": "1.0.0?token=secret",
        "is_fatal": false,
        "occurred_at": chrono::Utc::now().to_rfc3339(),
        "unexpected": true,
    });
    let req = actix_test::TestRequest::post()
        .uri("/api/client-errors")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(invalid)
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 400);

    let stale = json!({
        "error_name": "Error",
        "message": "Old report",
        "platform": "ios",
        "app_version": "1.1.0",
        "is_fatal": true,
        "occurred_at": (chrono::Utc::now() - chrono::Duration::days(8)).to_rfc3339(),
    });
    let req = actix_test::TestRequest::post()
        .uri("/api/client-errors")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(stale)
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 400);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_push_device_registration_and_secret_revocation() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let token = "ExpoPushToken[abcdefghijklmnopqrstuv]";
    let secret = "ab".repeat(32);
    let payload = json!({
        "expo_push_token": token,
        "unregister_secret": secret,
        "platform": "android",
        "app_version": "1.1.0",
        "utc_offset_minutes": 180,
    });

    let req = actix_test::TestRequest::put()
        .uri("/api/push/devices")
        .set_json(&payload)
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 401);

    let (access_token, _, user_id) =
        register_user(&app, "pushdevice", "pushdevice@mailbox.dev", "Pass1234").await;
    let req = actix_test::TestRequest::put()
        .uri("/api/push/devices")
        .insert_header(("Authorization", format!("Bearer {access_token}")))
        .set_json(&payload)
        .peer_addr(peer_addr())
        .to_request();
    let response = actix_test::call_service(&app, req).await;
    assert_eq!(response.status(), 200);
    let response: Value = actix_test::read_body_json(response).await;
    assert_eq!(response, json!({ "enabled": true }));

    let stored = sqlx::query_as::<_, (String, String, String, i16)>(
        "SELECT user_id::text, unregister_secret_hash, platform, utc_offset_minutes
         FROM push_devices WHERE expo_push_token = $1",
    )
    .bind(token)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(stored.0, user_id);
    assert_eq!(stored.1.len(), 64);
    assert_ne!(stored.1, secret);
    assert_eq!(stored.2, "android");
    assert_eq!(stored.3, 180);

    let push_device_id =
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM push_devices WHERE expo_push_token = $1")
            .bind(token)
            .fetch_one(&pool)
            .await
            .unwrap();
    sqlx::query(
        "INSERT INTO release_push_deliveries
            (push_device_id, event_key, event_kind, title, body, tmdb_id, media_type)
         VALUES ($1, $2, 'episode', 'Old account show', 'S01E01 is available today', 42, 'tv')",
    )
    .bind(push_device_id)
    .bind(format!("episode:{}", Uuid::new_v4()))
    .execute(&pool)
    .await
    .unwrap();

    // A token claimed by another account/installation must not inherit queued content.
    let (second_access_token, _, second_user_id) =
        register_user(&app, "pushdevice2", "pushdevice2@mailbox.dev", "Pass1234").await;
    let replacement_secret = "ef".repeat(32);
    let req = actix_test::TestRequest::put()
        .uri("/api/push/devices")
        .insert_header(("Authorization", format!("Bearer {second_access_token}")))
        .set_json(json!({
            "expo_push_token": token,
            "unregister_secret": &replacement_secret,
            "platform": "android",
            "app_version": "1.1.0",
            "utc_offset_minutes": 180,
        }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);
    let replacement_owner = sqlx::query_scalar::<_, String>(
        "SELECT user_id::text FROM push_devices WHERE expo_push_token = $1",
    )
    .bind(token)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(replacement_owner, second_user_id);
    let delivery_count =
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM release_push_deliveries")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(delivery_count, 0);

    let req = actix_test::TestRequest::post()
        .uri("/api/push/devices/revoke")
        .set_json(json!({
            "expo_push_token": token,
            "unregister_secret": &secret,
        }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);
    let count = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM push_devices")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 1);

    let req = actix_test::TestRequest::post()
        .uri("/api/push/devices/revoke")
        .set_json(json!({
            "expo_push_token": token,
            "unregister_secret": &replacement_secret,
        }))
        .peer_addr(peer_addr())
        .to_request();
    let response = actix_test::call_service(&app, req).await;
    assert_eq!(response.status(), 200);
    let response: Value = actix_test::read_body_json(response).await;
    assert_eq!(response, json!({ "enabled": false }));
    let count = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM push_devices")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 0);

    let invalid = json!({
        "expo_push_token": "not-a-token",
        "unregister_secret": "not-a-secret",
        "platform": "android",
        "app_version": "1.1.0?bad",
        "utc_offset_minutes": 900,
        "unexpected": true,
    });
    let req = actix_test::TestRequest::put()
        .uri("/api/push/devices")
        .insert_header(("Authorization", format!("Bearer {access_token}")))
        .set_json(invalid)
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 400);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_release_push_outbox_is_local_personalized_and_idempotent() {
    use cinetrack::services::push::enqueue_due_release_pushes;

    let pool = setup_pool().await;
    clean_db(&pool).await;
    let user_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO users (username, email)
         VALUES ('pushoutbox', 'pushoutbox@mailbox.dev') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO push_devices
            (user_id, expo_push_token, unregister_secret_hash, platform,
             app_version, utc_offset_minutes, enabled_at)
         VALUES ($1, 'ExpoPushToken[abcdefghijklmnopqrstuv]', repeat('a', 64),
                 'android', '1.1.0', 0, NOW() - INTERVAL '3 days')",
    )
    .bind(user_id)
    .execute(&pool)
    .await
    .unwrap();

    let show_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO media (tmdb_id, media_type, title)
         VALUES (880001, 'tv', 'Push Show') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let season_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO seasons (media_id, season_number, name)
         VALUES ($1, 1, 'Season 1') RETURNING id",
    )
    .bind(show_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let due_episode_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO episodes (season_id, episode_number, name, air_date)
         VALUES ($1, 1, 'Out since midnight UTC', CURRENT_DATE - 1) RETURNING id",
    )
    .bind(season_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let watched_episode_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO episodes (season_id, episode_number, name, air_date)
         VALUES ($1, 2, 'Already watched', CURRENT_DATE - 1) RETURNING id",
    )
    .bind(season_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO user_media (user_id, media_id, status)
         VALUES ($1, $2, 'watching')",
    )
    .bind(user_id)
    .bind(show_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO watch_history (user_id, media_id, episode_id)
         VALUES ($1, $2, $3)",
    )
    .bind(user_id)
    .bind(show_id)
    .bind(watched_episode_id)
    .execute(&pool)
    .await
    .unwrap();
    // Long out: alerts are for what has just become available.
    sqlx::query(
        "INSERT INTO episodes (season_id, episode_number, name, air_date)
         VALUES ($1, 3, 'Last week', CURRENT_DATE - 5)",
    )
    .bind(season_id)
    .execute(&pool)
    .await
    .unwrap();

    // Airs tonight in New York, so it is not out anywhere yet. The device is on
    // UTC and today is its local air date, which used to be enough.
    let broadcast_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO media (tmdb_id, media_type, title, origin_country)
         VALUES (880003, 'tv', 'Push Broadcast', 'US') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "WITH season AS (
             INSERT INTO seasons (media_id, season_number, name)
             VALUES ($1, 1, 'Season 1') RETURNING id
         )
         INSERT INTO episodes (season_id, episode_number, name, air_date)
         SELECT id, 1, 'Tonight', CURRENT_DATE FROM season",
    )
    .bind(broadcast_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO user_media (user_id, media_id, status)
         VALUES ($1, $2, 'watching')",
    )
    .bind(user_id)
    .bind(broadcast_id)
    .execute(&pool)
    .await
    .unwrap();

    let movie_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO media (tmdb_id, media_type, title, release_date)
         VALUES (880002, 'movie', 'Push Movie', CURRENT_DATE + 10) RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO user_media (user_id, media_id, status)
         VALUES ($1, $2, 'plan_to_watch')",
    )
    .bind(user_id)
    .bind(movie_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO media_release_dates
            (media_id, country_code, release_type, release_date)
         VALUES ($1, 'RO', 4, CURRENT_DATE)",
    )
    .bind(movie_id)
    .execute(&pool)
    .await
    .unwrap();

    assert_eq!(enqueue_due_release_pushes(&pool).await.unwrap(), 2);
    assert_eq!(enqueue_due_release_pushes(&pool).await.unwrap(), 0);
    let deliveries = sqlx::query_as::<_, (String, String, i32, String)>(
        "SELECT event_kind, event_key, tmdb_id, status
         FROM release_push_deliveries ORDER BY event_kind",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(deliveries.len(), 2);
    assert_eq!(deliveries[0].0, "episode");
    assert_eq!(deliveries[0].1, format!("episode:{due_episode_id}"));
    assert_eq!(deliveries[0].2, 880001);
    assert_eq!(deliveries[0].3, "pending");
    assert_eq!(deliveries[1].0, "movie");
    assert_eq!(deliveries[1].2, 880002);
    assert_eq!(deliveries[1].3, "pending");
}

// ── Observability Tests ───────────────────────────────────────

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_request_id_header_present() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let req = actix_test::TestRequest::get()
        .uri("/api/auth/me")
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;

    let id = resp
        .headers()
        .get("x-request-id")
        .expect("response should carry X-Request-Id")
        .to_str()
        .unwrap();
    assert_eq!(id.len(), 36, "expected a hyphenated UUID, got {id:?}");
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_metrics_endpoint_exposed() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    // Generate at least one measured request.
    let warm = actix_test::TestRequest::get()
        .uri("/api/health")
        .peer_addr(peer_addr())
        .to_request();
    let _ = actix_test::call_service(&app, warm).await;

    for path in [
        "/unknown/client-controlled-a",
        "/unknown/client-controlled-b",
    ] {
        let unknown = actix_test::TestRequest::get()
            .uri(path)
            .peer_addr(peer_addr())
            .to_request();
        let response = actix_test::call_service(&app, unknown).await;
        assert_eq!(response.status(), 404);
    }

    let req = actix_test::TestRequest::get()
        .uri("/metrics")
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);

    let body = actix_test::read_body(resp).await;
    let text = String::from_utf8(body.to_vec()).unwrap();
    assert!(
        text.contains("cinetrack_http_requests_total"),
        "metrics output missing request counter:\n{text}"
    );
    assert!(
        text.contains("endpoint=\"UNMATCHED\",method=\"GET\",status=\"404\"} 2"),
        "unmatched routes should share one bounded label:\n{text}"
    );
    assert!(
        !text.contains("client-controlled"),
        "raw paths leaked into labels"
    );
}

// ── Invalid Token Tests ───────────────────────────────────────

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_invalid_bearer_token() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let req = actix_test::TestRequest::get()
        .uri("/api/auth/me")
        .insert_header(("Authorization", "Bearer totally.invalid.token"))
        .peer_addr(peer_addr())
        .to_request();

    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_expired_token_rejected() {
    // We can't easily create an expired token without modifying the config,
    // but we test that garbage tokens are rejected
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let req = actix_test::TestRequest::get()
        .uri("/api/auth/me")
        .insert_header((
            "Authorization",
            "Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIiwiZXhwIjoxfQ.fake",
        ))
        .peer_addr(peer_addr())
        .to_request();

    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401);
}

// ── Exploitation Tests ────────────────────────────────────────
//
// These do not check that features work; they attempt concrete attacks and
// assert the server refuses. A regression here is a vulnerability, not a bug,
// so each one names the attack it stands for.

/// Craft a JWT with `alg: none` and no signature. A library that honours the
/// header's algorithm would accept it as authentication for any user.
#[actix_web::test]
#[ignore = "requires test DB: docker compose -f docker-compose.test.yml up -d"]
async fn test_exploit_jwt_alg_none_is_rejected() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (_, _, user_id) =
        register_user(&app, "algnone", "algnone@mailbox.dev", "Passw0rd123").await;

    // base64url without padding, written out rather than pulling in a crate
    // just to forge one token.
    fn b64(value: &str) -> String {
        const ALPHABET: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let bytes = value.as_bytes();
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let b = [
                chunk[0],
                *chunk.get(1).unwrap_or(&0),
                *chunk.get(2).unwrap_or(&0),
            ];
            let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
            let indices = [n >> 18 & 63, n >> 12 & 63, n >> 6 & 63, n & 63];
            for (i, index) in indices.iter().enumerate() {
                if i <= chunk.len() {
                    out.push(ALPHABET[*index as usize] as char);
                }
            }
        }
        out
    }

    let header = b64(r#"{"alg":"none","typ":"JWT"}"#);
    let claims = b64(&format!(
        r#"{{"sub":"{user_id}","exp":9999999999,"iat":1000000000}}"#
    ));
    let forged = format!("{header}.{claims}.");

    let req = actix_test::TestRequest::get()
        .uri("/api/auth/me")
        .peer_addr(peer_addr())
        .insert_header((header::AUTHORIZATION, format!("Bearer {forged}")))
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 401, "alg=none token must not authenticate");

    pool.close().await;
}

/// Register while trying to set columns the API never exposes. The DTOs use
/// `deny_unknown_fields`, so the request is refused outright rather than having
/// the extra keys quietly dropped — no account is created at all.
#[actix_web::test]
#[ignore = "requires test DB: docker compose -f docker-compose.test.yml up -d"]
async fn test_exploit_mass_assignment_on_register_is_refused() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/register")
        .peer_addr(peer_addr())
        .set_json(json!({
            "username": "massassign",
            "email": "massassign@mailbox.dev",
            "password": "Passw0rd123",
            "accepted_terms": true,
            // None of these may be honoured.
            "email_verified": true,
            "is_public": true,
            "totp_enabled": false,
            "id": "00000000-0000-4000-8000-000000000009"
        }))
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(
        resp.status(),
        400,
        "a register body carrying privileged columns must be refused"
    );

    let created = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM users WHERE email = $1")
        .bind("massassign@mailbox.dev")
        .fetch_one(&pool)
        .await
        .expect("count query");
    assert_eq!(
        created, 0,
        "the rejected request must not create an account"
    );

    // And the ordinary path still leaves the privileged columns at their safe
    // defaults, which is the property the rejection is protecting.
    let (_, _, user_id) =
        register_unverified_user(&app, "plainreg", "plainreg@mailbox.dev", "Pass1234").await;
    let row = sqlx::query_as::<_, (bool, bool)>(
        "SELECT email_verified, is_public FROM users WHERE id = $1",
    )
    .bind(Uuid::parse_str(&user_id).expect("uuid"))
    .fetch_one(&pool)
    .await
    .expect("registered user");
    assert!(!row.0, "a new account must not start email-verified");
    assert!(!row.1, "a new account must not start public");

    pool.close().await;
}

/// A user must not be able to modify another account's tracking entry, either
/// by patching it or deleting it.
#[actix_web::test]
#[ignore = "requires test DB: docker compose -f docker-compose.test.yml up -d"]
async fn test_exploit_cannot_touch_another_users_tracking() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (victim_token, _, _) =
        register_user(&app, "victimtr", "victimtr@mailbox.dev", "Passw0rd123").await;
    let (attacker_token, _, _) =
        register_user(&app, "attacktr", "attacktr@mailbox.dev", "Passw0rd123").await;

    // Tracking resolves against the local catalogue; seed it so the request
    // does not depend on an upstream lookup.
    sqlx::query(
        r#"INSERT INTO media (tmdb_id, media_type, title, runtime_minutes)
        VALUES (991501, 'movie', 'Exploit Test Movie', 100)"#,
    )
    .execute(&pool)
    .await
    .expect("seed media");

    let req = actix_test::TestRequest::post()
        .uri("/api/tracking")
        .peer_addr(peer_addr())
        .insert_header((header::AUTHORIZATION, format!("Bearer {victim_token}")))
        .set_json(json!({ "tmdb_id": 991501, "media_type": "movie", "status": "watching" }))
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 201, "victim should be able to track a title");
    let created: Value = actix_test::read_body_json(resp).await;
    let entry_id = created["id"].as_str().expect("tracking id").to_string();

    // Patch someone else's entry.
    let req = actix_test::TestRequest::patch()
        .uri(&format!("/api/tracking/{entry_id}"))
        .peer_addr(peer_addr())
        .insert_header((header::AUTHORIZATION, format!("Bearer {attacker_token}")))
        .set_json(json!({ "status": "dropped" }))
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert!(
        resp.status() == 404 || resp.status() == 403,
        "patching another user's tracking entry returned {}",
        resp.status()
    );

    // Delete someone else's entry.
    let req = actix_test::TestRequest::delete()
        .uri(&format!("/api/tracking/{entry_id}"))
        .peer_addr(peer_addr())
        .insert_header((header::AUTHORIZATION, format!("Bearer {attacker_token}")))
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert!(
        resp.status() == 404 || resp.status() == 403,
        "deleting another user's tracking entry returned {}",
        resp.status()
    );

    // The row must still be there, untouched.
    let still_watching =
        sqlx::query_scalar::<_, String>("SELECT status FROM user_media WHERE id = $1")
            .bind(Uuid::parse_str(&entry_id).expect("uuid"))
            .fetch_one(&pool)
            .await
            .expect("victim entry survives");
    assert_eq!(still_watching, "watching");

    pool.close().await;
}

/// SQL metacharacters must be stored and compared as data. Every query is
/// parameterised, so this is a regression guard against someone later building
/// a statement by formatting.
#[actix_web::test]
#[ignore = "requires test DB: docker compose -f docker-compose.test.yml up -d"]
async fn test_exploit_sql_metacharacters_are_treated_as_data() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (token, _, _) = register_user(&app, "sqluser", "sqluser@mailbox.dev", "Passw0rd123").await;

    let payload = "'; DROP TABLE users; --";
    let req = actix_test::TestRequest::post()
        .uri("/api/lists")
        .peer_addr(peer_addr())
        .insert_header((header::AUTHORIZATION, format!("Bearer {token}")))
        .set_json(json!({ "name": payload, "description": payload, "is_public": false }))
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 201);

    // The table still exists and the payload round-tripped as a literal string.
    let stored = sqlx::query_scalar::<_, String>("SELECT name FROM lists WHERE name = $1")
        .bind(payload)
        .fetch_one(&pool)
        .await
        .expect("users table intact and the name stored verbatim");
    assert_eq!(stored, payload);

    let users_exist = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM users")
        .fetch_one(&pool)
        .await
        .expect("users table still exists");
    assert!(users_exist >= 1);

    pool.close().await;
}

/// Brute-force a password and confirm the account locks. The important half is
/// the last assertion: once locked, even the *correct* password is refused, so
/// an attacker who guesses on the next attempt still gains nothing.
#[actix_web::test]
#[ignore = "requires test DB: docker compose -f docker-compose.test.yml up -d"]
async fn test_exploit_password_brute_force_locks_the_account() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    register_user(&app, "bruteme", "bruteme@mailbox.dev", "Pass1234").await;

    for attempt in 1..=5 {
        let req = actix_test::TestRequest::post()
            .uri("/api/auth/login")
            .peer_addr(peer_addr())
            .set_json(json!({ "email": "bruteme@mailbox.dev", "password": "WrongPass9" }))
            .to_request();
        let resp = actix_test::call_service(&app, req).await;
        assert_eq!(
            resp.status(),
            401,
            "attempt {attempt} should be unauthorized"
        );
    }

    let locked_until = sqlx::query_scalar::<_, Option<chrono::DateTime<chrono::Utc>>>(
        "SELECT login_locked_until FROM users WHERE email = $1",
    )
    .bind("bruteme@mailbox.dev")
    .fetch_one(&pool)
    .await
    .expect("user row");
    assert!(
        locked_until.is_some(),
        "five failures must lock the account"
    );

    // The real password must not open a locked account.
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/login")
        .peer_addr(peer_addr())
        .set_json(json!({ "email": "bruteme@mailbox.dev", "password": "Pass1234" }))
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_ne!(
        resp.status(),
        200,
        "a locked account must refuse even the correct password"
    );

    pool.close().await;
}

/// A TOTP code is single-use. Replaying one inside its validity window would
/// let anyone who observed a code once sign in again with it.
#[actix_web::test]
#[ignore = "requires test DB: docker compose -f docker-compose.test.yml up -d"]
async fn test_exploit_totp_code_cannot_be_replayed_at_login() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (access, _, _) = register_user(&app, "replayer", "replayer@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/2fa/setup")
        .insert_header(("Authorization", format!("Bearer {access}")))
        .peer_addr(peer_addr())
        .set_json(json!({ "password": "Pass1234" }))
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    let secret = totp_secret_bytes(&pool, "replayer@mailbox.dev").await;

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/2fa/enable")
        .insert_header(("Authorization", format!("Bearer {access}")))
        .peer_addr(peer_addr())
        .set_json(json!({ "code": current_totp_code(&secret) }))
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    // Enabling consumed the current step, so log in with the next one.
    let code = next_totp_code(&secret);
    let login = |code: String| {
        actix_test::TestRequest::post()
            .uri("/api/auth/login")
            .peer_addr(peer_addr())
            .set_json(json!({
                "email": "replayer@mailbox.dev",
                "password": "Pass1234",
                "totp_code": code
            }))
            .to_request()
    };

    let resp = actix_test::call_service(&app, login(code.clone())).await;
    assert_eq!(
        resp.status(),
        200,
        "the fresh code should authenticate once"
    );

    let resp = actix_test::call_service(&app, login(code)).await;
    assert_ne!(
        resp.status(),
        200,
        "the same TOTP code must not authenticate a second time"
    );

    pool.close().await;
}

// ── Show completion ───────────────────────────────────────────

/// Seed a show with one season of `episode_count` episodes, all aired.
async fn seed_finished_show(
    pool: &PgPool,
    tmdb_id: i32,
    show_status: &str,
    episode_count: i32,
) -> Uuid {
    let media_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title, status)
        VALUES ($1, 'tv', 'Completion Test Show', $2) RETURNING id"#,
    )
    .bind(tmdb_id)
    .bind(show_status)
    .fetch_one(pool)
    .await
    .expect("seed media");

    let season_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO seasons (media_id, season_number, episode_count) VALUES ($1, 1, $2) RETURNING id",
    )
    .bind(media_id)
    .bind(episode_count)
    .fetch_one(pool)
    .await
    .expect("seed season");

    for number in 1..=episode_count {
        sqlx::query(
            "INSERT INTO episodes (season_id, episode_number, air_date) VALUES ($1, $2, CURRENT_DATE - 30)",
        )
        .bind(season_id)
        .bind(number)
        .execute(pool)
        .await
        .expect("seed episode");
    }
    media_id
}

#[actix_web::test]
#[ignore = "requires test DB: docker compose -f docker-compose.test.yml up -d"]
async fn test_new_episodes_released_together_come_in_watching_order_across_pages() {
    // A whole season released on one date used to come back in random-UUID
    // order, because the episode id was the only tie-breaker. Inside a day the
    // list now runs by show, then season and episode, and the (date, id) cursor
    // every installed client already sends keeps that order across pages.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "bingeorder", "bingeorder@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();

    // "Completion Test Show": seven episodes, all on the same date.
    let later_show = seed_finished_show(&pool, 790101, "Ended", 7).await;
    // A second show released that same day sorts first by title.
    let earlier_show = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO media (tmdb_id, media_type, title) VALUES (790102, 'tv', 'Alpha Show') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let season = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO seasons (media_id, season_number) VALUES ($1, 1) RETURNING id",
    )
    .bind(earlier_show)
    .fetch_one(&pool)
    .await
    .unwrap();
    for number in [2, 1] {
        sqlx::query(
            "INSERT INTO episodes (season_id, episode_number, air_date) VALUES ($1, $2, CURRENT_DATE - 30)",
        )
        .bind(season)
        .bind(number)
        .execute(&pool)
        .await
        .unwrap();
    }
    for show in [later_show, earlier_show] {
        sqlx::query(
            "INSERT INTO user_media (user_id, media_id, status) VALUES ($1, $2, 'watching')",
        )
        .bind(user_id)
        .bind(show)
        .execute(&pool)
        .await
        .unwrap();
    }

    let today = chrono::Utc::now().date_naive();
    let mut seen = Vec::new();
    let mut cursor: Option<(String, String)> = None;
    for _ in 0..10 {
        let mut uri = format!("/api/calendar/new?today={today}&limit=2");
        if let Some((date, id)) = &cursor {
            uri.push_str(&format!("&before_date={date}&before_id={id}"));
        }
        let req = actix_test::TestRequest::get()
            .uri(&uri)
            .insert_header(("Authorization", format!("Bearer {token}")))
            .peer_addr(peer_addr())
            .to_request();
        let resp = actix_test::call_service(&app, req).await;
        assert_eq!(resp.status(), 200);
        let page: Value = actix_test::read_body_json(resp).await;
        for item in page["items"].as_array().unwrap() {
            seen.push(format!(
                "{} E{}",
                item["title"].as_str().unwrap(),
                item["episode_number"]
            ));
        }
        match page["next_cursor"].as_object() {
            Some(next) => {
                cursor = Some((
                    next["before_date"].as_str().unwrap().to_string(),
                    next["before_id"].as_str().unwrap().to_string(),
                ))
            }
            None => break,
        }
    }

    let expected: Vec<String> = ["Alpha Show E1", "Alpha Show E2"]
        .into_iter()
        .map(String::from)
        .chain((1..=7).map(|n| format!("Completion Test Show E{n}")))
        .collect();
    assert_eq!(
        seen, expected,
        "same-day episodes in watching order, none lost or repeated"
    );
}

#[actix_web::test]
#[ignore = "requires test DB: docker compose -f docker-compose.test.yml up -d"]
async fn test_finished_show_completes_when_the_last_episode_is_watched() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (token, _, user_id) =
        register_user(&app, "completer", "completer@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();
    let media_id = seed_finished_show(&pool, 992001, "Ended", 3).await;

    sqlx::query("INSERT INTO user_media (user_id, media_id, status) VALUES ($1, $2, 'watching')")
        .bind(user_id)
        .bind(media_id)
        .execute(&pool)
        .await
        .expect("track the show");

    let episodes = sqlx::query_scalar::<_, Uuid>(
        "SELECT e.id FROM episodes e JOIN seasons s ON s.id = e.season_id
         WHERE s.media_id = $1 ORDER BY e.episode_number",
    )
    .bind(media_id)
    .fetch_all(&pool)
    .await
    .expect("episode ids");

    let status_now = |pool: PgPool| async move {
        sqlx::query_scalar::<_, String>("SELECT status FROM user_media WHERE user_id = $1")
            .bind(user_id)
            .fetch_one(&pool)
            .await
            .expect("status")
    };

    for (index, episode_id) in episodes.iter().enumerate() {
        let req = actix_test::TestRequest::post()
            .uri(&format!("/api/calendar/episodes/{episode_id}/watched"))
            .insert_header((header::AUTHORIZATION, format!("Bearer {token}")))
            .peer_addr(peer_addr())
            .to_request();
        let resp = actix_test::call_service(&app, req).await;
        assert!(
            resp.status().is_success(),
            "watching episode {index} failed"
        );

        if index + 1 < episodes.len() {
            assert_eq!(
                status_now(pool.clone()).await,
                "watching",
                "the show must not complete before the last episode"
            );
        }
    }

    assert_eq!(status_now(pool.clone()).await, "completed");
    let completed_at = sqlx::query_scalar::<_, Option<chrono::NaiveDate>>(
        "SELECT completed_at FROM user_media WHERE user_id = $1",
    )
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .expect("completed_at");
    assert!(completed_at.is_some(), "completion must record a date");

    pool.close().await;
}

/// A show still in production stays on `watching` even with every aired episode
/// seen: the viewer is caught up, not finished, and next week proves it.
#[actix_web::test]
#[ignore = "requires test DB: docker compose -f docker-compose.test.yml up -d"]
async fn test_returning_show_stays_watching_when_caught_up() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (token, _, user_id) =
        register_user(&app, "caughtup", "caughtup@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();
    let media_id = seed_finished_show(&pool, 992002, "Returning Series", 2).await;

    sqlx::query("INSERT INTO user_media (user_id, media_id, status) VALUES ($1, $2, 'watching')")
        .bind(user_id)
        .bind(media_id)
        .execute(&pool)
        .await
        .expect("track the show");

    let episodes = sqlx::query_scalar::<_, Uuid>(
        "SELECT e.id FROM episodes e JOIN seasons s ON s.id = e.season_id WHERE s.media_id = $1",
    )
    .bind(media_id)
    .fetch_all(&pool)
    .await
    .expect("episode ids");

    for episode_id in episodes {
        let req = actix_test::TestRequest::post()
            .uri(&format!("/api/calendar/episodes/{episode_id}/watched"))
            .insert_header((header::AUTHORIZATION, format!("Bearer {token}")))
            .peer_addr(peer_addr())
            .to_request();
        assert!(actix_test::call_service(&app, req)
            .await
            .status()
            .is_success());
    }

    let status =
        sqlx::query_scalar::<_, String>("SELECT status FROM user_media WHERE user_id = $1")
            .bind(user_id)
            .fetch_one(&pool)
            .await
            .expect("status");
    assert_eq!(
        status, "watching",
        "a returning series must not be marked completed just for being caught up"
    );

    pool.close().await;
}

// ── Episode reactions ─────────────────────────────────────────

#[actix_web::test]
#[ignore = "requires test DB: docker compose -f docker-compose.test.yml up -d"]
async fn test_episode_reactions_require_having_watched_and_aggregate() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (viewer, _, viewer_id) =
        register_user(&app, "reactor", "reactor@mailbox.dev", "Pass1234").await;
    let (other, _, _) = register_user(&app, "reactor2", "reactor2@mailbox.dev", "Pass1234").await;
    let viewer_id = Uuid::parse_str(&viewer_id).unwrap();

    let media_id = seed_finished_show(&pool, 993001, "Ended", 1).await;
    let episode_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT e.id FROM episodes e JOIN seasons s ON s.id = e.season_id WHERE s.media_id = $1",
    )
    .bind(media_id)
    .fetch_one(&pool)
    .await
    .expect("episode id");

    let react = |token: &str, reaction: &str| {
        actix_test::TestRequest::put()
            .uri(&format!("/api/media/episodes/{episode_id}/reaction"))
            .insert_header((header::AUTHORIZATION, format!("Bearer {token}")))
            .peer_addr(peer_addr())
            .set_json(json!({ "reaction": reaction }))
            .to_request()
    };

    // Reacting to something you have not watched is refused.
    let resp = actix_test::call_service(&app, react(&viewer, "loved")).await;
    assert_eq!(
        resp.status(),
        400,
        "reacting without watching the episode must be refused"
    );

    sqlx::query("INSERT INTO watch_history (user_id, media_id, episode_id) VALUES ($1, $2, $3)")
        .bind(viewer_id)
        .bind(media_id)
        .bind(episode_id)
        .execute(&pool)
        .await
        .expect("record the watch");

    assert_eq!(
        actix_test::call_service(&app, react(&viewer, "loved"))
            .await
            .status(),
        200
    );

    // Changing your mind replaces rather than accumulates.
    assert_eq!(
        actix_test::call_service(&app, react(&viewer, "shocked"))
            .await
            .status(),
        200
    );
    let rows = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM episode_reactions WHERE user_id = $1 AND episode_id = $2",
    )
    .bind(viewer_id)
    .bind(episode_id)
    .fetch_one(&pool)
    .await
    .expect("count");
    assert_eq!(rows, 1, "a second reaction must replace the first");

    // An unknown reaction never reaches the table.
    let resp = actix_test::call_service(&app, react(&viewer, "definitely-not-a-reaction")).await;
    assert_eq!(resp.status(), 400);

    // The detail endpoint reports aggregate counts and the viewer's own pick,
    // and says nothing about who reacted.
    let req = actix_test::TestRequest::get()
        .uri(&format!("/api/media/episodes/{episode_id}"))
        .insert_header((header::AUTHORIZATION, format!("Bearer {viewer}")))
        .peer_addr(peer_addr())
        .to_request();
    let body: Value = actix_test::read_body_json(actix_test::call_service(&app, req).await).await;
    assert_eq!(body["my_reaction"], "shocked");
    assert_eq!(body["reactions"][0]["reaction"], "shocked");
    assert_eq!(body["reactions"][0]["count"], 1);
    assert!(
        body.to_string().find("user_id").is_none(),
        "reaction aggregates must not expose who reacted"
    );

    // Another account sees the same counts but no reaction of its own.
    let req = actix_test::TestRequest::get()
        .uri(&format!("/api/media/episodes/{episode_id}"))
        .insert_header((header::AUTHORIZATION, format!("Bearer {other}")))
        .peer_addr(peer_addr())
        .to_request();
    let body: Value = actix_test::read_body_json(actix_test::call_service(&app, req).await).await;
    assert!(body["my_reaction"].is_null());
    assert_eq!(body["reactions"][0]["count"], 1);

    // Removing it clears the aggregate.
    let req = actix_test::TestRequest::delete()
        .uri(&format!("/api/media/episodes/{episode_id}/reaction"))
        .insert_header((header::AUTHORIZATION, format!("Bearer {viewer}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    let remaining = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM episode_reactions")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(remaining, 0);

    pool.close().await;
}

// ── Rate-limited routing wiring ────────────────────────────────
//
// configure_with_rate_limits restructures the route tree — images into their
// own scopes, a shared governor wrapping the rest. An earlier version of that
// split 404'd every route, including /api/health, and nothing caught it because
// the integration harness uses the un-limited configure. This boots the app the
// way production does and asserts the tree still resolves.

fn build_rate_limited_app(
    pool: PgPool,
) -> actix_web::App<
    impl actix_web::dev::ServiceFactory<
        actix_web::dev::ServiceRequest,
        Config = (),
        Response = actix_web::dev::ServiceResponse<impl actix_web::body::MessageBody>,
        Error = actix_web::Error,
        InitError = (),
    >,
> {
    use cinetrack::middleware::rate_limit::RateLimitConfig;

    let shared = RateLimitConfig::new(20, 100).expect("shared limiter");
    let auth = cinetrack::routes::auth::build_rate_limiter();
    let client_error = cinetrack::routes::client_errors::build_rate_limiter();
    let csp_report = cinetrack::routes::csp_report::build_rate_limiter();
    let push = cinetrack::routes::push::build_rate_limiter();
    let image = cinetrack::routes::assets::build_image_rate_limiter();

    // Register storage as None so the image handler returns a clean 400
    // ("storage not configured") rather than a 500 from a missing extractor,
    // making the routing assertions deterministic.
    let storage: Option<cinetrack::services::storage::StorageService> = None;

    actix_web::App::new()
        .app_data(web::Data::new(pool))
        .app_data(web::Data::new(test_config()))
        .app_data(web::Data::new(cinetrack::services::tmdb::TmdbService::new(
            &test_config(),
        )))
        .app_data(web::Data::new(storage))
        .configure(move |cfg| {
            cinetrack::routes::configure_with_rate_limits(
                cfg,
                &auth,
                &client_error,
                &csp_report,
                &push,
                &image,
                &shared,
            )
        })
}

#[actix_web::test]
#[ignore = "requires test DB: docker compose -f docker-compose.test.yml up -d"]
async fn test_rate_limited_wiring_resolves_every_route_class() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(build_rate_limited_app(pool.clone())).await;

    // The regression was a routing 404 on everything. Health is unauthenticated,
    // so a 200 proves the /api scope still matches under the shared governor.
    let req = actix_test::TestRequest::get()
        .uri("/api/health")
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(
        actix_test::call_service(&app, req).await.status(),
        200,
        "the /api scope must still resolve after the rate-limit restructure"
    );

    // An authed route reaches its handler and refuses (401), rather than 404ing
    // because the scope stopped matching.
    let req = actix_test::TestRequest::get()
        .uri("/api/tracking")
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 401);

    // The image routes live in their own top-level scopes now; they must still
    // reach their handler. A bad poster spec is a handler 404/400, not a routing
    // miss — the point is the request is routed at all, so assert it is not the
    // one thing that would mean the scope vanished: it must not be a 401 (which
    // would mean it fell through into the authed /api scope).
    for path in ["/api/img/w342/x.jpg", "/api/assets/posters/w342/x.jpg"] {
        let req = actix_test::TestRequest::get()
            .uri(path)
            .peer_addr(peer_addr())
            .to_request();
        let status = actix_test::call_service(&app, req).await.status();
        assert_ne!(
            status, 401,
            "{path} must route to the public image handler, not fall into the authed API scope"
        );
        assert_ne!(
            status.as_u16(),
            404,
            "{path} must be routed, got a routing miss"
        );
    }

    // The link-preview routes sit at the top level too, and nginx sends preview
    // crawlers straight at them. The first version of them was registered in
    // `configure` — which this function is not — so they shipped as a 404 that
    // every test and every check passed straight over. A card for a title that
    // does not exist is still a card, so 200 is the answer either way; what is
    // asserted is that the request is routed at all.
    //
    // HEAD is asserted alongside GET because some preview services ask for the
    // headers before spending a body fetch. With only GET registered, and the
    // vhost routing a crawler here while a reader goes to the application, the
    // same URL answered a crawler 404 and a browser 200 — so a previewer that
    // checks first would abandon the preview.
    for path in [
        "/unfurl/media/550",
        "/unfurl/list/00000000-0000-4000-8000-000000000000",
        "/unfurl/profile/nobody",
        "/unfurl/recap/00000000-0000-4000-8000-000000000000",
    ] {
        for method in ["GET", "HEAD"] {
            let builder = if method == "GET" {
                actix_test::TestRequest::get()
            } else {
                actix_test::TestRequest::default().method(actix_web::http::Method::HEAD)
            };
            let req = builder.uri(path).peer_addr(peer_addr()).to_request();
            let status = actix_test::call_service(&app, req).await.status();
            assert_eq!(
                status.as_u16(),
                200,
                "{method} {path} must reach the unfurl handler; a 404 here means \
                 it was never registered for this method"
            );
        }
    }

    // The public title pages are two more top-level scopes. A title that has
    // no page is the handler's own 404 page, which says `noindex`; a routing
    // miss is an empty 404 without it.
    for path in ["/ro/film/1", "/ro/serial/1", "/en/movie/1", "/en/tv/1"] {
        let req = actix_test::TestRequest::get()
            .uri(path)
            .peer_addr(peer_addr())
            .to_request();
        let response = actix_test::call_service(&app, req).await;
        assert_eq!(response.status().as_u16(), 404, "{path}");
        let body = actix_test::read_body(response).await;
        assert!(
            String::from_utf8_lossy(&body).contains(r#"<meta name="robots" content="noindex" />"#),
            "{path} must reach the title page handler"
        );
    }

    // The genre and popularity lists share the language scopes.
    for path in [
        "/ro/filme",
        "/ro/seriale",
        "/en/movies",
        "/en/series",
        "/ro/seriale/episoade-noi",
        "/en/series/new-episodes",
    ] {
        let req = actix_test::TestRequest::get()
            .uri(path)
            .peer_addr(peer_addr())
            .to_request();
        assert_eq!(
            actix_test::call_service(&app, req).await.status().as_u16(),
            200,
            "{path}"
        );
    }

    // And the sitemap index, which the backend now answers in place of the
    // frontend's static file.
    let req = actix_test::TestRequest::get()
        .uri("/sitemap.xml")
        .peer_addr(peer_addr())
        .to_request();
    let response = actix_test::call_service(&app, req).await;
    assert_eq!(response.status().as_u16(), 200);
    let body = actix_test::read_body(response).await;
    assert!(String::from_utf8_lossy(&body).contains("<sitemapindex"));

    pool.close().await;
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn catalog_hydration_backfills_held_titles_before_fetching_new_ones() {
    use cinetrack::services::catalog_hydration::{hydrate_popular_catalog, HydrationOptions};
    use cinetrack::services::tmdb::TmdbService;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let upstream = actix_web::rt::spawn(async move {
        let mut requested = Vec::new();
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = vec![0_u8; 4096];
            let read = stream.read(&mut request).await.unwrap();
            let line = String::from_utf8_lossy(&request[..read])
                .lines()
                .next()
                .unwrap()
                .to_string();
            let id = if line.starts_with("GET /movie/660002?") {
                660002
            } else {
                660001
            };
            requested.push(id);
            let body = format!(
                r#"{{"id": {id}, "title": "Fixture {id}", "overview": "Detail",
                    "release_date": "2026-01-01", "status": "Released", "genres": [],
                    "runtime": 90, "vote_average": 7.0,
                    "alternative_titles": {{"titles": []}},
                    "translations": {{"translations": [{{"iso_3166_1": "RO", "iso_639_1": "ro",
                        "data": {{"title": "Titlu {id}", "overview": "Rezumat"}}}}]}}}}"#
            );
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
        requested
    });

    let pool = setup_pool().await;
    clean_db(&pool).await;
    sqlx::query(
        r#"INSERT INTO catalog_external_ids (media_type, tmdb_id, adult, video, popularity)
        VALUES ('movie', 660001, false, false, 1000.0),
               ('movie', 660002, false, false, 1.0)"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO catalog_external_titles (media_type, tmdb_id, title)
        VALUES ('movie', 660001, 'Never Fetched'), ('movie', 660002, 'Held Without Romanian')"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO catalog_sync_state
            (provider, export_date, movie_rows, tv_rows, movie_sha256, tv_sha256,
             movie_object_key, tv_object_key)
        VALUES ('tmdb', CURRENT_DATE, 2, 1, repeat('a', 64), repeat('b', 64),
                'catalog/movie.gz', 'catalog/tv.gz')"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    // Fetched in full before the Romanian text was kept: fresh, aliases done,
    // not due for another month — only `localizations_cached_at` is missing.
    sqlx::query(
        r#"INSERT INTO media (tmdb_id, media_type, title, metadata_level, tmdb_cached_at,
                              title_aliases_cached_at)
        VALUES (660002, 'movie', 'Held Without Romanian', 'detail', NOW(), NOW())"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO catalog_hydration_state
            (media_type, tmdb_id, outcome, consecutive_failures,
             last_attempt_at, next_attempt_at, last_success_at)
        VALUES ('movie', 660002, 'success', 0, NOW(), NOW() + INTERVAL '30 days', NOW())"#,
    )
    .execute(&pool)
    .await
    .unwrap();

    let mut config = test_config();
    config.tmdb_base_url = format!("http://{address}");
    let tmdb = TmdbService::new(&config);
    let options = HydrationOptions {
        budget: 1,
        request_delay: std::time::Duration::ZERO,
    };
    for _ in 0..2 {
        let summary = hydrate_popular_catalog(&pool, &tmdb, options)
            .await
            .unwrap();
        assert_eq!((summary.selected, summary.succeeded), (1, 1));
    }

    // The held title first, though a thousand times less popular; the new one
    // on the next run, once nothing is left to backfill.
    assert_eq!(upstream.await.unwrap(), vec![660002, 660001]);
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            r#"SELECT l.title FROM media_localizations l
            JOIN media m ON m.id = l.media_id WHERE m.tmdb_id = 660002"#,
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        "Titlu 660002"
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn catalog_hydration_fills_the_language_of_tracked_titles_first() {
    use cinetrack::services::catalog_hydration::{hydrate_popular_catalog, HydrationOptions};
    use cinetrack::services::tmdb::TmdbService;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let upstream = actix_web::rt::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = vec![0_u8; 4096];
        let read = stream.read(&mut request).await.unwrap();
        let line = String::from_utf8_lossy(&request[..read])
            .lines()
            .next()
            .unwrap()
            .to_string();
        let body = r#"{"id": 660012, "title": "Tracked Anime", "overview": "Detail",
            "release_date": "2021-12-24", "status": "Released", "original_language": "ja",
            "genres": [{"id": 16, "name": "Animation"}], "runtime": 105, "vote_average": 8.0,
            "alternative_titles": {"titles": []}, "translations": {"translations": []}}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(response.as_bytes()).await.unwrap();
        line
    });

    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (_, _, user_id) =
        register_user(&app, "languagefill", "languagefill@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();
    sqlx::query(
        r#"INSERT INTO catalog_external_ids (media_type, tmdb_id, adult, video, popularity)
        VALUES ('movie', 660011, false, false, 1000.0), ('movie', 660012, false, false, 1.0)"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO catalog_external_titles (media_type, tmdb_id, title)
        VALUES ('movie', 660011, 'Untracked'), ('movie', 660012, 'Tracked Anime')"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO catalog_sync_state
            (provider, export_date, movie_rows, tv_rows, movie_sha256, tv_sha256,
             movie_object_key, tv_object_key)
        VALUES ('tmdb', CURRENT_DATE, 2, 1, repeat('a', 64), repeat('b', 64),
                'catalog/movie.gz', 'catalog/tv.gz')"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    // Both fetched in full, fresh and not due, before the language was kept.
    sqlx::query(
        r#"INSERT INTO media (tmdb_id, media_type, title, metadata_level, tmdb_cached_at,
                              title_aliases_cached_at, localizations_cached_at)
        VALUES (660011, 'movie', 'Untracked', 'detail', NOW(), NOW(), NOW()),
               (660012, 'movie', 'Tracked Anime', 'detail', NOW(), NOW(), NOW())"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO catalog_hydration_state
            (media_type, tmdb_id, outcome, consecutive_failures,
             last_attempt_at, next_attempt_at, last_success_at)
        SELECT 'movie', tmdb_id, 'success', 0, NOW(), NOW() + INTERVAL '30 days', NOW()
        FROM media"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO user_media (user_id, media_id, status)
        SELECT $1, id, 'completed' FROM media WHERE tmdb_id = 660012"#,
    )
    .bind(user_id)
    .execute(&pool)
    .await
    .unwrap();

    let mut config = test_config();
    config.tmdb_base_url = format!("http://{address}");
    let tmdb = TmdbService::new(&config);
    let options = HydrationOptions {
        budget: 5,
        request_delay: std::time::Duration::ZERO,
    };
    let summary = hydrate_popular_catalog(&pool, &tmdb, options)
        .await
        .unwrap();
    assert_eq!((summary.selected, summary.succeeded), (1, 1));
    assert!(upstream.await.unwrap().starts_with("GET /movie/660012?"));
    assert_eq!(
        sqlx::query_scalar::<_, Option<String>>(
            "SELECT original_language FROM media WHERE tmdb_id = 660012"
        )
        .fetch_one(&pool)
        .await
        .unwrap()
        .as_deref(),
        Some("ja")
    );

    // Filled, it is not taken again; the untracked one waits for its turn.
    let summary = hydrate_popular_catalog(&pool, &tmdb, options)
        .await
        .unwrap();
    assert_eq!(summary.selected, 0);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn genre_and_popularity_lists_link_the_titles_that_have_pages() {
    let pool = setup_pool().await;
    clean_db(&pool).await;

    // Twelve dramas, the fewest a genre's list needs; the most popular first.
    sqlx::query(
        r#"INSERT INTO media (tmdb_id, media_type, title, release_date, genres, metadata_level, popularity)
        SELECT 920000 + n, 'movie', 'Drama ' || n, '2020-01-01',
               '[{"id": 18, "name": "Drama"}]', 'detail', 100 - n
        FROM generate_series(1, 12) AS n"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO media_localizations (media_id, language_code, title) \
         SELECT id, 'ro', 'Drama românească' FROM media WHERE tmdb_id = 920001",
    )
    .execute(&pool)
    .await
    .unwrap();
    // One horror film: too few for a list of its own.
    sqlx::query(
        r#"INSERT INTO media (tmdb_id, media_type, title, genres, metadata_level, popularity)
        VALUES (920100, 'movie', 'Lone Horror', '[{"id": 27, "name": "Horror"}]', 'detail', 500)"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    // A drama with no inventory row has no page, so no list may link it.
    sqlx::query(
        r#"INSERT INTO media (tmdb_id, media_type, title, genres, metadata_level)
        VALUES (920200, 'movie', 'Unlisted', '[{"id": 18, "name": "Drama"}]', 'detail')"#,
    )
    .execute(&pool)
    .await
    .unwrap();

    let app = actix_test::init_service(create_app_with_config(pool.clone(), test_config())).await;
    macro_rules! get {
        ($path:expr) => {{
            let response = actix_test::call_service(
                &app,
                actix_test::TestRequest::get()
                    .uri($path)
                    .peer_addr(peer_addr())
                    .to_request(),
            )
            .await;
            let status = response.status().as_u16();
            let body = String::from_utf8(actix_test::read_body(response).await.to_vec()).unwrap();
            (status, body)
        }};
    }

    let (status, body) = get!("/ro/filme/drama");
    assert_eq!(status, 200);
    assert!(body.contains("<h1>Cele mai populare filme din genul Dramă</h1>"));
    assert!(body.contains(r#"<a href="/ro/film/920001-drama-romaneasca">"#));
    assert!(body.contains(r#"<a href="/ro/film/920012-drama-12">"#));
    assert!(!body.contains("920200"));
    // The horror list does not exist, so the genre menu does not offer it.
    assert!(!body.contains("/ro/filme/horror"));
    let first = body.find("920001").unwrap();
    let last = body.find("920012").unwrap();
    assert!(first < last, "ordered by popularity");

    let (status, body) = get!("/ro/filme");
    assert_eq!(status, 200);
    assert!(body.contains(r#"<li><a href="/ro/filme/drama">Dramă</a></li>"#));
    // Popular overall includes the lone horror film, the most popular of all.
    assert!(body.find("920100").unwrap() < body.find("920001").unwrap());

    let (status, body) = get!("/en/movies/drama");
    assert_eq!(status, 200);
    assert!(body.contains(r#"hreflang="ro" href="https://vazute.com/ro/filme/drama""#));
    assert!(body.contains(r#"<a href="/en/movie/920001-drama-1">"#));

    // An empty kind still has its overall list.
    assert_eq!(get!("/en/series").0, 200);
    for path in [
        "/ro/filme/horror",
        "/ro/filme/copii",
        "/en/series/horror",
        "/en/movies/Drama",
    ] {
        let (status, body) = get!(path);
        assert_eq!(status, 404, "{path}");
        assert!(body.contains(r#"content="noindex""#), "{path}");
    }

    let (status, lists) = get!("/sitemaps/lists.xml");
    assert_eq!(status, 200);
    for loc in [
        "/ro/filme",
        "/ro/filme/drama",
        "/en/movies/drama",
        "/ro/seriale",
        "/en/series",
    ] {
        assert!(
            lists.contains(&format!("<loc>https://vazute.com{loc}</loc>")),
            "{loc}"
        );
    }
    assert!(!lists.contains("horror"));

    // And a title page links its genre to the list.
    let (status, body) = get!("/en/movie/920002-drama-2");
    assert_eq!(status, 200);
    assert!(body.contains(r#"<li><a href="/en/movies/drama">Drama</a></li>"#));
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn the_new_episodes_page_lists_the_week_day_by_day() {
    let pool = setup_pool().await;
    clean_db(&pool).await;

    // Today in Romania, which is what the page counts from; the test database
    // runs in UTC, and the two dates differ for two hours every night.
    let today = sqlx::query_scalar::<_, chrono::NaiveDate>(
        "SELECT (NOW() AT TIME ZONE 'Europe/Bucharest')::date",
    )
    .fetch_one(&pool)
    .await
    .unwrap();

    // tmdb_id, title, genres, popularity (NULL: no page)
    let shows: [(i32, &str, &str, Option<f64>); 4] = [
        (
            940001,
            "Weekly Drama",
            r#"[{"id": 18, "name": "Drama"}]"#,
            Some(50.0),
        ),
        (
            940002,
            "Binge Drop",
            r#"[{"id": 35, "name": "Comedy"}]"#,
            Some(90.0),
        ),
        (
            940003,
            "Late Talk",
            r#"[{"id": 10767, "name": "Talk"}]"#,
            Some(99.0),
        ),
        (940004, "No Page Show", "[]", None),
    ];
    for (tmdb_id, title, genres, popularity) in shows {
        sqlx::query(
            r#"INSERT INTO media (tmdb_id, media_type, title, genres, metadata_level, popularity, status)
            VALUES ($1, 'tv', $2, $3::jsonb, 'detail', $4, 'Returning Series')"#,
        )
        .bind(tmdb_id)
        .bind(title)
        .bind(genres)
        .bind(popularity)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO seasons (media_id, season_number, name) \
             SELECT id, 1, 'Season 1' FROM media WHERE tmdb_id = $1",
        )
        .bind(tmdb_id)
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO media_localizations (media_id, language_code, title) \
         SELECT id, 'ro', 'Dramă săptămânală' FROM media WHERE tmdb_id = 940001",
    )
    .execute(&pool)
    .await
    .unwrap();
    // tmdb_id, episode, days from today, name
    let episodes: [(i32, i32, i64, &str); 9] = [
        (940001, 3, 0, "Today's Episode"),
        (940001, 4, 7, "Next Week"),
        (940001, 2, -1, "Yesterday"),
        (940002, 1, 2, "One"),
        (940002, 2, 2, "Two"),
        (940002, 3, 2, "Three"),
        (940003, 101, 0, "Talk Tonight"),
        (940004, 1, 0, "Hidden"),
        (940001, 5, 6, "Last Day"),
    ];
    for (tmdb_id, number, offset, name) in episodes {
        sqlx::query(
            "INSERT INTO episodes (season_id, episode_number, name, air_date) \
             SELECT s.id, $2, $3, $4 FROM seasons s JOIN media m ON m.id = s.media_id \
             WHERE m.tmdb_id = $1",
        )
        .bind(tmdb_id)
        .bind(number)
        .bind(name)
        .bind(today + chrono::Duration::days(offset))
        .execute(&pool)
        .await
        .unwrap();
    }

    let app = actix_test::init_service(create_app_with_config(pool.clone(), test_config())).await;
    macro_rules! get {
        ($path:expr) => {{
            let response = actix_test::call_service(
                &app,
                actix_test::TestRequest::get()
                    .uri($path)
                    .peer_addr(peer_addr())
                    .to_request(),
            )
            .await;
            let status = response.status().as_u16();
            let body = String::from_utf8(actix_test::read_body(response).await.to_vec()).unwrap();
            (status, body)
        }};
    }

    let (status, body) = get!("/ro/seriale/episoade-noi");
    assert_eq!(status, 200);
    assert!(body.contains("<h1>Episoade noi săptămâna aceasta</h1>"));
    assert!(body.contains(&format!(r#"<time datetime="{today}">Azi · "#)));
    assert!(body.contains(r#"<a href="/ro/serial/940001-drama-saptamanala">"#));
    assert!(body.contains("S01E03 · Today&#39;s Episode"));
    // Released together, they are one line.
    assert!(body.contains("S01E01–E03 · 3 episoade"));
    assert!(body.contains("S01E05 · Last Day"), "the seventh day is in");
    for absent in ["Next Week", "Yesterday", "Talk Tonight", "Hidden", "940004"] {
        assert!(!body.contains(absent), "{absent}");
    }
    assert!(body.contains(r#"content="index, follow, max-image-preview:large""#));

    let (status, body) = get!("/en/series/new-episodes");
    assert_eq!(status, 200);
    assert!(body.contains(r#"<a href="/en/tv/940001-weekly-drama">"#));
    assert!(body.contains("S01E01–E03 · 3 episodes"));

    // It sits beside the genre lists without being read as a genre, and the
    // genre lists still answer.
    assert_eq!(
        get!("/ro/seriale/drama").0,
        404,
        "too few dramas for a list"
    );
    let (_, lists) = get!("/sitemaps/lists.xml");
    assert!(lists.contains("<loc>https://vazute.com/ro/seriale/episoade-noi</loc>"));
    assert!(lists.contains("<loc>https://vazute.com/en/series/new-episodes</loc>"));

    // Every public page links to it.
    let (_, page) = get!("/ro/serial/940001-drama-saptamanala");
    assert!(page.contains(r#"<a href="/ro/seriale/episoade-noi">Episoade noi</a>"#));

    // A week with nothing in it is still a page, but not one to index.
    sqlx::query("DELETE FROM episodes")
        .execute(&pool)
        .await
        .unwrap();
    let (status, body) = get!("/en/series/new-episodes");
    assert_eq!(status, 200);
    assert!(body.contains(r#"<meta name="robots" content="noindex, follow" />"#));
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn release_schedules_also_refresh_airing_series_with_a_page() {
    use cinetrack::services::release_schedule::{
        sync_tracked_release_schedules, ReleaseScheduleOptions,
    };
    use cinetrack::services::tmdb::TmdbService;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let detail = |id: i32| {
        format!(
            r#"{{"id": {id}, "name": "Show {id}", "original_name": "Show {id}",
                "status": "Returning Series", "genres": [], "episode_run_time": [30],
                "vote_average": 7.0,
                "seasons": [{{"id": {id}1, "season_number": 1, "name": "Season 1",
                              "episode_count": 1, "air_date": "2026-01-01"}}],
                "next_episode_to_air": {{"season_number": 1}},
                "last_episode_to_air": {{"season_number": 1}}}}"#
        )
    };
    let season = r#"{"episodes": [{"episode_number": 1, "name": "E1", "air_date": "2026-01-01"}]}"#;
    // Tracked first even though it is the least popular, then the airing
    // series with a page by popularity. Nothing else may be asked for: the
    // server below accepts exactly these requests, in this order.
    let responses = vec![
        ("/tv/950001?".to_string(), detail(950001)),
        ("/tv/950001/season/1?".to_string(), season.to_string()),
        ("/tv/950003?".to_string(), detail(950003)),
        ("/tv/950003/season/1?".to_string(), season.to_string()),
        ("/tv/950002?".to_string(), detail(950002)),
        ("/tv/950002/season/1?".to_string(), season.to_string()),
    ];
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let upstream = actix_web::rt::spawn(async move {
        for (expected_path, body) in responses {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = vec![0_u8; 4096];
            let read = stream.read(&mut request).await.unwrap();
            let line = String::from_utf8_lossy(&request[..read]).to_string();
            assert!(
                line.starts_with(&format!("GET {expected_path}")),
                "expected {expected_path}, got {}",
                line.lines().next().unwrap_or_default()
            );
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });

    let pool = setup_pool().await;
    clean_db(&pool).await;
    // tmdb_id, status, popularity (NULL: no page), tracked
    let seeds: [(i32, &str, Option<f64>, bool); 6] = [
        (950001, "Returning Series", Some(1.0), true),
        (950002, "Returning Series", Some(10.0), false),
        (950003, "In Production", Some(20.0), false),
        (950004, "Ended", Some(99.0), false),
        (950005, "Returning Series", None, false),
        (950006, "Returning Series", Some(50.0), false),
    ];
    let user_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO users (username, email) VALUES ('airing', 'airing@mailbox.dev') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    for (tmdb_id, status, popularity, tracked) in seeds {
        let media_id = sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO media (tmdb_id, media_type, title, status, metadata_level, popularity)
            VALUES ($1, 'tv', 'Seed', $2, 'detail', $3) RETURNING id"#,
        )
        .bind(tmdb_id)
        .bind(status)
        .bind(popularity)
        .fetch_one(&pool)
        .await
        .unwrap();
        if tracked {
            sqlx::query(
                "INSERT INTO user_media (user_id, media_id, status) VALUES ($1, $2, 'watching')",
            )
            .bind(user_id)
            .bind(media_id)
            .execute(&pool)
            .await
            .unwrap();
        }
    }
    // Refreshed an hour ago: not due yet, however popular.
    sqlx::query(
        r#"INSERT INTO release_schedule_sync_state
            (media_id, outcome, consecutive_failures, last_attempt_at, next_attempt_at, last_success_at)
        SELECT id, 'success', 0, NOW() - INTERVAL '1 hour', NOW() + INTERVAL '23 hours', NOW() - INTERVAL '1 hour'
        FROM media WHERE tmdb_id = 950006"#,
    )
    .execute(&pool)
    .await
    .unwrap();

    let mut config = test_config();
    config.tmdb_base_url = format!("http://{address}");
    let tmdb = TmdbService::new(&config);
    let summary = sync_tracked_release_schedules(
        &pool,
        &tmdb,
        ReleaseScheduleOptions {
            budget: 10,
            request_delay: std::time::Duration::ZERO,
        },
    )
    .await
    .unwrap();
    upstream.await.unwrap();
    assert_eq!(summary.selected, 3);
    assert_eq!(summary.succeeded, 3);

    // Tracked keeps its six-hour cadence; the untracked come back in a day.
    let cadence = sqlx::query_as::<_, (i32, f64)>(
        r#"SELECT m.tmdb_id, EXTRACT(EPOCH FROM (s.next_attempt_at - s.last_attempt_at))::float8 / 3600
        FROM release_schedule_sync_state s JOIN media m ON m.id = s.media_id
        WHERE m.tmdb_id IN (950001, 950002, 950003)
        ORDER BY m.tmdb_id"#,
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let hours = cadence
        .iter()
        .map(|(_, h)| h.round() as i64)
        .collect::<Vec<_>>();
    assert_eq!(hours, vec![6, 24, 24]);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_series_tracked_after_an_untracked_refresh_keeps_the_tracked_cadence() {
    // On 2026-11-29 a series refreshed while nobody tracked it was added to a
    // library at 07:03 and then waited out the untracked day-long cadence
    // until 12:20, which the stale-schedule alert reported as a failure.
    use cinetrack::services::release_schedule::{
        sync_tracked_release_schedules, ReleaseScheduleOptions,
    };
    use cinetrack::services::tmdb::TmdbService;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let detail = r#"{"id": 951001, "name": "Show", "original_name": "Show",
        "status": "Returning Series", "genres": [], "episode_run_time": [30],
        "vote_average": 7.0,
        "seasons": [{"id": 9510011, "season_number": 1, "name": "Season 1",
                     "episode_count": 1, "air_date": "2026-01-01"}],
        "next_episode_to_air": {"season_number": 1},
        "last_episode_to_air": {"season_number": 1}}"#;
    let season = r#"{"episodes": [{"episode_number": 1, "name": "E1", "air_date": "2026-01-01"}]}"#;
    // Only the series that is tracked, airing and older than the tracked
    // cadence may be asked for.
    let responses = vec![
        ("/tv/951001?", detail.to_string()),
        ("/tv/951001/season/1?", season.to_string()),
    ];
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let upstream = actix_web::rt::spawn(async move {
        for (expected_path, body) in responses {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = vec![0_u8; 4096];
            let read = stream.read(&mut request).await.unwrap();
            let line = String::from_utf8_lossy(&request[..read]).to_string();
            assert!(
                line.starts_with(&format!("GET {expected_path}")),
                "expected {expected_path}, got {}",
                line.lines().next().unwrap_or_default()
            );
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });

    let pool = setup_pool().await;
    clean_db(&pool).await;
    let user_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO users (username, email) VALUES ('cadence', 'cadence@mailbox.dev') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    // tmdb_id, status, library status (None: untracked), hours since the last
    // success. Every one was scheduled on the untracked cadence: next attempt
    // a day after its last success, so none is due by that alone.
    let seeds: [(i32, &str, Option<&str>, i32); 5] = [
        (951001, "Returning Series", Some("watching"), 7),
        (951002, "Returning Series", Some("watching"), 2),
        (951003, "Ended", Some("watching"), 7),
        (951004, "Returning Series", None, 7),
        (951005, "Returning Series", Some("dropped"), 7),
    ];
    for (tmdb_id, status, library, hours_ago) in seeds {
        let media_id = sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO media (tmdb_id, media_type, title, status, metadata_level, popularity)
            VALUES ($1, 'tv', 'Seed', $2, 'detail', 10.0) RETURNING id"#,
        )
        .bind(tmdb_id)
        .bind(status)
        .fetch_one(&pool)
        .await
        .unwrap();
        if let Some(library) = library {
            sqlx::query("INSERT INTO user_media (user_id, media_id, status) VALUES ($1, $2, $3)")
                .bind(user_id)
                .bind(media_id)
                .bind(library)
                .execute(&pool)
                .await
                .unwrap();
        }
        sqlx::query(
            r#"INSERT INTO release_schedule_sync_state
                (media_id, outcome, consecutive_failures, last_attempt_at, next_attempt_at, last_success_at)
            VALUES ($1, 'success', 0,
                    NOW() - make_interval(hours => $2),
                    NOW() - make_interval(hours => $2) + INTERVAL '24 hours',
                    NOW() - make_interval(hours => $2))"#,
        )
        .bind(media_id)
        .bind(hours_ago)
        .execute(&pool)
        .await
        .unwrap();
    }

    let mut config = test_config();
    config.tmdb_base_url = format!("http://{address}");
    let tmdb = TmdbService::new(&config);
    let summary = sync_tracked_release_schedules(
        &pool,
        &tmdb,
        ReleaseScheduleOptions {
            budget: 10,
            request_delay: std::time::Duration::ZERO,
        },
    )
    .await
    .unwrap();
    // Before waiting on the server: if nothing was selected it never gets a
    // request, and waiting would hang instead of failing.
    assert_eq!(summary.selected, 1);
    assert_eq!(summary.succeeded, 1);
    upstream.await.unwrap();

    // Refreshed now, and back on the tracked six-hour cadence.
    let (age, cadence) = sqlx::query_as::<_, (f64, f64)>(
        r#"SELECT EXTRACT(EPOCH FROM (NOW() - s.last_success_at))::float8,
                  EXTRACT(EPOCH FROM (s.next_attempt_at - s.last_attempt_at))::float8 / 3600
        FROM release_schedule_sync_state s JOIN media m ON m.id = s.media_id
        WHERE m.tmdb_id = 951001"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        age < 60.0,
        "951001 was not refreshed: last success {age}s ago"
    );
    assert_eq!(cadence.round() as i64, 6);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_shared_title_unfurls_with_its_poster() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    // 930001 is a film and, touched more recently, a series too: TMDB numbers
    // the two separately.
    sqlx::query(
        r#"INSERT INTO media (tmdb_id, media_type, title, overview, release_date, poster_path, metadata_level, last_accessed_at)
        VALUES (930001, 'movie', 'Poster Film', 'A film with a poster.', '1999-10-15', '/poster930001.jpg', 'detail', NOW() - INTERVAL '1 day'),
               (930001, 'tv', 'Same Id Series', 'A series.', '1966-06-06', '/series930001.jpg', 'detail', NOW()),
               (930002, 'movie', 'Posterless Film', NULL, NULL, NULL, 'detail', NOW())"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    let app = actix_test::init_service(build_rate_limited_app(pool.clone())).await;

    for (id, image) in [
        (930001, "https://image.tmdb.org/t/p/w780/poster930001.jpg"),
        (930002, "https://vazute.com/og-image.png"),
    ] {
        let response = actix_test::call_service(
            &app,
            actix_test::TestRequest::get()
                .uri(&format!("/unfurl/media/{id}"))
                .peer_addr(peer_addr())
                .to_request(),
        )
        .await;
        assert_eq!(response.status().as_u16(), 200);
        let body = String::from_utf8(actix_test::read_body(response).await.to_vec()).unwrap();
        assert!(
            body.contains(&format!(
                r#"<meta property="og:image" content="{image}" />"#
            )),
            "{id}: {body}"
        );
        assert!(body.contains(&format!(
            r#"<meta name="twitter:image" content="{image}" />"#
        )));
    }
    // The link's type decides which of the two the card describes.
    for (uri, title) in [
        ("/unfurl/media/930001?type=movie", "Poster Film (1999)"),
        ("/unfurl/media/930001", "Poster Film (1999)"),
        ("/unfurl/media/930001?type=tv", "Same Id Series (1966)"),
    ] {
        let response = actix_test::call_service(
            &app,
            actix_test::TestRequest::get()
                .uri(uri)
                .peer_addr(peer_addr())
                .to_request(),
        )
        .await;
        let body = String::from_utf8(actix_test::read_body(response).await.to_vec()).unwrap();
        assert!(
            body.contains(&format!(
                r#"<meta property="og:title" content="{title} — Văzute" />"#
            )),
            "{uri}: {body}"
        );
    }
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_shared_recap_unfurls_with_its_card_until_it_is_switched_off() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(build_rate_limited_app(pool.clone())).await;
    let user_id: Uuid = sqlx::query_scalar(
        "INSERT INTO users (username, email) VALUES ('unfurled', 'unfurled@mailbox.dev') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let film = insert_recap_title(&pool, 886001, "movie", "Unfurled Film", "en").await;
    insert_watches(&pool, user_id, film, "2023-05-07T20:00:00Z", 1).await;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO recap_shares (user_id, year, locale) VALUES ($1, 2023, 'ro') RETURNING id",
    )
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    macro_rules! card {
        () => {{
            let response = actix_test::call_service(
                &app,
                actix_test::TestRequest::get()
                    .uri(&format!("/unfurl/recap/{id}"))
                    .peer_addr(peer_addr())
                    .to_request(),
            )
            .await;
            assert_eq!(response.status(), 200);
            // A link somebody sent to friends is not for a search index.
            assert_eq!(response.headers().get("X-Robots-Tag").unwrap(), "noindex");
            String::from_utf8(actix_test::read_body(response).await.to_vec()).unwrap()
        }};
    }

    let shared = card!();
    assert!(
        shared.contains("Anul meu 2023 în filme și seriale"),
        "{shared}"
    );
    assert!(shared.contains(&format!(
        r#"content="https://vazute.com/api/recaps/{id}/preview.png""#
    )));
    assert!(!shared.contains("unfurled"), "the name was not asked for");

    sqlx::query("DELETE FROM recap_shares WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    let gone = card!();
    assert!(!gone.contains("2023"), "{gone}");
    assert!(!gone.contains("preview.png"));
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn public_title_pages_are_served_in_both_languages() {
    let pool = setup_pool().await;
    clean_db(&pool).await;

    let film: Uuid = sqlx::query_scalar(
        r#"INSERT INTO media (tmdb_id, media_type, title, original_title, overview, release_date,
                              genres, runtime_minutes, metadata_level, popularity)
        VALUES (910001, 'movie', 'Fight Club', 'Fight Club', 'An insomniac office worker.',
                '1999-10-15', '[{"id": 18, "name": "Drama"}]', 139, 'detail', 61.4)
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO media_localizations (media_id, language_code, title, overview) \
         VALUES ($1, 'ro', 'Clubul luptătorilor', 'Un funcționar cu insomnii.')",
    )
    .bind(film)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO media_release_dates (media_id, country_code, release_type, release_date) \
         VALUES ($1, 'RO', 3, '1999-11-26')",
    )
    .bind(film)
    .execute(&pool)
    .await
    .unwrap();

    let series: Uuid = sqlx::query_scalar(
        r#"INSERT INTO media (tmdb_id, media_type, title, overview, release_date, status,
                              metadata_level, popularity)
        VALUES (910002, 'tv', 'Northern Lights', 'A town in the north.', '2024-03-01',
                'Returning Series', 'detail', 12.0)
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let season: Uuid = sqlx::query_scalar(
        "INSERT INTO seasons (media_id, season_number, name, episode_count, air_date) \
         VALUES ($1, 2, 'Season 2', 8, CURRENT_DATE + 7) RETURNING id",
    )
    .bind(series)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO episodes (season_id, episode_number, name, air_date) \
         VALUES ($1, 1, 'Return', CURRENT_DATE + 7)",
    )
    .bind(season)
    .execute(&pool)
    .await
    .unwrap();

    // Another drama, less popular, for the related-titles links.
    sqlx::query(
        r#"INSERT INTO media (tmdb_id, media_type, title, release_date, genres, metadata_level, popularity)
        VALUES (910004, 'movie', 'Quiet Drama', '2001-01-01', '[{"id": 18, "name": "Drama"}]', 'detail', 3.0)"#,
    )
    .execute(&pool)
    .await
    .unwrap();

    // No inventory row behind it, which is how an adult title looks here. It
    // is a drama too, and must not be linked any more than it is served.
    sqlx::query(
        r#"INSERT INTO media (tmdb_id, media_type, title, genres, metadata_level)
        VALUES (910003, 'movie', 'Hidden', '[{"id": 18, "name": "Drama"}]', 'detail')"#,
    )
    .execute(&pool)
    .await
    .unwrap();

    // Availability from the cache, so nothing here reaches TMDB.
    sqlx::query(
        r#"INSERT INTO provider_response_cache
            (provider, cache_key, endpoint, payload, fetched_at, expires_at, stale_until)
        VALUES ('tmdb', $1, 'watch/providers', $2, NOW(), NOW() + INTERVAL '1 day', NOW() + INTERVAL '3 days')"#,
    )
    .bind(cinetrack::services::tmdb::TmdbService::provider_cache_key(
        "watch_providers",
        &["movie", "910001"],
    ))
    .bind(json!({"results": {"RO": {
        "link": "https://www.themoviedb.org/movie/910001/watch?locale=RO",
        "flatrate": [{"provider_id": 8, "provider_name": "Netflix", "logo_path": "/n.png", "display_priority": 1}]
    }}}))
    .execute(&pool)
    .await
    .unwrap();

    let mut config = test_config();
    // Refused at once: a page must render even when TMDB cannot be reached.
    config.tmdb_base_url = "http://127.0.0.1:9".to_string();
    let app = actix_test::init_service(create_app_with_config(pool.clone(), config)).await;

    // A macro, not a function: the app's response body is an opaque type a
    // function signature cannot name.
    macro_rules! get {
        ($app:expr, $path:expr) => {{
            let response = actix_test::call_service(
                $app,
                actix_test::TestRequest::get()
                    .uri($path)
                    .peer_addr(peer_addr())
                    .to_request(),
            )
            .await;
            let status = response.status().as_u16();
            let location = response
                .headers()
                .get(header::LOCATION)
                .map(|value| value.to_str().unwrap().to_string());
            let body = String::from_utf8(actix_test::read_body(response).await.to_vec()).unwrap();
            (status, location, body)
        }};
    }

    let (status, _, body) = get!(&app, "/ro/film/910001-clubul-luptatorilor");
    assert_eq!(status, 200);
    assert!(body.contains("<h1>Clubul luptătorilor (1999)</h1>"));
    assert!(body.contains("<p>Un funcționar cu insomnii.</p>"));
    assert!(body.contains("<span>Netflix</span>"));
    assert!(body.contains("<strong>La cinema:</strong> 26 noiembrie 1999"));
    assert!(body.contains(r#"hreflang="en" href="https://vazute.com/en/movie/910001-fight-club""#));
    assert!(body.contains(r#"href="/login?returnTo=%2Fmedia%2F910001%3Ftype%3Dmovie""#));

    let (status, _, body) = get!(&app, "/en/movie/910001-fight-club");
    assert_eq!(status, 200);
    assert!(body.contains("<h1>Fight Club (1999)</h1>"));
    assert!(body.contains(r#"<a href="/en/movie/910004-quiet-drama">Quiet Drama (2001)</a>"#));
    assert!(!body.contains("910003"));
    assert!(body.contains("<p>An insomniac office worker.</p>"));

    // A bare id, an old slug and the wrong language's slug all land on the
    // one address the page has.
    for (path, canonical) in [
        ("/ro/film/910001", "/ro/film/910001-clubul-luptatorilor"),
        (
            "/ro/film/910001-fight-club",
            "/ro/film/910001-clubul-luptatorilor",
        ),
        ("/en/movie/910001-old-name", "/en/movie/910001-fight-club"),
    ] {
        let (status, location, _) = get!(&app, path);
        assert_eq!(
            (status, location.as_deref()),
            (301, Some(canonical)),
            "{path}"
        );
    }

    let (status, _, body) = get!(&app, "/en/tv/910002-northern-lights");
    assert_eq!(status, 200);
    assert!(body.contains("TV series · 2024 · Returning series"));
    assert!(body.contains("<strong>Next episode:</strong> S02E01 — Return"));
    // TMDB unreachable and nothing cached: the page still renders.
    assert!(body.contains("Availability could not be checked right now"));

    for path in [
        "/en/movie/910003-hidden",
        "/ro/serial/910001-clubul-luptatorilor",
        "/en/movie/not-a-title",
        "/en/movie/424242",
    ] {
        let (status, _, body) = get!(&app, path);
        assert_eq!(status, 404, "{path}");
        assert!(body.contains(r#"content="noindex""#), "{path}");
    }

    // The sitemaps list exactly the titles that have a page.
    let (status, _, index) = get!(&app, "/sitemap.xml");
    assert_eq!(status, 200);
    assert!(index.contains("<loc>https://vazute.com/sitemap-pages.xml</loc>"));
    assert!(index.contains("<loc>https://vazute.com/sitemaps/titles-ro-1.xml</loc>"));
    assert!(index.contains("<loc>https://vazute.com/sitemaps/titles-en-1.xml</loc>"));
    let (status, _, titles) = get!(&app, "/sitemaps/titles-ro-1.xml");
    assert_eq!(status, 200);
    assert!(titles.contains("<loc>https://vazute.com/ro/film/910001-clubul-luptatorilor</loc>"));
    assert!(
        titles.contains(r#"hreflang="en" href="https://vazute.com/en/movie/910001-fight-club"/>"#)
    );
    assert!(titles.contains("<loc>https://vazute.com/ro/serial/910002-northern-lights</loc>"));
    assert!(!titles.contains("910003"));
    assert_eq!(get!(&app, "/sitemaps/titles-ro-2.xml").0, 404);
    assert_eq!(get!(&app, "/sitemaps/titles-de-1.xml").0, 404);

    let head = actix_test::call_service(
        &app,
        actix_test::TestRequest::default()
            .method(actix_web::http::Method::HEAD)
            .uri("/ro/film/910001-clubul-luptatorilor")
            .peer_addr(peer_addr())
            .to_request(),
    )
    .await;
    assert_eq!(head.status().as_u16(), 200);
}

/// Every successful sign-in used to send its own mail. One day of automated
/// testing produced seven identical ones to a single mailbox, which was most of
/// the sending domain's outbound volume and the reason the alert stopped being
/// read. It now fires for an unfamiliar device, and otherwise no more than once
/// a day, so a sustained intrusion still surfaces without burying itself.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_sign_in_alerts_skip_familiar_devices() {
    let pool = setup_pool().await;
    let user_id: Uuid = sqlx::query_scalar(
        "INSERT INTO users (username, email, password_hash, email_verified)
         VALUES ('signin_alerts', 'signin-alerts@example.com', 'unused', TRUE)
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();

    let worth = |agent: &'static str| {
        let pool = pool.clone();
        async move {
            cinetrack::services::security_activity::is_sign_in_worth_reporting(
                &pool,
                user_id,
                Some(agent),
            )
            .await
            .unwrap()
        }
    };
    let record = |agent: &'static str, ago_hours: i64| {
        let pool = pool.clone();
        async move {
            sqlx::query(
                "INSERT INTO security_activity (user_id, event_type, user_agent, created_at)
                 VALUES ($1, 'login_succeeded', $2, NOW() - make_interval(hours => $3::int))",
            )
            .bind(user_id)
            .bind(agent)
            .bind(ago_hours as i32)
            .execute(&pool)
            .await
            .unwrap();
        }
    };

    // The first sign-in an account ever makes is always worth reporting.
    record("okhttp/4.9.2", 0).await;
    assert!(worth("okhttp/4.9.2").await);

    // A second sign-in from the same device, minutes later, is not.
    record("okhttp/4.9.2", 0).await;
    assert!(!worth("okhttp/4.9.2").await);

    // A device never seen before always is, however recently the account was
    // used — that is the case the alert exists for.
    record("Mozilla/5.0 (unfamiliar)", 0).await;
    assert!(worth("Mozilla/5.0 (unfamiliar)").await);

    // A familiar device goes quiet, but not silent: once the quiet period has
    // passed with no other sign-in, the next one is reported again.
    sqlx::query("DELETE FROM security_activity WHERE user_id = $1")
        .bind(user_id)
        .execute(&pool)
        .await
        .unwrap();
    record("okhttp/4.9.2", 48).await;
    record("okhttp/4.9.2", 0).await;
    assert!(worth("okhttp/4.9.2").await);

    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(user_id)
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
}

/// Replacing keys costs a password; creating them the first time does not.
///
/// The second publication overwrites the identity *and* both wrapped copies of
/// the private key — the password copy and the recovery copy — after which no
/// one, the owner included, can read a message encrypted to the old key. A
/// stolen access token is valid for fifteen minutes and should not be enough.
///
/// The first publication overwrites nothing, so it stays free: asking for a
/// password during onboarding would buy exactly nothing, and `EncryptionGate`
/// shows the setup form only when no keys exist.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn replacing_encryption_keys_needs_the_account_password() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, _) = register_user(&app, "keyswap", "keyswap@mailbox.dev", "Pass1234").await;

    // First publication: nothing to destroy, nothing to prove.
    let req = actix_test::TestRequest::put()
        .uri("/api/encryption/keys")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(publish_keys_body(&"1".repeat(64)))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    // The attack: a live token, no password, and a new identity.
    let req = actix_test::TestRequest::put()
        .uri("/api/encryption/keys")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(publish_keys_body(&"2".repeat(64)))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 400);

    // Refused, and refused *before* anything changed: the directory still holds
    // the original fingerprint. A check that rejected the request after writing
    // would be no protection at all.
    let req = actix_test::TestRequest::get()
        .uri("/api/encryption/keys")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let status: Value = actix_test::call_and_read_body_json(&app, req).await;
    assert_eq!(status["key_fingerprint"], "1".repeat(64));
    assert_eq!(status["generation"], 1);

    // A wrong password is refused too, so the check is the password and not the
    // mere presence of the field.
    let mut body = publish_keys_body(&"3".repeat(64));
    body["current_password"] = json!("WrongPass1");
    let req = actix_test::TestRequest::put()
        .uri("/api/encryption/keys")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(body)
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 401);

    // With the password, the owner can still replace their own keys.
    let mut body = publish_keys_body(&"4".repeat(64));
    body["current_password"] = json!("Pass1234");
    let req = actix_test::TestRequest::put()
        .uri("/api/encryption/keys")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(body)
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    let req = actix_test::TestRequest::get()
        .uri("/api/encryption/keys")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let status: Value = actix_test::call_and_read_body_json(&app, req).await;
    assert_eq!(status["key_fingerprint"], "4".repeat(64));
    assert_eq!(status["generation"], 2);
}

/// The watchlist is part of the taste profile, not just a to-do list.
///
/// It used to be discarded: preferences were learned only from favourites,
/// ratings and `completed`/`watching`. On this deployment `plan_to_watch` is
/// about thirty per cent of everything members track, and it is the most direct
/// statement of intent available — finishing something says it held attention,
/// adding it says they chose it. Weighted above `completed` and below
/// `is_favorite` for exactly that reason.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn discovery_learns_from_the_watchlist() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "watchlistuser", "watchlist@mailbox.dev", "Pass1234").await;

    sqlx::query(
        r#"INSERT INTO media
            (tmdb_id, media_type, title, genres, poster_path, metadata_level,
             tmdb_vote_average)
        VALUES
            (671001, 'movie', 'Planned Documentary',
             '[{"id": 99, "name": "Documentary"}]'::jsonb,
             '/planned.jpg', 'detail', 7.5),
            (671002, 'movie', 'Another Documentary',
             '[{"id": 99, "name": "Documentary"}]'::jsonb,
             '/doc.jpg', 'detail', 7.4),
            (671003, 'movie', 'Unrelated Western',
             '[{"id": 37, "name": "Western"}]'::jsonb,
             '/western.jpg', 'detail', 9.5)"#,
    )
    .execute(&pool)
    .await
    .unwrap();

    sqlx::query(
        r#"INSERT INTO catalog_external_ids (tmdb_id, media_type, popularity, adult, video)
        VALUES (671001, 'movie', 10, FALSE, FALSE),
               (671002, 'movie', 20, FALSE, FALSE),
               (671003, 'movie', 900, FALSE, FALSE)"#,
    )
    .execute(&pool)
    .await
    .unwrap();

    // The only thing this member has ever done is put a documentary on their
    // watchlist. Nothing completed, nothing rated, nothing favourited.
    sqlx::query(
        r#"INSERT INTO user_media (user_id, media_id, status)
        SELECT $1::uuid, id, 'plan_to_watch' FROM media WHERE tmdb_id = 671001"#,
    )
    .bind(user_id)
    .execute(&pool)
    .await
    .unwrap();

    let req = actix_test::TestRequest::get()
        .uri("/api/media/discovery?language=en")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let body: Value = actix_test::call_and_read_body_json(&app, req).await;

    // Before this change the member looked like a blank profile, and the
    // western won on popularity alone — it is forty-five times more popular.
    assert_eq!(body["personalized"], true);
    assert_eq!(body["recommendation_basis"], json!(["Documentary"]));

    let first = body["recommendations"][0]["id"].as_i64().unwrap();
    assert_eq!(
        first, 671002,
        "the watchlist genre should outrank a far more popular title outside it"
    );
}

/// Matching a member's genres should beat being about everything.
///
/// Affinity was a plain sum of matched preference weights, so a candidate
/// carrying seven genres could collect seven of them while a focused one
/// collected a single weight — and won on breadth rather than fit. Candidates
/// here carry between zero and seven genres and average 2.2. The score is now
/// divided by the square root of the candidate's genre count, which still
/// rewards matching several of a member's genres without handing the win to
/// whatever is tagged most broadly.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn discovery_prefers_a_close_match_over_a_broad_one() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "breadthuser", "breadth@mailbox.dev", "Pass1234").await;

    sqlx::query(
        r#"INSERT INTO media
            (tmdb_id, media_type, title, genres, poster_path, metadata_level,
             tmdb_vote_average)
        VALUES
            (672001, 'movie', 'Seed Horror',
             '[{"id": 27, "name": "Horror"}]'::jsonb,
             '/seed.jpg', 'detail', 8.0),
            (672002, 'movie', 'Focused Horror',
             '[{"id": 27, "name": "Horror"}]'::jsonb,
             '/focused.jpg', 'detail', 7.0),
            (672003, 'movie', 'Everything Bagel',
             '[{"id": 27, "name": "Horror"}, {"id": 35, "name": "Comedy"},
               {"id": 18, "name": "Drama"}, {"id": 28, "name": "Action"},
               {"id": 12, "name": "Adventure"}, {"id": 878, "name": "Science Fiction"},
               {"id": 53, "name": "Thriller"}]'::jsonb,
             '/bagel.jpg', 'detail', 7.0),
            (672004, 'movie', 'Seed Comedy',
             '[{"id": 35, "name": "Comedy"}]'::jsonb,
             '/seedcomedy.jpg', 'detail', 6.0)"#,
    )
    .execute(&pool)
    .await
    .unwrap();

    sqlx::query(
        r#"INSERT INTO catalog_external_ids (tmdb_id, media_type, popularity, adult, video)
        VALUES (672001, 'movie', 5, FALSE, FALSE),
               (672002, 'movie', 10, FALSE, FALSE),
               (672003, 'movie', 10, FALSE, FALSE),
               (672004, 'movie', 5, FALSE, FALSE)"#,
    )
    .execute(&pool)
    .await
    .unwrap();

    // Two preferences, weighted differently: Horror from a favourite, Comedy
    // from something merely completed. This matters — with a single preference
    // both candidates score identically under either formula and the winner is
    // decided by the id tiebreak, which would let this test pass against the
    // very code it exists to catch.
    //
    // Now the broad candidate matches *both* genres, so its unnormalised sum is
    // the larger one and the old ranking picked it. Divided by the root of its
    // seven genres it falls behind the title that is only about the genre this
    // member actually favourited.
    sqlx::query(
        r#"INSERT INTO user_media (user_id, media_id, status, is_favorite)
        SELECT $1::uuid, id, 'completed', TRUE FROM media WHERE tmdb_id = 672001"#,
    )
    .bind(&user_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO user_media (user_id, media_id, status, is_favorite)
        SELECT $1::uuid, id, 'completed', FALSE FROM media WHERE tmdb_id = 672004"#,
    )
    .bind(user_id)
    .execute(&pool)
    .await
    .unwrap();

    let req = actix_test::TestRequest::get()
        .uri("/api/media/discovery?language=en")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let body: Value = actix_test::call_and_read_body_json(&app, req).await;

    let first = body["recommendations"][0]["id"].as_i64().unwrap();
    assert_eq!(
        first, 672002,
        "a title about the member's one genre should beat one tagged with seven"
    );
}

/// "Not interested" has to do both things: hide the title and stop favouring
/// its genres.
///
/// Hiding alone is not enough — a dismissed title carries the member's genres,
/// so the next candidate down is more of the same and the row barely changes.
/// Weighting alone is not enough either, because a strong genre match brings
/// the same title straight back to the top.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn dismissing_a_recommendation_hides_it_and_cools_its_genre() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "dismissuser", "dismiss@mailbox.dev", "Pass1234").await;

    sqlx::query(
        r#"INSERT INTO media
            (tmdb_id, media_type, title, genres, poster_path, metadata_level,
             tmdb_vote_average)
        VALUES
            (674001, 'movie', 'Seed Horror',
             '[{"id": 27, "name": "Horror"}]'::jsonb, '/seed.jpg', 'detail', 8.0),
            (674002, 'movie', 'Horror One',
             '[{"id": 27, "name": "Horror"}]'::jsonb, '/h1.jpg', 'detail', 7.5),
            (674003, 'movie', 'Horror Two',
             '[{"id": 27, "name": "Horror"}]'::jsonb, '/h2.jpg', 'detail', 7.4)"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO catalog_external_ids (tmdb_id, media_type, popularity, adult, video)
        VALUES (674001, 'movie', 5, FALSE, FALSE),
               (674002, 'movie', 50, FALSE, FALSE),
               (674003, 'movie', 40, FALSE, FALSE)"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO user_media (user_id, media_id, status, is_favorite)
        SELECT $1::uuid, id, 'completed', TRUE FROM media WHERE tmdb_id = 674001"#,
    )
    .bind(&user_id)
    .execute(&pool)
    .await
    .unwrap();

    let basis = |body: &Value| body["recommendation_basis"].clone();
    let ids = |body: &Value| {
        body["recommendations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_i64().unwrap())
            .collect::<Vec<_>>()
    };

    let req = actix_test::TestRequest::get()
        .uri("/api/media/discovery?language=en")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let before: Value = actix_test::call_and_read_body_json(&app, req).await;
    assert_eq!(basis(&before), json!(["Horror"]));
    assert!(
        ids(&before).contains(&674002),
        "the top horror should be there"
    );

    let req = actix_test::TestRequest::post()
        .uri("/api/media/discovery/dismiss/movie/674002")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 204);

    // Dismissing again is not an error: the card can still be on screen when
    // the list refreshes.
    let req = actix_test::TestRequest::post()
        .uri("/api/media/discovery/dismiss/movie/674002")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 204);

    let req = actix_test::TestRequest::get()
        .uri("/api/media/discovery?language=en")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let after: Value = actix_test::call_and_read_body_json(&app, req).await;

    assert!(
        !ids(&after).contains(&674002),
        "a dismissed title must not come back"
    );
    // One favourite is +4 and one dismissal is -2, so Horror survives as a
    // preference here — quieter, not erased. That asymmetry is the point.
    assert_eq!(basis(&after), json!(["Horror"]));

    // A title the catalogue does not hold is refused rather than silently
    // recorded, so a typo cannot look like it worked.
    let req = actix_test::TestRequest::post()
        .uri("/api/media/discovery/dismiss/movie/999999")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 404);
}

/// "What do I watch tonight?" suggests what the member could put on now, out of
/// their own list, and nothing else.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn what_was_seen_before_has_no_day() {
    use actix_web::http::Method;

    let episodes: Vec<_> = (1..=3)
        .map(|number| {
            json!({"id": 700 + number, "episode_number": number, "name": format!("E{number}"),
                   "air_date": if number == 3 { "2099-01-01" } else { "2015-01-01" }, "runtime": 50})
        })
        .collect();
    let (url, server) = spawn_tmdb(vec![(
        "/tv/692002/season/1",
        json!({"id": 1, "season_number": 1, "episodes": episodes}),
    )])
    .await;
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let mut config = test_config();
    config.tmdb_base_url = url;
    let app = actix_test::init_service(create_app_with_config(pool.clone(), config.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "seenbefore", "seenbefore@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();
    sqlx::query(
        "INSERT INTO media (tmdb_id, media_type, title, release_date, runtime_minutes, status,
                            metadata_level, tmdb_cached_at)
         VALUES (692001, 'movie', 'Old Film', '2010-01-01', 120, 'Released', 'detail', NOW()),
                (692002, 'tv', 'Old Series', '2015-01-01', NULL, 'Returning Series', 'detail', NOW())",
    )
    .execute(&pool)
    .await
    .unwrap();
    // Its episodes were never fetched: nobody opened the season yet.
    sqlx::query(
        "INSERT INTO seasons (media_id, season_number, episode_count)
         SELECT id, 1, 3 FROM media WHERE tmdb_id = 692002",
    )
    .execute(&pool)
    .await
    .unwrap();

    let call = |method: Method, path: String, body: Option<Value>| {
        let request = actix_test::TestRequest::default()
            .method(method)
            .uri(&path)
            .insert_header(("Authorization", format!("Bearer {token}")))
            .peer_addr(peer_addr());
        match body {
            Some(body) => request.set_json(body),
            None => request,
        }
        .to_request()
    };
    let seen = |tmdb_id: i32, media_type: &str| {
        json!({"tmdb_id": tmdb_id, "media_type": media_type, "status": "completed",
               "seen_before": true})
    };

    let request = json!({"tmdb_id": 692001, "media_type": "movie", "status": "plan_to_watch",
                         "seen_before": true});
    let response = actix_test::call_service(
        &app,
        call(Method::POST, "/api/tracking".into(), Some(request)),
    )
    .await;
    assert_eq!(response.status(), 400, "only what is finished was seen");

    let film: Value = actix_test::call_and_read_body_json(
        &app,
        call(
            Method::POST,
            "/api/tracking".into(),
            Some(seen(692001, "movie")),
        ),
    )
    .await;
    assert_eq!(film["status"], "completed");
    assert_eq!(film["completed_at"], Value::Null);
    let series: Value = actix_test::call_and_read_body_json(
        &app,
        call(
            Method::POST,
            "/api/tracking".into(),
            Some(seen(692002, "tv")),
        ),
    )
    .await;

    // Rating it later is not finishing it today.
    let film_path = format!("/api/tracking/{}", film["id"].as_str().unwrap());
    let rated: Value = actix_test::call_and_read_body_json(
        &app,
        call(Method::PATCH, film_path.clone(), Some(json!({"rating": 9}))),
    )
    .await;
    assert_eq!(rated["rating"], 9);
    assert_eq!(rated["completed_at"], Value::Null);
    assert_eq!(rated["started_at"], Value::Null);

    // The series is filled in behind the answer; two aired episodes of three.
    let episodes_seen = || async {
        sqlx::query_as::<_, (i64, i64)>(
            "SELECT COUNT(*) FILTER (WHERE episode_id IS NOT NULL),
                    COUNT(*) FILTER (WHERE episode_id IS NULL)
             FROM watch_history history JOIN media ON media.id = history.media_id
             WHERE history.user_id = $1 AND media.media_type = 'tv' AND NOT date_known",
        )
        .bind(user_id)
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    for _ in 0..50 {
        if episodes_seen().await == (2, 0) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(episodes_seen().await, (2, 0));

    let year = chrono::Datelike::year(&chrono::Utc::now());
    let get = |path: String| call(Method::GET, path, None);
    let stats: Value = actix_test::call_and_read_body_json(&app, get("/api/stats/me".into())).await;
    assert_eq!(stats["total_movies"], 1);
    assert_eq!(stats["total_shows"], 1);
    assert_eq!(stats["current_streak"], 0, "nothing was watched today");
    for path in [
        format!("/api/stats/me/heatmap?year={year}"),
        "/api/stats/me/monthly".to_string(),
        "/api/history".to_string(),
        "/api/users/me/feed".to_string(),
    ] {
        let body: Value = actix_test::call_and_read_body_json(&app, get(path.clone())).await;
        assert_eq!(body, json!([]), "{path} is about days");
    }
    let up_next: Value =
        actix_test::call_and_read_body_json(&app, get("/api/calendar/up-next".into())).await;
    assert_eq!(up_next["items"], json!([]), "it was seen to the end");
    assert_eq!(up_next["awaiting_catalog"], json!([]));

    // The wrong poster: taken back with everything it said.
    for entry in [&film, &series] {
        let path = format!(
            "/api/tracking/{}?forget=true",
            entry["id"].as_str().unwrap()
        );
        let response = actix_test::call_service(&app, call(Method::DELETE, path, None)).await;
        assert_eq!(response.status(), 200);
    }
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM watch_history WHERE user_id = $1")
        .bind(user_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
    server.abort();
}

/// TMDB can be down when a series is marked as seen. Up next must not offer its
/// first episode meanwhile, and the hourly job must finish it.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_seen_series_waits_for_its_episodes_without_being_offered() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "seenlater", "seenlater@mailbox.dev", "Pass1234").await;
    let media_id: Uuid = sqlx::query_scalar(
        "INSERT INTO media (tmdb_id, media_type, title, release_date, metadata_level)
         VALUES (692003, 'tv', 'Waiting Series', '2015-01-01', 'detail') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "WITH season AS (
             INSERT INTO seasons (media_id, season_number, episode_count)
             VALUES ($1, 1, 1), ($1, 2, 1) RETURNING id, season_number
         )
         INSERT INTO episodes (season_id, episode_number, name, air_date)
         SELECT id, 1, 'Pilot', '2015-01-01' FROM season WHERE season_number = 1",
    )
    .bind(media_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO user_media (user_id, media_id, status) VALUES ($1::uuid, $2, 'completed')",
    )
    .bind(&user_id)
    .bind(media_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO watch_history (user_id, media_id, date_known) VALUES ($1::uuid, $2, FALSE)",
    )
    .bind(&user_id)
    .bind(media_id)
    .execute(&pool)
    .await
    .unwrap();

    let up_next = || {
        actix_test::TestRequest::get()
            .uri("/api/calendar/up-next")
            .insert_header(("Authorization", format!("Bearer {token}")))
            .peer_addr(peer_addr())
            .to_request()
    };
    let body: Value = actix_test::call_and_read_body_json(&app, up_next()).await;
    assert_eq!(body["items"], json!([]));
    assert_eq!(body["awaiting_catalog"], json!([]));

    let fill = |answers: Vec<(&'static str, Value)>| {
        let pool = pool.clone();
        async move {
            let (url, server) = spawn_tmdb(answers).await;
            let mut config = test_config();
            config.tmdb_base_url = url;
            let outcome = cinetrack::services::seen::fill_in_pending(
                &pool,
                &cinetrack::services::tmdb::TmdbService::new(&config),
                10,
            )
            .await
            .unwrap();
            server.abort();
            outcome
        }
    };
    let season = json!({"id": 2, "season_number": 2, "episodes": [
        {"id": 802, "episode_number": 1, "name": "Return", "air_date": "2016-01-01"}
    ]});
    assert_eq!(fill(vec![("/tv/692003/season/2", season)]).await, (1, 0));
    assert_eq!(fill(vec![]).await, (0, 0), "nothing is left to fill in");
    let (dated, undated): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*) FILTER (WHERE date_known),
                COUNT(*) FILTER (WHERE NOT date_known AND episode_id IS NOT NULL)
         FROM watch_history WHERE user_id = $1::uuid",
    )
    .bind(&user_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((dated, undated), (0, 2));
    let body: Value = actix_test::call_and_read_body_json(&app, up_next()).await;
    assert_eq!(body["items"], json!([]));
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn what_is_left_alone_is_asked_about_once() {
    use actix_web::http::Method;

    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "quietuser", "quiet@mailbox.dev", "Pass1234").await;
    let (other_token, _, _) =
        register_user(&app, "quietother", "quietother@mailbox.dev", "Pass1234").await;
    sqlx::query(
        r#"INSERT INTO media (tmdb_id, media_type, title, release_date, metadata_level)
        SELECT id, kind, title, CURRENT_DATE - 900, 'detail'
        FROM (VALUES
            (693001, 'tv', 'Left Alone'),
            (693002, 'tv', 'Watched Last Week'),
            (693003, 'tv', 'Up To Date'),
            (693004, 'tv', 'Back With A New Season'),
            (693005, 'movie', 'Half A Film'),
            (693006, 'tv', 'Left Alone Longer')
        ) AS fixture (id, kind, title)"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    // Two episodes each, the second aired when `next_days` says.
    sqlx::query(
        r#"WITH season AS (
            INSERT INTO seasons (media_id, season_number, episode_count)
            SELECT id, 1, 2 FROM media WHERE media_type = 'tv'
            RETURNING id, media_id
        )
        INSERT INTO episodes (season_id, episode_number, name, air_date)
        SELECT season.id, number, 'Episode',
               CURRENT_DATE - CASE WHEN number = 2 AND media.tmdb_id = 693004 THEN 5 ELSE 800 END
        FROM season
        JOIN media ON media.id = season.media_id
        CROSS JOIN generate_series(1, 2) number"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO user_media (user_id, media_id, status, created_at)
        SELECT $1::uuid, id, 'watching', NOW() - INTERVAL '500 days' FROM media"#,
    )
    .bind(&user_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO watch_history (user_id, media_id, episode_id, watched_at)
        SELECT $1::uuid, media.id, episodes.id, NOW() - make_interval(days =>
            CASE media.tmdb_id WHEN 693002 THEN 7 WHEN 693006 THEN 400 ELSE 90 END)
        FROM media
        JOIN seasons ON seasons.media_id = media.id
        JOIN episodes ON episodes.season_id = seasons.id
        WHERE episodes.episode_number = 1 OR media.tmdb_id = 693003"#,
    )
    .bind(&user_id)
    .execute(&pool)
    .await
    .unwrap();

    let call = |token: &str, method: Method, path: String, body: Option<Value>| {
        let request = actix_test::TestRequest::default()
            .method(method)
            .uri(&path)
            .insert_header(("Authorization", format!("Bearer {token}")))
            .peer_addr(peer_addr());
        match body {
            Some(body) => request.set_json(body),
            None => request,
        }
        .to_request()
    };
    let quiet = || call(&token, Method::GET, "/api/tracking/quiet".into(), None);
    let titles = |body: &Value| -> Vec<String> {
        body["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["title"].as_str().unwrap().to_string())
            .collect()
    };

    let body: Value = actix_test::call_and_read_body_json(&app, quiet()).await;
    // The film was never watched, so it counts from the day it was added.
    assert_eq!(
        titles(&body),
        ["Half A Film", "Left Alone Longer", "Left Alone"]
    );
    assert_eq!(body["total"], 3);
    assert_eq!(body["items"][1]["season_number"], 1);
    assert_eq!(body["items"][1]["episode_number"], 2);
    let id = |index: usize| body["items"][index]["id"].as_str().unwrap().to_string();

    let keep = format!("/api/tracking/{}/keep", id(2));
    let response =
        actix_test::call_service(&app, call(&other_token, Method::PUT, keep.clone(), None)).await;
    assert_eq!(response.status(), 404, "somebody else's entry");
    let response =
        actix_test::call_service(&app, call(&token, Method::PUT, keep.clone(), None)).await;
    assert_eq!(response.status(), 204);
    let paused = json!({"status": "on_hold"});
    let path = format!("/api/tracking/{}", id(1));
    let response =
        actix_test::call_service(&app, call(&token, Method::PATCH, path, Some(paused))).await;
    assert_eq!(response.status(), 200);

    let after: Value = actix_test::call_and_read_body_json(&app, quiet()).await;
    assert_eq!(titles(&after), ["Half A Film"]);

    // Paused leaves the queue, unless one of its episodes is asked for.
    let up_next = || call(&token, Method::GET, "/api/calendar/up-next".into(), None);
    let queue: Value = actix_test::call_and_read_body_json(&app, up_next()).await;
    assert!(!titles(&queue).contains(&"Left Alone Longer".to_string()));
    assert!(titles(&queue).contains(&"Left Alone".to_string()));
    sqlx::query(
        "INSERT INTO episode_plans (user_id, episode_id)
         SELECT $1::uuid, episodes.id
         FROM episodes JOIN seasons ON seasons.id = episodes.season_id
         JOIN media ON media.id = seasons.media_id
         WHERE media.tmdb_id = 693006 AND episodes.episode_number = 2",
    )
    .bind(&user_id)
    .execute(&pool)
    .await
    .unwrap();
    let queue: Value = actix_test::call_and_read_body_json(&app, up_next()).await;
    assert_eq!(titles(&queue)[0], "Left Alone Longer");

    let response = actix_test::call_service(&app, call(&token, Method::DELETE, keep, None)).await;
    assert_eq!(response.status(), 204);
    let undone: Value = actix_test::call_and_read_body_json(&app, quiet()).await;
    assert_eq!(titles(&undone), ["Half A Film", "Left Alone"]);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn the_wall_mixes_what_everybody_knows_and_leaves_out_the_library() {
    let title = |id: i32, name: &str| json!({"id": id, "title": name, "poster_path": "/p.jpg"});
    let page = |results: Vec<Value>| json!({"page": 1, "total_pages": 1, "total_results": results.len(), "results": results});
    let mut unillustrated = title(5, "No Poster");
    unillustrated["poster_path"] = Value::Null;
    let (url, server) = spawn_tmdb(vec![
        (
            "/discover/movie",
            page(vec![
                title(1, "Film One"),
                title(2, "Film Two"),
                unillustrated,
            ]),
        ),
        // The same number as a film is a different title.
        (
            "/discover/tv",
            page(vec![title(1, "Series One"), title(3, "Series Two")]),
        ),
    ])
    .await;
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let mut config = test_config();
    config.tmdb_base_url = url;
    let app = actix_test::init_service(create_app_with_config(pool.clone(), config.clone())).await;
    let (token, _, user_id) = register_user(&app, "walluser", "wall@mailbox.dev", "Pass1234").await;
    let wall = || {
        actix_test::TestRequest::get()
            .uri("/api/media/well-known?language=ro-RO")
            .insert_header(("Authorization", format!("Bearer {token}")))
            .peer_addr(peer_addr())
            .to_request()
    };
    let names = |body: &Value| -> Vec<String> {
        body.as_array()
            .unwrap()
            .iter()
            .map(|title| title["title"].as_str().unwrap().to_string())
            .collect()
    };
    let body: Value = actix_test::call_and_read_body_json(&app, wall()).await;
    assert_eq!(
        names(&body),
        ["Film One", "Series One", "Film Two", "Series Two"]
    );
    assert_eq!(body[1]["media_type"], "tv");
    server.abort();

    sqlx::query(
        "WITH film AS (
             INSERT INTO media (tmdb_id, media_type, title) VALUES (1, 'movie', 'Film One')
             RETURNING id
         )
         INSERT INTO user_media (user_id, media_id, status)
         SELECT $1::uuid, id, 'completed' FROM film",
    )
    .bind(&user_id)
    .execute(&pool)
    .await
    .unwrap();
    // From the cache now: TMDB is gone.
    let body: Value = actix_test::call_and_read_body_json(&app, wall()).await;
    assert_eq!(names(&body), ["Series One", "Film Two", "Series Two"]);
}

/// Sends files to the importer and waits for the job to end.
async fn import_files(
    app: &impl actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse<impl actix_web::body::MessageBody>,
        Error = actix_web::Error,
    >,
    token: &str,
    files: &[(&str, Vec<u8>)],
) -> (u16, Value) {
    let boundary = "cinetrack-import-boundary";
    let mut payload = Vec::new();
    for (name, bytes) in files {
        payload.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; \
                 filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
            )
            .as_bytes(),
        );
        payload.extend_from_slice(bytes);
        payload.extend_from_slice(b"\r\n");
    }
    payload.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    let request = actix_test::TestRequest::post()
        .uri("/api/import/file")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .insert_header((
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        ))
        .peer_addr(peer_addr())
        .set_payload(payload)
        .to_request();
    let response = actix_test::call_service(app, request).await;
    let status = response.status().as_u16();
    let body: Value = actix_test::read_body_json(response).await;
    if status != 202 {
        return (status, body);
    }
    for _ in 0..100 {
        let request = actix_test::TestRequest::get()
            .uri(&format!(
                "/api/import/jobs/{}",
                body["job_id"].as_str().unwrap()
            ))
            .insert_header(("Authorization", format!("Bearer {token}")))
            .peer_addr(peer_addr())
            .to_request();
        let job: Value = actix_test::call_and_read_body_json(app, request).await;
        if job["status"] == "completed" || job["status"] == "failed" {
            return (status, job);
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("the import did not finish");
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn tonight_for_two_needs_both_of_them_and_shows_nothing_of_the_other_list() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "togetherme", "togetherme@mailbox.dev", "Pass1234").await;
    let (friend_token, _, friend_id) = register_user(
        &app,
        "togetherfriend",
        "togetherfriend@mailbox.dev",
        "Pass1234",
    )
    .await;
    cached_media(
        &pool,
        &[
            (697001, "movie", "On Both Lists"),
            (697002, "movie", "Only On Mine"),
            (697003, "movie", "Only On Theirs"),
            (697004, "movie", "Mine, Seen By Them"),
        ],
    )
    .await;
    for (user, titles) in [
        (&user_id, [697001, 697002, 697004]),
        (&friend_id, [697001, 697003, 697004]),
    ] {
        sqlx::query(
            "INSERT INTO user_media (user_id, media_id, status)
             SELECT $1::uuid, id,
                    CASE WHEN tmdb_id = 697004 AND $3 THEN 'completed' ELSE 'plan_to_watch' END
             FROM media WHERE tmdb_id = ANY($2)",
        )
        .bind(user)
        .bind(titles.as_slice())
        .bind(user == &friend_id)
        .execute(&pool)
        .await
        .unwrap();
    }
    let get = |token: &str, query: &str| {
        actix_test::TestRequest::get()
            .uri(&format!("/api/media/tonight{query}"))
            .insert_header(("Authorization", format!("Bearer {token}")))
            .peer_addr(peer_addr())
            .to_request()
    };
    let follow = |follower: &str, following: &str, status: &str| {
        sqlx::query(
            "INSERT INTO follows (follower_id, following_id, status)
             VALUES ($1::uuid, $2::uuid, $3)
             ON CONFLICT (follower_id, following_id) DO UPDATE SET status = EXCLUDED.status",
        )
        .bind(follower.to_string())
        .bind(following.to_string())
        .bind(status.to_string())
        .execute(&pool)
    };

    // Strangers, a follow nobody asked about, a request not answered yet: all
    // the same answer as for a name that does not exist.
    for step in 0..3 {
        match step {
            1 => drop(follow(&user_id, &friend_id, "accepted").await.unwrap()),
            2 => drop(follow(&friend_id, &user_id, "pending").await.unwrap()),
            _ => {}
        }
        let response = actix_test::call_service(&app, get(&token, "?with=togetherfriend")).await;
        assert_eq!(response.status(), 404, "step {step}");
        let body: Value = actix_test::call_and_read_body_json(&app, get(&token, "")).await;
        assert_eq!(body["friends"], json!([]), "step {step}");
    }
    let response = actix_test::call_service(&app, get(&token, "?with=nobodyatall")).await;
    assert_eq!(response.status(), 404);

    follow(&friend_id, &user_id, "accepted").await.unwrap();
    let body: Value = actix_test::call_and_read_body_json(&app, get(&token, "")).await;
    assert_eq!(body["friends"], json!(["togetherfriend"]));
    assert_eq!(
        body["picks"].as_array().unwrap().len(),
        3,
        "still only mine"
    );

    let picks = |body: &Value| {
        body["picks"]
            .as_array()
            .unwrap_or_else(|| panic!("body was {body}"))
            .iter()
            .map(|pick| {
                (
                    pick["tmdb_id"].as_i64().unwrap(),
                    pick["reason"]["kind"].as_str().unwrap().to_string(),
                )
            })
            .collect::<Vec<_>>()
    };
    let body: Value =
        actix_test::call_and_read_body_json(&app, get(&token, "?with=TogetherFriend")).await;
    assert_eq!(
        picks(&body),
        [
            (697001, "on_both".to_string()),
            (697002, "new_to_friend".to_string())
        ]
    );
    let body: Value =
        actix_test::call_and_read_body_json(&app, get(&friend_token, "?with=togetherme")).await;
    assert_eq!(
        picks(&body),
        [
            (697001, "on_both".to_string()),
            (697003, "new_to_friend".to_string())
        ]
    );

    // A block ends it from either side.
    sqlx::query("INSERT INTO user_blocks (blocker_id, blocked_id) VALUES ($1::uuid, $2::uuid)")
        .bind(&friend_id)
        .bind(&user_id)
        .execute(&pool)
        .await
        .unwrap();
    for (token, name) in [(&token, "togetherfriend"), (&friend_token, "togetherme")] {
        let response = actix_test::call_service(&app, get(token, &format!("?with={name}"))).await;
        assert_eq!(response.status(), 404);
    }
}

/// Titles TMDB does not have to be asked about again.
async fn cached_media(pool: &PgPool, titles: &[(i32, &str, &str)]) {
    for (tmdb_id, media_type, title) in titles {
        sqlx::query(
            "INSERT INTO media (tmdb_id, media_type, title, release_date, status,
                                metadata_level, tmdb_cached_at)
             VALUES ($1, $2, $3, '2010-01-01', 'Ended', 'detail', NOW())",
        )
        .bind(tmdb_id)
        .bind(media_type)
        .bind(title)
        .execute(pool)
        .await
        .unwrap();
    }
}

#[derive(Debug, PartialEq, sqlx::FromRow)]
struct LibraryRow {
    title: String,
    status: String,
    rating: Option<i16>,
    is_favorite: bool,
    dated: i64,
    undated: i64,
}

async fn library_of(pool: &PgPool, user_id: &str) -> Vec<LibraryRow> {
    sqlx::query_as(
        "SELECT media.title, tracked.status, tracked.rating, tracked.is_favorite,
                COUNT(history.id) FILTER (WHERE history.date_known) AS dated,
                COUNT(history.id) FILTER (WHERE NOT history.date_known) AS undated
         FROM user_media tracked
         JOIN media ON media.id = tracked.media_id
         LEFT JOIN watch_history history
           ON history.user_id = tracked.user_id AND history.media_id = tracked.media_id
         WHERE tracked.user_id = $1::uuid
         GROUP BY media.title, tracked.status, tracked.rating, tracked.is_favorite
         ORDER BY media.title",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
    .unwrap()
}

fn library_row(
    title: &str,
    status: &str,
    rating: Option<i16>,
    is_favorite: bool,
    (dated, undated): (i64, i64),
) -> LibraryRow {
    LibraryRow {
        title: title.to_string(),
        status: status.to_string(),
        rating,
        is_favorite,
        dated,
        undated,
    }
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_letterboxd_export_adds_to_the_library_and_replaces_nothing() {
    let film =
        |id: i32, title: &str, date: &str| json!({"id": id, "title": title, "release_date": date});
    let (url, server) = spawn_tmdb(vec![(
        "/search/movie",
        json!({"page": 1, "total_pages": 1, "total_results": 5, "results": [
            film(694001, "La La Land", "2016-11-29"),
            film(694002, "Summer with Monika", "1953-02-09"),
            film(694003, "Tank", "1984-03-16"),
            film(694004, "Kept As It Is", "2000-01-01"),
        ]}),
    )])
    .await;
    let pool = setup_pool().await;
    clean_db(&pool).await;
    cached_media(
        &pool,
        &[
            (694001, "movie", "La La Land"),
            (694002, "movie", "Summer with Monika"),
            (694003, "movie", "Tank"),
            (694004, "movie", "Kept As It Is"),
        ],
    )
    .await;
    let mut config = test_config();
    config.tmdb_base_url = url;
    let app = actix_test::init_service(create_app_with_config(pool.clone(), config.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "letterboxd", "letterboxd@mailbox.dev", "Pass1234").await;
    // Rated and watched here already, and marked on another day than there.
    sqlx::query(
        "INSERT INTO user_media (user_id, media_id, status, rating, review)
         SELECT $1::uuid, id, 'completed', 3, 'Mine' FROM media WHERE tmdb_id = 694004",
    )
    .bind(&user_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO watch_history (user_id, media_id, watched_at)
         SELECT $1::uuid, id, '2024-01-02 21:00+00' FROM media WHERE tmdb_id = 694004",
    )
    .bind(&user_id)
    .execute(&pool)
    .await
    .unwrap();

    let header = "Date,Name,Year,Letterboxd URI";
    let sheets = [
        (
            "watched.csv",
            format!(
                "{header}\n2017-12-15,La La Land,2016,x\n2017-12-15,Summer with Monika,1953,x\n\
                 2024-01-01,Kept As It Is,2000,x\n2024-01-01,Nobody Knows It,1999,x\n"
            ),
        ),
        (
            "diary.csv",
            format!(
                "{header},Rating,Rewatch,Tags,Watched Date\n\
                 2023-07-16,La La Land,2016,x,4.5,,,2023-07-15\n\
                 2024-01-02,La La Land,2016,x,4.5,Yes,,2024-01-01\n\
                 2024-01-01,Kept As It Is,2000,x,5,,,2024-01-01\n"
            ),
        ),
        (
            "likes/films.csv",
            format!("{header}\n2017-12-15,La La Land,2016,x\n"),
        ),
        (
            "watchlist.csv",
            format!("{header}\n2018-01-29,Tank,1984,x\n"),
        ),
    ];
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, text) in &sheets {
        writer
            .start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut writer, text.as_bytes()).unwrap();
    }
    let archive = writer.finish().unwrap().into_inner();

    let expected = [
        library_row("Kept As It Is", "completed", Some(3), false, (1, 0)),
        library_row("La La Land", "completed", Some(9), true, (2, 0)),
        library_row("Summer with Monika", "completed", None, false, (0, 1)),
        library_row("Tank", "plan_to_watch", None, false, (0, 0)),
    ];
    // Twice: the same file again must change nothing.
    for round in ["first", "second"] {
        let (status, job) = import_files(&app, &token, &[("export.zip", archive.clone())]).await;
        assert_eq!(
            (status, &job["status"]),
            (202, &json!("completed")),
            "{job}"
        );
        assert_eq!(job["source"], "letterboxd");
        assert_eq!(job["totals"]["movies"], 4);
        assert_eq!(job["totals"]["watchlist"], 1);
        assert_eq!(job["totals"]["unresolved"], json!(["Nobody Knows It"]));
        assert_eq!(library_of(&pool, &user_id).await, expected, "{round}");
    }
    server.abort();

    // Applications from before this take the first job for a TV Time one.
    let jobs = |path: &str| {
        actix_test::TestRequest::get()
            .uri(path)
            .insert_header(("Authorization", format!("Bearer {token}")))
            .peer_addr(peer_addr())
            .to_request()
    };
    let body: Value = actix_test::call_and_read_body_json(&app, jobs("/api/import/jobs")).await;
    assert_eq!(body, json!([]));
    let body: Value =
        actix_test::call_and_read_body_json(&app, jobs("/api/import/jobs?all=true")).await;
    assert_eq!(body.as_array().unwrap().len(), 2);

    let (status, _) = import_files(&app, &token, &[("notes.txt", b"hello".to_vec())]).await;
    assert_eq!(status, 400);
    let (status, _) = import_files(&app, "nobody", &[("export.zip", archive)]).await;
    assert_eq!(status, 401);
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn an_imdb_export_brings_what_was_rated_as_seen() {
    let (url, server) = spawn_tmdb(vec![
        (
            "/find/tt0000001",
            json!({"movie_results": [{"id": 695001, "title": "Rated Film"}], "tv_results": []}),
        ),
        (
            "/find/tt0000002",
            json!({"movie_results": [], "tv_results": [{"id": 695002, "name": "Rated Series"}]}),
        ),
        (
            "/tv/695002/season/1",
            json!({"id": 1, "season_number": 1, "episodes": [
                {"id": 1, "episode_number": 1, "name": "One", "air_date": "2010-01-01"},
                {"id": 2, "episode_number": 2, "name": "Two", "air_date": "2010-01-08"}
            ]}),
        ),
    ])
    .await;
    let pool = setup_pool().await;
    clean_db(&pool).await;
    cached_media(
        &pool,
        &[
            (695001, "movie", "Rated Film"),
            (695002, "tv", "Rated Series"),
        ],
    )
    .await;
    sqlx::query(
        "INSERT INTO seasons (media_id, season_number, episode_count)
         SELECT id, 1, 2 FROM media WHERE tmdb_id = 695002",
    )
    .execute(&pool)
    .await
    .unwrap();
    let mut config = test_config();
    config.tmdb_base_url = url;
    let app = actix_test::init_service(create_app_with_config(pool.clone(), config.clone())).await;
    let (token, _, user_id) = register_user(&app, "imdbuser", "imdb@mailbox.dev", "Pass1234").await;
    let ratings = "Const,Your Rating,Date Rated,Title,Title Type,Year\n\
        tt0000001,7,2020-01-01,Rated Film,Movie,2010\n\
        tt0000002,8,2020-01-01,Rated Series,TV Series,2010\n\
        tt0000003,9,2020-01-01,Rated Episode,TV Episode,2010\n";
    for _ in 0..2 {
        let files = [("ratings.csv", ratings.as_bytes().to_vec())];
        let (_, job) = import_files(&app, &token, &files).await;
        assert_eq!(job["status"], "completed", "{job}");
        assert_eq!(job["totals"]["skipped"], 1);
        assert_eq!(
            library_of(&pool, &user_id).await,
            [
                library_row("Rated Film", "completed", Some(7), false, (0, 1)),
                library_row("Rated Series", "completed", Some(8), false, (0, 2)),
            ]
        );
    }
    server.abort();
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_my_anime_list_export_lands_on_the_right_seasons() {
    let (url, server) = spawn_tmdb(vec![(
        "/anime-ids.json",
        json!([
            {"mal_id": 1, "themoviedb_id": {"tv": 696001}, "season": {"tmdb": 1}},
            {"mal_id": 2, "themoviedb_id": {"tv": 696001}, "season": {"tmdb": 2}},
            {"mal_id": 3, "themoviedb_id": {"movie": [696002]}},
            {"anidb_id": 9},
        ]),
    )])
    .await;
    let pool = setup_pool().await;
    clean_db(&pool).await;
    cached_media(
        &pool,
        &[(696001, "tv", "Anime"), (696002, "movie", "Anime Film")],
    )
    .await;
    sqlx::query(
        "WITH season AS (
             INSERT INTO seasons (media_id, season_number, episode_count)
             SELECT media.id, number, 2 FROM media CROSS JOIN generate_series(1, 2) number
             WHERE media.tmdb_id = 696001
             RETURNING id
         )
         INSERT INTO episodes (season_id, episode_number, name, air_date)
         SELECT season.id, number, 'Episode', '2010-01-01'
         FROM season CROSS JOIN generate_series(1, 2) number",
    )
    .execute(&pool)
    .await
    .unwrap();
    let mut config = test_config();
    config.anime_ids_url = format!("{url}/anime-ids.json");
    let app = actix_test::init_service(create_app_with_config(pool.clone(), config.clone())).await;
    let (token, _, user_id) = register_user(&app, "maluser", "mal@mailbox.dev", "Pass1234").await;
    let anime = |id: i32, title: &str, status: &str, watched: i32, finished: &str| {
        format!(
            "<anime><series_animedb_id>{id}</series_animedb_id>\
             <series_title><![CDATA[{title}]]></series_title>\
             <series_episodes>2</series_episodes>\
             <my_watched_episodes>{watched}</my_watched_episodes>\
             <my_start_date>0000-00-00</my_start_date>\
             <my_finish_date>{finished}</my_finish_date>\
             <my_score>8</my_score><my_status>{status}</my_status></anime>"
        )
    };
    let list = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" ?><myanimelist>{}{}{}{}</myanimelist>",
        anime(1, "Anime", "Completed", 2, "2020-05-01"),
        anime(2, "Anime 2nd Season", "Watching", 1, "0000-00-00"),
        anime(3, "Anime Film", "Completed", 1, "2021-05-01"),
        anime(4, "Unheard Of", "Completed", 1, "0000-00-00"),
    );
    let files = [("animelist.xml", list.into_bytes())];
    let expected = [
        library_row("Anime", "watching", Some(8), false, (1, 2)),
        library_row("Anime Film", "completed", Some(8), false, (1, 0)),
    ];
    for _ in 0..2 {
        let (_, job) = import_files(&app, &token, &files).await;
        assert_eq!(job["status"], "completed", "{job}");
        assert_eq!(job["totals"]["episodes_linked"], 3);
        assert_eq!(job["totals"]["unresolved"], json!(["Unheard Of"]));
        assert_eq!(library_of(&pool, &user_id).await, expected);
    }
    server.abort();

    // Without the list nothing can be told apart: better no import than a guess.
    let (_, job) = import_files(&app, &token, &files).await;
    assert_eq!(job["status"], "failed");
    assert_eq!(library_of(&pool, &user_id).await, expected);
}

/// Answers TMDB requests from a table of path prefixes until it is dropped.
/// What the table does not have is a 404.
async fn spawn_tmdb(answers: Vec<(&'static str, Value)>) -> (String, tokio::task::JoinHandle<()>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::task::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = vec![0_u8; 4096];
            let read = stream.read(&mut request).await.unwrap();
            let line = String::from_utf8_lossy(&request[..read]).to_string();
            let path = line.split_whitespace().nth(1).unwrap_or_default();
            let (status, body) = answers
                .iter()
                .find(|(prefix, _)| path.starts_with(prefix))
                .map_or(("404 Not Found", "{}".to_string()), |(_, body)| {
                    ("200 OK", body.to_string())
                });
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len(),
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });
    (format!("http://{address}"), server)
}

/// What a title streams on, as TMDB says it.
fn streams_on(region: &str, services: &[(i32, &str)]) -> Value {
    let flatrate: Vec<_> = services
        .iter()
        .map(|(id, name)| json!({"provider_id": id, "provider_name": name, "display_priority": id}))
        .collect();
    // One to rent as well, which is not something the member can just start.
    let rent = json!([{"provider_id": 10, "provider_name": "Amazon Video", "display_priority": 1}]);
    json!({"id": 1, "results": {region: {"flatrate": flatrate, "rent": rent}}})
}

async fn check_streaming(
    pool: &PgPool,
    answers: Vec<(&'static str, Value)>,
) -> cinetrack::services::streaming::StreamingSummary {
    let (url, server) = spawn_tmdb(answers).await;
    let mut config = test_config();
    config.tmdb_base_url = url;
    let summary = cinetrack::services::streaming::sync_streaming_availability(
        pool,
        &cinetrack::services::tmdb::TmdbService::new(&config),
        cinetrack::services::release_schedule::ReleaseScheduleOptions {
            budget: 10,
            request_delay: std::time::Duration::ZERO,
        },
    )
    .await
    .unwrap();
    server.abort();
    summary
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_member_picks_the_services_of_their_country() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let service = |id: i32, name: &str, priority: i32| {
        json!({"provider_id": id, "provider_name": name, "logo_path": "/logo.png",
               "display_priority": 99, "display_priorities": {"RO": priority}})
    };
    let (url, server) = spawn_tmdb(vec![
        (
            "/watch/providers/movie?watch_region=RO",
            json!({"results": [
                service(190, "Curiosity Stream", 1),
                service(10, "Amazon Video", 2),
                service(1899, "HBO Max", 25),
            ]}),
        ),
        (
            "/watch/providers/tv?watch_region=RO",
            json!({"results": [service(8, "Netflix", 3), service(1899, "HBO Max", 25)]}),
        ),
    ])
    .await;
    let mut config = test_config();
    config.tmdb_base_url = url;
    let app = actix_test::init_service(create_app_with_config(pool.clone(), config.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "servicesuser", "services@mailbox.dev", "Pass1234").await;

    let call = |method: actix_web::http::Method, path: &str| {
        actix_test::TestRequest::default()
            .method(method)
            .uri(&format!("/api/media/streaming-services{path}"))
            .insert_header(("Authorization", format!("Bearer {token}")))
            .peer_addr(peer_addr())
            .to_request()
    };
    use actix_web::http::Method;

    let body: Value = actix_test::call_and_read_body_json(&app, call(Method::GET, "")).await;
    assert_eq!(body["region"], "RO");
    let listed: Vec<_> = body["services"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| (entry["name"].as_str().unwrap(), entry["selected"] == true))
        .collect();
    assert_eq!(
        listed,
        vec![
            ("Netflix", false),
            ("HBO Max", false),
            ("Curiosity Stream", false)
        ],
        "well known first, each once, and no shops"
    );

    // Twice, as a double tap would.
    for _ in 0..2 {
        let response = actix_test::call_service(&app, call(Method::PUT, "/8")).await;
        assert_eq!(response.status(), 204);
    }
    let body: Value = actix_test::call_and_read_body_json(&app, call(Method::GET, "")).await;
    assert_eq!(body["services"][0]["selected"], true);
    assert_eq!(body["services"][1]["selected"], false);

    for bad in ["/0", "/-3", "/netflix"] {
        let response = actix_test::call_service(&app, call(Method::PUT, bad)).await;
        assert_eq!(response.status(), 400, "{bad} should be refused");
    }
    sqlx::query(
        "INSERT INTO user_streaming_services (user_id, provider_id)
         SELECT $1::uuid, 5000 + number FROM generate_series(1, 59) number",
    )
    .bind(&user_id)
    .execute(&pool)
    .await
    .unwrap();
    let response = actix_test::call_service(&app, call(Method::PUT, "/337")).await;
    assert_eq!(response.status(), 409, "the number of services is bounded");
    let response = actix_test::call_service(&app, call(Method::PUT, "/8")).await;
    assert_eq!(response.status(), 204, "one already picked is not one more");

    let response = actix_test::call_service(&app, call(Method::DELETE, "/8")).await;
    assert_eq!(response.status(), 204);
    let left: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM user_streaming_services WHERE user_id = $1::uuid AND provider_id = 8",
    )
    .bind(&user_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(left, 0);

    let anonymous = actix_test::TestRequest::get()
        .uri("/api/media/streaming-services")
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(
        actix_test::call_service(&app, anonymous).await.status(),
        401
    );
    server.abort();
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_title_arriving_on_a_members_service_is_announced_once() {
    use cinetrack::services::push::enqueue_due_release_pushes;

    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let mut tokens = Vec::new();
    // Has Netflix; has Netflix and HBO Max; has Netflix, but in Germany; has
    // Netflix and finished the film; picked nothing.
    for name in ["netflix", "both", "germany", "finished", "nothing"] {
        let (token, _, user_id) = register_user(
            &app,
            &format!("on{name}"),
            &format!("on{name}@mailbox.dev"),
            "Pass1234",
        )
        .await;
        tokens.push((token, Uuid::parse_str(&user_id).unwrap()));
    }
    let film: Uuid = sqlx::query_scalar(
        "INSERT INTO media (tmdb_id, media_type, title, release_date, metadata_level)
         VALUES (691001, 'movie', 'Arriving Film', CURRENT_DATE - 100, 'detail') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    // Better in every way, and on nobody's service.
    let better: Uuid = sqlx::query_scalar(
        "INSERT INTO media (tmdb_id, media_type, title, release_date, metadata_level, tmdb_vote_average)
         VALUES (691002, 'movie', 'Better Film', CURRENT_DATE - 100, 'detail', 9.5) RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    for (index, (_, user_id)) in tokens.iter().enumerate() {
        let status = if index == 3 {
            "completed"
        } else {
            "plan_to_watch"
        };
        sqlx::query("INSERT INTO user_media (user_id, media_id, status) VALUES ($1, $2, $3)")
            .bind(user_id)
            .bind(film)
            .bind(status)
            .execute(&pool)
            .await
            .unwrap();
        let services: &[i32] = match index {
            1 => &[8, 1899],
            4 => &[],
            _ => &[8],
        };
        sqlx::query(
            "INSERT INTO user_streaming_services (user_id, provider_id)
             SELECT $1, id FROM UNNEST($2::int[]) AS id",
        )
        .bind(user_id)
        .bind(services)
        .execute(&pool)
        .await
        .unwrap();
    }
    let (first_token, first_user) = tokens[0].clone();
    sqlx::query(
        "INSERT INTO user_media (user_id, media_id, status) VALUES ($1, $2, 'plan_to_watch')",
    )
    .bind(first_user)
    .bind(better)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO user_calendar_preferences (user_id, country_code) VALUES ($1, 'DE')")
        .bind(tokens[2].1)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO push_devices
            (user_id, expo_push_token, unregister_secret_hash, platform,
             app_version, utc_offset_minutes, enabled_at)
         VALUES ($1, 'ExpoPushToken[abcdefghijklmnopqrstuv]', repeat('a', 64),
                 'android', '1.1.0', 0, NOW() - INTERVAL '3 days')",
    )
    .bind(first_user)
    .execute(&pool)
    .await
    .unwrap();

    let hbo = (1899, "HBO Max");
    let netflix = (8, "Netflix");
    let due = || async {
        sqlx::query("UPDATE media_availability_checks SET next_attempt_at = NOW()")
            .execute(&pool)
            .await
            .unwrap();
    };
    let announced = || async {
        sqlx::query_as::<_, (Uuid, String)>(
            "SELECT user_id, provider_name FROM notifications WHERE kind = 'now_streaming'",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };

    // What is there at the first look did not arrive.
    let summary = check_streaming(&pool, vec![("/movie/691001/", streams_on("RO", &[hbo]))]).await;
    assert_eq!(
        (summary.selected, summary.checked, summary.failures),
        (2, 1, 1)
    );
    assert!(announced().await.is_empty());
    // Nothing is due again before tomorrow.
    let summary = check_streaming(&pool, vec![]).await;
    assert_eq!(summary.selected, 0);

    due().await;
    let answers = vec![
        ("/movie/691001/", streams_on("RO", &[hbo, netflix])),
        ("/movie/691002/", json!({"id": 1, "results": {}})),
    ];
    let summary = check_streaming(&pool, answers.clone()).await;
    assert_eq!((summary.checked, summary.notified), (2, 1));
    // The second member could already watch it on HBO Max, the third lives
    // elsewhere, the fourth has seen it.
    assert_eq!(announced().await, vec![(first_user, "Netflix".to_string())]);

    let get = |path: &'static str| {
        actix_test::TestRequest::get()
            .uri(path)
            .insert_header(("Authorization", format!("Bearer {first_token}")))
            .peer_addr(peer_addr())
            .to_request()
    };
    let body: Value =
        actix_test::call_and_read_body_json(&app, get("/api/notifications?titles=true")).await;
    assert_eq!(body["unread_count"], 1);
    assert_eq!(body["items"][0]["kind"], "now_streaming");
    assert_eq!(body["items"][0]["title"], "Arriving Film");
    assert_eq!(body["items"][0]["tmdb_id"], 691001);
    assert_eq!(body["items"][0]["service"], "Netflix");
    // An app from before these knows only notifications about members.
    let body: Value = actix_test::call_and_read_body_json(&app, get("/api/notifications")).await;
    assert_eq!(body["unread_count"], 0);
    assert_eq!(body["items"], json!([]));

    assert_eq!(enqueue_due_release_pushes(&pool).await.unwrap(), 1);
    assert_eq!(enqueue_due_release_pushes(&pool).await.unwrap(), 0);
    let push: (String, String, i32) =
        sqlx::query_as("SELECT title, body, tmdb_id FROM release_push_deliveries")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        push,
        (
            "Arriving Film".to_string(),
            "Now on Netflix".to_string(),
            691001
        )
    );

    let body: Value = actix_test::call_and_read_body_json(&app, get("/api/media/tonight")).await;
    assert_eq!(body["has_services"], true);
    let titles: Vec<_> = body["picks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|pick| pick["title"].as_str().unwrap())
        .collect();
    assert_eq!(
        titles,
        vec!["Arriving Film", "Better Film"],
        "what can be started comes first"
    );
    assert_eq!(body["picks"][0]["services"][0]["name"], "Netflix");
    assert_eq!(body["picks"][1]["services"], json!([]));

    // Gone for a day and back is the source losing it, not an arrival.
    sqlx::query("DELETE FROM notifications")
        .execute(&pool)
        .await
        .unwrap();
    for services in [vec![hbo], vec![hbo, netflix]] {
        due().await;
        check_streaming(&pool, vec![("/movie/691001/", streams_on("RO", &services))]).await;
    }
    assert!(announced().await.is_empty());
    let body: Value = actix_test::call_and_read_body_json(&app, get("/api/media/tonight")).await;
    assert_eq!(body["picks"][0]["services"][0]["name"], "Netflix");
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn tonight_suggests_what_can_be_watched_from_the_members_own_list() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "tonightuser", "tonight@mailbox.dev", "Pass1234").await;
    let (other_token, _, _) =
        register_user(&app, "tonightother", "tonightother@mailbox.dev", "Pass1234").await;

    sqlx::query(
        r#"INSERT INTO media
            (tmdb_id, media_type, title, genres, release_date, runtime_minutes,
             tmdb_vote_average, original_language, metadata_level)
        SELECT tmdb_id, media_type, title, genres::jsonb, CURRENT_DATE + days, runtime, vote,
               language, 'detail'
        FROM (VALUES
            (690001, 'movie', 'Planned Comedy', '[{"id": 35, "name": "Comedy"}]', -400, 95, 6.9, 'en'),
            (690002, 'movie', 'Not Out Yet', '[{"id": 35, "name": "Comedy"}]', 30, 95, NULL, 'en'),
            (690003, 'tv', 'New Anime', '[{"id": 16, "name": "Animation"}]', -400, NULL, 8.1, 'ja'),
            (690004, 'tv', 'Started Series', '[{"id": 18, "name": "Drama"}]', -400, 60, 7.0, 'en'),
            (690005, 'tv', 'Series With A Gap', '[{"id": 18, "name": "Drama"}]', -400, 60, 7.0, 'en'),
            (690006, 'movie', 'Finished Comedy', '[{"id": 35, "name": "Comedy"}]', -400, 95, 7.0, 'en'),
            (690007, 'movie', 'Dropped Film', '[{"id": 35, "name": "Comedy"}]', -400, 95, 7.0, 'en'),
            (690008, 'movie', 'Not On The List', '[{"id": 35, "name": "Comedy"}]', -400, 95, 9.0, 'en')
        ) AS fixture (tmdb_id, media_type, title, genres, days, runtime, vote, language)"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO media_title_aliases (media_id, title, kind, language_code, region_code)
        SELECT id, 'Comedie pusă deoparte', 'translation', 'ro', 'RO'
        FROM media WHERE tmdb_id = 690001"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    // The series with a gap holds one of the three episodes its season has.
    sqlx::query(
        r#"INSERT INTO seasons (media_id, season_number, episode_count)
        SELECT id, 1, CASE tmdb_id WHEN 690004 THEN 2 ELSE 3 END
        FROM media WHERE tmdb_id IN (690003, 690004, 690005)"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO episodes (season_id, episode_number, name, air_date, runtime_minutes)
        SELECT seasons.id, number, 'Episode ' || number, CURRENT_DATE - 300, 20 + number
        FROM seasons
        CROSS JOIN generate_series(1, 2) number"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO user_media (user_id, media_id, status, is_favorite)
        SELECT $1::uuid, id,
               CASE tmdb_id
                   WHEN 690004 THEN 'watching'
                   WHEN 690005 THEN 'watching'
                   WHEN 690006 THEN 'completed'
                   WHEN 690007 THEN 'dropped'
                   ELSE 'plan_to_watch'
               END,
               tmdb_id = 690006
        FROM media WHERE tmdb_id BETWEEN 690001 AND 690007"#,
    )
    .bind(&user_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO watch_history (user_id, media_id, episode_id, watched_at)
        SELECT $1::uuid, media.id, episodes.id, NOW() - INTERVAL '3 days'
        FROM media
        JOIN seasons ON seasons.media_id = media.id
        JOIN episodes ON episodes.season_id = seasons.id
        WHERE media.tmdb_id IN (690004, 690005) AND episodes.episode_number = 1"#,
    )
    .bind(&user_id)
    .execute(&pool)
    .await
    .unwrap();

    let get = |token: &str, query: &str| {
        actix_test::TestRequest::get()
            .uri(&format!("/api/media/tonight{query}"))
            .insert_header(("Authorization", format!("Bearer {token}")))
            .peer_addr(peer_addr())
            .to_request()
    };
    let dismiss = |request: actix_test::TestRequest| {
        request
            .uri("/api/media/discovery/dismiss/movie/690001")
            .insert_header(("Authorization", format!("Bearer {token}")))
            .peer_addr(peer_addr())
            .to_request()
    };
    let ids = |body: &Value| {
        body["picks"]
            .as_array()
            .unwrap_or_else(|| panic!("body was {body}"))
            .iter()
            .map(|pick| pick["tmdb_id"].as_i64().unwrap())
            .collect::<Vec<_>>()
    };

    // A film, a series to start, a series to go on with.
    let body: Value =
        actix_test::call_and_read_body_json(&app, get(&token, "?language=ro-RO")).await;
    assert_eq!(ids(&body), [690001, 690003, 690004], "body was {body}");
    let [film, anime, started] = [0, 1, 2].map(|index| &body["picks"][index]);
    assert_eq!(film["title"], "Comedie pusă deoparte");
    assert_eq!(film["runtime_minutes"], 95);
    assert_eq!(film["next_episode"], Value::Null);
    assert_eq!(
        film["reason"],
        json!({"kind": "taste", "genres": ["Comedie"]})
    );
    // An episode's length, not one for the whole series.
    assert_eq!(anime["runtime_minutes"], 21);
    assert_eq!(anime["reason"], json!({"kind": "well_rated"}));
    assert_eq!(started["runtime_minutes"], 22);
    assert_eq!(started["next_episode"]["season_number"], 1);
    assert_eq!(started["next_episode"]["episode_number"], 2);
    assert_eq!(started["reason"], json!({"kind": "next_episode"}));
    assert_eq!(
        body["genres"],
        json!([
            {"key": "anime", "name": "Anime", "count": 1},
            {"key": "35", "name": "Comedie", "count": 1},
            {"key": "18", "name": "Dramă", "count": 1},
        ])
    );

    for (query, expected) in [
        ("?media_type=movie", vec![690001]),
        ("?media_type=tv", vec![690003, 690004]),
        ("?genre=anime", vec![690003]),
        ("?genre=35&media_type=tv", vec![]),
    ] {
        let body: Value = actix_test::call_and_read_body_json(&app, get(&token, query)).await;
        assert_eq!(ids(&body), expected, "{query}");
    }
    for query in ["?media_type=book", "?genre=comedy", "?language=romanian"] {
        let response = actix_test::call_service(&app, get(&token, query)).await;
        assert_eq!(response.status(), 400, "{query}");
    }

    // Nobody else's list, and nobody's without signing in.
    let body: Value = actix_test::call_and_read_body_json(&app, get(&other_token, "")).await;
    assert_eq!(ids(&body), [] as [i64; 0]);
    let request = actix_test::TestRequest::get()
        .uri("/api/media/tonight")
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, request).await.status(), 401);

    // Turned down before it was put on the list, so chosen after all.
    sqlx::query(
        r#"INSERT INTO discovery_dismissals (user_id, media_id, created_at)
        SELECT $1::uuid, id, NOW() - INTERVAL '1 year' FROM media WHERE tmdb_id = 690001"#,
    )
    .bind(&user_id)
    .execute(&pool)
    .await
    .unwrap();
    let body: Value = actix_test::call_and_read_body_json(&app, get(&token, "")).await;
    assert!(ids(&body).contains(&690001));

    // Turned down since: gone from here, still on the list, and it can be
    // taken back.
    let response = actix_test::call_service(&app, dismiss(actix_test::TestRequest::post())).await;
    assert_eq!(response.status(), 204);
    let body: Value = actix_test::call_and_read_body_json(&app, get(&token, "")).await;
    assert_eq!(ids(&body), [690003, 690004]);
    let status: String = sqlx::query_scalar(
        r#"SELECT user_media.status FROM user_media
        JOIN media ON media.id = user_media.media_id
        WHERE user_media.user_id = $1::uuid AND media.tmdb_id = 690001"#,
    )
    .bind(&user_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(status, "plan_to_watch");

    for _ in 0..2 {
        let request = dismiss(actix_test::TestRequest::delete());
        assert_eq!(actix_test::call_service(&app, request).await.status(), 204);
    }
    let body: Value = actix_test::call_and_read_body_json(&app, get(&token, "")).await;
    assert!(ids(&body).contains(&690001));
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_season_backfill_selects_only_gaps_in_started_shows() {
    use cinetrack::services::release_schedule::season_backfill_candidates;

    let pool = setup_pool().await;
    clean_db(&pool).await;

    let user_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO users (username, email)
        VALUES ('backfilluser', 'backfill@mailbox.dev')
        RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();

    // Four shows, so the selection has something to reject as well as accept.
    let mut media_ids = Vec::new();
    for (tmdb_id, title) in [
        (780001, "Started With Gap"),
        (780002, "Started And Complete"),
        (780003, "Never Started"),
        (780004, "Dropped With Gap"),
    ] {
        media_ids.push(
            sqlx::query_scalar::<_, Uuid>(
                r#"INSERT INTO media (tmdb_id, media_type, title, status)
                VALUES ($1, 'tv', $2, 'Returning Series')
                RETURNING id"#,
            )
            .bind(tmdb_id)
            .bind(title)
            .fetch_one(&pool)
            .await
            .unwrap(),
        );
    }
    let (with_gap, complete, never_started, dropped) =
        (media_ids[0], media_ids[1], media_ids[2], media_ids[3]);

    for (media_id, status) in [
        (with_gap, "watching"),
        (complete, "watching"),
        (never_started, "plan_to_watch"),
        (dropped, "dropped"),
    ] {
        sqlx::query("INSERT INTO user_media (user_id, media_id, status) VALUES ($1, $2, $3)")
            .bind(user_id)
            .bind(media_id)
            .bind(status)
            .execute(&pool)
            .await
            .unwrap();
    }

    // Watch history is what makes a show "started". `never_started` gets none.
    for media_id in [with_gap, complete, dropped] {
        sqlx::query("INSERT INTO watch_history (user_id, media_id) VALUES ($1, $2)")
            .bind(user_id)
            .bind(media_id)
            .execute(&pool)
            .await
            .unwrap();
    }

    // Seasons, and how many episodes we actually hold for each.
    //
    // The last two rows on `with_gap` are the cases the query's comments say
    // have been got wrong before, and they must not be selected:
    //  * season 0 is specials, outside the running order;
    //  * `episode_count = 0` is a real answer from a season announced before it
    //    is scheduled, and holding zero of zero is complete — reading it as a
    //    gap parked every returning show behind a season that does not exist.
    let seasons: [(Uuid, i32, Option<i32>, i32); 7] = [
        (with_gap, 1, Some(3), 1), // holds 1 of 3 — the gap
        (with_gap, 2, None, 0),    // never fetched, count unknown — a gap
        (with_gap, 0, Some(5), 0), // specials, ignored
        (with_gap, 4, Some(0), 0), // announced, not scheduled — complete
        (complete, 1, Some(2), 2), // holds 2 of 2 — complete
        (never_started, 1, Some(3), 0),
        (dropped, 1, Some(3), 0),
    ];
    for (media_id, season_number, episode_count, held) in seasons {
        let season_id = sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO seasons (media_id, season_number, episode_count)
            VALUES ($1, $2, $3) RETURNING id"#,
        )
        .bind(media_id)
        .bind(season_number)
        .bind(episode_count)
        .fetch_one(&pool)
        .await
        .unwrap();
        for episode_number in 1..=held {
            sqlx::query("INSERT INTO episodes (season_id, episode_number) VALUES ($1, $2)")
                .bind(season_id)
                .bind(episode_number)
                .execute(&pool)
                .await
                .unwrap();
        }
    }

    let candidates = season_backfill_candidates(&pool, 40).await.unwrap();
    let selected: Vec<(Uuid, i32)> = candidates
        .iter()
        .map(|candidate| (candidate.media_id, candidate.season_number))
        .collect();

    assert_eq!(
        selected,
        vec![(with_gap, 1), (with_gap, 2)],
        "only the incomplete seasons of a started, undropped show belong here"
    );
    assert!(
        candidates
            .iter()
            .all(|candidate| candidate.tmdb_id == 780001),
        "the provider id must travel with the season it belongs to"
    );

    // The budget is a limit, not a suggestion; the hourly job depends on it to
    // bound how much of the provider allowance one run can spend.
    let bounded = season_backfill_candidates(&pool, 1).await.unwrap();
    assert_eq!(bounded.len(), 1);
    assert_eq!(bounded[0].season_number, 1, "lowest season number first");
}

/// Popular is a discovery surface, so it must not spend its slots on titles the
/// member already tracks.
///
/// Measured on production before this was added: four of the twelve popular
/// series and four of the twelve popular films were shows the member was
/// already watching. Every other row on that page already drops what you track,
/// so a title vanished from your recommendations the moment you added it and
/// sat on in Popular.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn popular_excludes_what_the_member_already_tracks() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "popularuser", "popular@mailbox.dev", "Pass1234").await;

    // Three of each type, so dropping the tracked one still leaves a full row
    // rather than a hole where a card was.
    sqlx::query(
        r#"INSERT INTO media
            (tmdb_id, media_type, title, genres, poster_path, metadata_level, tmdb_vote_average)
        VALUES
            (681001, 'tv', 'Tracked Series', '[]'::jsonb, '/a.jpg', 'detail', 8.0),
            (681002, 'tv', 'Untracked Series', '[]'::jsonb, '/b.jpg', 'detail', 7.0),
            (681003, 'tv', 'Third Series', '[]'::jsonb, '/c.jpg', 'detail', 6.0),
            (681004, 'movie', 'Tracked Film', '[]'::jsonb, '/d.jpg', 'detail', 8.0),
            (681005, 'movie', 'Untracked Film', '[]'::jsonb, '/e.jpg', 'detail', 7.0)"#,
    )
    .execute(&pool)
    .await
    .unwrap();

    // The tracked ones are the most popular, so they would lead the row.
    sqlx::query(
        r#"INSERT INTO catalog_external_ids (tmdb_id, media_type, popularity, adult, video)
        VALUES (681001, 'tv', 900, FALSE, FALSE),
               (681002, 'tv', 20, FALSE, FALSE),
               (681003, 'tv', 10, FALSE, FALSE),
               (681004, 'movie', 900, FALSE, FALSE),
               (681005, 'movie', 20, FALSE, FALSE)"#,
    )
    .execute(&pool)
    .await
    .unwrap();

    // Any status counts as "already found it", including one only planned.
    sqlx::query(
        r#"INSERT INTO user_media (user_id, media_id, status)
        SELECT $1::uuid, id,
               CASE WHEN tmdb_id = 681001 THEN 'watching' ELSE 'plan_to_watch' END
        FROM media WHERE tmdb_id IN (681001, 681004)"#,
    )
    .bind(user_id)
    .execute(&pool)
    .await
    .unwrap();

    let req = actix_test::TestRequest::get()
        .uri("/api/media/discovery?language=en")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let body: Value = actix_test::call_and_read_body_json(&app, req).await;

    let ids = |key: &str| -> Vec<i64> {
        body[key]
            .as_array()
            .unwrap_or_else(|| panic!("{key} should be a list, got {}", body[key]))
            .iter()
            .filter_map(|entry| entry["id"].as_i64())
            .collect()
    };
    let mut popular_ids = ids("popular_shows");
    popular_ids.extend(ids("popular_movies"));

    assert!(
        !popular_ids.contains(&681001) && !popular_ids.contains(&681004),
        "popular still offered a tracked title: {popular_ids:?}"
    );
    assert!(
        popular_ids.contains(&681002) && popular_ids.contains(&681005),
        "dropping the tracked titles must not empty the row: {popular_ids:?}"
    );
}

/// The "because you watched" seed holds still until your watching moves it.
///
/// Three properties, each of them a real report or a real bug.
///
/// **It holds within a day.** React Query refetches, and the heading must not
/// change under the reader mid-scroll.
///
/// **It holds for the week.** Keyed on the calendar day it changed every single
/// day, which the owner read as noise: "it seems to change too fast now".
///
/// **It moves when you finish something, and weekly at the latest.** Finishing a
/// series is the moment the row should move; the weekly floor keeps somebody
/// three months into one long show from staring at the same heading until they
/// finish it.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn the_recommendation_seed_moves_with_progress_not_the_clock() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) = register_user(&app, "seeduser", "seed@mailbox.dev", "Pass1234").await;

    // Twelve titles that all score identically: favourite, completed, unrated.
    // Under the old ordering the tiebreak picked one and never moved.
    sqlx::query(
        r#"INSERT INTO media (tmdb_id, media_type, title, genres, poster_path, metadata_level)
        SELECT 682000 + n, 'tv', 'Seed Candidate ' || n, '[]'::jsonb, '/s.jpg', 'detail'
        FROM generate_series(1, 12) AS n"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO user_media (user_id, media_id, status, is_favorite)
        SELECT $1::uuid, id, 'completed', TRUE FROM media WHERE tmdb_id BETWEEN 682001 AND 682012"#,
    )
    .bind(&user_id)
    .execute(&pool)
    .await
    .unwrap();

    // Calls the production selection rather than a copy of its query: a copy
    // would agree with whatever the code did, including doing nothing.
    let user = Uuid::parse_str(&user_id).expect("registered user id");
    let seed_on = |day: chrono::NaiveDate| {
        let pool = pool.clone();
        async move {
            cinetrack::services::discovery::recommendation_seed(&pool, user, day)
                .await
                .expect("seed lookup")
                .expect("a member with twelve favourites has a seed")
                .tmdb_id
        }
    };
    let date = |value: &str| value.parse::<chrono::NaiveDate>().expect("a date");

    // 2026-09-07 is a Monday; 09-13 is the Sunday that closes the same week.
    let monday = date("2026-09-07");
    let first = seed_on(monday).await;
    assert_eq!(
        first,
        seed_on(monday).await,
        "the seed must not move within a day"
    );

    for day in ["2026-09-08", "2026-09-10", "2026-09-13"] {
        assert_eq!(
            seed_on(date(day)).await,
            first,
            "the seed moved inside one week with nothing finished ({day})"
        );
    }

    // Ten weeks, ten draws over twelve equally weighted titles: "they all came
    // out the same" is not a coincidence this has to tolerate.
    let mut seen = std::collections::HashSet::new();
    for week in 0..10 {
        seen.insert(seed_on(monday + chrono::Duration::weeks(week)).await);
    }
    assert!(
        seen.len() > 1,
        "the seed never changed across ten weeks: {seen:?}"
    );

    // Finishing something moves it inside the same week — ten different
    // completion dates against the one Monday, for the same reason as above.
    let mut after_finishing = std::collections::HashSet::new();
    for offset in 0..10 {
        sqlx::query("UPDATE user_media SET completed_at = $2 WHERE user_id = $1::uuid")
            .bind(&user_id)
            .bind(monday - chrono::Duration::days(offset))
            .execute(&pool)
            .await
            .unwrap();
        after_finishing.insert(seed_on(monday).await);
    }
    assert!(
        after_finishing.len() > 1,
        "finishing something never moved the seed: {after_finishing:?}"
    );

    // And the endpoint still answers with one of them.
    let req = actix_test::TestRequest::get()
        .uri("/api/media/discovery?language=en")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let body: Value = actix_test::call_and_read_body_json(&app, req).await;
    if let Some(seed_id) = body["because_you_watched"]["seed_tmdb_id"].as_i64() {
        assert!(
            (682001..=682012).contains(&(seed_id as i32)),
            "the seed came from outside the member's library: {seed_id}"
        );
    }
}

/// The seed must work for a library that is not the author's.
///
/// The rotation draws from the twenty strongest candidates, and the obvious way
/// to get that wrong is to assume there are twenty. Production has members with
/// 529 eligible titles, one with six, one with exactly one, and five with none,
/// so all four shapes are covered here rather than the comfortable one.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn the_recommendation_seed_fits_any_size_of_library() {
    use cinetrack::services::discovery::recommendation_seed;

    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (_, _, empty_user) =
        register_user(&app, "seedempty", "seedempty@mailbox.dev", "Pass1234").await;
    let (_, _, single_user) =
        register_user(&app, "seedsingle", "seedsingle@mailbox.dev", "Pass1234").await;
    let (_, _, small_user) =
        register_user(&app, "seedsmall", "seedsmall@mailbox.dev", "Pass1234").await;
    let (_, _, twin_user) =
        register_user(&app, "seedtwin", "seedtwin@mailbox.dev", "Pass1234").await;
    let as_uuid = |id: &str| Uuid::parse_str(id).expect("registered user id");

    sqlx::query(
        r#"INSERT INTO media (tmdb_id, media_type, title, genres, poster_path, metadata_level)
        SELECT 683000 + n, 'tv', 'Library Title ' || n, '[]'::jsonb, '/l.jpg', 'detail'
        FROM generate_series(1, 6) AS n"#,
    )
    .execute(&pool)
    .await
    .unwrap();

    // One title for the single-title member; six for the small one; the same six
    // for the twin, so the two libraries are identical.
    sqlx::query(
        r#"INSERT INTO user_media (user_id, media_id, status, is_favorite)
        SELECT $1::uuid, id, 'completed', TRUE FROM media WHERE tmdb_id = 683001"#,
    )
    .bind(&single_user)
    .execute(&pool)
    .await
    .unwrap();
    for owner in [&small_user, &twin_user] {
        sqlx::query(
            r#"INSERT INTO user_media (user_id, media_id, status, is_favorite)
            SELECT $1::uuid, id, 'completed', TRUE
            FROM media WHERE tmdb_id BETWEEN 683001 AND 683006"#,
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
    }

    // Ten consecutive Mondays, not ten consecutive days. The rotation moves on a
    // completion or on the week, so a run of days inside one week is a single
    // draw — sampling by day would ask a six-title library to rotate across two
    // distinct keys and call a one-in-six collision a failure. That is exactly
    // how this test flaked after the rotation changed.
    let weeks = [
        "2026-09-07",
        "2026-09-14",
        "2026-09-21",
        "2026-09-28",
        "2026-10-05",
        "2026-10-12",
        "2026-10-19",
        "2026-10-26",
        "2026-11-02",
        "2026-11-09",
    ];
    let pick = |user: Uuid, day: &'static str| {
        let pool = pool.clone();
        async move {
            recommendation_seed(&pool, user, day.parse().expect("a date"))
                .await
                .expect("seed lookup")
        }
    };

    // Nothing eligible: no seed, and no error. The row is simply absent.
    for week in weeks {
        assert!(
            pick(as_uuid(&empty_user), week).await.is_none(),
            "a member with an empty library must not get a seed"
        );
    }

    // Exactly one eligible: that one, every week. A pool of twenty over a set of
    // one is not an error and must not become an empty row.
    for week in weeks {
        let seed = pick(as_uuid(&single_user), week)
            .await
            .expect("one eligible title is still a seed");
        assert_eq!(seed.tmdb_id, 683001);
    }

    // Six eligible: still rotates. The pool size is a ceiling, not a floor.
    let mut small_seen = std::collections::HashSet::new();
    for week in weeks {
        small_seen.insert(
            pick(as_uuid(&small_user), week)
                .await
                .expect("six eligible titles is a seed")
                .tmdb_id,
        );
    }
    assert!(
        small_seen.len() > 1,
        "a six-title library never rotated across ten weeks: {small_seen:?}"
    );
    assert!(
        small_seen.iter().all(|id| (683001..=683006).contains(id)),
        "the seed came from outside the member's own library: {small_seen:?}"
    );

    // Two members, identical libraries. The rotation is keyed on the member as
    // well as the period, so they must not march in step.
    let mut differed = false;
    for week in weeks {
        let small = pick(as_uuid(&small_user), week).await.unwrap().tmdb_id;
        let twin = pick(as_uuid(&twin_user), week).await.unwrap().tmdb_id;
        if small != twin {
            differed = true;
        }
    }
    assert!(
        differed,
        "two members with the same library saw the same seed every week; \
         the rotation is not keyed on who is asking"
    );
}

/// The seed has to follow what the member is actually watching.
///
/// A plain daily rotation fixed "it never changes" and broke this: one member's
/// eligible pool spanned 2017 to 2026, and a show last seen nine years ago drew
/// as often as one finished last week. The draw is weighted by how recently a
/// title was watched and how hard, so "because you watched" is about something
/// the reader can still remember watching.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn the_recommendation_seed_follows_recent_watching() {
    use cinetrack::services::discovery::recommendation_seed;

    let pool = setup_pool().await;
    clean_db(&pool).await;

    // A fixed id, not a registered one. The draw is a hash of the member, the
    // date and the title, so a member whose id is random makes the sample
    // random too — and this test asserts a property of sixty draws. Registered,
    // it failed about one run in eight, which is the kind of test that teaches
    // people to hit re-run.
    let user_id = Uuid::parse_str("aaaaaaaa-0000-4000-8000-00000000d0e5").unwrap();
    sqlx::query(
        r#"INSERT INTO users (id, username, email, email_verified)
        VALUES ($1, 'seedrecent', 'seedrecent@mailbox.dev', TRUE)"#,
    )
    .bind(user_id)
    .execute(&pool)
    .await
    .unwrap();
    let user = user_id.to_string();

    // Two shows the member rates identically: same status, same favourite flag,
    // so the base score cannot separate them. Only the watching does.
    sqlx::query(
        r#"INSERT INTO media (tmdb_id, media_type, title, genres, poster_path, metadata_level)
        VALUES (684001, 'tv', 'Binged Last Week', '[]'::jsonb, '/r.jpg', 'detail'),
               (684002, 'tv', 'Finished Years Ago', '[]'::jsonb, '/o.jpg', 'detail')"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO user_media (user_id, media_id, status, is_favorite, updated_at)
        SELECT $1::uuid, id, 'completed', TRUE,
               CASE WHEN tmdb_id = 684001 THEN NOW() - INTERVAL '5 days'
                    ELSE NOW() - INTERVAL '8 years' END
        FROM media WHERE tmdb_id IN (684001, 684002)"#,
    )
    .bind(&user)
    .execute(&pool)
    .await
    .unwrap();

    // Twenty episodes in the last week for one; twenty episodes eight years ago
    // for the other. Same total, so this measures recency and not volume.
    sqlx::query(
        r#"INSERT INTO watch_history (user_id, media_id, watched_at)
        SELECT $1::uuid, m.id,
               CASE WHEN m.tmdb_id = 684001 THEN NOW() - (n || ' hours')::interval
                    ELSE NOW() - INTERVAL '8 years' - (n || ' hours')::interval END
        FROM media m CROSS JOIN generate_series(1, 20) AS n
        WHERE m.tmdb_id IN (684001, 684002)"#,
    )
    .bind(&user)
    .execute(&pool)
    .await
    .unwrap();

    // Two hundred days of draws. The weighting is a bias, not a rule, so this
    // asserts a shape rather than every single day — and with the id fixed
    // above, the same two hundred draws happen on every run.
    let mut recent_days = 0;
    let mut old_days = 0;
    let start = chrono::NaiveDate::from_ymd_opt(2026, 9, 5).unwrap();
    for offset in 0..200 {
        let day = start + chrono::Duration::days(offset);
        let seed = recommendation_seed(&pool, user_id, day)
            .await
            .expect("seed lookup")
            .expect("two eligible titles is a seed");
        match seed.tmdb_id {
            684001 => recent_days += 1,
            684002 => old_days += 1,
            other => panic!("seed came from outside the library: {other}"),
        }
    }

    assert!(
        recent_days > old_days * 3,
        "the recently binged show should dominate: {recent_days} recent vs {old_days} old"
    );
    // The old favourite is now excluded outright, and this assertion is the
    // reverse of what it used to be. It used to require that a years-old
    // favourite still surfaced now and then, on the reasoning that variety is
    // the point of a rotation. The owner's report retired that reasoning: "I
    // don't see the point of shows watched a long time ago and other old ones".
    // Weighting alone could not deliver it — the draw is random in proportion to
    // weight, so an eight-year-old title still came up — so the pool is now
    // limited to `SEED_RECENT_WINDOW_DAYS` and this title falls outside it.
    assert_eq!(
        old_days, 0,
        "a title last watched eight years ago must not explain a recommendation \
         ({recent_days} recent vs {old_days} old)"
    );
}

/// Revoking a session must end the session, not the row the list happened to name.
///
/// H02 from the September audit. `family_id` is the session identity: it
/// survives rotation and it is what an access token carries as `sid`. Revoking
/// updated only the row, so a device that had already rotated kept its
/// successor. The owner was told the session was revoked and it was not — the
/// access side was cut for 75 minutes and the family then became usable again.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn revoking_a_rotated_session_ends_the_whole_family() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (token, refresh_zero, user_id) =
        register_user(&app, "revokeuser", "revoke@mailbox.dev", "Pass1234").await;
    let user_uuid = Uuid::parse_str(&user_id).unwrap();

    // What the owner's session list showed before anything moved.
    let listed_session_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM refresh_tokens WHERE user_id = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(user_uuid)
    .fetch_one(&pool)
    .await
    .unwrap();
    let family =
        sqlx::query_scalar::<_, Uuid>("SELECT family_id FROM refresh_tokens WHERE id = $1")
            .bind(listed_session_id)
            .fetch_one(&pool)
            .await
            .unwrap();

    // The device rotates. R0 is consumed; R1 is live and carries the same family.
    let rotate = |refresh: String| {
        let app = &app;
        async move {
            let req = actix_test::TestRequest::post()
                .uri("/api/auth/mobile/refresh")
                .set_json(json!({ "refresh_token": refresh }))
                .peer_addr(peer_addr())
                .to_request();
            let resp = actix_test::call_service(app, req).await;
            let status = resp.status();
            let body: Value = actix_test::read_body_json(resp).await;
            (status, body)
        }
    };
    let (status, rotated) = rotate(refresh_zero.clone()).await;
    assert_eq!(status, 200, "the first rotation should succeed: {rotated}");
    let refresh_one = rotated["refresh_token"].as_str().unwrap().to_string();

    // The owner clicks revoke on the row the stale list is still showing.
    let req = actix_test::TestRequest::delete()
        .uri(&format!("/api/auth/sessions/{listed_session_id}"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(
        resp.status(),
        200,
        "revoking a session the list showed must not 404 just because it rotated since"
    );

    // The successor must be dead. Before the fix it rotated happily.
    let (status, body) = rotate(refresh_one.clone()).await;
    assert_eq!(
        status, 401,
        "the rotated successor survived a revocation the owner was told succeeded: {body}"
    );

    // And it must stay dead once the 75-minute access-token entry has gone,
    // which is the window the old behaviour recovered in.
    sqlx::query("DELETE FROM access_token_revocations WHERE subject_id = $1")
        .bind(family)
        .execute(&pool)
        .await
        .unwrap();
    let (status, body) = rotate(refresh_one).await;
    assert_eq!(
        status, 401,
        "the family came back once the access-token revocation expired: {body}"
    );

    // The durable verdict is what makes that true, and it is scoped to one family.
    let recorded = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM revoked_refresh_families WHERE user_id = $1 AND family_id = $2",
    )
    .bind(user_uuid)
    .bind(family)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(recorded, 1);

    // A second sign-in is a different family and must be unaffected.
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/mobile/login")
        .set_json(json!({ "email": "revoke@mailbox.dev", "password": "Pass1234" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200, "an unrelated sign-in must still work");
    let fresh: Value = actix_test::read_body_json(resp).await;
    let (status, body) = rotate(fresh["refresh_token"].as_str().unwrap().to_string()).await;
    assert_eq!(
        status, 200,
        "revoking one session must not touch another: {body}"
    );
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_an_email_change_answers_alike_whether_the_address_is_taken() {
    // A 409 for a registered address, given before the cooldown, let any
    // signed-in account test addresses one by one.
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (access, _, changer_id) = register_user(
        &app,
        "addressprober",
        "addressprober@mailbox.dev",
        "Pass1234",
    )
    .await;
    register_user(
        &app,
        "addressholder",
        "addressholder@mailbox.dev",
        "Pass1234",
    )
    .await;

    let change_email = |new_email: &str| {
        actix_test::TestRequest::post()
            .uri("/api/auth/email/change")
            .insert_header(("Authorization", format!("Bearer {access}")))
            .peer_addr(peer_addr())
            .set_json(json!({
                "current_password": "Pass1234",
                "new_email": new_email,
            }))
            .to_request()
    };
    let answer = |resp: actix_web::dev::ServiceResponse<_>| async move {
        let status = resp.status();
        let body = actix_test::read_body(resp).await;
        (status, String::from_utf8(body.to_vec()).unwrap())
    };
    let end_cooldown = || async {
        sqlx::query(
            "UPDATE email_change_tokens SET created_at = NOW() - INTERVAL '1 hour' WHERE user_id = $1",
        )
        .bind(Uuid::parse_str(&changer_id).unwrap())
        .execute(&pool)
        .await
        .unwrap();
    };

    let taken =
        answer(actix_test::call_service(&app, change_email("addressholder@mailbox.dev")).await)
            .await;
    end_cooldown().await;
    let free =
        answer(actix_test::call_service(&app, change_email("nobody-yet@mailbox.dev")).await).await;

    assert_eq!(free.0, 200, "{}", free.1);
    assert_eq!(
        taken, free,
        "a taken address must be answered like a free one"
    );

    // The cooldown comes before the lookup, for a taken address too.
    let again =
        answer(actix_test::call_service(&app, change_email("addressholder@mailbox.dev")).await)
            .await;
    assert_eq!(again.0, 429, "{}", again.1);

    // And the address stays with its owner.
    let owner: String = sqlx::query_scalar("SELECT username FROM users WHERE email = $1")
        .bind("addressholder@mailbox.dev")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(owner, "addressholder");
}

#[actix_web::test]
#[ignore = "requires test DB"]
async fn test_staff_like_usernames_cannot_be_registered_or_taken_later() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    for (username, email) in [
        ("Admin", "admin@mailbox.dev"),
        ("vazute_team", "vt@mailbox.dev"),
    ] {
        let req = actix_test::TestRequest::post()
            .uri("/api/auth/register")
            .peer_addr(peer_addr())
            .set_json(json!({
                "username": username,
                "email": email,
                "password": "Pass1234",
                "accepted_terms": true,
                "confirmed_minimum_age": true
            }))
            .to_request();
        let resp = actix_test::call_service(&app, req).await;
        assert_eq!(resp.status(), 400, "registered {username}");
    }

    let (access, _, _) =
        register_user(&app, "plainname", "plainname@mailbox.dev", "Pass1234").await;
    let req = actix_test::TestRequest::patch()
        .uri("/api/users/me")
        .insert_header(("Authorization", format!("Bearer {access}")))
        .peer_addr(peer_addr())
        .set_json(json!({ "username": "Support" }))
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 400);

    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM users WHERE LOWER(username) IN ('admin', 'vazute_team', 'support')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 0);
}

/// Recovering an account must cancel what the old password authorised.
///
/// H03 from the September audit. An attacker holding the old password requests
/// a move of the account's email to their own address and keeps the link. The
/// owner resets their password and signs every device out — the recovery that
/// is supposed to end it. The link was still valid afterwards, so confirming it
/// handed over the address the account recovers through.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn recovering_an_account_cancels_a_pending_email_change() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (token, _, user_id) =
        register_user(&app, "recoveruser", "owner@mailbox.dev", "Pass1234").await;
    let user_uuid = Uuid::parse_str(&user_id).unwrap();

    // The attacker, holding the old password, starts a move to their address.
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/email/change")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({ "current_password": "Pass1234", "new_email": "attacker@mailbox.dev" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200, "the change request should be accepted");

    let pending = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM email_change_tokens WHERE user_id = $1 AND consumed_at IS NULL",
    )
    .bind(user_uuid)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(pending, 1, "a pending change should exist to be cancelled");

    // The owner recovers the account: password reset, sessions revoked.
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/password/forgot")
        .set_json(json!({ "email": "owner@mailbox.dev" }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    // The reset token is delivered by email; the test reads what was stored.
    let reset_token = issue_reset_token(&pool, user_uuid).await;
    let req = actix_test::TestRequest::post()
        .uri("/api/auth/password/reset")
        .set_json(json!({ "token": reset_token, "new_password": "NewPass5678" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200, "the owner's reset should succeed");

    // The link the attacker is holding must now be dead.
    let still_pending = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM email_change_tokens WHERE user_id = $1 AND consumed_at IS NULL",
    )
    .bind(user_uuid)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        still_pending, 0,
        "a pending email change survived the account recovery meant to end the compromise"
    );

    let email = sqlx::query_scalar::<_, String>("SELECT email FROM users WHERE id = $1")
        .bind(user_uuid)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        email, "owner@mailbox.dev",
        "the recovery address must still belong to the owner"
    );
}

/// Changing a password must cancel a reset link already in flight.
///
/// The other direction of the same fault: a link sent to the address being
/// left behind must not outlive the credential change.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn changing_a_password_cancels_a_reset_link_in_flight() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (token, _, user_id) =
        register_user(&app, "inflightuser", "inflight@mailbox.dev", "Pass1234").await;
    let user_uuid = Uuid::parse_str(&user_id).unwrap();

    let reset_token = issue_reset_token(&pool, user_uuid).await;

    let req = actix_test::TestRequest::patch()
        .uri("/api/auth/password")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({ "current_password": "Pass1234", "new_password": "NewPass5678" }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/password/reset")
        .set_json(json!({ "token": reset_token, "new_password": "AnotherPass9" }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_ne!(
        resp.status(),
        200,
        "a reset link issued before the password changed must not still work"
    );
}

/// Changing a password must leave the identity backup untouched.
///
/// M01 from the September audit, and its resolution. The backup used to be
/// sealed under the password as well as the recovery code, so a password change
/// had to carry a fresh envelope with it — the change revokes the token a
/// follow-up call would have needed, and both clients were making that call and
/// swallowing its failure. Nothing is derived from the password any more, so
/// there is nothing left to re-seal and nothing left to get wrong.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn changing_a_password_leaves_the_key_backup_alone() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "resealuser", "reseal@mailbox.dev", "Pass1234").await;
    let user_uuid = Uuid::parse_str(&user_id).unwrap();

    let req = actix_test::TestRequest::put()
        .uri("/api/encryption/keys")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(publish_keys_body(&"1".repeat(64)))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    let sealed_before = sqlx::query_scalar::<_, Vec<u8>>(
        "SELECT recovery_wrapped_key FROM user_key_backups WHERE user_id = $1",
    )
    .bind(user_uuid)
    .fetch_one(&pool)
    .await
    .unwrap();

    // An envelope is not accepted any more. `deny_unknown_fields` refuses the
    // field outright, which is what makes an old client fail loudly instead of
    // believing it re-sealed something.
    let req = actix_test::TestRequest::patch()
        .uri("/api/auth/password")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({
            "current_password": "Pass1234",
            "new_password": "NewPass5678",
            "key_backup": {
                "password_wrapped_key": "ab".repeat(48),
                "password_kdf_salt": "cd".repeat(16),
                "password_kdf": { "memory_kib": 65536, "iterations": 3, "parallelism": 1 },
            }
        }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 400);

    let req = actix_test::TestRequest::patch()
        .uri("/api/auth/password")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({
            "current_password": "Pass1234",
            "new_password": "NewPass5678",
        }))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200, "the password change should succeed");

    let sealed_after = sqlx::query_scalar::<_, Vec<u8>>(
        "SELECT recovery_wrapped_key FROM user_key_backups WHERE user_id = $1",
    )
    .bind(user_uuid)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        sealed_before, sealed_after,
        "a password change must not touch a key it has no part in sealing"
    );

    // And the sessions really are gone, which is why a follow-up call could
    // never have re-sealed anything in the first place.
    let live = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM refresh_tokens WHERE user_id = $1 AND revoked_at IS NULL",
    )
    .bind(user_uuid)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(live, 0);
}

/// Replacing the key backup must cost more than a stolen access token.
///
/// M16. The route validated the shape of the blob and nothing else, so any live
/// token could overwrite the only copy a password can open — sabotaging
/// restoration for an account whose identity it never held.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn replacing_the_key_backup_needs_the_account_password() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "backupuser", "backup@mailbox.dev", "Pass1234").await;
    let user_uuid = Uuid::parse_str(&user_id).unwrap();

    let req = actix_test::TestRequest::put()
        .uri("/api/encryption/keys")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(publish_keys_body(&"1".repeat(64)))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    let original = sqlx::query_scalar::<_, Vec<u8>>(
        "SELECT recovery_wrapped_key FROM user_key_backups WHERE user_id = $1",
    )
    .bind(user_uuid)
    .fetch_one(&pool)
    .await
    .unwrap();

    let sabotage = json!({
        "recovery_wrapped_key": "ff".repeat(48),
        "recovery_kdf_salt": "ee".repeat(16),
        "recovery_kdf": { "memory_kib": 65536, "iterations": 3, "parallelism": 1 },
    });

    // A live token and no password: this used to succeed.
    let req = actix_test::TestRequest::put()
        .uri("/api/encryption/keys/backup")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(sabotage.clone())
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_ne!(
        resp.status(),
        204,
        "a stolen access token must not be able to replace the key backup"
    );

    // A wrong password is refused too, so the check is the password and not the
    // presence of the field.
    let mut wrong = sabotage.clone();
    wrong["current_password"] = json!("AttackerPass9");
    let req = actix_test::TestRequest::put()
        .uri("/api/encryption/keys/backup")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(wrong)
        .peer_addr(peer_addr())
        .to_request();
    assert_ne!(actix_test::call_service(&app, req).await.status(), 204);

    // Nothing was written by either attempt.
    let after = sqlx::query_scalar::<_, Vec<u8>>(
        "SELECT recovery_wrapped_key FROM user_key_backups WHERE user_id = $1",
    )
    .bind(user_uuid)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        original, after,
        "a refused request still changed the backup"
    );

    // With the password, the owner can still rotate it.
    let mut allowed = sabotage;
    allowed["current_password"] = json!("Pass1234");
    let req = actix_test::TestRequest::put()
        .uri("/api/encryption/keys/backup")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(allowed)
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 204);
}

/// The public avatar route has to reach the keys uploads actually write.
///
/// Uploads moved to `avatars/{user}/{nonce}.ext` so a private profile's avatar
/// could not be fetched by anyone who had seen the account id. The route still
/// matched a single path segment, so it stopped matching them entirely: the
/// object was there, the row pointed at it, and the proxy answered an empty 404
/// from the router before any handler ran. Every avatar uploaded after that
/// change was unreachable wherever no separate bucket domain is configured.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn the_avatar_route_reaches_both_key_shapes() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    // Neither object exists and storage is not configured in tests, so the
    // interesting difference is not the status but whether a handler ran at
    // all: the router's own 404 carries no body, and every handler here answers
    // with a JSON error.
    for uri in [
        // What earlier uploads wrote, still referenced by rows nobody replaced.
        "/api/assets/avatars/11111111-1111-4111-8111-111111111111.jpg",
        // What uploads write now.
        "/api/assets/avatars/11111111-1111-4111-8111-111111111111\
         /22222222-2222-4222-8222-222222222222.jpg",
    ] {
        let uri: String = uri.split_whitespace().collect();
        let req = actix_test::TestRequest::get()
            .uri(&uri)
            .peer_addr(peer_addr())
            .to_request();
        let resp = actix_test::call_service(&app, req).await;
        let body = actix_test::read_body(resp).await;
        assert!(
            !body.is_empty(),
            "no handler ran for {uri}: the router refused it before the key was ever validated"
        );
    }

    // And the tail match did not open the prefix: a key that is not two UUIDs
    // is still refused.
    for uri in [
        "/api/assets/avatars/11111111-1111-4111-8111-111111111111/../posters/w500/x.jpg",
        "/api/assets/avatars/not-a-uuid/22222222-2222-4222-8222-222222222222.jpg",
        "/api/assets/avatars/11111111-1111-4111-8111-111111111111/a/b.jpg",
    ] {
        let req = actix_test::TestRequest::get()
            .uri(uri)
            .peer_addr(peer_addr())
            .to_request();
        let status = actix_test::call_service(&app, req).await.status();
        assert!(
            status.is_client_error(),
            "{uri} should be refused, got {status}"
        );
    }
}

/// Setting up encryption must not leave behind a copy the server can open.
///
/// H01 from the September audit. The private key was sealed twice — once under
/// the recovery code, once under a key derived from the account password. The
/// password arrives here in plaintext on every sign-in, so the second copy was
/// one this server could open at will, and the product's claim that it cannot
/// read messages was a claim about effort rather than about the protocol.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn publishing_keys_stores_no_copy_the_password_opens() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "onecopy", "onecopy@mailbox.dev", "Pass1234").await;
    let user_uuid = Uuid::parse_str(&user_id).unwrap();

    let req = actix_test::TestRequest::put()
        .uri("/api/encryption/keys")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(publish_keys_body(&"1".repeat(64)))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    let copies: (Option<Vec<u8>>, Vec<u8>) = sqlx::query_as(
        "SELECT password_wrapped_key, recovery_wrapped_key
         FROM user_key_backups WHERE user_id = $1",
    )
    .bind(user_uuid)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        copies.0.is_none(),
        "the copy the account password opens must not be written at all"
    );
    assert_eq!(hex::encode(&copies.1), "ee".repeat(64));

    // And the route refuses to be talked back into writing one: an old client
    // sending the fields it used to send fails loudly rather than silently
    // reinstating what the audit was about.
    let mut old_client = publish_keys_body(&"2".repeat(64));
    old_client["password_wrapped_key"] = json!("cc".repeat(64));
    old_client["password_kdf_salt"] = json!("dd".repeat(16));
    old_client["password_kdf"] = json!({ "memory_kib": 19456, "iterations": 2, "parallelism": 1 });
    old_client["current_password"] = json!("Pass1234");
    let req = actix_test::TestRequest::put()
        .uri("/api/encryption/keys")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(old_client)
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 400);
}

/// An account that predates the removal keeps its password copy until its owner
/// has a recovery code they have actually saved — and loses it the moment they
/// do.
///
/// Deleting it on deploy would have been the shorter change and the wrong one:
/// somebody who set encryption up and mislaid their recovery code is relying on
/// that copy right now, and taking it away would lock them out of their own
/// history to close a finding they never heard about.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_legacy_password_copy_survives_until_a_new_recovery_code_is_saved() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "legacycopy", "legacy@mailbox.dev", "Pass1234").await;
    let user_uuid = Uuid::parse_str(&user_id).unwrap();

    let req = actix_test::TestRequest::put()
        .uri("/api/encryption/keys")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(publish_keys_body(&"1".repeat(64)))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    // What such an account looks like: written by a client from before the
    // change, which no route can produce any more.
    sqlx::query(
        "UPDATE user_key_backups SET
            password_wrapped_key = $2, password_kdf_salt = $3,
            password_kdf_memory_kib = 19456, password_kdf_iterations = 2,
            password_kdf_parallelism = 1
         WHERE user_id = $1",
    )
    .bind(user_uuid)
    .bind(hex::decode("cc".repeat(64)).unwrap())
    .bind(hex::decode("dd".repeat(16)).unwrap())
    .execute(&pool)
    .await
    .unwrap();

    // The client is told the copy is there, which is what makes it offer the
    // password on the restore screen at all.
    let req = actix_test::TestRequest::get()
        .uri("/api/encryption/keys/backup")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let body: Value = actix_test::call_and_read_body_json(&app, req).await;
    assert_eq!(body["password_wrapped_key"], "cc".repeat(64));
    assert_eq!(body["password_kdf"]["iterations"], 2);

    // Saving a new recovery code is the upgrade, and it takes the old copy with
    // it in the same statement.
    let req = actix_test::TestRequest::put()
        .uri("/api/encryption/keys/backup")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({
            "recovery_wrapped_key": "9a".repeat(64),
            "recovery_kdf_salt": "8b".repeat(16),
            "recovery_kdf": { "memory_kib": 19456, "iterations": 2, "parallelism": 1 },
            "current_password": "Pass1234",
        }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 204);

    let req = actix_test::TestRequest::get()
        .uri("/api/encryption/keys/backup")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let body: Value = actix_test::call_and_read_body_json(&app, req).await;
    assert!(
        body["password_wrapped_key"].is_null() && body["password_kdf"].is_null(),
        "the upgrade must leave nothing the account password opens"
    );
    assert_eq!(body["recovery_wrapped_key"], "9a".repeat(64));
}

/// Recovery has to cut the capabilities that do not need a session.
///
/// Found auditing this codebase after the September round, and it is the same
/// shape as H03: an action authorised before the compromise ended surviving the
/// event meant to end it. Changing the password revokes every session and
/// cancels every pending credential token — and left two things untouched.
///
/// The calendar feed URL is a bearer token in a link, answered by a route that
/// never sees a session: whoever held the account kept reading the owner's
/// watchlist and upcoming episodes afterwards. A push registration is the same
/// shape, and kept delivering what the owner was watching to a device the
/// attacker had registered.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn recovery_cuts_the_capabilities_that_outlive_a_session() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "capsurvive", "capsurvive@mailbox.dev", "Pass1234").await;
    let user_uuid = Uuid::parse_str(&user_id).unwrap();

    let req = actix_test::TestRequest::post()
        .uri("/api/calendar/feed")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let feed: Value = actix_test::call_and_read_body_json(&app, req).await;
    let feed_url = feed["feed_url"]
        .as_str()
        .expect("enabling the feed returns its URL");
    let feed_token = feed_url
        .rsplit('/')
        .next()
        .expect("the URL ends in the token")
        .to_string();

    let req = actix_test::TestRequest::put()
        .uri("/api/push/devices")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({
            "expo_push_token": "ExponentPushToken[capsurvive0000000000]",
            "unregister_secret": "b".repeat(64),
            "platform": "android",
            "app_version": "1.2.0",
            "utc_offset_minutes": 0
        }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    // Both work while the account is held. Without this the test could pass by
    // never having armed anything.
    let req = actix_test::TestRequest::get()
        .uri(&format!("/api/calendar/feed/{feed_token}"))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);
    let devices =
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM push_devices WHERE user_id = $1")
            .bind(user_uuid)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(devices, 1);

    let req = actix_test::TestRequest::patch()
        .uri("/api/auth/password")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({ "current_password": "Pass1234", "new_password": "NewPass5678" }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    let req = actix_test::TestRequest::get()
        .uri(&format!("/api/calendar/feed/{feed_token}"))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(
        actix_test::call_service(&app, req).await.status(),
        404,
        "the feed URL still serves the owner's calendar after recovery"
    );

    let devices =
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM push_devices WHERE user_id = $1")
            .bind(user_uuid)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        devices, 0,
        "a device registered before recovery still receives notifications"
    );
}

/// "Sign out everywhere" has to cut them too.
///
/// It is the control an owner reaches for when they think someone else holds
/// the account, and it revoked sessions only. A token held for a moment was
/// enough to mint a feed URL or register a device, and both kept delivering
/// the owner's titles and air dates after the button, with nothing in the
/// security timeline to say a feed had been minted.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn signing_out_everywhere_cuts_the_feed_and_push_devices() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "signoutcaps", "signoutcaps@mailbox.dev", "Pass1234").await;
    let user_uuid = Uuid::parse_str(&user_id).unwrap();

    let req = actix_test::TestRequest::post()
        .uri("/api/calendar/feed")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .insert_header(("User-Agent", "FeedMinter/1.0"))
        .peer_addr(peer_addr())
        .to_request();
    let feed: Value = actix_test::call_and_read_body_json(&app, req).await;
    let feed_token = feed["feed_url"]
        .as_str()
        .expect("enabling the feed returns its URL")
        .rsplit('/')
        .next()
        .unwrap()
        .to_string();

    let req = actix_test::TestRequest::put()
        .uri("/api/push/devices")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({
            "expo_push_token": "ExponentPushToken[signoutcaps000000000]",
            "unregister_secret": "c".repeat(64),
            "platform": "android",
            "app_version": "1.2.0",
            "utc_offset_minutes": 0
        }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    let feed_status = |feed_token: &str| {
        actix_test::TestRequest::get()
            .uri(&format!("/api/calendar/feed/{feed_token}"))
            .peer_addr(peer_addr())
            .to_request()
    };
    let devices = || async {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM push_devices WHERE user_id = $1")
            .bind(user_uuid)
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    // Armed, so the test cannot pass by never having had either.
    assert_eq!(
        actix_test::call_service(&app, feed_status(&feed_token))
            .await
            .status(),
        200
    );
    assert_eq!(devices().await, 1);

    let req = actix_test::TestRequest::get()
        .uri("/api/auth/security-activity")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let events: Value = actix_test::call_and_read_body_json(&app, req).await;
    let minted = events
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["event_type"] == "calendar_feed_enabled")
        .unwrap_or_else(|| panic!("minting a feed is in the timeline: {events}"));
    assert_eq!(minted["user_agent"], "FeedMinter/1.0");

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/sessions/logout-all")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert!(actix_test::call_service(&app, req)
        .await
        .status()
        .is_success());

    assert_eq!(
        actix_test::call_service(&app, feed_status(&feed_token))
            .await
            .status(),
        404,
        "the feed URL still serves the calendar after signing out everywhere"
    );
    assert_eq!(
        devices().await,
        0,
        "a device registered before signing out everywhere still receives notifications"
    );
}

/// Turning the feed off is in the timeline too, and only when it was on.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn disabling_the_calendar_feed_is_recorded_once() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, _) =
        register_user(&app, "feedtoggler", "feedtoggler@mailbox.dev", "Pass1234").await;

    let call = |method: actix_web::http::Method| {
        actix_test::TestRequest::default()
            .method(method)
            .uri("/api/calendar/feed")
            .insert_header(("Authorization", format!("Bearer {token}")))
            .peer_addr(peer_addr())
            .to_request()
    };
    use actix_web::http::Method;
    assert_eq!(
        actix_test::call_service(&app, call(Method::POST))
            .await
            .status(),
        200
    );
    assert_eq!(
        actix_test::call_service(&app, call(Method::DELETE))
            .await
            .status(),
        200
    );
    assert_eq!(
        actix_test::call_service(&app, call(Method::DELETE))
            .await
            .status(),
        200
    );

    let req = actix_test::TestRequest::get()
        .uri("/api/auth/security-activity")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let events: Value = actix_test::call_and_read_body_json(&app, req).await;
    let count = |kind: &str| {
        events
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event["event_type"] == kind)
            .count()
    };
    assert_eq!(count("calendar_feed_enabled"), 1, "{events}");
    assert_eq!(count("calendar_feed_disabled"), 1, "{events}");
}

/// The link-preview routes have to carry a budget like everything else.
///
/// Found auditing this codebase after the September round. They are public,
/// unauthenticated, and each runs a query — and they sit outside `/api`, which
/// is the scope the shared limiter wraps, so they had none. The vhost locations
/// that rewrite here carry no `limit_req` either, and the crawler test they
/// gate on is a `User-Agent` header anyone can send.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn the_unfurl_routes_are_rate_limited() {
    let pool = setup_pool().await;
    clean_db(&pool).await;

    // A budget small enough to exhaust in a test, applied the way production
    // applies the shared one.
    let limiter =
        cinetrack::middleware::rate_limit::RateLimitConfig::new(1, 2).expect("a valid tiny budget");
    let app = actix_test::init_service(
        actix_web::App::new()
            .app_data(actix_web::web::Data::new(pool.clone()))
            .configure(|cfg| cinetrack::routes::unfurl::configure_rate_limited(cfg, &limiter)),
    )
    .await;

    let mut statuses = vec![];
    for _ in 0..8 {
        let req = actix_test::TestRequest::get()
            .uri("/unfurl/media/550")
            .peer_addr(peer_addr())
            .to_request();
        statuses.push(actix_test::call_service(&app, req).await.status().as_u16());
    }

    assert!(
        statuses.contains(&429),
        "eight unauthenticated preview requests from one address were all served: {statuses:?}"
    );
}

/// An import that never finished must not cost somebody the feature.
///
/// Found auditing this codebase after the September round. An import runs in a
/// spawned task and the row that says so is all the next request consults. A
/// restart takes the task and leaves the row `running`; so does a completion
/// write that fails, which the code discarded without logging. The partial
/// unique index permits one non-failed job per account, so either way that
/// member could never start another import — no sweep, no timeout, no operator
/// command, and the only way out was editing the table by hand.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn an_interrupted_import_does_not_block_the_account_for_ever() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (_token, _, user_id) =
        register_user(&app, "stuckjob", "stuckjob@mailbox.dev", "Pass1234").await;
    let uuid = Uuid::parse_str(&user_id).unwrap();

    let admit = |pool: PgPool, uuid: Uuid| async move {
        sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO import_jobs (user_id, status) VALUES ($1, 'pending')
             ON CONFLICT DO NOTHING RETURNING id",
        )
        .bind(uuid)
        .fetch_optional(&pool)
        .await
        .unwrap()
    };

    // What a restart leaves behind.
    sqlx::query(
        "INSERT INTO import_jobs (user_id, status, created_at, updated_at)
         VALUES ($1, 'running', NOW(), NOW())",
    )
    .bind(uuid)
    .execute(&pool)
    .await
    .unwrap();
    assert!(
        admit(pool.clone(), uuid).await.is_none(),
        "the reservation should be held while a job looks live"
    );

    // Startup knows better: nothing is running in a process that just began.
    let released = cinetrack::services::importer::release_interrupted_jobs(&pool)
        .await
        .unwrap();
    assert_eq!(released, 1);
    let recovered = admit(pool.clone(), uuid).await;
    assert!(
        recovered.is_some(),
        "the account is still locked out after a restart"
    );
    sqlx::query("DELETE FROM import_jobs WHERE user_id = $1")
        .bind(uuid)
        .execute(&pool)
        .await
        .unwrap();

    // The other way in: a completion write lost inside a process that keeps
    // running. Age is the only thing that distinguishes it from healthy work.
    sqlx::query(
        "INSERT INTO import_jobs (user_id, status, created_at, updated_at)
         VALUES ($1, 'running', NOW() - INTERVAL '2 days', NOW() - INTERVAL '2 days')",
    )
    .bind(uuid)
    .execute(&pool)
    .await
    .unwrap();
    assert!(admit(pool.clone(), uuid).await.is_none());

    let released = cinetrack::services::importer::release_stale_jobs(&pool, uuid)
        .await
        .unwrap();
    assert_eq!(released, 1);
    assert!(
        admit(pool.clone(), uuid).await.is_some(),
        "a job abandoned two days ago still holds the reservation"
    );

    // And a job that is merely young is left alone, or this would cancel work
    // that is still running.
    sqlx::query("DELETE FROM import_jobs WHERE user_id = $1")
        .bind(uuid)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO import_jobs (user_id, status) VALUES ($1, 'running')")
        .bind(uuid)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        cinetrack::services::importer::release_stale_jobs(&pool, uuid)
            .await
            .unwrap(),
        0,
        "a running import was cancelled while it was still working"
    );
}

/// A NUL byte in a text field is a bad request, not a server error.
///
/// Found auditing this codebase after the September round, by pushing hostile
/// text through every field that stores it. Postgres refuses a NUL byte in
/// text, so the value reached the database and failed there — and the route
/// answered 500 for input the caller had sent.
///
/// Nothing is exposed by it. What it costs is the server-error rate the alerts
/// watch: somebody pasting text with a stray byte moves a signal that is
/// supposed to mean the service is broken.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_nul_byte_in_text_is_refused_rather_than_crashing() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, _) = register_user(&app, "nulbyte", "nulbyte@mailbox.dev", "Pass1234").await;

    let hostile = "before\u{0000}after";

    let req = actix_test::TestRequest::patch()
        .uri("/api/users/me")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({ "bio": hostile }))
        .peer_addr(peer_addr())
        .to_request();
    let status = actix_test::call_service(&app, req).await.status();
    assert_eq!(
        status, 400,
        "a NUL byte in a bio answered {status}; it reached the database and failed there"
    );

    let req = actix_test::TestRequest::post()
        .uri("/api/lists")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({ "name": hostile }))
        .peer_addr(peer_addr())
        .to_request();
    let status = actix_test::call_service(&app, req).await.status();
    assert_eq!(status, 400, "a NUL byte in a list name answered {status}");

    // And ordinary text still works, so this is not refusing everything.
    let req = actix_test::TestRequest::post()
        .uri("/api/lists")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({ "name": "an ordinary list" }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 201);
}

/// A day is the member's day, not Greenwich's.
///
/// Found auditing this codebase after the September round, checking whether the
/// numbers people see every day are right. Every date in the statistics came
/// from `AT TIME ZONE 'UTC'`, so a watch belonged to the day it was in
/// Greenwich. In Bucharest — where this application is used — that is wrong in
/// a way anyone can see: watching at 23:30 and again at 00:30 the next night is
/// two evenings, and both were filed as one. One square on the year heatmap
/// instead of two, and a streak broken while its owner believed it was intact.
///
/// The offset arrives per request, the way the calendar already takes `today`,
/// because it changes twice a year and only the client knows it.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn statistics_are_bucketed_by_the_members_own_day() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "localday", "localday@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();
    let media_id = seed_show_with_episodes(&pool, "Local Day Show", &[]).await;

    // 23:30 on 10 August and 00:30 on 11 August, Europe/Bucharest (UTC+3).
    for stamp in ["2026-08-10 20:30:00+00", "2026-08-10 21:30:00+00"] {
        sqlx::query(
            "INSERT INTO watch_history (user_id, media_id, watched_at)
             VALUES ($1, $2, $3::timestamptz)",
        )
        .bind(user_id)
        .bind(media_id)
        .bind(stamp)
        .execute(&pool)
        .await
        .unwrap();
    }

    let heatmap = |offset: Option<i32>| {
        let app = &app;
        let token = token.clone();
        async move {
            let uri = match offset {
                Some(minutes) => {
                    format!("/api/stats/me/heatmap?year=2026&utc_offset_minutes={minutes}")
                }
                None => "/api/stats/me/heatmap?year=2026".to_string(),
            };
            let req = actix_test::TestRequest::get()
                .uri(&uri)
                .insert_header(("Authorization", format!("Bearer {token}")))
                .peer_addr(peer_addr())
                .to_request();
            let days: Value = actix_test::call_and_read_body_json(app, req).await;
            days.as_array()
                .map(|all| {
                    all.iter()
                        .filter(|day| day["count"].as_i64().unwrap_or(0) > 0)
                        .map(|day| {
                            (
                                day["date"].as_str().unwrap_or_default().to_string(),
                                day["count"].as_i64().unwrap_or(0),
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        }
    };

    // Without an offset, the old behaviour: one day, both watches.
    assert_eq!(
        heatmap(None).await,
        vec![("2026-08-10".to_string(), 2)],
        "UTC bucketing changed; this test no longer contrasts anything"
    );

    // With the member's own offset, the two evenings they actually had.
    assert_eq!(
        heatmap(Some(180)).await,
        vec![("2026-08-10".to_string(), 1), ("2026-08-11".to_string(), 1),],
        "two local evenings were still filed as one day"
    );

    // A hostile offset cannot move history into another year.
    assert_eq!(
        heatmap(Some(999_999)).await,
        vec![("2026-08-10".to_string(), 2)],
        "an out-of-range offset was accepted"
    );
}

/// A bad answer from TMDB must not take anyone's history with it.
///
/// The catalogue repair job runs unattended on cron and prunes episodes the
/// provider has stopped listing. That is the only place in this service where
/// an external answer deletes rows, and the sweep has no integration coverage
/// at all — so the two properties that stand between a provider hiccup and lost
/// history are pinned here directly, on the statement that does the deleting.
///
/// Not through the job: reaching it needs a TMDB stub this suite does not have,
/// and the guard is what matters rather than the walk that calls it.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn the_catalogue_prune_spares_an_empty_answer_and_anything_watched() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (_, _, user_id) = register_user(&app, "pruned", "pruned@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();

    let media_id = seed_show_with_episodes(
        &pool,
        "Prune Show",
        &[(1, 1, None), (1, 2, None), (1, 3, None)],
    )
    .await;
    let season_id = sqlx::query_scalar::<_, Uuid>("SELECT id FROM seasons WHERE media_id = $1")
        .bind(media_id)
        .fetch_one(&pool)
        .await
        .unwrap();

    // Episode 3 is one somebody has actually watched.
    let watched = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM episodes WHERE season_id = $1 AND episode_number = 3",
    )
    .bind(season_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO watch_history (user_id, media_id, episode_id, watched_at)
         VALUES ($1, $2, $3, NOW())",
    )
    .bind(user_id)
    .bind(media_id)
    .bind(watched)
    .execute(&pool)
    .await
    .unwrap();

    let prune = |live: Vec<i32>| {
        let pool = pool.clone();
        async move {
            sqlx::query(
                r#"DELETE FROM episodes e
                WHERE e.season_id = $1
                  AND e.episode_number <> ALL($2)
                  AND NOT EXISTS (SELECT 1 FROM watch_history w WHERE w.episode_id = e.id)
                  AND NOT EXISTS (SELECT 1 FROM episode_plans p WHERE p.episode_id = e.id)
                  AND NOT EXISTS (SELECT 1 FROM episode_reactions r WHERE r.episode_id = e.id)"#,
            )
            .bind(season_id)
            .bind(&live)
            .execute(&pool)
            .await
            .unwrap()
            .rows_affected()
        }
    };

    let remaining = |pool: PgPool| async move {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM episodes WHERE season_id = $1")
            .bind(season_id)
            .fetch_one(&pool)
            .await
            .unwrap()
    };

    // The provider says the season now has only episode 1. Episode 2 goes;
    // episode 3 stays, because somebody watched it.
    assert_eq!(prune(vec![1]).await, 1);
    assert_eq!(
        remaining(pool.clone()).await,
        2,
        "an episode somebody had watched was pruned"
    );
    assert!(
        sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM episodes WHERE id = $1)")
            .bind(watched)
            .fetch_one(&pool)
            .await
            .unwrap(),
        "the watched episode is gone, and its history now points at nothing"
    );

    // And the case the caller guards separately: an empty answer is a provider
    // hiccup, not an instruction to empty the season. Asserted here so the
    // statement is never reached with one by a later change.
    assert_eq!(
        prune(Vec::new()).await,
        1,
        "with no guard above it, an empty answer deletes everything prunable"
    );
}

/// Exports have to be refused before they exhaust the process.
///
/// The remaining half of M11, found by measuring rather than reading. Imports
/// and object reads were bounded in the September round; an export materialises
/// whole collections as JSON and was not. Eight at once, on an account with
/// sixty thousand history rows, peaked at 693 MiB against a 512 MiB container
/// — the whole API dying, for everyone, because one member pressed a button
/// twice. Sixty thousand is well under the hundred thousand an account may
/// hold.
///
/// With the bound: 202 MiB, and the requests beyond it answered rather than
/// dropped. `bench/memory_under_load.sh` reproduces both numbers.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn concurrent_exports_are_refused_rather_than_run_together() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, _) = register_user(&app, "exporter", "exporter@mailbox.dev", "Pass1234").await;

    // The slots are process-wide, so they have to be held to observe the
    // refusal — the same shape the import suite uses.
    let held = cinetrack::routes::users::export_slots()
        .try_acquire_many_owned(2)
        .expect("both export slots are free at the start of this test");

    let req = actix_test::TestRequest::post()
        .uri("/api/users/me/export")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({ "password": "Pass1234" }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(
        actix_test::call_service(&app, req).await.status(),
        429,
        "an export ran while both slots were taken"
    );

    drop(held);

    // And with a slot free it works, so the guard is not simply refusing
    // everything.
    let req = actix_test::TestRequest::post()
        .uri("/api/users/me/export")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({ "password": "Pass1234" }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);
}

/// Watching something a second time has to be sayable.
///
/// The model always allowed it — no unique constraint, and the TV Time import
/// brings rewatches in — but nothing in the API could add one. "Watched" is
/// idempotent by design: it answers `already_watched` and writes nothing, which
/// is right for a double tap and useless for somebody who has genuinely seen it
/// again. So there was no way to say it for an episode, a season or a series.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_second_viewing_can_be_recorded_at_every_level() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, user_id) =
        register_user(&app, "rewatcher", "rewatch@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();

    let yesterday = chrono::Utc::now().date_naive() - chrono::Duration::days(1);
    let media_id = seed_show_with_episodes(
        &pool,
        "Rewatch Show",
        &[(1, 1, Some(yesterday)), (1, 2, Some(yesterday))],
    )
    .await;
    let tmdb_id = sqlx::query_scalar::<_, i32>("SELECT tmdb_id FROM media WHERE id = $1")
        .bind(media_id)
        .fetch_one(&pool)
        .await
        .unwrap();

    let plays = |pool: PgPool, episode_number: i32| async move {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM watch_history wh
             JOIN episodes e ON e.id = wh.episode_id
             WHERE wh.user_id = $1 AND e.episode_number = $2",
        )
        .bind(user_id)
        .bind(episode_number)
        .fetch_one(&pool)
        .await
        .unwrap()
    };

    let post = |uri: String| {
        let app = &app;
        let token = token.clone();
        async move {
            let req = actix_test::TestRequest::post()
                .uri(&uri)
                .insert_header(("Authorization", format!("Bearer {token}")))
                .peer_addr(peer_addr())
                .to_request();
            actix_test::call_service(app, req).await.status()
        }
    };

    // A first viewing of the season, the ordinary way.
    assert!(post(format!("/api/history/tv/{tmdb_id}/seasons/1/watched"))
        .await
        .is_success());
    assert_eq!(plays(pool.clone(), 1).await, 1);

    // Pressing it again changes nothing — that is what makes it safe for a
    // double tap, and why it cannot serve as the rewatch button.
    assert!(post(format!("/api/history/tv/{tmdb_id}/seasons/1/watched"))
        .await
        .is_success());
    assert_eq!(plays(pool.clone(), 1).await, 1);

    // One episode again.
    assert!(post(format!(
        "/api/history/tv/{tmdb_id}/seasons/1/episodes/1/rewatch"
    ))
    .await
    .is_success());
    assert_eq!(plays(pool.clone(), 1).await, 2);
    assert_eq!(
        plays(pool.clone(), 2).await,
        1,
        "the rest of the season moved"
    );

    // The whole season again.
    assert!(post(format!("/api/history/tv/{tmdb_id}/seasons/1/rewatch"))
        .await
        .is_success());
    assert_eq!(plays(pool.clone(), 1).await, 3);
    assert_eq!(plays(pool.clone(), 2).await, 2);

    // The whole series again.
    assert!(post(format!("/api/history/tv/{tmdb_id}/rewatch"))
        .await
        .is_success());
    assert_eq!(plays(pool.clone(), 1).await, 4);
    assert_eq!(plays(pool.clone(), 2).await, 3);

    // And the count the interface shows: how many times the season has been
    // seen all the way through, which is the fewest plays any episode of it
    // has — not the most, or one favourite would speak for the season.
    let req = actix_test::TestRequest::get()
        .uri(&format!("/api/history/tv/{tmdb_id}/progress"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .peer_addr(peer_addr())
        .to_request();
    let progress: Value = actix_test::call_and_read_body_json(&app, req).await;
    assert_eq!(progress[0]["complete_passes"], 3);
    assert_eq!(progress[0]["watched_count"], 2);
}

/// Watch time has to count a second viewing, and count it once.
///
/// Checked by hand rather than by trusting the query: the total is assembled
/// from history plus a fill for shows marked complete without ticking every
/// episode, and a rewatch touches both halves. Coverage counts distinct
/// episodes, so a repeat must not shrink the fill; the history sum counts
/// events, so a repeat must appear there.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn watch_time_counts_a_second_viewing_exactly_once() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, _) = register_user(&app, "hours", "hours@mailbox.dev", "Pass1234").await;

    let yesterday = chrono::Utc::now().date_naive() - chrono::Duration::days(1);
    let media_id = seed_show_with_episodes(
        &pool,
        "Runtime Show",
        &[
            (1, 1, Some(yesterday)),
            (1, 2, Some(yesterday)),
            (1, 3, Some(yesterday)),
        ],
    )
    .await;
    // Thirty minutes each, so the arithmetic is checkable in the head.
    sqlx::query("UPDATE episodes SET runtime_minutes = 30 WHERE season_id IN (SELECT id FROM seasons WHERE media_id = $1)")
        .bind(media_id)
        .execute(&pool)
        .await
        .unwrap();
    let tmdb_id = sqlx::query_scalar::<_, i32>("SELECT tmdb_id FROM media WHERE id = $1")
        .bind(media_id)
        .fetch_one(&pool)
        .await
        .unwrap();

    let hours = |pool: PgPool| {
        let app = &app;
        let token = token.clone();
        async move {
            let _ = pool;
            let req = actix_test::TestRequest::get()
                .uri("/api/stats/me")
                .insert_header(("Authorization", format!("Bearer {token}")))
                .peer_addr(peer_addr())
                .to_request();
            let stats: Value = actix_test::call_and_read_body_json(app, req).await;
            (
                stats["total_hours"].as_f64().unwrap_or(-1.0),
                stats["total_episodes"].as_i64().unwrap_or(-1),
            )
        }
    };

    let post = |uri: String| {
        let app = &app;
        let token = token.clone();
        async move {
            let req = actix_test::TestRequest::post()
                .uri(&uri)
                .insert_header(("Authorization", format!("Bearer {token}")))
                .peer_addr(peer_addr())
                .to_request();
            actix_test::call_service(app, req).await.status()
        }
    };

    // Three episodes, thirty minutes each.
    assert!(post(format!("/api/history/tv/{tmdb_id}/seasons/1/watched"))
        .await
        .is_success());
    assert_eq!(hours(pool.clone()).await, (1.5, 3));

    // Seen again: six viewings, three hours. Not nine — the fill for a
    // completed show must not be added on top of history that already covers
    // it — and not still three, which is what counting distinct episodes here
    // would give.
    assert!(post(format!("/api/history/tv/{tmdb_id}/seasons/1/rewatch"))
        .await
        .is_success());
    assert_eq!(hours(pool.clone()).await, (3.0, 6));

    // And one more episode on its own.
    assert!(post(format!(
        "/api/history/tv/{tmdb_id}/seasons/1/episodes/1/rewatch"
    ))
    .await
    .is_success());
    assert_eq!(hours(pool.clone()).await, (3.5, 7));
}

/// The same rule about unaired episodes, whichever route is used.
///
/// L02 from the September audit. The calendar and season routes refuse an
/// episode that has not aired; the generic `POST /history` did not, so the
/// invariant held or not depending on which endpoint a client called. A future
/// episode logged as watched feeds statistics, streaks and badges computed from
/// this table.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn logging_history_refuses_an_episode_that_has_not_aired() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (token, _, _) = register_user(&app, "airuser", "air@mailbox.dev", "Pass1234").await;

    let media_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO media (tmdb_id, media_type, title, status)
        VALUES (690001, 'tv', 'Airing Show', 'Returning Series') RETURNING id"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let season_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO seasons (media_id, season_number) VALUES ($1, 1) RETURNING id",
    )
    .bind(media_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let episode = |number: i32, air_date: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, Uuid>(
                r#"INSERT INTO episodes (season_id, episode_number, air_date)
                VALUES ($1, $2, $3::date) RETURNING id"#,
            )
            .bind(season_id)
            .bind(number)
            .bind(air_date)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let aired = episode(1, "2020-01-01").await;
    let unaired = episode(2, "2999-01-01").await;

    let log = |episode_id: Uuid| {
        let app = &app;
        let token = token.clone();
        async move {
            let req = actix_test::TestRequest::post()
                .uri("/api/history")
                .insert_header(("Authorization", format!("Bearer {token}")))
                .set_json(json!({ "media_id": media_id, "episode_id": episode_id }))
                .peer_addr(peer_addr())
                .to_request();
            actix_test::call_service(app, req).await.status()
        }
    };

    assert!(
        log(aired).await.is_success(),
        "an episode that has aired must still be loggable"
    );
    assert_eq!(
        log(unaired).await,
        400,
        "the generic route logged an episode that has not aired"
    );

    // And nothing was written for it, so statistics cannot pick it up.
    let logged =
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM watch_history WHERE episode_id = $1")
            .bind(unaired)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(logged, 0);
}

/// A lock must not be extendable by somebody who never knew the password.
///
/// M08 from the September audit. Every failed attempt against an already-locked
/// account moved the unlock time forward, so anyone who knew the address could
/// hold the owner out indefinitely at one wrong guess every quarter of an hour
/// — the owner's password was never wrong, and email recovery was the only way
/// back. Escalation replaces extension: each consecutive lock lasts twice as
/// long, so expiry still does not hand out an endless series of fresh guesses.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_locked_account_cannot_be_held_locked_by_more_wrong_guesses() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (_, _, user_id) = register_user(&app, "lockuser", "lock@mailbox.dev", "Pass1234").await;
    let user_uuid = Uuid::parse_str(&user_id).unwrap();

    let attempt = |password: &'static str| {
        let app = &app;
        async move {
            let req = actix_test::TestRequest::post()
                .uri("/api/auth/login")
                .set_json(json!({ "email": "lock@mailbox.dev", "password": password }))
                .peer_addr(peer_addr())
                .to_request();
            actix_test::call_service(app, req).await.status()
        }
    };
    let locked_until = || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, Option<chrono::DateTime<chrono::Utc>>>(
                "SELECT login_locked_until FROM users WHERE id = $1",
            )
            .bind(user_uuid)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };

    for _ in 0..5 {
        attempt("WrongPass1").await;
    }
    let first = locked_until().await.expect("five failures should lock");

    // More guessing while locked must not move the unlock time.
    for _ in 0..5 {
        attempt("WrongPass1").await;
    }
    let after = locked_until().await.expect("still locked");
    assert_eq!(
        first, after,
        "wrong guesses against a locked account pushed the unlock time forward"
    );

    // The escalation level rose once, for the one lock that happened.
    let level = sqlx::query_scalar::<_, i16>("SELECT login_lock_level FROM users WHERE id = $1")
        .bind(user_uuid)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(level, 1);

    // When the lock expires, the next one is longer rather than identical.
    sqlx::query("UPDATE users SET login_locked_until = NOW() - INTERVAL '1 second' WHERE id = $1")
        .bind(user_uuid)
        .execute(&pool)
        .await
        .unwrap();
    for _ in 0..5 {
        attempt("WrongPass1").await;
    }
    let second = locked_until()
        .await
        .expect("a second run should lock again");
    let second_len = second - chrono::Utc::now();
    assert!(
        second_len > chrono::Duration::minutes(20),
        "the second lock was not longer than the first: {second_len}"
    );

    // And the owner, with the right password, is still refused while locked —
    // the lock is real, not a formality.
    assert_eq!(attempt("Pass1234").await, 401);

    // Recovery clears both the lock and the escalation, so a recovered account
    // does not inherit an hour-long lock from the attack it survived.
    sqlx::query(
        "UPDATE users SET login_locked_until = NULL, login_failed_attempts = 0 WHERE id = $1",
    )
    .bind(user_uuid)
    .execute(&pool)
    .await
    .unwrap();
    assert!(attempt("Pass1234").await.is_success());
    let level = sqlx::query_scalar::<_, i16>("SELECT login_lock_level FROM users WHERE id = $1")
        .bind(user_uuid)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(level, 0, "a successful sign-in should end the run");
}

/// An export must carry what an encrypted message actually is.
///
/// M14 from the September audit. The export selected `body`, which is NULL for
/// an encrypted message: every encrypted conversation came out as a list of
/// nulls. Somebody downloading their data before deleting the account got a
/// file that looked complete and held none of their messages.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn the_account_export_carries_encrypted_message_envelopes() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (sender_token, _, sender_id) =
        register_user(&app, "exporter", "exporter@mailbox.dev", "Pass1234").await;
    let (recipient_token, _, recipient_id) =
        register_user(&app, "exportpeer", "exportpeer@mailbox.dev", "Pass1234").await;
    let sender_uuid = Uuid::parse_str(&sender_id).unwrap();
    let recipient_uuid = Uuid::parse_str(&recipient_id).unwrap();
    make_mutual_followers(&pool, sender_uuid, recipient_uuid).await;

    let signer = TestSigner::new();
    publish_signer_keys(&app, &sender_token, &signer, &"a".repeat(64)).await;
    publish_signer_keys(&app, &recipient_token, &TestSigner::new(), &"b".repeat(64)).await;

    let req = actix_test::TestRequest::post()
        .uri("/api/messages/exportpeer")
        .insert_header(("Authorization", format!("Bearer {sender_token}")))
        .set_json(encrypted_body(
            &signer,
            Uuid::new_v4(),
            &sender_id,
            &recipient_id,
        ))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert!(resp.status().is_success(), "the encrypted send should work");

    let req = actix_test::TestRequest::post()
        .uri("/api/users/me/export")
        .insert_header(("Authorization", format!("Bearer {sender_token}")))
        .set_json(json!({ "password": "Pass1234" }))
        .peer_addr(peer_addr())
        .to_request();
    let export: Value = actix_test::call_and_read_body_json(&app, req).await;

    let messages = export["direct_messages"]
        .as_array()
        .expect("the export should list direct messages");
    assert_eq!(messages.len(), 1);
    let message = &messages[0];

    assert_eq!(message["encrypted"], true);
    assert!(
        message["body"].is_null(),
        "an encrypted message has no plaintext column, which is the whole point"
    );

    let envelope = &message["envelope"];
    assert_eq!(envelope["ciphertext"], "11".repeat(64));
    assert_eq!(envelope["nonce"], "22".repeat(12));
    assert_eq!(envelope["sender_ephemeral_key"], "33".repeat(32));
    assert_eq!(envelope["sender_copy"], "66".repeat(48));
    for field in [
        "sender_signing_key",
        "franking_commitment",
        "franking_signature",
    ] {
        assert!(
            envelope[field].is_string(),
            "the export omits {field}, so the message cannot be opened from it"
        );
    }

    // The key that opens it is deliberately absent: one leaked download must not
    // be the whole history.
    let serialised = export.to_string();
    assert!(
        !serialised.contains("password_wrapped_key")
            && !serialised.contains("recovery_wrapped_key"),
        "the export contains the wrapped identity"
    );
}

/// Marking the same episode watched twice at once must leave one row.
///
/// Written for the audit rather than found by it: the dedupe on this path is a
/// check followed by an insert, which is only safe because a per-account
/// advisory lock is taken first. That is the kind of guarantee that reads as
/// true and stops being true when somebody moves a line, so it is asserted by
/// racing it rather than by reading it — with a control that shows the race is
/// real when the lock is not taken.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn concurrent_marks_of_one_episode_leave_one_row() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (_, _, user_id) = register_user(&app, "racer", "racer@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).unwrap();
    let media_id = seed_show_with_episodes(&pool, "Race Show", &[(1, 1, None)]).await;
    let episode_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT e.id FROM episodes e JOIN seasons s ON s.id = e.season_id WHERE s.media_id = $1",
    )
    .bind(media_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    async fn mark(pool: PgPool, user_id: Uuid, media_id: Uuid, episode_id: Uuid, lock: bool) {
        let mut tx = pool.begin().await.unwrap();
        if lock {
            sqlx::query(
                "SELECT pg_advisory_xact_lock(hashtextextended('history-quota:' || $1::text, 0))",
            )
            .bind(user_id)
            .execute(&mut *tx)
            .await
            .unwrap();
        }
        let existing = sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM watch_history
             WHERE user_id = $1 AND media_id = $2 AND episode_id = $3 LIMIT 1",
        )
        .bind(user_id)
        .bind(media_id)
        .bind(episode_id)
        .fetch_optional(&mut *tx)
        .await
        .unwrap();
        if existing.is_none() {
            // Widen the window the same way real work would.
            tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            sqlx::query(
                "INSERT INTO watch_history (user_id, media_id, episode_id, watched_at)
                 VALUES ($1, $2, $3, NOW())",
            )
            .bind(user_id)
            .bind(media_id)
            .bind(episode_id)
            .execute(&mut *tx)
            .await
            .unwrap();
        }
        tx.commit().await.unwrap();
    }

    let count = |pool: PgPool| async move {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM watch_history WHERE user_id = $1")
            .bind(user_id)
            .fetch_one(&pool)
            .await
            .unwrap()
    };

    // The control: without the lock the check-then-insert really does race, so
    // a pass below is the lock working rather than the race never happening.
    let mut unlocked = Vec::new();
    for _ in 0..6 {
        unlocked.push(tokio::spawn(mark(
            pool.clone(),
            user_id,
            media_id,
            episode_id,
            false,
        )));
    }
    for task in unlocked {
        task.await.unwrap();
    }
    let without_lock = count(pool.clone()).await;
    assert!(
        without_lock > 1,
        "the race did not happen, so this test proves nothing about the lock"
    );

    sqlx::query("DELETE FROM watch_history WHERE user_id = $1")
        .bind(user_id)
        .execute(&pool)
        .await
        .unwrap();

    let mut locked = Vec::new();
    for _ in 0..6 {
        locked.push(tokio::spawn(mark(
            pool.clone(),
            user_id,
            media_id,
            episode_id,
            true,
        )));
    }
    for task in locked {
        task.await.unwrap();
    }
    assert_eq!(
        count(pool.clone()).await,
        1,
        "six simultaneous marks of one episode left more than one row"
    );
}

// ── The account export against the schema ──────────────────────────────
//
// "Download my data" has to mean all of it, and nothing keeps it honest: the
// handler reads twenty-odd tables by hand, a new table arrives with its own
// migration, and the export stays exactly as complete as it looks from the
// inside. An audit in September 2026 found two tables that had been missing
// since they were added — `user_badges` and `discovery_dismissals`, both of
// them a member's own data, neither of them a decision anybody had recorded.
//
// So the two sides are compared rather than asserted. The schema names every
// table that holds something belonging to a person; the handler's source names
// every table the export reads. Anything in the first and not the second has to
// be listed below with a reason, and a reason that stops being true is a
// failing test rather than a silent gap.
#[actix_web::test]
#[ignore = "requires test DB: docker compose -f docker-compose.test.yml up -d"]
async fn the_account_export_covers_every_table_holding_member_data() {
    let pool = setup_pool().await;

    // Columns that make a row belong to somebody.
    let owned: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text
         FROM information_schema.columns
         WHERE table_schema = 'public'
           AND column_name IN ('user_id', 'owner_id', 'follower_id',
                               'sender_id', 'recipient_id', 'reporter_id')
         GROUP BY table_name
         ORDER BY table_name",
    )
    .fetch_all(&pool)
    .await
    .expect("read the schema");
    assert!(
        owned.len() > 10,
        "the schema query found {} tables, which means it stopped working",
        owned.len()
    );

    // The export's own source, so this cannot drift from what it really reads.
    let handler = include_str!("../src/routes/users.rs");
    let export = handler
        .split_once("async fn export_account_data")
        .expect("the export handler")
        .1;
    let export = export.split_once("\n}\n").expect("the end of it").0;

    // Held back on purpose. Each is a credential, a token, or internal security
    // state — handing these to whoever holds the download is a risk, not a
    // right, and the account page shows what it can without them.
    let withheld = [
        (
            "email_change_tokens",
            "a live credential for changing the address",
        ),
        ("email_verification_tokens", "a live credential"),
        ("password_reset_tokens", "a live credential"),
        (
            "two_factor_recovery_codes",
            "hashed second factors; exporting them weakens the factor",
        ),
        (
            "revoked_refresh_families",
            "internal revocation state, not member data",
        ),
        (
            "user_key_backups",
            "the wrapped private key; the member already holds the only thing that opens it",
        ),
        (
            "user_identity_keys",
            "public keys the client republishes; nothing here is recoverable from the file",
        ),
        (
            "moderators",
            "a role held over the site, exported through the moderation tools instead",
        ),
    ];

    let mut missing = Vec::new();
    for table in &owned {
        let read = export.contains(&format!("FROM {table}\n"))
            || export.contains(&format!("FROM {table} "))
            || export.contains(&format!("JOIN {table} "));
        if read {
            continue;
        }
        if withheld.iter().any(|(name, _)| name == table) {
            continue;
        }
        missing.push(table.clone());
    }

    assert!(
        missing.is_empty(),
        "these tables hold member data and the account export never reads them: {missing:?}. \
         Add them to the export, or list them in `withheld` with the reason they are held back."
    );

    // A reason nobody has to keep true is worse than no reason, so an entry
    // that no longer names a real table fails too.
    for (name, _) in &withheld {
        assert!(
            owned.iter().any(|table| table == name),
            "`{name}` is listed as deliberately withheld, but no such table holds member data any more"
        );
    }

    pool.close().await;
}

// ── The event-stream cap and the ghosts it used to count ───────────────
//
// `/api/events` bounds how many streams one account may hold. The count comes
// from live broadcast receivers, and the receiver behind a stream the browser
// has already abandoned is not released until this process next tries to write
// to it — one keepalive interval away at most.
//
// So the cap was being compared against a number that includes connections
// nobody holds. With the cap at five and the window at twenty-five seconds, a
// few quick reloads refused the live connection because of the dead ones, and
// the tab sat without live updates until they timed out. Production showed
// sixteen of those refusals in an hour, every one of them on this route and no
// other.
//
// These hold real receivers to stand in for the ghosts, which is exactly what
// the handler counts.
#[actix_web::test]
#[ignore = "requires test DB: docker compose -f docker-compose.test.yml up -d"]
async fn an_event_stream_is_refused_only_once_the_account_is_really_at_the_cap() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;
    let (access_token, _, user_id) =
        register_user(&app, "streamer", "streamer@mailbox.dev", "Pass1234").await;
    let user_id = Uuid::parse_str(&user_id).expect("registered user id");

    let cap = cinetrack::routes::events::max_connections_per_user();

    // One short of the cap: the next stream is still the member's to open.
    let mut held: Vec<_> = (0..cap - 1)
        .map(|_| cinetrack::services::events::subscribe(user_id))
        .collect();
    let req = actix_test::TestRequest::get()
        .uri("/api/events")
        .insert_header(("Authorization", format!("Bearer {access_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let status = actix_test::call_service(&app, req).await.status();
    assert_eq!(
        status, 200,
        "a stream below the cap must be accepted; got {status}"
    );

    // At the cap, it is refused — the bound still exists, which is the point of
    // raising it rather than removing it.
    held.push(cinetrack::services::events::subscribe(user_id));
    while held.len() < cap {
        held.push(cinetrack::services::events::subscribe(user_id));
    }
    let req = actix_test::TestRequest::get()
        .uri("/api/events")
        .insert_header(("Authorization", format!("Bearer {access_token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(
        actix_test::call_service(&app, req).await.status(),
        429,
        "an account genuinely holding {cap} streams must be refused the next one"
    );

    // Dropping them is what a timed-out ghost does, and it must free the slot.
    held.clear();
    cinetrack::services::events::release(user_id);
    let req = actix_test::TestRequest::get()
        .uri("/api/events")
        .insert_header(("Authorization", format!("Bearer {access_token}")))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(
        actix_test::call_service(&app, req).await.status(),
        200,
        "releasing the held streams must let the account open one again"
    );

    pool.close().await;
}

// The cap is only safe while it clears the reconnects a person can make inside
// one detection window. Both numbers are in one file and either can be edited
// alone, so the relationship between them is asserted rather than left in a
// comment — raising the keepalive back to twenty-five seconds without touching
// the cap is exactly the regression that produced the refusals.
#[test]
fn the_stream_cap_leaves_room_for_reconnects_within_one_detection_window() {
    let cap = cinetrack::routes::events::max_connections_per_user();
    let window = cinetrack::routes::events::keepalive_interval();

    assert!(
        window.as_secs() <= 15,
        "a detection window of {}s leaves abandoned streams counted for too long",
        window.as_secs()
    );
    // A person reloading hard manages a few attempts in ten seconds; the cap
    // has to sit well clear of that, not next to it.
    assert!(
        cap >= 8,
        "a cap of {cap} is too close to the reconnects one detection window allows"
    );
}

// ── media.popularity against the inventory it copies ───────────────────
//
// Discovery stopped joining `catalog_external_ids` to read one number and
// reads `media.popularity` instead, filtering on `IS NOT NULL` where it used to
// filter on an inner join plus `adult`/`video`. That substitution is only valid
// while the column agrees with the inventory, so the agreement is asserted
// rather than assumed.
//
// It is also written both ways round on purpose. The first version of this
// change filled the column from a trigger on `media` alone, which was correct
// in production — the inventory is a complete export and always lands first —
// and wrong for anybody writing a fixture, who has no reason to care. Three
// existing tests failed on it. The reconciliation is now two-sided, and this
// pins that: whichever row is written first, the answer is the same.
#[actix_web::test]
#[ignore = "requires test DB: docker compose -f docker-compose.test.yml up -d"]
async fn media_popularity_agrees_with_the_inventory_whichever_lands_first() {
    let pool = setup_pool().await;
    clean_db(&pool).await;

    // Inventory first, then the title — production's order.
    sqlx::query(
        "INSERT INTO catalog_external_ids (media_type, tmdb_id, adult, video, popularity)
         VALUES ('movie', 771001, false, false, 12.5)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO media (tmdb_id, media_type, title, poster_path, metadata_level)
         VALUES (771001, 'movie', 'Inventory First', '/a.jpg', 'detail')",
    )
    .execute(&pool)
    .await
    .unwrap();

    // Asserted here, before any other inventory write, because that is the only
    // moment the insert-side trigger is the thing doing the work. Later in this
    // test the statement-side reconciliation fires and would repair this row
    // anyway — which is exactly how a first version of this assertion passed
    // with the insert trigger dropped, and said nothing.
    //
    // What it stands for: a title hydrated between two nightly syncs. Nothing
    // touches the inventory afterwards, so without this trigger it would sit
    // out of discovery until the next morning.
    let value: Option<f32> =
        sqlx::query_scalar("SELECT popularity FROM media WHERE tmdb_id = 771001")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        value,
        Some(12.5),
        "a title written after its inventory row must get the number at once, \
         without waiting for the next thing to touch the inventory"
    );

    // Title first, then the inventory — a fixture's order, and the one the
    // insert-only trigger got wrong.
    sqlx::query(
        "INSERT INTO media (tmdb_id, media_type, title, poster_path, metadata_level)
         VALUES (771002, 'movie', 'Title First', '/b.jpg', 'detail')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO catalog_external_ids (media_type, tmdb_id, adult, video, popularity)
         VALUES ('movie', 771002, false, false, 34.5)",
    )
    .execute(&pool)
    .await
    .unwrap();

    // Adult and video entries: listed, and still excluded.
    sqlx::query(
        "INSERT INTO media (tmdb_id, media_type, title, poster_path, metadata_level)
         VALUES (771003, 'movie', 'Adult', '/c.jpg', 'detail'),
                (771004, 'movie', 'Video', '/d.jpg', 'detail'),
                (771005, 'movie', 'Unlisted', '/e.jpg', 'detail')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO catalog_external_ids (media_type, tmdb_id, adult, video, popularity)
         VALUES ('movie', 771003, true, false, 99.0),
                ('movie', 771004, false, true, 99.0)",
    )
    .execute(&pool)
    .await
    .unwrap();

    // The whole point, stated once: the column is non-NULL for exactly the rows
    // the old inner join would have kept.
    let disagreeing: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)
         FROM media m
         WHERE (m.popularity IS NOT NULL) <> EXISTS (
             SELECT 1 FROM catalog_external_ids i
             WHERE i.media_type = m.media_type
               AND i.tmdb_id = m.tmdb_id
               AND NOT i.adult
               AND NOT i.video
         )",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        disagreeing, 0,
        "media.popularity must be set for exactly the titles the old join kept"
    );

    let value: Option<f32> =
        sqlx::query_scalar("SELECT popularity FROM media WHERE tmdb_id = 771002")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        value,
        Some(34.5),
        "a title written before its inventory row must still get the number"
    );

    // A number that moves, moves here too.
    sqlx::query("UPDATE catalog_external_ids SET popularity = 77.0 WHERE tmdb_id = 771001")
        .execute(&pool)
        .await
        .unwrap();
    let value: Option<f32> =
        sqlx::query_scalar("SELECT popularity FROM media WHERE tmdb_id = 771001")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(value, Some(77.0), "a changed popularity must reach media");

    // Turning adult withdraws the title, rather than leaving it in discovery on
    // a number nothing backs.
    sqlx::query("UPDATE catalog_external_ids SET adult = TRUE WHERE tmdb_id = 771001")
        .execute(&pool)
        .await
        .unwrap();
    let value: Option<f32> =
        sqlx::query_scalar("SELECT popularity FROM media WHERE tmdb_id = 771001")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(value, None, "a title turned adult must lose its copy");

    // And so does one the export drops.
    sqlx::query("DELETE FROM catalog_external_ids WHERE tmdb_id = 771002")
        .execute(&pool)
        .await
        .unwrap();
    let value: Option<f32> =
        sqlx::query_scalar("SELECT popularity FROM media WHERE tmdb_id = 771002")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        value, None,
        "a title dropped from the export must lose its copy"
    );

    pool.close().await;
}

// ── Findings from the 2026-11-30 audit validation ─────────────────────────

/// A reset link mailed to the old address dies when the new one is confirmed.
///
/// The old inbox is often the one being moved away from, and its link used to
/// stay good for its full hour after the move.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn confirming_a_new_address_cancels_a_reset_link_sent_to_the_old_one() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (_, _, user_id) =
        register_user(&app, "movinguser", "old-inbox@mailbox.dev", "Pass1234").await;
    let user_uuid = Uuid::parse_str(&user_id).unwrap();
    let reset_token = issue_reset_token(&pool, user_uuid).await;

    let change_token = cinetrack::utils::jwt::generate_refresh_token();
    sqlx::query(
        r#"INSERT INTO email_change_tokens (user_id, new_email, token_hash, expires_at)
        VALUES ($1, 'new-inbox@mailbox.dev', $2, NOW() + INTERVAL '1 hour')"#,
    )
    .bind(user_uuid)
    .bind(cinetrack::utils::jwt::hash_refresh_token(&change_token))
    .execute(&pool)
    .await
    .unwrap();

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/email/change/confirm")
        .set_json(json!({ "token": change_token }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 200);

    let req = actix_test::TestRequest::post()
        .uri("/api/auth/password/reset")
        .set_json(json!({ "token": reset_token, "new_password": "Takeover9876" }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(
        actix_test::call_service(&app, req).await.status(),
        400,
        "a reset link sent to the replaced address must not work after the move"
    );

    // The owner's password is untouched, at the new address.
    login_user(&app, "new-inbox@mailbox.dev", "Pass1234").await;
}

/// A sixth sign-in ends the oldest session cleanly.
///
/// Evicting it used to delete only its live row: its access token kept working,
/// and a retry of a token it had rotated past was taken for theft and signed
/// every other device out.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_session_pushed_out_by_the_cap_ends_without_taking_the_others() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (_, first_refresh, _) =
        register_user(&app, "capuser", "capuser@mailbox.dev", "Pass1234").await;
    let refresh = |token: &str| {
        actix_test::TestRequest::post()
            .uri("/api/auth/refresh")
            .set_json(json!({ "refresh_token": token }))
            .peer_addr(peer_addr())
            .to_request()
    };
    let me = |token: &str| {
        actix_test::TestRequest::get()
            .uri("/api/auth/me")
            .insert_header(("Authorization", format!("Bearer {token}")))
            .peer_addr(peer_addr())
            .to_request()
    };

    // The first device rotates once, then sits on the token it rotated past
    // long enough for a retry of it to fall outside the grace window.
    let resp = actix_test::call_service(&app, refresh(&first_refresh)).await;
    assert_eq!(resp.status(), 200);
    let rotated_refresh = refresh_cookie_from_response(&resp);
    let body: Value = actix_test::read_body_json(resp).await;
    let first_access = body["access_token"].as_str().unwrap().to_string();
    sqlx::query("UPDATE refresh_tokens SET created_at = created_at - INTERVAL '20 minutes'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE refresh_tokens SET consumed_at = NOW() - INTERVAL '10 minutes'
         WHERE consumed_at IS NOT NULL",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        actix_test::call_service(&app, me(&first_access))
            .await
            .status(),
        200
    );

    // Five more sign-ins; the fifth pushes the first device out.
    let mut latest = (String::new(), String::new());
    for _ in 0..5 {
        latest = login_user(&app, "capuser@mailbox.dev", "Pass1234").await;
    }

    assert_eq!(
        actix_test::call_service(&app, me(&first_access))
            .await
            .status(),
        401,
        "the evicted session's access token must stop working at once"
    );
    for token in [&first_refresh, &rotated_refresh] {
        assert_eq!(
            actix_test::call_service(&app, refresh(token))
                .await
                .status(),
            401,
            "no token the evicted session held may bring it back"
        );
    }

    // And none of that was read as theft: the other sessions carry on.
    assert_eq!(
        actix_test::call_service(&app, me(&latest.0)).await.status(),
        200
    );
    assert_eq!(
        actix_test::call_service(&app, refresh(&latest.1))
            .await
            .status(),
        200,
        "a retry from the evicted device must not sign every other device out"
    );
    let live_families = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(DISTINCT family_id) FROM refresh_tokens
         WHERE consumed_at IS NULL AND revoked_at IS NULL",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(live_families, 5);
}

/// A stand-in for the breach API's range endpoint that answers "not breached"
/// and counts how often it was asked.
fn breach_api_stub() -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/range", listener.local_addr().unwrap());
    let lookups = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = lookups.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut request = Vec::new();
            let mut chunk = [0u8; 1024];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => request.extend_from_slice(&chunk[..read]),
                }
            }
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    });
    (url, lookups)
}

/// A reset link that cannot succeed is refused before any password work.
///
/// The breach lookup used to run first, so every request with a made-up link
/// cost an outbound call to the breach API (and the hashing after it). Nothing
/// about the new password matters until the link is known to be good.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_reset_with_an_unknown_link_is_refused_before_the_password_is_judged() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let (breach_api, lookups) = breach_api_stub();
    let config = cinetrack::config::Config {
        breached_password_check: true,
        ..test_config()
    };
    let checker = cinetrack::services::password_breach::BreachChecker::with_range_base_url(
        &config, breach_api,
    );
    let app = actix_test::init_service(create_app_with_breach_checker(
        pool.clone(),
        config,
        checker,
    ))
    .await;
    let (_, _, user_id) =
        register_user(&app, "resetorder", "resetorder@mailbox.dev", "Pass1234").await;
    let before = lookups.load(std::sync::atomic::Ordering::SeqCst);
    assert!(before > 0, "registration should have consulted the stub");

    let reset = |token: String| {
        actix_test::TestRequest::post()
            .uri("/api/auth/password/reset")
            .set_json(json!({ "token": token, "new_password": "Unused-Password-42" }))
            .peer_addr(peer_addr())
            .to_request()
    };

    // A well-formed link nobody issued.
    let resp =
        actix_test::call_service(&app, reset(cinetrack::utils::jwt::generate_refresh_token()))
            .await;
    assert_eq!(resp.status(), 400);
    let body: Value = actix_test::read_body_json(resp).await;
    assert_eq!(body["message"], "Invalid or expired reset token");
    assert_eq!(
        lookups.load(std::sync::atomic::Ordering::SeqCst),
        before,
        "an unknown link must not reach the breach API"
    );

    // A real one does, which is what makes the count above mean something.
    let token = issue_reset_token(&pool, Uuid::parse_str(&user_id).unwrap()).await;
    assert_eq!(
        actix_test::call_service(&app, reset(token)).await.status(),
        200
    );
    assert_eq!(
        lookups.load(std::sync::atomic::Ordering::SeqCst),
        before + 1
    );
}

/// The conversation list carries what a preview needs to be judged like the
/// thread: the commitment, the signature and what it is bound to, and the
/// peer's directory key.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn the_conversation_list_carries_what_a_preview_is_verified_with() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (alice_token, _, alice_id) =
        register_user(&app, "previewalice", "previewalice@mailbox.dev", "Pass1234").await;
    let (bob_token, _, bob_id) =
        register_user(&app, "previewbob", "previewbob@mailbox.dev", "Pass1234").await;
    let alice = Uuid::parse_str(&alice_id).unwrap();
    let bob = Uuid::parse_str(&bob_id).unwrap();
    make_mutual_followers(&pool, alice, bob).await;
    for token in [&alice_token, &bob_token] {
        let req = actix_test::TestRequest::put()
            .uri("/api/encryption/keys")
            .insert_header(("Authorization", format!("Bearer {token}")))
            .set_json(publish_keys_body(&"1".repeat(64)))
            .peer_addr(peer_addr())
            .to_request();
        assert_eq!(actix_test::call_service(&app, req).await.status(), 200);
    }

    let client_nonce = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO direct_messages
            (sender_id, recipient_id, client_nonce, ciphertext, nonce,
             sender_ephemeral_key, franking_commitment, franking_signature, sender_signing_key)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)"#,
    )
    .bind(alice)
    .bind(bob)
    .bind(client_nonce)
    .bind(vec![9u8; 64])
    .bind(vec![8u8; 12])
    .bind(vec![7u8; 32])
    .bind(vec![6u8; 32])
    .bind(vec![5u8; 64])
    .bind(vec![0xbbu8; 32])
    .execute(&pool)
    .await
    .unwrap();

    let req = actix_test::TestRequest::get()
        .uri("/api/messages")
        .insert_header(("Authorization", format!("Bearer {bob_token}")))
        .peer_addr(peer_addr())
        .to_request();
    let resp = actix_test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let list: Value = actix_test::read_body_json(resp).await;
    let row = &list[0];
    assert_eq!(row["last_message_franking_commitment"], "06".repeat(32));
    assert_eq!(row["last_message_franking_signature"], "05".repeat(64));
    assert_eq!(row["last_message_client_nonce"], client_nonce.to_string());
    assert_eq!(row["last_message_sender_signing_key"], "bb".repeat(32));
    assert_eq!(row["peer_signing_public_key"], "bb".repeat(32));
}

/// An old conversation does not hand out a private account's picture to
/// someone who no longer follows it.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_conversation_does_not_show_a_private_picture_to_a_former_follower() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (_, _, alice_id) =
        register_user(&app, "avataralice", "avataralice@mailbox.dev", "Pass1234").await;
    let (bob_token, _, bob_id) =
        register_user(&app, "avatarbob", "avatarbob@mailbox.dev", "Pass1234").await;
    let alice = Uuid::parse_str(&alice_id).unwrap();
    let bob = Uuid::parse_str(&bob_id).unwrap();
    make_mutual_followers(&pool, alice, bob).await;
    sqlx::query(
        "INSERT INTO direct_messages (sender_id, recipient_id, client_nonce, body)
         VALUES ($1, $2, $3, 'hello')",
    )
    .bind(alice)
    .bind(bob)
    .bind(Uuid::new_v4())
    .execute(&pool)
    .await
    .unwrap();
    let avatar = format!("https://vazute.com/api/assets/avatars/{alice}/0123456789abcdef.jpg");
    sqlx::query("UPDATE users SET avatar_url = $2, is_public = FALSE WHERE id = $1")
        .bind(alice)
        .bind(&avatar)
        .execute(&pool)
        .await
        .unwrap();

    let list_avatar = || async {
        let req = actix_test::TestRequest::get()
            .uri("/api/messages")
            .insert_header(("Authorization", format!("Bearer {bob_token}")))
            .peer_addr(peer_addr())
            .to_request();
        let list: Value = actix_test::call_and_read_body_json(&app, req).await;
        list[0]["avatar_url"].clone()
    };
    let thread_avatar = || async {
        let req = actix_test::TestRequest::get()
            .uri("/api/messages/avataralice")
            .insert_header(("Authorization", format!("Bearer {bob_token}")))
            .peer_addr(peer_addr())
            .to_request();
        let thread: Value = actix_test::call_and_read_body_json(&app, req).await;
        thread["user"]["avatar_url"].clone()
    };

    // A follower sees it.
    assert_eq!(list_avatar().await, json!(avatar));
    assert_eq!(thread_avatar().await, json!(avatar));

    // Alice removes Bob as a follower. The history stays; the picture does not.
    sqlx::query("DELETE FROM follows WHERE follower_id = $1 AND following_id = $2")
        .bind(bob)
        .bind(alice)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(list_avatar().await, Value::Null);
    assert_eq!(thread_avatar().await, Value::Null);
}

/// Reports come from confirmed accounts only.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn an_unconfirmed_account_cannot_file_reports() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (_, _, target_id) =
        register_user(&app, "reporttarget", "reporttarget@mailbox.dev", "Pass1234").await;
    let (token, _, _) =
        register_unverified_user(&app, "freshbot", "freshbot@mailbox.dev", "Pass1234").await;

    let req = actix_test::TestRequest::post()
        .uri("/api/reports")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(json!({
            "target_type": "user",
            "target_id": target_id,
            "reason": "spam",
        }))
        .peer_addr(peer_addr())
        .to_request();
    assert_eq!(actix_test::call_service(&app, req).await.status(), 403);
    let filed = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM user_reports")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(filed, 0);
}

/// A report keeps what the reporter could see of a private account, not more.
///
/// The snapshot outlives the account by two years. Copying a private bio and
/// picture into it for anyone who knew the account's id handed moderation
/// evidence a view the reporter never had.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_report_on_a_private_account_keeps_only_what_the_reporter_could_see() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (_, _, private_id) = register_user(
        &app,
        "privatesubject",
        "privatesubject@mailbox.dev",
        "Pass1234",
    )
    .await;
    let (stranger_token, _, _) = register_user(
        &app,
        "strangerreporter",
        "strangerreporter@mailbox.dev",
        "Pass1234",
    )
    .await;
    let (follower_token, _, follower_id) = register_user(
        &app,
        "followerreporter",
        "followerreporter@mailbox.dev",
        "Pass1234",
    )
    .await;
    let private_uuid = Uuid::parse_str(&private_id).unwrap();
    sqlx::query(
        "UPDATE users SET is_public = FALSE, bio = 'only for followers',
             avatar_url = 'https://vazute.com/api/assets/avatars/private/0123456789abcdef.jpg'
         WHERE id = $1",
    )
    .bind(private_uuid)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO follows (follower_id, following_id, status) VALUES ($1, $2, 'accepted')",
    )
    .bind(Uuid::parse_str(&follower_id).unwrap())
    .bind(private_uuid)
    .execute(&pool)
    .await
    .unwrap();

    for token in [&stranger_token, &follower_token] {
        let req = actix_test::TestRequest::post()
            .uri("/api/reports")
            .insert_header(("Authorization", format!("Bearer {token}")))
            .set_json(json!({ "target_type": "user", "target_id": private_id, "reason": "spam" }))
            .peer_addr(peer_addr())
            .to_request();
        assert_eq!(actix_test::call_service(&app, req).await.status(), 201);
    }

    let snapshot_from = |username: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, Value>(
                "SELECT r.content_snapshot FROM user_reports r
                 JOIN users u ON u.id = r.reporter_id WHERE u.username = $1",
            )
            .bind(username)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };

    let stranger = snapshot_from("strangerreporter").await;
    assert_eq!(stranger["username"], "privatesubject");
    assert_eq!(stranger["bio"], Value::Null, "a stranger never saw the bio");
    assert_eq!(stranger["avatar_url"], Value::Null, "nor the picture");

    let follower = snapshot_from("followerreporter").await;
    assert_eq!(follower["bio"], "only for followers");
    assert!(follower["avatar_url"].as_str().is_some());
}

/// Somebody who blocks an account and then renames theirs is not findable by
/// the account they blocked.
///
/// The blocked side keeps the conversation — they may be the one who was
/// harassed, and need it to report — but not the blocker's identity. Before,
/// the old conversation, the account export and (by blocking back) the block
/// list all named the blocker by their current username.
#[actix_web::test]
#[ignore = "requires test DB"]
async fn a_blocker_who_renames_is_not_named_to_the_account_they_blocked() {
    let pool = setup_pool().await;
    clean_db(&pool).await;
    let app = actix_test::init_service(create_app(pool.clone())).await;

    let (alice_token, _, alice_id) = register_user(
        &app,
        "renamingalice",
        "renamingalice@mailbox.dev",
        "Pass1234",
    )
    .await;
    let (bob_token, _, bob_id) =
        register_user(&app, "blockedbob", "blockedbob@mailbox.dev", "Pass1234").await;
    let (carol_token, _, _) = register_user(
        &app,
        "strangercarol",
        "strangercarol@mailbox.dev",
        "Pass1234",
    )
    .await;
    let alice = Uuid::parse_str(&alice_id).unwrap();
    let bob = Uuid::parse_str(&bob_id).unwrap();
    make_mutual_followers(&pool, alice, bob).await;
    for (sender, recipient) in [(bob, alice), (alice, bob)] {
        sqlx::query(
            "INSERT INTO direct_messages (sender_id, recipient_id, client_nonce, body)
             VALUES ($1, $2, $3, 'evidence')",
        )
        .bind(sender)
        .bind(recipient)
        .bind(Uuid::new_v4())
        .execute(&pool)
        .await
        .unwrap();
    }

    let call = |method: actix_test::TestRequest, token: &str| {
        method
            .insert_header(("Authorization", format!("Bearer {token}")))
            .peer_addr(peer_addr())
            .to_request()
    };
    let handle = format!("~{alice}");

    // Alice blocks Bob and moves to a new name.
    let resp = actix_test::call_service(
        &app,
        call(
            actix_test::TestRequest::post().uri("/api/users/blockedbob/block"),
            &alice_token,
        ),
    )
    .await;
    assert_eq!(resp.status(), 201);
    sqlx::query("UPDATE users SET username = 'hiddenalice' WHERE id = $1")
        .bind(alice)
        .execute(&pool)
        .await
        .unwrap();

    // Bob's conversation list keeps the thread under the handle.
    let resp = actix_test::call_service(
        &app,
        call(
            actix_test::TestRequest::get().uri("/api/messages"),
            &bob_token,
        ),
    )
    .await;
    let raw = actix_test::read_body(resp).await;
    assert!(!String::from_utf8_lossy(&raw).contains("hiddenalice"));
    let list: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(list[0]["username"], handle);
    assert_eq!(list[0]["identity_hidden"], true);
    assert_eq!(list[0]["avatar_url"], Value::Null);

    // The thread opens by the handle, with its history and without the name —
    // and the same holds if Bob guesses the new name.
    for path in [
        format!("/api/messages/{handle}"),
        "/api/messages/hiddenalice".to_string(),
    ] {
        let resp = actix_test::call_service(
            &app,
            call(actix_test::TestRequest::get().uri(&path), &bob_token),
        )
        .await;
        assert_eq!(resp.status(), 200, "{path}");
        let raw = actix_test::read_body(resp).await;
        assert!(
            !String::from_utf8_lossy(&raw).contains("hiddenalice"),
            "{path}"
        );
        let thread: Value = serde_json::from_slice(&raw).unwrap();
        assert_eq!(thread["user"]["username"], handle);
        assert_eq!(thread["user"]["identity_hidden"], true);
        assert_eq!(thread["can_message"], false);
        assert_eq!(thread["messages"].as_array().unwrap().len(), 2);
    }
    let through_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM direct_messages WHERE sender_id = $1 AND recipient_id = $2",
    )
    .bind(alice)
    .bind(bob)
    .fetch_one(&pool)
    .await
    .unwrap();
    let resp = actix_test::call_service(
        &app,
        call(
            actix_test::TestRequest::post()
                .uri(&format!("/api/messages/{handle}/read"))
                .set_json(json!({ "through_id": through_id })),
            &bob_token,
        ),
    )
    .await;
    assert!(
        resp.status().is_success(),
        "marking the thread read by handle: {}",
        resp.status()
    );

    // Alice, who blocked, still sees whom she blocked.
    let resp = actix_test::call_service(
        &app,
        call(
            actix_test::TestRequest::get().uri("/api/messages"),
            &alice_token,
        ),
    )
    .await;
    let list: Value = actix_test::read_body_json(resp).await;
    assert_eq!(list[0]["username"], "blockedbob");
    assert_eq!(list[0]["identity_hidden"], false);

    // Blocking back is not a way round it: Bob's block list and export name
    // her by the handle too.
    let resp = actix_test::call_service(
        &app,
        call(
            actix_test::TestRequest::post().uri(&format!("/api/users/{handle}/block")),
            &bob_token,
        ),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let resp = actix_test::call_service(
        &app,
        call(
            actix_test::TestRequest::get().uri("/api/users/me/blocks"),
            &bob_token,
        ),
    )
    .await;
    let raw = actix_test::read_body(resp).await;
    assert!(!String::from_utf8_lossy(&raw).contains("hiddenalice"));
    let blocks: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(blocks[0]["username"], handle);
    assert_eq!(blocks[0]["identity_hidden"], true);

    let resp = actix_test::call_service(
        &app,
        actix_test::TestRequest::post()
            .uri("/api/users/me/export")
            .insert_header(("Authorization", format!("Bearer {bob_token}")))
            .set_json(json!({ "password": "Pass1234" }))
            .peer_addr(peer_addr())
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 200);
    let raw = actix_test::read_body(resp).await;
    assert!(
        !String::from_utf8_lossy(&raw).contains("hiddenalice"),
        "the export must not name an account that blocked the exporter"
    );
    let export: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(export["direct_messages"].as_array().unwrap().len(), 2);

    let resp = actix_test::call_service(
        &app,
        call(
            actix_test::TestRequest::delete().uri(&format!("/api/users/{handle}/block")),
            &bob_token,
        ),
    )
    .await;
    assert_eq!(resp.status(), 200, "unblocking by handle");

    // The handle is no lookup by id for anybody Alice has not blocked: every
    // route answers "not found", whatever it would have refused for.
    let carol_requests = || {
        [
            actix_test::TestRequest::get().uri(&format!("/api/messages/{handle}")),
            actix_test::TestRequest::post()
                .uri(&format!("/api/messages/{handle}"))
                .set_json(json!({ "body": "hello", "client_nonce": Uuid::new_v4() })),
            actix_test::TestRequest::post()
                .uri(&format!("/api/messages/{handle}/read"))
                .set_json(json!({ "through_id": through_id })),
            actix_test::TestRequest::post().uri(&format!("/api/users/{handle}/block")),
            actix_test::TestRequest::delete().uri(&format!("/api/users/{handle}/block")),
        ]
    };
    for request in carol_requests() {
        let resp = actix_test::call_service(&app, call(request, &carol_token)).await;
        assert_eq!(resp.status(), 404);
    }

    // Once Alice lifts the block, Bob sees her as she is.
    let resp = actix_test::call_service(
        &app,
        call(
            actix_test::TestRequest::delete().uri("/api/users/blockedbob/block"),
            &alice_token,
        ),
    )
    .await;
    assert_eq!(resp.status(), 200);
    let resp = actix_test::call_service(
        &app,
        call(
            actix_test::TestRequest::get().uri("/api/messages"),
            &bob_token,
        ),
    )
    .await;
    let list: Value = actix_test::read_body_json(resp).await;
    assert_eq!(list[0]["username"], "hiddenalice");
    assert_eq!(list[0]["identity_hidden"], false);

    // And the handle goes with the block.
    let resp = actix_test::call_service(
        &app,
        call(
            actix_test::TestRequest::get().uri(&format!("/api/messages/{handle}")),
            &bob_token,
        ),
    )
    .await;
    assert_eq!(resp.status(), 404);
}
