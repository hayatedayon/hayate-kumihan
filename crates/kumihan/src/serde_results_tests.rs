//! 結果の型と範囲の書き出しの形を、`tests/serde-golden/<公開した版>/` の見本と比べる。
//!
//! 結果の型は外から作れないので、クレートの中で作る。欄を足すとコンパイルが通らなくなり、
//! 書き出しを足すと見本と合わなくなる。

use serde_json::json;
use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::assist::{DictionaryLookup, HitContext, RubyReading};
use crate::book::{
    AccessibilityMetadata, BookWarning, BookWarningKind, Cover, Creator, FixedLayoutImage,
    FixedLayoutPage, GuideEntry, ImageInfo, Metadata, PageProgressionDirection, PageSpreadSide,
    PublicationRendition, TocEntry,
};
use crate::contents::{BookLink, BookStats, ChapterImage, ChapterStats, ImageSource, LinkKind};
use crate::display::Rect;
use crate::info::{BookInfo, BookNavigation, ChapterInfo, Protection};
use crate::notes::{Footnote, FootnoteList, NoteKind, NoteReference, NoteReferenceList};
use crate::reading::{
    DictionaryContext, PageLabel, PageLabelSource, PagePlacement, PageProgress, ReadingProgress,
    Spread,
};
use crate::speech::{SpeechSegment, SpeechSegments, Ssml, SsmlMark};
use crate::{
    AnchorMatch, AnchoredPosition, Book, BookPosition, BookRange, ChapterRange, ChapterRanges,
    CharOffset, Color, Error, ErrorKind, Format, Highlight, HitVisibility, LayoutWarning,
    LayoutWarningKind, Limit, NonLinear, OverlayClip, OverlayStructure, SearchHit, SearchOptions,
    TextRange, UnreadChapter, WritingMode,
};

/// 公開した版の見本のフォルダ。いちばん後ろが今の版。公開した版の中の物は書き換えない。
const VERSIONS: [&str; 1] = ["0.2.0"];
const VERSION: &str = VERSIONS[VERSIONS.len() - 1];

