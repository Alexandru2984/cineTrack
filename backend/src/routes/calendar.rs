use actix_web::{web, HttpRequest, HttpResponse};
use chrono::{DateTime, Utc};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::config::Config;
use crate::dto::calendar::*;
use crate::errors::AppError;
use crate::middleware::auth::require_auth;
use crate::services::ical::{build_calendar, FeedEvent};
use crate::services::quota;
use crate::services::security_activity::{self, SecurityActivityKind};
use crate::services::streaming::country;
use crate::utils::calendar_feed;

/// How far ahead the subscribable feed looks, and a cap on entries so a huge
/// library cannot produce an unbounded document.
const FEED_HORIZON_DAYS: i64 = 180;
const FEED_MAX_EVENTS: i64 = 1000;

pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.service(
        web::scope("/calendar")
            .route("/up-next", web::get().to(up_next_episodes))
            .route("/new", web::get().to(new_episodes))
            .route("/upcoming", web::get().to(upcoming_releases))
            .route("/summary", web::get().to(calendar_summary))
            // The unauthenticated feed URL: the token in the path is the sole
            // credential. Registered before the authenticated `/feed` routes;
            // the extra path segment keeps them distinct.
            .route("/feed/{token}", web::get().to(serve_feed))
            .route("/feed", web::get().to(feed_status))
            .route("/feed", web::post().to(enable_feed))
            .route("/feed", web::delete().to(disable_feed))
            .route("/preferences", web::get().to(get_preferences))
            .route("/preferences", web::put().to(update_preferences))
            .route("/episodes/{episode_id}/plan", web::put().to(plan_episode))
            .route(
                "/episodes/{episode_id}/plan",
                web::delete().to(unplan_episode),
            )
            .route(
                "/episodes/{episode_id}/watched",
                web::post().to(mark_episode_watched),
            ),
    );
}

async fn new_episodes(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    query: web::Query<NewCalendarQuery>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let params = query.resolve()?;
    let (before_date, before_id) = params
        .cursor
        .map_or((None, None), |(date, id)| (Some(date), Some(id)));
    let mut items = sqlx::query_as::<_, CalendarEpisode>(
        r#"SELECT
            episodes.id AS episode_id,
            media.id AS media_id,
            media.tmdb_id,
            media.title,
            media.poster_path,
            seasons.season_number,
            episodes.episode_number,
            episodes.name AS episode_name,
            episodes.runtime_minutes,
            episodes.air_date,
            episodes.still_path,
            EXISTS (
                SELECT 1 FROM episode_plans plans
                WHERE plans.user_id = $1 AND plans.episode_id = episodes.id
            ) AS is_planned
        FROM user_media tracked
        JOIN media ON media.id = tracked.media_id AND media.media_type = 'tv'
        JOIN seasons ON seasons.media_id = media.id
        JOIN episodes ON episodes.season_id = seasons.id
        WHERE tracked.user_id = $1
          AND tracked.status <> 'dropped'
          AND episodes.air_date <= $2
          AND ($5 OR seasons.season_number > 0)
          AND NOT EXISTS (
              SELECT 1 FROM watch_history history
              WHERE history.user_id = $1 AND history.episode_id = episodes.id
          )
          AND (
              $3::date IS NULL
              OR episodes.air_date < $3
              OR (
                  episodes.air_date = $3
                  AND (media.title, media.id, seasons.season_number, episodes.episode_number, episodes.id)
                      > (
                          SELECT anchor_media.title, anchor_media.id, anchor_season.season_number,
                                 anchor.episode_number, anchor.id
                          FROM episodes anchor
                          JOIN seasons anchor_season ON anchor_season.id = anchor.season_id
                          JOIN media anchor_media ON anchor_media.id = anchor_season.media_id
                          WHERE anchor.id = $4
                      )
              )
          )
        -- Newest day first, but inside a day in the order the episodes are
        -- watched. A whole season released on one date used to come back in
        -- random-UUID order (E10, E07, E08, E06, E09) because the id was the
        -- only tie-breaker. The cursor is still (date, episode id), as every
        -- installed client sends it: the rest of the position is read back
        -- from the episode the cursor names, so no client has to change.
        ORDER BY episodes.air_date DESC, media.title, media.id,
                 seasons.season_number, episodes.episode_number, episodes.id
        LIMIT $6"#,
    )
    .bind(user_id)
    .bind(params.today)
    .bind(before_date)
    .bind(before_id)
    .bind(params.include_specials)
    .bind(params.limit + 1)
    .fetch_all(pool.get_ref())
    .await?;

    let has_more = items.len() > params.limit as usize;
    items.truncate(params.limit as usize);
    let next_cursor = has_more
        .then(|| items.last())
        .flatten()
        .map(|last| EpisodeCursor {
            before_date: last.air_date,
            before_id: last.episode_id,
        });

    Ok(HttpResponse::Ok().json(CalendarEpisodePage { items, next_cursor }))
}

