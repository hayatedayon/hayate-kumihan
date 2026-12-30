//! Footnote popup support: pair `epub:type="noteref"` references
//! with their footnote bodies so a host can show the note in a
//! popup instead of jumping to it.
//!
//! A note body is recognised by `epub:type` (`footnote`,
//! `endnote`, `rearnote`) on the element holding it, or — for
//! books that mark only the reference — by being the target of a
//! `noteref` link. Char offsets index into the chapter plain
//! text, like everywhere else in this crate.

use crate::anchor_table::{Anchors, Notes};
use crate::book::{is_retryable_read, Book};
use crate::contents::chapter_indexes;
#[cfg(test)]
use crate::contents::count_work;
use crate::control::stop_if_cancelled;
use crate::html::{
    is_blank_line_block, is_rule_mark, Block, ElemId, ElemTable, Inline, InlineContext,
    ParsedChapter, Piece,
};
use crate::location::{BookPosition, ChapterRange, CharOffset, TextRange};
use crate::search::UnreadChapter;
use crate::{CancelToken, ErrorKind};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

/// What kind of note a body is, from its `epub:type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize),
    serde(rename_all = "kebab-case")
)]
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
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Footnote {
    /// What kind of note it is.
    pub kind: NoteKind,
    /// Element `id` of the note, when declared.
    pub id: Option<String>,
    /// The characters of the note, in the chapter's plain text.
    pub range: ChapterRange,
    /// Note text (plain text slice, trimmed). Capped at
    /// 100,000 characters; `truncated` says whether the cap
    /// cut it. Empty for a note that holds only images, SVG or
    /// math.
    pub text: String,
    /// Whether the text was cut at the cap.
    pub truncated: bool,
}

/// One in-text note reference (`epub:type="noteref"`, or a link
/// whose target is a note body).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct NoteReference {
    /// The characters of the reference's label.
    pub range: ChapterRange,
    /// Where the reference leads: the start of the chapter when the fragment
    /// is not found. `None` when `href` names no chapter of the book.
    pub target: Option<BookPosition>,
    /// Reference label as written (e.g. `※1`, `1`).
    pub label: String,
    /// Resolved link target (`archive/path.xhtml#fragment`).
    #[cfg_attr(
        feature = "serde",
        serde(serialize_with = "crate::serde_shapes::arc_str")
    )]
    pub href: Arc<str>,
    /// The note body this reference points at, when found.
    pub note: Option<Footnote>,
}

/// A crafted book must not mint unbounded notes/references.
const MAX_NOTES: usize = 10_000;
/// Popup text ceiling; real footnotes are far shorter.
const MAX_NOTE_TEXT_CHARS: usize = 100_000;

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

/// 1 つの注にまとめる中身の見分け。`outermost` は経路でいちばん外の注の要素で、隣り合う
/// 別の要素の注は、種類と id が同じでも分かれる。注の中に注がある所では、外が同じなので
/// 種類と id だけで分かれる。
#[derive(PartialEq)]
struct NoteKey {
    outermost: ElemId,
    kind: NoteKind,
    id: Option<String>,
}

/// 経路の上のいちばん内の注の要素の種類と id に、いちばん外の注の要素を添える。
fn inline_note(elems: &crate::html::ElemTable, ctx: &InlineContext) -> Option<NoteKey> {
    let mut found: Option<NoteKey> = None;
    // 鎖を末尾（自分）から根へ向かってたどる。
    let mut row = Some(ctx.elem);
    while let Some(current) = row {
        let elem = elems.get(current);
        let kind = elem
            .epub_type()
            .and_then(note_kind_of)
            .or_else(|| elem.attr("role").and_then(note_kind_of));
        if let Some(kind) = kind {
            match &mut found {
                Some(key) => key.outermost = current,
                None => {
                    found = Some(NoteKey {
                        outermost: current,
                        kind,
                        id: elem.id.as_ref().map(|id| id.as_str().to_string()),
                    });
                }
            }
        }
        row = elems.parent(current);
    }
    found
}

/// A position as the pair that the lookups are ordered by.
fn spot(position: BookPosition) -> (usize, usize) {
    (position.chapter_index, position.char_offset.get())
}

/// A reference as it is read. A fragment that no chapter has leaves
/// `target_offset` empty, so that no note is read from the chapter's start.
struct RawReference {
    range: ChapterRange,
    label: String,
    href: Arc<str>,
    target_chapter: Option<usize>,
    target_offset: Option<CharOffset>,
}

impl RawReference {
    fn into_reference(self, note: Option<Footnote>) -> NoteReference {
        NoteReference {
            range: self.range,
            target: self.target_chapter.map(|chapter| {
                BookPosition::new(chapter, self.target_offset.unwrap_or(CharOffset::new(0)))
            }),
            label: self.label,
            href: self.href,
            note,
        }
    }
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
        range: ChapterRange::new(
            chapter_index,
            TextRange::new(CharOffset::new(base + start), CharOffset::new(base + end)),
        ),
        text: plain[start..text_end].iter().collect(),
        truncated,
    }
}

/// 字を持たない段落（空きを作る空白だけの段落と、罫）。章の読みは、これを次の段落の始まりに
/// 置き、本文には何も出さない。インラインの字の数はあるので、注では長さ 0 の印として扱う。
fn is_mark_block(elems: &ElemTable, block: &Block) -> bool {
    is_blank_line_block(&block.inlines) || block.inlines.iter().all(|i| is_rule_mark(elems, i))
}

/// 字が無くても見えるもの。これだけの注は、字を空にして一覧に残す。
fn is_picture(inline: &Inline) -> bool {
    matches!(
        inline,
        Inline::Image { .. } | Inline::Svg { .. } | Inline::Math { .. }
    ) && !matches!(inline, Inline::Math { markup, .. } if crate::html::is_replaced_math(markup))
}

/// 型のある注と、見えるものを何も持たない注の要素の id。
struct TypedNotes {
    notes: Vec<Footnote>,
    textless: Vec<String>,
    /// 上限で入れなかった注がある。
    truncated: bool,
}

