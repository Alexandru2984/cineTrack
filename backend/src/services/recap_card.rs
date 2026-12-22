//! The pictures people share of their recap.
//!
//! Two of them: a portrait one for stories, which the member saves or sends,
//! and a landscape one a messenger shows when a recap link is pasted. Drawn
//! here rather than in each client so the web, the phone and a preview crawler,
//! which runs no JavaScript, all get the same picture.
//!
//! The page is an SVG drawn by `resvg`, with its two fonts compiled in and the
//! posters handed over as bytes. The renderer can reach neither the disk nor
//! the network: `poster_resolver` answers for every image address and knows
//! only the posters it was given.

use std::sync::{Arc, LazyLock};

use resvg::{tiny_skia, usvg};

use crate::dto::stats::WrappedStats;
use crate::routes::title_pages::{escape, Language};

/// How many of the top titles are pictured.
pub const POSTERS: usize = 3;

static FONTS: LazyLock<usvg::FontdbResolver> = LazyLock::new(|| {
    usvg::FontdbResolver::new(|| {
        let mut fonts = usvg::fontdb::Database::new();
        for font in [
            include_bytes!("../../assets/fonts/InterDisplay-ExtraBold.ttf").as_slice(),
            include_bytes!("../../assets/fonts/Inter-SemiBold.ttf").as_slice(),
        ] {
            fonts.load_font_data(font.to_vec());
        }
        fonts
    })
});

const DISPLAY: &str = r#"font-family="Inter Display" font-weight="800""#;
const TEXT: &str = r#"font-family="Inter" font-weight="600""#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// 1080x1920, for Instagram, Facebook and WhatsApp stories.
    Story,
    /// 1200x630, the shape link previews are cropped to.
    Preview,
}

/// A poster and the content type it was stored with.
pub type Poster = (Vec<u8>, &'static str);

struct Words {
    heading: &'static str,
    top_title: &'static str,
    hours: &'static str,
    titles: &'static str,
    episodes: &'static str,
    invitation: &'static str,
    thousands: char,
}

fn words(language: Language) -> Words {
    match language {
        Language::Ro => Words {
            heading: "Anul meu în filme și seriale",
            top_title: "Cel mai văzut",
            hours: "ore",
            titles: "titluri",
            episodes: "episoade",
            invitation: "Fă-ți și tu recap-ul pe vazute.com",
            thousands: '.',
        },
        Language::En => Words {
            heading: "My year in film and TV",
            top_title: "Most watched",
            hours: "hours",
            titles: "titles",
            episodes: "episodes",
            invitation: "Make yours at vazute.com",
            thousands: ',',
        },
    }
}

/// Render the recap as a PNG. CPU-bound: call it off the async workers.
pub fn render(
    recap: &WrappedStats,
    username: Option<&str>,
    posters: Vec<Option<Poster>>,
    language: Language,
    layout: Layout,
) -> anyhow::Result<Vec<u8>> {
    let present: Vec<bool> = (0..POSTERS)
        .map(|index| posters.get(index).is_some_and(Option::is_some))
        .collect();
    let svg = match layout {
        Layout::Story => story(recap, username, &present, &words(language)),
        Layout::Preview => preview(recap, username, &present, &words(language)),
    };

    let resolvers = usvg::Resolvers {
        image_href: poster_resolver(posters),
        font: &*FONTS,
    };
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default(), &resolvers)?;
    let size = tree.size().to_int_size();
    let mut pixmap = tiny_skia::Pixmap::new(size.width(), size.height())
        .ok_or_else(|| anyhow::anyhow!("recap card has no size"))?;
    resvg::render(&tree, tiny_skia::Transform::default(), &mut pixmap.as_mut());
    Ok(pixmap.encode_png()?)
}

/// Resolve `poster:N` to the poster handed over, and nothing else to anything.
fn poster_resolver(posters: Vec<Option<Poster>>) -> usvg::ImageHrefResolver<'static> {
    let posters: Vec<Option<usvg::ImageKind>> = posters
        .into_iter()
        .map(|poster| {
            let (bytes, content_type) = poster?;
            let bytes = Arc::new(bytes);
            match content_type {
                "image/jpeg" => Some(usvg::ImageKind::JPEG(bytes)),
                "image/png" => Some(usvg::ImageKind::PNG(bytes)),
                "image/webp" => Some(usvg::ImageKind::WEBP(bytes)),
                _ => None,
            }
        })
        .collect();
    usvg::ImageHrefResolver {
        resolve_data: Box::new(|_, _, _, _| None),
        resolve_string: Box::new(move |href, _, _| {
            let index: usize = href.strip_prefix("poster:")?.parse().ok()?;
            posters.get(index)?.clone()
        }),
    }
}

