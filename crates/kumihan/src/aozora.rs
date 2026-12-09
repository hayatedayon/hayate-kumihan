//! Aozora Bunko plain-text (`.txt`) import.
//!
//! Converts the Aozora notation into the same [`Book`] shape an
//! EPUB produces: chapters of XHTML plus a small stylesheet, so
//! layout, search, CFI, selection and progress all work the same
//! way. Supported notation (the common subset; unknown
//! annotations are dropped rather than shown):
//!
//! - Ruby: `漢字《かんじ》` and explicit `｜青梅《おうめ》`
//! - Annotations `［＃...］`: headings （大/中/小見出し）, page
//!   breaks （改ページ）, indentation （字下げ, including
//!   ここから/ここで終わり blocks), 地付き/中央揃え, emphasis
//!   （傍点/圏点）, bold/italic/underline, larger/smaller text,
//!   縦中横， 割り注， and gaiji notes (`※［＃...］`, using the
//!   `U+XXXX` code point when the note carries one)
//! - The standard header (title / author / symbol explanation
//!   between `-----` rules) and footer （底本/入力/校正） are
//!   recognised; title and author become book metadata
//!
//! Files are decoded as UTF-8, UTF-16 (BOM), ISO-2022-JP
//! (escape sequences) or Shift_JIS (the Aozora distribution
//! encoding), in that order of detection.

use crate::epub::{Book, Chapter, Error, Metadata, Result, TocEntry};
use std::path::Path;

/// Whole-file cap, matching the EPUB per-entry ceiling.
const MAX_TEXT_BYTES: u64 = 32 * 1024 * 1024;
const MAX_CHAPTERS: usize = 5_000;

const AOZORA_CSS: &str = "\
.aozora-emphasis { text-emphasis: sesame;}\n\
.aozora-underline { text-decoration: underline;}\n\
.aozora-large { font-size: 1.25em;}\n\
.aozora-small { font-size: 0.8em;}\n\
.aozora-tcy { text-combine-upright: all;}\n\
.aozora-blank { text-indent: 0;}\n\
.aozora-ruby-left { ruby-position: under;}\n\
.aozora-emphasis-open { text-emphasis: open sesame;}\n\
.aozora-emphasis-dot { text-emphasis: filled dot;}\n\
.aozora-emphasis-open-dot { text-emphasis: open dot;}\n\
.aozora-emphasis-circle { text-emphasis: filled circle;}\n\
.aozora-emphasis-open-circle { text-emphasis: open circle;}\n\
.aozora-emphasis-triangle { text-emphasis: filled triangle;}\n\
.aozora-emphasis-open-triangle { text-emphasis: open triangle;}\n\
.aozora-double-underline { text-decoration: underline double;}\n\
.aozora-wavy-underline { text-decoration: underline wavy;}\n\
.aozora-dashed-underline { text-decoration: underline dashed;}\n\
.aozora-dotted-underline { text-decoration: underline dotted;}\n\
.aozora-strikethrough { text-decoration: line-through;}\n\
.aozora-yokogumi { writing-mode: horizontal-tb;}\n";

/// Open an Aozora-format text file as a book.
pub fn open_aozora(path: &Path) -> Result<Book> {
    crate::epub::guard(|| open_aozora_unguarded(path))
}

fn open_aozora_unguarded(path: &Path) -> Result<Book> {
    let metadata = std::fs::metadata(path)?;
    if metadata.len() > MAX_TEXT_BYTES {
        return Err(Error::LimitExceeded("text file size"));
    }
    let bytes = std::fs::read(path)?;
    if bytes.len() as u64 > MAX_TEXT_BYTES {
        return Err(Error::LimitExceeded("text file size"));
    }
    let text = decode_text_bytes(&bytes);
    let title_hint = path.file_stem().map(|s| s.to_string_lossy().into_owned());
    Ok(parse_aozora_text(&text, title_hint.as_deref()))
}

