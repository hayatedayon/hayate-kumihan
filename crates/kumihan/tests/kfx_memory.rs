//! 画像を多く含む大きい KFX を開くあいだの確保の最大値が、ファイルの大きさの 1 倍台に
//! 収まることを確かめる。確保の最大値は割り当ての回数と大きさから数えるので、機械の速さに
//! よらず、毎回ほぼ同じ値になる。確保の数え方が他のテストに混ざらないよう、このファイルの
//! テストは 1 つだけにする。
#![cfg(feature = "kfx")]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use hayate_kumihan::{open, open_bytes, ErrorKind, Format, OpenOptions};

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

// ここから、テスト用の KFX を組む（Ion の書き出しと CONT の組み立て）。
fn var_uint(mut value: u64) -> Vec<u8> {
    let mut groups = vec![(value & 0x7f) as u8];
    value >>= 7;
    while value > 0 {
        groups.push((value & 0x7f) as u8);
        value >>= 7;
    }
    groups.reverse();
    let last = groups.len() - 1;
    groups[last] |= 0x80;
    groups
}

fn typed(typ: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    if payload.len() <= 13 {
        out.push((typ << 4) | payload.len() as u8);
    } else {
        out.push((typ << 4) | 14);
        out.extend(var_uint(payload.len() as u64));
    }
    out.extend(payload);
    out
}

fn ion_str(s: &str) -> Vec<u8> {
    typed(8, s.as_bytes())
}

fn ion_sym(id: u64) -> Vec<u8> {
    let bytes = id.to_be_bytes();
    let first = bytes.iter().position(|b| *b != 0).unwrap_or(7);
    typed(7, &bytes[first..])
}

fn ion_int(v: i64) -> Vec<u8> {
    if v == 0 {
        return vec![0x20];
    }
    let bytes = v.unsigned_abs().to_be_bytes();
    let first = bytes.iter().position(|b| *b != 0).unwrap_or(7);
    typed(2, &bytes[first..])
}

fn ion_list(items: &[Vec<u8>]) -> Vec<u8> {
    typed(11, &items.concat())
}

fn ion_struct(fields: &[(u64, Vec<u8>)]) -> Vec<u8> {
    let mut payload = Vec::new();
    for (fid, value) in fields {
        payload.extend(var_uint(*fid));
        payload.extend(value);
    }
    typed(13, &payload)
}

/// ENTY の封筒を付けた実体（id・種類・中身）。
fn entity(id: u64, typ: u64, payload: &[u8]) -> (u64, u64, Vec<u8>) {
    let mut data = b"ENTY".to_vec();
    data.extend(1u16.to_le_bytes());
    data.extend(21u32.to_le_bytes());
    data.extend(b"\xe0\x01\x00\xea");
    data.extend(ion_struct(&[(410, ion_int(0)), (411, ion_int(0))]));
    assert_eq!(data.len(), 21);
    data.extend(payload);
    (id, typ, data)
}

