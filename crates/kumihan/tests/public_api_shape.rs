//! The public API as a caller outside the crate sees it.
//!
//! This is a separate crate, so `#[non_exhaustive]` applies here as it does
//! to a user: every type a caller has to build must have a way to build it
//! (a `Default`, a `new` or another constructor), and a `match` on an enum
//! must compile with a wildcard arm.

use hayate_kumihan::catalog::FixedSpreadOptions;
use hayate_kumihan::reading::{DisplayPreset, DisplayValues, Theme, Typography};
use hayate_kumihan::{
    Book, BookPosition, Chapter, CharOffset, Color, DisplayItem, Engine, EngineBuilder,
    EngineStats, Error, ErrorKind, FontData, Fonts, Format, Highlight, ImageHandle, LayoutSettings,
    LayoutWarning, Limits, OpenOptions, Page, SearchOptions, Utf16Offset,
};

#[test]
fn input_types_are_built_from_default_and_assignment() {
    let mut settings = LayoutSettings::default();
    settings.font_size = 36.0;
    settings.page_width = 900.0;
    assert_eq!(settings.font_size, 36.0);

    let mut open = OpenOptions::default();
    open.rendition_index = Some(0);
    let mut search = SearchOptions::default();
    search.regex = true;
    let mut spread = FixedSpreadOptions::default();
    spread.shifted = true;
    let _ = (open, search, spread);

    let highlight = Highlight::new(
        1,
        CharOffset(2),
        CharOffset(3),
        Color::rgba(255, 235, 120, 255),
    );
    assert_eq!(highlight.char_end, CharOffset(3));
}

#[test]
fn output_types_a_test_needs_to_build_have_a_way() {
    let mut page = Page::new(600.0, 800.0);
    page.chapter_index = 2;
    assert!(page.items.is_empty());

    let mut book = Book::default();
    book.title = "t".to_string();
    let mut chapter = Chapter::default();
    chapter.xhtml = "<p>x</p>".to_string();
    book.chapters.push(chapter);
    assert_eq!(book.chapters.len(), 1);
}

#[test]
fn reading_values_a_host_stores_can_be_built() {
    let theme = Theme::new(
        "night",
        Color::rgb(1, 1, 1),
        Color::rgb(0, 0, 0),
        Color::rgb(2, 2, 2),
        Color::rgb(3, 3, 3),
    );
    let typography = Typography::new("mine", 40.0, 1.8, 80.0);
    let preset = DisplayPreset::new("id", "name", DisplayValues::default());
    assert_eq!(theme.name, "night");
    assert_eq!(typography.font_size, 40.0);
    assert_eq!(preset.name, "name");
}

fn describe_kind(kind: ErrorKind) -> &'static str {
    match kind {
        ErrorKind::Io => "io",
        ErrorKind::Corrupt => "corrupt",
        _ => "something else",
    }
}

fn describe_item(item: &DisplayItem) -> &'static str {
    match item {
        DisplayItem::Glyph(_) => "glyph",
        DisplayItem::Rect(_) => "rect",
        _ => "something else",
    }
}

#[test]
fn an_enum_match_needs_a_wildcard_arm() {
    let error: Error = std::io::Error::from(std::io::ErrorKind::NotFound).into();
    assert_eq!(describe_kind(error.kind()), "io");
    assert_eq!(describe_kind(ErrorKind::NoFonts), "something else");
    let page = Page::new(1.0, 1.0);
    assert!(page.items.iter().map(describe_item).next().is_none());
}

#[test]
fn the_main_types_are_send_and_sync() {
    fn assert<T: Send + Sync>() {}
    assert::<Engine>();
    assert::<EngineBuilder>();
    assert::<Fonts>();
    assert::<Book>();
    assert::<Page>();
    assert::<DisplayItem>();
    assert::<ImageHandle>();
    assert::<LayoutSettings>();
    assert::<LayoutWarning>();
    assert::<Error>();
    assert::<Color>();
    assert::<FontData>();
    assert::<Limits>();
    assert::<EngineStats>();
    assert::<Format>();
    assert::<BookPosition>();
    assert::<CharOffset>();
    assert::<Utf16Offset>();
}

#[test]
fn the_main_types_can_be_printed_and_settings_compared() {
    let engine = Engine::builder().system_fonts(false).build();
    assert!(format!("{engine:?}").starts_with("Engine"));
    assert!(format!("{:?}", engine.fonts()).starts_with("Fonts"));
    let settings = LayoutSettings::default();
    assert_eq!(settings, settings.clone());
    let mut other = settings.clone();
    other.font_size += 1.0;
    assert_ne!(settings, other);
}

#[test]
fn an_engine_without_system_fonts_has_no_fonts_until_one_is_loaded() {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let mut book = Book::default();
    let mut chapter = Chapter::default();
    chapter.xhtml = "<p>text</p>".to_string();
    chapter.linear = true;
    book.chapters.push(chapter);
    let error = engine
        .layout(&book, &LayoutSettings::default())
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NoFonts);
    let font = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fonts/HayateTestSerif.ttf"
    ))
    .unwrap();
    let loaded = engine.load_user_font_bytes(&font).unwrap();
    assert!(!loaded.families.is_empty());
    let mut settings = LayoutSettings::default();
    settings.font_family = loaded.families[0].clone();
    assert!(!engine.layout(&book, &settings).unwrap().is_empty());
}
