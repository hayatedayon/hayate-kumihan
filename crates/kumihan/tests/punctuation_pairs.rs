//! 約物が隣り合っても、字の形が重ならないこと。
#![cfg(feature = "epub")]

mod common;

use common::single_chapter_epub;
use hayate_kumihan::{
    formats::Format, DisplayItem, Engine, GlyphImageKind, GlyphPlacement, LayoutSettings,
    OpenOptions, Page,
};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);
/// 試験用の字体にある約物。
const MARKS: [char; 17] = [
    '、', '。', '」', '』', '］', '）', '》', '「', '『', '［', '（', '《', '・', '：', '！', '？',
    'あ',
];
const CENTERED: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestCentered.ttf"
);
const SCALE: f32 = 2.0;

fn engine() -> (Engine, LayoutSettings) {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = engine_settings();
    settings.font_family = font.families[0].clone();
    (engine, settings)
}

fn engine_settings() -> LayoutSettings {
    let mut settings = LayoutSettings::default();
    settings.page_width = 800.0;
    settings.page_height = 800.0;
    settings.margin = Some(20.0);
    settings
}

fn lay(engine: &Engine, settings: &LayoutSettings, body: &str, vertical: bool) -> Vec<Page> {
    let mode = if vertical {
        "vertical-rl"
    } else {
        "horizontal-tb"
    };
    let head = format!("<style>html{{writing-mode:{mode}}} p{{margin:0;text-indent:0}}</style>");
    let book = OpenOptions::default()
        .open_bytes(&single_chapter_epub("t", &head, body), Format::Epub)
        .unwrap();
    engine
        .session(book)
        .unwrap()
        .layout(settings)
        .unwrap()
        .pages
}

/// 字の形（塗る画素）が、行の進む向きで占める範囲。
fn ink(engine: &Engine, g: &GlyphPlacement, vertical: bool) -> (f32, f32) {
    let image = engine
        .fonts()
        .glyph_image(g, SCALE)
        .ok()
        .flatten()
        .expect("a glyph image");
    assert_eq!(image.kind, GlyphImageKind::Mask);
    let at = g.image_position(&image);
    let width = image.width as usize;
    let inked = image
        .data()
        .iter()
        .enumerate()
        // 薄い画素は、隣り合う字の縁のぼかし。
        .filter(|(_, alpha)| **alpha > 96)
        .map(|(i, _)| if vertical { i / width } else { i % width });
    let (first, last) = inked.fold((usize::MAX, 0), |(lo, hi), v| (lo.min(v), hi.max(v)));
    let from = if vertical { at.y } else { at.x };
    (from + first as f32, from + last as f32 + 1.0)
}

/// 前後の約物の全部の組み合わせを、縦横に組んで確かめる。
#[test]
fn no_pair_of_punctuation_marks_overlaps() {
    let (engine, settings) = engine();
    for vertical in [false, true] {
        let mut overlaps = Vec::new();
        for a in MARKS {
            for b in MARKS {
                let pages = lay(&engine, &settings, &format!("<p>あ{a}{b}あ</p>"), vertical);
                let glyphs: Vec<&GlyphPlacement> = pages[0]
                    .items()
                    .iter()
                    .filter_map(|item| match item {
                        DisplayItem::Glyph(g) => Some(g),
                        _ => None,
                    })
                    .collect();
                assert_eq!(glyphs.len(), 4, "{a}{b}");
                let (first, second) = (
                    ink(&engine, glyphs[1], vertical),
                    ink(&engine, glyphs[2], vertical),
                );
                if first.1 > second.0 + 0.5 {
                    overlaps.push(format!("{a}{b}: {first:?} {second:?}"));
                }
            }
        }
        assert!(overlaps.is_empty(), "vertical={vertical}: {overlaps:#?}");
    }
}

/// 表の組は、前の字の送りが半角になる。
#[test]
fn only_the_pairs_of_the_spacing_table_are_tightened() {
    let (engine, settings) = engine();
    let advance = |a: char, b: char, vertical: bool| {
        let pages = lay(&engine, &settings, &format!("<p>{a}{b}</p>"), vertical);
        let cells: Vec<_> = pages[0]
            .items()
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) => Some((g.cell(), g.font_size())),
                _ => None,
            })
            .collect();
        let step = if vertical {
            cells[1].0.y - cells[0].0.y
        } else {
            cells[1].0.x - cells[0].0.x
        };
        step / cells[0].1
    };
    let trailing = "、。」』］）》";
    let opening = "「『［（《";
    let middle = "・：";
    for vertical in [false, true] {
        for a in MARKS {
            for b in MARKS {
                let tightened = (trailing.contains(a)
                    && [trailing, opening, middle]
                        .iter()
                        .any(|class| class.contains(b)))
                    || ((middle.contains(a) || opening.contains(a)) && opening.contains(b));
                let step = advance(a, b, vertical);
                assert_eq!(step < 0.75, tightened, "{a}{b} vertical={vertical}: {step}");
            }
        }
    }
}

/// 句読点を字の中央に置く字体では、その後ろを詰めない。前半分に形がある閉じ括弧の後ろは詰める。
#[test]
fn a_centred_full_stop_is_not_tightened() {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(CENTERED).unwrap();
    let mut settings = engine_settings();
    settings.font_family = font.families[0].clone();
    for vertical in [false, true] {
        let advance = |pair: &str| {
            let pages = lay(&engine, &settings, &format!("<p>{pair}</p>"), vertical);
            let cells: Vec<_> = pages[0]
                .items()
                .iter()
                .filter_map(|item| match item {
                    DisplayItem::Glyph(g) => Some((g.cell(), g.font_size())),
                    _ => None,
                })
                .collect();
            let step = if vertical {
                cells[1].0.y - cells[0].0.y
            } else {
                cells[1].0.x - cells[0].0.x
            };
            step / cells[0].1
        };
        // 幅の狭い `‼` も、縦では 1 字分を送る。
        if vertical {
            assert!(advance("‼あ") > 0.99);
        }
        assert!(advance("。」") > 0.9, "vertical={vertical}");
        assert!(advance("」。") < 0.75, "vertical={vertical}");
    }
}

/// 行頭禁則の字が 2 つ続いて行の終わりに来ても、行の頭に置かない。
#[test]
fn a_run_of_two_closing_marks_does_not_head_a_line() {
    let (engine, mut settings) = engine();
    settings.page_width = 400.0;
    settings.page_height = 400.0;
    for vertical in [false, true] {
        for tail in ["！」", "っ！」", "？」", "。」"] {
            for before in 5..40 {
                let body = format!("<p>{}{tail}{}</p>", "あ".repeat(before), "あ".repeat(20));
                for page in lay(&engine, &settings, &body, vertical) {
                    let mut heads = std::collections::BTreeMap::new();
                    for item in page.items() {
                        if let DisplayItem::Glyph(g) = item {
                            let cell = g.cell();
                            let line = if vertical { cell.x } else { cell.y };
                            heads.entry(line as i32).or_insert(g.source_char());
                        }
                    }
                    assert!(
                        heads.values().all(|c| !"！？」。っ".contains(*c)),
                        "vertical={vertical} {tail} {before}: {heads:?}"
                    );
                }
            }
        }
    }
}