/// 局所の記号を 852 から順に持つ CONT を組む。
fn container(symbols: &[String], entities: Vec<(u64, u64, Vec<u8>)>) -> Vec<u8> {
    let doc_symbols = {
        let payload = ion_struct(&[
            (
                6,
                ion_list(&[ion_struct(&[
                    (4, ion_str("YJ_symbols")),
                    (5, ion_int(10)),
                    (8, ion_int(851)),
                ])]),
            ),
            (
                7,
                ion_list(&symbols.iter().map(|name| ion_str(name)).collect::<Vec<_>>()),
            ),
        ]);
        let annot = var_uint(3);
        let mut inner = var_uint(annot.len() as u64);
        inner.extend(annot);
        inner.extend(payload);
        let mut out = b"\xe0\x01\x00\xea".to_vec();
        out.extend(typed(14, &inner));
        out
    };
    let index_len = entities.len() * 24;
    let info_offset = 18 + index_len + doc_symbols.len();
    let info = {
        let mut out = b"\xe0\x01\x00\xea".to_vec();
        out.extend(ion_struct(&[
            (409, ion_str("CR!TEST")),
            (410, ion_int(0)),
            (411, ion_int(0)),
            (412, ion_int(4096)),
            (413, ion_int(18)),
            (414, ion_int(index_len as i64)),
            (415, ion_int((18 + index_len) as i64)),
            (416, ion_int(doc_symbols.len() as i64)),
        ]));
        out
    };
    let header_len = info_offset + info.len();
    let total: usize = entities.iter().map(|(_, _, d)| d.len()).sum();
    let mut out = Vec::with_capacity(header_len + total);
    out.extend(b"CONT");
    out.extend(2u16.to_le_bytes());
    out.extend((header_len as u32).to_le_bytes());
    out.extend((info_offset as u32).to_le_bytes());
    out.extend((info.len() as u32).to_le_bytes());
    let mut offset = 0usize;
    for (id, typ, data) in &entities {
        out.extend((*id as u32).to_le_bytes());
        out.extend((*typ as u32).to_le_bytes());
        out.extend((offset as u64).to_le_bytes());
        out.extend((data.len() as u64).to_le_bytes());
        offset += data.len();
    }
    out.extend(&doc_symbols);
    out.extend(&info);
    assert_eq!(out.len(), header_len);
    for (_, _, data) in &entities {
        out.extend(data);
    }
    out
}

fn assert_all_images(book: &hayate_kumihan::Book) {
    for i in 0..IMAGES {
        let image = book.image(&format!("kfx/resource/loc{i}.png")).unwrap();
        assert_eq!(image.len(), IMAGE_BYTES);
        assert_eq!(image[8], i as u8);
    }
}

const IMAGES: usize = 8;
const IMAGE_BYTES: usize = 8 << 20;

