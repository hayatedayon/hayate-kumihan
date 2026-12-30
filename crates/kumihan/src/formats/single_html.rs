//! A single HTML file as a book.

use std::borrow::Cow;

use super::common::*;
use super::*;
use crate::book::{BookParts, Warnings, MAX_TOTAL_FONT_BYTES};
use crate::html::{
    attr_value, attributes, local_of, prepare, style_refs_prepared, tag_local_name, tag_qname,
    Allowance, Base, Gathered, Lexer, Node, Nodes, RubyEnds, StyleRef,
};

/// Open a single HTML/XHTML file. `<style>` content becomes the
/// book stylesheet; scripts are never run (the layout parser
/// drops script bodies, as with EPUB).
#[cfg(feature = "web")]
pub(crate) fn open_html(path: &Path) -> Result<BookParts> {
    crate::book::guard(|| open_html_unguarded(path))
}

#[cfg(feature = "web")]
pub(crate) fn open_html_unguarded(path: &Path) -> Result<BookParts> {
    let bytes = read_capped(path)?;
    // Honour a declared <meta charset> / http-equiv charset in
    // the first bytes; otherwise fall back to byte detection.
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(2048)]).to_ascii_lowercase();
    let declared = head.find("charset").and_then(|at| {
        let rest = &head[at + "charset".len()..];
        let rest = rest.trim_start_matches([' ', '\t', '=']);
        let rest = rest.trim_start_matches(['"', '\'']);
        let label: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            .collect();
        encoding_rs::Encoding::for_label(label.as_bytes())
    });
    let text = match declared {
        Some(encoding) => encoding.decode(&bytes).0.into_owned(),
        None => decode_text_bytes(&bytes),
    };
    parse_html_book(&text, &title_hint(path))
}

/// Convert one HTML document into a [`Book`]. `title_hint` names the book when the document has no title of its own.
pub(crate) fn parse_html_book(html: &str, title_hint: &str) -> Result<BookParts> {
    crate::book::guard(|| Ok(html_book(html, title_hint)))
}

/// 素の文字列を、1 章の XHTML にする。
pub(crate) fn text_xhtml(title: &str, text: &str) -> String {
    const OPEN: &str =
        "<pre style=\"white-space:pre-wrap;text-indent:0;margin:0;font-family:inherit\">";
    const CLOSE: &str = "</pre>";
    // 先に大きさを数え、本文の写しを作らずに章の XHTML を 1 つの文字列に書く。
    let len = OPEN.len() + CLOSE.len() + written_len(text);
    xhtml_document(title, "", "", len, |out| {
        out.push_str(OPEN);
        write_text(out, text);
        out.push_str(CLOSE);
    })
}

/// 素の文字列を章に書く形にしたときのバイト数。
fn written_len(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut len = bytes.len();
    // 短い区間を狭い型で足すと、まとめて数えられる。
    for chunk in bytes.chunks(64) {
        len += usize::from(chunk.iter().fold(0u16, |sum, &byte| {
            sum + u16::from(byte == b'&') * 4
                + u16::from((byte == b'<') | (byte == b'>')) * 3
                + u16::from(byte == b'"') * 5
                + u16::from((byte == b'\n') | (byte == b'\r')) * 4
        }));
    }
    // `\r\n` は改行 1 つで、`\r` は何も書かない。
    let pairs = bytes.windows(2).filter(|pair| pair == b"\r\n").count();
    len - pairs * 5
}

