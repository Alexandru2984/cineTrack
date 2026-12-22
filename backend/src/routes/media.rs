use actix_web::{web, HttpRequest, HttpResponse};
use sqlx::PgPool;
use uuid::Uuid;
use validator::Validate;

use crate::dto::media::*;
use crate::errors::AppError;
use crate::middleware::auth::require_auth;
use crate::models::{Episode, Media, Season};
use crate::routes::cards;
use crate::services::catalog;
use crate::services::discovery as discovery_service;
use crate::services::release_schedule::ReleaseScheduleOptions;
use crate::services::streaming;
use crate::services::tmdb::TmdbService;
use crate::services::tonight::{load_tonight, TonightFilter};

pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.service(
        web::scope("/media")
            .route("/search", web::get().to(search))
            .route("/discovery", web::get().to(discovery))
            .route(
                "/discovery/dismiss/{media_type}/{tmdb_id}",
                web::post().to(dismiss_recommendation),
            )
            .route(
                "/discovery/dismiss/{media_type}/{tmdb_id}",
                web::delete().to(restore_recommendation),
            )
            .route("/tonight", web::get().to(tonight))
            .route("/well-known", web::get().to(well_known))
            .route("/streaming-services", web::get().to(streaming_services))
            .route(
                "/streaming-services/{provider_id}",
                web::put().to(add_streaming_service),
            )
            .route(
                "/streaming-services/{provider_id}",
                web::delete().to(remove_streaming_service),
            )
            .route("/episodes/{episode_id}", web::get().to(get_episode_detail))
            .route(
                "/episodes/{episode_id}/card.png",
                web::get().to(cards::episode),
            )
            .route(
                "/episodes/{episode_id}/reaction",
                web::put().to(set_episode_reaction),
            )
            .route(
                "/episodes/{episode_id}/reaction",
                web::delete().to(remove_episode_reaction),
            )
            .route("/{id}", web::get().to(get_detail))
            .route("/{id}/card.png", web::get().to(cards::title))
            .route("/{id}/watch-providers", web::get().to(get_watch_providers))
            .route(
                "/{id}/community-rating",
                web::get().to(get_community_rating),
            )
            .route("/{id}/seasons", web::get().to(get_seasons))
            .route(
                "/{id}/seasons/{season_number}/episodes",
                web::get().to(get_episodes),
            ),
    );
}

async fn get_episode_detail(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    path: web::Path<Uuid>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let episode_id = path.into_inner();
    let detail = sqlx::query_as::<_, EpisodeDetailResponse>(
        r#"SELECT
            episodes.id AS episode_id,
            media.id AS media_id,
            media.tmdb_id,
            media.title,
            media.poster_path,
            media.backdrop_path,
            seasons.id AS season_id,
            seasons.season_number,
            seasons.name AS season_name,
            episodes.episode_number,
            episodes.name AS episode_name,
            episodes.overview,
            episodes.runtime_minutes,
            episodes.air_date,
            episodes.still_path,
            tracked.status AS tracking_status,
            episode_has_aired(episodes.air_date, media.origin_country, media.streaming_only) AS is_available,
            COALESCE(history.watch_count, 0) > 0 AS is_watched,
            plans.episode_id IS NOT NULL AS is_planned,
            COALESCE(history.watch_count, 0) AS watch_count,
            history.last_watched_at
        FROM episodes
        JOIN seasons ON seasons.id = episodes.season_id
        JOIN media ON media.id = seasons.media_id AND media.media_type = 'tv'
        LEFT JOIN user_media tracked
          ON tracked.media_id = media.id AND tracked.user_id = $2
        LEFT JOIN episode_plans plans
          ON plans.episode_id = episodes.id AND plans.user_id = $2
        LEFT JOIN LATERAL (
            SELECT COUNT(*) AS watch_count,
                MAX(watched_at) FILTER (WHERE date_known) AS last_watched_at
            FROM watch_history
            WHERE user_id = $2 AND episode_id = episodes.id
        ) history ON TRUE
        WHERE episodes.id = $1"#,
    )
    .bind(episode_id)
    .bind(user_id)
    .fetch_optional(pool.get_ref())
    .await?
    .ok_or_else(|| AppError::NotFound("Episode not found".to_string()))?;

    let mut detail = detail;
    detail.reactions = sqlx::query_as::<_, ReactionCount>(
        "SELECT reaction, count(*) AS count FROM episode_reactions
         WHERE episode_id = $1 GROUP BY reaction ORDER BY count DESC, reaction",
    )
    .bind(episode_id)
    .fetch_all(pool.get_ref())
    .await?;
    detail.my_reaction = sqlx::query_scalar::<_, String>(
        "SELECT reaction FROM episode_reactions WHERE episode_id = $1 AND user_id = $2",
    )
    .bind(episode_id)
    .bind(user_id)
    .fetch_optional(pool.get_ref())
    .await?;

    Ok(HttpResponse::Ok().json(detail))
}

