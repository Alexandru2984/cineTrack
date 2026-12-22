//! "Watching" that nobody is watching.
//!
//! A title left alone for two months with something still to watch. A series
//! the member is up to date with is not one: it is waiting for an episode, not
//! for them.

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::dto::tracking::{QuietItem, QuietResponse};
use crate::errors::AppError;
use crate::routes::calendar::up_next_ctes;
use crate::services::catalog;

const QUIET_DAYS: i32 = 60;
/// The client shows one at a time and asks again when these run out.
const PAGE: i64 = 20;

#[derive(FromRow)]
struct QuietRow {
    #[sqlx(flatten)]
    item: QuietItem,
    total: i64,
}

pub async fn load_quiet(
    pool: &PgPool,
    user_id: Uuid,
    language: Option<&str>,
) -> Result<QuietResponse, sqlx::Error> {
    let (language_code, region_code) = catalog::locale_parts(language);
    let rows = sqlx::query_as::<_, QuietRow>(concat!(
        up_next_ctes!(),
        r#"
        SELECT
            tracked.id,
            m.tmdb_id,
            m.media_type,
            COALESCE(localized.title, m.title) AS title,
            m.poster_path,
            tracked.created_at AS added_at,
            progress.last_watched_at,
            next_ids.season_number,
            next_ids.episode_number,
            COUNT(*) OVER () AS total
        FROM user_media tracked
        JOIN media m ON m.id = tracked.media_id
        LEFT JOIN progress ON progress.media_id = m.id
        LEFT JOIN next_ids
          ON next_ids.media_id = m.id
         AND NOT EXISTS (SELECT 1 FROM withheld WHERE withheld.media_id = m.id)
        LEFT JOIN LATERAL (
            SELECT aliases.title
            FROM media_title_aliases aliases
            WHERE aliases.media_id = m.id
              AND aliases.kind = 'translation'
              AND aliases.language_code = $3
            ORDER BY
                CASE
                    WHEN aliases.region_code = $4 THEN 0
                    WHEN aliases.region_code = '' THEN 1
                    ELSE 2
                END,
                aliases.title
            LIMIT 1
        ) localized ON TRUE
        WHERE tracked.user_id = $1
          AND tracked.status = 'watching'
          AND (m.media_type = 'movie' OR progress.media_id IS NULL OR next_ids.media_id IS NOT NULL)
          -- Since they last did anything about it, and since there was
          -- something to do: a new season after a year is not a year of
          -- leaving it alone.
          AND GREATEST(
              COALESCE(progress.last_watched_at, tracked.created_at),
              tracked.kept_at,
              next_ids.air_date::timestamptz
          ) < NOW() - make_interval(days => $5)
        ORDER BY COALESCE(progress.last_watched_at, tracked.created_at), tracked.id
        LIMIT $6"#
    ))
    .bind(user_id)
    .bind(false)
    .bind(language_code)
    .bind(region_code)
    .bind(QUIET_DAYS)
    .bind(PAGE)
    .fetch_all(pool)
    .await?;
    Ok(QuietResponse {
        total: rows.first().map_or(0, |row| row.total),
        items: rows.into_iter().map(|row| row.item).collect(),
    })
}

/// Still watching it: not asked about again for as long as it takes to become
/// quiet. `None` takes that back.
pub async fn keep(
    pool: &PgPool,
    user_id: Uuid,
    tracking_id: Uuid,
    at: Option<DateTime<Utc>>,
) -> Result<(), AppError> {
    let kept = sqlx::query("UPDATE user_media SET kept_at = $3 WHERE id = $1 AND user_id = $2")
        .bind(tracking_id)
        .bind(user_id)
        .bind(at)
        .execute(pool)
        .await?
        .rows_affected();
    if kept == 0 {
        return Err(AppError::NotFound("Tracking entry not found".to_string()));
    }
    Ok(())
}
