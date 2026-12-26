//! 読んだ章の形（ブロック・行内・意味の印）。

use std::collections::HashMap;

use super::*;
use crate::location::{CharOffset, TextRange};

/// Style/link context of an inline: the ancestor chain from `body`
/// down to the inline element itself, plus the enclosing link target.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct InlineContext {
    /// The element the inline sits in: the end of its ancestor chain in the chapter's [`ElemTable`].
    pub elem: ElemId,
    /// Enclosing `<a href>`, resolved to an archive path (+ `#fragment`)
    /// for in-book targets, raw for external ones.
    pub link: Option<String>,
}

impl InlineContext {
    /// True when any element on the chain carries `class`.
    pub(crate) fn has_class(&self, table: &ElemTable, class: &str) -> bool {
        table.chain(self.elem).any(|e| e.has_class(class))
    }

    /// True when any element on the chain declares the
    /// `epub:type` value (e.g. `footnote`, `noteref`).
    pub(crate) fn has_epub_type(&self, table: &ElemTable, value: &str) -> bool {
        table.chain(self.elem).any(|e| e.has_epub_type(value))
    }
}

/// Inline content extracted from XHTML.
///
/// `char_offset` is the offset in the chapter's plain text
/// ([`chapter_plain_text`]) where this inline starts. Plain text
/// excludes ruby readings (`rt`/`rp`), image alt text and markup;
/// blocks are separated by one `\n`, `<br>` counts as one `\n`, and
/// `\n`/`\r`/`\t` inside text are dropped.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Inline {
    Text {
        text: String,
        ctx: InlineContext,
        char_offset: usize,
    },
    Ruby {
        base: String,
        rt: String,
        ctx: InlineContext,
        char_offset: usize,
    },
    /// `<img>`; `src` is resolved to an archive path keying
    /// [`Book::images`].
    Image {
        src: String,
        /// 本の外を指す URL か（`data:` を含む）。書かれたままの `src` を解析のときに 1 度だけ
        /// 見て決める。印があれば、同じ名前のファイルが本にあっても読まない。
        outside: bool,
        /// `src` が `data:` のときの `data-src` の本の中の名前。本にこの画像があれば、こちらを使う
        /// （小さい仮の画像を置いて、読み込みを遅らせる書き方）。
        deferred: Option<Box<str>>,
        alt: String,
        ctx: InlineContext,
        char_offset: usize,
    },
    /// Inline MathML. `markup` is the raw `<math>` element for
    /// typesetting; `text` is the flattened approximation that
    /// plain text, search and offsets are based on (unchanged
    /// from the text-only handling). When the author supplied
    /// `alttext`, that text is used as a plain Text inline
    /// instead and no Math inline is produced.
    Math {
        markup: String,
        text: String,
        ctx: InlineContext,
        /// `math` 要素の行。字の大きさ・色などの指定を読むためだけに使い、行内の箱の並びには入れない。
        elem: Option<ElemId>,
        char_offset: usize,
    },
    /// Inline `<svg>` element; `markup` is the raw SVG document.
    Svg {
        markup: String,
        ctx: InlineContext,
        char_offset: usize,
    },
    Break {
        /// `<br>` の要素の行。指定（`display: none`）を引くために持つ。
        elem: ElemId,
        char_offset: usize,
    },
    /// End of a table cell (`</td>`/`</th>`). Counts as one
    /// full-width space in plain text, like the separator it
    /// replaces, so offsets are unchanged.
    CellEnd {
        ctx: InlineContext,
        char_offset: usize,
    },
}

impl Inline {
    /// この行内が置かれた要素。式は `math` 要素。
    pub(crate) fn elem(&self) -> ElemId {
        match self {
            Inline::Math {
                elem: Some(elem), ..
            } => *elem,
            Inline::Text { ctx, .. }
            | Inline::Ruby { ctx, .. }
            | Inline::Math { ctx, .. }
            | Inline::Image { ctx, .. }
            | Inline::Svg { ctx, .. }
            | Inline::CellEnd { ctx, .. } => ctx.elem,
            Inline::Break { elem, .. } => *elem,
        }
    }

    pub fn char_offset(&self) -> usize {
        match self {
            Inline::Text { char_offset, .. }
            | Inline::Ruby { char_offset, .. }
            | Inline::Image { char_offset, .. }
            | Inline::Math { char_offset, .. }
            | Inline::Svg { char_offset, .. }
            | Inline::Break { char_offset, .. }
            | Inline::CellEnd { char_offset, .. } => *char_offset,
        }
    }

    /// この行内の文字列の、本文の数え方での字数。章の中の範囲は、空白だけの段落の例外が
    /// あるので、[`Block::inline_ranges`] で作る。
    pub(crate) fn char_len(&self) -> usize {
        match self {
            Inline::Text { text, .. } | Inline::Math { text, .. } => plain_char_count(text),
            Inline::Ruby { base, .. } => plain_char_count(base),
            Inline::Image { .. } | Inline::Svg { .. } => 0,
            Inline::Break { .. } | Inline::CellEnd { .. } => 1,
        }
    }
}

