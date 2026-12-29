//! 組版が章から作る項目の列を、欄を全部見て比べる道具。箱の木の順で作った列が今の列と同じかを
//! 確かめる。
//!
//! 区間は欄を全部分解して比べるので、欄が増えるとここがコンパイルできなくなる。欄の中身は
//! `Debug` の出力で比べる。

use super::Segment;
use crate::{ChapterSpec, Engine, LayoutSettings, WritingMode};
use std::cell::{Cell, RefCell};

#[allow(dead_code)]
mod shared {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/html-cases/cases.rs"
    ));
}

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);

thread_local! {
    static RECORD: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
    static BY_TREE: Cell<bool> = const { Cell::new(false) };
}

/// このスレッドの組版が、箱の木の順で区間を作るか。
pub(super) fn by_tree() -> bool {
    BY_TREE.get()
}

/// 欄を 1 つずつ書き出す。分解で取り出して書かない欄は、使わない変数の警告になる。
macro_rules! fields {
    ($kind:literal: $($field:ident),*) => {
        [$kind.to_string(), $(format!("{}: {:#?}", stringify!($field), $field)),*].join("\n")
    };
}

fn summary(segment: &Segment) -> String {
    match segment {
        Segment::Text {
            items,
            align,
            chapter,
            background,
            table_row,
            table_start,
            clear,
            columns,
            hanging,
            trailing,
            block_before,
            block_after,
            heading,
            notes,
            height,
            inline_heights,
            tall_images,
            radius,
            break_inside_avoid,
            break_after_avoid,
            orphans,
            widows,
            container,
            writing_override,
            box_style,
            break_style,
            first_line,
            mark,
        } => fields!("Text": items, align, chapter, background, table_row, table_start, clear,
            columns, hanging, trailing, block_before, block_after, heading, notes, height,
            inline_heights, tall_images, radius, break_inside_avoid, break_after_avoid, orphans,
            widows, container, writing_override, box_style, break_style, first_line, mark),
        Segment::Image {
            image,
            chapter,
            char_offset,
            float,
            width,
            height,
            href,
            alt,
            link,
            object_fit,
            object_position,
            container,
            style,
            out_of_flow,
        } => fields!("Image": image, chapter, char_offset, float, width, height, href, alt, link,
            object_fit, object_position, container, style, out_of_flow),
        Segment::PageBreak(parity, name) => fields!("PageBreak": parity, name),
    }
}

/// 章の項目を作った所で呼ぶ。記録していないときは何もしない。
pub(super) fn record(segments: &[Segment]) {
    RECORD.with_borrow_mut(|record| {
        if let Some(record) = record {
            record.extend(segments.iter().map(summary));
        }
    });
}

/// `layout` がこのスレッドで作った項目を、章の順に返す。
fn recorded(layout: impl FnOnce()) -> Vec<String> {
    RECORD.set(Some(Vec::new()));
    layout();
    name_tables(name_fonts(RECORD.take().unwrap_or_default()))
}

/// フォントの番号（`fontdb::ID`。`3v1` の形）を、出た順の名前にする。本が持つフォントは組むたびに
/// 読み直すので、同じフォントでも番号が変わる。
fn name_fonts(segments: Vec<String>) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    let is_id = |word: &str| {
        word.split_once('v').is_some_and(|(a, b)| {
            [a, b]
                .iter()
                .all(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
        })
    };
    segments
        .into_iter()
        .map(|segment| {
            let lines = segment.lines().map(|line| {
                let word = line.trim_start().trim_end_matches(',');
                if !is_id(word) {
                    return line.to_string();
                }
                let n = ids.iter().position(|id| id == word).unwrap_or_else(|| {
                    ids.push(word.to_string());
                    ids.len() - 1
                });
                line.replace(word, &format!("font#{n}"))
            });
            lines.collect::<Vec<_>>().join("\n")
        })
        .collect()
}

