//! "What do I watch tonight?": a few titles out of the member's own list.
//!
//! Only what they already put there is suggested. The discovery shelves are for
//! finding something new; this answers the evening when the list is long and
//! nobody wants to read it.
//!
//! With a friend named, it answers for both: first what is on both lists, then
//! what is on the member's and new to the friend. What is only on the friend's
//! list is never shown, nor hinted at.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use chrono::{DateTime, NaiveDate, Utc};
use serde_json::Value;
use sqlx::{types::Json, FromRow, PgPool};
use uuid::Uuid;

use crate::dto::media::{
    TonightGenre, TonightNextEpisode, TonightPick, TonightReason, TonightResponse,
    WatchProviderEntry,
};
use crate::errors::AppError;
use crate::routes::calendar::up_next_ctes;
use crate::routes::hubs::genre_by_id;
use crate::routes::title_pages::Language;
use crate::services::{catalog, streaming};

/// Ten rounds of three. The client shows them a round at a time, so "others"
/// needs no request and no list of what was already shown.
const MAX_PICKS: usize = 30;
const MAX_GENRES: usize = 8;
const MAX_FRIENDS: usize = 50;
/// Two finished titles or one favourite. Less than that is not a taste, and
/// saying so to somebody who finished one comedy would be a guess.
const MIN_TASTE: f64 = 4.0;
/// How much of the strongest genre's weight another needs to be named as one
/// the member likes.
const LIKED_SHARE: f64 = 0.1;
const WELL_RATED: f64 = 7.5;
const RECENTLY_WATCHED_DAYS: i64 = 30;

const TASTE_SHARE: f64 = 0.35;
const RATING_SHARE: f64 = 0.15;
/// What changes from one day to the next. Without it the same three titles
/// would lead every evening until they were watched. Simulated over 120 days of
/// a real library of 359 candidates: at 0.35 one film led on 22% of them, at
/// this on 13%, and the films that led fitted the member's taste just as well.
const DAILY_SHARE: f64 = 0.5;
/// Small, because Up next already puts these first on the same screen.
const RECENT_BONUS: f64 = 0.1;

pub struct TonightFilter<'a> {
    pub media_type: Option<&'a str>,
    /// `anime` or a TMDB genre id, as in the library's filter.
    pub genre: Option<&'a str>,
    pub language: Option<&'a str>,
    pub with: Option<&'a str>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Company {
    OnBoth,
    NewToFriend,
}

#[derive(Clone, FromRow)]
struct Candidate {
    media_id: Uuid,
    tmdb_id: i32,
    media_type: String,
    title: String,
    poster_path: Option<String>,
    release_date: Option<NaiveDate>,
    vote_average: Option<f64>,
    genres: Option<Value>,
    original_language: Option<String>,
    added_at: DateTime<Utc>,
    runtime_minutes: Option<i32>,
    season_number: Option<i32>,
    episode_number: Option<i32>,
    last_watched_at: Option<DateTime<Utc>>,
    services: Option<Json<Vec<WatchProviderEntry>>>,
    /// How it stands with the friend, when there is one.
    #[sqlx(skip)]
    company: Option<Company>,
}

impl Candidate {
    /// Its genres as (key, TMDB's name). Animation made in Japanese is
    /// `anime`, the rule the library's filter and the recap share.
    fn genres(&self) -> Vec<(String, String)> {
        let anime = self.original_language.as_deref() == Some("ja");
        self.genres
            .as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|genre| {
                let id = genre.get("id")?.as_i64()?;
                if id == 16 && anime {
                    return Some(("anime".to_string(), "Anime".to_string()));
                }
                let name = genre.get("name")?.as_str()?.trim();
                (!name.is_empty()).then(|| (id.to_string(), name.to_string()))
            })
            .collect()
    }

    /// Where a series was left. None for a film, and before the first episode.
    fn position(&self) -> Option<(i32, i32)> {
        self.season_number.zip(self.episode_number)
    }

    fn next_episode(&self) -> Option<TonightNextEpisode> {
        Some(TonightNextEpisode {
            season_number: self.season_number?,
            episode_number: self.episode_number?,
            last_watched_at: self.last_watched_at?,
        })
    }
}

