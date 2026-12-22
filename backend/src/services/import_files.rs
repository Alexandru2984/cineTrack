//! Reads what other services hand out when somebody asks for their data.
//!
//! Everything ends up as `ImportedTitle`, whatever it was, so that finding the
//! titles and writing them happens in one place (`library_import`). Which
//! service a file is from is read off its contents, not off its name: a phone
//! renames downloads, and nobody should have to answer a question the file
//! already answers.

use std::collections::{BTreeSet, HashMap};
use std::io::{Cursor, Read};

use chrono::NaiveDate;

use crate::errors::AppError;

/// What one file may grow to once unpacked. The largest library this service
/// holds, five thousand titles, is under six megabytes of MyAnimeList XML.
const MAX_UNPACKED_BYTES: u64 = 16 * 1024 * 1024;
const MAX_TITLES: usize = 5_000;
const MAX_ROWS: usize = 50_000;
const MAX_TITLE_CHARS: usize = 200;
const MAX_REVIEW_CHARS: usize = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Letterboxd,
    Imdb,
    MyAnimeList,
}

impl Source {
    /// As stored in `import_jobs.source`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Letterboxd => "letterboxd",
            Self::Imdb => "imdb",
            Self::MyAnimeList => "myanimelist",
        }
    }
}

/// How to find a title on TMDB.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lookup {
    /// By its name and year: the export has nothing better.
    Name,
    Imdb(String),
    MyAnimeList(u32),
}

/// A part of a series, as MyAnimeList counts it: each season is its own title.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Episodes {
    pub watched: i32,
    pub started_on: Option<NaiveDate>,
    pub finished_on: Option<NaiveDate>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportedTitle {
    pub title: String,
    pub year: Option<i32>,
    pub lookup: Lookup,
    /// One of the application's own statuses.
    pub status: &'static str,
    /// Out of ten.
    pub rating: Option<i16>,
    pub review: Option<String>,
    pub is_favorite: bool,
    /// The days it was watched on. Empty for something seen whose date the
    /// export does not know, which is most of them.
    pub watched_on: BTreeSet<NaiveDate>,
    pub added_on: Option<NaiveDate>,
    pub episodes: Option<Episodes>,
}

#[derive(Debug)]
pub struct Library {
    pub source: Source,
    pub titles: Vec<ImportedTitle>,
    /// Entries with no place here: single episodes, video games, manga.
    pub skipped: i64,
}

pub struct UploadedFile {
    pub name: String,
    pub bytes: Vec<u8>,
}

fn bad(message: &str) -> AppError {
    AppError::BadRequest(message.to_string())
}

/// Reads every file of one upload into one library. They must all be from the
/// same service.
pub fn read(files: Vec<UploadedFile>) -> Result<Library, AppError> {
    let mut letterboxd = Letterboxd::default();
    let mut imdb = Imdb::default();
    let mut anime: Option<(Vec<ImportedTitle>, i64)> = None;

    for file in files {
        let bytes = if file.bytes.starts_with(&[0x1f, 0x8b]) {
            unpack(flate2::read::GzDecoder::new(file.bytes.as_slice()))?
        } else {
            file.bytes
        };
        if bytes.starts_with(b"PK") {
            letterboxd.read_archive(bytes)?;
            continue;
        }
        let text = String::from_utf8(bytes).map_err(|_| bad("The file is not a known export"))?;
        let text = text.trim_start_matches('\u{feff}').trim_start();
        if text.starts_with('<') {
            anime = Some(read_my_anime_list(text)?);
            continue;
        }
        let header = text.lines().next().unwrap_or_default();
        if header.contains("Letterboxd URI") {
            letterboxd.read_sheet(&file.name, text)?;
        } else if header.split(',').any(|name| name.trim() == "Const") {
            imdb.read_sheet(text)?;
        } else {
            return Err(bad("The file is not a known export"));
        }
    }

    let mut found: Vec<Library> = Vec::new();
    if letterboxd.sheets > 0 {
        found.push(Library {
            source: Source::Letterboxd,
            titles: letterboxd.finish(),
            skipped: 0,
        });
    }
    if imdb.sheets > 0 {
        found.push(Library {
            source: Source::Imdb,
            titles: imdb.titles.into_values().collect(),
            skipped: imdb.skipped,
        });
    }
    if let Some((titles, skipped)) = anime {
        found.push(Library {
            source: Source::MyAnimeList,
            titles,
            skipped,
        });
    }
    if found.len() > 1 {
        return Err(bad("Import one service at a time"));
    }
    let mut library = found.pop().ok_or_else(|| bad("Choose a file to import"))?;
    if library.titles.is_empty() {
        return Err(bad("There is nothing to import in this file"));
    }
    if library.titles.len() > MAX_TITLES {
        return Err(bad("Import contains too many titles"));
    }
    // A map gives them back in no order at all; the member is shown which ones
    // could not be found, and the same file should give the same answer.
    library
        .titles
        .sort_by(|left, right| (&left.title, left.year).cmp(&(&right.title, right.year)));
    Ok(library)
}

