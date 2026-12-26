//! `BookSession::paginate` は章を組むたびにページを捨てる。本全体のページを同時に持つ `layout` より、
//! 確保の最大値が小さいことを確かめる。確保の数え方が他のテストに混ざらないよう、このファイルの
//! テストは 1 つだけにする。
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use hayate_kumihan::{Book, Chapter, Engine, LayoutControl, LayoutSettings};

// No `unsafe` was added to the library itself: the `unsafe impl` below is a
// test-only allocator that counts allocated bytes, and a test binary is not
// shipped.
/// 確保しているバイト数と、その最大値を数える割り当て器。
struct Counting;

static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
/// 1 MiB 以上の確保（と、そこまでの伸び）の回数。
static BIG: AtomicUsize = AtomicUsize::new(0);
const BIG_SIZE: usize = 1 << 20;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if layout.size() >= BIG_SIZE {
            BIG.fetch_add(1, Ordering::Relaxed);
        }
        if !ptr.is_null() {
            let now = CURRENT.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            PEAK.fetch_max(now, Ordering::Relaxed);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        CURRENT.fetch_sub(layout.size(), Ordering::Relaxed);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new = unsafe { System.realloc(ptr, layout, new_size) };
        if new_size >= BIG_SIZE && layout.size() < BIG_SIZE {
            BIG.fetch_add(1, Ordering::Relaxed);
        }
        if !new.is_null() {
            let now = if new_size >= layout.size() {
                CURRENT.fetch_add(new_size - layout.size(), Ordering::Relaxed) + new_size
                    - layout.size()
            } else {
                CURRENT.fetch_sub(layout.size() - new_size, Ordering::Relaxed)
                    - (layout.size() - new_size)
            };
            PEAK.fetch_max(now, Ordering::Relaxed);
        }
        new
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// `work` の間に、確保が増えた最大のバイト数。
fn peak_growth<T>(work: impl FnOnce() -> T) -> (T, usize) {
    let before = CURRENT.load(Ordering::Relaxed);
    PEAK.store(before, Ordering::Relaxed);
    let out = work();
    let growth = PEAK.load(Ordering::Relaxed).saturating_sub(before);
    (out, growth)
}

const SERIF: &[u8] = include_bytes!("fonts/HayateTestSerif.ttf");

#[test]
fn paginate_keeps_less_in_memory_than_a_layout() {
    let mut book = Book::default();
    for i in 0..24 {
        let mut chapter = Chapter::default();
        chapter.href = format!("c{i}.xhtml");
        let body = "<p>これは章の本文の段落で、ページを何枚か使う長さにします。</p>".repeat(200);
        chapter.xhtml = format!("<html><body>{body}</body></html>");
        chapter.linear = true;
        book.chapters.push(chapter);
    }
    for threads in [1, 4] {
        let mut engine = Engine::builder()
            .system_fonts(false)
            .max_layout_threads(threads)
            .build();
        let font = engine.load_user_font_bytes(SERIF).unwrap();
        let mut settings = LayoutSettings::default();
        settings.font_family = font.families[0].clone();
        let mut session = engine.session(book.clone()).unwrap();
        // 字体の用意と覚えを、先に温める。
        drop(session.layout(&settings).unwrap());

        let (layout, whole) = peak_growth(|| session.layout(&settings).unwrap());
        let pages = layout.pages.len();
        drop(layout);
        let (paginated, counted) =
            peak_growth(|| session.paginate(&settings, LayoutControl::new()).unwrap());
        assert_eq!(paginated.pagination.page_count(), pages);
        println!("threads={threads} pages={pages} layout={whole} paginate={counted}");
        assert!(
            counted < whole / 2,
            "threads={threads}: paginate {counted} bytes, layout {whole} bytes"
        );
    }
}
