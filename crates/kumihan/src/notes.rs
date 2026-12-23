//! Footnote popup support: pair `epub:type="noteref"` references
//! with their footnote bodies so a host can show the note in a
//! popup instead of jumping to it.
//!
//! A note body is recognised by `epub:type` (`footnote`,
//! `endnote`, `rearnote`) on the element holding it, or — for
//! books that mark only the reference — by being the target of a
//! `noteref` link. Char offsets index into the chapter plain
//! text, like everywhere else in this crate.

use crate::book::Book;
use crate::html::{parse_chapter_without_relations, Inline, ParsedChapter};
use crate::location::CharOffset;

/// What kind of note a body is, from its `epub:type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NoteKind {
    /// An `epub:type="footnote"` note.
    Footnote,
    /// An `epub:type="endnote"` note.
    Endnote,
    /// An `epub:type="rearnote"` note.
    Rearnote,
    /// An `<aside>` (or other element) targeted by a `noteref`
    /// link without a note `epub:type` of its own.
    Aside,
}

/// One footnote body, ready for a popup.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Footnote {
    /// What kind of note it is.
    pub kind: NoteKind,
    /// Element `id` of the note, when declared.
    pub id: Option<String>,
    /// Chapter holding the note.
    pub chapter_index: usize,
    /// Char range in the chapter plain text.
    pub char_start: CharOffset,
    /// Offset after the last character of the note.
    pub char_end: CharOffset,
    /// Note text (plain text slice, trimmed). Capped at
    /// [`MAX_NOTE_TEXT_CHARS`]; `truncated` says whether the cap
    /// cut it.
    pub text: String,
    /// Whether the text was cut at the cap.
    pub truncated: bool,
}

/// One in-text note reference (`epub:type="noteref"`, or a link
/// whose target is a note body).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct NoteReference {
    /// Chapter holding the reference.
    pub chapter_index: usize,
    /// Char range of the reference label in the chapter plain text.
    pub char_start: CharOffset,
    /// Offset after the last character of the label.
    pub char_end: CharOffset,
    /// Reference label as written (e.g. `※1`, `1`).
    pub label: String,
    /// Resolved link target (`archive/path.xhtml#fragment`).
    pub href: String,
    /// Chapter of the note body the reference points at, when it could be resolved.
    pub target_chapter: Option<usize>,
    /// Character offset of the note body in `target_chapter`, when it could be resolved.
    pub target_offset: Option<CharOffset>,
    /// The note body this reference points at, when found.
    pub note: Option<Footnote>,
}

/// A crafted book must not mint unbounded notes/references.
const MAX_NOTES: usize = 10_000;
/// Popup text ceiling; real footnotes are far shorter.
pub const MAX_NOTE_TEXT_CHARS: usize = 100_000;

fn note_kind_of(types: &str) -> Option<NoteKind> {
    types.split_whitespace().find_map(|t| match t {
        "footnote" | "doc-footnote" => Some(NoteKind::Footnote),
        "endnote" | "doc-endnote" => Some(NoteKind::Endnote),
        "rearnote" => Some(NoteKind::Rearnote),
        _ => None,
    })
}

/// Short marker labels Japanese books use for untyped note
/// references: `*1`, `※2`, `注3`, `〔六〕`, `[4]`, superscript
/// digits. Long labels are ordinary links, not notes.
fn looks_like_note_label(label: &str) -> bool {
    let label = label.trim();
    let chars: Vec<char> = label.chars().collect();
    if chars.is_empty() || chars.len() > 8 {
        return false;
    }
    let is_digit = |c: char| c.is_ascii_digit() || ('０'..='９').contains(&c);
    let is_superscript = |c: char| "⁰¹²³⁴⁵⁶⁷⁸⁹".contains(c);
    if chars.iter().all(|c| is_superscript(*c)) {
        return true;
    }
    let body: &[char] = match chars.first() {
        Some('*' | '※' | '†' | '‡' | '§' | '注') => &chars[1..],
        Some('[') if chars.last() == Some(&']') => &chars[1..chars.len() - 1],
        Some('〔') if chars.last() == Some(&'〕') => {
            // 〔六〕 style: kanji or digit inside.
            let inner = &chars[1..chars.len() - 1];
            return !inner.is_empty()
                && inner
                    .iter()
                    .all(|c| is_digit(*c) || "一二三四五六七八九十百".contains(*c));
        }
        _ => &chars[..],
    };
    !body.is_empty() && body.iter().all(|c| is_digit(*c))
}

