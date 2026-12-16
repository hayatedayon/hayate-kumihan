//! EPUB Canonical Fragment Identifiers (CFI).
//!
//! Converts between this core's position model (chapter index +
//! char offset in the chapter plain text, ruby readings excluded)
//! and standard `epubcfi(...)` strings, so bookmarks and markers
//! can be stored in the interoperable form other reading systems
//! understand.
//!
//! Generated CFIs address the spine item
//! (`/6/4[idref]!...`, with the spine step taken from the actual
//! package document), then walk the content document DOM: even
//! steps for element children, odd steps for text chunks, ID
//! assertions where elements carry `id`, and a terminating
//! character offset counted in UTF-16 code units as the CFI
//! specification requires. Range CFIs
//! (`epubcfi(parent,start,end)`) are supported for markers.
//!
//! Resolution is forgiving in the ways the specification intends:
//! ID assertions are used to relocate a step when the numeric
//! path no longer matches, text assertions and side-bias
//! parameters are accepted and ignored, and positions inside
//! excluded text (ruby readings, head matter) resolve to the
//! nearest plain-text position. Malformed or oversized CFIs
//! return `None`; CFIs are untrusted input like the book itself.

use crate::book::{Book, Chapter};
use crate::html::{decode_entities, BLOCK_TAGS};
use crate::location::{BookPosition, CharOffset, TextRange};

/// A range between two positions (marker / selection span).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct CfiRange {
    /// Start of the range.
    pub start: BookPosition,
    /// End of the range.
    pub end: BookPosition,
}

impl CfiRange {
    /// The part of the range inside each chapter, as
    /// `(chapter_index, characters)` in chapter order.
    ///
    /// A range that ends before it starts is read from its earlier end.
    /// The first chapter runs from the start offset to its end, a chapter
    /// in the middle is whole, and the last chapter runs up to the end
    /// offset. An offset past the end of its chapter stops at that end. A
    /// chapter missing from `book` is skipped, and so is a chapter where
    /// the range holds no characters.
    pub fn chapter_ranges(&self, book: &Book) -> Vec<(usize, TextRange)> {
        crate::book::guarded_default(|| {
            let (start, end) = if self.start <= self.end {
                (self.start, self.end)
            } else {
                (self.end, self.start)
            };
            let mut out = Vec::new();
            for chapter_index in start.chapter_index..=end.chapter_index {
                let Some(chapter) = book.chapters.get(chapter_index) else {
                    continue;
                };
                let chapter_len =
                    CharOffset::new(crate::book::chapter_plain_text(chapter).chars().count());
                let from = if chapter_index == start.chapter_index {
                    start.char_offset.min(chapter_len)
                } else {
                    CharOffset::new(0)
                };
                let to = if chapter_index == end.chapter_index {
                    end.char_offset.min(chapter_len)
                } else {
                    chapter_len
                };
                if from < to {
                    out.push((chapter_index, TextRange::new(from, to)));
                }
            }
            out
        })
    }
}

const MAX_CFI_BYTES: usize = 8192;
const MAX_CFI_STEPS: usize = 512;
const MAX_CFI_OFFSET: usize = 10_000_000;
const MAX_DOM_DEPTH: usize = 256;
const MAX_DOM_NODES: usize = 1_000_000;

/// Generate the CFI for a position.
/// Offsets past the chapter end clamp to the end.
pub fn cfi_for_position(book: &Book, position: BookPosition) -> Option<String> {
    crate::book::guarded_default(|| {
        let point = point_for_position(book, position.chapter_index, position.char_offset.get())?;
        Some(format!("epubcfi({})", format_components(&point)))
    })
}

/// Generate the CFI for a position with a text assertion:
/// up to `context_chars` plain-text characters on each side
/// of the point, so other reading systems can relocate it
/// even when the numeric path has drifted. The assertion
/// text comes from the chapter plain text (ruby readings
/// excluded, matching this core's position model).
pub fn cfi_for_position_with_text_assertion(
    book: &Book,
    position: BookPosition,
    context_chars: usize,
) -> Option<String> {
    crate::book::guarded_default(|| {
        let (chapter_index, char_offset) = (position.chapter_index, position.char_offset);
        let mut point = point_for_position(book, chapter_index, char_offset.get())?;
        let chapter = book.chapters.get(chapter_index)?;
        let plain = crate::book::chapter_plain_text(chapter);
        let chars: Vec<char> = plain.chars().collect();
        let offset = char_offset.get().min(chars.len());
        let context = context_chars.min(64);
        let before: String = chars[offset.saturating_sub(context)..offset]
            .iter()
            .collect();
        let after: String = chars[offset..(offset + context).min(chars.len())]
            .iter()
            .collect();
        if let Some(Component::Offset(n)) = point.last() {
            let n = *n;
            let last = point.len() - 1;
            point[last] = Component::TextOffset {
                offset: n,
                before,
                after,
            };
        }
        Some(format!("epubcfi({})", format_components(&point)))
    })
}

/// Generate a range CFI between two positions. Endpoints are
/// ordered automatically when given backwards.
pub fn cfi_for_range(book: &Book, start: BookPosition, end: BookPosition) -> Option<String> {
    crate::book::guarded_default(|| {
        let (start, end) = if end < start {
            (end, start)
        } else {
            (start, end)
        };
        let a = point_for_position(book, start.chapter_index, start.char_offset.get())?;
        let b = point_for_position(book, end.chapter_index, end.char_offset.get())?;
        // Longest common prefix, but never absorb a terminating
        // offset into the parent: offsets stay in the local paths.
        let mut common = 0usize;
        while common < a.len()
            && common < b.len()
            && a[common] == b[common]
            && !matches!(
                a[common],
                Component::Offset(_) | Component::TextOffset { .. }
            )
        {
            common += 1;
        }
        // The parent must at least address the spine element so the
        // local paths stay unambiguous across chapters.
        let common = common.max(1).min(a.len()).min(b.len());
        Some(format!(
            "epubcfi({},{},{})",
            format_components(&a[..common]),
            format_components(&a[common..]),
            format_components(&b[common..])
        ))
    })
}

/// Resolve a point CFI to a chapter + char offset position.
/// Range CFIs resolve to their start point.
pub fn resolve_cfi(book: &Book, cfi: &str) -> Option<BookPosition> {
    crate::book::guarded_default(|| {
        let (start, _) = parse_cfi(cfi)?;
        resolve_point(book, &start)
    })
}