/// 表と行の集まりの番号（スタイルの節の番号）を、出た順の名前にする。節は解いた順に番号が付くので、
/// 箱の木を先に作ると、同じ要素でも番号が変わる。区間の列は番号の同じ違いだけを読む。
fn name_tables(segments: Vec<String>) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    segments
        .into_iter()
        .map(|segment| {
            let lines = segment.lines().map(|line| {
                let word = line.trim_start().trim_end_matches(',');
                let Some((key @ ("id" | "wrapper_id"), number)) = word.split_once(": ") else {
                    return line.to_string();
                };
                if number == "0" || number.parse::<u32>().is_err() {
                    return line.to_string();
                }
                let n = ids.iter().position(|id| id == number).unwrap_or_else(|| {
                    ids.push(number.to_string());
                    ids.len() - 1
                });
                line.replace(word, &format!("{key}: node#{n}"))
            });
            lines.collect::<Vec<_>>().join("\n")
        })
        .collect()
}

/// 最初に違う所。同じなら `None`。
fn first_difference(old: &[String], new: &[String]) -> Option<String> {
    for (index, (a, b)) in old.iter().zip(new).enumerate() {
        if a != b {
            let line = a.lines().zip(b.lines()).find(|(x, y)| x != y);
            return Some(format!("item {index}: {line:?}"));
        }
    }
    (old.len() != new.len()).then(|| format!("{} items and {}", old.len(), new.len()))
}

fn segments_of(book: &crate::Book, settings: &LayoutSettings, engine: &mut Engine) -> Vec<String> {
    recorded(|| {
        engine
            .session(book.clone())
            .unwrap()
            .layout(settings)
            .unwrap();
    })
}

fn engine_and_settings() -> (Engine, [LayoutSettings; 2]) {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let settings = LayoutSettings {
        font_family: font.families[0].clone(),
        ..LayoutSettings::default()
    };
    let modes = [WritingMode::Vertical, WritingMode::Horizontal];
    (engine, modes.map(|m| settings.clone().with_writing_mode(m)))
}

/// 今の輪と箱の木の順の両方で組んで同じかを確かめ、項目の数を返す。
fn assert_same_by_tree(
    name: &str,
    book: &crate::Book,
    settings: &LayoutSettings,
    engine: &mut Engine,
) -> usize {
    let first = segments_of(book, settings, engine);
    BY_TREE.set(true);
    let second = segments_of(book, settings, engine);
    BY_TREE.set(false);
    assert_eq!(first_difference(&first, &second), None, "{name}");
    first.len()
}

#[test]
fn font_numbers_are_named_in_order_of_appearance() {
    let named = |a: &str, b: &str| name_fonts(vec![format!("x(\n    {a},\n    {b},\n)")]);
    assert_eq!(named("3v1", "4v1"), named("3v3", "9v3"));
    assert_ne!(named("3v1", "4v1"), named("3v3", "3v3"));
}

#[test]
fn a_change_in_one_field_or_in_the_count_is_reported() {
    let old = [Segment::PageBreak(None, None)].map(|s| summary(&s));
    let new = [Segment::PageBreak(None, Some(1))].map(|s| summary(&s));
    assert!(first_difference(&old, &new).is_some());
    assert!(first_difference(&old, &[]).is_some());
    assert_eq!(first_difference(&old, &old), None);
}

#[test]
fn the_cases_give_the_same_segments_by_the_box_tree() {
    let (mut engine, settings) = engine_and_settings();
    let chapters = shared::cases()
        .into_iter()
        .map(|c| (c.name, format!("<html><body>{}</body></html>", c.body)))
        .chain(shared::raw_cases().into_iter().map(|c| (c.name, c.xhtml)));
    let mut items = 0;
    for (name, xhtml) in chapters {
        let book = crate::BookBuilder::new()
            .chapter(ChapterSpec::new("c.xhtml", xhtml))
            .build()
            .unwrap();
        for settings in &settings {
            items += assert_same_by_tree(name, &book, settings, &mut engine);
        }
    }
    assert!(items > 100, "{items}");
}

/// 木に入らないブロックがあっても、番号の数え方と区間は変わらない。
#[test]
fn skipped_elements_give_the_same_segments_by_the_box_tree() {
    let body = "<ol><li>一</li><li style=\"display: none\">二</li>\
        <li style=\"content-visibility: hidden\">三</li><li>四</li></ol>\
        <table><tr style=\"visibility: collapse\"><td>五</td></tr><tr><td>六</td></tr></table>\
        <p style=\"display: none\">七</p><p>八</p><p style=\"display: none\">九</p>";
    let book = crate::BookBuilder::new()
        .chapter(ChapterSpec::new(
            "c.xhtml",
            format!("<html><body>{body}</body></html>"),
        ))
        .build()
        .unwrap();
    let (mut engine, settings) = engine_and_settings();
    for settings in &settings {
        assert!(assert_same_by_tree("skipped", &book, settings, &mut engine) > 0);
    }
}