/// Where one poster sits: its centre, its width, and how far it leans.
struct Place {
    index: usize,
    x: i32,
    y: i32,
    width: i32,
    lean: i32,
}

/// The posters fanned out, the most watched in front.
///
/// With fewer than three titles only those are drawn. A title whose poster
/// could not be had keeps its place, as a plain card.
fn posters_svg(titles: usize, present: &[bool], places: [Place; POSTERS]) -> String {
    let mut svg = String::new();
    for place in places.iter().filter(|place| place.index < titles) {
        let height = place.width * 3 / 2;
        let (left, top) = (-place.width / 2, -height / 2);
        let (width, index, lean) = (place.width, place.index, place.lean);
        let radius = width / 14;
        svg.push_str(&format!(
            r##"<g transform="translate({} {}) rotate({lean})">
<rect x="{}" y="{}" width="{width}" height="{height}" rx="{radius}" fill="#000" fill-opacity="0.35"/>
<clipPath id="poster{index}"><rect x="{left}" y="{top}" width="{width}" height="{height}" rx="{radius}"/></clipPath>
<rect x="{left}" y="{top}" width="{width}" height="{height}" rx="{radius}" fill="#4c1d95"/>"##,
            place.x,
            place.y,
            left + 10,
            top + 14,
        ));
        if present.get(index).copied().unwrap_or(false) {
            svg.push_str(&format!(
                r#"<image href="poster:{index}" x="{left}" y="{top}" width="{width}" height="{height}" preserveAspectRatio="xMidYMid slice" clip-path="url(#poster{index})"/>"#
            ));
        }
        svg.push_str("</g>");
    }
    svg
}

fn background(width: u32, height: u32) -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">
<defs>
<linearGradient id="base" x1="0" y1="0" x2="0.6" y2="1"><stop offset="0" stop-color="#3b0f8c"/><stop offset="0.55" stop-color="#1c0b3d"/><stop offset="1" stop-color="#0b0616"/></linearGradient>
<radialGradient id="violet" cx="0.85" cy="0.12" r="0.75"><stop offset="0" stop-color="#8b5cf6" stop-opacity="0.75"/><stop offset="1" stop-color="#8b5cf6" stop-opacity="0"/></radialGradient>
<radialGradient id="pink" cx="0.05" cy="0.85" r="0.6"><stop offset="0" stop-color="#db2777" stop-opacity="0.45"/><stop offset="1" stop-color="#db2777" stop-opacity="0"/></radialGradient>
</defs>
<rect width="100%" height="100%" fill="url(#base)"/>
<rect width="100%" height="100%" fill="url(#violet)"/>
<rect width="100%" height="100%" fill="url(#pink)"/>"##
    )
}

fn stats(recap: &WrappedStats, words: &Words) -> Vec<(String, &'static str)> {
    let mut stats = vec![
        (
            grouped(recap.total_hours.round() as i64, words.thousands),
            words.hours,
        ),
        (
            grouped(recap.distinct_titles, words.thousands),
            words.titles,
        ),
    ];
    // Somebody who only watches films is not told about zero episodes.
    if recap.episodes_watched > 0 {
        stats.push((
            grouped(recap.episodes_watched, words.thousands),
            words.episodes,
        ));
    }
    stats
}

