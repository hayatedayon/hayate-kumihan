//! Typesetting: blocks -> items -> columns/rows -> display list.
//!
//! Approach: shape each text run horizontally with cosmic-text (with the
//! OpenType `vert` feature enabled for vertical writing, so brackets,
//! long-vowel marks and punctuation get their vertical forms from the
//! font), then transpose glyph positions into vertical columns
//! (right to left) or horizontal rows (top to bottom).
//!
//! - Ruby sits right of the base text (vertical) / above it (horizontal).
//! - 縦中横: short digit runs (1-2 digits) and `text-combine-upright`
//!   spans are set horizontally inside one cell.
//! - Kinsoku (line-head / line-end prohibition) is handled minimally.
//! - Each chapter starts on a new page; headings get no first-line indent.
//! - `text-align` start/end/center/justify applies per block.

use crate::book::Book;
use crate::color::Color;
use crate::css::{
    AlignItems, Clear, ComputedStyle, Display, FlexDirection, Float, JustifyContent, Position,
    ResolveContext, StyleSheet, TextAlign, TrackSize, TransformFn,
};
use crate::display::{
    BlendMode, ClipPath, DecodedImage, DisplayEffects, DisplayItem, FilterFn, GlyphPlacement,
    Gradient, ImageHandle, ImageId, ImageMeta, ImagePlacement, LinkArea, LinkTarget, Page, Rect,
    RectPlacement, Shadow, Transform,
};
use crate::fonts::{FontId, FontWeight, GlyphFlags};
use crate::html::{Block, ElemRef, Inline};
use crate::location::CharOffset;
use crate::whitespace;
use crate::{FontAlias, LayoutSettings, PageSide, WritingMode};
use cosmic_text::{
    Attrs, Buffer, CacheKeyFlags, Family, FontFeatures, FontSystem, Metrics, Shaping, Style, Weight,
};
use std::collections::HashMap;
use std::sync::Arc;

/// 同じ整形の区間で共有する、まれな装飾（リンク・圏点・下線・背景・字形の上下ずれなど）。
///
/// 1 回の `Shaper::shape` で高々 1 つ作り、区間の字形が `Arc` で共有する。
/// 字形ごとに持つと 1 字形が 128 バイトになり、章全体の区間（`Segment`）が
/// 組む間のメモリの大半を占める。装飾の無い字形は `None` の 8 バイトだけを持つので、
/// 行を分けるために字形を複製する（`Item::clone`）ときも軽い。
///
/// 共有しているので、作った後に書き換えない。字形ごとに変えたい値
/// （`annotation`・`z_index`）は `Glyph` に直接置く。
#[derive(Clone, Default)]
struct GlyphDeco {
    link: Option<Arc<str>>,
    /// 圏点 mark glyph (half size), when text-emphasis applies.
    emphasis: Option<Box<Glyph>>,
    /// Mark on the under side (`text-emphasis-position`).
    emphasis_under: bool,
    underline: bool,
    overline: bool,
    line_through: bool,
    background: Option<[u8; 4]>,
    /// `text-decoration-style` (solid/dashed/dotted/double/wavy).
    decoration_style: Option<Arc<str>>,
    decoration_color: Option<[u8; 4]>,
    decoration_thickness: Option<f32>,
    /// `vertical-align` baseline shift, ratio of font size.
    baseline_shift: f32,
}

impl GlyphDeco {
    /// 全部が既定の値か。既定なら字形は `GlyphDeco` を持たない（`None`）。
    fn is_default(&self) -> bool {
        self.link.is_none()
            && self.emphasis.is_none()
            && !self.emphasis_under
            && !self.underline
            && !self.overline
            && !self.line_through
            && self.background.is_none()
            && self.decoration_style.is_none()
            && self.decoration_color.is_none()
            && self.decoration_thickness.is_none()
            && self.baseline_shift == 0.0
    }
}

/// 区間が章の全字形を持つので、`Glyph` と、それを持つ `Item` の大きさは、
/// 組む間のメモリに直接効く（大きさはテストで固定してある）。
/// 装飾の欄は、字形ごとに違う値でなければ `GlyphDeco` へ置く。
#[derive(Clone)]
struct Glyph {
    font_id: cosmic_text::fontdb::ID,
    glyph_id: u16,
    font_size: f32,
    weight: cosmic_text::fontdb::Weight,
    flags: CacheKeyFlags,
    advance: f32,
    color: [u8; 4],
    /// 区間で共有するまれな装飾。装飾が無ければ `None`。
    deco: Option<Arc<GlyphDeco>>,
    /// Char offset in the chapter plain text (see html::chapter_plain_text).
    /// 表示項目（`GlyphPlacement`）と同じ `u32` で持ち、届かない大きさは `u32::MAX` で止める。
    char_offset: u32,
    /// Chars this glyph covers (ligatures cover several).
    /// 表示項目と同じ `u16` で持ち、届かない大きさは `u16::MAX` で止める。
    char_len: u16,
    ch: char,
    annotation: bool,
    /// Shared decorations for the whole shaped run (shadow /
    /// transform / clip / filter / mask); `None` when plain, so
    /// cloning a glyph for line breaking stays cheap.
    effects: Option<Arc<DisplayEffects>>,
    z_index: i32,
}

impl Glyph {
    fn link(&self) -> Option<&Arc<str>> {
        self.deco.as_deref().and_then(|d| d.link.as_ref())
    }
    fn emphasis(&self) -> Option<&Glyph> {
        self.deco.as_deref().and_then(|d| d.emphasis.as_deref())
    }
    fn emphasis_under(&self) -> bool {
        self.deco.as_deref().is_some_and(|d| d.emphasis_under)
    }
    fn underline(&self) -> bool {
        self.deco.as_deref().is_some_and(|d| d.underline)
    }
    fn overline(&self) -> bool {
        self.deco.as_deref().is_some_and(|d| d.overline)
    }
    fn line_through(&self) -> bool {
        self.deco.as_deref().is_some_and(|d| d.line_through)
    }
    fn background(&self) -> Option<[u8; 4]> {
        self.deco.as_deref().and_then(|d| d.background)
    }
    fn decoration_style(&self) -> Option<&str> {
        self.deco
            .as_deref()
            .and_then(|d| d.decoration_style.as_deref())
    }
    fn decoration_color(&self) -> Option<[u8; 4]> {
        self.deco.as_deref().and_then(|d| d.decoration_color)
    }
    fn decoration_thickness(&self) -> Option<f32> {
        self.deco.as_deref().and_then(|d| d.decoration_thickness)
    }
    fn baseline_shift(&self) -> f32 {
        self.deco.as_deref().map_or(0.0, |d| d.baseline_shift)
    }
}

#[derive(Clone)]
enum Item {
    Glyph(Glyph),
    Ruby {
        base: Vec<Glyph>,
        rt: Vec<Glyph>,
        /// Left ruby (`ruby-position: under`): reading on the
        /// left of the base in vertical writing, below it in
        /// horizontal writing.
        left: bool,
        /// `ruby-overhang: none` forbids hanging into the
        /// neighbouring characters.
        overhang: bool,
    },
    /// 縦中横: glyphs set horizontally inside one cell of `cell` px.
    Tcy {
        glyphs: Vec<Glyph>,
        cell: f32,
    },
    /// Sideways run (long digit strings / Latin words) kept unbroken.
    Sideways(Vec<Glyph>),
    /// Inline `writing-mode: vertical-*` span inside horizontal
    /// text: glyphs stacked top-to-bottom in one column cell.
    VerticalRun(Vec<Glyph>),
    /// 割注: half-size text split into two rows inside one line.
    /// `size` is the base (full) font size; rows read first-then-second
    /// (right-then-left in vertical, top-then-bottom in horizontal).
    Warichu {
        rows: [Vec<Glyph>; 2],
        size: f32,
    },
    /// Hyphenation point inside a long Latin word. Zero advance
    /// unless the line breaker ends the line here, in which case
    /// it activates and the hyphen glyph is drawn.
    Hyphen {
        glyph: Glyph,
        active: bool,
    },
    /// Typeset MathML box. Glyphs/rules are positioned relative
    /// to the box's left edge and baseline; `advance` is the
    /// along-flow size and `cross` the cross-flow size.
    Math {
        glyphs: Vec<(Glyph, f32, f32)>,
        rects: Vec<(f32, f32, f32, f32)>,
        width: f32,
        ascent: f32,
        /// Total box height (ascent + descent).
        height: f32,
        advance: f32,
        cross: f32,
        /// Vertical writing with a formula too wide for the
        /// column: the box is rotated 90° clockwise, like a
        /// sideways Latin run.
        sideways: bool,
        color: [u8; 4],
    },
    /// An image in the line: a list marker (`list-style-image`) or a small
    /// `<img>` that sits in the text. Never plain text, so it takes no
    /// character position.
    InlineImage {
        image: ImageHandle,
        /// Drawn size.
        width: f32,
        height: f32,
        /// Space the image takes along the line (a marker leaves a gap after it).
        advance: f32,
        /// Size across the line: the height in horizontal text, the width in vertical text.
        cross: f32,
        /// `Some(rise)`: the bottom edge sits `rise` above the baseline
        /// (`vertical-align`). `None`: centred on the line (a marker).
        lift: Option<f32>,
        /// Source and `alt` for the placed image; `None` for a marker.
        meta: Option<Box<ImageMeta>>,
    },
    /// `<hr>`: a rule across the line (a column's length in vertical
    /// text). It takes no width of its own, so the line holds nothing
    /// else; `length` shortens it, centred, when the element sets a width.
    Rule {
        thickness: f32,
        color: [u8; 4],
        length: Option<f32>,
    },
    /// Alignment change at a block boundary inside a merged
    /// multi-column segment; consumed by the line breaker.
    AlignChange(TextAlign),
    /// First-line indent (kept at column/row start).
    Indent(f32),
    /// Margin space (dropped at column/row start).
    Space(f32),
    Break,
    /// Table cell boundary with the cell's own style.
    CellEnd {
        background: Option<[u8; 4]>,
        border: Option<(f32, [u8; 4])>,
        padding: f32,
        colspan: usize,
        rowspan: usize,
        /// CSS `width` / `min-width` / `max-width` of the cell.
        width: Option<f32>,
        min_width: Option<f32>,
        max_width: Option<f32>,
    },
}

impl Item {
    fn advance(&self) -> f32 {
        match self {
            Item::Glyph(g) => g.advance,
            Item::Ruby { base, .. } => base.iter().map(|g| g.advance).sum(),
            Item::Tcy { cell, .. } => *cell,
            Item::Sideways(glyphs) => glyphs.iter().map(|g| g.advance).sum(),
            Item::VerticalRun(glyphs) => glyphs.iter().map(|g| g.font_size).fold(0.0, f32::max),
            Item::Warichu { rows, .. } => rows
                .iter()
                .map(|r| r.iter().map(|g| g.advance).sum::<f32>())
                .fold(0.0, f32::max),
            Item::Math { advance, .. } => *advance,
            Item::InlineImage { advance, .. } => *advance,
            Item::Indent(px) | Item::Space(px) => *px,
            Item::Hyphen { glyph, active } => {
                if *active {
                    glyph.advance
                } else {
                    0.0
                }
            }
            Item::Break | Item::CellEnd { .. } | Item::AlignChange(_) | Item::Rule { .. } => 0.0,
        }
    }
    fn first_char(&self) -> Option<char> {
        match self {
            Item::Glyph(g) => Some(g.ch),
            Item::Ruby { base, .. } => base.first().map(|g| g.ch),
            Item::Tcy { glyphs, .. } => glyphs.first().map(|g| g.ch),
            Item::Sideways(glyphs) => glyphs.first().map(|g| g.ch),
            Item::VerticalRun(glyphs) => glyphs.first().map(|g| g.ch),
            Item::Warichu { rows, .. } => rows[0].first().map(|g| g.ch),
            Item::Math { glyphs, .. } => glyphs.first().map(|(g, _, _)| g.ch),
            _ => None,
        }
    }
    /// 行頭禁則の表で調べる、項目の先頭の字。語（`Sideways`）の両端の引用符や空白は、語の字に
    /// 付いているので調べない（ドイツ語の `„Hallo“` は、閉じに `“` を使う）。表が働くのは、
    /// 和文の字の間の、1 字だけの引用符である。
    fn kinsoku_head_char(&self) -> Option<char> {
        self.first_char()
            .filter(|&c| !(matches!(self, Item::Sideways(_)) && is_word_joiner(c)))
    }
    /// 行末禁則の表で調べる、項目の末尾の字（`kinsoku_head_char` と同じ扱い）。
    fn kinsoku_tail_char(&self) -> Option<char> {
        self.last_char()
            .filter(|&c| !(matches!(self, Item::Sideways(_)) && is_word_joiner(c)))
    }
    fn last_char(&self) -> Option<char> {
        match self {
            Item::Glyph(g) => Some(g.ch),
            Item::Ruby { base, .. } => base.last().map(|g| g.ch),
            Item::Tcy { glyphs, .. } => glyphs.last().map(|g| g.ch),
            Item::Sideways(glyphs) => glyphs.last().map(|g| g.ch),
            Item::VerticalRun(glyphs) => glyphs.last().map(|g| g.ch),
            Item::Warichu { rows, .. } => rows[1].last().or(rows[0].last()).map(|g| g.ch),
            Item::Math { glyphs, .. } => glyphs.last().map(|(g, _, _)| g.ch),
            _ => None,
        }
    }
}

/// A block's membership in a flex/grid container: the
/// container's computed style plus this item's own style.
/// Consecutive segments with the same `key` form one container;
/// `new_item` is false for continuation blocks of a nested item.
#[derive(Clone)]
struct ContainerTag {
    key: String,
    container: ComputedStyle,
    item: ComputedStyle,
    new_item: bool,
}

/// 文字のブロックの float での、区間の役目。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TextFloatRole {
    /// float の箱（ラベル）の区間。
    Float,
    /// float の後ろに並べる箱（`overflow` が `visible` 以外の箱）の区間。
    Beside,
}

/// 文字のブロックの float を、横に並べて組むための印。`chapter_segments` が、float の箱とその後ろの
/// 箱の形がそろったときだけ付ける。同じ組の区間は同じ `group` を持つ。
#[derive(Clone, Debug)]
struct TextFloatTag {
    group: u32,
    role: TextFloatRole,
    /// float の側。縦組みでは段の頭に置くので、どちらの側でも同じ。
    side: Float,
    /// float の箱の、行に沿う向きの幅（行の長さの半分で抑えた後の値）。
    width: f32,
    /// float の箱と後ろの箱の間の余白。
    gap: f32,
}

enum Segment {
    Text {
        items: Vec<Item>,
        align: TextAlign,
        chapter: usize,
        /// Block background / border (nearest ancestor that sets
        /// them), drawn behind the block's lines, per page when
        /// the block crosses a page break.
        background: Option<[u8; 4]>,
        border: Option<(f32, [u8; 4])>,
        /// True for `<tr>` rows; consecutive rows form a table.
        table_row: bool,
        /// `clear`: start below matching floats.
        clear: Clear,
        /// Multi-column spec (count, width, gap) from the nearest
        /// ancestor that sets it. Horizontal: side-by-side columns;
        /// vertical: stacked tiers (上段・下段).
        columns: Option<(Option<usize>, Option<f32>, Option<f32>)>,
        /// Inline-start indent applied to every line
        /// (`margin-inline-start`); with `text-indent` this
        /// makes a hanging indent （折り返し字下げ）.
        hanging: f32,
        /// Block-direction margins (cross-axis space before /
        /// after the block), already picked for the writing
        /// mode. Zero for table rows and merged continuations.
        block_before: f32,
        block_after: f32,
        /// Heading block: line advance snaps to the pitch grid.
        heading: bool,
        /// `border-radius` for the block background box.
        radius: f32,
        /// `break-inside: avoid`.
        break_inside_avoid: bool,
        /// `orphans` / `widows` for this block.
        orphans: usize,
        widows: usize,
        /// Flex/grid container this block is an item of.
        container: Option<Box<ContainerTag>>,
        /// Element-level `writing-mode` differing from the book
        /// flow: Some(true) = vertical box, Some(false) =
        /// horizontal box.
        writing_override: Option<bool>,
        /// Full style of the nearest box-painting ancestor (or
        /// the block itself): padding, gradient, shadow,
        /// position, transform, overflow, counters, ...
        box_style: Option<Box<ComputedStyle>>,
        /// `::first-line` style, when a rule sets it.
        first_line: Option<Box<ComputedStyle>>,
        /// 文字のブロックの float（ラベルの箱）か、その後ろに並べる箱の区間であることの印。
        text_float: Option<Box<TextFloatTag>>,
    },
    Image {
        image: ImageHandle,
        chapter: usize,
        /// Where the image sits in the chapter's plain text.
        char_offset: usize,
        float: Float,
        /// CSS width/height in page px, when specified.
        width: Option<f32>,
        height: Option<f32>,
        /// Archive path of the source image; `None` for inline SVG.
        href: Option<String>,
        alt: String,
        object_fit: Option<String>,
        object_position: (f32, f32),
        container: Option<Box<ContainerTag>>,
        /// Element style: radius/shadow/transform/filter/
        /// position/aspect-ratio for the placed image.
        style: Option<Box<ComputedStyle>>,
    },
    PageBreak(Option<String>),
}

fn debug_rss(stage: &str) {
    if std::env::var_os("HAYATE_DEBUG_RSS").is_some() {
        let rss = std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| {
                s.lines()
                    .find(|l| l.starts_with("VmRSS:"))
                    .and_then(|l| l.split_whitespace().nth(1))
                    .and_then(|v| v.parse::<f64>().ok())
            })
            .unwrap_or(0.0)
            / 1024.0;
        eprintln!("rss[{stage}]={rss:.1}MiB");
    }
}

/// Characters that must not start a column/row （行頭禁則）.
/// JIS X 4051 based: closing punctuation/brackets, small kana,
/// prolonged-sound and iteration marks, middle dot, percent and
/// degree signs, halfwidth forms included.
fn head_prohibited(c: char) -> bool {
    matches!(
        c,
        // 句読点・中点・疑問符/感嘆符
        '、' | '。' | '，' | '．' | '・' | '：' | '；' | '！' | '？'
        // 閉じ括弧類
        | '）' | '〕' | '］' | '｝' | '〉' | '》' | '」' | '』' | '】'
        | '〙' | '〗' | '〟' | ')' | ']' | '}'
        // 小書き仮名
        | 'ぁ' | 'ぃ' | 'ぅ' | 'ぇ' | 'ぉ' | 'っ' | 'ゃ' | 'ゅ' | 'ょ' | 'ゎ'
        | 'ァ' | 'ィ' | 'ゥ' | 'ェ' | 'ォ' | 'ッ' | 'ャ' | 'ュ' | 'ョ' | 'ヮ'
        | 'ヵ' | 'ヶ' | 'ゕ' | 'ゖ'
        | 'ｧ' | 'ｨ' | 'ｩ' | 'ｪ' | 'ｫ' | 'ｯ' | 'ｬ' | 'ｭ' | 'ｮ'
        // 長音・繰り返し・波ダッシュ・三点リーダ
        | 'ー' | '々' | '〻' | 'ゝ' | 'ゞ' | 'ヽ' | 'ヾ' | '～' | '〜'
        | '‥' | '…' | '―'
        // 単位・記号の後置
        | '％' | '‰' | '℃' | '°' | '%' | ',' | '.' | ':' | ';' | '!' | '?'
        // 欧文の閉じ引用符
        | '\u{2019}' | '\u{201d}' | '\u{bb}' | '\u{203a}'
    )
}

/// Characters that may hang past the line end （ぶら下げ）:
/// sentence punctuation only, per JIS X 4051 practice. Other
/// head-prohibited characters are squeezed in （追い込み） when
/// the overflow is small, otherwise the previous character is
/// pushed to the next line with them （追い出し）.
/// `line-break: loose` head-prohibited set: punctuation and
/// closing brackets only; small kana, prolonged sound and
/// iteration marks may head a line.
fn head_prohibited_loose(c: char) -> bool {
    matches!(
        c,
        '、' | '。'
            | '，'
            | '．'
            | '・'
            | '：'
            | '；'
            | '！'
            | '？'
            | '）'
            | '〕'
            | '］'
            | '｝'
            | '〉'
            | '》'
            | '」'
            | '』'
            | '】'
            | ')'
            | ']'
            | '}'
            | '%'
            | ','
            | '.'
            | ':'
            | ';'
            | '!'
            | '?'
            | '\u{2019}'
            | '\u{201d}'
            | '\u{bb}'
            | '\u{203a}'
    )
}

fn hanging_punctuation(c: char) -> bool {
    matches!(c, '、' | '。' | '，' | '．' | ',' | '.')
}

/// Characters that must not end a column/row （行末禁則）:
/// opening brackets and currency prefixes.
fn end_prohibited(c: char) -> bool {
    matches!(
        c,
        '（' | '〔'
            | '［'
            | '｛'
            | '〈'
            | '《'
            | '「'
            | '『'
            | '【'
            | '〘'
            | '〖'
            | '〝'
            | '('
            | '['
            | '{'
            | '¥'
            | '￥'
            | '$'
            | '£'
            | '€'
            | '\u{2018}'
            | '\u{201c}'
            | '\u{ab}'
            | '\u{2039}'
    )
}

/// `text-combine-upright` を、この文字列に適用するか。`digits N` のときは、半角の数字だけで
/// N 桁以下のものだけを 1 マスに組む（`all`・`horizontal` は `None` で、全部を組む）。
fn tcy_applies(text: &str, max_digits: Option<u8>) -> bool {
    match max_digits {
        None => true,
        Some(n) => {
            !text.is_empty()
                && text.chars().count() <= usize::from(n)
                && text.chars().all(|c| c.is_ascii_digit())
        }
    }
}

/// Glyphs drawn rotated 90 degrees clockwise in vertical text.
/// CJK brackets/punctuation get vertical forms from the font's `vert`
/// feature, so only sideways Latin/ASCII remains here.
fn rotate_in_vertical(c: char) -> bool {
    c.is_ascii_graphic()
}

/// How a text run is shaped: family, weight, slant, color.
#[derive(Clone)]
struct RunStyle {
    family: FamilyChoice,
    /// `unicode-range` of the primary face; text outside it
    /// shapes with `fallback_family` (next font-family list
    /// entry, or the reader font).
    unicode_ranges: Vec<(u32, u32)>,
    fallback_family: FamilyChoice,
    /// The `font-family` entries after the first, in order. When the first
    /// family is not installed, the first of these that is installed (or a
    /// generic family) is used (see `Shaper::usable_family`).
    family_rest: Vec<FamilyChoice>,
    weight: u16,
    italic: bool,
    color: [u8; 4],
    link: Option<Arc<str>>,
    emphasis: bool,
    emphasis_mark: Option<String>,
    emphasis_color: Option<[u8; 4]>,
    emphasis_under: bool,
    /// `text-spacing-trim: space-all/space-first` disables
    /// yakumono tightening.
    spacing_trim: bool,
    /// `text-autospace: no-autospace` disables 和欧間隔.
    autospace: bool,
    hyphenate_character: Option<String>,
    hyphenate_limit_chars: (usize, usize, usize),
    underline: bool,
    overline: bool,
    line_through: bool,
    background: Option<[u8; 4]>,
    hyphens: bool,
    letter_spacing: f32,
    decoration_style: Option<String>,
    decoration_color: Option<[u8; 4]>,
    decoration_thickness: Option<f32>,
    baseline_shift: f32,
    break_all: bool,
    text_shadow: Vec<Shadow>,
    transform_fns: Vec<TransformFn>,
    transform_origin: (f32, f32, f32, f32),
    clip: Option<ClipPath>,
    filter: Vec<FilterFn>,
    z_index: i32,
    mask: Option<Gradient>,
    word_spacing: f32,
    font_features: Vec<(String, u32)>,
    font_stretch: f32,
    /// Generated content (::before/::after/marker): glyphs are
    /// annotations so they never pollute char ranges/search.
    annotation: bool,
}

/// How many `font-family` entries after the first are kept to look for an
/// installed one.
const MAX_FAMILY_CANDIDATES: usize = 8;

#[derive(Clone)]
enum FamilyChoice {
    Name(String),
    /// 本の字体の面。`weights` は、その面を選んだ `@font-face` が示す太さの範囲。
    Book {
        name: String,
        weights: (u16, u16),
    },
    Serif,
    SansSerif,
    Monospace,
}

impl RunStyle {
    fn from_computed(
        style: &ComputedStyle,
        settings: &LayoutSettings,
        font_aliases: &[FontAlias],
    ) -> Self {
        let families: Vec<&str> = style
            .font_family
            .as_deref()
            .map(|list| {
                list.split(',')
                    .map(|f| f.trim())
                    .filter(|f| !f.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let pick = |name: Option<&str>| -> (FamilyChoice, Vec<(u32, u32)>) {
            match name {
                None => (FamilyChoice::Name(settings.font_family.clone()), Vec::new()),
                Some(name) => match name.to_ascii_lowercase().as_str() {
                    "serif" => (FamilyChoice::Name(settings.font_family.clone()), Vec::new()),
                    "sans-serif" | "sans" => (FamilyChoice::SansSerif, Vec::new()),
                    "monospace" | "mono" => (FamilyChoice::Monospace, Vec::new()),
                    "cursive" | "fantasy" => (FamilyChoice::Serif, Vec::new()),
                    _ => match resolve_font_alias_entry(
                        font_aliases,
                        name,
                        style.font_weight,
                        style.italic,
                    ) {
                        Some(alias) => (
                            FamilyChoice::Book {
                                name: alias.actual.clone(),
                                weights: (alias.weight, alias.weight_max),
                            },
                            alias.unicode_ranges.clone(),
                        ),
                        // The internal name of a book font is not a name a style sheet
                        // can use: it counts as a family that is not installed.
                        None if name.starts_with(crate::fonts::BOOK_FAMILY_PREFIX) => {
                            (FamilyChoice::Name(String::new()), Vec::new())
                        }
                        None => (FamilyChoice::Name(name.to_string()), Vec::new()),
                    },
                },
            }
        };
        let (family, unicode_ranges) = pick(families.first().copied());
        let (fallback_family, _) = pick(families.get(1).copied());
        let family_rest: Vec<FamilyChoice> = families
            .iter()
            .skip(1)
            .take(MAX_FAMILY_CANDIDATES)
            .map(|name| pick(Some(name)).0)
            .collect();
        // Theme colour: overrides CSS when asked, otherwise only
        // replaces the unset default (link colour etc. survive).
        let mut color = match settings.text_color {
            Some(theme) if settings.override_css_color || !style.color_set => theme.to_array(),
            _ => style.color,
        };
        color[3] = (f32::from(color[3]) * style.opacity.clamp(0.0, 1.0)) as u8;
        // font-variation-settings: the registered axes cosmic-text
        // can express map onto weight/stretch/slant. Custom axes
        // have no shaping path in cosmic-text and are dropped
        // (documented in docs/epub-coverage.md).
        let mut weight = style.font_weight;
        let mut italic = style.italic;
        let mut font_stretch = style.font_stretch;
        for (axis, value) in &style.font_variation_settings {
            match axis.as_str() {
                "wght" => weight = value.clamp(1.0, 1000.0) as u16,
                "wdth" => font_stretch = value.clamp(1.0, 1000.0),
                "ital" if *value >= 0.5 => italic = true,
                "slnt" if *value != 0.0 => italic = true,
                _ => {}
            }
        }
        Self {
            family,
            unicode_ranges,
            fallback_family,
            family_rest,
            weight,
            italic,
            color,
            link: None,
            emphasis: style.text_emphasis,
            emphasis_mark: style.emphasis_mark.clone(),
            emphasis_color: style.emphasis_color,
            emphasis_under: style.emphasis_under,
            spacing_trim: !matches!(
                style.text_spacing_trim.as_str(),
                "space-all" | "space-first"
            ),
            autospace: !style.text_autospace.contains("no-autospace"),
            hyphenate_character: style.hyphenate_character.clone(),
            hyphenate_limit_chars: style.hyphenate_limit_chars,
            underline: style.underline,
            overline: style.overline,
            line_through: style.line_through,
            background: style.background_color.map(|mut c| {
                c[3] = (f32::from(c[3]) * style.opacity.clamp(0.0, 1.0)) as u8;
                c
            }),
            hyphens: style.hyphens,
            letter_spacing: style.letter_spacing + settings.letter_spacing,
            decoration_style: style.decoration_style.clone(),
            decoration_color: style.decoration_color,
            decoration_thickness: style.decoration_thickness,
            baseline_shift: style.baseline_shift,
            break_all: style.break_all,
            text_shadow: style.text_shadow.clone(),
            transform_fns: style.transform.clone(),
            transform_origin: style.transform_origin,
            clip: style.clip_path.clone(),
            filter: style.filter.clone(),
            z_index: style.z_index,
            mask: style.mask_gradient.clone(),
            word_spacing: style.word_spacing,
            font_features: effective_font_features(style),
            font_stretch,
            annotation: false,
        }
    }
}

/// Pick the `@font-face` face for a CSS family at the requested
/// weight/slant: exact slant first, then closest weight (a face
/// whose declared range covers the weight counts as exact).
/// Returns the family name the font file reports.
fn resolve_font_alias_entry<'a>(
    aliases: &'a [FontAlias],
    family: &str,
    weight: u16,
    italic: bool,
) -> Option<&'a FontAlias> {
    let family = family.to_ascii_lowercase();
    aliases
        .iter()
        .filter(|a| a.family == family)
        .min_by_key(|a| {
            let slant_penalty = u32::from(a.italic != italic) * 1_000_000;
            slant_penalty + css_weight_rank(weight, a.weight, a.weight_max)
        })
}

/// CSS の font-weight の照合で、面（太さの範囲が `lo..=hi`）が要求の太さ `desired` にどれだけ遠いか。
/// 小さいほど先に選ばれる。要求が範囲に入る面がいちばん近く、そのあとは、要求が 400 未満なら軽い方（近い順）→
/// 重い方、500 より大きければ重い方→軽い方、400〜500 なら 500 までの重い方→軽い方→500 より重い方の順。
fn css_weight_rank(desired: u16, lo: u16, hi: u16) -> u32 {
    let (lo, hi) = (lo.min(hi), lo.max(hi));
    if (lo..=hi).contains(&desired) {
        return 0;
    }
    let below = hi < desired;
    let distance = u32::from(if below { desired - hi } else { lo - desired });
    let tier: u32 = if desired < 400 {
        if below {
            1
        } else {
            2
        }
    } else if desired > 500 {
        if below {
            2
        } else {
            1
        }
    } else if !below && lo <= 500 {
        1
    } else if below {
        2
    } else {
        3
    };
    tier * 100_000 + distance
}

/// Resolve a CSS transform list into an affine matrix about the
/// transform-origin of a `w` x `h` box whose top-left is the
/// local origin. The returned matrix maps local box coordinates
/// to transformed local coordinates; callers that place items in
/// page space compose with their box position, and the renderer
/// applies glyph transforms about the glyph cell.
fn resolve_transform(
    fns: &[TransformFn],
    origin: (f32, f32, f32, f32),
    w: f32,
    h: f32,
) -> Option<Transform> {
    if fns.is_empty() {
        return None;
    }
    let mut m = Transform::identity();
    for f in fns {
        let t = match *f {
            TransformFn::Translate(x, xp, y, yp) => {
                Transform::translate(x + xp / 100.0 * w, y + yp / 100.0 * h)
            }
            TransformFn::Rotate(deg) => {
                let rad = deg.to_radians();
                Transform([rad.cos(), rad.sin(), -rad.sin(), rad.cos(), 0.0, 0.0])
            }
            TransformFn::Scale(sx, sy) => Transform([sx, 0.0, 0.0, sy, 0.0, 0.0]),
            TransformFn::Skew(ax, ay) => Transform([
                1.0,
                ay.to_radians().tan(),
                ax.to_radians().tan(),
                1.0,
                0.0,
                0.0,
            ]),
            TransformFn::Matrix(m) => Transform(m),
        };
        m = m.then(t);
    }
    let (ox, oy) = (origin.0 * w + origin.2, origin.1 * h + origin.3);
    let m = Transform::translate(ox, oy)
        .then(m)
        .then(Transform::translate(-ox, -oy));
    if m.is_identity() {
        None
    } else {
        Some(m)
    }
}

/// OpenType features implied by font-variant-* properties plus
/// explicit font-feature-settings.
fn effective_font_features(style: &ComputedStyle) -> Vec<(String, u32)> {
    let mut features: Vec<(String, u32)> = Vec::new();
    let mut push = |tag: &str, value: u32| {
        features.retain(|(t, _)| t != tag);
        features.push((tag.to_string(), value));
    };
    for token in style.font_variant_numeric.split_whitespace() {
        match token {
            "lining-nums" => push("lnum", 1),
            "oldstyle-nums" => push("onum", 1),
            "proportional-nums" => push("pnum", 1),
            "tabular-nums" => push("tnum", 1),
            "diagonal-fractions" => push("frac", 1),
            "stacked-fractions" => push("afrc", 1),
            "ordinal" => push("ordn", 1),
            "slashed-zero" => push("zero", 1),
            _ => {}
        }
    }
    for token in style.font_variant_ligatures.split_whitespace() {
        match token {
            "none" => {
                push("liga", 0);
                push("clig", 0);
                push("dlig", 0);
                push("hlig", 0);
            }
            "common-ligatures" => push("liga", 1),
            "no-common-ligatures" => push("liga", 0),
            "discretionary-ligatures" => push("dlig", 1),
            "no-discretionary-ligatures" => push("dlig", 0),
            "historical-ligatures" => push("hlig", 1),
            "no-historical-ligatures" => push("hlig", 0),
            "contextual" => push("calt", 1),
            "no-contextual" => push("calt", 0),
            _ => {}
        }
    }
    match style.font_variant_position.as_str() {
        "sub" => push("subs", 1),
        "super" => push("sups", 1),
        _ => {}
    }
    for token in style.font_variant_east_asian.split_whitespace() {
        match token {
            "jis78" => push("jp78", 1),
            "jis83" => push("jp83", 1),
            "jis90" => push("jp90", 1),
            "jis04" => push("jp04", 1),
            "simplified" => push("smpl", 1),
            "traditional" => push("trad", 1),
            "full-width" => push("fwid", 1),
            "proportional-width" => push("pwid", 1),
            "ruby" => push("ruby", 1),
            _ => {}
        }
    }
    if style.font_kerning == "none" {
        push("kern", 0);
    } else if style.font_kerning == "normal" {
        push("kern", 1);
    }
    for (tag, value) in &style.font_feature_settings {
        push(tag, *value);
    }
    features
}

/// 約物の詰め: full-width punctuation carries half an em of
/// blank on one side. When two punctuation/bracket glyphs are
/// adjacent, the first one's advance halves so the pair does
/// not leave a full blank cell between the ink.
fn tighten_yakumono(glyphs: &mut [Glyph]) {
    fn closing(c: char) -> bool {
        matches!(
            c,
            '、' | '。'
                | '，'
                | '．'
                | '・'
                | '：'
                | '；'
                | '！'
                | '？'
                | '）'
                | '〕'
                | '］'
                | '｝'
                | '〉'
                | '》'
                | '」'
                | '』'
                | '】'
        )
    }
    fn opening(c: char) -> bool {
        matches!(
            c,
            '（' | '〔' | '［' | '｛' | '〈' | '《' | '「' | '『' | '【'
        )
    }
    for i in 0..glyphs.len().saturating_sub(1) {
        let (a, b) = (glyphs[i].ch, glyphs[i + 1].ch);
        if (closing(a) && (closing(b) || opening(b))) || (opening(a) && opening(b)) {
            let half = glyphs[i].font_size * 0.5;
            if glyphs[i].advance > half {
                glyphs[i].advance = half;
            }
        }
    }
}

/// 和文と欧文・数字の境界か（四分空きを入れる対象）。
fn cjk_latin_boundary(a: char, b: char) -> bool {
    fn cjk(c: char) -> bool {
        matches!(c,
            '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}'
            | '\u{f900}'..='\u{faff}' | '々')
    }
    fn latin(c: char) -> bool {
        c.is_ascii_alphanumeric()
    }
    (cjk(a) && latin(b)) || (latin(a) && cjk(b))
}

/// 字体が持つ太さと、可変の字体の `wght` 軸の範囲。
type BookWeight = (u16, Option<(u16, u16)>);

struct Shaper<'a> {
    fs: &'a mut FontSystem,
    /// 再利用する整形バッファ。再帰呼び出し時は一時的に取り出して戻す。
    buffer: Option<Buffer>,
    /// 字体の名前（小文字）が、字体の一覧にあるか。
    installed: HashMap<String, bool>,
    /// システムや利用者の字体の面があるか。無いと、代わりの字体を探しても何も見つからない（本の字体は
    /// その本が名指ししたときしか使わない）ので、字体を決められない字は `own` で組む。
    has_other_fonts: bool,
    /// 組む本の `@font-face` の面（`has_other_fonts` が偽のときの、最後の頼み）。名指しの無い字は、
    /// 最初の面の家族の面から、要求の太さにいちばん近いものを選ぶ。
    own: Vec<FontAlias>,
    /// 本の字体の内部の家族名ごとの、字体が持つ太さと、可変の字体の `wght` 軸の範囲。
    book_weights: HashMap<String, Option<BookWeight>>,
}

impl<'a> Shaper<'a> {
    fn new(fs: &'a mut FontSystem) -> Self {
        let has_other_fonts = fs
            .db()
            .faces()
            .any(|face| !crate::fonts::is_book_face(face));
        Self {
            fs,
            buffer: None,
            installed: HashMap::new(),
            has_other_fonts,
            own: Vec::new(),
            book_weights: HashMap::new(),
        }
    }

    /// 本の字体の面を引く太さ。cosmic-text は、名指しの面を、要求の太さが面の太さと同じか、可変の字体の軸の
    /// 範囲に入るときしか選ばないので、面が持つ太さ（可変なら要求を軸の範囲に収めた太さ）で引く。
    /// どの面を使うか（CSS の照合と、太字を任せるか）は、これより前に決めてある。
    fn book_weight(&mut self, name: &str, requested: u16) -> u16 {
        if !self.book_weights.contains_key(name) {
            let found = self
                .fs
                .db()
                .faces()
                .find(|face| {
                    crate::fonts::is_book_face(face)
                        && face.families.first().is_some_and(|(n, _)| n == name)
                })
                .map(|face| (face.id, face.weight));
            let entry = found.map(|(id, weight)| {
                let wght = u32::from_be_bytes(*b"wght");
                let axis = self.fs.get_font(id, weight).and_then(|font| {
                    font.as_swash()
                        .variations()
                        .find(|axis| axis.tag() == wght)
                        .map(|axis| (axis.min_value(), axis.max_value()))
                });
                let range = axis.map(|(lo, hi)| (lo.ceil() as u16, hi.floor() as u16));
                (weight.0, range)
            });
            self.book_weights.insert(name.to_string(), entry);
        }
        match self.book_weights[name] {
            Some((_, Some((lo, hi)))) if lo <= hi => requested.clamp(lo, hi),
            Some((face_weight, _)) => face_weight,
            None => requested,
        }
    }

    /// 面が、太字を出せないシステムや利用者の字体か。本の字体と、可変で軸が 700 を含む字体は、
    /// 太字を出せる。それ以外は、字体が持つ太さが 600 未満のとき。
    fn face_is_thin(&mut self, id: cosmic_text::fontdb::ID) -> bool {
        let Some(face) = self.fs.db().face(id) else {
            return false;
        };
        if crate::fonts::is_book_face(face) || face.weight.0 >= 600 {
            return false;
        }
        let weight = face.weight;
        let wght = u32::from_be_bytes(*b"wght");
        let covers_bold = self.fs.get_font(id, weight).is_some_and(|font| {
            font.as_swash()
                .variations()
                .find(|axis| axis.tag() == wght)
                .is_some_and(|axis| axis.min_value() <= 700.0 && 700.0 <= axis.max_value())
        });
        !covers_bold
    }

    /// 組む本の字体のうち、最初のものの内部の家族名を渡す。
    fn with_own_fonts(mut self, aliases: &[FontAlias]) -> Self {
        self.own = aliases.to_vec();
        self
    }

    /// 字体を決められない字を組む、本の字体の面。
    fn own_face(&self, style: &RunStyle) -> Option<FamilyChoice> {
        let first = self.own.first()?;
        let alias = resolve_font_alias_entry(&self.own, &first.family, style.weight, style.italic)
            .unwrap_or(first);
        Some(FamilyChoice::Book {
            name: alias.actual.clone(),
            weights: (alias.weight, alias.weight_max),
        })
    }

    /// 字体の名前の字体が、字体の一覧にあるか。
    fn is_installed(&mut self, name: &str) -> bool {
        let key = name.to_ascii_lowercase();
        if let Some(&known) = self.installed.get(&key) {
            return known;
        }
        let found = self.fs.db().faces().any(|face| {
            face.families
                .iter()
                .any(|(family, _)| family.eq_ignore_ascii_case(name))
        });
        self.installed.insert(key, found);
        found
    }

    /// `font-family` の先頭から見て、使える最初の字体か総称。先頭の字体が無いときは、
    /// 後ろの字体のうち、ある字体か総称（`monospace` など）を使う。どれも無ければ先頭のまま
    /// にして、あとは cosmic-text の代替に任せる。
    ///
    /// システムや利用者の字体が 1 つも無いときは、代わりの字体が見つからないので、本の最初の字体に向ける
    /// （総称の `serif` などと、見つからない名前も）。総称の `monospace` を引く道は、データベースの
    /// 等幅の面を見るので、本の等幅の字体は選ばれうる（`monospaced` の面は印の家族名があっても入る）。
    fn usable_family(&mut self, style: &RunStyle) -> FamilyChoice {
        let chosen = self.usable_family_of(style).clone();
        if self.has_other_fonts || self.own.is_empty() {
            return chosen;
        }
        let found = match &chosen {
            FamilyChoice::Name(name) => self.is_installed(name),
            FamilyChoice::Book { .. } => true,
            _ => false,
        };
        match (self.own_face(style), found) {
            (Some(own), false) => own,
            _ => chosen,
        }
    }

    fn usable_family_of<'s>(&mut self, style: &'s RunStyle) -> &'s FamilyChoice {
        let FamilyChoice::Name(first) = &style.family else {
            return &style.family;
        };
        if self.is_installed(first) {
            return &style.family;
        }
        for candidate in &style.family_rest {
            match candidate {
                FamilyChoice::Name(name) if !self.is_installed(name) => continue,
                other => return other,
            }
        }
        &style.family
    }
}

impl Shaper<'_> {
    fn shape(
        &mut self,
        text: &str,
        size: f32,
        vertical: bool,
        style: &RunStyle,
        base_offset: usize,
    ) -> Vec<Glyph> {
        // unicode-range: runs outside the primary face's range
        // shape with the fallback family.
        if !style.unicode_ranges.is_empty()
            && text.chars().any(|c| {
                !style
                    .unicode_ranges
                    .iter()
                    .any(|(lo, hi)| (*lo..=*hi).contains(&(c as u32)))
            })
        {
            let covered = |c: char| {
                style
                    .unicode_ranges
                    .iter()
                    .any(|(lo, hi)| (*lo..=*hi).contains(&(c as u32)))
            };
            let mut out = Vec::new();
            let mut run = String::new();
            let mut run_covered = None::<bool>;
            let mut run_offset = base_offset;
            for (offset, c) in (base_offset..).zip(text.chars()) {
                let cov = covered(c);
                if run_covered.is_some_and(|rc| rc != cov) && !run.is_empty() {
                    let mut sub = style.clone();
                    if run_covered == Some(false) {
                        sub.family = style.fallback_family.clone();
                    }
                    sub.unicode_ranges = Vec::new();
                    out.extend(self.shape(&run, size, vertical, &sub, run_offset));
                    run.clear();
                    run_offset = offset;
                }
                run_covered = Some(cov);
                run.push(c);
            }
            if !run.is_empty() {
                let mut sub = style.clone();
                if run_covered == Some(false) {
                    sub.family = style.fallback_family.clone();
                }
                sub.unicode_ranges = Vec::new();
                out.extend(self.shape(&run, size, vertical, &sub, run_offset));
            }
            return out;
        }
        // U+001C〜U+001E・U+0085・U+2028・U+2029 は、cosmic-text が段落の区切りとして扱い、
        // 区切りをはさんで左右の向きが混ざると表明に当たって落ちる。
        // 1 文字を 1 文字（空白）に置き換えるので、文字の位置は変わらない。
        const SEPARATORS: [char; 6] = [
            '\u{1c}', '\u{1d}', '\u{1e}', '\u{85}', '\u{2028}', '\u{2029}',
        ];
        let separators_replaced;
        let text = if text.contains(SEPARATORS) {
            separators_replaced = text.replace(SEPARATORS, " ");
            separators_replaced.as_str()
        } else {
            text
        };
        let mut buffer = match self.buffer.take() {
            Some(mut buf) => {
                buf.set_metrics(Metrics::new(size, size));
                buf
            }
            None => {
                // `Buffer::new` shapes an empty text with the default font, which
                // does not exist when only books' fonts are registered.
                let mut buf = Buffer::new_empty(Metrics::new(size, size));
                buf.set_size(None, None);
                buf
            }
        };
        // 本の字体の面を引く太さと、システムや利用者の字体に任せる場合。
        let chosen = self.usable_family(style);
        let mut weight = style.weight;
        // 本の字体に太字が無くてシステムや利用者の字体に任せた面と、その面の太さ。
        let mut left_to_system: Option<(FamilyChoice, u16)> = None;
        let family_name = match &chosen {
            FamilyChoice::Name(name) => Some(name.clone()),
            FamilyChoice::Book { name, weights } => {
                let matched = style
                    .weight
                    .clamp(weights.0.min(weights.1), weights.0.max(weights.1));
                if self.has_other_fonts && style.weight >= 600 && matched < 600 {
                    // 本の字体に太字が無いので、字体の無い名前にして、システムや利用者の字体の
                    // 太字に任せる。
                    left_to_system = Some((chosen.clone(), matched));
                    // 代わりの字体の探し方は、太さちょうどの面しか選ばないので、要求が 600〜900 の
                    // どれでも 700 で引き、太字の字体が太さによって別の家族にならないようにする。
                    weight = 700;
                    Some(String::new())
                } else {
                    weight = self.book_weight(name, style.weight);
                    Some(name.clone())
                }
            }
            _ => None,
        };
        let family = match (&family_name, &chosen) {
            (Some(name), _) => Family::Name(name),
            (None, FamilyChoice::Serif) => Family::Serif,
            (None, FamilyChoice::SansSerif) => Family::SansSerif,
            _ => Family::Monospace,
        };
        let mut attrs = Attrs::new()
            .family(family)
            .weight(Weight(weight))
            .style(if style.italic {
                Style::Italic
            } else {
                Style::Normal
            });
        {
            let mut features = FontFeatures::new();
            if vertical {
                features.enable(cosmic_text::FeatureTag::new(b"vert"));
            }
            for (tag, value) in &style.font_features {
                if tag.len() == 4 {
                    let mut bytes = [0u8; 4];
                    bytes.copy_from_slice(tag.as_bytes());
                    if *value == 0 {
                        features.disable(cosmic_text::FeatureTag::new(&bytes));
                    } else {
                        features.enable(cosmic_text::FeatureTag::new(&bytes));
                    }
                }
            }
            attrs = attrs.font_features(features);
        }
        if (style.font_stretch - 100.0).abs() > 0.5 {
            use cosmic_text::fontdb::Stretch;
            let stretch = match style.font_stretch {
                x if x < 62.5 => Stretch::UltraCondensed,
                x if x < 75.0 => Stretch::ExtraCondensed,
                x if x < 87.5 => Stretch::Condensed,
                x if x < 100.0 => Stretch::SemiCondensed,
                x if x < 112.5 => Stretch::Normal,
                x if x < 125.0 => Stretch::SemiExpanded,
                x if x < 150.0 => Stretch::Expanded,
                x if x < 200.0 => Stretch::ExtraExpanded,
                _ => Stretch::UltraExpanded,
            };
            attrs = attrs.stretch(stretch);
        }
        buffer.set_text(text, &attrs, Shaping::Advanced, None);
        let _ = &attrs;
        buffer.shape_until_scroll(self.fs, false);
        // Byte offset -> char index map, built once: counting
        // chars per glyph made shaping quadratic in run length.
        // ASCII のみの区間はバイト位置と文字位置が一致するため表を作らない。
        let is_ascii = text.is_ascii();
        let char_map: Vec<(usize, usize)> = if is_ascii {
            Vec::new()
        } else {
            text.char_indices()
                .enumerate()
                .map(|(ci, (byte, _))| (byte, ci))
                .collect()
        };
        let char_at = |byte: usize| -> usize {
            if is_ascii {
                byte
            } else {
                match char_map.binary_search_by_key(&byte, |&(b, _)| b) {
                    Ok(i) => char_map[i].1,
                    Err(i) => i,
                }
            }
        };
        let effects = DisplayEffects {
            shadow: style.text_shadow.clone(),
            transform: resolve_transform(&style.transform_fns, style.transform_origin, size, size),
            clip: style.clip.clone(),
            filter: style.filter.clone(),
            mask: style.mask.clone(),
            ..DisplayEffects::default()
        }
        .into_arc();
        // 区間の字形は、まれな装飾を 1 つの `GlyphDeco` で共有する（全部が既定なら作らない）。
        let deco = GlyphDeco {
            link: style.link.clone(),
            emphasis: None,
            emphasis_under: false,
            underline: style.underline,
            overline: style.overline,
            line_through: style.line_through,
            background: style.background,
            decoration_style: style.decoration_style.as_deref().map(Arc::from),
            decoration_color: style.decoration_color,
            decoration_thickness: style.decoration_thickness,
            baseline_shift: style.baseline_shift,
        };
        let deco: Option<Arc<GlyphDeco>> = (!deco.is_default()).then(|| Arc::new(deco));
        // Glyph ranges are byte offsets within their own buffer line (the
        // text is cut at every newline), not within `text`. Rebase them
        // before indexing `text`, and snap to character boundaries so a
        // range from the shaper can never split a character.
        let mut line_starts = Vec::with_capacity(buffer.lines.len());
        let mut line_start = 0usize;
        for line in &buffer.lines {
            line_starts.push(line_start);
            line_start += line.text().len() + line.ending().as_str().len();
        }
        let mut glyphs = Vec::with_capacity(if is_ascii { text.len() } else { char_map.len() });
        for run in buffer.layout_runs() {
            let line_base = line_starts.get(run.line_i).copied().unwrap_or(0);
            for g in run.glyphs {
                let start = text.floor_char_boundary((line_base + g.start).min(text.len()));
                let end = text
                    .ceil_char_boundary((line_base + g.end).min(text.len()))
                    .max(start);
                let ch = text[start..end].chars().next().unwrap_or('\u{fffd}');
                glyphs.push(Glyph {
                    char_offset: u32::try_from(base_offset + char_at(start)).unwrap_or(u32::MAX),
                    char_len: u16::try_from((char_at(end) - char_at(start)).max(1))
                        .unwrap_or(u16::MAX),
                    font_id: g.font_id,
                    glyph_id: g.glyph_id,
                    font_size: g.font_size,
                    weight: g.font_weight,
                    flags: g.cache_key_flags,
                    advance: if g.w > 0.0 { g.w } else { size },
                    color: style.color,
                    deco: deco.clone(),
                    ch,
                    annotation: style.annotation,
                    effects: effects.clone(),
                    z_index: style.z_index,
                });
            }
        }
        self.buffer = Some(buffer);
        // 太字をシステムや利用者の字体に任せたとき、任せた先に太字が無い（選ばれた面の太さが 600 未満）か、
        // その字体に無い字は、本の字体にあればその字で組む（本の字体は、代わりの字体の探し方からは
        // 使えないので、ここで本の字体を引き直す）。
        if let Some((book, matched)) = left_to_system {
            let mut book_style = style.clone();
            book_style.family = book;
            book_style.weight = matched;
            book_style.unicode_ranges = Vec::new();
            // 一続きの組み直しは、圏点も付けるので、`emphasis` は元のまま。字ごとの引き直しは字だけ。
            let mut again_style = book_style.clone();
            book_style.emphasis = false;
            let mut thin_faces: HashMap<cosmic_text::fontdb::ID, bool> = HashMap::new();
            let mut is_thin = |this: &mut Self, g: &Glyph| -> bool {
                if g.ch.is_whitespace() || g.glyph_id == 0 {
                    return false;
                }
                *thin_faces
                    .entry(g.font_id)
                    .or_insert_with(|| this.face_is_thin(g.font_id))
            };
            let thin_flags: Vec<bool> = glyphs.iter().map(|g| is_thin(self, g)).collect();
            let visible = glyphs.iter().filter(|g| !g.ch.is_whitespace()).count();
            if visible > 0 && thin_flags.iter().filter(|t| **t).count() == visible {
                // どの字も、太字の無い面で組まれた。本の字体で組み直して、字がすべて有ればそれを使う。
                again_style.emphasis = style.emphasis;
                let again = self.shape(text, size, vertical, &again_style, base_offset);
                if again
                    .iter()
                    .all(|g| g.glyph_id != 0 || g.ch.is_whitespace())
                {
                    return again;
                }
            }
            // まとまり（基底の字と結合文字、合字など、同じ文字の位置から始まる字形）ごとに、本の字体で
            // 引き直す。2 つ目以降の字形は、まとまりの組み直しの結果で置き換え、基底の字では置き換えない。
            let mut i = 0;
            while i < glyphs.len() {
                let offset = glyphs[i].char_offset;
                let mut j = i + 1;
                while j < glyphs.len() && glyphs[j].char_offset == offset {
                    j += 1;
                }
                let needs = !glyphs[i].ch.is_whitespace()
                    && (i..j).any(|k| glyphs[k].glyph_id == 0 || thin_flags[k]);
                if needs {
                    let len = glyphs[i..j].iter().map(|g| g.char_len).max().unwrap_or(1);
                    let first = (offset as usize).saturating_sub(base_offset);
                    let cluster: String = text.chars().skip(first).take(len as usize).collect();
                    let found = self.shape(&cluster, size, vertical, &book_style, 0);
                    if found.len() == j - i {
                        for (g, found) in glyphs[i..j].iter_mut().zip(&found) {
                            if found.glyph_id != 0 {
                                g.font_id = found.font_id;
                                g.glyph_id = found.glyph_id;
                                g.flags = found.flags;
                                g.weight = found.weight;
                                g.advance = found.advance;
                            }
                        }
                    }
                }
                i = j;
            }
        }
        // Missing glyphs (.notdef) would render as blank gaps;
        // substitute U+FFFD so the reader sees something is there.
        // Fallback itself is cosmic-text/fontdb's job: symbols and
        // monochrome emoji come from system fallback fonts, colour
        // emoji fonts render as silhouettes through the mask path.
        if text != "\u{fffd}"
            && glyphs
                .iter()
                .any(|g| g.glyph_id == 0 && !g.ch.is_whitespace())
        {
            let mut mark_style = style.clone();
            mark_style.emphasis = false;
            if let Some(replacement) = self
                .shape("\u{fffd}", size, vertical, &mark_style, 0)
                .into_iter()
                .next()
                .filter(|g| g.glyph_id != 0)
            {
                for g in &mut glyphs {
                    if g.glyph_id == 0 && !g.ch.is_whitespace() {
                        g.font_id = replacement.font_id;
                        g.glyph_id = replacement.glyph_id;
                        if g.advance <= 0.0 {
                            g.advance = replacement.advance;
                        }
                    }
                }
            }
        }
        // Soft hyphens are break opportunities, not glyphs: the
        // horizontal path splits on them before shaping and
        // inserts Item::Hyphen markers; anywhere else (vertical
        // runs, ruby) they must not occupy a cell or draw.
        glyphs.retain(|g| g.ch != '\u{00ad}');
        if style.spacing_trim {
            tighten_yakumono(&mut glyphs);
        }
        if style.letter_spacing != 0.0 {
            for g in &mut glyphs {
                g.advance = (g.advance + style.letter_spacing).max(1.0);
            }
        }
        if style.word_spacing != 0.0 {
            for g in &mut glyphs {
                if g.ch == ' ' {
                    g.advance = (g.advance + style.word_spacing).max(1.0);
                }
            }
        }
        if style.emphasis {
            let mut mark_style = style.clone();
            mark_style.emphasis = false;
            mark_style.link = None;
            mark_style.underline = false;
            mark_style.overline = false;
            mark_style.line_through = false;
            mark_style.background = None;
            let mark_text = style.emphasis_mark.as_deref().unwrap_or("・");
            if let Some(mut mark) = self
                .shape(mark_text, size * 0.5, vertical, &mark_style, 0)
                .into_iter()
                .next()
            {
                mark.annotation = true;
                if let Some(color) = style.emphasis_color {
                    mark.color = color;
                }
                // 圏点は空白以外の字形にだけ付ける。印を足した装飾を 1 つだけ作り、
                // 空白以外の字形で共有する（空白の字形は元の装飾のまま）。
                let with_mark = Arc::new(GlyphDeco {
                    emphasis: Some(Box::new(mark)),
                    emphasis_under: style.emphasis_under,
                    ..deco.as_deref().cloned().unwrap_or_default()
                });
                for g in &mut glyphs {
                    if !g.ch.is_whitespace() {
                        g.deco = Some(with_mark.clone());
                    }
                }
            }
        }
        glyphs
    }

    /// Shape a 縦中横 run, shrinking the font if it exceeds the cell.
    fn shape_tcy(&mut self, text: &str, size: f32, style: &RunStyle, base_offset: usize) -> Item {
        let mut glyphs = self.shape(text, size, false, style, base_offset);
        let total: f32 = glyphs.iter().map(|g| g.advance).sum();
        if total > size && total > 0.0 {
            glyphs = self.shape(text, size * size / total, false, style, base_offset);
        }
        Item::Tcy { glyphs, cell: size }
    }
}

// ---------- MathML typesetting ----------
//
// A small box model: every MathML node becomes a box with width,
// ascent and descent relative to its baseline. Fractions stack
// numerator over denominator with a rule, roots get a radical
// sign and overline, scripts shrink and shift. This is not a
// full TeX engine (stretchy fences are scaled glyphs, not
// OpenType MATH variants),
// but it reads as mathematics instead of flattened text. Plain
// text / offsets still come from the flattened approximation.

#[derive(Debug)]
enum MathNode {
    Text(String),
    /// Stretchy operator (`<mo stretchy="true">` or a fence
    /// character): assembled from top/extension/middle/bottom
    /// pieces to the row height.
    Stretchy(String),
    Row(Vec<MathNode>),
    Frac(Box<MathNode>, Box<MathNode>),
    Sqrt(Box<MathNode>),
    Root(Box<MathNode>, Box<MathNode>),
    Sup(Box<MathNode>, Box<MathNode>),
    Sub(Box<MathNode>, Box<MathNode>),
    SubSup(Box<MathNode>, Box<MathNode>, Box<MathNode>),
    /// Centered under/over scripts (munder/mover/munderover):
    /// large operators (sum, product, integral) and accents.
    UnderOver {
        base: Box<MathNode>,
        under: Option<Box<MathNode>>,
        over: Option<Box<MathNode>>,
    },
    /// mtable: rows of cells, grid-aligned.
    Table {
        rows: Vec<Vec<MathNode>>,
        /// Per-column alignment from `columnalign` (left/center/right).
        column_align: Vec<String>,
        /// Per-cell alignment overrides from `mtd columnalign`.
        cell_align: Vec<Vec<Option<String>>>,
    },
    Space,
}

struct MathElem {
    tag: String,
    children: Vec<MathElem>,
    text: String,
    attrs: Vec<(String, String)>,
}

impl MathElem {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// Parse attributes out of a raw MathML tag body.
fn math_attrs(tag: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = tag;
    // Skip the element name.
    if let Some(pos) = rest.find(char::is_whitespace) {
        rest = &rest[pos..];
    } else {
        return out;
    }
    while let Some(eq) = rest.find('=') {
        let name = rest[..eq]
            .split_whitespace()
            .last()
            .unwrap_or("")
            .to_ascii_lowercase();
        let after = rest[eq + 1..].trim_start();
        let mut chars = after.chars();
        let Some(quote) = chars.next() else { break };
        if quote != '"' && quote != '\'' {
            break;
        }
        let Some(end) = after[1..].find(quote) else {
            break;
        };
        let value = &after[1..1 + end];
        if !name.is_empty() && out.len() < 32 {
            out.push((name, crate::html::decode_entities(value)));
        }
        rest = &after[1 + end + 1..];
    }
    out
}

/// Parse MathML markup into a shallow element tree. Bounded:
/// node count and depth are capped, malformed markup degrades
/// to whatever was parsed.
fn parse_math_elems(markup: &str) -> Option<MathElem> {
    const MAX_NODES: usize = 2000;
    const MAX_DEPTH: usize = 32;
    let mut nodes = 0usize;
    let mut stack: Vec<MathElem> = vec![MathElem {
        tag: "math".to_string(),
        children: Vec::new(),
        text: String::new(),
        attrs: Vec::new(),
    }];
    let mut rest = markup;
    while let Some(lt) = rest.find('<') {
        let (text, tail) = rest.split_at(lt);
        if let Some(top) = stack.last_mut() {
            top.text.push_str(&crate::html::decode_entities(text));
        }
        let Some(gt) = tail.find('>') else { break };
        let tag = &tail[1..gt];
        rest = &tail[gt + 1..];
        let closing = tag.starts_with('/');
        let self_closing = tag.ends_with('/');
        let name = crate::html::tag_local_name(tag);
        if name.is_empty() || name == "math" && !closing {
            continue;
        }
        if closing {
            if stack.len() > 1 {
                if let Some(pos) = stack.iter().rposition(|e| e.tag == name) {
                    while stack.len() > pos {
                        let done = stack.pop().unwrap();
                        if let Some(parent) = stack.last_mut() {
                            parent.children.push(done);
                        }
                    }
                }
            }
            continue;
        }
        nodes += 1;
        if nodes > MAX_NODES {
            break;
        }
        let elem = MathElem {
            tag: name,
            children: Vec::new(),
            text: String::new(),
            attrs: math_attrs(tag),
        };
        if self_closing || stack.len() >= MAX_DEPTH {
            if let Some(parent) = stack.last_mut() {
                parent.children.push(elem);
            }
        } else {
            stack.push(elem);
        }
    }
    while stack.len() > 1 {
        let done = stack.pop().unwrap();
        if let Some(parent) = stack.last_mut() {
            parent.children.push(done);
        }
    }
    stack.pop()
}

fn math_node(elem: &MathElem) -> MathNode {
    let kids: Vec<MathNode> = elem.children.iter().map(math_node).collect();
    let take2 = |kids: Vec<MathNode>| -> (MathNode, MathNode) {
        let mut it = kids.into_iter();
        (
            it.next().unwrap_or(MathNode::Space),
            it.next().unwrap_or(MathNode::Space),
        )
    };
    match elem.tag.as_str() {
        "mi" | "mn" | "mo" | "mtext" | "ms" | "mchar" => {
            let text = if elem.text.trim().is_empty() && !kids.is_empty() {
                return MathNode::Row(kids);
            } else {
                elem.text.trim().to_string()
            };
            let stretchy = elem.tag == "mo"
                && elem.attr("stretchy").is_none_or(|v| v != "false")
                && text.chars().count() == 1
                && "()[]{}|‖⟨⟩⌈⌉⌊⌋".contains(text.chars().next().unwrap_or(' '));
            if stretchy {
                MathNode::Stretchy(text)
            } else {
                MathNode::Text(text)
            }
        }
        "mfrac" => {
            let (a, b) = take2(kids);
            MathNode::Frac(Box::new(a), Box::new(b))
        }
        "msqrt" => MathNode::Sqrt(Box::new(MathNode::Row(kids))),
        "mroot" => {
            let (a, b) = take2(kids);
            MathNode::Root(Box::new(a), Box::new(b))
        }
        "msup" => {
            let (a, b) = take2(kids);
            MathNode::Sup(Box::new(a), Box::new(b))
        }
        "msub" => {
            let (a, b) = take2(kids);
            MathNode::Sub(Box::new(a), Box::new(b))
        }
        "msubsup" => {
            let mut it = kids.into_iter();
            MathNode::SubSup(
                Box::new(it.next().unwrap_or(MathNode::Space)),
                Box::new(it.next().unwrap_or(MathNode::Space)),
                Box::new(it.next().unwrap_or(MathNode::Space)),
            )
        }
        "mover" => {
            let (a, b) = take2(kids);
            MathNode::UnderOver {
                base: Box::new(a),
                under: None,
                over: Some(Box::new(b)),
            }
        }
        "munder" => {
            let (a, b) = take2(kids);
            MathNode::UnderOver {
                base: Box::new(a),
                under: Some(Box::new(b)),
                over: None,
            }
        }
        "munderover" => {
            let mut it = kids.into_iter();
            MathNode::UnderOver {
                base: Box::new(it.next().unwrap_or(MathNode::Space)),
                under: Some(Box::new(it.next().unwrap_or(MathNode::Space))),
                over: Some(Box::new(it.next().unwrap_or(MathNode::Space))),
            }
        }
        "mtable" => {
            // Rows are mtr/mlabeledtr children (already mapped to
            // Row nodes of cells); cap the grid so a hostile
            // table cannot explode layout work.
            let rows: Vec<Vec<MathNode>> = elem
                .children
                .iter()
                .filter(|row| row.tag == "mtr" || row.tag == "mlabeledtr")
                .take(64)
                .map(|row| {
                    row.children
                        .iter()
                        .filter(|cell| cell.tag == "mtd")
                        .take(64)
                        .map(math_node)
                        .collect()
                })
                .collect();
            if rows.is_empty() {
                MathNode::Row(kids)
            } else {
                let column_align: Vec<String> = elem
                    .attr("columnalign")
                    .map(|v| {
                        v.split_whitespace()
                            .take(64)
                            .map(|a| a.to_ascii_lowercase())
                            .collect()
                    })
                    .unwrap_or_default();
                let cell_align: Vec<Vec<Option<String>>> = elem
                    .children
                    .iter()
                    .filter(|row| row.tag == "mtr" || row.tag == "mlabeledtr")
                    .take(64)
                    .map(|row| {
                        row.children
                            .iter()
                            .filter(|cell| cell.tag == "mtd")
                            .take(64)
                            .map(|cell| {
                                cell.attr("columnalign")
                                    .map(|a| a.trim().to_ascii_lowercase())
                            })
                            .collect()
                    })
                    .collect();
                MathNode::Table {
                    rows,
                    column_align,
                    cell_align,
                }
            }
        }
        "mspace" => MathNode::Space,
        "mfenced" => {
            let open = elem.attr("open").unwrap_or("(").to_string();
            let close = elem.attr("close").unwrap_or(")").to_string();
            let separators: Vec<char> = elem
                .attr("separators")
                .unwrap_or(",")
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            let mut row = vec![MathNode::Stretchy(open)];
            for (i, kid) in kids.into_iter().enumerate() {
                if i > 0 && !separators.is_empty() {
                    let sep = separators[(i - 1).min(separators.len() - 1)];
                    row.push(MathNode::Text(sep.to_string()));
                }
                row.push(kid);
            }
            row.push(MathNode::Stretchy(close));
            MathNode::Row(row)
        }
        "semantics" => kids.into_iter().next().unwrap_or(MathNode::Space),
        "annotation" | "annotation-xml" => MathNode::Space,
        // mrow, mstyle, merror, mtable/mtr/mtd (flattened),
        // and anything unknown: sequence of children, or its
        // own text when it has no element children.
        _ => {
            if kids.is_empty() {
                let text = elem.text.trim().to_string();
                if text.is_empty() {
                    MathNode::Space
                } else {
                    MathNode::Text(text)
                }
            } else {
                MathNode::Row(kids)
            }
        }
    }
}

/// A laid-out math box: glyphs and rules positioned relative to
/// the box's left edge and baseline (y down, so glyph tops are
/// negative).
struct MathBox {
    glyphs: Vec<(Glyph, f32, f32)>,
    rects: Vec<(f32, f32, f32, f32)>,
    width: f32,
    ascent: f32,
    descent: f32,
}

impl MathBox {
    fn empty() -> Self {
        MathBox {
            glyphs: Vec::new(),
            rects: Vec::new(),
            width: 0.0,
            ascent: 0.0,
            descent: 0.0,
        }
    }
    fn shift(&mut self, dx: f32, dy: f32) {
        for (_, x, y) in &mut self.glyphs {
            *x += dx;
            *y += dy;
        }
        for (x, y, _, _) in &mut self.rects {
            *x += dx;
            *y += dy;
        }
    }
    fn absorb(&mut self, mut other: MathBox, dx: f32, dy: f32) {
        other.shift(dx, dy);
        self.glyphs.extend(other.glyphs);
        self.rects.extend(other.rects);
    }
    fn scale(&mut self, factor: f32) {
        for (g, x, y) in &mut self.glyphs {
            *x *= factor;
            *y *= factor;
            g.font_size *= factor;
            g.advance *= factor;
        }
        for (x, y, w, h) in &mut self.rects {
            *x *= factor;
            *y *= factor;
            *w *= factor;
            *h *= factor;
        }
        self.width *= factor;
        self.ascent *= factor;
        self.descent *= factor;
    }
}

fn layout_math(
    node: &MathNode,
    size: f32,
    shaper: &mut Shaper,
    style: &RunStyle,
    offset: &mut usize,
) -> MathBox {
    match node {
        MathNode::Space => MathBox {
            width: size * 0.25,
            ascent: size * 0.8,
            descent: size * 0.2,
            ..MathBox::empty()
        },
        MathNode::Text(text) | MathNode::Stretchy(text) => {
            if text.is_empty() {
                return MathBox::empty();
            }
            let glyphs = shaper.shape(text, size, false, style, *offset);
            *offset += text.chars().count();
            let width: f32 = glyphs.iter().map(|g| g.advance).sum();
            let mut bx = MathBox {
                width,
                ascent: size * 0.8,
                descent: size * 0.2,
                ..MathBox::empty()
            };
            let mut x = 0.0;
            for g in glyphs {
                let advance = g.advance;
                bx.glyphs.push((g, x, -size * 0.8));
                x += advance;
            }
            bx
        }
        MathNode::Row(children) => {
            let mut bx = MathBox::empty();
            for child in children {
                let child_box = layout_math(child, size, shaper, style, offset);
                bx.ascent = bx.ascent.max(child_box.ascent);
                bx.descent = bx.descent.max(child_box.descent);
                let dx = bx.width;
                bx.width += child_box.width;
                bx.absorb(child_box, dx, 0.0);
            }
            if bx.ascent == 0.0 && bx.descent == 0.0 {
                bx.ascent = size * 0.8;
                bx.descent = size * 0.2;
            }
            // Stretchy fences: brackets around a tall row
            // (matrix, fraction) are assembled from
            // top/extension/middle/bottom pieces (⎛⎜⎝ etc.)
            // stacked to the row height — the OpenType MATH
            // glyph-assembly approach, without needing a MATH
            // table in the font. Fences without pieces fall
            // back to a scaled glyph.
            let height = bx.ascent + bx.descent;
            if height > size * 1.25 {
                fn pieces(ch: char) -> Option<(char, char, Option<char>, char)> {
                    // (top, extension, middle, bottom)
                    Some(match ch {
                        '(' => ('\u{239b}', '\u{239c}', None, '\u{239d}'),
                        ')' => ('\u{239e}', '\u{239f}', None, '\u{23a0}'),
                        '[' => ('\u{23a1}', '\u{23a2}', None, '\u{23a3}'),
                        ']' => ('\u{23a4}', '\u{23a5}', None, '\u{23a6}'),
                        '{' => ('\u{23a7}', '\u{23aa}', Some('\u{23a8}'), '\u{23a9}'),
                        '}' => ('\u{23ab}', '\u{23aa}', Some('\u{23ac}'), '\u{23ad}'),
                        '|' => ('\u{2502}', '\u{2502}', None, '\u{2502}'),
                        _ => return None,
                    })
                }
                let mut assembled: Vec<(Glyph, f32, f32)> = Vec::new();
                for (g, x, y) in bx.glyphs.drain(..) {
                    let is_fence = matches!(g.ch, '(' | ')' | '[' | ']' | '{' | '}' | '|')
                        && (g.font_size - size).abs() < 0.01;
                    if !is_fence {
                        assembled.push((g, x, y));
                        continue;
                    }
                    match pieces(g.ch) {
                        Some((top, ext, mid, bottom)) => {
                            let count = ((height / (size * 0.85)).ceil() as usize).clamp(2, 24);
                            let step = height / count as f32;
                            for i in 0..count {
                                let ch = if i == 0 {
                                    top
                                } else if i == count - 1 {
                                    bottom
                                } else if i == count / 2 {
                                    mid.unwrap_or(ext)
                                } else {
                                    ext
                                };
                                let mut piece_style = style.clone();
                                piece_style.emphasis = false;
                                if let Some(mut pg) = shaper
                                    .shape(&ch.to_string(), size, false, &piece_style, 0)
                                    .into_iter()
                                    .next()
                                    .filter(|pg| pg.glyph_id != 0)
                                {
                                    pg.annotation = true;
                                    pg.char_offset = g.char_offset;
                                    pg.char_len = 0;
                                    assembled.push((pg, x, -bx.ascent + step * i as f32));
                                } else {
                                    // Font lacks the piece: scaled
                                    // original glyph, once.
                                    if i == 0 {
                                        let mut scaled = g.clone();
                                        let factor = (height / size).min(3.5);
                                        scaled.font_size *= factor;
                                        scaled.advance *= factor;
                                        assembled.push((
                                            scaled,
                                            x,
                                            -bx.ascent + (height - size * factor * 0.8) / 2.0,
                                        ));
                                    }
                                    break;
                                }
                            }
                        }
                        None => assembled.push((g, x, y)),
                    }
                }
                bx.glyphs = assembled;
            }
            bx
        }
        MathNode::Frac(num, den) => {
            let small = size * 0.72;
            let num_box = layout_math(num, small, shaper, style, offset);
            let den_box = layout_math(den, small, shaper, style, offset);
            let pad = size * 0.18;
            let width = num_box.width.max(den_box.width) + pad * 2.0;
            let rule_y = -size * 0.28;
            let gap = size * 0.12;
            let rule_h = (size * 0.045).max(1.0);
            let num_baseline = rule_y - gap - num_box.descent;
            let den_baseline = rule_y + rule_h + gap + den_box.ascent;
            let mut bx = MathBox {
                width,
                ascent: -(num_baseline - num_box.ascent),
                descent: den_baseline + den_box.descent,
                ..MathBox::empty()
            };
            let num_dx = (width - num_box.width) / 2.0;
            bx.absorb(num_box, num_dx, num_baseline);
            bx.rects.push((0.0, rule_y, width, rule_h));
            let den_dx = (width - den_box.width) / 2.0;
            bx.absorb(den_box, den_dx, den_baseline);
            bx
        }
        MathNode::Sqrt(inner) | MathNode::Root(inner, _) => {
            let index = match node {
                MathNode::Root(_, index) => {
                    Some(layout_math(index, size * 0.55, shaper, style, offset))
                }
                _ => None,
            };
            let inner_box = layout_math(inner, size, shaper, style, offset);
            let radical = shaper.shape("√", size, false, style, *offset);
            let rad_w = radical.first().map(|g| g.advance).unwrap_or(size * 0.6);
            let index_w = index.as_ref().map(|b| b.width * 0.7).unwrap_or(0.0);
            let gap = size * 0.1;
            let rule_h = (size * 0.045).max(1.0);
            let mut bx = MathBox {
                width: index_w + rad_w + inner_box.width + gap,
                ascent: inner_box.ascent + gap + rule_h,
                descent: inner_box.descent,
                ..MathBox::empty()
            };
            if let Some(index_box) = index {
                let dy = -inner_box.ascent * 0.55;
                bx.absorb(index_box, 0.0, dy);
            }
            for g in radical {
                bx.glyphs.push((g, index_w, -inner_box.ascent));
            }
            let inner_dx = index_w + rad_w;
            bx.rects.push((
                inner_dx,
                -(inner_box.ascent + gap),
                inner_box.width + gap,
                rule_h,
            ));
            bx.absorb(inner_box, inner_dx, 0.0);
            bx
        }
        MathNode::Sup(base, sup) => {
            let base_box = layout_math(base, size, shaper, style, offset);
            let sup_box = layout_math(sup, size * 0.7, shaper, style, offset);
            let raise = size * 0.45;
            let mut bx = MathBox {
                width: base_box.width + sup_box.width,
                ascent: base_box.ascent.max(raise + sup_box.ascent),
                descent: base_box.descent,
                ..MathBox::empty()
            };
            let dx = base_box.width;
            bx.absorb(base_box, 0.0, 0.0);
            bx.absorb(sup_box, dx, -raise);
            bx
        }
        MathNode::Sub(base, sub) => {
            let base_box = layout_math(base, size, shaper, style, offset);
            let sub_box = layout_math(sub, size * 0.7, shaper, style, offset);
            let lower = size * 0.25;
            let mut bx = MathBox {
                width: base_box.width + sub_box.width,
                ascent: base_box.ascent,
                descent: base_box.descent.max(lower + sub_box.descent),
                ..MathBox::empty()
            };
            let dx = base_box.width;
            bx.absorb(base_box, 0.0, 0.0);
            bx.absorb(sub_box, dx, lower);
            bx
        }
        MathNode::SubSup(base, sub, sup) => {
            let base_box = layout_math(base, size, shaper, style, offset);
            let sub_box = layout_math(sub, size * 0.7, shaper, style, offset);
            let sup_box = layout_math(sup, size * 0.7, shaper, style, offset);
            let raise = size * 0.45;
            let lower = size * 0.25;
            let script_w = sub_box.width.max(sup_box.width);
            let mut bx = MathBox {
                width: base_box.width + script_w,
                ascent: base_box.ascent.max(raise + sup_box.ascent),
                descent: base_box.descent.max(lower + sub_box.descent),
                ..MathBox::empty()
            };
            let dx = base_box.width;
            bx.absorb(base_box, 0.0, 0.0);
            bx.absorb(sup_box, dx, -raise);
            bx.absorb(sub_box, dx, lower);
            bx
        }
        MathNode::UnderOver { base, under, over } => {
            // Large operators get a bigger base glyph; scripts
            // centre over/under it instead of sitting at the
            // upper/lower right like msup/msub.
            let base_text = match base.as_ref() {
                MathNode::Text(t) => t.trim().to_string(),
                _ => String::new(),
            };
            let large_op = base_text.chars().count() == 1
                && base_text
                    .chars()
                    .next()
                    .is_some_and(|c| "∑∏∫∮∬∭⋃⋂⨁⨂".contains(c));
            let base_size = if large_op { size * 1.35 } else { size };
            let base_box = layout_math(base, base_size, shaper, style, offset);
            let under_box = under
                .as_ref()
                .map(|n| layout_math(n, size * 0.7, shaper, style, offset));
            let over_box = over
                .as_ref()
                .map(|n| layout_math(n, size * 0.7, shaper, style, offset));
            let width = base_box
                .width
                .max(under_box.as_ref().map(|b| b.width).unwrap_or(0.0))
                .max(over_box.as_ref().map(|b| b.width).unwrap_or(0.0));
            let gap = size * 0.08;
            let over_h = over_box
                .as_ref()
                .map(|b| b.ascent + b.descent + gap)
                .unwrap_or(0.0);
            let under_h = under_box
                .as_ref()
                .map(|b| b.ascent + b.descent + gap)
                .unwrap_or(0.0);
            let mut bx = MathBox {
                width,
                ascent: base_box.ascent + over_h,
                descent: base_box.descent + under_h,
                ..MathBox::empty()
            };
            if let Some(over_box) = over_box {
                let dx = (width - over_box.width) / 2.0;
                let dy = -(base_box.ascent + gap + over_box.descent);
                bx.absorb(over_box, dx, dy);
            }
            let base_dx = (width - base_box.width) / 2.0;
            bx.absorb(base_box, base_dx, 0.0);
            if let Some(under_box) = under_box {
                let dx = (width - under_box.width) / 2.0;
                // Base descent is not in scope after absorb; use
                // the box descent minus the under script height.
                let dy = bx.descent - under_h + gap + under_box.ascent;
                bx.absorb(under_box, dx, dy);
            }
            bx
        }
        MathNode::Table {
            rows,
            column_align,
            cell_align,
        } => {
            let cell_size = size * 0.85;
            let mut grid: Vec<Vec<MathBox>> = rows
                .iter()
                .map(|row| {
                    row.iter()
                        .map(|cell| layout_math(cell, cell_size, shaper, style, offset))
                        .collect()
                })
                .collect();
            let cols = grid.iter().map(|r| r.len()).max().unwrap_or(0);
            let col_w: Vec<f32> = (0..cols)
                .map(|c| {
                    grid.iter()
                        .filter_map(|r| r.get(c))
                        .map(|b| b.width)
                        .fold(0.0f32, f32::max)
                })
                .collect();
            let row_h: Vec<f32> = grid
                .iter()
                .map(|r| {
                    r.iter()
                        .map(|b| b.ascent + b.descent)
                        .fold(cell_size, f32::max)
                })
                .collect();
            let col_gap = size * 0.45;
            let row_gap = size * 0.18;
            let width: f32 = col_w.iter().sum::<f32>() + col_gap * cols.saturating_sub(1) as f32;
            let height: f32 =
                row_h.iter().sum::<f32>() + row_gap * grid.len().saturating_sub(1) as f32;
            // Baseline through the vertical centre, like a
            // bracketed matrix in running text.
            let ascent = height / 2.0 + size * 0.3;
            let mut bx = MathBox {
                width,
                ascent,
                descent: height - ascent + size * 0.6,
                ..MathBox::empty()
            };
            let mut y_top = -ascent;
            for (r, row) in grid.iter_mut().enumerate() {
                let mut x = 0.0;
                for (c, cell) in row.iter_mut().enumerate() {
                    let cell = std::mem::replace(cell, MathBox::empty());
                    let align = cell_align
                        .get(r)
                        .and_then(|row| row.get(c))
                        .and_then(|a| a.as_deref())
                        .or_else(|| column_align.get(c).map(|a| a.as_str()))
                        .unwrap_or("center");
                    let dx = x + match align {
                        "left" => 0.0,
                        "right" => (col_w[c] - cell.width).max(0.0),
                        _ => (col_w[c] - cell.width) / 2.0,
                    };
                    let dy = y_top + (row_h[r] - (cell.ascent + cell.descent)) / 2.0 + cell.ascent;
                    bx.absorb(cell, dx, dy);
                    x += col_w[c] + col_gap;
                }
                y_top += row_h[r] + row_gap;
            }
            bx
        }
    }
}

/// Typeset a `<math>` element into an item. Falls back to the
/// flattened text when the markup yields no glyphs.
fn math_item(
    markup: &str,
    size: f32,
    vertical: bool,
    max_width: f32,
    shaper: &mut Shaper,
    style: &RunStyle,
    base_offset: usize,
) -> Option<Item> {
    let root = parse_math_elems(markup)?;
    let node = math_node(&root);
    let mut offset = base_offset;
    let mut bx = layout_math(&node, size, shaper, style, &mut offset);
    if bx.glyphs.is_empty() || bx.width <= 0.0 {
        return None;
    }
    // A formula too wide for a vertical column is set sideways
    // (rotated), like a long Latin run, instead of shrinking to
    // illegibility. Otherwise keep it inside the page by
    // shrinking uniformly.
    let sideways = vertical && bx.width > size * 1.7;
    if !sideways && bx.width > max_width && max_width > 0.0 {
        bx.scale(max_width / bx.width);
    }
    let height = bx.ascent + bx.descent;
    let (advance, cross) = if sideways {
        (bx.width, height)
    } else if vertical {
        (height, bx.width)
    } else {
        (bx.width, height)
    };
    Some(Item::Math {
        glyphs: bx.glyphs,
        rects: bx.rects,
        width: bx.width,
        ascent: bx.ascent,
        height,
        advance,
        cross,
        sideways,
        color: style.color,
    })
}

/// Push an item, inserting a quarter-em space at a
/// Japanese/Latin boundary （和欧間隔の四分空き）. 縦中横 and
/// sideways digit runs in vertical text stay tight against
/// the surrounding kanji （第12章）.
fn push_spaced(items: &mut Vec<Item>, item: Item, size: f32, vertical: bool, autospace: bool) {
    let prev = items
        .iter()
        .rev()
        .find(|i| !matches!(i, Item::Indent(_) | Item::Space(_) | Item::Hyphen { .. }));
    let spaced = autospace
        && match (prev, item.first_char()) {
            (Some(prev), Some(next)) => {
                !matches!(prev, Item::Tcy { .. })
                    && !(vertical
                        && matches!(&item, Item::Sideways(g) if g.first().is_some_and(|g| g.ch.is_ascii_digit())))
                    && prev
                        .last_char()
                        .is_some_and(|a| cjk_latin_boundary(a, next))
            }
            _ => false,
        };
    if spaced {
        items.push(Item::Space(size * 0.25));
    }
    items.push(item);
}

/// Split vertical text into items, combining 1-2 digit runs as 縦中横.
fn push_vertical_text(
    shaper: &mut Shaper,
    text: &str,
    size: f32,
    style: &RunStyle,
    base_offset: usize,
    items: &mut Vec<Item>,
) {
    let mut run = String::new();
    let mut run_offset = base_offset;
    let mut consumed = 0usize;
    let mut chars = text.chars().peekable();
    let flush =
        |shaper: &mut Shaper, run: &mut String, run_offset: usize, items: &mut Vec<Item>| {
            if !run.is_empty() {
                for g in shaper.shape(run, size, true, style, run_offset) {
                    match g.ch {
                        // Keep blanks as space: ASCII space is narrow,
                        // full-width space is one cell.
                        ' ' => items.push(Item::Space(size * 0.3)),
                        '\u{3000}' => items.push(Item::Space(size)),
                        _ => push_spaced(items, Item::Glyph(g), size, true, style.autospace),
                    }
                }
                run.clear();
            }
        };
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() {
            let digit_offset = base_offset + consumed;
            let mut digits = String::new();
            digits.push(c);
            consumed += 1;
            while let Some(&n) = chars.peek() {
                if n.is_ascii_digit() {
                    digits.push(chars.next().unwrap());
                    consumed += 1;
                } else {
                    break;
                }
            }
            flush(shaper, &mut run, run_offset, items);
            if digits.len() <= 2 {
                items.push(shaper.shape_tcy(&digits, size, style, digit_offset));
            } else {
                items.push(Item::Sideways(shaper.shape(
                    &digits,
                    size,
                    false,
                    style,
                    digit_offset,
                )));
            }
            run_offset = base_offset + consumed;
        } else {
            if run.is_empty() {
                run_offset = base_offset + consumed;
            }
            run.push(c);
            consumed += 1;
        }
    }
    flush(shaper, &mut run, run_offset, items);
}

/// 本文以外のインラインの後に引き継ぐ、空白の処理の状態。
/// 本文（`Inline::Text`）は、処理した結果で呼び手が更新する。
fn ws_carry_update(carry: &mut whitespace::Carry, inline: &Inline) {
    *carry = match inline {
        Inline::Text { .. } => return,
        Inline::Break { .. } => whitespace::Carry::LINE_START,
        Inline::Ruby { base, .. } => whitespace::Carry {
            at_space: false,
            prev: base.chars().last(),
        },
        _ => whitespace::Carry {
            at_space: false,
            prev: None,
        },
    };
}

/// 本文の後ろに続くものを、改行の前後の字を調べる手がかりにする。
fn next_text_char(rest: &[Inline]) -> whitespace::Next {
    for inline in rest {
        match inline {
            Inline::Text { text, .. } => {
                if let Some(c) = text.chars().next() {
                    return whitespace::Next::Char(c);
                }
            }
            Inline::Ruby { base, .. } => {
                if let Some(c) = base.chars().next() {
                    return whitespace::Next::Char(c);
                }
            }
            Inline::Break { .. } => return whitespace::Next::LineEnd,
            _ => return whitespace::Next::Other,
        }
    }
    whitespace::Next::LineEnd
}

/// 横書きの本文を項目に分ける。ASCII・ラテン・ギリシャ・キリルの字の並び（`is_word_letter`）と、
/// その字に隣り合う欧文の引用符・改行できない空白（`is_word_joiner`）は、切れない 1 つの語の項目にまとめ、
/// 行は空白のところで切れて、語の途中（`Mä|dchen`・`прив|ет`・`don|’t`）では切れない。
/// 整形は先に run 全体で行い、カーニングと合字を保つ。語にまとめるのは、そのあとの字の種類による。
fn push_horizontal_text(
    shaper: &mut Shaper,
    text: &str,
    size: f32,
    style: &RunStyle,
    base_offset: usize,
    items: &mut Vec<Item>,
) {
    // Soft hyphens (U+00AD) are author-supplied break points:
    // shape each side separately and join with a hyphen marker
    // that only draws when the line actually breaks there.
    // `hyphens: none` suppresses even these.
    let mut offset = base_offset;
    let mut first = true;
    for part in text.split('\u{00ad}') {
        if !first && style.hyphens {
            if let Some(mut hyphen) = shaper.shape("-", size, false, style, 0).into_iter().next() {
                hyphen.annotation = true;
                hyphen.char_len = 0;
                hyphen.char_offset = u32::try_from(offset).unwrap_or(u32::MAX);
                items.push(Item::Hyphen {
                    glyph: hyphen,
                    active: false,
                });
            }
        }
        first = false;
        let glyphs = shaper.shape(part, size, false, style, offset);
        offset += part.chars().count() + 1; // +1 for the soft hyphen
        let mut word: Vec<Glyph> = Vec::new();
        // 語に字が 1 つでもあるか。引用符や空白だけの並びは語にせず、1 字ずつの項目にして禁則の表で扱う。
        let mut has_letter = false;
        for g in glyphs {
            if style.break_all {
                push_spaced(items, Item::Glyph(g), size, false, style.autospace);
            } else if is_word_letter(g.ch) {
                has_letter = true;
                word.push(g);
            } else if is_word_joiner(g.ch) {
                word.push(g);
            } else {
                flush_word(shaper, &mut word, &mut has_letter, size, style, items);
                push_spaced(items, Item::Glyph(g), size, false, style.autospace);
            }
        }
        flush_word(shaper, &mut word, &mut has_letter, size, style, items);
    }
}

/// 語の途中で改行しない字か。ASCII の記号と数字（今までどおり）、ラテン・ギリシャ・キリルの字、
/// それらに付く結合文字。和文や、ほかの文字体系（アラビア文字・ヘブライ文字・タイ文字など。
/// 向きや分かち書きの決まりが違う）の字は含めない。
fn is_word_letter(c: char) -> bool {
    if c.is_ascii_graphic() {
        return true;
    }
    if c.is_ascii() {
        return false;
    }
    let u = u32::from(c);
    // 結合文字（Combining Diacritical Marks とその拡張・補助）。
    if matches!(u, 0x0300..=0x036f | 0x1dc0..=0x1dff | 0x20d0..=0x20ff | 0xfe20..=0xfe2f) {
        return true;
    }
    c.is_alphanumeric()
        && matches!(u,
            // ラテン: Latin-1 補助の字、拡張 A・B、IPA、修飾文字、拡張追加、拡張 C・D・E、合字
            0x00aa | 0x00b5 | 0x00ba | 0x00c0..=0x02ff
            | 0x1e00..=0x1eff | 0x2c60..=0x2c7f | 0xa720..=0xa7ff | 0xab30..=0xab6f
            | 0xfb00..=0xfb06
            // ギリシャ（拡張を含む）
            | 0x0370..=0x03ff | 0x1f00..=0x1fff
            // キリル（補助・拡張を含む）
            | 0x0400..=0x052f | 0x1c80..=0x1c8f | 0x2de0..=0x2dff | 0xa640..=0xa69f)
}

/// 語の字には数えないが、隣り合う語の字から切り離さない字。欧文の引用符（U+2018〜U+201F、`«` `»`
/// `‹` `›`）と、改行できない空白（U+00A0・U+2007・U+202F・U+2060）。Unicode の行分割の決まりでは、
/// どちらも前後のどちらの字とも切り離さず、切れるのは通常の空白のところだけである。
/// 語の字に隣り合うときは、その語に含める（`don’t`、`“again,”`、`„Hallo“`、`«\u{a0}bonjour\u{a0}»`）。
fn is_word_joiner(c: char) -> bool {
    matches!(
        c,
        '\u{2018}'
            ..='\u{201f}'
                | '\u{ab}'
                | '\u{bb}'
                | '\u{2039}'
                | '\u{203a}'
                | '\u{a0}'
                | '\u{2007}'
                | '\u{202f}'
                | '\u{2060}'
    )
}

/// たまった語を項目にする。字が 1 つもない（引用符や空白だけの）並びは、字ごとの項目にする。
fn flush_word(
    shaper: &mut Shaper,
    word: &mut Vec<Glyph>,
    has_letter: &mut bool,
    size: f32,
    style: &RunStyle,
    items: &mut Vec<Item>,
) {
    let glyphs = std::mem::take(word);
    if std::mem::take(has_letter) {
        push_word(shaper, glyphs, size, style, items);
    } else {
        for g in glyphs {
            push_spaced(items, Item::Glyph(g), size, false, style.autospace);
        }
    }
}

/// Push one Latin word, pre-split at conservative hyphenation
/// points (see [`hyphen_points`]) joined by zero-width
/// [`Item::Hyphen`] markers. The line breaker only breaks there
/// when the alternative is a badly underfull line or overflow.
fn push_word(
    shaper: &mut Shaper,
    word: Vec<Glyph>,
    size: f32,
    style: &RunStyle,
    items: &mut Vec<Item>,
) {
    let chars: Vec<char> = word.iter().map(|g| g.ch).collect();
    // 語の両端の引用符と空白は、ハイフンの位置の数え方に入れない（`“consecutive”` は `consecutive` と同じ位置で切る）。
    let lead = chars.iter().take_while(|&&c| is_word_joiner(c)).count();
    let trail = chars[lead..]
        .iter()
        .rev()
        .take_while(|&&c| is_word_joiner(c))
        .count();
    let core = &chars[lead..chars.len() - trail];
    let (limit_word, limit_before, limit_after) = style.hyphenate_limit_chars;
    let points = if style.hyphens && core.len() >= limit_word {
        hyphen_points(core)
            .into_iter()
            .filter(|&pt| pt >= limit_before && core.len() - pt >= limit_after)
            .map(|pt| pt + lead)
            .collect()
    } else {
        Vec::new()
    };
    if points.is_empty() || word.iter().any(|g| g.char_len != 1) {
        push_spaced(items, Item::Sideways(word), size, false, style.autospace);
        return;
    }
    let hyphen_text = style.hyphenate_character.as_deref().unwrap_or("-");
    let mut hyphen = shaper
        .shape(hyphen_text, size, false, style, 0)
        .into_iter()
        .next();
    if let Some(h) = &mut hyphen {
        h.annotation = true;
        h.char_len = 0;
    }
    let Some(hyphen) = hyphen else {
        push_spaced(items, Item::Sideways(word), size, false, style.autospace);
        return;
    };
    let mut start = 0usize;
    for point in points {
        push_spaced(
            items,
            Item::Sideways(word[start..point].to_vec()),
            size,
            false,
            style.autospace,
        );
        let mut glyph = hyphen.clone();
        glyph.char_offset = word[point].char_offset;
        items.push(Item::Hyphen {
            glyph,
            active: false,
        });
        start = point;
    }
    push_spaced(
        items,
        Item::Sideways(word[start..].to_vec()),
        size,
        false,
        style.autospace,
    );
}

/// Conservative hyphenation points for a Latin word, as char
/// indices to break before. No dictionary: only breaks that are
/// almost always right in English — between doubled consonants
/// (let-ter), between consonant clusters flanked by vowels
/// (con-serv-ative, har-bours), and before common suffixes
/// (hyphen-ation). At least three letters stay on each side and
/// points are at least three letters apart. Words under eight
/// letters, or containing anything but ASCII letters, never split.
fn hyphen_points(word: &[char]) -> Vec<usize> {
    if word.len() < 8 || !word.iter().all(|c| c.is_ascii_alphabetic()) {
        return Vec::new();
    }
    let lower: Vec<char> = word.iter().map(|c| c.to_ascii_lowercase()).collect();
    let vowel = |c: char| matches!(c, 'a' | 'e' | 'i' | 'o' | 'u');
    let consonant = |c: char| c.is_ascii_alphabetic() && !vowel(c) && c != 'y';
    // Digraphs that must not be split apart.
    let digraph = |a: char, b: char| {
        matches!(
            (a, b),
            ('c', 'h')
                | ('s', 'h')
                | ('t', 'h')
                | ('p', 'h')
                | ('c', 'k')
                | ('n', 'g')
                | ('q', 'u')
        )
    };
    const SUFFIXES: &[&str] = &[
        "tion", "sion", "ness", "ment", "able", "ible", "ingly", "edly", "ing", "est",
    ];
    let mut points = Vec::new();
    for i in 3..=lower.len() - 3 {
        let (prev, next) = (lower[i - 1], lower[i]);
        let doubled = prev == next && consonant(prev);
        let cluster = consonant(prev)
            && consonant(next)
            && !digraph(prev, next)
            && vowel(lower[i - 2])
            && vowel(lower[i + 1]);
        let suffix = i >= 4
            && SUFFIXES.iter().any(|suf| {
                // 残りを `String` に集めずに、先頭の文字だけを比べる（長い語で二次時間になった）。
                lower.len() - i >= suf.len()
                    && lower[i..i + suf.len()].iter().copied().eq(suf.chars())
            });
        if (doubled || cluster || suffix)
            && points
                .last()
                .map(|&last: &usize| i - last >= 3)
                .unwrap_or(true)
        {
            points.push(i);
        }
    }
    points
}

/// Decoded-image caps. EPUBs are untrusted input: a small
/// compressed file must not expand into a gigapixel bitmap
/// (decompression bomb). 8192px sides and a 128 MiB allocation
/// ceiling are far above any page illustration.
const MAX_IMAGE_DIMENSION: u32 = 8192;
const MAX_IMAGE_ALLOC: u64 = 128 * 1024 * 1024;
/// 1 回の組版（1 章分）で復号する画像の画素データ（RGBA）の合計の上限。
/// 1 枚ごとの上限（128 MiB）だけでは、小さい PNG を多数並べた章で合計が数 GB になる。
/// 超える画像は、復号せずに捨てる（その画像だけが出ず、章と本は組める）。
/// RGBA は 1 画素 4 バイトなので、512 MiB は 1600×1200 画素の画像で約 70 枚分。
pub(crate) const MAX_DECODED_IMAGE_BYTES: usize = 512 * 1024 * 1024;
/// 本 1 冊を 1 回の `layout` で組むときの、復号した画素データの合計の上限。章ごとの上限だけでは、
/// 章の数だけ上限まで使えるので、章をまたぐ合計にも上限を置く（超えた後の章の画像は描かない）。
pub(crate) const MAX_DECODED_IMAGE_BYTES_PER_LAYOUT: usize = 1024 * 1024 * 1024;

thread_local! {
    /// 今のスレッドで、今の章が復号できる残りのバイト数。`None` は上限なし（1 枚ごとの上限だけ）。
    static DECODE_BUDGET: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    /// 1 回の `layout`（複数のスレッドで章を組むときも）で共有する、復号できる残りのバイト数。
    static SHARED_DECODE_BUDGET: std::cell::RefCell<Option<Arc<std::sync::atomic::AtomicUsize>>> =
        const { std::cell::RefCell::new(None) };
    /// 今のスレッドで、復号した合計の上限のために画像を断ったか（`DecodeBudgetGuard` を置いた後）。
    /// 画像が壊れていて復号できなかったときは立てない。
    static DECODE_REFUSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
thread_local! {
    /// テストで、章ごとと 1 回の組版ごとの上限を小さくする。
    pub(crate) static TEST_DECODE_LIMITS: std::cell::Cell<Option<(usize, usize)>> =
        const { std::cell::Cell::new(None) };
}

fn decode_limits() -> (usize, usize) {
    #[cfg(test)]
    if let Some(limits) = TEST_DECODE_LIMITS.with(|c| c.get()) {
        return limits;
    }
    (MAX_DECODED_IMAGE_BYTES, MAX_DECODED_IMAGE_BYTES_PER_LAYOUT)
}

/// 復号した画像の合計を数える間、スレッドごとの残りを持つ。入れ子で使うと、
/// 内側は外側の残りをそのまま使う。
pub(crate) struct DecodeBudgetGuard(bool);

impl DecodeBudgetGuard {
    /// 章ごとの上限（1 章の組版の間だけ効く）。
    pub(crate) fn per_chapter() -> Self {
        let limit = decode_limits().0;
        let installed = DECODE_BUDGET.with(|b| {
            if b.get().is_none() {
                b.set(Some(limit));
                true
            } else {
                false
            }
        });
        if installed {
            DECODE_REFUSED.with(|r| r.set(false));
        }
        DecodeBudgetGuard(installed)
    }
}

/// 今の `DecodeBudgetGuard` を置いてから、復号した合計の上限のために画像を断ったか。
/// 断った画像は描かれないので、呼び出し側が黙って空にせず、上限に当たったと知らせるために使う。
pub(crate) fn decode_budget_refused() -> bool {
    DECODE_REFUSED.with(|r| r.get())
}

impl Drop for DecodeBudgetGuard {
    fn drop(&mut self) {
        if self.0 {
            DECODE_BUDGET.with(|b| b.set(None));
        }
    }
}

/// 1 回の `layout` で共有する残りを、この間だけスレッドに結ぶ。
pub(crate) struct SharedDecodeGuard(bool);

/// 共有する残り（1 回の `layout` ごとに 1 つ作り、組む各スレッドに渡す）。
pub(crate) fn new_shared_decode_budget() -> Arc<std::sync::atomic::AtomicUsize> {
    Arc::new(std::sync::atomic::AtomicUsize::new(decode_limits().1))
}

impl SharedDecodeGuard {
    pub(crate) fn install(budget: Arc<std::sync::atomic::AtomicUsize>) -> Self {
        let installed = SHARED_DECODE_BUDGET.with(|s| {
            let mut s = s.borrow_mut();
            if s.is_none() {
                *s = Some(budget);
                true
            } else {
                false
            }
        });
        SharedDecodeGuard(installed)
    }
}

impl Drop for SharedDecodeGuard {
    fn drop(&mut self) {
        if self.0 {
            SHARED_DECODE_BUDGET.with(|s| *s.borrow_mut() = None);
        }
    }
}

/// `bytes` の画素データを持てるか（数えない）。
fn decoded_bytes_fit(bytes: usize) -> bool {
    let fits = DECODE_BUDGET.with(|b| b.get().is_none_or(|remaining| bytes <= remaining))
        && SHARED_DECODE_BUDGET.with(|s| {
            s.borrow()
                .as_ref()
                .is_none_or(|a| bytes <= a.load(std::sync::atomic::Ordering::Relaxed))
        });
    if !fits {
        DECODE_REFUSED.with(|r| r.set(true));
    }
    fits
}

/// 復号した画像の `bytes` を残りから引く。足りなければ引かずに `false`。
fn charge_decoded_bytes(bytes: usize) -> bool {
    if !decoded_bytes_fit(bytes) {
        return false;
    }
    let shared_ok = SHARED_DECODE_BUDGET.with(|s| match s.borrow().as_ref() {
        None => true,
        Some(a) => {
            use std::sync::atomic::Ordering::Relaxed;
            // 比べて入れ替える（`fetch_update` は新しい版で名前が変わるので使わない）。
            let mut current = a.load(Relaxed);
            loop {
                let Some(next) = current.checked_sub(bytes) else {
                    break false;
                };
                match a.compare_exchange_weak(current, next, Relaxed, Relaxed) {
                    Ok(_) => break true,
                    Err(seen) => current = seen,
                }
            }
        }
    });
    if !shared_ok {
        DECODE_REFUSED.with(|r| r.set(true));
        return false;
    }
    DECODE_BUDGET.with(|b| {
        if let Some(remaining) = b.get() {
            b.set(Some(remaining - bytes));
        }
    });
    true
}

/// The font database SVG `<text>` resolves its fonts from. Without the `svg`
/// feature no SVG is drawn, so this is an empty type that is never built.
#[cfg(feature = "svg")]
pub(crate) type SvgFontDb = resvg::usvg::fontdb::Database;
#[cfg(not(feature = "svg"))]
pub(crate) struct SvgFontDb;

/// Without the `svg` feature an SVG is not an image: the caller drops it, as it drops
/// any image it cannot decode.
#[cfg(not(feature = "svg"))]
fn decode_svg(
    _bytes: &[u8],
    _svg_fonts: Option<&Arc<SvgFontDb>>,
    _book_images: Option<&SvgBookImages<'_>>,
) -> Option<Arc<DecodedImage>> {
    None
}

#[cfg(not(feature = "svg"))]
fn build_svg_font_db(
    _fs: &FontSystem,
    _own: &[FontAlias],
    _wanted: &std::collections::HashSet<String>,
    _bold: bool,
    _italic: bool,
) -> Arc<SvgFontDb> {
    Arc::new(SvgFontDb)
}

/// SVG documents above this size, or with more elements than
/// this, are not rendered (parser CPU/memory guard).
const MAX_SVG_BYTES: usize = 8 * 1024 * 1024;
const MAX_SVG_ELEMENTS: usize = 100_000;
/// `clip-path`・`mask` が別の `clip-path`・`mask` を指す鎖の深さの上限。
/// 1 段ごとに、描く画像と同じ大きさのマスクが 1 枚（約 10 MB）要る。
const MAX_SVG_REFERENCE_DEPTH: usize = 8;
/// フィルターの費用（フィルターの項目の重み × 掛ける領域の画素数）の合計の上限。
/// 重みは、`feTurbulence` が octave の数、`feConvolveMatrix` が核の大きさ、
/// `feMorphology` が半径、そのほかは 1。ぼかしや影のような普通のフィルターは
/// 全面（1600×1600）でも、項目 1 つで 4×10⁶ ほど。上限は、最適化したビルドで 1 秒ほどかかる費用。
const MAX_SVG_FILTER_COST: f64 = 4.0e8;
/// 要素の外に書かれた文字（`<text>` の中身）の、空白を除いた字数の上限。
const MAX_SVG_TEXT_CHARS: usize = 20_000;

/// 1 つの `<svg>` が引けるラスタ画像（`<image>`）の数の上限。超えた分は描かず、
/// 文書の順で先頭の分だけを描く。
const MAX_SVG_BOOK_IMAGES: usize = 16;
/// 1 つの `<svg>` が引く画像の、符号化されたままの大きさの合計の上限（usvg に渡すため写す）。
const MAX_SVG_ENCODED_BYTES: usize = 64 * 1024 * 1024;

/// 章の本文に書かれた `<svg>` の `<image>` が引く、本の中の画像。
pub(crate) struct SvgBookImages<'a> {
    /// 本の中の画像（アーカイブの中の名前から、符号化されたままの中身）。引くのはこの表だけで、
    /// ファイルのパスとしては開かない。
    pub(crate) images: &'a HashMap<String, Arc<[u8]>>,
    /// `<svg>` を含む章の、アーカイブの中の名前（相対の参照の基準）。
    pub(crate) chapter_href: &'a str,
}

/// Cached SVG font database: (db, families covered, bold covered,
/// italic covered). Rebuilt only when a document asks for more.
type SvgFontCache = Option<(
    Arc<SvgFontDb>,
    std::collections::HashSet<String>,
    bool,
    bool,
)>;

/// Shared image decoding for reflow layout and fixed-layout
/// display lists (`fixed_layout::fixed_layout_spread_page`): one
/// path, so both inherit the same format support (raster, SVG/
/// SVGZ) and the same security caps above. AVIF と HEIF は画素を
/// 復号せず `None` を返す（縦横だけは `image::image_dimensions` が
/// 読む）。失敗のときは `None` で、呼び出し側は画像だけを捨て、
/// ページも本も捨てない。
pub(crate) fn decode_image(
    bytes: &[u8],
    svg_fonts: Option<&Arc<SvgFontDb>>,
) -> Option<ImageHandle> {
    decode_pixels(bytes, svg_fonts)
        .map(|pixels| ImageHandle::from_decoded(ImageId::of_bytes(bytes), pixels))
}

/// 章の本文に書かれた `<svg>` を画像にする。`decode_image` と同じだが、`<svg>` の中の
/// `<image>` は、`book_images` に載っている本の中のラスタ画像だけを引ける。
pub(crate) fn decode_inline_svg(
    markup: &[u8],
    svg_fonts: Option<&Arc<SvgFontDb>>,
    book_images: &SvgBookImages<'_>,
) -> Option<ImageHandle> {
    let decoded = decode_svg(markup, svg_fonts, Some(book_images))?;
    // 復号した合計の上限（`DecodeBudgetGuard` の間だけ効く）。
    charge_decoded_bytes(decoded.rgba.len()).then_some(())?;
    Some(ImageHandle::from_decoded(
        ImageId::of_bytes(markup),
        decoded,
    ))
}

/// The pixels of [`decode_image`], before they get an id.
pub(crate) fn decode_pixels(
    bytes: &[u8],
    svg_fonts: Option<&Arc<SvgFontDb>>,
) -> Option<Arc<DecodedImage>> {
    let decoded = decode_image_unmetered(bytes, svg_fonts)?;
    // 復号した合計の上限（`DecodeBudgetGuard` の間だけ効く）。
    charge_decoded_bytes(decoded.rgba.len()).then_some(decoded)
}

fn decode_image_unmetered(
    bytes: &[u8],
    svg_fonts: Option<&Arc<SvgFontDb>>,
) -> Option<Arc<DecodedImage>> {
    if let Some(svg) = decode_svg(bytes, svg_fonts, None) {
        return Some(svg);
    }
    // 残りに収まらない大きさの画像は、画素を作る前に（寸法だけ読んで）断る。
    if let Ok((w, h)) = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
    {
        if !decoded_bytes_fit((w as usize).saturating_mul(h as usize).saturating_mul(4)) {
            return None;
        }
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_IMAGE_ALLOC);
    reader.limits(limits);
    let img = reader.decode().ok()?.to_rgba8();
    let (width, height) = img.dimensions();
    Some(Arc::new(DecodedImage {
        width,
        height,
        rgba: premultiply(img.into_raw()),
    }))
}

/// Premultiply alpha: display-list consumers (tiny-skia) expect it.
fn premultiply(mut rgba: Vec<u8>) -> Vec<u8> {
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        px[0] = (px[0] as u32 * a / 255) as u8;
        px[1] = (px[1] as u32 * a / 255) as u8;
        px[2] = (px[2] as u32 * a / 255) as u8;
    }
    rgba
}

/// Rasterise an SVG image with resvg (tiny-skia based). Returns
/// None for non-SVG input. Rendered at intrinsic size, capped at
/// 1600px on the long side; pixmap data is premultiplied RGBA.
/// `<text>` elements resolve fonts from `svg_fonts` (the engine's
/// font database, system + embedded faces) when provided.
#[cfg(feature = "svg")]
fn decode_svg(
    bytes: &[u8],
    svg_fonts: Option<&Arc<SvgFontDb>>,
    book_images: Option<&SvgBookImages<'_>>,
) -> Option<Arc<DecodedImage>> {
    // SVGZ is gzip-compressed SVG; expand bounded, then treat
    // as SVG. The cap is on the expanded size, so a zip bomb
    // cannot grow past the plain-SVG limit.
    if bytes.starts_with(&[0x1f, 0x8b]) {
        use std::io::Read;
        let mut expanded = Vec::new();
        flate2::read::GzDecoder::new(bytes)
            .take(MAX_SVG_BYTES as u64 + 1)
            .read_to_end(&mut expanded)
            .ok()?;
        if expanded.len() > MAX_SVG_BYTES {
            return None;
        }
        return decode_svg(&expanded, svg_fonts, book_images);
    }
    if bytes.len() > MAX_SVG_BYTES {
        return None;
    }
    let head = &bytes[..bytes.len().min(1024)];
    let head = String::from_utf8_lossy(head);
    if !head.contains("<svg") {
        return None;
    }
    if bytes.iter().filter(|&&b| b == b'<').count() > MAX_SVG_ELEMENTS {
        return None;
    }
    if svg_text_chars(bytes) > MAX_SVG_TEXT_CHARS {
        return None;
    }
    // ラスタ画像を引く解析を先に試す。引いた画像の復号の費用（下の `svg_raster_bytes`）が
    // 上限を超えるとき、または残りに収まらないときは、画像を引かずに解析し直す
    // （SVG の図形は描くが、ラスタ画像は描かない）。
    let (mut tree, resolved) = parse_svg(bytes, svg_fonts, book_images, true)?;
    if resolved > 0 {
        let fits = svg_raster_bytes(&tree)
            .filter(|&bytes| bytes <= MAX_IMAGE_ALLOC)
            .is_some_and(|bytes| charge_decoded_bytes(bytes as usize));
        if !fits {
            tree = parse_svg(bytes, svg_fonts, book_images, false)?.0;
        }
    }
    let size = tree.size();
    let scale = (1600.0 / size.width().max(size.height())).min(1.0);
    if !svg_render_cost_within_limits(&tree, scale) {
        return None;
    }
    let w = (size.width() * scale).ceil().max(1.0) as u32;
    let h = (size.height() * scale).ceil().max(1.0) as u32;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Some(Arc::new(DecodedImage {
        width: w,
        height: h,
        rgba: pixmap.take(),
    }))
}

/// SVG を usvg の木にする。2 つ目の値は、`<image>` が引いて受け取れた画像の数。
///
/// SECURITY: usvg's default image-href resolver treats hrefs as
/// local file paths and reads them from disk, so a crafted EPUB
/// could display arbitrary local image files. Ours never opens a
/// path. With `raster` false every `<image>` resolves to nothing.
/// With `raster` true, a `data:` URI and (only when `book_images` is
/// given, i.e. the SVG is written in a chapter) a string href that
/// names an image of the book resolve to a JPEG/PNG/GIF/WebP, checked
/// by `SvgRasterUse::accept`; an `<image>` that holds an SVG, a path,
/// `file:` or a network URL resolves to nothing, so sub-documents
/// cannot recurse. Scripts, event handlers and foreignObject are
/// never executed/rendered by usvg in the first place.
#[cfg(feature = "svg")]
fn parse_svg(
    bytes: &[u8],
    svg_fonts: Option<&Arc<SvgFontDb>>,
    book_images: Option<&SvgBookImages<'_>>,
    raster: bool,
) -> Option<(resvg::usvg::Tree, usize)> {
    let used = SvgRasterUse::default();
    let image_href = resvg::usvg::ImageHrefResolver {
        resolve_data: Box::new(|_mime, data, _, _| {
            if !raster || data.len() > MAX_SVG_BYTES {
                return None;
            }
            used.accept(&data)
        }),
        resolve_string: Box::new(|href, _, _| {
            if !raster {
                return None;
            }
            let source = book_images?;
            let name = crate::book::resolve_inside_book(source.chapter_href, href)?;
            used.accept(source.images.get(&name)?)
        }),
    };
    let empty_db = Arc::new(resvg::usvg::fontdb::Database::new());
    let db = svg_fonts.cloned().unwrap_or(empty_db);
    let font_resolver = resvg::usvg::FontdbResolver::new(move || db);
    let resolvers = resvg::usvg::Resolvers {
        image_href,
        font: &font_resolver,
    };
    let options = resvg::usvg::Options {
        max_depth: 256,
        ..Default::default()
    };
    let tree = resvg::usvg::Tree::from_data(bytes, &options, &resolvers).ok()?;
    Some((tree, used.resolved()))
}

/// 1 つの SVG が引いたラスタ画像の数と、写した符号化済みのバイト数。
#[derive(Default)]
#[cfg(feature = "svg")]
struct SvgRasterUse {
    count: std::sync::atomic::AtomicUsize,
    encoded: std::sync::atomic::AtomicUsize,
}

#[cfg(feature = "svg")]
impl SvgRasterUse {
    fn resolved(&self) -> usize {
        self.count
            .load(std::sync::atomic::Ordering::Relaxed)
            .min(MAX_SVG_BOOK_IMAGES)
    }

    /// 画像の中身がラスタ画像（JPEG・PNG・GIF・WebP）で、辺と画素の上限の内側なら、
    /// usvg に渡す形にする。形式は先頭のバイトで決め（SVG・不明な形式は受けない）、
    /// 縦横はヘッダだけから読むので、画素は作らない。数と写すバイト数にも上限を置く。
    /// 描く費用は、木にした後に `svg_raster_bytes` で数える。
    fn accept(&self, bytes: &[u8]) -> Option<resvg::usvg::ImageKind> {
        use std::sync::atomic::Ordering::Relaxed;
        let format = image::guess_format(bytes).ok()?;
        if !matches!(
            format,
            image::ImageFormat::Jpeg
                | image::ImageFormat::Png
                | image::ImageFormat::Gif
                | image::ImageFormat::WebP
        ) {
            return None;
        }
        let (w, h) = image::ImageReader::with_format(std::io::Cursor::new(bytes), format)
            .into_dimensions()
            .ok()?;
        if w == 0
            || h == 0
            || w > MAX_IMAGE_DIMENSION
            || h > MAX_IMAGE_DIMENSION
            || u64::from(w) * u64::from(h) * 4 > MAX_IMAGE_ALLOC
        {
            return None;
        }
        // 数える（同じ画像の繰り返しも 1 つずつ）。超えた分は引かず、先頭の分だけが描かれる。
        if self.count.fetch_add(1, Relaxed) >= MAX_SVG_BOOK_IMAGES {
            return None;
        }
        // usvg は所有する `Vec` を持つので写す。写す量の合計にも上限を置く。
        if self.encoded.fetch_add(bytes.len(), Relaxed) + bytes.len() > MAX_SVG_ENCODED_BYTES {
            return None;
        }
        let data = Arc::new(bytes.to_vec());
        Some(match format {
            image::ImageFormat::Jpeg => resvg::usvg::ImageKind::JPEG(data),
            image::ImageFormat::Png => resvg::usvg::ImageKind::PNG(data),
            image::ImageFormat::Gif => resvg::usvg::ImageKind::GIF(data),
            _ => resvg::usvg::ImageKind::WEBP(data),
        })
    }
}

/// 木を描くときに復号するラスタ画像の画素のバイト数（RGBA）の合計。`<use>`・マスク・
/// クリップ・パターン・`feImage` が同じ画像を何度も指すときは、描くたびに復号するので、
/// 参照のたびに数える。たどる量が上限を超えるときは `None`。
#[cfg(feature = "svg")]
fn svg_raster_bytes(tree: &resvg::usvg::Tree) -> Option<u64> {
    let mut acc = SvgRasterWalk::default();
    acc.group(tree.root(), 0)?;
    Some(acc.bytes)
}

#[derive(Default)]
#[cfg(feature = "svg")]
struct SvgRasterWalk {
    bytes: u64,
    visits: usize,
}

#[cfg(feature = "svg")]
impl SvgRasterWalk {
    fn group(&mut self, group: &resvg::usvg::Group, depth: usize) -> Option<()> {
        use resvg::usvg::filtra_types::Primitive;
        self.visits += 1;
        if depth > 256 || self.visits > 4 * MAX_SVG_ELEMENTS || self.bytes > MAX_IMAGE_ALLOC {
            return None;
        }
        for filter in group.filters() {
            for node in filter.nodes() {
                if let Primitive::Image(root) = &node.primitive {
                    self.group(root, depth + 1)?;
                }
            }
        }
        if let Some(clip) = group.clip_path() {
            self.group(clip.root(), depth + 1)?;
        }
        if let Some(mask) = group.mask() {
            self.group(mask.root(), depth + 1)?;
        }
        for child in group.children() {
            match child {
                resvg::usvg::Node::Group(g) => self.group(g, depth + 1)?,
                resvg::usvg::Node::Image(image) => {
                    if !matches!(image.kind(), resvg::usvg::ImageKind::SVG(_)) {
                        let size = image.size();
                        self.bytes += (f64::from(size.width()) * f64::from(size.height()) * 4.0)
                            .min(u64::MAX as f64 / 2.0)
                            as u64;
                    }
                }
                resvg::usvg::Node::Path(path) => {
                    for paint in [
                        path.fill().map(|f| f.paint()),
                        path.stroke().map(|s| s.paint()),
                    ]
                    .into_iter()
                    .flatten()
                    {
                        if let resvg::usvg::Paint::Pattern(pattern) = paint {
                            self.group(pattern.root(), depth + 1)?;
                        }
                    }
                }
                resvg::usvg::Node::Text(_) => {}
            }
        }
        Some(())
    }
}

/// タグの外にある、空白を除いた文字のバイト数（CDATA の中身も数える）。
fn svg_text_chars(bytes: &[u8]) -> usize {
    let mut count = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            if bytes[i..].starts_with(b"<![CDATA[") {
                i += 9;
                let end = find_subslice(&bytes[i..], b"]]>").map_or(bytes.len(), |p| i + p);
                count += bytes[i..end]
                    .iter()
                    .filter(|b| !b.is_ascii_whitespace())
                    .count();
                i = (end + 3).min(bytes.len());
            } else if bytes[i..].starts_with(b"<!--") {
                i += 4;
                i = find_subslice(&bytes[i..], b"-->").map_or(bytes.len(), |p| i + p + 3);
            } else {
                i = bytes[i..]
                    .iter()
                    .position(|&b| b == b'>')
                    .map_or(bytes.len(), |p| i + p + 1);
            }
        } else {
            if !bytes[i].is_ascii_whitespace() {
                count += 1;
            }
            i += 1;
        }
    }
    count
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// `usvg` が木にした SVG を描く費用が上限の内側かを、描く前に見積もる。
/// 参照の鎖（`clip-path`・`mask`）の深さと、フィルターの費用の合計を調べる。
#[cfg(feature = "svg")]
fn svg_render_cost_within_limits(tree: &resvg::usvg::Tree, scale: f32) -> bool {
    // 鎖の深さは、繰り返しで数える（木を再帰でたどる前に、深い鎖を断つ）。
    for clip in tree.clip_paths() {
        let mut depth = 1usize;
        let mut next = clip.clip_path();
        while let Some(c) = next {
            depth += 1;
            if depth > MAX_SVG_REFERENCE_DEPTH {
                return false;
            }
            next = c.clip_path();
        }
    }
    for mask in tree.masks() {
        let mut depth = 1usize;
        let mut next = mask.mask();
        while let Some(m) = next {
            depth += 1;
            if depth > MAX_SVG_REFERENCE_DEPTH {
                return false;
            }
            next = m.mask();
        }
    }
    let mut cost = SvgFilterCost {
        scale2: f64::from(scale).powi(2),
        cost: 0.0,
        visits: 0,
    };
    svg_filter_cost(tree.root(), &mut cost, 0) && cost.cost <= MAX_SVG_FILTER_COST
}

#[cfg(feature = "svg")]
struct SvgFilterCost {
    scale2: f64,
    cost: f64,
    /// たどったグループの数。`clip-path`・`mask` の先は、参照のたびにたどるので、
    /// 枝分かれの多い入れ子で数が増えすぎないよう、上限を置く。
    visits: usize,
}

#[cfg(feature = "svg")]
fn svg_filter_cost(group: &resvg::usvg::Group, acc: &mut SvgFilterCost, depth: usize) -> bool {
    use resvg::usvg::filtra_types::Primitive;
    acc.visits += 1;
    if depth > 256 || acc.visits > 4 * MAX_SVG_ELEMENTS {
        return false;
    }
    for filter in group.filters() {
        let rect = filter.rect();
        let area = f64::from(rect.width()) * f64::from(rect.height()) * acc.scale2;
        let weight: f64 = filter
            .nodes()
            .iter()
            .map(|node| match &node.primitive {
                Primitive::Turbulence(t) => f64::from(t.num_octaves.max(1)),
                Primitive::ConvolveMatrix(c) => f64::from(c.order_x) * f64::from(c.order_y),
                Primitive::Morphology(m) => f64::from(m.radius_x.max(m.radius_y).max(1.0)),
                _ => 1.0,
            })
            .sum();
        acc.cost += area.min(1.0e8) * weight;
        if acc.cost > MAX_SVG_FILTER_COST {
            return false;
        }
    }
    for child in group.children() {
        if let resvg::usvg::Node::Group(g) = child {
            if !svg_filter_cost(g, acc, depth + 1) {
                return false;
            }
        }
    }
    if let Some(clip) = group.clip_path() {
        if !svg_filter_cost(clip.root(), acc, depth + 1) {
            return false;
        }
    }
    if let Some(mask) = group.mask() {
        if !svg_filter_cost(mask.root(), acc, depth + 1) {
            return false;
        }
    }
    true
}

/// True when the bytes look like an SVG containing `<text>`, so
/// the font database copy is only built when actually needed.
fn svg_has_text(bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes);
    text.contains("<svg") && text.contains("<text")
}

/// Font families an SVG document asks for (`font-family`
/// attributes and style declarations), lowercased.
fn svg_font_families(bytes: &[u8]) -> std::collections::HashSet<String> {
    let text = String::from_utf8_lossy(bytes);
    let mut families = std::collections::HashSet::new();
    for marker in ["font-family=", "font-family:"] {
        let mut rest = text.as_ref();
        while let Some(pos) = rest.find(marker) {
            rest = &rest[pos + marker.len()..];
            let value = rest.trim_start_matches(['"', '\'', ' ']);
            let end = value.find(['"', '\'', ';', '}']).unwrap_or(value.len());
            for family in value[..end].split(',') {
                let family = family.trim().trim_matches(['"', '\'']).to_ascii_lowercase();
                if !family.is_empty() {
                    families.insert(family);
                }
            }
        }
    }
    families
}

/// Whether an SVG document asks for bold / italic text
/// (`font-weight` / `font-style` attributes and declarations).
/// Only then are the heavy bold/italic CJK collections loaded
/// into the SVG font database.
fn svg_font_emphasis(bytes: &[u8]) -> (bool, bool) {
    let text = String::from_utf8_lossy(bytes).to_ascii_lowercase();
    let bold = [
        "font-weight=\"bold\"",
        "font-weight='bold'",
        "font-weight:bold",
        "font-weight: bold",
        "font-weight=\"700\"",
        "font-weight:700",
        "font-weight: 700",
        "font-weight=\"800\"",
        "font-weight:800",
        "font-weight=\"900\"",
        "font-weight:900",
    ]
    .iter()
    .any(|m| text.contains(m));
    let italic = [
        "font-style=\"italic\"",
        "font-style='italic'",
        "font-style:italic",
        "font-style: italic",
        "font-style=\"oblique\"",
        "font-style:oblique",
    ]
    .iter()
    .any(|m| text.contains(m));
    (bold, italic)
}

/// Copy only the faces SVG `<text>` can actually select into a
/// usvg fontdb. RSS matters here: every system collection copied
/// in (Noto CJK TTCs are 18-27 MiB each) gets parsed face by
/// face, touching pages across the whole file, so copying
/// "every CJK/generic face" cost ~20 MiB of RSS for one badge.
/// Instead: embedded faces always (shared bytes), system faces
/// only for families the document (or the book settings) names,
/// generic keywords resolved to their single target family, and
/// at most one CJK fallback file when nothing named covers
/// Japanese. Bold/italic collections load only when the
/// document asks for them. Built once per layout and cached by
/// the caller; the family set accumulates across documents.
#[cfg(feature = "svg")]
fn build_svg_font_db(
    fs: &FontSystem,
    own: &[FontAlias],
    wanted: &std::collections::HashSet<String>,
    bold: bool,
    italic: bool,
) -> Arc<SvgFontDb> {
    use cosmic_text::fontdb::Source as Src;
    use resvg::usvg::fontdb::Source as Dst;
    let mut db = resvg::usvg::fontdb::Database::new();
    // Resolve generic keywords to their target family; named
    // families pass through.
    let generics: [(&str, Family); 5] = [
        ("serif", Family::Serif),
        ("sans-serif", Family::SansSerif),
        ("monospace", Family::Monospace),
        ("cursive", Family::Cursive),
        ("fantasy", Family::Fantasy),
    ];
    let mut targets: std::collections::HashSet<String> = Default::default();
    let mut wants_generic_or_none = wanted.is_empty();
    for name in wanted {
        match generics.iter().find(|(kw, _)| kw == name) {
            Some((_, family)) => {
                wants_generic_or_none = true;
                targets.insert(fs.db().family_name(family).to_ascii_lowercase());
            }
            None => {
                targets.insert(name.clone());
            }
        }
    }
    let face_key = |face: &cosmic_text::fontdb::FaceInfo| match &face.source {
        Src::File(path) | Src::SharedFile(path, _) => format!("file:{}", path.display()),
        Src::Binary(arc) => format!("bin:{:p}", Arc::as_ptr(arc)),
    };
    // One CJK fallback file (regular, upright, serif preferred)
    // when the named families may not cover Japanese glyphs.
    let named_covers_cjk = fs.db().faces().any(|face| {
        face.families.iter().any(|(name, _)| {
            let name = name.to_ascii_lowercase();
            targets.contains(&name)
                && (name.ends_with("cjk jp") || name.contains("mincho") || name.contains("gothic"))
        })
    });
    let fallback_key = if wants_generic_or_none || !named_covers_cjk {
        let mut candidates: Vec<_> = fs
            .db()
            .faces()
            .filter(|face| {
                face.weight.0 <= 500
                    && face.style == cosmic_text::fontdb::Style::Normal
                    && face.families.iter().any(|(name, _)| {
                        let name = name.to_ascii_lowercase();
                        name.ends_with("cjk jp")
                            || name.contains("mincho")
                            || name.contains("gothic")
                    })
            })
            .collect();
        candidates.sort_by_key(|face| {
            let serif = face.families.iter().any(|(name, _)| {
                let name = name.to_ascii_lowercase();
                name.contains("serif") || name.contains("mincho")
            });
            !serif
        });
        candidates.first().map(|face| face_key(face))
    } else {
        None
    };
    let mut seen: std::collections::HashSet<String> = Default::default();
    for face in fs.db().faces() {
        // The fonts of other open books stay out: the SVG text of this book must
        // not depend on which other books are open.
        if crate::fonts::is_book_face(face)
            && !face
                .families
                .first()
                .is_some_and(|(name, _)| own.iter().any(|alias| alias.actual == *name))
        {
            continue;
        }
        let embedded = matches!(face.source, Src::Binary(_));
        if !embedded {
            // Skip heavy emphasis collections unless asked for.
            if face.weight.0 >= 600 && !bold {
                continue;
            }
            if face.style != cosmic_text::fontdb::Style::Normal && !italic {
                continue;
            }
            let named = face
                .families
                .iter()
                .any(|(name, _)| targets.contains(&name.to_ascii_lowercase()));
            if !named && fallback_key.as_deref() != Some(face_key(face).as_str()) {
                continue;
            }
        }
        if !seen.insert(face_key(face)) {
            continue;
        }
        let source = match &face.source {
            Src::Binary(arc) => Dst::Binary(arc.clone()),
            // SharedFile (mmap) instead of File: usvg's resolver
            // copies File sources wholesale on load, which for a
            // 26 MiB CJK collection is the RSS spike. System font
            // files are local trusted input, and fontdb itself
            // mmaps them under its memmap feature.
            Src::File(path) => std::fs::File::open(path)
                .and_then(|file| {
                    // SAFETY: same contract as fontdb's own mmap
                    // loading of system fonts; the file is a local
                    // font, not book-controlled content.
                    unsafe { memmap2::Mmap::map(&file) }
                })
                .map(|mmap| Dst::SharedFile(path.clone(), Arc::new(mmap)))
                .unwrap_or_else(|_| Dst::File(path.clone())),
            Src::SharedFile(path, arc) => Dst::SharedFile(path.clone(), arc.clone()),
        };
        db.load_font_source(source);
    }
    type Setter = fn(&mut resvg::usvg::fontdb::Database, String);
    for (family, set) in [
        (
            Family::Serif,
            resvg::usvg::fontdb::Database::set_serif_family::<String> as Setter,
        ),
        (
            Family::SansSerif,
            resvg::usvg::fontdb::Database::set_sans_serif_family::<String>,
        ),
        (
            Family::Monospace,
            resvg::usvg::fontdb::Database::set_monospace_family::<String>,
        ),
        (
            Family::Cursive,
            resvg::usvg::fontdb::Database::set_cursive_family::<String>,
        ),
        (
            Family::Fantasy,
            resvg::usvg::fontdb::Database::set_fantasy_family::<String>,
        ),
    ] {
        let name = fs.db().family_name(&family).to_string();
        let present = db
            .faces()
            .any(|face| face.families.iter().any(|(n, _)| *n == name));
        if present {
            set(&mut db, name);
        } else {
            // usvg's resolver always appends the serif generic
            // as fallback; point absent generics at a present
            // family (CJK preferred) instead of loading the
            // generic target collection just for that.
            let present = db
                .faces()
                .flat_map(|face| face.families.iter().map(|(n, _)| n.clone()))
                .collect::<Vec<_>>();
            let pick = present
                .iter()
                .find(|n| n.to_ascii_lowercase().ends_with("cjk jp"))
                .or_else(|| present.first());
            if let Some(pick) = pick {
                set(&mut db, pick.clone());
            }
        }
    }
    Arc::new(db)
}

fn apply_text_transform(text: &str, style: &ComputedStyle) -> String {
    use crate::css::TextTransform;
    if style.small_caps {
        // Case conversion happens per-run in push_styled_text so
        // originally-lowercase letters can shrink; keep text as-is.
        return text.to_string();
    }
    match style.text_transform {
        TextTransform::None => text.to_string(),
        TextTransform::Uppercase => text.to_uppercase(),
        TextTransform::Lowercase => text.to_lowercase(),
        TextTransform::FullWidth => text
            .chars()
            .map(|c| match c {
                '!'..='~' => char::from_u32(c as u32 + 0xFEE0).unwrap_or(c),
                ' ' => '\u{3000}',
                _ => c,
            })
            .collect(),
        TextTransform::Capitalize => {
            let mut out = String::with_capacity(text.len());
            let mut word_start = true;
            for c in text.chars() {
                if c.is_alphanumeric() {
                    if word_start {
                        out.extend(c.to_uppercase());
                    } else {
                        out.push(c);
                    }
                    word_start = false;
                } else {
                    out.push(c);
                    word_start = true;
                }
            }
            out
        }
    }
}

/// Marker text for one list item under `list-style-type`.
/// Ordered counters advance even when the marker is suppressed
/// only for `none` (CSS still counts, it just does not paint).
fn list_marker(style: Option<&str>, in_ol: bool, counter: &mut usize) -> String {
    fn alpha(mut n: usize, upper: bool) -> String {
        let mut out = String::new();
        while n > 0 {
            n -= 1;
            let c = (b'a' + (n % 26) as u8) as char;
            out.push(if upper { c.to_ascii_uppercase() } else { c });
            n /= 26;
        }
        out.chars().rev().collect()
    }
    fn roman(mut n: usize, upper: bool) -> String {
        let table = [
            (1000, "m"),
            (900, "cm"),
            (500, "d"),
            (400, "cd"),
            (100, "c"),
            (90, "xc"),
            (50, "l"),
            (40, "xl"),
            (10, "x"),
            (9, "ix"),
            (5, "v"),
            (4, "iv"),
            (1, "i"),
        ];
        let mut out = String::new();
        for (value, numeral) in table {
            while n >= value {
                out.push_str(numeral);
                n -= value;
            }
        }
        if upper {
            out.to_ascii_uppercase()
        } else {
            out
        }
    }
    fn cjk(n: usize) -> String {
        const DIGITS: [&str; 10] = ["〇", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
        if n == 0 {
            return DIGITS[0].to_string();
        }
        if n < 10 {
            return DIGITS[n].to_string();
        }
        if n < 20 {
            return format!("十{}", if n == 10 { "" } else { DIGITS[n - 10] });
        }
        if n < 100 {
            return format!(
                "{}十{}",
                DIGITS[n / 10],
                if n.is_multiple_of(10) {
                    ""
                } else {
                    DIGITS[n % 10]
                }
            );
        }
        n.to_string()
    }
    // String markers and symbols() cycle through their glyphs.
    if let Some(raw) = style {
        let raw = raw.trim();
        if raw.starts_with(['"', '\'']) {
            *counter += 1;
            return crate::css::unquote_pub(raw);
        }
        if raw.to_ascii_lowercase().starts_with("symbols(") {
            let glyphs: Vec<String> = crate::css::split_value_tokens_pub(
                raw.trim_start_matches(|c: char| c.is_ascii_alphabetic() || c == '(')
                    .trim_end_matches(')'),
            )
            .into_iter()
            .filter(|t| t.starts_with(['"', '\'']))
            .map(|t| crate::css::unquote_pub(&t))
            .collect();
            if !glyphs.is_empty() {
                *counter += 1;
                return glyphs[(*counter - 1) % glyphs.len()].clone();
            }
        }
    }
    match style {
        Some("none") => {
            if in_ol {
                *counter += 1;
            }
            String::new()
        }
        Some("disc") => "•".to_string(),
        Some("circle") => "○".to_string(),
        Some("square") => "■".to_string(),
        Some("decimal") | Some("decimal-leading-zero") => {
            *counter += 1;
            if style == Some("decimal-leading-zero") {
                format!("{:02}.", *counter)
            } else {
                format!("{}.", *counter)
            }
        }
        Some("lower-alpha") | Some("lower-latin") => {
            *counter += 1;
            format!("{}.", alpha(*counter, false))
        }
        Some("upper-alpha") | Some("upper-latin") => {
            *counter += 1;
            format!("{}.", alpha(*counter, true))
        }
        Some("lower-roman") => {
            *counter += 1;
            format!("{}.", roman(*counter, false))
        }
        Some("upper-roman") => {
            *counter += 1;
            format!("{}.", roman(*counter, true))
        }
        Some("cjk-ideographic") | Some("cjk-decimal") => {
            *counter += 1;
            format!("{}、", cjk(*counter))
        }
        Some("hiragana") => {
            *counter += 1;
            const KANA: &str = "あいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほまみむめもやゆよらりるれろわをん";
            let c = KANA.chars().nth((*counter - 1) % 46).unwrap_or('あ');
            format!("{c}、")
        }
        Some("katakana") => {
            *counter += 1;
            const KANA: &str = "アイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワヲン";
            let c = KANA.chars().nth((*counter - 1) % 46).unwrap_or('ア');
            format!("{c}、")
        }
        _ if in_ol => {
            *counter += 1;
            format!("{}.", *counter)
        }
        _ => "・".to_string(),
    }
}

// ---------- Box paint / padding / position helpers ----------

/// Padding + border insets in abstract axes:
/// (inline_start, inline_end, cross_start, cross_end).
fn box_insets(style: &ComputedStyle, vertical: bool) -> (f32, f32, f32, f32) {
    let p = style.padding_sides;
    let b = style.border_widths;
    if vertical {
        // Inline runs top-to-bottom; block start is the right.
        (p[0] + b[0], p[2] + b[2], p[1] + b[1], p[3] + b[3])
    } else {
        (p[3] + b[3], p[1] + b[1], p[0] + b[0], p[2] + b[2])
    }
}

fn style_has_box(style: &ComputedStyle) -> bool {
    style.background_color.is_some()
        || style.background_gradient.is_some()
        || style.background_image.is_some()
        || style.border_width > 0.0
        || style.border_image_gradient.is_some()
        || style.border_image_source.is_some()
        || style.mask_image.is_some()
        || style.outline_width > 0.0
        || !style.box_shadow.is_empty()
        || style.padding_sides.iter().any(|v| *v > 0.0)
        || !style.transform.is_empty()
        || style.clip_path.is_some()
        || !style.filter.is_empty()
        || !style.backdrop_filter.is_empty()
        || style.mask_gradient.is_some()
        || style.position != Position::Static
        || style.z_index != 0
        || style.mix_blend_mode.is_some()
        || style.overflow_x != "visible"
        || style.overflow_y != "visible"
        || style.aspect_ratio.is_some()
        || style.width.is_some()
        || style.height.is_some()
}

/// Paint a styled box (background colour/gradient/image,
/// border sides, outline, shadow/transform/clip/filter/blend/
/// mask/backdrop) as display items behind the box content.
/// `bg_image` is the decoded internal `background-image`, when
/// the caller resolved it.
/// Resolve background / border / mask images for a box.
#[allow(clippy::type_complexity)]
fn box_images(
    style: &ComputedStyle,
    book: &Book,
    cache: &mut HashMap<String, Option<ImageHandle>>,
) -> (
    Option<ImageHandle>,
    Option<ImageHandle>,
    Option<ImageHandle>,
) {
    (
        resolve_bg_image(style, book, cache),
        style
            .border_image_source
            .as_deref()
            .and_then(|url| resolve_image_url(url, book, cache)),
        style
            .mask_image
            .as_deref()
            .and_then(|url| resolve_image_url(url, book, cache)),
    )
}

#[allow(clippy::too_many_arguments)]
fn paint_box(
    style: &ComputedStyle,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    bg_image: Option<&ImageHandle>,
    border_image: Option<&ImageHandle>,
    mask_image: Option<&ImageHandle>,
) -> Vec<DisplayItem> {
    let mut items = Vec::new();
    if w <= 0.0 || h <= 0.0 {
        return items;
    }
    let transform = resolve_transform(&style.transform, style.transform_origin, w, h);
    // Per-segment transform: renderer conjugates about the
    // segment's own origin, so pre-conjugate the box matrix.
    let segment_transform = |sx: f32, sy: f32| -> Option<Transform> {
        transform.map(|m| {
            let block_page = Transform::translate(x, y)
                .then(m)
                .then(Transform::translate(-x, -y));
            Transform::translate(-sx, -sy)
                .then(block_page)
                .then(Transform::translate(sx, sy))
        })
    };
    let radii = if style.border_radii.iter().any(|r| *r > 0.0) {
        style.border_radii
    } else {
        [style.border_radius; 4]
    };
    let has_bg = style.background_color.is_some()
        || style.background_gradient.is_some()
        || !style.box_shadow.is_empty()
        || !style.backdrop_filter.is_empty()
        || style.mask_gradient.is_some()
        || mask_image.is_some();
    if has_bg {
        let mut color = style.background_color.unwrap_or([0, 0, 0, 0]);
        color[3] = (f32::from(color[3]) * style.opacity.clamp(0.0, 1.0)) as u8;
        items.push(DisplayItem::Rect(RectPlacement {
            rect: Rect {
                x,
                y,
                width: w,
                height: h,
            },
            color: color.into(),
            corner_radii: radii,
            effects: DisplayEffects {
                gradient: style.background_gradient.clone(),
                shadow: style.box_shadow.clone(),
                transform,
                clip: style.clip_path.clone(),
                filter: style.filter.clone(),
                blend_mode: style
                    .mix_blend_mode
                    .as_deref()
                    .and_then(BlendMode::from_css),
                mask: style.mask_gradient.clone(),
                mask_image: mask_image.cloned(),
                backdrop_filter: style.backdrop_filter.clone(),
            }
            .into_arc(),
            z_index: style.z_index,
        }));
    }
    if let Some(img) = bg_image {
        // background-size / position / repeat tiling.
        let (iw, ih) = (img.width() as f32, img.height() as f32);
        let (mut tw, mut th) = match style.background_size.as_deref() {
            Some("cover") => {
                let scale = (w / iw).max(h / ih);
                (iw * scale, ih * scale)
            }
            Some("contain") => {
                let scale = (w / iw).min(h / ih);
                (iw * scale, ih * scale)
            }
            Some(size) => {
                let mut parts = size.split_whitespace();
                let first = parts.next().unwrap_or("auto");
                let second = parts.next().unwrap_or("auto");
                let parse = |t: &str, base: f32| -> Option<f32> {
                    if let Some(pct) = t.strip_suffix('%') {
                        pct.parse::<f32>().ok().map(|p| base * p / 100.0)
                    } else {
                        t.trim_end_matches("px").parse::<f32>().ok()
                    }
                };
                match (parse(first, w), parse(second, h)) {
                    (Some(a), Some(b)) => (a, b),
                    (Some(a), None) => (a, ih * a / iw),
                    (None, Some(b)) => (iw * b / ih, b),
                    (None, None) => (iw, ih),
                }
            }
            None => (iw, ih),
        };
        tw = tw.clamp(1.0, w.max(1.0) * 4.0);
        th = th.clamp(1.0, h.max(1.0) * 4.0);
        let (pos_x, pos_y) = style.background_position;
        let start_x = x + (w - tw) * pos_x;
        let start_y = y + (h - th) * pos_y;
        let repeat_x = matches!(
            style.background_repeat.as_str(),
            "repeat" | "repeat-x" | "space" | "round"
        );
        let repeat_y = matches!(
            style.background_repeat.as_str(),
            "repeat" | "repeat-y" | "space" | "round"
        );
        let mut tiles = 0usize;
        let mut ty = if repeat_y {
            let mut t = start_y;
            while t > y {
                t -= th;
            }
            t
        } else {
            start_y
        };
        while ty < y + h && tiles < 4096 {
            let mut tx = if repeat_x {
                let mut t = start_x;
                while t > x {
                    t -= tw;
                }
                t
            } else {
                start_x
            };
            while tx < x + w && tiles < 4096 {
                items.push(DisplayItem::Image(ImagePlacement {
                    rect: Rect {
                        x: tx,
                        y: ty,
                        width: tw,
                        height: th,
                    },
                    image: img.clone(),
                    meta: None,
                    intrinsic_width: img.width(),
                    intrinsic_height: img.height(),
                    corner_radius: style.border_radius,
                    effects: DisplayEffects {
                        transform: segment_transform(tx, ty),
                        clip: Some(ClipPath::PageRect { x, y, w, h }),
                        filter: style.filter.clone(),
                        blend_mode: style
                            .background_blend_mode
                            .as_deref()
                            .and_then(BlendMode::from_css),
                        mask: style.mask_gradient.clone(),
                        mask_image: mask_image.cloned(),
                        ..DisplayEffects::default()
                    }
                    .into_arc(),
                    z_index: style.z_index,
                }));
                tiles += 1;
                if !repeat_x {
                    break;
                }
                tx += tw;
            }
            if !repeat_y {
                break;
            }
            ty += th;
        }
    }
    // border-image: nine-slice from the source image. Slice
    // fractions cut corners/edges; edges stretch (repeat/round
    // tile the edge crop). The border area is the border
    // widths, or a third of the smaller box side when no
    // border width is declared.
    if let Some(img) = border_image {
        let bw = [
            if style.border_widths[0] > 0.0 {
                style.border_widths[0]
            } else {
                (h / 3.0).min(32.0)
            },
            if style.border_widths[1] > 0.0 {
                style.border_widths[1]
            } else {
                (w / 3.0).min(32.0)
            },
            if style.border_widths[2] > 0.0 {
                style.border_widths[2]
            } else {
                (h / 3.0).min(32.0)
            },
            if style.border_widths[3] > 0.0 {
                style.border_widths[3]
            } else {
                (w / 3.0).min(32.0)
            },
        ];
        let (iw, ih) = (img.width() as f32, img.height() as f32);
        let sl = style.border_image_slice;
        let src_x = [0.0, sl[3] * iw, iw - sl[1] * iw, iw];
        let src_y = [0.0, sl[0] * ih, ih - sl[2] * ih, ih];
        let dst_x = [x, x + bw[3], x + w - bw[1], x + w];
        let dst_y = [y, y + bw[0], y + h - bw[2], y + h];
        for row in 0..3 {
            for col in 0..3 {
                if row == 1 && col == 1 {
                    continue; // centre (fill not painted)
                }
                let (dx, dy) = (dst_x[col], dst_y[row]);
                let (dw, dh) = (dst_x[col + 1] - dx, dst_y[row + 1] - dy);
                if dw <= 0.0 || dh <= 0.0 {
                    continue;
                }
                let crop = Rect {
                    x: src_x[col],
                    y: src_y[row],
                    width: (src_x[col + 1] - src_x[col]).max(0.0),
                    height: (src_y[row + 1] - src_y[row]).max(0.0),
                };
                if crop.width <= 0.0 || crop.height <= 0.0 {
                    continue;
                }
                // repeat/round: tile edge crops along the edge.
                let tiling = matches!(
                    style.border_image_repeat.as_str(),
                    "repeat" | "round" | "space"
                ) && (row == 1) != (col == 1);
                let tiles = if tiling {
                    let natural = if row == 1 {
                        crop.width * dh / crop.height
                    } else {
                        crop.height * dw / crop.width
                    };
                    ((if row == 1 { dw } else { dh }) / natural.max(1.0))
                        .round()
                        .clamp(1.0, 256.0) as usize
                } else {
                    1
                };
                for t in 0..tiles {
                    let (tx, ty, tw, th) = if row == 1 {
                        (dx + dw * t as f32 / tiles as f32, dy, dw / tiles as f32, dh)
                    } else if col == 1 {
                        (dx, dy + dh * t as f32 / tiles as f32, dw, dh / tiles as f32)
                    } else {
                        (dx, dy, dw, dh)
                    };
                    items.push(DisplayItem::Image(ImagePlacement {
                        rect: Rect {
                            x: tx,
                            y: ty,
                            width: tw,
                            height: th,
                        },
                        image: img.clone(),
                        meta: Some(Box::new(ImageMeta {
                            href: None,
                            alt: String::new(),
                            crop: Some(crop),
                        })),
                        intrinsic_width: img.width(),
                        intrinsic_height: img.height(),
                        corner_radius: 0.0,
                        effects: DisplayEffects {
                            transform: segment_transform(tx, ty),
                            clip: style.clip_path.clone(),
                            filter: style.filter.clone(),
                            mask: style.mask_gradient.clone(),
                            mask_image: mask_image.cloned(),
                            ..DisplayEffects::default()
                        }
                        .into_arc(),
                        z_index: style.z_index,
                    }));
                }
            }
        }
    }
    // Border sides (per-side width/colour/style; dashed/dotted
    // drawn as segments, double as two lines, groove/ridge/
    // inset/outset approximated solid).
    let sides = [
        (x, y, w, style.border_widths[0], 0usize),
        (
            x + w - style.border_widths[1],
            y,
            style.border_widths[1],
            h,
            1usize,
        ),
        (
            x,
            y + h - style.border_widths[2],
            w,
            style.border_widths[2],
            2usize,
        ),
        (x, y, style.border_widths[3], h, 3usize),
    ];
    for (sx, sy, sw, sh, side) in sides {
        if border_image.is_some() {
            break;
        }
        let bw = style.border_widths[side];
        if bw <= 0.0 {
            continue;
        }
        let mut color = style.border_colors[side]
            .or(style.border_color)
            .unwrap_or(style.color);
        color[3] = (f32::from(color[3]) * style.opacity.clamp(0.0, 1.0)) as u8;
        let border_style = style.border_styles[side].as_deref().unwrap_or("solid");
        if border_style == "none" || border_style == "hidden" {
            continue;
        }
        let horizontal_side = side % 2 == 0;
        let segments: Vec<(f32, f32, f32, f32)> = match border_style {
            "dashed" | "dotted" => {
                let dash = if border_style == "dotted" {
                    bw
                } else {
                    bw * 3.0
                };
                let gap = bw * 2.0;
                let len = if horizontal_side { sw } else { sh };
                let mut out = Vec::new();
                let mut pos = 0.0;
                while pos < len && out.len() < 4096 {
                    let seg = dash.min(len - pos);
                    out.push(if horizontal_side {
                        (sx + pos, sy, seg, sh)
                    } else {
                        (sx, sy + pos, sw, seg)
                    });
                    pos += dash + gap;
                }
                out
            }
            "double" if bw >= 3.0 => {
                let line = (bw / 3.0).max(1.0);
                if horizontal_side {
                    vec![(sx, sy, sw, line), (sx, sy + sh - line, sw, line)]
                } else {
                    vec![(sx, sy, line, sh), (sx + sw - line, sy, line, sh)]
                }
            }
            _ => vec![(sx, sy, sw, sh)],
        };
        for (rx, ry, rw, rh) in segments {
            items.push(DisplayItem::Rect(RectPlacement {
                rect: Rect {
                    x: rx,
                    y: ry,
                    width: rw,
                    height: rh,
                },
                color: color.into(),
                corner_radii: [0.0; 4],
                effects: DisplayEffects {
                    gradient: style.border_image_gradient.clone(),
                    transform: segment_transform(rx, ry),
                    clip: style.clip_path.clone(),
                    filter: style.filter.clone(),
                    blend_mode: style
                        .mix_blend_mode
                        .as_deref()
                        .and_then(BlendMode::from_css),
                    mask: style.mask_gradient.clone(),
                    ..DisplayEffects::default()
                }
                .into_arc(),
                z_index: style.z_index,
            }));
        }
    }
    // Outline (outside the border box, offset).
    if style.outline_width > 0.0 && style.outline_style.as_deref() != Some("none") {
        let ow = style.outline_width;
        let off = style.outline_offset;
        let color = style.outline_color.unwrap_or(style.color);
        for (rx, ry, rw, rh) in [
            (x - off - ow, y - off - ow, w + (off + ow) * 2.0, ow),
            (x - off - ow, y + h + off, w + (off + ow) * 2.0, ow),
            (x - off - ow, y - off, ow, h + off * 2.0),
            (x + w + off, y - off, ow, h + off * 2.0),
        ] {
            let mut rect = RectPlacement::new(rx, ry, rw, rh, color.into());
            rect.effects_mut().transform = segment_transform(rx, ry);
            items.push(DisplayItem::Rect(rect));
        }
    }
    items
}

/// Shift display items (relative positioning / sticky).
fn shift_items(items: &mut [DisplayItem], dx: f32, dy: f32) {
    for item in items {
        match item {
            DisplayItem::Glyph(g) => {
                g.x += dx;
                g.y += dy;
            }
            DisplayItem::Rect(r) => {
                r.rect.x += dx;
                r.rect.y += dy;
            }
            DisplayItem::Image(img) => {
                img.rect.x += dx;
                img.rect.y += dy;
            }
        }
    }
}

/// Apply a block-level transform/clip/filter/z-index to the
/// glyphs emitted for the block. The renderer conjugates each
/// glyph matrix about its cell, so the block matrix (page
/// space, about the box) is conjugated per glyph here.
fn apply_block_paint(
    items: &mut [DisplayItem],
    style: &ComputedStyle,
    box_x: f32,
    box_y: f32,
    box_w: f32,
    box_h: f32,
) {
    let block_matrix = resolve_transform(&style.transform, style.transform_origin, box_w, box_h)
        .map(|m| {
            Transform::translate(box_x, box_y)
                .then(m)
                .then(Transform::translate(-box_x, -box_y))
        });
    let overflow_clip = if style.overflow_x != "visible" || style.overflow_y != "visible" {
        Some(ClipPath::PageRect {
            x: box_x,
            y: box_y,
            w: box_w,
            h: box_h,
        })
    } else {
        None
    };
    for item in items {
        if let DisplayItem::Glyph(g) = item {
            if let Some(block) = block_matrix {
                let local = Transform::translate(-g.x, -g.y)
                    .then(block)
                    .then(Transform::translate(g.x, g.y));
                // Glyphs shaped with the block's own transform
                // already carry it (inline run style); do not
                // apply it twice.
                let own = resolve_transform(
                    &style.transform,
                    style.transform_origin,
                    g.font_size,
                    g.font_size,
                );
                let already = match (g.effects().transform, own) {
                    (Some(a), Some(b)) => {
                        a.0.iter()
                            .zip(b.0.iter())
                            .all(|(x, y)| (x - y).abs() < 0.01)
                    }
                    _ => false,
                };
                let composed = match g.effects().transform {
                    Some(existing) if !already => existing.then(local),
                    _ => local,
                };
                g.effects_mut().transform = Some(composed);
            }
            if g.effects().clip.is_none() {
                if let Some(clip) = overflow_clip.clone().or_else(|| style.clip_path.clone()) {
                    g.effects_mut().clip = Some(clip);
                }
            }
            if g.effects().filter.is_empty() && !style.filter.is_empty() {
                g.effects_mut().filter = style.filter.clone();
            }
            if g.effects().mask.is_none() && style.mask_gradient.is_some() {
                g.effects_mut().mask = style.mask_gradient.clone();
            }
            if style.z_index != 0 {
                g.z_index = style.z_index;
            }
        }
    }
}

/// Generated content (`content` property) as plain text:
/// strings, counter()/counters(), attr(), open/close quotes.
/// url() images in content are skipped (alt text when given).
fn generated_content(
    content: &str,
    elem: Option<&ElemRef>,
    counters: &HashMap<String, Vec<i64>>,
    css: &StyleSheet,
    style: &ComputedStyle,
    quote_depth: usize,
) -> String {
    let mut out = String::new();
    let tokens = crate::css::split_value_tokens_pub(content);
    let mut tokens = tokens.into_iter().peekable();
    while let Some(token) = tokens.next() {
        // `content: ... / "alt text"`: the part after `/` is
        // alternative text for assistive tech, not painted.
        if token == "/" {
            break;
        }
        // `content: url(...)`: image content in generated
        // content is represented by its alt text when given.
        if token.to_ascii_lowercase().starts_with("url(") {
            if tokens.peek().is_some_and(|t| t == "/") {
                tokens.next();
                if let Some(alt) = tokens.next() {
                    out.push_str(&crate::css::unquote_pub(&alt));
                }
            }
            continue;
        }
        let lower = token.to_ascii_lowercase();
        if token.starts_with('"') || token.starts_with('\'') {
            out.push_str(&crate::css::unquote_pub(&token));
        } else if let Some(inner) = lower
            .strip_prefix("counter(")
            .and_then(|s| s.strip_suffix(')'))
        {
            let mut parts = inner.split(',').map(|p| p.trim());
            let name = parts.next().unwrap_or("");
            let style_name = parts.next().unwrap_or("decimal");
            let value = counters
                .get(name)
                .and_then(|v| v.last())
                .copied()
                .unwrap_or(0);
            out.push_str(&crate::css::format_counter_named(
                value,
                style_name,
                css.counter_styles.get(style_name),
            ));
        } else if let Some(inner) = lower
            .strip_prefix("counters(")
            .and_then(|s| s.strip_suffix(')'))
        {
            let parts: Vec<&str> = inner.split(',').map(|p| p.trim()).collect();
            if parts.len() >= 2 {
                let name = parts[0];
                let sep = crate::css::unquote_pub(parts[1]);
                let style_name = parts.get(2).copied().unwrap_or("decimal");
                let values = counters.get(name).cloned().unwrap_or_else(|| vec![0]);
                let rendered: Vec<String> = values
                    .iter()
                    .map(|v| {
                        crate::css::format_counter_named(
                            *v,
                            style_name,
                            css.counter_styles.get(style_name),
                        )
                    })
                    .collect();
                out.push_str(&rendered.join(&sep));
            }
        } else if let Some(inner) = lower
            .strip_prefix("attr(")
            .and_then(|s| s.strip_suffix(')'))
        {
            let name = inner.split_whitespace().next().unwrap_or("");
            if let Some(elem) = elem {
                if let Some(value) = elem.attr(name) {
                    out.push_str(value);
                }
            }
        } else if lower == "open-quote" || lower == "close-quote" {
            let quotes = if style.quotes.is_empty() {
                vec![("\u{201c}".to_string(), "\u{201d}".to_string())]
            } else {
                style.quotes.clone()
            };
            let pair = &quotes[quote_depth.min(quotes.len() - 1)];
            out.push_str(if lower == "open-quote" {
                &pair.0
            } else {
                &pair.1
            });
        } else if lower == "no-open-quote" || lower == "no-close-quote" {
            // Depth bookkeeping only; nothing rendered.
        }
        // url(...) / image-set(...) / element(): skipped.
        if out.chars().count() > 4096 {
            break;
        }
    }
    out
}

fn apply_counters(style: &ComputedStyle, counters: &mut HashMap<String, Vec<i64>>) {
    for (name, value) in &style.counter_reset {
        counters
            .entry(name.clone())
            .or_default()
            .push(i64::from(*value));
        if let Some(stack) = counters.get_mut(name) {
            if stack.len() > 64 {
                stack.remove(0);
            }
        }
    }
    for (name, value) in &style.counter_set {
        let stack = counters.entry(name.clone()).or_insert_with(|| vec![0]);
        if let Some(last) = stack.last_mut() {
            *last = i64::from(*value);
        }
    }
    for (name, delta) in &style.counter_increment {
        let stack = counters.entry(name.clone()).or_insert_with(|| vec![0]);
        if let Some(last) = stack.last_mut() {
            *last += i64::from(*delta);
        }
    }
}

/// Resolve an internal `background-image` / `list-style-image`
/// URL against the book's images. External URLs are never
/// fetched (no-network design); data URIs are decoded.
fn resolve_bg_image(
    style: &ComputedStyle,
    book: &Book,
    cache: &mut HashMap<String, Option<ImageHandle>>,
) -> Option<ImageHandle> {
    resolve_image_url(style.background_image.as_deref()?, book, cache)
}

/// Resolve an internal image reference (background / border /
/// mask / list-style) to a decoded image. External URLs are
/// never fetched.
fn resolve_image_url(
    url: &str,
    book: &Book,
    cache: &mut HashMap<String, Option<ImageHandle>>,
) -> Option<ImageHandle> {
    let url = &url.to_string();
    if let Some(cached) = cache.get(url) {
        return cached.clone();
    }
    let decoded = if let Some(data) = url.strip_prefix("data:") {
        // data:[<mediatype>][;base64],<data>
        let (meta, payload) = data.split_once(',')?;
        if meta.ends_with(";base64") {
            base64_decode(payload).and_then(|bytes| decode_image(&bytes, None))
        } else {
            decode_image(payload.as_bytes(), None)
        }
    } else if url.contains("://") {
        None
    } else {
        // Match by full path or basename (CSS url() is relative
        // to the stylesheet; the archive map keys vary).
        let bytes = book.images.get(url).or_else(|| {
            let base = url.rsplit('/').next().unwrap_or(url);
            book.images
                .iter()
                .find(|(k, _)| k.rsplit('/').next() == Some(base))
                .map(|(_, v)| v)
        });
        bytes.and_then(|b| decode_image(b, None))
    };
    cache.insert(url.clone(), decoded.clone());
    decoded
}

fn base64_decode(input: &str) -> Option<Vec<u8>> {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let mut acc = 0u32;
    let mut bits = 0u32;
    for c in input.bytes() {
        if c == b'=' || c.is_ascii_whitespace() {
            continue;
        }
        let value = TABLE.iter().position(|&t| t == c)? as u32;
        acc = (acc << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
        if out.len() > 64 * 1024 * 1024 {
            return None;
        }
    }
    Some(out)
}

/// Most display items one layout call may produce (all chapters
/// in the range together). A display item is 72 bytes, so this is
/// roughly 150 MB. Real books stay far below it (a 120,000-char
/// book is around 130,000 items).
const MAX_DISPLAY_ITEMS: usize = 2_000_000;

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_ITEM_CEILING: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}

fn max_display_items() -> usize {
    #[cfg(test)]
    if let Some(n) = TEST_ITEM_CEILING.with(|c| c.get()) {
        return n;
    }
    MAX_DISPLAY_ITEMS
}

/// 1 回の組版で作るページ数の上限。細工された本（終わらない改ページや画像）が
/// ページを際限なく作らないようにする。実在の本よりずっと大きい。
const MAX_PAGES: usize = 100_000;

#[cfg(test)]
thread_local! {
    /// テストでページ数の上限を小さくする（スレッドごとの値）。
    pub(crate) static TEST_PAGE_CEILING: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}

fn max_pages() -> usize {
    #[cfg(test)]
    if let Some(n) = TEST_PAGE_CEILING.with(|c| c.get()) {
        return n;
    }
    MAX_PAGES
}

/// テストで小さくした上限（表示項目、ページ数）を、並列に組む別のスレッドへ渡すための
/// 取り出しと設定。上限はスレッドごとの値なので、渡さないと worker には効かない。
#[cfg(test)]
pub(crate) fn test_ceilings() -> (Option<usize>, Option<usize>) {
    (
        TEST_ITEM_CEILING.with(|c| c.get()),
        TEST_PAGE_CEILING.with(|c| c.get()),
    )
}

#[cfg(test)]
pub(crate) fn set_test_ceilings((items, pages): (Option<usize>, Option<usize>)) {
    TEST_ITEM_CEILING.with(|c| c.set(items));
    TEST_PAGE_CEILING.with(|c| c.set(pages));
}

// テストで、`layout_chapter` を呼んだ回数を数える（呼び出しの数え方は、テストのときだけ入る）。
// 並列に組む別のスレッドへは、`test_chapter_counter` で取り出して `set_test_chapter_counter` で渡す。
#[cfg(test)]
thread_local! {
    static TEST_CHAPTER_COUNTER: std::cell::RefCell<Option<Arc<std::sync::atomic::AtomicUsize>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn test_chapter_counter() -> Option<Arc<std::sync::atomic::AtomicUsize>> {
    TEST_CHAPTER_COUNTER.with(|c| c.borrow().clone())
}

#[cfg(test)]
pub(crate) fn set_test_chapter_counter(counter: Option<Arc<std::sync::atomic::AtomicUsize>>) {
    TEST_CHAPTER_COUNTER.with(|c| *c.borrow_mut() = counter);
}

/// 組版が打ち切られた上限。値は、そのとき効いていた上限。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LayoutCeiling {
    /// 表示項目の数の上限（`MAX_DISPLAY_ITEMS`）。章の残りは組まない。
    DisplayItems(usize),
    /// ページ数の上限（`MAX_PAGES`）。章の残りは組まない。
    Pages(usize),
    /// 1 つのブロックが作る項目の数の上限。そのブロックの本文だけを手前で切り、
    /// 章の残りのブロックは組み続ける。
    BlockItems(usize),
}

/// 章の組版の結果。上限で打ち切ったときは、どの上限で打ち切ったかを `cut` に入れる
/// （章の残りを組まなかったときと、1 つのブロックの本文だけを切ったときがある）。
/// 打ち切らなかった組版では `None`。
#[derive(Debug, Default)]
pub(crate) struct LayoutOutcome {
    pub(crate) pages: Vec<Page>,
    pub(crate) cut: Option<LayoutCeiling>,
}

thread_local! {
    /// いま組んでいる章が上限で止まったことの控え。組版の途中の深い所（1 つの段落の中）でも
    /// 止まるので、関数の戻り値でなく、組み始めに空にして組み終わりに取り出す。
    static CUT: std::cell::Cell<Option<LayoutCeiling>> = const { std::cell::Cell::new(None) };
}

/// 上限で止まったことを控える（最初の 1 件だけを残す）。ただし、1 つのブロックだけを
/// 切った控えは、そのあとで章の残りを組まなかったときの控えに置き換える（章が途中まで
/// になったほうが、使う側に伝える内容として重い）。
fn note_cut(ceiling: LayoutCeiling) {
    CUT.with(|c| match (c.get(), ceiling) {
        (None, _) => c.set(Some(ceiling)),
        (
            Some(LayoutCeiling::BlockItems(_)),
            LayoutCeiling::DisplayItems(_) | LayoutCeiling::Pages(_),
        ) => {
            c.set(Some(ceiling));
        }
        _ => {}
    });
}

/// Identity key of a flex/grid container: the chapter plus the
/// element path down to it. Built from each element's tag,
/// position among siblings, id and class, which is enough to
/// tell two containers apart within one chapter.
///
/// Do not build this with `{:?}` on the `ElemRef` path: the
/// derived `Debug` of `ElemSummary` follows `parent` and
/// `prev_siblings` recursively, and the output grows with the
/// number of elements before the container (a few KB of XHTML
/// reached hundreds of MB, then several GB).
fn container_key_for(chapter: impl std::fmt::Display, path: &[ElemRef]) -> String {
    use std::fmt::Write as _;
    let mut key = format!("{chapter}:");
    for el in path {
        let _ = write!(
            key,
            "/{}[{}/{}]#{}.{}",
            el.tag,
            el.sibling_index,
            el.type_index,
            el.id.as_deref().unwrap_or(""),
            el.class.as_deref().unwrap_or("")
        );
    }
    key
}

/// 計算済みスタイルのキャッシュ。祖先から要素までの経路を木にして、各要素を
/// 「親の節 + その要素」で引く。経路を丸ごと複写して引くと、深い入れ子で
/// 1 回の照会が経路の長さに比例し、先頭から全部の深さを順に引くと 2 乗になる。
struct StyleCache {
    /// 節ごとの（親の節の番号、要素、計算済みスタイル）。根の下の節の親は `u32::MAX`。
    nodes: Vec<(u32, ElemRef, std::rc::Rc<ComputedStyle>)>,
    /// （親の節の番号、要素）のハッシュ -> 節の番号。ハッシュが重なった節は全部持ち、
    /// 親の番号と要素の完全な比較で確かめる。
    index: HashMap<u64, Vec<u32>>,
    state: std::hash::RandomState,
}

impl StyleCache {
    fn new() -> Self {
        Self {
            nodes: Vec::new(),
            index: HashMap::new(),
            state: std::hash::RandomState::new(),
        }
    }

    /// `parent` の下の `elem` の節を返す。無ければ `make` で作る。
    fn child(&mut self, parent: u32, elem: &ElemRef, make: impl FnOnce() -> ComputedStyle) -> u32 {
        use std::hash::{BuildHasher, Hash, Hasher};
        let mut hasher = self.state.build_hasher();
        parent.hash(&mut hasher);
        elem.hash(&mut hasher);
        let key = hasher.finish();
        if let Some(ids) = self.index.get(&key) {
            for &id in ids {
                let node = &self.nodes[id as usize];
                if node.0 == parent && node.1 == *elem {
                    return id;
                }
            }
        }
        let id = self.nodes.len() as u32;
        self.nodes
            .push((parent, elem.clone(), std::rc::Rc::new(make())));
        self.index.entry(key).or_default().push(id);
        id
    }
}

/// 経路の各深さ（先頭から 1 要素目、2 要素目、…）の節の番号とスタイル。
/// 長さは `path.len()`。1 回の走査で全部の深さが取れる。
fn resolve_chain(
    cache: &mut StyleCache,
    css: &StyleSheet,
    resolve_ctx: &ResolveContext,
    root_default: &std::rc::Rc<ComputedStyle>,
    path: &[ElemRef],
) -> Vec<(u32, std::rc::Rc<ComputedStyle>)> {
    let mut chain: Vec<(u32, std::rc::Rc<ComputedStyle>)> = Vec::with_capacity(path.len());
    let mut parent_id = u32::MAX;
    for depth in 1..=path.len() {
        let parent_style = match chain.last() {
            Some((_, st)) => std::rc::Rc::clone(st),
            None => std::rc::Rc::clone(root_default),
        };
        let id = cache.child(parent_id, &path[depth - 1], || {
            css.resolve_step(&path[..depth], &parent_style, resolve_ctx, depth == 1)
        });
        chain.push((id, std::rc::Rc::clone(&cache.nodes[id as usize].2)));
        parent_id = id;
    }
    chain
}

fn resolve_cached(
    cache: &mut StyleCache,
    css: &StyleSheet,
    resolve_ctx: &ResolveContext,
    root_default: &std::rc::Rc<ComputedStyle>,
    path: &[ElemRef],
) -> std::rc::Rc<ComputedStyle> {
    let mut parent_id = u32::MAX;
    let mut style = std::rc::Rc::clone(root_default);
    for depth in 1..=path.len() {
        let parent_style = style;
        parent_id = cache.child(parent_id, &path[depth - 1], || {
            css.resolve_step(&path[..depth], &parent_style, resolve_ctx, depth == 1)
        });
        style = std::rc::Rc::clone(&cache.nodes[parent_id as usize].2);
    }
    style
}

/// The size of a line of the book's text: what an image has to fit to sit in the text.
#[derive(Clone, Copy)]
struct LineExtent {
    /// The line advance (across the line).
    pitch: f32,
    /// The length of a line (along the line).
    length: f32,
}

/// The size an `<img>` takes when it sits in the line of text, or `None` when it keeps its own
/// block: with an effect that needs its own box (`object-fit`, a transform, a shadow, ...), or too big
/// for a line. The size is the CSS size, else the intrinsic size scaled to the one CSS length.
fn small_inline_image(
    image: &ImageHandle,
    style: &ComputedStyle,
    vertical: bool,
    line: LineExtent,
) -> Option<(f32, f32, f32)> {
    if style.object_fit.is_some()
        || style.aspect_ratio.is_some()
        || style.position != Position::Static
        || style.border_radius > 0.0
        || !style.box_shadow.is_empty()
        || !style.transform.is_empty()
        || style.clip_path.is_some()
        || !style.filter.is_empty()
        || style.mix_blend_mode.is_some()
        || style.mask_gradient.is_some()
    {
        return None;
    }
    let (iw, ih) = (image.width() as f32, image.height() as f32);
    if iw < 1.0 || ih < 1.0 {
        return None;
    }
    let (w, h) = match (style.width, style.height) {
        (Some(w), Some(h)) => (w, h),
        (Some(w), None) => (w, ih * w / iw),
        (None, Some(h)) => (iw * h / ih, h),
        (None, None) => (iw, ih),
    };
    if !(w > 0.0 && h > 0.0) {
        return None;
    }
    let (along, cross) = if vertical { (h, w) } else { (w, h) };
    if cross > line.pitch || along > line.length {
        return None;
    }
    Some((w, h, style.baseline_shift * style.font_size))
}

#[cfg(test)]
thread_local! {
    /// テストで、文字のブロックの float を並べず、今までの普通のブロックとして組ませる
    /// （スレッドごとの値）。落とす形が、並べない組み方と同じページの内容になることを確かめる。
    pub(crate) static TEST_TEXT_FLOAT_OFF: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

/// 文字のブロックの float の箱が持てる項目の数。ラベルほどの小さい箱だけを並べる。
const MAX_TEXT_FLOAT_ITEMS: usize = 4096;

/// `chapter_segments` が `TextFloatPlanner` に渡す、章の組み方の値。
#[derive(Clone, Copy)]
struct TextFloatCx {
    vertical: bool,
    /// 行の長さ（横組みはページの本文の幅、縦組みは高さ）。
    line_len: f32,
    font_size: f32,
}

/// 集めている途中の、float の箱とその後ろの箱。
struct OpenTextFloat {
    group: u32,
    /// float の要素の節の番号（`StyleCache` の節）と、`chain` の中の添字。
    f_node: u32,
    depth: usize,
    /// float の要素の祖先の節の番号。後ろの箱が兄弟かどうかを確かめる。
    ancestors: Vec<u32>,
    side: Float,
    css_width: Option<f32>,
    gap: f32,
    ok: bool,
    /// float の要素か、その中に `padding` や枠があるか。
    own_inset: bool,
    float_segs: Vec<usize>,
    beside: Option<BesideTextFloat>,
}

/// float の後ろに並べる箱（`overflow` が `visible` 以外の要素）に属する区間。
struct BesideTextFloat {
    e_node: u32,
    e_depth: usize,
    segs: Vec<usize>,
}

/// 文字のブロックの float（番号のラベルの `<div style="float: left">` など）と、そのすぐ後の
/// `overflow` が `visible` 以外の箱を見つけ、横に並べて組む区間に印を付ける。`float` は継承しない
/// ので、float は葉の `<p>` でなく祖先の要素に付く。ブロックを 1 つずつ見せると、同じ float の
/// 要素に属する続きのブロックを 1 つの箱にまとめ、箱が閉じたときに形を確かめて印を付ける。
/// 確かめる形が 1 つでも外れたら印を付けず、今までと同じ普通のブロックとして組まれる。
struct TextFloatPlanner {
    next_group: u32,
    open: Option<OpenTextFloat>,
    /// 直前のブロックにあった float の、親の節の番号と側（同じ側の float が続く形を落とす）。
    prev_float: Option<(u32, Float)>,
}

fn is_table_part(tag: &str) -> bool {
    matches!(
        tag,
        "table" | "tr" | "td" | "th" | "thead" | "tbody" | "tfoot" | "caption" | "colgroup" | "col"
    )
}

impl TextFloatPlanner {
    fn new() -> Self {
        Self {
            next_group: 0,
            open: None,
            prev_float: None,
        }
    }

    /// このブロックの区間が、float の組に入れてよい形か。表・flex・grid・段組み・位置を指定した
    /// 箱・ほかの書字方向の箱・画像や改ページを含むものは入れない。
    fn block_fits(
        chain: &[(u32, std::rc::Rc<ComputedStyle>)],
        path: &[ElemRef],
        from: usize,
        segs: &[Segment],
    ) -> bool {
        if path.iter().any(|e| is_table_part(&e.tag)) {
            return false;
        }
        for (i, (_, st)) in chain.iter().enumerate() {
            if st.position != Position::Static
                || matches!(
                    st.display,
                    Display::Flex
                        | Display::InlineFlex
                        | Display::Grid
                        | Display::InlineGrid
                        | Display::Table
                )
            {
                return false;
            }
            // float の要素と、後ろの箱の要素に `clear` があるときは、並べない。
            if i >= from && st.clear != Clear::None {
                return false;
            }
        }
        segs.iter().all(|seg| {
            matches!(
                seg,
                Segment::Text {
                    container: None,
                    table_row: false,
                    columns: None,
                    writing_override: None,
                    text_float: None,
                    ..
                }
            )
        })
    }

    /// 後ろの箱になる要素の添字。`from` から葉までで、いちばん外の `overflow` が `visible` 以外の要素。
    fn beside_depth(chain: &[(u32, std::rc::Rc<ComputedStyle>)], from: usize) -> Option<usize> {
        (from..chain.len()).find(|&k| {
            let st = &chain[k].1;
            st.overflow_x != "visible" || st.overflow_y != "visible"
        })
    }

    /// `from` 以降の要素（float の要素とその中）に、`padding` か枠があるか。
    fn has_inset(chain: &[(u32, std::rc::Rc<ComputedStyle>)], from: usize, vertical: bool) -> bool {
        chain[from..].iter().any(|(_, st)| {
            let (is, ie, cs, ce) = box_insets(st, vertical);
            is + ie + cs + ce > 0.0
        })
    }

    fn observe(
        &mut self,
        chain: &[(u32, std::rc::Rc<ComputedStyle>)],
        path: &[ElemRef],
        range: std::ops::Range<usize>,
        segments: &mut [Segment],
        cx: TextFloatCx,
    ) {
        let mut float_depths = chain
            .iter()
            .enumerate()
            .filter(|(_, (_, st))| st.float != Float::None)
            .map(|(i, _)| i);
        let first_float = float_depths.next();
        let nested = float_depths.next().is_some();
        let float_here = first_float.filter(|_| !nested);
        let parent_of = |d: usize| if d == 0 { u32::MAX } else { chain[d - 1].0 };
        let prev = self.prev_float;
        self.prev_float = first_float.map(|d| (parent_of(d), chain[d].1.float));

        if let Some(open) = self.open.as_mut() {
            if let Some(beside) = open.beside.as_mut() {
                if float_here.is_none()
                    && !nested
                    && chain.len() > beside.e_depth
                    && chain[beside.e_depth].0 == beside.e_node
                {
                    open.ok &= Self::block_fits(chain, path, open.depth, &segments[range.clone()]);
                    beside.segs.extend(range);
                    return;
                }
            } else if float_here == Some(open.depth) && chain[open.depth].0 == open.f_node {
                open.ok &= Self::block_fits(chain, path, open.depth, &segments[range.clone()]);
                open.own_inset |= Self::has_inset(chain, open.depth, cx.vertical);
                open.float_segs.extend(range);
                return;
            } else if open.ok
                && first_float.is_none()
                && chain.len() > open.depth
                && chain[open.depth].0 != open.f_node
                && chain[..open.depth]
                    .iter()
                    .map(|c| c.0)
                    .eq(open.ancestors.iter().copied())
            {
                if let Some(k) = Self::beside_depth(chain, open.depth) {
                    open.ok &= Self::block_fits(chain, path, open.depth, &segments[range.clone()]);
                    open.beside = Some(BesideTextFloat {
                        e_node: chain[k].0,
                        e_depth: k,
                        segs: range.collect(),
                    });
                    return;
                }
            }
            // この組は、ここで閉じる。
            self.finish(segments, cx);
        }

        let Some(d) = float_here else {
            return;
        };
        let side = chain[d].1.float;
        let continues_same_side = prev.is_some_and(|(p, s)| p == parent_of(d) && s == side);
        let fits = Self::block_fits(chain, path, d, &segments[range.clone()]);
        let st = &chain[d].1;
        let idx = if cx.vertical {
            2
        } else if side == Float::Right {
            3
        } else {
            1
        };
        let margin_px = [
            st.margin_top,
            st.margin_right,
            st.margin_bottom,
            st.margin_left,
        ][idx];
        let gap = if let Some(pct) = st.margin_pct[idx] {
            cx.line_len * pct / 100.0
        } else if st.margin_set[idx] {
            margin_px
        } else {
            cx.font_size * 0.5
        };
        let gap = if gap.is_finite() {
            gap.clamp(0.0, cx.line_len / 4.0)
        } else {
            0.5 * cx.font_size
        };
        self.open = Some(OpenTextFloat {
            group: self.next_group,
            f_node: chain[d].0,
            depth: d,
            ancestors: chain[..d].iter().map(|c| c.0).collect(),
            side,
            css_width: if cx.vertical { st.height } else { st.width },
            gap,
            ok: fits && !continues_same_side,
            own_inset: Self::has_inset(chain, d, cx.vertical),
            float_segs: range.collect(),
            beside: None,
        });
        self.next_group += 1;
    }

    /// 組を閉じる。形がそろっていれば、区間に印を付ける。
    fn finish(&mut self, segments: &mut [Segment], cx: TextFloatCx) {
        let Some(open) = self.open.take() else {
            return;
        };
        #[cfg(test)]
        if TEST_TEXT_FLOAT_OFF.with(|c| c.get()) {
            return;
        }
        let Some(beside) = open.beside else {
            return;
        };
        if !open.ok || open.float_segs.is_empty() || beside.segs.is_empty() {
            return;
        }
        // float の区間と後ろの箱の区間は、切れ目なく続いていなければならない。
        let all: Vec<usize> = open
            .float_segs
            .iter()
            .chain(beside.segs.iter())
            .copied()
            .collect();
        if all.windows(2).any(|w| w[1] != w[0] + 1)
            || all.last().is_some_and(|&i| i >= segments.len())
        {
            return;
        }
        // float の箱の字と項目。字のある箱だけ、小さい箱だけを並べる。
        let mut has_text = false;
        let mut item_count = 0usize;
        let mut max_content = 0.0f32;
        for &i in &open.float_segs {
            let Segment::Text {
                items, box_style, ..
            } = &segments[i]
            else {
                return;
            };
            if let Some(st) = box_style.as_deref() {
                // 余白や枠のある float の箱は、幅の計算を広げないよう並べない。
                // 上の余白だけは、float の要素の外の祖先から来たものに限って許す。後ろの箱の前に
                // 同じ量を足して、float の箱もその分だけ下げる。
                let (is, ie, cs, ce) = box_insets(st, cx.vertical);
                if is + ie + ce > 0.0 || (cs > 0.0 && open.own_inset) {
                    return;
                }
                // 後ろの箱の 1 行目も同じ祖先の余白を足すなら、二重になるので並べない。
                if cs > 0.0 {
                    let beside_cs = match beside.segs.first().map(|&b| &segments[b]) {
                        Some(Segment::Text {
                            box_style: Some(bst),
                            ..
                        }) => box_insets(bst, cx.vertical).2,
                        _ => 0.0,
                    };
                    if beside_cs > 0.0 {
                        return;
                    }
                }
            }
            item_count += items.len();
            if item_count > MAX_TEXT_FLOAT_ITEMS {
                return;
            }
            has_text |= items.iter().any(|it| match it {
                Item::Glyph(g) => !g.annotation,
                Item::Ruby { .. }
                | Item::Tcy { .. }
                | Item::Sideways(_)
                | Item::VerticalRun(_)
                | Item::Warichu { .. }
                | Item::Math { .. } => true,
                _ => false,
            });
            let measured: Vec<Item> = items
                .iter()
                .filter(|it| !matches!(it, Item::Indent(_)))
                .cloned()
                .collect();
            for line in break_lines(&measured, TextAlign::Start, 1.0e6) {
                let len: f32 = line.items.iter().map(|it| it.advance()).sum();
                max_content = max_content.max(len);
            }
        }
        if !has_text {
            return;
        }
        let natural = open.css_width.unwrap_or(max_content);
        if !(natural.is_finite() && natural > 0.0) || natural > cx.line_len - 2.0 * cx.font_size {
            return;
        }
        let width = natural.min(cx.line_len / 2.0);
        for (n, &i) in all.iter().enumerate() {
            if let Segment::Text { text_float, .. } = &mut segments[i] {
                *text_float = Some(Box::new(TextFloatTag {
                    group: open.group,
                    role: if n < open.float_segs.len() {
                        TextFloatRole::Float
                    } else {
                        TextFloatRole::Beside
                    },
                    side: open.side,
                    width,
                    gap: open.gap,
                }));
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn chapter_segments(
    shaper: &mut Shaper,
    chapter: usize,
    blocks: &[Block],
    book: &Book,
    settings: &LayoutSettings,
    css: &StyleSheet,
    resolve_ctx: &ResolveContext,
    font_aliases: &[FontAlias],
    vertical: bool,
    image_cache: &mut HashMap<String, Option<ImageHandle>>,
    svg_fonts: &mut SvgFontCache,
    line: LineExtent,
) -> Vec<Segment> {
    let mut segments = Vec::new();
    // 計算済みスタイルは Rc で共有し、ヒット時のパス複製と構造体複製を避ける。
    let mut style_cache = StyleCache::new();
    let root_default = std::rc::Rc::new(ComputedStyle {
        font_size: resolve_ctx.root_font_size,
        ..ComputedStyle::default()
    });
    // ::first-line / ::first-letter / ::marker はパスごとにキャッシュする。
    // スタイルシートに該当の擬似要素ルールが無ければ解決自体を省く。
    let has_marker = css.has_pseudo("marker");
    let has_first_line = css.has_pseudo("first-line");
    let has_first_letter = css.has_pseudo("first-letter");
    let has_before = css.has_pseudo("before");
    let has_after = css.has_pseudo("after");
    let mut marker_cache: HashMap<Vec<ElemRef>, Option<std::rc::Rc<ComputedStyle>>> =
        HashMap::new();
    let mut first_line_cache: HashMap<Vec<ElemRef>, Option<std::rc::Rc<ComputedStyle>>> =
        HashMap::new();
    let mut first_letter_cache: HashMap<Vec<ElemRef>, Option<std::rc::Rc<ComputedStyle>>> =
        HashMap::new();

    let float_cx = TextFloatCx {
        vertical,
        line_len: line.length,
        font_size: settings.font_size,
    };
    let mut float_planner = TextFloatPlanner::new();
    let mut ol_counter = 0usize;
    let mut prev_container_key: Option<String> = None;
    // CSS counters: name -> stack of values (nested scopes).
    let mut counters: HashMap<String, Vec<i64>> = HashMap::new();
    // 適用済みの要素（スタイルの木の節の番号）。経路を複写して覚えない。
    let mut counter_applied: std::collections::HashSet<u32> = std::collections::HashSet::new();
    // Caption deferred for `caption-side: bottom`.
    let mut deferred_caption: Vec<Segment> = Vec::new();
    for block in blocks {
        // 祖先から要素までの各深さのスタイル（1 回の走査で全部の深さを取る）。
        let chain = resolve_chain(
            &mut style_cache,
            css,
            resolve_ctx,
            &root_default,
            &block.path,
        );
        let block_style = match chain.last() {
            Some((_, st)) => std::rc::Rc::clone(st),
            None => std::rc::Rc::clone(&root_default),
        };
        if block_style.display_none
            || (block_style.visibility_hidden && block_style.visibility_collapse)
        {
            continue;
        }
        let block_segments_start = segments.len();
        if block_style.page_break_before {
            segments.push(Segment::PageBreak(block_style.break_before_parity.clone()));
        }
        // Counter reset/set/increment on ancestors and the block
        // itself, once per element instance.
        for (id, st) in &chain {
            if counter_applied.insert(*id)
                && (!st.counter_reset.is_empty()
                    || !st.counter_set.is_empty()
                    || !st.counter_increment.is_empty())
            {
                apply_counters(st, &mut counters);
            }
        }
        // A deferred bottom caption flushes when the table ends.
        if block.tag != "tr" && block.tag != "caption" && !deferred_caption.is_empty() {
            segments.append(&mut deferred_caption);
        }
        let mut items: Vec<Item> = Vec::new();
        // Default first-line indent: 1em for body text, none for
        // headings, unless CSS sets text-indent (inherited value
        // counts as set when non-zero).
        let indent = if let Some(px) = block_style.text_indent {
            px
        } else if block.is_heading() || block.tag == "tr" || block.tag == "hr" {
            0.0
        } else {
            block_style.font_size
        };
        if indent != 0.0 {
            // Negative text-indent is the hanging-indent form:
            // first line starts before the wrapped lines.
            items.push(Item::Indent(indent));
        }
        if block.tag != "li" {
            ol_counter = 0;
        }
        if block.tag == "li" {
            // List marker (not part of plain text / search).
            let marker_style = if !has_marker {
                None
            } else if let Some(cached) = marker_cache.get(block.path.as_slice()) {
                cached.clone()
            } else {
                let resolved = css
                    .resolve_pseudo_with_parent(&block.path, &block_style, resolve_ctx, "marker")
                    .map(std::rc::Rc::new);
                marker_cache.insert(block.path.clone(), resolved.clone());
                resolved
            };
            let effective: &ComputedStyle = marker_style.as_deref().unwrap_or(block_style.as_ref());
            let run = RunStyle::from_computed(effective, settings, font_aliases);
            let in_ol = block.path.iter().any(|e| e.tag == "ol");
            let marker = if let Some(content) = &effective.content {
                if content != "normal" && content != "none" {
                    generated_content(content, block.path.last(), &counters, css, effective, 0)
                } else {
                    String::new()
                }
            } else if block_style.list_style_image.is_some() {
                // Resolved below as an inline image item; the
                // bullet is only the fallback when the image
                // cannot be decoded.
                "\u{2022} ".to_string()
            } else if let Some(name) = block_style.list_style_type.as_deref() {
                if css.counter_styles.contains_key(name) {
                    ol_counter += 1;
                    let rendered = crate::css::format_counter_named(
                        ol_counter as i64,
                        name,
                        css.counter_styles.get(name),
                    );
                    let suffix = css
                        .counter_styles
                        .get(name)
                        .map(|st| st.suffix.clone())
                        .unwrap_or_else(|| ". ".to_string());
                    format!("{rendered}{suffix}")
                } else {
                    list_marker(Some(name), in_ol, &mut ol_counter)
                }
            } else {
                list_marker(None, in_ol, &mut ol_counter)
            };
            let marker_image = block_style
                .list_style_image
                .as_deref()
                .and_then(|url| resolve_image_url(url, book, image_cache));
            if let Some(image) = marker_image {
                let size = block_style.font_size * 0.9;
                items.push(Item::InlineImage {
                    image,
                    width: size,
                    height: size,
                    advance: size * 1.2,
                    cross: size,
                    lift: None,
                    meta: None,
                });
            } else if vertical && marker.len() > 1 {
                let mut item = shaper.shape_tcy(&marker, block_style.font_size, &run, 0);
                if let Item::Tcy { glyphs, .. } = &mut item {
                    for g in glyphs {
                        g.annotation = true;
                    }
                }
                items.push(item);
            } else {
                for mut g in shaper.shape(&marker, block_style.font_size, vertical, &run, 0) {
                    g.annotation = true;
                    items.push(Item::Glyph(g));
                }
            }
        }

        // Background/border do not inherit in CSS, but a blockquote
        // or note div paints behind its child paragraphs; take the
        // nearest ancestor (including the block itself) that sets
        // each one.
        let mut block_background = None;
        let mut block_border = None;
        let mut block_columns = None;
        let mut block_radius = 0.0f32;
        let mut box_style_rc: Option<std::rc::Rc<ComputedStyle>> = None;
        for depth in 1..=block.path.len() {
            // A rule draws its own border and background as the line.
            if block.tag == "hr" && depth == block.path.len() {
                break;
            }
            let st = std::rc::Rc::clone(&chain[depth - 1].1);
            if st.background_color.is_some() {
                block_background = st.background_color;
            }
            if st.border_width > 0.0 {
                block_border = Some((st.border_width, st.border_color.unwrap_or(st.color)));
            }
            if st.column_count.is_some() || st.column_width.is_some() {
                block_columns = Some((st.column_count, st.column_width, st.column_gap));
            }
            if st.border_radius > 0.0 {
                block_radius = st.border_radius;
            }
            if style_has_box(&st) {
                box_style_rc = Some(st);
            }
        }
        let box_style: Option<Box<ComputedStyle>> =
            box_style_rc.map(|st| Box::new((*st).clone())).or_else(|| {
                (block.tag != "hr" && style_has_box(&block_style))
                    .then(|| Box::new((*block_style).clone()))
            });
        let first_line_style = if !has_first_line {
            None
        } else if let Some(cached) = first_line_cache.get(block.path.as_slice()) {
            cached.as_deref().cloned().map(Box::new)
        } else {
            let resolved = css
                .resolve_pseudo_with_parent(&block.path, &block_style, resolve_ctx, "first-line")
                .map(std::rc::Rc::new);
            first_line_cache.insert(block.path.clone(), resolved.clone());
            resolved.as_deref().cloned().map(Box::new)
        };
        let first_letter_cached = if !has_first_letter {
            None
        } else if let Some(cached) = first_letter_cache.get(block.path.as_slice()) {
            cached.clone()
        } else {
            let resolved = css
                .resolve_pseudo_with_parent(&block.path, &block_style, resolve_ctx, "first-letter")
                .map(std::rc::Rc::new);
            first_letter_cache.insert(block.path.clone(), resolved.clone());
            resolved
        };
        let first_letter_style = first_letter_cached.as_deref().cloned().or_else(|| {
            // `initial-letter: N` without ::first-letter:
            // enlarge the first character to N lines
            // (drop-cap wrapping of following lines is
            // approximated by the inline enlargement).
            block_style.initial_letter.map(|lines| {
                let mut st = (*block_style).clone();
                st.font_size = (st.font_size * lines).min(st.font_size * 4.0);
                st
            })
        });
        // Block-direction margins for this writing mode; applied
        // once per block (first flush carries `before`, the
        // final flush carries `after` via the segment order).
        let (margin_before, margin_after) = if block.tag == "tr" {
            (0.0, 0.0)
        } else if vertical {
            (block_style.margin_right, block_style.margin_left)
        } else {
            (block_style.margin_top, block_style.margin_bottom)
        };
        // Flex/grid membership: deepest ancestor (or the block
        // itself, for anonymous text) with display:flex/grid.
        let container_tag: Option<Box<ContainerTag>> = {
            let mut found = None;
            for depth in 1..=block.path.len() {
                let st = std::rc::Rc::clone(&chain[depth - 1].1);
                if matches!(
                    st.display,
                    Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
                ) {
                    let key = container_key_for(chapter, &block.path[..depth]);
                    let item = if depth < block.path.len() {
                        (*chain[depth].1).clone()
                    } else {
                        (*block_style).clone()
                    };
                    let new_item = block.path.len() <= depth + 1
                        || prev_container_key.as_deref() != Some(key.as_str());
                    found = Some(Box::new(ContainerTag {
                        key,
                        container: (*st).clone(),
                        item,
                        new_item,
                    }));
                }
            }
            found
        };
        prev_container_key = container_tag.as_ref().map(|t| t.key.clone());
        // Element-level writing-mode differing from the book flow.
        let writing_override = block_style.writing_mode.as_deref().and_then(|wm| {
            let want_vertical = match wm {
                "vertical-rl" | "vertical-lr" | "sideways-rl" | "sideways-lr" => true,
                "horizontal-tb" => false,
                _ => return None,
            };
            (want_vertical != vertical).then_some(want_vertical)
        });
        let mut flushed = 0usize;
        let mut flush_text = |segments: &mut Vec<Segment>, items: &mut Vec<Item>| {
            // Indent/margin alone (e.g. before a floated image)
            // must not consume a column.
            let meaningful = items.iter().any(|i| {
                matches!(
                    i,
                    Item::Glyph(_)
                        | Item::Ruby { .. }
                        | Item::Tcy { .. }
                        | Item::Sideways(_)
                        | Item::VerticalRun(_)
                        | Item::Warichu { .. }
                        | Item::CellEnd { .. }
                        | Item::Rule { .. }
                )
            });
            if meaningful {
                segments.push(Segment::Text {
                    items: std::mem::take(items),
                    align: if block_style.direction_rtl {
                        // RTL: inline start is the right edge
                        // (horizontal) / bottom (vertical-rl is
                        // already right-to-left across columns;
                        // within a column start stays top).
                        match block_style.text_align {
                            TextAlign::Start if !vertical => TextAlign::End,
                            TextAlign::End if !vertical => TextAlign::Start,
                            other => other,
                        }
                    } else {
                        block_style.text_align
                    },
                    chapter,
                    background: block_background,
                    border: block_border,
                    table_row: block.tag == "tr",
                    clear: block_style.clear,
                    columns: if block_style.column_span_all {
                        None
                    } else {
                        block_columns
                    },
                    hanging: block_style.inline_start_indent,
                    block_before: if flushed == 0 {
                        margin_before.clamp(0.0, 10_000.0)
                    } else {
                        0.0
                    },
                    block_after: margin_after.clamp(0.0, 10_000.0),
                    heading: block.is_heading(),
                    radius: block_radius,
                    break_inside_avoid: block_style.break_inside_avoid,
                    orphans: block_style.orphans,
                    widows: block_style.widows,
                    container: container_tag.clone().map(|mut tag| {
                        if flushed > 0 {
                            tag.new_item = false;
                        }
                        tag
                    }),
                    writing_override,
                    box_style: box_style.clone(),
                    first_line: first_line_style.clone(),
                    text_float: None,
                });
                flushed += 1;
            }
        };

        // ::before generated content.
        if has_before {
            if let Some(before) =
                css.resolve_pseudo_with_parent(&block.path, &block_style, resolve_ctx, "before")
            {
                if let Some(content) = &before.content {
                    if content != "normal" && content != "none" {
                        let text = generated_content(
                            content,
                            block.path.last(),
                            &counters,
                            css,
                            &before,
                            0,
                        );
                        if !text.is_empty() {
                            let mut run = RunStyle::from_computed(&before, settings, font_aliases);
                            run.annotation = true;
                            if vertical {
                                push_vertical_text(
                                    shaper,
                                    &text,
                                    before.font_size,
                                    &run,
                                    0,
                                    &mut items,
                                );
                            } else {
                                push_horizontal_text(
                                    shaper,
                                    &text,
                                    before.font_size,
                                    &run,
                                    0,
                                    &mut items,
                                );
                            }
                        }
                    }
                }
            }
        }
        // `content` on the element itself replaces its children.
        let content_replacement = block_style.content.as_ref().and_then(|content| {
            if content != "normal" && content != "none" {
                Some(generated_content(
                    content,
                    block.path.last(),
                    &counters,
                    css,
                    &block_style,
                    0,
                ))
            } else {
                None
            }
        });
        let q_depth = 0usize;
        let mut first_letter_done = false;
        let mut inline_before_seen: std::collections::HashSet<Vec<ElemRef>> =
            std::collections::HashSet::new();
        if let Some(text) = &content_replacement {
            if !text.is_empty() {
                let run = RunStyle::from_computed(&block_style, settings, font_aliases);
                if vertical {
                    push_vertical_text(shaper, text, block_style.font_size, &run, 0, &mut items);
                } else {
                    push_horizontal_text(shaper, text, block_style.font_size, &run, 0, &mut items);
                }
            }
        }
        // 空白の処理を、同じブロックの前の本文から引き継ぐ（行の初めは空白を消す）。
        let mut ws_carry = whitespace::Carry::LINE_START;
        // 1 つのブロックが作る項目の数にも、表示項目の上限と同じ値を置く（組版の呼び出し全体の
        // 上限は、ブロックの間でしか調べないので、1 つの段落の中では効かない）。
        let block_item_limit = max_display_items();
        // 文字のある段落の中の小さい画像は、行の中に置く。
        let block_has_text = block.inlines.iter().any(|i| match i {
            Inline::Text { text, .. } => !text.trim().is_empty(),
            Inline::Ruby { .. } | Inline::Math { .. } => true,
            _ => false,
        });
        for (inline_index, inline) in block.inlines.iter().enumerate() {
            ws_carry_update(&mut ws_carry, inline);
            if content_replacement.is_some() {
                break;
            }
            if items.len() >= block_item_limit {
                note_cut(LayoutCeiling::BlockItems(block_item_limit));
                break;
            }
            // `<hr>`: 前までの本文を 1 つの区間にして、罫線だけの区間を足す。
            if crate::html::is_rule_mark(inline) {
                ws_carry = whitespace::Carry::LINE_START;
                if let Inline::Text { ctx, .. } = inline {
                    let rule_style = resolve_cached(
                        &mut style_cache,
                        css,
                        resolve_ctx,
                        &root_default,
                        &ctx.path,
                    );
                    if !(rule_style.display_none || rule_style.visibility_hidden) {
                        flush_text(&mut segments, &mut items);
                        items.extend(rule_item(&rule_style, settings, font_aliases, vertical));
                        items.push(Item::Break);
                        flush_text(&mut segments, &mut items);
                    }
                }
                continue;
            }
            match inline {
                Inline::Text {
                    text,
                    ctx,
                    char_offset,
                } => {
                    // 項目は 1 文字に 1 つ以上できるので、残りの項目の数より長い本文は、
                    // その長さ（バイト）で切る。
                    let keep = text.floor_char_boundary(block_item_limit - items.len());
                    if keep < text.len() {
                        note_cut(LayoutCeiling::BlockItems(block_item_limit));
                    }
                    let text = &text[..keep];
                    let style = resolve_cached(
                        &mut style_cache,
                        css,
                        resolve_ctx,
                        &root_default,
                        &ctx.path,
                    );
                    if style.display_none || (style.visibility_hidden && style.visibility_collapse)
                    {
                        continue;
                    }
                    let mut run = RunStyle::from_computed(&style, settings, font_aliases);
                    if style.visibility_hidden {
                        // visibility:hidden keeps its box: shape
                        // normally but paint nothing.
                        run.color[3] = 0;
                        run.background = None;
                        run.underline = false;
                        run.overline = false;
                        run.line_through = false;
                    }
                    if ctx.path == block.path {
                        // Block background paints as a box; the
                        // inline run must not paint it again
                        // behind each glyph.
                        run.background = None;
                    }
                    run.link = ctx.link.as_deref().map(Arc::from);
                    // Inline element ::before (once per element).
                    if has_before
                        && ctx.path.len() > block.path.len()
                        && !inline_before_seen.contains(ctx.path.as_slice())
                    {
                        inline_before_seen.insert(ctx.path.clone());
                        if let Some(before) =
                            css.resolve_pseudo_with_parent(&ctx.path, &style, resolve_ctx, "before")
                        {
                            if let Some(content) = &before.content {
                                if content != "normal" && content != "none" {
                                    let gen = generated_content(
                                        content,
                                        ctx.path.last(),
                                        &counters,
                                        css,
                                        &before,
                                        q_depth,
                                    );
                                    if !gen.is_empty() {
                                        let brun = RunStyle::from_computed(
                                            &before,
                                            settings,
                                            font_aliases,
                                        );
                                        if vertical {
                                            push_vertical_text(
                                                shaper,
                                                &gen,
                                                before.font_size,
                                                &brun,
                                                *char_offset,
                                                &mut items,
                                            );
                                        } else {
                                            push_horizontal_text(
                                                shaper,
                                                &gen,
                                                before.font_size,
                                                &brun,
                                                *char_offset,
                                                &mut items,
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                    // The EPUB parser inserts 「」 for <q>; when
                    // CSS `quotes` is set, substitute by depth.
                    let text_owned;
                    let text = if (text == "\u{300c}" || text == "\u{300d}")
                        && !style.quotes.is_empty()
                        && ctx.path.iter().any(|e| e.tag == "q")
                    {
                        // Parser-inserted opening marks carry
                        // one extra q on the path.
                        let depth = ctx.path.iter().filter(|e| e.tag == "q").count();
                        let depth = if text == "\u{300c}" {
                            depth.saturating_sub(1).max(1)
                        } else {
                            depth.max(1)
                        };
                        let pair = &style.quotes[(depth - 1).min(style.quotes.len() - 1)];
                        text_owned = if text == "\u{300c}" {
                            pair.0.clone()
                        } else {
                            pair.1.clone()
                        };
                        &text_owned
                    } else {
                        text
                    };
                    let pre = matches!(
                        style.white_space,
                        crate::css::WhiteSpace::Pre | crate::css::WhiteSpace::PreWrap
                    );
                    let tab_width = (style.tab_size.round() as usize).clamp(1, 32);
                    let next_hint = next_text_char(&block.inlines[inline_index + 1..]);
                    // 改行・タブ・続いた空白は CSS Text 3 の決まりで処理する。
                    // 文字位置の数え方は変えず、取り除いた字の分は位置の隙間にする。
                    let ws_runs: Vec<whitespace::Run> = if pre {
                        let raw = text.replace('\t', &" ".repeat(tab_width));
                        ws_carry = whitespace::Carry {
                            at_space: false,
                            prev: raw.chars().last(),
                        };
                        vec![whitespace::Run {
                            text: raw,
                            offset: 0,
                            synth_tail: false,
                        }]
                    } else {
                        let mode = if style.white_space == crate::css::WhiteSpace::PreLine {
                            whitespace::Mode::PreLine
                        } else {
                            whitespace::Mode::Collapse
                        };
                        whitespace::process(text, mode, tab_width, &mut ws_carry, next_hint)
                    };
                    for ws_run in ws_runs {
                        let raw = if style.white_space == crate::css::WhiteSpace::Nowrap {
                            ws_run.text.replace(' ', "\u{00a0}")
                        } else {
                            ws_run.text.clone()
                        };
                        let char_offset = &(*char_offset + ws_run.offset);
                        let items_before = items.len();
                        let t = apply_text_transform(&raw, &style);
                        #[allow(clippy::unnecessary_unwrap)]
                        if !first_letter_done
                            && first_letter_style.is_some()
                            && t.chars().next().is_some_and(|c| !c.is_whitespace())
                        {
                            let fl = first_letter_style.as_ref().expect("checked");
                            first_letter_done = true;
                            let fl_run = RunStyle::from_computed(fl, settings, font_aliases);
                            let first: String = t.chars().take(1).collect();
                            let rest: String = t.chars().skip(1).collect();
                            if vertical {
                                push_vertical_text(
                                    shaper,
                                    &first,
                                    fl.font_size,
                                    &fl_run,
                                    *char_offset,
                                    &mut items,
                                );
                                push_vertical_text(
                                    shaper,
                                    &rest,
                                    style.font_size,
                                    &run,
                                    *char_offset + 1,
                                    &mut items,
                                );
                            } else {
                                push_horizontal_text(
                                    shaper,
                                    &first,
                                    fl.font_size,
                                    &fl_run,
                                    *char_offset,
                                    &mut items,
                                );
                                push_horizontal_text(
                                    shaper,
                                    &rest,
                                    style.font_size,
                                    &run,
                                    *char_offset + 1,
                                    &mut items,
                                );
                            }
                        } else if ctx.has_class("warichu") {
                            // 割注 has no standard CSS property; EPUBs mark
                            // it with class="warichu" by convention.
                            let glyphs = shaper.shape(
                                &t,
                                style.font_size * 0.5,
                                vertical,
                                &run,
                                *char_offset,
                            );
                            let mid = glyphs.len().div_ceil(2);
                            let (first, second) = glyphs.split_at(mid);
                            items.push(Item::Warichu {
                                rows: [first.to_vec(), second.to_vec()],
                                size: style.font_size,
                            });
                        } else if vertical
                            && style.text_combine_upright
                            && tcy_applies(&t, style.text_combine_max_digits)
                        {
                            items.push(shaper.shape_tcy(&t, style.font_size, &run, *char_offset));
                        } else if style.writing_mode.as_deref().is_some_and(|wm| {
                            matches!(
                                wm,
                                "vertical-rl" | "vertical-lr" | "sideways-rl" | "sideways-lr"
                            ) != vertical
                        }) {
                            // Inline writing-mode switch.
                            if vertical {
                                // Horizontal span in vertical text:
                                // sideways run.
                                items.push(Item::Sideways(shaper.shape(
                                    &t,
                                    style.font_size,
                                    false,
                                    &run,
                                    *char_offset,
                                )));
                            } else {
                                items.push(Item::VerticalRun(shaper.shape(
                                    &t,
                                    style.font_size,
                                    true,
                                    &run,
                                    *char_offset,
                                )));
                            }
                        } else if style.small_caps {
                            // Small capitals: originally-lowercase
                            // letters become capitals at 80% size
                            // (all-small-caps also shrinks capitals).
                            let mut offset = *char_offset;
                            let mut run_text = String::new();
                            let mut run_small: Option<bool> = None;
                            let flush =
                                |shaper: &mut Shaper,
                                 text: &mut String,
                                 small: bool,
                                 offset: usize,
                                 items: &mut Vec<Item>| {
                                    if text.is_empty() {
                                        return;
                                    }
                                    let size = if small {
                                        style.font_size * 0.8
                                    } else {
                                        style.font_size
                                    };
                                    let upper = text.to_uppercase();
                                    if vertical {
                                        push_vertical_text(
                                            shaper, &upper, size, &run, offset, items,
                                        );
                                    } else {
                                        push_horizontal_text(
                                            shaper, &upper, size, &run, offset, items,
                                        );
                                    }
                                    text.clear();
                                };
                            for c in t.chars() {
                                let small =
                                    c.is_lowercase() || (style.all_small_caps && c.is_uppercase());
                                if run_small == Some(small) {
                                    run_text.push(c);
                                } else {
                                    if let Some(prev) = run_small {
                                        let len = run_text.chars().count();
                                        flush(shaper, &mut run_text, prev, offset, &mut items);
                                        offset += len;
                                    }
                                    run_small = Some(small);
                                    run_text.push(c);
                                }
                            }
                            if let Some(prev) = run_small {
                                flush(shaper, &mut run_text, prev, offset, &mut items);
                            }
                        } else if vertical {
                            push_vertical_text(
                                shaper,
                                &t,
                                style.font_size,
                                &run,
                                *char_offset,
                                &mut items,
                            );
                        } else {
                            push_horizontal_text(
                                shaper,
                                &t,
                                style.font_size,
                                &run,
                                *char_offset,
                                &mut items,
                            );
                        }
                        if ws_run.synth_tail && !vertical {
                            // 改行やタブから足した空白は、本文の位置を持たない。
                            if let Some(Item::Glyph(g)) = items[items_before..].last_mut() {
                                if g.ch == ' ' || g.ch == '\u{00a0}' {
                                    g.char_len = 0;
                                }
                            }
                        }
                    }
                }
                Inline::Ruby {
                    base,
                    rt,
                    ctx,
                    char_offset,
                } => {
                    let style = resolve_cached(
                        &mut style_cache,
                        css,
                        resolve_ctx,
                        &root_default,
                        &ctx.path,
                    );
                    let mut run = RunStyle::from_computed(&style, settings, font_aliases);
                    run.link = ctx.link.as_deref().map(Arc::from);
                    let mut rt_glyphs = if settings.ruby_visible {
                        shaper.shape(
                            rt,
                            style.font_size * settings.ruby_scale,
                            vertical,
                            &run,
                            *char_offset,
                        )
                    } else {
                        Vec::new()
                    };
                    for g in &mut rt_glyphs {
                        g.annotation = true;
                    }
                    items.push(Item::Ruby {
                        base: shaper.shape(base, style.font_size, vertical, &run, *char_offset),
                        rt: rt_glyphs,
                        left: style.ruby_under,
                        overhang: style.ruby_overhang != "none",
                    });
                }
                Inline::Math {
                    markup,
                    text,
                    ctx,
                    char_offset,
                } => {
                    let style = resolve_cached(
                        &mut style_cache,
                        css,
                        resolve_ctx,
                        &root_default,
                        &ctx.path,
                    );
                    let mut run = RunStyle::from_computed(&style, settings, font_aliases);
                    run.link = ctx.link.as_deref().map(Arc::from);
                    let max_width =
                        (settings.page_width - settings.margin * 2.0).max(style.font_size);
                    match math_item(
                        markup,
                        style.font_size,
                        vertical,
                        max_width,
                        shaper,
                        &run,
                        *char_offset,
                    ) {
                        Some(item) => items.push(item),
                        None => {
                            // Markup produced nothing typesettable:
                            // keep the flattened text.
                            if vertical {
                                push_vertical_text(
                                    shaper,
                                    text,
                                    style.font_size,
                                    &run,
                                    *char_offset,
                                    &mut items,
                                );
                            } else {
                                push_horizontal_text(
                                    shaper,
                                    text,
                                    style.font_size,
                                    &run,
                                    *char_offset,
                                    &mut items,
                                );
                            }
                        }
                    }
                }
                Inline::Image { .. } | Inline::Svg { .. } => {
                    let (src, alt, ctx) = match inline {
                        Inline::Image { src, alt, ctx, .. } => (src, alt.clone(), ctx),
                        Inline::Svg { markup, ctx, .. } => (markup, String::new(), ctx),
                        _ => unreachable!(),
                    };
                    let is_svg_markup = matches!(inline, Inline::Svg { .. });
                    let chapter_href = book
                        .chapters
                        .get(chapter)
                        .map(|c| c.href.as_str())
                        .unwrap_or_default();
                    let cache_key = if is_svg_markup {
                        use std::hash::{Hash, Hasher};
                        let mut hasher = std::collections::hash_map::DefaultHasher::new();
                        // 中の `<image>` の参照は章の場所が基準なので、章の名前もキーに入れる。
                        chapter_href.hash(&mut hasher);
                        src.hash(&mut hasher);
                        format!("inline-svg:{:x}", hasher.finish())
                    } else {
                        src.clone()
                    };
                    if !image_cache.contains_key(&cache_key) {
                        let bytes: Option<&[u8]> = if is_svg_markup {
                            Some(src.as_bytes())
                        } else {
                            book.images.get(src).map(|b| &b[..])
                        };
                        let decoded = bytes.and_then(|b| {
                            if cfg!(feature = "svg") && svg_has_text(b) {
                                let mut families = svg_font_families(b);
                                families.insert(settings.font_family.to_ascii_lowercase());
                                let (bold, italic) = svg_font_emphasis(b);
                                let known = svg_fonts
                                    .as_ref()
                                    .map(|(_, known, kb, ki)| {
                                        families.is_subset(known)
                                            && (!bold || *kb)
                                            && (!italic || *ki)
                                    })
                                    .unwrap_or(false);
                                if !known {
                                    let (mut all, kb, ki) = svg_fonts
                                        .take()
                                        .map(|(_, known, kb, ki)| (known, kb, ki))
                                        .unwrap_or_default();
                                    all.extend(families);
                                    let (bold, italic) = (bold || kb, italic || ki);
                                    let db = build_svg_font_db(
                                        shaper.fs,
                                        font_aliases,
                                        &all,
                                        bold,
                                        italic,
                                    );
                                    *svg_fonts = Some((db, all, bold, italic));
                                }
                            }
                            let fonts = svg_fonts.as_ref().map(|(db, ..)| db);
                            if is_svg_markup {
                                decode_inline_svg(
                                    b,
                                    fonts,
                                    &SvgBookImages {
                                        images: &book.images,
                                        chapter_href,
                                    },
                                )
                            } else {
                                decode_image(b, fonts)
                            }
                        });
                        image_cache.insert(cache_key.clone(), decoded);
                    }
                    let decoded = image_cache.get(&cache_key).cloned().flatten();
                    if let Some(img) = decoded {
                        let img_style = resolve_cached(
                            &mut style_cache,
                            css,
                            resolve_ctx,
                            &root_default,
                            &ctx.path,
                        );
                        let float = if img_style.float != Float::None {
                            img_style.float
                        } else {
                            block_style.float
                        };
                        let in_line = (block_has_text && !is_svg_markup && float == Float::None)
                            .then(|| small_inline_image(&img, &img_style, vertical, line))
                            .flatten();
                        if let Some((width, height, rise)) = in_line {
                            items.push(Item::InlineImage {
                                image: img,
                                width,
                                height,
                                advance: if vertical { height } else { width },
                                cross: if vertical { width } else { height },
                                lift: Some(rise),
                                meta: Some(Box::new(ImageMeta {
                                    href: Some(src.clone()),
                                    alt,
                                    crop: None,
                                })),
                            });
                            continue;
                        }
                        flush_text(&mut segments, &mut items);
                        segments.push(Segment::Image {
                            image: img,
                            chapter,
                            char_offset: inline.char_offset(),
                            float,
                            width: img_style.width,
                            height: img_style.height,
                            href: if is_svg_markup {
                                None
                            } else {
                                Some(src.clone())
                            },
                            alt,
                            object_fit: img_style.object_fit.clone(),
                            object_position: img_style.object_position,
                            container: container_tag.clone(),
                            style: Some(Box::new((*img_style).clone())),
                        });
                    }
                }
                Inline::Break { .. } => items.push(Item::Break),
                Inline::CellEnd { ctx, .. } => {
                    let style = resolve_cached(
                        &mut style_cache,
                        css,
                        resolve_ctx,
                        &root_default,
                        &ctx.path,
                    );
                    let cell_elem = ctx.path.last();
                    items.push(Item::CellEnd {
                        width: style.width,
                        min_width: style.min_width,
                        max_width: style.max_width,
                        colspan: cell_elem.map(|e| e.colspan).unwrap_or(1),
                        rowspan: cell_elem.map(|e| e.rowspan).unwrap_or(1),
                        background: style.background_color.map(|mut c| {
                            c[3] = (f32::from(c[3]) * style.opacity.clamp(0.0, 1.0)) as u8;
                            c
                        }),
                        border: if style.border_width > 0.0 {
                            Some((
                                style.border_width,
                                style.border_color.unwrap_or(style.color),
                            ))
                        } else {
                            None
                        },
                        padding: style.padding,
                    });
                }
            }
        }
        // ::after generated content.
        if has_after {
            if let Some(after) =
                css.resolve_pseudo_with_parent(&block.path, &block_style, resolve_ctx, "after")
            {
                if let Some(content) = &after.content {
                    if content != "normal" && content != "none" {
                        let text = generated_content(
                            content,
                            block.path.last(),
                            &counters,
                            css,
                            &after,
                            0,
                        );
                        if !text.is_empty() {
                            let mut run = RunStyle::from_computed(&after, settings, font_aliases);
                            run.annotation = true;
                            if vertical {
                                push_vertical_text(
                                    shaper,
                                    &text,
                                    after.font_size,
                                    &run,
                                    0,
                                    &mut items,
                                );
                            } else {
                                push_horizontal_text(
                                    shaper,
                                    &text,
                                    after.font_size,
                                    &run,
                                    0,
                                    &mut items,
                                );
                            }
                        }
                    }
                }
            }
        }
        items.push(Item::Break);
        if block.tag == "caption" && block_style.caption_side == "bottom" {
            flush_text(&mut deferred_caption, &mut items);
        } else {
            flush_text(&mut segments, &mut items);
        }
        if block_style.page_break_after {
            segments.push(Segment::PageBreak(block_style.break_after_parity.clone()));
        }
        float_planner.observe(
            &chain,
            &block.path,
            block_segments_start..segments.len(),
            &mut segments,
            float_cx,
        );
    }
    float_planner.finish(&mut segments, float_cx);
    segments.append(&mut deferred_caption);
    segments
}

/// The rule an `<hr>` draws, from its computed style: the widest border
/// side, else a background of the element's own thickness (`border: 0;
/// height: 2px; background: …`). `None` when the style draws nothing
/// (`border: none`, `display: none` is dropped earlier). The colour is the
/// border's, or the text colour when the border sets none; the reader's
/// theme colour replaces both when it overrides the book's colours.
fn rule_item(
    style: &ComputedStyle,
    settings: &LayoutSettings,
    font_aliases: &[FontAlias],
    vertical: bool,
) -> Option<Item> {
    let text = RunStyle::from_computed(style, settings, font_aliases).color;
    let theme = settings.override_css_color && settings.text_color.is_some();
    let with_opacity = |mut c: [u8; 4]| {
        c[3] = (f32::from(c[3]) * style.opacity.clamp(0.0, 1.0)) as u8;
        c
    };
    let mut best: Option<(f32, [u8; 4])> = None;
    for side in 0..4 {
        let width = style.border_widths[side];
        if width <= 0.0
            || matches!(
                style.border_styles[side].as_deref(),
                Some("none" | "hidden")
            )
        {
            continue;
        }
        if best.is_some_and(|(w, _)| w >= width) {
            continue;
        }
        let color = match style.border_colors[side].or(style.border_color) {
            Some(c) if !theme => with_opacity(c),
            _ => text,
        };
        best = Some((width, color));
    }
    let (across, along) = if vertical {
        (style.width, style.height)
    } else {
        (style.height, style.width)
    };
    if best.is_none() {
        if let (Some(bg), Some(thickness)) = (style.background_color, across) {
            if thickness > 0.0 {
                best = Some((thickness, if theme { text } else { with_opacity(bg) }));
            }
        }
    }
    let (thickness, color) = best?;
    Some(Item::Rule {
        thickness: thickness.min(settings.font_size * 4.0),
        color,
        length: along.filter(|l| *l > 0.0),
    })
}

struct Line {
    items: Vec<Item>,
    /// True for the last line of a block (justify does not stretch it).
    ends_paragraph: bool,
    align: TextAlign,
}

/// Incremental line breaker: yields one column/row at a time so the
/// caller can vary `max_len` per line (float wrap-around).
struct LineBreaker<'a> {
    items: &'a [Item],
    pos: usize,
    carry: Vec<Item>,
    align: TextAlign,
    pending_align: Option<TextAlign>,
    /// `line-break`: strict / loose / anywhere.
    line_break: String,
    /// `hanging-punctuation`: allow punctuation to hang.
    hanging: bool,
    /// `text-align-last`.
    align_last: Option<TextAlign>,
    /// `white-space: nowrap` / `pre`: no soft breaks.
    nowrap: bool,
}

/// Drop trailing space items from a finished line (they would
/// otherwise eat into the justification slack).
fn trim_trailing_spaces(line: &mut Vec<Item>) {
    while match line.last() {
        Some(Item::Space(_)) => true,
        Some(Item::Glyph(g)) => g.ch == ' ',
        _ => false,
    } {
        line.pop();
    }
}

impl<'a> LineBreaker<'a> {
    fn new(items: &'a [Item]) -> Self {
        Self::with_align(items, TextAlign::Start)
    }

    fn with_align(items: &'a [Item], align: TextAlign) -> Self {
        Self {
            items,
            pos: 0,
            carry: Vec::new(),
            align,
            pending_align: None,
            line_break: "normal".to_string(),
            hanging: false,
            align_last: None,
            nowrap: false,
        }
    }

    fn with_style(items: &'a [Item], align: TextAlign, style: Option<&ComputedStyle>) -> Self {
        let mut breaker = Self::with_align(items, align);
        if let Some(style) = style {
            breaker.line_break = style.line_break.clone();
            breaker.hanging = style.hanging_punctuation;
            breaker.align_last = style.text_align_last;
            breaker.nowrap = matches!(
                style.white_space,
                crate::css::WhiteSpace::Nowrap | crate::css::WhiteSpace::Pre
            ) || style.text_wrap == "nowrap";
        }
        breaker
    }

    fn finish(&mut self, items: Vec<Item>, ends_paragraph: bool) -> Line {
        let align = if ends_paragraph {
            self.align_last.unwrap_or(self.align)
        } else {
            self.align
        };
        let line = Line {
            items,
            ends_paragraph,
            align,
        };
        if let Some(next) = self.pending_align.take() {
            self.align = next;
        }
        line
    }

    fn next_line(&mut self, max_len: f32) -> Option<Line> {
        let mut line: Vec<Item> = std::mem::take(&mut self.carry);
        let mut used: f32 = line.iter().map(|i| i.advance()).sum();
        while self.pos < self.items.len() {
            let item = &self.items[self.pos];
            match item {
                Item::AlignChange(next) => {
                    let next = *next;
                    self.pos += 1;
                    if line
                        .iter()
                        .all(|i| matches!(i, Item::Indent(_) | Item::Space(_)))
                    {
                        self.align = next;
                    } else {
                        self.pending_align = Some(next);
                    }
                    continue;
                }
                Item::Break => {
                    self.pos += 1;
                    if !line.is_empty() {
                        return Some(self.finish(line, true));
                    }
                    continue;
                }
                Item::Space(_) if line.is_empty() => {
                    self.pos += 1;
                    continue;
                }
                Item::Glyph(g)
                    if g.ch == ' '
                        && line
                            .iter()
                            .all(|i| matches!(i, Item::Indent(_) | Item::Space(_))) =>
                {
                    self.pos += 1;
                    continue;
                }
                _ => {}
            }
            let adv = item.advance();
            if !self.nowrap && used + adv > max_len && !line.is_empty() {
                // Hyphenation: the current item is the next chunk
                // of a long word already partly on this line. Break
                // at the last hyphen point that fits when the line
                // is at least half full (otherwise moving the whole
                // word reads better), or whenever the chunk alone
                // is wider than the line.
                if matches!(item, Item::Sideways(_)) {
                    if let Some(idx) = line
                        .iter()
                        .rposition(|i| matches!(i, Item::Hyphen { active: false, .. }))
                    {
                        let prefix: f32 = line[..idx].iter().map(|i| i.advance()).sum();
                        let hyphen_adv = match &line[idx] {
                            Item::Hyphen { glyph, .. } => glyph.advance,
                            _ => 0.0,
                        };
                        let tail_is_word = line[idx + 1..]
                            .iter()
                            .all(|i| matches!(i, Item::Sideways(_) | Item::Hyphen { .. }));
                        if tail_is_word
                            && prefix + hyphen_adv <= max_len
                            && (prefix >= max_len * 0.5 || adv > max_len * 0.9)
                        {
                            let tail: Vec<Item> = line.drain(idx + 1..).collect();
                            if let Item::Hyphen { active, .. } = &mut line[idx] {
                                *active = true;
                            }
                            self.carry = tail;
                            return Some(self.finish(line, false));
                        }
                    }
                }
                // Ruby base longer than the remaining space:
                // split base and reading proportionally across
                // the line break instead of pushing the whole
                // ruby to the next line (or overflowing).
                if let Item::Ruby {
                    base,
                    rt,
                    left,
                    overhang,
                } = item
                {
                    if base.len() >= 2 {
                        let mut fit = 0usize;
                        let mut acc = used;
                        while fit < base.len() && acc + base[fit].advance <= max_len {
                            acc += base[fit].advance;
                            fit += 1;
                        }
                        if fit >= 1 && fit < base.len() {
                            let rt_fit = (rt.len() * fit + base.len() / 2) / base.len();
                            let head = Item::Ruby {
                                base: base[..fit].to_vec(),
                                rt: rt[..rt_fit.min(rt.len())].to_vec(),
                                left: *left,
                                overhang: *overhang,
                            };
                            let tail = Item::Ruby {
                                base: base[fit..].to_vec(),
                                rt: rt[rt_fit.min(rt.len())..].to_vec(),
                                left: *left,
                                overhang: *overhang,
                            };
                            line.push(head);
                            self.pos += 1;
                            self.carry = vec![tail];
                            return Some(self.finish(line, false));
                        }
                    }
                }
                let head_char = item.kinsoku_head_char();
                let prohibited = if self.line_break == "loose" {
                    head_prohibited_loose
                } else {
                    head_prohibited
                };
                if head_char.map(prohibited).unwrap_or(false) {
                    // Loose mode breaks before the punctuation
                    // instead of hanging it past the edge; other
                    // modes keep it off the next line head.
                    let overflow = used + adv - max_len;
                    let meaningful = line
                        .iter()
                        .filter(|i| !matches!(i, Item::Indent(_) | Item::Space(_)))
                        .count();
                    let hang = head_char.map(hanging_punctuation).unwrap_or(false)
                        || self.hanging
                        || overflow <= adv * 0.5
                        || meaningful <= 1;
                    if hang {
                        // ぶら下げ / 追い込み: keep this item and
                        // any following head-prohibited run on
                        // this line, past the edge if needed.
                        line.push(item.clone());
                        self.pos += 1;
                        while self.pos < self.items.len()
                            && self.items[self.pos]
                                .kinsoku_head_char()
                                .map(prohibited)
                                .unwrap_or(false)
                        {
                            line.push(self.items[self.pos].clone());
                            self.pos += 1;
                        }
                        return Some(self.finish(line, false));
                    }
                    // 追い出し: move the last meaningful item to
                    // the next line so the prohibited character
                    // does not head it, without overflowing.
                    let mut moved: Vec<Item> = Vec::new();
                    while meaningful - moved.len() > 1 {
                        match line.last() {
                            Some(Item::Indent(_) | Item::Space(_)) => break,
                            Some(_) => moved.push(line.pop().unwrap()),
                            None => break,
                        }
                        // Stop once the line no longer ends with
                        // an end-prohibited character.
                        if !line
                            .last()
                            .and_then(|i| i.kinsoku_tail_char())
                            .map(end_prohibited)
                            .unwrap_or(false)
                        {
                            break;
                        }
                    }
                    moved.reverse();
                    self.carry = moved;
                    trim_trailing_spaces(&mut line);
                    return Some(self.finish(line, false));
                }
                // 行末禁則: opening brackets must not end the
                // line; carry the trailing run over.
                let mut moved: Vec<Item> = Vec::new();
                while line.len() - moved.len() > 1
                    && line
                        .last()
                        .and_then(|i| i.kinsoku_tail_char())
                        .map(end_prohibited)
                        .unwrap_or(false)
                {
                    moved.push(line.pop().unwrap());
                }
                moved.reverse();
                self.carry = moved;
                if matches!(item, Item::Space(_)) {
                    self.pos += 1;
                }
                trim_trailing_spaces(&mut line);
                return Some(self.finish(line, false));
            }
            used += adv;
            line.push(item.clone());
            self.pos += 1;
        }
        trim_trailing_spaces(&mut line);
        if line.is_empty() {
            None
        } else {
            Some(self.finish(line, true))
        }
    }
}

fn placement(g: &Glyph, x: f32, y: f32, cell_w: f32, cell_h: f32, rotate: bool) -> DisplayItem {
    DisplayItem::Glyph(GlyphPlacement {
        font_id: FontId(g.font_id),
        effects: g.effects.clone(),
        x,
        y,
        cell_w,
        cell_h,
        font_size: g.font_size,
        char_offset: g.char_offset,
        z_index: g.z_index,
        color: g.color.into(),
        ch: g.ch,
        flags: GlyphFlags::from_cache_key_flags(g.flags),
        glyph_id: g.glyph_id,
        weight: FontWeight(g.weight.0),
        char_len: g.char_len,
        rotate_cw: rotate,
        annotation: g.annotation,
    })
}

/// Start offset, per-item extra gaps (indexed by item, applied
/// before it) and per-space extra gap for a line under `align`.
/// Justification prefers widening word spaces (Latin text);
/// remaining slack spreads between items, but never after an
/// opening bracket or before closing/head-prohibited
/// punctuation, and never more than half an em per gap, so
/// justified CJK lines stay even instead of opening holes
/// around brackets.
fn align_offsets(line: &Line, max_len: f32, align: TextAlign) -> (f32, Vec<f32>, f32) {
    let len: f32 = line
        .items
        .iter()
        .map(|i| i.advance())
        .sum::<f32>()
        .min(max_len);
    let slack = (max_len - len).max(0.0);
    let zero = vec![0.0; line.items.len()];
    match align {
        TextAlign::Start => (0.0, zero, 0.0),
        TextAlign::End => (slack, zero, 0.0),
        TextAlign::Center => (slack / 2.0, zero, 0.0),
        TextAlign::Justify => {
            if line.ends_paragraph || line.items.len() < 2 || len < max_len * 0.5 {
                (0.0, zero, 0.0)
            } else {
                let spaces = line
                    .items
                    .iter()
                    .filter(|i| matches!(i, Item::Glyph(g) if g.ch == ' '))
                    .count();
                let cap = line_max_font(line).max(1.0);
                let (space_gap, rest) = if spaces > 0 {
                    let space_gap = (slack / spaces as f32).min(cap);
                    (space_gap, slack - space_gap * spaces as f32)
                } else {
                    (0.0, slack)
                };
                // Gap before item i is allowed unless the
                // previous item ends with an opening bracket or
                // this item starts with head-prohibited
                // punctuation.
                let mut gaps = vec![0.0; line.items.len()];
                let mut allowed: Vec<usize> = Vec::new();
                for i in 1..line.items.len() {
                    let prev_open = line.items[i - 1]
                        .kinsoku_tail_char()
                        .map(end_prohibited)
                        .unwrap_or(false);
                    let this_head = line.items[i]
                        .kinsoku_head_char()
                        .map(head_prohibited)
                        .unwrap_or(false);
                    let indent = matches!(line.items[i], Item::Indent(_))
                        || matches!(line.items[i - 1], Item::Indent(_));
                    if !prev_open && !this_head && !indent {
                        allowed.push(i);
                    }
                }
                if !allowed.is_empty() && rest > 0.0 {
                    let each = (rest / allowed.len() as f32).min(cap * 0.5);
                    for i in allowed {
                        gaps[i] = each;
                    }
                }
                (0.0, gaps, space_gap)
            }
        }
    }
}

/// Largest base font size in a line (ruby readings and emphasis
/// marks excluded; warichu counts at its full size).
fn line_max_font(line: &Line) -> f32 {
    fn glyph_max(glyphs: &[Glyph]) -> f32 {
        glyphs.iter().map(|g| g.font_size).fold(0.0, f32::max)
    }
    line.items
        .iter()
        .map(|item| match item {
            Item::Glyph(g) => g.font_size,
            Item::Ruby { base, .. } => glyph_max(base),
            Item::Tcy { glyphs, cell } => glyph_max(glyphs).max(*cell),
            Item::Sideways(glyphs) => glyph_max(glyphs),
            Item::VerticalRun(glyphs) => glyph_max(glyphs),
            Item::Warichu { size, .. } => *size,
            // Cross size converted back through the 1.35 factor
            // in line_cross_advance.
            Item::Math { cross, .. } => cross / 1.35,
            // `line_cross_advance` multiplies by 1.35 again; the image takes its own extent.
            Item::InlineImage { cross, .. } => *cross / 1.35,
            _ => 0.0,
        })
        .fold(0.0, f32::max)
}

/// Cross-axis advance for one column/row: the normal pitch, widened
/// when the line carries larger type (headings) so its glyphs do not
/// overlap the neighbouring body columns.
fn line_cross_advance(line: &Line, pitch: f32) -> f32 {
    pitch.max(line_max_font(line) * 1.35)
}

/// Ruby reading step along the base span. Readings shorter
/// than the base spread evenly over it; longer readings may
/// overhang the neighbouring characters by at most half a
/// base character on each side (JIS X 4051 ruby overhang),
/// compressing the step beyond that instead of colliding
/// with the text before/after.
fn ruby_step(span: f32, rt_total: f32, count: usize, base_size: f32, overhang: bool) -> f32 {
    let n = count.max(1) as f32;
    if rt_total <= span || !overhang {
        span / n
    } else {
        (rt_total.min(span + base_size)) / n
    }
}

/// Place a 圏点 mark right of the base glyph (vertical) — the same
/// side as ruby, per Japanese typesetting convention.
fn emit_emphasis_vertical(page: &mut Page, g: &Glyph, x_center: f32, y: f32) {
    if let Some(mark) = g.emphasis() {
        let mx = if g.emphasis_under() {
            x_center - g.font_size / 2.0 - mark.font_size - 2.0
        } else {
            x_center + g.font_size / 2.0 + 2.0
        };
        let my = y + (g.advance - mark.advance) / 2.0;
        page.items
            .push(placement(mark, mx, my, mark.font_size, mark.advance, false));
    }
}

/// Place a 圏点 mark above the base glyph (horizontal).
fn emit_emphasis_horizontal(page: &mut Page, g: &Glyph, x: f32, gy: f32) {
    if let Some(mark) = g.emphasis() {
        let mx = x + (g.advance - mark.advance) / 2.0;
        let my = if g.emphasis_under() {
            gy + g.font_size + 1.0
        } else {
            gy - mark.font_size - 1.0
        };
        page.items
            .push(placement(mark, mx, my, mark.advance, mark.font_size, false));
    }
}

/// Accumulates link hit rectangles (and underlines) for one line,
/// merging consecutive glyphs of the same link into one rectangle.
struct LinkRun {
    href: Arc<str>,
    color: [u8; 4],
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    /// The largest font size in the run; the underline's gap follows it.
    font_size: f32,
}

struct LinkTracker {
    vertical: bool,
    current: Option<LinkRun>,
}

impl LinkTracker {
    fn new(vertical: bool) -> Self {
        Self {
            vertical,
            current: None,
        }
    }

    fn note(&mut self, page: &mut Page, g: &Glyph, x: f32, y: f32, w: f32, h: f32) {
        let Some(href) = g.link() else {
            self.flush(page);
            return;
        };
        match &mut self.current {
            Some(run) if &run.href == href => {
                run.x0 = run.x0.min(x);
                run.y0 = run.y0.min(y);
                run.x1 = run.x1.max(x + w);
                run.y1 = run.y1.max(y + h);
                run.font_size = run.font_size.max(g.font_size);
            }
            _ => {
                self.flush(page);
                self.current = Some(LinkRun {
                    href: href.clone(),
                    color: g.color,
                    x0: x,
                    y0: y,
                    x1: x + w,
                    y1: y + h,
                    font_size: g.font_size,
                });
            }
        }
    }

    fn flush(&mut self, page: &mut Page) {
        let Some(LinkRun {
            href,
            color,
            x0,
            y0,
            x1,
            y1,
            font_size,
        }) = self.current.take()
        else {
            return;
        };
        // Underline: right side of the column (vertical) / below the
        // baseline (horizontal).
        let underline = if self.vertical {
            RectPlacement {
                rect: Rect {
                    x: x1 + decoration_gap(font_size),
                    y: y0,
                    width: 2.0,
                    height: y1 - y0,
                },
                color: color.into(),
                corner_radii: [0.0; 4],
                effects: None,
                z_index: 0,
            }
        } else {
            RectPlacement {
                rect: Rect {
                    x: x0,
                    y: y1 + decoration_gap(font_size),
                    width: x1 - x0,
                    height: 2.0,
                },
                color: color.into(),
                corner_radii: [0.0; 4],
                effects: None,
                z_index: 0,
            }
        };
        page.items.push(DisplayItem::Rect(underline));
        page.links.push(LinkArea {
            rect: Rect {
                x: x0,
                y: y0,
                width: x1 - x0,
                height: y1 - y0,
            },
            target: LinkTarget::External {
                href: href.to_string(),
            },
        });
    }
}

/// Background and text-decoration lines for one glyph cell.
/// Vertical: underline on the right of the column, overline on the
/// left (Japanese 傍線 convention); horizontal: below/above.
/// Link underlines are drawn by LinkTracker, so a linked glyph's
/// own underline is skipped to avoid doubling.
fn decorate(page: &mut Page, g: &Glyph, x: f32, y: f32, w: f32, h: f32, vertical: bool) {
    if let Some(color) = g.background() {
        page.items.push(DisplayItem::Rect(RectPlacement::new(
            x,
            y,
            w,
            h,
            color.into(),
        )));
    }
    let t = g
        .decoration_thickness()
        .unwrap_or_else(|| (g.font_size * 0.045).max(1.5));
    let color = g.decoration_color().unwrap_or(g.color);
    // One decoration line along the flow axis at cross offset
    // `cross` (distance from the cell's cross-start edge, may be
    // negative), honouring text-decoration-style.
    let line = |page: &mut Page, cross: f32| {
        let style = g.decoration_style().unwrap_or("solid");
        let (flow_len, flow_start) = if vertical { (h, y) } else { (w, x) };
        let push = |page: &mut Page, flow: f32, len: f32, cross_off: f32, thick: f32| {
            let rect = if vertical {
                RectPlacement::new(x + cross_off, flow, thick, len, color.into())
            } else {
                RectPlacement::new(flow, y + cross_off, len, thick, color.into())
            };
            page.items.push(DisplayItem::Rect(rect));
        };
        match style {
            "double" => {
                push(page, flow_start, flow_len, cross, t);
                push(page, flow_start, flow_len, cross + t * 2.0, t);
            }
            "dashed" | "dotted" => {
                let dash = if style == "dashed" { t * 4.0 } else { t };
                let gap = if style == "dashed" { t * 2.0 } else { t * 1.5 };
                let mut flow = flow_start;
                while flow < flow_start + flow_len {
                    let len = dash.min(flow_start + flow_len - flow);
                    push(page, flow, len, cross, t);
                    flow += dash + gap;
                }
            }
            "wavy" => {
                // Sine wave approximated by short segments
                // alternating across the line position.
                let step = (t * 2.0).max(2.0);
                let amp = t * 1.2;
                let mut flow = flow_start;
                let mut i = 0usize;
                while flow < flow_start + flow_len {
                    let len = step.min(flow_start + flow_len - flow);
                    let off = cross + (i as f32 * std::f32::consts::FRAC_PI_2).sin() * amp;
                    push(page, flow, len, off, t);
                    flow += step;
                    i += 1;
                }
            }
            _ => push(page, flow_start, flow_len, cross, t),
        }
    };
    if vertical {
        if g.underline() && g.link().is_none() {
            line(page, w + decoration_gap(g.font_size));
        }
        if g.overline() {
            line(page, -decoration_gap(g.font_size) - t);
        }
        if g.line_through() {
            line(page, w / 2.0 - t / 2.0);
        }
    } else {
        if g.underline() && g.link().is_none() {
            line(page, h + decoration_gap(g.font_size));
        }
        if g.overline() {
            line(page, -decoration_gap(g.font_size) - t);
        }
        if g.line_through() {
            line(page, h / 2.0 - t / 2.0);
        }
    }
}

/// Gap between a base glyph and its ruby, underline or overline, as a multiple
/// of the base glyph's font size, so the gap follows the text size.
const DECORATION_GAP_EM: f32 = 0.10;

/// The gap in CSS pixels for a base glyph of `font_size`.
fn decoration_gap(font_size: f32) -> f32 {
    font_size * DECORATION_GAP_EM
}

/// Emit one vertical column into the page at column centre `x_center`.
fn emit_column(page: &mut Page, line: &Line, x_center: f32, margin: f32, max_len: f32) {
    let (offset, gaps, space_gap) = align_offsets(line, max_len, line.align);
    let mut links = LinkTracker::new(true);
    let mut y = margin + offset;
    for (idx, item) in line.items.iter().enumerate() {
        y += gaps.get(idx).copied().unwrap_or(0.0);
        match item {
            Item::Glyph(g) => {
                let cell_x = x_center - g.font_size / 2.0;
                decorate(page, g, cell_x, y, g.font_size, g.advance, true);
                links.note(page, g, cell_x, y, g.font_size, g.advance);
                emit_emphasis_vertical(page, g, x_center, y);
                page.items.push(placement(
                    g,
                    cell_x,
                    y,
                    g.font_size,
                    g.advance,
                    rotate_in_vertical(g.ch),
                ));
                y += g.advance;
                if g.ch == ' ' {
                    y += space_gap;
                }
            }
            Item::Ruby {
                base,
                rt,
                left,
                overhang,
            } => {
                let span: f32 = base.iter().map(|g| g.advance).sum();
                let base_size = base.first().map(|g| g.font_size).unwrap_or(0.0);
                let mut by = y;
                for g in base {
                    decorate(
                        page,
                        g,
                        x_center - g.font_size / 2.0,
                        by,
                        g.font_size,
                        g.advance,
                        true,
                    );
                    links.note(
                        page,
                        g,
                        x_center - g.font_size / 2.0,
                        by,
                        g.font_size,
                        g.advance,
                    );
                    emit_emphasis_vertical(page, g, x_center, by);
                    page.items.push(placement(
                        g,
                        x_center - g.font_size / 2.0,
                        by,
                        g.font_size,
                        g.advance,
                        rotate_in_vertical(g.ch),
                    ));
                    by += g.advance;
                }
                let rt_total: f32 = rt.iter().map(|g| g.advance).sum();
                let n = rt.len().max(1) as f32;
                let step = ruby_step(span, rt_total, rt.len(), base_size, *overhang);
                let start_y = y + (span - step * n) / 2.0;
                let rt_size = rt.first().map(|g| g.font_size).unwrap_or(0.0);
                let rt_x = if *left {
                    x_center - base_size / 2.0 - decoration_gap(base_size) - rt_size
                } else {
                    x_center + base_size / 2.0 + decoration_gap(base_size)
                };
                for (i, g) in rt.iter().enumerate() {
                    let gy = start_y + step * i as f32 + (step - g.advance) / 2.0;
                    page.items.push(placement(
                        g,
                        rt_x,
                        gy,
                        g.font_size,
                        g.advance,
                        rotate_in_vertical(g.ch),
                    ));
                }
                y += span;
            }
            Item::Tcy { glyphs, cell } => {
                let total: f32 = glyphs.iter().map(|g| g.advance).sum();
                let size = glyphs.first().map(|g| g.font_size).unwrap_or(*cell);
                let mut x = x_center - total / 2.0;
                let gy = y + (cell - size) / 2.0;
                for g in glyphs {
                    decorate(page, g, x_center - cell / 2.0, y, *cell, *cell, true);
                    links.note(page, g, x_center - cell / 2.0, y, *cell, *cell);
                    page.items.push(placement(g, x, gy, g.advance, size, false));
                    x += g.advance;
                }
                y += cell;
            }
            Item::Sideways(glyphs) => {
                for g in glyphs {
                    decorate(
                        page,
                        g,
                        x_center - g.font_size / 2.0,
                        y,
                        g.font_size,
                        g.advance,
                        true,
                    );
                    links.note(
                        page,
                        g,
                        x_center - g.font_size / 2.0,
                        y,
                        g.font_size,
                        g.advance,
                    );
                    page.items.push(placement(
                        g,
                        x_center - g.font_size / 2.0,
                        y,
                        g.font_size,
                        g.advance,
                        true,
                    ));
                    y += g.advance;
                }
            }
            Item::Warichu { rows, size } => {
                let advance = item.advance();
                for (i, row) in rows.iter().enumerate() {
                    // First row on the right, second on the left.
                    let row_center = if i == 0 {
                        x_center + size / 4.0
                    } else {
                        x_center - size / 4.0
                    };
                    let mut ry = y;
                    for g in row {
                        decorate(
                            page,
                            g,
                            row_center - g.font_size / 2.0,
                            ry,
                            g.font_size,
                            g.advance,
                            true,
                        );
                        links.note(page, g, x_center - size / 2.0, ry, *size, g.advance);
                        page.items.push(placement(
                            g,
                            row_center - g.font_size / 2.0,
                            ry,
                            g.font_size,
                            g.advance,
                            rotate_in_vertical(g.ch),
                        ));
                        ry += g.advance;
                    }
                }
                y += advance;
            }
            Item::Math {
                glyphs,
                rects,
                width,
                ascent,
                height,
                advance,
                sideways,
                color,
                ..
            } => {
                if *sideways {
                    // Box rotated 90° clockwise: box (u, v) maps
                    // to page (x_center + height/2 - v, y + u).
                    for (rx, ry, rw, rh) in rects {
                        let v = ascent + ry;
                        page.items.push(DisplayItem::Rect(RectPlacement {
                            rect: Rect {
                                x: x_center + height / 2.0 - (v + rh),
                                y: y + rx,
                                width: *rh,
                                height: *rw,
                            },
                            color: (*color).into(),
                            corner_radii: [0.0; 4],
                            effects: None,
                            z_index: 0,
                        }));
                    }
                    for (g, dx, dy) in glyphs {
                        let v = ascent + dy;
                        links.note(page, g, x_center - height / 2.0, y, *height, *advance);
                        page.items.push(placement(
                            g,
                            x_center + height / 2.0 - (v + g.font_size),
                            y + dx,
                            g.font_size,
                            g.advance,
                            true,
                        ));
                    }
                    y += advance;
                    continue;
                }
                // Upright box centred in the column.
                let left = x_center - width / 2.0;
                for (rx, ry, rw, rh) in rects {
                    page.items.push(DisplayItem::Rect(RectPlacement {
                        rect: Rect {
                            x: left + rx,
                            y: y + ascent + ry,
                            width: *rw,
                            height: *rh,
                        },
                        color: (*color).into(),
                        corner_radii: [0.0; 4],
                        effects: None,
                        z_index: 0,
                    }));
                }
                for (g, dx, dy) in glyphs {
                    links.note(page, g, left, y, *width, *advance);
                    page.items.push(placement(
                        g,
                        left + dx,
                        y + ascent + dy,
                        g.advance,
                        g.font_size,
                        false,
                    ));
                }
                y += advance;
            }
            Item::VerticalRun(glyphs) => {
                for g in glyphs {
                    decorate(
                        page,
                        g,
                        x_center - g.font_size / 2.0,
                        y,
                        g.font_size,
                        g.advance,
                        true,
                    );
                    links.note(
                        page,
                        g,
                        x_center - g.font_size / 2.0,
                        y,
                        g.font_size,
                        g.advance,
                    );
                    page.items.push(placement(
                        g,
                        x_center - g.font_size / 2.0,
                        y,
                        g.font_size,
                        g.advance,
                        rotate_in_vertical(g.ch),
                    ));
                    y += g.advance;
                }
            }
            Item::InlineImage {
                image,
                width,
                height,
                advance,
                meta,
                ..
            } => {
                page.items.push(DisplayItem::Image(ImagePlacement {
                    rect: Rect {
                        x: x_center - width / 2.0,
                        y,
                        width: *width,
                        height: *height,
                    },
                    image: image.clone(),
                    meta: meta.clone(),
                    intrinsic_width: image.width(),
                    intrinsic_height: image.height(),
                    corner_radius: 0.0,
                    effects: None,
                    z_index: 0,
                }));
                y += advance;
            }
            Item::Rule {
                thickness,
                color,
                length,
            } => {
                let len = length.map_or(max_len, |l| l.min(max_len));
                page.items.push(DisplayItem::Rect(RectPlacement::new(
                    x_center - thickness / 2.0,
                    margin + (max_len - len) / 2.0,
                    *thickness,
                    len,
                    (*color).into(),
                )));
            }
            Item::Indent(px) | Item::Space(px) => y += px,
            // Hyphen points only exist in horizontal text.
            Item::Hyphen { .. } | Item::AlignChange(_) | Item::Break | Item::CellEnd { .. } => {}
        }
    }
    links.flush(page);
}

/// Emit one horizontal row into the page with row-box top `y_top`.
fn emit_row(page: &mut Page, line: &Line, y_top: f32, margin: f32, pitch: f32, max_len: f32) {
    let (offset, gaps, space_gap) = align_offsets(line, max_len, line.align);
    let mut links = LinkTracker::new(false);
    let mut x = margin + offset;
    for (idx, item) in line.items.iter().enumerate() {
        x += gaps.get(idx).copied().unwrap_or(0.0);
        match item {
            Item::Glyph(g) => {
                let gy =
                    y_top + pitch - g.font_size - pitch * 0.12 - g.baseline_shift() * g.font_size;
                decorate(page, g, x, gy, g.advance, g.font_size, false);
                links.note(page, g, x, gy, g.advance, g.font_size);
                emit_emphasis_horizontal(page, g, x, gy);
                page.items
                    .push(placement(g, x, gy, g.advance, g.font_size, false));
                x += g.advance;
                if g.ch == ' ' {
                    x += space_gap;
                }
            }
            Item::Ruby {
                base,
                rt,
                left,
                overhang,
            } => {
                let span: f32 = base.iter().map(|g| g.advance).sum();
                let base_size = base.first().map(|g| g.font_size).unwrap_or(0.0);
                let gy = y_top + pitch - base_size - pitch * 0.12;
                let mut bx = x;
                for g in base {
                    decorate(page, g, bx, gy, g.advance, g.font_size, false);
                    links.note(page, g, bx, gy, g.advance, g.font_size);
                    page.items
                        .push(placement(g, bx, gy, g.advance, g.font_size, false));
                    bx += g.advance;
                }
                let rt_total: f32 = rt.iter().map(|g| g.advance).sum();
                let rt_size = rt.first().map(|g| g.font_size).unwrap_or(0.0);
                let n = rt.len().max(1) as f32;
                let step = ruby_step(span, rt_total, rt.len(), base_size, *overhang);
                let mut rx = x + (span - step * n) / 2.0;
                let ry = if *left {
                    gy + base_size + decoration_gap(base_size)
                } else {
                    gy - rt_size - decoration_gap(base_size)
                };
                for g in rt {
                    let gx = rx + (step - g.advance) / 2.0;
                    page.items
                        .push(placement(g, gx, ry, g.advance, g.font_size, false));
                    rx += step;
                }
                x += span;
            }
            Item::Tcy { glyphs, .. } => {
                for g in glyphs {
                    let gy = y_top + pitch - g.font_size - pitch * 0.12;
                    decorate(page, g, x, gy, g.advance, g.font_size, false);
                    links.note(page, g, x, gy, g.advance, g.font_size);
                    page.items
                        .push(placement(g, x, gy, g.advance, g.font_size, false));
                    x += g.advance;
                }
            }
            // 語にまとめた字も、1 字ずつの字と同じく `vertical-align` の
            // 上げ下げ（`baseline_shift`）を基線に反映する。
            Item::Sideways(glyphs) => {
                for g in glyphs {
                    let gy = y_top + pitch
                        - g.font_size
                        - pitch * 0.12
                        - g.baseline_shift() * g.font_size;
                    decorate(page, g, x, gy, g.advance, g.font_size, false);
                    links.note(page, g, x, gy, g.advance, g.font_size);
                    page.items
                        .push(placement(g, x, gy, g.advance, g.font_size, false));
                    x += g.advance;
                }
            }
            Item::Warichu { rows, size } => {
                let advance = item.advance();
                for (i, row) in rows.iter().enumerate() {
                    let ry = y_top + pitch - size - pitch * 0.12 + (i as f32) * size * 0.5;
                    let mut rx = x;
                    for g in row {
                        decorate(page, g, rx, ry, g.advance, g.font_size, false);
                        links.note(page, g, rx, ry, g.advance, g.font_size);
                        page.items
                            .push(placement(g, rx, ry, g.advance, g.font_size, false));
                        rx += g.advance;
                    }
                }
                x += advance;
            }
            Item::VerticalRun(glyphs) => {
                let cell = glyphs.iter().map(|g| g.font_size).fold(0.0, f32::max);
                let mut gy = y_top;
                for g in glyphs {
                    decorate(page, g, x, gy, cell, g.advance, true);
                    links.note(page, g, x, gy, cell, g.advance);
                    page.items.push(placement(
                        g,
                        x + (cell - g.font_size) / 2.0,
                        gy,
                        g.font_size,
                        g.advance,
                        rotate_in_vertical(g.ch),
                    ));
                    gy += g.advance;
                }
                x += cell;
            }
            Item::Hyphen { glyph, active } => {
                if *active {
                    let gy = y_top + pitch - glyph.font_size - pitch * 0.12;
                    page.items.push(placement(
                        glyph,
                        x,
                        gy,
                        glyph.advance,
                        glyph.font_size,
                        false,
                    ));
                    x += glyph.advance;
                }
            }
            Item::Math {
                glyphs,
                rects,
                width,
                advance,
                color,
                ..
            } => {
                // Baseline aligned with the surrounding text.
                let size = glyphs.first().map(|(g, _, _)| g.font_size).unwrap_or(0.0);
                let baseline = y_top + pitch - pitch * 0.12 - size * 0.2;
                for (rx, ry, rw, rh) in rects {
                    page.items.push(DisplayItem::Rect(RectPlacement {
                        rect: Rect {
                            x: x + rx,
                            y: baseline + ry,
                            width: *rw,
                            height: *rh,
                        },
                        color: (*color).into(),
                        corner_radii: [0.0; 4],
                        effects: None,
                        z_index: 0,
                    }));
                }
                for (g, dx, dy) in glyphs {
                    links.note(page, g, x, baseline + dy, *width, g.font_size);
                    page.items.push(placement(
                        g,
                        x + dx,
                        baseline + dy,
                        g.advance,
                        g.font_size,
                        false,
                    ));
                }
                x += advance;
            }
            Item::InlineImage {
                image,
                width,
                height,
                advance,
                lift,
                meta,
                ..
            } => {
                let top = match lift {
                    // The bottom edge on the baseline (the same line as the glyphs'),
                    // kept inside the row.
                    Some(rise) => (y_top + pitch - pitch * 0.12 - rise - height).max(y_top),
                    None => y_top + (pitch - height) / 2.0,
                };
                page.items.push(DisplayItem::Image(ImagePlacement {
                    rect: Rect {
                        x,
                        y: top,
                        width: *width,
                        height: *height,
                    },
                    image: image.clone(),
                    meta: meta.clone(),
                    intrinsic_width: image.width(),
                    intrinsic_height: image.height(),
                    corner_radius: 0.0,
                    effects: None,
                    z_index: 0,
                }));
                x += advance;
            }
            Item::Rule {
                thickness,
                color,
                length,
            } => {
                let len = length.map_or(max_len, |l| l.min(max_len));
                page.items.push(DisplayItem::Rect(RectPlacement::new(
                    margin + (max_len - len) / 2.0,
                    y_top + (pitch - thickness) / 2.0,
                    len,
                    *thickness,
                    (*color).into(),
                )));
            }
            Item::Indent(px) | Item::Space(px) => x += px,
            Item::AlignChange(_) | Item::Break | Item::CellEnd { .. } => {}
        }
    }
    links.flush(page);
}

fn push_page(pages: &mut Vec<Page>, page: &mut Page, cursor: &mut f32, settings: &LayoutSettings) {
    if !page.items.is_empty() {
        pages.push(std::mem::replace(
            page,
            Page {
                width: settings.page_width,
                height: settings.page_height,
                items: Vec::new(),
                links: Vec::new(),
                chapter_index: page.chapter_index,
                char_start: CharOffset::new(0),
                char_end: CharOffset::new(0),
                vertical: page.vertical,
                background: page.background,
                lease: None,
            },
        ));
    }
    *cursor = 0.0;
}

struct TableCell {
    items: Vec<Item>,
    background: Option<[u8; 4]>,
    border: Option<(f32, [u8; 4])>,
    padding: f32,
    colspan: usize,
    rowspan: usize,
    width: Option<f32>,
    min_width: Option<f32>,
    max_width: Option<f32>,
}

/// A cell placed on the table grid (after colspan/rowspan
/// occupancy resolution).
struct PlacedCell<'a> {
    row: usize,
    col: usize,
    cell: &'a TableCell,
    border: Option<(f32, [u8; 4])>,
}

/// Assign each cell a grid position, skipping slots already
/// covered by an earlier cell's colspan/rowspan.
fn place_cells(rows: &[TableRow]) -> (Vec<PlacedCell<'_>>, usize) {
    let mut occupied: std::collections::HashSet<(usize, usize)> = Default::default();
    let mut placed = Vec::new();
    let mut cols = 0usize;
    for (r, row) in rows.iter().enumerate() {
        let mut c = 0usize;
        for cell in &row.cells {
            while occupied.contains(&(r, c)) {
                c += 1;
            }
            for dr in 0..cell.rowspan {
                for dc in 0..cell.colspan {
                    occupied.insert((r + dr, c + dc));
                }
            }
            cols = cols.max(c + cell.colspan);
            placed.push(PlacedCell {
                row: r,
                col: c,
                cell,
                border: cell.border.or(row.border),
            });
            c += cell.colspan;
        }
    }
    (placed, cols)
}

/// 行ごとの、置いたセルの番号（`placed` の並びのまま）と、前の行から続く rowspan に
/// 覆われている行。行ごとに全部のセルを調べ直すと、行の数の 2 乗の時間になる。
struct RowIndex {
    cells: Vec<Vec<usize>>,
    covered: Vec<bool>,
}

fn index_rows(placed: &[PlacedCell], rows: usize) -> RowIndex {
    let mut cells = vec![Vec::new(); rows];
    // `covered[r]`: 自分より前の行で始まった rowspan が、行 r にもかかっている。
    let mut starts = vec![0i64; rows + 1];
    for (i, pc) in placed.iter().enumerate() {
        cells[pc.row].push(i);
        if pc.cell.rowspan > 1 {
            let first = pc.row + 1;
            let last = (pc.row + pc.cell.rowspan - 1).min(rows - 1);
            if first <= last {
                starts[first] += 1;
                starts[last + 1] -= 1;
            }
        }
    }
    let mut running = 0i64;
    let covered = starts[..rows]
        .iter()
        .map(|d| {
            running += d;
            running > 0
        })
        .collect();
    RowIndex { cells, covered }
}

struct TableRow {
    cells: Vec<TableCell>,
    border: Option<(f32, [u8; 4])>,
}

/// Max-content length of a cell: the longest unbroken segment
/// (between `<br>`s) at full width.
fn cell_content_len(cell: &TableCell) -> f32 {
    let mut best = 0.0f32;
    let mut segment = 0.0f32;
    for item in &cell.items {
        match item {
            Item::Break => {
                best = best.max(segment);
                segment = 0.0;
            }
            Item::Indent(_) | Item::Space(_) => {}
            other => segment += other.advance(),
        }
    }
    best.max(segment)
}

/// Min-content length of a cell: the longest unbreakable unit
/// (one glyph, one sideways word, one ruby base). Below this a
/// column would clip content instead of wrapping it.
fn cell_min_content_len(cell: &TableCell) -> f32 {
    cell.items
        .iter()
        .filter(|i| !matches!(i, Item::Indent(_) | Item::Space(_) | Item::Break))
        .map(|i| i.advance())
        .fold(0.0, f32::max)
}

/// Column sizing inputs for [`allocate_columns`].
#[derive(Debug, Clone, Copy)]
struct ColumnSpec {
    /// Floor: min-content (and CSS `min-width`).
    min: f32,
    /// Ceiling: max-content (and CSS `max-width`).
    max: f32,
    /// CSS `width`, when the author asked for a size. It may
    /// exceed max-content; only `cap` bounds it.
    preferred: Option<f32>,
    /// CSS `max-width` ceiling, when set.
    cap: Option<f32>,
}

/// Distribute `available` across columns honouring min/max:
/// preferred (or max-content) sizes when they fit, proportional
/// shrink of the floors when even those overflow, and the space
/// between floor and target shared in proportion to headroom
/// otherwise. The result never exceeds `available` in total
/// (unless `available` itself is degenerate).
fn allocate_columns(specs: &[ColumnSpec], available: f32) -> Vec<f32> {
    if specs.is_empty() {
        return Vec::new();
    }
    let available = available.max(0.0);
    let mins: Vec<f32> = specs.iter().map(|s| s.min.max(0.0)).collect();
    let targets: Vec<f32> = specs
        .iter()
        .zip(&mins)
        .map(|(s, min)| {
            let ceiling = s.max.max(*min);
            let cap = s.cap.map(|c| c.max(*min)).unwrap_or(f32::INFINITY);
            match s.preferred {
                Some(pref) => pref.clamp(*min, cap),
                None => ceiling.min(cap),
            }
        })
        .collect();
    let target_total: f32 = targets.iter().sum();
    if target_total <= available {
        return targets;
    }
    let min_total: f32 = mins.iter().sum();
    if min_total >= available {
        if min_total <= 0.0 {
            return vec![available / specs.len() as f32; specs.len()];
        }
        let scale = available / min_total;
        return mins.iter().map(|m| m * scale).collect();
    }
    // Start from the preferred size where the author asked for
    // one, else the floor; then grow toward targets or shrink
    // toward floors, in proportion to the room each column has.
    let bases: Vec<f32> = specs
        .iter()
        .zip(&mins)
        .zip(&targets)
        .map(|((s, min), target)| match s.preferred {
            Some(_) => *target,
            None => *min,
        })
        .collect();
    let base_total: f32 = bases.iter().sum();
    if base_total <= available {
        let headroom: Vec<f32> = targets
            .iter()
            .zip(&bases)
            .map(|(t, b)| (t - b).max(0.0))
            .collect();
        let headroom_total: f32 = headroom.iter().sum();
        let extra = available - base_total;
        return bases
            .iter()
            .zip(&headroom)
            .map(|(b, h)| {
                if headroom_total > 0.0 {
                    b + extra * h / headroom_total
                } else {
                    *b
                }
            })
            .collect();
    }
    let slack: Vec<f32> = bases
        .iter()
        .zip(&mins)
        .map(|(b, m)| (b - m).max(0.0))
        .collect();
    let slack_total: f32 = slack.iter().sum();
    let excess = base_total - available;
    bases
        .iter()
        .zip(&slack)
        .map(|(b, s)| {
            if slack_total > 0.0 {
                b - excess * s / slack_total
            } else {
                *b
            }
        })
        .collect()
}

/// Column specs from placed cells: single-span cells set the
/// floor/ceiling/preferred of their column; colspan cells then
/// widen their span when their min-content needs more than the
/// span was allocated, taking the deficit from columns outside
/// the span that sit above their floor.
/// colspan のセルが自分の範囲を広げて、ほかの列を縮める調整（`table_column_sizes`）をする
/// 列の数の上限。
const MAX_COLUMNS_FOR_SPAN_ADJUSTMENT: usize = 256;

fn table_column_sizes(
    placed: &[PlacedCell],
    cols: usize,
    available: f32,
    base_font: f32,
    pad_of: &dyn Fn(&TableCell) -> f32,
) -> Vec<f32> {
    let mut specs = vec![
        ColumnSpec {
            min: base_font,
            max: base_font * 2.0,
            preferred: None,
            cap: None,
        };
        cols
    ];
    for pc in placed {
        if pc.cell.colspan != 1 {
            continue;
        }
        let pad = pad_of(pc.cell) * 2.0;
        let spec = &mut specs[pc.col];
        spec.min = spec
            .min
            .max(cell_min_content_len(pc.cell) + pad)
            .max(pc.cell.min_width.unwrap_or(0.0));
        spec.max = spec.max.max(cell_content_len(pc.cell) + pad);
        if pc.cell.max_width.is_some() {
            spec.cap = pc.cell.max_width;
        }
        if pc.cell.width.is_some() {
            spec.preferred = pc.cell.width;
        }
    }
    let mut widths = allocate_columns(&specs, available);
    // Colspan min-content: grow the span, shrink the rest.
    // 範囲の外の列を数え直すので、1 つのセルの手間は列の数に比例する。列が非常に多い表では、
    // colspan を持つセルの数との積が大きくなりすぎるため、この調整はしない（ふつうの表は
    // 数十列まで）。
    if cols > MAX_COLUMNS_FOR_SPAN_ADJUSTMENT {
        return widths;
    }
    for pc in placed {
        if pc.cell.colspan <= 1 || pc.col + pc.cell.colspan > cols {
            continue;
        }
        let need = cell_min_content_len(pc.cell) + pad_of(pc.cell) * 2.0;
        let span: f32 = widths[pc.col..pc.col + pc.cell.colspan].iter().sum();
        if need <= span {
            continue;
        }
        let deficit = need - span;
        let outside: Vec<usize> = (0..cols)
            .filter(|c| *c < pc.col || *c >= pc.col + pc.cell.colspan)
            .collect();
        let slack: f32 = outside
            .iter()
            .map(|c| (widths[*c] - specs[*c].min).max(0.0))
            .sum();
        let take = deficit.min(slack);
        if take <= 0.0 {
            continue;
        }
        for c in &outside {
            let room = (widths[*c] - specs[*c].min).max(0.0);
            if slack > 0.0 {
                widths[*c] -= take * room / slack;
            }
        }
        let per = take / pc.cell.colspan as f32;
        for w in &mut widths[pc.col..pc.col + pc.cell.colspan] {
            *w += per;
        }
    }
    widths
}

fn border_rects(page: &mut Page, x: f32, y: f32, w: f32, h: f32, border: (f32, [u8; 4])) {
    let (bw, color) = border;
    for (x, y, w, h) in [
        (x, y, w, bw),
        (x, y + h - bw, w, bw),
        (x, y, bw, h),
        (x + w - bw, y, bw, h),
    ] {
        page.items.push(DisplayItem::Rect(RectPlacement::new(
            x,
            y,
            w,
            h,
            color.into(),
        )));
    }
}

/// Lay out a table (consecutive `<tr>` rows), honouring
/// `colspan`/`rowspan` via grid placement. Horizontal: rows stack
/// top to bottom, column widths follow the longest cell content,
/// scaled to fit. Vertical: transposed — each row is a column
/// (right to left) and cells stack top to bottom, so `colspan`
/// spans down the column and `rowspan` spans across row-columns.
/// Cell text wraps inside its cell. A row-span that would cross a
/// page break moves whole to the next page when it starts there;
/// page breaks never split an already-started span.
#[allow(clippy::too_many_arguments)]
fn emit_table(
    pages: &mut Vec<Page>,
    page: &mut Page,
    cursor: &mut f32,
    rows: &[TableRow],
    settings: &LayoutSettings,
    margin: f32,
    pitch: f32,
    text_w: f32,
    text_h: f32,
    vertical: bool,
    table_style: Option<&ComputedStyle>,
) {
    let (placed, cols) = place_cells(rows);
    let collapse = table_style.is_some_and(|st| st.border_collapse);
    let spacing = if collapse {
        (0.0, 0.0)
    } else {
        table_style
            .map(|st| st.border_spacing)
            .unwrap_or((0.0, 0.0))
    };
    let empty_hide = table_style.is_some_and(|st| st.empty_cells == "hide");
    let fixed_layout = table_style.is_some_and(|st| st.table_layout == "fixed");
    if cols == 0 {
        return;
    }
    let pad_of = |cell: &TableCell| {
        if cell.padding > 0.0 {
            cell.padding
        } else {
            settings.font_size * 0.22
        }
    };
    // Wrap a cell's items at `len` (flow-direction length).
    let wrap = |cell: &TableCell, len: f32| -> Vec<Line> {
        let mut breaker = LineBreaker::new(&cell.items);
        let mut lines = Vec::new();
        while let Some(line) = breaker.next_line(len.max(10.0)) {
            lines.push(line);
        }
        lines
    };
    if !vertical {
        // Column widths from min/max-content and CSS sizes,
        // allocated to fit the text width (see allocate_columns).
        let avail_w = (text_w - spacing.0 * (cols + 1) as f32).max(10.0);
        let widths = if fixed_layout {
            // First row decides: specified widths, rest equal.
            let mut widths = vec![0.0f32; cols];
            let mut specified = 0.0;
            let mut unspecified = 0usize;
            for pc in placed.iter().filter(|pc| pc.row == 0) {
                match pc.cell.width {
                    Some(w) => {
                        widths[pc.col] = w;
                        specified += w;
                    }
                    None => unspecified += 1,
                }
            }
            let each = if unspecified > 0 {
                ((avail_w - specified) / unspecified as f32).max(10.0)
            } else {
                0.0
            };
            for w in widths.iter_mut() {
                if *w == 0.0 {
                    *w = each;
                }
            }
            widths
        } else {
            table_column_sizes(&placed, cols, avail_w, settings.font_size, &pad_of)
        };
        let span_w =
            |pc: &PlacedCell| -> f32 { widths[pc.col..pc.col + pc.cell.colspan].iter().sum() };
        // Wrap every cell once; row heights from single-rowspan
        // cells, then grow the last spanned row for rowspan cells.
        let wrapped: Vec<Vec<Line>> = placed
            .iter()
            .map(|pc| wrap(pc.cell, span_w(pc) - pad_of(pc.cell) * 2.0))
            .collect();
        let mut row_h = vec![pitch; rows.len()];
        for (pc, lines) in placed.iter().zip(&wrapped) {
            if pc.cell.rowspan == 1 {
                row_h[pc.row] =
                    row_h[pc.row].max(lines.len() as f32 * pitch * 0.9 + pad_of(pc.cell) * 2.0);
            }
        }
        for (pc, lines) in placed.iter().zip(&wrapped) {
            if pc.cell.rowspan > 1 {
                let need = lines.len() as f32 * pitch * 0.9 + pad_of(pc.cell) * 2.0;
                let last = (pc.row + pc.cell.rowspan - 1).min(rows.len() - 1);
                let have: f32 = row_h[pc.row..=last].iter().sum();
                if need > have {
                    row_h[last] += need - have;
                }
            }
        }
        let col_x: Vec<f32> = {
            let mut xs = Vec::with_capacity(cols);
            let mut x = margin + spacing.0;
            for w in &widths {
                xs.push(x);
                x += w + spacing.0;
            }
            xs
        };
        *cursor += spacing.1;
        let row_index = index_rows(&placed, rows.len());
        for r in 0..rows.len() {
            // Page break before this row unless a span started on
            // an earlier row covers it (never split a span), or a
            // span starting here needs the whole span to fit.
            let covered = row_index.covered[r];
            let starting_span_h = row_index.cells[r]
                .iter()
                .map(|&i| &placed[i])
                .filter(|pc| pc.cell.rowspan > 1)
                .map(|pc| {
                    let last = (pc.row + pc.cell.rowspan - 1).min(rows.len() - 1);
                    row_h[pc.row..=last].iter().sum::<f32>()
                })
                .fold(row_h[r], f32::max);
            if *cursor > 0.0 && !covered && *cursor + starting_span_h > text_h + 0.5 {
                push_page(pages, page, cursor, settings);
            }
            let y0 = margin + *cursor;
            for &i in &row_index.cells[r] {
                let (pc, lines) = (&placed[i], &wrapped[i]);
                let pad = pad_of(pc.cell);
                let w = span_w(pc);
                let last = (pc.row + pc.cell.rowspan - 1).min(rows.len() - 1);
                let h: f32 = row_h[pc.row..=last].iter().sum();
                let x = col_x[pc.col];
                let cell_empty = pc
                    .cell
                    .items
                    .iter()
                    .all(|i| matches!(i, Item::Break | Item::Space(_)));
                if let Some(color) = pc.cell.background.filter(|_| !(empty_hide && cell_empty)) {
                    page.items.push(DisplayItem::Rect(RectPlacement {
                        rect: Rect {
                            x,
                            y: y0,
                            width: w,
                            height: h,
                        },
                        color: color.into(),
                        corner_radii: [0.0; 4],
                        effects: None,
                        z_index: 0,
                    }));
                }
                for (i, line) in lines.iter().enumerate() {
                    emit_row(
                        page,
                        line,
                        y0 + pad + i as f32 * pitch * 0.9,
                        x + pad,
                        pitch * 0.9,
                        (w - pad * 2.0).max(10.0),
                    );
                }
                if let Some(border) = pc.border.filter(|_| !(empty_hide && cell_empty)) {
                    border_rects(page, x, y0, w, h, border);
                }
            }
            *cursor += row_h[r] + spacing.1;
        }
    } else {
        // Cell heights per grid column (consistent across rows),
        // allocated like horizontal column widths but against
        // the column length.
        let heights = table_column_sizes(&placed, cols, text_h, settings.font_size, &pad_of);
        let span_h =
            |pc: &PlacedCell| -> f32 { heights[pc.col..pc.col + pc.cell.colspan].iter().sum() };
        let col_y: Vec<f32> = {
            let mut ys = Vec::with_capacity(cols);
            let mut y = margin;
            for h in &heights {
                ys.push(y);
                y += h;
            }
            ys
        };
        // Wrap every cell; row-column width from sub-column count.
        let wrapped: Vec<Vec<Line>> = placed
            .iter()
            .map(|pc| wrap(pc.cell, span_h(pc) - pad_of(pc.cell) * 2.0))
            .collect();
        let mut row_w = vec![pitch; rows.len()];
        for (pc, lines) in placed.iter().zip(&wrapped) {
            if pc.cell.rowspan == 1 {
                row_w[pc.row] = row_w[pc.row].max(pitch * lines.len().max(1) as f32);
            }
        }
        let row_index = index_rows(&placed, rows.len());
        for r in 0..rows.len() {
            let covered = row_index.covered[r];
            let starting_span_w = row_index.cells[r]
                .iter()
                .map(|&i| &placed[i])
                .filter(|pc| pc.cell.rowspan > 1)
                .map(|pc| {
                    let last = (pc.row + pc.cell.rowspan - 1).min(rows.len() - 1);
                    row_w[pc.row..=last].iter().sum::<f32>()
                })
                .fold(row_w[r], f32::max);
            if *cursor > 0.0 && !covered && *cursor + starting_span_w > text_w + 0.5 {
                push_page(pages, page, cursor, settings);
            }
            let x_right = settings.page_width - margin - *cursor;
            for &i in &row_index.cells[r] {
                let (pc, lines) = (&placed[i], &wrapped[i]);
                let pad = pad_of(pc.cell);
                let h = span_h(pc);
                let y = col_y[pc.col];
                let last = (pc.row + pc.cell.rowspan - 1).min(rows.len() - 1);
                let w: f32 = row_w[pc.row..=last].iter().sum();
                let cell_empty = pc
                    .cell
                    .items
                    .iter()
                    .all(|i| matches!(i, Item::Break | Item::Space(_)));
                if let Some(color) = pc.cell.background.filter(|_| !(empty_hide && cell_empty)) {
                    page.items.push(DisplayItem::Rect(RectPlacement {
                        rect: Rect {
                            x: x_right - w,
                            y,
                            width: w,
                            height: h,
                        },
                        color: color.into(),
                        corner_radii: [0.0; 4],
                        effects: None,
                        z_index: 0,
                    }));
                }
                for (i, line) in lines.iter().enumerate() {
                    let x_center = x_right - pitch * (i as f32 + 0.5);
                    emit_column(page, line, x_center, y + pad, (h - pad * 2.0).max(10.0));
                }
                if let Some(border) = pc.border.filter(|_| !(empty_hide && cell_empty)) {
                    border_rects(page, x_right - w, y, w, h, border);
                }
            }
            *cursor += row_w[r] + spacing.0;
        }
    }
}

/// Merge consecutive text segments that share one multi-column
/// spec (same container, same chapter, same box) into a single
/// segment, so columns flow across paragraph boundaries instead
/// of restarting — and re-balancing — at every block. Per-block
/// alignment survives as [`Item::AlignChange`] markers. A block
/// with `clear` or a table row breaks the run.
fn merge_multicol_segments(segments: Vec<Segment>) -> Vec<Segment> {
    let mut out: Vec<Segment> = Vec::with_capacity(segments.len());
    for segment in segments {
        let mergeable = match (&segment, out.last()) {
            (
                Segment::Text {
                    chapter,
                    background,
                    border,
                    table_row: false,
                    clear: Clear::None,
                    columns: Some(cols),
                    hanging,
                    container: None,
                    writing_override: None,
                    ..
                },
                Some(Segment::Text {
                    chapter: prev_chapter,
                    background: prev_bg,
                    border: prev_border,
                    table_row: false,
                    columns: Some(prev_cols),
                    hanging: prev_hanging,
                    ..
                }),
            ) => {
                chapter == prev_chapter
                    && background == prev_bg
                    && border == prev_border
                    && cols == prev_cols
                    && hanging == prev_hanging
            }
            _ => false,
        };
        if mergeable {
            if let (
                Segment::Text { items, align, .. },
                Some(Segment::Text {
                    items: prev_items, ..
                }),
            ) = (segment, out.last_mut())
            {
                prev_items.push(Item::AlignChange(align));
                prev_items.extend(items);
            }
        } else {
            out.push(segment);
        }
    }
    out
}

// ---------- Flex / grid container layout ----------
//
// Items are the child blocks of a `display:flex` / `display:grid`
// container (tagged in chapter_segments). Layout is computed in
// abstract inline/cross coordinates (inline = text flow
// direction, cross = block direction), then mapped to page
// coordinates by the caller, so vertical books transpose
// naturally: a flex row runs top-to-bottom, grid columns are
// vertical tracks.

struct BoxContent {
    items: Vec<Item>,
    align: TextAlign,
    image: Option<(ImageHandle, Option<String>, String)>,
    style: ComputedStyle,
    background: Option<[u8; 4]>,
    border: Option<(f32, [u8; 4])>,
    radius: f32,
    radii: [f32; 4],
    gradient: Option<Gradient>,
    shadow: Vec<Shadow>,
    transform: Option<Transform>,
    clip: Option<ClipPath>,
    filter: Vec<FilterFn>,
    z_index: i32,
    blend_mode: Option<String>,
    mask: Option<Gradient>,
    backdrop_filter: Vec<FilterFn>,
}

struct Placement {
    idx: usize,
    line_no: usize,
    inline_pos: f32,
    cross_pos: f32,
    inline_size: f32,
    cross_size: f32,
    lines: Vec<Line>,
}

fn break_lines(items: &[Item], align: TextAlign, len: f32) -> Vec<Line> {
    break_lines_styled(items, align, len, None)
}

fn break_lines_styled(
    items: &[Item],
    align: TextAlign,
    len: f32,
    style: Option<&ComputedStyle>,
) -> Vec<Line> {
    let break_at = |width: f32| -> Vec<Line> {
        let mut breaker = LineBreaker::with_style(items, align, style);
        let mut lines = Vec::new();
        while let Some(line) = breaker.next_line(width.max(10.0)) {
            lines.push(line);
            if lines.len() > 100_000 {
                break;
            }
        }
        lines
    };
    let lines = break_at(len);
    // `text-wrap: balance` narrows the measure until the line
    // count would grow, evening out line lengths (headings /
    // short blocks). `pretty` only narrows enough to keep the
    // last line from being a short orphan word.
    let wrap = style.map(|st| st.text_wrap.as_str()).unwrap_or("wrap");
    if lines.len() > 1 && lines.len() <= 12 && (wrap == "balance" || wrap == "pretty") {
        let mut best = lines;
        for factor in [0.95f32, 0.9, 0.85, 0.8, 0.75, 0.7, 0.65, 0.6] {
            let candidate = break_at(len * factor);
            if candidate.len() != best.len() {
                break;
            }
            if wrap == "balance" {
                best = candidate;
            } else {
                let last: f32 = candidate
                    .last()
                    .map(|l| l.items.iter().map(|i| i.advance()).sum())
                    .unwrap_or(0.0);
                if last >= len * 0.25 {
                    return candidate;
                }
                best = candidate;
            }
        }
        return best;
    }
    lines
}

fn content_inline_size(content: &BoxContent) -> f32 {
    let (is, ie, _, _) = box_insets(&content.style, false);
    if let Some((img, _, _)) = &content.image {
        return img.width() as f32 + is + ie;
    }
    // Longest unbreakable run is the min-content; total advance
    // is the max-content. Flex basis auto uses max-content
    // capped by the container, handled by the caller.
    content
        .items
        .iter()
        .map(|i| i.advance())
        .sum::<f32>()
        .max(1.0)
        + is
        + ie
}

fn item_cross_size_v(
    content: &BoxContent,
    inline_size: f32,
    pitch: f32,
    vertical: bool,
) -> (f32, Vec<Line>) {
    let (is, ie, cs, ce) = box_insets(&content.style, vertical);
    let content_inline = (inline_size - is - ie).max(10.0);
    if let Some((img, _, _)) = &content.image {
        let h = if img.width() > 0 {
            img.height() as f32 * content_inline / img.width() as f32
        } else {
            content_inline
        };
        let cross = if let Some(ratio) = content.style.aspect_ratio {
            if ratio > 0.0 {
                inline_size / ratio
            } else {
                h + cs + ce
            }
        } else {
            h + cs + ce
        };
        return (cross.max(1.0), Vec::new());
    }
    let lines = break_lines_styled(
        &content.items,
        content.align,
        content_inline,
        Some(&content.style),
    );
    let mut cross = lines
        .iter()
        .map(|l| line_cross_advance(l, pitch))
        .sum::<f32>()
        .max(pitch)
        + cs
        + ce;
    if let Some(ratio) = content.style.aspect_ratio {
        if ratio > 0.0 {
            cross = cross.max(inline_size / ratio);
        }
    }
    (cross, lines)
}

/// Distribute free space for justify-content: returns
/// (start offset, extra gap between items).
fn justify_offsets(kind: JustifyContent, free: f32, count: usize) -> (f32, f32) {
    if count == 0 || free <= 0.0 {
        return (0.0, 0.0);
    }
    match kind {
        JustifyContent::Start => (0.0, 0.0),
        JustifyContent::End => (free, 0.0),
        JustifyContent::Center => (free / 2.0, 0.0),
        JustifyContent::SpaceBetween => {
            if count > 1 {
                (0.0, free / (count - 1) as f32)
            } else {
                (0.0, 0.0)
            }
        }
        JustifyContent::SpaceAround => {
            let gap = free / count as f32;
            (gap / 2.0, gap)
        }
        JustifyContent::SpaceEvenly => {
            let gap = free / (count + 1) as f32;
            (gap, gap)
        }
    }
}

fn align_offset(kind: AlignItems, container: f32, item: f32) -> f32 {
    match kind {
        AlignItems::End => (container - item).max(0.0),
        AlignItems::Center | AlignItems::Baseline => ((container - item) / 2.0).max(0.0),
        _ => 0.0,
    }
}

fn layout_container(
    contents: &[BoxContent],
    container: &ComputedStyle,
    inline_avail: f32,
    cross_avail: f32,
    pitch: f32,
    vertical: bool,
) -> (Vec<Placement>, f32) {
    // Absolutely positioned items leave the flow.
    if contents
        .iter()
        .any(|c| matches!(c.style.position, Position::Absolute | Position::Fixed))
    {
        let flow: Vec<BoxContent> = contents
            .iter()
            .filter(|c| !matches!(c.style.position, Position::Absolute | Position::Fixed))
            .map(|c| BoxContent {
                items: c.items.clone(),
                align: c.align,
                image: c.image.clone(),
                style: c.style.clone(),
                background: c.background,
                border: c.border,
                radius: c.radius,
                radii: c.radii,
                gradient: c.gradient.clone(),
                shadow: c.shadow.clone(),
                transform: c.transform,
                clip: c.clip.clone(),
                filter: c.filter.clone(),
                z_index: c.z_index,
                blend_mode: c.blend_mode.clone(),
                mask: c.mask.clone(),
                backdrop_filter: c.backdrop_filter.clone(),
            })
            .collect();
        let flow_idx: Vec<usize> = contents
            .iter()
            .enumerate()
            .filter(|(_, c)| !matches!(c.style.position, Position::Absolute | Position::Fixed))
            .map(|(i, _)| i)
            .collect();
        let (mut placements, total) =
            layout_container(&flow, container, inline_avail, cross_avail, pitch, vertical);
        for placement in &mut placements {
            placement.idx = flow_idx[placement.idx];
        }
        for (i, content) in contents.iter().enumerate() {
            if matches!(content.style.position, Position::Absolute | Position::Fixed) {
                let style = &content.style;
                let inline_size = style
                    .width
                    .unwrap_or_else(|| content_inline_size(content))
                    .clamp(10.0, inline_avail.max(10.0));
                let (cross_size, lines) = item_cross_size_v(content, inline_size, pitch, vertical);
                let inline_pos = match (style.inset[3], style.inset[1]) {
                    (Some(left), _) => left,
                    (None, Some(right)) => (inline_avail - right - inline_size).max(0.0),
                    _ => 0.0,
                };
                let cross_pos = match (style.inset[0], style.inset[2]) {
                    (Some(top), _) => top,
                    (None, Some(bottom)) => (cross_avail - bottom - cross_size).max(0.0),
                    _ => 0.0,
                };
                placements.push(Placement {
                    idx: i,
                    line_no: 0,
                    inline_pos,
                    cross_pos,
                    inline_size,
                    cross_size: style.height.unwrap_or(cross_size),
                    lines,
                });
            }
        }
        return (placements, total);
    }
    // Visual order: `order` property, stable for ties.
    let mut order: Vec<usize> = (0..contents.len()).collect();
    order.sort_by_key(|&i| contents[i].style.order);
    let is_grid = matches!(container.display, Display::Grid | Display::InlineGrid);
    if is_grid {
        return layout_grid(contents, &order, container, inline_avail, pitch, vertical);
    }
    let row = matches!(
        container.flex_direction,
        FlexDirection::Row | FlexDirection::RowReverse
    );
    let reverse = matches!(
        container.flex_direction,
        FlexDirection::RowReverse | FlexDirection::ColumnReverse
    );
    let (row_gap, col_gap) = container.gap;
    // In abstract axes: main gap is between items along the main
    // axis, cross gap between flex lines.
    let (main_gap, cross_gap) = if row {
        (col_gap, row_gap)
    } else {
        (row_gap, col_gap)
    };
    let main_avail = if row { inline_avail } else { cross_avail };
    let cross_avail_flex = if row { cross_avail } else { inline_avail };

    // Base main sizes.
    let mut main_sizes: Vec<f32> = order
        .iter()
        .map(|&i| {
            let style = &contents[i].style;
            let specified = style.flex_basis.or(if row {
                if vertical {
                    style.height
                } else {
                    style.width
                }
            } else if vertical {
                style.width
            } else {
                style.height
            });
            let content = if row {
                content_inline_size(&contents[i])
            } else {
                // Column flex: main size is the item's height,
                // measured at its cross (inline) size.
                let inline = specified_cross(contents, i, inline_avail, container, vertical);
                item_cross_size_v(&contents[i], inline, pitch, vertical).0
            };
            let base = match specified {
                Some(size) if style.box_sizing != "border-box" => {
                    let (is, ie, cs, ce) = box_insets(style, vertical);
                    size + if row { is + ie } else { cs + ce }
                }
                Some(size) => size,
                None => content,
            };
            let mut base = base.clamp(1.0, main_avail.max(1.0));
            if let Some(min) = if row {
                style.min_width
            } else {
                style.min_height
            } {
                base = base.max(min);
            }
            if let Some(max) = if row {
                style.max_width
            } else {
                style.max_height
            } {
                base = base.min(max);
            }
            base
        })
        .collect();

    // Wrap into flex lines (row direction; column wraps into
    // multiple columns when the container main size is bounded).
    let mut lines_idx: Vec<Vec<usize>> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    let mut current_main = 0.0f32;
    for (pos, &size) in main_sizes.iter().enumerate() {
        let extra = if current.is_empty() {
            size
        } else {
            main_gap + size
        };
        if container.flex_wrap && !current.is_empty() && current_main + extra > main_avail + 0.5 {
            lines_idx.push(std::mem::take(&mut current));
            current_main = size;
        } else {
            current_main += extra;
        }
        current.push(pos);
    }
    if !current.is_empty() {
        lines_idx.push(current);
    }

    let mut placements: Vec<Placement> = Vec::new();
    let mut cross_cursor = 0.0f32;
    for (line_no, line) in lines_idx.iter().enumerate() {
        // Grow/shrink to fit the main size.
        let total: f32 = line.iter().map(|&p| main_sizes[p]).sum::<f32>()
            + main_gap * line.len().saturating_sub(1) as f32;
        let free = main_avail - total;
        if free > 0.0 {
            let grow_total: f32 = line
                .iter()
                .map(|&p| contents[order[p]].style.flex_grow)
                .sum();
            if grow_total > 0.0 {
                for &p in line {
                    main_sizes[p] += free * contents[order[p]].style.flex_grow / grow_total;
                }
            }
        } else if free < 0.0 {
            let shrink_total: f32 = line
                .iter()
                .map(|&p| contents[order[p]].style.flex_shrink * main_sizes[p])
                .sum();
            if shrink_total > 0.0 {
                for &p in line {
                    let factor =
                        contents[order[p]].style.flex_shrink * main_sizes[p] / shrink_total;
                    main_sizes[p] = (main_sizes[p] + free * factor).max(10.0);
                }
            }
        }
        // Cross sizes at final main sizes.
        let mut cross_sizes: Vec<f32> = Vec::new();
        let mut item_lines: Vec<Vec<Line>> = Vec::new();
        for &p in line {
            let i = order[p];
            if row {
                let (cross, lines) =
                    item_cross_size_v(&contents[i], main_sizes[p], pitch, vertical);
                // Explicit cross size (height in horizontal,
                // width in vertical) wins.
                let specified = if vertical {
                    contents[i].style.width
                } else {
                    contents[i].style.height
                };
                cross_sizes.push(specified.unwrap_or(cross).max(1.0));
                item_lines.push(lines);
            } else {
                let inline = specified_cross(contents, i, inline_avail, container, vertical);
                let (_, lines) = item_cross_size_v(&contents[i], inline, pitch, vertical);
                cross_sizes.push(inline);
                item_lines.push(lines);
            }
        }
        let line_cross = cross_sizes.iter().copied().fold(0.0, f32::max);
        // Justify along main.
        let used: f32 = line.iter().map(|&p| main_sizes[p]).sum::<f32>()
            + main_gap * line.len().saturating_sub(1) as f32;
        let (start, extra_gap) =
            justify_offsets(container.justify_content, main_avail - used, line.len());
        let mut main_cursor = start;
        let positions: Vec<usize> = if reverse {
            line.iter().rev().copied().collect()
        } else {
            line.clone()
        };
        // Map visual position back to line slot for sizes.
        let mut slot_of = std::collections::HashMap::new();
        for (slot, &p) in line.iter().enumerate() {
            slot_of.insert(p, slot);
        }
        for &p in &positions {
            let slot = slot_of[&p];
            let i = order[p];
            let align = contents[i]
                .style
                .align_self
                .unwrap_or(container.align_items);
            let mut cross_size = cross_sizes[slot];
            if align == AlignItems::Stretch && row {
                cross_size = line_cross;
            }
            let cross_off = align_offset(align, line_cross, cross_size);
            let (inline_pos, cross_pos, inline_size, cross_size) = if row {
                (
                    main_cursor,
                    cross_cursor + cross_off,
                    main_sizes[p],
                    cross_size,
                )
            } else {
                (
                    cross_cursor
                        + align_offset(align, cross_avail_flex.max(line_cross), cross_size),
                    main_cursor,
                    cross_size,
                    main_sizes[p],
                )
            };
            placements.push(Placement {
                idx: i,
                line_no,
                inline_pos,
                cross_pos,
                inline_size,
                cross_size,
                lines: std::mem::take(&mut item_lines[slot]),
            });
            main_cursor += main_sizes[p] + main_gap + extra_gap;
        }
        cross_cursor += line_cross + cross_gap;
    }
    // align-content: distribute leftover cross space between
    // flex lines when the container cross size is definite.
    if row && lines_idx.len() > 1 {
        if let Some(kind) = container.align_content {
            let used_cross = (cross_cursor - cross_gap).max(0.0);
            let free = cross_avail_flex - used_cross;
            if free > 0.0 && free < cross_avail_flex {
                let (start, extra) = justify_offsets(kind, free, lines_idx.len());
                for placement in &mut placements {
                    placement.cross_pos += start + extra * placement.line_no as f32;
                }
                cross_cursor += free;
            }
        }
    }
    let total_cross = if row {
        (cross_cursor - cross_gap).max(0.0)
    } else {
        // Column flex total cross is the main extent.
        placements
            .iter()
            .map(|p| p.cross_pos + p.cross_size)
            .fold(0.0, f32::max)
    };
    (placements, total_cross)
}

/// Inline (cross, for column flex) size of an item: specified
/// width/height, stretch to the container, or content size.
fn specified_cross(
    contents: &[BoxContent],
    i: usize,
    inline_avail: f32,
    container: &ComputedStyle,
    vertical: bool,
) -> f32 {
    let style = &contents[i].style;
    let specified = if vertical { style.height } else { style.width };
    if let Some(w) = specified {
        let w = if style.box_sizing != "border-box" {
            let (is, ie, _, _) = box_insets(style, vertical);
            w + is + ie
        } else {
            w
        };
        return w.clamp(10.0, inline_avail.max(10.0));
    }
    let align = style.align_self.unwrap_or(container.align_items);
    if align == AlignItems::Stretch {
        return inline_avail;
    }
    content_inline_size(&contents[i]).clamp(10.0, inline_avail.max(10.0))
}

fn layout_grid(
    contents: &[BoxContent],
    order: &[usize],
    container: &ComputedStyle,
    inline_avail: f32,
    pitch: f32,
    vertical: bool,
) -> (Vec<Placement>, f32) {
    let (row_gap, col_gap) = container.gap;
    let mut tracks = container.grid_template_columns.clone();
    if tracks.is_empty() {
        if let Some(first) = container.grid_template_areas.first() {
            tracks = vec![TrackSize::Fr(1.0); first.len().max(1)];
        } else if !container.grid_auto_columns.is_empty() {
            tracks = container.grid_auto_columns.clone();
        } else {
            tracks.push(TrackSize::Fr(1.0));
        }
    }
    let cols = tracks.len().min(64);
    // Resolve track sizes: fixed/percent first, auto from
    // content, fr shares the remainder.
    let mut sizes = vec![0.0f32; cols];
    let mut fr_total = 0.0f32;
    let mut fixed = col_gap * cols.saturating_sub(1) as f32;
    for (c, track) in tracks.iter().enumerate() {
        match track {
            TrackSize::Px(px) => {
                sizes[c] = *px;
                fixed += px;
            }
            TrackSize::Percent(pct) => {
                sizes[c] = inline_avail * pct / 100.0;
                fixed += sizes[c];
            }
            TrackSize::Fr(fr) => fr_total += fr,
            TrackSize::Auto => {
                let mut max_content = 10.0f32;
                for (n, &i) in order.iter().enumerate() {
                    if n % cols == c {
                        max_content = max_content.max(content_inline_size(&contents[i]));
                    }
                }
                sizes[c] = max_content.min(inline_avail);
                fixed += sizes[c];
            }
        }
    }
    if fr_total > 0.0 {
        let remaining = (inline_avail - fixed).max(0.0);
        for (c, track) in tracks.iter().enumerate() {
            if let TrackSize::Fr(fr) = track {
                sizes[c] = remaining * fr / fr_total;
            }
        }
    }
    let col_x: Vec<f32> = {
        let mut x = 0.0;
        sizes
            .iter()
            .map(|w| {
                let pos = x;
                x += w + col_gap;
                pos
            })
            .collect()
    };
    // Place items row-wise honouring column/row spans with an
    // occupancy grid.
    let mut occupied: Vec<Vec<bool>> = Vec::new();
    let mut cells: Vec<(usize, usize, usize, usize)> = Vec::new(); // idx,row,col,span
    let mut cursor_row = 0usize;
    let mut cursor_col = 0usize;
    let flow_column = container.grid_auto_flow.contains("column");
    let flow_dense = container.grid_auto_flow.contains("dense");
    let area_of = |name: &str| -> Option<(usize, usize, usize, usize)> {
        let mut found: Option<(usize, usize, usize, usize)> = None;
        for (r, row) in container.grid_template_areas.iter().enumerate() {
            for (c, cell) in row.iter().enumerate() {
                if cell == name {
                    match &mut found {
                        None => found = Some((r, c, 1, 1)),
                        Some((r0, c0, rs, cs)) => {
                            *rs = (*rs).max(r - *r0 + 1);
                            *cs = (*cs).max(c - *c0 + 1);
                        }
                    }
                }
            }
        }
        found
    };
    for &i in order {
        let style = &contents[i].style;
        let mut span = style.grid_column_span.clamp(1, cols);
        let mut row_span = style.grid_row_span.clamp(1, 64);
        // Explicit placement: grid-area name or line numbers
        // (negative lines count from the end).
        let explicit = style
            .grid_area
            .as_deref()
            .and_then(|name| area_of(name.trim()))
            .or_else(|| {
                let col = style.grid_column_start.map(|n| {
                    if n < 0 {
                        (cols as i64 + 1 + i64::from(n)).max(1) as usize - 1
                    } else {
                        (n.max(1) - 1) as usize
                    }
                });
                let row = style.grid_row_start.map(|n| (n.max(1) - 1) as usize);
                match (row, col) {
                    (Some(r), Some(c)) => Some((r, c, row_span, span)),
                    _ => None,
                }
            });
        if let Some((r, c, rs, cs)) = explicit {
            span = cs.clamp(1, cols);
            row_span = rs.clamp(1, 64);
            while occupied.len() <= r + row_span {
                occupied.push(vec![false; cols]);
            }
            for rr in 0..row_span {
                for cc in 0..span {
                    if c + cc < cols {
                        occupied[r + rr][c + cc] = true;
                    }
                }
            }
            cells.push((i, r, c.min(cols - 1), span));
            continue;
        }
        if flow_dense {
            cursor_row = 0;
            cursor_col = 0;
        }
        loop {
            if flow_column {
                // Column flow: fill down the rows first; the
                // row count comes from the template/areas or a
                // square-ish estimate.
                let flow_rows = container
                    .grid_template_rows
                    .len()
                    .max(container.grid_template_areas.len())
                    .max(1);
                if cursor_row + row_span > flow_rows {
                    cursor_row = 0;
                    cursor_col += 1;
                    if cursor_col + span > cols {
                        cursor_col = 0;
                        cursor_row = flow_rows;
                    }
                }
            } else if cursor_col + span > cols {
                cursor_col = 0;
                cursor_row += 1;
            }
            while occupied.len() <= cursor_row + row_span {
                occupied.push(vec![false; cols]);
            }
            let free = cursor_col + span <= cols
                && (0..row_span)
                    .all(|r| (0..span).all(|c| !occupied[cursor_row + r][cursor_col + c]));
            if free {
                break;
            }
            if flow_column {
                cursor_row += 1;
            } else {
                cursor_col += 1;
            }
            if cursor_row > 4096 || cursor_col > 4096 {
                break;
            }
        }
        for r in 0..row_span {
            for c in 0..span {
                if cursor_col + c < cols && cursor_row + r < occupied.len() {
                    occupied[cursor_row + r][cursor_col + c] = true;
                }
            }
        }
        cells.push((i, cursor_row, cursor_col.min(cols - 1), span));
        if flow_column {
            cursor_row += row_span;
        } else {
            cursor_col += span;
        }
    }
    let rows = cells.iter().map(|&(_, r, _, _)| r + 1).max().unwrap_or(0);
    // Item cross sizes and row heights.
    let mut item_data: Vec<(f32, f32, Vec<Line>)> = Vec::new(); // inline size, cross, lines
    for &(i, _, col, span) in &cells {
        let inline_size: f32 =
            sizes[col..col + span].iter().sum::<f32>() + col_gap * (span - 1) as f32;
        let (cross, lines) = item_cross_size_v(&contents[i], inline_size, pitch, vertical);
        item_data.push((inline_size, cross, lines));
    }
    let mut row_h = vec![0.0f32; rows];
    for (n, &(i, row, _, _)) in cells.iter().enumerate() {
        let row_span = contents[i].style.grid_row_span.clamp(1, 64);
        if row_span == 1 {
            row_h[row] = row_h[row].max(item_data[n].1);
        }
    }
    // grid-auto-rows sizes implicit rows.
    if let Some(TrackSize::Px(px)) = container.grid_auto_rows.first() {
        for h in row_h.iter_mut() {
            if *h == 0.0 {
                *h = *px;
            }
        }
    }
    // Explicit row tracks override auto heights.
    for (r, track) in container.grid_template_rows.iter().enumerate() {
        if r >= rows {
            break;
        }
        match track {
            TrackSize::Px(px) => row_h[r] = *px,
            TrackSize::Percent(pct) => row_h[r] = inline_avail * pct / 100.0,
            _ => {}
        }
    }
    let row_y: Vec<f32> = {
        let mut y = 0.0;
        row_h
            .iter()
            .map(|h| {
                let pos = y;
                y += h + row_gap;
                pos
            })
            .collect()
    };
    let mut placements = Vec::new();
    for (n, &(i, row, col, _)) in cells.iter().enumerate() {
        let (inline_size, cross, lines) = &item_data[n];
        let row_span = contents[i].style.grid_row_span.clamp(1, 64);
        let cell_cross: f32 = row_h[row..(row + row_span).min(rows)].iter().sum::<f32>()
            + row_gap * row_span.saturating_sub(1) as f32;
        let align = contents[i]
            .style
            .align_self
            .unwrap_or(container.align_items);
        let justify = match if contents[i].style.justify_self == "auto" {
            container.justify_items.as_str()
        } else {
            contents[i].style.justify_self.as_str()
        } {
            "start" | "flex-start" | "self-start" | "left" => AlignItems::Start,
            "end" | "flex-end" | "self-end" | "right" => AlignItems::End,
            "center" => AlignItems::Center,
            "baseline" => AlignItems::Baseline,
            _ => AlignItems::Stretch,
        };
        let (inline_pos, inline_size) = if justify == AlignItems::Stretch {
            (col_x[col], *inline_size)
        } else {
            let content_w = content_inline_size(&contents[i]).min(*inline_size);
            (
                col_x[col] + align_offset(justify, *inline_size, content_w),
                content_w,
            )
        };
        let cross_size = if align == AlignItems::Stretch {
            cell_cross
        } else {
            (*cross).min(cell_cross.max(*cross))
        };
        let _ = vertical;
        placements.push(Placement {
            idx: i,
            line_no: row,
            inline_pos,
            cross_pos: row_y[row] + align_offset(align, cell_cross, cross_size),
            inline_size,
            cross_size,
            lines: {
                let (is, ie, _, _) = box_insets(&contents[i].style, vertical);
                break_lines_styled(
                    &contents[i].items,
                    contents[i].align,
                    (inline_size - is - ie).max(10.0),
                    Some(&contents[i].style),
                )
            },
        });
        let _ = lines;
    }
    let total = row_y
        .last()
        .map(|y| y + row_h.last().copied().unwrap_or(0.0))
        .unwrap_or(0.0);
    (placements, total)
}

/// Lay out a single chapter. Pages carry the chapter's index, so
/// callers can cache per chapter and lay out lazily (first display
/// of a large book does not shape every chapter). Link targets
/// still resolve against the whole book.
pub(crate) fn layout_chapter(
    fs: &mut FontSystem,
    book: &Book,
    chapter_index: usize,
    settings: &LayoutSettings,
    font_aliases: &[FontAlias],
) -> LayoutOutcome {
    if chapter_index >= book.chapters.len() {
        return LayoutOutcome::default();
    }
    #[cfg(test)]
    TEST_CHAPTER_COUNTER.with(|c| {
        if let Some(counter) = c.borrow().as_ref() {
            counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    });
    layout_chapters(fs, book, settings, font_aliases, &[chapter_index])
}

/// Adjusted settings for asymmetric margins, or `None` when
/// the plain uniform margin already describes the request.
/// Returns the settings to typeset with and the y shift to
/// apply to the resulting pages.
fn adjusted_page_box(settings: &LayoutSettings, vertical: bool) -> Option<(LayoutSettings, f32)> {
    let sane = |v: f32| if v.is_finite() { v.max(0.0) } else { 0.0 };
    let base = sane(settings.margin);
    let mut top = settings.margin_top.map(sane).unwrap_or(base);
    let mut right = settings.margin_right.map(sane).unwrap_or(base);
    let mut bottom = settings.margin_bottom.map(sane).unwrap_or(base);
    let mut left = settings.margin_left.map(sane).unwrap_or(base);
    let gutter = sane(settings.gutter);
    match settings.page_side {
        PageSide::Single => {
            left += gutter / 4.0;
            right += gutter / 4.0;
        }
        PageSide::Left => right += gutter / 2.0,
        PageSide::Right => left += gutter / 2.0,
    }
    if let Some(max_len) = settings
        .max_line_length
        .filter(|v| v.is_finite() && *v > 0.0)
    {
        if vertical {
            let excess = settings.page_height - top - bottom - max_len;
            if excess > 0.0 {
                top += excess / 2.0;
                bottom += excess / 2.0;
            }
        } else {
            let excess = settings.page_width - left - right - max_len;
            if excess > 0.0 {
                left += excess / 2.0;
                right += excess / 2.0;
            }
        }
    }
    if top == base && right == base && bottom == base && left == base {
        return None;
    }
    // Keep a usable text area even for extreme margins.
    let cap_w = (settings.page_width / 3.0).max(0.0);
    let cap_h = (settings.page_height / 3.0).max(0.0);
    let left = left.min(cap_w);
    let right = right.min(cap_w);
    let top = top.min(cap_h);
    let bottom = bottom.min(cap_h);
    let mut adjusted = settings.clone();
    adjusted.margin = left;
    adjusted.margin_top = None;
    adjusted.margin_right = None;
    adjusted.margin_bottom = None;
    adjusted.margin_left = None;
    adjusted.gutter = 0.0;
    adjusted.max_line_length = None;
    adjusted.page_width = settings.page_width + left - right;
    adjusted.page_height = settings.page_height - top - bottom + 2.0 * left;
    Some((adjusted, top - left))
}

/// 文字のブロックの float の箱の、区間ごとの行（行の送り付き）と背景。
#[derive(Default)]
struct TextFloatPart {
    lines: Vec<(Line, f32)>,
    background: Option<[u8; 4]>,
    border: Option<(f32, [u8; 4])>,
    box_style: Option<Box<ComputedStyle>>,
}

/// 並べている最中の、文字のブロックの float。
struct ActiveTextFloat {
    group: u32,
    side: Float,
    width: f32,
    /// 後ろの箱の行を縮める量（行に沿う向きの頭側と終わり側）。
    inset_start: f32,
    inset_end: f32,
    /// まだ置いていない float の箱。後ろの箱の 1 行目を組むときに置く。
    pending: Option<Vec<TextFloatPart>>,
    span: usize,
    /// float を置いたページの番号と、float の箱の終わり（`cursor` の値）、置いたときの行の番号。
    page_idx: usize,
    bottom: f32,
    line_no0: usize,
}

/// ブロックの背景と枠の表示項目。`rect` は（左, 上, 右, 下）。
fn block_box_items(
    style: Option<&ComputedStyle>,
    background: Option<[u8; 4]>,
    border: Option<(f32, [u8; 4])>,
    rect: (f32, f32, f32, f32),
    book: &Book,
    bg_cache: &mut HashMap<String, Option<ImageHandle>>,
) -> Vec<DisplayItem> {
    let (x0, y0, x1, y1) = rect;
    if let Some(st) = style {
        let (bg, border_img, mask_img) = box_images(st, book, bg_cache);
        return paint_box(
            st,
            x0,
            y0,
            x1 - x0,
            y1 - y0,
            bg.as_ref(),
            border_img.as_ref(),
            mask_img.as_ref(),
        );
    }
    let mut rects = Vec::new();
    if let Some(color) = background {
        rects.push(DisplayItem::Rect(RectPlacement::new(
            x0,
            y0,
            x1 - x0,
            y1 - y0,
            color.into(),
        )));
    }
    if let Some((bw, color)) = border {
        for (x, y, w, h) in [
            (x0, y0, x1 - x0, bw),
            (x0, y1 - bw, x1 - x0, bw),
            (x0, y0, bw, y1 - y0),
            (x1 - bw, y0, bw, y1 - y0),
        ] {
            rects.push(DisplayItem::Rect(RectPlacement::new(
                x,
                y,
                w,
                h,
                color.into(),
            )));
        }
    }
    rects
}

fn layout_chapters(
    fs: &mut FontSystem,
    book: &Book,
    settings: &LayoutSettings,
    font_aliases: &[FontAlias],
    range: &[usize],
) -> LayoutOutcome {
    let _budget = DecodeBudgetGuard::per_chapter();
    let _match_work =
        crate::css::MatchWorkGuard::per_chapter(crate::css::MAX_MATCH_WORK_PER_CHAPTER);
    CUT.with(|c| c.set(None));
    let mut pages = layout_chapters_inner(fs, book, settings, font_aliases, range, true, None);
    // The pages are composed now: put each page's items in painting order.
    for page in &mut pages {
        page.sort_by_paint_order();
    }
    let cut = CUT.with(|c| c.take());
    LayoutOutcome { pages, cut }
}

fn layout_chapters_inner(
    fs: &mut FontSystem,
    book: &Book,
    settings: &LayoutSettings,
    font_aliases: &[FontAlias],
    range: &[usize],
    apply_page_margins: bool,
    parsed_css: Option<StyleSheet>,
) -> Vec<Page> {
    let vertical = match settings.writing_mode {
        Some(WritingMode::Vertical) => true,
        Some(WritingMode::Horizontal) => false,
        None => book.vertical,
    };
    let mut parsed_css = parsed_css;
    // Per-side margins / gutter / max line length: typeset in
    // an adjusted page box with a uniform margin, then shift
    // the display list into place. The text area is exact;
    // CSS viewport units see the adjusted box (documented).
    // `@page { margin: t r b l }` per-side margins route
    // through the adjusted page box (exact text area), unless
    // the reader settings already specify per-side margins.
    if apply_page_margins
        && settings.margin_top.is_none()
        && settings.margin_right.is_none()
        && settings.margin_bottom.is_none()
        && settings.margin_left.is_none()
    {
        let sheet = parsed_css.get_or_insert_with(|| StyleSheet::parse(&book.css));
        let ctx = ResolveContext {
            root_font_size: settings.font_size,
            page_width: settings.page_width,
            page_height: settings.page_height,
            font_size_cap: settings.font_size_cap(),
            line_height: 1.8,
            root_line_height: 1.8,
        };
        if let Some(m) = sheet
            .page_margins(&ctx)
            .filter(|m| m.iter().any(|v| *v > 0.0))
        {
            if m.iter().any(|v| (*v - m[0]).abs() > 0.5) {
                let mut sided = settings.clone();
                sided.margin_top = Some(m[0]);
                sided.margin_right = Some(m[1]);
                sided.margin_bottom = Some(m[2]);
                sided.margin_left = Some(m[3]);
                return layout_chapters_inner(
                    fs,
                    book,
                    &sided,
                    font_aliases,
                    range,
                    false,
                    parsed_css,
                );
            }
        }
    }
    if let Some((adjusted, dy)) = adjusted_page_box(settings, vertical) {
        let mut pages =
            layout_chapters_inner(fs, book, &adjusted, font_aliases, range, false, parsed_css);
        for page in &mut pages {
            page.width = settings.page_width;
            page.height = settings.page_height;
            if dy != 0.0 {
                page.translate(0.0, dy);
            }
        }
        return pages;
    }
    #[cfg(test)]
    crate::book::fault::check("layout");
    debug_rss("layout start");
    let css = parsed_css.unwrap_or_else(|| StyleSheet::parse(&book.css));
    debug_rss("css parsed");
    let resolve_ctx = ResolveContext {
        root_font_size: settings.font_size,
        page_width: settings.page_width,
        page_height: settings.page_height,
        font_size_cap: settings.font_size_cap(),
        line_height: if vertical { 1.9 } else { 1.8 },
        root_line_height: if vertical { 1.9 } else { 1.8 },
    };
    let body_path = vec![ElemRef {
        tag: "body".to_string(),
        class: None,
        id: None,
        style: None,
        href: None,
        colspan: 1,
        rowspan: 1,
        epub_type: None,
        ..ElemRef::default()
    }];
    let body_style = css.resolve_path(&body_path, &resolve_ctx);
    let pitch = settings
        .line_pitch
        .unwrap_or_else(|| {
            body_style.font_size
                * body_style
                    .line_height
                    .unwrap_or(if vertical { 1.9 } else { 1.8 })
        })
        .clamp(1.0, settings.font_size_cap().max(1.0));
    // `@page { margin: ... }` overrides the reader margin.
    // Asymmetric margins were routed through the adjusted
    // page box above; here the uniform case remains.
    let margin = css
        .page_margins(&resolve_ctx)
        .map(|m| m.iter().copied().fold(0.0, f32::max))
        .filter(|m| *m > 0.0)
        .unwrap_or_else(|| settings.margin.max(0.0));
    let text_w = (settings.page_width - margin * 2.0).max(10.0);
    let text_h = (settings.page_height - margin * 2.0).max(10.0);

    let mut shaper = Shaper::new(fs).with_own_fonts(font_aliases);
    let mut image_cache: HashMap<String, Option<ImageHandle>> = HashMap::new();
    let mut bg_cache: HashMap<String, Option<ImageHandle>> = HashMap::new();
    let mut svg_fonts: SvgFontCache = None;
    let mut segments: Vec<Segment> = Vec::new();
    // Chapter-declared stylesheets (link/style/@import) replace
    // the book-wide sheet for that chapter; parsed once per
    // distinct chapter sheet in this range.
    let mut chapter_sheets: HashMap<usize, std::sync::Arc<StyleSheet>> = HashMap::new();
    // 組版する章のアンカーはブロック解析と同時に得ておき、章内リンクの解決で再利用する。
    let mut anchors_cache: HashMap<usize, HashMap<String, usize>> = HashMap::new();
    for (n, &i) in range.iter().enumerate() {
        let chapter = &book.chapters[i];
        if n > 0 {
            segments.push(Segment::PageBreak(None));
        }
        let chapter_sheet = book
            .chapter_css
            .get(i)
            .and_then(|o| o.as_ref())
            .map(|text| {
                chapter_sheets
                    .entry(i)
                    .or_insert_with(|| std::sync::Arc::new(StyleSheet::parse(text)))
                    .clone()
            });
        let active_sheet = chapter_sheet.as_deref().unwrap_or(&css);
        debug_rss("before parse_blocks");
        let (blocks, chapter_anchors) = crate::html::parse_blocks_for_layout(
            &chapter.xhtml,
            &chapter.href,
            active_sheet.selector_relations(),
        );
        anchors_cache.insert(i, chapter_anchors);
        debug_rss("blocks parsed");
        segments.extend(chapter_segments(
            &mut shaper,
            i,
            &blocks,
            book,
            settings,
            active_sheet,
            &resolve_ctx,
            font_aliases,
            vertical,
            &mut image_cache,
            &mut svg_fonts,
            LineExtent {
                pitch,
                length: if vertical { text_h } else { text_w },
            },
        ));
    }

    debug_rss("segments built");
    let mut segments = merge_multicol_segments(segments);
    debug_rss("segments merged");

    let mut pages: Vec<Page> = Vec::new();
    // Block images as (index of the page they land on, offset in the chapter's
    // text), to give a page that holds no text the position of its image.
    let mut image_marks: Vec<(usize, usize)> = Vec::new();
    let mut page = Page {
        width: settings.page_width,
        height: settings.page_height,
        items: Vec::new(),
        links: Vec::new(),
        chapter_index: range.first().copied().unwrap_or(0),
        char_start: CharOffset::new(0),
        char_end: CharOffset::new(0),
        vertical,
        background: settings
            .background_color
            .or(body_style.background_color.map(Color::from)),
        lease: None,
    };
    // Cursor: cross-axis position in px from the start edge
    // (right edge for vertical, top for horizontal). Columns/rows
    // advance by their own width, so heading lines get more room.
    let mut cursor = 0.0f32;
    let lines_per_page = if vertical {
        (text_w / pitch).floor().max(1.0) as usize
    } else {
        (text_h / pitch).floor().max(1.0) as usize
    };

    let new_page = |pages: &mut Vec<Page>, page: &mut Page, cursor: &mut f32| {
        push_page(pages, page, cursor, settings);
    };

    // Active floats: each covers a range of line numbers on the
    // current page and shortens/offsets those lines. A new float
    // queues after existing ones, except a horizontal float on the
    // opposite side, which shares the same rows.
    struct FloatState {
        start_line: usize,
        span: usize,
        /// Vertical: image height + gap (text starts below it).
        /// Horizontal: image width + gap (text narrows by it).
        offset: f32,
        side: Float,
    }
    let mut floats: Vec<FloatState> = Vec::new();
    let mut line_no = 0usize;
    // 文字のブロックの float: 並べている組と、並べるのをやめた組。
    let mut text_float: Option<ActiveTextFloat> = None;
    let mut rejected_text_float: Option<u32> = None;

    // ページ数の上限。細工された本（終わらない改ページや画像）がページを
    // 際限なく作らないようにする。
    // 表示項目の上限は 1 回の組版ぶん。ページ数の上限だけではメモリを抑えられない
    // （1 ページに多くの項目が入る）ので、出力が増え続ける本はここで打ち切る。
    // 残りは捨て、ここまでに組めたページを返す。
    // どちらで止まったかは `note_cut` で控え、呼び出し元が知らせにする。
    let page_ceiling = max_pages();
    let item_ceiling = max_display_items();
    let mut counted_pages = 0usize;
    let mut finished_items = 0usize;
    let mut seg_idx = 0usize;
    // 表示項目を手放した区間の数。`seg_idx` より前の区間は読み終えている。
    let mut released_segments = 0usize;
    while seg_idx < segments.len() && pages.len() < page_ceiling {
        // 改ページは `seg_idx` より前の区間を読み返さない（先読みもすべて
        // `seg_idx` を進めて消費する）。読み終えた区間の表示項目はここで
        // 手放し、章全体の中間データが組み終わるまで残らないようにする。
        // 改ページが前の区間を読み返すようになったら、この解放を外すこと。
        while released_segments < seg_idx {
            if let Segment::Text { items, .. } = &mut segments[released_segments] {
                *items = Vec::new();
            }
            released_segments += 1;
        }
        while counted_pages < pages.len() {
            finished_items += pages[counted_pages].items.len();
            counted_pages += 1;
        }
        if finished_items + page.items.len() >= item_ceiling {
            note_cut(LayoutCeiling::DisplayItems(item_ceiling));
            break;
        }
        let segment = &segments[seg_idx];
        seg_idx += 1;
        // Flex/grid container: consecutive segments tagged with
        // the same container form one box.
        let container_key = match segment {
            Segment::Text {
                container: Some(tag),
                ..
            } => Some(tag.key.clone()),
            Segment::Image {
                container: Some(tag),
                ..
            } => Some(tag.key.clone()),
            _ => None,
        };
        if let Some(key) = container_key {
            let mut group: Vec<&Segment> = vec![segment];
            while seg_idx < segments.len() {
                let next_key = match &segments[seg_idx] {
                    Segment::Text {
                        container: Some(tag),
                        ..
                    } => Some(&tag.key),
                    Segment::Image {
                        container: Some(tag),
                        ..
                    } => Some(&tag.key),
                    _ => None,
                };
                if next_key == Some(&key) {
                    group.push(&segments[seg_idx]);
                    seg_idx += 1;
                } else {
                    break;
                }
            }
            // Build item contents: new_item starts an item,
            // continuation segments merge into it.
            let mut contents: Vec<BoxContent> = Vec::new();
            let mut container_style: Option<ComputedStyle> = None;
            let mut chapter = 0usize;
            for seg in &group {
                match seg {
                    Segment::Text {
                        items,
                        align,
                        chapter: ch,
                        background,
                        border,
                        radius,
                        container: Some(tag),
                        ..
                    } => {
                        chapter = *ch;
                        container_style = Some(tag.container.clone());
                        if tag.new_item || contents.is_empty() {
                            contents.push(BoxContent {
                                items: items.clone(),
                                align: *align,
                                image: None,
                                style: tag.item.clone(),
                                background: *background,
                                border: *border,
                                radius: *radius,
                                radii: tag.item.border_radii,
                                gradient: tag.item.background_gradient.clone(),
                                shadow: tag.item.box_shadow.clone(),
                                transform: None,
                                clip: tag.item.clip_path.clone(),
                                filter: tag.item.filter.clone(),
                                z_index: tag.item.z_index,
                                blend_mode: tag.item.mix_blend_mode.clone(),
                                mask: tag.item.mask_gradient.clone(),
                                backdrop_filter: tag.item.backdrop_filter.clone(),
                            });
                        } else if let Some(last) = contents.last_mut() {
                            last.items.push(Item::Break);
                            last.items.extend(items.iter().cloned());
                        }
                    }
                    Segment::Image {
                        image,
                        chapter: ch,
                        href,
                        alt,
                        container: Some(tag),
                        ..
                    } => {
                        chapter = *ch;
                        container_style = Some(tag.container.clone());
                        contents.push(BoxContent {
                            items: Vec::new(),
                            align: TextAlign::Start,
                            image: Some((image.clone(), href.clone(), alt.clone())),
                            style: tag.item.clone(),
                            background: None,
                            border: None,
                            radius: tag.item.border_radius,
                            radii: tag.item.border_radii,
                            gradient: tag.item.background_gradient.clone(),
                            shadow: tag.item.box_shadow.clone(),
                            transform: None,
                            clip: tag.item.clip_path.clone(),
                            filter: tag.item.filter.clone(),
                            z_index: tag.item.z_index,
                            blend_mode: tag.item.mix_blend_mode.clone(),
                            mask: tag.item.mask_gradient.clone(),
                            backdrop_filter: tag.item.backdrop_filter.clone(),
                        });
                    }
                    _ => {}
                }
            }
            if let Some(container_style) = container_style {
                if page.items.is_empty() {
                    page.chapter_index = chapter;
                }
                floats.clear();
                let inline_avail = if vertical { text_h } else { text_w };
                let cross_full = if vertical { text_w } else { text_h };
                let (placements, total_cross) = layout_container(
                    &contents,
                    &container_style,
                    inline_avail,
                    cross_full,
                    pitch,
                    vertical,
                );
                // Paginate by cross bands: whole box to the next
                // page when it fits there, otherwise split at
                // placement boundaries.
                let mut remaining: Vec<Placement> = placements;
                let mut cross_shift = 0.0f32;
                loop {
                    let avail = cross_full - cursor;
                    let band_end = remaining
                        .iter()
                        .map(|p| p.cross_pos + p.cross_size)
                        .fold(0.0, f32::max);
                    if cursor > 0.0
                        && band_end - cross_shift > avail + 0.5
                        && band_end - cross_shift <= cross_full + 0.5
                    {
                        line_no = 0;
                        new_page(&mut pages, &mut page, &mut cursor);
                        continue;
                    }
                    let mut here: Vec<Placement> = Vec::new();
                    let mut rest: Vec<Placement> = Vec::new();
                    for p in remaining {
                        if p.cross_pos - cross_shift + p.cross_size <= avail + 0.5
                            || here.is_empty()
                        {
                            here.push(p);
                        } else {
                            rest.push(p);
                        }
                    }
                    let here_end = here
                        .iter()
                        .map(|p| p.cross_pos + p.cross_size)
                        .fold(cross_shift, f32::max);
                    for placement in &here {
                        let content = &contents[placement.idx];
                        let cross_rel = placement.cross_pos - cross_shift;
                        // Box background/border behind the item.
                        let (is, ie, cs, ce) = box_insets(&content.style, vertical);
                        let (bx, by, bw, bh) = if vertical {
                            (
                                settings.page_width
                                    - margin
                                    - cursor
                                    - cross_rel
                                    - placement.cross_size,
                                margin + placement.inline_pos,
                                placement.cross_size,
                                placement.inline_size,
                            )
                        } else {
                            (
                                margin + placement.inline_pos,
                                margin + cursor + cross_rel,
                                placement.inline_size,
                                placement.cross_size,
                            )
                        };
                        let item_start = page.items.len();
                        if style_has_box(&content.style)
                            || content.background.is_some()
                            || content.border.is_some()
                        {
                            let (bg, border_img, mask_img) =
                                box_images(&content.style, book, &mut bg_cache);
                            page.items.extend(paint_box(
                                &content.style,
                                bx,
                                by,
                                bw,
                                bh,
                                bg.as_ref(),
                                border_img.as_ref(),
                                mask_img.as_ref(),
                            ));
                        }
                        if let Some((img, href, alt)) = &content.image {
                            let (ix, iy, iw2, ih2) = if vertical {
                                (
                                    settings.page_width
                                        - margin
                                        - cursor
                                        - cross_rel
                                        - placement.cross_size,
                                    margin + placement.inline_pos,
                                    placement.cross_size,
                                    placement.inline_size,
                                )
                            } else {
                                (
                                    margin + placement.inline_pos,
                                    margin + cursor + cross_rel,
                                    placement.inline_size,
                                    placement.cross_size,
                                )
                            };
                            page.items.push(DisplayItem::Image(ImagePlacement {
                                rect: Rect {
                                    x: ix + if vertical { ce } else { is },
                                    y: iy + if vertical { is } else { cs },
                                    width: (iw2 - if vertical { cs + ce } else { is + ie })
                                        .max(1.0),
                                    height: (ih2 - if vertical { is + ie } else { cs + ce })
                                        .max(1.0),
                                },
                                image: img.clone(),
                                meta: Some(Box::new(ImageMeta {
                                    href: href.clone(),
                                    alt: alt.clone(),
                                    crop: None,
                                })),
                                intrinsic_width: img.width(),
                                intrinsic_height: img.height(),
                                corner_radius: content.radius,
                                effects: DisplayEffects {
                                    shadow: content.shadow.clone(),
                                    transform: resolve_transform(
                                        &content.style.transform,
                                        content.style.transform_origin,
                                        iw2,
                                        ih2,
                                    ),
                                    clip: content.clip.clone(),
                                    filter: content.filter.clone(),
                                    blend_mode: content
                                        .blend_mode
                                        .as_deref()
                                        .and_then(BlendMode::from_css),
                                    mask: content.mask.clone(),
                                    ..DisplayEffects::default()
                                }
                                .into_arc(),
                                z_index: content.z_index,
                            }));
                        }
                        for (li, line) in placement.lines.iter().enumerate() {
                            if vertical {
                                let x_center = settings.page_width
                                    - margin
                                    - cursor
                                    - cross_rel
                                    - cs
                                    - li as f32 * pitch
                                    - pitch / 2.0;
                                emit_column(
                                    &mut page,
                                    line,
                                    x_center,
                                    margin + placement.inline_pos + is,
                                    (placement.inline_size - is - ie).max(10.0),
                                );
                            } else {
                                emit_row(
                                    &mut page,
                                    line,
                                    margin + cursor + cross_rel + cs + li as f32 * pitch,
                                    margin + placement.inline_pos + is,
                                    pitch,
                                    (placement.inline_size - is - ie).max(10.0),
                                );
                            }
                        }
                        // Block paint (transform/clip/filter/z)
                        // and relative/sticky offset.
                        apply_block_paint(
                            &mut page.items[item_start..],
                            &content.style,
                            bx,
                            by,
                            bw,
                            bh,
                        );
                        if matches!(
                            content.style.position,
                            Position::Relative | Position::Sticky
                        ) {
                            let dx = content.style.inset[3]
                                .unwrap_or_else(|| -content.style.inset[1].unwrap_or(0.0));
                            let dy = content.style.inset[0]
                                .unwrap_or_else(|| -content.style.inset[2].unwrap_or(0.0));
                            shift_items(&mut page.items[item_start..], dx, dy);
                        }
                    }
                    cursor += here_end - cross_shift;
                    line_no += ((here_end - cross_shift) / pitch).ceil() as usize;
                    if rest.is_empty() {
                        break;
                    }
                    cross_shift = here_end;
                    remaining = rest;
                    line_no = 0;
                    new_page(&mut pages, &mut page, &mut cursor);
                }
                let _ = total_cross;
            }
            continue;
        }
        // Element-level writing-mode box.
        if let Segment::Text {
            items,
            align,
            chapter,
            writing_override: Some(want_vertical),
            box_style,
            ..
        } = segment
        {
            if page.items.is_empty() {
                page.chapter_index = *chapter;
            }
            floats.clear();
            if *want_vertical {
                // Vertical box in a horizontal book: columns
                // right-to-left, column length = remaining page
                // height (or full height on a fresh page).
                let avail_h = text_h - cursor;
                let col_len = if avail_h < pitch * 4.0 && cursor > 0.0 {
                    line_no = 0;
                    new_page(&mut pages, &mut page, &mut cursor);
                    text_h
                } else {
                    avail_h.max(pitch)
                };
                let style = box_style.as_deref();
                let (is, ie, cs, ce) = style
                    .map(|st| box_insets(st, true))
                    .unwrap_or((0.0, 0.0, 0.0, 0.0));
                let lines = break_lines_styled(items, *align, (col_len - is - ie).max(10.0), style);
                let box_w = (lines.len() as f32 * pitch + cs + ce).min(text_w);
                let box_h = (lines
                    .iter()
                    .map(|l| l.items.iter().map(|i| i.advance()).sum::<f32>())
                    .fold(0.0, f32::max)
                    + is
                    + ie)
                    .min(col_len);
                let item_start = page.items.len();
                if let Some(st) = style {
                    let (bg, border_img, mask_img) = box_images(st, book, &mut bg_cache);
                    page.items.extend(paint_box(
                        st,
                        margin,
                        margin + cursor,
                        box_w,
                        box_h,
                        bg.as_ref(),
                        border_img.as_ref(),
                        mask_img.as_ref(),
                    ));
                }
                for (li, line) in lines.iter().enumerate() {
                    let x_center = margin + box_w - cs - li as f32 * pitch - pitch / 2.0;
                    emit_column(
                        &mut page,
                        line,
                        x_center,
                        margin + cursor + is,
                        (col_len - is - ie).max(10.0),
                    );
                }
                if let Some(st) = style {
                    apply_block_paint(
                        &mut page.items[item_start..],
                        st,
                        margin,
                        margin + cursor,
                        box_w,
                        box_h,
                    );
                    if matches!(st.position, Position::Relative) {
                        let dx = st.inset[3].unwrap_or_else(|| -st.inset[1].unwrap_or(0.0));
                        let dy = st.inset[0].unwrap_or_else(|| -st.inset[2].unwrap_or(0.0));
                        shift_items(&mut page.items[item_start..], dx, dy);
                    }
                }
                cursor += box_h + pitch * 0.5;
                line_no += (box_h / pitch).ceil() as usize;
            } else {
                // Horizontal box in a vertical book: rows
                // top-to-bottom in a box at the current column
                // position; following columns continue left of it.
                let style = box_style.as_deref();
                let (is, ie, cs, ce) = style
                    .map(|st| box_insets(st, false))
                    .unwrap_or((0.0, 0.0, 0.0, 0.0));
                let lines =
                    break_lines_styled(items, *align, (text_w * 0.85 - is - ie).max(10.0), style);
                let box_w = (lines
                    .iter()
                    .map(|l| l.items.iter().map(|i| i.advance()).sum::<f32>())
                    .fold(0.0, f32::max)
                    + is
                    + ie)
                    .clamp(pitch, text_w);
                let box_h = lines.len() as f32 * pitch + cs + ce;
                if cursor > 0.0 && cursor + box_w > text_w + 0.5 && box_w <= text_w {
                    line_no = 0;
                    new_page(&mut pages, &mut page, &mut cursor);
                }
                let x0 = settings.page_width - margin - cursor - box_w;
                let item_start = page.items.len();
                if let Some(st) = style {
                    let (bg, border_img, mask_img) = box_images(st, book, &mut bg_cache);
                    page.items.extend(paint_box(
                        st,
                        x0,
                        margin,
                        box_w,
                        box_h,
                        bg.as_ref(),
                        border_img.as_ref(),
                        mask_img.as_ref(),
                    ));
                }
                for (li, line) in lines.iter().enumerate() {
                    emit_row(
                        &mut page,
                        line,
                        margin + cs + li as f32 * pitch,
                        x0 + is,
                        pitch,
                        (box_w - is - ie).max(10.0),
                    );
                }
                if let Some(st) = style {
                    apply_block_paint(&mut page.items[item_start..], st, x0, margin, box_w, box_h);
                    if matches!(st.position, Position::Relative) {
                        let dx = st.inset[3].unwrap_or_else(|| -st.inset[1].unwrap_or(0.0));
                        let dy = st.inset[0].unwrap_or_else(|| -st.inset[2].unwrap_or(0.0));
                        shift_items(&mut page.items[item_start..], dx, dy);
                    }
                }
                cursor += box_w + pitch * 0.5;
                line_no += (box_w / pitch).ceil() as usize;
            }
            continue;
        }
        // Consecutive table rows form one table.
        if matches!(
            segment,
            Segment::Text {
                table_row: true,
                ..
            }
        ) {
            let mut rows: Vec<TableRow> = Vec::new();
            let mut chapter = 0usize;
            let table_style = match segment {
                Segment::Text { box_style, .. } => box_style.clone(),
                _ => None,
            };
            let mut collect = |seg: &Segment| {
                if let Segment::Text {
                    items,
                    chapter: ch,
                    border,
                    ..
                } = seg
                {
                    chapter = *ch;
                    let mut cells: Vec<TableCell> = Vec::new();
                    let mut current: Vec<Item> = Vec::new();
                    for item in items {
                        match item {
                            Item::CellEnd {
                                background,
                                border: cell_border,
                                padding,
                                colspan,
                                rowspan,
                                width,
                                min_width,
                                max_width,
                            } => {
                                cells.push(TableCell {
                                    items: std::mem::take(&mut current),
                                    background: *background,
                                    border: *cell_border,
                                    padding: *padding,
                                    colspan: *colspan,
                                    rowspan: *rowspan,
                                    width: *width,
                                    min_width: *min_width,
                                    max_width: *max_width,
                                });
                            }
                            Item::Break => {}
                            other => current.push(other.clone()),
                        }
                    }
                    if !current.is_empty() {
                        cells.push(TableCell {
                            items: current,
                            background: None,
                            border: None,
                            padding: 0.0,
                            colspan: 1,
                            rowspan: 1,
                            width: None,
                            min_width: None,
                            max_width: None,
                        });
                    }
                    rows.push(TableRow {
                        cells,
                        border: *border,
                    });
                }
            };
            collect(segment);
            while seg_idx < segments.len()
                && matches!(
                    &segments[seg_idx],
                    Segment::Text {
                        table_row: true,
                        ..
                    }
                )
            {
                collect(&segments[seg_idx]);
                seg_idx += 1;
            }
            if page.items.is_empty() {
                page.chapter_index = chapter;
            }
            floats.clear();
            emit_table(
                &mut pages,
                &mut page,
                &mut cursor,
                &rows,
                settings,
                margin,
                pitch,
                text_w,
                text_h,
                vertical,
                table_style.as_deref(),
            );
            continue;
        }
        // 文字のブロックの float（ラベルの箱）: 行を組んで預け、後ろの箱の 1 行目を組むときに
        // 置く。置けない形なら、普通のブロックとして組む。
        if let Segment::Text {
            text_float: Some(tag),
            ..
        } = segment
        {
            if tag.role == TextFloatRole::Float && rejected_text_float != Some(tag.group) {
                let (group, side, width, gap) = (tag.group, tag.side, tag.width, tag.gap);
                let first = seg_idx - 1;
                let in_group = |seg: &Segment, role: TextFloatRole| {
                    matches!(seg, Segment::Text { text_float: Some(t), .. }
                        if t.group == group && t.role == role)
                };
                let mut end = seg_idx;
                while end < segments.len() && in_group(&segments[end], TextFloatRole::Float) {
                    end += 1;
                }
                let has_beside = segments
                    .get(end)
                    .is_some_and(|seg| in_group(seg, TextFloatRole::Beside));
                floats.retain(|f| f.start_line + f.span > line_no);
                let inline_full = if vertical { text_h } else { text_w };
                let cross_full = if vertical { text_w } else { text_h };
                let mut parts: Vec<TextFloatPart> = Vec::new();
                let mut height = 0.0f32;
                let usable = has_beside
                    && floats.is_empty()
                    && text_float.is_none()
                    && inline_full - (width + gap) >= 2.0 * settings.font_size;
                if usable {
                    for seg in &segments[first..end] {
                        if let Segment::Text {
                            items,
                            align,
                            background,
                            border,
                            box_style,
                            heading,
                            ..
                        } = seg
                        {
                            // 字下げは、ラベルの字を下げないよう使わない。
                            let items: Vec<Item> = items
                                .iter()
                                .filter(|i| !matches!(i, Item::Indent(_)))
                                .cloned()
                                .collect();
                            let mut lines = Vec::new();
                            for line in break_lines(&items, *align, width) {
                                let mut advance = line_cross_advance(&line, pitch);
                                if *heading {
                                    advance = (advance / pitch).ceil() * pitch;
                                }
                                height += advance;
                                lines.push((line, advance));
                            }
                            parts.push(TextFloatPart {
                                lines,
                                background: *background,
                                border: *border,
                                box_style: box_style.clone(),
                            });
                        }
                    }
                }
                if usable && height > 0.0 && height <= cross_full + 0.5 {
                    let span = ((height / pitch).ceil() as usize).max(1);
                    let (inset_start, inset_end) = if !vertical && side == Float::Right {
                        (0.0, width + gap)
                    } else {
                        (width + gap, 0.0)
                    };
                    text_float = Some(ActiveTextFloat {
                        group,
                        side,
                        width,
                        inset_start,
                        inset_end,
                        pending: Some(parts),
                        span,
                        page_idx: 0,
                        bottom: 0.0,
                        line_no0: 0,
                    });
                    seg_idx = end;
                    continue;
                }
                rejected_text_float = Some(group);
            }
        }
        match segment {
            Segment::PageBreak(parity) => {
                floats.clear();
                line_no = 0;
                new_page(&mut pages, &mut page, &mut cursor);
                // recto = odd (1-based) page, verso = even:
                // insert a blank page when parity mismatches.
                if let Some(want) = parity {
                    let page_no = pages.len() + 1;
                    let is_recto = page_no % 2 == 1;
                    if (want == "recto") != is_recto {
                        new_page(&mut pages, &mut page, &mut cursor);
                    }
                }
            }
            Segment::Text {
                items,
                align,
                chapter,
                background,
                border,
                table_row: _,
                clear,
                columns,
                hanging,
                block_before,
                block_after,
                heading,
                radius: _,
                break_inside_avoid,
                orphans,
                widows,
                box_style,
                first_line,
                text_float: seg_text_float,
                ..
            } => {
                if page.items.is_empty() {
                    page.chapter_index = *chapter;
                }
                // 後ろの箱の区間は、float の幅と余白だけ縮める（`hanging` に足す）。
                let beside_group = seg_text_float
                    .as_deref()
                    .filter(|t| t.role == TextFloatRole::Beside)
                    .map(|t| t.group);
                let (inset_start, inset_end, beside_active) = match (&text_float, beside_group) {
                    (Some(a), Some(g)) if a.group == g => (a.inset_start, a.inset_end, true),
                    _ => (0.0, 0.0, false),
                };
                // `clear`: push the cursor past the matching
                // floats so this block starts below them. Vertical
                // floats sit at the column head regardless of side,
                // so any clear value clears them all there.
                if *clear != Clear::None {
                    let matches_side = |side: Float| {
                        vertical
                            || *clear == Clear::Both
                            || (*clear == Clear::Left && side == Float::Left)
                            || (*clear == Clear::Right && side == Float::Right)
                    };
                    let target = floats
                        .iter()
                        .filter(|f| matches_side(f.side))
                        .map(|f| f.start_line + f.span)
                        .max();
                    if let Some(target) = target {
                        if target > line_no {
                            cursor += (target - line_no) as f32 * pitch;
                            line_no = target;
                        }
                    }
                    floats.retain(|f| !matches_side(f.side));
                }
                if page.items.is_empty() {
                    page.chapter_index = *chapter;
                }
                // Block-direction margin: cross-axis space
                // before the block (collapsed at page start).
                if *block_before > 0.0 && cursor > 0.0 {
                    cursor += block_before;
                }
                // break-inside: avoid — move the whole block to
                // the next page when it fits there but not here.
                if *break_inside_avoid && cursor > 0.0 && columns.is_none() {
                    let full_len = if vertical { text_h } else { text_w };
                    let cross_full = if vertical { text_w } else { text_h };
                    let lines = break_lines(items, *align, full_len);
                    let needed: f32 = lines.iter().map(|l| line_cross_advance(l, pitch)).sum();
                    if needed <= cross_full && cursor + needed > cross_full + 0.5 {
                        floats.clear();
                        line_no = 0;
                        new_page(&mut pages, &mut page, &mut cursor);
                    }
                }
                // orphans/widows: keep at least `orphans` lines
                // of the block on this page and `widows` lines
                // together on the next. The streaming breaker
                // cannot look ahead, so when the block would
                // strand too few lines here (or leave a widow
                // and the whole block fits one page) it moves
                // to the next page whole.
                if cursor > 0.0 && columns.is_none() && (*orphans > 1 || *widows > 1) {
                    let full_len = if vertical { text_h } else { text_w };
                    let cross_full = if vertical { text_w } else { text_h };
                    let total = break_lines(items, *align, full_len).len();
                    let fitting = ((cross_full - cursor) / pitch).floor() as usize;
                    let orphan_violation = total > fitting && fitting < *orphans;
                    let widow_violation =
                        total > fitting && total - fitting < *widows && total <= lines_per_page;
                    if orphan_violation || widow_violation {
                        floats.clear();
                        line_no = 0;
                        new_page(&mut pages, &mut page, &mut cursor);
                    }
                }
                // Multi-column (consecutive blocks sharing the spec
                // were merged into one segment): break lines at the
                // column length, balance them across columns, and
                // page-break between column groups. Horizontal
                // columns sit side by side; vertical columns are
                // stacked tiers (上段・下段), each tier reading
                // right to left, tiers top to bottom. A float
                // registered before the block intrudes into the
                // first column/tier (lines beside it shorten and
                // shift); a float wider than a column, or a
                // right float in horizontal writing, clears
                // instead.
                let flow_len = if vertical { text_h } else { text_w };
                let cross_len = if vertical { text_w } else { text_h };
                let style_ref = box_style.as_deref();
                let (pad_is, pad_ie, pad_cs, pad_ce) = style_ref
                    .map(|st| box_insets(st, vertical))
                    .unwrap_or((0.0, 0.0, 0.0, 0.0));
                // Absolutely positioned block: placed against
                // the page box, out of flow (cursor untouched).
                if let Some(st) = style_ref
                    .filter(|st| matches!(st.position, Position::Absolute | Position::Fixed))
                {
                    let box_w = st
                        .width
                        .map(|w| {
                            if st.box_sizing == "border-box" {
                                w
                            } else {
                                w + pad_is + pad_ie
                            }
                        })
                        .unwrap_or_else(|| {
                            let left = st.inset[3].unwrap_or(0.0);
                            let right = st.inset[1].unwrap_or(0.0);
                            (text_w - left - right).max(10.0)
                        })
                        .clamp(10.0, settings.page_width);
                    let content_w = (box_w - pad_is - pad_ie).max(10.0);
                    let lines = break_lines_styled(items, *align, content_w, Some(st));
                    let box_h = st
                        .height
                        .unwrap_or(lines.len() as f32 * pitch + pad_cs + pad_ce)
                        .clamp(1.0, settings.page_height);
                    let x0 = match (st.inset[3], st.inset[1]) {
                        (Some(left), _) => margin + left,
                        (None, Some(right)) => settings.page_width - margin - right - box_w,
                        _ => margin,
                    };
                    let y0 = match (st.inset[0], st.inset[2]) {
                        (Some(top), _) => margin + top,
                        (None, Some(bottom)) => settings.page_height - margin - bottom - box_h,
                        _ => margin + cursor,
                    };
                    let item_start = page.items.len();
                    let (bg, border_img, mask_img) = box_images(st, book, &mut bg_cache);
                    page.items.extend(paint_box(
                        st,
                        x0,
                        y0,
                        box_w,
                        box_h,
                        bg.as_ref(),
                        border_img.as_ref(),
                        mask_img.as_ref(),
                    ));
                    for (li, line) in lines.iter().enumerate() {
                        if vertical {
                            let x_center = x0 + box_w - pad_cs - li as f32 * pitch - pitch / 2.0;
                            emit_column(&mut page, line, x_center, y0 + pad_is, content_w);
                        } else {
                            emit_row(
                                &mut page,
                                line,
                                y0 + pad_cs + li as f32 * pitch,
                                x0 + pad_is,
                                pitch,
                                content_w,
                            );
                        }
                    }
                    apply_block_paint(&mut page.items[item_start..], st, x0, y0, box_w, box_h);
                }
                let multicol = if style_ref
                    .is_some_and(|st| matches!(st.position, Position::Absolute | Position::Fixed))
                {
                    None
                } else {
                    columns.and_then(|(count, width, gap)| {
                        let gap = gap
                            .unwrap_or(settings.font_size)
                            .clamp(0.0, flow_len.max(0.0));
                        let by_width = width
                            .filter(|w| w.is_finite() && *w > 0.0)
                            .map(|w| (((flow_len + gap) / (w + gap)).floor() as usize).max(1));
                        let n = match (count, by_width) {
                            (Some(c), Some(w)) => c.min(w),
                            (Some(c), None) => c,
                            (None, Some(w)) => w,
                            (None, None) => 1,
                        }
                        .clamp(1, 16);
                        (n > 1).then_some((n, gap))
                    })
                };
                if let Some((n, gap)) = multicol {
                    let col_len =
                        (((flow_len - gap * (n - 1) as f32) / n as f32) - hanging).max(10.0);
                    // Float intrusion into the first column: the
                    // widest active float shortens the lines that
                    // sit beside it. Anything that cannot fit
                    // beside a column clears below the float.
                    floats.retain(|f| f.start_line + f.span > line_no);
                    let intrusion = floats
                        .iter()
                        .filter(|f| f.start_line <= line_no)
                        .map(|f| (f.offset, f.start_line + f.span - line_no, f.side))
                        .fold(None::<(f32, usize, Float)>, |acc, cur| match acc {
                            Some(prev) if prev.0 >= cur.0 => Some(prev),
                            _ => Some(cur),
                        });
                    let intrusion = match intrusion {
                        Some((offset, span, side))
                            if offset < col_len && (vertical || side == Float::Left) =>
                        {
                            Some((offset, span))
                        }
                        Some((_, span, _)) => {
                            // Clear: start the columns past the
                            // float instead of overlapping it.
                            cursor += span as f32 * pitch;
                            line_no += span;
                            floats.clear();
                            if cursor >= cross_len {
                                line_no = 0;
                                new_page(&mut pages, &mut page, &mut cursor);
                            }
                            None
                        }
                        None => None,
                    };
                    let mut breaker = LineBreaker::with_align(items, *align);
                    let mut lines: Vec<Line> = Vec::new();
                    loop {
                        let max_len = match intrusion {
                            Some((offset, span)) if lines.len() < span => {
                                (col_len - offset).max(10.0)
                            }
                            _ => col_len,
                        };
                        let Some(line) = breaker.next_line(max_len) else {
                            break;
                        };
                        lines.push(line);
                    }
                    let mut idx = 0usize;
                    while idx < lines.len() {
                        let rows_cap = (((cross_len - cursor) / pitch).floor() as usize).max(1);
                        if cursor > 0.0 && rows_cap < 2 && lines.len() - idx > n {
                            line_no = 0;
                            new_page(&mut pages, &mut page, &mut cursor);
                            continue;
                        }
                        let chunk = (lines.len() - idx).min(rows_cap * n);
                        let per_col = chunk.div_ceil(n).min(rows_cap).max(1);
                        let insert_at = page.items.len();
                        let start_cursor = cursor;
                        let mut col_height = 0.0f32;
                        for col in 0..n {
                            let mut cross = cursor;
                            for row in 0..per_col {
                                let li = idx + col * per_col + row;
                                if li >= idx + chunk {
                                    break;
                                }
                                let line = &lines[li];
                                let mut advance = line_cross_advance(line, pitch);
                                if *heading {
                                    // Snap heading columns to the
                                    // pitch grid so body columns
                                    // after it stay aligned.
                                    advance = (advance / pitch).ceil() * pitch;
                                }
                                // Lines beside an intruding float
                                // start past it (first column/tier
                                // only; later columns are clear of
                                // it because the float is narrower
                                // than a column).
                                let float_off = match intrusion {
                                    Some((offset, span)) if col == 0 && li < span => offset,
                                    _ => 0.0,
                                };
                                if vertical {
                                    // Tier `col` from the top; columns
                                    // inside it run right to left.
                                    let x_center =
                                        settings.page_width - margin - cross - advance / 2.0;
                                    let tier_top = margin
                                        + hanging
                                        + float_off
                                        + col as f32 * (col_len + gap + hanging);
                                    emit_column(
                                        &mut page,
                                        line,
                                        x_center,
                                        tier_top,
                                        col_len - float_off,
                                    );
                                } else {
                                    emit_row(
                                        &mut page,
                                        line,
                                        margin + cross,
                                        margin
                                            + hanging
                                            + float_off
                                            + col as f32 * (col_len + gap + hanging),
                                        advance,
                                        col_len - float_off,
                                    );
                                }
                                cross += advance;
                            }
                            col_height = col_height.max(cross - cursor);
                        }
                        // `column-rule`: a line in each gutter.
                        if let Some((rule_w, rule_color)) = style_ref.and_then(|st| st.column_rule)
                        {
                            let color = rule_color.unwrap_or_else(|| {
                                style_ref.map(|st| st.color).unwrap_or([0, 0, 0, 255])
                            });
                            for col in 1..n {
                                let (x, y, w, h) = if vertical {
                                    (
                                        settings.page_width - margin - cursor - col_height,
                                        margin + col as f32 * (col_len + gap)
                                            - gap / 2.0
                                            - rule_w / 2.0,
                                        col_height,
                                        rule_w,
                                    )
                                } else {
                                    (
                                        margin + col as f32 * (col_len + gap + hanging)
                                            - gap / 2.0
                                            - rule_w / 2.0,
                                        margin + start_cursor,
                                        rule_w,
                                        col_height,
                                    )
                                };
                                page.items.push(DisplayItem::Rect(RectPlacement::new(
                                    x,
                                    y,
                                    w,
                                    h,
                                    color.into(),
                                )));
                            }
                        }
                        cursor += col_height;
                        line_no += chunk;
                        idx += chunk;
                        // Block box behind this page's column group.
                        if background.is_some()
                            || border.is_some()
                            || style_ref.is_some_and(style_has_box)
                        {
                            let (x0, y0, x1, y1) = if vertical {
                                (
                                    settings.page_width - margin - cursor,
                                    margin,
                                    settings.page_width - margin - start_cursor,
                                    margin + text_h,
                                )
                            } else {
                                (
                                    margin,
                                    margin + start_cursor,
                                    margin + text_w,
                                    margin + cursor,
                                )
                            };
                            let mut rects: Vec<DisplayItem> = Vec::new();
                            if let Some(st) = style_ref {
                                let (bg, border_img, mask_img) =
                                    box_images(st, book, &mut bg_cache);
                                rects = paint_box(
                                    st,
                                    x0,
                                    y0,
                                    x1 - x0,
                                    y1 - y0,
                                    bg.as_ref(),
                                    border_img.as_ref(),
                                    mask_img.as_ref(),
                                );
                            } else {
                                if let Some(color) = *background {
                                    rects.push(DisplayItem::Rect(RectPlacement::new(
                                        x0,
                                        y0,
                                        x1 - x0,
                                        y1 - y0,
                                        color.into(),
                                    )));
                                }
                                if let Some((bw, color)) = *border {
                                    for (x, y, w, h) in [
                                        (x0, y0, x1 - x0, bw),
                                        (x0, y1 - bw, x1 - x0, bw),
                                        (x0, y0, bw, y1 - y0),
                                        (x1 - bw, y0, bw, y1 - y0),
                                    ] {
                                        rects.push(DisplayItem::Rect(RectPlacement::new(
                                            x,
                                            y,
                                            w,
                                            h,
                                            color.into(),
                                        )));
                                    }
                                }
                            }
                            let tail = page.items.split_off(insert_at);
                            page.items.extend(rects);
                            page.items.extend(tail);
                        }
                        if idx < lines.len() {
                            line_no = 0;
                            new_page(&mut pages, &mut page, &mut cursor);
                        }
                    }
                } else {
                    // Block background/border fragments: one per page
                    // the segment touches, so a blockquote crossing a
                    // page break keeps its box on both pages. Each
                    // fragment remembers where its rects insert into
                    // that page's item list (behind the glyphs).
                    struct Frag {
                        /// Index into `pages`; None = the current page.
                        page_idx: Option<usize>,
                        insert_at: usize,
                        start_cursor: f32,
                        end_cursor: f32,
                        max_len: f32,
                    }
                    let boxed = background.is_some()
                        || border.is_some()
                        || style_ref.is_some_and(style_has_box);
                    let mut frags: Vec<Frag> = Vec::new();
                    let mut frag: Option<Frag> = None;
                    let full_len = (if vertical { text_h } else { text_w }) - pad_is - pad_ie;
                    let mut breaker = LineBreaker::with_style(items, *align, style_ref);
                    let mut first_line_pending = first_line.is_some();
                    // float の箱を置く。後ろの箱の 1 行目と同じページに置くので、入らなければ、
                    // 両方を次のページの頭へ送る。
                    if let Some(active) = text_float
                        .as_mut()
                        .filter(|a| beside_active && a.pending.is_some())
                    {
                        let parts = active.pending.take().unwrap_or_default();
                        // float の箱だけの上の余白（親の `padding-top` など）は、後ろの箱の 1 行目が
                        // 同じ量を足すので、float の箱もそれだけ下げて、行をそろえる。
                        let fpad = parts
                            .first()
                            .and_then(|p| p.box_style.as_deref())
                            .map_or(0.0, |st| box_insets(st, vertical).2);
                        let probe_len = (full_len - *hanging - inset_start - inset_end).max(10.0);
                        let first_advance = {
                            let mut probe = LineBreaker::with_style(items, *align, style_ref);
                            probe.next_line(probe_len).map_or(0.0, |l| {
                                let a = line_cross_advance(&l, pitch);
                                if *heading {
                                    (a / pitch).ceil() * pitch
                                } else {
                                    a
                                }
                            })
                        };
                        let cross_len = if vertical { text_w } else { text_h };
                        let need = (fpad + active.span as f32 * pitch).max(pad_cs + first_advance);
                        if cursor > 0.0 && cursor + need > cross_len + 0.5 {
                            floats.clear();
                            line_no = 0;
                            new_page(&mut pages, &mut page, &mut cursor);
                        }
                        let fcur = cursor + fpad;
                        let x = if !vertical && active.side == Float::Right {
                            settings.page_width - margin - active.width
                        } else {
                            margin
                        };
                        let mut acc = 0.0f32;
                        for part in &parts {
                            let at = page.items.len();
                            let part_start = acc;
                            for (line, advance) in &part.lines {
                                if vertical {
                                    let x_center =
                                        settings.page_width - margin - fcur - acc - advance / 2.0;
                                    emit_column(&mut page, line, x_center, margin, active.width);
                                } else {
                                    emit_row(
                                        &mut page,
                                        line,
                                        margin + fcur + acc,
                                        x,
                                        *advance,
                                        active.width,
                                    );
                                }
                                acc += advance;
                            }
                            let style = part.box_style.as_deref();
                            if acc > part_start
                                && (part.background.is_some()
                                    || part.border.is_some()
                                    || style.is_some())
                            {
                                let (x0, y0, x1, y1) = if vertical {
                                    (
                                        settings.page_width - margin - fcur - acc,
                                        margin,
                                        settings.page_width - margin - fcur - part_start,
                                        margin + active.width,
                                    )
                                } else {
                                    (
                                        x,
                                        margin + fcur + part_start,
                                        x + active.width,
                                        margin + fcur + acc,
                                    )
                                };
                                let rects = block_box_items(
                                    style,
                                    part.background,
                                    part.border,
                                    (x0, y0, x1, y1),
                                    book,
                                    &mut bg_cache,
                                );
                                let count = rects.len();
                                let tail = page.items.split_off(at);
                                page.items.extend(rects);
                                page.items.extend(tail);
                                if let Some(st) = style {
                                    apply_block_paint(
                                        &mut page.items[at + count..],
                                        st,
                                        x0,
                                        y0,
                                        x1 - x0,
                                        y1 - y0,
                                    );
                                }
                            }
                        }
                        active.page_idx = pages.len();
                        active.bottom = fcur + active.span as f32 * pitch;
                        active.line_no0 = line_no;
                        cursor += fpad;
                    }
                    // Cross-start padding inside the box.
                    let frag_start_cursor = cursor;
                    cursor += pad_cs;
                    loop {
                        floats.retain(|f| f.start_line + f.span > line_no);
                        let (max_len, offset) = if vertical {
                            let off = floats
                                .iter()
                                .filter(|f| f.start_line <= line_no)
                                .map(|f| f.offset)
                                .fold(0.0, f32::max)
                                .max(*hanging)
                                + inset_start;
                            ((full_len - off - inset_end).max(10.0), off + pad_is)
                        } else {
                            let left = floats
                                .iter()
                                .filter(|f| f.start_line <= line_no && f.side == Float::Left)
                                .map(|f| f.offset)
                                .fold(0.0, f32::max)
                                .max(*hanging)
                                + inset_start;
                            let right = floats
                                .iter()
                                .filter(|f| f.start_line <= line_no && f.side == Float::Right)
                                .map(|f| f.offset)
                                .fold(0.0, f32::max)
                                + inset_end;
                            ((full_len - left - right).max(10.0), left + pad_is)
                        };
                        let Some(line) = breaker.next_line(max_len) else {
                            break;
                        };
                        let line_len: f32 = line.items.iter().map(|i| i.advance()).sum();
                        let mut advance = line_cross_advance(&line, pitch);
                        if *heading {
                            advance = (advance / pitch).ceil() * pitch;
                        }
                        let cross_len = if vertical { text_w } else { text_h };
                        if cursor > 0.0 && cursor + advance > cross_len + 0.5 {
                            if let Some(mut f) = frag.take() {
                                f.end_cursor = cursor;
                                // The page being closed lands at the end
                                // of `pages` after new_page pushes it. An
                                // empty page is not pushed (it stays the
                                // current page), so there is no index to
                                // point at.
                                f.page_idx = (!page.items.is_empty()).then_some(pages.len());
                                frags.push(f);
                            }
                            floats.clear();
                            line_no = 0;
                            new_page(&mut pages, &mut page, &mut cursor);
                        }
                        if boxed && frag.is_none() {
                            frag = Some(Frag {
                                page_idx: None,
                                insert_at: page.items.len(),
                                start_cursor: if frags.is_empty() {
                                    frag_start_cursor
                                } else {
                                    cursor
                                },
                                end_cursor: cursor,
                                max_len: 0.0,
                            });
                        }
                        if let Some(f) = &mut frag {
                            f.max_len = f.max_len.max(line_len);
                        }
                        let line = if style_ref.is_some_and(|st| st.text_overflow == "ellipsis")
                            && line_len > max_len
                        {
                            let mut trimmed = line.items.clone();
                            let budget = (max_len - settings.font_size).max(10.0);
                            let mut used = 0.0;
                            trimmed.retain(|item| {
                                used += item.advance();
                                used <= budget
                            });
                            if let Some(Item::Glyph(g)) = trimmed
                                .iter()
                                .find(|i| matches!(i, Item::Glyph(_)))
                                .cloned()
                            {
                                let mut ellipsis = g;
                                ellipsis.ch = '\u{2026}';
                                trimmed.push(Item::Glyph(ellipsis));
                            }
                            Line {
                                items: trimmed,
                                ends_paragraph: line.ends_paragraph,
                                align: line.align,
                            }
                        } else {
                            line
                        };
                        let emit_start = page.items.len();
                        if vertical {
                            let x_center = settings.page_width - margin - cursor - advance / 2.0;
                            emit_column(&mut page, &line, x_center, margin + offset, max_len);
                        } else {
                            let y_top = margin + cursor;
                            emit_row(&mut page, &line, y_top, margin + offset, advance, max_len);
                        }
                        if first_line_pending {
                            first_line_pending = false;
                            if let Some(fl) = first_line.as_deref() {
                                for item in &mut page.items[emit_start..] {
                                    if let DisplayItem::Glyph(g) = item {
                                        if fl.color_set {
                                            g.color = fl.color.into();
                                        }
                                        if fl.font_weight > 400 {
                                            g.weight = FontWeight(fl.font_weight);
                                        }
                                        if fl.underline {
                                            // Decoration rects are
                                            // emitted by emit_* from
                                            // glyph flags; colour is
                                            // the visible part here.
                                        }
                                    }
                                }
                            }
                        }
                        cursor += advance;
                        line_no += 1;
                    }
                    cursor += pad_ce;
                    if let Some(mut f) = frag.take() {
                        f.end_cursor = cursor;
                        frags.push(f);
                    }
                    // Insert each fragment's background/border behind
                    // its glyphs. Fragments live on distinct pages, so
                    // insertion indices do not disturb each other.
                    for f in frags {
                        if f.end_cursor <= f.start_cursor {
                            continue;
                        }
                        let _ = f.max_len;
                        let (x0, y0, x1, y1) = if vertical {
                            (
                                settings.page_width - margin - f.end_cursor,
                                margin + inset_start,
                                settings.page_width - margin - f.start_cursor,
                                margin + text_h - inset_end,
                            )
                        } else {
                            (
                                margin + inset_start,
                                margin + f.start_cursor,
                                margin + text_w - inset_end,
                                margin + f.end_cursor,
                            )
                        };
                        let mut rects: Vec<DisplayItem> = Vec::new();
                        if let Some(st) = style_ref {
                            let (bg, border_img, mask_img) = box_images(st, book, &mut bg_cache);
                            rects = paint_box(
                                st,
                                x0,
                                y0,
                                x1 - x0,
                                y1 - y0,
                                bg.as_ref(),
                                border_img.as_ref(),
                                mask_img.as_ref(),
                            );
                        } else {
                            if let Some(color) = *background {
                                rects.push(DisplayItem::Rect(RectPlacement::new(
                                    x0,
                                    y0,
                                    x1 - x0,
                                    y1 - y0,
                                    color.into(),
                                )));
                            }
                            if let Some((bw, color)) = *border {
                                for (x, y, w, h) in [
                                    (x0, y0, x1 - x0, bw),
                                    (x0, y1 - bw, x1 - x0, bw),
                                    (x0, y0, bw, y1 - y0),
                                    (x1 - bw, y0, bw, y1 - y0),
                                ] {
                                    rects.push(DisplayItem::Rect(RectPlacement::new(
                                        x,
                                        y,
                                        w,
                                        h,
                                        color.into(),
                                    )));
                                }
                            }
                        }
                        let target = match f.page_idx.and_then(|i| pages.get_mut(i)) {
                            Some(p) => p,
                            None => &mut page,
                        };
                        let at = f.insert_at.min(target.items.len());
                        let tail = target.items.split_off(at);
                        let rect_count = rects.len();
                        target.items.extend(rects);
                        target.items.extend(tail);
                        if let Some(st) = style_ref {
                            apply_block_paint(
                                &mut target.items[at + rect_count..],
                                st,
                                x0,
                                y0,
                                x1 - x0,
                                y1 - y0,
                            );
                            if matches!(st.position, Position::Relative) {
                                let dx = st.inset[3].unwrap_or_else(|| -st.inset[1].unwrap_or(0.0));
                                let dy = st.inset[0].unwrap_or_else(|| -st.inset[2].unwrap_or(0.0));
                                shift_items(&mut target.items[at..], dx, dy);
                            }
                        }
                    }
                }
                if *block_after > 0.0 {
                    cursor += block_after;
                }
                // 後ろの箱が float より短いとき、後の流れは float の下から始まる。
                if beside_active {
                    let last = !segments.get(seg_idx).is_some_and(|seg| {
                        matches!(seg, Segment::Text { text_float: Some(t), .. }
                            if Some(t.group) == beside_group && t.role == TextFloatRole::Beside)
                    });
                    if last {
                        if let Some(a) = text_float.take() {
                            if a.pending.is_none() && pages.len() == a.page_idx && cursor < a.bottom
                            {
                                line_no = line_no.max(a.line_no0 + a.span);
                                cursor = a.bottom;
                            }
                        }
                    }
                }
            }
            Segment::Image {
                image: img,
                chapter,
                char_offset,
                float,
                width,
                height,
                href,
                alt,
                object_fit,
                object_position,
                style: img_style,
                ..
            } => {
                if page.items.is_empty() {
                    page.chapter_index = *chapter;
                }
                let (iw, ih) = (img.width() as f32, img.height() as f32);
                // Display size: CSS size wins, else intrinsic capped
                // to the text area (never upscale raster images).
                let (mut w, mut h) = match (width, height) {
                    (Some(w), Some(h)) => (*w, *h),
                    (Some(w), None) => (*w, ih * w / iw),
                    (None, Some(h)) => (iw * h / ih, *h),
                    (None, None) => {
                        let scale = (text_w / iw).min(text_h / ih).min(1.0);
                        (iw * scale, ih * scale)
                    }
                };
                w = w.min(text_w);
                h = h.min(text_h);
                if let Some(ratio) = img_style.as_deref().and_then(|st| st.aspect_ratio) {
                    if ratio > 0.0 {
                        if width.is_some() && height.is_none() {
                            h = (w / ratio).min(text_h);
                        } else if height.is_some() && width.is_none() {
                            w = (h * ratio).min(text_w);
                        }
                    }
                }
                // object-fit: with a definite box (both CSS
                // dimensions), cover/none crop the source,
                // contain/scale-down letterbox inside the box,
                // fill stretches (the default drawing).
                let mut crop: Option<crate::display::Rect> = None;
                let mut fit_dx = 0.0f32;
                let mut fit_dy = 0.0f32;
                if width.is_some() && height.is_some() {
                    match object_fit.as_deref() {
                        Some("cover") => {
                            let scale = (w / iw).max(h / ih);
                            let cw = w / scale;
                            let ch = h / scale;
                            crop = Some(Rect {
                                x: (iw - cw) * object_position.0,
                                y: (ih - ch) * object_position.1,
                                width: cw,
                                height: ch,
                            });
                        }
                        Some("contain") | Some("scale-down") => {
                            let mut scale = (w / iw).min(h / ih);
                            if object_fit.as_deref() == Some("scale-down") {
                                scale = scale.min(1.0);
                            }
                            let (nw, nh) = (iw * scale, ih * scale);
                            fit_dx = (w - nw) * object_position.0;
                            fit_dy = (h - nh) * object_position.1;
                            w = nw;
                            h = nh;
                        }
                        Some("none") => {
                            let cw = w.min(iw);
                            let ch = h.min(ih);
                            crop = Some(Rect {
                                x: (iw - cw) * object_position.0,
                                y: (ih - ch) * object_position.1,
                                width: cw,
                                height: ch,
                            });
                            w = cw;
                            h = ch;
                        }
                        _ => {}
                    }
                }
                let gap = settings.font_size * 0.5;
                let floated = *float != Float::None
                    && if vertical {
                        h < text_h * 0.8
                    } else {
                        w < text_w * 0.8
                    };
                if vertical {
                    let span = ((w / pitch).ceil() as usize).clamp(1, lines_per_page);
                    // Queue after floats already covering future
                    // columns so images do not overlap each other.
                    let mut start_line = line_no;
                    if floated {
                        for f in &floats {
                            start_line = start_line.max(f.start_line + f.span);
                        }
                    }
                    let queued = start_line - line_no;
                    if cursor > 0.0 && cursor + (queued + span) as f32 * pitch > text_w + 0.5 {
                        floats.clear();
                        line_no = 0;
                        start_line = 0;
                        new_page(&mut pages, &mut page, &mut cursor);
                    }
                    let x_right = settings.page_width - margin - cursor - pitch * queued as f32;
                    image_marks.push((pages.len(), *char_offset));
                    page.items.push(DisplayItem::Image(ImagePlacement {
                        rect: Rect {
                            x: x_right - w + fit_dx,
                            y: margin + fit_dy,
                            width: w,
                            height: h,
                        },
                        image: img.clone(),
                        meta: Some(Box::new(ImageMeta {
                            href: href.clone(),
                            alt: alt.clone(),
                            crop,
                        })),
                        intrinsic_width: img.width(),
                        intrinsic_height: img.height(),
                        corner_radius: img_style
                            .as_deref()
                            .map(|st| st.border_radius)
                            .unwrap_or(0.0),
                        effects: DisplayEffects {
                            shadow: img_style
                                .as_deref()
                                .map(|st| st.box_shadow.clone())
                                .unwrap_or_default(),
                            transform: img_style.as_deref().and_then(|st| {
                                resolve_transform(&st.transform, st.transform_origin, w, h)
                            }),
                            clip: img_style.as_deref().and_then(|st| st.clip_path.clone()),
                            filter: img_style
                                .as_deref()
                                .map(|st| st.filter.clone())
                                .unwrap_or_default(),
                            blend_mode: img_style.as_deref().and_then(|st| {
                                st.mix_blend_mode.as_deref().and_then(BlendMode::from_css)
                            }),
                            mask: img_style.as_deref().and_then(|st| st.mask_gradient.clone()),
                            ..DisplayEffects::default()
                        }
                        .into_arc(),
                        z_index: img_style.as_deref().map(|st| st.z_index).unwrap_or(0),
                    }));
                    if floated {
                        // Text flows below the image in the columns
                        // the image overlaps.
                        floats.push(FloatState {
                            start_line,
                            span,
                            offset: h + gap,
                            side: *float,
                        });
                    } else {
                        floats.clear();
                        cursor += span as f32 * pitch;
                        line_no += span;
                    }
                } else {
                    let span = ((h / pitch).ceil() as usize).clamp(1, lines_per_page);
                    // Same-side floats queue below earlier ones; an
                    // opposite-side float shares the current rows.
                    let mut start_line = line_no;
                    if floated {
                        for f in &floats {
                            if f.side == *float {
                                start_line = start_line.max(f.start_line + f.span);
                            }
                        }
                    }
                    let queued = start_line - line_no;
                    if cursor > 0.0 && cursor + (queued + span) as f32 * pitch > text_h + 0.5 {
                        floats.clear();
                        line_no = 0;
                        start_line = 0;
                        new_page(&mut pages, &mut page, &mut cursor);
                    }
                    let x = if *float == Float::Right {
                        settings.page_width - margin - w
                    } else {
                        margin
                    };
                    image_marks.push((pages.len(), *char_offset));
                    page.items.push(DisplayItem::Image(ImagePlacement {
                        rect: Rect {
                            x: x + fit_dx,
                            y: margin + cursor + pitch * queued as f32 + fit_dy,
                            width: w,
                            height: h,
                        },
                        image: img.clone(),
                        meta: Some(Box::new(ImageMeta {
                            href: href.clone(),
                            alt: alt.clone(),
                            crop,
                        })),
                        intrinsic_width: img.width(),
                        intrinsic_height: img.height(),
                        corner_radius: img_style
                            .as_deref()
                            .map(|st| st.border_radius)
                            .unwrap_or(0.0),
                        effects: DisplayEffects {
                            shadow: img_style
                                .as_deref()
                                .map(|st| st.box_shadow.clone())
                                .unwrap_or_default(),
                            transform: img_style.as_deref().and_then(|st| {
                                resolve_transform(&st.transform, st.transform_origin, w, h)
                            }),
                            clip: img_style.as_deref().and_then(|st| st.clip_path.clone()),
                            filter: img_style
                                .as_deref()
                                .map(|st| st.filter.clone())
                                .unwrap_or_default(),
                            blend_mode: img_style.as_deref().and_then(|st| {
                                st.mix_blend_mode.as_deref().and_then(BlendMode::from_css)
                            }),
                            mask: img_style.as_deref().and_then(|st| st.mask_gradient.clone()),
                            ..DisplayEffects::default()
                        }
                        .into_arc(),
                        z_index: img_style.as_deref().map(|st| st.z_index).unwrap_or(0),
                    }));
                    if floated {
                        floats.push(FloatState {
                            start_line,
                            span,
                            offset: w + gap,
                            side: *float,
                        });
                    } else {
                        floats.clear();
                        cursor += span as f32 * pitch;
                        line_no += span;
                    }
                }
            }
        }
    }
    // 項目の上限で止まったときは上で控えてある。ここで残りの区間が余っているのは、
    // ページ数の上限でループを抜けたとき。
    if seg_idx < segments.len() {
        note_cut(LayoutCeiling::Pages(page_ceiling));
    }
    if !page.items.is_empty() || pages.is_empty() {
        pages.push(page);
    }

    // Page char ranges from glyph offsets. A page with no text gets an empty
    // range: at its first block image when it has one, else where the
    // previous page of the chapter ended (0 for the chapter's first page).
    let mut previous_end: Option<(usize, usize)> = None;
    for (index, page) in pages.iter_mut().enumerate() {
        let mut range: Option<(usize, usize)> = None;
        for item in &page.items {
            if let DisplayItem::Glyph(g) = item {
                if g.annotation {
                    continue;
                }
                let end = g.char_offset as usize + g.char_len as usize;
                range = Some(match range {
                    None => (g.char_offset as usize, end),
                    Some((lo, hi)) => (lo.min(g.char_offset as usize), hi.max(end)),
                });
            }
        }
        let after = match previous_end {
            Some((chapter, end)) if chapter == page.chapter_index => end,
            _ => 0,
        };
        let (lo, hi) = range.unwrap_or_else(|| {
            let at = image_marks
                .iter()
                .filter(|(page_index, _)| *page_index == index)
                .map(|(_, offset)| *offset)
                .min()
                .map_or(after, |offset| offset.max(after));
            (at, at)
        });
        page.char_start = CharOffset::new(lo);
        page.char_end = CharOffset::new(hi);
        previous_end = Some((page.chapter_index, hi));
    }

    // `@page` margin boxes (running heads / page numbers).
    {
        let boxes: Vec<(String, String)> = css
            .page_rules
            .iter()
            .filter(|r| r.selector.is_none())
            .flat_map(|r| r.margin_boxes.clone())
            .collect();
        if !boxes.is_empty() {
            let pages_len_hint = pages.len() as i64;
            let body_run = RunStyle::from_computed(&body_style, settings, font_aliases);
            for (page_no, page) in pages.iter_mut().enumerate() {
                for (name, content) in &boxes {
                    let mut counters: HashMap<String, Vec<i64>> = HashMap::new();
                    counters.insert("page".to_string(), vec![page_no as i64 + 1]);
                    counters.insert("pages".to_string(), vec![pages_len_hint]);
                    let text = generated_content(content, None, &counters, &css, &body_style, 0);
                    if text.trim().is_empty() {
                        continue;
                    }
                    let size = settings.font_size * 0.7;
                    let glyphs = shaper.shape(&text, size, false, &body_run, 0);
                    let width: f32 = glyphs.iter().map(|g| g.advance).sum();
                    let x = if name.contains("left") {
                        margin
                    } else if name.contains("right") {
                        settings.page_width - margin - width
                    } else {
                        (settings.page_width - width) / 2.0
                    };
                    let y = if name.starts_with("bottom") {
                        settings.page_height - margin * 0.7
                    } else {
                        margin * 0.3
                    };
                    let mut gx = x;
                    for g in &glyphs {
                        let mut item = placement(g, gx, y, g.advance, size, false);
                        if let DisplayItem::Glyph(gp) = &mut item {
                            gp.annotation = true;
                        }
                        page.items.push(item);
                        gx += g.advance;
                    }
                }
            }
        }
    }

    // Resolve in-book link targets to chapter + char offset.
    if pages.iter().any(|p| !p.links.is_empty()) {
        let mut href_to_chapter: HashMap<&str, usize> = HashMap::with_capacity(book.chapters.len());
        for (ci, c) in book.chapters.iter().enumerate() {
            href_to_chapter.entry(c.href.as_str()).or_insert(ci);
        }
        for page in &mut pages {
            for link in &mut page.links {
                let href = link.target.href();
                let (path, fragment) = match href.split_once('#') {
                    Some((p, f)) => (p, Some(f)),
                    None => (href, None),
                };
                if let Some(&ci) = href_to_chapter.get(path) {
                    let char_offset = match fragment {
                        Some(frag) => anchors_cache
                            .entry(ci)
                            .or_insert_with(|| {
                                crate::html::parse_chapter_anchors(
                                    &book.chapters[ci].xhtml,
                                    &book.chapters[ci].href,
                                )
                            })
                            .get(frag)
                            .copied()
                            .map(CharOffset::new),
                        None => Some(CharOffset::new(0)),
                    };
                    link.target = LinkTarget::Internal {
                        href: href.to_string(),
                        chapter_index: ci,
                        char_offset,
                    };
                }
            }
        }
    }
    // 返すページの余った容量は、すべての加工が終わったこの 1 回で詰める。
    // `push_page` の中で詰めると、後から前のページへ背景の四角を差し込む
    // ときに、詰めた直後の配列が倍の容量に伸びて、かえって余りが増える。
    for page in &mut pages {
        page.items.shrink_to_fit();
        page.links.shrink_to_fit();
    }
    pages.shrink_to_fit();
    pages
}

#[cfg(test)]
mod font_alias_tests {
    use super::*;

    fn alias(weight: u16, weight_max: u16, italic: bool, actual: &str) -> FontAlias {
        FontAlias {
            family: "samplesans".to_string(),
            weight,
            weight_max,
            italic,
            actual: actual.to_string(),
            unicode_ranges: Vec::new(),
        }
    }

    #[test]
    fn svg_emphasis_detection_gates_heavy_faces() {
        assert_eq!(
            svg_font_emphasis(b"<svg><text>x</text></svg>"),
            (false, false)
        );
        assert_eq!(
            svg_font_emphasis(b"<svg><text font-weight=\"bold\">x</text></svg>"),
            (true, false)
        );
        assert_eq!(
            svg_font_emphasis(b"<svg><text style=\"font-style: italic\">x</text></svg>"),
            (false, true)
        );
    }

    /// CSS の font-weight の照合の順（要求が 400 未満なら軽い方→重い方、400〜500 なら 500 までの重い方→
    /// 軽い方→500 より重い方、500 より大きければ重い方→軽い方）。
    #[test]
    fn picks_a_face_in_the_css_font_matching_order() {
        let pick = |weights: &[u16], want: u16| {
            let aliases: Vec<_> = weights
                .iter()
                .map(|&w| alias(w, w, false, &format!("w{w}")))
                .collect();
            resolve_font_alias_entry(&aliases, "samplesans", want, false)
                .unwrap()
                .actual
                .clone()
        };
        // 400 未満: 軽い方（遠くても）が先。無ければ重い方。
        assert_eq!(pick(&[100, 350, 700], 300), "w100");
        assert_eq!(pick(&[200, 400], 300), "w200");
        assert_eq!(pick(&[400, 700], 300), "w400");
        // 400〜500: 要求から 500 までの重い方、次に軽い方、最後に 500 より重い方。
        assert_eq!(pick(&[300, 450, 600], 400), "w450");
        assert_eq!(pick(&[300, 600], 400), "w300");
        assert_eq!(pick(&[600, 800], 400), "w600");
        assert_eq!(pick(&[300, 600], 500), "w300");
        assert_eq!(pick(&[100, 400, 900], 500), "w400");
        // 500 より大きい: 重い方（遠くても）が先。無ければ軽い方。
        assert_eq!(pick(&[500, 800], 600), "w800");
        assert_eq!(pick(&[300, 500], 600), "w500");
        assert_eq!(pick(&[300, 500], 900), "w500");
    }

    #[test]
    fn picks_closest_face_by_weight_and_slant() {
        let aliases = vec![
            alias(400, 400, false, "Sans Regular"),
            alias(700, 700, false, "Sans Bold"),
            alias(400, 400, true, "Sans Italic"),
            alias(700, 700, true, "Sans Bold Italic"),
        ];
        let pick = |w, i| {
            resolve_font_alias_entry(&aliases, "SampleSans", w, i)
                .unwrap()
                .actual
                .clone()
        };
        assert_eq!(pick(400, false), "Sans Regular");
        assert_eq!(pick(700, false), "Sans Bold");
        assert_eq!(pick(400, true), "Sans Italic");
        assert_eq!(pick(700, true), "Sans Bold Italic");
        // Slant wins over weight distance; unknown family is None.
        assert_eq!(pick(900, true), "Sans Bold Italic");
        assert!(resolve_font_alias_entry(&aliases, "Other", 400, false).is_none());
        // A declared range covers weights inside it exactly.
        let variable = vec![alias(100, 900, false, "Sans Variable")];
        assert_eq!(
            resolve_font_alias_entry(&variable, "samplesans", 550, false)
                .map(|a| a.actual.as_str()),
            Some("Sans Variable")
        );
    }
}

#[cfg(test)]
mod table_alloc_tests {
    use super::*;

    fn spec(min: f32, max: f32, preferred: Option<f32>) -> ColumnSpec {
        ColumnSpec {
            min,
            max,
            preferred,
            cap: None,
        }
    }

    #[test]
    fn allocate_honours_min_max_and_preferred() {
        // Targets fit: max-content wins, no stretching.
        let widths = allocate_columns(&[spec(50.0, 100.0, None), spec(50.0, 80.0, None)], 500.0);
        assert_eq!(widths, vec![100.0, 80.0]);
        // Preferred CSS width respected within bounds.
        let widths = allocate_columns(
            &[spec(50.0, 100.0, Some(70.0)), spec(50.0, 80.0, None)],
            500.0,
        );
        assert_eq!(widths, vec![70.0, 80.0]);
        // Tight space: floors kept, headroom shared proportionally.
        // mins 50+50, extra 60 split by headroom 150:50 -> +45/+15.
        let widths = allocate_columns(&[spec(50.0, 200.0, None), spec(50.0, 100.0, None)], 160.0);
        assert_eq!(widths, vec![95.0, 65.0]);
        // Even floors overflow: proportional shrink, total fits.
        let widths = allocate_columns(&[spec(100.0, 200.0, None), spec(100.0, 200.0, None)], 100.0);
        assert_eq!(widths, vec![50.0, 50.0]);
        assert!(allocate_columns(&[], 100.0).is_empty());
    }
}

#[cfg(test)]
mod variation_tests {
    use super::*;

    #[test]
    fn variation_axes_map_to_weight_stretch_slant() {
        let style = ComputedStyle {
            font_variation_settings: vec![
                ("wght".to_string(), 650.0),
                ("wdth".to_string(), 75.0),
                ("ital".to_string(), 1.0),
                ("opsz".to_string(), 14.0),
            ],
            ..ComputedStyle::default()
        };
        let run = RunStyle::from_computed(&style, &LayoutSettings::default(), &[]);
        assert_eq!(run.weight, 650);
        assert_eq!(run.font_stretch, 75.0);
        assert!(run.italic);
    }
}

#[cfg(test)]
mod hyphen_tests {
    use super::*;

    fn points(word: &str) -> Vec<usize> {
        hyphen_points(&word.chars().collect::<Vec<_>>())
    }

    #[test]
    fn conservative_points() {
        assert_eq!(points("international"), vec![5]); // inter-national
        assert_eq!(points("hyphenation"), vec![7]); // hyphen-ation
        assert_eq!(points("conservative"), vec![3, 6]); // con-serv-ative
        assert_eq!(points("typesetting"), vec![7]); // typeset-ting
        assert_eq!(points("harbours"), vec![3]); // har-bours
        assert_eq!(points("letter"), Vec::<usize>::new()); // too short
        assert_eq!(points("abc12345"), Vec::<usize>::new()); // not letters
        assert_eq!(points("strengths"), Vec::<usize>::new()); // no safe point
    }

    #[test]
    fn very_long_words_are_scanned_in_linear_time() {
        // 残りを `String` に集めていた頃は、10 万字の語に 1 分近くかかった（二次時間）。
        crate::test_scaling::assert_not_quadratic(
            "語の長さ（ハイフンの位置）",
            3_000,
            |repeats| {
                let word = "hyphenation".repeat(repeats);
                // 小さい方の測定が手元のデバッグビルドで 100 ミリ秒ほどになる回数。
                crate::test_scaling::repeat_timed(7, || {
                    let started = std::time::Instant::now();
                    let found = points(&word);
                    let took = started.elapsed();
                    assert!(!found.is_empty());
                    took
                })
            },
        );
        // 接尾辞の判定が、語の終わりの手前でも正しい。
        assert_eq!(points("hyphenation"), vec![7]);
    }

    #[test]
    fn soft_hyphen_becomes_break_point() {
        let mut fs = FontSystem::new();
        // Register the test font (see `Engine::new`).
        fs.db_mut()
            .load_font_data(include_bytes!("../tests/fonts/HayateTestSerif.ttf").to_vec());
        let mut shaper = Shaper::new(&mut fs);
        let style = RunStyle {
            family: FamilyChoice::Serif,
            unicode_ranges: Vec::new(),
            fallback_family: FamilyChoice::Serif,
            family_rest: Vec::new(),
            weight: 400,
            italic: false,
            color: [0, 0, 0, 255],
            link: None,
            emphasis: false,
            emphasis_mark: None,
            emphasis_color: None,
            emphasis_under: false,
            spacing_trim: true,
            autospace: true,
            hyphenate_character: None,
            hyphenate_limit_chars: (5, 2, 2),
            underline: false,
            overline: false,
            line_through: false,
            background: None,
            hyphens: true,
            letter_spacing: 0.0,
            decoration_style: None,
            decoration_color: None,
            decoration_thickness: None,
            baseline_shift: 0.0,
            break_all: false,
            text_shadow: Vec::new(),
            transform_fns: Vec::new(),
            transform_origin: (0.5, 0.5, 0.0, 0.0),
            clip: None,
            filter: Vec::new(),
            z_index: 0,
            mask: None,
            word_spacing: 0.0,
            font_features: Vec::new(),
            font_stretch: 100.0,
            annotation: false,
        };
        let mut items = Vec::new();
        push_horizontal_text(
            &mut shaper,
            "hyphen\u{00ad}ation",
            40.0,
            &style,
            0,
            &mut items,
        );
        // word chunk, hyphen marker, word chunk; no shy glyph.
        assert_eq!(items.len(), 3);
        assert!(matches!(items[1], Item::Hyphen { active: false, .. }));
        let chars: String = items
            .iter()
            .filter_map(|i| match i {
                Item::Sideways(glyphs) => Some(glyphs.iter().map(|g| g.ch).collect::<String>()),
                _ => None,
            })
            .collect();
        assert_eq!(chars, "hyphenation");
        // hyphens: none suppresses the break point entirely.
        let mut style = style.clone();
        style.hyphens = false;
        let mut items = Vec::new();
        push_horizontal_text(
            &mut shaper,
            "hyphen\u{00ad}ation",
            40.0,
            &style,
            0,
            &mut items,
        );
        assert!(!items.iter().any(|i| matches!(i, Item::Hyphen { .. })));
    }
}

#[cfg(test)]
mod security_tests {
    use super::*;

    fn is_blank(img: &ImageHandle) -> bool {
        img.decode().unwrap().rgba.chunks(4).all(|px| px[3] == 0)
    }

    #[test]
    #[cfg(feature = "svg")]
    fn svg_image_href_does_not_read_local_files() {
        // A real PNG on disk, referenced by absolute path and by
        // file:// URL. usvg's default resolver would read it;
        // ours must not.
        let dir = std::env::temp_dir().join(format!("hayate-sec-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png_path = dir.join("secret.png");
        let mut png = Vec::new();
        {
            let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 0, 0, 255]));
            img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                .unwrap();
        }
        std::fs::write(&png_path, &png).unwrap();
        for href in [
            png_path.display().to_string(),
            format!("file://{}", png_path.display()),
            "https://example.com/secret.png".to_string(),
            "../../secret.png".to_string(),
        ] {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><image href="{href}" width="16" height="16"/></svg>"#
            );
            let decoded = decode_image(svg.as_bytes(), None).expect("svg renders");
            assert!(is_blank(&decoded), "href {href} leaked into the page");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    fn solid(format: image::ImageFormat, w: u32, h: u32, rgba: [u8; 4]) -> Arc<[u8]> {
        let mut bytes = Vec::new();
        let img =
            image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(w, h, image::Rgba(rgba)));
        // JPEG はアルファを持てないので、RGB にしてから書く。
        let img = if format == image::ImageFormat::Jpeg {
            image::DynamicImage::ImageRgb8(img.to_rgb8())
        } else {
            img
        };
        img.write_to(&mut std::io::Cursor::new(&mut bytes), format)
            .unwrap();
        bytes.into()
    }

    fn book_images(entries: &[(&str, Arc<[u8]>)]) -> HashMap<String, Arc<[u8]>> {
        entries
            .iter()
            .map(|(k, v)| ((*k).to_string(), v.clone()))
            .collect()
    }

    /// `markup` を、`OEBPS/text/c.xhtml` の中の `<svg>` として描いた画素。
    fn render_in_book(
        markup: &str,
        images: &HashMap<String, Arc<[u8]>>,
    ) -> Option<Arc<DecodedImage>> {
        let source = SvgBookImages {
            images,
            chapter_href: "OEBPS/text/c.xhtml",
        };
        decode_inline_svg(markup.as_bytes(), None, &source).map(|h| h.decode().unwrap())
    }

    fn pixel(img: &DecodedImage, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * img.width + x) * 4) as usize;
        [
            img.rgba[i],
            img.rgba[i + 1],
            img.rgba[i + 2],
            img.rgba[i + 3],
        ]
    }

    const SVG_NS: &str =
        r#"xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink""#;

    #[test]
    #[cfg(feature = "svg")]
    fn svg_image_draws_a_raster_image_of_the_book() {
        let images = book_images(&[
            (
                "OEBPS/img/a.png",
                solid(image::ImageFormat::Png, 8, 8, [255, 0, 0, 255]),
            ),
            (
                "OEBPS/img/b.gif",
                solid(image::ImageFormat::Gif, 8, 8, [0, 0, 255, 255]),
            ),
            (
                "OEBPS/img/c.webp",
                solid(image::ImageFormat::WebP, 8, 8, [0, 255, 0, 255]),
            ),
            (
                "OEBPS/img/d.jpg",
                solid(image::ImageFormat::Jpeg, 8, 8, [0, 0, 0, 255]),
            ),
        ]);
        // `xlink:href`・`href` のどちらでも、章からの相対と、アーカイブの根からの絶対で引ける。
        for (attr, name, expect) in [
            ("xlink:href", "../img/a.png", [255, 0, 0, 255]),
            ("href", "../img/a.png", [255, 0, 0, 255]),
            ("href", "/OEBPS/img/a.png", [255, 0, 0, 255]),
            ("xlink:href", "../img/b.gif", [0, 0, 255, 255]),
            ("xlink:href", "../img/c.webp", [0, 255, 0, 255]),
            ("xlink:href", "../img/d.jpg", [0, 0, 0, 255]),
            ("xlink:href", "../img/%61.png", [255, 0, 0, 255]),
        ] {
            let markup = format!(
                r#"<svg {SVG_NS} width="16" height="16" viewBox="0 0 16 16"><image {attr}="{name}" width="16" height="16"/></svg>"#
            );
            let img = render_in_book(&markup, &images).expect("svg renders");
            let px = pixel(&img, 8, 8);
            for (got, want) in px.iter().zip(expect) {
                assert!(
                    got.abs_diff(want) <= 3,
                    "{attr}={name}: {px:?} != {expect:?}"
                );
            }
        }
    }

    #[test]
    #[cfg(feature = "svg")]
    fn svg_image_does_not_draw_what_is_not_a_raster_image_of_the_book() {
        let inner_svg: Arc<[u8]> = br#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="red"/></svg>"#[..].into();
        let images = book_images(&[
            (
                "OEBPS/img/a.png",
                solid(image::ImageFormat::Png, 8, 8, [255, 0, 0, 255]),
            ),
            ("OEBPS/img/nested.svg", inner_svg.clone()),
            // 拡張子は png だが、中身は SVG・文字列。
            ("OEBPS/img/fake.png", inner_svg),
            ("OEBPS/img/text.png", b"not an image"[..].into()),
            (
                "outside.png",
                solid(image::ImageFormat::Png, 8, 8, [255, 0, 0, 255]),
            ),
        ]);
        for href in [
            // 本の外を指す・スキームを持つ・ファイルのパスらしいもの。
            "../../../outside.png",
            "..%2F..%2F..%2Foutside.png",
            "file:///etc/hostname",
            "file:../img/a.png",
            "http://example.com/a.png",
            "//example.com/a.png",
            "%66ile:///etc/hostname",
            "",
            // 本の中にあるが、ラスタ画像でないもの。
            "../img/nested.svg",
            "../img/fake.png",
            "../img/text.png",
            "../img/missing.png",
            // 章の下の相対ではなく、根からでもない名前。
            "a.png",
        ] {
            let markup = format!(
                r#"<svg {SVG_NS} width="16" height="16"><image xlink:href="{href}" width="16" height="16"/></svg>"#
            );
            let img = render_in_book(&markup, &images).expect("svg renders");
            assert!(
                img.rgba.chunks(4).all(|px| px[3] == 0),
                "href {href:?} was drawn"
            );
        }
    }

    #[test]
    #[cfg(feature = "svg")]
    fn svg_image_counts_only_the_first_sixteen_images() {
        let images = book_images(&[(
            "OEBPS/img/a.png",
            solid(image::ImageFormat::Png, 4, 4, [255, 0, 0, 255]),
        )]);
        let n = MAX_SVG_BOOK_IMAGES + 1;
        let cells: String = (0..n)
            .map(|i| {
                format!(
                    r#"<image xlink:href="../img/a.png" x="{}" y="0" width="10" height="10"/>"#,
                    i * 10
                )
            })
            .collect();
        let markup = format!(
            r#"<svg {SVG_NS} width="{}" height="10" viewBox="0 0 {} 10">{cells}</svg>"#,
            n * 10,
            n * 10
        );
        let img = render_in_book(&markup, &images).expect("svg renders");
        for i in 0..n {
            let drawn = pixel(&img, (i * 10 + 5) as u32, 5)[3] != 0;
            assert_eq!(drawn, i < MAX_SVG_BOOK_IMAGES, "image {i}");
        }
    }

    #[test]
    #[cfg(feature = "svg")]
    fn svg_image_is_counted_in_the_decode_budget() {
        let images = book_images(&[(
            "OEBPS/img/a.png",
            solid(image::ImageFormat::Png, 100, 100, [255, 0, 0, 255]),
        )]);
        let markup = format!(
            r#"<svg {SVG_NS} width="16" height="16"><image xlink:href="../img/a.png" width="16" height="16"/></svg>"#
        );
        // 画像の画素（100×100×4 = 40,000 バイト）に足りない残りでは、SVG の図形だけが描かれ、
        // 画像は描かれない。
        TEST_DECODE_LIMITS.with(|c| c.set(Some((30_000, 30_000))));
        let small = {
            let _budget = DecodeBudgetGuard::per_chapter();
            render_in_book(&markup, &images)
        };
        // 画像の画素と、描いた SVG の画素（16×16×4）の両方が収まる残りでは画像も描かれ、
        // その分だけ残りが減る。
        TEST_DECODE_LIMITS.with(|c| c.set(Some((41_100, 1_000_000))));
        let large = {
            let _budget = DecodeBudgetGuard::per_chapter();
            let img = render_in_book(&markup, &images);
            let left = DECODE_BUDGET.with(|b| b.get());
            (img, left)
        };
        TEST_DECODE_LIMITS.with(|c| c.set(None));
        assert!(small
            .expect("svg renders")
            .rgba
            .chunks(4)
            .all(|p| p[3] == 0));
        let (img, left) = large;
        assert_ne!(pixel(&img.expect("svg renders"), 8, 8)[3], 0);
        assert_eq!(left, Some(41_100 - 40_000 - 16 * 16 * 4));
    }

    #[test]
    #[cfg(feature = "svg")]
    fn svg_image_used_many_times_is_not_decoded_that_many_times() {
        // 2000×2000（RGBA で 16 MB）の画像を `<use>` で 100 回置くと、描くたびに復号するので
        // 1.6 GB になる。1 つの SVG の上限（128 MiB）を超えるので、画像は描かない。
        let images = book_images(&[(
            "OEBPS/img/a.png",
            solid(image::ImageFormat::Png, 2000, 2000, [255, 0, 0, 255]),
        )]);
        let uses: String = (0..100).map(|_| r##"<use xlink:href="#i"/>"##).collect();
        let markup = format!(
            r#"<svg {SVG_NS} width="16" height="16" viewBox="0 0 16 16"><defs><image id="i" xlink:href="../img/a.png" width="16" height="16"/></defs>{uses}</svg>"#
        );
        let start = std::time::Instant::now();
        let img = render_in_book(&markup, &images).expect("svg renders");
        assert!(img.rgba.chunks(4).all(|px| px[3] == 0));
        assert!(start.elapsed() < std::time::Duration::from_secs(5));
        // 少ない回数なら描かれる。
        let few = markup.replace(&uses, &r##"<use xlink:href="#i"/>"##.repeat(3));
        let img = render_in_book(&few, &images).expect("svg renders");
        assert_ne!(pixel(&img, 8, 8)[3], 0);
    }

    #[test]
    #[cfg(feature = "svg")]
    fn svg_data_uri_image_is_drawn_but_not_when_it_claims_too_large_a_size() {
        fn b64(bytes: &[u8]) -> String {
            const T: &[u8; 64] =
                b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let mut out = String::new();
            for c in bytes.chunks(3) {
                let n = (u32::from(c[0]) << 16)
                    | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
                    | u32::from(*c.get(2).unwrap_or(&0));
                for i in 0..4 {
                    if i <= c.len() {
                        out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
                    } else {
                        out.push('=');
                    }
                }
            }
            out
        }
        let png = solid(image::ImageFormat::Png, 8, 8, [255, 0, 0, 255]);
        let markup = format!(
            r#"<svg {SVG_NS} width="16" height="16"><image href="data:image/png;base64,{}" width="16" height="16"/></svg>"#,
            b64(&png)
        );
        let img = decode_image(markup.as_bytes(), None).expect("svg renders");
        assert_eq!(pixel(&img.decode().unwrap(), 8, 8), [255, 0, 0, 255]);
        // IHDR だけが 100000×100000 を名乗る PNG は、復号の前に断る。
        let mut huge = png[..16].to_vec();
        huge.extend_from_slice(&100_000u32.to_be_bytes());
        huge.extend_from_slice(&100_000u32.to_be_bytes());
        huge.extend_from_slice(&png[24..]);
        let markup = format!(
            r#"<svg {SVG_NS} width="16" height="16"><image href="data:image/png;base64,{}" width="16" height="16"/></svg>"#,
            b64(&huge)
        );
        let img = decode_image(markup.as_bytes(), None).expect("svg renders");
        assert!(img.decode().unwrap().rgba.chunks(4).all(|px| px[3] == 0));
    }

    #[test]
    #[cfg(feature = "svg")]
    fn svg_image_larger_than_the_decoder_cap_is_not_drawn() {
        // IHDR だけが 9000×9000 を名乗る PNG。1 辺の上限（8192）で、中身を読む前に断る。
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&9000u32.to_be_bytes());
        ihdr.extend_from_slice(&9000u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        png.extend_from_slice(&(ihdr.len() as u32).to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&ihdr);
        png.extend_from_slice(&[0, 0, 0, 0]);
        let images = book_images(&[("OEBPS/img/big.png", png.into())]);
        let markup = format!(
            r#"<svg {SVG_NS} width="16" height="16"><image xlink:href="../img/big.png" width="16" height="16"/></svg>"#
        );
        let img = render_in_book(&markup, &images).expect("svg renders");
        assert!(img.rgba.chunks(4).all(|px| px[3] == 0));
    }

    #[test]
    #[cfg(feature = "svg")]
    fn webp_gif_bmp_and_svgz_decode() {
        let img = image::RgbaImage::from_pixel(6, 4, image::Rgba([0, 128, 255, 255]));
        for format in [
            image::ImageFormat::WebP,
            image::ImageFormat::Gif,
            image::ImageFormat::Bmp,
        ] {
            let mut bytes = Vec::new();
            img.write_to(&mut std::io::Cursor::new(&mut bytes), format)
                .unwrap();
            let decoded = decode_image(&bytes, None).expect("decodes");
            assert_eq!((decoded.width(), decoded.height()), (6, 4), "{format:?}");
        }
        // SVGZ: gzip-compressed SVG renders like plain SVG.
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="red"/></svg>"#;
        let mut gz = Vec::new();
        {
            use std::io::Write;
            let mut encoder = flate2::write::GzEncoder::new(&mut gz, flate2::Compression::fast());
            encoder.write_all(svg).unwrap();
            encoder.finish().unwrap();
        }
        let decoded = decode_image(&gz, None).expect("svgz renders");
        assert_eq!((decoded.width(), decoded.height()), (10, 10));
        assert!(!is_blank(&decoded));
    }

    #[test]
    fn avif_is_not_decoded_but_dimensions_are_read() {
        // 自前の見本（tools/make_sample_avif.sh）: 64x48 のグラデーション、
        // 透明度なし。AVIF の画素は復号しないので、`decode_image` は `None`、
        // 縦横だけは ispe の箱から読める。壊れた中身でも落ちない。
        let bytes = include_bytes!("../tests/fixtures/sample.avif");
        assert!(decode_image(bytes, None).is_none());
        assert_eq!(crate::image::image_dimensions(bytes), Some((64, 48)));
        assert!(decode_image(&bytes[..bytes.len() / 2], None).is_none());
        let mut garbage = bytes.to_vec();
        for b in &mut garbage[40..] {
            *b = b.wrapping_mul(31).wrapping_add(7);
        }
        assert!(decode_image(&garbage, None).is_none());
        let _ = crate::image::image_dimensions(&garbage);
    }

    #[test]
    #[cfg(feature = "svg")]
    fn svg_script_and_foreign_object_do_not_render() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><script>alert(1)</script><foreignObject width="16" height="16"><div xmlns="http://www.w3.org/1999/xhtml">x</div></foreignObject></svg>"#;
        let decoded = decode_image(svg, None).expect("svg renders");
        assert!(is_blank(&decoded));
    }

    #[test]
    #[cfg(feature = "svg")]
    fn svg_nested_data_uri_is_rejected() {
        // data:image/svg+xml inside SVG would recurse into
        // sub-documents; only raster data URIs are honoured.
        let inner = "PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHdpZHRoPSIxNiIgaGVpZ2h0PSIxNiI+PHJlY3Qgd2lkdGg9IjE2IiBoZWlnaHQ9IjE2IiBmaWxsPSJyZWQiLz48L3N2Zz4=";
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><image href="data:image/svg+xml;base64,{inner}" width="16" height="16"/></svg>"#
        );
        let decoded = decode_image(svg.as_bytes(), None).expect("svg renders");
        assert!(is_blank(&decoded));
    }

    #[test]
    fn oversized_svg_is_rejected() {
        let mut svg =
            String::from(r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16">"#);
        svg.push_str(&"<rect width=\"1\" height=\"1\"/>".repeat(MAX_SVG_ELEMENTS + 1));
        svg.push_str("</svg>");
        assert!(decode_image(svg.as_bytes(), None).is_none());
    }

    #[test]
    fn huge_dimension_png_is_rejected() {
        // IHDR claiming 100000x100000 with a tiny body: the
        // decoder limits must refuse before allocating.
        let mut png = Vec::new();
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&100_000u32.to_be_bytes());
        ihdr.extend_from_slice(&100_000u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        png.extend_from_slice(&(ihdr.len() as u32).to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&ihdr);
        png.extend_from_slice(&[0, 0, 0, 0]); // CRC (wrong on purpose)
        assert!(decode_image(&png, None).is_none());
    }
}

#[cfg(test)]
mod glyph_tests {
    use super::*;

    fn fonts() -> FontSystem {
        let mut fs = FontSystem::new();
        // Register the test font (see `Engine::new`).
        fs.db_mut()
            .load_font_data(include_bytes!("../tests/fonts/HayateTestSerif.ttf").to_vec());
        fs
    }

    fn plain_style() -> RunStyle {
        RunStyle::from_computed(&ComputedStyle::default(), &LayoutSettings::default(), &[])
    }

    /// 区間が章の全字形を持つので、`Glyph` と `Item` の大きさは組む間のメモリに直接効く。
    /// 欄を足してこのテストが落ちたら、字ごとに違う値でない欄を `GlyphDeco` へ置けないか考える。
    /// 大きさを変えるのが正しいときは、メモリの測定を取り直してから値を直す。
    #[test]
    fn glyph_and_item_stay_small() {
        assert_eq!(std::mem::size_of::<Glyph>(), 64);
        assert_eq!(std::mem::size_of::<Item>(), 80);
    }

    #[test]
    fn plain_run_has_no_deco() {
        let mut fs = fonts();
        let mut shaper = Shaper::new(&mut fs);
        let glyphs = shaper.shape("abc de", 20.0, false, &plain_style(), 7);
        assert_eq!(glyphs.len(), 6);
        assert!(glyphs.iter().all(|g| g.deco.is_none()));
        let offsets: Vec<u32> = glyphs.iter().map(|g| g.char_offset).collect();
        assert_eq!(offsets, vec![7, 8, 9, 10, 11, 12]);
        assert!(glyphs.iter().all(|g| g.char_len == 1));
    }

    #[test]
    fn decorated_run_shares_one_deco() {
        let mut fs = fonts();
        let mut shaper = Shaper::new(&mut fs);
        let mut style = plain_style();
        style.link = Some(Arc::from("chapter.xhtml#a"));
        style.underline = true;
        style.overline = true;
        style.line_through = true;
        style.background = Some([1, 2, 3, 4]);
        style.decoration_style = Some("wavy".to_string());
        style.decoration_color = Some([5, 6, 7, 8]);
        style.decoration_thickness = Some(2.5);
        style.baseline_shift = 0.25;
        let glyphs = shaper.shape("abc", 20.0, false, &style, 0);
        assert_eq!(glyphs.len(), 3);
        let first = glyphs[0].deco.as_ref().expect("装飾がある");
        for g in &glyphs {
            // 区間の字形は同じ割り当てを共有する。
            assert!(Arc::ptr_eq(g.deco.as_ref().unwrap(), first));
            assert_eq!(g.link().map(|l| &**l), Some("chapter.xhtml#a"));
            assert!(g.underline() && g.overline() && g.line_through());
            assert_eq!(g.background(), Some([1, 2, 3, 4]));
            assert_eq!(g.decoration_style(), Some("wavy"));
            assert_eq!(g.decoration_color(), Some([5, 6, 7, 8]));
            assert_eq!(g.decoration_thickness(), Some(2.5));
            assert_eq!(g.baseline_shift(), 0.25);
            assert!(g.emphasis().is_none());
            assert!(!g.emphasis_under());
        }
    }

    #[test]
    fn emphasis_marks_only_non_whitespace_glyphs() {
        let mut fs = fonts();
        let mut shaper = Shaper::new(&mut fs);
        let mut style = plain_style();
        style.emphasis = true;
        style.emphasis_under = true;
        style.underline = true;
        let glyphs = shaper.shape("a b", 20.0, false, &style, 0);
        assert_eq!(glyphs.len(), 3);
        // 空白の字形は元の装飾のまま（圏点も `emphasis_under` も付かない）。
        let space = &glyphs[1];
        assert!(space.emphasis().is_none() && !space.emphasis_under());
        assert!(space.underline());
        // 空白以外の字形は、圏点を足した装飾を 1 つだけ共有する。
        for g in [&glyphs[0], &glyphs[2]] {
            assert!(g.emphasis().is_some() && g.emphasis_under());
            assert!(g.underline());
        }
        assert!(Arc::ptr_eq(
            glyphs[0].deco.as_ref().unwrap(),
            glyphs[2].deco.as_ref().unwrap()
        ));
        // 印の字形には、元の `shape` が消す欄（下線など）が付かない。
        let mark = glyphs[0].emphasis().unwrap();
        assert!(mark.annotation);
        assert!(!mark.underline());
        assert!(mark.emphasis().is_none());
    }

    #[test]
    fn emphasis_without_other_decoration_still_marks() {
        let mut fs = fonts();
        let mut shaper = Shaper::new(&mut fs);
        let mut style = plain_style();
        style.emphasis = true;
        let glyphs = shaper.shape("ab", 20.0, false, &style, 0);
        for g in &glyphs {
            assert!(g.emphasis().is_some());
            assert!(!g.emphasis_under());
            assert!(g.link().is_none() && !g.underline() && g.background().is_none());
        }
    }

    /// 字形の位置を `u32`・`u16` で持つが、表示項目に出る値は以前と同じく
    /// 届かない大きさを `u32::MAX`・`u16::MAX` で止めた値になる。
    #[test]
    fn char_position_saturates_like_display_item() {
        let mut fs = fonts();
        let mut shaper = Shaper::new(&mut fs);
        let style = plain_style();
        let edge = u32::MAX as usize;
        let glyphs = shaper.shape("abc", 20.0, false, &style, edge - 1);
        let offsets: Vec<u32> = glyphs.iter().map(|g| g.char_offset).collect();
        assert_eq!(offsets, vec![u32::MAX - 1, u32::MAX, u32::MAX]);
        let glyphs = shaper.shape("ab", 20.0, false, &style, usize::MAX / 2);
        assert!(glyphs.iter().all(|g| g.char_offset == u32::MAX));
        // 表示項目へはそのまま渡す。
        let DisplayItem::Glyph(p) = placement(&glyphs[0], 0.0, 0.0, 1.0, 1.0, false) else {
            panic!("字形の表示項目になる");
        };
        assert_eq!((p.char_offset, p.char_len), (u32::MAX, 1));
        // やわらかいハイフンの記号も、同じ止め方をする。
        let mut items = Vec::new();
        push_horizontal_text(&mut shaper, "ab\u{00ad}cd", 20.0, &style, edge, &mut items);
        let hyphen = items
            .iter()
            .find_map(|i| match i {
                Item::Hyphen { glyph, .. } => Some(glyph),
                _ => None,
            })
            .expect("ハイフンの記号がある");
        assert_eq!((hyphen.char_offset, hyphen.char_len), (u32::MAX, 0));
    }

    /// 字体の選び方を、字の幅ではなく選ばれた字体で確かめる（テストの字体の一覧には
    /// 試験用の字体 1 つしか無く、OS の字体に頼れない）。
    #[test]
    fn font_family_list_picks_the_first_installed_font_or_generic() {
        let mut fs = FontSystem::new_with_locale_and_db(
            "en-US".to_string(),
            cosmic_text::fontdb::Database::new(),
        );
        fs.db_mut()
            .load_font_data(include_bytes!("../tests/fonts/HayateTestSerif.ttf").to_vec());
        let installed = fs
            .db()
            .faces()
            .next()
            .and_then(|face| face.families.first().map(|(name, _)| name.clone()))
            .expect("試験用の字体が 1 つある");
        let mut shaper = Shaper::new(&mut fs);
        let pick = |shaper: &mut Shaper, list: &str| -> String {
            let style = ComputedStyle {
                font_family: Some(list.to_string()),
                ..ComputedStyle::default()
            };
            let run = RunStyle::from_computed(&style, &LayoutSettings::default(), &[]);
            match &shaper.usable_family(&run) {
                FamilyChoice::Name(name) => format!("name:{name}"),
                FamilyChoice::Book { name, .. } => format!("name:{name}"),
                FamilyChoice::Serif => "serif".to_string(),
                FamilyChoice::SansSerif => "sans-serif".to_string(),
                FamilyChoice::Monospace => "monospace".to_string(),
            }
        };
        // 先頭が無く、2 番目も無いときは、3 番目の総称を使う。
        assert_eq!(
            pick(&mut shaper, "Courier New, Courier, monospace"),
            "monospace"
        );
        // 4 番目以降の総称も見る。
        assert_eq!(pick(&mut shaper, "A, B, C, D, monospace"), "monospace");
        // 最初に見つかった総称を使う。
        assert_eq!(pick(&mut shaper, "A, sans-serif, monospace"), "sans-serif");
        // 総称より前にある字体は、あれば使う。
        assert_eq!(
            pick(
                &mut shaper,
                &format!("A, {}, monospace", installed.to_ascii_uppercase())
            ),
            format!("name:{}", installed.to_ascii_uppercase())
        );
        // 先頭の字体があれば、後ろは見ない。
        assert_eq!(
            pick(&mut shaper, &format!("{installed}, monospace")),
            format!("name:{installed}")
        );
        // 総称だけのときも、そのまま。
        assert_eq!(pick(&mut shaper, "monospace"), "monospace");
        // どれも無いときは、先頭のまま（あとは cosmic-text の代替に任せる）。
        assert_eq!(pick(&mut shaper, "A, B"), "name:A");
    }
}
