//! The picture somebody sends of one film, series or episode.
//!
//! Portrait, the size of a story, with the poster or the episode's own still.
//! It carries the member's rating when they gave one, which is what makes it
//! theirs, and no name: whoever receives it knows who sent it.

use std::fmt::Write;

use crate::routes::title_pages::{escape, Language};
use crate::services::share_card::{
    background, drawable, fitted, paint, wrapped, Picture, DISPLAY, TEXT,
};

/// What the member is saying by sending it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Occasion {
    Watched,
    Watching,
    Planned,
}

impl Occasion {
    /// Dropped and paused say nothing: nobody asked for that to be announced.
    pub fn from_status(status: Option<&str>) -> Option<Self> {
        match status? {
            "completed" => Some(Self::Watched),
            "watching" => Some(Self::Watching),
            "plan_to_watch" => Some(Self::Planned),
            _ => None,
        }
    }

    fn words(self, language: Language) -> &'static str {
        match (self, language) {
            (Self::Watched, Language::Ro) => "Am văzut",
            (Self::Watched, Language::En) => "Watched",
            (Self::Watching, Language::Ro) => "Mă uit la",
            (Self::Watching, Language::En) => "Watching",
            (Self::Planned, Language::Ro) => "Vreau să văd",
            (Self::Planned, Language::En) => "Want to watch",
        }
    }
}

pub struct TitleCard {
    pub occasion: Option<Occasion>,
    /// The series, over an episode's name.
    pub series: Option<String>,
    pub title: String,
    pub facts: Vec<String>,
    pub rating: Option<i16>,
    /// An episode's still is wide; a poster is tall.
    pub wide: bool,
}

/// Render the card as a PNG. CPU-bound: call it off the async workers.
pub fn render(
    card: &TitleCard,
    picture: Option<Picture>,
    language: Language,
) -> anyhow::Result<Vec<u8>> {
    paint(&svg(card, picture.is_some(), language), vec![picture])
}

