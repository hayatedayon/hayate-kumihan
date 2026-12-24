//! 字形を増やす字体（1 字を 30 字形にする `HayateTestBombSmall.ttf` と、太さの軸のある
//! `HayateTestBombVar.ttf`）で、章の全部の整形（ルビ・縦中横を含む）の字形の合計と、字形を増やしすぎる
//! 字体の整形の回数が、章ごとに上限の内に収まることを確かめる。確保の最大値と大きい確保の回数は、
//! 割り当てから数えるので、機械の速さによらず毎回同じ値になる。確保の数え方が他のテストに混ざらない
//! よう、このファイルのテストは 1 つだけにする。
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use hayate_kumihan::display::DisplayItem;
use hayate_kumihan::{Book, Chapter, Engine, LayoutSettings, LayoutWarningKind, Limit};

// No `unsafe` was added to the library itself: the `unsafe impl` below is a
// test-only allocator that counts allocated bytes, and a test binary is not
// shipped.
/// 確保しているバイト数と、その最大値を数える割り当て器。
struct Counting;

static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
/// 1 MiB 以上の確保（と、そこまでの伸び）の回数。
static BIG: AtomicUsize = AtomicUsize::new(0);
const BIG_SIZE: usize = 1 << 20;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if layout.size() >= BIG_SIZE {
            BIG.fetch_add(1, Ordering::Relaxed);
        }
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
        if new_size >= BIG_SIZE && layout.size() < BIG_SIZE {
            BIG.fetch_add(1, Ordering::Relaxed);
        }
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

const SERIF: &[u8] = include_bytes!("fonts/HayateTestSerif.ttf");
const SMALL: &[u8] = include_bytes!("fonts/HayateTestBombSmall.ttf");
const VARIABLE: &[u8] = include_bytes!("fonts/HayateTestBombVar.ttf");
const BANG: &[u8] = include_bytes!("fonts/HayateTestBang.ttf");

/// 1 つの章の本を作る。
fn book_of(body: &str, vertical: bool) -> Book {
    let mut book = Book::default();
    book.vertical = vertical;
    let mut chapter = Chapter::default();
    chapter.href = "c.xhtml".to_string();
    chapter.xhtml = format!("<html><body>{body}</body></html>");
    chapter.linear = true;
    book.chapters.push(chapter);
    book
}

/// 同じ章を `chapters` 回並べた本。
fn book_of_chapters(body: &str, chapters: usize) -> Book {
    let mut book = book_of(body, false);
    let first = book.chapters[0].clone();
    for i in 1..chapters {
        let mut next = first.clone();
        next.href = format!("c{i}.xhtml");
        book.chapters.push(next);
    }
    book
}

struct Measured {
    glyphs: usize,
    growth: usize,
    big: usize,
    limit_reached: bool,
    /// 出た知らせの `Limit`（出た順）。
    cut_kinds: Vec<Limit>,
}

/// `font` を本文の字体にして `body` を組み、字形の項目の数・確保が増えた最大のバイト数・大きい確保の
/// 回数・上限の知らせの有無を返す。
fn measure(font: &[u8], body: &str, vertical: bool) -> Measured {
    measure_book(font, book_of(body, vertical))
}

fn measure_book(font: &[u8], book: Book) -> Measured {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    engine.load_user_font_bytes(SERIF).unwrap();
    let family = engine.load_user_font_bytes(font).unwrap().families[0].clone();
    let mut session = engine.session(book).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = family;
    BIG.store(0, Ordering::Relaxed);
    let (laid, growth) = peak_growth(|| session.layout(&settings).unwrap());
    let glyphs = laid
        .pages
        .iter()
        .flat_map(|page| page.items())
        .filter(|item| matches!(item, DisplayItem::Glyph(_)))
        .count();
    let limit_reached = laid.warnings.iter().any(|w| {
        matches!(
            w.kind,
            LayoutWarningKind::LimitReached(
                Limit::GlyphAllowance | Limit::BlockItems | Limit::DisplayItems
            )
        )
    });
    let cut_kinds = laid
        .warnings
        .iter()
        .filter_map(|w| match w.kind {
            LayoutWarningKind::LimitReached(limit) => Some(limit),
            _ => None,
        })
        .collect();
    Measured {
        cut_kinds,
        glyphs,
        growth,
        big: BIG.load(Ordering::Relaxed),
        limit_reached,
    }
}