fn path_of(version: &str, name: &str) -> String {
    format!(
        "{}/tests/serde-golden/{version}/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    )
}

fn path(name: &str) -> String {
    path_of(VERSION, name)
}

#[track_caller]
fn written<T: Serialize>(name: &str, value: &T) {
    let text = serde_json::to_string_pretty(value).unwrap() + "\n";
    let path = path(name);
    let sample = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    assert_eq!(text, sample, "{name} の書き出しが見本と違う");
}

/// 書き出しが見本と同じで、見本を読むと同じ値になる。
#[track_caller]
fn read_back<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(name: &str, value: T) {
    written(name, &value);
    let text = std::fs::read_to_string(path(name)).unwrap();
    assert_eq!(serde_json::from_str::<T>(&text).unwrap(), value, "{name}");
}

fn at(chapter: usize, offset: usize) -> BookPosition {
    BookPosition::new(chapter, CharOffset::new(offset))
}

fn range(chapter: usize, start: usize, end: usize) -> ChapterRange {
    ChapterRange::new(
        chapter,
        TextRange::new(CharOffset::new(start), CharOffset::new(end)),
    )
}

fn unread() -> UnreadChapter {
    UnreadChapter {
        chapter_index: 4,
        error: Error::new(ErrorKind::Corrupt, "broken chapter"),
    }
}

fn creator() -> Creator {
    Creator {
        name: "著者".into(),
        role: Some("aut".into()),
        file_as: Some("ちょしゃ".into()),
        id: None,
    }
}

fn cover() -> Cover {
    Cover {
        href: "cover.png".into(),
        media_type: "image/png".into(),
        width: Some(600),
        height: Some(800),
        bytes: None,
        encrypted: false,
    }
}

fn toc_entry() -> TocEntry {
    TocEntry {
        label: "一　朝".into(),
        href: "c1.xhtml".into(),
        fragment: Some("top".into()),
        level: 0,
        chapter_index: Some(0),
        at: None,
        epub_type: None,
    }
}

fn guide_entry() -> GuideEntry {
    GuideEntry {
        kind: "cover".into(),
        title: "表紙".into(),
        href: "cover.xhtml".into(),
        fragment: None,
        chapter_index: None,
    }
}

fn warning() -> BookWarning {
    BookWarning {
        kind: BookWarningKind::LimitReached(Limit::TocEntries),
        href: Some("nav.xhtml".into()),
    }
}

fn book_info() -> BookInfo {
    BookInfo {
        format: Some(Format::Epub),
        title: "見本の本".into(),
        metadata: Metadata {
            creators: vec!["著者".into()],
            creator_details: vec![creator()],
            language: Some("ja".into()),
            accessibility: AccessibilityMetadata {
                access_modes: vec!["textual".into()],
                access_mode_sufficient: vec![vec!["textual".into()]],
                ..AccessibilityMetadata::default()
            },
            meta_properties: vec![("dcterms:modified".into(), "2024-01-01T00:00:00Z".into())],
            ..Metadata::default()
        },
        cover: Some(cover()),
        writing_mode: Some(WritingMode::Vertical),
        page_progression: Some(PageProgressionDirection::Rtl),
        fixed_layout: Some(false),
        chapter_count: Some(2),
        protection: Protection::Unprotected,
        renditions: vec![PublicationRendition {
            index: 0,
            package_href: "book.opf".into(),
            media_type: "application/oebps-package+xml".into(),
            selected: true,
            ..PublicationRendition::default()
        }],
        warnings: vec![warning()],
        cover_read: true,
        all_warnings: false,
        navigation: Some(Box::new(BookNavigation {
            toc: vec![toc_entry()],
            landmarks: Vec::new(),
            page_list: Vec::new(),
            guide: vec![guide_entry()],
            chapters: vec![ChapterInfo {
                href: "c1.xhtml".into(),
                linear: true,
                spine_index: 0,
                idref: Some("c1".into()),
            }],
        })),
    }
}

#[test]
fn ranges_highlights_and_options_are_written_and_read_back() {
    read_back(
        "text-range",
        TextRange::new(CharOffset::new(1), CharOffset::new(5)),
    );
    read_back("chapter-range", range(3, 1, 5));
    read_back("book-range", BookRange::new(at(1, 2), at(3, 4)));
    read_back(
        "highlight",
        Highlight {
            range: range(3, 1, 5),
            color: Color::rgba(255, 224, 0, 128),
        },
    );
    read_back("search-options-default", SearchOptions::default());
    read_back(
        "search-options-every-field",
        SearchOptions {
            case_sensitive: true,
            normalize_width: false,
            regex: true,
            chapter_start: 1,
            chapter_end: Some(3),
            after: Some(range(1, 2, 4)),
            max_hits: 10,
            non_linear: NonLinear::InFlow,
            readings: true,
            fold_kana: true,
            fold_diacritics: true,
            whole_words: true,
            skip_hidden: true,
        },
    );
}

#[test]
fn a_range_written_backwards_is_read_in_order() {
    let text: TextRange = serde_json::from_str(r#"{"start":5,"end":1}"#).unwrap();
    assert_eq!(text, TextRange::new(CharOffset::new(1), CharOffset::new(5)));
    let chapter: ChapterRange = serde_json::from_str(r#"{"chapter":2,"start":5,"end":1}"#).unwrap();
    assert_eq!(chapter, range(2, 1, 5));
    let book: BookRange = serde_json::from_str(
        r#"{"start":{"chapter":3,"offset":0},"end":{"chapter":1,"offset":0}}"#,
    )
    .unwrap();
    assert_eq!(book, BookRange::new(at(1, 0), at(3, 0)));
}

#[test]
fn options_with_missing_and_unknown_fields_are_read() {
    let read: SearchOptions = serde_json::from_str(r#"{"regex":true,"later":1}"#).unwrap();
    assert_eq!(
        read,
        SearchOptions {
            regex: true,
            ..SearchOptions::default()
        }
    );
    assert!(serde_json::from_str::<SearchOptions>(r#"{"non_linear":"later"}"#).is_err());
}

#[test]
fn book_information_is_written_and_read_back_without_the_cover_bytes() {
    read_back("book-info", book_info());
    read_back("cover", cover());
    let with_bytes = Cover {
        bytes: Some(Arc::from(&b"picture"[..])),
        ..cover()
    };
    // 表紙のバイト列は書き出さない。
    written("cover", &with_bytes);
}

#[test]
fn results_are_written_as_the_samples_say() {
    written(
        "search-hit",
        &SearchHit {
            range: range(0, 2, 3),
            snippet: "朝の空に".into(),
            snippet_match: 6..9,
            in_reading: false,
            visibility: HitVisibility::Visible,
        },
    );
    written("toc-entry", &toc_entry());
    written("guide-entry", &guide_entry());
    written(
        "book-stats",
        &BookStats {
            chapters: vec![ChapterStats {
                chapter_index: 0,
                href: "c1.xhtml".into(),
                linear: true,
                chars: 10,
                images: 1,
                links: 2,
            }],
            total_chars: 10,
            total_chars_all: 12,
            total_images: 1,
            total_links: 2,
            toc_entries: 1,
            unread: vec![unread()],
        },
    );
    written(
        "book-link",
        &BookLink {
            at: at(0, 1),
            target: Some(at(1, 0)),
            text: "夕の章".into(),
            href: "c2.xhtml".into(),
            kind: LinkKind::Internal,
        },
    );
    written(
        "chapter-images",
        &vec![
            ImageSource::Book("images/a.png".into()),
            ImageSource::External("https://example.com/a.png".into()),
            ImageSource::Data,
            ImageSource::InlineSvg,
        ]
        .into_iter()
        .map(|source| ChapterImage {
            at: at(0, 1),
            source,
            alt: "絵".into(),
            nth: 0,
        })
        .collect::<Vec<_>>(),
    );
    let note = Footnote {
        kind: NoteKind::Footnote,
        id: Some("n1".into()),
        range: range(0, 8, 12),
        text: "注の文".into(),
        truncated: false,
    };
    written(
        "footnote-list",
        &FootnoteList {
            notes: vec![note.clone()],
            truncated: false,
        },
    );
    written(
        "note-reference-list",
        &NoteReferenceList {
            references: vec![NoteReference {
                range: range(0, 4, 6),
                target: Some(at(0, 8)),
                label: "※1".into(),
                href: "#n1".into(),
                note: Some(note),
            }],
            truncated: true,
        },
    );
    written(
        "ruby-reading",
        &RubyReading {
            range: range(0, 2, 3),
            base: "空".into(),
            reading: "そら".into(),
        },
    );
    let segment = SpeechSegment {
        range: range(0, 0, 4),
        text: "朝の空。".into(),
        spoken: "あさのそら。".into(),
        language: Some("ja".into()),
    };
    written(
        "speech-segments",
        &SpeechSegments {
            segments: vec![segment],
            truncated: false,
        },
    );
    written(
        "ssml",
        &Ssml {
            text: "<speak/>".into(),
            marks: vec![SsmlMark {
                name: "s0".into(),
                range: range(0, 0, 4),
                ssml_bytes: 0..8,
            }],
            truncated: false,
        },
    );
}

#[test]
fn results_of_reading_are_written_as_the_samples_say() {
    written(
        "dictionary-lookup",
        &DictionaryLookup {
            range: range(0, 2, 3),
            word: "空".into(),
            lemma_candidates: vec!["空".into()],
            before: "朝の".into(),
            after: "に".into(),
        },
    );
    written(
        "dictionary-context",
        &DictionaryContext {
            selection: range(0, 2, 3),
            context: TextRange::new(CharOffset::new(0), CharOffset::new(4)),
            context_text: "朝の空に".into(),
            selected: "空".into(),
            before: "朝の".into(),
            after: "に".into(),
        },
    );
    written(
        "hit-context",
        &HitContext {
            before: "朝の".into(),
            selected: "空".into(),
            after: "に".into(),
        },
    );
    written(
        "page-label",
        &PageLabel {
            page_index: 2,
            label: "3".into(),
            print_label: None,
            source: PageLabelSource::Sequential,
        },
    );
    written(
        "reading-progress",
        &ReadingProgress {
            position: at(1, 2),
            chapter_fraction: 0.5,
            book_fraction: 0.25,
            chars_before: 10,
            total_chars: 40,
            remaining_chars: 30,
            unread: vec![unread()],
        },
    );
    written(
        "page-progress",
        &PageProgress {
            page_index: 2,
            total_pages: 10,
            remaining_pages: 7,
            chapter_page_index: 0,
            chapter_total_pages: 3,
            chapter_remaining_pages: 2,
        },
    );
    written(
        "spread",
        &Spread {
            index: 1,
            left_page: Some(2),
            right_page: Some(1),
            placements: vec![PagePlacement {
                page_index: 1,
                rect: Rect::new(0.0, 0.0, 300.0, 400.0),
                side: PageSpreadSide::Left,
                scale: 0.5,
            }],
            size: crate::display::Size::new(600.0, 400.0),
        },
    );
    written(
        "overlay-clip",
        &OverlayClip {
            fragment: Some("p1".into()),
            audio_href: "c2.mp3".into(),
            clip_begin_ms: 1000,
            clip_end_ms: None,
            chapter_index: Some(1),
            overlay_index: 0,
            clip_index: 0,
            structures: vec![OverlayStructure {
                epub_type: "table".into(),
                element: 1,
            }],
            range: Some(range(1, 0, 4)),
            anchor: Some(AnchorMatch::Matched),
        },
    );
    written(
        "anchored-position",
        &AnchoredPosition {
            position: at(1, 0),
            anchor: AnchorMatch::UnreadableChapter,
        },
    );
    written(
        "chapter-ranges",
        &ChapterRanges {
            ranges: vec![range(1, 0, 4)],
            unread: vec![unread()],
        },
    );
    written(
        "image-info",
        &ImageInfo {
            href: "a.png".into(),
            media_type: "image/png".into(),
            byte_len: 100,
            width: Some(8),
            height: None,
        },
    );
    written(
        "fixed-layout-page",
        &FixedLayoutPage {
            spine_index: 0,
            chapter_index: Some(0),
            href: "p1.xhtml".into(),
            idref: Some("p1".into()),
            linear: true,
            width: Some(600),
            height: Some(800),
            image: Some(FixedLayoutImage {
                href: "art.png".into(),
                media_type: "image/png".into(),
                width: Some(60),
                height: Some(80),
            }),
            page_spread: Some(PageSpreadSide::Center),
            text_map: None,
            has_more_than_image: false,
            reflowable: false,
            stretched: Default::default(),
        },
    );
    written(
        "layout-warnings",
        &vec![
            LayoutWarning {
                kind: LayoutWarningKind::LimitReached(Limit::Pages),
                chapter_index: Some(1),
                message: "too many pages".into(),
            },
            LayoutWarning {
                kind: LayoutWarningKind::ResourceFailed,
                chapter_index: None,
                message: "a picture".into(),
            },
        ],
    );
    written("book-warning", &warning());
}

/// 節の木は、本から作った根を書き出す。
#[test]
fn an_accessibility_node_is_written_with_its_children() {
    let book = Book::from_text("朝の空。\n夕の山。", "見本").unwrap();
    let tree = book
        .chapters()
        .next()
        .unwrap()
        .accessibility_tree()
        .unwrap();
    written("a11y-node", &tree.root());
}

/// 読み戻す型は、公開した版の見本の全部を読める。
#[test]
fn samples_of_every_published_version_are_read() {
    #[track_caller]
    fn parse<T: DeserializeOwned + PartialEq + std::fmt::Debug>(version: &str, name: &str) {
        let read = |version: &str| -> T {
            let text = std::fs::read_to_string(path_of(version, name)).unwrap();
            serde_json::from_str::<T>(&text).unwrap_or_else(|e| panic!("{version} の {name}: {e}"))
        };
        // 古い版の見本は、今の版の見本と同じ値に読める。
        assert_eq!(read(version), read(VERSION), "{version} の {name}");
    }
    for version in VERSIONS {
        parse::<TextRange>(version, "text-range");
        parse::<ChapterRange>(version, "chapter-range");
        parse::<BookRange>(version, "book-range");
        parse::<Highlight>(version, "highlight");
        parse::<SearchOptions>(version, "search-options-default");
        parse::<SearchOptions>(version, "search-options-every-field");
        parse::<BookInfo>(version, "book-info");
        parse::<Cover>(version, "cover");
    }
}

/// 書誌を JSON の値にして、警告の欄を置き換える。
fn info_with_warnings(warnings: serde_json::Value) -> serde_json::Result<BookInfo> {
    let mut value = serde_json::to_value(BookInfo {
        all_warnings: true,
        ..book_info()
    })
    .unwrap();
    value["warnings"] = warnings;
    serde_json::from_value(value)
}

#[test]
fn every_kind_of_warning_is_read_back() {
    let limits = [Limit::DisplayItems, Limit::TocEntries, Limit::InfoBytes];
    let kinds = [
        BookWarningKind::ChapterMissing,
        BookWarningKind::ResourceMissing,
        BookWarningKind::ResourceUnreadable,
        BookWarningKind::ResourceUnsupported,
        BookWarningKind::StyleSheetSkipped,
        BookWarningKind::TocUnreadable,
        BookWarningKind::TocTargetMissing,
        BookWarningKind::AnnotationIgnored,
        BookWarningKind::UnusedResource,
        BookWarningKind::MoreWarnings,
    ]
    .into_iter()
    .chain(limits.map(BookWarningKind::LimitReached));
    for kind in kinds {
        // 種類が増えたら、上の並びに足す。
        match kind {
            BookWarningKind::LimitReached(_)
            | BookWarningKind::ChapterMissing
            | BookWarningKind::ResourceMissing
            | BookWarningKind::ResourceUnreadable
            | BookWarningKind::ResourceUnsupported
            | BookWarningKind::StyleSheetSkipped
            | BookWarningKind::TocUnreadable
            | BookWarningKind::TocTargetMissing
            | BookWarningKind::AnnotationIgnored
            | BookWarningKind::UnusedResource
            | BookWarningKind::MoreWarnings => {}
        }
        let info = BookInfo {
            warnings: vec![BookWarning { kind, href: None }],
            all_warnings: true,
            ..book_info()
        };
        let text = serde_json::to_string(&info).unwrap();
        assert_eq!(serde_json::from_str::<BookInfo>(&text).unwrap(), info);
    }
}

#[test]
fn a_warning_of_an_unknown_kind_is_left_out() {
    for unknown in [
        json!("kind-of-a-later-version"),
        json!({ "kind-of-a-later-version": [1, 2] }),
        json!({ "limit-reached": "limit-of-a-later-version" }),
        json!({ "limit-reached": { "limit-of-a-later-version": 3 } }),
    ] {
        let info = info_with_warnings(json!([
            { "kind": "chapter-missing", "href": "a" },
            { "kind": unknown, "href": null },
        ]))
        .unwrap_or_else(|error| panic!("{unknown}: {error}"));
        assert_eq!(info.warnings().len(), 1, "{unknown}");
        assert!(!info.has_all_warnings(), "{unknown}");
    }
    let known = info_with_warnings(json!([{ "kind": "chapter-missing", "href": null }])).unwrap();
    assert!(known.has_all_warnings());
}

#[test]
fn a_broken_warning_is_an_error() {
    for broken in [
        json!({ "kind": 5, "href": null }),
        json!({ "href": null }),
        json!({ "kind": "limit-reached", "href": null }),
        json!({ "kind": {}, "href": null }),
        json!({ "kind": { "limit-reached": 5 }, "href": null }),
        json!({ "kind": { "chapter-missing": 5 }, "href": null }),
        json!({ "kind": { "new-kind": 1, "other-kind": 2 }, "href": null }),
        json!({ "kind": "new-kind", "href": 5 }),
        json!("chapter-missing"),
    ] {
        assert!(info_with_warnings(json!([broken])).is_err(), "{broken}");
    }
}

#[test]
fn an_unknown_name_outside_the_warnings_is_an_error() {
    for field in ["format", "protection", "writing_mode", "page_progression"] {
        let mut value = serde_json::to_value(book_info()).unwrap();
        value[field] = json!("name-of-a-later-version");
        assert!(
            serde_json::from_value::<BookInfo>(value).is_err(),
            "{field}"
        );
    }
}

/// 値の中の全部の表に、知らない欄を足す。
fn add_unknown_fields(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(map) => {
            map.values_mut().for_each(add_unknown_fields);
            map.insert("field_of_a_later_version".into(), json!({ "a": [1] }));
        }
        serde_json::Value::Array(list) => list.iter_mut().for_each(add_unknown_fields),
        _ => {}
    }
}

#[test]
fn fields_of_a_later_version_are_passed_over() {
    fn check<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(value: T) {
        let mut written = serde_json::to_value(&value).unwrap();
        // 種類の中の表は欄の並びではないので、欄を足すのは書き終えた値の欄だけ。
        let warnings = written
            .as_object_mut()
            .and_then(|map| map.remove("warnings"));
        add_unknown_fields(&mut written);
        if let Some(mut warnings) = warnings {
            for warning in warnings.as_array_mut().unwrap() {
                warning["field_of_a_later_version"] = json!(1);
            }
            written["warnings"] = warnings;
        }
        assert_eq!(serde_json::from_value::<T>(written).unwrap(), value);
    }
    check(book_info());
    check(toc_entry());
    check(Highlight {
        range: range(3, 1, 5),
        color: Color::rgba(255, 224, 0, 128),
    });
}

#[test]
fn book_information_without_its_optional_fields_is_read() {
    let written = serde_json::to_value(book_info()).unwrap();
    let optional = [
        "format",
        "cover",
        "writing_mode",
        "page_progression",
        "fixed_layout",
        "chapter_count",
        "navigation",
    ];
    let mut without = written.clone();
    for field in optional {
        without.as_object_mut().unwrap().remove(field);
    }
    let read: BookInfo = serde_json::from_value(without).unwrap();
    assert_eq!(
        read,
        BookInfo {
            format: None,
            cover: None,
            writing_mode: None,
            page_progression: None,
            fixed_layout: None,
            chapter_count: None,
            navigation: None,
            ..book_info()
        }
    );
    // ほかの欄は、無ければ誤り。
    for field in written.as_object().unwrap().keys() {
        if optional.contains(&field.as_str()) {
            continue;
        }
        let mut without = written.clone();
        without.as_object_mut().unwrap().remove(field);
        assert!(
            serde_json::from_value::<BookInfo>(without).is_err(),
            "{field}"
        );
    }
}

/// 上限ちょうどの並びを持つ書誌は書いて読めて、1 件超えると誤りになる。
#[test]
fn lists_are_read_back_up_to_the_limits_of_opening() {
    let value = serde_json::to_value(BookInfo {
        navigation: Some(Box::new(BookNavigation {
            toc: vec![toc_entry()],
            landmarks: vec![toc_entry()],
            page_list: vec![toc_entry()],
            guide: vec![guide_entry()],
            chapters: vec![ChapterInfo {
                href: "c1.xhtml".into(),
                linear: true,
                spine_index: 0,
                idref: None,
            }],
        })),
        ..book_info()
    })
    .unwrap();
    let text = json!("a");
    let creator = json!({ "name": "a", "role": null, "file_as": null, "id": null });
    let lists: [(&str, usize, Option<serde_json::Value>); 23] = [
        ("/navigation/toc", 10_000, None),
        ("/navigation/landmarks", 10_000, None),
        ("/navigation/page_list", 10_000, None),
        ("/navigation/guide", 10_000, None),
        ("/navigation/chapters", 5_000, None),
        ("/warnings", 257, None),
        ("/renditions", 64, None),
        ("/renditions/0/access_modes", 256, Some(text.clone())),
        ("/metadata/creators", 256, Some(text.clone())),
        ("/metadata/creator_details", 256, Some(creator.clone())),
        ("/metadata/contributors", 256, Some(text.clone())),
        ("/metadata/contributor_details", 256, Some(creator)),
        ("/metadata/subjects", 256, Some(text.clone())),
        ("/metadata/titles", 256, Some(text.clone())),
        ("/metadata/languages", 256, Some(text.clone())),
        ("/metadata/identifiers", 256, Some(text.clone())),
        ("/metadata/meta_properties", 256, Some(json!(["a", "b"]))),
        (
            "/metadata/accessibility/access_modes",
            256,
            Some(text.clone()),
        ),
        (
            "/metadata/accessibility/access_mode_sufficient",
            256,
            Some(json!(["a"])),
        ),
        (
            "/metadata/accessibility/access_mode_sufficient/0",
            256,
            Some(text.clone()),
        ),
        ("/metadata/accessibility/features", 256, Some(text.clone())),
        ("/metadata/accessibility/hazards", 256, Some(text.clone())),
        ("/metadata/accessibility/conforms_to", 256, Some(text)),
    ];
    for (path, max, entry) in lists {
        for (count, fits) in [(max, true), (max + 1, false)] {
            let mut value = value.clone();
            let list = value.pointer_mut(path).unwrap_or_else(|| panic!("{path}"));
            let entry = entry.clone().unwrap_or_else(|| list[0].clone());
            *list = serde_json::Value::Array(vec![entry; count]);
            let read = serde_json::from_value::<BookInfo>(value.clone());
            assert_eq!(read.is_ok(), fits, "{path} {count}: {:?}", read.err());
            if let Ok(read) = read {
                let again = serde_json::to_value(&read).unwrap();
                assert_eq!(again, value, "{path}");
            }
        }
    }
}