/// Note bodies declared with a note `epub:type` in one chapter:
/// each note element makes one note, however many blocks and
/// line breaks it holds. A note nested inside it splits it.
/// A part with neither visible text nor a picture makes no note.
fn typed_notes(chapter_index: usize, parsed: &ParsedChapter) -> TypedNotes {
    let plain: Vec<char> = parsed.plain_text.chars().collect();
    let mut found = TypedNotes {
        notes: Vec::new(),
        textless: Vec::new(),
        truncated: false,
    };
    // Open note: (key, start, end, picture).
    type Open = Option<(NoteKey, usize, usize, bool)>;
    let mut open: Open = None;
    let flush = |open: &mut Open, found: &mut TypedNotes| {
        if let Some((key, start, end, picture)) = open.take() {
            let note = make_footnote(key.kind, key.id, chapter_index, &plain, 0, start, end);
            if !note.text.is_empty() || picture {
                if found.notes.len() < MAX_NOTES {
                    found.notes.push(note);
                } else {
                    found.truncated = true;
                }
            } else if let Some(id) = note.id {
                found.textless.push(id);
            }
        }
    };
    for block in &parsed.blocks {
        // 空白だけの段落は範囲が空で、罫は字を持たないので、どちらも長さ 0 の印になる。
        for (inline, range) in block.inline_ranges() {
            let ctx = match inline {
                Inline::Text { ctx, .. }
                | Inline::Ruby { ctx, .. }
                | Inline::Image { ctx, .. }
                | Inline::Math { ctx, .. }
                | Inline::Svg { ctx, .. }
                | Inline::CellEnd { ctx, .. } => ctx,
                // 改行は要素を持たないので、注の区切りにしない。
                Inline::Break { .. } => continue,
            };
            let (start, end) = (range.start().get(), range.end().get());
            match (inline_note(&parsed.elems, ctx), &mut open) {
                (Some(key), Some((open_key, _, open_end, picture))) if key == *open_key => {
                    *open_end = (*open_end).max(end);
                    *picture |= is_picture(inline);
                }
                (Some(key), _) => {
                    flush(&mut open, &mut found);
                    open = Some((key, start, end, is_picture(inline)));
                }
                (None, _) => flush(&mut open, &mut found),
            }
        }
    }
    flush(&mut open, &mut found);
    found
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

    /// `from` から `to` まで（両端を含む）に重なる最初のもの。
    fn first_overlapping(&self, from: K, to: K) -> Option<usize> {
        let overlaps = |&(start, end): &(K, K)| start <= to && from <= end;
        if !self.sorted {
            return self.ranges.iter().position(overlaps);
        }
        let index = self.reach.partition_point(|&end| end < from);
        self.ranges
            .get(index)
            .filter(|range| overlaps(range))
            .map(|_| index)
    }

    /// `first_containing`。ただし、そこで終わる範囲と、そこから始まる範囲の境では後のほう。
    fn starting_or_containing(&self, at: K) -> Option<usize> {
        let first = self.first_containing(at)?;
        let (start, end) = self.ranges[first];
        if !self.sorted || end != at || start == at {
            return Some(first);
        }
        let next = self.ranges.partition_point(|&(start, _)| start < at);
        let starts_here = self.ranges.get(next).is_some_and(|range| range.0 == at);
        Some(if starts_here { next } else { first })
    }
}

/// どれかの注が覆っている位置。重なる範囲はまとめて持つ。
#[derive(Default)]
struct Covered(BTreeMap<Spot, Spot>);

