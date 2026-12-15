//! Additional book formats beyond EPUB: single HTML, Markdown,
//! FB2, PalmDOC PDB, and plain ZIP (Aozora text with illustrations, or comic
//! images) using the same ZIP discrimination as Hayate Reader.
//!
//! Everything converts into the same [`Book`] shape (chapters of
//! XHTML), so layout/search/CFI/annotations work unchanged.
//! MOBI/AZW3 ([`open_mobi`], a PalmDB container with its own compression
//! and index records) is opened here too.

// Every way to open a book other than `Engine::open_book`, in one place. The
// engine registers the embedded fonts of a book from any of them when it
// first lays the book out.
pub use crate::aozora::{decode_text_bytes, open_aozora, parse_aozora_text};
pub use crate::documents::{open_docx, open_odt, open_rtf, open_xps};
pub use crate::epub::{list_renditions, open_epub_bytes, open_with_options};
use crate::epub::{Book, Chapter, Error, Metadata, PageProgressionDirection, Result, TocEntry};
pub use crate::kfx::{open_kfx, parse_kfx_book};
use crate::location::CharOffset;
pub use crate::mobi::{open_mobi, parse_mobi_book};
pub use crate::pdf::{open_pdf, parse_pdf_book};
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
/// 大きさの上限は、PDB をパスで開くときもメモリの bytes で開くときも同じにする。
const MAX_PDB_FILE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_ZIP_ENTRIES: usize = 10_000;
const MAX_IMAGE_BYTES: usize = 64 * 1024 * 1024;
const MAX_TOTAL_IMAGE_BYTES: usize = 768 * 1024 * 1024;
const MAX_CHAPTERS: usize = 5_000;

/// `path` が単一ファイルのテキストの本（青空文庫のテキスト・HTML・Markdown・FB2）の
/// 拡張子で、大きさが `max_text_bytes`（と `MAX_FILE_BYTES`）を超えていたら、開く前に断る。
/// `Engine::open_bytes` が bytes に掛けているのと同じ上限を、パスで開くときにも掛ける。
pub(crate) fn check_text_book_size(path: &Path, max_text_bytes: u64) -> Result<()> {
    let is_text = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .is_some_and(|e| {
            matches!(
                e.as_str(),
                "txt" | "text" | "html" | "htm" | "xhtml" | "md" | "markdown" | "fb2"
            )
        });
    if !is_text {
        return Ok(());
    }
    // 大きさが読めないときは、開く側が同じ失敗を正しい種類で返す。
    match std::fs::metadata(path) {
        Ok(meta) if meta.len() > max_text_bytes.min(MAX_FILE_BYTES) => {
            Err(Error::limit_exceeded("file size"))
        }
        _ => Ok(()),
    }
}

fn read_capped(path: &Path) -> Result<Vec<u8>> {
    let metadata = std::fs::metadata(path)?;
    if metadata.len() > MAX_FILE_BYTES {
        return Err(Error::limit_exceeded("file size"));
    }
    let bytes = std::fs::read(path)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(Error::limit_exceeded("file size"));
    }
    Ok(bytes)
}

/// The format of a book held in memory, for [`Engine::open_bytes`].
///
/// A file path says its format by its extension; bytes in memory do not,
/// so the caller says it.
///
/// [`Engine::open_bytes`]: crate::Engine::open_bytes
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Format {
    /// EPUB (a zip with `META-INF/container.xml`).
    Epub,
    /// Aozora Bunko text, in any encoding [`decode_text_bytes`] knows.
    Aozora,
    /// A single HTML document.
    Html,
    /// A single Markdown document.
    Markdown,
    /// FictionBook 2.
    Fb2,
    /// MOBI, AZW and AZW3.
    Mobi,
    /// KFX.
    Kfx,
    /// PalmDOC (PDB).
    Pdb,
    /// PDF.
    Pdf,
}

/// Open a book from bytes in memory. See [`Engine::open_bytes`].
///
/// [`Engine::open_bytes`]: crate::Engine::open_bytes
pub fn open_bytes(bytes: &[u8], format: Format) -> Result<Book> {
    open_bytes_within(bytes, format, MAX_FILE_BYTES)
}

/// [`open_bytes`] with a stricter limit on single-file text books.
pub(crate) fn open_bytes_within(bytes: &[u8], format: Format, max_text_bytes: u64) -> Result<Book> {
    const NO_TITLE: &str = "無題";
    let text_limit = |bytes: &[u8]| {
        if bytes.len() as u64 > max_text_bytes.min(MAX_FILE_BYTES) {
            Err(Error::limit_exceeded("file size"))
        } else {
            Ok(())
        }
    };
    crate::epub::guard(|| match format {
        Format::Epub => open_epub_bytes(bytes, &crate::OpenOptions::default()),
        Format::Aozora => {
            text_limit(bytes)?;
            Ok(parse_aozora_text(&decode_text_bytes(bytes), None))
        }
        Format::Html => {
            text_limit(bytes)?;
            Ok(parse_html_book(&decode_text_bytes(bytes), NO_TITLE))
        }
        Format::Markdown => {
            text_limit(bytes)?;
            Ok(parse_markdown_book(&decode_text_bytes(bytes), NO_TITLE))
        }
        Format::Fb2 => {
            text_limit(bytes)?;
            Ok(parse_fb2_book(&fb2_text(bytes), NO_TITLE))
        }
        Format::Mobi => parse_mobi_book(bytes, NO_TITLE),
        Format::Kfx => parse_kfx_book(bytes),
        Format::Pdb => {
            if bytes.len() as u64 > MAX_PDB_FILE_BYTES {
                return Err(Error::limit_exceeded("pdb file size"));
            }
            parse_pdb_book(bytes, NO_TITLE)
        }
        Format::Pdf => {
            // feature `pdf` を外したビルドでは、`parse_pdf_book` が `Unsupported` を返す。
            #[cfg(feature = "pdf")]
            if bytes.len() as u64 > crate::pdf::MAX_PDF_BYTES {
                return Err(Error::limit_exceeded("pdf file bytes"));
            }
            parse_pdf_book(bytes, Path::new(""))
        }
    })
}

fn title_hint(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "無題".to_string())
}

pub(crate) fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

fn chapter(href: &str, xhtml: String, spine_index: usize) -> Chapter {
    Chapter {
        href: href.to_string(),
        xhtml,
        linear: true,
        spine_index,
        idref: None,
        semantic_types: Vec::new(),
    }
}

fn wrap_xhtml(title: &str, body: &str) -> String {
    format!(
"<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>{}</title></head><body>{}</body></html>",
escape_html(title),
body
)
}

/// The most bytes of chapter text that looking up heading offsets may read
/// over a whole chapter. Looking up one heading reads up to its text, or all
/// the rest of the chapter when the text is not there (a heading with ruby
/// reads differently from the plain text), so many headings that are not found
/// add up to the headings × the chapter. After this many bytes, headings that
/// come later get no offset (256 MiB: a book of 100,000 characters with 1,000 such
/// headings reads 100 MB of it).
const MAX_HEADING_SCAN_BYTES: usize = 1 << 28;

/// Finds the headings of one chapter in its plain text, one after the other:
/// each heading is searched for from the end of the one found before.
struct HeadingFinder<'a> {
    plain: &'a str,
    /// Where the next search starts, in bytes and in characters.
    from_byte: usize,
    from_char: usize,
    /// What may still be read.
    budget: usize,
}

impl<'a> HeadingFinder<'a> {
    fn new(plain: &'a str) -> Self {
        Self::with_budget(plain, MAX_HEADING_SCAN_BYTES)
    }

    fn with_budget(plain: &'a str, budget: usize) -> Self {
        Self {
            plain,
            from_byte: 0,
            from_char: 0,
            budget,
        }
    }

    /// The character offset of the first `label` at or after the end of the
    /// previous one found, or `None`. A heading that is not found does not move
    /// the start.
    fn find(&mut self, label: &str) -> Option<usize> {
        let rest = &self.plain[self.from_byte..];
        // Read no more than what is left of the budget.
        let mut window = rest.len().min(self.budget);
        while !rest.is_char_boundary(window) {
            window -= 1;
        }
        let hit = rest[..window].find(label);
        // `find` has read the text up to the match, or all of the window.
        let read = hit.map_or(window, |at| at + label.len());
        self.budget -= read.min(self.budget);
        if hit.is_none() && window < rest.len() {
            // The budget ran out before the end: nothing is searched any more.
            self.budget = 0;
        }
        let at = hit?;
        // Both sides are UTF-8, so a match always starts on a character boundary.
        let offset = self.from_char + rest[..at].chars().count();
        self.from_byte += at + label.len();
        self.from_char = offset + label.chars().count();
        Some(offset)
    }
}

/// TOC from h1-h3 headings in one chapter, offsets resolved
/// sequentially against the chapter plain text.
pub(crate) fn heading_toc(book: &Book, href: &str) -> Vec<TocEntry> {
    let mut toc = Vec::new();
    let Some(chapter) = book.chapters.first() else {
        return toc;
    };
    let plain = crate::epub::chapter_plain_text(chapter);
    let mut finder = HeadingFinder::new(&plain);
    let lower = chapter.xhtml.to_ascii_lowercase();
    let mut pos = 0usize;
    while pos < lower.len() && toc.len() < 10_000 {
        let Some(rel) = lower[pos..].find("<h") else {
            break;
        };
        let at = pos + rel;
        let level = lower[at + 2..].chars().next().and_then(|c| c.to_digit(10));
        let Some(level) = level.filter(|l| (1..=3).contains(l)) else {
            pos = at + 2;
            continue;
        };
        let Some(tag_end) = chapter.xhtml[at..].find('>') else {
            break;
        };
        let inner_start = at + tag_end + 1;
        let close = format!("</h{level}>");
        let Some(close_at) = lower[inner_start..].find(&close) else {
            break;
        };
        let inner = &chapter.xhtml[inner_start..inner_start + close_at];
        let label = strip_tags(inner).trim().to_string();
        pos = inner_start + close_at + close.len();
        if label.is_empty() {
            continue;
        }
        let offset = finder.find(&label);
        toc.push(TocEntry {
            label,
            href: href.to_string(),
            fragment: None,
            level: (level - 1) as usize,
            chapter_index: Some(0),
            char_offset: offset.map(CharOffset),
            epub_type: None,
        });
    }
    toc
}

pub(crate) fn strip_tags(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    decode_entities(&out)
}

pub(crate) fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        let Some(end) = after.find(';').filter(|e| *e <= 12) else {
            out.push('&');
            rest = &after[1..];
            continue;
        };
        let entity = &after[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{00a0}'),
            _ => entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match decoded {
            Some(c) => out.push(c),
            None => out.push_str(&after[..=end]),
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

// ---------- single HTML ----------

/// Open a single HTML/XHTML file. `<style>` content becomes the
/// book stylesheet; scripts are never run (the layout parser
/// drops script bodies, as with EPUB).
pub fn open_html(path: &Path) -> Result<Book> {
    crate::epub::guard(|| open_html_unguarded(path))
}

fn open_html_unguarded(path: &Path) -> Result<Book> {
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
    Ok(parse_html_book(&text, &title_hint(path)))
}

/// Convert one HTML document into a [`Book`]. `title_hint` names the book when the document has no title of its own.
pub fn parse_html_book(html: &str, title_hint: &str) -> Book {
    crate::epub::guarded_default(|| {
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
            chapters: vec![chapter("index.html", wrap_xhtml(&title, &body), 0)],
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
    })
}

// ---------- Markdown ----------

/// Open a Markdown file as a book.
pub fn open_markdown(path: &Path) -> Result<Book> {
    crate::epub::guard(|| open_markdown_unguarded(path))
}

fn open_markdown_unguarded(path: &Path) -> Result<Book> {
    let text = decode_text_bytes(&read_capped(path)?);
    Ok(parse_markdown_book(&text, &title_hint(path)))
}

/// Markdown subset: front matter (title/author), ATX headings,
/// paragraphs, lists, blockquotes, fenced code, tables, hr, and
/// inline emphasis/code/links/images. Raw HTML lines pass through.
pub fn parse_markdown_book(markdown: &str, title_hint: &str) -> Book {
    crate::epub::guarded_default(|| {
        let mut title: Option<String> = None;
        let mut author: Option<String> = None;
        let mut lines: Vec<&str> = markdown.lines().collect();
        if lines.first().map(|l| l.trim()) == Some("---") {
            if let Some(end) = lines[1..].iter().position(|l| l.trim() == "---") {
                for line in &lines[1..=end] {
                    if let Some((key, value)) = line.split_once(':') {
                        let value = value.trim().trim_matches('"').trim_matches('\'');
                        match key.trim() {
                            "title" => title = Some(value.to_string()),
                            "author" | "creator" => author = Some(value.to_string()),
                            _ => {}
                        }
                    }
                }
                lines = lines[end + 2..].to_vec();
            }
        }
        let mut body = String::new();
        let mut i = 0usize;
        let mut paragraph: Vec<String> = Vec::new();
        let flush = |body: &mut String, paragraph: &mut Vec<String>| {
            if !paragraph.is_empty() {
                body.push_str(&format!("<p>{}</p>", md_inline(&paragraph.join(" "))));
                paragraph.clear();
            }
        };
        while i < lines.len() {
            let line = lines[i];
            let trimmed = line.trim();
            if let Some(fence) = trimmed.strip_prefix("```") {
                flush(&mut body, &mut paragraph);
                let _ = fence;
                let mut code = String::new();
                i += 1;
                while i < lines.len() && !lines[i].trim_start().starts_with("```") {
                    code.push_str(lines[i]);
                    code.push('\n');
                    i += 1;
                }
                body.push_str(&format!("<pre>{}</pre>", escape_html(&code)));
            } else if trimmed.is_empty() {
                flush(&mut body, &mut paragraph);
            } else if let Some(level) = atx_level(trimmed) {
                flush(&mut body, &mut paragraph);
                let text = trimmed[level + 1..].trim().trim_end_matches('#').trim();
                if level == 1 && title.is_none() {
                    title = Some(strip_md_inline(text));
                }
                body.push_str(&format!("<h{level}>{}</h{level}>", md_inline(text)));
            } else if matches!(trimmed, "---" | "***" | "___") {
                flush(&mut body, &mut paragraph);
                body.push_str("<hr/>");
            } else if trimmed.starts_with('>') {
                flush(&mut body, &mut paragraph);
                let mut quote = Vec::new();
                while i < lines.len() && lines[i].trim_start().starts_with('>') {
                    quote.push(
                        lines[i]
                            .trim_start()
                            .trim_start_matches('>')
                            .trim()
                            .to_string(),
                    );
                    i += 1;
                }
                i -= 1;
                body.push_str(&format!(
                    "<blockquote><p>{}</p></blockquote>",
                    md_inline(&quote.join(" "))
                ));
            } else if is_list_item(trimmed).is_some() {
                flush(&mut body, &mut paragraph);
                let ordered = is_list_item(trimmed) == Some(true);
                let tag = if ordered { "ol" } else { "ul" };
                body.push_str(&format!("<{tag}>"));
                while i < lines.len() {
                    let item = lines[i].trim();
                    match is_list_item(item) {
                        Some(o) if o == ordered => {
                            let text = item
                                .split_once(|c: char| c.is_whitespace())
                                .map(|(_, rest)| rest.trim())
                                .unwrap_or("");
                            let text = text
                                .strip_prefix("[] ")
                                .or_else(|| text.strip_prefix("[x] "))
                                .unwrap_or(text);
                            body.push_str(&format!("<li>{}</li>", md_inline(text)));
                            i += 1;
                        }
                        _ => break,
                    }
                }
                i -= 1;
                body.push_str(&format!("</{tag}>"));
            } else if trimmed.starts_with('|') && trimmed.ends_with('|') {
                flush(&mut body, &mut paragraph);
                let mut rows: Vec<Vec<String>> = Vec::new();
                while i < lines.len() && lines[i].trim().starts_with('|') {
                    let cells: Vec<String> = lines[i]
                        .trim()
                        .trim_matches('|')
                        .split('|')
                        .map(|c| c.trim().to_string())
                        .collect();
                    if !cells
                        .iter()
                        .all(|c| c.chars().all(|ch| matches!(ch, '-' | ':' | ' ')))
                    {
                        rows.push(cells);
                    }
                    i += 1;
                }
                i -= 1;
                body.push_str("<table>");
                for (r, row) in rows.iter().enumerate() {
                    body.push_str("<tr>");
                    let cell_tag = if r == 0 { "th" } else { "td" };
                    for cell in row {
                        body.push_str(&format!("<{cell_tag}>{}</{cell_tag}>", md_inline(cell)));
                    }
                    body.push_str("</tr>");
                }
                body.push_str("</table>");
            } else if trimmed.starts_with('<') {
                flush(&mut body, &mut paragraph);
                body.push_str(trimmed);
            } else {
                paragraph.push(trimmed.to_string());
            }
            i += 1;
        }
        flush(&mut body, &mut paragraph);
        let title = title.unwrap_or_else(|| title_hint.to_string());
        let mut book = Book {
            title: title.clone(),
            chapters: vec![chapter("index.md", wrap_xhtml(&title, &body), 0)],
            metadata: Metadata {
                titles: vec![title],
                creators: author.into_iter().collect(),
                ..Metadata::default()
            },
            ..Book::default()
        };
        book.toc = heading_toc(&book, "index.md");
        book
    })
}

fn atx_level(line: &str) -> Option<usize> {
    let level = line.chars().take_while(|c| *c == '#').count();
    (1..=6)
        .contains(&level)
        .then(|| line[level..].starts_with(' ').then_some(level))
        .flatten()
}

fn is_list_item(line: &str) -> Option<bool> {
    if line.starts_with("- ") || line.starts_with("* ") || line.starts_with("+ ") {
        return Some(false);
    }
    let digits: String = line.chars().take_while(|c| c.is_ascii_digit()).collect();
    if !digits.is_empty() && line[digits.len()..].starts_with(". ") {
        return Some(true);
    }
    None
}

fn strip_md_inline(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(c, '*' | '_' | '`'))
        .collect()
}

fn md_inline(text: &str) -> String {
    // Images and links first (on raw text), then escape the rest
    // in segments so generated tags survive.
    let mut out = String::new();
    let mut rest = text;
    loop {
        let image_at = rest.find("![");
        let link_at = rest.find('[');
        let (at, is_image) = match (image_at, link_at) {
            (Some(a), Some(b)) if a <= b => (a, true),
            (Some(a), None) => (a, true),
            (_, Some(b)) => (b, false),
            _ => break,
        };
        let label_start = at + if is_image { 2 } else { 1 };
        let Some(label_end) = rest[label_start..].find("](") else {
            break;
        };
        let label = &rest[label_start..label_start + label_end];
        let url_start = label_start + label_end + 2;
        let Some(url_end) = rest[url_start..].find(')') else {
            break;
        };
        let url = rest[url_start..url_start + url_end].trim();
        out.push_str(&md_emphasis(&rest[..at]));
        if is_image {
            out.push_str(&format!(
                "<img src=\"{}\" alt=\"{}\"/>",
                escape_html(url),
                escape_html(label)
            ));
        } else {
            out.push_str(&format!(
                "<a href=\"{}\">{}</a>",
                escape_html(url),
                md_emphasis(label)
            ));
        }
        rest = &rest[url_start + url_end + 1..];
    }
    out.push_str(&md_emphasis(rest));
    out
}

fn md_emphasis(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    loop {
        let candidates = [
            ("**", "strong"),
            ("__", "strong"),
            ("~~", "s"),
            ("*", "em"),
            ("_", "em"),
            ("`", "code"),
        ];
        let mut best: Option<(usize, &'static str, &'static str)> = None;
        for (marker, tag) in candidates {
            if let Some(at) = rest.find(marker) {
                if best.is_none_or(|(b, _, _)| at < b) {
                    best = Some((at, marker, tag));
                }
            }
        }
        let Some((at, marker, tag)) = best else { break };
        let inner_start = at + marker.len();
        let Some(inner_end) = rest[inner_start..].find(marker) else {
            break;
        };
        if inner_end == 0 {
            break;
        }
        out.push_str(&escape_html(&rest[..at]));
        out.push_str(&format!(
            "<{tag}>{}</{tag}>",
            escape_html(&rest[inner_start..inner_start + inner_end])
        ));
        rest = &rest[inner_start + inner_end + marker.len()..];
    }
    out.push_str(&escape_html(rest));
    out
}

// ---------- FB2 ----------

/// Open a FictionBook 2 (`.fb2`) file.
pub fn open_fb2(path: &Path) -> Result<Book> {
    crate::epub::guard(|| open_fb2_unguarded(path))
}

fn open_fb2_unguarded(path: &Path) -> Result<Book> {
    let bytes = read_capped(path)?;
    Ok(parse_fb2_book(&fb2_text(&bytes), &title_hint(path)))
}

/// FB2 declares its encoding in the XML prolog; honour the common ones,
/// else fall back to the text decoder.
fn fb2_text(bytes: &[u8]) -> String {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(256)]).to_ascii_lowercase();
    if head.contains("windows-1251") {
        encoding_rs::WINDOWS_1251.decode(bytes).0.into_owned()
    } else if head.contains("iso-8859-1") || head.contains("windows-1252") {
        encoding_rs::WINDOWS_1252.decode(bytes).0.into_owned()
    } else {
        decode_text_bytes(bytes)
    }
}