/// 素の文字列を章に書く形で `out` に足す。そのまま書ける区間は、まとめて写す。
fn write_text(out: &mut String, text: &str) {
    let bytes = text.as_bytes();
    let mut start = 0;
    for (number, chunk) in bytes.chunks(32).enumerate() {
        // 置き換える字の場所を、区間ごとにまとめて調べる。
        let mut found = 0u32;
        for (offset, &byte) in chunk.iter().enumerate() {
            let special = (byte == b'&')
                | (byte == b'<')
                | (byte == b'>')
                | (byte == b'"')
                | (byte == b'\n')
                | (byte == b'\r');
            found |= u32::from(special) << offset;
        }
        while found != 0 {
            let at = number * 32 + found.trailing_zeros() as usize;
            found &= found - 1;
            // 置き換える字はどれも ASCII なので、ほかの字の途中では切れない。
            out.push_str(&text[start..at]);
            match bytes[at] {
                b'\r' if bytes.get(at + 1) == Some(&b'\n') => {}
                b'\r' | b'\n' => out.push_str("<br/>"),
                byte => push_escaped(out, char::from(byte)),
            }
            start = at + 1;
        }
    }
    out.push_str(&text[start..]);
}

/// 普通の文字列を、字をそのまま本文にした 1 章の本にする。
///
/// 段落は 1 つで、改行は `<br/>`。行ごとに `<p>` に分けると、空の `<p>` は高さも本文の字も
/// 持たないので、空行が消える。`html_book` を通さないのは、本文に書かれた `vertical-rl` の
/// ような語で縦書きにしないため。
pub(crate) fn text_book(text: &str, title_hint: &str) -> Book {
    let xhtml = text_xhtml(title_hint, text);
    BookParts {
        title: title_hint.to_string(),
        chapters: vec![chapter("index.html", xhtml, 0)],
        page_progression: PageProgressionDirection::Ltr,
        metadata: Metadata {
            titles: vec![title_hint.to_string()],
            ..Metadata::default()
        },
        ..BookParts::default()
    }
    .into_book()
}

/// `<style>` の中身として本に持つ CSS の量の上限。
const MAX_HTML_CSS_BYTES: usize = 16 * 1024 * 1024;

/// 最初の `title` 要素の字。`svg` の中の `title` は図形の説明なので数えない。
fn document_title(cleaned: &str) -> Option<String> {
    let mut nodes = Nodes::new(cleaned);
    let mut svg = 0usize;
    loop {
        match nodes.next()? {
            Node::Open(open) if open.local() == "svg" && !open.self_closing => svg += 1,
            Node::Close(name) if local_of(&name) == "svg" => svg = svg.saturating_sub(1),
            Node::Open(open) if open.name == "title" && !open.self_closing && svg == 0 => break,
            _ => {}
        }
    }
    let mut title = Gathered::default();
    let ends = RubyEnds::new(nodes.source());
    for node in nodes {
        if matches!(&node, Node::Close(name) if name == "title") {
            return Some(title.label());
        }
        title.feed(&node, &ends);
    }
    None
}

/// `body` の開きタグの後ろから、最初の `body` の閉じタグの前まで。閉じタグを省いた文書は終わり
/// （`</html>` があればその前）まで。開きタグが無ければ `None`。
///
/// 本文は元の字から切り出す（CFI は章の要素を数えるので、下ごしらえで要素を除くと位置が動く）。
/// 閉じた `template` の中のタグは数えない。閉じない `template` は、下ごしらえと同じく除かない。
fn body_inner(html: &str) -> Option<&str> {
    let unclosed = unclosed_templates(html);
    let mut lexer = Lexer::new(html);
    let mut templates = 0usize;
    let mut start = None;
    // 閉じない引用符などがタグの中に飲んだ `</body` と、`</html>` の位置。
    let mut swallowed = None;
    let mut root_end = None;
    while let Some(lexeme) = lexer.next_lexeme() {
        let Some(tag) = lexer.body(&lexeme) else {
            continue;
        };
        let closing = tag.starts_with('/');
        if is_template(tag) {
            if closing {
                templates = templates.saturating_sub(1);
            } else if unclosed.binary_search(&lexeme.start).is_err()
                && !tag.trim_end().ends_with('/')
            {
                templates += 1;
            }
        }
        if templates > 0 {
            continue;
        }
        let name = tag_local_name(tag);
        match start {
            None if name == "body" && !closing => start = Some(lexeme.end),
            Some(start) if name == "body" && closing => return Some(&html[start..lexeme.start]),
            Some(_) => {
                if name == "html" && closing {
                    root_end.get_or_insert(lexeme.start);
                }
                if swallowed.is_none() {
                    swallowed = html.as_bytes()[lexeme.start..lexeme.end]
                        .windows(6)
                        .position(|w| w.eq_ignore_ascii_case(b"</body"))
                        .map(|at| lexeme.start + at);
                }
            }
            None => {}
        }
    }
    Some(&html[start?..swallowed.or(root_end).unwrap_or(html.len())])
}

