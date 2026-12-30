use super::*;

/// `PRESCAN_DIR` の下の PDF の見積もりを量る。読むだけで、名前は出さない。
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
        assert_eq!(
            check(&bytes, None).map_err(|e| e.kind()),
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
    let error = check(&book("[]".to_string()), None).unwrap_err();
    assert_eq!(error.kind(), crate::ErrorKind::Cancelled);
}

/// 型の名前の無い束も、展開の合計の上限に入る。
#[test]
fn object_streams_without_a_type_count_toward_the_total() {
    let count = MAX_OBJECT_STREAMS / MAX_OBJECT_STREAM + 1;
    let bytes = object_streams("/N 1/First 4", MAX_OBJECT_STREAM - 4096, count);
    assert_eq!(
        check(&bytes, None).map_err(|e| e.kind()),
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
    crate::open_bytes(&bytes, crate::Format::Pdf).unwrap();
    // 長さがしきい値を超えて全部なめる形でも、断らない。
    let (_, unpacked) = estimate(&bytes, MAX_PARSED).unwrap();
    assert_eq!(unpacked, 0);
}

/// lopdf が読まない深さは、積まずに数える。
#[test]
fn deep_nesting_does_not_grow_the_scan() {
    let bytes = [b"1 0 obj ".to_vec(), b"<<".repeat(400_000)].concat();
    let mut scan = Scan::new(bytes.len(), MAX_PARSED);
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
        check(&bytes, None).map_err(|e| e.kind()),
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
        check(&bytes, None).map_err(|e| e.kind()),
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
        check(&bytes, None).map_err(|e| e.kind()),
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
        check(&bytes, None).map_err(|e| e.kind()),
        Err(crate::ErrorKind::LimitExceeded)
    );
}

/// 束の印があるのに読めない辞書は、展開の上限いっぱいとして数える。
#[test]
fn an_unreadable_stream_dictionary_counts_the_most() {
    let count = MAX_OBJECT_STREAMS / MAX_OBJECT_STREAM + 1;
    let bytes = object_streams("/N 1/First 4/X }", 16, count);
    assert_eq!(
        check(&bytes, None).map_err(|e| e.kind()),
        Err(crate::ErrorKind::LimitExceeded)
    );
}

/// ストリームの中に `what` を置いた本。
fn hidden(what: &[u8]) -> Vec<u8> {
    let mut bytes = book(String::new());
    let at = bytes.windows(4).position(|w| w == b"xref").unwrap();
    let mut object = format!("9 1 obj\n<</Length {}>>\nstream\n", what.len()).into_bytes();
    object.extend_from_slice(what);
    object.extend_from_slice(b"\nendstream\nendobj\n");
    bytes.splice(at..at, object);
    bytes
}

fn refused(bytes: &[u8]) -> bool {
    match check(bytes, None) {
        Ok(()) => false,
        Err(error) => {
            assert_eq!(error.kind(), crate::ErrorKind::LimitExceeded);
            true
        }
    }
}

/// ストリームの中に置いた物も、表はそこを指せるので数える。頭は lopdf が読む形で探す。
#[test]
fn objects_inside_a_stream_are_counted() {
    let values = format!("[{}]", "[] ".repeat(600_000));
    for head in [
        "9 0 obj ",
        "9 0obj",
        "9 0 %c\nobj\n",
        "9\0 0\x0cobj",
        "9 %c\r0 obj",
    ] {
        let bytes = hidden(format!("{head}{values}").as_bytes());
        assert!(refused(&bytes), "{head:?}");
    }
    // 同じ値を何度も指せる形は、読み直す量で断る。
    let bytes = hidden(format!("{}[{}]", "9 0 obj [".repeat(100), "0 ".repeat(100_000)).as_bytes());
    assert!(refused(&bytes));
}

#[test]
fn an_object_stream_inside_a_stream_is_counted() {
    let outer = oversized_object_stream("/N 1/First 4");
    let from = outer.windows(7).position(|w| w == b"9 0 obj").unwrap();
    let to = outer.windows(9).position(|w| w == b"endstream").unwrap();
    // 中の `endstream` で外の中身が切れないよう、長さを書いて包む。
    assert!(refused(&hidden(&outer[from..to + 9])));
}

