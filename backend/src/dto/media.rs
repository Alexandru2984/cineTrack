use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use crate::dto::tracking::validate_genre_filter;

fn validate_media_type(media_type: &str) -> Result<(), validator::ValidationError> {
    if matches!(media_type, "movie" | "tv") {
        Ok(())
    } else {
        let mut error = validator::ValidationError::new("invalid_media_type");
        error.message = Some("Media type must be movie or tv".into());
        Err(error)
    }
}

pub(crate) fn validate_language(language: &str) -> Result<(), validator::ValidationError> {
    let bytes = language.as_bytes();
    let valid = (bytes.len() == 2 && bytes.iter().all(u8::is_ascii_alphabetic))
        || (bytes.len() == 5
            && bytes[2] == b'-'
            && bytes[..2].iter().all(u8::is_ascii_alphabetic)
            && bytes[3..].iter().all(u8::is_ascii_alphabetic));
    if valid {
        Ok(())
    } else {
        let mut error = validator::ValidationError::new("invalid_language");
        error.message = Some("Language must use an ISO code such as ro or ro-RO".into());
        Err(error)
    }
}

fn validate_search_query(query: &str) -> Result<(), validator::ValidationError> {
    if query
        .chars()
        .filter(|character| !character.is_whitespace())
        .count()
        >= 2
    {
        return Ok(());
    }

    let mut error = validator::ValidationError::new("invalid_search_query");
    error.message = Some("Search query must contain at least 2 characters".into());
    Err(error)
}

#[derive(Debug, Deserialize, Validate)]
pub struct SearchQuery {
    #[validate(
        length(min = 2, max = 200, message = "Search query must be 2-200 characters"),
        custom(function = "validate_search_query")
    )]
    pub q: String,
    #[serde(rename = "type")]
    #[validate(custom(function = "validate_media_type"))]
    pub media_type: Option<String>,
    #[validate(range(min = 1, max = 500, message = "Page must be between 1 and 500"))]
    pub page: Option<u32>,
    #[validate(custom(function = "validate_language"))]
    pub language: Option<String>,
}

#[derive(Debug, Deserialize, Validate)]
pub struct MediaDetailQuery {
    #[serde(rename = "type")]
    #[validate(custom(function = "validate_media_type"))]
    pub media_type: Option<String>,
    #[validate(custom(function = "validate_language"))]
    pub language: Option<String>,
}

