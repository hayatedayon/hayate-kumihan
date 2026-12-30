//! 表紙の大きさを偽った本の書誌を読むあいだの確保が、表紙の上限を超えないことを確かめる。
//! 確保の数え方が他のテストに混ざらないよう、このファイルのテストは 1 つだけにする。
#![cfg(feature = "epub")]

use std::alloc::{GlobalAlloc, Layout, System};
use std::io::{Cursor, Write};
use std::sync::atomic::{AtomicUsize, Ordering};

use hayate_kumihan::{Format, OpenOptions};

// No `unsafe` was added to the library itself: the `unsafe impl` below is a
// test-only allocator that counts allocated bytes, and a test binary is not
// shipped.
/// 確保しているバイト数と、その最大値を数える割り当て器。
struct Counting;

static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grew(by: usize) {
    let now = CURRENT.fetch_add(by, Ordering::Relaxed) + by;
    PEAK.fetch_max(now, Ordering::Relaxed);
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            grew(layout.size());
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
            if new_size >= layout.size() {
                grew(new_size - layout.size());
            } else {
                CURRENT.fetch_sub(layout.size() - new_size, Ordering::Relaxed);
            }
        }
        new
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const COVER: &str = "OEBPS/cover.png";
const IMAGE: &[u8] = b"\x89PNG\r\n\x1a\n-not-really-an-image";

/// 表紙を無圧縮で持つ EPUB を組み、ZIP の目録が言う表紙の展開後の大きさを `stated` にする。
fn epub_with_stated_cover_size(stated: u32) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, data) in [
        (
            "META-INF/container.xml",
            br#"<container><rootfiles><rootfile full-path="OEBPS/p.opf"/></rootfiles></container>"#
                .as_slice(),
        ),
        (
            "OEBPS/p.opf",
            br#"<package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata/><manifest><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/><item id="i" href="cover.png" media-type="image/png" properties="cover-image"/></manifest><spine><itemref idref="c"/></spine></package>"#,
        ),
        ("OEBPS/c.xhtml", b"<html><body><p>x</p></body></html>"),
        (COVER, IMAGE),
    ] {
        zip.start_file(name, stored).unwrap();
        zip.write_all(data).unwrap();
    }
    let mut bytes = zip.finish().unwrap().into_inner();
    // 目録の項目は、決まった 4 バイトで始まり、展開後の大きさが 24、名前が 46 の位置にある。
    let entry = (0..bytes.len() - 46)
        .find(|&at| {
            bytes[at..].starts_with(b"PK\x01\x02") && bytes[at + 46..].starts_with(COVER.as_bytes())
        })
        .unwrap();
    bytes[entry + 24..entry + 28].copy_from_slice(&stated.to_le_bytes());
    bytes
}

#[test]
fn a_cover_that_states_a_wrong_size_takes_no_more_than_the_cover_limit() {
    const LIMIT: usize = 1 << 20;
    let options = OpenOptions::default().with_max_cover_bytes(Some(LIMIT as u64));
    for (stated, read) in [
        (0xf000_0000, false),
        (LIMIT as u32 + 1, false),
        (LIMIT as u32, true),
        (1, false),
    ] {
        let book = epub_with_stated_cover_size(stated);
        let before = CURRENT.load(Ordering::Relaxed);
        PEAK.store(before, Ordering::Relaxed);
        let info = options
            .open_info_reader(Cursor::new(&book[..]), Format::Epub)
            .unwrap();
        let growth = PEAK.load(Ordering::Relaxed) - before;
        let bytes = info.cover().and_then(|cover| cover.bytes());
        assert_eq!(
            bytes.map(|bytes| &bytes[..]),
            read.then_some(IMAGE),
            "stated {stated}"
        );
        assert!(
            growth < LIMIT + (256 << 10),
            "stated {stated}: peak {growth}"
        );
    }
}