/// FictionBook 2 subset: title-info metadata, body sections as
/// chapters, paragraphs/subtitles/empty lines, emphasis/strong/
/// links, inline images and the coverpage binary.
pub fn parse_fb2_book(xml: &str, title_hint: &str) -> Book {
    crate::epub::guarded_default(|| {
        use quick_xml::events::Event;
        let mut reader = quick_xml::Reader::from_str(xml);
        let mut title = String::new();
        let mut authors: Vec<String> = Vec::new();
        let mut language = None;
        let mut binaries: HashMap<String, Vec<u8>> = HashMap::new();
        let mut cover_id: Option<String> = None;
        let mut chapters: Vec<Chapter> = Vec::new();
        let mut toc: Vec<TocEntry> = Vec::new();

        let mut stack: Vec<String> = Vec::new();
        let mut capture: Option<String> = None;
        let mut author_parts: Vec<String> = Vec::new();
        let mut section_depth = 0usize;
        let mut section_html = String::new();
        let mut section_title = String::new();
        let mut in_section_title = false;
        let mut binary_id: Option<String> = None;
        let mut binary_text = String::new();
        let mut paragraph: Option<String> = None;

        let finish_section = |chapters: &mut Vec<Chapter>,
                              toc: &mut Vec<TocEntry>,
                              html: &mut String,
                              sec_title: &mut String| {
            if html.trim().is_empty() && sec_title.trim().is_empty() {
                return;
            }
            if chapters.len() >= MAX_CHAPTERS {
                return;
            }
            let index = chapters.len();
            let heading = if sec_title.trim().is_empty() {
                String::new()
            } else {
                format!("<h2>{}</h2>", escape_html(sec_title.trim()))
            };
            chapters.push(chapter(
                &format!("section{index}.xhtml"),
                wrap_xhtml(sec_title.trim(), &format!("{heading}{html}")),
                index,
            ));
            if !sec_title.trim().is_empty() {
                toc.push(TocEntry {
                    label: sec_title.trim().to_string(),
                    href: format!("section{index}.xhtml"),
                    fragment: None,
                    level: 0,
                    chapter_index: Some(index),
                    char_offset: Some(CharOffset(0)),
                    epub_type: None,
                });
            }
            html.clear();
            sec_title.clear();
        };

        loop {
            match reader.read_event() {
                Ok(Event::Start(e)) => {
                    let name = e.name().as_ref().to_string();
                    stack.push(name.clone());
                    match name.as_str() {
                        "book-title" | "lang" | "first-name" | "middle-name" | "last-name"
                        | "nickname" => capture = Some(name.clone()),
                        "author" if stack.iter().any(|s| s == "title-info") => author_parts.clear(),
                        "section" => {
                            if section_depth == 0 {
                                section_html.clear();
                                section_title.clear();
                            }
                            section_depth += 1;
                        }
                        "title" if section_depth > 0 => in_section_title = true,
                        "p" | "subtitle" if section_depth > 0 && !in_section_title => {
                            paragraph = Some(String::new())
                        }
                        "emphasis" => {
                            if let Some(p) = &mut paragraph {
                                p.push_str("<em>")
                            }
                        }
                        "strong" => {
                            if let Some(p) = &mut paragraph {
                                p.push_str("<strong>")
                            }
                        }
                        "a" => {
                            if let Some(p) = &mut paragraph {
                                let href = e
                                    .attributes()
                                    .flatten()
                                    .find(|a| a.key.as_ref().ends_with("href"))
                                    .map(|a| a.value.clone().into_owned())
                                    .unwrap_or_default();
                                p.push_str(&format!("<a href=\"{}\">", escape_html(&href)));
                            }
                        }
                        "binary" => {
                            binary_id = e
                                .attributes()
                                .flatten()
                                .find(|a| a.key.as_ref() == "id")
                                .map(|a| a.value.clone().into_owned());
                            binary_text.clear();
                        }
                        _ => {}
                    }
                }
                Ok(Event::Empty(e)) => {
                    let name = e.name().as_ref().to_string();
                    let href = e
                        .attributes()
                        .flatten()
                        .find(|a| a.key.as_ref().ends_with("href"))
                        .map(|a| a.value.clone().into_owned());
                    match name.as_str() {
                        "image" => {
                            if stack.iter().any(|s| s == "coverpage") {
                                cover_id = href.map(|h| h.trim_start_matches('#').to_string());
                            } else if let (Some(p), Some(href)) = (&mut paragraph, href.clone()) {
                                p.push_str(&format!(
                                    "<img src=\"{}\"/>",
                                    escape_html(href.trim_start_matches('#'))
                                ));
                            } else if section_depth > 0 {
                                if let Some(href) = href {
                                    section_html.push_str(&format!(
                                        "<p><img src=\"{}\"/></p>",
                                        escape_html(href.trim_start_matches('#'))
                                    ));
                                }
                            }
                        }
                        "empty-line" if section_depth > 0 => {
                            section_html.push_str("<p></p>");
                        }
                        _ => {}
                    }
                }
                Ok(Event::Text(t)) => {
                    let text = decode_entities(&t);
                    if binary_id.is_some() {
                        if binary_text.len() < MAX_IMAGE_BYTES * 2 {
                            binary_text.push_str(text.trim());
                        }
                    } else if let Some(field) = &capture {
                        match field.as_str() {
                            "book-title" => title.push_str(text.trim()),
                            "lang" => language = Some(text.trim().to_string()),
                            _ => {
                                if !text.trim().is_empty() {
                                    author_parts.push(text.trim().to_string())
                                }
                            }
                        }
                    } else if in_section_title {
                        section_title.push_str(&text);
                    } else if let Some(p) = &mut paragraph {
                        p.push_str(&escape_html(&text));
                    }
                }
                Ok(Event::End(e)) => {
                    let name = e.name().as_ref().to_string();
                    match name.as_str() {
                        "book-title" | "lang" | "first-name" | "middle-name" | "last-name"
                        | "nickname" => capture = None,
                        "author" if stack.iter().any(|s| s == "title-info") => {
                            if !author_parts.is_empty() && authors.len() < 256 {
                                authors.push(author_parts.join(" "));
                            }
                        }
                        "title" => in_section_title = false,
                        "p" | "subtitle" => {
                            if let Some(p) = paragraph.take() {
                                let tag = if name == "subtitle" { "h3" } else { "p" };
                                section_html.push_str(&format!("<{tag}>{p}</{tag}>"));
                            }
                        }
                        "emphasis" => {
                            if let Some(p) = &mut paragraph {
                                p.push_str("</em>")
                            }
                        }
                        "strong" => {
                            if let Some(p) = &mut paragraph {
                                p.push_str("</strong>")
                            }
                        }
                        "a" => {
                            if let Some(p) = &mut paragraph {
                                p.push_str("</a>")
                            }
                        }
                        "binary" => {
                            if let Some(id) = binary_id.take() {
                                if let Some(bytes) = base64_decode(&binary_text) {
                                    if bytes.len() <= MAX_IMAGE_BYTES {
                                        binaries.insert(id, bytes);
                                    }
                                }
                            }
                            binary_text.clear();
                        }
                        "section" => {
                            section_depth = section_depth.saturating_sub(1);
                            if section_depth == 0 {
                                finish_section(
                                    &mut chapters,
                                    &mut toc,
                                    &mut section_html,
                                    &mut section_title,
                                );
                            }
                        }
                        _ => {}
                    }
                    stack.pop();
                }
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
        }
        if chapters.is_empty() {
            chapters.push(chapter("section0.xhtml", wrap_xhtml(title_hint, ""), 0));
        }
        let title = if title.is_empty() {
            title_hint.to_string()
        } else {
            title
        };
        let cover = cover_id.as_ref().and_then(|id| {
            binaries.get(id).map(|_| crate::epub::Cover {
                href: id.clone(),
                media_type: "image/jpeg".to_string(),
            })
        });
        Book {
            title: title.clone(),
            chapters,
            toc,
            images: crate::epub::shared_images(binaries),
            cover,
            metadata: Metadata {
                titles: vec![title],
                creators: authors,
                language,
                ..Metadata::default()
            },
            ..Book::default()
        }
    })
}

fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut table = [255u8; 256];
    for (i, c) in b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
        .iter()
        .enumerate()
    {
        table[*c as usize] = i as u8;
    }
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0u32;
    for &b in text.as_bytes() {
        if b == b'=' {
            break;
        }
        let value = table[b as usize];
        if value == 255 {
            continue;
        }
        acc = (acc << 6) | value as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

// ---------- MHTML / WARC (web archives) ----------

const MAX_ARCHIVE_FILE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_ARCHIVE_PARTS: usize = 10_000;
const MAX_ARCHIVE_TOTAL_BYTES: usize = 512 * 1024 * 1024;

fn read_archive_capped(path: &Path) -> Result<Vec<u8>> {
    let metadata = std::fs::metadata(path)?;
    if metadata.len() > MAX_ARCHIVE_FILE_BYTES {
        return Err(Error::limit_exceeded("file size"));
    }
    let bytes = std::fs::read(path)?;
    if bytes.len() as u64 > MAX_ARCHIVE_FILE_BYTES {
        return Err(Error::limit_exceeded("file size"));
    }
    Ok(bytes)
}

/// Parse `Name: value` header blocks (MIME, HTTP, WARC share the
/// shape). Returns headers and the offset where the body starts.
fn parse_headers(bytes: &[u8]) -> (Vec<(String, String)>, usize) {
    let mut headers: Vec<(String, String)> = Vec::new();
    let mut pos = 0usize;
    while pos < bytes.len() {
        let line_end = bytes[pos..]
            .iter()
            .position(|b| *b == b'\n')
            .map(|rel| pos + rel + 1)
            .unwrap_or(bytes.len());
        let line = String::from_utf8_lossy(&bytes[pos..line_end]);
        let line = line.trim_end_matches(['\r', '\n']);
        pos = line_end;
        if line.is_empty() {
            break;
        }
        if (line.starts_with(' ') || line.starts_with('\t')) && !headers.is_empty() {
            let last = headers.last_mut().expect("checked non-empty");
            last.1.push(' ');
            last.1.push_str(line.trim());
            continue;
        }
        if let Some((name, value)) = line.split_once(':') {
            if headers.len() < 1_000 {
                headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
            }
        }
        if pos > 1024 * 1024 {
            break;
        }
    }
    (headers, pos)
}

fn header_value<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

fn header_param(value: &str, param: &str) -> Option<String> {
    for part in value.split(';').skip(1) {
        if let Some((name, raw)) = part.trim().split_once('=') {
            if name.trim().eq_ignore_ascii_case(param) {
                return Some(
                    raw.trim()
                        .trim_matches('"')
                        .trim_matches('<')
                        .trim_matches('>')
                        .to_string(),
                );
            }
        }
    }
    None
}

fn decode_quoted_printable(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'=' && i + 2 < bytes.len() {
            if bytes[i + 1] == b'\r' && bytes[i + 2] == b'\n' {
                i += 3;
                continue;
            }
            if bytes[i + 1] == b'\n' {
                i += 2;
                continue;
            }
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(byte) = u8::from_str_radix(hex, 16) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

fn decode_transfer(bytes: &[u8], encoding: Option<&str>) -> Vec<u8> {
    match encoding.unwrap_or("").trim().to_ascii_lowercase().as_str() {
        "base64" => base64_decode(&String::from_utf8_lossy(bytes)).unwrap_or_default(),
        "quoted-printable" => decode_quoted_printable(bytes),
        _ => bytes.to_vec(),
    }
}

fn decode_charset(bytes: &[u8], charset: Option<&str>) -> String {
    if let Some(label) = charset {
        if let Some(encoding) = encoding_rs::Encoding::for_label(label.trim().as_bytes()) {
            return encoding.decode(bytes).0.into_owned();
        }
    }
    decode_text_bytes(bytes)
}

fn stored_part_name(location: Option<&str>, content_type: &str, index: usize) -> String {
    if let Some(location) = location {
        let tail = location
            .split(['?', '#'])
            .next()
            .unwrap_or(location)
            .rsplit('/')
            .next()
            .unwrap_or("");
        let clean: String = tail
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
            .collect();
        if clean.contains('.') && clean.len() > 1 && clean.len() <= 128 {
            return clean;
        }
    }
    let ext = match content_type {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        "text/css" => "css",
        _ => "bin",
    };
    format!("part-{index}.{ext}")
}

struct WebPart {
    content_type: String,
    location: Option<String>,
    content_id: Option<String>,
    charset: Option<String>,
    body: Vec<u8>,
}

/// Assemble a book from web-archive parts: HTML parts become
/// chapters, image parts go to the image map, CSS parts join the
/// stylesheet, and references (Content-Location URLs and `cid:`)
/// are rewritten to stored names. External references are left
/// as-is and never fetched.
fn book_from_web_parts(parts: Vec<WebPart>, title_hint: &str) -> Result<Book> {
    let mut images: HashMap<String, Vec<u8>> = HashMap::new();
    let mut css = String::new();
    let mut rewrites: Vec<(String, String)> = Vec::new();
    let mut total_image_bytes = 0usize;
    for (index, part) in parts.iter().enumerate() {
        if part.content_type.starts_with("image/")
            && part.body.len() <= MAX_IMAGE_BYTES
            && images.len() < MAX_ARCHIVE_PARTS
            && total_image_bytes + part.body.len() <= MAX_TOTAL_IMAGE_BYTES
        {
            let name = stored_part_name(part.location.as_deref(), &part.content_type, index + 1);
            let name = if images.contains_key(&name) {
                format!("{}-{name}", index + 1)
            } else {
                name
            };
            total_image_bytes += part.body.len();
            if let Some(location) = &part.location {
                rewrites.push((location.clone(), name.clone()));
            }
            if let Some(id) = &part.content_id {
                rewrites.push((format!("cid:{id}"), name.clone()));
            }
            images.insert(name, part.body.clone());
        } else if part.content_type == "text/css" && css.len() < 16 * 1024 * 1024 {
            css.push_str(&decode_charset(&part.body, part.charset.as_deref()));
            css.push('\n');
        }
    }
    let rewrite = |text: &str| -> String {
        let mut out = text.to_string();
        for (from, to) in &rewrites {
            if out.contains(from.as_str()) {
                out = out.replace(from.as_str(), to);
            }
        }
        out
    };
    css = rewrite(&css);
    let mut chapters: Vec<Chapter> = Vec::new();
    let mut title: Option<String> = None;
    for part in &parts {
        if part.content_type != "text/html" && part.content_type != "application/xhtml+xml" {
            continue;
        }
        if chapters.len() >= MAX_CHAPTERS {
            break;
        }
        let html = rewrite(&decode_charset(&part.body, part.charset.as_deref()));
        let parsed = parse_html_book(&html, title_hint);
        if title.is_none() {
            title = Some(parsed.title.clone());
        }
        if css.is_empty() && !parsed.css.is_empty() {
            css = parsed.css.clone();
        }
        for mut chapter in parsed.chapters {
            chapter.href = format!("page{}.html", chapters.len() + 1);
            chapter.spine_index = chapters.len();
            chapters.push(chapter);
        }
    }
    if chapters.is_empty() {
        return Err(Error::missing("html part"));
    }
    let title = title.unwrap_or_else(|| title_hint.to_string());
    let mut book = Book {
        title: title.clone(),
        chapters,
        images: crate::epub::shared_images(images),
        css,
        metadata: Metadata {
            titles: vec![title],
            ..Metadata::default()
        },
        ..Book::default()
    };
    book.toc = heading_toc(&book, "page1.html");
    Ok(book)
}

/// Open an MHTML web archive (`.mhtml`/`.mht`): MIME
/// multipart/related with HTML, image and CSS parts.
pub fn open_mhtml(path: &Path) -> Result<Book> {
    crate::epub::guard(|| open_mhtml_unguarded(path))
}

fn open_mhtml_unguarded(path: &Path) -> Result<Book> {
    let bytes = read_archive_capped(path)?;
    let (headers, body_start) = parse_headers(&bytes);
    let content_type = header_value(&headers, "content-type")
        .unwrap_or("")
        .to_ascii_lowercase();
    if !content_type.starts_with("multipart/") {
        // A bare HTML file renamed .mhtml still opens as HTML.
        let text = decode_text_bytes(&bytes);
        if text.to_ascii_lowercase().contains("<html") {
            return Ok(parse_html_book(&text, &title_hint(path)));
        }
        return Err(Error::unsupported("mhtml without multipart body"));
    }
    let boundary = header_param(
        header_value(&headers, "content-type").unwrap_or(""),
        "boundary",
    )
    .ok_or(Error::missing("multipart boundary"))?;
    let delimiter = format!("--{boundary}").into_bytes();
    let body = &bytes[body_start..];
    let mut parts: Vec<WebPart> = Vec::new();
    let mut total = 0usize;
    let mut pos = 0usize;
    while pos < body.len() && parts.len() < MAX_ARCHIVE_PARTS {
        let Some(rel) = find_subslice(&body[pos..], &delimiter) else {
            break;
        };
        let part_start = pos + rel + delimiter.len();
        // Closing delimiter `--boundary--`.
        if body[part_start..].starts_with(b"--") {
            break;
        }
        let part_start = skip_line_break(body, part_start);
        let next = find_subslice(&body[part_start..], &delimiter)
            .map(|rel| part_start + rel)
            .unwrap_or(body.len());
        let raw = trim_trailing_line_break(&body[part_start..next]);
        pos = next;
        let (part_headers, part_body_start) = parse_headers(raw);
        let part_type_full = header_value(&part_headers, "content-type")
            .unwrap_or("text/plain")
            .to_string();
        let part_type = part_type_full
            .split(';')
            .next()
            .unwrap_or("text/plain")
            .trim()
            .to_ascii_lowercase();
        let decoded = decode_transfer(
            &raw[part_body_start..],
            header_value(&part_headers, "content-transfer-encoding"),
        );
        total = total.saturating_add(decoded.len());
        if total > MAX_ARCHIVE_TOTAL_BYTES {
            return Err(Error::limit_exceeded("archive total size"));
        }
        parts.push(WebPart {
            content_type: part_type,
            location: header_value(&part_headers, "content-location").map(|v| v.to_string()),
            content_id: header_value(&part_headers, "content-id")
                .map(|v| v.trim().trim_matches('<').trim_matches('>').to_string()),
            charset: header_param(&part_type_full, "charset"),
            body: decoded,
        });
    }
    if parts.is_empty() {
        return Err(Error::missing("multipart parts"));
    }
    book_from_web_parts(parts, &title_hint(path))
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn skip_line_break(bytes: &[u8], mut pos: usize) -> usize {
    if bytes[pos..].starts_with(b"\r\n") {
        pos += 2;
    } else if bytes.get(pos) == Some(&b'\n') {
        pos += 1;
    }
    pos
}

fn trim_trailing_line_break(bytes: &[u8]) -> &[u8] {
    if bytes.ends_with(b"\r\n") {
        &bytes[..bytes.len() - 2]
    } else if bytes.ends_with(b"\n") {
        &bytes[..bytes.len() - 1]
    } else {
        bytes
    }
}

fn decode_chunked(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < bytes.len() {
        let Some(rel) = bytes[pos..].iter().position(|b| *b == b'\n') else {
            break;
        };
        let line = String::from_utf8_lossy(&bytes[pos..pos + rel]);
        let size =
            usize::from_str_radix(line.trim().split(';').next().unwrap_or(""), 16).unwrap_or(0);
        pos += rel + 1;
        if size == 0 {
            break;
        }
        let end = (pos + size).min(bytes.len());
        out.extend_from_slice(&bytes[pos..end]);
        pos = skip_line_break(bytes, end);
        if out.len() > MAX_ARCHIVE_TOTAL_BYTES {
            break;
        }
    }
    out
}

fn gunzip_capped(bytes: &[u8]) -> Option<Vec<u8>> {
    use std::io::Read as _;
    let mut decoder = flate2::read::GzDecoder::new(bytes);
    let mut out = Vec::new();
    decoder
        .by_ref()
        .take((MAX_ARCHIVE_TOTAL_BYTES + 1) as u64)
        .read_to_end(&mut out)
        .ok()?;
    if out.len() > MAX_ARCHIVE_TOTAL_BYTES {
        return None;
    }
    Some(out)
}

/// Open a WARC web archive (`.warc`, optionally gzip-compressed
/// as `.warc.gz`): response/resource records carrying HTTP
/// responses become chapters and images. Nothing is fetched.
pub fn open_warc(path: &Path) -> Result<Book> {
    crate::epub::guard(|| open_warc_unguarded(path))
}

fn open_warc_unguarded(path: &Path) -> Result<Book> {
    let raw = read_archive_capped(path)?;
    let bytes = if raw.starts_with(&[0x1f, 0x8b]) {
        gunzip_capped(&raw).ok_or(Error::limit_exceeded("warc gzip size"))?
    } else {
        raw
    };
    let mut parts: Vec<WebPart> = Vec::new();
    let mut total = 0usize;
    let mut pos = 0usize;
    while pos < bytes.len() && parts.len() < MAX_ARCHIVE_PARTS {
        // Skip blank lines between records.
        while pos < bytes.len() && matches!(bytes[pos], b'\r' | b'\n') {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let (headers, body_start) = parse_headers(&bytes[pos..]);
        let Some(length) =
            header_value(&headers, "content-length").and_then(|v| v.trim().parse::<usize>().ok())
        else {
            break;
        };
        let payload_start = pos + body_start;
        let payload_end = (payload_start + length).min(bytes.len());
        let payload = &bytes[payload_start..payload_end];
        pos = payload_end;
        let record_type = header_value(&headers, "warc-type")
            .unwrap_or("")
            .to_ascii_lowercase();
        if record_type != "response" && record_type != "resource" {
            continue;
        }
        let target = header_value(&headers, "warc-target-uri").map(|v| v.to_string());
        let warc_type = header_value(&headers, "content-type")
            .unwrap_or("")
            .to_ascii_lowercase();
        let (http_type, charset, body) = if warc_type.starts_with("application/http") {
            let (http_headers, http_body_start) = parse_headers(payload);
            // First line is the status line, not a header; the
            // header parser keeps it only if it contains ':'.
            let mut body = payload[http_body_start..].to_vec();
            if header_value(&http_headers, "transfer-encoding")
                .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
            {
                body = decode_chunked(&body);
            }
            if header_value(&http_headers, "content-encoding")
                .is_some_and(|v| v.to_ascii_lowercase().contains("gzip"))
            {
                if let Some(decoded) = gunzip_capped(&body) {
                    body = decoded;
                }
            }
            let full = header_value(&http_headers, "content-type")
                .unwrap_or("text/html")
                .to_string();
            let kind = full
                .split(';')
                .next()
                .unwrap_or("text/html")
                .trim()
                .to_ascii_lowercase();
            (kind, header_param(&full, "charset"), body)
        } else {
            let kind = warc_type.split(';').next().unwrap_or("").trim().to_string();
            (kind, None, payload.to_vec())
        };
        total = total.saturating_add(body.len());
        if total > MAX_ARCHIVE_TOTAL_BYTES {
            return Err(Error::limit_exceeded("archive total size"));
        }
        parts.push(WebPart {
            content_type: http_type,
            location: target,
            content_id: None,
            charset,
            body,
        });
    }
    if parts.is_empty() {
        return Err(Error::missing("warc records"));
    }
    book_from_web_parts(parts, &title_hint(path))
}

// ---------- plain ZIP ----------

fn is_image_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        ".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".avif", ".svg", ".svgz",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

/// `.zip` が青空文庫・コミック・単独のテキストのどれか、開けないか。
///
/// 規則は Hayate Reader・Hayate Library と同じで、`tests/vectors/zip-kind.json` が見本。
/// 隠しファイル (名前のどこかの部分が `.` で始まる、`__MACOSX` の下) とフォルダは数えない。
/// `.txt` が 1 つで青空文庫形式なら青空文庫。複数の `.txt` のどれかが青空文庫形式なら、ほかが
/// 説明か別作品かを決められないので開かない。それ以外は、画像が 10 枚以上、または `.txt` が
/// 無く画像が 1 枚以上ならコミック。残る `.txt` が 1 つなら直接の `.txt` と同じ経路でテキストと
/// して開き、複数なら開かない。テキストも画像も無ければ本ではない。
#[derive(Debug, PartialEq, Eq)]
enum ZipKind {
    /// 青空文庫のテキスト (項目の名前と中身)
    Aozora(String, Vec<u8>),
    /// 青空文庫形式ではない単独のテキスト (`.txt` と同じ経路で開く)
    Text(String, Vec<u8>),
    Comic,
    /// `.txt` が複数あり、青空文庫形式の作品を含むか、コミックにする画像が足りない
    ManyTexts,
    /// `.txt` も画像も無い
    NoBook,
}

/// `.txt` がどれも青空文庫の形式ではないときに、コミックとみなす画像の最少の数
const MIN_PAGES_WITH_TEXT: usize = 10;
/// zip 1 つの項目の数の上限。細工した zip に、項目の一覧を際限なく作らせない。Hayate Library の
/// `MAX_ENTRIES` と同じ
const MAX_ZIP_KIND_ENTRIES: usize = 20_000;
/// zip 1 つの `.txt` の数の上限。ふつうは作品 1 つ (説明が付いても数個)。Library の
/// `MAX_TEXT_ENTRIES` と同じ
const MAX_ZIP_TEXT_ENTRIES: usize = 256;
/// zip 1 つで `.txt` を実際に展開してよい量の合計の上限。項目 1 つの上限 ([`MAX_FILE_BYTES`]) の
/// 2 つ分。Library の `MAX_TOTAL_TEXT_BYTES` と同じ
const MAX_ZIP_TOTAL_TEXT_BYTES: u64 = 2 * MAX_FILE_BYTES;
/// コミックとして数える画像の数の上限
const MAX_ZIP_PAGES: usize = 10_000;

/// 数える `.txt` の項目か。名前は信頼できないので、見分けにだけ使い、パスとしては使わない
fn is_zip_text_entry(name: &str) -> bool {
    !name.ends_with('/')
        && !name
            .split(['/', '\\'])
            .any(|part| part.starts_with('.') || part == "__MACOSX")
        && Path::new(name)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("txt"))
}

/// コミックのページとして数える項目か (jpg・jpeg・png・gif・webp)
fn is_zip_page_entry(name: &str) -> bool {
    !name.ends_with('/')
        && Path::new(name).extension().is_some_and(|extension| {
            ["jpg", "jpeg", "png", "gif", "webp"]
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
        && !name
            .split('/')
            .any(|part| part.starts_with('.') || part == "__MACOSX")
}

/// 項目の `.txt` を読む。大きさは、宣言を信じず、読み出す量で止める
fn read_zip_text<R: Read + std::io::Seek>(
    zip: &mut zip::ZipArchive<R>,
    index: usize,
    budget: &mut u64,
) -> Result<Vec<u8>> {
    let entry = zip.by_index(index).map_err(Error::zip)?;
    if entry.size() > MAX_FILE_BYTES {
        return Err(Error::limit_exceeded("zip text entry size"));
    }
    let limit = MAX_FILE_BYTES.min(*budget);
    let cap = entry.size().min(limit).min(4 * 1024 * 1024) as usize;
    let mut bytes = Vec::with_capacity(cap);
    entry.take(limit + 1).read_to_end(&mut bytes)?;
    let read = bytes.len() as u64;
    if read > MAX_FILE_BYTES || read > *budget {
        return Err(Error::limit_exceeded("zip text entry size"));
    }
    *budget -= read;
    Ok(bytes)
}

fn classify_zip<R: Read + std::io::Seek>(zip: &mut zip::ZipArchive<R>) -> Result<ZipKind> {
    if zip.len() > MAX_ZIP_KIND_ENTRIES {
        return Err(Error::limit_exceeded("zip entry count"));
    }
    let mut texts: Vec<usize> = Vec::new();
    let mut pictures = 0usize;
    for index in 0..zip.len() {
        // 名前が UTF-8 でも CP437 でも読めない項目は、名前で見分けられないので数えない
        let Some(Ok(name)) = zip.name_for_index(index) else {
            continue;
        };
        if is_zip_text_entry(&name) {
            texts.push(index);
        } else if pictures < MAX_ZIP_PAGES && is_zip_page_entry(&name) {
            pictures += 1;
        }
    }
    if texts.len() > MAX_ZIP_TEXT_ENTRIES {
        return Err(Error::limit_exceeded("zip text entry count"));
    }
    let mut budget = MAX_ZIP_TOTAL_TEXT_BYTES;
    let mut single_text = None;
    for &index in &texts {
        let bytes = read_zip_text(zip, index, &mut budget)?;
        let name = zip
            .name_for_index(index)
            .and_then(std::result::Result::ok)
            .ok_or(Error::missing("zip text entry name"))?
            .into_owned();
        if crate::aozora::looks_like_aozora(&bytes) {
            // 凡例や底本の無い短い作品もある。残りを説明と決めて黙って捨てない。
            return Ok(if texts.len() == 1 {
                ZipKind::Aozora(name, bytes)
            } else {
                ZipKind::ManyTexts
            });
        }
        if texts.len() == 1 {
            single_text = Some((name, bytes));
        }
    }
    Ok(
        if pictures >= MIN_PAGES_WITH_TEXT || (texts.is_empty() && pictures > 0) {
            ZipKind::Comic
        } else if let Some((name, bytes)) = single_text {
            ZipKind::Text(name, bytes)
        } else if texts.len() > 1 {
            ZipKind::ManyTexts
        } else {
            ZipKind::NoBook
        },
    )
}

/// Open a plain `.zip` with the same discrimination as Hayate
/// Reader. An EPUB inside is handled by the caller; here a
/// single Aozora text (with its illustrations) wins over
/// images, many images make a comic, and an ambiguous archive
/// is an error rather than a guess.
pub fn open_zip_book(path: &Path) -> Result<Book> {
    crate::epub::guard(|| open_zip_book_unguarded(path))
}

fn open_zip_book_unguarded(path: &Path) -> Result<Book> {
    let file = std::io::BufReader::new(std::fs::File::open(path)?);
    let mut zip = zip::ZipArchive::new(file).map_err(Error::zip)?;
    match classify_zip(&mut zip)? {
        ZipKind::Aozora(name, bytes) | ZipKind::Text(name, bytes) => {
            Ok(crate::aozora::open_zip_text(path, &bytes, &name, zip))
        }
        ZipKind::Comic => crate::epub::open_cbz(path),
        ZipKind::ManyTexts => Err(Error::missing("a single text in the zip")),
        ZipKind::NoBook => Err(Error::missing("zip book contents")),
    }
}

// ---------- PalmDOC PDB ----------

/// Open a PalmDOC PDB (`TEXtREAd`). A PDB carrying MOBI
/// (`BOOKMOBI`) is handed to the MOBI reader; DRM-free eReader
/// (`PNRdPPrs`) is read as PML; other Palm database types are
/// reported unsupported rather than guessed at.
pub fn open_pdb(path: &Path) -> Result<Book> {
    crate::epub::guard(|| open_pdb_unguarded(path))
}

fn open_pdb_unguarded(path: &Path) -> Result<Book> {
    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_PDB_FILE_BYTES {
        return Err(Error::limit_exceeded("pdb file size"));
    }
    let bytes = std::fs::read(path)?;
    if bytes.len() as u64 > MAX_PDB_FILE_BYTES {
        return Err(Error::limit_exceeded("pdb file size"));
    }
    parse_pdb_book(&bytes, &title_hint(path))
}

/// Convert a PalmDOC (PDB) file held in memory into a [`Book`]. `title_hint` names the book when the file has none.
pub fn parse_pdb_book(bytes: &[u8], title_hint: &str) -> Result<Book> {
    crate::epub::guard(|| parse_pdb_book_unguarded(bytes, title_hint))
}

fn parse_pdb_book_unguarded(bytes: &[u8], title_hint: &str) -> Result<Book> {
    const MAX_PDB_TEXT_BYTES: usize = 64 * 1024 * 1024;
    const MAX_PDB_RECORDS: usize = 100_000;
    if bytes.len() < 78 {
        return Err(Error::missing("pdb header"));
    }
    let kind = &bytes[60..68];
    if kind == b"BOOKMOBI" {
        return crate::mobi::parse_mobi_book(bytes, title_hint);
    }
    if kind == b"PNRdPPrs" {
        // eReader: record table first, then the PML reader.
        let be_u16 = |at: usize| -> Option<u16> {
            Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
        };
        let be_u32 = |at: usize| -> Option<u32> {
            Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
        };
        let record_count = be_u16(76).unwrap_or(0) as usize;
        if record_count == 0 || record_count > MAX_PDB_RECORDS {
            return Err(Error::limit_exceeded("pdb record count"));
        }
        if 78usize
            .checked_add(record_count * 8)
            .is_none_or(|end| end > bytes.len())
        {
            return Err(Error::missing("pdb record table"));
        }
        let mut offsets = Vec::with_capacity(record_count);
        for i in 0..record_count {
            offsets.push(be_u32(78 + i * 8).ok_or(Error::missing("pdb record offset"))? as usize);
        }
        return parse_ereader_book(bytes, &offsets, title_hint);
    }
    if kind != b"TEXtREAd" {
        return Err(Error::unsupported("pdb database type"));
    }
    let be_u16 = |at: usize| -> Option<u16> {
        Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
    };
    let be_u32 = |at: usize| -> Option<u32> {
        Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    };
    let record_count = be_u16(76).unwrap_or(0) as usize;
    if record_count == 0 || record_count > MAX_PDB_RECORDS {
        return Err(Error::limit_exceeded("pdb record count"));
    }
    let table_end = 78usize
        .checked_add(record_count * 8)
        .ok_or(Error::limit_exceeded("pdb record table"))?;
    if table_end > bytes.len() {
        return Err(Error::missing("pdb record table"));
    }
    let mut offsets = Vec::with_capacity(record_count);
    for i in 0..record_count {
        offsets.push(be_u32(78 + i * 8).ok_or(Error::missing("pdb record offset"))? as usize);
    }
    let record = |index: usize| -> Option<&[u8]> {
        let start = *offsets.get(index)?;
        let end = offsets.get(index + 1).copied().unwrap_or(bytes.len());
        if start > end || end > bytes.len() {
            return None;
        }
        bytes.get(start..end)
    };
    let header = record(0).ok_or(Error::missing("palmdoc header record"))?;
    if header.len() < 16 {
        return Err(Error::missing("palmdoc header record"));
    }
    let h_u16 = |at: usize| u16::from_be_bytes([header[at], header[at + 1]]);
    let h_u32 = |at: usize| {
        u32::from_be_bytes([header[at], header[at + 1], header[at + 2], header[at + 3]])
    };
    let compression = h_u16(0);
    let text_len = h_u32(4) as usize;
    let text_records = h_u16(8) as usize;
    if text_len > MAX_PDB_TEXT_BYTES {
        return Err(Error::limit_exceeded("palmdoc text size"));
    }
    if text_records == 0 || text_records + 1 > record_count {
        return Err(Error::missing("palmdoc text records"));
    }
    let mut raw = Vec::with_capacity(text_len);
    for i in 1..=text_records {
        let data = record(i).ok_or(Error::missing("palmdoc text record"))?;
        let remaining = MAX_PDB_TEXT_BYTES - raw.len();
        let chunk = match compression {
            1 => {
                if data.len() > remaining {
                    return Err(Error::limit_exceeded("palmdoc text size"));
                }
                data.to_vec()
            }
            2 => crate::mobi::palmdoc_decompress(data, remaining)?,
            _ => return Err(Error::unsupported("palmdoc compression")),
        };
        raw.extend(chunk);
    }
    if text_len > 0 {
        raw.truncate(text_len);
    }
    // PalmDOC declares no encoding. UTF-8/UTF-16/Shift_JIS are
    // detected by the shared decoder; plain 8-bit text that is
    // not valid UTF-8 and carries no Japanese escapes is
    // Windows-1252 in practice, so prefer that over Shift_JIS
    // mojibake when no high Japanese byte pattern is present.
    let text = if std::str::from_utf8(&raw).is_ok()
        || raw.starts_with(&[0xFF, 0xFE])
        || raw.starts_with(&[0xFE, 0xFF])
        || raw
            .windows(3)
            .any(|w| w == [0x1B, b'$', b'B'] || w == [0x1B, b'$', b'@'])
        || raw.iter().any(|b| (0x81..=0x9F).contains(b))
    {
        decode_text_bytes(&raw)
    } else {
        encoding_rs::WINDOWS_1252.decode(&raw).0.into_owned()
    };
    let db_name = bytes[..32]
        .split(|b| *b == 0)
        .next()
        .map(|name| decode_text_bytes(name).trim().to_string())
        .filter(|name| !name.is_empty());
    let title = db_name.unwrap_or_else(|| title_hint.to_string());
    let mut body = String::new();
    for para in text.split("\r\n") {
        for para in para.split('\n') {
            let para = para.trim_end_matches('\r');
            if para.trim().is_empty() {
                continue;
            }
            body.push_str(&format!("<p>{}</p>", escape_html(para)));
            if body.len() > MAX_PDB_TEXT_BYTES * 2 {
                return Err(Error::limit_exceeded("palmdoc text size"));
            }
        }
    }
    if body.is_empty() {
        return Err(Error::missing("palmdoc text"));
    }
    Ok(Book {
        title: title.clone(),
        chapters: vec![chapter("index.html", wrap_xhtml(&title, &body), 0)],
        metadata: Metadata {
            titles: vec![title],
            ..Metadata::default()
        },
        ..Book::default()
    })
}

// ---------- CBT (tar comic) ----------

/// Open a CBT comic: a tar archive (plain, or gzip-compressed
/// for `.cbt.gz` / `.tar.gz`) of page images plus an optional
/// `ComicInfo.xml`, assembled exactly like CBZ/CB7. The tar
/// reader is hand-written (ustar prefix, GNU long names and pax
/// `path=` records) so no new dependency enters the core; header
/// checksums are verified and every size is capped before use.
pub fn open_cbt(path: &Path) -> Result<Book> {
    crate::epub::guard(|| open_cbt_unguarded(path))
}

fn open_cbt_unguarded(path: &Path) -> Result<Book> {
    const MAX_CBT_FILE_BYTES: u64 = 1024 * 1024 * 1024;
    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_CBT_FILE_BYTES {
        return Err(Error::limit_exceeded("cbt file size"));
    }
    let bytes = std::fs::read(path)?;
    if bytes.len() as u64 > MAX_CBT_FILE_BYTES {
        return Err(Error::limit_exceeded("cbt file size"));
    }
    parse_cbt_book(&bytes, path)
}

/// Convert a tar archive of images (`.cbt`) held in memory into a [`Book`]. `path` names the file for error messages and the title.
pub fn parse_cbt_book(bytes: &[u8], path: &Path) -> Result<Book> {
    crate::epub::guard(|| parse_cbt_book_unguarded(bytes, path))
}

fn parse_cbt_book_unguarded(bytes: &[u8], path: &Path) -> Result<Book> {
    const MAX_TAR_BYTES: usize = 1024 * 1024 * 1024;
    let owned;
    let data: &[u8] = if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut expanded = Vec::new();
        flate2::read::GzDecoder::new(bytes)
            .take(MAX_TAR_BYTES as u64 + 1)
            .read_to_end(&mut expanded)
            .map_err(|_| Error::unsupported("cbt gzip stream"))?;
        if expanded.len() > MAX_TAR_BYTES {
            return Err(Error::limit_exceeded("cbt tar size"));
        }
        owned = expanded;
        &owned
    } else {
        bytes
    };
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut comic_info: Option<String> = None;
    let mut total = 0usize;
    let mut count = 0usize;
    let mut long_name: Option<String> = None;
    let mut pos = 0usize;
    while pos + 512 <= data.len() {
        let header = &data[pos..pos + 512];
        if header.iter().all(|b| *b == 0) {
            break;
        }
        // Verify the header checksum (field counted as spaces)
        // so a non-tar file is rejected instead of misread.
        let stored = tar_octal(&header[148..156]).ok_or(Error::unsupported("cbt tar header"))?;
        let sum: u64 = header
            .iter()
            .enumerate()
            .map(|(i, b)| {
                if (148..156).contains(&i) {
                    u64::from(b' ')
                } else {
                    u64::from(*b)
                }
            })
            .sum();
        let signed_sum: i64 = header
            .iter()
            .enumerate()
            .map(|(i, b)| {
                if (148..156).contains(&i) {
                    i64::from(b' ')
                } else {
                    i64::from(*b as i8)
                }
            })
            .sum();
        if stored != sum && stored as i64 != signed_sum {
            return Err(Error::unsupported("cbt tar checksum"));
        }
        count += 1;
        if count > MAX_ZIP_ENTRIES {
            return Err(Error::limit_exceeded("cbt entry count"));
        }
        let size = tar_size(&header[124..136]).ok_or(Error::unsupported("cbt tar size"))?;
        let typeflag = header[156];
        let name_field = tar_text(&header[0..100]);
        let prefix = if &header[257..262] == b"ustar" {
            tar_text(&header[345..500])
        } else {
            String::new()
        };
        let mut name = if prefix.is_empty() {
            name_field
        } else {
            format!("{prefix}/{name_field}")
        };
        if let Some(long) = long_name.take() {
            name = long;
        }
        let name = name.replace('\\', "/");
        let body_start = pos + 512;
        let body_end = body_start
            .checked_add(size)
            .filter(|end| *end <= data.len())
            .ok_or(Error::missing("cbt entry body"))?;
        let body = &data[body_start..body_end];
        match typeflag {
            b'L' => {
                // GNU long name for the next entry.
                if size > 64 * 1024 {
                    return Err(Error::limit_exceeded("cbt long name"));
                }
                long_name = Some(
                    String::from_utf8_lossy(body)
                        .trim_end_matches('\0')
                        .to_string(),
                );
            }
            b'x' | b'g' => {
                // pax extended header: `len key=value\n` records.
                if size > 1024 * 1024 {
                    return Err(Error::limit_exceeded("cbt pax header"));
                }
                if typeflag == b'x' {
                    if let Some(pax_path) = pax_value(body, "path") {
                        long_name = Some(pax_path);
                    }
                }
            }
            b'0' | 0 => {
                let base = name.rsplit('/').next().unwrap_or(&name);
                let wanted = !name.starts_with("__MACOSX/")
                    && !base.starts_with('.')
                    && !name.ends_with('/');
                if wanted && base.eq_ignore_ascii_case("comicinfo.xml") {
                    if size > 4 * 1024 * 1024 {
                        return Err(Error::limit_exceeded("comicinfo size"));
                    }
                    comic_info = Some(String::from_utf8_lossy(body).into_owned());
                } else if wanted && is_image_name(&name) {
                    if entries.len() >= MAX_CHAPTERS {
                        return Err(Error::limit_exceeded("comic page count"));
                    }
                    if size > MAX_IMAGE_BYTES {
                        return Err(Error::limit_exceeded("cbt entry bytes"));
                    }
                    total = total.saturating_add(size);
                    if total > MAX_TOTAL_IMAGE_BYTES {
                        return Err(Error::limit_exceeded("total image bytes"));
                    }
                    entries.push((name, body.to_vec()));
                }
            }
            _ => {}
        }
        let padded = size.div_ceil(512) * 512;
        pos = body_start
            .checked_add(padded)
            .ok_or(Error::limit_exceeded("cbt tar size"))?;
    }
    if entries.is_empty() {
        return Err(Error::missing("comic pages"));
    }
    crate::epub::comic_book(path, "application/x-cbt", entries, comic_info)
}

fn tar_text(field: &[u8]) -> String {
    let end = field.iter().position(|b| *b == 0).unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).trim().to_string()
}

fn tar_octal(field: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(field).ok()?;
    let text = text.trim_matches(|c| c == ' ' || c == '\0');
    if text.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(text, 8).ok()
}

/// Tar numeric field: octal, or GNU base-256 when the high bit
/// of the first byte is set.
fn tar_size(field: &[u8]) -> Option<usize> {
    if field.first().is_some_and(|b| b & 0x80 != 0) {
        let mut value: u128 = u128::from(field[0] & 0x7f);
        for b in &field[1..] {
            value = (value << 8) | u128::from(*b);
            if value > (usize::MAX as u128) {
                return None;
            }
        }
        usize::try_from(value).ok()
    } else {
        usize::try_from(tar_octal(field)?).ok()
    }
}

fn pax_value(body: &[u8], key: &str) -> Option<String> {
    let mut pos = 0usize;
    while pos < body.len() {
        let space = body[pos..].iter().position(|b| *b == b' ')? + pos;
        let len: usize = std::str::from_utf8(&body[pos..space]).ok()?.parse().ok()?;
        if len == 0 || pos + len > body.len() {
            return None;
        }
        let record = &body[space + 1..pos + len];
        let record = record.strip_suffix(b"\n").unwrap_or(record);
        if let Some(eq) = record.iter().position(|b| *b == b'=') {
            if &record[..eq] == key.as_bytes() {
                return Some(String::from_utf8_lossy(&record[eq + 1..]).into_owned());
            }
        }
        pos += len;
    }
    None
}

// ---------- FB2 in zip (.fbz) ----------

/// Open an `.fbz`: a zip holding one FictionBook (`.fb2`)
/// document, the packaging Calibre and FBReader produce.
pub fn open_fbz(path: &Path) -> Result<Book> {
    crate::epub::guard(|| open_fbz_unguarded(path))
}

fn open_fbz_unguarded(path: &Path) -> Result<Book> {
    let file = std::fs::File::open(path)?;
    let mut zip = zip::ZipArchive::new(file).map_err(Error::zip)?;
    if zip.len() > MAX_ZIP_ENTRIES {
        return Err(Error::limit_exceeded("zip entry count"));
    }
    let mut fb2_name: Option<String> = None;
    for i in 0..zip.len() {
        let entry = zip.by_index(i).map_err(Error::zip)?;
        let name = entry.name().map_err(Error::zip)?.replace('\\', "/");
        if name.to_ascii_lowercase().ends_with(".fb2") {
            fb2_name = Some(name);
            break;
        }
    }
    let name = fb2_name.ok_or(Error::missing("fb2 document in fbz"))?;
    let entry = zip.by_name(&name).map_err(Error::zip)?;
    if entry.size() > MAX_FILE_BYTES {
        return Err(Error::limit_exceeded("fb2 document size"));
    }
    let mut buf = Vec::new();
    entry.take(MAX_FILE_BYTES + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > MAX_FILE_BYTES {
        return Err(Error::limit_exceeded("fb2 document size"));
    }
    let xml = decode_text_bytes(&buf);
    Ok(parse_fb2_book(&xml, &title_hint(path)))
}

// ---------- minimal JSON (OPDS 2.0 / WebPub manifest) ----------

/// Bounded JSON value for catalogue/manifest documents. Depth
/// and node count are capped so hostile documents cannot blow
/// the stack or memory; duplicate keys keep the first value.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub(crate) fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }
    pub(crate) fn as_arr(&self) -> &[Json] {
        match self {
            Json::Arr(items) => items,
            _ => &[],
        }
    }
    /// String, or the `name`/`title` of an object, or the first
    /// string of an array — the shapes Readium metadata uses for
    /// contributors and titles.
    pub(crate) fn as_text(&self) -> Option<String> {
        match self {
            Json::Str(s) if !s.trim().is_empty() => Some(s.clone()),
            Json::Obj(_) => self
                .get("name")
                .or_else(|| self.get("title"))
                .and_then(|v| v.as_text()),
            Json::Arr(items) => items.iter().find_map(|v| v.as_text()),
            _ => None,
        }
    }
    pub(crate) fn as_texts(&self) -> Vec<String> {
        match self {
            Json::Arr(items) => items.iter().filter_map(|v| v.as_text()).collect(),
            _ => self.as_text().into_iter().collect(),
        }
    }
}

pub(crate) fn parse_json(bytes: &[u8]) -> std::result::Result<Json, String> {
    struct Parser<'a> {
        bytes: &'a [u8],
        pos: usize,
        nodes: usize,
    }
    impl Parser<'_> {
        fn ws(&mut self) {
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
                self.pos += 1;
            }
        }
        fn peek(&self) -> Option<u8> {
            self.bytes.get(self.pos).copied()
        }
        fn value(&mut self, depth: usize) -> std::result::Result<Json, String> {
            if depth > 64 {
                return Err("json nesting too deep".to_string());
            }
            self.nodes += 1;
            if self.nodes > 1_000_000 {
                return Err("json node count".to_string());
            }
            self.ws();
            match self.peek().ok_or("json eof")? {
                b'{' => {
                    self.pos += 1;
                    let mut pairs = Vec::new();
                    self.ws();
                    if self.peek() == Some(b'}') {
                        self.pos += 1;
                        return Ok(Json::Obj(pairs));
                    }
                    loop {
                        self.ws();
                        let key = match self.value(depth + 1)? {
                            Json::Str(s) => s,
                            _ => return Err("json object key".to_string()),
                        };
                        self.ws();
                        if self.peek() != Some(b':') {
                            return Err("json object colon".to_string());
                        }
                        self.pos += 1;
                        let value = self.value(depth + 1)?;
                        if pairs.len() < 10_000 && !pairs.iter().any(|(k, _)| *k == key) {
                            pairs.push((key, value));
                        }
                        self.ws();
                        match self.peek() {
                            Some(b',') => self.pos += 1,
                            Some(b'}') => {
                                self.pos += 1;
                                return Ok(Json::Obj(pairs));
                            }
                            _ => return Err("json object separator".to_string()),
                        }
                    }
                }
                b'[' => {
                    self.pos += 1;
                    let mut items = Vec::new();
                    self.ws();
                    if self.peek() == Some(b']') {
                        self.pos += 1;
                        return Ok(Json::Arr(items));
                    }
                    loop {
                        let value = self.value(depth + 1)?;
                        if items.len() < 100_000 {
                            items.push(value);
                        }
                        self.ws();
                        match self.peek() {
                            Some(b',') => self.pos += 1,
                            Some(b']') => {
                                self.pos += 1;
                                return Ok(Json::Arr(items));
                            }
                            _ => return Err("json array separator".to_string()),
                        }
                    }
                }
                b'"' => Ok(Json::Str(self.string()?)),
                b't' => self.literal("true", Json::Bool(true)),
                b'f' => self.literal("false", Json::Bool(false)),
                b'n' => self.literal("null", Json::Null),
                _ => self.number(),
            }
        }
        fn literal(&mut self, word: &str, value: Json) -> std::result::Result<Json, String> {
            if self.bytes[self.pos..].starts_with(word.as_bytes()) {
                self.pos += word.len();
                Ok(value)
            } else {
                Err("json literal".to_string())
            }
        }
        fn number(&mut self) -> std::result::Result<Json, String> {
            let start = self.pos;
            while self.pos < self.bytes.len()
                && matches!(
                    self.bytes[self.pos],
                    b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9'
                )
            {
                self.pos += 1;
            }
            if start == self.pos {
                return Err("json value".to_string());
            }
            let text = std::str::from_utf8(&self.bytes[start..self.pos])
                .map_err(|_| "json number".to_string())?;
            text.parse::<f64>()
                .map(Json::Num)
                .map_err(|_| "json number".to_string())
        }
        fn hex4(&mut self) -> std::result::Result<u32, String> {
            let slice = self
                .bytes
                .get(self.pos..self.pos + 4)
                .ok_or("json unicode escape")?;
            let text = std::str::from_utf8(slice).map_err(|_| "json unicode escape")?;
            self.pos += 4;
            u32::from_str_radix(text, 16).map_err(|_| "json unicode escape".to_string())
        }
        fn string(&mut self) -> std::result::Result<String, String> {
            // Opening quote at self.pos.
            self.pos += 1;
            let mut out = String::new();
            loop {
                let b = self.peek().ok_or("json string eof")?;
                self.pos += 1;
                match b {
                    b'"' => return Ok(out),
                    b'\\' => {
                        let esc = self.peek().ok_or("json escape eof")?;
                        self.pos += 1;
                        match esc {
                            b'"' => out.push('"'),
                            b'\\' => out.push('\\'),
                            b'/' => out.push('/'),
                            b'b' => out.push('\u{0008}'),
                            b'f' => out.push('\u{000c}'),
                            b'n' => out.push('\n'),
                            b'r' => out.push('\r'),
                            b't' => out.push('\t'),
                            b'u' => {
                                let first = self.hex4()?;
                                if (0xD800..0xDC00).contains(&first) {
                                    // Surrogate pair, when present.
                                    if self.bytes[self.pos..].starts_with(b"\\u") {
                                        self.pos += 2;
                                        let second = self.hex4()?;
                                        let c = 0x10000
                                            + ((first - 0xD800) << 10)
                                            + second.saturating_sub(0xDC00);
                                        out.push(char::from_u32(c).unwrap_or('\u{fffd}'));
                                    } else {
                                        out.push('\u{fffd}');
                                    }
                                } else {
                                    out.push(char::from_u32(first).unwrap_or('\u{fffd}'));
                                }
                            }
                            _ => return Err("json escape".to_string()),
                        }
                    }
                    _ => {
                        // Copy the full UTF-8 sequence for this byte.
                        let start = self.pos - 1;
                        let extra = if b >= 0xF0 {
                            3
                        } else if b >= 0xE0 {
                            2
                        } else if b >= 0xC0 {
                            1
                        } else {
                            0
                        };
                        let end = (start + 1 + extra).min(self.bytes.len());
                        out.push_str(&String::from_utf8_lossy(&self.bytes[start..end]));
                        self.pos = end;
                    }
                }
                if out.len() > 16 * 1024 * 1024 {
                    return Err("json string too long".to_string());
                }
            }
        }
    }
    let mut parser = Parser {
        bytes,
        pos: 0,
        nodes: 0,
    };
    let value = parser.value(0)?;
    parser.ws();
    if parser.pos != bytes.len() {
        return Err("json trailing data".to_string());
    }
    Ok(value)
}

// ---------- Readium Web Publication (.webpub) ----------

/// Open a `.webpub` package: a zip with a Readium Web
/// Publication Manifest (`manifest.json`) whose `readingOrder`
/// resources are XHTML/HTML chapters inside the same zip.
/// External (http/https) resources are never fetched; a package
/// whose reading order is entirely external is an error.
pub fn open_webpub(path: &Path) -> Result<Book> {
    crate::epub::guard(|| open_webpub_unguarded(path))
}

fn open_webpub_unguarded(path: &Path) -> Result<Book> {
    let file = std::fs::File::open(path)?;
    let mut zip = zip::ZipArchive::new(file).map_err(Error::zip)?;
    if zip.len() > MAX_ZIP_ENTRIES {
        return Err(Error::limit_exceeded("zip entry count"));
    }
    let read_named =
        |zip: &mut zip::ZipArchive<std::fs::File>, name: &str, cap: u64| -> Option<Vec<u8>> {
            let entry = zip.by_name(name).ok()?;
            if entry.size() > cap {
                return None;
            }
            let mut buf = Vec::new();
            entry.take(cap + 1).read_to_end(&mut buf).ok()?;
            (buf.len() as u64 <= cap).then_some(buf)
        };
    let manifest_bytes = read_named(&mut zip, "manifest.json", MAX_FILE_BYTES)
        .ok_or(Error::missing("webpub manifest.json"))?;
    let manifest =
        parse_json(&manifest_bytes).map_err(|_| Error::unsupported("webpub manifest json"))?;
    let metadata_json = manifest.get("metadata").cloned().unwrap_or(Json::Null);
    let title = metadata_json
        .get("title")
        .and_then(|v| v.as_text())
        .unwrap_or_else(|| title_hint(path));
    let mut metadata = Metadata {
        titles: vec![title.clone()],
        creators: metadata_json
            .get("author")
            .map(|v| v.as_texts())
            .unwrap_or_default(),
        language: metadata_json.get("language").and_then(|v| v.as_text()),
        identifier: metadata_json.get("identifier").and_then(|v| v.as_text()),
        publisher: metadata_json.get("publisher").and_then(|v| v.as_text()),
        description: metadata_json.get("description").and_then(|v| v.as_text()),
        date: metadata_json.get("published").and_then(|v| v.as_text()),
        subjects: metadata_json
            .get("subject")
            .map(|v| v.as_texts())
            .unwrap_or_default(),
        series: metadata_json
            .get("belongsTo")
            .and_then(|v| v.get("series"))
            .and_then(|v| v.as_text()),
        ..Metadata::default()
    };
    if metadata.creators.len() > 256 {
        metadata.creators.truncate(256);
    }

    let href_of = |link: &Json| -> Option<String> {
        let href = link.get("href").and_then(|v| v.as_str())?;
        let href = href.split('#').next().unwrap_or(href);
        if href.contains("://") || href.starts_with("//") {
            return None;
        }
        Some(percent_decode(href.trim_start_matches('/')))
    };
    let mut chapters: Vec<Chapter> = Vec::new();
    let mut chapter_titles: Vec<String> = Vec::new();
    let mut total_chapter_bytes = 0usize;
    for link in manifest
        .get("readingOrder")
        .map(|v| v.as_arr())
        .unwrap_or(&[])
    {
        if chapters.len() >= MAX_CHAPTERS {
            return Err(Error::limit_exceeded("webpub chapter count"));
        }
        let Some(href) = href_of(link) else { continue };
        let Some(bytes) = read_named(&mut zip, &href, MAX_FILE_BYTES) else {
            continue;
        };
        total_chapter_bytes = total_chapter_bytes.saturating_add(bytes.len());
        if total_chapter_bytes > 256 * 1024 * 1024 {
            return Err(Error::limit_exceeded("webpub chapter bytes"));
        }
        let text = decode_text_bytes(&bytes);
        let lower = href.to_ascii_lowercase();
        let xhtml = if lower.ends_with(".txt") || lower.ends_with(".text") {
            let mut body = String::new();
            for para in text.split("\n\n") {
                let para = para.trim();
                if !para.is_empty() {
                    body.push_str(&format!("<p>{}</p>", escape_html(para)));
                }
            }
            wrap_xhtml(&title, &body)
        } else {
            text
        };
        chapter_titles.push(
            link.get("title")
                .and_then(|v| v.as_text())
                .unwrap_or_default(),
        );
        let index = chapters.len();
        chapters.push(chapter(&href, xhtml, index));
    }
    if chapters.is_empty() {
        return Err(Error::missing("webpub reading order chapters"));
    }
    // Resources: images, stylesheet and cover.
    let mut images: HashMap<String, Vec<u8>> = HashMap::new();
    let mut css = String::new();
    let mut cover = None;
    let mut total_image_bytes = 0usize;
    let mut resource_links: Vec<Json> = Vec::new();
    for key in ["resources", "links"] {
        if let Some(items) = manifest.get(key) {
            resource_links.extend(items.as_arr().iter().cloned());
        }
    }
    for link in &resource_links {
        let Some(href) = href_of(link) else { continue };
        let rels: Vec<String> = link.get("rel").map(|v| v.as_texts()).unwrap_or_default();
        let media = link.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if is_image_name(&href) || media.starts_with("image/") {
            if let Some(bytes) = read_named(&mut zip, &href, MAX_IMAGE_BYTES as u64) {
                total_image_bytes = total_image_bytes.saturating_add(bytes.len());
                if total_image_bytes > MAX_TOTAL_IMAGE_BYTES {
                    return Err(Error::limit_exceeded("total image bytes"));
                }
                if rels.iter().any(|r| r == "cover") && cover.is_none() {
                    cover = Some(crate::epub::Cover {
                        href: href.clone(),
                        media_type: if media.is_empty() {
                            "image/png".to_string()
                        } else {
                            media.to_string()
                        },
                    });
                }
                images.insert(href, bytes);
            }
        } else if href.to_ascii_lowercase().ends_with(".css") && css.len() < 16 * 1024 * 1024 {
            if let Some(bytes) = read_named(&mut zip, &href, 16 * 1024 * 1024) {
                css.push_str(&decode_text_bytes(&bytes));
                css.push('\n');
            }
        }
    }
    // TOC from the manifest, else reading-order titles.
    let mut toc: Vec<TocEntry> = Vec::new();
    fn walk_toc(items: &[Json], chapters: &[Chapter], level: usize, toc: &mut Vec<TocEntry>) {
        for item in items {
            if toc.len() >= 10_000 || level > 32 {
                return;
            }
            let label = item.get("title").and_then(|v| v.as_text());
            let href = item.get("href").and_then(|v| v.as_str());
            if let (Some(label), Some(href)) = (label, href) {
                let (path, fragment) = match href.split_once('#') {
                    Some((p, f)) => (p.to_string(), Some(f.to_string())),
                    None => (href.to_string(), None),
                };
                let path = percent_decode(path.trim_start_matches('/'));
                let chapter_index = chapters.iter().position(|c| c.href == path);
                toc.push(TocEntry {
                    label,
                    href: path,
                    fragment,
                    level,
                    chapter_index,
                    char_offset: Some(CharOffset(0)),
                    epub_type: None,
                });
            }
            if let Some(children) = item.get("children") {
                walk_toc(children.as_arr(), chapters, level + 1, toc);
            }
        }
    }
    if let Some(items) = manifest.get("toc") {
        walk_toc(items.as_arr(), &chapters, 0, &mut toc);
    }
    if toc.is_empty() {
        for (i, (chapter, label)) in chapters.iter().zip(chapter_titles.iter()).enumerate() {
            if !label.trim().is_empty() {
                toc.push(TocEntry {
                    label: label.clone(),
                    href: chapter.href.clone(),
                    fragment: None,
                    level: 0,
                    chapter_index: Some(i),
                    char_offset: Some(CharOffset(0)),
                    epub_type: None,
                });
            }
        }
    }
    let vertical = metadata_json
        .get("readingProgression")
        .and_then(|v| v.as_str())
        == Some("rtl");
    Ok(Book {
        title,
        chapters,
        vertical,
        page_progression: if vertical {
            PageProgressionDirection::Rtl
        } else {
            PageProgressionDirection::Ltr
        },
        css,
        images: crate::epub::shared_images(images),
        toc,
        metadata,
        cover,
        ..Book::default()
    })
}

pub(crate) fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let hex = if bytes[i] == b'%' && i + 2 < bytes.len() {
            // 2 バイトが文字の途中で切れていても panic しないよう、バイト列のまま読む。
            std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        } else {
            None
        };
        if let Some(v) = hex {
            out.push(v);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ---------- lightweight markup (RST / Org / AsciiDoc / TeX) ----------

/// Which lightweight markup dialect [`parse_markup_book`]
/// should read. Only the common heading/paragraph/list/emphasis
/// core is converted; macros and includes are never executed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MarkupKind {
    /// reStructuredText.
    RestructuredText,
    /// Org mode.
    Org,
    /// AsciiDoc.
    AsciiDoc,
    /// TeX / LaTeX.
    Tex,
}

/// Open a file of the given markup dialect as a book.
pub fn open_markup(path: &Path, kind: MarkupKind) -> Result<Book> {
    crate::epub::guard(|| open_markup_unguarded(path, kind))
}

fn open_markup_unguarded(path: &Path, kind: MarkupKind) -> Result<Book> {
    let bytes = read_capped(path)?;
    let text = decode_text_bytes(&bytes);
    Ok(parse_markup_book(&text, &title_hint(path), kind))
}

/// Convert markup text of the given dialect into a [`Book`]. `title_hint` names the book when the text has none.
pub fn parse_markup_book(text: &str, title_hint: &str, kind: MarkupKind) -> Book {
    crate::epub::guarded_default(|| {
        let lines: Vec<&str> = text.lines().collect();
        let mut title = title_hint.to_string();
        let mut creators: Vec<String> = Vec::new();
        let mut body = String::new();
        let mut para: Vec<String> = Vec::new();
        let mut list_open = false;
        let mut in_literal = false;
        let flush_para = |body: &mut String, para: &mut Vec<String>| {
            if !para.is_empty() {
                body.push_str(&format!("<p>{}</p>", markup_inline(&para.join(" "), kind)));
                para.clear();
            }
        };
        let close_list = |body: &mut String, open: &mut bool| {
            if *open {
                body.push_str("</ul>");
                *open = false;
            }
        };
        let mut i = 0usize;
        while i < lines.len() {
            let raw = lines[i];
            let line = raw.trim_end();
            let trimmed = line.trim();
            i += 1;
            // Metadata headers.
            match kind {
                MarkupKind::Org if trimmed.to_ascii_lowercase().starts_with("#+title:") => {
                    title = trimmed[8..].trim().to_string();
                    continue;
                }
                MarkupKind::Org if trimmed.to_ascii_lowercase().starts_with("#+author:") => {
                    creators.push(trimmed[9..].trim().to_string());
                    continue;
                }
                MarkupKind::Tex if trimmed.starts_with("\\title{") => {
                    if let Some(inner) = tex_arg(trimmed, "title") {
                        title = inner;
                    }
                    continue;
                }
                MarkupKind::Tex if trimmed.starts_with("\\author{") => {
                    if let Some(inner) = tex_arg(trimmed, "author") {
                        creators.push(inner);
                    }
                    continue;
                }
                _ => {}
            }
            if in_literal {
                if (kind == MarkupKind::Org && trimmed.to_ascii_lowercase().starts_with("#+end_"))
                    || (kind == MarkupKind::AsciiDoc && trimmed == "....")
                    || (kind == MarkupKind::Tex && trimmed.starts_with("\\end{verbatim}"))
                {
                    body.push_str("</pre>");
                    in_literal = false;
                } else {
                    body.push_str(&escape_html(raw));
                    body.push('\n');
                }
                continue;
            }
            if (kind == MarkupKind::Org
                && (trimmed.to_ascii_lowercase().starts_with("#+begin_src")
                    || trimmed.to_ascii_lowercase().starts_with("#+begin_example")))
                || (kind == MarkupKind::AsciiDoc && trimmed == "....")
                || (kind == MarkupKind::Tex && trimmed.starts_with("\\begin{verbatim}"))
            {
                flush_para(&mut body, &mut para);
                close_list(&mut body, &mut list_open);
                body.push_str("<pre>");
                in_literal = true;
                continue;
            }
            // Comments / directives that carry no body text.
            let is_comment = match kind {
                MarkupKind::Org => trimmed.starts_with("#+") || trimmed.starts_with("# "),
                MarkupKind::AsciiDoc => trimmed.starts_with("//"),
                MarkupKind::Tex => {
                    trimmed.starts_with('%')
                        || trimmed.starts_with("\\documentclass")
                        || trimmed.starts_with("\\usepackage")
                        || trimmed.starts_with("\\begin{document}")
                        || trimmed.starts_with("\\end{document}")
                        || trimmed.starts_with("\\maketitle")
                        || trimmed.starts_with("\\tableofcontents")
                }
                MarkupKind::RestructuredText => {
                    trimmed.starts_with(".. ") && !trimmed.starts_with(".. _")
                }
            };
            if is_comment {
                continue;
            }
            // Headings.
            let heading: Option<(usize, String)> = match kind {
                MarkupKind::Org => {
                    let stars = line.chars().take_while(|c| *c == '*').count();
                    if stars >= 1 && line[stars..].starts_with(' ') && stars <= 6 {
                        Some((stars, line[stars..].trim().to_string()))
                    } else {
                        None
                    }
                }
                MarkupKind::AsciiDoc => {
                    let eqs = line.chars().take_while(|c| *c == '=').count();
                    if eqs >= 1 && line[eqs..].starts_with(' ') && eqs <= 6 {
                        Some((eqs, line[eqs..].trim().to_string()))
                    } else {
                        None
                    }
                }
                MarkupKind::Tex => ["chapter", "section", "subsection", "subsubsection"]
                    .iter()
                    .enumerate()
                    .find_map(|(level, name)| {
                        tex_arg(trimmed, name).map(|inner| (level + 1, inner))
                    }),
                MarkupKind::RestructuredText => {
                    // Underline (and optional overline) of one
                    // repeated punctuation character.
                    let next = lines.get(i).map(|l| l.trim()).unwrap_or("");
                    let level = rst_underline_level(next, trimmed.chars().count());
                    if let Some(level) = level.filter(|_| !trimmed.is_empty()) {
                        i += 1; // consume the underline
                        Some((level, trimmed.to_string()))
                    } else if rst_underline_level(trimmed, 1).is_some()
                        && lines
                            .get(i + 1)
                            .is_some_and(|l| rst_underline_level(l.trim(), 1).is_some())
                    {
                        // Overline + title + underline.
                        let label = lines[i].trim().to_string();
                        let level =
                            rst_underline_level(trimmed, label.chars().count()).unwrap_or(1);
                        i += 2;
                        Some((level, label))
                    } else {
                        None
                    }
                }
            };
            if let Some((level, label)) = heading {
                flush_para(&mut body, &mut para);
                close_list(&mut body, &mut list_open);
                let level = level.clamp(1, 6);
                if level == 1 && body.is_empty() && title == title_hint {
                    title = strip_tags(&markup_inline(&label, kind));
                }
                body.push_str(&format!(
                    "<h{level}>{}</h{level}>",
                    markup_inline(&label, kind)
                ));
                continue;
            }
            if trimmed.is_empty() {
                flush_para(&mut body, &mut para);
                close_list(&mut body, &mut list_open);
                continue;
            }
            // List items.
            let item = match kind {
                MarkupKind::Tex => trimmed.strip_prefix("\\item").map(|s| s.trim()),
                _ => ["- ", "* ", "+ "]
                    .iter()
                    .find_map(|marker| trimmed.strip_prefix(marker)),
            };
            if let Some(item) = item {
                flush_para(&mut body, &mut para);
                if !list_open {
                    body.push_str("<ul>");
                    list_open = true;
                }
                body.push_str(&format!("<li>{}</li>", markup_inline(item, kind)));
                continue;
            }
            close_list(&mut body, &mut list_open);
            para.push(trimmed.to_string());
        }
        flush_para(&mut body, &mut para);
        close_list(&mut body, &mut list_open);
        if in_literal {
            body.push_str("</pre>");
        }
        if body.is_empty() {
            body.push_str("<p></p>");
        }
        let mut book = Book {
            title: title.clone(),
            chapters: vec![chapter("index.html", wrap_xhtml(&title, &body), 0)],
            metadata: Metadata {
                titles: vec![title],
                creators,
                ..Metadata::default()
            },
            ..Book::default()
        };
        book.toc = heading_toc(&book, "index.html");
        book
    })
}

fn rst_underline_level(line: &str, min_len: usize) -> Option<usize> {
    let mut chars = line.chars();
    let first = chars.next()?;
    if !"=-~^\"'#_*+".contains(first) || line.chars().count() < min_len.max(2) {
        return None;
    }
    if !line.chars().all(|c| c == first) {
        return None;
    }
    Some(match first {
        '=' => 1,
        '-' => 2,
        '~' => 3,
        '^' => 4,
        _ => 5,
    })
}

/// 各 `{` に対応する `}` の位置（バイト）。対応の取れない `{` は含まない。
fn brace_matches(text: &str) -> std::collections::HashMap<usize, usize> {
    let mut stack: Vec<usize> = Vec::new();
    let mut matches = std::collections::HashMap::new();
    for (i, b) in text.bytes().enumerate() {
        match b {
            b'{' => stack.push(i),
            b'}' => {
                if let Some(open) = stack.pop() {
                    matches.insert(open, i);
                }
            }
            _ => {}
        }
    }
    matches
}

/// `\command{…}` / `\command*{…}` の `{` の位置（`line` の先頭からのバイト数）。
fn tex_arg_open(line: &str, command: &str) -> Option<usize> {
    let rest = line.strip_prefix('\\')?.strip_prefix(command)?;
    let rest = rest.strip_prefix('*').unwrap_or(rest);
    rest.strip_prefix('{')?;
    Some(line.len() - rest.len())
}

fn tex_arg(line: &str, command: &str) -> Option<String> {
    let rest = line.strip_prefix(&format!("\\{command}"))?;
    let rest = rest.strip_prefix('*').unwrap_or(rest);
    let inner = rest.strip_prefix('{')?;
    let end = inner.rfind('}')?;
    Some(inner[..end].trim().to_string())
}

/// 入れ子の `\textbf{…}` などを読む深さの上限。超えた分は、文字としてそのまま出す。
const MAX_MARKUP_DEPTH: usize = 16;
/// 行内記法の変換（再帰を含む 1 回分）の作業量の上限。`steps` は読んだ位置の数で、入力の長さに
/// 「入力の長さの半分 + 32 Ki」を足した量（最大でも 4 Mi）。`bytes` は出す文字列の量で、
/// 入力の長さの 2 倍 + 32 Ki。普通の段落が数回の命令を含むときの読み直しや、記法の印は
/// これより十分に小さい。超えたら、深い所は残りを捨て、いちばん外側は残りを文字として出す。
const MAX_MARKUP_STEPS: usize = 4 * 1024 * 1024;

struct MarkupBudget {
    steps: usize,
    bytes: usize,
}

impl MarkupBudget {
    fn spent(&self) -> bool {
        self.steps == 0 || self.bytes == 0
    }

    /// `n` バイトを出す分を数える。足りなければ使い切って `false`。
    fn charge(&mut self, n: usize) -> bool {
        if n > self.bytes {
            self.bytes = 0;
            false
        } else {
            self.bytes -= n;
            true
        }
    }
}

/// Inline markup for the lightweight dialects: `**bold**`,
/// `*italic*` / `/italic/` (Org), ``code``, and TeX
/// `\textbf{}` / `\emph{}` / `\texttt{}`. Everything else is
/// escaped; no macro expansion beyond these.
fn markup_inline(text: &str, kind: MarkupKind) -> String {
    let mut budget = MarkupBudget {
        steps: text
            .len()
            .saturating_add(text.len() / 2)
            .saturating_add(32 * 1024)
            .min(MAX_MARKUP_STEPS),
        bytes: text.len().saturating_mul(2).saturating_add(32 * 1024),
    };
    markup_inline_bounded(text, kind, 0, &mut budget)
}

fn markup_inline_bounded(
    text: &str,
    kind: MarkupKind,
    depth: usize,
    budget: &mut MarkupBudget,
) -> String {
    if depth > MAX_MARKUP_DEPTH {
        // 深すぎる入れ子は読まずに文字として出す。出す量も、作業量として数える。
        budget.steps = budget.steps.saturating_sub(text.len());
        return if budget.charge(text.len()) {
            escape_html(text)
        } else {
            String::new()
        };
    }
    let mut out = String::new();
    // 残りの文字列は、毎回コピーせず、位置（バイト）で持つ。
    let mut pos = 0usize;
    // `{` と `}` の対応は、1 回だけ調べる。
    let matches = if kind == MarkupKind::Tex {
        brace_matches(text)
    } else {
        Default::default()
    };
    while pos < text.len() {
        if budget.spent() {
            // 作業量の上限に達したら、いちばん外側だけが、残りを文字として出す。
            if depth == 0 {
                out.push_str(&escape_html(&text[pos..]));
            }
            break;
        }
        budget.steps -= 1;
        let rest = &text[pos..];
        let first = rest.chars().next().unwrap_or(' ');
        let mut handled = false;
        if kind == MarkupKind::Tex && first == '\\' {
            for (command, tag) in [
                ("textbf", "strong"),
                ("emph", "em"),
                ("textit", "em"),
                ("texttt", "code"),
                ("underline", "u"),
            ] {
                // 引数は、対応する `}` までを 1 つとして読む（以前は、最後の `}` までを内側とし、
                // 読み進める量は最初の `}` で決めていたので、1 行に命令が 2 つ以上あると、
                // 同じ文字列を何度も出した）。
                let Some(open) = tex_arg_open(rest, command) else {
                    continue;
                };
                let Some(&close) = matches.get(&(pos + open)) else {
                    continue;
                };
                let inner = text[pos + open + 1..close].trim();
                budget.charge(2 * tag.len() + 5);
                let inner = markup_inline_bounded(inner, kind, depth + 1, budget);
                out.push_str(&format!("<{tag}>{inner}</{tag}>"));
                pos = close + 1;
                handled = true;
                break;
            }
            if handled {
                continue;
            }
            // Unknown command: drop the command name, keep a
            // braced argument as plain text.
            let name_len = rest[1..]
                .bytes()
                .take_while(|c| c.is_ascii_alphabetic())
                .count();
            if name_len > 0 {
                let open = pos + 1 + name_len;
                if let Some(&close) = matches.get(&open) {
                    out.push_str(&markup_inline_bounded(
                        &text[open + 1..close],
                        kind,
                        depth + 1,
                        budget,
                    ));
                    pos = close + 1;
                    continue;
                }
                pos += 1 + name_len;
                continue;
            }
        }
        for (marker, tag) in [("**", "strong"), ("``", "code"), ("*", "em")] {
            let found = rest
                .strip_prefix(marker)
                .and_then(|tail| tail.find(marker).filter(|end| *end > 0));
            if let Some(end) = found {
                let inner = &rest[marker.len()..marker.len() + end];
                if !inner.contains('\n') {
                    budget.charge(inner.len() + 2 * tag.len() + 5);
                    out.push_str(&format!("<{tag}>{}</{tag}>", escape_html(inner)));
                    pos += marker.len() + inner.len() + marker.len();
                    handled = true;
                    break;
                }
            }
        }
        if handled {
            continue;
        }
        budget.charge(first.len_utf8());
        out.push_str(&escape_html(&first.to_string()));
        pos += first.len_utf8();
    }
    out
}

// ---------- eReader PDB (PNRdPPrs, DRM-free only) ----------

/// Parse a DRM-free eReader book (`PNRdPPrs`): PalmDOC- or
/// zlib-compressed PML text records, PNG image records and a
/// metadata record, per the public MobileRead description of
/// the DropBook header. DRM variants (compression 260/272,
/// keyed to the purchaser) are rejected; no decryption is
/// attempted.
fn parse_ereader_book(bytes: &[u8], offsets: &[usize], title_hint: &str) -> Result<Book> {
    const MAX_TEXT_BYTES: usize = 64 * 1024 * 1024;
    let record = |index: usize| -> Option<&[u8]> {
        let start = *offsets.get(index)?;
        let end = offsets.get(index + 1).copied().unwrap_or(bytes.len());
        if start > end || end > bytes.len() {
            return None;
        }
        bytes.get(start..end)
    };
    let header = record(0).ok_or(Error::missing("ereader header record"))?;
    if header.len() < 54 {
        return Err(Error::missing("ereader header record"));
    }
    let h_u16 = |at: usize| -> usize { u16::from_be_bytes([header[at], header[at + 1]]) as usize };
    let compression = h_u16(0);
    if compression == 260 || compression == 272 {
        return Err(Error::unsupported("ereader drm"));
    }
    if !matches!(compression, 1 | 2 | 10) {
        return Err(Error::unsupported("ereader compression"));
    }
    let non_text_start = h_u16(12);
    let image_count = h_u16(20);
    let has_metadata = h_u16(24) != 0;
    let footnote_count = h_u16(28);
    let sidebar_count = h_u16(30);
    let image_start = h_u16(40);
    let metadata_start = h_u16(44);
    let footnote_start = h_u16(48);
    let sidebar_start = h_u16(50);
    let last_data = h_u16(52);
    let record_count = offsets.len();
    let decompress = |data: &[u8], cap: usize| -> Result<Vec<u8>> {
        match compression {
            1 => {
                if data.len() > cap {
                    Err(Error::limit_exceeded("ereader text size"))
                } else {
                    Ok(data.to_vec())
                }
            }
            2 => crate::mobi::palmdoc_decompress(data, cap),
            _ => {
                let mut out = Vec::new();
                flate2::read::ZlibDecoder::new(data)
                    .take(cap as u64 + 1)
                    .read_to_end(&mut out)
                    .map_err(|_| Error::unsupported("ereader zlib record"))?;
                if out.len() > cap {
                    return Err(Error::limit_exceeded("ereader text size"));
                }
                Ok(out)
            }
        }
    };
    // Text records run 1..first non-text record. The header's
    // own starts bound the range defensively.
    let mut text_end = if non_text_start > 1 {
        non_text_start
    } else {
        record_count
    };
    for start in [image_start, metadata_start, footnote_start, sidebar_start] {
        if start > 1 && start < text_end {
            text_end = start;
        }
    }
    if text_end <= 1 || text_end > record_count {
        return Err(Error::missing("ereader text records"));
    }
    let mut raw = Vec::new();
    for i in 1..text_end {
        let data = record(i).ok_or(Error::missing("ereader text record"))?;
        let chunk = decompress(data, MAX_TEXT_BYTES - raw.len())?;
        raw.extend(chunk);
    }
    // Declared cp1252; UTF-8 is accepted when it validates so
    // newer/Japanese PML survives.
    let decode_cp1252 = |raw: &[u8]| -> String {
        if std::str::from_utf8(raw).is_ok() {
            String::from_utf8_lossy(raw).into_owned()
        } else {
            encoding_rs::WINDOWS_1252.decode(raw).0.into_owned()
        }
    };
    let pml = decode_cp1252(&raw);

    // Image records: `PNG ` + 32-byte name + 22 unknown bytes +
    // width/height + PNG data.
    let mut images: HashMap<String, Vec<u8>> = HashMap::new();
    let mut total_image_bytes = 0usize;
    if image_count > 0 && image_start > 0 {
        for i in 0..image_count.min(10_000) {
            let Some(data) = record(image_start + i) else {
                break;
            };
            if data.len() < 62 || &data[0..4] != b"PNG " {
                continue;
            }
            let name = String::from_utf8_lossy(&data[4..36])
                .trim_end_matches('\0')
                .trim()
                .to_string();
            if name.is_empty() || name.contains("..") {
                continue;
            }
            let png = &data[62..];
            if png.len() > MAX_IMAGE_BYTES {
                continue;
            }
            total_image_bytes = total_image_bytes.saturating_add(png.len());
            if total_image_bytes > MAX_TOTAL_IMAGE_BYTES {
                return Err(Error::limit_exceeded("total image bytes"));
            }
            images.insert(name, png.to_vec());
        }
    }
    // Footnote/sidebar sections: an id list record followed by
    // one compressed text record per id.
    let read_notes = |start: usize, count: usize| -> Vec<(String, String)> {
        let mut notes = Vec::new();
        if count == 0 || start == 0 || start >= record_count {
            return notes;
        }
        let Some(ids_raw) = record(start) else {
            return notes;
        };
        let ids: Vec<String> = ids_raw
            .split(|b| *b == 0)
            .map(|s| decode_cp1252(s).trim().to_string())
            .filter(|s| !s.is_empty())
            .take(count.min(10_000))
            .collect();
        for (i, id) in ids.into_iter().enumerate() {
            if let Some(data) = record(start + 1 + i) {
                if let Ok(text) = decompress(data, 4 * 1024 * 1024) {
                    notes.push((id, decode_cp1252(&text)));
                }
            }
        }
        notes
    };
    let footnotes = read_notes(footnote_start, footnote_count);
    let sidebars = read_notes(sidebar_start, sidebar_count);
    let _ = last_data;

    // Metadata record: NUL-separated title/author/copyright/
    // publisher/isbn, followed by a `MeTaInFo` record.
    let mut metadata = Metadata::default();
    let mut title = String::new();
    if has_metadata && metadata_start > 0 && metadata_start < record_count {
        if let Some(data) = record(metadata_start) {
            let fields: Vec<String> = data
                .split(|b| *b == 0)
                .map(|s| decode_cp1252(s).trim().to_string())
                .collect();
            if let Some(t) = fields.first().filter(|t| !t.is_empty()) {
                title = t.clone();
            }
            if let Some(author) = fields.get(1).filter(|a| !a.is_empty()) {
                metadata.creators.push(author.clone());
            }
            if let Some(rights) = fields.get(2).filter(|r| !r.is_empty()) {
                metadata.rights = Some(rights.clone());
            }
            if let Some(publisher) = fields.get(3).filter(|p| !p.is_empty()) {
                metadata.publisher = Some(publisher.clone());
            }
            if let Some(isbn) = fields.get(4).filter(|i| !i.is_empty()) {
                metadata.identifier = Some(isbn.clone());
            }
        }
    }
    // Invisible PML metadata block as a fallback.
    for (key, slot) in [
        ("TITLE", 0usize),
        ("AUTHOR", 1),
        ("PUBLISHER", 2),
        ("EISBN", 3),
    ] {
        if let Some(value) = pml_meta_value(&pml, key) {
            match slot {
                0 if title.is_empty() => title = value,
                1 if metadata.creators.is_empty() => metadata.creators.push(value),
                2 if metadata.publisher.is_none() => metadata.publisher = Some(value),
                3 if metadata.identifier.is_none() => metadata.identifier = Some(value),
                _ => {}
            }
        }
    }
    if title.is_empty() {
        let db_name = bytes[..32]
            .split(|b| *b == 0)
            .next()
            .map(|name| decode_cp1252(name).trim().to_string())
            .filter(|name| !name.is_empty());
        title = db_name.unwrap_or_else(|| title_hint.to_string());
    }
    metadata.titles = vec![title.clone()];

    let (chapters, toc) = pml_to_chapters(&pml, &title, &footnotes, &sidebars);
    if chapters.is_empty() {
        return Err(Error::missing("ereader text"));
    }
    let cover = images
        .keys()
        .find(|name| name.eq_ignore_ascii_case("cover.png"))
        .map(|name| crate::epub::Cover {
            href: name.clone(),
            media_type: "image/png".to_string(),
        });
    Ok(Book {
        title,
        chapters,
        images: crate::epub::shared_images(images),
        toc,
        metadata,
        cover,
        ..Book::default()
    })
}

fn pml_meta_value(pml: &str, key: &str) -> Option<String> {
    let head = &pml[..pml.floor_char_boundary(8192)];
    let at = head.find(&format!("{key}=\""))? + key.len() + 2;
    let end = head[at..].find('"')? + at;
    let value = head[at..end].trim().to_string();
    (!value.is_empty()).then_some(value)
}

/// Convert PML to chapters. `\x...\x` (and `\Xn`) start a
/// chapter; footnote/sidebar bodies are appended to the last
/// chapter as anchored asides so `\Fn`/`\Sd` links resolve.
fn pml_to_chapters(
    pml: &str,
    title: &str,
    footnotes: &[(String, String)],
    sidebars: &[(String, String)],
) -> (Vec<Chapter>, Vec<TocEntry>) {
    // Split into (level, chapter title, body pml) at \x / \Xn.
    let mut sections: Vec<(usize, String, String)> = vec![(0, String::new(), String::new())];
    let chars: Vec<char> = pml.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() && (chars[i + 1] == 'x' || chars[i + 1] == 'X') {
            let mut j = i + 2;
            let mut level = 0usize;
            if chars[i + 1] == 'X' && j < chars.len() && chars[j].is_ascii_digit() {
                level = chars[j].to_digit(10).unwrap_or(0) as usize;
                j += 1;
            }
            // Chapter title runs to the matching \x / \Xn.
            let mut label = String::new();
            let mut k = j;
            let mut closed = false;
            while k < chars.len() {
                if chars[k] == '\\'
                    && k + 1 < chars.len()
                    && (chars[k + 1] == 'x' || chars[k + 1] == 'X')
                {
                    closed = true;
                    break;
                }
                label.push(chars[k]);
                k += 1;
            }
            if closed {
                let label = pml_plain(&label);
                sections.push((level, label, String::new()));
                // Skip the closing tag (and its level digit).
                i = k + 2;
                if i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
                continue;
            }
        }
        sections.last_mut().unwrap().2.push(chars[i]);
        i += 1;
    }
    // Drop an empty front section when real chapters follow.
    if sections.len() > 1 && pml_plain(&sections[0].2).trim().is_empty() {
        sections.remove(0);
    }
    let mut chapters = Vec::new();
    let mut toc = Vec::new();
    for (index, (level, label, body_pml)) in sections.iter().enumerate() {
        let mut body = String::new();
        if !label.trim().is_empty() {
            body.push_str(&format!("<h1>{}</h1>", escape_html(label.trim())));
        }
        body.push_str(&pml_body_html(body_pml));
        if index + 1 == sections.len() {
            for (id, text) in footnotes.iter().chain(sidebars.iter()) {
                body.push_str(&format!(
                    "<aside id=\"{}\" epub:type=\"footnote\">{}</aside>",
                    escape_html(id),
                    pml_body_html(text)
                ));
            }
        }
        if body.trim().is_empty() {
            body.push_str("<p></p>");
        }
        let href = format!("chapter{}.html", index + 1);
        if !label.trim().is_empty() {
            toc.push(TocEntry {
                label: label.trim().to_string(),
                href: href.clone(),
                fragment: None,
                level: *level,
                chapter_index: Some(index),
                char_offset: Some(CharOffset(0)),
                epub_type: None,
            });
        }
        chapters.push(chapter(&href, wrap_xhtml(title, &body), index));
    }
    (chapters, toc)
}

/// PML with all tags removed (chapter labels, emptiness).
fn pml_plain(pml: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = pml.chars().collect();
    let mut i = 0usize;
    let mut invisible = false;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            if chars[i + 1] == 'v' {
                invisible = !invisible;
                i += 2;
                continue;
            }
            let (consumed, text) = pml_tag(&chars, i);
            if !invisible {
                if let Some(text) = text {
                    out.push_str(&text);
                }
            }
            i += consumed.max(1);
        } else {
            if !invisible {
                out.push(chars[i]);
            }
            i += 1;
        }
    }
    out
}

