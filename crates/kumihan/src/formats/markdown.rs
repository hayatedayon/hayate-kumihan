//! Markdown as a book.

use super::common::*;
use super::*;

/// Open a Markdown file as a book.
pub fn open_markdown(path: &Path) -> Result<Book> {
    crate::book::guard(|| open_markdown_unguarded(path))
}

pub(crate) fn open_markdown_unguarded(path: &Path) -> Result<Book> {
    let text = decode_text_bytes(&read_capped(path)?);
    Ok(parse_markdown_book(&text, &title_hint(path)))
}

/// Markdown subset: front matter (title/author), ATX headings,
/// paragraphs, lists, blockquotes, fenced code, tables, hr, and
/// inline emphasis/code/links/images. Raw HTML lines pass through.
pub fn parse_markdown_book(markdown: &str, title_hint: &str) -> Book {
    crate::book::guarded_default(|| {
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

pub(crate) fn atx_level(line: &str) -> Option<usize> {
    let level = line.chars().take_while(|c| *c == '#').count();
    (1..=6)
        .contains(&level)
        .then(|| line[level..].starts_with(' ').then_some(level))
        .flatten()
}

pub(crate) fn is_list_item(line: &str) -> Option<bool> {
    if line.starts_with("- ") || line.starts_with("* ") || line.starts_with("+ ") {
        return Some(false);
    }
    let digits: String = line.chars().take_while(|c| c.is_ascii_digit()).collect();
    if !digits.is_empty() && line[digits.len()..].starts_with(". ") {
        return Some(true);
    }
    None
}

pub(crate) fn strip_md_inline(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(c, '*' | '_' | '`'))
        .collect()
}

pub(crate) fn md_inline(text: &str) -> String {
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

pub(crate) fn md_emphasis(text: &str) -> String {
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
