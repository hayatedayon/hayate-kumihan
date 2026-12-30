//! `ruby-align` で、短い方の字を配ること。
#![cfg(feature = "epub")]

mod common;
mod items;

use common::{epub_bytes, xhtml, EpubItem};
use hayate_kumihan::{
    display::GlyphRole, formats::Format, Engine, LayoutSettings, OpenOptions, Page,
};
use items::{flat, Flat};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);

#[derive(Debug, Clone, Copy)]
struct Cell {
    reading: bool,
    /// 行の向きの、字の枠の頭。
    start: f32,
}

fn pages(body: &str, vertical: bool, css: &str) -> Vec<Page> {
    let mode = if vertical {
        "vertical-rl"
    } else {
        "horizontal-tb"
    };
    let head =
        format!("<style>html{{writing-mode:{mode}}} p{{text-indent:0;margin:0}}{css}</style>");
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
    settings.page_width = 500.0;
    settings.page_height = 500.0;
    settings.margin = Some(40.0);
    engine
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
}

fn cells(body: &str, vertical: bool, css: &str) -> Vec<Cell> {
    let mut out = Vec::new();
    for page in &pages(body, vertical, css) {
        for item in flat(page) {
            let Some(g) = item.glyph() else {
                continue;
            };
            let c = g.cell();
            out.push(Cell {
                reading: g.role() == GlyphRole::Annotation,
                start: if vertical { c.y } else { c.x },
            });
        }
    }
    out
}

/// ルビ 1 つの、親の字と読みの字の、行の向きの頭の位置。親の字の頭を 0 として返す。
/// 字の大きさは、親の字が 20、読みが 10。
fn starts(ruby: &str, vertical: bool, css: &str) -> (Vec<f32>, Vec<f32>) {
    let body = format!("<p><ruby>{ruby}</ruby></p>");
    let css = format!("rt{{font-size:50%}}{css}");
    let found = cells(&body, vertical, &css);
    // 版面の余白は 40。
    let along = |reading: bool| {
        found
            .iter()
            .filter(|c| c.reading == reading)
            .map(|c| c.start - 40.0)
            .collect::<Vec<_>>()
    };
    (along(false), along(true))
}

fn close(found: &[f32], expected: &[f32], label: &str) {
    assert!(
        found.len() == expected.len()
            && found.iter().zip(expected).all(|(a, b)| (a - b).abs() < 0.1),
        "{label}: {found:?} != {expected:?}"
    );
}

/// 親の字 4 字（80）に、読み 2 字（20）。
#[test]
fn a_short_reading_is_spread_by_the_value_of_the_reading() {
    let cases = [
        ("", [15.0, 55.0]),
        ("rt{ruby-align:space-around}", [15.0, 55.0]),
        ("rt{ruby-align:space-between}", [0.0, 70.0]),
        ("rt{ruby-align:center}", [30.0, 40.0]),
        ("rt{ruby-align:start}", [0.0, 10.0]),
        // 親の字の側の値は、短い読みに当たらない。
        ("ruby{ruby-align:start}rt{ruby-align:center}", [30.0, 40.0]),
        // 読みの側の指定が無ければ、`ruby` の値を継ぐ。
        ("ruby{ruby-align:start}", [0.0, 10.0]),
        // 知らない値は無いものとする。
        ("ruby{ruby-align:start}rt{ruby-align:nowhere}", [0.0, 10.0]),
    ];
    for vertical in [false, true] {
        for (css, expected) in cases {
            let (base, reading) = starts("親文字列<rt>あい</rt>", vertical, css);
            close(&base, &[0.0, 20.0, 40.0, 60.0], css);
            close(&reading, &expected, &format!("{vertical} {css}"));
        }
    }
}

/// 親の字 2 字（40）に、読み 8 字（80）。
#[test]
fn a_short_base_is_spread_by_the_value_of_the_base() {
    let cases = [
        ("", [10.0, 50.0]),
        ("ruby{ruby-align:space-between}", [0.0, 60.0]),
        ("ruby{ruby-align:center}", [20.0, 40.0]),
        ("ruby{ruby-align:start}", [0.0, 20.0]),
        ("ruby{ruby-align:center}rt{ruby-align:start}", [20.0, 40.0]),
    ];
    for vertical in [false, true] {
        for (css, expected) in cases {
            let (base, reading) = starts("漢字<rt>あいうえおかきく</rt>", vertical, css);
            close(&base, &expected, &format!("{vertical} {css}"));
            let along: Vec<f32> = (0..8).map(|i| i as f32 * 10.0).collect();
            close(&reading, &along, css);
        }
    }
}

