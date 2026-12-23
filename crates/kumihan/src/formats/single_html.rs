//! A single HTML file as a book.

use super::common::*;
use super::*;

/// Open a single HTML/XHTML file. `<style>` content becomes the
/// book stylesheet; scripts are never run (the layout parser
/// drops script bodies, as with EPUB).
#[cfg(feature = "web")]
pub(crate) fn open_html(path: &Path) -> Result<Book> {
    crate::book::guard(|| open_html_unguarded(path))
}

#[cfg(feature = "web")]
pub(crate) fn open_html_unguarded(path: &Path) -> Result<Book> {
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
pub(crate) fn parse_html_book(html: &str, title_hint: &str) -> Result<Book> {
    crate::book::guard(|| Ok(html_book(html, title_hint)))
}

/// The book [`Book::from_html`] returns, before the guard.
pub(crate) fn html_book(html: &str, title_hint: &str) -> Book {
    let lower = html.to_ascii_lowercase();
    let extract = |tag: &str| -> Option<String> {
        let open = format!("<{tag}");
        let at = lower.find(&open)?;
        let start = at + lower[at..].find('>')? + 1;
        let end = lower[start..].find(&format!("</{tag}>"))? + start;
        Some(html[start..end].to_string())
    };
    let title = extract("title")
        .map(|t| strip_tags(&t).trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| title_hint.to_string());
    let mut css = String::new();
    let mut rest = lower.as_str();
    let mut base = 0usize;
    while let Some(rel) = rest.find("<style") {
        let at = base + rel;
        let Some(tag_end) = lower[at..].find('>') else {
            break;
        };
        let start = at + tag_end + 1;
        let Some(end) = lower[start..].find("</style>") else {
            break;
        };
        if css.len() < 16 * 1024 * 1024 {
            css.push_str(&html[start..start + end]);
            css.push('\n');
        }
        base = start + end + 8;
        rest = &lower[base..];
    }
    let body = extract("body").unwrap_or_else(|| html.to_string());
    let vertical = lower.contains("vertical-rl") || lower.contains("vertical-lr");
    let mut book = Book {
        title: title.clone(),
        chapters: vec![chapter(
            "index.html",
            // 本文だけを取り出して包み直すので、`<html>`・`<body>` の言語は付け直す。
            wrap_xhtml_with_language(
                &title,
                &body,
                &language_attrs(html, &lower, "html"),
                &language_attrs(html, &lower, "body"),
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
        ..Book::default()
    };
    book.toc = heading_toc(&book, "index.html");
    book
}