/// (kind, id) of the innermost note element on an inline's path.
fn inline_note(
    elems: &crate::html::ElemTable,
    inline: &Inline,
) -> Option<(NoteKind, Option<String>)> {
    let ctx = match inline {
        Inline::Text { ctx, .. }
        | Inline::Ruby { ctx, .. }
        | Inline::Image { ctx, .. }
        | Inline::Math { ctx, .. }
        | Inline::Svg { ctx, .. }
        | Inline::CellEnd { ctx, .. } => ctx,
        Inline::Break { .. } => return None,
    };
    // 鎖は末尾（自分）から根へ向かって、最初に注と分かる要素を探す。
    let mut found = None;
    elems.chain(ctx.elem).any(|elem| {
        found = elem
            .epub_type()
            .and_then(note_kind_of)
            .or_else(|| elem.attr("role").and_then(note_kind_of))
            .map(|kind| (kind, elem.id.as_ref().map(|id| id.as_str().to_string())));
        found.is_some()
    });
    found
}

fn make_footnote(
    kind: NoteKind,
    id: Option<String>,
    chapter_index: usize,
    plain: &[char],
    char_start: usize,
    char_end: usize,
) -> Footnote {
    // Trim surrounding whitespace (including block separators).
    let mut start = char_start.min(plain.len());
    let mut end = char_end.min(plain.len()).max(start);
    while start < end && plain[start].is_whitespace() {
        start += 1;
    }
    while end > start && plain[end - 1].is_whitespace() {
        end -= 1;
    }
    let truncated = end - start > MAX_NOTE_TEXT_CHARS;
    let text_end = if truncated {
        start + MAX_NOTE_TEXT_CHARS
    } else {
        end
    };
    Footnote {
        kind,
        id,
        chapter_index,
        char_start: CharOffset::new(start),
        char_end: CharOffset::new(end),
        text: plain[start..text_end].iter().collect(),
        truncated,
    }
}

/// Note bodies declared with a note `epub:type` in one chapter:
/// consecutive inlines inside the same note element form one
/// note (a note spanning several blocks included).
fn typed_notes(chapter_index: usize, parsed: &ParsedChapter) -> Vec<Footnote> {
    let plain: Vec<char> = parsed.plain_text.chars().collect();
    let mut notes: Vec<Footnote> = Vec::new();
    // Open note: (kind, id, start, end).
    let mut open: Option<(NoteKind, Option<String>, usize, usize)> = None;
    let flush = |open: &mut Option<(NoteKind, Option<String>, usize, usize)>,
                 notes: &mut Vec<Footnote>| {
        if let Some((kind, id, start, end)) = open.take() {
            if notes.len() < MAX_NOTES {
                notes.push(make_footnote(kind, id, chapter_index, &plain, start, end));
            }
        }
    };
    for block in &parsed.blocks {
        for inline in &block.inlines {
            match inline_note(&parsed.elems, inline) {
                Some((kind, id)) => {
                    let start = inline.char_offset();
                    let end = start + inline.char_len();
                    match &mut open {
                        // Same note element continuing (allow the
                        // block separator between its blocks).
                        Some((k, i, _, open_end))
                            if *k == kind && *i == id && start <= *open_end + 1 =>
                        {
                            *open_end = (*open_end).max(end);
                        }
                        _ => {
                            flush(&mut open, &mut notes);
                            open = Some((kind, id, start, end));
                        }
                    }
                }
                None => flush(&mut open, &mut notes),
            }
        }
    }
    flush(&mut open, &mut notes);
    notes
}

/// All note bodies in the book, in document order. Includes
/// notes in non-linear chapters (the usual home of endnotes)
/// and `noteref` targets that carry no note `epub:type`.
pub fn footnotes(book: &Book) -> Vec<Footnote> {
    crate::book::guarded_default(|| {
        let parsed: Vec<ParsedChapter> = book
            .chapters
            .iter()
            .map(|c| parse_chapter_without_relations(&c.xhtml, &c.href))
            .collect();
        collect_footnotes(book, &parsed)
    })
}