/// 配る所の無い並び（1 字）は、中央に置く。
#[test]
fn one_character_has_nowhere_to_spread_and_is_centred() {
    for vertical in [false, true] {
        for value in ["space-around", "space-between"] {
            let css = format!("ruby{{ruby-align:{value}}}");
            let (_, reading) = starts("漢字<rt>あ</rt>", vertical, &css);
            close(&reading, &[15.0], value);
            let (base, _) = starts("字<rt>あいうえ</rt>", vertical, &css);
            close(&base, &[10.0], value);
        }
    }
}

/// 欧文の字の間には配らず、空白の所にだけ配る。
#[test]
fn latin_letters_are_not_spaced_apart() {
    let (_, reading) = starts("親文字列<rt>ab</rt>", false, "rt{ruby-align:space-between}");
    let width = reading[1] - reading[0];
    assert!((reading[0] + width - 40.0).abs() < 0.5, "{reading:?}");
    let (_, reading) = starts(
        "親文字列<rt>ab cd</rt>",
        false,
        "rt{ruby-align:space-between}",
    );
    let step = |i: usize| reading[i + 1] - reading[i];
    assert!(reading[0].abs() < 0.1, "{reading:?}");
    // `b` と空白、`c` と `d` は詰めたまま。空白の後ろが開く。
    assert!(step(2) > step(0) + 10.0 && step(3) < 12.0, "{reading:?}");
}

/// 1 まとまりの字の途中には配らない。
#[test]
fn a_combined_character_is_not_pulled_apart() {
    for vertical in [false, true] {
        let css = "rt{ruby-align:space-between}";
        let (_, reading) = starts("親文字列<rt>か\u{309a}き</rt>", vertical, css);
        assert!((reading[1] - reading[0]).abs() < 10.1, "{reading:?}");
        assert!(reading[2] > 60.0, "{reading:?}");
    }
}

/// 組をまとめたルビの読みは、`ruby` の値で置く。
#[test]
fn a_merged_reading_takes_the_value_of_the_ruby() {
    let css = "ruby{ruby-merge:merge;ruby-align:start}rt{ruby-align:center}";
    for vertical in [false, true] {
        let (_, reading) = starts("親文<rt>あ</rt>字列<rt>い</rt>", vertical, css);
        close(&reading, &[0.0, 10.0], css);
    }
}

/// 字の間を空けた親の字の傍線は、途切れない。
#[test]
fn a_line_under_a_spread_base_has_no_gaps() {
    let body = "<p><ruby><u>漢字</u><rt>あいうえおかきく</rt></ruby></p>";
    for vertical in [false, true] {
        let mut spans = Vec::new();
        for page in &pages(body, vertical, "rt{font-size:50%}") {
            for item in flat(page) {
                if let Flat::Rect(rect) = item {
                    let r = rect.rect();
                    spans.push(if vertical {
                        (r.y, r.y + r.height)
                    } else {
                        (r.x, r.x + r.width)
                    });
                }
            }
        }
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert!(!spans.is_empty(), "{vertical}");
        for pair in spans.windows(2) {
            assert!(pair[1].0 <= pair[0].1 + 0.5, "{vertical}: {spans:?}");
        }
        // 2 字目の終わりまで。
        assert!(
            spans[spans.len() - 1].1 > 40.0 + 69.0,
            "{vertical}: {spans:?}"
        );
    }
}

/// 字と、行の向きの位置。
type Letters = Vec<(char, f32)>;

/// 親の字と読みの字の、字と行の向きの位置。版面の頭を 0 とする。
fn letters(ruby: &str, vertical: bool, css: &str) -> (Letters, Letters) {
    let body = format!("<p><ruby>{ruby}</ruby></p>");
    let css = format!("rt{{font-size:50%}}{css}");
    let (mut base, mut reading) = (Vec::new(), Vec::new());
    for page in &pages(&body, vertical, &css) {
        for g in flat(page).iter().filter_map(Flat::glyph) {
            let cell = g.cell();
            let at = if vertical { cell.y } else { cell.x } - 40.0;
            // `::before` で足した親の字も注記の字なので、読みは仮名かどうかで分ける。
            match g.source_char() {
                c @ '\u{3041}'..='\u{309f}' => reading.push((c, at)),
                c => base.push((c, at)),
            }
        }
    }
    (base, reading)
}

fn placed(found: &[(char, f32)], expected: &[(char, f32)], label: &str) {
    let mut found = found.to_vec();
    found.sort_by(|a, b| a.1.total_cmp(&b.1));
    assert!(
        found.len() == expected.len()
            && found
                .iter()
                .zip(expected)
                .all(|(a, b)| a.0 == b.0 && (a.1 - b.1).abs() < 0.1),
        "{label}: {found:?} != {expected:?}"
    );
}

