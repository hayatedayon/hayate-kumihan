//! タグ・属性・コメント・実体参照を文字の並びから読む。

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use super::*;

pub(crate) fn decode_entities(s: &str) -> String {
    decode_entities_with(s, |_| None)
}

/// [`decode_entities`] で解けない名前は `named` で引く。解くのは 1 回だけなので、`&amp;hellip;` は
/// `&hellip;` の字になる。
pub(crate) fn decode_entities_with(s: &str, named: fn(&str) -> Option<&'static str>) -> String {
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
                    .or_else(|| entity.strip_prefix("#X"))
                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                    .or_else(|| entity.strip_prefix('#').and_then(|d| d.parse().ok()));
                match code.and_then(char::from_u32) {
                    Some(c) => out.push(c),
                    None => out.push_str(named(entity).unwrap_or(&tail[..=end])),
                }
            }
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

/// `ruby` の中の、読み（`rt`）と本文にしない注記（`rp`・`rtc`）の今の状態。
///
/// HTML では `rt`・`rp`・`rb`・`rtc` の閉じタグを省けるので、次の開きタグと `ruby` の終わりで閉じる。
/// `</ruby>` の無いルビは、塊の境でも閉じる（[`closes_ruby_at_block`]）。
#[derive(Default, Clone)]
pub(crate) struct RubyParts {
    pub(crate) rt: bool,
    rp: bool,
    rtc: bool,
    /// 外側の `ruby` の状態 (`rt`, `rp`, `rtc`)。内側の `ruby` を閉じると戻す。
    outer: Vec<(bool, bool, bool)>,
}

impl RubyParts {
    /// `name` は小文字の局所名。`rt`・`rp`・`rb`・`rtc`・`ruby` のほかは何もしない。
    pub(crate) fn see(&mut self, name: &str, closing: bool, self_closing: bool) {
        if self_closing {
            return;
        }
        // 外側の `rp`・`rtc` の中にある `ruby` は、全部が隠れたまま。
        let inherited = self.outer.last().is_some_and(|&(_, rp, rtc)| rp || rtc);
        match (name, closing) {
            ("rt", false) => (self.rt, self.rp) = (true, false),
            ("rt", true) => self.rt = false,
            ("rp", false) => (self.rt, self.rp) = (false, true),
            ("rp", true) => self.rp = false,
            ("rtc", false) => (self.rt, self.rp, self.rtc) = (false, false, true),
            ("rtc", true) | ("rb", false) => {
                (self.rt, self.rp, self.rtc) = (false, false, inherited);
            }
            ("ruby", false) if self.outer.len() < MAX_ELEMENT_DEPTH => {
                self.outer.push((self.rt, self.rp, self.rtc));
                (self.rt, self.rp, self.rtc) = (false, false, self.hidden());
            }
            ("ruby", true) => {
                (self.rt, self.rp, self.rtc) = self.outer.pop().unwrap_or_default();
            }
            _ => {}
        }
    }

    /// 本文にも読みにも入れない所か。
    pub(crate) fn hidden(&self) -> bool {
        self.rp || self.rtc
    }
}

/// タグの中身（`<` と `>` を除いた字。`<` が付いていてもよい）の属性を、前から順に読む。
/// 名前と、引用符を除いた値を、実体参照を戻さずに借りて返す（[`Attr`]）。値の無い属性の値は空。
///
/// 区切りの規則: 名前の前後と `=` の前後の空白（改行・タブを含む）は読み飛ばし、値は `"` か `'` で
/// 囲むか、引用符が無ければ次の空白までにする（HTML の決まり）。ただし、引用符の無い値がタグの
/// 終わりまで続いて `/` で終わるときは、その `/` はタグを閉じる印で、値に入れない。閉じない引用符の値はタグの
/// 終わりまでにする（本文の読みはタグを最初の `>` で切るので、値の中の `>` でこうなる）。
pub(crate) struct Attrs<'a> {
    tag: &'a str,
    pos: usize,
}

/// 属性 1 つ。
pub(crate) struct Attr<'a> {
    pub(crate) name: &'a str,
    pub(crate) value: &'a str,
    /// [`tag_attr`] などが読む値があるか。値の無い属性、`=` の後に何も無い属性、引用符が閉じて
    /// いない属性では偽（要素の木の属性の並びには、これらも入る）。
    pub(crate) usable: bool,
}

