//! タグ・属性・コメント・実体参照を文字の並びから読む。

use super::*;
use crate::book::truncate_to_char_boundary;

pub(crate) fn decode_entities(s: &str) -> String {
    // Only the five predefined entities and numeric references
    // are expanded; unknown entities (including any defined by a
    // DOCTYPE internal subset) stay literal, so entity-expansion
    // attacks (billion laughs) and XXE have no foothold. The
    // ';' search is windowed: an unbounded scan per '&' would be
    // quadratic on crafted text like "&&&&...&;".
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        let mut window = tail.len().min(34);
        while !tail.is_char_boundary(window) {
            window -= 1;
        }
        let Some(end) = tail[..window].find(';') else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..end];
        match entity {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            "nbsp" => out.push('\u{00a0}'),
            _ => {
                let code = entity
                    .strip_prefix("#x")
                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                    .or_else(|| entity.strip_prefix('#').and_then(|d| d.parse().ok()));
                match code.and_then(char::from_u32) {
                    Some(c) => out.push(c),
                    None => out.push_str(&tail[..=end]),
                }
            }
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Parse a `colspan`/`rowspan` attribute (1 when absent/invalid).
pub(crate) fn span_attr(tag: &str, name: &str) -> usize {
    tag_attr(tag, name)
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n >= 1)
        .unwrap_or(1)
        .min(64)
}

/// Read an attribute value out of a raw tag body like `img src="a.png"`.
pub(crate) fn tag_attr(tag: &str, name: &str) -> Option<String> {
    for quote in ['"', '\''] {
        let pat = format!("{name}={quote}");
        if let Some(pos) = tag.find(&pat) {
            let rest = &tag[pos + pat.len()..];
            if let Some(end) = rest.find(quote) {
                let mut value = &rest[..end];
                if value.len() > MAX_ATTR_VALUE_BYTES {
                    value = &value[..value.floor_char_boundary(MAX_ATTR_VALUE_BYTES)];
                }
                return Some(decode_entities(value));
            }
        }
    }
    None
}

/// タグの中身の先頭の名前（接頭辞を含む。閉じタグの `/` は飛ばす）。大文字・小文字はそのまま。
pub(super) fn qname_slice(tag: &str) -> &str {
    let name = tag.trim_start_matches('/');
    let end = name
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.')))
        .unwrap_or(name.len());
    &name[..end]
}

/// 名前の接頭辞（最初の `:` まで）を除いた部分。大文字・小文字はそのまま。
pub(super) fn local_name_slice(tag: &str) -> &str {
    let name = qname_slice(tag);
    name.split_once(':').map_or(name, |(_, local)| local)
}

/// Split a raw tag body into (prefix, local name), lowercased.
/// `epub:switch` -> (`Some("epub")`, `"switch"`); hyphenated
/// custom-element names keep their hyphens.
pub(crate) fn tag_qname(tag: &str) -> (Option<String>, String) {
    let qname: String = tag
        .trim_start_matches('/')
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
        .collect::<String>()
        .to_ascii_lowercase();
    match qname.split_once(':') {
        Some((prefix, local)) => (Some(prefix.to_string()), local.to_string()),
        None => (None, qname),
    }
}

/// Local name of a raw tag body (see [`tag_qname`]).
pub(crate) fn tag_local_name(tag: &str) -> String {
    tag_qname(tag).1
}

pub(crate) const EPUB_OPS_NS: &str = "http://www.idpf.org/2007/ops";
/// Namespaces whose content this core can render, for
/// `epub:case required-namespace` selection.
pub(crate) const SUPPORTED_SWITCH_NS: &[&str] = &[
    "http://www.w3.org/1999/xhtml",
    "http://www.w3.org/2000/svg",
    "http://www.w3.org/1998/math/mathml",
    EPUB_OPS_NS,
];

/// Byte index of the `>` ending the tag that starts at
/// `tail[0] == '<'`, honouring quoted attribute values.
pub(crate) fn tag_end(tail: &str) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (i, c) in tail.char_indices() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                }
            }
            None => match c {
                '"' | '\'' => quote = Some(c),
                '>' => return Some(i),
                _ => {}
            },
        }
    }
    None
}

