//! 位置や範囲は、保存した物を読み戻して作ることがある。どんな値を渡しても、位置や範囲を
//! 受け取る公開の口が panic せず、確保が本の大きさの程度に収まることを確かめる。
//! 呼んだ口の名前は、公開 API の一覧から拾った口と突き合わせる。口が増えたら、ここに
//! 呼び出しを足さないと失敗する。
#![cfg(feature = "epub")]
mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::BTreeSet;

use common::*;
use hayate_kumihan::cache::PaginationCache;
use hayate_kumihan::reading::{spread_for_page, spread_layout, SpreadOptions};
use hayate_kumihan::{
    A11yOptions, A11yTextUnit, Book, BookBuilder, BookPosition, BookRange, CancelToken,
    ChapterRange, CharOffset, Color, Engine, FixedSpreadOptions, Highlight, LayoutControl,
    NonLinear, ScrollMode, SearchOptions, Size, SpeechOptions, SsmlOptions, TextRange, TocItem,
};

/// このスレッドで確保したバイト数を数える割り当て器。呼んだスレッドだけを数えるので、
/// 組版に使う別のスレッドの確保は見ていない。
struct Counting;

thread_local! {
    static ALLOCATED: Cell<usize> = const { Cell::new(0) };
}

fn count(size: usize) {
    let _ = ALLOCATED.try_with(|n| n.set(n.get().saturating_add(size)));
}

// SAFETY: 数えるだけで、確保と解放は `System` にそのまま渡す。
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size());
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count(new_size.saturating_sub(layout.size()));
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// 1 回の呼び出しで確保してよいバイト数。試験の本は数 KiB で、組んでもこれより
/// ずっと小さい。渡した値に比例して確保する口は、これを超える。
const CALL_LIMIT: usize = 32 << 20;

/// 公開の口を 1 つ呼び、呼んだ名前を控え、確保が上限に収まることを確かめる。
macro_rules! call {
    ($seen:ident, $name:literal, $value:expr) => {{
        $seen.insert($name.to_string());
        let before = ALLOCATED.with(Cell::get);
        let value = $value;
        let used = ALLOCATED.with(Cell::get) - before;
        assert!(used <= CALL_LIMIT, "{} allocated {used} bytes", $name);
        value
    }};
}

const EXTREMES: [usize; 5] = [0, 1, 4, usize::MAX - 1, usize::MAX];

/// 一覧の行の引数の部分に、位置・範囲・番号を受け取る型か名前があるか。
fn takes_a_position(owner: &str, signature: &str) -> bool {
    const TYPES: [&str; 14] = [
        "BookPosition",
        "ChapterRange",
        "TextRange",
        "BookRange",
        "CharOffset",
        "Highlight",
        "SearchHit",
        "SearchOptions",
        "SpeechOptions",
        "SsmlOptions",
        "TocEntry",
        "TocItem",
        "FixedSpread",
        "Spread",
    ];
    const NAMES: [&str; 4] = ["chapter_index", "page_index", "index", "offset"];
    // 位置の型そのものの口は、`self` が位置。
    if TYPES[..5].contains(&owner) && signature.contains("self:") {
        return true;
    }
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let without_self = match signature.find("(self: ") {
        Some(at) => {
            let rest = &signature[at + 7..];
            let after = rest.find([',', ')']).map_or("", |end| &rest[end..]);
            format!("{}{after}", &signature[..at])
        }
        None => signature.to_string(),
    };
    TYPES
        .iter()
        .any(|t| without_self.split(|c| !word(c)).any(|w| w == *t))
        || NAMES.iter().any(|n| {
            without_self
                .match_indices(&format!("{n}: usize"))
                .any(|(at, _)| !without_self[..at].ends_with(word))
        })
}

/// 引数の並びの終わり（一番外の `)`）までを返す。
fn arguments(signature: &str) -> &str {
    let mut depth = 0usize;
    for (at, c) in signature.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return &signature[..=at];
                }
            }
            _ => {}
        }
    }
    signature
}