/// The empty text an `<hr>` leaves in its block (see `parse_chapter`).
pub(crate) fn is_rule_mark(elems: &ElemTable, inline: &Inline) -> bool {
    matches!(inline, Inline::Text { text, ctx, .. }
        if text.is_empty() && elems.get(ctx.elem).tag == "hr")
}

/// A text of only collapsible white space (space, tab, line feed, form feed, carriage
/// return). No-break and ideographic spaces are not collapsible: they are characters
/// of their own, so a block holding only those is a blank line, not an empty block.
pub(super) fn is_collapsible_blank(text: &str) -> bool {
    text.chars().all(|c| c.is_ascii_whitespace())
}

/// 改行しない空白と全角空白（と、まとまる空白）だけの段落。空行として組むが、字を数えず、
/// 区切りの 1 字も足さない（`hr` の印と同じ。位置は次の字に寄せる）ので、保存した位置が動かない。
/// `<br/>` を含む段落は、今までどおり字として数える。
pub(crate) fn is_blank_line_block(inlines: &[Inline]) -> bool {
    #[cfg(test)]
    BLANK_CHECKED.with(|c| c.set(c.get() + inlines.len()));
    inlines
        .iter()
        .any(|i| matches!(i, Inline::Text { text, .. } if !is_collapsible_blank(text)))
        && inlines.iter().all(|i| {
            matches!(i, Inline::Text { text, .. }
                if text.chars().all(|c| c.is_ascii_whitespace() || matches!(c, '\u{a0}' | '\u{3000}')))
        })
}

#[cfg(test)]
thread_local! {
    /// [`is_blank_line_block`] に渡された行内の数の合計（テストだけ）。
    pub(crate) static BLANK_CHECKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(crate) fn is_blank_text(inline: &Inline) -> bool {
    matches!(inline, Inline::Text { text, .. } if is_collapsible_blank(text))
}

/// 本文（`plain_text`）に数えない字（改行・CR・タブ）。
pub(crate) fn is_dropped_from_plain(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\t')
}

/// Characters counted in plain text: everything except `\n`/`\r`/`\t`.
pub fn plain_char_count(s: &str) -> usize {
    s.chars().filter(|&c| !is_dropped_from_plain(c)).count()
}

pub(crate) fn plain_text_of(s: &str) -> String {
    s.chars().filter(|&c| !is_dropped_from_plain(c)).collect()
}

/// A block (paragraph-ish unit) of inline content.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Block {
    /// Lower-cased tag name (`p`, `h1`, `div`, ...; `body` for loose text).
    /// `hr` is a thematic break between blocks: its one inline is an empty
    /// text, so the block adds no character to the chapter text.
    pub tag: String,
    pub class: Option<String>,
    /// The end of the ancestor chain (including this block element) in the chapter's
    /// [`ElemTable`], for CSS matching and inheritance.
    pub elem: ElemId,
    pub inlines: Vec<Inline>,
}

impl Block {
    /// `epub:type` declared on the block element itself.
    pub(crate) fn epub_type<'a>(&self, table: &'a ElemTable) -> Option<&'a str> {
        table.get(self.elem).epub_type()
    }

    /// このブロックの行内と、本文（`plain_text`）の中の範囲。空きを作る空白だけの段落は本文に
    /// 字を出さないので、どの行内も次の字の位置の空の範囲になる。
    /// 範囲は本文の順に並び、重ならない（隠れた字の範囲を作る側がこれに頼る）。
    pub fn inline_ranges(&self) -> impl Iterator<Item = (&Inline, TextRange)> {
        // 段落の種類は行内を全部見て決めるので、1 回だけ決める。
        let blank = is_blank_line_block(&self.inlines);
        self.inlines.iter().map(move |inline| {
            let start = CharOffset::new(inline.char_offset());
            let len = if blank { 0 } else { inline.char_len() };
            (inline, TextRange::new(start, start + len))
        })
    }

    pub fn is_heading(&self) -> bool {
        matches!(
            self.tag.as_str(),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "doctitle" | "covertitle" | "bridgehead"
        )
    }
}

/// A parsed chapter: blocks plus derived plain text and anchors.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ParsedChapter {
    pub blocks: Vec<Block>,
    /// The elements that blocks and inlines point at (see [`ElemId`]).
    pub elems: ElemTable,
    /// Plain text of the chapter (see [`Inline`] for the counting
    /// rules). Inline `char_offset`s index into this string by char.
    pub plain_text: String,
    /// Element `id` -> char offset in `plain_text`.
    pub anchors: HashMap<String, usize>,
    /// Elements carrying `epub:type`, in document order.
    #[cfg_attr(
        not(test),
        allow(
            dead_code,
            reason = "only the tests read it since the module became private"
        )
    )]
    pub semantics: Vec<SemanticEntry>,
    /// 見出しの開きタグのバイト位置と、最初の見える字の文字位置（求めた読みだけ）。
    pub(crate) headings: Vec<(usize, usize)>,
}

/// One `epub:type`-annotated element in a chapter.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct SemanticEntry {
    /// The `epub:type` values (`chapter`, `footnote`, ...).
    pub types: Vec<String>,
    /// Tag name of the element (`section`, `aside`, ...).
    pub tag: String,
    /// The `id` attribute, if any.
    pub id: Option<String>,
    /// Char offset where the element starts in the plain text.
    pub char_offset: CharOffset,
}
