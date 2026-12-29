//! SVG を、指している本の画像を `data:` で中に入れた、外を読まない 1 つの文書に書き直す
//! （[`ImageHandle::self_contained_svg`](crate::ImageHandle::self_contained_svg)）。
//!
//! XML を木に読み（実体は展開した形）、残してよい物だけを書き出す。要素は SVG の物だけで、
//! 台本・`foreignObject`・動きの要素は出さない。参照は `#…` と、ラスタ画像と字体の `data:`
//! だけを残す（`a` のリンクは読み込みではないので、Web と mail のものも残す）。属性は
//! 名前空間の無いものと `xml:`・`xlink:href` だけ。CSS は字句に切って、外を読むものだけを潰す。

use std::borrow::Cow;
use std::fmt::Write as _;

use resvg::usvg::roxmltree::{Attribute, Node};

use super::{usable_raster, SvgImage, MAX_SVG_BOOK_IMAGES, MAX_SVG_ENCODED_BYTES};
use crate::display::ImageId;
use crate::CancelToken;

const SVG_NAMESPACE: &str = "http://www.w3.org/2000/svg";
const XLINK: &str = "http://www.w3.org/1999/xlink";
const XML: &str = "http://www.w3.org/XML/1998/namespace";
const XHTML: &str = "http://www.w3.org/1999/xhtml";
/// 外の参照の代わりに置く、どこも指さない参照。
const NOWHERE: &str = "url(#removed)";
/// 書き直した文書の、画像の `data:` を除いた長さの上限。読める SVG の 4 倍で、引用符などを
/// 参照にして書くと長くなる分を見込む。
const MAX_TEXT_BYTES: usize = 32 * 1024 * 1024;
/// 字体の `data:` の中身の頭（WOFF・WOFF2・OpenType・TrueType・集まり）。
const FONT_MAGIC: [&[u8; 4]; 6] = [b"wOFF", b"wOF2", b"OTTO", &[0, 1, 0, 0], b"true", b"ttcf"];

impl SvgImage {
    /// 書き直した文書と、入れなかった画像があるか。
    pub(crate) fn self_contained(&self, cancel: &CancelToken) -> crate::Result<(Vec<u8>, bool)> {
        stop_if_cancelled(cancel)?;
        #[cfg(test)]
        crate::book::fault::check("self_contained_svg");
        let document = super::super::svg_expand::read(&self.data)
            .map_err(|_| crate::Error::invalid_input("the SVG could not be read"))?;
        stop_if_cancelled(cancel)?;
        let root = document.root_element();
        let mut writer = Writer {
            image: self,
            plain_root: root.tag_name().namespace().is_none(),
            out: String::new(),
            pictures: 0,
            embedded_bytes: 0,
            data_url_bytes: 0,
            left_out: false,
        };
        writer.document(root, cancel)?;
        if writer.too_long() {
            return Err(crate::Error::limit_exceeded("self-contained SVG size"));
        }
        Ok((writer.out.into_bytes(), writer.left_out))
    }
}

fn stop_if_cancelled(cancel: &CancelToken) -> crate::Result<()> {
    if cancel.is_cancelled() {
        Err(crate::Error::cancelled())
    } else {
        Ok(())
    }
}

enum Step<'a, 'input> {
    Open(Node<'a, 'input>),
    Close(&'a str),
}

struct Writer<'i> {
    image: &'i SvgImage,
    /// 根に名前空間が無いので、名前空間の無い要素を SVG の要素として読むか。
    plain_root: bool,
    out: String,
    /// 中身の見つかった画像の参照の数。入れられなかった物も数える。
    pictures: usize,
    embedded_bytes: usize,
    /// `out` のうち、入れた画像の `data:` の長さ。
    data_url_bytes: usize,
    left_out: bool,
}