async fn discovery(
    pool: web::Data<PgPool>,
    tmdb: web::Data<TmdbService>,
    req: HttpRequest,
    query: web::Query<DiscoveryQuery>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    query.validate()?;
    let response = discovery_service::load_discovery(
        pool.get_ref(),
        tmdb.get_ref(),
        user_id,
        query.language.as_deref(),
    )
    .await?;
    Ok(HttpResponse::Ok().json(response))
}

/// "Not interested", from a discovery card.
///
/// The recommender had no way for a member to say no: every signal it learned
/// from was a form of yes. This both hides the title and takes its genres off
/// the profile.
async fn dismiss_recommendation(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    path: web::Path<(String, String)>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let (media_type, tmdb_id) = path.into_inner();
    if media_type != "movie" && media_type != "tv" {
        return Err(AppError::BadRequest("Unsupported media type".to_string()));
    }
    let tmdb_id = parse_tmdb_id(&tmdb_id)?;
    discovery_service::dismiss_recommendation(pool.get_ref(), user_id, tmdb_id, &media_type)
        .await?;
    Ok(HttpResponse::NoContent().finish())
}

/// Takes a "not interested" back.
async fn restore_recommendation(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    path: web::Path<(String, String)>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let (media_type, tmdb_id) = path.into_inner();
    let tmdb_id = parse_tmdb_id(&tmdb_id)?;
    discovery_service::restore_recommendation(pool.get_ref(), user_id, tmdb_id, &media_type)
        .await?;
    Ok(HttpResponse::NoContent().finish())
}

async fn tonight(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    query: web::Query<TonightQuery>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    query.validate()?;
    let response = load_tonight(
        pool.get_ref(),
        user_id,
        TonightFilter {
            media_type: query.media_type.as_deref(),
            genre: query.genre.as_deref(),
            language: query.language.as_deref(),
            with: query.with.as_deref(),
        },
    )
    .await?;
    crate::metrics::record_product_action(match query.with {
        Some(_) => crate::metrics::ProductAction::TogetherViewed,
        None => crate::metrics::ProductAction::TonightViewed,
    });
    Ok(HttpResponse::Ok().json(response))
}

/// Without what the member has already dealt with.
async fn well_known(
    pool: web::Data<PgPool>,
    tmdb: web::Data<TmdbService>,
    req: HttpRequest,
    query: web::Query<DiscoveryQuery>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    query.validate()?;
    let mut titles = tmdb
        .get_well_known(pool.get_ref(), query.language.as_deref())
        .await?;
    let (films, series) = tokio::try_join!(
        discovery_service::load_tracked_tmdb_ids(pool.get_ref(), user_id, "movie"),
        discovery_service::load_tracked_tmdb_ids(pool.get_ref(), user_id, "tv"),
    )?;
    titles.retain(|title| {
        let tracked = match title.media_type.as_deref() {
            Some("tv") => &series,
            _ => &films,
        };
        !tracked.contains(&title.id)
    });
    Ok(HttpResponse::Ok().json(titles))
}

