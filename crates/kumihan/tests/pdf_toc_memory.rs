//! PDF の目次をたどるときの確保が、同じ物を指す項目の数に比例して増えないことを確かめる。
//! 確保の数え方が他のテストに混ざらないよう、このファイルのテストは 1 つだけにする。
#![cfg(feature = "pdf")]

use std::alloc::{GlobalAlloc, Layout, System};
use std::io::Cursor;
use std::sync::atomic::{AtomicUsize, Ordering};

use hayate_kumihan::{open_bytes, Format, OpenOptions};
use lopdf::{dictionary, Document, Object, ObjectId, SaveOptions, StringFormat};

/// 確保したバイトの延べを数える割り当て器。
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

fn allocated(work: impl FnOnce()) -> usize {
    let before = TOTAL.load(Ordering::Relaxed);
    work();
    TOTAL.load(Ordering::Relaxed) - before
}

/// 大きい物。目次の項目がみな同じ物を指す。
#[derive(Clone, Copy, Debug)]
enum Large {
    Title,
    Destination,
}

/// 目次が `items` 項目の 1 ページの本。`modern` は、物をオブジェクトストリームに入れる。
fn book(large: Large, items: usize, modern: bool) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let tree = doc.new_object_id();
    let page = doc.add_object(dictionary! { "Type" => "Page", "Parent" => tree });
    doc.objects.insert(
        tree,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Count" => 1, "Kids" => vec![page.into()],
        }),
    );
    let title: Object = match large {
        Large::Title => doc
            .add_object(Object::String(vec![b'a'; 1 << 19], StringFormat::Literal))
            .into(),
        Large::Destination => Object::string_literal("t"),
    };
    let destination: Object = match large {
        Large::Destination => {
            let mut array = vec![Object::Reference(page)];
            array.resize(50_000, Object::Integer(0));
            doc.add_object(array).into()
        }
        Large::Title => vec![page.into()].into(),
    };
    let outlines = doc.new_object_id();
    let ids: Vec<ObjectId> = (0..items).map(|_| doc.new_object_id()).collect();
    for (index, &id) in ids.iter().enumerate() {
        let mut item = dictionary! {
            "Parent" => outlines, "Title" => title.clone(), "Dest" => destination.clone(),
        };
        if let Some(&next) = ids.get(index + 1) {
            item.set("Next", next);
        }
        doc.objects.insert(id, Object::Dictionary(item));
    }
    doc.objects.insert(
        outlines,
        Object::Dictionary(dictionary! { "Type" => "Outlines", "First" => ids[0] }),
    );
    let catalog = doc.add_object(dictionary! {
        "Type" => "Catalog", "Pages" => tree, "Outlines" => outlines,
    });
    doc.trailer.set("Root", catalog);
    let mut bytes = Vec::new();
    if modern {
        let options = SaveOptions::builder()
            .use_object_streams(true)
            .use_xref_streams(true)
            .build();
        doc.save_with_options(&mut bytes, options).unwrap();
    } else {
        doc.save_to(&mut bytes).unwrap();
    }
    bytes
}

#[test]
fn reading_the_contents_does_not_copy_what_its_entries_point_at_again_and_again() {
    let mut over = Vec::new();
    for large in [Large::Title, Large::Destination] {
        for modern in [false, true] {
            for in_part in [false, true] {
                let cost = |items: usize| {
                    let bytes = book(large, items, modern);
                    allocated(|| {
                        let entries = if in_part {
                            let info = OpenOptions::default()
                                .with_navigation(true)
                                .open_info_reader(Cursor::new(&bytes), Format::Pdf)
                                .unwrap();
                            info.navigation().unwrap().toc().len()
                        } else {
                            open_bytes(&bytes, Format::Pdf).unwrap().toc().len()
                        };
                        assert_eq!(entries, items);
                    })
                };
                let (few, many) = (cost(20), cost(200));
                let each = many.saturating_sub(few) / 180;
                if each > 32 * 1024 {
                    over.push(format!(
                        "{large:?} modern={modern} in_part={in_part}: {each} bytes for each entry"
                    ));
                }
            }
        }
    }
    assert!(over.is_empty(), "{over:#?}");
}
