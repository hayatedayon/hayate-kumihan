//! 画像の項目が大きさを偽る EPUB を開くあいだに、先に取る量が画像の合計の上限に収まる
//! ことを確かめる。確保の数え方が他のテストに混ざらないよう、このファイルのテストは
//! 1 つだけにする。
#![cfg(feature = "epub")]

use std::alloc::{GlobalAlloc, Layout, System};
use std::io::{Cursor, Write};
use std::sync::atomic::{AtomicUsize, Ordering};

use hayate_kumihan::{Format, OpenOptions};

/// 1 項目が言う大きさ。書庫の長さによらず先に取る上限。
const STATED: usize = 1 << 16;

/// 大きさが `STATED` 以上の確保の合計を数える割り当て器。
struct Counting;

static LARGE: AtomicUsize = AtomicUsize::new(0);

fn count(size: usize) {
    if size >= STATED {
        LARGE.fetch_add(size, Ordering::Relaxed);
    }
}

// No `unsafe` was added to the library itself: this is a test-only allocator.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size());
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count(layout.size());
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count(new_size);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// 画像 `count` 個の EPUB。画像は 3 バイトで、展開後の大きさを `STATED` と書く。
fn lying_epub(count: usize) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let mut file = |name: &str, data: &[u8]| {
        zip.start_file(name, stored).unwrap();
        zip.write_all(data).unwrap();
    };
    file("mimetype", b"application/epub+zip");
    file(
        "META-INF/container.xml",
        br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="c.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
    );
    let items: String = (0..count)
        .map(|i| format!(r#"<item id="i{i}" href="img{i}.png" media-type="image/png"/>"#))
        .collect();
    file(
        "c.opf",
        format!(
            r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>t</dc:title></metadata><manifest><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/>{items}</manifest><spine><itemref idref="c"/></spine></package>"#
        )
        .as_bytes(),
    );
    file(
        "c.xhtml",
        br#"<html xmlns="http://www.w3.org/1999/xhtml"><head><title>t</title></head><body><p>a</p></body></html>"#,
    );
    for i in 0..count {
        file(&format!("img{i}.png"), b"png");
    }
    let mut bytes = zip.finish().unwrap().into_inner();
    // 画像の項目の、展開後の大きさの欄を書き換える（頭は 22、目録は 24 バイト目）。
    for at in 0..bytes.len().saturating_sub(50) {
        let (size_at, name_at) = match &bytes[at..at + 4] {
            b"PK\x03\x04" => (at + 22, at + 30),
            b"PK\x01\x02" => (at + 24, at + 46),
            _ => continue,
        };
        if bytes[name_at..].starts_with(b"img") {
            bytes[size_at..size_at + 4].copy_from_slice(&(STATED as u32).to_le_bytes());
        }
    }
    bytes
}

#[test]
fn sizes_an_archive_overstates_do_not_add_up_in_what_is_reserved() {
    let bytes = lying_epub(300);
    let options = OpenOptions::default().with_max_total_image_bytes(1 << 20);
    LARGE.store(0, Ordering::Relaxed);
    let book = options.open_bytes(&bytes, Format::Epub).unwrap();
    let reserved = LARGE.load(Ordering::Relaxed);
    assert_eq!(book.image("img299.png").as_deref(), Some(&b"png"[..]));
    assert!(reserved < 4 << 20, "{reserved}");
}