/// Decode Aozora text bytes: BOM first, then UTF-8 validity,
/// then ISO-2022-JP escape detection, else Shift_JIS.
pub fn decode_text_bytes(bytes: &[u8]) -> String {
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

struct BlockHtml {
    html: String,
    plain: String,
    heading_level: Option<usize>,
}

struct HeadingMark {
    level: usize,
    text: String,
    chapter_index: usize,
}

/// Parse Aozora-format text into a book. `title_hint` (usually
/// the file name) is used when the text carries no header.
pub fn parse_aozora_text(text: &str, title_hint: Option<&str>) -> Book {
    // Private-use markers are our internal style delimiters;
    // strip any that arrive in the input.
    let cleaned: String = text
        .chars()
        .filter(|c| !matches!(c, '\u{e000}'..='\u{e002}'))
        .collect();
    let (header_title, author, body) = split_header_footer(&cleaned);
    let identifier = crate::shared::shared_aozora_identifier(
        header_title.as_deref().unwrap_or(""),
        author.as_deref().unwrap_or(""),
    );
    let title = header_title
        .or_else(|| title_hint.map(|s| s.to_string()))
        .unwrap_or_else(|| "無題".to_string());

    let mut converter = Converter::default();
    let mut chapters_blocks: Vec<Vec<BlockHtml>> = vec![Vec::new()];
    let mut headings: Vec<HeadingMark> = Vec::new();
    let mut queue: std::collections::VecDeque<String> =
        body.lines().map(|l| l.to_string()).collect();
    while let Some(line) = queue.pop_front() {
        // Page breaks may sit mid-line; split and requeue.
        // 改丁 / 改見開き are the same break in this layout.
        let page_break = ["［＃改ページ］", "［＃改丁］", "［＃改見開き］"]
            .iter()
            .filter_map(|marker| line.find(marker).map(|pos| (pos, marker.len())))
            .min();
        if let Some((pos, marker_len)) = page_break {
            let (before, after) = line.split_at(pos);
            let after = &after[marker_len..];
            if !before.trim().is_empty() {
                queue.push_front(after.to_string());
                queue.push_front(before.to_string());
                continue;
            }
            if chapters_blocks.len() < MAX_CHAPTERS
                && chapters_blocks.last().is_some_and(|c| !c.is_empty())
            {
                chapters_blocks.push(Vec::new());
            }
            if !after.trim().is_empty() {
                queue.push_front(after.to_string());
            }
            continue;
        }
        let chapter_index = chapters_blocks.len() - 1;
        match converter.convert_line(&line) {
            LineOutcome::Blank => {
                let blocks = chapters_blocks.last_mut().expect("chapter");
                if blocks.last().is_some_and(|b| b.plain != "\n") {
                    blocks.push(BlockHtml {
                        html: "<p class=\"aozora-blank\"><br/></p>".to_string(),
                        plain: "\n".to_string(),
                        heading_level: None,
                    });
                }
            }
            LineOutcome::AnnotationOnly => {}
            LineOutcome::HeadingAnnotation { level, text } => {
                // Applies to the previous block when it matches,
                // otherwise stands as its own heading.
                let blocks = chapters_blocks.last_mut().expect("chapter");
                let applied = match blocks.last_mut() {
                    Some(last)
                        if last.heading_level.is_none()
                            && (last.plain.trim() == text.trim()
                                || last.plain.contains(text.trim())) =>
                    {
                        last.html = format!("<h{level}>{}</h{level}>", escape_html(text.trim()));
                        last.plain = text.trim().to_string();
                        last.heading_level = Some(level);
                        true
                    }
                    _ => false,
                };
                if !applied {
                    blocks.push(BlockHtml {
                        html: format!("<h{level}>{}</h{level}>", escape_html(text.trim())),
                        plain: text.trim().to_string(),
                        heading_level: Some(level),
                    });
                }
                headings.push(HeadingMark {
                    level,
                    text: text.trim().to_string(),
                    chapter_index,
                });
            }
            LineOutcome::Block(block) => {
                // A top-level heading starts a new chapter
                // (unless it opens the book).
                if block.heading_level == Some(1)
                    && chapters_blocks.len() < MAX_CHAPTERS
                    && chapters_blocks
                        .last()
                        .is_some_and(|c| c.iter().any(|b| !b.plain.trim().is_empty()))
                {
                    chapters_blocks.push(Vec::new());
                }
                let chapter_index = chapters_blocks.len() - 1;
                if let Some(level) = block.heading_level {
                    headings.push(HeadingMark {
                        level,
                        text: block.plain.trim().to_string(),
                        chapter_index,
                    });
                }
                chapters_blocks.last_mut().expect("chapter").push(block);
            }
        }
    }
    // Drop trailing blank blocks and empty chapters (keep one).
    for blocks in &mut chapters_blocks {
        while blocks.last().is_some_and(|b| b.plain == "\n") {
            blocks.pop();
        }
    }
    chapters_blocks.retain(|c| !c.is_empty());
    if chapters_blocks.is_empty() {
        chapters_blocks.push(Vec::new());
    }

    let chapters: Vec<Chapter> = chapters_blocks
        .iter()
        .enumerate()
        .map(|(i, blocks)| {
            let mut xhtml =
                String::from("<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>");
            xhtml.push_str(&escape_html(&title));
            xhtml.push_str("</title></head><body>");
            for block in blocks {
                xhtml.push_str(&block.html);
            }
            xhtml.push_str("</body></html>");
            Chapter {
                href: format!("aozora/chapter-{:03}.xhtml", i + 1),
                xhtml,
                linear: true,
                spine_index: i,
                idref: Some(format!("aozora-{}", i + 1)),
                ..Default::default()
            }
        })
        .collect();

    let toc: Vec<TocEntry> = headings
        .iter()
        .filter(|h| h.chapter_index < chapters.len() && !h.text.is_empty())
        .map(|h| {
            let plain = crate::epub::chapter_plain_text(&chapters[h.chapter_index]);
            let char_offset = plain
                .find(&h.text)
                .map(|byte| plain[..byte].chars().count());
            TocEntry {
                label: h.text.clone(),
                href: chapters[h.chapter_index].href.clone(),
                fragment: None,
                level: h.level.saturating_sub(1),
                chapter_index: Some(h.chapter_index),
                char_offset,
                ..Default::default()
            }
        })
        .collect();

    Book {
        title,
        chapters,
        vertical: true,
        page_progression: crate::epub::PageProgressionDirection::Rtl,
        css: AOZORA_CSS.to_string(),
        css_files: vec![("aozora/style.css".to_string(), AOZORA_CSS.to_string())],
        toc,
        metadata: Metadata {
            creator_details: author
                .iter()
                .map(|name| crate::epub::Creator {
                    name: name.clone(),
                    ..Default::default()
                })
                .collect(),
            creators: author.into_iter().collect(),
            language: Some("ja".to_string()),
            identifier: (!identifier.is_empty()).then(|| identifier.clone()),
            identifiers: (!identifier.is_empty())
                .then_some(identifier)
                .into_iter()
                .collect(),
            ..Default::default()
        },
        spine_cfi_step: 6,
        unknown_annotations: converter.unknown_annotations,
        ..Default::default()
    }
}

/// Split the standard Aozora header/footer from the body.
/// Returns (title, author, body).
fn split_header_footer(text: &str) -> (Option<String>, Option<String>, String) {
    let lines: Vec<&str> = text.lines().collect();
    let is_rule = |line: &str| {
        let trimmed = line.trim();
        trimmed.len() >= 10 && trimmed.chars().all(|c| c == '-')
    };
    let mut title = None;
    let mut author = None;
    let mut body_start = 0usize;
    if let Some(first_rule) = lines.iter().take(12).position(|l| is_rule(l)) {
        let header: Vec<&str> = lines[..first_rule]
            .iter()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .collect();
        if let Some(first) = header.first() {
            title = Some(first.to_string());
        }
        if let Some(second) = header.get(1) {
            author = Some(second.to_string());
        }
        body_start = first_rule + 1;
        // Symbol-explanation block between two rules.
        if let Some(second_rule) = lines[body_start..].iter().take(40).position(|l| is_rule(l)) {
            let between = &lines[body_start..body_start + second_rule];
            if between
                .iter()
                .any(|l| l.contains("記号について") || l.contains("ルビ"))
            {
                body_start += second_rule + 1;
            }
        }
    }
    let mut body_end = lines.len();
    for (i, line) in lines.iter().enumerate().skip(body_start) {
        let trimmed = line.trim_start();
        let footer_start = trimmed.starts_with("底本：")
            || trimmed.starts_with("底本:")
            || trimmed.starts_with("青空文庫収録ファイル");
        if footer_start {
            let tail = &lines[i..];
            let looks_like_footer = tail
                .iter()
                .any(|l| l.contains("入力：") || l.contains("校正：") || l.contains("入力者"))
                || i > lines.len() * 4 / 5;
            if looks_like_footer {
                body_end = i;
                break;
            }
        }
    }
    (title, author, lines[body_start..body_end].join("\n"))
}

enum LineOutcome {
    Blank,
    AnnotationOnly,
    HeadingAnnotation { level: usize, text: String },
    Block(BlockHtml),
}

#[derive(Default)]
struct Converter {
    /// Block indentation from ここから○字下げ.
    block_indent: Option<usize>,
    /// Wrapped-line indentation from 折り返して○字下げ.
    block_hanging: Option<usize>,
    /// Block alignment from ここから地付き/中央.
    block_align: Option<&'static str>,
    /// Inside ここから罫囲み.
    block_border: bool,
    /// Unrecognised annotations, deduplicated and capped.
    unknown_annotations: Vec<String>,
    /// Inline styles opened by start annotations and not yet
    /// closed; reopened on each following line.
    open_styles: Vec<&'static str>,
    /// Illustration references from 挿絵/図/写真 notes on the
    /// current line: (file name, alt text). The image bytes come
    /// from the containing ZIP (see formats::open_zip_book);
    /// a lone .txt has none and layout shows the alt text.
    line_images: Vec<(String, String)>,
}

const MARK_OPEN: char = '\u{e000}';
const MARK_SEP: char = '\u{e001}';
const MARK_CLOSE: char = '\u{e002}';

fn style_tag(style: &str) -> (&'static str, &'static str) {
    // (opening tag html, closing tag name)
    match style {
        "strong" => ("<strong>", "strong"),
        "em" => ("<em>", "em"),
        "emphasis" => ("<span class=\"aozora-emphasis\">", "span"),
        "underline" => ("<span class=\"aozora-underline\">", "span"),
        "large" => ("<span class=\"aozora-large\">", "span"),
        "small" => ("<span class=\"aozora-small\">", "span"),
        "tcy" => ("<span class=\"aozora-tcy\">", "span"),
        "warichu" => ("<span class=\"warichu\">", "span"),
        "ruby-left" => ("<span class=\"aozora-ruby-left\">", "span"),
        "emphasis-open" => ("<span class=\"aozora-emphasis-open\">", "span"),
        "emphasis-dot" => ("<span class=\"aozora-emphasis-dot\">", "span"),
        "emphasis-open-dot" => ("<span class=\"aozora-emphasis-open-dot\">", "span"),
        "emphasis-circle" => ("<span class=\"aozora-emphasis-circle\">", "span"),
        "emphasis-open-circle" => ("<span class=\"aozora-emphasis-open-circle\">", "span"),
        "emphasis-triangle" => ("<span class=\"aozora-emphasis-triangle\">", "span"),
        "emphasis-open-triangle" => ("<span class=\"aozora-emphasis-open-triangle\">", "span"),
        "double-underline" => ("<span class=\"aozora-double-underline\">", "span"),
        "wavy-underline" => ("<span class=\"aozora-wavy-underline\">", "span"),
        "dashed-underline" => ("<span class=\"aozora-dashed-underline\">", "span"),
        "dotted-underline" => ("<span class=\"aozora-dotted-underline\">", "span"),
        "strikethrough" => ("<span class=\"aozora-strikethrough\">", "span"),
        "yokogumi" => ("<span class=\"aozora-yokogumi\">", "span"),
        "sup" => ("<sup>", "sup"),
        "sub" => ("<sub>", "sub"),
        _ => ("<span>", "span"),
    }
}

fn parse_number(s: &str) -> Option<usize> {
    let trimmed = s.trim();
    if let Ok(n) = trimmed.parse::<usize>() {
        return Some(n.min(40));
    }
    // Full-width digits.
    let ascii: String = trimmed
        .chars()
        .map(|c| match c {
            '０'..='９' => char::from_u32(c as u32 - '０' as u32 + '0' as u32).unwrap_or(c),
            _ => c,
        })
        .collect();
    if let Ok(n) = ascii.parse::<usize>() {
        return Some(n.min(40));
    }
    // Kanji numerals up to 99 （十/二十/二十三）.
    let digit = |c: char| match c {
        '一' => Some(1),
        '二' => Some(2),
        '三' => Some(3),
        '四' => Some(4),
        '五' => Some(5),
        '六' => Some(6),
        '七' => Some(7),
        '八' => Some(8),
        '九' => Some(9),
        _ => None,
    };
    let chars: Vec<char> = trimmed.chars().collect();
    let value = match chars.as_slice() {
        ['十'] => 10,
        [c] => digit(*c)?,
        ['十', c] => 10 + digit(*c)?,
        [t, '十'] => digit(*t)? * 10,
        [t, '十', c] => digit(*t)? * 10 + digit(*c)?,
        _ => return None,
    };
    Some(value.min(40))
}

/// Number immediately before a keyword like 字下げ in an
/// annotation (`三字下げ`, `ここから2字下げ`).
fn number_before(annotation: &str, keyword: &str) -> Option<usize> {
    let pos = annotation.find(keyword)?;
    let before = &annotation[..pos];
    let tail: String = before
        .chars()
        .rev()
        .take_while(|c| {
            c.is_ascii_digit()
                || matches!(
                    c,
                    '０'
                        ..='９'
                            | '一'
                            | '二'
                            | '三'
                            | '四'
                            | '五'
                            | '六'
                            | '七'
                            | '八'
                            | '九'
                            | '十'
                )
        })
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if tail.is_empty() {
        None
    } else {
        parse_number(&tail)
    }
}

fn escape_html(s: &str) -> String {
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

impl Converter {
    fn convert_line(&mut self, raw_line: &str) -> LineOutcome {
        let line = raw_line.trim_end_matches(['\r', '\n']);
        if line.trim().is_empty() {
            return LineOutcome::Blank;
        }
        let leading_spaces = line.chars().take_while(|c| *c == '　').count();
        let mut line_indent: Option<usize> = None;
        let mut line_hanging: Option<usize> = None;
        let mut line_align: Option<&'static str> = None;
        let mut heading: Option<(usize, String)> = None;
        self.line_images.clear();

        // Rewrite annotations into style markers / state changes.
        let mut out = String::new();
        let mut rest = line;
        let mut saw_annotation = false;
        while let Some(start) = rest.find("［＃") {
            out.push_str(&rest[..start]);
            let after = &rest[start + "［＃".len()..];
            let Some(end) = after.find('］') else {
                out.push_str(&rest[start..]);
                rest = "";
                break;
            };
            let annotation = &after[..end];
            rest = &after[end + '］'.len_utf8()..];
            saw_annotation = true;
            self.apply_annotation(
                annotation,
                &mut out,
                &mut line_indent,
                &mut line_hanging,
                &mut line_align,
                &mut heading,
            );
        }
        out.push_str(rest);

        let plain_probe: String = out
            .chars()
            .filter(|c| !matches!(*c, MARK_OPEN | MARK_SEP | MARK_CLOSE))
            .collect();
        if plain_probe.trim().is_empty() {
            if !self.line_images.is_empty() {
                let html = self
                    .line_images
                    .iter()
                    .map(|(src, alt)| {
                        format!(
                            "<p><img src=\"{}\" alt=\"{}\"/></p>",
                            escape_html(src),
                            escape_html(alt)
                        )
                    })
                    .collect::<String>();
                return LineOutcome::Block(BlockHtml {
                    html,
                    plain: String::new(),
                    heading_level: None,
                });
            }
            if let Some((level, text)) = heading {
                return LineOutcome::HeadingAnnotation { level, text };
            }
            let _ = saw_annotation;
            return LineOutcome::AnnotationOnly;
        }

        let mut html_inner = self.markers_and_ruby_to_html(&out);
        for (src, alt) in &self.line_images {
            html_inner.push_str(&format!(
                "<img src=\"{}\" alt=\"{}\"/>",
                escape_html(src),
                escape_html(alt)
            ));
        }
        let plain = plain_text_of_line(&out);
        if let Some((level, _)) = heading {
            return LineOutcome::Block(BlockHtml {
                html: format!("<h{level}>{html_inner}</h{level}>"),
                plain,
                heading_level: Some(level),
            });
        }
        let indent = line_indent.or(self.block_indent).unwrap_or(leading_spaces);
        let align = line_align.or(self.block_align);
        let mut style = String::new();
        // Layout defaults to a 1em first-line indent; state the
        // indent explicitly whenever the source differs, and for
        // dialogue lines (no indent in Aozora convention).
        let dialogue = plain.trim_start().starts_with(['「', '『', '（', '【']);
        let effective_indent = if dialogue && leading_spaces == 0 && line_indent.is_none() {
            0
        } else {
            indent
        };
        let hanging = line_hanging.or(self.block_hanging);
        if let Some(hanging) = hanging {
            // 折り返し字下げ: wrapped lines start at `hanging`,
            // the first line at `effective_indent`.
            style.push_str(&format!("margin-inline-start: {hanging}em;"));
            style.push_str(&format!(
                "text-indent: {}em;",
                effective_indent as i64 - hanging as i64
            ));
        } else if effective_indent != 1 {
            style.push_str(&format!("text-indent: {effective_indent}em;"));
        }
        if self.block_border {
            style.push_str("border: 1px solid;");
        }
        if let Some(align) = align {
            style.push_str(&format!("text-align: {align};"));
            if !style.contains("text-indent") {
                style.push_str("text-indent: 0;");
            }
        }
        let html = if style.is_empty() {
            format!("<p>{html_inner}</p>")
        } else {
            format!("<p style=\"{style}\">{html_inner}</p>")
        };
        LineOutcome::Block(BlockHtml {
            html,
            plain,
            heading_level: None,
        })
    }

    fn apply_annotation(
        &mut self,
        annotation: &str,
        out: &mut String,
        line_indent: &mut Option<usize>,
        line_hanging: &mut Option<usize>,
        line_align: &mut Option<&'static str>,
        heading: &mut Option<(usize, String)>,
    ) {
        let ann = annotation.trim();
        // Gaiji: ※［＃...］
        if out.ends_with('※') {
            out.pop();
            out.push(gaiji_char(ann));
            return;
        }
        // Illustrations: 挿絵（fig01.png）入る / 図（fig02.png、横321×縦456）入る /
        // 「説明」のキャプション付きの図（fig02.png）入る / 写真（fig03.jpg）入る.
        if ann.contains("挿絵")
            || ann.contains("写真")
            || ann.contains("キャプション付きの図")
            || ann.starts_with("図（")
            || ann.starts_with("図(")
        {
            if let Some(open) = ann.find('（').or_else(|| ann.find('(')) {
                let rest = &ann[open + '（'.len_utf8()..];
                let name_end = rest.find(['、', '）', ')']).unwrap_or(rest.len());
                let name = rest[..name_end].trim();
                // Only plain relative names: no traversal, no scheme.
                if !name.is_empty()
                    && name.len() <= 512
                    && !name.contains("..")
                    && !name.contains(':')
                    && !name.starts_with('/')
                {
                    let alt = quoted_target(ann)
                        .map(|(target, _)| target.to_string())
                        .unwrap_or_else(|| format!("挿絵：{name}"));
                    self.line_images.push((name.to_string(), alt));
                    return;
                }
            }
            self.note_unknown(ann);
            return;
        }
        // Quoted-target forms: 「X」は太字 / 「X」に傍点 / etc.
        if let Some((target, rest)) = quoted_target(ann) {
            if let Some(level) = heading_level(rest) {
                *heading = Some((level, target.to_string()));
                if !out.contains(target) && out.trim().is_empty() {
                    out.push_str(target);
                }
                return;
            }
            if let Some(reading) = ruby_reading(rest) {
                // 「X」に「Y」のルビ / 「X」の左に「Y」のルビ:
                // rewrite the target as ruby; left ruby is
                // wrapped so layout puts it on the other side.
                let left = rest.contains('左');
                let ruby = if left {
                    format!("{MARK_OPEN}ruby-left{MARK_SEP}｜{target}《{reading}》{MARK_CLOSE}")
                } else {
                    format!("｜{target}《{reading}》")
                };
                if let Some(pos) = out.rfind(target) {
                    let tail = out.split_off(pos + target.len());
                    out.truncate(pos);
                    out.push_str(&ruby);
                    out.push_str(&tail);
                } else if out.trim().is_empty() {
                    out.push_str(&ruby);
                }
                return;
            }
            if let Some(style) = target_style(rest) {
                wrap_target(out, target, style);
                return;
            }
            // Unknown quoted annotation: record and drop it.
            self.note_unknown(ann);
            return;
        }
        // Block state annotations.
        if ann.contains("字下げ終わり") {
            self.block_indent = None;
            self.block_hanging = None;
            return;
        }
        if ann.contains("字下げ") {
            if let Some(n) = number_before(ann, "字下げ") {
                // 折り返して○字下げ: wrapped lines indent
                // further (or less) than the first line.
                let hanging = ann
                    .find("折り返し")
                    .and_then(|pos| number_before(&ann[pos..], "字下げ"));
                if ann.contains("ここから") {
                    self.block_indent = Some(n);
                    self.block_hanging = hanging;
                } else {
                    *line_indent = Some(n);
                    *line_hanging = hanging;
                }
            }
            return;
        }
        if ann.contains("罫囲み終わり") {
            self.block_border = false;
            return;
        }
        if ann.contains("罫囲み") {
            self.block_border = true;
            return;
        }
        if ann.contains("天付き") {
            if ann.contains("ここから") {
                self.block_align = Some("start");
            } else {
                *line_align = Some("start");
            }
            return;
        }
        if ann.contains("地付き終わり") || ann.contains("字上げ終わり") {
            self.block_align = None;
            return;
        }
        if ann.contains("地付き") || ann.contains("字上げ") {
            if ann.contains("ここから") {
                self.block_align = Some("end");
            } else {
                *line_align = Some("end");
            }
            return;
        }
        if ann.contains("中央") {
            if ann.contains("ここから") {
                self.block_align = Some("center");
            } else {
                *line_align = Some("center");
            }
            return;
        }
        // Inline style start/end annotations.
        for (keyword, style) in [
            ("白ゴマ傍点", "emphasis-open"),
            ("黒ゴマ傍点", "emphasis"),
            ("白丸傍点", "emphasis-open-circle"),
            ("黒丸傍点", "emphasis-circle"),
            ("白三角傍点", "emphasis-open-triangle"),
            ("黒三角傍点", "emphasis-triangle"),
            ("二重傍線", "double-underline"),
            ("波線", "wavy-underline"),
            ("破線", "dashed-underline"),
            ("点線", "dotted-underline"),
            ("取消線", "strikethrough"),
            ("取り消し線", "strikethrough"),
            ("傍点", "emphasis"),
            ("圏点", "emphasis"),
            ("太字", "strong"),
            ("斜体", "em"),
            ("傍線", "underline"),
            ("下線", "underline"),
            ("割り注", "warichu"),
            ("縦中横", "tcy"),
            ("横組み", "yokogumi"),
            ("大きな文字", "large"),
            ("小さな文字", "small"),
            ("上付き小文字", "sup"),
            ("下付き小文字", "sub"),
            ("上付き", "sup"),
            ("下付き", "sub"),
        ] {
            if ann.contains(keyword) {
                if ann.contains("終わり") {
                    if let Some(pos) = self.open_styles.iter().rposition(|s| *s == style) {
                        self.open_styles.remove(pos);
                    }
                    out.push(MARK_CLOSE);
                } else {
                    self.open_styles.push(style);
                    out.push(MARK_OPEN);
                    out.push_str(style);
                    out.push(MARK_SEP);
                }
                return;
            }
        }
        // Everything else (editorial notes, 返り点,...) is
        // recorded for the host and dropped from the text.
        self.note_unknown(ann);
    }

    fn note_unknown(&mut self, ann: &str) {
        let ann: String = ann.chars().take(200).collect();
        if self.unknown_annotations.len() < 256 && !self.unknown_annotations.contains(&ann) {
            self.unknown_annotations.push(ann);
        }
    }

    /// Convert style markers and ruby notation to HTML, carrying
    /// styles opened on earlier lines across the line boundary.
    fn markers_and_ruby_to_html(&mut self, marked: &str) -> String {
        let mut html = String::new();
        // Reopen styles carried over from previous lines. The
        // markers in this line re-derive the stack as they come.
        let carried = self.open_styles.clone();
        // Styles opened by markers in this line, in order, so
        // MARK_CLOSE closes the right tag. Carried styles sit
        // below them and close at line end.
        let mut stack: Vec<&'static str> = Vec::new();
        for style in &carried {
            html.push_str(style_tag(style).0);
        }
        let mut plain = String::new();
        let mut explicit_base_from: Option<usize> = None;
        let mut chars = marked.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                MARK_OPEN => {
                    flush_plain(&mut html, &mut plain);
                    explicit_base_from = None;
                    let mut style = String::new();
                    for c in chars.by_ref() {
                        if c == MARK_SEP {
                            break;
                        }
                        style.push(c);
                    }
                    let style: &'static str = match style.as_str() {
                        "strong" => "strong",
                        "em" => "em",
                        "emphasis" => "emphasis",
                        "underline" => "underline",
                        "large" => "large",
                        "small" => "small",
                        "tcy" => "tcy",
                        "warichu" => "warichu",
                        "ruby-left" => "ruby-left",
                        "emphasis-open" => "emphasis-open",
                        "emphasis-dot" => "emphasis-dot",
                        "emphasis-open-dot" => "emphasis-open-dot",
                        "emphasis-circle" => "emphasis-circle",
                        "emphasis-open-circle" => "emphasis-open-circle",
                        "emphasis-triangle" => "emphasis-triangle",
                        "emphasis-open-triangle" => "emphasis-open-triangle",
                        "double-underline" => "double-underline",
                        "wavy-underline" => "wavy-underline",
                        "dashed-underline" => "dashed-underline",
                        "dotted-underline" => "dotted-underline",
                        "strikethrough" => "strikethrough",
                        "yokogumi" => "yokogumi",
                        "sup" => "sup",
                        "sub" => "sub",
                        _ => "span",
                    };
                    html.push_str(style_tag(style).0);
                    stack.push(style);
                }
                MARK_CLOSE => {
                    flush_plain(&mut html, &mut plain);
                    explicit_base_from = None;
                    if let Some(style) = stack.pop() {
                        html.push_str(&format!("</{}>", style_tag(style).1));
                    } else if let Some(style) = carried.last() {
                        // Closing a style carried from an earlier
                        // line: close it here; apply_annotation
                        // already removed it from open_styles, so
                        // it will not reopen on the next line.
                        html.push_str(&format!("</{}>", style_tag(style).1));
                    }
                }
                '｜' => {
                    explicit_base_from = Some(plain.len());
                }
                '《' => {
                    let mut reading = String::new();
                    let mut closed = false;
                    for c in chars.by_ref() {
                        if c == '》' {
                            closed = true;
                            break;
                        }
                        reading.push(c);
                    }
                    if !closed {
                        plain.push('《');
                        plain.push_str(&reading);
                        continue;
                    }
                    let base_start = match explicit_base_from {
                        Some(from) if from <= plain.len() => from,
                        _ => {
                            // Trailing kanji run is the base.
                            let mut start = plain.len();
                            for (idx, ch) in plain.char_indices().rev() {
                                if is_kanji_like(ch) {
                                    start = idx;
                                } else {
                                    break;
                                }
                            }
                            start
                        }
                    };
                    explicit_base_from = None;
                    if base_start >= plain.len() {
                        // No base: keep the reading as plain text.
                        plain.push_str(&reading);
                        continue;
                    }
                    let base = plain[base_start..].to_string();
                    plain.truncate(base_start);
                    flush_plain(&mut html, &mut plain);
                    let class = if stack.contains(&"ruby-left") {
                        " class=\"aozora-ruby-left\""
                    } else {
                        ""
                    };
                    html.push_str(&format!(
                        "<ruby{class}>{}<rt>{}</rt></ruby>",
                        escape_html(&base),
                        escape_html(&reading)
                    ));
                }
                _ => plain.push(c),
            }
        }
        flush_plain(&mut html, &mut plain);
        for style in stack.iter().rev() {
            html.push_str(&format!("</{}>", style_tag(style).1));
        }
        for style in carried.iter().rev() {
            // Only close carried styles that are still open;
            // ones closed mid-line were removed from open_styles.
            if self.open_styles.contains(style) {
                html.push_str(&format!("</{}>", style_tag(style).1));
            }
        }
        html
    }
}

