//! Typesetting: blocks -> items -> columns/rows -> display list.
//!
//! Approach: shape each text run horizontally with harfrust (with the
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

use crate::anchor_table::{AnchorTable, Anchors};
use crate::assist::svg_name;
use crate::book::{Book, ImageProblem, ReadNotes};
use crate::chapter_fonts::FontTable;
use crate::color::Color;
use crate::css::{
    unpack_indent, AlignItems, BackgroundRepeat, BackgroundSize, BlendKeyword, BorderImageRepeat,
    BoxAlign, BoxPosition, BoxSizing, CaptionSide, Clear, ComputedStyle, DecorationStyle, Display,
    EdgeRules, ElementWritingMode, EmptyCells, FlexDirection, Float, FontKerning,
    FontVariantPosition, Hyphens, ItemAlignment, JustifyContent, LineBreak, LineHeight, LineStyle,
    ObjectFit, Overflow, PageContext, PageParity, Position, ResolveContext, RubyOverhang,
    SizeAdjust, StyleSheet, TableLayout, TextAlign, TextAutospace, TextOrientation, TextOverflow,
    TextSpacingTrim, TextWrap, TrackSize, TransformFn, AUTO_UNDERLINE_OFFSET, NO_HYPHEN_LIMIT,
};
use crate::display::BASELINE_RATIO;
use crate::display::{
    mark_positioned, restack, transformed_bounds, union_rect, ClipCoord, ClipPath, DisplayEffects,
    DisplayItem, FilterFn, GlyphKind, GlyphPlacement, Gradient, GradientKind, ImageHandle,
    ImageMeta, ImagePlacement, LineInk, LinkArea, LinkTarget, Page, PaintMarks, PlacedFrom, Rect,
    RectMark, RectPlacement, Shadow, StrokeOrder, TextStroke, Transform, NO_BREAK_OFFSET,
    UNCOUNTED_BREAK,
};
use crate::fonts::{FontId, FontSystem, FontWeight, GlyphFlags};
use crate::html::{
    attributes, is_dropped_from_plain, next_hints, ws_carry_update, Block, ElemId, ElemRef,
    ElemTable, Inline, Look, RubyMark,
};
use crate::location::{CharOffset, TextRange};
use crate::sheet_cache::{CssText, SheetCache, Source};
use crate::whitespace::{self, PlainMask};
use crate::{
    FontAlias, Hyphenation, LayoutSettings, Limit, LinePitchMode, PageSide, Result, WritingMode,
};
use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

mod bidi;
#[cfg(test)]
pub(crate) mod book_language_tests;
// 組版はまだ箱の木を読まないので、テストのほかでは呼ぶ所が無い。つないだらこの指定は満たされなく
// なり、警告で知らせる。
#[cfg_attr(not(test), expect(dead_code, reason = "not wired into the layout yet"))]
mod boxtree;
#[cfg(test)]
mod ceilings_tests;
#[cfg(test)]
mod color_scheme_tests;
#[cfg(test)]
mod column_rule_tests;
#[cfg(test)]
mod common_css_tests;
#[cfg(feature = "complex-scripts")]
pub(crate) mod complex;
mod east_asian_width;
#[cfg(test)]
mod element_language_tests;
#[cfg(test)]
mod generic_families_tests;
mod graphemes;
#[cfg(test)]
mod han_punctuation_tests;
#[cfg(test)]
mod han_weights_tests;
#[cfg(test)]
mod html_attr_tests;
// 型を足す口（`Patterns::from_tex` を呼ぶアプリの API）は、まだ無い。
mod generated;
#[cfg_attr(not(any(test, fuzzing)), allow(dead_code))]
pub(crate) mod hyphenate;
mod image_decode;
#[cfg(test)]
mod image_margin_tests;
#[cfg(test)]
mod inline_margin_tests;
#[cfg(all(test, feature = "svg"))]
mod inline_svg_tests;
#[cfg(test)]
mod latin_body_tests;
#[cfg(test)]
mod latin_font_tests;
#[cfg(test)]
mod link_line_tests;
#[cfg(test)]
mod list_marker_tests;
pub(crate) use generated::{Collected, Generated, Piece, Span};
mod list_numbers;
#[cfg(test)]
mod list_spacing_tests;
mod math;
mod math_dict;
mod math_table;
pub(crate) use math_table::MathMetrics;
#[cfg(test)]
mod mincho_tests;
#[cfg(test)]
mod monospace_tests;
#[cfg(test)]
mod named_pages_tests;
mod native_shaper;
#[cfg(test)]
mod nested_align_tests;
#[cfg(test)]
mod padding_nest_tests;
#[cfg(test)]
mod page_geometry_tests;
mod paper_boxes;
#[cfg(test)]
mod root_dir_tests;
mod round_border;
#[cfg(test)]
mod run_state_tests;
mod seams;
#[cfg(test)]
mod seams_tests;
#[cfg(test)]
mod segment_compare;
mod shaper;
#[cfg(test)]
mod shaper_golden;
mod svg;
#[cfg(feature = "svg")]
mod svg_expand;
mod table;
mod table_roles;
#[cfg(test)]
use table::cell_min_content_len;
#[cfg(test)]
pub(crate) use table::COLUMN_SPEC_CALLS;
use table::{
    emit_table, row_spec_of, shared_cell_spec, shared_row_spec, CellSpec, PlacedCell, RowGroup,
    RowSpec, TableCell, TableColumn, TableRow, TableSpec,
};
mod table_borders;
pub(crate) use table_borders::MAX_TABLE_SLOTS;
mod table_widths;
#[cfg(test)]
mod user_css_tests;
mod vertical_orientation;
/// 割注。
mod warichu;
mod word_joins;
mod word_runs;
/// このスレッドの組版で、辞書を後で引かず項目を作るときに引く（結果を比べるテストのため）。
#[cfg(test)]
pub(crate) fn set_eager_hyphenation(eager: bool) {
    word_runs::EAGER.set(eager);
}
#[cfg(test)]
use crate::display::DecodedImage;
#[cfg(test)]
use image_decode::decode_image;
pub(crate) use image_decode::{decode_font_png, MAX_IMAGE_ALLOC, MAX_IMAGE_DIMENSION};
pub(crate) use image_decode::{
    decode_halved, decode_inline_svg, decode_narrow, decode_pixels, decode_raster, decode_shrunk,
    exif_orientation, halve, image_handle, raster_header, raster_size, shrink_gray, Narrow,
};
use math::math_item;
#[cfg(test)]
pub(crate) use math::{FORCE_BREAKS, NO_BREAKS, WHOLE_PAGE};
use shaper::Shaper;
#[cfg(test)]
pub(crate) use shaper::SHAPE_CALLS;
#[cfg(feature = "svg")]
use svg::SvgPicture;
#[cfg(test)]
use svg::MAX_SVG_BOOK_IMAGES;
use svg::{
    build_svg_font_db, svg_font_emphasis, svg_font_families, svg_has_text, SvgBookImages,
    SvgFontCache, SvgPreferred,
};
pub(crate) use svg::{Refused, SvgImage, MAX_SVG_BYTES, MAX_SVG_ELEMENTS};
use word_joins::WordWrap;

/// 同じ整形の区間で共有する、まれな装飾（リンク・圏点・下線・背景・字形の上下ずれなど）。
///
/// 1 回の `Shaper::shape` で高々 1 つ作り、区間の字形が `Arc` で共有する。
/// 字形ごとに持つと 1 字形が 128 バイトになり、章全体の区間（`Segment`）が
/// 組む間のメモリの大半を占める。装飾の無い字形は `None` の 8 バイトだけを持つので、
/// 行を分けるために字形を複製する（`Item::clone`）ときも軽い。
///
/// 共有しているので、作った後に書き換えない。字形ごとに変えたい値
/// （`annotation`・`z_index`）は `Glyph` に直接置く。
/// `text-underline-offset` と `text-underline-position`。字の装飾の型を大きくしないように、2 バイトに
/// 詰める。下の 14 ビットが px の 4 倍（±2047px に寄せる）、上の 2 ビットが置き方。
#[derive(Debug, Clone, Copy, PartialEq)]
struct LinePlace(u16);

impl LinePlace {
    /// `auto` の px の印。
    const AUTO: u16 = 0x2000;

    fn new(offset: f32, position: u8) -> Self {
        let px = if offset == AUTO_UNDERLINE_OFFSET {
            Self::AUTO
        } else {
            (offset * 4.0).round().clamp(-8191.0, 8191.0) as i16 as u16 & 0x3fff
        };
        let side = u16::from(position & EdgeRules::UNDER != 0)
            | u16::from(position & EdgeRules::UNDER_LEFT != 0) << 1;
        Self(px | side << 14)
    }

    fn offset(self) -> Option<f32> {
        let px = self.0 & 0x3fff;
        // 14 ビットの符号を広げる。
        (px != Self::AUTO).then(|| f32::from((px << 2) as i16 >> 2) * 0.25)
    }

    fn position(self) -> u8 {
        let under = if self.0 & 0x4000 != 0 {
            EdgeRules::UNDER
        } else {
            0
        };
        let left = if self.0 & 0x8000 != 0 {
            EdgeRules::UNDER_LEFT
        } else {
            0
        };
        under | left
    }
}

impl Default for LinePlace {
    fn default() -> Self {
        Self::new(AUTO_UNDERLINE_OFFSET, 0)
    }
}

#[derive(Clone, Default)]
#[cfg_attr(test, derive(Debug))]
struct GlyphDeco {
    link: Option<Arc<str>>,
    /// リンクの字で、本がリンクの下線を外した。
    link_plain: bool,
    /// 圏点 mark glyph (half size), when text-emphasis applies.
    emphasis: Option<Box<Glyph>>,
    /// Mark on the under side (`text-emphasis-position`).
    emphasis_under: bool,
    underline: bool,
    overline: bool,
    line_through: bool,
    background: Option<[u8; 4]>,
    /// `text-decoration-style` (solid/dashed/dotted/double/wavy).
    decoration_style: Option<DecorationStyle>,
    decoration_color: Option<[u8; 4]>,
    /// CSS の `color`。塗りの色と違う字の、下線の色を決める。
    text_color: Option<[u8; 4]>,
    decoration_thickness: Option<f32>,
    underline_place: LinePlace,
    /// `vertical-align` baseline shift, ratio of font size.
    baseline_shift: f32,
    /// 字の要素の `line-height` の px（掛け直す前）。指定が無いか、読まないときは 0。
    line_height: f32,
    /// 縦組みの横倒しの欧文の字に付く、分ける所を引くための材料（並びの字が分け合う）。
    word: Option<Arc<word_runs::LazyWord>>,
}

impl GlyphDeco {
    /// 全部が既定の値か。既定なら字形は `GlyphDeco` を持たない（`None`）。
    fn is_default(&self) -> bool {
        self.link.is_none()
            && self.word.is_none()
            && self.emphasis.is_none()
            && !self.emphasis_under
            && !self.underline
            && !self.overline
            && !self.line_through
            && self.background.is_none()
            && self.decoration_style.is_none()
            && self.decoration_color.is_none()
            && self.text_color.is_none()
            && self.decoration_thickness.is_none()
            && self.underline_place == LinePlace::default()
            && self.baseline_shift == 0.0
            && self.line_height == 0.0
    }
}

/// 空白を保つ（`white-space: pre`・`pre-wrap`）所の空白の字形の種類。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Kept {
    /// 保たない空白と、空白でない字。
    #[default]
    No,
    /// 行の頭でも描く空白。
    Space,
    /// 次のタブ位置まで送るタブ。`advance` はタブ位置の間隔。
    Tab,
}

/// `items` の空白の字形に、組んだ文章 `text` の空白とタブを順に当てる。
fn keep_spaces(items: &mut [Item], text: &str, tab_size: f32) {
    let mut spaces = text.chars().filter(|&c| c == ' ' || c == '\t');
    for item in items {
        if let Item::Glyph(g) = item {
            if g.ch == ' ' {
                match spaces.next() {
                    Some('\t') => {
                        g.marks.set_kept(Kept::Tab);
                        g.advance *= tab_size.max(0.0);
                    }
                    Some(_) => g.marks.set_kept(Kept::Space),
                    None => break,
                }
            }
        }
    }
}

/// 字形の小さな印。`Glyph` を大きくしないように 1 バイトにまとめる。
#[derive(Clone, Copy, Default)]
#[cfg_attr(test, derive(Debug))]
struct GlyphMarks(u8);

impl GlyphMarks {
    /// 本文でこの字形の直後がソフトハイフンで、`hyphens: none` なのでそこでは折り返さない。
    const BEFORE_SOFT_HYPHEN: u8 = 1;
    const KEPT_SPACE: u8 = 2;
    const TAB: u8 = 4;
    /// ルビの親の字と読みで、組の始まる字形。
    const PAIR_START: u8 = 8;
    /// ルビの親の字で、読みの無い組の始まる字形。
    const UNREAD_PAIR: u8 = 16;
    /// 描かない親の字。読みだけを次の行へ続けるとき、読みを置く高さのために残す。
    const NOT_DRAWN: u8 = 32;

    fn before_soft_hyphen(self) -> bool {
        self.0 & Self::BEFORE_SOFT_HYPHEN != 0
    }

    fn pair_start(self) -> bool {
        self.0 & Self::PAIR_START != 0
    }

    fn set_pair_start(&mut self) {
        self.0 |= Self::PAIR_START;
    }

    fn unread_pair(self) -> bool {
        self.0 & Self::UNREAD_PAIR != 0
    }

    fn set_unread_pair(&mut self) {
        self.0 |= Self::UNREAD_PAIR;
    }

    fn not_drawn(self) -> bool {
        self.0 & Self::NOT_DRAWN != 0
    }

    /// 組の頭の印を、前に足した字 `first` へ移す。
    fn move_pair_marks(&mut self, first: &mut Self) {
        let marks = Self::PAIR_START | Self::UNREAD_PAIR;
        first.0 |= self.0 & marks;
        self.0 &= !marks;
    }

    fn set_before_soft_hyphen(&mut self) {
        self.0 |= Self::BEFORE_SOFT_HYPHEN;
    }

    fn kept(self) -> Kept {
        if self.0 & Self::TAB != 0 {
            Kept::Tab
        } else if self.0 & Self::KEPT_SPACE != 0 {
            Kept::Space
        } else {
            Kept::No
        }
    }

    fn set_kept(&mut self, kept: Kept) {
        self.0 &= !(Self::KEPT_SPACE | Self::TAB);
        self.0 |= match kept {
            Kept::No => 0,
            Kept::Space => Self::KEPT_SPACE,
            Kept::Tab => Self::TAB,
        };
    }
}

/// 区間が章の全字形を持つので、`Glyph` と、それを持つ `Item` の大きさは、
/// 組む間のメモリに直接効く（大きさはテストで固定してある）。
/// 装飾の欄は、字形ごとに違う値でなければ `GlyphDeco` へ置く。
#[derive(Clone)]
#[cfg_attr(test, derive(Debug))]
struct Glyph {
    font_id: fontdb::ID,
    glyph_id: u16,
    font_size: f32,
    weight: fontdb::Weight,
    flags: GlyphFlags,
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
    /// 縦組みで 90 度回して描くと、字形を引く所で決めた字（ダッシュ、縦用の字形を持たないリーダーと
    /// `“”`）。
    turned: bool,
    /// 直前の字形との間で行を折り返さない（`word_joins`）。
    joined: bool,
    /// 整形済みの文章の空白とタブか、直後がソフトハイフンか。
    marks: GlyphMarks,
    /// `word-break: break-all` と `overflow-wrap`。`break-word` と `anywhere` の字の語は、行より長い
    /// ときだけ字の間で分ける。`anywhere` は、表の列の最小の幅も字の単位で数える。
    wrap: WordWrap,
    /// 描く位置のずれ（1/64 画素）。右と下が正。字の枠（当たり判定と選択の矩形）は動かさない。
    /// ±511 画素ほどを超えるずれは端で止まる（字の大きさが 500 画素を超える本でだけ起きる）。
    offset: [i16; 2],
    /// Shared decorations for the whole shaped run (shadow /
    /// transform / clip / filter / mask); `None` when plain, so
    /// cloning a glyph for line breaking stays cheap.
    effects: Option<Arc<DisplayEffects>>,
    z_index: i32,
}

impl Glyph {
    /// 前の字から離さない字形か。整形で 1 まとまりになった字形（`ｶﾞ` の類）と、前進幅の無い、
    /// 前の字形と同じまとまりの記号か見えない字は、行の分け目や両端揃えで離さない。まとまりの
    /// 続きの字形は、行を分ける前に範囲が終わりの位置へ移るので、印で見る。`text-transform` で
    /// 増えた字（`ß` の `SS`）は、前進幅があれば分けてよい。
    fn attaches_to(&self, previous: &Glyph) -> bool {
        self.flags.held()
            || (self.advance == 0.0
                && (self.flags.continues_cluster()
                    || self.char_offset == previous.char_offset
                    || (self.is_unseen() && !previous.ch.is_whitespace())))
    }

    /// 場所を取らない見えない字（方向の制御など）か。親の字と同じ行に置き、禁則の表では
    /// 飛ばして前後の字を見る。
    fn is_unseen(&self) -> bool {
        self.advance == 0.0 && crate::speech::is_default_ignorable(self.ch)
    }

    /// 縦組みで字を 90 度回して描くか。
    fn rotated_in_vertical(&self) -> bool {
        self.turned || rotate_in_vertical(self.ch)
    }
    fn link(&self) -> Option<&Arc<str>> {
        self.deco.as_deref().and_then(|d| d.link.as_ref())
    }
    /// この字の下線を `LinkTracker` が引くか。
    fn link_draws_underline(&self) -> bool {
        self.deco
            .as_deref()
            .is_some_and(|d| d.link.is_some() && !d.link_plain)
    }
    fn emphasis(&self) -> Option<&Glyph> {
        self.deco.as_deref().and_then(|d| d.emphasis.as_deref())
    }
    fn emphasis_mut(&mut self) -> Option<&mut Glyph> {
        // 同じ装飾を分け合う字があるので、圏点を持つ字だけ自分の分にしてから書き換える。
        self.emphasis()?;
        Arc::make_mut(self.deco.as_mut()?).emphasis.as_deref_mut()
    }
    /// 圏点を反対の側に打つ（割注の 2 行目は、行の外の側に打つ）。
    fn set_emphasis_under(&mut self) {
        if let Some(deco) = self.deco.as_mut().filter(|d| d.emphasis.is_some()) {
            Arc::make_mut(deco).emphasis_under = true;
        }
    }
    /// `outer` が割注の外に引くリンクと線を、字から外す。
    fn drop_lines_of(&mut self, outer: warichu::Outer) {
        if let Some(deco) = self.deco.as_mut() {
            let deco = Arc::make_mut(deco);
            if outer.link && deco.link.take().is_some() {
                deco.underline = false;
            }
            deco.underline &= !outer.underline;
            deco.overline &= !outer.overline;
        }
    }
    /// 割注の外に引くリンクと線だけを残す。
    fn keep_lines_of(&mut self, outer: warichu::Outer) {
        if let Some(deco) = self.deco.as_mut() {
            let deco = Arc::make_mut(deco);
            if !outer.link {
                deco.link = None;
            }
            deco.underline &= outer.underline;
            deco.overline &= outer.overline;
            deco.line_through = false;
            deco.background = None;
            deco.emphasis = None;
            deco.baseline_shift = 0.0;
        }
    }
    /// 縦の列の右の傍線を、左の外の側へ移す（割注の 2 行目は、右が 1 行目との間になる）。
    /// 左にも線がある字は、そのまま両側に引く。
    fn move_underline_to_overline(&mut self) {
        if let Some(deco) = self.deco.as_mut().filter(|d| d.underline && !d.overline) {
            let deco = Arc::make_mut(deco);
            deco.underline = false;
            deco.overline = true;
        }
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
    fn decoration_style(&self) -> Option<DecorationStyle> {
        self.deco.as_deref().and_then(|d| d.decoration_style)
    }
    fn decoration_color(&self) -> Option<[u8; 4]> {
        self.deco.as_deref().and_then(|d| d.decoration_color)
    }

    /// CSS の `color`。下線の色のもと。
    fn text_color(&self) -> [u8; 4] {
        self.deco
            .as_deref()
            .and_then(|d| d.text_color)
            .unwrap_or(self.color)
    }
    fn decoration_thickness(&self) -> Option<f32> {
        self.deco.as_deref().and_then(|d| d.decoration_thickness)
    }
    fn underline_offset(&self) -> Option<f32> {
        self.deco
            .as_deref()
            .and_then(|d| d.underline_place.offset())
    }
    fn underline_position(&self) -> u8 {
        self.deco
            .as_deref()
            .map_or(0, |d| d.underline_place.position())
    }
    fn baseline_shift(&self) -> f32 {
        self.deco.as_deref().map_or(0.0, |d| d.baseline_shift)
    }
}

#[derive(Clone)]
#[cfg_attr(test, derive(Debug))]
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
        /// How far the reading may hang over the character before and
        /// after the base (kana and punctuation only), in px. Set by
        /// `settle_ruby_hang` once the neighbours are known.
        hang: [f32; 2],
    },
    /// 縦中横: glyphs set horizontally inside one cell of `cell` px.
    Tcy {
        glyphs: Vec<Glyph>,
        cell: f32,
    },
    /// Sideways run (long digit strings / Latin words) kept unbroken. A word
    /// that may be hyphenated also carries where; the line breaker splits it
    /// into runs and [`Item::Hyphen`] markers only where a line overflows.
    Sideways(Vec<Glyph>, Option<Arc<WordSplit>>),
    /// Inline `writing-mode: vertical-*` span inside horizontal
    /// text: glyphs stacked top-to-bottom in one column cell.
    VerticalRun(Vec<Glyph>),
    /// 割注: half-size text split into two rows inside one line.
    /// `content[..split]` is the first row and the rest the second
    /// (right-then-left in vertical, top-then-bottom in horizontal);
    /// `Item::Break` in `content` is a forced row end. `size` is the
    /// base (full) font size. See [`warichu`].
    Warichu {
        content: Vec<Item>,
        split: usize,
        size: f32,
        outer: warichu::Outer,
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
        /// 矩形と、行に合わせるための情報（項目を大きくしないように別に持つ）。
        extra: Box<MathExtra>,
        /// ベースラインを決める字の大きさ。
        baseline_size: f32,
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
        /// `vertical-align` of an image with `lift`: `middle`, `top` and `bottom` replace the baseline.
        valign: BoxAlign,
        /// Font size around the image, which `middle` measures from.
        font: f32,
        /// Position in the chapter's text, for a page that holds no letters. `u32::MAX`: none.
        at: u32,
        /// Source and `alt` for the placed image; `None` for a marker.
        meta: Option<Box<ImageMeta>>,
        /// `visibility: hidden`: the image keeps its place and is not painted.
        hidden: bool,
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
    /// 行の揃えを変える。2 つ目が真の間は、段落の最後の行もこの揃えにする（独立した行の式）。
    AlignChange(TextAlign, bool),
    /// First-line indent (kept at column/row start).
    Indent(f32),
    /// これより後の行の、右の端の側を空ける長さ（右から左の欄の中の塊の余白）。0 で戻す。
    /// 行の分け手が読み、行には残らない。箱の木が入ったら外す。
    EndInset(f32),
    /// Margin space (dropped at column/row start).
    Space(f32),
    /// 強制の改行。本文の位置に数える改行はその位置、ほかは `NO_BREAK_OFFSET`。
    Break(u32),
    /// Table cell boundary with the cell's own style.
    CellEnd {
        spec: Arc<CellSpec>,
    },
}

/// 式の項目の、字形と寸法のほかの情報。
#[derive(Clone)]
#[cfg_attr(test, derive(Debug))]
struct MathExtra {
    rects: Vec<math::MathRect>,
    /// 組んだ大きさから縮めた倍率。
    scale: f32,
    /// 縮めても行に入らないときに、式の代わりに置く本文の字。
    fallback: Vec<Item>,
    /// 行を分けられる所（`x` の小さい順）。
    breaks: Vec<MathBreak>,
    /// 1 つの式を割った一部。
    split: bool,
    /// 前の区切りの続き。前の区切りと同じ行には置かず、行の頭に来ても行頭の禁則を掛けない。
    continues: bool,
    /// 行は分けても、ページは分けない式（本文の範囲を区切りごとに分けられない式）。
    whole_page: bool,
    /// 本文が `alttext` の式で、どの字形も式の全体を指す。
    described: bool,
    /// 画面の行の長さに合わせて縮めた倍率。次の行へ送ったときに、戻してそこで合わせ直す。
    unshrunk: Option<f32>,
    /// 独立した行の式。分けた行は、同じ幅の枠に入れて位置をそろえる。
    display: bool,
    /// 分けた独立した行の式の、行をそろえる枠の幅。分ける前は 0。
    measure: f32,
    /// 親の `vertical-align` で式ごと上げる量（px。下げるときは負）。
    lift: f32,
}

/// 式を分けられる所の種類。関係の記号を先に、二項の演算子、区切りの順に選ぶ。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum MathBreakKind {
    /// 幅に関係なく分ける。
    Forced,
    Relation,
    Binary,
    Separator,
}

/// 式を分けられる 1 つの所。そこより前の幅と、字形と矩形の数を持つ。
#[derive(Clone, Copy, Debug)]
struct MathBreak {
    x: f32,
    glyphs: usize,
    rects: usize,
    kind: MathBreakKind,
    /// 同じ種類の中の順。大きいほど先に選ぶ。入れ子の行の中の所は、深さの分だけ下げる。
    /// [`MathBreak::BAD`] 以下は、種類によらず最後に選ぶ。
    rank: u8,
    /// 続きの行の字下げ。
    indent: f32,
}

impl MathBreak {
    const GOOD: u8 = 160;
    const NORMAL: u8 = 100;
    /// 入れ子の深さ（上限 32）を引いても、ほかの順と重ならない。
    const BAD: u8 = 40;
}

impl Item {
    /// この項目が持つ字形を、ルビの読みも含めてすべて渡す。
    fn for_each_glyph_mut(&mut self, mut f: impl FnMut(&mut Glyph)) {
        self.visit_glyphs(&mut f);
    }

    fn visit_glyphs(&mut self, f: &mut dyn FnMut(&mut Glyph)) {
        match self {
            Item::Glyph(glyph) | Item::Hyphen { glyph, .. } => f(glyph),
            Item::Ruby { base, rt, .. } => base.iter_mut().chain(rt).for_each(f),
            Item::Tcy { glyphs, .. } | Item::Sideways(glyphs, _) | Item::VerticalRun(glyphs) => {
                glyphs.iter_mut().for_each(f)
            }
            Item::Warichu { content, .. } => {
                for item in content {
                    item.visit_glyphs(f);
                }
            }
            Item::Math { glyphs, extra, .. } => {
                glyphs.iter_mut().for_each(|(glyph, ..)| f(glyph));
                for item in &mut extra.fallback {
                    item.visit_glyphs(f);
                }
            }
            Item::Indent(_)
            | Item::Space(_)
            | Item::Break(_)
            | Item::CellEnd { .. }
            | Item::AlignChange(..)
            | Item::EndInset(_)
            | Item::Rule { .. }
            | Item::InlineImage { .. } => {}
        }
    }

    /// 本文の位置を直す字形を渡す。注記のうち、行末のハイフンと数式の組みの部品は、組んだ文字列の
    /// 番号で位置が付くので含める。ほかの注記の位置は、置くときに決める。
    fn for_each_positioned_glyph_mut(&mut self, mut f: impl FnMut(&mut Glyph)) {
        let all = matches!(self, Item::Hyphen { .. } | Item::Math { .. });
        self.for_each_glyph_mut(|glyph| {
            if all || !glyph.annotation {
                f(glyph);
            }
        });
    }

    /// 行を分けられない所のうち、いちばん長い幅。式でない項目は送り。
    fn min_width(&self) -> f32 {
        match self {
            Item::Math {
                advance,
                width,
                extra,
                ..
            } if !extra.breaks.is_empty() => {
                // 続きの区切りは、字下げの分も要る。
                let (mut start, mut indent) = (0.0, 0.0);
                let mut longest = 0.0f32;
                for (x, next_indent) in extra
                    .breaks
                    .iter()
                    .map(|b| (b.x, b.indent))
                    .chain([(*width, 0.0)])
                {
                    longest = longest.max(x - start + indent);
                    start = x;
                    indent = next_indent;
                }
                longest.min(*advance)
            }
            _ => self.advance(),
        }
    }

    /// 項目の先頭の字形（字形を持つ項目だけ）。
    fn first_glyph(&self) -> Option<&Glyph> {
        match self {
            Item::Glyph(g) => Some(g),
            Item::Ruby { base, .. } => base.first(),
            Item::Tcy { glyphs, .. } | Item::Sideways(glyphs, _) | Item::VerticalRun(glyphs) => {
                glyphs.first()
            }
            _ => None,
        }
    }
    fn first_glyph_mut(&mut self) -> Option<&mut Glyph> {
        match self {
            Item::Glyph(g) => Some(g),
            Item::Ruby { base, .. } => base.first_mut(),
            Item::Tcy { glyphs, .. } | Item::Sideways(glyphs, _) | Item::VerticalRun(glyphs) => {
                glyphs.first_mut()
            }
            _ => None,
        }
    }
    fn last_glyph_mut(&mut self) -> Option<&mut Glyph> {
        match self {
            Item::Glyph(g) => Some(g),
            Item::Ruby { base, .. } => base.last_mut(),
            Item::Tcy { glyphs, .. } | Item::Sideways(glyphs, _) | Item::VerticalRun(glyphs) => {
                glyphs.last_mut()
            }
            _ => None,
        }
    }
    fn last_glyph(&self) -> Option<&Glyph> {
        match self {
            Item::Glyph(g) => Some(g),
            Item::Ruby { base, .. } => base.last(),
            Item::Tcy { glyphs, .. } | Item::Sideways(glyphs, _) | Item::VerticalRun(glyphs) => {
                glyphs.last()
            }
            _ => None,
        }
    }
    /// 直前の項目との間で行を折り返さないか（`word_joins`）。
    fn joined(&self) -> bool {
        self.first_glyph().is_some_and(|g| g.joined)
    }

    fn advance(&self) -> f32 {
        match self {
            Item::Glyph(g) => g.advance,
            Item::Ruby { base, rt, hang, .. } => {
                let span: f32 = base.iter().map(|g| g.advance).sum();
                let rt_total: f32 = rt.iter().map(|g| g.advance).sum();
                let (before, after) = ruby_padding(span, rt_total, *hang);
                before + span + after
            }
            Item::Tcy { cell, .. } => *cell,
            Item::Sideways(glyphs, _) => glyphs.iter().map(|g| g.advance).sum(),
            Item::VerticalRun(glyphs) => glyphs.iter().map(|g| g.font_size).fold(0.0, f32::max),
            Item::Warichu { content, split, .. } => warichu::advance(content, *split),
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
            Item::Break(_)
            | Item::CellEnd { .. }
            | Item::AlignChange(..)
            | Item::EndInset(_)
            | Item::Rule { .. } => 0.0,
        }
    }
    fn first_char(&self) -> Option<char> {
        match self {
            Item::Glyph(g) => Some(g.ch),
            Item::Ruby { base, .. } => base.first().map(|g| g.ch),
            Item::Tcy { glyphs, .. } => glyphs.first().map(|g| g.ch),
            Item::Sideways(glyphs, _) => glyphs.first().map(|g| g.ch),
            Item::VerticalRun(glyphs) => glyphs.first().map(|g| g.ch),
            Item::Warichu { content, .. } => content.iter().find_map(Item::first_char),
            Item::Math { glyphs, .. } => glyphs.first().map(|(g, _, _)| g.ch),
            _ => None,
        }
    }
    /// 字の項目が、前の項目の末尾の字（語や縦中横、ルビの親文字の最後）に重ねる記号か、前の字から
    /// 離さない見えない字か（`Glyph::attaches_to`）。
    fn attaches_to(&self, previous: &Item) -> bool {
        let g = match self {
            Item::Glyph(g) => g,
            // 要素の境で分かれた語の断片は、頭の字で見る。見えない字で始まる語は、その次の字で
            // 見る。見えない字で見ると、語がまるごと前の行へ付いていく。
            Item::Sideways(word, _) => match word.iter().find(|g| !g.is_unseen()) {
                Some(g) => g,
                None => return false,
            },
            _ => return false,
        };
        previous
            .last_glyph()
            .is_some_and(|last| g.attaches_to(last))
    }

    /// 場所を取らない見えない字だけの項目か。隣の字を調べる所では飛ばす。
    fn is_unseen(&self) -> bool {
        matches!(self, Item::Glyph(g) if g.is_unseen())
    }

    /// 行頭禁則の表で調べる、項目の先頭の字。語（`Sideways`）の両端の引用符や空白は、語の字に
    /// 付いているので調べない（ドイツ語の `„Hallo“` は、閉じに `“` を使う）。表が働くのは、
    /// 和文の字の間の、1 字だけの引用符である。
    #[inline]
    fn kinsoku_head_char(&self) -> Option<char> {
        if matches!(self, Item::Math { extra, .. } if extra.continues) || self.ignores_kinsoku() {
            return None;
        }
        self.first_visible_char()
            .filter(|&c| !(matches!(self, Item::Sideways(..)) && is_word_joiner(c)))
    }
    /// 行末禁則の表で調べる、項目の末尾の字（`kinsoku_head_char` と同じ扱い）。
    #[inline]
    fn kinsoku_tail_char(&self) -> Option<char> {
        if self.ignores_kinsoku() {
            return None;
        }
        self.last_visible_char()
            .filter(|&c| !(matches!(self, Item::Sideways(..)) && is_word_joiner(c)))
    }
    /// `line-break: anywhere` の字は、行頭・行末の禁則を掛けない。
    fn ignores_kinsoku(&self) -> bool {
        self.first_glyph()
            .is_some_and(|g| g.wrap == WordWrap::LineAnywhere)
    }
    /// `first_char` と同じで、語の頭の見えない字は飛ばす。
    fn first_visible_char(&self) -> Option<char> {
        match self {
            Item::Sideways(glyphs, _) => glyphs.iter().find(|g| !g.is_unseen()).map(|g| g.ch),
            _ => self.first_char(),
        }
    }
    /// `last_char` と同じで、語の末尾の見えない字は飛ばす。
    fn last_visible_char(&self) -> Option<char> {
        match self {
            Item::Sideways(glyphs, _) => glyphs.iter().rev().find(|g| !g.is_unseen()).map(|g| g.ch),
            _ => self.last_char(),
        }
    }
    fn last_char(&self) -> Option<char> {
        match self {
            Item::Glyph(g) => Some(g.ch),
            Item::Ruby { base, .. } => base.last().map(|g| g.ch),
            Item::Tcy { glyphs, .. } => glyphs.last().map(|g| g.ch),
            Item::Sideways(glyphs, _) => glyphs.last().map(|g| g.ch),
            Item::VerticalRun(glyphs) => glyphs.last().map(|g| g.ch),
            Item::Warichu { content, .. } => content.iter().rev().find_map(Item::last_char),
            Item::Math { glyphs, .. } => glyphs.last().map(|(g, _, _)| g.ch),
            _ => None,
        }
    }
}

/// 並びの末尾の字を、行末禁則の表で調べるために返す。見えない字の項目は飛ばす。
fn tail_char(items: &[Item]) -> Option<char> {
    items
        .iter()
        .rev()
        .find(|item| !item.is_unseen())
        .and_then(Item::kinsoku_tail_char)
}

/// 欧文の語 1 つを分ける所を引くための材料と、行末に描くハイフン。辞書は、分ける所が
/// 要るまで引かない。
#[cfg_attr(test, derive(Debug))]
struct WordSplit {
    hyphen: Arc<Glyph>,
    /// 並びの組む字と、語が占める範囲。
    chars: Arc<[char]>,
    range: Range<usize>,
    /// 語の頭の字形から、`range` の頭までの字の数（引用符などが前に付く語では 0 より大きい）。
    /// 字形の位置は整形の後で本文の位置に直るので、切れ目は頭の字形からの数で当てる。
    lead: u32,
    lang: hyphenate::WordLang,
    limits: (usize, usize, usize),
    points: std::sync::OnceLock<Vec<usize>>,
    cache: Arc<word_runs::PointCache>,
}

impl WordSplit {
    /// この番号の字形の前で分ける。小さい順で、1 以上、語の字形の数より小さい。合字は 1 つの
    /// 字形なので、合字の中に落ちた切れ目は使わない。
    fn points(&self, word: &[Glyph]) -> &[usize] {
        self.points.get_or_init(|| {
            let Some(chars) = self.chars.get(self.range.clone()) else {
                return Vec::new();
            };
            let Some(first) = word.first().map(|g| g.char_offset) else {
                return Vec::new();
            };
            let mut next = 1;
            self.cache
                .get(chars, self.lang, self.limits)
                .iter()
                .copied()
                .filter_map(|p| {
                    let offset = u32::try_from(p).ok()?.checked_add(self.lead)?;
                    // 切れ目は小さい順に来るので、字形は前の続きから探す。
                    let rest = word.get(next..)?;
                    let from_first = |g: &Glyph| g.char_offset.saturating_sub(first);
                    let found = rest.iter().position(|g| from_first(g) >= offset)?;
                    next += found;
                    (from_first(&word[next]) == offset).then_some(next)
                })
                .collect()
        })
    }
}

/// 分ける所を持つ語を、切れ目ごとの断片と [`Item::Hyphen`] の並びにする。持たない項目は `None`。
fn split_at_points(item: &Item) -> Option<Vec<Item>> {
    let Item::Sideways(word, Some(split)) = item else {
        return None;
    };
    let points = split.points(word);
    if points.is_empty() {
        return None;
    }
    let mut pieces = Vec::with_capacity(points.len() * 2 + 1);
    let mut start = 0;
    for &point in points {
        let (Some(head), Some(next)) = (word.get(start..point), word.get(point)) else {
            continue;
        };
        // 字のまとまりの途中では分けない。
        if next.flags.held() {
            continue;
        }
        pieces.push(Item::Sideways(head.to_vec(), None));
        let mut glyph = Glyph::clone(&split.hyphen);
        glyph.char_offset = next.char_offset;
        pieces.push(Item::Hyphen {
            glyph,
            active: false,
        });
        start = point;
    }
    pieces.push(Item::Sideways(word.get(start..)?.to_vec(), None));
    Some(pieces)
}

/// 行を分けるときの割り方。辞書の切れ目が無い語（URL など）は、`/` の後で割る。幅の見積もりは
/// 語のままなので、行を分ける所だけがこれを使う。
fn split_for_break(item: &Item) -> Option<Vec<Item>> {
    split_at_points(item).or_else(|| match item {
        Item::Sideways(word, _) => split_after_slashes(word),
        _ => None,
    })
}

/// 語の `/` の後で割れる所か。字の前だけで割る。数字の前（日付や分数）と `/` の前では割らず、
/// 閉じ括弧や句読点の前で割ると行頭に置けないので、記号の前でも割らない。
fn breaks_after_slash(a: char, b: char) -> bool {
    a == '/' && b.is_alphabetic()
}

/// 語を `/` の後で割る位置。
fn slash_points(word: &[Glyph]) -> Vec<usize> {
    (1..word.len())
        .filter(|&i| breaks_after_slash(word[i - 1].ch, word[i].ch))
        .collect()
}

/// 語を `/` の後で断片に割る。割る所が無ければ `None`。
fn split_after_slashes(word: &[Glyph]) -> Option<Vec<Item>> {
    if slash_points(word).is_empty() {
        return None;
    }
    let pieces = word
        .chunk_by(|a, b| !breaks_after_slash(a.ch, b.ch))
        .map(|piece| Item::Sideways(piece.to_vec(), None))
        .collect();
    Some(pieces)
}

/// `line[k]` が、まだ引いていない縦組みの語の頭なら、分ける位置の印を入れた並びに替える。
fn expand_word_at(line: &mut Vec<Item>, k: usize) {
    let Some(word) = line.get(k).and_then(word_runs::lazy_word) else {
        return;
    };
    if k > 0 && word_runs::is_continuation(line, k) {
        return;
    }
    let end = k + word_runs::word_len(line, k);
    let mut expanded = line[k..end].to_vec();
    word.expand(&mut expanded);
    line.splice(k..end, expanded);
}

/// 行末の語を断片に割る。行を分ける所がさかのぼって見るのは、行末の空きと分ける位置の印を越えて、
/// 直前と切れない項目や、行末・行頭に置けない約物が続く間なので、そこだけ割る。
fn split_tail_words(line: &mut Vec<Item>) {
    let mut k = line.len();
    while k > 0 {
        k -= 1;
        expand_word_at(line, k);
        if let Some(pieces) = line.get(k).and_then(split_for_break) {
            line.splice(k..=k, pieces);
        }
        let Some(item) = line.get(k) else {
            break;
        };
        let marker = matches!(item, Item::Hyphen { .. });
        // 空白の所では切らないので、その前も見る。
        if !(marker
            || matches!(item, Item::Space(_))
            || matches!(item, Item::Glyph(g) if g.ch == ' ')
            || item.is_unseen()
            || item.joined()
            || item.kinsoku_tail_char().is_some_and(end_prohibited)
            || item.kinsoku_head_char().is_some_and(head_prohibited))
        {
            break;
        }
    }
}

/// 行の語をすべて断片に割る。かかる時間は、項目の数に比例する。
fn split_all_words(line: &mut Vec<Item>) {
    split_each_word(line, split_for_break);
}

fn split_each_word(line: &mut Vec<Item>, split: fn(&Item) -> Option<Vec<Item>>) {
    let whole = |i: &Item| {
        word_runs::lazy_word(i).is_some()
            || matches!(i, Item::Sideways(word, split) if split.is_some() || word.iter().any(|g| g.ch == '/'))
    };
    if !line.iter().any(whole) {
        return;
    }
    let old = std::mem::take(line);
    line.reserve(old.len());
    let mut k = 0;
    while let Some(item) = old.get(k) {
        if let Some(word) = word_runs::lazy_word(item) {
            let end = k + word_runs::word_len(&old, k);
            let mut expanded = old[k..end].to_vec();
            word.expand(&mut expanded);
            line.extend(expanded);
            k = end;
            continue;
        }
        match split(item) {
            Some(pieces) => line.extend(pieces),
            None => line.push(item.clone()),
        }
        k += 1;
    }
}

/// A block's membership in a flex/grid container: the
/// container's computed style plus this item's own style.
/// Consecutive segments with the same `key` form one container;
/// `new_item` is false for continuation blocks of a nested item.
#[derive(Clone)]
#[cfg_attr(test, derive(Debug))]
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

/// 文字の区間に付ける印。float と位置指定は CSS では両立しないので、どちらか 1 つを持つ。
#[cfg_attr(test, derive(Debug))]
enum SegmentMark {
    TextFloat(TextFloatTag),
    OutOfFlow(OutOfFlow),
    TableRow(Arc<RowSpec>),
}

impl SegmentMark {
    /// 表の行の指定。
    fn row_spec(mark: &Option<Box<SegmentMark>>) -> Arc<RowSpec> {
        match mark.as_deref() {
            Some(SegmentMark::TableRow(spec)) => Arc::clone(spec),
            Some(SegmentMark::OutOfFlow(OutOfFlow {
                row: Some(spec), ..
            })) => Arc::clone(spec),
            _ => Arc::new(RowSpec::plain()),
        }
    }

    fn text_float(mark: &Option<Box<SegmentMark>>) -> Option<&TextFloatTag> {
        match mark.as_deref() {
            Some(SegmentMark::TextFloat(tag)) => Some(tag),
            _ => None,
        }
    }
}

/// `position: absolute`・`fixed` の要素の中の区間に付ける印。同じ要素の区間は、流れから外して
/// 1 つの箱にまとめて置く。
#[cfg_attr(test, derive(Debug))]
struct OutOfFlow {
    /// その位置指定を持つ、いちばん外の要素。
    elem: ElemId,
    style: std::sync::Arc<ComputedStyle>,
    /// 区間の箱の飾り（`box_style`）が、その要素の中の要素のものか。
    inner_box: bool,
    /// 画像そのものが位置指定を持つ。画像の飾りは画像の表示項目が持つので、箱は描かない。
    image: bool,
    /// 表の行なら、その指定。
    row: Option<Arc<RowSpec>>,
    /// 紙の版面で、基準の箱を作る祖先（位置指定か `transform` を持つ物）。外から順。
    ancestors: Ancestors,
    flow: BoxFlow,
    /// 紙の版面の重なりの順の鍵。[`stack_of`] を参照。
    stack: std::sync::Arc<[StackLevel]>,
}

/// 重なりの文脈か位置指定の箱 1 段の順位。`z-index` と、文書の中の順。
type StackLevel = (i32, usize);

/// 紙の流れの中の相対配置や `transform` を持つ要素の、始まりの位置（行を積む向きの紙の座標）。
/// 要素の番号で引く。
type FlowStarts = std::collections::HashMap<usize, f32>;

/// 紙の版面の位置指定の箱が、区間ごとに写さずに分け合う祖先の並び。
type Ancestors = std::sync::Arc<[(ElemId, std::sync::Arc<ComputedStyle>)]>;

/// `chain[..=k]` の箱の重なりの順の鍵。外から順に、重なりの文脈を作る要素（`z-index` が `auto` で
/// ない位置指定、`fixed`・`sticky`、`transform`、1 未満の `opacity`、`filter`、`clip-path`、`mask`、
/// `mix-blend-mode`、`isolation: isolate`）と、その箱自身（位置指定のとき）を並べる。
fn stack_of(
    chain: &[(u32, std::sync::Arc<ComputedStyle>)],
    rows: &[ElemId],
    refs: &[&ElemRef],
    k: usize,
) -> std::sync::Arc<[StackLevel]> {
    chain
        .iter()
        .zip(rows)
        .zip(refs)
        .enumerate()
        .take(k + 1)
        .filter_map(|(i, (((_, st), row), elem))| {
            if matches!(&*elem.tag, "html" | "body") {
                return None;
            }
            let positioned = st.position != Position::Static;
            let context = (positioned && !st.z_index_auto)
                || matches!(st.position, Position::Fixed | Position::Sticky)
                || !st.transform.is_empty()
                || st.opacity < 1.0
                || !st.filter.is_empty()
                || st.clip_path.is_some()
                || st.mask_image.is_some()
                || st.mask_gradient.is_some()
                || st.mix_blend_mode.is_some()
                || st.isolation;
            (context || (i == k && positioned))
                .then(|| (if positioned { st.z_index } else { 0 }, row.index()))
        })
        .collect()
}

/// 置いた箱 1 つの表示項目とリンクの範囲と、重なりの順の鍵。
struct PlacedBox {
    items: std::ops::Range<usize>,
    links: std::ops::Range<usize>,
    /// `items` の先頭のうち、箱の背景と枠の数。
    decor: usize,
    stack: std::sync::Arc<[StackLevel]>,
}

/// 重なりの文脈の中の箱があるページは、箱のまとまりを CSS の順に並べ直し、文脈の中身を
/// その文脈の順位にそろえる。中の順は並びで表す。箱の背景と中身は分けて並べ、負の `z-index` の
/// 箱が、その文脈の根の背景の上、中身の下に入るようにする。
fn stack_boxes(page: &mut Page, boxes: &[PlacedBox]) {
    // 重なりの文脈が無く、位置指定の箱が鍵の順にもう並んでいれば、そのままでよい。
    let keys = || boxes.iter().map(|b| &b.stack).filter(|k| !k.is_empty());
    if boxes.iter().all(|b| b.stack.len() <= 1) && keys().zip(keys().skip(1)).all(|(a, b)| a <= b) {
        return;
    }
    for placed in boxes.iter().filter(|b| b.stack.len() > 1) {
        let layer = placed.stack[0].0;
        for item in &mut page.items[placed.items.clone()] {
            *item.z_index_mut() = mark_positioned(0, layer);
        }
        for link in &mut page.links[placed.links.clone()] {
            link.z_index = mark_positioned(0, layer);
        }
    }
    let mut parts = Vec::with_capacity(boxes.len() * 2);
    for placed in boxes {
        let split = placed.items.start + placed.decor.min(placed.items.len());
        if split > placed.items.start {
            parts.push(PlacedBox {
                items: placed.items.start..split,
                links: placed.links.start..placed.links.start,
                decor: 0,
                stack: placed.stack.clone(),
            });
        }
        // 中身の順位は、負の `z-index` の子より後で、0 以上の子より前。
        let mut stack = placed.stack.to_vec();
        stack.push((0, 0));
        parts.push(PlacedBox {
            items: split..placed.items.end,
            links: placed.links.clone(),
            decor: 0,
            stack: stack.into(),
        });
    }
    let boxes = &parts[..];
    let mut order: Vec<&PlacedBox> = boxes.iter().collect();
    order.sort_by(|a, b| a.stack.cmp(&b.stack));
    let mut old: Vec<Option<DisplayItem>> = std::mem::take(&mut page.items)
        .into_iter()
        .map(Some)
        .collect();
    // 古い番号の項目が移った先の番号。
    let mut moved = vec![0; old.len()];
    let mut take = |old: &mut [Option<DisplayItem>], i: usize, items: &mut Vec<DisplayItem>| {
        if let Some(item) = old[i].take() {
            moved[i] = item_number(items.len());
            items.push(item);
        }
    };
    let mut at = 0;
    for (slot, placed) in boxes.iter().zip(order) {
        for i in at..slot.items.start {
            take(&mut old, i, &mut page.items);
        }
        for i in placed.items.clone() {
            take(&mut old, i, &mut page.items);
        }
        // 次の箱までの項目は、元の位置の後ろから続ける。
        at = slot.items.end;
    }
    for i in at..old.len() {
        take(&mut old, i, &mut page.items);
    }
    for link in &mut page.links {
        if !link.glyphs.is_empty() {
            let last = link.glyphs.end as usize - 1;
            if let (Some(&start), Some(&end)) =
                (moved.get(link.glyphs.start as usize), moved.get(last))
            {
                link.glyphs = start..end + 1;
            }
        }
    }
}

/// 箱が流れに対してどうあるか。
#[derive(Clone, Copy, PartialEq)]
#[cfg_attr(test, derive(Debug))]
enum BoxFlow {
    /// 位置指定の箱。紙か祖先の箱を基準に置く。
    Out,
    /// 紙の版面で、流れの今の位置に敷く中身のある要素の飾り。流れは進めない。
    Over,
    /// 紙の版面の流れの中の、中身の無い箱。箱の高さと、この値（上下の余白）だけ流れを進める。
    Advance(f32),
}

/// 表の行の中の塊の、根からの経路の上の位置。
#[derive(Clone, Copy)]
#[cfg_attr(test, derive(Debug))]
struct CellPlace {
    /// 行（`tr`）の要素。
    row: ElemId,
    /// 根から行の要素までの深さ。
    row_depth: usize,
    /// 根からセル（`td`・`th`）までの深さ。行の要素自身の塊では経路の長さ。
    cell_depth: usize,
}

/// 経路が表の行の中なら、その位置。内側の表の中身は、内側の行に入る。
fn cell_place(rows: &[ElemId], path: &[&ElemRef]) -> Option<CellPlace> {
    let at = path
        .iter()
        .rposition(|e| matches!(e.tag.as_ref(), "tr" | "table"))
        .filter(|&at| path[at].tag == "tr")?;
    let cell = path[at..]
        .iter()
        .position(|e| matches!(e.tag.as_ref(), "td" | "th"));
    Some(CellPlace {
        row: *rows.get(at)?,
        row_depth: at + 1,
        cell_depth: cell.map_or(path.len(), |cell| at + cell + 1),
    })
}

/// セルより内側の塊の、行の始まりの側の余白と `padding` の和。
fn cell_lead(
    chain: &[(u32, std::sync::Arc<ComputedStyle>)],
    vertical: bool,
    length: f32,
    paper: bool,
) -> f32 {
    // 右から左の横組みの欄は、行の始まりが右。箱の木が入ったら外す。
    let rtl = !vertical && chain.last().is_some_and(|(_, st)| st.direction_rtl);
    let side = match (vertical, rtl) {
        (true, _) => 0,
        (false, true) => 1,
        (false, false) => 3,
    };
    let padding: f32 = chain
        .iter()
        .filter(|(_, st)| st.float == Float::None)
        .map(|(_, st)| st.padding_sides[side])
        .sum();
    let margins = line_margins(chain, vertical, length, None, paper, None, false, false);
    let margin = if rtl { margins.1 } else { margins.0 };
    (margin + padding).clamp(0.0, length * 0.75)
}

/// セルの中の段落などで分かれた、同じ行の区間を 1 つにまとめる。`from` より後ろは、行 `row` の
/// 塊が作った区間で、`open` は直前の行の要素と、その区間の番号。区間の列を 1 回だけ走査する。
fn join_row(
    segments: &mut Vec<Segment>,
    from: usize,
    open: &mut Option<(ElemId, usize)>,
    row: ElemId,
) {
    let tail = segments.split_off(from);
    for segment in tail {
        let is_row = matches!(
            segment,
            Segment::Text {
                table_row: true,
                ..
            }
        );
        let joins =
            is_row && open.is_some_and(|(key, into)| key == row && into + 1 == segments.len());
        match (segment, segments.last_mut()) {
            (
                Segment::Text {
                    items: more,
                    notes: more_notes,
                    inline_heights: more_heights,
                    tall_images: more_tall,
                    ..
                },
                Some(Segment::Text {
                    items,
                    notes,
                    inline_heights,
                    tall_images,
                    ..
                }),
            ) if joins => {
                join_cell_items(items, more);
                *notes = notes.max(more_notes);
                *inline_heights |= more_heights;
                *tall_images |= more_tall;
            }
            (segment, _) => {
                if is_row {
                    *open = Some((row, segments.len()));
                }
                segments.push(segment);
            }
        }
    }
}

/// 行の項目の後ろに、次の塊の項目を足す。塊の終わりの改行は、欄の中では次の行に移る印になるが、
/// セルの区切りの前後では要らない。改行の無いまま閉じた区間（`hr` の前など）には改行を足す。
fn join_cell_items(items: &mut Vec<Item>, mut more: Vec<Item>) {
    let is_end = |item: &Item| matches!(item, Item::CellEnd { .. });
    let closing = |item: Option<&Item>| matches!(item, Some(Item::Break(NO_BREAK_OFFSET)));
    // セルの区切りだけの塊の字下げは、前の欄に行を足さない。
    if let Some(end) = more.iter().position(is_end) {
        if more[..end].iter().all(|item| {
            matches!(
                item,
                Item::Indent(_) | Item::AlignChange(..) | Item::EndInset(_)
            )
        }) {
            more.drain(..end);
        }
    }
    let mark = |item: &&Item| {
        matches!(
            item,
            Item::Indent(_) | Item::AlignChange(..) | Item::EndInset(_)
        )
    };
    let next_ends = more.iter().find(|i| !mark(i)).is_some_and(is_end);
    let closed = closing(items.last());
    let mut before = items
        .iter()
        .rev()
        .skip(usize::from(closed))
        .filter(|i| !mark(i));
    let last = before.next();
    if closed && (next_ends || last.is_some_and(is_end)) {
        items.pop();
    } else if !next_ends
        && !more.is_empty()
        && !matches!(items.last(), Some(Item::Break(_)))
        && last.is_some_and(|last| !matches!(last, Item::Break(_) | Item::CellEnd { .. }))
    {
        items.push(Item::Break(NO_BREAK_OFFSET));
    }
    items.append(&mut more);
}

#[cfg_attr(test, derive(Debug))]
enum Segment {
    Text {
        items: Vec<Item>,
        align: TextAlign,
        chapter: usize,
        /// Block background / border (nearest ancestor that sets
        /// them), drawn behind the block's lines, per page when
        /// the block crosses a page break.
        background: Option<[u8; 4]>,
        /// True for `<tr>` rows; consecutive rows form a table.
        /// 表の行。行の指定は `mark` に持つ。
        table_row: bool,
        /// この行から新しい表を始める（前の行と違う `table` の行）。
        table_start: bool,
        /// `clear`: start below matching floats.
        clear: Clear,
        /// Multi-column spec from the nearest ancestor that sets it.
        /// Horizontal: side-by-side columns; vertical: stacked tiers
        /// (上段・下段).
        columns: Option<Box<MultiColumn>>,
        /// Inline-start indent applied to every line
        /// (`margin-inline-start`); with `text-indent` this
        /// makes a hanging indent （折り返し字下げ）.
        hanging: f32,
        /// Space left at the end of every line (end-side `margin`).
        trailing: f32,
        /// Block-direction margins (cross-axis space before /
        /// after the block), already picked for the writing
        /// mode. Zero for table rows and merged continuations.
        block_before: f32,
        block_after: f32,
        /// Heading block: line advance snaps to the pitch grid.
        heading: bool,
        /// ルビと傍点が要る行の高さ（[`note_floor`]）。
        notes: f32,
        /// ブロックの `line-height`。指定が無いか、読まないときは `None`。
        height: Option<BlockHeight>,
        /// 行内の要素の `line-height` を持つ字がある。
        inline_heights: bool,
        /// 行の送りより背の高い文中の画像がある。項目を作るときに立てる。
        tall_images: bool,
        /// `border-radius` for the block background box.
        radius: f32,
        /// `break-inside: avoid`.
        break_inside_avoid: bool,
        /// `break-after: avoid`: keep this block with the start of the next one.
        break_after_avoid: bool,
        /// `orphans` / `widows` for this block（CSS で 1〜100 に抑えてある）。
        orphans: u8,
        widows: u8,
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
        /// 行分けの指定。箱の飾りが無い段落にも付く。
        break_style: BreakStyle,
        /// `::first-line` style, when a rule sets it.
        first_line: Option<Box<ComputedStyle>>,
        /// 文字のブロックの float（ラベルの箱）か、その後ろに並べる箱の区間であることの印。
        /// 流れから外す要素の中の区間の印も、ここに持つ（区間の型を大きくしないため）。
        mark: Option<Box<SegmentMark>>,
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
        /// Target of the link around the image, if any.
        link: Option<Arc<str>>,
        object_fit: Option<ObjectFit>,
        object_position: BoxPosition,
        container: Option<Box<ContainerTag>>,
        /// Element style: radius/shadow/transform/filter/
        /// position/aspect-ratio for the placed image.
        style: Option<Box<ComputedStyle>>,
        out_of_flow: Option<Box<OutOfFlow>>,
    },
    /// 改ページ。求めるページの左右と、ここから変わるページの名前（番号）。
    PageBreak(Option<PageParity>, Option<u16>),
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
/// prolonged-sound and iteration marks, hyphens, 連続する感嘆符・疑問符
/// （`‼ ⁇ ⁈ ⁉`）, middle dot, percent and degree signs, halfwidth
/// forms included.
fn head_prohibited(c: char) -> bool {
    matches!(
        c,
        // 句読点・中点・疑問符/感嘆符
        '、' | '。' | '，' | '．' | '・' | '：' | '；' | '！' | '？'
        | '\u{203c}' | '\u{2047}' | '\u{2048}' | '\u{2049}'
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
        | '〃' | 'ゟ' | '‥' | '…' | '―'
        // ハイフン類（ハイフン・エヌダッシュ・二重ハイフン）
        | '\u{2010}' | '\u{2013}' | '\u{30a0}'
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
            | '\u{203c}'
            | '\u{2047}'
            | '\u{2048}'
            | '\u{2049}'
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

/// `hanging-punctuation: first` が行の外へ出す字: 一般カテゴリが始め括弧（Ps）と引用符（Pi・Pf）の字と、
/// `'`・`"`。全角の空白は、行頭の字下げに使う本があるので出さない。
fn hangs_at_start(c: char) -> bool {
    use unicode_properties::{GeneralCategory, UnicodeGeneralCategory as _};
    matches!(c, '\'' | '"')
        || matches!(
            c.general_category(),
            GeneralCategory::OpenPunctuation
                | GeneralCategory::InitialPunctuation
                | GeneralCategory::FinalPunctuation
        )
}

fn hanging_punctuation(c: char) -> bool {
    matches!(c, '、' | '。' | '，' | '．' | ',' | '.')
}

/// 追い出しで行の終わりから戻る数の下限。短い行では、行の半分を超えて戻ってよい。
const PUSH_OUT_MIN_REACH: usize = 8;

/// ぶら下げる字の後ろに続く、行頭に置けない字の並びを調べる数。
const HANGING_RUN_LOOKAHEAD: usize = 16;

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

/// 縦組みの `mixed` で横倒しにする字。UAX #50 の `R`（ラテン・ギリシャ・キリル・ヘブライ・アラビアの字、
/// 矢印など）で、`U`・`Tu`・`Tr`（和文、縦書き用の字形を持つ括弧・句読点など）は立てる。
/// 一般句読点（ダッシュ・引用符・リーダー・省略符号。U+2010〜2027）は R だが、ここでは立てる側にして、
/// 字形を引く所で決める（`Glyph::turned`。ダッシュは横に組んだ字形を回し、リーダーと引用符は字体が
/// 縦書き用の字形（`vert`）を持てば立てる）。ただし、片引用符（`‘’`）は縦組みの字形が無いので
/// 横倒しにする。二重引用符（`“”`）は立てるが、字体が縦用の字形も `〝〟` の縦用の字形も持たなければ、
/// 字形を引く所で `Glyph::turned` を立てて横倒しにする。ASCII の記号は今までどおり横倒し。
fn rotate_in_vertical(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_graphic();
    }
    if matches!(c, '\u{2018}' | '\u{2019}') {
        return true;
    }
    !matches!(u32::from(c), 0x2010..=0x2027) && vertical_orientation::is_rotated(c)
}

/// How a text run is shaped and painted. 字形を決める指定（`shape`）と、字形ごとに後から付ける指定
/// （`paint`）に分ける。`shape` は `Arc` で持ち、指定を写しても中身は写さない。
#[derive(Clone, PartialEq)]
struct RunStyle {
    shape: std::sync::Arc<ShapeStyle>,
    paint: PaintStyle,
}

/// 整形と行の分けに効く指定。違えば別の区間になる。字の大きさと縦横の向きは呼ぶ側が渡す。
#[derive(Clone, PartialEq)]
struct ShapeStyle {
    /// `visibility: hidden` の字。字形に印を付け、点や範囲で指せないようにする。
    hidden: bool,
    family: FamilyChoice,
    /// What the first generic family of the CSS list says about the Mincho stage:
    /// `serif` asks for it, any other generic declines it. `None` when the list has
    /// no generic family. It applies when the head of the run is a family or font of
    /// the style sheet; a run whose head is the body family follows the body setting.
    mincho: Option<bool>,
    /// `unicode-range` of the primary face; text outside it
    /// shapes with `fallback_family` (next font-family list
    /// entry, or the reader font).
    unicode_ranges: Vec<(u32, u32)>,
    fallback_family: FamilyChoice,
    /// The `font-family` entries after the first, in order. When the first
    /// family is not installed, the first of these that is installed (or a
    /// generic family) is used (see `Shaper::usable_family`).
    family_rest: Vec<FamilyChoice>,
    /// `override_css_font_family` で本の並びを設定の字体に置き換えたときの、本が名指しした本の字体の面
    /// （並びの順、`unicode-range` つき）。設定の字体が持たない字だけに使う。
    book_faces: Vec<(FamilyChoice, Vec<(u32, u32)>)>,
    /// この区間の字体は `Shaper` が字ごとに選び終えた（選び直さない）。
    face_chosen: bool,
    weight: u16,
    italic: bool,
    /// `font-size-adjust`。
    size_adjust: SizeAdjust,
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
    /// CSS とアプリの設定を合わせた、この並びで実際に使う値。
    hyphens: Hyphens,
    letter_spacing: f32,
    baseline_shift: f32,
    /// 字の要素の `line-height` の px（掛け直す前）。指定が無いか、読まないときは 0。
    line_height: f32,
    break_all: bool,
    keep_all: bool,
    /// `line-break: anywhere`。`break_all` と合わせて立て、`keep_all` より優先する。
    line_anywhere: bool,
    overflow_wrap: crate::css::OverflowWrap,
    text_shadow: Vec<Shadow>,
    transform_fns: Vec<TransformFn>,
    transform_origin: (f32, f32, f32, f32),
    clip: Option<ClipPath>,
    filter: Vec<FilterFn>,
    mask: Option<Gradient>,
    word_spacing: f32,
    font_features: Vec<(String, u32)>,
    font_stretch: f32,
    /// Generated content (::before/::after/marker): glyphs are
    /// annotations so they never pollute char ranges/search.
    annotation: bool,
    /// `text-orientation`。縦組みの本文で、ラテン文字・数字・和文をどの向きに置くか。
    /// 向きの決め方は `push_vertical_text` の 1 か所にまとめる。
    text_orientation: TextOrientation,
    /// 要素の言語が決めた漢字の字形の地域。`None` なら本・設定・OS の順で決める。
    han: Option<crate::font_order::HanForm>,
    /// 要素の言語が漢字の地域を決めない言語だと分かったとき、欧文と共用の約物の旗を下ろす。
    han_off: bool,
    /// 要素の言語が決めた、語を分ける辞書の選び方。`None` なら本と設定の言語で決める。
    word_lang: Option<hyphenate::WordLang>,
}

/// 字形の形と位置を変えない指定。整形の後で付ける。
#[derive(Clone, PartialEq)]
struct PaintStyle {
    /// 字の塗りの色。
    color: [u8; 4],
    /// CSS の `color`。下線・傍線・圏点と、線の色の `currentColor` はこれ。
    text_color: [u8; 4],
    /// 塗りの色が `-webkit-text-fill-color` から来た。
    own_fill: bool,
    /// `opacity` と `visibility` が塗りの色の濃さを下げた量。
    faded: u8,
    /// 字の線と、色が `currentColor` かの印。太さは字の大きさで切る前の値。
    stroke: Option<(TextStroke, bool)>,
    link: Option<Arc<str>>,
    link_plain: bool,
    underline: bool,
    overline: bool,
    line_through: bool,
    background: Option<[u8; 4]>,
    decoration_style: Option<DecorationStyle>,
    decoration_color: Option<[u8; 4]>,
    decoration_thickness: Option<f32>,
    underline_place: LinePlace,
    z_index: i32,
}

impl PaintStyle {
    /// 塗りを付ける前の字形の色（`paint` が必ず上書きする）。
    const UNPAINTED: [u8; 4] = [0; 4];
}

/// How many `font-family` entries after the first are kept to look for an
/// installed one.
const MAX_FAMILY_CANDIDATES: usize = 8;

#[derive(Clone, PartialEq)]
enum FamilyChoice {
    /// 名前は `Arc` で持ち、区間ごとの写しを参照の数だけにする。
    Name(std::sync::Arc<str>),
    /// 本文の家族。CSS の指定が無いときと `serif` のとき、指定の家族がどれも無いときに使う。どの家族に
    /// なるかは、設定の `font_family` から `Shaper` が決める。
    Body,
    /// 本の字体の面。`weights` は、その面を選んだ `@font-face` が示す太さの範囲。
    Book {
        name: std::sync::Arc<str>,
        weights: (u16, u16),
    },
    Serif,
    SansSerif,
    Monospace,
    /// `cursive` と `fantasy`。アプリが家族を選んでいなければ、総称の serif の家族。
    Cursive,
    Fantasy,
    /// 総称の `math`。式の字体を選ぶときだけ使い、式の外の字では入っていない家族と同じに扱う。
    Math,
}

/// 設定の `font_family` に書いた並びの 1 つ。
#[derive(Debug, PartialEq, Eq)]
enum SettingFamily<'a> {
    Name(&'a str),
    Serif,
    SansSerif,
    Monospace,
    /// `cursive` と `fantasy`。本の CSS と同じく、アプリが家族を選んでいなければ総称の serif の家族。
    Cursive,
    Fantasy,
}

/// 設定の `font_family` を、CSS の `font-family` と同じ並びとして読む。コンマで分け、引用符で囲んだ
/// ものは家族の名前、囲まない `serif` などの 5 つの語は総称。空の項目は飛ばす。
fn setting_families(list: &str) -> impl Iterator<Item = SettingFamily<'_>> {
    let mut quote = None;
    let mut at_start = true;
    list.split(move |c: char| {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            // 引用符が始まるのは、項目の先頭だけ（名前の中の `'` は文字）。
            None if at_start && (c == '"' || c == '\'') => quote = Some(c),
            None => {}
        }
        let comma = quote.is_none() && c == ',';
        at_start = comma || (at_start && c.is_whitespace());
        comma
    })
    .filter_map(|entry| {
        let entry = entry.trim();
        let quoted = ['"', '\'']
            .into_iter()
            .find_map(|q| entry.strip_prefix(q).and_then(|rest| rest.strip_suffix(q)));
        if let Some(name) = quoted {
            return (!name.is_empty()).then_some(SettingFamily::Name(name));
        }
        if entry.is_empty() {
            return None;
        }
        let generics = [
            ("serif", SettingFamily::Serif),
            ("sans-serif", SettingFamily::SansSerif),
            ("monospace", SettingFamily::Monospace),
            ("cursive", SettingFamily::Cursive),
            ("fantasy", SettingFamily::Fantasy),
        ];
        // ほかの総称は、本の CSS と同じく寄せる。行き先の無い語は飛ばす。
        let entry = crate::css::generic_alias(entry).unwrap_or(Some(entry))?;
        Some(
            generics
                .into_iter()
                .find(|(word, _)| entry.eq_ignore_ascii_case(word))
                .map_or(SettingFamily::Name(entry), |(_, generic)| generic),
        )
    })
}

/// 設定の `font_family` の名前と総称の語を、SVG の字体の一覧に写す家族として返す（小文字）。
/// SVG の字は本文の家族に差し替えず、並びに書いた家族の面を写すだけ。
///
/// 設定の `serif` は、どの OS でも `serif` に渡した家族にする。欧文でない本では本文が選ぶ明朝（無ければ
/// 何も足さない）で、総称の serif を写すと、家族を書いていない SVG の欧文がそちら（欧文だけの家族）に
/// 移る。欧文の本では総称の serif の語（`Shaper::svg_serif`）。SVG の中に `serif` と書いた字は、どの本でも
/// 総称の serif の家族になる。
fn svg_setting_families<'a>(
    list: &'a str,
    serif: Option<&'a str>,
    fantasy_chosen: bool,
) -> impl Iterator<Item = String> + 'a {
    setting_families(list).filter_map(move |family| {
        let name = match family {
            SettingFamily::Name(name) => name,
            SettingFamily::Serif => serif?,
            SettingFamily::SansSerif => "sans-serif",
            SettingFamily::Monospace => "monospace",
            SettingFamily::Cursive => "cursive",
            // アプリが `fantasy` の家族を選んでいなければ、前と同じく `cursive` の家族を写す。
            SettingFamily::Fantasy if fantasy_chosen => "fantasy",
            SettingFamily::Fantasy => "cursive",
        };
        Some(name.to_ascii_lowercase())
    })
}

/// 本の並びの 1 つの名前を、字体を引く名前にする。引用符の無い総称の別の語（[`generic_alias`]）は、
/// 本に同じ名前の字体があれば名前のまま引き、無ければ（読めなかった字体を含む）総称に寄せる。
/// 行き先の無い語は `None`。引用符で囲んだ名前は、そのまま名前。
///
/// [`generic_alias`]: crate::css::generic_alias
fn book_family_name<'a>(entry: &'a str, font_aliases: &FontTable) -> Option<&'a str> {
    if let Some(quoted) = entry.strip_prefix('"').and_then(|e| e.strip_suffix('"')) {
        return Some(quoted);
    }
    match crate::css::generic_alias(entry) {
        Some(generic)
            if font_aliases
                .family(&entry.to_ascii_lowercase())
                .next()
                .is_none() =>
        {
            generic.or_else(|| entry.eq_ignore_ascii_case("math").then_some(MATH_GENERIC))
        }
        _ => Some(entry),
    }
}

/// [`book_family_name`] が総称の `math` を表す値。名前は引用符を外してあるので、どの家族の名前とも
/// 重ならない。
const MATH_GENERIC: &str = "\"math";

/// CSS の `hyphens`（`None` は指定なし）とアプリの設定から、実際に使う値を決める。
fn effective_hyphens(css: Option<Hyphens>, setting: Hyphenation) -> Hyphens {
    match (css, setting) {
        (Some(Hyphens::None), _) => Hyphens::None,
        (Some(Hyphens::Manual), _) | (Some(Hyphens::Auto) | None, Hyphenation::Off) => {
            Hyphens::Manual
        }
        (Some(Hyphens::Auto), _) | (None, Hyphenation::Auto) => Hyphens::Auto,
        (None, Hyphenation::FollowCss) => Hyphens::Manual,
    }
}

impl RunStyle {
    /// ブロックと同じ `line-height` の字は、値を持たない。行の高さを測る側がブロックの指定を
    /// 使うので、字の装飾を確保せずに済む。
    fn share_line_height(&mut self, own: &ComputedStyle, block: &ComputedStyle) {
        if self.shape.line_height != 0.0 && own.line_height == block.line_height {
            std::sync::Arc::make_mut(&mut self.shape).line_height = 0.0;
        }
    }

    fn from_computed(
        style: &ComputedStyle,
        settings: &LayoutSettings,
        font_aliases: &FontTable,
    ) -> Self {
        // 本の指定を使わない設定でも、利用者のシートの指定は残す。
        let users = style
            .user_font_family
            .as_deref()
            .map(String::as_str)
            .filter(|_| settings.override_css_font_family);
        let families: Vec<&str> = users
            .or(style.font_family.as_deref())
            .map(|list| {
                list.split(',')
                    .map(|f| f.trim())
                    .filter(|f| !f.is_empty())
                    .filter_map(|f| book_family_name(f, font_aliases))
                    .collect()
            })
            .unwrap_or_default();
        let pick = |name: Option<&str>| -> (FamilyChoice, Vec<(u32, u32)>) {
            match name {
                None => (FamilyChoice::Body, Vec::new()),
                Some(MATH_GENERIC) => (FamilyChoice::Math, Vec::new()),
                Some(name) => match name.to_ascii_lowercase().as_str() {
                    "serif" => (FamilyChoice::Body, Vec::new()),
                    "sans-serif" | "sans" => (FamilyChoice::SansSerif, Vec::new()),
                    "monospace" | "mono" => (FamilyChoice::Monospace, Vec::new()),
                    "cursive" => (FamilyChoice::Cursive, Vec::new()),
                    "fantasy" => (FamilyChoice::Fantasy, Vec::new()),
                    // 章が宣言して読めない family は、無い family。利用者が選んだ字体の名前は
                    // 本の宣言に縛られない。
                    _ if users.is_none() && font_aliases.is_absent(name) => {
                        (FamilyChoice::Name("".into()), Vec::new())
                    }
                    _ => match resolve_font_alias_entry(
                        font_aliases,
                        name,
                        style.font_weight,
                        style.italic,
                    ) {
                        Some(alias) => (
                            FamilyChoice::Book {
                                name: alias.actual.as_str().into(),
                                weights: (alias.weight, alias.weight_max),
                            },
                            alias.unicode_ranges.clone(),
                        ),
                        // The internal name of a book font is not a name a style sheet
                        // can use: it counts as a family that is not installed.
                        None if name.starts_with(crate::fonts::BOOK_FAMILY_PREFIX) => {
                            (FamilyChoice::Name("".into()), Vec::new())
                        }
                        None => (FamilyChoice::Name(name.into()), Vec::new()),
                    },
                },
            }
        };
        // 本の並びを使わない設定。等幅を頼む並び（`code`・`pre`）は等幅のままにする。
        let replace = settings.override_css_font_family && users.is_none() && !families.is_empty();
        let replaced = replace.then(|| {
            let books: Vec<(FamilyChoice, Vec<(u32, u32)>)> = families
                .iter()
                .take(MAX_FAMILY_CANDIDATES)
                .map(|name| pick(Some(name)))
                .filter(|(family, _)| matches!(family, FamilyChoice::Book { .. }))
                .collect();
            let monospace = families.iter().any(|name| {
                name.eq_ignore_ascii_case("monospace") || name.eq_ignore_ascii_case("mono")
            });
            let head = if monospace {
                FamilyChoice::Monospace
            } else {
                FamilyChoice::Body
            };
            (head, books)
        });
        let mincho = families
            .iter()
            .find_map(|name| match name.to_ascii_lowercase().as_str() {
                "serif" => Some(true),
                "sans-serif" | "sans" | "monospace" | "mono" | "cursive" | "fantasy" => Some(false),
                _ => None,
            });
        let (mut family, mut unicode_ranges) = pick(families.first().copied());
        let (mut fallback_family, _) = pick(families.get(1).copied());
        let mut family_rest: Vec<FamilyChoice> = families
            .iter()
            .skip(1)
            .take(MAX_FAMILY_CANDIDATES)
            .map(|name| pick(Some(name)).0)
            .collect();
        let mut mincho = mincho;
        let mut book_faces = Vec::new();
        if let Some((head, books)) = replaced {
            family = head;
            fallback_family = FamilyChoice::Body;
            family_rest = Vec::new();
            unicode_ranges = Vec::new();
            mincho = None;
            book_faces = books;
        }
        // Theme colour: overrides CSS when asked, otherwise only
        // replaces the unset default (link colour etc. survive).
        let mut color = match settings.text_color {
            Some(theme) if settings.override_css_color || !style.color_set => theme.to_array(),
            _ => style.color,
        };
        color[3] = (f32::from(color[3]) * style.opacity.clamp(0.0, 1.0)) as u8;
        // `visibility: hidden` は、字の場所を取ったまま何も塗らない。
        let shown = !style.visibility_hidden;
        if !shown {
            color[3] = 0;
        }
        // 本の色を上書きする設定では、塗りは設定の色にして、線は描かない。
        let text_paint = if settings.override_css_color && settings.text_color.is_some() {
            crate::css::TextPaint::default()
        } else {
            style.text_paint()
        };
        let own_color = |mut c: [u8; 4]| {
            c[3] = (f32::from(c[3]) * style.opacity.clamp(0.0, 1.0)) as u8;
            if !shown {
                c[3] = 0;
            }
            c
        };
        let fill = text_paint.fill.map(own_color);
        let stroke = (text_paint.width > 0.0).then(|| {
            let line = text_paint.color.map_or(color, own_color);
            let order = if text_paint.stroke_first {
                StrokeOrder::BelowFill
            } else {
                StrokeOrder::AboveFill
            };
            let stroke = TextStroke::new(text_paint.width, line.into()).with_order(order);
            (stroke, text_paint.color.is_none())
        });
        let stroke = stroke.filter(|(s, _)| shown && s.color.a > 0);
        // font-variation-settings: the registered axes the shaper
        // can express map onto weight/stretch/slant. Custom axes
        // have no shaping path and are dropped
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
            shape: std::sync::Arc::new(ShapeStyle {
                family,
                mincho,
                unicode_ranges,
                fallback_family,
                family_rest,
                book_faces,
                face_chosen: false,
                weight,
                italic,
                size_adjust: style.font_size_adjust,
                hidden: !shown,
                emphasis: shown && style.text_emphasis,
                emphasis_mark: style.emphasis_mark.clone(),
                emphasis_color: style.emphasis_color,
                emphasis_under: style.emphasis_under,
                spacing_trim: !matches!(
                    style.text_spacing_trim,
                    TextSpacingTrim::SpaceAll | TextSpacingTrim::SpaceFirst
                ),
                autospace: style.text_autospace != TextAutospace::NoAutospace,
                hyphenate_character: style.hyphenate_character.clone(),
                hyphenate_limit_chars: {
                    let (word, before, after) = style.hyphenate_limit_chars;
                    (word.into(), before.into(), after.into())
                },
                hyphens: effective_hyphens(style.hyphens, settings.hyphenation),
                letter_spacing: style.letter_spacing + settings.letter_spacing,
                baseline_shift: style.baseline_shift,
                line_height: match style.line_height {
                    Some(lh)
                        if settings.line_pitch.is_none()
                            || settings.line_pitch_mode == LinePitchMode::Base =>
                    {
                        lh.used_ratio(style.font_size) * style.font_size
                    }
                    _ => 0.0,
                },
                break_all: style.break_all || style.line_break == LineBreak::Anywhere,
                keep_all: style.keep_all && style.line_break != LineBreak::Anywhere,
                line_anywhere: style.line_break == LineBreak::Anywhere,
                overflow_wrap: style.overflow_wrap,
                // 描き手は影を字の形から作るので、`opacity` は影の色にも掛けておく。
                text_shadow: if shown && style.opacity > 0.0 {
                    let mut shadows = style.text_shadow.clone();
                    let opacity = style.opacity.min(1.0);
                    for shadow in &mut shadows {
                        shadow.color.a = (f32::from(shadow.color.a) * opacity) as u8;
                    }
                    shadows
                } else {
                    Vec::new()
                },
                transform_fns: style.transform.clone(),
                transform_origin: style.transform_origin,
                clip: style.clip_path.clone(),
                filter: style.filter.clone(),
                mask: style.mask_gradient.as_deref().cloned(),
                word_spacing: style.word_spacing,
                font_features: effective_font_features(
                    style,
                    style.letter_spacing + settings.letter_spacing != 0.0,
                ),
                font_stretch,
                annotation: false,
                text_orientation: style.text_orientation.unwrap_or(TextOrientation::Mixed),
                han: style.han,
                han_off: style.flags.han_off(),
                word_lang: style.word_lang,
            }),
            paint: PaintStyle {
                color: fill.unwrap_or(color),
                text_color: color,
                own_fill: fill.is_some(),
                faded: if shown {
                    255 - (style.opacity.clamp(0.0, 1.0) * 255.0) as u8
                } else {
                    255
                },
                stroke,
                link: None,
                link_plain: style.flags.link_plain(),
                underline: shown && style.underline,
                overline: shown && style.overline,
                line_through: shown && style.line_through,
                background: style.background_color.filter(|_| shown).map(|mut c| {
                    c[3] = (f32::from(c[3]) * style.opacity.clamp(0.0, 1.0)) as u8;
                    c
                }),
                decoration_style: style.decoration_style,
                decoration_color: style.decoration_color,
                decoration_thickness: style.decoration_thickness,
                // リンクの下線は本が下線を指定しなくても引くので、下線の有無は見ない。
                underline_place: LinePlace::new(
                    style.text_underline_offset,
                    style.edges.position(),
                ),
                z_index: style.z_index,
            },
        }
    }
}

/// Pick the `@font-face` face for a CSS family at the requested
/// weight/slant: exact slant first, then closest weight (a face
/// whose declared range covers the weight counts as exact).
/// Returns the family name the font file reports.
fn resolve_font_alias_entry<'a>(
    aliases: &'a FontTable,
    family: &str,
    weight: u16,
    italic: bool,
) -> Option<&'a FontAlias> {
    aliases
        .family(&family.to_ascii_lowercase())
        .min_by_key(|a| {
            let slant_penalty = u32::from(a.italic != italic) * 1_000_000;
            slant_penalty + crate::font_order::css_weight_rank(weight, a.weight, a.weight_max)
        })
}

/// 文字のリンクの矩形は字を置いたときの欄から作るので、中に `transform` のある字が
/// あるリンクは、変形した欄を囲む矩形に作り直す。
fn cover_transformed_glyphs(page: &mut Page) {
    let Page { items, links, .. } = page;
    for link in links {
        let range = link.glyphs.start as usize..link.glyphs.end as usize;
        let glyphs = items.get(range).unwrap_or_default().iter();
        let glyphs = glyphs.filter_map(|item| match item {
            DisplayItem::Glyph(g) if !g.annotation() => Some(g),
            _ => None,
        });
        if !glyphs.clone().any(|g| g.effects().transform.is_some()) {
            continue;
        }
        let drawn = glyphs.map(|g| transformed_bounds(g.cell(), g.effects().transform));
        if let Some(rect) = drawn.reduce(union_rect) {
            link.rect = rect;
        }
    }
}

/// 表示項目の番号を `LinkArea` に持たせる形にする。項目は組版ごとの上限が 200 万で、収まる。
fn item_number(index: usize) -> u32 {
    u32::try_from(index).unwrap_or(u32::MAX)
}

/// 箱の中に画像を置くときの、箱の端からのずれ。`free` は箱に残る長さで、画像は箱の外へ出さない。
fn fit_offset(free: f32, fraction: f32, px: f32) -> f32 {
    (free * fraction + px).clamp(free.min(0.0), free.max(0.0))
}

/// 画像を切り抜くときの、元の画像の中の始まり。`free` は切り落とす長さ。長さの分は画像を動かす
/// 向きなので、始まりからは引く。
fn crop_start(free: f32, fraction: f32, px: f32) -> f32 {
    (free * fraction - px).clamp(0.0, free.max(0.0))
}

/// 中心の位置に長さのあるグラデーションと切り抜きを、項目の箱の大きさの割合に直す。
fn settle_centers(pages: &mut [Page]) {
    for item in pages.iter_mut().flat_map(|page| page.items.iter_mut()) {
        let (rect, effects) = match item {
            DisplayItem::Rect(r) => (r.rect, &mut r.effects),
            DisplayItem::Image(i) => (i.rect, &mut i.effects),
            _ => continue,
        };
        let pending = effects.as_deref().is_some_and(|e| {
            e.clip_center_px != (0.0, 0.0)
                || [&e.gradient, &e.mask]
                    .iter()
                    .any(|g| g.as_ref().is_some_and(|g| g.center_px != (0.0, 0.0)))
        });
        if !pending || rect.width <= 0.0 || rect.height <= 0.0 {
            continue;
        }
        let Some(effects) = effects.as_mut().map(Arc::make_mut) else {
            continue;
        };
        for gradient in [&mut effects.gradient, &mut effects.mask]
            .into_iter()
            .flatten()
        {
            let (px, py) = std::mem::take(&mut gradient.center_px);
            if let GradientKind::Radial { cx, cy, .. } | GradientKind::Conic { cx, cy, .. } =
                &mut gradient.kind
            {
                *cx += px / rect.width;
                *cy += py / rect.height;
            }
        }
        let (px, py) = std::mem::take(&mut effects.clip_center_px);
        if let Some(ClipPath::Circle { cx, cy, .. } | ClipPath::Ellipse { cx, cy, .. }) =
            &mut effects.clip
        {
            cx.value += px / rect.width * 100.0;
            cy.value += py / rect.height * 100.0;
        }
    }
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
/// `spaced` は字間が 0 でないこと。任意の合字は使わない（CSS Fonts 4 §7.2 の順で、
/// `font-variant` の後、`font-feature-settings` の前）。必須の合字（`rlig`）には触れない。
fn effective_font_features(style: &ComputedStyle, spaced: bool) -> Vec<(String, u32)> {
    let mut features: Vec<(String, u32)> = Vec::new();
    let mut push = |tag: &str, value: u32| {
        features.retain(|(t, _)| t != tag);
        features.push((tag.to_string(), value));
    };
    for &(tag, value) in &style.font_variant_numeric {
        push(tag, value);
    }
    for &(tag, value) in &style.font_variant_ligatures {
        push(tag, value);
    }
    match style.font_variant_position {
        FontVariantPosition::Sub => push("subs", 1),
        FontVariantPosition::Super => push("sups", 1),
        _ => {}
    }
    for &(tag, value) in &style.font_variant_east_asian {
        push(tag, value);
    }
    if spaced {
        for tag in ["liga", "clig", "dlig", "hlig"] {
            push(tag, 0);
        }
    }
    if style.font_kerning == FontKerning::None {
        push("kern", 0);
    } else if style.font_kerning == FontKerning::Normal {
        push("kern", 1);
    }
    for (tag, value) in &style.font_feature_settings {
        push(tag, *value);
    }
    features
}

/// 約物の詰め: 隣り合う約物の間の空きを、日本語組版処理の要件（JLREQ）の字間に合わせて詰める。
/// 前の字の送りを半角にする。詰めるのは次の組。
///
/// - 後ろ半分が空く字（読点・句点と終わり括弧類）の次が、終わり括弧類・読点・句点・始め括弧類・
///   中点類（区切り約物の前は、字間の表のとおり空きを残す）
/// - 中点類の次が始め括弧類（始め括弧の前の空きの分）
/// - 始め括弧類どうし
///
/// 区切り約物（`！？`）と中点類（`・：；`）は字の中央にも形があるので、ほかの組では詰めない。
/// `front` は、後ろ半分が空く字の字形が前半分に収まるかを返す。句読点を字の中央に置く字体
/// （繁体字の字体など）は、詰めると次の字に重なるので詰めない。
/// `by_font` は、本が字体の詰めの機能（`palt`・`halt`・`chws`・`pwid`）を指定したことを表す。指定があって
/// 組の片方がもう全角より狭い所は、字体が詰めたとみて、重ねて詰めない。字体がその機能を持たなければ
/// 全角のままなので、ここで詰める。
fn tighten_yakumono(glyphs: &mut [Glyph], by_font: bool, mut front: impl FnMut(&Glyph) -> bool) {
    // 重ねる記号と見えない字（前進幅の無い字形）は、組の相手に数えない。
    let mut i = 0;
    while let Some(j) = (i + 1..glyphs.len()).find(|&j| glyphs[j].advance > 0.0) {
        if yakumono_pair(glyphs[i].ch, glyphs[j].ch) {
            if let Some((advance, back)) =
                narrowed_pair(&glyphs[i], &glyphs[j], 0.0, 0.0, by_font, &mut front)
            {
                glyphs[i].advance = advance;
                // 記号のずれは親の字の後ろから測るので、詰めた分を戻す。
                for mark in &mut glyphs[i + 1..j] {
                    mark.offset[0] = mark.offset[0].saturating_add(back);
                }
            }
        }
        i = j;
    }
}

/// 組の前の字 `a` を狭めるときの、狭めた後の前進幅と、後ろの記号に戻すずれ（1/64 画素）。
/// `spacing_a`・`spacing_b` は、それぞれの前進幅に足し終えた字間。
fn narrowed_pair(
    a: &Glyph,
    b: &Glyph,
    spacing_a: f32,
    spacing_b: f32,
    by_font: bool,
    mut front: impl FnMut(&Glyph) -> bool,
) -> Option<(f32, i16)> {
    let narrowed = |g: &Glyph, spacing: f32| g.advance - spacing < g.font_size * 0.99;
    let half = a.font_size * 0.5;
    let taken = a.advance - spacing_a - half;
    (taken > 0.0
        && !(by_font && (narrowed(a, spacing_a) || narrowed(b, spacing_b)))
        && (!is_trailing_yakumono(a.ch) || front(a)))
    .then(|| {
        // 字間を足した後の送りは、整形と同じく 1 を下回らせない。字間の無い詰めは、半分のまま。
        let advance = if spacing_a == 0.0 {
            half
        } else {
            (half + spacing_a).max(1.0)
        };
        (advance, (taken * 64.0).round() as i16)
    })
}

/// 読点・句点と終わり括弧類。字の後ろ半分が空く。
fn is_trailing_yakumono(c: char) -> bool {
    matches!(
        c,
        '、' | '。'
            | '，'
            | '．'
            | '）'
            | '〕'
            | '］'
            | '｝'
            | '〉'
            | '》'
            | '」'
            | '』'
            | '】'
            | '〙'
            | '〗'
            | '｠'
    )
}
fn is_middle_yakumono(c: char) -> bool {
    matches!(c, '・' | '：' | '；')
}
fn is_opening_yakumono(c: char) -> bool {
    matches!(
        c,
        '（' | '〔' | '［' | '｛' | '〈' | '《' | '「' | '『' | '【' | '〘' | '〖' | '｟'
    )
}
/// 前の字 `a` を半分に詰める組か。
fn yakumono_pair(a: char, b: char) -> bool {
    if is_trailing_yakumono(a) {
        is_trailing_yakumono(b) || is_opening_yakumono(b) || is_middle_yakumono(b)
    } else {
        (is_middle_yakumono(a) || is_opening_yakumono(a)) && is_opening_yakumono(b)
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

/// Push an item, inserting a quarter-em space at a
/// Japanese/Latin boundary （和欧間隔の四分空き）. 縦中横 and
/// sideways digit runs in vertical text stay tight against
/// the surrounding kanji （第12章）.
fn push_spaced(items: &mut Vec<Item>, item: Item, size: f32, vertical: bool, autospace: bool) {
    let prev = items.iter().rev().find(|i| {
        !matches!(i, Item::Indent(_) | Item::Space(_) | Item::Hyphen { .. }) && !i.is_unseen()
    });
    let spaced = autospace
        && !item.is_unseen()
        && match (prev, item.first_visible_char()) {
            (Some(prev), Some(next)) => {
                !matches!(prev, Item::Tcy { .. })
                    && !(vertical
                        && matches!(&item, Item::Sideways(g, _) if g.first().is_some_and(|g| g.ch.is_ascii_digit())))
                    && prev
                        .last_visible_char()
                        .is_some_and(|a| cjk_latin_boundary(a, next))
            }
            _ => false,
        };
    if spaced {
        items.push(Item::Space(size * 0.25));
    }
    items.push(item);
}

/// `text-orientation: upright` の本文。ASCII の字と数字は、1 字ずつ 1 字分の枠の中央に立て、
/// ほかの字は今までどおり縦書き用の字形で並べる。
fn push_upright_text(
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
    let flush =
        |shaper: &mut Shaper, run: &mut String, run_offset: usize, items: &mut Vec<Item>| {
            if !run.is_empty() {
                for mut g in shaper.shape(run, size, true, style, run_offset) {
                    // `upright` は、字体が縦用の字形を持たない `“”` も回さずに立てる。
                    g.turned = false;
                    match g.ch {
                        ' ' | '\u{3000}' if shaper.keep_blanks => items.push(blank_glyph(g, size)),
                        ' ' => items.push(Item::Space(size * 0.3)),
                        '\u{3000}' => items.push(Item::Space(size)),
                        _ => items.push(Item::Glyph(g)),
                    }
                }
                run.clear();
            }
        };
    for c in text.chars() {
        if rotate_in_vertical(c) {
            flush(shaper, &mut run, run_offset, items);
            let mut buf = [0u8; 4];
            items.push(shaper.shape_tcy(
                c.encode_utf8(&mut buf),
                size,
                style,
                base_offset + consumed,
            ));
        } else {
            if run.is_empty() {
                run_offset = base_offset + consumed;
            }
            run.push(c);
        }
        consumed += 1;
    }
    flush(shaper, &mut run, run_offset, items);
}

/// `pre` の空白の字形。幅は、ほかの縦組みの空白の項目と同じにする。
fn blank_glyph(mut g: Glyph, size: f32) -> Item {
    g.advance = if g.ch == ' ' { size * 0.3 } else { size };
    Item::Glyph(g)
}

/// 縦組みの本文を項目に分ける。`text-orientation` による字の向きの決め方は、ここ 1 か所にある。
/// - `mixed`（既定）: 数字 1〜2 桁を縦中横、3 桁以上を横倒しの語、ラテン文字などの ASCII の記号を
///   1 字ずつ横倒し、和文を立てる。
/// - `upright`: ASCII の字と数字も 1 字ずつ立てる（縦中横にはしない）。
/// - `sideways`: 和文も含めて、全部の字を横倒しにする（縦書き用の字形は使わない）。
fn push_vertical_text(
    shaper: &mut Shaper,
    text: &str,
    size: f32,
    style: &RunStyle,
    base_offset: usize,
    items: &mut Vec<Item>,
) {
    let from = items.len();
    match style.shape.text_orientation {
        TextOrientation::Sideways => {
            let mut glyphs = shaper.shape(text, size, false, style, base_offset);
            word_joins::mark_spaced_words(&mut glyphs, text, base_offset);
            let keep = shaper.keep_blanks;
            let mut breaks = vertical_soft_breaks(shaper, text, base_offset, &glyphs, size, style)
                .into_iter()
                .peekable();
            for (i, g) in glyphs.into_iter().enumerate() {
                if let Some((_, hyphen)) = breaks.next_if(|(at, _)| *at == i) {
                    items.push(Item::Hyphen {
                        glyph: hyphen,
                        active: false,
                    });
                }
                match g.ch {
                    ' ' | '\u{3000}' if keep => items.push(blank_glyph(g, size)),
                    ' ' => items.push(Item::Space(size * 0.3)),
                    '\u{3000}' => items.push(Item::Space(size)),
                    _ => items.push(Item::Sideways(vec![g], None)),
                }
            }
            join_em_dash_pairs(items, from);
            if style.shape.keep_all {
                join_letter_units(items, from);
            }
            return;
        }
        TextOrientation::Upright => {
            push_upright_text(shaper, text, size, style, base_offset, items);
            join_em_dash_pairs(items, from);
            if style.shape.keep_all {
                join_letter_units(items, from);
            }
            return;
        }
        TextOrientation::Mixed | TextOrientation::Other => {}
    }
    let mut run = String::new();
    let mut run_offset = base_offset;
    let mut consumed = 0usize;
    let mut chars = text.chars().peekable();
    // 前後の字は、段落の字があればそこから（書式の区切りをまたいで見る）、無ければ渡された本文から。
    let mut own: Vec<(u32, char)> = Vec::new();
    // 生成した内容（`::before` など）は本文の字でないので、渡された本文の中だけを見る。小型大文字と
    // `text-transform` で字が変わるので、段落の字との照合は位置だけで行う。
    let in_block = !style.shape.annotation
        && u32::try_from(base_offset).is_ok_and(|from| {
            let from = shaper.plain.as_ref().map_or(from, |p| p.get(from));
            shaper
                .block_chars
                .binary_search_by_key(&from, |&(offset, _)| offset)
                .is_ok()
        });
    if !in_block && has_mark_to_place(text) {
        positioned_chars(text.chars(), base_offset, &mut own);
    }
    let flush =
        |shaper: &mut Shaper, run: &mut String, run_offset: usize, items: &mut Vec<Item>| {
            if !run.is_empty() {
                let mut glyphs = shaper.shape(run, size, true, style, run_offset);
                if has_mark_to_place(run) {
                    let block = std::mem::take(&mut shaper.block_chars);
                    // 段落の字は本文の位置で、渡された本文の字は組む文字列の番号で並ぶ。
                    let plain = shaper.plain.take();
                    let (around, map) = if in_block {
                        (&block, plain.as_ref())
                    } else {
                        (&own, None)
                    };
                    turn_latin_marks(shaper, &mut glyphs, around, map, size, style);
                    shaper.plain = plain;
                    shaper.block_chars = block;
                }
                word_joins::mark_spaced_words(&mut glyphs, run, run_offset);
                let keep = shaper.keep_blanks;
                let mut breaks =
                    vertical_soft_breaks(shaper, run, run_offset, &glyphs, size, style)
                        .into_iter()
                        .peekable();
                for (i, g) in glyphs.into_iter().enumerate() {
                    if let Some((_, hyphen)) = breaks.next_if(|(at, _)| *at == i) {
                        items.push(Item::Hyphen {
                            glyph: hyphen,
                            active: false,
                        });
                    }
                    match g.ch {
                        ' ' | '\u{3000}' if keep => items.push(blank_glyph(g, size)),
                        // Keep blanks as space: ASCII space is narrow,
                        // full-width space is one cell.
                        ' ' => items.push(Item::Space(size * 0.3)),
                        '\u{3000}' => items.push(Item::Space(size)),
                        _ => push_spaced(items, Item::Glyph(g), size, true, style.shape.autospace),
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
                items.push(Item::Sideways(
                    shaper.shape(&digits, size, false, style, digit_offset),
                    None,
                ));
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
    join_em_dash_pairs(items, from);
    if style.shape.keep_all {
        join_letter_units(items, from);
    }
}

/// 欧文の中の省略記号を、欧文の字として横倒しにする。和文の字体は `…` の縦用の字形を持つので、
/// そのままでは立って 1 字分を取り、前の語との間が空く。欧文の字を前に付けて横に組んだ字形を回すと、
/// 欧文の語に続く「…」と同じ位置に点が来る（書式の区切りの後で、記号だけの区間でも同じ）。欧文の
/// 中のダッシュは、回したまま基線でそろえる。`around` は前後の字を見る本文の字（位置の順）。
fn turn_latin_marks(
    shaper: &mut Shaper,
    glyphs: &mut [Glyph],
    around: &[(u32, char)],
    map: Option<&PlainPositions>,
    size: f32,
    style: &RunStyle,
) {
    // 同じ記号は 1 度だけ整形する。
    let mut latin_forms: Vec<(char, Option<Glyph>)> = Vec::new();
    for g in glyphs.iter_mut() {
        if !is_leader_dots(g.ch) && !shaper::is_dash(g.ch) {
            continue;
        }
        let position = map.map_or(g.char_offset, |p| p.get(g.char_offset));
        let Ok(at) = around.binary_search_by_key(&position, |&(offset, _)| offset) else {
            continue;
        };
        if !is_latin_mark(around, at) {
            continue;
        }
        g.flags.set_centred_across(false);
        if !is_leader_dots(g.ch) {
            continue;
        }
        let known = latin_forms.iter().position(|(c, _)| *c == g.ch);
        let known = known.unwrap_or_else(|| {
            let after_latin = String::from_iter(['a', g.ch]);
            let found = shaper
                .shape_again(&after_latin, size, false, style, 0)
                .into_iter()
                .find(|h| h.ch == g.ch && h.glyph_id != 0);
            latin_forms.push((g.ch, found));
            latin_forms.len() - 1
        });
        if let Some(h) = &latin_forms[known].1 {
            g.font_id = h.font_id;
            g.glyph_id = h.glyph_id;
            g.flags = h.flags;
            g.weight = h.weight;
            g.advance = h.advance;
            g.offset = h.offset;
            g.turned = true;
        }
    }
}

/// 点を並べる記号（`‥…⋯`）。
fn is_leader_dots(c: char) -> bool {
    matches!(c, '\u{2025}' | '\u{2026}' | '\u{22ef}')
}

/// `at` の省略記号かダッシュが欧文の中にあるか。和文は `……`・`——` と 2 つ重ねるので、重ねたものは
/// 和文。1 つのものは、前後の最も近い字か和文の約物で決める。`…` は前が欧文なら欧文（前が無いときは
/// 後で決める）。ダッシュは、どちらも欧文の字（一方が無いのは可）なら欧文。数字・空白・欧文の記号は、
/// 和文にも欧文にも現れるので、読み飛ばす。
fn is_latin_mark(chars: &[(u32, char)], at: usize) -> bool {
    let mark = chars[at].1;
    let doubled = |i: Option<usize>| i.and_then(|i| chars.get(i)).is_some_and(|c| c.1 == mark);
    if doubled(at.checked_sub(1)) || doubled(at.checked_add(1)) {
        return false;
    }
    // 横倒しの数字（3 桁以上）にはさまれたダッシュ（`1990–2000`）は、数字と同じ基線にそろえる。
    let sideways_number = |digits: usize| digits >= 3;
    let digit = |c: &&(u32, char)| c.1.is_ascii_digit();
    if shaper::is_dash(mark)
        && sideways_number(chars[..at].iter().rev().take(3).take_while(digit).count())
        && sideways_number(chars[at + 1..].iter().take(3).take_while(digit).count())
    {
        return true;
    }
    let latin = |&(_, c): &(u32, char)| {
        #[cfg(test)]
        shaper::VERTICAL_MARK_WORK.with(|w| w.set(w.get() + 1));
        if c.is_alphabetic() {
            Some(rotate_in_vertical(c))
        } else if matches!(c, '\u{3001}'..='\u{303f}' | '\u{ff01}'..='\u{ff65}') {
            Some(false)
        } else {
            None
        }
    };
    // 長い並びで記号のたびに読み直さないよう、調べる数を限る。
    const REACH: usize = 32;
    let before = chars[..at].iter().rev().take(REACH).find_map(latin);
    let after = chars[at + 1..].iter().take(REACH).find_map(latin);
    // 1 つの `‥…⋯` は、前が欧文なら、後が和文でも前の語に続ける。ダッシュは、前後の両方を見る。
    if is_leader_dots(mark) {
        return before == Some(true) || (before.is_none() && after == Some(true));
    }
    matches!(
        (before, after),
        (Some(true), Some(true) | None) | (None, Some(true))
    )
}

/// 前後の字を見て向きを決める記号を含むか。
fn has_mark_to_place(text: &str) -> bool {
    text.chars()
        .any(|c| is_leader_dots(c) || shaper::is_dash(c))
}

/// 行内の字と親の字のうち、本文の字だけを、本文の並びの (位置, 字) にする。
fn body_chars(inlines: &[Inline], into: &mut Vec<(u32, char)>) {
    for inline in inlines {
        if let Inline::Text {
            text,
            plain,
            char_offset,
            ..
        }
        | Inline::Ruby {
            base: text,
            plain,
            char_offset,
            ..
        } = inline
        {
            let chars = text
                .chars()
                .zip(plain.counted(text))
                .filter_map(|(c, counted)| counted.then_some(c));
            positioned_chars(chars, *char_offset, into);
        }
    }
}

/// 本文の字を、位置の順の (位置, 字) にする。
fn positioned_chars(
    chars: impl Iterator<Item = char>,
    base_offset: usize,
    into: &mut Vec<(u32, char)>,
) {
    let from = u32::try_from(base_offset).unwrap_or(u32::MAX);
    let start = into.len();
    into.extend((from..).zip(chars));
    #[cfg(test)]
    shaper::VERTICAL_MARK_WORK.with(|w| w.set(w.get() + into.len() - start));
    #[cfg(not(test))]
    let _ = start;
}

/// 縦組みの横倒しの語の中の、ソフトハイフンの所（`glyphs` の番号と、その字形の前に置くハイフン）を
/// 番号の小さい順に返す。辞書の切れ目は、語がそろった後で [`word_runs::split_joined_words`] が入れる。
fn vertical_soft_breaks(
    shaper: &mut Shaper,
    text: &str,
    base_offset: usize,
    glyphs: &[Glyph],
    size: f32,
    style: &RunStyle,
) -> Vec<(usize, Glyph)> {
    let mut breaks = Vec::new();
    if style.shape.hyphens == Hyphens::None || style.shape.break_all || !text.contains('\u{ad}') {
        return breaks;
    }
    let letter =
        |g: &Glyph| g.rotated_in_vertical() && (is_word_letter(g.ch) || is_word_joiner(g.ch));
    let mut hyphen: Option<Glyph> = None;
    // 字の番号から、その字の最初の字形の番号を引く。右から左の字が混ざると、字形は字の順に
    // 並ばない。
    let mut heads: HashMap<usize, usize> = HashMap::with_capacity(glyphs.len());
    for (i, g) in glyphs.iter().enumerate() {
        heads.entry(g.char_offset as usize).or_insert(i);
    }
    for (at, _) in text.chars().enumerate().filter(|&(_, c)| c == '\u{ad}') {
        // ソフトハイフンの次の字の字形。
        let next = base_offset + at + 1;
        let Some(i) = heads
            .get(&next)
            .copied()
            .filter(|&i| i > 0 && letter(&glyphs[i - 1]) && letter(&glyphs[i]))
        else {
            continue;
        };
        if hyphen.is_none() {
            let text = style.shape.hyphenate_character.as_deref().unwrap_or("-");
            hyphen = shaper.shape(text, size, false, style, 0).into_iter().next();
        }
        if let Some(mut glyph) = hyphen.clone() {
            glyph.annotation = true;
            glyph.char_len = 0;
            glyph.char_offset = glyphs[i].char_offset;
            // 横倒しの語に付くハイフンは、語に合わせて倒す。
            glyph.turned = true;
            breaks.push((i, glyph));
        }
    }
    breaks.sort_by_key(|b| b.0);
    breaks
}

#[cfg(test)]
thread_local! {
    /// 次の字を探して見た行内の数の合計（テストだけ）。
    pub(crate) static NEXT_VISITED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// 組む文字列の 1 字が、本文の何から来たか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CharSource {
    /// 本文の 1 字を持つ。
    Plain,
    /// 本文の 1 字が 2 字以上に増えた（ß は SS）ときの、2 つ目より後。
    Grown,
    /// 本文の字を持たない（足した空白、平文に数えない改行とタブ）。
    Added,
}

/// 組む文字列の 1 字の出どころと、組み始めの位置から数えた本文の位置。
#[derive(Debug, Clone, Copy)]
struct CharPos {
    source: CharSource,
    at: u32,
}

impl CharPos {
    /// この字の後ろの本文の位置。
    fn end(self) -> u32 {
        self.at + u32::from(self.source == CharSource::Plain)
    }
}

/// 行内の字の番号から、行内の頭から数えた本文の位置を引く表。
struct PlainBefore(Option<Vec<u32>>);

impl PlainBefore {
    fn new(mask: &PlainMask, text: &str) -> Self {
        Self((!mask.is_default(text)).then(|| {
            let mut count = 0u32;
            std::iter::once(0)
                .chain(mask.counted(text).map(|counted| {
                    count += u32::from(counted);
                    count
                }))
                .collect()
        }))
    }

    /// `raw` 字目より前にある本文の字の数。
    fn at(&self, raw: usize) -> u32 {
        match &self.0 {
            Some(before) => before[raw.min(before.len() - 1)],
            None => u32::try_from(raw).unwrap_or(u32::MAX),
        }
    }

    fn is_counted(&self, raw: usize) -> bool {
        self.at(raw + 1) > self.at(raw)
    }

    /// 行内の字 `raws` から順に作った文字列の、各字の出どころ。位置は初めの字の所から数える。
    /// 同じ字が続くとき（タブを広げた空白）は、2 つ目から本文の字を持たない。
    fn positions(&self, raws: impl Iterator<Item = usize>) -> Vec<CharPos> {
        let mut base = None;
        let mut previous: Option<(usize, CharPos)> = None;
        raws.map(|raw| {
            let base = *base.get_or_insert_with(|| self.at(raw));
            let position = match previous {
                Some((same, p)) if same == raw => CharPos {
                    source: CharSource::Added,
                    at: p.end(),
                },
                _ => CharPos {
                    source: if self.is_counted(raw) {
                        CharSource::Plain
                    } else {
                        CharSource::Added
                    },
                    at: self.at(raw).saturating_sub(base),
                },
            };
            previous = Some((raw, position));
            position
        })
        .collect()
    }
}

/// 本文の字だけを、本文の位置の順に並べる（字形の位置から、そのまま字を引ける）。`positions` は
/// `text` の各字の出どころ。
fn plain_chars(text: &str, positions: &[CharPos]) -> Vec<char> {
    text.chars()
        .zip(positions)
        .filter(|(_, position)| position.source == CharSource::Plain)
        .map(|(c, _)| c)
        .collect()
}

/// 1 字が `count` 字に増える変換の後の出どころ。本文の字は、増えた字のうち最初の 1 字が持つ。
fn expand_flags(flags: &[CharPos], counts: impl Iterator<Item = usize>) -> Vec<CharPos> {
    let mut out = Vec::with_capacity(flags.len());
    for (&flag, count) in flags.iter().zip(counts) {
        out.extend((0..count).map(|k| match flag.source {
            _ if k == 0 => flag,
            CharSource::Plain => CharPos {
                source: CharSource::Grown,
                at: flag.end(),
            },
            _ => flag,
        }));
    }
    out
}

/// 組んだ文字列の番号が、そのまま本文の位置になるか。
fn is_identity(flags: &[CharPos]) -> bool {
    flags
        .iter()
        .zip(0u32..)
        .all(|(f, i)| f.source == CharSource::Plain && f.at == i)
}

/// 組んだ文字列の `index` 字目の本文の位置。末尾の後ろは、最後の字の後ろ。
fn position_at(flags: &[CharPos], index: usize) -> u32 {
    match flags.get(index) {
        Some(flag) => flag.at,
        None => flags.last().map_or(0, |f| f.end()),
    }
}

/// `text-transform` で、`text` の各字が何字になるか。[`apply_text_transform`] と同じ決め方。
fn transformed_char_counts<'a>(
    text: &'a str,
    style: &ComputedStyle,
) -> impl Iterator<Item = usize> + 'a {
    use crate::css::TextTransform;
    let transform = if style.small_caps {
        TextTransform::None
    } else {
        style.text_transform
    };
    let mut word_start = true;
    text.chars().map(move |c| {
        let starts_word = word_start && c.is_alphanumeric();
        word_start = !c.is_alphanumeric();
        match transform {
            TextTransform::Uppercase => c.to_uppercase().count(),
            TextTransform::Lowercase => c.to_lowercase().count(),
            TextTransform::Capitalize if starts_word => c.to_uppercase().count(),
            _ => 1,
        }
    })
}

/// 組む文字列の字の番号（`base` からの数え）から本文の位置への直し方。整形した直後の字形の位置は、
/// 改行やタブ、足した空白の分だけ本文の位置とずれるので、段落の字を引く前に直す。
struct PlainPositions {
    base: u32,
    /// `before[i]` は、`i` 字目の本文の位置（`base` からの数え）。末尾の後ろも持つ。
    before: Vec<u32>,
}

impl PlainPositions {
    fn new(base: usize, flags: &[CharPos]) -> Self {
        Self {
            base: u32::try_from(base).unwrap_or(u32::MAX),
            before: (0..=flags.len()).map(|i| position_at(flags, i)).collect(),
        }
    }

    fn get(&self, offset: u32) -> u32 {
        match offset.checked_sub(self.base) {
            Some(index) => {
                let index = (index as usize).min(self.before.len().saturating_sub(1));
                self.base
                    .saturating_add(self.before.get(index).copied().unwrap_or(0))
            }
            None => offset,
        }
    }
}

/// `items` の本文の字の位置を、組んだ文字列の番号（`base` からの数え）から、本文の位置へ直す。
/// `flags` は組んだ文字列の各字の出どころ。増えた字だけを描く字形は、まとまりの 2 つ目と同じく扱う。
fn to_plain_positions(items: &mut [Item], base: usize, flags: &[CharPos]) {
    if let Some(mut place) = plain_placer(base, flags) {
        for item in items {
            settle_word_points(item, base, flags);
            item.for_each_positioned_glyph_mut(&mut place);
        }
    }
}

/// 語の中の字の間隔が、位置を直すと変わる語（大文字にすると増える字などがある語）は、直す前に
/// 切れ目を引いておく。
fn settle_word_points(item: &Item, base: usize, flags: &[CharPos]) {
    let Item::Sideways(word, Some(split)) = item else {
        return;
    };
    let index = |g: &Glyph| (g.char_offset as usize).saturating_sub(base);
    let Some(first) = word.first().map(index) else {
        return;
    };
    let from = position_at(flags, first);
    let shifted = word.iter().map(index).all(|i| {
        position_at(flags, i).checked_sub(from) == u32::try_from(i.saturating_sub(first)).ok()
    });
    if !shifted {
        split.points(word);
    }
}

/// 組んだ文字列の番号の位置を本文の位置に直す手続き。直す所が無ければ `None`。
fn plain_placer(base: usize, flags: &[CharPos]) -> Option<impl FnMut(&mut Glyph) + '_> {
    if is_identity(flags) {
        return None;
    }
    let base = u32::try_from(base).unwrap_or(u32::MAX);
    Some(move |g: &mut Glyph| {
        let start = (g.char_offset.saturating_sub(base) as usize).min(flags.len());
        let end = (start + usize::from(g.char_len)).min(flags.len());
        let from = position_at(flags, start);
        let to = if end > start {
            flags[end - 1].end()
        } else {
            from
        };
        g.char_offset = base.saturating_add(from);
        g.char_len = u16::try_from(to.saturating_sub(from)).unwrap_or(u16::MAX);
        if g.char_len == 0 && flags.get(start).map(|f| f.source) == Some(CharSource::Grown) {
            g.flags.set_continues_cluster();
        }
    })
}

/// 行に何か見えるものを置く項目か（字下げ・空き・揃えの指定と、空白の字でない）。
fn shows_something(item: &Item) -> bool {
    match item {
        Item::Indent(_) | Item::Space(_) | Item::AlignChange(..) | Item::EndInset(_) => false,
        // 分ける位置の印は、分けなければ何も描かない。
        Item::Hyphen { active: false, .. } => false,
        Item::Glyph(g) => g.ch != ' ',
        _ => true,
    }
}

/// `items` の本文の字を、`start..end` の範囲に収める。組む文字列が元の本文より長いとき
/// （数式の組み、引用符の差し替え）に、後ろの本文の位置にはみ出さないようにする。
fn keep_within(items: &mut [Item], start: usize, end: usize) {
    let start = u32::try_from(start).unwrap_or(u32::MAX);
    let end = u32::try_from(end).unwrap_or(u32::MAX);
    for item in items {
        item.for_each_positioned_glyph_mut(|g| {
            g.char_offset = g.char_offset.clamp(start, end);
            let room = end - g.char_offset;
            g.char_len = g.char_len.min(u16::try_from(room).unwrap_or(u16::MAX));
        });
    }
}

/// ルビの読みと圏点の範囲、2 つ以上の字形で描くまとまりの範囲を決める。位置を直し終えた後に呼ぶ。
///
/// まとまり（`ｶﾞ` や `İ` のように、同じ位置から始まる字形の並び）は、最初の字形が範囲を持ち、
/// 後の字形はまとまりの終わりの位置で長さ 0 にする（間で行やページが分かれても、範囲が前後しない）。
/// 圏点は、付いている字の範囲を置くときに受け取る。まとまりの後の字形だけは、字形が範囲を持たない
/// ので、ここで圏点に書いておく（装飾は区間で分け合っているので、ほかの字では書き換えない）。
fn settle_ranges(items: &mut [Item]) {
    let mut cluster: Option<(u32, u16)> = None;
    // 離さない印の付いた字形があるときだけ、まとまりの長さを数える。
    let mut held = false;
    for item in items.iter_mut() {
        // 式の代わりに置く本文の字は、式の字形と同じ所に置くもう 1 つの並び。式の手前の
        // まとまりから続けて決め、式の字形とはつなげない。
        if let Item::Math { glyphs, extra, .. } = item {
            let mut before = cluster;
            for item in &mut extra.fallback {
                item.for_each_glyph_mut(|g| {
                    settle_range(&mut before, g);
                    held |= g.flags.held();
                });
            }
            // ページを分けない式の字形は、どれも式の全体を指したままにする。
            if !extra.whole_page {
                for (glyph, ..) in glyphs {
                    settle_range(&mut cluster, glyph);
                    held |= glyph.flags.held();
                }
            }
            continue;
        }
        item.for_each_glyph_mut(|g| {
            settle_range(&mut cluster, g);
            held |= g.flags.held();
        });
    }
    if held {
        limit_clusters(items);
    }
}

/// [`limit_cluster`] を、[`settle_ranges`] と同じ順に全部の字形へ当てる。
fn limit_clusters(items: &mut [Item]) {
    let mut run = 0;
    for item in items {
        if let Item::Math { glyphs, extra, .. } = item {
            for item in &mut extra.fallback {
                item.for_each_glyph_mut(|g| limit_cluster(&mut run, g));
            }
            if !extra.whole_page {
                for (glyph, ..) in glyphs {
                    limit_cluster(&mut run, glyph);
                }
            }
            continue;
        }
        item.for_each_glyph_mut(|g| limit_cluster(&mut run, g));
    }
}

/// 折り返さない 1 まとまりの、幅のある字形の数を [`MAX_CLUSTER_GLYPHS`] までにする。超える所の
/// 字形は、離してよい字にする。`run` は、直前まで続いている数。
fn limit_cluster(run: &mut usize, g: &mut Glyph) {
    // 幅の無い記号は行の長さを伸ばさないので、数えない。
    if g.annotation || g.advance <= 0.0 {
        return;
    }
    if !g.flags.held() {
        *run = 1;
        return;
    }
    *run += 1;
    if *run > MAX_CLUSTER_GLYPHS {
        g.flags.clear_held();
        g.joined = false;
        *run = 1;
    }
}

/// [`settle_ranges`] の 1 字分。`cluster` は直前のまとまりの位置と長さ。
fn settle_range(cluster: &mut Option<(u32, u16)>, g: &mut Glyph) {
    let (start, len) = (g.char_offset, g.char_len);
    if g.annotation {
        return;
    }
    // 位置を直すときに印を付けた字形（増えた字）は、直前のまとまりの続き。
    let grown = len == 0 && g.flags.continues_cluster();
    let same_start = len > 0 && cluster.is_some_and(|(at, _)| at == start);
    if !grown && !same_start {
        if len > 0 {
            *cluster = Some((start, len));
        }
        return;
    }
    if same_start {
        g.char_offset = start.saturating_add(u32::from(len));
        g.char_len = 0;
        g.flags.set_continues_cluster();
        g.flags.set_held();
    }
    if let (Some((at, len)), Some(mark)) = (*cluster, g.emphasis_mut()) {
        mark.char_offset = at;
        mark.char_len = len;
    }
}

/// 本文の字を持たない字（生成した字など）を、位置 `at`・長さ 0 にする。
fn place_without_chars(items: &mut [Item], at: usize) {
    // どの字も同じ位置になり、切れ目を当てられなくなるので、先に引く。
    for item in items.iter() {
        if let Item::Sideways(word, Some(split)) = item {
            split.points(word);
        }
    }
    let at = u32::try_from(at).unwrap_or(u32::MAX);
    for item in items {
        item.for_each_glyph_mut(&mut |g: &mut Glyph| {
            g.char_offset = at;
            g.char_len = 0;
        });
    }
}

/// 空白の処理の結果を、終わりの空白の前と、終わりの空白に分ける。
fn split_trailing_spaces(
    mut runs: Vec<whitespace::Run>,
) -> (Vec<whitespace::Run>, Vec<whitespace::Run>) {
    let mut tail = Vec::new();
    while let Some(mut run) = runs.pop() {
        let kept = run.text.trim_end_matches(' ').len();
        if kept == run.text.len() {
            runs.push(run);
            break;
        }
        let chars = run.text[..kept].chars().count();
        let raws: Vec<usize> = run.raws().collect();
        tail.push(whitespace::Run::from_raws(
            run.text.split_off(kept),
            &raws[chars..],
        ));
        if kept > 0 {
            runs.push(whitespace::Run::from_raws(run.text, &raws[..chars]));
            break;
        }
    }
    tail.reverse();
    (runs, tail)
}

/// ルビの親の字の空白の処理。`<br>` の前後は、行の終わりと始まりとして扱う。`breaks` は行を
/// 改める `br` の字の番号、`hidden` は `display: none` の `br` の字の番号（どちらも順）。隠れた
/// `br` は、本文と同じに、無いものとして前後の空白をまとめる。
fn process_ruby_base(
    base: &str,
    breaks: &[usize],
    hidden: &[usize],
    carry: &mut whitespace::Carry,
    ahead: whitespace::Ahead,
) -> Vec<whitespace::Run> {
    if !hidden.is_empty() {
        let mut skip = hidden.iter().copied().peekable();
        let (mut shown, mut origin) = (String::with_capacity(base.len()), Vec::new());
        for (at, c) in base.chars().enumerate() {
            if skip.next_if_eq(&at).is_none() {
                shown.push(c);
                origin.push(at);
            }
        }
        let breaks: Vec<usize> = breaks
            .iter()
            .map(|&at| origin.partition_point(|&from| from < at))
            .collect();
        return process_ruby_base(&shown, &breaks, &[], carry, ahead)
            .into_iter()
            .map(|run| {
                let raws: Vec<usize> = run.raws().map(|raw| origin[raw]).collect();
                whitespace::Run::from_raws(run.text, &raws)
            })
            .collect();
    }
    if breaks.is_empty() {
        return whitespace::process(base, whitespace::Mode::Collapse, 0, carry, ahead);
    }
    let mut out = Vec::new();
    let bytes: Vec<usize> = base.char_indices().map(|c| c.0).collect();
    let byte = |at: usize| bytes.get(at).copied().unwrap_or(base.len());
    let mut from_char = 0;
    for end in breaks.iter().copied().map(Some).chain([None]) {
        let from = byte(from_char);
        let to = end.map_or(base.len(), byte);
        let part_ahead = match end {
            Some(_) => whitespace::Next::LineEnd.into(),
            None => ahead,
        };
        for run in whitespace::process(
            &base[from..to],
            whitespace::Mode::Collapse,
            0,
            carry,
            part_ahead,
        ) {
            let raws: Vec<usize> = run.raws().map(|raw| raw + from_char).collect();
            out.push(whitespace::Run::from_raws(run.text, &raws));
        }
        if let Some(end) = end {
            *carry = whitespace::Carry::LINE_START;
            from_char = end + 1;
        }
    }
    out
}

/// 読みの付くルビを、`breaks` の位置の改行で分けて積む。読みは、行をまたぐルビと同じく、親の字の数の
/// 比で分ける。
fn push_broken_ruby(ruby: Item, breaks: &[u32], items: &mut Vec<Item>) {
    let Item::Ruby {
        base,
        rt,
        left,
        overhang,
        hang,
    } = ruby
    else {
        items.push(ruby);
        return;
    };
    if breaks.is_empty() {
        items.push(Item::Ruby {
            base,
            rt,
            left,
            overhang,
            hang,
        });
        return;
    }
    // 字形を行へ移す前に、行ごとの読みの終わりを数える。
    let uptos: Vec<usize> = {
        let mut split = RubySplit::new(&base, &rt);
        let mut done = 0;
        breaks
            .iter()
            .map(|&end| {
                done += base[done..]
                    .iter()
                    .take_while(|g| g.char_offset < end)
                    .count();
                split.reading(done)
            })
            .chain([ruby_count(&rt)])
            .collect()
    };
    let mut uptos = uptos.into_iter();
    let mut done_rt = 0;
    // 行ごとに残りを作り直さないよう、親の字と読みの字を前から 1 回だけ取り出す。
    let mut base = base.into_iter().peekable();
    let mut rt = rt.into_iter().peekable();
    for end in breaks.iter().copied().map(Some).chain([None]) {
        let line: Vec<Glyph> =
            std::iter::from_fn(|| base.next_if(|g| end.is_none_or(|end| g.char_offset < end)))
                .collect();
        // 読みは前進幅のある字形で数える。
        let upto = uptos.next().unwrap_or(usize::MAX);
        let mut reading: Vec<Glyph> = Vec::new();
        while let Some(g) = rt.next_if(|g| {
            done_rt < upto
                || !ends_reading(g)
                || reading.last().is_some_and(|last| g.attaches_to(last))
        }) {
            done_rt += usize::from(g.advance > 0.0);
            reading.push(g);
        }
        if let Some(first) = line.first() {
            let from = first.char_offset;
            let len = line
                .iter()
                .map(|g| g.char_offset.saturating_add(u32::from(g.char_len)))
                .max()
                .unwrap_or(from)
                - from;
            for g in &mut reading {
                g.char_offset = from;
                g.char_len = u16::try_from(len).unwrap_or(u16::MAX);
            }
        }
        // 親の字が改行だけのルビは、読みを空の親の字に付ける。
        if !line.is_empty() || !reading.is_empty() {
            items.push(Item::Ruby {
                base: line,
                rt: reading,
                left,
                overhang,
                hang,
            });
        }
        if let Some(end) = end {
            items.push(Item::Break(end));
        }
    }
}

/// 組の境の字形に印を付ける。`base_at` は親の字の番号の本文での位置、読みの字形は
/// `rt_from` からの読みの字の番号を持つ。親の字の
/// 組の境には、読みの有無によらず印を付ける。読みの字形の印は、読みのある組の頭に付ける。
fn mark_ruby_pairs(
    base: &mut [Glyph],
    rt_glyphs: &mut [Glyph],
    pairs: &[crate::html::RubyPair],
    rt: &str,
    rt_from: usize,
    base_at: impl Fn(usize) -> usize,
) {
    let (mut base_next, mut rt_next, mut byte, mut chars) = (0, 0, 0, rt_from);
    // 今の組の、親の字と読みの始まる字形。
    let (mut from, mut rt_start) = (0, 0);
    for pair in pairs {
        let at = base_at(pair.base_end as usize);
        while base
            .get(base_next)
            .is_some_and(|g| (g.char_offset as usize) < at)
        {
            base_next += 1;
        }
        let end = rt.floor_char_boundary(pair.rt_end as usize).max(byte);
        chars += rt[byte..end].chars().count();
        byte = end;
        while rt_glyphs
            .get(rt_next)
            .is_some_and(|g| (g.char_offset as usize) < chars)
        {
            rt_next += 1;
        }
        // 親の字の字形が無い組（`br` だけの組や、余った読み）の読みは、後ろの組へ渡す。
        if base_next > from && from < base.len() {
            let unread = rt_next <= rt_start;
            if from > 0 {
                base[from].marks.set_pair_start();
                if let Some(g) = rt_glyphs.get_mut(rt_start).filter(|_| !unread) {
                    g.marks.set_pair_start();
                }
            }
            if unread {
                base[from].marks.set_unread_pair();
            }
            (from, rt_start) = (base_next, rt_next);
        }
    }
}

/// 行と `<br>` で分けるルビの、読みを分ける位置。組の境では読みも組の境で分け、組の中では
/// 親の字の数の比で分ける。親の字の前から順にたどる。
#[derive(Clone, Copy)]
struct RubySplit<'a> {
    base: &'a [Glyph],
    rt: &'a [Glyph],
    at: PairAt,
}

/// [`RubySplit`] が今いる組。字形を持たないので、行をまたいで覚えておける。
#[derive(Clone, Copy, Default)]
struct PairAt {
    /// 今の組の、親の字の始まりと終わり。
    from: usize,
    to: usize,
    /// その組の前までと、組の終わりまでの、読みの前進幅のある字形の数。
    read: usize,
    read_to: usize,
    /// 次に見る読みの字形。
    rt_next: usize,
}

impl<'a> RubySplit<'a> {
    fn new(base: &'a [Glyph], rt: &'a [Glyph]) -> Self {
        // 分けた後ろ側は、先頭の字形が組の始まりのことがある。
        let skip = usize::from(base.first().is_some_and(|g| g.marks.pair_start()));
        let mut split = RubySplit {
            base,
            rt,
            at: PairAt::default(),
        };
        split.advance(skip);
        split
    }

    /// 次の組へ進む。`skip` は、読みの先頭で飛ばす組の始まりの数。
    fn advance(&mut self, mut skip: usize) {
        self.at.from = self.at.to;
        self.at.read = self.at.read_to;
        let after = self.at.from + 1;
        self.at.to = self.base[after.min(self.base.len())..]
            .iter()
            .position(|g| g.marks.pair_start())
            .map_or(self.base.len(), |i| after + i);
        if self
            .base
            .get(self.at.from)
            .is_some_and(|g| g.marks.unread_pair())
        {
            return;
        }
        while let Some(g) = self.rt.get(self.at.rt_next) {
            if g.marks.pair_start() {
                if skip == 0 {
                    break;
                }
                skip -= 1;
            }
            self.at.read_to += usize::from(g.advance > 0.0);
            self.at.rt_next += 1;
        }
    }

    /// 親の字の `done` 字形までに付ける、読みの前進幅のある字形の数。`done` は減らさない。
    fn reading(&mut self, done: usize) -> usize {
        while done >= self.at.to && self.at.to < self.base.len() {
            self.advance(1);
        }
        let len = self.at.to - self.at.from;
        let part = self.at.read_to - self.at.read;
        (part * done.min(self.at.to).saturating_sub(self.at.from) + len / 2)
            .checked_div(len)
            .map_or(self.at.read_to, |n| self.at.read + n)
    }
}

/// 前の字の読みを取り終えた後で、読みの字形 `g` から後ろの組のものになるか。前進幅の無い字形は
/// 前の字の読みに付けるが、組の頭の字形は後ろの組に置く。
fn ends_reading(g: &Glyph) -> bool {
    g.advance > 0.0 || g.marks.pair_start()
}

/// 読みの字形 `i` が、直前の字形と 1 まとまりか。まとまりの途中では読みを分けない。
fn in_cluster(rt: &[Glyph], i: usize) -> bool {
    i > 0 && rt.get(i).is_some_and(|g| g.attaches_to(&rt[i - 1]))
}

/// 行の頭から分けるルビの、切る所。
#[derive(Clone, Copy, Debug, PartialEq)]
enum RubyCut {
    /// 残りがそのまま行に入る。分ける所が無いルビも含む。
    Whole,
    /// 親の字の `len` 字形と、読みの字形の `rt_end` の手前までを行に置く。`fits` が偽なら、
    /// 最初のまとまりだけでも行に入らない。
    At {
        len: usize,
        rt_end: usize,
        rt_count: usize,
        fits: bool,
        /// 置き終えた親の字の読みが残るときの、その読みの字形の終わり。
        owed: usize,
    },
}

/// ルビの分けていない残り。親の字 `base_at` と読みの字形 `rt_at` から後ろを指す。
#[derive(Clone, Copy)]
struct RubyAt {
    base_at: usize,
    rt_at: usize,
    /// `rt_at` より前の、読みの前進幅のある字形の数。
    rt_count: usize,
    pairs: PairAt,
    /// `base_at` より前の親の字の読みが残るときの、その読みの字形の終わり。残らなければ 0。
    owed: usize,
}

/// `at` から後ろを、幅 `room` の行に置くときの切る所。組の境を先に選び、1 組が行より長いとき
/// だけ組の中で分ける。行頭と行末の禁則は、守れる所があれば守る。まとまりの字形は離さず、
/// 行が狭くても 1 まとまりは進む。手間は、行に置く字の数に比例する。
#[inline(never)]
fn cut_ruby(
    base: &[Glyph],
    rt: &[Glyph],
    at: RubyAt,
    hang_after: f32,
    room: f32,
    head_banned: fn(char) -> bool,
) -> RubyCut {
    // 置き終えた親の字の読みの残りは、読みだけの行に置く。
    if at.owed > at.rt_at {
        return cut_reading(base, rt, at, 0, at.owed, room);
    }
    let mut split = RubySplit {
        base,
        rt,
        at: at.pairs,
    };
    let (mut rt_end, mut rt_count) = (at.rt_at, at.rt_count);
    let (mut span, mut reading) = (0.0f32, 0.0f32);
    // 組の境で禁則も守る所、組の境、組の中で禁則を守る所、組の中の順に覚える。
    let mut found: [Option<(usize, usize, usize)>; 4] = [None; 4];
    let mut k = at.base_at;
    while k < base.len() {
        span += base[k].advance;
        k += 1;
        #[cfg(test)]
        RUBY_SPLIT_WORK.with(|c| c.set(c.get() + 1));
        if span > room {
            break;
        }
        let upto = split.reading(k);
        while let Some(g) = rt.get(rt_end) {
            // 読みは後ろの字へ掛けられる分だけ長くてよい。そこを超えたら、行には入らない。
            if (rt_count >= upto && ends_reading(g) && !in_cluster(rt, rt_end))
                || reading > room + hang_after
            {
                break;
            }
            reading += g.advance;
            rt_count += usize::from(g.advance > 0.0);
            rt_end += 1;
        }
        let whole = k == base.len();
        let hang = if whole { hang_after } else { 0.0 };
        let (before, after) = ruby_padding(span, reading, [0.0, hang]);
        if before + span + after > room {
            break;
        }
        if whole {
            return RubyCut::Whole;
        }
        let next = &base[k];
        if next.attaches_to(&base[k - 1]) {
            continue;
        }
        let allowed = !head_banned(next.ch) && !end_prohibited(base[k - 1].ch);
        let here = Some((k, rt_end, rt_count));
        if next.marks.pair_start() {
            found[1] = here;
            if allowed {
                found[0] = here;
            }
        } else {
            found[3] = here;
            if allowed {
                found[2] = here;
            }
        }
    }
    if let Some((k, rt_end, rt_count)) = found.into_iter().flatten().next() {
        return RubyCut::At {
            len: k - at.base_at,
            rt_end,
            rt_count,
            fits: true,
            owed: 0,
        };
    }
    // 1 まとまりも入らない。最初のまとまりだけを置いて進む。
    let Some(k) = (at.base_at + 1..base.len()).find(|&k| !base[k].attaches_to(&base[k - 1])) else {
        return cut_reading(base, rt, at, base.len() - at.base_at, rt.len(), room);
    };
    let upto = RubySplit {
        base,
        rt,
        at: at.pairs,
    }
    .reading(k);
    let (mut end, mut count) = (at.rt_at, at.rt_count);
    while let Some(g) = rt.get(end) {
        if count >= upto && ends_reading(g) && !in_cluster(rt, end) {
            break;
        }
        count += usize::from(g.advance > 0.0);
        end += 1;
    }
    cut_reading(base, rt, at, k - at.base_at, end, room)
}

/// 親の字の `len` 字形を行に置き、その読み（`end` の手前まで）のうち行に入る分を置く。残りの
/// 読みは次の行へ続ける。行が狭くても、読みは 1 まとまり進む。最後の親の字で読みも全部入るなら
/// [`RubyCut::Whole`]。
fn cut_reading(
    base: &[Glyph],
    rt: &[Glyph],
    at: RubyAt,
    len: usize,
    end: usize,
    room: f32,
) -> RubyCut {
    let span: f32 = base[at.base_at..at.base_at + len]
        .iter()
        .map(|g| g.advance)
        .sum();
    let (mut rt_end, mut rt_count) = (at.rt_at, at.rt_count);
    let (mut width, mut reading) = (0.0f32, false);
    while rt_end < end {
        // まとまりは丸ごと置けるかで決める。2 字目からにも前進幅のあるまとまり（地域の旗など）がある。
        let (mut next, mut cluster, mut count) = (rt_end, 0.0f32, 0);
        loop {
            #[cfg(test)]
            RUBY_SPLIT_WORK.with(|c| c.set(c.get() + 1));
            cluster += rt[next].advance;
            count += usize::from(rt[next].advance > 0.0);
            next += 1;
            if next >= end || !rt[next].attaches_to(&rt[next - 1]) {
                break;
            }
        }
        if reading && width + cluster > room {
            return RubyCut::At {
                len,
                rt_end,
                rt_count,
                fits: span <= room,
                owed: end,
            };
        }
        width += cluster;
        reading |= count > 0;
        rt_count += count;
        rt_end = next;
    }
    if at.base_at + len == base.len() {
        return RubyCut::Whole;
    }
    RubyCut::At {
        len,
        rt_end,
        rt_count,
        fits: span <= room && width <= room,
        owed: 0,
    }
}

/// ルビを親の字のまとまりごとに分けたときの、いちばん広い幅。
fn ruby_cluster_width(base: &[Glyph], rt: &[Glyph]) -> f32 {
    let mut split = RubySplit::new(base, rt);
    let (mut rt_end, mut rt_count) = (0, 0);
    let (mut widest, mut from) = (0.0f32, 0);
    let mut span = 0.0f32;
    for k in 1..=base.len() {
        span += base[k - 1].advance;
        if base.get(k).is_some_and(|g| g.attaches_to(&base[k - 1])) {
            continue;
        }
        let upto = split.reading(k);
        let mut reading = 0.0f32;
        while let Some(g) = rt.get(rt_end) {
            if rt_count >= upto && ends_reading(g) && !in_cluster(rt, rt_end) && k < base.len() {
                break;
            }
            reading += g.advance;
            rt_count += usize::from(g.advance > 0.0);
            rt_end += 1;
        }
        if k > from {
            widest = widest.max(span.max(reading));
        }
        (from, span) = (k, 0.0);
    }
    widest
}

/// 行より長いルビの字形。段落の項目は借り、分けて作った項目は持ち主を移して、写さない。
#[derive(Clone)]
enum RubyGlyphs<'a> {
    Borrowed(&'a [Glyph], &'a [Glyph]),
    Owned(std::sync::Arc<(Vec<Glyph>, Vec<Glyph>)>),
}

impl RubyGlyphs<'_> {
    fn get(&self) -> (&[Glyph], &[Glyph]) {
        match self {
            RubyGlyphs::Borrowed(base, rt) => (base, rt),
            RubyGlyphs::Owned(both) => (&both.0, &both.1),
        }
    }
}

/// 項目に写す親の字の範囲。範囲が空で読みだけが残るときは、直前の字の大きさだけを持つ、
/// 幅の無い描かない字を置く。飾りや前と切れない印は持たせない。
fn rest_of_base(base: &[Glyph], from: usize, to: usize) -> Vec<Glyph> {
    if from < to {
        return base[from..to].to_vec();
    }
    let Some(last) = from.checked_sub(1).and_then(|i| base.get(i)) else {
        return Vec::new();
    };
    let mut stand = last.clone();
    (stand.ch, stand.advance, stand.joined) = ('\u{200b}', 0.0, false);
    (stand.deco, stand.effects) = (None, None);
    stand.flags = GlyphFlags::default();
    stand.marks = GlyphMarks(GlyphMarks::NOT_DRAWN);
    vec![stand]
}

/// 行より長いルビを、行ごとに前から置くときの残り。行には、その行の分だけを写す。
#[derive(Clone)]
struct LongRuby<'a> {
    glyphs: RubyGlyphs<'a>,
    at: RubyAt,
    left: bool,
    overhang: bool,
    hang_after: f32,
}

impl LongRuby<'_> {
    /// `cut` の分の項目を作り、残りを進める。
    fn take(&mut self, len: usize, rt_end: usize, rt_count: usize, owed: usize) -> Item {
        let (base, rt) = self.glyphs.get();
        let end = self.at.base_at + len;
        let head = Item::Ruby {
            base: rest_of_base(base, self.at.base_at, end),
            rt: rt[self.at.rt_at..rt_end].to_vec(),
            left: self.left,
            overhang: self.overhang,
            hang: [0.0, 0.0],
        };
        let mut split = RubySplit {
            base,
            rt,
            at: self.at.pairs,
        };
        split.reading(end);
        self.at = RubyAt {
            base_at: end,
            rt_at: rt_end,
            rt_count,
            pairs: split.at,
            owed,
        };
        head
    }

    /// 残りをまとめて 1 つの項目にする。
    fn rest(self) -> Item {
        let (base, rt) = self.glyphs.get();
        Item::Ruby {
            base: rest_of_base(base, self.at.base_at, base.len()),
            rt: rt[self.at.rt_at..].to_vec(),
            left: self.left,
            overhang: self.overhang,
            hang: [0.0, self.hang_after],
        }
    }
}

/// ルビの親の字の空白の処理の結果を、要素の区切りでも分ける。組にした番号は `base_runs` の番号で、
/// 区切りが無いときは `None`。
fn split_by_base_runs(
    runs: Vec<whitespace::Run>,
    base_runs: &[crate::html::BaseRun],
) -> Vec<(whitespace::Run, Option<usize>)> {
    if base_runs.is_empty() {
        return runs.into_iter().map(|run| (run, None)).collect();
    }
    let at = |raw: usize| {
        base_runs
            .partition_point(|r| r.start <= raw)
            .saturating_sub(1)
    };
    let mut out = Vec::new();
    for run in runs {
        let mut text = String::new();
        let mut raws = Vec::new();
        let mut current = 0;
        for (c, raw) in run.text.chars().zip(run.raws()) {
            let index = at(raw);
            if index != current && !raws.is_empty() {
                let piece = whitespace::Run::from_raws(std::mem::take(&mut text), &raws);
                out.push((piece, Some(current)));
                raws.clear();
            }
            current = index;
            text.push(c);
            raws.push(raw);
        }
        if !raws.is_empty() {
            out.push((whitespace::Run::from_raws(text, &raws), Some(current)));
        }
    }
    out
}

/// 空白の処理の結果を改行で分け、改行だけの [`whitespace::Run`] に直す（`pre` 系の `white-space` 用）。
fn split_runs_at_newlines(runs: Vec<whitespace::Run>) -> Vec<whitespace::Run> {
    let mut out = Vec::with_capacity(runs.len());
    for run in runs {
        if !run.text.contains('\n') {
            out.push(run);
            continue;
        }
        let raws: Vec<usize> = run.raws().collect();
        let total = run.text.split('\n').count();
        // `text` の字の番号。
        let mut index = 0;
        for (i, piece) in run.text.split('\n').enumerate() {
            if !piece.is_empty() {
                let chars = piece.chars().count();
                out.push(whitespace::Run::from_raws(
                    piece.to_string(),
                    &raws[index..index + chars],
                ));
                index += chars;
            }
            if i + 1 < total {
                out.push(whitespace::Run::from_raws(
                    "\n".to_string(),
                    &raws[index..=index],
                ));
                index += 1;
            }
        }
    }
    out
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
    // `hyphens: none` suppresses even these; `manual` uses only these.
    let from = items.len();
    let mut offset = base_offset;
    let mut first = true;
    // 語の字形をためる入れ物。区間の語で使い回し、項目には語の長さの写しを渡す。
    let mut word: Vec<Glyph> = Vec::new();
    let mut parts = text.split('\u{00ad}').peekable();
    while let Some(part) = parts.next() {
        let first_part = first;
        // `hyphens: none` のソフトハイフンは折り返す所ではない。`keep-all` の字の並びが、そこを
        // またいで続くように、直前の字形に印を付ける（前の run の末尾の字のこともある）。
        if !first && style.shape.hyphens == Hyphens::None {
            if let Some(g) = items.iter_mut().rev().find_map(Item::last_glyph_mut) {
                g.marks.set_before_soft_hyphen();
            }
        }
        if !first && style.shape.hyphens != Hyphens::None {
            let text = style.shape.hyphenate_character.as_deref().unwrap_or("-");
            if let Some(mut hyphen) = shaper.shape(text, size, false, style, 0).into_iter().next() {
                hyphen.annotation = true;
                hyphen.char_len = 0;
                hyphen.char_offset = u32::try_from(offset).unwrap_or(u32::MAX);
                items.push(Item::Hyphen {
                    glyph: hyphen,
                    active: false,
                });
            }
        }
        // 分ける位置で分けて整形した所の約物を、続けて整形したときと同じに詰める。
        let joint = (!first).then_some(items.len());
        first = false;
        let mut glyphs = shaper.shape(part, size, false, style, offset);
        if !style.shape.break_all {
            word_joins::mark_spaced_words(&mut glyphs, part, offset);
        }
        let len = part.chars().count();
        let source = WordSource {
            text: part,
            len,
            offset,
            soft_before: !first_part,
            soft_after: parts.peek().is_some(),
            hyphen: std::cell::OnceCell::new(),
            shared: std::cell::OnceCell::new(),
        };
        offset += len + 1; // +1 for the soft hyphen

        // 語に字が 1 つでもあるか。引用符や空白だけの並びは語にせず、1 字ずつの項目にして禁則の表で扱う。
        let mut has_letter = false;
        for g in glyphs {
            if style.shape.break_all {
                push_spaced(items, Item::Glyph(g), size, false, style.shape.autospace);
            } else if is_word_letter(g.ch) {
                has_letter = true;
                word.push(g);
            } else if is_word_joiner(g.ch) || (g.is_unseen() && g.ch != '\u{200b}') {
                // 見えない字は語を分けない（U+200B は折り返せる所なので、分ける）。
                word.push(g);
            } else {
                flush_word(
                    shaper,
                    &source,
                    &mut word,
                    &mut has_letter,
                    size,
                    style,
                    items,
                );
                push_spaced(items, Item::Glyph(g), size, false, style.shape.autospace);
            }
        }
        flush_word(
            shaper,
            &source,
            &mut word,
            &mut has_letter,
            size,
            style,
            items,
        );
        if let Some(joint) = joint {
            let trim = seams::Trim::of(style, false);
            seams::narrow(shaper, items, joint, trim, trim, false, || false);
        }
    }
    join_em_dash_pairs(items, from);
    if style.shape.keep_all {
        join_letter_units(items, from);
    }
}

/// 2 つ続く `—`（U+2014）は分離禁止（JLREQ）。間で折り返さず、両端揃えでも空けない。`――` などは
/// 行頭禁則で同じ扱いになる。U+2014 は行頭禁則にしない（`well—known` の折り返しを変えない）。
fn join_em_dash_pairs(items: &mut [Item], from: usize) {
    for i in from.max(1)..items.len() {
        if is_em_dash_pair(&items[i - 1], &items[i]) {
            if let Some(g) = items[i]
                .first_glyph_mut()
                .filter(|g| g.wrap != WordWrap::LineAnywhere)
            {
                g.joined = true;
            }
        }
    }
}

fn is_em_dash_pair(first: &Item, second: &Item) -> bool {
    let em_dash = '\u{2014}';
    first.last_glyph().is_some_and(|g| g.ch == em_dash)
        && second.first_glyph().is_some_and(|g| g.ch == em_dash)
}

/// `word-break: keep-all`: `from` から後ろの項目で、本文で続いている 2 つの字（字と数字）の間に、
/// 折り返さない印を付ける。空白と約物の後では折り返せる。
fn join_letter_units(items: &mut [Item], from: usize) {
    // 直前の字の項目の、末尾の字と、その字の範囲の終わりと、直後がソフトハイフンか。
    let end_of = |g: &Glyph| {
        let end = g.char_offset.saturating_add(u32::from(g.char_len));
        (g.ch, end, g.marks.before_soft_hyphen())
    };
    let mut previous = items[..from]
        .iter()
        .rev()
        .find(|i| !matches!(i, Item::Indent(_) | Item::Space(_)))
        .and_then(Item::last_glyph)
        .map(end_of);
    for item in &mut items[from..] {
        match item {
            Item::Indent(_) | Item::Space(_) => continue,
            // ハイフンで分ける所は、折り返せる。
            Item::Hyphen { .. } => {
                previous = None;
                continue;
            }
            _ => {}
        }
        if let Some(g) = item.first_glyph_mut() {
            if previous.is_some_and(|(ch, end, soft)| {
                (soft || g.char_offset == end)
                    && word_joins::is_letter_unit(ch)
                    && word_joins::is_letter_unit(g.ch)
            }) {
                g.joined = true;
            }
        }
        previous = item.last_glyph().map(end_of);
    }
}

thread_local! {
    /// [`keep_joined`] が使い回す、行の幅の入れ物。
    static WIDTHS: std::cell::Cell<Vec<f32>> = const { std::cell::Cell::new(Vec::new()) };
}

/// 長い行で大きくなった入れ物は持ち続けない。
fn keep_widths(widths: Vec<f32>) {
    if widths.capacity() <= word_runs::MAX_KEPT_CAPACITY {
        WIDTHS.set(widths);
    }
}

/// 行の字の全部が 1 まとまりの続きかの、調べた所までの覚え。行は足すだけなので、足した項目だけを
/// 調べる。行から項目を取り除いたら、作り直す。
#[derive(Default)]
struct ClusterRun {
    /// `line[..checked]` まで調べた。0 は、まだ字を見つけていない。
    checked: usize,
    /// 調べた所までは、1 まとまり。
    broken: bool,
}

impl ClusterRun {
    /// `item` が、行の字の全部と 1 まとまりの続きか。行より長いまとまりは、途中で分けずに行の外へ
    /// 出す（まとまりの長さには [`MAX_CLUSTER_GLYPHS`] の上限がある）。
    fn continues(&mut self, line: &[Item], item: &Item) -> bool {
        if self.checked == 0 {
            let Some(start) = line
                .iter()
                .position(|i| !matches!(i, Item::Indent(_) | Item::Space(_)))
            else {
                return false;
            };
            self.checked = start + 1;
        }
        while !self.broken && self.checked < line.len() {
            #[cfg(test)]
            CLUSTER_CHECK_WORK.with(|c| c.set(c.get() + 1));
            self.broken = !line[self.checked].attaches_to(&line[self.checked - 1]);
            self.checked += 1;
        }
        !self.broken && line.last().is_some_and(|last| item.attaches_to(last))
    }
}

/// 行の末尾と `carry`（空なら `next`）の頭の間が切れないときは、切ってよい所まで行の末尾を `carry` へ
/// 送る。行に切ってよい所が無い（並びが行より長い）ときは、字の範囲の境まで送る。
/// 送ったら真。
fn keep_joined(line: &mut Vec<Item>, carry: &mut Vec<Item>, next: &Item, max_len: f32) -> bool {
    let head = carry.first().unwrap_or(next);
    // 幅のある続きの字は、`joined` が無くても離さない。幅の無い記号は、ここでは見ない。
    let continues = head.advance() > 0.0 && line.last().is_some_and(|last| head.attaches_to(last));
    if !head.joined() && !continues {
        return false;
    }
    let blank = |i: &Item| matches!(i, Item::Indent(_) | Item::Space(_));
    let Some(first) = line.iter().position(|i| !blank(i)) else {
        return false;
    };
    let offset = head.first_glyph().map(|g| g.char_offset);
    // `widths[k]` は `line[..k]` の幅。候補ごとに頭から足し直さないために、先に作る。入れ物は
    // 使い回して、行ごとには確保しない。
    let mut widths = WIDTHS.take();
    widths.clear();
    widths.extend(std::iter::once(0.0).chain(line.iter().scan(0.0, |sum, i| {
        *sum += i.advance();
        Some(*sum)
    })));
    let mut split = None;
    for k in (first + 1..line.len()).rev() {
        // 切る所より後ろの、最初の字の項目が、直前と切れないか。
        let (joined, head_char) = match &line[k] {
            // ハイフンの前では切らない（切ると、ハイフンが次の行の頭に来る）。
            Item::Indent(_) | Item::Space(_) | Item::Hyphen { .. } => continue,
            item => (item.joined(), item.kinsoku_head_char()),
        };
        let space = matches!(&line[k], Item::Glyph(g) if g.ch == ' ');
        if !joined
            && !line[k].attaches_to(&line[k - 1])
            && !space
            && !head_char.is_some_and(head_prohibited)
            && !tail_char(&line[..k]).is_some_and(end_prohibited)
            && hyphen_fits(&line[k - 1], widths[k - 1], max_len)
        {
            split = Some(k);
            break;
        }
    }
    let split = split.or_else(|| {
        let mut k = line.len();
        let mut after = head;
        while k > first + 1
            && (after.first_glyph().map(|g| g.char_offset) == offset
                && line[k - 1].first_glyph().map(|g| g.char_offset) == offset
                || continues && after.attaches_to(&line[k - 1]))
        {
            k -= 1;
            after = &line[k];
        }
        (k < line.len() && !(continues && after.attaches_to(&line[k - 1]))).then_some(k)
    });
    let Some(split) = split else {
        keep_widths(widths);
        return false;
    };
    let mut moved = line.split_off(split);
    moved.append(carry);
    *carry = moved;
    // 字の範囲の境で切ったときは、ハイフンが収まるとは限らないので、ここでも幅を見る。
    let fits = line
        .last()
        .is_some_and(|last| hyphen_fits(last, widths[split - 1], max_len));
    keep_widths(widths);
    if let Some(Item::Hyphen { active, .. }) = line.last_mut() {
        *active = fits;
    }
    true
}

/// 行を `last` で終え、それがハイフンで分ける所なら、ハイフンを描いても行に収まるか。
/// `before` は `last` より前の幅。
fn hyphen_fits(last: &Item, before: f32, max_len: f32) -> bool {
    match last {
        Item::Hyphen { glyph, .. } => before + glyph.advance <= max_len,
        _ => true,
    }
}

/// 追い出しで行を切る所。後ろから見て、次の行の頭になる字が行頭に置け（`prohibited` でなく）、
/// 行の末尾になる字が行末に置ける、最初の所。行の最初の字より前では切らない。親の字に重ねる
/// 記号や分ける位置の印の前でも切らない。
fn push_out_point(line: &[Item], prohibited: fn(char) -> bool) -> Option<usize> {
    let blank = |i: &Item| matches!(i, Item::Indent(_) | Item::Space(_));
    let first = line.iter().position(|i| !blank(i))?;
    // 戻るのは行の半分まで。禁則の字が長く続くときに、行が極端に短くならないように。
    let reach = (line.len() / 2).max(PUSH_OUT_MIN_REACH);
    let from = (first + 1).max(line.len().saturating_sub(reach));
    (from..line.len()).rev().find(|&k| {
        !blank(&line[k])
            && !matches!(line[k], Item::Hyphen { .. })
            && !line[k].attaches_to(&line[k - 1])
            && !line[k].kinsoku_head_char().is_some_and(prohibited)
            && !line[first..k]
                .iter()
                .rev()
                .find(|i| !blank(i) && !i.is_unseen())
                .and_then(Item::kinsoku_tail_char)
                .is_some_and(end_prohibited)
    })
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

/// 語を取り出した、ソフトハイフンで区切った一続きの本文。
struct WordSource<'a> {
    text: &'a str,
    /// `text` の字の数。
    len: usize,
    /// `text` の頭の、章の本文の中の字の番号。
    offset: usize,
    /// 頭の前と末尾の後ろに、ソフトハイフンがあるか。
    soft_before: bool,
    soft_after: bool,
    /// 行末に描くハイフンの字形。語ごとに整形し直さないように、最初に使うときに作る。
    hyphen: std::cell::OnceCell<Option<Arc<Glyph>>>,
    /// `text` の字の写し。分ける候補の語があるときだけ作り、語ごとの [`WordSplit`] で分け合う。
    shared: std::cell::OnceCell<Arc<[char]>>,
}

impl WordSource<'_> {
    fn chars(&self) -> &Arc<[char]> {
        self.shared
            .get_or_init(|| self.text.chars().collect::<Vec<_>>().into())
    }
}

/// たまった語を項目にする。字が 1 つもない（引用符や空白だけの）並びは、字ごとの項目にする。
fn flush_word(
    shaper: &mut Shaper,
    source: &WordSource<'_>,
    word: &mut Vec<Glyph>,
    has_letter: &mut bool,
    size: f32,
    style: &RunStyle,
    items: &mut Vec<Item>,
) {
    if std::mem::take(has_letter) {
        let mut exact = Vec::with_capacity(word.len());
        exact.append(word);
        push_word(shaper, source, exact, size, style, items);
    } else {
        for g in word.drain(..) {
            push_spaced(items, Item::Glyph(g), size, false, style.shape.autospace);
        }
    }
}

/// 欧文の語を 1 つ項目にする。辞書の切れ目は、行があふれた所（[`LineBreaker`]）で初めて引き、
/// 断片と幅 0 の [`Item::Hyphen`] に割る。
fn push_word(
    shaper: &mut Shaper,
    source: &WordSource<'_>,
    word: Vec<Glyph>,
    size: f32,
    style: &RunStyle,
    items: &mut Vec<Item>,
) {
    let split = split_candidate(shaper, source, &word, style).and_then(|(lang, range)| {
        let hyphen = source
            .hyphen
            .get_or_init(|| shaper.hyphen(style, size, false))
            .clone()?;
        let first = word.first()?.char_offset as usize;
        let lead = (source.offset + range.start).checked_sub(first)?;
        Some(Arc::new(WordSplit {
            hyphen,
            chars: source.chars().clone(),
            lead: u32::try_from(lead).ok()?,
            range,
            lang,
            limits: style.shape.hyphenate_limit_chars,
            points: std::sync::OnceLock::new(),
            cache: Arc::clone(shaper.point_cache()),
        }))
    });
    #[cfg(test)]
    if let Some(split) = split.as_ref().filter(|_| word_runs::eager_for_test()) {
        split.points(&word);
    }
    push_spaced(
        items,
        Item::Sideways(word, split),
        size,
        false,
        style.shape.autospace,
    );
}

/// `word` が辞書で分ける候補なら、言語と、本文の字の中の範囲。
///
/// 語の前後の引用符や句読点は数えない。字でないもの（数字や `-` など）が中にある語
/// （[`word_points`]）と、ソフトハイフンに接する語（本が分ける所を決めた語の一部）は、分けない。
fn split_candidate(
    shaper: &Shaper,
    source: &WordSource<'_>,
    word: &[Glyph],
    style: &RunStyle,
) -> Option<(hyphenate::WordLang, Range<usize>)> {
    if style.shape.hyphens != Hyphens::Auto {
        return None;
    }
    let lang = style.shape.word_lang.or(shaper.word_lang())?;
    let patterns = shaper.dictionaries().of(lang)?;
    // 短い語は、字形の範囲を調べる前にやめる。
    if word.iter().map(|g| usize::from(g.char_len)).sum::<usize>()
        < style.shape.hyphenate_limit_chars.0
    {
        return None;
    }
    let at = |g: &Glyph| (g.char_offset as usize).checked_sub(source.offset);
    let start = word.iter().filter_map(at).min()?;
    let end = word
        .iter()
        .filter_map(|g| Some(at(g)? + usize::from(g.char_len)))
        .max()?;
    if (source.soft_before && start == 0) || (source.soft_after && end == source.len) {
        return None;
    }
    let chars = source.chars().get(start..end)?;
    if !patterns.may_split(chars) {
        return None;
    }
    Some((lang, start..end))
}

/// 語の字の並び（前後の引用符や句読点を含んでよい）を分けてよい所を、`chars` の中の番号で返す。
/// `-` でつないだ語は部分ごとに引く。ほかに字でないもの（数字など）がある部分は、分けない。
fn word_points(
    chars: &[char],
    lang: Option<hyphenate::WordLang>,
    dictionaries: &hyphenate::Dictionaries,
    (limit_word, limit_before, limit_after): (usize, usize, usize),
) -> Vec<usize> {
    use hyphenate::WordLang;
    let Some((lang, patterns)) = lang.and_then(|lang| Some((lang, dictionaries.of(lang)?))) else {
        return Vec::new();
    };
    let Some(lead) = chars.iter().position(|c| c.is_alphanumeric()) else {
        return Vec::new();
    };
    let trail = chars
        .iter()
        .rev()
        .take_while(|c| !c.is_alphanumeric())
        .count();
    let Some(mut core) = chars.get(lead..chars.len() - trail) else {
        return Vec::new();
    };
    // 英語の所有格の `’s` は落として引く（引用符は辞書の字に無い）。
    if let [head @ .., '\'' | '\u{2019}', 's' | 'S'] = core {
        if lang.is_english() || lang == WordLang::CJK {
            core = head;
        }
    }
    // 日本語・中国語・韓国語の中の欧文には、ASCII の語だけに英語の辞書を当てる。
    if core.len() < limit_word || (lang == WordLang::CJK && !core.iter().all(char::is_ascii)) {
        return Vec::new();
    }
    let mut points = Vec::new();
    let mut found = Vec::new();
    let mut start = lead;
    for part in core.split(|&c| matches!(c, '-' | '\u{2010}')) {
        found.clear();
        patterns.points(part, &mut found);
        found.retain(|&p| p >= limit_before && part.len() - p >= limit_after);
        points.extend(found.iter().map(|&p| p + start));
        start += part.len() + 1;
    }
    points
}

fn apply_text_transform<'a>(text: &'a str, style: &ComputedStyle) -> std::borrow::Cow<'a, str> {
    use crate::css::TextTransform;
    if style.small_caps {
        // Case conversion happens per-run in push_styled_text so
        // originally-lowercase letters can shrink; keep text as-is.
        return text.into();
    }
    match style.text_transform {
        TextTransform::None => text.into(),
        TextTransform::Uppercase => text.to_uppercase().into(),
        TextTransform::Lowercase => text.to_lowercase().into(),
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
            out.into()
        }
    }
}

/// `list-style-type` の下の、項目 1 つの印。`ordered` は、番号の付く一覧（`ol`）の項目か。
/// `number` は項目の番号。
fn list_marker(style: Option<&str>, ordered: bool, number: i64) -> String {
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
    let counted = |style: &str| crate::css::format_counter_named(number, style, None);
    let kana = |table: &str| {
        let count = table.chars().count() as i64;
        table
            .chars()
            .nth((number - 1).rem_euclid(count) as usize)
            .map_or_else(String::new, |c| format!("{c}、"))
    };
    // String markers and symbols() cycle through their glyphs.
    if let Some(raw) = style {
        let raw = raw.trim();
        if raw.starts_with(['"', '\'']) {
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
                return glyphs[(number - 1).rem_euclid(glyphs.len() as i64) as usize].clone();
            }
        }
    }
    match style {
        Some("none") => String::new(),
        Some("disc") => "•".to_string(),
        Some("circle") => "○".to_string(),
        Some("square") => "■".to_string(),
        Some(
            name @ ("decimal" | "decimal-leading-zero" | "lower-alpha" | "lower-latin"
            | "upper-alpha" | "upper-latin" | "lower-roman" | "upper-roman"),
        ) => format!("{}.", counted(name)),
        Some("cjk-ideographic") | Some("cjk-decimal") => match usize::try_from(number) {
            Ok(n) => format!("{}、", cjk(n)),
            Err(_) => format!("{number}、"),
        },
        Some("hiragana") => kana(
            "あいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほまみむめもやゆよらりるれろわをん",
        ),
        Some("katakana") => kana(
            "アイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワヲン",
        ),
        _ if ordered => format!("{number}."),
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

/// 章のページ全体の地の色。章の `html` と `body` の要素（クラス・ID・`style` 属性も含む）に当たる
/// 指定で決める。`html` に背景があればその色で、`body` の背景は `body` の箱に塗る。無ければ
/// `body` の背景がページ全体に広がる。
fn page_ground(
    blocks: &[Block],
    elems: &ElemTable,
    css: &StyleSheet,
    ctx: &ResolveContext,
) -> Option<Color> {
    // 段落が 1 つも無いページは、`body` の行から取る。
    let chain: Vec<&ElemRef> = blocks
        .first()
        .map(|block| block.elem)
        .or_else(|| elems.last_with_tag("body"))
        .map(|elem| elems.chain(elem).refs())
        .unwrap_or_default();
    let (bare_html, bare_body) = (ElemRef::new("html"), ElemRef::bare("body"));
    let html = chain.first().copied().unwrap_or(&bare_html);
    let body = chain
        .get(1)
        .copied()
        .filter(|e| e.tag == "body")
        .unwrap_or(&bare_body);
    let ground = css.resolve_path_refs(&[html], ctx);
    if has_background(&ground) {
        return ground.background_color.map(Color::from);
    }
    css.resolve_path_refs(&[html, body], ctx)
        .background_color
        .map(Color::from)
}

/// 紙の版面の `html` と `body` の様式。どちらにも `transform` が無ければ `None`。
fn sheet_roots(
    blocks: &[Block],
    elems: &ElemTable,
    css: &StyleSheet,
    ctx: &ResolveContext,
) -> Option<(ComputedStyle, ComputedStyle)> {
    let chain: Vec<&ElemRef> = blocks
        .first()
        .map(|block| block.elem)
        .or_else(|| elems.last_with_tag("body"))
        .map(|elem| elems.chain(elem).refs())
        .unwrap_or_default();
    let (bare_html, bare_body) = (ElemRef::new("html"), ElemRef::bare("body"));
    let html = chain.first().copied().unwrap_or(&bare_html);
    let body = chain
        .get(1)
        .copied()
        .filter(|e| e.tag == "body")
        .unwrap_or(&bare_body);
    let roots = (
        css.resolve_path_refs(&[html], ctx),
        css.resolve_path_refs(&[html, body], ctx),
    );
    (!roots.0.transform.is_empty() || !roots.1.transform.is_empty()).then_some(roots)
}

/// 紙の全体に `html` と `body` の `transform` を当てる。`html` の箱は紙、`body` の箱は余白の内側で、
/// 高さの指定が無ければ中身の下端まで。子の `transform` の外から、`body`、`html` の順に重ねる。
fn transform_sheet(
    pages: &mut [Page],
    settings: &LayoutSettings,
    (html, body): &(ComputedStyle, ComputedStyle),
) {
    let (width, height) = (settings.page_width, settings.page_height);
    for page in pages {
        let bottom = page
            .items
            .iter()
            .map(|item| {
                let bounds = item.bounds();
                bounds.y + bounds.height
            })
            .fold(body.margin_top, f32::max);
        let padding = body.padding_sides;
        let body_rect = (
            body.margin_left,
            body.margin_top,
            body.width
                .map_or(width - body.margin_left - body.margin_right, |w| {
                    w + padding[1] + padding[3]
                }),
            body.height
                .map_or(bottom - body.margin_top, |h| h + padding[0] + padding[2]),
        );
        let matrix = match (
            box_matrix(html, (0.0, 0.0, width, height)),
            box_matrix(body, body_rect),
        ) {
            (Some(outer), Some(inner)) => outer.then(inner),
            (Some(matrix), None) | (None, Some(matrix)) => matrix,
            (None, None) => continue,
        };
        for item in &mut page.items {
            // 描く側は項目の行列を、その項目の左上（字は字の欄の左上）を原点にして使う。
            let origin = match item {
                DisplayItem::Glyph(g) => (g.x, g.y),
                _ => {
                    let bounds = item.bounds();
                    (bounds.x, bounds.y)
                }
            };
            let local = rebase(matrix, (0.0, 0.0), origin);
            let composed = item
                .effects()
                .transform
                .map_or(local, |inner| local.then(inner));
            match item {
                DisplayItem::Glyph(g) => g.effects_mut().transform = Some(composed),
                DisplayItem::Image(i) => i.effects_mut().transform = Some(composed),
                DisplayItem::Rect(r) => r.effects_mut().transform = Some(composed),
            }
        }
        for link in &mut page.links {
            let local = rebase(matrix, (0.0, 0.0), (link.rect.x, link.rect.y));
            link.rect = transformed_bounds(link.rect, Some(local));
        }
    }
}

/// 背景の色に要素の `opacity` を掛ける。
fn faded(color: Option<[u8; 4]>, opacity: f32) -> Option<[u8; 4]> {
    color.map(|mut c| {
        c[3] = (f32::from(c[3]) * opacity.clamp(0.0, 1.0)) as u8;
        c
    })
}

/// 行を寄せる向き。右から左の横組みでは、行の始めが右の端になる（縦組みの列の始めは上のまま）。
fn line_align(style: &ComputedStyle, vertical: bool) -> TextAlign {
    if !style.direction_rtl {
        return style.text_align;
    }
    match style.text_align {
        TextAlign::Start if !vertical => TextAlign::End,
        TextAlign::End if !vertical => TextAlign::Start,
        TextAlign::Justify if !vertical => TextAlign::JustifyLastEnd,
        other => other,
    }
}

fn has_background(style: &ComputedStyle) -> bool {
    style.background_color.is_some()
        || style.background_gradient.is_some()
        || style.background_image.is_some()
}

/// `overflow` が `auto` か `scroll` の箱。紙のページはスクロールできないので、中身に合わせて伸ばす。
fn scrolls(style: &ComputedStyle) -> bool {
    let auto = |o: Overflow| matches!(o, Overflow::Auto | Overflow::Scroll);
    auto(style.overflow_x) || auto(style.overflow_y)
}

/// flex の項目を、中身に合わせて積む向きに伸ばせるようにする。決めた大きさは最低の大きさになる。
/// 割合とページ以上の大きさは使わず、`max-height`（縦書きは `max-width`）も見ない。
fn let_scroll_box_grow(content: &mut BoxContent, page: f32, vertical: bool) {
    let style = &mut content.style;
    if !scrolls(style) || matches!(style.position, Position::Absolute | Position::Fixed) {
        return;
    }
    content.grows = true;
    let (size, percent, max) = if vertical {
        (
            &mut style.width,
            style.width_is_percent,
            &mut style.max_width,
        )
    } else {
        (
            &mut style.height,
            style.height_is_percent,
            &mut style.max_height,
        )
    };
    if percent || size.is_some_and(|s| s >= page) {
        *size = None;
    }
    *max = None;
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
        // 既定の余白だけの `padding` は箱を作らず、行の字下げにする。箱の木が入ったら外す。
        || (!style.flags.ua_padding() && style.padding_sides.iter().any(|v| *v > 0.0))
        || !style.transform.is_empty()
        || style.clip_path.is_some()
        || !style.filter.is_empty()
        || !style.backdrop_filter.is_empty()
        || style.mask_gradient.is_some()
        || style.position != Position::Static
        || style.z_index != 0
        || style.mix_blend_mode.is_some()
        || style.overflow_x != Overflow::Visible
        || style.overflow_y != Overflow::Visible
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
    cache: &mut ImageCache,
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
            .and_then(|url| resolve_image_url(url, !style.images.as_stored(), book, cache)),
        style
            .mask_image
            .as_deref()
            .and_then(|url| resolve_image_url(url, !style.images.as_stored(), book, cache)),
    )
}

/// `border-radius` の角の半径（左上・右上・右下・左下）。
fn radii_of(style: &ComputedStyle) -> [f32; 4] {
    if style.border_radii.iter().any(|r| *r > 0.0) {
        style.border_radii
    } else {
        [style.border_radius; 4]
    }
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
    let radii = radii_of(style);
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
                gradient: style.background_gradient.as_deref().cloned(),
                shadow: style.box_shadow.clone(),
                transform,
                clip: style.clip_path.clone(),
                clip_center_px: style.clip_center_px,
                filter: style.filter.clone(),
                blend_mode: style.mix_blend_mode.and_then(BlendKeyword::mode),
                mask: style.mask_gradient.as_deref().cloned(),
                mask_image: mask_image.cloned(),
                backdrop_filter: style.backdrop_filter.clone(),
                ..DisplayEffects::default()
            }
            .into_arc(),
            z_index: style.z_index,
            mark: RectMark::Plain,
        }));
    }
    if let Some(img) = bg_image {
        // background-size / position / repeat tiling.
        let (iw, ih) = (img.width() as f32, img.height() as f32);
        let (mut tw, mut th) = match style.background_size {
            Some(BackgroundSize::Cover) => {
                let scale = (w / iw).max(h / ih);
                (iw * scale, ih * scale)
            }
            Some(BackgroundSize::Contain) => {
                let scale = (w / iw).min(h / ih);
                (iw * scale, ih * scale)
            }
            Some(BackgroundSize::Explicit { width, height }) => {
                match (width.map(|v| v.resolve(w)), height.map(|v| v.resolve(h))) {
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
        let position = style.background_position;
        let start_x = x + (w - tw) * position.fx + position.px;
        let start_y = y + (h - th) * position.fy + position.py;
        let repeat_x = matches!(
            style.background_repeat,
            BackgroundRepeat::Repeat
                | BackgroundRepeat::RepeatX
                | BackgroundRepeat::Space
                | BackgroundRepeat::Round
        );
        let repeat_y = matches!(
            style.background_repeat,
            BackgroundRepeat::Repeat
                | BackgroundRepeat::RepeatY
                | BackgroundRepeat::Space
                | BackgroundRepeat::Round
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
                items.push(DisplayItem::Image(
                    ImagePlacement {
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
                            blend_mode: style.background_blend_mode.and_then(BlendKeyword::mode),
                            mask: style.mask_gradient.as_deref().cloned(),
                            mask_image: mask_image.cloned(),
                            ..DisplayEffects::default()
                        }
                        .into_arc(),
                        z_index: style.z_index,
                    }
                    .with_image_rendering(style.images.rendering()),
                ));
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
                    style.border_image_repeat,
                    BorderImageRepeat::Repeat | BorderImageRepeat::Round | BorderImageRepeat::Space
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
                    items.push(DisplayItem::Image(
                        ImagePlacement {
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
                                link: None,
                                rendering: Default::default(),
                                chapter: None,
                            })),
                            intrinsic_width: img.width(),
                            intrinsic_height: img.height(),
                            corner_radius: 0.0,
                            effects: DisplayEffects {
                                transform: segment_transform(tx, ty),
                                clip: style.clip_path.clone(),
                                clip_center_px: style.clip_center_px,
                                filter: style.filter.clone(),
                                mask: style.mask_gradient.as_deref().cloned(),
                                mask_image: mask_image.cloned(),
                                ..DisplayEffects::default()
                            }
                            .into_arc(),
                            z_index: style.z_index,
                        }
                        .with_image_rendering(style.images.rendering()),
                    ));
                }
            }
        }
    }
    // Border sides (per-side width/colour/style; dashed/dotted
    // drawn as segments, double as two lines, groove/ridge/
    // inset/outset approximated solid).
    if border_image.is_none() {
        let sides = std::array::from_fn(|side| {
            let line = style.border_styles[side].unwrap_or(LineStyle::Solid);
            if style.border_widths[side] <= 0.0
                || matches!(line, LineStyle::None | LineStyle::Hidden)
            {
                return None;
            }
            let mut color = style.border_colors[side].unwrap_or(style.color);
            color[3] = (f32::from(color[3]) * style.opacity.clamp(0.0, 1.0)) as u8;
            Some((line, color))
        });
        let ring = round_border::Ring {
            size: (w, h),
            widths: style.border_widths,
            // `clip-path` のある箱は、そちらを保つため直角に引く。
            radii: if style.clip_path.is_none() {
                radii
            } else {
                [0.0; 4]
            },
            sides,
            may_clip: style.clip_path.is_none(),
        };
        for (piece, color) in ring.pieces() {
            let mut round = 0.0;
            let (rect, clip) = match piece {
                round_border::Piece::Rect((rx, ry, rw, rh)) => {
                    (Rect::new(rx, ry, rw, rh), style.clip_path.clone())
                }
                round_border::Piece::Dot((rx, ry, size)) => {
                    round = size / 2.0;
                    (Rect::new(rx, ry, size, size), style.clip_path.clone())
                }
                round_border::Piece::Polygon(points) => {
                    let Some((rect, clip)) = polygon_clip(&points) else {
                        continue;
                    };
                    (rect, Some(clip))
                }
                round_border::Piece::Clipped((rx, ry, rw, rh), points) => {
                    let rect = Rect::new(rx, ry, rw, rh);
                    (rect, Some(clip_within(rect, &points)))
                }
            };
            let (rx, ry) = (x + rect.x, y + rect.y);
            items.push(DisplayItem::Rect(RectPlacement {
                rect: Rect::new(rx, ry, rect.width, rect.height),
                color: color.into(),
                corner_radii: [round; 4],
                effects: DisplayEffects {
                    gradient: style.border_image_gradient.as_deref().cloned(),
                    transform: segment_transform(rx, ry),
                    clip,
                    filter: style.filter.clone(),
                    blend_mode: style.mix_blend_mode.and_then(BlendKeyword::mode),
                    mask: style.mask_gradient.as_deref().cloned(),
                    ..DisplayEffects::default()
                }
                .into_arc(),
                z_index: style.z_index,
                mark: RectMark::Plain,
            }));
        }
    }
    // Outline (outside the border box, offset).
    if style.outline_width > 0.0 && style.outline_style != Some(LineStyle::None) {
        let ow = style.outline_width;
        let off = style.outline_offset;
        let color = style.outline_color.unwrap_or(style.color);
        let line = style.outline_style.unwrap_or(LineStyle::Solid);
        // 枠と同じ形で、外へ広げた箱に引く。角の丸い箱は、弧に沿わせる。
        let grow = off + ow;
        let (ox, oy) = (x - grow, y - grow);
        let ring = round_border::Ring {
            size: (w + grow * 2.0, h + grow * 2.0),
            widths: [ow; 4],
            radii: radii.map(|r| if r > 0.0 { (r + grow).max(0.0) } else { 0.0 }),
            sides: [Some((line, color)); 4],
            may_clip: true,
        };
        for (piece, color) in ring.pieces() {
            let mut round = 0.0;
            let (rect, clip) = match piece {
                round_border::Piece::Rect((rx, ry, rw, rh)) => (Rect::new(rx, ry, rw, rh), None),
                round_border::Piece::Dot((rx, ry, size)) => {
                    round = size / 2.0;
                    (Rect::new(rx, ry, size, size), None)
                }
                round_border::Piece::Polygon(points) => {
                    let Some((rect, clip)) = polygon_clip(&points) else {
                        continue;
                    };
                    (rect, Some(clip))
                }
                round_border::Piece::Clipped((rx, ry, rw, rh), points) => {
                    let rect = Rect::new(rx, ry, rw, rh);
                    (rect, Some(clip_within(rect, &points)))
                }
            };
            let (rx, ry) = (ox + rect.x, oy + rect.y);
            let mut item =
                RectPlacement::new(Rect::new(rx, ry, rect.width, rect.height), color.into());
            item.corner_radii = [round; 4];
            item.effects_mut().transform = segment_transform(rx, ry);
            if let Some(clip) = clip {
                item.effects_mut().clip = Some(clip);
            }
            items.push(DisplayItem::Rect(item));
        }
    }
    items
}

/// 多角形を塗る四角と、その中で多角形に切り抜く形。寸法を変えても形が保たれるように、点は
/// 四角に対する割合で持つ。面積の無い多角形は `None`。
fn polygon_clip(points: &[(f32, f32)]) -> Option<(Rect, ClipPath)> {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for &(x, y) in points {
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
    }
    let (w, h) = (x1 - x0, y1 - y0);
    if !(w > 0.0 && h > 0.0) {
        return None;
    }
    let rect = Rect::new(x0, y0, w, h);
    Some((rect, clip_within(rect, points)))
}

/// `rect` を多角形で切り抜く形。点は `rect` の外にあってよい。
fn clip_within(rect: Rect, points: &[(f32, f32)]) -> ClipPath {
    let share = |v: f32, len: f32| ClipCoord {
        value: v / len * 100.0,
        percent: true,
    };
    ClipPath::Polygon(
        points
            .iter()
            .map(|&(x, y)| {
                (
                    share(x - rect.x, rect.width),
                    share(y - rect.y, rect.height),
                )
            })
            .collect(),
    )
}

/// 1 本の直線を、線の種類に合わせた片にする。`horizontal` は線の伸びる向き。`colors` は線の
/// 外側の半分と内側の半分の色で、`outer_last` は外側が座標の大きい方にあるか。
/// 破線と点線は区切り（幅 2px 以上の点線は丸い点）、二重線は 2 本、`groove`・`ridge` は
/// 半分ずつの 2 本にする。
fn line_parts(
    (x, y, w, h): (f32, f32, f32, f32),
    horizontal: bool,
    width: f32,
    style: LineStyle,
    [outer, inner]: [[u8; 4]; 2],
    outer_last: bool,
) -> Vec<(round_border::Piece, [u8; 4])> {
    use round_border::Piece;
    // 線の幅の中で、`from` の位置から `thick` の太さの帯。
    let strip = |from: f32, thick: f32| {
        if horizontal {
            (x, y + from, w, thick)
        } else {
            (x + from, y, thick, h)
        }
    };
    match style {
        LineStyle::Dashed | LineStyle::Dotted => {
            let len = if horizontal { w } else { h };
            round_border::dash_spans(len, width, style, false)
                .into_iter()
                .map(|(from, to)| {
                    let piece = if round_border::is_round_dotted(style, width) {
                        let at = (from + to - width) / 2.0;
                        if horizontal {
                            Piece::Dot((x + at, y, width))
                        } else {
                            Piece::Dot((x, y + at, width))
                        }
                    } else if horizontal {
                        Piece::Rect((x + from, y, to - from, h))
                    } else {
                        Piece::Rect((x, y + from, w, to - from))
                    };
                    (piece, outer)
                })
                .collect()
        }
        LineStyle::Double if width >= 3.0 => {
            let line = (width / 3.0).max(1.0);
            vec![
                (Piece::Rect(strip(0.0, line)), outer),
                (Piece::Rect(strip(width - line, line)), outer),
            ]
        }
        LineStyle::Groove | LineStyle::Ridge if width >= 2.0 => {
            let half = width / 2.0;
            let (first, last) = if outer_last {
                (inner, outer)
            } else {
                (outer, inner)
            };
            vec![
                (Piece::Rect(strip(0.0, half)), first),
                (Piece::Rect(strip(half, half)), last),
            ]
        }
        LineStyle::None | LineStyle::Hidden => Vec::new(),
        _ => vec![(Piece::Rect((x, y, w, h)), outer)],
    }
}

/// 丸い点の、四角の項目。
fn dot_rect(x: f32, y: f32, size: f32, color: [u8; 4]) -> RectPlacement {
    let mut rect = RectPlacement::new(Rect::new(x, y, size, size), color.into());
    rect.corner_radii = [size / 2.0; 4];
    rect
}

/// 区間の `OutOfFlow`。
fn out_of_flow_of(segment: &Segment) -> Option<&OutOfFlow> {
    match segment {
        Segment::Text { mark, .. } => match mark.as_deref() {
            Some(SegmentMark::OutOfFlow(oof)) => Some(oof),
            _ => None,
        },
        Segment::Image { out_of_flow, .. } => out_of_flow.as_deref(),
        Segment::PageBreak(..) => None,
    }
}

/// 流れから外して置ける区間か。表の行、flex・grid の項目、直交する書字方向の箱は、それぞれの
/// 組み方が流れの中で組む。
fn can_leave_the_flow(segment: &Segment, paper: bool) -> bool {
    match segment {
        Segment::Text {
            table_row,
            container,
            writing_override,
            ..
        } => !*table_row && container.is_none() && (paper || writing_override.is_none()),
        Segment::Image { container, .. } => container.is_none(),
        Segment::PageBreak(..) => false,
    }
}

/// `start` の区間から続く、同じ要素の区間の並びの終わりと、並びの全部を流れから外せるか。
/// 並びの中の改ページは並びに含め、外せないものとする。
fn out_of_flow_run(segments: &[Segment], start: usize, elem: ElemId, paper: bool) -> (usize, bool) {
    let same = |seg: &Segment| out_of_flow_of(seg).is_some_and(|o| o.elem == elem);
    let mut end = start;
    let mut movable = true;
    let mut at = start;
    while let Some(segment) = segments.get(at) {
        if same(segment) {
            movable &= at == end && can_leave_the_flow(segment, paper);
            end = at + 1;
        } else if !matches!(segment, Segment::PageBreak(..)) {
            break;
        }
        at += 1;
    }
    (end, movable)
}

/// `::first-line` の計算済みのスタイルに、塗りと線の指定はこの擬似要素が変えた分だけを残す。
/// 継いだだけの指定は、字が持つ指定のままにする。色を上書きする設定では残さない。
fn declared_first_line(
    mut style: ComputedStyle,
    block: &ComputedStyle,
    settings: &LayoutSettings,
) -> ComputedStyle {
    let overridden = settings.override_css_color && settings.text_color.is_some();
    let mut own = style.text_paint();
    let base = block.text_paint();
    style.text_paint = (!overridden && own != base).then(|| {
        own.base = Some(crate::css::PaintBase {
            fill: base.fill,
            width: base.width,
            color: base.color,
            stroke_first: base.stroke_first,
        });
        Arc::new(own)
    });
    style
}

/// `opacity` と `visibility` が下げた量を、色の濃さに掛ける。
fn faded_color(mut color: [u8; 4], faded: u8) -> [u8; 4] {
    color[3] = (u16::from(color[3]) * u16::from(255 - faded) / 255) as u8;
    color
}

fn stroke_order(below: bool) -> StrokeOrder {
    if below {
        StrokeOrder::BelowFill
    } else {
        StrokeOrder::AboveFill
    }
}

/// 字の線が、ブロックの指定 `base` を継いだままのものか。そうでなければ、中の要素が自分で
/// 書いた指定なので、`::first-line` は上書きしない。
fn inherits_stroke(g: &GlyphPlacement, base: &crate::css::PaintBase) -> bool {
    let effects = g.effects();
    let width = base.width.min(g.font_size);
    let color = base
        .color
        .map(|color| faded_color(color, effects.paint_faded));
    let expected = width > 0.0 && color.is_none_or(|color| color[3] > 0);
    match effects.stroke {
        None => !expected,
        Some(stroke) => {
            expected
                && stroke.width == width
                && stroke.order == stroke_order(base.stroke_first)
                && match color {
                    Some(color) => stroke.color == color.into(),
                    None => effects.paint_marks & PaintMarks::CURRENT_STROKE != 0,
                }
        }
    }
}

/// `::first-line` の色と太さを、1 行目の字に当てる。下線などの飾りは、字を置くときに
/// 字の指定から描くので、ここでは変えない。
fn apply_first_line(items: &mut [DisplayItem], style: &ComputedStyle) {
    // `::first-line` 自体が塗りや線を書いたときだけ入っている（`declared_first_line`）。
    let declared = style.text_paint.as_deref();
    // 同じ装飾を持つ字は、直した後の装飾も分け合う。
    let mut shared: Option<(Arc<DisplayEffects>, Option<TextStroke>, Arc<DisplayEffects>)> = None;
    for item in items {
        if let DisplayItem::Glyph(g) = item {
            let marks = g.effects().paint_marks;
            let faded = g.effects().paint_faded;
            let base = declared.and_then(|paint| paint.base);
            // 線は、塗りを変える前の字の装飾で調べる。
            let replaced = declared.filter(|_| base.is_some_and(|base| inherits_stroke(g, &base)));
            if let Some(fill) = declared.and_then(|p| p.fill) {
                let own = marks & PaintMarks::OWN_FILL != 0
                    && !base
                        .and_then(|base| base.fill)
                        .is_some_and(|fill| g.color == faded_color(fill, faded).into());
                if !own {
                    g.color = faded_color(fill, faded).into();
                }
            } else if style.color_set && marks & PaintMarks::OWN_FILL == 0 {
                g.color = faded_color(style.color, faded).into();
            }
            let stroke = if let Some(paint) = replaced {
                let color = faded_color(paint.color.unwrap_or(style.color), faded);
                (paint.width > 0.0 && color[3] > 0).then(|| {
                    TextStroke::new(paint.width.min(g.font_size), color.into())
                        .with_order(stroke_order(paint.stroke_first))
                })
            } else if style.color_set && marks & PaintMarks::CURRENT_STROKE != 0 {
                let color = faded_color(style.color, faded);
                g.effects()
                    .stroke
                    .filter(|_| color[3] > 0)
                    .map(|mut stroke| {
                        stroke.color = color.into();
                        stroke
                    })
            } else {
                g.effects().stroke
            };
            if g.effects().stroke != stroke {
                match (&g.effects, &shared) {
                    (Some(from), Some((seen, line, to)))
                        if Arc::ptr_eq(from, seen) && *line == stroke =>
                    {
                        g.effects = Some(to.clone());
                    }
                    (Some(from), _) => {
                        let from = from.clone();
                        g.effects_mut().stroke = stroke;
                        shared = g.effects.clone().map(|to| (from, stroke, to));
                    }
                    (None, _) => g.effects_mut().stroke = stroke,
                }
            }
            if style.font_weight > 400 {
                g.weight = FontWeight(style.font_weight);
            }
        }
    }
}

/// `::first-line` のための控え（[`PaintMarks`] と濃さ）を、組み終えたページから消す。
fn drop_paint_marks(pages: &mut [Page]) {
    let mut shared: Option<(Arc<DisplayEffects>, Option<Arc<DisplayEffects>>)> = None;
    for item in pages.iter_mut().flat_map(|page| &mut page.items) {
        let DisplayItem::Glyph(g) = item else {
            continue;
        };
        let Some(from) = &g.effects else {
            continue;
        };
        if from.paint_marks == 0 && from.paint_faded == 0 {
            continue;
        }
        if let Some((seen, to)) = &shared {
            if Arc::ptr_eq(from, seen) {
                g.effects = to.clone();
                continue;
            }
        }
        let from = from.clone();
        let mut cleared = DisplayEffects::clone(&from);
        cleared.paint_marks = 0;
        cleared.paint_faded = 0;
        let to = cleared.into_arc();
        g.effects = to.clone();
        shared = Some((from, to));
    }
}

/// 紙の版面の `line-height: normal`。字体の寸法は読まずに、この値にする。
const NORMAL_LINE_HEIGHT: f32 = 1.2;

/// 紙の版面で、行の積む向きの長さの代わりにする値。改ページが起きない長さにする。
const PAPER_FLOW: f32 = 1_000_000.0;

/// SVG を描いた絵 1 枚を、中の画像の並びに替える。元の解像度で復号し、本の中の名前を残す。
/// 切り抜いた絵と、復号できない画像のある SVG は、絵 1 枚のままにする。
#[cfg(feature = "svg")]
fn open_svg_pictures(pages: &mut [Page], opened: &[(crate::ImageId, Vec<SvgPicture>)]) {
    let mut decoded: HashMap<*const Vec<u8>, Option<ImageHandle>> = HashMap::new();
    for page in pages.iter_mut().filter(|_| !opened.is_empty()) {
        let items = std::mem::take(&mut page.items);
        for item in items {
            let DisplayItem::Image(placed) = &item else {
                page.items.push(item);
                continue;
            };
            let pictures = opened
                .iter()
                .find(|(id, _)| *id == placed.image.id())
                .filter(|_| placed.meta.as_ref().is_none_or(|m| m.crop.is_none()));
            let parts: Option<Vec<DisplayItem>> = pictures.and_then(|(_, pictures)| {
                pictures
                    .iter()
                    .map(|picture| {
                        let image = decoded
                            .entry(Arc::as_ptr(&picture.bytes))
                            .or_insert_with(|| {
                                let bytes = Arc::from(picture.bytes.as_slice());
                                image_handle(bytes, picture.href.as_deref(), true, None).ok()
                            })
                            .clone()?;
                        let mut part = placed.clone();
                        let [x, y, w, h] = picture.frac;
                        part.rect = Rect::new(
                            placed.rect.x + x * placed.rect.width,
                            placed.rect.y + y * placed.rect.height,
                            w * placed.rect.width,
                            h * placed.rect.height,
                        );
                        part.intrinsic_width = image.width();
                        part.intrinsic_height = image.height();
                        part.image = image;
                        let meta = part.meta.get_or_insert_with(Default::default);
                        meta.href.clone_from(&picture.href);
                        Some(DisplayItem::Image(part))
                    })
                    .collect()
            });
            match parts {
                Some(parts) => page.items.extend(parts),
                None => page.items.push(item),
            }
        }
    }
}

/// 流れから外した箱を置くときに使う、ページと本文の寸法。
struct PageBox {
    geo: PageGeometry,
    text_w: f32,
    text_h: f32,
    /// 流れの次の行を置く所（行の積む向きの、本文の頭からの量）。
    cursor: f32,
    /// 紙の版面の `body` の余白。
    body: f32,
    vertical: bool,
    pitch: f32,
    /// 紙の版面の紙の幅と高さ。行はこの長さまで作る（基準の箱からははみ出してよい）。
    sheet: (f32, f32),
}

/// 箱の中の 1 区間。`inner` はその要素の中の要素の箱の飾り。
enum OutPart<'a> {
    Lines {
        lines: Vec<Line>,
        inner: Option<&'a ComputedStyle>,
        /// 行の頭の字下げ（`margin-inline-start`）。
        indent: f32,
        first_line: Option<&'a ComputedStyle>,
        before: f32,
        after: f32,
    },
    Image {
        fit: ImageFit,
        segment: &'a Segment,
    },
}

/// `position: absolute`・`fixed` の要素を、流れを進めずに、ページを基準に置く。ページに収まらない
/// ときは何も置かずに `None` を返すので、呼んだ側が流れの中に置く。置けたら章の番号を返す。
#[allow(clippy::too_many_arguments)]
fn lay_out_of_flow(
    page: &mut Page,
    group: &[Segment],
    oof: &OutOfFlow,
    place: &PageBox,
    book: &Book,
    bg_cache: &mut ImageCache,
    shared: &RunShared,
    starts: &FlowStarts,
) -> Option<(usize, f32, usize)> {
    // 基準を作る祖先があれば、その矩形の中の座標で組んでから、紙へ移して変形を掛ける。
    if !oof.ancestors.is_empty() {
        let base = containing_base(&oof.ancestors, place, starts)?;
        let [top, right, bottom, left] = oof.style.inset;
        // 流れに沿って決まる位置は、流れに何も置いていない紙の頭でだけ分かる。
        let placed_by_inset = if place.vertical {
            left.is_some() || right.is_some()
        } else {
            top.is_some() || bottom.is_some()
        };
        let anchored = if placed_by_inset {
            base.containing_anchored
        } else {
            base.flow_anchored
        };
        if !anchored && place.cursor > place.body + 0.5 {
            return None;
        }
        let containing = base.containing;
        if top.is_none() && bottom.is_some() && containing.height.is_none() {
            return None;
        }
        let height = containing.height.unwrap_or(place.geo.height);
        let inner = PageBox {
            geo: PageGeometry {
                width: containing.width,
                height,
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
                left: 0.0,
            },
            text_w: containing.width,
            text_h: height,
            cursor: 0.0,
            body: 0.0,
            vertical: place.vertical,
            pitch: place.pitch,
            sheet: place.sheet,
        };
        let from = PlacedFrom::now(page);
        let own = OutOfFlow {
            elem: oof.elem,
            style: std::sync::Arc::clone(&oof.style),
            inner_box: oof.inner_box,
            image: oof.image,
            ancestors: Default::default(),
            flow: oof.flow,
            stack: Default::default(),
            row: oof.row.clone(),
        };
        let placed = lay_out_of_flow(page, group, &own, &inner, book, bg_cache, shared, starts)?;
        // 位置の指定が無い向きは、基準の箱でなく、親の中身の箱から置く。
        let dx = if left.is_none() && right.is_none() {
            base.flow.x
        } else {
            containing.x
        };
        let dy = if top.is_none() && bottom.is_none() {
            base.flow.y
        } else {
            containing.y
        };
        for item in &mut page.items[from.items..] {
            item.translate(dx, dy);
        }
        for link in &mut page.links[from.links..] {
            link.rect.x += dx;
            link.rect.y += dy;
        }
        fade(&mut page.items[from.items..], base.opacity);
        for (style, rect) in base.transforms.iter().rev() {
            paint_glyphs(&mut page.items[from.items..], style, *rect, false);
            transform_boxes(&mut page.items[from.items..], style, *rect);
        }
        return Some(placed);
    }
    // 静的な位置はページの向きで、中の行は箱の向きで決める。
    let page_vertical = place.vertical;
    let vertical = group
        .iter()
        .find_map(|segment| match segment {
            Segment::Text {
                writing_override, ..
            } => *writing_override,
            _ => None,
        })
        .filter(|_| shared.paper)
        .unwrap_or(page_vertical);
    let st = &*oof.style;
    let (is, ie, cs, ce) = if oof.image {
        (0.0, 0.0, 0.0, 0.0)
    } else {
        box_insets(st, vertical)
    };
    let explicit = |value: Option<f32>, pads: f32| {
        value.map(|v| {
            if st.box_sizing == BoxSizing::BorderBox {
                v
            } else {
                v + pads
            }
        })
    };
    let [top, right, bottom, left] = st.inset;
    // 画像の飾りは画像の表示項目が持つので、余白もそちらの大きさだけを使う。
    let (margin_top, margin_right, margin_bottom, margin_left) = (
        st.margin_top,
        st.margin_right,
        st.margin_bottom,
        st.margin_left,
    );
    // 紙の版面の流れの中の箱は、`body` の余白の内側に置き、幅はそこを埋める。
    let flowing = oof.flow != BoxFlow::Out;
    let inset = if flowing { place.body } else { 0.0 };
    // 行に沿う向きの大きさ。指定が無ければ、本文の長さから位置の指定を引いた残り。
    let (inline_css, inline_room, inline_page) = if vertical {
        let used = top.unwrap_or(0.0) + bottom.unwrap_or(0.0) + margin_top + margin_bottom;
        (
            st.height,
            place.text_h - used - inset * 2.0,
            place.geo.height,
        )
    } else {
        let used = left.unwrap_or(0.0) + right.unwrap_or(0.0) + margin_left + margin_right;
        (st.width, place.text_w - used - inset * 2.0, place.geo.width)
    };
    let images_only = group.iter().all(|s| matches!(s, Segment::Image { .. }));
    let inline = explicit(inline_css, is + ie)
        .unwrap_or(inline_room)
        .max(10.0)
        // 紙の版面では、指定した大きさは基準の箱からはみ出してよい。
        .min(if shared.paper && inline_css.is_some() {
            f32::MAX
        } else {
            inline_page
        });
    let content = (inline - is - ie).max(10.0);

    let mut parts = Vec::new();
    let mut used = 0.0f32;
    let mut pending_after = 0.0f32;
    let mut chapter_index = None;
    // 積む向きにページより長くなったら、ページには置けないので、残りの行は作らない。
    // 紙の版面は、基準の箱でなく紙の長さまで作る。
    let limit_size = if shared.paper {
        place.sheet
    } else {
        (place.geo.width, place.geo.height)
    };
    let limit = if vertical { limit_size.0 } else { limit_size.1 };
    // 折り返した行が無ければ、箱は最も長い行に縮められる。
    let mut wrapped = false;
    let mut natural = 0.0f32;
    for segment in group {
        match segment {
            Segment::Text {
                items,
                align,
                chapter,
                block_before,
                block_after,
                box_style,
                break_style,
                hanging,
                trailing,
                first_line,
                height,
                ..
            } => {
                chapter_index.get_or_insert(*chapter);
                let inner = box_style.as_deref().filter(|_| oof.inner_box);
                let (inner_is, inner_ie, inner_cs, inner_ce) = inner
                    .map(|st| box_insets(st, vertical))
                    .unwrap_or((0.0, 0.0, 0.0, 0.0));
                let indent = *hanging;
                let len = (content - inner_is - inner_ie - indent - *trailing).max(10.0);
                let before = if parts.is_empty() {
                    0.0
                } else {
                    pending_after + *block_before
                };
                pending_after = *block_after;
                used += before + inner_cs + inner_ce;
                let mut breaker = LineBreaker::with_style(
                    items,
                    *align,
                    break_style,
                    Strut::boxed(place.pitch, *height, vertical),
                );
                breaker.shared = Some(shared);
                let mut lines = Vec::new();
                while let Some(line) = breaker.next_line(len) {
                    #[cfg(test)]
                    OUT_OF_FLOW_LINES.with(|w| w.set(w.get() + 1));
                    used += line_advance(&line, Strut::boxed(place.pitch, *height, vertical));
                    if used > limit {
                        if shared.paper {
                            break;
                        }
                        return None;
                    }
                    lines.push(line);
                }
                // `text-wrap: balance` などは、行の数がページに収まる長さのときだけ組み直す。
                if break_style.wrap != TextWrap::Wrap {
                    let strut = Strut::boxed(place.pitch, *height, vertical);
                    lines =
                        break_lines_styled(items, *align, len, break_style, Some(shared), strut);
                }
                if !vertical {
                    let rows = fit_rows(&lines, |l| {
                        line_advance(l, Strut::boxed(place.pitch, *height, vertical))
                    });
                    used += rows.iter().map(|(_, fit)| fit.extra).sum::<f32>();
                    if used > limit {
                        return None;
                    }
                }
                for line in &lines {
                    wrapped |= !line.ends_paragraph;
                    let advance: f32 = line.items.iter().map(Item::advance).sum();
                    natural = natural.max(advance + inner_is + inner_ie + indent + *trailing);
                }
                parts.push(OutPart::Lines {
                    lines,
                    inner,
                    indent,
                    first_line: first_line.as_deref(),
                    before,
                    after: inner_ce,
                });
            }
            Segment::Image {
                image,
                chapter,
                width,
                height,
                style,
                object_fit,
                object_position,
                ..
            } => {
                chapter_index.get_or_insert(*chapter);
                let (max_w, max_h) = if vertical {
                    (place.text_w, content)
                } else {
                    (content, place.text_h)
                };
                let fit = image_fit(
                    image,
                    *width,
                    *height,
                    style.as_deref(),
                    *object_fit,
                    *object_position,
                    max_w,
                    max_h,
                );
                used += pending_after + if vertical { fit.w } else { fit.h };
                pending_after = 0.0;
                natural = natural.max(if vertical { fit.h } else { fit.w });
                if used > limit && !shared.paper {
                    return None;
                }
                parts.push(OutPart::Image { fit, segment });
            }
            Segment::PageBreak(..) => {}
        }
    }
    // 指定が無い大きさは中身に合わせて縮める（`right` や `bottom` で端に寄るように）。両側の
    // 位置の指定があれば、その間いっぱいにする。画像は自分の大きさを持つので、いつも縮む。
    let both = if vertical {
        top.is_some() && bottom.is_some()
    } else {
        left.is_some() && right.is_some()
    };
    let shrink = inline_css.is_none() && !flowing && (images_only || (!both && !wrapped));
    let (inline, content) = if shrink {
        // 紙のページでは、折り返せない行の箱は CSS のとおり行の長さになる。残りの幅に
        // 合わせて縮めると、右端から置いて translate で戻す箱が紙の外に残る。
        let inline = if shared.paper {
            natural + is + ie
        } else {
            (natural + is + ie).min(inline)
        };
        (inline, (inline - is - ie).max(0.0))
    } else {
        (inline, content)
    };
    let cross_css = if vertical { st.width } else { st.height };
    // 紙の版面の位置指定は、両側の位置があれば、積む向きもその間いっぱいにする。
    let stretched = shared.paper && !images_only && st.position != Position::Static && {
        if vertical {
            left.is_some() && right.is_some()
        } else {
            top.is_some() && bottom.is_some()
        }
    };
    let stretch = stretched.then(|| {
        let (space, start, end) = if vertical {
            (place.geo.width, left, right)
        } else {
            (place.geo.height, top, bottom)
        };
        let margins = if vertical {
            margin_left + margin_right
        } else {
            margin_top + margin_bottom
        };
        (space - start.unwrap_or(0.0) - end.unwrap_or(0.0) - margins).max(0.0)
    });
    let cross = explicit(cross_css, cs + ce)
        .or(stretch)
        .unwrap_or(used + cs + ce)
        .max(1.0);
    let (box_w, box_h) = if vertical {
        (cross, inline)
    } else {
        (inline, cross)
    };
    // 紙の版面の `margin: 0 auto` は、空きを左右に分ける。
    let centered = shared.paper && !vertical && margins_auto(st) && st.width.is_some();
    let x0 = match (left, right) {
        (Some(left), Some(right)) if centered => {
            place.geo.left + left + (place.geo.content_width() - left - right - box_w) / 2.0
        }
        (Some(left), _) => place.geo.left + left + margin_left,
        (None, Some(right)) => place.geo.width - place.geo.right - right - margin_right - box_w,
        _ if page_vertical => {
            place.geo.width - place.geo.right - place.cursor - margin_right - box_w
        }
        _ => place.geo.left + inset + margin_left,
    };
    let y0 = match (top, bottom) {
        (Some(top), _) => place.geo.top + top + margin_top,
        (None, Some(bottom)) => {
            place.geo.height - place.geo.bottom - bottom - margin_bottom - box_h
        }
        _ if page_vertical => place.geo.top + margin_top,
        _ => place.geo.top + place.cursor + margin_top,
    };
    // 中身がページの外に出る箱は、字を失わないように流れに任せる。紙の版面では、外の字は
    // CSS のとおり見えないので、置いたまま紙で切る（画面の外へ字を隠す指定がそのまま効く）。
    let content_cross = used + cs + ce;
    let (over_w, over_h) = if vertical {
        (box_w.max(content_cross), box_h)
    } else {
        (box_w, box_h.max(content_cross))
    };
    let outside = |lo: f32, len: f32, page: f32| lo < -0.5 || lo + len > page + 0.5;
    let x_lo = if vertical { x0 + box_w - over_w } else { x0 };
    if !shared.paper
        && (outside(x_lo, over_w, place.geo.width) || outside(y0, over_h, place.geo.height))
    {
        return None;
    }

    let whole = PlacedFrom::now(page);
    let mut decor = 0;
    if !oof.image {
        let rects = block_box_items(
            Some(st),
            None,
            (x0, y0, x0 + box_w, y0 + box_h),
            book,
            bg_cache,
        );
        decor = rects.len();
        page.items.extend(rects);
    }
    let mut at = cs;
    // 区間ごとの項目の範囲と、中の要素の箱があるか。画像は `None`。
    let mut ranges = Vec::new();
    for part in parts {
        let start = page.items.len();
        let inner_range = match &part {
            OutPart::Lines { inner, .. } => Some(inner.is_some()),
            OutPart::Image { .. } => None,
        };
        match part {
            OutPart::Lines {
                lines,
                inner,
                indent,
                first_line,
                before,
                after,
            } => {
                at += before;
                let placed_from = PlacedFrom::now(page);
                let (inner_is, inner_ie, inner_cs, _) = inner
                    .map(|st| box_insets(st, vertical))
                    .unwrap_or((0.0, 0.0, 0.0, 0.0));
                let part_start = at;
                at += inner_cs;
                let len = (content - inner_is - inner_ie - indent).max(0.0);
                let head = is + inner_is + indent;
                let rows = fit_rows(&lines, |l| {
                    line_advance(l, Strut::new(place.pitch, vertical))
                });
                for (number, (line, (advance, fit))) in lines.iter().zip(rows).enumerate() {
                    let from = page.items.len();
                    if vertical {
                        let x_center = x0 + box_w - at - advance / 2.0;
                        emit_column(page, line, x_center, y0 + head, advance, len);
                    } else {
                        emit_row(page, line, y0 + at, x0 + head, advance, fit, len);
                        at += fit.extra;
                    }
                    if let (0, Some(style)) = (number, first_line) {
                        apply_first_line(&mut page.items[from..], style);
                    }
                    at += advance;
                }
                at += after;
                if let Some(inner) = inner {
                    let (a0, b0, a1, b1) = if vertical {
                        (
                            x0 + box_w - at,
                            y0 + is,
                            x0 + box_w - part_start,
                            y0 + is + content,
                        )
                    } else {
                        (x0 + is, y0 + part_start, x0 + is + content, y0 + at)
                    };
                    let rects =
                        block_box_items(Some(inner), None, (a0, b0, a1, b1), book, bg_cache);
                    let count = rects.len();
                    insert_behind(page, placed_from, rects);
                    apply_block_paint(
                        &mut page.items[placed_from.items + count..],
                        inner,
                        a0,
                        b0,
                        a1 - a0,
                        b1 - b0,
                    );
                    stack_links(&mut page.links[placed_from.links..], inner.z_index);
                    if matches!(inner.position, Position::Relative | Position::Sticky) {
                        let dx = inner.inset[3].unwrap_or_else(|| -inner.inset[1].unwrap_or(0.0));
                        let dy = inner.inset[0].unwrap_or_else(|| -inner.inset[2].unwrap_or(0.0));
                        shift_placed(page, placed_from, dx, dy, inner.z_index);
                    }
                }
            }
            OutPart::Image { fit, segment } => {
                let Segment::Image {
                    image,
                    href,
                    alt,
                    link,
                    style,
                    ..
                } = segment
                else {
                    continue;
                };
                let (x, y) = if vertical {
                    (x0 + box_w - at - fit.w, y0 + is)
                } else {
                    (x0 + is, y0 + at)
                };
                page.items.extend(image_item(
                    image,
                    Rect {
                        x: x + fit.dx,
                        y: y + fit.dy,
                        width: fit.w,
                        height: fit.h,
                    },
                    href,
                    alt,
                    fit.crop,
                    link,
                    style.as_deref(),
                ));
                at += if vertical { fit.w } else { fit.h };
            }
        }
        ranges.push((start..page.items.len(), inner_range));
    }
    if !oof.image {
        for (range, inner) in ranges {
            let items = &mut page.items[range];
            // 中の箱を当てた字は、同じ `transform` を持っていても、外の箱の分を重ねる。
            let nested = inner == Some(true);
            paint_glyphs(items, st, (x0, y0, box_w, box_h), !nested);
            // 画像と中の箱の背景にも、外の箱の `transform` を掛ける。
            transform_boxes(items, st, (x0, y0, box_w, box_h));
        }
    }
    stack_links(&mut page.links[whole.links..], st.z_index);
    // 流れの中の静的な箱は、位置指定の箱より前に描かない。
    // ただし、中身の無い `opacity`・`transform` の箱は、`z-index` が 0 の位置指定の箱と同じ順位。
    let lifted =
        matches!(oof.flow, BoxFlow::Advance(_)) && (st.opacity < 1.0 || !st.transform.is_empty());
    // 中身が流れにある要素の飾りは、位置指定でも持ち上げない（中身の字を隠さない）。
    if oof.flow != BoxFlow::Over && (!flowing || st.position != Position::Static) {
        paint_as_positioned(page, whole, st.z_index);
    } else if lifted {
        paint_as_positioned(page, whole, 0);
    }
    let advance = match oof.flow {
        BoxFlow::Advance(margins) => margins + if vertical { box_w } else { box_h },
        BoxFlow::Out | BoxFlow::Over => 0.0,
    };
    chapter_index.map(|chapter| (chapter, advance, decor))
}

/// 画像を描く大きさと、`object-fit` で切り抜く所・寄せる量。
struct ImageFit {
    w: f32,
    h: f32,
    crop: Option<Rect>,
    dx: f32,
    dy: f32,
}

/// CSS の寸法があればそれを、無ければ元の寸法を（`max_w`・`max_h` に収まるように縮めて）使う。
#[allow(clippy::too_many_arguments)]
fn image_fit(
    img: &ImageHandle,
    width: Option<f32>,
    height: Option<f32>,
    style: Option<&ComputedStyle>,
    object_fit: Option<ObjectFit>,
    object_position: BoxPosition,
    max_w: f32,
    max_h: f32,
) -> ImageFit {
    let (iw, ih) = (img.width() as f32, img.height() as f32);
    // Display size: CSS size wins, else intrinsic capped
    // to the text area (never upscale raster images).
    let (mut w, mut h) = match (width, height) {
        (Some(w), Some(h)) => (w, h),
        (Some(w), None) => (w, ih * w / iw),
        (None, Some(h)) => (iw * h / ih, h),
        (None, None) => {
            let scale = (max_w / iw).min(max_h / ih).min(1.0);
            (iw * scale, ih * scale)
        }
    };
    if let Some(ratio) = style.and_then(|st| st.aspect_ratio) {
        if ratio > 0.0 {
            if width.is_some() && height.is_none() {
                h = w / ratio;
            } else if height.is_some() && width.is_none() {
                w = h * ratio;
            }
        }
    }
    // 片方を比から出したときと、両方が HTML の属性のときは、ページに収めるのに比を保って縮める。
    // CSS で両方を決めた箱は、はみ出す辺だけを切り詰める。
    if width.is_none()
        || height.is_none()
        || style.is_some_and(|st| st.flags.size_from_attributes())
    {
        let scale = (max_w / w).min(max_h / h).min(1.0);
        w *= scale;
        h *= scale;
    } else {
        w = w.min(max_w);
        h = h.min(max_h);
    }
    // object-fit: with a definite box (both CSS
    // dimensions), cover/none crop the source,
    // contain/scale-down letterbox inside the box,
    // fill stretches (the default drawing).
    let mut crop: Option<Rect> = None;
    let mut fit_dx = 0.0f32;
    let mut fit_dy = 0.0f32;
    if width.is_some() && height.is_some() {
        match object_fit {
            Some(ObjectFit::Cover) => {
                let scale = (w / iw).max(h / ih);
                let cw = w / scale;
                let ch = h / scale;
                // 長さの分は、置いた大きさの px なので、元の画像の画素に直す。
                crop = Some(Rect {
                    x: crop_start(iw - cw, object_position.fx, object_position.px / scale),
                    y: crop_start(ih - ch, object_position.fy, object_position.py / scale),
                    width: cw,
                    height: ch,
                });
            }
            Some(ObjectFit::Contain) | Some(ObjectFit::ScaleDown) => {
                let mut scale = (w / iw).min(h / ih);
                if object_fit == Some(ObjectFit::ScaleDown) {
                    scale = scale.min(1.0);
                }
                let (nw, nh) = (iw * scale, ih * scale);
                fit_dx = fit_offset(w - nw, object_position.fx, object_position.px);
                fit_dy = fit_offset(h - nh, object_position.fy, object_position.py);
                w = nw;
                h = nh;
            }
            Some(ObjectFit::None) => {
                let cw = w.min(iw);
                let ch = h.min(ih);
                crop = Some(Rect {
                    x: crop_start(iw - cw, object_position.fx, object_position.px),
                    y: crop_start(ih - ch, object_position.fy, object_position.py),
                    width: cw,
                    height: ch,
                });
                w = cw;
                h = ch;
            }
            _ => {}
        }
    }
    ImageFit {
        w,
        h,
        crop,
        dx: fit_dx,
        dy: fit_dy,
    }
}

/// 画像の表示項目。`rect` は描く所で、`transform` は `w`・`h` の箱を基準にする。
#[allow(clippy::too_many_arguments)]
fn image_item(
    img: &ImageHandle,
    rect: Rect,
    href: &Option<String>,
    alt: &str,
    crop: Option<Rect>,
    link: &Option<std::sync::Arc<str>>,
    style: Option<&ComputedStyle>,
) -> Option<DisplayItem> {
    // `visibility: hidden` は、場所を取ったまま画像を描かない。
    if style.is_some_and(|st| st.visibility_hidden) {
        return None;
    }
    let rendering = style.map(|st| st.images.rendering()).unwrap_or_default();
    let placement = ImagePlacement {
        rect,
        image: img.clone(),
        meta: Some(Box::new(ImageMeta {
            href: href.clone(),
            alt: alt.to_owned(),
            crop,
            link: link.clone(),
            rendering: Default::default(),
            chapter: None,
        })),
        intrinsic_width: img.width(),
        intrinsic_height: img.height(),
        corner_radius: style.map(|st| st.border_radius).unwrap_or(0.0),
        effects: DisplayEffects {
            shadow: style.map(|st| st.box_shadow.clone()).unwrap_or_default(),
            transform: style.and_then(|st| {
                resolve_transform(&st.transform, st.transform_origin, rect.width, rect.height)
            }),
            clip: style.and_then(|st| st.clip_path.clone()),
            clip_center_px: style.map_or((0.0, 0.0), |st| st.clip_center_px),
            filter: style.map(|st| st.filter.clone()).unwrap_or_default(),
            blend_mode: style.and_then(|st| st.mix_blend_mode.and_then(BlendKeyword::mode)),
            mask: style.and_then(|st| st.mask_gradient.as_deref().cloned()),
            ..DisplayEffects::default()
        }
        .into_arc(),
        z_index: style.map(|st| st.z_index).unwrap_or(0),
    };
    Some(DisplayItem::Image(
        placement.with_image_rendering(rendering),
    ))
}

/// `from` より後に置いた表示項目・リンクの矩形・行を、まとめてずらす（`position: relative` と
/// `sticky`）。字を描く所と、それを押せる所が離れないように、片方だけはずらさない。
fn shift_placed(page: &mut Page, from: PlacedFrom, dx: f32, dy: f32, z_index: i32) {
    page.shift_from(from, dx, dy);
    // ずらした箱は本文に重なるので、本文より後に描く。
    if dx != 0.0 || dy != 0.0 {
        paint_as_positioned(page, from, z_index);
    }
}

/// `from` より後に置いた表示項目とリンクを、位置指定の箱のものとして描く順に回す。
fn paint_as_positioned(page: &mut Page, from: PlacedFrom, z_index: i32) {
    for item in &mut page.items[from.items..] {
        let z = item.z_index_mut();
        *z = mark_positioned(*z, z_index);
    }
    for link in &mut page.links[from.links..] {
        link.z_index = mark_positioned(link.z_index, z_index);
    }
}

/// `from` より後に置いた物の後ろに `rects`（背景と枠）を敷く。後の項目がずれる分、
/// その字を指すリンクの範囲もずらす。
fn insert_behind(page: &mut Page, from: PlacedFrom, rects: Vec<DisplayItem>) {
    let added = item_number(rects.len());
    page.items.splice(from.items..from.items, rects);
    for link in &mut page.links[from.links..] {
        link.glyphs.start += added;
        link.glyphs.end += added;
    }
}

/// 箱の `z-index` を、箱の中の文字のリンクにも付ける。字と同じく箱の値で置き換える。
/// 位置指定の箱の印は残す。
fn stack_links(links: &mut [LinkArea], z_index: i32) {
    if z_index != 0 {
        for link in links {
            link.z_index = restack(link.z_index, z_index);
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
    paint_glyphs(items, style, (box_x, box_y, box_w, box_h), true);
}

/// ページの座標で、箱の `transform` の行列を返す。
fn box_matrix(style: &ComputedStyle, rect: (f32, f32, f32, f32)) -> Option<Transform> {
    let (x, y, w, h) = rect;
    resolve_transform(&style.transform, style.transform_origin, w, h).map(|m| {
        Transform::translate(x, y)
            .then(m)
            .then(Transform::translate(-x, -y))
    })
}

/// 内側の箱の背景と、箱の中の画像に、外の箱の `transform` を重ねる。字と字の飾りは
/// [`paint_glyphs`] が持つ。
fn transform_boxes(items: &mut [DisplayItem], style: &ComputedStyle, rect: (f32, f32, f32, f32)) {
    let Some(block) = box_matrix(style, rect) else {
        return;
    };
    for item in items {
        let origin = item.bounds();
        let local = rebase(block, (0.0, 0.0), (origin.x, origin.y));
        let current = item.effects().transform;
        let composed = current.map_or(local, |inner| local.then(inner));
        match item {
            DisplayItem::Image(img) => img.effects_mut().transform = Some(composed),
            DisplayItem::Rect(r) if !matches!(r.mark, RectMark::Glyph(_)) => {
                r.effects_mut().transform = Some(composed);
            }
            _ => {}
        }
    }
}

/// 字と字の飾りに、箱の飾りを当てる。`replace_own` は、字が整形のときから持つ、箱と同じ行列を
/// 箱の行列に置き換えるか（中の箱をもう当てた字では置き換えない）。
fn paint_glyphs(
    items: &mut [DisplayItem],
    style: &ComputedStyle,
    rect: (f32, f32, f32, f32),
    replace_own: bool,
) {
    let (box_x, box_y, box_w, box_h) = rect;
    let block_matrix = box_matrix(style, rect);
    // 紙のページはスクロールできないので、`auto` と `scroll` は切らずに `visible` と同じにする。
    let clips = |o: Overflow| matches!(o, Overflow::Hidden | Overflow::Clip);
    let overflow_clip = if clips(style.overflow_x) || clips(style.overflow_y) {
        Some(ClipPath::PageRect {
            x: box_x,
            y: box_y,
            w: box_w,
            h: box_h,
        })
    } else {
        None
    };
    // 字の欄の位置と大きさから、その字の行列（欄の左上が原点）にブロックの行列を重ねる。
    let compose = |block: Transform, cell: (f32, f32), size: f32, current: Option<Transform>| {
        let local = Transform::translate(-cell.0, -cell.1)
            .then(block)
            .then(Transform::translate(cell.0, cell.1));
        // Glyphs shaped with the block's own transform
        // already carry it (inline run style); do not
        // apply it twice.
        let own = resolve_transform(&style.transform, style.transform_origin, size, size);
        let already = match (current, own) {
            (Some(a), Some(b)) => {
                a.0.iter()
                    .zip(b.0.iter())
                    .all(|(x, y)| (x - y).abs() < 0.01)
            }
            _ => false,
        };
        // 字がもともと持つ行列（中の要素のもの）を先に当て、その外から箱の行列を当てる。
        match current {
            Some(existing) if !(already && replace_own) => local.then(existing),
            _ => local,
        }
    };
    for item in items.iter_mut() {
        if let DisplayItem::Rect(r) = item {
            // 下線・傍線・字の背景は、字と同じ行列にする。箱の背景と枠は `paint_box` が持つ。
            if let (Some(block), RectMark::Glyph([dx, dy, size])) = (block_matrix, r.mark) {
                let origin = (r.rect.x, r.rect.y);
                let cell = (origin.0 + dx, origin.1 + dy);
                let current = r.effects().transform.map(|m| rebase(m, origin, cell));
                let composed = compose(block, cell, size, current);
                r.effects_mut().transform = Some(rebase(composed, cell, origin));
            }
        }
        if let DisplayItem::Glyph(g) = item {
            if let Some(block) = block_matrix {
                let composed = compose(block, (g.x, g.y), g.font_size, g.effects().transform);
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
                g.effects_mut().mask = style.mask_gradient.as_deref().cloned();
            }
            if style.z_index != 0 {
                g.z_index = style.z_index;
            }
        }
    }
}

/// `li` の行頭の印の字。`effective` は `::marker` の指定があればそれ、無ければ項目の指定。
/// `has_image` は `list-style-image` の絵を印にするか（その時、字の印は無い）。
#[allow(clippy::too_many_arguments)]
fn marker_text(
    css: &StyleSheet,
    block_style: &ComputedStyle,
    effective: &ComputedStyle,
    elem: &ElemRef,
    counters: &HashMap<String, Vec<i64>>,
    ordered: bool,
    number: i64,
    has_image: bool,
) -> String {
    if let Some(content) = &effective.content {
        if content != "normal" && content != "none" {
            generated_content(
                content,
                Some(elem),
                counters,
                css,
                effective,
                Quotes { open: &mut 0, q: 0 },
                None,
            )
        } else {
            String::new()
        }
    } else if has_image {
        String::new()
    } else if let Some(name) = block_style.list_style_type.as_deref() {
        if css.counter_styles.contains_key(name) {
            let rendered =
                crate::css::format_counter_named(number, name, css.counter_styles.get(name));
            let suffix = css
                .counter_styles
                .get(name)
                .map(|st| st.suffix.clone())
                .unwrap_or_else(|| ". ".to_string());
            format!("{rendered}{suffix}")
        } else {
            list_marker(Some(name), ordered, number)
        }
    } else {
        list_marker(None, ordered, number)
    }
}

/// Generated content (`content` property) as plain text:
/// strings, counter()/counters(), attr(), open/close quotes.
/// url() images are reported through `images` as (byte position in the result, URL, alt text);
/// without `images` only the alt text is kept.
fn generated_content(
    content: &str,
    elem: Option<&ElemRef>,
    counters: &HashMap<String, Vec<i64>>,
    css: &StyleSheet,
    style: &ComputedStyle,
    quotes_open: Quotes<'_>,
    images: Option<&mut Vec<(usize, String, String)>>,
) -> String {
    let mut out = String::new();
    generated_content_into(
        &mut out,
        content,
        elem,
        counters,
        css,
        style,
        quotes_open,
        images,
    );
    out
}

/// [`generated_content`] の字を `out` の後ろに足す。`images` の位置は、足し始めからのバイト数。
#[allow(clippy::too_many_arguments)]
fn generated_content_into(
    out: &mut String,
    content: &str,
    elem: Option<&ElemRef>,
    counters: &HashMap<String, Vec<i64>>,
    css: &StyleSheet,
    style: &ComputedStyle,
    mut quotes_open: Quotes<'_>,
    mut images: Option<&mut Vec<(usize, String, String)>>,
) {
    let start = out.len();
    let tokens = crate::css::split_value_tokens_pub(content);
    let mut tokens = tokens.into_iter().peekable();
    // `out` の字の数と、数え終わったバイトの位置。語ごとに先頭から数え直さない。
    let (mut chars, mut counted) = (0, start);
    while let Some(token) = tokens.next() {
        // `content: ... / "alt text"`: the part after `/` is
        // alternative text for assistive tech, not painted.
        if token == "/" {
            break;
        }
        // `content: url(...)`: an image, or its alternative text when images are not wanted.
        if token.to_ascii_lowercase().starts_with("url(") {
            let mut alt = String::new();
            if tokens.peek().is_some_and(|t| t == "/") {
                tokens.next();
                if let Some(a) = tokens.next() {
                    alt = crate::css::unquote_pub(&a);
                }
            }
            match images.as_mut() {
                Some(images) => {
                    let url = crate::css::unquote_pub(token[4..].trim_end_matches(')').trim());
                    images.push((out.len() - start, url, alt));
                }
                None => out.push_str(&alt),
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
            let opening = lower == "open-quote";
            let pair = &quotes[quotes_open.step(opening).min(quotes.len() - 1)];
            out.push_str(if opening { &pair.0 } else { &pair.1 });
        } else if lower == "no-open-quote" || lower == "no-close-quote" {
            // Depth bookkeeping only; nothing rendered.
            quotes_open.step(lower == "no-open-quote");
        }
        // url(...) / image-set(...) / element(): skipped.
        chars += out[counted..].chars().count();
        counted = out.len();
        if chars > 4096 {
            break;
        }
    }
}

/// 引用符の深さ。`open` は章の中で `open-quote` が開いて閉じていない数、`q` は外の `q` の数。
/// `q` のかぎは読み取りが置くので数に入らないため、大きいほうを深さにする。
struct Quotes<'a> {
    open: &'a mut usize,
    q: usize,
}

impl Quotes<'_> {
    /// `open-quote`（`opening`）か `close-quote` の 1 つ分を数え、使う引用符の段を返す。
    fn step(&mut self, opening: bool) -> usize {
        if !opening {
            *self.open = self.open.saturating_sub(1);
        }
        let depth = (*self.open).max(self.q);
        if opening {
            *self.open += 1;
        }
        depth
    }
}

/// `::before`・`::after` の内容を組むときに使う、章の値。
struct Generator<'a, 'f, 'c> {
    book: &'a Book,
    css: &'a StyleSheet,
    settings: &'a LayoutSettings,
    font_aliases: &'a FontTable,
    vertical: bool,
    line: LineExtent,
    shaper: &'a mut Shaper<'f>,
    image_cache: &'a mut ImageCache<'c>,
}

impl Generator<'_, '_, '_> {
    /// `style`（擬似要素の計算済みスタイル）の `content` を `items` へ足す。生成した字は本文の字では
    /// ないので、位置 `at` にあって長さを持たない。
    #[expect(
        clippy::too_many_arguments,
        reason = "章の値は Generator にまとめ、残りは呼び出しごとに変わる"
    )]
    fn push(
        &mut self,
        style: &ComputedStyle,
        elem: &ElemRef,
        counters: &HashMap<String, Vec<i64>>,
        quotes: Quotes<'_>,
        link: Option<&Arc<str>>,
        at: usize,
        items: &mut Vec<Item>,
    ) -> Option<whitespace::Carry> {
        let content = style
            .content
            .as_deref()
            .filter(|c| *c != "normal" && *c != "none")?;
        if style.display_none {
            return None;
        }
        let mut images = Vec::new();
        let text = generated_content(
            content,
            Some(elem),
            counters,
            self.css,
            style,
            quotes,
            Some(&mut images),
        );
        let mut run = RunStyle::from_computed(style, self.settings, self.font_aliases);
        std::sync::Arc::make_mut(&mut run.shape).annotation = true;
        run.paint.link = link.cloned();
        if style.visibility_hidden {
            run.paint.color[3] = 0;
            run.paint.background = None;
        }
        let from = items.len();
        let mut done = 0;
        // この内容の後の本文の空白の扱い。出したものが無ければ変えない。
        let mut carry = None;
        let after_text = |text: &str| {
            text.chars().next_back().map(|c| {
                let space = matches!(c, ' ' | '\t' | '\n' | '\r');
                whitespace::Carry {
                    at_space: space,
                    prev: Some(if space { ' ' } else { c }),
                    broke: false,
                }
            })
        };
        for (pos, url, alt) in images {
            self.push_text(style, &run, &text[done..pos], items);
            carry = after_text(&text[done..pos]).or(carry);
            done = pos;
            match resolve_image_url(&url, !style.images.as_stored(), self.book, self.image_cache) {
                Some(image) => {
                    items.push(self.image_item(image, style, alt, link));
                    carry = Some(whitespace::Carry {
                        at_space: false,
                        prev: None,
                        broke: false,
                    });
                }
                image => {
                    // 読めない画像は知らせて、代わりの文字を出す。本にあるのに画像にできない
                    // ものと data: は `ImageUnreadable` が出るので、本に無いものだけをここで知らせる。
                    let file = url.rsplit('/').next();
                    if image.is_none()
                        && !url.starts_with("data:")
                        && self
                            .book
                            .image_names()
                            .all(|n| n.rsplit('/').next() != file)
                    {
                        self.image_cache.reads.borrow_mut().broken = true;
                    }
                    self.push_text(style, &run, &alt, items);
                    carry = after_text(&alt).or(carry);
                }
            }
        }
        self.push_text(style, &run, &text[done..], items);
        place_without_chars(&mut items[from..], at);
        after_text(&text[done..]).or(carry)
    }

    /// `items[from..]` の生成した字を、直前の字と詰める。
    #[allow(clippy::too_many_arguments)]
    fn join(
        &mut self,
        seam: &seams::Seam,
        tail: &mut Option<seams::Tail>,
        items: &mut [Item],
        from: usize,
        elem: ElemId,
        style: &ComputedStyle,
        edge: &mut dyn FnMut(ElemId) -> bool,
    ) {
        if items.len() <= from {
            return;
        }
        let run = RunStyle::from_computed(style, self.settings, self.font_aliases);
        seam.join(
            tail,
            self.shaper,
            items,
            from,
            elem,
            seams::Trim::of(&run, self.vertical),
            seams::has_inline_edge(style, self.vertical),
            edge,
        );
    }

    fn push_text(
        &mut self,
        style: &ComputedStyle,
        run: &RunStyle,
        text: &str,
        items: &mut Vec<Item>,
    ) {
        if text.is_empty() {
            return;
        }
        let from = items.len();
        if !self.vertical {
            push_horizontal_text(self.shaper, text, style.font_size, run, 0, items);
        } else if style.text_combine_upright && tcy_applies(text, style.text_combine_max_digits) {
            items.push(self.shaper.shape_tcy(text, style.font_size, run, 0));
        } else {
            push_vertical_text(self.shaper, text, style.font_size, run, 0, items);
        }
        #[cfg(feature = "complex-scripts")]
        complex::mark_generated(&mut items[from..], text);
        graphemes::mark_generated(&mut items[from..], text);
    }

    /// `ruby` の中の要素の擬似要素の字。親文字と読みは字形の並びなので、画像は代わりの文字にする。
    fn ruby_glyphs(
        &mut self,
        style: &ComputedStyle,
        elem: &ElemRef,
        counters: &HashMap<String, Vec<i64>>,
        quotes_open: &mut usize,
        link: Option<&Arc<str>>,
        at: usize,
    ) -> Vec<Glyph> {
        let Some(content) = style
            .content
            .as_deref()
            .filter(|c| *c != "normal" && *c != "none")
        else {
            return Vec::new();
        };
        if style.display_none {
            return Vec::new();
        }
        let quotes = Quotes {
            open: quotes_open,
            q: 0,
        };
        let text = generated_content(content, Some(elem), counters, self.css, style, quotes, None);
        let mut run = RunStyle::from_computed(style, self.settings, self.font_aliases);
        run.paint.link = link.cloned();
        if style.visibility_hidden {
            run.paint.color[3] = 0;
            run.paint.background = None;
        }
        let mut glyphs = self
            .shaper
            .shape(&text, style.font_size, self.vertical, &run, 0);
        for g in &mut glyphs {
            g.annotation = true;
            g.char_offset = u32::try_from(at).unwrap_or(u32::MAX);
            g.char_len = 0;
        }
        glyphs
    }

    /// 生成した内容の画像。行に収まる大きさはそのまま、大きいものは字の高さに縮める。
    fn image_item(
        &self,
        image: ImageHandle,
        style: &ComputedStyle,
        alt: String,
        link: Option<&Arc<str>>,
    ) -> Item {
        let (width, height, rise) = small_inline_image(
            &image,
            style,
            (style.width, style.height),
            self.vertical,
            self.line,
            false,
        )
        .unwrap_or_else(|| {
            let (w, h) = (image.width().max(1) as f32, image.height().max(1) as f32);
            let scale = style.font_size / w.max(h);
            (w * scale, h * scale, style.baseline_shift * style.font_size)
        });
        let (advance, cross) = if self.vertical {
            (height, width)
        } else {
            (width, height)
        };
        Item::InlineImage {
            image,
            width,
            height,
            advance,
            cross,
            lift: Some(rise),
            valign: BoxAlign::Baseline,
            font: style.font_size,
            at: u32::MAX,
            hidden: style.visibility_hidden,
            meta: Some(Box::new(ImageMeta {
                href: None,
                alt,
                crop: None,
                link: link.cloned(),
                rendering: style.images.rendering(),
                chapter: None,
            })),
        }
    }
}

/// 段落の最初の字の位置。
fn block_start_of(block: &Block) -> usize {
    block.inlines.first().map_or(0, Inline::char_offset)
}

/// 行内の要素の出入りを調べる要素。出入りを変えないもの（改行、置換要素そのもの、`hr`・`wbr`、
/// パーサーが置く引用符）は、親までを返すか、`None`。
fn generated_leaf(elems: &ElemTable, inline: &Inline) -> Option<ElemId> {
    let ctx = match inline {
        Inline::Text { text, ctx, .. } => {
            let tag = &elems.get(ctx.elem).tag;
            if *tag == "wbr" || (*tag == "q" && (text == "\u{300c}" || text == "\u{300d}")) {
                return None;
            }
            ctx
        }
        Inline::Ruby { ctx, .. } | Inline::Math { ctx, .. } | Inline::CellEnd { ctx, .. } => ctx,
        Inline::Image { ctx, .. } | Inline::Svg { ctx, .. } => {
            let ids = elems.chain(ctx.elem).ids();
            return ids.len().checked_sub(2).map(|i| ids[i]);
        }
        Inline::Break { .. } => return None,
    };
    Some(ctx.elem)
}

fn inline_link(inline: &Inline) -> Option<Arc<str>> {
    match inline {
        Inline::Text { ctx, .. }
        | Inline::Ruby { ctx, .. }
        | Inline::Math { ctx, .. }
        | Inline::Image { ctx, .. }
        | Inline::Svg { ctx, .. }
        | Inline::CellEnd { ctx, .. } => ctx.link.clone(),
        Inline::Break { .. } => None,
    }
}

/// 開いている行内の要素。
struct OpenInline {
    id: ElemId,
    style: std::sync::Arc<ComputedStyle>,
    /// この要素か外の要素が `display: none`。
    hidden: bool,
    link: Option<Arc<str>>,
    /// この要素の中の要素が `counter-reset` で作った段を下ろすときの、各 counter の段の数。
    counters: CounterDepths,
}

/// 読み取りが `q` に置いた「」（`elem` の字 `text`）の代わりに、本の `q::before`・`q::after` の
/// 内容を出すか。
fn q_mark_is_replaced(
    css: &StyleSheet,
    elems: &ElemTable,
    elem: ElemId,
    text: &str,
    style: &ComputedStyle,
    resolve_ctx: &ResolveContext,
) -> bool {
    let opening = text == "\u{300c}";
    if !(opening || text == "\u{300d}") || elems.get(elem).tag != "q" {
        return false;
    }
    let name = if opening { "before" } else { "after" };
    if !css.has_pseudo(name) {
        return false;
    }
    let id = if opening {
        elems.parent(elem).unwrap_or(elem)
    } else {
        elem
    };
    let refs = elems.chain(id).refs();
    css.resolve_pseudo_with_parent(&refs, style, resolve_ctx, name)
        .is_some_and(|pseudo| pseudo.content.is_some_and(|c| c != "normal"))
}

/// 読み取りが `q` に置いた「」（`elem` の字 `text`）は、本の `quotes` があれば、その深さの
/// 引用符になる。ならなければ `None`。
fn q_quote_by_depth(
    elems: &ElemTable,
    elem: ElemId,
    text: &str,
    style: &ComputedStyle,
) -> Option<String> {
    let opening = text == "\u{300c}";
    if !(opening || text == "\u{300d}")
        || style.quotes.is_empty()
        || !elems.chain(elem).any(|e| e.tag == "q")
    {
        return None;
    }
    // Parser-inserted opening marks carry one extra q on the path.
    let mut depth = 0usize;
    elems.chain(elem).any(|e| {
        depth += usize::from(e.tag == "q");
        false
    });
    let depth = if opening {
        depth.saturating_sub(1).max(1)
    } else {
        depth.max(1)
    };
    let pair = &style.quotes[(depth - 1).min(style.quotes.len() - 1)];
    Some(if opening {
        pair.0.clone()
    } else {
        pair.1.clone()
    })
}

/// 開いた行内の要素 `id` の擬似要素 `name` を解き、その counter の指定を当てる。返り値は
/// スタイルと、引用符の深さに数える外の `q` の数。無ければ `None`。
fn inline_pseudo(
    css: &StyleSheet,
    elems: &ElemTable,
    id: ElemId,
    style: &ComputedStyle,
    resolve_ctx: &ResolveContext,
    counters: &mut HashMap<String, Vec<i64>>,
    name: &str,
) -> Option<(ComputedStyle, usize)> {
    let chain = elems.chain(id);
    let refs = chain.refs();
    let pseudo = css.resolve_pseudo_with_parent(&refs, style, resolve_ctx, name)?;
    apply_counters(&pseudo, counters);
    let q = chain
        .ids()
        .iter()
        .filter(|&&outer| outer != id && elems.get(outer).tag == "q")
        .count();
    Some((pseudo, q))
}

/// `::before`・`::after` を出すときの、ブロックの中の状態。
struct Around<'a> {
    elems: &'a ElemTable,
    resolve_ctx: &'a ResolveContext<'a>,
    counters: &'a mut HashMap<String, Vec<i64>>,
    quotes_open: &'a mut usize,
    ws_carry: &'a mut whitespace::Carry,
    warichu: &'a Option<warichu::Open>,
    at: usize,
    items: &'a mut Vec<Item>,
    seam: &'a seams::Seam<'a>,
    tail: &'a mut Option<seams::Tail>,
    /// 要素の行内の向きの辺に、余白・枠・詰めがあるか。
    edge: &'a mut dyn FnMut(ElemId) -> bool,
}

impl OpenInline {
    fn before(&mut self, generator: &mut Generator, around: &mut Around<'_>) {
        self.pseudo("before", generator, around);
        self.counters = counter_depths(around.counters, &self.counters);
    }

    fn after(self, generator: &mut Generator, around: &mut Around<'_>) {
        truncate_counters(around.counters, &self.counters);
        self.pseudo("after", generator, around);
        truncate_counters(around.counters, &self.counters);
    }

    fn pseudo(&self, name: &str, generator: &mut Generator, around: &mut Around<'_>) {
        if self.hidden || !generator.css.has_pseudo(name) {
            return;
        }
        let Some((style, q)) = inline_pseudo(
            generator.css,
            around.elems,
            self.id,
            &self.style,
            around.resolve_ctx,
            around.counters,
            name,
        ) else {
            return;
        };
        let style = warichu::scaled(around.warichu, std::sync::Arc::new(style));
        let from = around.items.len();
        let carry = generator.push(
            &style,
            around.elems.get(self.id),
            around.counters,
            Quotes {
                open: around.quotes_open,
                q,
            },
            self.link.as_ref(),
            around.at,
            around.items,
        );
        generator.join(
            around.seam,
            around.tail,
            around.items,
            from,
            self.id,
            &style,
            &mut *around.edge,
        );
        if let Some(carry) = carry {
            *around.ws_carry = carry;
        }
    }
}

/// `ruby` の中の要素の出入りを、読む順に並べる。組は要素と、入るところ（`true`）か出るところか。
fn ruby_events(marks: &[RubyMark], rt: bool) -> Vec<(RubyMark, bool)> {
    let mut events = Vec::new();
    let mut open: Vec<RubyMark> = Vec::new();
    for &mark in marks.iter().filter(|m| m.rt == rt) {
        while open.last().is_some_and(|o| o.depth >= mark.depth) {
            events.extend(open.pop().map(|o| (o, false)));
        }
        events.push((mark, true));
        open.push(mark);
    }
    events.extend(open.into_iter().rev().map(|o| (o, false)));
    events
}

/// 章の中で持つ counter の名前の数の上限（`list-item` は数えない）。超えた名前は作らない。
/// 組版と読み上げの木で同じ。
const MAX_COUNTER_NAMES: usize = 64;

/// 各 counter の段の数。`None` は counter が無い。段の数が変わらなければ、同じ控えを分け合う。
type CounterDepths = Option<std::sync::Arc<HashMap<String, usize>>>;

/// 今の段の数の控え。`known` と同じなら、写さずにそれを分け合う。
fn counter_depths(counters: &HashMap<String, Vec<i64>>, known: &CounterDepths) -> CounterDepths {
    if counters.is_empty() {
        return None;
    }
    if let Some(depths) = known {
        if depths.len() == counters.len()
            && counters
                .iter()
                .all(|(name, stack)| depths.get(name) == Some(&stack.len()))
        {
            return known.clone();
        }
    }
    Some(std::sync::Arc::new(
        counters
            .iter()
            .map(|(name, stack)| (name.clone(), stack.len()))
            .collect(),
    ))
}

/// 控えた段の数。控えに無い名前は 0。
fn depth_of(depths: &CounterDepths, name: &str) -> usize {
    depths
        .as_ref()
        .and_then(|d| d.get(name).copied())
        .unwrap_or(0)
}

/// `depths` を控えた後に積まれた段を下ろす。
fn truncate_counters(counters: &mut HashMap<String, Vec<i64>>, depths: &CounterDepths) {
    counters.retain(|name, stack| {
        let len = depth_of(depths, name);
        stack.truncate(len);
        len > 0 || name.is_empty()
    });
}

/// 上限を超える名前があったことは、CSS では書けない空の名前で控える。
fn leave_out_counter(counters: &mut HashMap<String, Vec<i64>>) {
    counters.entry(String::new()).or_default();
}

fn counter_names_left_out(counters: &HashMap<String, Vec<i64>>) -> bool {
    counters.contains_key("")
}

/// 行内の要素の `counter-reset` などを当てる。`outer` は外の要素の段の数で、前の兄弟が作った段は
/// 下ろしてから積む（兄弟の段は入れ子にならない）。
fn apply_inline_counters(
    style: &ComputedStyle,
    counters: &mut HashMap<String, Vec<i64>>,
    outer: &CounterDepths,
) {
    for (name, _) in style
        .counter_reset
        .iter()
        .take(crate::css::MAX_COUNTERS_PER_DECLARATION)
    {
        if let Some(stack) = counters.get_mut(name) {
            let len = depth_of(outer, name);
            stack.truncate(len);
        }
    }
    apply_counters(style, counters);
}

fn apply_counters(style: &ComputedStyle, counters: &mut HashMap<String, Vec<i64>>) {
    // `list-item` は、一覧ごとに `list_numbers` が数える。
    let full = |counters: &HashMap<String, Vec<i64>>, name: &str| {
        counters.len() >= MAX_COUNTER_NAMES
            && !counters.contains_key(name)
            && counters.len()
                - usize::from(counter_names_left_out(counters))
                - usize::from(counters.contains_key("list-item"))
                >= MAX_COUNTER_NAMES
    };
    let most = crate::css::MAX_COUNTERS_PER_DECLARATION;
    if [
        &style.counter_reset,
        &style.counter_set,
        &style.counter_increment,
    ]
    .iter()
    .any(|list| list.len() > most)
    {
        leave_out_counter(counters);
    }
    for (name, value) in style
        .counter_reset
        .iter()
        .take(most)
        .filter(|(n, _)| n != "list-item")
    {
        if full(counters, name) {
            leave_out_counter(counters);
            continue;
        }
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
    for (name, value) in style
        .counter_set
        .iter()
        .take(most)
        .filter(|(n, _)| n != "list-item")
    {
        if full(counters, name) {
            leave_out_counter(counters);
            continue;
        }
        let stack = counters.entry(name.clone()).or_insert_with(|| vec![0]);
        if let Some(last) = stack.last_mut() {
            *last = i64::from(*value);
        }
    }
    for (name, delta) in style
        .counter_increment
        .iter()
        .take(most)
        .filter(|(n, _)| n != "list-item")
    {
        if full(counters, name) {
            leave_out_counter(counters);
            continue;
        }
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
    cache: &mut ImageCache,
) -> Option<ImageHandle> {
    let url = style.background_image.as_deref()?;
    resolve_image_url(url, !style.images.as_stored(), book, cache)
}

/// Resolve an internal image reference (background / border /
/// mask / list-style) to a decoded image. External URLs are
/// never fetched.
fn resolve_image_url(
    url: &str,
    from_image: bool,
    book: &Book,
    cache: &mut ImageCache,
) -> Option<ImageHandle> {
    let url = &if crate::book::is_data_url(url) {
        book.data_images.add(url)
    } else {
        url.to_string()
    };
    // 向きを変えて置いた画像は、別に覚える。
    let key = if from_image {
        url.clone()
    } else {
        format!("\0{url}")
    };
    if let Some(cached) = cache.found.get(&key) {
        return cached.clone();
    }
    let decoded = if url.contains("://") {
        None
    } else {
        // Match by full path or basename (CSS url() is relative
        // to the stylesheet; the archive map keys vary).
        let found = cache.bytes(book, url).map(|b| (b, url.as_str()));
        let found = found.or_else(|| {
            let base = url.rsplit('/').next().unwrap_or(url);
            // 同じ末尾の画像が複数あれば、名前の順で最初のもの。
            let name = book
                .image_names()
                .filter(|k| k.rsplit('/').next() == Some(base))
                .min()?;
            cache.bytes(book, name).map(|b| (b, name))
        });
        // `data:` の画像は、書いた所に中身があるので、展開できなければ知らせる。
        if found.is_none() && crate::book::is_data_url(url) && !cache.shared.cancelled() {
            cache.reads.borrow_mut().unreadable_image("a data: image");
        }
        found.and_then(|(bytes, name)| {
            let _watch = crate::cancel::watch(cache.shared.cancel.as_ref());
            let handle = image_handle(bytes, Some(name), from_image, None);
            cache.note_unreadable(handle, name)
        })
    };
    cache.found.insert(key, decoded.clone());
    decoded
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

/// 1 回の組版で作るページ数の上限。細工された本（終わらない改ページや画像）が
/// ページを際限なく作らないようにする。実在の本よりずっと大きい。
const MAX_PAGES: usize = 100_000;

/// 紙の版面の 1 枚に、流れから外して置く箱の数の上限。
const MAX_SHEET_BOXES: usize = 10_000;

#[cfg(test)]
thread_local! {
    /// テストでページ数の上限を小さくする（スレッドごとの値）。
    pub(crate) static TEST_PAGE_CEILING: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}

/// 組版 1 回の結果が持つ、本の中身でない画像の写し（展開した SVGZ、本文の `<svg>`、
/// SVG の中の向けた写真）の合計の上限。
pub(crate) const MAX_COPY_BYTES: usize = 256 * 1024 * 1024;

/// 組版の上限。製品は [`Default`] の値で組み、テストは小さい値に差し替える。
#[derive(Debug, Clone)]
pub(crate) struct RunLimits {
    /// 表示項目の数（[`MAX_DISPLAY_ITEMS`]）。
    items: usize,
    /// ページ数（[`MAX_PAGES`]）。
    pages: usize,
    /// 紙の 1 枚に流れから外して置く箱の数（[`MAX_SHEET_BOXES`]）。
    boxes: usize,
    /// 1 章のセレクタの照合に使える仕事量（[`crate::css::MAX_MATCH_WORK_PER_CHAPTER`]）。
    match_work: u64,
    /// 画像の写しの合計（[`MAX_COPY_BYTES`]）。
    copy_bytes: usize,
    #[cfg(test)]
    text_float_off: bool,
    #[cfg(test)]
    chapter_counter: Option<Arc<std::sync::atomic::AtomicUsize>>,
    #[cfg(test)]
    cancel_trip: Option<Arc<CancelTrip>>,
}

impl Default for RunLimits {
    fn default() -> Self {
        Self {
            items: MAX_DISPLAY_ITEMS,
            pages: MAX_PAGES,
            boxes: MAX_SHEET_BOXES,
            match_work: crate::css::MAX_MATCH_WORK_PER_CHAPTER,
            copy_bytes: MAX_COPY_BYTES,
            #[cfg(test)]
            text_float_off: false,
            #[cfg(test)]
            chapter_counter: None,
            #[cfg(test)]
            cancel_trip: None,
        }
    }
}

#[cfg(test)]
impl RunLimits {
    /// テストがスレッドごとに入れた値で差し替えた上限。値は呼んだスレッドのものを読むので、
    /// 組むスレッドでは呼ばない。
    fn from_test_overrides() -> Self {
        let default = Self::default();
        Self {
            items: TEST_ITEM_CEILING.get().unwrap_or(default.items),
            pages: TEST_PAGE_CEILING.get().unwrap_or(default.pages),
            boxes: default.boxes,
            match_work: TEST_MATCH_WORK.get().unwrap_or(default.match_work),
            copy_bytes: TEST_COPY_BYTES.get().unwrap_or(default.copy_bytes),
            text_float_off: TEST_TEXT_FLOAT_OFF.get(),
            chapter_counter: TEST_CHAPTER_COUNTER.with(|c| c.borrow().clone()),
            cancel_trip: TEST_CANCEL_TRIP.with(|c| c.borrow().clone()),
        }
    }
}

// テストで、画像の写しの合計の上限を小さくする。
#[cfg(test)]
thread_local! {
    pub(crate) static TEST_COPY_BYTES: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}

// テストで、照合の仕事量の上限を小さくする。
#[cfg(test)]
thread_local! {
    pub(crate) static TEST_MATCH_WORK: std::cell::Cell<Option<u64>> =
        const { std::cell::Cell::new(None) };
}

/// [`EngineBuilder`](crate::EngineBuilder) が下げられる、組むときの上限。固定の値より大きくはならない。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Ceilings {
    pub(crate) items: usize,
    pub(crate) pages: usize,
    /// 紙の版面の 1 枚に、流れから外して置く箱の数（[`MAX_SHEET_BOXES`]）。
    pub(crate) boxes: usize,
}

impl Default for Ceilings {
    fn default() -> Self {
        Self {
            items: MAX_DISPLAY_ITEMS,
            pages: MAX_PAGES,
            boxes: MAX_SHEET_BOXES,
        }
    }
}

impl Ceilings {
    /// 表示項目の数の上限を `items` に下げる。0 は 1 にする。
    pub(crate) fn with_items(mut self, items: usize) -> Self {
        self.items = items.clamp(1, MAX_DISPLAY_ITEMS);
        self
    }

    pub(crate) fn with_pages(mut self, pages: usize) -> Self {
        self.pages = pages.clamp(1, MAX_PAGES);
        self
    }

    #[cfg(test)]
    pub(crate) fn with_boxes(mut self, boxes: usize) -> Self {
        self.boxes = boxes.min(MAX_SHEET_BOXES);
        self
    }

    /// 上限に届くと組むページが変わるので、下げたときは字体の環境の鍵に混ぜる。下げていなければ
    /// 鍵は変えない。
    pub(crate) fn keyed(self, key: crate::LayoutEnvironmentKey) -> crate::LayoutEnvironmentKey {
        if self == Self::default() {
            return key;
        }
        let mut h = crate::cache::KeyWriter::new();
        h.str("layout-ceilings");
        h.u64(key.0);
        h.u64(self.items as u64);
        h.u64(self.pages as u64);
        if self.boxes != MAX_SHEET_BOXES {
            h.u64(self.boxes as u64);
        }
        crate::LayoutEnvironmentKey(h.finish())
    }
}

/// 組版の呼び出し 1 回に 1 つ作り、全部の章と、並列に組む全部のスレッドで同じものを参照する。
/// 章ごとに変わる値は、ここでなく [`RunState`] に置く。
#[derive(Debug)]
pub(crate) struct RunShared {
    limits: RunLimits,
    /// 呼び出しの取り消しの印。立ったら、途中で抜ける。途中の結果は呼んだ側が捨てる。
    cancel: Option<crate::CancelToken>,
    /// 字の大きさの上限。`None` はページの長いほうの辺。長い帯に組むスクロールの組版だけが決める。
    font_size_cap: Option<f32>,
    /// 組むページで合成する代わりに使う余白。長い帯に組むスクロールの組版だけが決める。
    geometry: Option<PageGeometry>,
    /// `@media` の条件と `vw`・`vh` を解く画面の大きさ（幅、高さ）。帯に組むスクロールの組版だけが
    /// 決める。`None` は組むページの大きさ。
    viewport: Option<(f32, f32)>,
    /// ページの名前と `@page` の擬似クラスを読まない。スクロールの組版が、ページをつなぐ前に立てる。
    continuous: bool,
    /// 利用者のスタイルシートを掛けない。組版できなかった章の知らせのページが立てる。
    skip_user_css: bool,
    /// アプリが載せた辞書の、呼び出しを受けた時の一式。
    dictionaries: Arc<hyphenate::Dictionaries>,
    /// 利用者のスタイルシートの解析結果。呼び出しの中で 1 回だけ解析する。
    user_sheet: std::sync::OnceLock<Arc<StyleSheet>>,
    /// 本全体の CSS を読み済みの表。余白を先に合成した呼び出しが、章の組版に渡す。
    stylesheet: Option<Arc<StyleSheet>>,
    /// 本の全部の章を組む呼び出し。入りきらない本では、1 章だけが読むシートを本の表に入れない。
    whole_book: bool,
    /// この呼び出しで何度も読む CSS の解析結果。本の控えから捨てられても、呼び出しの間は持つ。
    sheets: SheetCache,
    /// 固定レイアウトの字のページを、紙の版面として組む。本の `@page` の余白を使わず、
    /// 字下げと揃えは CSS の初期値にする。
    paper: bool,
    /// [`RunShared::first_page_only`]。
    first_page_only: bool,
    /// この呼び出しの中だけの止める印。呼び出し全体の失敗が決まった後に、ほかのスレッドを止める。
    /// 利用者の印は立てない（同じ印を渡したほかの呼び出しまで止まるため）。
    stopped: std::sync::atomic::AtomicBool,
    /// 組んだ結果が持つ SVG の写しに使える残り（バイト）。並列に組むスレッドも同じ残りを使う。
    copies_left: std::sync::atomic::AtomicUsize,
    /// 本の中のリンクを解く表。セッションのものを持てば、章の解析が呼び出しをまたいで 1 度で済む。
    anchors: Option<Arc<AnchorTable>>,
}

impl RunShared {
    /// SVG の写しを持つ分を残りから引く。足りなければ引かずに `false`。
    fn keep_copy(&self, bytes: usize) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        let mut left = self.copies_left.load(Relaxed);
        loop {
            let Some(next) = left.checked_sub(bytes) else {
                return false;
            };
            match self
                .copies_left
                .compare_exchange_weak(left, next, Relaxed, Relaxed)
            {
                Ok(_) => return true,
                Err(seen) => left = seen,
            }
        }
    }

    /// 呼び出しを受けたスレッドで 1 回だけ作り、参照で渡す。テストの差し替えはスレッドごとの値なので、
    /// 組むスレッドで作ると効かない。
    /// `dictionaries` は語を分けるときに引く辞書。入口で渡し忘れると同梱の英語だけになるので、
    /// 作るときに受け取る。
    pub(crate) fn for_call(
        cancel: Option<&crate::CancelToken>,
        dictionaries: Arc<hyphenate::Dictionaries>,
    ) -> Self {
        #[cfg(not(test))]
        let limits = RunLimits::default();
        #[cfg(test)]
        let limits = RunLimits::from_test_overrides();
        Self {
            cancel: cancel.cloned(),
            font_size_cap: None,
            geometry: None,
            viewport: None,
            continuous: false,
            skip_user_css: false,
            dictionaries,
            user_sheet: std::sync::OnceLock::new(),
            stylesheet: None,
            whole_book: false,
            sheets: SheetCache::default(),
            paper: false,
            first_page_only: false,
            stopped: std::sync::atomic::AtomicBool::new(false),
            copies_left: std::sync::atomic::AtomicUsize::new(limits.copy_bytes),
            anchors: None,
            limits,
        }
    }

    /// エンジンが下げた上限を掛ける。
    pub(crate) fn with_ceilings(mut self, ceilings: Ceilings) -> Self {
        self.limits.items = self.limits.items.min(ceilings.items);
        self.limits.pages = self.limits.pages.min(ceilings.pages);
        self.limits.boxes = self.limits.boxes.min(ceilings.boxes);
        self
    }

    /// 本の中のリンクを解く表を持つ。
    pub(crate) fn with_anchors(mut self, anchors: Arc<AnchorTable>) -> Self {
        self.anchors = Some(anchors);
        self
    }

    /// 字の大きさの上限を、組むページでなく `cap` にする。
    pub(crate) fn with_font_size_cap(mut self, cap: f32) -> Self {
        self.font_size_cap = Some(cap);
        self
    }

    /// ページの名前と `@page` の擬似クラスを読まず、名前の変わり目で改ページもしない。
    pub(crate) fn continuous(mut self) -> Self {
        self.continuous = true;
        self
    }

    /// 組んだページを、後で 1 枚につなぐか（スクロールの組版）。
    fn joins_pages(&self) -> bool {
        self.continuous
    }

    /// ページの名前と `@page` の擬似クラスを読むか。スクロールと紙の版面は読まない。
    fn reads_page_selectors(&self) -> bool {
        !self.continuous && self.geometry.is_none() && !self.paper
    }

    /// 紙の版面として組むようにする。
    pub(crate) fn on_paper(mut self) -> Self {
        self.paper = true;
        self
    }

    /// 章の 1 ページ目ができたら、残りのページは組まない。
    pub(crate) fn first_page_only(mut self) -> Self {
        self.first_page_only = true;
        self
    }

    /// 余白を、組むページで合成せずに `screen` のものにする。
    pub(crate) fn with_geometry(mut self, screen: PageGeometry) -> Self {
        self.geometry = Some(screen);
        self
    }

    /// 帯に組んでも、CSS には `width` × `height` の画面として答える。
    pub(crate) fn with_viewport(mut self, width: f32, height: f32) -> Self {
        self.viewport = Some((width, height));
        self
    }

    /// 本の全部の章を組む。
    pub(crate) fn whole_book(mut self) -> Self {
        self.whole_book = true;
        self
    }

    /// 章の本文を、読み済みの本全体の CSS で組む。
    pub(crate) fn with_stylesheet(mut self, sheet: Arc<StyleSheet>) -> Self {
        self.stylesheet = Some(sheet);
        self
    }

    /// 組版できなかった章の知らせを組むための値。取り消しの印と上限は同じで、余白は `screen` にする。
    /// 知らせは別の本なので、読み済みの CSS は渡さない。
    pub(crate) fn for_notice(&self, screen: PageGeometry) -> Self {
        let mut notice = Self::for_call(self.cancel.as_ref(), Arc::clone(&self.dictionaries))
            .with_geometry(screen);
        notice.font_size_cap = self.font_size_cap;
        notice.skip_user_css = true;
        notice
    }

    /// 本の CSS `css` を解析し、利用者のスタイルシートを重ねる。固定レイアウトの字のページには
    /// 重ねない（本のページの絵が崩れるため）。
    fn sheet(&self, book: &Book, css: Source<'_>, settings: &LayoutSettings) -> Arc<StyleSheet> {
        let user = settings
            .user_css
            .as_ref()
            .filter(|user| !user.is_empty() && !self.skip_user_css && !self.paper);
        // 全部の章を組むと本の表を追い出し合う本では、1 度しか読まないシートを入れても次に
        // 使う前に捨てられる。
        let keep_single =
            !(self.whole_book && book.sheet_totals.overflow(user.map(|user| &**user)));
        // 本全体の CSS の上に章の分を重ねる本では、解析済みの本全体の写しに章の分を足す。
        let layered = book.layered_css && matches!(css, Source::Chapter(_));
        // 章の分が本全体の CSS と同じ文字列なら、表の上で本全体の分と同じ鍵になる。同じ規則を 2 度
        // 並べても組んだ結果は変わらないので、本全体の分をそのまま使う。
        if layered && css.text() == book.book_css() {
            return self.book_sheet(book, settings);
        }
        // 紙の版面は UA の既定が違うので、本の控えを分ける。
        let kept = if self.paper {
            &book.paper_sheets
        } else {
            &book.sheets
        };
        self.sheets.sheet(kept, css, user, keep_single, || {
            if layered {
                return StyleSheet::clone(&self.book_sheet(book, settings)).appended(css.text());
            }
            let user = user.map(|user| {
                Arc::clone(self.user_sheet.get_or_init(|| book.sheets.user_sheet(user)))
            });
            if self.paper {
                StyleSheet::parse_paper(css.text())
            } else {
                StyleSheet::parse(css.text())
            }
            .with_user(user)
        })
    }

    /// 本全体の CSS の解析結果。章をまたいで使い回す呼び出しが持つ。
    pub(crate) fn book_sheet(&self, book: &Book, settings: &LayoutSettings) -> Arc<StyleSheet> {
        self.sheet(book, Source::Book(book.book_css()), settings)
    }

    fn font_size_cap(&self, settings: &LayoutSettings) -> f32 {
        self.font_size_cap
            .unwrap_or_else(|| settings.page_width.max(settings.page_height))
            .max(1.0)
    }

    /// この呼び出しの組版を止める。
    pub(crate) fn stop(&self) {
        self.stopped
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// 途中で抜けるか（取り消されたか、呼び出しを止めたか）。組版の長い繰り返しの中で、
    /// 項目・行・表の行を 1 つ進めるごとと、時間のかかる段の前後で見る。
    pub(crate) fn cancelled(&self) -> bool {
        #[cfg(test)]
        if let Some(trip) = &self.limits.cancel_trip {
            trip.check(self.cancel.as_ref());
        }
        self.stopped.load(std::sync::atomic::Ordering::Relaxed)
            || self
                .cancel
                .as_ref()
                .is_some_and(crate::CancelToken::is_cancelled)
    }
}

/// 名前で引いた画像の覚え。読めなかったことは `reads` に控える。
struct ImageCache<'a> {
    found: HashMap<String, Option<ImageHandle>>,
    /// 紙の版面で、画像を置くだけの SVG。組んだ後に、絵 1 枚を元の画像の並びに替える。
    #[cfg(feature = "svg")]
    opened: Vec<(crate::ImageId, Vec<SvgPicture>)>,
    /// 本文の `svg` の中の字から作った代わりの文。鍵は `found` と同じ。
    names: HashMap<String, String>,
    /// 本文の `svg` の字面が使うもの。鍵は字面の値。
    svg_uses: HashMap<u64, SvgUses>,
    reads: &'a std::cell::RefCell<ReadNotes>,
    shared: &'a RunShared,
}

impl<'a> ImageCache<'a> {
    fn new(reads: &'a std::cell::RefCell<ReadNotes>, shared: &'a RunShared) -> Self {
        Self {
            found: HashMap::new(),
            #[cfg(feature = "svg")]
            opened: Vec::new(),
            names: HashMap::new(),
            svg_uses: HashMap::new(),
            reads,
            shared,
        }
    }

    /// 画像の中身。`None` は、無いか読めなかったこと。
    fn bytes(&self, book: &Book, href: &str) -> Option<Arc<[u8]>> {
        // 復号は 1 枚ごとに時間がかかるので、読む前に確かめる。
        if self.shared.cancelled() {
            return None;
        }
        self.reads.borrow_mut().take(book.image_bytes(href))
    }

    /// [`ImageCache::bytes`] に加えて、本に無い画像の名前を知らせる控えに足す。本の外の URL も
    /// 本には無い（読みに行かない）。読み取りの失敗は `reads` が控えるので、ここでは知らせない。
    fn bytes_or_note(&self, book: &Book, src: &str, outside: bool) -> Option<Arc<[u8]>> {
        if self.shared.cancelled() {
            return None;
        }
        // 本の外の URL は、同じ名前のファイルがあっても引かない。
        let read = if outside {
            Ok(None)
        } else {
            book.image_bytes(src)
        };
        if !src.is_empty() && matches!(read, Ok(None)) {
            let name = if crate::book::is_data_url(src) {
                "a data: image"
            } else {
                src
            };
            self.reads.borrow_mut().unreadable_image(name);
        }
        self.reads.borrow_mut().take(read)
    }

    /// 中身はあるのに画像にできなければ、知らせる控えに名前を足す。
    fn note_unreadable(
        &self,
        handle: std::result::Result<ImageHandle, Refused>,
        name: &str,
    ) -> Option<ImageHandle> {
        // 写しを持つ画像は、本の中身と別に残るので、組版 1 回の合計に上限を置く。
        // `data:` の名前は知らせに出さない。
        let name = if crate::book::is_data_url(name) {
            "a data: image"
        } else {
            name
        };
        let handle = handle.and_then(|image| {
            if self.shared.keep_copy(image.copied_bytes()) {
                Ok(image)
            } else {
                Err(Refused::Unreadable)
            }
        });
        self.reads.borrow_mut().image(&handle, name);
        handle.ok()
    }
}

/// 組版 1 回の途中で変わる値。組版ごとに新しく作るので、ほかの本や章の組版と混ざらない。
struct RunState {
    /// 上限で止まったことの控え。組版の途中の深い所（1 つの段落の中）でも止まるので、
    /// 関数の戻り値でなくここに控え、組み終わりに取り出す。
    cut: std::cell::Cell<Option<LayoutCeiling>>,
    /// セレクタの照合に使える残りの仕事量。
    match_work_left: std::cell::Cell<u64>,
    /// `@media` の答え。
    media_answers: crate::css::MediaAnswers,
    /// CSS を読む上限で当たらなくした規則があるシートで組んだ。
    rules_left_out: std::cell::Cell<bool>,
    /// counter の名前の上限を超えて、作らなかった名前がある。
    counter_names_left_out: std::cell::Cell<bool>,
    /// 上限を超える `<base>` を使わずに読んだ章がある。
    base_left_out: std::cell::Cell<bool>,
    /// 升の数の上限を超える表があった。
    table_over_slots: std::cell::Cell<bool>,
    /// 列の数の上限を超える行があった。
    table_over_columns: std::cell::Cell<bool>,
    /// 画像・リンク先の読み取りの失敗。
    reads: std::cell::RefCell<ReadNotes>,
    /// どの字体にも字形が無かった字。
    missing_chars: std::cell::RefCell<std::collections::BTreeSet<char>>,
}

impl RunState {
    fn new(limits: &RunLimits) -> Self {
        Self {
            cut: std::cell::Cell::new(None),
            match_work_left: std::cell::Cell::new(limits.match_work),
            media_answers: Default::default(),
            rules_left_out: Default::default(),
            counter_names_left_out: Default::default(),
            base_left_out: Default::default(),
            table_over_slots: std::cell::Cell::new(false),
            table_over_columns: std::cell::Cell::new(false),
            reads: std::cell::RefCell::default(),
            missing_chars: Default::default(),
        }
    }

    /// 上限で止まったことを控える（最初の 1 件だけを残す）。ただし、重い控えが軽い控えに
    /// 置き換わることはなく、軽いほうから `GlyphAllowance`・`MathGlyphs`（本文は切らない）、`BlockItems`
    /// （1 つのブロックの本文を切る）、`DisplayItems`・`Pages`（章の残りを組まない）の順に重い。
    fn note_cut(&self, ceiling: LayoutCeiling) {
        fn weight(c: LayoutCeiling) -> u8 {
            match c {
                LayoutCeiling::GlyphAllowance(_)
                | LayoutCeiling::MathGlyphs
                | LayoutCeiling::PositionedBoxes(_) => 0,
                LayoutCeiling::BlockItems(_) => 1,
                LayoutCeiling::DisplayItems(_) | LayoutCeiling::Pages(_) => 2,
            }
        }
        match self.cut.get() {
            Some(old) if weight(old) >= weight(ceiling) => {}
            _ => self.cut.set(Some(ceiling)),
        }
    }
}

/// 組版 1 回に渡すもの。
#[derive(Clone, Copy)]
struct LayoutRun<'a> {
    settings: &'a LayoutSettings,
    shared: &'a RunShared,
    state: &'a RunState,
    geometry: PageGeometry,
    /// 本の CSS が指定できる字の大きさと行送りの上限。
    font_size_cap: f32,
}

/// 余白のうち、設定から決まる部分。`@page` の規則は `apply` で当てる。
///
/// 余白の合成はここだけで行う。辺ごとに、`margin_<辺>`、`margin`、本の `@page` のその辺
/// （0 でないとき）、[`DEFAULT_MARGIN`](crate::DEFAULT_MARGIN) の順で最初にあるものを使い、1 辺をその向きのページの
/// 1/3 に丸める。その後で `max_line_length` を超える分を行の両端に足す（足した後は丸めない）。
#[derive(Clone, Copy, Debug)]
struct MarginBase {
    width: f32,
    height: f32,
    vertical: bool,
    /// 設定が決めた辺（上・右・下・左）。
    sides: [Option<f32>; 4],
    max_line_length: Option<f32>,
    font_size: f32,
}

impl MarginBase {
    fn new(settings: &LayoutSettings, vertical: bool) -> Self {
        let sides = [
            settings.margin_top,
            settings.margin_right,
            settings.margin_bottom,
            settings.margin_left,
        ];
        Self {
            width: settings.page_width,
            height: settings.page_height,
            vertical,
            sides: sides.map(|side| side.or(settings.margin)),
            font_size: settings.font_size,
            max_line_length: settings
                .max_line_length
                .filter(|v| v.is_finite() && *v > 0.0),
        }
    }

    fn apply(&self, page_rule: [Option<f32>; 4]) -> PageGeometry {
        let sane = |v: f32| if v.is_finite() { v.max(0.0) } else { 0.0 };
        let (width, height) = (self.width, self.height);
        let (cap_w, cap_h) = ((width / 3.0).max(0.0), (height / 3.0).max(0.0));
        let [mut top, mut right, mut bottom, mut left] = std::array::from_fn(|i| {
            let rule = page_rule[i].map(sane).filter(|v| *v > 0.0);
            let side = sane(self.sides[i].or(rule).unwrap_or(crate::DEFAULT_MARGIN));
            side.min(if i % 2 == 0 { cap_h } else { cap_w })
        });
        // 本の `@page` の余白は、本文が字の大きさ以上残るように縮める。設定の余白と既定の余白は、
        // 字の大きさの上限（`LayoutSettings::rounded`）が先に合わせている。
        let from_rule: [bool; 4] = std::array::from_fn(|i| {
            self.sides[i].is_none() && page_rule[i].map(sane).is_some_and(|v| v > 0.0)
        });
        let font_size = sane(self.font_size);
        for (length, start, end, i, j) in [
            (width, &mut left, &mut right, 3, 1),
            (height, &mut top, &mut bottom, 0, 2),
        ] {
            let rule_sum =
                if from_rule[i] { *start } else { 0.0 } + if from_rule[j] { *end } else { 0.0 };
            let excess = *start + *end + font_size - length;
            if excess > 0.0 && rule_sum > 0.0 {
                let keep = ((rule_sum - excess) / rule_sum).max(0.0);
                if from_rule[i] {
                    *start *= keep;
                }
                if from_rule[j] {
                    *end *= keep;
                }
            }
        }
        if let Some(max_len) = self.max_line_length {
            let (length, start, end) = if self.vertical {
                (height, &mut top, &mut bottom)
            } else {
                (width, &mut left, &mut right)
            };
            let excess = length - *start - *end - max_len;
            if excess > 0.0 {
                *start += excess / 2.0;
                *end += excess / 2.0;
            }
        }
        PageGeometry {
            width,
            height,
            top,
            right,
            bottom,
            left,
        }
    }
}

/// ページの箱と、その 4 辺の余白。本文はページから余白を引いた区画に組む。
/// ページの箱は `vh`・`vw`・ページいっぱいの背景の基準で、余白の設定では変わらない。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PageGeometry {
    width: f32,
    height: f32,
    pub(crate) top: f32,
    pub(crate) right: f32,
    pub(crate) bottom: f32,
    pub(crate) left: f32,
}

impl PageGeometry {
    /// 設定の部分（`MarginBase`）に、本の `@page` の余白（上・右・下・左）を当てる。
    fn compose(settings: &LayoutSettings, vertical: bool, page_rule: [Option<f32>; 4]) -> Self {
        MarginBase::new(settings, vertical).apply(page_rule)
    }

    /// 本の `@page` を読んで、`settings` のページの余白を合成する。`%` と 1/3 の上限の基準も
    /// このページである。
    fn of_page(
        css: &StyleSheet,
        settings: &LayoutSettings,
        vertical: bool,
        shared: &RunShared,
        state: &RunState,
    ) -> Self {
        let ctx = page_rule_context(settings, shared, state);
        Self::compose(settings, vertical, css.page_margins(&ctx))
    }

    fn content_width(&self) -> f32 {
        // 左右が同じ余白なら、`width - margin * 2.0` と同じ値になる順で引く。
        (self.width - (self.left + self.right)).max(10.0)
    }

    fn content_height(&self) -> f32 {
        (self.height - (self.top + self.bottom)).max(10.0)
    }

    /// `width`×`height` のページから、この余白を引いた区画。
    pub(crate) fn content_rect_in(&self, width: f32, height: f32) -> crate::Rect {
        Self {
            width,
            height,
            ..*self
        }
        .content_rect()
    }

    /// 本文を組む区画（ページの座標）。
    fn content_rect(&self) -> crate::Rect {
        crate::Rect::new(
            self.left,
            self.top,
            self.content_width(),
            self.content_height(),
        )
    }
}

/// `@page` の長さを解くときの基準。`%`・`vw`・`vh` はページの箱で、ページの名前や左右では変わらない。
fn page_rule_context<'a>(
    settings: &LayoutSettings,
    shared: &RunShared,
    state: &'a RunState,
) -> ResolveContext<'a> {
    let (screen_width, screen_height) = shared
        .viewport
        .unwrap_or((settings.page_width, settings.page_height));
    ResolveContext {
        root_font_size: settings.font_size,
        rem_font_size: settings.font_size,
        page_width: screen_width,
        page_height: screen_height,
        font_size_cap: shared.font_size_cap(settings),
        line_height: 1.8,
        root_line_height: 1.8,
        abs_scale: settings.font_size / 16.0,
        color_scheme: settings.color_scheme,
        match_work: Some(&state.match_work_left),
        media_answers: Some(&state.media_answers),
        // `@page` の余白は回さない。
        forced_vertical: None,
        setting_vertical: None,
        unmarked_vertical: false,
        turned: false,
    }
}

/// 1 つの章で区別するページの名前の数の上限。超えた名前は、名前が無いものとして組む。
const MAX_PAGE_NAMES: usize = 64;

/// 章で使ったページの名前。番号 0 は名前の無いページ。
#[derive(Default)]
struct PageNames(Vec<String>);

impl PageNames {
    fn id(&mut self, name: Option<&str>) -> u16 {
        let Some(name) = name else { return 0 };
        let found = self.0.iter().position(|known| known == name);
        let index = match found {
            Some(index) => index,
            None if self.0.len() < MAX_PAGE_NAMES => {
                self.0.push(name.to_string());
                self.0.len() - 1
            }
            None => return 0,
        };
        index as u16 + 1
    }

    fn name(&self, id: u16) -> Option<&str> {
        self.0
            .get(usize::from(id).checked_sub(1)?)
            .map(String::as_str)
    }
}

/// ブロックが使うページの名前。自分か、いちばん近い祖先の `page` の値（`chain` は根からブロック
/// まで）。ページを分けられない箱（浮き・位置指定）と、表・段組・flex・grid の中の `page` は読まない。
fn block_page_name<'a>(
    chain: impl Iterator<Item = (&'a str, &'a ComputedStyle)>,
) -> Option<&'a str> {
    let mut name = None;
    for (tag, style) in chain {
        if style.float != Float::None
            || matches!(style.position, Position::Absolute | Position::Fixed)
        {
            break;
        }
        name = style.page_name.as_deref().or(name);
        if tag == "table"
            || matches!(
                style.display,
                Display::Table
                    | Display::InlineTable
                    | Display::Flex
                    | Display::InlineFlex
                    | Display::Grid
                    | Display::InlineGrid
                    | Display::InlineBlock
            )
            || style.column_count.is_some()
            || style.column_width.is_some()
        {
            break;
        }
    }
    name
}

/// 章の中の `index` 番目（0 から）のページの左右。
fn page_side(index: usize, first: PageSide) -> PageSide {
    match (index % 2, first) {
        (0, side) => side,
        (_, PageSide::Left) => PageSide::Right,
        (_, PageSide::Right) => PageSide::Left,
    }
}

/// `break-before`・`break-after` が求めるページの左右。
fn parity_side(parity: PageParity, rtl: bool) -> PageSide {
    match (parity, rtl) {
        (PageParity::Left, _) | (PageParity::Recto, true) | (PageParity::Verso, false) => {
            PageSide::Left
        }
        (PageParity::Right, _) | (PageParity::Recto, false) | (PageParity::Verso, true) => {
            PageSide::Right
        }
    }
}

/// ページの名前・番号・左右から、そのページの余白を決める表。
///
/// 行の長さは区間（同じ名前のページの続き）で 1 つにする。`:first`・`:left`・`:right` は、行を
/// 積む向きの余白をそのまま、行に沿う向きは始まりの位置だけを変える。
struct PageFrames {
    /// `None` は、名前と擬似クラスを読まない組版（スクロールと固定レイアウト）。
    /// 仕事量と `@media` の控えは組版 1 回のものなので、持たずに呼ぶ所で渡す。
    rules: Option<(MarginBase, Arc<StyleSheet>, ResolveContext<'static>)>,
    fallback: PageGeometry,
    vertical: bool,
    first_side: Option<PageSide>,
    /// 文書の初めの章か（`:first` が当たるか）。
    starts_document: bool,
    names: PageNames,
    cache: HashMap<(u16, bool, Option<PageSide>), PageGeometry>,
}

impl PageFrames {
    fn composed(
        &mut self,
        state: &RunState,
        name: u16,
        first: bool,
        side: Option<PageSide>,
    ) -> PageGeometry {
        let Some((base, css, ctx)) = &self.rules else {
            return self.fallback;
        };
        let names = &self.names;
        *self.cache.entry((name, first, side)).or_insert_with(|| {
            let page = PageContext {
                name: names.name(name),
                first,
                side,
            };
            let ctx = ResolveContext {
                match_work: Some(&state.match_work_left),
                media_answers: Some(&state.media_answers),
                ..*ctx
            };
            base.apply(css.page_margins_for(&ctx, &page))
        })
    }

    /// 名前が `name` の区間の余白。行の長さと、表示項目を置く基準になる。
    ///
    /// ページの左右が分かるときは、行の長さを左右の規則も含めていちばん狭いページに合わせる。
    /// 狭くする分は、行の終わりの辺に足す。
    fn section(&mut self, state: &RunState, name: u16) -> PageGeometry {
        let mut section = self.composed(state, name, false, None);
        if self.first_side.is_none() {
            return section;
        }
        let vertical = self.vertical;
        let along = |g: &PageGeometry| {
            if vertical {
                g.top + g.bottom
            } else {
                g.left + g.right
            }
        };
        let widest = [PageSide::Left, PageSide::Right]
            .map(|side| along(&self.composed(state, name, false, Some(side))))
            .into_iter()
            .fold(along(&section), f32::max);
        let extra = widest - along(&section);
        if vertical {
            section.bottom += extra;
        } else {
            section.right += extra;
        }
        section
    }

    /// `index` 番目のページの本文の区画を、区間の余白で置く座標で表したもの。表示項目は組み終えて
    /// からページの余白の位置へ動かすので、終わりの辺（下・左）から置く箱はこれを基準にする。
    fn placing(&mut self, state: &RunState, name: u16, index: usize) -> PageGeometry {
        let section = self.section(state, name);
        let own = self.page(state, name, index);
        let dx = if self.vertical {
            section.right - own.right
        } else {
            own.left - section.left
        };
        let dy = own.top - section.top;
        PageGeometry {
            left: own.left - dx,
            right: own.right + dx,
            top: own.top - dy,
            bottom: own.bottom + dy,
            ..own
        }
    }

    /// `index` 番目から続く同じ名前のページで、行を積む向きの長さがいちばん短いもの。段組などの
    /// ページをまたぐ箱は、入ったときに長さを 1 つ決めるので、これで分ける。
    fn shortest_cross(&mut self, state: &RunState, name: u16, index: usize) -> f32 {
        // 1 と 2 は、`:first` でない左右の 1 ページずつ。
        [index, 1, 2]
            .map(|index| {
                let page = self.page(state, name, index);
                if self.vertical {
                    page.content_width()
                } else {
                    page.content_height()
                }
            })
            .into_iter()
            .fold(f32::MAX, f32::min)
    }

    /// 章の `index` 番目のページの余白。行の長さは区間のものと同じになる。
    fn page(&mut self, state: &RunState, name: u16, index: usize) -> PageGeometry {
        if self.rules.is_none() {
            return self.fallback;
        }
        let section = self.section(state, name);
        let side = self.first_side.map(|first| page_side(index, first));
        let own = self.composed(state, name, index == 0 && self.starts_document, side);
        if own == section {
            return section;
        }
        let mut out = own;
        // 始まりの位置は、区間の行の長さを置いても、終わりの余白（このページの値と区間の値の
        // 小さいほう）が残る所までにする。
        if self.vertical {
            let spare = section.top + section.bottom;
            out.top = own.top.min(spare - own.bottom.min(section.bottom)).max(0.0);
            out.bottom = spare - out.top;
        } else {
            let spare = section.left + section.right;
            out.left = own.left.min(spare - own.right.min(section.right)).max(0.0);
            out.right = spare - out.left;
        }
        out
    }
}

// テストで、`layout_chapter` を呼んだ回数を数える（呼び出しの数え方は、テストのときだけ入る）。
#[cfg(test)]
thread_local! {
    static TEST_CHAPTER_COUNTER: std::cell::RefCell<Option<Arc<std::sync::atomic::AtomicUsize>>> =
        const { std::cell::RefCell::new(None) };
}

/// テストで、止める印を `at` 回目以後に確かめたときに取り消す。`checks` は確かめた回数。
///
/// `at` 回目より後の確かめも自分で取り消すので、`at` 回目を数えた糸が取り消す前に
/// 止められても、後の確かめは取り消されていないものを見ない。
#[cfg(test)]
#[derive(Debug)]
pub(crate) struct CancelTrip {
    pub(crate) at: usize,
    pub(crate) checks: std::sync::atomic::AtomicUsize,
}

#[cfg(test)]
impl CancelTrip {
    fn check(&self, token: Option<&crate::CancelToken>) {
        let n = self
            .checks
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            + 1;
        if let Some(token) = token.filter(|_| n >= self.at) {
            token.cancel();
        }
    }
}

#[cfg(test)]
thread_local! {
    static TEST_CANCEL_TRIP: std::cell::RefCell<Option<Arc<CancelTrip>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn set_test_cancel_trip(trip: Option<Arc<CancelTrip>>) {
    TEST_CANCEL_TRIP.with(|c| *c.borrow_mut() = trip);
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
    /// 字体が字数より増やす字形の、章ごとの余地（値は、その章の余地）。使い切ったあとは、字形を
    /// 増やす字体を次の字体に回すだけで、本文は切らない。
    GlyphAllowance(usize),
    /// 式の部品か点の上限。式の形を略すだけで、本文は切らない。
    MathGlyphs,
    /// 紙の版面の 1 枚に流れから外して置く箱の数の上限。超えた箱は流れの中に置く。
    PositionedBoxes(usize),
}

/// 章の組版の結果。上限で打ち切ったときは、どの上限で打ち切ったかを `cut` に入れる
/// （章の残りを組まなかったときと、1 つのブロックの本文だけを切ったときがある）。
/// 打ち切らなかった組版では `None`。
#[derive(Debug, Default)]
pub(crate) struct LayoutOutcome {
    pub(crate) pages: Vec<Page>,
    pub(crate) cut: Option<LayoutCeiling>,
    /// セレクタの照合の仕事量を使い切り、残りの規則が当たらなかった。
    pub(crate) match_work_spent: bool,
    /// CSS を読む上限で、当たらなくした規則がある。
    pub(crate) rules_left_out: bool,
    /// counter の名前の上限を超えて、作らなかった名前がある。
    pub(crate) counter_names_left_out: bool,
    /// 上限を超える `<base>` を使わずに読んだ。
    pub(crate) base_left_out: bool,
    /// 升の数の上限を超える表を、セルごとの枠で描いた。
    pub(crate) table_over_slots: bool,
    pub(crate) table_over_columns: bool,
    /// 章が読めなかったときの誤り。このときページは無い。
    pub(crate) unreadable: Option<crate::Error>,
    /// 画像かリンク先に、中身が原因で読めない物があった。
    pub(crate) broken_resource: bool,
    /// 中身はあるのに画像にできなかったか、一部を描かないものの名前。
    pub(crate) unreadable_images: std::collections::BTreeSet<(ImageProblem, String)>,
    /// どの字体にも字形が無かった字。
    pub(crate) missing_chars: std::collections::BTreeSet<char>,
}

/// Identity key of a flex/grid container: the chapter plus the
/// element path down to it. Built from each element's tag,
/// position among siblings, id and class, which is enough to
/// tell two containers apart within one chapter.
///
/// Do not build this with `{:?}` on the `ElemRef` path: the
/// sibling and parent lists an element once carried made the derived
/// `Debug` follow `parent` and `prev_siblings` recursively, and the output
/// grew with the number of elements before the container (a few KB of
/// XHTML reached hundreds of MB, then several GB).
fn container_key_for(chapter: impl std::fmt::Display, path: &[&ElemRef]) -> String {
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
///
/// 節は、経路の**値**が等しいものを共有する（20 万個目より後ろの要素は、関係の欄が全部同じ既定値で、
/// 1 つの節に集まる）。要素の表の行の番号だけで引くと共有が無くなり、節が要素の数だけ増える。
/// そこで、節は代表の行の番号を持ち、行ごとに、引いた節を覚える（同じ行を 2 度引くときは hash を作らない）。
struct StyleCache {
    /// 節ごとの（親の節の番号、代表の行、計算済みスタイル）。根の下の節の親は `u32::MAX`。
    nodes: Vec<(u32, ElemId, std::sync::Arc<ComputedStyle>)>,
    /// （親の節の番号、要素）のハッシュ -> 節の番号。ハッシュが重なった節は全部持ち、
    /// 親の番号と要素の完全な比較で確かめる。
    /// ハッシュごとに、先頭の節の番号と、重なった残り（ふつうは空で、確保しない）。
    index: HashMap<u64, (u32, Vec<u32>)>,
    /// （親の節の番号、兄弟の中の位置を除いた要素）のハッシュ -> 節の番号。位置を見る指定が無いとき、
    /// 同じ形の兄弟が、スタイルを解き直さずに分け合う。節（要素の区別に使う番号）は分けない。
    alike: HashMap<u64, u32>,
    /// 節の番号 -> 同じスタイルを分け合う節の代表の番号（分け合わない節は自分の番号）。代表が同じ
    /// 親の下の同じ形の子は、親の節が違っても分け合える。
    class: Vec<u32>,
    /// 行の番号 -> 引いた節の番号（まだ引いていない行は `u32::MAX`）。
    row_node: Vec<u32>,
    state: std::hash::RandomState,
    /// ルビの中の要素のために値を変えて作った指定。鍵は、写す前の指定の番地と、変えた値。
    /// 写す前の指定を一緒に持つので、番地が別の指定に使われることは無い。
    copies:
        HashMap<(usize, Changed), (std::sync::Arc<ComputedStyle>, std::sync::Arc<ComputedStyle>)>,
    /// 直前に引いた、`ruby` の直下の要素。（`ruby` の節の代表、要素の節の代表）。
    last_child: Option<(u32, u32)>,
    /// ルビの中で使う、指定ごとの整形と塗りの指定。鍵は指定の番地。
    looks: HashMap<(usize, bool), (std::sync::Arc<ComputedStyle>, RunStyle)>,
    /// ルビの区切りの親の要素、`ruby`、その親から `ruby` の下までの不透明度の積。最後の 1 つ。
    above: Option<(ElemId, ElemId, f32)>,
    /// 要素の完全な比べ（`==`）をした回数。比べる数が要素の数の 2 乗にならないことをテストが数える。
    #[cfg(test)]
    compares: u64,
    /// 比べる数の上限に当たって、見つからなかったことにした回数。
    #[cfg(test)]
    capped: u64,
}

/// 同じ hash の節を、1 回の引きで比べる数の上限。上限までに見つからなければ、新しい節を作る
/// （節が増えて共有が減るだけで、スタイルの結果は変わらない）。hash が重なる要素が大量に並んでも、
/// 比べる数が要素の数の 2 乗にならないようにする。ふつうの章は、同じ hash の節が数個もない。
const MAX_SAME_HASH_COMPARES: usize = 32;

/// 指定の写しで変える値。`f32` はビット列で持つ。
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Changed {
    Opacity(u32),
    FontScale(u32),
}

impl StyleCache {
    /// `from` の値を 1 つ変えた指定。同じ指定と値なら、同じものを返す。
    fn copy(
        &mut self,
        from: &std::sync::Arc<ComputedStyle>,
        changed: Changed,
    ) -> std::sync::Arc<ComputedStyle> {
        let key = (std::sync::Arc::as_ptr(from) as usize, changed);
        let entry = self.copies.entry(key).or_insert_with(|| {
            let mut own = (**from).clone();
            match changed {
                Changed::Opacity(bits) => own.opacity = f32::from_bits(bits),
                Changed::FontScale(bits) => own.font_size *= f32::from_bits(bits),
            }
            (std::sync::Arc::clone(from), std::sync::Arc::new(own))
        });
        std::sync::Arc::clone(&entry.1)
    }

    /// 割注の中なら、字を小さくした指定。
    fn in_warichu(
        &mut self,
        open: &Option<warichu::Open>,
        style: std::sync::Arc<ComputedStyle>,
    ) -> std::sync::Arc<ComputedStyle> {
        match open {
            Some(open) if open.scale != 1.0 => {
                self.copy(&style, Changed::FontScale(open.scale.to_bits()))
            }
            _ => style,
        }
    }

    /// `style` の整形と塗りの指定。リンクは呼ぶ側が付ける。行の高さがブロック `block` と
    /// 同じなら、字は値を持たない（[`RunStyle::share_line_height`]）。
    fn look(
        &mut self,
        style: &std::sync::Arc<ComputedStyle>,
        block: &ComputedStyle,
        settings: &LayoutSettings,
        font_aliases: &FontTable,
    ) -> RunStyle {
        let shared = style.line_height == block.line_height;
        let key = (std::sync::Arc::as_ptr(style) as usize, shared);
        let entry = self.looks.entry(key).or_insert_with(|| {
            let mut run = RunStyle::from_computed(style, settings, font_aliases);
            run.share_line_height(style, block);
            (std::sync::Arc::clone(style), run)
        });
        entry.1.clone()
    }

    fn new() -> Self {
        Self {
            nodes: Vec::new(),
            index: HashMap::new(),
            alike: HashMap::new(),
            class: Vec::new(),
            row_node: Vec::new(),
            state: std::hash::RandomState::new(),
            copies: HashMap::new(),
            looks: HashMap::new(),
            last_child: None,
            above: None,
            #[cfg(test)]
            compares: 0,
            #[cfg(test)]
            capped: 0,
        }
    }

    /// 引いたことのある行の節の番号。
    fn node_of(&self, row: ElemId) -> u32 {
        self.row_node.get(row.index()).copied().unwrap_or(u32::MAX)
    }

    /// `ruby` の直下の `row` が、直前に [`Self::remember_child`] で覚えた要素と、位置を除いて同じ形
    /// なら、節を作って同じ指定を返す。分け合う条件は `alike` と同じで、hash を作らない。
    /// 呼ぶ側は、位置を見る指定が無いことを確かめる。
    fn like_last_child(
        &mut self,
        table: &ElemTable,
        ruby: ElemId,
        row: ElemId,
    ) -> Option<std::sync::Arc<ComputedStyle>> {
        let (class, same) = self.last_child?;
        let parent = self.node_of(ruby);
        if parent == u32::MAX || self.node_of(row) != u32::MAX || self.class_of(parent) != class {
            return None;
        }
        let node = &self.nodes[same as usize];
        if !table.get(node.1).eq_apart_from_position(table.get(row)) {
            return None;
        }
        let style = std::sync::Arc::clone(&node.2);
        let id = self.nodes.len() as u32;
        self.class.push(same);
        self.nodes
            .push((parent, row, std::sync::Arc::clone(&style)));
        if self.row_node.len() <= row.index() {
            self.row_node
                .resize(table.len().max(row.index() + 1), u32::MAX);
        }
        self.row_node[row.index()] = id;
        Some(style)
    }

    fn remember_child(&mut self, ruby: ElemId, row: ElemId) {
        let (parent, node) = (self.node_of(ruby), self.node_of(row));
        if parent != u32::MAX && node != u32::MAX {
            self.last_child = Some((self.class_of(parent), self.class_of(node)));
        }
    }

    /// `parent` の下の、行 `row` の要素の節を返す。無ければ `make` で作る。
    fn child(
        &mut self,
        table: &ElemTable,
        parent: u32,
        row: ElemId,
        position_free: bool,
        make: impl FnOnce() -> ComputedStyle,
    ) -> u32 {
        use std::hash::{BuildHasher, Hash, Hasher};
        if let Some(&node) = self.row_node.get(row.index()) {
            if node != u32::MAX {
                return node;
            }
        }
        let elem = table.get(row);
        let mut hasher = self.state.build_hasher();
        parent.hash(&mut hasher);
        elem.hash(&mut hasher);
        let key = hasher.finish();
        let alike = position_free.then(|| {
            let mut hasher = self.state.build_hasher();
            self.class_of(parent).hash(&mut hasher);
            table.get(row).hash_apart_from_position(&mut hasher);
            hasher.finish()
        });
        self.child_with_key(table, parent, row, key, alike, make)
    }

    /// `node` とスタイルを分け合う節の代表。根の下の節の親（`u32::MAX`）はそのまま返す。
    fn class_of(&self, node: u32) -> u32 {
        self.class.get(node as usize).copied().unwrap_or(node)
    }

    /// `child` の、hash を受け取る形。同じ hash が重なったときの動きを、テストが確かめる。
    fn child_with_key(
        &mut self,
        table: &ElemTable,
        parent: u32,
        row: ElemId,
        key: u64,
        alike: Option<u64>,
        make: impl FnOnce() -> ComputedStyle,
    ) -> u32 {
        let elem = table.get(row);
        let mut found = None;
        if let Some((first, rest)) = self.index.get(&key) {
            for &id in std::iter::once(first)
                .chain(rest)
                .take(MAX_SAME_HASH_COMPARES)
            {
                let node = &self.nodes[id as usize];
                #[cfg(test)]
                {
                    self.compares += 1;
                }
                if node.0 == parent && table.get(node.1) == elem {
                    found = Some(id);
                    break;
                }
            }
            #[cfg(test)]
            if found.is_none() && rest.len() >= MAX_SAME_HASH_COMPARES {
                self.capped += 1;
            }
        }
        let id = match found {
            Some(id) => id,
            None => {
                let id = self.nodes.len() as u32;
                let same = alike
                    .and_then(|key| self.alike.get(&key).copied())
                    .filter(|&same| {
                        let node = &self.nodes[same as usize];
                        self.class_of(node.0) == self.class_of(parent)
                            && table.get(node.1).eq_apart_from_position(elem)
                    });
                self.class.push(same.unwrap_or(id));
                let style = match same {
                    Some(same) => std::sync::Arc::clone(&self.nodes[same as usize].2),
                    None => {
                        if let Some(key) = alike {
                            self.alike.insert(key, id);
                        }
                        std::sync::Arc::new(make())
                    }
                };
                self.nodes.push((parent, row, style));
                self.index
                    .entry(key)
                    .and_modify(|(_, rest)| rest.push(id))
                    .or_insert((id, Vec::new()));
                id
            }
        };
        if self.row_node.len() <= row.index() {
            self.row_node
                .resize(table.len().max(row.index() + 1), u32::MAX);
        }
        self.row_node[row.index()] = id;
        id
    }
}

/// `chain[k]` の `position: absolute`・`fixed` が、ページではなく祖先の箱を基準にするか。流し込みの
/// 本は祖先の箱を基準に置かないので、そのような要素は流れの中に置く。紙の版面は、[`containing_base`]
/// が祖先の箱を解けるときに、その箱を基準に置く。`absolute` の基準になるのは
/// 位置指定か `transform` のある祖先、`fixed` の基準になるのは `transform` のある祖先。`html` と
/// `body` の箱はほぼページなので数えない。
fn placed_from_an_ancestor(
    chain: &[(u32, std::sync::Arc<ComputedStyle>)],
    refs: &[&ElemRef],
    k: usize,
) -> bool {
    let absolute = chain[k].1.position == Position::Absolute;
    chain.iter().zip(refs).take(k).any(|((_, st), elem)| {
        !matches!(&*elem.tag, "html" | "body")
            && (!st.transform.is_empty() || (absolute && st.position != Position::Static))
    })
}

/// `chain[k]` の位置指定の箱を置けるなら、その基準を作る祖先（外から順）。置けなければ `None`
/// （流れの中に置く）。流し込みの本は、基準が祖先にある箱を流れに残す。紙の版面では、`html` と
/// `body` を除く祖先をすべて返し、位置と大きさが CSS だけで決まるかは [`containing_base`] が見る。
fn containing_ancestors(
    chain: &[(u32, std::sync::Arc<ComputedStyle>)],
    refs: &[&ElemRef],
    rows: &[ElemId],
    k: usize,
    paper: bool,
) -> Option<Ancestors> {
    if !placed_from_an_ancestor(chain, refs, k) {
        return Some(Default::default());
    }
    if !paper {
        return None;
    }
    Some(
        chain
            .iter()
            .zip(refs)
            .zip(rows)
            .take(k)
            .filter(|((_, elem), _)| !matches!(&*elem.tag, "html" | "body"))
            .map(|(((_, st), _), &row)| (row, std::sync::Arc::clone(st)))
            .collect(),
    )
}

/// 区間を流れから外す位置指定の要素の深さと、その基準を作る祖先。流し込みの本は、いちばん外の
/// 要素の中をまとめて置く。紙の版面は、位置指定の入れ子をそれぞれの指定どおりに置くので、
/// いちばん内の要素を取る。
fn out_of_flow_at(
    chain: &[(u32, std::sync::Arc<ComputedStyle>)],
    refs: &[&ElemRef],
    rows: &[ElemId],
    paper: bool,
) -> Option<(usize, Ancestors)> {
    let positioned = |(_, st): &(u32, std::sync::Arc<ComputedStyle>)| {
        matches!(st.position, Position::Absolute | Position::Fixed)
    };
    let k = if paper {
        chain.iter().rposition(positioned)?
    } else {
        chain.iter().position(positioned)?
    };
    containing_ancestors(chain, refs, rows, k, paper).map(|ancestors| (k, ancestors))
}

/// 紙の版面で、段落の途中にある位置指定の行内の要素。中の字と画像は段落から抜いて、
/// この箱の区間にする。
struct InlineBox {
    row: ElemId,
    style: std::sync::Arc<ComputedStyle>,
    ancestors: Ancestors,
    stack: std::sync::Arc<[StackLevel]>,
    /// 箱の書字方向。縦なら `true`。
    vertical: bool,
    /// ページの向きと違うときの、箱の向き。
    writing_override: Option<bool>,
    /// 段落の組み立て中は箱の中身、箱の組み立て中は段落の中身を持つ。
    items: Vec<Item>,
    segments: Vec<Segment>,
    carry: whitespace::Carry,
}

impl InlineBox {
    /// 組み立て中の並びと、この箱が持つ並びを入れ替える。
    fn swap(
        &mut self,
        items: &mut Vec<Item>,
        segments: &mut Vec<Segment>,
        carry: &mut whitespace::Carry,
    ) {
        std::mem::swap(items, &mut self.items);
        std::mem::swap(segments, &mut self.segments);
        std::mem::swap(carry, &mut self.carry);
    }

    fn out_of_flow(&self) -> OutOfFlow {
        OutOfFlow {
            elem: self.row,
            style: std::sync::Arc::clone(&self.style),
            inner_box: false,
            image: false,
            ancestors: self.ancestors.clone(),
            flow: BoxFlow::Out,
            stack: self.stack.clone(),
            row: None,
        }
    }

    /// 段落の指定で作った区間を、この箱の指定に替える。
    fn restyle(&self, segment: &mut Segment) {
        let st = &self.style;
        match segment {
            Segment::Text {
                align,
                background,
                columns,
                hanging,
                trailing,
                block_before,
                block_after,
                heading,
                radius,
                container,
                box_style,
                break_style,
                first_line,
                mark,
                writing_override,
                height,
                ..
            } => {
                *writing_override = self.writing_override;
                *align = st.text_align;
                *background = st.background_color;
                *columns = None;
                // 位置を指定した箱の余白は、箱の置き場が使う。
                *hanging = 0.0;
                *trailing = 0.0;
                *block_before = 0.0;
                *block_after = 0.0;
                *heading = false;
                *radius = st.border_radius;
                *container = None;
                *box_style = style_has_box(st).then(|| Box::new((**st).clone()));
                *break_style = BreakStyle::of(st);
                *height = Some(BlockHeight::paper(st));
                *first_line = None;
                // 表の行の指定は、箱の指定に替えても残す。
                let row = match mark.take().map(|mark| *mark) {
                    Some(SegmentMark::TableRow(spec)) => Some(spec),
                    Some(SegmentMark::OutOfFlow(out)) => out.row,
                    _ => None,
                };
                *mark = Some(Box::new(SegmentMark::OutOfFlow(OutOfFlow {
                    row,
                    ..self.out_of_flow()
                })));
            }
            Segment::Image {
                out_of_flow,
                container,
                ..
            } => {
                *container = None;
                *out_of_flow = Some(Box::new(self.out_of_flow()));
            }
            Segment::PageBreak(..) => {}
        }
    }
}

/// 左右の `margin` がどちらも `auto` か。
fn margins_auto(st: &ComputedStyle) -> bool {
    // 右が 2、左が 8。
    st.margin_auto & (2 | 8) == 2 | 8
}

/// 紙の座標の矩形。高さが CSS だけで決まらなければ `height` は `None`。
#[derive(Clone, Copy)]
struct Frame {
    x: f32,
    y: f32,
    width: f32,
    height: Option<f32>,
}

/// 祖先が作る基準。
struct Base<'a> {
    /// 絶対配置の子の基準（位置指定か `transform` を持つ祖先の padding の箱。無ければ紙）。
    containing: Frame,
    /// 位置の指定が無い子を置く所（いちばん内側の祖先の中身の箱）。
    flow: Frame,
    /// `containing`・`flow` の位置が本文の流れによらず決まる。
    containing_anchored: bool,
    flow_anchored: bool,
    /// 祖先の `opacity` の積。子には継がれないので、置いた項目に掛ける。
    opacity: f32,
    transforms: Vec<BoxTransform<'a>>,
}

/// 変形を持つ祖先と、その矩形 (x, y, 幅, 高さ)。
type BoxTransform<'a> = (&'a ComputedStyle, (f32, f32, f32, f32));

/// 祖先の位置と大きさを外から順に解く。CSS だけで決まらない辺を使う祖先があれば `None`。
fn containing_base<'a>(
    ancestors: &'a [(ElemId, std::sync::Arc<ComputedStyle>)],
    place: &PageBox,
    starts: &FlowStarts,
) -> Option<Base<'a>> {
    let paper = Frame {
        x: 0.0,
        y: 0.0,
        width: place.geo.width,
        height: Some(place.geo.height),
    };
    let mut base = Base {
        containing: paper,
        flow: Frame {
            x: place.body,
            y: place.body,
            width: (place.geo.width - place.body * 2.0).max(0.0),
            height: None,
        },
        containing_anchored: true,
        flow_anchored: false,
        opacity: 1.0,
        transforms: Vec::new(),
    };
    for (row, st) in ancestors {
        let [top, right, bottom, left] = st.inset;
        let [pad_top, pad_right, pad_bottom, pad_left] = st.padding_sides;
        let [border_top, border_right, border_bottom, border_left] = st.border_widths;
        let (pads_x, borders_x) = (pad_left + pad_right, border_left + border_right);
        let (pads_y, borders_y) = (pad_top + pad_bottom, border_top + border_bottom);
        let absolute = matches!(st.position, Position::Absolute | Position::Fixed);
        let relative = matches!(st.position, Position::Relative | Position::Sticky);
        let shift = |start: Option<f32>, end: Option<f32>| {
            if relative {
                start.unwrap_or_else(|| -end.unwrap_or(0.0))
            } else {
                0.0
            }
        };
        let outer = |size: f32, pads: f32, borders: f32| {
            if st.box_sizing == BoxSizing::BorderBox {
                size
            } else {
                size + pads + borders
            }
        };
        // 本文の後ろに始まる流れの中の要素は、組んだときに控えた始まりの位置から置く。
        let start = starts.get(&row.index()).copied().filter(|_| !absolute);
        if let Some(start) = start {
            if place.vertical {
                base.flow.width = (place.geo.width - start - base.flow.x).max(0.0);
            } else {
                base.flow.y = start;
            }
        }
        let frame = if absolute { base.containing } else { base.flow };
        let margins_x = st.margin_left + st.margin_right;
        let explicit = st.width.map(|w| outer(w, pads_x, borders_x));
        let width = match (explicit, left, right) {
            (Some(width), ..) => width,
            (None, Some(l), Some(r)) if absolute => frame.width - l - r - margins_x,
            // 中身に合わせる幅は決まらないので、右の端からは置けない。
            (None, None, Some(_)) if absolute => return None,
            (None, l, _) => frame.width - l.filter(|_| absolute).unwrap_or(0.0) - margins_x,
        }
        .max(0.0);
        let height = st.height.map(|h| outer(h, pads_y, borders_y)).or_else(|| {
            match (top, bottom, frame.height) {
                (Some(t), Some(b), Some(h)) if absolute => {
                    Some((h - t - b - st.margin_top - st.margin_bottom).max(0.0))
                }
                _ => None,
            }
        });
        let centered = margins_auto(st) && explicit.is_some();
        let x = match (left, right) {
            (Some(l), Some(r)) if absolute && centered => {
                frame.x + l + (frame.width - l - r - width) / 2.0
            }
            (Some(l), _) if absolute => frame.x + l + st.margin_left,
            (None, Some(r)) if absolute => frame.x + frame.width - r - st.margin_right - width,
            _ if centered && !absolute => {
                base.flow.x + (base.flow.width - width) / 2.0 + shift(left, right)
            }
            _ if place.vertical => {
                base.flow.x + base.flow.width - st.margin_right - width + shift(left, right)
            }
            _ => base.flow.x + st.margin_left + shift(left, right),
        };
        let y = match (top, bottom) {
            (Some(t), _) if absolute => frame.y + t + st.margin_top,
            (None, Some(b)) if absolute => frame.y + frame.height? - b - st.margin_bottom - height?,
            _ => base.flow.y + st.margin_top + shift(top, bottom),
        };
        if !st.transform.is_empty() {
            base.transforms.push((st, (x, y, width, height?)));
        }
        let padding = Frame {
            x: x + border_left,
            y: y + border_top,
            width: (width - borders_x).max(0.0),
            height: height.map(|h| (h - borders_y).max(0.0)),
        };
        // この祖先の位置が本文の流れによらないのは、積む向きの位置の指定で基準の箱から置く
        // ときは基準の箱の、それ以外は流れの箱の位置がそうであるとき。
        let inset_along = if place.vertical {
            left.is_some() || right.is_some()
        } else {
            top.is_some() || bottom.is_some()
        };
        let anchored = if absolute && inset_along {
            base.containing_anchored
        } else {
            base.flow_anchored
        };
        if st.position != Position::Static || !st.transform.is_empty() {
            base.containing = padding;
            base.containing_anchored = anchored || start.is_some();
        }
        base.flow_anchored = anchored;
        base.flow = Frame {
            x: padding.x + pad_left,
            y: padding.y + pad_top,
            width: (padding.width - pads_x).max(0.0),
            height: padding.height.map(|h| (h - pads_y).max(0.0)),
        };
        base.opacity *= st.opacity.clamp(0.0, 1.0);
    }
    Some(base)
}

/// 祖先の `opacity` を、置いた項目の色に掛ける。
fn fade(items: &mut [DisplayItem], opacity: f32) {
    if opacity >= 1.0 {
        return;
    }
    let alpha = |a: u8| (f32::from(a) * opacity) as u8;
    for item in items {
        match item {
            DisplayItem::Glyph(g) => g.color.a = alpha(g.color.a),
            DisplayItem::Rect(r) => r.color.a = alpha(r.color.a),
            DisplayItem::Image(img) => img.effects_mut().filter.push(FilterFn::Opacity(opacity)),
        }
    }
}

/// 経路の各深さ（先頭から 1 要素目、2 要素目、…）の節の番号とスタイル。
/// 長さは鎖の長さ。1 回の走査で全部の深さが取れる。
fn resolve_chain(
    cache: &mut StyleCache,
    table: &ElemTable,
    css: &StyleSheet,
    resolve_ctx: &ResolveContext,
    root_default: &std::sync::Arc<ComputedStyle>,
    rows: &[ElemId],
    refs: &[&ElemRef],
) -> Vec<(u32, std::sync::Arc<ComputedStyle>)> {
    let position_free = css.selector_relations().position_free();
    let mut out: Vec<(u32, std::sync::Arc<ComputedStyle>)> = Vec::with_capacity(rows.len());
    let mut parent_id = u32::MAX;
    for depth in 1..=rows.len() {
        let parent_style = match out.last() {
            Some((_, st)) => std::sync::Arc::clone(st),
            None => std::sync::Arc::clone(root_default),
        };
        let id = cache.child(table, parent_id, rows[depth - 1], position_free, || {
            css.resolve_step(&refs[..depth], &parent_style, resolve_ctx, depth == 1)
        });
        out.push((id, std::sync::Arc::clone(&cache.nodes[id as usize].2)));
        parent_id = id;
    }
    out
}

/// ルビの中の要素のスタイル。`opacity` は子に継がれないので、`ruby` の要素から `leaf` までの値を
/// 掛けたものにする。
#[allow(clippy::too_many_arguments)]
fn resolve_in_ruby(
    cache: &mut StyleCache,
    table: &ElemTable,
    css: &StyleSheet,
    resolve_ctx: &ResolveContext,
    root_default: &std::sync::Arc<ComputedStyle>,
    leaf: ElemId,
    ruby: ElemId,
    ruby_opacity: f32,
) -> std::sync::Arc<ComputedStyle> {
    if leaf == ruby {
        return resolve_cached(cache, table, css, resolve_ctx, root_default, leaf);
    }
    // `ruby` の直下の要素（`rt` など）は、直前に引いた同じ形の要素があれば、hash を作らずに分け合う。
    let direct = css.selector_relations().position_free() && table.parent(leaf) == Some(ruby);
    let style = match direct
        .then(|| cache.like_last_child(table, ruby, leaf))
        .flatten()
    {
        Some(style) => style,
        None => {
            let style = resolve_cached(cache, table, css, resolve_ctx, root_default, leaf);
            if direct {
                cache.remember_child(ruby, leaf);
            }
            style
        }
    };
    // 区切りは親を分け合うことが多い。親より上の不透明度の積は 1 つ覚えて、親ごとに 1 回だけ
    // たどる。
    let opacity = match table.parent(leaf).filter(|&parent| parent != ruby) {
        None => ruby_opacity * style.opacity,
        Some(parent) => {
            let above = match cache.above {
                Some((of, under, above)) if (of, under) == (parent, ruby) => above,
                _ => {
                    let mut above = 1.0;
                    let mut at = Some(parent);
                    while let Some(id) = at.filter(|&id| id != ruby) {
                        above *= resolve_cached(cache, table, css, resolve_ctx, root_default, id)
                            .opacity;
                        at = table.parent(id);
                    }
                    cache.above = Some((parent, ruby, above));
                    above
                }
            };
            ruby_opacity * style.opacity * above
        }
    };
    if opacity == style.opacity {
        return style;
    }
    cache.copy(&style, Changed::Opacity(opacity.to_bits()))
}

fn resolve_cached(
    cache: &mut StyleCache,
    table: &ElemTable,
    css: &StyleSheet,
    resolve_ctx: &ResolveContext,
    root_default: &std::sync::Arc<ComputedStyle>,
    leaf: ElemId,
) -> std::sync::Arc<ComputedStyle> {
    // 同じ行を引いたことがあれば、節からそのまま返す。
    if let Some(&node) = cache.row_node.get(leaf.index()) {
        if node != u32::MAX {
            return std::sync::Arc::clone(&cache.nodes[node as usize].2);
        }
    }
    let position_free = css.selector_relations().position_free();
    // 親の行を引いてあれば、親の節から 1 段だけ引く。鎖は、スタイルを解くときにだけ作る。
    let parent_node = table.parent(leaf).map(|row| cache.node_of(row));
    if let Some(parent_node) = parent_node.filter(|&node| node != u32::MAX) {
        let parent_style = std::sync::Arc::clone(&cache.nodes[parent_node as usize].2);
        let node = cache.child(table, parent_node, leaf, position_free, || {
            css.resolve_step(&table.chain(leaf).refs(), &parent_style, resolve_ctx, false)
        });
        return std::sync::Arc::clone(&cache.nodes[node as usize].2);
    }
    let chain = table.chain(leaf);
    let rows = chain.ids();
    let refs = chain.refs();
    let mut parent_id = u32::MAX;
    let mut style = std::sync::Arc::clone(root_default);
    for depth in 1..=rows.len() {
        let parent_style = style;
        parent_id = cache.child(table, parent_id, rows[depth - 1], position_free, || {
            css.resolve_step(&refs[..depth], &parent_style, resolve_ctx, depth == 1)
        });
        style = std::sync::Arc::clone(&cache.nodes[parent_id as usize].2);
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
    /// The size of the page across the lines: a taller image keeps its own block.
    cross: f32,
}

/// 根の `svg` の始まりのタグ（`>` の手前まで）。引用符の中の `>` は終わりにしない。
fn svg_root_tag(markup: &str) -> &str {
    let mut quote = None;
    let end = markup.char_indices().find(|&(_, c)| match quote {
        Some(q) => {
            if c == q {
                quote = None;
            }
            false
        }
        None => {
            if c == '"' || c == '\'' {
                quote = Some(c);
            }
            c == '>'
        }
    });
    &markup[..end.map_or(markup.len(), |(at, _)| at)]
}

/// 根の `svg` のタグに `viewBox`・`width`・`height` のどれも無いか。名前は、絵を解く側と同じく
/// 大文字と小文字を区別する。
fn svg_has_no_size(markup: &str) -> bool {
    let tag = svg_root_tag(markup);
    ["viewBox", "width", "height"]
        .iter()
        .all(|name| svg_root_attr(tag, name).is_none())
}

/// 根のタグの、値のある最初の `name` の属性。値は、実体参照を戻さない元の字。
fn svg_root_attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    attributes(tag)
        .find(|a| a.usable && a.name == name)
        .map(|a| a.value)
}

/// `svg` の根の `width`・`height` の値の数と単位。
fn svg_length(value: &str) -> Option<(f32, &str)> {
    let value = value.trim();
    let unit = value
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '+' | '-')))
        .unwrap_or(value.len());
    let number: f32 = value[..unit].parse().ok()?;
    (number.is_finite() && number > 0.0).then_some((number, &value[unit..]))
}

/// 根の `width` が `%` なら、その割合。
fn svg_percent_width(markup: &str) -> Option<f32> {
    let width = svg_root_attr(svg_root_tag(markup), "width")?;
    svg_length(width)
        .filter(|&(_, unit)| unit == "%")
        .map(|(number, _)| number / 100.0)
}

/// 本文に直接書いた `svg` の根の属性のうち、CSS の同じ名前の性質があるもの。順に、色・字の大きさ・
/// 字体・太さ・斜体・字間。
const SVG_ROOT_PROPERTIES: [&str; 6] = [
    "color",
    "font-size",
    "font-family",
    "font-weight",
    "font-style",
    "letter-spacing",
];
const SVG_COLOR: u8 = 1;
const SVG_FONT_SIZE: u8 = 2;
const SVG_FAMILY: u8 = 4;
const SVG_WEIGHT: u8 = 8;
const SVG_STYLE: u8 = 16;
const SVG_SPACING: u8 = 32;

/// 本文の `svg` の字面が使うもの。同じ字面は 1 度だけ調べる。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct SvgUses {
    /// `currentColor` を使う。
    color: bool,
    /// 字（`<text`）を持つ。
    text: bool,
    /// 根のタグに属性のある [`SVG_ROOT_PROPERTIES`]。
    root: u8,
}

impl SvgUses {
    fn of(markup: &str) -> Self {
        let tag = svg_root_tag(markup);
        let root = SVG_ROOT_PROPERTIES
            .iter()
            .enumerate()
            .filter(|(_, name)| svg_root_attr(tag, name).is_some())
            .fold(0, |bits, (i, _)| bits | (1 << i));
        SvgUses {
            color: contains_ignore_case(markup.as_bytes(), b"currentcolor"),
            text: markup.contains("<text"),
            root,
        }
    }
}

/// 本文に直接書いた `svg` が、本文の要素から継ぐ値。
#[derive(Clone, Copy)]
struct SvgContext<'a> {
    /// 要素の字の大きさ。
    font: f32,
    /// 章を解く文脈（`rem` と、大きさの語の基準）。
    resolve: &'a ResolveContext<'a>,
    /// 要素の字の色（`currentColor` の元）。
    color: [u8; 4],
    /// 本文の字が選ぶ家族の名前。欧文の字体があれば先。
    families: &'a [String],
    /// 要素の字の太さ・斜体・字間。
    weight: u16,
    italic: bool,
    letter_spacing: f32,
    /// CSS が `svg` の要素そのものに指定した性質。根の属性より勝たせる。
    declared: u8,
}

/// `bytes` に `needle`（小文字の ASCII）があるか（大文字と小文字を区別しない）。
fn contains_ignore_case(bytes: &[u8], needle: &[u8]) -> bool {
    // 先頭の字だけを先に探す。
    let (first, upper) = (needle[0], needle[0].to_ascii_uppercase());
    bytes
        .iter()
        .enumerate()
        .filter(|&(_, &b)| b == first || b == upper)
        .any(|(at, _)| {
            bytes[at..]
                .get(..needle.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(needle))
        })
}

/// SVG の字体の一覧が家族の名前に直す総称の語（小文字）。
fn is_generic_word(name: &str) -> bool {
    matches!(
        name,
        "serif" | "sans-serif" | "monospace" | "cursive" | "fantasy"
    )
}

/// 字体の名前を、引用符で囲んだ並びにする。引用符の中に書けない名前と、XML で使えない字を持つ名前、
/// 長すぎる名前は落とす。`quote` は、属性の中の引用符の書き方。
fn svg_family_list(families: &[String], quote: &str) -> String {
    const MAX_NAME_BYTES: usize = 256;
    let mut list = String::new();
    for name in families
        .iter()
        .filter(|name| {
            name.len() <= MAX_NAME_BYTES
                && !name
                    .chars()
                    .any(|c| matches!(c, '\'' | '"' | '\\' | '\u{fffe}' | '\u{ffff}') || c < ' ')
        })
        .take(MAX_FAMILY_CANDIDATES + 1)
    {
        if !list.is_empty() {
            list.push_str(", ");
        }
        list.push_str(quote);
        // 属性の値の中の `&`・`<` は、実体参照にする。
        for c in name.chars() {
            match c {
                '&' => list.push_str("&amp;"),
                '<' => list.push_str("&lt;"),
                c => list.push(c),
            }
        }
        list.push_str(quote);
    }
    list
}

/// 本文に直接書いた `svg` を、本文の字を継いで解けるように書き直す。直すものが無ければ `None`。
///
/// ブラウザでは、本文の `svg` は CSS で字の大きさ・色・字体を要素から継ぐ。絵を解く側（usvg）は本文を
/// 知らないので、根に指定の無いものを根の属性として足す。字の大きさは、指定が無ければいつも足す。
/// 根の `font-size` が `em`・`%`・`larger` のように相手のある大きさなら、要素の字を親として CSS と
/// 同じ決まりで px に直す。usvg は `rem` を読まないので、根の `width`・`height` の `em`・`ex`・`rem` も
/// px に直す（中の図形の `rem` は直さない）。色は `currentColor` を使う絵に、字体・太さ・斜体・字間は
/// 字を持つ絵に足す。根の属性がある性質を CSS が `svg` に指定しているときと、`style` に字の大きさが
/// あるときは、CSS が解いた値を `style` の後ろに足して勝たせる。
fn sized_svg(markup: &str, uses: SvgUses, cx: SvgContext<'_>) -> Option<Arc<[u8]>> {
    let tag = svg_root_tag(markup);
    let name_end = tag
        .strip_prefix('<')
        .and_then(|t| t.find(|c: char| c.is_ascii_whitespace() || c == '/'))
        .map(|at| at + 1)?;
    // 値の場所は、`markup` の中の位置で持つ。
    let span = |value: &str| {
        let at = value.as_ptr() as usize - markup.as_ptr() as usize;
        at..at + value.len()
    };
    let style = svg_root_attr(tag, "style");
    let styled_size = style.is_some_and(|v| v.contains("font-size") || v.contains("font:"));
    // `style` の値を囲む引用符が `'` なら、中の名前の引用符は実体参照にする。
    let quote = match style {
        Some(v) if markup.as_bytes()[span(v).start - 1] == b'\'' => "&quot;",
        _ => "'",
    };
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    let relative = |value: &str, parent: f32| {
        let (number, unit) = svg_length(value)?;
        let px = match unit {
            "em" => number * parent,
            "ex" => number * parent * 0.5,
            "rem" => number * cx.resolve.rem_font_size,
            "%" => number / 100.0 * parent,
            _ => return None,
        };
        (px.is_finite() && px > 0.0).then_some(px)
    };
    // 根の字の大きさ。根の `width`・`height` の `em` はこれで解く。
    let mut own = cx.font;
    let mut added = String::new();
    // `style` の後ろに足す宣言。
    let mut css = String::new();
    let declared = |property: u8| uses.root & cx.declared & property != 0;
    let missing = |property: u8| uses.root & property == 0;
    // 数でない大きさは書かない。
    if !cx.font.is_finite() {
    } else if styled_size || declared(SVG_FONT_SIZE) {
        css.push_str(&format!(";font-size:{}px", cx.font));
    } else if let Some(value) = svg_root_attr(tag, "font-size") {
        match svg_length(value) {
            // 絶対の長さは絵の側の単位なので、書き直さない（`pt` は usvg と同じ 96 dpi）。
            Some((number, "" | "px")) => own = number,
            Some((number, "pt")) => own = number * 4.0 / 3.0,
            Some((_, "in" | "cm" | "mm" | "pc" | "q" | "Q")) => {}
            _ => {
                let px = match value.trim() {
                    "inherit" | "unset" => Some(cx.font),
                    other => crate::css::parse_font_size(other, cx.font, cx.resolve),
                };
                if let Some(px) = px.filter(|px| px.is_finite() && *px > 0.0) {
                    own = px;
                    edits.push((span(value), px.to_string()));
                }
            }
        }
    } else {
        added = format!(" font-size=\"{}\"", cx.font);
    }
    for name in ["width", "height"] {
        let Some(value) = svg_root_attr(tag, name) else {
            continue;
        };
        // `%` は、行の中では行の長さに、塊では絵の側の決まりに任せる。
        if value.trim_end().ends_with('%') {
            continue;
        }
        if let Some(px) = relative(value, own) {
            edits.push((span(value), px.to_string()));
        }
    }
    // 根に属性が無ければ属性として、あって CSS の指定があれば `style` の宣言として足す。
    let mut inherit = |property: u8, name: &str, attr: String, value: String| {
        if missing(property) {
            if !attr.is_empty() {
                added.push_str(&format!(" {name}=\"{attr}\""));
            }
        } else if declared(property) {
            css.push_str(&format!(";{name}:{value}"));
        }
    };
    if uses.color {
        let [r, g, b, a] = cx.color;
        let color = if a == 0xff {
            format!("#{r:02x}{g:02x}{b:02x}")
        } else {
            format!("rgba({r},{g},{b},{})", f32::from(a) / 255.0)
        };
        inherit(SVG_COLOR, "color", color.clone(), color);
    }
    if uses.text {
        let list = svg_family_list(cx.families, "'");
        if !list.is_empty() {
            inherit(
                SVG_FAMILY,
                "font-family",
                list,
                svg_family_list(cx.families, quote),
            );
        }
        // 初めの値は、属性としては足さない。
        let unless = |initial: bool, value: &str| match initial {
            true => String::new(),
            false => value.to_string(),
        };
        let weight = cx.weight.to_string();
        inherit(
            SVG_WEIGHT,
            "font-weight",
            unless(cx.weight == 400, &weight),
            weight,
        );
        let slant = if cx.italic { "italic" } else { "normal" };
        inherit(
            SVG_STYLE,
            "font-style",
            unless(!cx.italic, slant),
            slant.into(),
        );
        let letter_spacing = if cx.letter_spacing.is_finite() {
            cx.letter_spacing
        } else {
            0.0
        };
        let spacing = letter_spacing.to_string();
        inherit(
            SVG_SPACING,
            "letter-spacing",
            unless(letter_spacing == 0.0, &spacing),
            format!("{spacing}px"),
        );
    }
    if !css.is_empty() {
        match style {
            Some(value) => {
                let end = span(value).end;
                edits.push((end..end, css));
            }
            None => added.push_str(&format!(" style=\"{}\"", &css[1..])),
        }
    }
    if !added.is_empty() {
        edits.push((name_end..name_end, added));
    }
    if edits.is_empty() {
        return None;
    }
    edits.sort_by_key(|(range, _)| range.start);
    let length = markup.len() + edits.iter().map(|(_, text)| text.len()).sum::<usize>()
        - edits.iter().map(|(range, _)| range.len()).sum::<usize>();
    // 長さの分かる反復から 1 度で確保して、そこへ写す。
    let mut out: Arc<[u8]> = std::iter::repeat_n(0, length).collect();
    let mut to = Arc::get_mut(&mut out)?;
    let mut at = 0;
    let mut copy = |part: &str| {
        let (head, tail) = std::mem::take(&mut to).split_at_mut(part.len());
        head.copy_from_slice(part.as_bytes());
        to = tail;
    };
    for (range, text) in &edits {
        copy(&markup[at..range.start]);
        copy(text);
        at = range.end;
    }
    copy(&markup[at..]);
    Some(out)
}

/// The size an `<img>` takes when it sits in the line of text, or `None` when it keeps its own
/// block: with an effect that needs its own box (`object-fit`, a transform, a shadow, ...), or too big
/// for a line. The size is the CSS size, else the intrinsic size scaled to the one CSS length.
/// With `tall`, an image bigger than a line still sits in the text while it fits across the page and
/// its `display` is inline; the line breaker makes it no wider than the line.
fn small_inline_image(
    image: &ImageHandle,
    style: &ComputedStyle,
    // 指定された幅と高さ。
    size: (Option<f32>, Option<f32>),
    vertical: bool,
    line: LineExtent,
    tall: bool,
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
    let (w, h) = match size {
        (Some(w), Some(h)) => (w, h),
        (Some(w), None) => (w, ih * w / iw),
        (None, Some(h)) => (iw * h / ih, h),
        (None, None) => (iw, ih),
    };
    if !(w > 0.0 && h > 0.0) {
        return None;
    }
    let (along, cross) = if vertical { (h, w) } else { (w, h) };
    let rise = style.baseline_shift * style.font_size;
    // 縦組みの列は、上げ下げした分も幅に要る。
    let need = match vertical {
        true => column_image_width(cross, rise, style.box_align()),
        false => cross,
    };
    if (cross > line.pitch || along > line.length)
        && (!tall || style.flags.own_block() || need > line.cross)
    {
        return None;
    }
    Some((w, h, rise))
}

/// 表のセルの中の画像の大きさ。行の長さとページの高さに収まるように縮め、行内の画像にする。
/// 紙の版面では縮めず、宣言した大きさで置く。
fn cell_image(
    image: &ImageHandle,
    style: &ComputedStyle,
    size: (Option<f32>, Option<f32>),
    vertical: bool,
    length: f32,
    across: f32,
    paper: bool,
) -> Option<(f32, f32, f32)> {
    let (w, h, rise) = small_inline_image(
        image,
        style,
        size,
        vertical,
        LineExtent {
            pitch: f32::INFINITY,
            length: f32::INFINITY,
            cross: f32::INFINITY,
        },
        false,
    )?;
    let (along, cross) = if vertical { (h, w) } else { (w, h) };
    let scale = match paper {
        true => 1.0,
        false => (length / along).min(across / cross).min(1.0),
    };
    Some((w * scale, h * scale, rise))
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
    /// テストで、float の並べ方を切る。
    #[cfg(test)]
    off: bool,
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
        chain: &[(u32, std::sync::Arc<ComputedStyle>)],
        path: &[&ElemRef],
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
                        | Display::InlineTable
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
                    mark: None,
                    ..
                }
            )
        })
    }

    /// 後ろの箱になる要素の添字。`from` から葉までで、いちばん外の `overflow` が `visible` 以外の要素。
    fn beside_depth(chain: &[(u32, std::sync::Arc<ComputedStyle>)], from: usize) -> Option<usize> {
        (from..chain.len()).find(|&k| {
            let st = &chain[k].1;
            st.overflow_x != Overflow::Visible || st.overflow_y != Overflow::Visible
        })
    }

    /// `from` 以降の要素（float の要素とその中）に、`padding` か枠があるか。
    fn has_inset(
        chain: &[(u32, std::sync::Arc<ComputedStyle>)],
        from: usize,
        vertical: bool,
    ) -> bool {
        chain[from..].iter().any(|(_, st)| {
            let (is, ie, cs, ce) = box_insets(st, vertical);
            is + ie + cs + ce > 0.0
        })
    }

    fn observe(
        &mut self,
        chain: &[(u32, std::sync::Arc<ComputedStyle>)],
        path: &[&ElemRef],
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
        let pct = st.margin_pct[idx];
        let gap = if pct.is_finite() {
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
        if cx.off {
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
                | Item::Sideways(..)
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
            for line in break_lines(&measured, TextAlign::Start, 1.0e6, cx.vertical) {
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
            if let Segment::Text { mark, .. } = &mut segments[i] {
                *mark = Some(Box::new(SegmentMark::TextFloat(TextFloatTag {
                    group: open.group,
                    role: if n < open.float_segs.len() {
                        TextFloatRole::Float
                    } else {
                        TextFloatRole::Beside
                    },
                    side: open.side,
                    width,
                    gap: open.gap,
                })));
            }
        }
    }
}

/// 4 辺がそろった `margin` の 1 辺の量。そろわなければ `None`。
fn even_margin(style: &ComputedStyle) -> Option<f32> {
    let sides = [
        style.margin_top,
        style.margin_right,
        style.margin_bottom,
        style.margin_left,
    ];
    sides
        .iter()
        .all(|side| (side - sides[0]).abs() < 0.01)
        .then_some(sides[0])
}

/// 行の向きの余白で、ページの地として扱う `body` か。2 番目の要素が `body` で、`html` に背景が無いか
/// （[`page_ground`] が `body` の背景色をページに広げる）、紙の版面か利用者の背景色がある（箱を作る所が
/// `body` の背景を塗らない）。
fn body_is_ground(body: bool, html: &ComputedStyle, paper_or_user_ground: bool) -> bool {
    body && (paper_or_user_ground || !has_background(html))
}

/// 要素の `padding` を、行の頭と終わりの空きに足すか（箱が持たない要素について）。
///
/// 段落の箱より外の箱で描くのは背景と枠だけなので、本が `padding` を指定した、その 2 つのどちらかを
/// 持つ要素は足さない。影・輪郭・変形・`width` だけの外側の箱は描かれないので足す。既定の余白だけの
/// 要素（`ua_padding`）は、背景や枠があっても足す。章のページの地になる要素（`ground`）の背景は
/// 箱に塗らないので、背景を見ない。箱の木が入ったら外す。
fn adds_line_padding(style: &ComputedStyle, ground: bool) -> bool {
    style.flags.ua_padding() || ((ground || !has_background(style)) && style.border_width <= 0.0)
}

/// 行の頭と終わりに空ける量。組んでいる要素とその祖先の、行の方向の `margin` の和（負の値は
/// 外の余白を引く。本文の外へは出ない）と、[`adds_line_padding`] の要素の `padding` の和。浮かせた要素と位置を指定した要素の余白は、
/// 箱の置き場が使うので足さず、位置を指定した要素より外の余白も届かない。`%` は行の長さに対する割合。
///
/// 段落の箱は一番内側の 1 つだけなので、`boxed` の位置の要素の `padding` は箱が持ち、ここでは足さない。
/// 入れ子のすべての要素の箱が余白を持つようになったら、`padding` を足す所は要らなくなる。`boxed` と
/// `with_padding` の引数も、その時に要らなくなる（箱の木が入ったら外す）。
///
/// 辺は段落の向きで選ぶので、本と向きの違う箱の中の段落には、外の祖先の積む向きの余白も足される。
/// 箱の木が入ったら、向きの変わる要素より外は足さないようにする（箱の木が入ったら外す）。
///
/// 欄の中の字下げ（`cell_lead`）は `padding` を自分で足すので、`with_padding` を外して呼ぶ
/// （箱の木が入ったら外す）。
// 呼び元が 2 つ。埋め込まれないと、表の無い章の命令の数が増える。
#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn line_margins(
    chain: &[(u32, std::sync::Arc<ComputedStyle>)],
    vertical: bool,
    length: f32,
    // 余白を別の所で当てる要素の、`chain` の中の番号。
    skip: Option<usize>,
    paper: bool,
    boxed: Option<usize>,
    with_padding: bool,
    // `chain` の 2 番目が、ページの地になる `body` か（[`body_is_ground`]）。
    ground_body: bool,
) -> (f32, f32) {
    let sides: [usize; 2] = if vertical { [0, 2] } else { [3, 1] };
    let mut sums = [0.0f32; 2];
    // 位置指定か `transform` を持つ祖先があれば、箱はその祖先を基準に置く。
    let mut anchored = false;
    for (at, (_, style)) in chain.iter().enumerate() {
        if matches!(style.position, Position::Absolute | Position::Fixed) {
            // 紙の版面で、祖先がすべて静的で、行の向きの位置の指定が無い箱は、静的な位置に置く。
            // その位置は、祖先の余白を含む。
            let static_place =
                paper && !anchored && sides.iter().all(|&s| style.inset[s].is_none());
            if !static_place {
                sums = [0.0; 2];
            }
            anchored = true;
            continue;
        }
        // 1 番目と 2 番目は `html` と `body`。
        anchored |= at > 1 && (style.position != Position::Static || !style.transform.is_empty());
        if style.float != Float::None {
            // 浮かせたリストは箱を作らないので、既定の余白はここで足す。箱の木が入ったら外す。
            if with_padding && boxed != Some(at) && style.flags.ua_padding() {
                for (sum, &side) in sums.iter_mut().zip(&sides) {
                    *sum += style.padding_sides[side];
                }
            }
            continue;
        }
        let px = [
            style.margin_top,
            style.margin_right,
            style.margin_bottom,
            style.margin_left,
        ];
        for (sum, &side) in sums.iter_mut().zip(&sides) {
            let pct = style.margin_pct[side];
            let value = if pct == crate::css::NOT_PERCENT {
                px[side]
            } else {
                length * pct / 100.0
            };
            if skip != Some(at) && value.is_finite() {
                *sum += value;
            }
            // `html` は常に地。
            let ground = at == 0 || (at == 1 && ground_body);
            if with_padding && boxed != Some(at) && adds_line_padding(style, ground) {
                *sum += style.padding_sides[side];
            }
        }
    }
    let [start, end] = sums.map(|sum| sum.clamp(0.0, length * 0.75));
    (start, end)
}

/// 塊の画像を、行の始まりの端から送る長さ。`margin` の `auto` は余りを受け、長さと `%`（行の長さに
/// 対する割合）は、絵をその分だけ端から離す。両方が長さの右から左の章では、終わりの側を守る。
/// 縦組みは、右から左の章でも上から始める。
fn block_image_shift(style: &ComputedStyle, vertical: bool, length: f32, spare: f32) -> f32 {
    // 行の始まりと終わりの辺。上 0・右 1・下 2・左 3。
    let (start, end) = if vertical { (0, 2) } else { (3, 1) };
    let auto = |side: usize| style.margin_auto & (1 << side) != 0;
    let margin = |side: usize| {
        let px = [
            style.margin_top,
            style.margin_right,
            style.margin_bottom,
            style.margin_left,
        ];
        let pct = style.margin_pct[side];
        let value = if pct == crate::css::NOT_PERCENT {
            px[side]
        } else {
            length * pct / 100.0
        };
        if auto(side) || !value.is_finite() {
            0.0
        } else {
            value.max(0.0)
        }
    };
    let shift = match (auto(start), auto(end)) {
        (true, true) => spare / 2.0,
        (true, false) => spare - margin(end),
        (false, true) => margin(start),
        (false, false) if style.direction_rtl && !vertical => spare - margin(end),
        (false, false) => margin(start),
    };
    shift.clamp(0.0, spare)
}

/// ブロックの行の揃え。右から左のブロックは、行の始まりが右（縦組みは下）になる。
fn flow_align(style: &ComputedStyle, vertical: bool) -> TextAlign {
    if !style.direction_rtl {
        return style.text_align;
    }
    // RTL: inline start is the right edge (horizontal) / bottom (vertical-rl is
    // already right-to-left across columns; within a column start stays top).
    match style.text_align {
        TextAlign::Start if !vertical => TextAlign::End,
        TextAlign::End if !vertical => TextAlign::Start,
        TextAlign::Justify if !vertical => TextAlign::JustifyLastEnd,
        other => other,
    }
}

/// ブロックが行を積む向きに使う長さの、下からの見積もり。横に並ぶ組み方や流れから外れる
/// ブロックは 0 にする。
fn least_block_extent(
    block: &Block,
    chain: &[(u32, std::sync::Arc<ComputedStyle>)],
    refs: &[&ElemRef],
    line_len: f32,
) -> f32 {
    let beside = chain.iter().any(|(_, st)| {
        matches!(
            st.display,
            Display::Flex
                | Display::InlineFlex
                | Display::Grid
                | Display::InlineGrid
                | Display::Table
                | Display::InlineTable
        ) || st.column_count.is_some()
            || st.column_width.is_some()
            || st.float != Float::None
            || matches!(st.position, Position::Absolute | Position::Fixed)
    }) || refs.iter().any(|e| &*e.tag == "table");
    let Some((_, st)) = chain.last().filter(|_| !beside) else {
        return 0.0;
    };
    let chars: usize = block
        .inlines
        .iter()
        .map(|inline| match inline {
            Inline::Text { text, .. } => text.trim().chars().count(),
            Inline::Ruby { base, .. } => base.chars().count(),
            _ => 0,
        })
        .sum();
    if chars == 0 {
        return 0.0;
    }
    // 字は em の 1/4 より狭くなく、行は字の大きさの半分より詰まらないものとする。
    let lines = (chars as f32 * st.font_size * 0.25 / line_len.max(1.0)).max(1.0);
    lines * st.font_size * 0.5
}

/// 背景を除いたスタイル。紙の版面の `html` と `body` の背景は紙の地に描くので、段落の後ろには
/// 敷かない。
fn stripped_of_background(st: &std::sync::Arc<ComputedStyle>) -> std::sync::Arc<ComputedStyle> {
    if st.background_color.is_none()
        && st.background_gradient.is_none()
        && st.background_image.is_none()
    {
        return std::sync::Arc::clone(st);
    }
    let mut own = (**st).clone();
    own.background_color = None;
    own.background_gradient = None;
    own.background_image = None;
    std::sync::Arc::new(own)
}

// 塊を飛ばす条件や counter の順を変える時は、`generated.rs`（読み上げの木）も同じに変える。
#[allow(clippy::too_many_arguments)]
fn chapter_segments(
    shaper: &mut Shaper,
    chapter: usize,
    // 区間にし終えたブロックから手放すので、値で受け取る（章の終わりまで持たない）。
    blocks: Vec<Block>,
    elems: &ElemTable,
    book: &Book,
    run: LayoutRun,
    css: &StyleSheet,
    resolve_ctx: &ResolveContext,
    font_aliases: &FontTable,
    vertical: bool,
    image_cache: &mut ImageCache,
    svg_fonts: &mut SvgFontCache,
    frames: &mut PageFrames,
    pitch: f32,
    height_scale: f32,
    // 紙の版面の流れの中の要素と、その始まりの区間の番号。区間の順。
    flow_marks: &mut Vec<(usize, ElemId)>,
) -> Vec<Segment> {
    let settings = run.settings;
    // 式の点と部品の上限は章ごと。まとめて組んでも、章ごとに組んでも、同じ結果にする。
    shaper.math_dots = shaper::MAX_CHAPTER_DOTS;
    shaper.math_pieces = shaper::MAX_CHAPTER_PIECES;
    shaper.line_heights_seen = false;
    // 中で `run` は行内の組み方の名前に使うので、止める印は別の名前で持つ。
    let run_shared = run.shared;
    let named = run.shared.reads_page_selectors();
    // 行の長さは、ブロックのページの名前で変わる。
    let mut page_name = 0u16;
    let mut geometry = frames.section(run.state, page_name);
    let extent = |geometry: PageGeometry| LineExtent {
        pitch,
        length: if vertical {
            geometry.content_height()
        } else {
            geometry.content_width()
        },
        cross: if vertical {
            geometry.content_width()
        } else {
            geometry.content_height()
        },
    };
    let mut line = extent(geometry);
    let mut segments = Vec::new();
    // `rem` は根の要素（`html`）の字の大きさ。章ごとに根の要素の属性が違うので、章の最初の経路から決める。
    let rooted_ctx = blocks
        .first()
        .map(|b| css.with_root_rem(elems.chain(b.elem).root(), resolve_ctx));
    let resolve_ctx = rooted_ctx.as_ref().unwrap_or(resolve_ctx);
    // 計算済みスタイルは Arc で共有し、ヒット時のパス複製と構造体複製を避ける。
    let mut style_cache = StyleCache::new();
    let root_default = std::sync::Arc::new(ComputedStyle {
        font_size: resolve_ctx.root_font_size,
        text_align: if run_shared.paper {
            TextAlign::Start
        } else {
            TextAlign::Justify
        },
        ..ComputedStyle::default()
    });
    // ::first-line / ::first-letter / ::marker はパスごとにキャッシュする。
    // スタイルシートに該当の擬似要素ルールが無ければ解決自体を省く。
    let has_warichu = warichu::any_in(elems);
    let has_marker = css.has_pseudo("marker");
    let has_first_line = css.has_pseudo("first-line");
    let has_first_letter = css.has_pseudo("first-letter");
    let has_before = css.has_pseudo("before");
    let has_after = css.has_pseudo("after");
    // 経路の値が等しいものは、スタイルの木の同じ節に集まるので、節の番号で引く。
    let mut marker_cache: HashMap<u32, Option<std::sync::Arc<ComputedStyle>>> = HashMap::new();
    let mut first_line_cache: HashMap<u32, Option<std::sync::Arc<ComputedStyle>>> = HashMap::new();
    let mut first_letter_cache: HashMap<u32, Option<std::sync::Arc<ComputedStyle>>> =
        HashMap::new();

    let mut float_cx = TextFloatCx {
        #[cfg(test)]
        off: run.shared.limits.text_float_off,
        vertical,
        line_len: line.length,
        font_size: settings.font_size,
    };
    let mut float_planner = TextFloatPlanner::new();
    // 背景を外した `html` と `body` のスタイル（元のスタイルと組）。ブロックごとに写さない。
    let mut without_background: [Option<(
        std::sync::Arc<ComputedStyle>,
        std::sync::Arc<ComputedStyle>,
    )>; 2] = [None, None];
    let mut list_numbers = list_numbers::ListNumbers::default();
    let mut prev_container_key: Option<String> = None;
    // CSS counters: name -> stack of values (nested scopes).
    let mut counters: HashMap<String, Vec<i64>> = HashMap::new();
    // `open-quote` が開いて閉じていない数。
    let mut quotes_open = 0usize;
    // 適用済みの要素（スタイルの木の節の番号）。経路を複写して覚えない。
    let mut counter_applied: std::collections::HashSet<u32> = std::collections::HashSet::new();
    // Caption deferred for `caption-side: bottom`.
    let mut deferred_caption: Vec<Segment> = Vec::new();
    // 下の題を持つ表。
    let mut deferred_table: Option<ElemId> = None;
    // 直前の表の行と、その区間の番号。
    let mut open_row: Option<(ElemId, usize)> = None;
    // 1 ページ目だけ要るときの、行を積む向きの長さの 2 倍と、そこまでに確かに積んだ長さ。
    let (page_w, page_h) = (settings.page_width, settings.page_height);
    let (line_len, page_extent) = if vertical {
        (page_h, page_w)
    } else {
        (page_w, page_h)
    };
    let first_page = run.shared.first_page_only.then_some(page_extent * 2.0);
    let mut filled = 0.0f32;
    let mut paper_boxes = run_shared
        .paper
        .then(|| paper_boxes::PaperBoxes::new(&blocks, elems));
    let mut marked = std::collections::HashSet::new();
    // `row` の要素の箱を区間にする。`empty` は中身が無いか。
    let box_segment = |row: ElemId, empty: bool, cache: &mut StyleCache| {
        let element = elems.chain(row);
        let rows = element.ids();
        let refs: Vec<&ElemRef> = rows.iter().map(|&id| elems.get(id)).collect();
        let chain = resolve_chain(cache, elems, css, resolve_ctx, &root_default, &rows, &refs);
        paper_boxes::paper_box(
            &chain,
            &refs,
            &rows,
            element.len().checked_sub(1)?,
            empty,
            vertical,
        )
        .map(|mark| paper_boxes::box_segment(chapter, mark))
    };
    // 直前の表の行の指定と要素。指定が替わり、入れ子でもなければ、次の行は別の表。
    let mut last_table: Option<(Arc<TableSpec>, ElemId)> = None;
    // 表の番号ごとの指定。入れ子の表の行は外の表の行と交互に来るので、直前の 1 つでは足りない。
    let mut table_specs: std::collections::HashMap<u32, Arc<TableSpec>> = Default::default();
    // 表の行の集まりとセルの指定は、同じものを続けて作らず共に持つ。
    let mut row_group: Option<Arc<RowGroup>> = None;
    let mut last_row_spec: Option<Arc<RowSpec>> = None;
    // 直前のブロックの祖先の番号と、組んでいる表。表の前後に同じ箱のブロックがあるかを見る。
    // 包む箱（余白や枠を持つ祖先）のある表を、行の来た順に積む。表の外のブロックが来たら下ろす。
    let mut open_tables: Vec<Arc<table::TableSpec>> = Vec::new();
    let mut prev_elem: Option<ElemId> = None;
    let mut cell_spec: Option<Arc<CellSpec>> = None;
    // 直前のセルを作ったスタイルと結合の数。同じなら指定を作り直さない。
    let mut cell_style: Option<(Arc<ComputedStyle>, (usize, usize))> = None;
    for mut block in blocks {
        if run.shared.cancelled() {
            break;
        }
        // 1 ページ目だけ要るときは、確かに 1 ページを超えた所で区間を作るのをやめる。
        if first_page.is_some_and(|room| filled > room) {
            break;
        }
        // 祖先から要素までの各深さのスタイル（1 回の走査で全部の深さを取る）。
        let block_chain = elems.chain(block.elem);
        let block_len = block_chain.len();
        // 根から末尾への行の番号と要素の参照を、ブロックごとに 1 度だけ広げる。
        let block_rows = block_chain.ids();
        let block_refs: Vec<&ElemRef> = block_rows.iter().map(|&id| elems.get(id)).collect();
        let mut chain = resolve_chain(
            &mut style_cache,
            elems,
            css,
            resolve_ctx,
            &root_default,
            &block_rows,
            &block_refs,
        );
        // 紙の版面の `html` と `body` の `transform` は、組み終えた紙の全体に当てる
        // （[`transform_sheet`]）。ここで箱や字に持たせると 2 度当たる。
        if run.shared.paper {
            for ((_, st), elem) in chain.iter_mut().zip(&block_refs).take(2) {
                if matches!(&*elem.tag, "html" | "body") && !st.transform.is_empty() {
                    std::sync::Arc::make_mut(st).transform.clear();
                }
            }
        }
        // 一覧の項目の番号。隠れた項目も、位置を数えるためにここで見る。
        let item_numbers = if block_refs.iter().any(|e| e.tag == "li") {
            let styles: Vec<&ComputedStyle> = chain.iter().map(|(_, st)| &**st).collect();
            list_numbers.number(&block_rows, &block_refs, &styles)
        } else {
            Vec::new()
        };
        // 経路の値が決まる節の番号（スタイルの木の節は、経路の値が等しければ同じ）。
        let block_node = chain.last().map_or(u32::MAX, |(id, _)| *id);
        let block_style = match chain.last() {
            Some((_, st)) => std::sync::Arc::clone(st),
            None => std::sync::Arc::clone(&root_default),
        };
        // 中身を飛ばす要素の塊は、中身の無い要素と同じで何も出さない。
        if block_style.display_none
            || block_style.content_hidden
            || (block_style.visibility_hidden && block_style.visibility_collapse)
        {
            continue;
        }
        if first_page.is_some() {
            #[cfg(test)]
            FIRST_PAGE_BLOCKS.with(|w| w.set(w.get() + 1));
            filled += least_block_extent(&block, &chain, &block_refs, line_len);
        }
        // `display: none` の `<br>` は改行しない。本文の字の位置はそのまま。
        if block
            .inlines
            .iter()
            .any(|i| matches!(i, Inline::Break { .. }))
        {
            block.inlines.retain(|inline| match inline {
                Inline::Break { elem, .. } => {
                    !resolve_cached(
                        &mut style_cache,
                        elems,
                        css,
                        resolve_ctx,
                        &root_default,
                        *elem,
                    )
                    .display_none
                }
                _ => true,
            });
        }
        if run_shared.paper {
            for (((_, st), elem), &row) in chain.iter().zip(&block_refs).zip(&block_rows) {
                // 絶対配置の箱の中は、紙の流れの位置を持たない。
                if matches!(st.position, Position::Absolute | Position::Fixed) {
                    break;
                }
                let holds = matches!(st.position, Position::Relative | Position::Sticky)
                    || !st.transform.is_empty();
                if holds && !matches!(&*elem.tag, "html" | "body") && marked.insert(row) {
                    flow_marks.push((segments.len(), row));
                }
            }
        }
        if let Some(boxes) = paper_boxes.as_mut() {
            for row in boxes.empty_before(block.elem.index(), elems) {
                if boxes.take(row) {
                    segments.extend(box_segment(row, true, &mut style_cache));
                }
            }
            // 段落の区間が飾りを描く要素は、位置指定の箱と、いちばん内の飾りの要素。
            let positioned = out_of_flow_at(&chain, &block_refs, &block_rows, true).map(|(k, _)| k);
            let boxed = chain.iter().rposition(|(_, st)| style_has_box(st));
            for (depth, &row) in block_rows.iter().enumerate() {
                if boxes.take(row) && Some(depth) != positioned && Some(depth) != boxed {
                    segments.extend(box_segment(row, false, &mut style_cache));
                }
            }
        }
        // セルの中の段落・見出し・一覧は、行の区間にまとめて欄の中に並べる。flex・grid・位置指定・
        // 向きの違う箱は、今の組み方のままにする。
        let cell = cell_place(&block_rows, &block_refs).filter(|_| {
            block_style.orthogonal(vertical, resolve_ctx).is_none()
                && chain.iter().all(|(_, st)| {
                    !matches!(st.position, Position::Absolute | Position::Fixed)
                        && !matches!(
                            st.display,
                            Display::Flex
                                | Display::InlineFlex
                                | Display::Grid
                                | Display::InlineGrid
                        )
                })
        });
        // 行の途中ではページを分けられないので、セルの中の改ページと名前付きページは読まない。
        let in_cell = cell.is_some() && block.tag != "tr";
        let named_depth = cell
            .filter(|_| in_cell)
            .map_or(block_refs.len(), |c| c.row_depth);
        // A deferred bottom caption flushes when the table ends.
        // 続けて並ぶ次の表の行や題が来たときも、表は終わっている。
        if !deferred_caption.is_empty()
            && (deferred_table.is_some_and(|table| !block_rows.contains(&table))
                || (block.tag != "caption" && block.tag != "tr" && cell.is_none()))
        {
            segments.append(&mut deferred_caption);
            deferred_table = None;
        }
        let block_segments_start = segments.len();
        let name = if named {
            let used = block_page_name(
                block_refs[..named_depth]
                    .iter()
                    .zip(&chain)
                    .map(|(elem, (_, style))| (elem.tag.as_ref(), &**style)),
            );
            frames.names.id(used)
        } else {
            0
        };
        let renamed = (name != page_name).then_some(name);
        if renamed.is_some() {
            page_name = name;
            geometry = frames.section(run.state, name);
            line = extent(geometry);
            float_cx.line_len = line.length;
        }
        // 前のブロックの後の改ページと名前の変わり目は、1 つの区間にまとめる（空きページより先に
        // 名前を切り替える）。
        let break_before = block_style.page_break_before && !in_cell;
        match segments.last_mut() {
            Some(Segment::PageBreak(parity, last)) if renamed.is_some() => {
                *last = renamed;
                if break_before {
                    *parity = block_style.break_before_parity.or(*parity);
                }
            }
            _ if break_before || renamed.is_some() => {
                let parity = block_style.break_before_parity.filter(|_| break_before);
                segments.push(Segment::PageBreak(parity, renamed));
            }
            _ => {}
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
        if item_numbers.is_empty() {
            counters.remove("list-item");
        } else {
            counters.insert("list-item".to_string(), item_numbers.clone());
        }
        let in_row = block.tag == "tr" || cell.is_some();
        // 行の箱の飾りは、行の要素までから取る。
        let box_len = cell.map_or(block_len, |c| c.row_depth);
        let mut items: Vec<Item> = Vec::new();
        // `items` に送りより背の高い画像を入れたら立てる。区間へ移すときに取る。
        let tall_images = std::cell::Cell::new(false);
        // Default first-line indent: 1em for paragraphs that are not
        // centred or end aligned, unless CSS sets text-indent
        // (an inherited value counts as set, even when it is zero).
        let indent = if let Some(px) = block_style.text_indent {
            // 割合は行分けが解く。ここで足すのは、長さの分だけ。
            if block_style.edges.has(EdgeRules::INDENT_PERCENT) {
                unpack_indent(px).1
            } else {
                px
            }
        } else if !run_shared.paper
            && block.tag == "p"
            && !in_row
            && !matches!(block_style.text_align, TextAlign::Center | TextAlign::End)
        {
            block_style.font_size
        } else {
            0.0
        };
        // セルの中の一覧などの入れ子の余白と `padding` は、行の頭の空きにする。ぶら下げは、
        // その空きより外へ出さない。
        // 右から左の横組みの欄は、行の始まりが右なので、空きは行の終わりの側の指定にする。
        let mut end_inset = 0.0;
        let indent = match cell {
            Some(cell) if in_cell => {
                let lead = cell_lead(
                    &chain[cell.cell_depth.min(chain.len())..],
                    vertical,
                    line.length,
                    run_shared.paper,
                );
                if block_style.direction_rtl && !vertical {
                    end_inset = lead;
                    indent.max(0.0)
                } else {
                    (lead + indent).max(0.0)
                }
            }
            _ => indent,
        };
        if indent != 0.0 {
            // Negative text-indent is the hanging-indent form:
            // first line starts before the wrapped lines.
            items.push(Item::Indent(indent));
        }
        // 行頭の印の項目の数。
        let mut marker_items = 0;
        if block.tag == "li" && block_style.display != Display::Contents {
            // List marker (not part of plain text / search).
            let marker_style = if !has_marker {
                None
            } else if let Some(cached) = marker_cache.get(&block_node) {
                cached.clone()
            } else {
                let resolved = css
                    .resolve_pseudo_with_parent(&block_refs, &block_style, resolve_ctx, "marker")
                    .map(std::sync::Arc::new);
                marker_cache.insert(block_node, resolved.clone());
                resolved
            };
            let effective: &ComputedStyle = marker_style.as_deref().unwrap_or(block_style.as_ref());
            let mut run = RunStyle::from_computed(effective, settings, font_aliases);
            run.share_line_height(effective, &block_style);
            let ordered = block_refs
                .iter()
                .rev()
                .find(|e| matches!(e.tag.as_ref(), "ol" | "ul" | "menu"))
                .is_some_and(|e| e.tag == "ol");
            let number = item_numbers.last().copied().unwrap_or(1);
            // 読めない絵の印は、`list-style-type` の印に戻る。
            let marker_image = block_style.list_style_image.as_deref().and_then(|url| {
                resolve_image_url(url, !block_style.images.as_stored(), book, image_cache)
            });
            let marker = marker_text(
                css,
                &block_style,
                effective,
                elems.get(block.elem),
                &counters,
                ordered,
                number,
                marker_image.is_some(),
            );
            if let Some(image) = marker_image {
                // 高さは 0.9em、幅は絵の比から。横に長い絵は 2em に収める。縦書きでも絵は回さない。
                let ratio = image.width() as f32 / image.height().max(1) as f32;
                let mut height = block_style.font_size * 0.9;
                let width = (height * ratio).min(block_style.font_size * 2.0);
                height = height.min(width / ratio);
                let (advance, cross) = if vertical {
                    (height, width)
                } else {
                    (width, height)
                };
                let rendering = block_style.images.rendering();
                let meta = (rendering != Default::default()).then(|| {
                    Box::new(ImageMeta {
                        rendering,
                        ..Default::default()
                    })
                });
                items.push(Item::InlineImage {
                    image,
                    width,
                    height,
                    advance: advance + block_style.font_size * 0.18,
                    cross,
                    hidden: block_style.visibility_hidden,
                    lift: None,
                    valign: BoxAlign::Baseline,
                    font: 0.0,
                    at: u32::MAX,
                    meta,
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
                // 番号と黒丸の印は、横組みでは後ろを空ける。本が字で指定した印には足さない。
                let written = effective.content.is_some()
                    || block_style.list_style_type.as_deref().is_some_and(|t| {
                        let t = t.trim_start();
                        t.starts_with(['"', '\'']) || t.starts_with("symbols(")
                    });
                let mut marker = marker;
                if !vertical && !written && marker.ends_with(['.', '•', '○', '■']) {
                    marker.push(' ');
                }
                for mut g in shaper.shape(&marker, block_style.font_size, vertical, &run, 0) {
                    g.annotation = true;
                    items.push(Item::Glyph(g));
                }
            }
            marker_items = items.len();
        }

        // Background/border do not inherit in CSS, but a blockquote
        // or note div paints behind its child paragraphs; take the
        // nearest ancestor (including the block itself) that sets
        // each one.
        let mut block_background = None;
        let mut block_columns = None;
        let mut block_radius = 0.0f32;
        let mut box_style_rc: Option<std::sync::Arc<ComputedStyle>> = None;
        let mut box_depth = None;
        // セルの中の塊の区間は行にまとめるので、流れから外す印も行の要素までで決める。
        let out_of_flow_depth = out_of_flow_at(
            &chain[..box_len],
            &block_refs[..box_len],
            &block_rows[..box_len],
            run_shared.paper,
        );
        // 表の行の枠と背景は、行の指定として持ち、区間の箱にはしない。
        let known_tables = table_specs.len();
        // 位置指定や直交の中の行はセルの中の塊をまとめないが、行の指定は持つ。
        let row_depth = cell
            .map(|cell| cell.row_depth)
            .or_else(|| (block.tag == "tr").then_some(chain.len()));
        let row_spec = row_depth.map(|row_depth| {
            let spec = row_spec_of(
                &chain[..row_depth],
                &block_refs[..row_depth],
                settings,
                css,
                resolve_ctx,
                &mut table_specs,
                &mut row_group,
                (vertical, line.length, run.shared.paper),
            );
            shared_row_spec(&mut last_row_spec, spec)
        });
        // このブロックが表の外なら、表は閉じた。包む箱の中にまだ中身があれば、後ろの余白は
        // 表の後ろに足さない。
        let inside = |id: u32| chain.iter().any(|(node, _)| *node == id);
        while let Some(t) = open_tables.pop_if(|t| !inside(t.id)) {
            if inside(t.wrapper_id) {
                t.beside[1].store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
        if let Some(row) = row_spec.as_ref().filter(|row| row.table.wrapper.is_some()) {
            if open_tables
                .last()
                .is_none_or(|t| !Arc::ptr_eq(t, &row.table))
            {
                // 表の指定を作った行（表の最初の行）で、前のブロックが同じ箱にあれば、前の余白は
                // 表の前に足さない。入れ子の表の後で外の表に戻る行は、指定を作らない。
                let wrapper_row = chain
                    .iter()
                    .position(|(node, _)| *node == row.table.wrapper_id)
                    .map(|depth| block_rows[depth]);
                let filled_before = table_specs.len() > known_tables
                    && prev_elem
                        .zip(wrapper_row)
                        .is_some_and(|(prev, wrapper)| elems.chain(prev).ids().contains(&wrapper));
                if filled_before {
                    row.table.beside[0].store(true, std::sync::atomic::Ordering::Relaxed);
                }
                open_tables.push(Arc::clone(&row.table));
            }
        }
        prev_elem = Some(block.elem);
        // 表の指定が替わり、入れ子でもなければ、この行は前の行と別の表の始まり。
        let mut starts_table = row_spec.as_ref().is_some_and(|row| {
            let Some((last, last_elem)) = &last_table else {
                return false;
            };
            if last.id == row.table.id {
                return false;
            }
            // 中の表に入る行は前の表が経路にあり、中の表から戻る行は前の行の経路に今の表がある。
            let nested = chain.iter().any(|(node, _)| *node == last.id)
                || chain
                    .iter()
                    .position(|(node, _)| *node == row.table.id)
                    .is_some_and(|depth| {
                        elems.chain(*last_elem).ids().contains(&block_rows[depth])
                    });
            !nested
        });
        if let Some(row) = &row_spec {
            last_table = Some((Arc::clone(&row.table), block.elem));
        }
        for depth in 1..=box_len {
            if row_spec.is_some() {
                break;
            }
            // A rule draws its own border and background as the line.
            if block.tag == "hr" && depth == block_len {
                break;
            }
            // 表の題は表の箱の外なので、表の枠と背景を題の後ろには塗らない。
            if block_refs[depth - 1].tag == "table"
                && block_refs[depth..block_len]
                    .iter()
                    .any(|e| e.tag == "caption")
            {
                continue;
            }
            let mut st = std::sync::Arc::clone(&chain[depth - 1].1);
            // 根の要素の背景はページの地なので、箱には塗らない。利用者が背景色を選んでいるときは、
            // ページの地と同じに扱う `body` の背景も塗らない。
            let ground = depth == 1
                || (depth == 2
                    && (run_shared.paper || settings.background_color.is_some())
                    && block_refs[1].tag == "body");
            if ground && has_background(&st) {
                let kept = &mut without_background[depth - 1];
                st = match kept {
                    Some((from, bare)) if std::sync::Arc::ptr_eq(from, &st) => {
                        std::sync::Arc::clone(bare)
                    }
                    _ => {
                        let mut bare = (*st).clone();
                        bare.background_color = None;
                        bare.background_gradient = None;
                        bare.background_image = None;
                        let bare = std::sync::Arc::new(bare);
                        *kept = Some((std::sync::Arc::clone(&st), std::sync::Arc::clone(&bare)));
                        bare
                    }
                };
            }
            if st.background_color.is_some() {
                block_background = st.background_color;
            }
            if st.column_count.is_some() || st.column_width.is_some() {
                block_columns = Some(Box::new(MultiColumn::of(&st)));
            }
            if st.border_radius > 0.0 {
                block_radius = st.border_radius;
            }
            if style_has_box(&st) {
                box_style_rc = Some(st);
                box_depth = Some(depth - 1);
            }
        }
        let box_style: Option<Box<ComputedStyle>> =
            box_style_rc.map(|st| Box::new((*st).clone())).or_else(|| {
                let own = if run_shared.paper && block.tag == "body" {
                    stripped_of_background(&block_style)
                } else {
                    std::sync::Arc::clone(match cell {
                        Some(c) => &chain[c.row_depth - 1].1,
                        None => &block_style,
                    })
                };
                (block.tag != "hr" && row_spec.is_none() && style_has_box(&own))
                    .then(|| Box::new((*own).clone()))
            });
        // 箱の余白を持つ要素。`hr` の線の余白は、線の置き方が持つ。
        let boxed = box_depth.or((block.tag == "hr").then(|| box_len.saturating_sub(1)));
        let box_depth = box_depth.or((block.tag != "hr").then(|| box_len.saturating_sub(1)));
        let out_of_flow = || {
            out_of_flow_depth.as_ref().map(|(k, ancestors)| {
                Box::new(OutOfFlow {
                    elem: block_rows[*k],
                    style: std::sync::Arc::clone(&chain[*k].1),
                    inner_box: box_depth.is_some_and(|d| d > *k),
                    image: false,
                    ancestors: ancestors.clone(),
                    flow: BoxFlow::Out,
                    stack: if run_shared.paper {
                        stack_of(&chain, &block_rows, &block_refs, *k)
                    } else {
                        Default::default()
                    },
                    row: row_spec.clone(),
                })
            })
        };
        let first_line_style = if !has_first_line {
            None
        } else if let Some(cached) = first_line_cache.get(&block_node) {
            cached.as_deref().cloned().map(Box::new)
        } else {
            let resolved = css
                .resolve_pseudo_with_parent(&block_refs, &block_style, resolve_ctx, "first-line")
                .map(|style| declared_first_line(style, &block_style, settings))
                .map(std::sync::Arc::new);
            first_line_cache.insert(block_node, resolved.clone());
            resolved.as_deref().cloned().map(Box::new)
        };
        let first_letter_cached = if !has_first_letter {
            None
        } else if let Some(cached) = first_letter_cache.get(&block_node) {
            cached.clone()
        } else {
            let resolved = css
                .resolve_pseudo_with_parent(&block_refs, &block_style, resolve_ctx, "first-letter")
                .map(std::sync::Arc::new);
            first_letter_cache.insert(block_node, resolved.clone());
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
        // 紙の版面の `body` の余白は版面を寄せて取るので、`body` 直下の字には足さない。
        let (margin_before, margin_after) = if in_row || (run_shared.paper && block.tag == "body") {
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
            for depth in 1..=block_len {
                let st = std::sync::Arc::clone(&chain[depth - 1].1);
                if matches!(
                    st.display,
                    Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
                ) {
                    let key = container_key_for(chapter, &block_refs[..depth]);
                    // `display: contents` の包みは項目にならず、その中の要素が項目になる。
                    let item_depth = (depth..block_len)
                        .find(|&k| chain[k].1.display != Display::Contents)
                        .unwrap_or(block_len);
                    let item = if item_depth < block_len {
                        (*chain[item_depth].1).clone()
                    } else {
                        (*block_style).clone()
                    };
                    let new_item = block_len <= item_depth + 1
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
        // flex・grid の中の段落は入れ物が組むので、向きの違う箱にせず、行内の切り替えにする。
        // 紙の版面の位置指定の箱は、入れ物の中でも箱の向きで整形する。
        let writing_override = block_style.orthogonal(vertical, resolve_ctx).filter(|_| {
            container_tag.is_none() || (run_shared.paper && out_of_flow_depth.is_some())
        });
        // 表の行と flex・grid の項目の余白は、入れ物の組み方が決める。
        // `li` などの中の塊の画像と表は、ここで決める行の空きを読まないので、祖先の余白や `padding`
        // の分だけ下がらない。箱の木が入ったら外す。
        let line_margins = if in_row || container_tag.is_some() {
            (0.0, 0.0)
        } else {
            // 紙の版面は、4 辺のそろった `body` の余白をページの余白にするので、足さない。
            let page_margin = (run_shared.paper
                && block_refs.get(1).is_some_and(|e| e.tag == "body")
                && chain
                    .get(1)
                    .is_some_and(|(_, st)| even_margin(st).is_some()))
            .then_some(1);
            line_margins(
                &chain,
                writing_override.unwrap_or(vertical),
                line.length,
                page_margin,
                run_shared.paper,
                boxed,
                true,
                chain.first().is_some_and(|(_, html)| {
                    body_is_ground(
                        block_refs.get(1).is_some_and(|e| e.tag == "body"),
                        html,
                        run_shared.paper || settings.background_color.is_some(),
                    )
                }),
            )
        };
        // 本と向きの違う段落は、中の字をその段落の向きで整形する。行内の切り替えの扱いにすると、
        // 段落の字が 1 つのかたまりになって、折り返せない。
        let page_vertical = vertical;
        let vertical = writing_override.unwrap_or(vertical);
        let mut flushed = 0usize;
        // 段落の後ろに回す行内の箱の区間を除いた、この段落の区間の数。
        let mut own_flushed = 0usize;
        // 行内の箱の中身を組んでいる間は立てる。箱は別のブロックで、段落の字下げを持たない。
        let detached = std::cell::Cell::new(false);
        // 区間の行を分けるときに使う指定の要素。セルの中はセルの要素、flex・grid の中は項目の
        // 要素、ほかは段落の要素。
        let breaker_style: &ComputedStyle = match (cell, container_tag.as_ref()) {
            (Some(c), _) if in_cell => &chain[c.row_depth - 1].1,
            (_, Some(tag)) => &tag.item,
            _ => &block_style,
        };
        // その行分けが字下げの語か割合を持つと、続きの区間にも字下げの長さを渡す。
        let continued = breaker_style.edges.has(EdgeRules::INDENT_HANGING)
            || breaker_style.edges.has(EdgeRules::INDENT_EACH_LINE)
            || breaker_style.edges.has(EdgeRules::INDENT_PERCENT);
        // A block of only no-break or ideographic spaces (and `<br/>`) is a blank line. In
        // vertical text those spaces are `Item::Space`, which has no glyph to make it count.
        let blank_text_block = block
            .inlines
            .iter()
            .any(|i| matches!(i, Inline::Text { .. }))
            && block.inlines.iter().all(|i| match i {
                Inline::Text { text, .. } => text
                    .chars()
                    .all(|c| c.is_ascii_whitespace() || matches!(c, '\u{a0}' | '\u{3000}')),
                Inline::Break { .. } => true,
                _ => false,
            });
        // その空白は本文に字を出さないので、字形はどれも次の字の位置に置き、長さを持たせない。
        // 組版は字の数だけ位置を進めるので、ここでそろえないと次の段落の字の位置に重なる。
        let blank_at = crate::html::is_blank_line_block(&block.inlines)
            .then(|| block.inlines.first().map(Inline::char_offset))
            .flatten()
            .map(|at| u32::try_from(at).unwrap_or(u32::MAX));
        let mut word_runs: Vec<word_runs::WordRun> = Vec::new();
        // セルの中の塊の寄せは、欄の中の指定にする（行の区間の寄せは 1 つしか持てない）。
        let cell_align = Some(flow_align(&block_style, vertical)).filter(|&align| {
            align != TextAlign::Start && cell.is_some_and(|c| block_refs.len() > c.cell_depth)
        });
        // 辞書で語に分ける文字の区切りは、要素の境をまたいで段落の画面の字から引く。
        #[cfg(feature = "complex-scripts")]
        let dictionary_words = complex::DisplayWords::of(&block.inlines);
        let graphemes = graphemes::DisplayGraphemes::of(&block.inlines);
        // 欄が狭くても、行頭の印は本文の最初の字から離さない。印の項目の数は、最初に書き出す
        // 項目にだけ当てはまる。
        let mut after_marker = (in_cell && marker_items > 0).then_some(marker_items);
        let mut flush_text = |segments: &mut Vec<Segment>,
                              items: &mut Vec<Item>,
                              shaper: &mut Shaper,
                              runs: &mut Vec<word_runs::WordRun>,
                              vertical: bool| {
            if let Some(after) = after_marker.filter(|_| !items.is_empty()) {
                after_marker = None;
                let after = after.min(items.len());
                let next = items[after..]
                    .iter_mut()
                    .find(|item| !matches!(item, Item::Indent(_) | Item::Space(_)));
                if let Some(glyph) = next.and_then(Item::first_glyph_mut) {
                    glyph.joined = true;
                }
            }
            if end_inset > 0.0 && items.iter().any(shows_something) {
                items.insert(0, Item::EndInset(end_inset));
                let end = match items.last() {
                    Some(Item::Break(NO_BREAK_OFFSET)) => items.len() - 1,
                    _ => items.len(),
                };
                items.insert(end, Item::EndInset(0.0));
            }
            if let Some(align) = cell_align.filter(|_| items.iter().any(shows_something)) {
                items.insert(0, Item::AlignChange(align, false));
                let end = match items.last() {
                    Some(Item::Break(NO_BREAK_OFFSET)) => items.len() - 1,
                    _ => items.len(),
                };
                items.insert(end, Item::AlignChange(TextAlign::Start, false));
            }
            if let Some(at) = blank_at {
                for item in items.iter_mut() {
                    item.for_each_glyph_mut(|glyph| {
                        if !glyph.annotation {
                            glyph.char_offset = at;
                            glyph.char_len = 0;
                        }
                    });
                }
            }
            word_joins::join_across_items(items, vertical);
            word_runs::split_joined_words(shaper, items, runs, vertical);
            // 先に引く形と比べるテストでは、語も先にすべて断片に割っておく。
            #[cfg(test)]
            if word_runs::eager_for_test() {
                split_each_word(items, split_at_points);
            }
            runs.clear();
            settle_ranges(items);
            settle_ruby_hang(items);
            // Indent/margin alone (e.g. before a floated image)
            // must not consume a column.
            let has_text = items.iter().any(|i| {
                matches!(
                    i,
                    Item::Glyph(_)
                        | Item::Ruby { .. }
                        | Item::Tcy { .. }
                        | Item::Sideways(..)
                        | Item::VerticalRun(_)
                        | Item::Warichu { .. }
                        | Item::Math { .. }
                        | Item::InlineImage { .. }
                        | Item::CellEnd { .. }
                        | Item::Rule { .. }
                )
            });
            // In vertical text a no-break or ideographic space is an `Item::Space`, which has no
            // glyph to make the line count: a block of only those gets a forced break instead.
            if !has_text && blank_text_block && items.iter().any(|i| matches!(i, Item::Space(_))) {
                if let Some(last) = items.len().checked_sub(1) {
                    items.insert(last, Item::Break(NO_BREAK_OFFSET));
                }
            }
            // A forced break (`<br/>`) before the block's closing break is a blank line of its own.
            let meaningful = has_text
                || items
                    .split_last()
                    .is_some_and(|(_, rest)| rest.iter().any(|i| matches!(i, Item::Break(_))));
            if meaningful {
                // 注記の下限は、指定のあるブロックと `Base` でしか使わない。
                let wants_notes = (height_scale > 0.0 && block_style.line_height.is_some())
                    || (settings.line_pitch.is_some()
                        && settings.line_pitch_mode == LinePitchMode::Base);
                let notes = if wants_notes {
                    note_floor(items, vertical)
                } else {
                    0.0
                };
                // セルの中の塊の区間は行にまとめるので、区間の欄は行の要素の物にする。箱の木が入ったら外す。
                let segment_style = match cell {
                    Some(c) if in_cell => &chain[c.row_depth - 1].1,
                    _ => &block_style,
                };
                // 紙の版面の行の高さはブロックが持つので、まとめる前に字へ持たせる。
                // 行の要素と同じ指定の塊は、行の区間の高さで足りる。
                // 箱の木が入ったら外す。
                if in_cell
                    && run_shared.paper
                    && (block_style.line_height != segment_style.line_height
                        || block_style.font_size != segment_style.font_size)
                {
                    keep_line_height(items, Some(BlockHeight::paper(&block_style)));
                    shaper.line_heights_seen = true;
                }
                // 行分けが字下げを足すブロックの続きの区間にも、字下げの長さを渡す。
                let detached = detached.get();
                if !detached && own_flushed > 0 && continued && indent != 0.0 {
                    items.insert(0, Item::Indent(indent));
                }
                segments.push(Segment::Text {
                    inline_heights: {
                        let seen = std::mem::take(&mut shaper.line_heights_seen);
                        debug_assert!(seen || items.iter().all(no_line_height), "印の無い指定");
                        seen
                    },
                    tall_images: tall_images.take(),
                    items: std::mem::take(items),
                    align: flow_align(&block_style, vertical),
                    chapter,
                    background: block_background,
                    table_row: in_row,
                    table_start: std::mem::take(&mut starts_table),
                    clear: segment_style.clear,
                    columns: if block_style.column_span_all {
                        None
                    } else {
                        block_columns.clone()
                    },
                    hanging: line_margins.0,
                    trailing: line_margins.1,
                    block_before: if flushed == 0 {
                        margin_before.clamp(0.0, 10_000.0)
                    } else {
                        0.0
                    },
                    block_after: margin_after.clamp(0.0, 10_000.0),
                    heading: block.is_heading() && !in_cell,
                    notes,
                    height: if run_shared.paper {
                        Some(BlockHeight::paper(segment_style))
                    } else {
                        segment_style
                            .line_height
                            .filter(|_| height_scale > 0.0)
                            .map(|lh| {
                                let font = segment_style.font_size;
                                BlockHeight::new(lh, font, height_scale, notes)
                            })
                    },
                    radius: block_radius,
                    break_inside_avoid: segment_style.break_inside_avoid,
                    break_after_avoid: segment_style.break_after_avoid,
                    orphans: u8::try_from(segment_style.orphans).unwrap_or(u8::MAX),
                    widows: u8::try_from(segment_style.widows).unwrap_or(u8::MAX),
                    container: container_tag.clone().map(|mut tag| {
                        if flushed > 0 {
                            tag.new_item = false;
                        }
                        tag
                    }),
                    writing_override,
                    box_style: box_style.clone(),
                    break_style: {
                        // `auto`・`scroll` の箱の中の折り返さない行は、紙の版面で折り返す。
                        // 表の幅の決め方は変えない。
                        let mut style = BreakStyle::of(&block_style);
                        // 最初の整形行だけ。`::first-letter` と `initial-letter` の字は出さない。
                        if block_style.edges.has(EdgeRules::HANG_FIRST)
                            && !detached
                            && own_flushed == 0
                            && first_letter_style.is_none()
                        {
                            style.flags |= BreakStyle::HANG_FIRST;
                        }
                        if !detached && own_flushed > 0 && continued {
                            style.flags |= BreakStyle::CONTINUED;
                        }
                        if !book.fixed_layout
                            && !in_row
                            && chain.iter().zip(&block_refs).any(|((_, st), elem)| {
                                !matches!(elem.tag.as_str(), "html" | "body") && scrolls(st)
                            })
                        {
                            style.flags &= !BreakStyle::NOWRAP;
                        }
                        style
                    },
                    first_line: first_line_style.clone().filter(|_| !in_cell),
                    mark: out_of_flow()
                        .map(|o| Box::new(SegmentMark::OutOfFlow(*o)))
                        .or_else(|| {
                            row_spec
                                .clone()
                                .map(|spec| Box::new(SegmentMark::TableRow(spec)))
                        }),
                });
                flushed += 1;
                own_flushed += usize::from(!detached);
            }
        };

        // 前の段落の字を、この段落の生成した内容の前後の字にしない。
        shaper.block_chars.clear();
        let seam = seams::Seam { vertical, elems };
        let mut tail = None;
        // このブロックの中の行内の要素が作る counter は、ブロックの終わりで下ろす。
        let block_counters = counter_depths(&counters, &None);
        let mut before_carry = None;
        // ::before generated content.
        if has_before {
            if let Some(before) =
                css.resolve_pseudo_with_parent(&block_refs, &block_style, resolve_ctx, "before")
            {
                let from = items.len();
                let mut generator = Generator {
                    book,
                    css,
                    settings,
                    font_aliases,
                    vertical,
                    line,
                    shaper,
                    image_cache,
                };
                before_carry = generator.push(
                    &before,
                    elems.get(block.elem),
                    &counters,
                    Quotes {
                        open: &mut quotes_open,
                        q: 0,
                    },
                    None,
                    0,
                    &mut items,
                );
                generator.join(
                    &seam,
                    &mut tail,
                    &mut items,
                    from,
                    block.elem,
                    &before,
                    &mut |_| false,
                );
            }
        }
        // `content` on the element itself replaces its children.
        let content_replacement = block_style.content.as_ref().and_then(|content| {
            if replaces_children(content) {
                Some(generated_content(
                    content,
                    Some(elems.get(block.elem)),
                    &counters,
                    css,
                    &block_style,
                    Quotes {
                        open: &mut quotes_open,
                        q: 0,
                    },
                    None,
                ))
            } else {
                None
            }
        });
        let mut first_letter_done = false;
        // 開いている行内の要素（外から内へ）と、そのスタイル。`::before`・`::after` を出入りで出す。
        let mut open: Vec<OpenInline> = Vec::new();
        let mut generated_end = block_start_of(&block);
        // ここまでの字形は段落の印と前の生成した字で、段落の最初の字の位置にあって字を持たない。
        let block_start = block_start_of(&block);
        place_without_chars(&mut items, block_start);
        if let Some(text) = &content_replacement {
            if !text.is_empty() {
                let mut run = RunStyle::from_computed(&block_style, settings, font_aliases);
                run.share_line_height(&block_style, &block_style);
                let from = items.len();
                if vertical {
                    push_vertical_text(shaper, text, block_style.font_size, &run, 0, &mut items);
                } else {
                    push_horizontal_text(shaper, text, block_style.font_size, &run, 0, &mut items);
                }
                // 置き換えた内容は本文の字ではない。位置は段落の最初の字。
                place_without_chars(&mut items[from..], block_start);
            }
        }
        // 空白の処理を、同じブロックの前の本文から引き継ぐ（行の初めは空白を消す）。
        let mut ws_carry = before_carry.unwrap_or(whitespace::Carry::LINE_START);
        // 1 つのブロックが作る項目の数にも、表示項目の上限と同じ値を置く（組版の呼び出し全体の
        // 上限は、ブロックの間でしか調べないので、1 つの段落の中では効かない）。
        // 上限がごく小さくても、字下げのような字でない項目の後ろに最初の字が作れる数は残す。
        // 残った分は、組み終えた後の `keep_within_ceilings` が落とす。
        let block_item_limit = run.shared.limits.items.max(16);
        // 文字のある段落の中の小さい画像は、行の中に置く。
        let block_has_text = block.inlines.iter().any(|i| match i {
            Inline::Text { text, .. } => !text.trim().is_empty(),
            Inline::Ruby { .. } | Inline::Math { .. } => true,
            _ => false,
        });
        // 欧文の中の省略記号とダッシュは、書式の区切りをまたいで前後の字を見る。
        let marks = vertical
            && block.inlines.iter().any(|i| match i {
                Inline::Text { text, .. } => has_mark_to_place(text),
                _ => false,
            });
        if marks {
            body_chars(&block.inlines, &mut shaper.block_chars);
        }
        // 次の字は、画面に出る行内から探す。整形済みの行内の空白と改行は、まとめない字。
        let next_chars = next_hints(&block.inlines, |inline| {
            #[cfg(test)]
            NEXT_VISITED.with(|c| c.set(c.get() + 1));
            let (Inline::Text { ctx, .. }
            | Inline::Ruby { ctx, .. }
            | Inline::Math { ctx, .. }
            | Inline::Image { ctx, .. }
            | Inline::Svg { ctx, .. }
            | Inline::CellEnd { ctx, .. }) = inline
            else {
                return Look::Normal;
            };
            let style = resolve_cached(
                &mut style_cache,
                elems,
                css,
                resolve_ctx,
                &root_default,
                ctx.elem,
            );
            if style.display_none
                || style.content_hidden
                || (style.visibility_hidden && style.visibility_collapse)
            {
                Look::Hidden
            } else if matches!(inline, Inline::Text { .. } | Inline::Ruby { .. })
                && matches!(
                    style.white_space,
                    crate::css::WhiteSpace::Pre
                        | crate::css::WhiteSpace::PreWrap
                        | crate::css::WhiteSpace::PreLine
                )
            {
                Look::Preserved
            } else {
                Look::Normal
            }
        });
        // 開いている割注（要素と、その中身の始まりの項目の番号）。
        let mut open_warichu: Option<warichu::Open> = None;
        // 1 つの項目にまとめた分（割注と式の字形）の数。1 ブロックの項目の上限には、中身の数で数える。
        let mut folded = 0;
        let mut inline_boxes: Vec<InlineBox> = Vec::new();
        let mut in_box: Option<usize> = None;
        // 要素から箱を引く表と、組み立て中でない並びが持つ項目の数。
        let mut box_of_row: HashMap<ElemId, usize> = HashMap::new();
        let mut parked = 0usize;
        // 直前に調べた行内の要素と、それが入る箱。
        let mut last_box: Option<(ElemId, Option<usize>)> = None;
        let block_vertical = vertical;
        for (inline_index, (inline, range)) in block.inline_ranges().enumerate() {
            if content_replacement.is_some() {
                break;
            }
            if run.shared.cancelled() {
                break;
            }
            let element = if has_warichu {
                warichu::element_of(elems, inline)
            } else {
                None
            };
            if items.len() + folded + parked >= block_item_limit {
                run.state
                    .note_cut(LayoutCeiling::BlockItems(run.shared.limits.items));
                break;
            }
            // この行内の要素が入る箱。
            let mut box_target = in_box;
            if run_shared.paper {
                // 改行は `<br>` を囲む要素の中にある。
                let at = match inline.context() {
                    Some(ctx) => Some(ctx.elem),
                    None => elems.parent(inline.elem()),
                };
                let target = match (at, last_box) {
                    (None, _) => None,
                    (Some(at), Some((elem, found))) if elem == at => found,
                    (Some(at), _) => {
                        let found = (|| {
                            let chain = elems.chain(at);
                            let rows = chain.ids();
                            if rows.len() <= block_len {
                                return None;
                            }
                            let refs: Vec<&ElemRef> =
                                rows.iter().map(|&id| elems.get(id)).collect();
                            let styles = resolve_chain(
                                &mut style_cache,
                                elems,
                                css,
                                resolve_ctx,
                                &root_default,
                                &rows,
                                &refs,
                            );
                            let k = styles.iter().rposition(|(_, st)| {
                                matches!(st.position, Position::Absolute | Position::Fixed)
                            })?;
                            // ブロック自身の指定と、位置指定の画像そのものは、別の所で扱う。
                            let image = matches!(inline, Inline::Image { .. } | Inline::Svg { .. });
                            if k < block_len || (image && k + 1 == styles.len()) {
                                return None;
                            }
                            if let Some(&at) = box_of_row.get(&rows[k]) {
                                return Some(at);
                            }
                            let ancestors = containing_ancestors(&styles, &refs, &rows, k, true)?;
                            box_of_row.insert(rows[k], inline_boxes.len());
                            let own = match styles[k].1.writing_mode {
                                Some(ElementWritingMode::Other) | None => vertical,
                                Some(mode) => mode.is_vertical(),
                            };
                            inline_boxes.push(InlineBox {
                                row: rows[k],
                                style: std::sync::Arc::clone(&styles[k].1),
                                ancestors,
                                stack: stack_of(&styles, &rows, &refs, k),
                                vertical: own,
                                writing_override: (own != page_vertical).then_some(own),
                                items: Vec::new(),
                                segments: Vec::new(),
                                carry: whitespace::Carry::LINE_START,
                            });
                            Some(inline_boxes.len() - 1)
                        })();
                        last_box = Some((at, found));
                        found
                    }
                };
                box_target = target;
            }
            let mut vertical = in_box.map_or(block_vertical, |at| inline_boxes[at].vertical);
            if box_target == in_box {
                ws_carry_update(&mut ws_carry, inline);
            }
            // `<hr>`: 前までの本文を 1 つの区間にして、罫線だけの区間を足す。
            // 閉じる要素の `::after` は元の並びに入れるので、並びを入れ替えるのは閉じた後。
            macro_rules! enter_box {
                () => {
                    if box_target != in_box {
                        parked += items.len();
                        if let Some(at) = in_box {
                            inline_boxes[at].swap(&mut items, &mut segments, &mut ws_carry);
                        }
                        if let Some(at) = box_target {
                            inline_boxes[at].swap(&mut items, &mut segments, &mut ws_carry);
                        }
                        parked = parked.saturating_sub(items.len());
                        in_box = box_target;
                        detached.set(in_box.is_some());
                        tail = None;
                        vertical = in_box.map_or(block_vertical, |at| inline_boxes[at].vertical);
                    }
                };
            }
            if crate::html::is_rule_mark(elems, inline) {
                enter_box!();
                ws_carry = whitespace::Carry::LINE_START;
                if let Inline::Text { ctx, .. } = inline {
                    let rule_style = resolve_cached(
                        &mut style_cache,
                        elems,
                        css,
                        resolve_ctx,
                        &root_default,
                        ctx.elem,
                    );
                    if !(rule_style.display_none || rule_style.visibility_hidden) {
                        flush_text(&mut segments, &mut items, shaper, &mut word_runs, vertical);
                        items.extend(rule_item(&rule_style, settings, font_aliases, vertical));
                        items.push(Item::Break(NO_BREAK_OFFSET));
                        flush_text(&mut segments, &mut items, shaper, &mut word_runs, vertical);
                    }
                }
                continue;
            }
            macro_rules! generator {
                () => {
                    Generator {
                        book,
                        css,
                        settings,
                        font_aliases,
                        vertical,
                        line,
                        shaper: &mut *shaper,
                        image_cache: &mut *image_cache,
                    }
                };
            }
            macro_rules! around {
                ($at:expr) => {
                    Around {
                        elems,
                        resolve_ctx,
                        counters: &mut counters,
                        quotes_open: &mut quotes_open,
                        ws_carry: &mut ws_carry,
                        warichu: &open_warichu,
                        at: $at,
                        items: &mut items,
                        seam: &seam,
                        tail: &mut tail,
                        edge: &mut |id| {
                            let style = resolve_cached(
                                &mut style_cache,
                                elems,
                                css,
                                resolve_ctx,
                                &root_default,
                                id,
                            );
                            seams::has_inline_edge(&style, vertical)
                        },
                    }
                };
            }
            // 割注の要素とその中の要素の生成した内容は、割注の中に入れる。割注の外の要素を閉じる
            // 前には割注をまとめ、割注の要素は、その `::before` の前で開く。
            macro_rules! close_inline {
                ($closed:expr, $at:expr) => {{
                    let closed = $closed;
                    let outside = open_warichu
                        .as_ref()
                        .is_some_and(|w| !elems.chain(closed.id).ids().contains(&w.element));
                    if outside {
                        if let Some(open) = open_warichu.take() {
                            folded += open.close(&mut items, &mut word_runs);
                            tail = None;
                        }
                    }
                    closed.after(&mut generator!(), &mut around!($at));
                }};
            }
            macro_rules! open_warichu_for {
                ($element:expr) => {{
                    let mut style_of = |id| {
                        resolve_cached(&mut style_cache, elems, css, resolve_ctx, &root_default, id)
                    };
                    tail = None;
                    open_warichu = Some(warichu::Open::new(
                        elems,
                        $element,
                        items.len(),
                        &mut style_of,
                    ));
                }};
            }
            let leaf = (has_before || has_after)
                .then(|| generated_leaf(elems, inline))
                .flatten();
            let ids = leaf.map_or_else(Vec::new, |leaf| elems.chain(leaf).ids());
            let inner = ids.get(block_len..).unwrap_or_default();
            let common = match leaf {
                Some(_) => open
                    .iter()
                    .zip(inner)
                    .take_while(|(o, id)| o.id == **id)
                    .count(),
                None => open.len(),
            };
            while open.len() > common {
                if let Some(closed) = open.pop() {
                    close_inline!(closed, generated_end);
                }
            }
            if open_warichu.as_ref().map(|w| w.element) != element {
                if let Some(open) = open_warichu.take() {
                    folded += open.close(&mut items, &mut word_runs);
                    // まとめた割注の中の字は、外の字と詰めない。
                    tail = None;
                }
            }
            if box_target != in_box {
                enter_box!();
                ws_carry_update(&mut ws_carry, inline);
            }
            // これから開く要素の中に割注の要素があれば、外の要素の `::before` の後で開く。
            let mut pending = element.filter(|_| open_warichu.is_none());
            if leaf.is_some() {
                for &id in &inner[common..] {
                    let style = resolve_cached(
                        &mut style_cache,
                        elems,
                        css,
                        resolve_ctx,
                        &root_default,
                        id,
                    );
                    if pending == Some(id) {
                        pending = None;
                        open_warichu_for!(id);
                    }
                    let hidden = open.last().is_some_and(|o| o.hidden) || style.display_none;
                    let outer = open.last().map_or(&block_counters, |o| &o.counters);
                    if !hidden {
                        apply_inline_counters(&style, &mut counters, outer);
                    }
                    let linked = elems
                        .chain(id)
                        .ids()
                        .iter()
                        .any(|&e| elems.get(e).tag == "a");
                    let mut opened = OpenInline {
                        id,
                        style,
                        hidden,
                        link: linked.then(|| inline_link(inline)).flatten(),
                        counters: outer.clone(),
                    };
                    if has_before {
                        opened.before(&mut generator!(), &mut around!(inline.char_offset()));
                    } else {
                        opened.counters = counter_depths(&counters, &opened.counters);
                    }
                    open.push(opened);
                }
                // セルの終わりの前に、セル自身の `::after` まで出す。
                if matches!(inline, Inline::CellEnd { .. }) {
                    while let Some(closed) = open.pop() {
                        close_inline!(closed, range.end().get());
                    }
                }
                generated_end = range.end().get();
            }
            if let Some(element) = pending {
                open_warichu_for!(element);
            }
            // 隠した要素の字でないものも組まない（字は下の腕で見る）。
            if let Inline::Ruby { ctx, .. }
            | Inline::Math { ctx, .. }
            | Inline::Image { ctx, .. }
            | Inline::Svg { ctx, .. }
            | Inline::CellEnd { ctx, .. } = inline
            {
                let style = resolve_cached(
                    &mut style_cache,
                    elems,
                    css,
                    resolve_ctx,
                    &root_default,
                    ctx.elem,
                );
                // 画像などの置換要素は、`display: contents` でも出ない。
                // 中身を飛ばすセルは、区切りだけを残して列の場所を保つ。
                if style.display_none
                    || (style.content_hidden && !matches!(inline, Inline::CellEnd { .. }))
                    || (style.display == Display::Contents
                        && matches!(inline, Inline::Image { .. } | Inline::Svg { .. }))
                {
                    continue;
                }
            }
            ws_carry_update(&mut ws_carry, inline);
            match inline {
                Inline::Text {
                    text,
                    ctx,
                    plain,
                    char_offset,
                } => {
                    let before = PlainBefore::new(plain, text);
                    // 項目は 1 文字に 1 つ以上できるので、残りの項目の数より長い本文は、
                    // その長さ（バイト）で切る。
                    let room = block_item_limit.saturating_sub(items.len() + folded + parked);
                    let keep = text.floor_char_boundary(room);
                    if keep < text.len() {
                        run.state
                            .note_cut(LayoutCeiling::BlockItems(run.shared.limits.items));
                    }
                    let text = &text[..keep];
                    let style = resolve_cached(
                        &mut style_cache,
                        elems,
                        css,
                        resolve_ctx,
                        &root_default,
                        ctx.elem,
                    );
                    if style.display_none
                        || style.content_hidden
                        || (style.visibility_hidden && style.visibility_collapse)
                    {
                        continue;
                    }
                    let style = warichu::scaled(&open_warichu, style);
                    let ctx_node = style_cache.node_of(ctx.elem);
                    let mut run = RunStyle::from_computed(&style, settings, font_aliases);
                    run.share_line_height(&style, &block_style);
                    let own_box = in_box.map(|at| &inline_boxes[at]);
                    // 紙の版面の字は、自分を囲む箱と同じ指定なら値を持たない。
                    if let Some(own) = own_box.filter(|_| run_shared.paper) {
                        run.share_line_height(&style, &own.style);
                    }
                    // セルの背景は表が塗るので、セルの字の後ろにも塗らない。
                    if ctx_node == block_node
                        || own_box.is_some_and(|b| b.row == ctx.elem)
                        || (in_row && matches!(elems.get(ctx.elem).tag.as_str(), "td" | "th"))
                    {
                        // Block background paints as a box; the
                        // inline run must not paint it again
                        // behind each glyph.
                        run.paint.background = None;
                    }
                    // 見えない字は押せないようにする。
                    run.paint.link = ctx
                        .link
                        .as_ref()
                        .filter(|_| !style.visibility_hidden)
                        .cloned();
                    // 本に `q::before`・`q::after` の内容があれば、読み取りが置いた「」は重ねない。
                    if (has_before || has_after)
                        && q_mark_is_replaced(css, elems, ctx.elem, text, &style, resolve_ctx)
                    {
                        continue;
                    }
                    let substituted = q_quote_by_depth(elems, ctx.elem, text, &style);
                    let text = substituted.as_deref().unwrap_or(text);
                    let pre = matches!(
                        style.white_space,
                        crate::css::WhiteSpace::Pre | crate::css::WhiteSpace::PreWrap
                    );
                    let tab_width = (style.tab_size.round() as usize).clamp(1, 32);
                    let next_hint = next_chars[inline_index];
                    // 改行・タブ・続いた空白は CSS Text 3 の決まりで処理する。
                    // 字の位置は、本文の字の印（[`PlainBefore`]）から引く。
                    let ws_runs: Vec<whitespace::Run> = if pre {
                        let mut raw = String::with_capacity(text.len());
                        // 組む字が、行内の何字目から来たか。
                        let mut raws = Vec::with_capacity(text.len());
                        for (index, c) in text.chars().enumerate() {
                            raw.push(if c == '\t' { ' ' } else { c });
                            raws.push(index);
                        }
                        if !raw.is_empty() {
                            ws_carry = whitespace::Carry {
                                at_space: false,
                                prev: raw.chars().last(),
                                broke: false,
                            };
                        }
                        vec![whitespace::Run::from_raws(raw, &raws)]
                    } else {
                        let mode = if style.white_space == crate::css::WhiteSpace::PreLine {
                            whitespace::Mode::PreLine
                        } else {
                            whitespace::Mode::Collapse
                        };
                        whitespace::process(text, mode, tab_width, &mut ws_carry, next_hint)
                    };
                    // `pre` 系では本文の改行を行の区切りにする。改行は本文の字に数えない。
                    let keeps_newlines = matches!(
                        style.white_space,
                        crate::css::WhiteSpace::Pre
                            | crate::css::WhiteSpace::PreWrap
                            | crate::css::WhiteSpace::PreLine
                    );
                    let ws_runs = if keeps_newlines {
                        split_runs_at_newlines(ws_runs)
                    } else {
                        ws_runs
                    };
                    let inline_from = items.len();
                    shaper.keep_blanks = pre;
                    for ws_run in ws_runs {
                        if run_shared.cancelled() {
                            break;
                        }
                        if keeps_newlines && ws_run.text == "\n" {
                            // 本文の字に数える改行はその位置を、数えない改行は次の字の位置に印を付けて渡す。
                            let at = *char_offset + before.at(ws_run.offset) as usize;
                            let uncounted = !before.is_counted(ws_run.offset);
                            // 位置が範囲に入らない（章が 20 億字を超える）改行は、ブロックの境と
                            // 区別せず、字下げを段落の頭から数え直す。`br` も同じ。
                            items.push(Item::Break(
                                u32::try_from(at)
                                    .ok()
                                    .filter(|&at| at < UNCOUNTED_BREAK)
                                    .map_or(NO_BREAK_OFFSET, |at| {
                                        if uncounted {
                                            at | UNCOUNTED_BREAK
                                        } else {
                                            at
                                        }
                                    }),
                            ));
                            continue;
                        }
                        let raw: std::borrow::Cow<'_, str> =
                            if style.white_space == crate::css::WhiteSpace::Nowrap {
                                ws_run.text.replace(' ', "\u{00a0}").into()
                            } else {
                                ws_run.text.as_str().into()
                            };
                        let char_offset = &(*char_offset + before.at(ws_run.offset) as usize);
                        let items_before = items.len();
                        // 約物の詰めを掛ける境。頭の 1 字の指定が分かれると、その後ろへ進める。
                        let mut join_from = items_before;
                        let t = apply_text_transform(&raw, &style);
                        // 組む文字列の番号が本文の位置とずれるときの、各字の出どころ。
                        let changes_length = style.small_caps
                            || style.text_transform != crate::css::TextTransform::None;
                        let flags = (changes_length
                            || before.0.is_some()
                            || !ws_run.is_contiguous())
                        .then(|| {
                            let flags = before.positions(ws_run.raws());
                            if changes_length {
                                expand_flags(&flags, transformed_char_counts(&raw, &style))
                            } else {
                                flags
                            }
                        });
                        if marks {
                            shaper.plain = flags
                                .as_ref()
                                .map(|flags| PlainPositions::new(*char_offset, flags));
                        }
                        // 小型大文字を大文字で組んだか（割注などの先に決まる組み方は、そのまま組む）。
                        let mut upper_cased = false;
                        #[allow(clippy::unnecessary_unwrap)]
                        if !first_letter_done
                            && first_letter_style.is_some()
                            && t.chars().next().is_some_and(|c| !c.is_whitespace())
                        {
                            let fl = first_letter_style.as_ref().expect("checked");
                            first_letter_done = true;
                            let mut fl_run = RunStyle::from_computed(fl, settings, font_aliases);
                            fl_run.share_line_height(fl, &block_style);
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
                                seam.join(
                                    &mut tail,
                                    shaper,
                                    &mut items,
                                    join_from,
                                    ctx.elem,
                                    seams::Trim::of(&fl_run, vertical),
                                    false,
                                    |id| {
                                        let style = resolve_cached(
                                            &mut style_cache,
                                            elems,
                                            css,
                                            resolve_ctx,
                                            &root_default,
                                            id,
                                        );
                                        seams::has_inline_edge(&style, vertical)
                                    },
                                );
                                join_from = items.len();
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
                                seam.join(
                                    &mut tail,
                                    shaper,
                                    &mut items,
                                    join_from,
                                    ctx.elem,
                                    seams::Trim::of(&fl_run, vertical),
                                    false,
                                    |id| {
                                        let style = resolve_cached(
                                            &mut style_cache,
                                            elems,
                                            css,
                                            resolve_ctx,
                                            &root_default,
                                            id,
                                        );
                                        seams::has_inline_edge(&style, vertical)
                                    },
                                );
                                join_from = items.len();
                                push_horizontal_text(
                                    shaper,
                                    &rest,
                                    style.font_size,
                                    &run,
                                    *char_offset + 1,
                                    &mut items,
                                );
                            }
                        } else if vertical
                            && style.text_combine_upright
                            && tcy_applies(&t, style.text_combine_max_digits)
                        {
                            items.push(shaper.shape_tcy(&t, style.font_size, &run, *char_offset));
                        } else if style.orthogonal(vertical, resolve_ctx).is_some() {
                            // Inline writing-mode switch.
                            if vertical {
                                // Horizontal span in vertical text:
                                // sideways run.
                                items.push(Item::Sideways(
                                    shaper.shape(&t, style.font_size, false, &run, *char_offset),
                                    None,
                                ));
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
                            upper_cased = true;
                            // 大文字にすると字が増えることがあるので、この道では直し方も広げる。
                            if let (true, Some(flags)) = (marks, flags.as_ref()) {
                                let counts = t.chars().map(|c| c.to_uppercase().count());
                                let flags = expand_flags(flags, counts);
                                shaper.plain = Some(PlainPositions::new(*char_offset, &flags));
                            }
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
                                        // 大文字にすると字が増えることがある（ß は SS）。
                                        let len = run_text.to_uppercase().chars().count();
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
                        #[cfg(feature = "complex-scripts")]
                        if let Some(words) = &dictionary_words {
                            let raws: Vec<usize> = ws_run.raws().collect();
                            words.mark(
                                &mut items[items_before..],
                                inline_index,
                                &raws,
                                *char_offset,
                            );
                        }
                        if let Some(graphemes) = &graphemes {
                            let raws: Vec<usize> = ws_run.raws().collect();
                            graphemes.mark(
                                &mut items[items_before..],
                                inline_index,
                                &raws,
                                *char_offset,
                            );
                        }
                        // 組んだ文字列の番号で付いた位置を、本文の位置へ直す。
                        shaper.plain = None;
                        if let Some(mut flags) = flags {
                            if upper_cased {
                                flags = expand_flags(
                                    &flags,
                                    t.chars().map(|c| c.to_uppercase().count()),
                                );
                            }
                            to_plain_positions(&mut items[items_before..], *char_offset, &flags);
                        }
                        seam.join(
                            &mut tail,
                            shaper,
                            &mut items,
                            join_from,
                            ctx.elem,
                            seams::Trim::of(&run, vertical),
                            false,
                            |id| {
                                let style = resolve_cached(
                                    &mut style_cache,
                                    elems,
                                    css,
                                    resolve_ctx,
                                    &root_default,
                                    id,
                                );
                                seams::has_inline_edge(&style, vertical)
                            },
                        );
                        // 語が項目をまたぐときに辞書を引き直せるように、本文の字を覚える。
                        let word_lang = run.shape.word_lang.or(shaper.word_lang());
                        if word_lang.is_some_and(|lang| {
                            shaper.dictionaries().of(lang).is_some()
                                && (lang != hyphenate::WordLang::CJK
                                    || raw.bytes().any(|b| b.is_ascii_graphic()))
                        }) {
                            let chars = if before.0.is_some() || !ws_run.is_contiguous() {
                                plain_chars(&raw, &before.positions(ws_run.raws()))
                            } else {
                                raw.chars().collect()
                            };
                            let mut entry = word_runs::WordRun {
                                items: items_before..items.len(),
                                base: *char_offset,
                                chars,
                                style: run.clone(),
                                lazy: None,
                            };
                            if vertical {
                                entry.lazy = word_runs::mark(
                                    shaper,
                                    &mut items[items_before..],
                                    &entry,
                                    raw.contains('\u{ad}'),
                                );
                            }
                            word_runs.push(entry);
                        }
                    }
                    keep_within(&mut items[inline_from..], *char_offset, range.end().get());
                    shaper.keep_blanks = false;
                    if pre {
                        keep_spaces(&mut items[inline_from..], text, style.tab_size);
                    }
                }
                Inline::Ruby {
                    base,
                    rt,
                    ctx,
                    runs: ruby_runs,
                    plain,
                    char_offset,
                } => {
                    let before = PlainBefore::new(plain, base);
                    let style = resolve_cached(
                        &mut style_cache,
                        elems,
                        css,
                        resolve_ctx,
                        &root_default,
                        ctx.elem,
                    );
                    let style = style_cache.in_warichu(&open_warichu, style);
                    let mut run = style_cache.look(&style, &block_style, settings, font_aliases);
                    // 見えない字は押せないようにする。
                    run.paint.link = ctx
                        .link
                        .as_ref()
                        .filter(|_| !style.visibility_hidden)
                        .cloned();
                    // 読みの大きさは `rt` の指定に、読み手の読みの大きさを掛ける（既定の指定は
                    // 親の半分）。
                    let reading_scale = settings.ruby_scale / 0.5;
                    let mut rt_glyphs = Vec::new();
                    // 読みを置く側は、読みの指定で決める（継承するので、`ruby` に書いた指定も届く）。
                    let mut under = None;
                    if settings.ruby_visible {
                        // 読みの全部が 1 つの要素の中にある形は、区切りを持たず要素だけを持つ。
                        let only;
                        let reading = ruby_runs.reading();
                        let rt_runs = match reading {
                            Some(elem) => {
                                only = [crate::html::BaseRun {
                                    start: 0,
                                    ctx: crate::html::InlineContext { elem, link: None },
                                }];
                                &only[..]
                            }
                            None => ruby_runs.rt(),
                        };
                        if rt_runs.is_empty() {
                            rt_glyphs = shaper.shape(
                                rt,
                                style.font_size * settings.ruby_scale,
                                vertical,
                                &run,
                                *char_offset,
                            );
                        }
                        let mut from = 0;
                        // 区切りの始まりは増える順なので、読みの字は 1 回だけたどる。
                        let mut chars = rt.char_indices();
                        let mut passed = 0;
                        let mut read = 0;
                        for (i, rt_run) in rt_runs.iter().enumerate() {
                            let to = rt_runs.get(i + 1).map_or(rt.len(), |next| {
                                let byte = chars.nth(next.start - passed).map(|c| c.0);
                                passed = next.start + 1;
                                byte.unwrap_or(rt.len())
                            });
                            let text = &rt[from..to];
                            from = to;
                            // 字形は読みの中の字の番号を持つ（組の境と、要素の足す字を置く所に使う）。
                            let at = *char_offset + read;
                            if rt_runs.len() > 1 {
                                read += text.chars().count();
                            }
                            let own = resolve_in_ruby(
                                &mut style_cache,
                                elems,
                                css,
                                resolve_ctx,
                                &root_default,
                                rt_run.ctx.elem,
                                ctx.elem,
                                style.opacity,
                            );
                            if own.display_none {
                                continue;
                            }
                            under.get_or_insert(own.ruby_under);
                            let own = style_cache.in_warichu(&open_warichu, own);
                            let mut look = style_cache.look(&own, &own, settings, font_aliases);
                            // 読みの中だけのリンクは、読みの字に付ける。ほかはルビのリンク。
                            look.paint.link = if reading.is_some() || rt_run.ctx.link == ctx.link {
                                run.paint.link.clone()
                            } else {
                                rt_run
                                    .ctx
                                    .link
                                    .as_ref()
                                    .filter(|_| !own.visibility_hidden)
                                    .cloned()
                            };
                            rt_glyphs.append(&mut shaper.shape(
                                text,
                                own.font_size * reading_scale,
                                vertical,
                                &look,
                                at,
                            ));
                        }
                    }
                    // 親の字の空白と改行は、本文と同じ決まりでまとめる。整形済みはそのまま組む。
                    // 親の字の中の `<br>` の番号を、行を改める物と `display: none` の物に分ける。
                    let (mut shown_breaks, mut hidden_breaks) = (Vec::new(), Vec::new());
                    for &(at, elem) in ruby_runs.breaks() {
                        let own = resolve_cached(
                            &mut style_cache,
                            elems,
                            css,
                            resolve_ctx,
                            &root_default,
                            elem,
                        );
                        if own.display_none {
                            hidden_breaks.push(at);
                        } else {
                            shown_breaks.push(at);
                        }
                    }
                    let runs = if matches!(
                        style.white_space,
                        crate::css::WhiteSpace::Pre
                            | crate::css::WhiteSpace::PreWrap
                            | crate::css::WhiteSpace::PreLine
                    ) {
                        ws_carry = whitespace::Carry {
                            at_space: false,
                            prev: base.chars().last(),
                            broke: false,
                        };
                        let raws: Vec<usize> = (0..base.chars().count()).collect();
                        vec![whitespace::Run::from_raws(base.clone(), &raws)]
                    } else {
                        process_ruby_base(
                            base,
                            &shown_breaks,
                            &hidden_breaks,
                            &mut ws_carry,
                            next_chars[inline_index],
                        )
                    };
                    // 親の字の終わりの空白（`<rt>` や `</ruby>` の前の改行と字下げ）は、ルビの箱の外の
                    // 本文として後ろに置く。
                    let (runs, tail) = if matches!(
                        style.white_space,
                        crate::css::WhiteSpace::Pre
                            | crate::css::WhiteSpace::PreWrap
                            | crate::css::WhiteSpace::PreLine
                    ) {
                        (runs, Vec::new())
                    } else {
                        split_trailing_spaces(runs)
                    };
                    // 外に置いた空白の分は、読みが持つ親の字の範囲に入れない。
                    let outside = tail
                        .iter()
                        .flat_map(whitespace::Run::raws)
                        .filter(|&raw| before.is_counted(raw))
                        .count();
                    // 親の字の途中で要素が変わる所は、要素ごとの指定とリンクで整形する。
                    let base_runs = ruby_runs.base();
                    let looks: Vec<_> = base_runs
                        .iter()
                        .map(|base_run| {
                            let style = resolve_in_ruby(
                                &mut style_cache,
                                elems,
                                css,
                                resolve_ctx,
                                &root_default,
                                base_run.ctx.elem,
                                ctx.elem,
                                style.opacity,
                            );
                            let style = style_cache.in_warichu(&open_warichu, style);
                            let mut run =
                                style_cache.look(&style, &block_style, settings, font_aliases);
                            run.paint.link = base_run
                                .ctx
                                .link
                                .as_ref()
                                .filter(|_| !style.visibility_hidden)
                                .cloned();
                            (style, run)
                        })
                        .collect();
                    // 要素ごとに整形する親の字は、本文と同じく境の約物を詰める。
                    // 1 続きだけの親の字は、隣と組む字が無いので、そのまま親の字にする。
                    let parts = split_by_base_runs(runs, base_runs);
                    let alone = parts.len() == 1;
                    let mut base_glyphs: Vec<Glyph> = Vec::new();
                    let mut joined = Vec::new();
                    let mut base_tail = None;
                    let mut done = 0;
                    let mut breaks_ahead = ruby_runs.breaks();
                    let mut hidden_part = false;
                    for (part, look) in parts {
                        let (style, run) = look.map_or((&style, &run), |i| {
                            let (style, run) = &looks[i];
                            (style, run)
                        });
                        // 改行をはさむ 2 字は組にしない。
                        let end = part.offset + part.text.chars().count();
                        while breaks_ahead.first().is_some_and(|b| b.0 < done) {
                            breaks_ahead = &breaks_ahead[1..];
                        }
                        if breaks_ahead.first().is_some_and(|b| b.0 <= part.offset) {
                            base_tail = None;
                        }
                        done = end;
                        if style.display_none {
                            hidden_part = true;
                            continue;
                        }
                        let changes_length =
                            style.text_transform != crate::css::TextTransform::None;
                        let at = *char_offset + before.at(part.offset) as usize;
                        let drawn = apply_text_transform(&part.text, style);
                        let mut glyphs = shaper.shape(&drawn, style.font_size, vertical, run, at);
                        if changes_length || before.0.is_some() || !part.is_contiguous() {
                            let mut flags = before.positions(part.raws());
                            if changes_length {
                                flags = expand_flags(
                                    &flags,
                                    transformed_char_counts(&part.text, style),
                                );
                            }
                            if let Some(place) = plain_placer(at, &flags) {
                                glyphs.iter_mut().for_each(place);
                            };
                        }
                        if alone {
                            base_glyphs = glyphs;
                            continue;
                        }
                        let from = joined.len();
                        joined.extend(glyphs.into_iter().map(Item::Glyph));
                        let elem = look.map_or(ctx.elem, |i| base_runs[i].ctx.elem);
                        seam.join(
                            &mut base_tail,
                            shaper,
                            &mut joined,
                            from,
                            elem,
                            seams::Trim::of(run, vertical),
                            false,
                            |id| {
                                let style = resolve_cached(
                                    &mut style_cache,
                                    elems,
                                    css,
                                    resolve_ctx,
                                    &root_default,
                                    id,
                                );
                                seams::has_inline_edge(&style, vertical)
                            },
                        );
                    }
                    if !alone {
                        base_glyphs = joined
                            .into_iter()
                            .filter_map(|item| match item {
                                Item::Glyph(g) => Some(g),
                                _ => None,
                            })
                            .collect();
                    }
                    // 親の字が全部消えたか空白だけが残るルビは、読みも組まない（読み上げと木も
                    // 読まない）。
                    let reading_dropped =
                        hidden_part && base_glyphs.iter().all(|g| g.ch.is_whitespace());
                    if reading_dropped {
                        rt_glyphs.clear();
                    }
                    // 読みの字のまとまりは、本文と同じ基準で分けない。
                    graphemes::mark_reading(&mut rt_glyphs, rt, *char_offset);
                    // 整形で 1 まとまりになった読みの字形は、分けない。読みの字の番号はこの後で
                    // ルビの範囲に置き換わるので、ここで印を付ける。
                    for i in 1..rt_glyphs.len() {
                        if rt_glyphs[i].char_offset == rt_glyphs[i - 1].char_offset {
                            rt_glyphs[i].flags.set_held();
                        }
                    }
                    if !ruby_runs.pairs().is_empty() {
                        mark_ruby_pairs(
                            &mut base_glyphs,
                            &mut rt_glyphs,
                            ruby_runs.pairs(),
                            rt,
                            *char_offset,
                            |at| *char_offset + before.at(at) as usize,
                        );
                    }
                    let marks = elems.ruby_marks(ctx.elem);
                    if (has_before || has_after) && !marks.is_empty() {
                        for (rt_side, glyphs) in [(false, &mut base_glyphs), (true, &mut rt_glyphs)]
                        {
                            if rt_side && (reading_dropped || !settings.ruby_visible) {
                                continue;
                            }
                            let mut generator = Generator {
                                book,
                                css,
                                settings,
                                font_aliases,
                                vertical,
                                line,
                                shaper: &mut *shaper,
                                image_cache: &mut *image_cache,
                            };
                            // 印は読む順に並ぶので、字の列を前から 1 回だけ進めて差し込む。
                            let mut rest = std::mem::take(glyphs).into_iter().peekable();
                            for (mark, entering) in ruby_events(marks, rt_side) {
                                let own = resolve_cached(
                                    &mut style_cache,
                                    elems,
                                    css,
                                    resolve_ctx,
                                    &root_default,
                                    mark.elem,
                                );
                                if own.display_none {
                                    continue;
                                }
                                if entering {
                                    apply_counters(&own, &mut counters);
                                }
                                let name = if entering { "before" } else { "after" };
                                if !css.has_pseudo(name) {
                                    continue;
                                }
                                // 読みの側の要素は、読みの字の大きさを継ぐ。
                                let own = if rt_side {
                                    let mut own = (*own).clone();
                                    own.font_size *= reading_scale;
                                    std::sync::Arc::new(own)
                                } else {
                                    own
                                };
                                let refs = elems.chain(mark.elem).refs();
                                let Some(pseudo) =
                                    css.resolve_pseudo_with_parent(&refs, &own, resolve_ctx, name)
                                else {
                                    continue;
                                };
                                apply_counters(&pseudo, &mut counters);
                                let pseudo =
                                    warichu::scaled(&open_warichu, std::sync::Arc::new(pseudo));
                                // 親の字は本文の位置、読みの字は読みの中の番号で持つ。
                                let inside = if entering { mark.start } else { mark.end };
                                let at = *char_offset
                                    + if rt_side {
                                        inside
                                    } else {
                                        before.at(inside) as usize
                                    };
                                // 親の字の中の要素が足す字は、その位置の字のリンクを持つ。
                                let edge = if entering {
                                    mark.start
                                } else {
                                    mark.end.saturating_sub(1)
                                };
                                let link = base_runs
                                    [..base_runs.partition_point(|r| r.start <= edge)]
                                    .last()
                                    .filter(|_| !rt_side)
                                    .map_or(&ctx.link, |r| &r.ctx.link);
                                let mut added = generator.ruby_glyphs(
                                    &pseudo,
                                    elems.get(mark.elem),
                                    &counters,
                                    &mut quotes_open,
                                    link.as_ref(),
                                    at,
                                );
                                let at = u32::try_from(at).unwrap_or(u32::MAX);
                                while let Some(g) =
                                    rest.next_if(|g| g.annotation || g.char_offset < at)
                                {
                                    glyphs.push(g);
                                }
                                // 組の頭の前に足す字は、その組の字にする（印を移す）。
                                if let (true, Some(next), Some(first)) =
                                    (entering, rest.peek_mut(), added.first_mut())
                                {
                                    next.marks.move_pair_marks(&mut first.marks);
                                }
                                glyphs.extend(added);
                            }
                            glyphs.extend(rest);
                        }
                    }
                    // 読みは、親文字の範囲を持つ。
                    let base_len =
                        u16::try_from(range.len().saturating_sub(outside)).unwrap_or(u16::MAX);
                    for g in &mut rt_glyphs {
                        g.annotation = true;
                        g.flags.set_of_base();
                        g.char_offset = u32::try_from(*char_offset).unwrap_or(u32::MAX);
                        g.char_len = base_len;
                    }
                    #[cfg(feature = "complex-scripts")]
                    if let Some(words) = &dictionary_words {
                        words.mark_base(&mut base_glyphs, inline_index);
                    }
                    if let Some(graphemes) = &graphemes {
                        graphemes.mark_base(&mut base_glyphs, inline_index);
                    }
                    let ruby = Item::Ruby {
                        base: base_glyphs,
                        rt: rt_glyphs,
                        left: under.unwrap_or(style.ruby_under),
                        overhang: style.ruby_overhang != RubyOverhang::None,
                        hang: [0.0; 2],
                    };
                    // 親の字の中の、行を改める `<br>` の位置。
                    let breaks: Vec<u32> = shown_breaks
                        .iter()
                        .map(|&at| {
                            let at = *char_offset + before.at(at) as usize;
                            u32::try_from(at).unwrap_or(u32::MAX)
                        })
                        .collect();
                    push_broken_ruby(ruby, &breaks, &mut items);
                    for part in tail {
                        let at = *char_offset + before.at(part.offset) as usize;
                        let spaces = if style.white_space == crate::css::WhiteSpace::Nowrap {
                            part.text.replace(' ', "\u{00a0}")
                        } else {
                            part.text.clone()
                        };
                        let from = items.len();
                        if vertical {
                            push_vertical_text(
                                shaper,
                                &spaces,
                                style.font_size,
                                &run,
                                at,
                                &mut items,
                            );
                        } else {
                            push_horizontal_text(
                                shaper,
                                &spaces,
                                style.font_size,
                                &run,
                                at,
                                &mut items,
                            );
                        }
                        let flags = before.positions(part.raws());
                        to_plain_positions(&mut items[from..], at, &flags);
                    }
                }
                Inline::Math {
                    markup,
                    text,
                    ctx,
                    elem,
                    plain: mask,
                    char_offset,
                } => {
                    let mut style = resolve_cached(
                        &mut style_cache,
                        elems,
                        css,
                        resolve_ctx,
                        &root_default,
                        ctx.elem,
                    );
                    let lift = style.baseline_shift * style.font_size;
                    // `math` 要素の指定で読むのは、字の大きさ・色・字体・表示するかどうかだけ。
                    // 余白・枠・背景などは読まない。
                    let mut block_set = false;
                    if let Some(elem) = elem {
                        let own = resolve_cached(
                            &mut style_cache,
                            elems,
                            css,
                            resolve_ctx,
                            &root_default,
                            *elem,
                        );
                        if formula_is_removed(&own) {
                            continue;
                        }
                        block_set = own.display.is_block_like();
                        let mut merged = (*style).clone();
                        merged.font_size = own.font_size;
                        merged.font_family = own.font_family.clone();
                        merged.color = own.color;
                        merged.color_set = own.color_set;
                        merged.visibility_hidden = own.visibility_hidden;
                        style = merged.into();
                    }
                    let style = warichu::scaled(&open_warichu, style);
                    let mut run = RunStyle::from_computed(&style, settings, font_aliases);
                    run.share_line_height(&style, &block_style);
                    // 見えない字は押せないようにする。
                    run.paint.link = ctx
                        .link
                        .as_ref()
                        .filter(|_| !style.visibility_hidden)
                        .cloned();
                    // 行の長さ。縦組みで横倒しにする式は、この長さに収める。
                    let line = if vertical {
                        geometry.content_height()
                    } else {
                        geometry.content_width()
                    };
                    let max_length = line.max(style.font_size);
                    // 行を重ねる向きの、ページの本文の長さ。
                    let across = if vertical {
                        geometry.content_width()
                    } else {
                        geometry.content_height()
                    };
                    let max_block = across.max(style.font_size);
                    // `display="block"` の式は、前後で行を改めて、中央に置く。
                    let mut beside_marker = false;
                    let block_math = block_set || crate::html::math_is_block(markup);
                    if block_math {
                        let start = items
                            .iter()
                            .rposition(|i| matches!(i, Item::Break(_)))
                            .map_or(0, |p| p + 1);
                        let text_before = items[start..].iter().any(shows_something);
                        // 箇条書きの行頭の印だけが前にある式は、行を改めずに印の横に置く。
                        // `list-style: none` で印の字が無ければ、中央に置く。
                        beside_marker = start == 0
                            && items[..marker_items].iter().any(shows_something)
                            && items[marker_items..].iter().all(|i| !shows_something(i));
                        // 段落の頭の式には、字下げを掛けない。
                        if !text_before {
                            let mut i = 0;
                            items.retain(|item| {
                                i += 1;
                                i <= start || !matches!(item, Item::Indent(_))
                            });
                        }
                        if !beside_marker {
                            items.push(Item::AlignChange(TextAlign::Center, true));
                        }
                    }
                    let from = items.len();
                    // 式を組めないときと、行に入らないときは、本文の形の字を置く。
                    let mut plain = Vec::new();
                    // 式の本文の形は空白の無い長い語になるので、どこでも折り返せるようにする。
                    let mut wrapping = run.clone();
                    let replaced = crate::html::is_replaced_math(markup);
                    // 本文が `alttext` の式は、著者の書いた文なので、本文と同じに折り返す。
                    let described = replaced || crate::html::math_alttext(markup).is_some();
                    if !described {
                        std::sync::Arc::make_mut(&mut wrapping.shape).overflow_wrap =
                            crate::css::OverflowWrap::Anywhere;
                    }
                    // `alttext` の改行とタブは、空白として置く。本文の位置は元の字で数える。
                    let shown = match described && text.contains(is_dropped_from_plain) {
                        true => Cow::Owned(text.replace(is_dropped_from_plain, " ")),
                        false => Cow::Borrowed(text.as_str()),
                    };
                    if vertical {
                        push_vertical_text(
                            shaper,
                            &shown,
                            style.font_size,
                            &wrapping,
                            *char_offset,
                            &mut plain,
                        );
                    } else {
                        push_horizontal_text(
                            shaper,
                            &shown,
                            style.font_size,
                            &wrapping,
                            *char_offset,
                            &mut plain,
                        );
                    }
                    let before = PlainBefore::new(mask, text);
                    if before.0.is_some() {
                        let flags = before.positions(0..text.chars().count());
                        to_plain_positions(&mut plain, *char_offset, &flags);
                    }
                    // 字で置くと決まっている式は、組まない。
                    let formula = (!crate::html::is_replaced_math(markup)).then_some(markup);
                    match formula.and_then(|markup| {
                        math_item(
                            markup,
                            style.font_size,
                            vertical,
                            (max_length, max_block),
                            shaper,
                            (
                                &run,
                                if style.visibility_hidden {
                                    0.0
                                } else {
                                    style.opacity.clamp(0.0, 1.0)
                                },
                            ),
                            (*char_offset, &before),
                        )
                    }) {
                        Some(mut item) => {
                            if let Item::Math { glyphs, extra, .. } = &mut item {
                                extra.fallback = plain;
                                extra.lift = lift;
                                // 字形は `alttext` の字と対応しないので、どれも全体を指す。区切りを
                                // ページに分けると同じ範囲が 2 つのページに出るため、分けない。
                                if described {
                                    // 本文に入る alttext の字の数。畳まれる空白などは数えない。
                                    let count = mask.count(text);
                                    let count = u16::try_from(count).unwrap_or(u16::MAX);
                                    for (glyph, ..) in glyphs {
                                        glyph.char_offset =
                                            u32::try_from(*char_offset).unwrap_or(u32::MAX);
                                        // 伸ばした括弧の部品や斜線のような飾りは、字数を持たない。
                                        glyph.char_len = if glyph.annotation { 0 } else { count };
                                    }
                                    extra.whole_page = true;
                                    extra.described = true;
                                }
                            }
                            if let Item::Math { glyphs, .. } = &item {
                                folded += glyphs.len().saturating_sub(1);
                            }
                            items.push(item);
                        }
                        None => items.append(&mut plain),
                    }
                    // 数式の組みは、本文の形（`(a)/(b)` など）と字の数が違うことがある。
                    keep_within(&mut items[from..], *char_offset, range.end().get());
                    if block_math {
                        let flow = flow_align(&block_style, vertical);
                        if beside_marker {
                            // 前で改めていないので、式の後ろで改めるための区切りを置く。
                            items.push(Item::AlignChange(flow, true));
                        }
                        items.push(Item::AlignChange(flow, false));
                    }
                }
                Inline::Image { .. } | Inline::Svg { .. } => {
                    let (src, outside, deferred, alt, ctx) = match inline {
                        Inline::Image {
                            src,
                            outside,
                            deferred,
                            alt,
                            ctx,
                            ..
                        } => (src, *outside, deferred.as_deref(), alt.clone(), ctx),
                        // `svg` の代わりの文は、置くときに作る。
                        Inline::Svg { markup, ctx, .. } => {
                            (markup, false, None, String::new(), ctx)
                        }
                        _ => unreachable!(),
                    };
                    let is_svg_markup = matches!(inline, Inline::Svg { .. });
                    let shown;
                    let (src, outside) = match book.shown_image(src, outside, deferred) {
                        Some(name) => {
                            shown = name;
                            (&shown, false)
                        }
                        None => (src, outside),
                    };
                    let chapter_href = book.chapter(chapter).map(|c| c.href()).unwrap_or_default();
                    // 本文の `svg` は要素の字を継ぐので、覚えの鍵は元の字と、そのうち絵が使う値で作る。
                    let inherited = is_svg_markup.then(|| {
                        use std::hash::{Hash, Hasher};
                        let mut hasher = std::collections::hash_map::DefaultHasher::new();
                        src.hash(&mut hasher);
                        let source = hasher.finish();
                        let uses = *image_cache
                            .svg_uses
                            .entry(source)
                            .or_insert_with(|| SvgUses::of(src));
                        let style = resolve_cached(
                            &mut style_cache,
                            elems,
                            css,
                            resolve_ctx,
                            &root_default,
                            ctx.elem,
                        );
                        // 根に属性のある性質だけ、CSS が `svg` の要素に指定したかを調べる。
                        let declared = match elems.parent(ctx.elem) {
                            Some(parent) if uses.root != 0 => {
                                let parent = resolve_cached(
                                    &mut style_cache,
                                    elems,
                                    css,
                                    resolve_ctx,
                                    &root_default,
                                    parent,
                                );
                                css.declared(
                                    &elems.chain(ctx.elem).refs(),
                                    &parent,
                                    resolve_ctx,
                                    &SVG_ROOT_PROPERTIES,
                                )
                            }
                            _ => 0,
                        };
                        // 字の色は、字と同じ決まり（利用者の色が勝つ条件も）。
                        let color = match settings.text_color {
                            Some(theme) if settings.override_css_color || !style.color_set => {
                                theme.to_array()
                            }
                            _ => style.color,
                        };
                        let mut hasher = std::collections::hash_map::DefaultHasher::new();
                        // 中の `<image>` の参照は章の場所が基準なので、章の名前もキーに入れる。
                        chapter_href.hash(&mut hasher);
                        elems.base.hash(&mut hasher);
                        source.hash(&mut hasher);
                        style.font_size.to_bits().hash(&mut hasher);
                        resolve_ctx.rem_font_size.to_bits().hash(&mut hasher);
                        declared.hash(&mut hasher);
                        if uses.color {
                            color.hash(&mut hasher);
                        }
                        if uses.text {
                            // 字の家族と太さを決めるもの。
                            style.font_family.hash(&mut hasher);
                            style.user_font_family.hash(&mut hasher);
                            style.font_weight.hash(&mut hasher);
                            style.italic.hash(&mut hasher);
                            style.letter_spacing.to_bits().hash(&mut hasher);
                            for (axis, value) in &style.font_variation_settings {
                                axis.hash(&mut hasher);
                                value.to_bits().hash(&mut hasher);
                            }
                        }
                        let key = format!("inline-svg:{:x}", hasher.finish());
                        (key, style, color, uses, declared)
                    });
                    let from_image = !resolve_cached(
                        &mut style_cache,
                        elems,
                        css,
                        resolve_ctx,
                        &root_default,
                        ctx.elem,
                    )
                    .images
                    .as_stored();
                    let cache_key = if let Some((key, ..)) = &inherited {
                        key.clone()
                    } else if outside {
                        // 同じ文字列の本の中の名前と、覚えを分ける。
                        format!("\u{1}{from_image}{src}")
                    } else if from_image {
                        src.clone()
                    } else {
                        format!("\0{src}")
                    };
                    if !image_cache.found.contains_key(&cache_key) {
                        // 字を持つ絵に足した家族の名前と、太さ・斜体。面を写すのに使う。
                        let mut svg_families = Vec::new();
                        let mut emphasis = (false, false);
                        let written =
                            inherited
                                .as_ref()
                                .and_then(|(_, style, color, uses, declared)| {
                                    let run_style = uses.text.then(|| {
                                        RunStyle::from_computed(style, settings, font_aliases)
                                    });
                                    let shape = run_style.as_ref().map(|run| &run.shape);
                                    let families = shape
                                        .map(|shape| shaper.svg_family_names(shape))
                                        .unwrap_or_default();
                                    let (weight, italic, letter_spacing) = shape
                                        .map_or((400, false, 0.0), |shape| {
                                            (shape.weight, shape.italic, shape.letter_spacing)
                                        });
                                    // 太さと斜体を実際に足すときだけ、その面を写す。
                                    let adds = |property: u8| {
                                        uses.text
                                            && (uses.root & property == 0
                                                || declared & property != 0)
                                    };
                                    emphasis = (
                                        weight >= 600 && adds(SVG_WEIGHT),
                                        italic && adds(SVG_STYLE),
                                    );
                                    let written = sized_svg(
                                        src,
                                        *uses,
                                        SvgContext {
                                            font: style.font_size,
                                            resolve: resolve_ctx,
                                            color: *color,
                                            families: &families,
                                            weight,
                                            italic,
                                            letter_spacing,
                                            declared: *declared,
                                        },
                                    );
                                    if written.is_some() {
                                        svg_families = families;
                                    }
                                    written
                                });
                        let stored = if is_svg_markup {
                            None
                        } else {
                            image_cache.bytes_or_note(book, src, outside)
                        };
                        let bytes: Option<&[u8]> = if is_svg_markup {
                            Some(written.as_deref().unwrap_or(src.as_bytes()))
                        } else {
                            stored.as_deref()
                        };
                        let mut read_failed = false;
                        // SVG を数えて解析する段の間で、取り消しを見る。
                        let _watch = crate::cancel::watch(image_cache.shared.cancel.as_ref());
                        // 紙の版面の行内の SVG が画像を置くだけなら、画像ごとの位置と中身。
                        let mut pictures = None;
                        let decoded = bytes.map(|b| {
                            if cfg!(feature = "svg") && svg_has_text(b) {
                                let mut families = svg_font_families(b);
                                // 足した名前は、実体参照を戻さない字面からは読まない。
                                families.extend(
                                    svg_families.iter().map(|name| name.to_ascii_lowercase()),
                                );
                                families.extend(svg_setting_families(
                                    &settings.font_family,
                                    shaper.svg_serif(),
                                    shaper.chose_generic(crate::GenericFamily::Fantasy),
                                ));
                                // 作り直しても一覧が変わらない名前（入っていない名前と本の字体の
                                // 名前。本の字体はいつも写す）は数えない。作り直しは、総称の語と入って
                                // いる家族が初めて名指しされたときと、太字・斜体が初めて要るときだけ。
                                families.retain(|name| {
                                    is_generic_word(name) || shaper.is_installed(name)
                                });
                                let (bold, italic) = svg_font_emphasis(b);
                                let (bold, italic) = (bold || emphasis.0, italic || emphasis.1);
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
                                    let body = shaper.svg_body();
                                    let han = shaper.book_han();
                                    let generics = shaper.chosen_generics().clone();
                                    let db = build_svg_font_db(
                                        &mut *shaper.fs,
                                        font_aliases,
                                        &all,
                                        bold,
                                        italic,
                                        body.as_ref().map(|(name, covers_cjk)| SvgPreferred {
                                            name,
                                            covers_cjk: *covers_cjk,
                                        }),
                                        han,
                                        &generics,
                                    );
                                    *svg_fonts = Some((db, all, bold, italic));
                                }
                            }
                            let fonts = svg_fonts.as_ref().map(|(db, ..)| db);
                            if is_svg_markup {
                                // SVG の中の画像を引く関数は `Send` と `Sync` が要るので、控えは Mutex に取る。
                                let reads = std::sync::Mutex::new(ReadNotes::default());
                                let markup: Arc<[u8]> = written.clone().unwrap_or_else(|| b.into());
                                let handle = decode_inline_svg(
                                    markup,
                                    fonts,
                                    &SvgBookImages {
                                        images: &|name| {
                                            let mut reads = reads
                                                .lock()
                                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                                            reads.take(book.image_bytes(name))
                                        },
                                        chapter_href,
                                        base: elems.base.as_deref(),
                                    },
                                    run.shared.paper.then_some(&mut pictures),
                                );
                                let reads = reads
                                    .into_inner()
                                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                                // 読めなかった画像は読みの失敗で知らせるので、重ねて知らせない。
                                read_failed |= reads.broken;
                                run.state.reads.borrow_mut().merge(reads);
                                handle
                            } else {
                                let bytes = stored.clone().unwrap_or_default();
                                image_handle(bytes, Some(src), from_image, fonts)
                            }
                        });
                        let decoded = match decoded {
                            Some(decoded) if !(read_failed && is_svg_markup) => {
                                let name = if is_svg_markup { "an inline svg" } else { src };
                                image_cache.note_unreadable(decoded, name)
                            }
                            other => other.and_then(std::result::Result::ok),
                        };
                        #[cfg(feature = "svg")]
                        if let (Some(handle), Some(pictures)) = (&decoded, pictures) {
                            image_cache.opened.push((handle.id(), pictures));
                        }
                        image_cache.found.insert(cache_key.clone(), decoded);
                    }
                    let decoded = image_cache.found.get(&cache_key).cloned().flatten();
                    if let Some(img) = decoded {
                        let img_style = resolve_cached(
                            &mut style_cache,
                            elems,
                            css,
                            resolve_ctx,
                            &root_default,
                            ctx.elem,
                        );
                        let float = if img_style.float != Float::None {
                            img_style.float
                        } else {
                            block_style.float
                        };
                        let fits = float == Float::None;
                        // 代わりの文は、読み上げの木の名前と同じ。中の字から作る名前は、同じ絵で
                        // 1 度だけ作る。
                        let alt = match inline {
                            Inline::Svg { markup, .. } => {
                                match elems.get(ctx.elem).attr("aria-label") {
                                    Some(label) => svg_name(Some(label), markup)
                                        .map(String::from)
                                        .unwrap_or_default(),
                                    None => image_cache
                                        .names
                                        .entry(cache_key)
                                        .or_insert_with(|| {
                                            svg_name(None, markup)
                                                .map(String::from)
                                                .unwrap_or_default()
                                        })
                                        .clone(),
                                }
                            }
                            _ => alt,
                        };
                        // 字のある段落の中の、大きさの指定の無い `svg` は、行と欄で同じ大きさにする。
                        let mut size = (img_style.width, img_style.height);
                        if is_svg_markup && block_has_text && size == (None, None) {
                            // 大きさの決まらない絵は、行を分けないように、行の太さの向きを字の大きさに
                            // する。もう片方は絵の比で決まる。`%` の幅は行の長さに対する割合で、縦組みは
                            // ページの内容の幅に対する割合。
                            if svg_has_no_size(src) {
                                let font = Some(img_style.font_size);
                                size = match vertical {
                                    true => (font, None),
                                    false => (None, font),
                                };
                            } else if let Some(part) = svg_percent_width(src) {
                                let width = match vertical {
                                    true => geometry.content_width(),
                                    false => line.length,
                                };
                                size.0 = Some(width * part);
                            }
                        }
                        // 表の行の中では、字の無いブロックの画像も行の中に置く。
                        let in_line = (fits && (block_has_text || in_row))
                            .then(|| {
                                // 向きを変えた箱は行を送りで積むので、背の高い画像は入れない。
                                let tall = writing_override.is_none();
                                small_inline_image(&img, &img_style, size, vertical, line, tall)
                            })
                            .flatten()
                            .or_else(|| {
                                (in_row && fits)
                                    .then(|| {
                                        let across = match vertical {
                                            true => geometry.content_width(),
                                            false => geometry.content_height(),
                                        };
                                        cell_image(
                                            &img,
                                            &img_style,
                                            size,
                                            vertical,
                                            line.length,
                                            across,
                                            run_shared.paper,
                                        )
                                    })
                                    .flatten()
                            });
                        if let Some((width, height, rise)) = in_line {
                            let cross = if vertical { width } else { height };
                            tall_images.set(tall_images.get() || cross > line.pitch);
                            items.push(Item::InlineImage {
                                image: img,
                                width,
                                height,
                                advance: if vertical { height } else { width },
                                cross,
                                hidden: img_style.visibility_hidden,
                                lift: Some(rise),
                                valign: img_style.box_align(),
                                font: img_style.font_size,
                                at: u32::try_from(inline.char_offset()).unwrap_or(u32::MAX),
                                meta: Some(Box::new(ImageMeta {
                                    href: (!is_svg_markup).then(|| src.clone()),
                                    alt,
                                    crop: None,
                                    link: ctx
                                        .link
                                        .as_ref()
                                        .filter(|_| !img_style.visibility_hidden)
                                        .cloned(),
                                    rendering: img_style.images.rendering(),
                                    chapter: None,
                                })),
                            });
                            continue;
                        }
                        flush_text(&mut segments, &mut items, shaper, &mut word_runs, vertical);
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
                            link: ctx
                                .link
                                .as_ref()
                                .filter(|_| !img_style.visibility_hidden)
                                .cloned(),
                            object_fit: img_style.object_fit,
                            object_position: img_style.object_position,
                            container: container_tag.clone(),
                            style: Some(Box::new((*img_style).clone())),
                            out_of_flow: out_of_flow().or_else(|| {
                                if !matches!(
                                    img_style.position,
                                    Position::Absolute | Position::Fixed
                                ) {
                                    return None;
                                }
                                // 画像の祖先は、ブロックより内側の行内の要素も見る。
                                let inline_chain = elems.chain(ctx.elem);
                                let rows = inline_chain.ids();
                                let refs: Vec<&ElemRef> =
                                    rows.iter().map(|&id| elems.get(id)).collect();
                                let styles = resolve_chain(
                                    &mut style_cache,
                                    elems,
                                    css,
                                    resolve_ctx,
                                    &root_default,
                                    &rows,
                                    &refs,
                                );
                                let own = styles.len().checked_sub(1)?;
                                containing_ancestors(&styles, &refs, &rows, own, run.shared.paper)
                                    .map(|ancestors| {
                                        Box::new(OutOfFlow {
                                            elem: ctx.elem,
                                            style: img_style.clone(),
                                            inner_box: false,
                                            image: true,
                                            ancestors,
                                            flow: BoxFlow::Out,
                                            stack: if run.shared.paper {
                                                stack_of(&styles, &rows, &refs, own)
                                            } else {
                                                Default::default()
                                            },
                                            row: None,
                                        })
                                    })
                            }),
                        });
                    }
                }
                Inline::Break { char_offset, .. } => items.push(Item::Break(
                    u32::try_from(*char_offset).unwrap_or(NO_BREAK_OFFSET),
                )),
                Inline::CellEnd { ctx, .. } => {
                    let style = resolve_cached(
                        &mut style_cache,
                        elems,
                        css,
                        resolve_ctx,
                        &root_default,
                        ctx.elem,
                    );
                    let cell_elem = Some(elems.get(ctx.elem));
                    let spans = (
                        cell_elem.map(|e| usize::from(e.colspan)).unwrap_or(1),
                        cell_elem.map(|e| usize::from(e.rowspan)).unwrap_or(1),
                    );
                    let same = cell_style
                        .as_ref()
                        .is_some_and(|(st, was)| Arc::ptr_eq(st, &style) && *was == spans);
                    let spec = match &cell_spec {
                        Some(spec) if same => Arc::clone(spec),
                        _ => {
                            cell_style = Some((Arc::clone(&style), spans));
                            shared_cell_spec(
                                &mut cell_spec,
                                CellSpec {
                                    sizes: table_widths::Sizes::of(&style),
                                    valign: style.cell_valign,
                                    nowrap: matches!(
                                        style.white_space,
                                        crate::css::WhiteSpace::Nowrap
                                            | crate::css::WhiteSpace::Pre
                                    ) || style.text_wrap == TextWrap::Nowrap,
                                    colspan: spans.0,
                                    rowspan: spans.1,
                                    background: faded(style.background_color, style.opacity),
                                    edges: table_borders::edges_of(&style),
                                    padding: std::array::from_fn(|side| {
                                        Some(if style.padding_set & (1 << side) != 0 {
                                            style.padding_sides[side]
                                        } else {
                                            style.font_size * 0.22
                                        })
                                    }),
                                    align: line_align(&style, vertical),
                                    radius: radii_of(&style),
                                    height: run.shared.paper.then(|| BlockHeight::paper(&style)),
                                    line_style: BreakStyle::of_cell(&style),
                                },
                            )
                        }
                    };
                    items.push(Item::CellEnd { spec });
                }
            }
        }
        while let Some(closed) = open.pop() {
            let outside = open_warichu
                .as_ref()
                .is_some_and(|w| !elems.chain(closed.id).ids().contains(&w.element));
            if outside {
                if let Some(open) = open_warichu.take() {
                    open.close(&mut items, &mut word_runs);
                    tail = None;
                }
            }
            let mut generator = Generator {
                book,
                css,
                settings,
                font_aliases,
                vertical,
                line,
                shaper,
                image_cache,
            };
            closed.after(
                &mut generator,
                &mut Around {
                    elems,
                    resolve_ctx,
                    counters: &mut counters,
                    quotes_open: &mut quotes_open,
                    ws_carry: &mut ws_carry,
                    warichu: &open_warichu,
                    at: generated_end,
                    items: &mut items,
                    seam: &seam,
                    tail: &mut tail,
                    edge: &mut |id| {
                        let style = resolve_cached(
                            &mut style_cache,
                            elems,
                            css,
                            resolve_ctx,
                            &root_default,
                            id,
                        );
                        seams::has_inline_edge(&style, vertical)
                    },
                },
            );
        }
        truncate_counters(&mut counters, &block_counters);
        if let Some(open) = open_warichu.take() {
            open.close(&mut items, &mut word_runs);
            tail = None;
        }
        if let Some(at) = in_box {
            inline_boxes[at].swap(&mut items, &mut segments, &mut ws_carry);
        }
        detached.set(false);
        // ::after generated content.
        if has_after {
            if let Some(after) =
                css.resolve_pseudo_with_parent(&block_refs, &block_style, resolve_ctx, "after")
            {
                // 段落の終わりにあって字を持たない。
                let end = block.inline_ranges().map(|(_, r)| r.end().get()).max();
                let from = items.len();
                let mut generator = Generator {
                    book,
                    css,
                    settings,
                    font_aliases,
                    vertical,
                    line,
                    shaper,
                    image_cache,
                };
                generator.push(
                    &after,
                    elems.get(block.elem),
                    &counters,
                    Quotes {
                        open: &mut quotes_open,
                        q: 0,
                    },
                    None,
                    end.unwrap_or(0),
                    &mut items,
                );
                generator.join(
                    &seam,
                    &mut tail,
                    &mut items,
                    from,
                    block.elem,
                    &after,
                    &mut |_| false,
                );
            }
        }
        if block_style.text_indent.is_none() && indent != 0.0 {
            drop_default_indent(&mut items);
        }
        items.push(Item::Break(NO_BREAK_OFFSET));
        if block.tag == "caption" && block_style.caption_side == CaptionSide::Bottom {
            // いちばん外の表が終わるまで持つ。入れ子の表のすぐ下に置くのは、箱の木で直す。
            // 箱の木が入ったら外す。
            deferred_table = block_refs
                .iter()
                .zip(&block_rows)
                .find(|(elem, _)| elem.tag == "table")
                .map(|(_, &id)| id);
            flush_text(
                &mut deferred_caption,
                &mut items,
                shaper,
                &mut word_runs,
                vertical,
            );
        } else {
            flush_text(&mut segments, &mut items, shaper, &mut word_runs, vertical);
        }
        if !inline_boxes.is_empty() {
            let mut boxed = Vec::new();
            for mut inline_box in inline_boxes {
                let mut carry = whitespace::Carry::LINE_START;
                inline_box.swap(&mut items, &mut segments, &mut carry);
                items.push(Item::Break(NO_BREAK_OFFSET));
                detached.set(true);
                flush_text(
                    &mut segments,
                    &mut items,
                    shaper,
                    &mut word_runs,
                    inline_box.vertical,
                );
                inline_box.swap(&mut items, &mut segments, &mut carry);
                let mut own = std::mem::take(&mut inline_box.segments);
                own.iter_mut().for_each(|s| inline_box.restyle(s));
                boxed.append(&mut own);
            }
            // 静的な位置は段落の頭にする。位置指定の箱の中の段落では、外の箱の後ろに置く。
            let at = if out_of_flow_depth.is_some() {
                segments.len()
            } else {
                block_segments_start
            };
            segments.splice(at..at, boxed);
        }
        if block_style.page_break_after && !in_cell {
            segments.push(Segment::PageBreak(block_style.break_after_parity, None));
        }
        float_planner.observe(
            &chain,
            &block_refs,
            block_segments_start..segments.len(),
            &mut segments,
            float_cx,
        );
        match cell
            .map(|c| c.row)
            .or((block.tag == "tr").then_some(block.elem))
        {
            Some(row) => join_row(&mut segments, block_segments_start, &mut open_row, row),
            None if segments.len() > block_segments_start => open_row = None,
            None => {}
        }
    }
    if let Some(boxes) = paper_boxes.as_mut() {
        for row in boxes.empty_before(elems.len(), elems) {
            if boxes.take(row) {
                segments.extend(box_segment(row, true, &mut style_cache));
            }
        }
    }
    float_planner.finish(&mut segments, float_cx);
    segments.append(&mut deferred_caption);
    if run_shared.paper {
        gather_boxes(&mut segments, elems, run_shared);
    }
    if counter_names_left_out(&counters) {
        run.state.counter_names_left_out.set(true);
    }
    segments
}

#[cfg(test)]
thread_local! {
    /// [`gather_boxes`] が区間と祖先をたどった回数。
    pub(crate) static GATHER_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// 位置指定の箱の区間の並びが中の箱の区間で割れないように、中の箱を外の箱の後ろへ回す
/// （中の箱の静的な位置は、外の箱の頭で近似する）。
///
/// 要素の番号は文書の順（親が子より先）なので、中にあるかは番号の範囲で分かる。区間は 1 回だけ
/// 読み、開いた箱を積みながら、箱の木を作って外の箱から順に並べる。
fn gather_boxes(segments: &mut [Segment], elems: &ElemTable, shared: &RunShared) {
    let step = || {
        #[cfg(test)]
        GATHER_STEPS.with(|w| w.set(w.get() + 1));
    };
    if !segments.iter().any(|s| out_of_flow_of(s).is_some()) {
        return;
    }
    // 要素ごとの、中の要素の番号の最後。
    let mut last: Vec<usize> = (0..elems.len()).collect();
    for row in (0..elems.len()).rev() {
        if let Some(parent) = elems.parent_index(row) {
            last[parent] = last[parent].max(last[row]);
        }
    }
    let mut boxes = BoxTree::default();
    let mut order = Vec::with_capacity(segments.len());
    for (i, segment) in segments.iter().enumerate() {
        if i % 1024 == 0 && shared.cancelled() {
            return;
        }
        step();
        let Some(elem) = out_of_flow_of(segment).map(|o| o.elem.index()) else {
            boxes.take(&mut order);
            order.push(i);
            continue;
        };
        while let Some(&top) = boxes.open.last() {
            let outer = boxes.nodes[top].elem;
            if outer <= elem && elem <= last[outer] {
                break;
            }
            step();
            boxes.open.pop();
        }
        if boxes.open.is_empty() {
            // 外の箱を出たので、ここまでの箱を並べる。
            boxes.take(&mut order);
        }
        boxes.push(elem, i);
    }
    boxes.take(&mut order);
    // `order[新しい位置] = 古い位置` を、行き先の表にして入れ替えで当てる。
    let mut target = vec![0; order.len()];
    for (new, &old) in order.iter().enumerate() {
        target[old] = new;
    }
    for i in 0..segments.len() {
        while target[i] != i {
            let to = target[i];
            segments.swap(i, to);
            target.swap(i, to);
        }
    }
}

/// [`gather_boxes`] が作る、1 つの外の箱とその中の箱の木。
#[derive(Default)]
struct BoxTree {
    /// 初めて出た順。先頭が外の箱。
    nodes: Vec<BoxNode>,
    by_elem: std::collections::HashMap<usize, usize>,
    /// 外の箱から今の箱まで。
    open: Vec<usize>,
}

struct BoxNode {
    elem: usize,
    own: Vec<usize>,
    children: Vec<usize>,
}

impl BoxTree {
    /// 要素 `elem` の箱の区間 `segment` を足す。`open` の先頭は `elem` を中に持つ箱。
    fn push(&mut self, elem: usize, segment: usize) {
        let parent = self.open.last().copied();
        let node = match self.by_elem.get(&elem) {
            Some(&node) => node,
            None => {
                let node = self.nodes.len();
                self.nodes.push(BoxNode {
                    elem,
                    own: Vec::new(),
                    children: Vec::new(),
                });
                self.by_elem.insert(elem, node);
                if let Some(parent) = parent {
                    self.nodes[parent].children.push(node);
                }
                node
            }
        };
        if parent != Some(node) {
            self.open.push(node);
        }
        self.nodes[node].own.push(segment);
    }

    /// 木の区間を、外の箱から順に `order` へ移して、木を空にする。
    fn take(&mut self, order: &mut Vec<usize>) {
        if self.nodes.is_empty() {
            return;
        }
        let mut next = vec![0];
        while let Some(node) = next.pop() {
            order.append(&mut self.nodes[node].own);
            next.extend(self.nodes[node].children.iter().rev());
        }
        self.nodes.clear();
        self.by_elem.clear();
        self.open.clear();
    }
}

/// 画像だけの行（`<br>` で区切った形）には、本に指定の無い字下げを掛けない。
fn drop_default_indent(items: &mut [Item]) {
    if !matches!(items.first(), Some(Item::Indent(_))) {
        return;
    }
    let first_line = items[1..]
        .iter()
        .take_while(|i| !matches!(i, Item::Break(_)));
    let mut images = false;
    for item in first_line {
        match item {
            Item::InlineImage { lift: Some(_), .. } => images = true,
            item if !shows_something(item) => {}
            _ => return,
        }
    }
    if images {
        // 欧文の並びが項目の番号を控えているので、番号は動かさずに空きにする。
        items[0] = Item::Indent(0.0);
    }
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
    font_aliases: &FontTable,
    vertical: bool,
) -> Option<Item> {
    let text = RunStyle::from_computed(style, settings, font_aliases)
        .paint
        .color;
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
                style.border_styles[side],
                Some(LineStyle::None | LineStyle::Hidden)
            )
        {
            continue;
        }
        if best.is_some_and(|(w, _)| w >= width) {
            continue;
        }
        let color = match style.border_colors[side] {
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
    /// 下の 2 つの旗。行の型を大きくしないように、1 バイトにまとめる。
    flags: u8,
    /// 次の行と同じページに置く（ページを分けない式の途中）。
    holds_next: bool,
    /// 強制の改行が作る空行なら、その改行の本文の位置。ほかは `NO_BREAK_OFFSET`。
    break_offset: u32,
    /// 指定のあるブロックの行と、数える画像のある行は、組んだときに量った物を持つ。持つ行を
    /// 支柱に指定があるときに読むのは、作ったときと同じ支柱だけ（[`line_metrics`] は持った物を
    /// 返し、支柱を見直さない）。指定の無い支柱（[`Strut::new`]）で読むのは、紙の版面の行を置く側が
    /// 持った物を使うため。
    metrics: Option<LineMetrics>,
}

impl Line {
    /// `text-justify: inter-character`: 両端揃えで、keep-all の語の中も空ける。
    const INTER_CHARACTER: u8 = 1;
    /// 文中の画像がある。無い行は、画像のための走査を省く。
    const IMAGES: u8 = 2;

    fn flags(inter_character: bool, images: bool) -> u8 {
        u8::from(inter_character) * Self::INTER_CHARACTER + u8::from(images) * Self::IMAGES
    }

    fn inter_character(&self) -> bool {
        self.flags & Self::INTER_CHARACTER != 0
    }

    fn images(&self) -> bool {
        self.flags & Self::IMAGES != 0
    }

    /// 字の下の端より下に残す長さ。`None` は [`under_text`]。
    fn under(&self) -> Option<f32> {
        self.metrics.map(|m| m.under).filter(|u| !u.is_nan())
    }
}

/// 行分けに効く指定。箱の飾りの有無によらず、どの段落にも渡す（飾りの箱を作らずに済ませる小さな値）。
#[derive(Debug, Clone, Copy, PartialEq)]
struct BreakStyle {
    /// `line-break`。
    line_break: LineBreak,
    /// `text-align-last`。
    align_last: Option<TextAlign>,
    /// `text-wrap`。
    wrap: TextWrap,
    /// 下の指定の有無。区間の型を大きくしないように、1 バイトにまとめる。
    flags: u8,
    /// `text-indent` の割合。行の長さの 1 万分のいくつ（`INDENT_PERCENT` のとき）。
    /// バイトの組にして、型を 7 バイトに収める（`Segment` と `TableCell` を大きくしない）。
    indent_share: [u8; 2],
    /// `hyphenate-limit-lines`。
    hyphen_lines: u8,
}

impl BreakStyle {
    /// `hanging-punctuation`。
    const HANGING: u8 = 1;
    /// `white-space: nowrap` / `pre`、`text-wrap: nowrap`: 行を折り返さない。
    const NOWRAP: u8 = 2;
    /// `text-justify: inter-character`。
    const INTER_CHARACTER: u8 = 4;
    /// `text-indent` の `hanging`。
    const INDENT_HANGING: u8 = 8;
    /// `text-indent` の `each-line`。
    const INDENT_EACH_LINE: u8 = 16;
    /// `text-indent` の割合。
    const INDENT_PERCENT: u8 = 32;
    /// `hanging-punctuation: first`。ブロックの最初の区間にだけ立てる。
    const HANG_FIRST: u8 = 64;
    /// ブロックの途中で分けた区間の続き。最初の行は、ブロックの最初の行ではない。
    const CONTINUED: u8 = 128;
    /// 行分けが字下げを足す指定。
    const INDENT_RULES: u8 = Self::INDENT_HANGING | Self::INDENT_EACH_LINE | Self::INDENT_PERCENT;

    fn has(&self, flag: u8) -> bool {
        self.flags & flag != 0
    }
}

impl Default for BreakStyle {
    fn default() -> Self {
        Self {
            line_break: LineBreak::Normal,
            align_last: None,
            wrap: TextWrap::Wrap,
            indent_share: [0; 2],
            hyphen_lines: NO_HYPHEN_LIMIT,
            flags: 0,
        }
    }
}

impl BreakStyle {
    /// 表のセルの行分けの指定。行の高さのほかは、流し込みの本の行の切れ目を変えないように
    /// 継がない。行の頭の位置を決める指定（字下げの語と割合、`first`）だけは、セルの要素の値を使う。
    fn of_cell(style: &ComputedStyle) -> Self {
        let own = Self::of(style);
        let head = Self::INDENT_RULES
            | if style.edges.has(EdgeRules::HANG_FIRST) {
                Self::HANG_FIRST
            } else {
                0
            };
        Self {
            indent_share: own.indent_share,
            hyphen_lines: own.hyphen_lines,
            flags: own.flags & head | (head & Self::HANG_FIRST),
            ..Self::default()
        }
    }

    fn of(style: &ComputedStyle) -> Self {
        use crate::css::WhiteSpace;
        let flag = |on: bool, flag: u8| if on { flag } else { 0 };
        // 割合は 1 万分の 1 の細かさで持つ。
        let share = style
            .text_indent
            .filter(|_| style.edges.has(EdgeRules::INDENT_PERCENT))
            .map_or(0, |packed| (unpack_indent(packed).0 * 1e4).round() as i16);
        let nowrap = matches!(style.white_space, WhiteSpace::Nowrap | WhiteSpace::Pre)
            || style.text_wrap == TextWrap::Nowrap;
        Self {
            line_break: style.line_break,
            align_last: style.text_align_last,
            wrap: style.text_wrap,
            indent_share: share.to_ne_bytes(),
            hyphen_lines: style.hyphenate_limit_lines,
            flags: flag(style.edges.has(EdgeRules::HANG_END), Self::HANGING)
                | flag(
                    style.edges.has(EdgeRules::INDENT_HANGING),
                    Self::INDENT_HANGING,
                )
                | flag(
                    style.edges.has(EdgeRules::INDENT_EACH_LINE),
                    Self::INDENT_EACH_LINE,
                )
                | flag(share != 0, Self::INDENT_PERCENT)
                | flag(nowrap, Self::NOWRAP)
                | flag(
                    style.text_justify == crate::css::TextJustify::InterCharacter,
                    Self::INTER_CHARACTER,
                ),
        }
    }
}

/// 前の行が無いときに、行の配列をはじめに取る大きさの上限（項目の数）。
const FIRST_LINE_ITEMS: usize = 48;

/// Incremental line breaker: yields one column/row at a time so the
/// caller can vary `max_len` per line (float wrap-around).
///
/// `Clone` は、ページを分けない式の先読みだけが使う（組の最初の行で 1 回）。写すのは
/// `pending` と `carry` の項目で、段落の項目は借りたまま。
#[derive(Clone)]
struct LineBreaker<'a> {
    items: &'a [Item],
    /// 文中の画像を 1 度でも読んだ。それより後の行だけ、画像があるかを調べる。
    has_images: bool,
    /// 組んでいる行に画像がある。持ち越しと読んだ項目で立てる。多めに立っても害は無い。
    line_image: bool,
    /// 組んでいる行に、行の高さに数える画像（[`counts_in_height`]）がある。
    line_counted: bool,
    /// 行より長いルビの残り。`carry` の次で、`pending` より前に並ぶ。
    long_ruby: Option<LongRuby<'a>>,
    /// 行の高さを決める指定。指定のある横組みのブロックでは、行を返すときに下の余りを入れる。
    strut: Option<Strut>,
    /// `items[pos]` の前に読む項目（分けた式や、置き換えた本文の字）。次に読む項目が末尾に来る
    /// 逆順で持つので、次の項目を置き換える手間は、残りの項目の数によらない。
    pending: Vec<Item>,
    /// 語を開くときに使い回す入れ物。
    word_buffer: Vec<Item>,
    /// 直前に読んだ項目が空き。
    after_space: bool,
    /// 直前に返した行の項目の数。次の行の配列は、この大きさで始める（伸ばし直さないため）。
    last_len: usize,
    /// 直前の行が、改行でなく行の長さで折り返された。
    wrapped: bool,
    /// 式を収める長さ。`None` は今の行の長さ（`text-wrap` で行を狭めて試すときに指定する）。
    formula_len: Option<f32>,
    /// 回り込みの無い行の長さ。回り込みで狭い行にいるときだけ指定する。
    full_len: Option<f32>,
    /// 直前に返した行は、式を回り込みの下へ送るために空けた行。
    skipped: bool,
    pos: usize,
    carry: Vec<Item>,
    /// 行に入らない語の残り。`pending` より前に読む。
    long_word: Option<LongWord>,
    align: TextAlign,
    pending_align: Option<(TextAlign, bool)>,
    /// [`Item::EndInset`] の今の値。
    end_inset: f32,
    /// 今の行が空けた長さ。箱の木が入ったら外す。
    line_inset: f32,
    /// 段落の最後の行も `align` で揃える。
    align_every_line: bool,
    /// `line-break`: strict / loose / anywhere.
    line_break: LineBreak,
    /// `hanging-punctuation`: allow punctuation to hang.
    hanging: bool,
    /// 行末の約物を行の外へ出してよい幅。隣に箱が並ぶ所（表のセルの内側の余白、段組みの段の間）
    /// まで。ほかは限らない。
    overflow_room: f32,
    /// `text-align-last`.
    align_last: Option<TextAlign>,
    /// `white-space: nowrap` / `pre`: no soft breaks.
    nowrap: bool,
    /// `text-justify: inter-character`。
    inter_character: bool,
    /// `text-indent` の `hanging`・`each-line`（[`BreakStyle`] の旗）。0 なら、字下げは段落の頭の
    /// 項目のまま行に置く。
    indent_rules: u8,
    /// `indent_rules` があるときの字下げの長さ。段落の頭の項目から取る。
    indent_px: f32,
    /// 割合の字下げ（行の長さの何倍か）と、それを掛ける長さ。
    indent_share: f32,
    indent_base: f32,
    /// 今の行に足す字下げ。行の外へ出す字の分は、引いてある。
    line_indent: f32,
    /// 最初の行の頭の始め括弧を行の外へ出すかを、まだ見ていない。
    hang_first: bool,
    /// ブロックの境（表のセルの中の段落の切れ目）で、`hang_first` を戻す値。
    block_hang_first: bool,
    /// 今の行で行の外へ出す、頭の字の幅。
    line_hang: f32,
    /// ハイフンで終わる行が続いてよい数と、直前まで続いた数。
    hyphen_limit: u8,
    hyphen_run: u8,
    /// 次の行は、段落の頭か、字下げを数え直す強制改行の後。
    indent_head: bool,
    /// 今の行は、そういう行。
    at_indent_head: bool,
    /// 今の行の長さ（`finish` が、行の端のルビを直したあとの長さを確かめるのに使う）。
    max_len: f32,
    /// 呼び出しを止める印。立ったら行を作らない。組版の呼び出しの外で測るときは `None`。
    shared: Option<&'a RunShared>,
}

/// 行頭の一覧の印の項目か。
fn is_list_marker(item: &Item) -> bool {
    matches!(item, Item::Glyph(g) if g.annotation)
        || matches!(item, Item::InlineImage { lift: None, .. })
        || matches!(item, Item::Tcy { glyphs, .. } if glyphs.iter().all(|g| g.annotation))
}

/// `room` に入る、語の頭の字形の数。分けるたびに進むように、少なくとも 1 まとまりは入れる。
fn word_fit(glyphs: &[Glyph], room: f32) -> usize {
    let mut used = 0.0;
    let mut fit = 0;
    while fit < glyphs.len() {
        // 前進幅の無い字形の前と、整形の 1 まとまりの中と、禁則で離せない字の間では分けないので、
        // そこまでを 1 度に数える。
        let end = glyphs[fit..]
            .windows(2)
            .position(|w| {
                w[1].advance > 0.0
                    && !w[1].flags.held()
                    && !head_prohibited(w[1].ch)
                    && !end_prohibited(w[0].ch)
            })
            .map_or(glyphs.len(), |n| fit + 1 + n);
        let width: f32 = glyphs[fit..end].iter().map(|g| g.advance).sum();
        if fit > 0 && width > 0.0 && used + width > room {
            break;
        }
        used += width;
        fit = end;
    }
    fit
}

/// 語の頭の 1 まとまりの幅。
fn first_cluster_width(glyphs: &[Glyph]) -> f32 {
    glyphs[..word_fit(glyphs, 0.0)]
        .iter()
        .map(|g| g.advance)
        .sum()
}

/// 行に入らない語の、まだ行に置いていない残り。行の長さは行ごとに違う（回り込みの横など）ので、
/// 行を作るたびに `room` に入る分だけを切り出す。写すのは切り出した分だけで、残りの長さによらない。
#[derive(Clone)]
struct LongWord {
    /// 行を組み直すときに組み手ごと写すので、字形は共有する。
    glyphs: std::sync::Arc<[Glyph]>,
    at: usize,
}

impl LongWord {
    /// 次の行に置く断片。
    fn cut(&mut self, room: f32) -> Vec<Glyph> {
        let len = word_fit(&self.glyphs[self.at..], room);
        let mut piece = self.glyphs[self.at..self.at + len].to_vec();
        if self.at > 0 {
            piece[0].joined = false;
        }
        self.at += len;
        piece
    }

    fn is_done(&self) -> bool {
        self.at >= self.glyphs.len()
    }
}

/// 行の終わりの項目を、記号なら親の字ごと `moved` へ移す（`moved` は後ろの項目が先）。
fn pop_cluster(line: &mut Vec<Item>, moved: &mut Vec<Item>) {
    while let Some(item) = line.pop() {
        let attached = line.last().is_some_and(|last| item.attaches_to(last));
        moved.push(item);
        if !attached {
            break;
        }
    }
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
    #[cfg(test)]
    fn new(items: &'a [Item]) -> Self {
        Self::with_align(items, TextAlign::Start)
    }

    fn with_align(items: &'a [Item], align: TextAlign) -> Self {
        Self {
            items,
            long_ruby: None,
            strut: None,
            has_images: false,
            line_image: false,
            line_counted: false,
            pending: Vec::new(),
            word_buffer: Vec::new(),
            after_space: false,
            last_len: 0,
            wrapped: false,
            align_every_line: false,
            formula_len: None,
            full_len: None,
            skipped: false,
            pos: 0,
            carry: Vec::new(),
            long_word: None,
            align,
            pending_align: None,
            end_inset: 0.0,
            line_inset: 0.0,
            line_break: LineBreak::Normal,
            hanging: false,
            overflow_room: f32::INFINITY,
            align_last: None,
            nowrap: false,
            inter_character: false,
            indent_rules: 0,
            indent_px: 0.0,
            indent_share: 0.0,
            indent_base: 0.0,
            line_indent: 0.0,
            hang_first: false,
            block_hang_first: false,
            line_hang: 0.0,
            hyphen_limit: NO_HYPHEN_LIMIT,
            hyphen_run: 0,
            indent_head: true,
            at_indent_head: true,
            max_len: f32::INFINITY,
            shared: None,
        }
    }

    fn with_style(items: &'a [Item], align: TextAlign, style: &BreakStyle, strut: Strut) -> Self {
        let mut breaker = Self::with_align(items, align);
        breaker.strut = Some(strut);
        breaker.line_break = style.line_break;
        breaker.hanging = style.has(BreakStyle::HANGING);
        breaker.align_last = style.align_last;
        breaker.nowrap = style.has(BreakStyle::NOWRAP);
        breaker.inter_character = style.has(BreakStyle::INTER_CHARACTER);
        breaker.indent_rules = style.flags & BreakStyle::INDENT_RULES;
        breaker.indent_share = f32::from(i16::from_ne_bytes(style.indent_share)) * 1e-4;
        breaker.hang_first = style.has(BreakStyle::HANG_FIRST);
        breaker.block_hang_first = breaker.hang_first;
        breaker.indent_head = !style.has(BreakStyle::CONTINUED);
        breaker.hyphen_limit = style.hyphen_lines;
        breaker
    }

    /// 行の端のルビが、行の外の隣の字へ掛からないようにする。行頭のルビは前の字へ、行末のルビは
    /// 次の字へ掛けず、その側は親文字の外に空けておく。行末で空きが足りなくなるときは、そのルビを
    /// 次の行へ送る（行の先頭では、前の字に掛けない形で組み直される）。
    fn settle_line_edges(&mut self, items: &mut Vec<Item>) {
        let first = items
            .iter()
            .position(|i| !matches!(i, Item::Indent(_) | Item::Space(_)));
        if let Some(Item::Ruby { hang, .. }) = first.and_then(|i| items.get_mut(i)) {
            hang[0] = 0.0;
        }
        let last = items.len().checked_sub(1);
        let Some(Item::Ruby { hang, .. }) = last.and_then(|i| items.get(i)) else {
            return;
        };
        if hang[1] <= 0.0 {
            return;
        }
        let Some(Item::Ruby {
            base,
            rt,
            left,
            overhang,
            hang,
        }) = items.pop()
        else {
            return;
        };
        let freed = Item::Ruby {
            base,
            rt,
            left,
            overhang,
            hang: [hang[0], 0.0],
        };
        let width: f32 = items.iter().map(|i| i.advance()).sum::<f32>() + freed.advance();
        let meaningful = items
            .iter()
            .filter(|i| !matches!(i, Item::Indent(_) | Item::Space(_)))
            .count();
        if width > self.max_len + 0.01 && meaningful > 0 {
            // 掛けていた分を空けると行に入らない。ルビを次の行の頭に送る（掛ける側は元のまま）。
            if let Item::Ruby {
                base,
                rt,
                left,
                overhang,
                ..
            } = freed
            {
                self.carry.insert(
                    0,
                    Item::Ruby {
                        base,
                        rt,
                        left,
                        overhang,
                        hang,
                    },
                );
            }
        } else {
            items.push(freed);
        }
    }

    /// 行が語の途中の分ける位置で終わり、そこのハイフンが描かれていないときに直す。行に収まる
    /// 最後の分ける位置まで戻ってハイフンを描く。収まる位置が無ければ、語の頭から次の行へ送る。
    /// 語が行の頭から始まっていて収まる位置も無いときは、行を変えない。
    fn settle_hyphen(&mut self, line: &mut Vec<Item>) {
        // ハイフンの前では切らない。次の行の頭に来るハイフンは、この行の末尾へ戻す。
        if matches!(self.carry.first(), Some(Item::Hyphen { .. })) {
            line.push(self.carry.remove(0));
        } else if self.carry.is_empty() && matches!(self.rest().next(), Some(Item::Hyphen { .. })) {
            line.extend(self.rest().next().cloned());
            self.consume();
        }
        if !matches!(line.last(), Some(Item::Hyphen { active: false, .. })) {
            return;
        }
        // 次に来るのが字でなければ（空白・句読点・ルビ・画像など）、語の途中ではない。あふれた
        // 空きは読み飛ばしてあるので、直前の項目が空きのときも語の終わり。
        let letter = |i: &Item| {
            matches!(i, Item::Glyph(_) | Item::Sideways(..) | Item::Tcy { .. })
                && i.first_glyph().is_some_and(|g| is_hyphenated_letter(g.ch))
        };
        let mid_word = match self.carry.first() {
            Some(next) => letter(next),
            None => self.rest().next().is_some_and(letter) && !self.after_space,
        };
        if !mid_word {
            return;
        }
        let Some(first) = line
            .iter()
            .position(|i| !matches!(i, Item::Indent(_) | Item::Space(_)))
        else {
            return;
        };
        // 語の頭。分けた断片と、要素で分かれて直前と切れない項目をさかのぼる。
        let mut start = line.len() - 1;
        while start > first
            && (matches!(line[start], Item::Hyphen { .. })
                || line[start].joined()
                || matches!(line[start - 1], Item::Hyphen { .. }))
        {
            start -= 1;
        }
        // 続けてよい数に達したら、語を分けずに次の行へ送る。行が 1 語だけなら分ける。
        let limited = self.hyphen_limit != NO_HYPHEN_LIMIT
            && self.hyphen_run >= self.hyphen_limit
            && start > first;
        let mut width: f32 = line.iter().map(Item::advance).sum();
        let mut at = None;
        for k in (start..line.len()).rev() {
            width -= line[k].advance();
            if !limited
                && matches!(line[k], Item::Hyphen { .. })
                && hyphen_fits(&line[k], width, self.max_len)
            {
                at = Some(k);
                break;
            }
        }
        let cut = match at {
            Some(k) => k + 1,
            None if start > first => start,
            None => return,
        };
        let mut moved = line.split_off(cut);
        if at.is_none() {
            // 語を送った後の行末に、始め括弧を残さない。取り出してから、まとめて前に付ける。
            let mut openings = Vec::new();
            while line.len() > first + 1
                && line
                    .last()
                    .and_then(Item::kinsoku_tail_char)
                    .is_some_and(end_prohibited)
            {
                openings.extend(line.pop());
            }
            if !openings.is_empty() {
                openings.reverse();
                #[cfg(test)]
                OPENING_CARRY_WORK.with(|c| c.set(c.get() + openings.len() + moved.len()));
                openings.append(&mut moved);
                moved = openings;
            }
            trim_trailing_spaces(line);
        } else if let Some(Item::Hyphen { active, .. }) = line.last_mut() {
            *active = true;
        }
        moved.append(&mut self.carry);
        self.carry = moved;
    }

    /// 次に読むのが、まだ引いていない縦組みの語の頭なら、分ける位置の印を入れた並びにする。
    fn expand_next(&mut self) {
        let Some(word) = self.rest().next().and_then(word_runs::lazy_word).cloned() else {
            return;
        };
        let mut chain = std::mem::take(&mut self.word_buffer);
        chain.extend(word_runs::word_at(self.rest()).cloned());
        let n = chain.len();
        word.expand(&mut chain);
        self.replace_next_n(n, chain.drain(..));
        self.keep_word_buffer(chain);
    }

    /// 語を開く作業の入れ物を、次の語のために持つ。
    fn keep_word_buffer(&mut self, buffer: Vec<Item>) {
        if buffer.capacity() <= word_runs::MAX_KEPT_CAPACITY {
            self.word_buffer = buffer;
        }
    }

    fn finish(&mut self, mut items: Vec<Item>, ends_paragraph: bool) -> Line {
        // 段落の最後の行と強制改行の前の行は、`text-align-last` の指定が無ければ両端揃えにしない。
        // 全部の行を `align` で揃える指定（`align_every_line`）の行は、指定を見ない。
        let align = if !ends_paragraph {
            self.align
        } else {
            match self.align_last.filter(|_| !self.align_every_line) {
                Some(last) => last,
                None => match self.align {
                    TextAlign::JustifyLastEnd if !self.align_every_line => TextAlign::End,
                    TextAlign::Justify | TextAlign::JustifyLastEnd => TextAlign::Start,
                    other => other,
                },
            }
        };
        // 字の間をそろえる行は、語の中の分ける位置にも空きを配る。
        if self.inter_character && matches!(align, TextAlign::Justify | TextAlign::JustifyLastEnd) {
            split_all_words(&mut items);
        }
        if !ends_paragraph && !self.nowrap {
            self.settle_hyphen(&mut items);
        }
        self.settle_line_edges(&mut items);
        if self.hyphen_limit != NO_HYPHEN_LIMIT {
            let hyphenated = matches!(items.last(), Some(Item::Hyphen { active: true, .. }));
            self.hyphen_run = if hyphenated {
                self.hyphen_run.saturating_add(1)
            } else {
                0
            };
        }
        if self.line_indent != 0.0 {
            items.insert(0, Item::Indent(self.line_indent));
        }
        // 空けた長さは、行の末尾の印として持つ（[`Line`] を大きくしない）。箱の木が入ったら外す。
        if self.line_inset > 0.0 {
            items.push(Item::EndInset(self.line_inset));
        }
        let holds_next = self.long_word.is_none()
            && self.long_ruby.is_none()
            && matches!(
                self.carry.first().or_else(|| self.rest().next()),
                Some(Item::Math { extra, .. }) if extra.continues && extra.whole_page
            );
        let line = Line {
            items,
            ends_paragraph,
            align,
            flags: Line::flags(self.inter_character, false),
            holds_next,
            break_offset: NO_BREAK_OFFSET,
            metrics: None,
        };
        if let Some((next, every_line)) = self.pending_align.take() {
            self.align = next;
            self.align_every_line = every_line;
        }
        line
    }

    /// 行の頭に置けない字の決まり。
    fn head_banned(&self) -> fn(char) -> bool {
        if self.line_break == LineBreak::Loose {
            head_prohibited_loose
        } else {
            head_prohibited
        }
    }

    /// 次の項目のルビを、行ごとに分けるために取り出す。次の項目がルビのときに呼ぶ。
    fn take_long_ruby(&mut self, at: RubyAt) -> LongRuby<'a> {
        let items: &'a [Item] = self.items;
        let owned = self.pending.pop();
        let item = match &owned {
            Some(item) => item,
            None => {
                self.pos += 1;
                &items[self.pos - 1]
            }
        };
        self.after_space = false;
        let (left, overhang, hang_after) = match item {
            Item::Ruby {
                left,
                overhang,
                hang,
                ..
            } => (*left, *overhang, hang[1]),
            _ => (false, true, 0.0),
        };
        let glyphs = match owned {
            Some(Item::Ruby { base, rt, .. }) => RubyGlyphs::Owned(std::sync::Arc::new((base, rt))),
            _ => match &items[self.pos - 1] {
                Item::Ruby { base, rt, .. } => RubyGlyphs::Borrowed(base, rt),
                _ => RubyGlyphs::Borrowed(&[], &[]),
            },
        };
        LongRuby {
            glyphs,
            at,
            left,
            overhang,
            hang_after,
        }
    }

    /// 前の行から送ったルビがこの行に入らないときは、その後ろを読み直して、行の中と同じ
    /// ように分ける。行に残る分の長さを返す。
    #[cold]
    #[inline(never)]
    fn read_again_from_ruby(&mut self, line: &mut Vec<Item>, used: f32) -> f32 {
        let ruby =
            |i: &Item| matches!(i, Item::Ruby { base, rt, .. } if base.len() + rt.len() >= 2);
        let Some(at) = line.iter().position(ruby) else {
            return used;
        };
        self.pending.extend(line.drain(at..).rev());
        line.iter().map(|i| i.advance()).sum()
    }

    /// 行より長いルビの残りを、この行の分だけ置く。行が埋まれば true。残りが入るときは、
    /// ふつうの項目に戻して false を返す。
    #[cold]
    #[inline(never)]
    fn continue_long_ruby(&mut self, line: &mut Vec<Item>, used: f32, max_len: f32) -> bool {
        let Some(mut long) = self.long_ruby.take() else {
            return false;
        };
        let (base, rt) = long.glyphs.get();
        let room = max_len - used;
        match cut_ruby(base, rt, long.at, long.hang_after, room, self.head_banned()) {
            RubyCut::Whole => {
                self.pending.push(long.rest());
                false
            }
            RubyCut::At {
                len,
                rt_end,
                rt_count,
                owed,
                ..
            } => {
                let mut head = long.take(len, rt_end, rt_count, owed);
                self.justify_ruby_head(&mut head, room);
                line.push(head);
                self.long_ruby = Some(long);
                true
            }
        }
    }

    /// 次の項目のルビが行の頭でも入らないときに、この行の分の切り方を返す。
    #[cold]
    #[inline(never)]
    fn long_ruby_start(
        &self,
        item: &Item,
        line: &[Item],
        room: f32,
    ) -> Option<(RubyAt, usize, usize, usize, usize)> {
        let first = line
            .iter()
            .all(|i| matches!(i, Item::Indent(_) | Item::Space(_)));
        let Item::Ruby { base, rt, hang, .. } = item else {
            return None;
        };
        if !first || base.len() + rt.len() < 2 {
            return None;
        }
        let at = RubyAt {
            base_at: 0,
            rt_at: 0,
            rt_count: 0,
            pairs: RubySplit::new(base, rt).at,
            owed: 0,
        };
        match cut_ruby(base, rt, at, hang[1], room, self.head_banned()) {
            RubyCut::At {
                len,
                rt_end,
                rt_count,
                owed,
                ..
            } => Some((at, len, rt_end, rt_count, owed)),
            RubyCut::Whole => None,
        }
    }

    /// 次の項目のルビを取り出し、この行の分だけ置く。
    #[cold]
    #[inline(never)]
    fn start_long_ruby(
        &mut self,
        line: &mut Vec<Item>,
        (at, len, rt_end, rt_count, owed): (RubyAt, usize, usize, usize, usize),
        max_len: f32,
    ) {
        let room = max_len - line.iter().map(Item::advance).sum::<f32>();
        let mut long = self.take_long_ruby(at);
        let mut head = long.take(len, rt_end, rt_count, owed);
        self.justify_ruby_head(&mut head, room);
        line.push(head);
        self.long_ruby = Some(long);
    }

    /// 長いルビを分けた行は項目が 1 つで、行の項目の間には空きを配れない。両端揃えの段落では、
    /// 足りない長さを親の字の間（語の間があれば語の間）に配る。読みは親の字の中央に付いて動く。
    fn justify_ruby_head(&self, head: &mut Item, room: f32) {
        let slack = room - head.advance();
        if !matches!(self.align, TextAlign::Justify | TextAlign::JustifyLastEnd) || slack <= 0.0 {
            return;
        }
        let Item::Ruby { base, .. } = head else {
            return;
        };
        // 読みの方が長ければ行は読みで決まるので、親の字は行の端まで広げる。
        let slack = room - base.iter().map(|g| g.advance).sum::<f32>();
        let head_banned = self.head_banned();
        let spaced = base.iter().skip(1).any(|g| g.ch == ' ');
        let gap = |prev: &Glyph, next: &Glyph| {
            if next.joined || next.attaches_to(prev) {
                false
            } else if spaced {
                prev.ch == ' '
            } else {
                let latin = |c: char| c != ' ' && c < '\u{2E80}';
                !end_prohibited(prev.ch)
                    && !head_banned(next.ch)
                    && !(latin(prev.ch) && latin(next.ch))
            }
        };
        let count = base.windows(2).filter(|w| gap(&w[0], &w[1])).count();
        if count == 0 {
            return;
        }
        let each = slack / count as f32;
        for i in 1..base.len() {
            if gap(&base[i - 1], &base[i]) {
                base[i - 1].advance += each;
            }
        }
    }

    /// まだ読んでいない項目。
    fn rest(&self) -> impl Iterator<Item = &Item> {
        self.pending.iter().rev().chain(&self.items[self.pos..])
    }

    /// 次の項目を読んだことにする。
    fn consume(&mut self) {
        let space = matches!(self.rest().next(), Some(Item::Space(_)));
        self.after_space = space;
        if self.pending.pop().is_none() {
            self.pos += 1;
        }
    }

    /// 次の項目を `with` に置き換える。
    fn replace_next(&mut self, with: impl IntoIterator<Item = Item>) {
        self.replace_next_n(1, with);
    }

    /// 次の `count` 個の項目を `with` に置き換える。かかる時間は、`count` と `with` の数。
    fn replace_next_n(&mut self, count: usize, with: impl IntoIterator<Item = Item>) {
        let buffered = self.pending.len();
        self.pos += count.saturating_sub(buffered);
        self.pending.truncate(buffered - count.min(buffered));
        let start = self.pending.len();
        self.pending.extend(with);
        self.pending[start..].reverse();
    }

    /// 次に置く式に使える長さ。行にあるのが字下げ・空き・始め括弧だけのときは、その分を引く
    /// （式の前では切れないので、同じ行に収める）。
    fn formula_room(&self, line: &[Item], max_len: f32) -> f32 {
        let len = self.formula_len.unwrap_or(max_len);
        let leads = |i: &Item| {
            matches!(i, Item::Indent(_) | Item::Space(_))
                || i.kinsoku_tail_char().is_some_and(end_prohibited)
        };
        if !matches!(self.rest().next(), Some(Item::Math { .. })) || !line.iter().all(leads) {
            return len;
        }
        len - line.iter().map(Item::advance).sum::<f32>()
    }

    /// 回り込みで狭くなった行の残りに入らないが、回り込みの無い行には丸ごと入る、
    /// 分けられる式か。行に何も無ければ、空の行を置いて回り込みの下へ進む。
    fn moves_past_float(&self, item: &Item, line: &[Item], max_len: f32) -> bool {
        let (advance, extra) = match item {
            Item::Math { advance, extra, .. } => (advance, extra),
            Item::InlineImage { lift: Some(_), .. } => {
                return image_moves_past_float(item, self.full_len, max_len);
            }
            _ => return false,
        };
        let Some(full) = self.full_len.filter(|&full| full > max_len + 0.5) else {
            return false;
        };
        let used: f32 = line.iter().map(Item::advance).sum();
        let forced = extra.breaks.iter().any(|b| b.kind == MathBreakKind::Forced);
        !self.nowrap
            && !extra.continues
            && !forced
            && !extra.breaks.is_empty()
            && *advance > max_len - used
            && *advance <= full
    }

    /// 次の項目の式を取り出す。`replace_next` で置き換える。
    fn take_math(&mut self) -> Item {
        match self.pending.last_mut() {
            Some(item) => std::mem::replace(item, Item::Break(NO_BREAK_OFFSET)),
            // 段落の項目は借りているので、最初に割るときだけ写す。
            None => match &self.items[self.pos] {
                Item::Math {
                    glyphs,
                    baseline_size,
                    extra,
                    width,
                    ascent,
                    height,
                    advance,
                    cross,
                    sideways,
                } => Item::Math {
                    glyphs: glyphs.clone(),
                    baseline_size: *baseline_size,
                    extra: Box::new(MathExtra {
                        rects: extra.rects.clone(),
                        scale: extra.scale,
                        fallback: Vec::new(),
                        breaks: extra.breaks.clone(),
                        split: extra.split,
                        continues: extra.continues,
                        whole_page: extra.whole_page,
                        described: extra.described,
                        unshrunk: extra.unshrunk,
                        display: extra.display,
                        measure: extra.measure,
                        lift: extra.lift,
                    }),
                    width: *width,
                    ascent: *ascent,
                    height: *height,
                    advance: *advance,
                    cross: *cross,
                    sideways: *sideways,
                },
                item => item.clone(),
            },
        }
    }

    /// 式を分ける所を選ぶ。`rest` は行の残り、`room` は式に使える行の全長、`at_head` は行に式より
    /// 前の字が無いこと。分けるのは、必ず分ける所と、行の全長より長い式だけ。
    fn math_cut(item: &Item, rest: f32, room: f32, at_head: bool) -> Option<usize> {
        let Item::Math { advance, extra, .. } = item else {
            return None;
        };
        let breaks = &extra.breaks;
        let fits = |b: &MathBreak| b.x <= rest;
        let forced = breaks
            .iter()
            .position(|b| b.kind == MathBreakKind::Forced)
            .filter(|&k| fits(&breaks[k]));
        if forced.is_some() {
            return forced;
        }
        if *advance <= room {
            return None;
        }
        let kinds = [
            MathBreakKind::Relation,
            MathBreakKind::Binary,
            MathBreakKind::Separator,
        ];
        // 行の半分より後ろで分けられる種類を先に選び、順が同じ中では、いちばん後ろの所。
        let pick = |bad: bool, from: f32| {
            kinds.into_iter().find_map(|kind| {
                (0..breaks.len())
                    .filter(|&k| {
                        let b = &breaks[k];
                        b.kind == kind
                            && (b.rank <= MathBreak::BAD) == bad
                            && b.x >= from
                            && fits(b)
                    })
                    .max_by_key(|&k| (breaks[k].rank, k))
            })
        };
        pick(false, rest * 0.5)
            .or_else(|| pick(false, 0.0))
            .or_else(|| pick(true, rest * 0.5))
            .or_else(|| pick(true, 0.0))
            // 行の頭でも入る所が無ければ、最初の所で分けて、その区間だけを縮める。
            .or_else(|| (at_head && !breaks.is_empty()).then_some(0))
    }

    /// 次に読む字が行の外へ出す始め括弧なら、その送りの幅。詰めた後の送りを使う。
    #[inline(never)]
    fn start_hang(&self) -> f32 {
        // 幅のある空き（縦書きの空白など）の向こうの括弧は、行の端の字ではないので出さない。
        let head = self.rest().find(|item| {
            !matches!(
                item,
                Item::Indent(_) | Item::EndInset(_) | Item::AlignChange(..)
            ) && !matches!(item, Item::Space(px) if *px == 0.0)
        });
        let glyph = match head {
            Some(Item::Glyph(g)) => Some(g),
            Some(Item::Ruby { base, .. }) => base.first(),
            Some(Item::Sideways(glyphs, _)) => glyphs.first(),
            _ => None,
        };
        glyph
            .filter(|g| !g.annotation && hangs_at_start(g.ch))
            .map_or(0.0, |g| g.advance)
    }

    /// `indent_rules` があるとき、今の行に足す字下げ。
    #[inline(never)]
    fn indent_of_line(&self) -> f32 {
        let hanging = self.indent_rules & BreakStyle::INDENT_HANGING != 0;
        if self.at_indent_head != hanging {
            self.indent_px + self.indent_share * self.indent_base
        } else {
            0.0
        }
    }

    fn next_line(&mut self, max_len: f32) -> Option<Line> {
        self.line_image = false;
        self.line_counted = false;
        if self.has_images {
            for item in &self.carry {
                self.line_image |= is_aligned_image(item);
                self.line_counted |= self.strut.is_some_and(|s| counts_in_height(item, s));
            }
        }
        let mut line = self.break_line(max_len)?;
        self.last_len = line.items.len();
        line.flags = Line::flags(line.inter_character(), self.line_image);
        let counted = self.line_counted;
        if let Some(strut) = self.strut.filter(|s| s.block.is_some() || counted) {
            line.metrics = Some(line_metrics(&line, strut));
        }
        Some(line)
    }

    fn break_line(&mut self, max_len: f32) -> Option<Line> {
        // 取り消されたら行を作らない。途中の結果は呼んだ側が捨てる。
        if self.shared.is_some_and(RunShared::cancelled) {
            return None;
        }
        let full_len = max_len;
        let mut max_len = full_len - self.end_inset;
        let hang_first = self.hang_first;
        self.line_hang = if std::mem::take(&mut self.hang_first) {
            self.start_hang()
        } else {
            0.0
        };
        self.line_indent = -self.line_hang;
        if self.indent_rules != 0 {
            // 回り込みや `text-wrap` の試しで行が狭いときも、割合は元の行の長さに掛ける。
            self.indent_base = self.formula_len.or(self.full_len).unwrap_or(full_len);
            self.at_indent_head = std::mem::take(&mut self.indent_head);
            self.line_indent += self.indent_of_line();
        }
        max_len -= self.line_indent;
        self.max_len = max_len;
        self.line_inset = self.end_inset;
        if let Some(mut word) = self.long_word.take() {
            let piece = Item::Sideways(word.cut(max_len), None);
            if !word.is_done() {
                self.long_word = Some(word);
                return Some(self.finish(vec![piece], false));
            }
            // 最後の断片は、後ろの項目と同じ行に並ぶ。
            self.pending.push(piece);
        }
        let mut line: Vec<Item> = std::mem::take(&mut self.carry);
        // 行より 1 つ多く読んでから戻すので、少し余分に取る。はじめの行は、残りの項目の数まで。
        let expected = match self.last_len {
            0 => (self.items.len() - self.pos.min(self.items.len())).min(FIRST_LINE_ITEMS),
            last => last + 4,
        };
        line.reserve(expected.saturating_sub(line.len()));
        // 前の行から送った式は、この行の長さに合わせて置き直す。
        if let Some(at) = line.iter().position(|i| matches!(i, Item::Math { .. })) {
            let again = line.split_off(at).into_iter().map(|mut item| {
                if let Item::Math { extra, .. } = &mut item {
                    if let Some(factor) = extra.unshrunk.take() {
                        scale_math(&mut item, factor.recip());
                    }
                }
                item
            });
            let again: Vec<Item> = again.collect();
            self.pending.extend(again.into_iter().rev());
        }
        let mut used: f32 = line.iter().map(|i| i.advance()).sum();
        if !self.nowrap && used > max_len {
            used = self.read_again_from_ruby(&mut line, used);
        }
        if self.long_ruby.is_some() && self.continue_long_ruby(&mut line, used, max_len) {
            return Some(self.finish(line, false));
        }
        if !self.nowrap && used > max_len {
            split_all_words(&mut line);
            // The rest of a word split on the previous line is still wider than a line.
            if let Some(Item::Sideways(glyphs, _)) = line.first() {
                let wide = glyphs.iter().map(|g| g.advance).sum::<f32>() > max_len;
                if wide {
                    let mut word = LongWord {
                        glyphs: glyphs.as_slice().into(),
                        at: 0,
                    };
                    let head = Item::Sideways(word.cut(max_len), None);
                    // 残りは次に読む項目の前に積む。`carry` に置くと、行のたびに全部を写す。
                    self.pending.extend(line.drain(1..).rev());
                    self.long_word = Some(word);
                    return Some(self.finish(vec![head], false));
                }
            }
            // 送った語が分ける位置を持ち、この行より長い（前の行より狭い行など）。収まる所で
            // いったん切り、ハイフンの位置は `finish` で決める。
            if line.iter().any(|i| matches!(i, Item::Hyphen { .. })) {
                let mut width = 0.0;
                let mut fit = line
                    .iter()
                    .take_while(|i| {
                        width += i.advance();
                        width <= max_len
                    })
                    .count()
                    .max(1);
                if fit < line.len() {
                    // 収まる中に分ける位置があれば、その直後で切る。行末のハイフンは `finish` が
                    // 確かめる。要素の境でつながった断片の間で切ると、ハイフンなしで分かれる。
                    if let Some(point) = line[..fit]
                        .iter()
                        .rposition(|i| matches!(i, Item::Hyphen { .. }))
                    {
                        fit = point + 1;
                    }
                    self.carry = line.split_off(fit);
                    return Some(self.finish(line, false));
                }
            }
        }
        // 前の行で分けた割注の残りが、まだ 1 行に収まらない。
        if let [item] = line.as_slice() {
            if !self.nowrap {
                if let Some((head, tail)) = warichu::split(item, max_len, true) {
                    self.carry = vec![tail];
                    return Some(self.finish(vec![head], false));
                }
            }
        }
        let mut cluster = ClusterRun::default();
        loop {
            // 1 行が長いまとまりや見えない字で伸びる間も、取り消しの印を見る。
            if line.len() % CANCEL_CHECK_ITEMS == CANCEL_CHECK_ITEMS - 1
                && self.shared.is_some_and(RunShared::cancelled)
            {
                return None;
            }
            let item: &Item = match self.pending.last() {
                Some(item) => item,
                None => match self.items.get(self.pos) {
                    Some(item) => item,
                    None => break,
                },
            };
            match item {
                Item::EndInset(px) => {
                    let px = *px;
                    self.consume();
                    self.end_inset = px;
                    // 行の途中の切り替えは、次の行から効く。
                    if line
                        .iter()
                        .all(|i| matches!(i, Item::Indent(_) | Item::Space(_)))
                    {
                        max_len = full_len - px - self.line_indent;
                        self.max_len = max_len;
                        self.line_inset = px;
                    }
                    continue;
                }
                Item::AlignChange(next, every_line) => {
                    let (next, every_line) = (*next, *every_line);
                    // 独立した行の式の前後では、行を改める。
                    if (every_line || self.align_every_line)
                        && line
                            .iter()
                            .any(|i| !matches!(i, Item::Indent(_) | Item::Space(_)))
                    {
                        trim_trailing_spaces(&mut line);
                        return Some(self.finish(line, true));
                    }
                    self.consume();
                    if line
                        .iter()
                        .all(|i| matches!(i, Item::Indent(_) | Item::Space(_)))
                    {
                        self.align = next;
                        self.align_every_line = every_line;
                    } else {
                        self.pending_align = Some((next, every_line));
                    }
                    continue;
                }
                Item::Indent(px) if self.indent_rules != 0 => {
                    // 段落の頭の字下げ。行には置かず、字下げする行を組むたびに足す。
                    self.indent_px = *px;
                    self.consume();
                    max_len += self.line_indent;
                    self.line_indent = self.indent_of_line() - self.line_hang;
                    max_len -= self.line_indent;
                    self.max_len = max_len;
                    continue;
                }
                Item::Break(at) => {
                    let at = *at;
                    // A forced break ends the line it is on, also an empty one:
                    // `<br/><br/>` and `<p><br/></p>` leave a blank line. The last break
                    // of the items only closes the block, so it adds no empty line.
                    self.consume();
                    if !line.is_empty() || self.rest().next().is_some() {
                        // 行に字下げや空きだけがあるものも空行。
                        let blank = !line.iter().any(shows_something);
                        let mut finished = self.finish(line, true);
                        if self.indent_rules & BreakStyle::INDENT_EACH_LINE != 0 {
                            self.indent_head = true;
                        }
                        // ブロックを閉じる改行の後に続きがあるのは、表のセルの中の次の段落。
                        if at == NO_BREAK_OFFSET {
                            self.indent_head = true;
                            self.indent_px = 0.0;
                            self.hang_first = self.block_hang_first;
                        }
                        if blank {
                            finished.break_offset = at;
                        }
                        return Some(finished);
                    }
                    continue;
                }
                Item::Space(_) if line.is_empty() => {
                    self.consume();
                    continue;
                }
                Item::Glyph(g) if g.marks.kept() == Kept::Tab => {
                    let mut tab = g.clone();
                    let stop = tab.advance;
                    if stop > 0.0 {
                        let mut advance = stop - used.rem_euclid(stop);
                        // 0.5ch に満たなければ、その次の位置まで送る。
                        if advance < tab.font_size * 0.25 {
                            advance += stop;
                        }
                        tab.advance = advance;
                    }
                    tab.marks.set_kept(Kept::Space);
                    self.replace_next([Item::Glyph(tab)]);
                    continue;
                }
                // 折り返した行の頭の空白は、前の行の末にぶら下がるものとして捨てる。
                Item::Glyph(g)
                    if g.ch == ' '
                        && (g.marks.kept() == Kept::No || self.wrapped)
                        && line
                            .iter()
                            .all(|i| matches!(i, Item::Indent(_) | Item::Space(_))) =>
                {
                    self.consume();
                    continue;
                }
                // 行の頭でも入らないルビは、行ごとに分けて置く。字下げや空きの後ろに来たルビは、
                // あふれた所で同じことをする。ここでは行が空のときだけ長さを測る。
                Item::Ruby { .. }
                    if !self.nowrap && line.is_empty() && used + item.advance() > max_len =>
                {
                    if let Some(cut) = self.long_ruby_start(item, &line, max_len - used) {
                        self.start_long_ruby(&mut line, cut, max_len);
                        return Some(self.finish(line, false));
                    }
                }
                _ => {}
            }
            // 行より長い式は、分けられる所で分け、残りは行に収まる大きさに縮める。
            // 下限より小さくなる式は、本文の字に置き換える。
            let mut room = self.formula_room(&line, max_len);
            // 回り込みで狭い行に、広い行なら丸ごと入る式は、割らずに次の行へ送る。
            if self.moves_past_float(item, &line, max_len) {
                trim_trailing_spaces(&mut line);
                // 何も無い行は、段落の 1 行目に数えず、字下げを次の行へ持ち越す。
                if !line.iter().any(shows_something) {
                    self.carry = std::mem::take(&mut line);
                    self.skipped = true;
                    if self.indent_rules != 0 {
                        self.indent_head = self.at_indent_head;
                    }
                    self.hang_first = hang_first;
                }
                return Some(self.finish(line, false));
            }
            if let Item::Math { extra, .. } = item {
                let empty = line
                    .iter()
                    .all(|i| matches!(i, Item::Indent(_) | Item::Space(_)));
                if extra.continues && !empty {
                    trim_trailing_spaces(&mut line);
                    return Some(self.finish(line, false));
                }
                // ページを分けない式の終わりの行に、次の同じ式の頭を分けて置くと、2 つの組が行で
                // つながり、ページの境でどちらも分かれうる。次の式は行を改めてから分ける。
                if extra.whole_page
                    && !extra.continues
                    && !extra.breaks.is_empty()
                    && item.advance() > max_len - used
                    && line.iter().any(|i| {
                        matches!(i, Item::Math { extra, .. } if extra.continues && extra.whole_page)
                    })
                {
                    trim_trailing_spaces(&mut line);
                    return Some(self.finish(line, false));
                }
                // 字下げが行の長さと同じほど大きいときは、式の行の字下げを取る。
                if room <= 1.0 && empty && !line.is_empty() {
                    line.clear();
                    cluster = ClusterRun::default();
                    used = 0.0;
                    room = self.formula_len.unwrap_or(max_len);
                }
                let longest = item.min_width();
                if !extra.continues
                    && longest > room
                    && room > 1.0
                    && extra.scale * room / longest < math::MIN_FORMULA_SCALE
                    && !extra.fallback.is_empty()
                {
                    let fallback = extra.fallback.clone();
                    self.replace_next(fallback);
                    continue;
                }
                let leads = line.iter().all(|i| {
                    matches!(i, Item::Indent(_) | Item::Space(_))
                        || i.kinsoku_tail_char().is_some_and(end_prohibited)
                });
                if !self.nowrap {
                    if let Some(k) = Self::math_cut(item, max_len - used, room, leads) {
                        let whole = self.take_math();
                        let (head, tail) = split_math(whole, k, room);
                        self.replace_next([head].into_iter().chain(tail));
                        continue;
                    }
                }
            }
            // 行頭のルビは、前の行の字へ掛けない（その側は親文字の外に空ける）。
            let unhung;
            let item = match item {
                Item::InlineImage { lift: Some(_), .. } => {
                    self.has_images = true;
                    // 紙の版面の画像は、本の宣言した大きさで置く。
                    let shrunk = if self.shared.is_some_and(|shared| shared.paper) {
                        None
                    } else {
                        fitted_image(item, &line, max_len - used)
                    };
                    let placed = match shrunk {
                        Some(shrunk) => {
                            unhung = shrunk;
                            &unhung
                        }
                        None => item,
                    };
                    self.line_image = true;
                    if let Some(strut) = self.strut {
                        self.line_counted |= counts_in_height(placed, strut);
                    }
                    placed
                }
                Item::Ruby {
                    base,
                    rt,
                    left,
                    overhang,
                    hang,
                } if hang[0] > 0.0
                    && line
                        .iter()
                        .all(|i| matches!(i, Item::Indent(_) | Item::Space(_))) =>
                {
                    unhung = Item::Ruby {
                        base: base.clone(),
                        rt: rt.clone(),
                        left: *left,
                        overhang: *overhang,
                        hang: [0.0, hang[1]],
                    };
                    &unhung
                }
                Item::Math { advance, extra, .. }
                    if *advance > room
                        && room > 1.0
                        && (extra.breaks.is_empty() || self.nowrap) =>
                {
                    let factor = (room / advance).max(math::MIN_FORMULA_SCALE / extra.scale);
                    let mut shrunk = item.clone();
                    // 丸めの誤差で次の行へ送らないように、わずかに小さくする。
                    scale_math(&mut shrunk, factor * 0.99999);
                    if let Item::Math { extra, .. } = &mut shrunk {
                        extra.unshrunk = Some(factor * 0.99999);
                    }
                    unhung = shrunk;
                    &unhung
                }
                _ => item,
            };
            // 幅の無い記号は親の字と同じ行に置く。幅のある続きの字は、下で幅に数え、入らなければ
            // まとまりごと次の行へ送る。
            let adv = item.advance();
            if adv == 0.0 && line.last().is_some_and(|last| item.attaches_to(last)) {
                line.push(item.clone());
                self.consume();
                continue;
            }
            // 縦組みの語が入りきらないときだけ辞書を引き、語の頭から読み直す。
            if !self.nowrap && used + adv > max_len {
                if let Some(word) = word_runs::lazy_word(item).cloned() {
                    let mut head = std::mem::take(&mut self.word_buffer);
                    let mut joined = item.joined();
                    while joined && line.last().is_some_and(word_runs::is_word_item) {
                        let Some(last) = line.pop() else {
                            break;
                        };
                        joined = last.joined();
                        head.push(last);
                    }
                    cluster = ClusterRun::default();
                    if !head.is_empty() {
                        // 引き算で戻すと、足しただけの行と丸めが食い違い、ちょうど埋まる行の
                        // 判定が変わりうる。
                        used = line.iter().map(Item::advance).sum();
                    }
                    head.reverse();
                    let popped = head.len();
                    head.extend(word_runs::word_at(self.rest()).cloned());
                    let n = head.len() - popped;
                    word.expand(&mut head);
                    self.replace_next_n(n, head.drain(..));
                    self.keep_word_buffer(head);
                    continue;
                }
            }
            if !self.nowrap && used + adv > max_len {
                if let Some(pieces) = split_for_break(item) {
                    self.replace_next(pieces);
                    continue;
                }
            }
            if !self.nowrap && adv > max_len {
                if let Item::Sideways(glyphs, _) = item {
                    // 行頭の印の後ろは、行の頭と同じに扱う。そうしないと、印だけの行ができる。
                    // ただし、生成した字などが行をほぼ埋めていて語の頭の 1 まとまりも入らない
                    // ときは、語を次の行へ送る。欄の中の、本文の最初の字と離さない印は別。
                    let room = max_len - used;
                    if line
                        .iter()
                        .all(|i| matches!(i, Item::Indent(_) | Item::Space(_)) || is_list_marker(i))
                        && (!line.iter().any(is_list_marker)
                            || glyphs.first().is_some_and(|g| g.joined)
                            || first_cluster_width(glyphs) <= room)
                    {
                        if word_fit(glyphs, room) < glyphs.len() {
                            let mut word = LongWord {
                                glyphs: glyphs.as_slice().into(),
                                at: 0,
                            };
                            line.push(Item::Sideways(word.cut(room), None));
                            self.consume();
                            self.long_word = Some(word);
                            return Some(self.finish(line, false));
                        }
                        line.push(Item::Sideways(glyphs.clone(), None));
                        self.consume();
                        return Some(self.finish(line, false));
                    }
                }
            }
            if !self.nowrap {
                let at_start = line
                    .iter()
                    .all(|i| matches!(i, Item::Indent(_) | Item::Space(_)));
                if let Some((head, tail)) = warichu::split(item, max_len - used, at_start) {
                    line.push(head);
                    self.consume();
                    self.carry = vec![tail];
                    return Some(self.finish(line, false));
                }
            }
            if !self.nowrap
                && used + adv > max_len
                && !line.is_empty()
                && !cluster.continues(&line, item)
            {
                if matches!(item, Item::Ruby { .. }) {
                    if let Some(cut) = self.long_ruby_start(item, &line, max_len - used) {
                        self.start_long_ruby(&mut line, cut, max_len);
                        return Some(self.finish(line, false));
                    }
                }
                // あふれたのが空き（和欧間の空きなど）なら、切れるかどうかは、その次の項目で決まる。
                // 空きが長く続いても調べる数は増えない。次の行は頭の空きを読み飛ばすので、
                // 同じ並びを先まで調べるのは 2 回まで。
                let next = match item {
                    Item::Space(_) => self
                        .rest()
                        .inspect(|_| {
                            #[cfg(test)]
                            SPACE_LOOKAHEAD_WORK.with(|c| c.set(c.get() + 1));
                        })
                        .find(|i| !matches!(i, Item::Space(_)))
                        .unwrap_or(item),
                    _ => item,
                };
                // 行末の語を割るのは、行を分ける所がさかのぼるときだけでよい。
                let walks_back = next.joined()
                    || [item, next]
                        .iter()
                        .any(|i| i.kinsoku_head_char().is_some_and(head_prohibited))
                    || tail_char(&line).is_some_and(end_prohibited)
                    // 行末が分ける位置の印なら、ハイフンが収まらないときに前の切れ目を探す。
                    || [line.last(), Some(next)]
                        .iter()
                        .any(|i| matches!(i, Some(Item::Hyphen { .. })));
                if walks_back {
                    split_tail_words(&mut line);
                }
                let mut carry = Vec::new();
                if keep_joined(&mut line, &mut carry, next, max_len) {
                    self.carry = carry;
                    trim_trailing_spaces(&mut line);
                    return Some(self.finish(line, false));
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
                    hang,
                } = item
                {
                    if base.len() >= 2 {
                        let mut fit = 0usize;
                        let mut acc = used;
                        while fit < base.len() && acc + base[fit].advance <= max_len {
                            acc += base[fit].advance;
                            fit += 1;
                        }
                        // 組の境があれば、収まる中で最後の境で分ける。無ければ次の行へ送り、
                        // 行の頭（字下げと空きだけの行も含む）でも収まらない組だけを途中で分ける。
                        if fit < base.len() {
                            let start = base[1..=fit]
                                .iter()
                                .rposition(|g| g.marks.pair_start() && !g.flags.held());
                            if let Some(start) = start {
                                fit = start + 1;
                            } else if base[fit..].iter().any(|g| g.marks.pair_start())
                                && line
                                    .iter()
                                    .any(|i| !matches!(i, Item::Indent(_) | Item::Space(_)))
                            {
                                fit = 0;
                            }
                        }
                        // 字のまとまりの途中では分けない。
                        while fit > 0 && base.get(fit).is_some_and(|g| g.flags.held()) {
                            fit -= 1;
                        }
                        if fit >= 1 && fit < base.len() {
                            // 読みは前進幅のある字形で数え、記号は親の字と同じ側に残す。
                            let rt_fit = RubySplit::new(base, rt).reading(fit);
                            let mut count = 0;
                            let cut = rt
                                .iter()
                                .enumerate()
                                .position(|(i, g)| {
                                    let end =
                                        count >= rt_fit && ends_reading(g) && !in_cluster(rt, i);
                                    count += usize::from(g.advance > 0.0);
                                    end
                                })
                                .unwrap_or(rt.len());
                            let head = Item::Ruby {
                                base: base[..fit].to_vec(),
                                rt: rt[..cut].to_vec(),
                                left: *left,
                                overhang: *overhang,
                                hang: [hang[0], 0.0],
                            };
                            let tail = Item::Ruby {
                                base: base[fit..].to_vec(),
                                rt: rt[cut..].to_vec(),
                                left: *left,
                                overhang: *overhang,
                                hang: [0.0, hang[1]],
                            };
                            // 読みが親の字より少し長いだけなら、そのまま置く。親の字の 1 字分より
                            // 外へ出るときは、読みも数えて切り直し、入る所が無ければ次の行へ送る。
                            let room = max_len - used;
                            let spare = base.first().map_or(0.0, |g| g.font_size);
                            if head.advance() <= room + spare {
                                line.push(head);
                                self.consume();
                                self.carry = vec![tail];
                                return Some(self.finish(line, false));
                            }
                            let at = RubyAt {
                                base_at: 0,
                                rt_at: 0,
                                rt_count: 0,
                                pairs: RubySplit::new(base, rt).at,
                                owed: 0,
                            };
                            let cut = cut_ruby(base, rt, at, hang[1], room, self.head_banned());
                            // 後ろに親の字が残るまとまりの読みは、途中で分けずに次の行で分ける。
                            if let RubyCut::At {
                                len,
                                rt_end,
                                fits: true,
                                owed: 0,
                                ..
                            } = cut
                            {
                                line.push(Item::Ruby {
                                    base: base[..len].to_vec(),
                                    rt: rt[..rt_end].to_vec(),
                                    left: *left,
                                    overhang: *overhang,
                                    hang: [hang[0], 0.0],
                                });
                                let tail = Item::Ruby {
                                    base: rest_of_base(base, len, base.len()),
                                    rt: rt[rt_end..].to_vec(),
                                    left: *left,
                                    overhang: *overhang,
                                    hang: [0.0, hang[1]],
                                };
                                self.consume();
                                self.carry = vec![tail];
                                return Some(self.finish(line, false));
                            }
                        }
                    }
                }
                let head_char = item.kinsoku_head_char();
                let prohibited = if self.line_break == LineBreak::Loose {
                    head_prohibited_loose
                } else {
                    head_prohibited
                };
                if head_char.map(prohibited).unwrap_or(false) {
                    // Loose mode breaks before the punctuation
                    // instead of hanging it past the edge; other
                    // modes keep it off the next line head.
                    let overflow = used + adv - max_len;
                    // 分ける位置の印は数えない。印だけを送っても、句読点の前に字は移らない。
                    // 親の字から離さない記号と見えない字は、親の字と合わせて 1 つに数える。
                    let meaningful = (0..line.len())
                        .filter(|&i| {
                            !matches!(
                                line[i],
                                Item::Indent(_) | Item::Space(_) | Item::Hyphen { .. }
                            ) && !(i > 0 && line[i].attaches_to(&line[i - 1]))
                        })
                        .count();
                    // 行の外へ出すのは、1 字か、句読点だけの並びにする。後ろに閉じ括弧などの
                    // 行頭に置けない字が続くときは、前の字ごと次の行へ送る。調べる数を限るのは、
                    // 長い並びを行のたびに読み直さないためで、超える並びは今までどおりに扱う。
                    // 親の字に重ねる記号と見えない字は、読み飛ばして次の字を見る。
                    let followed = self
                        .rest()
                        .zip(self.rest().skip(1))
                        .take(HANGING_RUN_LOOKAHEAD)
                        .filter(|(previous, i)| !i.is_unseen() && !i.attaches_to(previous))
                        .map(|(_, i)| i)
                        .map_while(|i| i.kinsoku_head_char().filter(|&c| prohibited(c)))
                        .any(|c| !hanging_punctuation(c));
                    let hang = meaningful <= 1
                        || (!followed
                            && (self.hanging
                                || (overflow <= self.overflow_room
                                    && (head_char.map(hanging_punctuation).unwrap_or(false)
                                        || overflow <= adv * 0.5))));
                    if hang {
                        // ぶら下げ / 追い込み: keep this item and
                        // any following head-prohibited run on
                        // this line, past the edge if needed.
                        line.push(item.clone());
                        self.consume();
                        // 行の外へ出す字の数は、先読みと同じ上限まで。
                        for _ in 0..HANGING_RUN_LOOKAHEAD {
                            // 次の語を開くのは、頭の字が行頭に置けないときだけ。
                            let head = self.rest().next().and_then(Item::kinsoku_head_char);
                            if head.is_some_and(prohibited) {
                                self.expand_next();
                            }
                            let next = self
                                .rest()
                                .next()
                                .filter(|next| {
                                    next.kinsoku_head_char().map(prohibited).unwrap_or(false)
                                        || line.last().is_some_and(|last| next.attaches_to(last))
                                })
                                .cloned();
                            let Some(next) = next else {
                                break;
                            };
                            line.push(next);
                            self.consume();
                        }
                        return Some(self.finish(line, false));
                    }
                    // 追い出し: 次の行の頭に置ける字までを、次の行へ送る。行の頭まで
                    // 戻っても置ける所が無ければ、禁則を諦めてこの字の前で切る
                    // （行の外へ伸ばし続けない）。
                    let mut moved: Vec<Item> = push_out_point(&line, prohibited)
                        .map(|split| line.split_off(split))
                        .unwrap_or_default();
                    if !moved.is_empty() {
                        keep_joined(&mut line, &mut moved, next, max_len);
                    }
                    self.carry = moved;
                    trim_trailing_spaces(&mut line);
                    return Some(self.finish(line, false));
                }
                // 行末禁則: opening brackets must not end the
                // line; carry the trailing run over.
                let mut moved: Vec<Item> = Vec::new();
                while line.len() - moved.len() > 1 && tail_char(&line).is_some_and(end_prohibited) {
                    pop_cluster(&mut line, &mut moved);
                }
                moved.reverse();
                if !moved.is_empty() {
                    keep_joined(&mut line, &mut moved, next, max_len);
                }
                self.carry = moved;
                if matches!(item, Item::Space(_)) {
                    self.consume();
                }
                trim_trailing_spaces(&mut line);
                return Some(self.finish(line, false));
            }
            used += adv;
            line.push(item.clone());
            self.consume();
        }
        trim_trailing_spaces(&mut line);
        if line.is_empty() {
            None
        } else {
            Some(self.finish(line, true))
        }
    }
}

/// 圏点の字形の表示項目。範囲は付いている字 `base` のもの。
fn mark_placement(
    base: &Glyph,
    mark: &Glyph,
    x: f32,
    y: f32,
    cell_w: f32,
    cell_h: f32,
) -> DisplayItem {
    let mut item = placement(mark, x, y, cell_w, cell_h, false);
    if let DisplayItem::Glyph(placed) = &mut item {
        placed.set_of_base();
        if !base.flags.continues_cluster() {
            placed.char_offset = base.char_offset;
            placed.char_len = base.char_len;
        }
    }
    item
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
        glyph_id: g.glyph_id,
        weight: FontWeight(g.weight.0),
        char_len: g.char_len,
        draw: GlyphPlacement::draw_bits(g.flags, rotate),
        offset: g.offset,
        kind: match g.annotation {
            true => GlyphKind::Annotation,
            false => GlyphKind::Text,
        },
    })
}

/// `alttext` の式の本文の字形に印を付ける。
fn mark_described(mut item: DisplayItem, described: bool) -> DisplayItem {
    if let DisplayItem::Glyph(g) = &mut item {
        if described && g.kind == GlyphKind::Text {
            g.kind = GlyphKind::Described;
        }
    }
    item
}

/// 横書きの行の中で、字の下の端より下に残す長さ。行の厚みは `advance`。
fn under_text(advance: f32) -> f32 {
    advance * 0.12
}

/// 横書きの行の中の字の下の端の、行の上の端からの位置。行の厚みは `advance` で、下の余りは
/// 行が持つ物（無ければ [`under_text`]）。
fn line_bottom(line: &Line, advance: f32) -> f32 {
    advance - line.under().unwrap_or_else(|| under_text(advance))
}

/// 式の基準線の、行の上の端からの位置。`bottom` は [`line_bottom`]。
fn math_baseline(bottom: f32, baseline_size: f32) -> f32 {
    bottom - baseline_size * math::LINE_DESCENT
}

thread_local! {
    /// [`align_offsets`] が使い回す、項目ごとの空きと、空けてよい項目の番号の入れ物。
    static GAPS: std::cell::Cell<Vec<f32>> = const { std::cell::Cell::new(Vec::new()) };
    static ALLOWED: std::cell::Cell<Vec<usize>> = const { std::cell::Cell::new(Vec::new()) };
}

/// 行の項目ごとの、前に入れる空き。両端を揃えない行では空で、入れ物は行ごとに使い回す。
struct Gaps(Vec<f32>);

impl std::ops::Deref for Gaps {
    type Target = Vec<f32>;

    fn deref(&self) -> &Vec<f32> {
        &self.0
    }
}

impl std::ops::DerefMut for Gaps {
    fn deref_mut(&mut self) -> &mut Vec<f32> {
        &mut self.0
    }
}

impl Drop for Gaps {
    fn drop(&mut self) {
        if self.0.capacity() <= word_runs::MAX_KEPT_CAPACITY {
            GAPS.set(std::mem::take(&mut self.0));
        }
    }
}

/// Start offset, per-item extra gaps (indexed by item, applied
/// before it) and per-space extra gap for a line under `align`.
/// Justification prefers widening word spaces (Latin text),
/// up to one em each while another gap can take the rest; the
/// remaining slack spreads between items, but never after an
/// opening bracket or before closing/head-prohibited
/// punctuation. The line always reaches the end; only a line
/// with no place to widen (a single word or glyph) stays short.
fn align_offsets(line: &Line, max_len: f32, align: TextAlign) -> (f32, Gaps, f32) {
    // 分けた独立した行の式は、行ごとに中央へ寄せず、同じ幅の枠の頭にそろえる。
    let measure = line.items.iter().find_map(|i| match i {
        Item::Math { extra, .. } => Some(extra.measure),
        _ => None,
    });
    let len: f32 = line
        .items
        .iter()
        .map(|i| i.advance())
        .sum::<f32>()
        .max(measure.unwrap_or(0.0))
        .min(max_len);
    let slack = (max_len - len).max(0.0);
    let zero = Gaps(Vec::new());
    match align {
        TextAlign::Start => (0.0, zero, 0.0),
        TextAlign::End => (slack, zero, 0.0),
        TextAlign::Center => (slack / 2.0, zero, 0.0),
        TextAlign::Justify | TextAlign::JustifyLastEnd => {
            if line.items.len() < 2 {
                (0.0, zero, 0.0)
            } else {
                let spaces = line
                    .items
                    .iter()
                    .filter(|i| matches!(i, Item::Glyph(g) if g.ch == ' ' && !g.annotation))
                    .count();
                // Gap before item i is allowed unless the
                // previous item ends with an opening bracket or
                // this item starts with head-prohibited
                // punctuation.
                let mut gaps = Gaps(GAPS.take());
                gaps.clear();
                gaps.resize(line.items.len(), 0.0);
                let mut allowed = ALLOWED.take();
                allowed.clear();
                // 行の頭の一覧の印と、その後ろは空けない。印の前には字下げが並ぶことがある。
                let head = line
                    .items
                    .iter()
                    .take_while(|item| is_list_marker(item) || matches!(item, Item::Indent(_)))
                    .count();
                let marker = if line.items[..head].iter().any(is_list_marker) {
                    head
                } else {
                    0
                };
                // この項目より前で、最後の見える項目。
                let mut seen = line.items[..line.items.len().min(marker + 1)]
                    .iter()
                    .rev()
                    .find(|item| !item.is_unseen());
                for i in marker + 1..line.items.len() {
                    let previous = seen;
                    if !line.items[i].is_unseen() {
                        seen = Some(&line.items[i]);
                    }
                    let prev_open = previous
                        .and_then(Item::kinsoku_tail_char)
                        .is_some_and(end_prohibited);
                    let this_head = line.items[i]
                        .kinsoku_head_char()
                        .map(head_prohibited)
                        .unwrap_or(false);
                    // 行の頭の見えない字の後ろは、行の頭と同じで空けない。
                    let indent = matches!(line.items[i], Item::Indent(_))
                        || previous.is_none_or(|item| matches!(item, Item::Indent(_)));
                    // 分ける位置の印と行末のハイフンは、前の字に付ける。印の後ろの語の続きにも
                    // 空けない（印で区切れるので、そこの字には `joined` が付いていない）。
                    let hyphen = matches!(line.items[i], Item::Hyphen { .. })
                        || (!line.inter_character() && continues_hyphenated_word(&line.items, i));
                    let joined = line.items[i].joined()
                        && (!line.inter_character()
                            || splits_spaced_script(line, i)
                            || is_em_dash_pair(&line.items[i - 1], &line.items[i]));
                    let mark = line.items[i].attaches_to(&line.items[i - 1]);
                    // URL などを `/` の後で分けた所は、折り返せるだけで、字の間は空けない。
                    let slash = !line.inter_character()
                        && line.items[i - 1].last_glyph().is_some_and(|g| g.ch == '/')
                        && line.items[i]
                            .first_glyph()
                            .is_some_and(|g| g.ch != ' ' && g.ch < '\u{2E80}');
                    // 行の末尾で右の端を空ける印の前には、空きを置かない。
                    let end = matches!(line.items[i], Item::EndInset(_));
                    if !(prev_open
                        || this_head
                        || indent
                        || joined
                        || hyphen
                        || mark
                        || slash
                        || end)
                    {
                        allowed.push(i);
                    }
                }
                // 語の間を先に広げる。字の間にも配れる行は語の間を 1em で止め、
                // 配れない行は語の間だけで端まで広げる。
                let space_gap = if spaces == 0 {
                    0.0
                } else if allowed.is_empty() {
                    slack / spaces as f32
                } else {
                    (slack / spaces as f32).min(line_max_font(line).max(1.0))
                };
                let rest = slack - space_gap * spaces as f32;
                if !allowed.is_empty() && rest > 0.0 {
                    let each = rest / allowed.len() as f32;
                    for &i in &allowed {
                        gaps[i] = each;
                    }
                }
                if allowed.capacity() <= word_runs::MAX_KEPT_CAPACITY {
                    ALLOWED.set(allowed);
                }
                (0.0, gaps, space_gap)
            }
        }
    }
}

/// 行の頭で残りの長さ `room` より長い画像を、収まる大きさに縮めた物。一覧の印の後ろも行の頭で、
/// 残りが 1 字より狭いときは縮めず次の行へ送る。
/// 画像は少ないので、行分けの本体には展開しない。
#[inline(never)]
fn fitted_image(item: &Item, line: &[Item], room: f32) -> Option<Item> {
    let advance = item.advance();
    let at_head = line
        .iter()
        .all(|i| matches!(i, Item::Indent(_) | Item::Space(_)) || is_list_marker(i));
    let enough = !line.iter().any(is_list_marker) || room >= item_font(item);
    (at_head && enough && advance > room && room > 1.0).then(|| shrink_image(item, room / advance))
}

/// 回り込みで狭い行では縮むが、広い行なら縮まない画像は、下へ送る。
#[inline(never)]
fn image_moves_past_float(item: &Item, full_len: Option<f32>, max_len: f32) -> bool {
    let advance = item.advance();
    full_len.is_some_and(|full| full > max_len + 0.5 && advance > max_len && advance <= full)
}

/// 行より長い行内の画像を、縦横の比を保って縮めた写し。
fn shrink_image(item: &Item, factor: f32) -> Item {
    let mut shrunk = item.clone();
    if let Item::InlineImage {
        width,
        height,
        advance,
        cross,
        ..
    } = &mut shrunk
    {
        // 丸めの誤差で次の行へ送らないように、わずかに小さくする。
        let factor = factor * 0.99999;
        for size in [width, height, advance, cross] {
            *size *= factor;
        }
    }
    shrunk
}

/// 分ける位置の後ろに来ると、語の途中になる字。
fn is_hyphenated_letter(c: char) -> bool {
    c.is_alphanumeric() || word_joins::in_spaced_script(c)
}

/// 項目 `i` が、分ける位置の印を挟んで、前の字から続く語の字か。
fn continues_hyphenated_word(items: &[Item], i: usize) -> bool {
    let word = |g: Option<&Glyph>| {
        g.is_some_and(|g| is_word_letter(g.ch) || word_joins::in_spaced_script(g.ch))
    };
    i >= 2
        && matches!(items[i - 1], Item::Hyphen { active: false, .. })
        && word(items[i - 2].last_glyph())
        && word(items[i].first_glyph())
}

/// 項目 `i` の直前の空きが、分かち書きする文字の字の隣になるか。
fn splits_spaced_script(line: &Line, i: usize) -> bool {
    line.items[..i]
        .iter()
        .rev()
        .find(|item| !item.is_unseen())
        .and_then(Item::last_glyph)
        .into_iter()
        .chain(line.items[i].first_glyph())
        .any(|g| word_joins::in_spaced_script(g.ch))
}

/// Largest base font size in a line (ruby readings and emphasis
/// marks excluded; warichu counts at its full size).
fn line_max_font(line: &Line) -> f32 {
    line.items.iter().map(item_font).fold(0.0, f32::max)
}

/// 項目の字の大きさ。式と行内の画像は、行の厚みを決める大きさを返す。
fn item_font(item: &Item) -> f32 {
    fn glyph_max(glyphs: &[Glyph]) -> f32 {
        glyphs.iter().map(|g| g.font_size).fold(0.0, f32::max)
    }
    match item {
        Item::Glyph(g) => g.font_size,
        Item::Ruby { base, .. } => glyph_max(base),
        Item::Tcy { glyphs, cell } => glyph_max(glyphs).max(*cell),
        Item::Sideways(glyphs, _) => glyph_max(glyphs),
        Item::VerticalRun(glyphs) => glyph_max(glyphs),
        Item::Warichu { size, .. } => *size,
        // Cross size converted back through the 1.35 factor
        // in line_advance.
        Item::Math { cross, .. } => cross / 1.35,
        // `line_advance` multiplies by 1.35 again; the image takes its own extent.
        Item::InlineImage { cross, .. } => *cross / 1.35,
        _ => 0.0,
    }
}

/// 折り返さずに 1 行に置く、1 まとまりの字形の数の上限。Unicode の Stream-Safe の形（UAX #15）は
/// 結合する字の続きを 30 までとするので、基の字と合わせて 31 字で、絵文字の並びはもっと短い。それより
/// 大きい数にすれば、ふつうの文のまとまりは分かれず、行の外へ出る字はこの数を超えない。
pub(crate) const MAX_CLUSTER_GLYPHS: usize = 32;

/// 行を組む途中で、取り消しの印を見る間隔（項目の数）。
const CANCEL_CHECK_ITEMS: usize = 1024;

#[cfg(test)]
thread_local! {
    /// 行が 1 まとまりかを調べた項目の数。
    pub(crate) static CLUSTER_CHECK_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    /// 行より長いルビを分けるときに調べた、親の字と読みの字の数。
    pub(crate) static RUBY_SPLIT_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    /// 行があふれた所の空きから、空きでない項目を先へ調べた項目の数。
    pub(crate) static SPACE_LOOKAHEAD_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// 語を送った後の始め括弧を次の行へ移すとき、動かした項目の数。
    pub(crate) static OPENING_CARRY_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// `break-after: avoid` の先読みの仕事の回数。区間を 1 つ見るごとと、行に分けるごとに増える。
    pub(crate) static AVOID_LOOKAHEAD_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    /// 表の欄で、画像の行を探して調べた行の数。
    pub(crate) static CELL_IMAGE_LOOKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// 流れから外す箱を組もうとして、行に分けた数。
    pub(crate) static OUT_OF_FLOW_LINES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// 1 ページ目だけを組むときに、長さを見積もったブロックの数。
    pub(crate) static FIRST_PAGE_BLOCKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// 段組みでない流れの段落を、行に分けた数。
    pub(crate) static FLOW_LINES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `break-after: avoid` の先読みが区間から使う長さ。
struct KeptMeasure {
    /// 先頭の行がページの頭に来たときに下げる量。
    lowering: f32,
    first: f32,
    head: f32,
    full: f32,
}

/// px を 1/4 px 単位の整数にする。行の高さに使う。型を大きくしないように整数で持つ。
/// 箱の中の行と、位置を先に読む所の、1 行の厚み。紙の版面の行は本の行の高さで積む。
fn line_cross_advance(line: &Line, pitch: f32, vertical: bool) -> f32 {
    line_advance(line, Strut::new(pitch, vertical))
}

/// 箱（表のセル、flex・grid の項目）の中の行ごとの、積む向きの位置と高さ。紙の版面は本の行の高さで
/// 積み、ほかは `pitch * factor` ずつ。位置は行の番号から掛けて出し、足し込まない（端数が変わらない）。
fn line_slots(
    lines: &[Line],
    paper: bool,
    pitch: f32,
    factor: f32,
    vertical: bool,
) -> Vec<(f32, f32)> {
    let mut at = 0.0;
    // 背の高い画像の行が、決まった送りより多く取った分の合計。
    let mut taller = 0.0;
    lines
        .iter()
        .enumerate()
        .map(|(i, line)| {
            if paper {
                let step = line_cross_advance(line, pitch, vertical);
                at += step;
                (at - step, step)
            } else {
                let fixed = pitch * factor;
                let step = tall_image_step(line, pitch, vertical).map_or(fixed, |s| s.max(fixed));
                let start = i as f32 * pitch * factor + taller;
                taller += step - fixed;
                (start, step)
            }
        })
        .collect()
}

/// ブロックの `line-height`。
#[derive(Debug, Clone, Copy, PartialEq)]
struct BlockHeight {
    /// 行の高さ（px）。
    line: f32,
    /// ブロックの字の大きさ。
    font: f32,
    /// 掛け直す前の指定の px。
    px: f32,
    /// 数の指定の倍率。長さの指定は 0。
    ratio: f32,
    /// 紙の版面の指定。本の指定のとおりに、CSS の行の箱を作る。
    paper: bool,
}

impl BlockHeight {
    /// `px`（掛け直す前の指定）のブロック。字の大きさの半分より低くはしない。行が低いほど
    /// 1 ページに入る行が増えて、際限が無くなるので。
    fn new(height: LineHeight, font: f32, scale: f32, notes: f32) -> Self {
        let px = height.used_ratio(font) * font;
        Self {
            line: (px * scale).max(font * 0.5).max(notes),
            font,
            px,
            ratio: match height {
                LineHeight::Number(_) => height.used_ratio(font),
                _ => 0.0,
            },
            paper: false,
        }
    }

    /// 紙の版面のブロック。指定が無ければ `normal`。行送りの比と下限は掛けない。
    fn paper(block: &ComputedStyle) -> Self {
        let font = block.font_size;
        let (px, ratio) = match block.line_height {
            Some(LineHeight::Px(px)) => (px.clamp(0.0, 10_000.0), 0.0),
            other => {
                let ratio = other.map_or(NORMAL_LINE_HEIGHT, |l| l.used_ratio(font));
                (font * ratio, ratio)
            }
        };
        Self {
            line: px,
            font,
            px,
            ratio,
            paper: true,
        }
    }
}

impl BlockHeight {
    /// 同じ指定のブロックかを比べる値。
    fn key(self) -> (u32, u32) {
        (self.line.to_bits(), self.ratio.to_bits())
    }
}

/// 字と圏点の間に空ける幅。
fn mark_gap(vertical: bool) -> f32 {
    if vertical {
        2.0
    } else {
        1.0
    }
}

/// ブロックのルビと傍点が要る行の高さ。親の字と、上下の注記の場所を足した物で、注記が無ければ 0。
/// ルビのある行と無い行で間が変わらないように、ブロックの全部の行の下限にする。
fn note_floor(items: &[Item], vertical: bool) -> f32 {
    let mark_gap = mark_gap(vertical);
    let (mut base, mut over, mut under) = (0.0f32, 0.0f32, 0.0f32);
    for item in items {
        // ずらさずに測るので、圏点の無い字は字の枠から出ない。
        if matches!(item, Item::Glyph(g) if g.emphasis().is_none()) {
            continue;
        }
        item_extent(item, false, false, mark_gap, &mut |low, high, size| {
            if high > size || low < 0.0 {
                base = base.max(size);
                over = over.max(high - size);
                under = under.max(-low);
            }
        });
    }
    match base > 0.0 {
        true => base + over + under,
        false => 0.0,
    }
}

/// 行の厚みを決める、ブロックの側の指定。
#[derive(Debug, Clone, Copy)]
struct Strut {
    /// 本の行の送り。
    pitch: f32,
    /// 厚みを行の送りの倍数に切り上げる。見出しの後の本文の行がそろうようにする。
    snaps: bool,
    /// ブロックに指定があるときの行の高さ。あれば、行の送りと切り上げは使わない。
    block: Option<BlockHeight>,
    /// 行内の要素の指定に掛ける比。0 なら読まない。
    scale: f32,
    /// 指定の無いブロックの行の下限（[`note_floor`]）。
    notes: f32,
    vertical: bool,
}

impl Strut {
    /// 要素の `line-height` を読まない所（表、箱、流れから外した箱）。
    fn new(pitch: f32, vertical: bool) -> Self {
        Self {
            pitch,
            snaps: false,
            block: None,
            scale: 0.0,
            notes: 0.0,
            vertical,
        }
    }

    /// 段落の流れの外で行を組む所。紙の版面の指定だけを読む。
    fn boxed(pitch: f32, height: Option<BlockHeight>, vertical: bool) -> Self {
        let block = height.filter(|h| h.paper);
        Self {
            block,
            scale: if block.is_some() { 1.0 } else { 0.0 },
            ..Self::new(pitch, vertical)
        }
    }

    /// どの行も `pitch` の行の送りか。行の数だけで入る量を数えられる。`images` は文中の画像がある
    /// こと（画像の行は送りより高くなりうる）。
    fn even(&self, pitch: f32, images: bool) -> bool {
        self.scale == 0.0 && self.notes <= pitch && !images
    }

    /// 本文の流れのブロック。指定の無い見出しは行の送りの倍数に切り上げる。
    fn flow(
        pitch: f32,
        heading: bool,
        block: Option<BlockHeight>,
        inline: bool,
        scale: f32,
        notes: f32,
        vertical: bool,
    ) -> Self {
        Self {
            pitch,
            snaps: heading && block.is_none(),
            block,
            scale: if block.is_some_and(|b| b.paper) {
                1.0
            } else if block.is_some() || inline {
                scale
            } else {
                0.0
            },
            notes,
            vertical,
        }
    }
}

/// 項目の字・ルビの読み・圏点が占める範囲（下の端, 上の端, 親の字の大きさ）を渡す。横組みは
/// 字の下の端、縦組みは行の中央が 0 で、行の頭の側（上、縦組みは右）が正。`shifted` なら
/// `vertical-align` の上げ下げも数える。
fn item_extent(
    item: &Item,
    vertical: bool,
    shifted: bool,
    mark_gap: f32,
    reach: &mut dyn FnMut(f32, f32, f32),
) {
    let span = |size: f32, shift: f32| {
        let low = if vertical { -size / 2.0 } else { 0.0 } + shift * size;
        (low, low + size)
    };
    let letter = |g: &Glyph, shift: bool, reach: &mut dyn FnMut(f32, f32, f32)| {
        let size = g.font_size;
        let moved = if shift && shifted {
            g.baseline_shift()
        } else {
            0.0
        };
        let (low, high) = span(size, moved);
        reach(low, high, size);
        if let Some(mark) = g.emphasis() {
            match g.emphasis_under() {
                true => reach(low - mark_gap - mark.font_size, low - mark_gap, size),
                false => reach(high + mark_gap, high + mark_gap + mark.font_size, size),
            }
        }
    };
    match item {
        Item::Glyph(g) => letter(g, true, reach),
        Item::Tcy { glyphs, .. } | Item::Sideways(glyphs, _) => {
            glyphs.iter().for_each(|g| letter(g, true, reach))
        }
        Item::VerticalRun(glyphs) => glyphs.iter().for_each(|g| letter(g, false, reach)),
        Item::Ruby { base, rt, left, .. } => {
            base.iter().for_each(|g| letter(g, true, reach));
            // 読みと、読みの外に出る圏点は、置き方と同じ値から測る。
            let size = base.first().map_or(0.0, |g| g.font_size);
            let lift = if shifted { ruby_lift(base, *left) } else { 0.0 };
            let side = ReadingSide::new(rt, *left, size, lift);
            let [over, under] = side.reach(base, shifted, mark_gap);
            if over > 0.0 || under > 0.0 {
                let (low, high) = span(size, 0.0);
                reach(low - under, high + over, size);
            }
        }
        Item::Hyphen {
            glyph,
            active: true,
        } => letter(glyph, false, reach),
        Item::Warichu { size, .. } => {
            let (low, high) = span(*size, 0.0);
            reach(low, high, *size);
        }
        _ => {}
    }
}

/// 項目の字の大きさと指定の行の高さ（指定が無ければ 0）を渡す。式と画像は、大きさを
/// 下限として返す。
fn item_heights(item: &Item, each: &mut dyn FnMut(f32, f32)) -> f32 {
    let mut glyph = |g: &Glyph| {
        let own = g.deco.as_deref().map_or(0.0, |d| d.line_height);
        each(g.font_size, own);
    };
    match item {
        Item::Glyph(g) => glyph(g),
        Item::Ruby { base, .. } => base.iter().for_each(&mut glyph),
        Item::Tcy { glyphs, .. } | Item::Sideways(glyphs, _) | Item::VerticalRun(glyphs) => {
            glyphs.iter().for_each(&mut glyph)
        }
        Item::Warichu { size, .. } => each(*size, 0.0),
        Item::Math { cross, .. } | Item::InlineImage { cross, .. } => return *cross,
        _ => {}
    }
    0.0
}

/// 項目のどの字も、行内の `line-height` を持たないか。
fn no_line_height(item: &Item) -> bool {
    let mut none = true;
    item_heights(item, &mut |_, own| none &= own == 0.0);
    none
}

/// 1 行の高さの量。
#[derive(Debug, Clone, Copy)]
struct LineMetrics {
    /// 次の行までの送り。
    advance: f32,
    /// 指定のあるブロックの横組みの行で、字の下の端より下に残す長さ。無ければ NaN で、
    /// [`under_text`] を使う（`Option` にすると行が 4 バイト大きくなる）。
    under: f32,
    /// 字と注記が占める範囲（[`item_extent`] の座標）。指定の無いブロックは空。
    low: f32,
    high: f32,
    /// 範囲の中の、いちばん大きい字。
    font: f32,
    vertical: bool,
    /// 紙の版面の行。行の中の字は、置く側の送りでなく、この行の送りから位置を決める。
    paper: bool,
    /// 縦組みの、送りを整数倍にした画像だけの列。画像は列の右の端（頭の側）にそろえる。
    flush: bool,
}

impl LineMetrics {
    fn under_or(&self, advance: f32) -> f32 {
        if self.under.is_nan() {
            under_text(advance)
        } else {
            self.under
        }
    }

    /// 量り直した値 `again` と合うか。`fit` は持った `under` を下げることがある。
    fn agrees_with(&self, again: &Self) -> bool {
        self.advance == again.advance
            && self.low == again.low
            && self.high == again.high
            && self.font == again.font
            && self.vertical == again.vertical
            && self.paper == again.paper
            && (self.under.is_nan() == again.under.is_nan())
            && (self.under.is_nan() || self.under <= again.under)
    }

    /// 字の枠と注記が行の箱の外に出る量（頭の側と終わりの側）。頭の側は横組みの上と
    /// 縦組みの右。指定の無いブロックは、どちらも 0。
    fn overflow(&self) -> (f32, f32) {
        if self.low > self.high {
            return (0.0, 0.0);
        }
        // 行の終わりの側の端から、`item_extent` の 0 までの長さ。
        let origin = if self.vertical {
            self.advance / 2.0
        } else {
            self.under_or(self.advance)
        };
        (
            (origin + self.high - self.advance).max(0.0),
            (-origin - self.low).max(0.0),
        )
    }

    /// ページや段（`cross` 高）より高い行は、その高さに抑える。
    /// 引いた後の厚みにはみ出しを足し直すと、使う長さは引く量によらず、字と注記の範囲と字の下の余りになる。
    fn fit(&mut self, line: &mut Line, cross: f32) {
        if self.advance <= cross {
            return;
        }
        self.advance = cross;
        if !self.under.is_nan() {
            self.under = self.under.min((cross - self.font).max(0.0));
        }
        if let Some(metrics) = &mut line.metrics {
            metrics.under = self.under;
        }
        let (head, tail) = self.overflow();
        self.advance = (cross - head - tail).max(0.0);
    }
}

/// 文中の画像のある行があるか。行の数だけ調べるので、欄ごとに 1 度だけ呼ぶ。
fn has_image_line(lines: &[Line]) -> bool {
    lines.iter().any(|line| {
        #[cfg(test)]
        CELL_IMAGE_LOOKS.with(|looks| looks.set(looks.get() + 1));
        line.images()
    })
}

/// 行の高さに数える画像。指定のあるブロックは全部、指定の無いブロックは行の送りの箱に収まらないもの。
fn counts_in_height(item: &Item, strut: Strut) -> bool {
    match item {
        Item::InlineImage {
            height,
            cross,
            lift: Some(rise),
            valign,
            font,
            ..
        } => {
            strut.block.is_some() || !fits_pitch_box(*height, *cross, *rise, *valign, *font, strut)
        }
        _ => false,
    }
}

/// 指定の無いブロックの画像が、行の送りの箱（基準線の上が送りの 0.88、下が 0.12）に収まるか。
/// 収まる画像は行の高さを変えない。縦組みは字も画像も行の中央にそろえるので、幅だけを見る。
fn fits_pitch_box(
    height: f32,
    cross: f32,
    rise: f32,
    valign: BoxAlign,
    font: f32,
    strut: Strut,
) -> bool {
    let pitch = strut.pitch;
    if strut.vertical {
        return cross <= pitch;
    }
    let under = under_text(pitch);
    let head = pitch - under;
    match valign {
        BoxAlign::Top | BoxAlign::Bottom => height <= pitch,
        BoxAlign::Middle => {
            height / 2.0 + font * 0.25 <= head && height / 2.0 - font * 0.25 <= under
        }
        BoxAlign::Baseline => height + rise <= head && -rise <= under,
    }
}

/// 文中の画像（一覧の印でないもの）。
fn is_aligned_image(item: &Item) -> bool {
    matches!(item, Item::InlineImage { lift: Some(_), .. })
}

/// 縦組みの文中の画像が行に要る幅。行の中央に置いて `rise` だけ右（上げ）か左（下げ）へ
/// 寄せるので、両側にその分を取る。`top` と `bottom` の画像は行の端に置き、寄せない。
fn column_image_width(cross: f32, rise: f32, valign: BoxAlign) -> f32 {
    match valign {
        BoxAlign::Top | BoxAlign::Bottom => cross,
        BoxAlign::Middle | BoxAlign::Baseline => cross + 2.0 * rise.abs(),
    }
}

/// 行が `pitch` の送りのままで、送りの外へはみ出さないか。
fn keeps_pitch(line: &Line, strut: Strut, pitch: f32) -> bool {
    let metrics = line_metrics(line, strut);
    metrics.advance <= pitch && metrics.overflow() == (0.0, 0.0)
}

/// 行の送りより大きい文中の画像がある行が、行の積む向きに取る長さ。行を決まった送りで
/// 積む箱（表の欄）が使う。無ければ `None`。
fn tall_image_step(line: &Line, pitch: f32, vertical: bool) -> Option<f32> {
    if !line.images() {
        return None;
    }
    let tallest = line
        .items
        .iter()
        .filter_map(|item| match item {
            Item::InlineImage {
                cross,
                lift: Some(rise),
                valign,
                ..
            } if *cross > pitch => Some(match vertical {
                true => column_image_width(*cross, *rise, *valign),
                false => *cross,
            }),
            _ => None,
        })
        .fold(0.0, f32::max);
    (tallest > pitch).then(|| line_advance(line, Strut::new(pitch, vertical)))
}

/// ページに置いた行の、文中の画像の本文の位置を控える。字の無いページの範囲を決める。
fn note_image_places(line: &Line, page: usize, marks: &mut Vec<(usize, usize)>) {
    if !line.images() {
        return;
    }
    // 使うのは字の無いページのいちばん小さい位置だけなので、同じページは 1 つにまとめる。
    for item in &line.items {
        if let Item::InlineImage { at, .. } = item {
            if *at != u32::MAX {
                match marks.last_mut() {
                    Some(last) if last.0 == page => last.1 = last.1.min(*at as usize),
                    _ => marks.push((page, *at as usize)),
                }
            }
        }
    }
}

/// 文中の画像を行の高さに入れる。字の分の高さは `metrics` に入っている。
///
/// 基準線は字の下の端。指定の無いブロックで、行の送りに収まるずらしの無い画像は、数えない
/// （行の送りの中に置く）。
fn add_images(metrics: &mut LineMetrics, line: &Line, strut: Strut) {
    let specified = strut.block.is_some();
    // 基準線の上と下の長さ、`top` と `bottom` の画像の高さ。
    let (mut above, mut below, mut top, mut bottom, mut cross_max) =
        (0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32);
    let mut counted = false;
    for item in &line.items {
        if let Item::InlineImage {
            height,
            cross,
            lift: Some(rise),
            valign,
            font,
            ..
        } = item
        {
            if !specified && fits_pitch_box(*height, *cross, *rise, *valign, *font, strut) {
                continue;
            }
            counted = true;
            // 指定の無いブロックの行の送りに収まる画像は、字と同じく寄せた分で行を広げない。
            cross_max = cross_max.max(match specified || *cross > strut.pitch {
                true => column_image_width(*cross, *rise, *valign),
                false => *cross,
            });
            match valign {
                BoxAlign::Top => top = top.max(*height),
                BoxAlign::Bottom => bottom = bottom.max(*height),
                BoxAlign::Middle => {
                    above = above.max(height / 2.0 + font * 0.25);
                    below = below.max(height / 2.0 - font * 0.25);
                }
                BoxAlign::Baseline => {
                    above = above.max(height + rise);
                    below = below.max(-rise);
                }
            }
        }
    }
    if !counted {
        return;
    }
    let only_images = !line
        .items
        .iter()
        .any(|item| !is_aligned_image(item) && shows_something(item));
    let snap = |advance: f32| match strut.snaps {
        true => (advance / strut.pitch).ceil() * strut.pitch,
        false => advance,
    };
    if strut.vertical {
        // 縦組みは字も画像も行の中央にそろえる。
        let need = metrics.advance.max(cross_max);
        metrics.advance = snap(need);
        // 指定の無いブロックの画像だけの列は、画像の段と同じく行の送りの整数倍にし、
        // 画像を列の右の端（頭の側）に置く。
        if only_images && strut.block.is_none() && cross_max > strut.pitch {
            metrics.advance = (need / strut.pitch).ceil() * strut.pitch;
            metrics.flush = true;
        }
        return;
    }
    if only_images {
        let need = (above + below).max(top).max(bottom);
        match strut.block {
            Some(block) => {
                metrics.advance = block.line.max(need);
                metrics.under = below;
            }
            None => {
                metrics.advance = (need / strut.pitch).ceil() * strut.pitch;
                // 画像は行の頭の端に置く。
                metrics.under = metrics.advance - (need - below);
            }
        }
        return;
    }
    let under = metrics.under_or(metrics.advance);
    let head = metrics.advance - under;
    let mut new_under = under.max(below);
    let mut advance = new_under + head.max(above);
    if top > advance {
        new_under += top - advance;
        advance = top;
    }
    advance = advance.max(bottom);
    metrics.advance = snap(advance);
    metrics.under = new_under;
}

/// 1 行の高さの量を、行の項目を 1 回なめて求める。先読みも実際の行もこれで決める。
///
/// 指定の無いブロックは行の送りで、行の送りより大きい字の行と、行内で高い指定を持つ行は広げる。
/// 指定のあるブロックは、支柱と行内の項目の高さから決める。
fn line_metrics(line: &Line, strut: Strut) -> LineMetrics {
    // 行を組んだときに量った物があれば、それを使う。
    if let Some(metrics) = line.metrics {
        debug_assert!(
            strut.block.is_none() || metrics.agrees_with(&measure_line(line, strut)),
            "量った値を持つ行を、違う支柱で読んだ"
        );
        return metrics;
    }
    measure_line(line, strut)
}

/// [`line_metrics`] の、持った値を見ずに量る形。
fn measure_line(line: &Line, strut: Strut) -> LineMetrics {
    let mut metrics = text_metrics(line, strut);
    if line.images() {
        add_images(&mut metrics, line, strut);
    }
    metrics
}

/// [`line_metrics`] の、文中の画像を除いた分。
fn text_metrics(line: &Line, strut: Strut) -> LineMetrics {
    let mut metrics = LineMetrics {
        advance: 0.0,
        under: f32::NAN,
        low: f32::INFINITY,
        high: f32::NEG_INFINITY,
        font: 0.0,
        vertical: strut.vertical,
        paper: strut.block.is_some_and(|b| b.paper),
        flush: false,
    };
    let Some(block) = strut.block else {
        let mut own_height = 0.0f32;
        for item in line
            .items
            .iter()
            .filter(|i| !(line.images() && is_aligned_image(i)))
        {
            metrics.font = metrics.font.max(item_font(item));
            if strut.scale > 0.0 {
                item_heights(item, &mut |_, own| {
                    own_height = own_height.max(own * strut.scale)
                });
            }
        }
        let advance = strut
            .pitch
            .max(metrics.font * 1.35)
            .max(strut.notes)
            .max(own_height);
        metrics.advance = if strut.snaps {
            (advance / strut.pitch).ceil() * strut.pitch
        } else {
            advance
        };
        return metrics;
    };
    let halves = |font: f32, height: f32| {
        let lead = (height - font) / 2.0;
        (font * 0.88 + lead, font * 0.12 + lead)
    };
    let (mut above, strut_below) = halves(block.font, block.line);
    let (mut below, mut tallest, mut floor) = (strut_below, block.line, 0.0f32);
    let mut letter = |font: f32, own: f32| {
        // 自分の指定が無い字は、ブロックの指定。数の指定は、その字の大きさに掛ける。
        let height = if own > 0.0 {
            own * strut.scale
        } else if block.ratio > 0.0 {
            block.ratio * font * strut.scale
        } else {
            block.line
        };
        metrics.font = metrics.font.max(font);
        tallest = tallest.max(height);
        let (a, b) = halves(font, height);
        above = above.max(a);
        below = below.max(b);
    };
    // ずらしも圏点も無い字は、大きさと指定が同じなら高さも範囲も同じなので、続く分は数えない。
    let mut counted = (f32::NAN, f32::NAN);
    for item in line
        .items
        .iter()
        .filter(|i| !(line.images() && is_aligned_image(i)))
    {
        if let Item::Glyph(g) = item {
            if g.baseline_shift() == 0.0 && g.emphasis().is_none() {
                let own = g.deco.as_deref().map_or(0.0, |d| d.line_height);
                if counted != (g.font_size, own) {
                    counted = (g.font_size, own);
                    letter(g.font_size, own);
                    // 紙の版面の字は、行の箱の外に出ても行を動かさない。
                    if !block.paper {
                        let low = if strut.vertical {
                            -g.font_size / 2.0
                        } else {
                            0.0
                        };
                        metrics.low = metrics.low.min(low);
                        metrics.high = metrics.high.max(low + g.font_size);
                    }
                }
                continue;
            }
        }
        floor = floor.max(item_heights(item, &mut letter));
        if !block.paper {
            item_extent(
                item,
                strut.vertical,
                true,
                mark_gap(strut.vertical),
                &mut |low, high, _| {
                    metrics.low = metrics.low.min(low);
                    metrics.high = metrics.high.max(high);
                },
            );
        }
    }
    if strut.vertical {
        // 縦組みは字を行の中央にそろえるので、高い方を取る。
        metrics.advance = tallest.max(floor);
    } else {
        metrics.advance = (above + below).max(floor);
        let half_leading = (block.line - block.font) / 2.0;
        let base = if block.paper {
            half_leading
        } else {
            (block.line * 0.12).min(half_leading)
        };
        metrics.under = base + below - strut_below;
    }
    metrics
}

/// 1 行の厚み（次の行までの送り）。
fn line_advance(line: &Line, strut: Strut) -> f32 {
    line_metrics(line, strut).advance
}

/// 行の厚みと、頭の側と終わりの側のはみ出し。
fn line_overflow(line: &Line, strut: Strut) -> (f32, f32) {
    line_metrics(line, strut).overflow()
}

/// 段の高さ `limit` まで、行を先頭から `n` 段に詰め、各段の終わりを返す。行は（段の頭に
/// 来たとき下げる量、行の厚み、下にはみ出す量）。どの段にも 1 行は置く。
fn fill_columns(lines: &[(f32, f32, f32)], limit: f32, n: usize) -> Vec<usize> {
    let mut ends = Vec::with_capacity(n);
    let mut at = 0;
    while ends.len() < n && at < lines.len() {
        let mut height = lines[at].0 + lines[at].1;
        at += 1;
        while let Some(&(_, advance, tail)) = lines.get(at) {
            if height + advance + tail > limit + 0.5 {
                break;
            }
            height += advance;
            at += 1;
        }
        ends.push(at);
    }
    ends
}

/// 残りの行のうち、高さ `avail` の段の組に置く分を、各段の終わりで返す。全部が入る組では、
/// 段の高さがそろうように配る。
fn balance_columns(lines: &[(f32, f32, f32)], avail: f32, n: usize) -> Vec<usize> {
    let full = fill_columns(lines, avail, n);
    if full.last() != Some(&lines.len()) {
        return full;
    }
    let (mut low, mut high) = (0.0f32, avail.max(0.0));
    for _ in 0..24 {
        let middle = (low + high) / 2.0;
        if fill_columns(lines, middle, n).last() == Some(&lines.len()) {
            high = middle;
        } else {
            low = middle;
        }
    }
    fill_columns(lines, high, n)
}

/// Ruby reading step along the base span. A reading no longer than
/// the base spreads evenly over it (mono / group ruby). A longer one
/// keeps its natural step: the item grows by `ruby_padding` instead of
/// compressing the reading or laying it over the neighbours.
fn ruby_step(span: f32, rt_total: f32, count: usize) -> f32 {
    let n = count.max(1) as f32;
    if rt_total <= span {
        span / n
    } else {
        rt_total / n
    }
}

/// 読みの字 `g` が、親の字 `base` と違うリンクを持つ。同じリンクは親の字の欄で押せる。
fn own_link(g: &Glyph, base: &[Glyph]) -> bool {
    g.link()
        .is_some_and(|href| base.first().and_then(Glyph::link) != Some(href))
}

/// ルビの読みの、場所を取る字形（前進幅のある字形）の数。記号は親の字に重ねるので数えない。
fn ruby_count(rt: &[Glyph]) -> usize {
    rt.iter().filter(|g| g.advance > 0.0).count()
}

/// 読みの字形ごとの、行の方向の位置。前進幅のある字形は `start` から `step` ごとの場所の中央に置き、
/// 記号は直前の親の字の後ろ（ずれを測った位置）に置く。
fn ruby_positions<'a>(rt: &'a [Glyph], start: f32, step: f32) -> impl Iterator<Item = f32> + 'a {
    let mut slot = start;
    let mut after = start;
    rt.iter().map(move |g| {
        if g.advance > 0.0 {
            let at = slot + (step - g.advance) / 2.0;
            slot += step;
            after = at + g.advance;
            at
        } else {
            after
        }
    })
}

/// Space added before and after a ruby base whose reading is longer
/// than the base. The excess splits evenly on both sides; the part of
/// each half that fits in `hang` (the neighbouring kana or
/// punctuation) is not added, because the reading hangs over it.
fn ruby_padding(span: f32, rt_total: f32, hang: [f32; 2]) -> (f32, f32) {
    let half = ((rt_total - span) / 2.0).max(0.0);
    (half - hang[0].min(half), half - hang[1].min(half))
}

/// A character a ruby reading may hang over: kana and the
/// punctuation of the Japanese text around it. Kanji, and the readings
/// of other ruby, are never covered.
fn ruby_hang_char(c: char) -> bool {
    matches!(c,
        '\u{3041}'..='\u{309F}' | '\u{30A0}'..='\u{30FF}' | '\u{FF66}'..='\u{FF9F}'
        | '\u{3001}'..='\u{3003}' | '\u{3008}'..='\u{3011}' | '\u{3014}'..='\u{301F}'
        | '\u{FF01}'..='\u{FF0F}' | '\u{FF1A}'..='\u{FF1F}')
}

/// Decide, for every ruby whose reading is longer than its base, how
/// far it may hang over the item before and after. Only an adjacent
/// kana or punctuation glyph takes the hang, at most half the base size
/// and half that glyph (so two readings never meet over one glyph).
fn settle_ruby_hang(items: &mut [Item]) {
    for i in 0..items.len() {
        let Item::Ruby {
            base,
            rt,
            overhang: true,
            ..
        } = &items[i]
        else {
            continue;
        };
        let span: f32 = base.iter().map(|g| g.advance).sum();
        let rt_total: f32 = rt.iter().map(|g| g.advance).sum();
        if rt_total <= span {
            continue;
        }
        let limit = base.first().map_or(0.0, |g| g.font_size) / 2.0;
        let room = |item: Option<&Item>| match item {
            // 上付き・下付きの字は読みの側へ寄るので、掛けない。
            Some(Item::Glyph(g))
                if !g.annotation && g.baseline_shift() == 0.0 && ruby_hang_char(g.ch) =>
            {
                limit.min(g.advance / 2.0)
            }
            _ => 0.0,
        };
        let hang = [
            room(items[..i].iter().rev().find(|item| !item.is_unseen())),
            room(items[i + 1..].iter().find(|item| !item.is_unseen())),
        ];
        if let Item::Ruby { hang: slot, .. } = &mut items[i] {
            *slot = hang;
        }
    }
}

/// 親の字の上げ下げのうち、読みの側へいちばん寄った字の分（`vertical-align`。上げる向きが正）。
fn ruby_lift(base: &[Glyph], left: bool) -> f32 {
    let shifts = base.iter().map(|g| g.baseline_shift() * g.font_size);
    let lift = if left {
        shifts.reduce(f32::min)
    } else {
        shifts.reduce(f32::max)
    };
    lift.unwrap_or(0.0)
}

/// 読みの字の大きさ。字ごとに違えば、いちばん大きい字の大きさ。
fn reading_size(rt: &[Glyph]) -> f32 {
    rt.iter().map(|g| g.font_size).fold(0.0, f32::max)
}

/// 読みのある側。圏点は読みの外に置く。
struct ReadingSide {
    left: bool,
    /// 読みの字の大きさ（[`reading_size`]）。
    size: f32,
    /// 親の字の端から読みの外の端まで。読みが無ければ 0。
    depth: f32,
    lift: f32,
}

impl ReadingSide {
    fn new(rt: &[Glyph], left: bool, base_size: f32, lift: f32) -> Self {
        let size = reading_size(rt);
        let depth = if rt.is_empty() {
            0.0
        } else {
            size + decoration_gap(base_size)
        };
        ReadingSide {
            left,
            size,
            depth,
            lift,
        }
    }

    /// このルビの読みと圏点が、親の字の箱の端から出る量。順に、上（縦組みは右）と下（左）。
    /// 行の高さの見積もりが使う量で、置き方と同じ値から出す。
    /// `shifted` が偽なら、親の字の上げ下げを数えない。`mark_gap` は圏点の前に空ける幅。
    fn reach(&self, base: &[Glyph], shifted: bool, mark_gap: f32) -> [f32; 2] {
        // `under` の側を向きにした、親の字の上げ下げ。
        let toward = |shift: f32, under: bool| if under { -shift } else { shift };
        let mut reach = [0.0f32; 2];
        if self.depth > 0.0 {
            reach[usize::from(self.left)] = toward(self.lift, self.left) + self.depth;
        }
        for g in base {
            let under = g.emphasis_under();
            let shift = if shifted {
                g.baseline_shift() * g.font_size
            } else {
                0.0
            };
            let mark = g.emphasis().map_or(0.0, |mark| {
                // 上げ下げを数えないときは、読みの深さだけを越える。
                let clear = match self.clear(g) {
                    clear if shifted || clear == 0.0 => clear,
                    _ => self.depth,
                };
                clear + mark.font_size + mark_gap
            });
            let side = &mut reach[usize::from(under)];
            *side = side.max(toward(shift, under) + mark);
        }
        reach
    }

    /// 親の字 `g` の圏点が、読みを越えるために空ける幅。
    fn clear(&self, g: &Glyph) -> f32 {
        if g.emphasis_under() != self.left || self.depth == 0.0 {
            return 0.0;
        }
        let beyond = self.lift - g.baseline_shift() * g.font_size;
        self.depth + if self.left { -beyond } else { beyond }
    }
}

/// Place a 圏点 mark right of the base glyph (vertical) — the same
/// side as ruby, per Japanese typesetting convention.
/// `clear` は、字と圏点の間に空ける幅（同じ側の読み）。
fn emit_emphasis_vertical(page: &mut Page, g: &Glyph, x_center: f32, y: f32, clear: f32) {
    if let Some(mark) = g.emphasis() {
        let mx = if g.emphasis_under() {
            x_center - g.font_size / 2.0 - mark.font_size - 2.0 - clear
        } else {
            x_center + g.font_size / 2.0 + 2.0 + clear
        };
        let my = y + (g.advance - mark.advance) / 2.0;
        page.items.push(mark_placement(
            g,
            mark,
            mx,
            my,
            mark.font_size,
            mark.advance,
        ));
    }
}

/// Place a 圏点 mark above the base glyph (horizontal).
// 呼び元の組み込みから外れると、圏点の無い行も呼び出しの命令が増える。
#[inline(always)]
fn emit_emphasis_horizontal(page: &mut Page, g: &Glyph, x: f32, gy: f32, clear: f32) {
    if let Some(mark) = g.emphasis() {
        let mx = x + (g.advance - mark.advance) / 2.0;
        let my = if g.emphasis_under() {
            gy + g.font_size + 1.0 + clear
        } else {
            gy - mark.font_size - 1.0 - clear
        };
        page.items.push(mark_placement(
            g,
            mark,
            mx,
            my,
            mark.advance,
            mark.font_size,
        ));
    }
}

/// Accumulates link hit rectangles (and underlines) for one line,
/// merging consecutive glyphs of the same link into one rectangle.
struct LinkRun {
    href: Arc<str>,
    color: [u8; 4],
    /// 本がリンクの下線を外した。
    plain: bool,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    /// The largest font size in the run; the underline's gap follows it.
    font_size: f32,
    /// `text-underline-offset`（`auto` は `None`）と `text-underline-position`。リンクの最初の字の値。
    offset: Option<f32>,
    position: u8,
    /// このリンクの字が入る項目の始まり。
    first_item: usize,
    /// 字ごとの欄・字の大きさ・行列。`transform` のある字があるときは、下線を字ごとに引く。
    pieces: Vec<(Rect, f32, Option<Transform>)>,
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
        let piece = (
            Rect::new(x, y, w, h),
            g.font_size,
            g.effects.as_ref().and_then(|e| e.transform),
        );
        match &mut self.current {
            Some(run) if &run.href == href => {
                if run.pieces.is_empty() && piece.2.is_some() {
                    // ここまでの字は変形していないので、1 つの欄にまとめて持つ。
                    let so_far = Rect::new(run.x0, run.y0, run.x1 - run.x0, run.y1 - run.y0);
                    run.pieces.push((so_far, run.font_size, None));
                }
                if !run.pieces.is_empty() {
                    run.pieces.push(piece);
                }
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
                    color: g.text_color(),
                    plain: !g.link_draws_underline(),
                    x0: x,
                    y0: y,
                    x1: x + w,
                    y1: y + h,
                    font_size: g.font_size,
                    offset: g.underline_offset(),
                    position: g.underline_position(),
                    first_item: page.items.len(),
                    pieces: piece.2.map(|_| piece).into_iter().collect(),
                });
            }
        }
    }

    /// 字ごとに呼ぶので、リンクの無いときは中身を呼ばずに戻る。
    #[inline]
    fn flush(&mut self, page: &mut Page) {
        if self.current.is_some() {
            self.flush_run(page);
        }
    }

    fn flush_run(&mut self, page: &mut Page) {
        let Some(LinkRun {
            href,
            color,
            plain,
            x0,
            y0,
            x1,
            y1,
            font_size,
            offset,
            position,
            first_item,
            pieces,
        }) = self.current.take()
        else {
            return;
        };
        // この矩形の字は、ここまでに続けて置かれている。
        let glyphs = item_number(first_item)..item_number(page.items.len());
        // Underline: right side of the column (vertical) / below the
        // baseline (horizontal).
        let vertical = self.vertical;
        let underline = |from: f32, len: f32| {
            let rect = if vertical {
                let gap = offset.unwrap_or_else(|| decoration_gap(font_size));
                let x = if position & EdgeRules::UNDER_LEFT != 0 {
                    x0 - gap - 2.0
                } else {
                    x1 + gap
                };
                Rect::new(x, from, 2.0, len)
            } else {
                // 長さは、`under` なら箱の下の端、そうでなければ字のベースラインから測る。
                let y = match offset {
                    None => y1 + decoration_gap(font_size),
                    Some(offset) if position & EdgeRules::UNDER != 0 => y1 + offset,
                    Some(offset) => y0 + font_size * BASELINE_RATIO + offset,
                };
                Rect::new(from, y, len, 2.0)
            };
            RectPlacement::new(rect, color.into())
        };
        if plain {
        } else if pieces.is_empty() {
            let (from, to) = if vertical { (y0, y1) } else { (x0, x1) };
            let mut line = underline(from, to - from);
            line.mark = RectMark::Glyph([0.0; 3]);
            page.items.push(DisplayItem::Rect(line));
        } else {
            for (cell, size, transform) in pieces {
                let (from, len) = if vertical {
                    (cell.y, cell.height)
                } else {
                    (cell.x, cell.width)
                };
                let mut line = underline(from, len);
                follow_glyph(&mut line, (cell.x, cell.y), size, transform);
                page.items.push(DisplayItem::Rect(line));
            }
        }
        page.links.push(LinkArea {
            glyphs,
            z_index: 0,
            rect: Rect {
                x: x0,
                y: y0,
                width: x1 - x0,
                height: y1 - y0,
            },
            target: LinkTarget::External { href: href.clone() },
        });
    }
}

/// Background and text-decoration lines for one glyph cell.
/// Vertical: underline on the right of the column, overline on the
/// left (Japanese 傍線 convention); horizontal: below/above.
/// Link underlines are drawn by LinkTracker, so a linked glyph's
/// own underline is skipped to avoid doubling.
fn decorate(page: &mut Page, g: &Glyph, x: f32, y: f32, w: f32, h: f32, vertical: bool) {
    let from = page.items.len();
    push_decorations(page, g, x, y, w, h, vertical);
    let transform = g.effects.as_ref().and_then(|e| e.transform);
    for item in &mut page.items[from..] {
        if let DisplayItem::Rect(r) = item {
            follow_glyph(r, (x, y), g.font_size, transform);
        }
    }
}

/// `about` を原点にする行列 `m` を、同じ描き方になる `origin` を原点にする行列にする。描く側は
/// 項目の行列を、その項目の左上を原点にして使う。
fn rebase(m: Transform, about: (f32, f32), origin: (f32, f32)) -> Transform {
    let (dx, dy) = (about.0 - origin.0, about.1 - origin.1);
    Transform::translate(dx, dy)
        .then(m)
        .then(Transform::translate(-dx, -dy))
}

/// 字と一緒に描く四角に、字の欄の位置と字の大きさ、字と同じ行列を持たせる。
fn follow_glyph(
    r: &mut RectPlacement,
    cell: (f32, f32),
    font_size: f32,
    transform: Option<Transform>,
) {
    let origin = (r.rect.x, r.rect.y);
    r.mark = RectMark::Glyph([cell.0 - origin.0, cell.1 - origin.1, font_size]);
    if let Some(m) = transform {
        r.effects_mut().transform = Some(rebase(m, cell, origin));
    }
}

fn push_decorations(page: &mut Page, g: &Glyph, x: f32, y: f32, w: f32, h: f32, vertical: bool) {
    if let Some(color) = g.background() {
        page.items.push(DisplayItem::Rect(RectPlacement::new(
            Rect::new(x, y, w, h),
            color.into(),
        )));
    }
    let t = g
        .decoration_thickness()
        .unwrap_or_else(|| (g.font_size * 0.045).max(1.5));
    let color = g.decoration_color().unwrap_or_else(|| g.text_color());
    // One decoration line along the flow axis at cross offset
    // `cross` (distance from the cell's cross-start edge, may be
    // negative), honouring text-decoration-style. `outward` を立てた線は、
    // 二重線と波線を `cross` より手前（字から遠い側）へ寄せる。
    let line = |page: &mut Page, cross: f32, outward: bool| {
        let style = g.decoration_style().unwrap_or(DecorationStyle::Solid);
        let (flow_len, flow_start) = if vertical { (h, y) } else { (w, x) };
        let push = |page: &mut Page, flow: f32, len: f32, cross_off: f32, thick: f32| {
            let rect = if vertical {
                RectPlacement::new(Rect::new(x + cross_off, flow, thick, len), color.into())
            } else {
                RectPlacement::new(Rect::new(flow, y + cross_off, len, thick), color.into())
            };
            page.items.push(DisplayItem::Rect(rect));
        };
        match style {
            DecorationStyle::Double => {
                push(page, flow_start, flow_len, cross, t);
                let second = if outward { -t * 2.0 } else { t * 2.0 };
                push(page, flow_start, flow_len, cross + second, t);
            }
            DecorationStyle::Dashed | DecorationStyle::Dotted => {
                let dash = if style == DecorationStyle::Dashed {
                    t * 4.0
                } else {
                    t
                };
                let gap = if style == DecorationStyle::Dashed {
                    t * 2.0
                } else {
                    t * 1.5
                };
                // 1 字の幅が区切りに足りないと、隣の字とつながって実線になる。
                let dash = if dash > flow_len - 1.0 {
                    (flow_len * 2.0 / 3.0).max(1.0)
                } else {
                    dash
                };
                let mut flow = flow_start;
                while flow < flow_start + flow_len {
                    let len = dash.min(flow_start + flow_len - flow);
                    push(page, flow, len, cross, t);
                    flow += dash + gap;
                }
            }
            DecorationStyle::Wavy => {
                // Sine wave approximated by short segments
                // alternating across the line position.
                let step = (t * 2.0).max(2.0);
                let amp = t * 1.2;
                let cross = if outward { cross - amp } else { cross };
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
        if g.underline() && !g.link_draws_underline() {
            // 側線は字から離れる向きが正。`auto` は字の大きさに比例した隙間。
            let gap = g
                .underline_offset()
                .unwrap_or_else(|| decoration_gap(g.font_size));
            if g.underline_position() & EdgeRules::UNDER_LEFT != 0 {
                line(page, -gap - t, true);
            } else {
                line(page, w + gap, false);
            }
        }
        if g.overline() {
            // 下線が左にあるときは、上線は右に引く。
            if g.underline() && g.underline_position() & EdgeRules::UNDER_LEFT != 0 {
                line(page, w + decoration_gap(g.font_size), false);
            } else {
                line(page, -decoration_gap(g.font_size) - t, false);
            }
        }
        if g.line_through() {
            line(page, w / 2.0 - t / 2.0, false);
        }
    } else {
        if g.underline() && !g.link_draws_underline() {
            // 長さは、`under` なら箱の下の端、そうでなければ字のベースラインから測る。
            let cross = match g.underline_offset() {
                None => h + decoration_gap(g.font_size),
                Some(offset) if g.underline_position() & EdgeRules::UNDER != 0 => h + offset,
                Some(offset) => g.font_size * BASELINE_RATIO + offset,
            };
            line(page, cross, false);
        }
        if g.overline() {
            line(page, -decoration_gap(g.font_size) - t, false);
        }
        if g.line_through() {
            line(page, h / 2.0 - t / 2.0, false);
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
fn emit_column(page: &mut Page, line: &Line, x_center: f32, top: f32, advance: f32, max_len: f32) {
    let from = page.items.len();
    let ink = place_column(page, line, x_center, top, advance, max_len);
    let rect = Rect::new(x_center - advance / 2.0, top, advance, max_len);
    page.push_line(
        from,
        ink,
        rect,
        true,
        line.ends_paragraph,
        line.break_offset,
    );
}

/// 列の中身をページに置く。行は控えず、本文の字形の囲みと範囲を返す。
fn place_column(
    page: &mut Page,
    line: &Line,
    x_center: f32,
    top: f32,
    // 列の厚み。画像の `top`・`bottom` を寄せる。
    thickness: f32,
    max_len: f32,
) -> LineInk {
    let mut ink = LineInk::default();
    let (offset, gaps, space_gap) = align_offsets(line, max_len, line.align);
    let mut links = LinkTracker::new(true);
    // 列より太い文中の画像がある行は数える画像の行なので、量りを持つ（`flush` を落とさない）。
    debug_assert!(
        line.metrics.is_some()
            || !line.items.iter().any(|item| matches!(
                item,
                Item::InlineImage { lift: Some(_), cross, .. } if *cross > thickness + 0.5
            )),
        "数える画像のある行が量りを持たない"
    );
    let flush = line.metrics.is_some_and(|m| m.flush);
    let mut y = top + offset;
    for (idx, item) in line.items.iter().enumerate() {
        y += gaps.get(idx).copied().unwrap_or(0.0);
        match item {
            Item::Glyph(g) => {
                // `vertical-align` の上げ下げは、縦の列では右と左へのずれ。
                let cell_x = x_center - g.font_size / 2.0 + g.baseline_shift() * g.font_size;
                decorate(page, g, cell_x, y, g.font_size, g.advance, true);
                links.note(page, g, cell_x, y, g.font_size, g.advance);
                emit_emphasis_vertical(page, g, cell_x + g.font_size / 2.0, y, 0.0);
                ink.push(
                    page,
                    placement(
                        g,
                        cell_x,
                        y,
                        g.font_size,
                        g.advance,
                        g.rotated_in_vertical(),
                    ),
                );
                y += g.advance;
                if g.ch == ' ' && !g.annotation {
                    y += space_gap;
                }
            }
            Item::Ruby {
                base,
                rt,
                left,
                hang,
                ..
            } => {
                let span: f32 = base.iter().map(|g| g.advance).sum();
                let base_size = base.first().map(|g| g.font_size).unwrap_or(0.0);
                let rt_total: f32 = rt.iter().map(|g| g.advance).sum();
                let (pad_before, pad_after) = ruby_padding(span, rt_total, *hang);
                y += pad_before;
                // 読みは、上げ下げした親の字の外側に付ける。
                let lift = ruby_lift(base, *left);
                let outside = ReadingSide::new(rt, *left, base_size, lift);
                let rt_size = outside.size;
                let mut by = y;
                for g in base.iter().filter(|g| !g.marks.not_drawn()) {
                    let shift = g.baseline_shift() * g.font_size;
                    let cell_x = x_center - g.font_size / 2.0 + shift;
                    decorate(page, g, cell_x, by, g.font_size, g.advance, true);
                    links.note(page, g, cell_x, by, g.font_size, g.advance);
                    emit_emphasis_vertical(page, g, x_center + shift, by, outside.clear(g));
                    ink.push(
                        page,
                        placement(
                            g,
                            cell_x,
                            by,
                            g.font_size,
                            g.advance,
                            g.rotated_in_vertical(),
                        ),
                    );
                    by += g.advance;
                }
                let count = ruby_count(rt);
                let step = ruby_step(span, rt_total, count);
                let start_y = y + (span - step * count.max(1) as f32) / 2.0;
                let rt_x = lift
                    + if *left {
                        x_center - base_size / 2.0 - decoration_gap(base_size) - rt_size
                    } else {
                        x_center + base_size / 2.0 + decoration_gap(base_size)
                    };
                for (g, gy) in rt.iter().zip(ruby_positions(rt, start_y, step)) {
                    // 小さい字は、親の字の側に寄せる。
                    let rt_x = if *left {
                        rt_x + (rt_size - g.font_size)
                    } else {
                        rt_x
                    };
                    if own_link(g, base) {
                        links.note(page, g, rt_x, gy, g.font_size, g.advance);
                    }
                    ink.push(
                        page,
                        placement(g, rt_x, gy, g.font_size, g.advance, g.rotated_in_vertical()),
                    );
                }
                y += span + pad_after;
            }
            Item::Tcy { glyphs, cell } => {
                let total: f32 = glyphs.iter().map(|g| g.advance).sum();
                let size = glyphs.first().map(|g| g.font_size).unwrap_or(*cell);
                let shift = glyphs
                    .first()
                    .map_or(0.0, |g| g.baseline_shift() * g.font_size);
                let mut x = x_center - total / 2.0 + shift;
                let gy = y + (cell - size) / 2.0;
                for g in glyphs {
                    let left = x_center - cell / 2.0 + shift;
                    decorate(page, g, left, y, *cell, *cell, true);
                    links.note(page, g, left, y, *cell, *cell);
                    ink.push(page, placement(g, x, gy, g.advance, size, false));
                    // 縦中横の合字は、字が行の向きに並ばないので分けない。
                    if g.char_len >= 2 {
                        page.keep_unsplit(g.char_offset);
                    }
                    x += g.advance;
                }
                y += cell;
            }
            Item::Sideways(glyphs, _) => {
                for g in glyphs {
                    let cell_x = x_center - g.font_size / 2.0 + g.baseline_shift() * g.font_size;
                    decorate(page, g, cell_x, y, g.font_size, g.advance, true);
                    links.note(page, g, cell_x, y, g.font_size, g.advance);
                    emit_emphasis_vertical(page, g, cell_x + g.font_size / 2.0, y, 0.0);
                    ink.push(page, placement(g, cell_x, y, g.font_size, g.advance, true));
                    y += g.advance;
                }
            }
            Item::Warichu {
                content,
                split,
                size,
                outer,
            } => {
                let advance = item.advance();
                match outer.cell(content, *size) {
                    Some(cell) => {
                        let left = x_center - size / 2.0;
                        decorate(page, &cell, left, y, *size, advance, true);
                        links.note(page, &cell, left, y, *size, advance);
                    }
                    None => links.flush(page),
                }
                for (mut row, side) in warichu::rows(content, *split, *outer) {
                    // First row on the right, second on the left.
                    if side < 0.0 {
                        for item in &mut row.items {
                            item.for_each_glyph_mut(&mut Glyph::move_underline_to_overline);
                        }
                    }
                    ink.merge(place_column(
                        page,
                        &row,
                        x_center + side * size / 4.0,
                        y,
                        0.0,
                        max_len,
                    ));
                }
                y += item.advance();
            }
            Item::Math {
                glyphs,
                extra,
                width,
                ascent,
                height,
                advance,
                sideways,
                ..
            } => {
                // 上げる向きは、縦組みでは右。
                let x_center = x_center + extra.lift;
                if *sideways {
                    // Box rotated 90° clockwise: box (u, v) maps
                    // to page (x_center + height/2 - v, y + u).
                    for r in &extra.rects {
                        let v = ascent + r.y;
                        page.items.push(DisplayItem::Rect(RectPlacement {
                            rect: Rect {
                                x: x_center + height / 2.0 - (v + r.h),
                                y: y + r.x,
                                width: r.h,
                                height: r.w,
                            },
                            color: r.color.into(),
                            corner_radii: [0.0; 4],
                            effects: None,
                            z_index: 0,
                            mark: RectMark::Glyph([0.0; 3]),
                        }));
                    }
                    for (g, dx, dy) in glyphs {
                        let v = ascent + dy;
                        links.note(page, g, x_center - height / 2.0, y, *height, *advance);
                        let glyph = placement(
                            g,
                            x_center + height / 2.0 - (v + g.font_size),
                            y + dx,
                            g.font_size,
                            g.advance,
                            true,
                        );
                        ink.push(page, mark_described(glyph, extra.described));
                    }
                    y += advance;
                    continue;
                }
                // Upright box centred in the column.
                let left = x_center - width / 2.0;
                for r in &extra.rects {
                    page.items.push(DisplayItem::Rect(RectPlacement {
                        rect: Rect {
                            x: left + r.x,
                            y: y + ascent + r.y,
                            width: r.w,
                            height: r.h,
                        },
                        color: r.color.into(),
                        corner_radii: [0.0; 4],
                        effects: None,
                        z_index: 0,
                        mark: RectMark::Glyph([0.0; 3]),
                    }));
                }
                for (g, dx, dy) in glyphs {
                    links.note(page, g, left, y, *width, *advance);
                    let glyph =
                        placement(g, left + dx, y + ascent + dy, g.advance, g.font_size, false);
                    ink.push(page, mark_described(glyph, extra.described));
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
                    ink.push(
                        page,
                        placement(
                            g,
                            x_center - g.font_size / 2.0,
                            y,
                            g.font_size,
                            g.advance,
                            g.rotated_in_vertical(),
                        ),
                    );
                    y += g.advance;
                }
            }
            Item::InlineImage {
                image,
                width,
                height,
                advance,
                lift,
                valign,
                meta,
                hidden,
                ..
            } => {
                if !*hidden {
                    // `top` は行の右の端、`bottom` は左の端。
                    let left = match valign {
                        BoxAlign::Top => x_center + thickness / 2.0 - width,
                        BoxAlign::Bottom => x_center - thickness / 2.0,
                        // 上げ下げは字と同じで、右へ送る。
                        // 整数倍に広げた画像だけの列は、画像ごとに、寄せの分を含む幅を右の端にそろえる。
                        _ => {
                            let rise = lift.unwrap_or(0.0);
                            let spare = match flush {
                                true => thickness - column_image_width(*width, rise, *valign),
                                false => 0.0,
                            };
                            x_center - width / 2.0 + rise + spare / 2.0
                        }
                    };
                    page.items.push(DisplayItem::Image(ImagePlacement {
                        rect: Rect {
                            x: left,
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
                }
                y += advance;
            }
            Item::Rule {
                thickness,
                color,
                length,
            } => {
                let len = length.map_or(max_len, |l| l.min(max_len));
                page.items.push(DisplayItem::Rect(RectPlacement::new(
                    Rect::new(
                        x_center - thickness / 2.0,
                        top + (max_len - len) / 2.0,
                        *thickness,
                        len,
                    ),
                    (*color).into(),
                )));
            }
            Item::Indent(px) | Item::Space(px) => y += px,
            Item::Hyphen { glyph, active } => {
                if *active {
                    ink.push(
                        page,
                        placement(
                            glyph,
                            x_center - glyph.font_size / 2.0,
                            y,
                            glyph.font_size,
                            glyph.advance,
                            glyph.rotated_in_vertical(),
                        ),
                    );
                    y += glyph.advance;
                }
            }
            Item::AlignChange(..) | Item::EndInset(_) | Item::Break(_) | Item::CellEnd { .. } => {}
        }
    }
    links.flush(page);
    ink
}

/// 背の高い式のある行の置き方。
#[derive(Debug, Clone, Copy, Default)]
struct RowFit {
    /// 行の中の字と式を上げる量（負なら下げる）。
    up: f32,
    /// 行の下に足す厚み。
    extra: f32,
}

/// 式が下の字に掛からないように、行の字と式を合わせて上げる量と、上げ切れない分だけ行に足す
/// 厚みを決める。`below` は、行の下の端より下で使ってよい空き。行の中の字の上の端は行より
/// 上へ出さない。`advance` は行の厚みで、行の中の字の置き場はこれで決まる。
fn formula_fit(line: &Line, advance: f32, below: f32) -> RowFit {
    if !line.items.iter().any(|i| matches!(i, Item::Math { .. })) {
        return RowFit::default();
    }
    let bottom = line_bottom(line, advance);
    let top = line
        .items
        .iter()
        .map(item_top)
        .fold(text_size(line), f32::max);
    let mut room = (bottom - top).max(0.0);
    let mut need = 0.0f32;
    for item in &line.items {
        if let Item::Math {
            extra,
            baseline_size,
            ascent,
            height,
            ..
        } = item
        {
            let baseline = math_baseline(bottom, *baseline_size) - extra.lift;
            need = need.max(baseline + (height - ascent) - advance - below);
            room = room.min(baseline - ascent);
        }
    }
    let up = need.min(room);
    // 行の厚みは式の高さ以上なので、下げた式（`up` が負）も、足した厚みの中に収まる。
    RowFit {
        up,
        extra: (need - up).max(0.0),
    }
}

/// 行の本文の字の大きさ。式だけの行は、式の字の大きさ。
fn text_size(line: &Line) -> f32 {
    line.items
        .iter()
        .map(|item| match item {
            Item::Math { baseline_size, .. } => *baseline_size,
            Item::InlineImage { .. } => 0.0,
            _ => item_font(item),
        })
        .fold(0.0, f32::max)
}

/// 項目の字が、字の下の端から上へ届く高さ。ルビ・圏点・上付きを含む。
fn item_top(item: &Item) -> f32 {
    fn glyph_top(g: &Glyph) -> f32 {
        let mark = match g.emphasis() {
            Some(mark) if !g.emphasis_under() => mark.font_size + 1.0,
            _ => 0.0,
        };
        g.font_size * (1.0 + g.baseline_shift().max(0.0)) + mark
    }
    match item {
        Item::Glyph(g) => glyph_top(g),
        Item::Sideways(glyphs, _) => glyphs.iter().map(glyph_top).fold(0.0, f32::max),
        Item::Ruby { base, rt, left, .. } => {
            let base_size = base.first().map_or(0.0, |g| g.font_size);
            let side = ReadingSide::new(rt, *left, base_size, ruby_lift(base, *left));
            base_size + side.reach(base, true, 1.0)[0].max(0.0)
        }
        Item::Math { .. } | Item::InlineImage { .. } => 0.0,
        _ => item_font(item),
    }
}

/// 行の下の端より下で、式が使ってよい空き。次の行が `line` と同じ大きさの普通の字と式だけなら、
/// その上の端までの空きから、次の行そのものが上がる分を引く。次の行が無いときと、ルビや圏点を
/// 持つときは、空きを使わない。
fn room_below(line: &Line, next: Option<(&Line, f32)>) -> f32 {
    let Some((next, advance)) = next else {
        return 0.0;
    };
    let size = text_size(line);
    let glyph = |g: &Glyph| {
        (g.font_size - size).abs() < 0.01
            && g.baseline_shift() <= 0.0
            && (g.emphasis().is_none() || g.emphasis_under())
    };
    let plain = next.items.iter().all(|item| match item {
        Item::Glyph(g) => glyph(g),
        Item::Sideways(glyphs, _) | Item::Tcy { glyphs, .. } => glyphs.iter().all(glyph),
        // 式の上の端は、下で数える。
        Item::Math { .. } => true,
        Item::Ruby { .. } | Item::Warichu { .. } | Item::InlineImage { .. } => false,
        _ => true,
    });
    let bottom = line_bottom(next, advance);
    if !plain {
        // ルビや圏点が次の行の上へ出るときは、その分だけ負にする。
        return (bottom - next.items.iter().map(item_top).fold(0.0, f32::max)).min(0.0);
    }
    // 字の下の端から、次の行のいちばん高い所まで。
    let top = next
        .items
        .iter()
        .map(|item| match item {
            Item::Math {
                extra,
                baseline_size,
                ascent,
                ..
            } => baseline_size * math::LINE_DESCENT + ascent + extra.lift,
            _ => 0.0,
        })
        .fold(size, f32::max);
    // 次の行が上がる量は、その下の空きが広いほど小さいので、空きが無いときの量で足りる。
    bottom - top - formula_fit(next, advance, 0.0).up
}

/// 見出しの行は行送りの倍数に置くので、足す厚みも倍数にする。
fn on_grid(mut fit: RowFit, heading: bool, pitch: f32) -> RowFit {
    if heading && fit.extra > 0.0 {
        fit.extra = (fit.extra / pitch).ceil() * pitch;
    }
    fit
}

/// 続けて置く行の、行の厚みと式のための置き方。高さを測る側と字を置く側は、同じ `advance_of` を
/// 渡す。
fn fit_rows(lines: &[Line], advance_of: impl Fn(&Line) -> f32) -> Vec<(f32, RowFit)> {
    lines
        .iter()
        .enumerate()
        .map(|(i, line)| {
            let advance = advance_of(line);
            let next = lines.get(i + 1).map(|next| (next, advance_of(next)));
            (advance, formula_fit(line, advance, room_below(line, next)))
        })
        .collect()
}

/// Emit one horizontal row into the page with row-box top `line_top`. The row
/// is `advance` thick, plus `fit.extra` below for a tall formula.
fn emit_row(
    page: &mut Page,
    line: &Line,
    line_top: f32,
    left: f32,
    pitch: f32,
    fit: RowFit,
    max_len: f32,
) {
    let y_top = line_top - fit.up;
    let from = page.items.len();
    let ink = place_row(page, line, (y_top, line_top), left, pitch, max_len);
    // 行の箱の上の端は動かさない。動かすのは中の字と式だけ。
    let rect = Rect::new(left, line_top, max_len, pitch + fit.extra);
    page.push_line(
        from,
        ink,
        rect,
        false,
        line.ends_paragraph,
        line.break_offset,
    );
}

/// 行の中身をページに置く。行は控えず、本文の字形の囲みと範囲を返す。
fn place_row(
    page: &mut Page,
    line: &Line,
    // (中の字と式の上の端, 行の箱の上の端)
    (y_top, line_top): (f32, f32),
    left: f32,
    pitch: f32,
    max_len: f32,
) -> LineInk {
    let mut ink = LineInk::default();
    // 紙の版面の行は、行の送りが本の指定で決まる。
    let pitch = line
        .metrics
        .filter(|m| m.paper)
        .map_or(pitch, |m| m.advance);
    let under = line.under().unwrap_or_else(|| under_text(pitch));
    let (offset, gaps, space_gap) = align_offsets(line, max_len, line.align);
    let mut links = LinkTracker::new(false);
    let mut x = left + offset;
    for (idx, item) in line.items.iter().enumerate() {
        x += gaps.get(idx).copied().unwrap_or(0.0);
        match item {
            Item::Glyph(g) => {
                let gy = y_top + pitch - g.font_size - under - g.baseline_shift() * g.font_size;
                decorate(page, g, x, gy, g.advance, g.font_size, false);
                links.note(page, g, x, gy, g.advance, g.font_size);
                emit_emphasis_horizontal(page, g, x, gy, 0.0);
                ink.push(page, placement(g, x, gy, g.advance, g.font_size, false));
                x += g.advance;
                if g.ch == ' ' && !g.annotation {
                    x += space_gap;
                }
            }
            Item::Ruby {
                base,
                rt,
                left,
                hang,
                ..
            } => {
                let span: f32 = base.iter().map(|g| g.advance).sum();
                let base_size = base.first().map(|g| g.font_size).unwrap_or(0.0);
                let rt_total: f32 = rt.iter().map(|g| g.advance).sum();
                let (pad_before, pad_after) = ruby_padding(span, rt_total, *hang);
                x += pad_before;
                let gy = y_top + pitch - base_size - under;
                let lift = ruby_lift(base, *left);
                let outside = ReadingSide::new(rt, *left, base_size, lift);
                let rt_size = outside.size;
                let mut bx = x;
                for g in base.iter().filter(|g| !g.marks.not_drawn()) {
                    let own =
                        y_top + pitch - g.font_size - under - g.baseline_shift() * g.font_size;
                    decorate(page, g, bx, own, g.advance, g.font_size, false);
                    links.note(page, g, bx, own, g.advance, g.font_size);
                    emit_emphasis_horizontal(page, g, bx, own, outside.clear(g));
                    ink.push(page, placement(g, bx, own, g.advance, g.font_size, false));
                    bx += g.advance;
                }
                let count = ruby_count(rt);
                let step = ruby_step(span, rt_total, count);
                let start_x = x + (span - step * count.max(1) as f32) / 2.0;
                let ry = if *left {
                    gy + base_size + decoration_gap(base_size)
                } else {
                    gy - rt_size - decoration_gap(base_size)
                } - lift;
                for (g, gx) in rt.iter().zip(ruby_positions(rt, start_x, step)) {
                    // 小さい字は、親の字の側に寄せる。
                    let ry = if *left {
                        ry
                    } else {
                        ry + (rt_size - g.font_size)
                    };
                    if own_link(g, base) {
                        links.note(page, g, gx, ry, g.advance, g.font_size);
                    }
                    ink.push(page, placement(g, gx, ry, g.advance, g.font_size, false));
                }
                x += span + pad_after;
            }
            Item::Tcy { glyphs, .. } => {
                for g in glyphs {
                    let gy = y_top + pitch - g.font_size - under;
                    decorate(page, g, x, gy, g.advance, g.font_size, false);
                    links.note(page, g, x, gy, g.advance, g.font_size);
                    ink.push(page, placement(g, x, gy, g.advance, g.font_size, false));
                    x += g.advance;
                }
            }
            // 語にまとめた字も、1 字ずつの字と同じく `vertical-align` の
            // 上げ下げ（`baseline_shift`）を基線に反映する。
            Item::Sideways(glyphs, _) => {
                for g in glyphs {
                    let gy = y_top + pitch - g.font_size - under - g.baseline_shift() * g.font_size;
                    decorate(page, g, x, gy, g.advance, g.font_size, false);
                    links.note(page, g, x, gy, g.advance, g.font_size);
                    emit_emphasis_horizontal(page, g, x, gy, 0.0);
                    ink.push(page, placement(g, x, gy, g.advance, g.font_size, false));
                    x += g.advance;
                }
            }
            Item::Warichu {
                content,
                split,
                size,
                outer,
            } => {
                let top = y_top + pitch - size - under;
                match outer.cell(content, *size) {
                    Some(cell) => {
                        decorate(page, &cell, x, top, item.advance(), *size, false);
                        links.note(page, &cell, x, top, item.advance(), *size);
                    }
                    None => links.flush(page),
                }
                for (row, side) in warichu::rows(content, *split, *outer) {
                    // First row on top, second below. `pitch` 0 puts the glyph
                    // bottom at the `y_top` given here.
                    let bottom = top + size * if side > 0.0 { 0.5 } else { 1.0 };
                    ink.merge(place_row(page, &row, (bottom, bottom), x, 0.0, max_len));
                }
                x += item.advance();
            }
            Item::VerticalRun(glyphs) => {
                let cell = glyphs.iter().map(|g| g.font_size).fold(0.0, f32::max);
                let mut gy = y_top;
                for g in glyphs {
                    decorate(page, g, x, gy, cell, g.advance, true);
                    links.note(page, g, x, gy, cell, g.advance);
                    ink.push(
                        page,
                        placement(
                            g,
                            x + (cell - g.font_size) / 2.0,
                            gy,
                            g.font_size,
                            g.advance,
                            g.rotated_in_vertical(),
                        ),
                    );
                    gy += g.advance;
                }
                x += cell;
            }
            Item::Hyphen { glyph, active } => {
                if *active {
                    let gy = y_top + pitch - glyph.font_size - under;
                    ink.push(
                        page,
                        placement(glyph, x, gy, glyph.advance, glyph.font_size, false),
                    );
                    x += glyph.advance;
                }
            }
            Item::Math {
                glyphs,
                extra,
                baseline_size,
                width,
                advance,
                ..
            } => {
                // Baseline aligned with the surrounding text.
                let baseline = y_top + math_baseline(pitch - under, *baseline_size) - extra.lift;
                for r in &extra.rects {
                    page.items.push(DisplayItem::Rect(RectPlacement {
                        rect: Rect {
                            x: x + r.x,
                            y: baseline + r.y,
                            width: r.w,
                            height: r.h,
                        },
                        color: r.color.into(),
                        corner_radii: [0.0; 4],
                        effects: None,
                        z_index: 0,
                        mark: RectMark::Glyph([0.0; 3]),
                    }));
                }
                for (g, dx, dy) in glyphs {
                    links.note(page, g, x, baseline + dy, *width, g.font_size);
                    let glyph = placement(g, x + dx, baseline + dy, g.advance, g.font_size, false);
                    ink.push(page, mark_described(glyph, extra.described));
                }
                x += advance;
            }
            Item::InlineImage {
                image,
                width,
                height,
                advance,
                lift,
                valign,
                font,
                meta,
                hidden,
                ..
            } => {
                let top = match lift {
                    Some(_) if *valign == BoxAlign::Top => line_top,
                    Some(_) if *valign == BoxAlign::Bottom => {
                        (y_top + pitch - height).max(line_top)
                    }
                    Some(_) if *valign == BoxAlign::Middle => {
                        (y_top + pitch - under - height / 2.0 - font * 0.25).max(line_top)
                    }
                    // The bottom edge on the baseline (the same line as the glyphs'),
                    // kept inside the row.
                    Some(rise) => (y_top + pitch - under - rise - height).max(line_top),
                    None => (y_top + (pitch - height) / 2.0).max(line_top),
                };
                if !*hidden {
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
                }
                x += advance;
            }
            Item::Rule {
                thickness,
                color,
                length,
            } => {
                let len = length.map_or(max_len, |l| l.min(max_len));
                page.items.push(DisplayItem::Rect(RectPlacement::new(
                    Rect::new(
                        left + (max_len - len) / 2.0,
                        y_top + (pitch - thickness) / 2.0,
                        len,
                        *thickness,
                    ),
                    (*color).into(),
                )));
            }
            Item::Indent(px) | Item::Space(px) => x += px,
            Item::AlignChange(..) | Item::EndInset(_) | Item::Break(_) | Item::CellEnd { .. } => {}
        }
    }
    links.flush(page);
    ink
}

/// `pages` を、ページ数と表示項目の数の上限に収める。超える分はページごと捨てる。1 ページ目だけで
/// 項目の上限を超えるときは、そのページの項目を上限まで残す。
fn keep_within_ceilings(
    pages: &mut Vec<Page>,
    page_ceiling: usize,
    item_ceiling: usize,
    state: &RunState,
) {
    if pages.len() > page_ceiling {
        pages.truncate(page_ceiling);
        state.note_cut(LayoutCeiling::Pages(page_ceiling));
    }
    let mut total = 0usize;
    let keep = pages
        .iter()
        .take_while(|page| {
            // 行 1 つも 1 項目に数える（字の無い行だけが増えても上限で止まる）。
            total = total.saturating_add(page.items.len() + page.lines.len());
            total <= item_ceiling
        })
        .count();
    if keep < pages.len() {
        state.note_cut(LayoutCeiling::DisplayItems(item_ceiling));
        pages.truncate(keep.max(1));
        if keep == 0 {
            let first = &mut pages[0];
            let (items, lines) = first.fitting(item_ceiling);
            first.items.truncate(items);
            first.lines.truncate(lines);
            // 落とした字のリンクは、矩形を残さない。
            let end = item_number(items);
            pages[0].links.retain_mut(|link| {
                link.glyphs.end = link.glyphs.end.min(end);
                link.glyphs.start < end
            });
        }
    }
}

fn push_page(pages: &mut Vec<Page>, page: &mut Page, cursor: &mut f32, settings: &LayoutSettings) {
    if !page.items.is_empty() {
        pages.push(std::mem::replace(
            page,
            Page {
                width: settings.page_width,
                height: settings.page_height,
                content: page.content,
                items: Vec::new(),
                links: Vec::new(),
                lines: Vec::new(),
                ligatures: None,
                spread_pages: Vec::new(),
                chapter_index: page.chapter_index,
                char_start: CharOffset::new(0),
                char_end: CharOffset::new(0),
                vertical: page.vertical,
                lines_reversed: page.lines_reversed,
                inline_reversed: page.inline_reversed,
                background: page.background,
                lease: None,
                user_fonts: None,
                flow_used: 0.0,
            },
        ));
        if let Some(finished) = pages.last_mut() {
            finished.flow_used = cursor.max(finished.flow_used);
        }
    } else {
        // 項目の無いページは次のページに使うので、字の無い行を持ち越さない。
        page.lines.clear();
        page.flow_used = 0.0;
    }
    *cursor = 0.0;
}

/// 組版が表に置いた升目（行・列・横と縦の幅）。
#[cfg(test)]
pub(crate) type PlacedTable = Vec<(usize, usize, usize, usize)>;

#[cfg(test)]
thread_local! {
    /// 組版が升目を置くたびの（行、列、横の幅、縦の幅）。読み上げの木と比べるテストが読む。
    pub(crate) static PLACED_TABLES: std::cell::RefCell<Vec<PlacedTable>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Column sizing inputs for [`allocate_columns`].
#[derive(Debug, Clone, Copy)]
struct ColumnSpec {
    /// Floor: min-content (and CSS `min-width`).
    min: f32,
    /// 式を下限まで縮めたときの `min`。式の無い列は `min` と同じ。
    floor: f32,
    /// 式の列を縮めないと入らない表で、式の無い列に残す幅。
    comfort: f32,
    /// Ceiling: max-content (and CSS `max-width`).
    max: f32,
    /// CSS `width`, when the author asked for a size. It may
    /// exceed max-content; only `cap` bounds it.
    preferred: Option<f32>,
    /// CSS `max-width` ceiling, when set.
    cap: Option<f32>,
}

/// 式を縮めない幅では表が本文に入らないときの列の幅。式の無い列には読める幅（`comfort`）を
/// 残し、式の列は入らない分だけ縮める。それでも入らなければ、下限の幅で分け直す。
fn shrink_formula_columns(
    specs: &[ColumnSpec],
    mins: &[f32],
    floors: &[f32],
    targets: &[f32],
    available: f32,
) -> Vec<f32> {
    let mut widths: Vec<f32> = specs
        .iter()
        .zip(mins)
        .zip(floors)
        .map(|((s, &min), &floor)| {
            if floor < min {
                floor
            } else {
                s.comfort.max(min)
            }
        })
        .collect();
    let rest = available - widths.iter().sum::<f32>();
    if rest < 0.0 {
        // 読める幅が少し足りないときは、下限との間から同じ割合で取る。
        let low: f32 = floors.iter().sum();
        if low <= available {
            let over: f32 = widths.iter().zip(floors).map(|(w, f)| w - f).sum();
            let share = (available - low) / over;
            return widths
                .iter()
                .zip(floors)
                .map(|(w, f)| f + (w - f) * share)
                .collect();
        }
        let lowest: Vec<ColumnSpec> = specs
            .iter()
            .zip(floors)
            .map(|(s, &floor)| ColumnSpec { min: floor, ..*s })
            .collect();
        return allocate_columns(&lowest, available);
    }
    // 先に式の列を縮めない幅へ近づけ、余りを望みの幅へ配る。
    let grow = |widths: &mut [f32], want: &[f32], rest: f32| -> f32 {
        let room: Vec<f32> = want
            .iter()
            .zip(widths.iter())
            .map(|(t, w)| (t - w).max(0.0))
            .collect();
        let total: f32 = room.iter().sum();
        let given = rest.min(total);
        if total > 0.0 {
            for (w, r) in widths.iter_mut().zip(&room) {
                *w += given * r / total;
            }
        }
        rest - given
    };
    let full: Vec<f32> = widths
        .iter()
        .zip(mins)
        .zip(floors)
        .map(|((&w, &min), &floor)| if floor < min { min } else { w })
        .collect();
    let left = grow(&mut widths, &full, rest);
    grow(&mut widths, targets, left);
    widths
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
    let floor_of = |(s, min): (&ColumnSpec, &f32)| s.floor.clamp(0.0, *min);
    let floors: Vec<f32> = specs.iter().zip(&mins).map(floor_of).collect();
    if min_total > available && floors != mins {
        return shrink_formula_columns(specs, &mins, &floors, &targets, available);
    }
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

/// [`line_parts`] の四角と点の項目。
fn line_item((piece, color): (round_border::Piece, [u8; 4])) -> Option<DisplayItem> {
    let item = match piece {
        round_border::Piece::Rect((x, y, w, h)) => {
            RectPlacement::new(Rect::new(x, y, w, h), color.into())
        }
        round_border::Piece::Dot((x, y, size)) => dot_rect(x, y, size, color),
        round_border::Piece::Polygon(_) | round_border::Piece::Clipped(..) => return None,
    };
    Some(DisplayItem::Rect(item))
}

/// 行の長さか、行を重ねる向きの上限より大きい画像を、比を保って縮めた項目の列。大きい画像が
/// 無ければ、そのまま。
fn images_within(items: &[Item], len: f32, across: f32) -> std::borrow::Cow<'_, [Item]> {
    let large = |item: &Item| {
        matches!(item, Item::InlineImage { advance, cross, .. }
            if *advance > len || *cross > across)
    };
    if !items.iter().any(large) {
        return std::borrow::Cow::Borrowed(items);
    }
    let mut items = items.to_vec();
    for item in &mut items {
        if let Item::InlineImage {
            width,
            height,
            advance,
            cross,
            ..
        } = item
        {
            let scale = (len / *advance).min(across / *cross);
            if scale < 1.0 {
                *width *= scale;
                *height *= scale;
                *advance *= scale;
                *cross *= scale;
            }
        }
    }
    std::borrow::Cow::Owned(items)
}

/// 欄の長さに合わせて、行の頭の字下げと右の端の空きを切る。合わせて欄の 4 分の 3 までで、
/// いちばん大きい字 1 つ分は残す。
fn cap_cell_spaces(items: &mut std::borrow::Cow<'_, [Item]>, len: f32, font_size: f32) {
    let spaces = |item: &Item| matches!(item, Item::Indent(px) | Item::EndInset(px) if *px > 0.0);
    if !items.iter().any(spaces) {
        return;
    }
    let character = items
        .iter()
        .filter(|item| !matches!(item, Item::Math { .. } | Item::InlineImage { .. }))
        .map(item_font)
        .fold(0.0, f32::max);
    let character = if character > 0.0 {
        character
    } else {
        font_size
    };
    let room = (len * 0.75).min(len - character).max(0.0);
    // 右の端の空きを先に切り、字下げは残りに切る。
    let mut end = 0.0;
    let over = items.iter().any(|item| match *item {
        Item::Indent(px) | Item::EndInset(px) => {
            capped_space(item, &mut end, room).is_some_and(|capped| capped < px)
        }
        _ => false,
    });
    if !over {
        return;
    }
    let mut end = 0.0;
    for item in items.to_mut() {
        if let Some(capped) = capped_space(item, &mut end, room) {
            if let Item::Indent(px) | Item::EndInset(px) = item {
                *px = capped;
            }
        }
    }
}

/// 行の頭の字下げと右の端の空きを、`room` に収めた長さ。ほかの項目は `None`。
/// `end` はここまでで決まった右の端の空きで、空きの項目を見るたびに書き直す。
fn capped_space(item: &Item, end: &mut f32, room: f32) -> Option<f32> {
    match *item {
        Item::EndInset(px) => {
            *end = px.min(room);
            Some(*end)
        }
        Item::Indent(px) => Some(px.min(room - *end)),
        _ => None,
    }
}

/// 行が右の端の側を空ける長さ（行の末尾の [`Item::EndInset`]）。箱の木が入ったら外す。
fn end_inset(line: &Line) -> f32 {
    match line.items.last() {
        Some(&Item::EndInset(px)) => px,
        _ => 0.0,
    }
}
/// 段組の区間をまとめても、`transform` が描く段落を取り違えないか。まとめた区間は前の区間の箱で
/// 描くので、どちらかの箱に `transform` があれば、段組の箱そのものを共にしているときだけまとめる。
fn merged_box_keeps_transform(a: Option<&ComputedStyle>, b: Option<&ComputedStyle>) -> bool {
    let transform = |st: Option<&ComputedStyle>| st.filter(|st| !st.transform.is_empty()).is_some();
    if !transform(a) && !transform(b) {
        return true;
    }
    a.zip(b).is_some_and(|(a, b)| {
        a.transform == b.transform && (a.column_count.is_some() || a.column_width.is_some())
    })
}

/// 段組みの指定。段を持つ箱の指定を、中の段落へ持ち運ぶ。
#[derive(Debug, Clone, Copy, PartialEq)]
struct MultiColumn {
    count: Option<usize>,
    width: Option<f32>,
    gap: Option<f32>,
    /// `column-rule`。段を持つ箱に余白や枠が無くても引けるように、ここで持つ。
    rule: Option<ColumnRule>,
}

/// 段の間の線。
#[derive(Debug, Clone, Copy, PartialEq)]
struct ColumnRule {
    width: f32,
    color: [u8; 4],
    line: LineStyle,
}

impl MultiColumn {
    fn of(style: &ComputedStyle) -> Self {
        Self {
            count: style.column_count,
            width: style.column_width,
            gap: style.column_gap,
            rule: style
                .column_rule
                .filter(|rule| rule.0 > 0.0)
                .map(|(width, color)| ColumnRule {
                    width,
                    color: color.unwrap_or(style.color),
                    line: style.column_rule_style.unwrap_or(LineStyle::Solid),
                }),
        }
    }
}

/// Merge consecutive text segments that share one multi-column
/// spec (same container, same chapter, same box) into a single
/// segment, so columns flow across paragraph boundaries instead
/// of restarting — and re-balancing — at every block. Per-block
/// alignment survives as [`Item::AlignChange`] markers. A block
/// with `clear` or a table row breaks the run.
///
/// `flow_marks` の区間の番号は、まとめた後の番号に直す。番号の区間は前とまとめない。
fn merge_multicol_segments(
    segments: Vec<Segment>,
    flow_marks: &mut [(usize, ElemId)],
) -> Vec<Segment> {
    let mut out: Vec<Segment> = Vec::with_capacity(segments.len());
    let mut next = 0;
    for (i, segment) in segments.into_iter().enumerate() {
        let mut marked = false;
        while flow_marks.get(next).is_some_and(|mark| mark.0 == i) {
            flow_marks[next].0 = out.len();
            next += 1;
            marked = true;
        }
        let mergeable = !marked
            && match (&segment, out.last()) {
                (
                    Segment::Text {
                        chapter,
                        background,
                        table_row: false,
                        clear: Clear::None,
                        columns: Some(cols),
                        hanging,
                        trailing,
                        container: None,
                        writing_override: None,
                        mark: None,
                        box_style,
                        ..
                    },
                    Some(Segment::Text {
                        chapter: prev_chapter,
                        background: prev_bg,
                        table_row: false,
                        columns: Some(prev_cols),
                        hanging: prev_hanging,
                        trailing: prev_trailing,
                        mark: None,
                        box_style: prev_box,
                        ..
                    }),
                ) => {
                    chapter == prev_chapter
                        && background == prev_bg
                        && cols == prev_cols
                        && hanging == prev_hanging
                        && trailing == prev_trailing
                        && merged_box_keeps_transform(box_style.as_deref(), prev_box.as_deref())
                }
                _ => false,
            };
        if mergeable {
            if let (
                Segment::Text {
                    mut items,
                    align,
                    height,
                    inline_heights,
                    tall_images,
                    ..
                },
                Some(Segment::Text {
                    items: prev_items,
                    height: prev_height,
                    inline_heights: prev_inline,
                    tall_images: prev_tall,
                    ..
                }),
            ) = (segment, out.last_mut())
            {
                *prev_inline |= inline_heights;
                *prev_tall |= tall_images;
                // 数の指定の比が同じなら、字が自分の値を持たなくても同じ高さになる。
                let same_ratio = matches!(
                    (height, *prev_height),
                    (Some(a), Some(b)) if a.ratio > 0.0 && a.ratio == b.ratio
                );
                if same_ratio {
                    *prev_height =
                        prev_height
                            .zip(height)
                            .map(|(a, b)| if a.line <= b.line { a } else { b });
                } else if height.map(BlockHeight::key) != prev_height.map(BlockHeight::key) {
                    // 支柱は 1 つなので低い方にして、高い方のブロックの字には自分の指定を持たせる。
                    keep_line_height(prev_items, *prev_height);
                    keep_line_height(&mut items, height);
                    *prev_height =
                        prev_height
                            .zip(height)
                            .map(|(a, b)| if a.line <= b.line { a } else { b });
                    *prev_inline = true;
                }
                prev_items.push(Item::AlignChange(align, false));
                prev_items.extend(items);
            }
        } else {
            out.push(segment);
        }
    }
    for mark in &mut flow_marks[next..] {
        mark.0 = out.len();
    }
    out
}

/// ブロックの指定を、自分の指定の無い字に持たせる。段組みで高さの違うブロックを 1 つにするとき。
fn keep_line_height(items: &mut [Item], height: Option<BlockHeight>) {
    let Some(block) = height else {
        return;
    };
    let keep = |g: &mut Glyph| {
        if g.deco.as_deref().map_or(0.0, |d| d.line_height) > 0.0 {
            return;
        }
        let own = if block.ratio > 0.0 {
            block.ratio * g.font_size
        } else {
            block.px
        };
        Arc::make_mut(g.deco.get_or_insert_with(Default::default)).line_height = own;
    };
    for item in items {
        match item {
            Item::Glyph(g) => keep(g),
            Item::Ruby { base, .. } => base.iter_mut().for_each(keep),
            Item::Tcy { glyphs, .. } | Item::Sideways(glyphs, _) | Item::VerticalRun(glyphs) => {
                glyphs.iter_mut().for_each(keep)
            }
            _ => {}
        }
    }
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

/// flex・grid の項目の画像と、その場所・`alt`・囲むリンクの行き先。
type BoxImage = (ImageHandle, Option<String>, String, Option<Arc<str>>);

struct BoxContent {
    /// `auto`・`scroll` の箱で、中身に合わせて伸びる。
    grows: bool,
    items: Vec<Item>,
    align: TextAlign,
    image: Option<BoxImage>,
    style: ComputedStyle,
    background: Option<[u8; 4]>,
    radius: f32,
    radii: [f32; 4],
    gradient: Option<Gradient>,
    shadow: Vec<Shadow>,
    transform: Option<Transform>,
    clip: Option<ClipPath>,
    filter: Vec<FilterFn>,
    z_index: i32,
    blend_mode: Option<BlendKeyword>,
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

fn break_lines(items: &[Item], align: TextAlign, len: f32, vertical: bool) -> Vec<Line> {
    break_lines_styled(
        items,
        align,
        len,
        &BreakStyle::default(),
        None,
        Strut::new(len, vertical),
    )
}

fn break_lines_styled(
    items: &[Item],
    align: TextAlign,
    len: f32,
    style: &BreakStyle,
    shared: Option<&RunShared>,
    strut: Strut,
) -> Vec<Line> {
    let break_at = |width: f32| -> Vec<Line> {
        let mut breaker = LineBreaker::with_style(items, align, style, strut);
        breaker.shared = shared;
        breaker.formula_len = Some(len);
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
    let wrap = style.wrap;
    if lines.len() > 1
        && lines.len() <= 12
        && (wrap == TextWrap::Balance || wrap == TextWrap::Pretty)
    {
        let mut best = lines;
        for factor in [0.95f32, 0.9, 0.85, 0.8, 0.75, 0.7, 0.65, 0.6] {
            let candidate = break_at(len * factor);
            if candidate.len() != best.len() {
                break;
            }
            if wrap == TextWrap::Balance {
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

impl Glyph {
    /// 字の大きさ、送り、描く位置のずれを `factor` 倍にする（式を縮めるとき）。
    fn scale(&mut self, factor: f32) {
        self.font_size *= factor;
        self.advance *= factor;
        // `as` は範囲の外を端の値にする。
        self.offset = self.offset.map(|v| (f32::from(v) * factor).round() as i16);
    }
}

/// `math` 要素自身の指定で、式そのものを出さないか。組版のほかに、式を見えるか見ないかで
/// 分ける所（検索や読み上げ）も、この決まりを使う。`visibility: collapse` は、表の行と列の
/// ほかでは `hidden` と同じで、場所は残る。
pub(crate) fn formula_is_removed(style: &ComputedStyle) -> bool {
    style.display_none || style.content_hidden
}

/// 式の項目を `factor` 倍にする。
fn scale_math(item: &mut Item, factor: f32) {
    let Item::Math {
        glyphs,
        baseline_size,
        width,
        ascent,
        height,
        advance,
        cross,
        extra,
        ..
    } = item
    else {
        return;
    };
    extra.scale *= factor;
    for b in &mut extra.breaks {
        b.x *= factor;
        b.indent *= factor;
    }
    for (g, x, y) in glyphs {
        g.scale(factor);
        *x *= factor;
        *y *= factor;
    }
    for r in &mut extra.rects {
        r.x *= factor;
        r.y *= factor;
        r.w *= factor;
        r.h *= factor;
    }
    for length in [width, advance] {
        *length *= factor;
    }
    // 割った区切りは、式全体の基線と行の厚みを保つ。
    if !extra.split {
        for length in [baseline_size, ascent, height, cross] {
            *length *= factor;
        }
    }
}

/// 式を `k` 番目の所で割る。2 つ目は残りの式で、続きの行の字下げの分だけ後ろへ寄せて置く。
/// 中身は写さずに、後ろを切り出す。式でなければ、そのまま返す。
fn split_math(mut item: Item, k: usize, room: f32) -> (Item, Option<Item>) {
    let Item::Math {
        glyphs,
        baseline_size,
        extra,
        width,
        ascent,
        height,
        advance,
        cross,
        sideways,
    } = &mut item
    else {
        return (item, None);
    };
    let at = extra.breaks[k];
    if extra.display && extra.measure == 0.0 {
        // 必ず分ける所で区切った中の、いちばん長い幅。行より長ければ行の幅。
        let (mut start, mut indent, mut longest) = (0.0, 0.0, 0.0f32);
        for b in &extra.breaks {
            if b.kind == MathBreakKind::Forced {
                longest = longest.max(b.x - start + indent);
                (start, indent) = (b.x, b.indent);
            }
        }
        extra.measure = longest.max(*width - start + indent).min(room);
    }
    // 字下げは行の半分までで、次の区切りが字下げのためだけに縮まないようにする。
    let next = extra.breaks.get(k + 1).map_or(*width, |b| b.x) - at.x;
    let indent = at.indent.min(room * 0.5).min((room - next).max(0.0));
    let shift = at.x - indent;
    let mut after = glyphs.split_off(at.glyphs);
    glyphs.shrink_to_fit();
    for (_, x, _) in &mut after {
        *x -= shift;
    }
    let mut rects = extra.rects.split_off(at.rects);
    extra.rects.shrink_to_fit();
    for r in &mut rects {
        r.x -= shift;
    }
    let mut breaks = extra.breaks.split_off(k + 1);
    extra.breaks.truncate(k);
    for b in &mut breaks {
        b.x -= shift;
        b.glyphs -= at.glyphs;
        b.rects -= at.rects;
    }
    extra.fallback = Vec::new();
    extra.split = true;
    let rest = *width - shift;
    let tail = Item::Math {
        glyphs: after,
        baseline_size: *baseline_size,
        extra: Box::new(MathExtra {
            rects,
            scale: extra.scale,
            fallback: Vec::new(),
            breaks,
            split: true,
            continues: true,
            whole_page: extra.whole_page,
            described: extra.described,
            unshrunk: None,
            display: extra.display,
            measure: extra.measure,
            lift: extra.lift,
        }),
        width: rest,
        ascent: *ascent,
        height: *height,
        advance: rest,
        cross: *cross,
        sideways: *sideways,
    };
    *width = at.x;
    *advance = at.x;
    (item, Some(tail))
}

fn content_inline_size(content: &BoxContent) -> f32 {
    let (is, ie, _, _) = box_insets(&content.style, false);
    if let Some((img, ..)) = &content.image {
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
    shared: &RunShared,
) -> (f32, Vec<Line>) {
    let (is, ie, cs, ce) = box_insets(&content.style, vertical);
    let content_inline = (inline_size - is - ie).max(10.0);
    if let Some((img, ..)) = &content.image {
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
        &BreakStyle::of(&content.style),
        Some(shared),
        Strut::boxed(
            pitch,
            shared.paper.then(|| BlockHeight::paper(&content.style)),
            vertical,
        ),
    );
    let mut cross = lines
        .iter()
        .map(|l| line_advance(l, Strut::new(pitch, vertical)))
        .sum::<f32>()
        .max(pitch)
        + cs
        + ce;
    if !vertical {
        // 中の行は `pitch` ごとに置く。
        cross += fit_rows(&lines, |_| pitch)
            .iter()
            .map(|(_, fit)| fit.extra)
            .sum::<f32>();
    }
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
    shared: &RunShared,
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
                grows: false,
                items: c.items.clone(),
                align: c.align,
                image: c.image.clone(),
                style: c.style.clone(),
                background: c.background,
                radius: c.radius,
                radii: c.radii,
                gradient: c.gradient.clone(),
                shadow: c.shadow.clone(),
                transform: c.transform,
                clip: c.clip.clone(),
                filter: c.filter.clone(),
                z_index: c.z_index,
                blend_mode: c.blend_mode,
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
        let (mut placements, total) = layout_container(
            &flow,
            container,
            inline_avail,
            cross_avail,
            pitch,
            vertical,
            shared,
        );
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
                let (cross_size, lines) =
                    item_cross_size_v(content, inline_size, pitch, vertical, shared);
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
        return layout_grid(
            contents,
            &order,
            container,
            inline_avail,
            pitch,
            vertical,
            shared,
        );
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
                item_cross_size_v(&contents[i], inline, pitch, vertical, shared).0
            };
            let base = match specified {
                Some(size) if style.box_sizing != BoxSizing::BorderBox => {
                    let (is, ie, cs, ce) = box_insets(style, vertical);
                    size + if row { is + ie } else { cs + ce }
                }
                Some(size) => size,
                None => content,
            };
            // 縦に積む flex の伸びる箱は、中身より小さくしない。
            let grows = !row && contents[i].grows;
            let base = if grows { base.max(content) } else { base };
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
            let shrink = |p: usize| {
                let item = &contents[order[p]];
                if !row && item.grows {
                    0.0
                } else {
                    item.style.flex_shrink
                }
            };
            let shrink_total: f32 = line.iter().map(|&p| shrink(p) * main_sizes[p]).sum();
            if shrink_total > 0.0 {
                for &p in line {
                    let factor = shrink(p) * main_sizes[p] / shrink_total;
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
                    item_cross_size_v(&contents[i], main_sizes[p], pitch, vertical, shared);
                // Explicit cross size (height in horizontal,
                // width in vertical) wins.
                let specified = if vertical {
                    contents[i].style.width
                } else {
                    contents[i].style.height
                };
                let size = match specified {
                    Some(size) if contents[i].grows => size.max(cross),
                    Some(size) => size,
                    None => cross,
                };
                cross_sizes.push(size.max(1.0));
                item_lines.push(lines);
            } else {
                let inline = specified_cross(contents, i, inline_avail, container, vertical);
                let (_, lines) = item_cross_size_v(&contents[i], inline, pitch, vertical, shared);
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
        let w = if style.box_sizing != BoxSizing::BorderBox {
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
    shared: &RunShared,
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
    let flow_column = container.grid_auto_flow.column;
    let flow_dense = container.grid_auto_flow.dense;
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
        let (cross, lines) = item_cross_size_v(&contents[i], inline_size, pitch, vertical, shared);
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
        let justify = match if contents[i].style.justify_self == ItemAlignment::Auto {
            container.justify_items
        } else {
            contents[i].style.justify_self
        } {
            ItemAlignment::Start => AlignItems::Start,
            ItemAlignment::End => AlignItems::End,
            ItemAlignment::Center => AlignItems::Center,
            ItemAlignment::Baseline => AlignItems::Baseline,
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
                    &BreakStyle::of(&contents[i].style),
                    Some(shared),
                    Strut::boxed(
                        pitch,
                        shared.paper.then(|| BlockHeight::paper(&contents[i].style)),
                        vertical,
                    ),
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
#[cfg(test)]
pub(crate) fn layout_chapter(
    fs: &mut FontSystem,
    book: &Book,
    chapter_index: usize,
    settings: &LayoutSettings,
    font_aliases: &[FontAlias],
) -> LayoutOutcome {
    let latin = crate::latin_book::is_latin(book, settings);
    let shared = RunShared::for_call(None, Default::default());
    layout_chapter_of(
        fs,
        book,
        chapter_index,
        settings,
        &FontTable::new(font_aliases.to_vec()),
        latin,
        &shared,
    )
}

/// 本の `@page` を読まずに、設定と既定の余白だけで作る本文の区画。
pub(crate) fn content_rect_of_settings(settings: &LayoutSettings, vertical: bool) -> crate::Rect {
    let vertical = match settings.writing_mode {
        Some(WritingMode::Vertical) => true,
        Some(WritingMode::Horizontal) => false,
        None => vertical,
    };
    PageGeometry::compose(settings, vertical, [None; 4]).content_rect()
}

/// 画面のページの余白と、そのために読んだ本全体の CSS。スクロールが、帯の本文と末尾の切り詰めに
/// 同じ余白を使い、CSS は章の組版に渡して読み直さない。
pub(crate) fn screen_geometry(
    book: &Book,
    settings: &LayoutSettings,
    vertical: bool,
    shared: &RunShared,
) -> (PageGeometry, Arc<StyleSheet>) {
    let css = shared.book_sheet(book, settings);
    let state = RunState::new(&shared.limits);
    let geometry = PageGeometry::of_page(&css, settings, vertical, shared, &state);
    (geometry, css)
}

/// `layout_chapter` と同じ。欧文の本かは、本ごとに 1 度決めたもの（`latin_book`）を受け取る。
pub(crate) fn layout_chapter_of(
    fs: &mut FontSystem,
    book: &Book,
    chapter_index: usize,
    settings: &LayoutSettings,
    font_aliases: &FontTable,
    latin: bool,
    shared: &RunShared,
) -> LayoutOutcome {
    let Some(chapter) = book.chapter(chapter_index) else {
        return LayoutOutcome::default();
    };
    // 章の本文と CSS はここで 1 度だけ読み、内側には読めた値を渡す。読めない章は組まずに、誤りを返す。
    let text = match chapter.xhtml_str().and_then(|xhtml| {
        Ok(ChapterText {
            index: chapter_index,
            href: chapter.href(),
            xhtml,
            css: chapter.css()?,
            starts_document: chapter.starts_document(),
        })
    }) {
        Ok(text) => text,
        Err(error) => {
            return LayoutOutcome {
                unreadable: Some(error),
                ..LayoutOutcome::default()
            }
        }
    };
    #[cfg(test)]
    if let Some(counter) = &shared.limits.chapter_counter {
        counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    let font_aliases = crate::chapter_fonts::chapter_aliases(book, text.href, font_aliases);
    layout_chapters(fs, book, settings, &font_aliases, &[text], latin, shared)
}

/// 要素そのものの `content` が、中身の代わりになる値か。
fn replaces_children(content: &str) -> bool {
    content != "normal" && content != "none"
}

/// XHTML の字面から、要素の書き方で本文が隠れうるか。`false` なら、解析せずに無いと分かる。
fn markup_may_hide(xhtml: &str) -> bool {
    let bytes = xhtml.as_bytes();
    let has = |word: &[u8]| {
        bytes
            .windows(word.len())
            .any(|window| window.eq_ignore_ascii_case(word))
    };
    has(b"hidden")
        || has(b"<template")
        || has(b"<rp")
        || bytes.windows(5).enumerate().any(|(at, window)| {
            window.eq_ignore_ascii_case(b"style")
                && bytes[at + 5..].iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'=')
        })
}

/// 要素が画面に出るか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shown {
    Yes,
    /// 場所は取るが描かない（`visibility: hidden`）。
    Invisible,
    /// 箱を作らない（`display: none`・`content-visibility: hidden` の中）。
    Removed,
}

/// 場所を取らないか（`display: none`・`content-visibility: hidden`・`visibility: collapse`）。
fn takes_no_room(style: &ComputedStyle) -> bool {
    style.display_none
        || style.content_hidden
        || (style.visibility_hidden && style.visibility_collapse)
}

/// 章の要素が画面に出るかを、組版と同じスタイルの解決で引く。
pub(crate) struct HiddenStyles {
    css: Arc<StyleSheet>,
    state: RunState,
    cache: StyleCache,
    root_default: std::sync::Arc<ComputedStyle>,
    font_size: f32,
    page_width: f32,
    page_height: f32,
    font_size_cap: f32,
    line_height: f32,
    color_scheme: crate::ColorScheme,
    forced_vertical: Option<bool>,
    setting_vertical: Option<bool>,
    unmarked_vertical: bool,
    /// 根の要素で決まる `rem` の大きさと行の高さ。初めの要素を解く時に求める。
    root: Option<(f32, f32)>,
    /// シートに隠す指定が無いとき。隠しうるのは `hidden`・`style` 属性と、UA の指定の当たる
    /// 要素だけなので、その要素と下だけを解く。
    only_marked: bool,
    /// 要素の番号ごとの、自分か祖先が隠しうるか。
    marked: HashMap<usize, bool>,
}

impl HiddenStyles {
    pub(crate) fn new(
        book: &Book,
        css: &Arc<StyleSheet>,
        settings: &LayoutSettings,
        shared: &RunShared,
    ) -> Self {
        let vertical = match settings.writing_mode {
            Some(WritingMode::Vertical) => true,
            Some(WritingMode::Horizontal) => false,
            None => book.is_vertical(),
        };
        HiddenStyles {
            css: Arc::clone(css),
            state: RunState::new(&shared.limits),
            cache: StyleCache::new(),
            root_default: std::sync::Arc::new(ComputedStyle {
                font_size: settings.font_size,
                ..ComputedStyle::default()
            }),
            font_size: settings.font_size,
            page_width: settings.page_width,
            page_height: settings.page_height,
            font_size_cap: shared.font_size_cap(settings),
            line_height: if vertical { 1.9 } else { 1.8 },
            color_scheme: settings.color_scheme,
            forced_vertical: (vertical != book.is_vertical()).then_some(vertical),
            setting_vertical: settings.writing_mode.map(|_| vertical),
            unmarked_vertical: book.is_vertical()
                && (vertical == book.is_vertical()
                    || !crate::direction::declares_vertical(book.book_css())),
            root: None,
            only_marked: !css.may_hide(),
            marked: HashMap::new(),
        }
    }

    /// `elem` の表示を解かなくてよいか。
    fn surely_shown(&mut self, elems: &ElemTable, elem: ElemId) -> bool {
        if !self.only_marked {
            return false;
        }
        let mut path = Vec::new();
        let mut at = Some(elem);
        let mut marked = false;
        while let Some(i) = at {
            if let Some(&known) = self.marked.get(&i.index()) {
                marked = known;
                break;
            }
            path.push(i);
            at = elems.parent(i);
        }
        for &i in path.iter().rev() {
            marked = marked || crate::html::may_hide_element(elems.get(i));
            self.marked.insert(i.index(), marked);
        }
        !marked
    }

    /// 照合や規則の読み込みの上限に当たって、隠れるはずの要素が隠れていないかもしれないときの上限。
    pub(crate) fn limits_reached(&self) -> Vec<Limit> {
        let mut limits = Vec::new();
        if self.state.match_work_left.get() == crate::css::MATCH_WORK_REFUSED {
            limits.push(Limit::SelectorMatching);
        }
        limits
    }

    /// 画面の条件で解く文脈。照合の仕事の残りは `state` のもの。
    fn context<'s>(&self, state: &'s RunState) -> ResolveContext<'s> {
        let (rem_font_size, root_line_height) =
            self.root.unwrap_or((self.font_size, self.line_height));
        ResolveContext {
            root_font_size: self.font_size,
            rem_font_size,
            page_width: self.page_width,
            page_height: self.page_height,
            font_size_cap: self.font_size_cap,
            line_height: self.line_height,
            root_line_height,
            abs_scale: self.font_size / 16.0,
            color_scheme: self.color_scheme,
            match_work: Some(&state.match_work_left),
            media_answers: Some(&state.media_answers),
            forced_vertical: self.forced_vertical,
            setting_vertical: self.setting_vertical,
            unmarked_vertical: self.unmarked_vertical,
            turned: false,
        }
    }

    /// `elem` の鎖の根で、`rem` の大きさを決める。
    fn ensure_root(&mut self, elems: &ElemTable, elem: ElemId) {
        if self.root.is_none() {
            let ctx = self.context(&self.state);
            let rooted = self.css.with_root_rem(elems.chain(elem).root(), &ctx);
            self.root = Some((rooted.rem_font_size, rooted.root_line_height));
        }
    }

    fn resolve(&mut self, elems: &ElemTable, elem: ElemId) -> std::sync::Arc<ComputedStyle> {
        self.ensure_root(elems, elem);
        let ctx = self.context(&self.state);
        resolve_cached(
            &mut self.cache,
            elems,
            &self.css,
            &ctx,
            &self.root_default,
            elem,
        )
    }

    /// `elem` の中身が `content` の指定で置き換わるか。
    pub(crate) fn replaces_children(&mut self, elems: &ElemTable, elem: ElemId) -> bool {
        if self.surely_shown(elems, elem) {
            return false;
        }
        let style = self.resolve(elems, elem);
        style.content.as_deref().is_some_and(replaces_children)
    }

    /// 要素が画面に出るか。
    pub(crate) fn element(&mut self, elems: &ElemTable, elem: ElemId) -> Shown {
        if self.surely_shown(elems, elem) {
            return Shown::Yes;
        }
        let style = self.resolve(elems, elem);
        if takes_no_room(&style) {
            Shown::Removed
        } else if style.visibility_hidden {
            Shown::Invisible
        } else {
            Shown::Yes
        }
    }

    /// 行内が画面に出るか。
    pub(crate) fn shown(&mut self, elems: &ElemTable, inline: &Inline) -> Shown {
        if self.surely_shown(elems, inline.elem()) {
            return Shown::Yes;
        }
        let style = self.resolve(elems, inline.elem());
        // `math` 要素の指定で消える式は、組版と同じ判定で決める。
        let removed = match inline {
            Inline::Math { .. } => formula_is_removed(&style),
            _ => takes_no_room(&style),
        };
        if removed {
            Shown::Removed
        } else if style.visibility_hidden {
            Shown::Invisible
        } else {
            Shown::Yes
        }
    }
}

/// 読み上げの木を設定に合わせて作るための、章の読みと表示の判定。`sheet` は本全体の CSS の
/// 解析結果で、組版と同じ読み方をする。隠す指定がどこにも無い章は、本だけの木と同じ軽い読み方を
/// して、表示の判定を返さない。
pub(crate) struct A11yChapter {
    pub(crate) parsed: crate::html::ParsedChapter,
    pub(crate) styles: Option<HiddenStyles>,
    /// シートの読み込みの上限で落とした規則があるか。
    pub(crate) rules_left_out: bool,
    /// 読み手の設定がルビの読みを出すか。本だけで作る木では、いつも出す。
    pub(crate) ruby_visible: bool,
    /// 画面に出る、本文でない字。章の順。
    pub(crate) generated: Collected,
    /// 生成した字を集める間に当たった上限。
    pub(crate) limits: Vec<Limit>,
}

pub(crate) fn chapter_for_a11y(
    book: &Book,
    chapter_index: usize,
    settings: &LayoutSettings,
    shared: &RunShared,
) -> Result<A11yChapter> {
    let chapter = book.chapter(chapter_index).ok_or_else(|| {
        crate::Error::new(crate::ErrorKind::InvalidInput, "chapter index out of range")
    })?;
    let xhtml = chapter.xhtml_str()?;
    let css = match (chapter.css()?, &shared.stylesheet) {
        (None, Some(sheet)) => Arc::clone(sheet),
        (None, None) => shared.book_sheet(book, settings),
        (Some(own), _) => shared.sheet(book, Source::Chapter(own), settings),
    };
    let rules_left_out = css.left_out();
    // `picture` は画面で絵を選ぶので、画面を渡す読み方が要る。
    let markup_hides = markup_may_hide(xhtml) || xhtml.contains("<picture");
    // 字を足しうる指定がシートか `style` 属性にあるか。項目と `q` は、読んだ要素で調べる。
    let pseudo = css.has_pseudo("before") || css.has_pseudo("after");
    let from_css = pseudo || css.replaces_content();
    let mut relations = css.selector_relations();
    if !css.may_hide() && !markup_hides && !from_css {
        let parsed = crate::html::parse_chapter_numbered(xhtml, chapter.href());
        let seen = parsed.elems.seen();
        if !(seen.li || seen.q || seen.style_content) {
            return Ok(A11yChapter {
                parsed,
                styles: None,
                rules_left_out,
                ruby_visible: settings.ruby_visible,
                generated: Collected::default(),
                limits: Vec::new(),
            });
        }
        // 要素の関係を引かないシートなら、この読みのまま字を集める。
        if relations == Default::default() && !list_numbers::needs_siblings(xhtml) {
            let mut matching = HiddenStyles::new(book, &css, settings, shared);
            let (generated, limits) =
                collect_generated(book, &parsed, &mut matching, settings, shared);
            return Ok(A11yChapter {
                parsed,
                styles: None,
                rules_left_out,
                ruby_visible: settings.ruby_visible,
                generated,
                limits,
            });
        }
    }
    let parse = |relations| {
        crate::html::parse_chapter_numbered_for_screen(
            xhtml,
            chapter.href(),
            relations,
            Some(crate::html::MediaTarget {
                width: settings.page_width,
                height: settings.page_height,
                color_scheme: settings.color_scheme,
            }),
            pseudo,
        )
    };
    let mut parsed = parse(relations);
    // 本文の無い項目の番号には前の兄弟が要る。項目の無い章は字面を調べず、要る章だけ読み直す。
    if !relations.prev_siblings && parsed.elems.seen().li && list_numbers::needs_siblings(xhtml) {
        relations.prev_siblings = true;
        parsed = parse(relations);
    }
    let seen = parsed.elems.seen();
    let generates = from_css || seen.li || seen.q || seen.style_content;
    let hides = css.may_hide() || parsed.elems.may_hide();
    let mut styles = (hides || generates).then(|| HiddenStyles::new(book, &css, settings, shared));
    let (generated, mut limits) = match &mut styles {
        Some(styles) if generates => collect_generated(book, &parsed, styles, settings, shared),
        _ => (Collected::default(), Vec::new()),
    };
    if !hides {
        styles = None;
    } else {
        // 表示の判定を渡す章の照合の上限は、木を作った後に、その判定が答える。
        limits.retain(|limit| *limit != Limit::SelectorMatching);
    }
    Ok(A11yChapter {
        parsed,
        styles,
        rules_left_out,
        ruby_visible: settings.ruby_visible,
        generated,
        limits,
    })
}

/// 生成した字と、その途中で当たった上限。
fn collect_generated(
    book: &Book,
    parsed: &crate::html::ParsedChapter,
    styles: &mut HiddenStyles,
    settings: &LayoutSettings,
    shared: &RunShared,
) -> (Collected, Vec<Limit>) {
    let (generated, cut) = generated::generated_of(
        book,
        &parsed.blocks,
        &parsed.elems,
        styles,
        settings,
        shared,
    );
    let mut limits = styles.limits_reached();
    limits.extend(cut);
    (generated, limits)
}

/// 章の本文のうち、組版が出さない字（`display: none`・`hidden` 属性・`visibility: hidden`・
/// 要素の `content` の置き換え）の範囲。
/// 前から順に、重なりと隣り合いをつないで返す。隠す指定がどこにも無い章は、スタイルを解かない。
/// 章が無ければ空。章が読めないときは `Err`。
pub(crate) fn hidden_ranges_of(
    book: &Book,
    chapter_index: usize,
    settings: &LayoutSettings,
    shared: &RunShared,
) -> Result<Vec<TextRange>> {
    let Some(chapter) = book.chapter(chapter_index) else {
        return Ok(Vec::new());
    };
    let (xhtml, chapter_css) = (chapter.xhtml_str()?, chapter.css()?);
    let css = match (chapter_css, &shared.stylesheet) {
        (None, Some(sheet)) => Arc::clone(sheet),
        (None, None) => shared.book_sheet(book, settings),
        (Some(own), _) => shared.sheet(book, Source::Chapter(own), settings),
    };
    let css_may_hide = css.may_hide();
    if !css_may_hide && !markup_may_hide(xhtml) {
        return Ok(Vec::new());
    }
    // `picture` の選びは組版と同じ画面でする。
    let (blocks, elems, _) = crate::html::parse_blocks_for_screen(
        xhtml,
        chapter.href(),
        css.selector_relations(),
        Some(crate::html::MediaTarget {
            width: settings.page_width,
            height: settings.page_height,
            color_scheme: settings.color_scheme,
        }),
        false,
    );
    if !css_may_hide && !elems.may_hide() {
        return Ok(Vec::new());
    }
    let mut styles = HiddenStyles::new(book, &css, settings, shared);
    let mut ranges: Vec<TextRange> = Vec::new();
    for block in &blocks {
        let replaced = styles.replaces_children(&elems, block.elem);
        let mut hide = |range: TextRange| match ranges.last_mut() {
            Some(last) if range.start() <= last.end() => {
                *last = TextRange::new(last.start(), last.end().max(range.end()));
            }
            _ => ranges.push(range),
        };
        for (inline, range) in block.inline_ranges() {
            if range.is_empty() {
                continue;
            }
            if replaced || styles.shown(&elems, inline) != Shown::Yes {
                hide(range);
                continue;
            }
            // ルビの親の字は、中の要素だけが隠れることがある。組版はその字を置かないので、同じに除く。
            if !matches!(inline, Inline::Ruby { runs, .. } if !runs.base().is_empty()) {
                continue;
            }
            for piece in inline.pieces(range) {
                let Some(ctx) = piece.ctx else { continue };
                if !piece.range.is_empty() && styles.element(&elems, ctx.elem) != Shown::Yes {
                    hide(piece.range);
                }
            }
        }
    }
    Ok(ranges)
}

/// 文字のブロックの float の箱の、区間ごとの行（行の送り付き）と背景。
#[derive(Default)]
struct TextFloatPart {
    lines: Vec<(Line, f32, RowFit)>,
    background: Option<[u8; 4]>,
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
    /// float を置いたページの番号と、float の箱の終わり（`cursor` の値）。
    page_idx: usize,
    bottom: f32,
}

/// float の占める範囲と行の上端を比べるときの、位置の和の誤差の許し。
const FLOAT_EPS: f32 = 0.5;

/// ページの中の 1 つの float が占める所。
struct FloatState {
    /// 占める範囲（行の積む向きの、本文の頭からの位置。`cursor` と同じ物差し）。
    start: f32,
    end: f32,
    /// Vertical: image height + gap (text starts below it).
    /// Horizontal: image width + gap (text narrows by it).
    offset: f32,
    side: Float,
}

/// 上端が `at` にある行の、長さと行頭の位置。`full_len` は float が無いときの行の長さ、`margins` は
/// 行の余白、`insets` は後ろの箱が文字の float のために縮める量（どちらも頭側、終わり側）。
fn line_room(
    floats: &[FloatState],
    at: f32,
    vertical: bool,
    full_len: f32,
    margins: (f32, f32),
    insets: (f32, f32),
) -> (f32, f32) {
    let widest = |side: Option<Float>| {
        floats
            .iter()
            .filter(|f| f.start <= at + FLOAT_EPS && f.end > at + FLOAT_EPS)
            .filter(|f| side.is_none_or(|side| f.side == side))
            .map(|f| f.offset)
            .fold(0.0, f32::max)
    };
    let (start, end) = if vertical {
        (widest(None).max(margins.0) + insets.0, margins.1 + insets.1)
    } else {
        (
            widest(Some(Float::Left)).max(margins.0) + insets.0,
            widest(Some(Float::Right)).max(margins.1) + insets.1,
        )
    };
    ((full_len - start - end).max(10.0), start)
}

/// ブロックの背景と枠の表示項目。`rect` は（左, 上, 右, 下）。
fn block_box_items(
    style: Option<&ComputedStyle>,
    background: Option<[u8; 4]>,
    rect: (f32, f32, f32, f32),
    book: &Book,
    bg_cache: &mut ImageCache,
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
            Rect::new(x0, y0, x1 - x0, y1 - y0),
            color.into(),
        )));
    }
    rects
}

/// 読み終えた 1 章の本文と CSS。
struct ChapterText<'a> {
    index: usize,
    href: &'a str,
    xhtml: &'a str,
    /// 章が自分で読むシート。`None` は本全体の CSS で組む。
    css: Option<&'a Arc<CssText>>,
    /// 章が文書の初めから始まるか。1 つの文書を分けた 2 つ目より後の章は `false`。
    starts_document: bool,
}

fn layout_chapters(
    fs: &mut FontSystem,
    book: &Book,
    settings: &LayoutSettings,
    font_aliases: &FontTable,
    range: &[ChapterText],
    latin: bool,
    shared: &RunShared,
) -> LayoutOutcome {
    let state = RunState::new(&shared.limits);
    let vertical = match settings.writing_mode {
        Some(WritingMode::Vertical) => true,
        Some(WritingMode::Horizontal) => false,
        None => book.is_vertical(),
    };
    #[cfg(test)]
    crate::book::fault::check("layout");
    debug_rss("layout start");
    let css = shared
        .stylesheet
        .clone()
        .unwrap_or_else(|| shared.book_sheet(book, settings));
    debug_rss("css parsed");
    let font_size_cap = shared.font_size_cap(settings);
    // 長い帯に組むスクロールは、画面のページで合成した余白を渡してくる（帯を基準にしない）。
    let geometry = match shared.geometry {
        Some(screen) => PageGeometry {
            width: settings.page_width,
            height: settings.page_height,
            ..screen
        },
        None => PageGeometry::of_page(&css, settings, vertical, shared, &state),
    };
    let run = LayoutRun {
        settings,
        shared,
        state: &state,
        geometry,
        font_size_cap,
    };
    let mut pages =
        layout_chapters_inner(fs, book, run, font_aliases, range, &css, vertical, latin);
    // The pages are composed now: put each page's items in painting order.
    for page in &mut pages {
        page.sort_by_paint_order();
    }
    let cut = state.cut.take();
    let match_work_spent = state.match_work_left.get() == crate::css::MATCH_WORK_REFUSED;
    let reads = state.reads.take();
    if let Some(error) = reads.retry {
        return LayoutOutcome {
            unreadable: Some(error),
            ..LayoutOutcome::default()
        };
    }
    LayoutOutcome {
        pages,
        cut,
        match_work_spent,
        rules_left_out: state.rules_left_out.get(),
        counter_names_left_out: state.counter_names_left_out.get(),
        base_left_out: state.base_left_out.get(),
        table_over_slots: state.table_over_slots.get(),
        table_over_columns: state.table_over_columns.get(),
        unreadable: None,
        broken_resource: reads.broken,
        unreadable_images: reads.unreadable_images,
        missing_chars: state.missing_chars.take(),
    }
}

/// 章の本文の字数のおおよそ。`<` から `>` までの印を数えない。字形を増やす余地を決めるだけに使うので、
/// 実体参照や属性の中の `>` で多少ずれてもよい。
fn text_chars(xhtml: &str) -> usize {
    let mut in_tag = false;
    let mut n = 0usize;
    for c in xhtml.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => n += 1,
            _ => {}
        }
    }
    n
}

/// ページを送る側の、組んでいる間の値。
struct Pager {
    /// 固定レイアウトの紙 1 枚の版面。改ページせず、紙の外の分は紙で切る。
    sheet: bool,
    pages: Vec<Page>,
    /// 組んでいるページ。
    page: Page,
    page_name: u16,
    /// ページの名前と、それがそのページから始まる番号。
    page_names: Vec<(usize, u16)>,
    /// `break-before`・`break-after` の左右のために足した空きページの番号。
    blank_pages: Vec<usize>,
    /// Block images as (index of the page they land on, offset in the chapter's
    /// text), to give a page that holds no text the position of its image.
    image_marks: Vec<(usize, usize)>,
    frames: PageFrames,
    /// `page_name` の区間の余白と本文の大きさ。
    geo: PageGeometry,
    text_w: f32,
    text_h: f32,
    counted_pages: usize,
    finished_items: usize,
    /// ページ数の上限。細工された本（終わらない改ページや画像）がページを
    /// 際限なく作らないようにする。
    page_ceiling: usize,
    /// 表示項目の上限は 1 回の組版ぶん。ページ数の上限だけではメモリを抑えられない
    /// （1 ページに多くの項目が入る）ので、出力が増え続ける本はここで打ち切る。
    /// 残りは捨て、ここまでに組めたページを返す。どちらで止まったかは `note_cut` で控える。
    item_ceiling: usize,
    placed_boxes: Vec<PlacedBox>,
    /// 紙に流れから外して置いた箱の数。
    sheet_boxes: usize,
    /// 紙の版面の `body` の余白。
    margin: f32,
}

impl Pager {
    /// 行の積む向きの、ページの本文の長さ。
    fn page_len(&self, vertical: bool) -> f32 {
        if vertical {
            self.text_w
        } else {
            self.text_h
        }
    }

    /// 行の積む向きに使える長さ。ページごとに変わるので、使う所で読む。
    /// 固定の紙の版面は改ページしないので、紙を超えても積み続ける。
    fn flow_cross(&self, vertical: bool) -> f32 {
        if self.sheet {
            PAPER_FLOW
        } else {
            self.page_len(vertical)
        }
    }

    /// 組んでいるページの番号に合わせて、行の積む向きの長さを決め直す。
    fn fit_page(
        &mut self,
        state: &RunState,
        lines_per_page: &mut usize,
        vertical: bool,
        pitch: f32,
    ) {
        let own = self.frames.page(state, self.page_name, self.pages.len());
        if vertical {
            self.text_w = own.content_width();
        } else {
            self.text_h = own.content_height();
        }
        *lines_per_page = (self.flow_cross(vertical) / pitch).floor().max(1.0) as usize;
    }

    /// 次のページへ進み、そのページの行を積む向きの長さを返す。固定の紙の版面はページを
    /// 送らない。上限に届いたときと、最初のページだけを組むときは `None` で、呼んだ側は
    /// 残りを組まない（上限は控える）。1 つの区間が何ページにもなるので、区間の間だけでなく
    /// ここでも上限を見る。流れの側は要る欄だけを借りるので、流れのほかの欄を借りたまま、
    /// 表などの輪の外からも呼べる。
    #[allow(clippy::too_many_arguments)]
    fn next_page(
        &mut self,
        cursor: &mut f32,
        floats: &mut Vec<FloatState>,
        lines_per_page: &mut usize,
        vertical: bool,
        pitch: f32,
        run: LayoutRun,
    ) -> Option<f32> {
        if self.sheet {
            return Some(PAPER_FLOW);
        }
        push_page(&mut self.pages, &mut self.page, cursor, run.settings);
        // float は置いたページにだけある。位置は次のページで 0 から数え直す。
        floats.clear();
        self.count_finished_pages();
        if run.shared.first_page_only {
            return None;
        }
        if self.pages.len() >= self.page_ceiling {
            run.state.note_cut(LayoutCeiling::Pages(self.page_ceiling));
            return None;
        }
        if self.finished_items >= self.item_ceiling {
            run.state
                .note_cut(LayoutCeiling::DisplayItems(self.item_ceiling));
            return None;
        }
        self.fit_page(run.state, lines_per_page, vertical, pitch);
        Some(self.flow_cross(vertical))
    }

    /// 数えていないページの表示項目と行を、`finished_items` に足す。
    fn count_finished_pages(&mut self) {
        while self.counted_pages < self.pages.len() {
            let done = &self.pages[self.counted_pages];
            self.finished_items += done.items.len() + done.lines.len();
            self.counted_pages += 1;
        }
    }
}

/// 流れの側の、組んでいる間の値。
struct Flow {
    /// Cross-axis position in px from the start edge (right edge for vertical,
    /// top for horizontal). Columns/rows advance by their own width, so heading
    /// lines get more room.
    cursor: f32,
    lines_per_page: usize,
    /// 紙の版面で直前に足したブロックの後の余白（足した後の位置と量）。次のブロックの前の余白と
    /// 重ねる。初めは `body` の余白で、最初のブロックの余白と重なる。
    collapsing: (f32, f32),
    /// Active floats: each covers a range of positions along the line stacking
    /// axis of the current page, and shortens/offsets the lines whose top is in
    /// it. A new float queues after existing ones, except a horizontal float on
    /// the opposite side, which shares the range.
    floats: Vec<FloatState>,
    /// 文字のブロックの float: 並べている組と、並べるのをやめた組。
    text_float: Option<ActiveTextFloat>,
    rejected_text_float: Option<u32>,
    seg_idx: usize,
    /// 表示項目を手放した区間の数。`seg_idx` より前の区間は読み終えている。
    released_segments: usize,
    /// この添字より前の区間は、位置指定があっても流れの中に置く。
    flowing_until: usize,
    /// `break-after: avoid` の先読みで測った区間。区間は改ページの間に変わらない。
    kept_measures: HashMap<usize, KeptMeasure>,
    flow_marks: Vec<(usize, ElemId)>,
    next_mark: usize,
    starts: FlowStarts,
    /// 開いている箱。今は根の 1 つだけで、確保を増やさないように配列で持つ。
    open: [OpenBox; 1],
    /// 行の送り。
    pitch: f32,
}

/// 流れの側が開いている箱 1 つ。
struct OpenBox {
    vertical: bool,
}

/// 流し込みの、区間の間で持ち続ける値。借りを持たないので、ページができた所で止めて後で進められる。
struct FlowState {
    pager: Pager,
    flow: Flow,
    segments: Vec<Segment>,
    height_scale: f32,
    notes_scale: f32,
    rtl: bool,
    first_only: bool,
}

/// 区間を読み進め、ページが 1 つ以上終わった区間の後で `true` を返す。区間の途中では止まらない。
/// 区間を読み終えたときと、取り消しや上限で止めるときは `false`。
fn advance(state: &mut FlowState, book: &Book, run: LayoutRun, bg_cache: &mut ImageCache) -> bool {
    let FlowState {
        pager: paged,
        flow,
        segments,
        height_scale,
        notes_scale,
        rtl,
        first_only,
    } = state;
    // 開いている箱は、根の 1 つだけ。
    let (vertical, pitch, height_scale) = (flow.open[0].vertical, flow.pitch, *height_scale);
    let (notes_scale, rtl, first_only) = (*notes_scale, *rtl, *first_only);
    let cx = FlowCx {
        book,
        run,
        vertical,
        pitch,
        height_scale,
        notes_scale,
        rtl,
    };
    let finished = paged.pages.len();
    while flow.seg_idx < segments.len()
        && paged.pages.len() < paged.page_ceiling
        && !(first_only && !paged.pages.is_empty())
        && paged.pages.len() == finished
    {
        if run.shared.cancelled() {
            return false;
        }
        // 改ページは `seg_idx` より前の区間を読み返さない（先読みもすべて
        // `seg_idx` を進めて消費する）。読み終えた区間の表示項目はここで
        // 手放し、章全体の中間データが組み終わるまで残らないようにする。
        // 改ページが前の区間を読み返すようになったら、この解放を外すこと。
        while flow.released_segments < flow.seg_idx {
            if let Segment::Text { items, .. } = &mut segments[flow.released_segments] {
                *items = Vec::new();
            }
            flow.kept_measures.remove(&flow.released_segments);
            flow.released_segments += 1;
        }
        paged.count_finished_pages();
        // 行も項目に数える（`keep_within_ceilings` と同じ）。
        if paged.finished_items + paged.page.items.len() + paged.page.lines.len()
            >= paged.item_ceiling
        {
            run.state
                .note_cut(LayoutCeiling::DisplayItems(paged.item_ceiling));
            return false;
        }
        while let Some(&(at, row)) = flow.flow_marks.get(flow.next_mark) {
            if at > flow.seg_idx {
                break;
            }
            flow.starts.insert(row.index(), flow.cursor + paged.margin);
            flow.next_mark += 1;
        }
        let segment = &segments[flow.seg_idx];
        flow.seg_idx += 1;
        if flow.seg_idx > flow.flowing_until {
            if let Some(oof) = out_of_flow_of(segment) {
                match flow_out_of_flow(paged, flow, segments, cx, bg_cache, oof) {
                    Arm::Stop => return false,
                    Arm::Done => continue,
                    Arm::Pass => {}
                }
            }
        }
        // 紙の版面で紙の長さを超えた流れは、もう見えないので作らない。位置指定の箱は上で
        // 置くので、後ろの区間は読み続ける。
        if paged.sheet && flow.cursor >= paged.page_len(vertical) + paged.margin {
            continue;
        }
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
            if flow_container(paged, flow, segments, cx, bg_cache, key) == Arm::Stop {
                return false;
            }
            continue;
        }
        // Element-level writing-mode box.
        if let Segment::Text {
            writing_override: Some(_),
            ..
        } = segment
        {
            if flow_writing_box(paged, flow, segment, cx, bg_cache) == Arm::Stop {
                return false;
            }
            continue;
        }
        // Consecutive table rows form one table.
        if let Segment::Text {
            table_row: true, ..
        } = segment
        {
            let mut rows: Vec<TableRow> = Vec::new();
            let mut chapter = 0usize;
            let mut collect = |seg: &Segment| {
                if let Segment::Text {
                    items,
                    chapter: ch,
                    table_row: true,
                    mark,
                    height,
                    ..
                } = seg
                {
                    chapter = *ch;
                    let mut cells: Vec<TableCell> = Vec::new();
                    let mut current: Vec<Item> = Vec::new();
                    let row_spec = SegmentMark::row_spec(mark);
                    for item in items {
                        match item {
                            Item::CellEnd { spec } => {
                                let cell = TableCell {
                                    items: std::mem::take(&mut current),
                                    spec: Arc::clone(spec),
                                };
                                cells.push(cell);
                            }
                            other => current.push(other.clone()),
                        }
                    }
                    // 最後の升目の後ろの改行だけでは、升目を作らない。
                    if current.iter().any(|item| !matches!(item, Item::Break(_))) {
                        let cell = TableCell {
                            items: current,
                            // 行の高さだけを継ぐ。ほかの指定まで当てると、流し込みの本の行の切れ目が変わる。
                            spec: Arc::new(CellSpec {
                                height: height.filter(|h| h.paper),
                                ..CellSpec::plain()
                            }),
                        };
                        cells.push(cell);
                    }
                    rows.push(TableRow {
                        cells,
                        spec: row_spec,
                    });
                }
            };
            collect(segment);
            while flow.seg_idx < segments.len()
                && matches!(
                    &segments[flow.seg_idx],
                    Segment::Text {
                        table_row: true,
                        table_start: false,
                        ..
                    }
                )
            {
                collect(&segments[flow.seg_idx]);
                flow.seg_idx += 1;
            }
            if table::wrap_columns(&mut rows) {
                run.state.table_over_columns.set(true);
            }
            if paged.page.items.is_empty() {
                paged.page.chapter_index = chapter;
            }
            flow.floats.clear();
            if !emit_table(paged, flow, run, &rows) {
                return false;
            }
            continue;
        }
        // 文字のブロックの float（ラベルの箱）: 行を組んで預け、後ろの箱の 1 行目を組むときに
        // 置く。置けない形なら、普通のブロックとして組む。
        if let Some(tag) = match segment {
            Segment::Text { mark, .. } => SegmentMark::text_float(mark),
            _ => None,
        } {
            match flow_text_float(paged, flow, segments, cx, tag) {
                Arm::Stop => return false,
                Arm::Done => continue,
                Arm::Pass => {}
            }
        }
        match segment {
            Segment::PageBreak(..) => {
                if flow_page_break(paged, flow, segment, cx) == Arm::Stop {
                    return false;
                }
            }
            Segment::Text { .. } => {
                if flow_text(paged, flow, segments, segment, cx, bg_cache) == Arm::Stop {
                    return false;
                }
            }
            Segment::Image { .. } => {
                if flow_image(paged, flow, segment, cx) == Arm::Stop {
                    return false;
                }
            }
        }
    }
    paged.pages.len() > finished
}

/// 区間の腕の結果。
#[derive(Clone, Copy, PartialEq, Eq)]
#[must_use]
enum Arm {
    /// 上限に届いて、残りは組まない。`advance` は `false` で戻る。
    Stop,
    /// この区間は済んだ。次の区間へ進む。
    Done,
    /// この腕は当たらなかった。後ろの腕が読む。
    Pass,
}

/// 区間の腕が共通で読む値。`advance` の 1 回の間は変わらない。`vertical` と `pitch` は根の箱の物で、
/// 開いている箱の値ではない。
#[derive(Clone, Copy)]
struct FlowCx<'a> {
    book: &'a Book,
    run: LayoutRun<'a>,
    vertical: bool,
    pitch: f32,
    height_scale: f32,
    notes_scale: f32,
    rtl: bool,
}

/// 次のページへ送る。上限に届いて残りを組まないときは、腕の関数から `Arm::Stop` で戻る。流れの欄を
/// 別々に借りるので、ほかの欄を借りたまま呼べる。
macro_rules! break_page {
    ($paged:ident, $flow:ident, $cx:ident) => {
        if $paged
            .next_page(
                &mut $flow.cursor,
                &mut $flow.floats,
                &mut $flow.lines_per_page,
                $cx.vertical,
                $cx.pitch,
                $cx.run,
            )
            .is_none()
        {
            return Arm::Stop;
        }
    };
}

/// 画像の区間を置く。
fn flow_image(paged: &mut Pager, flow: &mut Flow, segment: &Segment, cx: FlowCx) -> Arm {
    debug_assert!(
        matches!(segment, Segment::Image { .. }),
        "flow_image: another kind of segment"
    );
    let vertical = cx.vertical;
    let pitch = cx.pitch;
    let settings = cx.run.settings;
    let Segment::Image {
        image: img,
        chapter,
        char_offset,
        float,
        width,
        height,
        href,
        alt,
        link,
        object_fit,
        object_position,
        style: img_style,
        ..
    } = segment
    else {
        return Arm::Done;
    };
    if paged.page.items.is_empty() {
        paged.page.chapter_index = *chapter;
    }
    let ImageFit {
        w,
        h,
        crop,
        dx: fit_dx,
        dy: fit_dy,
    } = image_fit(
        img,
        *width,
        *height,
        img_style.as_deref(),
        *object_fit,
        *object_position,
        paged.text_w,
        paged.text_h,
    );
    let gap = settings.font_size * 0.5;
    let floated = *float != Float::None
        && if vertical {
            h < paged.text_h * 0.8
        } else {
            w < paged.text_w * 0.8
        };
    // 浮かせていない画像は、行内なら継いだ `text-align` で、塊なら `margin` の `auto` で
    // 寄せる。
    let shift = match img_style.as_deref() {
        Some(s) if !floated => {
            let spare = if vertical {
                paged.text_h - h - 2.0 * fit_dy
            } else {
                paged.text_w - w - 2.0 * fit_dx
            }
            .max(0.0);
            if s.display.is_block_like() {
                let length = if vertical { paged.text_h } else { paged.text_w };
                block_image_shift(s, vertical, length, spare)
            } else {
                match s.text_align {
                    TextAlign::Center => spare / 2.0,
                    TextAlign::End => spare,
                    _ => 0.0,
                }
            }
        }
        _ => 0.0,
    };
    if vertical {
        let span = ((w / pitch).ceil() as usize).clamp(1, flow.lines_per_page);
        // Queue after floats already covering future
        // columns so images do not overlap each other.
        let mut start = flow.cursor;
        if floated {
            for f in &flow.floats {
                start = start.max(f.end);
            }
        }
        let extent = span as f32 * pitch;
        if flow.cursor > 0.0 && start + extent > paged.flow_cross(vertical) + 0.5 {
            break_page!(paged, flow, cx);
            start = flow.cursor;
        }
        let x_right = paged.geo.width - paged.geo.right - start;
        paged.image_marks.push((paged.pages.len(), *char_offset));
        paged.page.items.extend(image_item(
            img,
            Rect {
                x: x_right - w + fit_dx,
                y: paged.geo.top + fit_dy + shift,
                width: w,
                height: h,
            },
            href,
            alt,
            crop,
            link,
            img_style.as_deref(),
        ));
        if floated {
            // Text flows below the image in the columns
            // the image overlaps.
            flow.floats.push(FloatState {
                start,
                end: start + extent,
                offset: h + gap,
                side: *float,
            });
        } else {
            flow.floats.clear();
            flow.cursor += if paged.sheet { w } else { extent };
        }
    } else {
        let span = ((h / pitch).ceil() as usize).clamp(1, flow.lines_per_page);
        // Same-side floats queue below earlier ones; an
        // opposite-side float shares the current rows.
        let mut start = flow.cursor;
        if floated {
            for f in &flow.floats {
                if f.side == *float {
                    start = start.max(f.end);
                }
            }
        }
        let extent = span as f32 * pitch;
        if flow.cursor > 0.0 && start + extent > paged.flow_cross(vertical) + 0.5 {
            break_page!(paged, flow, cx);
            start = flow.cursor;
        }
        let x = if *float == Float::Right {
            paged.geo.width - paged.geo.right - w
        } else {
            paged.geo.left + shift
        };
        paged.image_marks.push((paged.pages.len(), *char_offset));
        paged.page.items.extend(image_item(
            img,
            Rect {
                x: x + fit_dx,
                y: paged.geo.top + start + fit_dy,
                width: w,
                height: h,
            },
            href,
            alt,
            crop,
            link,
            img_style.as_deref(),
        ));
        if floated {
            flow.floats.push(FloatState {
                start,
                end: start + extent,
                offset: w + gap,
                side: *float,
            });
        } else {
            flow.floats.clear();
            flow.cursor += if paged.sheet { h } else { extent };
        }
    }
    Arm::Done
}

/// 文字の区間の行を置く。
fn flow_text(
    paged: &mut Pager,
    flow: &mut Flow,
    segments: &[Segment],
    segment: &Segment,
    cx: FlowCx,
    bg_cache: &mut ImageCache,
) -> Arm {
    debug_assert!(
        matches!(segment, Segment::Text { .. }),
        "flow_text: another kind of segment"
    );
    let book = cx.book;
    let run = cx.run;
    let vertical = cx.vertical;
    let pitch = cx.pitch;
    let height_scale = cx.height_scale;
    let notes_scale = cx.notes_scale;
    let settings = cx.run.settings;
    let Segment::Text {
        items,
        align,
        chapter,
        background,
        table_row: _,
        clear,
        columns,
        hanging,
        trailing,
        block_before,
        block_after,
        heading,
        height: block_height,
        inline_heights,
        tall_images,
        notes,
        radius: _,
        break_inside_avoid,
        break_after_avoid,
        orphans,
        widows,
        box_style,
        break_style,
        first_line,
        mark,
        ..
    } = segment
    else {
        return Arm::Done;
    };
    let (orphans, widows) = (usize::from(*orphans), usize::from(*widows));
    let strut = Strut::flow(
        pitch,
        *heading,
        *block_height,
        *inline_heights,
        height_scale,
        *notes * notes_scale,
        vertical,
    );
    if paged.page.items.is_empty() {
        paged.page.chapter_index = *chapter;
    }
    // 後ろの箱の区間は、float の幅と余白だけ縮める（`hanging` に足す）。
    let seg_text_float = SegmentMark::text_float(mark);
    let beside_group = seg_text_float
        .filter(|t| t.role == TextFloatRole::Beside)
        .map(|t| t.group);
    let (inset_start, inset_end, beside_active) = match (&flow.text_float, beside_group) {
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
        let target = flow
            .floats
            .iter()
            .filter(|f| matches_side(f.side))
            .map(|f| f.end)
            .fold(flow.cursor, f32::max);
        flow.cursor = target;
        flow.floats.retain(|f| !matches_side(f.side));
    }
    if paged.page.items.is_empty() {
        paged.page.chapter_index = *chapter;
    }
    // Block-direction margin: cross-axis space
    // before the block (collapsed at page start).
    if paged.sheet {
        // CSS のとおり、紙の頭でも余白を取り、隣り合う余白は大きいほうだけにする。
        let used = if flow.cursor == flow.collapsing.0 {
            flow.collapsing.1
        } else {
            0.0
        };
        flow.cursor += (*block_before - used).max(0.0);
    } else if *block_before > 0.0 && flow.cursor > 0.0 {
        flow.cursor += block_before;
    }
    // break-inside: avoid — move the whole block to
    // the next page when it fits there but not here.
    if *break_inside_avoid && flow.cursor > 0.0 && columns.is_none() {
        let full_len = if vertical { paged.text_h } else { paged.text_w };
        let cross_full = paged.flow_cross(vertical);
        let lines = break_lines_styled(
            items,
            *align,
            full_len,
            break_style,
            Some(run.shared),
            strut,
        );
        let edge = |l: Option<&Line>| l.map_or((0.0, 0.0), |l| line_overflow(l, strut));
        let (lower, tail) = (edge(lines.first()).0, edge(lines.last()).1);
        let needed: f32 = fit_rows(&lines, |l| {
            line_advance(
                l,
                Strut {
                    snaps: false,
                    ..strut
                },
            )
        })
        .iter()
        .map(|(advance, fit)| match vertical {
            true => *advance,
            false => advance + fit.extra,
        })
        .sum();
        let needed = needed + tail;
        if needed + lower <= cross_full && flow.cursor + needed > cross_full + 0.5 {
            break_page!(paged, flow, cx);
        }
    }
    // break-after: avoid（見出しなど）: 次のブロックの先頭の行（orphans 行）が
    // 同じページに入らないなら、このブロックごと次のページへ送る。
    // 次が文字のブロックでないとき（画像・表・改ページ）は、確かめない。
    if *break_after_avoid && flow.cursor > 0.0 && columns.is_none() {
        let full_len = if vertical { paged.text_h } else { paged.text_w };
        let cross_full = paged.flow_cross(vertical);
        // 区間を行に分けて、先頭の 1 行・先頭の `orphans` 行・全部の長さを返す。
        let measure = |items: &[Item],
                       align: TextAlign,
                       bs: &BreakStyle,
                       strut: Strut,
                       orphans: usize,
                       widows: usize| {
            #[cfg(test)]
            AVOID_LOOKAHEAD_WORK.with(|w| w.set(w.get() + 1));
            let lines = break_lines_styled(items, align, full_len, bs, Some(run.shared), strut);
            let cross = |take: usize| {
                lines
                    .iter()
                    .take(take)
                    .map(|l| {
                        let a = line_advance(l, strut);
                        match vertical {
                            true => a,
                            false => a + on_grid(formula_fit(l, a, 0.0), strut.snaps, pitch).extra,
                        }
                    })
                    .sum::<f32>()
                    + take
                        .min(lines.len())
                        .checked_sub(1)
                        .map_or(0.0, |last| line_overflow(&lines[last], strut).1)
            };
            KeptMeasure {
                lowering: lines.first().map_or(0.0, |l| line_overflow(l, strut).0),
                first: cross(1),
                // 分けられない長さのブロックは、全部が同じページに要る。
                head: cross(if lines.len() < orphans.max(1) + widows {
                    lines.len()
                } else {
                    orphans.max(1)
                }),
                full: cross(lines.len()),
            }
        };
        // 先頭の行が入らないブロックは、これまでどおり行ごとの改ページに任せる
        // （ここで送ると、ブロックの上の余白の扱いが変わる）。入るのに後ろが入らない
        // ときだけ、取り残しとして送る。
        let pad_first = box_style
            .as_deref()
            .map_or(0.0, |st| box_insets(st, vertical).2);
        let this = flow
            .kept_measures
            .remove(&(flow.seg_idx - 1))
            .unwrap_or_else(|| measure(items, *align, break_style, strut, orphans, widows));
        let first_fits = this.first + pad_first + flow.cursor <= cross_full + 0.5;
        if first_fits {
            let mut needed = this.full + *block_after;
            let mut j = flow.seg_idx;
            // 次が同じ指定の見出しなら、さらに次まで続けて見る。足す量はどれも 0 以上
            // なので、1 ページを超えたら答えは変わらず、そこでやめる。
            while needed <= cross_full {
                while segments.get(j).is_some_and(|seg| {
                    out_of_flow_of(seg).is_some() && can_leave_the_flow(seg, paged.sheet)
                }) {
                    #[cfg(test)]
                    AVOID_LOOKAHEAD_WORK.with(|w| w.set(w.get() + 1));
                    j += 1;
                }
                let Some(Segment::Text {
                    items: next_items,
                    align: next_align,
                    break_style: next_break,
                    table_row: false,
                    columns: None,
                    mark: None,
                    heading: next_heading,
                    height: next_height,
                    inline_heights: next_inline,
                    notes: next_notes,
                    block_before: next_before,
                    block_after: next_after,
                    break_after_avoid: next_avoid,
                    orphans: next_orphans,
                    widows: next_widows,
                    ..
                }) = segments.get(j)
                else {
                    break;
                };
                #[cfg(test)]
                AVOID_LOOKAHEAD_WORK.with(|w| w.set(w.get() + 1));
                let next = flow.kept_measures.entry(j).or_insert_with(|| {
                    measure(
                        next_items,
                        *next_align,
                        next_break,
                        Strut::flow(
                            pitch,
                            *next_heading,
                            *next_height,
                            *next_inline,
                            height_scale,
                            *next_notes * notes_scale,
                            vertical,
                        ),
                        usize::from(*next_orphans),
                        usize::from(*next_widows),
                    )
                });
                needed += *next_before;
                if *next_avoid {
                    needed += next.full + *next_after;
                    j += 1;
                    continue;
                }
                needed += next.head;
                break;
            }
            if needed + this.lowering <= cross_full && flow.cursor + needed > cross_full + 0.5 {
                break_page!(paged, flow, cx);
            }
        }
    }
    // このブロックで、ここまでの行数を置いたら改ページする。
    let mut split_after = None;
    // orphans/widows: keep at least `orphans` lines
    // of the block on this page and `widows` lines
    // together on the next. The streaming breaker
    // cannot look ahead, so when the block would
    // strand too few lines here (or leave a widow
    // and the whole block fits one page) it moves
    // to the next page whole.
    if flow.cursor > 0.0 && columns.is_none() && (orphans > 1 || widows > 1) {
        let full_len = if vertical { paged.text_h } else { paged.text_w };
        let cross_full = paged.flow_cross(vertical);
        // 直前が、後ろと離さないブロック（見出しなど）か。
        let after_kept = flow.seg_idx >= 2
            && matches!(
                segments.get(flow.seg_idx - 2),
                Some(Segment::Text {
                    break_after_avoid: true,
                    ..
                })
            );
        // float の横の短い行と、見出しの後の切り所は、実際に流すのと同じ長さで
        // 行を分けて数える。
        // 画像の行は送りより高くなりうるので、行を分けた後でも確かめる。
        // 送りより背の高い画像がある段落は、数え直しになるので近道を通らない。
        let quick =
            (flow.floats.is_empty() && !after_kept && !*tall_images && strut.even(pitch, false))
                .then(|| {
                    break_lines_styled(
                        items,
                        *align,
                        full_len,
                        break_style,
                        Some(run.shared),
                        strut,
                    )
                });
        // 外字のような小さい画像の行は送りのままなので、行の数で数えてよい。量った物を持たない
        // 画像の行は、数える画像が無いので量らない。
        let quick = quick.filter(|lines| {
            lines.iter().all(|line| {
                !line.images() || line.metrics.is_none() || keeps_pitch(line, strut, pitch)
            })
        });
        let (total, fitting) = if let Some(lines) = quick {
            let fitting = ((cross_full - flow.cursor) / pitch).floor() as usize;
            (lines.len(), fitting)
        } else {
            let (pad_is, pad_ie, pad_cs, _) = box_style
                .as_deref()
                .map_or((0.0, 0.0, 0.0, 0.0), |st| box_insets(st, vertical));
            let len = full_len - pad_is - pad_ie;
            let mut breaker = LineBreaker::with_style(items, *align, break_style, strut);
            breaker.shared = Some(run.shared);
            breaker.full_len = Some((len - hanging - trailing - inset_start - inset_end).max(10.0));
            let mut at = flow.cursor + pad_cs;
            let (mut total, mut fitting) = (0, 0);
            let insets = (inset_start, inset_end);
            while let Some(line) = breaker.next_line(
                line_room(
                    &flow.floats,
                    at,
                    vertical,
                    len,
                    (*hanging, *trailing),
                    insets,
                )
                .0,
            ) {
                let metrics = line_metrics(&line, strut);
                let (head, tail) = metrics.overflow();
                // ページの頭の行は下げるので、その分も数える。
                if total == 0 && paged.page.items.is_empty() && paged.page.lines.is_empty() {
                    at += head;
                }
                at += metrics.advance.min(cross_full);
                total += 1;
                fitting += usize::from(at + tail <= cross_full + 0.5);
            }
            (total, fitting)
        };
        let orphan_violation = total > fitting && fitting < orphans;
        // まとめて移る先は次のページなので、そのページの行数で見る。
        let next = paged
            .frames
            .page(run.state, paged.page_name, paged.pages.len() + 1);
        let next_cross = if vertical {
            next.content_width()
        } else {
            next.content_height()
        };
        let next_lines = (next_cross / pitch).floor().max(1.0) as usize;
        let widow_violation = total > fitting && total - fitting < widows && total <= next_lines;
        // 見出しの後は、まとめて送ると見出しだけが残る。`widows` 行を次のページに
        // 回して分けられるなら、そこで分ける。
        if widow_violation && !orphan_violation && after_kept && total >= orphans.max(1) + widows {
            split_after = Some(total - widows);
        } else if orphan_violation || widow_violation {
            break_page!(paged, flow, cx);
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
    let flow_len = if vertical { paged.text_h } else { paged.text_w };
    // 段組はページをまたぐので、続くページのどれにも収まる長さで分ける。
    let cross_len = if columns.is_some() && !paged.sheet {
        paged
            .frames
            .shortest_cross(run.state, paged.page_name, paged.pages.len())
    } else {
        paged.flow_cross(vertical)
    };
    let style_ref = box_style.as_deref();
    let (pad_is, pad_ie, pad_cs, pad_ce) = style_ref
        .map(|st| box_insets(st, vertical))
        .unwrap_or((0.0, 0.0, 0.0, 0.0));
    let multicol = columns.as_deref().and_then(|&spec| {
        let MultiColumn {
            count, width, gap, ..
        } = spec;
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
    });
    if let Some((n, gap)) = multicol {
        let col_len =
            (((flow_len - gap * (n - 1) as f32) / n as f32) - hanging - trailing).max(10.0);
        // Float intrusion into the first column: the
        // widest active float shortens the lines that
        // sit beside it. Anything that cannot fit
        // beside a column clears below the float.
        flow.floats.retain(|f| f.end > flow.cursor + FLOAT_EPS);
        let intrusion = flow
            .floats
            .iter()
            .filter(|f| f.start <= flow.cursor + FLOAT_EPS)
            .map(|f| (f.offset, f.end, f.side))
            .fold(None::<(f32, f32, Float)>, |acc, cur| match acc {
                Some(prev) if prev.0 >= cur.0 => Some(prev),
                _ => Some(cur),
            });
        let intrusion = match intrusion {
            Some((offset, end, side)) if offset < col_len && (vertical || side == Float::Left) => {
                // float の横に来る行の数。
                let rows = ((end - flow.cursor - FLOAT_EPS) / pitch).ceil();
                Some((offset, (rows as usize).max(1)))
            }
            Some((_, end, _)) => {
                // Clear: start the columns past the
                // float instead of overlapping it.
                flow.cursor = end;
                flow.floats.clear();
                if flow.cursor >= cross_len {
                    break_page!(paged, flow, cx);
                }
                None
            }
            None => None,
        };
        let mut breaker = LineBreaker::with_style(items, *align, break_style, strut);
        breaker.shared = Some(run.shared);
        // 隣の段の字に重ならないように、ぶら下げは段の間まで。
        // 行を分けるときは段に配る前で、最後の段かどうかは分からないので、どの段も同じにする。
        breaker.overflow_room = gap;
        // 回り込みの横で狭い行にも、割合の字下げは段の幅で掛ける。
        breaker.full_len = Some(col_len);
        let mut lines: Vec<Line> = Vec::new();
        loop {
            let max_len = match intrusion {
                Some((offset, span)) if lines.len() < span => (col_len - offset).max(10.0),
                _ => col_len,
            };
            let Some(line) = breaker.next_line(max_len) else {
                break;
            };
            lines.push(line);
        }
        // 行の高さがそろわないブロックは、高さを足して段に配る。段より高い行は、
        // 段の高さに抑える。
        let measured: Vec<LineMetrics> = lines
            .iter_mut()
            .map(|line| {
                let mut metrics = line_metrics(line, strut);
                metrics.fit(line, cross_len);
                metrics
            })
            .collect();
        // 外字のような小さい画像の行は送りのままなので、高さの違う行がある時だけ
        // 行ごとの高さを持つ。
        let uneven = !strut.even(pitch, false)
            || (breaker.has_images
                && measured
                    .iter()
                    .any(|m| m.advance > pitch || m.overflow() != (0.0, 0.0)));
        let heights: Vec<(f32, f32, f32)> = if uneven {
            measured
                .iter()
                .map(|m| {
                    let (head, tail) = m.overflow();
                    (head, m.advance, tail)
                })
                .collect()
        } else {
            Vec::new()
        };
        let mut idx = 0usize;
        while idx < lines.len() {
            let ends: Vec<usize> = if uneven {
                let rest = &heights[idx..];
                let avail = cross_len - flow.cursor;
                let first = rest[0].0 + rest[0].1 + rest[0].2;
                let second = rest.get(1).map_or(0.0, |r| r.1);
                if !paged.sheet
                    && flow.cursor > 0.0
                    && (first > avail + 0.5 || (rest.len() > n && first + second > avail + 0.5))
                {
                    break_page!(paged, flow, cx);
                    continue;
                }
                balance_columns(rest, avail, n)
                    .into_iter()
                    .map(|end| idx + end)
                    .collect()
            } else {
                let rows_cap = (((cross_len - flow.cursor) / pitch).floor() as usize).max(1);
                if !paged.sheet && flow.cursor > 0.0 && rows_cap < 2 && lines.len() - idx > n {
                    break_page!(paged, flow, cx);
                    continue;
                }
                let chunk = (lines.len() - idx).min(rows_cap * n);
                let per_col = chunk.div_ceil(n).min(rows_cap).max(1);
                (1..=n).map(|col| idx + chunk.min(col * per_col)).collect()
            };
            let next_idx = ends.last().copied().unwrap_or(lines.len());
            let placed_from = PlacedFrom::now(&paged.page);
            let start_cursor = flow.cursor;
            let mut col_height = 0.0f32;
            let mut from = idx;
            for (col, &until) in ends.iter().enumerate() {
                let mut cross = flow.cursor;
                if from < until {
                    cross += heights.get(from).map_or(0.0, |h| h.0);
                }
                for li in from..until {
                    let line = &lines[li];
                    let advance = measured[li].advance;
                    // Lines beside an intruding float
                    // start past it (first column/tier
                    // only; later columns are clear of
                    // it because the float is narrower
                    // than a column).
                    let float_off = match intrusion {
                        Some((offset, span)) if col == 0 && li < span => offset,
                        _ => 0.0,
                    };
                    let fit = match vertical {
                        true => RowFit::default(),
                        false => {
                            let next = lines
                                .get(li + 1)
                                .filter(|_| li + 1 < until)
                                .map(|next| (next, measured[li + 1].advance));
                            let fit = formula_fit(line, advance, room_below(line, next));
                            on_grid(fit, strut.snaps, pitch)
                        }
                    };
                    note_image_places(line, paged.pages.len(), &mut paged.image_marks);
                    if vertical {
                        // Tier `col` from the top; columns
                        // inside it run right to left.
                        let x_center = paged.geo.width - paged.geo.right - cross - advance / 2.0;
                        let tier_top = paged.geo.top
                            + hanging
                            + float_off
                            + col as f32 * (col_len + gap + hanging + trailing);
                        emit_column(
                            &mut paged.page,
                            line,
                            x_center,
                            tier_top,
                            advance,
                            col_len - float_off,
                        );
                    } else {
                        emit_row(
                            &mut paged.page,
                            line,
                            paged.geo.top + cross,
                            paged.geo.left
                                + hanging
                                + float_off
                                + col as f32 * (col_len + gap + hanging + trailing),
                            advance,
                            fit,
                            col_len - float_off,
                        );
                    }
                    cross += advance + fit.extra;
                }
                // 段の最後の行の下へ出る分まで、段組の高さにする。
                let tail = match until.checked_sub(1) {
                    Some(last) if from < until => measured[last].overflow().1,
                    _ => 0.0,
                };
                col_height = col_height.max(cross - flow.cursor + tail);
                from = until;
            }
            // `column-rule`: a line in each gutter.
            if let Some(column_rule) = columns.as_deref().and_then(|spec| spec.rule) {
                let rule_w = column_rule.width;
                for col in 1..n {
                    let (x, y, w, h) = if vertical {
                        (
                            paged.geo.width - paged.geo.right - flow.cursor - col_height,
                            paged.geo.top + col as f32 * (col_len + gap) - gap / 2.0 - rule_w / 2.0,
                            col_height,
                            rule_w,
                        )
                    } else {
                        (
                            paged.geo.left + col as f32 * (col_len + gap + hanging + trailing)
                                - gap / 2.0
                                - rule_w / 2.0,
                            paged.geo.top + start_cursor,
                            rule_w,
                            col_height,
                        )
                    };
                    // 段の間の線は、上か左の辺として明暗を付ける。
                    let side = if vertical { 0 } else { 3 };
                    for mut rule in line_parts(
                        (x, y, w, h),
                        vertical,
                        rule_w,
                        column_rule.line,
                        round_border::shades(column_rule.line, side, column_rule.color),
                        false,
                    )
                    .into_iter()
                    .filter_map(line_item)
                    {
                        // 段の間の線も、箱の `transform` で描く。
                        if let DisplayItem::Rect(rect) = &mut rule {
                            rect.mark = RectMark::Glyph([0.0; 3]);
                        }
                        paged.page.items.push(rule);
                    }
                }
            }
            flow.cursor += col_height;
            idx = next_idx;
            // Block box behind this page's column group.
            if background.is_some() || style_ref.is_some_and(style_has_box) {
                let (x0, y0, x1, y1) = if vertical {
                    (
                        paged.geo.width - paged.geo.right - flow.cursor,
                        paged.geo.top,
                        paged.geo.width - paged.geo.right - start_cursor,
                        paged.geo.top + paged.text_h,
                    )
                } else {
                    (
                        paged.geo.left,
                        paged.geo.top + start_cursor,
                        paged.geo.left + paged.text_w,
                        paged.geo.top + flow.cursor,
                    )
                };
                let mut rects: Vec<DisplayItem> = Vec::new();
                if let Some(st) = style_ref {
                    let (bg, border_img, mask_img) = box_images(st, book, bg_cache);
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
                            Rect::new(x0, y0, x1 - x0, y1 - y0),
                            color.into(),
                        )));
                    }
                }
                let count = rects.len();
                insert_behind(&mut paged.page, placed_from, rects);
                if let Some(st) = style_ref {
                    apply_block_paint(
                        &mut paged.page.items[placed_from.items + count..],
                        st,
                        x0,
                        y0,
                        x1 - x0,
                        y1 - y0,
                    );
                    stack_links(&mut paged.page.links[placed_from.links..], st.z_index);
                }
            }
            if idx < lines.len() {
                break_page!(paged, flow, cx);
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
            /// その断片の行を置き始めた所。背景と枠は表示項目のここへ差し込む。
            placed_from: PlacedFrom,
            start_cursor: f32,
            end_cursor: f32,
            max_len: f32,
        }
        let boxed = background.is_some() || style_ref.is_some_and(style_has_box);
        let mut frags: Vec<Frag> = Vec::new();
        let mut frag: Option<Frag> = None;
        let full_len = (if vertical { paged.text_h } else { paged.text_w }) - pad_is - pad_ie;
        let mut breaker = LineBreaker::with_style(items, *align, break_style, strut);
        breaker.shared = Some(run.shared);
        let mut first_line_pending = first_line.is_some();
        // float の箱を置く。後ろの箱の 1 行目と同じページに置くので、入らなければ、
        // 両方を次のページの頭へ送る。
        if let Some(active) = flow
            .text_float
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
            let probe_len = (full_len - *hanging - *trailing - inset_start - inset_end).max(10.0);
            let first_advance = {
                let mut probe = LineBreaker::with_style(items, *align, break_style, strut);
                probe.shared = Some(run.shared);
                probe
                    .next_line(probe_len)
                    .map_or(0.0, |l| line_advance(&l, strut))
            };
            let cross_len = paged.flow_cross(vertical);
            let need = (fpad + active.span as f32 * pitch).max(pad_cs + first_advance);
            if flow.cursor > 0.0 && flow.cursor + need > cross_len + 0.5 {
                break_page!(paged, flow, cx);
            }
            let fcur = flow.cursor + fpad;
            let x = if !vertical && active.side == Float::Right {
                paged.geo.width - paged.geo.right - active.width
            } else {
                paged.geo.left
            };
            let mut acc = 0.0f32;
            for part in &parts {
                let placed_from = PlacedFrom::now(&paged.page);
                let part_start = acc;
                for (line, advance, fit) in &part.lines {
                    note_image_places(line, paged.pages.len(), &mut paged.image_marks);
                    if vertical {
                        let x_center =
                            paged.geo.width - paged.geo.right - fcur - acc - advance / 2.0;
                        emit_column(
                            &mut paged.page,
                            line,
                            x_center,
                            paged.geo.top,
                            *advance,
                            active.width,
                        );
                    } else {
                        emit_row(
                            &mut paged.page,
                            line,
                            paged.geo.top + fcur + acc,
                            x,
                            *advance,
                            *fit,
                            active.width,
                        );
                    }
                    acc += advance + fit.extra;
                }
                let style = part.box_style.as_deref();
                if acc > part_start && (part.background.is_some() || style.is_some()) {
                    let (x0, y0, x1, y1) = if vertical {
                        (
                            paged.geo.width - paged.geo.right - fcur - acc,
                            paged.geo.top,
                            paged.geo.width - paged.geo.right - fcur - part_start,
                            paged.geo.top + active.width,
                        )
                    } else {
                        (
                            x,
                            paged.geo.top + fcur + part_start,
                            x + active.width,
                            paged.geo.top + fcur + acc,
                        )
                    };
                    let rects =
                        block_box_items(style, part.background, (x0, y0, x1, y1), book, bg_cache);
                    let count = rects.len();
                    insert_behind(&mut paged.page, placed_from, rects);
                    if let Some(st) = style {
                        apply_block_paint(
                            &mut paged.page.items[placed_from.items + count..],
                            st,
                            x0,
                            y0,
                            x1 - x0,
                            y1 - y0,
                        );
                        stack_links(&mut paged.page.links[placed_from.links..], st.z_index);
                    }
                }
            }
            active.page_idx = paged.pages.len();
            active.bottom = fcur + active.span as f32 * pitch;
            flow.cursor += fpad;
        }
        // Cross-start padding inside the box.
        let frag_start_cursor = flow.cursor;
        flow.cursor += pad_cs;
        // ページを分けない式の組の途中の行。
        let mut held_group = false;
        let mut placed = 0usize;
        loop {
            flow.floats.retain(|f| f.end > flow.cursor + FLOAT_EPS);
            // 上端が `at` にある行の、長さと行頭の位置。
            let room = |floats: &[FloatState], at: f32| {
                let insets = (inset_start, inset_end);
                let (len, off) = line_room(
                    floats,
                    at,
                    vertical,
                    full_len,
                    (*hanging, *trailing),
                    insets,
                );
                (len, off + pad_is)
            };
            let (max_len, offset) = room(&flow.floats, flow.cursor);
            breaker.full_len =
                Some((full_len - hanging - trailing - inset_start - inset_end).max(10.0));
            // 紙の版面は 1 枚なので、紙の長さを超えた後の行は作らない。
            if paged.sheet && flow.cursor >= paged.page_len(vertical) + paged.margin {
                break;
            }
            // float の横で分けた行が次のページに回るときは、そのページの長さで
            // 分け直す。
            let before_line = (!flow.floats.is_empty()).then(|| breaker.clone());
            let Some(mut line) = breaker.next_line(max_len) else {
                break;
            };
            #[cfg(test)]
            FLOW_LINES.with(|w| w.set(w.get() + 1));
            let line_len: f32 = line.items.iter().map(|i| i.advance()).sum();
            let cross_len = if vertical { paged.text_w } else { paged.text_h };
            let mut metrics = line_metrics(&line, strut);
            metrics.fit(&mut line, cross_len);
            let advance = metrics.advance;
            let (over_head, over_tail) = metrics.overflow();
            // ページの頭の行は、上（縦組みは右）にはみ出す分だけ下げる。
            let at_head = |page: &Page| page.items.is_empty() && page.lines.is_empty();
            // 下に何も使えないときの、行に足す厚み。ページの終わりはこれで決める。
            let grown = |line: &Line, advance: f32| match vertical {
                true => advance,
                false => {
                    advance + on_grid(formula_fit(line, advance, 0.0), strut.snaps, pitch).extra
                }
            };
            let cross_len = paged.flow_cross(vertical);
            // ページを分けない式は、続きの行まで入らなければ、ここから次のページへ
            // 送る。1 ページより高いときは分ける。先を読むのは、組の最初の行で 1 回だけ。
            // 紙の版面は 1 枚で送り先が無いので、先を読まない。
            let alone = grown(&line, advance)
                + over_tail
                + if at_head(&paged.page) { over_head } else { 0.0 };
            let mut need = alone;
            if !paged.sheet && line.holds_next && !held_group && flow.cursor > 0.0 {
                let mut probe = breaker.clone();
                let mut held = true;
                // `need` は、ここまでの行の高さの和。次の行の上端はその下。
                while held && need <= cross_len {
                    let at = flow.cursor + need;
                    let Some(next) = probe.next_line(room(&flow.floats, at).0) else {
                        break;
                    };
                    held = next.holds_next;
                    need += grown(&next, line_advance(&next, strut));
                }
                if need > cross_len {
                    need = alone;
                }
            }
            held_group = line.holds_next;
            if !paged.sheet
                && flow.cursor > 0.0
                && (flow.cursor + need > cross_len + 0.5 || split_after == Some(placed))
            {
                if let Some(mut f) = frag.take() {
                    f.end_cursor = flow.cursor;
                    // The page being closed lands at the end
                    // of `pages` after new_page pushes it. An
                    // empty page is not pushed (it stays the
                    // current page), so there is no index to
                    // point at.
                    f.page_idx = (!paged.page.items.is_empty()).then_some(paged.pages.len());
                    frags.push(f);
                }
                break_page!(paged, flow, cx);
                split_after = None;
                if let Some(before) = before_line {
                    breaker = before;
                    continue;
                }
            }
            if boxed && frag.is_none() {
                frag = Some(Frag {
                    page_idx: None,
                    placed_from: PlacedFrom::now(&paged.page),
                    start_cursor: if frags.is_empty() {
                        frag_start_cursor
                    } else {
                        flow.cursor
                    },
                    end_cursor: flow.cursor,
                    max_len: 0.0,
                });
            }
            if let Some(f) = &mut frag {
                f.max_len = f.max_len.max(line_len);
            }
            if at_head(&paged.page) {
                flow.cursor += over_head;
            }
            let line = if style_ref.is_some_and(|st| st.text_overflow == TextOverflow::Ellipsis)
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
                    break_offset: line.break_offset,
                    align: line.align,
                    flags: line.flags,
                    holds_next: line.holds_next,
                    metrics: line.metrics,
                }
            } else {
                line
            };
            // 次の行が同じページに来るときだけ、式は次の行の字の上の空きを使う。続きと
            // まとめて次のページへ送られうる次の行（`holds_next`）の空きは使わない。
            let fit = match vertical || !line.items.iter().any(|i| matches!(i, Item::Math { .. })) {
                true => RowFit::default(),
                false => {
                    let next = breaker
                        .clone()
                        .next_line(room(&flow.floats, flow.cursor + advance).0);
                    let next = next
                        .as_ref()
                        .filter(|next| !next.holds_next)
                        .map(|next| (next, line_advance(next, strut)));
                    let fit = formula_fit(&line, advance, room_below(&line, next));
                    let fits = next.is_some_and(|(next, after)| {
                        flow.cursor + advance + fit.extra + grown(next, after) <= cross_len + 0.5
                    });
                    let fit = match fits {
                        true => fit,
                        false => formula_fit(&line, advance, 0.0),
                    };
                    on_grid(fit, strut.snaps, pitch)
                }
            };
            note_image_places(&line, paged.pages.len(), &mut paged.image_marks);
            let emit_start = paged.page.items.len();
            if vertical {
                let x_center = paged.geo.width - paged.geo.right - flow.cursor - advance / 2.0;
                emit_column(
                    &mut paged.page,
                    &line,
                    x_center,
                    paged.geo.top + offset,
                    advance,
                    max_len,
                );
            } else {
                let y_top = paged.geo.top + flow.cursor;
                let left = paged.geo.left + offset;
                emit_row(&mut paged.page, &line, y_top, left, advance, fit, max_len);
            }
            if first_line_pending && !std::mem::take(&mut breaker.skipped) {
                first_line_pending = false;
                if let Some(fl) = first_line.as_deref() {
                    apply_first_line(&mut paged.page.items[emit_start..], fl);
                }
            }
            flow.cursor += advance + fit.extra;
            // 最後の行の下へのはみ出し。`push_page` が帯の長さに数える。
            paged.page.flow_used = paged.page.flow_used.max(flow.cursor + over_tail);
            placed += 1;
        }
        flow.cursor += pad_ce;
        if let Some(mut f) = frag.take() {
            f.end_cursor = flow.cursor;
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
                    paged.geo.width - paged.geo.right - f.end_cursor,
                    paged.geo.top + inset_start,
                    paged.geo.width - paged.geo.right - f.start_cursor,
                    paged.geo.top + paged.text_h - inset_end,
                )
            } else {
                (
                    paged.geo.left + inset_start,
                    paged.geo.top + f.start_cursor,
                    paged.geo.left + paged.text_w - inset_end,
                    paged.geo.top + f.end_cursor,
                )
            };
            let mut rects: Vec<DisplayItem> = Vec::new();
            if let Some(st) = style_ref {
                let (bg, border_img, mask_img) = box_images(st, book, bg_cache);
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
                        Rect::new(x0, y0, x1 - x0, y1 - y0),
                        color.into(),
                    )));
                }
            }
            let target = match f.page_idx.and_then(|i| paged.pages.get_mut(i)) {
                Some(p) => p,
                None => &mut paged.page,
            };
            let from = PlacedFrom {
                items: f.placed_from.items.min(target.items.len()),
                links: f.placed_from.links.min(target.links.len()),
                lines: f.placed_from.lines.min(target.lines.len()),
            };
            let at = from.items;
            let rect_count = rects.len();
            insert_behind(target, from, rects);
            if let Some(st) = style_ref {
                apply_block_paint(
                    &mut target.items[at + rect_count..],
                    st,
                    x0,
                    y0,
                    x1 - x0,
                    y1 - y0,
                );
                stack_links(&mut target.links[from.links..], st.z_index);
                if matches!(st.position, Position::Relative) {
                    let dx = st.inset[3].unwrap_or_else(|| -st.inset[1].unwrap_or(0.0));
                    let dy = st.inset[0].unwrap_or_else(|| -st.inset[2].unwrap_or(0.0));
                    shift_placed(target, from, dx, dy, st.z_index);
                }
            }
        }
    }
    if *block_after > 0.0 {
        flow.cursor += block_after;
        flow.collapsing = (flow.cursor, *block_after);
    }
    // 後ろの箱が float より短いとき、後の流れは float の下から始まる。
    if beside_active {
        let last = !segments.get(flow.seg_idx).is_some_and(|seg| {
            matches!(seg, Segment::Text { mark, .. }
            if SegmentMark::text_float(mark).is_some_and(|t| {
                Some(t.group) == beside_group && t.role == TextFloatRole::Beside
            }))
        });
        if last {
            if let Some(a) = flow.text_float.take() {
                if a.pending.is_none() && paged.pages.len() == a.page_idx && flow.cursor < a.bottom
                {
                    flow.cursor = a.bottom;
                }
            }
        }
    }
    Arm::Done
}

/// 改ページと、ページの名前の切り替え。
fn flow_page_break(paged: &mut Pager, flow: &mut Flow, segment: &Segment, cx: FlowCx) -> Arm {
    debug_assert!(
        matches!(segment, Segment::PageBreak(..)),
        "flow_page_break: another kind of segment"
    );
    let run = cx.run;
    let vertical = cx.vertical;
    let pitch = cx.pitch;
    let rtl = cx.rtl;
    let Segment::PageBreak(parity, renamed) = segment else {
        return Arm::Done;
    };
    break_page!(paged, flow, cx);
    if let Some(name) = *renamed {
        paged.page_name = name;
        paged.page_names.push((paged.pages.len(), name));
        paged.geo = paged.frames.section(run.state, name);
        paged.text_w = paged.geo.content_width();
        paged.text_h = paged.geo.content_height();
        paged.page.content = paged.geo.content_rect();
        paged.fit_page(run.state, &mut flow.lines_per_page, vertical, pitch);
    }
    // 次のページの左右が合わないときは、空きページを足す。左右が分からなければ足さない。
    if let (Some(want), Some(first)) = (parity, paged.frames.first_side) {
        if page_side(paged.pages.len(), first) == parity_side(*want, rtl) {
            // 合っている。
        } else if paged.pages.len().checked_sub(1) == paged.blank_pages.last().copied()
            && !paged.pages.is_empty()
        {
            // 直前も空きページなら、足さずに取り除く（左右の改ページが交互に並んでも
            // 空きページが続かない）。
            paged.pages.pop();
            paged.blank_pages.pop();
            for (at, _) in &mut paged.page_names {
                *at = (*at).min(paged.pages.len());
            }
            paged.fit_page(run.state, &mut flow.lines_per_page, vertical, pitch);
        } else {
            paged.blank_pages.push(paged.pages.len());
            let next = Page {
                width: paged.page.width,
                height: paged.page.height,
                content: paged.page.content,
                items: Vec::new(),
                links: Vec::new(),
                lines: Vec::new(),
                ligatures: None,
                spread_pages: Vec::new(),
                chapter_index: paged.page.chapter_index,
                char_start: CharOffset::new(0),
                char_end: CharOffset::new(0),
                vertical: paged.page.vertical,
                lines_reversed: paged.page.lines_reversed,
                inline_reversed: paged.page.inline_reversed,
                background: paged.page.background,
                lease: None,
                user_fonts: None,
                flow_used: 0.0,
            };
            paged.pages.push(std::mem::replace(&mut paged.page, next));
            paged.fit_page(run.state, &mut flow.lines_per_page, vertical, pitch);
        }
    }
    Arm::Done
}

/// 文字のブロックの float の行を組んで預ける。区間を使ったときは `Arm::Done`。
fn flow_text_float(
    paged: &mut Pager,
    flow: &mut Flow,
    segments: &[Segment],
    cx: FlowCx,
    tag: &TextFloatTag,
) -> Arm {
    let run = cx.run;
    let vertical = cx.vertical;
    let pitch = cx.pitch;
    let settings = cx.run.settings;
    if tag.role == TextFloatRole::Float && flow.rejected_text_float != Some(tag.group) {
        let (group, side, width, gap) = (tag.group, tag.side, tag.width, tag.gap);
        let first = flow.seg_idx - 1;
        let in_group = |seg: &Segment, role: TextFloatRole| {
            matches!(seg, Segment::Text { mark, .. }
                        if SegmentMark::text_float(mark)
                            .is_some_and(|t| t.group == group && t.role == role))
        };
        let mut end = flow.seg_idx;
        while end < segments.len() && in_group(&segments[end], TextFloatRole::Float) {
            end += 1;
        }
        let has_beside = segments
            .get(end)
            .is_some_and(|seg| in_group(seg, TextFloatRole::Beside));
        flow.floats.retain(|f| f.end > flow.cursor + FLOAT_EPS);
        let inline_full = if vertical { paged.text_h } else { paged.text_w };
        let cross_full = paged.flow_cross(vertical);
        let mut parts: Vec<TextFloatPart> = Vec::new();
        let mut height = 0.0f32;
        let usable = has_beside
            && flow.floats.is_empty()
            && flow.text_float.is_none()
            && inline_full - (width + gap) >= 2.0 * settings.font_size;
        if usable {
            for seg in &segments[first..end] {
                if let Segment::Text {
                    items,
                    align,
                    background,
                    box_style,
                    break_style: part_break,
                    heading,
                    height: part_height,
                    ..
                } = seg
                {
                    // 字下げは、ラベルの字を下げないよう使わない。
                    let items: Vec<Item> = items
                        .iter()
                        .filter(|i| !matches!(i, Item::Indent(_)))
                        .cloned()
                        .collect();
                    let broken = break_lines_styled(
                        &items,
                        *align,
                        width,
                        part_break,
                        Some(run.shared),
                        Strut::flow(
                            pitch,
                            *heading,
                            part_height.filter(|h| h.paper),
                            false,
                            0.0,
                            0.0,
                            vertical,
                        ),
                    );
                    let rows = fit_rows(&broken, |line| {
                        line_advance(
                            line,
                            Strut::flow(
                                pitch,
                                *heading,
                                part_height.filter(|h| h.paper),
                                false,
                                0.0,
                                0.0,
                                vertical,
                            ),
                        )
                    });
                    let mut lines = Vec::new();
                    for (line, (advance, fit)) in broken.into_iter().zip(rows) {
                        let fit = match vertical {
                            true => RowFit::default(),
                            false => on_grid(fit, *heading, pitch),
                        };
                        height += advance + fit.extra;
                        lines.push((line, advance, fit));
                    }
                    parts.push(TextFloatPart {
                        lines,
                        background: *background,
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
            flow.text_float = Some(ActiveTextFloat {
                group,
                side,
                width,
                inset_start,
                inset_end,
                pending: Some(parts),
                span,
                page_idx: 0,
                bottom: 0.0,
            });
            flow.seg_idx = end;
            return Arm::Done;
        }
        flow.rejected_text_float = Some(group);
    }
    Arm::Pass
}

/// 本と書字方向の違う要素の箱を置く。
fn flow_writing_box(
    paged: &mut Pager,
    flow: &mut Flow,
    segment: &Segment,
    cx: FlowCx,
    bg_cache: &mut ImageCache,
) -> Arm {
    debug_assert!(
        matches!(segment, Segment::Text { .. }),
        "flow_writing_box: another kind of segment"
    );
    let book = cx.book;
    let run = cx.run;
    let vertical = cx.vertical;
    let pitch = cx.pitch;
    let Segment::Text {
        items,
        align,
        chapter,
        writing_override: Some(want_vertical),
        box_style,
        break_style,
        height,
        ..
    } = segment
    else {
        return Arm::Done;
    };
    if paged.page.items.is_empty() {
        paged.page.chapter_index = *chapter;
    }
    flow.floats.clear();
    if *want_vertical {
        // Vertical box in a horizontal book: columns
        // right-to-left, column length = remaining page
        // height (or full height on a fresh page).
        let avail_h = paged.text_h - flow.cursor;
        let col_len = if !paged.sheet && avail_h < pitch * 4.0 && flow.cursor > 0.0 {
            break_page!(paged, flow, cx);
            paged.text_h
        } else {
            avail_h.max(pitch)
        };
        let style = box_style.as_deref();
        let (is, ie, cs, ce) = style
            .map(|st| box_insets(st, true))
            .unwrap_or((0.0, 0.0, 0.0, 0.0));
        let lines = break_lines_styled(
            items,
            *align,
            (col_len - is - ie).max(10.0),
            break_style,
            Some(run.shared),
            Strut::boxed(pitch, *height, true),
        );
        // 紙の版面は改ページしないので、箱を割らない。
        let per_page = if paged.sheet {
            usize::MAX
        } else {
            (((paged.text_w - cs - ce) / pitch) as usize).max(1)
        };
        for (n, part) in lines.chunks(per_page).enumerate() {
            if n > 0 {
                break_page!(paged, flow, cx);
            }
            // 紙の版面の列の間隔は、本の行の高さにする。指定の幅があれば、箱はその幅で、
            // 列は右の端から並べる。
            let advance = |line: &Line| {
                if paged.sheet {
                    line_cross_advance(line, pitch, true)
                } else {
                    pitch
                }
            };
            let given = style.filter(|_| paged.sheet).and_then(|st| {
                st.width.map(|width| {
                    if st.box_sizing == BoxSizing::BorderBox {
                        width
                    } else {
                        width + cs + ce
                    }
                })
            });
            let box_w = given.unwrap_or_else(|| {
                let columns = if paged.sheet {
                    part.iter().map(advance).sum::<f32>()
                } else {
                    part.len() as f32 * pitch
                };
                (columns + cs + ce).min(paged.text_w)
            });
            let box_h = (part
                .iter()
                .map(|l| l.items.iter().map(|i| i.advance()).sum::<f32>())
                .fold(0.0, f32::max)
                + is
                + ie)
                .min(col_len);
            let placed_from = PlacedFrom::now(&paged.page);
            let item_start = placed_from.items;
            if let Some(st) = style {
                let (bg, border_img, mask_img) = box_images(st, book, bg_cache);
                paged.page.items.extend(paint_box(
                    st,
                    paged.geo.left,
                    paged.geo.top + flow.cursor,
                    box_w,
                    box_h,
                    bg.as_ref(),
                    border_img.as_ref(),
                    mask_img.as_ref(),
                ));
            }
            let mut taken = 0.0;
            for (li, line) in part.iter().enumerate() {
                let step = advance(line);
                let x_center = if paged.sheet {
                    taken += step;
                    paged.geo.left + box_w - cs - taken + step / 2.0
                } else {
                    paged.geo.left + box_w - cs - li as f32 * pitch - pitch / 2.0
                };
                emit_column(
                    &mut paged.page,
                    line,
                    x_center,
                    paged.geo.top + flow.cursor + is,
                    step,
                    (col_len - is - ie).max(10.0),
                );
            }
            if let Some(st) = style {
                apply_block_paint(
                    &mut paged.page.items[item_start..],
                    st,
                    paged.geo.left,
                    paged.geo.top + flow.cursor,
                    box_w,
                    box_h,
                );
                stack_links(&mut paged.page.links[placed_from.links..], st.z_index);
                if matches!(st.position, Position::Relative) {
                    let dx = st.inset[3].unwrap_or_else(|| -st.inset[1].unwrap_or(0.0));
                    let dy = st.inset[0].unwrap_or_else(|| -st.inset[2].unwrap_or(0.0));
                    shift_placed(&mut paged.page, placed_from, dx, dy, st.z_index);
                }
            }
            flow.cursor += box_h + pitch * 0.5;
        }
    } else {
        // Horizontal box in a vertical book: rows
        // top-to-bottom in a box at the current column
        // position; following columns continue left of it.
        let style = box_style.as_deref();
        let (is, ie, cs, ce) = style
            .map(|st| box_insets(st, false))
            .unwrap_or((0.0, 0.0, 0.0, 0.0));
        let lines = break_lines_styled(
            items,
            *align,
            (paged.text_w * 0.85 - is - ie).max(10.0),
            break_style,
            Some(run.shared),
            Strut::boxed(pitch, *height, false),
        );
        let avail = paged.text_h - cs - ce;
        // 段に入る高さは、式のために足す厚みも数える。次の行との間で決まる量と、段の
        // 最後の行になるときの量の、大きい方で数える。
        let heights: Vec<f32> = fit_rows(&lines, |_| pitch)
            .iter()
            .zip(&lines)
            .map(|((_, fit), line)| pitch + fit.extra.max(formula_fit(line, pitch, 0.0).extra))
            .collect();
        let mut rest = 0;
        while rest < lines.len() {
            let mut used = 0.0;
            // 紙の版面は改ページしないので、箱を割らない。
            let count = if paged.sheet {
                lines.len() - rest
            } else {
                heights[rest..]
                    .iter()
                    .take_while(|&&h| {
                        used += h;
                        used <= avail
                    })
                    .count()
                    .max(1)
            };
            let part = &lines[rest..rest + count];
            rest += count;
            let box_w = (part
                .iter()
                .map(|l| l.items.iter().map(|i| i.advance()).sum::<f32>())
                .fold(0.0, f32::max)
                + is
                + ie)
                .clamp(pitch, paged.text_w);
            let rows = fit_rows(part, |_| pitch);
            let added: f32 = rows.iter().map(|(_, fit)| fit.extra).sum();
            let box_h = part.len() as f32 * pitch + added + cs + ce;
            if flow.cursor > 0.0
                && flow.cursor + box_w > paged.flow_cross(vertical) + 0.5
                && box_w <= paged.text_w
            {
                break_page!(paged, flow, cx);
            }
            let x0 = paged.geo.width - paged.geo.right - flow.cursor - box_w;
            let placed_from = PlacedFrom::now(&paged.page);
            let item_start = placed_from.items;
            if let Some(st) = style {
                let (bg, border_img, mask_img) = box_images(st, book, bg_cache);
                paged.page.items.extend(paint_box(
                    st,
                    x0,
                    paged.geo.top,
                    box_w,
                    box_h,
                    bg.as_ref(),
                    border_img.as_ref(),
                    mask_img.as_ref(),
                ));
            }
            let mut added = 0.0;
            for (li, (line, (_, fit))) in part.iter().zip(rows).enumerate() {
                emit_row(
                    &mut paged.page,
                    line,
                    paged.geo.top + cs + li as f32 * pitch + added,
                    x0 + is,
                    pitch,
                    fit,
                    (box_w - is - ie).max(10.0),
                );
                added += fit.extra;
            }
            if let Some(st) = style {
                apply_block_paint(
                    &mut paged.page.items[item_start..],
                    st,
                    x0,
                    paged.geo.top,
                    box_w,
                    box_h,
                );
                stack_links(&mut paged.page.links[placed_from.links..], st.z_index);
                if matches!(st.position, Position::Relative) {
                    let dx = st.inset[3].unwrap_or_else(|| -st.inset[1].unwrap_or(0.0));
                    let dy = st.inset[0].unwrap_or_else(|| -st.inset[2].unwrap_or(0.0));
                    shift_placed(&mut paged.page, placed_from, dx, dy, st.z_index);
                }
            }
            flow.cursor += box_w + pitch * 0.5;
        }
    }
    Arm::Done
}

/// 同じ flex・grid の入れ物の区間をまとめて、1 つの箱として置く。
/// `advance` が `seg_idx` を 1 つ進めた直後に呼ぶ。読む区間は `segments[flow.seg_idx - 1]`。
fn flow_container(
    paged: &mut Pager,
    flow: &mut Flow,
    segments: &mut [Segment],
    cx: FlowCx,
    bg_cache: &mut ImageCache,
    key: String,
) -> Arm {
    let segment = &segments[flow.seg_idx - 1];
    let book = cx.book;
    let run = cx.run;
    let vertical = cx.vertical;
    let pitch = cx.pitch;
    let mut group: Vec<&Segment> = vec![segment];
    while flow.seg_idx < segments.len() {
        let next_key = match &segments[flow.seg_idx] {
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
            group.push(&segments[flow.seg_idx]);
            flow.seg_idx += 1;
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
                radius,
                container: Some(tag),
                ..
            } => {
                chapter = *ch;
                container_style = Some(tag.container.clone());
                if tag.new_item || contents.is_empty() {
                    contents.push(BoxContent {
                        grows: false,
                        items: items.clone(),
                        align: *align,
                        image: None,
                        style: tag.item.clone(),
                        background: *background,
                        radius: *radius,
                        radii: tag.item.border_radii,
                        gradient: tag.item.background_gradient.as_deref().cloned(),
                        shadow: tag.item.box_shadow.clone(),
                        transform: None,
                        clip: tag.item.clip_path.clone(),
                        filter: tag.item.filter.clone(),
                        z_index: tag.item.z_index,
                        blend_mode: tag.item.mix_blend_mode,
                        mask: tag.item.mask_gradient.as_deref().cloned(),
                        backdrop_filter: tag.item.backdrop_filter.clone(),
                    });
                } else if let Some(last) = contents.last_mut() {
                    last.items.push(Item::Break(NO_BREAK_OFFSET));
                    last.items.extend(items.iter().cloned());
                }
            }
            Segment::Image {
                image,
                chapter: ch,
                href,
                alt,
                link,
                container: Some(tag),
                ..
            } => {
                chapter = *ch;
                container_style = Some(tag.container.clone());
                contents.push(BoxContent {
                    grows: false,
                    items: Vec::new(),
                    align: TextAlign::Start,
                    image: Some((image.clone(), href.clone(), alt.clone(), link.clone())),
                    style: tag.item.clone(),
                    background: None,
                    radius: tag.item.border_radius,
                    radii: tag.item.border_radii,
                    gradient: tag.item.background_gradient.as_deref().cloned(),
                    shadow: tag.item.box_shadow.clone(),
                    transform: None,
                    clip: tag.item.clip_path.clone(),
                    filter: tag.item.filter.clone(),
                    z_index: tag.item.z_index,
                    blend_mode: tag.item.mix_blend_mode,
                    mask: tag.item.mask_gradient.as_deref().cloned(),
                    backdrop_filter: tag.item.backdrop_filter.clone(),
                });
            }
            _ => {}
        }
    }
    if let Some(container_style) = container_style {
        if paged.page.items.is_empty() {
            paged.page.chapter_index = chapter;
        }
        flow.floats.clear();
        let inline_avail = if vertical { paged.text_h } else { paged.text_w };
        // 寄せ（`justify-content`・`bottom` など）は紙の長さに対して解く。
        let cross_full = if paged.sheet {
            paged.page_len(vertical)
        } else {
            paged
                .frames
                .shortest_cross(run.state, paged.page_name, paged.pages.len())
        };
        if !book.fixed_layout {
            for content in &mut contents {
                let_scroll_box_grow(content, cross_full, vertical);
            }
        }
        let (placements, total_cross) = layout_container(
            &contents,
            &container_style,
            inline_avail,
            cross_full,
            pitch,
            vertical,
            run.shared,
        );
        // 伸ばした箱がページに収まらないときは、flex をやめて、流れの中に組む。
        if placements
            .iter()
            .any(|p| contents[p.idx].grows && p.cross_size > cross_full + 0.5)
        {
            let start = flow.seg_idx - group.len();
            drop(group);
            for segment in &mut segments[start..flow.seg_idx] {
                if let Segment::Text { container, .. } | Segment::Image { container, .. } = segment
                {
                    *container = None;
                }
            }
            flow.seg_idx = start;
            return Arm::Done;
        }
        // Paginate by cross bands: whole box to the next
        // page when it fits there, otherwise split at
        // placement boundaries.
        let mut remaining: Vec<Placement> = placements;
        let mut cross_shift = 0.0f32;
        loop {
            // 紙の版面は 1 枚に全部置く。
            let avail = if paged.sheet {
                PAPER_FLOW
            } else {
                cross_full - flow.cursor
            };
            let band_end = remaining
                .iter()
                .map(|p| p.cross_pos + p.cross_size)
                .fold(0.0, f32::max);
            if !paged.sheet
                && flow.cursor > 0.0
                && band_end - cross_shift > avail + 0.5
                && band_end - cross_shift <= cross_full + 0.5
            {
                break_page!(paged, flow, cx);
                continue;
            }
            let mut here: Vec<Placement> = Vec::new();
            let mut rest: Vec<Placement> = Vec::new();
            for p in remaining {
                if p.cross_pos - cross_shift + p.cross_size <= avail + 0.5 || here.is_empty() {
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
                        paged.geo.width
                            - paged.geo.right
                            - flow.cursor
                            - cross_rel
                            - placement.cross_size,
                        paged.geo.top + placement.inline_pos,
                        placement.cross_size,
                        placement.inline_size,
                    )
                } else {
                    (
                        paged.geo.left + placement.inline_pos,
                        paged.geo.top + flow.cursor + cross_rel,
                        placement.inline_size,
                        placement.cross_size,
                    )
                };
                let placed_from = PlacedFrom::now(&paged.page);
                let item_start = placed_from.items;
                if style_has_box(&content.style) || content.background.is_some() {
                    let (bg, border_img, mask_img) = box_images(&content.style, book, bg_cache);
                    paged.page.items.extend(paint_box(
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
                if let Some((img, href, alt, link)) = content
                    .image
                    .as_ref()
                    .filter(|_| !content.style.visibility_hidden)
                {
                    let (ix, iy, iw2, ih2) = if vertical {
                        (
                            paged.geo.width
                                - paged.geo.right
                                - flow.cursor
                                - cross_rel
                                - placement.cross_size,
                            paged.geo.top + placement.inline_pos,
                            placement.cross_size,
                            placement.inline_size,
                        )
                    } else {
                        (
                            paged.geo.left + placement.inline_pos,
                            paged.geo.top + flow.cursor + cross_rel,
                            placement.inline_size,
                            placement.cross_size,
                        )
                    };
                    paged.page.items.push(DisplayItem::Image(
                        ImagePlacement {
                            rect: Rect {
                                x: ix + if vertical { ce } else { is },
                                y: iy + if vertical { is } else { cs },
                                width: (iw2 - if vertical { cs + ce } else { is + ie }).max(1.0),
                                height: (ih2 - if vertical { is + ie } else { cs + ce }).max(1.0),
                            },
                            image: img.clone(),
                            meta: Some(Box::new(ImageMeta {
                                href: href.clone(),
                                alt: alt.clone(),
                                crop: None,
                                link: link.clone(),
                                rendering: Default::default(),
                                chapter: None,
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
                                clip_center_px: content.style.clip_center_px,
                                filter: content.filter.clone(),
                                blend_mode: content.blend_mode.and_then(BlendKeyword::mode),
                                mask: content.mask.clone(),
                                ..DisplayEffects::default()
                            }
                            .into_arc(),
                            z_index: content.z_index,
                        }
                        .with_image_rendering(content.style.images.rendering()),
                    ));
                }
                let slots = line_slots(&placement.lines, paged.sheet, pitch, 1.0, vertical);
                let rows = fit_rows(&placement.lines, |line| match paged.sheet {
                    true => line_cross_advance(line, pitch, vertical),
                    false => pitch,
                });
                let mut added = 0.0;
                let rows = slots.into_iter().zip(rows);
                for (line, ((at, step), (_, fit))) in placement.lines.iter().zip(rows) {
                    if vertical {
                        let x_center = paged.geo.width
                            - paged.geo.right
                            - flow.cursor
                            - cross_rel
                            - cs
                            - at
                            - step / 2.0;
                        emit_column(
                            &mut paged.page,
                            line,
                            x_center,
                            paged.geo.top + placement.inline_pos + is,
                            step,
                            (placement.inline_size - is - ie).max(10.0),
                        );
                    } else {
                        emit_row(
                            &mut paged.page,
                            line,
                            paged.geo.top + flow.cursor + cross_rel + cs + at + added,
                            paged.geo.left + placement.inline_pos + is,
                            step,
                            fit,
                            (placement.inline_size - is - ie).max(10.0),
                        );
                        added += fit.extra;
                    }
                }
                // Block paint (transform/clip/filter/z)
                // and relative/sticky offset.
                apply_block_paint(
                    &mut paged.page.items[item_start..],
                    &content.style,
                    bx,
                    by,
                    bw,
                    bh,
                );
                stack_links(
                    &mut paged.page.links[placed_from.links..],
                    content.style.z_index,
                );
                if matches!(
                    content.style.position,
                    Position::Relative | Position::Sticky
                ) {
                    let dx = content.style.inset[3]
                        .unwrap_or_else(|| -content.style.inset[1].unwrap_or(0.0));
                    let dy = content.style.inset[0]
                        .unwrap_or_else(|| -content.style.inset[2].unwrap_or(0.0));
                    shift_placed(&mut paged.page, placed_from, dx, dy, content.style.z_index);
                }
            }
            flow.cursor += here_end - cross_shift;
            if rest.is_empty() {
                break;
            }
            cross_shift = here_end;
            remaining = rest;
            break_page!(paged, flow, cx);
        }
        let _ = total_cross;
    }
    Arm::Done
}

/// 流れから外す箱を置く。置けたら `Arm::Done`。置けないときは `Arm::Pass` で、その区間を流れの中に置く。
/// `advance` が `seg_idx` を 1 つ進めた直後に呼ぶ。読む区間は `segments[flow.seg_idx - 1]`。
fn flow_out_of_flow(
    paged: &mut Pager,
    flow: &mut Flow,
    segments: &[Segment],
    cx: FlowCx,
    bg_cache: &mut ImageCache,
    oof: &OutOfFlow,
) -> Arm {
    let book = cx.book;
    let run = cx.run;
    let vertical = cx.vertical;
    let pitch = cx.pitch;
    let settings = cx.run.settings;
    let (end, movable) = out_of_flow_run(segments, flow.seg_idx - 1, oof.elem, paged.sheet);
    // 紙の版面の位置指定の箱は、`body` の余白でなく紙を基準にする。
    let place = PageBox {
        geo: if paged.sheet {
            PageGeometry::compose(settings, vertical, [None; 4])
        } else {
            paged
                .frames
                .placing(run.state, paged.page_name, paged.pages.len())
        },
        text_w: if paged.sheet {
            settings.page_width
        } else {
            paged.text_w
        },
        text_h: if paged.sheet {
            settings.page_height
        } else {
            paged.text_h
        },
        cursor: if paged.sheet {
            flow.cursor + paged.margin
        } else {
            flow.cursor
        },
        body: if paged.sheet { paged.margin } else { 0.0 },
        vertical,
        pitch,
        sheet: (settings.page_width, settings.page_height),
    };
    let group = &segments[flow.seg_idx - 1..end];
    let first_on_page = paged.page.items.is_empty();
    let before = PlacedFrom::now(&paged.page);
    let box_ceiling = run.shared.limits.boxes;
    if paged.sheet && movable && paged.sheet_boxes >= box_ceiling {
        run.state
            .note_cut(LayoutCeiling::PositionedBoxes(box_ceiling));
    }
    let placed = (movable && (!paged.sheet || paged.sheet_boxes < box_ceiling))
        .then(|| {
            lay_out_of_flow(
                &mut paged.page,
                group,
                oof,
                &place,
                book,
                bg_cache,
                run.shared,
                &flow.starts,
            )
        })
        .flatten();
    if let Some((chapter, advance, decor)) = placed {
        paged.sheet_boxes += usize::from(paged.sheet);
        if paged.sheet && paged.pages.is_empty() && !oof.stack.is_empty() {
            paged.placed_boxes.push(PlacedBox {
                items: before.items..paged.page.items.len(),
                links: before.links..paged.page.links.len(),
                decor,
                stack: oof.stack.clone(),
            });
        }
        flow.cursor += advance;
        if first_on_page {
            paged.page.chapter_index = chapter;
        }
        for segment in group {
            if let Segment::Image { char_offset, .. } = segment {
                paged.image_marks.push((paged.pages.len(), *char_offset));
            }
        }
        flow.seg_idx = end;
        return Arm::Done;
    }
    // ページに収まらないか、外せない区間があるので、流れの中に置く。
    flow.flowing_until = end;
    Arm::Pass
}

#[allow(clippy::too_many_arguments)]
fn layout_chapters_inner(
    fs: &mut FontSystem,
    book: &Book,
    run: LayoutRun,
    font_aliases: &FontTable,
    range: &[ChapterText],
    css: &Arc<StyleSheet>,
    mut vertical: bool,
    latin: bool,
) -> Vec<Page> {
    let settings = run.settings;
    let on_sheet = run.shared.paper;
    let (screen_width, screen_height) = run
        .shared
        .viewport
        .unwrap_or((run.geometry.width, run.geometry.height));
    // 紙の版面の `body` の余白。章を読んでから決める。
    let mut margin = 0.0f32;
    let resolve_ctx = ResolveContext {
        root_font_size: settings.font_size,
        rem_font_size: settings.font_size,
        page_width: screen_width,
        page_height: screen_height,
        font_size_cap: run.font_size_cap,
        line_height: if vertical { 1.9 } else { 1.8 },
        root_line_height: if vertical { 1.9 } else { 1.8 },
        abs_scale: settings.font_size / 16.0,
        color_scheme: settings.color_scheme,
        match_work: Some(&run.state.match_work_left),
        media_answers: Some(&run.state.media_answers),
        forced_vertical: (vertical != book.is_vertical()).then_some(vertical),
        setting_vertical: settings.writing_mode.map(|_| vertical),
        unmarked_vertical: book.is_vertical()
            && (vertical == book.is_vertical()
                || !crate::direction::declares_vertical(book.book_css())),
        turned: false,
    };
    let body_path = [ElemRef::new("html"), ElemRef::bare("body")];
    let body_style = css.resolve_path_refs(&[&body_path[0], &body_path[1]], &resolve_ctx);
    let pitch = settings
        .line_pitch
        .unwrap_or_else(|| {
            let normal = match (on_sheet, vertical) {
                (true, _) => NORMAL_LINE_HEIGHT,
                (false, true) => 1.9,
                (false, false) => 1.8,
            };
            let ratio = body_style
                .line_height
                .map_or(normal, |lh| lh.used_ratio(body_style.font_size));
            body_style.font_size * ratio
        })
        .clamp(1.0, run.font_size_cap);
    // 要素の `line-height` に掛ける比。0 は読まない。
    let height_scale = match (settings.line_pitch, settings.line_pitch_mode) {
        (None, _) => 1.0,
        (Some(_), LinePitchMode::Override) => 0.0,
        (Some(_), LinePitchMode::Base) => {
            // `body { font-size: 0 }` は空きを消すための指定で、下限の 1px になる。行の高さの
            // 基準にすると指定のある行が何十倍にもなるので、本文の字の大きさを基準にする。
            let font = if body_style.font_size > 1.0 {
                body_style.font_size
            } else {
                settings.font_size
            };
            let base = body_style
                .line_height
                .map_or(if vertical { 1.9 } else { 1.8 }, |lh| lh.used_ratio(font));
            pitch / (font * base)
        }
    };
    let notes_scale =
        f32::from(settings.line_pitch.is_some() && settings.line_pitch_mode == LinePitchMode::Base);
    let mut frames = PageFrames {
        rules: run.shared.reads_page_selectors().then(|| {
            (
                MarginBase::new(settings, vertical),
                Arc::clone(css),
                ResolveContext {
                    match_work: None,
                    media_answers: None,
                    ..page_rule_context(settings, run.shared, run.state)
                },
            )
        }),
        fallback: run.geometry,
        vertical,
        first_side: settings
            .first_page_side
            .filter(|_| run.shared.reads_page_selectors()),
        starts_document: range.first().is_some_and(|chapter| chapter.starts_document),
        names: PageNames::default(),
        cache: HashMap::new(),
    };
    let rtl = crate::contents::effective_page_progression(book, settings.writing_mode).is_rtl();

    // 字形を増やす余地は、組む章の大きさに比例させる。章の結果は、章の中身と設定と字体だけで決まる。
    let chapter_chars: usize = range
        .iter()
        .map(|c| text_chars(c.xhtml))
        .fold(0, usize::saturating_add);
    // 漢字の代わりの字体は、本の言語、設定の既定の言語、OS の言語の順で決める。
    let han = book.han_form().or_else(|| settings.default_han());
    let mut shaper = Shaper::new(fs)
        .with_size_cap(run.shared.font_size_cap(settings))
        .with_item_limit(run.shared.limits.items)
        .with_run_shared(run.shared)
        .with_own_fonts(font_aliases)
        .with_han(han)
        .with_word_lang(book.word_lang().or_else(|| settings.default_word_lang()))
        .with_generic_families(&settings.generic_families)
        .with_body_family(&settings.font_family)
        .with_latin_family(settings.latin_font_family.as_deref())
        .with_latin(latin)
        .with_chapter_chars(chapter_chars);
    let mut image_cache = ImageCache::new(&run.state.reads, run.shared);
    let mut bg_cache = ImageCache::new(&run.state.reads, run.shared);
    let mut svg_fonts: SvgFontCache = None;
    let mut segments: Vec<Segment> = Vec::new();
    let mut flow_marks = Vec::new();
    // 組版する章のアンカーはブロック解析と同時に得ておき、章内リンクの解決で再利用する。
    let mut anchors_cache: HashMap<usize, Anchors> = HashMap::new();
    // 章ごとのページの地の色。
    let mut roots = None;
    let mut grounds: HashMap<usize, Option<Color>> = HashMap::new();
    // `html`・`body` の背景の画像とグラデーション。紙いっぱいに描く。
    let mut paper_picture: Option<ComputedStyle> = None;
    for (n, chapter) in range.iter().enumerate() {
        if run.shared.cancelled() {
            break;
        }
        let i = chapter.index;
        if n > 0 {
            segments.push(Segment::PageBreak(None, Some(0)));
        }
        let chapter_sheet = chapter
            .css
            .map(|own| run.shared.sheet(book, Source::Chapter(own), settings));
        let active_sheet = chapter_sheet.as_deref().unwrap_or(css);
        if active_sheet.left_out() {
            run.state.rules_left_out.set(true);
        }
        for (name, url) in &active_sheet.data_urls {
            book.data_images.add_named(name, url);
        }
        if run.shared.cancelled() {
            break;
        }
        debug_rss("before parse_blocks");
        let mut relations = active_sheet.selector_relations();
        relations.prev_siblings |= list_numbers::needs_siblings(chapter.xhtml);
        let (blocks, elems, chapter_anchors) = crate::html::parse_blocks_for_screen(
            chapter.xhtml,
            chapter.href,
            relations,
            Some(crate::html::MediaTarget {
                width: resolve_ctx.page_width,
                height: resolve_ctx.page_height,
                color_scheme: resolve_ctx.color_scheme,
            }),
            active_sheet.has_pseudo("before") || active_sheet.has_pseudo("after"),
        );
        anchors_cache.insert(i, Arc::new(chapter_anchors));
        debug_rss("blocks parsed");
        if elems.base.as_deref() == Some(&crate::html::Base::LeftOut) {
            run.state.base_left_out.set(true);
        }
        // 紙の版面の `body` の余白は、章が読むシートと、章の実際の `html`・`body` で決める。
        if on_sheet {
            // 段落が 1 つも無いページでも、`html` と `body` の行はある。
            if let Some(body) = elems.last_with_tag("body") {
                let chain = elems.chain(body).refs();
                paper_picture = (1..=chain.len().min(2)).find_map(|depth| {
                    let st = active_sheet.resolve_path_refs(&chain[..depth], &resolve_ctx);
                    (st.background_image.is_some() || st.background_gradient.is_some()).then(|| {
                        ComputedStyle {
                            background_image: st.background_image.clone(),
                            background_gradient: st.background_gradient.clone(),
                            background_size: st.background_size,
                            background_position: st.background_position,
                            background_repeat: st.background_repeat,
                            ..ComputedStyle::default()
                        }
                    })
                });
                // `body` の余白は、流れの版面だけを内へ寄せる。位置指定の箱は紙を基準に置く。
                // 4 辺がそろわない余白は扱わない。
                let body =
                    active_sheet.resolve_path_refs(&chain[..chain.len().min(2)], &resolve_ctx);
                // ページの向きも、ブラウザと同じく本の綴じ方向でなく `html`・`body` の指定で決める。
                vertical = body
                    .writing_mode
                    .is_some_and(ElementWritingMode::is_vertical);
                frames.vertical = vertical;
                margin = even_margin(&body).map_or(0.0, |side| {
                    side.clamp(0.0, settings.page_width.min(settings.page_height) / 4.0)
                });
                frames.fallback = PageGeometry {
                    width: settings.page_width,
                    height: settings.page_height,
                    top: margin,
                    right: margin,
                    bottom: margin,
                    left: margin,
                };
            }
        }
        if run.shared.cancelled() {
            break;
        }
        grounds.insert(i, page_ground(&blocks, &elems, active_sheet, &resolve_ctx));
        if on_sheet {
            roots = sheet_roots(&blocks, &elems, active_sheet, &resolve_ctx);
        }
        let (first_mark, offset) = (flow_marks.len(), segments.len());
        segments.extend(chapter_segments(
            &mut shaper,
            i,
            blocks,
            &elems,
            book,
            run,
            active_sheet,
            &resolve_ctx,
            font_aliases,
            vertical,
            &mut image_cache,
            &mut svg_fonts,
            &mut frames,
            pitch,
            height_scale,
            &mut flow_marks,
        ));
        #[cfg(test)]
        segment_compare::record(&segments[offset..]);
        for mark in &mut flow_marks[first_mark..] {
            mark.0 += offset;
        }
    }

    // 取り消されたら、後始末をせずに返す（途中の結果は呼んだ側が捨てる）。
    if run.shared.cancelled() {
        return Vec::new();
    }
    debug_rss("segments built");
    // 段組みの区間が 1 つも無ければ、まとめ直さない（区間の列をもう 1 つ作らない）。
    let segments = if segments.iter().any(|segment| {
        matches!(
            segment,
            Segment::Text {
                columns: Some(_),
                ..
            }
        )
    }) {
        merge_multicol_segments(segments, &mut flow_marks)
    } else {
        segments
    };
    debug_rss("segments merged");

    let geo = frames.section(run.state, 0);
    let mut paged = Pager {
        sheet: on_sheet,
        pages: Vec::new(),
        page: Page {
            width: settings.page_width,
            height: settings.page_height,
            content: geo.content_rect(),
            items: Vec::new(),
            links: Vec::new(),
            lines: Vec::new(),
            ligatures: None,
            spread_pages: Vec::new(),
            chapter_index: range.first().map_or(0, |chapter| chapter.index),
            char_start: CharOffset::new(0),
            char_end: CharOffset::new(0),
            vertical,
            lines_reversed: false,
            inline_reversed: false,
            // 章ごとの地の色は、組み終わりに入れる。
            background: settings.background_color,
            lease: None,
            user_fonts: None,
            flow_used: 0.0,
        },
        page_name: 0,
        page_names: Vec::new(),
        blank_pages: Vec::new(),
        image_marks: Vec::new(),
        frames,
        geo,
        text_w: geo.content_width(),
        text_h: geo.content_height(),
        counted_pages: 0,
        finished_items: 0,
        page_ceiling: run.shared.limits.pages,
        item_ceiling: run.shared.limits.items,
        placed_boxes: Vec::new(),
        sheet_boxes: 0,
        margin,
    };
    if let Some(style) = &paper_picture {
        let rect = (0.0, 0.0, settings.page_width, settings.page_height);
        paged.page.items.extend(block_box_items(
            Some(style),
            None,
            rect,
            book,
            &mut bg_cache,
        ));
        for item in &mut paged.page.items {
            *item.z_index_mut() = i32::MIN / 2 + 1;
        }
    }
    let mut flow = Flow {
        cursor: 0.0,
        lines_per_page: 0,
        collapsing: (0.0, margin),
        floats: Vec::new(),
        text_float: None,
        rejected_text_float: None,
        seg_idx: 0,
        released_segments: 0,
        flowing_until: 0,
        kept_measures: HashMap::new(),
        flow_marks,
        next_mark: 0,
        starts: FlowStarts::new(),
        open: [OpenBox { vertical }],
        pitch,
    };
    let first_only = run.shared.first_page_only;
    paged.fit_page(run.state, &mut flow.lines_per_page, vertical, pitch);

    let mut state = FlowState {
        pager: paged,
        flow,
        segments,
        height_scale,
        notes_scale,
        rtl,
        first_only,
    };
    #[cfg(not(test))]
    while advance(&mut state, book, run, &mut bg_cache) {}
    #[cfg(test)]
    flow_advance_tests::drive(&mut state, book, run, &mut bg_cache);
    let FlowState {
        pager: mut paged,
        flow,
        segments,
        ..
    } = state;
    // 紙の版面は 1 ページだけ。
    if paged.pages.is_empty() {
        stack_boxes(&mut paged.page, &paged.placed_boxes);
    }
    // 項目の上限で止まったときは上で控えてある。区間が余る理由には取り消しもあるので、
    // ページが上限に届いているときだけ、ページ数の上限を控える。
    if flow.seg_idx < segments.len() && paged.pages.len() >= paged.page_ceiling && !first_only {
        run.state.note_cut(LayoutCeiling::Pages(paged.page_ceiling));
    }
    if !paged.page.items.is_empty() || paged.pages.is_empty() {
        // 章の最後のページの帯の長さは、読む側が決める。
        paged.page.flow_used = 0.0;
        paged.pages.push(paged.page);
    }
    drop_paint_marks(&mut paged.pages);
    // 章の終わりの空きページは、後に続くものが無いので残さない。
    while paged.pages.len() > 1 && paged.blank_pages.last() == Some(&(paged.pages.len() - 1)) {
        paged.pages.pop();
        paged.blank_pages.pop();
    }
    // 表や位置指定の中の改ページと、最後のページの分も、上限を超えないようにする。
    keep_within_ceilings(
        &mut paged.pages,
        paged.page_ceiling,
        paged.item_ceiling,
        run.state,
    );
    for (at, _) in &mut paged.page_names {
        *at = (*at).min(paged.pages.len());
    }

    // Page char ranges from glyph offsets. A page with no text gets an empty
    // range: at its first block image when it has one, else where the
    // previous page of the chapter ended (0 for the chapter's first page).
    let mut previous_end: Option<(usize, usize)> = None;
    for (index, page) in paged.pages.iter_mut().enumerate() {
        set_char_range(
            page,
            index,
            &mut previous_end,
            &paged.image_marks,
            run.shared.joins_pages(),
        );
    }
    // 空きページは位置から引くページにしないので、次のページの始まりの位置を持たせる。
    for &index in paged.blank_pages.iter().rev() {
        if let Some(at) = paged.pages.get(index + 1).map(|next| next.char_start) {
            paged.pages[index].char_start = at;
            paged.pages[index].char_end = at;
            paged.pages[index].clamp_line_ranges(run.shared.joins_pages());
        }
    }

    // ページごとの余白の位置へ、表示項目と本文の区画を動かす。
    let mut own_frames = Vec::with_capacity(paged.pages.len());
    let (mut name, mut changes) = (0u16, paged.page_names.iter().peekable());
    for (index, page) in paged.pages.iter_mut().enumerate() {
        while let Some(&(_, next)) = changes.next_if(|(at, _)| *at <= index) {
            name = next;
        }
        own_frames.push(move_to_own_margins(
            page,
            index,
            name,
            &mut paged.frames,
            run.state,
            vertical,
        ));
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
            let pages_len_hint = paged.pages.len() as i64;
            let body_run = RunStyle::from_computed(&body_style, settings, font_aliases);
            // 欄外の字も表示項目の上限に入る。入りきらない欄は、丸ごと置かない。
            let mut room = paged.item_ceiling.saturating_sub(
                paged
                    .pages
                    .iter()
                    .map(|page| page.items.len())
                    .sum::<usize>(),
            );
            for (page_no, page) in paged.pages.iter_mut().enumerate() {
                add_margin_boxes(
                    page,
                    MarginBoxes {
                        boxes: &boxes,
                        page_no,
                        pages: pages_len_hint,
                        geo: own_frames[page_no],
                        css,
                        body_style: &body_style,
                        body_run: &body_run,
                        font_size: settings.font_size,
                        item_ceiling: paged.item_ceiling,
                    },
                    &mut room,
                    &mut shaper,
                    run.state,
                );
            }
        }
    }

    if run.shared.cancelled() {
        return Vec::new();
    }
    // 字体が字数より増やす字形の余地を使い切ったら、章に 1 回だけ知らせる（本文は切らない）。
    if shaper.take_glyph_limit_hit() {
        run.state
            .note_cut(LayoutCeiling::GlyphAllowance(shaper.glyph_allowance()));
    }
    if std::mem::take(&mut shaper.math_spent) {
        run.state.note_cut(LayoutCeiling::MathGlyphs);
    }
    run.state.missing_chars.replace(shaper.take_missing());

    // 章の本文は、合字の分け方が位置で違うときだけ読む。
    shaper.keep_ligatures(&mut paged.pages, &mut |chapter| {
        range
            .iter()
            .find(|c| c.index == chapter)
            .map(|c| crate::html::plain_text_of_markup(c.xhtml, c.href))
    });

    // 位置の調整がすべて済んでから、`transform` のある字と画像のリンクの矩形を、
    // 変形した 4 隅を囲む矩形にする。
    for page in &mut paged.pages {
        cover_links(page);
    }

    // Resolve in-book link targets to chapter + char offset.
    if paged.pages.iter().any(|p| !p.links.is_empty()) {
        let mut href_to_chapter: HashMap<&str, usize> = HashMap::with_capacity(book.chapter_len());
        for c in book.chapters() {
            href_to_chapter.entry(c.href()).or_insert(c.index());
        }
        for page in &mut paged.pages {
            if !resolve_links(page, book, &href_to_chapter, &mut anchors_cache, run) {
                return Vec::new();
            }
        }
    }
    for page in &mut paged.pages {
        // 利用者が背景色を選んでいれば、本の色より先。
        page.background = settings
            .background_color
            .or_else(|| grounds.get(&page.chapter_index).copied().flatten());
        shrink_page(page);
    }
    paged.pages.shrink_to_fit();
    #[cfg(feature = "svg")]
    open_svg_pictures(&mut paged.pages, &image_cache.opened);
    settle_centers(&mut paged.pages);
    if let Some(roots) = &roots {
        transform_sheet(&mut paged.pages, settings, roots);
    }
    paged.pages
}

/// ページの字の範囲を、グリフの位置から求める。`previous_end` は章の前のページの終わりで、字の無い
/// ページは、最初の画像の位置か、前のページの終わり（章の最初のページは 0）の空の範囲にする。
fn set_char_range(
    page: &mut Page,
    index: usize,
    previous_end: &mut Option<(usize, usize)>,
    image_marks: &[(usize, usize)],
    joins_pages: bool,
) {
    let mut range: Option<(usize, usize)> = None;
    for item in &page.items {
        if let DisplayItem::Glyph(g) = item {
            if g.annotation() {
                continue;
            }
            let end = g.char_offset as usize + g.char_len as usize;
            range = Some(match range {
                None => (g.char_offset as usize, end),
                Some((lo, hi)) => (lo.min(g.char_offset as usize), hi.max(end)),
            });
        }
    }
    let after = match *previous_end {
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
    page.clamp_line_ranges(joins_pages);
    *previous_end = Some((page.chapter_index, hi));
}

/// 区間の余白で置いた表示項目と本文の区画を、ページの余白の位置へ動かす。そのページの余白を返す。
fn move_to_own_margins(
    page: &mut Page,
    index: usize,
    name: u16,
    frames: &mut PageFrames,
    state: &RunState,
    vertical: bool,
) -> PageGeometry {
    let section = frames.section(state, name);
    let own = frames.page(state, name, index);
    let dx = if vertical {
        section.right - own.right
    } else {
        own.left - section.left
    };
    let dy = own.top - section.top;
    if dx != 0.0 || dy != 0.0 {
        page.translate(dx, dy);
    }
    page.content = own.content_rect();
    own
}

/// 1 ページの欄外の字を組むのに使う値。
struct MarginBoxes<'a> {
    boxes: &'a [(String, String)],
    page_no: usize,
    /// `counter(pages)` の値。
    pages: i64,
    geo: PageGeometry,
    css: &'a StyleSheet,
    body_style: &'a ComputedStyle,
    body_run: &'a RunStyle,
    font_size: f32,
    item_ceiling: usize,
}

/// `@page` の欄外の字をページに足す。`room` は章に残る表示項目の数。
fn add_margin_boxes(
    page: &mut Page,
    margin: MarginBoxes,
    room: &mut usize,
    shaper: &mut Shaper,
    state: &RunState,
) {
    for (name, content) in margin.boxes {
        let mut counters: HashMap<String, Vec<i64>> = HashMap::new();
        counters.insert("page".to_string(), vec![margin.page_no as i64 + 1]);
        counters.insert("pages".to_string(), vec![margin.pages]);
        let text = generated_content(
            content,
            None,
            &counters,
            margin.css,
            margin.body_style,
            Quotes { open: &mut 0, q: 0 },
            None,
        );
        if text.trim().is_empty() {
            continue;
        }
        let size = margin.font_size * 0.7;
        let glyphs = shaper.shape(&text, size, false, margin.body_run, 0);
        let Some(rest) = room.checked_sub(glyphs.len()) else {
            state.note_cut(LayoutCeiling::DisplayItems(margin.item_ceiling));
            continue;
        };
        *room = rest;
        let width: f32 = glyphs.iter().map(|g| g.advance).sum();
        let geo = margin.geo;
        let x = if name.contains("left") {
            geo.left
        } else if name.contains("right") {
            geo.width - geo.right - width
        } else {
            (geo.width + (geo.left - geo.right) - width) / 2.0
        };
        let y = if name.starts_with("bottom") {
            geo.height - geo.bottom * 0.7
        } else {
            geo.top * 0.3
        };
        let mut gx = x;
        for g in &glyphs {
            let mut item = placement(g, gx, y, g.advance, size, false);
            if let DisplayItem::Glyph(gp) = &mut item {
                gp.kind = crate::display::GlyphKind::Annotation;
                // ページの欄外の字は、ページの本文の初めにあって字を持たない。
                gp.char_offset = u32::try_from(page.char_start.get()).unwrap_or(u32::MAX);
                gp.char_len = 0;
            }
            page.items.push(item);
            gx += g.advance;
        }
    }
}

/// `transform` のある字と画像のリンクの矩形を、変形した 4 隅を囲む矩形にする。
fn cover_links(page: &mut Page) {
    cover_transformed_glyphs(page);
    // リンクの中の画像には、描く矩形の `LinkArea` を作る。文字のリンクより後に
    // 足して、重なる所は画像のリンクを先に当てる。
    for item in &page.items {
        let DisplayItem::Image(image) = item else {
            continue;
        };
        let Some(href) = image.meta.as_ref().and_then(|m| m.link.as_ref()) else {
            continue;
        };
        if image.rect.width > 0.0 && image.rect.height > 0.0 {
            page.links.push(LinkArea {
                glyphs: 0..0,
                z_index: item.z_index(),
                rect: transformed_bounds(image.rect, item.effects().transform),
                target: LinkTarget::External { href: href.clone() },
            });
        }
    }
}

/// 本の中を指すリンクを、章と字の位置にする。取り消されたときは `false`。
fn resolve_links(
    page: &mut Page,
    book: &Book,
    href_to_chapter: &HashMap<&str, usize>,
    anchors_cache: &mut HashMap<usize, Anchors>,
    run: LayoutRun,
) -> bool {
    for link in &mut page.links {
        let href = match &link.target {
            LinkTarget::Internal { href, .. } | LinkTarget::External { href } => href.clone(),
        };
        let (path, fragment) = match href.split_once('#') {
            Some((p, f)) => (p, Some(f)),
            None => (&*href, None),
        };
        // 錨を解くと相手の章を読むので、リンクごとに確かめる。
        if run.shared.cancelled() {
            return false;
        }
        if let Some(&ci) = href_to_chapter.get(path) {
            let char_offset = match fragment {
                Some(frag) => anchors_cache
                    .entry(ci)
                    .or_insert_with(|| {
                        let read = || {
                            let chapter = book.chapter(ci)?;
                            let xhtml = chapter.xhtml_str().map(Some);
                            Some((run.state.reads.borrow_mut().take(xhtml)?, chapter.href()))
                        };
                        match &run.shared.anchors {
                            Some(table) => table.anchors(ci, read),
                            None => read().map(|(xhtml, href)| {
                                Arc::new(crate::html::parse_chapter_anchors(xhtml, href))
                            }),
                        }
                        .unwrap_or_default()
                    })
                    .get(frag)
                    .copied()
                    .map(CharOffset::new),
                None => Some(CharOffset::new(0)),
            };
            link.target = LinkTarget::Internal {
                href: href.clone(),
                chapter_index: ci,
                char_offset,
            };
        }
    }
    true
}

/// 返すページの余った容量は、すべての加工が終わったこの 1 回で詰める。
/// `push_page` の中で詰めると、後から前のページへ背景の四角を差し込む
/// ときに、詰めた直後の配列が倍の容量に伸びて、かえって余りが増える。
fn shrink_page(page: &mut Page) {
    page.items.shrink_to_fit();
    page.links.shrink_to_fit();
    page.lines.shrink_to_fit();
}

#[cfg(test)]
mod flow_advance_tests {
    use super::*;
    use std::cell::RefCell;

    /// [`advance`] の 1 回ぶんの前後。
    #[derive(Clone, Copy, Debug)]
    struct Step {
        more: bool,
        pages: (usize, usize),
        segments: (usize, usize),
    }

    thread_local! {
        static STEPS: RefCell<Option<Vec<Step>>> = const { RefCell::new(None) };
    }

    fn step(state: &mut FlowState, book: &Book, run: LayoutRun, bg_cache: &mut ImageCache) -> Step {
        let before = (state.pager.pages.len(), state.flow.seg_idx);
        let more = advance(state, book, run, bg_cache);
        Step {
            more,
            pages: (before.0, state.pager.pages.len()),
            segments: (before.1, state.flow.seg_idx),
        }
    }

    /// 組版と同じように `false` まで進める。控えているときは、その後にもう 1 回呼んで控える。
    pub(super) fn drive(
        state: &mut FlowState,
        book: &Book,
        run: LayoutRun,
        bg_cache: &mut ImageCache,
    ) {
        loop {
            let done = step(state, book, run, bg_cache);
            STEPS.with_borrow_mut(|steps| {
                if let Some(steps) = steps {
                    steps.push(done);
                }
            });
            if !done.more {
                break;
            }
        }
        if STEPS.with_borrow(Option::is_some) {
            let again = step(state, book, run, bg_cache);
            STEPS.with_borrow_mut(|steps| steps.as_mut().expect("recording").push(again));
        }
    }

    struct Laid {
        outcome: LayoutOutcome,
        /// `false` を返すまでの呼び出し。
        steps: Vec<Step>,
        /// `false` の後にもう 1 回呼んだ分。組む前に取り消されたときは無い。
        again: Option<Step>,
        checks: usize,
    }

    fn lay(body: &str, css: &str, first_page_only: bool, cancel_at: usize) -> Laid {
        let mut book = super::element_language_tests::book_of(body);
        book.css = css.to_string();
        let mut fs = FontSystem::new();
        fs.db_mut()
            .load_font_data(include_bytes!("../tests/fonts/HayateTestSerif.ttf").to_vec());
        let settings = LayoutSettings {
            page_width: 200.0,
            page_height: 200.0,
            margin: Some(0.0),
            font_size: 20.0,
            default_language: Some("en".to_string()),
            ..LayoutSettings::default()
        };
        let trip = Arc::new(CancelTrip {
            at: cancel_at,
            checks: Default::default(),
        });
        set_test_cancel_trip(Some(trip.clone()));
        let token = crate::CancelToken::new();
        let mut shared = RunShared::for_call(Some(&token), Default::default());
        set_test_cancel_trip(None);
        shared.first_page_only = first_page_only;
        STEPS.set(Some(Vec::new()));
        let latin = crate::latin_book::is_latin(&book, &settings);
        let outcome = layout_chapter_of(
            &mut fs,
            &book,
            0,
            &settings,
            &FontTable::new(Vec::new()),
            latin,
            &shared,
        );
        let mut steps = STEPS.take().expect("recording");
        let again = steps.pop();
        Laid {
            outcome,
            steps,
            again,
            checks: trip.checks.load(std::sync::atomic::Ordering::Relaxed),
        }
    }

    fn paragraphs(n: usize) -> String {
        "<p>one two three four five six seven</p>".repeat(n)
    }

    fn long_table() -> String {
        format!("<table>{}</table>", "<tr><td>one</td></tr>".repeat(60))
    }

    const COLUMNS: &str = "div { column-count: 2 }";

    /// 最後の 1 回だけが `false` で、その後は何も進まない。
    fn check_ends(laid: &Laid) {
        let (last, earlier) = laid.steps.split_last().expect("at least one call");
        assert!(!last.more, "{:?}", laid.steps);
        for step in earlier {
            assert!(step.more, "{:?}", laid.steps);
            assert!(step.pages.1 > step.pages.0, "{:?}", laid.steps);
            assert!(step.segments.1 > step.segments.0, "{:?}", laid.steps);
        }
        let again = laid.again.expect("one more call");
        assert!(!again.more, "{again:?}");
        assert_eq!(again.pages.0, again.pages.1, "{again:?}");
        assert_eq!(again.segments.0, again.segments.1, "{again:?}");
    }

    #[test]
    fn each_advance_that_returns_true_has_finished_a_page() {
        let laid = lay(&paragraphs(20), "", false, usize::MAX);
        check_ends(&laid);
        assert!(laid.steps.len() > 3, "{:?}", laid.steps);
    }

    #[test]
    fn advance_does_not_return_in_the_middle_of_a_segment() {
        let long = format!("<p>{}</p><p>end</p>", "word ".repeat(200));
        let laid = lay(&long, "", false, usize::MAX);
        check_ends(&laid);
        let first = laid.steps[0];
        assert!(first.pages.1 - first.pages.0 >= 2, "{:?}", laid.steps);
    }

    /// 落とすとページの上限の指定を外す。
    struct PageCeiling;

    impl PageCeiling {
        fn set(pages: usize) -> Self {
            TEST_PAGE_CEILING.set(Some(pages));
            Self
        }
    }

    impl Drop for PageCeiling {
        fn drop(&mut self) {
            TEST_PAGE_CEILING.set(None);
        }
    }

    #[test]
    fn advance_stays_stopped_at_the_page_ceiling() {
        let _ceiling = PageCeiling::set(2);
        for body in [paragraphs(20), long_table()] {
            let laid = lay(&body, "", false, usize::MAX);
            check_ends(&laid);
            assert_eq!(laid.outcome.pages.len(), 2);
            assert_eq!(laid.outcome.cut, Some(LayoutCeiling::Pages(2)));
        }
    }

    #[test]
    fn advance_stays_stopped_after_the_first_page() {
        let columns = format!("<div>{}</div>", paragraphs(20));
        // 表は 1 区間で全部のページを作る（呼ぶ側が最初のページだけを使う）。段組みは 1 ページで止まる。
        for (body, css, one_page) in [(long_table(), "", false), (columns, COLUMNS, true)] {
            let laid = lay(&body, css, true, usize::MAX);
            check_ends(&laid);
            assert_eq!(laid.outcome.pages.len() == 1, one_page);
            assert_eq!(laid.outcome.cut, None);
        }
    }

    #[test]
    fn a_cancelled_layout_does_not_report_the_page_ceiling() {
        let columns = format!(
            "<div style=\"writing-mode: vertical-rl\">{}</div>{}",
            paragraphs(10),
            paragraphs(20)
        );
        let css = "body { writing-mode: vertical-rl } div { column-count: 2 }";
        let all = lay(&columns, css, false, usize::MAX);
        assert!(!all.outcome.pages.is_empty());
        for at in 1..=all.checks {
            let laid = lay(&columns, css, false, at);
            assert!(laid.outcome.pages.is_empty(), "cancelled at check {at}");
            assert_eq!(laid.outcome.cut, None, "cancelled at check {at}");
        }
    }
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
            declared: Vec::new(),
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
            let aliases = FontTable::new(aliases);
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
        let aliases = FontTable::new(vec![
            alias(400, 400, false, "Sans Regular"),
            alias(700, 700, false, "Sans Bold"),
            alias(400, 400, true, "Sans Italic"),
            alias(700, 700, true, "Sans Bold Italic"),
        ]);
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
        let variable = FontTable::new(vec![alias(100, 900, false, "Sans Variable")]);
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
            floor: min,
            comfort: min,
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

    /// 式の列は、表が本文に入るうちは縮めない。入らないときは、字の列に読める幅を残して、
    /// 入らない分だけ縮める。
    #[test]
    fn a_formula_column_shrinks_only_when_the_table_does_not_fit() {
        let formula = |full: f32| ColumnSpec {
            floor: full * 0.3,
            ..spec(full, full, None)
        };
        let text = ColumnSpec {
            comfort: 80.0,
            ..spec(20.0, 1000.0, None)
        };
        let widths = allocate_columns(&[formula(400.0), text], 500.0);
        assert_eq!(widths, vec![400.0, 100.0]);
        let widths = allocate_columns(&[formula(800.0), text], 500.0);
        assert_eq!(widths, vec![420.0, 80.0]);
        let widths = allocate_columns(&[formula(3000.0), text], 500.0);
        assert!(widths.iter().sum::<f32>() <= 500.01 && widths[0] < 500.0);
        // 少し足りないだけなら、字の列は読める幅から少しずつ狭くなる。
        let wide = |full: f32| ColumnSpec {
            floor: full * 0.3,
            ..formula(full)
        };
        let widths = allocate_columns(&[wide(1400.0), text], 490.0);
        assert!(
            (widths[0] - 420.0).abs() < 0.01 && widths[1] > 60.0 && widths[1] < 80.0,
            "{widths:?}"
        );
    }

    fn cell_of(items: Vec<Item>) -> TableCell {
        TableCell {
            items,
            spec: Arc::new(table::CellSpec::plain()),
        }
    }

    /// `text` を、行の頭の 1 つ分として整形する。`anywhere` なら、どこでも折り返せる字にする。
    fn shaped(text: &str, anywhere: bool, lang: Option<hyphenate::WordLang>) -> Vec<Item> {
        let mut fs = FontSystem::new();
        fs.db_mut()
            .load_font_data(include_bytes!("../tests/fonts/HayateTestSerif.ttf").to_vec());
        let mut shaper = Shaper::new(&mut fs);
        let mut style = RunStyle::from_computed(
            &ComputedStyle::default(),
            &LayoutSettings::default(),
            &Default::default(),
        );
        let shape = std::sync::Arc::make_mut(&mut style.shape);
        shape.word_lang = lang;
        let mut items = Vec::new();
        push_horizontal_text(&mut shaper, text, 20.0, &style, 0, &mut items);
        if anywhere {
            for item in &mut items {
                item.for_each_glyph_mut(|g| g.wrap = WordWrap::Anywhere);
            }
        }
        items
    }

    /// `anywhere` でも分けないまとまりは、欄の最小の幅にまとめて数える。
    #[test]
    fn an_unbreakable_cluster_is_counted_whole_in_the_narrowest_column() {
        let mut items = shaped("ああああ", true, None);
        for item in items.iter_mut().skip(1).take(2) {
            item.first_glyph_mut().unwrap().flags.set_held();
        }
        let want: f32 = items.iter().take(3).map(Item::advance).sum();
        assert_eq!(cell_min_content_len(&cell_of(items), f32::INFINITY).0, want);
    }

    /// 分ける位置と `/` の両方がある語は、どちらでも割れるものとして最小の幅を数える。
    #[cfg(feature = "hyphenation-en")]
    #[test]
    fn a_word_with_points_and_slashes_is_cut_at_both() {
        let lang = Some(hyphenate::WordLang::ENGLISH);
        let word = shaped("and/or-extraordinary", false, lang);
        let narrowest = cell_min_content_len(&cell_of(word), f32::INFINITY).0;
        let head: f32 = shaped("and/or-", false, None)
            .iter()
            .map(Item::advance)
            .sum();
        assert!(narrowest < head, "{narrowest} {head}");
    }

    /// 試験用の字体の x の高さを、表の単位で書き換えた物。
    fn serif_with_x_height(height: i16) -> Vec<u8> {
        let mut data = include_bytes!("../tests/fonts/HayateTestSerif.ttf").to_vec();
        let word = |d: &[u8], at: usize| u32::from_be_bytes(d[at..at + 4].try_into().unwrap());
        let tables = usize::from(u16::from_be_bytes([data[4], data[5]]));
        let os2 = (0..tables)
            .map(|i| 12 + 16 * i)
            .find(|&at| &data[at..at + 4] == b"OS/2")
            .map(|at| word(&data, at + 8) as usize)
            .unwrap();
        data[os2 + 86..os2 + 88].copy_from_slice(&height.to_be_bytes());
        data
    }

    /// `font-size-adjust` を指定した 20px の「x」の、字の大きさ。
    fn adjusted_size(font: &[u8], value: &str, cap: f32) -> f32 {
        let mut db = fontdb::Database::new();
        db.load_font_data(font.to_vec());
        let family = db.faces().next().unwrap().families[0].0.clone();
        let mut fs = FontSystem::new_with_locale_and_db("en-US".to_string(), db);
        let mut computed = ComputedStyle {
            font_family: Some(family),
            ..ComputedStyle::default()
        };
        computed.font_size_adjust = SizeAdjust::parse(value).unwrap();
        let style =
            RunStyle::from_computed(&computed, &LayoutSettings::default(), &Default::default());
        let mut shaper = Shaper::new(&mut fs).with_size_cap(cap);
        let mut items = Vec::new();
        push_horizontal_text(&mut shaper, "x", 20.0, &style, 0, &mut items);
        items[0].first_glyph_mut().unwrap().font_size
    }

    #[test]
    fn font_size_adjust_stays_within_the_font_size_range() {
        let serif = include_bytes!("../tests/fonts/HayateTestSerif.ttf");
        assert_eq!(adjusted_size(serif, "60", 100.0), 100.0);
        assert_eq!(adjusted_size(serif, "0", 100.0), 1.0);
        // x の高さが 1 単位の字体は、量れない面としてそのままにする。
        assert_eq!(adjusted_size(&serif_with_x_height(1), "0.5", 100.0), 20.0);
    }

    #[test]
    fn a_font_without_an_x_height_is_measured_by_the_box_of_x() {
        let font = serif_with_x_height(0);
        let size = adjusted_size(&font, "0.5", 100.0);
        // 「x」の囲みは表の x の高さ（2048 単位の 1108）に近い。
        let expected = 20.0 * 0.5 / (1108.0 / 2048.0);
        assert!(
            (size - expected).abs() < 1.5 && size != 20.0,
            "{size} {expected}"
        );
    }

    #[test]
    fn font_size_adjust_scales_each_glyph_by_its_face() {
        let data = include_bytes!("../tests/fonts/HayateTestSerif.ttf");
        let mut db = fontdb::Database::new();
        db.load_font_data(data.to_vec());
        let family = db.faces().next().unwrap().families[0].0.clone();
        let mut fs = FontSystem::new_with_locale_and_db("en-US".to_string(), db);
        let font = swash::FontRef::from_index(data, 0).unwrap();
        let metrics = font.metrics(&[]);
        let units = f32::from(metrics.units_per_em);
        let cap = metrics.cap_height / units;
        let ch = font
            .glyph_metrics(&[])
            .advance_width(font.charmap().map('0'))
            / units;
        assert!(cap > 0.0 && ch > 0.0, "{cap} {ch}");

        let mut sizes = |value: &str| -> (f32, f32) {
            let mut computed = ComputedStyle {
                font_family: Some(family.clone()),
                ..ComputedStyle::default()
            };
            computed.font_size_adjust = SizeAdjust::parse(value).unwrap();
            let style =
                RunStyle::from_computed(&computed, &LayoutSettings::default(), &Default::default());
            let mut shaper = Shaper::new(&mut fs);
            let mut items = Vec::new();
            push_horizontal_text(&mut shaper, "x", 20.0, &style, 0, &mut items);
            let g = items[0].first_glyph_mut().unwrap();
            (g.font_size, g.advance)
        };
        let (plain, advance) = sizes("none");
        assert_eq!(plain, 20.0);
        let (size, wide) = sizes("cap-height 0.5");
        let factor = 0.5 / cap;
        assert!((size - 20.0 * factor).abs() < 0.05, "{size} {cap}");
        assert!((wide - advance * factor).abs() < 0.05);
        let (size, _) = sizes("ch-width 1");
        assert!((size - 20.0 / ch).abs() < 0.05, "{size} {ch}");
        // 字体が 1 つだけなら、`from-font` は大きさを変えない。
        let (size, _) = sizes("cap-height from-font");
        assert!((size - 20.0).abs() < 0.05, "{size}");
    }

    #[test]
    fn a_joined_opening_bracket_keeps_the_next_glyph() {
        let mut fs = FontSystem::new();
        fs.db_mut()
            .load_font_data(include_bytes!("../tests/fonts/HayateTestSerif.ttf").to_vec());
        let mut shaper = Shaper::new(&mut fs);
        let style = RunStyle::from_computed(
            &ComputedStyle::default(),
            &LayoutSettings::default(),
            &Default::default(),
        );
        let mut items = Vec::new();
        push_horizontal_text(&mut shaper, "あ「い", 20.0, &style, 0, &mut items);
        items.retain(|i| matches!(i, Item::Glyph(_)));
        items[1].first_glyph_mut().unwrap().joined = true;
        let want: f32 = items.iter().map(Item::advance).sum();
        let cell = TableCell {
            items,
            spec: Arc::new(CellSpec::plain()),
        };
        assert_eq!(cell_min_content_len(&cell, f32::INFINITY).0, want);
    }

    #[test]
    fn the_hyphen_of_a_split_word_is_counted_with_the_end_inset() {
        let mut fs = FontSystem::new();
        fs.db_mut()
            .load_font_data(include_bytes!("../tests/fonts/HayateTestSerif.ttf").to_vec());
        let mut shaper = Shaper::new(&mut fs);
        let style = RunStyle::from_computed(
            &ComputedStyle::default(),
            &LayoutSettings::default(),
            &Default::default(),
        );
        let mut items = Vec::new();
        push_horizontal_text(&mut shaper, "あい", 20.0, &style, 0, &mut items);
        items.retain(|i| matches!(i, Item::Glyph(_)));
        let hyphen = items[0].first_glyph_mut().unwrap().clone();
        let want = items[0].advance() + hyphen.advance + 10.0;
        items.insert(
            1,
            Item::Hyphen {
                glyph: hyphen,
                active: false,
            },
        );
        items.insert(0, Item::EndInset(10.0));
        let cell = TableCell {
            items,
            spec: Arc::new(table::CellSpec::plain()),
        };
        assert_eq!(cell_min_content_len(&cell, f32::INFINITY).0, want);
    }

    #[test]
    fn an_invisible_character_does_not_part_an_opening_bracket() {
        let mut fs = FontSystem::new();
        fs.db_mut()
            .load_font_data(include_bytes!("../tests/fonts/HayateTestSerif.ttf").to_vec());
        let mut shaper = Shaper::new(&mut fs);
        let style = RunStyle::from_computed(
            &ComputedStyle::default(),
            &LayoutSettings::default(),
            &Default::default(),
        );
        let mut items = Vec::new();
        push_horizontal_text(&mut shaper, "「\u{200e}い", 20.0, &style, 0, &mut items);
        items.retain(|i| matches!(i, Item::Glyph(_)));
        assert_eq!(items.len(), 3);
        let want: f32 = items.iter().map(Item::advance).sum();
        let cell = TableCell {
            items,
            spec: Arc::new(CellSpec::plain()),
        };
        assert_eq!(cell_min_content_len(&cell, f32::INFINITY).0, want);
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
        let run = RunStyle::from_computed(&style, &LayoutSettings::default(), &Default::default());
        assert_eq!(run.shape.weight, 650);
        assert_eq!(run.shape.font_stretch, 75.0);
        assert!(run.shape.italic);
    }
}

#[cfg(test)]
mod hyphen_tests {
    use super::*;

    /// 切れ目に `-` を入れて返す。`parts` は、語を組んだ項目の並び。
    fn split(text: &str, word_lang: Option<hyphenate::WordLang>) -> String {
        split_in(FamilyChoice::Body, text, word_lang)
    }

    fn split_in(
        family: FamilyChoice,
        text: &str,
        word_lang: Option<hyphenate::WordLang>,
    ) -> String {
        let mut fs = FontSystem::new();
        for font in [
            &include_bytes!("../tests/fonts/HayateTestSerif.ttf")[..],
            include_bytes!("../tests/fonts/HayateTestLigatures.ttf"),
        ] {
            fs.db_mut().load_font_data(font.to_vec());
        }
        let mut shaper = Shaper::new(&mut fs);
        let mut style = RunStyle::from_computed(
            &ComputedStyle::default(),
            &LayoutSettings::default(),
            &Default::default(),
        );
        let shape = std::sync::Arc::make_mut(&mut style.shape);
        shape.word_lang = word_lang;
        shape.family = family;
        let mut items = Vec::new();
        push_horizontal_text(&mut shaper, text, 40.0, &style, 0, &mut items);
        split_all_words(&mut items);
        items
            .iter()
            .map(|item| match item {
                Item::Sideways(glyphs, _) => glyphs.iter().map(|g| g.ch).collect(),
                Item::Glyph(g) => g.ch.to_string(),
                Item::Hyphen { .. } => "-".to_string(),
                _ => String::new(),
            })
            .collect()
    }

    /// 欧文の本を幅 `width` で組み、行（下端が同じ字）ごとの字と、本文の右端を超えた字の有無を返す。
    fn english_lines(xhtml: &str, width: f32) -> (Vec<String>, bool) {
        let mut fs = FontSystem::new();
        fs.db_mut()
            .load_font_data(include_bytes!("../tests/fonts/HayateTestSerif.ttf").to_vec());
        let book = super::element_language_tests::book_of(xhtml);
        let settings = LayoutSettings {
            page_width: width,
            page_height: 4000.0,
            margin: Some(0.0),
            font_size: 20.0,
            writing_mode: Some(WritingMode::Horizontal),
            default_language: Some("en".to_string()),
            ..LayoutSettings::default()
        };
        let outcome = layout_chapter(&mut fs, &book, 0, &settings, &[]);
        let mut rows: std::collections::BTreeMap<i64, Vec<(f32, char)>> = Default::default();
        let mut overflow = false;
        for page in &outcome.pages {
            for item in &page.items {
                let DisplayItem::Glyph(g) = item else {
                    continue;
                };
                // 浮きの箱の字（`0`）は、段落の字ではない。
                if g.ch != '0' {
                    overflow |= g.x + g.cell_w > width + 0.5;
                    // small-caps の小さい字も同じ行になるように、下端でまとめる。
                    rows.entry(((g.y + g.cell_h) * 4.0).round() as i64)
                        .or_default()
                        .push((g.x, g.ch));
                }
            }
        }
        let lines = rows
            .into_values()
            .map(|mut row| {
                row.sort_by(|a, b| a.0.total_cmp(&b.0));
                row.into_iter().map(|(_, c)| c).collect()
            })
            .collect();
        (lines, overflow)
    }

    /// 行の並びをつないだ字が、本文の字の並びから空白とハイフンを除いたものと同じ。
    fn assert_keeps_text(lines: &[String], text: &str, width: f32) {
        let strip = |s: &str| -> String {
            s.chars()
                .filter(|c| !c.is_whitespace() && !matches!(c, '-' | '\u{2010}'))
                .collect()
        };
        assert_eq!(
            strip(&lines.concat()),
            strip(text),
            "width {width} {lines:?}"
        );
    }

    #[cfg(feature = "hyphenation-en")]
    #[test]
    fn a_split_word_stays_in_order_when_the_next_line_is_narrower() {
        // 2 行目から狭くなる段落と、浮きの横の段落。語は要素で分かれている。
        let word = "incompre<em>hensibili</em>ties";
        let styles = [
            "text-indent:-5em;padding-left:5em",
            "text-indent:-9em;padding-left:9em",
        ];
        for width in (240..520).step_by(7) {
            let width = width as f32;
            for style in styles {
                let (lines, overflow) = english_lines(
                    &format!(r#"<p style="{style}">of the {word} and {word} of</p>"#),
                    width,
                );
                assert_keeps_text(
                    &lines,
                    "oftheincomprehensibilitiesandincomprehensibilitiesof",
                    width,
                );
                assert!(!overflow, "width {width} {lines:?}");
            }
            let (lines, overflow) = english_lines(
                &format!(
                    r#"<div style="float:right;width:100px;height:60px">0</div><p>of the {word} and {word} of {word}</p>"#
                ),
                width,
            );
            assert_keeps_text(
                &lines,
                &format!("ofthe{0}and{0}of{0}", "incomprehensibilities"),
                width,
            );
            assert!(!overflow, "width {width} {lines:?}");
        }
    }

    #[test]
    fn punctuation_after_a_split_point_follows_a_word_longer_than_the_line() {
        for width in (60..240).step_by(3) {
            let width = width as f32;
            for (markup, text) in [
                ("incomprehensibilities, of", "incomprehensibilities,of"),
                (
                    "(incompre<b>hensibilities</b>).",
                    "(incomprehensibilities).",
                ),
                (
                    "hyphen<i>ation</i>; hyphenation!",
                    "hyphenation;hyphenation!",
                ),
            ] {
                let (lines, _) = english_lines(&format!("<p>{markup}</p>"), width);
                assert_keeps_text(&lines, text, width);
                // 句読点と閉じ括弧は、行の頭に置かない。
                assert!(
                    lines
                        .iter()
                        .all(|l| !l.starts_with([',', '.', ';', '!', ')'])),
                    "width {width} {lines:?}"
                );
            }
        }
    }

    #[cfg(feature = "hyphenation-en")]
    #[test]
    fn an_earlier_part_of_a_word_split_across_elements_still_breaks() {
        // 後ろの部分の切れ目がどれも収まらないときは、前の部分の切れ目で分ける。
        let (lines, _) = english_lines("<p>through the extra<em>ordinary!</em></p>", 120.0);
        let (whole, _) = english_lines("<p>through the extraordinary!</p>", 120.0);
        assert_eq!(lines, whole);
    }

    #[cfg(feature = "hyphenation-en")]
    #[test]
    fn a_word_in_pieces_breaks_where_the_whole_word_breaks() {
        // 要素の境・small-caps・頭の 1 字の要素で分かれた語も、語全体を辞書で引く。
        let chars: Vec<char> = "incomprehensibilities".chars().collect();
        let points = word_points(
            &chars,
            Some(hyphenate::WordLang::ENGLISH),
            &Default::default(),
            (5, 2, 3),
        );
        let whole: Vec<Vec<String>> = (60..400)
            .step_by(10)
            .map(|w| english_lines("<p>one incomprehensibilities two</p>", w as f32).0)
            .collect();
        for body in [
            "<p>one incompre<em>hensibili</em>ties two</p>",
            "<p>one <span>i</span>ncomprehensibilities two</p>",
            "<p>one in<span>com</span>pre<span>hen</span>sibilities two</p>",
            "<p>one <span style=\"font-variant: small-caps\">Incomprehensibilities</span> two</p>",
        ] {
            for (i, w) in (60..400).step_by(10).enumerate() {
                let got = english_lines(body, w as f32).0;
                let lower: Vec<String> = got.iter().map(|l| l.to_lowercase()).collect();
                // small-caps は字の幅が変わるので、行の位置ではなく切れ目の集まりを比べる。
                if body.contains("small-caps") {
                    // small-caps は字の幅が変わるので、行の位置ではなく切れ目の集まりを比べる。
                    let text = lower.concat().replace(['-', ' '], "");
                    assert_eq!(text, "oneincomprehensibilitiestwo", "{body} {w}");
                    let mut at = 0;
                    for line in &lower {
                        at += line.chars().filter(|c| !matches!(c, '-' | ' ')).count();
                        if line.ends_with('-') {
                            assert!(points.contains(&(at - 3)), "{body} {w}: {got:?}");
                        }
                    }
                } else {
                    assert_eq!(got, whole[i], "{body} {w}");
                }
            }
        }
    }

    #[cfg(feature = "hyphenation-en")]
    #[test]
    fn an_empty_or_undetermined_lang_is_not_hyphenated() {
        for lang in ["", "und", "und-Latn"] {
            let body = format!("<p lang=\"{lang}\">one incomprehensibilities two</p>");
            for w in (60..300).step_by(20) {
                let (lines, _) = english_lines(&body, w as f32);
                assert!(
                    !lines.iter().any(|l| l.ends_with('-')),
                    "{lang} {w}: {lines:?}"
                );
            }
        }
        // 親が `und` でも、子の言語は使う。
        let (lines, _) = english_lines(
            "<p lang=\"und\"><span lang=\"en\">one incomprehensibilities two</span></p>",
            120.0,
        );
        assert!(lines.iter().any(|l| l.ends_with('-')), "{lines:?}");
    }

    #[cfg(feature = "hyphenation-en")]
    #[test]
    fn a_possessive_is_hyphenated_like_the_word_without_it() {
        for word in ["incomprehensibility's", "incomprehensibility\u{2019}s"] {
            let chars: Vec<char> = word.chars().collect();
            let points = word_points(
                &chars,
                Some(hyphenate::WordLang::ENGLISH),
                &Default::default(),
                (5, 2, 3),
            );
            let plain: Vec<char> = "incomprehensibility".chars().collect();
            assert_eq!(
                points,
                word_points(
                    &plain,
                    Some(hyphenate::WordLang::ENGLISH),
                    &Default::default(),
                    (5, 2, 3)
                ),
                "{word}"
            );
            assert!(!points.is_empty());
        }
    }

    #[test]
    fn a_soft_hyphen_draws_the_hyphenate_character() {
        let (lines, _) = english_lines(
            "<p style=\"hyphenate-character: '='\">one incompre\u{ad}hensibilities</p>",
            140.0,
        );
        assert!(lines.iter().any(|l| l.ends_with("incompre=")), "{lines:?}");
    }

    #[cfg(feature = "hyphenation-en")]
    #[test]
    fn an_ascii_word_in_japanese_text_splits_with_a_hyphen() {
        let body = "<p lang=\"ja\">これはincomprehensibilitiesという語です。</p>";
        let (lines, overflow) = english_lines(body, 160.0);
        assert!(!overflow, "{lines:?}");
        assert!(lines.iter().any(|l| l.ends_with('-')), "{lines:?}");
    }

    /// 欧文の本を幅 `width` で組んだ、最初のページ。
    fn english_page(xhtml: &str, width: f32, css: &str) -> crate::Page {
        let mut book = super::element_language_tests::book_of(xhtml);
        book.css = css.to_string();
        let mut fs = FontSystem::new();
        fs.db_mut()
            .load_font_data(include_bytes!("../tests/fonts/HayateTestSerif.ttf").to_vec());
        let settings = LayoutSettings {
            page_width: width,
            page_height: 4000.0,
            margin: Some(0.0),
            font_size: 20.0,
            writing_mode: Some(WritingMode::Horizontal),
            default_language: Some("en".to_string()),
            ..LayoutSettings::default()
        };
        layout_chapter(&mut fs, &book, 0, &settings, &[])
            .pages
            .remove(0)
    }

    #[cfg(feature = "hyphenation-en")]
    #[test]
    fn a_hyphen_of_a_split_word_is_not_part_of_the_text() {
        let body = "<p>one incomprehensibilities two</p>";
        let page = english_page(body, 110.0, "p { text-align: justify }");
        let glyphs: Vec<_> = page
            .items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Glyph(g) => Some(g),
                _ => None,
            })
            .collect();
        let hyphens: Vec<_> = glyphs.iter().filter(|g| g.ch == '-').collect();
        assert!(!hyphens.is_empty());
        for hyphen in &hyphens {
            assert_eq!(hyphen.char_len, 0);
            assert!(hyphen.annotation());
        }
        // 語の範囲の矩形は、ハイフンで分かれた全部の行に出る。
        let letters: Vec<_> = glyphs
            .iter()
            .filter(|g| g.ch.is_ascii_alphabetic() && (4..25).contains(&g.char_offset))
            .collect();
        let rows: std::collections::BTreeSet<i64> =
            letters.iter().map(|g| (g.y * 4.0) as i64).collect();
        assert!(rows.len() > 1);
        let range = crate::TextRange::new(CharOffset::new(4), CharOffset::new(25));
        let rects = page.rects_for_range(crate::ChapterRange::new(
            page.range().chapter_index(),
            range,
        ));
        assert_eq!(rects.len(), rows.len(), "{rects:?}");
        // 両端揃えでも、分けた語の字の間には空きを配らない。
        for pair in letters.windows(2) {
            if (pair[0].y - pair[1].y).abs() < 0.5 && pair[1].char_offset == pair[0].char_offset + 1
            {
                assert!(
                    pair[1].x - (pair[0].x + pair[0].cell_w) < 1.0,
                    "{} {}",
                    pair[0].ch,
                    pair[1].ch
                );
            }
        }
    }

    #[cfg(feature = "hyphenation-en")]
    #[test]
    fn words_split_where_the_english_patterns_split_them() {
        const CJK_LANG: hyphenate::WordLang = hyphenate::WordLang::CJK;
        const OTHER: hyphenate::WordLang = hyphenate::WordLang::UNKNOWN;
        let en = Some(hyphenate::WordLang::ENGLISH);
        assert_eq!(split("hyphenation", en), "hy-phen-ation");
        // `ffi` は 1 つの字形になるので、その中の切れ目は使わない（ここでは字形の頭の字だけが並ぶ）。
        let ligatures = FamilyChoice::Name("HayateTestLigatures".into());
        assert_eq!(split_in(ligatures, "affiliation", en), "afl-i-a-tion");
        assert_eq!(split("algorithm", en), "al-go-rithm");
        // 語の前後の引用符や句読点は、数えない。
        assert_eq!(split("(hyphenation),", en), "(hy-phen-ation),");
        // 数字が中にある語は、分けない。`-` のある語は、`-` で分けた部分ごとに型を引く。
        assert_eq!(split("hyphenation2", en), "hyphenation2");
        assert_eq!(split("hyphen-ation", en), "hy-phen-ation");
        // 辞書の無い言語と、言語の分からない語は、分けない。
        assert_eq!(split("hyphenation", Some(OTHER)), "hyphenation");
        assert_eq!(split("hyphenation", None), "hyphenation");
        // 日本語などの中の欧文は、ASCII の語だけを英語として分ける。
        assert_eq!(split("hyphenation", Some(CJK_LANG)), "hy-phen-ation");
        assert_eq!(split("préhistorique", Some(CJK_LANG)), "préhistorique");
    }

    #[cfg(feature = "hyphenation-en")]
    #[test]
    fn a_word_next_to_a_soft_hyphen_is_split_only_there() {
        let en = Some(hyphenate::WordLang::ENGLISH);
        assert_eq!(split("hyphen\u{ad}ation", en), "hyphen-ation");
        // ソフトハイフンに接しない語は、辞書で分ける。
        assert_eq!(
            split("algorithm hy\u{ad}phen algorithm", en),
            "al-go-rithm hy-phen al-go-rithm"
        );
    }

    #[test]
    fn very_long_words_are_scanned_in_linear_time() {
        crate::test_scaling::assert_not_quadratic("語の長さ（分け目）", 500, |repeats| {
            let word = "hyphenation".repeat(repeats);
            crate::test_scaling::repeat_timed(7, || {
                let started = crate::test_scaling::Stopwatch::start();
                let split = split(&word, Some(hyphenate::WordLang::ENGLISH));
                let took = started.elapsed();
                assert_eq!(split.len(), word.len());
                took
            })
        });
    }

    #[test]
    fn soft_hyphen_becomes_break_point() {
        let mut fs = FontSystem::new();
        // Register the test font (see `Engine::new`).
        fs.db_mut()
            .load_font_data(include_bytes!("../tests/fonts/HayateTestSerif.ttf").to_vec());
        let mut shaper = Shaper::new(&mut fs);
        let style = RunStyle {
            shape: std::sync::Arc::new(ShapeStyle {
                hidden: false,
                mincho: None,
                family: FamilyChoice::Serif,
                unicode_ranges: Vec::new(),
                fallback_family: FamilyChoice::Serif,
                family_rest: Vec::new(),
                book_faces: Vec::new(),
                face_chosen: false,
                line_height: 0.0,
                weight: 400,
                italic: false,
                size_adjust: SizeAdjust::NONE,
                emphasis: false,
                emphasis_mark: None,
                emphasis_color: None,
                emphasis_under: false,
                spacing_trim: true,
                autospace: true,
                hyphenate_character: None,
                hyphenate_limit_chars: (5, 2, 2),
                hyphens: Hyphens::Auto,
                letter_spacing: 0.0,
                baseline_shift: 0.0,
                break_all: false,
                keep_all: false,
                line_anywhere: false,
                overflow_wrap: crate::css::OverflowWrap::Normal,
                text_shadow: Vec::new(),
                transform_fns: Vec::new(),
                transform_origin: (0.5, 0.5, 0.0, 0.0),
                clip: None,
                filter: Vec::new(),
                mask: None,
                word_spacing: 0.0,
                font_features: Vec::new(),
                font_stretch: 100.0,
                annotation: false,
                text_orientation: TextOrientation::Mixed,
                han: None,
                han_off: false,
                word_lang: None,
            }),
            paint: PaintStyle {
                text_color: [0, 0, 0, 255],
                own_fill: false,
                faded: 0,
                stroke: None,
                color: [0, 0, 0, 255],
                link: None,
                link_plain: false,
                underline: false,
                overline: false,
                line_through: false,
                background: None,
                decoration_style: None,
                decoration_color: None,
                decoration_thickness: None,
                underline_place: LinePlace::default(),
                z_index: 0,
            },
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
        split_all_words(&mut items);
        // word chunk, hyphen marker, word chunk; no shy glyph.
        assert_eq!(items.len(), 3);
        assert!(matches!(items[1], Item::Hyphen { active: false, .. }));
        let chars: String = items
            .iter()
            .filter_map(|i| match i {
                Item::Sideways(glyphs, _) => Some(glyphs.iter().map(|g| g.ch).collect::<String>()),
                _ => None,
            })
            .collect();
        assert_eq!(chars, "hyphenation");
        // hyphens: none suppresses the break point entirely.
        let mut style = style.clone();
        std::sync::Arc::make_mut(&mut style.shape).hyphens = Hyphens::None;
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
    use crate::book::BookParts;

    fn is_blank(img: &ImageHandle) -> bool {
        img.decode().unwrap().data.chunks(4).all(|px| px[3] == 0)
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
        let lookup = |name: &str| images.get(name).cloned();
        let source = SvgBookImages {
            images: &lookup,
            chapter_href: "OEBPS/text/c.xhtml",
            base: None,
        };
        decode_inline_svg(markup.as_bytes(), None, &source, None)
            .ok()
            .map(|h| h.decode().unwrap())
    }

    fn pixel(img: &DecodedImage, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * img.width + x) * 4) as usize;
        [
            img.data[i],
            img.data[i + 1],
            img.data[i + 2],
            img.data[i + 3],
        ]
    }

    const SVG_NS: &str =
        r#"xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink""#;

    #[test]
    #[cfg(feature = "svg")]
    fn svg_image_starts_from_the_base_of_the_chapter() {
        let images = book_images(&[(
            "OEBPS/img/a.png",
            solid(image::ImageFormat::Png, 8, 8, [255, 0, 0, 255]),
        )]);
        let lookup = |name: &str| images.get(name).cloned();
        let base = crate::html::Base::new("OEBPS/text/c.xhtml", "../img/").unwrap();
        let source = SvgBookImages {
            images: &lookup,
            chapter_href: "OEBPS/text/c.xhtml",
            base: Some(&base),
        };
        let markup = format!(
            r#"<svg {SVG_NS} width="16" height="16" viewBox="0 0 16 16"><image href="a.png" width="16" height="16"/></svg>"#
        );
        let handle = decode_inline_svg(markup.as_bytes(), None, &source, None).unwrap();
        assert_eq!(pixel(&handle.decode().unwrap(), 8, 8), [255, 0, 0, 255]);
        // 本の外の `<base>` の下の画像は、本の中の同じ名前の物を引かない。
        let outside =
            crate::html::Base::new("OEBPS/text/c.xhtml", "https://example.com/img/").unwrap();
        let source = SvgBookImages {
            images: &lookup,
            chapter_href: "OEBPS/text/c.xhtml",
            base: Some(&outside),
        };
        let handle = decode_inline_svg(markup.as_bytes(), None, &source, None).unwrap();
        assert_eq!(pixel(&handle.decode().unwrap(), 8, 8)[3], 0);
    }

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
                img.data.chunks(4).all(|px| px[3] == 0),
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
        assert!(img.data.chunks(4).all(|px| px[3] == 0));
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
        assert!(img.decode().unwrap().data.chunks(4).all(|px| px[3] == 0));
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
        assert!(img.data.chunks(4).all(|px| px[3] == 0));
    }

    /// 1 本で 100 万の刻みになる破線を `lines` 本持つ SVG。
    #[cfg(feature = "svg")]
    fn dashed_lines(lines: usize) -> Vec<u8> {
        format!(
            "<svg xmlns='http://www.w3.org/2000/svg' width='100' height='100'>{}</svg>",
            "<path stroke='black' stroke-dasharray='0.5' d='M0 9H1000000'/>".repeat(lines)
        )
        .into_bytes()
    }

    #[test]
    #[cfg(feature = "svg")]
    fn svg_heavier_than_one_decode_budget_is_refused() {
        // 刻み 3000 万は 480 MiB、4000 万は 640 MiB。刻みの数の上限（5000 万）はどちらも超えない。
        assert!(decode_image(&dashed_lines(30), None).is_some());
        assert!(decode_image(&dashed_lines(40), None).is_none());
    }

    #[test]
    #[cfg(feature = "svg")]
    fn svg_is_not_opened_after_the_call_is_cancelled() {
        let token = crate::CancelToken::new();
        let bytes = dashed_lines(1);
        let _watch = crate::cancel::watch(Some(&token));
        assert!(decode_image(&bytes, None).is_some());
        token.cancel();
        assert!(decode_image(&bytes, None).is_none());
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

    /// 末尾の名前が同じ画像が複数あっても、実行ごとに違う画像にならない。
    #[test]
    fn an_image_found_by_its_last_name_is_the_first_one_by_name() {
        let mut book = BookParts::default();
        for width in 1..=8u32 {
            let img = image::RgbaImage::from_pixel(width, 1, image::Rgba([0, 0, 0, 255]));
            let mut png = Vec::new();
            img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                .unwrap();
            book.images
                .insert(format!("dir{width}/mark.png"), png.into());
        }
        let reads = std::cell::RefCell::default();
        let shared = RunShared::for_call(None, Default::default());
        let mut images = ImageCache::new(&reads, &shared);
        let book = book.into_book();
        let found = resolve_image_url("mark.png", true, &book, &mut images).unwrap();
        assert_eq!(found.decode().unwrap().width, 1);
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
        RunStyle::from_computed(
            &ComputedStyle::default(),
            &LayoutSettings::default(),
            &Default::default(),
        )
    }

    /// 字体の部分の境で詰める手間は、部分の字形の数だけ。送りの無い字が続いても、前をさかのぼらない。
    #[test]
    fn tightening_at_face_seams_costs_the_same_for_every_part() {
        let mut fs = fonts();
        let mut shaper = Shaper::new(&mut fs);
        let mut style = plain_style();
        // U+200B だけが範囲の中なので、U+200B と U+2060 は 1 字ずつ別の部分になる。
        std::sync::Arc::make_mut(&mut style.shape).unicode_ranges = vec![(0x200b, 0x200b)];
        let mut visited = |pairs: usize| {
            let text = format!("。{}「", "\u{200b}\u{2060}".repeat(pairs));
            super::shaper::TIGHTEN_VISITED.with(|v| v.set(0));
            let glyphs = shaper.shape(&text, 20.0, false, &style, 0);
            assert!(glyphs[1..glyphs.len() - 1].iter().all(|g| g.advance == 0.0));
            assert_eq!(glyphs[0].advance, 10.0);
            super::shaper::TIGHTEN_VISITED.with(std::cell::Cell::get)
        };
        let (one, two) = (visited(500), visited(1_000));
        assert!(two <= 2 * one + 8, "{one} {two}");
    }

    /// `unicode-range` や字体の割り当てで面が分かれる境でも、約物の組を詰める。
    #[test]
    fn punctuation_is_narrowed_where_the_face_changes() {
        let mut fs = fonts();
        fs.db_mut()
            .load_font_data(include_bytes!("../tests/fonts/HayateTestOffsets.ttf").to_vec());
        let mut shaper = Shaper::new(&mut fs);
        let serif = FamilyChoice::Name("HayateTestSerif".into());
        // 「。」だけが範囲の中なので、「「」は次の家族で整形する。
        let mut ranged = plain_style();
        std::sync::Arc::make_mut(&mut ranged.shape).family = serif.clone();
        std::sync::Arc::make_mut(&mut ranged.shape).fallback_family = serif.clone();
        std::sync::Arc::make_mut(&mut ranged.shape).unicode_ranges = vec![(0x3002, 0x3002)];
        // 頭の字体は「。」を持たないので、「。」だけを本の字体の面で整形する。
        let mut assigned = plain_style();
        std::sync::Arc::make_mut(&mut assigned.shape).family =
            FamilyChoice::Name("HayateTestOffsets".into());
        std::sync::Arc::make_mut(&mut assigned.shape).book_faces = vec![(serif, Vec::new())];
        for (style, two_faces) in [(ranged, false), (assigned, true)] {
            let glyphs = shaper.shape("。「", 20.0, false, &style, 0);
            assert_eq!(glyphs.len(), 2);
            assert_eq!(glyphs[0].font_id != glyphs[1].font_id, two_faces);
            assert_eq!(glyphs[0].advance, 10.0);
        }
    }

    /// 字間がある字の間では、任意の合字を使わない（CSS Text 3 §7.2）。`font-feature-settings` の指定は
    /// それに勝ち、必須の合字とアラビア文字の連なりは変わらない（CSS Fonts 4 §7.2）。
    #[test]
    fn letter_spacing_turns_optional_ligatures_off() {
        let mut fs = fonts();
        fs.db_mut()
            .load_font_data(include_bytes!("../tests/fonts/rtl/HayateTestArabic.ttf").to_vec());
        let before = fs.db().len();
        fs.db_mut()
            .load_font_data(include_bytes!("../tests/fonts/HayateTestLigatures.ttf").to_vec());
        let ligatures = fs.db().faces().nth(before).unwrap().id;
        let mut shaper = Shaper::new(&mut fs);
        let mut ids = |text: &str, css: f32, setting: f32, edit: &dyn Fn(&mut ComputedStyle)| {
            let mut computed = ComputedStyle {
                letter_spacing: css,
                ..ComputedStyle::default()
            };
            edit(&mut computed);
            let settings = LayoutSettings {
                letter_spacing: setting,
                ..LayoutSettings::default()
            };
            let mut style = RunStyle::from_computed(&computed, &settings, &Default::default());
            // 機械に入っている字体の合字で確かめないように、字体を名指しする。
            std::sync::Arc::make_mut(&mut style.shape).family =
                FamilyChoice::Name("HayateTestLigatures".into());
            let glyphs = shaper.shape(text, 20.0, false, &style, 0);
            if text.is_ascii() {
                assert!(glyphs.iter().all(|g| g.font_id == ligatures));
            }
            glyphs.iter().map(|g| g.glyph_id).collect::<Vec<_>>()
        };
        let none = |_: &mut ComputedStyle| {};
        let joined = ids("affila", 0.0, 0.0, &none);
        assert_eq!(joined.len(), 4);
        for (css, setting) in [(2.0, 0.0), (-1.0, 0.0), (0.0, 2.0)] {
            assert_eq!(
                ids("affila", css, setting, &none).len(),
                6,
                "{css} {setting}"
            );
        }
        // 本と設定の字間が打ち消し合えば、字間は無い。
        assert_eq!(ids("affila", 2.0, -2.0, &none), joined);
        let asked = |c: &mut ComputedStyle| c.font_variant_ligatures = vec![("liga", 1)];
        assert_eq!(
            ids("affila", 2.0, 0.0, &asked).len(),
            6,
            "font-variant-ligatures"
        );
        let forced =
            |c: &mut ComputedStyle| c.font_feature_settings = vec![("liga".to_string(), 1)];
        assert_eq!(ids("affila", 2.0, 0.0, &forced), joined);
        let arabic = ids("\u{644}\u{627} \u{628}\u{628}\u{628}", 0.0, 0.0, &none);
        assert_eq!(
            ids("\u{644}\u{627} \u{628}\u{628}\u{628}", 2.0, 0.0, &none),
            arabic
        );
    }

    /// 区間が章の全字形を持つので、`Glyph` と `Item` の大きさは組む間のメモリに直接効く。
    /// 欄を足してこのテストが落ちたら、字ごとに違う値でない欄を `GlyphDeco` へ置けないか考える。
    /// 大きさを変えるのが正しいときは、メモリの測定を取り直してから値を直す。
    #[test]
    fn glyph_and_item_stay_small() {
        assert_eq!(std::mem::size_of::<Glyph>(), 64);
        assert_eq!(std::mem::size_of::<Item>(), 72);
    }

    /// 前進幅 0 の字と分ける位置が並んだ後ろで、つながる字の並びがあふれても、時間が 2 乗に増えない。
    /// 前進幅が 0 の字は字体で変わるので、項目を直に作る。
    #[test]
    fn many_break_points_before_a_joined_run_do_not_take_quadratic_time() {
        let glyph = |advance: f32, joined: bool| Glyph {
            font_id: fontdb::ID::dummy(),
            glyph_id: 0,
            font_size: 21.0,
            weight: fontdb::Weight::NORMAL,
            flags: GlyphFlags::default(),
            advance,
            color: [0; 4],
            deco: None,
            char_offset: 0,
            char_len: 1,
            ch: 'a',
            annotation: false,
            turned: false,
            joined,
            marks: Default::default(),
            wrap: WordWrap::Normal,
            offset: [0, 0],
            effects: None,
            z_index: 0,
        };
        crate::test_scaling::assert_not_quadratic("分ける位置", 40_000, |n| {
            let mut line = vec![Item::Glyph(glyph(100.0, false))];
            for _ in 0..n {
                line.push(Item::Glyph(glyph(0.0, false)));
                line.push(Item::Hyphen {
                    glyph: glyph(10.0, false),
                    active: false,
                });
            }
            line.push(Item::Glyph(glyph(1.0, false)));
            let next = Item::Glyph(glyph(10.0, true));
            let mut carry = Vec::new();
            let stopwatch = crate::test_scaling::Stopwatch::start();
            keep_joined(&mut line, &mut carry, &next, 105.0);
            stopwatch.elapsed()
        });
    }

    /// 改行で分けた親の字と読みは、行ごとの字の分だけを確保して持つ。残り全部の分を抱えると、
    /// 行の数の 2 乗のメモリを使う。
    #[test]
    fn the_lines_of_a_broken_ruby_do_not_keep_room_for_the_rest() {
        let lines = 1_000u32;
        let base = (0..lines)
            .map(|i| {
                let mut g = glyph('字', 10.0, false);
                g.char_offset = i * 2;
                g
            })
            .collect();
        let ruby = Item::Ruby {
            base,
            rt: (0..lines).map(|_| glyph('よ', 5.0, false)).collect(),
            left: false,
            overhang: false,
            hang: [0.0; 2],
        };
        let breaks: Vec<u32> = (0..lines).map(|i| i * 2 + 1).collect();
        let mut items = Vec::new();
        push_broken_ruby(ruby, &breaks, &mut items);
        let kept: usize = items
            .iter()
            .map(|item| match item {
                Item::Ruby { base, rt, .. } => base.capacity() + rt.capacity(),
                _ => 0,
            })
            .sum();
        assert!(kept <= 16 * lines as usize, "{kept}");
    }

    /// ルビが箱から出る量は、読みのある側で、いちばん大きい読みの字と、親の字の上げ下げから出る。
    #[test]
    fn the_reach_of_a_reading_comes_from_its_largest_letter() {
        let reading = |size: f32| {
            let mut g = glyph('よ', 5.0, false);
            g.font_size = size;
            g
        };
        let base = [glyph('字', 21.0, false)];
        let rt = [reading(8.0), reading(12.0)];
        let gap = decoration_gap(21.0);
        for (left, lift, expected) in [
            (false, 0.0, [12.0 + gap, 0.0]),
            (true, 0.0, [0.0, 12.0 + gap]),
            (false, 3.0, [15.0 + gap, 0.0]),
            (true, -3.0, [0.0, 15.0 + gap]),
        ] {
            let side = ReadingSide::new(&rt, left, 21.0, lift);
            assert_eq!(side.size, 12.0);
            assert_eq!(side.reach(&base, true, 1.0), expected, "{left} {lift}");
        }
        assert_eq!(
            ReadingSide::new(&[], false, 21.0, 0.0).reach(&base, true, 1.0),
            [0.0, 0.0]
        );
    }

    fn glyph(ch: char, advance: f32, joined: bool) -> Glyph {
        Glyph {
            font_id: fontdb::ID::dummy(),
            glyph_id: 0,
            font_size: 21.0,
            weight: fontdb::Weight::NORMAL,
            flags: GlyphFlags::default(),
            advance,
            color: [0; 4],
            deco: None,
            char_offset: 0,
            char_len: 1,
            ch,
            annotation: false,
            turned: false,
            joined,
            marks: Default::default(),
            wrap: WordWrap::Normal,
            offset: [0, 0],
            effects: None,
            z_index: 0,
        }
    }

    fn formula_item(width: f32) -> Item {
        Item::Math {
            glyphs: Vec::new(),
            extra: Box::new(MathExtra {
                rects: Vec::new(),
                scale: 1.0,
                fallback: Vec::new(),
                breaks: Vec::new(),
                split: false,
                continues: false,
                whole_page: false,
                described: false,
                unshrunk: None,
                display: false,
                measure: 0.0,
                lift: 0.0,
            }),
            baseline_size: 21.0,
            width,
            ascent: 16.0,
            height: 21.0,
            advance: width,
            cross: 21.0,
            sideways: false,
        }
    }

    /// 行に入らない式は代わりの字に置き換わる。その字の中の語を行ごとに割っても、時間は字の数に
    /// 比例する。
    #[test]
    fn words_in_place_of_a_formula_are_split_in_linear_time() {
        let word = |offset: u32| {
            let glyphs: Vec<Glyph> = "information"
                .chars()
                .enumerate()
                .map(|(i, ch)| {
                    let mut g = glyph(ch, 10.0, i > 0);
                    g.char_offset = offset + i as u32;
                    g
                })
                .collect();
            let split = WordSplit {
                hyphen: Arc::new(glyph('-', 5.0, false)),
                chars: "information".chars().collect::<Vec<_>>().into(),
                lead: 0,
                range: 0..11,
                lang: hyphenate::WordLang::ENGLISH,
                limits: (5, 2, 3),
                points: std::sync::OnceLock::new(),
                cache: Default::default(),
            };
            Item::Sideways(glyphs, Some(Arc::new(split)))
        };
        crate::test_scaling::assert_not_quadratic("代わりの字の語", 4000, |n| {
            let mut fallback = Vec::with_capacity(n * 2);
            for i in 0..n {
                fallback.push(word(i as u32 * 12));
                fallback.push(Item::Space(5.0));
            }
            let mut formula = formula_item(10_000.0);
            if let Item::Math { extra, .. } = &mut formula {
                extra.fallback = fallback;
            }
            let items = vec![formula];
            let mut breaker = LineBreaker::new(&items);
            let stopwatch = crate::test_scaling::Stopwatch::start();
            let mut lines = 0;
            while breaker.next_line(80.0).is_some() {
                lines += 1;
            }
            let elapsed = stopwatch.elapsed();
            assert!(lines > n, "{lines}");
            elapsed
        });
    }

    /// 式の代わりに置く本文の字の範囲は、式の字形のまとまりとは別に決める。
    #[test]
    fn the_text_in_place_of_a_formula_keeps_its_own_ranges() {
        let mut formula = formula_item(10.0);
        if let Item::Math { glyphs, extra, .. } = &mut formula {
            let at = |offset| {
                let mut g = glyph('x', 10.0, false);
                g.char_offset = offset;
                g
            };
            // 根号のように、式の頭の位置を持つ字形が後ろにある。
            glyphs.push((at(1), 0.0, 0.0));
            glyphs.push((at(0), 0.0, 0.0));
            extra.fallback = vec![Item::Glyph(at(0))];
        }
        let mut items = vec![formula];
        settle_ranges(&mut items);
        let Item::Math { extra, .. } = &items[0] else {
            unreachable!()
        };
        let Item::Glyph(first) = &extra.fallback[0] else {
            unreachable!()
        };
        assert_eq!((first.char_offset, first.char_len), (0, 1));
    }

    /// 次の行へ送った式は、その行の長さに合わせて置き直す。狭い行で縮めた分は、広い行では戻す。
    #[test]
    fn a_carried_formula_is_fitted_to_the_line_it_lands_on() {
        let items = Vec::new();
        let mut breaker = LineBreaker::new(&items);
        breaker.carry = vec![formula_item(400.0), Item::Glyph(glyph('。', 10.0, false))];
        let line = breaker.next_line(300.0).unwrap();
        assert_eq!(line.items.len(), 2);
        let width = line.items[0].advance();
        assert!(width < 300.0, "{width}");

        breaker.carry = vec![line.items[0].clone()];
        let line = breaker.next_line(500.0).unwrap();
        assert!((line.items[0].advance() - 400.0).abs() < 0.01);
    }

    #[test]
    fn the_setting_reads_the_other_generic_families_too() {
        let list = "math, \"system-ui\", system-ui, emoji, ui-monospace, fangsong";
        let got: Vec<String> = setting_families(list)
            .map(|family| match family {
                SettingFamily::Name(name) => format!("'{name}'"),
                SettingFamily::Serif => "serif".to_string(),
                SettingFamily::SansSerif => "sans-serif".to_string(),
                SettingFamily::Monospace => "monospace".to_string(),
                SettingFamily::Cursive => "cursive".to_string(),
                SettingFamily::Fantasy => "fantasy".to_string(),
            })
            .collect();
        assert_eq!(got, ["'system-ui'", "sans-serif", "monospace", "serif"]);
    }

    fn hyphen_point() -> Item {
        Item::Hyphen {
            glyph: glyph('-', 10.0, false),
            active: false,
        }
    }

    /// 前の行から送った語が次の行より広いときは、収まる中の最後の分ける位置で切る。要素の境で
    /// つながった断片の前では切らない。
    #[test]
    fn a_carried_word_wider_than_the_next_line_is_cut_at_a_hyphenation_point() {
        let items = Vec::new();
        let mut breaker = LineBreaker::new(&items);
        breaker.carry = vec![
            Item::Sideways(vec![glyph('a', 30.0, false)], None),
            hyphen_point(),
            Item::Sideways(vec![glyph('b', 30.0, false)], None),
            Item::Sideways(vec![glyph('c', 20.0, true)], None),
        ];
        let line = breaker.next_line(65.0).unwrap();
        assert!(
            matches!(line.items.last(), Some(Item::Hyphen { active: true, .. })),
            "分ける位置で終わらない: {} 項目",
            line.items.len()
        );
        assert_eq!(line.items.len(), 2);
    }

    /// 行より長い語を途中で分けるとき、整形で 1 まとまりになった字形の間では分けない。
    /// まとまりだけで行より長いときは、まとまりを丸ごと 1 行に置いて先へ進む。
    #[test]
    fn a_long_word_is_not_split_inside_a_cluster() {
        let held = |ch| {
            let mut g = glyph(ch, 30.0, false);
            g.flags.set_held();
            g
        };
        let word = [glyph('a', 30.0, false), glyph('b', 30.0, false), held('c')];
        let (head, tail) = word.split_at(word_fit(&word, 65.0));
        assert_eq!((head.len(), tail.len()), (1, 2));

        let (head, tail) = word[1..].split_at(word_fit(&word[1..], 40.0));
        assert_eq!((head.len(), tail.len()), (2, 0));

        let items = vec![Item::Sideways(word.to_vec(), None)];
        let mut breaker = LineBreaker::new(&items);
        let lines: Vec<usize> = std::iter::from_fn(|| breaker.next_line(40.0))
            .take(5)
            .map(|line| match line.items.as_slice() {
                [Item::Sideways(glyphs, _)] => glyphs.len(),
                _ => 0,
            })
            .collect();
        assert_eq!(lines, [1, 2]);
    }

    /// 語を送った後に始め括弧が続いても、動かす項目の数は括弧の数に比例する。
    /// 行が 1 まとまりかは、足した項目だけを調べる。幅の無い続きの字が長くても、行の頭から数え直さない。
    #[test]
    fn a_long_cluster_line_is_checked_once_per_item() {
        let count = 20_000;
        let held = |ch| {
            let mut g = glyph(ch, 30.0, false);
            g.flags.set_held();
            g
        };
        let mut items = vec![Item::Glyph(glyph('a', 30.0, false))];
        items.extend((0..count).map(|_| {
            let mut g = held('b');
            g.advance = 0.0;
            g.flags.set_continues_cluster();
            Item::Glyph(g)
        }));
        items.extend((0..MAX_CLUSTER_GLYPHS - 1).map(|_| Item::Glyph(held('c'))));
        CLUSTER_CHECK_WORK.with(|c| c.set(0));
        let mut breaker = LineBreaker::new(&items);
        let line = breaker.next_line(40.0).unwrap();
        assert_eq!(line.items.len(), items.len());
        let work = CLUSTER_CHECK_WORK.with(|c| c.get());
        assert!(work <= items.len(), "{work}");
    }

    /// 親の字 1 つに付く長い読みを行ごとに続ける手間は、読みの字の数に比例する。
    #[test]
    fn a_long_reading_over_one_character_is_read_once() {
        for count in [5_000, 20_000] {
            let items = vec![Item::Ruby {
                base: vec![glyph('字', 20.0, false)],
                rt: (0..count).map(|_| glyph('よ', 10.0, false)).collect(),
                left: false,
                overhang: true,
                hang: [0.0; 2],
            }];
            RUBY_SPLIT_WORK.with(|c| c.set(0));
            let mut breaker = LineBreaker::new(&items);
            let mut readings = 0;
            while let Some(line) = breaker.next_line(400.0) {
                for item in &line.items {
                    if let Item::Ruby { rt, .. } = item {
                        readings += rt.len();
                    }
                }
            }
            assert_eq!(readings, count);
            let work = RUBY_SPLIT_WORK.with(|c| c.get());
            assert!(work <= count * 2, "{count}: {work}");
        }
    }

    #[test]
    fn many_opening_brackets_before_a_carried_word_are_moved_once() {
        let n = 1_000;
        let items = vec![Item::Sideways(vec![glyph('b', 50.0, false)], None)];
        let mut breaker = LineBreaker::new(&items);
        breaker.max_len = 40.0;
        let mut line = vec![Item::Glyph(glyph('a', 20.0, false))];
        line.extend((0..n).map(|_| Item::Glyph(glyph('「', 0.0, false))));
        line.push(Item::Sideways(vec![glyph('b', 30.0, false)], None));
        line.push(hyphen_point());
        OPENING_CARRY_WORK.with(|c| c.set(0));
        breaker.settle_hyphen(&mut line);
        assert_eq!(line.len(), 1);
        assert_eq!(breaker.carry.len(), n + 2);
        let work = OPENING_CARRY_WORK.with(|c| c.get());
        assert!(work <= 3 * n, "動かした項目が {work}（括弧は {n}）");
    }

    /// 解析と組版の型の大きさが、今の値より大きくならないことを確かめる。章の解析のメモリは、
    /// 要素の表の行（`ElemRef`）は、開くタグごとに 1 つ作られるので、型が大きくなると、章の大きさに
    /// 比例して確保が増える。小さくなったときは、上限を下げる。
    #[test]
    fn the_parse_and_layout_types_do_not_grow() {
        use std::mem::size_of;
        let sizes = [
            (
                "ComputedStyle",
                size_of::<crate::css::ComputedStyle>(),
                // 割合の `width`・`height` を覚える 2 つの `bool` の分を含む。
                1520,
            ),
            ("ElemRef", size_of::<crate::html::ElemRef>(), 104),
            (
                "Row",
                crate::html::ElemTable::row_and_tree_node_sizes_for_test().0,
                112,
            ),
            (
                "TreeNode",
                crate::html::ElemTable::row_and_tree_node_sizes_for_test().1,
                64,
            ),
            ("Block", size_of::<crate::html::Block>(), 96),
            ("InlineContext", size_of::<crate::html::InlineContext>(), 48),
            ("Segment", size_of::<Segment>(), 160),
            ("BreakStyle", size_of::<BreakStyle>(), 7),
            ("PaintStyle", size_of::<PaintStyle>(), 72),
            ("GlyphDeco", size_of::<GlyphDeco>(), 72),
            ("RunStyle", size_of::<RunStyle>(), 80),
            ("TableCell", size_of::<TableCell>(), 112),
            ("Inline", size_of::<crate::html::Inline>(), 112),
            ("Line", size_of::<Line>(), 56),
        ];
        for (name, now, ceiling) in sizes {
            assert!(
                now <= ceiling,
                "{name} grew: {now} bytes (ceiling {ceiling})"
            );
        }
    }

    /// 量った値を持つ行を、違う支柱で読むと、デバッグの版では落ちる。
    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "違う支柱")]
    fn reading_stored_line_metrics_with_another_strut_is_caught() {
        let strut = |px: f32| {
            let height = BlockHeight {
                line: px,
                font: 16.0,
                px,
                ratio: 0.0,
                paper: false,
            };
            Strut::flow(30.0, false, Some(height), false, 1.0, 0.0, false)
        };
        let mut line = Line {
            items: Vec::new(),
            ends_paragraph: true,
            align: TextAlign::Start,
            flags: 0,
            holds_next: false,
            break_offset: NO_BREAK_OFFSET,
            metrics: None,
        };
        line.metrics = Some(line_metrics(&line, strut(24.0)));
        line_metrics(&line, strut(48.0));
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
        style.paint.link = Some(Arc::from("chapter.xhtml#a"));
        style.paint.underline = true;
        style.paint.overline = true;
        style.paint.line_through = true;
        style.paint.background = Some([1, 2, 3, 4]);
        style.paint.decoration_style = Some(DecorationStyle::Wavy);
        style.paint.decoration_color = Some([5, 6, 7, 8]);
        style.paint.decoration_thickness = Some(2.5);
        std::sync::Arc::make_mut(&mut style.shape).baseline_shift = 0.25;
        let glyphs = shaper.shape("abc", 20.0, false, &style, 0);
        assert_eq!(glyphs.len(), 3);
        let first = glyphs[0].deco.as_ref().expect("装飾がある");
        for g in &glyphs {
            // 区間の字形は同じ割り当てを共有する。
            assert!(Arc::ptr_eq(g.deco.as_ref().unwrap(), first));
            assert_eq!(g.link().map(|l| &**l), Some("chapter.xhtml#a"));
            assert!(g.underline() && g.overline() && g.line_through());
            assert_eq!(g.background(), Some([1, 2, 3, 4]));
            assert_eq!(g.decoration_style(), Some(DecorationStyle::Wavy));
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
        std::sync::Arc::make_mut(&mut style.shape).emphasis = true;
        std::sync::Arc::make_mut(&mut style.shape).emphasis_under = true;
        style.paint.underline = true;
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
    fn the_classes_of_jis_x_4051_are_punctuation_and_letters_are_not() {
        use shaper::is_yakumono;
        // 始め括弧類・終わり括弧類・ハイフン類・区切り約物・中点類・句点類・読点類・分離禁止の字。
        for c in
            "「『（［｛〔〈《【〖〘〝‘“«」』）］｝〕〉》】〗〙〟’”»〜゠！？‼⁇⁈⁉・：；。．、，―—…‥"
                .chars()
        {
            assert!(is_yakumono(c), "{c}");
        }
        // 長音符・繰り返し記号・前置後置の記号・仮名・漢字・数字は、文字として圏点を付ける。
        for c in "ー々ゝ¥％°℃あアa漢1　 ".chars() {
            assert!(!is_yakumono(c), "{c:?}");
        }
    }

    #[test]
    fn emphasis_without_other_decoration_still_marks() {
        let mut fs = fonts();
        let mut shaper = Shaper::new(&mut fs);
        let mut style = plain_style();
        std::sync::Arc::make_mut(&mut style.shape).emphasis = true;
        let glyphs = shaper.shape("ab", 20.0, false, &style, 0);
        for g in &glyphs {
            assert!(g.emphasis().is_some());
            assert!(!g.emphasis_under());
            assert!(g.link().is_none() && !g.underline() && g.background().is_none());
        }
    }

    /// 圏点の付いた字も、区間の装飾を分け合ったままにする。
    #[test]
    fn marked_glyphs_keep_sharing_their_decoration() {
        let mut fs = fonts();
        let mut shaper = Shaper::new(&mut fs);
        let mut style = plain_style();
        std::sync::Arc::make_mut(&mut style.shape).emphasis = true;
        let mut items: Vec<Item> = shaper
            .shape("abc", 20.0, false, &style, 0)
            .into_iter()
            .map(Item::Glyph)
            .collect();
        settle_ranges(&mut items);
        let decos: Vec<_> = items
            .iter()
            .map(|item| match item {
                Item::Glyph(g) => g.deco.clone().unwrap(),
                _ => unreachable!(),
            })
            .collect();
        assert!(decos.windows(2).all(|w| Arc::ptr_eq(&w[0], &w[1])));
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

    /// 縦組みで 1 つの字体に `text` を組み、字ごとに（本文の字、字形の番号、横倒しか、文字の位置）を返す。
    fn vertical_glyph_forms(
        font: &[u8],
        family: &str,
        text: &str,
        orientation: TextOrientation,
    ) -> Vec<(char, u16, bool, u32)> {
        vertical_items(font, family, text, orientation)
            .iter()
            .filter_map(|item| match item {
                Item::Glyph(g) => Some((g.ch, g.glyph_id, g.rotated_in_vertical(), g.char_offset)),
                _ => None,
            })
            .collect()
    }

    /// 縦組みで 1 つの字体に `text` を組んだ項目。
    fn vertical_items(
        font: &[u8],
        family: &str,
        text: &str,
        orientation: TextOrientation,
    ) -> Vec<Item> {
        let mut fs =
            FontSystem::new_with_locale_and_db("en-US".to_string(), fontdb::Database::new());
        fs.db_mut().load_font_data(font.to_vec());
        let mut shaper = Shaper::new(&mut fs);
        let computed = ComputedStyle {
            font_family: Some(family.to_string()),
            text_orientation: Some(orientation),
            ..ComputedStyle::default()
        };
        let style =
            RunStyle::from_computed(&computed, &LayoutSettings::default(), &Default::default());
        let mut items = Vec::new();
        push_vertical_text(&mut shaper, text, 40.0, &style, 10, &mut items);
        items
    }

    const QUOTE_VERT: &[u8] = include_bytes!("../tests/fonts/HayateTestQuoteVert.ttf");
    const QUOTE_MINUTE: &[u8] = include_bytes!("../tests/fonts/HayateTestQuoteMinute.ttf");
    const QUOTE_NONE: &[u8] = include_bytes!("../tests/fonts/HayateTestQuoteNone.ttf");

    /// 字体が `“”` の縦用の字形（`vert` による置き換え）を持てば、その字形で立てる。
    #[test]
    fn vertical_double_quotes_use_the_font_vertical_form_when_it_has_one() {
        let got = vertical_glyph_forms(
            QUOTE_VERT,
            "HayateTestQuoteVert",
            "\u{201c}\u{201d}",
            TextOrientation::Mixed,
        );
        // 字形 4・5 が、`vert` で替わった縦用の字形。
        assert_eq!(
            got,
            vec![('\u{201c}', 4, false, 10), ('\u{201d}', 5, false, 11)]
        );
    }

    /// 字体が `“”` の縦用の字形を持たず `〝〟` の縦用の字形を持てば、その字形で立てる。
    /// 本文の字と文字の位置は元の `“”` のまま。
    #[test]
    fn vertical_double_quotes_borrow_the_minute_mark_form() {
        let got = vertical_glyph_forms(
            QUOTE_MINUTE,
            "HayateTestQuoteMinute",
            "\u{201c}\u{201d}",
            TextOrientation::Mixed,
        );
        assert_eq!(
            got,
            vec![('\u{201c}', 4, false, 10), ('\u{201d}', 5, false, 11)]
        );
    }

    /// どちらの縦用の字形も無ければ、90 度回す。字形は字体の文字表のまま。
    #[test]
    fn vertical_double_quotes_turn_when_the_font_has_no_vertical_form() {
        let got = vertical_glyph_forms(
            QUOTE_NONE,
            "HayateTestQuoteNone",
            "\u{201c}\u{201d}",
            TextOrientation::Mixed,
        );
        assert_eq!(
            got,
            vec![('\u{201c}', 3, true, 10), ('\u{201d}', 3, true, 11)]
        );
    }

    /// 縦用の字形があるかどうかに関わらず、`upright` は回さない。
    #[test]
    fn upright_orientation_never_turns_double_quotes() {
        let got = vertical_glyph_forms(
            QUOTE_NONE,
            "HayateTestQuoteNone",
            "\u{201c}\u{201d}",
            TextOrientation::Upright,
        );
        assert!(got.iter().all(|(_, _, turned, _)| !turned), "{got:?}");
    }

    const DASH: &[u8] = include_bytes!("../tests/fonts/HayateTestDash.ttf");

    /// 字形の番号・横倒しか・送り（字の大きさの何倍か）を、字ごとに返す。
    fn vertical_dash_forms(text: &str, orientation: TextOrientation) -> Vec<(u16, bool, f32)> {
        vertical_items(DASH, "HayateTestDash", text, orientation)
            .iter()
            .filter_map(|item| match item {
                Item::Glyph(g) => Some((g.glyph_id, g.rotated_in_vertical(), g.advance / 40.0)),
                _ => None,
            })
            .collect()
    }

    /// 2 つ続くダッシュは字体の合字になる。合字には縦用の字形が無いか、有っても送りが 1 字分しか
    /// 無いので、横に組んだ合字を回し、合字の長さを送る。
    #[test]
    fn vertical_dashes_are_turned_horizontal_glyphs() {
        // 字形 6 は U+2014 の合字、8 は U+2015 の合字（10 は、その縦用の字形）。
        for (text, glyph) in [("\u{2014}\u{2014}", 6), ("\u{2015}\u{2015}", 8)] {
            let got = vertical_dash_forms(text, TextOrientation::Mixed);
            assert_eq!(got.len(), 1, "{text}: {got:?}");
            assert_eq!((got[0].0, got[0].1), (glyph, true), "{text}");
            assert!((got[0].2 - 3648.0 / 2048.0).abs() < 0.3, "{text}: {got:?}");
        }
        // 1 つのダッシュも同じ向き。
        for text in ["\u{2014}", "\u{2015}"] {
            let got = vertical_dash_forms(text, TextOrientation::Mixed);
            assert!(got.iter().all(|g| g.1) && got.len() == 1, "{text}: {got:?}");
        }
        // `upright` は回さない。
        let got = vertical_dash_forms("\u{2015}", TextOrientation::Upright);
        assert!(got.iter().all(|g| !g.1), "{got:?}");
    }

    /// 字ごとの (字, 横倒しか, 列の中央に置くか)。
    fn vertical_marks(text: &str) -> Vec<(char, bool, bool)> {
        vertical_items(DASH, "HayateTestDash", text, TextOrientation::Mixed)
            .iter()
            .filter_map(|item| match item {
                Item::Glyph(g) => Some((g.ch, g.turned, g.flags.centred_across())),
                _ => None,
            })
            .collect()
    }

    /// 罫線の `─`・`━` も、縦用の字形を持たない字体では回して列の中央に置く。横組みは変えない。
    #[test]
    fn vertical_box_rules_are_turned_and_horizontal_ones_are_not() {
        for c in ['\u{2500}', '\u{2501}'] {
            let text = format!("あ{c}{c}い");
            let got = vertical_marks(&text);
            assert!(
                got[1..3].iter().all(|g| (g.0, g.1, g.2) == (c, true, true)),
                "{got:?}"
            );
            let mut fs =
                FontSystem::new_with_locale_and_db("en-US".to_string(), fontdb::Database::new());
            fs.db_mut().load_font_data(DASH.to_vec());
            let mut shaper = Shaper::new(&mut fs);
            let computed = ComputedStyle {
                font_family: Some("HayateTestDash".to_string()),
                ..ComputedStyle::default()
            };
            let style =
                RunStyle::from_computed(&computed, &LayoutSettings::default(), &Default::default());
            let glyphs = shaper.shape(&text, 40.0, false, &style, 0);
            assert_eq!(glyphs.len(), 4);
            assert!(glyphs.iter().all(|g| !g.turned && g.glyph_id != 0));
        }
    }

    /// 和文の `……`・`——` は列の中央に、欧文の中の 1 つの `…`・`—` は基線にそろえる。
    #[test]
    fn marks_in_latin_text_keep_the_baseline() {
        for text in ["あ\u{2026}\u{2026}あ", "あ\u{2014}\u{2014}あ"] {
            let got = vertical_marks(text);
            assert!(got.iter().any(|g| g.1 && g.2), "{text}: {got:?}");
        }
        let serif = include_bytes!("../tests/fonts/HayateTestSerif.ttf");
        for text in ["then\u{2026} it", "well\u{2014}known"] {
            // 明朝の試験の字体はダッシュを持たないので、ダッシュの試験の字体を代わりにする。
            let mut fs =
                FontSystem::new_with_locale_and_db("en-US".to_string(), fontdb::Database::new());
            fs.db_mut().load_font_data(serif.to_vec());
            fs.db_mut().load_font_data(DASH.to_vec());
            let mut shaper = Shaper::new(&mut fs);
            let computed = ComputedStyle {
                font_family: Some("HayateTestSerif".to_string()),
                ..ComputedStyle::default()
            };
            let style =
                RunStyle::from_computed(&computed, &LayoutSettings::default(), &Default::default());
            let mut items = Vec::new();
            push_vertical_text(&mut shaper, text, 40.0, &style, 10, &mut items);
            let mark = items.iter().find_map(|item| match item {
                Item::Glyph(g) if g.ch == '\u{2026}' || g.ch == '\u{2014}' => Some(g),
                _ => None,
            });
            let mark = mark.expect("the mark");
            assert!(mark.turned && !mark.flags.centred_across(), "{text}");
        }
    }

    /// `<em>then</em>… it` の `…` は、区切りの前の欧文の字を見て、欧文の字と同じく横倒しにする。
    #[test]
    fn an_ellipsis_after_an_emphasis_looks_across_the_boundary() {
        let engine = {
            let mut engine = crate::Engine::builder().system_fonts(false).build();
            engine
                .load_user_font_bytes(include_bytes!("../tests/fonts/HayateTestSerif.ttf"))
                .unwrap();
            engine
        };
        let book = crate::book::Inner {
            chapters: vec![crate::book::ChapterPart {
                href: "c.xhtml".into(),
                xhtml: "<html><body><p><em>then</em>\u{2026} it</p></body></html>".into(),
                linear: true,
                ..Default::default()
            }],
            ..Default::default()
        }
        .into_test_book();
        let settings = LayoutSettings {
            writing_mode: Some(crate::WritingMode::Vertical),
            font_family: "HayateTestSerif".into(),
            ..LayoutSettings::default()
        };
        let layout = engine.session(book).unwrap().layout(&settings).unwrap();
        let turned: Vec<bool> = layout
            .pages
            .iter()
            .flat_map(|page| &page.items)
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) if g.source_char() == '\u{2026}' => Some(g.rotate_cw()),
                _ => None,
            })
            .collect();
        assert_eq!(turned, [true]);
    }

    /// `upright` では、送りが 1 字分しか無い縦の合字を 1 字ずつにして、前後と重ねない。
    #[test]
    fn upright_dashes_do_not_overlap() {
        for text in ["\u{2014}\u{2014}", "\u{2015}\u{2015}"] {
            let got = vertical_dash_forms(text, TextOrientation::Upright);
            let advance: f32 = got.iter().map(|g| g.2).sum();
            assert!(advance > 1.6, "{text}: {got:?}");
            assert!(got.iter().all(|g| !g.1), "{text}: {got:?}");
        }
    }

    /// ダッシュや省略記号の多い長い段落でも、調べる字の数は長さに比例する。
    #[test]
    fn the_work_to_place_vertical_marks_grows_with_the_length() {
        for unit in ["\u{2014}\u{2014}あ", "a\u{2026} "] {
            let work = |times: usize| {
                shaper::VERTICAL_MARK_WORK.with(|w| w.set(0));
                vertical_items(
                    DASH,
                    "HayateTestDash",
                    &unit.repeat(times),
                    TextOrientation::Mixed,
                );
                shaper::VERTICAL_MARK_WORK.with(std::cell::Cell::get)
            };
            let (short, long) = (work(200), work(800));
            assert!(short > 0 && long <= short * 5, "{unit}: {short} {long}");
        }
    }

    /// 組み直したダッシュにも、字間はほかの字と同じく 1 度だけ足す。
    #[test]
    fn a_reshaped_dash_takes_the_letter_spacing_once() {
        let advances = |letter_spacing: f32, orientation: TextOrientation| -> Vec<f32> {
            let mut fs =
                FontSystem::new_with_locale_and_db("en-US".to_string(), fontdb::Database::new());
            fs.db_mut().load_font_data(DASH.to_vec());
            let mut shaper = Shaper::new(&mut fs);
            let computed = ComputedStyle {
                font_family: Some("HayateTestDash".to_string()),
                text_orientation: Some(orientation),
                ..ComputedStyle::default()
            };
            let mut style =
                RunStyle::from_computed(&computed, &LayoutSettings::default(), &Default::default());
            std::sync::Arc::make_mut(&mut style.shape).letter_spacing = letter_spacing;
            let mut items = Vec::new();
            let text = "あ\u{2014}\u{2014}あ\u{2015}\u{2015}\u{2026}";
            push_vertical_text(&mut shaper, text, 40.0, &style, 0, &mut items);
            items.iter().map(Item::advance).collect()
        };
        for orientation in [TextOrientation::Mixed, TextOrientation::Upright] {
            let plain = advances(0.0, orientation);
            let spaced = advances(8.0, orientation);
            assert_eq!(plain.len(), spaced.len());
            for (plain, spaced) in plain.iter().zip(&spaced) {
                assert!(
                    (spaced - plain - 8.0).abs() < 0.01,
                    "{orientation:?}: {spaced} {plain}"
                );
            }
        }
    }

    /// 組み直したダッシュも、リンクの中の字のまま。
    #[test]
    fn a_reshaped_dash_stays_in_its_link() {
        let mut fs =
            FontSystem::new_with_locale_and_db("en-US".to_string(), fontdb::Database::new());
        fs.db_mut().load_font_data(DASH.to_vec());
        let mut shaper = Shaper::new(&mut fs);
        let computed = ComputedStyle {
            font_family: Some("HayateTestDash".to_string()),
            ..ComputedStyle::default()
        };
        for orientation in [TextOrientation::Mixed, TextOrientation::Upright] {
            let mut style =
                RunStyle::from_computed(&computed, &LayoutSettings::default(), &Default::default());
            std::sync::Arc::make_mut(&mut style.shape).text_orientation = orientation;
            style.paint.link = Some("x".into());
            let mut items = Vec::new();
            let text = "\u{2014}\u{2014}\u{2015}";
            push_vertical_text(&mut shaper, text, 40.0, &style, 0, &mut items);
            assert!(!items.is_empty());
            for item in &items {
                let Item::Glyph(g) = item else {
                    panic!("字形でない");
                };
                let link = g.deco.as_ref().and_then(|d| d.link.as_deref());
                assert_eq!(link, Some("x"), "{orientation:?}");
            }
        }
    }

    /// 2 つ続く `—` は間で折り返さない。1 つの `—` の前は折り返せる。
    #[test]
    fn a_pair_of_em_dashes_is_not_broken() {
        assert_eq!(
            lines_of("あい\u{2014}\u{2014}う", 3),
            ["あい", "\u{2014}\u{2014}う"]
        );
        assert_eq!(lines_of("あい\u{2014}う", 2), ["あい", "\u{2014}う"]);
    }

    /// 横倒しの数字にはさまれたダッシュは、数字と同じ基線にそろえる。縦中横の数字の間は中央。
    #[test]
    fn a_dash_between_sideways_numbers_keeps_the_baseline() {
        let centred = |text: &str| -> Vec<bool> {
            vertical_marks(text)
                .iter()
                .filter(|g| g.0 == '\u{2014}')
                .map(|g| g.2)
                .collect()
        };
        assert_eq!(centred("1990\u{2014}2000"), [false]);
        assert_eq!(centred("12\u{2014}34"), [true]);
    }

    /// 追い出しで戻る数には上限がある。禁則の字が長く続いても、行は極端に短くならない。
    #[test]
    fn push_out_does_not_empty_a_long_line() {
        let text = format!("あいうえ{}", "」".repeat(30));
        let lines = lines_of(&text, 20);
        assert!(lines[0].chars().count() >= 18, "{lines:?}");
    }

    /// 縦用の字形を持たないリーダーは回し、持つ字体（試験用の明朝）では立てる。
    #[test]
    fn vertical_leaders_turn_only_without_a_vertical_form() {
        let got = vertical_dash_forms("\u{2026}\u{2026}", TextOrientation::Mixed);
        assert_eq!(got.len(), 2);
        assert!(got.iter().all(|g| g.1), "{got:?}");
        let serif = include_bytes!("../tests/fonts/HayateTestSerif.ttf");
        let got = vertical_items(serif, "HayateTestSerif", "\u{2026}", TextOrientation::Mixed);
        assert!(matches!(got.as_slice(), [Item::Glyph(g)] if !g.rotated_in_vertical()),);
    }

    /// `text` を全角 `cells` 字分の行に分けた、行ごとの字。横組みと縦組みで同じ結果であることも見る。
    fn lines_of(text: &str, cells: usize) -> Vec<String> {
        let serif = include_bytes!("../tests/fonts/HayateTestSerif.ttf");
        let mut fs =
            FontSystem::new_with_locale_and_db("en-US".to_string(), fontdb::Database::new());
        fs.db_mut().load_font_data(serif.to_vec());
        let mut shaper = Shaper::new(&mut fs);
        let computed = ComputedStyle {
            font_family: Some("HayateTestSerif".to_string()),
            ..ComputedStyle::default()
        };
        let style =
            RunStyle::from_computed(&computed, &LayoutSettings::default(), &Default::default());
        let mut both = [false, true].map(|vertical| {
            let mut items = Vec::new();
            let push = if vertical {
                push_vertical_text
            } else {
                push_horizontal_text
            };
            push(&mut shaper, text, 40.0, &style, 0, &mut items);
            break_lines(&items, TextAlign::Start, 40.0 * cells as f32 + 0.5, false)
                .iter()
                .map(|line| {
                    line.items
                        .iter()
                        .filter_map(|i| i.first_glyph().map(|g| g.ch))
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
        });
        assert_eq!(both[0], both[1], "{text}");
        std::mem::take(&mut both[0])
    }

    /// 追い出しは、次の行の頭に置ける字まで戻る。「、」の後に行頭に置けない字が続くときに、
    /// 「、」だけを次の行へ送らない。
    #[test]
    fn push_out_never_leaves_a_prohibited_character_at_a_line_head() {
        assert_eq!(lines_of("あいや、……と", 4), ["あい", "や、……", "と"]);
        assert_eq!(lines_of("あいう、」え", 3), ["あい", "う、」", "え"]);
        assert_eq!(lines_of("あいや！？」う", 4), ["あい", "や！？」", "う"]);
        assert_eq!(lines_of("あい「う…", 4), ["あい", "「う…"]);
        // 後ろに何も続かない句読点は、今までどおりぶら下げる。
        assert_eq!(lines_of("あいう。え", 3), ["あいう。", "え"]);
    }

    /// 行頭に置けない字の並びが行より長いときは、行の外へ伸ばし続けずに切る。
    #[test]
    fn a_prohibited_run_longer_than_the_line_is_broken() {
        let lines = lines_of("あい、」」う", 2);
        assert_eq!(lines.concat(), "あい、」」う");
        assert!(lines.iter().all(|l| l.chars().count() <= 3), "{lines:?}");
    }

    /// 欧文の中の `…` は横倒し、和文の `……` と和文の中の `…` は立てる。
    #[test]
    fn a_single_ellipsis_in_latin_text_is_turned() {
        let serif = include_bytes!("../tests/fonts/HayateTestSerif.ttf");
        let turned = |text: &str| -> Vec<bool> {
            vertical_items(serif, "HayateTestSerif", text, TextOrientation::Mixed)
                .iter()
                .filter_map(|item| match item {
                    Item::Glyph(g) if g.ch == '\u{2026}' => Some(g.rotated_in_vertical()),
                    _ => None,
                })
                .collect()
        };
        for text in [
            "then\u{2026} it",
            "\u{2026}and",
            "the end\u{2026}",
            "A \u{2026} B",
            "door\u{2026}と",
            "OK\u{2026}。",
            "OK\u{2026}」と",
        ] {
            assert_eq!(turned(text), [true], "{text}");
        }
        for text in [
            "あ\u{2026}い",
            "「\u{2026}OK」",
            "残り3\u{2026}",
            "そして\u{2026}then",
        ] {
            assert_eq!(turned(text), [false], "{text}");
        }
        assert_eq!(turned("OK\u{2026}\u{2026}"), [false, false]);
    }

    /// `‘’` は縦用の字形が無いので、字体に関わらず回す。
    #[test]
    fn vertical_single_quotes_are_turned() {
        for (font, family) in [
            (QUOTE_VERT, "HayateTestQuoteVert"),
            (QUOTE_NONE, "HayateTestQuoteNone"),
        ] {
            let got =
                vertical_glyph_forms(font, family, "\u{2018}\u{2019}", TextOrientation::Mixed);
            assert_eq!(got.len(), 2, "{family}");
            assert!(
                got.iter().all(|(_, _, turned, _)| *turned),
                "{family}: {got:?}"
            );
        }
        assert!(rotate_in_vertical('\u{2018}') && rotate_in_vertical('\u{2019}'));
        // 二重引用符と、そのほかの一般句読点は、今までどおり立てる（`“”` は字形を引く所で決める）。
        assert!(!rotate_in_vertical('\u{201c}') && !rotate_in_vertical('\u{2014}'));
    }

    /// 字体の選び方を、字の幅ではなく選ばれた字体で確かめる（テストの字体の一覧には
    /// 試験用の字体 1 つしか無く、OS の字体に頼れない）。
    #[test]
    fn font_family_list_picks_the_first_installed_font_or_generic() {
        let mut fs =
            FontSystem::new_with_locale_and_db("en-US".to_string(), fontdb::Database::new());
        fs.db_mut()
            .load_font_data(include_bytes!("../tests/fonts/HayateTestSerif.ttf").to_vec());
        let installed = fs
            .db()
            .faces()
            .next()
            .and_then(|face| face.families.first().map(|(name, _)| name.clone()))
            .expect("試験用の字体が 1 つある");
        let mut shaper =
            Shaper::new(&mut fs).with_body_family(&LayoutSettings::default().font_family);
        let pick = |shaper: &mut Shaper, list: &str| -> String {
            let style = ComputedStyle {
                font_family: Some(list.to_string()),
                ..ComputedStyle::default()
            };
            let run =
                RunStyle::from_computed(&style, &LayoutSettings::default(), &Default::default());
            match &shaper.usable_family(&run.shape) {
                FamilyChoice::Name(name) => format!("name:{name}"),
                FamilyChoice::Book { name, .. } => format!("name:{name}"),
                FamilyChoice::Body => "body".to_string(),
                FamilyChoice::Serif => "serif".to_string(),
                FamilyChoice::SansSerif => "sans-serif".to_string(),
                FamilyChoice::Monospace => "monospace".to_string(),
                FamilyChoice::Cursive => "cursive".to_string(),
                FamilyChoice::Fantasy => "fantasy".to_string(),
                FamilyChoice::Math => "math".to_string(),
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
            format!("name:{installed}")
        );
        // 先頭の字体があれば、後ろは見ない。
        assert_eq!(
            pick(&mut shaper, &format!("{installed}, monospace")),
            format!("name:{installed}")
        );
        // 総称だけのときも、そのまま。
        assert_eq!(pick(&mut shaper, "monospace"), "monospace");
        // `math` は式の字体の総称で、式の外の字では飛ばす。引用符で囲めば名前。
        assert_eq!(pick(&mut shaper, "math, monospace"), "monospace");
        let listed = |list: &str| {
            let style = ComputedStyle {
                font_family: Some(list.to_string()),
                ..ComputedStyle::default()
            };
            let settings = LayoutSettings::default();
            let run = RunStyle::from_computed(&style, &settings, &Default::default());
            matches!(run.shape.family, FamilyChoice::Math)
        };
        assert!(listed("math, monospace"));
        assert!(!listed("\"math\", monospace"));
        // どれも無いときは、本文の家族。ここでは明朝も無いので、本文の設定（`serif`）に名前が無い空の
        // 名前のまま（あとは代わりの字体の探し方に任せる）。
        assert_eq!(pick(&mut shaper, "A, B"), "name:");
    }
    /// 章を読み、タグが `tag` の要素を、根の下に（同じ親の節の下に）順に覚えへ入れたときの節の番号。
    /// 同じ番号は、覚えが同じ要素とみなして節を共有したこと。
    fn share_a_node(xhtml: &str, rel: crate::css::SelectorRelations, tag: &str) -> Vec<u32> {
        let (_, table, _) = crate::html::parse_blocks_for_layout(xhtml, "c.xhtml", rel, false);
        let mut cache = StyleCache::new();
        table
            .ids_for_test(tag)
            .into_iter()
            .map(|row| cache.child(&table, u32::MAX, row, false, ComputedStyle::default))
            .collect()
    }

    fn all_relations() -> crate::css::SelectorRelations {
        crate::css::SelectorRelations::all()
    }

    /// スタイルの覚えは、関係の一覧の中身が違う要素を、同じ節にしない（長さが同じでも）。
    /// 兄弟の数・並び・`:has()` が読む子・`:nth-last-child` が読む数だけが違う、よく似た要素。
    #[test]
    fn style_cache_keeps_lookalike_elements_with_different_relations_apart() {
        // 前の兄弟の種類だけが違う。
        let nodes = share_a_node(
            "<div><h1>a</h1><p>x</p></div><div><h2>a</h2><p>x</p></div>",
            all_relations(),
            "p",
        );
        assert_ne!(nodes[0], nodes[1], "前の兄弟の種類");
        // 次の兄弟の種類だけが違う。
        let nodes = share_a_node(
            "<div><p>x</p><b>a</b></div><div><p>x</p><i>a</i></div>",
            all_relations(),
            "p",
        );
        assert_ne!(nodes[0], nodes[1], "次の兄弟の種類");
        // 前の兄弟の並びだけが違う。
        let nodes = share_a_node(
            "<div><h1>a</h1><h2>a</h2><p>x</p></div><div><h2>a</h2><h1>a</h1><p>x</p></div>",
            all_relations(),
            "p",
        );
        assert_ne!(nodes[0], nodes[1], "兄弟の並び");
        // `:has()` が読む子だけが違う。
        let nodes = share_a_node(
            "<div><p><b>x</b></p></div><div><p><i>x</i></p></div>",
            all_relations(),
            "p",
        );
        assert_ne!(nodes[0], nodes[1], "子の種類");
        // `:nth-last-child` が読む兄弟の数だけが違う（先頭の p どうし）。
        let nodes = share_a_node(
            "<div><p>a</p><p>b</p></div><div><p>a</p><p>b</p><p>c</p></div>",
            all_relations(),
            "p",
        );
        assert_ne!(nodes[0], nodes[2], "兄弟の数");
    }

    /// 前の兄弟が、別の親の下の「先頭の同じ要素」のときは、同じ節を共有する（覚えが効く）。
    #[test]
    fn style_cache_shares_a_node_between_lookalike_elements() {
        let rel = crate::css::SelectorRelations {
            prev_siblings: true,
            next_siblings: true,
            has_tree: false,
            br_order: false,
            positional: false,
        };
        let nodes = share_a_node(
            "<div><h1>a</h1><p>x</p></div><div><h1>a</h1><p>x</p></div>",
            rel,
            "p",
        );
        assert_eq!(nodes[0], nodes[1]);
        // 関係を引かないスタイルシートでは、位置と数が同じ要素は、章の中のどこにあっても同じ節。
        let nodes = share_a_node(
            "<div><p>x</p></div><div><p>x</p></div>",
            crate::css::SelectorRelations::default(),
            "p",
        );
        assert_eq!(nodes[0], nodes[1]);
    }

    /// 途中の `<body>`: 読みの鎖は `body` の行を置き直すが、木は開いている要素の子にする。
    /// 鎖の親が同じで、関係だけが違う `body` の行が並ぶ。
    fn mid_body_chapter(n: usize) -> String {
        let mut xhtml = String::from("<html><body>");
        for k in 0..n {
            // 子の種類を 2 通りに振り分ける（値は同じで、関係の中身だけが違う）。
            if k % 2 == 0 {
                xhtml.push_str("<div><body><b>x</b><i>y</i></div>");
            } else {
                xhtml.push_str("<div><body><i>x</i><b>y</b></div>");
            }
        }
        xhtml.push_str("</body></html>");
        xhtml
    }

    /// 深さの上限の帯: 読みの鎖は `html`・`body` を含めて 256 で、木は 1 段深く積む。
    /// 帯の要素の子（`q`）は、同じ鎖の親の下の、位置 1 の要素になる。
    fn depth_band_chapter(n: usize) -> String {
        let mut xhtml = String::from("<html><body>");
        xhtml.push_str(&"<div>".repeat(253));
        for k in 0..n {
            if k % 2 == 0 {
                xhtml.push_str("<span><q>か</q><b>x</b></span>");
            } else {
                xhtml.push_str("<span><q>か</q><i>x</i></span>");
            }
        }
        xhtml.push_str(&"</div>".repeat(253));
        xhtml.push_str("</body></html>");
        xhtml
    }

    /// 章を読み、タグが `tag` の行を覚えへ順に入れる。節の番号と、覚えを返す。
    /// `same_hash` が真なら、全部の行を同じ hash で引く（等しさだけが分け方を決める）。
    fn fill_cache(xhtml: &str, tag: &str, same_hash: bool) -> (Vec<u32>, StyleCache, ElemTable) {
        let (_, table, _) =
            crate::html::parse_blocks_for_layout(xhtml, "c.xhtml", all_relations(), false);
        let mut cache = StyleCache::new();
        let nodes = table
            .ids_for_test(tag)
            .into_iter()
            .map(|row| {
                if same_hash {
                    cache.child_with_key(&table, u32::MAX, row, 7, None, ComputedStyle::default)
                } else {
                    cache.child(&table, u32::MAX, row, false, ComputedStyle::default)
                }
            })
            .collect();
        (nodes, cache, table)
    }

    /// 同じ節に入った行どうしは、要素として等しい（共有が結果を変えない）。
    fn assert_sharing_is_sound(nodes: &[u32], table: &ElemTable, tag: &str) {
        let rows = table.ids_for_test(tag);
        let mut first: HashMap<u32, usize> = HashMap::new();
        for (i, &node) in nodes.iter().enumerate() {
            let j = *first.entry(node).or_insert(i);
            assert!(
                table.get(rows[i]) == table.get(rows[j]),
                "{tag} の {j} 番目と {i} 番目が、等しくないのに同じ節になった"
            );
        }
    }

    /// 鎖の親が同じで、関係だけが違う要素（途中の `<body>`、深さの帯の `q`）は、別の節になる。
    /// 関係の等しさ（と hash）が、ふつうの木では効かない形（鎖の親と木の親が食い違う形）で効くことの試験。
    #[test]
    fn style_cache_keeps_lookalikes_apart_where_the_chain_and_the_tree_disagree() {
        // 通常の hash（hash の印が分ける）と、hash を全部重ねた形（等しさだけが分ける）の両方で確かめる。
        for same_hash in [false, true] {
            // 途中の `<body>`: 子が `b`・`i` の行と、`i`・`b` の行。
            let xhtml = mid_body_chapter(6);
            let (nodes, _, table) = fill_cache(&xhtml, "body", same_hash);
            // 本物の `body` に続いて、途中の `body` が 6 つ（読みが `body` の行を置き直すぶん、行は多い）。
            assert!(nodes.len() >= 7, "body の行が {} しかない", nodes.len());
            let mids = &nodes[nodes.len() - 6..];
            let distinct: std::collections::HashSet<_> = mids.iter().collect();
            assert_eq!(
                distinct.len(),
                mids.len(),
                "途中の body は 1 つずつ別の節（hash を重ねた: {same_hash}）"
            );
            assert_sharing_is_sound(&nodes, &table, "body");
            // 深さの帯: 子の `q` は、次の兄弟が `b` の行と `i` の行。
            let xhtml = depth_band_chapter(6);
            let (nodes, _, table) = fill_cache(&xhtml, "q", same_hash);
            // `q` 1 つにつき 2 行で、1 行は `q` そのもの、もう 1 行は関係を持たない行（全部が 1 つの節を共有する）。
            let own: Vec<u32> = nodes.iter().copied().step_by(2).collect();
            let distinct: std::collections::HashSet<_> = own.iter().collect();
            assert_eq!(own.len(), 6);
            assert_eq!(
                distinct.len(),
                own.len(),
                "帯の q は 1 つずつ別の節（hash を重ねた: {same_hash}）"
            );
            assert_sharing_is_sound(&nodes, &table, "q");
        }
    }

    /// 似た要素が大量に並んでも、覚えが同じ hash の節と比べる数は、要素の数の 2 乗に増えない。
    /// 秒ではなく比べた回数を数えるので、機械の揺れで落ちない。
    #[test]
    fn style_cache_compares_do_not_grow_quadratically_with_lookalikes() {
        for (name, chapter, tag) in [
            (
                "途中の body",
                mid_body_chapter as fn(usize) -> String,
                "body",
            ),
            ("深さの帯", depth_band_chapter as fn(usize) -> String, "q"),
        ] {
            let small = fill_cache(&chapter(1_000), tag, false).1.compares;
            let large = fill_cache(&chapter(2_000), tag, false).1.compares;
            // 要素 1 つあたりの比べが、定数（hash が重ならない形では、ほぼ 0）に収まる。
            assert!(
                large <= 2 * small + 2_000,
                "{name}: 1,000 個で {small} 回、2,000 個で {large} 回（2 乗で増えている）"
            );
            assert!(large <= 2_000 * 4, "{name}: 2,000 個で {large} 回は多い");
        }
    }

    /// hash が全部重なっても、1 回の引きで比べる数は上限（`MAX_SAME_HASH_COMPARES`）まで。
    /// 上限に達したら新しい節を作る。共有が減るだけで、等しくない要素が同じ節になることはない。
    #[test]
    fn style_cache_caps_the_comparisons_when_every_hash_collides() {
        let n = 400;
        let xhtml = mid_body_chapter(n);
        let (_, table, _) =
            crate::html::parse_blocks_for_layout(&xhtml, "c.xhtml", all_relations(), false);
        let rows = table.ids_for_test("body");
        let mut cache = StyleCache::new();
        let nodes: Vec<u32> = rows
            .iter()
            .map(|&row| {
                cache.child_with_key(&table, u32::MAX, row, 7, None, ComputedStyle::default)
            })
            .collect();
        assert!(
            cache.compares <= (rows.len() * MAX_SAME_HASH_COMPARES) as u64,
            "比べた回数 {} は、行の数 × 上限を超えた",
            cache.compares
        );
        assert!(cache.capped > 0, "上限に当たる形のはずが、当たらなかった");
        assert_sharing_is_sound(&nodes, &table, "body");
        // 同じ行を引き直すと、同じ節に戻る（行ごとの覚え）。
        let again =
            cache.child_with_key(&table, u32::MAX, rows[0], 7, None, ComputedStyle::default);
        assert_eq!(again, nodes[0]);
    }

    /// 位置を見る指定が無いシートでは、同じ形の兄弟はスタイルを分け合い、節は分けたままにする。
    #[test]
    fn style_cache_lets_alike_siblings_share_a_style_without_sharing_a_node() {
        let (_, table, _) = crate::html::parse_blocks_for_layout(
            "<html><body><p><b>1</b><b>2</b><b class=\"a\">3</b></p></body></html>",
            "c.xhtml",
            crate::css::SelectorRelations::default(),
            false,
        );
        for (position_free, shared) in [(true, true), (false, false)] {
            let mut cache = StyleCache::new();
            let nodes: Vec<u32> = table
                .ids_for_test("b")
                .into_iter()
                .map(|row| {
                    cache.child(&table, u32::MAX, row, position_free, ComputedStyle::default)
                })
                .collect();
            assert!(nodes[0] != nodes[1] && nodes[1] != nodes[2]);
            let style = |i: usize| &cache.nodes[nodes[i] as usize].2;
            assert_eq!(std::sync::Arc::ptr_eq(style(0), style(1)), shared);
            assert!(!std::sync::Arc::ptr_eq(style(0), style(2)));
        }
    }

    /// 親どうしがスタイルを分け合っていれば、同じ形の子も分け合う。親の節は違っても、鎖の中身が
    /// 位置のほかは同じだから。
    #[test]
    fn style_cache_lets_children_of_alike_parents_share_a_style() {
        let (_, table, _) = crate::html::parse_blocks_for_layout(
            "<html><body><p><b><i>1</i></b><b><i>2</i></b><b class=\"a\"><i>3</i></b></p></body></html>",
            "c.xhtml",
            crate::css::SelectorRelations::default(),
            false,
        );
        for (position_free, shared) in [(true, true), (false, false)] {
            let mut cache = StyleCache::new();
            let mut node = |row, parent| {
                cache.child(&table, parent, row, position_free, ComputedStyle::default)
            };
            let parents: Vec<u32> = table
                .ids_for_test("b")
                .into_iter()
                .map(|row| node(row, u32::MAX))
                .collect();
            let children: Vec<u32> = table
                .ids_for_test("i")
                .into_iter()
                .zip(&parents)
                .map(|(row, &parent)| node(row, parent))
                .collect();
            let style = |i: usize| &cache.nodes[children[i] as usize].2;
            assert_eq!(std::sync::Arc::ptr_eq(style(0), style(1)), shared);
            assert!(!std::sync::Arc::ptr_eq(style(0), style(2)));
        }
    }

    /// 兄弟の位置や並びを見るセレクタがあれば、位置の違う要素にスタイルを分け合わせない。
    #[test]
    fn selectors_that_look_at_siblings_keep_styles_apart() {
        let free = |css: &str| {
            crate::css::StyleSheet::parse(css)
                .selector_relations()
                .position_free()
        };
        for css in [
            "p { color: red }",
            "div p, .a > b:not(.c):lang(ja) { color: red }",
        ] {
            assert!(free(css), "{css}");
        }
        for css in [
            "li:first-child { color: red }",
            "li:last-of-type { color: red }",
            "p:only-child { color: red }",
            "p:nth-child(2n) { color: red }",
            "p:not(:first-of-type) { color: red }",
            "div :is(p, li:nth-last-child(1)) b { color: red }",
            "a + b { color: red }",
            "a ~ b { color: red }",
            "p:has(img) { color: red }",
        ] {
            assert!(!free(css), "{css}");
        }
    }

    /// ふつうの章（合成の章の全部）では、同じ hash の節が上限に届かない。
    #[test]
    fn style_cache_never_reaches_the_comparison_cap_on_ordinary_chapters() {
        for (name, _, xhtml) in crate::html_structure_tests::items() {
            let (_, table, _) =
                crate::html::parse_blocks_for_layout(&xhtml, "c.xhtml", all_relations(), false);
            let mut cache = StyleCache::new();
            for i in 0..table.len() {
                let row = ElemId::from_index_for_test(i);
                cache.child(&table, u32::MAX, row, false, ComputedStyle::default);
            }
            assert_eq!(cache.capped, 0, "{name}: 比べる数の上限に当たった");
        }
    }
}
