//! `ruby-merge` と、組ごとに置くルビの行の分け方。
#![cfg(feature = "epub")]

mod common;
mod items;

use common::{epub_bytes, xhtml, EpubItem};
use hayate_kumihan::{display::GlyphRole, formats::Format, Engine, LayoutSettings, OpenOptions};
use items::flat;

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);

#[derive(Debug, Clone, Copy)]
struct Cell {
    ch: char,
    reading: bool,
    page: usize,
    /// 行を見分ける位置。
    line: i32,
    /// 行の向きの、字の枠の頭と終わり。
    start: f32,
    end: f32,
}

fn cells(body: &str, vertical: bool, css: &str) -> Vec<Cell> {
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
    settings.page_width = 500.0;
    settings.page_height = 500.0;
    settings.margin = Some(40.0);
    let pages = engine
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    let mut out = Vec::new();
    for (number, page) in pages.iter().enumerate() {
        for item in flat(page) {
            let Some(g) = item.glyph() else {
                continue;
            };
            let c = g.cell();
            let (start, end, across) = if vertical {
                (c.y, c.y + c.height, c.x + c.width / 2.0)
            } else {
                (c.x, c.x + c.width, c.y + c.height / 2.0)
            };
            out.push(Cell {
                ch: g.source_char(),
                reading: g.role() == GlyphRole::Annotation,
                page: number,
                line: across as i32,
                start,
                end,
            });
        }
    }
    out
}

fn base(cells: &[Cell], ch: char) -> Cell {
    *cells.iter().find(|c| !c.reading && c.ch == ch).unwrap()
}

fn reading(cells: &[Cell], ch: char) -> Vec<Cell> {
    cells
        .iter()
        .filter(|c| c.reading && c.ch == ch)
        .copied()
        .collect()
}

/// 読みの字 `ch` の並びの中央。
fn middle(cells: &[Cell], ch: char) -> f32 {
    let found = reading(cells, ch);
    (found[0].start + found[found.len() - 1].end) / 2.0
}

fn same_line(a: Cell, b: Cell) -> bool {
    (a.page, a.line) == (b.page, b.line)
}

const PAIRS: &str = "<p><ruby>漢<rt>あ</rt>字<rt>いいい</rt></ruby>の</p>";

#[test]
fn readings_are_set_pair_by_pair_unless_merged() {
    for vertical in [false, true] {
        for css in ["", "ruby{ruby-merge:separate}", "rt{ruby-merge:separate}"] {
            let found = cells(PAIRS, vertical, css);
            let ji = base(&found, '字');
            assert!(
                (middle(&found, 'い') - (ji.start + ji.end) / 2.0).abs() < 0.5,
                "{vertical} {css}: {found:?}"
            );
        }
        for css in ["ruby{ruby-merge:merge}", "rt{ruby-merge:merge}"] {
            let found = cells(PAIRS, vertical, css);
            let (kan, ji) = (base(&found, '漢'), base(&found, '字'));
            let all = (reading(&found, 'あ')[0].start + reading(&found, 'い')[2].end) / 2.0;
            assert!(
                (all - (kan.start + ji.end) / 2.0).abs() < 0.5,
                "{vertical} {css}: {found:?}"
            );
        }
    }
}

#[test]
fn auto_merges_only_when_a_reading_is_wider_than_its_base() {
    let fits = "<p><ruby>漢<rt>あ</rt>字<rt>いい</rt></ruby></p>";
    let over = "<p><ruby>漢<rt>あ</rt>字<rt>いいい</rt></ruby></p>";
    for vertical in [false, true] {
        for (body, same_as) in [(fits, "separate"), (over, "merge")] {
            let place = |value: &str| {
                let css = format!("ruby{{ruby-merge:{value}}}");
                cells(body, vertical, &css)
                    .iter()
                    .map(|c| (c.ch, c.start as i32))
                    .collect::<Vec<_>>()
            };
            assert_eq!(place("auto"), place(same_as), "{vertical} {body}");
        }
    }
}

/// 2 つ目の `rt` が続けて並ぶと、空の親文字と組になり、親文字の後ろに置く。
#[test]
fn a_second_rt_in_a_row_pairs_with_an_empty_base() {
    let body = "<p><ruby>漢字<rt>かん</rt><rt>じ</rt></ruby>後</p>";
    for vertical in [false, true] {
        let found = cells(body, vertical, "");
        let (ji, next) = (base(&found, '字'), base(&found, '後'));
        let second = reading(&found, 'じ')[0];
        assert!(second.start >= ji.end - 0.5, "{vertical}: {found:?}");
        assert!(next.start >= second.end - 0.5, "{vertical}: {found:?}");
    }
}

#[test]
fn a_base_without_a_reading_is_ordinary_text() {
    let body = "<p><ruby><rb>漢</rb><rb>字</rb><rt>かんじじ</rt></ruby>の</p>";
    for vertical in [false, true] {
        let found = cells(body, vertical, "");
        let (kan, ji) = (base(&found, '漢'), base(&found, '字'));
        // 読みは 1 つ目の親文字の上だけにあり、2 つ目は読みの後ろに並ぶ。
        assert!(
            reading(&found, 'じ')
                .iter()
                .all(|c| c.end <= ji.start + 0.5),
            "{vertical}: {found:?}"
        );
        assert!(kan.end <= ji.start + 0.5, "{vertical}: {found:?}");
    }
}

/// 組の境でも、本文で行を分けられない所では分けない。
#[test]
fn a_pair_boundary_breaks_only_where_the_text_can_break() {
    // (ルビ, 同じ行に残る 2 字)。
    let cases = [
        ("<ruby>人<rt>ひと</rt>々<rt>びと</rt></ruby>", ('人', '々')),
        ("<ruby>じ<rt>じ</rt>ゃ<rt>や</rt></ruby>", ('じ', 'ゃ')),
        ("<ruby>字<rt>じ</rt>。<rt>まる</rt></ruby>", ('字', '。')),
        ("<ruby>He<rt>へ</rt>lp<rt>るぷ</rt></ruby>", ('e', 'l')),
    ];
    for vertical in [false, true] {
        for (ruby, (first, second)) in cases {
            // 縦組みで立てる欧字は、1 字ずつ分けられる。
            if vertical && first == 'e' {
                continue;
            }
            for filler in 14..22 {
                let body = format!("<p>{}{ruby}後</p>", "あ".repeat(filler));
                let found = cells(&body, vertical, "");
                assert!(
                    same_line(base(&found, first), base(&found, second)),
                    "{vertical} {filler} {ruby}: {found:?}"
                );
            }
        }
    }
}

#[test]
fn a_br_between_pairs_breaks_the_line_there() {
    let body = "<p><ruby>漢<rt>かん</rt><br/>字<rt>じ</rt></ruby></p>";
    for vertical in [false, true] {
        let found = cells(body, vertical, "");
        let (kan, ji) = (base(&found, '漢'), base(&found, '字'));
        assert!(!same_line(kan, ji), "{vertical}: {found:?}");
        assert!(same_line(ji, base_line_of(&found, 'じ', ji)), "{vertical}");
    }
}

/// 読み `ch` に近い行の親文字が `near` の行か。
fn base_line_of(cells: &[Cell], ch: char, near: Cell) -> Cell {
    let read = reading(cells, ch)[0];
    assert!((read.start - near.start).abs() < 21.0, "{read:?} {near:?}");
    near
}