/// 公開 API の一覧にある口の名前。1 つ目は位置・範囲・番号を受け取る口、2 つ目は全部の口。
fn entry_points() -> (BTreeSet<String>, BTreeSet<String>) {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/public-api.txt");
    let list = std::fs::read_to_string(path).expect("docs/public-api.txt");
    let mut found = BTreeSet::new();
    let mut all = BTreeSet::new();
    let mut owner = String::new();
    for line in list.lines() {
        if line.starts_with("# hayate-kumihan-render") {
            break;
        }
        let last = |path: &str| path.rsplit("::").next().unwrap_or(path).to_string();
        if let Some(method) = line.strip_prefix("    .") {
            if let Some((name, signature)) = method.split_once(":fn") {
                all.insert(format!("{owner}.{name}"));
                if takes_a_position(&owner, arguments(signature)) {
                    found.insert(format!("{owner}.{name}"));
                }
            }
        } else if !line.starts_with(' ') && !line.starts_with('#') {
            let mut parts = line.splitn(3, " | ");
            let name = last(parts.next().unwrap_or(""));
            if parts.next() == Some("function") {
                all.insert(name.clone());
                let signature = parts.next().unwrap_or("");
                if takes_a_position("", arguments(signature)) {
                    found.insert(name.clone());
                }
            }
            owner = name;
        }
    }
    (found, all)
}

fn two_chapters() -> Vec<u8> {
    let item = |id: &'static str, href: &'static str| EpubItem {
        id,
        href,
        media: "application/xhtml+xml",
    };
    epub_bytes(
        "t",
        &[item("c1", "c1.xhtml"), item("c2", "c2.xhtml")],
        &["c1", "c2"],
        &[
            (
                "c1.xhtml",
                xhtml("", "<h1>見出し</h1><p>本文の文章です。</p>").into_bytes(),
            ),
            (
                "c2.xhtml",
                xhtml("", "<p>次の章の文章です。</p>").into_bytes(),
            ),
        ],
    )
}

fn picture_book() -> Book {
    BookBuilder::new()
        .image("p.png", png_gray1(40, 60))
        .image_page("p.png")
        .image_page("p.png")
        .build()
        .expect("a picture book")
}

