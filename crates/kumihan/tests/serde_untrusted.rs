//! 読み戻す型に、壊れた入力と深い入れ子を読ませる。誤りになるか読めるかのどちらかで、
//! panic もスタックの使い切りも起きないことを確かめる。
#![cfg(feature = "serde")]

use hayate_kumihan::book::{Cover, Metadata, TocEntry};
use hayate_kumihan::{
    BookBuilder, BookInfo, BookPosition, BookRange, ChapterRange, Highlight, LayoutSettings,
    SearchOptions, TextRange,
};

/// 読み戻す型の全部に `input` を読ませる。結果は問わない。
fn read_everything(input: &[u8]) {
    let _ = serde_json::from_slice::<LayoutSettings>(input);
    let _ = serde_json::from_slice::<BookPosition>(input);
    let _ = serde_json::from_slice::<TextRange>(input);
    let _ = serde_json::from_slice::<ChapterRange>(input);
    let _ = serde_json::from_slice::<BookRange>(input);
    let _ = serde_json::from_slice::<Highlight>(input);
    let _ = serde_json::from_slice::<SearchOptions>(input);
    let _ = serde_json::from_slice::<BookInfo>(input);
    let _ = serde_json::from_slice::<Cover>(input);
    let _ = serde_json::from_slice::<TocEntry>(input);
    let _ = serde_json::from_slice::<Metadata>(input);
}

/// 決まった列を返す乱数。
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit as u64) as usize
    }
}

fn seeds() -> Vec<String> {
    let directory = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/serde-golden/0.2.0");
    [
        "layout-settings-default",
        "layout-settings-every-field",
        "text-range",
        "chapter-range",
        "book-range",
        "highlight",
        "search-options-every-field",
        "book-info",
        "cover",
        "toc-entry",
    ]
    .iter()
    .map(|name| std::fs::read_to_string(format!("{directory}/{name}.json")).expect(name))
    .collect()
}

#[test]
fn broken_and_random_input_is_read_without_panicking() {
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    let pieces: &[u8] = b"{}[]\",:0123456789-.eE+\\ntruefalsnu \x00\xff\xc3";
    for _ in 0..4_000 {
        let length = random.below(64);
        let input: Vec<u8> = (0..length)
            .map(|_| pieces[random.below(pieces.len())])
            .collect();
        read_everything(&input);
    }
    for seed in seeds() {
        let seed = seed.as_bytes();
        for end in 0..seed.len() {
            read_everything(&seed[..end]);
        }
        for _ in 0..400 {
            let mut changed = seed.to_vec();
            for _ in 0..1 + random.below(3) {
                let at = random.below(changed.len());
                changed[at] = pieces[random.below(pieces.len())];
            }
            read_everything(&changed);
        }
    }
    for number in [
        "18446744073709551615",
        "18446744073709551616",
        "1e999",
        "-1",
    ] {
        read_everything(format!(r#"{{"chapter":{number},"start":{number},"end":0}}"#).as_bytes());
        read_everything(
            format!(r#"{{"chapter_index":{number},"char_offset":{number}}}"#).as_bytes(),
        );
    }
}

#[test]
fn deeply_nested_input_is_read_without_using_up_the_stack() {
    const DEPTH: usize = 1 << 18;
    let arrays = "[".repeat(DEPTH) + &"]".repeat(DEPTH);
    let objects = "{\"a\":".repeat(DEPTH) + "0" + &"}".repeat(DEPTH);
    for nested in [&arrays, &objects] {
        read_everything(nested.as_bytes());
        read_everything(&nested.as_bytes()[..DEPTH]);
        // 知らない欄の中と、知らない種類の警告の中は、読み飛ばす。
        for name in [
            "a",
            "user_css",
            "title",
            "warnings",
            "kind",
            "limit-reached",
        ] {
            read_everything(format!("{{\"{name}\":{nested}}}").as_bytes());
        }
        let mut info: serde_json::Value = serde_json::from_str(
            seeds()
                .iter()
                .find(|seed| seed.contains("\"all_warnings\""))
                .unwrap(),
        )
        .unwrap();
        info["warnings"] = serde_json::json!([{ "kind": { "later": "HERE" }, "href": null }]);
        let text = info.to_string().replace("\"HERE\"", nested);
        let read: BookInfo = serde_json::from_str(&text).unwrap();
        assert!(read.warnings().is_empty());
    }
}

/// 読み上げの木の書き出しは子を順にたどるので、深い本でもスタックが足りることを見る。
#[test]
fn the_accessibility_tree_of_a_deep_book_is_written() {
    let depth = 5_000;
    let html = format!(
        "<html><body>{}<p>a</p>{}</body></html>",
        "<div><em>".repeat(depth),
        "</em></div>".repeat(depth)
    );
    let book = BookBuilder::new()
        .chapter_html("c.xhtml", html)
        .build()
        .unwrap();
    let tree = book.chapter(0).unwrap().accessibility_tree().unwrap();
    assert!(serde_json::to_string(&tree.root())
        .unwrap()
        .contains("\"a\""));
}
