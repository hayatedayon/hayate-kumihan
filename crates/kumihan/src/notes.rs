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
use crate::contents::chapter_indexes;
#[cfg(test)]
use crate::contents::count_work;
use crate::html::{parse_chapter_without_relations, Inline, ParsedChapter};
use crate::location::CharOffset;
use std::collections::{BTreeMap, HashMap, HashSet};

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

/// `plain` is the part of the chapter plain text that starts at char
/// `base`; `char_start` (>= `base`) and `char_end` are offsets in the chapter.
fn make_footnote(
    kind: NoteKind,
    id: Option<String>,
    chapter_index: usize,
    plain: &[char],
    base: usize,
    char_start: usize,
    char_end: usize,
) -> Footnote {
    // Trim surrounding whitespace (including block separators).
    let mut start = (char_start - base).min(plain.len());
    let mut end = char_end.saturating_sub(base).min(plain.len()).max(start);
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
        char_start: CharOffset::new(base + start),
        char_end: CharOffset::new(base + end),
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
                notes.push(make_footnote(
                    kind,
                    id,
                    chapter_index,
                    &plain,
                    0,
                    start,
                    end,
                ));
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

/// 章の中の位置。(章の番号, 文字の位置)。
type Spot = (usize, usize);

/// 両端を含む範囲の並びから、位置を含む最初のものを引く。
struct Ranges<K> {
    ranges: Vec<(K, K)>,
    /// 先頭からその番号までの、終わりの最大。
    reach: Vec<K>,
    /// 始まりが減らない順に並んでいるか。
    sorted: bool,
}

impl<K: Copy + Ord + Default> Ranges<K> {
    fn new(ranges: impl Iterator<Item = (K, K)>) -> Self {
        let ranges: Vec<(K, K)> = ranges.collect();
        let mut furthest = K::default();
        let reach = ranges
            .iter()
            .map(|&(_, end)| {
                furthest = furthest.max(end);
                furthest
            })
            .collect();
        let sorted = ranges.windows(2).all(|w| w[0].0 <= w[1].0);
        Ranges {
            ranges,
            reach,
            sorted,
        }
    }

    fn first_containing(&self, at: K) -> Option<usize> {
        let holds = |&(start, end): &(K, K)| start <= at && at <= end;
        if !self.sorted {
            return self.ranges.iter().position(|range| {
                #[cfg(test)]
                count_work(1);
                holds(range)
            });
        }
        #[cfg(test)]
        count_work(1);
        // 終わりが位置に届く最初の範囲。これより後ろは始まりがこれ以上なので、
        // これが含まなければ、含むものは無い。
        let index = self.reach.partition_point(|&end| end < at);
        self.ranges
            .get(index)
            .filter(|range| holds(range))
            .map(|_| index)
    }
}

/// どれかの注が覆っている位置。重なる範囲はまとめて持つ。
#[derive(Default)]
struct Covered(BTreeMap<Spot, Spot>);

impl Covered {
    fn add(&mut self, note: &Footnote) {
        let mut start = (note.chapter_index, note.char_start.get());
        let mut end = (note.chapter_index, note.char_end.get());
        if let Some((&before, &before_end)) = self.0.range(..=start).next_back() {
            if before_end >= start {
                start = before;
                end = end.max(before_end);
            }
        }
        while let Some((&next, &next_end)) = self.0.range(start..).next() {
            if next > end {
                break;
            }
            end = end.max(next_end);
            self.0.remove(&next);
        }
        self.0.insert(start, end);
    }

    fn contains(&self, at: Spot) -> bool {
        #[cfg(test)]
        count_work(1);
        self.0
            .range(..=at)
            .next_back()
            .is_some_and(|(_, &end)| at <= end)
    }
}

/// [`ChapterBlocks::marks`] に 1 つ覚える間隔（字の数）。
const MARK_EVERY: usize = 256;

/// 章の中の位置と番号を 32 ビットにする。章の大きさの上限の中なら変わらない。
fn narrow(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

/// 型の無い行き先を注にするときに使う、章ごとの表。本文の写しは持たない。
struct ChapterBlocks {
    /// `plain_text` の `MARK_EVERY` 字ごとのバイトの位置。
    marks: Vec<usize>,
    /// `plain_text` の字の数。
    len: usize,
    /// 中身のあるブロックの、本文の中の範囲。全部の行き先の章の分を持つので、位置は
    /// `u32` に詰める。
    ranges: Ranges<u32>,
    /// `ranges` の番号から `ParsedChapter::blocks` の番号。
    blocks: Vec<u32>,
}

impl ChapterBlocks {
    fn new(parsed: &ParsedChapter) -> Self {
        let mut marks = Vec::new();
        let mut len = 0;
        for (byte, _) in parsed.plain_text.char_indices() {
            if len % MARK_EVERY == 0 {
                marks.push(byte);
            }
            len += 1;
        }
        #[cfg(test)]
        count_work(len + parsed.blocks.len());
        let mut blocks = Vec::new();
        let ranges = Ranges::new(parsed.blocks.iter().enumerate().filter_map(|(i, block)| {
            let start = block.inlines.first()?.char_offset();
            let end = block
                .inlines
                .iter()
                .map(|inline| inline.char_offset() + inline.char_len())
                .max()
                .unwrap_or(start);
            blocks.push(narrow(i));
            Some((narrow(start), narrow(end)))
        }));
        ChapterBlocks {
            marks,
            len,
            ranges,
            blocks,
        }
    }

    /// `plain` の `start` 字目から `end` 字目の手前まで。本文の外は含めない。
    fn chars(&self, plain: &str, start: usize, end: usize) -> Vec<char> {
        if start >= self.len {
            return Vec::new();
        }
        let from = self.marks[start / MARK_EVERY];
        plain[from..]
            .chars()
            .skip(start % MARK_EVERY)
            .take(end.saturating_sub(start))
            .collect()
    }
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
    let mut covered = Covered::default();
    for note in &notes {
        covered.add(note);
    }
    let mut tables: HashMap<usize, ChapterBlocks> = HashMap::new();
    for reference in raw_references(book, parsed) {
        if notes.len() >= MAX_NOTES {
            break;
        }
        let (Some(target_chapter), Some(target_offset)) =
            (reference.target_chapter, reference.target_offset)
        else {
            continue;
        };
        if covered.contains((target_chapter, target_offset.get())) {
            continue;
        }
        let Some(chapter) = parsed.get(target_chapter) else {
            continue;
        };
        let table = tables
            .entry(target_chapter)
            .or_insert_with(|| ChapterBlocks::new(chapter));
        if let Some(note) = block_note(
            target_chapter,
            chapter,
            table,
            target_offset.get(),
            &reference,
        ) {
            covered.add(&note);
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
    table: &ChapterBlocks,
    offset: usize,
    reference: &NoteReference,
) -> Option<Footnote> {
    let index = table.ranges.first_containing(narrow(offset))?;
    let (start, end) = table.ranges.ranges[index];
    let (start, end) = (start as usize, end as usize);
    let block = &parsed.blocks[table.blocks[index] as usize];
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
    let base = start.min(table.len);
    Some(make_footnote(
        kind,
        id,
        chapter_index,
        &table.chars(&parsed.plain_text, base, end),
        base,
        base,
        end,
    ))
}

/// References before note bodies are attached.
fn raw_references(book: &Book, parsed: &[ParsedChapter]) -> Vec<NoteReference> {
    let chapters = chapter_indexes(book);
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
                let (target_chapter, target_offset) = resolve_target(&chapters, parsed, href);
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
    chapters: &HashMap<&str, usize>,
    parsed: &[ParsedChapter],
    href: &str,
) -> (Option<usize>, Option<CharOffset>) {
    let (path, fragment) = match href.split_once('#') {
        Some((p, f)) => (p, Some(f)),
        None => (href, None),
    };
    #[cfg(test)]
    count_work(1);
    let Some(&ci) = chapters.get(path) else {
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
        let chapters = chapter_indexes(book);
        let note_ranges = Ranges::new(notes.iter().map(|n| {
            (
                (n.chapter_index, n.char_start.get()),
                (n.chapter_index, n.char_end.get()),
            )
        }));
        // 参照を置いた場所。
        let mut placed: HashSet<Spot> = refs
            .iter()
            .map(|r| (r.chapter_index, r.char_start.get()))
            .collect();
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
                    #[cfg(test)]
                    count_work(1);
                    if placed.contains(&(ci, start)) {
                        continue;
                    }
                    let (target_chapter, target_offset) = resolve_target(&chapters, &parsed, href);
                    let (Some(tc), Some(to)) = (target_chapter, target_offset) else {
                        continue;
                    };
                    let hits_note = note_ranges.first_containing((tc, to.get())).is_some();
                    if !hits_note || refs.len() >= MAX_NOTES {
                        continue;
                    }
                    placed.insert((ci, start));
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
                reference.note = note_ranges
                    .first_containing((tc, to.get()))
                    .map(|i| notes[i].clone());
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
        let chapters = chapter_indexes(book);
        let (target_chapter, target_offset) = resolve_target(&chapters, &parsed, href);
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

    /// 並びを順に見たときと同じ番号を返す。重なり、順の乱れ、章の境目も含める。
    #[test]
    fn ranges_find_the_same_first_entry_as_a_scan() {
        let mut seed = 1u64;
        let mut next = |n: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) % n
        };
        for round in 0..2000 {
            let mut ranges: Vec<(Spot, Spot)> = (0..next(12))
                .map(|_| {
                    let (chapter, start) = (next(3) as usize, next(20) as usize);
                    ((chapter, start), (chapter, start + next(8) as usize))
                })
                .collect();
            if round % 4 != 0 {
                ranges.sort_by_key(|r| r.0);
            }
            let index = Ranges::new(ranges.iter().copied());
            let mut covered = Covered::default();
            for &(start, end) in &ranges {
                covered.add(&make_footnote(
                    NoteKind::Footnote,
                    None,
                    start.0,
                    &['a'; 40],
                    0,
                    start.1,
                    end.1,
                ));
            }
            for chapter in 0..3 {
                for at in 0..30 {
                    let spot = (chapter, at);
                    let scan = ranges.iter().position(|r| r.0 <= spot && spot <= r.1);
                    assert_eq!(index.first_containing(spot), scan, "{ranges:?} {spot:?}");
                    assert_eq!(
                        covered.contains(spot),
                        scan.is_some(),
                        "{ranges:?} {spot:?}"
                    );
                }
            }
        }
    }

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