/// Resolve a range CFI. A point CFI resolves to an empty range
/// at that point.
pub fn resolve_cfi_range(book: &Book, cfi: &str) -> Option<CfiRange> {
    crate::book::guarded_default(|| {
        let (start, end) = parse_cfi(cfi)?;
        let start = resolve_point(book, &start)?;
        let end = match &end {
            Some(end) => resolve_point(book, end)?,
            None => start,
        };
        let (start, end) = if end < start {
            (end, start)
        } else {
            (start, end)
        };
        Some(CfiRange { start, end })
    })
}

// ----------------------------------------------------------------
// CFI syntax
// ----------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Component {
    Step {
        index: usize,
        assertion: Option<String>,
    },
    Indirection,
    Offset(usize),
    /// Character offset with a text assertion: the text
    /// immediately before and after the point.
    TextOffset {
        offset: usize,
        before: String,
        after: String,
    },
}

fn escape_assertion(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '^' | '[' | ']' | '(' | ')' | ',' | ';' | '=') {
            out.push('^');
        }
        out.push(c);
    }
    out
}

fn format_components(components: &[Component]) -> String {
    let mut out = String::new();
    for component in components {
        match component {
            Component::Step { index, assertion } => {
                out.push('/');
                out.push_str(&index.to_string());
                if let Some(assertion) = assertion {
                    out.push('[');
                    out.push_str(&escape_assertion(assertion));
                    out.push(']');
                }
            }
            Component::Indirection => out.push('!'),
            Component::Offset(offset) => {
                out.push(':');
                out.push_str(&offset.to_string());
            }
            Component::TextOffset {
                offset,
                before,
                after,
            } => {
                out.push(':');
                out.push_str(&offset.to_string());
                out.push('[');
                out.push_str(&escape_assertion(before));
                out.push(',');
                out.push_str(&escape_assertion(after));
                out.push(']');
            }
        }
    }
    out
}

/// Split on top-level commas (range separators), honouring
/// bracketed assertions and `^` escapes.
fn split_range_parts(inner: &str) -> Option<Vec<String>> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut chars = inner.chars();
    let mut in_bracket = false;
    while let Some(c) = chars.next() {
        match c {
            '^' => {
                current.push(c);
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            '[' => {
                in_bracket = true;
                current.push(c);
            }
            ']' => {
                in_bracket = false;
                current.push(c);
            }
            ',' if !in_bracket => {
                parts.push(std::mem::take(&mut current));
                if parts.len() > 3 {
                    return None;
                }
            }
            _ => current.push(c),
        }
    }
    if in_bracket {
        return None;
    }
    parts.push(current);
    Some(parts)
}

fn parse_components(s: &str) -> Option<Vec<Component>> {
    let bytes = s.as_bytes();
    let mut components = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'/' => {
                i += 1;
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                if start == i {
                    return None;
                }
                let index: usize = s[start..i].parse().ok()?;
                if index == 0 || index > 1_000_000 {
                    return None;
                }
                let assertion = if i < bytes.len() && bytes[i] == b'[' {
                    let (value, next) = parse_assertion(s, i)?;
                    i = next;
                    // An assertion may carry parameters after ';'
                    // (side bias etc.); the ID is the first field.
                    let id = value.split(';').next().unwrap_or("").trim().to_string();
                    if id.is_empty() {
                        None
                    } else {
                        Some(id)
                    }
                } else {
                    None
                };
                components.push(Component::Step { index, assertion });
            }
            b'!' => {
                components.push(Component::Indirection);
                i += 1;
            }
            b':' => {
                i += 1;
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                if start == i {
                    return None;
                }
                let offset: usize = s[start..i].parse().ok()?;
                if offset > MAX_CFI_OFFSET {
                    return None;
                }
                // Optional text assertion `[before,after]` or
                // `[before]` plus `;` parameters (side bias).
                let mut text_assertion: Option<(String, String)> = None;
                if i < bytes.len() && bytes[i] == b'[' {
                    let (value, next) = parse_assertion(s, i)?;
                    i = next;
                    let value = value.split(';').next().unwrap_or("");
                    if !value.is_empty() {
                        text_assertion = Some(match value.split_once(',') {
                            Some((before, after)) => (before.to_string(), after.to_string()),
                            None => (value.to_string(), String::new()),
                        });
                    }
                }
                components.push(match text_assertion {
                    Some((before, after)) => Component::TextOffset {
                        offset,
                        before,
                        after,
                    },
                    None => Component::Offset(offset),
                });
                // Temporal (~) / spatial (@) offsets may follow;
                // they do not change the text position.
                while i < bytes.len() && matches!(bytes[i], b'~' | b'@') {
                    i += 1;
                    while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                        i += 1;
                    }
                    if i < bytes.len() && bytes[i] == b'[' {
                        let (_, next) = parse_assertion(s, i)?;
                        i = next;
                    }
                }
            }
            _ => return None,
        }
        if components.len() > MAX_CFI_STEPS {
            return None;
        }
    }
    Some(components)
}

/// Parse `[...]` at `start`, returning the unescaped content and
/// the index just past the closing bracket.
fn parse_assertion(s: &str, start: usize) -> Option<(String, usize)> {
    let mut out = String::new();
    let mut chars = s[start + 1..].char_indices();
    while let Some((rel, c)) = chars.next() {
        match c {
            '^' => {
                if let Some((_, next)) = chars.next() {
                    out.push(next);
                }
            }
            ']' => return Some((out, start + 1 + rel + 1)),
            _ => out.push(c),
        }
        if out.len() > 1024 {
            return None;
        }
    }
    None
}

/// Parse a CFI string into (start, optional end) component paths.
fn parse_cfi(cfi: &str) -> Option<(Vec<Component>, Option<Vec<Component>>)> {
    let trimmed = cfi.trim();
    if trimmed.len() > MAX_CFI_BYTES {
        return None;
    }
    // Accept a full fragment URI (`book.epub#epubcfi(...)`) and a
    // bare path (`/6/4!/4/2:3`) as well as the canonical form.
    let inner = if let Some(pos) = trimmed.find("epubcfi(") {
        let rest = &trimmed[pos + "epubcfi(".len()..];
        rest.strip_suffix(')')?
    } else if trimmed.starts_with('/') {
        trimmed
    } else {
        return None;
    };
    let parts = split_range_parts(inner)?;
    match parts.len() {
        1 => Some((parse_components(&parts[0])?, None)),
        3 => {
            let parent = parse_components(&parts[0])?;
            let mut start = parent.clone();
            start.extend(parse_components(&parts[1])?);
            let mut end = parent;
            end.extend(parse_components(&parts[2])?);
            if start.len() > MAX_CFI_STEPS || end.len() > MAX_CFI_STEPS {
                return None;
            }
            Some((start, Some(end)))
        }
        _ => None,
    }
}

