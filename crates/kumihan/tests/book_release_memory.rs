//! 本とセッションの覚えを手放すと、確保している量が減り、組んだページは変わらないことを確かめる。
//! 確保の数え方が他のテストに混ざらないよう、このファイルのテストは 1 つだけにする。

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use hayate_kumihan::{Book, BookBuilder, Engine, LayoutSettings, SearchOptions};

// No `unsafe` was added to the library itself: the `unsafe impl` below is a
// test-only allocator that counts allocated bytes, and a test binary is not
// shipped.
/// 確保しているバイト数を数える割り当て器。
struct Counting;

static CURRENT: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            CURRENT.fetch_add(layout.size(), Ordering::Relaxed);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        CURRENT.fetch_sub(layout.size(), Ordering::Relaxed);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new = unsafe { System.realloc(ptr, layout, new_size) };
        if !new.is_null() {
            CURRENT.fetch_add(new_size, Ordering::Relaxed);
            CURRENT.fetch_sub(layout.size(), Ordering::Relaxed);
        }
        new
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const CHAPTERS: usize = 24;

/// 章ごとに違う CSS を持つ本と、本文のバイト数の合計。
fn book() -> (Book, usize) {
    let mut builder = BookBuilder::new().title("t").language("ja");
    let mut bytes = 0;
    for i in 0..CHAPTERS {
        let body = format!("<p class=\"a{i}\">{i} 章の本文。</p>").repeat(60);
        let xhtml = format!(
            "<html><head><style>.a{i} {{ margin-left: {i}px }}</style></head><body>{body}</body></html>"
        );
        bytes += xhtml.len();
        builder = builder.chapter_html(format!("c{i}.xhtml"), xhtml);
    }
    (builder.build().unwrap(), bytes)
}

fn held() -> usize {
    CURRENT.load(Ordering::Relaxed)
}

#[test]
fn releasing_memory_of_a_book_gives_back_what_it_read_and_keeps_the_results() {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    engine
        .load_user_font_bytes(include_bytes!("fonts/HayateTestSerif.ttf"))
        .unwrap();
    let (book, text_bytes) = book();
    let settings = LayoutSettings::default();
    let mut session = engine.session(&book).unwrap();
    let want = format!("{:?}", session.layout(&settings).unwrap().pages);
    // 検索は、章の本文と隠れた字の範囲を覚える。
    let found = session
        .search("本文", &settings, &SearchOptions::default())
        .unwrap();
    assert!(!found.hits.is_empty());

    let before = held();
    session.release_memory();
    let freed = before.saturating_sub(held());
    // 章の本文の覚えは章の写しと本文を持つので、少なくとも本文の大きさは戻る。
    assert!(freed > text_bytes, "{freed} of {text_bytes}");

    // 手放した物が無ければ、何も変わらない。
    let before = held();
    session.release_memory();
    book.release_memory();
    assert!(held() <= before);

    assert_eq!(
        format!("{:?}", session.layout(&settings).unwrap().pages),
        want
    );
    let again = session
        .search("本文", &settings, &SearchOptions::default())
        .unwrap();
    assert_eq!(format!("{again:?}"), format!("{found:?}"));
}
