//! A single HTML file as a book.

use super::common::*;
use super::*;
use crate::book::BookParts;
use crate::html::{
    local_of, prepare, style_refs_prepared, tag_local_name, tag_qname, Gathered, Lexer, Node,
    Nodes, RubyEnds, StyleRef,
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
    // 本文の写しを作らず、1 回のなめで章の XHTML の中身を書く。
    let mut body = String::with_capacity(text.len() + 64);
    body.push_str(
        "<pre style=\"white-space:pre-wrap;text-indent:0;margin:0;font-family:inherit\">",
    );
    let mut rest = text.chars().peekable();
    while let Some(c) = rest.next() {
        match c {
            '\r' if rest.peek() == Some(&'\n') => {}
            '\r' | '\n' => body.push_str("<br/>"),
            c => push_escaped(&mut body, c),
        }
    }
    body.push_str("</pre>");
    wrap_xhtml(title, &body)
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
    let mut css = String::new();
    for style in style_refs_prepared(&cleaned, usize::MAX) {
        // 指す先のファイルは読まないので、`<style>` の中身だけを使う。
        let StyleRef::Inline { css: sheet, media } = style else {
            continue;
        };
        if css.len() >= MAX_HTML_CSS_BYTES {
            break;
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
    let body = body_inner(html).unwrap_or(html).to_string();
    let vertical = lower.contains("vertical-rl") || lower.contains("vertical-lr");
    let mut book = BookParts {
        title: title.clone(),
        chapters: vec![chapter(
            "index.html",
            // 本文だけを取り出して包み直すので、`<html>`・`<body>` の言語は付け直す。
            wrap_xhtml_with_language(
                &title,
                &body,
                &language_attrs(&cleaned, "html"),
                &language_attrs(&cleaned, "body"),
            ),
            0,
        )],
        vertical,
        page_progression: if vertical {
            PageProgressionDirection::Rtl
        } else {
            PageProgressionDirection::Ltr
        },
        css,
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