async fn streaming_services(
    pool: web::Data<PgPool>,
    tmdb: web::Data<TmdbService>,
    req: HttpRequest,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    Ok(HttpResponse::Ok()
        .json(streaming::list_services(pool.get_ref(), tmdb.get_ref(), user_id).await?))
}

async fn add_streaming_service(
    pool: web::Data<PgPool>,
    tmdb: web::Data<TmdbService>,
    req: HttpRequest,
    path: web::Path<String>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let provider_id = parse_tmdb_id(&path)?;
    streaming::add_service(pool.get_ref(), user_id, provider_id).await?;

    // The hourly job would get to it, but the member is about to look. Only one
    // run goes on at a time, so ticking five services starts one.
    actix_web::rt::spawn(async move {
        let options = ReleaseScheduleOptions {
            budget: 500,
            request_delay: std::time::Duration::from_millis(100),
        };
        if let Err(error) =
            streaming::sync_streaming_availability(pool.get_ref(), tmdb.get_ref(), options).await
        {
            log::error!("streaming availability after a service was picked failed: {error}");
        }
    });
    Ok(HttpResponse::NoContent().finish())
}

async fn remove_streaming_service(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    path: web::Path<String>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let provider_id = parse_tmdb_id(&path)?;
    streaming::remove_service(pool.get_ref(), user_id, provider_id).await?;
    Ok(HttpResponse::NoContent().finish())
}

fn parse_tmdb_id(value: &str) -> Result<i32, AppError> {
    let id = value
        .parse::<i32>()
        .map_err(|_| AppError::BadRequest("Invalid ID".to_string()))?;
    if id <= 0 {
        return Err(AppError::BadRequest("TMDB ID must be positive".to_string()));
    }
    Ok(id)
}

fn validate_season_number(season_number: i32) -> Result<(), AppError> {
    use crate::services::tmdb::MAX_SEASON_NUMBER;
    if (0..=MAX_SEASON_NUMBER).contains(&season_number) {
        Ok(())
    } else {
        Err(AppError::BadRequest(format!(
            "Season number must be between 0 and {MAX_SEASON_NUMBER}"
        )))
    }
}

fn cached_media_response(media: Media) -> MediaResponse {
    MediaResponse {
        id: media.id.to_string(),
        tmdb_id: media.tmdb_id,
        media_type: media.media_type,
        title: media.title,
        original_title: media.original_title,
        overview: media.overview,
        poster_path: media.poster_path,
        backdrop_path: media.backdrop_path,
        release_date: media.release_date,
        status: media.status,
        genres: media.genres,
        runtime_minutes: media.runtime_minutes,
        vote_average: media.tmdb_vote_average,
    }
}

fn cached_season_response(season: Season) -> SeasonResponse {
    SeasonResponse {
        id: season.id.to_string(),
        season_number: season.season_number,
        name: season.name,
        episode_count: season.episode_count,
        air_date: season.air_date,
    }
}

fn cached_episode_response(episode: Episode) -> EpisodeResponse {
    EpisodeResponse {
        id: episode.id.to_string(),
        episode_number: episode.episode_number,
        name: episode.name,
        overview: episode.overview,
        runtime_minutes: episode.runtime_minutes,
        air_date: episode.air_date,
        still_path: episode.still_path,
    }
}