// ----------------------------------------------------------------
// Generation: position -> components
// ----------------------------------------------------------------

fn point_for_position(
    book: &Book,
    chapter_index: usize,
    char_offset: usize,
) -> Option<Vec<Component>> {
    let chapter = book.chapters.get(chapter_index)?;
    let spine_step = if book.spine_cfi_step == 0 {
        6
    } else {
        book.spine_cfi_step
    };
    // Hand-built books may leave every spine_index at 0; fall
    // back to the chapter index in that case.
    let spine_index = if chapter.spine_index == 0
        && chapter_index != 0
        && book.chapters.iter().all(|c| c.spine_index == 0)
    {
        chapter_index
    } else {
        chapter.spine_index
    };
    let mut components = vec![
        Component::Step {
            index: spine_step,
            assertion: None,
        },
        Component::Step {
            index: (spine_index + 1) * 2,
            assertion: chapter.idref.clone(),
        },
        Component::Indirection,
    ];
    let mapped = ChapterMap::build(chapter);
    let content = mapped.components_for_offset(char_offset);
    // In a chapter nested beyond the depth cap, the tree is flattened and a path can
    // lead back to another position. Such a position gets no CFI.
    if mapped.flattened
        && mapped.offset_for_components(&content) != char_offset.min(mapped.plain_len)
    {
        return None;
    }
    components.extend(content);
    Some(components)
}

// ----------------------------------------------------------------
// Resolution: components -> position
// ----------------------------------------------------------------

fn resolve_point(book: &Book, components: &[Component]) -> Option<BookPosition> {
    // Expect: /spineStep /itemStep [! content...]. The
    // indirection is required by the spec but some generators
    // omit it; accept both.
    let mut steps = components.iter();
    let _spine_step = match steps.next()? {
        Component::Step { index, .. } if index % 2 == 0 => *index,
        _ => return None,
    };
    let (item_index, assertion) = match steps.next()? {
        Component::Step { index, assertion } if index % 2 == 0 => (*index, assertion.clone()),
        _ => return None,
    };
    let spine_index = item_index / 2 - 1;
    let chapter_index = assertion
        .as_deref()
        .and_then(|id| {
            book.chapters
                .iter()
                .position(|c| c.idref.as_deref() == Some(id))
        })
        .or_else(|| {
            book.chapters
                .iter()
                .position(|c| c.spine_index == spine_index)
        })
        .or_else(|| {
            // Hand-built books without spine information.
            (spine_index < book.chapters.len()).then_some(spine_index)
        })?;
    let rest: Vec<Component> = steps.cloned().collect();
    let content: &[Component] = match rest.first() {
        Some(Component::Indirection) => &rest[1..],
        _ => &rest[..],
    };
    let chapter = &book.chapters[chapter_index];
    let mapped = ChapterMap::build(chapter);
    let mut char_offset = mapped.offset_for_components(content);
    // Text assertion relocation: when the assertion text does
    // not surround the resolved point (the book changed since
    // the CFI was minted), search the chapter plain text for
    // the asserted context and move to the nearest match.
    if let Some(Component::TextOffset { before, after, .. }) = content.last() {
        if !(before.is_empty() && after.is_empty()) {
            let plain = crate::book::chapter_plain_text(chapter);
            let chars: Vec<char> = plain.chars().collect();
            let before_chars: Vec<char> = before.chars().collect();
            let after_chars: Vec<char> = after.chars().collect();
            let matches_at = |pos: usize| -> bool {
                pos >= before_chars.len()
                    && chars[pos - before_chars.len()..pos] == before_chars[..]
                    && pos + after_chars.len() <= chars.len()
                    && chars[pos..pos + after_chars.len()] == after_chars[..]
            };
            if !matches_at(char_offset.min(chars.len())) {
                let mut best: Option<usize> = None;
                for pos in 0..=chars.len() {
                    if matches_at(pos)
                        && best.is_none_or(|b| pos.abs_diff(char_offset) < b.abs_diff(char_offset))
                    {
                        best = Some(pos);
                    }
                }
                if let Some(pos) = best {
                    char_offset = pos;
                }
            }
        }
    }
    Some(BookPosition {
        chapter_index,
        char_offset: CharOffset::new(char_offset),
    })
}

// ----------------------------------------------------------------
// Chapter DOM + plain-text mapping
// ----------------------------------------------------------------

#[derive(Debug, Clone)]
struct Node {
    tag: String,
    id: Option<String>,
    alttext: Option<String>,
    children: Vec<Child>,
}

#[derive(Debug, Clone)]
enum Child {
    Element(Node),
    Text(String),
}

const VOID_TAGS: &[&str] = &["br", "img", "image", "hr", "meta", "link", "input", "wbr"];
const SKIP_TAGS: &[&str] = &["head", "style", "script", "title"];

fn parse_attrs(tag: &str) -> Vec<(String, String)> {
    let mut attrs = Vec::new();
    let bytes = tag.as_bytes();
    let mut i = 0usize;
    // Skip the tag name.
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'/' {
        i += 1;
    }
    while i < bytes.len() && attrs.len() < 128 {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let name = tag[name_start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && matches!(bytes[i], b'"' | b'\'') {
                let quote = bytes[i];
                i += 1;
                let value_start = i;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                value = tag[value_start..i].to_string();
                i = (i + 1).min(bytes.len());
            } else {
                let value_start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                value = tag[value_start..i].to_string();
            }
        }
        crate::book::truncate_to_char_boundary(&mut value, 8192);
        if !name.is_empty() {
            attrs.push((name, decode_entities(&value)));
        }
    }
    attrs
}

fn find_tag_end(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut quote: Option<u8> = None;
    for (i, &b) in bytes.iter().enumerate() {
        match quote {
            Some(q) => {
                if b == q {
                    quote = None;
                }
            }
            None => match b {
                b'"' | b'\'' => quote = Some(b),
                b'>' => return Some(i),
                _ => {}
            },
        }
    }
    None
}