/// The shared shape of a "next unwatched episode" candidate, and of the season
/// cache behind it.
///
/// Both the queue query and the integrity query need these, and they have to
/// agree exactly: if they disagree about what the candidate is, a show can be
/// withheld and listed at the same time, or slip through both.
macro_rules! up_next_ctes {
    () => {
        r#"WITH progress AS (
    SELECT media_id, MAX(watched_at) AS last_watched_at
    FROM watch_history
    WHERE user_id = $1
    GROUP BY media_id
    -- Said to have been seen, with its episodes still to be filled in
    -- (`services::seen`). Its first episode is not what comes next.
    HAVING NOT BOOL_OR(episode_id IS NULL AND NOT date_known)
),
-- Everything this member has watched, read once.
--
-- `next_ids` excludes watched episodes, and it used to do that with a
-- correlated `NOT EXISTS` against `watch_history`. The planner answered it with
-- a nested loop anti join and one index probe per candidate episode: 19,723
-- probes on the production dataset, 59,182 of the query's 70,211 buffer hits.
-- Not a bad index — `idx_watch_history_user_episode` served every probe from
-- cache — simply the wrong shape, because the estimate said 194 rows and
-- reality was a hundred times that.
--
-- One scan of this member's history is 54 buffers, which the CTE above already
-- pays for, and the anti join becomes a hash probe against a set held in
-- memory. Measured on production, warm, seven runs each: 145-199 ms before,
-- 102-132 ms after, and 70,211 buffers down to 11,212.
--
-- MATERIALIZED on purpose. Without it Postgres is free to inline the CTE and
-- rebuild exactly the correlated subquery this replaces, which would make the
-- fix disappear silently the next time the statistics shift.
watched AS MATERIALIZED (
    SELECT episode_id FROM watch_history WHERE user_id = $1
),
-- How much of each season we actually hold. `episodes` is a lazily filled
-- cache, so "no rows" means "never fetched", not "no episodes exist".
--
-- Joined to `progress` rather than aggregating every season in the catalogue.
-- Without it this counted all 44,398 seasons against all 28,486 episodes on
-- every call — 71,073 intermediate rows to answer with two — because the
-- planner does not push the user's filter into an aggregate it cannot see
-- through. Confirmed in the plan, not assumed: `EXPLAIN (GENERIC_PLAN)` showed
-- a sequential scan of both tables.
--
-- The filter changes no result. `first_incomplete` feeds only `withheld`,
-- which already joins `progress` and this user's `user_media`, so every season
-- removed here belongs to a show that could not have survived that join.
-- `progress` holds one row per media_id, so the join cannot multiply rows and
-- `cached_count` is unchanged.
--
-- It also changes how this scales. The old shape grew with the catalogue,
-- which fills continuously from TMDB; this one grows with what the member
-- actually watches.
season_cache AS (
    SELECT
        seasons.media_id,
        seasons.season_number,
        seasons.episode_count,
        seasons.episodes_cached_at,
        COUNT(episodes.id) AS cached_count
    FROM seasons
    JOIN progress ON progress.media_id = seasons.media_id
    LEFT JOIN episodes ON episodes.season_id = seasons.id
    GROUP BY seasons.id
),
-- The earliest season we cannot reason about. A season counts as incomplete
-- when it was never fetched, or when the provider says it has more episodes
-- than we hold. Specials are excluded: season 0 is not part of the running
-- order, so a gap there cannot hide the next episode.
first_incomplete AS (
    SELECT DISTINCT ON (media_id) media_id, season_number
    FROM season_cache
    WHERE season_number > 0
      AND (
          -- Never fetched, and the provider has not told us how many episodes
          -- to expect. `episodes_cached_at` is deliberately not the test: a
          -- season can hold episodes with no timestamp (older rows, fixtures)
          -- and is complete regardless of what the clock says.
          (episode_count IS NULL AND cached_count = 0)
          -- Or we hold fewer than the provider says exist.
          --
          -- `episode_count = 0` is a real answer, not a missing one: a season
          -- announced before it is scheduled reports zero episodes, and holding
          -- zero of them is complete. Treating it as a gap left every show with
          -- an announced next season permanently stuck behind "fetching season
          -- N", waiting for episodes that do not exist yet.
          OR (episode_count IS NOT NULL AND cached_count < episode_count)
      )
    ORDER BY media_id, season_number
),
next_ids AS (
    SELECT DISTINCT ON (tracked.media_id)
        tracked.media_id,
        episodes.id AS episode_id,
        seasons.season_number,
        episodes.episode_number,
        episodes.air_date,
        progress.last_watched_at
    FROM user_media tracked
    JOIN media
      ON media.id = tracked.media_id
     AND media.media_type = 'tv'
    -- Inner join, so a tracked show with nothing watched never appears.
    JOIN progress ON progress.media_id = tracked.media_id
    JOIN seasons ON seasons.media_id = media.id
    JOIN episodes ON episodes.season_id = seasons.id
    WHERE tracked.user_id = $1
      AND tracked.status <> 'dropped'
      -- Paused is out of the queue, except for an episode asked for by hand.
      AND (tracked.status <> 'on_hold' OR EXISTS (
          SELECT 1 FROM episode_plans planned
          WHERE planned.user_id = $1 AND planned.episode_id = episodes.id
      ))
      -- Not the date the caller reported. That value decides what counts as
      -- aired, so a client one zone east of the origin network — or one simply
      -- claiming tomorrow — pulls an episode forward by a day.
      -- Undated episodes are excluded here, unlike everywhere else.
      --
      -- `episode_has_aired` answers true for a NULL date, because the paths
      -- that mark history must not refuse an episode whose date TMDB never
      -- supplied. Up Next is the opposite case: it answers "watch this next",
      -- and `UpNextEpisode.air_date` is not optional, so admitting one is a
      -- 500 rather than a bad recommendation. The predicate this replaced
      -- excluded them by accident — NULL is not <= anything — and losing that
      -- accident took the endpoint down.
      AND episodes.air_date IS NOT NULL
      AND episode_has_aired(episodes.air_date, media.origin_country, media.streaming_only)
      AND ($2 OR seasons.season_number > 0)
      AND NOT EXISTS (
          SELECT 1 FROM watched
          WHERE watched.episode_id = episodes.id
      )
    ORDER BY
        tracked.media_id,
        seasons.season_number,
        episodes.episode_number,
        episodes.air_date,
        episodes.id
),
-- A candidate is only trustworthy when nothing before it is missing. Two
-- distinct failures are covered here, and only the first is obvious:
--
--   * a candidate exists, but an earlier season is incomplete, so the
--     candidate is not really next (season one watched, season two never
--     fetched, season three cached and offered up);
--   * no candidate exists at all because every cached season is fully
--     watched, while an unfetched season sits after them, so the show simply
--     vanishes from the queue with no explanation.
--
-- `<=` rather than `<` on purpose: a partially cached season can be the
-- candidate's own, holding later episodes while earlier ones are missing.
withheld AS (
    SELECT
        tracked.media_id,
        first_incomplete.season_number AS missing_season_number,
        progress.last_watched_at
    FROM user_media tracked
    JOIN media
      ON media.id = tracked.media_id
     AND media.media_type = 'tv'
    JOIN progress ON progress.media_id = tracked.media_id
    JOIN first_incomplete ON first_incomplete.media_id = tracked.media_id
    LEFT JOIN next_ids ON next_ids.media_id = tracked.media_id
    WHERE tracked.user_id = $1
      AND tracked.status NOT IN ('dropped', 'on_hold')
      AND (
          next_ids.media_id IS NULL
          OR first_incomplete.season_number <= next_ids.season_number
      )
)"#
    };
}
pub(crate) use up_next_ctes;