impl Covered {
    fn add(&mut self, note: &Footnote) {
        let mut start = spot(note.range.start());
        let mut end = spot(note.range.end());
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

    /// `from` から `to` まで（両端を含む）のどこかを覆っているか。
    fn overlaps(&self, from: Spot, to: Spot) -> bool {
        self.0
            .range(..=to)
            .next_back()
            .is_some_and(|(_, &end)| from <= end)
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
    /// 引き直しに使った `ranges` の番号ごとの、そのブロックの中の空白の続き。終わりは
    /// 含まない。
    blanks: HashMap<usize, Vec<(u32, u32)>>,
}

/// 行き先の `#` より後ろ。`resolve_target` も同じ読み方をする。
fn fragment(href: &str) -> Option<&str> {
    href.split_once('#').map(|(_, fragment)| fragment)
}

/// 参照の行き先から注を引く順。引き方はここと [`blank_block`] の条件だけに置く。
///
/// 字を持つ注は次の 3 つの順で引く。字の無い注（画像・SVG・数式だけ）は長さが 0 で、同じ
/// 位置のほかの行き先と見分けられないので、id の一致か、そのあとで、行き先のブロックに
/// 見える字が無いときだけブロックの中の位置で引く（行き先の位置の注、無ければ最初の注）。
///
/// 1. 参照の断片と同じ id の注（`by_id`）。位置だけでは、隣り合う注や入れ子の注を
///    取り違える。
/// 2. 行き先の位置にある注。
/// 3. 行き先を空白の中の位置として、見える字に寄せた位置（`shown`）にある注。行き先の id を
///    注が持たない形（`<p id=n>　<span epub:type="footnote">`、注の後ろの空の `<span id=n>`、
///    空白で始まる段落の 2 つ目の id）に要る。
fn in_order<T>(
    by_id: Option<T>,
    offset: usize,
    mut at: impl FnMut(usize) -> Option<T>,
    shown: impl FnOnce() -> usize,
) -> Option<T> {
    by_id.or_else(|| at(offset)).or_else(|| {
        let shown = shown();
        (shown != offset).then(|| at(shown)).flatten()
    })
}

/// 行き先のある章の分だけ作る表。
type Tables = HashMap<usize, ChapterBlocks>;

/// 行き先が空白の中にあるとき、注を引き直す位置。行き先のブロックの中で、後ろに見える
/// 字があればその最初の位置、無ければ最後の見える字の次。注の範囲は前後の空白を削った
/// ものなので、行き先のままでは当たらないことがある。
fn shown_offset(
    tables: &mut Tables,
    content: Option<&ParsedChapter>,
    chapter: usize,
    offset: usize,
) -> usize {
    let Some(content) = content else {
        return offset;
    };
    tables
        .entry(chapter)
        .or_insert_with(|| ChapterBlocks::new(content))
        .shown(&content.plain_text, offset)
}

/// 行き先のブロックに見える字が無いときの、ブロックの範囲。字の無い注は、このときだけ
/// 位置で引ける。
fn blank_block(
    tables: &mut Tables,
    content: Option<&ParsedChapter>,
    chapter: usize,
    offset: usize,
) -> Option<(Spot, Spot)> {
    let content = content?;
    tables
        .entry(chapter)
        .or_insert_with(|| ChapterBlocks::new(content))
        .blank_block_at(&content.plain_text, offset)
        .map(|(start, end)| ((chapter, start), (chapter, end)))
}

/// 注の一覧から、参照の行き先の注を引く。
struct NoteLookup<'a> {
    /// 字を持つ注の範囲と、その番号から一覧の番号。
    ranges: Ranges<Spot>,
    listed: Vec<usize>,
    /// 字の無い注の範囲と、その番号から一覧の番号。
    pictures: Ranges<Spot>,
    pictured: Vec<usize>,
    ids: HashMap<(usize, &'a str), usize>,
    textless: &'a HashSet<(usize, String)>,
    /// 注のある章。無い章は、位置で引かない（表も作らない）。
    chapters: HashSet<usize>,
    tables: Tables,
}

impl<'a> NoteLookup<'a> {
    fn new(notes: &'a [Footnote], textless: &'a HashSet<(usize, String)>) -> Self {
        let mut ids = HashMap::new();
        for (index, note) in notes.iter().enumerate() {
            if let Some(id) = &note.id {
                ids.entry((note.range.chapter_index(), id.as_str()))
                    .or_insert(index);
            }
        }
        let (pictured, listed): (Vec<usize>, Vec<usize>) =
            (0..notes.len()).partition(|&i| notes[i].text.is_empty());
        let ranges = |indexes: &[usize]| {
            Ranges::new(indexes.iter().map(|&i| {
                let n = &notes[i];
                (spot(n.range.start()), spot(n.range.end()))
            }))
        };
        NoteLookup {
            ranges: ranges(&listed),
            pictures: ranges(&pictured),
            listed,
            pictured,
            ids,
            textless,
            chapters: notes.iter().map(|n| n.range.chapter_index()).collect(),
            tables: Tables::new(),
        }
    }

    /// 行き先の章を読まずに決まる答え。`None` は、[`NoteLookup::find`] に章を渡して引く。
    fn settled(&self, chapter: usize, href: &str) -> Option<Option<usize>> {
        let id = fragment(href);
        if let Some(found) = id.and_then(|id| self.ids.get(&(chapter, id))) {
            return Some(Some(*found));
        }
        let textless = id.is_some_and(|id| self.textless.contains(&(chapter, id.into())));
        (textless || !self.chapters.contains(&chapter)).then_some(None)
    }

    /// 一覧の中の番号。`parsed` は章 `chapter` の中身。
    fn find(
        &mut self,
        parsed: &ParsedChapter,
        chapter: usize,
        offset: usize,
        href: &str,
    ) -> Option<usize> {
        let id = fragment(href);
        let by_id = id.and_then(|id| self.ids.get(&(chapter, id)).copied());
        // 字の無い注の要素を指す参照は、近くの別の注にしない。
        if by_id.is_none() && id.is_some_and(|id| self.textless.contains(&(chapter, id.into()))) {
            return None;
        }
        if !self.chapters.contains(&chapter) {
            return None;
        }
        let (ranges, listed) = (&self.ranges, &self.listed);
        let tables = &mut self.tables;
        let found = in_order(
            by_id,
            offset,
            |at| {
                ranges
                    .starting_or_containing((chapter, at))
                    .map(|i| listed[i])
            },
            || shown_offset(tables, Some(parsed), chapter, offset),
        );
        found.or_else(|| {
            // 章に字の無い注が無ければ、表は作らない。
            self.pictures
                .first_overlapping((chapter, 0), (chapter, usize::MAX))?;
            let (from, to) = blank_block(&mut self.tables, Some(parsed), chapter, offset)?;
            self.pictures
                .starting_or_containing((chapter, offset))
                .or_else(|| self.pictures.first_overlapping(from, to))
                .map(|i| self.pictured[i])
        })
    }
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
            // 字を持たない段落は、次の段落と同じ位置にあるので、表に入れない。
            if is_mark_block(&parsed.elems, block) {
                return None;
            }
            let start = block.inlines.first()?.char_offset();
            let end = block
                .inline_ranges()
                .map(|(_, range)| range.end().get())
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
            blanks: HashMap::new(),
        }
    }

    /// [`shown_offset`] を参照。章の末尾の行き先は空白の直後になるので、直後も空白の中と
    /// 同じに扱う。
    fn shown(&mut self, plain: &str, offset: usize) -> usize {
        let at = narrow(offset);
        let Some(index) = self.ranges.first_containing(at) else {
            return offset;
        };
        let (start, end) = self.ranges.ranges[index];
        let runs = self.runs(plain, index);
        let next = runs.partition_point(|&(_, stop)| stop < at);
        let Some(&(from, to)) = runs.get(next).filter(|run| run.0 <= at) else {
            return offset;
        };
        let shown = if to < end {
            to
        } else if from > start {
            from
        } else {
            end
        };
        shown as usize
    }

    /// 行き先を含むブロックに見える字が無ければ、そのブロックの範囲。
    fn blank_block_at(&mut self, plain: &str, offset: usize) -> Option<(usize, usize)> {
        let index = self.ranges.first_containing(narrow(offset))?;
        let (start, end) = self.ranges.ranges[index];
        (start == end || self.runs(plain, index) == [(start, end)])
            .then_some((start as usize, end as usize))
    }

    /// `ranges` の番号のブロックの中の空白の続き。最初に引いたときに 1 度だけ調べる。
    fn runs(&mut self, plain: &str, index: usize) -> &[(u32, u32)] {
        if !self.blanks.contains_key(&index) {
            let (start, end) = self.ranges.ranges[index];
            let runs = self.blank_runs(plain, start as usize, end as usize);
            self.blanks.insert(index, runs);
        }
        &self.blanks[&index]
    }

    /// `start` 字目から `end` 字目の手前までの、空白の続き。
    fn blank_runs(&self, plain: &str, start: usize, end: usize) -> Vec<(u32, u32)> {
        let mut runs: Vec<(u32, u32)> = Vec::new();
        if start >= self.len {
            return runs;
        }
        let from = self.marks[start / MARK_EVERY];
        let chars = plain[from..]
            .chars()
            .skip(start % MARK_EVERY)
            .take(end.saturating_sub(start));
        for (at, c) in (start..).zip(chars) {
            #[cfg(test)]
            count_work(1);
            if !c.is_whitespace() {
                continue;
            }
            match runs.last_mut() {
                Some(run) if run.1 == narrow(at) => run.1 = narrow(at + 1),
                _ => runs.push((narrow(at), narrow(at + 1))),
            }
        }
        runs
    }