fn story(recap: &WrappedStats, username: Option<&str>, present: &[bool], words: &Words) -> String {
    let mut svg = background(1080, 1920);
    // Instagram lays its own controls over the top and bottom 250 pixels, so
    // everything worth reading stays between them.
    svg.push_str(&format!(
        r##"<g text-anchor="middle" fill="#fff">
<text x="540" y="300" font-size="42" {TEXT} fill="#c4b5fd">{}</text>
<text x="540" y="500" font-size="220" letter-spacing="-6" {DISPLAY}>{}</text>"##,
        escape(&username.map_or_else(|| words.heading.to_string(), |name| format!("@{name}"))),
        recap.year,
    ));
    svg.push_str(&posters_svg(
        recap.top_shows.len(),
        present,
        [
            Place {
                index: 2,
                x: 770,
                y: 850,
                width: 290,
                lean: 9,
            },
            Place {
                index: 1,
                x: 310,
                y: 850,
                width: 290,
                lean: -9,
            },
            Place {
                index: 0,
                x: 540,
                y: 825,
                width: 370,
                lean: 0,
            },
        ],
    ));
    if let Some(top) = recap.top_shows.first() {
        // A long title is set smaller before any of it is cut.
        let size = if fitted(&top.title, 900.0, 58.0) == top.title {
            58
        } else {
            42
        };
        svg.push_str(&format!(
            r##"<text x="540" y="1200" font-size="34" {TEXT} fill="#c4b5fd">{}</text>
<text x="540" y="1268" font-size="{size}" letter-spacing="-1" {DISPLAY}>{}</text>"##,
            words.top_title,
            escape(&fitted(&top.title, 900.0, size as f32)),
        ));
    }
    let stats = stats(recap, words);
    let column = 900 / stats.len() as i32;
    for (index, (value, label)) in stats.iter().enumerate() {
        let x = 90 + column / 2 + column * index as i32;
        svg.push_str(&format!(
            r##"<text x="{x}" y="1430" font-size="100" letter-spacing="-3" {DISPLAY}>{value}</text>
<text x="{x}" y="1482" font-size="34" {TEXT} fill="#c4b5fd">{label}</text>"##
        ));
    }
    svg.push_str(&format!(
        r##"<text x="540" y="1580" font-size="36" {TEXT} fill="#e9d5ff">{}</text>
<rect x="190" y="1624" width="700" height="76" rx="38" fill="#fff" fill-opacity="0.14"/>
<text x="540" y="1674" font-size="34" {TEXT}>{}</text>
</g></svg>"##,
        escape(&genres(recap)),
        words.invitation,
    ));
    svg
}

fn preview(
    recap: &WrappedStats,
    username: Option<&str>,
    present: &[bool],
    words: &Words,
) -> String {
    let mut svg = background(1200, 630);
    svg.push_str(&posters_svg(
        recap.top_shows.len(),
        present,
        [
            Place {
                index: 2,
                x: 1060,
                y: 325,
                width: 205,
                lean: 9,
            },
            Place {
                index: 1,
                x: 770,
                y: 325,
                width: 205,
                lean: -9,
            },
            Place {
                index: 0,
                x: 915,
                y: 315,
                width: 265,
                lean: 0,
            },
        ],
    ));
    svg.push_str(&format!(
        r##"<g fill="#fff">
<text x="64" y="112" font-size="32" {TEXT} fill="#c4b5fd">{}</text>
<text x="56" y="280" font-size="190" letter-spacing="-6" {DISPLAY}>{}</text>"##,
        escape(&username.map_or_else(
            || words.heading.to_string(),
            |name| fitted(&format!("@{name}"), 520.0, 32.0)
        )),
        recap.year,
    ));
    for (index, (value, label)) in stats(recap, words).iter().enumerate() {
        let x = 64 + 190 * index;
        svg.push_str(&format!(
            r##"<text x="{x}" y="400" font-size="66" letter-spacing="-2" {DISPLAY}>{value}</text>
<text x="{x}" y="440" font-size="26" {TEXT} fill="#c4b5fd">{label}</text>"##
        ));
    }
    svg.push_str(&format!(
        r##"<text x="64" y="552" font-size="28" {TEXT} fill="#e9d5ff">{}</text>
</g></svg>"##,
        words.invitation,
    ));
    svg
}

fn genres(recap: &WrappedStats) -> String {
    recap
        .top_genres
        .iter()
        .take(3)
        .map(|genre| genre.genre.as_str())
        .collect::<Vec<_>>()
        .join("  ·  ")
}

fn grouped(value: i64, separator: char) -> String {
    let digits = value.max(0).to_string();
    let mut text = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(separator);
        }
        text.push(digit);
    }
    text
}