/// 本の外を指す `<base>` をリンクにだけ当てる。`<a>` の行き先を書き換え、本文に書いた `<base>` は
/// 除く（章を読むときに、画像などに当たらないように）。
fn based_links(body: &str, base: &Base, left: &mut Allowance) -> String {
    let mut out = String::with_capacity(body.len());
    let mut written = 0;
    let mut lexer = Lexer::new(body);
    while let Some(lexeme) = lexer.next_lexeme() {
        let Some(tag) = lexer.body(&lexeme) else {
            continue;
        };
        if tag.starts_with('/') {
            continue;
        }
        match tag_local_name(tag).as_ref() {
            "base" => {
                out.push_str(&body[written..lexeme.start]);
                written = lexeme.end;
            }
            "a" => {
                for attr in attributes(tag).filter(|a| a.usable) {
                    if !attr.name.eq_ignore_ascii_case("href")
                        && !attr.name.eq_ignore_ascii_case("xlink:href")
                    {
                        continue;
                    }
                    let value = attr_value(attr.value);
                    let Cow::Owned(changed) = base.attr_link_within(&value, left) else {
                        continue;
                    };
                    let from = attr.value.as_ptr() as usize - body.as_ptr() as usize;
                    let quoted = matches!(body.as_bytes()[from - 1], b'"' | b'\'');
                    let quote = if quoted { "" } else { "\"" };
                    out.push_str(&body[written..from]);
                    out.extend([quote, &escape_html(&changed), quote]);
                    written = from + attr.value.len();
                }
            }
            _ => {}
        }
    }
    out.push_str(&body[written..]);
    out
}

/// 下ごしらえが除く `template` の開きタグか。
fn is_template(tag: &str) -> bool {
    let (prefix, local) = tag_qname(tag);
    prefix.is_none() && local == "template"
}

/// 閉じタグの無い `template` の開きタグの位置（前から順）。
fn unclosed_templates(html: &str) -> Vec<usize> {
    let mut open = Vec::new();
    let mut lexer = Lexer::new(html);
    while let Some(lexeme) = lexer.next_lexeme() {
        let Some(tag) = lexer.body(&lexeme) else {
            continue;
        };
        if !is_template(tag) {
            continue;
        }
        if tag.starts_with('/') {
            open.pop();
        } else if !tag.trim_end().ends_with('/') {
            open.push(lexeme.start);
        }
    }
    open
}

