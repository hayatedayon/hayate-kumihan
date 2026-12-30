//! 読み上げソフト向けの、章の入れ子の木。
//!
//! 節は文書の順の 1 本の配列に並べ、親の番号と子孫の終わりを持つ。字は写さず、章の平文を
//! 木が 1 つ持って、節の範囲で切り出す。

mod page;
pub use page::A11yLineRun;

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use super::{break_offsets, ruby_reading_of};
use crate::anchor_table::Anchors;
use crate::book::{is_retryable_read, Book};
use crate::css::own_lang_attr;
use crate::html::{
    clip_rowspan, decode_entities, parse_chapter_numbered, place_in_grid, resolve_link, rows_left,
    tag_qname, within_budget, Block, ElemId, ElemRef, Inline, Lexer, ParsedChapter,
};
use crate::layout::{
    chapter_for_a11y, A11yChapter, Collected, Generated, HiddenStyles, Piece, RunShared, Shown,
    Span,
};
use crate::location::{AnchoredPosition, BookPosition, ChapterRange, CharOffset, TextRange};
use crate::search::UnreadChapter;
use crate::speech::spoken_reading;
use crate::{Error, ErrorKind, LayoutSettings, Limit, Result, RubyHandling};

/// 作り終えた木が読む属性。
const KEPT_ATTRIBUTES: [&str; 2] = ["title", "role"];

/// 節の数の上限。超えた分は捨てて、`is_truncated()` を真にする。
const MAX_NODES: usize = 1_000_000;
/// 番号に入る要素の通し番号の上限。
const MAX_ELEMENT_NUMBER: u32 = (1 << 20) - 1;

#[cfg(test)]
thread_local! {
    /// テストは、小さい上限に替えて、上限を超えたあとの動きを小さい入力で確かめる。
    static TEST_MAX_ELEMENT_NUMBER: std::cell::Cell<Option<u32>> =
        const { std::cell::Cell::new(None) };
}

fn max_element_number() -> u32 {
    #[cfg(test)]
    if let Some(cap) = TEST_MAX_ELEMENT_NUMBER.with(|cap| cap.get()) {
        return cap;
    }
    MAX_ELEMENT_NUMBER
}
const NONE: u32 = u32::MAX;
/// `Node.rare` のこの印の付いた番号は、`rare` でなく `spans`（生成した字の節）を指す。
const SPAN: u32 = 1 << 31;
/// `Node.rare` のこの印だけの付いた番号は、`rare` を持たない節の、要素の行の番号。段落のように
/// 要素しか控えない節は多いので、`Rare` を作らない。
const BARE: u32 = 1 << 30;
const _: () = assert!(crate::html::ElemTable::MAX_ROWS < BARE as usize);

/// What to put in the tree of
/// [`BookSession::accessibility_tree`](crate::BookSession::accessibility_tree).
/// [`Default::default()`] leaves hidden content out.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct A11yOptions {
    hidden: bool,
    aria_hidden: bool,
}

impl A11yOptions {
    /// The default options.
    pub fn new() -> Self {
        Self::default()
    }

    /// Also put in the content that the layout does not show: `display: none`,
    /// `visibility: hidden` and `collapse`, `content-visibility: hidden`, the
    /// `hidden` attribute and contents replaced by `content`. Its nodes answer
    /// true to [`A11yNode::is_hidden`].
    #[must_use]
    pub fn with_hidden(mut self, value: bool) -> Self {
        self.hidden = value;
        self
    }

    /// Also put in the content under `aria-hidden="true"`. Its nodes answer
    /// true to [`A11yNode::is_hidden`].
    #[must_use]
    pub fn with_aria_hidden(mut self, value: bool) -> Self {
        self.aria_hidden = value;
        self
    }
}

/// What a node is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize),
    serde(rename_all = "kebab-case")
)]
pub enum A11yRole {
    /// The root of the chapter.
    Document,
    /// A section (`section`, `article`, `nav` and so on).
    Section,
    /// A heading.
    Heading,
    /// A paragraph.
    Paragraph,
    /// A block quotation.
    BlockQuote,
    /// Preformatted text.
    Preformatted,
    /// A list.
    List,
    /// An item of a list.
    ListItem,
    /// A description list (`dl`).
    DescriptionList,
    /// The term being described (`dt`).
    Term,
    /// A description (`dd`).
    Definition,
    /// A table.
    Table,
    /// A table row.
    Row,
    /// A table cell.
    Cell,
    /// A cell that heads a column.
    ColumnHeader,
    /// A cell that heads a row.
    RowHeader,
    /// The caption of a table (`caption`).
    Caption,
    /// A figure.
    Figure,
    /// The caption of a figure (`figcaption`).
    FigureCaption,
    /// An image. A picture that the `content` of `::before` or `::after` draws is one too, with
    /// no element (see [`generated_text`](A11yNode::generated_text)).
    Image,
    /// A formula.
    Math,
    /// A separator line.
    Separator,
    /// A note.
    Note,
    /// A page break of the printed book.
    PageBreak,
    /// A group that has a name or the like and is nothing else.
    Group,
    /// An audio element.
    Audio,
    /// A video element.
    Video,
    /// A run of text.
    Text,
    /// Text that the style sheets add and that is not part of the chapter text: the content of
    /// `::before` and `::after`, the quotation marks of CSS and the content that replaces an element
    /// (`content`). Its range is empty and the text is read with
    /// [`A11yNode::generated_text`]. Only trees made with the layout settings have it.
    GeneratedText,
    /// A link.
    Link,
    /// A reference to a note.
    NoteRef,
    /// Base text with a ruby reading. It has children when an element starts or ends inside the
    /// base text.
    Ruby,
    /// A line break (`br`).
    LineBreak,
}

/// The direction in which text runs. It is `TopToBottom` in a vertical chapter, and otherwise
/// follows the `dir` attribute and `bdo`.
///
/// [`A11yNode::direction`](crate::A11yNode::direction) says how the source
/// declares the text of a node;
/// [`A11yLineRun::direction`](crate::A11yLineRun::direction) says which way the
/// characters of a run are read on the page. The two can differ, as on a turned
/// page. To place text on a screen, use the one of the run. That of a run of one
/// character comes from the kind of the letter.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize),
    serde(rename_all = "kebab-case")
)]
pub enum A11yDirection {
    #[default]
    /// Left to right.
    LeftToRight,
    /// Right to left.
    RightToLeft,
    /// Top to bottom.
    TopToBottom,
    /// Bottom to top: a line of a page turned to the left.
    BottomToTop,
}

/// The unit in which characters are counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum A11yTextUnit {
    /// Unicode scalar values.
    Char,
    /// UTF-16 code units.
    Utf16,
    /// UTF-8 bytes.
    Utf8,
}

impl A11yTextUnit {
    fn index(self) -> usize {
        match self {
            A11yTextUnit::Char => 0,
            A11yTextUnit::Utf16 => 1,
            A11yTextUnit::Utf8 => 2,
        }
    }

    fn length(self, c: char) -> usize {
        match self {
            A11yTextUnit::Char => 1,
            A11yTextUnit::Utf16 => c.len_utf16(),
            A11yTextUnit::Utf8 => c.len_utf8(),
        }
    }
}

/// ルビの親の字の中の `br` の、本文の位置と要素。`from` はルビの本文の始まり。
fn ruby_breaks(inline: &Inline, from: u32) -> Vec<(u32, ElemId)> {
    let Inline::Ruby {
        base, plain, runs, ..
    } = inline
    else {
        return Vec::new();
    };
    break_offsets(base, plain, runs)
        .into_iter()
        .map(|(at, elem)| (from + at as u32, elem))
        .collect()
}

/// The text below a node to hand to a screen reader: the text of its text and ruby nodes, in order.
/// A ruby node with children is counted through them. The text of images, formulas and line breaks
/// is not in it.
#[derive(Debug)]
pub struct A11yText<'a> {
    tree: &'a A11yTree,
    /// 片ごとの（本文の始まり、終わり、ここまでの長さ 3 通り）。
    pieces: Vec<(u32, u32, [u32; 3])>,
    total: [u32; 3],
}

impl<'a> A11yText<'a> {
    /// `from` から `to` の手前までの節の字。子を持つルビの字は、子の字の節が数える。
    fn new(tree: &'a A11yTree, from: u32, to: u32) -> Self {
        let mut pieces = Vec::new();
        let mut total = [0u32; 3];
        for at in from..to {
            let node = &tree.nodes[at as usize];
            let counts = match node.role {
                A11yRole::Text => true,
                A11yRole::Ruby => node.end == at + 1,
                _ => false,
            };
            if !counts || node.start_char == node.end_char {
                continue;
            }
            pieces.push((node.start_char, node.end_char, total));
            let text = tree.text(node.start_char, node.end_char);
            total[0] += node.end_char - node.start_char;
            total[1] += text.encode_utf16().count() as u32;
            total[2] += text.len() as u32;
        }
        A11yText {
            tree,
            pieces,
            total,
        }
    }

    /// The pieces of the text, read without copying.
    pub fn pieces(&self) -> impl Iterator<Item = &'a str> + '_ {
        let tree = self.tree;
        self.pieces
            .iter()
            .map(move |&(start, end, _)| tree.text(start, end))
    }

    /// The length counted in `unit`.
    pub fn len(&self, unit: A11yTextUnit) -> usize {
        self.total[unit.index()] as usize
    }

    /// Whether there is no text.
    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    /// The position in the chapter text of the character at `offset`. An offset inside a character
    /// gives that character, and the offset at the end gives the position after the last one.
    pub fn position_at(&self, offset: usize, unit: A11yTextUnit) -> Option<BookPosition> {
        let k = unit.index();
        if offset > self.len(unit) {
            return None;
        }
        let at = self
            .pieces
            .partition_point(|p| p.2[k] as usize <= offset)
            .checked_sub(1)?;
        let (start, end, before) = self.pieces[at];
        let mut left = offset - before[k] as usize;
        let mut position = start;
        for c in self.tree.text(start, end).chars() {
            let width = unit.length(c);
            if left < width {
                break;
            }
            left -= width;
            position += 1;
        }
        Some(BookPosition::new(
            self.tree.chapter_index,
            CharOffset::new(position as usize),
        ))
    }

    /// The offset of the character at position `at` of the chapter text. `None` for a position that
    /// is not in this text.
    pub fn offset_of(&self, at: BookPosition, unit: A11yTextUnit) -> Option<usize> {
        if at.chapter_index != self.tree.chapter_index {
            return None;
        }
        let want = at.char_offset.get() as u32;
        let i = self.pieces.partition_point(|p| p.1 <= want);
        let &(start, end, before) = self.pieces.get(i)?;
        if want < start {
            return None;
        }
        let inside: usize = self
            .tree
            .text(start, end)
            .chars()
            .take((want - start) as usize)
            .map(|c| unit.length(c))
            .sum();
        Some(before[unit.index()] as usize + inside)
    }
}

impl std::fmt::Display for A11yText<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.pieces().try_for_each(|p| f.write_str(p))
    }
}

/// The meaning marks of a text node. They come from element names only, not from how CSS makes the
/// text look.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct A11yStyles(u16);

macro_rules! styles {
    ($($(#[$doc:meta])* $method:ident = $bit:literal, [$($tag:literal),+];)+) => {
        impl A11yStyles {
            fn of(tag: &str) -> Self {
                A11yStyles(match tag {
                    $($($tag)|+ => 1 << $bit,)+
                    _ => 0,
                })
            }

            $(
                $(#[$doc])*
                pub fn $method(self) -> bool {
                    self.0 & (1 << $bit) != 0
                }
            )+
        }
    };
}

styles! {
    /// Whether it is inside `em`.
    is_emphasis = 0, ["em"];
    /// Whether it is inside `strong`.
    is_strong = 1, ["strong"];
    /// Whether it is inside `mark`.
    is_marked = 2, ["mark"];
    /// Whether it is inside `del` or `s`.
    is_deleted = 3, ["del", "s"];
    /// Whether it is inside `ins`.
    is_inserted = 4, ["ins"];
    /// Whether it is inside `code`, `kbd`, `samp` or `var`.
    is_code = 5, ["code", "kbd", "samp", "var"];
    /// Whether it is inside `sub`.
    is_subscript = 6, ["sub"];
    /// Whether it is inside `sup`.
    is_superscript = 7, ["sup"];
    /// Whether it is inside `abbr`.
    is_abbreviation = 8, ["abbr"];
    /// Whether it is inside `i`.
    is_italic = 9, ["i"];
    /// Whether it is inside `b`.
    is_bold = 10, ["b"];
    /// Whether it is inside `u`.
    is_underlined = 11, ["u"];
    /// Whether it is inside `cite`.
    is_citation = 12, ["cite"];
    /// Whether it is inside `dfn`.
    is_definition = 13, ["dfn"];
    /// Whether it is inside `q`.
    is_quotation = 14, ["q"];
}

/// The number of a node. It stays the same while the same book is read by the same version of this
/// crate, and changing settings or CSS does not change it. It is not stable across versions, and
/// how it is made up is not part of the API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct A11yNodeId(u64);

impl A11yNodeId {
    /// The number as an integer. Use it only to compare or remember nodes.
    pub fn get(self) -> u64 {
        self.0
    }

    fn new(chapter: usize, kind: u64, key: u64) -> Self {
        A11yNodeId(((chapter as u64 & 0xff_ffff) << 40) | (kind << 36) | (key & 0xf_ffff_ffff))
    }

    fn kind(self) -> u64 {
        (self.0 >> 36) & 0xf
    }
}

const KIND_ROOT: u64 = 0;
const KIND_ELEMENT: u64 = 1;
const KIND_TEXT: u64 = 2;
const KIND_BREAK: u64 = 3;
const KIND_LEAF: u64 = 4;
const KIND_GENERATED: u64 = 5;

#[derive(Debug, Clone)]
struct Node {
    id: A11yNodeId,
    parent: u32,
    /// 子孫の次の番号。
    end: u32,
    prev_sibling: u32,
    start_char: u32,
    end_char: u32,
    /// `rare` の番号。
    rare: u32,
    /// `langs` の番号。
    lang: u32,
    styles: A11yStyles,
    role: A11yRole,
    direction: A11yDirection,
    /// 隠れた節（`with_hidden`・`with_aria_hidden` で入れたものと、列を保つための隠れたセル）。
    hidden: bool,
}

#[derive(Debug, Clone, Default)]
struct Rare {
    label: Option<Arc<str>>,
    link: Option<Arc<str>>,
    /// ルビの節は読み、`GeneratedText` の節は生成した字、項目の節は行頭の印。
    reading: Option<Box<str>>,
    /// 読みが画面に出ていない（`is_reading_hidden`）。
    reading_hidden: bool,
    math_markup: Option<Box<str>>,
    media_source: Option<Arc<str>>,
    elem: Option<ElemId>,
    level: u8,
    /// 項目の（何番目, 全部で）。
    set: Option<(u32, u32)>,
    /// 表示の番号。
    ordinal: Option<i32>,
    /// `tables` の番号。表の節だけ。
    table: Option<u32>,
    cell: Option<Box<CellData>>,
    /// 本の中のリンクの行き先。
    target: Option<AnchoredPosition>,
    /// 表の行の節の、0 から数えた行。
    row_index: Option<u32>,
}

/// 音声・映像の要素の `src`。`data:` の URL は、解かずに要素の持つ字を分け合う。
fn media_source_of(
    elem: &crate::html::ElemRef,
    resolve: impl FnOnce(&str) -> String,
) -> Option<Arc<str>> {
    let src = elem.full_src()?;
    match elem.long_src() {
        Some(long) if crate::book::is_data_url(src) && src.trim().len() == src.len() => {
            Some(long.clone())
        }
        _ => Some(resolve(src).into()),
    }
}

/// 章の中の参照 `url` を、本の中の名前にする。`<base>` のある章では、当ててから解く。`link` は
/// リンクの行き先（`href`）か、資源（`src`）か。
fn resolve_url(href: &str, base: Option<&crate::html::Base>, url: &str, link: bool) -> String {
    match base {
        Some(base) => {
            let name = if link { "href" } else { "src" };
            resolve_link(href, &base.attribute(name, url, link))
        }
        None => resolve_link(href, url),
    }
}

/// One `source` child of an audio or video element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct A11yMediaSource {
    src: Arc<str>,
    media_type: Option<Box<str>>,
    media: Option<Box<str>>,
}

impl A11yMediaSource {
    /// The `src`, resolved like [`A11yNode::media_source`].
    pub fn src(&self) -> &str {
        &self.src
    }

    /// The `type` as written.
    pub fn media_type(&self) -> Option<&str> {
        self.media_type.as_deref()
    }

    /// The `media` query as written. The tree does not evaluate it.
    pub fn media(&self) -> Option<&str> {
        self.media.as_deref()
    }
}

/// `aria-labelledby`・`aria-describedby` の 1 つの属性でたどる id の数の上限。
const MAX_REFERENCES: usize = 64;
/// 章の中で、参照した先から作る字の合計の上限。
const MAX_REFERENCED_CHARS: usize = 4 << 20;

/// 参照される要素の字を集めるときに、入れ子の参照先をたどる歩数の上限（章ごと）。1 つの字の
/// 並びは、入れ子の深さの数だけ歩く。
const MAX_REFERENCE_STEPS: usize = 4 << 20;

#[cfg(test)]
thread_local! {
    /// 名前にするためにつないだ字の数。
    static JOINED_CHARS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// 参照される要素の字を集めるときに歩いた数。
    static REFERENCE_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `aria-label` の値。空か空白だけなら、書いていないのと同じ。
fn aria_label(elem: &ElemRef) -> Option<&str> {
    elem.attr("aria-label")
        .filter(|label| !label.trim().is_empty())
}

/// 参照する要素の、できた名前と説明。
#[derive(Default)]
struct Referenced {
    name: Option<Arc<str>>,
    /// 説明の出どころがあれば、空でも持つ（`title` に戻らない）。
    description: Option<Arc<str>>,
}

/// 参照される要素の中にある、`aria-label` を持つ要素。中の字の代わりに、その名前を読む。
struct InnerLabels {
    labelled: Vec<InnerLabel>,
    /// 行ごとの、いちばん近い参照される祖先より内側で、いちばん外の `aria-label` を持つ要素。
    top: Vec<u32>,
    /// 参照される要素ごとの、1 つ外の参照される要素より内側で、いちばん外の要素。
    above: Vec<u32>,
    /// 中に何も無い、`aria-label` を持つ行のうち、場所の分かる行。（残した塊の何番目の前か、行）。
    /// 文書の順。
    placed: Vec<(u32, ElemId)>,
    /// 中に何も無い、`aria-label` を持つ行の残り。行の順。
    empty: Vec<ElemId>,
}

struct InnerLabel {
    text: String,
    hidden: bool,
    /// 要素の番号。1 つの要素が 2 行を持っても、同じ名前は 1 度だけ読む。
    element: u32,
}

impl InnerLabels {
    /// `aria-label` の無い章では、表を作らない。
    fn new(
        builder: &mut Builder,
        index_of: &[u32],
        nearest: &[u32],
        targets: &[Target],
        blocks: &[Block],
        generated: &Collected,
        places: &[(u32, ElemId, u32)],
    ) -> Self {
        let elems = &builder.tree.parsed.elems;
        let rows: Vec<(ElemId, String)> = elems
            .rows_in_order()
            .filter(|&id| nearest[id.index()] != NONE)
            .filter_map(|id| {
                let label = aria_label(elems.get(id))?.trim();
                Some((id, label_text(label).to_string()))
            })
            .collect();
        let mut found = Self {
            labelled: Vec::new(),
            top: Vec::new(),
            above: Vec::new(),
            placed: Vec::new(),
            empty: Vec::new(),
        };
        if rows.is_empty() {
            return found;
        }
        // 字・画像・生成した字のある行と、その祖先。
        let mut filled = vec![false; index_of.len()];
        for (inline, range) in blocks.iter().flat_map(Block::inline_ranges) {
            filled[inline.elem().index()] = true;
            if matches!(inline, Inline::Ruby { .. }) {
                for piece in inline.pieces(range) {
                    if let Some(ctx) = piece.ctx {
                        filled[ctx.elem.index()] = true;
                    }
                }
            }
        }
        for piece in generated.pieces.iter().flatten() {
            if let Piece::Text { elem, .. } | Piece::Picture { elem, .. } = piece.piece {
                filled[elem.index()] = true;
            }
        }
        for row in (0..filled.len()).rev() {
            if let Some(parent) = elems.parent_index(row) {
                filled[parent] |= filled[row];
            }
        }
        // ルビの読みの中の字は名前に入れないので、そこの名前も読まない。
        let mut in_reading = vec![false; index_of.len()];
        for id in elems.rows_in_order() {
            let row = id.index();
            in_reading[row] = elems.parent_index(row).is_some_and(|p| in_reading[p])
                || matches!(elems.get(id).tag.as_str(), "rt" | "rtc" | "rp");
        }
        let mut label_of_row = vec![NONE; index_of.len()];
        for (id, text) in rows {
            let elems = &builder.tree.parsed.elems;
            let element = elems.number(id).unwrap_or(u32::MAX - id.index() as u32);
            if !filled[id.index()] && !in_reading[id.index()] {
                found.empty.push(id);
            }
            label_of_row[id.index()] = found.labelled.len() as u32;
            let hidden = builder.hidden_row(id);
            found.labelled.push(InnerLabel {
                text,
                hidden,
                element,
            });
        }
        // 場所の印がある行は、行の順でなく場所の順で読む。親の字の行は子より前の番号を持つので、
        // 行の順では、子より後ろの字と子の前後が分からない。
        if !found.empty.is_empty() {
            let mut unplaced = vec![false; index_of.len()];
            for id in &found.empty {
                unplaced[id.index()] = true;
            }
            for &(before, id, _) in places {
                if std::mem::take(&mut unplaced[id.index()]) {
                    found.placed.push((before, id));
                }
            }
            found.empty.retain(|id| unplaced[id.index()]);
        }
        let elems = &builder.tree.parsed.elems;
        let mut top = vec![NONE; index_of.len()];
        for row in 0..top.len() {
            if index_of[row] == NONE {
                let parent = elems.parent_index(row).map_or(NONE, |p| top[p]);
                top[row] = if parent != NONE {
                    parent
                } else {
                    label_of_row[row]
                };
            }
        }
        found.above = targets
            .iter()
            .map(|target| {
                let row = target.row.index();
                match elems.parent_index(row).map_or(NONE, |p| top[p]) {
                    NONE => label_of_row[row],
                    outer => outer,
                }
            })
            .collect();
        found.top = top;
        found
    }

    fn is_empty(&self) -> bool {
        self.labelled.is_empty()
    }

    fn below(&self, row: usize) -> Option<u32> {
        self.top.get(row).copied().filter(|&label| label != NONE)
    }

    fn above(&self, target: usize) -> Option<u32> {
        self.above
            .get(target)
            .copied()
            .filter(|&label| label != NONE)
    }
}

/// 参照される要素の字を集める途中。
struct Target {
    row: ElemId,
    /// その要素そのものが隠れているなら、中の隠れた字も入れる。
    hidden: bool,
    text: String,
    chars: usize,
    /// 最後に足した塊。塊が変わったら、間に空白を置く。
    block: usize,
}

impl Target {
    fn push(&mut self, block: usize, value: &str) {
        if self.chars >= MAX_LABEL_CHARS || value.is_empty() {
            return;
        }
        if self.block != block && !self.text.is_empty() {
            self.text.push(' ');
            self.chars += 1;
        }
        self.block = block;
        let room = MAX_LABEL_CHARS.saturating_sub(self.chars);
        let value = match value.char_indices().nth(room) {
            Some((end, _)) => &value[..end],
            None => value,
        };
        self.text.push_str(value);
        self.chars += value.chars().count();
    }
}

/// 見出しを持てる数の上限。超えたら残りを捨てて、`is_truncated()` を真にする。
const MAX_HEADERS: usize = 64;

#[derive(Debug, Clone, Default)]
struct CellData {
    row: u32,
    column: u32,
    row_span: u32,
    column_span: u32,
    row_headers: Vec<u32>,
    column_headers: Vec<u32>,
}

#[derive(Debug, Clone, Default)]
struct TableData {
    rows: u32,
    columns: u32,
    /// 文書の順のセルの節。
    cells: Vec<u32>,
    /// 行ごとの、その行を覆うセルの節（列の順）。
    lines: Vec<Vec<u32>>,
}

/// The tree of a chapter.
#[derive(Debug)]
pub struct A11yTree {
    chapter_index: usize,
    parsed: ParsedChapter,
    /// 章の平文の字ごとの頭のバイト位置と、終わり。
    offsets: Vec<u32>,
    nodes: Vec<Node>,
    rare: Vec<Rare>,
    /// 生成した字と代わりの文の置き場。
    generated_text: String,
    /// 生成した字の節の、画面の字の `generated_text` の中の範囲。絵の節では空。
    spans: Vec<Span>,
    /// 代わりの文を持つ生成した字の節の、`spans` の番号と文の範囲。番号の順。
    span_labels: Vec<(u32, Span)>,
    langs: Vec<Box<str>>,
    tables: Vec<TableData>,
    truncated: bool,
    /// 節にしなかった字の範囲（前から順、重なり無し）。読み上げる字の区切りに数えない。
    dropped: Vec<(u32, u32)>,
    /// 隠れの判定で当たった上限。
    limits: Vec<Limit>,
    /// 節の番号の順の節。最初の `by_id` で作る。
    by_id: OnceLock<Vec<u32>>,
    /// `id` 属性の順の、属性を持つ節。最初の `by_element_id` で作る。
    /// `id` を持つ要素の行と字の範囲。
    element_ranges: Vec<(ElemId, u32, u32)>,
    /// `source` を持つ音声・映像の節の番号と、その `source`。節の順。
    media_sources: Vec<(u32, Arc<[A11yMediaSource]>)>,
    /// `aria-describedby`・`aria-description` のある節の番号と説明（空なら説明なし）。節の順。
    descriptions: Vec<(u32, Arc<str>)>,
    /// `element_ranges` を `id` の順に並べた番号。
    ranges_by_id: OnceLock<Vec<u32>>,
    by_element_id: OnceLock<Vec<u32>>,
    /// 印の代わりの文を持つ項目の節の番号と文。節の順。
    marker_labels: Vec<(u32, Box<str>)>,
    /// リンクの行き先を引くのに読めなかった、壊れた章。章の順。
    unread: Vec<UnreadChapter>,
}

/// The place of an item in its list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct A11ySetPosition {
    index: u32,
    size: u32,
}

impl A11ySetPosition {
    /// The position, counted from 1.
    pub fn index(self) -> usize {
        self.index as usize
    }

    /// The number of items in the list.
    pub fn size(self) -> usize {
        self.size as usize
    }
}

/// The grid of a table node.
#[derive(Debug, Clone, Copy)]
pub struct A11yTable<'a> {
    tree: &'a A11yTree,
    data: &'a TableData,
}

impl<'a> A11yTable<'a> {
    /// The number of rows.
    pub fn rows(self) -> usize {
        self.data.rows as usize
    }

    /// The number of columns.
    pub fn columns(self) -> usize {
        self.data.columns as usize
    }

    /// The cells that head columns.
    pub fn column_headers(self) -> impl Iterator<Item = A11yNode<'a>> {
        self.headers(A11yRole::ColumnHeader)
    }

    /// The cells that head rows.
    pub fn row_headers(self) -> impl Iterator<Item = A11yNode<'a>> {
        self.headers(A11yRole::RowHeader)
    }

    /// The cell that covers the slot at `row` and `column`.
    pub fn cell_at(self, row: usize, column: usize) -> Option<A11yNode<'a>> {
        let line = self.data.lines.get(row)?;
        let node = |at| A11yNode {
            tree: self.tree,
            at,
        };
        // 前から始まる広いセルが覆うこともあるので、始まりが `column` 以下の物を後ろから探す。
        let after =
            line.partition_point(|&at| node(at).cell().is_some_and(|c| c.column() <= column));
        line[..after].iter().rev().map(|&at| node(at)).find(|n| {
            n.cell()
                .is_some_and(|c| column < c.column() + c.column_span())
        })
    }

    fn headers(self, role: A11yRole) -> impl Iterator<Item = A11yNode<'a>> {
        self.data
            .cells
            .iter()
            .map(move |&at| A11yNode {
                tree: self.tree,
                at,
            })
            .filter(move |n| n.role() == role)
    }
}

/// Where a cell node is in its table, and its headers.
#[derive(Debug, Clone, Copy)]
pub struct A11yCell<'a> {
    tree: &'a A11yTree,
    data: &'a CellData,
}

impl<'a> A11yCell<'a> {
    /// The row, counted from 0.
    pub fn row(self) -> usize {
        self.data.row as usize
    }

    /// The column, counted from 0.
    pub fn column(self) -> usize {
        self.data.column as usize
    }

    /// The number of rows the cell covers.
    pub fn row_span(self) -> usize {
        self.data.row_span as usize
    }

    /// The number of columns the cell covers.
    pub fn column_span(self) -> usize {
        self.data.column_span as usize
    }

    /// The row headers of this cell.
    pub fn row_headers(self) -> impl Iterator<Item = A11yNode<'a>> {
        self.nodes(&self.data.row_headers)
    }

    /// The column headers of this cell.
    pub fn column_headers(self) -> impl Iterator<Item = A11yNode<'a>> {
        self.nodes(&self.data.column_headers)
    }

    fn nodes(self, list: &'a [u32]) -> impl Iterator<Item = A11yNode<'a>> {
        let tree = self.tree;
        list.iter().map(move |&at| A11yNode { tree, at })
    }
}

/// A cheap borrowed node. Two of them are equal when they are the same node of the same tree.
#[derive(Debug, Clone, Copy)]
pub struct A11yNode<'a> {
    tree: &'a A11yTree,
    at: u32,
}

impl A11yTree {
    /// `Node.rare` の番号が指す要素の行。
    fn elem_of(&self, at: u32) -> Option<ElemId> {
        if at & (SPAN | BARE) == BARE {
            return Some(self.parsed.elems.id_at(at ^ BARE));
        }
        self.rare.get(at as usize).and_then(|rare| rare.elem)
    }

    /// `rare` を控えて、`Node.rare` の番号を返す。要素の行しか無ければ、番号の中に入れる。
    fn keep_rare(&mut self, rare: Rare) -> u32 {
        if let Rare {
            label: None,
            link: None,
            reading: None,
            reading_hidden: false,
            math_markup: None,
            media_source: None,
            elem,
            level: 0,
            set: None,
            ordinal: None,
            table: None,
            cell: None,
            target: None,
            row_index: None,
        } = rare
        {
            return elem.map_or(NONE, |id| BARE | id.index() as u32);
        }
        self.rare.push(rare);
        (self.rare.len() - 1) as u32
    }

    /// 木を作った後の走査が書き足す先。番号の中に要素だけを持つ節は、ここで `rare` を作る。
    fn rare_mut(&mut self, node: u32) -> Option<&mut Rare> {
        let at = self.nodes[node as usize].rare;
        if at & (SPAN | BARE) == BARE {
            let elem = self.elem_of(at);
            self.nodes[node as usize].rare = self.rare.len() as u32;
            self.rare.push(Rare {
                elem,
                ..Rare::default()
            });
        }
        self.rare.get_mut(self.nodes[node as usize].rare as usize)
    }

    /// The index of the chapter of this tree.
    pub fn chapter_index(&self) -> usize {
        self.chapter_index
    }

