//! 1 字を 65,536 字形にする字体（`fonts/HayateTestBomb.ttf`、`ccmp` の置き換えを 4 段重ねたもの）で
//! 1 つの段落を組んでも、字形の数と確保が上限の内に収まることを確かめる。確保の最大値は割り当ての
//! 回数と大きさから数えるので、機械の速さによらず毎回同じ値になる。確保の数え方が他のテストに
//! 混ざらないよう、このファイルのテストは 1 つだけにする。
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use hayate_kumihan::display::DisplayItem;
use hayate_kumihan::{Book, Engine, LayoutSettings};

// No `unsafe` was added to the library itself: the `unsafe impl` below is a
// test-only allocator that counts allocated bytes, and a test binary is not
// shipped.
/// 確保しているバイト数と、その最大値を数える割り当て器。
struct Counting;

static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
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
const BOMB: &[u8] = include_bytes!("fonts/HayateTestBomb.ttf");

/// 確保が増えてよい最大のバイト数。字形の上限が効けば、1,000 字の段落で数 MiB から数十 MiB で
/// 済む。上限が無いと、1 字が 65,536 字形になり、1,000 字で 10 GiB を超える。
const LIMIT: usize = 100 << 20;

#[test]
fn a_font_that_makes_65536_glyphs_of_one_character_stays_within_the_bounds() {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    engine.load_user_font_bytes(SERIF).unwrap();
    let family = engine.load_user_font_bytes(BOMB).unwrap().families[0].clone();
    let count = 1000;
    let html = format!("<p>{}</p>", "あ".repeat(count));
    let book = Book::from_html(&html, "t").unwrap();
    let mut session = engine.session(book).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = family;
    let (glyphs, growth) = peak_growth(|| {
        let laid = session.layout(&settings).unwrap();
        laid.pages
            .iter()
            .flat_map(|page| page.items())
            .filter(|item| matches!(item, DisplayItem::Glyph(_)))
            .count()
    });
    // 字形の数は文字の数に比例する（細工された字体の字形は使わず、次の面の字で組む）。
    assert!(
        (count..=count * 8).contains(&glyphs),
        "{glyphs} glyphs for {count} characters"
    );
    assert!(growth < LIMIT, "layout grew by {} MiB", growth >> 20);
}
