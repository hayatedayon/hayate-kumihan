//! 章の形ごとに、組んだときの確保の最大のバイト数が、測った値から決めた上限を超えないことを確かめる。
//! 章が持つ要素は、タグ 1 つにつき表の行が高々 2 つ（本体と合成の行）で、ブロックと行内は祖先の経路を写さない。
//! 兄弟・子・子孫の一覧は、要素ごとに確保せず、親の子の並びの範囲として引く。
//! 入れ子を深くしたり、段落や行内の要素を増やしたりしても、確保の増えが要素の数に比例する範囲に収まる。
//! 確保の最大値は割り当ての回数と大きさから数えるので、機械の速さによらず、毎回同じ値になる。
//! 確保の数え方が他のテストに混ざらないよう、このファイルのテストは 1 つだけにする。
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

/// 章を開いて組んだときに、確保が増えた最大のバイト数。
fn layout_growth(engine: &mut Engine, settings: &LayoutSettings, html: String) -> usize {
    let book = Book::from_html(&html, "c.xhtml").unwrap();
    drop(html);
    let mut session = engine.session(book).unwrap();
    let (laid, growth) = peak_growth(|| session.layout(settings));
    assert!(!laid.unwrap().pages.is_empty());
    growth
}

fn attribute_heavy_ancestor(n: usize) -> String {
    let mut open = String::from("<div");
    for i in 0..31 {
        open.push_str(&format!(" a{i}=\"{}\"", "v".repeat(8000)));
    }
    open.push('>');
    format!("{open}{}</div>", "<p>a</p>".repeat(n))
}

fn short_attribute_ancestors(n: usize) -> String {
    let mut open = String::new();
    for _ in 0..200 {
        open.push_str("<div");
        for i in 0..31 {
            open.push_str(&format!(" a{i}=\"\""));
        }
        open.push('>');
    }
    format!("{open}{}{}", "<p>a</p>".repeat(n), "</div>".repeat(200))
}

fn nested_lists(n: usize) -> String {
    "<ul><li>x".repeat(n)
}

fn paragraphs(n: usize) -> String {
    "<p>a</p>".repeat(n)
}

fn inline_elements(n: usize) -> String {
    format!("<p>{}</p>", "<i>a</i>".repeat(n))
}

/// 兄弟・子孫・`:has()` の関係を全部使うスタイルシートと、段落。
fn relation_heavy_stylesheet(n: usize) -> String {
    format!(
        "<style>p:has(+ p) {{ color: red }} p ~ p {{ margin: 0 }} div:has(p span) {{ color: blue }} li:nth-child(odd) {{ color: green }}</style><div>{}</div>",
        "<p>a<span>b</span></p>".repeat(n)
    )
}

/// 1 つの親に子を `n` 個並べた章。兄弟の関係・`:has()`・`:nth-last-child` を使うスタイルシートつき。
fn many_children(n: usize) -> String {
    format!(
        "<style>li:has(+ li.x) {{ color: red }} li ~ li.x {{ margin: 0 }} li:nth-last-child(2) {{ color: blue }}</style><ul>{}</ul>",
        "<li>a</li><li class=\"x\">b</li>".repeat(n / 2)
    )
}

/// 深さ 250 の `div` の下に、段落を `n` 個並べた章。前の兄弟と `:nth-last-child` を使うスタイルシートつき。
fn deep_siblings(n: usize) -> String {
    format!(
        "<style>p + p {{ margin: 0 }} p:nth-last-child(3) {{ color: red }}</style>{}{}{}",
        "<div>".repeat(250),
        "<p>a</p>".repeat(n),
        "</div>".repeat(250)
    )
}

/// （形の名前、章の作り方、小さい方の大きさ、大きい方で増えてよい最大の KiB）。
/// 大きい方は、小さい方の 2 倍。上限は、測った値の約 1.5 倍。
type Shape = (&'static str, fn(usize) -> String, usize, usize);

const SHAPES: &[Shape] = &[
    ("attrs-heavy", attribute_heavy_ancestor, 1_200, 10800),
    ("attrs-short-200", short_attribute_ancestors, 1_000, 9300),
    ("nest", nested_lists, 2_000, 7500),
    ("p", paragraphs, 5_000, 43000),
    ("i", inline_elements, 5_000, 37000),
    ("relations-all", relation_heavy_stylesheet, 2_500, 39500),
    ("many-children", many_children, 2_500, 24500),
    ("deep-siblings", deep_siblings, 2_500, 23000),
];

#[test]
fn memory_grows_with_the_number_of_elements_not_with_depth_times_elements() {
    let mut engine = Engine::new();
    let font = engine
        .load_user_font_bytes(include_bytes!("fonts/HayateTestSerif.ttf"))
        .expect("the test font loads");
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();

    for &(name, build, n, limit) in SHAPES {
        let wrap = |body: String| format!("<html><body>{body}</body></html>");
        let small = layout_growth(&mut engine, &settings, wrap(build(n)));
        let large = layout_growth(&mut engine, &settings, wrap(build(2 * n)));
        println!(
            "{name}: n={n} {} KiB, n={} {} KiB",
            small >> 10,
            2 * n,
            large >> 10
        );
        assert!(
            large >> 10 <= limit,
            "{name}: {} elements grew by {} KiB (limit {limit} KiB)",
            2 * n,
            large >> 10,
        );
        // 大きさを 2 倍にして、確保の増えが 2 倍を大きく超えないこと（2 乗に増えないこと）。
        assert!(
            large <= 2 * small + (2 << 20),
            "{name}: n={n} grew by {} KiB, n={} by {} KiB",
            small >> 10,
            2 * n,
            large >> 10
        );
    }
}
