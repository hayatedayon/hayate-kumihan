//! 細工した章を解析したとき、確保が増える最大のバイト数を測る。
//! 確保の最大値は割り当ての回数と大きさから数えるので、機械の速さによらず、毎回同じ値になる。
//! 確保の数え方が他のテストに混ざらないよう、このファイルのテストは 1 つだけにする。
//!
//! まだ上限は置いていない（測った値を出すだけ）。重いので `#[ignore]` にしてある。1 つずつ release で流す:
//!
//! ```sh
//! HTML_MEMORY_CASE=nest-2000 cargo test --release -p hayate-kumihan --test html_parse_memory \
//!     -- --ignored --nocapture
//! ```
//!
//! `HTML_MEMORY_LAYOUT=1` を付けると、`BookSession::layout` の確保の最大も測る（組版の中の章の解析は、
//! スタイルシートが要る関係だけを作るので、`chapter_plain_text` の解析と形が違う）。
//! `HTML_MEMORY_CASE` は章の名前（空なら全部を順に）。名前の一覧は `CASES`。
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use hayate_kumihan::book::chapter_plain_text;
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

/// `<ul><li>x` を `n` 段重ねた章。閉じタグは書かない。
fn nested_lists(n: usize) -> String {
    "<ul><li>x".repeat(n)
}

fn definition_list(pairs: usize) -> String {
    format!("<dl>{}</dl>", "<dt>a</dt><dd>b</dd>".repeat(pairs))
}

fn paragraphs(n: usize, body: &str) -> String {
    format!("<p>{body}</p>").repeat(n)
}

/// 属性を 31 個、値を 8,000 字ずつ持つ祖先の下に、段落を `n` 個並べた章。
fn attribute_heavy_ancestor(n: usize) -> String {
    let mut open = String::from("<div");
    for i in 0..31 {
        open.push_str(&format!(" a{i}=\"{}\"", "v".repeat(8000)));
    }
    open.push('>');
    format!("{open}{}</div>", "<p>a</p>".repeat(n))
}

/// 値の空の短い属性を 31 個ずつ持つ `div` を `depth` 段重ね、その下に段落を `n` 個並べた章。
fn short_attribute_ancestors(depth: usize, n: usize) -> String {
    let mut open = String::new();
    for _ in 0..depth {
        open.push_str("<div");
        for i in 0..31 {
            open.push_str(&format!(" a{i}=\"\""));
        }
        open.push('>');
    }
    format!("{open}{}{}", "<p>a</p>".repeat(n), "</div>".repeat(depth))
}

/// 兄弟・子孫・`:has()` の関係を全部使うスタイルシートと、段落を `n` 個。
/// 関係の一覧は、スタイルシートが必要とするときだけ作られるので、組版（`HTML_MEMORY_LAYOUT=1`）で測る。
fn relation_heavy_stylesheet(n: usize) -> String {
    format!(
        "<style>p:has(+ p) {{ color: red }} p ~ p {{ margin: 0 }} div:has(p span) {{ color: blue }} li:nth-child(odd) {{ color: green }}</style><div>{}</div>",
        "<p>a<span>b</span></p>".repeat(n)
    )
}

/// 属性の値が、要素ごとに違う段落を `n` 個。同じ名前（と値）を集める読みが、値が全部違う章で
/// 前より増えないことを見る。
fn unique_attributes(n: usize) -> String {
    (0..n)
        .map(|i| format!("<p id=\"i{i}\" class=\"c{i}\" data-a=\"v{i}\">a</p>"))
        .collect()
}

/// 深さ 250 の `div` の下に、段落を `n` 個並べた章。前・次の兄弟を使うスタイルシートつき
/// （兄弟の一覧は、スタイルシートが必要とするときだけ作られるので、組版で測る）。
fn deep_siblings(n: usize) -> String {
    format!(
        "<style>p + p {{ margin: 0 }} p:nth-last-child(3) {{ color: red }}</style>{}{}{}",
        "<div>".repeat(250),
        "<p>a</p>".repeat(n),
        "</div>".repeat(250)
    )
}

/// 1 つの親に子を `n` 個並べた章。兄弟の関係・`:has()`・`:nth-last-child` を使うスタイルシートつき。
fn many_children(n: usize) -> String {
    format!(
        "<style>li:has(+ li.x) {{ color: red }} li ~ li.x {{ margin: 0 }} li:nth-last-child(2) {{ color: blue }}</style><ul>{}</ul>",
        "<li>a</li><li class=\"x\">b</li>".repeat(n / 2)
    )
}

/// `:has()` と `:nth-last-child` を多く使うスタイルシートと、入れ子の多い段落を `n` 個。
fn has_and_nth_last(n: usize) -> String {
    format!(
        "<style>div:has(> p span) {{ color: red }} p:has(span + i) {{ margin: 0 }} li:nth-last-child(odd) {{ color: blue }} li:nth-last-child(2n+1 of .k) {{ color: green }}</style><div>{}</div>",
        "<ul><li class=\"k\">a</li><li><p><span>b</span><i>c</i></p></li></ul>".repeat(n)
    )
}