fn push_text(parent: &mut Node, text: String) {
    if text.is_empty() {
        return;
    }
    if let Some(Child::Text(last)) = parent.children.last_mut() {
        last.push_str(&text);
    } else {
        parent.children.push(Child::Text(text));
    }
}

/// Tolerant XHTML -> DOM tree. The root is a synthetic
/// `#document` node; malformed markup degrades to a flattened
/// tree instead of failing, mirroring `parse_chapter`.
fn parse_dom(xhtml: &str) -> (Node, bool) {
    let mut stack: Vec<Node> = vec![Node {
        tag: "#document".to_string(),
        id: None,
        alttext: None,
        children: Vec::new(),
    }];
    let mut rest = xhtml;
    let mut node_count = 0usize;
    let mut flattened = false;
    while let Some(lt) = rest.find('<') {
        node_count += 1;
        if node_count > MAX_DOM_NODES {
            break;
        }
        let (text, tail) = rest.split_at(lt);
        if !text.is_empty() {
            if let Some(parent) = stack.last_mut() {
                push_text(parent, decode_entities(text));
            }
        }
        if let Some(stripped) = tail.strip_prefix("<!--") {
            match stripped.find("-->") {
                Some(end) => {
                    rest = &stripped[end + 3..];
                    continue;
                }
                None => break,
            }
        }
        if let Some(stripped) = tail.strip_prefix("<![CDATA[") {
            match stripped.find("]]>") {
                Some(end) => {
                    if let Some(parent) = stack.last_mut() {
                        push_text(parent, stripped[..end].to_string());
                    }
                    rest = &stripped[end + 3..];
                    continue;
                }
                None => break,
            }
        }
        let Some(gt) = find_tag_end(tail) else { break };
        let tag = &tail[1..gt];
        rest = &tail[gt + 1..];
        let trimmed = tag.trim();
        if trimmed.starts_with('!') || trimmed.starts_with('?') {
            continue; // doctype / processing instruction
        }
        let closing = trimmed.starts_with('/');
        let self_closing = trimmed.ends_with('/');
        let name: String = trimmed
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':'))
            .collect::<String>()
            .to_ascii_lowercase();
        let name = name.rsplit(':').next().unwrap_or("").to_string();
        if name.is_empty() {
            continue;
        }
        if closing {
            if let Some(pos) = stack.iter().rposition(|n| n.tag == name) {
                if pos > 0 {
                    let finished: Vec<Node> = stack.drain(pos..).collect();
                    if let Some(parent) = stack.last_mut() {
                        for node in finished {
                            parent.children.push(Child::Element(node));
                        }
                    }
                }
            }
            continue;
        }
        let attrs = parse_attrs(trimmed);
        let attr = |key: &str| attrs.iter().find(|(n, _)| n == key).map(|(_, v)| v.clone());
        let node = Node {
            tag: name.clone(),
            id: attr("id"),
            alttext: attr("alttext"),
            children: Vec::new(),
        };
        if self_closing || VOID_TAGS.contains(&name.as_str()) {
            if let Some(parent) = stack.last_mut() {
                parent.children.push(Child::Element(node));
            }
        } else if stack.len() <= MAX_DOM_DEPTH {
            stack.push(node);
        } else if let Some(parent) = stack.last_mut() {
            // Flatten beyond the depth cap, like parse_chapter.
            flattened = true;
            parent.children.push(Child::Element(node));
        }
    }
    if !rest.is_empty() {
        if let Some(parent) = stack.last_mut() {
            push_text(parent, decode_entities(rest));
        }
    }
    while stack.len() > 1 {
        let node = stack.pop().expect("stack above root");
        if let Some(parent) = stack.last_mut() {
            parent.children.push(Child::Element(node));
        }
    }
    (stack.pop().expect("document root"), flattened)
}

/// The content-document root element: `<html>` when present,
/// otherwise the first element (often `<body>`), otherwise the
/// synthetic document node.
fn content_root(document: &Node) -> &Node {
    let elements: Vec<&Node> = document
        .children
        .iter()
        .filter_map(|c| match c {
            Child::Element(n) => Some(n),
            Child::Text(_) => None,
        })
        .collect();
    if let Some(html) = elements.iter().find(|n| n.tag == "html") {
        return html;
    }
    elements.first().copied().unwrap_or(document)
}

#[derive(Debug, Clone, PartialEq)]
enum SegmentKind {
    /// Real text node; `text` is its decoded content.
    Text,
    /// Synthetic plain-text characters (block separator handled
    /// separately; `<br>`, table cell end, flattened MathML).
    Synthetic,
    /// Zero-width anchor (image, inline SVG, empty ruby).
    Zero,
}

#[derive(Debug, Clone)]
struct Segment {
    kind: SegmentKind,
    /// DOM path of the text node (Text) or element (others).
    path: Vec<Component>,
    text: String,
    plain_start: usize,
    plain_len: usize,
    /// Whether the segment's block survived plain-text filtering.
    counted: bool,
}

struct ChapterMap {
    segments: Vec<Segment>,
    plain_len: usize,
    /// Some elements were nested beyond [`MAX_DOM_DEPTH`] and flattened, so the tree
    /// does not follow the markup there.
    flattened: bool,
}

struct RawSegment {
    kind: SegmentKind,
    path: Vec<Component>,
    text: String,
    plain_len: usize,
    content: bool,
}

fn plain_count(s: &str) -> usize {
    s.chars()
        .filter(|c| !matches!(c, '\n' | '\r' | '\t'))
        .count()
}

fn math_text(node: &Node) -> String {
    if let Some(alt) = &node.alttext {
        if !alt.trim().is_empty() {
            return alt.clone();
        }
    }
    fn walk(node: &Node, out: &mut String) {
        let mut element_children = 0usize;
        for child in &node.children {
            match child {
                Child::Text(text) => {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        out.push_str(trimmed);
                    }
                }
                Child::Element(child_node) => {
                    if element_children >= 1 {
                        match node.tag.as_str() {
                            "mfrac" if element_children == 1 => out.push('/'),
                            "msup" if element_children == 1 => out.push('^'),
                            "msub" if element_children == 1 => out.push('_'),
                            _ => {}
                        }
                    }
                    element_children += 1;
                    match child_node.tag.as_str() {
                        "msqrt" | "mroot" => {
                            out.push_str("√(");
                            walk(child_node, out);
                            out.push(')');
                        }
                        "mspace" => out.push(' '),
                        _ => walk(child_node, out),
                    }
                }
            }
            if out.len() > 64 * 1024 {
                return;
            }
        }
    }
    let mut out = String::new();
    walk(node, &mut out);
    out
}