/// 8 MiB の画像 8 枚（PNG の頭を持つだけで、中身は組版に使われない）を持つ KFX を組む。
fn big_kfx() -> Vec<u8> {
    // 記号: 852 = 節、853 = 本文の流れ、854.. = 資源の名前、続けて資源の場所。
    let mut symbols = vec!["sec".to_string(), "story".to_string()];
    symbols.extend((0..IMAGES).map(|i| format!("res{i}")));
    symbols.extend((0..IMAGES).map(|i| format!("resource/loc{i}")));
    let res = |i: usize| 854 + i as u64;
    let loc = |i: usize| 854 + IMAGES as u64 + i as u64;

    let mut entities = vec![
        entity(
            348,
            258,
            &ion_struct(&[(
                169,
                ion_list(&[ion_struct(&[(170, ion_list(&[ion_sym(852)]))])]),
            )]),
        ),
        entity(
            852,
            260,
            &ion_struct(&[
                (174, ion_sym(852)),
                (
                    141,
                    ion_list(&[ion_struct(&[
                        (155, ion_int(900)),
                        (176, ion_sym(853)),
                        (159, ion_sym(269)),
                    ])]),
                ),
            ]),
        ),
        entity(
            853,
            259,
            &ion_struct(&[
                (176, ion_sym(853)),
                (
                    146,
                    ion_list(
                        &(0..IMAGES)
                            .map(|i| {
                                ion_struct(&[
                                    (155, ion_int(901 + i as i64)),
                                    (159, ion_sym(271)),
                                    (175, ion_sym(res(i))),
                                ])
                            })
                            .collect::<Vec<_>>(),
                    ),
                ),
            ]),
        ),
    ];
    for i in 0..IMAGES {
        entities.push(entity(
            res(i),
            164,
            &ion_struct(&[
                (175, ion_sym(res(i))),
                (165, ion_str(&format!("resource/loc{i}"))),
                (162, ion_str("image/png")),
            ]),
        ));
    }
    for i in 0..IMAGES {
        let mut payload = vec![0u8; IMAGE_BYTES];
        payload[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        payload[8] = i as u8;
        entities.push(entity(loc(i), 417, &payload));
    }
    container(&symbols, entities)
}

/// 8 MiB の文章の部品と、1 行の目次を持つ KFX。
fn long_text_kfx() -> Vec<u8> {
    // 記号: 852 = 節、853 = 本文の流れ、854 = 文章。
    let symbols = ["sec", "story", "content"].map(str::to_string);
    let text = "a".repeat(8 << 20);
    let entities = vec![
        entity(
            348,
            258,
            &ion_struct(&[(
                169,
                ion_list(&[ion_struct(&[(170, ion_list(&[ion_sym(852)]))])]),
            )]),
        ),
        entity(
            852,
            260,
            &ion_struct(&[
                (174, ion_sym(852)),
                (141, ion_list(&[ion_struct(&[(176, ion_sym(853))])])),
            ]),
        ),
        entity(
            853,
            259,
            &ion_struct(&[
                (176, ion_sym(853)),
                (
                    146,
                    ion_list(&[ion_struct(&[
                        (155, ion_int(901)),
                        (145, ion_struct(&[(4, ion_sym(854)), (403, ion_int(0))])),
                    ])]),
                ),
            ]),
        ),
        entity(
            854,
            145,
            &ion_struct(&[(4, ion_sym(854)), (146, ion_list(&[ion_str(&text)]))]),
        ),
    ];
    container(&symbols, entities)
}

/// テストが落ちても消える、一時のフォルダ。
struct TempDir(std::path::PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 4 MiB の実体 1 つを、索引の 1000 行が全部指す KFX（細工したもの）。
fn overlapping_kfx() -> Vec<u8> {
    let rows = 1000usize;
    let mut payload = vec![0u8; 4 << 20];
    payload[0] = 0x20;
    let mut entities = vec![entity(852, 145, &payload)];
    entities.extend((1..rows).map(|i| entity(852 + i as u64, 145, &[])));
    let mut bytes = container(&[], entities);
    let first: Vec<u8> = bytes[18 + 8..18 + 24].to_vec();
    for row in 1..rows {
        let at = 18 + row * 24 + 8;
        bytes[at..at + 16].copy_from_slice(&first);
    }
    bytes
}

/// 本を開かずに読むときの上限の、どれもすぐ下まで詰めた本。記号の表、覚える値、解いて捨てる
/// 値のそれぞれが、値 1 つの確保の重い形をしている。
fn crowded_kfx() -> Vec<u8> {
    // 記号: 852 = 節、853 = 本文の流れ、854 = 画像の名前、855 = 画像の場所、残りは埋め草。
    let mut symbols = vec!["sec", "story", "res", "resource/loc"]
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
    symbols.extend((0..90_000).map(|i| format!("s{i}")));
    let one_field = ion_struct(&[(155, ion_int(1))]);
    let items = |count: usize| ion_list(&vec![one_field.clone(); count]);
    let mut entities = vec![
        entity(
            348,
            258,
            &ion_struct(&[(
                169,
                ion_list(&[ion_struct(&[(170, ion_list(&[ion_sym(852)]))])]),
            )]),
        ),
        entity(
            852,
            260,
            &ion_struct(&[
                (174, ion_sym(852)),
                (141, ion_list(&[ion_struct(&[(176, ion_sym(853))])])),
            ]),
        ),
        // 解いて捨てる値。最後の項目が画像。
        entity(853, 259, &{
            let mut content = vec![one_field.clone(); 99_000];
            content.push(ion_struct(&[(159, ion_sym(271)), (175, ion_sym(854))]));
            ion_struct(&[(176, ion_sym(853)), (146, ion_list(&content))])
        }),
        entity(
            854,
            164,
            &ion_struct(&[
                (175, ion_sym(854)),
                (165, ion_str("resource/loc")),
                (162, ion_str("image/png")),
            ]),
        ),
        // 覚える値。
        entity(900, 164, &items(49_000)),
        entity(855, 417, b"\x89PNG\r\n\x1a\n"),
    ];
    // 索引の行。
    entities.extend((0..90_000).map(|i| entity(1000 + i, 500, &[])));
    container(&symbols, entities)
}

#[test]
fn opening_a_big_kfx_keeps_the_peak_near_the_file_size() {
    let bytes = big_kfx();
    let file_size = bytes.len();
    let dir =
        TempDir(std::env::temp_dir().join(format!("kumihan-kfx-memory-{}", std::process::id())));
    std::fs::create_dir_all(&dir.0).unwrap();
    let path = dir.0.join("big.kfx");
    std::fs::write(&path, &bytes).unwrap();

    // 利用者が持つバイト列から開くとき。バイト列は利用者のもので、数えない。
    let (book, from_bytes) = peak_growth(|| open_bytes(&bytes, Format::Kfx).unwrap());
    assert_all_images(&book);
    drop(book);
    // 表紙の名前が無い本の書誌は、本を開かず、章が最初に見せる画像 1 枚だけを持つ。
    // どの上限にも当たらないぎりぎりの本の、本を開かない読み。
    let crowded = crowded_kfx();
    let (info, crowded_peak) = peak_growth(|| {
        OpenOptions::default()
            .with_navigation(true)
            .open_info_reader(std::io::Cursor::new(&crowded), Format::Kfx)
            .unwrap()
    });
    assert!(info.warnings().is_empty(), "{:?}", info.warnings());
    assert_eq!(info.cover().unwrap().href(), "kfx/resource/loc.png");
    eprintln!(
        "crowded {} B, open_info peak {crowded_peak} B",
        crowded.len()
    );
    assert!(crowded_peak < 32_000_000, "{crowded_peak} B");
    drop(info);
    drop(crowded);
    let (info, info_peak) = peak_growth(|| {
        OpenOptions::default()
            .open_info_reader(std::io::Cursor::new(&bytes), Format::Kfx)
            .unwrap()
    });
    assert_eq!(info.cover().unwrap().href(), "kfx/resource/loc0.png");
    assert!(
        info_peak < IMAGE_BYTES + (1 << 20),
        "open_info peak {info_peak} B"
    );
    drop(info);
    drop(bytes);

    // ファイルから開くとき。
    let (book, from_file) = peak_growth(|| open(&path).unwrap());
    assert_all_images(&book);
    drop(book);

    let ratio = |n: usize| n as f64 / file_size as f64;
    eprintln!(
        "file {} B, open_bytes peak {:.2}x, open peak {:.2}x",
        file_size,
        ratio(from_bytes),
        ratio(from_file)
    );
    // 残る画像の写しが 1 倍で、そこに一度に 1 枚分と本文の組み立てが乗る。
    assert!(
        ratio(from_bytes) < 1.1,
        "open_bytes peak {:.2}x of the file",
        ratio(from_bytes)
    );
    assert!(
        ratio(from_file) < 1.2,
        "open peak {:.2}x of the file",
        ratio(from_file)
    );

    // 同じ範囲を 1000 行が指す細工は、中身を読む前に、どちらの入口も同じに断る。
    // 断らずに行ごとに読むと 4 GiB を確保するので、増えが 1 MiB に収まることで確かめる。
    let overlap = overlapping_kfx();
    let overlap_path = dir.0.join("overlap.kfx");
    std::fs::write(&overlap_path, &overlap).unwrap();
    let (result, from_bytes) = peak_growth(|| open_bytes(&overlap, Format::Kfx));
    assert!(matches!(&result, Err(e) if e.kind() == ErrorKind::LimitExceeded));
    assert!(from_bytes < 1 << 20, "open_bytes grew {from_bytes} B");
    let (result, from_file) = peak_growth(|| open(&overlap_path));
    assert!(matches!(&result, Err(e) if e.kind() == ErrorKind::LimitExceeded));
    assert!(from_file < 1 << 20, "open grew {from_file} B");

    // 目次を頼んだ書誌の読みは、文章の部品を読まない。
    let long = long_text_kfx();
    let options = OpenOptions::default().with_navigation(true);
    let (info, growth) = peak_growth(|| {
        options
            .open_info_reader(std::io::Cursor::new(&long), Format::Kfx)
            .unwrap()
    });
    assert_eq!(info.navigation().unwrap().chapters().len(), 1);
    assert!(growth < 1 << 20, "open_info grew {growth} B");
}
