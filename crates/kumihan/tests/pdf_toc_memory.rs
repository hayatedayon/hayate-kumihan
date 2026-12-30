//! PDF の目次をたどるときの確保が、同じ物を指す項目の数に比例して増えないことを確かめる。
//! 確保の数え方が他のテストに混ざらないよう、このファイルのテストは 1 つだけにする。
#![cfg(feature = "pdf")]

use std::alloc::{GlobalAlloc, Layout, System};
use std::io::Cursor;
use std::sync::atomic::{AtomicUsize, Ordering};

use hayate_kumihan::{open_bytes, BookInfo, BookWarningKind, Format, Limit, OpenOptions};
use lopdf::{dictionary, Document, Object, ObjectId, SaveOptions, StringFormat};

/// 確保したバイトの延べを数える割り当て器。
struct Counting;

static TOTAL: AtomicUsize = AtomicUsize::new(0);
static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grew(by: usize) {
    let now = CURRENT.fetch_add(by, Ordering::Relaxed) + by;
    PEAK.fetch_max(now, Ordering::Relaxed);
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        TOTAL.fetch_add(layout.size(), Ordering::Relaxed);
        grew(layout.size());
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        CURRENT.fetch_sub(layout.size(), Ordering::Relaxed);
        unsafe { System.dealloc(ptr, layout) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        TOTAL.fetch_add(new_size.saturating_sub(layout.size()), Ordering::Relaxed);
        match new_size.checked_sub(layout.size()) {
            Some(more) => grew(more),
            None => {
                CURRENT.fetch_sub(layout.size() - new_size, Ordering::Relaxed);
            }
        }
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

/// `work` の間に、確保が増えた最大のバイト数。
fn peak(work: impl FnOnce()) -> usize {
    let before = CURRENT.load(Ordering::Relaxed);
    PEAK.store(before, Ordering::Relaxed);
    work();
    PEAK.load(Ordering::Relaxed).saturating_sub(before)
}

/// 行き先の名前の木に長い名前が `names` 個ある本。目次の 1 項目が、その 1 つを使う。
fn named(names: usize) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let tree = doc.new_object_id();
    let page = doc.add_object(dictionary! { "Type" => "Page", "Parent" => tree });
    doc.objects.insert(
        tree,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Count" => 1, "Kids" => vec![page.into()],
        }),
    );
    let name = |index: usize| Object::string_literal(format!("{index:01000}"));
    let leaves: Vec<Object> = (0..names)
        .collect::<Vec<_>>()
        .chunks(1000)
        .map(|chunk| {
            let pairs: Vec<Object> = chunk
                .iter()
                .flat_map(|&index| [name(index), vec![page.into()].into()])
                .collect();
            doc.add_object(dictionary! { "Names" => pairs }).into()
        })
        .collect();
    let dests = doc.add_object(dictionary! { "Kids" => leaves });
    let outlines = doc.new_object_id();
    let item = doc.add_object(dictionary! {
        "Parent" => outlines,
        "Title" => Object::string_literal("t"),
        "Dest" => name(names - 1),
    });
    doc.objects.insert(
        outlines,
        Object::Dictionary(dictionary! { "Type" => "Outlines", "First" => item }),
    );
    let catalog = doc.add_object(dictionary! {
        "Type" => "Catalog", "Pages" => tree, "Outlines" => outlines,
        "Names" => dictionary! { "Dests" => dests },
    });
    doc.trailer.set("Root", catalog);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    bytes
}

/// 開いた本の道で、目次が使わない名前は持たない。
fn unused_names_are_not_held() {
    // 本を開くだけの山は名前の数で増えるので、目次を頼まない分を引いて比べる。
    let bytes = named(8_000);
    let open = |contents: bool| {
        peak(|| {
            let book = open_bytes(&bytes, Format::Pdf).unwrap();
            if contents {
                assert_eq!(book.toc().len(), 1);
            }
        })
    };
    let with = open(true);
    let document = peak(|| drop(Document::load_mem(&bytes).unwrap()));
    assert!(
        with < document + (4 << 20),
        "open peak {with} B, the document alone {document} B"
    );
}