fn flush_plain(html: &mut String, plain: &mut String) {
    if !plain.is_empty() {
        html.push_str(&escape_html(plain));
        plain.clear();
    }
}

fn is_kanji_like(c: char) -> bool {
    matches!(c,
'\u{4e00}'..='\u{9fff}'
| '\u{3400}'..='\u{4dbf}'
| '々' | '〆' | '〇' | 'ヶ')
}

/// `「target」rest` at the start of an annotation.
fn quoted_target(ann: &str) -> Option<(&str, &str)> {
    let rest = ann.strip_prefix('「')?;
    let end = rest.find('」')?;
    Some((&rest[..end], &rest[end + '」'.len_utf8()..]))
}

fn heading_level(rest: &str) -> Option<usize> {
    if rest.contains("大見出し") {
        Some(1)
    } else if rest.contains("中見出し") {
        Some(2)
    } else if rest.contains("小見出し") {
        Some(3)
    } else {
        None
    }
}

fn ruby_reading(rest: &str) -> Option<&str> {
    // に「Y」のルビ / の左に「Y」のルビ
    if !rest.contains("ルビ") {
        return None;
    }
    let start = rest.find('「')? + '「'.len_utf8();
    let end = rest[start..].find('」')? + start;
    Some(&rest[start..end])
}

