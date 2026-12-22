//! What every picture people share is drawn with.
//!
//! A card is an SVG drawn by `resvg`, with its two fonts compiled in and its
//! pictures handed over as bytes. The renderer can reach neither the disk nor
//! the network: `picture_resolver` answers for every image address and knows
//! only the pictures it was given.

use std::sync::{Arc, LazyLock};

use resvg::{tiny_skia, usvg};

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

pub(crate) const DISPLAY: &str = r#"font-family="Inter Display" font-weight="800""#;
pub(crate) const TEXT: &str = r#"font-family="Inter" font-weight="600""#;

/// A picture and the content type it was stored with.
pub type Picture = (Vec<u8>, &'static str);

/// Draw a card as a PNG, `poster:N` in it being the N-th picture. CPU-bound:
/// call it off the async workers.
pub(crate) fn paint(svg: &str, pictures: Vec<Option<Picture>>) -> anyhow::Result<Vec<u8>> {
    let resolvers = usvg::Resolvers {
        image_href: picture_resolver(pictures),
        font: &*FONTS,
    };
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default(), &resolvers)?;
    let size = tree.size().to_int_size();
    let mut pixmap = tiny_skia::Pixmap::new(size.width(), size.height())
        .ok_or_else(|| anyhow::anyhow!("the card has no size"))?;
    resvg::render(&tree, tiny_skia::Transform::default(), &mut pixmap.as_mut());
    Ok(pixmap.encode_png()?)
}

/// Resolve `poster:N` to the picture handed over, and nothing else to anything.
fn picture_resolver(pictures: Vec<Option<Picture>>) -> usvg::ImageHrefResolver<'static> {
    let pictures: Vec<Option<usvg::ImageKind>> = pictures
        .into_iter()
        .map(|picture| {
            let (bytes, content_type) = picture?;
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
            pictures.get(index)?.clone()
        }),
    }
}

pub(crate) fn background(width: u32, height: u32) -> String {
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

/// Cut a line to `width`, by a rough width per character.
///
/// SVG text does not wrap or clip, so a long title would run off the card. The
/// estimate only has to err on the wide side.
pub(crate) fn fitted(text: &str, width: f32, size: f32) -> String {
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

/// Break a line in two at a space when it does not fit in one; what is left over
/// is cut.
pub(crate) fn wrapped(text: &str, width: f32, size: f32) -> Vec<String> {
    let mut first = String::new();
    for word in text.split_whitespace() {
        let longer = if first.is_empty() {
            word.to_string()
        } else {
            format!("{first} {word}")
        };
        if fitted(&longer, width, size) != longer {
            break;
        }
        first = longer;
    }
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let rest = line[first.len()..].trim_start();
    if first.is_empty() || rest.is_empty() {
        return vec![fitted(&line, width, size)];
    }
    let second = fitted(rest, width, size);
    vec![first, second]
}

/// Whether the fonts have the letters for this. They cover Latin, Greek and
/// Cyrillic; one that covers the scripts of East Asia is larger than the rest
/// of the program, for 7 of the 30,000 episode names people track here. A card
/// leaves such a name out and lets the picture say it.
pub(crate) fn drawable(text: &str) -> bool {
    !text.chars().any(|character| {
        matches!(character, '\u{590}'..='\u{1DFF}' | '\u{2E80}'..='\u{FAFF}' | '\u{FE00}'..='\u{FFEF}')
            || character > '\u{FFFF}'
    })
}

#[cfg(test)]
/// Width and height from a PNG's header.
pub(crate) fn dimensions(png: &[u8]) -> (u32, u32) {
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    let number = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
    (number(16), number(20))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_pictures_handed_over_can_be_drawn() {
        let resolver = picture_resolver(vec![Some((vec![1], "image/png")), None]);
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
    fn a_title_too_long_for_a_line_goes_on_to_a_second() {
        assert_eq!(wrapped("Andor", 900.0, 72.0), ["Andor"]);
        assert_eq!(
            wrapped("Frieren: Beyond Journey's End", 900.0, 72.0).join(" "),
            "Frieren: Beyond Journey's End"
        );
        let cut = wrapped(&"Very Long Title ".repeat(12), 900.0, 72.0);
        assert!(cut.len() == 2 && cut[1].ends_with('…'), "{cut:?}");
        assert_eq!(wrapped(&"a".repeat(200), 900.0, 72.0).len(), 1);
        assert_eq!(wrapped("", 900.0, 72.0), [""]);
    }

    #[test]
    fn names_the_fonts_have_no_letters_for_are_recognised() {
        for text in ["Pokémon – Ălă țară", "Ναυσικά", "Сталкер", "½ ★ “x”…"]
        {
            assert!(drawable(text), "{text}");
        }
        for text in ["ソードアート", "오징어 게임", "三体", "مسلسل", "ok 🎬"] {
            assert!(!drawable(text), "{text}");
        }
    }
}
