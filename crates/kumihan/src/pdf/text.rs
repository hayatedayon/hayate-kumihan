//! PDF の字の読み取り: フォントごとの文字への対応と、内容の流れの文字列の復号。

use std::collections::HashMap;
use std::rc::Rc;

use lopdf::{Dictionary, Document, Object};

use super::{deref, dict_of, get, name_of, MAX_CONTENT_BYTES};

/// One font's decoding table.
#[derive(Default)]
pub(super) struct FontInfo {
    /// Code -> Unicode string from ToUnicode.
    to_unicode: HashMap<u32, String>,
    /// Bytes per code (2 for Type0/CID fonts, else 1).
    code_len: usize,
    /// Differences array: code -> glyph name.
    differences: HashMap<u32, String>,
}

fn parse_tounicode(text: &str, map: &mut HashMap<u32, String>) {
    // bfchar: <src> <dst>; bfrange: <lo> <hi> <dst> or [<..> <..>]
    let mut tokens = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '<' => {
                if chars.peek() == Some(&'<') {
                    chars.next();
                    continue;
                }
                let mut hex = String::new();
                for c in chars.by_ref() {
                    if c == '>' {
                        break;
                    }
                    if c.is_ascii_hexdigit() {
                        hex.push(c);
                    }
                }
                tokens.push(Token::Hex(hex));
            }
            '[' => tokens.push(Token::Open),
            ']' => tokens.push(Token::Close),
            c if c.is_whitespace() => {}
            c => {
                let mut word = String::new();
                word.push(c);
                while let Some(&c) = chars.peek() {
                    if c.is_whitespace() || matches!(c, '<' | '[' | ']') {
                        break;
                    }
                    word.push(c);
                    chars.next();
                }
                tokens.push(Token::Word(word));
            }
        }
    }
    #[derive(Debug)]
    enum Token {
        Hex(String),
        Word(String),
        Open,
        Close,
    }
    fn hex_code(hex: &str) -> Option<u32> {
        u32::from_str_radix(hex, 16).ok()
    }
    fn hex_text(hex: &str) -> String {
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .filter_map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
            .collect();
        if bytes.len().is_multiple_of(2) && bytes.len() >= 2 {
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_be_bytes(*c))
                .collect();
            // A single unit below 0x100 could still be a real
            // UTF-16BE value; generators write full units.
            return String::from_utf16_lossy(&units);
        }
        bytes.iter().map(|&b| b as char).collect()
    }
    let mut i = 0;
    let mut mode = "";
    while i < tokens.len() {
        match &tokens[i] {
            Token::Word(w) if w == "beginbfchar" => mode = "char",
            Token::Word(w) if w == "beginbfrange" => mode = "range",
            Token::Word(w) if w.starts_with("endbf") => mode = "",
            Token::Hex(src) if mode == "char" => {
                if let (Some(code), Some(Token::Hex(dst))) = (hex_code(src), tokens.get(i + 1)) {
                    if map.len() < 200_000 {
                        map.insert(code, hex_text(dst));
                    }
                    i += 1;
                }
            }
            Token::Hex(lo) if mode == "range" => {
                let lo = hex_code(lo);
                match (lo, tokens.get(i + 1), tokens.get(i + 2)) {
                    (Some(lo), Some(Token::Hex(hi)), Some(Token::Hex(dst))) => {
                        if let (Some(hi), Some(base)) = (hex_code(hi), hex_code(dst)) {
                            for code in lo..=hi.min(lo + 65_535) {
                                if map.len() >= 200_000 {
                                    break;
                                }
                                if let Some(ch) = char::from_u32(base + (code - lo)) {
                                    map.insert(code, ch.to_string());
                                }
                            }
                        }
                        i += 2;
                    }
                    (Some(lo), Some(Token::Hex(_)), Some(Token::Open)) => {
                        let mut j = i + 3;
                        let mut code = lo;
                        while let Some(Token::Hex(dst)) = tokens.get(j) {
                            if map.len() < 200_000 {
                                map.insert(code, hex_text(dst));
                            }
                            code += 1;
                            j += 1;
                        }
                        i = j;
                        continue;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        i += 1;
    }
}

fn font_info(doc: &Document, dict: &Dictionary) -> FontInfo {
    let mut info = FontInfo {
        code_len: 1,
        ..FontInfo::default()
    };
    let subtype = get(doc, dict, "Subtype")
        .and_then(name_of)
        .unwrap_or_default();
    if subtype == "Type0" {
        info.code_len = 2;
    }
    if let Some(Object::Stream(stream)) = dict.get(b"ToUnicode").ok().and_then(|o| deref(doc, o)) {
        if let Ok(data) = stream.decompressed_content_with_limit(MAX_CONTENT_BYTES) {
            parse_tounicode(&String::from_utf8_lossy(&data), &mut info.to_unicode);
            if info.to_unicode.keys().any(|&k| k > 0xFF) {
                info.code_len = 2;
            }
        }
    }
    if let Some(enc) = get(doc, dict, "Encoding").and_then(|o| dict_of(doc, o)) {
        if let Some(Object::Array(items)) = get(doc, enc, "Differences") {
            let mut code: Option<u32> = None;
            for item in items {
                match item {
                    Object::Integer(n) => code = Some(*n as u32),
                    Object::Name(name) => {
                        if let Some(c) = code {
                            info.differences
                                .insert(c, String::from_utf8_lossy(name).into_owned());
                            code = Some(c + 1);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    info
}

/// Glyph name to Unicode for the common cases (single letters,
/// uniXXXX, uXXXXX, and a few named punctuation).
fn glyph_name_text(name: &str) -> Option<String> {
    let base = name.split('.').next().unwrap_or(name);
    if base.chars().count() == 1 {
        return Some(base.to_string());
    }
    if let Some(hex) = base.strip_prefix("uni") {
        if hex.len() % 4 == 0 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
            let s: String = (0..hex.len())
                .step_by(4)
                .filter_map(|i| {
                    u32::from_str_radix(&hex[i..i + 4], 16)
                        .ok()
                        .and_then(char::from_u32)
                })
                .collect();
            if !s.is_empty() {
                return Some(s);
            }
        }
    }
    if let Some(hex) = base.strip_prefix('u') {
        if (4..=6).contains(&hex.len()) && hex.chars().all(|c| c.is_ascii_hexdigit()) {
            if let Some(ch) = u32::from_str_radix(hex, 16).ok().and_then(char::from_u32) {
                return Some(ch.to_string());
            }
        }
    }
    let ch = match base {
        "space" => ' ',
        "hyphen" | "minus" => '-',
        "period" => '.',
        "comma" => ',',
        "colon" => ':',
        "semicolon" => ';',
        "question" => '?',
        "exclam" => '!',
        "parenleft" => '(',
        "parenright" => ')',
        "bracketleft" => '[',
        "bracketright" => ']',
        "quoteleft" => '\u{2018}',
        "quoteright" => '\u{2019}',
        "quotedblleft" => '\u{201C}',
        "quotedblright" => '\u{201D}',
        "endash" => '\u{2013}',
        "emdash" => '\u{2014}',
        "bullet" => '\u{2022}',
        "ellipsis" => '\u{2026}',
        _ => return None,
    };
    Some(ch.to_string())
}

/// 文字列 `bytes` を復号して `out` に足し、文字コード 1 つごとに、そのコード、
/// 1 バイトのコードか、足した字を `each` に渡す。
pub(super) fn decode_text(
    out: &mut String,
    bytes: &[u8],
    font: Option<&FontInfo>,
    mut each: impl FnMut(u32, bool, &str),
) {
    let code_len = font.map(|f| f.code_len).unwrap_or(1).max(1);
    // 対応表の無い 1 バイトのフォントは、表を引かずに 1 バイトずつ読む。
    if code_len == 1 && font.is_none_or(|f| f.to_unicode.is_empty() && f.differences.is_empty()) {
        for &byte in bytes {
            let before = out.len();
            push_single_byte(out, u32::from(byte));
            each(u32::from(byte), true, &out[before..]);
        }
        return;
    }
    let mut i = 0;
    while i < bytes.len() {
        let take = code_len.min(bytes.len() - i);
        let code = bytes[i..i + take]
            .iter()
            .fold(0u32, |acc, &b| (acc << 8) | b as u32);
        i += take;
        let before = out.len();
        if let Some(text) = font.and_then(|f| f.to_unicode.get(&code)) {
            out.push_str(text);
        } else if let Some(text) = font
            .and_then(|f| f.differences.get(&code))
            .and_then(|name| glyph_name_text(name))
        {
            out.push_str(&text);
        } else if code_len == 1 {
            push_single_byte(out, code);
        } else if let Some(ch) = char::from_u32(code) {
            // Identity mapping fallback for CID fonts without
            // ToUnicode: often wrong, but keeps text searchable
            // for the subset where CID == Unicode.
            if !ch.is_control() {
                out.push(ch);
            }
        }
        each(code, take == 1, &out[before..]);
    }
}

/// 対応表に無い 1 バイトのコードの字を足す。WinAnsiEncoding の近似で、Latin-1 に
/// 0x80..0x9F の主な字を足す。
#[inline]
fn push_single_byte(out: &mut String, code: u32) {
    let ch = match code {
        0x80 => '\u{20AC}',
        0x85 => '\u{2026}',
        0x91 => '\u{2018}',
        0x92 => '\u{2019}',
        0x93 => '\u{201C}',
        0x94 => '\u{201D}',
        0x95 => '\u{2022}',
        0x96 => '\u{2013}',
        0x97 => '\u{2014}',
        c => char::from_u32(c).unwrap_or('\u{FFFD}'),
    };
    if ch != '\0' {
        out.push(ch);
    }
}

/// 控えておく、字の対応の数の上限。超えた後のフォントはページごとに読み直す。
const MAX_CACHED_CODES: usize = 400_000;

/// 本 1 冊で使い回す、フォントの字の対応。鍵はフォントの物の番号。
#[derive(Default)]
pub(super) struct FontCache {
    fonts: HashMap<lopdf::ObjectId, Rc<FontInfo>>,
    codes: usize,
}

impl FontCache {
    fn get(&mut self, doc: &Document, obj: &Object) -> Option<Rc<FontInfo>> {
        let id = obj.as_reference().ok();
        if let Some(found) = id.and_then(|id| self.fonts.get(&id)) {
            return Some(found.clone());
        }
        let info = Rc::new(font_info(doc, dict_of(doc, obj)?));
        // 対応の無いフォントも 1 つと数え、数だけでも増え続けないようにする。
        let codes = 1 + info.to_unicode.len() + info.differences.len();
        if let Some(id) = id {
            if self.codes.saturating_add(codes) <= MAX_CACHED_CODES {
                self.codes += codes;
                self.fonts.insert(id, info.clone());
            }
        }
        Some(info)
    }
}

pub(super) fn page_fonts(
    doc: &Document,
    resources: Option<&Dictionary>,
    cache: &mut FontCache,
) -> HashMap<String, Rc<FontInfo>> {
    let mut fonts = HashMap::new();
    let Some(font_dict) = resources
        .and_then(|r| get(doc, r, "Font"))
        .and_then(|o| dict_of(doc, o))
    else {
        return fonts;
    };
    for (name, obj) in font_dict.iter() {
        if fonts.len() >= 1024 {
            break;
        }
        if let Some(info) = cache.get(doc, obj) {
            fonts.insert(String::from_utf8_lossy(name).into_owned(), info);
        }
    }
    fonts
}