fn target_style(rest: &str) -> Option<&'static str> {
    if rest.contains("白ゴマ傍点") {
        Some("emphasis-open")
    } else if rest.contains("白丸傍点") {
        Some("emphasis-open-circle")
    } else if rest.contains("黒丸傍点") {
        Some("emphasis-circle")
    } else if rest.contains("白三角傍点") {
        Some("emphasis-open-triangle")
    } else if rest.contains("黒三角傍点") {
        Some("emphasis-triangle")
    } else if rest.contains("二重傍線") {
        Some("double-underline")
    } else if rest.contains("波線") {
        Some("wavy-underline")
    } else if rest.contains("破線") {
        Some("dashed-underline")
    } else if rest.contains("点線") {
        Some("dotted-underline")
    } else if rest.contains("取消線") || rest.contains("取り消し線") {
        Some("strikethrough")
    } else if rest.contains("横組み") {
        Some("yokogumi")
    } else if rest.contains("傍点") || rest.contains("圏点") {
        Some("emphasis")
    } else if rest.contains("太字") {
        Some("strong")
    } else if rest.contains("斜体") {
        Some("em")
    } else if rest.contains("傍線") || rest.contains("下線") {
        Some("underline")
    } else if rest.contains("大きな文字") {
        Some("large")
    } else if rest.contains("小さな文字") {
        Some("small")
    } else if rest.contains("縦中横") {
        Some("tcy")
    } else if rest.contains("上付き") {
        Some("sup")
    } else if rest.contains("下付き") {
        Some("sub")
    } else {
        None
    }
}

