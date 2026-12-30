//! In vertical text the dots and lines of a mark run along the column, seen
//! in the images of the glyphs that are drawn.

use hayate_kumihan::{display::GlyphOrientation, Book, Engine, Item, LayoutSettings, WritingMode};

const SERIF: &[u8] = include_bytes!("../../kumihan/tests/fonts/HayateTestSerif.ttf");
const DASH: &[u8] = include_bytes!("../../kumihan/tests/fonts/HayateTestDash.ttf");
const LOCL: &[u8] = include_bytes!("../../kumihan/tests/fonts/HayateTestLocl.ttf");
const CONTEXT_VERT: &[u8] =
    include_bytes!("../../kumihan/tests/fonts/HayateTestLoclContextVert.ttf");
const NO_VERT: &[u8] = include_bytes!("../../kumihan/tests/fonts/HayateTestLoclNoVert.ttf");

/// Marks whose ink is longer along the column than across it.
const MARKS: [char; 10] = [
    '\u{2025}', '\u{2026}', '\u{22ef}', '\u{2014}', '\u{2015}', '\u{2500}', '\u{2501}', '\u{30fc}',
    '\u{ff1d}', '\u{ff1b}',
];

/// The ink of one drawn mark: its size, and where its middle is across the
/// column, from the middle of the cell, in font sizes.
#[derive(Debug)]
struct Ink {
    mark: char,
    width: u32,
    height: u32,
    across: f32,
}

/// Lays out the paragraphs vertically with `font` first, draws every page, and
/// returns the ink of each mark in reading order.
fn draw(font: &[u8], paragraphs: &[String], css: &str) -> Vec<Ink> {
    let mut engine = Engine::builder().system_fonts(false).build();
    let family = engine
        .load_user_font_bytes(font)
        .expect("test font")
        .families
        .remove(0);
    // A character that `font` does not have comes from one of these.
    for other in [DASH, LOCL, SERIF] {
        engine.load_user_font_bytes(other).expect("test font");
    }
    let body: String = paragraphs.iter().map(|p| format!("<p>{p}</p>")).collect();
    // 章の `<style>` が効くように、HTML から本を作る。
    let html = format!("<html><head><style>{css}</style></head><body>{body}</body></html>");
    let book = Book::from_html(&html, "t").expect("book");
    let mut settings = LayoutSettings::default();
    settings.writing_mode = Some(WritingMode::Vertical);
    settings.font_family = family;
    let layout = engine
        .session(book)
        .expect("session")
        .layout(&settings)
        .expect("layout");
    let scale = 2.0;
    let mut inks = Vec::new();
    for page in &layout.pages {
        let fonts = page.fonts().expect("the fonts of the page");
        for g in page
            .items()
            .filter_map(|item| match item {
                Item::Glyphs(run) => Some(run),
                _ => None,
            })
            .flat_map(|run| run.glyphs())
        {
            let mark = g.source_char();
            if !MARKS.contains(&mark) {
                continue;
            }
            // The image the renderer draws for the glyph, turned as it is drawn.
            let image = fonts
                .glyph_image(g, scale)
                .expect("glyph image")
                .unwrap_or_else(|| panic!("nothing is drawn for {mark} in {body}"));
            let (width, height) = match g.orientation() {
                GlyphOrientation::Sideways => (image.height, image.width),
                _ => (image.width, image.height),
            };
            let middle = (g.image_position(&image).x + width as f32 / 2.0) / scale;
            let cell = g.cell();
            inks.push(Ink {
                mark,
                width,
                height,
                across: (middle - (cell.x + cell.width / 2.0)) / g.font_size(),
            });
        }
    }
    inks
}

fn marks_in(paragraphs: &[String]) -> usize {
    paragraphs
        .iter()
        .flat_map(|p| p.chars())
        .filter(|c| MARKS.contains(c))
        .count()
}