/// 本文の表の項目と、相互参照ストリームの項目も数える。
#[test]
fn entries_of_cross_reference_tables_are_counted() {
    let many = MAX_PARSED / XREF_ENTRY + 1;
    let table = format!("xref\n0 {many}\n{}", "0 0 n\n".repeat(many));
    assert!(refused(&hidden(table.as_bytes())));

    let stream = object_streams("/Type/XRef/W[1 0 0]", MAX_OBJECT_STREAM - 4096, 1);
    assert!(refused(&stream));
    let stream = object_streams("/Type/XRef/W[1 2 1]", 1 << 20, 1);
    assert!(!refused(&stream));
    // `XRefStm` が出るたびに、lopdf は表を展開し直す。
    let mut reread = stream;
    reread.extend("/XRefStm 9 ".repeat(600).into_bytes());
    assert!(refused(&reread));
}

/// 長さの分からないストリームは、ファイルの終わりまで写されるものとして数える。
#[test]
fn copies_of_streams_are_limited() {
    let pad = " ".repeat(1 << 20);
    let streams = |dictionary: &str, extra: &str| {
        let body = format!("<<{dictionary}>>\nstream\nab\nendstream");
        let mut objects = vec![
            "<</Type/Catalog/Pages 2 0 R>>".to_string(),
            "<</Type/Pages/Kids[]/Count 0>>".to_string(),
            extra.to_string(),
        ];
        objects.extend(std::iter::repeat_n(body, 200));
        objects.push(format!("({pad})"));
        file(&objects)
    };
    assert!(refused(&streams("", "0")));
    assert!(refused(&streams("/Length 9 0 R", "0")));
    // 直接の長さが全部ずれている本は、lopdf が区切りから立て直すので断らない。
    assert!(!refused(&streams("/Length 999999999", "0")));
    // 長さを参照で書くだけの本は断らない。
    assert!(!refused(&streams("/Length 3 0 R", "2")));
    assert!(!refused(&streams("/Length 2", "0")));
}

/// 別の PDF を圧縮せずに中に入れた本は断らない。
#[test]
fn a_file_holding_another_pdf_is_not_refused() {
    let inner = object_streams("/N 1/First 4", 1 << 20, 4);
    let bytes = hidden(&inner);
    assert!(!refused(&bytes));
}

/// 空のパスワードで開く暗号化の本の束は、解読して数える。
#[test]
fn encrypted_object_streams_are_counted() {
    use crate::pdf::tests::encrypted_with;
    let small = b"9 0 [1 2 3]".to_vec();
    let many = format!("9 0 [{}]", "[] ".repeat(600_000)).into_bytes();
    for password in ["", "sesame"] {
        let given = Some(password);
        let bytes = encrypted_with(password.as_bytes(), &vec![small.clone(); 40]);
        check(&bytes, given).unwrap();
        let bytes = encrypted_with(password.as_bytes(), std::slice::from_ref(&many));
        let error = check(&bytes, given).unwrap_err();
        assert_eq!(error.kind(), crate::ErrorKind::LimitExceeded);
    }
    // 鍵が作れなければ lopdf も解かないので、数えない。
    let bytes = encrypted_with(b"sesame", std::slice::from_ref(&many));
    check(&bytes, None).unwrap();
    check(&bytes, Some("wrong")).unwrap();
    // 線形化した本と追記で保存した本は、後書きが複数あっても開く。
    let base = encrypted_with(b"", &vec![small.clone(); 40]);
    let linearized = with_trailer(&base, "/Size 1", false);
    check(&linearized, None).unwrap();
    crate::open_bytes(&linearized, crate::Format::Pdf).unwrap();
    let identifiers = "<000102030405060708090A0B0C0D0E0F> <FF>";
    let updated = with_trailer(
        &base,
        &format!("/Size 1/Root 1 0 R/Encrypt 4 0 R/ID [{identifiers}]"),
        true,
    );
    check(&updated, None).unwrap();
    crate::open_bytes(&updated, crate::Format::Pdf).unwrap();
    // `Root` があるのに `Encrypt` の無い後書きが混じれば、決まらない。
    assert!(refused(&with_trailer(&base, "/Size 1/Root 1 0 R", false)));
    // ID は値で比べる。16 進の大文字と小文字は同じ。
    let same = "<000102030405060708090a0b0c0d0e0f> <FF>";
    let updated = with_trailer(
        &base,
        &format!("/Size 1/Root 1 0 R/Encrypt 4 0 R/ID [{same}]"),
        true,
    );
    check(&updated, None).unwrap();
    // コメントや中身の中の字は後書きでない。
    let mut commented = base.clone();
    commented.extend_from_slice(b"% /Encrypt 99 0 R /ID [<00>]\n");
    check(&commented, None).unwrap();
}