async fn up_next_episodes(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    query: web::Query<UpNextQuery>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let params = query.resolve()?;
    let items = sqlx::query_as::<_, UpNextEpisode>(
        // Keep one sequential next episode per started show. Explicit "Watch
        // next" bookmarks come first, followed by recently watched shows in
        // activity order. Dormant shows remain available afterwards, ordered
        // by their newest next episode so fresh releases can revive a backlog
        // without crowding an actively watched show out of the bounded list.
        //
        // Shows whose catalogue has a gap before the candidate are excluded
        // and reported separately, so the queue never presents a later episode
        // as if it were the next one.
        concat!(
            up_next_ctes!(),
            r#",
        prioritized AS (
            SELECT
                next_ids.media_id,
                next_ids.episode_id,
                next_ids.season_number,
                next_ids.episode_number,
                next_ids.air_date,
                next_ids.last_watched_at,
                plans.episode_id IS NOT NULL AS is_planned,
                CASE
                    WHEN plans.episode_id IS NOT NULL THEN 0
                    WHEN next_ids.last_watched_at >= $4 THEN 1
                    ELSE 2
                END AS queue_priority
            FROM next_ids
            LEFT JOIN episode_plans plans
              ON plans.user_id = $1
             AND plans.episode_id = next_ids.episode_id
            WHERE NOT EXISTS (
                SELECT 1 FROM withheld
                WHERE withheld.media_id = next_ids.media_id
            )
        ),
        selected AS (
            SELECT *
            FROM prioritized
            ORDER BY
                queue_priority,
                CASE WHEN queue_priority < 2 THEN last_watched_at END DESC,
                CASE WHEN queue_priority = 2 THEN air_date END DESC,
                last_watched_at DESC,
                episode_id DESC
            LIMIT $3
        )
        SELECT
            selected.episode_id,
            media.id AS media_id,
            media.tmdb_id,
            media.title,
            media.poster_path,
            selected.season_number,
            selected.episode_number,
            episodes.name AS episode_name,
            episodes.runtime_minutes,
            selected.air_date,
            episodes.still_path,
            selected.is_planned,
            selected.last_watched_at
        FROM selected
        JOIN media ON media.id = selected.media_id
        JOIN episodes ON episodes.id = selected.episode_id
        ORDER BY
            selected.queue_priority,
            CASE WHEN selected.queue_priority < 2 THEN selected.last_watched_at END DESC,
            CASE WHEN selected.queue_priority = 2 THEN selected.air_date END DESC,
            selected.last_watched_at DESC,
            selected.episode_id DESC"#
        ),
    )
    .bind(user_id)
    .bind(params.include_specials)
    .bind(params.limit)
    .bind(Utc::now() - chrono::Duration::days(30))
    .fetch_all(pool.get_ref())
    .await?;

    // Deliberately a second round trip against the same CTEs rather than one
    // query returning both shapes: the alternative is a union of two unrelated
    // row types padded with nulls, and every future column has to be added to
    // both halves in the right position or the whole thing silently mis-parses.
    let awaiting_catalog = sqlx::query_as::<_, UpNextAwaitingCatalog>(concat!(
        up_next_ctes!(),
        r#"
        SELECT
            withheld.media_id,
            media.tmdb_id,
            media.title,
            media.poster_path,
            withheld.missing_season_number,
            withheld.last_watched_at
        FROM withheld
        JOIN media ON media.id = withheld.media_id
        ORDER BY withheld.last_watched_at DESC, withheld.media_id
        LIMIT $3"#
    ))
    .bind(user_id)
    .bind(params.include_specials)
    .bind(params.limit)
    .fetch_all(pool.get_ref())
    .await?;

    // Nothing is enqueued here on purpose. Which seasons are missing is already
    // a fact about `seasons` and `episodes`, so a request queue would be a
    // second copy of it, free to drift. The hourly release-schedule worker
    // reads the same condition and fills the gaps; this endpoint stays a read.
    Ok(HttpResponse::Ok().json(UpNextResponse {
        items,
        awaiting_catalog,
    }))
}