/// Every mark beside every kind of neighbour, in every style.
#[test]
fn marks_run_along_the_column_beside_any_neighbour() {
    const BEFORE: [&str; 14] = [
        "",
        "あ",
        "そして",
        "door",
        "OK",
        "α",
        "д",
        "12",
        "1234",
        "。",
        "「",
        "）",
        "door ",
        "あ ",
    ];
    const AFTER: [&str; 12] = [
        "",
        "と",
        "then",
        " it",
        "34",
        "1234",
        "。",
        "」",
        "）",
        "（",
        "あああ",
        "OK",
    ];
    const AROUND: [(&str, &str); 6] = [
        ("", ""),
        ("<em>", "</em>"),
        ("<b>", "</b>"),
        ("<ruby>", "<rt>あ</rt></ruby>"),
        ("<span class=\"s\">", "</span>"),
        ("<span class=\"c\">", "</span>"),
    ];
    let css = "em { text-emphasis: sesame; } .s { letter-spacing: 0.3em; } \
               .c { font-variant: small-caps; }";
    for (name, font) in [
        ("locl", LOCL),
        ("no vert", NO_VERT),
        ("dash", DASH),
        ("serif", SERIF),
    ] {
        for mark in [
            "\u{2026}",
            "\u{2026}\u{2026}",
            "\u{2025}",
            "\u{22ef}",
            "\u{2014}",
            "\u{2014}\u{2014}",
            "\u{2015}\u{2015}",
            "\u{2500}\u{2500}",
            "\u{2501}",
            "\u{30fc}",
            "\u{ff1d}",
        ] {
            let mut paragraphs = Vec::new();
            for before in BEFORE {
                for after in AFTER {
                    paragraphs.push(format!("{before}{mark}{after}"));
                }
                for (open, close) in AROUND {
                    paragraphs.push(format!("{open}{before}{close}{mark}と"));
                    paragraphs.push(format!("{before}{open}{mark}{close}と"));
                }
            }
            let inks = draw(font, &paragraphs, css);
            assert!(inks.len() >= paragraphs.len(), "{name} {mark}");
            for (i, ink) in inks.iter().enumerate() {
                assert!(
                    ink.width < ink.height,
                    "{name}: mark {i} of {} lies across the column: {ink:?}",
                    ink.mark
                );
            }
        }
    }
}

/// A single leader that follows Latin text sits on its baseline, as in
/// horizontal text; the others sit in the middle of the column.
#[test]
fn a_leader_after_latin_text_keeps_the_baseline() {
    let baseline = [
        "then\u{2026} it",
        "<em>then</em>\u{2026} it",
        "<b>then</b>\u{2026}と",
        "door\u{2026}と",
        "OK\u{2026}。",
        "OK\u{2026}」",
        "OK\u{2026}（",
        "\u{2026}and",
        "α\u{2026}と",
        "д\u{2026}と",
    ];
    let middle = [
        "あ\u{2026}い",
        "そして\u{2026}then",
        "door\u{2026}\u{2026}と",
        "\u{2026}\u{2026}",
        "「\u{2026}」",
        "残り\u{2026}",
        "あ\u{22ef}い",
        "あ\u{2025}い",
    ];
    for (texts, on_baseline) in [(&baseline[..], true), (&middle[..], false)] {
        for text in texts {
            let paragraphs = vec![(*text).to_string()];
            let inks = draw(LOCL, &paragraphs, "");
            assert_eq!(inks.len(), marks_in(&paragraphs), "{text}");
            for ink in inks {
                // The baseline is on the left of a turned glyph.
                if on_baseline {
                    assert!(ink.across < -0.2, "{text}: {ink:?}");
                } else {
                    assert!(ink.across.abs() < 0.1, "{text}: {ink:?}");
                }
            }
        }
    }
}

/// A mark that only the Chinese language of the font has a vertical form for is
/// turned in text of no such language.
#[test]
fn a_vertical_form_of_another_language_is_not_used() {
    let inks = draw(LOCL, &["あ\u{ff1b}い".to_string()], "");
    // The turned semicolon has its two dots side by side.
    assert!(
        matches!(inks.as_slice(), [ink] if ink.width > ink.height),
        "{inks:?}"
    );
}

