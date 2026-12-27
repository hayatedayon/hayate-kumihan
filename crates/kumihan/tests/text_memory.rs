//! 素の文字列から本を作るあいだの確保の最大値が、作る章の大きさに見合うことを確かめる。確保の
//! 最大値は割り当ての大きさから数えるので、機械の速さによらず、毎回ほぼ同じ値になる。確保の
//! 数え方が他のテストに混ざらないよう、このファイルのテストは 1 つだけにする。

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use hayate_kumihan::Book;

// No `unsafe` was added to the library itself: the `unsafe impl` below is a
// test-only allocator that counts allocated bytes, and a test binary is not
// shipped.
/// 確保しているバイト数と、その最大値を数える割り当て器。
struct Counting;

static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grew(by: usize) {
    let now = CURRENT.fetch_add(by, Ordering::Relaxed) + by;
    PEAK.fetch_max(now, Ordering::Relaxed);
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            grew(layout.size());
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
                grew(new_size - layout.size());
            } else {
                CURRENT.fetch_sub(layout.size() - new_size, Ordering::Relaxed);
            }
        }
        new
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[test]
fn peak_stays_near_the_chapter_for_a_text_of_short_lines() {
    // 改行と実体になる字で、章は本文の 2.75 倍になる。
    let text = "x<y\n".repeat(200_000);
    let before = CURRENT.load(Ordering::Relaxed);
    PEAK.store(before, Ordering::Relaxed);
    let book = Book::from_text(&text, "題").unwrap();
    let growth = PEAK.load(Ordering::Relaxed) - before;
    drop(book);
    assert!(
        growth < 7 * text.len() / 2,
        "peak {growth} bytes for {} bytes of text",
        text.len()
    );
}