    /// `plain` の `start` 字目から `end` 字目の手前まで。本文の外は含めない。
    fn chars(&self, plain: &str, start: usize, end: usize) -> Vec<char> {
        if start >= self.len {
            return Vec::new();
        }
        let from = self.marks[start / MARK_EVERY];
        let chars: Vec<char> = plain[from..]
            .chars()
            .skip(start % MARK_EVERY)
            .take(end.saturating_sub(start))
            .collect();
        #[cfg(test)]
        count_work(chars.len());
        chars
    }
}

impl Book {
    /// The note bodies in the book, in document order. Includes
    /// notes in non-linear chapters (the usual home of endnotes)
    /// and `noteref` targets that carry no note `epub:type`.
    ///
    /// The list stops at 10,000 notes, or earlier when their `id`s are so long that
    /// it would take about 4 MiB; a book with more than 10,000 references to notes
    /// is cut the same way. [`FootnoteList::truncated`] says so.
    ///
    /// # Errors
    ///
    /// When a chapter cannot be read; [`Error::chapter_index`](crate::Error::chapter_index)
    /// says which.
    pub fn footnotes(&self) -> crate::Result<FootnoteList> {
        self.footnotes_inner(None)
    }

    /// [`Book::footnotes`] that stops when `cancel` is cancelled. It looks at the
    /// token before each chapter it reads, so the chapter being read is
    /// finished first, and a cancellation that comes during the last one may
    /// be too late.
    ///
    /// # Errors
    ///
    /// Those of [`Book::footnotes`], and
    /// [`ErrorKind::Cancelled`].
    pub fn footnotes_with(&self, cancel: &CancelToken) -> crate::Result<FootnoteList> {
        self.footnotes_inner(Some(cancel))
    }

    fn footnotes_inner(&self, cancel: Option<&CancelToken>) -> crate::Result<FootnoteList> {
        crate::book::guard(|| {
            stop_if_cancelled(cancel)?;
            if let Some(kept) = self.anchors.kept_notes() {
                let set = kept?;
                if let Some(unread) = set.unread.first() {
                    return Err(unread.error.clone());
                }
                let mut found = Vec::with_capacity(set.notes.len());
                for notes in set
                    .notes
                    .chunk_by(|a, b| a.range.chapter_index() == b.range.chapter_index())
                {
                    stop_if_cancelled(cancel)?;
                    let chapter = notes[0].range.chapter_index();
                    let parsed = crate::contents::read_chapter(self, chapter)?;
                    found.extend(with_text(notes, &parsed.plain_text));
                }
                return Ok(FootnoteList {
                    notes: found,
                    truncated: set.truncated,
                });
            }
            let Collected {
                notes,
                textless,
                truncated,
            } = collect_footnotes(
                self,
                &mut |index| crate::contents::read_chapter(self, index).map(Cow::Owned),
                true,
                cancel,
            )?;
            // 次の呼び出しとリンクを引くときに使う。
            self.anchors.notes(|| {
                Ok(Notes {
                    notes: without_text(&notes),
                    textless,
                    unread: Vec::new(),
                    truncated,
                })
            })?;
            Ok(FootnoteList { notes, truncated })
        })
    }
}

/// The notes of a book, as [`Book::footnotes`] lists them.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct FootnoteList {
    /// The note bodies in document order.
    pub notes: Vec<Footnote>,
    /// Whether the list may be missing notes because a limit was reached: see
    /// [`Book::footnotes`].
    pub truncated: bool,
}

/// The note references of a book, as [`Book::note_references`] lists them.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct NoteReferenceList {
    /// The references in document order.
    pub references: Vec<NoteReference>,
    /// Whether references may be missing, or references may lack their note,
    /// because a limit was reached: see [`Book::note_references`].
    pub truncated: bool,
}

/// What [`Book::prepare_links`] found while making ready.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct PreparedLinks {
    /// The chapters that could not be read, in reading order. They count as
    /// chapters without notes.
    pub unread: Vec<UnreadChapter>,
    /// Whether the list of notes is cut short, as in
    /// [`FootnoteList::truncated`]. A link to a note left out of the list jumps
    /// to it.
    pub truncated: bool,
}

/// 注の一覧に使ってよいバイト数（見積もり）。覚える一覧は字を持たないので、項目の決まった分と
/// `id` の分を数える。
const NOTE_LIST_BYTES: usize = 4 << 20;

/// 一覧の大きさの見積もり。
#[derive(Default)]
struct Listed {
    notes: usize,
    bytes: usize,
}

impl Listed {
    fn note(&mut self, note: &Footnote) {
        self.notes += 1;
        // `id` は、一覧と、引くときの表の 2 か所に入る。
        self.bytes += size_of::<Footnote>() + 2 * note.id.as_ref().map_or(0, String::len);
    }

    fn textless(&mut self, id: &str) {
        self.bytes += size_of::<(usize, String)>() + id.len();
    }

    fn full(&self) -> bool {
        self.notes >= MAX_NOTES || self.bytes >= NOTE_LIST_BYTES
    }
}

/// [`collect_footnotes`] の結果。
struct Collected {
    notes: Vec<Footnote>,
    /// 字の無い注の要素の (章, id)。
    textless: HashSet<(usize, String)>,
    /// 上限で一覧に入れなかった物がある。
    truncated: bool,
}

/// 参照を何件回るごとに取り消しを見るか。
const REFERENCES_PER_LOOK: usize = 1024;

