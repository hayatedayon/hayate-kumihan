//! 行より長いルビを分けるときに写す量が、字数に比例することを、確保したバイト数の合計で
//! 確かめる。行ごとに残りを写すと、合計は字数の 2 乗で増える。確保の数え方が他のテストに
//! 混ざらないよう、このファイルのテストは 1 つだけにする。
#![cfg(feature = "epub")]

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{epub_bytes, xhtml, EpubItem};
use hayate_kumihan::{formats::Format, Engine, LayoutSettings, OpenOptions};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);

// No `unsafe` was added to the library itself: the `unsafe impl` below is a
// test-only allocator that counts allocated bytes, and a test binary is not
// shipped.
/// 確保したバイト数の合計を数える割り当て器。取り直しは、増えた分を数える。
struct Counting;

static TOTAL: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        TOTAL.fetch_add(layout.size(), Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        TOTAL.fetch_add(new_size.saturating_sub(layout.size()), Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// `body` の章を組むあいだに確保したバイト数の合計。
fn allocated(engine: &mut Engine, settings: &LayoutSettings, body: &str) -> usize {
    let item = EpubItem {
        id: "c",
        href: "c.xhtml",
        media: "application/xhtml+xml",
    };
    let bytes = epub_bytes(
        "t",
        &[item],
        &["c"],
        &[("c.xhtml", xhtml("", body).into_bytes())],
    );
    let book = OpenOptions::default()
        .open_bytes(&bytes, Format::Epub)
        .unwrap();
    let mut session = engine.session(book).unwrap();
    let before = TOTAL.load(Ordering::Relaxed);
    let pages = session.layout(settings).unwrap().pages;
    let total = TOTAL.load(Ordering::Relaxed) - before;
    assert!(pages.len() > 1, "{body:.80}");
    total
}

#[test]
fn a_long_ruby_copies_in_proportion_to_its_length() {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    let one = |n: usize| format!("{}<rt>{}</rt>", "字".repeat(n), "よ".repeat(n));
    let many = |n: usize| "字字<rt>よみ</rt>".repeat(n / 2);
    for (label, make) in [
        ("1 組", &one as &dyn Fn(usize) -> String),
        ("多くの組", &many),
    ] {
        for before in ["", "あ"] {
            let body = |n| format!("<p>{before}<ruby>{}</ruby></p>", make(n));
            // 先に 1 回組んで、初回だけの確保を除く。
            allocated(&mut engine, &settings, &body(5_000));
            let small = allocated(&mut engine, &settings, &body(5_000));
            let large = allocated(&mut engine, &settings, &body(20_000));
            eprintln!("{label} {before:?}: {small} -> {large}");
            assert!(large < small * 6, "{label} {before:?}: {small} -> {large}");
        }
    }
}