/// The book [`Book::from_html`] returns, before the guard.
pub(crate) fn html_book(html: &str, title_hint: &str) -> BookParts {
    let lower = html.to_ascii_lowercase();
    // 題・CSS・言語は、本文の読みと同じ下ごしらえを通した同じ字から読む。
    let cleaned = prepare(html);
    let title = document_title(&cleaned)
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| title_hint.to_string());
    // 本文だけを取り出して章を作るので、`<base>` はここで読む。保存した頁の本の外を指す `<base>` は、
    // 横に保存した画像や字体には使わず、リンクにだけ当てる。
    let found = style_refs_prepared("index.html", &cleaned, usize::MAX);
    let (styles, base) = (found.refs, found.base);
    let mut left = Allowance::new(html.len());
    let mut base_left_out = base == Some(Base::LeftOut);
    let (inside, outside) = match base {
        Some(base @ Base::Inside(_)) => (Some(base), None),
        base => (None, base),
    };
    let mut css = String::new();
    let mut css_left_out = false;
    let mut data_fonts = crate::chapter_fonts::DataFonts::new(0, MAX_TOTAL_FONT_BYTES);
    for style in styles {
        // 指す先のファイルは読まないので、`<style>` の中身だけを使う。
        let StyleRef::Inline { css: sheet, media } = style else {
            continue;
        };
        if css.len() >= MAX_HTML_CSS_BYTES {
            css_left_out = true;
            break;
        }
        let mut sheet = sheet;
        data_fonts.take("index.html", &mut sheet);
        if let Some(base) = &inside {
            sheet = base.css_within(&sheet, &mut left).into_owned();
        }
        match media.as_deref().map(str::trim) {
            Some(media) if !media.is_empty() => {
                css.push_str(&format!("@media {media} {{\n{sheet}\n}}\n"));
            }
            _ => {
                css.push_str(&sheet);
                css.push('\n');
            }
        }
    }
    let mut fonts = std::collections::HashMap::new();
    let mut warnings = Warnings::default();
    data_fonts.add_to(&mut fonts, &mut warnings);
    if css_left_out {
        warnings.push(
            BookWarningKind::LimitReached(crate::Limit::CssBytes),
            Some("index.html"),
        );
    }
    // 字体の登録は `css_files` の宣言を読む。章の名前とは別の名前にする。
    // 読めない字体の宣言も、その family を無い family にするので残す。
    let css_files = if fonts.is_empty() && !crate::book::prepare::may_declare_fonts(&css) {
        Vec::new()
    } else {
        vec![("index.css".to_string(), css.clone())]
    };
    let mut body = body_inner(html).unwrap_or(html).to_string();
    if let Some(base) = &outside {
        body = based_links(&body, base, &mut left);
    }
    base_left_out |= left.used_up;
    if base_left_out {
        warnings.push(
            BookWarningKind::LimitReached(crate::Limit::BaseReferences),
            None,
        );
    }
    let vertical = lower.contains("vertical-rl") || lower.contains("vertical-lr");
    let mut xhtml = wrap_xhtml_with_language(
        &title,
        &body,
        &language_attrs(&cleaned, "html"),
        &language_attrs(&cleaned, "body"),
    );
    if let Some(Base::Inside(dir)) = &inside {
        let tag = format!("<head><base href=\"{}\"/>", escape_html(dir));
        xhtml = xhtml.replacen("<head>", &tag, 1);
    }
    let mut book = BookParts {
        title: title.clone(),
        chapters: vec![chapter(
            "index.html",
            // 本文だけを取り出して包み直すので、`<html>`・`<body>` の言語は付け直す。
            xhtml,
            0,
        )],
        vertical,
        page_progression: if vertical {
            PageProgressionDirection::Rtl
        } else {
            PageProgressionDirection::Ltr
        },
        css,
        css_files,
        fonts,
        warnings: warnings.0,
        metadata: Metadata {
            titles: vec![title],
            ..Metadata::default()
        },
        ..BookParts::default()
    };
    book.toc = heading_toc(&book.chapters, "index.html");
    crate::html::warn_pictures_not_in_book(&mut book);
    book
}

#[cfg(test)]
mod text_tests {
    use super::text_xhtml;

    #[test]
    fn plain_text_is_written_the_same_wherever_the_replaced_characters_fall() {
        // 区間の境の前後に、置き換える字と `\r\n` が来るようにずらす。
        for padding in 0..70 {
            for piece in ["&", "<", ">", "\"", "\n", "\r", "\r\n", "\n\r", "字\r\n&<"] {
                let text = format!("{}{piece}{}{piece}", "a".repeat(padding), "字".repeat(3));
                let expected = text
                    .replace("\r\n", "\n")
                    .replace('\r', "\n")
                    .replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;")
                    .replace('"', "&quot;")
                    .replace('\n', "<br/>");
                let written = text_xhtml("", &text);
                let body = written
                    .split_once("font-family:inherit\">")
                    .and_then(|(_, rest)| rest.split_once("</pre>"))
                    .map(|(body, _)| body);
                assert_eq!(body, Some(expected.as_str()), "{text:?}");
                assert_eq!(written.capacity(), written.len(), "{text:?}");
            }
        }
    }
}