/// One PML tag at `chars[i] == '\\'`: (chars consumed, literal
/// text the tag stands for, if any). Style tags are handled by
/// the HTML converter, which shares this scanner for the
/// argument-carrying tags.
fn pml_tag(chars: &[char], i: usize) -> (usize, Option<String>) {
    let Some(&tag) = chars.get(i + 1) else {
        return (1, None);
    };
    match tag {
        '\\' => (2, Some("\\".to_string())),
        '-' => (2, Some("\u{00ad}".to_string())),
        'a' => {
            // \aXXX decimal Windows-1252 code.
            let digits: String = chars[i + 2..]
                .iter()
                .take(3)
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if digits.len() == 3 {
                let byte = digits.parse::<u8>().unwrap_or(b'?');
                let text = encoding_rs::WINDOWS_1252.decode(&[byte]).0.into_owned();
                (5, Some(text))
            } else {
                (2, None)
            }
        }
        'U' => {
            let hex: String = chars[i + 2..]
                .iter()
                .take(4)
                .take_while(|c| c.is_ascii_hexdigit())
                .collect();
            if hex.len() == 4 {
                let c = u32::from_str_radix(&hex, 16)
                    .ok()
                    .and_then(char::from_u32)
                    .unwrap_or('\u{fffd}');
                (6, Some(c.to_string()))
            } else {
                (2, None)
            }
        }
        _ => (2, None),
    }
}