#[test]
fn the_glyphs_of_a_whole_chapter_and_the_rejected_words_of_a_font_are_bounded() {
    // 1. ルビ（親字と読みの 2 語）が 10 万個。1 語は上限（40 字形）の内なので、どの語も受け入れられるが、
    //    章の合計は字数より増やせる字形の数（200 万）で止まる。止める前は、10 万個で 6 GB を超えた。
    let ruby = "<ruby>あ<rt>あ</rt></ruby>".repeat(100_000);
    let m = measure(SMALL, &format!("<p>{ruby}</p>"), false);
    eprintln!(
        "ruby: {} glyph items, {} MiB, limit {}",
        m.glyphs,
        m.growth >> 20,
        m.limit_reached
    );
    assert!(m.limit_reached, "the cut is reported");
    assert!(
        m.growth < (2usize << 30),
        "ruby grew by {} MiB",
        m.growth >> 20
    );

    // 2. 縦中横の中の字形も、章の合計に数える。
    let tcy = "<span style=\"text-combine-upright:all\">あ</span>い".repeat(100_000);
    let m = measure(SMALL, &format!("<p>{tcy}</p>"), true);
    eprintln!(
        "tcy: {} glyph items, {} MiB, limit {}",
        m.glyphs,
        m.growth >> 20,
        m.limit_reached
    );
    assert!(m.limit_reached, "the cut is reported");
    assert!(
        m.growth < (2usize << 30),
        "tcy grew by {} MiB",
        m.growth >> 20
    );

    // 3. 太さの軸のある字体（1 字が 65,536 字形）を、800 通りの太さで使っても、字形を増やしすぎる整形は、
    //    太さにかかわらず字体ごとに数えて章の中で 4 回で止まる（太さごとに数えると、800 回続く）。
    //    1 回の整形は 1 MiB を超える確保を何度かするので、その回数が、字数に比例しないことで確かめる。
    let spans = |n: usize| -> String {
        (0..n)
            .map(|i| format!("<span style=\"font-weight:{}\">あ</span>", 100 + i % 801))
            .collect()
    };
    let few = measure(VARIABLE, &format!("<p>{}</p>", spans(10)), false);
    let many = measure(VARIABLE, &format!("<p>{}</p>", spans(2_000)), false);
    eprintln!("weights: few {} many {}", few.big, many.big);
    assert!(many.big > 0, "the font makes too many glyphs");
    assert_eq!(
        many.big, few.big,
        "the count does not depend on how many weights are asked for"
    );
    assert!(many.glyphs >= 2_000, "every character has a glyph");

    // 4. 切れ目の無い長い語（30 万字）。harfrust は 1 回の整形で字数 × 512 字形ぶんの入れ物まで広げる
    //    ので、整形に渡す前に分けないと、`!` を 256 字形にする字体 1 つで、確保が数 GB になる。
    //    分けて渡すので、入れ物は 1 回あたり 1,024 字（または 2,048 字）ぶんまでで、確保の増えは
    //    字数に比例した数十 MiB に収まる。字の並びは、1 語になるもの 4 通りで確かめる。
    let long = 300_000;
    let cases: [(&str, String, bool); 4] = [
        ("bangs", "!".repeat(long), false),
        ("bangs with spaces", "! ".repeat(long / 2), false),
        (
            "right to left",
            format!("\u{5d0}{}", "!".repeat(long)),
            false,
        ),
        ("marks only", format!("a{}", "\u{301}".repeat(long)), false),
    ];
    for (name, text, vertical) in cases {
        let m = measure(BANG, &format!("<p>{text}</p>"), vertical);
        eprintln!("{name}: {} glyph items, {} MiB", m.glyphs, m.growth >> 20);
        assert!(m.glyphs >= long / 2, "{name}: {} glyph items", m.glyphs);
        assert!(
            m.growth < (200usize << 20),
            "{name} grew by {} MiB",
            m.growth >> 20
        );
    }

    // 5. 章の数を増やしても、字形を増やす余地は章の字数に比例するので、本全体の字形も字数に比例する。
    //    ルビ 15,000 個の章を 20 並べた本の、字形の項目の数と確保の増えを確かめる。
    let ruby = "<ruby>あ<rt>あ</rt></ruby>".repeat(15_000);
    let m = measure_book(SMALL, book_of_chapters(&format!("<p>{ruby}</p>"), 20));
    eprintln!(
        "20 chapters: {} glyph items, {} MiB, limit {}",
        m.glyphs,
        m.growth >> 20,
        m.limit_reached
    );
    assert!(m.limit_reached, "the cut is reported");
    assert!(
        m.glyphs < 5_000_000,
        "{} glyph items for the whole book",
        m.glyphs
    );
    assert!(
        m.growth < (600usize << 20),
        "20 chapters grew by {} MiB",
        m.growth >> 20
    );

    // 6. 章の余地を使い切ったあとは、字形を増やす字体の語は次の字体に回るだけで、本文は切られず、字形の数は
    //    字数より増えない。`あ` が 10 万字（章の本文の字数が 10 万字）なら、余地は 3 × 10 万 + 65,536 なので、
    //    字形の項目は、字数 + 余地を超えない。知らせは、字形の余地に当たったという 1 種類だけが出る。
    let chars = 100_000;
    let text = "あ".repeat(chars);
    let m = measure(SMALL, &format!("<p>{text}</p>"), false);
    eprintln!(
        "allowance used up: {} glyph items, {} MiB",
        m.glyphs,
        m.growth >> 20
    );
    let allowance = 3 * chars + 65_536;
    assert!(m.glyphs <= chars + allowance, "{} glyph items", m.glyphs);
    assert!(
        m.glyphs >= chars + allowance / 2,
        "the allowance is used: {} glyph items",
        m.glyphs
    );
    assert!(m.limit_reached);
    assert_eq!(m.cut_kinds, vec![Limit::GlyphAllowance]);
}
