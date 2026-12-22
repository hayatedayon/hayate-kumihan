//! 属性の多い祖先の下に段落を並べた章を組んだとき、確保が段落の数に比例して増え続けないことを確かめる。
//! 祖先の経路は、ブロックと行内ごとに写される。写しが持つ文字列の合計に上限が無いと、属性が大きい
//! 祖先 1 つで、段落の数だけ属性の写しが増える。確保の最大値は割り当ての回数と大きさから数えるので、
//! 機械の速さによらず、毎回同じ値になる。確保の数え方が他のテストに混ざらないよう、
//! このファイルのテストは 1 つだけにする。
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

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

/// 属性を 31 個、値を 8,000 字ずつ持つ祖先の下に、段落を `paragraphs` 個並べた章。
fn chapter(paragraphs: usize) -> String {
    let mut div = String::from("<div");
    for i in 0..31 {
        div.push_str(&format!(" a{i}=\"{}\"", "v".repeat(8000)));
    }
    div.push('>');
    format!(
        "<html><body>{div}{}</div></body></html>",
        "<p>a</p>".repeat(paragraphs)
    )
}

/// 値が空の短い属性を 31 個ずつ持つ `div` を 200 段重ね、その下に段落を `paragraphs` 個並べた章。
fn short_attribute_chapter(paragraphs: usize) -> String {
    let mut open = String::new();
    for _ in 0..200 {
        open.push_str("<div");
        for i in 0..31 {
            open.push_str(&format!(" a{i}=\"\""));
        }
        open.push('>');
    }
    format!(
        "<html><body>{open}{}{}</body></html>",
        "<p>a</p>".repeat(paragraphs),
        "</div>".repeat(200)
    )
}

/// 章を開いて組んだときに、確保が増えた最大のバイト数。
fn layout_growth(engine: &mut Engine, settings: &LayoutSettings, html: String) -> usize {
    let book = Book::from_html(&html, "c.xhtml").unwrap();
    drop(html);
    let mut session = engine.session(book).unwrap();
    let (laid, growth) = peak_growth(|| session.layout(settings));
    assert!(!laid.unwrap().pages.is_empty());
    growth
}

/// 増えてよい最大のバイト数。上限のあとは、段落 1 つあたり数 KB の増えだけになる。
const LIMIT: usize = 400 << 20;
/// 短い属性の形で増えてよい最大のバイト数。上限は 384 MiB なので、そのあとの増えを足した値にする。
const SHORT_LIMIT: usize = 640 << 20;
/// 段落を 1,200 個増やしたときに、増えてよい最大のバイト数。
const SLOPE_LIMIT: usize = 24 << 20;

#[test]
fn paragraphs_under_an_attribute_heavy_ancestor_do_not_grow_memory_in_proportion() {
    let mut engine = Engine::new();
    let font = engine
        .load_user_font_bytes(include_bytes!("fonts/HayateTestSerif.ttf"))
        .expect("the test font loads");
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();

    let small = layout_growth(&mut engine, &settings, chapter(1_200));
    let large = layout_growth(&mut engine, &settings, chapter(2_400));
    println!("small {} MiB, large {} MiB", small >> 20, large >> 20);
    assert!(
        small < LIMIT,
        "1,200 paragraphs grew by {} MiB",
        small >> 20
    );
    assert!(
        large < LIMIT,
        "2,400 paragraphs grew by {} MiB",
        large >> 20
    );
    assert!(
        large.saturating_sub(small) < SLOPE_LIMIT,
        "1,200 more paragraphs grew memory by {} MiB",
        large.saturating_sub(small) >> 20
    );

    // 2 つ目の形: 値の空の短い属性を多く並べた祖先。文字列の長さだけを数えると、ほとんど数えもれる。
    let small = layout_growth(&mut engine, &settings, short_attribute_chapter(1_000));
    let large = layout_growth(&mut engine, &settings, short_attribute_chapter(2_000));
    println!(
        "short attrs: small {} MiB, large {} MiB",
        small >> 20,
        large >> 20
    );
    assert!(
        small < SHORT_LIMIT,
        "1,000 paragraphs grew by {} MiB",
        small >> 20
    );
    assert!(
        large < SHORT_LIMIT,
        "2,000 paragraphs grew by {} MiB",
        large >> 20
    );
    assert!(
        large.saturating_sub(small) < SLOPE_LIMIT,
        "1,000 more paragraphs grew memory by {} MiB",
        large.saturating_sub(small) >> 20
    );
}