/// PML body to HTML paragraphs with inline styles, images and
/// links. Unknown tags are dropped, their text kept.
fn pml_body_html(pml: &str) -> String {
    // Footnote/sidebar definitions at the end of the PML are
    // not body text.
    let pml = match pml.find("<footnote").or_else(|| pml.find("<sidebar")) {
        Some(at) => &pml[..at],
        None => pml,
    };
    let chars: Vec<char> = pml.chars().collect();
    let mut out = String::new();
    let mut para = String::new();
    let mut invisible = false;
    let mut bold = false;
    let mut italic = false;
    let mut underline = false;
    let mut strike = false;
    let mut smallcaps = false;
    let mut align: Option<&str> = None;
    let flush = |out: &mut String, para: &mut String, align: Option<&str>| {
        let text = para.trim().to_string();
        para.clear();
        if !text.is_empty() {
            match align {
                Some(a) => out.push_str(&format!("<p style=\"text-align:{a}\">{text}</p>")),
                None => out.push_str(&format!("<p>{text}</p>")),
            }
        }
    };
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && i + 1 < chars.len() {
            let tag = chars[i + 1];
            // Argument tags: \m="img", \q="#a", \Q="a",
            // \Fn="id", \Sd="id", \w="50%", \T="50%",
            // \Cn="title".
            let arg_tag = |chars: &[char], i: usize, name_len: usize| -> Option<(String, usize)> {
                let rest: String = chars[i + 1 + name_len..].iter().take(300).collect();
                let inner = rest.strip_prefix("=\"")?;
                let end = inner.find('"')?;
                Some((
                    inner[..end].to_string(),
                    1 + name_len + 2 + inner[..end].chars().count() + 1,
                ))
            };
            match tag {
                'v' => {
                    invisible = !invisible;
                    i += 2;
                    continue;
                }
                'p' => {
                    flush(&mut out, &mut para, align);
                    out.push_str("<hr/>");
                    i += 2;
                    continue;
                }
                'b' | 'B' => {
                    para.push_str(if bold { "</strong>" } else { "<strong>" });
                    bold = !bold;
                    i += 2;
                    continue;
                }
                'i' => {
                    para.push_str(if italic { "</em>" } else { "<em>" });
                    italic = !italic;
                    i += 2;
                    continue;
                }
                'u' => {
                    para.push_str(if underline { "</u>" } else { "<u>" });
                    underline = !underline;
                    i += 2;
                    continue;
                }
                'o' => {
                    para.push_str(if strike { "</s>" } else { "<s>" });
                    strike = !strike;
                    i += 2;
                    continue;
                }
                'k' => {
                    para.push_str(if smallcaps {
                        "</span>"
                    } else {
                        "<span style=\"font-variant:small-caps\">"
                    });
                    smallcaps = !smallcaps;
                    i += 2;
                    continue;
                }
                'c' => {
                    flush(&mut out, &mut para, align);
                    align = if align == Some("center") {
                        None
                    } else {
                        Some("center")
                    };
                    i += 2;
                    continue;
                }
                'r' => {
                    flush(&mut out, &mut para, align);
                    align = if align == Some("right") {
                        None
                    } else {
                        Some("right")
                    };
                    i += 2;
                    continue;
                }
                'S' if i + 2 < chars.len() && chars[i + 2] == 'p' => {
                    // \Sp toggles superscript; tracked by a
                    // sentinel in the paragraph is overkill, so
                    // emit balanced tags via a counter-free
                    // approach: alternate on presence.
                    if para.matches("<sup>").count() > para.matches("</sup>").count() {
                        para.push_str("</sup>");
                    } else {
                        para.push_str("<sup>");
                    }
                    i += 3;
                    continue;
                }
                'S' if i + 2 < chars.len() && chars[i + 2] == 'b' => {
                    if para.matches("<sub>").count() > para.matches("</sub>").count() {
                        para.push_str("</sub>");
                    } else {
                        para.push_str("<sub>");
                    }
                    i += 3;
                    continue;
                }
                'F' if i + 2 < chars.len() && chars[i + 2] == 'n' => {
                    if let Some((id, consumed)) = arg_tag(&chars, i, 2) {
                        para.push_str(&format!(
                            "<a href=\"#{}\" epub:type=\"noteref\">",
                            escape_html(&id)
                        ));
                        i += consumed;
                    } else {
                        para.push_str("</a>");
                        i += 3;
                    }
                    continue;
                }
                'S' if i + 2 < chars.len() && chars[i + 2] == 'd' => {
                    if let Some((id, consumed)) = arg_tag(&chars, i, 2) {
                        para.push_str(&format!("<a href=\"#{}\">", escape_html(&id)));
                        i += consumed;
                    } else {
                        para.push_str("</a>");
                        i += 3;
                    }
                    continue;
                }
                'm' => {
                    if let Some((name, consumed)) = arg_tag(&chars, i, 1) {
                        flush(&mut out, &mut para, align);
                        out.push_str(&format!(
                            "<p><img src=\"{}\" alt=\"\"/></p>",
                            escape_html(&name)
                        ));
                        i += consumed;
                    } else {
                        i += 2;
                    }
                    continue;
                }
                'q' => {
                    if let Some((href, consumed)) = arg_tag(&chars, i, 1) {
                        para.push_str(&format!("<a href=\"{}\">", escape_html(&href)));
                        i += consumed;
                    } else {
                        para.push_str("</a>");
                        i += 2;
                    }
                    continue;
                }
                'Q' => {
                    if let Some((id, consumed)) = arg_tag(&chars, i, 1) {
                        para.push_str(&format!("<a id=\"{}\"></a>", escape_html(&id)));
                        i += consumed;
                    } else {
                        i += 2;
                    }
                    continue;
                }
                'w' => {
                    flush(&mut out, &mut para, align);
                    out.push_str("<hr/>");
                    i += arg_tag(&chars, i, 1).map(|(_, n)| n).unwrap_or(2);
                    continue;
                }
                'T' | 'C' => {
                    // Indent / chapter-listing mark: no body text.
                    let name_len =
                        if tag == 'C' && i + 2 < chars.len() && chars[i + 2].is_ascii_digit() {
                            2
                        } else {
                            1
                        };
                    i += arg_tag(&chars, i, name_len).map(|(_, n)| n).unwrap_or(2);
                    continue;
                }
                _ => {
                    let (consumed, text) = pml_tag(&chars, i);
                    if !invisible {
                        if let Some(text) = text {
                            para.push_str(&escape_html(&text));
                        }
                    }
                    i += consumed.max(1);
                    continue;
                }
            }
        }
        if invisible {
            i += 1;
            continue;
        }
        if c == '\n' {
            // Blank line ends a paragraph; single newline is a
            // space (PML wraps at line ends).
            if chars.get(i + 1) == Some(&'\n') {
                flush(&mut out, &mut para, align);
            } else if !para.ends_with(' ') && !para.is_empty() {
                para.push(' ');
            }
            i += 1;
            continue;
        }
        if c != '\r' {
            para.push_str(&escape_html(&c.to_string()));
        }
        i += 1;
    }
    flush(&mut out, &mut para, align);
    out
}

