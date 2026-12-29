//! 書誌と目次の並びの上限。開く道は超えた分を落として 1 回知らせ、組み立てる側は誤りにする。
#![cfg(feature = "epub")]
mod common;

use common::*;
use hayate_kumihan::book::Metadata;
use hayate_kumihan::{
    open, open_info, BookBuilder, BookWarning, BookWarningKind, ErrorKind, Limit, TocItem,
};

/// `dc:subject` と `dc:creator` が `count` 個ずつある本。
fn epub_with(count: usize) -> Vec<u8> {
    let many: String = (0..count)
        .map(|i| format!("<dc:subject>s{i}</dc:subject><dc:creator>c{i}</dc:creator>"))
        .collect();
    // 題の欄を閉じて、後ろに足す。
    single_chapter_epub(&format!("t</dc:title>{many}<dc:title>u"), "", "<p>a</p>")
}

fn of_metadata(warnings: &[BookWarning]) -> usize {
    warnings
        .iter()
        .filter(|w| w.kind == BookWarningKind::LimitReached(Limit::MetadataEntries))
        .count()
}

#[test]
fn a_book_over_the_limit_of_the_metadata_is_cut_and_told_once_on_both_paths() {
    for (count, warned) in [(256, 0), (257, 1), (600, 1)] {
        let file = TempBook::new("list-limits", "epub", &epub_with(count));
        let book = open(&file.0).unwrap();
        let info = open_info(&file.0).unwrap();
        for (metadata, warnings) in [
            (book.metadata(), book.warnings()),
            (info.metadata(), info.warnings()),
        ] {
            assert_eq!(metadata.subjects.len(), 256, "{count}");
            assert_eq!(metadata.creators.len(), 256, "{count}");
            assert_eq!(metadata.creator_details.len(), 256, "{count}");
            assert_eq!(of_metadata(warnings), warned, "{count}");
        }
        assert_eq!(book.warnings(), info.warnings(), "{count}");
    }
}

fn builder() -> BookBuilder {
    BookBuilder::new().chapter_html("c.xhtml", xhtml("", "<p>a</p>"))
}

#[test]
fn a_builder_refuses_lists_over_the_limit() {
    let subjects = |count: usize| {
        let mut metadata = Metadata::default();
        metadata.subjects = vec!["s".into(); count];
        builder().metadata(metadata).build()
    };
    let sets = |count: usize| {
        let mut metadata = Metadata::default();
        metadata.accessibility.access_mode_sufficient = vec![vec!["textual".into(); count]];
        builder().metadata(metadata).build()
    };
    let entries = |count: usize, add: fn(BookBuilder, TocItem) -> BookBuilder| {
        (0..count)
            .fold(builder(), |book, _| add(book, TocItem::new("x", "c.xhtml")))
            .build()
    };
    for built in [subjects(256), sets(256)] {
        assert_eq!(of_metadata(built.unwrap().warnings()), 0);
    }
    for add in [
        BookBuilder::toc_entry,
        BookBuilder::landmark,
        BookBuilder::page_list_entry,
    ] {
        assert!(entries(10_000, add).is_ok());
        let error = entries(10_001, add).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::LimitExceeded, "{error}");
    }
    for built in [subjects(257), sets(257)] {
        let error = built.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::LimitExceeded, "{error}");
        assert!(error.to_string().contains("257"), "{error}");
    }
}
