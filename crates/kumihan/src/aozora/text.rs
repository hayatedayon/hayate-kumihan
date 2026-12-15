//! The file itself: which encoding it is in, and which of its lines are the
//! work rather than the packaging around it.
//!
//! An Aozora Bunko download is one plain text file laid out like this:
//!
//! ```text
//! 吾輩は猫である          <- title, and the lines after it up to the first
//! 夏目漱石                   blank line: subtitle, author, translator
//!                            (at most 8 lines in all)
//!
//! -------------------------  <- the notation legend, between two rules
//! 【テキスト中に現れる記号について】
//! -------------------------
//!
//! 　吾輩は猫である。        <- the work
//!
//! 底本：「吾輩は猫である」  <- the colophon, which is not part of the work
//! ```
//!
//! Everything here treats a missing part as normal rather than as an error: a
//! file with no legend, no colophon, or no header at all is still read, and a
//! plain text file that was never meant to be Aozora notation simply has its
//! first line taken for a title.

use encoding_rs::{Encoding, SHIFT_JIS, UTF_8};

/// これより大きいものは断る。ファイル全体をメモリの中で符号化して変換し、青空文庫が
/// 公開するいちばん大きな作品でも数 MB。
const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;

/// 罫線は 55 個のハイフンで書くが、ダッシュだけでできていて、本文の行にしては長すぎるものは
/// 何でも受け付ける。
const MIN_RULE_LENGTH: usize = 10;

/// 見出しの行数の上限。これより長く空行が来ないとき (見出しではなく本文の書き出し) は、
/// 1 行目だけを題名とし、著者は無いものとする。Hayate Library (`scanner/aozora.rs`) と同じ。
const MAX_HEADER_LINES: usize = 8;

/// 翻訳者の行の終わり。著者の次の行がこれで終わるなら、その行は翻訳者で、著者はその前の行。
const TRANSLATOR_SUFFIX: char = '訳';

/// ファイルから読み出したもの。
pub struct Document {
    pub title: String,
    pub author: String,
    /// 表示用の著者の一覧。原著者と、あれば翻訳者 (Library の `authors` と同じ。見本 `aozora-header.json`)。
    /// `author` は、その先頭 (識別子に使うので、こちらの意味は変えない)
    pub authors: Vec<String>,
    /// 作品の行。見出し・凡例・底本を除き、前後に空行を残さない。
    pub lines: Vec<String>,
}

/// 青空文庫のテキストを丸ごと読む大きさの上限 (`.txt` 直接も zip の中も)
pub const MAX_TEXT_BYTES: u64 = MAX_FILE_BYTES;

/// zip の項目として読んだバイト列を青空文庫のテキストとして読む (符号化の判定と見出しの切り分けは
/// `.txt` を直接開くときと同じ)
pub fn document_of(bytes: &[u8]) -> Document {
    parse(&decode(bytes))
}

/// 見分けに使う先頭の大きさ。凡例は長い作品でも数 KB。Hayate Library の
/// `scanner/aozora.rs` の `HEAD_BYTES` と同じ
const HEAD_BYTES: usize = 16 * 1024;
/// 底本の記載を探す末尾の大きさ。Library の `TAIL_BYTES` と同じ
const TAIL_BYTES: usize = 8 * 1024;
const LEGEND: &str = "【テキスト中に現れる記号について】";

/// テキストが青空文庫の形式として読めるか。先頭の 16 KiB に凡例の見出しがあるか、先頭か
/// 末尾の 8 KiB (16 KiB より大きいときだけ。UTF-16 の 2 バイトの組の途中から読まない)
/// に行頭の「底本：」があること。Hayate Library が置いただけの `.txt` を本と見分ける規則
/// (`scanner/aozora.rs`) と同じで、`shared-format/vectors/zip-kind.json` が見本。
/// 判定に使うのは先頭と末尾の一部だけ
pub fn looks_like_aozora(bytes: &[u8]) -> bool {
    let (head, encoding) = decode_head(&bytes[..bytes.len().min(HEAD_BYTES)]);
    let tail = if bytes.len() > HEAD_BYTES {
        let start = bytes.len().saturating_sub(TAIL_BYTES).max(HEAD_BYTES) & !1;
        let end = (start + TAIL_BYTES).min(bytes.len());
        // 先頭の BOM はもう読んだ。末尾は途中なので、符号化は先頭で決めたものを使う
        encoding
            .decode_without_bom_handling(&bytes[start..end])
            .0
            .into_owned()
    } else {
        String::new()
    };
    head.contains(LEGEND) || has_colophon(&head) || has_colophon(&tail)
}