/// 暗号化されたファイルは、物ごとに次の `endobj` までを写される。
#[test]
fn raw_copies_of_an_encrypted_file_are_limited() {
    let mut what = "9 0 obj ".repeat(1000).into_bytes();
    what.extend(" ".repeat(1 << 20).into_bytes());
    let plain = hidden(&what);
    assert!(!refused(&plain));
    let bytes = with_trailer(&plain, "/Size 1/Root 1 0 R/Encrypt 99 0 R", false);
    assert!(refused(&bytes));
}

/// 鍵が 1 つに決まらないファイルは、束が 1 つでもあれば開かない。束が無ければ通す。
#[test]
fn an_undetermined_key_refuses_object_streams() {
    use crate::pdf::tests::encrypted_with;
    let small = b"9 0 [1 2 3]".to_vec();
    let undetermined = |base: &[u8]| {
        let cases = [
            // `Root` があるのに `Encrypt` が無い。
            with_trailer(base, "/Size 1/Root 1 0 R", false),
            // 違う暗号の辞書を指す。
            with_trailer(base, "/Size 1/Root 1 0 R/Encrypt 99 0 R", false),
            // ID の 1 つ目が違う。
            with_trailer(
                base,
                "/Size 1/Root 1 0 R/Encrypt 4 0 R/ID [<01> <01>]",
                false,
            ),
            // 暗号の辞書の番号の物が 2 つある。
            [base, b"4 0 obj\n<<>>\nendobj\n"].concat(),
        ];
        cases.map(|bytes| check(&bytes, None).map_err(|e| e.to_string()))
    };
    for result in undetermined(&encrypted_with(b"", std::slice::from_ref(&small))) {
        let error = result.unwrap_err();
        assert!(error.contains("not determined"), "{error}");
    }
    for result in undetermined(&encrypted_with(b"", &[])) {
        result.unwrap();
    }
}

/// 暗号化の無い本の後書きは、束の数え方を変えない。
#[test]
fn a_file_without_encryption_is_read_as_plain() {
    let bytes = object_streams("/N 1/First 4", 1 << 20, 4);
    let added = with_trailer(&bytes, "/Size 1/Root 1 0 R", false);
    assert!(!refused(&added));
}

/// ページの木が読めず lopdf が読み直すファイルでも、束は数える。
#[test]
fn a_file_that_is_read_again_is_counted() {
    use crate::pdf::tests::encrypted_with;
    let many = format!("9 0 [{}]", "[] ".repeat(600_000)).into_bytes();
    let mut bytes = encrypted_with(b"", std::slice::from_ref(&many));
    let at = bytes.windows(9).position(|w| w == b"/Kids [3 ").unwrap();
    bytes[at + 7] = b'9';
    assert!(refused(&bytes));
}