/// [`Attrs`] を作る。先頭の要素の名前は、属性として返さない。
pub(crate) fn attributes(tag: &str) -> Attrs<'_> {
    let name = tag.trim_start_matches(['<', '/']);
    let end = name.find(|c| !is_name_char(c)).unwrap_or(name.len());
    Attrs {
        tag,
        pos: tag.len() - name.len() + end,
    }
}

impl<'a> Attrs<'a> {
    fn skip_while(&mut self, f: impl Fn(u8) -> bool) {
        let bytes = self.tag.as_bytes();
        while self.pos < bytes.len() && f(bytes[self.pos]) {
            self.pos += 1;
        }
    }
}

impl<'a> Iterator for Attrs<'a> {
    type Item = Attr<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let tag = self.tag;
        let bytes = tag.as_bytes();
        loop {
            self.skip_while(|b| b.is_ascii_whitespace() || b == b'/');
            if self.pos >= bytes.len() {
                return None;
            }
            let start = self.pos;
            self.skip_while(|b| !b.is_ascii_whitespace() && b != b'=' && b != b'/');
            if start == self.pos {
                // 名前の無い `=` は読み飛ばす。
                self.pos += 1;
                continue;
            }
            let name = &tag[start..self.pos];
            self.skip_while(|b| b.is_ascii_whitespace());
            let attr = |value, usable| {
                Some(Attr {
                    name,
                    value,
                    usable,
                })
            };
            if bytes.get(self.pos) != Some(&b'=') {
                return attr("", false);
            }
            self.pos += 1;
            self.skip_while(|b| b.is_ascii_whitespace());
            return match bytes.get(self.pos) {
                Some(&quote @ (b'"' | b'\'')) => {
                    let from = self.pos + 1;
                    let Some(len) = tag[from..].find(char::from(quote)) else {
                        self.pos = bytes.len();
                        return attr(&tag[from..], false);
                    };
                    self.pos = from + len + 1;
                    attr(&tag[from..from + len], true)
                }
                _ => {
                    let from = self.pos;
                    self.skip_while(|b| !b.is_ascii_whitespace());
                    let mut value = &tag[from..self.pos];
                    if self.pos == bytes.len() {
                        value = value.strip_suffix('/').unwrap_or(value);
                    }
                    attr(value, !value.is_empty())
                }
            };
        }
    }
}

/// [`Attrs`] が返した値を、上限の長さに切って、実体参照を 1 回だけ戻す。実体参照が無ければ借りる。
pub(crate) fn attr_value(raw: &str) -> Cow<'_, str> {
    value_within(raw, MAX_ATTR_VALUE_BYTES)
}

/// [`attr_value`] の、上限を指定する形。
pub(crate) fn value_within(raw: &str, limit: usize) -> Cow<'_, str> {
    let raw = match raw.len() {
        len if len <= limit => raw,
        _ => &raw[..raw.floor_char_boundary(limit)],
    };
    if raw.contains('&') {
        Cow::Owned(decode_entities(raw))
    } else {
        Cow::Borrowed(raw)
    }
}

/// `name` の値を行き先として引くときの上限。行き先でない属性は [`MAX_ATTR_VALUE_BYTES`]。
fn value_limit(name: &str) -> usize {
    let destination = ["src", "srcset", "href", "xlink:href", "poster", "data-src"]
        .into_iter()
        .any(|other| name.eq_ignore_ascii_case(other));
    if destination {
        MAX_DESTINATION_VALUE_BYTES
    } else {
        MAX_ATTR_VALUE_BYTES
    }
}

/// 絵と媒体の行き先の値を引くときの上限。`data:` の URL と、後ろの候補が `data:` でもよい
/// `srcset` は、中身を書けるだけ長く読む。
fn media_limit(name: &str, raw: &str) -> usize {
    let data = raw
        .trim_start()
        .get(..5)
        .is_some_and(|head| head.eq_ignore_ascii_case("data:"));
    if data || name.eq_ignore_ascii_case("srcset") {
        MAX_DATA_URL_VALUE_BYTES
    } else {
        MAX_DESTINATION_VALUE_BYTES
    }
}

/// Read an attribute value out of a raw tag body like `img src="a.png"`.
/// The name must match as a whole (ASCII case is ignored), and the first
/// attribute of that name wins. An attribute with no value, or whose quote is
/// not closed, is not read.
pub(crate) fn tag_attr<'a>(tag: &'a str, name: &str) -> Option<Cow<'a, str>> {
    attributes(tag)
        .find(|a| a.usable && a.name.eq_ignore_ascii_case(name))
        .map(|a| value_within(a.value, value_limit(name)))
}