impl ChapterMap {
    fn build(chapter: &Chapter) -> Self {
        let (document, flattened) = parse_dom(&chapter.xhtml);
        let root = content_root(&document).clone();
        let mut groups: Vec<Vec<RawSegment>> = Vec::new();
        let mut current: Vec<RawSegment> = Vec::new();
        Self::walk(&root, &[], false, &mut groups, &mut current);
        if !current.is_empty() {
            groups.push(current);
        }
        // Assign plain-text offsets exactly like parse_chapter:
        // content blocks separated by one '\n', whitespace-only
        // blocks dropped.
        let mut segments = Vec::new();
        let mut pos = 0usize;
        let mut first = true;
        for group in groups {
            let counted = group.iter().any(|s| s.content);
            if counted {
                if !first {
                    pos += 1; // block separator
                }
                first = false;
            }
            for raw in group {
                segments.push(Segment {
                    kind: raw.kind,
                    path: raw.path,
                    text: raw.text,
                    plain_start: pos,
                    plain_len: raw.plain_len,
                    counted,
                });
                if counted {
                    pos += raw.plain_len;
                }
            }
        }
        Self {
            segments,
            plain_len: pos,
            flattened,
        }
    }

    fn flush(groups: &mut Vec<Vec<RawSegment>>, current: &mut Vec<RawSegment>) {
        if !current.is_empty() {
            groups.push(std::mem::take(current));
        }
    }

    fn walk(
        node: &Node,
        path: &[Component],
        excluded: bool,
        groups: &mut Vec<Vec<RawSegment>>,
        current: &mut Vec<RawSegment>,
    ) {
        let is_block = BLOCK_TAGS.contains(&node.tag.as_str());
        if is_block && !excluded {
            Self::flush(groups, current);
        }
        let node_excluded = excluded
            || SKIP_TAGS.contains(&node.tag.as_str())
            || matches!(node.tag.as_str(), "rt" | "rp");
        if !node_excluded {
            match node.tag.as_str() {
                "br" => current.push(RawSegment {
                    kind: SegmentKind::Synthetic,
                    path: path.to_vec(),
                    text: String::new(),
                    plain_len: 1,
                    content: true,
                }),
                "img" | "image" | "svg" => current.push(RawSegment {
                    kind: SegmentKind::Zero,
                    path: path.to_vec(),
                    text: String::new(),
                    plain_len: 0,
                    content: true,
                }),
                "ruby" => current.push(RawSegment {
                    kind: SegmentKind::Zero,
                    path: path.to_vec(),
                    text: String::new(),
                    plain_len: 0,
                    content: true,
                }),
                "math" => {
                    let text = math_text(node);
                    current.push(RawSegment {
                        kind: SegmentKind::Synthetic,
                        path: path.to_vec(),
                        plain_len: plain_count(&text),
                        text,
                        content: true,
                    });
                }
                _ => {}
            }
        }
        if node.tag == "svg" || node.tag == "math" {
            if is_block && !excluded {
                Self::flush(groups, current);
            }
            return;
        }
        let mut element_pos = 0usize;
        for child in &node.children {
            match child {
                Child::Element(child_node) => {
                    let mut child_path = path.to_vec();
                    child_path.push(Component::Step {
                        index: (element_pos + 1) * 2,
                        assertion: child_node.id.clone(),
                    });
                    element_pos += 1;
                    Self::walk(child_node, &child_path, node_excluded, groups, current);
                    if !node_excluded && matches!(child_node.tag.as_str(), "td" | "th") {
                        current.push(RawSegment {
                            kind: SegmentKind::Synthetic,
                            path: child_path,
                            text: String::new(),
                            plain_len: 1,
                            content: true,
                        });
                    }
                }
                Child::Text(text) => {
                    if !node_excluded {
                        let mut text_path = path.to_vec();
                        text_path.push(Component::Step {
                            index: element_pos * 2 + 1,
                            assertion: None,
                        });
                        current.push(RawSegment {
                            kind: SegmentKind::Text,
                            path: text_path,
                            plain_len: plain_count(text),
                            content: !text.trim().is_empty(),
                            text: text.clone(),
                        });
                    }
                }
            }
        }
        if is_block && !excluded {
            Self::flush(groups, current);
        }
    }

    /// DOM components for a plain-text offset.
    fn components_for_offset(&self, char_offset: usize) -> Vec<Component> {
        let offset = char_offset.min(self.plain_len);
        let counted: Vec<&Segment> = self.segments.iter().filter(|s| s.counted).collect();
        // Prefer a text segment containing the offset.
        for segment in &counted {
            if segment.kind == SegmentKind::Text
                && offset >= segment.plain_start
                && offset < segment.plain_start + segment.plain_len
            {
                return text_components(segment, offset - segment.plain_start);
            }
        }
        // Offset at a segment end (including block separators and
        // synthetic characters): end of the preceding text.
        for segment in counted.iter().rev() {
            if segment.kind == SegmentKind::Text
                && segment.plain_start + segment.plain_len == offset
            {
                return text_components(segment, segment.plain_len);
            }
        }
        // Zero-width / synthetic anchor exactly here, else the
        // next segment's start, else the last segment.
        for segment in &counted {
            if segment.plain_start >= offset {
                return match segment.kind {
                    SegmentKind::Text => text_components(segment, 0),
                    _ => segment.path.clone(),
                };
            }
        }
        match counted.last() {
            Some(segment) => match segment.kind {
                SegmentKind::Text => text_components(segment, segment.plain_len),
                _ => segment.path.clone(),
            },
            None => Vec::new(),
        }
    }

