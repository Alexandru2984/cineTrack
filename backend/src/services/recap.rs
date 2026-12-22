//! A member's year, worked out from their watch history.
//!
//! # What does not count
//!
//! Marking a series watched writes every episode with the moment it was marked,
//! which is how people fill in what they saw years ago. Measured in December
//! 2026, more than half of all the hours "watched in 2026" had arrived that
//! way: one account had 419 of them on a single day. A recap built from those
//! rows congratulates somebody on a binge that did not happen, and this one is
//! made to be shown to other people.
//!
//! Nothing in a row says which kind it is, but a day does: nobody watches more
//! than sixteen hours. A day over that limit is left out whole, from every
//! figure alike, so the totals still add up; `backfilled_watches` says how much
//! was left out. The statistics page keeps counting all of it.

use chrono::NaiveDate;
use sqlx::PgPool;
use uuid::Uuid;

use crate::dto::stats::*;
use crate::errors::AppError;

/// Fewer events than this say nothing about a habit.
const MIN_WATCHES_FOR_HABITS: i64 = 10;

/// What a genre of `m` is called, `genre` being one entry of its `genres`.
///
/// Anime is Animation made in Japanese, as the library's filter has it: TMDB
/// has no genre for it, and "Animation" is not what anyone calls it.
macro_rules! genre_name {
    () => {
        "CASE WHEN genre->>'id' = '16' AND m.original_language = 'ja' THEN 'Anime' ELSE genre->>'name' END"
    };
}
pub(crate) use genre_name;

/// Every query here reads the same rows, so the filter is written once.
///
/// `$1` member, `$2` first day, `$3` last day, `$4` minutes from UTC. The year
/// is a half-open timestamp range rather than `EXTRACT(YEAR ...)`, so the
/// `(user_id, watched_at)` index can satisfy it.
macro_rules! from_watched {
    ($($query:expr),+) => {
        concat!(
            r#"WITH events AS (
                SELECT wh.media_id,
                       m.media_type,
                       (wh.watched_at AT TIME ZONE 'UTC') + make_interval(mins => $4) AS local_at,
                       COALESCE(e.runtime_minutes, m.runtime_minutes, 0) AS minutes
                FROM watch_history wh
                JOIN media m ON m.id = wh.media_id
                LEFT JOIN episodes e ON e.id = wh.episode_id
                WHERE wh.user_id = $1
                  AND wh.date_known
                  AND wh.watched_at >= (($2::date::timestamp - make_interval(mins => $4)) AT TIME ZONE 'UTC')
                  AND wh.watched_at < ((($3::date + 1)::timestamp - make_interval(mins => $4)) AT TIME ZONE 'UTC')
            ),
            dated AS (
                SELECT *, SUM(minutes) OVER (PARTITION BY local_at::date) AS day_minutes
                FROM events
            ),
            watched AS (SELECT * FROM dated WHERE day_minutes <= 16 * 60) "#,
            $($query),+
        )
    };
}