/// `password` で開く暗号化の本。中身が `content` の束を `count` 個持つ。
fn locked(revision: u8, password: &str, content: &[u8], count: u32) -> Vec<u8> {
    use lopdf::encryption::crypt_filters::{Aes128CryptFilter, Aes256CryptFilter, CryptFilter};
    use lopdf::{dictionary, EncryptionState, EncryptionVersion, Permissions};
    use std::collections::BTreeMap;
    use std::io::Write as _;
    let mut document = lopdf::Document::with_version("1.7");
    let id = Object::string_literal("0123456789abcdef");
    document.trailer.set("ID", vec![id.clone(), id]);
    let filter: std::sync::Arc<dyn CryptFilter> = if revision == 4 {
        std::sync::Arc::new(Aes128CryptFilter)
    } else {
        std::sync::Arc::new(Aes256CryptFilter)
    };
    let filters = BTreeMap::from([(b"StdCF".to_vec(), filter)]);
    // 作った本の持ち主の合言葉。何でもよい。
    let owner = "owner";
    let version = if revision == 4 {
        EncryptionVersion::V4 {
            document: &document,
            encrypt_metadata: true,
            crypt_filters: filters,
            stream_filter: b"StdCF".to_vec(),
            string_filter: b"StdCF".to_vec(),
            owner_password: owner,
            user_password: password,
            permissions: Permissions::all(),
        }
    } else {
        EncryptionVersion::V5 {
            encrypt_metadata: true,
            crypt_filters: filters,
            file_encryption_key: &[7; 32],
            stream_filter: b"StdCF".to_vec(),
            string_filter: b"StdCF".to_vec(),
            owner_password: owner,
            user_password: password,
            permissions: Permissions::all(),
        }
    };
    let state = EncryptionState::try_from(version).unwrap();
    let pages = document.add_object(dictionary! {
        "Type" => "Pages", "Kids" => Vec::<Object>::new(), "Count" => 0
    });
    let root = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    encoder.write_all(content).unwrap();
    let data = encoder.finish().unwrap();
    for _ in 0..count {
        let number = document.new_object_id();
        let mut object = Object::Stream(Stream::new(
            dictionary! { "N" => 1, "First" => 4, "Filter" => "FlateDecode" },
            data.clone(),
        ));
        lopdf::encryption::encrypt_object(&state, number, &mut object).unwrap();
        document.objects.insert(number, object);
    }
    let encrypt = document.add_object(state.encode().unwrap());
    document.trailer.set("Root", root);
    document.trailer.set("Encrypt", encrypt);
    let mut bytes = Vec::new();
    document.save_to(&mut bytes).unwrap();
    bytes
}

/// 鍵は、版に合わせて直したパスワードから作る。
#[test]
fn a_password_is_prepared_like_lopdf_does() {
    let small = b"9 0 [1 2 3]";
    let many = format!("9 0 [{}]", "[] ".repeat(600_000)).into_bytes();
    for (revision, password) in [(4, "p\u{e4}ssw\u{f6}rd"), (6, "\u{ff50}\u{ff41}ss")] {
        let given = Some(password);
        check(&locked(revision, password, small, 40), given).unwrap();
        let error = check(&locked(revision, password, &many, 1), given).unwrap_err();
        assert_eq!(error.kind(), crate::ErrorKind::LimitExceeded, "R{revision}");
    }
    // R6 は鍵に ID を使わない。
    let base = locked(6, "", small, 9);
    let text = String::from_utf8_lossy(&base);
    let number = text.split("/Encrypt ").nth(1).unwrap();
    let number: u32 = number.split_whitespace().next().unwrap().parse().unwrap();
    let trailer = format!("/Size 1/Root 2 0 R/Encrypt {number} 0 R/ID [<01> <01>]");
    check(&with_trailer(&base, &trailer, false), None).unwrap();
}

/// `base` の後ろに、表と `trailer` を足す。`latest` なら足した表から、そうでなければ元の表
/// から読み始める形にする。
fn with_trailer(base: &[u8], trailer: &str, latest: bool) -> Vec<u8> {
    let text = String::from_utf8_lossy(base);
    let original: usize = text
        .rsplit("startxref")
        .next()
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let mut bytes = base.to_vec();
    let added = bytes.len();
    let previous = if latest {
        format!("/Prev {original}")
    } else {
        String::new()
    };
    let start = if latest { added } else { original };
    bytes.extend(
        format!("xref\n0 1\n0000000000 65535 f \ntrailer\n<<{trailer}{previous}>>\nstartxref\n{start}\n%%EOF\n")
            .into_bytes(),
    );
    bytes
}

/// lopdf は相互参照ストリームの項目を、展開した長さの 3 分の 1 までしか受け付けない。
#[test]
fn lopdf_bounds_the_entries_of_a_cross_reference_stream() {
    let mut bytes = b"%PDF-1.7\n".to_vec();
    let at = bytes.len();
    bytes.extend_from_slice(
        b"1 0 obj\n<</Type/XRef/Size 30/W[1 0 0]/Root 2 0 R/Length 30>>\nstream\n",
    );
    bytes.extend_from_slice(&[0; 30]);
    bytes.extend(format!("\nendstream\nendobj\nstartxref\n{at}\n%%EOF\n").into_bytes());
    assert!(lopdf::Document::load_mem(&bytes).is_err());
}

