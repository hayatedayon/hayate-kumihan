//! 固定レイアウトの字のページで、1 字ずつ要素を置く本の確保が、字の数に比例して収まることを確かめる。
//! 確保は割り当てから数えるので、機械の速さによらない。数え方が他のテストに混ざらないよう、この
//! ファイルのテストは 1 つだけにする。
#![cfg(feature = "epub")]

mod items;
use items::{flat, Flat};
use std::alloc::{GlobalAlloc, Layout, System};
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};

use hayate_kumihan::{formats::Format, Engine, LayoutSettings, OpenOptions};

// The library itself gains no `unsafe`: this allocator only counts, and only in this test binary.
/// 確保の回数と、確保したバイト数の合計を数える割り当て器。
struct Counting;

static CALLS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);

fn count(size: usize) {
    CALLS.fetch_add(1, Ordering::Relaxed);
    BYTES.fetch_add(size, Ordering::Relaxed);
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size());
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count(new_size.saturating_sub(layout.size()));
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const SERIF: &[u8] = include_bytes!("fonts/HayateTestSerif.ttf");

/// 本文が `body` の、1 ページの固定レイアウトの EPUB。
fn book(body: &str) -> Vec<u8> {
    let xhtml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>t</title><meta name="viewport" content="width=800, height=1200"/></head><body>{body}</body></html>"#
    );
    let opf = r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">x</dc:identifier><dc:title>t</dc:title><dc:language>ja</dc:language><meta property="rendition:layout">pre-paginated</meta></metadata><manifest><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c"/></spine></package>"#;
    let container = r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
    let mut buf = Vec::new();
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
    for (name, data) in [
        ("META-INF/container.xml", container),
        ("content.opf", opf),
        ("c.xhtml", &xhtml),
    ] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(data.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    buf
}

/// ページを組む間の確保の回数とバイト数。字が全部出ることも確かめる。
fn measure(body: &str, chars: usize) -> (usize, usize) {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let family = engine.load_user_font_bytes(SERIF).unwrap().families[0].clone();
    let mut settings = LayoutSettings::default();
    settings.font_family = family;
    let book = OpenOptions::default()
        .open_bytes(&book(body), Format::Epub)
        .unwrap();
    let mut session = engine.session(book).unwrap();
    let (calls, bytes) = (CALLS.load(Ordering::Relaxed), BYTES.load(Ordering::Relaxed));
    let layout = session
        .fixed_layout_single_page_typeset(0, 800.0, 1200.0, &settings)
        .unwrap()
        .unwrap();
    let out = (
        CALLS.load(Ordering::Relaxed) - calls,
        BYTES.load(Ordering::Relaxed) - bytes,
    );
    let glyphs = flat(&layout.page)
        .into_iter()
        .filter(|item| matches!(item, Flat::Glyph(_)))
        .count();
    assert_eq!(glyphs, chars, "every character is shown");
    out
}

/// 書き方の名前、本文を作る関数、1 字あたりの確保の回数とバイト数の上限。
type Form<'a> = (&'a str, &'a dyn Fn(usize) -> String, usize, usize);

/// `i` 番目の字の置き場所。
fn at(i: usize) -> String {
    format!(
        "position:absolute;left:{}px;top:{}px",
        (i % 40) * 20,
        (i / 40) % 60 * 20
    )
}

#[test]
fn pages_with_an_element_per_character_allocate_in_proportion_to_the_characters() {
    let blocks = |n: usize| -> String {
        (0..n)
            .map(|i| format!(r#"<div style="{}">あ</div>"#, at(i)))
            .collect()
    };
    let spans = |n: usize| -> String {
        let spans: String = (0..n)
            .map(|i| format!(r#"<span style="{}">あ</span>"#, at(i)))
            .collect();
        format!("<p>{spans}</p>")
    };
    let wrapped = |n: usize| -> String {
        (0..n)
            .map(|i| format!(r#"<div style="{}"><p>あ</p></div>"#, at(i)))
            .collect()
    };
    // 50 段ずつ位置指定の箱を入れ子にする。深さに比例して増える写しがあれば、ここで上限を超える。
    let nested = |n: usize| -> String {
        let open = r#"<div style="position:absolute;left:1px;top:1px">あ"#;
        (0..n / 50)
            .map(|_| format!("{}{}", open.repeat(50), "</div>".repeat(50)))
            .collect()
    };
    // 上限は 1 字あたりの確保の回数とバイト数。今の値の 2 割増し。
    let forms: [Form<'_>; 4] = [
        ("blocks", &blocks, 130, 12 << 10),
        ("spans", &spans, 125, 11 << 10),
        ("wrapped", &wrapped, 180, 16 << 10),
        ("nested", &nested, 300, 64 << 10),
    ];
    for (name, body, calls, bytes) in forms {
        let small = measure(&body(1000), 1000);
        let large = measure(&body(4000), 4000);
        eprintln!(
            "{name}: {} calls {} KiB / {} calls {} KiB",
            small.0,
            small.1 >> 10,
            large.0,
            large.1 >> 10
        );
        assert!(large.0 <= 4000 * calls, "{name}: {} calls", large.0);
        assert!(large.1 <= 4000 * bytes, "{name}: {} bytes", large.1);
        // 字の数の 2 乗で増える所があれば、4 倍の字で 4 倍を大きく超える。
        assert!(large.0 <= small.0 * 9 / 2, "{name}: calls grew");
        assert!(large.1 <= small.1 * 9 / 2, "{name}: bytes grew");
    }
}