    /// The number of nodes. It is never 0, because there is a root.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// The root node (`Document`).
    pub fn root(&self) -> A11yNode<'_> {
        A11yNode { tree: self, at: 0 }
    }

    /// The node at `index` in document order.
    pub fn node(&self, index: usize) -> Option<A11yNode<'_>> {
        (index < self.nodes.len()).then_some(A11yNode {
            tree: self,
            at: index as u32,
        })
    }

    /// All nodes in document order.
    pub fn nodes(&self) -> impl Iterator<Item = A11yNode<'_>> {
        (0..self.nodes.len() as u32).map(move |at| A11yNode { tree: self, at })
    }

    /// The node with number `id`.
    pub fn by_id(&self, id: A11yNodeId) -> Option<A11yNode<'_>> {
        let order = self.by_id.get_or_init(|| {
            let mut order: Vec<u32> = (0..self.nodes.len() as u32).collect();
            order.sort_by_key(|&at| (self.nodes[at as usize].id.0, at));
            order
        });
        let first = order.partition_point(|&at| self.nodes[at as usize].id.0 < id.0);
        let &at = order.get(first)?;
        (self.nodes[at as usize].id == id).then_some(A11yNode { tree: self, at })
    }

    /// The node of the element whose `id` attribute is `id`.
    pub fn by_element_id(&self, id: &str) -> Option<A11yNode<'_>> {
        let id_of = |at: u32| A11yNode { tree: self, at }.element_id();
        let order = self.by_element_id.get_or_init(|| {
            let mut order: Vec<u32> = (0..self.nodes.len() as u32)
                .filter(|&at| id_of(at).is_some())
                .collect();
            order.sort_by_key(|&at| (id_of(at), at));
            order
        });
        let first = order.partition_point(|&at| id_of(at) < Some(id));
        let &at = order.get(first)?;
        (id_of(at) == Some(id)).then_some(A11yNode { tree: self, at })
    }

    /// The deepest node whose range holds the whole of `range`: the text of a footnote, say, from
    /// the range that [`Book::footnote_for_href`] gives. A range
    /// that starts in one node and ends in another gives the nearest node that holds both, which
    /// may be a section or the root. An empty range gives the node that is empty at that position,
    /// if there is one, and otherwise what [`node_at`](Self::node_at) gives. `None` for another
    /// chapter or a range past the end of this one. Reads nothing: the tree is already built.
    pub fn node_for_range(&self, range: ChapterRange) -> Option<A11yNode<'_>> {
        let chars = self.offsets.len() - 1;
        let (start, end) = (range.range().start().get(), range.range().end().get());
        if range.chapter_index() != self.chapter_index || end > chars {
            return None;
        }
        let (start, end) = (start as u32, end as u32);
        if start == end {
            let from = self.nodes.partition_point(|n| n.start_char < start);
            let mut here = (from..self.nodes.len())
                .take_while(|&at| self.nodes[at].start_char == start)
                .filter(|&at| self.nodes[at].end_char == start);
            if let Some(mut at) = here.next() {
                // 中の空の節があれば、そこまで下りる。
                while here
                    .next()
                    .is_some_and(|next| self.nodes[next].parent == at as u32)
                {
                    at += 1;
                }
                return self.node(at);
            }
        }
        let mut at = match chars.checked_sub(1) {
            Some(last) => self.deepest_at(start.min(last as u32)),
            None => 0,
        };
        while self.nodes[at as usize].end_char < end {
            at = self.nodes[at as usize].parent;
        }
        Some(A11yNode { tree: self, at })
    }

    /// The characters of the element with this `id`, whether or not it is a node of the tree: a
    /// `span` that a media overlay or a link points to, say. An element with nothing inside gives
    /// an empty range at its position. An element in the reading of a ruby (`rt`, `rtc`, `rp`)
    /// has no characters of its own: its range starts where a link to the `id` leads and ends
    /// where the element the reading is attached to ends. `None` for an unknown `id` and for an
    /// element that the chapter text does not reach. Hidden elements have their characters too.
    /// Reads nothing: the tree is already built.
    pub fn range_of_element_id(&self, id: &str) -> Option<ChapterRange> {
        let id_of = |at: u32| {
            let row = self.element_ranges[at as usize].0;
            self.parsed.elems.get(row).id.as_deref()
        };
        let order = self.ranges_by_id.get_or_init(|| {
            let mut order: Vec<u32> = (0..self.element_ranges.len() as u32).collect();
            order.sort_by_key(|&at| (id_of(at), at));
            order
        });
        let first = order.partition_point(|&at| id_of(at) < Some(id));
        let &at = order.get(first)?;
        if id_of(at) != Some(id) {
            return None;
        }
        let (_, start, end) = self.element_ranges[at as usize];
        Some(ChapterRange::new(
            self.chapter_index,
            TextRange::new(
                CharOffset::new(start as usize),
                CharOffset::new(end as usize),
            ),
        ))
    }

    /// The deepest node whose range holds the character at `at`. Nodes with empty ranges are not
    /// returned. The position at the end of the chapter gives the node of the last character.
    pub fn node_at(&self, at: BookPosition) -> Option<A11yNode<'_>> {
        if at.chapter_index != self.chapter_index {
            return None;
        }
        let chars = self.offsets.len() - 1;
        let offset = at.char_offset.get().min(chars.checked_sub(1)?) as u32;
        Some(A11yNode {
            tree: self,
            at: self.deepest_at(offset),
        })
    }

    /// `offset` の字を持つ、いちばん深い節。節の始まりは文書の順に増えるので、`offset` 以前に
    /// 始まる最後の節から親へたどる。
    fn deepest_at(&self, offset: u32) -> u32 {
        let after = self.nodes.partition_point(|n| n.start_char <= offset);
        let mut at = after.saturating_sub(1) as u32;
        loop {
            let node = &self.nodes[at as usize];
            if (node.start_char <= offset && offset < node.end_char) || node.parent == NONE {
                return at;
            }
            at = node.parent;
        }
    }

    /// The leaves whose ranges overlap `range`, and the empty leaves whose positions are inside it.
    pub fn nodes_in(&self, range: ChapterRange) -> impl Iterator<Item = A11yNode<'_>> {
        let here = range.chapter_index() == self.chapter_index;
        let (from, to) = (
            range.range().start().get() as u32,
            range.range().end().get() as u32,
        );
        // `from` より前に始まって `from` にかかる葉は、`from` の字を持つ節の先にある。
        let begin = self
            .nodes
            .partition_point(|n| n.start_char < from)
            .min(self.deepest_at(from) as usize);
        (begin as u32..self.nodes.len() as u32)
            .take_while(move |&at| here && self.nodes[at as usize].start_char < to)
            .filter(move |&at| {
                let node = &self.nodes[at as usize];
                node.end == at + 1
                    && if node.start_char == node.end_char {
                        from <= node.start_char
                    } else {
                        from < node.end_char
                    }
            })
            .map(move |at| A11yNode { tree: self, at })
    }

    /// 字の範囲 `gap` のうち、節にしなかった範囲と `passed` の外にある空白を `out` に足す。
    fn push_gap(&self, out: &mut String, gap: (u32, u32), passed: &[(u32, u32)]) {
        let (from, to) = gap;
        let first = self.dropped.partition_point(|&(_, end)| end <= from);
        let mut left_out: Vec<(u32, u32)> = self.dropped[first..]
            .iter()
            .take_while(|&&(start, _)| start < to)
            .chain(passed)
            .copied()
            .collect();
        left_out.sort_unstable();
        let mut at = from;
        for (start, end) in left_out.into_iter().chain([(to, to)]) {
            let start = start.min(to);
            if at < start {
                let part = self.text(at, start);
                out.extend(part.chars().filter(|c| c.is_whitespace()));
            }
            at = at.max(end);
        }
    }

    /// The limits of the style sheets that were hit while deciding what is hidden, as a layout
    /// reports them in its warnings: [`Limit::SelectorMatching`] and [`Limit::StyleRules`].
    /// Elements that a sheet hides may then be in the tree. Also [`Limit::GeneratedText`], when the
    /// text that the style sheets add reached its cap and the rest is not in the tree, and
    /// [`Limit::CounterNames`], when names of CSS counters were left out. Once the text cap is
    /// reached, counters are no longer advanced, so a name first used after that point is reported
    /// by the layout warnings only. Empty
    /// otherwise, and always empty for
    /// [`Chapter::accessibility_tree`](crate::book::Chapter::accessibility_tree).
    pub fn limits_reached(&self) -> &[Limit] {
        &self.limits
    }

    /// Whether a limit was hit, so that the tree lacks part of the book.
    ///
    /// It becomes true at these limits: 1,000,000 nodes; element number 1,048,575; 65,536 nodes
    /// made from one element; 64 headers for one cell; 200,000 elements in a chapter; 32 attributes
    /// on one tag; and the total size of the strings in the element table (beyond it, the
    /// attributes of heavy elements are dropped). It also becomes true when the text that the style
    /// sheets add reaches its cap ([`Limit::GeneratedText`]); the quotation marks of CSS on a `q`
    /// after that point are not replaced, so the corner brackets of the text stay. At the last
    /// three of the limits on
    /// elements and attributes, `aria-hidden`, `hidden` and
    /// `role="presentation"` can be missed, so that text meant to be hidden enters the tree.
    pub fn is_truncated(&self) -> bool {
        self.truncated
    }

    /// The chapters that could not be read while looking up where links lead,
    /// in reading order. A link into one of them has no
    /// [`link_position`](A11yNode::link_position). A read that may succeed if
    /// tried again is not listed here: making the tree fails with it.
    pub fn unread(&self) -> &[UnreadChapter] {
        &self.unread
    }

    fn text(&self, start: u32, end: u32) -> &str {
        let (from, to) = (self.offsets[start as usize], self.offsets[end as usize]);
        &self.parsed.plain_text[from as usize..to as usize]
    }
}

impl PartialEq for A11yNode<'_> {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.tree, other.tree) && self.at == other.at
    }
}

impl Eq for A11yNode<'_> {}

impl<'a> A11yNode<'a> {
    fn node(self) -> &'a Node {
        &self.tree.nodes[self.at as usize]
    }

    fn rare(self) -> Option<&'a Rare> {
        self.tree.rare.get(self.node().rare as usize)
    }

    /// 生成した字の節の、`spans` の番号。
    fn span(self) -> Option<u32> {
        // 番号の無い節（`NONE`）と `rare` の番号は、並びの外になる。
        let at = self.node().rare ^ SPAN;
        ((at as usize) < self.tree.spans.len()).then_some(at)
    }

    fn generated_str(self, (from, to): Span) -> &'a str {
        &self.tree.generated_text[from as usize..to as usize]
    }

    fn elem(self) -> Option<&'a ElemRef> {
        self.tree
            .elem_of(self.node().rare)
            .map(|id| self.tree.parsed.elems.get(id))
    }

    fn at_index(self, at: u32) -> Self {
        A11yNode {
            tree: self.tree,
            at,
        }
    }

    /// The index in document order.
    pub fn index(self) -> usize {
        self.at as usize
    }

    /// The number of the node, which does not change with settings.
    pub fn id(self) -> A11yNodeId {
        self.node().id
    }

    /// What the node is.
    pub fn role(self) -> A11yRole {
        self.node().role
    }

    /// The parent node. `None` for the root.
    pub fn parent(self) -> Option<Self> {
        let parent = self.node().parent;
        (parent != NONE).then(|| self.at_index(parent))
    }

    /// The depth from the root, which is 0. It is counted by walking up the parents.
    pub fn depth(self) -> usize {
        std::iter::successors(self.parent(), |n| n.parent()).count()
    }

    /// The child nodes.
    pub fn children(self) -> impl Iterator<Item = A11yNode<'a>> {
        let end = self.node().end;
        let first = (self.at + 1 < end).then(|| self.at_index(self.at + 1));
        std::iter::successors(first, move |c| {
            let next = c.node().end;
            (next < end).then(|| c.at_index(next))
        })
    }

    /// The descendant nodes in document order.
    pub fn descendants(self) -> impl Iterator<Item = A11yNode<'a>> {
        (self.at + 1..self.node().end).map(move |at| self.at_index(at))
    }

    /// The previous sibling.
    pub fn prev_sibling(self) -> Option<Self> {
        let prev = self.node().prev_sibling;
        (prev != NONE).then(|| self.at_index(prev))
    }

    /// The next sibling.
    pub fn next_sibling(self) -> Option<Self> {
        let next = self.node().end;
        let parent = self.parent()?;
        (next < parent.node().end).then(|| self.at_index(next))
    }

    /// The range in the chapter text, including the descendants.
    pub fn range(self) -> ChapterRange {
        let node = self.node();
        ChapterRange::new(
            self.tree.chapter_index,
            TextRange::new(
                CharOffset::new(node.start_char as usize),
                CharOffset::new(node.end_char as usize),
            ),
        )
    }

    /// The text of a text, ruby or math node, cut from the chapter text. Empty for other nodes.
    pub fn text(self) -> &'a str {
        let node = self.node();
        match node.role {
            A11yRole::Text | A11yRole::Ruby | A11yRole::Math => {
                self.tree.text(node.start_char, node.end_char)
            }
            _ => "",
        }
    }

    /// The text of a [`A11yRole::GeneratedText`] node: what the screen shows. `None` for other
    /// nodes.
    ///
    /// The node does not say whether the text is from `::before`, `::after`, a quotation mark or
    /// `content` on the element. [`spoken_text`](A11yNode::spoken_text),
    /// [`visible_text`](A11yNode::visible_text) and the speech segments do not include it: a host
    /// that reads it aloud walks the nodes and adds it. A `visibility: hidden` pseudo-element is a
    /// node for which [`is_hidden`](A11yNode::is_hidden) is true, when the options ask for hidden
    /// content. A picture that `content` draws is an [`Image`](A11yRole::Image) node with no element.
    ///
    /// It is an empty string for a `content` without characters that has an alternative text, such
    /// as `content: "" / "New"`; read [`label`](A11yNode::label).
    pub fn generated_text(self) -> Option<&'a str> {
        if self.node().role != A11yRole::GeneratedText {
            return None;
        }
        Some(self.generated_str(self.tree.spans[self.span()? as usize]))
    }

    /// The alternative text of the marker of a list item, written after `/` in the `content` of
    /// `::marker`. An empty string (`Some("")`) marks a marker that is not to be read; `None` when
    /// there is no alternative text, and then the marker itself is what to read.
    pub fn marker_label(self) -> Option<&'a str> {
        let labels = &self.tree.marker_labels;
        let found = labels.binary_search_by_key(&self.at, |l| l.0).ok()?;
        Some(&labels[found].1)
    }

    /// The marker of a list item as the screen shows it, such as `"3."`. `None` for other nodes, for
    /// an item without a marker, for a picture marker and for trees made from the book alone. It is
    /// also `None` for an item with `visibility: hidden`. It does not include the space that the
    /// layout leaves after the marker, and, like generated text, it is not in the spoken or visible
    /// text. It is `None` too for the items after the text cap ([`Limit::GeneratedText`]) was
    /// reached. [`marker_label`](A11yNode::marker_label) has its alternative text.
    pub fn marker(self) -> Option<&'a str> {
        if self.node().role != A11yRole::ListItem {
            return None;
        }
        self.rare()?.reading.as_deref()
    }

    /// The name given by the author, the first of these that has text: the elements that
    /// `aria-labelledby` names (their names in the order listed, joined with a space),
    /// `aria-label`, `alt` and the like, `title`. An `aria-label` that is empty or only white
    /// space counts as not written. In a referenced element, an element that has an
    /// `aria-label` is read as that label in place of what is inside it, also when it has
    /// nothing inside. A referenced element that is hidden gives all
    /// its text, hidden parts included; one that is shown leaves its hidden parts out. What is
    /// hidden differs between a tree made from the book alone, which reads no style sheet, and a
    /// tree made with the layout settings, so the two can give different names. A name past the
    /// cap of [`Limit::AccessibleNames`] is not built.
    ///
    /// For generated text and for a picture drawn by `content` it is the alternative text written
    /// after `/` in `content`; an empty name (`Some("")`) marks decoration that is not to be
    /// read. When one `content` makes several nodes (text around a picture), the first of them
    /// has the alternative text for the whole `content` and the others have `Some("")`: they are
    /// not decoration on their own.
    pub fn label(self) -> Option<&'a str> {
        if let Some(span) = self.span() {
            let labels = &self.tree.span_labels;
            let found = labels.binary_search_by_key(&span, |l| l.0).ok()?;
            return Some(self.generated_str(labels[found].1));
        }
        self.rare().and_then(|r| r.label.as_deref())
    }

    /// The description: the text of the elements that `aria-describedby` names, else
    /// `aria-description`, else the `title` when that was not used as the name. When
    /// `aria-describedby` names an element that exists, the later ones are not used even if it
    /// has no text. Hidden text counts as in [`label`](A11yNode::label).
    pub fn description(self) -> Option<&'a str> {
        let list = &self.tree.descriptions;
        if let Ok(found) = list.binary_search_by_key(&self.at, |entry| entry.0) {
            let description = &*list[found].1;
            return (!description.is_empty()).then_some(description);
        }
        let elem = self.elem()?;
        let title = elem.attr("title")?;
        (self.label() != Some(label_text(title))).then_some(title)
    }

    /// The language in effect.
    pub fn language(self) -> Option<&'a str> {
        self.tree.langs.get(self.node().lang as usize).map(|l| &**l)
    }

    /// The level of a heading node (1 to 6). A heading other than `h1` to `h6` (such as `doctitle`)
    /// is 2.
    pub fn heading_level(self) -> Option<u8> {
        (self.role() == A11yRole::Heading)
            .then(|| self.rare().map(|r| r.level))
            .flatten()
    }

    /// How deeply the list of a list or item node is nested, from 1. A list and its items have the
    /// same value.
    pub fn list_depth(self) -> Option<u8> {
        matches!(self.role(), A11yRole::List | A11yRole::ListItem)
            .then(|| self.rare().map_or(0, |r| r.level))
    }

    /// The row of a table row node, counted from 0.
    pub fn row_index(self) -> Option<usize> {
        self.rare()?.row_index.map(|r| r as usize)
    }

    /// The place in the book that a link or note reference leads to, as
    /// [`Book::position_for_href`](crate::Book::position_for_href) gives it: a
    /// target that is not found is the start of its chapter, and
    /// [`AnchoredPosition::anchor`](crate::AnchoredPosition::anchor) says why. A
    /// broken chapter is also named by [`A11yTree::unread`].
    ///
    /// `None` for a link that leaves the book and for one that names no chapter
    /// of it. Tell them apart with [`link`](A11yNode::link): a link that leaves
    /// the book keeps a URL with a scheme (such as `https:`), or is empty when
    /// the scheme is not allowed.
    pub fn link_position(self) -> Option<AnchoredPosition> {
        self.rare().and_then(|r| r.target)
    }

    /// Whether this node is hidden: put in by
    /// [`A11yOptions::with_hidden`] or [`A11yOptions::with_aria_hidden`], or a
    /// table cell kept empty because it is `visibility: hidden`.
    pub fn is_hidden(self) -> bool {
        self.node().hidden
    }

    /// The target of a link or note reference.
    pub fn link(self) -> Option<&'a str> {
        self.rare().and_then(|r| r.link.as_deref())
    }

    /// The reading of a ruby node.
    pub fn reading(self) -> Option<&'a str> {
        self.rare().and_then(|r| r.reading.as_deref())
    }

    /// Whether the reading of a ruby node is not drawn: `ruby_visible` is off,
    /// or every part of the reading is hidden by a style. The reading is kept
    /// either way, and reading aloud still uses it. A reading of which only some
    /// parts are hidden counts as drawn. A tree built from the book alone,
    /// without layout settings, always answers false.
    pub fn is_reading_hidden(self) -> bool {
        self.rare().is_some_and(|r| r.reading_hidden)
    }

    /// The target of an audio or video element: its `src`, or without one that of its first
    /// `source` child that has no `media`. [`media_sources`](A11yNode::media_sources) lists all
    /// the `source` children.
    pub fn media_source(self) -> Option<&'a str> {
        self.rare().and_then(|r| r.media_source.as_deref())
    }

    /// The `source` children of an audio or video element, in the order written, whether or not
    /// the element has a `src` of its own. A `source` with no usable `src` is left out. Which types
    /// can be played is for the caller to decide. Empty for other nodes.
    pub fn media_sources(self) -> impl Iterator<Item = &'a A11yMediaSource> {
        let list = &self.tree.media_sources;
        let found = list.binary_search_by_key(&self.at, |entry| entry.0).ok();
        found.into_iter().flat_map(move |i| list[i].1.iter())
    }

    /// The MathML of a formula.
    pub fn math_markup(self) -> Option<&'a str> {
        self.rare().and_then(|r| r.math_markup.as_deref())
    }

    /// The meaning marks of a text node.
    pub fn styles(self) -> A11yStyles {
        self.node().styles
    }

    /// The direction in which the text runs.
    pub fn direction(self) -> A11yDirection {
        self.node().direction
    }

    /// The text of this node as a speech engine would be given it: the text
    /// of the text, formula and ruby nodes below it, with the spaces and line
    /// breaks between them. With [`RubyHandling::Reading`] a ruby is read by
    /// its reading.
    ///
    /// Hidden nodes below this node are passed over; when this node is hidden
    /// itself, the text below it is read. Each call goes through every node
    /// below, so calling it for every node from the root down takes time in
    /// proportion to the square of the number of nodes.
    pub fn spoken_text(self, ruby: RubyHandling) -> String {
        let end = self.node().end;
        let mut out = String::new();
        let mut last = None;
        let mut at = self.at;
        let pass_hidden = !self.node().hidden;
        // 直前に読んだ字より後で飛ばした節の範囲。
        let mut passed: Vec<(u32, u32)> = Vec::new();
        while at < end {
            let node = &self.tree.nodes[at as usize];
            if pass_hidden && node.hidden {
                passed.push((node.start_char, node.end_char));
                at = node.end;
                continue;
            }
            let current = self.at_index(at);
            let reading = (node.role == A11yRole::Ruby && ruby == RubyHandling::Reading)
                .then(|| current.reading().and_then(spoken_reading))
                .flatten();
            let leaf = node.end == at + 1;
            let speaks = reading.is_some()
                || (leaf && matches!(node.role, A11yRole::Text | A11yRole::Ruby | A11yRole::Math));
            if speaks && node.start_char < node.end_char {
                if let Some(last) = last.filter(|&last| last < node.start_char) {
                    // 間の区切り（空白と改行）は残す。落とした字と飛ばした節の中の字は足さない。
                    self.tree
                        .push_gap(&mut out, (last, node.start_char), &passed);
                }
                passed.clear();
                last = Some(node.end_char);
                match &reading {
                    Some(reading) => out.push_str(reading),
                    None => out.push_str(self.tree.text(node.start_char, node.end_char)),
                }
            }
            at = if reading.is_some() { node.end } else { at + 1 };
        }
        out
    }

    /// The text of the text and ruby nodes below this node, joined.
    pub fn visible_text(self) -> A11yText<'a> {
        let node = self.node();
        A11yText::new(self.tree, self.at, node.end)
    }

    /// The place of an item in its list.
    pub fn set_position(self) -> Option<A11ySetPosition> {
        let (index, size) = self.rare()?.set?;
        Some(A11ySetPosition { index, size })
    }

    /// The displayed number of an item of a numbered list (`ol`). In a tree made with the layout
    /// settings it is the number that the screen shows, including CSS `list-item` counters.
    pub fn ordinal(self) -> Option<i64> {
        self.rare()?.ordinal.map(i64::from)
    }

    /// The grid of a table node.
    pub fn table(self) -> Option<A11yTable<'a>> {
        let data = &self.tree.tables[self.rare()?.table? as usize];
        Some(A11yTable {
            tree: self.tree,
            data,
        })
    }

    /// The place and headers of a cell node.
    pub fn cell(self) -> Option<A11yCell<'a>> {
        let data = self.rare()?.cell.as_deref()?;
        Some(A11yCell {
            tree: self.tree,
            data,
        })
    }

    /// The name of the element.
    pub fn element_name(self) -> Option<&'a str> {
        self.elem().map(|e| e.tag.as_str())
    }

    /// The `id` attribute of the element.
    pub fn element_id(self) -> Option<&'a str> {
        self.elem().and_then(|e| e.id.as_deref())
    }

    /// The `epub:type` values of the element.
    pub fn epub_types(self) -> impl Iterator<Item = &'a str> {
        self.elem()
            .and_then(ElemRef::epub_type)
            .unwrap_or("")
            .split_whitespace()
    }

    /// The `role` attribute as written.
    pub fn aria_role(self) -> Option<&'a str> {
        self.elem().and_then(|e| e.attr("role"))
    }
}

/// 名前の長さの上限（字の数）。
const MAX_LABEL_CHARS: usize = 4096;

fn label_of(value: &str) -> Box<str> {
    label_text(value).into()
}

/// 名前にする長さまでの字。写さずに借りる。
fn label_text(value: &str) -> &str {
    match value.char_indices().nth(MAX_LABEL_CHARS) {
        Some((end, _)) => &value[..end],
        None => value,
    }
}

/// 本文に直接書いた `svg` の名前。`aria-label`、無ければ中の字から作る。
pub(crate) fn svg_name(aria_label: Option<&str>, markup: &str) -> Option<Box<str>> {
    aria_label
        .filter(|label| !label.trim().is_empty())
        .map(label_of)
        .or_else(|| svg_label(markup))
}

/// SVG の名前。`title` 要素、無ければ `text` 要素の中の字をつないだもの。
fn svg_label(markup: &str) -> Option<Box<str>> {
    let (mut title, mut texts) = (String::new(), String::new());
    let (mut in_title, mut in_text) = (0usize, 0usize);
    let mut lexer = Lexer::new(markup);
    while let Some(lexeme) = lexer.next_lexeme() {
        let before = match lexer.literal(&lexeme) {
            Some(literal) => Cow::Borrowed(literal),
            None => Cow::Owned(decode_entities(lexeme.text)),
        };
        if in_title > 0 {
            title.push_str(&before);
        } else if in_text > 0 && texts.len() < MAX_LABEL_CHARS * 4 {
            texts.push_str(&before);
        }
        if lexer.literal(&lexeme).is_some() {
            continue;
        }
        let Some(tag) = lexer.body(&lexeme) else {
            break;
        };
        let (closing, open) = (tag.starts_with('/'), !tag.ends_with('/'));
        let (_, name) = tag_qname(tag);
        let depth = match &*name {
            "title" => &mut in_title,
            "text" => &mut in_text,
            _ => continue,
        };
        if closing {
            *depth = depth.saturating_sub(1);
            if name == "text" && !texts.ends_with(' ') && !texts.is_empty() {
                texts.push(' ');
            }
        } else if open {
            *depth += 1;
        }
    }
    let label = [title.trim(), texts.trim()]
        .into_iter()
        .find(|s| !s.is_empty())?;
    Some(label_of(label))
}

/// 中身が無ければ節にしないか。升目や行き先のように、空でも意味のあるものは残す。
fn drops_when_empty(role: A11yRole) -> bool {
    matches!(
        role,
        A11yRole::Section
            | A11yRole::Paragraph
            | A11yRole::BlockQuote
            | A11yRole::Preformatted
            | A11yRole::ListItem
            | A11yRole::Term
            | A11yRole::Definition
            | A11yRole::Group
            | A11yRole::Note
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Row,
    Column,
}

/// `th` の `scope` 属性。無いか知らない値なら `None`。
fn header_scope(elem: &ElemRef) -> Option<Scope> {
    let scope = elem.attr("scope")?.trim();
    if scope.eq_ignore_ascii_case("row") || scope.eq_ignore_ascii_case("rowgroup") {
        Some(Scope::Row)
    } else if scope.eq_ignore_ascii_case("col") || scope.eq_ignore_ascii_case("colgroup") {
        Some(Scope::Column)
    } else {
        None
    }
}

/// 要素が節になるときの役割。`None` は節にせず、中身だけを残す。
fn role_of(elem: &ElemRef, plain_table: bool) -> Option<A11yRole> {
    let tag = elem.tag.as_str();
    let role = elem.attr("role").unwrap_or("");
    // 多くの要素は `role` を持たないので、語に分ける前に返す。
    let has_role = |want: &str| !role.is_empty() && role.split_whitespace().any(|r| r == want);
    if has_role("presentation") || has_role("none") {
        return None;
    }
    if elem.has_epub_type("pagebreak") || has_role("doc-pagebreak") {
        return Some(A11yRole::PageBreak);
    }
    Some(match tag {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "doctitle" | "covertitle" | "bridgehead" => {
            A11yRole::Heading
        }
        "p" => A11yRole::Paragraph,
        "blockquote" => A11yRole::BlockQuote,
        "pre" => A11yRole::Preformatted,
        "ul" | "ol" => A11yRole::List,
        "li" => A11yRole::ListItem,
        "dl" => A11yRole::DescriptionList,
        "dt" => A11yRole::Term,
        "dd" => A11yRole::Definition,
        "table" if !plain_table => A11yRole::Table,
        "tr" if !plain_table => A11yRole::Row,
        "td" if !plain_table => A11yRole::Cell,
        // `scope` の無い `th` の役割は、升目を置いてから決め直す。
        "th" if !plain_table => match header_scope(elem) {
            Some(Scope::Row) => A11yRole::RowHeader,
            _ => A11yRole::ColumnHeader,
        },
        "caption" => A11yRole::Caption,
        "figure" => A11yRole::Figure,
        "figcaption" => A11yRole::FigureCaption,
        "hr" => A11yRole::Separator,
        "aside" => {
            if ["footnote", "endnote", "rearnote", "note"]
                .iter()
                .any(|t| elem.has_epub_type(t))
                || has_role("doc-footnote")
                || has_role("note")
            {
                A11yRole::Note
            } else {
                A11yRole::Section
            }
        }
        "section" | "article" | "nav" | "header" | "footer" | "main" => A11yRole::Section,
        "video" => A11yRole::Video,
        "audio" => A11yRole::Audio,
        "a" if elem.href().is_some() => {
            if elem.has_epub_type("noteref") || has_role("doc-noteref") {
                A11yRole::NoteRef
            } else {
                A11yRole::Link
            }
        }
        "html" | "body" => return None,
        _ if aria_label(elem).is_some()
            || elem.attr("aria-labelledby").is_some()
            || !role.is_empty()
            || elem.epub_type().is_some() =>
        {
            A11yRole::Group
        }
        _ => return None,
    })
}

/// その要素の下を木に入れないか。
fn aria_hidden(elem: &ElemRef) -> bool {
    elem.attr("aria-hidden")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
}

/// 要素の鎖の 1 段の、下の行内にも引き継ぐもの。
#[derive(Debug, Clone, Copy, PartialEq)]
struct Inherited {
    /// `hidden` 属性。
    hidden: bool,
    /// `aria-hidden="true"`。
    aria_hidden: bool,
    plain_table: bool,
    styles: A11yStyles,
    lang: u32,
    direction: A11yDirection,
}

/// `langs` の中の `value` の番号。無ければ足す。
fn lang_index(langs: &mut Vec<Box<str>>, value: &str) -> u32 {
    let value = value.trim();
    if value.is_empty() {
        return NONE;
    }
    if let Some(i) = langs.iter().position(|l| &**l == value) {
        return i as u32;
    }
    langs.push(value.into());
    (langs.len() - 1) as u32
}

/// 節になる要素の鎖。要素の番号、要素、役割。
type Path = Vec<(u32, ElemId, A11yRole)>;

struct Open {
    number: u32,
    node: u32,
    last_child: u32,
}

struct Builder<'b> {
    tree: A11yTree,
    open: Vec<Open>,
    /// 要素の番号ごとの、節にした回数と、名前と行き先を持ち回る要素の節の番号。
    pieces: Vec<(u32, u32)>,
    /// 要素の表の行ごとに、決まったもの。
    inherited: Vec<Option<Inherited>>,
    /// 直前の行内の要素と、その鎖で節になる要素。
    path_of: Option<(ElemId, Path)>,
    /// `path` の作業用。行内ごとに確保し直さない。
    chain: Vec<ElemId>,
    book_language: Option<&'b str>,
    vertical: bool,
    /// 章の名前。リンク先の解決に使う。
    href: &'b str,
    /// 根の最後の子。ほかの節の分は `open` が持つ。
    root_last_child: u32,
    book: &'b Book,
    /// 表示の判定。本だけで作る木には無い。
    styles: Option<HiddenStyles>,
    /// 読み手の設定がルビの読みを出すか。本だけで作る木では、いつも出す。
    ruby_visible: bool,
    options: A11yOptions,
    /// 今のブロックの中身が `content` の指定で置き換わるか。
    replaced: bool,
    /// この木で引いた章の錨。表の鎖を毎回取らない。
    anchors: HashMap<usize, Option<Anchors>>,
    /// 行き先の章の読みの失敗のうち、やり直せば読めるかもしれない最初の物。木は作らずに返す。
    failed: Option<Error>,
    /// 要素の通し番号ごとの、生成した字の節の数。番号の鍵にする。
    generated: Vec<u32>,
    /// 項目の要素ごとの、行頭の印と番号と印の代わりの文。
    items: HashMap<usize, ItemMark>,
    /// 音声・映像の `source`（親の要素の番号ごと）。初めて使うときに作る。
    sources: Option<HashMap<u32, Arc<[A11yMediaSource]>>>,
    /// 次のルビの親の字の中に置く、生成した字（前から順）。
    ruby_pieces: Vec<Piece>,
    /// ルビの中の節を並べる間の、ルビの `open` の深さと、ルビの外の節の数。節はルビより下だけを開く。
    within: Option<(usize, usize)>,
}