async fn upcoming_releases(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    query: web::Query<UpcomingCalendarQuery>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let params = query.resolve()?;
    let country_code = country(pool.get_ref(), user_id).await?;
    let cutoff = params.today + chrono::Duration::days(i64::from(params.days));
    let (after_date, after_kind, after_key) = params
        .cursor
        .map_or((None, None, None), |(date, kind, key)| {
            (Some(date), Some(kind), Some(key))
        });

    let mut items = sqlx::query_as::<_, UpcomingCalendarItem>(
        r#"WITH episode_items AS (
            SELECT
                'episode'::text AS item_kind,
                episodes.id AS item_id,
                media.id AS media_id,
                media.tmdb_id,
                media.title,
                media.poster_path,
                episodes.air_date AS release_date,
                NULL::smallint AS release_type,
                seasons.season_number,
                episodes.episode_number,
                episodes.name AS episode_name,
                episodes.still_path,
                EXISTS (
                    SELECT 1 FROM episode_plans plans
                    WHERE plans.user_id = $1 AND plans.episode_id = episodes.id
                ) AS is_planned,
                episodes.id::text AS sort_key
            FROM user_media tracked
            JOIN media ON media.id = tracked.media_id AND media.media_type = 'tv'
            JOIN seasons ON seasons.media_id = media.id
            JOIN episodes ON episodes.season_id = seasons.id
            WHERE tracked.user_id = $1
              AND tracked.status <> 'dropped'
              AND episodes.air_date > $2
              AND episodes.air_date <= $3
              AND ($9 OR seasons.season_number > 0)
        ),
        regional_movie_items AS (
            SELECT DISTINCT ON (media.id, dates.release_type)
                'movie'::text AS item_kind,
                media.id AS item_id,
                media.id AS media_id,
                media.tmdb_id,
                media.title,
                media.poster_path,
                dates.release_date,
                dates.release_type,
                NULL::integer AS season_number,
                NULL::integer AS episode_number,
                NULL::varchar AS episode_name,
                NULL::text AS still_path,
                FALSE AS is_planned,
                media.id::text || ':' || dates.release_type::text AS sort_key
            FROM user_media tracked
            JOIN media ON media.id = tracked.media_id AND media.media_type = 'movie'
            JOIN media_release_dates dates
              ON dates.media_id = media.id AND dates.country_code = $4
            WHERE tracked.user_id = $1
              AND tracked.status = 'plan_to_watch'
              AND dates.release_date > $2
              AND dates.release_date <= $3
            ORDER BY media.id, dates.release_type, dates.release_date
        ),
        fallback_movie_items AS (
            SELECT
                'movie'::text AS item_kind,
                media.id AS item_id,
                media.id AS media_id,
                media.tmdb_id,
                media.title,
                media.poster_path,
                media.release_date,
                NULL::smallint AS release_type,
                NULL::integer AS season_number,
                NULL::integer AS episode_number,
                NULL::varchar AS episode_name,
                NULL::text AS still_path,
                FALSE AS is_planned,
                media.id::text || ':fallback' AS sort_key
            FROM user_media tracked
            JOIN media ON media.id = tracked.media_id AND media.media_type = 'movie'
            WHERE tracked.user_id = $1
              AND tracked.status = 'plan_to_watch'
              AND media.release_date > $2
              AND media.release_date <= $3
              AND NOT EXISTS (
                  SELECT 1 FROM media_release_dates dates
                  WHERE dates.media_id = media.id AND dates.country_code = $4
              )
        ),
        calendar_items AS (
            SELECT * FROM episode_items
            UNION ALL
            SELECT * FROM regional_movie_items
            UNION ALL
            SELECT * FROM fallback_movie_items
        )
        SELECT *
        FROM calendar_items
        WHERE ($8 = 'all' OR item_kind = $8)
          AND (
              $5::date IS NULL
              OR (release_date, item_kind, sort_key) > ($5, $6, $7)
          )
        ORDER BY release_date, item_kind, sort_key
        LIMIT $10"#,
    )
    .bind(user_id)
    .bind(params.today)
    .bind(cutoff)
    .bind(&country_code)
    .bind(after_date)
    .bind(after_kind)
    .bind(after_key)
    .bind(&params.item_kind)
    .bind(params.include_specials)
    .bind(params.limit + 1)
    .fetch_all(pool.get_ref())
    .await?;

    let has_more = items.len() > params.limit as usize;
    items.truncate(params.limit as usize);
    let next_cursor = has_more
        .then(|| items.last())
        .flatten()
        .map(|last| UpcomingCursor {
            after_date: last.release_date,
            after_kind: last.item_kind.clone(),
            after_key: last.sort_key.clone(),
        });

    Ok(HttpResponse::Ok().json(UpcomingCalendarPage {
        items,
        next_cursor,
        country_code,
    }))
}