/// [`tag_attr`] の、絵と媒体の行き先（`src`・`srcset`・`poster` など）を読む形。
pub(crate) fn media_attr<'a>(tag: &'a str, name: &str) -> Option<Cow<'a, str>> {
    attributes(tag)
        .find(|a| a.usable && a.name.eq_ignore_ascii_case(name))
        .map(|a| value_within(a.value, media_limit(name, a.value)))
}

/// 本文の要素が読む属性を、タグを 1 回だけ読んで集めたもの。値は戻す前の字。
#[derive(Default)]
pub(super) struct ElemAttrs<'a> {
    class: Option<&'a str>,
    id: Option<&'a str>,
    xml_id: Option<&'a str>,
    style: Option<&'a str>,
    epub_type: Option<&'a str>,
    href: Option<&'a str>,
    xlink_href: Option<&'a str>,
    colspan: Option<&'a str>,
    rowspan: Option<&'a str>,
}

impl<'a> ElemAttrs<'a> {
    pub(super) fn read(tag: &'a str) -> Self {
        let mut out = ElemAttrs::default();
        for Attr { name, value, .. } in attributes(tag).filter(|a| a.usable) {
            let slot = if name.eq_ignore_ascii_case("class") {
                &mut out.class
            } else if name.eq_ignore_ascii_case("id") {
                &mut out.id
            } else if name.eq_ignore_ascii_case("xml:id") {
                &mut out.xml_id
            } else if name.eq_ignore_ascii_case("style") {
                &mut out.style
            } else if name.eq_ignore_ascii_case("epub:type") {
                &mut out.epub_type
            } else if name.eq_ignore_ascii_case("href") {
                &mut out.href
            } else if name.eq_ignore_ascii_case("xlink:href") {
                &mut out.xlink_href
            } else if name.eq_ignore_ascii_case("colspan") {
                &mut out.colspan
            } else if name.eq_ignore_ascii_case("rowspan") {
                &mut out.rowspan
            } else {
                continue;
            };
            slot.get_or_insert(value);
        }
        out
    }

    pub(super) fn class(&self) -> Option<Cow<'a, str>> {
        self.class.map(attr_value)
    }

    /// `id`。無ければ `xml:id`。
    pub(super) fn id(&self) -> Option<Cow<'a, str>> {
        self.id.or(self.xml_id).map(attr_value)
    }

    /// `style` の値。上限より長ければ、`url(data:…)` を名前に置き換えてから切る。置き換えた URL は
    /// `named` に足す。
    pub(super) fn style(&self, named: &mut HashMap<String, Arc<str>>) -> Option<String> {
        let raw = self.style?;
        if raw.len() <= MAX_DESTINATION_VALUE_BYTES {
            return Some(value_within(raw, MAX_DESTINATION_VALUE_BYTES).into_owned());
        }
        let full = value_within(raw, MAX_DATA_URL_VALUE_BYTES);
        let mut value =
            crate::css::name_data_urls(&full, named).unwrap_or_else(|| full.into_owned());
        value.truncate(value.floor_char_boundary(MAX_DESTINATION_VALUE_BYTES));
        Some(value)
    }

    pub(super) fn epub_type(&self) -> Option<Cow<'a, str>> {
        self.epub_type.map(attr_value)
    }

    /// リンクの行き先。`href`、無ければ SVG の `xlink:href`。
    pub(super) fn href(&self) -> Option<String> {
        self.href
            .or(self.xlink_href)
            .map(|v| value_within(v, MAX_DESTINATION_VALUE_BYTES).into_owned())
    }

    pub(super) fn colspan(&self) -> usize {
        span_value(self.colspan).map_or(1, |n| n.clamp(1, 64))
    }

    /// 0 は行の集まりの終わりまで。上限は HTML の決まりの 65,534。覆う行は、表にある行で切る。
    pub(super) fn rowspan(&self) -> usize {
        span_value(self.rowspan).map_or(1, |n| n.min(65_534))
    }
}

/// Parse a `colspan`/`rowspan` value (`None` when absent/invalid).
fn span_value(raw: Option<&str>) -> Option<usize> {
    raw.and_then(|v| attr_value(v).trim().parse().ok())
}