/// 先頭を文字にする。途中で切ったので、末尾の欠けた 1 文字は許す。UTF-8 として正しければ
/// UTF-8、そうでなければ UTF-16 の BOM があれば UTF-16、無ければ Shift_JIS (`decode` と同じ)。
/// 2 つめは、使った符号化
fn decode_head(bytes: &[u8]) -> (String, &'static Encoding) {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(text) => (text.to_string(), UTF_8),
        Err(err) if err.error_len().is_none() => {
            let valid = &bytes[..err.valid_up_to()];
            (String::from_utf8_lossy(valid).into_owned(), UTF_8)
        }
        Err(_) => {
            let (text, encoding, _) = SHIFT_JIS.decode(bytes);
            (text.into_owned(), encoding)
        }
    }
}

/// 行頭の「底本：」(字下げの全角空白は無視する)
fn has_colophon(text: &str) -> bool {
    split_lines(text).into_iter().any(|line| {
        let line = line.trim_start_matches(['\u{3000}', ' ']);
        line.starts_with("底本：") || line.starts_with("底本:")
    })
}

/// `\r\n`・`\r`・`\n` のどれでも行を分け、末尾の空白を除いたスライスを返す。
/// 文字列全体の写しを作らずに `parse` と `has_colophon` で共有する。
fn split_lines(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => {
                lines.push(text[start..i].trim_end());
                i += 1;
                start = i;
            }
            b'\r' => {
                lines.push(text[start..i].trim_end());
                i += 1;
                if bytes.get(i) == Some(&b'\n') {
                    i += 1;
                }
                start = i;
            }
            _ => i += 1,
        }
    }
    lines.push(text[start..].trim_end());
    lines
}

/// ファイルをデコードする。青空文庫は Shift_JIS (CP932。encoding_rs の
/// `SHIFT_JIS` はこれ) で公開するが、テキストエディタを通った写しはたいてい UTF-8 なので、
/// バイトが正しい UTF-8 かどうかで符号化を決める。Shift_JIS の日本語がたまたま正しい
/// UTF-8 になることはまず無い。
///
/// 規則は Hayate Reader・Hayate Library と同じ (`tests/vectors/aozora-header.json` が見本):
/// UTF-8 の BOM を除いて UTF-8 として正しければ UTF-8、そうでなければ BOM があれば
/// UTF-16、無ければ Shift_JIS。ただし BOM が無く UTF-8 でもない入力のうち、ISO-2022-JP の
/// エスケープを含むものと、EUC-JP のほうが明らかに自然に読めるものは、Shift_JIS では文字
/// 化けするだけなので、その符号化で読む (Hayate Reader の結果と食い違うのは、文字化けする
/// 入力だけ)。
pub(super) fn decode(bytes: &[u8]) -> String {
    let stripped = bytes.strip_prefix(b"\xef\xbb\xbf");
    let body = stripped.unwrap_or(bytes);
    match std::str::from_utf8(body) {
        Ok(text) => text.to_string(),
        Err(_)
            if stripped.is_none()
                && !bytes.starts_with(&[0xFF, 0xFE])
                && !bytes.starts_with(&[0xFE, 0xFF]) =>
        {
            detect_japanese(bytes)
        }
        Err(_) => SHIFT_JIS.decode(bytes).0.into_owned(),
    }
}

/// Decode Aozora text bytes: BOM first, then UTF-8 validity,
/// then ISO-2022-JP escape detection, else Shift_JIS. (A general
/// text decoder: the other plain-text formats use it too.)
pub fn decode_text_bytes(bytes: &[u8]) -> String {
    crate::book::guarded_default(|| {
        if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
            return String::from_utf8_lossy(rest).into_owned();
        }
        if bytes.starts_with(&[0xFF, 0xFE]) {
            return encoding_rs::UTF_16LE.decode(bytes).0.into_owned();
        }
        if bytes.starts_with(&[0xFE, 0xFF]) {
            return encoding_rs::UTF_16BE.decode(bytes).0.into_owned();
        }
        if let Ok(text) = std::str::from_utf8(bytes) {
            return text.to_string();
        }
        detect_japanese(bytes)
    })
}

/// UTF-8 でも UTF-16 でもないバイト列を、ISO-2022-JP のエスケープがあればそれで、
/// 無ければ Shift_JIS と EUC-JP のうち文字化けの少ないほうで読む。
fn detect_japanese(bytes: &[u8]) -> String {
    if bytes
        .windows(3)
        .any(|w| w == [0x1B, b'$', b'B'] || w == [0x1B, b'$', b'@'])
    {
        return encoding_rs::ISO_2022_JP.decode(bytes).0.into_owned();
    }
    // Shift_JIS and EUC-JP overlap in byte ranges; decode both
    // and keep the one with fewer replacement characters.
    // Ties go to Shift_JIS (the Aozora distribution format).
    let (sjis, _, _) = encoding_rs::SHIFT_JIS.decode(bytes);
    let (euc, _, _) = encoding_rs::EUC_JP.decode(bytes);
    // EUC-JP bytes often decode as error-free halfwidth kana
    // under Shift_JIS, so halfwidth kana count against a
    // candidate alongside replacement characters.
    let score = |text: &str| {
        text.chars()
            .map(|c| match c {
                '\u{fffd}' => 3,
                '\u{ff61}'..='\u{ff9f}' => 1,
                _ => 0,
            })
            .sum::<usize>()
    };
    if score(&euc) < score(&sjis) {
        euc.into_owned()
    } else {
        sjis.into_owned()
    }
}

