//! 細工した章（2 文字の文を 32 MiB 近く並べたもの）を読み上げの関数に渡しても、
//! 確保が上限の内に収まることを確かめる。確保の最大値は割り当ての回数と大きさから数えるので、
//! 機械の速さによらず、毎回同じ値になる。確保の数え方が他のテストに混ざらないよう、
//! このファイルのテストは 1 つだけにする。
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use hayate_kumihan::speech::{SpeechOptions, SsmlOptions};
use hayate_kumihan::Book;

/// What one call gives from one chapter at most.
const MAX_SENTENCES_PER_CHAPTER: usize = 200_000;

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

/// 確保が増えてよい最大のバイト数。章の本文の解析と字の並び（約 120 MiB）と、
/// 上限までの文の分だけで、文の数には比例しない。文ごとに 400 バイトほど使う作りでは
/// 520 万文で 2 GiB を超える。
const LIMIT: usize = 300 << 20;

#[test]
fn a_chapter_of_millions_of_short_sentences_stays_within_the_memory_bound() {
    // 1 文が 6 バイトなので、31 MiB ほどで 520 万文になる（上限の 20 倍以上）。
    let sentences = 5_200_000;
    let html = format!("<p>{}</p>", "あ。".repeat(sentences));
    assert!(html.len() < 32 * 1024 * 1024);
    let book = Book::from_html(&html, "c.xhtml").unwrap();
    drop(html);

    let chapter = book.chapter(0).unwrap();
    let (speech, growth) =
        peak_growth(|| chapter.speech_segments(&SpeechOptions::default()).unwrap());
    assert_eq!(speech.segments.len(), MAX_SENTENCES_PER_CHAPTER);
    assert!(speech.truncated);
    assert!(
        growth < LIMIT,
        "speech_segments grew by {} MiB",
        growth >> 20
    );

    let (ssml, growth) = peak_growth(|| chapter.ssml(&SsmlOptions::default()).unwrap());
    assert_eq!(ssml.marks.len(), MAX_SENTENCES_PER_CHAPTER);
    assert!(ssml.truncated);
    assert!(growth < LIMIT, "chapter_ssml grew by {} MiB", growth >> 20);
}