async fn calendar_summary(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    query: web::Query<NewCalendarQuery>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let params = query.resolve()?;
    let (new_count, planned_count, last_synced_at) =
        sqlx::query_as::<_, (i64, i64, Option<DateTime<Utc>>)>(
            r#"SELECT
                (
                    SELECT COUNT(DISTINCT episodes.id)
                    FROM user_media tracked
                    JOIN media ON media.id = tracked.media_id AND media.media_type = 'tv'
                    JOIN seasons ON seasons.media_id = media.id
                    JOIN episodes ON episodes.season_id = seasons.id
                    WHERE tracked.user_id = $1
                      AND tracked.status <> 'dropped'
                      AND ($4 OR seasons.season_number > 0)
                      AND episodes.air_date BETWEEN $2 - $3 AND $2
                      AND NOT EXISTS (
                          SELECT 1 FROM watch_history history
                          WHERE history.user_id = $1 AND history.episode_id = episodes.id
                      )
                ),
                (
                    SELECT COUNT(*)
                    FROM episode_plans plans
                    JOIN episodes ON episodes.id = plans.episode_id
                    JOIN seasons ON seasons.id = episodes.season_id
                    JOIN user_media tracked
                      ON tracked.media_id = seasons.media_id AND tracked.user_id = $1
                    WHERE plans.user_id = $1
                      AND tracked.status <> 'dropped'
                      AND ($4 OR seasons.season_number > 0)
                      AND NOT EXISTS (
                          SELECT 1 FROM watch_history history
                          WHERE history.user_id = $1 AND history.episode_id = plans.episode_id
                      )
                ),
                (
                    SELECT MAX(state.last_success_at)
                    FROM release_schedule_sync_state state
                    JOIN user_media tracked
                      ON tracked.media_id = state.media_id AND tracked.user_id = $1
                    WHERE tracked.status <> 'dropped'
                )"#,
        )
        .bind(user_id)
        .bind(params.today)
        .bind(params.days)
        .bind(params.include_specials)
        .fetch_one(pool.get_ref())
        .await?;

    Ok(HttpResponse::Ok().json(CalendarSummary {
        new_count,
        planned_count,
        last_synced_at,
    }))
}

async fn get_preferences(
    pool: web::Data<PgPool>,
    req: HttpRequest,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    Ok(HttpResponse::Ok().json(CalendarPreferences {
        country_code: country(pool.get_ref(), user_id).await?,
    }))
}

