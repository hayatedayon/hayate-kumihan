//! 表の狭い列や段組みの段でも、行頭に置けない約物と行末に置けない括弧は、隣へ重ならない。
#![cfg(feature = "epub")]

mod items;
use items::flat;
mod common;

use common::{epub_bytes, xhtml, EpubItem};
use hayate_kumihan::{
    formats::Format, Engine, Glyph, LayoutSettings, OpenOptions, Page, WritingMode,
};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);

/// 本文を `css` を付けて組み、最初のページを返す。
fn page_of(body: &str, css: &str, width: f32, vertical: bool) -> Page {
    let head = format!("<style>{css}</style>");
    let item = |id, href, media| EpubItem { id, href, media };
    let bytes = epub_bytes(
        "t",
        &[item("c", "c.xhtml", "application/xhtml+xml")],
        &["c"],
        &[("c.xhtml", xhtml(&head, body).into_bytes())],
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
    settings.page_width = width;
    settings.page_height = 2000.0;
    settings.margin = Some(10.0);
    settings.writing_mode = Some(if vertical {
        WritingMode::Vertical
    } else {
        WritingMode::Horizontal
    });
    let mut session = engine.session(book).unwrap();
    session.layout(&settings).unwrap().pages.remove(0)
}

fn glyphs(page: &Page) -> Vec<Glyph<'_>> {
    flat(page).into_iter().filter_map(|i| i.glyph()).collect()
}

/// 長い列と短い列を並べた表。
fn table(width: f32, td: &str, vertical: bool) -> Page {
    let long = "これは長い説明の文章で、幅の多くを取る列になります。".repeat(2);
    let row: String = std::iter::once(long.as_str())
        .chain(["い。", "「ろ」", "は、に。", "ほへと！"])
        .map(|c| format!("<td>{c}</td>"))
        .collect();
    let css = format!("table{{width:100%;border-collapse:collapse}} td{{{td}}}");
    page_of(
        &format!("<table><tr>{row}</tr></table>"),
        &css,
        width,
        vertical,
    )
}

fn assert_no_overlap(glyphs: &[Glyph<'_>], case: &str) {
    let overlap = |x: f32, w: f32, y: f32, v: f32| (x + w).min(y + v) - x.max(y);
    for (i, a) in glyphs.iter().enumerate() {
        for b in &glyphs[i + 1..] {
            let (p, q) = (a.cell(), b.cell());
            assert!(
                overlap(p.x, p.width, q.x, q.width) < 0.5
                    || overlap(p.y, p.height, q.y, q.height) < 0.5,
                "{case}: {} と {} が重なる",
                a.source_char(),
                b.source_char()
            );
        }
    }
}

/// 約物と括弧が、前後の字と同じ行（横組みは同じ y、縦組みは同じ x）にある。
fn assert_pairs_together(glyphs: &[Glyph<'_>], vertical: bool, case: &str) {
    for pair in ["い。", "「ろ", "ろ」", "は、", "と！"] {
        let [first, second] = <[char; 2]>::try_from(pair.chars().collect::<Vec<_>>()).unwrap();
        assert!(
            glyphs.windows(2).any(|w| {
                let (a, b) = (w[0].cell(), w[1].cell());
                w[0].source_char() == first
                    && w[1].source_char() == second
                    && if vertical {
                        (a.x + a.width / 2.0 - b.x - b.width / 2.0).abs() < 1.0
                    } else {
                        (a.y - b.y).abs() < 1.0
                    }
            }),
            "{case}: {pair} が行で分かれる"
        );
    }
}

#[test]
fn punctuation_stays_inside_a_narrow_column() {
    for width in (300..640).step_by(20) {
        for padding in [0, 5] {
            let page = table(width as f32, &format!("padding:{padding}px"), false);
            let glyphs = glyphs(&page);
            let case = format!("width {width} padding {padding}");
            assert_no_overlap(&glyphs, &case);
            assert_pairs_together(&glyphs, false, &case);
        }
    }
}

#[test]
fn punctuation_stays_inside_a_vertical_table_cell() {
    for width in (300..640).step_by(20) {
        let page = table(width as f32, "padding:0", true);
        let glyphs = glyphs(&page);
        let case = format!("width {width}");
        assert_no_overlap(&glyphs, &case);
        assert_pairs_together(&glyphs, true, &case);
    }
}

#[test]
fn a_hanging_cell_keeps_punctuation_with_the_letter() {
    for width in (300..640).step_by(20) {
        let page = table(
            width as f32,
            "padding:0;hanging-punctuation:allow-end",
            false,
        );
        let glyphs = glyphs(&page);
        assert_pairs_together(&glyphs, false, &format!("width {width}"));
    }
}

#[test]
fn punctuation_does_not_reach_the_next_column_without_a_gap() {
    let body = format!(
        "<div>{}</div>",
        "あいうえおか、きくけこ。さ「しす」せそ。".repeat(4)
    );
    let css = "div{column-count:3;column-gap:0;margin:0}";
    for width in (300..640).step_by(20) {
        let page = page_of(&body, css, width as f32, false);
        let glyphs = glyphs(&page);
        assert_no_overlap(&glyphs, &format!("width {width}"));
    }
}
