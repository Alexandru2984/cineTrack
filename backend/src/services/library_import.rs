//! Finds on TMDB what `import_files` read, and adds it to a member's library.
//!
//! Adds, never replaces: a title they already keep here holds on to its status,
//! its rating and its review, and a watch that is already in the history is not
//! written twice. That is what makes it safe to send the same file again, or
//! two services one after the other.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::Duration;

use chrono::{DateTime, NaiveDate, Utc};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::Value;
use sqlx::{FromRow, PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::dto::import::ImportTotals;
use crate::dto::media::TmdbSearchResult;
use crate::errors::AppError;
use crate::models::Media;
use crate::services::import_files::{ImportedTitle, Library, Lookup};
use crate::services::tmdb::TmdbService;
use crate::services::{badges, importer, quota, seen};

/// Of the slots TMDB requests share, how many one import may hold.
const LOOKUPS_AT_ONCE: usize = 4;
const PROGRESS_EVERY: usize = 25;
/// What the mobile app accepts in the list of those not found.
const MAX_NAME_CHARS: usize = 200;
/// The list of anime ids is under six megabytes.
const MAX_ANIME_IDS_BYTES: usize = 32 * 1024 * 1024;

/// What is to be written for one title.
#[derive(Debug, Default)]
struct Entry {
    is_series: bool,
    status: &'static str,
    rating: Option<i16>,
    review: Option<String>,
    is_favorite: bool,
    added_on: Option<NaiveDate>,
    watched_on: BTreeSet<NaiveDate>,
    /// For a series the export knows by its episodes.
    episodes: Vec<(Uuid, Option<NaiveDate>)>,
}

pub async fn run_import(
    pool: PgPool,
    tmdb: TmdbService,
    anime_ids_url: String,
    job_id: Uuid,
    user_id: Uuid,
    library: Library,
) {
    importer::start_job(&pool, job_id).await;
    let result = import(&pool, &tmdb, &anime_ids_url, job_id, user_id, library).await;
    importer::finish_job(&pool, job_id, result).await;
}

async fn import(
    pool: &PgPool,
    tmdb: &TmdbService,
    anime_ids_url: &str,
    job_id: Uuid,
    user_id: Uuid,
    library: Library,
) -> anyhow::Result<ImportTotals> {
    let mut totals = ImportTotals {
        skipped: library.skipped,
        ..Default::default()
    };
    let (anime, titles): (Vec<_>, Vec<_>) = library
        .titles
        .into_iter()
        .partition(|title| matches!(title.lookup, Lookup::MyAnimeList(_)));

    let mut entries: HashMap<Uuid, Entry> = HashMap::new();
    let mut errors = 0;
    let mut looked_up = 0;
    let mut note = |name: String, found: anyhow::Result<Option<(Uuid, Entry)>>| {
        let name: String = name.chars().take(MAX_NAME_CHARS).collect();
        match found {
            Ok(Some((media_id, entry))) => {
                if entry.is_series {
                    totals.shows += 1;
                } else {
                    totals.movies += 1;
                }
                add_entry(&mut entries, media_id, entry);
            }
            Ok(None) => totals.unresolved.push(name),
            Err(error) => {
                log::warn!("Import job {job_id}: a title could not be looked up: {error}");
                errors += 1;
                totals.unresolved.push(name);
            }
        }
        looked_up += 1;
        (looked_up % PROGRESS_EVERY == 0).then(|| totals.clone())
    };

    let mut found = futures_util::stream::iter(titles)
        .map(|title| async move { (title.title.clone(), find_title(pool, tmdb, title).await) })
        .buffered(LOOKUPS_AT_ONCE);
    while let Some((name, result)) = found.next().await {
        if let Some(progress) = note(name, result) {
            importer::report_progress(pool, job_id, &progress).await;
        }
    }
    drop(found);

    if !anime.is_empty() {
        let (series, films, unknown) = match_anime(anime_ids_url, anime).await?;
        for title in unknown {
            note(title, Ok(None));
        }
        let mut found = futures_util::stream::iter(films)
            .map(|(tmdb_id, title)| async move {
                (
                    title.title.clone(),
                    anime_film(pool, tmdb, tmdb_id, title).await,
                )
            })
            .buffered(LOOKUPS_AT_ONCE);
        while let Some((name, result)) = found.next().await {
            if let Some(progress) = note(name, result) {
                importer::report_progress(pool, job_id, &progress).await;
            }
        }
        // One after another: each can be thirty seasons to fetch.
        for (tmdb_id, parts) in series {
            let name = parts[0].title.clone();
            let result = anime_series(pool, tmdb, tmdb_id, parts).await;
            if let Some(progress) = note(name, result) {
                importer::report_progress(pool, job_id, &progress).await;
            }
        }
    }
    // Every one of them refused is TMDB being down, not a library of titles
    // nobody has heard of.
    anyhow::ensure!(
        !entries.is_empty() || errors == 0,
        "none of the titles could be looked up"
    );
    totals.watchlist = count(&entries, |entry| entry.status == "plan_to_watch");
    totals.ratings = count(&entries, |entry| entry.rating.is_some());
    totals.episodes_linked = entries
        .values()
        .map(|entry| entry.episodes.len() as i64)
        .sum();

    let to_fill_in = write(pool, user_id, &entries).await?;
    for media_id in to_fill_in {
        // What fails here is finished by the hourly job.
        if let Err(error) = seen::fill_in(pool, tmdb, user_id, media_id).await {
            log::warn!("seen series could not be filled in media_id={media_id}: {error}");
        }
    }
    badges::recompute_quietly(pool, user_id, None).await;
    Ok(totals)
}

fn count(entries: &HashMap<Uuid, Entry>, which: impl Fn(&Entry) -> bool) -> i64 {
    entries.values().filter(|entry| which(entry)).count() as i64
}

/// Two names in an export can be one title on TMDB.
fn add_entry(entries: &mut HashMap<Uuid, Entry>, media_id: Uuid, entry: Entry) {
    let Some(known) = entries.get_mut(&media_id) else {
        entries.insert(media_id, entry);
        return;
    };
    if known.status == "plan_to_watch" {
        known.status = entry.status;
    }
    known.rating = known.rating.or(entry.rating);
    known.review = known.review.take().or(entry.review);
    known.is_favorite |= entry.is_favorite;
    known.watched_on.extend(entry.watched_on);
    known.episodes.extend(entry.episodes);
}

fn entry_of(title: ImportedTitle, media: &Media) -> Entry {
    Entry {
        is_series: media.media_type == "tv",
        status: title.status,
        rating: title.rating,
        review: title.review,
        is_favorite: title.is_favorite,
        added_on: title.added_on,
        watched_on: title.watched_on,
        episodes: Vec::new(),
    }
}

async fn find_title(
    pool: &PgPool,
    tmdb: &TmdbService,
    title: ImportedTitle,
) -> anyhow::Result<Option<(Uuid, Entry)>> {
    let by_id = match &title.lookup {
        Lookup::Imdb(id) => {
            let found = tmdb.find_by_external_id(id, "imdb_id").await?;
            let film = found.movie_results.first().map(|film| (film.id, "movie"));
            film.or(found.tv_results.first().map(|series| (series.id, "tv")))
        }
        _ => None,
    };
    let found = match by_id {
        Some(found) => Some(found),
        None => find_by_name(tmdb, &title.title, title.year).await?,
    };
    let Some((tmdb_id, media_type)) = found else {
        return Ok(None);
    };
    let media = tmdb.get_or_cache_media(pool, tmdb_id, media_type).await?;
    Ok(Some((media.id, entry_of(title, &media))))
}

/// A film first: Letterboxd is a film site with a few miniseries in it.
async fn find_by_name(
    tmdb: &TmdbService,
    title: &str,
    year: Option<i32>,
) -> Result<Option<(i32, &'static str)>, AppError> {
    if title.is_empty() {
        return Ok(None);
    }
    for (media_type, asked_year) in [("movie", year), ("movie", None), ("tv", year)] {
        if media_type == "movie" && year.is_none() && asked_year.is_none() {
            // The same question twice.
            continue;
        }
        let results = tmdb.search_by_year(title, media_type, asked_year).await?;
        if let Some(id) = pick(&results.results, title, year) {
            return Ok(Some((id, media_type)));
        }
    }
    if year.is_none() {
        let results = tmdb.search_by_year(title, "movie", None).await?;
        return Ok(pick(&results.results, title, None).map(|id| (id, "movie")));
    }
    Ok(None)
}

fn letters(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// The result that is the title asked for, or none of them. A wrong film in
/// somebody's history is worse than a name in the list of those not found.
fn pick(results: &[TmdbSearchResult], title: &str, year: Option<i32>) -> Option<i32> {
    let wanted = letters(title);
    let named = |result: &TmdbSearchResult| {
        [
            &result.title,
            &result.name,
            &result.original_title,
            &result.original_name,
        ]
        .into_iter()
        .flatten()
        .any(|name| letters(name) == wanted)
    };
    // How many years apart. A film is often a year older at its festival.
    let apart = |result: &TmdbSearchResult| {
        let released = result
            .release_date
            .as_deref()
            .or(result.first_air_date.as_deref())
            .and_then(|date| date.get(..4)?.parse::<i32>().ok());
        match (year, released) {
            (Some(year), Some(released)) => Some((year - released).abs()),
            (None, _) => Some(0),
            _ => None,
        }
    };
    results
        .iter()
        .find(|result| named(result) && apart(result) == Some(0))
        .or_else(|| {
            results
                .iter()
                .find(|result| named(result) && apart(result) == Some(1))
        })
        // Under another name, but TMDB's first answer and from that very year.
        .or_else(|| {
            results
                .first()
                .filter(|result| year.is_some() && apart(result) == Some(0))
        })
        .map(|result| result.id)
}

/// One line of the community list that says which TMDB title, and which of its
/// seasons, a MyAnimeList id is.
#[derive(Deserialize)]
struct AnimeIds {
    mal_id: Option<u32>,
    // Loosely typed: one odd line must not make the other forty thousand
    // unreadable.
    themoviedb_id: Option<Value>,
    season: Option<Value>,
    episode_offset: Option<Value>,
}

#[derive(Debug, PartialEq, Eq)]
enum AnimePlace {
    Film(i32),
    /// No season: the anime is numbered from its first episode to its last.
    Series {
        tmdb_id: i32,
        season: Option<i64>,
        offset: usize,
    },
}

impl AnimeIds {
    fn place(&self) -> Option<AnimePlace> {
        let ids = self.themoviedb_id.as_ref()?;
        if let Some(tmdb_id) = ids["tv"].as_i64() {
            return Some(AnimePlace::Series {
                tmdb_id: i32::try_from(tmdb_id).ok()?,
                season: self
                    .season
                    .as_ref()
                    .and_then(|season| season["tmdb"].as_i64()),
                offset: self
                    .episode_offset
                    .as_ref()
                    .and_then(|offset| offset["tmdb"].as_u64())
                    .and_then(|offset| usize::try_from(offset).ok())
                    .unwrap_or(0),
            });
        }
        let film = ids["movie"].as_array()?.first()?.as_i64()?;
        Some(AnimePlace::Film(i32::try_from(film).ok()?))
    }
}

struct AnimePart {
    title: String,
    status: &'static str,
    rating: Option<i16>,
    season: Option<i64>,
    offset: usize,
    watched: usize,
    started_on: Option<NaiveDate>,
    finished_on: Option<NaiveDate>,
}

type AnimeMatches = (
    Vec<(i32, Vec<AnimePart>)>,
    Vec<(i32, ImportedTitle)>,
    Vec<String>,
);

/// Without the list there is nothing to go by: MyAnimeList has each season
/// under its own name, in Japanese, and a search for one finds another.
async fn match_anime(url: &str, titles: Vec<ImportedTitle>) -> anyhow::Result<AnimeMatches> {
    let wanted: HashSet<u32> = titles
        .iter()
        .filter_map(|title| match title.lookup {
            Lookup::MyAnimeList(id) => Some(id),
            _ => None,
        })
        .collect();
    let mut places: HashMap<u32, AnimePlace> = fetch_anime_ids(url)
        .await?
        .into_iter()
        .filter_map(|ids| {
            let id = ids.mal_id.filter(|id| wanted.contains(id))?;
            Some((id, ids.place()?))
        })
        .collect();

    let mut series: Vec<(i32, Vec<AnimePart>)> = Vec::new();
    let mut films = Vec::new();
    let mut unknown = Vec::new();
    for title in titles {
        let Lookup::MyAnimeList(id) = title.lookup else {
            continue;
        };
        match (places.remove(&id), &title.episodes) {
            (Some(AnimePlace::Film(tmdb_id)), _) => films.push((tmdb_id, title)),
            (
                Some(AnimePlace::Series {
                    tmdb_id,
                    season,
                    offset,
                }),
                Some(episodes),
            ) => {
                let part = AnimePart {
                    status: title.status,
                    rating: title.rating,
                    season,
                    offset,
                    watched: usize::try_from(episodes.watched).unwrap_or(0),
                    started_on: episodes.started_on,
                    finished_on: episodes.finished_on,
                    title: title.title,
                };
                match series.iter_mut().find(|(id, _)| *id == tmdb_id) {
                    Some((_, parts)) => parts.push(part),
                    None => series.push((tmdb_id, vec![part])),
                }
            }
            _ => unknown.push(title.title),
        }
    }
    Ok((series, films, unknown))
}

async fn fetch_anime_ids(url: &str) -> anyhow::Result<Vec<AnimeIds>> {
    let response = reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .connect_timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("cinetrack/0.1")
        .build()?
        .get(url)
        .send()
        .await?
        .error_for_status()?;
    let mut body = Vec::new();
    let mut chunks = response.bytes_stream();
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk?;
        anyhow::ensure!(
            body.len() + chunk.len() <= MAX_ANIME_IDS_BYTES,
            "the list of anime ids is too large"
        );
        body.extend_from_slice(&chunk);
    }
    Ok(serde_json::from_slice(&body)?)
}

async fn anime_film(
    pool: &PgPool,
    tmdb: &TmdbService,
    tmdb_id: i32,
    title: ImportedTitle,
) -> anyhow::Result<Option<(Uuid, Entry)>> {
    let media = tmdb.get_or_cache_media(pool, tmdb_id, "movie").await?;
    let finished = title.episodes.as_ref().and_then(|part| part.finished_on);
    let mut entry = entry_of(title, &media);
    if entry.status == "completed" {
        entry.watched_on.extend(finished);
    }
    Ok(Some((media.id, entry)))
}

#[derive(FromRow)]
struct EpisodeRow {
    id: Uuid,
    season_number: i32,
    has_aired: bool,
}

async fn anime_series(
    pool: &PgPool,
    tmdb: &TmdbService,
    tmdb_id: i32,
    parts: Vec<AnimePart>,
) -> anyhow::Result<Option<(Uuid, Entry)>> {
    let media = tmdb.get_or_cache_media(pool, tmdb_id, "tv").await?;
    if parts.iter().any(|part| part.watched > 0) {
        seen::fetch_missing_seasons(pool, tmdb, &media).await?;
    }
    if parts
        .iter()
        .any(|part| part.season == Some(0) && part.watched > 0)
    {
        match tmdb.cache_season_episodes(pool, &media, 0).await {
            Ok(_) | Err(AppError::NotFound(_)) => {}
            Err(error) => return Err(error.into()),
        }
    }
    let episodes = sqlx::query_as::<_, EpisodeRow>(
        r#"SELECT episodes.id, seasons.season_number,
            episode_has_aired(episodes.air_date, media.origin_country, media.streaming_only)
                AS has_aired
        FROM episodes
        JOIN seasons ON seasons.id = episodes.season_id
        JOIN media ON media.id = seasons.media_id
        WHERE seasons.media_id = $1
        ORDER BY seasons.season_number, episodes.episode_number"#,
    )
    .bind(media.id)
    .fetch_all(pool)
    .await?;
    Ok(series_entry(&episodes, parts).map(|entry| (media.id, entry)))
}

/// Puts the seasons MyAnimeList keeps apart back into one series. None when
/// there is only a special of it, which says nothing about the series.
fn series_entry(episodes: &[EpisodeRow], parts: Vec<AnimePart>) -> Option<Entry> {
    if parts.iter().all(|part| part.season == Some(0)) {
        return None;
    }
    let mut watched: HashMap<Uuid, Option<NaiveDate>> = HashMap::new();
    for part in &parts {
        // By position, not by number: some series count their episodes on from
        // one season to the next.
        let of_part: Vec<Uuid> = episodes
            .iter()
            .filter(|episode| match part.season {
                Some(season) => i64::from(episode.season_number) == season,
                None => episode.season_number > 0,
            })
            .map(|episode| episode.id)
            .skip(part.offset)
            .take(part.watched)
            .collect();
        // The two days it knows: when they began it, and when they finished.
        for (index, id) in of_part.iter().enumerate() {
            let day = if index + 1 == of_part.len() && part.status == "completed" {
                part.finished_on
            } else if index == 0 {
                part.started_on
            } else {
                None
            };
            let known = watched.entry(*id).or_default();
            *known = known.or(day);
        }
    }
    let wanted = parts.iter().map(|part| part.watched).sum::<usize>();
    if wanted > 0 && watched.is_empty() {
        return None;
    }

    let has = |status: &str| parts.iter().any(|part| part.status == status);
    let mut aired = episodes
        .iter()
        .filter(|episode| episode.season_number > 0 && episode.has_aired)
        .peekable();
    let status = if aired.peek().is_some() && aired.all(|episode| watched.contains_key(&episode.id))
    {
        "completed"
    } else if has("watching") {
        "watching"
    } else if has("on_hold") {
        "on_hold"
    } else if has("dropped") {
        "dropped"
    } else if !watched.is_empty() {
        // Finished as many seasons as they saw, and there are more.
        "watching"
    } else {
        "plan_to_watch"
    };
    let ratings: Vec<i32> = parts
        .iter()
        .filter_map(|part| part.rating.map(i32::from))
        .collect();
    let total = ratings.iter().sum::<i32>() as f32;
    Some(Entry {
        is_series: true,
        status,
        rating: (!ratings.is_empty()).then(|| (total / ratings.len() as f32).round() as i16),
        episodes: watched.into_iter().collect(),
        ..Default::default()
    })
}

/// Noon, so that the day stays the same day on both sides of Greenwich.
fn moment(day: NaiveDate) -> DateTime<Utc> {
    day.and_hms_opt(12, 0, 0)
        .map_or_else(Utc::now, |noon| noon.and_utc())
        .min(Utc::now())
}

#[derive(FromRow)]
struct Kept {
    media_id: Uuid,
    status: String,
    rating: Option<i16>,
    review: Option<String>,
    is_favorite: bool,
    started_at: Option<NaiveDate>,
    completed_at: Option<NaiveDate>,
    has_history: bool,
}

/// Returns the series said to have been seen, whose episodes are still to be
/// filled in.
async fn write(
    pool: &PgPool,
    user_id: Uuid,
    entries: &HashMap<Uuid, Entry>,
) -> anyhow::Result<Vec<Uuid>> {
    let mut tx = pool.begin().await?;
    let tracking_count = quota::lock_and_count_tracking(&mut tx, user_id).await?;
    let history_count = quota::lock_and_count_history(&mut tx, user_id).await?;
    let media_ids: Vec<Uuid> = entries.keys().copied().collect();
    let kept: HashMap<Uuid, Kept> = sqlx::query_as::<_, Kept>(
        r#"SELECT tracked.media_id, tracked.status, tracked.rating, tracked.review,
            tracked.is_favorite, tracked.started_at, tracked.completed_at,
            EXISTS (
                SELECT 1 FROM watch_history history
                WHERE history.user_id = tracked.user_id AND history.media_id = tracked.media_id
            ) AS has_history
        FROM user_media tracked
        WHERE tracked.user_id = $1 AND tracked.media_id = ANY($2)"#,
    )
    .bind(user_id)
    .bind(&media_ids)
    .fetch_all(&mut *tx)
    .await?
    .into_iter()
    .map(|row| (row.media_id, row))
    .collect();
    quota::ensure_tracking_capacity(tracking_count, (entries.len() - kept.len()) as i64)?;

    write_entries(&mut tx, user_id, entries, &kept).await?;

    let mut watches: Vec<(Uuid, Option<Uuid>, Option<NaiveDate>)> = Vec::new();
    let mut to_fill_in = Vec::new();
    for (media_id, entry) in entries {
        let before = kept.get(media_id);
        for (episode_id, day) in &entry.episodes {
            watches.push((*media_id, Some(*episode_id), *day));
        }
        if entry.status != "completed" || !entry.episodes.is_empty() {
            continue;
        }
        if entry.is_series {
            // Seen, by somebody who may be half way through it here. What is
            // here is closer to the truth.
            if before.is_none_or(|kept| {
                !kept.has_history && final_status(entry, Some(kept)) == "completed"
            }) {
                watches.push((*media_id, None, None));
                to_fill_in.push(*media_id);
            }
        } else if entry.watched_on.is_empty() {
            watches.push((*media_id, None, None));
        } else {
            watches.extend(
                entry
                    .watched_on
                    .iter()
                    .map(|day| (*media_id, None, Some(*day))),
            );
        }
    }
    let written = write_watches(&mut tx, user_id, &watches).await?;
    quota::ensure_history_capacity(history_count, written)?;
    tx.commit().await?;
    Ok(to_fill_in)
}

/// The library knows better than the file, except about a title it only holds
/// a place for, and a film there is no half way through.
fn final_status<'a>(entry: &'a Entry, kept: Option<&'a Kept>) -> &'a str {
    match kept {
        Some(kept)
            if kept.status != "plan_to_watch"
                && (entry.is_series || entry.status != "completed") =>
        {
            &kept.status
        }
        _ => entry.status,
    }
}

async fn write_entries(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
    entries: &HashMap<Uuid, Entry>,
    kept: &HashMap<Uuid, Kept>,
) -> anyhow::Result<()> {
    let rows: Vec<_> = entries.iter().collect();
    for chunk in rows.chunks(500) {
        let mut query = sqlx::QueryBuilder::new(
            "INSERT INTO user_media (user_id, media_id, status, rating, review, is_favorite, \
             started_at, completed_at, created_at, updated_at) ",
        );
        query.push_values(chunk, |mut row, (media_id, entry)| {
            let before = kept.get(*media_id);
            let status = final_status(entry, before);
            let days = || {
                let of_episodes = entry.episodes.iter().filter_map(|(_, day)| *day);
                entry.watched_on.iter().copied().chain(of_episodes)
            };
            let completed_at = (status == "completed")
                .then(|| before.and_then(|kept| kept.completed_at).or(days().max()))
                .flatten();
            let started_at = before
                .and_then(|kept| kept.started_at)
                .or(days().min())
                .map(|day| completed_at.map_or(day, |completed| day.min(completed)));
            let added_at = entry.added_on.map_or_else(Utc::now, moment);
            row.push_bind(user_id)
                .push_bind(**media_id)
                .push_bind(status.to_string())
                .push_bind(before.and_then(|kept| kept.rating).or(entry.rating))
                .push_bind(
                    before
                        .and_then(|kept| kept.review.clone())
                        .or_else(|| entry.review.clone()),
                )
                .push_bind(entry.is_favorite || before.is_some_and(|kept| kept.is_favorite))
                .push_bind(started_at)
                .push_bind(completed_at)
                .push_bind(added_at)
                .push_bind(added_at);
        });
        query.push(
            " ON CONFLICT (user_id, media_id) DO UPDATE SET status = EXCLUDED.status, \
              rating = EXCLUDED.rating, review = EXCLUDED.review, \
              is_favorite = EXCLUDED.is_favorite, started_at = EXCLUDED.started_at, \
              completed_at = EXCLUDED.completed_at, updated_at = NOW()",
        );
        query.build().execute(&mut **tx).await?;
    }
    Ok(())
}

async fn write_watches(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
    watches: &[(Uuid, Option<Uuid>, Option<NaiveDate>)],
) -> anyhow::Result<i64> {
    let media_ids: Vec<Uuid> = watches.iter().map(|(media_id, _, _)| *media_id).collect();
    let episode_ids: Vec<Option<Uuid>> = watches.iter().map(|(_, id, _)| *id).collect();
    let moments: Vec<Option<DateTime<Utc>>> =
        watches.iter().map(|(_, _, day)| day.map(moment)).collect();
    let written = sqlx::query(
        r#"INSERT INTO watch_history (user_id, media_id, episode_id, watched_at, date_known)
        SELECT $1, new.media_id, new.episode_id, COALESCE(new.at, NOW()), new.at IS NOT NULL
        FROM UNNEST($2::uuid[], $3::uuid[], $4::timestamptz[]) AS new (media_id, episode_id, at)
        WHERE NOT EXISTS (
            SELECT 1 FROM watch_history held
            WHERE held.user_id = $1
              AND held.media_id = new.media_id
              AND held.episode_id IS NOT DISTINCT FROM new.episode_id
              -- Without a day there is nothing to add to any watch. With one, a
              -- film can be a second viewing; the same evening is not, even when
              -- one service has it a day later than the other.
              AND (
                  new.at IS NULL
                  OR (held.date_known AND (
                      new.episode_id IS NOT NULL
                      OR held.watched_at BETWEEN new.at - INTERVAL '36 hours'
                                             AND new.at + INTERVAL '36 hours'
                  ))
              )
        )"#,
    )
    .bind(user_id)
    .bind(&media_ids)
    .bind(&episode_ids)
    .bind(&moments)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    // "Seen at some point" is answered once the day is known.
    let answered = sqlx::query(
        r#"DELETE FROM watch_history undated
        WHERE undated.user_id = $1
          AND undated.media_id = ANY($2)
          AND NOT undated.date_known
          AND EXISTS (
              SELECT 1 FROM watch_history dated
              WHERE dated.user_id = $1
                AND dated.media_id = undated.media_id
                AND dated.episode_id IS NOT DISTINCT FROM undated.episode_id
                AND dated.date_known
          )"#,
    )
    .bind(user_id)
    .bind(&media_ids)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    Ok(written as i64 - answered as i64)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn result(id: i32, title: &str, date: &str) -> TmdbSearchResult {
        serde_json::from_value(json!({"id": id, "title": title, "release_date": date})).unwrap()
    }

    #[test]
    fn the_right_film_is_picked_or_none() {
        let results = [
            result(1, "Tank Girl", "1995-03-31"),
            result(2, "Tank", "1984-03-16"),
            result(3, "Tank", "2018-01-01"),
        ];
        assert_eq!(pick(&results, "Tank", Some(1984)), Some(2));
        assert_eq!(
            pick(&results, "TANK!", Some(2017)),
            Some(3),
            "a festival year"
        );
        assert_eq!(pick(&results, "Tank", Some(1950)), None);
        assert_eq!(pick(&results, "Tank", None), Some(2));
        // Another name, the same year, and first.
        assert_eq!(pick(&results, "Panzer", Some(1995)), Some(1));
        assert_eq!(pick(&results, "Panzer", Some(1984)), None);
        assert_eq!(pick(&results, "Panzer", None), None);
        assert_eq!(pick(&[], "Tank", Some(1984)), None);
    }

    #[test]
    fn a_line_of_the_anime_list_says_where_the_episodes_are() {
        let place = |line: Value| serde_json::from_value::<AnimeIds>(line).unwrap().place();
        assert_eq!(
            place(json!({"mal_id": 38524, "themoviedb_id": {"tv": 1429},
                "season": {"tvdb": 3, "tmdb": 3}, "episode_offset": {"tvdb": 12, "tmdb": 12}})),
            Some(AnimePlace::Series {
                tmdb_id: 1429,
                season: Some(3),
                offset: 12
            })
        );
        assert_eq!(
            place(json!({"mal_id": 21, "themoviedb_id": {"tv": 37854}})),
            Some(AnimePlace::Series {
                tmdb_id: 37854,
                season: None,
                offset: 0
            })
        );
        assert_eq!(
            place(json!({"mal_id": 199, "themoviedb_id": {"movie": [129]}})),
            Some(AnimePlace::Film(129))
        );
        assert_eq!(place(json!({"mal_id": 5})), None);
        assert_eq!(place(json!({"mal_id": 5, "themoviedb_id": "odd"})), None);
    }

    /// Two seasons of three, numbered on, a special, and one still to air.
    fn episodes() -> Vec<EpisodeRow> {
        [
            (0, true),
            (1, true),
            (1, true),
            (1, true),
            (2, true),
            (2, true),
            (2, false),
        ]
        .into_iter()
        .map(|(season_number, has_aired)| EpisodeRow {
            id: Uuid::new_v4(),
            season_number,
            has_aired,
        })
        .collect()
    }

    fn part(status: &'static str, season: Option<i64>, watched: usize) -> AnimePart {
        AnimePart {
            title: "Anime".to_string(),
            status,
            rating: None,
            season,
            offset: 0,
            watched,
            started_on: None,
            finished_on: None,
        }
    }

    #[test]
    fn the_seasons_of_an_anime_become_one_series() {
        let episodes = episodes();
        let day = |day| NaiveDate::from_ymd_opt(2020, 1, day);
        let first = AnimePart {
            rating: Some(8),
            started_on: day(1),
            finished_on: day(3),
            ..part("completed", Some(1), 3)
        };
        let second = AnimePart {
            rating: Some(9),
            ..part("completed", Some(2), 2)
        };
        let entry = series_entry(&episodes, vec![first, second]).unwrap();
        assert_eq!(entry.status, "completed", "all that has aired");
        assert_eq!(entry.rating, Some(9));
        let days: HashMap<_, _> = entry.episodes.iter().copied().collect();
        assert_eq!(days.len(), 5);
        assert_eq!(days[&episodes[1].id], day(1));
        assert_eq!(days[&episodes[2].id], None, "nobody wrote down that one");
        assert_eq!(days[&episodes[3].id], day(3));
    }

    #[test]
    fn an_anime_is_as_far_along_as_its_seasons() {
        let episodes = episodes();
        let status = |parts| series_entry(&episodes, parts).map(|entry| entry.status);
        assert_eq!(
            status(vec![part("completed", Some(1), 3)]),
            Some("watching")
        );
        assert_eq!(
            status(vec![
                part("completed", Some(1), 3),
                part("on_hold", Some(2), 1)
            ]),
            Some("on_hold")
        );
        assert_eq!(status(vec![part("dropped", Some(1), 1)]), Some("dropped"));
        assert_eq!(
            status(vec![part("plan_to_watch", Some(1), 0)]),
            Some("plan_to_watch")
        );
        // Numbered from the first episode to the last.
        assert_eq!(status(vec![part("completed", None, 5)]), Some("completed"));
        // A second half: it starts where the first one stopped.
        let half = AnimePart {
            offset: 1,
            ..part("watching", Some(2), 1)
        };
        let entry = series_entry(&episodes, vec![half]).unwrap();
        assert_eq!(entry.episodes[0].0, episodes[5].id);
        // A special alone is not the series, nor is a season TMDB does not have.
        assert_eq!(status(vec![part("completed", Some(0), 1)]), None);
        assert_eq!(status(vec![part("completed", Some(7), 3)]), None);
    }
}
