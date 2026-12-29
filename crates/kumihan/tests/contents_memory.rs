//! `open_info` が本を開かずに目次を読むときの確保の回数と最大値が、目次と章の数に
//! 見合うことを確かめる。確保の数え方が他のテストに混ざらないよう、このファイルのテストは 1 つだけに
//! する。
#![cfg(all(feature = "pdf", feature = "mobi"))]

use std::alloc::{GlobalAlloc, Layout, System};
use std::io::Cursor;
use std::sync::atomic::{AtomicUsize, Ordering};

use hayate_kumihan::{BookInfo, BookWarningKind, Format, OpenOptions};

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

const PAGES: usize = 2000;

/// ページごとに目次の行がある PDF。
fn pdf() -> Vec<u8> {
    let mut objects = vec![
        "<</Type/Catalog/Pages 2 0 R/Outlines 3 0 R>>".to_string(),
        String::new(),
        format!("<</Type/Outlines/First {} 0 R>>", 4 + PAGES),
    ];
    let kids: String = (0..PAGES).map(|i| format!("{} 0 R ", 4 + i)).collect();
    objects[1] = format!("<</Type/Pages/Count {PAGES}/Kids[{kids}]>>");
    for _ in 0..PAGES {
        objects.push("<</Type/Page/Parent 2 0 R>>".to_string());
    }
    for i in 0..PAGES {
        let next = match i + 1 < PAGES {
            true => format!("/Next {} 0 R", 5 + PAGES + i),
            false => String::new(),
        };
        objects.push(format!("<</Title(c{i})/Dest[{} 0 R/Fit]{next}>>", 4 + i));
    }
    let mut file = b"%PDF-1.7\n".to_vec();
    let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for (i, body) in objects.iter().enumerate() {
        table += &format!("{:010} 00000 n \n", file.len());
        file.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let at = file.len();
    table += &format!(
        "trailer\n<</Size {}/Root 1 0 R>>\nstartxref\n{at}\n%%EOF\n",
        objects.len() + 1
    );
    file.extend_from_slice(table.as_bytes());
    file
}

/// 目次つきの書誌を読むときの確保の回数と最大値。
fn measured(bytes: &[u8], format: Format) -> (usize, usize, BookInfo) {
    let options = OpenOptions::default().with_navigation(true);
    let calls = CALLS.load(Ordering::Relaxed);
    let before = CURRENT.load(Ordering::Relaxed);
    PEAK.store(before, Ordering::Relaxed);
    let info = options
        .open_info_reader(Cursor::new(bytes), format)
        .unwrap();
    let calls = CALLS.load(Ordering::Relaxed) - calls;
    let peak = PEAK.load(Ordering::Relaxed) - before;
    (calls, peak, info)
}

/// `book` の目次の索引に、題の字のレコードを 16 MiB 分足す。
fn with_long_labels(book: &[u8]) -> Vec<u8> {
    let be = |bytes: &[u8], at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap());
    let count = usize::from(u16::from_be_bytes([book[76], book[77]]));
    let mut ends: Vec<usize> = (1..count).map(|i| be(book, 78 + 8 * i) as usize).collect();
    ends.push(book.len());
    let mut records: Vec<Vec<u8>> = ends
        .iter()
        .enumerate()
        .map(|(i, &end)| book[be(book, 78 + 8 * i) as usize..end].to_vec())
        .collect();
    // 目次の索引の番号は、頭の 244 バイト目にある。データのレコード 1 つと
    // 字のレコード 1 つの後ろに足す。
    let index = be(&records[0], 244) as usize;
    let added = index + 3;
    records[index][52..56].copy_from_slice(&2u32.to_be_bytes());
    // 後ろにあるのは FDST だけで、頭の 192 バイト目が指している。
    assert_eq!(be(&records[0], 192) as usize, added);
    records[0][192..196].copy_from_slice(&(added as u32 + 1).to_be_bytes());
    records.insert(added, vec![0; 16 * 1024 * 1024]);
    let mut file = book[..78].to_vec();
    file[76..78].copy_from_slice(&(records.len() as u16).to_be_bytes());
    let mut at = 78 + 8 * records.len() + 2;
    for (i, record) in records.iter().enumerate() {
        file.extend_from_slice(&(at as u32).to_be_bytes());
        file.extend_from_slice(&(i as u32).to_be_bytes());
        at += record.len();
    }
    file.extend_from_slice(&[0; 2]);
    records
        .iter()
        .for_each(|record| file.extend_from_slice(record));
    file
}

#[test]
fn reading_the_contents_in_part_allocates_little_for_each_page() {
    // KF8 は本文を読まないので、大きさは索引の行の数で決まる。
    let kf8: &[u8] = include_bytes!("fixtures/sample-contents.azw3");
    let (calls, peak, info) = measured(kf8, Format::Mobi);
    assert_eq!(info.navigation().unwrap().toc().len(), 44);
    assert!(calls < 1_000, "{calls} allocations");
    assert!(peak < 40_000, "peak {peak} bytes");

    let bytes = pdf();
    let (calls, peak, info) = measured(&bytes, Format::Pdf);
    let navigation = info.navigation().unwrap();
    assert_eq!(navigation.toc().len(), PAGES);
    assert_eq!(navigation.chapters().len(), PAGES);
    // 1 ページあたりの回数はおよそ 160 回、最大値はおよそ 570 バイト。
    assert!(calls < 200 * PAGES, "{calls} allocations");
    assert!(peak < 700 * PAGES, "peak {peak} bytes");

    // 題の字が多すぎる本は、本を開かずに、目次なしと警告で答える。
    let bytes = with_long_labels(kf8);
    let (_, peak, info) = measured(&bytes, Format::Mobi);
    assert!(info.navigation().is_none());
    let kinds: Vec<_> = info.warnings().iter().map(|warning| warning.kind).collect();
    assert_eq!(
        kinds,
        [BookWarningKind::LimitReached(
            hayate_kumihan::Limit::InfoBytes
        )]
    );
    assert!(peak < 24 * 1024 * 1024, "peak {peak} bytes");
}
