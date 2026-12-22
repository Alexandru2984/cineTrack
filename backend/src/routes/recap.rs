//! The yearly recap: the member's own, its share image, and its public link.
//!
//! The link is off until its owner turns it on, shows no name unless they ask
//! for one, and stops working the moment they turn it off. A link that was
//! turned off and one that never existed get the same answer.

use actix_web::{web, HttpRequest, HttpResponse};
use sqlx::PgPool;
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::config::Config;
use crate::dto::stats::*;
use crate::errors::AppError;
use crate::metrics::{record_product_action, ProductAction};
use crate::middleware::auth::require_auth;
use crate::routes::stats::{offset_minutes, parse_year, validated_year};
use crate::routes::title_pages::Language;
use crate::services::recap_card::{self, Layout};
use crate::services::storage::StorageService;
use crate::services::tmdb::TmdbService;

type Query = web::Query<std::collections::HashMap<String, String>>;

/// Cards drawn at once. Each one is a few hundred milliseconds of one core and
/// some ten megabytes, on a server the whole site shares; the rest wait.
static RENDER_SLOTS: Semaphore = Semaphore::const_new(2);

/// The public half. The member's own routes are mounted by `stats::configure`,
/// under the `/stats` scope they have always lived in.
pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.service(
        web::scope("/recaps")
            .route("/{id}", web::get().to(shared_recap))
            .route("/{id}/preview.png", web::get().to(shared_preview))
            .route("/{id}/preview.png", web::head().to(shared_preview)),
    );
}

fn language(code: Option<&str>) -> Language {
    match code {
        Some("ro") => Language::Ro,
        _ => Language::En,
    }
}

pub async fn my_recap(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    query: Query,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let year = parse_year(&query)?;
    let recap =
        crate::services::recap::load(pool.get_ref(), user_id, year, offset_minutes(&query)).await?;
    record_product_action(ProductAction::AnnualRecapViewed);
    Ok(HttpResponse::Ok().json(recap))
}

/// The portrait card, for the member to post wherever they like.
pub async fn my_card(
    pool: web::Data<PgPool>,
    config: web::Data<Config>,
    storage: web::Data<Option<StorageService>>,
    tmdb: web::Data<TmdbService>,
    req: HttpRequest,
    query: Query,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let year = parse_year(&query)?;
    let recap =
        crate::services::recap::load(pool.get_ref(), user_id, year, offset_minutes(&query)).await?;
    if recap.total_watches == 0 {
        return Err(AppError::NotFound("Nothing watched that year".to_string()));
    }
    let png = draw(
        &req,
        &config,
        storage.get_ref(),
        &tmdb,
        recap,
        None,
        language(query.get("lang").map(String::as_str)),
        Layout::Story,
    )
    .await?;
    record_product_action(ProductAction::RecapCardDownloaded);
    Ok(HttpResponse::Ok()
        .content_type("image/png")
        .insert_header(("Cache-Control", "private, no-store"))
        .body(png))
}

pub async fn my_share(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    query: Query,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let share = sqlx::query_as::<_, RecapShare>(
        "SELECT id, year, show_username FROM recap_shares WHERE user_id = $1 AND year = $2",
    )
    .bind(user_id)
    .bind(parse_year(&query)?)
    .fetch_optional(pool.get_ref())
    .await?;
    Ok(HttpResponse::Ok().json(share))
}

/// Turn the link on, or change what it shows. The address stays the same for as
/// long as it is on, so what was already sent keeps working.
pub async fn enable_share(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    body: web::Json<RecapShareRequest>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let year = validated_year(body.year)?;
    if !(-840..=840).contains(&body.utc_offset_minutes) {
        return Err(AppError::BadRequest("Invalid UTC offset".to_string()));
    }
    let share = sqlx::query_as::<_, RecapShare>(
        r#"INSERT INTO recap_shares (user_id, year, show_username, utc_offset_minutes, locale)
        VALUES ($1, $2, $3, $4, $5)
        ON CONFLICT (user_id, year) DO UPDATE
        SET show_username = EXCLUDED.show_username,
            utc_offset_minutes = EXCLUDED.utc_offset_minutes,
            locale = EXCLUDED.locale
        RETURNING id, year, show_username"#,
    )
    .bind(user_id)
    .bind(year)
    .bind(body.show_username)
    .bind(body.utc_offset_minutes)
    .bind(language(body.locale.as_deref()).code())
    .fetch_one(pool.get_ref())
    .await?;
    record_product_action(ProductAction::RecapLinkCreated);
    Ok(HttpResponse::Ok().json(share))
}