/// 1 つ目のフィルターが別の束は、候補を順に試して数える。壊れた圧縮は 1 回でやめる。
#[test]
fn candidates_end_where_the_compression_tells() {
    let stream = |filter: &str, data: &str, ends: usize| {
        let body = format!("{data}{}", "\nendstream".repeat(ends));
        book(format!(
            "<</N 1/First 4/Filter/{filter}/Length 9 0 R>>\nstream\n{body}"
        ))
    };
    assert!(refused(&stream("ASCIIHexDecode", "41", MAX_TRIES + 1)));
    assert!(!refused(&stream("ASCIIHexDecode", "41", 2)));
    // 頭は zlib で、最初の塊が壊れている。
    let broken = "x\u{1}\u{7}broken";
    assert!(!refused(&stream("FlateDecode", broken, MAX_TRIES + 1)));
}

/// 101 段目より深い中身も、字句は数える。
#[test]
fn values_below_the_deepest_level_are_counted() {
    let inner = "[] ".repeat(600_000);
    let bytes = book(format!("{}{inner}{}", "[".repeat(101), "]".repeat(101)));
    assert!(refused(&bytes));
}

/// 後書きを多く並べても、読む量の予算で止まる。
#[test]
fn reading_trailers_has_a_budget() {
    let mut trailers = Trailers {
        room: 1 << 16,
        ..Trailers::default()
    };
    let one = b"<</Root 1 0 R /Encrypt 4 0 R % \n".repeat(10_000);
    for at in 0..1000 {
        trailers.add(&one[at * 33..]);
    }
    assert!(trailers.over);
}

/// 長さの番号の定義が複数あれば、`endstream` が続く長さのうち一番長い物で数える。
#[test]
fn a_length_defined_twice_is_not_counted_to_the_end() {
    let pad = " ".repeat(1 << 20);
    let mut objects = vec![
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        "<</Type/Pages/Kids[]/Count 0>>".to_string(),
        "2".to_string(),
    ];
    let body = "<</Length 3 0 R>>\nstream\nab\nendstream".to_string();
    objects.extend(std::iter::repeat_n(body, 200));
    objects.push(format!("({pad})"));
    let mut bytes = file(&objects);
    bytes.extend_from_slice(b"3 0 obj\n99\nendobj\n");
    assert!(!refused(&bytes));
    // 番号の後ろの桁が同じ整数の物がいくつあっても、本当の定義を見失わない。
    for number in 1..=20 {
        bytes.extend(format!("{number}3 0 obj\n{}\nendobj\n", 100 + number).into_bytes());
    }
    assert!(!refused(&bytes));
}

/// `base` の相互参照表に、番号 `number` が `offset` を指す項目を足す。
fn pointing(base: &[u8], number: u32, offset: usize, trailer: &str) -> Vec<u8> {
    // 中に物を挟んだ土台は `startxref` がずれるので、表の位置は本文から探す。
    let original = base.windows(6).rposition(|w| w == b"\nxref\n").unwrap() + 1;
    let mut bytes = base.to_vec();
    let added = bytes.len();
    bytes.extend(
        format!(
            "xref\n{number} 1\n{offset:010} 00000 n \ntrailer\n<</Size 200/Root 1 0 R{trailer}\
             /Prev {original}>>\nstartxref\n{added}\n%%EOF\n"
        )
        .into_bytes(),
    );
    bytes
}

fn position(bytes: &[u8], word: &str) -> usize {
    bytes
        .windows(word.len())
        .position(|w| w == word.as_bytes())
        .unwrap()
}