/// 目次の項目が 2 度ずつ指す、解析すると大きくなる配列が `arrays` 個ある本。
fn large_arrays(arrays: usize) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let tree = doc.new_object_id();
    let page = doc.add_object(dictionary! { "Type" => "Page", "Parent" => tree });
    doc.objects.insert(
        tree,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Count" => 1, "Kids" => vec![page.into()],
        }),
    );
    let large: Vec<ObjectId> = (0..arrays)
        .map(|_| doc.add_object(vec![Object::Array(Vec::new()); 60_000]))
        .collect();
    let outlines = doc.new_object_id();
    let ids: Vec<ObjectId> = (0..arrays * 2).map(|_| doc.new_object_id()).collect();
    for (index, &id) in ids.iter().enumerate() {
        let mut item = dictionary! {
            "Parent" => outlines,
            "Title" => Object::string_literal("t"),
            "Dest" => large[index / 2],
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
    let options = SaveOptions::builder()
        .use_object_streams(true)
        .use_xref_streams(true)
        .build();
    doc.save_with_options(&mut bytes, options).unwrap();
    bytes
}

/// 持つと大きくなる物の多い本の書誌は、本を開くより多くを持たない。
fn large_objects_are_not_held_on_top_of_opening() {
    let bytes = large_arrays(3);
    let opened = peak(|| drop(open_bytes(&bytes, Format::Pdf).unwrap()));
    let read = peak(|| {
        drop(
            OpenOptions::default()
                .with_navigation(true)
                .open_info_reader(Cursor::new(&bytes), Format::Pdf)
                .unwrap(),
        )
    });
    let plain = peak(|| {
        drop(
            OpenOptions::default()
                .open_info_reader(Cursor::new(&bytes), Format::Pdf)
                .unwrap(),
        )
    });
    for (what, read) in [("with contents", read), ("without contents", plain)] {
        assert!(
            read < opened + opened / 4,
            "open_info {what}: peak {read} B, open peak {opened} B"
        );
    }
}

/// 名前の木が 1 本道に深く、節がそれぞれ大きい本。目次の 1 項目が、底の名前を指す。
fn deep_name_tree() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let tree = doc.new_object_id();
    let page = doc.add_object(dictionary! { "Type" => "Page", "Parent" => tree });
    doc.objects.insert(
        tree,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Count" => 1, "Kids" => vec![page.into()],
        }),
    );
    let pad = || vec![Object::Array(Vec::new()); 8_000];
    let mut node = doc.add_object(dictionary! {
        "Names" => vec![Object::string_literal("d"), vec![page.into()].into()],
        "Pad" => pad(),
    });
    for _ in 0..31 {
        node = doc.add_object(dictionary! { "Kids" => vec![node.into()], "Pad" => pad() });
    }
    let outlines = doc.new_object_id();
    let item = doc.add_object(dictionary! {
        "Parent" => outlines,
        "Title" => Object::string_literal("t"),
        "Dest" => Object::string_literal("d"),
    });
    doc.objects.insert(
        outlines,
        Object::Dictionary(dictionary! { "Type" => "Outlines", "First" => item }),
    );
    let names = doc.add_object(dictionary! { "Dests" => node });
    let catalog = doc.add_object(dictionary! {
        "Type" => "Catalog", "Pages" => tree, "Outlines" => outlines, "Names" => names,
    });
    doc.trailer.set("Root", catalog);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    bytes
}

/// 降りる間に握る節が深さの分だけ重ならない。
fn nodes_of_a_deep_tree_are_not_held_together() {
    let bytes = deep_name_tree();
    let opened = peak(|| drop(open_bytes(&bytes, Format::Pdf).unwrap()));
    let read = peak(|| {
        drop(
            OpenOptions::default()
                .with_navigation(true)
                .open_info_reader(Cursor::new(&bytes), Format::Pdf)
                .unwrap(),
        )
    });
    assert!(
        read < opened / 4,
        "open_info peak {read} B, open peak {opened} B"
    );
}

/// `open_info` の結果と、その間に確保が増えた最大のバイト数。
fn read_info(bytes: &[u8], navigation: bool) -> (BookInfo, usize) {
    let mut info = None;
    let used = peak(|| {
        info = Some(
            OpenOptions::default()
                .with_navigation(navigation)
                .open_info_reader(Cursor::new(bytes), Format::Pdf)
                .unwrap(),
        );
    });
    (info.unwrap(), used)
}

fn kinds(info: &BookInfo) -> Vec<BookWarningKind> {
    info.warnings().iter().map(|warning| warning.kind).collect()
}