pub async fn disable_share(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    query: Query,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    sqlx::query("DELETE FROM recap_shares WHERE user_id = $1 AND year = $2")
        .bind(user_id)
        .bind(parse_year(&query)?)
        .execute(pool.get_ref())
        .await?;
    Ok(HttpResponse::NoContent().finish())
}

/// A public link that is switched on, resolved to its recap.
pub(crate) struct Shared {
    pub username: Option<String>,
    pub language: Language,
    pub recap: WrappedStats,
}

pub(crate) async fn load_shared(pool: &PgPool, id: Uuid) -> Result<Option<Shared>, AppError> {
    let Some((user_id, year, offset, locale, username)) =
        sqlx::query_as::<_, (Uuid, i32, i32, String, Option<String>)>(
            r#"SELECT share.user_id, share.year, share.utc_offset_minutes, share.locale,
                      CASE WHEN share.show_username THEN account.username END
            FROM recap_shares share
            JOIN users account ON account.id = share.user_id
            WHERE share.id = $1"#,
        )
        .bind(id)
        .fetch_optional(pool)
        .await?
    else {
        return Ok(None);
    };
    let mut recap = crate::services::recap::load(pool, user_id, year, offset).await?;
    // Between the member and their own library; a visitor has no use for it.
    recap.backfilled_watches = 0;
    Ok(Some(Shared {
        username,
        language: language(Some(&locale)),
        recap,
    }))
}

fn not_shared() -> AppError {
    AppError::NotFound("This recap is not shared".to_string())
}

async fn shared_recap(
    pool: web::Data<PgPool>,
    path: web::Path<Uuid>,
) -> Result<HttpResponse, AppError> {
    let shared = load_shared(pool.get_ref(), path.into_inner())
        .await?
        .ok_or_else(not_shared)?;
    record_product_action(ProductAction::SharedRecapViewed);
    // Not stored anywhere: switching the link off has to work at once.
    Ok(HttpResponse::Ok()
        .insert_header(("Cache-Control", "no-store"))
        .json(SharedRecap {
            username: shared.username,
            recap: shared.recap,
        }))
}

/// The landscape card a messenger shows under the link.
async fn shared_preview(
    pool: web::Data<PgPool>,
    config: web::Data<Config>,
    storage: web::Data<Option<StorageService>>,
    tmdb: web::Data<TmdbService>,
    req: HttpRequest,
    path: web::Path<Uuid>,
) -> Result<HttpResponse, AppError> {
    let shared = load_shared(pool.get_ref(), path.into_inner())
        .await?
        .ok_or_else(not_shared)?;
    let png = draw(
        &req,
        &config,
        storage.get_ref(),
        &tmdb,
        shared.recap,
        shared.username,
        shared.language,
        Layout::Preview,
    )
    .await?;
    // Ten minutes: long enough for one link pasted into a busy group, short
    // enough that a link switched off does not linger at the edge.
    Ok(HttpResponse::Ok()
        .content_type("image/png")
        .insert_header(("Cache-Control", "public, max-age=600"))
        .body(png))
}

#[allow(clippy::too_many_arguments)]
async fn draw(
    req: &HttpRequest,
    config: &Config,
    storage: &Option<StorageService>,
    tmdb: &TmdbService,
    recap: WrappedStats,
    username: Option<String>,
    language: Language,
    layout: Layout,
) -> Result<Vec<u8>, AppError> {
    let mut posters = Vec::with_capacity(recap_card::POSTERS);
    for title in recap.top_shows.iter().take(recap_card::POSTERS) {
        let spec = title
            .poster_path
            .as_deref()
            .map(|path| format!("w342/{}", path.trim_start_matches('/')));
        // A poster that cannot be had leaves a plain card in its place. The
        // picture is about the year, not about one image server.
        posters.push(match spec {
            Some(spec) => crate::routes::assets::cached_poster(req, storage, config, tmdb, &spec)
                .await
                .ok(),
            None => None,
        });
    }

    let _slot = RENDER_SLOTS
        .acquire()
        .await
        .map_err(|error| AppError::from(anyhow::Error::from(error)))?;
    web::block(move || recap_card::render(&recap, username.as_deref(), posters, language, layout))
        .await
        .map_err(|error| AppError::from(anyhow::Error::from(error)))?
        .map_err(AppError::from)
}
