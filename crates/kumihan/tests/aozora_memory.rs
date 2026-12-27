//! 長いテキストの本を開くあいだの確保の最大値が、本文の量に見合うことを確かめる。確保の最大値は
//! 割り当ての大きさから数えるので、機械の速さによらず、毎回ほぼ同じ値になる。確保の数え方が
//! 他のテストに混ざらないよう、このファイルのテストは 1 つだけにする。
#![cfg(feature = "aozora")]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use hayate_kumihan::{open_bytes, Format};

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
fn peak_stays_near_the_text_for_a_long_book_with_a_few_wide_characters() {
    // 英文に引用符やダッシュが混ざる、行で折り返した本の形。
    let line = "“So it is,” he said, and went on to the next thing — as before.\n";
    let text = format!("題\n著者\n\n{}", line.repeat(30_000));
    let before = CURRENT.load(Ordering::Relaxed);
    PEAK.store(before, Ordering::Relaxed);
    let book = open_bytes(text.as_bytes(), Format::Aozora).unwrap();
    let growth = PEAK.load(Ordering::Relaxed) - before;
    drop(book);
    assert!(
        growth < 14 * text.len(),
        "peak {growth} bytes for {} bytes of text",
        text.len()
    );
}