/// Cut a line to `width`, by a rough width per character.
///
/// SVG text does not wrap or clip, so a long title would run off the card. The
/// estimate only has to err on the wide side.
fn fitted(text: &str, width: f32, size: f32) -> String {
    let advance = |character: char| {
        size * match character {
            'i' | 'j' | 'l' | 't' | 'f' | 'r' | 'I' | ' ' | '.' | ',' | ':' | '\'' | '!' => 0.34,
            'm' | 'w' | 'M' | 'W' | '@' => 0.94,
            character if character.is_uppercase() => 0.7,
            _ => 0.58,
        }
    };
    if text.chars().map(advance).sum::<f32>() <= width {
        return text.to_string();
    }
    let mut used = advance('…');
    let kept: String = text
        .chars()
        .take_while(|character| {
            used += advance(*character);
            used <= width
        })
        .collect();
    format!("{}…", kept.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::stats::{GenreDistribution, WrappedTitle};

    fn recap(titles: &[&str]) -> WrappedStats {
        WrappedStats {
            year: 2026,
            total_watches: 1510,
            movies_watched: 28,
            episodes_watched: 1482,
            distinct_titles: 96,
            total_hours: 1212.4,
            longest_streak: 14,
            first_watch: None,
            last_watch: None,
            top_genres: ["Drama", "Sci-Fi & Fantasy", "Comedy"]
                .map(|genre| GenreDistribution {
                    genre: genre.to_string(),
                    count: 1,
                })
                .into(),
            top_shows: titles
                .iter()
                .map(|title| WrappedTitle {
                    tmdb_id: 1,
                    media_type: "tv".to_string(),
                    title: title.to_string(),
                    poster_path: None,
                    count: 1,
                })
                .collect(),
            monthly: vec![],
            busiest_day: None,
            peak_weekday: None,
            peak_hour: None,
            shows_completed: 0,
            language_count: 0,
            languages: vec![],
            backfilled_watches: 0,
        }
    }

    /// Width and height from a PNG's header.
    fn dimensions(png: &[u8]) -> (u32, u32) {
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        let number = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
        (number(16), number(20))
    }

    #[test]
    fn both_cards_are_the_size_their_platforms_expect() {
        let recap = recap(&["Severance", "Andor", "The Bear"]);
        for (layout, size) in [
            (Layout::Story, (1080, 1920)),
            (Layout::Preview, (1200, 630)),
        ] {
            let png = render(&recap, None, vec![], Language::Ro, layout).unwrap();
            assert_eq!(dimensions(&png), size);
        }
    }

    #[test]
    fn zz_tmp_visual() {
        let Ok(dir) = std::env::var("CARD_OUT") else {
            return;
        };
        let load = || -> Vec<Option<Poster>> {
            (0..3)
                .map(|i| {
                    std::fs::read(format!("{dir}/p{i}.jpg"))
                        .ok()
                        .map(|b| (b, "image/jpeg"))
                })
                .collect()
        };
        let r = recap(&[
            "The Lord of the Rings: The Rings of Power",
            "Andor",
            "The Bear",
        ]);
        let at = std::time::Instant::now();
        std::fs::write(
            format!("{dir}/story.png"),
            render(&r, None, load(), Language::Ro, Layout::Story).unwrap(),
        )
        .unwrap();
        eprintln!("story {:?}", at.elapsed());
        std::fs::write(
            format!("{dir}/preview.png"),
            render(&r, Some("ana_maria"), load(), Language::Ro, Layout::Preview).unwrap(),
        )
        .unwrap();
        std::fs::write(
            format!("{dir}/plain.png"),
            render(&r, None, vec![], Language::En, Layout::Preview).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn a_year_with_little_in_it_still_draws() {
        let mut quiet = recap(&[]);
        quiet.top_genres.clear();
        quiet.episodes_watched = 0;
        for layout in [Layout::Story, Layout::Preview] {
            render(&quiet, Some("ana"), vec![], Language::En, layout).unwrap();
        }
    }

    #[test]
    fn a_hostile_title_or_a_broken_poster_does_not_break_the_card() {
        let recap = recap(&[r#"</text><image href="/etc/passwd"/> & "x" <b>"#]);
        let broken = vec![Some((b"not a jpeg".to_vec(), "image/jpeg"))];
        render(&recap, None, broken, Language::En, Layout::Story).unwrap();
        let svg = story(&recap, None, &[], &words(Language::En));
        assert!(!svg.contains("<image"), "a title must not become markup");
    }

    #[test]
    fn only_the_posters_handed_over_can_be_drawn() {
        let resolver = poster_resolver(vec![Some((vec![1], "image/png")), None]);
        let resolvers = usvg::Resolvers::default();
        let options = usvg::Options::default();
        let resolve = |href: &str| (resolver.resolve_string)(href, &options, &resolvers);
        assert!(resolve("poster:0").is_some());
        for href in [
            "poster:1",
            "poster:2",
            "/etc/passwd",
            "https://example.com/a.png",
        ] {
            assert!(resolve(href).is_none(), "{href}");
        }
    }

    #[test]
    fn long_titles_are_cut_and_short_ones_are_not() {
        assert_eq!(fitted("Andor", 900.0, 58.0), "Andor");
        let long = fitted(&"A Very Long Title ".repeat(10), 900.0, 58.0);
        assert!(long.ends_with('…') && long.chars().count() < 40, "{long}");
    }

    #[test]
    fn numbers_are_grouped_as_the_language_does() {
        assert_eq!(grouped(0, '.'), "0");
        assert_eq!(grouped(999, '.'), "999");
        assert_eq!(grouped(1482, '.'), "1.482");
        assert_eq!(grouped(1_234_567, ','), "1,234,567");
    }
}