/// How much each genre weighs in what the member finished, is watching, rated
/// or marked as a favourite.
///
/// Not `discovery::load_preferences`: that one counts the watchlist too, which
/// is right for finding new titles and circular here, where every candidate is
/// on the watchlist and would vouch for itself.
async fn load_taste(pool: &PgPool, user_id: Uuid) -> Result<HashMap<String, f64>, sqlx::Error> {
    let rows = sqlx::query_as::<_, (String, f64)>(
        r#"SELECT genre_key, SUM(weight)::double precision
        FROM (
            SELECT
                CASE
                    WHEN genre->>'id' = '16' AND m.original_language = 'ja' THEN 'anime'
                    ELSE genre->>'id'
                END AS genre_key,
                CASE WHEN tracked.is_favorite THEN 4 ELSE 0 END
                + CASE
                    WHEN tracked.rating >= 8 THEN 3
                    WHEN tracked.rating >= 6 THEN 1
                    WHEN tracked.rating <= 4 THEN -3
                    ELSE 0
                END
                + CASE tracked.status
                    WHEN 'completed' THEN 2
                    WHEN 'watching' THEN 1
                    ELSE 0
                END AS weight
            FROM user_media tracked
            JOIN media m ON m.id = tracked.media_id
            CROSS JOIN LATERAL jsonb_array_elements(
                CASE WHEN jsonb_typeof(m.genres) = 'array' THEN m.genres ELSE '[]'::jsonb END
            ) AS genre
            WHERE tracked.user_id = $1
        ) weighted
        WHERE genre_key IS NOT NULL
        GROUP BY genre_key
        HAVING SUM(weight) > 0"#,
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

/// Everything on the member's list that could be put on this evening: films
/// that are out, series not started yet, and series with a next episode to
/// watch. A series whose next episode is not certain is left out, as it is
/// from Up next.
async fn load_candidates(
    pool: &PgPool,
    user_id: Uuid,
    filter: &TonightFilter<'_>,
    country_code: &str,
) -> Result<Vec<Candidate>, sqlx::Error> {
    let (language_code, region_code) = catalog::locale_parts(filter.language);
    sqlx::query_as::<_, Candidate>(concat!(
        up_next_ctes!(),
        r#"
        SELECT
            m.id AS media_id,
            m.tmdb_id,
            m.media_type,
            COALESCE(localized.title, m.title) AS title,
            m.poster_path,
            m.release_date,
            m.tmdb_vote_average AS vote_average,
            m.genres,
            m.original_language,
            tracked.created_at AS added_at,
            COALESCE(next_episode.runtime_minutes, first_episode.runtime_minutes, m.runtime_minutes)
                AS runtime_minutes,
            next_ids.season_number,
            next_ids.episode_number,
            next_ids.last_watched_at,
            (
                SELECT JSONB_AGG(
                    JSONB_BUILD_OBJECT(
                        'provider_id', streaming.provider_id,
                        'name', streaming.provider_name,
                        'logo_path', streaming.logo_path
                    ) ORDER BY mine.added_at, mine.provider_id
                )
                FROM user_streaming_services mine
                JOIN media_availability streaming
                  ON streaming.provider_id = mine.provider_id
                 AND streaming.available
                WHERE mine.user_id = $1
                  AND streaming.media_id = m.id
                  AND streaming.country_code = $6
            ) AS services
        FROM user_media tracked
        JOIN media m ON m.id = tracked.media_id
        LEFT JOIN progress ON progress.media_id = m.id
        LEFT JOIN next_ids
          ON next_ids.media_id = m.id
         AND NOT EXISTS (SELECT 1 FROM withheld WHERE withheld.media_id = m.id)
        LEFT JOIN episodes next_episode ON next_episode.id = next_ids.episode_id
        LEFT JOIN LATERAL (
            SELECT episodes.runtime_minutes
            FROM seasons
            JOIN episodes ON episodes.season_id = seasons.id
            WHERE m.media_type = 'tv'
              AND seasons.media_id = m.id
              AND seasons.season_number = 1
              AND episodes.runtime_minutes > 0
            ORDER BY episodes.episode_number
            LIMIT 1
        ) first_episode ON TRUE
        LEFT JOIN LATERAL (
            SELECT aliases.title
            FROM media_title_aliases aliases
            WHERE aliases.media_id = m.id
              AND aliases.kind = 'translation'
              AND aliases.language_code = $4
            ORDER BY
                CASE
                    WHEN aliases.region_code = $5 THEN 0
                    WHEN aliases.region_code = '' THEN 1
                    ELSE 2
                END,
                aliases.title
            LIMIT 1
        ) localized ON TRUE
        WHERE tracked.user_id = $1
          AND tracked.status IN ('plan_to_watch', 'watching')
          AND ($3::text IS NULL OR m.media_type = $3)
          AND CASE
              WHEN m.media_type = 'tv' AND progress.media_id IS NOT NULL
                  THEN next_ids.media_id IS NOT NULL
              ELSE m.release_date <= CURRENT_DATE
          END
          -- A title turned down in discovery and put on the list afterwards was
          -- chosen after all; only a "not interested" said since counts.
          AND NOT EXISTS (
              SELECT 1
              FROM discovery_dismissals dismissal
              WHERE dismissal.user_id = $1
                AND dismissal.media_id = m.id
                AND dismissal.created_at >= tracked.created_at
          )"#
    ))
    .bind(user_id)
    .bind(false)
    .bind(filter.media_type)
    .bind(language_code)
    .bind(region_code)
    .bind(country_code)
    .fetch_all(pool)
    .await
}

/// Those the member follows and is followed by. Following a public account asks
/// nobody, so one direction is not enough to learn anything about a list.
async fn load_friends(pool: &PgPool, user_id: Uuid) -> Result<Vec<(Uuid, String)>, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT friend.id, friend.username
        FROM follows mine
        JOIN follows theirs
          ON theirs.follower_id = mine.following_id
         AND theirs.following_id = mine.follower_id
         AND theirs.status = 'accepted'
        JOIN users friend ON friend.id = mine.following_id
        WHERE mine.follower_id = $1 AND mine.status = 'accepted'
        ORDER BY LOWER(friend.username)"#,
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Every title the member has anything to do with.
async fn load_known(pool: &PgPool, user_id: Uuid) -> Result<HashSet<Uuid>, sqlx::Error> {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT media_id FROM user_media WHERE user_id = $1
         UNION
         SELECT media_id FROM watch_history WHERE user_id = $1",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(ids.into_iter().collect())
}

/// Leaves what two people can put on without one of them skipping or repeating
/// anything.
fn for_both(
    mine: Vec<Candidate>,
    theirs: &[Candidate],
    known_to_them: &HashSet<Uuid>,
) -> Vec<Candidate> {
    let theirs: HashMap<Uuid, Option<(i32, i32)>> = theirs
        .iter()
        .map(|candidate| (candidate.media_id, candidate.position()))
        .collect();
    mine.into_iter()
        .filter_map(|candidate| {
            let company = match theirs.get(&candidate.media_id) {
                Some(position) if *position == candidate.position() => Company::OnBoth,
                None if candidate.position().is_none()
                    && !known_to_them.contains(&candidate.media_id) =>
                {
                    Company::NewToFriend
                }
                _ => return None,
            };
            Some(Candidate {
                company: Some(company),
                ..candidate
            })
        })
        .collect()
}

/// One weighs as much as the other, however much longer their history is.
fn shared_taste(
    mine: &HashMap<String, f64>,
    theirs: &HashMap<String, f64>,
) -> HashMap<String, f64> {
    let mut shared = HashMap::new();
    for taste in [mine, theirs] {
        let strongest = taste.values().copied().fold(0.0, f64::max);
        for (key, weight) in taste {
            *shared.entry(key.clone()).or_insert(0.0) += weight / strongest;
        }
    }
    shared
}

/// The same number between 0 and 1 for a title all day, another tomorrow.
fn daily_draw(media_id: Uuid, day: NaiveDate) -> f64 {
    let mut hasher = DefaultHasher::new();
    (media_id, day).hash(&mut hasher);
    (hasher.finish() % 10_000) as f64 / 10_000.0
}

/// Matched taste over the square root of the genre count, as in discovery: a
/// title about everything must not win by breadth.
fn affinity(genres: &[(String, String)], taste: &HashMap<String, f64>) -> f64 {
    let matched: f64 = genres.iter().filter_map(|(key, _)| taste.get(key)).sum();
    matched / (genres.len().max(1) as f64).sqrt()
}

fn genre_label(key: &str, stored: &str, language: Language) -> String {
    key.parse()
        .ok()
        .and_then(genre_by_id)
        .map_or_else(|| stored.to_string(), |genre| genre.name(language).into())
}

fn reason(
    candidate: &Candidate,
    genres: &[(String, String)],
    taste: &HashMap<String, f64>,
    language: Language,
) -> TonightReason {
    match candidate.company {
        Some(Company::OnBoth) => return TonightReason::OnBoth,
        Some(Company::NewToFriend) => return TonightReason::NewToFriend,
        None => {}
    }
    if candidate.next_episode().is_some() {
        return TonightReason::NextEpisode;
    }
    let strongest = taste.values().copied().fold(0.0, f64::max);
    let floor = MIN_TASTE.max(strongest * LIKED_SHARE);
    let mut liked: Vec<(f64, &(String, String))> = genres
        .iter()
        .filter_map(|genre| Some((*taste.get(&genre.0)?, genre)))
        .filter(|(weight, _)| *weight >= floor)
        .collect();
    // The narrowest first. Half of everything is a drama, so by weight alone
    // every title would be suggested to everybody for being one.
    liked.sort_by(|left, right| {
        let anime = |entry: &(f64, &(String, String))| entry.1 .0 != "anime";
        anime(left)
            .cmp(&anime(right))
            .then_with(|| left.0.total_cmp(&right.0))
    });
    if !liked.is_empty() {
        return TonightReason::Taste {
            genres: liked
                .into_iter()
                .take(2)
                .map(|(_, (key, name))| genre_label(key, name, language))
                .collect(),
        };
    }
    if candidate
        .vote_average
        .is_some_and(|vote| vote >= WELL_RATED)
    {
        return TonightReason::WellRated;
    }
    TonightReason::OnList
}

/// Ranks the candidates and deals them out: a film, a series to start, a series
/// to go on with, and again. Three suggestions are only a choice when they
/// differ, and the best three by score are usually three of a kind.
///
/// Of each kind, what is on the member's own services comes before the rest,
/// however good the rest is: it is the evening that is being filled.
///
/// With a friend, everything on both lists goes before anything on one.
fn choose(
    candidates: Vec<Candidate>,
    taste: &HashMap<String, f64>,
    genre: Option<&str>,
    language: Language,
    now: DateTime<Utc>,
) -> TonightResponse {
    let mut counts: HashMap<String, TonightGenre> = HashMap::new();
    let mut kept = Vec::new();
    for candidate in candidates {
        let genres = candidate.genres();
        for (key, name) in &genres {
            counts
                .entry(key.clone())
                .or_insert_with(|| TonightGenre {
                    key: key.clone(),
                    name: genre_label(key, name, language),
                    count: 0,
                })
                .count += 1;
        }
        if genre.is_none_or(|wanted| genres.iter().any(|(key, _)| key == wanted)) {
            kept.push((affinity(&genres, taste), genres, candidate));
        }
    }

    let best = kept.iter().map(|(fit, ..)| *fit).fold(0.0, f64::max);
    let mut scored: Vec<_> = kept
        .into_iter()
        .map(|(fit, genres, candidate)| {
            let taste_score = if best > 0.0 { fit / best } else { 0.0 };
            // Five out of ten is where a TMDB average stops recommending
            // anything; a title without one sits in the middle.
            let rating_score = candidate
                .vote_average
                .filter(|vote| *vote > 0.0)
                .map_or(0.5, |vote| ((vote - 5.0) / 4.0).clamp(0.0, 1.0));
            let recent = candidate
                .last_watched_at
                .is_some_and(|at| (now - at).num_days() < RECENTLY_WATCHED_DAYS);
            let score = TASTE_SHARE * taste_score
                + RATING_SHARE * rating_score
                + DAILY_SHARE * daily_draw(candidate.media_id, now.date_naive())
                + if recent { RECENT_BONUS } else { 0.0 };
            (score, genres, candidate)
        })
        .collect();
    scored.sort_by(|left, right| {
        right
            .2
            .services
            .is_some()
            .cmp(&left.2.services.is_some())
            .then_with(|| right.0.total_cmp(&left.0))
            .then_with(|| left.2.media_id.cmp(&right.2.media_id))
    });

    let mut queues: [Vec<_>; 6] = Default::default();
    for (_, genres, candidate) in scored {
        let queue = match (candidate.media_type.as_str(), candidate.next_episode()) {
            ("movie", _) => 0,
            (_, None) => 1,
            (_, Some(_)) => 2,
        };
        let queue = if candidate.company == Some(Company::NewToFriend) {
            queue + 3
        } else {
            queue
        };
        queues[queue].push((genres, candidate));
    }
    let mut queues = queues.map(Vec::into_iter);
    let mut picks = Vec::new();
    for round in queues.chunks_mut(3) {
        loop {
            let before = picks.len();
            for queue in &mut *round {
                if let Some((genres, candidate)) = queue.next() {
                    let reason = reason(&candidate, &genres, taste, language);
                    picks.push(TonightPick {
                        next_episode: candidate.next_episode(),
                        media_id: candidate.media_id,
                        tmdb_id: candidate.tmdb_id,
                        media_type: candidate.media_type,
                        title: candidate.title,
                        poster_path: candidate.poster_path,
                        release_date: candidate.release_date,
                        runtime_minutes: candidate.runtime_minutes.filter(|minutes| *minutes > 0),
                        vote_average: candidate.vote_average.filter(|vote| *vote > 0.0),
                        added_at: candidate.added_at,
                        reason,
                        services: candidate.services.map_or_else(Vec::new, |Json(list)| list),
                    });
                }
            }
            if picks.len() == before || picks.len() >= MAX_PICKS {
                break;
            }
        }
    }
    picks.truncate(MAX_PICKS);

    let mut genres: Vec<_> = counts.into_values().collect();
    genres.sort_by(|left, right| {
        right
            .count
            .cmp(&left.count)
            .then_with(|| left.name.cmp(&right.name))
    });
    // The chosen one stays, so the control showing it still has it to show.
    let mut position = 0;
    genres.retain(|entry| {
        position += 1;
        position <= MAX_GENRES || Some(entry.key.as_str()) == genre
    });

    TonightResponse {
        picks,
        genres,
        has_services: false,
        friends: Vec::new(),
    }
}

pub async fn load_tonight(
    pool: &PgPool,
    user_id: Uuid,
    filter: TonightFilter<'_>,
) -> Result<TonightResponse, AppError> {
    let (country_code, friends) = tokio::try_join!(
        streaming::country(pool, user_id),
        load_friends(pool, user_id),
    )?;
    let friend = match filter.with {
        Some(name) => Some(
            friends
                .iter()
                .find(|(_, username)| username.eq_ignore_ascii_case(name))
                .ok_or_else(|| {
                    AppError::NotFound("You two do not follow each other".to_string())
                })?,
        ),
        None => None,
    };
    let (mut taste, mut candidates, has_services) = tokio::try_join!(
        load_taste(pool, user_id),
        load_candidates(pool, user_id, &filter, &country_code),
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM user_streaming_services WHERE user_id = $1)"
        )
        .bind(user_id)
        .fetch_one(pool),
    )?;
    if let Some((friend_id, _)) = friend {
        let (their_taste, theirs, known_to_them) = tokio::try_join!(
            load_taste(pool, *friend_id),
            load_candidates(pool, *friend_id, &filter, &country_code),
            load_known(pool, *friend_id),
        )?;
        taste = shared_taste(&taste, &their_taste);
        candidates = for_both(candidates, &theirs, &known_to_them);
    }
    let mut shown = 0;
    let friends = friends
        .iter()
        .filter(|entry| {
            shown += 1;
            // The chosen one stays, for the reason given in `choose`.
            shown <= MAX_FRIENDS || friend == Some(entry)
        })
        .map(|(_, username)| username.clone())
        .collect();
    Ok(TonightResponse {
        has_services,
        friends,
        ..choose(
            candidates,
            &taste,
            filter.genre,
            Language::from_tag(filter.language),
            Utc::now(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use serde_json::json;

    fn now() -> DateTime<Utc> {
        "2026-12-22T19:00:00Z".parse().unwrap()
    }

    fn film(id: u128, genres: Value) -> Candidate {
        Candidate {
            media_id: Uuid::from_u128(id),
            tmdb_id: id as i32,
            media_type: "movie".into(),
            title: format!("Title {id}"),
            poster_path: None,
            release_date: None,
            vote_average: Some(7.0),
            genres: Some(genres),
            original_language: Some("en".into()),
            added_at: now(),
            runtime_minutes: Some(100),
            season_number: None,
            episode_number: None,
            last_watched_at: None,
            services: None,
            company: None,
        }
    }

    fn new_series(id: u128, genres: Value) -> Candidate {
        Candidate {
            media_type: "tv".into(),
            ..film(id, genres)
        }
    }

    fn started(id: u128, watched_days_ago: i64) -> Candidate {
        Candidate {
            season_number: Some(1),
            episode_number: Some(4),
            last_watched_at: Some(now() - Duration::days(watched_days_ago)),
            ..new_series(id, comedy())
        }
    }

    fn comedy() -> Value {
        json!([{"id": 35, "name": "Comedy"}])
    }

    fn drama() -> Value {
        json!([{"id": 18, "name": "Drama"}])
    }

    fn animation() -> Value {
        json!([{"id": 16, "name": "Animation"}, {"id": 35, "name": "Comedy"}])
    }

    fn taste(weights: &[(&str, f64)]) -> HashMap<String, f64> {
        weights
            .iter()
            .map(|(key, weight)| (key.to_string(), *weight))
            .collect()
    }

    fn ids(response: &TonightResponse) -> Vec<i32> {
        response.picks.iter().map(|pick| pick.tmdb_id).collect()
    }

    #[test]
    fn each_round_offers_a_film_a_new_series_and_one_to_go_on_with() {
        let mut candidates: Vec<_> = (1..=4).map(|id| film(id, comedy())).collect();
        candidates.extend((11..=14).map(|id| new_series(id, comedy())));
        candidates.extend((21..=24).map(|id| started(id, 90)));
        let response = choose(candidates, &taste(&[]), None, Language::En, now());

        assert_eq!(response.picks.len(), 12);
        for round in ids(&response).chunks(3) {
            assert!(round[0] < 10 && (11..20).contains(&round[1]) && round[2] > 20);
        }
    }

    #[test]
    fn two_people_are_offered_what_neither_has_to_skip_or_repeat() {
        let at = |id, season, episode| Candidate {
            season_number: Some(season),
            episode_number: Some(episode),
            ..started(id, 1)
        };
        let mine = vec![
            film(1, comedy()),
            film(2, comedy()),
            film(3, comedy()),
            at(4, 1, 4),
            at(5, 1, 4),
            at(6, 1, 4),
            new_series(7, comedy()),
        ];
        // Both have the first film. The second they have seen, the third they
        // have never heard of. Of the series, one is at the same episode, one
        // further on, one unknown to them, and the last already begun.
        let theirs = [film(1, comedy()), at(4, 1, 4), at(5, 2, 1), at(7, 1, 2)];
        let known = [1, 2, 4, 5, 7].map(Uuid::from_u128).into();
        let left: Vec<_> = for_both(mine, &theirs, &known)
            .into_iter()
            .map(|candidate| {
                (
                    candidate.tmdb_id,
                    candidate.company == Some(Company::OnBoth),
                )
            })
            .collect();
        assert_eq!(left, [(1, true), (3, false), (4, true)]);
    }

    #[test]
    fn what_is_on_both_lists_comes_before_what_is_on_one() {
        let with = |candidate, company| Candidate {
            company: Some(company),
            ..candidate
        };
        let mut candidates: Vec<_> = (1..=4)
            .map(|id| with(film(id, comedy()), Company::OnBoth))
            .collect();
        candidates.push(with(new_series(11, comedy()), Company::NewToFriend));
        candidates.push(with(film(12, comedy()), Company::NewToFriend));
        // Even when the other could be started right away.
        candidates[5].services = Some(Json(Vec::new()));
        let response = choose(candidates, &taste(&[]), None, Language::En, now());
        let ids = ids(&response);
        assert!(ids[..4].iter().all(|id| *id < 10), "{ids:?}");
        assert_eq!(ids[4..], [12, 11]);
        assert_eq!(response.picks[0].reason, TonightReason::OnBoth);
        assert_eq!(response.picks[4].reason, TonightReason::NewToFriend);
    }

    #[test]
    fn a_long_history_does_not_outvote_a_short_one() {
        let shared = shared_taste(
            &taste(&[("35", 400.0), ("18", 200.0)]),
            &taste(&[("18", 6.0)]),
        );
        assert_eq!(shared["18"], 1.5);
        assert_eq!(shared["35"], 1.0);
        assert!(shared_taste(&taste(&[]), &taste(&[])).is_empty());
    }

    #[test]
    fn a_kind_that_runs_out_leaves_its_place_to_the_others() {
        let mut candidates: Vec<_> = (1..=5).map(|id| film(id, comedy())).collect();
        candidates.push(started(21, 2));
        let response = choose(candidates, &taste(&[]), None, Language::En, now());

        let ids = ids(&response);
        assert_eq!(ids.len(), 6);
        assert_eq!(ids[1], 21);
    }

    #[test]
    fn a_long_list_is_cut_to_ten_rounds() {
        let candidates = (1..=200).map(|id| film(id, comedy())).collect();
        let response = choose(candidates, &taste(&[]), None, Language::En, now());
        assert_eq!(response.picks.len(), MAX_PICKS);
    }

    #[test]
    fn the_order_holds_all_day_and_changes_the_next() {
        let candidates: Vec<_> = (1..=40).map(|id| film(id, comedy())).collect();
        let on = |now| {
            ids(&choose(
                candidates.clone(),
                &taste(&[]),
                None,
                Language::En,
                now,
            ))
        };
        assert_eq!(on(now()), on(now() + Duration::hours(3)));
        assert_ne!(on(now()), on(now() + Duration::days(1)));
    }

    #[test]
    fn what_the_member_likes_outweighs_the_draw_of_the_day() {
        let taste = taste(&[("35", 40.0)]);
        for day in 0..30 {
            let mut candidates: Vec<_> = (1..=20).map(|id| film(id, drama())).collect();
            candidates.extend((101..=110).map(|id| film(id, comedy())));
            let response = choose(
                candidates,
                &taste,
                None,
                Language::En,
                now() + Duration::days(day),
            );
            assert!(ids(&response)[..3].iter().all(|id| *id > 100));
        }
    }

    #[test]
    fn a_series_watched_this_month_goes_before_a_forgotten_one() {
        let ahead = (0..200)
            .filter(|day| {
                let now = now() + Duration::days(*day);
                let mut recent = started(1, 0);
                recent.last_watched_at = Some(now - Duration::days(3));
                let response = choose(
                    vec![started(2, 400), recent],
                    &taste(&[]),
                    None,
                    Language::En,
                    now,
                );
                ids(&response)[0] == 1
            })
            .count();
        assert!(ahead > 110, "ahead on {ahead} days of 200");
    }

    #[test]
    fn the_reason_is_the_strongest_true_one() {
        let taste = taste(&[("anime", 30.0), ("35", 12.0), ("18", 2.0)]);
        let mut anime = film(1, animation());
        anime.original_language = Some("ja".into());
        let mut acclaimed = film(2, drama());
        acclaimed.vote_average = Some(8.3);
        let of = |candidate: &Candidate, language| {
            reason(candidate, &candidate.genres(), &taste, language)
        };

        assert_eq!(
            of(&anime, Language::Ro),
            TonightReason::Taste {
                genres: vec!["Anime".into(), "Comedie".into()]
            }
        );
        // One finished drama is not a taste for drama.
        assert_eq!(of(&acclaimed, Language::En), TonightReason::WellRated);
        assert_eq!(of(&film(3, drama()), Language::En), TonightReason::OnList);
        assert_eq!(of(&started(4, 5), Language::En), TonightReason::NextEpisode);
    }

    #[test]
    fn the_reason_names_the_narrowest_genres_the_member_likes() {
        let taste = taste(&[
            ("18", 480.0),
            ("28", 380.0),
            ("9648", 210.0),
            ("anime", 100.0),
            ("37", 6.0),
        ]);
        let named = |language: &str, genres: Value| {
            let mut candidate = film(1, genres);
            candidate.original_language = Some(language.into());
            match reason(&candidate, &candidate.genres(), &taste, Language::En) {
                TonightReason::Taste { genres } => genres,
                other => panic!("{other:?}"),
            }
        };

        assert_eq!(
            named(
                "en",
                json!([
                    {"id": 18, "name": "Drama"},
                    {"id": 28, "name": "Action"},
                    {"id": 9648, "name": "Mystery"},
                    // Six against 480 is not a taste for westerns.
                    {"id": 37, "name": "Western"},
                ])
            ),
            ["Mystery", "Action"]
        );
        assert_eq!(
            named(
                "ja",
                json!([
                    {"id": 28, "name": "Action"},
                    {"id": 16, "name": "Animation"},
                ])
            ),
            ["Anime", "Action"]
        );
    }

    #[test]
    fn a_genre_filter_narrows_the_picks_but_not_the_choices() {
        let mut anime = film(1, animation());
        anime.original_language = Some("ja".into());
        let candidates = vec![anime, film(2, animation()), film(3, drama())];
        let with = |genre| choose(candidates.clone(), &taste(&[]), genre, Language::Ro, now());

        assert_eq!(ids(&with(Some("anime"))), [1]);
        // Animation proper: the anime has its own choice.
        assert_eq!(ids(&with(Some("16"))), [2]);
        assert_eq!(ids(&with(Some("27"))), [] as [i32; 0]);
        for genre in [None, Some("anime")] {
            let genres: Vec<_> = with(genre)
                .genres
                .into_iter()
                .map(|genre| (genre.name, genre.count))
                .collect();
            assert_eq!(
                genres,
                [
                    ("Comedie".to_string(), 2),
                    ("Animație".to_string(), 1),
                    ("Anime".to_string(), 1),
                    ("Dramă".to_string(), 1),
                ]
            );
        }
    }

    #[test]
    fn an_empty_list_has_no_picks() {
        let response = choose(Vec::new(), &taste(&[]), None, Language::En, now());
        assert!(response.picks.is_empty() && response.genres.is_empty());
    }
}