#[cfg(test)]
mod tests {
    // ---- markup_inline: 深さと作業量の上限を置く前の実装と、普通の入力で同じ出力になること ----

    fn markup_inline_reference(text: &str, kind: MarkupKind) -> String {
        let mut out = String::new();
        let chars: Vec<char> = text.chars().collect();
        let mut i = 0usize;
        while i < chars.len() {
            let rest: String = chars[i..].iter().collect();
            let mut handled = false;
            if kind == MarkupKind::Tex && chars[i] == '\\' {
                for (command, tag) in [
                    ("textbf", "strong"),
                    ("emph", "em"),
                    ("textit", "em"),
                    ("texttt", "code"),
                    ("underline", "u"),
                ] {
                    if let Some(inner) = tex_arg(&rest, command) {
                        let consumed = rest.find('}').map(|p| p + 1).unwrap_or(rest.len());
                        out.push_str(&format!(
                            "<{tag}>{}</{tag}>",
                            markup_inline_reference(&inner, kind)
                        ));
                        i += rest[..consumed].chars().count();
                        handled = true;
                        break;
                    }
                }
                if handled {
                    continue;
                }
                // Unknown command: drop the command name, keep a
                // braced argument as plain text.
                let name_len = rest[1..]
                    .chars()
                    .take_while(|c| c.is_ascii_alphabetic())
                    .count();
                if name_len > 0 {
                    let after: String = rest.chars().skip(1 + name_len).collect();
                    if let Some(inner) = after
                        .strip_prefix('{')
                        .and_then(|s| s.rfind('}').map(|end| s[..end].to_string()))
                    {
                        out.push_str(&markup_inline_reference(&inner, kind));
                        i += 1 + name_len + inner.chars().count() + 2;
                    } else {
                        i += 1 + name_len;
                    }
                    continue;
                }
            }
            for (marker, tag) in [("**", "strong"), ("``", "code"), ("*", "em")] {
                let found = rest
                    .strip_prefix(marker)
                    .and_then(|tail| tail.find(marker).filter(|end| *end > 0));
                if let Some(end) = found {
                    let inner = &rest[marker.len()..marker.len() + end];
                    if !inner.contains('\n') {
                        out.push_str(&format!("<{tag}>{}</{tag}>", escape_html(inner)));
                        i += marker.len() + inner.chars().count() + marker.len();
                        handled = true;
                        break;
                    }
                }
            }
            if handled {
                continue;
            }
            out.push_str(&escape_html(&chars[i].to_string()));
            i += 1;
        }
        out
    }