async fn update_preferences(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    body: web::Json<UpdateCalendarPreferencesRequest>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let country_code = body.normalized_country_code()?;
    sqlx::query(
        r#"INSERT INTO user_calendar_preferences (user_id, country_code)
        VALUES ($1, $2)
        ON CONFLICT (user_id) DO UPDATE SET
            country_code = EXCLUDED.country_code,
            updated_at = NOW()"#,
    )
    .bind(user_id)
    .bind(&country_code)
    .execute(pool.get_ref())
    .await?;
    Ok(HttpResponse::Ok().json(CalendarPreferences { country_code }))
}

#[derive(sqlx::FromRow)]
struct FeedEpisodeRow {
    episode_id: Uuid,
    title: String,
    season_number: i32,
    episode_number: i32,
    episode_name: Option<String>,
    air_date: chrono::NaiveDate,
}

fn episode_code(season_number: i32, episode_number: i32) -> String {
    format!("S{season_number:02}E{episode_number:02}")
}

async fn feed_status(pool: web::Data<PgPool>, req: HttpRequest) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let enabled = sqlx::query_scalar::<_, bool>(
        "SELECT calendar_feed_token_hash IS NOT NULL FROM users WHERE id = $1",
    )
    .bind(user_id)
    .fetch_one(pool.get_ref())
    .await?;
    Ok(HttpResponse::Ok().json(CalendarFeedStatus { enabled }))
}

/// Enable or regenerate the feed. A fresh token is minted and only its hash is
/// stored, so any previously issued URL stops working immediately. The
/// plaintext URL is returned here and nowhere else.
async fn enable_feed(
    pool: web::Data<PgPool>,
    config: web::Data<Config>,
    req: HttpRequest,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let client = crate::routes::auth::client_info(&req);
    let token = calendar_feed::generate_feed_token();
    let token_hash = calendar_feed::hash_feed_token(&token);
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE users SET calendar_feed_token_hash = $2, updated_at = NOW() WHERE id = $1")
        .bind(user_id)
        .bind(&token_hash)
        .execute(&mut *tx)
        .await?;
    // In the timeline the owner already reviews: a feed URL outlives every
    // session, so one minted by somebody else is worth seeing there.
    security_activity::record_in_transaction(
        &mut tx,
        user_id,
        SecurityActivityKind::CalendarFeedEnabled,
        client.user_agent.as_deref(),
        client.ip_address.as_deref(),
    )
    .await?;
    tx.commit().await?;
    let feed_url = format!("{}/api/calendar/feed/{}.ics", config.frontend_url, token);
    Ok(HttpResponse::Ok().json(CalendarFeedCredential { feed_url }))
}