/// 区切りを置かない値の並びをカタログに持つ本。`packed` はカタログを
/// オブジェクトストリームに入れる。
fn crowded(token: &str, len: usize, packed: bool) -> Vec<u8> {
    let catalog = format!(
        "<</Type/Catalog/Pages 2 0 R/X[{}]>>",
        token.repeat(len / token.len())
    );
    let tree = "<</Type/Pages/Count 1/Kids[3 0 R]>>";
    let page = "<</Type/Page/Parent 2 0 R>>";
    let mut file = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    let add = |file: &mut Vec<u8>, offsets: &mut Vec<usize>, number: u32, body: &[u8]| {
        offsets.push(file.len());
        file.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
        file.extend_from_slice(body);
        file.extend_from_slice(b"\nendobj\n");
    };
    if !packed {
        add(&mut file, &mut offsets, 1, catalog.as_bytes());
    }
    add(&mut file, &mut offsets, 2, tree.as_bytes());
    add(&mut file, &mut offsets, 3, page.as_bytes());
    let at = if packed {
        let header = "1 0 ";
        let mut stream = lopdf::Stream::new(
            dictionary! { "Type" => "ObjStm", "N" => 1, "First" => header.len() as i64 },
            [header.as_bytes(), catalog.as_bytes()].concat(),
        );
        stream.compress().unwrap();
        let mut body = format!(
            "<</Type/ObjStm/N 1/First {}/Filter/FlateDecode/Length {}>>\nstream\n",
            header.len(),
            stream.content.len()
        )
        .into_bytes();
        body.extend_from_slice(&stream.content);
        body.extend_from_slice(b"\nendstream");
        add(&mut file, &mut offsets, 4, &body);
        let section = file.len();
        let mut entries = vec![2, 0, 0, 0, 4];
        for &offset in offsets.iter().chain([&section]) {
            entries.push(1);
            entries.extend_from_slice(&u32::try_from(offset).unwrap().to_be_bytes());
        }
        file.extend_from_slice(
            format!(
                "5 0 obj\n<</Type/XRef/Size 6/Root 1 0 R/W[1 4 0]/Index[1 5]/Length {}>>\nstream\n",
                entries.len()
            )
            .as_bytes(),
        );
        file.extend_from_slice(&entries);
        file.extend_from_slice(b"\nendstream\nendobj\n");
        section
    } else {
        let section = file.len();
        let mut table = "xref\n0 4\n0000000000 65535 f \n".to_string();
        for offset in offsets {
            table += &format!("{offset:010} 00000 n \n");
        }
        table += "trailer\n<</Size 4/Root 1 0 R>>\n";
        file.extend_from_slice(table.as_bytes());
        section
    };
    file.extend_from_slice(format!("startxref\n{at}\n%%EOF\n").as_bytes());
    file
}

/// 解くと大きくなる字の並びは、予算の分だけ解いて、警告で答える。
fn what_would_parse_into_too_much_is_not_made() {
    for token in ["-1", ".1", "null", "true", "[]"] {
        for (len, packed) in [(4_000_000, false), (15 << 20, true)] {
            let bytes = crowded(token, len, packed);
            for navigation in [false, true] {
                let (info, used) = read_info(&bytes, navigation);
                assert_eq!(
                    kinds(&info),
                    [BookWarningKind::LimitReached(Limit::InfoBytes)],
                    "{token} {packed} {navigation}"
                );
                // 物 1 つの予算 96 MiB と、展開した中身 16 MiB、読んだ分。
                assert!(used < 116 << 20, "{token} {packed}: peak {used} B");
            }
        }
    }
}

