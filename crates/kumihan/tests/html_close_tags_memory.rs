//! 閉じタグの対応の表が、細工した章で大きくならないことを確かめる。
//! 確保の最大値は割り当ての回数と大きさから数えるので、機械の速さによらず、毎回同じ値になる。
//! 確保の数え方が他のテストに混ざらないよう、このファイルのテストは 1 つだけにする。

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use hayate_kumihan::book::chapter_plain_text;
use hayate_kumihan::Book;

// No `unsafe` was added to the library itself: the `unsafe impl` below is a
// test-only allocator that counts allocated bytes, and a test binary is not
// shipped.
/// 確保しているバイト数と、その最大値を数える割り当て器。
struct Counting;

static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grown(by: usize) {
    let now = CURRENT.fetch_add(by, Ordering::Relaxed) + by;
    PEAK.fetch_max(now, Ordering::Relaxed);
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            grown(layout.size());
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
            if new_size >= layout.size() {
                grown(new_size - layout.size());
            } else {
                CURRENT.fetch_sub(layout.size() - new_size, Ordering::Relaxed);
            }
        }
        new
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// 章の本文を読む間に確保が増えた最大のバイト数が、章の長さの何倍か。
fn peak_per_input_byte(tags: &str, count: usize) -> f64 {
    let html = format!("<html><body>{}</body></html>", tags.repeat(count));
    let book = Book::from_html(&html, "c.xhtml").expect("the chapter opens");
    let before = CURRENT.load(Ordering::Relaxed);
    PEAK.store(before, Ordering::Relaxed);
    let plain = chapter_plain_text(&book.chapters()[0]);
    let growth = PEAK.load(Ordering::Relaxed).saturating_sub(before);
    drop(plain);
    growth as f64 / html.len() as f64
}

#[test]
fn close_tag_tables_stay_small_for_crafted_chapters() {
    // (並べるタグ、数、章の長さの何倍まで)。
    for (tags, count, limit) in [
        // 対応が付かないタグは、表に残らない。
        ("<svg>", 600_000, 0.1),
        ("</svg>", 500_000, 0.1),
        ("</template>", 270_000, 0.1),
        // 下ごしらえの表は、開きタグごとに 8 バイトと、開きタグの間の閉じタグごとに 4 バイト（順に
        // 章の 1 文字あたり約 0.8、0.6、0.5 バイト）。上限は、`Vec` を伸ばすときの余りと本文の読みの分を
        // 含めて測った値（順に 1.4、2.1、1.7 ぐらい）に余裕を足した値。数を変えると、余りの量も変わる。
        ("<template>", 300_000, 1.7),
        ("<template></template>", 140_000, 2.4),
        ("<template><template></template></template>", 70_000, 2.0),
    ] {
        let ratio = peak_per_input_byte(tags, count);
        println!("{tags} x {count}: {ratio:.2}");
        assert!(ratio <= limit, "{tags} x {count}: {ratio:.2} > {limit}");
    }
}