async fn search(
    pool: web::Data<PgPool>,
    tmdb: web::Data<TmdbService>,
    req: HttpRequest,
    query: web::Query<SearchQuery>,
) -> Result<HttpResponse, AppError> {
    require_auth(&req).await?;
    query.validate()?;
    let page = query.page.unwrap_or(1);
    let provider = tmdb
        .search_cached(
            pool.get_ref(),
            &query.q,
            query.media_type.as_deref(),
            Some(page),
            query.language.as_deref(),
        )
        .await;
    let results = match provider {
        Ok(results) => {
            let cache_english_summaries = query.language.as_deref().is_none_or(|language| {
                language.eq_ignore_ascii_case("en") || language.eq_ignore_ascii_case("en-US")
            });
            if cache_english_summaries {
                if let Err(error) = catalog::cache_search_results(
                    pool.get_ref(),
                    &results,
                    query.media_type.as_deref(),
                )
                .await
                {
                    log::warn!("Could not cache TMDB search summaries: {error}");
                }
            }
            results
        }
        Err(provider_error) => {
            match catalog::search_local(
                pool.get_ref(),
                &query.q,
                query.media_type.as_deref(),
                page,
                query.language.as_deref(),
            )
            .await
            {
                Ok(response) if !response.results.is_empty() => {
                    crate::metrics::record_tmdb_cache("local_search", "fallback");
                    log::warn!("Serving local catalog results after TMDB search failure");
                    response
                }
                Ok(_) => return Err(provider_error),
                Err(local_error) => {
                    log::warn!("Local catalog search failed: {local_error}");
                    return Err(provider_error);
                }
            }
        }
    };

    Ok(HttpResponse::Ok().json(results))
}

async fn get_detail(
    pool: web::Data<PgPool>,
    tmdb: web::Data<TmdbService>,
    req: HttpRequest,
    path: web::Path<String>,
    query: web::Query<MediaDetailQuery>,
) -> Result<HttpResponse, AppError> {
    require_auth(&req).await?;
    query.validate()?;
    let id_str = path.into_inner();
    let media_type = query.media_type.as_deref().unwrap_or("movie");
    let language = query.language.as_deref();

    // Try UUID first (local media), then TMDB ID.
    if let Ok(uuid) = id_str.parse::<Uuid>() {
        let media = sqlx::query_as::<_, crate::models::Media>("SELECT * FROM media WHERE id = $1")
            .bind(uuid)
            .fetch_optional(pool.get_ref())
            .await?
            .ok_or_else(|| AppError::NotFound("Media not found".to_string()))?;
        let media = tmdb
            .get_or_cache_media(pool.get_ref(), media.tmdb_id, &media.media_type)
            .await?;
        let localized_title = catalog::localized_title(pool.get_ref(), media.id, language).await?;
        let mut response = cached_media_response(media);
        if let Some(title) = localized_title {
            response.title = title;
        }
        return Ok(HttpResponse::Ok().json(response));
    }

    let tmdb_id = parse_tmdb_id(&id_str)?;
    let media = tmdb
        .get_or_cache_media(pool.get_ref(), tmdb_id, media_type)
        .await?;
    let localized_title = catalog::localized_title(pool.get_ref(), media.id, language).await?;
    let mut response = cached_media_response(media);
    if let Some(title) = localized_title {
        response.title = title;
    }
    // Keep the existing response contract for numeric detail URLs.
    response.id = tmdb_id.to_string();
    Ok(HttpResponse::Ok().json(response))
}

fn normalize_region(raw: &str) -> Result<String, AppError> {
    let region = raw.trim().to_ascii_uppercase();
    if region.len() == 2 && region.bytes().all(|byte| byte.is_ascii_uppercase()) {
        Ok(region)
    } else {
        Err(AppError::BadRequest(
            "region must be a two-letter ISO code".to_string(),
        ))
    }
}

/// Aggregate rating for a title from Văzute's own users (distinct from TMDB's
/// `vote_average`). Addressed like the detail route: a local media UUID, or a
/// TMDB id plus `?type=`. Below the display floor only the count is returned;
/// see `build_community_rating`.
async fn get_community_rating(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    path: web::Path<String>,
    query: web::Query<MediaDetailQuery>,
) -> Result<HttpResponse, AppError> {
    require_auth(&req).await?;
    query.validate()?;
    let id_str = path.into_inner();

    // Resolve to a local media row. A title nobody has tracked has no local row
    // and therefore no ratings, which folds to a zero aggregate.
    let media_id: Option<Uuid> = if let Ok(uuid) = id_str.parse::<Uuid>() {
        Some(uuid)
    } else {
        let tmdb_id = id_str
            .parse::<i32>()
            .map_err(|_| AppError::BadRequest("Invalid media id".to_string()))?;
        let media_type = query.media_type.as_deref().unwrap_or("movie");
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM media WHERE tmdb_id = $1 AND media_type = $2")
            .bind(tmdb_id)
            .bind(media_type)
            .fetch_optional(pool.get_ref())
            .await?
    };

    let counts_by_score = match media_id {
        Some(id) => {
            sqlx::query_as::<_, (i16, i64)>(
                "SELECT rating, COUNT(*) FROM user_media \
             WHERE media_id = $1 AND rating IS NOT NULL GROUP BY rating",
            )
            .bind(id)
            .fetch_all(pool.get_ref())
            .await?
        }
        None => Vec::new(),
    };

    Ok(HttpResponse::Ok().json(build_community_rating(&counts_by_score)))
}

