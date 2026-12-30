//! 読み上げの木と組んだページを結ぶ呼びが、書き込み先を使い回せば確保を増やさないことを
//! 確かめる。確保の回数は割り当て器で数える。数え方が他のテストに混ざらないよう、この
//! ファイルのテストは 1 つだけにする。
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use hayate_kumihan::{Book, Engine, LayoutSettings};

// No `unsafe` was added to the library itself: the `unsafe impl` below is a
// test-only allocator that counts allocations, and a test binary is not
// shipped.
/// 確保と確保し直しの回数を数える割り当て器。
struct Counting;

static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn allocations(work: impl FnOnce()) -> usize {
    let before = ALLOCATIONS.load(Ordering::Relaxed);
    work();
    ALLOCATIONS.load(Ordering::Relaxed) - before
}

#[test]
fn a_second_call_into_the_same_vector_does_not_allocate() {
    let html = format!("<p>{}</p>", "<em>あ</em>いうえ".repeat(40)).repeat(3);
    let book = Book::from_html(&html, "t").expect("book");
    let tree = book
        .chapter(0)
        .expect("chapter 0")
        .accessibility_tree()
        .expect("tree");
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    engine
        .load_user_font_bytes(include_bytes!("fonts/HayateTestSerif.ttf"))
        .expect("font");
    let mut session = engine.session(book).expect("session");
    let pages = session
        .layout(&LayoutSettings::default())
        .expect("layout")
        .pages;
    let page = &pages[0];
    let mut runs = Vec::new();
    tree.line_runs_on(page, &mut runs);
    assert!(runs.len() > 10);
    assert_eq!(allocations(|| tree.line_runs_on(page, &mut runs)), 0);
    let mut rects = Vec::new();
    tree.bounds_of(page, 1, &mut rects);
    assert!(!rects.is_empty());
    assert_eq!(allocations(|| tree.bounds_of(page, 1, &mut rects)), 0);
}