/// 改ページと一覧の番号を木から取っても同じ。中の箱で分かれるブロックは、同じ要素の改ページが
/// 続けて並ぶ。
#[test]
fn page_breaks_and_list_numbers_give_the_same_segments_by_the_box_tree() {
    let body = "<style>.a{page-break-after:left}.b{page-break-before:right}\
        .c{page-break-before:always;page-break-after:always}</style>\
        <div class=\"a\">一<p>二</p>三</div><div class=\"b\">四<p>五</p>六</div>\
        <p class=\"c\">七</p><p class=\"c\">八</p>\
        <ol start=\"3\"><li>九</li><li style=\"content-visibility: hidden\">十</li>\
        <li style=\"display: none\">十一</li><li>十二<ol reversed=\"\"><li>甲</li>\
        <li style=\"visibility: collapse\">乙</li><li>丙</li></ol></li><li value=\"20\">丁</li>\
        <li style=\"counter-increment: list-item 5\">戊</li></ol>\
        <table><tr><td><p class=\"c\">己</p></td><td><ul><li>庚</li></ul></td></tr></table>";
    let book = crate::BookBuilder::new()
        .chapter(ChapterSpec::new(
            "c.xhtml",
            format!("<html><body>{body}</body></html>"),
        ))
        .build()
        .unwrap();
    let (mut engine, settings) = engine_and_settings();
    for settings in &settings {
        assert!(assert_same_by_tree("breaks", &book, settings, &mut engine) > 0);
    }
}

/// 葉と祖先のスタイルを木から取っても同じ。箱を作らない要素の中と、塊として流す 1 セルの表を含む。
#[test]
fn styles_from_the_tree_give_the_same_segments() {
    let body = "<div style=\"display: contents; color: red\">甲<p>乙</p></div>\
        <table><tr><td>丙</td></tr></table>\
        <table><tr><td style=\"display: none\">丁</td></tr></table>\
        <table style=\"font-size: 2em\"><tr><td><p>戊</p></td></tr></table>\
        <table><tr><td>己</td><td><div style=\"display: contents\">庚</div></td></tr></table>\
        <ruby>辛<rt>しん</rt></ruby>";
    let book = crate::BookBuilder::new()
        .chapter(ChapterSpec::new(
            "c.xhtml",
            format!("<html><body>{body}</body></html>"),
        ))
        .build()
        .unwrap();
    let (mut engine, settings) = engine_and_settings();
    for settings in &settings {
        assert!(assert_same_by_tree("styles", &book, settings, &mut engine) > 0);
    }
}

/// `verify synth <dir>` が書いた合成の本でも同じ。
#[cfg(all(feature = "epub", feature = "aozora"))]
#[test]
#[ignore = "needs KUMIHAN_SYNTH_DIR with the books of `verify synth`"]
fn the_synthetic_books_give_the_same_segments_by_the_box_tree() {
    let dir = std::env::var("KUMIHAN_SYNTH_DIR").expect("KUMIHAN_SYNTH_DIR");
    let (mut engine, settings) = engine_and_settings();
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "epub"))
        .collect();
    paths.sort();
    let mut items = 0;
    for path in &paths {
        // 合成の本には、拡張子が `.epub` でも中身が青空文庫形式の本がある。
        let bytes = std::fs::read(path).unwrap();
        let format = if bytes.starts_with(b"PK") {
            crate::formats::Format::Epub
        } else {
            crate::formats::Format::Aozora
        };
        let book = crate::OpenOptions::default()
            .open_bytes(&bytes, format)
            .unwrap();
        for settings in &settings {
            let name = path.display().to_string();
            items += assert_same_by_tree(&name, &book, settings, &mut engine);
        }
    }
    assert!(items > 100, "{items} items from {} books", paths.len());
}
