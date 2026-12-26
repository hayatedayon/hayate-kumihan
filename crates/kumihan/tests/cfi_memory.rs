//! 位置と CFI の行き来 1 回の確保の回数が、本の章の数で増えないことを確かめる。回数は機械の速さに
//! よらず、毎回同じ値になる。確保の数え方が他のテストに混ざらないよう、このファイルのテストは
//! 1 つだけにする。
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use hayate_kumihan::{Book, BookPosition, Chapter, CharOffset};

// No `unsafe` was added to the library itself: the `unsafe impl` below is a
// test-only allocator that counts allocations, and a test binary is not
// shipped.
/// 確保の回数を数える割り当て器。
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

fn book(chapters: usize) -> Book {
    let mut book = Book::default();
    for i in 0..chapters {
        let mut chapter = Chapter::default();
        chapter.href = format!("{i}.xhtml");
        chapter.xhtml = "<html><head></head><body><p>本文です。</p></body></html>".to_string();
        chapter.spine_index = i;
        chapter.idref = Some(format!("item{i}"));
        chapter.itemref_id = Some(format!("ref{i}"));
        book.chapters.push(chapter);
    }
    book
}

/// 最後の章の位置を CFI にして読み戻す間の、確保の回数。
fn allocations(book: &Book) -> usize {
    let position = BookPosition::new(book.chapters.len() - 1, CharOffset::new(2));
    let before = ALLOCATIONS.load(Ordering::Relaxed);
    let cfi = book.cfi_for_position(position).expect("a CFI");
    assert_eq!(book.resolve_cfi(&cfi).expect("the position"), position);
    ALLOCATIONS.load(Ordering::Relaxed) - before
}

#[test]
fn a_position_and_its_cfi_cost_no_more_in_a_book_of_many_chapters() {
    let (few, many) = (book(20), book(2000));
    let (few, many) = (allocations(&few), allocations(&many));
    // 章の番号の桁が増える分の差は許す。章ごとに確保すると、数千の差になる。
    assert!(many < few + 20, "{few} allocations, then {many}");
}