impl Builder<'_> {
    /// `id` の要素までの鎖から決まるもの。祖先の答えは控える（深い入れ子で二乗にしない）。
    fn inherited(&mut self, id: ElemId) -> Inherited {
        let mut path = Vec::new();
        let mut at = Some(id);
        let mut base = None;
        while let Some(i) = at {
            if let Some(Some(known)) = self.inherited.get(i.index()) {
                base = Some(*known);
                break;
            }
            path.push(i);
            at = self.tree.parsed.elems.parent(i);
        }
        let mut value = match base {
            Some(v) => v,
            None => Inherited {
                hidden: false,
                aria_hidden: false,
                plain_table: false,
                styles: A11yStyles::default(),
                lang: match self.book_language {
                    Some(l) => lang_index(&mut self.tree.langs, l),
                    None => NONE,
                },
                direction: if self.vertical {
                    A11yDirection::TopToBottom
                } else {
                    A11yDirection::LeftToRight
                },
            },
        };
        for &i in path.iter().rev() {
            let elem = self.tree.parsed.elems.get(i);
            let lang = own_lang_attr(elem);
            // 表示の判定がある章では、`hidden` 属性もシートの指定に従う。
            value.hidden |= self.styles.is_none() && elem.attr("hidden").is_some();
            value.aria_hidden |= aria_hidden(elem);
            let tag = elem.tag.as_str();
            if tag == "table" {
                value.plain_table = elem.attr("role").is_some_and(|r| {
                    r.split_whitespace()
                        .any(|r| r == "presentation" || r == "none")
                });
            }
            value.styles.0 |= A11yStyles::of(tag).0;
            if !self.vertical {
                match elem.attr("dir").map(str::trim) {
                    Some(d) if d.eq_ignore_ascii_case("rtl") => {
                        value.direction = A11yDirection::RightToLeft;
                    }
                    Some(d) if d.eq_ignore_ascii_case("ltr") => {
                        value.direction = A11yDirection::LeftToRight;
                    }
                    _ => {}
                }
            }
            if let Some(lang) = lang {
                value.lang = lang_index(&mut self.tree.langs, lang);
            }
            if self.inherited.len() <= i.index() {
                self.inherited.resize(i.index() + 1, None);
            }
            self.inherited[i.index()] = Some(value);
        }
        value
    }

    /// `inline` の画面への出方。本だけで作る木では、いつも出る。
    fn shown(&mut self, inline: &Inline) -> Shown {
        match &mut self.styles {
            Some(_) if self.replaced => Shown::Removed,
            Some(styles) => styles.shown(&self.tree.parsed.elems, inline),
            None => Shown::Yes,
        }
    }

    /// 属性と表示から、木に入れないか。
    fn left_out(&self, inherited: Inherited, shown: Shown) -> bool {
        (inherited.hidden && !self.options.hidden)
            || (inherited.aria_hidden && !self.options.aria_hidden)
            || (shown != Shown::Yes && !self.options.hidden)
    }

    /// 節にしない字の範囲を控える。呼ぶ順は字の順。
    fn drop_range(&mut self, from: u32, to: u32) {
        if from >= to {
            return;
        }
        match self.tree.dropped.last_mut() {
            Some(last) if last.1 >= from => last.1 = last.1.max(to),
            _ => self.tree.dropped.push((from, to)),
        }
    }

    /// リンクの行き先の本の中の位置。
    fn target(&mut self, link: &str) -> Option<AnchoredPosition> {
        let (path, fragment) = match link.split_once('#') {
            Some((path, fragment)) => (path, Some(fragment)),
            None => (link, None),
        };
        let chapter = if path == self.href {
            self.tree.chapter_index
        } else {
            self.book.anchors.chapter(self.book, path)?
        };
        let anchors = match fragment.filter(|fragment| !fragment.is_empty()) {
            None => None,
            Some(_) if chapter == self.tree.chapter_index => Some(&self.tree.parsed.anchors),
            Some(_) => {
                let book = self.book;
                let mut error = None;
                let found = self.anchors.entry(chapter).or_insert_with(|| {
                    book.chapter_anchors(chapter)
                        .map_err(|e| error = Some(e))
                        .ok()
                });
                let found = found.clone();
                if let Some(error) = error {
                    self.note_unread(chapter, error);
                }
                return Some(AnchoredPosition::in_chapter(
                    chapter,
                    found.as_deref(),
                    fragment,
                ));
            }
        };
        Some(AnchoredPosition::in_chapter(chapter, anchors, fragment))
    }

    /// 行き先の章が読めなかったことを控える。章ごとに 1 度だけ呼ばれる。
    fn note_unread(&mut self, chapter_index: usize, error: Error) {
        if is_retryable_read(&error) {
            self.failed.get_or_insert(error.in_chapter(chapter_index));
        } else {
            let at = self
                .tree
                .unread
                .partition_point(|unread| unread.chapter_index < chapter_index);
            self.tree
                .unread
                .insert(at, UnreadChapter::new(chapter_index, error));
        }
    }

    /// `id` の要素の鎖で節になる要素（根の側から）を `path_of` に置く。
    fn path(&mut self, id: ElemId) {
        if self.path_of.as_ref().is_some_and(|(of, _)| *of == id) {
            return;
        }
        let mut path = self.path_of.take().map_or_else(Vec::new, |(_, p)| p);
        path.clear();
        let mut chain = std::mem::take(&mut self.chain);
        chain.clear();
        let mut at = Some(id);
        while let Some(i) = at {
            chain.push(i);
            at = self.tree.parsed.elems.parent(i);
        }
        for &i in chain.iter().rev() {
            let plain_table = self.inherited(i).plain_table;
            let Some(number) = self.tree.parsed.elems.number(i) else {
                continue;
            };
            let Some(role) = role_of(self.tree.parsed.elems.get(i), plain_table) else {
                continue;
            };
            if number > max_element_number() {
                self.tree.truncated = true;
                continue;
            }
            // 1 つの要素が 2 行を持つことがある（`poster` の絵を置いた `video`）。節は 1 つ。
            if path.last().is_some_and(|outer| outer.0 == number) {
                continue;
            }
            path.push((number, i, role));
        }
        self.chain = chain;
        self.path_of = Some((id, path));
    }

    fn push(&mut self, node: Node) -> Option<u32> {
        if self.tree.nodes.len() >= MAX_NODES {
            self.tree.truncated = true;
            return None;
        }
        let at = self.tree.nodes.len() as u32;
        let mut node = node;
        node.parent = self.open.last().map_or(0, |o| o.node);
        let last = match self.open.last_mut() {
            Some(open) => &mut open.last_child,
            None => &mut self.root_last_child,
        };
        node.prev_sibling = std::mem::replace(last, at);
        node.end = at + 1;
        self.tree.nodes.push(node);
        Some(at)
    }

    /// 開いている節を `depth` 個まで閉じる。
    fn close_to(&mut self, depth: usize) {
        while self.open.len() > depth {
            let open = self.open.pop().expect("checked");
            let end = self.tree.nodes.len() as u32;
            if end == open.node + 1
                && drops_when_empty(self.tree.nodes[open.node as usize].role)
                && (self.items.is_empty() || !self.has_marker(open.node))
            {
                let node = self.tree.nodes.pop().expect("checked");
                if node.rare < BARE && node.rare as usize + 1 == self.tree.rare.len() {
                    self.tree.rare.pop();
                }
                match self.open.last_mut() {
                    Some(open) => open.last_child = node.prev_sibling,
                    None => self.root_last_child = node.prev_sibling,
                }
                continue;
            }
            let node = &mut self.tree.nodes[open.node as usize];
            node.end = end;
            let (parent, last) = (node.parent, node.end_char);
            let parent = &mut self.tree.nodes[parent as usize];
            parent.end_char = parent.end_char.max(last);
        }
    }

    /// 画面に行頭の印の出る項目の節か。
    #[cold]
    #[inline(never)]
    fn has_marker(&self, node: u32) -> bool {
        let node = &self.tree.nodes[node as usize];
        node.role == A11yRole::ListItem
            && self
                .tree
                .elem_of(node.rare)
                .and_then(|elem| self.items.get(&elem.index()))
                .is_some_and(|item| item.marker.is_some())
    }

    /// 音声・映像の要素 `elem` の直下の `source`。最初に呼ばれたときに、要素の表を 1 回だけ読む。
    /// 同じ要素を開き直すと、並びを分け持つ。
    fn sources_of(&mut self, elem: ElemId) -> Option<Arc<[A11yMediaSource]>> {
        let elems = &self.tree.parsed.elems;
        let href = self.href;
        let by_parent = self.sources.get_or_insert_with(|| {
            let base = elems.base.as_deref();
            let mut found: HashMap<u32, Vec<A11yMediaSource>> = HashMap::new();
            for row in elems.rows_in_order() {
                let source = elems.get(row);
                if source.tag != "source" {
                    continue;
                }
                let parent = elems.parent(row).and_then(|p| elems.number(p));
                let src = media_source_of(source, |src| resolve_url(href, base, src, false))
                    .filter(|_| source.full_src().is_some_and(|src| !src.trim().is_empty()));
                let (Some(parent), Some(src)) = (parent, src.filter(|src| !src.is_empty())) else {
                    continue;
                };
                found.entry(parent).or_default().push(A11yMediaSource {
                    src,
                    media_type: source.attr("type").map(Into::into),
                    media: source.attr("media").map(Into::into),
                });
            }
            found
                .into_iter()
                .map(|(parent, list)| (parent, list.into()))
                .collect()
        });
        by_parent.get(&elems.number(elem)?).cloned()
    }

    /// 字の無い塊に書かれた、場所を指す先の要素の節を開く。
    fn place(&mut self, elem: ElemId, at: u32) {
        let inherited = self.inherited(elem);
        let shown = match &mut self.styles {
            Some(styles) => styles.element(&self.tree.parsed.elems, elem),
            None => Shown::Yes,
        };
        if !self.left_out(inherited, shown) {
            self.open_path(elem, at);
        }
    }

    /// `id` の要素の鎖に合わせて、入れ物の節を開き直す。`at` は、新しく開く節の始まる位置。
    fn open_path(&mut self, id: ElemId, at: u32) {
        self.path(id);
        // 節を開く間だけ借り出し、最後に戻す。
        let (of, path) = self.path_of.take().expect("set by path");
        match self.within {
            Some((depth, outer)) => self.open_within(&path, depth, outer, at),
            None => {
                let same = self
                    .open
                    .iter()
                    .zip(&path)
                    .take_while(|(o, p)| o.number == p.0)
                    .count();
                self.close_to(same);
                self.open_nodes(&path, same, at);
            }
        }
        self.path_of = Some((of, path));
    }

    /// ルビの中で、`path` のルビより下の節を開き直す。`depth` はルビの `open` の深さ、`outer` は
    /// `path` のうちルビの外の節の数。
    fn open_within(
        &mut self,
        path: &[(u32, ElemId, A11yRole)],
        depth: usize,
        outer: usize,
        at: u32,
    ) {
        let outer = outer.min(path.len());
        let same = self.open[depth + 1..]
            .iter()
            .zip(&path[outer..])
            .take_while(|(o, p)| o.number == p.0)
            .count();
        self.close_to(depth + 1 + same);
        self.open_nodes(path, outer + same, at);
    }

    /// `path` の `from` 番目から後の節を開く。
    fn open_nodes(&mut self, path: &[(u32, ElemId, A11yRole)], from: usize, at: u32) {
        for &(number, elem_id, role) in &path[from..] {
            let at_number = number as usize;
            if self.pieces.len() <= at_number {
                self.pieces.resize(at_number + 1, (0, NONE));
            }
            let (count, earlier) = self.pieces[at_number];
            // 中で塊が分かれる要素は、何度も開き直す。名前と行き先は、前の節と同じ文字列を分け持つ。
            // 前の節が空で消えていたら、解き直す。
            let shared = (count > 0)
                .then(|| self.tree.nodes.get(earlier as usize))
                .flatten()
                .filter(|node| node.id.kind() == KIND_ELEMENT)
                .and_then(|node| self.tree.rare.get(node.rare as usize))
                .filter(|rare| rare.elem == Some(elem_id))
                .map(|rare| {
                    (
                        rare.label.clone(),
                        rare.media_source.clone(),
                        rare.link.clone(),
                    )
                });
            let reused = shared.is_some();
            let sources = if matches!(role, A11yRole::Audio | A11yRole::Video) {
                self.sources_of(elem_id)
            } else {
                None
            };
            let (label, media_source, link) = shared.unwrap_or_else(|| {
                let elem = self.tree.parsed.elems.get(elem_id);
                let base = self.tree.parsed.elems.base.as_deref();
                let target = |url: &str, link: bool| resolve_url(self.href, base, url, link);
                let label = aria_label(elem)
                    .or_else(|| elem.attr("title"))
                    .map(|value| Arc::from(label_text(value)));
                let media_source = matches!(role, A11yRole::Audio | A11yRole::Video)
                    .then(|| match elem.full_src() {
                        Some(_) => media_source_of(elem, |src| target(src, false)),
                        // 要素に `src` が無ければ、画面を問わない最初の `source`。
                        None => sources
                            .as_deref()?
                            .iter()
                            .find(|source| source.media.is_none())
                            .map(|source| source.src.clone()),
                    })
                    .flatten();
                let link = matches!(role, A11yRole::Link | A11yRole::NoteRef)
                    .then(|| elem.href().map(|h| target(h, true)))
                    .flatten()
                    .filter(|link| !link.is_empty())
                    .map(Arc::from);
                (label, media_source, link)
            });
            let target = link.as_deref().and_then(|link| self.target(link));
            let elem = self.tree.parsed.elems.get(elem_id);
            let level = match role {
                A11yRole::Heading => elem
                    .tag
                    .chars()
                    .last()
                    .and_then(|c| c.to_digit(10))
                    .unwrap_or(2) as u8,
                A11yRole::List | A11yRole::ListItem => {
                    let lists = path
                        .iter()
                        .take_while(|p| p.1 != elem_id)
                        .filter(|p| p.2 == A11yRole::List)
                        .count();
                    let own = usize::from(role == A11yRole::List);
                    u8::try_from(lists + own).unwrap_or(u8::MAX)
                }
                _ => 0,
            };
            let inherited = self.inherited(elem_id);
            let lang = inherited.lang;
            let removed = self.styles.as_mut().is_some_and(|styles| {
                styles.element(&self.tree.parsed.elems, elem_id) == Shown::Removed
            });
            let hidden = inherited.hidden || inherited.aria_hidden || removed;
            let piece = &mut self.pieces[at_number].0;
            if *piece > 0xffff {
                self.tree.truncated = true;
                continue;
            }
            let key = (u64::from(number) << 16) | u64::from(*piece);
            *piece += 1;
            let rare = self.tree.keep_rare(Rare {
                label,
                link,
                media_source,
                elem: Some(elem_id),
                level,
                target,
                ..Rare::default()
            });
            let node = Node {
                id: A11yNodeId::new(self.tree.chapter_index, KIND_ELEMENT, key),
                parent: 0,
                end: 0,
                prev_sibling: NONE,
                start_char: at,
                end_char: at,
                rare,
                lang,
                styles: A11yStyles::default(),
                role,
                direction: inherited.direction,
                hidden,
            };
            if let Some(node) = self.push(node) {
                if !reused {
                    self.pieces[at_number].1 = node;
                }
                if let Some(sources) = sources {
                    self.tree.media_sources.push((node, sources));
                }
                self.open.push(Open {
                    number,
                    node,
                    last_child: NONE,
                });
            }
        }
    }

    /// ルビの読みが画面に出るか。読みの区切りが 1 つでも出れば、出る。
    fn reading_drawn(&mut self, inline: &Inline) -> bool {
        if !self.ruby_visible {
            return false;
        }
        let (Inline::Ruby { runs, .. }, Some(styles)) = (inline, self.styles.as_mut()) else {
            return true;
        };
        let elems = &self.tree.parsed.elems;
        let mut drawn = |elem| !self.replaced && styles.element(elems, elem) == Shown::Yes;
        match runs.reading() {
            Some(elem) => drawn(elem),
            None if runs.rt().is_empty() => drawn(inline.elem()),
            None => runs.rt().iter().any(|run| drawn(run.ctx.elem)),
        }
    }

    /// ルビの読みを持つ欄。
    fn ruby_rare(&mut self, inline: &Inline, range: TextRange) -> Rare {
        let reading = ruby_reading_of(inline, self.tree.chapter_index, range)
            .map(|r| r.reading.into_boxed_str());
        let reading_hidden = reading.is_some() && !self.reading_drawn(inline);
        Rare {
            reading,
            reading_hidden,
            ..Rare::default()
        }
    }

    /// 字の節を足す。直前の字の節に続けられれば、伸ばす。
    fn text_leaf(&mut self, from: u32, to: u32, inherited: Inherited, hidden: bool) {
        if !self.join_text(from, to, inherited, hidden) {
            self.leaf(
                A11yRole::Text,
                (from, to),
                inherited,
                hidden,
                Rare::default(),
            );
        }
    }

    /// ルビの節。親の字の全部が同じ節と印の中なら葉にする。途中で変わるなら、ルビを入れ物にして、
    /// 字の節（リンクの中の字は `Link` の下）を並べる。
    fn ruby(&mut self, inline: &Inline, range: TextRange) {
        let (from, to) = (range.start().get() as u32, range.end().get() as u32);
        if from >= to {
            let id = inline.elem();
            let inherited = self.inherited(id);
            let shown = self.shown(inline);
            if !self.left_out(inherited, shown) {
                self.open_path(id, from);
            }
            self.place_ruby_pieces(u32::MAX);
            return;
        }
        // ほとんどのルビは、親の字の途中で要素も行も変わらない。区切りを集めずに葉にする。
        if matches!(inline, Inline::Ruby { runs, .. }
            if runs.base().is_empty() && runs.breaks().is_empty())
            && !self.ruby_piece_inside(from, to)
        {
            let id = inline.elem();
            let inherited = self.inherited(id);
            let shown = self.shown(inline);
            if self.left_out(inherited, shown) {
                self.drop_range(from, to);
                return;
            }
            self.place_ruby_pieces(from);
            self.open_path(id, from);
            let rare = self.ruby_rare(inline, range);
            let hidden = inherited.hidden || inherited.aria_hidden || shown != Shown::Yes;
            self.leaf(A11yRole::Ruby, (from, to), inherited, hidden, rare);
            self.place_ruby_pieces(u32::MAX);
            return;
        }
        // 区切りごとの（範囲、節になる鎖、受け継ぐもの、隠れ、改行か）。落とす区切りと空の区切りは
        // 除く。親の字の中の `br` は、本文の `br` と同じ節にするので、字の区切りと分ける。
        let mut parts: Vec<(u32, u32, Path, Inherited, bool, bool)> = Vec::new();
        let breaks = ruby_breaks(inline, from);
        let mut ahead = breaks.iter().copied().peekable();
        let mut dropped = false;
        for piece in inline.pieces(range) {
            let (start, end) = (
                piece.range.start().get() as u32,
                piece.range.end().get() as u32,
            );
            let Some(ctx) = piece.ctx else { continue };
            let mut at = start;
            while let Some((br, elem)) = ahead.next_if(|b| b.0 < end) {
                dropped |= self.ruby_part(&mut parts, (at, br), ctx.elem, ctx.elem);
                self.ruby_part(&mut parts, (br, br + 1), elem, ctx.elem);
                at = br + 1;
            }
            dropped |= self.ruby_part(&mut parts, (at, end), ctx.elem, ctx.elem);
        }
        let Some(first) = parts.first() else { return };
        let common = parts.iter().fold(first.2.len(), |n, part| {
            let same = first.2.iter().zip(&part.2).take(n);
            same.take_while(|(a, b)| a.0 == b.0).count()
        });
        let outer = first.2[..common].to_vec();
        let start = first.0;
        let end = parts.last().expect("not empty").1;
        let same = self
            .open
            .iter()
            .zip(&outer)
            .take_while(|(o, p)| o.number == p.0)
            .count();
        self.close_to(same);
        self.open_nodes(&outer, same, start);
        let mut rare = self.ruby_rare(inline, range);
        // 親の字が落ちて `br` と空白だけが残るルビは、画面と読み上げに合わせて読みを持たない。
        let blank = |from, to| self.tree.text(from, to).chars().all(char::is_whitespace);
        if dropped && parts.iter().all(|part| part.5 || blank(part.0, part.1)) {
            (rare.reading, rare.reading_hidden) = (None, false);
        }
        if breaks.is_empty()
            && parts.len() == 1
            && parts[0].2.len() == common
            && !self.ruby_piece_inside(start, end)
        {
            let (inherited, hidden) = (parts[0].3, parts[0].4);
            self.place_ruby_pieces(start);
            self.leaf(A11yRole::Ruby, (start, end), inherited, hidden, rare);
            self.number_ruby(start, from);
            self.place_ruby_pieces(u32::MAX);
            return;
        }
        // ルビの要素そのものの印と言語。
        let own = self.inherited(inline.elem());
        let all_hidden = parts.iter().all(|part| part.4);
        self.leaf(A11yRole::Ruby, (start, end), own, all_hidden, rare);
        let Some(ruby) = self.tree.nodes.len().checked_sub(1) else {
            return;
        };
        if self.tree.nodes[ruby].role != A11yRole::Ruby {
            return;
        }
        self.number_ruby(start, from);
        // 中の節を並べる間、どの要素の番号とも重ならない番号で積む。
        let depth = self.open.len();
        self.open.push(Open {
            number: NONE,
            node: ruby as u32,
            last_child: NONE,
        });
        self.within = Some((depth, common));
        for (start, end, path, inherited, hidden, br) in &parts {
            self.place_ruby_pieces(*start);
            self.open_within(path, depth, common, *start);
            if *br {
                let range = (*start, *end);
                self.leaf(
                    A11yRole::LineBreak,
                    range,
                    *inherited,
                    *hidden,
                    Rare::default(),
                );
            } else {
                // 生成した字の位置で、字の節を分ける。
                let mut from = *start;
                while let Some(at) = self.next_ruby_piece().filter(|&at| at < *end) {
                    if at > from {
                        self.text_leaf(from, at, *inherited, *hidden);
                        from = at;
                    }
                    self.place_ruby_pieces(at);
                    self.open_within(path, depth, common, from);
                }
                self.text_leaf(from, *end, *inherited, *hidden);
            }
        }
        self.place_ruby_pieces(u32::MAX);
        self.within = None;
        self.close_to(depth);
    }

    /// 親の字の中ほど（`from` より後ろで `to` より前）に置く生成した字があるか。あるルビは、
    /// 字の節を分けるので、葉にまとめられない。
    fn ruby_piece_inside(&self, from: u32, to: u32) -> bool {
        self.ruby_pieces.iter().any(|p| match p {
            Piece::Text { at, .. } | Piece::Picture { at, .. } => from < *at && *at < to,
            _ => false,
        })
    }

    /// 次に置くルビの中の生成した字の位置。
    fn next_ruby_piece(&self) -> Option<u32> {
        match self.ruby_pieces.first()? {
            Piece::Text { at, .. } | Piece::Picture { at, .. } => Some(*at),
            _ => None,
        }
    }

    /// ルビの中の生成した字のうち、位置が `upto` 以下の物を置く。
    fn place_ruby_pieces(&mut self, upto: u32) {
        if self.ruby_pieces.is_empty() {
            return;
        }
        let due = self
            .ruby_pieces
            .iter()
            .take_while(|p| match p {
                Piece::Text { at, .. } | Piece::Picture { at, .. } => *at <= upto,
                _ => true,
            })
            .count();
        let pieces: Vec<Piece> = self.ruby_pieces.drain(..due).collect();
        for piece in pieces {
            self.piece(piece);
        }
    }

    /// いま足したルビの節（`start` 字目から）の番号を、親の字の頭 `from` から作る。頭の区切りが
    /// CSS で落ちても、本だけの木と番号が同じになる。
    fn number_ruby(&mut self, start: u32, from: u32) {
        let chapter = self.tree.chapter_index;
        if let Some(node) = self.tree.nodes.last_mut() {
            if start != from && node.role == A11yRole::Ruby && node.start_char == start {
                node.id = A11yNodeId::new(chapter, KIND_LEAF, u64::from(from));
            }
        }
    }

    /// ルビの区切りを 1 つ `parts` に足す。`elem` は隠れと受け継ぐものを決める要素（字なら
    /// その区切り、改行なら `br`）、`at` は節を置く鎖の要素。落とす区切りは、範囲を控えて
    /// `true` を返す。
    fn ruby_part(
        &mut self,
        parts: &mut Vec<(u32, u32, Path, Inherited, bool, bool)>,
        (start, end): (u32, u32),
        elem: ElemId,
        at: ElemId,
    ) -> bool {
        if start >= end {
            return false;
        }
        let inherited = self.inherited(elem);
        let shown = match &mut self.styles {
            Some(_) if self.replaced => Shown::Removed,
            Some(styles) => styles.element(&self.tree.parsed.elems, elem),
            None => Shown::Yes,
        };
        if self.left_out(inherited, shown) {
            self.drop_range(start, end);
            return true;
        }
        let hidden = inherited.hidden || inherited.aria_hidden || shown != Shown::Yes;
        let br = elem != at;
        self.path(at);
        let path = &self.path_of.as_ref().expect("set by path").1;
        match parts.last_mut() {
            // 前の区切りに続くなら、鎖を写さない。
            Some(last)
                if !br
                    && !last.5
                    && last.1 == start
                    && &last.2 == path
                    && last.3 == inherited
                    && last.4 == hidden =>
            {
                last.1 = end;
            }
            _ => parts.push((start, end, path.clone(), inherited, hidden, br)),
        }
        false
    }

    /// いま開いている節の下に、葉を足す。
    fn leaf(
        &mut self,
        role: A11yRole,
        (from, to): (u32, u32),
        inherited: Inherited,
        hidden: bool,
        rare: Rare,
    ) {
        let kind = match role {
            A11yRole::Text => KIND_TEXT,
            A11yRole::LineBreak => KIND_BREAK,
            _ => KIND_LEAF,
        };
        // 画像のように字の無い葉は、同じ位置に続くので、要素の番号も鍵に入れる。
        let number = rare.elem.and_then(|e| self.tree.parsed.elems.number(e));
        let key = match (kind, number) {
            (KIND_LEAF, Some(n)) if from == to => (1 << 35) | u64::from(n),
            _ => u64::from(from),
        };
        let rare_at = self.tree.keep_rare(rare);
        let node = Node {
            id: A11yNodeId::new(self.tree.chapter_index, kind, key),
            parent: 0,
            end: 0,
            prev_sibling: NONE,
            start_char: from,
            end_char: to,
            rare: rare_at,
            lang: inherited.lang,
            styles: inherited.styles,
            role,
            direction: inherited.direction,
            hidden,
        };
        if self.push(node).is_some() {
            let parent = self.open.last().map_or(0, |o| o.node);
            let parent = &mut self.tree.nodes[parent as usize];
            parent.end_char = parent.end_char.max(to);
        }
    }

    /// 直前の葉が同じ字の節で、すぐ続くなら、つなぐ。
    fn join_text(&mut self, from: u32, to: u32, inherited: Inherited, hidden: bool) -> bool {
        let parent = self.open.last().map_or(0, |o| o.node);
        let Some(last) = self.tree.nodes.len().checked_sub(1) else {
            return false;
        };
        let node = &mut self.tree.nodes[last];
        let joins = node.role == A11yRole::Text
            && node.parent == parent
            && node.end_char == from
            && node.styles == inherited.styles
            && node.lang == inherited.lang
            && node.direction == inherited.direction
            && node.hidden == hidden;
        if joins {
            node.end_char = to;
            let parent = &mut self.tree.nodes[parent as usize];
            parent.end_char = parent.end_char.max(to);
        }
        joins
    }

    /// 生成した字の 1 つ分を木に入れる。真なら、次の行内の字は画面に出ない。
    fn piece(&mut self, piece: Piece) -> bool {
        match piece {
            Piece::Replaced => return true,
            Piece::Item {
                elem,
                at,
                marker,
                number,
                alt,
            } => {
                // 印は中身が隠れていても画面に出るので、項目の節を開いて残す。
                if marker.is_some() {
                    let inherited = self.inherited(elem);
                    let shown = match &mut self.styles {
                        Some(styles) => styles.element(&self.tree.parsed.elems, elem),
                        None => Shown::Yes,
                    };
                    if !self.left_out(inherited, shown) {
                        self.open_path(elem, at);
                    }
                }
                let item = self.items.entry(elem.index()).or_default();
                if marker.is_some() {
                    item.marker = marker;
                    item.alt = alt;
                }
                item.number = item.number.or(number);
            }
            Piece::Text {
                elem,
                at,
                text,
                alt,
                invisible,
            } => self.generated_leaf(
                A11yRole::GeneratedText,
                elem,
                at,
                Some(text),
                alt,
                invisible,
            ),
            Piece::Picture {
                elem,
                at,
                alt,
                invisible,
            } => self.generated_leaf(A11yRole::Image, elem, at, None, alt, invisible),
        }
        false
    }

    /// `elem` の節の下に、生成した字か絵の葉を足す。
    fn generated_leaf(
        &mut self,
        role: A11yRole,
        elem: ElemId,
        at: u32,
        text: Option<Span>,
        alt: Option<Span>,
        invisible: bool,
    ) {
        let inherited = self.inherited(elem);
        let mut shown = match &mut self.styles {
            Some(styles) => styles.element(&self.tree.parsed.elems, elem),
            None => Shown::Yes,
        };
        if invisible && shown == Shown::Yes {
            shown = Shown::Invisible;
        }
        if self.left_out(inherited, shown) {
            return;
        }
        // 番号は、通し番号を持ついちばん近い行の物（閉じのかぎの行は持たない）。
        let elems = &self.tree.parsed.elems;
        let mut row = Some(elem);
        let number = loop {
            let Some(at_row) = row else {
                return;
            };
            if let Some(number) = elems.number(at_row) {
                break number;
            }
            row = elems.parent(at_row);
        };
        if number > max_element_number() {
            self.tree.truncated = true;
            return;
        }
        self.open_path(elem, at);
        let at_number = number as usize;
        if self.generated.len() <= at_number {
            self.generated.resize(at_number + 1, 0);
        }
        let piece = &mut self.generated[at_number];
        if *piece > 0xffff {
            self.tree.truncated = true;
            return;
        }
        let key = (u64::from(number) << 16) | u64::from(*piece);
        *piece += 1;
        let span = self.tree.spans.len() as u32;
        // 代わりの文は、名前と同じ長さで切る。
        if let Some((from, to)) = alt {
            let alt = &self.tree.generated_text[from as usize..to as usize];
            let end = alt
                .char_indices()
                .nth(MAX_LABEL_CHARS)
                .map_or(to, |(end, _)| from + end as u32);
            self.tree.span_labels.push((span, (from, end)));
        }
        self.tree.spans.push(text.unwrap_or_default());
        let rare_at = SPAN | span;
        let node = Node {
            id: A11yNodeId::new(self.tree.chapter_index, KIND_GENERATED, key),
            parent: 0,
            end: 0,
            prev_sibling: NONE,
            start_char: at,
            end_char: at,
            rare: rare_at,
            lang: inherited.lang,
            styles: inherited.styles,
            role,
            direction: inherited.direction,
            hidden: inherited.hidden || inherited.aria_hidden || shown != Shown::Yes,
        };
        self.push(node);
    }

    /// `index` 番目の塊の行内を、生成した字と一緒に順に足す。
    #[cold]
    #[inline(never)]
    fn block_with_pieces(
        &mut self,
        pieces: &mut std::iter::Peekable<impl Iterator<Item = Generated>>,
        index: usize,
        inlines: Vec<(&Inline, TextRange)>,
        blank: bool,
    ) {
        let count = inlines.len();
        for (at, (inline, range)) in inlines.into_iter().enumerate() {
            let mut replaced = false;
            while let Some(next) =
                pieces.next_if(|g| (g.block as usize, g.inline as usize) <= (index, at))
            {
                if next.in_ruby {
                    self.ruby_pieces.push(next.piece);
                } else {
                    replaced |= self.piece(next.piece);
                }
            }
            if replaced {
                self.drop_range(range.start().get() as u32, range.end().get() as u32);
            } else {
                self.inline(inline, range, blank);
            }
            // ルビが木に入らなくても、中の生成した字は自分の隠れで決める。
            self.place_ruby_pieces(u32::MAX);
        }
        while let Some(next) =
            pieces.next_if(|g| (g.block as usize, g.inline as usize) <= (index, count))
        {
            self.piece(next.piece);
        }
    }

    fn inline(&mut self, inline: &Inline, range: TextRange, is_blank: bool) {
        let (from, to) = (range.start().get() as u32, range.end().get() as u32);
        if matches!(inline, Inline::Ruby { .. }) {
            self.ruby(inline, range);
            return;
        }
        let id = inline.elem();
        let inherited = self.inherited(id);
        let shown = self.shown(inline);
        let hidden = inherited.hidden || inherited.aria_hidden || shown != Shown::Yes;
        if self.left_out(inherited, shown) {
            // `visibility: hidden` のセルは、列の番号を保つために中身の無いセルとして残す。
            let kept_cell = shown == Shown::Invisible
                && !self.left_out(inherited, Shown::Yes)
                && matches!(inline, Inline::CellEnd { .. });
            if !kept_cell {
                self.drop_range(from, to);
                return;
            }
        }
        match inline {
            Inline::Text { .. } => {
                // 空の字は節にしないが、要素（`hr`・空の段落）の節は開く。
                self.open_path(id, from);
                if from < to && !is_blank && !self.join_text(from, to, inherited, hidden) {
                    self.leaf(
                        A11yRole::Text,
                        (from, to),
                        inherited,
                        hidden,
                        Rare::default(),
                    );
                }
            }
            // 上で分けている。
            Inline::Ruby { .. } => {}
            Inline::Image { alt, .. } => {
                let elem = self.tree.parsed.elems.get(id);
                // `alt=""` は飾り。`alt` が無い画像は、名前の無い画像として残す。画像だけの
                // リンクは行き先があるので、リンクの節は開く。
                if alt.is_empty() && elem.attr("alt") == Some("") && aria_label(elem).is_none() {
                    self.open_path(id, from);
                    return;
                }
                let label = aria_label(elem)
                    .or((!alt.is_empty()).then_some(alt.as_str()))
                    .or_else(|| elem.attr("title"))
                    .map(|value| Arc::from(label_text(value)));
                let rare = Rare {
                    label,
                    elem: Some(id),
                    ..Rare::default()
                };
                self.open_path(id, from);
                self.leaf(A11yRole::Image, (from, to), inherited, hidden, rare);
            }
            Inline::Svg { markup, .. } => {
                self.open_path(id, from);
                let elem = self.tree.parsed.elems.get(id);
                let rare = Rare {
                    label: svg_name(aria_label(elem), markup).map(Arc::from),
                    elem: Some(id),
                    ..Rare::default()
                };
                self.leaf(A11yRole::Image, (from, to), inherited, hidden, rare);
            }
            Inline::Math { markup, .. } => {
                self.open_path(id, from);
                let rare = Rare {
                    math_markup: Some(markup.as_str().into()),
                    elem: Some(id),
                    ..Rare::default()
                };
                self.leaf(A11yRole::Math, (from, to), inherited, hidden, rare);
            }
            Inline::Break { .. } => {
                self.open_path(id, from);
                self.leaf(
                    A11yRole::LineBreak,
                    (from, to),
                    inherited,
                    hidden,
                    Rare::default(),
                );
            }
            Inline::CellEnd { .. } => {
                // セルの終わりの 1 字は、セルの範囲に入る。
                self.open_path(id, from);
                if let Some(open) = self.open.last() {
                    let node = &mut self.tree.nodes[open.node as usize];
                    node.end_char = node.end_char.max(to);
                    node.hidden |= hidden;
                }
            }
        }
    }
}

