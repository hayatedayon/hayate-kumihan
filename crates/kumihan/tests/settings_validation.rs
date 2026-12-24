//! 組版の入口で設定を確かめること。数でない値や 0 以下の大きさが、戻らない・本文が黙って欠ける・
//! 使えないページになる、のではなく、`InvalidInput` で返る。

use hayate_kumihan::{
    Book, BookSession, Chapter, Engine, ErrorKind, LayoutSettings, ScrollMode, WritingMode,
};
use std::sync::mpsc;
use std::time::Duration;

fn engine() -> (Engine, String) {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fonts/HayateTestSerif.ttf"
    ))
    .unwrap();
    let family = engine.load_user_font_bytes(&font).unwrap().families[0].clone();
    (engine, family)
}

fn settings(family: &str) -> LayoutSettings {
    let mut settings = LayoutSettings::default();
    settings.font_family = family.to_string();
    settings
}

fn book(chapters: usize) -> Book {
    let mut book = Book::default();
    for i in 0..chapters {
        let mut chapter = Chapter::default();
        chapter.href = format!("c{i}.xhtml");
        chapter.xhtml = "<p>これは本文です。これは本文です。これは本文です。</p>".repeat(5);
        chapter.linear = true;
        book.chapters.push(chapter);
    }
    book
}

/// 戻らない組版は、このテストを止めずに落とす（別のスレッドで組んで、時間で見切る）。
fn laid_out_within(
    seconds: u64,
    settings: LayoutSettings,
) -> Option<hayate_kumihan::Result<hayate_kumihan::Layout>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let (engine, family) = engine();
        let mut settings = settings;
        settings.font_family = family;
        let mut session = engine.session(book(1)).unwrap();
        let _ = tx.send(session.layout(&settings));
    });
    rx.recv_timeout(Duration::from_secs(seconds)).ok()
}

#[test]
fn a_negative_font_size_is_refused_and_does_not_hang() {
    let mut s = LayoutSettings::default();
    s.font_size = -5.0;
    let result = laid_out_within(20, s).expect("the layout did not return");
    assert_eq!(result.unwrap_err().kind(), ErrorKind::InvalidInput);
}

#[test]
fn a_font_size_that_is_not_a_number_is_refused_instead_of_dropping_the_text() {
    let mut s = LayoutSettings::default();
    s.font_size = f32::NAN;
    let result = laid_out_within(20, s).expect("the layout did not return");
    assert_eq!(result.unwrap_err().kind(), ErrorKind::InvalidInput);
}

#[test]
fn a_page_of_no_width_is_refused() {
    let mut s = LayoutSettings::default();
    s.page_width = 0.0;
    let result = laid_out_within(20, s).expect("the layout did not return");
    assert_eq!(result.unwrap_err().kind(), ErrorKind::InvalidInput);
}

#[test]
fn every_entry_point_checks_the_settings() {
    let (engine, family) = engine();
    let mut bad = settings(&family);
    bad.ruby_scale = f32::INFINITY;
    assert_eq!(bad.validate().unwrap_err().kind(), ErrorKind::InvalidInput);
    let mut session: BookSession = engine.session(book(2)).unwrap();
    let kind = |e: hayate_kumihan::Error| e.kind();
    assert_eq!(
        session.layout(&bad).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        session.layout_chapter(0, &bad).map_err(kind).unwrap_err(),
        ErrorKind::InvalidInput
    );
    for mode in [ScrollMode::Flow, ScrollMode::Stacked] {
        assert_eq!(
            session
                .layout_chapter_scroll(0, &bad, mode)
                .map_err(kind)
                .unwrap_err(),
            ErrorKind::InvalidInput,
            "{mode:?}"
        );
    }
    assert_eq!(
        session
            .fixed_layout_single_page_typeset(0, 800.0, 600.0, &bad)
            .map_err(kind)
            .unwrap_err(),
        ErrorKind::InvalidInput
    );
}

#[test]
fn each_field_that_cannot_be_laid_out_is_named_in_the_error() {
    type Change = Box<dyn Fn(&mut LayoutSettings)>;
    let cases: Vec<(&str, Change)> = vec![
        ("page_width", Box::new(|s| s.page_width = f32::NAN)),
        ("page_height", Box::new(|s| s.page_height = -1.0)),
        ("margin", Box::new(|s| s.margin = -1.0)),
        ("margin_top", Box::new(|s| s.margin_top = Some(f32::NAN))),
        ("margin_right", Box::new(|s| s.margin_right = Some(-0.5))),
        (
            "margin_bottom",
            Box::new(|s| s.margin_bottom = Some(f32::INFINITY)),
        ),
        ("margin_left", Box::new(|s| s.margin_left = Some(-3.0))),
        ("gutter", Box::new(|s| s.gutter = f32::NAN)),
        (
            "max_line_length",
            Box::new(|s| s.max_line_length = Some(0.0)),
        ),
        ("font_size", Box::new(|s| s.font_size = 0.0)),
        (
            "font_family",
            Box::new(|s| s.font_family = "a".repeat(1025)),
        ),
        (
            "default_language",
            Box::new(|s| s.default_language = Some("a".repeat(1025))),
        ),
        ("line_pitch", Box::new(|s| s.line_pitch = Some(-1.0))),
        ("ruby_scale", Box::new(|s| s.ruby_scale = 0.0)),
        (
            "letter_spacing",
            Box::new(|s| s.letter_spacing = f32::NEG_INFINITY),
        ),
    ];
    for (field, change) in cases {
        let mut s = LayoutSettings::default();
        change(&mut s);
        let error = s.validate().unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput, "{field}");
        assert!(error.to_string().contains(field), "{field}: {error}");
    }
    assert!(LayoutSettings::default().validate().is_ok());
    // A language of 1,024 bytes is accepted, and one that decides nothing is not an error.
    for language in [
        Some("a".repeat(1024)),
        Some("not a language".to_string()),
        None,
    ] {
        let mut s = LayoutSettings::default();
        s.default_language = language;
        assert!(s.validate().is_ok());
    }
}

#[test]
fn a_value_outside_its_range_is_laid_out_as_the_nearest_value_of_the_range() {
    let (engine, family) = engine();
    let mut s = settings(&family);
    s.page_width = 10.0;
    s.page_height = 100_000.0;
    s.writing_mode = Some(WritingMode::Horizontal);
    s.validate().unwrap();
    let mut session = engine.session(book(1)).unwrap();
    let layout = session.layout(&s).unwrap();
    assert!(!layout.pages.is_empty());
    for page in &layout.pages {
        assert_eq!((page.width(), page.height()), (64.0, 16384.0));
    }
}

#[test]
fn a_chapter_that_is_not_in_the_book_is_refused() {
    let (engine, family) = engine();
    let s = settings(&family);
    let mut session = engine.session(book(2)).unwrap();
    assert!(!session.layout_chapter(1, &s).unwrap().pages.is_empty());
    let kind = |e: hayate_kumihan::Error| e.kind();
    assert_eq!(
        session.layout_chapter(2, &s).map_err(kind).unwrap_err(),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        session
            .layout_chapter_scroll(2, &s, ScrollMode::Flow)
            .map_err(kind)
            .unwrap_err(),
        ErrorKind::InvalidInput
    );
}

#[test]
fn a_book_without_chapters_is_refused() {
    let (engine, family) = engine();
    let mut session = engine.session(Book::default()).unwrap();
    assert_eq!(
        session.layout(&settings(&family)).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
}