impl Writer<'_> {
    fn keeps(&self, node: Node<'_, '_>) -> bool {
        let ours = match node.tag_name().namespace() {
            Some(uri) => uri == SVG_NAMESPACE,
            None => self.plain_root,
        };
        ours && !matches!(
            node.tag_name().name(),
            "script"
                | "foreignObject"
                | "handler"
                | "listener"
                | "set"
                | "animate"
                | "animateColor"
                | "animateMotion"
                | "animateTransform"
                | "discard"
        )
    }

    /// 深い入れ子でも呼び出しを積まずに書く。
    fn document(&mut self, root: Node<'_, '_>, cancel: &CancelToken) -> crate::Result<()> {
        let mut steps = vec![Step::Open(root)];
        while let Some(step) = steps.pop() {
            if self.too_long() {
                break;
            }
            match step {
                Step::Close(name) => {
                    let _ = write!(self.out, "</{name}>");
                }
                Step::Open(node) if node.is_text() => {
                    self.text(node.text().unwrap_or_default(), false);
                }
                Step::Open(node) if node.is_element() && self.keeps(node) => {
                    let name = node.tag_name().name();
                    self.out.push('<');
                    self.out.push_str(name);
                    if node == root {
                        let _ = write!(
                            self.out,
                            r#" xmlns="{SVG_NAMESPACE}" xmlns:xlink="{XLINK}""#
                        );
                    }
                    if matches!(name, "image" | "feImage") {
                        stop_if_cancelled(cancel)?;
                    }
                    self.attributes(node, name);
                    self.out.push('>');
                    if name == "style" {
                        let text: String = node
                            .children()
                            .filter(Node::is_text)
                            .filter_map(|child| child.text())
                            .collect();
                        self.text(&close_css(&text), false);
                        let _ = write!(self.out, "</{name}>");
                    } else {
                        steps.push(Step::Close(name));
                        let from = steps.len();
                        steps.extend(node.children().map(Step::Open));
                        steps[from..].reverse();
                    }
                }
                // 注記、処理命令、残さない要素。
                Step::Open(_) => {}
            }
        }
        Ok(())
    }

    /// 画像の `data:` を除いた長さが上限を超えたか。
    fn too_long(&self) -> bool {
        self.out.len() - self.data_url_bytes > MAX_TEXT_BYTES
    }

    /// 逃がして書く。上限を超えた所で止める（文書は使わない）。
    fn text(&mut self, text: &str, attribute: bool) {
        escape(
            &mut self.out,
            text,
            attribute,
            MAX_TEXT_BYTES + self.data_url_bytes,
        );
    }

    fn attributes(&mut self, node: Node<'_, '_>, element: &str) {
        let plain_href = node
            .attributes()
            .any(|a| a.namespace().is_none() && a.name() == "href");
        for attribute in node.attributes() {
            let name = attribute.name();
            let (prefix, value) = match attribute.namespace() {
                None if name.len() > 2 && starts_with_ignore_case(name, "on") => continue,
                // 押した時に外へ知らせる属性。
                None if name == "ping" => continue,
                None if name == "href" => ("", self.reference(element, &attribute)),
                // `href` があれば、描画器はそちらを読む。
                Some(XLINK) if name == "href" && !plain_href => {
                    ("xlink:", self.reference(element, &attribute))
                }
                None => ("", Some(close_css(attribute.value()))),
                Some(XML) if name != "base" => ("xml:", Some(Cow::Borrowed(attribute.value()))),
                Some(_) => continue,
            };
            if let Some(value) = value {
                let _ = write!(self.out, " {prefix}{name}=\"");
                self.text(&value, true);
                self.out.push('"');
            }
        }
    }

    /// `href` の値として残すもの。`None` なら属性ごと落とす。
    fn reference<'v>(
        &mut self,
        element: &str,
        attribute: &Attribute<'v, '_>,
    ) -> Option<Cow<'v, str>> {
        let value = attribute.value();
        let url = normalized(value);
        if url.starts_with('#') {
            return Some(Cow::Owned(url.into_owned()));
        }
        match element {
            "image" | "feImage" => {
                let data = self.picture(value);
                if data.is_none() && crate::html::names_an_image(&value) {
                    self.left_out = true;
                }
                data.map(Cow::Owned)
            }
            "a" => {
                let scheme = url.split(':').next().unwrap_or_default();
                ["http", "https", "mailto"]
                    .iter()
                    .any(|allowed| scheme.eq_ignore_ascii_case(allowed) && scheme.len() < url.len())
                    .then(|| Cow::Owned(url.into_owned()))
            }
            _ => is_safe_data(&url).then(|| Cow::Owned(url.into_owned())),
        }
    }

    /// 画像の参照を、描画器が描く中身の `data:` にする。描画器が描かないものと、上限を超える
    /// ものは `None`。
    fn picture(&mut self, href: &str) -> Option<String> {
        let url = normalized(href);
        let bytes: Cow<'_, [u8]> = if starts_with_ignore_case(&url, "data:") {
            Cow::Owned(crate::data_url::decode(&url)?)
        } else {
            let name =
                super::book_name(&self.image.chapter_href, self.image.base.as_deref(), href)?;
            let found = self.image.book_images.iter().find(|(n, _)| *n == name)?;
            Cow::Borrowed(&found.1[..])
        };
        // 画像として入れられなくても数える。同じ中身を何度も解き直さないように、解く前に打ち切る。
        // ここより前は名前を引くのと `data:` を解くだけで、合わせて文書の大きさに比例する。
        if self.pictures >= MAX_SVG_BOOK_IMAGES {
            self.left_out = true;
            return None;
        }
        self.pictures += 1;
        #[cfg(test)]
        super::PICTURES_READ.with(|read| read.set(read.get() + 1));
        usable_raster(&bytes)?;
        // 写真の向きは、描画器と同じく向けた PNG にして入れる。
        let id = ImageId::of_bytes(&bytes);
        let turned = match self.image.turned.iter().find(|(of, _)| *of == id) {
            Some((_, png)) => Some(Cow::Borrowed(&png[..])),
            None => super::turned_png(&bytes).map(Cow::Owned),
        };
        let bytes = turned.unwrap_or(bytes);
        let format = usable_raster(&bytes)?;
        if self.embedded_bytes.saturating_add(bytes.len()) > MAX_SVG_ENCODED_BYTES {
            self.left_out = true;
            return None;
        }
        self.embedded_bytes += bytes.len();
        let mut out = format!("data:{};base64,", format.to_mime_type());
        base64(&mut out, &bytes);
        // 逃がす字が無いので、書き出す長さはこのまま。
        self.data_url_bytes += out.len();
        Some(out)
    }
}