async fn disable_feed(pool: web::Data<PgPool>, req: HttpRequest) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let client = crate::routes::auth::client_info(&req);
    let mut tx = pool.begin().await?;
    let disabled = sqlx::query(
        "UPDATE users SET calendar_feed_token_hash = NULL, updated_at = NOW()
         WHERE id = $1 AND calendar_feed_token_hash IS NOT NULL",
    )
    .bind(user_id)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        > 0;
    // Only an actual change is recorded; turning off a feed that was off is not
    // an event.
    if disabled {
        security_activity::record_in_transaction(
            &mut tx,
            user_id,
            SecurityActivityKind::CalendarFeedDisabled,
            client.user_agent.as_deref(),
            client.ip_address.as_deref(),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(HttpResponse::Ok().json(CalendarFeedStatus { enabled: false }))
}

/// Serve the iCal document. Unauthenticated: the path token is the credential.
/// An unknown or malformed token is a generic 404 so the endpoint does not
/// confirm which tokens exist.
async fn serve_feed(
    pool: web::Data<PgPool>,
    path: web::Path<String>,
) -> Result<HttpResponse, AppError> {
    let raw = path.into_inner();
    let token = raw.strip_suffix(".ics").unwrap_or(&raw);
    if !calendar_feed::is_valid_feed_token(token) {
        return Err(AppError::NotFound("Feed not found".to_string()));
    }
    let token_hash = calendar_feed::hash_feed_token(token);
    let user_id =
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM users WHERE calendar_feed_token_hash = $1")
            .bind(&token_hash)
            .fetch_optional(pool.get_ref())
            .await?
            .ok_or_else(|| AppError::NotFound("Feed not found".to_string()))?;

    let rows = sqlx::query_as::<_, FeedEpisodeRow>(
        r#"SELECT
            episodes.id AS episode_id,
            media.title,
            seasons.season_number,
            episodes.episode_number,
            episodes.name AS episode_name,
            episodes.air_date
        FROM user_media tracked
        JOIN media ON media.id = tracked.media_id AND media.media_type = 'tv'
        JOIN seasons ON seasons.media_id = media.id
        JOIN episodes ON episodes.season_id = seasons.id
        WHERE tracked.user_id = $1
          AND tracked.status <> 'dropped'
          AND seasons.season_number > 0
          AND episodes.air_date >= CURRENT_DATE
          AND episodes.air_date <= CURRENT_DATE + $2
        ORDER BY episodes.air_date, seasons.season_number, episodes.episode_number
        LIMIT $3"#,
    )
    .bind(user_id)
    .bind(FEED_HORIZON_DAYS as i32)
    .bind(FEED_MAX_EVENTS)
    .fetch_all(pool.get_ref())
    .await?;

    let events = rows
        .into_iter()
        .map(|row| {
            let code = episode_code(row.season_number, row.episode_number);
            let summary = match row.episode_name {
                Some(name) if !name.is_empty() => format!("{} {} — {}", row.title, code, name),
                _ => format!("{} {}", row.title, code),
            };
            FeedEvent {
                // episode id is a UUID, so this UID is globally unique and
                // stable across refreshes. The domain is the one the feed
                // launched on and stays after the move to vazute.com: a UID is
                // a name, not an address, and changing it would make every
                // subscribed calendar drop and re-add each event.
                uid: format!("{}@vazute.micutu.com", row.episode_id),
                date: row.air_date,
                summary,
                description: None,
            }
        })
        .collect::<Vec<_>>();

    let body = build_calendar("Văzute — Upcoming Episodes", &events, Utc::now());
    Ok(HttpResponse::Ok()
        .content_type("text/calendar; charset=utf-8")
        .insert_header(("Content-Disposition", "inline; filename=\"vazute.ics\""))
        .body(body))
}

async fn plan_episode(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    path: web::Path<Uuid>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let episode_id = path.into_inner();
    let mut tx = pool.begin().await?;
    lock_episode_state(&mut tx, user_id, episode_id).await?;
    quota::lock_tracking_writes(&mut tx, user_id).await?;
    ensure_tracked_episode(&mut tx, user_id, episode_id).await?;
    quota::lock_history_writes(&mut tx, user_id).await?;

    let watched = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM watch_history WHERE user_id = $1 AND episode_id = $2)",
    )
    .bind(user_id)
    .bind(episode_id)
    .fetch_one(&mut *tx)
    .await?;
    if watched {
        return Err(AppError::Conflict("Episode is already watched".to_string()));
    }

    let plan_count = quota::lock_and_count_episode_plans(&mut tx, user_id).await?;
    let already_planned = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM episode_plans WHERE user_id = $1 AND episode_id = $2)",
    )
    .bind(user_id)
    .bind(episode_id)
    .fetch_one(&mut *tx)
    .await?;
    quota::ensure_episode_plan_capacity(plan_count, if already_planned { 0 } else { 1 })?;
    let inserted = sqlx::query(
        r#"INSERT INTO episode_plans (user_id, episode_id)
        VALUES ($1, $2)
        ON CONFLICT DO NOTHING"#,
    )
    .bind(user_id)
    .bind(episode_id)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    tx.commit().await?;

    let status = if inserted {
        actix_web::http::StatusCode::CREATED
    } else {
        actix_web::http::StatusCode::OK
    };
    Ok(HttpResponse::build(status).json(serde_json::json!({
        "episode_id": episode_id,
        "planned": true,
        "already_planned": !inserted,
    })))
}