/// ソースの改行と字下げ、タブは本文の字の位置に数えない。あっても、記号の前後の字を取り違えない。
#[test]
fn line_breaks_and_tabs_in_the_source_do_not_move_marks() {
    let pre = "p { white-space: pre-wrap; }";
    let cases = [
        (
            "Open the\n      door\u{2026}と言った",
            "Open the door\u{2026}と言った",
            "",
        ),
        (
            "Open the\r\n\tdoor\u{2026}と",
            "Open the door\u{2026}と",
            "",
        ),
        (
            "Open\tthe\n\n\tdoor\u{2026}と",
            "Open the door\u{2026}と",
            "",
        ),
        (
            "\n      Open the door\u{2026}と",
            "Open the door\u{2026}と",
            "",
        ),
        (
            "then\n      <em>and</em>\u{2026} it",
            "then <em>and</em>\u{2026} it",
            "",
        ),
        (
            "あ\n\n\n      <em>then</em>\u{2026}と",
            "あ <em>then</em>\u{2026}と",
            "",
        ),
        (
            "<ruby>扉<rt>と</rt></ruby>\n      door\u{2026}と",
            "<ruby>扉<rt>と</rt></ruby> door\u{2026}と",
            "",
        ),
        ("ab\n      cd\n      a\u{2014}b", "ab cd a\u{2014}b", ""),
        (
            "ab\n      cd\n      1990\u{2014}2000",
            "ab cd 1990\u{2014}2000",
            "",
        ),
        ("あ\n\t\u{2014}\u{2014}\n\tい", "あ \u{2014}\u{2014} い", ""),
        (
            "あ\n\tい\n\tう\u{2026}\u{2026}え",
            "あいう\u{2026}\u{2026}え",
            "",
        ),
        (
            "ab\n      cd\n      door\u{2026}\u{2026}と",
            "ab cd door\u{2026}\u{2026}と",
            "",
        ),
        ("abc\ndef\n\tdoor\u{2026}と", "abc def door\u{2026}と", pre),
        (
            "abc\r\ndef\r\n  door\u{2026}と",
            "abc def door\u{2026}と",
            "p { white-space: pre; }",
        ),
    ];
    for (broken, one_line, css) in cases {
        let across = |text: &str, css: &str| -> Vec<i32> {
            let paragraphs = vec![text.to_string()];
            let inks = draw(LOCL, &paragraphs, css);
            // つながる二重のダッシュは、一つの墨になる。
            assert!(
                !inks.is_empty() && inks.len() <= marks_in(&paragraphs),
                "{text}"
            );
            inks.iter()
                .map(|ink| (ink.across * 20.0).round() as i32)
                .collect()
        };
        assert_eq!(across(broken, css), across(one_line, ""), "{broken:?}");
    }
}

/// 縦用の字形を 1 対 1 でない置き換えで出す字体では、整形が選んだ字形をそのまま立てる
/// （もう一度回すと、列を横切る）。
#[test]
fn a_contextual_vertical_form_is_not_turned_again() {
    let paragraphs = vec!["あ\u{2026}い".to_string(), "あ\u{2025}い".to_string()];
    let inks = draw(CONTEXT_VERT, &paragraphs, "");
    assert_eq!(inks.len(), 2);
    for ink in inks {
        assert!(ink.width < ink.height, "{ink:?}");
    }
}

/// `::first-letter` の区間は大文字で組まないので、大文字にすると増える字があっても、後ろの字の
/// 位置はずれない。
#[test]
fn a_first_letter_that_would_grow_does_not_move_marks() {
    let css = "p { font-variant: small-caps; } p::first-letter { color: black; }";
    let inks = draw(LOCL, &["\u{df} door\u{2026}\u{3068}".to_string()], css);
    assert!(
        matches!(inks.as_slice(), [ink] if ink.across < -0.2),
        "{inks:?}"
    );
}

/// `::before` の中の改行と、字の数が変わる `text-transform` があっても、欧文の後の「…」は基線に付く。
#[test]
fn generated_text_keeps_the_marks_after_latin_text_on_the_baseline() {
    for css in [
        "p::before { content: 'ab\\A door\u{2026}'; white-space: pre; }",
        "p::before { content: '\u{df} door\u{2026}'; text-transform: uppercase; }",
    ] {
        let inks = draw(LOCL, &["\u{3068}".to_string()], css);
        assert!(
            matches!(inks.as_slice(), [ink] if ink.across < -0.2),
            "{css}: {inks:?}"
        );
    }
}
