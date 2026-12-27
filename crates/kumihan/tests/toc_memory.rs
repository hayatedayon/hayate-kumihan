//! `open_info` が目次も読むときの確保の回数と最大値が、項目の数に見合うことを確かめる。
//! 回数と大きさを数えるので、機械の速さによらず、毎回ほぼ同じ値になる。確保の数え方が
//! 他のテストに混ざらないよう、このファイルのテストは 1 つだけにする。
#![cfg(feature = "epub")]

use std::alloc::{GlobalAlloc, Layout, System};
use std::io::{Cursor, Write};
use std::sync::atomic::{AtomicUsize, Ordering};

use hayate_kumihan::{Format, OpenOptions};

// No `unsafe` was added to the library itself: the `unsafe impl` below is a
// test-only allocator that counts allocations, and a test binary is not
// shipped.
struct Counting;

static CALLS: AtomicUsize = AtomicUsize::new(0);
static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grew(by: usize) {
    CALLS.fetch_add(1, Ordering::Relaxed);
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

const CHAPTERS: usize = 2000;

fn epub() -> Vec<u8> {
    let container = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;
    let mut items = String::new();
    let mut refs = String::new();
    let mut links = String::new();
    for i in 0..CHAPTERS {
        items += &format!(
            r#"<item id="c{i}" href="text/c{i}.xhtml" media-type="application/xhtml+xml"/>"#
        );
        refs += &format!(r#"<itemref idref="c{i}"/>"#);
        links += &format!(r#"<li><a href="text/c{i}.xhtml">第{i}章</a></li>"#);
    }
    let opf = format!(
        r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>章の多い本</dc:title></metadata>
<manifest><item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>{items}</manifest>
<spine>{refs}</spine>
</package>"#
    );
    let nav = format!(
        r#"<html xmlns:epub="http://www.idpf.org/2007/ops"><body><nav epub:type="toc"><ol>{links}</ol></nav></body></html>"#
    );
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let mut add = |name: &str, text: &str| {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    };
    add("META-INF/container.xml", container);
    add("content.opf", &opf);
    add("nav.xhtml", &nav);
    for i in 0..CHAPTERS {
        add(&format!("text/c{i}.xhtml"), "<html><body/></html>");
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn reading_the_contents_allocates_little_for_each_entry() {
    let bytes = epub();
    let options = OpenOptions::default().with_navigation(true);
    let calls = CALLS.load(Ordering::Relaxed);
    let before = CURRENT.load(Ordering::Relaxed);
    PEAK.store(before, Ordering::Relaxed);
    let info = options
        .open_info_reader(Cursor::new(&bytes), Format::Epub)
        .unwrap();
    let calls = CALLS.load(Ordering::Relaxed) - calls;
    let peak = PEAK.load(Ordering::Relaxed) - before;
    assert_eq!(info.navigation().unwrap().toc().len(), CHAPTERS);
    // 1 章あたりの回数はおよそ 28 回、最大値はおよそ 850 バイト。
    assert!(calls < 35 * CHAPTERS, "{calls} allocations");
    assert!(peak < 950 * CHAPTERS, "peak {peak} bytes");
}