async fn get_watch_providers(
    pool: web::Data<PgPool>,
    tmdb: web::Data<TmdbService>,
    req: HttpRequest,
    path: web::Path<String>,
    query: web::Query<WatchProvidersQuery>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let id_str = path.into_inner();

    // Resolve the TMDB id + media type: a UUID names a local row; otherwise the
    // path is a numeric TMDB id and the type comes from the query (default movie).
    let (tmdb_id, media_type) = if let Ok(uuid) = id_str.parse::<Uuid>() {
        let media = sqlx::query_as::<_, Media>("SELECT * FROM media WHERE id = $1")
            .bind(uuid)
            .fetch_optional(pool.get_ref())
            .await?
            .ok_or_else(|| AppError::NotFound("Media not found".to_string()))?;
        (media.tmdb_id, media.media_type)
    } else {
        let tmdb_id = parse_tmdb_id(&id_str)?;
        let media_type = query.media_type.as_deref().unwrap_or("movie");
        if !matches!(media_type, "movie" | "tv") {
            return Err(AppError::BadRequest("Invalid media type".to_string()));
        }
        (tmdb_id, media_type.to_string())
    };

    // Region: an explicit query wins, else the user's saved calendar country
    // (default RO), so availability matches where they watch.
    let region = match query.region.as_deref() {
        Some(raw) => normalize_region(raw)?,
        None => streaming::country(pool.get_ref(), user_id).await?,
    };

    let providers = tmdb
        .get_watch_providers(pool.get_ref(), &media_type, tmdb_id)
        .await?;
    let region_data = providers.results.get(&region).cloned().unwrap_or_default();
    crate::metrics::record_product_action(crate::metrics::ProductAction::WatchProvidersViewed);
    Ok(HttpResponse::Ok().json(region_data.into_response(region)))
}

async fn get_seasons(
    pool: web::Data<PgPool>,
    tmdb: web::Data<TmdbService>,
    req: HttpRequest,
    path: web::Path<String>,
) -> Result<HttpResponse, AppError> {
    require_auth(&req).await?;
    let id_str = path.into_inner();

    let media = if let Ok(uuid) = id_str.parse::<Uuid>() {
        sqlx::query_as::<_, Media>("SELECT * FROM media WHERE id = $1")
            .bind(uuid)
            .fetch_optional(pool.get_ref())
            .await?
            .ok_or_else(|| AppError::NotFound("Media not found".to_string()))?
    } else {
        let tmdb_id = parse_tmdb_id(&id_str)?;
        tmdb.get_or_cache_media(pool.get_ref(), tmdb_id, "tv")
            .await?
    };
    if media.media_type != "tv" {
        return Err(AppError::BadRequest(
            "Seasons are only available for TV series".to_string(),
        ));
    }
    let media = tmdb
        .get_or_cache_media(pool.get_ref(), media.tmdb_id, "tv")
        .await?;
    let seasons = sqlx::query_as::<_, Season>(
        "SELECT * FROM seasons WHERE media_id = $1 ORDER BY season_number",
    )
    .bind(media.id)
    .fetch_all(pool.get_ref())
    .await?
    .into_iter()
    .map(cached_season_response)
    .collect::<Vec<_>>();

    Ok(HttpResponse::Ok().json(seasons))
}

