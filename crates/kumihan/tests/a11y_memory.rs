//! 読み上げの木を作るときの確保の回数が、節の数に見合うことを確かめる。

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use hayate_kumihan::BookBuilder;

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
    let html = format!("<html><body>{}</body></html>", para.repeat(1000));
    let book = BookBuilder::new()
        .chapter_html("c.xhtml", html)
        .build()
        .expect("a book of one chapter");

    let before = COUNT.load(Ordering::Relaxed);
    let tree = book
        .chapter(0)
        .unwrap()
        .accessibility_tree()
        .expect("chapter 0");
    let allocations = COUNT.load(Ordering::Relaxed) - before;
    let nodes = tree.len();
    assert!(
        allocations <= nodes * 10,
        "{allocations} allocations for {nodes} nodes"
    );

    // 数えるのは全体なので、章の数の確かめも同じテストの中で続ける。
    // リンクの無い章の確保は、本の章の数によらない。
    let one = all_trees(1, "<p>a</p>").0;
    let (all, chapters) = all_trees(1000, "<p>a</p>");
    assert_eq!(
        all,
        one * chapters,
        "{all} for {chapters} chapters, {one} for one"
    );
    // ほかの章へのリンクがあっても、全章の木の確保は章の数に比例する。
    let linking = "<p><a href=\"c1.xhtml#h\">a</a><span id=\"h\">b</span></p>";
    let (few, _) = all_trees(200, linking);
    let (many, _) = all_trees(800, linking);
    assert!(many <= few * 5, "{few} for 200 chapters, {many} for 800");
}

/// 同じ本文の章が `chapters` 個ある本の、全部の章の木を作る確保の回数と章の数。
fn all_trees(chapters: usize, body: &str) -> (usize, usize) {
    let html = format!("<html><body>{body}</body></html>");
    let mut builder = BookBuilder::new();
    for i in 0..chapters {
        builder = builder.chapter_html(format!("c{i}.xhtml"), html.clone());
    }
    let book = builder.build().expect("a book");
    let before = COUNT.load(Ordering::Relaxed);
    for i in 0..chapters {
        assert!(book.chapter(i).unwrap().accessibility_tree().is_ok());
    }
    (COUNT.load(Ordering::Relaxed) - before, chapters)
}