    #[test]
    fn markup_inline_matches_the_reference_on_small_inputs() {
        // 記号の組み合わせを総当たりする（長さ 8 まで、約 8 万通り）。
        let alphabet = ['\\', '{', '}', '*', 'a', ' ', 'é', '`'];
        let mut count = 0usize;
        let mut buf = Vec::new();
        fn go(buf: &mut Vec<usize>, alphabet: &[char], left: usize, count: &mut usize) {
            let text: String = buf.iter().map(|&i| alphabet[i]).collect();
            // 変更前は、`{` と `}` の対応を取らず、1 行に `}` が 2 つ以上あると同じ文字列を
            // 繰り返し出した（直した）。突き合わせるのは、`{…}` が高々 1 組で対応の取れた入力と、
            // TeX 以外の記法。
            let pairs = brace_matches(&text).len();
            let braces_agree = pairs <= 1
                && text.matches('{').count() == pairs
                && text.matches('}').count() == pairs;
            for kind in [MarkupKind::Tex, MarkupKind::Org] {
                if kind == MarkupKind::Tex && !braces_agree {
                    continue;
                }
                assert_eq!(
                    markup_inline(&text, kind),
                    markup_inline_reference(&text, kind),
                    "{text:?} {kind:?}"
                );
            }
            *count += 1;
            if left == 0 {
                return;
            }
            for i in 0..alphabet.len() {
                buf.push(i);
                go(buf, alphabet, left - 1, count);
                buf.pop();
            }
        }
        go(&mut buf, &alphabet, 6, &mut count);
        assert!(count > 100_000);
        for text in [
            r"\textbf{太字} です。",
            r"\section{見出し} 本文 *em* **strong** ``code``",
            "日本語の *強調* と **太字** と ``等幅`` の段落。",
        ] {
            for kind in [MarkupKind::Tex, MarkupKind::Org] {
                assert_eq!(
                    markup_inline(text, kind),
                    markup_inline_reference(text, kind)
                );
            }
        }
    }