/// Elements whose start tag is followed by a newline that the HTML
/// parser drops (HTML Standard, "tree construction": `pre`,
/// `listing` and `textarea`).
pub(crate) fn starts_preformatted(name: &str) -> bool {
    matches!(name, "pre" | "listing" | "textarea")
}

/// `text` without one leading newline (`\r\n`, `\n` or `\r`), the
/// one a browser drops right after a `pre` start tag.
pub(crate) fn without_leading_newline(text: String) -> String {
    let skip = if text.starts_with("\r\n") {
        2
    } else if text.starts_with(['\n', '\r']) {
        1
    } else {
        0
    };
    if skip == 0 {
        text
    } else {
        text[skip..].to_string()
    }
}

/// Byte length of the HTML comment that starts at `tail[0]`
/// (`<!--` ...), or `None` when `tail` does not start a comment.
/// The end follows the HTML tokenizer: the first `-->` or `--!>`,
/// and `<!-->` / `<!--->` close at once. A comment that is never
/// closed runs to the end of `tail`, as it does in a browser. A
/// `>` inside the comment does not end it, so text like
/// `<!-- a > b -->` must not be read as a tag.
pub(crate) fn html_comment_len(tail: &str) -> Option<usize> {
    let body = tail.strip_prefix("<!--")?;
    if body.starts_with('>') {
        return Some(5);
    }
    if body.starts_with("->") {
        return Some(6);
    }
    let bytes = body.as_bytes();
    let mut i = 0usize;
    while let Some(dash) = body[i..].find("--") {
        let at = i + dash;
        match bytes.get(at + 2) {
            Some(b'>') => return Some(4 + at + 3),
            Some(b'!') if bytes.get(at + 3) == Some(&b'>') => return Some(4 + at + 4),
            // `--->`: the second and third dashes close the comment.
            Some(b'-') => i = at + 1,
            _ => i = at + 2,
        }
    }
    Some(tail.len())
}

/// Byte index of the first `needle` in `haystack`, ignoring ASCII
/// case. `needle` must be lowercase ASCII.
pub(crate) fn find_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    (0..=h.len() - n.len()).find(|&i| h[i..i + n.len()].eq_ignore_ascii_case(n))
}

/// 根の要素（`html`）の属性のうち、言語（`xml:lang`・`lang`）だけ。根の行はほかの属性を持たないので、
/// 言語だけを足す。要素の言語が漢字の字形を選ぶ道（`ElemRef::attrs`）は、根の要素にも通る。
pub(super) fn root_language_attrs(tag: &str) -> Vec<(String, String)> {
    parse_attrs(tag)
        .into_iter()
        .filter(|(name, _)| name == "lang" || name == "xml:lang")
        .collect()
}

/// Parse all attributes out of a raw tag body (capped).
pub(crate) fn parse_attrs(tag: &str) -> Vec<(String, String)> {
    let mut attrs = Vec::new();
    let bytes = tag.as_bytes();
    let mut i = 0usize;
    // Skip the tag name.
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'/' {
        i += 1;
    }
    while i < bytes.len() && attrs.len() < 32 {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
        {
            i += 1;
        }
        if start == i {
            i += 1;
            continue;
        }
        let name = tag[start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let quote = bytes[i];
                i += 1;
                let vstart = i;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                value = tag[vstart..i.min(tag.len())].to_string();
                i = (i + 1).min(bytes.len());
            } else {
                let vstart = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'/' {
                    i += 1;
                }
                value = tag[vstart..i].to_string();
            }
        }
        truncate_to_char_boundary(&mut value, MAX_ATTR_VALUE_BYTES);
        attrs.push((name, decode_entities(&value)));
    }
    attrs
}

/// `xmlns` / `xmlns:prefix` declarations in an attribute list
/// as (prefix, URI) pairs; the default namespace has prefix "".
pub(crate) fn xmlns_decls(attrs: &[(String, String)]) -> Vec<(String, String)> {
    attrs
        .iter()
        .filter_map(|(k, v)| {
            if k == "xmlns" {
                Some((String::new(), v.clone()))
            } else {
                k.strip_prefix("xmlns:")
                    .map(|pre| (pre.to_string(), v.clone()))
            }
        })
        .take(32)
        .collect()
}
