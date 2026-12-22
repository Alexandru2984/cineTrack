//! Pictures of one title or episode, for the member to send.
//!
//! Signed-in only: a card carries the member's own status and rating. What the
//! recap needs to draw its pictures lives here too.

use actix_web::{web, HttpRequest, HttpResponse};
use sqlx::PgPool;
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::config::Config;
use crate::errors::AppError;
use crate::metrics::{record_product_action, ProductAction};
use crate::middleware::auth::require_auth;
use crate::routes::title_pages::Language;
use crate::services::share_card::Picture;
use crate::services::storage::StorageService;
use crate::services::title_card::{self, Occasion, TitleCard};
use crate::services::tmdb::TmdbService;

/// Cards drawn at once. Each one is a few hundred milliseconds of one core and
/// some ten megabytes, on a server the whole site shares; the rest wait.
static RENDER_SLOTS: Semaphore = Semaphore::const_new(2);

#[derive(serde::Deserialize)]
pub struct CardQuery {
    #[serde(rename = "type")]
    media_type: Option<String>,
    /// `ro` or `en`: what the card says.
    lang: Option<String>,
    /// The locale a film's or series' title is shown in, as on its own page.
    language: Option<String>,
}

pub(crate) fn language(code: Option<&str>) -> Language {
    match code {
        Some("ro") => Language::Ro,
        _ => Language::En,
    }
}

/// A picture for a card, or nothing: one that cannot be had leaves a plain
/// panel in its place rather than failing the card.
pub(crate) async fn picture(
    req: &HttpRequest,
    storage: &Option<StorageService>,
    config: &Config,
    tmdb: &TmdbService,
    size: &str,
    path: Option<&str>,
) -> Option<Picture> {
    let spec = format!("{size}/{}", path?.trim_start_matches('/'));
    crate::routes::assets::cached_poster(req, storage, config, tmdb, &spec)
        .await
        .ok()
}

/// Run a drawing off the async workers, a few at a time.
pub(crate) async fn drawn(
    draw: impl FnOnce() -> anyhow::Result<Vec<u8>> + Send + 'static,
) -> Result<Vec<u8>, AppError> {
    let _slot = RENDER_SLOTS
        .acquire()
        .await
        .map_err(|error| AppError::from(anyhow::Error::from(error)))?;
    web::block(draw)
        .await
        .map_err(|error| AppError::from(anyhow::Error::from(error)))?
        .map_err(AppError::from)
}

/// A picture made for one member: theirs alone, and never stored.
pub(crate) fn private_png(png: Vec<u8>) -> HttpResponse {
    HttpResponse::Ok()
        .content_type("image/png")
        .insert_header(("Cache-Control", "private, no-store"))
        .body(png)
}

#[derive(sqlx::FromRow)]
struct TitleRow {
    id: Uuid,
    title: String,
    poster_path: Option<String>,
    year: Option<i32>,
    genres: Vec<String>,
    status: Option<String>,
    rating: Option<i16>,
}