    /// Plain-text offset for DOM components inside the chapter.
    fn offset_for_components(&self, components: &[Component]) -> usize {
        let (steps, offset) = match components.last() {
            Some(Component::Offset(offset)) => (&components[..components.len() - 1], Some(*offset)),
            Some(Component::TextOffset { offset, .. }) => {
                (&components[..components.len() - 1], Some(*offset))
            }
            _ => (components, None),
        };
        if steps.is_empty() {
            return 0;
        }
        // Exact text-node match.
        if let Some(segment) = self
            .segments
            .iter()
            .find(|s| s.kind == SegmentKind::Text && paths_equal(&s.path, steps))
        {
            let within = offset
                .map(|utf16| plain_within_text(&segment.text, utf16))
                .unwrap_or(0);
            return (segment.plain_start + within.min(segment.plain_len)).min(self.plain_len);
        }
        // Element (or excluded text) target: first counted
        // segment at or after the target in document order wins;
        // a target inside an element resolves to its first text.
        for segment in self.segments.iter().filter(|s| s.counted) {
            if path_order(&segment.path, steps) != std::cmp::Ordering::Less {
                // A synthetic/zero segment that *is* the target
                // (image, br, math) anchors at its own position.
                return segment.plain_start.min(self.plain_len);
            }
        }
        self.plain_len
    }
}

fn paths_equal(a: &[Component], b: &[Component]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b.iter()).all(|(x, y)| match (x, y) {
            (Component::Step { index: i, .. }, Component::Step { index: j, .. }) => i == j,
            _ => x == y,
        })
}

/// Document-order comparison of two DOM paths. An ancestor path
/// sorts before its descendants.
fn path_order(a: &[Component], b: &[Component]) -> std::cmp::Ordering {
    for (x, y) in a.iter().zip(b.iter()) {
        let (xi, yi) = match (x, y) {
            (Component::Step { index: i, .. }, Component::Step { index: j, .. }) => (*i, *j),
            _ => continue,
        };
        match xi.cmp(&yi) {
            std::cmp::Ordering::Equal => {}
            other => return other,
        }
    }
    a.len().cmp(&b.len())
}

/// Components addressing `plain_within` chars into a text segment.
fn text_components(segment: &Segment, plain_within: usize) -> Vec<Component> {
    let mut components = segment.path.clone();
    components.push(Component::Offset(utf16_offset_for_plain(
        &segment.text,
        plain_within,
    )));
    components
}

/// UTF-16 code-unit offset of the position after `plain_within`
/// counted chars (plain text drops \n/\r/\t).
fn utf16_offset_for_plain(text: &str, plain_within: usize) -> usize {
    let mut counted = 0usize;
    let mut utf16 = 0usize;
    for c in text.chars() {
        if counted >= plain_within {
            break;
        }
        utf16 += c.len_utf16();
        if !matches!(c, '\n' | '\r' | '\t') {
            counted += 1;
        }
    }
    utf16
}

