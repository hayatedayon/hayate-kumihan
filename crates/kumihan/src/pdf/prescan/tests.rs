use super::*;

/// 手元の本の見積もりを量る。`PRESCAN_DIR` の下の PDF を読むだけで、名前は出さない。
#[test]
#[ignore = "measures files given from outside"]
fn measure_estimates() {
    fn walk(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, found);
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
            {
                found.push(path);
            }
        }
    }
    let mut files = Vec::new();
    for dir in std::env::var("PRESCAN_DIR").unwrap().split(':') {
        walk(std::path::Path::new(dir), &mut files);
    }
    let (mut parsed, mut unpacked, mut over, mut actual) = (0, 0, 0, 0);
    for path in &files {
        let bytes = std::fs::read(path).unwrap();
        match estimate(&bytes, usize::MAX) {
            Ok((q, u)) => {
                parsed = parsed.max(q);
                unpacked = unpacked.max(u);
            }
            Err(_) => over += 1,
        }
        // lopdf が作った物を同じ係数で数えた値と比べる。
        if let Ok(document) = lopdf::Document::load_mem(&bytes) {
            let held: usize = document
                .objects
                .values()
                .map(|object| {
                    let size = crate::pdf_tail::parsed_size(object);
                    match object {
                        Object::Stream(stream) => size - stream.content.capacity(),
                        _ => size,
                    }
                })
                .sum();
            let (q, _) = estimate(&bytes, usize::MAX).unwrap_or_default();
            if held > 1 << 20 {
                actual = actual.max(held * 100 / q.max(1));
            }
        }
    }
    eprintln!(
        "files={} max_parsed={parsed} max_unpacked={unpacked} over={over} held_percent={actual}",
        files.len()
    );
}

/// 参照・字の列・名前・入れ子を並べた PDF。`objects` を 1 番から書く。
fn file(objects: &[String]) -> Vec<u8> {
    let mut body = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        offsets.push(body.len());
        body.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", i + 1).as_bytes());
    }
    let at = body.len();
    let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for offset in offsets {
        table += &format!("{offset:010} 00000 n \n");
    }
    table += &format!(
        "trailer\n<</Size {}/Root 1 0 R>>\nstartxref\n{at}\n%%EOF\n",
        objects.len() + 1
    );
    body.extend_from_slice(table.as_bytes());
    body
}

/// lopdf が作った物が持つ大きさ。辞書の項目の入れ物は倍々に伸びるので、その分も数える。
/// ストリームの中身は入れない。
fn held_by_lopdf(bytes: &[u8]) -> usize {
    let document = lopdf::Document::load_mem(bytes).unwrap();
    // 辞書の値は項目の中にあるので、値そのものの分は足さない。
    let mut rest: Vec<(&Object, bool)> = document.objects.values().map(|o| (o, false)).collect();
    let mut size = 0;
    while let Some((object, held)) = rest.pop() {
        size += if held { 0 } else { size_of::<Object>() };
        let dictionary = match object {
            Object::Array(items) => {
                rest.extend(items.iter().map(|o| (o, false)));
                continue;
            }
            Object::String(bytes, _) | Object::Name(bytes) => {
                size += bytes.capacity();
                continue;
            }
            Object::Dictionary(dictionary) => dictionary,
            Object::Stream(stream) => &stream.dict,
            _ => continue,
        };
        // 1 項目は、ハッシュ、鍵、値と、番号の表の分。
        let entry = size_of::<Object>() + size_of::<Vec<u8>>() + 8 + 9;
        size += dictionary.len().next_power_of_two() * entry;
        for (key, value) in dictionary.iter() {
            size += key.capacity();
            rest.push((value, true));
        }
    }
    size
}