pub async fn title(
    pool: web::Data<PgPool>,
    config: web::Data<Config>,
    storage: web::Data<Option<StorageService>>,
    tmdb: web::Data<TmdbService>,
    req: HttpRequest,
    path: web::Path<i32>,
    query: web::Query<CardQuery>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let media_type = match query.media_type.as_deref() {
        Some("tv") => "tv",
        _ => "movie",
    };
    // Only what the catalogue holds, which is every title whose page has been
    // opened. A card is no reason to go and fetch one.
    let row = sqlx::query_as::<_, TitleRow>(concat!(
        r#"SELECT m.id, m.title, m.poster_path,
                  EXTRACT(YEAR FROM m.release_date)::int AS year,
                  ARRAY(
                      SELECT "#,
        crate::services::recap::genre_name!(),
        r#" FROM jsonb_array_elements(
                          CASE WHEN jsonb_typeof(m.genres) = 'array' THEN m.genres ELSE '[]'::jsonb END
                      ) WITH ORDINALITY AS listed (genre, place)
                      WHERE NULLIF(btrim(genre->>'name'), '') IS NOT NULL
                      ORDER BY place
                      LIMIT 2
                  ) AS genres,
                  tracked.status, tracked.rating
           FROM media m
           LEFT JOIN user_media tracked ON tracked.media_id = m.id AND tracked.user_id = $3
           WHERE m.tmdb_id = $1 AND m.media_type = $2"#
    ))
    .bind(path.into_inner())
    .bind(media_type)
    .bind(user_id)
    .fetch_optional(pool.get_ref())
    .await?
    .ok_or_else(|| AppError::NotFound("Media not found".to_string()))?;

    let localized = crate::services::catalog::localized_title(
        pool.get_ref(),
        row.id,
        query.language.as_deref(),
    )
    .await?;
    let card = TitleCard {
        occasion: Occasion::from_status(row.status.as_deref()),
        series: None,
        title: localized.unwrap_or(row.title),
        facts: row
            .year
            .map(|year| year.to_string())
            .into_iter()
            .chain(row.genres)
            .collect(),
        rating: row.rating,
        wide: false,
    };
    let poster = row.poster_path.as_deref();
    let poster = picture(&req, storage.get_ref(), &config, &tmdb, "w780", poster).await;
    let words = language(query.lang.as_deref());
    let png = drawn(move || title_card::render(&card, poster, words)).await?;
    record_product_action(ProductAction::TitleCardDownloaded);
    Ok(private_png(png))
}

#[derive(sqlx::FromRow)]
struct EpisodeRow {
    series: String,
    poster_path: Option<String>,
    still_path: Option<String>,
    season_number: i32,
    episode_number: i32,
    name: Option<String>,
    air_year: Option<i32>,
    watched: bool,
    planned: bool,
}

pub async fn episode(
    pool: web::Data<PgPool>,
    config: web::Data<Config>,
    storage: web::Data<Option<StorageService>>,
    tmdb: web::Data<TmdbService>,
    req: HttpRequest,
    path: web::Path<Uuid>,
    query: web::Query<CardQuery>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let episode_id = path.into_inner();
    let row = sqlx::query_as::<_, EpisodeRow>(
        r#"SELECT m.title AS series, m.poster_path, e.still_path,
                  s.season_number, e.episode_number, NULLIF(btrim(e.name), '') AS name,
                  EXTRACT(YEAR FROM e.air_date)::int AS air_year,
                  EXISTS (SELECT 1 FROM watch_history
                          WHERE user_id = $2 AND episode_id = e.id) AS watched,
                  EXISTS (SELECT 1 FROM episode_plans
                          WHERE user_id = $2 AND episode_id = e.id) AS planned
           FROM episodes e
           JOIN seasons s ON s.id = e.season_id
           JOIN media m ON m.id = s.media_id AND m.media_type = 'tv'
           WHERE e.id = $1"#,
    )
    .bind(episode_id)
    .bind(user_id)
    .fetch_optional(pool.get_ref())
    .await?
    .ok_or_else(|| AppError::NotFound("Episode not found".to_string()))?;

    let words = language(query.lang.as_deref());
    let still = match row.still_path.as_deref() {
        Some(path) => picture(&req, storage.get_ref(), &config, &tmdb, "w780", Some(path)).await,
        None => None,
    };
    // Without a still the series' poster stands in, in its own shape.
    let (image, wide) = match still {
        Some(still) => (Some(still), true),
        None => (
            picture(
                &req,
                storage.get_ref(),
                &config,
                &tmdb,
                "w780",
                row.poster_path.as_deref(),
            )
            .await,
            false,
        ),
    };
    let number = row.episode_number;
    let card = TitleCard {
        occasion: match (row.watched, row.planned) {
            (true, _) => Some(Occasion::Watched),
            (false, true) => Some(Occasion::Planned),
            (false, false) => None,
        },
        series: Some(row.series),
        title: row.name.unwrap_or_else(|| match words {
            Language::Ro => format!("Episodul {number}"),
            Language::En => format!("Episode {number}"),
        }),
        facts: std::iter::once(format!("S{:02}E{number:02}", row.season_number))
            .chain(row.air_year.map(|year| year.to_string()))
            .collect(),
        rating: None,
        wide,
    };
    let png = drawn(move || title_card::render(&card, image, words)).await?;
    record_product_action(ProductAction::TitleCardDownloaded);
    Ok(private_png(png))
}