/// Counted plain chars before a UTF-16 code-unit offset.
fn plain_within_text(text: &str, utf16_offset: usize) -> usize {
    let mut counted = 0usize;
    let mut utf16 = 0usize;
    for c in text.chars() {
        if utf16 >= utf16_offset {
            break;
        }
        utf16 += c.len_utf16();
        if !matches!(c, '\n' | '\r' | '\t') {
            counted += 1;
        }
    }
    counted
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::chapter_plain_text;

    fn book() -> Book {
        let chapter = |href: &str, xhtml: &str, spine_index: usize, idref: &str| Chapter {
            href: href.to_string(),
            xhtml: xhtml.to_string(),
            linear: true,
            spine_index,
            idref: Some(idref.to_string()),
            ..Default::default()
        };
        Book {
            title: "CFIの本".to_string(),
            chapters: vec![
                chapter(
                    "OEBPS/chap1.xhtml",
                    r#"<html><head><title>一</title></head><body id="body01"><h1>第一章</h1><p id="para05">彼は<ruby>漢字<rt>かんじ</rt></ruby>を書いた。😀次の文。</p><p>海が見えた。</p></body></html>"#,
                    1,
                    "chap01ref",
                ),
                chapter(
                    "OEBPS/chap2.xhtml",
                    r#"<html><body><p>第二章の本文です。</p></body></html>"#,
                    3,
                    "chap02ref",
                ),
            ],
            spine_cfi_step: 6,
            ..Default::default()
        }
    }

    /// 罫線（`<hr>`）のまわりの本。期待する CFI は、EPUB CFI の決まりどおりに XHTML の木から
    /// 手で数えた値（`body` は `html` の 2 番目の要素なので `/4`、要素の子は偶数、文字の節は
    /// `/1`・`/3`…）。位置の数え方（core の文字数）から作った値ではない。
    fn book_with_rules() -> Book {
        let chapter = |xhtml: &str, spine_index: usize, idref: &str| Chapter {
            href: format!("OEBPS/{idref}.xhtml"),
            xhtml: xhtml.to_string(),
            linear: true,
            spine_index,
            idref: Some(idref.to_string()),
            ..Default::default()
        };
        let head = "<head><title>x</title></head>";
        Book {
            chapters: vec![
                chapter(
                    &format!("<html>{head}<body><p>あいう</p><hr/><p>えおか</p></body></html>"),
                    0,
                    "a",
                ),
                chapter(
                    &format!("<html>{head}<body><p>す</p><hr/><hr/><p>た</p></body></html>"),
                    1,
                    "b",
                ),
                chapter(
                    &format!("<html>{head}<body><p>の<hr/>ひ</p></body></html>"),
                    2,
                    "c",
                ),
                chapter(
                    &format!("<html>{head}<body><hr/><p>き</p></body></html>"),
                    3,
                    "d",
                ),
            ],
            spine_cfi_step: 6,
            ..Default::default()
        }
    }

    #[test]
    fn cfi_around_an_hr_follows_the_dom() {
        let book = book_with_rules();
        // (章, 字, core の位置, 期待する CFI)
        let cases = [
            (0, 'あ', 0, "epubcfi(/6/2[a]!/4/2/1:0)"),
            (0, 'う', 2, "epubcfi(/6/2[a]!/4/2/1:2)"),
            (0, 'え', 4, "epubcfi(/6/2[a]!/4/6/1:0)"),
            (0, 'か', 6, "epubcfi(/6/2[a]!/4/6/1:2)"),
            (1, 'す', 0, "epubcfi(/6/4[b]!/4/2/1:0)"),
            (1, 'た', 2, "epubcfi(/6/4[b]!/4/8/1:0)"),
            (2, 'の', 0, "epubcfi(/6/6[c]!/4/2/1:0)"),
            (2, 'ひ', 1, "epubcfi(/6/6[c]!/4/2/3:0)"),
            (3, 'き', 0, "epubcfi(/6/8[d]!/4/4/1:0)"),
        ];
        for (chapter, ch, offset, expected) in cases {
            let plain: Vec<char> = chapter_plain_text(&book.chapters[chapter])
                .chars()
                .collect();
            assert_eq!(plain[offset], ch, "章 {chapter} の {offset} 字目");
            assert_eq!(
                cfi_for_position(&book, BookPosition::new(chapter, CharOffset::new(offset)))
                    .as_deref(),
                Some(expected),
                "{ch}"
            );
            assert_eq!(
                resolve_cfi(&book, expected),
                Some(BookPosition {
                    chapter_index: chapter,
                    char_offset: CharOffset::new(offset)
                }),
                "{expected}"
            );
        }
    }

    #[test]
    fn a_cfi_made_before_hr_added_no_characters_still_resolves() {
        // 罫線が字を足していたころは、罫線より後ろの字の CFI が、どれも本文の端
        // （`/4/6/1:3`）になっていた。その形の CFI は、今も落ちずに、CFI が指す本文の位置に解ける。
        let book = book_with_rules();
        assert_eq!(
            resolve_cfi(&book, "epubcfi(/6/2[a]!/4/6/1:3)"),
            Some(BookPosition {
                chapter_index: 0,
                char_offset: CharOffset::new(7)
            })
        );
        for old in [
            "epubcfi(/6/4[b]!/4/8/1:3)",
            "epubcfi(/6/6[c]!/4/2/3:2)",
            "epubcfi(/6/8[d]!/4/4/1:3)",
            "epubcfi(/6/2[a]!/4/6/1:99)",
        ] {
            let resolved = resolve_cfi(&book, old).expect(old);
            let end = chapter_plain_text(&book.chapters[resolved.chapter_index])
                .chars()
                .count();
            assert!(resolved.char_offset.get() <= end, "{old}");
        }
    }

    #[test]
    fn cfi_text_assertion_roundtrips_and_relocates() {
        let book = book();
        let plain = chapter_plain_text(&book.chapters[0]);
        let offset = plain.chars().position(|c| c == '海').expect("umi");
        let cfi = cfi_for_position_with_text_assertion(
            &book,
            BookPosition::new(0, CharOffset::new(offset)),
            4,
        )
        .expect("cfi");
        assert!(cfi.contains('[') && cfi.contains(','), "{cfi}");
        assert_eq!(
            resolve_cfi(&book, &cfi),
            Some(BookPosition {
                chapter_index: 0,
                char_offset: CharOffset::new(offset)
            })
        );
        // Drifted numeric offset: the assertion relocates to
        // the asserted context.
        let colon = cfi.rfind(':').expect("offset");
        let bracket = cfi.rfind('[').expect("assertion");
        let drifted = format!("{}:0{}", &cfi[..colon], &cfi[bracket..]);
        assert_eq!(
            resolve_cfi(&book, &drifted),
            Some(BookPosition {
                chapter_index: 0,
                char_offset: CharOffset::new(offset)
            }),
            "drifted {drifted}"
        );
    }

    #[test]
    fn cfi_roundtrips_every_plain_offset() {
        let book = book();
        for (ci, chapter) in book.chapters.iter().enumerate() {
            let plain = chapter_plain_text(chapter);
            for offset in 0..=plain.chars().count() {
                let cfi = cfi_for_position(&book, BookPosition::new(ci, CharOffset::new(offset)))
                    .expect("cfi");
                let resolved = resolve_cfi(&book, &cfi).expect("resolves");
                assert_eq!(
                    resolved,
                    BookPosition {
                        chapter_index: ci,
                        char_offset: CharOffset::new(offset)
                    },
                    "offset {offset} cfi {cfi} plain {plain:?}"
                );
            }
        }
    }

    #[test]
    fn cfi_uses_spine_position_id_assertions_and_utf16() {
        let book = book();
        let plain = chapter_plain_text(&book.chapters[0]);
        // Spine index 1 (a cover item precedes it) -> step /4.
        let start = cfi_for_position(&book, BookPosition::new(0, CharOffset::new(0))).unwrap();
        assert!(
            start.starts_with("epubcfi(/6/4[chap01ref]!/4[body01]/"),
            "{start}"
        );
        // Offset just after the emoji: UTF-16 units, not chars.
        let emoji = plain.chars().position(|c| c == '😀').unwrap();
        let cfi =
            cfi_for_position(&book, BookPosition::new(0, CharOffset::new(emoji + 1))).unwrap();
        assert!(cfi.ends_with(":7)"), "{cfi}");
        assert_eq!(
            resolve_cfi(&book, &cfi).unwrap().char_offset,
            CharOffset::new(emoji + 1)
        );
        // External CFI with text assertion and side bias parses.
        let external = "epubcfi(/6/4[chap01ref]!/4[body01]/4[para05]/1:2[彼は,漢字;s=b])";
        let resolved = resolve_cfi(&book, external).unwrap();
        assert_eq!(resolved.chapter_index, 0);
        assert_eq!(
            plain.chars().nth(resolved.char_offset.get()),
            Some('漢'),
            "plain {plain:?} resolved {resolved:?}"
        );
        // Full fragment URI form.
        let uri = format!("book.epub#{start}");
        assert_eq!(
            resolve_cfi(&book, &uri).unwrap().char_offset,
            CharOffset::new(0)
        );
    }

    #[test]
    fn cfi_range_roundtrips() {
        let book = book();
        let plain = chapter_plain_text(&book.chapters[0]);
        let sea = plain.chars().position(|c| c == '海').unwrap();
        let range = CfiRange {
            start: BookPosition {
                chapter_index: 0,
                char_offset: CharOffset::new(sea),
            },
            end: BookPosition {
                chapter_index: 0,
                char_offset: CharOffset::new(sea + 3),
            },
        };
        let cfi = cfi_for_range(&book, range.start, range.end).unwrap();
        assert_eq!(resolve_cfi_range(&book, &cfi), Some(range), "{cfi}");
        // Across chapters.
        let cross = CfiRange {
            start: BookPosition {
                chapter_index: 0,
                char_offset: CharOffset::new(sea),
            },
            end: BookPosition {
                chapter_index: 1,
                char_offset: CharOffset::new(3),
            },
        };
        let cfi = cfi_for_range(&book, cross.start, cross.end).unwrap();
        assert_eq!(resolve_cfi_range(&book, &cfi), Some(cross), "{cfi}");
        // Backwards endpoints are ordered.
        let cfi = cfi_for_range(&book, cross.end, cross.start).unwrap();
        assert_eq!(resolve_cfi_range(&book, &cfi), Some(cross), "{cfi}");
    }

    #[test]
    fn malformed_cfi_is_none_not_panic() {
        let book = book();
        for bad in [
            "",
            "epubcfi(",
            "epubcfi(/6)",
            "epubcfi(/6/4!/4/2:99999999999)",
            "epubcfi(/6/4!/4/2[unclosed)",
            "epubcfi(/6/999999!/4/2:0)",
            "javascript:alert(1)",
            &format!("epubcfi(/6/4!{})", "/2".repeat(600)),
            &"x".repeat(9000),
        ] {
            assert_eq!(resolve_cfi(&book, bad), None, "{bad:.60}");
        }
        assert_eq!(
            cfi_for_position(&book, BookPosition::new(99, CharOffset::new(0))),
            None
        );
    }

    /// 5 字の章を 3 つ並べた本（各章の本文は `<p>` 1 つ）。
    fn three_chapter_book() -> Book {
        let chapter = |href: &str, text: &str, spine_index: usize| Chapter {
            href: href.to_string(),
            xhtml: format!("<html><body><p>{text}</p></body></html>"),
            linear: true,
            spine_index,
            ..Default::default()
        };
        Book {
            chapters: vec![
                chapter("OEBPS/chap1.xhtml", "あいうえお", 0),
                chapter("OEBPS/chap2.xhtml", "かきくけこ", 1),
                chapter("OEBPS/chap3.xhtml", "さしすせそ", 2),
            ],
            ..Default::default()
        }
    }

    fn at(chapter_index: usize, char_offset: usize) -> BookPosition {
        BookPosition {
            chapter_index,
            char_offset: CharOffset::new(char_offset),
        }
    }

    fn range(start: usize, end: usize) -> TextRange {
        TextRange::new(CharOffset::new(start), CharOffset::new(end))
    }

    #[test]
    fn chapter_ranges_split_a_range_across_chapters() {
        let book = three_chapter_book();
        let spanning = CfiRange {
            start: at(0, 3),
            end: at(2, 2),
        };
        assert_eq!(
            spanning.chapter_ranges(&book),
            vec![(0, range(3, 5)), (1, range(0, 5)), (2, range(0, 2))]
        );
        let inside = CfiRange {
            start: at(1, 1),
            end: at(1, 4),
        };
        assert_eq!(inside.chapter_ranges(&book), vec![(1, range(1, 4))]);
    }

    #[test]
    fn chapter_ranges_read_a_backwards_range_from_its_earlier_end() {
        let book = three_chapter_book();
        let backwards = CfiRange {
            start: at(2, 2),
            end: at(0, 3),
        };
        let forwards = CfiRange {
            start: at(0, 3),
            end: at(2, 2),
        };
        assert_eq!(
            backwards.chapter_ranges(&book),
            forwards.chapter_ranges(&book)
        );
        let same_chapter = CfiRange {
            start: at(1, 4),
            end: at(1, 1),
        };
        assert_eq!(same_chapter.chapter_ranges(&book), vec![(1, range(1, 4))]);
    }

    #[test]
    fn chapter_ranges_clamp_offsets_and_skip_empty_pieces() {
        let book = three_chapter_book();
        // An offset past the chapter's end stops at the end.
        let past_end = CfiRange {
            start: at(0, 2),
            end: at(0, 99),
        };
        assert_eq!(past_end.chapter_ranges(&book), vec![(0, range(2, 5))]);
        // A start at the end of its chapter leaves nothing in that chapter.
        let from_end = CfiRange {
            start: at(0, 5),
            end: at(1, 2),
        };
        assert_eq!(from_end.chapter_ranges(&book), vec![(1, range(0, 2))]);
        // An empty range, and a range in a chapter the book does not have.
        let empty = CfiRange {
            start: at(1, 2),
            end: at(1, 2),
        };
        assert!(empty.chapter_ranges(&book).is_empty());
        let missing = CfiRange {
            start: at(1, 3),
            end: at(7, 1),
        };
        assert_eq!(
            missing.chapter_ranges(&book),
            vec![(1, range(3, 5)), (2, range(0, 5))]
        );
    }

    /// 空の表のセルを深く入れ子にした章。深さの上限（256 段）を超える。
    fn nested_empty_tables(depth: usize) -> Book {
        let mut xhtml = String::from("<html><body><p>あ</p>");
        xhtml.push_str(&"<table><tr><td>".repeat(depth));
        xhtml.push_str(&"</td></tr></table>".repeat(depth));
        xhtml.push_str("<p>い</p></body></html>");
        Book {
            chapters: vec![Chapter {
                href: "OEBPS/deep.xhtml".to_string(),
                xhtml,
                linear: true,
                spine_index: 0,
                idref: Some("deep".to_string()),
                ..Default::default()
            }],
            spine_cfi_step: 6,
            ..Default::default()
        }
    }

    /// 深さの上限を超えた章では、CFI を作れる位置は、読み戻すと同じ位置へ戻り、
    /// 戻らない位置では CFI を作らない（別の位置へ戻る CFI を渡さない）。
    #[test]
    fn a_cfi_in_a_chapter_nested_beyond_the_cap_returns_to_its_position_or_is_not_made() {
        let depth = MAX_DOM_DEPTH + 44;
        let book = nested_empty_tables(depth);
        let total = chapter_plain_text(&book.chapters[0]).chars().count();
        let mut made = 0;
        let mut refused = 0;
        let probes = (0..=total)
            .filter(|o| *o < 6 || *o % 37 == 0 || *o + 40 >= total)
            .collect::<Vec<_>>();
        for offset in probes {
            let position = BookPosition::new(0, CharOffset::new(offset));
            match cfi_for_position(&book, position) {
                Some(cfi) => {
                    made += 1;
                    assert_eq!(
                        resolve_cfi(&book, &cfi),
                        Some(position),
                        "offset {offset} cfi {cfi}"
                    );
                }
                None => refused += 1,
            }
        }
        assert!(made > 0, "the first paragraph must still get a CFI");
        assert!(
            refused > 0,
            "the chapter has positions that cannot round-trip"
        );
    }
}