/// 並びの項目の、位置と表示の番号を決める。
fn number_items(tree: &mut A11yTree) {
    for list in 0..tree.nodes.len() as u32 {
        if tree.nodes[list as usize].role != A11yRole::List {
            continue;
        }
        let at = A11yNode { tree, at: list };
        let items: Vec<u32> = at
            .children()
            .filter(|c| c.role() == A11yRole::ListItem)
            .map(|c| c.at)
            .collect();
        let size = items.len() as u32;
        let elem = at.elem();
        let ordered = elem.is_some_and(|e| e.tag == "ol");
        let reversed = elem.is_some_and(|e| e.attr("reversed").is_some());
        let step = if reversed { -1 } else { 1 };
        let mut next = elem
            .and_then(|e| e.attr("start"))
            .and_then(|v| v.trim().parse::<i32>().ok())
            .unwrap_or(if reversed { size as i32 } else { 1 });
        let numbers: Vec<Option<i32>> = items
            .iter()
            .map(|&item| {
                if !ordered {
                    return None;
                }
                let value = A11yNode { tree, at: item }
                    .elem()
                    .and_then(|e| e.attr("value"))
                    .and_then(|v| v.trim().parse::<i32>().ok());
                let number = value.unwrap_or(next);
                next = number.saturating_add(step);
                Some(number)
            })
            .collect();
        for (i, (&item, ordinal)) in items.iter().zip(numbers).enumerate() {
            if let Some(rare) = tree.rare_mut(item) {
                rare.set = Some((i as u32 + 1, size));
                rare.ordinal = ordinal;
            }
        }
    }
}

/// 項目（`li`）の節に写す、組版が数えた物。
#[derive(Default)]
struct ItemMark {
    marker: Option<Span>,
    number: Option<i64>,
    /// 印の `content` の代わりの文。
    alt: Option<Span>,
}

/// 組版が数えた印と番号を、項目の節に写す。番号は `ol` の項目の分だけを置き換える。
fn mark_items(tree: &mut A11yTree, mut items: HashMap<usize, ItemMark>) {
    if items.is_empty() {
        return;
    }
    for at in 0..tree.nodes.len() as u32 {
        let node = &tree.nodes[at as usize];
        if node.role != A11yRole::ListItem {
            continue;
        }
        let elem = tree.elem_of(node.rare);
        let Some(item) = elem.and_then(|e| items.remove(&e.index())) else {
            continue;
        };
        let text = std::mem::take(&mut tree.generated_text);
        let alt = item.alt;
        let Some(rare) = tree.rare_mut(at) else {
            tree.generated_text = text;
            continue;
        };
        rare.reading = item
            .marker
            .map(|(from, to)| text[from as usize..to as usize].into());
        if let (Some(ordinal), Some(number)) = (rare.ordinal.as_mut(), item.number) {
            *ordinal = i32::try_from(number).unwrap_or(*ordinal);
        }
        tree.generated_text = text;
        if let Some(alt) = alt {
            let alt = label_of(&tree.generated_text[alt.0 as usize..alt.1 as usize]);
            tree.marker_labels.push((at, alt));
        }
    }
}

/// 参照から作った名前と説明を、その要素の節に写す。
fn apply_names(tree: &mut A11yTree, referenced: &HashMap<u32, Referenced>) {
    if referenced.is_empty() {
        return;
    }
    for at in 0..tree.nodes.len() as u32 {
        let elem = tree.elem_of(tree.nodes[at as usize].rare);
        let Some(found) = elem
            .and_then(|e| tree.parsed.elems.number(e))
            .and_then(|number| referenced.get(&number))
        else {
            continue;
        };
        if let Some(name) = &found.name {
            if let Some(rare) = tree.rare_mut(at) {
                rare.label = Some(name.clone());
            }
        }
        if let Some(description) = &found.description {
            tree.descriptions.push((at, description.clone()));
        }
    }
}

/// 表ごとに、セルの行と列と見出しを決める。数え方は組版と同じ `place_in_grid`。
fn lay_out_tables(tree: &mut A11yTree) {
    for table in 0..tree.nodes.len() as u32 {
        if tree.nodes[table as usize].role != A11yRole::Table {
            continue;
        }
        let at = A11yNode { tree, at: table };
        // 中の表の行は、その表のもの。
        let mut row_nodes: Vec<u32> = Vec::new();
        let mut rows: Vec<Vec<u32>> = Vec::new();
        let mut next = at.at + 1;
        let end = tree.nodes[table as usize].end;
        while next < end {
            let node = &tree.nodes[next as usize];
            match node.role {
                A11yRole::Row => {
                    let cells = A11yNode { tree, at: next }
                        .children()
                        .filter(|c| is_cell(c.role()))
                        .map(|c| c.at)
                        .collect();
                    rows.push(cells);
                    row_nodes.push(next);
                    next = node.end;
                }
                A11yRole::Table => next = node.end,
                _ => next += 1,
            }
        }
        // 行の集まりは `tr` の親（`thead`・`tbody`・`tfoot`、直接置いた行は表）。
        let left = rows_left(row_nodes.iter().map(|&row| {
            let id = tree.elem_of(tree.nodes[row as usize].rare);
            (0, id.and_then(|id| tree.parsed.elems.parent(id)))
        }));
        let mut budget = crate::layout::MAX_TABLE_SLOTS;
        let spans: Vec<Vec<(usize, usize)>> = rows
            .iter()
            .zip(left)
            .map(|(cells, left)| {
                cells
                    .iter()
                    .map(|&c| {
                        let elem = A11yNode { tree, at: c }.elem();
                        let (colspan, rowspan) = elem.map_or((1, 1), |e| (e.colspan, e.rowspan));
                        let colspan = usize::from(colspan.max(1));
                        let rowspan = clip_rowspan(usize::from(rowspan), left);
                        (colspan, within_budget(&mut budget, colspan, rowspan))
                    })
                    .collect()
            })
            .collect();
        let grid = place_in_grid(
            spans.iter().map(|row| row.iter().copied()),
            crate::layout::MAX_TABLE_SLOTS,
        );
        let row_count = rows.len() as u32;
        let cells: Vec<u32> = rows.into_iter().flatten().collect();
        let mut placed: Vec<CellData> = grid
            .cells
            .iter()
            .zip(spans.into_iter().flatten())
            .map(|(&(row, column), (column_span, row_span))| CellData {
                row: row as u32,
                column: column as u32,
                row_span: row_span as u32,
                column_span: column_span as u32,
                ..CellData::default()
            })
            .collect();
        let columns = grid.columns;
        let lines = settle_headers(tree, &cells, &mut placed, row_count as usize, columns);
        find_headers(tree, &cells, &mut placed, &lines);
        let lines: Vec<Vec<u32>> = lines
            .rows
            .iter()
            .map(|line| line.iter().map(|&i| cells[i]).collect())
            .collect();
        for (&cell, data) in cells.iter().zip(placed) {
            if let Some(rare) = tree.rare_mut(cell) {
                rare.cell = Some(Box::new(data));
            }
        }
        for (row, &node) in row_nodes.iter().enumerate() {
            if let Some(rare) = tree.rare_mut(node) {
                rare.row_index = Some(row as u32);
            }
        }
        let index = tree.tables.len() as u32;
        if let Some(rare) = tree.rare_mut(table) {
            rare.table = Some(index);
            tree.tables.push(TableData {
                rows: row_count,
                columns: columns as u32,
                cells,
                lines,
            });
        }
    }
}

/// 列ごとと行ごとの、そこを覆うセル（`cells` の番号）。列は行の順、行は列の順。
struct Lines {
    columns: Vec<Vec<usize>>,
    rows: Vec<Vec<usize>>,
}

/// 升目を置いた後に、`scope` の無い `th` の役割を決める（HTML の決まり）。覆う行に `td` が
/// 1 つも無ければ列の見出し、そうでなく覆う列に `td` が無ければ行の見出し、どちらでもなければ
/// ふつうのセル。
fn settle_headers(
    tree: &mut A11yTree,
    cells: &[u32],
    placed: &mut [CellData],
    row_count: usize,
    column_count: usize,
) -> Lines {
    let mut lines = Lines {
        columns: vec![Vec::new(); column_count],
        rows: vec![Vec::new(); row_count],
    };
    let (mut data_rows, mut data_columns) = (vec![false; row_count], vec![false; column_count]);
    for (i, data) in placed.iter().enumerate() {
        let columns = data.column as usize..(data.column + data.column_span) as usize;
        let rows = data.row as usize..(data.row + data.row_span) as usize;
        let is_data = tree.nodes[cells[i] as usize].role == A11yRole::Cell;
        for c in columns.filter(|&c| c < column_count) {
            lines.columns[c].push(i);
            data_columns[c] |= is_data;
        }
        for r in rows.filter(|&r| r < row_count) {
            lines.rows[r].push(i);
            data_rows[r] |= is_data;
        }
    }
    for line in &mut lines.rows {
        line.sort_by_key(|&i| placed[i].column);
    }
    for (i, data) in placed.iter().enumerate() {
        let node = cells[i];
        let is_auto = (A11yNode { tree, at: node })
            .elem()
            .is_some_and(|e| e.tag == "th" && header_scope(e).is_none());
        if !is_auto {
            continue;
        }
        let rows = data.row as usize..(data.row + data.row_span) as usize;
        let columns = data.column as usize..(data.column + data.column_span) as usize;
        let role = if !rows.clone().any(|r| data_rows.get(r) == Some(&true)) {
            A11yRole::ColumnHeader
        } else if !columns.clone().any(|c| data_columns.get(c) == Some(&true)) {
            A11yRole::RowHeader
        } else {
            A11yRole::Cell
        };
        tree.nodes[node as usize].role = role;
    }
    lines
}

fn is_cell(role: A11yRole) -> bool {
    matches!(
        role,
        A11yRole::Cell | A11yRole::ColumnHeader | A11yRole::RowHeader
    )
}

#[cfg(test)]
thread_local! {
    /// 見出し探しが見た見出しの数。テストが仕事の量を数える。
    static HEADER_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// HTML の決まりで、セルの見出しを決める。`headers` 属性があれば指す `id`、無ければ同じ列の上と
/// 同じ行の左の見出しのセル。
fn find_headers(tree: &mut A11yTree, cells: &[u32], placed: &mut [CellData], lines: &Lines) {
    let roles: Vec<A11yRole> = cells.iter().map(|&c| tree.nodes[c as usize].role).collect();
    let mut by_id: HashMap<&str, usize> = HashMap::new();
    for (i, &cell) in cells.iter().enumerate() {
        if let Some(id) = (A11yNode { tree, at: cell }).element_id() {
            by_id.entry(id).or_insert(i);
        }
    }
    let named: Vec<Option<&str>> = cells
        .iter()
        .map(|&at| {
            (A11yNode { tree, at })
                .elem()
                .and_then(|e| e.attr("headers"))
        })
        .collect();
    let mut found: Vec<(Vec<u32>, Vec<u32>)> = vec![Default::default(); cells.len()];
    let mut truncated = false;
    for (i, named) in named.iter().enumerate() {
        let Some(named) = named else {
            continue;
        };
        for &h in named.split_whitespace().filter_map(|id| by_id.get(id)) {
            let list = match roles[h] {
                A11yRole::RowHeader => &mut found[i].0,
                _ => &mut found[i].1,
            };
            if h != i {
                truncated |= !add_header(list, cells[h]);
            }
        }
    }
    let header: Vec<bool> = cells
        .iter()
        .map(|&at| {
            (A11yNode { tree, at })
                .elem()
                .is_some_and(|e| e.tag == "th")
        })
        .collect();
    let mut cut = false;
    for line in &lines.columns {
        cut |= scan_line(
            line,
            &header,
            |h| roles[h] == A11yRole::ColumnHeader,
            |h| (placed[h].column, placed[h].column_span),
            |i, h| {
                if named[i].is_none() {
                    truncated |= !add_header(&mut found[i].1, cells[h]);
                }
            },
        );
    }
    for line in &lines.rows {
        cut |= scan_line(
            line,
            &header,
            |h| roles[h] == A11yRole::RowHeader,
            |h| (placed[h].row, placed[h].row_span),
            |i, h| {
                if named[i].is_none() {
                    truncated |= !add_header(&mut found[i].0, cells[h]);
                }
            },
        );
    }
    for (data, (mut row_headers, mut column_headers)) in placed.iter_mut().zip(found) {
        row_headers.sort_unstable();
        column_headers.sort_unstable();
        data.row_headers = row_headers;
        data.column_headers = column_headers;
    }
    tree.truncated |= truncated || cut;
}

/// 見出しを足す。上限で入らなければ `false`。
fn add_header(list: &mut Vec<u32>, cell: u32) -> bool {
    if list.contains(&cell) {
        return true;
    }
    if list.len() == MAX_HEADERS {
        return false;
    }
    list.push(cell);
    true
}

/// 1 本の列（か行）を前から順に見て、セルごとに、前にある効く見出しを `emit` に渡す。HTML の
/// 決まりのとおり、データのセルを挟んで前にある、同じ幅の見出しは、後の見出しに隠れる。`wanted`
/// でない見出し（列を見るときの行の見出し）は、隠すだけで渡さない。1 つのセルの仕事は、残って
/// いる見出しの数（上限 `MAX_HEADERS` の 2 倍）まで。上限で見出しを落としたら `true`。
fn scan_line(
    line: &[usize],
    header: &[bool],
    wanted: impl Fn(usize) -> bool,
    key: impl Fn(usize) -> (u32, u32),
    mut emit: impl FnMut(usize, usize),
) -> bool {
    let mut cut = false;
    // 続いた見出し（後ろほど近い）と、その幅。データを挟んで前の効く見出し（前ほど近い）。
    let mut block: Vec<usize> = Vec::new();
    let mut widths: Vec<(u32, u32)> = Vec::new();
    let mut older: Vec<usize> = Vec::new();
    for &i in line {
        #[cfg(test)]
        HEADER_WORK.with(|w| w.set(w.get() + 1 + block.len() + widths.len() + older.len()));
        if header[i] {
            let own = key(i);
            for &h in block.iter().rev() {
                emit(i, h);
            }
            for &h in &older {
                if key(h) != own && !widths.contains(&key(h)) {
                    emit(i, h);
                }
            }
            if wanted(i) {
                if block.len() == MAX_HEADERS {
                    block.remove(0);
                    cut = true;
                }
                block.push(i);
            }
            if !widths.contains(&own) && widths.len() < MAX_HEADERS {
                widths.push(own);
            }
        } else {
            if !widths.is_empty() {
                older.retain(|&h| !widths.contains(&key(h)));
                older.splice(0..0, block.drain(..).rev());
                widths.clear();
                if older.len() > MAX_HEADERS {
                    older.truncate(MAX_HEADERS);
                    cut = true;
                }
            }
            for &h in &older {
                emit(i, h);
            }
        }
    }
    cut
}

/// 本だけから作る章の木。守りは呼ぶ側が持つ。
pub(crate) fn chapter_tree(book: &Book, chapter_index: usize) -> Result<A11yTree> {
    let chapter = book
        .chapter(chapter_index)
        .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "chapter index out of range"))?;
    let parsed = parse_chapter_numbered(&chapter.shared_xhtml()?, chapter.href());
    let chapter = A11yChapter {
        parsed,
        styles: None,
        rules_left_out: false,
        ruby_visible: true,
        generated: Collected::default(),
        limits: Vec::new(),
    };
    build(book, chapter, chapter_index, &A11yOptions::default())
}

#[cfg(test)]
pub(crate) fn accessibility_tree(book: &Book, chapter_index: usize) -> Option<A11yTree> {
    book.chapter(chapter_index)?.accessibility_tree().ok()
}

/// 設定で隠れるものを組版と同じ判定で落とした、章の木。
pub(crate) fn tree_for_screen(
    book: &Book,
    chapter_index: usize,
    settings: &LayoutSettings,
    shared: &RunShared,
    options: &A11yOptions,
) -> Result<A11yTree> {
    let chapter = chapter_for_a11y(book, chapter_index, settings, shared)?;
    build(book, chapter, chapter_index, options)
}

/// 要素ごとの字の始まりと終わり。節を作る輪で行内ごとに書き足す。`id` の無い章では空で、
/// 何もしない。
struct Spans(Vec<(u32, u32)>);

impl Spans {
    fn new(elems: &crate::html::ElemTable, has_ids: bool) -> Self {
        Self(if has_ids {
            vec![(u32::MAX, 0); elems.len()]
        } else {
            Vec::new()
        })
    }

    fn add(&mut self, elem: ElemId, start: u32, end: u32) {
        if let Some(span) = self.0.get_mut(elem.index()) {
            span.0 = span.0.min(start);
            span.1 = span.1.max(end);
        }
    }

    fn inline(&mut self, inline: &Inline, range: TextRange) {
        if self.0.is_empty() {
            return;
        }
        self.add(
            inline.elem(),
            range.start().get() as u32,
            range.end().get() as u32,
        );
        if matches!(inline, Inline::Ruby { .. }) {
            for piece in inline.pieces(range) {
                if let Some(ctx) = piece.ctx {
                    let (start, end) = (piece.range.start().get(), piece.range.end().get());
                    self.add(ctx.elem, start as u32, end as u32);
                }
            }
        }
    }

    /// `id` を持つ要素の（行、字の始まり、終わり）を、要素の順に返す。要素の字は、中の行内の
    /// 字の全部。ルビの読みの中の要素は字を持たないので、`id` の指す位置から、付いている親の
    /// 終わりまで。
    #[inline(never)]
    fn finish(
        mut self,
        elems: &crate::html::ElemTable,
        anchors: &HashMap<String, usize>,
    ) -> Vec<(ElemId, u32, u32)> {
        if self.0.is_empty() {
            return Vec::new();
        }
        let spans = &mut self.0;
        // ルビの読みの中の行の、字を持ついちばん近い親の範囲。要るときだけ、1 回で作る。
        let mut reading = None;
        // 親の行は子より先に積まれるので、後ろから親へ足せば、1 度で根まで届く。
        for row in (0..spans.len()).rev() {
            if let Some(parent) = elems.parent_index(row) {
                let (start, end) = spans[row];
                let span = &mut spans[parent];
                span.0 = span.0.min(start);
                span.1 = span.1.max(end);
            }
        }
        // 1 つの要素が 2 行を持つことがあるので、要素の番号でまとめる。番号の無い行は後ろ。
        let mut found: Vec<(u32, ElemId, u32, u32)> = elems
            .rows_in_order()
            .filter_map(|id| {
                let name = elems.get(id).id.as_deref()?;
                let (mut start, mut end) = spans[id.index()];
                if start == u32::MAX {
                    let at = *anchors.get(name)? as u32;
                    let found: &mut Vec<(u32, u32)> =
                        reading.get_or_insert_with(|| ruby_readings_spans(elems, spans));
                    (start, end) = found[id.index()];
                    if start == u32::MAX {
                        return None;
                    }
                    start = at.clamp(start, end);
                }
                Some((elems.number(id).unwrap_or(u32::MAX), id, start, end))
            })
            .collect();
        found.sort_by_key(|f| (f.0, f.1.index()));
        found.dedup_by(|next, kept| {
            let same = next.0 != u32::MAX && next.0 == kept.0;
            if same {
                kept.2 = kept.2.min(next.2);
                kept.3 = kept.3.max(next.3);
            }
            same
        });
        found.into_iter().map(|f| (f.1, f.2, f.3)).collect()
    }
}

/// ルビの読み（`rt`・`rtc`・`rp`）の中の行ごとの、字を持ついちばん近い親の範囲。ほかの行は
/// `u32::MAX` から始まる。親の行は子より先に積まれるので、前から 1 回で済む。
fn ruby_readings_spans(elems: &crate::html::ElemTable, spans: &[(u32, u32)]) -> Vec<(u32, u32)> {
    let none = (u32::MAX, 0);
    let mut inside = vec![false; spans.len()];
    // 字を持ついちばん近い、自分より上の行の範囲。
    let mut above = vec![none; spans.len()];
    let mut found = vec![none; spans.len()];
    for id in elems.rows_in_order() {
        let row = id.index();
        let parent = elems.parent_index(row);
        if let Some(parent) = parent {
            above[row] = if spans[parent].0 != u32::MAX {
                spans[parent]
            } else {
                above[parent]
            };
        }
        inside[row] = parent.is_some_and(|parent| inside[parent])
            || matches!(elems.get(id).tag.as_str(), "rt" | "rtc" | "rp");
        if inside[row] {
            found[row] = above[row];
        }
    }
    found
}

impl Builder<'_> {
    /// `aria-labelledby`・`aria-describedby`・`aria-description` を持つ要素の、名前と説明。
    /// 参照の無い章では、何もしない。
    #[inline(never)]
    fn referenced_names(
        &mut self,
        blocks: &[Block],
        generated: &Collected,
        places: &[(u32, ElemId, u32)],
    ) -> HashMap<u32, Referenced> {
        if !self.tree.parsed.has_references {
            return HashMap::new();
        }
        let elems = &self.tree.parsed.elems;
        let referencing: Vec<ElemId> = elems
            .rows_in_order()
            .filter(|&id| {
                let elem = elems.get(id);
                elem.attr("aria-labelledby").is_some()
                    || elem.attr("aria-describedby").is_some()
                    || elem.attr("aria-description").is_some()
            })
            .collect();
        if referencing.is_empty() {
            return HashMap::new();
        }
        // 参照される id と、その最初の要素。
        let mut wanted: HashMap<&str, Option<ElemId>> = HashMap::new();
        for &row in &referencing {
            let elem = elems.get(row);
            for name in ["aria-labelledby", "aria-describedby"] {
                for id in elem
                    .attr(name)
                    .iter()
                    .flat_map(|v| v.split_whitespace())
                    .take(MAX_REFERENCES)
                {
                    wanted.entry(id).or_insert(None);
                }
            }
        }
        for row in elems.rows_in_order() {
            if let Some(slot) = elems
                .get(row)
                .id
                .as_deref()
                .and_then(|id| wanted.get_mut(id))
            {
                let earlier = slot.is_some_and(|old| elems.number(old) <= elems.number(row));
                if !earlier {
                    *slot = Some(row);
                }
            }
        }
        let by_id: HashMap<String, ElemId> = wanted
            .into_iter()
            .filter_map(|(id, row)| Some((id.to_string(), row?)))
            .collect();
        let texts = self.referenced_texts(&by_id, blocks, generated, places);

        let mut out: HashMap<u32, Referenced> = HashMap::new();
        let mut joined: HashMap<String, Option<Arc<str>>> = HashMap::new();
        let mut total = 0usize;
        let mut cut = false;
        for &row in &referencing {
            let elems = &self.tree.parsed.elems;
            let elem = elems.get(row);
            let Some(number) = elems.number(row) else {
                continue;
            };
            let mut join = |value: &str| -> Option<Arc<str>> {
                if let Some(done) = joined.get(value) {
                    return done.clone();
                }
                // 枠を使い切った後は、つながない。
                if total >= MAX_REFERENCED_CHARS {
                    cut = true;
                    return None;
                }
                let mut text = String::new();
                let mut matched = false;
                for target in value
                    .split_whitespace()
                    .take(MAX_REFERENCES)
                    .filter_map(|id| by_id.get(id))
                {
                    matched = true;
                    let part = &texts[&target.index()];
                    if !part.is_empty() {
                        if !text.is_empty() {
                            text.push(' ');
                        }
                        text.push_str(part);
                        #[cfg(test)]
                        JOINED_CHARS.set(JOINED_CHARS.get() + part.chars().count());
                        // 長さは名前の上限で切るので、それ以上はつながない。
                        if text.len() > MAX_LABEL_CHARS * 4 {
                            break;
                        }
                    }
                }
                let done = matched.then(|| {
                    let text = label_text(text.trim());
                    let chars = text.chars().count();
                    if total + chars > MAX_REFERENCED_CHARS {
                        total = MAX_REFERENCED_CHARS;
                        cut = true;
                        return None;
                    }
                    total += chars;
                    Some(Arc::from(text))
                });
                let done = done.flatten();
                joined.insert(value.to_string(), done.clone());
                done
            };
            let name = elem
                .attr("aria-labelledby")
                .and_then(&mut join)
                .filter(|name| !name.is_empty());
            let described = elem
                .attr("aria-describedby")
                .and_then(&mut join)
                .or_else(|| {
                    elem.attr("aria-description")
                        .map(|value| Arc::from(label_text(value)))
                });
            if name.is_some() || described.is_some() {
                out.insert(
                    number,
                    Referenced {
                        name,
                        description: described,
                    },
                );
            }
        }
        if cut {
            self.tree.limits.push(Limit::AccessibleNames);
        }
        out
    }
}

