//! Hayate Reader の青空文庫の変換が書き出した結果（`tests/aozora-reader/`）の読み込み。
//!
//! 見本のどれも、このライブラリの変換の結果が Hayate Reader の変換の出力と 1 バイトずつ同じで、
//! 文字位置の数え方も同じになること。Hayate Reader が保存した読書位置としおりは、Reader の変換が作る
//! HTML の文字の数え方で決まるので、変換が少しでも違うと、保存した位置が別の場所を指す。

use hayate_kumihan::formats::{open_aozora, open_zip_book, parse_aozora_text};
use hayate_kumihan::{
    reader_text_of_xhtml, Book, DisplayItem, Engine, LayoutSettings, TextPositionMap, Utf16Offset,
    WritingMode,
};
use serde_json::Value;
use std::collections::HashSet;
use std::io::Read;
use std::path::PathBuf;

/// `lines` の見本を包む、決めた見出しと凡例
const HEADER: &str = "見本\n試験著者\n\n-------------------------------------------------------\n【テキスト中に現れる記号について】\n-------------------------------------------------------\n\n";

fn directory() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/aozora-reader")
}

fn corpus() -> Value {
    let text = std::fs::read_to_string(directory().join("reader-output.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

#[test]
fn the_recorded_output_is_well_formed() {
    let corpus = corpus();
    assert!(corpus["wrapper"]["head"]
        .as_str()
        .unwrap()
        .ends_with("<body>\n"));
    assert_eq!(corpus["wrapper"]["tail"], "</body>\n</html>");
    let cases = corpus["cases"].as_array().unwrap();
    assert!(cases.len() >= 250, "{} cases", cases.len());
    let mut names = HashSet::new();
    for case in cases {
        let name = case["name"].as_str().unwrap();
        assert!(names.insert(name), "{name}: duplicated");
        let inputs = ["file", "lines", "text"]
            .iter()
            .filter(|key| !case[**key].is_null())
            .count();
        assert_eq!(inputs, 1, "{name}: needs exactly one input");
        if let Some(file) = case["file"].as_str() {
            assert!(directory().join("samples").join(file).is_file(), "{name}");
        }
        let output = &case["output"];
        let chapters = output["chapters"].as_array().unwrap();
        assert!(!chapters.is_empty(), "{name}");
        assert_eq!(output["spine"].as_array().unwrap().len(), chapters.len());
        let readable = output["readable"].as_array().unwrap();
        assert_eq!(readable.len(), chapters.len(), "{name}");
        for chapter in readable {
            let text = chapter["text"].as_str().unwrap();
            assert_eq!(
                text.encode_utf16().count() as u64,
                chapter["utf16"].as_u64().unwrap(),
                "{name}"
            );
        }
    }
}

/// 見本の入力を、このライブラリで開く
fn open_case(case: &Value) -> Book {
    if let Some(file) = case["file"].as_str() {
        let path = directory().join("samples").join(file);
        if file.ends_with(".zip") {
            open_zip_book(&path).unwrap()
        } else {
            open_aozora(&path).unwrap()
        }
    } else if let Some(lines) = case["lines"].as_array() {
        let mut text = HEADER.to_string();
        for line in lines {
            text.push_str(line.as_str().unwrap());
            text.push('\n');
        }
        text.push_str("\n底本：テスト\n");
        parse_aozora_text(&text, Some("sample"))
    } else {
        parse_aozora_text(case["text"].as_str().unwrap(), Some("sample"))
    }
}

fn strings(value: &Value) -> Vec<&str> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item.as_str().unwrap())
        .collect()
}

#[test]
fn every_sample_converts_to_what_hayate_reader_wrote() {
    let corpus = corpus();
    let head = corpus["wrapper"]["head"].as_str().unwrap();
    let tail = corpus["wrapper"]["tail"].as_str().unwrap();
    for case in corpus["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let expected = &case["output"];
        let book = open_case(case);

        // 書誌
        assert_eq!(
            book.title,
            expected["title"].as_str().unwrap(),
            "{name}: title"
        );
        assert_eq!(
            book.metadata.creators.first().map_or("", String::as_str),
            expected["author"].as_str().unwrap(),
            "{name}: author"
        );
        let authors: Vec<(&str, &str)> = expected["authors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| (a["name"].as_str().unwrap(), a["role"].as_str().unwrap()))
            .collect();
        let actual: Vec<(&str, &str)> = book
            .metadata
            .creator_details
            .iter()
            .map(|c| (c.name.as_str(), c.role.as_deref().unwrap_or("")))
            .collect();
        assert_eq!(actual, authors, "{name}: authors");
        assert_eq!(
            book.metadata.identifier.as_deref().unwrap_or(""),
            expected["identifier"].as_str().unwrap(),
            "{name}: identifier"
        );
        assert_eq!(
            book.metadata.language.as_deref(),
            expected["language"].as_str()
        );
        assert_eq!(expected["direction"], "rtl");
        assert_eq!(expected["writing_mode"], "vertical-rl");
        assert!(book.vertical, "{name}");
        assert_eq!(
            book.page_progression,
            hayate_kumihan::book::PageProgressionDirection::Rtl,
            "{name}"
        );

        // 章 (バイト単位)
        let bodies = strings(&expected["chapters"]);
        assert_eq!(book.chapters.len(), bodies.len(), "{name}: chapter count");
        let spine = expected["spine"].as_array().unwrap();
        for (index, body) in bodies.iter().enumerate() {
            let chapter = &book.chapters[index];
            let full = format!("{head}{body}{tail}");
            assert!(chapter.xhtml == full, "{name}: chapter {index} differs");
            assert_eq!(chapter.idref.as_deref(), spine[index][0].as_str(), "{name}");
            assert_eq!(chapter.href, spine[index][1].as_str().unwrap(), "{name}");
            assert_eq!(chapter.linear, spine[index][2].as_bool().unwrap(), "{name}");
            assert_eq!(chapter.spine_index, index, "{name}");
        }

        // 目次
        let toc: Vec<(u64, &str, String)> = expected["toc"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                (
                    item[0].as_u64().unwrap(),
                    item[1].as_str().unwrap(),
                    item[2].as_str().unwrap().to_string(),
                )
            })
            .collect();
        let actual: Vec<(u64, &str, String)> = book
            .toc
            .iter()
            .map(|item| {
                (
                    item.level as u64,
                    item.label.as_str(),
                    format!("{}#{}", item.href, item.fragment.as_deref().unwrap()),
                )
            })
            .collect();
        assert_eq!(actual, toc, "{name}: toc");

        // 注記が指した画像 (項目の名前と、zip に入っていた中身)
        let mut entries: Vec<&str> = expected["images"]
            .as_array()
            .unwrap()
            .iter()
            .map(|pair| pair[1].as_str().unwrap())
            .collect();
        entries.sort_unstable();
        entries.dedup();
        let keys: Vec<&str> = book.image_hrefs().collect();
        assert_eq!(keys, entries, "{name}: images");
        if !entries.is_empty() {
            let path = directory()
                .join("samples")
                .join(case["file"].as_str().unwrap());
            let mut archive = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
            for entry in entries {
                let mut bytes = Vec::new();
                archive
                    .by_name(entry)
                    .unwrap()
                    .read_to_end(&mut bytes)
                    .unwrap();
                assert!(
                    book.image(entry).unwrap()[..] == bytes[..],
                    "{name}: {entry}"
                );
            }
        }

        // 文字位置: Hayate Reader の定義で数えた文字の列と同じで、核の位置と結べる
        for (index, readable) in expected["readable"].as_array().unwrap().iter().enumerate() {
            let text = readable["text"].as_str().unwrap();
            let chapter = &book.chapters[index];
            assert!(
                reader_text_of_xhtml(&chapter.xhtml) == text,
                "{name}: chapter {index}: readable text"
            );
            let map = TextPositionMap::new(chapter);
            assert_eq!(
                map.reader_text().encode_utf16().count() as u64,
                readable["utf16"]
            );
            // Hayate Reader の位置 (UTF-16) にある文字は、核の位置に直しても同じ文字になる
            // (章の本文の改行だけは、核が足した区切りと並べ直すので除く)
            let core: Vec<char> = map.core_text().chars().collect();
            let mut at = 0usize;
            for ch in text.chars() {
                if !ch.is_whitespace() {
                    assert_eq!(
                        core.get(map.reader_to_core(Utf16Offset(at)).get()),
                        Some(&ch),
                        "{name}: chapter {index}: offset {at}"
                    );
                }
                at += ch.len_utf16();
            }
        }
    }
}

/// 組版が、どの見本でも、縦書きでも横書きでも落ちず、表示項目の上限を超えないこと。
/// 見た目の比較はしない (Reader の画面を移す段階で行う)。
#[test]
fn every_sample_can_be_typeset_vertically_and_horizontally() {
    const MAX_DISPLAY_ITEMS: usize = 2_000_000;
    const MAX_PAGES: usize = 100_000;
    let mut engine = Engine::new();
    let font = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fonts/HayateTestSerif.ttf");
    let family = engine.load_user_font_file(font).unwrap().families.remove(0);
    let corpus = corpus();
    for case in corpus["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let book = open_case(case);
        for mode in [WritingMode::Vertical, WritingMode::Horizontal] {
            let mut settings = LayoutSettings::default();
            settings.font_family = family.clone();
            settings.writing_mode = Some(mode);
            let pages = engine.layout(&book, &settings).unwrap();
            assert!(
                engine.take_layout_warnings().is_empty(),
                "{name}: {mode:?}: layout error"
            );
            assert!(
                !pages.is_empty() && pages.len() <= MAX_PAGES,
                "{name}: {mode:?}"
            );
            let items: usize = pages.iter().map(|page| page.items.len()).sum();
            // 注記が指した画像は、本の中の画像として見つかり、組まれる
            if book.image_hrefs().next().is_some() {
                let images = pages
                    .iter()
                    .flat_map(|page| &page.items)
                    .filter(|item| matches!(item, DisplayItem::Image(_)))
                    .count();
                assert!(images > 0, "{name}: {mode:?}: no illustration was placed");
            }
            assert!(
                items <= MAX_DISPLAY_ITEMS,
                "{name}: {mode:?}: {items} items"
            );
            // 本文の文字があれば、何かが組まれる
            if case["output"]["readable"]
                .as_array()
                .unwrap()
                .iter()
                .any(|chapter| !chapter["text"].as_str().unwrap().trim().is_empty())
            {
                assert!(items > 0, "{name}: {mode:?}: nothing was typeset");
            }
        }
    }
}