/// 番号が `u32` に入らない頭も、lopdf は後ろの桁から読めるので数える。
#[test]
fn a_head_with_a_long_number_is_counted() {
    let held = |values: &str| {
        let bytes = hidden(format!("99999999999 0 obj {values}\nendobj").as_bytes());
        let at = position(&bytes, "99999999999 0 obj") + 10;
        pointing(&bytes, 9, at, "")
    };
    let document = lopdf::Document::load_mem(&held("[1 2 3]")).unwrap();
    assert_eq!(
        document
            .get_object((9, 0))
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert!(refused(&held(&format!("[{}]", "[] ".repeat(600_000)))));
}

/// R2 から R4 の束は、番号として読みうる値の鍵の全部で数える。
#[test]
fn an_object_stream_is_decrypted_with_every_number_it_can_be_read_by() {
    use crate::pdf::tests::encrypted_with;
    // 8 番の束の頭を、同じ長さの `108` にする。
    let renumbered = |content: &[u8]| {
        let mut bytes = encrypted_with(b"", std::slice::from_ref(&content.to_vec()));
        let at = position(&bytes, "8 0 obj\n<< ");
        bytes[at..at + 11].copy_from_slice(b"108 0 obj<<");
        pointing(
            &bytes,
            8,
            at + 2,
            "/Encrypt 4 0 R/ID [<000102030405060708090A0B0C0D0E0F> <00>]",
        )
    };
    let document = lopdf::Document::load_mem(&renumbered(b"9 0 [1 2 3]")).unwrap();
    let stream = document.get_object((8, 0)).unwrap().as_stream().unwrap();
    assert_eq!(stream.decompressed_content().unwrap(), b"9 0 [1 2 3]");
    let many = format!("9 0 [{}]", "[] ".repeat(600_000));
    assert!(refused(&renumbered(many.as_bytes())));
}

/// 後ろの桁が暗号の辞書の番号になる頭がもう 1 つあれば、鍵は決まらない。
#[test]
fn a_second_head_that_reads_as_the_encryption_dictionary_is_undetermined() {
    use crate::pdf::tests::encrypted_with;
    let mut bytes = encrypted_with(b"", &[b"9 0 [1 2 3]".to_vec()]);
    let at = position(&bytes, "4 0 obj\n");
    let end = at + position(&bytes[at..], "endobj") + 6;
    let copy = [b"1".as_slice(), &bytes[at..end], b"\n"].concat();
    let added = bytes.len();
    bytes.extend(copy);
    let bytes = pointing(
        &bytes,
        4,
        added + 1,
        "/Encrypt 4 0 R/ID [<000102030405060708090A0B0C0D0E0F> <00>]",
    );
    lopdf::Document::load_mem(&bytes).unwrap();
    let error = check(&bytes, None).unwrap_err().to_string();
    assert!(error.contains("not determined"), "{error}");
}

/// 長さの番号を後ろの桁で読める定義も、写しの長さの候補にする。
#[test]
fn a_length_under_a_longer_number_is_a_candidate() {
    let mut bytes = file(&[
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        "<</Type/Pages/Kids[]/Count 0>>".to_string(),
        "2".to_string(),
        "<</Length 3 0 R>>\nstream\nab\nendstream".to_string(),
        "(padding padding)\nendstream".to_string(),
    ]);
    let start = position(&bytes, "stream\nab") + 7;
    let long = start + position(&bytes[start..], "padding)\n") + 9 - start;
    let added = bytes.len();
    bytes.extend(format!("13 0 obj\n{long}\nendobj\n").into_bytes());
    let bytes = pointing(&bytes, 3, added + 1, "");
    let document = lopdf::Document::load_mem(&bytes).unwrap();
    assert_eq!(
        document
            .get_object((4, 0))
            .unwrap()
            .as_stream()
            .unwrap()
            .content
            .len(),
        long
    );
    let mut scan = Scan::new(bytes.len(), MAX_PARSED);
    scan.run(&bytes, false).unwrap();
    scan.lengths_elsewhere(&bytes).unwrap();
    assert_eq!(scan.copied, long);
}

/// lopdf が読めない後書きの値と、暗号の辞書に見えるだけの物では、決まらないにしない。
#[test]
fn what_lopdf_cannot_use_does_not_leave_the_key_undetermined() {
    use crate::pdf::tests::encrypted_with;
    let small = b"9 0 [1 2 3]".to_vec();
    let base = encrypted_with(b"", std::slice::from_ref(&small));
    // 値が読めない `Encrypt` の後書き。
    let broken = with_trailer(&base, "/Size 1/Root 1 0 R/Encrypt ]", false);
    check(&broken, None).unwrap();
    // 番号の後ろの桁が暗号の辞書に合う物。構文の壊れた辞書と、大きいが別のフィルタの辞書。
    let large = format!("<</Filter/FlateDecode/X ({})>>", "x".repeat(1 << 20));
    for dictionary in ["<</Filter/Standard/O ]>>", &large] {
        let added = format!("14 0 obj\n{dictionary}\nendobj\n").into_bytes();
        check(&[base.as_slice(), &added].concat(), None).expect(&dictionary[..20]);
    }
    // R6 は ID を使わないので、ID の読めない後書きがあっても鍵は決まる。
    let base = locked(6, "", &small, 9);
    let text = String::from_utf8_lossy(&base);
    let number = text.split("/Encrypt ").nth(1).unwrap();
    let number: u32 = number.split_whitespace().next().unwrap().parse().unwrap();
    let trailer = format!("/Size 1/Root 2 0 R/Encrypt {number} 0 R/ID []");
    check(&with_trailer(&base, &trailer, false), None).unwrap();
}

/// 後書きの鍵を拾う字句の走査が決める辞書の終わりは、値の解析の終わりと同じ。
#[test]
fn the_keys_of_a_trailer_end_where_its_value_ends() {
    use crate::pdf_parse::{self, Budget};

    let parse = |bytes: &[u8]| {
        let mut budget = Budget {
            held: usize::MAX,
            scanned: usize::MAX,
            unchecked: 0,
        };
        pdf_parse::direct(bytes, &mut budget)
    };
    let mut read = 0;
    let mut check = |text: &[u8]| {
        let Ok(value @ Object::Dictionary(_)) = parse(text) else {
            return;
        };
        let shown = String::from_utf8_lossy(text).into_owned();
        let length = trailer_keys(text).expect(&shown).length;
        assert_eq!(parse(&text[..length]), Ok(value), "{shown:?}");
        assert!(parse(&text[..length - 1]).is_err(), "{shown:?}");
        read += 1;
    };
    let deep = |levels: usize| format!("{}{}", "<</a ".repeat(levels), "1>>".repeat(levels));
    for text in [
        "<</E (a\\)>>) /F 1>>tail",
        "<</E <3E3E> /F 1>>>>",
        "<</E 1 %>>\r /F 2>>>>",
        "<</#3E#3E 1/E>>",
        "<</E[<<>>]>>",
        &deep(98),
        &deep(99),
        &deep(100),
    ] {
        check(text.as_bytes());
    }
    const TOKENS: [&str; 30] = [
        "[", "]", "<<", ">>", "/a", "/#3E", "/", "1", "0", "R", "-", ".", "null", "true", "(", ")",
        "\\", "<", ">", "4f", " ", "\n", "\r", "%c", "x", "(>>)", "<3E>", "%>>\r", "<</k 1>>",
        "12 0 R",
    ];
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut next = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    for _ in 0..200_000 {
        let inside: String = (0..next(10)).map(|_| TOKENS[next(TOKENS.len())]).collect();
        let text = match next(3) {
            0 => format!("<</v {inside}>>>>"),
            1 => format!("<<{inside}>> >>"),
            _ => format!("<<{inside}"),
        };
        check(text.as_bytes());
    }
    assert!(read > 5000, "only {read} were dictionaries");
}

/// まとめて比べる区切りのどこに語があっても、順に見つける。
#[test]
fn a_word_is_found_wherever_it_lies() {
    for word in [&b"obj"[..], b"endobj", b"trailer"] {
        for at in 0..200 {
            let mut bytes = vec![b'b'; at];
            bytes.extend_from_slice(word);
            bytes.extend([b'j'; 100]);
            assert_eq!(find(&bytes, 0, word), Some(at), "{at}");
            assert_eq!(find(&bytes, at, word), Some(at), "{at}");
            assert_eq!(find(&bytes, at + 1, word), None, "{at}");
            assert_eq!(find(&bytes[..at + word.len() - 1], 0, word), None, "{at}");
        }
    }
}
