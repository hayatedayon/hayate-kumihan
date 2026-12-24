//! 右から左の合成の本（`rtl_books/`）が、開けて、組めて、落ちないこと。
//!
//! 並びの正しさは確かめない。今は右から左の段落が行ごとに鏡に映して描かれる不具合があり、
//! 直す回で、この本を使って並びの期待を足す。
#![cfg(feature = "epub")]

mod rtl_books;

use hayate_kumihan::{formats::Format, DisplayItem, Engine, LayoutSettings, WritingMode};

fn settings(width: f32, vertical: bool) -> LayoutSettings {
    let mut s = LayoutSettings::default();
    s.page_width = width;
    s.page_height = 480.0;
    s.margin = 24.0;
    s.font_size = 20.0;
    s.writing_mode = Some(if vertical {
        WritingMode::Vertical
    } else {
        WritingMode::Horizontal
    });
    s
}

#[test]
fn every_rtl_book_opens_and_lays_out_without_panicking() {
    let books = rtl_books::books();
    assert_eq!(books.len(), 8);
    for rtl in &books {
        let vertical = rtl.name.contains("vertical");
        // 広い幅と狭い幅の両方で組む（長い段落が複数の行に分かれる）。
        for width in [360.0_f32, 180.0] {
            let engine = Engine::builder()
                .system_fonts(false)
                .max_layout_threads(1)
                .build();
            let book = hayate_kumihan::OpenOptions::default()
                .open_bytes(&rtl.epub, Format::Epub)
                .unwrap_or_else(|e| panic!("{}: open: {e}", rtl.name));
            assert_eq!(book.chapters.len(), 1, "{}", rtl.name);
            let laid = engine
                .session(book)
                .and_then(|mut session| session.layout(&settings(width, vertical)))
                .unwrap_or_else(|e| panic!("{}: layout at {width}: {e}", rtl.name));
            assert!(
                laid.warnings.is_empty(),
                "{}: {:?}",
                rtl.name,
                laid.warnings
            );
            assert!(!laid.pages.is_empty(), "{}", rtl.name);
            let glyphs = laid
                .pages
                .iter()
                .flat_map(|page| page.items())
                .filter(|item| matches!(item, DisplayItem::Glyph(_)))
                .count();
            assert!(glyphs > 0, "{}: no text was placed", rtl.name);
        }
    }
}

/// 書き出し用。`RTL_FIXTURE_DIR` を決めて `--ignored` で動かすと、合成の本を EPUB で書き出す
/// （確認用の CLI で組んで画像にできる）。
#[test]
#[ignore = "writes the books to RTL_FIXTURE_DIR"]
fn write_rtl_books() {
    let dir =
        std::path::PathBuf::from(std::env::var_os("RTL_FIXTURE_DIR").expect("RTL_FIXTURE_DIR"));
    std::fs::create_dir_all(&dir).unwrap();
    for rtl in rtl_books::books() {
        std::fs::write(dir.join(format!("{}.epub", rtl.name)), &rtl.epub).unwrap();
    }
}