/// 本の注の一覧を作る。章は `load` で 1 つずつ受け取り、使い終えたら手放す。一覧が上限で切れても、
/// 全部の章を 1 度は受け取る。型のある注と参照を全部の章から集めてから、まだ注の分からない参照がある行き先の章だけをもう 1 度受け取る。
/// `keep_text` が偽なら、一覧の字を持たない。`Err` は `load` の失敗と取り消し。
fn collect_footnotes<'p>(
    book: &Book,
    load: &mut dyn FnMut(usize) -> crate::Result<Cow<'p, ParsedChapter>>,
    keep_text: bool,
    cancel: Option<&CancelToken>,
) -> crate::Result<Collected> {
    let chapter_names = chapter_indexes(book);
    let mut notes: Vec<Footnote> = Vec::new();
    let mut textless: HashSet<(usize, String)> = HashSet::new();
    let mut listed = Listed::default();
    let mut truncated = false;
    let mut references: Vec<RawReference> = Vec::new();
    let mut references_cut = false;
    let mut full = false;
    for ci in 0..book.chapters.len() {
        stop_if_cancelled(cancel)?;
        let chapter = load(ci)?;
        // 一覧が上限に達した後の章も受け取る。読めない章と `id` の表は、`load` の側が残す。
        if full {
            continue;
        }
        let typed = typed_notes(ci, &chapter);
        truncated |= typed.truncated;
        for mut note in typed.notes {
            if listed.full() {
                full = true;
                break;
            }
            listed.note(&note);
            if !keep_text {
                note.text = String::new();
            }
            notes.push(note);
        }
        for id in typed.textless {
            if full || listed.full() {
                full = true;
                break;
            }
            listed.textless(&id);
            textless.insert((ci, id));
        }
        if !full && !references_cut {
            references_cut = references_in(&chapter_names, ci, &chapter, &mut references);
        }
    }
    truncated |= full;
    if truncated {
        return Ok(Collected {
            notes,
            textless,
            truncated,
        });
    }
    truncated = references_cut;
    // noteref targets without a note epub:type: the block holding
    // the anchor is the note body.
    // 字の無い注の位置は、`pictures` に分けて持つ（[`in_order`] を参照）。字の無い注は、
    // 範囲が空の注。
    let mut covered = Covered::default();
    let mut pictures = Covered::default();
    let mut chapters: HashSet<usize> = HashSet::new();
    for note in &notes {
        if note.range.range().is_empty() {
            pictures.add(note);
        } else {
            covered.add(note);
        }
        chapters.insert(note.range.chapter_index());
    }
    // 注のある id。これを指す参照には、型の無い注を作らない。字の無い型のある注の id も
    // 含めて、次の段落を写さない。
    let mut ids: HashSet<(usize, String)> = textless.clone();
    ids.extend(
        notes
            .iter()
            .filter_map(|n| Some((n.range.chapter_index(), n.id.clone()?))),
    );
    // 行き先の章ごとに、参照の順のまま分ける。注の有る無しは行き先の章の中だけで決まる。
    let mut targeted: BTreeMap<usize, Vec<&RawReference>> = BTreeMap::new();
    for reference in &references {
        if let Some(target) = reference.target_chapter {
            let known =
                fragment(&reference.href).is_some_and(|id| ids.contains(&(target, id.into())));
            if !known {
                targeted.entry(target).or_default().push(reference);
            }
        }
    }
    let mut looked = 0usize;
    'targets: for (target_chapter, group) in targeted {
        stop_if_cancelled(cancel)?;
        let chapter = load(target_chapter)?;
        let chapter: &ParsedChapter = &chapter;
        let mut tables = Tables::new();
        for reference in group {
            looked += 1;
            if looked.is_multiple_of(REFERENCES_PER_LOOK) {
                stop_if_cancelled(cancel)?;
            }
            let Some(offset) = target_offset(chapter, &reference.href) else {
                continue;
            };
            let by_id = fragment(&reference.href)
                .is_some_and(|id| ids.contains(&(target_chapter, id.into())))
                .then_some(());
            let known = if chapters.contains(&target_chapter) {
                in_order(
                    by_id,
                    offset,
                    |at| covered.contains((target_chapter, at)).then_some(()),
                    || shown_offset(&mut tables, Some(chapter), target_chapter, offset),
                )
            } else {
                by_id
            };
            if known.is_some()
                || (pictures.overlaps((target_chapter, 0), (target_chapter, usize::MAX))
                    && blank_block(&mut tables, Some(chapter), target_chapter, offset)
                        .is_some_and(|(from, to)| pictures.overlaps(from, to)))
            {
                continue;
            }
            let table = tables
                .entry(target_chapter)
                .or_insert_with(|| ChapterBlocks::new(chapter));
            let Some((mut note, picture)) =
                block_note(target_chapter, chapter, table, offset, reference)
            else {
                continue;
            };
            // 見えるものの無い注は一覧に入れないが、同じブロックを読み直さないように覚える。
            if picture && note.text.is_empty() {
                pictures.add(&note);
            } else {
                covered.add(&note);
            }
            chapters.insert(target_chapter);
            if !note.text.is_empty() || picture {
                if listed.full() {
                    truncated = true;
                    break 'targets;
                }
                if let Some(id) = &note.id {
                    ids.insert((target_chapter, id.clone()));
                }
                listed.note(&note);
                if !keep_text {
                    note.text = String::new();
                }
                notes.push(note);
            }
        }
    }
    notes.sort_by_key(|n| (n.range.chapter_index(), n.range.range().start()));
    Ok(Collected {
        notes,
        textless,
        truncated,
    })
}

/// Note body from the block containing `offset` (the anchor of a
/// `noteref` target with no note `epub:type`), and whether the
/// block holds a picture.
fn block_note(
    chapter_index: usize,
    parsed: &ParsedChapter,
    table: &ChapterBlocks,
    offset: usize,
    reference: &RawReference,
) -> Option<(Footnote, bool)> {
    let index = table.ranges.first_containing(narrow(offset))?;
    let (start, end) = table.ranges.ranges[index];
    let (start, end) = (start as usize, end as usize);
    let block = &parsed.blocks[table.blocks[index] as usize];
    let id = fragment(&reference.href).map(str::to_string);
    // An <aside> ancestor names the kind; anything else is
    // still a note body by virtue of being referenced.
    let kind = if parsed.elems.chain(block.elem).any(|e| e.tag == "aside") {
        NoteKind::Aside
    } else {
        NoteKind::Footnote
    };
    let base = start.min(table.len);
    let note = make_footnote(
        kind,
        id,
        chapter_index,
        &table.chars(&parsed.plain_text, base, end),
        base,
        base,
        end,
    );
    Some((note, block.inlines.iter().any(is_picture)))
}

/// 章 `ci` の参照を `refs` に足す。行き先の章は入れるが、位置は入れない。上限で止まれば真。
fn references_in(
    chapters: &HashMap<&str, usize>,
    ci: usize,
    chapter: &ParsedChapter,
    refs: &mut Vec<RawReference>,
) -> bool {
    for block in &chapter.blocks {
        let before_block = refs.len();
        for piece in label_pieces(block) {
            let (label, range) = (piece.text.to_owned(), piece.range);
            let Some(ctx) = piece.ctx else { continue };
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
            // Merge a label split across inlines of one link.
            let in_block = refs.len() > before_block;
            if let Some(last) = refs.last_mut() {
                // 前の段落の空の範囲は、同じ位置から始まる次の参照とまとめない。
                if last.range.chapter_index() == ci
                    && *last.href == **href
                    && last.range.range().end() == range.start()
                    && (in_block || !last.range.is_empty())
                {
                    let joined = TextRange::new(last.range.range().start(), range.end());
                    last.range = ChapterRange::new(ci, joined);
                    last.label.push_str(&label);
                    continue;
                }
            }
            if refs.len() >= MAX_NOTES {
                return true;
            }
            refs.push(RawReference {
                range: ChapterRange::new(ci, range),
                label,
                href: Arc::clone(href),
                target_chapter: target_chapter(chapters, href),
                target_offset: None,
            });
        }
    }
    false
}