async fn cached_episodes_for_media(
    pool: &PgPool,
    tmdb: &TmdbService,
    media: Media,
    season_number: i32,
) -> Result<Vec<EpisodeResponse>, AppError> {
    let episodes = match tmdb
        .cache_season_episodes(pool, &media, season_number)
        .await
    {
        Ok(episodes) => episodes,
        Err(AppError::NotFound(_)) => {
            let refreshed = tmdb.refresh_media(pool, media.tmdb_id, "tv").await?;
            tmdb.cache_season_episodes(pool, &refreshed, season_number)
                .await?
        }
        Err(error) => return Err(error),
    };
    Ok(episodes.into_iter().map(cached_episode_response).collect())
}

async fn get_episodes(
    pool: web::Data<PgPool>,
    tmdb: web::Data<TmdbService>,
    req: HttpRequest,
    path: web::Path<(String, i32)>,
) -> Result<HttpResponse, AppError> {
    require_auth(&req).await?;
    let (id_str, season_number) = path.into_inner();
    validate_season_number(season_number)?;

    let media = if let Ok(uuid) = id_str.parse::<Uuid>() {
        sqlx::query_as::<_, Media>("SELECT * FROM media WHERE id = $1")
            .bind(uuid)
            .fetch_optional(pool.get_ref())
            .await?
            .ok_or_else(|| AppError::NotFound("Media not found".to_string()))?
    } else {
        let tmdb_id = parse_tmdb_id(&id_str)?;
        tmdb.get_or_cache_media(pool.get_ref(), tmdb_id, "tv")
            .await?
    };
    if media.media_type != "tv" {
        return Err(AppError::BadRequest(
            "Episodes are only available for TV series".to_string(),
        ));
    }
    let media = tmdb
        .get_or_cache_media(pool.get_ref(), media.tmdb_id, "tv")
        .await?;
    let episodes =
        cached_episodes_for_media(pool.get_ref(), tmdb.get_ref(), media, season_number).await?;
    Ok(HttpResponse::Ok().json(episodes))
}

/// Set or replace the viewer's reaction to an episode.
///
/// Reacting requires having watched it. That keeps the counts meaningful, and
/// it makes reacting to something unaired impossible without a second rule —
/// you cannot have watched what has not aired.
async fn set_episode_reaction(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    path: web::Path<Uuid>,
    body: web::Json<SetEpisodeReactionRequest>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    crate::services::legal::require_current_terms(pool.get_ref(), user_id).await?;
    let episode_id = path.into_inner();
    body.validate()?;

    let watched = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM watch_history WHERE user_id = $1 AND episode_id = $2)",
    )
    .bind(user_id)
    .bind(episode_id)
    .fetch_one(pool.get_ref())
    .await?;
    if !watched {
        return Err(AppError::BadRequest(
            "Mark the episode as watched before reacting to it".to_string(),
        ));
    }

    sqlx::query(
        r#"INSERT INTO episode_reactions (user_id, episode_id, reaction)
        VALUES ($1, $2, $3)
        ON CONFLICT (user_id, episode_id)
        DO UPDATE SET reaction = EXCLUDED.reaction, updated_at = NOW()"#,
    )
    .bind(user_id)
    .bind(episode_id)
    .bind(&body.reaction)
    .execute(pool.get_ref())
    .await?;

    Ok(HttpResponse::Ok().json(serde_json::json!({ "reaction": body.reaction })))
}

async fn remove_episode_reaction(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    path: web::Path<Uuid>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let episode_id = path.into_inner();

    sqlx::query("DELETE FROM episode_reactions WHERE user_id = $1 AND episode_id = $2")
        .bind(user_id)
        .bind(episode_id)
        .execute(pool.get_ref())
        .await?;

    Ok(HttpResponse::Ok().json(serde_json::json!({ "message": "Reaction removed" })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_season_numbered_by_year_is_accepted() {
        assert!(validate_season_number(2026).is_ok());
        assert!(validate_season_number(0).is_ok());
        assert!(validate_season_number(-1).is_err());
        assert!(validate_season_number(10_000).is_err());
    }
}