fn starts_with_ignore_case(text: &str, prefix: &str) -> bool {
    text.get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

/// URL を読む側と同じに、途中のタブと改行、前後の空白と制御文字を除いた形。
fn normalized(url: &str) -> Cow<'_, str> {
    let url = url.trim_matches(|c: char| c <= ' ');
    if url.contains(['\t', '\n', '\r']) {
        Cow::Owned(url.replace(['\t', '\n', '\r'], ""))
    } else {
        Cow::Borrowed(url)
    }
}

/// ラスタ画像か字体の `data:` か。前置きだけでなく中身も見る（中身が XML の物は通さない）。
fn is_safe_data(url: &str) -> bool {
    if !starts_with_ignore_case(url, "data:") {
        return false;
    }
    let media = url[5..]
        .split([';', ','])
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let picture = matches!(
        media.as_str(),
        "image/png" | "image/jpeg" | "image/jpg" | "image/gif" | "image/webp"
    );
    let font = ["font/", "application/font-", "application/x-font-"]
        .iter()
        .any(|kind| media.starts_with(kind));
    if !picture && !font {
        return false;
    }
    let Some(bytes) = crate::data_url::decode(url) else {
        return false;
    };
    if picture {
        usable_raster(&bytes).is_some()
    } else {
        // XML として読める物（SVG の字体）が紛れないように、字体の頭を持つ物だけを通す。
        FONT_MAGIC.iter().any(|magic| bytes.starts_with(*magic))
    }
}

fn base64(out: &mut String, bytes: &[u8]) {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    out.reserve(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let mut word = [0_u8; 4];
        word[1..1 + chunk.len()].copy_from_slice(chunk);
        let word = u32::from_be_bytes(word);
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                char::from(TABLE[(word >> (18 - 6 * i)) as usize & 63])
            } else {
                '='
            });
        }
    }
}

/// `out` が `limit` を超えるまで、`text` を逃がして足す。XML に書けない字は、読む時に断っている。
fn escape(out: &mut String, text: &str, attribute: bool, limit: usize) {
    for c in text.chars() {
        if out.len() > limit {
            break;
        }
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => out.push_str("&#13;"),
            '"' if attribute => out.push_str("&quot;"),
            '\t' if attribute => out.push_str("&#9;"),
            '\n' if attribute => out.push_str("&#10;"),
            c => out.push(c),
        }
    }
}

