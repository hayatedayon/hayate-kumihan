//! 書き出しの形の見本（`serde` の機能）。
//!
//! `serde-golden/<公開した版>/` の見本を読めて、今の形に直ることを確かめる。今の版の見本は、
//! 今の書き出しと同じでなければならない。形を変えるときの手順は `src/stored.rs` の頭にある。
#![cfg(feature = "serde")]

use std::collections::BTreeMap;

use hayate_kumihan::display::Rect;
use hayate_kumihan::{
    BookPosition, CharOffset, Color, ColorScheme, GenericFamily, Hyphenation, LayoutSettings,
    NonLinear, PageSide, Utf16Offset, WritingMode,
};
use serde::de::DeserializeOwned;
use serde::Serialize;

/// すべての欄に既定でない値を入れた設定。
fn every_field() -> LayoutSettings {
    LayoutSettings::default()
        .with_page_width(700.0)
        .with_page_height(900.0)
        .with_margin(10.0)
        .with_margins(1.0, 2.0, 3.0, 4.0)
        .with_first_page_side(PageSide::Left)
        .with_max_line_length(300.0)
        .with_font_size(18.0)
        .with_font_family("Serif A, serif")
        .with_override_css_font_family(true)
        .with_latin_font_family("Latin B")
        .with_generic_families(BTreeMap::from([
            (GenericFamily::SansSerif, vec!["Sans C".to_string()]),
            (GenericFamily::Monospace, vec!["Mono D".to_string()]),
        ]))
        .with_line_pitch(30.0)
        .with_ruby_scale(0.4)
        .with_ruby_visible(false)
        .with_letter_spacing(1.5)
        .with_writing_mode(WritingMode::Vertical)
        .with_text_color(Color::rgb(1, 2, 3))
        .with_background_color(Color::rgba(4, 5, 6, 7))
        .with_override_css_color(true)
        .with_non_linear(NonLinear::InFlow)
        .with_color_scheme(ColorScheme::Dark)
        .with_user_css("p { margin: 0 }")
        .with_default_language("ko")
        .with_hyphenation(Hyphenation::FollowCss)
}

/// 公開した版と、その版が書く設定の番号。いちばん後ろが今の版。公開した版の見本は書き換えない。
const VERSIONS: [(&str, u32); 1] = [("0.2.0", 1)];

fn directory(version: &str) -> String {
    format!(
        "{}/tests/serde-golden/{version}",
        env!("CARGO_MANIFEST_DIR")
    )
}

fn sample(version: &str, name: &str) -> String {
    let path = format!("{}/{name}.json", directory(version));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn parse<T: DeserializeOwned>(version: &str, name: &str) -> T {
    serde_json::from_str(&sample(version, name))
        .unwrap_or_else(|e| panic!("{version} の {name}: {e}"))
}

#[test]
fn every_published_version_has_samples_that_are_read() {
    let mut listed: Vec<String> = std::fs::read_dir(directory(""))
        .unwrap()
        .map(Result::unwrap)
        // 版はフォルダーで数える（OS が作るファイルは数えない）。
        .filter(|entry| entry.file_type().unwrap().is_dir())
        .map(|entry| entry.file_name().into_string().unwrap())
        .collect();
    listed.sort();
    let mut known: Vec<String> = VERSIONS.iter().map(|(v, _)| (*v).to_string()).collect();
    known.sort();
    assert_eq!(listed, known, "見本のフォルダーは版の並びに書く");

    for (version, format) in VERSIONS {
        for name in ["layout-settings-default", "layout-settings-every-field"] {
            let written: serde_json::Value = parse(version, name);
            assert_eq!(written["format"], format, "{version} の {name}");
            let _: LayoutSettings = parse(version, name);
        }
        let _: BookPosition = parse(version, "book-position");
        let _: CharOffset = parse(version, "char-offset");
        let _: Utf16Offset = parse(version, "utf16-offset");
        let _: Color = parse(version, "color");
        let _: Rect = parse(version, "rect");
    }
}

/// 今の版の見本が、今の書き出しと同じで、読むと同じ値になることを確かめる。
fn check<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(name: &str, value: T) {
    let (version, _) = VERSIONS[VERSIONS.len() - 1];
    let written = serde_json::to_string_pretty(&value).unwrap() + "\n";
    assert_eq!(
        written,
        sample(version, name),
        "{name} の書き出しが見本と違う"
    );
    assert_eq!(parse::<T>(version, name), value, "{name}");
}

#[test]
fn the_newest_samples_are_what_is_written() {
    assert_eq!(VERSIONS[VERSIONS.len() - 1].1, LayoutSettings::FORMAT);
    check("layout-settings-default", LayoutSettings::default());
    check("layout-settings-every-field", every_field());
    check("book-position", BookPosition::new(3, CharOffset::new(123)));
    check("char-offset", CharOffset::new(123));
    check("utf16-offset", Utf16Offset::new(456));
    check("color", Color::rgba(1, 2, 254, 255));
    check("rect", Rect::new(1.5, 2.0, 30.0, 40.0));
}

#[test]
fn a_colour_may_be_written_with_six_digits() {
    let read = |text: &str| serde_json::from_str::<Color>(text);
    assert_eq!(read("\"#0A0b0C\"").unwrap(), Color::rgb(10, 11, 12));
    for bad in ["\"0a0b0c\"", "\"#0a0b0\"", "\"#+a0b0c\"", "\"#é0000\"", "1"] {
        assert!(read(bad).is_err(), "{bad}");
    }
}