/// `href` が名指す章。
fn target_chapter(chapters: &HashMap<&str, usize>, href: &str) -> Option<usize> {
    let path = href.split_once('#').map_or(href, |(path, _)| path);
    chapters.get(path).copied()
}

/// 行き先の章 `chapter` の中の、`href` の位置。
fn target_offset(chapter: &ParsedChapter, href: &str) -> Option<usize> {
    #[cfg(test)]
    count_work(1);
    match fragment(href) {
        Some(frag) => chapter.anchors.get(frag).copied(),
        None => Some(0),
    }
}

/// 参照の字になりうる行内の、要素ごとの続き。式は、字にした形を本文の字と同じに読む。
fn label_pieces(block: &Block) -> impl Iterator<Item = Piece<'_>> {
    block
        .inline_ranges()
        .filter(|(inline, _)| {
            matches!(
                inline,
                Inline::Text { .. } | Inline::Ruby { .. } | Inline::Math { .. }
            )
        })
        .flat_map(|(inline, range)| inline.pieces(range))
}

/// `id` の表が `anchors` の章の中の、`href` の位置。
fn offset_in(anchors: &HashMap<String, usize>, href: &str) -> Option<usize> {
    #[cfg(test)]
    count_work(1);
    match fragment(href) {
        Some(frag) => anchors.get(frag).copied(),
        None => Some(0),
    }
}

/// 章 `ci` の、本の中の章へのリンクで `noteref` でない物を `links` に足す。注の本文を指すかは、
/// 注の一覧ができてから分かる。
fn plain_links_in(
    chapters: &HashMap<&str, usize>,
    ci: usize,
    chapter: &ParsedChapter,
    links: &mut Vec<RawReference>,
) {
    for block in &chapter.blocks {
        for piece in label_pieces(block) {
            let Some(ctx) = piece.ctx else { continue };
            let Some(href) = &ctx.link else { continue };
            if ctx.has_epub_type(&chapter.elems, "noteref") {
                continue;
            }
            let Some(target) = target_chapter(chapters, href) else {
                continue;
            };
            links.push(RawReference {
                range: ChapterRange::new(ci, piece.range),
                label: piece.text.to_owned(),
                href: Arc::clone(href),
                target_chapter: Some(target),
                target_offset: None,
            });
        }
    }
}

/// 参照の行き先の注を、行き先の章を 1 つずつ読んで引く。`refs` と同じ並びで、一覧の中の番号を返す。
/// 取り消しは、章を読む前ごとに見る。
fn notes_at(
    book: &Book,
    lookup: &mut NoteLookup<'_>,
    refs: &[&RawReference],
    cancel: Option<&CancelToken>,
) -> crate::Result<Vec<Option<usize>>> {
    let mut found = vec![None; refs.len()];
    let mut order: Vec<usize> = (0..refs.len()).collect();
    order.sort_by_key(|&i| refs[i].target_chapter);
    let mut held: Option<(usize, ParsedChapter)> = None;
    for i in order {
        let reference = refs[i];
        let (Some(chapter), Some(offset)) = (reference.target_chapter, reference.target_offset)
        else {
            continue;
        };
        found[i] = match lookup.settled(chapter, &reference.href) {
            Some(answer) => answer,
            None => {
                if held.as_ref().is_none_or(|(at, _)| *at != chapter) {
                    stop_if_cancelled(cancel)?;
                    held = None;
                }
                let (_, parsed) = match &mut held {
                    Some(held) => held,
                    empty => empty.insert((chapter, crate::contents::read_chapter(book, chapter)?)),
                };
                lookup.find(parsed, chapter, offset.get(), &reference.href)
            }
        };
    }
    Ok(found)
}

impl Book {
    /// All note references in the book with their note bodies
    /// attached, in document order. A reference is an inline with
    /// `epub:type="noteref"`; plain links to a note body are also
    /// reported (books that omit the type on the reference).
    ///
    /// The list stops at 10,000 references, and the notes are those of
    /// [`Book::footnotes`], which has its own limits. [`NoteReferenceList::truncated`]
    /// says so.
    ///
    /// # Errors
    ///
    /// When a chapter cannot be read; [`Error::chapter_index`](crate::Error::chapter_index)
    /// says which.
    pub fn note_references(&self) -> crate::Result<NoteReferenceList> {
        self.note_references_inner(None)
    }

    /// [`Book::note_references`] that stops when `cancel` is cancelled. It looks at the
    /// token before each chapter it reads, so the chapter being read is
    /// finished first, and a cancellation that comes during the last one may
    /// be too late.
    ///
    /// # Errors
    ///
    /// Those of [`Book::note_references`], and
    /// [`ErrorKind::Cancelled`].
    pub fn note_references_with(&self, cancel: &CancelToken) -> crate::Result<NoteReferenceList> {
        self.note_references_inner(Some(cancel))
    }

