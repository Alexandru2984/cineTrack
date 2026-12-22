use actix_cors::Cors;
use actix_web::{middleware as actix_middleware, web, App, HttpResponse, HttpServer};

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use cinetrack::{
    config, db, metrics,
    middleware::metrics_auth::require_metrics_token,
    middleware::rate_limit::RateLimitConfig,
    middleware::request_id::{current_request_id, request_id},
    routes,
    services::catalog_hydration::{hydrate_popular_catalog, HydrationOptions},
    services::catalog_repair::{repair_stale_catalog_episodes, CatalogRepairOptions},
    services::email::EmailService,
    services::password_breach::BreachChecker,
    services::push::{dispatch_release_pushes, ExpoPushService},
    services::release_schedule::{sync_tracked_release_schedules, ReleaseScheduleOptions},
    services::streaming::sync_streaming_availability,
    services::tmdb::TmdbService,
    utils::password,
};

/// Access-log format including the per-request correlation id (set by the
/// request_id middleware and echoed in the X-Request-Id response header).
const LOG_FORMAT: &str = r#"%a "%r" %s %b "%{User-Agent}i" %T req-id=%{x-request-id}o"#;
// The calendar feed token is a bearer credential embedded in the path because
// calendar clients cannot send an Authorization header. Never copy it into the
// backend access log. Operational health remains visible through HTTP metrics.
const CALENDAR_FEED_LOG_EXCLUDE_REGEX: &str = r"^/api/calendar/feed/";
// The scrape endpoint, kept out of the access log because what it logged was
// false. The metrics middleware answers /metrics itself with 200 — verified by
// scraping it with the real token and getting 35 KB of metrics back — but the
// router never matches the path, so the logger recorded the router's 404 for a
// request that had already succeeded. At a 15-second scrape interval that is
// about 3,900 invented 404s a day, enough to bury a real one and to make any
// alert on 4xx rates permanently wrong.
//
// Scrape health is not lost with the line: Prometheus tracks it as
// up{job="cinetrack-backend"}, which CineTrackBackendDown already alerts on.
const METRICS_LOG_EXCLUDE_REGEX: &str = r"^/metrics$";
static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// Connections a batch run may open. Each job is sequential; the second is for
/// headroom, and a job lock holds one more outside the pool.
const BATCH_POOL_CONNECTIONS: u32 = 2;

#[derive(Clone, Copy)]
enum RunMode {
    Serve,
    HydrateCatalog,
    SyncReleaseSchedules,
    RepairCatalog,
    RekeyAvatars,
    RecomputeBadges,
    Migrate,
    CheckConfig,
    CheckSmtp,
}

fn bounded_env_u32(name: &str, default: u32, minimum: u32, maximum: u32) -> std::io::Result<u32> {
    let value = std::env::var(name)
        .unwrap_or_else(|_| default.to_string())
        .parse::<u32>()
        .map_err(|_| std::io::Error::other(format!("{name} must be a number")))?;
    if !(minimum..=maximum).contains(&value) {
        return Err(std::io::Error::other(format!(
            "{name} must be between {minimum} and {maximum}"
        )));
    }
    Ok(value)
}