fn collect_footnotes(book: &Book, parsed: &[ParsedChapter]) -> Vec<Footnote> {
    let mut notes: Vec<Footnote> = Vec::new();
    for (ci, chapter) in parsed.iter().enumerate() {
        notes.extend(typed_notes(ci, chapter));
        if notes.len() >= MAX_NOTES {
            return notes;
        }
    }
    // noteref targets without a note epub:type: the block holding
    // the anchor is the note body.
    for reference in raw_references(book, parsed) {
        if notes.len() >= MAX_NOTES {
            break;
        }
        let (Some(target_chapter), Some(target_offset)) =
            (reference.target_chapter, reference.target_offset)
        else {
            continue;
        };
        let already = notes.iter().any(|n| {
            n.chapter_index == target_chapter
                && target_offset >= n.char_start
                && target_offset <= n.char_end
        });
        if already {
            continue;
        }
        let Some(chapter) = parsed.get(target_chapter) else {
            continue;
        };
        if let Some(note) = block_note(target_chapter, chapter, target_offset.get(), &reference) {
            notes.push(note);
        }
    }
    notes.sort_by_key(|n| (n.chapter_index, n.char_start));
    notes
}

/// Note body from the block containing `offset` (the anchor of a
/// `noteref` target with no note `epub:type`).
fn block_note(
    chapter_index: usize,
    parsed: &ParsedChapter,
    offset: usize,
    reference: &NoteReference,
) -> Option<Footnote> {
    let plain: Vec<char> = parsed.plain_text.chars().collect();
    for block in &parsed.blocks {
        let Some(first) = block.inlines.first() else {
            continue;
        };
        let start = first.char_offset();
        let end = block
            .inlines
            .iter()
            .map(|i| i.char_offset() + i.char_len())
            .max()
            .unwrap_or(start);
        if offset >= start && offset <= end {
            let id = reference
                .href
                .split_once('#')
                .map(|(_, frag)| frag.to_string());
            // An <aside> ancestor names the kind; anything else is
            // still a note body by virtue of being referenced.
            let kind = if parsed.elems.chain(block.elem).any(|e| e.tag == "aside") {
                NoteKind::Aside
            } else {
                NoteKind::Footnote
            };
            return Some(make_footnote(kind, id, chapter_index, &plain, start, end));
        }
    }
    None
}

/// References before note bodies are attached.
fn raw_references(book: &Book, parsed: &[ParsedChapter]) -> Vec<NoteReference> {
    let mut refs: Vec<NoteReference> = Vec::new();
    for (ci, chapter) in parsed.iter().enumerate() {
        for block in &chapter.blocks {
            for inline in &block.inlines {
                let (label, ctx) = match inline {
                    Inline::Text { text, ctx, .. } => (text.clone(), ctx),
                    Inline::Ruby { base, ctx, .. } => (base.clone(), ctx),
                    _ => continue,
                };
                let Some(href) = &ctx.link else { continue };
                let typed = ctx.has_epub_type(&chapter.elems, "noteref")
                    || chapter.elems.chain(ctx.elem).any(|e| {
                        e.attr("role")
                            .is_some_and(|r| r.split_whitespace().any(|x| x == "doc-noteref"))
                    });
                // Untyped Japanese books mark notes only by a
                // short marker label linking inside the book.
                let heuristic = href.contains('#') && looks_like_note_label(&label);
                if !typed && !heuristic {
                    continue;
                }
                let start = inline.char_offset();
                let end = start + inline.char_len();
                // Merge a label split across inlines of one link.
                if let Some(last) = refs.last_mut() {
                    if last.chapter_index == ci
                        && last.href == *href
                        && last.char_end == CharOffset::new(start)
                    {
                        last.char_end = CharOffset::new(end);
                        last.label.push_str(&label);
                        continue;
                    }
                }
                if refs.len() >= MAX_NOTES {
                    return refs;
                }
                let (target_chapter, target_offset) = resolve_target(book, parsed, href);
                refs.push(NoteReference {
                    chapter_index: ci,
                    char_start: CharOffset::new(start),
                    char_end: CharOffset::new(end),
                    label,
                    href: href.clone(),
                    target_chapter,
                    target_offset,
                    note: None,
                });
            }
        }
    }
    refs
}

