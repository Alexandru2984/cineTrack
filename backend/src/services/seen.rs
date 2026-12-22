//! Series a member has already seen, without a date for any of it.
//!
//! Saying so records one row for the whole series, and the answer goes back at
//! once. Here that row becomes one per episode that has aired, after the
//! seasons nobody had opened yet are fetched. Until then `up_next_ctes` leaves
//! the series out: it would offer the first episode of something finished.

use sqlx::PgPool;
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::errors::AppError;
use crate::models::Media;
use crate::services::tmdb::TmdbService;
use crate::services::{badges, quota};

/// Somebody going through the posters says it of ten series in a row, some of
/// them with thirty seasons. That must not take every TMDB slot from the
/// people opening a page.
static FILLING: Semaphore = Semaphore::const_new(2);

pub async fn fill_in(
    pool: &PgPool,
    tmdb: &TmdbService,
    user_id: Uuid,
    media_id: Uuid,
) -> Result<bool, AppError> {
    let _permit = FILLING
        .acquire()
        .await
        .map_err(|error| AppError::InternalError(error.into()))?;
    let Some(media) = sqlx::query_as::<_, Media>("SELECT * FROM media WHERE id = $1")
        .bind(media_id)
        .fetch_optional(pool)
        .await?
    else {
        return Ok(false);
    };

    fetch_missing_seasons(pool, tmdb, &media).await?;

    let mut tx = pool.begin().await?;
    let history_count = quota::lock_and_count_history(&mut tx, user_id).await?;
    // Taken back, or moved to another status, in the meantime.
    let still_said = sqlx::query_scalar::<_, bool>(
        r#"SELECT EXISTS (
            SELECT 1
            FROM watch_history said
            JOIN user_media tracked
              ON tracked.user_id = said.user_id AND tracked.media_id = said.media_id
            WHERE said.user_id = $1
              AND said.media_id = $2
              AND said.episode_id IS NULL
              AND NOT said.date_known
              AND tracked.status = 'completed'
        )"#,
    )
    .bind(user_id)
    .bind(media_id)
    .fetch_one(&mut *tx)
    .await?;
    if still_said {
        let filled = sqlx::query(
            r#"INSERT INTO watch_history (user_id, media_id, episode_id, watched_at, date_known)
            SELECT $1, $2, episodes.id, NOW(), FALSE
            FROM episodes
            JOIN seasons ON seasons.id = episodes.season_id
            JOIN media ON media.id = seasons.media_id
            WHERE seasons.media_id = $2
              AND seasons.season_number > 0
              AND episode_has_aired(episodes.air_date, media.origin_country, media.streaming_only)
              AND NOT EXISTS (
                  SELECT 1 FROM watch_history already
                  WHERE already.user_id = $1 AND already.episode_id = episodes.id
              )"#,
        )
        .bind(user_id)
        .bind(media_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        quota::ensure_history_capacity(history_count, filled as i64)?;
    }
    // TMDB may know the series and none of its episodes. The row for the whole
    // of it is then all there is to say, and stays.
    let done = sqlx::query(
        r#"DELETE FROM watch_history said
        WHERE said.user_id = $1
          AND said.media_id = $2
          AND said.episode_id IS NULL
          AND NOT said.date_known
          AND (NOT $3 OR EXISTS (
              SELECT 1 FROM watch_history filled
              WHERE filled.user_id = $1
                AND filled.media_id = $2
                AND filled.episode_id IS NOT NULL
          ))"#,
    )
    .bind(user_id)
    .bind(media_id)
    .bind(still_said)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        > 0;
    tx.commit().await?;
    if done {
        badges::recompute_quietly(pool, user_id, Some(media_id)).await;
    }
    Ok(done)
}

/// The same gap `backfill_incomplete_seasons` looks for, in one series.
pub(crate) async fn fetch_missing_seasons(
    pool: &PgPool,
    tmdb: &TmdbService,
    media: &Media,
) -> Result<(), AppError> {
    let missing = sqlx::query_scalar::<_, i32>(
        r#"SELECT seasons.season_number
        FROM seasons
        CROSS JOIN LATERAL (
            SELECT COUNT(*) AS cached FROM episodes WHERE episodes.season_id = seasons.id
        ) held
        WHERE seasons.media_id = $1
          AND seasons.season_number > 0
          AND CASE
              WHEN seasons.episode_count IS NULL THEN held.cached = 0
              ELSE held.cached < seasons.episode_count
          END
        ORDER BY seasons.season_number"#,
    )
    .bind(media.id)
    .fetch_all(pool)
    .await?;
    for season_number in missing {
        match tmdb
            .refresh_season_episodes(pool, media, season_number)
            .await
        {
            // Announced and never made: there is nothing in it to have seen.
            Ok(_) | Err(AppError::NotFound(_)) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Those a restart or an unwell TMDB left behind. Returns how many were filled
/// in and how many could not be.
pub async fn fill_in_pending(
    pool: &PgPool,
    tmdb: &TmdbService,
    budget: i64,
) -> Result<(usize, usize), AppError> {
    let pending = sqlx::query_as::<_, (Uuid, Uuid)>(
        r#"SELECT DISTINCT said.user_id, said.media_id
        FROM watch_history said
        JOIN media ON media.id = said.media_id AND media.media_type = 'tv'
        WHERE said.episode_id IS NULL
          AND NOT said.date_known
          AND EXISTS (SELECT 1 FROM seasons WHERE seasons.media_id = said.media_id)
        LIMIT $1"#,
    )
    .bind(budget)
    .fetch_all(pool)
    .await?;
    let (mut filled, mut failed) = (0, 0);
    for (user_id, media_id) in pending {
        match fill_in(pool, tmdb, user_id, media_id).await {
            Ok(true) => filled += 1,
            Ok(false) => {}
            Err(error @ (AppError::DatabaseError(_) | AppError::InternalError(_))) => {
                return Err(error);
            }
            Err(error) => {
                log::warn!("seen series could not be filled in media_id={media_id}: {error}");
                failed += 1;
            }
        }
    }
    Ok((filled, failed))
}