/// CSS の字句の読み手。
struct Css<'a> {
    text: &'a str,
    at: usize,
}

impl Css<'_> {
    fn peek(&self) -> Option<char> {
        self.text[self.at..].chars().next()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.at += c.len_utf8();
        Some(c)
    }

    fn eat(&mut self, prefix: &str) -> bool {
        let found = self.text[self.at..].starts_with(prefix);
        if found {
            self.at += prefix.len();
        }
        found
    }

    fn skip_space(&mut self) {
        while self.peek().is_some_and(|c| c.is_ascii_whitespace()) {
            self.next();
        }
    }

    /// `/*` の後ろから、注記の終わりの後ろまで進む。
    fn skip_comment(&mut self) {
        self.at = self.text[self.at..]
            .find("*/")
            .map_or(self.text.len(), |end| self.at + end + 2);
    }

    /// `\` の後ろの 1 字。
    fn escaped(&mut self) -> Option<char> {
        let c = self.next()?;
        let Some(mut value) = c.to_digit(16) else {
            return (!matches!(c, '\n' | '\r' | '\x0c')).then_some(c);
        };
        for _ in 0..5 {
            let Some(digit) = self.peek().and_then(|c| c.to_digit(16)) else {
                break;
            };
            self.next();
            value = value * 16 + digit;
        }
        if !self.eat("\r\n") && self.peek().is_some_and(|c| c.is_ascii_whitespace()) {
            self.next();
        }
        Some(
            char::from_u32(value)
                .filter(|c| *c != '\0')
                .unwrap_or('\u{fffd}'),
        )
    }

    /// 識別子を、エスケープを戻して読む。
    fn name(&mut self) -> String {
        let mut name = String::new();
        while let Some(c) = self.peek() {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || !c.is_ascii() {
                self.next();
                name.push(c);
            } else if c == '\\' {
                self.next();
                match self.escaped() {
                    Some(c) => name.push(c),
                    None => break,
                }
            } else {
                break;
            }
        }
        name
    }

    /// 開き引用符の後ろから、文字列の中身を読む。改行までに閉じなければ、そこで終わる。
    fn string(&mut self, quote: char) -> String {
        let mut out = String::new();
        while let Some(c) = self.peek() {
            if matches!(c, '\n' | '\r' | '\x0c') {
                break;
            }
            self.next();
            match c {
                c if c == quote => break,
                '\\' => out.extend(self.escaped()),
                c => out.push(c),
            }
        }
        out
    }

    /// `url(` の後ろから `)` の後ろまで読み、指す先を返す。引用符の形で、文字列の後ろに
    /// 空白と注記のほかの物があるか、`)` が無ければ `None`。
    fn url(&mut self) -> Option<String> {
        self.skip_space();
        let mut target = String::new();
        if let Some(quote @ ('"' | '\'')) = self.peek() {
            self.next();
            target = self.string(quote);
            let mut alone = true;
            loop {
                self.skip_space_and_comments();
                match self.next() {
                    Some(')') => break,
                    Some(c) => {
                        alone = false;
                        if matches!(c, '"' | '\'') {
                            self.string(c);
                        }
                    }
                    None => return None,
                }
            }
            alone.then_some(target)
        } else {
            while let Some(c) = self.next() {
                match c {
                    ')' => break,
                    '\\' => target.extend(self.escaped()),
                    c => target.push(c),
                }
            }
            Some(target)
        }
    }

    fn skip_space_and_comments(&mut self) {
        loop {
            self.skip_space();
            if !self.eat("/*") {
                break;
            }
            self.skip_comment();
        }
    }

    /// `@namespace` の後ろで、指すのが SVG・XLink・XHTML の名前なら、その `url()` を読み越す
    /// （名前であって読み込みではない）。ほかの形は何も進めず、いつもの見方に任せる。
    fn skip_namespace(&mut self) {
        let from = self.at;
        self.skip_space_and_comments();
        let mut name = self.name();
        if !name.eq_ignore_ascii_case("url") {
            self.skip_space_and_comments();
            name = self.name();
        }
        if name.eq_ignore_ascii_case("url")
            && self.eat("(")
            && self
                .url()
                .is_some_and(|url| [SVG_NAMESPACE, XLINK, XHTML].contains(&url.as_str()))
        {
            return;
        }
        self.at = from;
    }

    /// 文の終わりの `;` の後ろまで進む。
    fn skip_statement(&mut self) {
        while let Some(c) = self.next() {
            match c {
                ';' => break,
                '"' | '\'' => {
                    self.string(c);
                }
                '\\' => {
                    self.escaped();
                }
                '/' if self.eat("*") => self.skip_comment(),
                '(' => {
                    self.url();
                }
                _ => {}
            }
        }
    }
}