fn resolve_target(
    book: &Book,
    parsed: &[ParsedChapter],
    href: &str,
) -> (Option<usize>, Option<CharOffset>) {
    let (path, fragment) = match href.split_once('#') {
        Some((p, f)) => (p, Some(f)),
        None => (href, None),
    };
    let Some(ci) = book.chapters.iter().position(|c| c.href == path) else {
        return (None, None);
    };
    let offset = match fragment {
        Some(frag) => parsed.get(ci).and_then(|p| p.anchors.get(frag).copied()),
        None => Some(0),
    };
    (Some(ci), offset.map(CharOffset::new))
}

/// All note references in the book with their note bodies
/// attached, in document order. A reference is an inline with
/// `epub:type="noteref"`; plain links to a note body are also
/// reported (books that omit the type on the reference).
pub fn note_references(book: &Book) -> Vec<NoteReference> {
    crate::book::guarded_default(|| {
        let parsed: Vec<ParsedChapter> = book
            .chapters
            .iter()
            .map(|c| parse_chapter_without_relations(&c.xhtml, &c.href))
            .collect();
        let notes = collect_footnotes(book, &parsed);
        let mut refs = raw_references(book, &parsed);
        // Plain links whose target is a note body.
        for (ci, chapter) in parsed.iter().enumerate() {
            for block in &chapter.blocks {
                for inline in &block.inlines {
                    let (label, ctx) = match inline {
                        Inline::Text { text, ctx, .. } => (text.clone(), ctx),
                        Inline::Ruby { base, ctx, .. } => (base.clone(), ctx),
                        _ => continue,
                    };
                    let Some(href) = &ctx.link else { continue };
                    if ctx.has_epub_type(&chapter.elems, "noteref") {
                        continue;
                    }
                    let start = inline.char_offset();
                    if refs
                        .iter()
                        .any(|r| r.chapter_index == ci && r.char_start == CharOffset::new(start))
                    {
                        continue;
                    }
                    let (target_chapter, target_offset) = resolve_target(book, &parsed, href);
                    let (Some(tc), Some(to)) = (target_chapter, target_offset) else {
                        continue;
                    };
                    let hits_note = notes
                        .iter()
                        .any(|n| n.chapter_index == tc && to >= n.char_start && to <= n.char_end);
                    if !hits_note || refs.len() >= MAX_NOTES {
                        continue;
                    }
                    refs.push(NoteReference {
                        chapter_index: ci,
                        char_start: CharOffset::new(start),
                        char_end: CharOffset::new(start + inline.char_len()),
                        label,
                        href: href.clone(),
                        target_chapter,
                        target_offset,
                        note: None,
                    });
                }
            }
        }
        refs.sort_by_key(|r| (r.chapter_index, r.char_start));
        for reference in &mut refs {
            if let (Some(tc), Some(to)) = (reference.target_chapter, reference.target_offset) {
                reference.note = notes
                    .iter()
                    .find(|n| n.chapter_index == tc && to >= n.char_start && to <= n.char_end)
                    .cloned();
            }
        }
        refs
    })
}