    #[test]
    fn tex_commands_use_the_matching_brace() {
        let tex = |t: &str| markup_inline(t, MarkupKind::Tex);
        assert_eq!(
            tex(r"\textbf{太字} と \emph{強調} と \texttt{code} です。"),
            "<strong>太字</strong> と <em>強調</em> と <code>code</code> です。"
        );
        assert_eq!(
            tex(r"\textbf{a \textit{b} c} d"),
            "<strong>a <em>b</em> c</strong> d"
        );
        assert_eq!(tex(r"\unknown{引数} と \other{x}"), "引数 と x");
        assert_eq!(tex(r"\textbf{閉じない"), "{閉じない");
    }

    #[test]
    fn nested_tex_commands_stay_linear() {
        crate::test_scaling::assert_not_quadratic("入れ子の TeX の命令", 10_000, |depth| {
            let text = format!("{}x{}", "\\textbf{".repeat(depth), "}".repeat(depth));
            let start = std::time::Instant::now();
            let out = markup_inline(&text, MarkupKind::Tex);
            let took = start.elapsed();
            assert!(out.len() < text.len() * 8, "{} バイト", out.len());
            took
        });
        let begins = "\\begin{".repeat(60_000);
        let out = markup_inline(&begins, MarkupKind::Tex);
        assert!(out.len() < begins.len() * 8, "{} バイト", out.len());
    }

    #[test]
    fn pml_meta_value_cut_inside_a_multibyte_char_does_not_panic() {
        // 8192 バイトの上限が 3 バイト文字の途中に当たる。
        let pml = format!("{}title=\"題\"", "あ".repeat(2731));
        assert!(super::pml_meta_value(&pml, "title").is_none());
        assert_eq!(
            super::pml_meta_value("title=\"題\"", "title").as_deref(),
            Some("題")
        );
    }

    #[test]
    fn cbt_tar_comic_and_gzip() {
        // Self-generated tar with ComicInfo + two pages.
        fn tar_entry(name: &str, data: &[u8]) -> Vec<u8> {
            let mut header = vec![0u8; 512];
            header[..name.len()].copy_from_slice(name.as_bytes());
            header[100..108].copy_from_slice(b"0000644\0");
            header[108..116].copy_from_slice(b"0000000\0");
            header[116..124].copy_from_slice(b"0000000\0");
            header[124..136].copy_from_slice(format!("{:011o}\0", data.len()).as_bytes());
            header[136..148].copy_from_slice(b"00000000000\0");
            header[156] = b'0';
            header[257..263].copy_from_slice(b"ustar\0");
            header[263..265].copy_from_slice(b"00");
            for b in &mut header[148..156] {
                *b = b' ';
            }
            let sum: u32 = header.iter().map(|b| u32::from(*b)).sum();
            header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
            let mut out = header;
            out.extend_from_slice(data);
            out.resize(out.len().div_ceil(512) * 512, 0);
            out
        }
        let png = b"\x89PNG\r\n\x1a\n";
        let mut tar = Vec::new();
        tar.extend(tar_entry(
            "ComicInfo.xml",
            "<ComicInfo><Title>自前漫画</Title><Manga>No</Manga></ComicInfo>".as_bytes(),
        ));
        tar.extend(tar_entry("p2.webp", png));
        tar.extend(tar_entry("p1.avif", png));
        tar.extend(vec![0u8; 1024]);
        let book = parse_cbt_book(&tar, Path::new("comic.cbt")).unwrap();
        assert_eq!(book.title, "自前漫画");
        assert!(book.fixed_layout);
        assert_eq!(book.fixed_layout_pages.len(), 2);
        assert_eq!(book.fixed_layout_pages[0].href, "p1.avif");
        assert_eq!(
            book.page_progression,
            crate::epub::PageProgressionDirection::Ltr
        );
        // Gzip variant.
        use std::io::Write as _;
        let mut gz = Vec::new();
        flate2::write::GzEncoder::new(&mut gz, flate2::Compression::default())
            .write_all(&tar)
            .unwrap();
        let book = parse_cbt_book(&gz, Path::new("comic.cbt.gz")).unwrap();
        assert_eq!(book.fixed_layout_pages.len(), 2);
        assert!(parse_cbt_book(b"not a tar", Path::new("x.cbt")).is_err());
    }

    #[test]
    fn ereader_pdb_pml_book() {
        // Self-generated DRM-free eReader PDB: zlib PML text,
        // one PNG image record, metadata + footnote records.
        use std::io::Write as _;
        let zlib = |data: &[u8]| -> Vec<u8> {
            let mut out = Vec::new();
            flate2::write::ZlibEncoder::new(&mut out, flate2::Compression::default())
                .write_all(data)
                .unwrap();
            out
        };
        let pml = "\\vTITLE=\"自前eReader\" AUTHOR=\"自前 太郎\"\\v\n\
                   \\x第一章\\x\n朝が\\B来た\\B。\\Fn=\"n1\"1\\Fn\n\n\
                   \\m=\"cover.png\"\n\\x第二章\\x\n海が\\i見えた\\i。\n";
        let png = b"\x89PNG\r\n\x1a\n";
        let mut image_record = Vec::new();
        image_record.extend_from_slice(b"PNG ");
        let mut name = b"cover.png".to_vec();
        name.resize(32, 0);
        image_record.extend_from_slice(&name);
        image_record.resize(58, 0);
        image_record.extend_from_slice(&1u16.to_be_bytes());
        image_record.extend_from_slice(&1u16.to_be_bytes());
        image_record.extend_from_slice(png);
        // Records: 0 header, 1 text, 2 image, 3 metadata,
        // 4 MeTaInFo, 5 footnote ids, 6 footnote text.
        let mut header = vec![0u8; 132];
        let put = |header: &mut Vec<u8>, at: usize, v: u16| {
            header[at..at + 2].copy_from_slice(&v.to_be_bytes());
        };
        put(&mut header, 0, 10); // zlib
        put(&mut header, 6, 2515);
        put(&mut header, 12, 2); // first non-text record
        put(&mut header, 20, 1); // images
        put(&mut header, 24, 1); // metadata present
        put(&mut header, 28, 1); // footnotes
        put(&mut header, 34, 2560);
        put(&mut header, 40, 2); // image start
        put(&mut header, 44, 3); // metadata start
        put(&mut header, 48, 5); // footnote start
        put(&mut header, 50, 7); // sidebar start (none)
        put(&mut header, 52, 6); // last data record
        let metadata = "自前eReader\0自前 太郎\0\0自前出版\0isbn-1\0".as_bytes();
        let records: Vec<Vec<u8>> = vec![
            header,
            zlib(pml.as_bytes()),
            image_record,
            metadata.to_vec(),
            b"MeTaInFo\0".to_vec(),
            b"n1\0".to_vec(),
            zlib("注の本文です。".as_bytes()),
        ];
        let mut out = vec![0u8; 78];
        out[60..68].copy_from_slice(b"PNRdPPrs");
        out[76..78].copy_from_slice(&(records.len() as u16).to_be_bytes());
        let mut offset = 78 + records.len() * 8 + 2;
        for record in &records {
            out.extend((offset as u32).to_be_bytes());
            out.extend([0, 0, 0, 1]);
            offset += record.len();
        }
        out.extend([0, 0]);
        for record in &records {
            out.extend(record);
        }
        let book = parse_pdb_book(&out, "hint").unwrap();
        assert_eq!(book.title, "自前eReader");
        assert_eq!(book.metadata.creators, vec!["自前 太郎"]);
        assert_eq!(book.metadata.publisher.as_deref(), Some("自前出版"));
        assert_eq!(book.chapters.len(), 2);
        assert_eq!(book.toc.len(), 2);
        assert!(book.chapters[0].xhtml.contains("<strong>来た</strong>"));
        assert!(book.chapters[0].xhtml.contains("cover.png"));
        assert!(book.cover.is_some());
        assert!(book.chapters[1].xhtml.contains("注の本文です。"));
        // DRM variant is rejected.
        let mut drm = out.clone();
        let header_at = 78 + records.len() * 8 + 2;
        drm[header_at..header_at + 2].copy_from_slice(&260u16.to_be_bytes());
        assert!(parse_pdb_book(&drm, "hint").is_err());
    }

    #[test]
    fn fbz_webpub_and_markup_books() {
        let dir = std::env::temp_dir().join("hayate-formats-test2");
        std::fs::create_dir_all(&dir).unwrap();
        // FBZ: zip holding one .fb2.
        let fbz = dir.join("book.fbz");
        write_zip(
            &fbz,
            &[(
                "book.fb2",
                "<FictionBook><description><title-info><book-title>自前FBZ</book-title></title-info></description><body><section><p>本文です。</p></section></body></FictionBook>".as_bytes(),
            )],
        );
        let book = open_fbz(&fbz).unwrap();
        assert_eq!(book.title, "自前FBZ");

        // WebPub: manifest + XHTML chapter + cover.
        let webpub = dir.join("book.webpub");
        write_zip(
            &webpub,
            &[
                (
                    "manifest.json",
                    r#"{"metadata":{"title":"自前WebPub","author":"自前 太郎","language":"ja","readingProgression":"rtl"},"readingOrder":[{"href":"c1.xhtml","type":"application/xhtml+xml","title":"第一章"}],"resources":[{"href":"cover.png","type":"image/png","rel":"cover"}],"toc":[{"title":"第一章","href":"c1.xhtml"}]}"#.as_bytes(),
                ),
                (
                    "c1.xhtml",
                    "<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><h1>第一章</h1><p>朝が来た。</p></body></html>".as_bytes(),
                ),
                ("cover.png", b"\x89PNG\r\n\x1a\n"),
            ],
        );
        let book = open_webpub(&webpub).unwrap();
        assert_eq!(book.title, "自前WebPub");
        assert_eq!(book.metadata.creators, vec!["自前 太郎"]);
        assert!(book.vertical);
        assert_eq!(book.toc.len(), 1);
        assert!(book.cover.is_some());

        // Lightweight markup dialects.
        let rst = parse_markup_book(
            "題名\n====\n\n第一章\n------\n\n本文**太字**です。\n\n- 一つ\n- 二つ\n",
            "hint",
            MarkupKind::RestructuredText,
        );
        assert_eq!(rst.title, "題名");
        assert!(rst.chapters[0].xhtml.contains("<strong>太字</strong>"));
        assert!(rst.chapters[0].xhtml.contains("<li>一つ</li>"));
        let org = parse_markup_book(
            "#+TITLE: Org題\n#+AUTHOR: 著者\n* 第一章\n本文です。\n",
            "hint",
            MarkupKind::Org,
        );
        assert_eq!(org.title, "Org題");
        assert_eq!(org.metadata.creators, vec!["著者"]);
        let adoc = parse_markup_book(
            "= 題\n\n== 節\n\n本文です。\n",
            "hint",
            MarkupKind::AsciiDoc,
        );
        assert_eq!(adoc.title, "題");
        assert!(adoc.chapters[0].xhtml.contains("<h2>節</h2>"));
        let tex = parse_markup_book(
            "\\title{TeX題}\n\\author{著者}\n\\begin{document}\n\\chapter{第一章}\n本文\\textbf{太字}です。\n\\end{document}\n",
            "hint",
            MarkupKind::Tex,
        );
        assert_eq!(tex.title, "TeX題");
        assert!(tex.chapters[0].xhtml.contains("<strong>太字</strong>"));
    }

    use super::*;