/// A few kilobytes can unpack into gigabytes.
fn unpack(reader: impl Read) -> Result<Vec<u8>, AppError> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_UNPACKED_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| bad("The file is damaged"))?;
    if bytes.len() as u64 > MAX_UNPACKED_BYTES {
        return Err(bad("Uploaded file is too large"));
    }
    Ok(bytes)
}

fn date(value: &str) -> Option<NaiveDate> {
    // MyAnimeList writes "0000-00-00" for no date, and "2015-04-00" for a month.
    NaiveDate::parse_from_str(value.trim(), "%Y-%m-%d").ok()
}

fn shorten(value: &str, max: usize) -> String {
    value.trim().chars().take(max).collect()
}

/// A CSV file by the names of its columns, which move around between versions
/// of the same export.
fn rows(text: &str) -> Result<Vec<HashMap<String, String>>, AppError> {
    let mut reader = csv::ReaderBuilder::new()
        .flexible(true)
        .from_reader(text.as_bytes());
    let header = reader
        .headers()
        .map_err(|_| bad("The file could not be read as CSV"))?
        .clone();
    let mut rows = Vec::new();
    for record in reader.records() {
        let record = record.map_err(|_| bad("The file could not be read as CSV"))?;
        if rows.len() == MAX_ROWS {
            return Err(bad("Import is too large"));
        }
        rows.push(
            header
                .iter()
                .zip(record.iter())
                .map(|(name, value)| (name.trim().to_string(), value.trim().to_string()))
                .collect(),
        );
    }
    Ok(rows)
}

fn field<'a>(row: &'a HashMap<String, String>, name: &str) -> &'a str {
    row.get(name).map_or("", String::as_str)
}

#[derive(Default)]
struct Letterboxd {
    sheets: usize,
    titles: HashMap<(String, Option<i32>), ImportedTitle>,
}

impl Letterboxd {
    fn read_archive(&mut self, bytes: Vec<u8>) -> Result<(), AppError> {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
            .map_err(|_| bad("The ZIP file could not be opened"))?;
        let names: Vec<String> = archive
            .file_names()
            .filter_map(|name| Some(name.ok()?.into_owned()))
            .collect();
        for name in names {
            // What the member deleted there is in the archive too.
            if name
                .split('/')
                .any(|part| part == "deleted" || part == "orphaned")
            {
                continue;
            }
            if sheet_of(&name).is_none() {
                continue;
            }
            let entry = archive
                .by_name(&name)
                .map_err(|_| bad("The ZIP file could not be opened"))?;
            let text = String::from_utf8(unpack(entry)?)
                .map_err(|_| bad("The file could not be read as CSV"))?;
            self.read_sheet(&name, text.trim_start_matches('\u{feff}'))?;
        }
        if self.sheets == 0 {
            return Err(bad("The ZIP file is not a Letterboxd export"));
        }
        Ok(())
    }

