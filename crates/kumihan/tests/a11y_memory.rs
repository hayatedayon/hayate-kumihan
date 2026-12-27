//! 読み上げの木を作るときの確保の回数が、節の数に見合うことを確かめる。

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use hayate_kumihan::{assist, Book, Chapter};

/// 確保の回数を数える割り当て器。
struct Counting;

static COUNT: AtomicUsize = AtomicUsize::new(0);

// No `unsafe` was added to the library itself: the `unsafe impl` below is a
// test-only allocator that counts allocations, and a test binary is not
// shipped.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        COUNT.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[test]
fn building_the_tree_allocates_a_few_times_for_each_node() {
    let para =
        "<p class=\"c\" style=\"text-indent: 1em\">あいうえお<ruby>漢字<rt>かんじ</rt></ruby>\
                を<em class=\"e\">強く</em>読み<a href=\"#x\">ここ</a>へ進む。</p>";
    let mut chapter = Chapter::default();
    chapter.href = "c.xhtml".to_string();
    chapter.xhtml = format!("<html><body>{}</body></html>", para.repeat(1000));
    let mut book = Book::default();
    book.chapters.push(chapter);

    let before = COUNT.load(Ordering::Relaxed);
    let tree = assist::accessibility_tree(&book, 0).expect("chapter 0");
    let allocations = COUNT.load(Ordering::Relaxed) - before;
    let nodes = tree.len();
    assert!(
        allocations <= nodes * 10,
        "{allocations} allocations for {nodes} nodes"
    );
}