fn svg(card: &TitleCard, pictured: bool, language: Language) -> String {
    // As on the recap, the top and bottom 250 pixels are left to Instagram.
    let (width, height, top) = if card.wide {
        (920, 518, 540)
    } else {
        (590, 885, 340)
    };
    let left = (1080 - width) / 2;
    let mut svg = background(1080, 1920);
    let mut line = |text: &str, y: i32, size: i32, font: &str, colour: &str| {
        let _ = write!(
            svg,
            r#"<text x="540" y="{y}" font-size="{size}" text-anchor="middle" {font} fill="{colour}">{}</text>"#,
            escape(text)
        );
    };
    const LAVENDER: &str = "#c4b5fd";
    const WHITE: &str = "#fff";

    if let Some(occasion) = card.occasion {
        line(occasion.words(language), top - 44, 46, TEXT, LAVENDER);
    }

    let mut y = top + height + 50;
    for (text, size, lines_of, font, colour) in [
        (card.series.as_deref(), 44, 1, TEXT, LAVENDER),
        (Some(card.title.as_str()), 72, 2, DISPLAY, WHITE),
    ] {
        let Some(text) = text.filter(|text| drawable(text)) else {
            continue;
        };
        // A long title is set smaller before it takes a second line.
        let size = if lines_of == 2 && fitted(text, 920.0, size as f32) != text {
            58
        } else {
            size
        };
        let lines = if lines_of == 2 {
            wrapped(text, 920.0, size as f32)
        } else {
            vec![fitted(text, 920.0, size as f32)]
        };
        for text in lines {
            y += size;
            line(&text, y, size, font, colour);
            y += size / 6;
        }
        y += 8;
    }
    let facts = card.facts.join("  ·  ");
    if !facts.is_empty() {
        y += 44;
        line(&fitted(&facts, 920.0, 34.0), y, 34, TEXT, "#e9d5ff");
    }
    if let Some(rating) = card.rating {
        y += 88;
        // Star, number and "/10", centred together: a digit is about 0.62 em.
        let number = rating.to_string();
        let number_width = 45 * number.len() as i32;
        let start = 540 - (64 + 16 + number_width + 8 + 62) / 2;
        let _ = write!(
            svg,
            r##"<path transform="translate({start} {}) scale(2.667)" fill="#fbbf24" d="M12 1.5l3.2 6.6 7.3 1-5.3 5.1 1.3 7.2L12 18l-6.5 3.4 1.3-7.2L1.5 9.1l7.3-1z"/>
<text x="{}" y="{y}" font-size="72" {DISPLAY} fill="#fff">{number}<tspan dx="8" font-size="38" fill="{LAVENDER}">/10</tspan></text>"##,
            y - 58,
            start + 80,
        );
    }

    let _ = write!(
        svg,
        r##"<rect x="{}" y="{}" width="{width}" height="{height}" rx="36" fill="#000" fill-opacity="0.35"/>
<clipPath id="frame"><rect x="{left}" y="{top}" width="{width}" height="{height}" rx="36"/></clipPath>
<rect x="{left}" y="{top}" width="{width}" height="{height}" rx="36" fill="#4c1d95"/>"##,
        left + 12,
        top + 18,
    );
    if pictured {
        let _ = write!(
            svg,
            r#"<image href="poster:0" x="{left}" y="{top}" width="{width}" height="{height}" preserveAspectRatio="xMidYMid slice" clip-path="url(#frame)"/>"#
        );
    }
    let _ = write!(
        svg,
        r##"<rect x="380" y="1624" width="320" height="76" rx="38" fill="#fff" fill-opacity="0.14"/>
<text x="540" y="1674" font-size="34" text-anchor="middle" {TEXT} fill="#fff">vazute.com</text></svg>"##
    );
    svg
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::share_card::dimensions;

    fn card(title: &str) -> TitleCard {
        TitleCard {
            occasion: Some(Occasion::Watched),
            series: None,
            title: title.to_string(),
            facts: vec!["2023".into(), "Anime".into(), "Drama".into()],
            rating: Some(9),
            wide: false,
        }
    }

    #[test]
    fn a_title_and_an_episode_draw_at_story_size() {
        let episode = TitleCard {
            series: Some("Frieren".into()),
            rating: None,
            wide: true,
            ..card("The Journey's End")
        };
        for card in [card("Frieren: Beyond Journey's End"), episode] {
            let png = render(&card, None, Language::Ro).unwrap();
            assert_eq!(dimensions(&png), (1080, 1920));
        }
    }

    #[test]
    fn a_hostile_title_does_not_become_markup() {
        let svg = svg(
            &card(r#"</text><image href="/etc/passwd"/>"#),
            false,
            Language::En,
        );
        assert!(!svg.contains("<image"));
        render(
            &card("&amp; <b>"),
            Some((b"broken".to_vec(), "image/jpeg")),
            Language::En,
        )
        .unwrap();
    }

    #[test]
    fn a_name_the_fonts_cannot_draw_is_left_to_the_picture() {
        let svg = svg(&card("葬送のフリーレン"), true, Language::En);
        assert!(!svg.contains('葬') && svg.contains("poster:0") && svg.contains("2023"));
    }

    #[test]
    fn the_longest_card_ends_above_the_address() {
        let mut long = card(&"Very Long Title ".repeat(8));
        long.rating = Some(10);
        for (series, wide) in [(None, false), (Some("A Series".to_string()), true)] {
            long.series = series;
            long.wide = wide;
            let svg = svg(&long, true, Language::En);
            let lowest = svg
                .split(r#" y=""#)
                .filter_map(|part| part.split('"').next()?.parse::<i32>().ok())
                .filter(|y| *y != 1624 && *y != 1674)
                .max()
                .unwrap();
            assert!(lowest <= 1600, "text at {lowest} runs into the address");
        }
    }

    #[test]
    fn only_what_a_member_would_announce_is_announced() {
        assert_eq!(
            Occasion::from_status(Some("completed")),
            Some(Occasion::Watched)
        );
        for quiet in [None, Some("dropped"), Some("on_hold")] {
            assert_eq!(Occasion::from_status(quiet), None);
        }
    }
}