/// Wrap the last occurrence of `target` in `out` with style
/// markers; insert the wrapped target when absent on an
/// otherwise empty line.
fn wrap_target(out: &mut String, target: &str, style: &'static str) {
    if let Some(pos) = out.rfind(target) {
        let tail = out.split_off(pos + target.len());
        out.truncate(pos);
        out.push(MARK_OPEN);
        out.push_str(style);
        out.push(MARK_SEP);
        out.push_str(target);
        out.push(MARK_CLOSE);
        out.push_str(&tail);
    } else if out.trim().is_empty() {
        out.push(MARK_OPEN);
        out.push_str(style);
        out.push(MARK_SEP);
        out.push_str(target);
        out.push(MARK_CLOSE);
    }
}

fn gaiji_char(annotation: &str) -> char {
    // U+XXXX in the note wins.
    if let Some(pos) = annotation.find("U+") {
        let hex: String = annotation[pos + 2..]
            .chars()
            .take_while(|c| c.is_ascii_hexdigit())
            .collect();
        if let Some(c) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
            return c;
        }
    }
    if annotation.contains("二の字点") {
        '〻'
    } else if annotation.contains("ます記号") {
        '〼'
    } else if annotation.contains("踊り字") || annotation.contains("同じく") {
        '々'
    } else if annotation.contains("くの字点") {
        '〳'
    } else if annotation.contains("一の字点") {
        '〻'
    } else {
        '〓'
    }
}