#[test]
fn the_estimate_is_not_below_what_the_objects_take() {
    let shapes = [
        format!("[{}]", "1 0 R ".repeat(1000)),
        format!("[{}]", "0 ".repeat(1025)),
        format!("[{}]", "[] ".repeat(500)),
        format!("{}0 0 0{}", "[".repeat(99), "]".repeat(99)),
        format!("[{}]", "(abcdefghi) <414243> /Name#20x ".repeat(300)),
        format!("[{}]", "<</K 1 0 R/L [2 0 R]/M <</N (n)>>>> ".repeat(200)),
        format!(
            "[{}]",
            format!("({}) ", "abcdefghij\\n".repeat(100)).repeat(50)
        ),
        format!(
            "<<{}>>",
            (0..1025).map(|i| format!("/K{i} 0 ")).collect::<String>()
        ),
        format!(
            "<<{}>>",
            (0..900)
                .map(|i| format!("/Key{i} 1 0 R "))
                .collect::<String>()
        ),
        "<</Length 5>>\nstream\n[[[[[\nendstream".to_string(),
        "(a long string that is the object itself)".to_string(),
        "/AName".to_string(),
        "12".to_string(),
    ];
    for shape in &shapes {
        let bytes = file(&[
            "<</Type/Catalog/Pages 2 0 R>>".to_string(),
            "<</Type/Pages/Kids[]/Count 0>>".to_string(),
            shape.clone(),
        ]);
        let (estimated, _) = estimate(&bytes, usize::MAX).unwrap();
        let held = held_by_lopdf(&bytes);
        assert!(
            estimated >= held,
            "{estimated} < {held}: {:?}",
            &shape[..shape.len().min(40)]
        );
    }
}

fn open_error(bytes: &[u8]) -> crate::ErrorKind {
    crate::open_bytes(bytes, crate::Format::Pdf)
        .map(drop)
        .unwrap_err()
        .kind()
}

/// カタログと空のページの木の後に、`more` を置く。
fn book(more: String) -> Vec<u8> {
    file(&[
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        "<</Type/Pages/Kids[]/Count 0>>".to_string(),
        more,
    ])
}

/// 短い字句だけで、解いた後が大きくなるファイルは開かない。
#[test]
fn a_file_of_many_small_values_is_refused() {
    let bytes = book(format!("[{}]", "[] ".repeat(600_000)));
    assert!(bytes.len() < 2 << 20, "{}", bytes.len());
    assert_eq!(open_error(&bytes), crate::ErrorKind::LimitExceeded);
}

/// `size` バイトに展開する束を `count` 個持つファイル。`keys` は辞書の型と束の鍵。
fn object_streams(keys: &str, size: usize, count: usize) -> Vec<u8> {
    use std::io::Write as _;
    let mut content = b"4 0 ".to_vec();
    content.resize(size, b' ');
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    encoder.write_all(&content).unwrap();
    let data = encoder.finish().unwrap();
    let mut bytes = book(String::new());
    let at = bytes.windows(4).position(|w| w == b"xref").unwrap();
    let mut objects = Vec::new();
    for number in 0..count {
        objects.extend(
            format!(
                "{} 0 obj\n<<{keys}/Filter/FlateDecode/Length {}>>\nstream\n",
                9 + number,
                data.len()
            )
            .into_bytes(),
        );
        objects.extend(&data);
        objects.extend(b"\nendstream\nendobj\n");
    }
    bytes.splice(at..at, objects);
    bytes
}

fn oversized_object_stream(keys: &str) -> Vec<u8> {
    object_streams(keys, MAX_OBJECT_STREAM + 4096, 1)
}

/// 展開すると大きいオブジェクトストリームを持つファイルは、型の名前の書き方によらず開かない。
#[test]
fn an_oversized_object_stream_is_refused() {
    for keys in [
        "/Type/ObjStm/N 1/First 4",
        "/Type/Obj#53tm/N 1/First 4",
        "/Type/#4f#62#6a#53#74#6d/N 1/First 4",
        // 型の名前が無くても、束の鍵があれば同じに数える。
        "/N 1/First 4",
        "/N 1 /#46irst 4",
        // `N` も `#xx` で書ける。
        "/#4E 1/#46irst 4",
    ] {
        let bytes = oversized_object_stream(keys);
        assert!(bytes.len() <= SMALL_FILE, "{}", bytes.len());
        assert_eq!(
            check(&bytes).map_err(|e| e.kind()),
            Err(crate::ErrorKind::LimitExceeded),
            "{keys}"
        );
        assert_eq!(
            open_error(&bytes),
            crate::ErrorKind::LimitExceeded,
            "{keys}"
        );
    }
}