    fn note_references_inner(
        &self,
        cancel: Option<&CancelToken>,
    ) -> crate::Result<NoteReferenceList> {
        crate::book::guard(|| {
            let chapters = chapter_indexes(self);
            // 章の番号ごとの `id` の表。章を初めて受け取ったときに抜く。
            let mut anchors: Vec<Option<HashMap<String, usize>>> = vec![None; self.chapters.len()];
            let mut refs: Vec<RawReference> = Vec::new();
            let mut cut = false;
            let mut links: Vec<RawReference> = Vec::new();
            let mut load = |index: usize| {
                let mut chapter = crate::contents::read_chapter(self, index)?;
                if anchors[index].is_none() {
                    if !cut {
                        cut = references_in(&chapters, index, &chapter, &mut refs);
                    }
                    plain_links_in(&chapters, index, &chapter, &mut links);
                    anchors[index] = Some(std::mem::take(&mut chapter.anchors));
                }
                Ok(Cow::Owned(chapter))
            };
            let Collected {
                notes,
                textless,
                mut truncated,
            } = collect_footnotes(self, &mut load, true, cancel)?;
            truncated |= cut;
            for reference in refs.iter_mut().chain(&mut links) {
                reference.target_offset = reference
                    .target_chapter
                    .and_then(|chapter| anchors[chapter].as_ref())
                    .and_then(|anchors| offset_in(anchors, &reference.href))
                    .map(CharOffset::new);
            }
            drop(anchors);
            // 参照を置いた場所（章、始まり、範囲が空か）。数える字の無い参照（空白だけの段落、字の無い
            // ルビ）は、後ろの参照と始まりが同じになるので、空の範囲を分けて覚える。
            let place = |r: &RawReference| {
                (
                    r.range.chapter_index(),
                    r.range.range().start().get(),
                    r.range.is_empty(),
                )
            };
            let mut placed: HashSet<(usize, usize, bool)> = refs.iter().map(place).collect();
            let mut lookup = NoteLookup::new(&notes, &textless);
            let all: Vec<&RawReference> = refs.iter().chain(&links).collect();
            let mut found = notes_at(self, &mut lookup, &all, cancel)?;
            let hits = found.split_off(refs.len());
            // Plain links whose target is a note body.
            let mut listed: Vec<(RawReference, Option<usize>)> =
                refs.into_iter().zip(found).collect();
            for (link, hit) in links.into_iter().zip(hits) {
                #[cfg(test)]
                count_work(1);
                if hit.is_none() || placed.contains(&place(&link)) {
                    continue;
                }
                if listed.len() >= MAX_NOTES {
                    truncated = true;
                    continue;
                }
                placed.insert(place(&link));
                listed.push((link, hit));
            }
            listed.sort_by_key(|(r, _)| (r.range.chapter_index(), r.range.range().start()));
            let references = listed
                .into_iter()
                .map(|(reference, note)| reference.into_reference(note.map(|i| notes[i].clone())))
                .collect();
            Ok(NoteReferenceList {
                references,
                truncated,
            })
        })
    }
}

impl Book {
    /// The note body a link points at, for popup display when the
    /// host activates a [`crate::LinkArea`]. `href` is the resolved
    /// target as carried on the link rectangle. `None` when no note is there.
    ///
    /// The note is looked for among those [`Book::footnotes`] lists. In a book whose list
    /// is cut at its limit ([`FootnoteList::truncated`]), a note left out of it is
    /// not found: the answer is `None`, as for a link that leads to no note.
    ///
    /// # Errors
    ///
    /// When a chapter cannot be read; [`Error::chapter_index`](crate::Error::chapter_index)
    /// says which.
    pub fn footnote_for_href(&self, href: &str) -> crate::Result<Option<Footnote>> {
        crate::book::guard(|| {
            let path = href.split_once('#').map_or(href, |(path, _)| path);
            let Some(target) = chapter_indexes(self).get(path).copied() else {
                // 本の外を指すリンクでも、読めない章は知らせる。
                for index in 0..self.chapters.len() {
                    crate::contents::read_chapter(self, index)?;
                }
                return Ok(None);
            };
            let mut offset = None;
            let mut load = |index: usize| {
                let chapter = crate::contents::read_chapter(self, index)?;
                if index == target {
                    offset = offset_in(&chapter.anchors, href);
                }
                Ok(Cow::Owned(chapter))
            };
            let Collected {
                notes, textless, ..
            } = collect_footnotes(self, &mut load, true, None)?;
            let Some(offset) = offset else {
                return Ok(None);
            };
            let mut lookup = NoteLookup::new(&notes, &textless);
            let index = match lookup.settled(target, href) {
                Some(answer) => answer,
                None => {
                    let parsed = crate::contents::read_chapter(self, target)?;
                    lookup.find(&parsed, target, offset, href)
                }
            };
            Ok(index.and_then(|index| notes.get(index).cloned()))
        })
    }
}

/// 読んでいない章の場所を埋める、中身の無い章。
fn not_read() -> ParsedChapter {
    ParsedChapter {
        blocks: Vec::new(),
        elems: ElemTable::default(),
        plain_text: String::new(),
        anchors: HashMap::new(),
        semantics: Vec::new(),
        headings: Vec::new(),
        objects: Vec::new(),
        places: Vec::new(),
        has_ids: false,
        has_references: false,
    }
}

/// 全部の章を読んで、覚える注の一覧を作る。壊れた章は中身の無い章にして `unread` に残す。
/// 読んだ章の `id` の表も残す。
fn read_notes(book: &Book, cancel: Option<&CancelToken>) -> crate::Result<Notes> {
    let mut unread: Vec<UnreadChapter> = Vec::new();
    // 章の番号ごとの `id` の表。章を初めて受け取ったときに抜く。
    let mut anchors: Vec<Option<crate::Result<Anchors>>> =
        (0..book.chapters.len()).map(|_| None).collect();
    let mut load = |index: usize| {
        if matches!(anchors[index], Some(Err(_))) {
            return Ok(Cow::Owned(not_read()));
        }
        match crate::contents::read_chapter(book, index) {
            Ok(mut chapter) => {
                if anchors[index].is_none() {
                    anchors[index] = Some(Ok(Arc::new(std::mem::take(&mut chapter.anchors))));
                }
                Ok(Cow::Owned(chapter))
            }
            Err(error) if is_retryable_read(&error) || error.kind() == ErrorKind::Cancelled => {
                Err(error)
            }
            Err(error) => {
                // 2 度目の読みで失敗した章も、読めない章にそろえる。
                anchors[index] = Some(Err(error.clone()));
                unread.push(UnreadChapter::new(index, error));
                Ok(Cow::Owned(not_read()))
            }
        }
    };
    let mut collected = collect_footnotes(book, &mut load, false, cancel)?;
    stop_if_cancelled(cancel)?;
    // 2 度目の読みで読めなくなった章の注は、一覧から外す。`unread` の章は注の無い章。
    let read = |chapter: usize| !matches!(anchors[chapter], Some(Err(_)));
    collected
        .notes
        .retain(|note| read(note.range.chapter_index()));
    collected.textless.retain(|(chapter, _)| read(*chapter));
    unread.sort_by_key(|unread| unread.chapter_index);
    for (index, found) in anchors.into_iter().enumerate() {
        if let Some(found) = found {
            book.anchors.keep(index, found);
        }
    }
    Ok(Notes {
        notes: collected.notes,
        textless: collected.textless,
        unread,
        truncated: collected.truncated,
    })
}

/// 字を抜いた注の一覧。
fn without_text(notes: &[Footnote]) -> Vec<Footnote> {
    notes
        .iter()
        .map(|note| Footnote {
            kind: note.kind,
            id: note.id.clone(),
            range: note.range,
            text: String::new(),
            truncated: note.truncated,
        })
        .collect()
}