/// Approximate plain text of a marked line (ruby readings and
/// markers removed), for heading matching and TOC labels.
fn plain_text_of_line(marked: &str) -> String {
    let mut out = String::new();
    let mut chars = marked.chars();
    while let Some(c) = chars.next() {
        match c {
            MARK_OPEN => {
                for c in chars.by_ref() {
                    if c == MARK_SEP {
                        break;
                    }
                }
            }
            MARK_CLOSE | '｜' => {}
            '《' => {
                for c in chars.by_ref() {
                    if c == '》' {
                        break;
                    }
                }
            }
            _ => out.push(c),
        }
    }
    out.trim_start_matches('　').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::epub::chapter_plain_text;

    const SAMPLE: &str = "\
港の朝
作例 太郎
-------------------------------------------------------

《》：ルビ
［＃］：注記
-------------------------------------------------------
第一章　出発［＃「第一章　出発」は大見出し］
　朝の光が窓辺《まどべ》に差し込むころ、彼女《かのじょ》はまだ眠っていた。
「おはよう」と声をかけても、返事はない。
　彼は｜青梅《おうめ》の宿を思い出し、重要［＃「重要」に傍点］な手紙を鞄に入れた。
［＃ここから二字下げ］
　引用の段落である。港の朝は早い。
［＃ここで字下げ終わり］
　外字の確認※［＃「𐮷」、U+20BB7］と未知の注記［＃編集者注］の確認。
［＃改ページ］
第二章　海［＃「第二章　海」は大見出し］
　海が見えた。水平線の向こうに、島影がかすんでいた。
底本：「作例集」作例社
入力：作例
校正：作例
";

    #[test]
    fn left_ruby_hanging_indent_and_unknown_notes() {
        let text = "題\n著者\n-------------------------------------------------------\n\n《》：ルビ\n-------------------------------------------------------\n　港［＃「港」の左に「みなと」のルビ］の朝である。未知［＃編集者注］も記録される。\n［＃ここから二字下げ、折り返して四字下げ］\n　折り返しの段落である。\n［＃ここで字下げ終わり］\n［＃ここから罫囲み］\n　囲みの段落。\n［＃ここで罫囲み終わり］\n［＃改丁］\n　次の丁。\n";
        let book = parse_aozora_text(text, None);
        let xhtml = &book.chapters[0].xhtml;
        assert!(
            xhtml.contains("<ruby class=\"aozora-ruby-left\">港<rt>みなと</rt></ruby>"),
            "{xhtml}"
        );
        assert!(
            xhtml.contains("margin-inline-start: 4em;text-indent: -2em;"),
            "{xhtml}"
        );
        assert!(xhtml.contains("border: 1px solid;"), "{xhtml}");
        assert_eq!(book.unknown_annotations, vec!["編集者注"]);
        // 改丁 breaks the chapter like 改ページ.
        assert_eq!(book.chapters.len(), 2);
    }

    #[test]
    fn emphasis_variants_and_line_styles() {
        let text = "題\n著者\n-------------------------------------------------------\n\n《》：ルビ\n-------------------------------------------------------\n　白［＃「白」に白ゴマ傍点］と二重［＃「二重」に二重傍線］と波［＃「波」に波線］と取消［＃「取消」に取消線］である。［＃ここから大きな文字］大きく［＃ここで大きな文字終わり］なる。横［＃「横」は横組み］組み。\n";
        let book = parse_aozora_text(text, None);
        let xhtml = &book.chapters[0].xhtml;
        assert!(xhtml.contains("aozora-emphasis-open"), "{xhtml}");
        assert!(xhtml.contains("aozora-double-underline"), "{xhtml}");
        assert!(xhtml.contains("aozora-wavy-underline"), "{xhtml}");
        assert!(xhtml.contains("aozora-strikethrough"), "{xhtml}");
        assert!(xhtml.contains("aozora-large"), "{xhtml}");
        assert!(xhtml.contains("aozora-yokogumi"), "{xhtml}");
        assert!(
            book.unknown_annotations.is_empty(),
            "{:?}",
            book.unknown_annotations
        );
    }

    #[test]
    fn header_ruby_annotations_and_chapters() {
        let book = parse_aozora_text(SAMPLE, Some("fallback"));
        assert_eq!(book.title, "港の朝");
        assert_eq!(book.metadata.creators, vec!["作例 太郎"]);
        assert!(book.vertical);
        // 大見出し splits chapters; 改ページ too (same boundary
        // here, so exactly two chapters).
        assert_eq!(
            book.chapters.len(),
            2,
            "{:?}",
            book.chapters.iter().map(|c| &c.href).collect::<Vec<_>>()
        );
        let plain0 = chapter_plain_text(&book.chapters[0]);
        assert!(plain0.contains("第一章　出発"), "{plain0}");
        assert!(plain0.contains("窓辺に差し込む"), "{plain0}");
        assert!(
            !plain0.contains("まどべ"),
            "ruby reading excluded: {plain0}"
        );
        assert!(plain0.contains("青梅の宿"), "{plain0}");
        assert!(plain0.contains("\u{20bb7}"), "gaiji U+ resolved: {plain0}");
        assert!(!plain0.contains("編集者注"), "{plain0}");
        assert!(!plain0.contains("底本"), "{plain0}");
        assert!(!plain0.contains("記号について"), "{plain0}");
        let xhtml0 = &book.chapters[0].xhtml;
        assert!(
            xhtml0.contains("<ruby>窓辺<rt>まどべ</rt></ruby>"),
            "{xhtml0}"
        );
        assert!(
            xhtml0.contains("<ruby>青梅<rt>おうめ</rt></ruby>"),
            "{xhtml0}"
        );
        assert!(xhtml0.contains("aozora-emphasis"), "{xhtml0}");
        assert!(
            xhtml0.contains("text-indent: 2em"),
            "block indent: {xhtml0}"
        );
        assert!(xhtml0.contains("<h1>第一章　出発</h1>"), "{xhtml0}");
        // TOC from headings.
        assert_eq!(book.toc.len(), 2);
        assert_eq!(book.toc[0].label, "第一章　出発");
        assert_eq!(book.toc[1].chapter_index, Some(1));
        assert!(book.toc[1].char_offset.is_some());
    }

    #[test]
    fn shift_jis_and_utf16_decode() {
        let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode("　海が見えた。");
        assert_eq!(decode_text_bytes(&sjis), "　海が見えた。");
        let (euc, _, _) = encoding_rs::EUC_JP.encode("　海が見えた。");
        assert_eq!(decode_text_bytes(&euc), "　海が見えた。");
        let utf16: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain("海".encode_utf16().flat_map(|u| u.to_le_bytes()))
            .collect();
        assert_eq!(decode_text_bytes(&utf16), "海");
        assert_eq!(decode_text_bytes("海".as_bytes()), "海");
    }

    #[test]
    fn open_aozora_shift_jis_file() {
        let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode(SAMPLE);
        let path =
            std::env::temp_dir().join(format!("hayate-aozora-test-{}.txt", std::process::id()));
        std::fs::write(&path, &sjis).unwrap();
        let book = open_aozora(&path).expect("opens");
        let _ = std::fs::remove_file(path);
        assert_eq!(book.title, "港の朝");
        assert_eq!(book.chapters.len(), 2);
    }

    #[test]
    fn numbers_parse() {
        assert_eq!(parse_number("三"), Some(3));
        assert_eq!(parse_number("十"), Some(10));
        assert_eq!(parse_number("二十三"), Some(23));
        assert_eq!(parse_number("２"), Some(2));
        assert_eq!(number_before("ここから二字下げ", "字下げ"), Some(2));
    }
}