/// なめないで済ませる長さでは、どんな並びでも見積もりが上限を超えない。
#[test]
fn a_file_too_small_to_scan_cannot_reach_the_limit() {
    for piece in [
        "[", "[]", "<<", "<</", "/", "()", "<>", "0 ", "obj ", "<</ 0", "[<<",
    ] {
        for open in ["", "[", "<</K["] {
            let mut bytes = format!("1 0 obj {open}").into_bytes();
            while bytes.len() + piece.len() <= SMALL_FILE {
                bytes.extend_from_slice(piece.as_bytes());
            }
            let (estimated, _) = estimate(&bytes, usize::MAX).unwrap();
            assert!(estimated <= MAX_PARSED, "{open}{piece}: {estimated}");
        }
    }
}

/// 表の位置がずれた本は、今までどおり開く。
#[test]
fn a_file_with_a_damaged_table_still_opens() {
    let mut bytes = file(&[
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_string(),
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 10 10]>>".to_string(),
    ]);
    let at = bytes.windows(4).position(|w| w == b"xref").unwrap();
    bytes.splice(at..at, b"% moved\n".repeat(20));
    crate::open_bytes(&bytes, crate::Format::Pdf).unwrap();
}

/// 前走査の途中でも取り消せる。
#[test]
fn the_scan_stops_when_cancelled() {
    let token = crate::CancelToken::new();
    token.cancel();
    let _watch = crate::cancel::watch(Some(&token));
    let error = check(&book("[]".to_string())).unwrap_err();
    assert_eq!(error.kind(), crate::ErrorKind::Cancelled);
}

/// 型の名前の無い束も、展開の合計の上限に入る。
#[test]
fn object_streams_without_a_type_count_toward_the_total() {
    let count = MAX_OBJECT_STREAMS / MAX_OBJECT_STREAM + 1;
    let bytes = object_streams("/N 1/First 4", MAX_OBJECT_STREAM - 4096, count);
    assert!(bytes.len() <= SMALL_FILE, "{}", bytes.len());
    assert_eq!(
        check(&bytes).map_err(|e| e.kind()),
        Err(crate::ErrorKind::LimitExceeded)
    );
}

/// しおりの `First` は参照なので、束と見なさず、今までどおり開く。
#[test]
fn a_file_with_bookmarks_is_not_refused() {
    let bytes = file(&[
        "<</Type/Catalog/Pages 2 0 R/Outlines 4 0 R>>".to_string(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_string(),
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 10 10]>>".to_string(),
        "<</Type/Outlines/First 5 0 R/Last 5 0 R/Count 1>>".to_string(),
        "<</Title(a)/Parent 4 0 R/Dest[3 0 R/Fit]/N 1>>".to_string(),
    ]);
    assert!(!may_hold_object_stream(&bytes));
    crate::open_bytes(&bytes, crate::Format::Pdf).unwrap();
    // 長さがしきい値を超えて全部なめる形でも、断らない。
    let (_, unpacked) = estimate(&bytes, MAX_PARSED).unwrap();
    assert_eq!(unpacked, 0);
}

/// lopdf が読まない深さは、積まずに数える。
#[test]
fn deep_nesting_does_not_grow_the_scan() {
    let bytes = [b"1 0 obj ".to_vec(), b"<<".repeat(400_000)].concat();
    let mut scan = Scan {
        parsed: 0,
        limit: MAX_PARSED,
        unpacked: 0,
        inflated: 0,
        frames: Vec::new(),
        deep: 0,
    };
    scan.run(&bytes, false).unwrap();
    assert!(
        scan.frames.capacity() <= 2 * MAX_DEPTH,
        "{}",
        scan.frames.capacity()
    );
}

/// 圧縮しないオブジェクトストリームを 1 つ持つファイル。
fn plain_object_stream(length: &str, content: &[u8]) -> Vec<u8> {
    let mut bytes = book(String::new());
    let at = bytes.windows(4).position(|w| w == b"xref").unwrap();
    let mut object = format!("9 0 obj\n<</N 1/First 4/Length {length}>>\nstream\n").into_bytes();
    object.extend_from_slice(content);
    object.extend(b"\nendstream\nendobj\n");
    bytes.splice(at..at, object);
    bytes
}