/// ページと、ページが持つリンクか構造の要素の多い本。
fn busy(pages: usize, links: usize, elements: usize, items: usize) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let tree = doc.new_object_id();
    let mut kids: Vec<ObjectId> = Vec::new();
    for _ in 0..pages {
        let annotations: Vec<Object> = (0..links)
            .map(|_| {
                let link = dictionary! {
                    "Type" => "Annot", "Subtype" => "Link",
                    "Rect" => vec![10.into(), 20.into(), 30.into(), 40.into()],
                    "A" => dictionary! {
                        "S" => "URI",
                        "URI" => Object::string_literal("https://example.com/a/b"),
                    },
                };
                doc.add_object(link).into()
            })
            .collect();
        kids.push(doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => tree, "Annots" => annotations,
        }));
    }
    for n in 0..elements {
        doc.add_object(dictionary! {
            "Type" => "StructElem", "S" => "P", "P" => tree, "Pg" => kids[n % pages],
            "K" => vec![Object::Integer(n as i64)],
        });
    }
    let all: Vec<Object> = kids.iter().map(|&id| id.into()).collect();
    doc.objects.insert(
        tree,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Count" => pages as i64, "Kids" => all,
        }),
    );
    let outlines = doc.new_object_id();
    let ids: Vec<ObjectId> = (0..items).map(|_| doc.new_object_id()).collect();
    for (index, &id) in ids.iter().enumerate() {
        let mut item = dictionary! {
            "Parent" => outlines,
            "Title" => Object::string_literal("chapter"),
            "Dest" => vec![kids[index * pages / items].into(), Object::Name(b"Fit".to_vec())],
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
    let options = SaveOptions::builder()
        .use_object_streams(true)
        .use_xref_streams(true)
        .build();
    doc.save_with_options(&mut bytes, options).unwrap();
    bytes
}

/// 名前の行き先が `count` 個あり、目次の項目が最後の 1 つを使う本。`old` は
/// カタログの辞書に、そうでなければ節が 1 つの名前の木に持つ。
fn many_destinations(count: usize, old: bool) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let tree = doc.new_object_id();
    let page = doc.add_object(dictionary! { "Type" => "Page", "Parent" => tree });
    doc.objects.insert(
        tree,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Count" => 1, "Kids" => vec![page.into()],
        }),
    );
    let name = |index: usize| format!("section.{index:06}");
    let target = || -> Object {
        let zero = || Object::Integer(0);
        vec![page.into(), "XYZ".into(), zero(), zero(), Object::Null].into()
    };
    let destinations = if old {
        let mut dictionary = lopdf::Dictionary::new();
        for index in 0..count {
            dictionary.set(name(index), target());
        }
        doc.add_object(dictionary)
    } else {
        let pairs: Vec<Object> = (0..count)
            .flat_map(|index| [Object::string_literal(name(index)), target()])
            .collect();
        doc.add_object(dictionary! { "Names" => pairs })
    };
    let outlines = doc.new_object_id();
    let last = name(count - 1);
    let item = doc.add_object(dictionary! {
        "Parent" => outlines,
        "Title" => Object::string_literal("t"),
        "Dest" => if old {
            Object::Name(last.into_bytes())
        } else {
            Object::string_literal(last)
        },
    });
    doc.objects.insert(
        outlines,
        Object::Dictionary(dictionary! { "Type" => "Outlines", "First" => item }),
    );
    let mut catalog = dictionary! { "Type" => "Catalog", "Pages" => tree, "Outlines" => outlines };
    if old {
        catalog.set("Dests", destinations);
    } else {
        catalog.set("Names", dictionary! { "Dests" => destinations });
    }
    let catalog = doc.add_object(catalog);
    doc.trailer.set("Root", catalog);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    bytes
}

/// 大きい本は目次まで読める。
fn large_books_give_their_contents() {
    for (what, bytes, items) in [
        ("links", busy(3000, 4, 0, 500), 500),
        ("structure", busy(300, 0, 50_000, 500), 500),
        ("name tree", many_destinations(23_000, false), 1),
        ("destinations", many_destinations(23_000, true), 1),
    ] {
        let (info, used) = read_info(&bytes, true);
        let toc = info.navigation().map(|navigation| navigation.toc());
        assert_eq!(
            toc.map(<[_]>::len),
            Some(items),
            "{what}: {:?}",
            kinds(&info)
        );
        assert!(toc
            .unwrap()
            .iter()
            .all(|entry| entry.chapter_index.is_some()));
        assert!(used < 64 << 20, "{what}: peak {used} B");
    }
}

/// 題の長さの和の上限で切れた目次は、どちらの道でも警告を持つ。
fn contents_cut_at_the_length_of_titles_are_warned_of() {
    let bytes = book(Large::Title, 1100, false);
    let limit = [BookWarningKind::LimitReached(Limit::TocEntries)];
    let (info, _) = read_info(&bytes, true);
    let book = open_bytes(&bytes, Format::Pdf).unwrap();
    assert_eq!(kinds(&info), limit);
    let opened: Vec<_> = book.warnings().iter().map(|warning| warning.kind).collect();
    assert_eq!(opened, limit);
    assert_eq!(info.navigation().unwrap().toc().len(), book.toc().len());
    assert!(book.toc().len() < 1100);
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
    unused_names_are_not_held();
    large_objects_are_not_held_on_top_of_opening();
    nodes_of_a_deep_tree_are_not_held_together();
    what_would_parse_into_too_much_is_not_made();
    large_books_give_their_contents();
    contents_cut_at_the_length_of_titles_are_warned_of();
}
