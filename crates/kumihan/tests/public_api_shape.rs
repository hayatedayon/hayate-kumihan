//! The public API as a caller outside the crate sees it.
//!
//! This is a separate crate, so `#[non_exhaustive]` applies here as it does
//! to a user: every type a caller has to build must have a way to build it
//! (a `Default`, a `new` or another constructor), and a `match` on an enum
//! must compile with a wildcard arm.

use hayate_kumihan::fixed_layout::FixedSpreadOptions;
use hayate_kumihan::{
    Book, BookPosition, BookSession, Chapter, ChapterRange, CharOffset, Color, DisplayItem, Engine,
    EngineBuilder, EngineStats, Error, ErrorKind, FontData, Fonts, Format, Highlight, ImageHandle,
    Layout, LayoutSettings, LayoutWarning, OpenOptions, Page, PageLayout, SearchOptions, TextRange,
    Utf16Offset,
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
        ChapterRange::new(1, TextRange::new(CharOffset::new(2), CharOffset::new(3))),
        Color::rgba(255, 235, 120, 255),
    );
    assert_eq!(highlight.range.range().end(), CharOffset::new(3));
}

#[test]
fn output_types_a_test_needs_to_build_have_a_way() {
    let page = Page::new(600.0, 800.0).with_range(ChapterRange::new(
        2,
        TextRange::new(CharOffset::new(0), CharOffset::new(3)),
    ));
    assert_eq!(page.range().chapter_index(), 2);
    assert!(page.items().is_empty());

    let mut book = Book::default();
    book.title = "t".to_string();
    let mut chapter = Chapter::default();
    chapter.xhtml = "<p>x</p>".to_string();
    book.chapters.push(chapter);
    assert_eq!(book.chapters.len(), 1);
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
    assert!(page.items().iter().map(describe_item).next().is_none());
}

#[test]
fn the_main_types_are_send_and_sync() {
    fn assert<T: Send + Sync>() {}
    assert::<Engine>();
    assert::<EngineBuilder>();
    assert::<Fonts>();
    assert::<BookSession>();
    assert::<Layout>();
    assert::<PageLayout>();
    assert::<Book>();
    assert::<Page>();
    assert::<DisplayItem>();
    assert::<ImageHandle>();
    assert::<LayoutSettings>();
    assert::<LayoutWarning>();
    assert::<Error>();
    assert::<Color>();
    assert::<FontData>();
    assert::<EngineStats>();
    assert::<Format>();
    assert::<BookPosition>();
    assert::<CharOffset>();
    assert::<Utf16Offset>();
    assert::<TextRange>();
    assert::<ChapterRange>();
    assert::<hayate_kumihan::reading::ReadingProgress>();
    assert::<hayate_kumihan::reading::PageProgress>();
    assert::<Highlight>();
    assert::<hayate_kumihan::BookRange>();
    assert::<hayate_kumihan::SearchHit>();
    assert::<hayate_kumihan::assist::RubyReading>();
    assert::<hayate_kumihan::assist::A11yNode>();
    assert::<hayate_kumihan::assist::DictionaryLookup>();
    assert::<hayate_kumihan::reading::DictionaryContext>();
    assert::<hayate_kumihan::contents::BookLink>();
    assert::<hayate_kumihan::contents::ChapterImage>();
    assert::<hayate_kumihan::media_overlay::OverlayPosition>();
    assert::<hayate_kumihan::notes::Footnote>();
    assert::<hayate_kumihan::notes::NoteReference>();
    assert::<hayate_kumihan::GlyphImage>();
    assert::<hayate_kumihan::cache::PaginationCache>();
    assert::<hayate_kumihan::CancelToken>();
    assert::<hayate_kumihan::Progress>();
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
        .session(book.clone())
        .unwrap()
        .layout(&LayoutSettings::default())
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
    assert!(!engine
        .session(book.clone())
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
        .is_empty());
}

#[test]
fn a_session_takes_a_book_or_a_shared_book_and_returns_warnings_next_to_the_pages() {
    use hayate_kumihan::ScrollMode;
    use std::sync::Arc;

    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fonts/HayateTestSerif.ttf"
    ))
    .unwrap();
    let loaded = engine.load_user_font_bytes(&font).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = loaded.families[0].clone();

    let mut book = Book::default();
    let mut chapter = Chapter::default();
    chapter.xhtml = "<p>text</p>".to_string();
    chapter.linear = true;
    book.chapters.push(chapter);
    let shared = Arc::new(book);

    let mut owned = engine.session(shared.as_ref().clone()).unwrap();
    let mut session = engine.session(Arc::clone(&shared)).unwrap();
    assert!(Arc::ptr_eq(session.book(), &shared));
    assert_eq!(owned.book().chapters.len(), 1);

    let whole = session.layout(&settings).unwrap();
    assert!(!whole.pages.is_empty());
    assert!(whole.warnings.is_empty());
    let chapter = session.layout_chapter(0, &settings).unwrap();
    assert_eq!(chapter.pages.len(), whole.pages.len());
    let scroll = owned
        .layout_chapter_scroll(0, &settings, ScrollMode::Flow)
        .unwrap();
    assert!(scroll.page.has_text());
    assert!(scroll.warnings.is_empty());
    // A page that does not exist is `None`, not an error.
    let missing = session
        .fixed_layout_single_page_typeset(0, 1000.0, 1400.0, &settings)
        .unwrap();
    assert!(missing.is_none());
    // The fonts of the session draw its pages.
    let glyph = chapter.pages[0]
        .items()
        .iter()
        .find_map(|item| match item {
            DisplayItem::Glyph(g) => Some(g),
            _ => None,
        })
        .expect("a glyph");
    assert!(session
        .fonts()
        .glyph_image(glyph, 1.0)
        .ok()
        .flatten()
        .is_some());
}
