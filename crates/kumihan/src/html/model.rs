//! 読んだ章の形（ブロック・行内・意味の印）。

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use super::*;
use crate::location::{CharOffset, TextRange};
use crate::whitespace::{Ahead, Carry, Next, PlainMask};

/// Style/link context of an inline: the ancestor chain from `body`
/// down to the inline element itself, plus the enclosing link target.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct InlineContext {
    /// The element the inline sits in: the end of its ancestor chain in the chapter's [`ElemTable`].
    pub elem: ElemId,
    /// Enclosing `<a href>`, resolved to an archive path (+ `#fragment`)
    /// for in-book targets, raw for external ones.
    ///
    /// Every inline of one link shares the same string.
    pub link: Option<Arc<str>>,
}

impl InlineContext {
    /// True when any element on the chain carries `class`.
    #[cfg(test)]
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
/// white space inside text is counted as `white-space: normal` shows it
/// (see [`chapter_plain_text`]).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Inline {
    Text {
        text: String,
        /// `text` のうち本文の字（[`mask_block`] が決める）。
        plain: PlainMask,
        ctx: InlineContext,
        char_offset: usize,
    },
    Ruby {
        base: String,
        /// `base` のうち本文の字。
        plain: PlainMask,
        /// 読み。`Inline` を大きくしないよう、余りの確保を持たない形にする。
        rt: Box<str>,
        /// `ruby` の要素の文脈。
        ctx: InlineContext,
        /// 親の字と読みの、中の要素の区切り。
        runs: RubyRuns,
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
    /// from the text-only handling). `text` is the `alttext` when
    /// the author supplied one. A formula whose `alttext` or markup
    /// is too long to typeset is a plain Text inline instead (a
    /// display formula keeps a stub `markup`).
    Math {
        markup: String,
        text: String,
        /// `text` のうち本文の字。
        plain: PlainMask,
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

/// 親の字の区切り。`start` 字目（`base` の字の番号）から次の区切りの手前までが `ctx` の中にある。
#[derive(Debug, Clone, PartialEq)]
pub struct BaseRun {
    pub start: usize,
    pub ctx: InlineContext,
}

/// ルビの中の区切り。区切りの無いルビと、読みの全部が 1 つの要素の中にあるだけのルビは、場所を
/// 確保しない（ほとんどのルビは後者）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RubyRuns(Divisions);

#[derive(Debug, Clone, Default, PartialEq)]
enum Divisions {
    #[default]
    None,
    /// 区切りは読みの 1 つだけで、そのリンクは `ruby` と同じ。
    Reading(ElemId),
    Many(Box<RubyDivisions>),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct RubyDivisions {
    /// 親の字で要素が変わる所。親の字の全部が `ruby` の中だけなら空。
    pub base: Vec<BaseRun>,
    /// 読みの字の区切り。
    pub rt: Vec<BaseRun>,
    /// 親の字の中の `<br>`。`base` の字の番号（そこには `\n` がある）と、`<br>` の要素の行。
    pub breaks: Vec<(usize, ElemId)>,
    /// 親の字と読みの組。組が 2 つ以上のときだけ持つ。
    pub pairs: Vec<RubyPair>,
}

impl RubyRuns {
    /// `link` は `ruby` のリンク。
    pub(crate) fn new(mut divisions: RubyDivisions, link: Option<&str>) -> Self {
        if divisions == RubyDivisions::default() {
            return RubyRuns(Divisions::None);
        }
        if divisions.base.is_empty() && divisions.breaks.is_empty() && divisions.pairs.is_empty() {
            if let [only] = divisions.rt.as_slice() {
                if only.start == 0 && only.ctx.link.as_deref() == link {
                    return RubyRuns(Divisions::Reading(only.ctx.elem));
                }
            }
        }
        divisions.base.shrink_to_fit();
        divisions.rt.shrink_to_fit();
        RubyRuns(Divisions::Many(Box::new(divisions)))
    }

    fn many(&self) -> Option<&RubyDivisions> {
        match &self.0 {
            Divisions::Many(divisions) => Some(divisions),
            _ => None,
        }
    }

    /// 読みの全部が 1 つの要素の中にあるだけの形の、その要素。このとき [`Self::rt`] は空。
    pub(crate) fn reading(&self) -> Option<ElemId> {
        match self.0 {
            Divisions::Reading(elem) => Some(elem),
            _ => None,
        }
    }

    pub(crate) fn base(&self) -> &[BaseRun] {
        self.many().map_or(&[], |d| &d.base)
    }

    pub(crate) fn rt(&self) -> &[BaseRun] {
        self.many().map_or(&[], |d| &d.rt)
    }

    pub(crate) fn breaks(&self) -> &[(usize, ElemId)] {
        self.many().map_or(&[], |d| &d.breaks)
    }

    pub(crate) fn pairs(&self) -> &[RubyPair] {
        self.many().map_or(&[], |d| &d.pairs)
    }
}

/// 行内のうち、当たる要素が同じ 1 続き。
pub(crate) struct Piece<'a> {
    pub text: &'a str,
    /// 改行には無い。
    pub ctx: Option<&'a InlineContext>,
    pub char_offset: usize,
    pub range: TextRange,
}

impl Inline {
    /// 行内を、当たる要素が同じ続きに分ける。`range` はこの行内の本文の範囲。分かれるのは、中で
    /// 要素が変わるルビだけで、ほかの行内は全体で 1 つ。
    pub(crate) fn pieces(&self, range: TextRange) -> impl Iterator<Item = Piece<'_>> {
        let (text, ctx) = match self {
            Inline::Text { text, ctx, .. } | Inline::Math { text, ctx, .. } => {
                (text.as_str(), Some(ctx))
            }
            Inline::Ruby { base, ctx, .. } => (base.as_str(), Some(ctx)),
            Inline::Image { alt, ctx, .. } => (alt.as_str(), Some(ctx)),
            Inline::Svg { ctx, .. } | Inline::CellEnd { ctx, .. } => ("", Some(ctx)),
            Inline::Break { .. } => ("", None),
        };
        let (runs, plain): (&[BaseRun], _) = match self {
            Inline::Ruby { runs, plain, .. } => (runs.base(), Some(plain)),
            _ => (&[], None),
        };
        let whole = runs.is_empty().then(|| Piece {
            text,
            ctx,
            char_offset: self.char_offset(),
            range,
        });
        let mut counted = plain.into_iter().flat_map(|p| p.counted(text));
        let mut chars = text.char_indices();
        let mut end_char = 0;
        let mut byte = 0;
        let mut offset = range.start().get();
        let parts = runs.iter().enumerate().map(move |(i, run)| {
            let next = runs.get(i + 1).map_or(usize::MAX, |n| n.start);
            let (from, start) = (byte, offset);
            while end_char < next {
                let Some((at, c)) = chars.next() else {
                    break;
                };
                end_char += 1;
                byte = at + c.len_utf8();
                offset += usize::from(counted.next().unwrap_or(true));
            }
            let end = range.end().get();
            Piece {
                text: &text[from..byte],
                ctx: Some(&run.ctx),
                char_offset: start.min(end),
                range: TextRange::new(
                    CharOffset::new(start.min(end)),
                    CharOffset::new(offset.min(end)),
                ),
            }
        });
        whole.into_iter().chain(parts)
    }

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

    /// 改行のほかは、書かれた要素を持つ。
    pub(crate) fn context(&self) -> Option<&InlineContext> {
        match self {
            Inline::Text { ctx, .. }
            | Inline::Ruby { ctx, .. }
            | Inline::Image { ctx, .. }
            | Inline::Math { ctx, .. }
            | Inline::Svg { ctx, .. }
            | Inline::CellEnd { ctx, .. } => Some(ctx),
            Inline::Break { .. } => None,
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
            Inline::Text { text, plain, .. } | Inline::Math { text, plain, .. } => {
                plain.count(text)
            }
            Inline::Ruby { base, plain, .. } => plain.count(base),
            Inline::Image { .. } | Inline::Svg { .. } => 0,
            Inline::Break { .. } | Inline::CellEnd { .. } => 1,
        }
    }
}

/// 本文以外のインラインの後に引き継ぐ、空白の処理の状態。本文とルビの親の字は、呼び手が
/// 処理の結果で更新する。
pub(crate) fn ws_carry_update(carry: &mut Carry, inline: &Inline) {
    *carry = match inline {
        Inline::Text { .. } | Inline::Ruby { .. } => return,
        Inline::Break { .. } => Carry::LINE_START,
        _ => Carry {
            at_space: false,
            prev: None,
            broke: false,
        },
    };
}

/// 後ろの字を探すときの、行内の見え方。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Look {
    Normal,
    /// 画面に出ないので飛ばす。
    Hidden,
    /// 空白と改行を書いたとおりに残す。
    Preserved,
}

/// 塊の各行内の後ろに続くもの。改行の前後の字を調べる手がかりにする。行内ごとに後ろを探すと、
/// 空白だけの行内が続く段落で 2 乗の時間になるので、後ろから 1 回なめて表にする。
/// `look` は行内ごとに 1 回呼ぶ。
pub(crate) fn next_hints(inlines: &[Inline], look: impl FnMut(&Inline) -> Look) -> Vec<Ahead> {
    let mut table = Vec::new();
    fill_next_hints(&mut table, inlines, look);
    table
}

/// [`next_hints`] の表を `table` に作り直す。
fn fill_next_hints(
    table: &mut Vec<Ahead>,
    inlines: &[Inline],
    mut look: impl FnMut(&Inline) -> Look,
) {
    let mut ahead = Ahead::from(Next::LineEnd);
    table.clear();
    table.resize(inlines.len(), ahead);
    for (entry, inline) in table.iter_mut().zip(inlines).rev() {
        *entry = ahead;
        let look = look(inline);
        if look == Look::Hidden {
            continue;
        }
        let text = match inline {
            Inline::Text { text, .. } => text,
            Inline::Ruby { base, .. } => base,
            Inline::Break { .. } => {
                ahead = Next::LineEnd.into();
                continue;
            }
            _ => {
                ahead = Next::Other.into();
                continue;
            }
        };
        if look == Look::Preserved {
            if let Some(c) = text.chars().next() {
                ahead = if c.is_ascii_whitespace() {
                    Next::Other.into()
                } else {
                    Next::Char(c).into()
                };
            }
            continue;
        }
        // 要素をまたいで続く空白と改行は 1 つにまとめるので、空白だけの行内は飛ばす。
        let first = text
            .char_indices()
            .find(|(_, c)| !matches!(c, ' ' | '\t' | '\n' | '\r'));
        let blank = &text[..first.map_or(text.len(), |(at, _)| at)];
        let breaks = blank.contains(['\n', '\r']);
        match first {
            Some((_, c)) => {
                ahead = Ahead {
                    next: Next::Char(c),
                    broke: breaks,
                }
            }
            None => ahead.broke |= breaks,
        }
    }
}

/// `text` を `white-space: normal` で処理して、本文の字の印を作る。字ごとの残る・残らないは、
/// 返した印の [`PlainMask::counted`] で引ける。
pub(crate) fn mask_text(text: &str, carry: &mut Carry, ahead: Ahead) -> PlainMask {
    write_text(text, carry, ahead, true, None).0
}

/// [`mask_text`] と同じ印を作り、本文の字を `out` に足して字数も返す。印が要らなければ `keep` を
/// 偽にする。
fn write_text(
    text: &str,
    carry: &mut Carry,
    ahead: Ahead,
    keep: bool,
    out: Option<&mut String>,
) -> (PlainMask, usize) {
    // 改行もタブも続いた空白も無く、端の空白も残る行内は、すべての字が本文の字になる。
    let bytes = text.as_bytes();
    let kept_first = bytes.first() != Some(&b' ') || (!carry.at_space && !carry.broke);
    let kept_last =
        bytes.last() != Some(&b' ') || (!ahead.broke && !matches!(ahead.next, Next::LineEnd));
    let simple = kept_first && kept_last && !has_break_tab_or_spaces(bytes);
    if let Some(last) = text.chars().next_back().filter(|_| simple) {
        *carry = Carry {
            at_space: last == ' ',
            prev: Some(last),
            broke: false,
        };
        let count = match out {
            Some(out) => {
                out.push_str(text);
                text.chars().count()
            }
            None => text.chars().count(),
        };
        return (PlainMask::default(), count);
    }
    PlainMask::write_process(text, carry, ahead, keep, out)
}

/// `<br>` を含むルビの親の字の印。`breaks` 字目の `\n` は改行で、前後の区間は行の終わりと始まりと
/// して空白を処理する。
fn write_broken_text(
    text: &str,
    breaks: &[usize],
    carry: &mut Carry,
    ahead: Ahead,
    mut out: Option<&mut String>,
) -> (PlainMask, usize) {
    let mut counted = Vec::new();
    let mut count = 0;
    let bytes: Vec<usize> = text.char_indices().map(|c| c.0).collect();
    let byte = |at: usize| bytes.get(at).copied().unwrap_or(text.len());
    let mut from_char = 0;
    for end in breaks.iter().copied().map(Some).chain([None]) {
        let from = byte(from_char);
        let to = end.map_or(text.len(), byte);
        let part = &text[from..to];
        let part_ahead = match end {
            Some(_) => Next::LineEnd.into(),
            None => ahead,
        };
        if !part.is_empty() {
            let (mask, n) = write_text(part, carry, part_ahead, true, out.as_deref_mut());
            counted.extend(mask.counted(part));
            count += n;
        }
        if let Some(end) = end {
            counted.push(true);
            count += 1;
            if let Some(out) = out.as_deref_mut() {
                out.push('\n');
            }
            *carry = Carry::LINE_START;
            from_char = end + 1;
        }
    }
    (PlainMask::from_counted(text, counted), count)
}

/// 改行・CR・タブか、続いた半角の空白があるか。
fn has_break_tab_or_spaces(bytes: &[u8]) -> bool {
    let mut space = false;
    bytes.iter().any(|&b| {
        let after_space = std::mem::replace(&mut space, b == b' ');
        matches!(b, b'\n' | b'\r' | b'\t') || (after_space && space)
    })
}

/// 塊の行内の順に、本文の字の印を決める。組版の `white-space: normal` と同じ処理を、同じ順で通す。
/// `pre` の類の要素の中の字は、印をそのまま残す。
///
/// `hints` は後ろに続くものの表の置き場で、塊ごとに割り当てないように使い回す。
///
/// 行内ごとに、本文の字を `out` に足してから `each` を呼ぶ（渡すのは `out`、行内、足した字数）。
/// 印を後で読まない読みは `keep` を偽にする。
pub(crate) fn mask_block(
    inlines: &mut [Inline],
    hints: &mut Vec<Ahead>,
    keep: bool,
    mut out: Option<&mut String>,
    mut each: impl FnMut(Option<&mut String>, &mut Inline, usize),
) {
    let mut carry = Carry::LINE_START;
    // 行内が 1 つの塊は、後ろが必ず行末。
    if inlines.len() == 1 {
        hints.clear();
        hints.push(Next::LineEnd.into());
    } else {
        fill_next_hints(hints, inlines, |inline| match inline {
            Inline::Text { plain, .. } | Inline::Ruby { plain, .. } if plain.is_preformatted() => {
                Look::Preserved
            }
            _ => Look::Normal,
        });
    }
    for (inline, &ahead) in inlines.iter_mut().zip(hints.iter()) {
        ws_carry_update(&mut carry, inline);
        let inline_breaks = match inline {
            Inline::Ruby { runs, .. } if !runs.breaks().is_empty() => {
                Some(runs.breaks().iter().map(|b| b.0).collect::<Vec<_>>())
            }
            _ => None,
        };
        let count = match inline {
            Inline::Text { text, plain, .. }
            | Inline::Ruby {
                base: text, plain, ..
            } => {
                let breaks = inline_breaks.unwrap_or_default();
                if !breaks.is_empty() && !plain.is_preformatted() {
                    let (mask, count) =
                        write_broken_text(text, &breaks, &mut carry, ahead, out.as_deref_mut());
                    *plain = mask;
                    count
                } else if plain.is_preformatted() {
                    carry = Carry {
                        at_space: false,
                        prev: text.chars().next_back(),
                        broke: false,
                    };
                    match out.as_deref_mut() {
                        Some(out) => plain.push_plain(text, out),
                        None => plain.count(text),
                    }
                } else {
                    let (mask, count) =
                        write_text(text, &mut carry, ahead, keep, out.as_deref_mut());
                    *plain = mask;
                    count
                }
            }
            // 式の本文は組版の字と別なので、それだけで 1 つの行として扱う。
            Inline::Math { text, plain, .. } => {
                let mut alone = Carry::LINE_START;
                let (mask, count) = write_text(
                    text,
                    &mut alone,
                    Next::LineEnd.into(),
                    keep,
                    out.as_deref_mut(),
                );
                *plain = mask;
                count
            }
            _ => 0,
        };
        each(out.as_deref_mut(), inline, count);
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
    // 空白を保つ要素の中の空白は字なので、ここでいう空行にしない。
    inlines
        .iter()
        .any(|i| matches!(i, Inline::Text { text, .. } if !is_collapsible_blank(text)))
        && inlines.iter().all(|i| {
            !matches!(i, Inline::Text { plain, .. } if plain.is_preformatted()) &&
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

/// `text` を 1 つの行として `white-space: normal` で処理した字（本文でないルビの読みに使う）。
pub(crate) fn shown_text_of(text: &str) -> Cow<'_, str> {
    // 行の頭と終わりにも、途中にも、直すものが無ければそのまま。
    let bytes = text.as_bytes();
    if bytes.first() != Some(&b' ')
        && bytes.last() != Some(&b' ')
        && !has_break_tab_or_spaces(bytes)
    {
        return Cow::Borrowed(text);
    }
    let mut carry = Carry::LINE_START;
    let mut shown = String::new();
    mask_text(text, &mut carry, Next::LineEnd.into()).push_plain(text, &mut shown);
    Cow::Owned(shown)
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
    /// 画像・罫線・埋め込みの要素の場所。原文の順で、字の位置は戻らない。塊を作る読みと
    /// 出どころを控える読みだけが持つ。
    #[cfg_attr(not(test), allow(dead_code, reason = "今は試験だけが読む"))]
    pub(crate) objects: Vec<ObjectPlace>,
    /// 捨てた塊（場所を指す先の印だけのもの）の印。（残した塊の何番目の前か、要素の行、字の位置）。
    /// 木を作る読みだけが持つ。塊に入れないので、組版と同じ塊の並びは変わらない。
    pub(crate) places: Vec<(u32, ElemId, u32)>,
    /// `id` を持つ要素があるか。木を作る読みが使う。
    pub(crate) has_ids: bool,
    /// `aria-labelledby`・`aria-describedby`・`aria-description` を持つ要素があるか。要素の番号を
    /// 持つ読みだけが調べる。
    pub(crate) has_references: bool,
}

/// 章の中の 1 つの画像・罫線・埋め込みの場所。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code, reason = "今は試験だけが読む"))]
pub(crate) struct ObjectPlace {
    /// 章の字の位置。章の原文は 32 MiB までなので、`u32` で足りる。
    pub char_offset: u32,
    /// 同じ字の位置にある物の中の番号（0 から）。
    pub index: u32,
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

#[cfg(test)]
mod mask_tests {
    use super::*;

    /// 早道を持つ `mask_text` は、どの短い字の並びと前後の状態でも、処理をそのまま通した
    /// `PlainMask::from_process` と同じ印と同じ引き継ぎを返す。印を作りながら書く本文と字数は、
    /// 印を作ってから [`PlainMask::push_plain`] で書いた物と同じで、印を作らない読みでも同じ。
    #[test]
    fn the_short_way_gives_the_same_mask_as_the_full_processing() {
        const CHARS: [char; 8] = [' ', '\n', '\r', '\t', 'a', '和', '\u{200b}', '\u{3000}'];
        let mut texts = vec![String::new()];
        let mut from = 0;
        for _ in 0..5 {
            let to = texts.len();
            for i in from..to {
                for c in CHARS {
                    let longer = format!("{}{c}", texts[i]);
                    texts.push(longer);
                }
            }
            from = to;
        }
        let carry = |at_space, prev, broke| Carry {
            at_space,
            prev,
            broke,
        };
        let carries = [
            Carry::LINE_START,
            carry(false, Some('a'), false),
            carry(false, Some('和'), false),
            carry(true, Some(' '), false),
            carry(true, Some(' '), true),
        ];
        let nexts = [
            Next::Char('a'),
            Next::Char('和'),
            Next::LineEnd,
            Next::Other,
        ];
        for text in &texts {
            for before in carries {
                for next in nexts {
                    for broke in [false, true] {
                        let ahead = Ahead { next, broke };
                        let (mut short, mut full) = (before, before);
                        let masks = (
                            mask_text(text, &mut short, ahead),
                            PlainMask::from_process(text, &mut full, ahead),
                        );
                        assert_eq!(masks.0, masks.1, "{text:?} {before:?} {ahead:?}");
                        assert_eq!(
                            (short.at_space, short.prev, short.broke),
                            (full.at_space, full.prev, full.broke),
                            "{text:?} {before:?} {ahead:?}"
                        );
                        // 続いた半角の空白は、1 つにしても書く本文が変わらない。
                        let mut single = text.clone();
                        while single.contains("  ") {
                            single = single.replace("  ", " ");
                        }
                        let written = |text: &str| {
                            let (mut carry, mut out) = (before, String::new());
                            write_text(text, &mut carry, ahead, false, Some(&mut out));
                            out
                        };
                        assert_eq!(
                            written(text),
                            written(&single),
                            "{text:?} {before:?} {ahead:?}"
                        );
                        let mut expected = String::from("前");
                        let count = masks.1.push_plain(text, &mut expected);
                        for keep in [true, false] {
                            let mut carry = before;
                            let mut out = String::from("前");
                            let got = write_text(text, &mut carry, ahead, keep, Some(&mut out));
                            assert_eq!(
                                (&out, got.1),
                                (&expected, count),
                                "{text:?} {before:?} {ahead:?} {keep}"
                            );
                            assert_eq!(
                                got.0 == masks.1,
                                keep || masks.1 == PlainMask::default(),
                                "{text:?} {before:?} {ahead:?} {keep}"
                            );
                            assert_eq!(
                                (carry.at_space, carry.prev, carry.broke),
                                (full.at_space, full.prev, full.broke),
                                "{text:?} {before:?} {ahead:?} {keep}"
                            );
                            let mut carry = before;
                            let counted = write_text(text, &mut carry, ahead, keep, None).1;
                            assert_eq!(counted, count, "{text:?} {before:?} {ahead:?} {keep}");
                        }
                    }
                }
            }
        }
    }
}
