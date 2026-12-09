//! Hayate Reader の青空文庫の変換が書き出した結果（`tests/aozora-reader/`）の読み込み。
//!
//! ここでは見本の形だけを確かめる。変換の結果との比較は、変換を置き換えるコミットで足す。

use serde_json::Value;
use std::collections::HashSet;
use std::path::PathBuf;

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
