//! Hayate Reader の青空文庫の変換が書き出した結果（`tests/aozora-reader/`）の読み込み。
//!
//! 見本のどれも、このライブラリの変換の結果が Hayate Reader の変換の出力と 1 バイトずつ同じになること。
#![cfg(feature = "aozora")]

use hayate_kumihan::{
    open, Book, DisplayItem, Engine, LayoutSettings, LayoutWarningKind, WritingMode,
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

/// 青空文庫のテキストを、`sample.txt` として開く（題名が無いときの名前が、ファイルの名前から付く）
fn open_text(text: &str) -> Book {
    // テストは並列に動くので、開くたびに別のフォルダを使う。
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("kumihan-aozora-reader-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("sample.txt");
    std::fs::write(&path, text).unwrap();
    let book = open(&path).unwrap();
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_dir(&dir);
    book
}

/// 見本の入力を、このライブラリで開く
fn open_case(case: &Value) -> Book {
    if let Some(file) = case["file"].as_str() {
        let path = directory().join("samples").join(file);
        // The extension (`.zip` or `.txt`) picks the way it is opened.
        open(&path).unwrap()
    } else if let Some(lines) = case["lines"].as_array() {
        let mut text = HEADER.to_string();
        for line in lines {
            text.push_str(line.as_str().unwrap());
            text.push('\n');
        }
        text.push_str("\n底本：テスト\n");
        open_text(&text)
    } else {
        open_text(case["text"].as_str().unwrap())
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
            book.title(),
            expected["title"].as_str().unwrap(),
            "{name}: title"
        );
        assert_eq!(
            book.metadata().creators.first().map_or("", String::as_str),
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
            .metadata()
            .creator_details
            .iter()
            .map(|c| (c.name.as_str(), c.role.as_deref().unwrap_or("")))
            .collect();
        assert_eq!(actual, authors, "{name}: authors");
        assert_eq!(
            book.metadata().identifier.as_deref().unwrap_or(""),
            expected["identifier"].as_str().unwrap(),
            "{name}: identifier"
        );
        assert_eq!(
            book.metadata().language.as_deref(),
            expected["language"].as_str()
        );
        assert_eq!(expected["direction"], "rtl");
        assert_eq!(expected["writing_mode"], "vertical-rl");
        assert_eq!(book.writing_mode(), WritingMode::Vertical, "{name}");
        assert_eq!(
            book.page_progression(),
            hayate_kumihan::book::PageProgressionDirection::Rtl,
            "{name}"
        );

        // 章 (バイト単位)
        let bodies = strings(&expected["chapters"]);
        assert_eq!(book.chapters().len(), bodies.len(), "{name}: chapter count");
        let spine = expected["spine"].as_array().unwrap();
        for (index, body) in bodies.iter().enumerate() {
            let chapter = book.chapter(index).unwrap();
            let full = format!("{head}{body}{tail}");
            assert!(
                *chapter.xhtml().unwrap() == *full,
                "{name}: chapter {index} differs"
            );
            assert_eq!(chapter.idref(), spine[index][0].as_str(), "{name}");
            assert_eq!(chapter.href(), spine[index][1].as_str().unwrap(), "{name}");
            assert_eq!(
                chapter.linear(),
                spine[index][2].as_bool().unwrap(),
                "{name}"
            );
            assert_eq!(chapter.spine_index(), index, "{name}");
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
            .toc()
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
            let laid = engine
                .session(book.clone())
                .unwrap()
                .layout(&settings)
                .unwrap();
            // 見本にはテスト用の字体に無い字があるので、和文の字体が無い機械では、
            // その字がどの字体にも無いという知らせだけは出る。
            assert!(
                laid.warnings
                    .iter()
                    .all(|w| w.kind == LayoutWarningKind::GlyphsMissing),
                "{name}: {mode:?}: {:?}",
                laid.warnings
            );
            let pages = laid.pages;
            assert!(
                !pages.is_empty() && pages.len() <= MAX_PAGES,
                "{name}: {mode:?}"
            );
            let items: usize = pages.iter().map(|page| page.items().len()).sum();
            // 注記が指した画像は、本の中の画像として見つかり、組まれる
            if book.image_hrefs().next().is_some() {
                let images = pages
                    .iter()
                    .flat_map(|page| page.items())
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