impl Builder<'_> {
    /// 参照される要素ごとの名前の字（`by_id` の行の番号で引く）。要素の名前の順は、`aria-label`、
    /// 中の字（画像は `alt`、ルビは親の字だけ）、`title`。
    fn referenced_texts(
        &mut self,
        by_id: &HashMap<String, ElemId>,
        blocks: &[Block],
        generated: &Collected,
        places: &[(u32, ElemId, u32)],
    ) -> HashMap<usize, String> {
        let rows = self.tree.parsed.elems.len();
        let mut index_of = vec![NONE; rows];
        let mut targets: Vec<Target> = Vec::new();
        for &row in by_id.values() {
            if index_of[row.index()] != NONE {
                continue;
            }
            index_of[row.index()] = targets.len() as u32;
            let hidden = self.hidden_row(row);
            targets.push(Target {
                row,
                hidden,
                text: String::new(),
                chars: 0,
                block: 0,
            });
        }
        // 行ごとの、いちばん近い参照される祖先（親の行は子より先に積まれる）。
        let mut nearest = vec![NONE; rows];
        for row in 0..rows {
            nearest[row] = if index_of[row] != NONE {
                index_of[row]
            } else {
                self.tree
                    .parsed
                    .elems
                    .parent_index(row)
                    .map_or(NONE, |parent| nearest[parent])
            };
        }
        let outer: Vec<u32> = targets
            .iter()
            .map(|t| {
                self.tree
                    .parsed
                    .elems
                    .parent_index(t.row.index())
                    .map_or(NONE, |parent| nearest[parent])
            })
            .collect();
        let labels = InnerLabels::new(
            self, &index_of, &nearest, &targets, blocks, generated, places,
        );
        // 参照される要素ごとの、最後に中の名前を足した要素。
        let mut told = vec![NONE; if labels.is_empty() { 0 } else { targets.len() }];
        let mut total = 0usize;
        let mut steps = 0usize;
        let mut feed =
            |targets: &mut Vec<Target>, row: ElemId, hidden: bool, block: usize, value: &str| {
                let mut at = nearest[row.index()];
                let mut via = labels.below(row.index());
                while at != NONE && total < MAX_REFERENCED_CHARS && steps < MAX_REFERENCE_STEPS {
                    steps += 1;
                    #[cfg(test)]
                    REFERENCE_STEPS.set(REFERENCE_STEPS.get() + 1);
                    let target = &mut targets[at as usize];
                    let before = target.chars;
                    match via {
                        // 中に `aria-label` を持つ要素があれば、その下の字の代わりに 1 度だけ。
                        Some(inner) => {
                            let label = &labels.labelled[inner as usize];
                            if told[at as usize] != label.element
                                && (!label.hidden || target.hidden)
                            {
                                told[at as usize] = label.element;
                                target.push(block, &label.text);
                            }
                        }
                        None if !hidden || target.hidden => target.push(block, value),
                        None => {}
                    }
                    total += target.chars - before;
                    // 中の要素がいっぱいなら、外の要素もいっぱいになっている。
                    if labels.is_empty() && target.chars >= MAX_LABEL_CHARS {
                        break;
                    }
                    via = labels.above(at as usize).or(via);
                    at = outer[at as usize];
                }
            };
        let mut pieces = generated.pieces.iter().flatten().peekable();
        // 中に何も無い要素の名前は、行内が無いので、次に来る後の行の字の前に足す。
        let mut placed = labels.placed.iter().copied().peekable();
        let mut empty = labels.empty.iter().copied().peekable();
        for (index, block) in blocks.iter().enumerate() {
            while let Some((_, earlier)) = placed.next_if(|place| place.0 as usize <= index) {
                feed(&mut targets, earlier, false, index, "");
            }
            // 塊の末尾に足す字（`::after`）は、行内をすべて読んだ後の番に読む。
            let inlines = block.inline_ranges().map(Some).chain(std::iter::once(None));
            for (at, inline) in inlines.enumerate() {
                let mut replaced = false;
                while let Some(next) = pieces.next_if(|g| {
                    (g.block as usize) < index
                        || (g.block as usize == index
                            && (inline.is_none() || g.inline as usize <= at))
                }) {
                    let (elem, span, invisible) = match next.piece {
                        Piece::Replaced => {
                            replaced = true;
                            continue;
                        }
                        Piece::Text {
                            elem,
                            text,
                            alt,
                            invisible,
                            ..
                        } => (elem, alt.unwrap_or(text), invisible),
                        Piece::Picture {
                            elem,
                            alt: Some(alt),
                            invisible,
                            ..
                        } => (elem, alt, invisible),
                        _ => continue,
                    };
                    while let Some(earlier) = empty.next_if(|e| e.index() < elem.index()) {
                        feed(&mut targets, earlier, false, next.block as usize, "");
                    }
                    let hidden = invisible || self.hidden_row(elem);
                    let value = &generated.text[span.0 as usize..span.1 as usize];
                    feed(&mut targets, elem, hidden, next.block as usize, value);
                }
                let Some((inline, range)) = inline else {
                    continue;
                };
                if replaced {
                    continue;
                }
                let row = inline.elem();
                while let Some(earlier) = empty.next_if(|e| e.index() < row.index()) {
                    feed(&mut targets, earlier, false, index, "");
                }
                if nearest[row.index()] == NONE && !matches!(inline, Inline::Ruby { .. }) {
                    continue;
                }
                let inherited = self.inherited(row);
                let hidden =
                    inherited.hidden || inherited.aria_hidden || self.shown(inline) != Shown::Yes;
                let value = match inline {
                    Inline::Image { alt, .. } => alt.as_str(),
                    Inline::Break { .. } => " ",
                    _ => {
                        let offsets = &self.tree.offsets;
                        let (from, to) = (range.start().get(), range.end().get());
                        &self.tree.parsed.plain_text[offsets[from] as usize..offsets[to] as usize]
                    }
                };
                feed(&mut targets, row, hidden, index, value);
            }
        }
        for earlier in placed.map(|(_, id)| id).chain(empty) {
            let last = blocks.len().saturating_sub(1);
            feed(&mut targets, earlier, false, last, "");
        }
        if total >= MAX_REFERENCED_CHARS || steps >= MAX_REFERENCE_STEPS {
            self.tree.limits.push(Limit::AccessibleNames);
        }
        targets
            .into_iter()
            .map(|target| {
                let elem = self.tree.parsed.elems.get(target.row);
                let text = aria_label(elem).map(str::trim).unwrap_or_else(|| {
                    Some(target.text.trim())
                        .filter(|text| !text.is_empty())
                        .or_else(|| elem.attr("title").map(str::trim))
                        .unwrap_or_default()
                });
                (target.row.index(), label_text(text).to_string())
            })
            .collect()
    }

    /// 要素そのものか外が、隠れているか。
    fn hidden_row(&mut self, row: ElemId) -> bool {
        let inherited = self.inherited(row);
        let shown = match &mut self.styles {
            Some(styles) => styles.element(&self.tree.parsed.elems, row),
            None => Shown::Yes,
        };
        inherited.hidden || inherited.aria_hidden || shown != Shown::Yes
    }
}

