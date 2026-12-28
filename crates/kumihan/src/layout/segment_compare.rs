//! 組版が章から作る項目の列を、欄を全部見て比べる道具。箱の木を平らにした列が今の列と同じかを
//! 確かめるために使う。今は、同じ本を 2 回組んだ列が同じになることを固定する。
//!
//! 比べる形は `Debug` の出力なので、項目の型に足した欄は書き直さなくても比べられる。

use super::Segment;
use crate::{ChapterSpec, Engine, LayoutSettings, WritingMode};
use std::cell::RefCell;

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
}

fn summary(segment: &Segment) -> String {
    format!("{segment:#?}")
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
    name_fonts(RECORD.take().unwrap_or_default())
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

/// 2 回組んで同じかを確かめ、項目の数を返す。
fn assert_same_twice(
    name: &str,
    book: &crate::Book,
    settings: &LayoutSettings,
    engine: &mut Engine,
) -> usize {
    let first = segments_of(book, settings, engine);
    let second = segments_of(book, settings, engine);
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
fn the_cases_give_the_same_segments_twice() {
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
            items += assert_same_twice(name, &book, settings, &mut engine);
        }
    }
    assert!(items > 100, "{items}");
}

/// `verify synth <dir>` が書いた合成の本でも同じ。
#[cfg(all(feature = "epub", feature = "aozora"))]
#[test]
#[ignore = "needs KUMIHAN_SYNTH_DIR with the books of `verify synth`"]
fn the_synthetic_books_give_the_same_segments_twice() {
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
            items += assert_same_twice(&name, &book, settings, &mut engine);
        }
    }
    assert!(items > 100, "{items} items from {} books", paths.len());
}
