//! What is on the services a member has.
//!
//! Titles on the lists of members who picked their services are looked up once
//! a day. The answer is kept, for "what do I watch tonight" to put first what
//! can be started right away, and compared with the one before, to say when a
//! title arrived.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, Utc};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::dto::media::{StreamingService, StreamingServicesResponse, WatchProviderEntry};
use crate::errors::AppError;
use crate::services::catalog_backoff::{self, RefreshOutcome};
use crate::services::job_lock::JobLock;
use crate::services::notifications;
use crate::services::release_schedule::ReleaseScheduleOptions;
use crate::services::tmdb::TmdbService;

const STREAMING_ADVISORY_LOCK: i64 = 0x5641_5a55_5445_5356;
const MAX_SERVICES_PER_USER: i64 = 60;
const RECHECK_HOURS: i64 = 24;
/// A title back sooner than this never really left; the source lost it.
const RETURN_DAYS: i64 = 30;
/// Compared with an answer older than this, "arrived" could mean months ago.
const COMPARABLE_DAYS: i64 = 14;

/// The ones to show first, in this order. TMDB's own priority for a country
/// puts services nobody here has heard of above HBO Max.
const WELL_KNOWN: [i32; 12] = [
    8,    // Netflix
    1899, // HBO Max
    337,  // Disney Plus
    119,  // Amazon Prime Video
    9,    // Amazon Prime Video, United States
    1773, // SkyShowtime
    350,  // Apple TV+
    15,   // Hulu
    2303, // Paramount Plus
    386,  // Peacock
    283,  // Crunchyroll
    11,   // MUBI
];
/// Shops: titles are bought or rented there one by one, so having them says
/// nothing about what can be started.
const STORES: [i32; 5] = [2, 3, 10, 68, 192];

pub async fn country(pool: &PgPool, user_id: Uuid) -> Result<String, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COALESCE((SELECT country_code FROM user_calendar_preferences WHERE user_id = $1), 'RO')",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

fn in_order(services: Vec<WatchProviderEntry>, mine: &HashSet<i32>) -> Vec<StreamingService> {
    let rank = |id: i32| WELL_KNOWN.iter().position(|known| *known == id);
    let mut services: Vec<_> = services
        .into_iter()
        .filter(|service| !STORES.contains(&service.provider_id))
        .map(|service| StreamingService {
            well_known: rank(service.provider_id).is_some(),
            selected: mine.contains(&service.provider_id),
            service,
        })
        .collect();
    // Stable, so the rest keep the country's own order.
    services.sort_by_key(|entry| rank(entry.service.provider_id).unwrap_or(usize::MAX));
    services
}

pub async fn list_services(
    pool: &PgPool,
    tmdb: &TmdbService,
    user_id: Uuid,
) -> Result<StreamingServicesResponse, AppError> {
    let region = country(pool, user_id).await?;
    let mine = sqlx::query_scalar::<_, i32>(
        "SELECT provider_id FROM user_streaming_services WHERE user_id = $1",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?
    .into_iter()
    .collect();
    let services = tmdb.get_region_services(pool, &region).await?;
    Ok(StreamingServicesResponse {
        services: in_order(services, &mine),
        region,
    })
}

pub async fn add_service(pool: &PgPool, user_id: Uuid, provider_id: i32) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR UPDATE")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    let others: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM user_streaming_services WHERE user_id = $1 AND provider_id <> $2",
    )
    .bind(user_id)
    .bind(provider_id)
    .fetch_one(&mut *tx)
    .await?;
    if others >= MAX_SERVICES_PER_USER {
        return Err(AppError::Conflict(format!(
            "At most {MAX_SERVICES_PER_USER} services can be picked"
        )));
    }
    sqlx::query(
        "INSERT INTO user_streaming_services (user_id, provider_id) VALUES ($1, $2)
         ON CONFLICT DO NOTHING",
    )
    .bind(user_id)
    .bind(provider_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn remove_service(
    pool: &PgPool,
    user_id: Uuid,
    provider_id: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM user_streaming_services WHERE user_id = $1 AND provider_id = $2")
        .bind(user_id)
        .bind(provider_id)
        .execute(pool)
        .await?;
    Ok(())
}

#[derive(Debug, Default)]
pub struct StreamingSummary {
    pub selected: usize,
    pub checked: usize,
    pub notified: u64,
    pub failures: usize,
    pub stopped_early: bool,
    pub skipped_locked: bool,
}

#[derive(sqlx::FromRow)]
struct Candidate {
    media_id: Uuid,
    tmdb_id: i32,
    media_type: String,
    countries: Vec<String>,
    failures: i16,
}

/// Titles still ahead of somebody who picked their services, the ones never
/// looked up first. One answer covers every country, so a title is one request
/// however many countries its members are in.
async fn candidates(pool: &PgPool, budget: u32) -> Result<Vec<Candidate>, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT
            m.id AS media_id,
            m.tmdb_id,
            m.media_type,
            ARRAY_AGG(DISTINCT member.country_code) AS countries,
            COALESCE(MAX(checked.consecutive_failures), 0::smallint) AS failures
        FROM (
            SELECT users.id AS user_id, COALESCE(preference.country_code, 'RO') AS country_code
            FROM users
            LEFT JOIN user_calendar_preferences preference ON preference.user_id = users.id
            WHERE EXISTS (
                SELECT 1 FROM user_streaming_services mine WHERE mine.user_id = users.id
            )
        ) member
        JOIN user_media tracked
          ON tracked.user_id = member.user_id
         AND tracked.status IN ('plan_to_watch', 'watching', 'on_hold')
        JOIN media m ON m.id = tracked.media_id
        LEFT JOIN media_availability_checks checked
          ON checked.media_id = m.id AND checked.country_code = member.country_code
        WHERE checked.next_attempt_at IS NULL OR checked.next_attempt_at <= NOW()
        GROUP BY m.id
        ORDER BY MIN(checked.next_attempt_at) NULLS FIRST, m.popularity DESC NULLS LAST, m.id
        LIMIT $1"#,
    )
    .bind(i64::from(budget))
    .fetch_all(pool)
    .await
}