/// タグの中身の先頭の名前（接頭辞を含む。閉じタグの `/` は飛ばす）。大文字・小文字はそのまま。
pub(super) fn qname_slice(tag: &str) -> &str {
    let name = tag.trim_start_matches('/');
    let end = name.find(|c| !is_name_char(c)).unwrap_or(name.len());
    &name[..end]
}

/// 要素の名前に使う字。名前の終わりは、要素を見分ける所と属性を読む所で同じにする。
fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.')
}

/// 名前の接頭辞（最初の `:` まで）を除いた部分。大文字・小文字はそのまま。
pub(super) fn local_name_slice(tag: &str) -> &str {
    let name = qname_slice(tag);
    name.split_once(':').map_or(name, |(_, local)| local)
}

/// Split a raw tag body into (prefix, local name), lowercased.
/// `epub:switch` -> (`Some("epub")`, `"switch"`); hyphenated
/// custom-element names keep their hyphens. 大文字が無ければ `tag` の一部を借りて返し、
/// 文字列を作らない。
pub(crate) fn tag_qname(tag: &str) -> (Option<Cow<'_, str>>, Cow<'_, str>) {
    let qname = qname_slice(tag);
    match qname.split_once(':') {
        Some((prefix, local)) => (Some(lowercased(prefix)), lowercased(local)),
        None => (None, lowercased(qname)),
    }
}

/// ASCII の小文字にした名前。大文字が無ければ借りる。
fn lowercased(name: &str) -> Cow<'_, str> {
    if name.bytes().any(|b| b.is_ascii_uppercase()) {
        Cow::Owned(name.to_ascii_lowercase())
    } else {
        Cow::Borrowed(name)
    }
}

/// Local name of a raw tag body (see [`tag_qname`]).
pub(crate) fn tag_local_name(tag: &str) -> Cow<'_, str> {
    lowercased(local_name_slice(tag))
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