/// CSS の中の、外を読むものを潰す。`@import` は文ごと除き、`#…` でも安全な `data:` でもない
/// `url()` はどこも指さない参照にし、文字列で画像を指せる関数は、名前を変えて無効にする。
fn close_css(css: &str) -> Cow<'_, str> {
    let mut reader = Css { text: css, at: 0 };
    let mut out = String::new();
    let mut written = 0;
    while let Some(c) = reader.peek() {
        let start = reader.at;
        let replacement = match c {
            '/' if reader.eat("/*") => {
                reader.skip_comment();
                None
            }
            '"' | '\'' => {
                reader.next();
                reader.string(c);
                None
            }
            '@' => {
                reader.next();
                let name = reader.name();
                if name.eq_ignore_ascii_case("import") {
                    reader.skip_statement();
                    Some("")
                } else {
                    if name.eq_ignore_ascii_case("namespace") {
                        reader.skip_namespace();
                    }
                    None
                }
            }
            c if c.is_ascii_alphabetic() || matches!(c, '-' | '_' | '\\') || !c.is_ascii() => {
                let name = reader.name().to_ascii_lowercase();
                if reader.at == start {
                    reader.next();
                    None
                } else if !reader.eat("(") {
                    None
                } else if name == "url" {
                    let safe = reader.url().is_some_and(|target| {
                        let url = normalized(&target);
                        url.starts_with('#') || is_safe_data(&url)
                    });
                    (!safe).then_some(NOWHERE)
                } else if matches!(
                    name.as_str(),
                    "image-set"
                        | "-webkit-image-set"
                        | "image"
                        | "src"
                        | "cross-fade"
                        | "-webkit-cross-fade"
                ) {
                    Some("removed(")
                } else {
                    None
                }
            }
            _ => {
                reader.next();
                None
            }
        };
        if let Some(replacement) = replacement {
            out.push_str(&css[written..start]);
            out.push_str(replacement);
            written = reader.at;
        }
    }
    if written == 0 && out.is_empty() {
        Cow::Borrowed(css)
    } else {
        out.push_str(&css[written..]);
        Cow::Owned(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn css_keeps_only_local_references() {
        for kept in [
            "fill:url(#a)",
            "fill: url( '#a' ) red",
            "content:'url(http://x/)' /* url(http://x/) */",
            "stroke:red;d:path('M0 0')",
        ] {
            assert_eq!(close_css(kept), kept);
        }
        for (css, closed) in [
            ("fill:url(http://x/a.svg#p)", "fill:url(#removed)"),
            ("fill:URL( \"//x/a\" )", "fill:url(#removed)"),
            (r"fill:u\72l(a.png)", "fill:url(#removed)"),
            (r"fill:url(\68 ttp://x/)", "fill:url(#removed)"),
            (
                "fill:url(data:image/svg+xml,<svg/>#p)",
                "fill:url(#removed)",
            ),
            ("fill:url(data:image/png,<svg/>)", "fill:url(#removed)"),
            ("@import 'a.css';a{}", "a{}"),
            (r"@\69mport url(a.css) screen;a{}", "a{}"),
            ("a{b:image-set('a.png' 1x)}", "a{b:removed('a.png' 1x)}"),
        ] {
            assert_eq!(close_css(css), closed, "{css}");
        }
    }

    #[test]
    fn base64_reads_back() {
        for length in 0..10 {
            let bytes: Vec<u8> = (0..length)
                .map(|i: u8| i.wrapping_mul(37).wrapping_add(1))
                .collect();
            let mut url = String::from("data:;base64,");
            base64(&mut url, &bytes);
            assert_eq!(crate::data_url::decode(&url), Some(bytes));
        }
    }
}