fn is_rule(line: &str) -> bool {
    let mut count = 0;
    // 前後の空白は無視する (Library と同じ。字下げした罫線も罫線)
    for ch in line.trim().chars() {
        if !matches!(ch, '-' | '\u{2010}' | '\u{2015}' | '\u{ff0d}' | '\u{30fc}') {
            return false;
        }
        count += 1;
    }
    count >= MIN_RULE_LENGTH
}

fn is_blank(line: &str) -> bool {
    line.trim_matches(|c: char| c.is_whitespace() || c == '\u{3000}')
        .is_empty()
}

/// 見出しの行から題名と著者を読む。題名は 1 行目。著者は、副題や原題の後の最後に書く。
/// ただし、最後の行が「…訳」で、その前にも 2 行目以降の行があれば、最後の行は翻訳者で、
/// 著者はその前の行 (翻訳者を著者にして、原著者を落とさない)。
/// Library は著者と翻訳者の両方を著者に並べる (`authors`)。識別子に使う `author` は、
/// その先頭の 1 つのまま変えない。
/// 見出しが [`MAX_HEADER_LINES`] を超えるときは、見出しではないので著者は無い。
fn read_header(header: &[&str]) -> (String, Vec<String>) {
    let Some((title, rest)) = header.split_first() else {
        return (String::new(), Vec::new());
    };
    let authors: Vec<&str> = match rest {
        _ if header.len() > MAX_HEADER_LINES => Vec::new(),
        [] => Vec::new(),
        [.., author, translator] if translator.ends_with(TRANSLATOR_SUFFIX) => {
            vec![author, translator]
        }
        [.., author] => vec![author],
    };
    (
        title.to_string(),
        authors.into_iter().map(str::to_string).collect(),
    )
}

