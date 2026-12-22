use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize)]
pub struct UserStats {
    /// Everything on the member's list, whatever its status. The counts below
    /// leave out what they only mean to watch.
    pub library_size: i64,
    pub total_movies: i64,
    pub total_shows: i64,
    pub total_episodes: i64,
    pub total_hours: f64,
    pub current_streak: i32,
    pub longest_streak: i32,
}

#[derive(Debug, Serialize)]
pub struct HeatmapDay {
    pub date: String,
    pub count: i64,
}

#[derive(Debug, Serialize)]
pub struct GenreDistribution {
    pub genre: String,
    pub count: i64,
}

#[derive(Debug, Serialize)]
pub struct MonthlyActivity {
    pub month: String,
    pub hours: f64,
    pub count: i64,
}

#[derive(Debug, Serialize)]
pub struct WrappedTitle {
    pub tmdb_id: i32,
    pub media_type: String,
    pub title: String,
    pub poster_path: Option<String>,
    pub count: i64,
}

#[derive(Debug, Serialize)]
pub struct WrappedMonth {
    /// 1-12
    pub month: i32,
    pub count: i64,
}

/// The day with the most watched on it.
#[derive(Debug, Serialize)]
pub struct WrappedDay {
    pub date: String,
    pub count: i64,
    pub hours: f64,
}

#[derive(Debug, Serialize)]
pub struct WrappedLanguage {
    /// ISO 639-1, as TMDB gives it; clients name it in their own language.
    pub code: String,
    pub count: i64,
}

/// A year-scoped "Wrapped" recap built from the user's watch history events.
///
/// Days that hold more than anybody could watch are left out of every figure
/// here; see `services::recap`.
#[derive(Debug, Serialize)]
pub struct WrappedStats {
    pub year: i32,
    pub total_watches: i64,
    pub movies_watched: i64,
    pub episodes_watched: i64,
    pub distinct_titles: i64,
    pub total_hours: f64,
    pub longest_streak: i32,
    pub first_watch: Option<String>,
    pub last_watch: Option<String>,
    pub top_genres: Vec<GenreDistribution>,
    pub top_shows: Vec<WrappedTitle>,
    pub monthly: Vec<WrappedMonth>,
    pub busiest_day: Option<WrappedDay>,
    /// ISO weekday, 1 (Monday) to 7, and hour of the day, 0-23. Absent until
    /// there is enough history for a habit to show.
    pub peak_weekday: Option<i32>,
    pub peak_hour: Option<i32>,
    pub shows_completed: i64,
    pub language_count: i64,
    pub languages: Vec<WrappedLanguage>,
    /// Events left out because they were added as past history.
    pub backfilled_watches: i64,
}

/// The public link to one recap, as its owner sees it.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct RecapShare {
    pub id: uuid::Uuid,
    pub year: i32,
    pub show_username: bool,
}

#[derive(Debug, Deserialize)]
pub struct RecapShareRequest {
    pub year: i32,
    #[serde(default)]
    pub show_username: bool,
    #[serde(default)]
    pub utc_offset_minutes: i32,
    #[serde(default)]
    pub locale: Option<String>,
}

/// What anybody holding the link sees.
#[derive(Debug, Serialize)]
pub struct SharedRecap {
    pub username: Option<String>,
    pub recap: WrappedStats,
}
