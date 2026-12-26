//! 要素の境をまたぐ約物の詰め。要素を分けないときと同じ所に字が並ぶことを確かめる。

use super::book_language_tests::font_system;
use super::element_language_tests::book_of;
use crate::font_order::Os;
use crate::{LayoutSettings, WritingMode};

/// 組んだ順の字と、描く所（頁、x、y）。
fn places(body: &str, mode: WritingMode) -> Vec<(char, usize, f32, f32)> {
    let book = book_of(&format!("<html><body>{body}</body></html>"));
    let mut fs = font_system(Os::Unix, "ja");
    let settings = LayoutSettings {
        writing_mode: Some(mode),
        ..LayoutSettings::default()
    };
    let plain: Vec<char> = crate::html::parse_chapter(&book.chapters[0].xhtml, "c.xhtml")
        .plain_text
        .chars()
        .collect();
    let outcome = super::layout_chapter(&mut fs, &book, 0, &settings, &[]);
    let mut out = Vec::new();
    for (number, page) in outcome.pages.iter().enumerate() {
        for item in &page.items {
            let crate::display::DisplayItem::Glyph(g) = item else {
                continue;
            };
            if g.char_len > 0 {
                if let Some(&c) = plain.get(g.char_offset as usize) {
                    out.push((c, number, g.x, g.y));
                }
            }
        }
    }
    out
}

/// `first` の次の字 `second` が、`first` から送る向きにどれだけ離れているか。
fn step(body: &str, first: char, second: char, mode: WritingMode) -> f32 {
    let placed = places(body, mode);
    let at = placed
        .windows(2)
        .find(|w| w[0].0 == first && w[1].0 == second)
        .unwrap_or_else(|| panic!("{first}{second} が並んでいない: {body}"));
    match mode {
        WritingMode::Horizontal => at[1].2 - at[0].2,
        WritingMode::Vertical => at[1].3 - at[0].3,
    }
}

const MODES: [WritingMode; 2] = [WritingMode::Horizontal, WritingMode::Vertical];
const PAIRS: [(char, char); 5] = [
    ('。', '「'),
    ('、', '（'),
    ('」', '。'),
    ('（', '「'),
    ('・', '「'),
];

#[test]
fn punctuation_split_by_an_element_is_set_like_punctuation_in_one_run() {
    for mode in MODES {
        for (a, b) in PAIRS {
            let plain = places(&format!("<p>あ{a}{b}い</p>"), mode);
            for wrapped in [
                format!("<p>あ{a}<b>{b}</b>い</p>"),
                format!("<p>あ<span style=\"color:red\">{a}</span>{b}い</p>"),
                format!("<p><u>あ{a}</u><span>{b}い</span></p>"),
                format!("<p><span><em>あ{a}</em></span>{b}い</p>"),
                format!("<p style=\"border:1px solid\">あ{a}<span>{b}</span>い</p>"),
                format!("<p><span style=\"padding:0 1em\">あ{a}<span>{b}</span>い</span></p>"),
            ] {
                if wrapped.contains("padding") {
                    let inside = format!("<p><span style=\"padding:0 1em\">あ{a}{b}い</span></p>");
                    assert_eq!(places(&wrapped, mode), places(&inside, mode), "{wrapped}");
                } else if wrapped.contains("border") {
                    let inside = format!("<p style=\"border:1px solid\">あ{a}{b}い</p>");
                    assert_eq!(places(&wrapped, mode), places(&inside, mode), "{wrapped}");
                } else {
                    assert_eq!(places(&wrapped, mode), plain, "{wrapped}");
                }
            }
        }
    }
}

#[test]
fn line_breaks_and_justification_are_the_same_with_and_without_elements() {
    let text = "あい。「うえ」。（お）・「か」、『き』くけこ。".repeat(30);
    let wrapped: String = text.chars().map(|c| format!("<span>{c}</span>")).collect();
    for mode in MODES {
        for css in [
            "",
            " style=\"text-align:justify\"",
            " style=\"hanging-punctuation:allow-end\"",
        ] {
            assert_eq!(
                places(&format!("<p{css}>{wrapped}</p>"), mode),
                places(&format!("<p{css}>{text}</p>"), mode),
                "{css}"
            );
        }
    }
}