/// 束の中の物はストリームを持てないので、中の束は展開しない。
#[test]
fn an_object_stream_inside_an_object_stream_is_not_opened() {
    let inner = "4 0 <</N 1/First 4/Length 8>>\nstream\n5 0 null\nendstream";
    let bytes = plain_object_stream(&inner.len().to_string(), inner.as_bytes());
    let (_, unpacked) = estimate(&bytes, MAX_PARSED).unwrap();
    assert_eq!(unpacked, inner.len());
}

/// 番号の表が同じ物を何度も指すと、指した回数だけ数える。
#[test]
fn an_object_named_many_times_counts_each_time() {
    let index = "1 0 ".repeat(1000);
    let content = format!("{index}[{}]", "0 ".repeat(1000));
    let keys = format!("/N 1000/First {}", index.len());
    let mut bytes = book(String::new());
    let at = bytes.windows(4).position(|w| w == b"xref").unwrap();
    let object = format!(
        "9 0 obj\n<<{keys}/Length {}>>\nstream\n{content}\nendstream\nendobj\n",
        content.len()
    );
    bytes.splice(at..at, object.into_bytes());
    assert_eq!(
        check(&bytes).map_err(|e| e.kind()),
        Err(crate::ErrorKind::LimitExceeded)
    );
}

/// 長さが別の物に書かれ、圧縮した中身に `endstream` の字がある束も、全部を数える。
#[test]
fn a_stream_of_unknown_length_is_read_past_the_first_end_word() {
    use std::io::Write as _;
    let mut content = b"4 0 \nendstream ".to_vec();
    content.resize(MAX_OBJECT_STREAM + 4096, b' ');
    // 圧縮しない形の塊にすると、中身の字がそのまま出る。
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::none());
    encoder.write_all(&content).unwrap();
    let data = encoder.finish().unwrap();
    let mut bytes = book(String::new());
    let at = bytes.windows(4).position(|w| w == b"xref").unwrap();
    let mut object =
        b"9 0 obj\n<</N 1/First 4/Filter/FlateDecode/Length 8 0 R>>\nstream\n".to_vec();
    object.extend(&data);
    object.extend(b"\nendstream\nendobj\n");
    bytes.splice(at..at, object);
    assert_eq!(
        check(&bytes).map_err(|e| e.kind()),
        Err(crate::ErrorKind::LimitExceeded)
    );
}

/// 長さを別の物に書いた束は、圧縮してもしなくても、ふつうに開く。
#[test]
fn an_object_stream_of_unknown_length_still_opens() {
    let bytes = plain_object_stream("8 0 R", b"4 0 [1 2 3]");
    // 終わりの言葉の前の改行も入る。
    assert_eq!(estimate(&bytes, MAX_PARSED).unwrap().1, 12);
    crate::open_bytes(&book_with_stream(), crate::Format::Pdf).unwrap();
}

/// 圧縮した束の長さを別の物に書いたファイル。後ろにもストリームがある。
fn book_with_stream() -> Vec<u8> {
    use std::io::Write as _;
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    encoder.write_all(b"4 0 [1 2 3]").unwrap();
    let data = encoder.finish().unwrap();
    let mut bytes = file(&[
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_string(),
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 10 10]>>".to_string(),
    ]);
    let at = bytes.windows(4).position(|w| w == b"xref").unwrap();
    let mut objects =
        b"9 0 obj\n<</Type/ObjStm/N 1/First 4/Filter/FlateDecode/Length 8 0 R>>\nstream\n".to_vec();
    objects.extend(&data);
    objects
        .extend(b"\nendstream\nendobj\n10 0 obj\n<</Length 3>>\nstream\nabc\nendstream\nendobj\n");
    bytes.splice(at..at, objects);
    bytes
}