#[test]
fn positions_and_ranges_of_any_size_are_taken_without_panicking() {
    let mut seen = BTreeSet::new();
    let epub = two_chapters();
    let (book, mut pages, errors, _) =
        open_and_layout("untrusted-pos", "epub", &epub, &small_settings());
    let book = book.unwrap();
    assert!(!pages.is_empty(), "{errors:?}");
    let chapter_cfi = book.chapter(0).unwrap().cfi().unwrap();
    let engine = Engine::builder().max_layout_threads(1).build();
    let mut session = engine.session(book.clone()).unwrap();
    let settings = small_settings();
    let pagination = session.paginate(&settings).unwrap().pagination;
    let cache = PaginationCache::from_pagination(&pagination).unwrap();
    let tree = book.chapter(0).unwrap().accessibility_tree().unwrap();
    let text = tree.root().visible_text();
    let pictures = picture_book();
    let mut picture_session = engine.session(pictures.clone()).unwrap();
    let toc = book.toc().first().cloned();
    let hit = book
        .search("文章", &SearchOptions::default())
        .unwrap()
        .hits
        .remove(0);
    let options = SpreadOptions::new(
        Size::new(800.0, 600.0),
        hayate_kumihan::PageProgressionDirection::Rtl,
    );
    let flat = spread_layout(2, &options);
    let fixed =
        pictures.fixed_layout_spreads(Size::new(800.0, 600.0), &FixedSpreadOptions::default());
    let red = Color::rgba(255, 0, 0, 80);

    // 1 回目の呼び出しで作る控え（フォントなど）を、確保を数える前に作っておく。
    let _ = session.layout_chapter(0, &settings);

    for n in EXTREMES {
        let _ = call!(seen, "Book.chapter", book.chapter(n));
        let _ = call!(
            seen,
            "A11yText.position_at",
            text.position_at(n, A11yTextUnit::Utf16)
        );
        let _ = call!(seen, "A11yTree.node", tree.node(n));
        for page in &pages {
            call!(
                seen,
                "A11yTree.bounds_of",
                tree.bounds_of(page, n, &mut Vec::new())
            );
            call!(
                seen,
                "A11yTree.line_runs_on",
                tree.line_runs_on(page, &mut Vec::new())
            );
            let _ = call!(seen, "A11yTree.nodes_on", tree.nodes_on(page).count());
            let _ = call!(
                seen,
                "A11yTree.node_at_point",
                tree.node_at_point(page, (n as f32, -(n as f32)))
            );
        }
        let _ = call!(
            seen,
            "BookSession.accessibility_tree",
            session.accessibility_tree(n, &settings, &A11yOptions::new())
        );
        let _ = call!(
            seen,
            "BookSession.layout_chapter",
            session.layout_chapter(n, &settings)
        );
        let _ = call!(
            seen,
            "BookSession.layout_chapter_with",
            session.layout_chapter_with(n, &settings, LayoutControl::new())
        );
        let _ = call!(
            seen,
            "BookSession.layout_chapter_scroll",
            session.layout_chapter_scroll(n, &settings, ScrollMode::Flow)
        );
        let _ = call!(
            seen,
            "BookSession.layout_chapter_scroll_with",
            session.layout_chapter_scroll_with(
                n,
                &settings,
                ScrollMode::Stacked,
                LayoutControl::new()
            )
        );
        let _ = call!(
            seen,
            "BookSession.chapter_pages",
            session.chapter_pages(n, &settings)
        );
        let _ = call!(
            seen,
            "BookSession.chapter_ssml",
            session.chapter_ssml(n, &settings, &SsmlOptions::default())
        );
        let _ = call!(
            seen,
            "BookSession.speech_segments",
            session.speech_segments(n, &settings, &SpeechOptions::default())
        );
        let mut walk = session.chapter_pages(0, &settings).unwrap();
        let _ = call!(
            seen,
            "ChapterPages.skip_to",
            walk.skip_to(&mut session, CharOffset::new(n), LayoutControl::new())
        );
        for paged in [&pictures, &book] {
            let _ = call!(
                seen,
                "Book.page_thumbnail_png",
                paged.page_thumbnail_png(n, Size::new(40, 40))
            );
            let _ = call!(
                seen,
                "Book.fixed_layout_single_page",
                paged.fixed_layout_single_page(n, Size::new(800.0, 600.0))
            );
            let _ = call!(
                seen,
                "Book.fixed_layout_width_placement",
                paged.fixed_layout_width_placement(n, 800.0, 1.0)
            );
        }
        let _ = call!(
            seen,
            "BookSession.fixed_layout_page_typeset",
            picture_session.fixed_layout_page_typeset(n, &settings)
        );
        let _ = call!(
            seen,
            "BookSession.fixed_layout_page_typeset_with",
            picture_session.fixed_layout_page_typeset_with(n, &settings, LayoutControl::new())
        );
        let _ = call!(
            seen,
            "BookSession.fixed_layout_single_page_typeset",
            picture_session.fixed_layout_single_page_typeset(n, Size::new(800.0, 600.0), &settings)
        );
        let _ = call!(
            seen,
            "BookSession.fixed_layout_single_page_typeset_with",
            picture_session.fixed_layout_single_page_typeset_with(
                n,
                Size::new(800.0, 600.0),
                &settings,
                LayoutControl::new()
            )
        );
        for mut spread in fixed.clone() {
            for placement in &mut spread.placements {
                placement.page_index = n;
            }
            let _ = call!(
                seen,
                "Book.fixed_layout_spread_page",
                pictures.fixed_layout_spread_page(&spread, Size::new(800.0, 600.0))
            );
            let _ = call!(
                seen,
                "BookSession.fixed_layout_spread_page_typeset",
                picture_session.fixed_layout_spread_page_typeset(
                    &spread,
                    Size::new(800.0, 600.0),
                    &settings
                )
            );
            let _ = call!(
                seen,
                "BookSession.fixed_layout_spread_page_typeset_with",
                picture_session.fixed_layout_spread_page_typeset_with(
                    &spread,
                    Size::new(800.0, 600.0),
                    &settings,
                    LayoutControl::new()
                )
            );
        }
        let _ = call!(seen, "spread_for_page", spread_for_page(&flat, n));
        let _ = call!(
            seen,
            "Pagination.chapter_page_range",
            pagination.chapter_page_range(n)
        );
        let _ = call!(seen, "Pagination.page_range", pagination.page_range(n));
        let _ = call!(
            seen,
            "Pagination.position_of_page",
            pagination.position_of_page(n)
        );
        let _ = call!(seen, "PaginationCache.page_range", cache.page_range(n));
        let _ = call!(
            seen,
            "PaginationCache.position_of_page",
            cache.position_of_page(n)
        );
        let _ = call!(
            seen,
            "BookPosition.at_page",
            BookPosition::at_page(&pages, n)
        );

        if let Some(mut entry) = toc.clone() {
            entry.chapter_index = Some(n);
            entry.level = n;
            let _ = book.toc_position(&entry);
        }
        seen.insert("Book.toc_position".to_string());
    }

    for chapter in EXTREMES {
        for offset in EXTREMES {
            let at = call!(
                seen,
                "BookPosition.new",
                BookPosition::new(chapter, CharOffset::new(offset))
            );
            let _ = call!(seen, "BookPosition.with_object", at.with_object(u32::MAX));
            let _ = call!(seen, "BookPosition.is_detached", at.is_detached());
            let _ = call!(seen, "BookPosition.text", at.text());
            let number = CharOffset::new(offset);
            let _ = call!(seen, "CharOffset.get", number.get());
            let _ = call!(
                seen,
                "CharOffset.distance",
                number.distance(CharOffset::new(chapter))
            );
            let _ = call!(
                seen,
                "CharOffset.saturating_sub",
                number.saturating_sub(chapter)
            );
            let _ = call!(
                seen,
                "SpeechOptions.with_from",
                SpeechOptions::default().with_from(at)
            );
            let _ = call!(
                seen,
                "SpeechOptions.with_to",
                SpeechOptions::default().with_to(at)
            );
            let _ = call!(seen, "BookPosition.page_in", at.page_in(&pages));
            let _ = call!(
                seen,
                "BookPosition.page_progress_in",
                at.page_progress_in(&pages)
            );
            let _ = call!(
                seen,
                "A11yText.offset_of",
                text.offset_of(at, A11yTextUnit::Utf8)
            );
            let _ = call!(seen, "A11yTree.node_at", tree.node_at(at));
            let _ = call!(
                seen,
                "Pagination.page_for_position",
                pagination.page_for_position(at)
            );
            let _ = call!(
                seen,
                "PaginationCache.page_for_position",
                cache.page_for_position(at)
            );
            let _ = call!(
                seen,
                "PaginationCache.page_progress",
                cache.page_progress(at)
            );
            let _ = call!(seen, "Book.toc_entry_index_at", book.toc_entry_index_at(at));
            let _ = call!(seen, "Book.toc_entry_at", book.toc_entry_at(at));
            let _ = call!(seen, "Book.toc_path_at", book.toc_path_at(at));
            let _ = call!(
                seen,
                "Book.fixed_layout_page_at",
                pictures.fixed_layout_page_at(at)
            );
            let _ = call!(
                seen,
                "Book.overlay_clip_at_position",
                book.overlay_clip_at_position(at)
            );
            let _ = call!(
                seen,
                "Book.overlay_clip_at_position_with",
                book.overlay_clip_at_position_with(at, &Default::default())
            );
            let _ = call!(
                seen,
                "Book.overlay_clip_from_position",
                book.overlay_clip_from_position(at, NonLinear::OutOfFlow)
            );
            let _ = call!(
                seen,
                "Book.overlay_clip_from_position_with",
                book.overlay_clip_from_position_with(at, NonLinear::InFlow, &Default::default())
            );
            let _ = call!(seen, "Book.heading_at", book.heading_at(at));
            let _ = call!(
                seen,
                "Book.reading_progress",
                book.reading_progress(at, NonLinear::OutOfFlow)
            );
            let _ = call!(
                seen,
                "Book.reading_progress_with",
                book.reading_progress_with(at, NonLinear::OutOfFlow, &Default::default())
            );
            call!(
                seen,
                "Book.dictionary_lookup",
                book.dictionary_lookup(at, offset)
            )
            .unwrap();
            call!(seen, "Book.word_range_at", book.word_range_at(at)).unwrap();
            call!(seen, "Book.sentence_range_at", book.sentence_range_at(at)).unwrap();
            let _ = call!(
                seen,
                "BookSession.word_range_at",
                session.word_range_at(at, &settings)
            );
            let _ = call!(
                seen,
                "BookSession.sentence_range_at",
                session.sentence_range_at(at, &settings)
            );
            let _ = call!(seen, "Book.cfi_for_position", book.cfi_for_position(at));
            let _ = call!(
                seen,
                "ChapterCfi.cfi_for",
                chapter_cfi.cfi_for(CharOffset::new(offset))
            );
            let _ = call!(
                seen,
                "ChapterCfi.cfi_with_text",
                chapter_cfi.cfi_with_text(CharOffset::new(offset), offset)
            );
            for page in &pages {
                let _ = call!(seen, "Page.line_of", page.line_of(at));
                let _ = call!(seen, "Page.line_index_of", page.line_index_of(at));
                let _ = call!(seen, "Page.caret_rect", page.caret_rect(at));
                for line in page.lines() {
                    let _ = call!(seen, "Page.caret_rect_on", page.caret_rect_on(line, at));
                }
            }

            let item = call!(seen, "TocItem.at", TocItem::at("x", at));
            let builder = BookBuilder::new().chapter_html("c.xhtml", xhtml("", "<p>あ</p>"));
            let builder = call!(
                seen,
                "BookBuilder.toc_entry",
                builder.toc_entry(item.clone())
            );
            let builder = call!(seen, "BookBuilder.landmark", builder.landmark(item.clone()));
            let builder = call!(
                seen,
                "BookBuilder.page_list_entry",
                builder.page_list_entry(item.clone())
            );
            if let Ok(built) = builder.build() {
                for entry in built.toc() {
                    let _ = built.toc_position(entry);
                }
            }

            // 章の範囲、本の範囲、読み上げと検索の始めと終わり。
            let mut speech = SpeechOptions::default();
            speech.from = Some(at);
            let mut ssml = SsmlOptions::default();
            ssml.speech = speech.clone();
            let _ = call!(seen, "Book.ssml", book.ssml(&ssml));
            let _ = call!(
                seen,
                "Book.ssml_with",
                book.ssml_with(&ssml, &Default::default())
            );
            let _ = call!(seen, "BookSession.ssml", session.ssml(&settings, &ssml));
            let _ = call!(
                seen,
                "BookSession.ssml_with",
                session.ssml_with(&settings, &ssml, LayoutControl::new())
            );
            let chapter_view = book.chapter(0).unwrap();
            let _ = call!(seen, "Chapter.ssml", chapter_view.ssml(&ssml));
            let chapter_view = book.chapter(0).unwrap();
            let _ = call!(
                seen,
                "Chapter.speech_segments",
                chapter_view.speech_segments(&speech)
            );
            speech.from = None;
            speech.to = Some(at);
            let _ = book.chapter(0).unwrap().speech_segments(&speech);

            for other in EXTREMES {
                let range = call!(
                    seen,
                    "TextRange.new",
                    TextRange::new(CharOffset::new(offset), CharOffset::new(other))
                );
                let _ = call!(
                    seen,
                    "TextRange.empty_at",
                    TextRange::empty_at(CharOffset::new(other))
                );
                let _ = call!(
                    seen,
                    "TextRange.contains",
                    range.contains(CharOffset::new(other))
                );
                let _ = call!(seen, "TextRange.intersects", range.intersects(range));
                let _ = call!(seen, "TextRange.len", range.len());
                let _ = call!(seen, "TextRange.is_empty", range.is_empty());
                let _ = call!(seen, "TextRange.start", range.start());
                let _ = call!(seen, "TextRange.end", range.end());
                let in_chapter = call!(seen, "ChapterRange.new", ChapterRange::new(chapter, range));
                let _ = call!(seen, "ChapterRange.contains", in_chapter.contains(at));
                let _ = call!(
                    seen,
                    "ChapterRange.intersects",
                    in_chapter.intersects(in_chapter)
                );
                let _ = call!(seen, "ChapterRange.len", in_chapter.len());
                let _ = call!(seen, "ChapterRange.is_empty", in_chapter.is_empty());
                let _ = call!(seen, "ChapterRange.start", in_chapter.start());
                let _ = call!(seen, "ChapterRange.end", in_chapter.end());
                let _ = call!(seen, "ChapterRange.range", in_chapter.range());
                let _ = call!(
                    seen,
                    "ChapterRange.chapter_index",
                    in_chapter.chapter_index()
                );
                call!(seen, "Book.text_in", book.text_in(in_chapter)).unwrap();
                call!(seen, "Book.word_ranges_in", book.word_ranges_in(in_chapter)).unwrap();
                let _ = call!(
                    seen,
                    "Book.cfi_for_chapter_range",
                    book.cfi_for_chapter_range(in_chapter)
                );
                let _ = call!(
                    seen,
                    "ChapterCfi.cfi_for_range",
                    chapter_cfi.cfi_for_range(range)
                );
                let _ = call!(
                    seen,
                    "ChapterCfi.cfi_for_range_with_text",
                    chapter_cfi.cfi_for_range_with_text(range, other)
                );
                let _ = call!(
                    seen,
                    "Book.dictionary_context",
                    book.dictionary_context(in_chapter, other)
                );
                let _ = call!(
                    seen,
                    "A11yTree.node_for_range",
                    tree.node_for_range(in_chapter)
                );
                let _ = call!(seen, "A11yTree.nodes_in", tree.nodes_in(in_chapter).count());
                let mut found = hit.clone();
                found.range = in_chapter;
                let _ = call!(seen, "Book.hit_context", book.hit_context(&found, other));
                let _ = call!(seen, "SearchHit.position", found.position());

                let mut options = SearchOptions::default();
                options.chapter_start = chapter;
                options.chapter_end = Some(other);
                options.after = Some(in_chapter);
                options.max_hits = offset;
                let _ = call!(seen, "Book.search", book.search("文", &options));
                let _ = call!(
                    seen,
                    "Book.search_each",
                    book.search_each("文", &options, &mut |_| { true })
                );
                let _ = call!(
                    seen,
                    "BookSession.search",
                    session.search("文", &settings, &options)
                );
                let _ = call!(
                    seen,
                    "BookSession.search_each",
                    session.search_each("文", &settings, &options, &mut |_| { true })
                );
                let token = CancelToken::new();
                let _ = call!(
                    seen,
                    "Book.search_with",
                    book.search_with("文", &options, &token)
                );
                let _ = call!(
                    seen,
                    "Book.search_each_with",
                    book.search_each_with("文", &options, &mut |_| { true }, &token)
                );
                let _ = call!(
                    seen,
                    "BookSession.search_with",
                    session.search_with("文", &settings, &options, LayoutControl::new())
                );
                let _ = call!(
                    seen,
                    "BookSession.search_each_with",
                    session.search_each_with(
                        "文",
                        &settings,
                        &options,
                        &mut |_| { true },
                        LayoutControl::new()
                    )
                );

                let end = BookPosition::new(other, CharOffset::new(offset));
                let across = call!(seen, "BookRange.new", BookRange::new(at, end));
                let _ = call!(seen, "BookRange.start", across.start());
                let _ = call!(seen, "BookRange.end", across.end());
                let _ = call!(seen, "BookRange.is_empty", across.is_empty());
                let _ = call!(
                    seen,
                    "BookRange.chapter_ranges",
                    across.chapter_ranges(&book)
                )
                .map(|found| found.ranges.len());
                call!(seen, "Book.text_in", book.text_in(across)).unwrap();
                let _ = call!(seen, "Book.cfi_for_range", book.cfi_for_range(across));

                let highlight = call!(seen, "Highlight.new", Highlight::new(in_chapter, red));
                for page in &mut pages {
                    let _ = call!(seen, "Page.rects_for_range", page.rects_for_range(across));
                    let _ = call!(
                        seen,
                        "Page.highlight_rects",
                        page.highlight_rects(in_chapter, red)
                    );
                    let _ = call!(seen, "Page.with_range", page.clone().with_range(in_chapter));
                    call!(
                        seen,
                        "Page.apply_highlights",
                        page.apply_highlights(std::slice::from_ref(&highlight))
                    );
                }
            }
        }
    }

    let (wanted, all) = entry_points();
    // 一覧の書き方が変わって拾えなくなると、呼び忘れに気づけない。
    assert!(
        wanted.len() >= 60,
        "read only {} entry points",
        wanted.len()
    );
    // 消えた口や書き間違いの名前を、呼んだことにしない。
    let unknown: Vec<_> = seen.difference(&all).collect();
    assert!(unknown.is_empty(), "not in the API list: {unknown:#?}");
    let missing: Vec<_> = wanted.difference(&seen).collect();
    assert!(missing.is_empty(), "not called here: {missing:#?}");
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

#[test]
fn points_and_fractions_of_any_value_are_taken_without_panicking() {
    let epub = single_chapter_epub("t", "", "<h1>見出し</h1><p>本文の文章です。</p>");
    let (book, pages, errors, _) =
        open_and_layout("untrusted-point", "epub", &epub, &small_settings());
    let book = book.unwrap();
    assert!(!pages.is_empty(), "{errors:?}");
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
        let _ = book.position_at_fraction(x, NonLinear::OutOfFlow);
        let _ = book.position_at_fraction_with(x, NonLinear::InFlow, &Default::default());
        for y in numbers {
            for page in &pages {
                let _ = page.position_at_point((x, y));
                let _ = page.char_at_point((x, y));
                let _ = page.link_at_point((x, y));
                let _ = page.line_at_point((x, y));
            }
        }
    }
}