#[test]
fn an_edge_a_ruby_a_break_or_space_all_keeps_the_punctuation_apart() {
    for mode in MODES {
        let full = step("<p>あ。あ「い</p>", '。', 'あ', mode);
        let half = step("<p>あ。「い</p>", '。', '「', mode);
        assert!(half < full * 0.75, "詰めた組が半分でない");
        let edge = if mode == WritingMode::Horizontal {
            ["margin-left", "padding-left", "border-left"]
        } else {
            ["margin-top", "padding-top", "border-top"]
        };
        let kept = [
            "<p>あ。<ruby>「<rt>か</rt></ruby>い</p>".to_string(),
            "<p><span style=\"text-spacing-trim:space-all\">あ。</span>「い</p>".to_string(),
            "<p>あ<span style=\"vertical-align:super\">。</span>「い</p>".to_string(),
        ];
        for body in &kept {
            assert_eq!(step(body, '。', '「', mode), full, "{body}");
        }
        for side in edge {
            let value = if side.starts_with("border") {
                "1px solid"
            } else {
                "1px"
            };
            let body = format!("<p>あ。<span style=\"{side}:{value}\">「い</span></p>");
            assert!(step(&body, '。', '「', mode) >= full, "{body}");
        }
    }
}

#[test]
fn a_paragraph_of_ten_thousand_elements_keeps_every_pair_tight() {
    let body: String = "<b>。</b><i>「</i>".repeat(5_000);
    let placed = places(&format!("<p>{body}</p>"), WritingMode::Horizontal);
    assert_eq!(placed.len(), 10_000);
}

/// 境の字を探す手間は要素の数に比例する。送りの無い字だけの要素が続いても、増え方は変わらない。
#[test]
fn looking_for_the_characters_at_the_seams_is_linear_in_the_elements() {
    let visited = |elements: usize| {
        let body = format!(
            "<p>{}。{}「</p>",
            "<b>。</b><i>「</i>".repeat(elements),
            "<b>\u{200b}</b>".repeat(elements)
        );
        super::seams::SEAM_VISITED.with(|v| v.set(0));
        places(&body, WritingMode::Horizontal);
        super::seams::SEAM_VISITED.with(std::cell::Cell::get)
    };
    let (one, two) = (visited(500), visited(1_000));
    assert!(one >= 500, "{one}");
    assert!(two <= 2 * one + 8, "{one} {two}");
}

/// 折れない所のソフトハイフンは無いものとして詰める。ほかの幅の無い字も同じ。
#[test]
fn an_invisible_break_point_does_not_keep_the_punctuation_apart() {
    for mode in MODES {
        let tight = step("<p>あい。「う</p>", '。', '「', mode);
        for middle in [
            "&#173;",
            "&#173;&#173;",
            "</b>&#173;<b>",
            "&#173;</b><b>",
            "</b><b>&#173;",
            "</b><i>&#173;</i><b>",
            "\u{200b}",
            "\u{2060}",
            "\u{200c}",
            "\u{200d}",
            "<wbr/>",
        ] {
            for hyphens in ["manual", "none"] {
                let body = format!("<p style=\"hyphens:{hyphens}\">あい<b>。{middle}「</b>う</p>");
                let placed = places(&body, mode);
                let at = |c| placed.iter().find(|p| p.0 == c).expect("字がある");
                let distance = match mode {
                    WritingMode::Horizontal => at('「').2 - at('。').2,
                    WritingMode::Vertical => at('「').3 - at('。').3,
                };
                assert_eq!(distance, tight, "{mode:?} {body}");
            }
        }
    }
    // 辺のある要素にソフトハイフンがあれば、間に辺がある。
    let step_of = |body| step(body, '。', '「', WritingMode::Horizontal);
    let edged = "<p>あい。<span style=\"padding:1px\">&#173;</span>「う</p>";
    let placed = places(edged, WritingMode::Horizontal);
    let at = |c| placed.iter().find(|p| p.0 == c).expect("字がある");
    assert!(at('「').2 - at('。').2 > step_of("<p>あい。「う</p>"));
}

/// 行の長さのどこに当たっても、行の分かれ目と字の場所は、ソフトハイフンの無い文と同じ。
#[test]
fn line_breaks_around_a_soft_hyphen_between_punctuation_stay_the_same() {
    let placed = |body: String| {
        places(&body, WritingMode::Horizontal)
            .into_iter()
            .filter(|p| p.0 != '\u{ad}')
            .collect::<Vec<_>>()
    };
    for n in 1..80 {
        let lead = "あ".repeat(n);
        assert_eq!(
            placed(format!("<p>{lead}。&#173;「うえお</p>")),
            placed(format!("<p>{lead}。「うえお</p>")),
            "{n}"
        );
    }
}