    fn read_sheet(&mut self, name: &str, text: &str) -> Result<(), AppError> {
        let sheet = sheet_of(name).ok_or_else(|| {
            bad("Choose the ZIP file from Letterboxd, or its CSV files under their own names")
        })?;
        self.sheets += 1;
        for row in rows(text)? {
            let title = shorten(field(&row, "Name"), MAX_TITLE_CHARS);
            if title.is_empty() {
                continue;
            }
            let year = field(&row, "Year").parse().ok();
            let logged = date(field(&row, "Date"));
            let entry = self
                .titles
                .entry((title.to_lowercase(), year))
                .or_insert_with(|| ImportedTitle {
                    title,
                    year,
                    lookup: Lookup::Name,
                    status: "plan_to_watch",
                    rating: None,
                    review: None,
                    is_favorite: false,
                    watched_on: BTreeSet::new(),
                    added_on: logged,
                    episodes: None,
                });
            entry.added_on = match (entry.added_on, logged) {
                (Some(before), Some(now)) => Some(before.min(now)),
                (before, now) => before.or(now),
            };
            match sheet {
                Sheet::Watchlist => {}
                Sheet::Likes => entry.is_favorite = true,
                // "Date" is the day it was ticked there, not the day it was
                // seen. Only the diary knows that.
                Sheet::Watched => entry.status = "completed",
                Sheet::Diary | Sheet::Ratings | Sheet::Reviews => {
                    entry.status = "completed";
                    // Half to five stars.
                    if let Ok(stars) = field(&row, "Rating").parse::<f32>() {
                        entry.rating = Some((stars * 2.0).round().clamp(1.0, 10.0) as i16);
                    }
                    if let Some(day) = date(field(&row, "Watched Date")) {
                        entry.watched_on.insert(day);
                    }
                    let review = plain_text(field(&row, "Review"));
                    if !review.is_empty() {
                        entry.review = Some(shorten(&review, MAX_REVIEW_CHARS));
                    }
                }
            }
        }
        Ok(())
    }

    fn finish(self) -> Vec<ImportedTitle> {
        // Liked and nothing else is still something they saw.
        self.titles
            .into_values()
            .map(|mut title| {
                if title.is_favorite {
                    title.status = "completed";
                }
                title
            })
            .collect()
    }
}

#[derive(Clone, Copy)]
enum Sheet {
    Watched,
    Diary,
    Ratings,
    Reviews,
    Watchlist,
    Likes,
}

fn sheet_of(path: &str) -> Option<Sheet> {
    let mut parts = path.rsplit('/');
    match (parts.next()?, parts.next()) {
        ("films.csv", Some("likes")) => Some(Sheet::Likes),
        (_, Some("lists" | "likes")) => None,
        ("watched.csv", _) => Some(Sheet::Watched),
        ("diary.csv", _) => Some(Sheet::Diary),
        ("ratings.csv", _) => Some(Sheet::Ratings),
        ("reviews.csv", _) => Some(Sheet::Reviews),
        ("watchlist.csv", _) => Some(Sheet::Watchlist),
        _ => None,
    }
}

/// Letterboxd lets reviews carry a little HTML. Here they are text.
fn plain_text(html: &str) -> String {
    let mut text = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        let (before, tag) = rest.split_at(start);
        text.push_str(before);
        // "I <3 this" is not a tag.
        let is_tag = tag[1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '/');
        match tag.find('>').filter(|_| is_tag) {
            Some(end) => {
                if tag[..end].to_ascii_lowercase().starts_with("<br") {
                    text.push('\n');
                }
                rest = &tag[end + 1..];
            }
            None => {
                text.push('<');
                rest = &tag[1..];
            }
        }
    }
    text.push_str(rest);
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&amp;", "&")
}

#[derive(Default)]
struct Imdb {
    sheets: usize,
    titles: HashMap<String, ImportedTitle>,
    skipped: i64,
}

impl Imdb {
    /// The ratings, or a watchlist, or any other list: the last two have the
    /// same columns, with "Your Rating" filled in for what was rated.
    fn read_sheet(&mut self, text: &str) -> Result<(), AppError> {
        self.sheets += 1;
        for row in rows(text)? {
            let id = field(&row, "Const");
            if !crate::services::tmdb::is_valid_external_lookup_id(id, "imdb_id") {
                continue;
            }
            // "TV Series" in one export, "tvSeries" in another.
            let kind = field(&row, "Title Type").replace(' ', "").to_lowercase();
            if matches!(
                kind.as_str(),
                "tvepisode" | "videogame" | "podcastseries" | "podcastepisode" | "musicvideo"
            ) {
                self.skipped += 1;
                continue;
            }
            let rating = field(&row, "Your Rating")
                .parse::<i16>()
                .ok()
                .filter(|rating| (1..=10).contains(rating));
            let entry = self
                .titles
                .entry(id.to_string())
                .or_insert_with(|| ImportedTitle {
                    title: shorten(field(&row, "Title"), MAX_TITLE_CHARS),
                    year: field(&row, "Year").parse().ok(),
                    lookup: Lookup::Imdb(id.to_string()),
                    status: "plan_to_watch",
                    rating: None,
                    review: None,
                    is_favorite: false,
                    watched_on: BTreeSet::new(),
                    added_on: date(field(&row, "Created")).or(date(field(&row, "Date Rated"))),
                    episodes: None,
                });
            // Rated is seen. The day it was rated is not the day it was seen.
            if rating.is_some() {
                entry.rating = rating;
                entry.status = "completed";
            }
        }
        Ok(())
    }
}