/// 包装をはがし、見出しから題名と著者を取り出す。
pub fn parse(text: &str) -> Document {
    let lines = split_lines(text);

    // ---- 見出し: 最初の空行か罫線の前までの行 ----
    let mut index = 0;
    let mut header: Vec<&str> = Vec::new();
    while index < lines.len() && !is_blank(lines[index]) && !is_rule(lines[index]) {
        header.push(lines[index].trim());
        index += 1;
    }
    let (title, authors) = read_header(&header);
    let author = authors.first().cloned().unwrap_or_default();

    // ---- 凡例。2 本の罫線の間 ----
    while index < lines.len() && is_blank(lines[index]) {
        index += 1;
    }
    if index < lines.len() && is_rule(lines[index]) {
        index += 1;
        while index < lines.len() && !is_rule(lines[index]) {
            index += 1;
        }
        // 閉じる罫線そのもの
        if index < lines.len() {
            index += 1;
        }
    }

    // ---- 作品。底本の前まで ----
    let mut end = index;
    while end < lines.len() {
        let trimmed = lines[end].trim_start_matches('\u{3000}');
        if trimmed.starts_with("底本：") || trimmed.starts_with("底本:") {
            break;
        }
        end += 1;
    }
    let mut body_slice = &lines[index..end];
    while body_slice.first().is_some_and(|line| is_blank(line)) {
        body_slice = &body_slice[1..];
    }
    while body_slice.last().is_some_and(|line| is_blank(line)) {
        body_slice = &body_slice[..body_slice.len() - 1];
    }
    let body: Vec<String> = body_slice.iter().map(|line| (*line).to_string()).collect();

    Document {
        title,
        author,
        authors,
        lines: body,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = concat!(
        "吾輩は猫である\n",
        "夏目漱石\n",
        "\n",
        "-------------------------------------------------------\n",
        "【テキスト中に現れる記号について】\n",
        "《》：ルビ\n",
        "-------------------------------------------------------\n",
        "\n",
        "　吾輩は猫である。\n",
        "\n",
        "底本：「吾輩は猫である」岩波文庫\n",
        "入力：誰か\n",
    );

    #[test]
    fn the_header_legend_and_colophon_are_stripped() {
        let doc = parse(SAMPLE);
        assert_eq!(doc.title, "吾輩は猫である");
        assert_eq!(doc.author, "夏目漱石");
        assert_eq!(doc.lines, vec!["　吾輩は猫である。"]);
    }

    #[test]
    fn a_file_without_a_legend_still_reads() {
        let doc = parse("題名\n著者\n\n　本文。\n");
        assert_eq!(doc.title, "題名");
        assert_eq!(doc.author, "著者");
        assert_eq!(doc.lines, vec!["　本文。"]);
    }

    #[test]
    fn a_translator_is_not_taken_for_the_author() {
        let doc = parse("変身\nDIE VERWANDLUNG\nフランツ・カフカ\n原田義人訳\n\n本文");
        assert_eq!(doc.title, "変身");
        assert_eq!(doc.author, "フランツ・カフカ");
        assert_eq!(doc.lines, vec!["本文"]);
        // 表示用の一覧には、原著者と翻訳者の両方が入る。識別子に使う `author` は先頭の 1 人のまま
        assert_eq!(doc.authors, ["フランツ・カフカ", "原田義人訳"]);
        // 翻訳者の行だけがあるなら、それを著者とする (Library と同じ)
        assert_eq!(parse("題名\n原田義人訳\n\n本文").author, "原田義人訳");
    }

    #[test]
    fn a_long_run_of_lines_is_not_a_header() {
        let eight = parse("一\n二\n三\n四\n五\n六\n七\n八\n\n本文");
        assert_eq!((eight.title.as_str(), eight.author.as_str()), ("一", "八"));
        let nine = parse("一\n二\n三\n四\n五\n六\n七\n八\n九\n\n本文");
        assert_eq!((nine.title.as_str(), nine.author.as_str()), ("一", ""));
    }

    #[test]
    fn a_plain_text_file_keeps_all_of_its_body() {
        let doc = parse("notes\n\nfirst\nsecond\n");
        assert_eq!(doc.title, "notes");
        assert_eq!(doc.author, "");
        assert_eq!(doc.lines, vec!["first", "second"]);
    }

    #[test]
    fn shift_jis_is_decoded_when_the_bytes_are_not_utf8() {
        // "日本語" in Shift_JIS
        let bytes = [0x93, 0xfa, 0x96, 0x7b, 0x8c, 0xea];
        assert_eq!(decode(&bytes), "日本語");
        assert_eq!(decode("日本語".as_bytes()), "日本語");
        assert_eq!(decode("\u{feff}日本語".as_bytes()), "日本語");
    }

    #[test]
    fn a_rule_is_only_dashes() {
        assert!(is_rule("-".repeat(55).as_str()));
        assert!(!is_rule("---"));
        assert!(!is_rule("　吾輩は猫である。"));
    }

    #[test]
    fn crlf_cr_and_lf_line_endings_parse_identically() {
        let lf = parse(SAMPLE);
        let crlf = parse(&SAMPLE.replace('\n', "\r\n"));
        let cr = parse(&SAMPLE.replace('\n', "\r"));
        assert_eq!(
            (&crlf.title, &crlf.author, &crlf.lines),
            (&lf.title, &lf.author, &lf.lines)
        );
        assert_eq!(
            (&cr.title, &cr.author, &cr.lines),
            (&lf.title, &lf.author, &lf.lines)
        );
        assert_eq!(split_lines("a\r\n\r\nb\rc\n"), vec!["a", "", "b", "c", ""]);
    }
}

/// 計算の見本 (shared-format/vectors/) に従う。Hayate Library の scanner/aozora.rs も同じ見本を読む
#[cfg(test)]
mod shared_vectors_tests {
    use super::*;
    use crate::test_vectors::{array, from_hex, string, vectors};

    #[test]
    fn reads_the_encoding_and_header_the_shared_way() {
        let file = vectors("aozora-header");
        for case in array(&file["cases"], "cases") {
            let name = string(&case["name"], "name");
            let decoded = decode(&from_hex(string(&case["hex"], "hex")));
            assert_eq!(
                decoded,
                string(&case["decoded"], "decoded"),
                "aozora-header.json: {name}: decoded"
            );
            let doc = parse(&decoded);
            assert_eq!(
                doc.title,
                string(&case["title"], "title"),
                "aozora-header.json: {name}: title"
            );
            assert_eq!(
                doc.author,
                string(&case["author"], "author"),
                "aozora-header.json: {name}: author"
            );
            // 表示用の一覧は Library の著者の一覧と同じ
            let expected: Vec<&str> = array(&case["authors"], "authors")
                .iter()
                .map(|author| string(author, "authors"))
                .collect();
            assert_eq!(
                doc.authors.iter().map(String::as_str).collect::<Vec<_>>(),
                expected,
                "aozora-header.json: {name}: authors"
            );
            // 識別子に使う著者は 1 つで、一覧の先頭
            assert_eq!(
                string(&case["author"], "author"),
                array(&case["authors"], "authors")
                    .first()
                    .map_or("", |author| string(author, "authors")),
                "aozora-header.json: {name}: author is the first of authors"
            );
        }
    }
}