/// The services a title was not on at the last look. None after a first look:
/// what was there all along did not arrive.
fn arrivals<'a>(
    before: &HashMap<i32, (bool, DateTime<Utc>)>,
    now_on: &'a [WatchProviderEntry],
    last_success_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Vec<&'a WatchProviderEntry> {
    if last_success_at.is_none_or(|at| now - at > Duration::days(COMPARABLE_DAYS)) {
        return Vec::new();
    }
    now_on
        .iter()
        .filter(|service| match before.get(&service.provider_id) {
            None => true,
            Some((available, changed_at)) => {
                !available && now - *changed_at > Duration::days(RETURN_DAYS)
            }
        })
        .collect()
}

async fn record(
    tx: &mut Transaction<'_, Postgres>,
    media_id: Uuid,
    country_code: &str,
    now_on: &[WatchProviderEntry],
) -> Result<u64, AppError> {
    let last_success_at = sqlx::query_scalar::<_, Option<DateTime<Utc>>>(
        "SELECT last_success_at FROM media_availability_checks
         WHERE media_id = $1 AND country_code = $2",
    )
    .bind(media_id)
    .bind(country_code)
    .fetch_optional(&mut **tx)
    .await?
    .flatten();
    let before = sqlx::query_as::<_, (i32, bool, DateTime<Utc>)>(
        "SELECT provider_id, available, changed_at FROM media_availability
         WHERE media_id = $1 AND country_code = $2",
    )
    .bind(media_id)
    .bind(country_code)
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|(id, available, changed_at)| (id, (available, changed_at)))
    .collect();
    let arrived = arrivals(&before, now_on, last_success_at, Utc::now());

    let ids: Vec<i32> = now_on.iter().map(|service| service.provider_id).collect();
    let names: Vec<String> = now_on.iter().map(stored_name).collect();
    let logos: Vec<Option<&str>> = now_on
        .iter()
        .map(|service| {
            service
                .logo_path
                .as_deref()
                .filter(|path| path.len() <= 255)
        })
        .collect();
    sqlx::query(
        "UPDATE media_availability SET available = FALSE, changed_at = NOW()
         WHERE media_id = $1 AND country_code = $2 AND available AND provider_id <> ALL($3)",
    )
    .bind(media_id)
    .bind(country_code)
    .bind(&ids)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        r#"INSERT INTO media_availability
            (media_id, country_code, provider_id, provider_name, logo_path)
        SELECT $1, $2, service.id, service.name, service.logo
        FROM UNNEST($3::int[], $4::text[], $5::text[]) AS service(id, name, logo)
        ON CONFLICT (media_id, country_code, provider_id) DO UPDATE SET
            provider_name = EXCLUDED.provider_name,
            logo_path = EXCLUDED.logo_path,
            changed_at = CASE
                WHEN media_availability.available THEN media_availability.changed_at
                ELSE NOW()
            END,
            available = TRUE"#,
    )
    .bind(media_id)
    .bind(country_code)
    .bind(&ids)
    .bind(&names)
    .bind(&logos)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        r#"INSERT INTO media_availability_checks
            (media_id, country_code, last_success_at, next_attempt_at)
        VALUES ($1, $2, NOW(), NOW() + make_interval(hours => $3))
        ON CONFLICT (media_id, country_code) DO UPDATE SET
            last_success_at = EXCLUDED.last_success_at,
            next_attempt_at = EXCLUDED.next_attempt_at,
            consecutive_failures = 0"#,
    )
    .bind(media_id)
    .bind(country_code)
    .bind(RECHECK_HOURS as i32)
    .execute(&mut **tx)
    .await?;

    if arrived.is_empty() {
        return Ok(0);
    }
    let ids: Vec<i32> = arrived.iter().map(|service| service.provider_id).collect();
    let names: Vec<String> = arrived.into_iter().map(stored_name).collect();
    notifications::now_streaming(tx, media_id, country_code, &ids, &names).await
}