/// 本文の始まり（`body` の開きタグ）の位置。コメント・CDATA・`script`・`style` の中の `<body` は数えない。
/// 時間は長さに比例する。
pub(crate) fn body_start(xhtml: &str) -> Option<usize> {
    let mut lexer = Lexer::new(xhtml);
    while let Some(lexeme) = lexer.next_lexeme() {
        let Some(tag) = lexer.body(&lexeme) else {
            continue;
        };
        if !tag.starts_with('/') && local_name_slice(tag).eq_ignore_ascii_case("body") {
            return Some(lexeme.start);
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

/// 根の要素（`html`）の属性のうち、言語（`xml:lang`・`lang`）と `dir` だけ。根の行はほかの属性を
/// 持たないので、この 2 つだけを足す。要素の言語が漢字の字形を選ぶ道（`ElemRef::attrs`）は、根の
/// 要素にも通る。`dir` は、書字の向きを決める UA の指定が読む。
pub(super) fn root_language_attrs(tag: &str) -> Vec<(String, String)> {
    parse_attrs(tag)
        .into_iter()
        .filter(|(name, _)| name == "lang" || name == "xml:lang" || name == "dir")
        .collect()
}

/// Parse all attributes out of a raw tag body (capped).
pub(crate) fn parse_attrs(tag: &str) -> Vec<(String, String)> {
    attributes(tag)
        .take(MAX_ATTRIBUTES)
        .map(|a| {
            (
                a.name.to_ascii_lowercase(),
                attr_value(a.value).into_owned(),
            )
        })
        .collect()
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

#[cfg(test)]
mod attribute_reader_tests {
    use super::*;

    fn read(tag: &str) -> Vec<(&str, &str, bool)> {
        attributes(tag)
            .map(|a| (a.name, a.value, a.usable))
            .collect()
    }

    #[test]
    fn attributes_are_read_in_order_with_their_values_borrowed() {
        assert_eq!(
            read("<p a=\"1\" b = '2'\n\tc=3 d e= /"),
            [
                ("a", "1", true),
                ("b", "2", true),
                ("c", "3", true),
                ("d", "", false),
                ("e", "", false),
            ]
        );
        assert_eq!(read("p a="), [("a", "", false)]);
        // 要素の名前は、`qname_slice` と同じ所で終わる。
        for tag in ["p\u{3000}b=\"1\"", "<p\u{3000}b=\"1\""] {
            assert_eq!(read(tag), [("\u{3000}b", "1", true)]);
        }
        assert_eq!(read("</p b=\"1\""), [("b", "1", true)]);
        assert_eq!(read("<p\"b=1"), [("\"b", "1", true)]);
        // タグの終わりまで続く引用符の無い値の、最後の `/` はタグを閉じる印。
        assert_eq!(read("p a=x/"), [("a", "x", true)]);
        assert_eq!(read("p a=/"), [("a", "", false)]);
        assert_eq!(read("p a=x/ b=y//"), [("a", "x/", true), ("b", "y/", true)]);
        assert_eq!(read("p a=\"x/\""), [("a", "x/", true)]);
        assert_eq!(read("p a='x b=\"y\""), [("a", "x b=\"y\"", false)]);
        assert!(matches!(
            tag_attr("p a=\"x\"", "a"),
            Some(Cow::Borrowed("x"))
        ));
        assert!(matches!(tag_attr("p a=\"&lt;\"", "a"), Some(Cow::Owned(v)) if v == "<"));
        assert_eq!(tag_attr("p a='x", "a"), None);
        assert_eq!(tag_attr("p a", "a"), None);
    }
}

#[cfg(test)]
mod tag_name_tests {
    use std::borrow::Cow;

    use super::{tag_local_name, tag_qname};

    /// 名前を作り直す前と同じ結果になる、手本。
    fn expected(tag: &str) -> (Option<String>, String) {
        let name = tag.trim_start_matches('/');
        let end = name
            .find(|c: char| !(c.is_ascii_alphanumeric() || "-_:.".contains(c)))
            .unwrap_or(name.len());
        match name[..end].split_once(':') {
            Some((prefix, local)) => (
                Some(prefix.to_ascii_lowercase()),
                local.to_ascii_lowercase(),
            ),
            None => (None, name[..end].to_ascii_lowercase()),
        }
    }

    #[test]
    fn names_are_lowercased_and_borrowed_when_already_lowercase() {
        let long = "a".repeat(100_000);
        let upper = "A".repeat(100_000);
        let tags = [
            "p",
            "/p",
            "P class=\"x\"",
            "BR/",
            "epub:switch",
            "EPUB:Switch",
            "epub:CASE x",
            "svg:image",
            "a:b:C",
            ":a",
            "a:",
            "my-element",
            "",
            "/",
            "//Div",
            " p",
            "p<q",
            "朝",
            "p朝",
            "!DOCTYPE html",
            "?xml version",
            long.as_str(),
            upper.as_str(),
        ];
        for tag in tags {
            let (prefix, local) = tag_qname(tag);
            let found = (prefix.as_deref().map(str::to_string), local.to_string());
            assert_eq!(found, expected(tag), "{tag:.40}");
            assert_eq!(tag_local_name(tag), expected(tag).1, "{tag:.40}");
            let named = tag.trim_start_matches('/');
            let has_upper = named
                .find(|c: char| !(c.is_ascii_alphanumeric() || "-_:.".contains(c)))
                .map_or(named, |end| &named[..end])
                .bytes()
                .any(|b| b.is_ascii_uppercase());
            if !has_upper {
                assert!(matches!(local, Cow::Borrowed(_)), "{tag:.40}");
                assert!(!matches!(prefix, Some(Cow::Owned(_))), "{tag:.40}");
            }
        }
    }

    #[test]
    fn the_case_of_tag_names_does_not_change_what_is_read() {
        let lower = "<html><body><h1 id=\"a\">題</h1><p>朝の<ruby>海<rt>うみ</rt></ruby></p>\
                     <table><tr><td>x</td></tr></table><pre>a\nb</pre><p>閉じない<b>太字</p></body></html>";
        let mut upper = String::new();
        let mut in_name = false;
        for c in lower.chars() {
            if in_name && !(c.is_ascii_alphanumeric() || c == '/') {
                in_name = false;
            }
            upper.push(if in_name { c.to_ascii_uppercase() } else { c });
            in_name |= c == '<';
        }
        assert!(upper.contains("<TABLE>") && upper.contains("</RUBY>"));
        let read = |xhtml: &str| {
            let chapter = crate::book::ChapterPart {
                href: "a.xhtml".into(),
                xhtml: xhtml.to_string().into(),
                ..Default::default()
            };
            crate::book::chapter_plain_text(&chapter)
        };
        assert_eq!(read(&upper), read(lower));
        assert!(read(lower).contains('海'));
    }
}
