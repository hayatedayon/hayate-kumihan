//! Hayate Reader・Hayate Library と共有する計算の見本 (`tests/vectors/`) を使うテストの道具。

use serde_json::Value;

/// 見本 (`tests/vectors/<name>.json`) を JSON の値で読む
pub fn vectors(name: &str) -> Value {
    let path = format!("{}/tests/vectors/{name}.json", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("{path}: {err}"));
    serde_json::from_str(&text).unwrap_or_else(|err| panic!("{path}: {err}"))
}

/// 見本の中の配列
pub fn array<'a>(value: &'a Value, what: &str) -> &'a Vec<Value> {
    value
        .as_array()
        .unwrap_or_else(|| panic!("{what} が配列ではありません"))
}

/// 見本の中の文字列
pub fn string<'a>(value: &'a Value, what: &str) -> &'a str {
    value
        .as_str()
        .unwrap_or_else(|| panic!("{what} が文字列ではありません"))
}

/// 見本の中の数
pub fn number(value: &Value, what: &str) -> u64 {
    value
        .as_u64()
        .unwrap_or_else(|| panic!("{what} が 0 以上の整数ではありません"))
}

/// 16 進の文字列をバイト列にする
pub fn from_hex(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).expect("16 進ではありません"))
        .collect()
}

/// `zip-kind.json` の 1 つの項目を、zip に入れる (名前, 中身) の並びにする。`count` のある
/// 項目は名前の `{i}` を 1 から数にして並べる (中身は 1 バイト)。`parts` のある項目は
/// `.txt` で、`parts` をつなげて `encoding` (`utf-8`・`utf-8-bom`・`shift_jis`) で符号化する
pub fn zip_entries(case: &Value) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for entry in array(&case["entries"], "entries") {
        let name = string(&entry["name"], "name");
        if let Some(count) = entry["count"].as_u64() {
            for i in 1..=count {
                out.push((name.replace("{i}", &i.to_string()), b"x".to_vec()));
            }
        } else if let Some(parts) = entry["parts"].as_array() {
            let mut text = String::new();
            for part in parts {
                match part.as_str() {
                    Some(part) => text.push_str(part),
                    None => text.push_str(&string(&part["repeat"], "repeat").repeat(number(
                        &part["times"],
                        "times",
                    )
                        as usize)),
                }
            }
            let bytes = match entry["encoding"].as_str().unwrap_or("utf-8") {
                "utf-8" => text.into_bytes(),
                "utf-8-bom" => [b"\xef\xbb\xbf".as_slice(), text.as_bytes()].concat(),
                "shift_jis" => encoding_rs::SHIFT_JIS.encode(&text).0.into_owned(),
                other => panic!("zip-kind.json: 知らない符号化 {other}"),
            };
            out.push((name.to_string(), bytes));
        } else {
            out.push((name.to_string(), b"x".to_vec()));
        }
    }
    out
}