fn read_my_anime_list(text: &str) -> Result<(Vec<ImportedTitle>, i64), AppError> {
    // Refuses a DTD, and with it the entity that unpacks into gigabytes.
    let document =
        roxmltree::Document::parse(text).map_err(|_| bad("The file could not be read as XML"))?;
    let root = document.root_element();
    if !root.has_tag_name("myanimelist") {
        return Err(bad("The file is not a known export"));
    }
    let mut titles = Vec::new();
    let mut skipped = 0;
    for node in root.children().filter(roxmltree::Node::is_element) {
        if node.has_tag_name("manga") {
            skipped += 1;
        }
        if !node.has_tag_name("anime") {
            continue;
        }
        let value = |name: &str| {
            node.children()
                .find(|child| child.has_tag_name(name))
                .and_then(|child| child.text())
                .unwrap_or_default()
                .trim()
        };
        let Ok(id) = value("series_animedb_id").parse::<u32>() else {
            continue;
        };
        if titles.len() == MAX_TITLES {
            return Err(bad("Import contains too many titles"));
        }
        // Words in what MyAnimeList exports, numbers in what other sites
        // export for it.
        let status = match value("my_status").to_lowercase().as_str() {
            "watching" | "1" => "watching",
            "completed" | "2" => "completed",
            "on-hold" | "3" => "on_hold",
            "dropped" | "4" => "dropped",
            _ => "plan_to_watch",
        };
        let all = value("series_episodes").parse::<i32>().unwrap_or(0);
        let watched = value("my_watched_episodes").parse::<i32>().unwrap_or(0);
        titles.push(ImportedTitle {
            title: shorten(value("series_title"), MAX_TITLE_CHARS),
            year: None,
            lookup: Lookup::MyAnimeList(id),
            status,
            rating: value("my_score")
                .parse::<i16>()
                .ok()
                .filter(|rating| (1..=10).contains(rating)),
            review: None,
            is_favorite: false,
            watched_on: BTreeSet::new(),
            added_on: None,
            episodes: Some(Episodes {
                watched: if status == "completed" {
                    watched.max(all)
                } else {
                    watched
                }
                .clamp(0, 10_000),
                started_on: date(value("my_start_date")),
                finished_on: date(value("my_finish_date")),
            }),
        });
    }
    Ok((titles, skipped))
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn file(name: &str, text: &str) -> UploadedFile {
        UploadedFile {
            name: name.to_string(),
            bytes: text.as_bytes().to_vec(),
        }
    }

    fn day(value: &str) -> NaiveDate {
        date(value).unwrap()
    }

    fn message(error: AppError) -> String {
        match error {
            AppError::BadRequest(message) => message,
            other => panic!("{other}"),
        }
    }

    fn archive(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, text) in entries {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(text.as_bytes()).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    const WATCHED: &str = "Date,Name,Year,Letterboxd URI\n\
        2017-12-15,La La Land,2016,https://boxd.it/a5fa\n\
        2017-12-15,Summer with Monika,1953,https://boxd.it/JZC\n";

    #[test]
    fn a_letterboxd_archive_becomes_one_entry_per_film() {
        let bytes = archive(&[
            ("watched.csv", WATCHED),
            (
                "diary.csv",
                "Date,Name,Year,Letterboxd URI,Rating,Rewatch,Tags,Watched Date\n\
                 2023-07-16,La La Land,2016,https://boxd.it/4wyHj9,4.5,,,2023-07-15\n\
                 2024-01-02,La La Land,2016,https://boxd.it/5wyHj9,5,Yes,,2024-01-01\n",
            ),
            (
                "ratings.csv",
                "Date,Name,Year,Letterboxd URI,Rating\n\
                 2017-12-15,Summer with Monika,1953,https://boxd.it/JZC,0.5\n",
            ),
            (
                "reviews.csv",
                "Date,Name,Year,Letterboxd URI,Rating,Rewatch,Review,Tags,Watched Date\n\
                 2024-01-02,La La Land,2016,https://boxd.it/x,5,,\"<i>Loved</i> it, I <3 it<br>Again &amp; again\",,2024-01-01\n",
            ),
            (
                "watchlist.csv",
                "Date,Name,Year,Letterboxd URI\n2018-01-29,Tank,1984,https://boxd.it/2lwg\n",
            ),
            (
                "likes/films.csv",
                "Date,Name,Year,Letterboxd URI\n2018-01-29,La La Land,2016,https://boxd.it/a5fa\n",
            ),
            // None of these is a film they saw.
            ("deleted/diary.csv", "Date,Name,Year,Letterboxd URI\n2018-01-29,Deleted,1999,x\n"),
            ("lists/watched.csv", "Letterboxd list export v7\n"),
            ("profile.csv", "Date Joined,Username\n2017-12-15,somebody\n"),
        ]);
        let library = read(vec![UploadedFile {
            name: "letterboxd-somebody.zip".to_string(),
            bytes,
        }])
        .unwrap();
        assert_eq!(library.source, Source::Letterboxd);
        let names: Vec<_> = library
            .titles
            .iter()
            .map(|title| title.title.as_str())
            .collect();
        assert_eq!(names, ["La La Land", "Summer with Monika", "Tank"]);

        let film = &library.titles[0];
        assert_eq!((film.status, film.rating), ("completed", Some(10)));
        assert!(film.is_favorite);
        assert_eq!(film.added_on, Some(day("2017-12-15")));
        assert_eq!(
            film.watched_on.iter().copied().collect::<Vec<_>>(),
            [day("2023-07-15"), day("2024-01-01")]
        );
        assert_eq!(
            film.review.as_deref(),
            Some("Loved it, I <3 it\nAgain & again")
        );

        let undated = &library.titles[1];
        assert_eq!((undated.status, undated.rating), ("completed", Some(1)));
        assert!(
            undated.watched_on.is_empty(),
            "only the diary knows the day"
        );
        assert_eq!(library.titles[2].status, "plan_to_watch");
    }

    #[test]
    fn an_unpacked_letterboxd_export_is_read_by_the_names_of_its_files() {
        let library = read(vec![file("watched.csv", WATCHED)]).unwrap();
        assert_eq!(library.titles.len(), 2);
        let error = read(vec![file("download (3).csv", WATCHED)]).unwrap_err();
        assert!(message(error).contains("ZIP file from Letterboxd"));
    }

    #[test]
    fn imdb_ratings_and_a_watchlist_are_read_together() {
        let library = read(vec![
            file(
                "ratings.csv",
                "Const,Your Rating,Date Rated,Title,Original Title,URL,Title Type,IMDb Rating,Runtime (mins),Year,Genres,Num Votes,Release Date,Directors\n\
                 tt0058003,10,2018-08-21,\"Red Desert\",\"Il deserto rosso\",https://www.imdb.com/title/tt0058003,Movie,7.4,117,1964,\"Drama\",18182,\"1965-02-08\",\"Michelangelo Antonioni\"\n\
                 tt0959621,9,2018-08-21,\"Breaking Bad: Pilot\",\"Pilot\",https://www.imdb.com/title/tt0959621,TV Episode,9,58,2008,\"Drama\",1,2008-01-20,x\n",
            ),
            file(
                "watchlist.csv",
                "Position,Const,Created,Modified,Description,Title,Original Title,URL,Title Type,IMDb Rating,Runtime (mins),Year,Genres,Num Votes,Release Date,Directors,Your Rating,Date Rated\n\
                 1,tt0073195,2026-01-20,2026-01-20,,Jaws,Jaws,https://www.imdb.com/title/tt0073195/,Movie,8.1,124,1975,\"Adventure, Thriller\",700000,1975-06-20,Steven Spielberg,9,2026-01-20\n\
                 2,tt0903747,2026-01-20,2026-01-20,,Breaking Bad,Breaking Bad,https://www.imdb.com/title/tt0903747/,TV Series,9.5,49,2008,\"Crime, Drama, Thriller\",2200000,2008-01-20,,,\n\
                 3,not-an-id,2026-01-20,2026-01-20,,Broken,Broken,,Movie,,,,,,,,,\n",
            ),
        ])
        .unwrap();
        assert_eq!((library.source, library.skipped), (Source::Imdb, 1));
        let read: Vec<_> = library
            .titles
            .iter()
            .map(|title| (title.title.as_str(), title.status, title.rating))
            .collect();
        assert_eq!(
            read,
            [
                ("Breaking Bad", "plan_to_watch", None),
                ("Jaws", "completed", Some(9)),
                ("Red Desert", "completed", Some(10)),
            ]
        );
        assert!(library
            .titles
            .iter()
            .all(|title| title.watched_on.is_empty()));
    }

    const ANIME: &str = r#"<?xml version="1.0" encoding="UTF-8" ?>
        <!-- Created by XML Export feature at MyAnimeList.net -->
        <myanimelist>
            <myinfo><user_export_type>1</user_export_type></myinfo>
            <anime>
                <series_animedb_id>25777</series_animedb_id>
                <series_title><![CDATA[Shingeki no Kyojin Season 2]]></series_title>
                <series_type>TV</series_type>
                <series_episodes>12</series_episodes>
                <my_watched_episodes>12</my_watched_episodes>
                <my_start_date>2017-04-01</my_start_date>
                <my_finish_date>0000-00-00</my_finish_date>
                <my_score>8</my_score>
                <my_status>Completed</my_status>
            </anime>
            <anime>
                <series_animedb_id>21</series_animedb_id>
                <series_title><![CDATA[One Piece]]></series_title>
                <series_episodes>0</series_episodes>
                <my_watched_episodes>61</my_watched_episodes>
                <my_score>0</my_score>
                <my_status>On-Hold</my_status>
            </anime>
        </myanimelist>"#;

    #[test]
    fn a_gzipped_my_anime_list_export_is_read_season_by_season() {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(ANIME.as_bytes()).unwrap();
        let library = read(vec![UploadedFile {
            name: "animelist_1766400000_-_1.xml.gz".to_string(),
            bytes: encoder.finish().unwrap(),
        }])
        .unwrap();
        assert_eq!(library.source, Source::MyAnimeList);
        let [paused, season] = library.titles.as_slice() else {
            panic!("{:?}", library.titles)
        };
        assert_eq!((paused.status, paused.rating), ("on_hold", None));
        assert_eq!(paused.episodes.as_ref().unwrap().watched, 61);
        assert_eq!((season.status, season.rating), ("completed", Some(8)));
        assert_eq!(season.lookup, Lookup::MyAnimeList(25777));
        assert_eq!(
            season.episodes,
            Some(Episodes {
                watched: 12,
                started_on: Some(day("2017-04-01")),
                finished_on: None,
            })
        );
    }

    #[test]
    fn what_is_not_an_export_says_so() {
        for (name, text, expected) in [
            ("notes.txt", "hello", "not a known export"),
            ("page.html", "<html></html>", "not a known export"),
            (
                "bad.xml",
                "<myanimelist><anime></myanimelist>",
                "read as XML",
            ),
            ("other.csv", "id,title\n1,Film\n", "not a known export"),
            (
                "ratings.csv",
                "Const,Your Rating,Title\n",
                "nothing to import",
            ),
            // A DTD can define an entity that unpacks into gigabytes.
            (
                "bomb.xml",
                "<!DOCTYPE m [<!ENTITY a \"aaaa\">]><myanimelist>&a;</myanimelist>",
                "read as XML",
            ),
        ] {
            let error = message(read(vec![file(name, text)]).unwrap_err());
            assert!(error.contains(expected), "{name}: {error}");
        }
        assert!(read(Vec::new()).is_err());
        let error = read(vec![UploadedFile {
            name: "photos.zip".to_string(),
            bytes: archive(&[("a.txt", "x")]),
        }])
        .unwrap_err();
        assert!(message(error).contains("not a Letterboxd export"));
        let error = read(vec![file("watched.csv", WATCHED), file("a.xml", ANIME)]).unwrap_err();
        assert!(message(error).contains("one service at a time"));
    }

    #[test]
    fn a_small_file_cannot_unpack_into_a_large_one() {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let zeros = vec![b' '; 1024 * 1024];
        for _ in 0..=MAX_UNPACKED_BYTES / zeros.len() as u64 {
            encoder.write_all(&zeros).unwrap();
        }
        let error = read(vec![UploadedFile {
            name: "a.xml.gz".to_string(),
            bytes: encoder.finish().unwrap(),
        }])
        .unwrap_err();
        assert!(message(error).contains("too large"));
    }
}