fn run_healthcheck() -> std::io::Result<()> {
    let port = std::env::var("APP_PORT")
        .unwrap_or_else(|_| "8080".to_string())
        .parse::<u16>()
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidInput, err))?;
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let timeout = Duration::from_secs(2);
    let mut stream = TcpStream::connect_timeout(&address, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    stream
        .write_all(b"GET /api/health HTTP/1.0\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;

    let mut status = [0_u8; 12];
    stream.read_exact(&mut status)?;
    if status == *b"HTTP/1.0 200" || status == *b"HTTP/1.1 200" {
        Ok(())
    } else {
        Err(std::io::Error::other("health endpoint returned non-200"))
    }
}

/// Initialize logging. Keeps env_logger's `RUST_LOG`-driven filtering but tags
/// every line with the in-flight request's correlation id, so application and
/// audit logs can be correlated with the access log and the X-Request-Id header.
fn init_logger() {
    env_logger::Builder::from_default_env()
        .format(|buf, record| {
            cinetrack::metrics::record_log_event(record.level(), record.target());
            let ts = buf.timestamp();
            match current_request_id() {
                Some(id) => writeln!(
                    buf,
                    "[{} {} {}] [req={}] {}",
                    ts,
                    record.level(),
                    record.target(),
                    id,
                    record.args()
                ),
                None => writeln!(
                    buf,
                    "[{} {} {}] {}",
                    ts,
                    record.level(),
                    record.target(),
                    record.args()
                ),
            }
        })
        .init();
}

#[actix_web::main]
async fn main() -> std::io::Result<()> {
    load_local_env();

    let arguments = std::env::args().skip(1).collect::<Vec<_>>();
    let mode = match arguments.as_slice() {
        [] => RunMode::Serve,
        [argument] if argument == "--healthcheck" => return run_healthcheck(),
        [argument] if argument == "--hydrate-catalog" => RunMode::HydrateCatalog,
        [argument] if argument == "--sync-release-schedules" => RunMode::SyncReleaseSchedules,
        [argument] if argument == "--repair-catalog" => RunMode::RepairCatalog,
        [argument] if argument == "--rekey-avatars" => RunMode::RekeyAvatars,
        [argument] if argument == "--recompute-badges" => RunMode::RecomputeBadges,
        [argument] if argument == "--migrate" => RunMode::Migrate,
        [argument] if argument == "--check-config" => RunMode::CheckConfig,
        [argument] if argument == "--check-smtp" => RunMode::CheckSmtp,
        _ => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "supported arguments are --healthcheck, --hydrate-catalog, --sync-release-schedules, --repair-catalog, --rekey-avatars, --recompute-badges, --migrate, --check-config and --check-smtp",
            ));
        }
    };

    init_logger();

    if matches!(mode, RunMode::Migrate) {
        let database_url = std::env::var("DATABASE_URL")
            .map_err(|_| std::io::Error::other("DATABASE_URL must be set"))?;
        // Migrations run alone and in sequence; a wide pool would only hold
        // connections open for work that never happens in parallel.
        let pool = db::create_pool(&database_url, 2).await;
        MIGRATOR.run(&pool).await.map_err(|error| {
            log::error!("Database migration failed: {error}");
            std::io::Error::other("database migration failed")
        })?;
        log::info!("Migrations applied successfully");
        return Ok(());
    }

    let config = config::Config::from_env();
    // Before the mode check, so `--check-config` exercises it too: a malformed
    // `TRUSTED_PROXY_IPS` should fail the deployment gate rather than the first
    // request after the swap.
    log::info!(
        "{}",
        cinetrack::middleware::rate_limit::describe_trusted_proxies()
    );
    if matches!(mode, RunMode::CheckConfig) {
        log::info!("Application configuration is valid");
        return Ok(());
    }
    if matches!(mode, RunMode::CheckSmtp) {
        EmailService::new(&config)
            .check_connection()
            .await
            .map_err(std::io::Error::other)?;
        log::info!("SMTP TLS and authentication check succeeded");
        return Ok(());
    }
    password::initialize().await.map_err(|error| {
        log::error!("Failed to initialize password verification: {error:?}");
        std::io::Error::other("failed to initialize password verification")
    })?;
    // The batch modes run inside the server's container, as the server's
    // database role, while the server is up — and the role allows twenty
    // connections, which is the server's whole pool. They do their work one
    // query at a time (plus the connection a job lock holds), so a wide pool only
    // let a busy hour of theirs compete with the API for the same twenty.
    let max_connections = if matches!(mode, RunMode::Serve) {
        config.database_max_connections
    } else {
        BATCH_POOL_CONNECTIONS
    };
    let pool = db::create_pool(&config.database_url, max_connections).await;

    if config.is_production() {
        db::ensure_runtime_role_is_restricted(&pool)
            .await
            .map_err(|error| {
                log::error!("Refusing privileged production database role: {error}");
                std::io::Error::other("production database role is overprivileged")
            })?;
        db::ensure_migrations_current(&pool, &MIGRATOR)
            .await
            .map_err(|error| {
                log::error!("Refusing stale production database schema: {error}");
                std::io::Error::other("production database schema is not current")
            })?;
        log::info!("Production database role and migration state verified");
    } else {
        MIGRATOR
            .run(&pool)
            .await
            .expect("Failed to run database migrations");
        log::info!("Migrations applied successfully");
    }

    if matches!(mode, RunMode::HydrateCatalog) {
        let options = HydrationOptions {
            budget: bounded_env_u32("CATALOG_HYDRATION_DAILY_BUDGET", 200, 1, 1_000)?,
            request_delay: Duration::from_millis(u64::from(bounded_env_u32(
                "CATALOG_HYDRATION_DELAY_MS",
                250,
                100,
                5_000,
            )?)),
        };
        let tmdb_service = TmdbService::new(&config);
        let summary = hydrate_popular_catalog(&pool, &tmdb_service, options)
            .await
            .map_err(|error| {
                log::error!("Catalog hydration failed: {error}");
                std::io::Error::other("catalog hydration failed")
            })?;
        log::info!(
            "Catalog hydration complete: selected={} succeeded={} not_found={} transient={} invalid={} locked={}",
            summary.selected,
            summary.succeeded,
            summary.not_found,
            summary.transient_failures,
            summary.invalid,
            summary.skipped_locked,
        );
        if summary.stopped_early {
            return Err(std::io::Error::other(
                "catalog hydration stopped after a provider failure",
            ));
        }
        return Ok(());
    }

    if matches!(mode, RunMode::RepairCatalog) {
        let options = CatalogRepairOptions {
            budget: bounded_env_u32("CATALOG_REPAIR_BUDGET", 200, 1, 2_000)?,
            request_delay: Duration::from_millis(u64::from(bounded_env_u32(
                "CATALOG_REPAIR_DELAY_MS",
                250,
                100,
                5_000,
            )?)),
        };
        let tmdb_service = TmdbService::new(&config);
        let summary = repair_stale_catalog_episodes(&pool, &tmdb_service, options)
            .await
            .map_err(|error| {
                log::error!("Catalog repair failed: {error}");
                std::io::Error::other("catalog repair failed")
            })?;
        log::info!(
            "Catalog repair complete: selected={} refreshed={} episodes_removed={} failures={} locked={}",
            summary.seasons_selected,
            summary.seasons_refreshed,
            summary.episodes_removed,
            summary.failures,
            summary.skipped_locked,
        );
        return Ok(());
    }

    if matches!(mode, RunMode::RecomputeBadges) {
        // One-off and idempotent: every account's badges are rebuilt from its
        // history, exactly as recording a watch would.
        let accounts = cinetrack::services::badges::recompute_everyone(&pool)
            .await
            .map_err(|error| {
                log::error!("Badge recompute failed: {error}");
                std::io::Error::other("badge recompute failed")
            })?;
        log::info!("Badge recompute complete: accounts={accounts}");
        return Ok(());
    }

    if matches!(mode, RunMode::RekeyAvatars) {
        // One-off, and idempotent, so it is safe to run again after a partial
        // pass. Avatars written before uploads used a nonce sit at a key
        // derived from the account id, which is not secret — so a private
        // profile's picture was served to anyone who asked for the obvious URL.
        let Some(r2) = config.r2.as_ref() else {
            return Err(std::io::Error::other(
                "R2 is not configured, so there is nothing to rekey",
            ));
        };
        let storage = cinetrack::services::storage::StorageService::new(r2, &config.frontend_url)
            .map_err(std::io::Error::other)?;
        let outcome = cinetrack::services::avatar_rekey::rekey_guessable_avatars(&pool, &storage)
            .await
            .map_err(|error| {
                log::error!("Avatar rekey failed: {error}");
                std::io::Error::other("avatar rekey failed")
            })?;
        log::info!(
            "Avatar rekey complete: examined={} moved={} skipped={} failed={}",
            outcome.examined,
            outcome.moved,
            outcome.skipped,
            outcome.failed,
        );
        if outcome.failed > 0 {
            // A partial pass is not a success: the avatars that failed are the
            // ones still reachable by guessing, which is the whole point.
            return Err(std::io::Error::other(
                "some avatars could not be moved; see the errors above",
            ));
        }
        return Ok(());
    }

    if matches!(mode, RunMode::SyncReleaseSchedules) {
        let options = ReleaseScheduleOptions {
            budget: bounded_env_u32("RELEASE_SCHEDULE_SYNC_BUDGET", 200, 1, 2_000)?,
            request_delay: Duration::from_millis(u64::from(bounded_env_u32(
                "RELEASE_SCHEDULE_SYNC_DELAY_MS",
                250,
                100,
                5_000,
            )?)),
        };
        let tmdb_service = TmdbService::new(&config);
        let summary = sync_tracked_release_schedules(&pool, &tmdb_service, options)
            .await
            .map_err(|error| {
                log::error!("Release schedule sync failed: {error}");
                std::io::Error::other("release schedule sync failed")
            })?;
        log::info!(
            "Release schedule sync complete: selected={} succeeded={} tv={} movies={} seasons={} movie_dates={} not_found={} transient={} invalid={} locked={}",
            summary.selected,
            summary.succeeded,
            summary.tv_titles,
            summary.movie_titles,
            summary.refreshed_seasons,
            summary.cached_movie_dates,
            summary.not_found,
            summary.transient_failures,
            summary.invalid,
            summary.skipped_locked,
        );
        // Fill the season gaps that keep started shows out of Up Next. Runs
        // after the schedule sync and before the pushes, on the same hourly
        // job, so the queue converges within the hour instead of waiting for
        // someone to open the missing season by hand.
        let backfill = cinetrack::services::release_schedule::backfill_incomplete_seasons(
            &pool,
            &tmdb_service,
            options,
        )
        .await
        .map_err(|error| {
            log::error!("Season backfill failed: {error}");
            std::io::Error::other("season backfill failed")
        })?;
        log::info!(
            "Season backfill complete: selected={} filled={} not_found={} failures={} locked={}",
            backfill.selected,
            backfill.filled,
            backfill.not_found,
            backfill.failures,
            backfill.skipped_locked,
        );

        let (filled, unfilled) =
            cinetrack::services::seen::fill_in_pending(&pool, &tmdb_service, 50)
                .await
                .map_err(|error| {
                    log::error!("Filling in seen series failed: {error}");
                    std::io::Error::other("filling in seen series failed")
                })?;
        log::info!("Seen series filled in: filled={filled} failures={unfilled}");

        // Before the pushes too, which announce what it finds.
        let streaming = sync_streaming_availability(&pool, &tmdb_service, options)
            .await
            .map_err(|error| {
                log::error!("Streaming availability sync failed: {error}");
                std::io::Error::other("streaming availability sync failed")
            })?;
        log::info!(
            "Streaming availability sync complete: selected={} checked={} notified={} failures={} locked={}",
            streaming.selected,
            streaming.checked,
            streaming.notified,
            streaming.failures,
            streaming.skipped_locked,
        );

        let push_summary = dispatch_release_pushes(&pool, &ExpoPushService::new(&config))
            .await
            .map_err(|error| {
                log::error!("Release notification dispatch failed: {error}");
                std::io::Error::other("release notification dispatch failed")
            })?;
        log::info!(
            "Release notification dispatch complete: enqueued={} submitted={} delivered={} retried={} failed={} disabled_devices={} pruned={} locked={}",
            push_summary.enqueued,
            push_summary.submitted,
            push_summary.delivered,
            push_summary.retried,
            push_summary.failed,
            push_summary.disabled_devices,
            push_summary.pruned,
            push_summary.skipped_locked,
        );
        if summary.stopped_early {
            return Err(std::io::Error::other(
                "release schedule sync stopped after a provider failure",
            ));
        }
        if streaming.stopped_early {
            return Err(std::io::Error::other(
                "streaming availability sync stopped after a provider failure",
            ));
        }
        return Ok(());
    }

    // This deployment runs a single backend process and import tasks are
    // in-memory. Any pending/running row found at process start belongs to a
    // task that cannot still exist after the restart, so unblock a safe retry.
    let interrupted_imports = sqlx::query(
        "UPDATE import_jobs
         SET status = 'failed', error = 'Import interrupted by a service restart', updated_at = NOW()
         WHERE status IN ('pending', 'running')",
    )
    .execute(&pool)
    .await
    .map_err(|error| {
        log::error!("Failed to recover interrupted imports: {error}");
        std::io::Error::other("failed to recover interrupted imports")
    })?
    .rows_affected();
    if interrupted_imports > 0 {
        log::warn!("Recovered {interrupted_imports} interrupted import job(s)");
    }

    match cinetrack::services::media_cache::prune_orphaned_media(&pool).await {
        Ok(0) => {}
        Ok(deleted) => log::info!("Pruned {deleted} orphaned media cache row(s) at startup"),
        Err(error) => log::error!("Failed to prune orphaned media cache at startup: {error}"),
    }
    match cinetrack::services::media_cache::prune_provider_response_cache(&pool).await {
        Ok(0) => {}
        Ok(deleted) => {
            log::info!("Pruned {deleted} provider response cache row(s) at startup")
        }
        Err(error) => log::error!("Failed to prune provider response cache at startup: {error}"),
    }
    cinetrack::services::media_cache::start_orphan_pruner(pool.clone());
    match cinetrack::services::retention::prune_security_artifacts(&pool).await {
        Ok(summary) if summary.total() > 0 => log::info!(
            "Pruned security artifacts at startup: refresh_tokens={} password_reset_tokens={} \
             email_verification_tokens={} email_change_tokens={} security_activity={} \
             moderation_audit={} resolved_reports={}",
            summary.refresh_tokens,
            summary.password_reset_tokens,
            summary.email_verification_tokens,
            summary.email_change_tokens,
            summary.security_activity,
            summary.moderation_audit,
            summary.resolved_reports,
        ),
        Ok(_) => {}
        Err(error) => log::error!("Failed to prune security artifacts at startup: {error}"),
    }
    cinetrack::services::retention::start_security_artifact_pruner(pool.clone());
    // Rebuild the access-token revocation cache before the listener binds. If
    // this ran after, or not at all, a restart would silently un-revoke every
    // session revoked in the preceding hour — precisely when an operator is
    // most likely to be restarting, which is right after an incident. Fail the
    // startup rather than serve with a cache that quietly says "nothing is
    // revoked".
    let live_revocations = cinetrack::services::revocation::load(&pool)
        .await
        .map_err(|error| {
            log::error!("Failed to load access-token revocations: {error}");
            std::io::Error::other("failed to load access-token revocations")
        })?;
    if live_revocations > 0 {
        log::info!("Loaded {live_revocations} live access-token revocation(s)");
    }
    cinetrack::services::revocation::start_pruner(pool.clone());
    if let Err(error) = metrics::refresh_moderation_queue(&pool).await {
        log::error!("Failed to initialize moderation queue metrics: {error}");
    }
    metrics::start_moderation_metrics_refresher(pool.clone());

    let tmdb_service = TmdbService::new(&config);
    let email_service = EmailService::new(&config);
    let breach_checker = BreachChecker::new(&config);
    if breach_checker.is_enabled() {
        log::info!("Breached-password check enabled (HIBP k-anonymity)");
    }

    // No import is running in a process that has just started, whatever the
    // table says. A job left `running` by a restart holds the one-non-failed-job
    // reservation for its owner permanently, so this is what keeps a deploy from
    // quietly costing somebody the feature.
    if let Err(error) = cinetrack::services::importer::release_interrupted_jobs(&pool).await {
        log::error!("could not release interrupted import jobs: {error}");
    }

    // Object storage (Cloudflare R2). Optional — features degrade if unset.
    let storage_service = match &config.r2 {
        Some(r2) => {
            match cinetrack::services::storage::StorageService::new(r2, &config.frontend_url) {
                Ok(s) => {
                    log::info!("R2 object storage enabled (bucket configured)");
                    cinetrack::routes::title_pages::serve_page_images_locally();
                    Some(s)
                }
                Err(e) => {
                    log::error!("R2 configured but failed to init: {e}");
                    None
                }
            }
        }
        None => {
            log::info!("R2 not configured; storage features disabled");
            None
        }
    };

    let prometheus = metrics::build();

    let host = config.app_host.clone();
    let port = config.app_port;
    let allowed_origins = config.cors_allowed_origins.clone();

    let governor_conf = RateLimitConfig::new(config.rate_limit_rps, config.rate_limit_burst)
        .expect("Failed to build rate limiter config");
    // Built once and cloned through Arc into every Actix worker. Building these
    // inside route configuration would multiply scoped bursts by worker count.
    let auth_governor_conf = routes::auth::build_rate_limiter();
    let client_error_governor_conf = routes::client_errors::build_rate_limiter();
    let csp_report_governor_conf = routes::csp_report::build_rate_limiter();
    let push_governor_conf = routes::push::build_rate_limiter();
    let image_governor_conf = routes::assets::build_image_rate_limiter();

    log::info!("Starting server at {}:{}", host, port);

    HttpServer::new(move || {
        let auth_governor_conf = auth_governor_conf.clone();
        let client_error_governor_conf = client_error_governor_conf.clone();
        let csp_report_governor_conf = csp_report_governor_conf.clone();
        let push_governor_conf = push_governor_conf.clone();
        let image_governor_conf = image_governor_conf.clone();
        let governor_conf = governor_conf.clone();
        // Cap request bodies at the application layer (defense-in-depth: nginx
        // also limits, but this protects direct access and returns a clean 400).
        let json_cfg = web::JsonConfig::default()
            .limit(64 * 1024)
            .error_handler(|_err, _req| {
                actix_web::error::InternalError::from_response(
                    "invalid body",
                    HttpResponse::BadRequest().json(serde_json::json!({
                        "error": "400 Bad Request",
                        "message": "Invalid or oversized request body"
                    })),
                )
                .into()
            });

        // Security headers at the app layer too. In production nginx strips the
        // duplicates (proxy_hide_header) and re-adds them, so these only surface
        // when the backend is reached without the reverse proxy.
        let security_headers = actix_middleware::DefaultHeaders::new()
            .add(("X-Content-Type-Options", "nosniff"))
            .add(("X-Frame-Options", "DENY"))
            .add(("Referrer-Policy", "strict-origin-when-cross-origin"))
            .add(("Cache-Control", "no-store"))
            .add(("Pragma", "no-cache"));

        let mut cors = Cors::default()
            .allowed_methods(vec!["GET", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"])
            .allowed_headers(vec![
                actix_web::http::header::AUTHORIZATION,
                actix_web::http::header::CONTENT_TYPE,
                actix_web::http::header::ACCEPT,
            ])
            .supports_credentials()
            .max_age(3600);

        for origin in &allowed_origins {
            cors = cors.allowed_origin(origin);
        }

        App::new()
            .wrap(cors)
            .wrap(security_headers)
            .wrap(actix_middleware::from_fn(request_id))
            .wrap(
                actix_middleware::Logger::new(LOG_FORMAT)
                    .exclude_regex(CALENDAR_FEED_LOG_EXCLUDE_REGEX)
                    .exclude_regex(METRICS_LOG_EXCLUDE_REGEX),
            )
            .wrap(prometheus.clone())
            // Registered after the metrics middleware, so it is the outermost
            // layer and sees a /metrics request before that middleware answers
            // it. Wrapped the other way round, the scrape endpoint would reply
            // before the guard ever ran.
            .wrap(actix_middleware::from_fn(require_metrics_token))
            .app_data(json_cfg)
            .app_data(web::Data::new(pool.clone()))
            .app_data(web::Data::new(config.clone()))
            .app_data(web::Data::new(tmdb_service.clone()))
            .app_data(web::Data::new(email_service.clone()))
            .app_data(web::Data::new(breach_checker.clone()))
            .app_data(web::Data::new(storage_service.clone()))
            .configure(move |cfg| {
                routes::configure_with_rate_limits(
                    cfg,
                    &auth_governor_conf,
                    &client_error_governor_conf,
                    &csp_report_governor_conf,
                    &push_governor_conf,
                    &image_governor_conf,
                    &governor_conf,
                )
            })
    })
    .bind(format!("{}:{}", host, port))?
    .run()
    .await
}

fn load_local_env() {
    let Ok(current_dir) = std::env::current_dir() else {
        return;
    };
    let repository_root = if current_dir.join("docker-compose.yml").is_file() {
        current_dir.as_path()
    } else {
        current_dir
            .parent()
            .filter(|parent| parent.join("docker-compose.yml").is_file())
            .unwrap_or(current_dir.as_path())
    };

    dotenvy::from_path(repository_root.join(".env")).ok();
}