/// The note body a link points at, for popup display when the
/// host activates a [`crate::LinkArea`]. `href` is the resolved
/// target as carried on the link rectangle.
pub fn footnote_for_href(book: &Book, href: &str) -> Option<Footnote> {
    crate::book::guarded_default(|| {
        let parsed: Vec<ParsedChapter> = book
            .chapters
            .iter()
            .map(|c| parse_chapter_without_relations(&c.xhtml, &c.href))
            .collect();
        let (target_chapter, target_offset) = resolve_target(book, &parsed, href);
        let (tc, to) = (target_chapter?, target_offset?);
        collect_footnotes(book, &parsed)
            .into_iter()
            .find(|n| n.chapter_index == tc && to >= n.char_start && to <= n.char_end)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::Chapter;

    fn book(chapters: Vec<&str>) -> Book {
        Book {
            chapters: chapters
                .into_iter()
                .enumerate()
                .map(|(i, xhtml)| Chapter {
                    href: format!("OEBPS/chap{}.xhtml", i + 1),
                    xhtml: xhtml.to_string(),
                    linear: true,
                    spine_index: i,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn typed_aside_footnote_pairs_with_noteref() {
        let book = book(vec![
            r##"<html xmlns:epub="http://www.idpf.org/2007/ops"><body>
            <p>競りが始まった<a epub:type="noteref" href="#fn1">※1</a>。本文は続く。</p>
            <aside epub:type="footnote" id="fn1"><p>※1　競りの声は独特の節回しだ。</p></aside>
            </body></html>"##,
        ]);
        let refs = note_references(&book);
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].label, "※1");
        let note = refs[0].note.as_ref().expect("note attached");
        assert_eq!(note.kind, NoteKind::Footnote);
        assert_eq!(note.id.as_deref(), Some("fn1"));
        assert_eq!(note.text, "※1　競りの声は独特の節回しだ。");
        assert_eq!(footnotes(&book).len(), 1);
        let by_href = footnote_for_href(&book, "OEBPS/chap1.xhtml#fn1").expect("popup");
        assert_eq!(by_href.text, note.text);
    }

    #[test]
    fn untyped_target_block_becomes_note() {
        // Sample-book shape: noteref link, plain p.footnote target.
        let book = book(vec![
            r##"<html xmlns:epub="http://www.idpf.org/2007/ops"><body>
            <p>声が飛び交っている<a epub:type="noteref" href="#fn1">※1</a>。</p>
            <p class="footnote" id="fn1">※1　競りの声は独特だ。</p>
            <p>次の段落。</p>
            </body></html>"##,
        ]);
        let refs = note_references(&book);
        assert_eq!(refs.len(), 1);
        let note = refs[0].note.as_ref().expect("note attached");
        assert_eq!(note.text, "※1　競りの声は独特だ。");
        assert_eq!(note.id.as_deref(), Some("fn1"));
    }

    #[test]
    fn untyped_marker_link_is_a_note_reference() {
        // No epub:type anywhere: a short marker label linking to
        // a fragment is the only signal (common in Japanese books).
        let book = book(vec![
            r##"<html><body>
            <p>声が飛び交っている<a href="#fn1">*1</a>。通常の<a href="#sec1">章へのリンク</a>。</p>
            <p id="fn1">*1　競りの声は独特だ。</p>
            <h2 id="sec1">節</h2>
            </body></html>"##,
        ]);
        let refs = note_references(&book);
        assert_eq!(refs.len(), 1, "{refs:?}");
        assert_eq!(refs[0].label, "*1");
        let note = refs[0].note.as_ref().expect("note attached");
        assert!(note.text.contains("競りの声は独特だ"), "{}", note.text);
    }

    #[test]
    fn endnote_in_other_chapter_and_plain_link() {
        let book = book(vec![
            r##"<html xmlns:epub="http://www.idpf.org/2007/ops"><body>
            <p>本文<a epub:type="noteref" href="chap2.xhtml#en1">1</a>と<a href="chap2.xhtml#en1">注へ</a>。</p>
            </body></html>"##,
            r##"<html xmlns:epub="http://www.idpf.org/2007/ops"><body>
            <section epub:type="endnotes"><aside epub:type="endnote" id="en1"><p>1　巻末注の本文。</p><p>二段落目。</p></aside></section>
            </body></html>"##,
        ]);
        let refs = note_references(&book);
        assert_eq!(refs.len(), 2, "noteref plus plain link: {refs:?}");
        for reference in &refs {
            let note = reference.note.as_ref().expect("note attached");
            assert_eq!(note.kind, NoteKind::Endnote);
            assert_eq!(note.chapter_index, 1);
            assert!(note.text.contains("巻末注の本文。"));
            assert!(note.text.contains("二段落目。"));
        }
    }

    #[test]
    fn no_notes_no_references() {
        let book = book(vec!["<html><body><p>注のない本文。</p></body></html>"]);
        assert!(footnotes(&book).is_empty());
        assert!(note_references(&book).is_empty());
        assert!(footnote_for_href(&book, "OEBPS/chap1.xhtml#x").is_none());
    }
}