async fn unplan_episode(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    path: web::Path<Uuid>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let episode_id = path.into_inner();
    let mut tx = pool.begin().await?;
    lock_episode_state(&mut tx, user_id, episode_id).await?;
    sqlx::query("DELETE FROM episode_plans WHERE user_id = $1 AND episode_id = $2")
        .bind(user_id)
        .bind(episode_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(HttpResponse::Ok().json(serde_json::json!({
        "episode_id": episode_id,
        "planned": false,
    })))
}

async fn mark_episode_watched(
    pool: web::Data<PgPool>,
    req: HttpRequest,
    path: web::Path<Uuid>,
) -> Result<HttpResponse, AppError> {
    let user_id = require_auth(&req).await?;
    let episode_id = path.into_inner();
    let mut tx = pool.begin().await?;
    lock_episode_state(&mut tx, user_id, episode_id).await?;
    quota::lock_tracking_writes(&mut tx, user_id).await?;
    let (media_id, is_available) = sqlx::query_as::<_, (Uuid, bool)>(
        r#"SELECT seasons.media_id,
            episode_has_aired(episodes.air_date, media.origin_country, media.streaming_only)
        FROM episodes
        JOIN seasons ON seasons.id = episodes.season_id
        JOIN media ON media.id = seasons.media_id AND media.media_type = 'tv'
        JOIN user_media tracked
          ON tracked.media_id = media.id AND tracked.user_id = $1
        WHERE episodes.id = $2 AND tracked.status <> 'dropped'"#,
    )
    .bind(user_id)
    .bind(episode_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound("Episode not found in your tracked shows".to_string()))?;
    if !is_available {
        return Err(AppError::BadRequest(
            "Future episodes cannot be marked watched".to_string(),
        ));
    }
    let history_count = quota::lock_and_count_history(&mut tx, user_id).await?;
    let existing_history_id = sqlx::query_scalar::<_, Uuid>(
        r#"SELECT id FROM watch_history
        WHERE user_id = $1 AND media_id = $2 AND episode_id = $3
        ORDER BY watched_at, id
        LIMIT 1"#,
    )
    .bind(user_id)
    .bind(media_id)
    .bind(episode_id)
    .fetch_optional(&mut *tx)
    .await?;

    let (history_id, already_watched) = if let Some(history_id) = existing_history_id {
        (history_id, true)
    } else {
        quota::ensure_history_capacity(history_count, 1)?;
        let history_id = sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO watch_history (user_id, media_id, episode_id, watched_at)
            VALUES ($1, $2, $3, NOW())
            RETURNING id"#,
        )
        .bind(user_id)
        .bind(media_id)
        .bind(episode_id)
        .fetch_one(&mut *tx)
        .await?;
        (history_id, false)
    };

    sqlx::query("DELETE FROM episode_plans WHERE user_id = $1 AND episode_id = $2")
        .bind(user_id)
        .bind(episode_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        r#"UPDATE user_media
        SET status = CASE WHEN status = 'plan_to_watch' THEN 'watching' ELSE status END,
            started_at = COALESCE(started_at, CURRENT_DATE),
            updated_at = NOW()
        WHERE user_id = $1 AND media_id = $2"#,
    )
    .bind(user_id)
    .bind(media_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    // Awarding the completed badge is a consequence of the watch, never a
    // precondition for it, so a failure here must not fail the request.
    crate::services::completion::complete_show_if_fully_watched_best_effort(
        pool.get_ref(),
        user_id,
        media_id,
    )
    .await;
    crate::services::badges::recompute_quietly(pool.get_ref(), user_id, Some(media_id)).await;

    let status = if already_watched {
        actix_web::http::StatusCode::OK
    } else {
        actix_web::http::StatusCode::CREATED
    };
    Ok(HttpResponse::build(status).json(serde_json::json!({
        "history_id": history_id,
        "media_id": media_id,
        "episode_id": episode_id,
        "already_watched": already_watched,
    })))
}

async fn lock_episode_state(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
    episode_id: Uuid,
) -> Result<(), AppError> {
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtextextended('episode-state:' || $1::text || ':' || $2::text, 0))",
    )
    .bind(user_id)
    .bind(episode_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn ensure_tracked_episode(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
    episode_id: Uuid,
) -> Result<Uuid, AppError> {
    sqlx::query_scalar::<_, Uuid>(
        r#"SELECT seasons.media_id
        FROM episodes
        JOIN seasons ON seasons.id = episodes.season_id
        JOIN media ON media.id = seasons.media_id AND media.media_type = 'tv'
        JOIN user_media tracked
          ON tracked.media_id = media.id AND tracked.user_id = $1
        WHERE episodes.id = $2 AND tracked.status <> 'dropped'"#,
    )
    .bind(user_id)
    .bind(episode_id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| AppError::NotFound("Episode not found in your tracked shows".to_string()))
}

#[cfg(test)]
mod tests {
    /// The history is read once, not probed once per candidate episode.
    ///
    /// This is a shape the planner can undo. Written as a correlated
    /// `NOT EXISTS` against `watch_history`, the anti join came out as a nested
    /// loop with one index probe per candidate — 19,723 probes on the
    /// production dataset, 59,182 of the query's 70,211 buffer hits — because
    /// the row estimate was a hundred times under. Reading the member's history
    /// into a CTE turns that into a hash probe against a set already in memory,
    /// and drops the query to 11,212 buffers.
    ///
    /// `MATERIALIZED` is what makes it stick. Without it Postgres may inline the
    /// CTE and rebuild the correlated subquery, which would put the cost back
    /// with nothing in the diff to show it. So the keyword is asserted rather
    /// than trusted to survive a tidy-up.
    #[test]
    fn up_next_reads_the_watch_history_once() {
        let sql = up_next_ctes!();
        assert!(
            sql.contains("watched AS MATERIALIZED"),
            "the watched set must stay materialised; inlining it restores the per-episode probe"
        );
        assert!(
            !sql.contains("FROM watch_history history"),
            "next_ids is probing watch_history per candidate again"
        );
        // The one place the history is still read directly is `progress`, which
        // aggregates it per show rather than per episode.
        assert_eq!(sql.matches("FROM watch_history").count(), 2);
    }
}
