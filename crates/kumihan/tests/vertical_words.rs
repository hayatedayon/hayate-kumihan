//! 縦組みで横倒しにする欧文の語は、横組みと同じに、語の途中で分けない。分けるのは、ハイフンを
//! 描く分ける所か、1 行より長い語の字の間だけ。
#![cfg(feature = "epub")]

mod common;

use common::{epub_bytes, xhtml, EpubItem};
use hayate_kumihan::{
    formats::Format, ChapterRange, DisplayItem, Engine, GlyphPlacement, LayoutSettings,
    OpenOptions, Page, TextRange,
};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);

fn lay(body: &str, lang: &str, height: f32) -> Vec<Page> {
    let head = "<style>html{writing-mode:vertical-rl} a{color:#00c}</style>";
    let item = |id, href, media| EpubItem { id, href, media };
    let bytes = epub_bytes(
        "t",
        &[
            item("c", "c.xhtml", "application/xhtml+xml"),
            item("d", "d.xhtml", "application/xhtml+xml"),
        ],
        &["c", "d"],
        &[
            (
                "c.xhtml",
                xhtml(head, &format!(r#"<div lang="{lang}">{body}</div>"#)).into_bytes(),
            ),
            ("d.xhtml", xhtml("", "<p>先</p>").into_bytes()),
        ],
    );
    let book = OpenOptions::default()
        .open_bytes(&bytes, Format::Epub)
        .unwrap();
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    settings.font_size = 20.0;
    settings.page_width = 800.0;
    settings.page_height = height;
    settings.margin = Some(10.0);
    let mut session = engine.session(book).unwrap();
    session.layout(&settings).unwrap().pages
}

fn glyphs(page: &Page) -> impl Iterator<Item = &GlyphPlacement> {
    page.items().iter().filter_map(|i| match i {
        DisplayItem::Glyph(g) => Some(g),
        _ => None,
    })
}

/// 列（右から左）ごとの字。空白は落とす。
fn columns(pages: &[Page]) -> Vec<String> {
    let mut out = Vec::new();
    for page in pages {
        let mut cols: Vec<(i64, Vec<(f32, char)>)> = Vec::new();
        for g in glyphs(page) {
            let key = (g.cell().x * 2.0).round() as i64;
            match cols.iter_mut().find(|c| c.0 == key) {
                Some(c) => c.1.push((g.cell().y, g.source_char())),
                None => cols.push((key, vec![(g.cell().y, g.source_char())])),
            }
        }
        cols.sort_by_key(|c| -c.0);
        for (_, mut col) in cols {
            col.sort_by(|a, b| a.0.total_cmp(&b.0));
            out.push(col.into_iter().map(|c| c.1).filter(|&c| c != ' ').collect());
        }
    }
    // 2 章目（リンク先）の字は除く。
    assert_eq!(out.pop().as_deref(), Some("先"));
    out
}

/// 列の切れ目が `word` の途中に来ていれば、その列はハイフンで終わる。ハイフンを除いた字は本文と同じ。
fn assert_words_unbroken(cols: &[String], text: &str, words: &[&str], height: f32) {
    let mut joined = String::new();
    let mut ends = Vec::new();
    for col in cols {
        let body = col.strip_suffix('-').unwrap_or(col);
        joined.push_str(body);
        ends.push((joined.chars().count(), body.len() < col.len()));
    }
    assert_eq!(joined, text, "height {height} {cols:?}");
    for word in words {
        for (at, _) in text.match_indices(word) {
            let start = text[..at].chars().count();
            let end = start + word.chars().count();
            for &(cut, hyphen) in &ends {
                assert!(
                    cut <= start || cut >= end || hyphen,
                    "height {height}: {word} が途中で切れた {cols:?}"
                );
            }
        }
    }
}

// 語を分ける所は、同梱の英語の辞書で決まる。
#[cfg(feature = "hyphenation-en")]
#[test]
fn a_word_is_not_cut_between_letters() {
    let body = "<p>これは internationalization と communication の話です</p>";
    let text = "これはinternationalizationとcommunicationの話です";
    let words = ["internationalization", "communication"];
    let mut hyphenated = false;
    // 語は、行の長さより短い。
    for height in (240..520).step_by(7) {
        let height = height as f32;
        for lang in ["ja", "en"] {
            let cols = columns(&lay(body, lang, height));
            hyphenated |= cols.iter().any(|c| c.ends_with('-'));
            assert_words_unbroken(&cols, text, &words, height);
        }
    }
    assert!(hyphenated, "辞書の切れ目でも分かれる");
}

#[test]
fn hyphens_none_moves_the_whole_word() {
    let body = r#"<p style="hyphens:none">これは communication と internationalization です</p>"#;
    for height in (280..520).step_by(11) {
        let height = height as f32;
        let cols = columns(&lay(body, "ja", height));
        for word in ["communication", "internationalization"] {
            assert!(
                cols.iter().any(|c| c.contains(word)),
                "height {height} {cols:?}"
            );
        }
    }
}

#[test]
fn a_soft_hyphen_splits_and_draws_a_hyphen() {
    let body = "<p style=\"hyphens:manual\">これは commu\u{ad}nication です</p>";
    let split = (100..400)
        .step_by(5)
        .map(|h| columns(&lay(body, "ja", h as f32)))
        .filter(|cols| cols.iter().any(|c| c.ends_with("commu-")))
        .count();
    assert!(split > 0);
}

#[test]
fn a_word_longer_than_the_line_is_cut_between_letters() {
    let body = "<p>これは qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqq です</p>";
    let height = 200.0;
    let pages = lay(body, "ja", height);
    let text = columns(&pages).concat();
    assert_eq!(text, format!("これは{}です", "q".repeat(40)));
    for page in &pages {
        for g in glyphs(page) {
            assert!(g.cell().y + g.cell().height <= height + 0.5);
        }
    }
}

#[test]
fn break_all_and_anywhere_still_cut_words() {
    for style in ["word-break:break-all", "overflow-wrap:anywhere"] {
        let body = format!(
            r#"<p style="{style};hyphens:none">これはですから internationalization です</p>"#
        );
        let cut = (240..320).step_by(5).any(|h| {
            !columns(&lay(&body, "ja", h as f32))
                .iter()
                .any(|c| c.contains("internationalization"))
        });
        // `anywhere` は、語が 1 行に入るうちは語ごと送る。`break-all` は字の間で分ける。
        assert_eq!(cut, style.starts_with("word-break"), "{style}");
    }
}

#[test]
fn urls_digits_and_names_beside_japanese_keep_their_runs() {
    let body =
        "<p>詳しくは http://example.com/path を見てね。番号 1234567 と Alexander さんの話。</p>";
    let text = "詳しくはhttp://example.com/pathを見てね。番号1234567とAlexanderさんの話。";
    for height in (260..520).step_by(13) {
        let height = height as f32;
        let cols = columns(&lay(body, "ja", height));
        assert_words_unbroken(&cols, text, &["1234567", "Alexander"], height);
    }
}

#[test]
fn a_latin_ruby_base_is_kept_as_before() {
    let body = "<p>これは<ruby>communication<rt>コミュニケーション</rt></ruby>です</p>";
    for height in (300..520).step_by(17) {
        let cols = columns(&lay(body, "ja", height as f32));
        // ルビの字も同じ列に入るので、親の字だけを拾う。
        let base: String = cols
            .concat()
            .chars()
            .filter(|c| c.is_ascii_alphabetic())
            .collect();
        assert_eq!(base, "communication");
    }
}

#[test]
fn selection_and_link_rects_follow_a_split_word() {
    let body = r#"<p>これは <a href="d.xhtml">internationalization</a> です</p>"#;
    let mut split_seen = false;
    for height in (200..520).step_by(9) {
        let pages = lay(body, "ja", height as f32);
        for page in &pages {
            let word: Vec<&GlyphPlacement> = glyphs(page)
                .filter(|g| g.source_char().is_ascii_alphabetic())
                .collect();
            if word.is_empty() {
                continue;
            }
            let columns = word
                .iter()
                .map(|g| (g.cell().x * 2.0).round() as i64)
                .collect::<std::collections::BTreeSet<_>>();
            split_seen |= columns.len() > 1;
            let start = word.iter().map(|g| g.text_range().start()).min().unwrap();
            let end = word.iter().map(|g| g.text_range().end()).max().unwrap();
            let range = TextRange::new(start, end);
            let rects =
                page.rects_for_range(ChapterRange::new(page.range().chapter_index(), range));
            for areas in [rects, page.links().iter().map(|l| l.rect()).collect()] {
                assert_eq!(areas.len(), columns.len(), "height {height} {areas:?}");
                for g in &word {
                    let c = g.cell();
                    let (x, y) = (c.x + c.width / 2.0, c.y + c.height / 2.0);
                    assert!(
                        areas.iter().any(|r| x >= r.x
                            && x <= r.x + r.width
                            && y >= r.y
                            && y <= r.y + r.height),
                        "height {height} {areas:?}"
                    );
                }
            }
        }
    }
    assert!(split_seen);
}

/// 行末でハイフンで分けた語も、列ごとの行の範囲はその列の字で、ハイフンを押した位置はその列の中。
// 語を分ける所は、同梱の英語の辞書で決まる。
#[cfg(feature = "hyphenation-en")]
#[test]
fn lines_and_taps_follow_a_split_word() {
    let body = "<p>これは internationalization です</p>";
    let mut split_seen = false;
    for height in (200..520).step_by(9) {
        for page in &lay(body, "ja", height as f32) {
            for hyphen in glyphs(page).filter(|g| g.source_char() == '-') {
                split_seen = true;
                let c = hyphen.cell();
                let (x, y) = (c.x + c.width / 2.0, c.y + c.height / 2.0);
                let line = page.line_at_point(x, y).expect("line");
                let inside: Vec<&GlyphPlacement> = glyphs(page)
                    .filter(|g| g.source_char().is_ascii_alphabetic())
                    .filter(|g| (g.cell().x - c.x).abs() < 1.0)
                    .collect();
                let end = inside.iter().map(|g| g.text_range().end()).max().unwrap();
                assert_eq!(line.range().range().end(), end, "height {height}");
                let at = page.position_at_point(x, y).expect("position");
                assert_eq!(at.char_offset, end, "height {height}");
                // 行末のハイフンは本文の字を持たないので、次の行は同じ位置から始まる。
                let index = page.line_index_of(at).expect("index");
                if let Some(next) = page.lines().get(index) {
                    assert!(next.range().range().start() <= end, "height {height}");
                    let before = &page.lines()[index - 1];
                    assert_eq!(before.range().range().end(), next.range().range().start());
                }
            }
        }
    }
    assert!(split_seen);
}

// 語を分ける所は、同梱の英語の辞書で決まる。
#[cfg(feature = "hyphenation-en")]
#[test]
fn a_word_split_by_elements_breaks_like_the_whole_word() {
    let mut cut = false;
    for height in (120..400).step_by(20) {
        let whole = columns(&lay(
            "<p>あいうえお incomprehensibilities です</p>",
            "ja",
            height as f32,
        ));
        cut |= whole.iter().any(|c| c.ends_with('-'));
        for body in [
            "<p>あいうえお incompre<em>hensibili</em>ties です</p>",
            "<p>あいうえお in<span>com</span>pre<span>hen</span>sibilities です</p>",
        ] {
            let got = columns(&lay(body, "ja", height as f32));
            assert_eq!(got, whole, "{body} {height}");
        }
    }
    assert!(cut);
}

// 語を分ける所は、同梱の英語の辞書で決まる。
#[cfg(feature = "hyphenation-en")]
#[test]
fn a_hyphen_of_a_rotated_word_is_rotated_too() {
    let body =
        "<p style=\"hyphenate-character:'\u{2010}'\">あいうえお incomprehensibilities です</p>";
    let mut seen = false;
    for height in (120..400).step_by(20) {
        for page in lay(body, "ja", height as f32) {
            for g in glyphs(&page).filter(|g| g.source_char() == '\u{2010}') {
                seen = true;
                assert_eq!(
                    g.orientation(),
                    hayate_kumihan::display::GlyphOrientation::Sideways,
                    "{height}"
                );
            }
        }
    }
    assert!(seen);
}

#[test]
fn a_soft_hyphen_next_to_right_to_left_letters_keeps_the_text() {
    let body =
        "<p>あいうえお \u{5d0}\u{5d1}\u{5d2} incompre\u{ad}hensibilities \u{5d3}\u{5d4}です</p>";
    let mut marked = false;
    for height in (120..400).step_by(20) {
        let cols = columns(&lay(body, "ja", height as f32));
        marked |= cols.iter().any(|c| c.ends_with("incompre-"));
        let mut text: Vec<char> = cols.concat().chars().filter(|&c| c != '-').collect();
        let mut want: Vec<char> =
            "あいうえお\u{5d0}\u{5d1}\u{5d2}incomprehensibilities\u{5d3}\u{5d4}です"
                .chars()
                .collect();
        text.sort_unstable();
        want.sort_unstable();
        assert_eq!(text, want, "{height} {cols:?}");
    }
    assert!(marked);
}

/// 分けた語に付く下線と圏点は、次の列にも続く。
#[test]
fn decoration_and_search_cover_a_split_word() {
    let body = r#"<p>これは <span style="text-decoration:underline;text-emphasis:filled dot">internationalization</span> です</p>"#;
    let mut split_seen = false;
    for height in (200..520).step_by(9) {
        let pages = lay(body, "ja", height as f32);
        for page in &pages {
            let word: Vec<&GlyphPlacement> = glyphs(page)
                .filter(|g| g.source_char().is_ascii_alphabetic())
                .collect();
            if word.is_empty() {
                continue;
            }
            let columns = word
                .iter()
                .map(|g| (g.cell().x * 2.0).round() as i64)
                .collect::<std::collections::BTreeSet<_>>();
            split_seen |= columns.len() > 1;
            // 圏点は字ごとに 1 つ。
            let marks = glyphs(page).filter(|g| g.source_char() == '\u{2022}');
            assert_eq!(marks.count(), word.len(), "height {height}");
            // 下線はどの字の脇にもある。
            for g in &word {
                let c = g.cell();
                let y = c.y + c.height / 2.0;
                assert!(
                    page.items().iter().any(|i| matches!(i, DisplayItem::Rect(r)
                        if r.rect().y <= y && y <= r.rect().y + r.rect().height
                            && r.rect().x > c.x && r.rect().x < c.x + c.width * 2.0)),
                    "height {height}"
                );
            }
        }
    }
    assert!(split_seen);
}