/// 章の平文 `plain` から、その章の注 `notes` の字を入れた物を作る。字は [`make_footnote`] と
/// 同じく、範囲の字を上限まで。
fn with_text(notes: &[Footnote], plain: &str) -> Vec<Footnote> {
    let ends = |note: &Footnote| {
        let range = note.range.range();
        let start = range.start().get();
        let end = range.end().get();
        (
            start,
            end.min(start.saturating_add(MAX_NOTE_TEXT_CHARS))
                .max(start),
        )
    };
    // 要る字の位置を前から順に並べ、本文を 1 度だけ走査してバイト位置に直す。
    let mut wanted: Vec<usize> = notes
        .iter()
        .flat_map(|note| {
            let (start, end) = ends(note);
            [start, end]
        })
        .collect();
    wanted.sort_unstable();
    wanted.dedup();
    let mut chars = plain.char_indices();
    let mut next = 0;
    let bytes: Vec<usize> = wanted
        .iter()
        .map(|&at| {
            let found = chars.nth(at - next).map_or(plain.len(), |(byte, _)| byte);
            next = at + 1;
            found
        })
        .collect();
    let byte = |at: usize| wanted.binary_search(&at).map_or(plain.len(), |i| bytes[i]);
    notes
        .iter()
        .map(|note| {
            let (start, end) = ends(note);
            let mut note = note.clone();
            note.text = plain[byte(start)..byte(end)].to_owned();
            note
        })
        .collect()
}

/// [`Book::prepare_links`]。
pub(crate) fn prepare_links(book: &Book, cancel: &CancelToken) -> crate::Result<PreparedLinks> {
    let set = book.anchors.notes(|| read_notes(book, Some(cancel)))?;
    Ok(PreparedLinks {
        unread: set.unread.clone(),
        truncated: set.truncated,
    })
}

/// [`Book::footnote_for_href`] と同じ答えを、本に覚えた注の一覧から出す。一覧は初めて呼ばれたときに
/// 全部の章を読んで作り、その後の呼び出しは行き先の章だけを読む。
///
/// 行き先の章だけでは決められない。型の無い注は、どの章のどのリンクが指すかで決まるため。
pub(crate) fn note_for_link(book: &Book, href: &str) -> crate::Result<Option<Footnote>> {
    crate::book::guard(|| {
        let path = href.split_once('#').map_or(href, |(path, _)| path);
        let Some(target) = book.anchors.chapter(book, path) else {
            return Ok(None);
        };
        let set = book.anchors.notes(|| read_notes(book, None))?;
        let parsed = crate::contents::read_chapter(book, target)?;
        let Some(offset) = offset_in(&parsed.anchors, href) else {
            return Ok(None);
        };
        let chapter = target;
        let from = set
            .notes
            .partition_point(|note| note.range.chapter_index() < chapter);
        let to = set
            .notes
            .partition_point(|note| note.range.chapter_index() <= chapter);
        let mut notes = with_text(&set.notes[from..to], &parsed.plain_text);
        let index = NoteLookup::new(&notes, &set.textless).find(&parsed, chapter, offset, href);
        Ok(index.map(|index| notes.swap_remove(index)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{BookParts, ChapterPart};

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
        BookParts {
            chapters: chapters
                .into_iter()
                .enumerate()
                .map(|(i, xhtml)| ChapterPart {
                    href: format!("OEBPS/chap{}.xhtml", i + 1),
                    xhtml: xhtml.to_string().into(),
                    linear: true,
                    spine_index: i,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
        .into_book()
    }

    #[test]
    fn typed_aside_footnote_pairs_with_noteref() {
        let book = book(vec![
            r##"<html xmlns:epub="http://www.idpf.org/2007/ops"><body>
            <p>競りが始まった<a epub:type="noteref" href="#fn1">※1</a>。本文は続く。</p>
            <aside epub:type="footnote" id="fn1"><p>※1　競りの声は独特の節回しだ。</p></aside>
            </body></html>"##,
        ]);
        let refs = book.note_references().unwrap().references;
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].label, "※1");
        let note = refs[0].note.as_ref().expect("note attached");
        assert_eq!(note.kind, NoteKind::Footnote);
        assert_eq!(note.id.as_deref(), Some("fn1"));
        assert_eq!(note.text, "※1　競りの声は独特の節回しだ。");
        assert_eq!(book.footnotes().unwrap().notes.len(), 1);
        let by_href = book
            .footnote_for_href("OEBPS/chap1.xhtml#fn1")
            .unwrap()
            .expect("popup");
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
        let refs = book.note_references().unwrap().references;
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
        let refs = book.note_references().unwrap().references;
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
        let refs = book.note_references().unwrap().references;
        assert_eq!(refs.len(), 2, "noteref plus plain link: {refs:?}");
        for reference in &refs {
            let note = reference.note.as_ref().expect("note attached");
            assert_eq!(note.kind, NoteKind::Endnote);
            assert_eq!(note.range.chapter_index(), 1);
            assert!(note.text.contains("巻末注の本文。"));
            assert!(note.text.contains("二段落目。"));
        }
    }

    #[test]
    fn no_notes_no_references() {
        let book = book(vec!["<html><body><p>注のない本文。</p></body></html>"]);
        assert!(book.footnotes().unwrap().notes.is_empty());
        assert!(book.note_references().unwrap().references.is_empty());
        assert!(book
            .footnote_for_href("OEBPS/chap1.xhtml#x")
            .unwrap()
            .is_none());
    }
    /// 空白だけの段落のリンクは、次の段落の頭の注の参照と始まりが同じでも残る。
    #[test]
    fn a_blank_link_before_a_note_reference_is_kept() {
        let book = book(vec![
            r##"<html xmlns:epub="http://www.idpf.org/2007/ops"><body>
<p>本文</p><p><a href="#n1">&#160;</a></p><p><a epub:type="noteref" href="#n1">2</a>の段落。</p>
<aside epub:type="footnote" id="n1"><p>注の本文。</p></aside>
</body></html>"##,
        ]);
        let refs = book.note_references().unwrap().references;
        let ranges: Vec<_> = refs
            .iter()
            .map(|r| (r.range.range().start().get(), r.range.range().end().get()))
            .collect();
        assert_eq!(ranges.len(), 2, "{refs:?}");
        assert_eq!(ranges[0].0, ranges[1].0, "{ranges:?}");
    }
}