pub async fn load(
    pool: &PgPool,
    user_id: Uuid,
    year: i32,
    offset: i32,
) -> Result<WrappedStats, AppError> {
    let invalid = || AppError::BadRequest("Invalid year".to_string());
    let start = NaiveDate::from_ymd_opt(year, 1, 1).ok_or_else(invalid)?;
    let end = NaiveDate::from_ymd_opt(year, 12, 31).ok_or_else(invalid)?;

    // Binds the four parameters every query shares.
    macro_rules! recap_query {
        ($row:ty, $($query:expr),+) => {
            sqlx::query_as::<_, $row>(from_watched!($($query),+))
                .bind(user_id)
                .bind(start)
                .bind(end)
                .bind(offset)
        };
    }

    let (total_watches, movies_watched, episodes_watched, distinct_titles, total_minutes) =
        recap_query!(
            (i64, i64, i64, i64, i64),
            r#"SELECT COUNT(*)::bigint,
                  COUNT(*) FILTER (WHERE media_type = 'movie')::bigint,
                  COUNT(*) FILTER (WHERE media_type = 'tv')::bigint,
                  COUNT(DISTINCT media_id)::bigint,
                  COALESCE(SUM(minutes), 0)::bigint
           FROM watched"#
        )
        .fetch_one(pool)
        .await?;

    let (backfilled_watches,) = recap_query!(
        (i64,),
        "SELECT COUNT(*) FILTER (WHERE day_minutes > 16 * 60)::bigint FROM dated"
    )
    .fetch_one(pool)
    .await?;

    // Once per title: a long series is not thirty votes for its genre.
    let top_genres = recap_query!(
        (String, i64),
        "SELECT ",
        genre_name!(),
        r#" AS genre_name, COUNT(*)::bigint
           FROM (SELECT DISTINCT media_id FROM watched) titles
           JOIN media m ON m.id = titles.media_id,
           jsonb_array_elements(
               CASE WHEN jsonb_typeof(m.genres) = 'array' THEN m.genres ELSE '[]'::jsonb END
           ) AS genre
           WHERE NULLIF(btrim(genre->>'name'), '') IS NOT NULL
           GROUP BY genre_name
           ORDER BY COUNT(*) DESC, genre_name
           LIMIT 5"#
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|(genre, count)| GenreDistribution { genre, count })
    .collect();

    // By event count, so a binged show ranks high.
    let top_shows = recap_query!(
        (i32, String, String, Option<String>, i64),
        r#"SELECT m.tmdb_id, m.media_type, m.title, m.poster_path, COUNT(*)::bigint
           FROM watched
           JOIN media m ON m.id = watched.media_id
           GROUP BY m.tmdb_id, m.media_type, m.title, m.poster_path
           ORDER BY COUNT(*) DESC, m.title
           LIMIT 5"#
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(
        |(tmdb_id, media_type, title, poster_path, count)| WrappedTitle {
            tmdb_id,
            media_type,
            title,
            poster_path,
            count,
        },
    )
    .collect();

    // Per-month counts, back-filled to a full 12-month series.
    let month_rows = recap_query!(
        (i32, i64),
        r#"SELECT EXTRACT(MONTH FROM local_at)::int AS month, COUNT(*)::bigint
           FROM watched
           GROUP BY month"#
    )
    .fetch_all(pool)
    .await?;
    let monthly = (1..=12)
        .map(|month| WrappedMonth {
            month,
            count: month_rows
                .iter()
                .find(|(row, _)| *row == month)
                .map_or(0, |(_, count)| *count),
        })
        .collect();

    // One row per day: the streak, the first and last watch and the busiest day
    // all come from it.
    let days = recap_query!(
        (NaiveDate, i64, i64),
        r#"SELECT local_at::date AS day, COUNT(*)::bigint, SUM(minutes)::bigint
           FROM watched
           GROUP BY day
           ORDER BY day"#
    )
    .fetch_all(pool)
    .await?;

    let (peak_weekday, peak_hour) = if total_watches >= MIN_WATCHES_FOR_HABITS {
        recap_query!(
            (Option<i32>, Option<i32>),
            r#"SELECT
                (SELECT EXTRACT(ISODOW FROM local_at)::int AS weekday
                 FROM watched GROUP BY weekday ORDER BY COUNT(*) DESC, weekday LIMIT 1),
                (SELECT EXTRACT(HOUR FROM local_at)::int AS hour
                 FROM watched GROUP BY hour ORDER BY COUNT(*) DESC, hour LIMIT 1)"#
        )
        .fetch_one(pool)
        .await?
    } else {
        (None, None)
    };

    let mut languages: Vec<WrappedLanguage> = recap_query!(
        (String, i64),
        r#"SELECT m.original_language, COUNT(*)::bigint
           FROM (SELECT DISTINCT media_id FROM watched) titles
           JOIN media m ON m.id = titles.media_id
           WHERE m.original_language IS NOT NULL
           GROUP BY m.original_language
           ORDER BY COUNT(*) DESC, m.original_language"#
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|(code, count)| WrappedLanguage { code, count })
    .collect();
    let language_count = languages.len() as i64;
    languages.truncate(5);

    // Finished this year, and actually watched this year: marking an old
    // favourite as completed also dates it today.
    let (shows_completed,) = recap_query!(
        (i64,),
        r#"SELECT COUNT(*)::bigint
           FROM user_media um
           WHERE um.user_id = $1
             AND um.status = 'completed'
             AND um.completed_at BETWEEN $2 AND $3
             AND EXISTS (
                 SELECT 1 FROM watched
                 WHERE watched.media_id = um.media_id AND watched.media_type = 'tv'
             )"#
    )
    .fetch_one(pool)
    .await?;

    Ok(WrappedStats {
        year,
        total_watches,
        movies_watched,
        episodes_watched,
        distinct_titles,
        total_hours: total_minutes as f64 / 60.0,
        longest_streak: longest_run(&days),
        first_watch: days.first().map(|(day, ..)| day.to_string()),
        last_watch: days.last().map(|(day, ..)| day.to_string()),
        top_genres,
        top_shows,
        monthly,
        busiest_day: busiest_day(&days),
        peak_weekday,
        peak_hour,
        shows_completed,
        language_count,
        languages,
        backfilled_watches,
    })
}

/// The longest run of consecutive days. `days` is in order, one row per day.
fn longest_run(days: &[(NaiveDate, i64, i64)]) -> i32 {
    let mut longest = 0;
    let mut run = 0;
    let mut previous: Option<NaiveDate> = None;
    for (day, ..) in days {
        run = if previous.and_then(|date| date.succ_opt()) == Some(*day) {
            run + 1
        } else {
            1
        };
        longest = longest.max(run);
        previous = Some(*day);
    }
    longest
}

/// The day with the most hours on it. One title is an evening, not a binge.
fn busiest_day(days: &[(NaiveDate, i64, i64)]) -> Option<WrappedDay> {
    days.iter()
        .filter(|(_, count, minutes)| *count >= 2 && *minutes > 0)
        // The earliest of equals, whichever order the rows came in.
        .max_by_key(|(day, count, minutes)| (*minutes, *count, std::cmp::Reverse(*day)))
        .map(|(day, count, minutes)| WrappedDay {
            date: day.to_string(),
            count: *count,
            hours: *minutes as f64 / 60.0,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(text: &str, count: i64, minutes: i64) -> (NaiveDate, i64, i64) {
        (text.parse().unwrap(), count, minutes)
    }

    #[test]
    fn a_streak_is_consecutive_days() {
        assert_eq!(longest_run(&[]), 0);
        assert_eq!(longest_run(&[day("2026-03-01", 1, 30)]), 1);
        assert_eq!(
            longest_run(&[
                day("2026-02-27", 1, 30),
                day("2026-02-28", 1, 30),
                day("2026-03-01", 1, 30),
                day("2026-03-05", 1, 30),
                day("2026-03-06", 1, 30),
            ]),
            3
        );
    }

    #[test]
    fn the_busiest_day_has_the_most_hours_and_more_than_one_title() {
        let busiest = busiest_day(&[
            day("2026-01-01", 1, 200),
            day("2026-01-02", 3, 150),
            day("2026-01-03", 5, 150),
            day("2026-01-04", 5, 150),
        ])
        .unwrap();
        assert_eq!(busiest.date, "2026-01-03");
        assert_eq!(busiest.count, 5);
        assert_eq!(busiest.hours, 2.5);
        assert!(busiest_day(&[day("2026-01-01", 1, 200)]).is_none());
    }
}