#[derive(Debug, Deserialize, Validate)]
pub struct DiscoveryQuery {
    #[validate(custom(function = "validate_language"))]
    pub language: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct DiscoveryResponse {
    pub recommendations: Vec<TmdbSearchResult>,
    pub personalized: bool,
    pub recommendation_basis: Vec<String>,
    pub popular_movies: Vec<TmdbSearchResult>,
    pub popular_shows: Vec<TmdbSearchResult>,
    /// TMDB's collaborative "because you watched <seed>" row, seeded from the
    /// viewer's strongest library signal. `None` when there is no seed yet or
    /// the upstream call is unavailable (this section is best-effort and never
    /// fails the rest of discovery).
    pub because_you_watched: Option<BecauseYouWatched>,
}

#[derive(Debug, Deserialize, Validate)]
pub struct TonightQuery {
    #[validate(custom(function = "validate_media_type"))]
    pub media_type: Option<String>,
    #[validate(custom(function = "validate_genre_filter"))]
    pub genre: Option<String>,
    #[validate(custom(function = "validate_language"))]
    pub language: Option<String>,
    /// The username of a friend, to look for something for both.
    #[validate(length(min = 1, max = 50))]
    pub with: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct TonightResponse {
    /// Best first, a round of three at a time.
    pub picks: Vec<TonightPick>,
    /// What the list can be narrowed to, whatever it is narrowed to now.
    pub genres: Vec<TonightGenre>,
    /// Whether the member said which services they have.
    pub has_services: bool,
    /// Whom `with` can name: those the member follows and is followed by.
    pub friends: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct TonightPick {
    pub media_id: Uuid,
    pub tmdb_id: i32,
    pub media_type: String,
    pub title: String,
    pub poster_path: Option<String>,
    pub release_date: Option<NaiveDate>,
    /// The film, or the one episode there is to watch.
    pub runtime_minutes: Option<i32>,
    pub vote_average: Option<f64>,
    pub added_at: DateTime<Utc>,
    pub next_episode: Option<TonightNextEpisode>,
    pub reason: TonightReason,
    /// Those of the member's own services it can be started on now.
    pub services: Vec<WatchProviderEntry>,
}

#[derive(Debug, Serialize)]
pub struct TonightNextEpisode {
    pub season_number: i32,
    pub episode_number: i32,
    pub last_watched_at: DateTime<Utc>,
}

/// Why a title was suggested, for the client to put into words.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TonightReason {
    NextEpisode,
    Taste {
        genres: Vec<String>,
    },
    WellRated,
    OnList,
    /// On the friend's list too, and as far along if it is a series.
    OnBoth,
    /// On the member's list, and not in the friend's library.
    NewToFriend,
}

#[derive(Debug, Serialize)]
pub struct TonightGenre {
    /// `anime` or a TMDB genre id: what the `genre` filter takes.
    pub key: String,
    pub name: String,
    pub count: i64,
}

/// One "Because you watched <seed_title>" row: TMDB recommendations for a seed
/// title from the viewer's library, already filtered of titles they track.
#[derive(Debug, Serialize)]
pub struct BecauseYouWatched {
    pub seed_tmdb_id: i32,
    pub seed_media_type: String,
    pub seed_title: String,
    pub results: Vec<TmdbSearchResult>,
}

#[derive(Debug, Serialize)]
pub struct MediaResponse {
    pub id: String,
    pub tmdb_id: i32,
    pub media_type: String,
    pub title: String,
    pub original_title: Option<String>,
    pub overview: Option<String>,
    pub poster_path: Option<String>,
    pub backdrop_path: Option<String>,
    pub release_date: Option<chrono::NaiveDate>,
    pub status: Option<String>,
    pub genres: Option<serde_json::Value>,
    pub runtime_minutes: Option<i32>,
    pub vote_average: Option<f64>,
}

/// Below this many ratings the average and distribution are withheld: with one
/// or two ratings an "average" is effectively a single person's private rating
/// reflected back in aggregate. The raw count is never sensitive, so it is
/// always returned. Recommendation scoring may use the underlying counts
/// server-side without this display floor.
pub const MIN_RATINGS_FOR_AGGREGATE: i64 = 3;

/// Aggregate of Văzute users' own 1–10 ratings for a title (distinct from
/// TMDB's `vote_average`). Individual ratings are never exposed cross-user;
/// only this anonymised aggregate is.
#[derive(Debug, Serialize, PartialEq)]
pub struct CommunityRatingResponse {
    pub count: i64,
    pub average: Option<f64>,
    /// Ten buckets, index 0 = one star … index 9 = ten stars. `None` when the
    /// count is below the display floor.
    pub distribution: Option<Vec<i64>>,
}

/// Fold `(score, count)` rows (as returned by `GROUP BY rating`) into the
/// response, applying the display floor. Pure so it is unit-testable without a
/// database.
pub fn build_community_rating(counts_by_score: &[(i16, i64)]) -> CommunityRatingResponse {
    let mut distribution = vec![0_i64; 10];
    let mut count = 0_i64;
    let mut weighted = 0_i64;
    for &(score, n) in counts_by_score {
        if (1..=10).contains(&score) && n > 0 {
            distribution[(score - 1) as usize] += n;
            count += n;
            weighted += i64::from(score) * n;
        }
    }
    if count < MIN_RATINGS_FOR_AGGREGATE {
        return CommunityRatingResponse {
            count,
            average: None,
            distribution: None,
        };
    }
    // One decimal place, matching how TMDB's vote_average is displayed.
    let average = (weighted as f64 / count as f64 * 10.0).round() / 10.0;
    CommunityRatingResponse {
        count,
        average: Some(average),
        distribution: Some(distribution),
    }
}

#[derive(Debug, Serialize)]
pub struct SeasonResponse {
    pub id: String,
    pub season_number: i32,
    pub name: Option<String>,
    pub episode_count: Option<i32>,
    pub air_date: Option<chrono::NaiveDate>,
}

#[derive(Debug, Serialize)]
pub struct EpisodeResponse {
    pub id: String,
    pub episode_number: i32,
    pub name: Option<String>,
    pub overview: Option<String>,
    pub runtime_minutes: Option<i32>,
    pub air_date: Option<chrono::NaiveDate>,
    pub still_path: Option<String>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct EpisodeDetailResponse {
    pub episode_id: uuid::Uuid,
    pub media_id: uuid::Uuid,
    pub tmdb_id: i32,
    pub title: String,
    pub poster_path: Option<String>,
    pub backdrop_path: Option<String>,
    pub season_id: uuid::Uuid,
    pub season_number: i32,
    pub season_name: Option<String>,
    pub episode_number: i32,
    pub episode_name: Option<String>,
    pub overview: Option<String>,
    pub runtime_minutes: Option<i32>,
    pub air_date: Option<chrono::NaiveDate>,
    pub still_path: Option<String>,
    pub tracking_status: Option<String>,
    pub is_available: bool,
    pub is_watched: bool,
    pub is_planned: bool,
    pub watch_count: i64,
    pub last_watched_at: Option<chrono::DateTime<chrono::Utc>>,
    /// How many people picked each reaction, highest first. Aggregate only:
    /// who reacted is never exposed, which keeps private profiles private
    /// without needing any visibility rules here. Loaded separately from the
    /// row, hence the default.
    #[sqlx(skip)]
    pub reactions: Vec<ReactionCount>,
    /// The viewer's own reaction, if any.
    #[sqlx(skip)]
    pub my_reaction: Option<String>,
}

#[derive(Debug, serde::Serialize, sqlx::FromRow)]
pub struct ReactionCount {
    pub reaction: String,
    pub count: i64,
}

/// The closed vocabulary, mirrored by a CHECK constraint on the table so a bug
/// here cannot widen it into free text.
pub const EPISODE_REACTIONS: [&str; 6] = ["loved", "funny", "shocked", "sad", "tense", "bored"];

#[derive(Debug, serde::Deserialize, validator::Validate)]
#[serde(deny_unknown_fields)]
pub struct SetEpisodeReactionRequest {
    #[validate(custom(function = "validate_reaction"))]
    pub reaction: String,
}

fn validate_reaction(value: &str) -> Result<(), validator::ValidationError> {
    if EPISODE_REACTIONS.contains(&value) {
        Ok(())
    } else {
        Err(validator::ValidationError::new("unknown_reaction"))
    }
}

// TMDB API response types
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct TmdbSearchResponse {
    pub page: u32,
    pub total_pages: u32,
    pub total_results: u32,
    pub results: Vec<TmdbSearchResult>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct TmdbSearchResult {
    pub id: i32,
    pub title: Option<String>,
    pub name: Option<String>,
    pub original_title: Option<String>,
    pub original_name: Option<String>,
    pub overview: Option<String>,
    pub poster_path: Option<String>,
    pub backdrop_path: Option<String>,
    pub release_date: Option<String>,
    pub first_air_date: Option<String>,
    pub vote_average: Option<f64>,
    pub media_type: Option<String>,
    pub genre_ids: Option<Vec<i32>>,
}

#[derive(Debug, Deserialize)]
pub struct TmdbMovieDetail {
    pub id: i32,
    pub title: String,
    pub original_title: Option<String>,
    pub overview: Option<String>,
    pub poster_path: Option<String>,
    pub backdrop_path: Option<String>,
    pub release_date: Option<String>,
    pub status: Option<String>,
    /// ISO 639-1, e.g. `ja`. What the library's Anime filter reads.
    #[serde(default)]
    pub original_language: Option<String>,
    pub genres: Option<Vec<TmdbGenre>>,
    pub runtime: Option<i32>,
    pub vote_average: Option<f64>,
    #[serde(default)]
    pub alternative_titles: Option<TmdbAlternativeTitles>,
    #[serde(default)]
    pub translations: Option<TmdbTranslations>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct TmdbGenre {
    pub id: i32,
    pub name: String,
}

#[derive(Debug, Deserialize)]
pub struct TmdbAlternativeTitles {
    #[serde(default)]
    pub titles: Vec<TmdbAlternativeTitle>,
    #[serde(default)]
    pub results: Vec<TmdbAlternativeTitle>,
}

#[derive(Debug, Deserialize)]
pub struct TmdbAlternativeTitle {
    #[serde(default)]
    pub iso_3166_1: String,
    pub title: String,
}

#[derive(Debug, Deserialize)]
pub struct TmdbTranslations {
    #[serde(default)]
    pub translations: Vec<TmdbTranslation>,
}

#[derive(Debug, Deserialize)]
pub struct TmdbTranslation {
    #[serde(default)]
    pub iso_3166_1: String,
    #[serde(default)]
    pub iso_639_1: String,
    pub data: TmdbTranslationData,
}

#[derive(Debug, Deserialize)]
pub struct TmdbTranslationData {
    pub title: Option<String>,
    pub name: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct TmdbTvDetail {
    pub id: i32,
    pub name: String,
    pub original_name: Option<String>,
    pub overview: Option<String>,
    pub poster_path: Option<String>,
    pub backdrop_path: Option<String>,
    pub first_air_date: Option<String>,
    pub status: Option<String>,
    /// ISO 639-1, e.g. `ja`. What the library's Anime filter reads.
    #[serde(default)]
    pub original_language: Option<String>,
    /// Where the show is made. TMDB returns a list; the first entry is the
    /// primary origin and is the one whose broadcast date `air_date` carries.
    pub origin_country: Option<Vec<String>>,
    /// Who airs or streams it. Whether every one is a streaming service decides
    /// when an episode counts as out; see `streaming_only`.
    pub networks: Option<Vec<TmdbNetwork>>,
    pub genres: Option<Vec<TmdbGenre>>,
    pub episode_run_time: Option<Vec<i32>>,
    pub vote_average: Option<f64>,
    pub seasons: Option<Vec<TmdbSeason>>,
    pub next_episode_to_air: Option<TmdbEpisodeAirSummary>,
    pub last_episode_to_air: Option<TmdbEpisodeAirSummary>,
    #[serde(default)]
    pub alternative_titles: Option<TmdbAlternativeTitles>,
    #[serde(default)]
    pub translations: Option<TmdbTranslations>,
}

#[derive(Debug, Deserialize)]
pub struct TmdbNetwork {
    pub id: i32,
}

#[derive(Debug, Deserialize)]
pub struct TmdbEpisodeAirSummary {
    pub season_number: i32,
}

#[derive(Debug, Deserialize)]
pub struct TmdbSeason {
    pub id: i32,
    pub season_number: i32,
    pub name: Option<String>,
    pub episode_count: Option<i32>,
    pub air_date: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct TmdbSeasonDetail {
    pub episodes: Vec<TmdbEpisode>,
}

#[derive(Debug, Deserialize)]
pub struct TmdbEpisode {
    pub episode_number: i32,
    pub name: Option<String>,
    pub overview: Option<String>,
    pub runtime: Option<i32>,
    pub air_date: Option<String>,
    pub still_path: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct TmdbMovieReleaseDates {
    pub id: i32,
    #[serde(default)]
    pub results: Vec<TmdbCountryReleaseDates>,
}

#[derive(Debug, Deserialize)]
pub struct TmdbCountryReleaseDates {
    pub iso_3166_1: String,
    #[serde(default)]
    pub release_dates: Vec<TmdbReleaseDate>,
}

#[derive(Debug, Deserialize)]
pub struct TmdbReleaseDate {
    pub release_date: String,
    #[serde(rename = "type")]
    pub release_type: i16,
}

/// `/find/{external_id}` groups matches by media type. Used to map TV Time's
/// TVDB (shows) and IMDB (movies) ids onto TMDB ids during import.
#[derive(Debug, Deserialize, Serialize, Default)]
pub struct TmdbFindResponse {
    #[serde(default)]
    pub movie_results: Vec<TmdbSearchResult>,
    #[serde(default)]
    pub tv_results: Vec<TmdbSearchResult>,
}

// ── Watch providers (TMDB "watch/providers", data powered by JustWatch) ──────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TmdbWatchProvider {
    pub provider_id: i32,
    pub provider_name: String,
    #[serde(default)]
    pub logo_path: Option<String>,
    #[serde(default)]
    pub display_priority: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TmdbRegionProviders {
    #[serde(default)]
    pub link: Option<String>,
    #[serde(default)]
    pub flatrate: Vec<TmdbWatchProvider>,
    #[serde(default)]
    pub free: Vec<TmdbWatchProvider>,
    #[serde(default)]
    pub ads: Vec<TmdbWatchProvider>,
    #[serde(default)]
    pub rent: Vec<TmdbWatchProvider>,
    #[serde(default)]
    pub buy: Vec<TmdbWatchProvider>,
}

/// The full TMDB response carries every region; a single cache entry per title
/// serves any user's region.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TmdbWatchProvidersResponse {
    #[serde(default)]
    pub results: std::collections::HashMap<String, TmdbRegionProviders>,
}

#[derive(Debug, Deserialize)]
pub struct WatchProvidersQuery {
    #[serde(rename = "type")]
    pub media_type: Option<String>,
    pub region: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WatchProviderEntry {
    pub provider_id: i32,
    pub name: String,
    pub logo_path: Option<String>,
}

/// Region-scoped availability returned to the client. Streaming, free, and
/// ad-supported offers are merged into `stream`; `rent`/`buy` stay separate.
#[derive(Debug, Serialize)]
pub struct WatchProvidersResponse {
    pub region: String,
    /// JustWatch deep link for the title in this region, when TMDB provides one.
    pub link: Option<String>,
    pub stream: Vec<WatchProviderEntry>,
    pub rent: Vec<WatchProviderEntry>,
    pub buy: Vec<WatchProviderEntry>,
}

/// TMDB's list of the services that exist in a country.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct TmdbRegionServicesResponse {
    #[serde(default)]
    pub results: Vec<TmdbRegionService>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TmdbRegionService {
    #[serde(flatten)]
    pub provider: TmdbWatchProvider,
    #[serde(default)]
    pub display_priorities: std::collections::HashMap<String, i32>,
}

#[derive(Debug, Serialize)]
pub struct StreamingService {
    #[serde(flatten)]
    pub service: WatchProviderEntry,
    /// Shown straight away; the rest are behind "show all".
    pub well_known: bool,
    pub selected: bool,
}

#[derive(Debug, Serialize)]
pub struct StreamingServicesResponse {
    pub region: String,
    pub services: Vec<StreamingService>,
}

fn trusted_watch_provider_link(link: Option<String>) -> Option<String> {
    let mut url = reqwest::Url::parse(link?.trim()).ok()?;
    let host = url.host_str()?.to_ascii_lowercase();
    let trusted_host = matches!(host.as_str(), "themoviedb.org" | "justwatch.com")
        || host.ends_with(".themoviedb.org")
        || host.ends_with(".justwatch.com");
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || !trusted_host
    {
        return None;
    }
    url.set_fragment(None);
    Some(url.into())
}

impl TmdbRegionProviders {
    /// Collapse the region's offers into the client shape, de-duplicating a
    /// provider that appears in several tiers and ordering by TMDB priority.
    pub fn into_response(self, region: String) -> WatchProvidersResponse {
        fn entries(mut providers: Vec<TmdbWatchProvider>) -> Vec<WatchProviderEntry> {
            providers.sort_by_key(|provider| provider.display_priority);
            let mut seen = std::collections::HashSet::new();
            providers
                .into_iter()
                .filter(|provider| seen.insert(provider.provider_id))
                .map(|provider| WatchProviderEntry {
                    provider_id: provider.provider_id,
                    name: provider.provider_name,
                    logo_path: provider.logo_path,
                })
                .collect()
        }

        let mut stream = self.flatrate;
        stream.extend(self.free);
        stream.extend(self.ads);

        WatchProvidersResponse {
            region,
            link: trusted_watch_provider_link(self.link),
            stream: entries(stream),
            rent: entries(self.rent),
            buy: entries(self.buy),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(q: &str) -> SearchQuery {
        SearchQuery {
            q: q.to_string(),
            media_type: None,
            page: None,
            language: None,
        }
    }

    #[test]
    fn community_rating_withholds_average_below_the_floor() {
        // Two ratings is below MIN_RATINGS_FOR_AGGREGATE (3): count is exposed
        // but the average and distribution are not.
        let result = build_community_rating(&[(9, 1), (10, 1)]);
        assert_eq!(
            result,
            CommunityRatingResponse {
                count: 2,
                average: None,
                distribution: None,
            }
        );
    }

    #[test]
    fn community_rating_aggregates_at_or_above_the_floor() {
        // Scores 8, 8, 6, 10 → average 8.0, count 4, buckets filled by score.
        let result = build_community_rating(&[(6, 1), (8, 2), (10, 1)]);
        assert_eq!(result.count, 4);
        assert_eq!(result.average, Some(8.0));
        let distribution = result
            .distribution
            .expect("distribution present at/above floor");
        assert_eq!(distribution.len(), 10);
        assert_eq!(distribution[5], 1); // score 6
        assert_eq!(distribution[7], 2); // score 8
        assert_eq!(distribution[9], 1); // score 10
        assert_eq!(distribution.iter().sum::<i64>(), 4);
    }

    #[test]
    fn community_rating_average_is_rounded_to_one_decimal() {
        // 7 + 8 + 8 = 23 / 3 = 7.666… → 7.7
        let result = build_community_rating(&[(7, 1), (8, 2)]);
        assert_eq!(result.average, Some(7.7));
    }

    #[test]
    fn community_rating_ignores_out_of_range_scores() {
        // Defensive: rows outside 1..=10 (should never come from the CHECK
        // constraint) are dropped rather than skewing the aggregate.
        let result = build_community_rating(&[(0, 5), (11, 5), (5, 3)]);
        assert_eq!(result.count, 3);
        assert_eq!(result.average, Some(5.0));
    }

    #[test]
    fn community_rating_empty_is_zero() {
        let result = build_community_rating(&[]);
        assert_eq!(result.count, 0);
        assert_eq!(result.average, None);
        assert_eq!(result.distribution, None);
    }

    fn provider(id: i32, name: &str, priority: i32) -> TmdbWatchProvider {
        TmdbWatchProvider {
            provider_id: id,
            provider_name: name.to_string(),
            logo_path: Some(format!("/{name}.jpg")),
            display_priority: priority,
        }
    }

    #[test]
    fn watch_providers_merge_stream_tiers_dedupe_and_sort() {
        let region = TmdbRegionProviders {
            link: Some("https://www.themoviedb.org/movie/1/watch".to_string()),
            flatrate: vec![provider(8, "Netflix", 2), provider(337, "Disney", 1)],
            free: vec![provider(8, "Netflix", 2)], // duplicate across tiers
            ads: vec![provider(613, "Freevee", 5)],
            rent: vec![provider(3, "Apple", 0)],
            buy: vec![],
        };

        let response = region.into_response("RO".to_string());
        assert_eq!(response.region, "RO");
        assert!(response.link.is_some());
        // Sorted by display_priority, Netflix appears once despite two tiers.
        let stream: Vec<&str> = response.stream.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(stream, ["Disney", "Netflix", "Freevee"]);
        assert_eq!(response.rent.len(), 1);
        assert_eq!(response.rent[0].name, "Apple");
        assert!(response.buy.is_empty());
    }

    #[test]
    fn watch_providers_empty_region_is_all_empty() {
        let response = TmdbRegionProviders::default().into_response("US".to_string());
        assert!(response.link.is_none());
        assert!(response.stream.is_empty() && response.rent.is_empty() && response.buy.is_empty());
    }

    #[test]
    fn test_search_query_valid() {
        assert!(query("inception").validate().is_ok());
    }

    #[test]
    fn test_search_query_empty_rejected() {
        assert!(query("").validate().is_err());
    }

    #[test]
    fn search_requires_two_non_whitespace_characters() {
        for value in ["", "a", " a ", " \t "] {
            assert!(
                query(value).validate().is_err(),
                "{value:?} should be rejected"
            );
        }

        for value in ["ab", "a b", " Matrix "] {
            assert!(
                query(value).validate().is_ok(),
                "{value:?} should be accepted"
            );
        }
    }

    #[test]
    fn test_search_query_too_long_rejected() {
        assert!(query(&"x".repeat(201)).validate().is_err());
    }

    #[test]
    fn test_search_query_boundary_200() {
        assert!(query(&"x".repeat(200)).validate().is_ok());
    }

    #[test]
    fn test_search_query_rejects_unknown_media_type() {
        let mut value = query("inception");
        value.media_type = Some("person".to_string());
        assert!(value.validate().is_err());
    }

    #[test]
    fn test_search_query_rejects_out_of_range_page() {
        let mut value = query("inception");
        value.page = Some(501);
        assert!(value.validate().is_err());
    }

    #[test]
    fn test_search_query_validates_language() {
        let mut value = query("inception");
        value.language = Some("ro-RO".to_string());
        assert!(value.validate().is_ok());
        value.language = Some("romanian".to_string());
        assert!(value.validate().is_err());
    }

    #[test]
    fn watch_provider_links_allow_only_trusted_https_origins() {
        for link in [
            "javascript:alert(1)",
            "http://www.justwatch.com/ro/film/example",
            "https://justwatch.com@evil.example/ro/film/example",
            "https://evil.example/?next=https://www.themoviedb.org",
            "https://eviljustwatch.com/ro/film/example",
        ] {
            assert_eq!(trusted_watch_provider_link(Some(link.to_string())), None);
        }

        assert_eq!(
            trusted_watch_provider_link(Some(
                "https://www.themoviedb.org/movie/1/watch?locale=RO#fragment".to_string(),
            )),
            Some("https://www.themoviedb.org/movie/1/watch?locale=RO".to_string()),
        );
        assert_eq!(
            trusted_watch_provider_link(Some(
                "https://www.justwatch.com/ro/film/example".to_string(),
            )),
            Some("https://www.justwatch.com/ro/film/example".to_string()),
        );
    }
}
