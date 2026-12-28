//! 位置や範囲は、保存した物を読み戻して作ることがある。どんな値を渡しても、
//! 位置や範囲を受け取る公開の口が panic しないことを確かめる。
#![cfg(feature = "epub")]
mod common;

use common::*;
use hayate_kumihan::contents::{toc_entry_at, toc_entry_index_at, toc_path_at};
use hayate_kumihan::media_overlay::overlay_time_for_offset;
use hayate_kumihan::reading::{bookmark_heading, dictionary_context, reading_progress};
use hayate_kumihan::{
    BookPosition, BookRange, ChapterRange, CharOffset, Color, Engine, Highlight, TextRange,
};

const EXTREMES: [usize; 5] = [0, 1, 4, usize::MAX - 1, usize::MAX];

#[test]
fn positions_and_ranges_of_any_size_are_taken_without_panicking() {
    let epub = single_chapter_epub("t", "", "<h1>見出し</h1><p>本文の文章です。</p>");
    let (book, mut pages, errors, _) =
        open_and_layout("untrusted-pos", "epub", &epub, &small_settings());
    let book = book.unwrap();
    assert!(!pages.is_empty(), "{errors:?}");
    let chapter_cfi = book.chapter(0).unwrap().cfi().unwrap();
    let mut session = Engine::new().session(book.clone()).unwrap();
    let settings = small_settings();

    let numbers = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::MAX,
        -1.0,
        0.0,
        2.0,
    ];
    for x in numbers {
        let _ = book.position_at_fraction(x);
        for y in numbers {
            for page in &pages {
                let _ = page.position_at_point(x, y);
                let _ = page.char_at_point(x, y);
                let _ = page.link_at_point(x, y);
                let _ = page.line_at_point(x, y);
            }
        }
    }

    for chapter in EXTREMES {
        for offset in EXTREMES {
            let at = BookPosition::new(chapter, CharOffset::new(offset));
            let _ = at.page_in(&pages);
            let _ = toc_entry_index_at(&book, at);
            let _ = toc_entry_at(&book, at);
            let _ = toc_path_at(&book, at);
            let _ = overlay_time_for_offset(&book, at);
            let _ = bookmark_heading(&book, at);
            let _ = reading_progress(&book, at);
            let _ = hayate_kumihan::assist::dictionary_lookup(&book, at, offset).unwrap();
            let _ = book.word_range_at(at).unwrap();
            let _ = book.sentence_range_at(at).unwrap();
            let _ = book.chapter(chapter).map(|c| c.word_ranges().unwrap());
            let _ = session.word_range_at(&settings, at);
            let _ = session.sentence_range_at(&settings, at);
            let _ = book.cfi_for_position(at);
            let _ = chapter_cfi.cfi_for(CharOffset::new(offset));
            let _ = chapter_cfi.cfi_with_text(CharOffset::new(offset), offset);
            for page in &pages {
                let _ = page.line_of(at);
                let _ = page.caret_rect(at);
                for line in page.lines() {
                    let _ = page.caret_rect_on(line, at);
                }
            }

            for other in EXTREMES {
                let range = TextRange::new(CharOffset::new(offset), CharOffset::new(other));
                let in_chapter = ChapterRange::new(chapter, range);
                let _ = in_chapter.contains(at);
                let _ = in_chapter.intersects(in_chapter);
                let _ = in_chapter.len();
                let _ = book.text_in(in_chapter).unwrap();
                let _ = book.word_ranges_in(in_chapter).unwrap();
                let _ = book.cfi_for_chapter_range(in_chapter);
                let _ = chapter_cfi.cfi_for_range(range);
                let _ = dictionary_context(&book, in_chapter, other);

                let across = BookRange::new(at, BookPosition::new(other, CharOffset::new(offset)));
                let _ = across.chapter_ranges(&book);
                let _ = book.text_in(across).unwrap();
                let _ = book.cfi_for_range(across);

                for page in &mut pages {
                    let _ = page.rects_for_range(in_chapter);
                    let _ = page.rects_for_range(across);
                    let _ = page.highlight_rects(in_chapter, Color::rgba(255, 0, 0, 80));
                    page.apply_highlights(&[Highlight::new(
                        in_chapter,
                        Color::rgba(255, 0, 0, 80),
                    )]);
                }
            }
        }
    }
}

#[test]
fn page_sizes_of_any_value_are_taken_without_panicking() {
    let engine = hayate_kumihan::Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let sizes = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::MAX,
        -1.0,
        0.0,
        1.0,
    ];
    for width in sizes {
        for height in sizes {
            let mut settings = hayate_kumihan::LayoutSettings::default();
            settings.page_width = width;
            settings.page_height = height;
            settings.margin = Some(width);
            let _ = engine.layout_html("<p>あ</p>", &settings);
            let _ = engine.layout_text("あ", &settings);
        }
    }
}