type Case = (&'static str, fn() -> String);

const CASES: &[Case] = &[
    ("attrs-heavy-2000", || attribute_heavy_ancestor(2_000)),
    ("attrs-short-200x2000", || {
        short_attribute_ancestors(200, 2_000)
    }),
    ("attrs-short-200x64000", || {
        short_attribute_ancestors(200, 64_000)
    }),
    ("i-500000", || {
        format!("<p>{}</p>", "<i>a</i>".repeat(500_000))
    }),
    ("relations-all-100000", || {
        relation_heavy_stylesheet(100_000)
    }),
    // 中身の無い要素の行の大きさを見る章。要素の表は、中身の無い要素にも開くタグごとに行を持つので、
    // 入力に比例して増える（行を持たなかった旧の実装との差を見る）。
    ("empty-div-500000", || "<div></div>".repeat(500_000)),
    ("empty-i-500000", || {
        format!("<p>a{}</p>", "<i></i>".repeat(500_000))
    }),
    ("body-class-900000", || {
        format!("{}<p>a</p>", "<body class=\"x\">".repeat(900_000))
    }),
    // 関係（兄弟・子・子孫）を範囲で引く形の時間とメモリを見る章。`many-children-*` は、子の数を 2 倍にして、
    // 1 要素あたりの照合が子の数に比例して増えないこと（全体が 2 乗にならないこと）を見る。
    ("deep-siblings-100000", || deep_siblings(100_000)),
    ("many-children-100000", || many_children(100_000)),
    ("many-children-200000", || many_children(200_000)),
    ("many-children-400000", || many_children(400_000)),
    ("many-children-25000", || many_children(25_000)),
    ("many-children-50000", || many_children(50_000)),
    ("unique-attrs-200000", || unique_attributes(200_000)),
    ("has-nth-last-50000", || has_and_nth_last(50_000)),
    // ふつうの長さの章（組む時間の比べに使う）。
    // 閉じタグの対応の表が大きくなる章（本文の `svg` と、下ごしらえの `template`）。
    ("svg-open-6000000", || "<svg>".repeat(6_000_000)),
    ("svg-pairs-2700000", || "<svg></svg>".repeat(2_700_000)),
    ("template-open-3000000", || "<template>".repeat(3_000_000)),
    ("template-close-2700000", || "</template>".repeat(2_700_000)),
    ("template-pairs-1400000", || {
        "<template></template>".repeat(1_400_000)
    }),
    ("template-nested-700000", || {
        "<template><template></template></template>".repeat(700_000)
    }),
    ("p-2000", || paragraphs(2_000, "あいうえお、かきくけこ。")),
    ("nest-2000", || nested_lists(2_000)),
    ("nest-200000", || nested_lists(200_000)),
    ("dl-100000", || definition_list(100_000)),
    ("dl-300000", || definition_list(300_000)),
    ("p-100000", || paragraphs(100_000, "a")),
    ("p-450000", || paragraphs(450_000, "a")),
    ("p-sentence-1900000", || paragraphs(1_900_000, "あ。")),
    ("p-zwsp-1000000", || paragraphs(1_000_000, "&#8203;")),
    ("br-star-2000000", || {
        format!("<p>{}</p>", "あ。<br/>＊".repeat(2_000_000))
    }),
    ("ruby-period-900000", || {
        format!(
            "<p>{}</p>",
            "<ruby>漢<rt>かん</rt></ruby>。".repeat(900_000)
        )
    }),
];

fn mib(bytes: usize) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

#[test]
#[ignore = "heavy: measures allocation peaks of crafted chapters; run one case at a time in release"]
fn report_the_allocation_peak_of_parsing_crafted_chapters() {
    let filter = std::env::var("HTML_MEMORY_CASE").unwrap_or_default();
    for (name, build) in CASES
        .iter()
        .filter(|(name, _)| filter.is_empty() || *name == filter)
    {
        let html = format!(
            "<html><head><title>t</title></head><body>{}</body></html>",
            build()
        );
        let input = html.len();

        // 本を開く（章の HTML を持つだけか、読むかは今の作り次第）。
        let started = Instant::now();
        let (book, open_growth) = peak_growth(|| Book::from_html(&html, "c.xhtml"));
        let open_secs = started.elapsed().as_secs_f64();
        let book = book.expect("the chapter opens");

        // 章の全部の解析（ブロック・本文・意味の印）。`chapter_plain_text` は解析の全部を通る。
        let started = Instant::now();
        let (plain, parse_growth) = peak_growth(|| chapter_plain_text(&book.chapters()[0]));
        let parse_secs = started.elapsed().as_secs_f64();
        let chars = plain.chars().count();
        drop(plain);

        let layout = if std::env::var_os("HTML_MEMORY_LAYOUT").is_some() {
            let mut engine = Engine::new();
            let font = engine
                .load_user_font_bytes(include_bytes!("fonts/HayateTestSerif.ttf"))
                .expect("the test font loads");
            let mut settings = LayoutSettings::default();
            settings.font_family = font.families[0].clone();
            let mut session = engine.session(book).expect("the session opens");
            let started = Instant::now();
            let (laid, growth) = peak_growth(|| session.layout(&settings));
            let pages = laid.map(|l| l.pages.len());
            format!(
                ", layout +{:.0} MiB ({:.2} s, pages {pages:?})",
                mib(growth),
                started.elapsed().as_secs_f64()
            )
        } else {
            drop(book);
            String::new()
        };

        println!(
            "{name}: input {:.1} MiB, chars {chars}; \
             Book::from_html +{:.0} MiB ({open_secs:.2} s), chapter_plain_text +{:.0} MiB ({parse_secs:.2} s){layout}",
            mib(input),
            mib(open_growth),
            mib(parse_growth),
        );
    }
}