fn stored_name(service: &WatchProviderEntry) -> String {
    service.name.chars().take(120).collect()
}

async fn record_failure(
    pool: &PgPool,
    candidate: &Candidate,
    outcome: RefreshOutcome,
) -> Result<(), sqlx::Error> {
    let delay = catalog_backoff::retry_delay(outcome.label(), candidate.failures);
    sqlx::query(
        r#"INSERT INTO media_availability_checks
            (media_id, country_code, next_attempt_at, consecutive_failures)
        SELECT $1, country, $3, 1 FROM UNNEST($2::text[]) AS country
        ON CONFLICT (media_id, country_code) DO UPDATE SET
            next_attempt_at = EXCLUDED.next_attempt_at,
            consecutive_failures = LEAST(media_availability_checks.consecutive_failures, 100) + 1"#,
    )
    .bind(candidate.media_id)
    .bind(&candidate.countries)
    .bind(Utc::now() + delay)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn sync_streaming_availability(
    pool: &PgPool,
    tmdb: &TmdbService,
    options: ReleaseScheduleOptions,
) -> Result<StreamingSummary, AppError> {
    let mut summary = StreamingSummary::default();
    let Some(lock) = JobLock::try_acquire(pool, STREAMING_ADVISORY_LOCK).await? else {
        summary.skipped_locked = true;
        return Ok(summary);
    };

    let candidates = candidates(pool, options.budget).await?;
    summary.selected = candidates.len();
    for (index, candidate) in candidates.iter().enumerate() {
        if index > 0 && !options.request_delay.is_zero() {
            tokio::time::sleep(options.request_delay).await;
        }
        match tmdb
            .fetch_watch_providers(&candidate.media_type, candidate.tmdb_id)
            .await
        {
            Ok(mut answer) => {
                let mut tx = pool.begin().await?;
                for country_code in &candidate.countries {
                    let now_on = answer
                        .results
                        .remove(country_code)
                        .unwrap_or_default()
                        .into_response(country_code.clone())
                        .stream;
                    summary.notified +=
                        record(&mut tx, candidate.media_id, country_code, &now_on).await?;
                }
                tx.commit().await?;
                summary.checked += 1;
            }
            Err(error) => {
                let reason = error.to_string();
                let outcome = catalog_backoff::classify(error)?;
                log::warn!(
                    "streaming availability check failed tmdb_id={} type={} outcome={}: {reason}",
                    candidate.tmdb_id,
                    candidate.media_type,
                    outcome.label()
                );
                record_failure(pool, candidate, outcome).await?;
                summary.failures += 1;
                if outcome.stops_the_run() {
                    summary.stopped_early = true;
                    break;
                }
            }
        }
    }
    lock.release().await?;
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn service(provider_id: i32) -> WatchProviderEntry {
        WatchProviderEntry {
            provider_id,
            name: format!("Service {provider_id}"),
            logo_path: None,
        }
    }

    fn arrived(
        before: &[(i32, bool, i64)],
        last_success_days: Option<i64>,
        now_on: &[i32],
    ) -> Vec<i32> {
        let now = Utc::now();
        let before = before
            .iter()
            .map(|(id, available, days)| (*id, (*available, now - Duration::days(*days))))
            .collect();
        let now_on: Vec<_> = now_on.iter().copied().map(service).collect();
        let last = last_success_days.map(|days| now - Duration::days(days));
        arrivals(&before, &now_on, last, now)
            .into_iter()
            .map(|service| service.provider_id)
            .collect()
    }

    #[test]
    fn nothing_arrives_at_the_first_look() {
        assert!(arrived(&[], None, &[8, 337]).is_empty());
    }

    #[test]
    fn a_service_not_there_at_the_last_look_is_an_arrival() {
        assert_eq!(arrived(&[(8, true, 90)], Some(1), &[8, 337]), vec![337]);
        assert_eq!(arrived(&[], Some(1), &[8]), vec![8]);
    }

    #[test]
    fn a_service_lost_for_a_few_days_did_not_arrive_again() {
        assert!(arrived(&[(8, false, 3)], Some(1), &[8]).is_empty());
        assert_eq!(arrived(&[(8, false, 45)], Some(1), &[8]), vec![8]);
    }

    #[test]
    fn an_old_answer_is_not_compared_with() {
        assert!(arrived(&[], Some(60), &[8]).is_empty());
    }

    #[test]
    fn well_known_services_lead_and_shops_are_left_out() {
        let ordered = in_order(
            [190, 10, 1773, 8, 551].map(service).to_vec(),
            &HashSet::from([1773]),
        );
        let ids: Vec<_> = ordered
            .iter()
            .map(|entry| (entry.service.provider_id, entry.well_known, entry.selected))
            .collect();
        assert_eq!(
            ids,
            vec![
                (8, true, false),
                (1773, true, true),
                (190, false, false),
                (551, false, false),
            ]
        );
    }
}