/// 展開した後で失敗する束も、失敗までに出た量を合計に入れる。
#[test]
fn what_a_failing_stream_put_out_counts_toward_the_total() {
    use std::io::Write as _;
    // PNG の予測子の種類に無い値が並ぶので、展開の後で失敗する。
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    encoder
        .write_all(&vec![99; MAX_OBJECT_STREAM - 4096])
        .unwrap();
    let data = encoder.finish().unwrap();
    let mut bytes = book(String::new());
    let at = bytes.windows(4).position(|w| w == b"xref").unwrap();
    let mut objects = Vec::new();
    for number in 0..MAX_OBJECT_STREAMS / MAX_OBJECT_STREAM + 1 {
        objects.extend(
            format!(
                "{} 0 obj\n<</N 1/First 4/Filter/FlateDecode/DecodeParms<</Predictor 12/Columns 4>>/Length {}>>\nstream\n",
                9 + number,
                data.len()
            )
            .into_bytes(),
        );
        objects.extend(&data);
        objects.extend(b"\nendstream\nendobj\n");
    }
    bytes.splice(at..at, objects);
    assert_eq!(
        check(&bytes).map_err(|e| e.kind()),
        Err(crate::ErrorKind::LimitExceeded)
    );
}

/// zlib の頭と、何も出さない圧縮の塊。塊の中に終わりの言葉の字が 2 度ある。
const SILENT: &[u8] = &[
    0x78, 0x9c, 0xec, 0xc0, 0x01, 0x6c, 0x1b, 0x86, 0x61, 0x18, 0x00, 0x00, 0x65, 0x6e, 0x64, 0x73,
    0x74, 0x72, 0x65, 0x61, 0x6d, 0x65, 0x6e, 0x64, 0x73, 0x74, 0x72, 0x65, 0x61, 0x6d, 0x24, 0x49,
    0x92, 0x24, 0x49, 0x92, 0x24, 0x49, 0x92, 0x24, 0x49, 0x92, 0x24, 0x49, 0x92, 0x24, 0x49, 0x92,
    0x24, 0x49, 0x92, 0x24, 0x49, 0x92, 0x24, 0x49, 0x92, 0x24, 0x49, 0x92, 0x24, 0x49, 0x92, 0x24,
    0x49, 0x92, 0x24, 0x49, 0x92, 0x24, 0x49, 0x92, 0xa4, 0x9c, 0xee, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x80, 0x03, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xf0, 0xff, 0x01, 0x00, 0x00, 0xff, 0xff,
];

/// 後ろで切っても出る量が増えない間があっても、圧縮の終わりまで試す。
#[test]
fn a_stream_is_tried_until_its_compression_ends() {
    use std::io::Write as _;
    let mut content = b"4 0 ".to_vec();
    content.resize(MAX_OBJECT_STREAM + 4096, b' ');
    let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    encoder.write_all(&content).unwrap();
    let mut data = SILENT.to_vec();
    data.extend(encoder.finish().unwrap());
    let (a, b) = content.iter().fold((1u32, 0u32), |(a, b), &byte| {
        let a = (a + u32::from(byte)) % 65521;
        (a, (b + a) % 65521)
    });
    data.extend((b << 16 | a).to_be_bytes());
    let mut bytes = book(String::new());
    let at = bytes.windows(4).position(|w| w == b"xref").unwrap();
    let mut object =
        b"9 0 obj\n<</N 1/First 4/Filter/FlateDecode/Length 8 0 R>>\nstream\n".to_vec();
    object.extend(&data);
    object.extend(b"\nendstream\nendobj\n");
    bytes.splice(at..at, object);
    assert_eq!(
        check(&bytes).map_err(|e| e.kind()),
        Err(crate::ErrorKind::LimitExceeded)
    );
}

/// 束の印があるのに読めない辞書は、展開の上限いっぱいとして数える。
#[test]
fn an_unreadable_stream_dictionary_counts_the_most() {
    let count = MAX_OBJECT_STREAMS / MAX_OBJECT_STREAM + 1;
    let bytes = object_streams("/N 1/First 4/X }", 16, count);
    assert_eq!(
        check(&bytes).map_err(|e| e.kind()),
        Err(crate::ErrorKind::LimitExceeded)
    );
}