fn build(
    book: &Book,
    chapter: A11yChapter,
    chapter_index: usize,
    options: &A11yOptions,
) -> Result<A11yTree> {
    let A11yChapter {
        mut parsed,
        styles,
        rules_left_out,
        ruby_visible,
        generated,
        limits: generated_limits,
    } = chapter;
    let book_language = book.language();
    let href = book
        .chapter(chapter_index)
        .map_or("", |chapter| chapter.href());
    let vertical = book.is_vertical();
    let mut offsets: Vec<u32> = parsed
        .plain_text
        .char_indices()
        .map(|(i, _)| i as u32)
        .collect();
    offsets.push(parsed.plain_text.len() as u32);
    let chars = (offsets.len() - 1) as u32;
    let blocks: Vec<Block> = std::mem::take(&mut parsed.blocks);
    let lost = parsed.elems.lost();
    let places = std::mem::take(&mut parsed.places);
    let mut spans = Spans::new(&parsed.elems, parsed.has_ids);
    for &(_, elem, at) in &places {
        spans.add(elem, at, at);
    }
    let tree = A11yTree {
        chapter_index,
        parsed,
        offsets,
        nodes: vec![Node {
            id: A11yNodeId::new(chapter_index, KIND_ROOT, 0),
            parent: NONE,
            end: 1,
            prev_sibling: NONE,
            start_char: 0,
            end_char: chars,
            rare: NONE,
            lang: NONE,
            styles: A11yStyles::default(),
            role: A11yRole::Document,
            direction: if vertical {
                A11yDirection::TopToBottom
            } else {
                A11yDirection::LeftToRight
            },
            hidden: false,
        }],
        rare: Vec::new(),
        langs: Vec::new(),
        tables: Vec::new(),
        truncated: lost,
        by_id: OnceLock::new(),
        by_element_id: OnceLock::new(),
        element_ranges: Vec::new(),
        media_sources: Vec::new(),
        descriptions: Vec::new(),
        ranges_by_id: OnceLock::new(),
        marker_labels: Vec::new(),
        generated_text: String::new(),
        spans: Vec::new(),
        span_labels: Vec::new(),
        unread: Vec::new(),
        limits: Vec::new(),
        dropped: Vec::new(),
    };
    let mut builder = Builder {
        tree,
        open: Vec::new(),
        pieces: Vec::new(),
        inherited: Vec::new(),
        path_of: None,
        chain: Vec::new(),
        book_language,
        href,
        vertical,
        root_last_child: NONE,
        book,
        styles,
        ruby_visible,
        options: options.clone(),
        replaced: false,
        anchors: HashMap::new(),
        failed: None,
        generated: Vec::new(),
        items: HashMap::new(),
        sources: None,
        ruby_pieces: Vec::new(),
        within: None,
    };
    if let Some(language) = book_language {
        builder.tree.nodes[0].lang = lang_index(&mut builder.tree.langs, language);
    }
    // 生成した字の無い章は、行内を順に足すだけ。
    // 塊は使い終わった順に手放す。
    let referenced = builder.referenced_names(&blocks, &generated, &places);
    builder.tree.generated_text = generated.text;
    let chunks = generated.pieces;
    let mut pieces = (!chunks.is_empty()).then(|| chunks.into_iter().flatten().peekable());
    let mut places = places.into_iter().peekable();
    // 塊は値で受けて、行内の並びを節にし終えたら手放す。
    for (index, block) in blocks.into_iter().enumerate() {
        while let Some((_, elem, at)) = places.next_if(|place| place.0 as usize <= index) {
            builder.place(elem, at);
        }
        builder.replaced = builder
            .styles
            .as_mut()
            .is_some_and(|styles| styles.replaces_children(&builder.tree.parsed.elems, block.elem));
        let inlines: Vec<_> = block.inline_ranges().collect();
        let blank = inlines
            .iter()
            .all(|(_, range)| range.start() == range.end());
        match &mut pieces {
            None => {
                for (inline, range) in inlines {
                    spans.inline(inline, range);
                    builder.inline(inline, range, blank);
                }
            }
            Some(pieces) => {
                for &(inline, range) in &inlines {
                    spans.inline(inline, range);
                }
                builder.block_with_pieces(pieces, index, inlines, blank);
            }
        }
    }
    for (_, elem, at) in places {
        builder.place(elem, at);
    }
    builder.close_to(0);
    if let Some(error) = builder.failed.take() {
        return Err(error);
    }
    let limits = builder
        .styles
        .as_ref()
        .map_or_else(Vec::new, HiddenStyles::limits_reached);
    let mut tree = builder.tree;
    tree.element_ranges = spans.finish(&tree.parsed.elems, &tree.parsed.anchors);
    number_items(&mut tree);
    mark_items(&mut tree, builder.items);
    lay_out_tables(&mut tree);
    apply_names(&mut tree, &referenced);
    tree.nodes[0].end = tree.nodes.len() as u32;
    tree.nodes[0].end_char = chars;
    tree.limits.splice(0..0, limits);
    tree.limits.dedup();
    if rules_left_out {
        tree.limits.push(Limit::StyleRules);
    }
    tree.truncated |= generated_limits.contains(&Limit::GeneratedText);
    tree.limits.extend(generated_limits);
    // 木を作った後は読まないものを手放す。
    tree.parsed.elems.keep_only(&KEPT_ATTRIBUTES);
    tree.parsed.semantics = Vec::new();
    tree.parsed.headings = Vec::new();
    tree.nodes.shrink_to_fit();
    tree.media_sources.shrink_to_fit();
    tree.descriptions.shrink_to_fit();
    tree.rare.shrink_to_fit();
    tree.generated_text.shrink_to_fit();
    tree.spans.shrink_to_fit();
    tree.span_labels.shrink_to_fit();
    tree.dropped.shrink_to_fit();
    Ok(tree)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::ChapterPart;
    use crate::book::Inner;
    use crate::Book;
    use std::sync::Arc;

    fn tree(body: &str) -> A11yTree {
        tree_in(false, body)
    }

    fn tree_in(vertical: bool, body: &str) -> A11yTree {
        let chapter = ChapterPart {
            xhtml: format!("<html><body>{body}</body></html>").into(),
            href: "c.xhtml".to_string(),
            ..ChapterPart::default()
        };
        let mut book = Book::default();
        book.metadata.language = Some("ja".to_string());
        book.chapters.push(chapter);
        book.vertical = vertical;
        accessibility_tree(&book, 0).expect("chapter 0")
    }

    /// 節を `役割:字` の入れ子で書く。
    fn shape(node: A11yNode<'_>) -> String {
        let mut out = format!("{:?}", node.role());
        if !node.text().is_empty() {
            out += &format!(":{}", node.text());
        }
        let children: Vec<String> = node.children().map(shape).collect();
        if !children.is_empty() {
            out += &format!("({})", children.join(" "));
        }
        out
    }

    /// ルビの中でタグが食い違うと、同じ要素が分かれて何度も節になる。名前と行き先は、要素ごとに
    /// 1 つの文字列を分け持つ。
    #[test]
    fn an_element_opened_again_shares_what_its_nodes_hold() {
        for (open, role) in [
            ("<a href=x aria-label=n>", A11yRole::Link),
            ("<audio src=w title=n>", A11yRole::Audio),
            ("<video src=w aria-label=n>", A11yRole::Video),
        ] {
            let tree = tree(&format!("<ruby>t</ul><rb>t{open}t</td>"));
            let nodes: Vec<&Rare> = tree
                .nodes()
                .filter(|n| n.role() == role)
                .filter_map(|n| n.rare())
                .collect();
            assert!(nodes.len() > 1, "{open}: {}", shape(tree.root()));
            let held = |rare: &Rare| {
                [
                    rare.label.as_deref(),
                    rare.link.as_deref(),
                    rare.media_source.as_deref(),
                ]
                .map(|value| value.map(str::as_ptr))
            };
            for node in &nodes[1..] {
                assert!(nodes[0].label.is_some(), "{open}");
                assert_eq!(held(nodes[0]), held(node), "{open}");
            }
        }
    }

    #[test]
    fn a_link_of_a_dangerous_scheme_has_no_target() {
        let tree = tree("<p><a href=\"javascript:x\">t</a></p>");
        let link = tree.nodes().find(|n| n.role() == A11yRole::Link).unwrap();
        assert_eq!(link.link(), None);
    }

    fn chars(tree: &A11yTree, from: usize, to: usize) -> ChapterRange {
        ChapterRange::new(
            tree.chapter_index(),
            TextRange::new(CharOffset::new(from), CharOffset::new(to)),
        )
    }

    fn found(tree: &A11yTree, id: &str) -> Option<(usize, usize)> {
        let range = tree.range_of_element_id(id)?.range();
        Some((range.start().get(), range.end().get()))
    }

    #[test]
    fn an_element_id_gives_its_characters_whether_or_not_it_is_a_node() {
        let tree = tree(
            "<p id=\"p\">ab<span id=\"s\">cd<em id=\"e\">e</em></span>f</p>\
             <p><span id=\"q\"><q>g</q></span><ruby><span id=\"r\">漢</span><rt>かん</rt></ruby></p>\
             <span id=\"pb\" epub:type=\"pagebreak\"/><p>h</p>",
        );
        assert_eq!(found(&tree, "p"), Some((0, 6)));
        assert_eq!(found(&tree, "s"), Some((2, 5)));
        assert_eq!(found(&tree, "e"), Some((4, 5)));
        assert_eq!(found(&tree, "none"), None);
        let at = |c: char| tree.parsed.plain_text.chars().position(|x| x == c).unwrap();
        assert_eq!(found(&tree, "q"), Some((at('g') - 1, at('g') + 2)));
        assert_eq!(found(&tree, "r"), Some((at('漢'), at('漢') + 1)));
        let page = tree.by_element_id("pb").expect("the page break is a node");
        assert_eq!(found(&tree, "pb"), Some((at('h'), at('h'))));
        assert_eq!(page.role(), A11yRole::PageBreak);
    }

    #[test]
    fn a_range_gives_the_deepest_node_that_holds_it() {
        let tree = tree("<section><p>ab<a href=\"#x\">cd</a></p><p>ef</p></section>");
        let role = |from, to| {
            tree.node_for_range(chars(&tree, from, to))
                .map(|n| (n.role(), n.text().to_string()))
        };
        assert_eq!(role(2, 3), Some((A11yRole::Text, "cd".to_string())));
        assert_eq!(role(2, 4), Some((A11yRole::Text, "cd".to_string())));
        assert_eq!(role(1, 3), Some((A11yRole::Paragraph, String::new())));
        assert_eq!(role(3, 5), Some((A11yRole::Section, String::new())));
        assert_eq!(role(0, 99), None);
        // 段落の間の改行（4 字目）は、どの段落の節にも入らない。
        assert_eq!(role(4, 4), Some((A11yRole::Section, String::new())));
        assert_eq!(role(5, 5), Some((A11yRole::Text, "ef".to_string())));
        assert_eq!(role(7, 7), Some((A11yRole::Text, "ef".to_string())));
        let other = ChapterRange::new(1, TextRange::new(CharOffset::new(0), CharOffset::new(1)));
        assert!(tree.node_for_range(other).is_none());
    }

    #[test]
    fn media_elements_are_nodes_and_list_their_sources() {
        let tree = tree(
            "<audio controls=\"\"><source src=\"a.ogg\" type=\"audio/ogg\"/><source src=\"\"/>\
             <source src=\"a.mp3\" media=\"screen\"/><source src=\"b.mp3\"></source></audio>\
             <p>x<video><source media=\"print\" src=\"m.mp4\"/><source src=\"v.mp4\"/></video></p>\
             <audio src=\"s.mp3\"><source src=\"no.mp3\"/></audio>\
             <video poster=\"p.png\" src=\"w.mp4\"></video><video></video>",
        );
        let media: Vec<_> = tree
            .nodes()
            .filter(|n| matches!(n.role(), A11yRole::Audio | A11yRole::Video))
            .map(|n| {
                let sources: Vec<_> = n
                    .media_sources()
                    .map(|s| (s.src(), s.media_type(), s.media()))
                    .collect();
                (n.media_source(), sources)
            })
            .collect();
        let none: Vec<(&str, Option<&str>, Option<&str>)> = Vec::new();
        assert_eq!(
            media,
            vec![
                (
                    Some("a.ogg"),
                    vec![
                        ("a.ogg", Some("audio/ogg"), None),
                        ("a.mp3", None, Some("screen")),
                        ("b.mp3", None, None),
                    ]
                ),
                (
                    Some("v.mp4"),
                    vec![("m.mp4", None, Some("print")), ("v.mp4", None, None)]
                ),
                (Some("s.mp3"), vec![("no.mp3", None, None)]),
                (Some("w.mp4"), none.clone()),
                (None, none),
            ]
        );
    }

    /// 場所を指す空の要素の行を残さない読み（読み上げる字の読み）で作った木。
    fn tree_without_places(body: &str) -> A11yTree {
        let mut book = Book::default();
        book.chapters.push(ChapterPart {
            xhtml: format!("<html><body>{body}</body></html>").into(),
            href: "c.xhtml".to_string(),
            ..ChapterPart::default()
        });
        let parsed = crate::html::parse_chapter_numbered_for_speech(
            &book.chapter(0).unwrap().shared_xhtml().unwrap(),
            "c.xhtml",
        );
        let chapter = A11yChapter {
            parsed,
            styles: None,
            rules_left_out: false,
            ruby_visible: true,
            generated: Collected::default(),
            limits: Vec::new(),
        };
        build(&book, chapter, 0, &A11yOptions::default()).expect("tree")
    }

    #[test]
    fn keeping_empty_places_does_not_move_text_or_change_node_ids() {
        let body =
            "<h2><a id=\"h\"></a>見出し</h2><p>ab<span id=\"x\"></span>cd<a id=\"y\"></a></p>\
             <a id=\"z\"></a><p><span id=\"w\"/><a href=\"#x\">e</a></p>\
             <ul><li><a id=\"l\"></a>f</li></ul><table><tr><td><a id=\"t\"></a>g</td></tr></table>";
        let (kept, before) = (tree(body), tree_without_places(body));
        assert_eq!(kept.parsed.plain_text, before.parsed.plain_text);
        let nodes = |t: &A11yTree| -> Vec<_> {
            t.nodes()
                .map(|n| {
                    (
                        n.id(),
                        n.role(),
                        n.range().range(),
                        n.element_id().map(str::to_string),
                    )
                })
                .collect()
        };
        assert_eq!(nodes(&kept), nodes(&before));
    }

    #[test]
    fn places_that_become_nodes_keep_the_ids_of_the_other_nodes() {
        let body = "<h2>見出し</h2><p>ab<span epub:type=\"pagebreak\"></span>cd</p>\
             <audio src=\"a.mp3\"></audio><video src=\"v.mp4\"></video>\
             <ul><li><span role=\"doc-pagebreak\"></span>f</li></ul>\
             <p><a href=\"#x\">g</a></p><figure><figcaption>h</figcaption></figure>";
        let (kept, before) = (tree(body), tree_without_places(body));
        assert!(kept.len() > before.len());
        for node in before.nodes() {
            let same = kept
                .nodes()
                .find(|other| other.id() == node.id())
                .unwrap_or_else(|| panic!("{:?} {:?}", node.role(), node.id()));
            assert_eq!(same.role(), node.role(), "{:?}", node.id());
            // 字の節は、間に節が増えると切れる。始まりと ID は変わらない。
            if node.role() == A11yRole::Text {
                assert_eq!(same.range().range().start(), node.range().range().start());
            } else {
                assert_eq!(same.range(), node.range(), "{:?}", node.id());
            }
        }
    }

    #[test]
    fn an_id_on_the_root_or_body_has_characters() {
        let parts = |html: &str| {
            let chapter = A11yChapter {
                parsed: parse_chapter_numbered(html, "a.xhtml"),
                styles: None,
                rules_left_out: false,
                ruby_visible: true,
                generated: Collected::default(),
                limits: Vec::new(),
            };
            let mut book = Book::default();
            book.chapters.push(ChapterPart::default());
            build(&book, chapter, 0, &A11yOptions::default()).expect("tree")
        };
        let root = parts("<html id=\"r\"><body><p>ab</p></body></html>");
        assert_eq!(found(&root, "r"), Some((0, 2)));
        let body = parts("<html><body id=\"b\"><p>ab</p></body></html>");
        assert_eq!(found(&body, "b"), Some((0, 2)));
    }

    #[test]
    fn an_id_inside_a_ruby_reading_starts_where_a_link_to_it_leads() {
        for body in [
            "<p>前<ruby>漢<rt id=\"r\">かん</rt></ruby>後</p>",
            "<p>前<ruby>漢<rt>かん</rt>字<rt id=\"r\">じ</rt></ruby>後</p>",
            "<p>前<ruby>漢字<rp>(</rp><rt><span id=\"r\">かんじ</span></rt><rp>)</rp></ruby>後</p>",
            "<p>前<ruby><rb>漢</rb><rb>字</rb><rtc><rt>かん</rt><rt id=\"r\">じ</rt></rtc></ruby>後</p>",
        ] {
            let tree = tree(body);
            let at = tree.parsed.anchors["r"];
            let (start, end) = found(&tree, "r").unwrap_or_else(|| panic!("{body}"));
            assert_eq!(start, at, "{body}");
            assert!(start <= end && end < tree.parsed.plain_text.chars().count(), "{body}");
        }
    }

    #[test]
    fn deeply_nested_references_stop_at_the_step_cap() {
        let depth = 200;
        let open: String = (0..depth).map(|i| format!("<div id=\"d{i}\">")).collect();
        let users: String = (0..depth)
            .step_by(60)
            .map(|from| {
                let ids: String = (from..(from + 60).min(depth))
                    .map(|i| format!("d{i} "))
                    .collect();
                format!("<p aria-labelledby=\"{ids}\">u</p>")
            })
            .collect();
        let inside = format!("<span aria-label=\"k\">x</span>{}", "<br/>".repeat(40_000));
        REFERENCE_STEPS.set(0);
        let tree = tree(&format!("{open}{inside}{}{users}", "</div>".repeat(depth)));
        assert_eq!(tree.limits_reached(), [Limit::AccessibleNames]);
        let steps = REFERENCE_STEPS.get();
        assert!(steps <= MAX_REFERENCE_STEPS, "{steps}");
    }

    #[test]
    fn an_empty_element_inside_a_referenced_one_is_read_by_its_label() {
        let tree = tree(
            "<h2 id=\"h\">評価<span aria-label=\"星 3 つ\"></span>の本<span aria-label=\"注意\"></span></h2>\
             <div id=\"w\"><p>前</p><p><span aria-label=\"印\"></span></p></div>\
             <p id=\"r\"><ruby>漢<rt>かん<span aria-label=\"読み\"></span></rt></ruby></p>\
             <div id=\"n1\" aria-labelledby=\"h\">y</div><div id=\"n2\" aria-labelledby=\"w\">y</div>\
             <div id=\"n3\" aria-labelledby=\"r\">y</div>",
        );
        assert_eq!(named(&tree, "n1").0, Some("評価星 3 つの本注意"));
        assert_eq!(named(&tree, "n2").0, Some("前 印"));
        assert_eq!(named(&tree, "n3").0, Some("漢"));
    }

    #[test]
    fn an_element_with_two_rows_gives_its_label_once() {
        let tree = tree(
            "<p id=\"a\">甲<q aria-label=\"引\">x<em>y</em>z</q><img src=\"i.png\" aria-label=\"図\"/>\
             <video poster=\"p.png\" aria-label=\"映\">w</video><input aria-label=\"欄\" value=\"v\"/>乙</p>\
             <div id=\"n\" aria-labelledby=\"a\">y</div>",
        );
        // `q` の閉じ括弧は、本文では `q` の外の字なので残る。
        assert_eq!(named(&tree, "n").0, Some("甲引」図映欄乙"));
    }

    /// `q`・`img`・`video`・`input` は行を 2 つ持つ。どちらの行の字を読むときも、後ろにある
    /// 中身の無い要素の名前は先に入らない。
    #[test]
    fn labels_of_empty_elements_keep_their_place_around_elements_with_two_rows() {
        let empty = |label: &str| format!("<div aria-label=\"{label}\"></div>");
        let body = format!(
            "<div id=\"a\"><p><q>甲</q></p>{}<p><img src=\"i.png\" alt=\"図\"/></p>{}\
             <p><video poster=\"p.png\" aria-label=\"映\">代</video></p>{}\
             <p><input value=\"欄\"/></p>{}</div><div id=\"n\" aria-labelledby=\"a\">y</div>",
            empty("一"),
            empty("二"),
            empty("三"),
            empty("四"),
        );
        let tree = tree(&body);
        assert_eq!(named(&tree, "n").0, Some("「甲」 一図 二映 三欄 四"));
    }

    /// 親の字の行は、子の行より前の番号を持つ。子だけの段落は塊に残らないので、後ろに親の字が
    /// 続くときは、控えた場所の順で先に読む。
    #[test]
    fn a_label_alone_in_a_paragraph_is_read_before_the_text_of_the_parent_after_it() {
        let tree = tree(
            "<div id=\"a\">甲<p><span aria-label=\"印\"></span></p>乙</div>\
             <div id=\"n\" aria-labelledby=\"a\">y</div>",
        );
        assert_eq!(named(&tree, "n").0, Some("甲 印乙"));
    }

    #[test]
    fn an_empty_labelled_element_does_not_cut_the_text_around_it() {
        let texts = |body: &str| -> Vec<String> {
            tree(body)
                .nodes()
                .filter(|n| n.role() == A11yRole::Text)
                .map(|n| n.text().to_string())
                .collect()
        };
        assert_eq!(texts("<p>ab<span aria-label=\"x\"></span>cd</p>"), ["abcd"]);
    }

    #[test]
    fn an_image_with_a_label_and_an_empty_alt_has_the_label_as_its_name() {
        let tree = tree("<p><img id=\"i\" src=\"i.png\" alt=\"\" aria-label=\"図\"/></p>");
        assert!(tree
            .nodes()
            .any(|n| n.role() == A11yRole::Image && n.label() == Some("図")));
    }

    #[test]
    fn sixty_four_references_copy_a_few_times_what_they_count() {
        let long = "長".repeat(MAX_LABEL_CHARS);
        let targets: String = (0..64)
            .map(|i| format!("<p id=\"t{i}\">{long}</p>"))
            .collect();
        let ids: String = (0..64).map(|i| format!("t{i} ")).collect();
        let users: String = (0..2000)
            .map(|i| format!("<div aria-labelledby=\"{ids}n{i}\">y</div>"))
            .collect();
        JOINED_CHARS.set(0);
        let tree = tree(&format!("{targets}{users}"));
        assert_eq!(tree.limits_reached(), [Limit::AccessibleNames]);
        let joined = JOINED_CHARS.get();
        assert!(joined <= 8 * MAX_REFERENCED_CHARS, "{joined}");
    }

    #[test]
    fn a_name_past_the_total_cap_is_not_joined() {
        let long = "長".repeat(MAX_LABEL_CHARS);
        let users: String = (0..3000)
            .map(|i| {
                format!("<div id=\"u{i}\" aria-labelledby=\"a n{i}\" aria-label=\"z\">y</div>")
            })
            .collect();
        JOINED_CHARS.set(0);
        let tree = tree(&format!("<p id=\"a\">{long}</p>{users}"));
        assert_eq!(tree.limits_reached(), [Limit::AccessibleNames]);
        assert_eq!(named(&tree, "u2999").0, Some("z"));
        let joined = JOINED_CHARS.get();
        assert!(joined <= MAX_REFERENCED_CHARS + MAX_LABEL_CHARS, "{joined}");
    }

    #[test]
    fn a_referenced_element_is_read_with_the_labels_of_the_elements_inside() {
        let tree = tree(
            "<p id=\"a\">甲<span aria-label=\"乙\">x<span aria-label=\"奥\">y</span></span>丙\
             <span aria-label=\"  \">丁</span><img src=\"i.png\" alt=\"絵\" aria-label=\"図\"/>\
             <span aria-label=\"かぎ\"><span aria-hidden=\"true\">《</span></span></p>\
             <p id=\"b\" aria-label=\"自分\">中<span id=\"c\">身</span></p>\
             <div id=\"d\">外<p id=\"e\" aria-label=\"内\">字</p></div>\
             <div id=\"n1\" aria-labelledby=\"a\">y</div><div id=\"n2\" aria-labelledby=\"d e\">y</div>",
        );
        assert_eq!(named(&tree, "n1").0, Some("甲乙丙丁図かぎ"));
        assert_eq!(named(&tree, "n2").0, Some("外 内 内"));
    }

    #[test]
    fn an_empty_aria_label_counts_as_no_aria_label() {
        let tree = tree(
            "<p><a id=\"a\" href=\"x\" aria-label=\"\" title=\"題\">l</a>\
             <img id=\"i\" src=\"i.png\" alt=\"絵\" aria-label=\" \"/>\
             <img id=\"t\" src=\"i.png\" aria-label=\"\" title=\"題\"/></p>",
        );
        assert_eq!(named(&tree, "a").0, Some("題"));
        assert_eq!(named(&tree, "i").0, Some("絵"));
        assert_eq!(named(&tree, "t").0, Some("題"));
    }

    #[test]
    fn the_first_element_with_an_id_is_the_one_found() {
        let tree = tree("<p>a</p><a id=\"d\"></a><p id=\"d\">x</p>");
        assert_eq!(found(&tree, "d"), Some((2, 2)));
    }

    #[test]
    fn many_empty_places_stay_within_the_node_limit() {
        let body: String = (0..20_000)
            .map(|i| format!("<a id=\"a{i}\"></a><span epub:type=\"pagebreak\"></span>"))
            .collect();
        let tree = tree(&format!("<p>x</p>{body}<p>y</p>"));
        let breaks = tree.nodes().filter(|n| n.role() == A11yRole::PageBreak);
        assert_eq!(breaks.count(), 20_000);
        assert!(tree.len() <= MAX_NODES);
        assert_eq!(found(&tree, "a19999"), Some((2, 2)));
    }

    fn named<'a>(tree: &'a A11yTree, id: &str) -> (Option<&'a str>, Option<&'a str>) {
        let node = tree.by_element_id(id).expect("node");
        (node.label(), node.description())
    }

    #[test]
    fn names_come_from_the_referenced_elements_in_the_order_listed() {
        let tree = tree(
            "<p id=\"a\">題<ruby>漢<rt>かん</rt></ruby></p><p id=\"b\">副</p><p id=\"c\" aria-label=\"ラベル\">x</p>\
             <span id=\"d\" title=\"ツール\"></span><img id=\"i\" alt=\"絵\" src=\"i.png\"/>\
             <div id=\"n1\" aria-labelledby=\"b none a\" aria-label=\"z\">y</div>\
             <div id=\"n2\" aria-labelledby=\"none\" aria-label=\"z\">y</div>\
             <div id=\"n3\" aria-labelledby=\"c i d\">y</div>\
             <div id=\"n4\" aria-labelledby=\"n4 b\">自</div>\
             <div id=\"n5\" aria-labelledby=\"n1\">y</div>",
        );
        assert_eq!(named(&tree, "n1").0, Some("副 題漢"));
        assert_eq!(named(&tree, "n2").0, Some("z"));
        assert_eq!(named(&tree, "n3").0, Some("ラベル 絵 ツール"));
        assert_eq!(named(&tree, "n4").0, Some("自 副"));
        // 参照先の `aria-labelledby` は、たどらない。
        assert_eq!(named(&tree, "n5").0, Some("z"));
    }

    #[test]
    fn descriptions_come_from_describedby_then_description_then_title() {
        let tree = tree(
            "<p id=\"a\">説明</p><p id=\"e\"></p>\
             <div id=\"n1\" aria-label=\"n\" aria-describedby=\"a\" title=\"t\">y</div>\
             <div id=\"n2\" aria-label=\"n\" aria-describedby=\"e\" title=\"t\">y</div>\
             <div id=\"n3\" aria-label=\"n\" aria-describedby=\"none\" aria-description=\"d\" title=\"t\">y</div>\
             <div id=\"n4\" aria-label=\"n\" title=\"t\">y</div>",
        );
        assert_eq!(named(&tree, "n1").1, Some("説明"));
        assert_eq!(named(&tree, "n2").1, None);
        assert_eq!(named(&tree, "n3").1, Some("d"));
        assert_eq!(named(&tree, "n4").1, Some("t"));
    }

    #[test]
    fn hidden_text_counts_only_when_the_referenced_element_is_hidden() {
        let body = "<p id=\"a\">見<span hidden=\"\">隠</span><span class=\"d\">画</span></p>\
             <p id=\"h\" hidden=\"\">全<span aria-hidden=\"true\">部</span></p>\
             <div id=\"n\" aria-labelledby=\"a h\">y</div>";
        // 本だけの木は CSS を読まない。
        assert_eq!(named(&tree(body), "n").0, Some("見画 全部"));
        let screen = faulty(body, ".d { display: none }", "a.xhtml").expect("tree");
        assert_eq!(named(&screen, "n").0, Some("見 全部"));
    }

    #[test]
    fn the_same_references_share_one_name_and_the_total_is_capped() {
        let long = "長".repeat(MAX_LABEL_CHARS);
        let refs: String = (0..3000)
            .map(|i| format!("<p id=\"t{i}\">{i}{long}</p>"))
            .collect();
        let users: String = (0..3000)
            .map(|i| format!("<div id=\"u{i}\" aria-labelledby=\"t{i}\">y</div>"))
            .collect();
        let tree = tree(&format!(
            "{refs}{users}<div id=\"v\" aria-labelledby=\"t0\">y</div>"
        ));
        assert_eq!(tree.limits_reached(), [Limit::AccessibleNames]);
        assert!(named(&tree, "u0").0.is_some());
        assert_eq!(named(&tree, "u2999").0, None);
        let pointer = |id| named(&tree, id).0.unwrap().as_ptr();
        assert_eq!(pointer("u0"), pointer("v"));
    }

    #[test]
    fn references_are_followed_one_step_even_to_itself() {
        let tree = tree(
            "<div id=\"s\" aria-labelledby=\"s\">自分</div>\
             <div id=\"a\" aria-labelledby=\"b\">甲</div>\
             <div id=\"b\" aria-labelledby=\"a\">乙</div>\
             <div id=\"r\" aria-labelledby=\"a a\">y</div>",
        );
        assert_eq!(named(&tree, "s").0, Some("自分"));
        assert_eq!(named(&tree, "a").0, Some("乙"));
        assert_eq!(named(&tree, "b").0, Some("甲"));
        assert_eq!(named(&tree, "r").0, Some("甲 甲"));
    }

    #[test]
    fn only_the_first_sixty_four_references_are_followed() {
        let targets: String = (0..70)
            .map(|i| format!("<span id=\"r{i}\">{i};</span>"))
            .collect();
        let ids: String = (0..70).map(|i| format!("r{i} ")).collect();
        let tree = tree(&format!(
            "<p>{targets}</p><div id=\"n\" aria-labelledby=\"{ids}\">y</div>"
        ));
        let name = named(&tree, "n").0.expect("name");
        assert!(name.ends_with("63;"), "{name}");
    }

    #[test]
    fn different_lists_of_the_same_long_text_share_the_total_cap() {
        let long = "長".repeat(MAX_LABEL_CHARS);
        let targets: String = (0..2000)
            .map(|i| format!("<span id=\"b{i}\">{i}</span>"))
            .collect();
        let users: String = (0..2000)
            .map(|i| format!("<div id=\"u{i}\" aria-labelledby=\"b{i} a\">y</div>"))
            .collect();
        let tree = tree(&format!("<p id=\"a\">{long}</p><p>{targets}</p>{users}"));
        assert_eq!(tree.limits_reached(), [Limit::AccessibleNames]);
        let total: usize = tree
            .nodes()
            .filter(|n| n.element_id().is_some_and(|id| id.starts_with('u')))
            .filter_map(|n| n.label())
            .map(|name| name.chars().count())
            .sum();
        assert!(total <= MAX_REFERENCED_CHARS, "{total}");
    }

    #[test]
    fn a_referenced_element_gives_the_text_the_screen_adds() {
        let body = "<p id=\"a\" class=\"g\">本文</p><div id=\"n\" aria-labelledby=\"a\">y</div>";
        let css = ".g::before { content: \"第\" } .g::after { content: \"章\" }";
        let screen = faulty(body, css, "a.xhtml").expect("tree");
        assert_eq!(named(&screen, "n").0, Some("第本文章"));
    }

    #[test]
    fn the_total_cap_of_a_screen_tree_keeps_the_earlier_names() {
        let long = "長".repeat(MAX_LABEL_CHARS);
        let pairs: String = (0..1100)
            .map(|i| {
                format!(
                    "<p id=\"t{i}\">{i}{long}</p><div id=\"u{i}\" aria-labelledby=\"t{i}\">y</div>"
                )
            })
            .collect();
        let screen = faulty(&pairs, "", "a.xhtml").expect("tree");
        assert_eq!(screen.limits_reached(), [Limit::AccessibleNames]);
        assert!(named(&screen, "u0").0.is_some());
        assert!(named(&screen, "u1000").0.is_some());
        assert_eq!(named(&screen, "u1099").0, None);
    }

    /// 目次と同じく本の中の場所を指す項目（ページの一覧、読み上げ音声の区間）は、要素の id で
    /// 字の範囲を聞き、その範囲を持つ節を聞く。
    fn node_at_fragment<'a>(tree: &'a A11yTree, fragment: &str) -> A11yNode<'a> {
        let range = tree.range_of_element_id(fragment).expect("id");
        tree.node_for_range(range).expect("range")
    }

    #[test]
    fn a_page_list_entry_finds_its_page_break_node() {
        let tree = tree(
            r#"<p>前の頁。</p><p><span epub:type="pagebreak" id="p2" title="2"></span>次の頁。</p>"#,
        );
        let page = node_at_fragment(&tree, "p2");
        assert_eq!(page.role(), A11yRole::PageBreak);
        assert_eq!(page.element_id(), Some("p2"));
        assert_eq!(page.label(), Some("2"));
    }

    #[test]
    fn a_note_reference_finds_the_note_body_node() {
        let chapter = ChapterPart {
            xhtml: concat!(
                r##"<html xmlns:epub="http://www.idpf.org/2007/ops"><body>"##,
                r##"<p>本文<a epub:type="noteref" href="#n1">1</a></p>"##,
                r##"<aside epub:type="footnote" id="n1"><p>注の一。</p><p>注の二。</p></aside>"##,
                r##"</body></html>"##,
            )
            .to_string()
            .into(),
            href: "c.xhtml".to_string(),
            ..ChapterPart::default()
        };
        let mut book = Book::default();
        book.chapters.push(chapter);
        let tree = accessibility_tree(&book, 0).expect("chapter 0");
        let note = book
            .footnote_for_href("c.xhtml#n1")
            .expect("read")
            .expect("note");
        let node = tree.node_for_range(note.range).expect("node");
        assert_eq!(node.role(), A11yRole::Note);
        assert_eq!(node.element_id(), Some("n1"));
    }

    #[test]
    fn a_media_overlay_clip_finds_its_node() {
        let tree = tree(r#"<p id="s1">一文目。</p><p><span id="s2">二文目。</span>続き。</p>"#);
        // 段落全体を指す区間は、その段落の中の字の節が返る。
        let node = node_at_fragment(&tree, "s1");
        assert_eq!(node.text(), "一文目。");
        assert_eq!(node.parent().and_then(|p| p.element_id()), Some("s1"));
        // 節にならない span を指す区間は、その字をすべて持つ節が返る。
        let clip = tree.range_of_element_id("s2").expect("s2");
        let node = node_at_fragment(&tree, "s2").range();
        assert!(node.range().start() <= clip.range().start());
        assert!(node.range().end() >= clip.range().end());
    }

    #[test]
    fn an_image_only_chapter_has_image_nodes() {
        let tree = tree(r#"<div><img src="p.png" alt="扉の絵"/></div>"#);
        let image = tree
            .root()
            .descendants()
            .find(|n| n.role() == A11yRole::Image)
            .expect("image");
        assert_eq!(image.label(), Some("扉の絵"));
    }

    #[cfg(feature = "pdf")]
    #[test]
    fn a_pdf_page_has_a_tree_of_its_text_or_picture() {
        // 字の層のあるページは段落になる。
        let open = |bytes: Vec<u8>| {
            crate::pdf::parse_pdf_book(&bytes, std::path::Path::new("a.pdf"), None, true)
                .expect("pdf")
                .into_book()
        };
        let text = accessibility_tree(&open(crate::pdf::tests::sample_pdf()), 0).expect("page 1");
        assert!(text
            .root()
            .descendants()
            .any(|n| n.role() == A11yRole::Paragraph));
        assert!(text
            .root()
            .descendants()
            .any(|n| n.text().contains("Hello PDF")));
        let scanned =
            accessibility_tree(&open(crate::pdf::upright::tests::turned_pdf()), 0).expect("page 1");
        assert!(scanned.root().descendants().any(|n| n.text() == "A"));
    }

    #[test]
    fn containers_nest_and_text_splits_at_links_and_styles() {
        let tree = tree(
            "<section><h2>見出し</h2><p>a<em>b</em>c<a href=\"#x\">d</a><br/>e</p></section>\
             <ul><li>f</li><li><p>g</p></li></ul>",
        );
        assert_eq!(
            shape(tree.root()),
            "Document(Section(Heading(Text:見出し) Paragraph(Text:a Text:b Text:c Link(Text:d) \
             LineBreak Text:e)) List(ListItem(Text:f) ListItem(Paragraph(Text:g))))"
        );
        let styled: Vec<bool> = tree
            .nodes()
            .filter(|n| n.role() == A11yRole::Text)
            .map(|n| n.styles().is_emphasis())
            .collect();
        assert!(styled.contains(&true));
        let heading = tree
            .nodes()
            .find(|n| n.role() == A11yRole::Heading)
            .unwrap();
        assert_eq!(heading.heading_level(), Some(2));
        assert_eq!(heading.list_depth(), None);
        let link = tree.nodes().find(|n| n.role() == A11yRole::Link).unwrap();
        assert_eq!(link.link(), Some("c.xhtml#x"));
        let items: Vec<_> = tree
            .nodes()
            .filter(|n| n.role() == A11yRole::ListItem)
            .filter_map(|n| n.list_depth())
            .collect();
        assert_eq!(items, [1, 1]);
    }

    #[test]
    fn text_is_a_slice_of_the_body_and_ranges_contain_children() {
        let tree = tree(
            "<p>ab  \n cd<ruby>漢<rt>かん</rt></ruby></p>\
             <table><tr><td>x</td><td></td></tr></table><hr/><p>z</p>",
        );
        let plain = tree.parsed.plain_text.clone();
        for node in tree.nodes() {
            let range = node.range().range();
            let (start, end) = (range.start().get(), range.end().get());
            if !node.text().is_empty() {
                let want: String = plain.chars().skip(start).take(end - start).collect();
                assert_eq!(node.text(), want);
            }
            if let Some(parent) = node.parent() {
                let outer = parent.range().range();
                assert!(
                    outer.start().get() <= start && end <= outer.end().get(),
                    "{node:?}"
                );
            }
        }
        assert_eq!(
            shape(tree.root()),
            "Document(Paragraph(Text:ab cd Ruby:漢) Table(Row(Cell(Text:x) Cell)) Separator \
             Paragraph(Text:z))"
        );
        let ruby = tree.nodes().find(|n| n.role() == A11yRole::Ruby).unwrap();
        assert_eq!(ruby.reading(), Some("かん"));
        let cell = tree.nodes().find(|n| n.role() == A11yRole::Cell).unwrap();
        assert_eq!(
            cell.range().range().len(),
            2,
            "区切りの字はセルの範囲に入る"
        );
    }

    #[test]
    fn hidden_and_decorative_things_are_left_out() {
        let tree = tree(
            "<p aria-hidden=\"true\">no</p><div hidden=\"\">no</div>\
             <p>a<img src=\"i.png\" alt=\"\"/><img src=\"j.png\" alt=\"図\"/>\
             <img src=\"k.png\"/></p><table role=\"presentation\"><tr><td>t</td></tr></table>",
        );
        assert_eq!(
            shape(tree.root()),
            "Document(Paragraph(Text:a Image Image) Text:t)"
        );
        let labels: Vec<_> = tree
            .nodes()
            .filter(|n| n.role() == A11yRole::Image)
            .map(|n| n.label())
            .collect();
        assert_eq!(labels, [Some("図"), None]);
    }

    #[test]
    fn ids_are_unique_and_stay_the_same() {
        let body = "<p><a href=\"#a\">x<em>y</em></a></p><p><a href=\"#a\">z</a>\
                    <q>w</q><img src=\"i.png\" alt=\"i\"/><img src=\"i.png\" alt=\"i\"/></p>\
                    <table><tr><td>1</td><td>2</td></tr></table>";
        let one = tree(body);
        let mut ids: Vec<u64> = one.nodes().map(|n| n.id().get()).collect();
        let again: Vec<u64> = tree(body).nodes().map(|n| n.id().get()).collect();
        assert_eq!(ids, again);
        let len = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), len, "{:?}", shape(one.root()));
    }

    #[test]
    fn list_items_know_their_place_and_number() {
        let tree = tree(
            "<ol start=\"3\"><li>a</li><li value=\"9\">b</li><li>c</li></ol>\
             <ol reversed=\"\"><li>d</li><li>e</li></ol><ul><li>f</li></ul>",
        );
        let got: Vec<(usize, usize, Option<i64>)> = tree
            .nodes()
            .filter_map(|n| {
                let at = n.set_position()?;
                Some((at.index(), at.size(), n.ordinal()))
            })
            .collect();
        assert_eq!(
            got,
            [
                (1, 3, Some(3)),
                (2, 3, Some(9)),
                (3, 3, Some(10)),
                (1, 2, Some(2)),
                (2, 2, Some(1)),
                (1, 1, None),
            ]
        );
    }

    #[test]
    fn cells_know_their_place_and_headers() {
        let tree = tree(
            "<table><tr><th>A</th><th colspan=\"2\">B</th></tr>\
             <tr><th scope=\"row\" rowspan=\"2\">R</th><td>1</td><td>2</td></tr>\
             <tr><td>3</td><td headers=\"x\">4</td></tr><tr><td id=\"x\">5</td></tr></table>",
        );
        let table = tree.nodes().find(|n| n.role() == A11yRole::Table).unwrap();
        let grid = table.table().unwrap();
        assert_eq!((grid.rows(), grid.columns()), (4, 3));
        let text = |n: A11yNode<'_>| {
            n.descendants()
                .map(|c| c.text().to_string())
                .collect::<String>()
        };
        let place: Vec<(String, usize, usize, usize, usize)> = tree
            .nodes()
            .filter_map(|n| {
                let c = n.cell()?;
                Some((text(n), c.row(), c.column(), c.row_span(), c.column_span()))
            })
            .collect();
        assert_eq!(place[1], ("B".to_string(), 0, 1, 1, 2));
        assert_eq!(place[2], ("R".to_string(), 1, 0, 2, 1));
        assert_eq!(place[5], ("3".to_string(), 2, 1, 1, 1));
        let grid_of = table.table().expect("table");
        let two = grid_of.cell_at(1, 2).expect("cell").cell().unwrap();
        assert_eq!(two.column_headers().map(text).collect::<Vec<_>>(), ["B"]);
        assert_eq!(two.row_headers().map(text).collect::<Vec<_>>(), ["R"]);
        assert_eq!(text(grid_of.cell_at(2, 0).unwrap()), "R");
        assert_eq!(text(grid_of.cell_at(3, 0).unwrap()), "5");
        assert_eq!(grid_of.cell_at(3, 1), None);
        let rows: Vec<_> = tree.nodes().filter_map(|n| n.row_index()).collect();
        assert_eq!(rows, [0, 1, 2, 3]);
        assert_eq!(
            grid.column_headers().map(text).collect::<Vec<_>>(),
            ["A", "B"]
        );
        assert_eq!(grid.row_headers().map(text).collect::<Vec<_>>(), ["R"]);
    }

    #[test]
    fn visible_text_converts_between_offsets_and_positions() {
        let tree = tree("<p>a𠮷<img src=\"i.png\" alt=\"i\"/><ruby>漢<rt>かん</rt></ruby>b</p>");
        let p = tree
            .nodes()
            .find(|n| n.role() == A11yRole::Paragraph)
            .unwrap();
        let text = p.visible_text();
        assert_eq!(text.to_string(), "a𠮷漢b");
        assert_eq!(text.len(A11yTextUnit::Char), 4);
        assert_eq!(text.len(A11yTextUnit::Utf16), 5);
        assert_eq!(text.len(A11yTextUnit::Utf8), 1 + 4 + 3 + 1);
        for unit in [A11yTextUnit::Char, A11yTextUnit::Utf16, A11yTextUnit::Utf8] {
            let mut at = 0;
            for (i, c) in "a𠮷漢b".chars().enumerate() {
                let position = text.position_at(at, unit).unwrap();
                assert_eq!(position.char_offset.get(), i, "{unit:?}");
                assert_eq!(text.offset_of(position, unit), Some(at), "{unit:?}");
                at += unit.length(c);
            }
            assert_eq!(text.position_at(at, unit).unwrap().char_offset.get(), 4);
            assert_eq!(text.position_at(at + 1, unit), None);
        }
        // 字の中を指す番号は、その字の位置。
        let inside = text.position_at(2, A11yTextUnit::Utf16).unwrap();
        assert_eq!(inside.char_offset.get(), 1);
    }

    #[test]
    fn direction_follows_dir_and_vertical_books() {
        let body = "<p>a</p><p dir=\"rtl\">b<span dir=\"ltr\">c</span></p>";
        let horizontal = tree(body);
        let got: Vec<A11yDirection> = horizontal
            .nodes()
            .filter(|n| n.role() == A11yRole::Text)
            .map(|n| n.direction())
            .collect();
        assert_eq!(
            got,
            [
                A11yDirection::LeftToRight,
                A11yDirection::RightToLeft,
                A11yDirection::LeftToRight,
            ]
        );
        let chapter = ChapterPart {
            xhtml: format!("<html><body>{body}</body></html>").into(),
            ..ChapterPart::default()
        };
        let mut book = Inner {
            vertical: true,
            ..Inner::default()
        }
        .into_test_book();
        book.chapters.push(chapter);
        let vertical = accessibility_tree(&book, 0).unwrap();
        assert!(vertical
            .nodes()
            .all(|n| n.direction() == A11yDirection::TopToBottom));
    }

    #[test]
    fn svg_and_media_have_names_and_sources() {
        let tree = tree(
            "<p><svg><title>図 &amp; 表</title><text>x</text></svg>\
             <svg><text>a</text><text>b</text></svg><svg></svg></p>\
             <video src=\"v.mp4\" aria-label=\"映像\">控え</video>",
        );
        let labels: Vec<Option<&str>> = tree
            .nodes()
            .filter(|n| n.role() == A11yRole::Image)
            .map(|n| n.label())
            .collect();
        assert_eq!(labels, [Some("図 & 表"), Some("a b"), None]);
        let video = tree.nodes().find(|n| n.role() == A11yRole::Video).unwrap();
        assert_eq!(video.media_source(), Some("v.mp4"));
        assert_eq!(video.label(), Some("映像"));
    }

    #[test]
    fn a_chapter_that_lost_attributes_is_marked_truncated() {
        assert!(!tree("<p>a</p>").is_truncated());
        let many: String = (0..40).map(|i| format!(" data-{i}=\"1\"")).collect();
        assert!(tree(&format!("<p{many}>a</p>")).is_truncated());
    }

    #[test]
    fn lookups_follow_ranges() {
        let tree = tree("<p id=\"p\">ab</p><p>c<img src=\"i.png\" alt=\"i\"/>d</p>");
        let chapter = 0;
        let at = |o| BookPosition::new(chapter, CharOffset::new(o));
        assert_eq!(tree.node_at(at(0)).unwrap().text(), "ab");
        assert_eq!(tree.node_at(at(3)).unwrap().text(), "c");
        assert_eq!(tree.node_at(at(999)).unwrap().text(), "d");
        assert_eq!(tree.node_at(at(2)).unwrap().role(), A11yRole::Document);
        assert_eq!(tree.by_element_id("p").unwrap().role(), A11yRole::Paragraph);
        let found: Vec<A11yRole> = tree
            .nodes_in(ChapterRange::new(
                chapter,
                TextRange::new(CharOffset::new(3), CharOffset::new(5)),
            ))
            .map(|n| n.role())
            .collect();
        assert_eq!(found, [A11yRole::Text, A11yRole::Image, A11yRole::Text]);
        assert!(accessibility_tree(&Book::default(), 0).is_none());
    }

    #[test]
    fn a_break_in_the_base_of_ruby_is_a_line_break_node() {
        for vertical in [false, true] {
            let shown = tree_in(vertical, "<p>前<ruby>漢<br/>字<rt>かんじ</rt></ruby>後</p>");
            assert_eq!(
                shape(shown.root()),
                "Document(Paragraph(Text:前 Ruby:漢\n字(Text:漢 LineBreak Text:字) Text:後))"
            );
            let ruby = shown.nodes().find(|n| n.role() == A11yRole::Ruby).unwrap();
            assert_eq!(ruby.reading(), Some("かんじ"));
            assert_eq!(ruby.visible_text().to_string(), "漢字");

            let hidden = tree_in(
                vertical,
                "<p><ruby>漢<br hidden=\"\"/>字<rt>かんじ</rt></ruby></p>",
            );
            assert!(hidden.nodes().all(|n| n.role() != A11yRole::LineBreak));
            let ruby = hidden.nodes().find(|n| n.role() == A11yRole::Ruby).unwrap();
            assert_eq!(ruby.visible_text().to_string(), "漢字");
        }
    }

    #[test]
    fn a_link_opened_inside_ruby_is_a_link_node() {
        for vertical in [false, true] {
            // 親の字の全部が 1 つの `a` の中。
            let whole = tree_in(
                vertical,
                "<p><ruby><a href=\"#x\">漢字</a><rt>かんじ</rt></ruby></p>",
            );
            assert_eq!(shape(whole.root()), "Document(Paragraph(Link(Ruby:漢字)))");
            let ruby = whole.nodes().find(|n| n.role() == A11yRole::Ruby).unwrap();
            assert_eq!(ruby.reading(), Some("かんじ"));
            assert_eq!(ruby.parent().unwrap().link(), Some("c.xhtml#x"));

            // 一部だけが `a` の中。読みはルビが持ち、字は 1 度だけ数える。
            let part = tree_in(
                vertical,
                "<p><ruby>東<a href=\"#x\">京</a><rt>とうきょう</rt></ruby>へ</p>",
            );
            assert_eq!(
                shape(part.root()),
                "Document(Paragraph(Ruby:東京(Text:東 Link(Text:京)) Text:へ))"
            );
            let ruby = part.nodes().find(|n| n.role() == A11yRole::Ruby).unwrap();
            assert_eq!(ruby.reading(), Some("とうきょう"));
            let paragraph = ruby.parent().unwrap().visible_text();
            assert_eq!(paragraph.to_string(), "東京へ");
            assert_eq!(paragraph.len(A11yTextUnit::Char), 3);
            assert_eq!(ruby.visible_text().to_string(), "東京");
            let at = paragraph.position_at(2, A11yTextUnit::Char).unwrap();
            assert_eq!(paragraph.offset_of(at, A11yTextUnit::Char), Some(2));
            let second = paragraph.position_at(1, A11yTextUnit::Char).unwrap();
            assert_eq!(part.node_at(second).unwrap().text(), "京");

            // 熟語ルビと、隣り合う 2 つの `a`。
            let jukugo = tree_in(
                vertical,
                "<p><ruby><a href=\"#x\">東</a><rt>とう</rt>\
                 <a href=\"#y\">京</a><rt>きょう</rt></ruby></p>",
            );
            let links: Vec<_> = jukugo.nodes().filter_map(|n| n.link()).collect();
            assert_eq!(links, ["c.xhtml#x", "c.xhtml#y"]);
            let readings: Vec<_> = jukugo.nodes().filter_map(|n| n.reading()).collect();
            // 解析は熟語ルビを 1 つのルビにするので、読みは 1 つ。
            assert_eq!(readings, ["とうきょう"]);
            let two = tree_in(
                vertical,
                "<p><ruby><a href=\"#x\">東</a><a href=\"#y\">京</a>\
                 <rt>とうきょう</rt></ruby></p>",
            );
            assert_eq!(
                shape(two.root()),
                "Document(Paragraph(Ruby:東京(Link(Text:東) Link(Text:京))))"
            );
        }
    }

    #[test]
    fn the_language_follows_the_one_given_to_the_book() {
        let mut book = Book::default();
        book.metadata.language = Some("ja".to_string());
        book.chapters.push(ChapterPart {
            xhtml: "<html><body><p>字</p></body></html>".to_string().into(),
            ..ChapterPart::default()
        });
        let language = |book: &Book| {
            let tree = accessibility_tree(book, 0).expect("chapter 0");
            tree.root().language().map(str::to_string)
        };
        assert_eq!(language(&book).as_deref(), Some("ja"));
        assert_eq!(language(&book.with_language("ko")).as_deref(), Some("ko"));
        assert_eq!(language(&book.without_language()), None);
    }

    #[test]
    fn marks_and_languages_inside_ruby_follow_their_part() {
        let tree = tree(
            "<p><ruby>漢<em lang=\"zh\">字</em><rt>かんじ<a href=\"#x\">注</a></rt></ruby></p>",
        );
        assert!(tree.nodes().all(|n| n.link().is_none()));
        let texts: Vec<_> = tree
            .nodes()
            .filter(|n| n.role() == A11yRole::Text)
            .collect();
        assert_eq!(texts.len(), 2);
        assert!(!texts[0].styles().is_emphasis());
        assert!(texts[1].styles().is_emphasis());
        assert_eq!(texts[1].language(), Some("zh"));
    }

    #[test]
    fn a_table_written_with_white_space_matches_the_body_text() {
        let body =
            "<table>\n  <tr>\n    <th scope=\"row\">あ</th>\n    <td>い<br/>う</td>\n  </tr>\n  \
                    <tr>\n    <th scope=\"row\">え</th>\n    <td>お</td>\n  </tr>\n</table>";
        let tree = tree(body);
        let body_text = crate::html::parse_chapter_without_relations(
            &format!("<html><body>{body}</body></html>"),
            "c.xhtml",
        )
        .plain_text;
        let chars: Vec<char> = body_text.chars().collect();
        assert_eq!(tree.root().range().range().end().get(), chars.len());
        for node in tree.nodes().filter(|n| n.role() == A11yRole::Text) {
            let range = node.range().range();
            let slice: String = chars[range.start().get()..range.end().get()]
                .iter()
                .collect();
            assert_eq!(node.text(), slice);
        }
        let cells: Vec<String> = tree
            .nodes()
            .filter(|n| is_cell(n.role()))
            .map(|n| n.visible_text().to_string())
            .collect();
        assert_eq!(cells, ["あ", "いう", "え", "お"]);
        let rows: Vec<usize> = tree
            .nodes()
            .filter(|n| n.role() == A11yRole::Row)
            .map(|n| n.children().count())
            .collect();
        assert_eq!(rows, [2, 2]);
    }

    fn text_of(node: A11yNode<'_>) -> String {
        node.visible_text().to_string()
    }

    fn headers_of(node: A11yNode<'_>) -> (Vec<String>, Vec<String>) {
        let cell = node.cell().expect("cell");
        (
            cell.row_headers().map(text_of).collect(),
            cell.column_headers().map(text_of).collect(),
        )
    }

    fn cell_of<'a>(tree: &'a A11yTree, want: &str) -> A11yNode<'a> {
        tree.nodes()
            .find(|n| n.cell().is_some() && text_of(*n) == want)
            .expect("cell")
    }

    #[test]
    fn a_header_cell_without_scope_heads_a_row_or_a_column_by_its_neighbors() {
        let tree = tree(
            "<table><tr><th>隅</th><th>列</th></tr><tr><th>行</th><td>値</td></tr></table>\
             <table><tr><th>迷</th><td>x</td></tr><tr><td>y</td><td>z</td></tr></table>",
        );
        assert_eq!(cell_of(&tree, "隅").role(), A11yRole::ColumnHeader);
        assert_eq!(cell_of(&tree, "列").role(), A11yRole::ColumnHeader);
        assert_eq!(cell_of(&tree, "行").role(), A11yRole::RowHeader);
        assert_eq!(
            headers_of(cell_of(&tree, "値")),
            (vec!["行".to_string()], vec!["列".to_string()])
        );
        // 行にも列にもデータのセルがある `th` は、どちらの見出しでもない。
        assert_eq!(cell_of(&tree, "迷").role(), A11yRole::Cell);
        assert_eq!(headers_of(cell_of(&tree, "z")), (vec![], vec![]));
    }

    #[test]
    fn a_header_of_the_same_width_behind_data_is_hidden_by_a_nearer_one() {
        let tree = tree(
            "<table><tr><th scope=\"col\">上</th></tr><tr><td>1</td></tr>\
             <tr><th scope=\"col\">下</th></tr><tr><td>2</td></tr></table>",
        );
        assert_eq!(headers_of(cell_of(&tree, "2")).1, ["下"]);
        assert_eq!(headers_of(cell_of(&tree, "1")).1, ["上"]);
    }

    fn header_rows_table(rows: usize) -> String {
        let mut body = String::from("<table>");
        for i in 0..rows {
            body.push_str(&format!("<tr><th>h{i}</th><td>v{i}</td></tr>"));
        }
        body.push_str("</table>");
        body
    }

    #[test]
    fn a_table_of_row_headers_without_scope_gives_each_row_its_own_header() {
        let tree = tree(&header_rows_table(200));
        for i in [0, 100, 199] {
            assert_eq!(
                headers_of(cell_of(&tree, &format!("v{i}"))),
                (vec![format!("h{i}")], vec![])
            );
        }
        assert!(!tree.is_truncated());
    }

    #[test]
    fn finding_headers_grows_with_the_number_of_rows() {
        for body in [
            header_rows_table,
            // 見出しの行が何度も挟まる表。
            |rows| {
                let mut body = String::from("<table>");
                for i in 0..rows {
                    let tag = if i % 2 == 0 { "th" } else { "td" };
                    body.push_str(&format!("<tr><{tag}>c{i}</{tag}></tr>"));
                }
                body.push_str("</table>");
                body
            },
        ] {
            let work = |rows| {
                HEADER_WORK.with(|w| w.set(0));
                tree(&body(rows));
                HEADER_WORK.with(std::cell::Cell::get)
            };
            let (small, large) = (work(2000), work(4000));
            assert!(large <= small * 9 / 4, "{small} {large}");
        }
    }

    #[test]
    fn ids_lead_back_to_nodes_and_the_first_element_wins() {
        let tree = tree("<p id=\"a\">1</p><p id=\"a\">2</p><p id=\"b\">3</p>");
        for node in tree.nodes() {
            assert_eq!(tree.by_id(node.id()), Some(node));
        }
        assert_eq!(text_of(tree.by_element_id("a").unwrap()), "1");
        assert_eq!(text_of(tree.by_element_id("b").unwrap()), "3");
        assert_eq!(tree.by_element_id("c"), None);
    }

    #[test]
    fn a_link_that_holds_only_a_decorative_image_stays_without_children() {
        let tree = tree("<p>前<a href=\"#x\"><img src=\"a.png\" alt=\"\"/></a></p>");
        let link = tree
            .nodes()
            .find(|n| n.role() == A11yRole::Link)
            .expect("link");
        assert_eq!(link.link(), Some("c.xhtml#x"));
        assert_eq!(link.children().count(), 0);
        assert!(tree.nodes().all(|n| n.role() != A11yRole::Image));
    }

    #[test]
    fn a_quotation_is_marked() {
        let tree = tree("<p><q>引</q></p>");
        assert!(tree.nodes().any(|n| n.styles().is_quotation()));
    }

    #[test]
    fn dropped_empty_containers_leave_no_data_behind() {
        let tree = tree("<p></p><p> </p><p>a</p><p></p>");
        let used = tree.nodes.iter().filter(|n| n.rare < BARE).count();
        assert_eq!(tree.rare.len(), used);
    }

    #[test]
    fn nodes_that_only_name_their_element_keep_no_extra_data() {
        let tree = tree("<p id=\"a\">x<br/>y</p><p>z</p><hr/><div><p>w</p></div>");
        assert_eq!(tree.rare.len(), 0);
        let p = tree.by_element_id("a").unwrap();
        assert_eq!((p.element_name(), p.element_id()), (Some("p"), Some("a")));
        let item = self::tree("<div><li>x</li></div>");
        let item = item
            .nodes()
            .find(|n| n.role() == A11yRole::ListItem)
            .unwrap();
        assert_eq!(item.list_depth(), Some(0));
    }

    #[allow(dead_code)]
    mod html_cases {
        include!("../../tests/html-cases/cases.rs");
    }

    struct Case {
        chapter_xhtml: String,
        tree: A11yTree,
    }

    /// 合成の章の一覧の全部。
    fn cases_trees() -> Vec<Case> {
        let mut chapters: Vec<String> = html_cases::cases()
            .into_iter()
            .map(|c| format!("<html><body>{}</body></html>", c.body))
            .collect();
        chapters.extend(html_cases::raw_cases().into_iter().map(|c| c.xhtml));
        chapters.push(
            "<html><body><p>a<br/><br/><img src=\"1\"/><img src=\"2\"/>b<em>c<br/></em></p>\
             <ul><li></li><li>d</li></ul></body></html>"
                .to_string(),
        );
        chapters
            .into_iter()
            .map(|xhtml| {
                let chapter = ChapterPart {
                    xhtml: xhtml.clone().into(),
                    href: "c.xhtml".to_string(),
                    ..ChapterPart::default()
                };
                let mut book = Book::default();
                book.chapters.push(chapter);
                Case {
                    tree: accessibility_tree(&book, 0).expect("chapter 0"),
                    chapter_xhtml: xhtml,
                }
            })
            .collect()
    }

    #[test]
    fn ids_do_not_collide() {
        for Case { tree, .. } in cases_trees() {
            let mut ids: Vec<u64> = tree.nodes().map(|n| n.id().get()).collect();
            let count = ids.len();
            ids.sort_unstable();
            ids.dedup();
            assert_eq!(ids.len(), count);
        }
    }

    #[test]
    fn looking_up_a_position_or_a_range_matches_looking_at_every_node() {
        for Case { tree, .. } in cases_trees() {
            let chars = tree.offsets.len() - 1;
            let step = (chars / 200).max(1);
            for at in (0..chars).step_by(step) {
                let slow = tree
                    .nodes()
                    .filter(|n| {
                        let r = n.range().range();
                        r.start().get() <= at && at < r.end().get()
                    })
                    .last()
                    .map_or(0, A11yNode::index);
                let position = BookPosition::new(0, CharOffset::new(at));
                assert_eq!(tree.node_at(position).map(A11yNode::index), Some(slow));
                for length in [0, 1, 7] {
                    let to = (at + length).min(chars);
                    let range = ChapterRange::new(
                        0,
                        TextRange::new(CharOffset::new(at), CharOffset::new(to)),
                    );
                    let slow: Vec<usize> = tree
                        .nodes()
                        .filter(|n| {
                            let r = n.range().range();
                            let (start, end) = (r.start().get(), r.end().get());
                            n.children().next().is_none()
                                && if start == end {
                                    at <= start && start < to
                                } else {
                                    start < to && at < end
                                }
                        })
                        .map(A11yNode::index)
                        .collect();
                    let fast: Vec<usize> = tree.nodes_in(range).map(A11yNode::index).collect();
                    assert_eq!(fast, slow, "{at}..{to}");
                }
            }
        }
    }

    #[test]
    fn the_tree_reads_the_same_body_text_as_the_search_does() {
        for tree in cases_trees() {
            let xhtml = &tree.chapter_xhtml;
            let body = crate::html::parse_chapter_without_relations(xhtml, "c.xhtml").plain_text;
            assert_eq!(tree.tree.parsed.plain_text, body);
        }
    }

    /// 組版が置いた表と、木の表の升目。表は文書の順に（行、列、横の幅、縦の幅）。
    type Grids = Vec<Vec<(usize, usize, usize, usize)>>;

    fn grids(body: &str) -> (Grids, Grids) {
        let chapter = ChapterPart {
            xhtml: format!("<html><body>{body}</body></html>").into(),
            href: "c.xhtml".to_string(),
            linear: true,
            ..ChapterPart::default()
        };
        let mut book = Book::default();
        book.chapters.push(chapter);
        // 枠の無い 1 升の表は升目を組まないので、枠を付けて表のまま組ませる。
        book.css = "td { border: 1px solid }".to_string();
        let tree = accessibility_tree(&book, 0).expect("chapter 0");
        let ours = tree
            .nodes()
            .filter_map(A11yNode::table)
            .map(|table| {
                table
                    .data
                    .cells
                    .iter()
                    .filter_map(|&at| A11yNode { tree: &tree, at }.cell())
                    .map(|c| (c.row(), c.column(), c.column_span(), c.row_span()))
                    .collect()
            })
            .collect();
        let mut engine = crate::Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        engine
            .load_user_font_bytes(include_bytes!("../../tests/fonts/HayateTestSerif.ttf"))
            .expect("font");
        let mut session = engine.session(book).expect("session");
        crate::layout::PLACED_TABLES.with(|t| t.borrow_mut().clear());
        session
            .layout(&crate::LayoutSettings::default())
            .expect("layout");
        let mut theirs: Grids =
            crate::layout::PLACED_TABLES.with(|t| std::mem::take(&mut *t.borrow_mut()));
        theirs.dedup();
        (ours, theirs)
    }

    /// 組版の升目が木と合わない形（理由、本文）。木は HTML の表のとおりで、違いは組版の作り。
    /// 組版が直ったら、`table_cells_are_placed_as_the_layout_places_them` へ移す。
    const LAYOUT_DIFFERS: [(&str, &str); 2] = [
        (
            "入れ子の表: 組版は中の表で外の表を分ける",
            "<table><tr><td>a<table><tr><td>in</td></tr></table></td><td>b</td></tr>\
             <tr><td>c</td><td>d</td></tr></table>",
        ),
        (
            "先に書いた tfoot: 組版は表の終わりに置く",
            "<table><tfoot><tr><td>f</td><td>g</td></tr></tfoot>\
             <tbody><tr><td>b</td></tr></tbody></table>",
        ),
    ];

    #[test]
    fn known_table_differences_from_the_layout_are_still_there() {
        for (why, body) in LAYOUT_DIFFERS {
            let (ours, theirs) = grids(body);
            assert_ne!(ours, theirs, "{why}");
        }
    }

    /// 表の升目は組版と同じになる。
    #[test]
    fn table_cells_are_placed_as_the_layout_places_them() {
        let mut bodies: Vec<String> = [
            "<table><tr><th>A</th><th colspan=\"2\">B</th></tr><tr><th rowspan=\"2\">R</th>\
             <td>1</td><td>2</td></tr><tr><td>3</td><td>4</td></tr></table>",
            "<table><thead><tr><th>h</th></tr></thead><tfoot><tr><td>f</td></tr></tfoot>\
             <tbody><tr><td>b</td></tr></tbody></table>",
            "<table><tr>x<td>a</td></tr></table>",
            "<table><tr><td>a</td></tr></table><table><tr><td>b</td><td>c</td></tr></table>",
            "<table><tr></tr><tr><td>a</td></tr><tr/><tr><td>b</td></tr></table>",
            "<table><tr><td/><td>a</td></tr><tr><td></td><td></td></tr></table>",
            "<table><caption>c</caption><tr><td>a</td></tr></table>",
            "<table>\n <tr>\n  <td>a<br/>b</td>\n  <td>c</td>\n </tr>\n</table>",
            "<table><tr><td>a</td></tr><tr><td>b</td><td>c</td></tr></table>",
            "<table><tr><td><p>a</p><p>b</p></td><td>c</td></tr></table>",
            "<table><tr><td>a</td></tr></table><table><tr><td>b</td><td>c</td></tr></table>",
            // `rowspan` は行の集まりの終わりで切る。
            "<table><tr><td rowspan=\"9\">a</td><td>b</td></tr></table>",
            "<table><tbody><tr><td rowspan=\"9\">a</td><td>b</td></tr><tr><td>c</td></tr></tbody>\
             <tbody><tr><td>d</td><td>e</td></tr></tbody></table>",
            "<table><thead><tr><th rowspan=\"0\">h</th><th>i</th></tr></thead>\
             <tbody><tr><td rowspan=\"0\">a</td><td>b</td></tr><tr><td>c</td></tr>\
             <tr><td>d</td></tr></tbody><tfoot><tr><td>f</td></tr></tfoot></table>",
            "<table><tr><td rowspan=\"0\">a</td><td>b</td></tr><tr><td>c</td></tr></table>",
        ]
        .map(str::to_string)
        .to_vec();
        bodies.extend(
            html_cases::cases()
                .into_iter()
                .filter(|c| c.body.contains("<table"))
                .map(|c| c.body),
        );
        for body in bodies {
            let (ours, theirs) = grids(&body);
            assert_eq!(ours, theirs, "{body}");
        }
    }

    /// 章を 1 つか 2 つ持つ本の、設定に合わせた木。
    fn screen(chapters: &[&str], settings: &LayoutSettings, options: &A11yOptions) -> A11yTree {
        let mut book = Book::default();
        for (i, body) in chapters.iter().enumerate() {
            book.chapters.push(crate::book::ChapterPart {
                xhtml: format!("<html><body>{body}</body></html>").into(),
                href: ["c.xhtml", "d.xhtml"][i].to_string(),
                linear: true,
                ..crate::book::ChapterPart::default()
            });
        }
        let engine = crate::Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        let mut session = engine.session(book).expect("session");
        session
            .accessibility_tree(0, settings, options)
            .expect("chapter 0")
    }

    /// 木の字を画面の順に並べる。項目は印、生成した字はその字。
    fn drawn_by_tree(node: A11yNode<'_>, out: &mut String) {
        if let Some(marker) = node.marker() {
            out.push_str(marker);
        }
        if let Some(text) = node.generated_text() {
            out.push_str(text);
        }
        if node.children().next().is_none() {
            out.push_str(node.text());
        }
        for child in node.children() {
            drawn_by_tree(child, out);
        }
    }

    /// 本の CSS `css` の章 `body` を組み、画面の字と木の字を、空白を除いて返す。横と縦で同じことも
    /// 確かめる。ルビの読みは出さない。
    fn screen_and_tree(body: &str, css: &str) -> (String, String) {
        screen_and_tree_with(body, css, false)
    }

    /// `screen_and_tree` で、`ruby_visible` を選ぶ。ルビの読みは `る` だけにして、画面の字から除く。
    fn screen_and_tree_with(body: &str, css: &str, ruby_visible: bool) -> (String, String) {
        // くじで作る章の全部で、木の番号が重ならないことも見る。
        let [horizontal, vertical] = [false, true].map(|vertical| {
            let book = crate::book::Inner {
                vertical,
                chapters: vec![crate::book::ChapterPart {
                    href: "c.xhtml".into(),
                    xhtml: format!("<html><body>{body}</body></html>").into(),
                    linear: true,
                    ..crate::book::ChapterPart::default()
                }],
                css: css.to_string(),
                ..Default::default()
            }
            .into_test_book();
            let mut engine = crate::Engine::builder()
                .system_fonts(false)
                .max_layout_threads(1)
                .build();
            let family = engine
                .load_user_font_bytes(include_bytes!("../../tests/fonts/HayateTestSerif.ttf"))
                .expect("font")
                .families[0]
                .clone();
            let settings = LayoutSettings {
                font_family: family,
                page_width: 3000.0,
                page_height: 3000.0,
                ruby_visible,
                ..LayoutSettings::default()
            };
            let mut session = engine.session(book).expect("session");
            let drawn: String = session
                .layout_chapter(0, &settings)
                .expect("layout")
                .pages
                .iter()
                .flat_map(|page| &page.items)
                .filter_map(|item| match item {
                    // `visibility: hidden` の字は、透明で組まれる。
                    crate::display::DisplayItem::Glyph(g) if g.color.to_array()[3] != 0 => {
                        Some(g.ch)
                    }
                    _ => None,
                })
                .filter(|c| !c.is_whitespace() && *c != 'る')
                .collect();
            let tree = session
                .accessibility_tree(0, &settings, &A11yOptions::default())
                .expect("tree");
            let mut told = String::new();
            assert_ids_are_unique(&tree);
            drawn_by_tree(tree.root(), &mut told);
            told.retain(|c| !c.is_whitespace());
            (drawn, told)
        });
        assert_eq!(horizontal, vertical, "{body} {css}");
        horizontal
    }

    #[track_caller]
    fn assert_drawn(body: &str, css: &str, expected: &str) {
        let (drawn, told) = screen_and_tree(body, css);
        assert_eq!(drawn, expected, "画面: {body} {css}");
        assert_eq!(told, expected, "木: {body} {css}");
    }

    #[test]
    fn generated_text_is_what_the_screen_shows() {
        assert_drawn(
            "<p class=\"a\">本<span>文</span></p>",
            ".a::before { content: '【' } .a::after { content: '】' } span::before { content: '〈' }",
            "【本〈文】",
        );
        assert_drawn(
            "<h2>甲</h2><h2>乙</h2>",
            "body { counter-reset: c } h2 { counter-increment: c } \
             h2::before { content: counter(c) '章' }",
            "1章甲2章乙",
        );
        assert_drawn(
            "<div><p>甲</p><div><p>乙</p></div><p class=\"s\">丙</p></div>",
            "div { counter-reset: n } p { counter-increment: n } .s { counter-set: n 7 } \
             p::before { content: counters(n, '.') }",
            "1甲1.1乙1.8丙",
        );
        assert_drawn(
            "<p><q>外<q>内</q></q></p>",
            "q { quotes: '《' '》' '〈' '〉' }",
            "《外〈内〉》",
        );
        assert_drawn(
            "<p><q>引</q></p>",
            "q::before { content: open-quote } q::after { content: close-quote }",
            "\u{201c}引\u{201d}",
        );
        assert_drawn(
            "<p>前</p><p class=\"r\">消える</p><p data-n=\"名\" class=\"t\">後</p>",
            ".r { content: '替わり' } .t::before { content: attr(data-n) }",
            "前替わり名後",
        );
        assert_drawn(
            "<table><tr><td>甲</td><td>乙</td></tr></table><p>x<span class=\"n\">隠</span></p>",
            "td::before { content: '*' } .n { display: none } .n::before { content: '!' }",
            "*甲*乙x",
        );
        assert_drawn(
            "<div class=\"h\"><p>隠</p></div><p><span class=\"c\">中</span>外</p>",
            "p::before { content: '+' } .h { content-visibility: hidden } \
             .c { display: contents } .c::after { content: '-' }",
            "+中-外",
        );
        assert_drawn(
            "<p><ruby><span>漢</span>字<rt>かんじ</rt></ruby>だ</p>",
            "span::before { content: '（' }",
            "（漢字だ",
        );
    }

    #[test]
    fn list_markers_and_numbers_are_those_of_the_screen() {
        assert_drawn(
            "<ol start=\"3\"><li>甲<ol reversed><li>乙</li><li>丙</li></ol></li>\
             <li value=\"9\">丁</li></ol><ul><li>戊</li></ul>",
            "",
            "3.甲2.乙1.丙9.丁・戊",
        );
        // 中身が全部隠れた項目も、印は画面に出る。
        assert_drawn(
            "<ol><li>甲</li><li><span class=\"d\">乙</span></li></ol>",
            ".d { display: none }",
            "1.甲2.",
        );
        assert_drawn(
            "<ol><li>甲</li><li class=\"s\">乙</li></ol>",
            "ol { counter-reset: list-item 4 } .s { counter-set: list-item 20 }",
            "5.甲20.乙",
        );
        assert_drawn(
            "<ul class=\"m\"><li>甲</li></ul><ol class=\"k\"><li>乙</li></ol>\
             <ul class=\"z\"><li>丙</li></ul>",
            ".m li::marker { content: '→' } .k { list-style-type: cjk-ideographic } \
             .z { list-style-type: none }",
            "→甲一、乙丙",
        );
        let tree = screen(
            &["<ol><li>a</li><li class=\"s\">b</li></ol><ul><li>c</li></ul>"],
            &with_css(".s { counter-set: list-item 7 }"),
            &A11yOptions::default(),
        );
        let items: Vec<(Option<String>, Option<i64>)> = tree
            .nodes()
            .filter(|n| n.role() == A11yRole::ListItem)
            .map(|n| (n.marker().map(str::to_string), n.ordinal()))
            .collect();
        assert_eq!(items[0], (Some("1.".into()), Some(1)));
        assert_eq!(items[1], (Some("7.".into()), Some(7)));
        assert_eq!(items[2].1, None);
        assert!(items[2].0.is_some());
    }

    /// `::marker` だけがある章でも、項目の外の塊の counter は画面と同じに進む。
    #[test]
    fn a_marker_reads_counters_of_blocks_outside_the_list() {
        assert_drawn(
            "<h2>甲</h2><ol><li>乙</li></ol><h2>丙</h2><ol><li>丁</li></ol>",
            "body { counter-reset: s } h2 { counter-increment: s } \
             li::marker { content: counter(s) '.' counter(list-item) }",
            "甲1.1乙丙2.1丁",
        );
    }

    #[test]
    fn the_alternative_text_of_content_is_the_label_of_the_node() {
        let css = with_css(
            "p::before { content: '★' / '星' } p::after { content: '*' / '' } \
             .r { content: '替' / attr(data-n) }",
        );
        let told = screen(
            &["<p>甲</p><p class=\"r\" data-n=\"名\">乙</p>"],
            &css,
            &A11yOptions::default(),
        );
        let generated: Vec<(Option<&str>, Option<&str>)> = told
            .nodes()
            .filter(|n| n.role() == A11yRole::GeneratedText)
            .map(|n| (n.generated_text(), n.label()))
            .collect();
        assert_eq!(
            generated,
            [
                (Some("★"), Some("星")),
                (Some("*"), Some("")),
                (Some("★"), Some("星")),
                (Some("替"), Some("名")),
                (Some("*"), Some("")),
            ]
        );
    }

    /// `limit` 個の項目の上限で、設定に合わせた木を作る。
    fn screen_with_item_limit(body: &str, css: &str, limit: usize) -> A11yTree {
        let mut book = Book::default();
        book.chapters.push(crate::book::ChapterPart {
            xhtml: format!("<html><body>{body}</body></html>").into(),
            href: "c.xhtml".to_string(),
            linear: true,
            ..crate::book::ChapterPart::default()
        });
        let engine = crate::Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .max_display_items(limit)
            .build();
        let mut session = engine.session(book).expect("session");
        session
            .accessibility_tree(0, &with_css(css), &A11yOptions::default())
            .expect("tree")
    }

    #[test]
    fn generated_text_stops_at_the_item_limit_of_the_chapter() {
        // 生成した字 1 つは、字の数 + 1 を使う。`ab` 2 つで 6。
        let body = "<p>甲</p><p>乙</p>";
        let css = "p::before { content: 'ab' }";
        let told = |limit| {
            let tree = screen_with_item_limit(body, css, limit);
            let texts: Vec<String> = tree
                .nodes()
                .filter_map(|n| n.generated_text().map(str::to_string))
                .collect();
            (
                texts.len(),
                tree.is_truncated(),
                tree.limits_reached().to_vec(),
            )
        };
        assert_eq!(told(6), (2, false, vec![]));
        assert_eq!(told(5), (1, true, vec![crate::Limit::GeneratedText]));
        // 代わりの字の空の字も、1 と数える。
        let empty = screen_with_item_limit("<p>甲</p>", "p::before { content: 'a' / '' }", 2);
        assert!(empty.is_truncated());
        let whole = screen_with_item_limit("<p>甲</p>", "p::before { content: 'a' / '' }", 3);
        assert!(!whole.is_truncated());
    }

    /// 上限で引用符の字が入らないかぎは、本の字のまま残す。
    #[test]
    fn a_quote_mark_that_does_not_fit_keeps_the_mark_of_the_book() {
        let told = |css: &str, limit| -> String {
            screen_with_item_limit("<p><q>a</q></p>", css, limit)
                .nodes()
                .filter_map(|n| match n.role() {
                    A11yRole::Text => Some(n.text().to_string()),
                    _ => n.generated_text().map(str::to_string),
                })
                .collect()
        };
        let quotes = "q { quotes: '«' '»' }";
        assert_eq!(told(quotes, 4), "«a»");
        assert_eq!(told(quotes, 3), "«a」");
        assert_eq!(told(quotes, 1), "「a」");
        let pseudo = "q::before { content: '<' } q::after { content: '>' }";
        assert_eq!(told(pseudo, 4), "<a>");
        assert_eq!(told(pseudo, 3), "<a」");
        assert_eq!(told(pseudo, 1), "「a」");
    }

    /// 画面に字の無い `content` も、代わりの文があれば、空の字の節にして読めるようにする。
    #[test]
    fn a_content_without_characters_keeps_its_alternative_text() {
        let told = |content: &str| -> Vec<(String, Option<String>)> {
            let css = format!("p::before {{ content: {content} }}");
            screen(&["<p>甲</p>"], &with_css(&css), &A11yOptions::default())
                .nodes()
                .filter_map(|n| {
                    let label = n.label().map(str::to_string);
                    Some((n.generated_text()?.to_string(), label))
                })
                .collect()
        };
        assert_eq!(
            told("\"\" / \"文\""),
            [(String::new(), Some("文".to_string()))]
        );
        assert_eq!(told("\"\" / \"\""), []);
        assert_eq!(told("\"\""), []);
    }

    /// 生成した字の並びは区切って持つ。区切りをまたいでも順と中身は変わらず、長い代わりの文は
    /// 名前の長さで切る。
    #[test]
    fn many_generated_nodes_keep_their_order_and_long_alternatives_are_cut() {
        let body = format!("<p class=\"a\">甲</p>{}", "<p>甲</p>".repeat(4999));
        let alt = "a".repeat(MAX_LABEL_CHARS + 10);
        let css = format!(
            "p::before {{ content: 'x' }} p::after {{ content: 'y' / 'b' }} \
             .a::after {{ content: 'y' / '{alt}' }}"
        );
        let tree = screen(&[&body], &with_css(&css), &A11yOptions::default());
        let told: Vec<(&str, Option<usize>)> = tree
            .nodes()
            .filter_map(|n| Some((n.generated_text()?, n.label().map(str::len))))
            .collect();
        assert_eq!(told.len(), 10_000);
        assert_eq!(told[..2], [("x", None), ("y", Some(MAX_LABEL_CHARS))]);
        assert!(told[2..]
            .chunks(2)
            .all(|pair| pair == [("x", None), ("y", Some(1))]));
    }

    /// 上限で落とした字は、同じ塊の残りにいくつあっても、木に残らない。
    #[test]
    fn text_dropped_at_the_generated_limit_does_not_stay_in_the_tree() {
        let ruby = format!("<p><ruby>{}<rt>あ</rt></ruby></p>", "<b>甲</b>".repeat(500));
        let inline = format!("<p>{}</p>", "<b>甲</b>".repeat(500));
        for body in [ruby, inline] {
            let css = "b::before { content: 'abcdefghi' / 'jkl' }";
            let tree = screen_with_item_limit(&body, css, 100);
            assert!(tree.is_truncated());
            assert!(!tree.generated_text.is_empty());
            assert!(
                tree.generated_text.len() <= 100,
                "{}",
                tree.generated_text.len()
            );
        }
    }

    /// 上限で字を作るのをやめた後も、項目の番号は画面と同じ決まりで、1 つの一覧の中で変わらない。
    #[test]
    fn items_after_the_generated_limit_keep_the_numbers_of_the_screen() {
        let told = |limit| {
            let tree = screen_with_item_limit(
                "<ol start=\"5\"><li>甲</li><li>乙</li><li>丙</li></ol>",
                "li { counter-increment: list-item 10 }",
                limit,
            );
            let items: Vec<(Option<String>, Option<i64>)> = tree
                .nodes()
                .filter(|n| n.role() == A11yRole::ListItem)
                .map(|n| (n.marker().map(str::to_string), n.ordinal()))
                .collect();
            (items, tree.is_truncated())
        };
        let (whole, cut) = told(1000);
        assert!(!cut);
        assert!(whole.iter().all(|(marker, _)| marker.is_some()));
        let (short, cut) = told(4);
        assert!(cut);
        assert_eq!(short[1].0, None);
        let numbers = |items: &[(Option<String>, Option<i64>)]| -> Vec<Option<i64>> {
            items.iter().map(|i| i.1).collect()
        };
        assert_eq!(numbers(&short), numbers(&whole));
    }

    /// 木の全部の節の番号が重ならないこと。
    fn assert_ids_are_unique(tree: &A11yTree) {
        let mut seen = std::collections::HashSet::new();
        for node in tree.nodes() {
            assert!(
                seen.insert(node.id()),
                "{:?} {:?} has the number of another node",
                node.role(),
                node.generated_text()
            );
        }
    }

    /// 読み取りが足した行（`q` のかぎ）は、同じ要素の番号を持つか、番号が無い。生成した字の節の
    /// 番号は、その形でも重ならない。
    #[test]
    fn generated_nodes_on_rows_of_q_marks_have_their_own_numbers() {
        let quotes = "q { quotes: '«' '»' } ";
        for (body, css) in [
            ("<p><q>a</q><q>b</q></p>", quotes.to_string()),
            (
                "<p><q>a</q></p>",
                format!("{quotes}q::after {{ content: 'x' }}"),
            ),
            (
                "<blockquote><p><q>a</q>、<q>b</q></p></blockquote>",
                "blockquote { quotes: '«' '»' } q::before { content: open-quote }".to_string(),
            ),
        ] {
            let tree = screen(&[body], &with_css(&css), &A11yOptions::default());
            assert!(
                tree.nodes()
                    .filter(|n| n.generated_text().is_some())
                    .count()
                    > 1,
                "{body}"
            );
            assert_ids_are_unique(&tree);
        }
    }

    /// 通し番号が上限を超える要素の生成した字は、節にしない。
    #[test]
    fn generated_text_past_the_element_number_cap_is_not_a_node() {
        /// 途中で失敗しても、上限を戻す。
        struct Restore;
        impl Drop for Restore {
            fn drop(&mut self) {
                TEST_MAX_ELEMENT_NUMBER.with(|cap| cap.set(None));
            }
        }
        TEST_MAX_ELEMENT_NUMBER.with(|cap| cap.set(Some(1)));
        let _restore = Restore;
        let tree = screen(
            &["<p>甲</p><p>乙</p>"],
            &with_css("p::before { content: 'x' }"),
            &A11yOptions::default(),
        );
        let texts = tree
            .nodes()
            .filter(|n| n.generated_text().is_some())
            .count();
        assert_eq!(texts, 1);
        assert!(tree.is_truncated());
        assert_ids_are_unique(&tree);
    }

    /// 代わりの文は `content` 全体に 1 つなので、最初の節にだけ付け、残りは読まない飾り。
    #[test]
    fn the_alternative_text_is_read_once() {
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(4, 4, image::Rgba([0, 0, 0, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("png");
        let book = crate::book::Inner {
            chapters: vec![crate::book::ChapterPart {
                href: "c.xhtml".into(),
                xhtml: "<html><body><p class=\"a\">甲</p><p class=\"b\">乙</p></body></html>"
                    .to_string()
                    .into(),
                linear: true,
                ..crate::book::ChapterPart::default()
            }],
            images: [("p.png".to_string(), Arc::from(png))].into(),
            css: ".a::before { content: '前' url(p.png) '後' / 'まとめ' } \
                  .b::before { content: '★' url(p.png) / '星' }"
                .to_string(),
            ..crate::book::Inner::default()
        }
        .into_test_book();
        let engine = crate::Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        let mut session = engine.session(book).expect("session");
        let tree = session
            .accessibility_tree(0, &LayoutSettings::default(), &A11yOptions::default())
            .expect("tree");
        let read: Vec<Option<&str>> = tree
            .nodes()
            .filter(|n| matches!(n.role(), A11yRole::GeneratedText | A11yRole::Image))
            .map(|n| n.label())
            .collect();
        assert_eq!(
            read,
            [Some("まとめ"), Some(""), Some(""), Some("星"), Some("")]
        );
    }

    /// 要素の `content: url()` は、画面が絵を描かず代わりの字を組むので、木も字の節にする。画面の
    /// 側を直す時は、ここと一緒に直す。
    #[test]
    fn content_url_on_an_element_is_text_on_the_screen_and_in_the_tree() {
        let css = ".x { content: url(p.png) / '絵' }";
        let body = "<p class=\"x\">甲</p>";
        // 画面の字は「絵」。
        assert_drawn(body, css, "絵");
        // 利用者のシートの `url()` は読まないので、本の CSS にして木を作る。
        let book = crate::book::Inner {
            chapters: vec![crate::book::ChapterPart {
                href: "c.xhtml".into(),
                xhtml: format!("<html><body>{body}</body></html>").into(),
                linear: true,
                ..crate::book::ChapterPart::default()
            }],
            css: css.to_string(),
            ..crate::book::Inner::default()
        }
        .into_test_book();
        let engine = crate::Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        let mut session = engine.session(book).expect("session");
        let tree = session
            .accessibility_tree(0, &LayoutSettings::default(), &A11yOptions::default())
            .expect("tree");
        let told: Vec<(A11yRole, Option<&str>, Option<&str>)> = tree
            .nodes()
            .filter(|n| matches!(n.role(), A11yRole::Image | A11yRole::GeneratedText))
            .map(|n| (n.role(), n.generated_text(), n.label()))
            .collect();
        assert_eq!(told, [(A11yRole::GeneratedText, Some("絵"), Some("絵"))]);
    }

    /// `::marker` の代わりの文は `marker_label()`。
    #[test]
    fn the_alternative_text_of_a_marker_is_its_label() {
        let tree = screen(
            &["<ul><li class=\"a\">甲</li><li class=\"b\">乙</li><li>丙</li></ul>"],
            &with_css(".a::marker { content: '•' / '点' } .b::marker { content: '•' / '' }"),
            &A11yOptions::default(),
        );
        let items: Vec<(Option<&str>, Option<&str>)> = tree
            .nodes()
            .filter(|n| n.role() == A11yRole::ListItem)
            .map(|n| (n.marker(), n.marker_label()))
            .collect();
        assert_eq!(items[0], (Some("•"), Some("点")));
        assert_eq!(items[1], (Some("•"), Some("")));
        assert!(items[2].0.is_some() && items[2].1.is_none());
    }

    /// 擬似要素の `content` の絵は、画面に出る時は `Image` の節、読めない時は代わりの字。
    #[test]
    fn a_picture_of_content_is_an_image_node_when_the_screen_draws_it() {
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(4, 4, image::Rgba([0, 0, 0, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("png");
        let book = crate::book::Inner {
            chapters: vec![crate::book::ChapterPart {
                href: "c.xhtml".into(),
                xhtml: "<html><body><p class=\"a\">甲</p><p class=\"b\">乙</p></body></html>"
                    .to_string()
                    .into(),
                linear: true,
                ..crate::book::ChapterPart::default()
            }],
            images: [("p.png".to_string(), Arc::from(png))].into(),
            css: ".a::before { content: url(p.png) / 'ある' } \
                  .b::before { content: url(none.png) / 'ない' }"
                .to_string(),
            ..Default::default()
        }
        .into_test_book();
        let engine = crate::Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        let mut session = engine.session(book).expect("session");
        let tree = session
            .accessibility_tree(0, &LayoutSettings::default(), &A11yOptions::default())
            .expect("tree");
        let told: Vec<(A11yRole, Option<&str>, Option<&str>)> = tree
            .nodes()
            .filter(|n| matches!(n.role(), A11yRole::Image | A11yRole::GeneratedText))
            .map(|n| (n.role(), n.generated_text(), n.label()))
            .collect();
        assert_eq!(
            told,
            [
                (A11yRole::Image, None, Some("ある")),
                (A11yRole::GeneratedText, Some("ない"), Some("ない")),
            ]
        );
    }

    /// counter の名前は章で 64 個まで。組版も木も、後の名前は作らない。
    #[test]
    fn counter_names_past_the_cap_are_not_made_on_the_screen_or_in_the_tree() {
        // 1 つの宣言は 64 個までしか読まないので、2 つの要素に分けて書く。
        let names = |letter: char, count: usize| -> String {
            (1..=count).map(|i| format!("{letter}{i} {i} ")).collect()
        };
        let css = |second: usize| {
            format!(
                "body {{ counter-reset: {} }} p {{ counter-reset: {} }} \
                 p::before {{ content: counter(m24) ',' counter(m25) }}",
                names('n', 40),
                names('m', second)
            )
        };
        assert_drawn("<p>甲</p>", &css(30), "24,0甲");
        let over_in = |body: &str, css: &str| {
            let tree = screen(&[body], &with_css(css), &A11yOptions::default());
            let mut book = Book::default();
            book.chapters.push(crate::book::ChapterPart {
                xhtml: format!("<html><body>{body}</body></html>").into(),
                href: "c.xhtml".into(),
                linear: true,
                ..crate::book::ChapterPart::default()
            });
            let engine = crate::Engine::builder()
                .system_fonts(false)
                .max_layout_threads(1)
                .build();
            let laid = engine
                .session(book)
                .expect("session")
                .layout_chapter(0, &with_css(css))
                .expect("layout");
            let limit = crate::LayoutWarningKind::LimitReached(crate::Limit::CounterNames);
            let warned = laid.warnings.iter().any(|w| w.kind == limit);
            (tree.limits_reached().to_vec(), warned)
        };
        let over = |css: &str| over_in("<p>甲</p>", css);
        assert_eq!(over(&css(30)), (vec![crate::Limit::CounterNames], true));
        assert_eq!(over(&css(24)), (vec![], false));
        // 1 つの宣言で切った時も知らせる。
        let one = format!(
            "p {{ counter-reset: {} }} p::before {{ content: counter(n1) }}",
            names('n', 65)
        );
        assert_eq!(over(&one), (vec![crate::Limit::CounterNames], true));
        // `list-item` は数えない。
        let listed = format!(
            "body {{ counter-reset: {} }} li {{ counter-reset: {} }} \
             li::before {{ content: counter(n1) }}",
            names('n', 40),
            names('m', 24)
        );
        assert_eq!(over_in("<ol><li>甲</li></ol>", &listed), (vec![], false));
    }

    /// 親の字の途中の擬似要素は、ルビの中の同じ位置に入り、節はルビの外に開かない。
    #[test]
    fn pseudo_text_inside_a_ruby_base_stays_inside_the_ruby() {
        let css = "span::before { content: '[' } span::after { content: ']' }";
        assert_drawn(
            "<p><ruby>甲<span>乙</span>丙<rt>よみ</rt></ruby>丁</p>",
            css,
            "甲[乙]丙丁",
        );
        assert_drawn(
            "<p><ruby><a href=\"#x\"><span>甲</span></a><em><span>乙</span></em><rt>よみ</rt></ruby>丁</p>",
            css,
            "[甲][乙]丁",
        );
        assert_drawn(
            "<p><ruby><span>甲</span><rt>よみ</rt></ruby>丁</p>",
            css,
            "[甲]丁",
        );
        let told = screen(
            &["<p><ruby><a href=\"#x\"><span>甲</span></a>乙<rt>よみ</rt></ruby></p>"],
            &with_css("a::before { content: '*' }"),
            &A11yOptions::default(),
        );
        assert_eq!(
            shape(told.root()),
            "Document(Paragraph(Ruby:甲乙(Link(GeneratedText Text:甲) Text:乙)))"
        );
        // 親の字の中の空白を畳む形でも、画面と同じ位置。
        for body in [
            "<p><ruby>甲  <span>乙</span><rt>よみ</rt></ruby>丁</p>",
            "<p><ruby>甲\n  <span>乙</span> 丙<rt>よみ</rt></ruby>丁</p>",
            "<p><ruby>  <span>乙</span>丙<rt>よみ</rt></ruby>丁</p>",
        ] {
            let (screen, tree) = screen_and_tree(body, css);
            assert_eq!(tree, screen, "{body}");
        }
    }

    fn with_css(css: &str) -> LayoutSettings {
        LayoutSettings {
            user_css: Some(css.into()),
            ..LayoutSettings::default()
        }
    }

    #[test]
    fn generated_text_has_an_empty_range_and_the_text_of_the_body_is_kept() {
        let body = "<p>甲<em>乙</em></p><p class=\"r\">消</p>";
        let css = with_css(
            "p::before { content: '前' } em::after { content: '後' } .r { content: '替' }",
        );
        let told = screen(&[body], &css, &A11yOptions::default());
        let generated: Vec<A11yNode<'_>> = told
            .nodes()
            .filter(|n| n.role() == A11yRole::GeneratedText)
            .collect();
        assert_eq!(
            generated
                .iter()
                .map(|n| n.generated_text().expect("text"))
                .collect::<Vec<_>>(),
            ["前", "後", "前", "替"]
        );
        for node in &generated {
            assert_eq!(node.range().start(), node.range().end());
            assert_eq!(node.text(), "");
            assert_eq!(node.element_name(), None);
        }
        let mut ids: Vec<u64> = told.nodes().map(|n| n.id().get()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), told.nodes().count());
        let body_text: String = told.nodes().map(A11yNode::text).collect();
        assert_eq!(body_text, "甲乙");

        // 本だけの木には入らない。
        let alone = tree("<ol><li><q>甲</q></li></ol>");
        assert!(alone
            .nodes()
            .all(|n| n.marker().is_none() && n.generated_text().is_none()));
    }

    #[test]
    fn generated_text_of_hidden_elements_is_not_told() {
        let body = "<p class=\"v\">甲</p><p aria-hidden=\"true\">乙</p><p>丙</p>";
        let css = with_css("p::before { content: '*' } .v { visibility: hidden }");
        let told = screen(&[body], &css, &A11yOptions::default());
        let count = |tree: &A11yTree| {
            tree.nodes()
                .filter(|n| n.role() == A11yRole::GeneratedText)
                .count()
        };
        assert_eq!(count(&told), 1);
        let all = screen(
            &[body],
            &css,
            &A11yOptions::new().with_hidden(true).with_aria_hidden(true),
        );
        assert_eq!(count(&all), 3);
    }

    #[test]
    fn generated_text_of_random_chapters_is_what_the_screen_shows() {
        const CSS: &str = "body { counter-reset: c n } \
            .b::before { content: '[' } .a::after { content: ']' } \
            .k { counter-increment: c } .k::before { content: counter(c) } \
            .o { counter-reset: n } .i { counter-increment: n } \
            .i::after { content: counters(n, '-') } .s { counter-set: c 5 } \
            .q::before { content: open-quote } .q::after { content: close-quote } \
            .d { display: none } .h { content-visibility: hidden } .t { display: contents } \
            .r { content: '替' } q { quotes: '《' '》' '〈' '〉' } \
            .u { list-style-type: cjk-ideographic } .m li::marker { content: '→' } \
            .v { visibility: hidden } .n li::marker { content: counter(c) '.' counter(list-item) } \
            .p::before { content: url(none.png) / '絵' }";
        const INLINE: [&str; 22] = [
            "{}",
            "<svg viewBox=\"0 0 1 1\"></svg>",
            "<span class=\"b\"></span>",
            "<span class=\"b\"><span class=\"a\"></span></span>",
            "<a class=\"a\" href=\"#x\">{}</a>",
            "<span class=\"b\">{}</span>",
            "<span class=\"a k\">{}<span class=\"b i\">{}</span></span>",
            "<span class=\"q\">{}<span class=\"q\">{}</span></span>",
            "<span class=\"d b\">{}</span>",
            "<span class=\"h a\">{}</span>",
            "<span class=\"t o\">{}<span class=\"i\">{}</span></span>",
            "<q>{}<q>{}</q></q>",
            "<ruby><span class=\"b\">{}</span><rt>る</rt></ruby>",
            "<br/>",
            "<span class=\"v b\">{}<span class=\"a\">{}</span></span>",
            "<span class=\"p\">{}</span>",
            "<ruby>{}<span class=\"b\">{}</span><span class=\"a\">{}</span><rt>る</rt></ruby>",
            "<ruby><a href=\"#x\"><span class=\"b\">{}</span></a>{}<rt>る</rt></ruby>",
            "<ruby> <span class=\"a\">{} {}</span> <span class=\"b\">{}</span><rt>る</rt></ruby>",
            "<span id=\"e\"></span>",
            "<span epub:type=\"pagebreak\"></span>",
            "<audio src=\"a\"><source src=\"b\"/></audio>",
        ];
        const BLOCK: [&str; 22] = [
            "<p>{}</p>",
            "<table><tr><td class=\"a\"><ol><li class=\"k\">{}</li><li>{}</li></ol></td></tr></table>",
            "<p class=\"b\"></p>",
            "<table><caption class=\"b\">{}</caption><tr class=\"k\"><td>{}</td></tr></table>",
            "<ol start=\"3\" reversed=\"\"><li>{}</li><li class=\"k\"><p>{}</p></li></ol>",
            "<blockquote class=\"o a\"><h2 class=\"i b\">{}</h2>{}</blockquote>",
            "<ul><li class=\"d\">{}</li><li><span class=\"d\">{}</span></li></ul>",
            "<dl><dt class=\"b\">{}</dt><dd class=\"q\">{}</dd></dl>",
            "<p class=\"k b\">{}</p>",
            "<div class=\"o\"><p class=\"i\">{}</p><div class=\"o\"><p class=\"i a\">{}</p></div></div>",
            "<p class=\"s\">{}</p>",
            "<p class=\"r\">{}</p>",
            "<p class=\"d k\">{}</p>",
            "<div class=\"h\"><p class=\"k\">{}</p></div>",
            "<table><tr><td class=\"b\">{}</td><td class=\"k a\">{}</td></tr></table>",
            "<ol><li>{}<ol class=\"u\"><li class=\"a\">{}</li><li class=\"d\">{}</li></ol></li>\
             <li value=\"4\">{}</li></ol>",
            "<ul class=\"m\"><li class=\"k\">{}</li><li class=\"t\">{}</li></ul>",
            "<p class=\"k\">{}</p><ol class=\"n\"><li>{}</li><li class=\"v\">{}</li></ol>",
            "<p class=\"v b\">{}</p>",
            "<ol class=\"n\"><li class=\"r\">{}</li><li>{}</li></ol>",
            "<a id=\"z\"></a>",
            "<video></video><hr id=\"h\"/>",
        ];
        let mut seed = 11u64;
        let mut next = |bound: usize| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % bound
        };
        for round in 0..200 {
            let mut body = String::new();
            for _ in 0..1 + next(4) {
                let mut block = BLOCK[next(BLOCK.len())].to_string();
                while block.contains("{}") {
                    let mut text = String::new();
                    for _ in 0..1 + next(3) {
                        let mut inline = INLINE[next(INLINE.len())].to_string();
                        while inline.contains("{}") {
                            inline = inline.replacen("{}", ["あ", "い", "う", "え"][next(4)], 1);
                        }
                        text += &inline;
                    }
                    block = block.replacen("{}", &text, 1);
                }
                body += &block;
            }
            let (drawn, told) = screen_and_tree_with(&body, CSS, round % 2 == 1);
            assert_eq!(told, drawn, "{round}: {body}");
        }
    }

    /// `href` が `fault-` で始まる章 1 つの本の、セッションの木。
    fn faulty(body: &str, css: &str, href: &str) -> crate::Result<A11yTree> {
        let mut book = Book::default();
        book.css = css.to_string();
        book.chapters.push(crate::book::ChapterPart {
            xhtml: format!("<html><body>{body}</body></html>").into(),
            href: href.to_string(),
            ..crate::book::ChapterPart::default()
        });
        let engine = crate::Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        engine.session(book).expect("session").accessibility_tree(
            0,
            &LayoutSettings::default(),
            &A11yOptions::new(),
        )
    }

    #[test]
    fn an_unreadable_chapter_is_an_error_and_an_empty_one_is_not() {
        use crate::book::read_fault::{arm, Part};
        for (part, href) in [
            (Part::Xhtml, "a11y/fault-xhtml.xhtml"),
            (Part::Css, "a11y/fault-css.xhtml"),
        ] {
            let _armed = arm(href, part, crate::ErrorKind::Io);
            let error = faulty("<p>a</p>", "", href).expect_err("unreadable");
            assert_eq!(error.kind(), crate::ErrorKind::Io);
        }
        let tree = faulty("", "", "a11y/fault-none.xhtml").expect("empty chapter");
        assert_eq!(tree.nodes().count(), 1);
    }

    /// 次の章の錨へのリンクを持つ章と、その相手の章の本。
    fn linking_book() -> crate::book::Book {
        let mut book = crate::book::Book::default();
        for (body, href) in [
            (
                "<p><a href=\"fault-linked.xhtml#x\">次</a></p>",
                "a11y/a.xhtml",
            ),
            ("<p>a<span id=\"x\">b</span></p>", "a11y/fault-linked.xhtml"),
        ] {
            book.chapters.push(crate::book::ChapterPart {
                xhtml: format!("<html><body>{body}</body></html>").into(),
                href: href.to_string(),
                ..crate::book::ChapterPart::default()
            });
        }
        book
    }

    fn link_positions(tree: &A11yTree) -> Vec<Option<AnchoredPosition>> {
        tree.nodes()
            .filter(|node| node.link().is_some())
            .map(|node| node.link_position())
            .collect()
    }

    #[test]
    fn a_link_into_a_chapter_that_cannot_be_read_is_not_taken_for_a_missing_target() {
        use crate::book::read_fault::{arm, Part};
        let engine = crate::Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        let mut session = engine.session(linking_book()).expect("session");
        let mut screen =
            || session.accessibility_tree(0, &LayoutSettings::default(), &A11yOptions::new());
        let book = linking_book();
        let plain = || book.chapter(0).unwrap().accessibility_tree();
        let armed = arm("a11y/fault-linked.xhtml", Part::Xhtml, crate::ErrorKind::Io);
        for tree in [screen(), plain()] {
            let error = tree.expect_err("the target may be read later");
            assert_eq!(error.kind(), crate::ErrorKind::Io);
            assert_eq!(error.chapter_index(), Some(1));
        }
        drop(armed);
        let armed = arm(
            "a11y/fault-linked.xhtml",
            Part::Xhtml,
            crate::ErrorKind::Corrupt,
        );
        for tree in [screen(), plain()] {
            let tree = tree.expect("a broken target leaves the tree");
            let start = AnchoredPosition {
                position: BookPosition::new(1, CharOffset::new(0)),
                anchor: crate::AnchorMatch::UnreadableChapter,
            };
            assert_eq!(link_positions(&tree), [Some(start)]);
            let unread: Vec<_> = tree.unread().iter().map(|u| u.chapter_index).collect();
            assert_eq!(unread, [1]);
        }
        drop(armed);
        let there = Some(AnchoredPosition {
            position: BookPosition::new(1, CharOffset::new(1)),
            anchor: crate::AnchorMatch::Matched,
        });
        // 壊れた章は本が覚えるので、読める方は開き直した本で見る。
        let fresh = linking_book();
        let mut session = engine.session(linking_book()).expect("session");
        for tree in [
            session.accessibility_tree(0, &LayoutSettings::default(), &A11yOptions::new()),
            fresh.chapter(0).unwrap().accessibility_tree(),
        ] {
            let tree = tree.expect("tree");
            assert_eq!(link_positions(&tree), [there]);
            assert!(tree.unread().is_empty());
        }
    }

    #[test]
    fn spoken_text_passes_over_hidden_nodes_unless_asked_from_one() {
        let settings = LayoutSettings::default();
        let body =
            "<p>a<span style=\"display:none\">b</span>c<span aria-hidden=\"true\">d</span>e</p>\
                    <p hidden=\"\">f</p><p><ruby>漢<rt>かん</rt></ruby></p>";
        let plain = screen(&[body], &settings, &A11yOptions::new());
        let spoken = plain.root().spoken_text(RubyHandling::Reading);
        for options in [
            A11yOptions::new().with_hidden(true),
            A11yOptions::new().with_aria_hidden(true),
            A11yOptions::new().with_hidden(true).with_aria_hidden(true),
        ] {
            let tree = screen(&[body], &settings, &options);
            assert_eq!(
                tree.root().spoken_text(RubyHandling::Reading),
                spoken,
                "{options:?}"
            );
        }
        let all = screen(
            &[body],
            &settings,
            &A11yOptions::new().with_hidden(true).with_aria_hidden(true),
        );
        let own: Vec<String> = all
            .nodes()
            .filter(|n| n.is_hidden())
            .map(|n| n.spoken_text(RubyHandling::Reading))
            .collect();
        for wanted in ["b", "d", "f"] {
            assert!(own.iter().any(|text| text == wanted), "{wanted}: {own:?}");
        }
    }

    #[test]
    fn a_book_that_shows_hidden_elements_keeps_them() {
        let settings = LayoutSettings {
            user_css: Some("[hidden] { display: block }".into()),
            ..LayoutSettings::default()
        };
        let tree = screen(
            &["<p hidden=\"\">g</p><p>h</p>"],
            &settings,
            &A11yOptions::new(),
        );
        assert_eq!(tree.root().spoken_text(RubyHandling::Base), "g\nh");
        assert!(tree.nodes().all(|n| !n.is_hidden()));
    }

    #[test]
    fn collapsed_rows_take_no_room_as_in_the_layout() {
        let body = "<table><tr style=\"visibility:collapse\"><td>a</td><td>b</td></tr>\
                    <tr><td>c</td><td>d</td></tr></table>";
        let tree = screen(&[body], &LayoutSettings::default(), &A11yOptions::new());
        let rows = tree.nodes().filter(|n| n.role() == A11yRole::Row).count();
        assert_eq!(rows, 1, "{}", shape(tree.root()));
    }

    #[test]
    fn the_font_size_can_change_what_a_media_query_hides() {
        let body = "<p class=\"w\">a</p>";
        let css = "@media (min-width: 30em) { .w { display: none } }";
        let tree = |font_size: f32| {
            let settings = LayoutSettings {
                page_width: 600.0,
                font_size,
                user_css: Some(css.into()),
                ..LayoutSettings::default()
            };
            screen(&[body], &settings, &A11yOptions::new())
                .root()
                .spoken_text(RubyHandling::Base)
        };
        assert_eq!(tree(16.0), "");
        assert_eq!(tree(40.0), "a");
    }

    #[test]
    fn link_targets_parse_each_chapter_once_in_a_session() {
        let mut book = Book::default();
        let index: String = (1..6)
            .map(|i| {
                format!("<p><a href=\"c{i}.xhtml#h\">{i}</a><a href=\"c{i}.xhtml\">章</a></p>")
            })
            .collect();
        for i in 0..6 {
            let body = if i == 0 {
                index.clone()
            } else {
                "<p>ab<span id=\"h\">c</span></p>".to_string()
            };
            book.chapters.push(crate::book::ChapterPart {
                xhtml: format!("<html><body>{body}</body></html>").into(),
                href: format!("c{i}.xhtml"),
                linear: true,
                ..crate::book::ChapterPart::default()
            });
        }
        let engine = crate::Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        let mut session = engine.session(book).expect("session");
        let settings = LayoutSettings::default();
        let options = A11yOptions::new();
        let targets = |tree: &A11yTree| -> Vec<(usize, usize)> {
            tree.nodes()
                .filter_map(A11yNode::link_position)
                .map(|at| at.position)
                .map(|p| (p.chapter_index, p.char_offset.get()))
                .collect()
        };
        let first = session.accessibility_tree(0, &settings, &options).unwrap();
        assert_eq!(session.anchor_parses(), 5);
        let wanted: Vec<(usize, usize)> = (1..6).flat_map(|i| [(i, 2), (i, 0)]).collect();
        assert_eq!(targets(&first), wanted);
        let second = session.accessibility_tree(0, &settings, &options).unwrap();
        assert_eq!(session.anchor_parses(), 5);
        assert_eq!(targets(&second), wanted);
        // 組版も同じ表を使う。
        session.layout_chapter(0, &settings).unwrap();
        assert_eq!(session.anchor_parses(), 5);
    }

    #[test]
    fn resolving_only_marked_elements_gives_what_resolving_all_gives() {
        let body = "<p>a<span style=\"display:none\">b<em>c</em></span>d</p>\
            <div hidden=\"\"><p>e</p></div>\
            <p style=\"visibility:hidden\">f<span style=\"visibility:visible\">g</span></p>\
            <p style=\"color:red\">h</p><ruby>漢<rt>かん</rt></ruby><p><math style=\"display:none\"><mi>x</mi></math>i</p>\
            <table><tr style=\"visibility:collapse\"><td>j</td></tr><tr><td>k</td></tr></table>\
            <p><template><b>l</b></template>m<ruby>字<rp>(</rp><rt>じ</rt><rp>)</rp></ruby></p>";
        let describe = |tree: &A11yTree| -> Vec<(String, String, bool)> {
            tree.nodes()
                .map(|n| {
                    (
                        format!("{:?}", n.role()),
                        n.text().to_string(),
                        n.is_hidden(),
                    )
                })
                .collect()
        };
        for options in [A11yOptions::new(), A11yOptions::new().with_hidden(true)] {
            let marked = screen(&[body], &LayoutSettings::default(), &options);
            let all = LayoutSettings {
                user_css: Some(".none-such { display: none }".into()),
                ..LayoutSettings::default()
            };
            let all = screen(&[body], &all, &options);
            assert_eq!(describe(&marked), describe(&all), "{options:?}");
        }
    }

    #[test]
    fn a_tree_says_when_a_limit_of_the_sheets_was_hit() {
        let settings = LayoutSettings {
            user_css: Some("p { display: none }".into()),
            ..LayoutSettings::default()
        };
        let body = "<p>a</p><p>b</p>";
        let tree = screen(&[body], &settings, &A11yOptions::new());
        assert!(tree.limits_reached().is_empty());
        crate::layout::TEST_MATCH_WORK.set(Some(1));
        let tree = screen(&[body], &settings, &A11yOptions::new());
        crate::layout::TEST_MATCH_WORK.set(None);
        assert_eq!(tree.limits_reached(), [crate::Limit::SelectorMatching]);
    }

    #[test]
    fn spoken_text_adds_no_space_from_what_is_left_out() {
        let body = "<p>甲<span style=\"display:none\"> 注 一 </span>乙\
                    <span aria-hidden=\"true\"> 二 三 </span>丙\
                    <ruby>漢<rt>かん</rt></ruby>丁</p>\
                    <div hidden=\"\"><p> 五 六 </p></div><p>戊</p>";
        let mut book = Book::default();
        book.chapters.push(crate::book::ChapterPart {
            xhtml: format!("<html><body>{body}</body></html>").into(),
            href: "c.xhtml".to_string(),
            linear: true,
            ..crate::book::ChapterPart::default()
        });
        let engine = crate::Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        let mut session = engine.session(book).expect("session");
        let settings = LayoutSettings::default();
        let speech: String = session
            .speech_segments(0, &settings, &crate::SpeechOptions::default())
            .expect("speech")
            .segments
            .iter()
            .map(|s| s.spoken.as_str())
            .collect();
        for options in [
            A11yOptions::new(),
            A11yOptions::new().with_hidden(true),
            A11yOptions::new().with_hidden(true).with_aria_hidden(true),
        ] {
            let tree = session
                .accessibility_tree(0, &settings, &options)
                .expect("tree");
            let spoken = tree.root().spoken_text(RubyHandling::Reading);
            assert_eq!(spoken.replace('\n', ""), speech, "{options:?}");
        }
    }

    #[test]
    fn a_tree_says_when_rules_were_left_out_even_where_nothing_hides() {
        let css: String = (0..10_001)
            .map(|i| format!(".a{i} {{ color: red }}\n"))
            .collect();
        let settings = LayoutSettings {
            user_css: Some(css.into()),
            ..LayoutSettings::default()
        };
        let tree = screen(&["<p>a</p>"], &settings, &A11yOptions::new());
        assert_eq!(tree.limits_reached(), [crate::Limit::StyleRules]);
    }

    const HIDING: &str = "<p>a<span style=\"display:none\">b</span>c</p>\
        <div style=\"display:none\"><img src=\"i.png\" alt=\"絵\"/><hr/></div>\
        <p style=\"visibility:hidden\">d<span style=\"visibility:visible\">e</span></p>\
        <p aria-hidden=\"true\">f</p><p hidden=\"\">g</p><hr style=\"display:none\"/>\
        <p><math style=\"display:none\"><mi>x</mi></math>h</p>";

    #[test]
    fn what_the_layout_does_not_show_is_not_in_the_tree() {
        let settings = LayoutSettings::default();
        let tree = screen(&[HIDING], &settings, &A11yOptions::new());
        assert_eq!(
            shape(tree.root()),
            "Document(Paragraph(Text:a Text:c) Paragraph(Text:e) Paragraph(Text:h))"
        );
        assert!(tree.nodes().all(|n| !n.is_hidden()));
    }

    #[test]
    fn skipped_and_replaced_contents_are_not_in_the_tree() {
        let body = "<div style=\"content-visibility:hidden\"><p>a</p><img src=\"i.png\" alt=\"絵\"/></div>\
            <p style=\"content:'x'\">b</p><p>c</p>";
        let tree = screen(&[body], &LayoutSettings::default(), &A11yOptions::new());
        assert_eq!(
            shape(tree.root()),
            "Document(Paragraph(GeneratedText) Paragraph(Text:c))"
        );
    }

    #[test]
    fn hidden_content_can_be_asked_for_and_is_marked() {
        let settings = LayoutSettings::default();
        let tree = screen(&[HIDING], &settings, &A11yOptions::new().with_hidden(true));
        let hidden: Vec<_> = tree
            .nodes()
            .filter(|n| n.is_hidden())
            .map(|n| (n.role(), n.text()))
            .collect();
        for wanted in [
            (A11yRole::Text, "b"),
            (A11yRole::Text, "d"),
            (A11yRole::Text, "g"),
        ] {
            assert!(hidden.contains(&wanted), "{hidden:?}");
        }
        assert!(hidden.iter().any(|h| h.0 == A11yRole::Image));
        assert!(hidden.iter().any(|h| h.0 == A11yRole::Math));
        assert!(!hidden.contains(&(A11yRole::Text, "f")));
        let tree = screen(
            &[HIDING],
            &settings,
            &A11yOptions::new().with_aria_hidden(true),
        );
        let shown: Vec<_> = tree.nodes().filter(|n| n.text() == "f").collect();
        assert!(shown.len() == 1 && shown[0].is_hidden());
        assert!(tree.nodes().all(|n| n.text() != "b"));
    }

    #[test]
    fn hidden_table_cells_keep_their_place_only_when_they_take_room() {
        let settings = LayoutSettings::default();
        let body = "<table><tr><td>a</td><td style=\"visibility:hidden\">b</td><td>c</td></tr>\
            <tr><td>d</td><td style=\"display:none\">e</td><td>f</td></tr></table>";
        let tree = screen(&[body], &settings, &A11yOptions::new());
        let cells: Vec<_> = tree
            .nodes()
            .filter_map(|n| {
                let cell = n.cell()?;
                Some((cell.row(), cell.column(), n.visible_text().to_string()))
            })
            .collect();
        let wanted = [
            (0, 0, "a"),
            (0, 1, ""),
            (0, 2, "c"),
            (1, 0, "d"),
            (1, 1, "f"),
        ];
        assert_eq!(cells, wanted.map(|(r, c, t)| (r, c, t.to_string())));
    }

    #[test]
    fn the_settings_decide_what_is_hidden_and_ids_stay() {
        let body = "<p class=\"wide\">a</p><p>b</p>";
        let css = "@media (max-width: 400px) { .wide { display: none } }";
        let wide = LayoutSettings {
            user_css: Some(css.into()),
            ..LayoutSettings::default()
        };
        let narrow = LayoutSettings {
            page_width: 300.0,
            ..wide.clone()
        };
        let user = LayoutSettings {
            user_css: Some(".wide { display: none }".into()),
            ..LayoutSettings::default()
        };
        let options = A11yOptions::new();
        let id_of_b = |settings: &LayoutSettings| {
            let tree = screen(&[body], settings, &options);
            let texts: Vec<_> = tree.nodes().map(|n| n.text().to_string()).collect();
            let b = tree.nodes().find(|n| n.text() == "b").unwrap().id();
            (texts.concat(), b)
        };
        let (all, id) = id_of_b(&wide);
        assert_eq!(all, "ab");
        assert_eq!(id_of_b(&narrow), ("b".to_string(), id));
        assert_eq!(id_of_b(&user), ("b".to_string(), id));
    }

    #[test]
    fn a_link_knows_where_it_leads_in_the_book() {
        let chapters = [
            "<p><a href=\"#h\">x</a> <a href=\"d.xhtml#t\">y</a> <a href=\"d.xhtml\">z</a> \
             <a href=\"https://example.com/\">w</a> <a href=\"#none\">v</a></p><p id=\"h\">here</p>",
            "<p>abc</p><p id=\"t\">there</p>",
        ];
        let tree = screen(&chapters, &LayoutSettings::default(), &A11yOptions::new());
        let targets: Vec<_> = tree
            .nodes()
            .filter(|n| n.role() == A11yRole::Link)
            .map(|n| {
                n.link_position()
                    .map(|at| (at.position.chapter_index, at.position.char_offset.get()))
            })
            .collect();
        let here = tree
            .by_element_id("h")
            .unwrap()
            .range()
            .start()
            .char_offset
            .get();
        assert_eq!(
            targets,
            [
                Some((0, here)),
                Some((1, 4)),
                Some((1, 0)),
                None,
                Some((0, 0))
            ]
        );
    }

    #[test]
    fn spoken_text_reads_ruby_as_speech_does() {
        let body = "<p><ruby>漢字<rt>かんじ</rt></ruby>を<br/>書く。<ruby>東<rt>・</rt></ruby>へ\
                    <ruby>京<a href=\"#x\">都</a><rt>きょうと</rt></ruby>。</p>";
        let tree = tree(body);
        let spoken = tree.root().spoken_text(RubyHandling::Reading);
        assert_eq!(spoken, "かんじを\n書く。東へきょうと。");
        assert_eq!(
            tree.root().spoken_text(RubyHandling::Base),
            "漢字を\n書く。東へ京都。"
        );
        let mut book = Book::default();
        book.chapters.push(crate::book::ChapterPart {
            xhtml: format!("<html><body>{body}</body></html>").into(),
            href: "c.xhtml".to_string(),
            ..crate::book::ChapterPart::default()
        });
        let speech: String = book
            .chapter(0)
            .unwrap()
            .speech_segments(&crate::SpeechOptions::default())
            .unwrap()
            .segments
            .iter()
            .map(|s| s.spoken.as_str())
            .collect();
        assert_eq!(speech, spoken.replace('\n', ""));
    }

    #[test]
    fn speech_can_leave_out_aria_hidden_content() {
        let mut book = Book::default();
        book.chapters.push(crate::book::ChapterPart {
            xhtml: "<html><body><p>a<span aria-hidden=\"true\">b</span>c。\
                    <ruby>漢<span aria-hidden=\"true\">字</span><rt>かんじ</rt></ruby>。</p>\
                    </body></html>"
                .to_string()
                .into(),
            href: "c.xhtml".to_string(),
            ..crate::book::ChapterPart::default()
        });
        let spoken = |skip: bool| {
            let options = crate::SpeechOptions {
                include_aria_hidden: !skip,
                ..Default::default()
            };
            book.chapter(0)
                .unwrap()
                .speech_segments(&options)
                .unwrap()
                .segments
                .iter()
                .map(|s| s.text.as_str())
                .collect::<String>()
        };
        assert_eq!(spoken(false), "abc。漢字。");
        assert_eq!(spoken(true), "ac。漢。");
    }
}