    #[test]
    fn open_bytes_reads_each_format_from_memory() {
        let md = open_bytes(b"# Heading\n\nBody.", Format::Markdown).unwrap();
        assert!(!md.chapters.is_empty());
        let html = open_bytes(
            "<html><body><p>本文</p></body></html>".as_bytes(),
            Format::Html,
        )
        .unwrap();
        assert!(html.chapters[0].xhtml.contains("本文"));
        let aozora = open_bytes("題名\n著者\n\n本文です。".as_bytes(), Format::Aozora).unwrap();
        assert!(!aozora.chapters.is_empty());
        let mobi = include_bytes!("../tests/fixtures/sample.mobi");
        let from_memory = open_bytes(mobi, Format::Mobi).unwrap();
        assert!(!from_memory.chapters.is_empty());
        // Wrong format for the bytes: an error, not a panic.
        assert!(open_bytes(b"plain text", Format::Mobi).is_err());
        assert!(open_bytes(b"plain text", Format::Epub).is_err());
        assert!(open_bytes(b"plain text", Format::Pdf).is_err());
        assert!(open_bytes(b"plain text", Format::Pdb).is_err());
        assert!(open_bytes(b"plain text", Format::Kfx).is_err());
    }
    use std::io::Write;

    // ---- heading_toc: 探し方を線形にする前の実装と、同じ目次になること ----

    /// 線形の探し方にする前の、1 文字ずつずらして比べる実装。
    fn heading_offsets_reference(plain: &str, labels: &[String]) -> Vec<Option<usize>> {
        let plain: Vec<char> = plain.chars().collect();
        let mut search_from = 0usize;
        let mut out = Vec::new();
        for label in labels {
            let label_chars: Vec<char> = label.chars().collect();
            let offset = if label_chars.len() > plain.len() {
                None
            } else {
                (search_from..=plain.len() - label_chars.len())
                    .find(|&i| plain[i..i + label_chars.len()] == label_chars[..])
            };
            if let Some(offset) = offset {
                search_from = offset + label_chars.len();
            }
            out.push(offset);
        }
        out
    }

    #[test]
    fn heading_finder_agrees_with_the_one_character_at_a_time_search() {
        // 小さな文字の集合から、くり返しと重なりの多い本文と見出しを作る。
        let alphabet = ['a', 'b', 'あ', '漢', 'é', '\u{1F600}'];
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        for _ in 0..400 {
            let plain: String = (0..next(60))
                .map(|_| alphabet[next(alphabet.len())])
                .collect();
            let labels: Vec<String> = (0..next(8))
                .map(|_| {
                    (0..1 + next(5))
                        .map(|_| alphabet[next(alphabet.len())])
                        .collect()
                })
                .collect();
            let expected = heading_offsets_reference(&plain, &labels);
            let mut finder = HeadingFinder::new(&plain);
            let got: Vec<Option<usize>> = labels.iter().map(|l| finder.find(l)).collect();
            assert_eq!(got, expected, "plain={plain:?} labels={labels:?}");
        }
    }

    #[test]
    fn heading_toc_keeps_its_offsets() {
        let html =
            "<html><body><h1>第一章</h1><p>はじめ。</p><h2><ruby>節<rt>ふ</rt></ruby></h2><p>つづき。</p>\
<h2>さいご</h2><p>おわり。</p><h3>第一章</h3><h2></h2><h4>見出しでない</h4></body></html>";
        let book = parse_html_book(html, "hint");
        let got: Vec<(&str, usize, Option<usize>)> = book
            .toc
            .iter()
            .map(|e| (e.label.as_str(), e.level, e.char_offset.map(|o| o.get())))
            .collect();
        // 「節ふ」は本文に無い（ルビの読みは本文に入らない）ので位置が無く、
        // 位置が無い見出しは、次の見出しを探す出発点を動かさない。
        assert_eq!(
            got,
            vec![
                ("第一章", 0, Some(0)),
                ("節ふ", 1, None),
                ("さいご", 1, Some(16)),
                ("第一章", 2, Some(25)),
            ]
        );
        // 1 文字ずつ探していた実装と同じ位置になる。
        let plain = crate::epub::chapter_plain_text(&book.chapters[0]);
        let labels: Vec<String> = book.toc.iter().map(|e| e.label.clone()).collect();
        let expected = heading_offsets_reference(&plain, &labels);
        let actual: Vec<Option<usize>> = book
            .toc
            .iter()
            .map(|e| e.char_offset.map(|o| o.get()))
            .collect();
        assert_eq!(actual, expected);
    }

    #[test]
    fn heading_finder_stops_reading_when_its_budget_is_used_up() {
        let plain = "a".repeat(1000) + "bc";
        // 1 つ目は見つからず、残り全部の 1002 バイトを読む。
        let mut finder = HeadingFinder::with_budget(&plain, 1500);
        assert_eq!(finder.find("zz"), None);
        // 2 つ目は見つかるが、読む量がもう足りないので探さない。
        assert_eq!(finder.find("bc"), None);
        // 予算が足りていれば見つかる。
        let mut finder = HeadingFinder::with_budget(&plain, 5000);
        assert_eq!(finder.find("zz"), None);
        assert_eq!(finder.find("bc"), Some(1000));
    }

    /// 見出しの数が多く、どれも本文に見つからない入力でも、探す量に上限があるので終わる。
    #[test]
    fn many_headings_that_are_not_in_the_text_do_not_make_the_toc_quadratic() {
        let mut html = String::from("<html><body>");
        for i in 0..2000 {
            html.push_str(&format!("<h1><ruby>a<rt>zz</rt></ruby>q{i}</h1>"));
        }
        html.push_str(&format!("<p>{}</p></body></html>", "a".repeat(200_000)));
        let start = std::time::Instant::now();
        let book = parse_html_book(&html, "hint");
        assert_eq!(book.toc.len(), 2000);
        assert!(book.toc.iter().all(|e| e.char_offset.is_none()));
        assert!(
            start.elapsed() < std::time::Duration::from_secs(20),
            "{:?}",
            start.elapsed()
        );
    }

    #[test]
    fn html_book_title_style_toc() {
        let book = parse_html_book(
            "<html><head><title>題名</title><style>p{color:red}</style></head>\
<body><h1>第一章</h1><p>本文です。</p><h2>節</h2><p>続き。</p></body></html>",
            "hint",
        );
        assert_eq!(book.title, "題名");
        assert!(book.css.contains("color:red"));
        assert_eq!(book.toc.len(), 2);
        assert_eq!(book.toc[0].label, "第一章");
        assert_eq!(book.toc[0].char_offset, Some(CharOffset(0)));
        assert!(book.toc[1].char_offset.unwrap() > CharOffset(0));
    }

    #[test]
    fn markdown_book_blocks_and_inline() {
        let book = parse_markdown_book(
"---\ntitle: 題\nauthor: 著者\n---\n# 見出し\n\n**太字**と[リンク](https://example.com)と`code`。\n\n- 一つ\n- 二つ\n\n| 列 | 値 |\n|---|---|\n| a | 1 |\n",
"hint",
);
        assert_eq!(book.title, "題");
        assert_eq!(book.metadata.creators, vec!["著者"]);
        let xhtml = &book.chapters[0].xhtml;
        assert!(xhtml.contains("<strong>太字</strong>"));
        assert!(xhtml.contains("<a href=\"https://example.com\">リンク</a>"));
        assert!(xhtml.contains("<li>一つ</li>"));
        assert!(xhtml.contains("<th>列</th>"));
        assert_eq!(book.toc[0].label, "見出し");
    }

    /// 章の本文を組み、`<hr>` の罫線（細い長方形）の数と、本文の文字を返す。
    fn rules_and_text(book: &Book) -> (usize, String) {
        let pages = crate::Engine::new()
            .layout(book, &crate::LayoutSettings::default())
            .unwrap();
        let rules = pages
            .iter()
            .flat_map(|p| &p.items)
            .filter(|i| matches!(i, crate::DisplayItem::Rect(r) if r.h <= 1.0 || r.w <= 1.0))
            .count();
        let text = pages
            .iter()
            .flat_map(|p| &p.items)
            .filter_map(|i| match i {
                crate::DisplayItem::Glyph(g) if !g.annotation => Some(g.ch),
                _ => None,
            })
            .collect();
        (rules, text)
    }

    #[test]
    fn markdown_thematic_breaks_are_rules_that_add_no_characters() {
        for rule in ["---", "***", "___"] {
            let book = parse_markdown_book(&format!("前の段落\n\n{rule}\n\n後の段落\n"), "hint");
            let xhtml = &book.chapters[0].xhtml;
            assert!(xhtml.contains("<hr/>"), "{rule}: {xhtml}");
            assert_eq!(
                crate::epub::chapter_plain_text(&book.chapters[0]),
                "前の段落\n後の段落",
                "{rule}"
            );
            assert_eq!(rules_and_text(&book), (1, "前の段落後の段落".to_string()));
        }
    }

    #[test]
    fn pml_rule_commands_are_rules_that_add_no_characters() {
        for command in ["\\p", "\\w=\"50%\""] {
            let html = pml_body_html(&format!("前の段落\n\n{command}\n後の段落\n"));
            assert!(html.contains("<hr/>"), "{command}: {html}");
            let book = Book {
                chapters: vec![Chapter {
                    href: "c.xhtml".to_string(),
                    xhtml: format!("<html><body>{html}</body></html>"),
                    linear: true,
                    ..Default::default()
                }],
                ..Default::default()
            };
            assert_eq!(
                crate::epub::chapter_plain_text(&book.chapters[0]),
                "前の段落\n後の段落",
                "{command}"
            );
            assert_eq!(rules_and_text(&book), (1, "前の段落後の段落".to_string()));
        }
    }

    #[test]
    fn fb2_book_sections_and_metadata() {
        let xml = r##"<?xml version="1.0" encoding="utf-8"?>
<FictionBook><description><title-info>
<author><first-name>太郎</first-name><last-name>山田</last-name></author>
<book-title>題名</book-title><lang>ja</lang>
<coverpage><image l:href="#cover.jpg"/></coverpage>
</title-info></description>
<body><section><title><p>第一章</p></title><p>本文<emphasis>強調</emphasis>です。</p></section>
<section><title><p>第二章</p></title><p>続き。</p></section></body>
<binary id="cover.jpg" content-type="image/jpeg">/9j/2Q==</binary>
</FictionBook>"##;
        let book = parse_fb2_book(xml, "hint");
        assert_eq!(book.title, "題名");
        assert_eq!(book.metadata.creators, vec!["太郎 山田"]);
        assert_eq!(book.chapters.len(), 2);
        assert_eq!(book.toc.len(), 2);
        assert!(book.chapters[0].xhtml.contains("<em>強調</em>"));
        assert!(book.cover.is_some());
        assert!(book.images.contains_key("cover.jpg"));
    }

    #[test]
    fn palmdoc_pdb_book() {
        // Self-generated PalmDOC PDB: uncompressed and
        // PalmDOC-compressed variants of the same text.
        let build = |compression: u16, record: &[u8]| -> Vec<u8> {
            let text = "第一段落です。\nSecond paragraph.\n";
            let mut header = vec![0u8; 16];
            header[0..2].copy_from_slice(&compression.to_be_bytes());
            header[4..8].copy_from_slice(&(text.len() as u32).to_be_bytes());
            header[8..10].copy_from_slice(&1u16.to_be_bytes());
            header[10..12].copy_from_slice(&4096u16.to_be_bytes());
            let records: Vec<&[u8]> = vec![&header, record];
            let mut out = vec![0u8; 78];
            out[..9].copy_from_slice("自前PDB".as_bytes());
            out[60..68].copy_from_slice(b"TEXtREAd");
            out[76..78].copy_from_slice(&2u16.to_be_bytes());
            let mut offset = 78 + records.len() * 8 + 2;
            for record in &records {
                out.extend((offset as u32).to_be_bytes());
                out.extend([0, 0, 0, 1]);
                offset += record.len();
            }
            out.extend([0, 0]);
            for record in records {
                out.extend(record);
            }
            out
        };
        let text = "第一段落です。\nSecond paragraph.\n";
        let book = parse_pdb_book(&build(1, text.as_bytes()), "hint").unwrap();
        assert_eq!(book.title, "自前PDB");
        assert!(book.chapters[0].xhtml.contains("第一段落です。"));
        assert!(book.chapters[0].xhtml.contains("Second paragraph."));
        // PalmDOC literal run: length byte then raw bytes.
        let mut compressed = Vec::new();
        for chunk in text.as_bytes().chunks(8) {
            compressed.push(chunk.len() as u8);
            compressed.extend(chunk);
        }
        let book = parse_pdb_book(&build(2, &compressed), "hint").unwrap();
        assert!(book.chapters[0].xhtml.contains("第一段落です。"));
        // Unknown Palm database types error, never panic.
        let mut other = build(1, text.as_bytes());
        other[60..68].copy_from_slice(b"PNRdPPrs");
        assert!(parse_pdb_book(&other, "hint").is_err());
        assert!(parse_pdb_book(b"tiny", "hint").is_err());
    }

    fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let file = std::fs::File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        for (name, bytes) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn zip_aozora_with_illustration_and_comic_fallback() {
        let dir = std::env::temp_dir().join("hayate-formats-test");
        std::fs::create_dir_all(&dir).unwrap();
        let aozora = "題名\n著者\n-------------------------------------------------------\n\n-------------------------------------------------------\n本文です。\n［＃挿絵（fig01.png）入る］\n底本：「本」\n入力：誰か\n";
        let path = dir.join("aozora.zip");
        write_zip(
            &path,
            &[
                ("book.txt", aozora.as_bytes()),
                ("fig01.png", b"\x89PNG\r\n\x1a\nbody"),
            ],
        );
        let book = open_zip_book(&path).unwrap();
        assert_eq!(book.title, "題名");
        assert!(book.images.contains_key("fig01.png"));
        // 章の中の画像の URL は、項目の名前をパーセント符号化した相対の参照
        assert!(book.chapters[0].xhtml.contains("src=\"fig01%2Epng\""));

        let comic = dir.join("comic.zip");
        write_zip(&comic, &[("p1.png", b"\x89PNG"), ("p2.png", b"\x89PNG")]);
        let book = open_zip_book(&comic).unwrap();
        assert!(book.fixed_layout);
        assert_eq!(book.fixed_layout_pages.len(), 2);

        let ambiguous = dir.join("ambiguous.zip");
        write_zip(
            &ambiguous,
            &[
                ("a.txt", "ただの文".as_bytes()),
                ("b.txt", "別の文".as_bytes()),
            ],
        );
        assert!(open_zip_book(&ambiguous).is_err());
    }

    /// `.zip` の見分けは、Hayate Reader・Hayate Library と共有する見本
    /// (`tests/vectors/zip-kind.json`) どおり。
    #[test]
    fn a_zip_is_told_apart_the_shared_way() {
        use crate::test_vectors::{array, string, vectors, zip_entries};
        let file = vectors("zip-kind");
        let cases = array(&file["cases"], "cases");
        assert!(cases.len() >= 57);
        let dir = std::env::temp_dir().join(format!("hayate-zip-kind-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for case in cases {
            let name = string(&case["name"], "name");
            let path = dir.join("a.zip");
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
            let options = zip::write::SimpleFileOptions::default();
            for (entry, data) in zip_entries(case) {
                if entry.ends_with('/') {
                    zip.add_directory(entry.as_str(), options).unwrap();
                } else {
                    zip.start_file(entry.as_str(), options).unwrap();
                    zip.write_all(&data).unwrap();
                }
            }
            zip.finish().unwrap();
            let label = format!("zip-kind.json: {name}");
            let mut archive =
                zip::ZipArchive::new(std::io::BufReader::new(std::fs::File::open(&path).unwrap()))
                    .unwrap();
            let kind = classify_zip(&mut archive).unwrap();
            let expected = &case["reader"];
            match string(&expected["kind"], "kind") {
                "aozora" => {
                    assert!(matches!(kind, ZipKind::Aozora(..)), "{label}: {kind:?}");
                    let book = open_zip_book(&path).unwrap();
                    assert_eq!(book.title, string(&expected["title"], "title"), "{label}");
                }
                "text" => assert!(matches!(kind, ZipKind::Text(..)), "{label}: {kind:?}"),
                "comic" => assert_eq!(kind, ZipKind::Comic, "{label}"),
                "none" => {
                    let want = match string(&expected["error"], "error") {
                        "manyTexts" => ZipKind::ManyTexts,
                        "noBook" => ZipKind::NoBook,
                        other => panic!("{label}: 知らない error {other}"),
                    };
                    assert_eq!(kind, want, "{label}");
                    assert!(open_zip_book(&path).is_err(), "{label}");
                }
                other => panic!("{label}: 知らない kind {other}"),
            }
        }
        std::fs::remove_file(dir.join("a.zip")).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn mhtml_and_warc_parse() {
        let dir = std::env::temp_dir().join("hayate-formats-test");
        std::fs::create_dir_all(&dir).unwrap();
        // 1x1 PNG, base64.
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
        let mhtml = format!(
            "MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=\"BOUNDARY\"\r\n\r\n--BOUNDARY\r\nContent-Type: text/html; charset=\"utf-8\"\r\nContent-Location: https://example.invalid/index.html\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n<html><head><title>=E8=87=AA=E5=89=8D=E3=81=AE=E9=A0=81</title></head><body><h1>=E8=87=AA=E5=89=8D=E3=81=AE=E9=A0=81</h1><p>=E6=9C=9D=E3=81=8C=E6=9D=A5=E3=81=9F=E3=80=82</p><img src=3D\"https://example.invalid/pic.png\"/></body></html>\r\n--BOUNDARY\r\nContent-Type: image/png\r\nContent-Location: https://example.invalid/pic.png\r\nContent-Transfer-Encoding: base64\r\n\r\n{png_b64}\r\n--BOUNDARY--\r\n"
        );
        let path = dir.join("sample.mhtml");
        std::fs::write(&path, &mhtml).unwrap();
        let book = open_mhtml(&path).unwrap();
        assert_eq!(book.title, "自前の頁");
        assert!(book.images.contains_key("pic.png"));
        assert!(book.chapters[0].xhtml.contains("pic.png"));
        assert!(!book.chapters[0].xhtml.contains("example.invalid/pic.png"));
        assert!(crate::epub::chapter_plain_text(&book.chapters[0]).contains("朝が来た"));

        let html =
            "<html><head><title>WARCの頁</title></head><body><p>海が見えた。</p></body></html>";
        let http = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\r\n{html}",
            html.len()
        );
        let warc = format!(
            "WARC/1.0\r\nWARC-Type: warcinfo\r\nContent-Type: application/warc-fields\r\nContent-Length: 4\r\n\r\ninfo\r\n\r\nWARC/1.0\r\nWARC-Type: response\r\nWARC-Target-URI: https://example.invalid/\r\nContent-Type: application/http; msgtype=response\r\nContent-Length: {}\r\n\r\n{http}\r\n\r\n",
            http.len()
        );
        let path = dir.join("sample.warc");
        std::fs::write(&path, &warc).unwrap();
        let book = open_warc(&path).unwrap();
        assert_eq!(book.title, "WARCの頁");
        assert!(crate::epub::chapter_plain_text(&book.chapters[0]).contains("海が見えた"));

        // Broken archives error, never panic.
        let path = dir.join("broken.mhtml");
        std::fs::write(&path, b"not mime at all").unwrap();
        assert!(open_mhtml(&path).is_err());
        let path = dir.join("broken.warc");
        std::fs::write(&path, b"WARC/1.0\r\nContent-Length: 999999\r\n\r\nshort").unwrap();
        assert!(open_warc(&path).is_err());
    }
}