#[test]
fn each_reading_of_a_pair_takes_the_value_of_its_own_element() {
    let ruby = r#"親文<rt class="c">あ</rt>字列<rt class="s">い</rt>"#;
    let css = "rt.c{ruby-align:center}rt.s{ruby-align:start}";
    for vertical in [false, true] {
        let (_, reading) = letters(ruby, vertical, css);
        placed(&reading, &[('あ', 15.0), ('い', 40.0)], css);
    }
}

/// 親の字の側は、組の `rb` の値を使う。
#[test]
fn each_base_of_a_pair_takes_the_value_of_its_own_element() {
    let css = "rb.c{ruby-align:center}rb.s{ruby-align:start}";
    for ruby in [
        r#"<rb class="c">漢</rb><rb class="s">字</rb><rt>あいうえ</rt><rt>おかきく</rt>"#,
        r#"<rb class="c">漢</rb><rt>あいうえ</rt><rb class="s">字</rb><rt>おかきく</rt>"#,
    ] {
        for vertical in [false, true] {
            let (base, _) = letters(ruby, vertical, css);
            placed(&base, &[('漢', 10.0), ('字', 40.0)], ruby);
        }
    }
    // 組が 1 つのルビ。
    let (base, _) = letters(r#"<rb class="s">字</rb><rt>あいうえ</rt>"#, false, css);
    placed(&base, &[('字', 0.0)], "single");
}

/// 中身の無い `rb` に足した字は、`rb` を並べた順の読みの下に置く。
#[test]
fn text_added_to_an_empty_rb_goes_under_the_reading_in_its_place() {
    let css = r#".e::before{content:"字"}rb.s{ruby-align:start}"#;
    for vertical in [false, true] {
        let after = r#"<rb>漢</rb><rb class="e"></rb><rt>か</rt><rt>じ</rt>"#;
        let (base, reading) = letters(after, vertical, css);
        placed(&base, &[('漢', 0.0), ('字', 20.0)], after);
        placed(&reading, &[('か', 5.0), ('じ', 25.0)], after);
        let before = r#"<rb class="e"></rb><rb>漢</rb><rt>か</rt><rt>じ</rt>"#;
        let (base, reading) = letters(before, vertical, css);
        placed(&base, &[('字', 0.0), ('漢', 20.0)], before);
        placed(&reading, &[('か', 5.0), ('じ', 25.0)], before);
        // 足した字の側にも、その `rb` の値が掛かる。
        let spread = r#"<rb>漢</rb><rb class="e s"></rb><rt>か</rt><rt>あいうえ</rt>"#;
        let (base, _) = letters(spread, vertical, css);
        placed(&base, &[('漢', 0.0), ('字', 20.0)], spread);
    }
}

/// 字の無い `rb` も、親の字の 1 つに数える。
#[test]
fn an_rb_without_text_takes_its_reading() {
    let ruby = "<rb></rb><rb>漢</rb><rt>あ</rt><rt>い</rt>";
    let (base, reading) = letters(ruby, false, "");
    placed(&base, &[('漢', 10.0)], ruby);
    placed(&reading, &[('あ', 0.0), ('い', 15.0)], ruby);
}

/// 右から左の段落でも、ルビの中は同じ配り方になる。
#[test]
fn a_ruby_in_a_right_to_left_line_is_spread_the_same_way() {
    for (ruby, value) in [
        ("親文字列<rt>あい</rt>", "space-around"),
        ("親文字列<rt>あい</rt>", "start"),
        ("漢字<rt>あいうえおかきく</rt>", "space-between"),
    ] {
        let found = |direction: &str| {
            let css = format!("p{{direction:{direction}}}ruby{{ruby-align:{value}}}");
            let (base, reading) = letters(ruby, false, &css);
            let head = base
                .iter()
                .chain(&reading)
                .map(|g| g.1)
                .fold(f32::MAX, f32::min);
            let from = |mut found: Vec<(char, f32)>| {
                found.iter_mut().for_each(|g| g.1 -= head);
                found.sort_by(|a, b| a.1.total_cmp(&b.1));
                found
            };
            (from(base), from(reading))
        };
        let (ltr, rtl) = (found("ltr"), found("rtl"));
        placed(&rtl.0, &ltr.0, value);
        placed(&rtl.1, &ltr.1, value);
    }
}

/// 行で分けたルビは、行に置いた分の中で配る。
#[test]
fn each_line_of_a_split_ruby_spreads_its_own_reading() {
    let ruby = format!("{}<rt>{}</rt>", "親".repeat(30), "あ".repeat(30));
    for vertical in [false, true] {
        let (_, reading) = letters(&ruby, vertical, "");
        assert_eq!(reading.len(), 30);
        for (_, at) in reading {
            // 親の字 1 字（20）ごとに、読み 1 字（10）を中央に置く。
            assert!(((at - 5.0) / 20.0).fract().abs() < 0.01, "{vertical}: {at}");
        }
    }
}
