//! Display list: the backend-neutral output of layout.
//!
//! Coordinates are in page space, origin at the top-left, unit is the
//! same abstract pixel used by [`crate::LayoutSettings`]. A renderer
//! (tiny-skia, Slint, wgpu, ...) consumes a [`Page`] and rasterises its
//! glyphs with the page's fonts ([`Page::fonts`]).
//!
//! The unit is the CSS pixel, and a page is not tied to a screen's density:
//! a renderer draws it at a scale (device pixels per page unit) of its own,
//! which is **not** applied to the numbers here. Everything that answers
//! "where on the page" ([`Page::image_at_point`], [`Page::position_at_point`],
//! the rectangles of [`LinkArea`]) takes and gives page units, so a point that
//! comes from a device (a click, a touch) is divided by the scale before it is
//! used, and a rectangle is multiplied by the scale to draw it.

use crate::ligature;
use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use crate::color::Color;
use crate::fonts::{FontId, FontWeight, GlyphFlags};
use crate::location::{BookPosition, BookRange, ChapterRange, CharOffset, TextRange};
use crate::WritingMode;

mod group;
mod packed;
mod page_items;
mod text_layer;
mod turn;
mod walk;
pub(crate) use walk::PlacedChars;
mod view;

pub use group::{GroupEffects, Layer};
pub(crate) use page_items::PageItems;
pub use turn::PageTurn;
use view::Entry;

/// ページから読む字 1 つ。飾りはページから借りる。
type PageGlyph<'a> = GlyphPlacement<Option<&'a Arc<DisplayEffects>>>;
pub use view::{Glyph, GlyphRun, Item, Items, RectView};

/// One laid-out page.
///
/// Read it with the methods: [`items`](Page::items) is what to draw,
/// [`links`](Page::links) where the links are, [`range`](Page::range) which
/// part of the book's text it holds.
///
/// ```
/// use hayate_kumihan::{Color, Page, Rect, RectPlacement};
///
/// let mut page = Page::new((600.0, 800.0)).with_background(Some(Color::rgb(250, 248, 240)));
/// page.push_rect(RectPlacement::new(Rect::new(0.0, 0.0, 600.0, 4.0), Color::rgb(0, 0, 0)));
/// assert_eq!(page.items().count(), 1);
/// assert_eq!((page.width(), page.height()), (600.0, 800.0));
/// ```
///
/// The fields are private:
///
/// ```compile_fail
/// let mut page = hayate_kumihan::Page::new((600.0, 800.0));
/// page.width = 300.0;
/// ```
///
/// A page keeps the fonts of its book alive: they stay in the engine's
/// [`Fonts`](crate::Fonts) until the session and every page laid out by it
/// (and every clone of such a page) are dropped. It also keeps the user fonts
/// its glyphs use, so [`Engine::remove_user_font`](crate::Engine::remove_user_font)
/// does not change what it draws.
#[derive(Clone)]
pub struct Page {
    pub(crate) width: f32,
    pub(crate) height: f32,
    // 本文を組む区画。`Debug` には出さない。
    pub(crate) content: Rect,
    // 描く順（後ろが上）。
    pub(crate) items: PageItems,
    // 項目の範囲に 1 度に掛ける効果。
    pub(crate) groups: group::Groups,
    pub(crate) links: Vec<LinkArea>,
    // 置いた順の行。項目や矩形を動かすときは一緒に動かす（`shift_from`）。
    pub(crate) lines: Vec<LineBox>,
    // 絵の上の字の位置。ふつうは空で、見開きでも 2 つまで。描く項目は持たない。
    pub(crate) text_layers: Vec<text_layer::TextLayer>,
    // 何文字かを受け持つ字形の分け方。同じ組版の同じ章のページが分け合う。合字の無い章は `None`。
    // `Debug` には出さない。
    pub(crate) ligatures: Option<Arc<ligature::Table>>,
    pub(crate) chapter_index: usize,
    pub(crate) char_start: CharOffset,
    pub(crate) char_end: CharOffset,
    /// 書いた順と違う所へ移して置いた字（表の先頭へ移した `thead`、末尾へ移した `tfoot` の行）の
    /// 範囲。`char_start` と `char_end` には含めない。無いページは何も確保しない。
    pub(crate) moved: Box<[(CharOffset, CharOffset)]>,
    /// [`Page::resume_position`] の位置が `char_start` と違うページの値（`location::resume_points`）。
    pub(crate) resume: Option<Option<crate::location::ResumePoint>>,
    pub(crate) vertical: bool,
    // 行が、いつもの逆に進む（縦は左から右へ、横は下から上へ）。
    pub(crate) lines_reversed: bool,
    // 行を、いつもの逆に読む（縦は下から上へ、横は右から左へ）。
    pub(crate) inline_reversed: bool,
    pub(crate) background: Option<Color>,
    // 章の違う字のページを合わせた見開きだけが持つ、字のページごとの章と向き。項目の
    // `DisplayEffects::spread_page` が 1 から数えて指す。ほかのページは空（確保しない）。
    pub(crate) spread_pages: Vec<SpreadPage>,
    /// The fonts of the book this page was laid out from, kept while the page
    /// lives. Not part of what a page says: it is left out of `Debug`.
    pub(crate) lease: Option<Arc<crate::fonts::FontLease>>,
    /// このページの字が使う利用者の字体の持ち手。字体を外しても、ページが残る間は描ける。
    pub(crate) user_fonts: Option<Arc<[Arc<crate::fonts::UserFontHold>]>>,
    /// 組版が次のページへ移ったときに、行の箱が本文の区画の始めから使っていた長さ。
    /// スクロールの帯をつなぐのに使う。ページの中身ではないので、`Debug` には出さない。
    pub(crate) flow_used: f32,
}

/// 章の違うページを合わせた見開きの、字のページ 1 枚。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SpreadPage {
    pub(crate) chapter: usize,
    /// このページの字を読み進む向き。ページを回すときは一緒に回す。行の進む向きは、見開きで
    /// 1 つの [`Page::flow`] が持つ（当たりの判定と矩形は、行の進む向きを使わない）。
    pub(crate) inline: FlowDirection,
    /// このページが出す本文の範囲。
    pub(crate) text: TextRange,
}

impl fmt::Debug for Page {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut page = f.debug_struct("Page");
        // 既定の向きのページには出さない。
        if self.lines_reversed || self.inline_reversed {
            page.field("flow", &self.flow());
        }
        if !self.spread_pages.is_empty() {
            page.field("spread_pages", &self.spread_pages);
        }
        page.field("width", &self.width)
            .field("height", &self.height)
            .field("items", &self.items)
            .field("links", &self.links)
            .field("lines", &self.lines)
            .field("chapter_index", &self.chapter_index)
            .field("char_start", &self.char_start)
            .field("char_end", &self.char_end)
            .field("vertical", &self.vertical)
            .field("background", &self.background)
            .finish()
    }
}

/// 合字 `g` を `split` で分けた部分の、描く順で `drawn` 番目の矩形。字間の空きは、終わりの部分に入る。
fn part_rect(g: &PageGlyph<'_>, split: &ligature::Split, vertical: bool, drawn: usize) -> Rect {
    let cell = g.cell();
    // 丸ごと回した字のうち、字の始めの側が行の終わりの側に来る物は、反対の端から数える。
    let from_end = match g.orientation() {
        GlyphOrientation::TurnedLeft => vertical,
        GlyphOrientation::TurnedRight => !vertical,
        GlyphOrientation::Upright | GlyphOrientation::Sideways => false,
    };
    let (start, length) = if vertical {
        (cell.y, cell.height)
    } else {
        (cell.x, cell.width)
    };
    let count = split.chars.len();
    // 描く順の部分の境。
    let cut = |i: usize| match i {
        0 => start,
        i if i >= count => start + length,
        i => {
            let equal = split.advance * i as f32 / count as f32;
            let from_start = split.carets.as_ref().map_or(equal, |carets| {
                carets.get(i - 1).copied().unwrap_or(split.advance)
            });
            start + (from_start * g.font_size).min(length)
        }
    };
    let (mut near, mut far) = (cut(drawn), cut(drawn + 1));
    if from_end {
        (near, far) = (2.0 * start + length - far, 2.0 * start + length - near);
    }
    if vertical {
        Rect::new(cell.x, near, cell.width, far - near)
    } else {
        Rect::new(near, cell.y, far - near, cell.height)
    }
}

/// 字の範囲で引ける行の一覧。行の字を次々に引くときに、行の数だけなめない。
struct LineLookup<'a> {
    lines: &'a [LineBox],
    /// 行の番号を、範囲の始まりの順に並べた物。
    by_start: Vec<usize>,
    /// `by_start` のそこまでの行の、範囲の終わりの最も大きいもの。
    reach: Vec<u32>,
}

impl<'a> LineLookup<'a> {
    fn new(lines: &'a [LineBox]) -> Self {
        let mut by_start: Vec<usize> = (0..lines.len()).collect();
        by_start.sort_by_key(|&i| lines[i].start);
        let reach = by_start
            .iter()
            .scan(0, |most, &i| {
                *most = lines[i].end.max(*most);
                Some(*most)
            })
            .collect();
        Self {
            lines,
            by_start,
            reach,
        }
    }

    /// [`Page::line_holding`] と同じ行。章の違うページを合わせたものは、`chapter` に字の章を
    /// 渡し、その章の行から引く（相手のページの行の箱が字を囲むことがある）。
    fn holding(&self, glyph: &PageGlyph<'_>, chapter: Option<usize>) -> Option<&'a LineBox> {
        self.holding_index(glyph, chapter)
            .map(|line| &self.lines[line])
    }

    /// [`LineLookup::holding`] の行の番号。
    fn holding_index(&self, glyph: &PageGlyph<'_>, chapter: Option<usize>) -> Option<usize> {
        let offset = glyph.char_offset;
        let started = self
            .by_start
            .partition_point(|&i| self.lines[i].start <= offset);
        let mut found = None;
        for at in (0..started).rev() {
            if self.reach[at] <= offset {
                break;
            }
            let line = self.by_start[at];
            if found.is_none_or(|f| line > f)
                && chapter.is_none_or(|c| self.lines[line].range().chapter_index() == c)
                && self.lines[line].has_glyph(glyph)
            {
                found = Some(line);
            }
        }
        found
    }
}

/// 合字の 1 つの部分（[`Page::parts`]）。
struct Part {
    from: usize,
    to: usize,
    rect: Rect,
}

/// One line of a laid-out page: a row, or a column in vertical writing. See
/// [`Page::lines`].
///
/// A line does not say which paragraph, table cell or column it belongs to; the
/// lines of all of them are in one list, and only their boxes tell them apart.
#[derive(Clone, Debug, PartialEq)]
pub struct LineBox {
    rect: Rect,
    text: Rect,
    // `ChapterRange::DETACHED` は `u32::MAX` で持つ。章の番号はそれより小さい。
    chapter: u32,
    start: u32,
    end: u32,
    flags: u8,
}

const LINE_VERTICAL: u8 = 1;
const LINE_ENDS_PARAGRAPH: u8 = 2;
/// 強制の改行が作る空行で、範囲がその改行の位置。
const LINE_BLANK: u8 = 4;
/// 本文の字に数えない改行（CSS の `white-space` が保つ改行）が作る空行で、範囲が次の字の位置。
const LINE_UNCOUNTED_BLANK: u8 = 8;
/// 行の字を、横なら右から左へ、縦なら下から上へ読む。
const LINE_REVERSED: u8 = 16;
/// 行の印の全部。印を足すときはここにも足す。
const LINE_FLAGS: [u8; 5] = [
    LINE_VERTICAL,
    LINE_ENDS_PARAGRAPH,
    LINE_BLANK,
    LINE_UNCOUNTED_BLANK,
    LINE_REVERSED,
];
// 行の印の位は重ならない。
const _: () = {
    let (mut all, mut at) = (0u8, 0);
    while at < LINE_FLAGS.len() {
        all |= LINE_FLAGS[at];
        at += 1;
    }
    assert!(all.count_ones() as usize == LINE_FLAGS.len());
};

// 本文の字形を引いた数。手間がページの字の数に比例することを試験で確かめる。
#[cfg(test)]
thread_local! {
    pub(crate) static GLYPH_VISITS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

/// [`Page::push_line`] の、空行の改行の位置が無いことの印。
pub(crate) const NO_BREAK_OFFSET: u32 = u32::MAX;
/// 改行の位置のこのビットは、改行が本文の字に数えないもので、残りが次の字の位置であることを表す。
pub(crate) const UNCOUNTED_BREAK: u32 = 1 << 31;

impl LineBox {
    /// The box of the line. Along the line it covers the whole length the line
    /// was broken to, and more when text runs past it; across the line it
    /// covers the line's share of the line pitch, so that the lines of a
    /// paragraph meet without gaps. A formula taller than the text can reach
    /// below the box, into the space over the letters of the next line.
    pub fn rect(&self) -> Rect {
        self.rect
    }

    /// The smallest rectangle around the cells of the glyphs of the line whose
    /// [role](crate::Glyph::role) is [`GlyphRole::Base`], where the alignment
    /// put them: ruby readings, emphasis marks, list markers and a hyphen added
    /// at the end of the line are not of that role. A line without such glyphs
    /// has a rectangle of no size at the start of its box.
    pub fn text_rect(&self) -> Rect {
        self.text
    }

    /// The characters of the chapter's text on this line. Ruby readings and
    /// list markers are not counted. A line without text has an empty range.
    /// The ranges of two lines can overlap, as when one formula is broken over
    /// them. A blank line made by a forced line break, such as the second of
    /// `<br/><br/>`, has an empty range at the position of that break, when the
    /// break is within [`Page::range`].
    ///
    /// A newline of a `pre`, `listing` or `textarea` element is counted in the
    /// chapter's text, so it is a forced line break as above. A newline that
    /// only CSS keeps (`white-space: pre`, `pre-wrap` or `pre-line` on another
    /// element) is not counted. A blank line made by it has an empty range at
    /// the position of the character after it, or at the end of the text when
    /// none follows, so that consecutive blank lines have the same range and
    /// are told apart by their place in [`Page::lines`].
    ///
    /// The place of another empty range says little: it is where the line
    /// placed before ended, which can be in another box.
    pub fn range(&self) -> ChapterRange {
        let chapter = match self.chapter {
            u32::MAX => ChapterRange::DETACHED,
            chapter => chapter as usize,
        };
        ChapterRange::new(
            chapter,
            TextRange::new(
                CharOffset::new(self.start as usize),
                CharOffset::new(self.end as usize),
            ),
        )
    }

    /// The direction the line was set in.
    pub fn writing_mode(&self) -> WritingMode {
        if self.flags & LINE_VERTICAL != 0 {
            WritingMode::Vertical
        } else {
            WritingMode::Horizontal
        }
    }

    /// Which way the line runs: left to right or right to left for a row, and
    /// top to bottom or bottom to top for a column. Text of the other direction
    /// of the bidirectional algorithm runs against it. A row runs right to
    /// left only on a page that was turned as a whole.
    pub fn inline_direction(&self) -> FlowDirection {
        inline_flow(
            self.flags & LINE_VERTICAL != 0,
            self.flags & LINE_REVERSED != 0,
        )
    }

    /// Whether this is the last line of its paragraph, or the line before a
    /// forced line break.
    pub fn ends_paragraph(&self) -> bool {
        self.flags & LINE_ENDS_PARAGRAPH != 0
    }

    /// `offset` の改行が作った空行か。
    fn is_blank_at(&self, offset: usize) -> bool {
        self.flags & LINE_BLANK != 0 && self.start as usize == offset && self.end == self.start
    }

    fn holds(&self, offset: usize) -> bool {
        offset >= self.start as usize && offset < self.end as usize
    }

    /// 回したページの、左か上へ読み進む行か。
    fn is_reversed(&self) -> bool {
        self.flags & LINE_REVERSED != 0
    }

    /// この行に置いた本文の字形か。字の範囲と、字のマスの中心が行の箱にあることで見分ける。
    fn has_glyph(&self, glyph: &PageGlyph<'_>) -> bool {
        let cell = glyph.cell();
        // `alttext` の式は、行の下へ出たり列より広かったりして行の箱から出るので、行の向きに
        // よらず、行に置いた字形の囲みで見分ける。行どうしの字は重ならないので、次の行の囲みには
        // 入らない。
        let area = match glyph.described() {
            true => self.text,
            false => self.rect,
        };
        self.holds(glyph.char_offset as usize)
            && area.contains((cell.x + cell.width / 2.0, cell.y + cell.height / 2.0))
    }

    /// 箱と字の矩形を `area` の中に切る。箱が全部 `area` の外なら `false`。
    pub(crate) fn clip_to(&mut self, area: Rect) -> bool {
        let right = area.x + area.width;
        let bottom = area.y + area.height;
        let r = self.rect;
        if !(r.x < right && r.y < bottom && r.x + r.width > area.x && r.y + r.height > area.y) {
            return false;
        }
        for rect in [&mut self.rect, &mut self.text] {
            let x = rect.x.clamp(area.x, right);
            let y = rect.y.clamp(area.y, bottom);
            *rect = Rect::new(
                x,
                y,
                (rect.x + rect.width).clamp(area.x, right) - x,
                (rect.y + rect.height).clamp(area.y, bottom) - y,
            );
        }
        true
    }

    fn translate(&mut self, dx: f32, dy: f32) {
        for rect in [&mut self.rect, &mut self.text] {
            rect.x += dx;
            rect.y += dy;
        }
    }

    fn scale_translate(&mut self, scale: f32, dx: f32, dy: f32) {
        for rect in [&mut self.rect, &mut self.text] {
            rect.x = rect.x * scale + dx;
            rect.y = rect.y * scale + dy;
            rect.width *= scale;
            rect.height *= scale;
        }
    }
}

/// ページに置いた物のうち、ある時点より後に置いた分の始まり。
#[derive(Clone, Copy, Default)]
pub(crate) struct PlacedFrom {
    pub(crate) items: usize,
    pub(crate) links: usize,
    pub(crate) lines: usize,
    pub(crate) layers: usize,
}

impl PlacedFrom {
    pub(crate) fn now(page: &Page) -> Self {
        Self {
            items: page.items.len(),
            links: page.links.len(),
            lines: page.lines.len(),
            layers: page.text_layers.len(),
        }
    }
}

/// 1 行に置いた本文の字形の、囲みと字の範囲。字形を置きながら控え、行の項目をなめ直さない。
#[derive(Debug, Default, PartialEq)]
pub(crate) struct LineInk {
    text: Option<Rect>,
    range: Option<(u32, u32)>,
}

impl LineInk {
    /// `item` を控えて、ページに置く。
    pub(crate) fn push(&mut self, page: &mut Page, item: DisplayItem) {
        self.note(&item);
        page.items.open().push(item);
    }

    /// ほかの控え（割注の 1 行）の囲みと範囲を足す。
    pub(crate) fn merge(&mut self, other: Self) {
        self.text = match (self.text, other.text) {
            (Some(a), Some(b)) => Some(union_rect(a, b)),
            (a, b) => a.or(b),
        };
        self.range = match (self.range, other.range) {
            (Some((a, b)), Some((c, d))) => Some((a.min(c), b.max(d))),
            (a, b) => a.or(b),
        };
    }

    fn note(&mut self, item: &DisplayItem) {
        let DisplayItem::Glyph(g) = item else {
            return;
        };
        if g.annotation() {
            return;
        }
        if g.cell_w > 0.0 && g.cell_h > 0.0 {
            self.text = Some(self.text.map_or(g.cell(), |t| union_rect(t, g.cell())));
        }
        if g.char_len > 0 {
            let (start, end) = (g.char_offset, g.char_offset + u32::from(g.char_len));
            self.range = Some(
                self.range
                    .map_or((start, end), |(a, b)| (a.min(start), b.max(end))),
            );
        }
    }

    fn of(items: &[DisplayItem]) -> Self {
        let mut ink = Self::default();
        for item in items {
            ink.note(item);
        }
        ink
    }
}

/// Axis-aligned rectangle in page coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(
    clippy::exhaustive_structs,
    reason = "a rectangle is always x, y, width and height"
)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Rect {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width.
    pub width: f32,
    /// Height.
    pub height: f32,
}

impl Rect {
    /// The rectangle with its top-left corner at (`x`, `y`) and the given size.
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// The x of the right edge.
    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    /// The y of the bottom edge.
    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    /// The point in the middle.
    pub fn center(&self) -> Point {
        Point {
            x: self.x + self.width / 2.0,
            y: self.y + self.height / 2.0,
        }
    }

    /// Whether the rectangle has no area: its width or height is not above zero.
    pub fn is_empty(&self) -> bool {
        !(self.width > 0.0 && self.height > 0.0)
    }

    /// The smallest rectangle around both. An empty rectangle adds nothing.
    #[must_use]
    pub fn union(&self, other: Rect) -> Rect {
        if self.is_empty() {
            other
        } else if other.is_empty() {
            *self
        } else {
            union_rect(*self, other)
        }
    }

    /// Whether the two overlap by an area; touching edges do not count.
    pub fn intersects(&self, other: Rect) -> bool {
        !self.is_empty()
            && !other.is_empty()
            && self.x < other.x + other.width
            && other.x < self.x + self.width
            && self.y < other.y + other.height
            && other.y < self.y + self.height
    }

    /// Whether the point is inside. The left and top edges are inside, the
    /// right and bottom edges are not. A `(x, y)` pair is taken as well as a
    /// [`Point`].
    pub fn contains(&self, point: impl Into<Point>) -> bool {
        let Point { x, y } = point.into();
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }

    /// The area both cover, or `None` when they do not overlap by an area (see
    /// [`intersects`](Rect::intersects)).
    #[must_use]
    pub fn intersection(&self, other: Rect) -> Option<Rect> {
        if !self.intersects(other) {
            return None;
        }
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        Some(Rect::new(
            x,
            y,
            self.right().min(other.right()) - x,
            self.bottom().min(other.bottom()) - y,
        ))
    }

    /// The width and height.
    pub fn size(&self) -> Size {
        Size::new(self.width, self.height)
    }
}

/// 同じ点を覆う字のうち、後に来た層 `layer` の字が、層 `top` の字の上に描かれるか。
/// 重なる箱どうし（奇数の層）では、後に組んだ字が上になる。
fn paints_over(layer: i32, top: i32) -> bool {
    layer > top || (layer == top && layer % 2 != 0)
}

/// `m` の逆の行列。平面をつぶす行列には無い。
pub(crate) fn inverse(Transform([a, b, c, d, e, f]): Transform) -> Option<Transform> {
    let det = a * d - b * c;
    if det.abs() < 1e-6 {
        return None;
    }
    let (a2, b2, c2, d2) = (d / det, -b / det, -c / det, a / det);
    Some(Transform([
        a2,
        b2,
        c2,
        d2,
        -(a2 * e + c2 * f),
        -(b2 * e + d2 * f),
    ]))
}

/// `rect` を `transform`（`rect` の左上を原点とする行列）で変形した 4 隅を囲む矩形。
pub(crate) fn transformed_bounds(rect: Rect, transform: Option<Transform>) -> Rect {
    transformed_part(rect, rect, transform)
}

/// 項目の矩形（字のマスや画像の箱）`rect` の中の矩形 `part` を、`rect` の左上を原点とする
/// `transform` で描く所を囲む矩形。
pub(crate) fn transformed_part(rect: Rect, part: Rect, transform: Option<Transform>) -> Rect {
    let Some(m) = transform else {
        return part;
    };
    let (left, top) = (part.x - rect.x, part.y - rect.y);
    let (right, bottom) = (left + part.width, top + part.height);
    let corners = [
        m.apply((left, top)),
        m.apply((right, top)),
        m.apply((left, bottom)),
        m.apply((right, bottom)),
    ];
    let x0 = corners.iter().map(|c| c.x).fold(f32::MAX, f32::min);
    let y0 = corners.iter().map(|c| c.y).fold(f32::MAX, f32::min);
    let x1 = corners.iter().map(|c| c.x).fold(f32::MIN, f32::max);
    let y1 = corners.iter().map(|c| c.y).fold(f32::MIN, f32::max);
    Rect {
        x: rect.x + x0,
        y: rect.y + y0,
        width: x1 - x0,
        height: y1 - y0,
    }
}

/// `a` と `b` の両方を囲む矩形。
pub(crate) fn union_rect(a: Rect, b: Rect) -> Rect {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    Rect {
        x,
        y,
        width: (a.x + a.width).max(b.x + b.width) - x,
        height: (a.y + a.height).max(b.y + b.height) - y,
    }
}

/// A width and a height, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[allow(
    clippy::exhaustive_structs,
    reason = "a size is always a width and a height"
)]
pub struct Size<T = f32> {
    /// Width.
    pub width: T,
    /// Height.
    pub height: T,
}

impl<T> Size<T> {
    /// A size of `width` by `height`.
    pub const fn new(width: T, height: T) -> Self {
        Self { width, height }
    }
}

/// A point in page coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(clippy::exhaustive_structs, reason = "a point is always x and y")]
pub struct Point {
    /// Distance from the left edge.
    pub x: f32,
    /// Distance from the top edge.
    pub y: f32,
}

impl<T> From<(T, T)> for Size<T> {
    /// The size of `width` by `height`.
    fn from((width, height): (T, T)) -> Self {
        Self { width, height }
    }
}

impl Point {
    /// The point at (`x`, `y`).
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

impl From<(f32, f32)> for Point {
    /// The point at (`x`, `y`).
    fn from((x, y): (f32, f32)) -> Self {
        Self { x, y }
    }
}

impl Page {
    /// An empty horizontal page of the given size, with no items, no links
    /// and no background colour, whose text range is 0 to 0 in chapter 0.
    /// Add to it with [`push_rect`](Page::push_rect) and
    /// [`push_image`](Page::push_image), and set the rest with the `with_*`
    /// methods.
    pub fn new(size: impl Into<Size>) -> Self {
        let Size { width, height } = size.into();
        Self {
            width,
            height,
            content: Rect::new(0.0, 0.0, width, height),
            items: Vec::new().into(),
            links: Vec::new(),
            lines: Vec::new(),
            ligatures: None,
            groups: None,
            spread_pages: Vec::new(),
            text_layers: Vec::new(),
            chapter_index: 0,
            char_start: CharOffset::new(0),
            char_end: CharOffset::new(0),
            moved: Box::default(),
            resume: None,
            vertical: false,
            lines_reversed: false,
            inline_reversed: false,
            background: None,
            lease: None,
            user_fonts: None,
            flow_used: 0.0,
        }
    }

    /// Width of the page in page units.
    pub fn width(&self) -> f32 {
        self.width
    }

    /// Height of the page in page units.
    pub fn height(&self) -> f32 {
        self.height
    }

    /// The rectangle the text of the page is set in: the page less its
    /// margins, in page coordinates, as
    /// [`LayoutSettings::margin`](crate::LayoutSettings::margin), the book's
    /// `@page` rule and
    /// [`max_line_length`](crate::LayoutSettings::max_line_length) decided
    /// them. [`translate`](Page::translate) moves it with the page.
    ///
    /// The whole page is returned for a page with no margins of its own: one
    /// made with [`Page::new`] and a fixed-layout spread. On a scroll page it
    /// is the long page less the margins of the settings' page; in a stacked
    /// scroll the margins between one band and the next are inside the
    /// rectangle.
    pub fn content_rect(&self) -> Rect {
        self.content
    }

    /// What to draw, in painting order: draw them from first to last, so the
    /// last item is on top. Hit testing ([`Page::image_at_point`]) goes the
    /// other way and finds the topmost item first. The order already
    /// includes the `z-index` of the book's styles, and draws the boxes that
    /// are out of the flow or moved by their insets after the rest, so there
    /// is nothing for a renderer to sort. It is not the reading order: to read
    /// the glyphs, order them by [`Glyph::text_range`].
    ///
    /// A page with layers also gives [`Item::PushLayer`] and
    /// [`Item::PopLayer`] around the items of each.
    pub fn items(&self) -> Items<'_> {
        Items::new(self.items.source(), &self.groups, None)
    }

    /// Whether any rectangle of the page has a `backdrop-filter`. A renderer
    /// that draws part of a page can ask before it looks for what such a
    /// filter reads.
    pub fn has_backdrop_filters(&self) -> bool {
        self.items
            .source()
            .any_rect_effects(|effects| !effects.backdrop_filter.is_empty())
    }

    /// Whether [`Page::items`] gives any [`Item::PushLayer`]. A renderer can
    /// ask before it sets up what layers need.
    pub fn has_layers(&self) -> bool {
        self.groups.is_some()
    }

    /// Link hit rectangles on this page (one per line segment of a link; a
    /// link wrapping across columns or rows yields several, and each linked
    /// image has its own). For a glyph or image with a `transform`, the
    /// rectangle encloses its transformed corners. Parts hidden by
    /// `clip-path` or a mask are still inside the rectangle.
    ///
    /// An `a` element inside an `<svg>` written in a chapter is an area over
    /// its shapes, images and text as the picture is drawn. A link around a
    /// `text` element covers the whole of it. A link inside a `text` element
    /// covers the advance of its own letters, one rectangle for each run of
    /// them (a new line or style starts a run). When the letters cannot be
    /// told apart (right-to-left letters, or letters drawn that do not match
    /// the letters written), a `text` holding one link is covered as a whole
    /// and one holding two or more gets no area. An `a` that is itself inside
    /// a nested `svg`, `use` or an element with a CSS `transform`, and an SVG
    /// file shown by `img` get none. A CSS `transform` in the `style`
    /// attribute of the `svg` element moves the areas with the picture; one
    /// given to it by a style sheet inside the picture does not, and an
    /// `!important` one there is applied to the picture as well. An SVG file
    /// shown as a page whose `svg` element has a CSS `transform` gets no area.
    /// One picture has at most 256 rectangles; each link in it keeps at least
    /// one.
    ///
    /// Where rectangles overlap, the later one wins (see
    /// [`Page::link_at_point`]). The order of the rectangles is otherwise
    /// unspecified: it need not be document order.
    pub fn links(&self) -> &[LinkArea] {
        &self.links
    }

    /// The fonts the glyphs of this page are looked up in, or `None` for a
    /// page that was not laid out by a [`BookSession`](crate::BookSession)
    /// (one made with [`Page::new`]). A renderer passes the glyphs to
    /// [`Fonts::glyph_image`](crate::Fonts::glyph_image) of these.
    pub fn fonts(&self) -> Option<&crate::Fonts> {
        self.lease.as_deref().map(crate::fonts::FontLease::fonts)
    }

    /// The items whose [`paint_bounds`](Item::paint_bounds) meet `rect`, in
    /// painting order. `rect` is in page units; one with no area meets
    /// nothing. A run of glyphs holds only glyphs that meet it. A layer is
    /// given when it holds an item that is. Inside a layer with `blur()` or
    /// `drop-shadow()`, items outside `rect` whose spread reaches into it are
    /// given too.
    pub fn items_in(&self, rect: Rect) -> Items<'_> {
        Items::new(self.items.source(), &self.groups, Some(rect))
    }

    /// Page background colour from the theme or CSS, when set. Renderers fill
    /// with this instead of white.
    pub fn background(&self) -> Option<Color> {
        self.background
    }

    /// The chapter this page belongs to and the chars of its text, counted in
    /// the chapter's plain text (chapters start on a new page, so a page never
    /// spans two chapters).
    ///
    /// A page that holds no text still has a range, and it is empty: a page of
    /// images only sits at the place of its first image in the text, and a
    /// page of nothing else (a rule, a blank page) sits where the previous
    /// page of the chapter ended, or at 0 when it is the chapter's first page.
    /// So the ranges of a chapter's pages never go backwards. Whether the page
    /// holds text is not told by the range being empty; ask
    /// [`Page::has_text`]. A fixed-layout page shown as a picture has no
    /// place in the text, and its range is 0 to 0; a typeset one covers the
    /// whole text of its chapter.
    ///
    /// A spread composed from typeset pages of different chapters has no one
    /// chapter, and its range is empty. Use [`ranges`](Page::ranges) or
    /// [`range_of`](Page::range_of) there.
    ///
    /// The rows of a table that are set at its start or end although they are
    /// written elsewhere (a `thead` or `tfoot`) are not part of the range, so
    /// that the ranges do not go backwards: the text of the range of the page
    /// where such rows are written holds it, and the page that shows them does
    /// not. [`BookPosition::page_in`](crate::BookPosition::page_in) finds the
    /// page that shows them. Reading aloud follows the order of the source, so
    /// an app that turns pages with it goes to the end of the table and back.
    pub fn range(&self) -> ChapterRange {
        ChapterRange::new(
            self.chapter_index,
            TextRange::new(self.char_start, self.char_end),
        )
    }

    /// The chapter of the page, the same as the one of [`Page::range`].
    /// A spread composed from pages of different chapters has no one chapter;
    /// use [`ranges`](Page::ranges) or [`range_of`](Page::range_of) there.
    pub fn chapter_index(&self) -> usize {
        self.chapter_index
    }

    /// The position of the first character of the page, the start of
    /// [`Page::range`]. To save the place being read, use
    /// [`Page::resume_position`].
    pub fn start(&self) -> BookPosition {
        self.range().start()
    }

    /// A position to save as the place being read on this page:
    /// [`BookPosition::page_in`](crate::BookPosition::page_in) returns this
    /// page for it. It is usually the start of [`range`](Page::range), and on a
    /// page that holds only the rows of a table moved to its start or end, the
    /// start of those rows' text.
    ///
    /// `None` for a page no position leads back to: a blank page, a page of
    /// images only when the next page with text starts at the same position,
    /// and the second and later pages of images at one position. An app can
    /// keep the position it saved before. The `None` cases may become fewer
    /// when positions can tell pictures apart.
    pub fn resume_position(&self) -> Option<crate::BookPosition> {
        let point = self.resume.unwrap_or(Some(crate::location::ResumePoint {
            offset: self.char_start,
            object: None,
        }))?;
        Some(crate::BookPosition::new(self.chapter_index, point.offset))
    }

    /// Which way the lines of the page run. Selection and hit testing follow
    /// this direction.
    pub fn writing_mode(&self) -> WritingMode {
        if self.vertical {
            WritingMode::Vertical
        } else {
            WritingMode::Horizontal
        }
    }

    /// Which way the lines of the page follow one another and which way the
    /// characters of a line do. [`Page::writing_mode`] says only whether the
    /// lines are rows or columns.
    ///
    /// [`PageFlow::VERTICAL_RL`] is the flow of both `vertical-rl` and
    /// `sideways-rl`: whether the characters stand upright or lie on their
    /// side is told by [`Glyph::orientation`](crate::Glyph::orientation).
    pub fn flow(&self) -> PageFlow {
        use FlowDirection::{BottomToTop, LeftToRight, RightToLeft, TopToBottom};
        PageFlow {
            lines: match (self.vertical, self.lines_reversed) {
                (false, false) => TopToBottom,
                (false, true) => BottomToTop,
                (true, false) => RightToLeft,
                (true, true) => LeftToRight,
            },
            inline: inline_flow(self.vertical, self.inline_reversed),
        }
    }

    /// The link whose rectangle contains the point; when rectangles overlap,
    /// the later one in [`Page::links`].
    /// A rectangle contains its left and top edges but not its right and
    /// bottom ones, as [`ImagePlacement::contains`] does.
    ///
    /// Link rectangles cover the base text only. A point outside all of them
    /// but on a ruby reading or an emphasis mark gives the link of the text it
    /// annotates. A ruby is taken as one unit: where only part of its base
    /// is a link, a point anywhere on its reading gives that link.
    pub fn link_at_point(&self, point: impl Into<Point>) -> Option<&LinkArea> {
        let Point { x, y } = point.into();
        let on = |x, y| {
            self.links
                .iter()
                .rev()
                .find(|link| link.rect.contains((x, y)))
        };
        on(x, y).or_else(|| {
            if self.links.is_empty() {
                return None;
            }
            let mark = self.glyph_at_point(x, y).filter(|g| g.of_base())?;
            let range = mark.text_range();
            self.shown_glyphs()
                .filter(|g| self.same_spread_page(g, &mark))
                .filter(|g| {
                    let base = g.text_range();
                    base.start() < range.end() && range.start() < base.end()
                })
                .find_map(|g| {
                    let cell = g.cell();
                    on(cell.x + cell.width / 2.0, cell.y + cell.height / 2.0)
                })
        })
    }

    /// This page as holding `range` of the book's text.
    pub fn with_range(mut self, range: ChapterRange) -> Self {
        self.chapter_index = range.chapter_index();
        self.char_start = range.range().start();
        self.char_end = range.range().end();
        self.moved = Box::default();
        self.resume = None;
        self
    }

    /// This page with its lines running as `mode` says.
    pub fn with_writing_mode(mut self, mode: WritingMode) -> Self {
        self.vertical = mode == WritingMode::Vertical;
        (self.lines_reversed, self.inline_reversed) = (false, false);
        self
    }

    /// This page with its lines in the given directions, for a page put
    /// together by hand. [`Page::with_writing_mode`] does the same for the
    /// two common cases. Only the directions of the page change: the glyphs
    /// already on it stay as they are.
    pub fn with_flow(mut self, flow: PageFlow) -> Self {
        self.set_flow(flow);
        self
    }

    fn set_flow(&mut self, flow: PageFlow) {
        use FlowDirection::{BottomToTop, LeftToRight, RightToLeft, TopToBottom};
        self.vertical = matches!(flow.inline, TopToBottom | BottomToTop);
        self.inline_reversed = matches!(flow.inline, BottomToTop | RightToLeft);
        self.lines_reversed = flow.lines
            == if self.vertical {
                LeftToRight
            } else {
                BottomToTop
            };
    }

    /// This page with the given background colour (`None` for the renderer's
    /// default, white).
    pub fn with_background(mut self, color: impl Into<Option<Color>>) -> Self {
        self.background = color.into();
        self
    }

    /// Add a rectangle on top of everything already on the page. To put one
    /// under the text, use [`Page::insert_behind_text`].
    pub fn push_rect(&mut self, rect: RectPlacement) {
        self.items.push_rect(rect);
    }

    /// Add an image on top of everything already on the page.
    pub fn push_image(&mut self, image: ImagePlacement) {
        self.items.push_image(image);
    }

    /// Change the background colour in place; see [`Page::with_background`].
    pub fn set_background(&mut self, color: Option<Color>) {
        self.background = color;
    }

    /// Hand every item to `change`, in painting order, to restyle or move it
    /// where it is: a rectangle and an image can be changed as a whole, a
    /// glyph only in its decorations. The number and the order of the items,
    /// the links and the text range stay as they are. Layers are not given to
    /// `change`: their effects cannot be changed this way.
    ///
    /// ```
    /// use hayate_kumihan::display::ItemMut;
    /// use hayate_kumihan::{Color, Page, Rect, RectPlacement};
    ///
    /// let mut page = Page::new((600.0, 800.0));
    /// page.push_rect(RectPlacement::new(Rect::new(0.0, 0.0, 10.0, 10.0), Color::rgb(0, 0, 0)));
    /// page.for_each_item_mut(|item| {
    ///     if let ItemMut::Rect(rect) = item {
    ///         *rect = rect.clone().with_color(Color::rgb(255, 0, 0));
    ///         rect.effects_mut().shadow.clear();
    ///     }
    /// });
    /// ```
    ///
    /// A glyph belongs to the fonts of the page it was laid out on, so only
    /// its decorations can be changed, through [`GlyphMut`].
    ///
    /// For the length of the call the page holds every glyph on its own, which
    /// takes several times the memory of the page.
    pub fn for_each_item_mut(&mut self, mut change: impl FnMut(ItemMut<'_>)) {
        self.items.change_each(self.vertical, |item| {
            change(match item {
                DisplayItem::Glyph(glyph) => ItemMut::Glyph(GlyphMut { glyph }),
                DisplayItem::Rect(rect) => ItemMut::Rect(rect),
                DisplayItem::Image(image) => ItemMut::Image(image),
            });
        });
    }

    /// Keep only the items for which `keep` returns true, in their order:
    /// for example to leave out ruby, or the backgrounds of the book's styles.
    /// Glyphs are asked one at a time, each as a run of its own. Links and the
    /// text range stay as they are. Layers are not asked about; one left with
    /// no items is gone.
    ///
    /// For the length of the call the page holds every glyph on its own, which
    /// takes several times the memory of the page.
    pub fn retain_items(&mut self, mut keep: impl FnMut(Item<'_>) -> bool) {
        // 先に全部を聞き、消す物が無ければ、詰めた形を開かない。
        let source = self.items.source();
        let kept: Vec<bool> = (0..source.len())
            .map(|at| source.flat(at..at + 1, None).next().is_some_and(&mut keep))
            .collect();
        if kept.iter().all(|&keeps| keeps) {
            return;
        }
        let mut kept = kept.into_iter();
        self.edit(|page| page.retain_stored(|_| kept.next().unwrap_or(true)));
    }

    // 項目を開いて書き換え、詰めてあったページは詰め直す。
    fn edit(&mut self, change: impl FnOnce(&mut Self)) {
        let packed = self.items.is_packed();
        change(self);
        if packed {
            self.items.pack(self.vertical);
        }
    }

    // 項目を消し、まとまりの番号を詰める。
    fn retain_stored(&mut self, mut keep: impl FnMut(&DisplayItem) -> bool) {
        if self.groups.is_none() {
            self.items.open().retain(keep);
            return;
        }
        self.retain_items_mut(|item| keep(item));
    }

    /// 項目を順に直し、`keep` が偽を返した物を消して、まとまりの番号を詰める。
    pub(crate) fn retain_items_mut(&mut self, mut keep: impl FnMut(&mut DisplayItem) -> bool) {
        if self.groups.is_none() {
            self.items.open().retain_mut(keep);
            return;
        }
        let mut kept = Vec::with_capacity(self.items.len() + 1);
        kept.push(0u32);
        let mut count = 0u32;
        self.items.open().retain_mut(|item| {
            let keeps = keep(item);
            count += u32::from(keeps);
            kept.push(count);
            keeps
        });
        group::renumber(&mut self.groups, &kept);
    }

    /// `other` の項目とまとまりとリンクだけを、後ろに足す（行と合字の表は足さない）。
    pub(crate) fn append_items(&mut self, other: Page) {
        group::append(&mut self.groups, other.groups, self.items.len());
        self.items.open().extend(other.items.into_vec());
        self.links.extend(other.links);
    }

    /// `item` をすべての項目の下に敷く。どのまとまりにも入らない。
    pub(crate) fn lay_under(&mut self, item: DisplayItem) {
        group::shift_all(&mut self.groups);
        self.items.open().insert(0, item);
    }

    /// Put the items `range` (counted one by one, each glyph as one) in a
    /// layer with `effects`. For tests of renderers, until layout makes layers
    /// by itself; it will be removed then.
    // TODO(layers): 組版がまとまりを出すようになったら消す。
    #[doc(hidden)]
    pub fn layer_for_tests(
        &mut self,
        range: std::ops::Range<usize>,
        frame: Rect,
        transform: Option<Transform>,
        effects: GroupEffects,
    ) -> Result<(), &'static str> {
        group::add(
            &mut self.groups,
            self.items.len(),
            range,
            frame,
            transform,
            effects,
        )
    }

    /// The smallest rectangle around the [bounds](crate::Item::bounds) of the
    /// items: the cells of the glyphs, the rectangles and the images. Glyphs
    /// hidden with `visibility: hidden` are not counted. It is `None` for a page
    /// with nothing else on it. Shadows, blurs and `transform`s are
    /// not counted; [`Item::paint_bounds`](crate::Item::paint_bounds) covers them. A
    /// [stroke](DisplayEffects::stroke) is not counted either: a page cut to
    /// this rectangle loses the outer half of a line at its edges.
    ///
    /// A background is a rectangle and is counted, so a page whose `body` or
    /// `html` has a background gives a rectangle as large as that background.
    pub fn ink_bounds(&self) -> Option<Rect> {
        self.items
            .source()
            .entries()
            .filter_map(|item| match item {
                Entry::Glyph(g) => (!g.hidden()).then(|| g.cell()),
                Entry::Rect(rect) => Some(rect.rect()),
                Entry::Image(image) => Some(image.rect()),
            })
            .reduce(union_rect)
    }

    /// 項目ごとの枠（[`DisplayItem::bounds`]）を描く順に。
    pub(crate) fn item_bounds(&self) -> impl Iterator<Item = Rect> + '_ {
        self.items.source().entries().map(|item| match item {
            Entry::Glyph(g) => g.cell(),
            Entry::Rect(rect) => rect.rect(),
            Entry::Image(image) => image.rect(),
        })
    }

    /// 本を持たずに組んだページにする。章の番号を、どの本にも無い値にする。
    /// 章の番号を持つ並びをページに足したら、ここでも書き換える。
    pub(crate) fn detach(&mut self) {
        self.chapter_index = ChapterRange::DETACHED;
        for link in &mut self.links {
            if let LinkTarget::Internal { chapter_index, .. } = &mut link.target {
                *chapter_index = ChapterRange::DETACHED;
            }
        }
        for line in &mut self.lines {
            line.chapter = u32::MAX;
        }
        for layer in &mut self.text_layers {
            layer.chapter = ChapterRange::DETACHED;
        }
        for part in &mut self.spread_pages {
            part.chapter = ChapterRange::DETACHED;
        }
    }

    /// The lines of the page in the order they were placed: the rows, or the
    /// columns from the right in vertical writing. Lines of table cells,
    /// columns of a multi-column layout and floated or positioned boxes are
    /// each a line of their own. The boxes are where the line was set, before
    /// any `transform`. A page made with [`Page::new`] has none, and neither
    /// do pages of images only, except a picture page with the positions of
    /// the text in it, whose lines are on the picture.
    ///
    /// [`retain_items`](Page::retain_items),
    /// [`for_each_item_mut`](Page::for_each_item_mut) and highlights leave the
    /// lines as they are; [`translate`](Page::translate) moves them.
    pub fn lines(&self) -> &[LineBox] {
        &self.lines
    }

    /// The line whose [box](LineBox::rect) holds the point, the one placed
    /// last when several do, or else the nearest line. `None` on a page with
    /// no lines.
    pub fn line_at_point(&self, point: impl Into<Point>) -> Option<&LineBox> {
        let Point { x, y } = point.into();
        let mut under = self.lines.iter().filter(|l| l.rect.contains((x, y)));
        if let Some(first) = under.next() {
            let Some(second) = under.next() else {
                return Some(first);
            };
            // 箱が重なる所は、上に描いた字の行。項目は描く順なので、後ろから探す。
            let candidates: Vec<&LineBox> = [first, second].into_iter().chain(under).collect();
            let drawn = self.base_glyphs().rev().find_map(|g| {
                candidates
                    .iter()
                    .rev()
                    .find(|l| self.on_line(l, &g))
                    .copied()
            });
            return drawn.or_else(|| candidates.last().copied());
        }
        let distance = |l: &LineBox| {
            let r = l.rect;
            let dx = (r.x - x).max(x - (r.x + r.width)).max(0.0);
            let dy = (r.y - y).max(y - (r.y + r.height)).max(0.0);
            dx * dx + dy * dy
        };
        self.lines
            .iter()
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))
    }

    /// The line that holds the character at `at`. When no line holds it, as
    /// for the position after the last character of the page or at a line
    /// break, the last line that ends there; when none does, the line where
    /// [`caret_rect`](Page::caret_rect) stands. `None` for a position it has no
    /// caret for and that no line holds or ends at. The ranges of two lines can
    /// overlap, as when one formula is broken over them; the first such line is
    /// returned. A blank line made by a newline that only CSS keeps (see
    /// [`LineBox::range`]) is not returned for its position: that is the
    /// position of the character after it.
    pub fn line_of(&self, at: BookPosition) -> Option<&LineBox> {
        self.lines.get(self.line_index_of(at)?)
    }

    /// The place in [`lines`](Page::lines) of the line that
    /// [`line_of`](Page::line_of) returns for `at`, for moving to the line
    /// before or after it.
    pub fn line_index_of(&self, at: BookPosition) -> Option<usize> {
        let offset = at.char_offset.get();
        let here = || {
            self.lines
                .iter()
                .enumerate()
                .filter(|(_, l)| l.range().chapter_index() == at.chapter_index)
        };
        here()
            .find(|(_, l)| l.holds(offset))
            .or_else(|| {
                here()
                    .rfind(|(_, l)| l.end as usize == offset && l.flags & LINE_UNCOUNTED_BLANK == 0)
            })
            .map(|(index, _)| index)
            .or_else(|| {
                if !self.text_layers.is_empty() {
                    let caret = self.layer_caret(at, None)?;
                    let centre = (caret.x + caret.width / 2.0, caret.y + caret.height / 2.0);
                    return self.lines.iter().rposition(|l| l.rect.contains(centre));
                }
                let ((glyph, _), _) = self.caret_glyphs(at, None)?;
                self.lines.iter().rposition(|l| self.on_line(l, &glyph))
            })
    }

    /// 位置 `at` の改行が作った空行。
    fn blank_line(&self, at: BookPosition) -> Option<&LineBox> {
        if self.spread_pages.is_empty() && at.chapter_index != self.chapter_index {
            return None;
        }
        let offset = at.char_offset.get();
        self.lines.iter().find(|l| {
            l.is_blank_at(offset)
                && (self.spread_pages.is_empty() || l.range().chapter_index() == at.chapter_index)
        })
    }

    /// 空行の頭に立てるキャレット。
    fn caret_at_start(line: &LineBox) -> Rect {
        let r = line.rect;
        // 読み始めの端の、内側へわずかに寄せた所。
        let (x, y) = ((r.width / 4.0).min(0.01), (r.height / 4.0).min(0.01));
        match line.inline_direction() {
            FlowDirection::LeftToRight => Rect::new(r.x + x, r.y, 0.0, r.height),
            FlowDirection::RightToLeft => Rect::new(r.x + r.width - x, r.y, 0.0, r.height),
            FlowDirection::TopToBottom => Rect::new(r.x, r.y + y, r.width, 0.0),
            FlowDirection::BottomToTop => Rect::new(r.x, r.y + r.height - y, r.width, 0.0),
        }
    }

    /// Where to draw a caret for the position `at`: a rectangle of no
    /// thickness across the line, with no width in horizontal writing and no
    /// height in vertical writing. It stands before the character at `at`; where
    /// a line was wrapped, that is at the start of the next line (see
    /// [`caret_rect_on`](Page::caret_rect_on) for the end of the line before).
    /// After the
    /// last character of a line, and after the last character of the page, it
    /// stands after that character. Before means on the left in text that runs
    /// left to right and on the right in text that runs right to left. A
    /// position between two letters of a ligature stands between them, where the
    /// font says or else at an equal share of the glyph. Another position inside
    /// a glyph of several characters, as in an accented letter or a
    /// horizontal-in-vertical group, is drawn before that letter or glyph.
    /// `None` when the position is in another
    /// chapter, outside [`Page::range`], or on a page with no text. A spread
    /// composed from fixed-layout pages has an empty range, so it has no
    /// caret, unless its pages are of different chapters: then it has one in
    /// the text of each of them.
    ///
    /// The centre of the rectangle given to
    /// [`position_at_point`](Page::position_at_point) gives back a
    /// position that was taken from it, except where the boxes of two
    /// characters overlap there.
    ///
    /// The caret is for showing a place in a book that is read. The library is
    /// not made for editing text: it has no insertion or deletion, and a page
    /// is not laid out again in part.
    pub fn caret_rect(&self, at: BookPosition) -> Option<Rect> {
        if !self.text_layers.is_empty() {
            return self.layer_caret(at, None);
        }
        if let Some(line) = self.blank_line(at) {
            return Some(Self::caret_at_start(line));
        }
        let (glyph, after) = self.caret_glyphs(at, None)?.0;
        Some(self.caret_beside(&glyph, after, at.char_offset.get()))
    }

    /// The caret for `at` as it is drawn on `line`, a line of this page. At
    /// the end of the line it stands after the last character there, where
    /// [`caret_rect`](Page::caret_rect) gives the start of the next line when
    /// the line was wrapped. On a blank line made by a newline that only CSS
    /// keeps, the position of that line (see [`LineBox::range`]) stands at its
    /// start, where `caret_rect` gives the character after it. Every other
    /// position gives what `caret_rect` gives.
    pub fn caret_rect_on(&self, line: &LineBox, at: BookPosition) -> Option<Rect> {
        if !self.text_layers.is_empty() {
            return self.layer_caret(at, Some(line));
        }
        let offset = at.char_offset.get();
        if let Some(blank) = self.blank_line(at) {
            return Some(Self::caret_at_start(blank));
        }
        // 章の違うページを合わせたものは、行の章で選ぶ。
        let chapter = if self.spread_pages.is_empty() {
            self.chapter_index
        } else {
            line.range().chapter_index()
        };
        if at.chapter_index == chapter
            && line.flags & LINE_UNCOUNTED_BLANK != 0
            && line.start as usize == offset
        {
            return Some(Self::caret_at_start(line));
        }
        let range = line.range();
        let at_end = range.chapter_index() == at.chapter_index
            && !range.range().is_empty()
            && range.range().end().get() == offset;
        let ((glyph, after), last) = self.caret_glyphs(at, at_end.then_some(line))?;
        let (glyph, after) = last.map_or((glyph, after), |g| (g, true));
        Some(self.caret_beside(&glyph, after, offset))
    }

    /// キャレットを `at` に立てる字形（と、その後ろに立てるか）を、本文の字形を 1 回なめて選ぶ。
    /// `line` を渡したときは、その行にあって `at` で終わる字形も返す。
    #[allow(clippy::type_complexity)]
    fn caret_glyphs(
        &self,
        at: BookPosition,
        line: Option<&LineBox>,
    ) -> Option<((PageGlyph<'_>, bool), Option<PageGlyph<'_>>)> {
        let offset = at.char_offset.get();
        // 章の違うページを合わせたものは範囲が空なので、字の章で選ぶ。
        let mixed = !self.spread_pages.is_empty();
        let outside = if mixed {
            self.spread_pages
                .iter()
                .all(|p| p.chapter != at.chapter_index)
        } else {
            at.chapter_index != self.chapter_index || !self.may_hold(at.char_offset)
        };
        if outside {
            return None;
        }
        let (mut holding, mut ending, mut following, mut last, mut on_line) =
            (None, None, None, None, None);
        // 同じ範囲の字形（`alttext` の式）は 1 つの大きな字で、前の位置は先頭の行の行に沿った
        // 先頭の字形、後ろの位置は最後の行の末尾の字形で決める。
        // 選んだ字形は、行の番号と組で持つ。行は式の字形だけで引き、前の字形の行から探す。
        type Placed<'a> = (PageGlyph<'a>, Option<usize>);
        // 行を読み進むほど大きくなる値の、字の手前の端と後ろの端。回したページの逆に読む行では、
        // 左か上が後ろになる。行は式の字形の行で、行を渡されなくても回した向きが分かる。
        let ends = |(g, row): Placed| {
            let line = row.map(|i| &self.lines[i]).or(line);
            let (start, length) = if self.reading_direction(&g, line).is_vertical() {
                (g.y, g.cell_h)
            } else {
                (g.x, g.cell_w)
            };
            if line.is_some_and(LineBox::is_reversed) {
                (-(start + length), -start)
            } else {
                (start, start + length)
            }
        };
        let before = |g: Placed, chosen: Placed| {
            same_chars(&g.0, &chosen.0) && (g.1, ends(g).0) < (chosen.1, ends(chosen).0)
        };
        let past = |g: Placed, chosen: Placed| {
            same_chars(&g.0, &chosen.0) && (g.1, ends(g).1) > (chosen.1, ends(chosen).1)
        };
        let mut row = 0;
        for g in self.base_glyphs() {
            let start = g.char_offset as usize;
            let end = start + usize::from(g.char_len);
            if g.char_len == 0 || g.cell_w <= 0.0 || g.cell_h <= 0.0 {
                continue;
            }
            let elsewhere = if mixed {
                self.placement_chapter(&g) != at.chapter_index
            } else {
                end > self.char_end.get() && !self.holds_moved(CharOffset::new(start))
            };
            if elsewhere {
                continue;
            }
            let index = g
                .described()
                .then(|| self.line_index_from(&g, row))
                .flatten();
            row = index.unwrap_or(row);
            let p = (g, index);
            if start <= offset && offset < end && holding.is_none_or(|h| before(p, h)) {
                holding = Some(p);
            }
            if end == offset {
                if ending.is_none_or(|e| past(p, e)) {
                    ending = Some(p);
                }
                if on_line.is_none_or(|o| past(p, o)) && line.is_some_and(|l| self.on_line(l, &g)) {
                    on_line = Some(p);
                }
            }
            if start > offset && following.is_none_or(|(s, f)| start < s || before(p, f)) {
                following = Some((start, p));
            }
            if last.is_none_or(|(e, l): (usize, Placed)| {
                end > e || (end == e && (!same_chars(&g, &l.0) || past(p, l)))
            }) {
                last = Some((end, p));
            }
        }
        let chosen = holding
            .map(|p| (p.0, false))
            .or_else(|| ending.map(|p| (p.0, true)))
            .or_else(|| following.map(|(_, p)| (p.0, false)))
            .or_else(|| last.map(|(_, p)| (p.0, true)))?;
        Some((chosen, on_line.map(|p| p.0)))
    }

    /// `glyph` の字が右から左に並ぶか。左から右の字と数字はいつも左から右。右から左の字と、
    /// 空白や約物は、実際に描いた並びで決める。右から左の字は、本文の順で隣の右から左の字との位置
    /// （隣が無ければ右から左）。空白や約物は、同じ行で本文の順に 1 つ前の字形（行の頭では 1 つ後ろ）
    /// との位置。`line` は字形の行で、比べる相手はその行の字形に限る。
    fn right_to_left(&self, glyph: &PageGlyph<'_>, line: Option<&LineBox>) -> bool {
        use unicode_bidi::BidiClass::{AL, AN, EN, L, R};
        if self.cell_of_same_chars(glyph, line).is_some() {
            return false;
        }
        let strong = |c: char| matches!(unicode_bidi::bidi_class(c), R | AL);
        let strong_rtl = match unicode_bidi::bidi_class(glyph.source_char()) {
            R | AL => true,
            L | EN | AN => return false,
            _ => false,
        };
        let at = glyph.char_offset;
        let (mut before, mut after) = (None, None);
        let direction = self.reading_direction(glyph, line);
        let vertical = direction.is_vertical();
        for g in self.base_glyphs() {
            // 行の分からない字は、字のマスが同じ高さ（縦なら同じ位置）の字と比べる。
            if !self.same_spread_page(&g, glyph) {
                continue;
            }
            let same_row = match line {
                // 割注の 2 行は同じ行に入るので、行の直角の向きに重ならない字（もう一方の行）は
                // 比べない。
                Some(line) if vertical => {
                    self.on_line(line, &g)
                        && g.x < glyph.x + glyph.cell_w - 0.5
                        && glyph.x < g.x + g.cell_w - 0.5
                }
                Some(line) => {
                    self.on_line(line, &g)
                        && g.y < glyph.y + glyph.cell_h - 0.5
                        && glyph.y < g.y + g.cell_h - 0.5
                }
                None if vertical => {
                    (g.x + g.cell_w / 2.0 - (glyph.x + glyph.cell_w / 2.0)).abs()
                        < glyph.cell_w / 2.0
                }
                None => {
                    (g.y + g.cell_h / 2.0 - (glyph.y + glyph.cell_h / 2.0)).abs()
                        < glyph.cell_h / 2.0
                }
            };
            if !same_row || g.char_len == 0 || g.cell_w <= 0.0 || g.cell_h <= 0.0 {
                continue;
            }
            if strong_rtl && !strong(g.source_char()) {
                continue;
            }
            if g.char_offset < at && before.is_none_or(|(o, _)| g.char_offset > o) {
                before = Some((g.char_offset, g));
            }
            if g.char_offset > at && after.is_none_or(|(o, _)| g.char_offset < o) {
                after = Some((g.char_offset, g));
            }
        }
        // 行を読み進むほど大きくなる値。
        let along = |g: &PageGlyph<'_>| match direction {
            FlowDirection::LeftToRight => g.x,
            FlowDirection::RightToLeft => -g.x,
            FlowDirection::TopToBottom => g.y,
            FlowDirection::BottomToTop => -g.y,
        };
        // 右から左の字どうしは、本文で隣り合うものだけを比べる（間に左から右の字があれば別の区間）。
        if strong_rtl {
            let end = at + u32::from(glyph.char_len);
            before = before.filter(|&(o, b)| o + u32::from(b.char_len) == at);
            after = after.filter(|&(o, _)| o == end);
        }
        match (before, after) {
            (Some((_, b)), _) => along(glyph) < along(&b),
            (None, Some((_, a))) => along(&a) < along(glyph),
            (None, None) => strong_rtl,
        }
    }

    /// `glyph` の前（`after` なら後ろ）に立てるキャレット。`offset` はその位置。
    fn caret_beside(&self, glyph: &PageGlyph<'_>, after: bool, offset: usize) -> Rect {
        let cell = glyph.cell();
        let line = self.line_holding(glyph);
        let direction = self.reading_direction(glyph, line);
        let vertical = direction.is_vertical();
        let right_to_left = self.right_to_left(glyph, line);
        // 合字の中では、位置のある部分の脇に立てる。
        let part = self.parts(glyph, line, right_to_left).and_then(|parts| {
            if after {
                parts.last().map(|p| p.rect)
            } else {
                parts
                    .iter()
                    .find(|p| (p.from..p.to).contains(&offset))
                    .map(|p| p.rect)
            }
        });
        let drawn = transformed_part(cell, part.unwrap_or(cell), glyph.effects().transform);
        // 右から左の字の後ろは、字の手前の側。右から左や下から上へ読む行は、両側が入れ替わる。
        let far_side = (after != right_to_left) != direction.is_reversed();
        let caret = |across: Rect| caret_along(drawn, across, vertical, far_side);
        // 選び直す字は行の中だけを見る（帯のような長いページで、ページ全部をなめ直さない）。
        let gives_back = |r: Rect| {
            let (x, y) = (r.x + r.width / 2.0, r.y + r.height / 2.0);
            let near = self
                .shown_glyphs()
                .filter(|g| self.same_spread_page(g, glyph))
                .filter(|g| line.is_none_or(|line| self.on_line(line, g)));
            nearest_glyph(near, x, y).is_some_and(|g| self.offset_beside(&g, line, x, y) == offset)
        };
        // 行の直角の向きは行の箱いっぱい。変形した字は、描いた所に合わせる。
        // 縦中横のように字が横に並ぶ所は、行いっぱいの線の中心が隣の字に当たるので、字の幅にする。
        let full = caret(match line {
            Some(line) if glyph.effects().transform.is_none() => {
                caret_across(line.rect, drawn, vertical)
            }
            _ => drawn,
        });
        if gives_back(full) {
            return full;
        }
        let own = caret(drawn);
        if gives_back(own) {
            own
        } else {
            full
        }
    }

    /// `glyph` の字を読み進む向き。行があれば行の向き、無ければ回した字は字の向き、
    /// ほかはその字のページの向き。
    fn reading_direction(&self, glyph: &PageGlyph<'_>, line: Option<&LineBox>) -> FlowDirection {
        match (line, glyph.orientation()) {
            (Some(line), _) => line.inline_direction(),
            (None, GlyphOrientation::TurnedRight) => FlowDirection::TopToBottom,
            (None, GlyphOrientation::TurnedLeft) => FlowDirection::BottomToTop,
            (None, _) => self.page_direction(glyph),
        }
    }

    /// 置いた字形（`ink`）から、1 行を控える。`from` はこの行より前の項目の数、`rect` は行の箱で、
    /// 行の向きにはみ出した字があれば広げる。
    pub(crate) fn push_line(
        &mut self,
        from: usize,
        ink: LineInk,
        mut rect: Rect,
        vertical: bool,
        ends_paragraph: bool,
        // この行が空行なら、行を作った改行の位置。無ければ `NO_BREAK_OFFSET`。
        break_offset: u32,
    ) {
        debug_assert_eq!(
            ink,
            LineInk::of(self.items.opened().get(from..).unwrap_or_default()),
            "字形は LineInk::push で置く"
        );
        let LineInk { text, range } = ink;
        // 字の無い行の範囲は、改行が作った空行ならその改行の位置、ほかは前の行の終わり。
        // ページの範囲を決めたあとで、その中に収める。
        let blank = range.is_none() && break_offset != NO_BREAK_OFFSET;
        let uncounted = blank && break_offset & UNCOUNTED_BREAK != 0;
        let (start, end) = range.unwrap_or_else(|| {
            if blank {
                let at = break_offset & !UNCOUNTED_BREAK;
                return (at, at);
            }
            let at = self.lines.last().map_or(0, |l| l.end);
            (at, at)
        });
        let text = text.unwrap_or(Rect::new(rect.x, rect.y, 0.0, 0.0));
        if text.width > 0.0 && text.height > 0.0 {
            if vertical {
                let bottom = (rect.y + rect.height).max(text.y + text.height);
                rect.y = rect.y.min(text.y);
                rect.height = bottom - rect.y;
            } else {
                let right = (rect.x + rect.width).max(text.x + text.width);
                rect.x = rect.x.min(text.x);
                rect.width = right - rect.x;
            }
        }
        let mut flags = 0;
        if vertical {
            flags |= LINE_VERTICAL;
        }
        if ends_paragraph {
            flags |= LINE_ENDS_PARAGRAPH;
        }
        if uncounted {
            flags |= LINE_UNCOUNTED_BLANK;
        } else if blank {
            flags |= LINE_BLANK;
        }
        self.lines.push(LineBox {
            rect,
            text,
            chapter: u32::try_from(self.chapter_index).unwrap_or(u32::MAX),
            start,
            end,
            flags,
        });
    }

    /// `from` より後に置いた物（項目・リンクの矩形・行）を、まとめてずらす。ページに並びを足したら、
    /// ここと [`Page::append`] と `scale_translate` に足す。
    pub(crate) fn shift_from(&mut self, from: PlacedFrom, dx: f32, dy: f32) {
        group::place(&mut self.groups, from.items, 1.0, dx, dy);
        self.items.translate(from.items, dx, dy);
        for link in self.links.get_mut(from.links..).unwrap_or_default() {
            link.rect.x += dx;
            link.rect.y += dy;
        }
        for line in self.lines.get_mut(from.lines..).unwrap_or_default() {
            line.translate(dx, dy);
        }
        for layer in self.text_layers.get_mut(from.layers..).unwrap_or_default() {
            layer.shift(dx, dy);
        }
    }

    /// 項目と行を置いた順に数え、合わせて `ceiling` に収まる（項目の数, 行の数）を返す。行は、
    /// その字形が現れる所で数える。字の無い行は、次の字のある行と一緒に数える。
    pub(crate) fn fitting(&self, ceiling: usize) -> (usize, usize) {
        // 字形ごとに行を端から探すと字形の数 × 行の数になるので、字のある行を始まりの順に並べておく。
        let mut by_start: Vec<(u32, u32)> = self
            .lines
            .iter()
            .enumerate()
            .filter(|(_, l)| l.start < l.end)
            .map(|(i, l)| (l.start, u32::try_from(i).unwrap_or(u32::MAX)))
            .collect();
        by_start.sort_unstable();
        // 字形を置いた最初の行の番号。字の範囲がその字を含む行だけを、始まりの近いほうから見る。
        let line_of = |g: &PageGlyph<'_>| {
            let after = by_start.partition_point(|&(start, _)| start <= g.char_offset);
            by_start[..after]
                .iter()
                .rev()
                .map(|&(_, i)| i as usize)
                .take_while(|&i| self.lines[i].end > g.char_offset)
                .filter(|&i| self.on_line(&self.lines[i], g))
                .last()
        };
        let (mut items, mut lines) = (0, 0);
        for item in self.items.opened() {
            let mut next = lines;
            if let DisplayItem::Glyph(g) = item {
                if !g.annotation()
                    && g.char_len > 0
                    && !(lines > 0 && self.on_line(&self.lines[lines - 1], &g.borrowed()))
                {
                    if let Some(at) = line_of(&g.borrowed()) {
                        next = lines.max(at + 1);
                    }
                }
            }
            // 最初の項目は、行と合わせて上限を超えても残す。
            if items > 0 && items + 1 + next > ceiling {
                break;
            }
            items += 1;
            lines = next;
        }
        if items == self.items.len() {
            lines = self
                .lines
                .len()
                .min(ceiling.saturating_sub(items).max(lines));
        }
        (items, lines)
    }

    /// 行の範囲をページの範囲に収める。字のある行は元から中にあるので、動くのは字の無い行だけ。
    /// 改行がページの範囲の外にある空行は、位置を持つ空行ではなくする。数えない改行の空行は、次の字の
    /// 位置が範囲の端に寄るだけで、字の無いページでだけ外す。
    ///
    /// `keep_blanks` は、後でページをつなぐときに立てる。空行は位置を変えずに残し、つないだ範囲で
    /// もう 1 度呼んで決める。
    pub(crate) fn clamp_line_ranges(&mut self, keep_blanks: bool) {
        let low = u32::try_from(self.char_start.get()).unwrap_or(u32::MAX);
        let high = u32::try_from(self.char_end.get()).unwrap_or(u32::MAX);
        let moved = &self.moved;
        for line in &mut self.lines {
            if keep_blanks && line.flags & (LINE_BLANK | LINE_UNCOUNTED_BLANK) != 0 {
                continue;
            }
            let start = line.start as usize;
            if moved
                .iter()
                .any(|(lo, hi)| (lo.get()..hi.get()).contains(&start))
            {
                continue;
            }
            if !(low..high).contains(&line.start) {
                line.flags &= !LINE_BLANK;
            }
            if low == high {
                line.flags &= !LINE_UNCOUNTED_BLANK;
            }
            line.start = line.start.clamp(low, high);
            line.end = line.end.clamp(low, high);
        }
    }

    /// `offset` の字を、書いた順と違う所へ移してこのページに置いたか。
    pub(crate) fn holds_moved(&self, offset: CharOffset) -> bool {
        self.moved
            .iter()
            .any(|&(start, end)| start <= offset && offset < end)
    }

    /// このページに `offset` の位置がありうるか。
    fn may_hold(&self, offset: CharOffset) -> bool {
        (self.char_start <= offset && offset <= self.char_end)
            || self
                .moved
                .iter()
                .any(|&(start, end)| start <= offset && offset <= end)
    }

    /// `other` の項目・リンク・行を、後ろに足す。`other` は、同じ組版の結果のページ。
    pub(crate) fn append(&mut self, other: Page) {
        group::append(&mut self.groups, other.groups, self.items.len());
        self.items.open().extend(other.items.into_vec());
        self.links.extend(other.links);
        self.lines.extend(other.lines);
        self.text_layers.extend(other.text_layers);
        debug_assert!(
            self.text_layers.is_empty() || self.base_glyphs().next().is_none(),
            "字形のページと字の層のページは 1 枚に合わせない"
        );
        match (&mut self.ligatures, other.ligatures) {
            (_, None) => {}
            (own @ None, more) => *own = more,
            (Some(own), Some(more)) if Arc::ptr_eq(own, &more) => {}
            (Some(own), Some(more)) => Arc::make_mut(own).merge(&more),
        }
    }

    /// 本文の位置 `at` の合字を分けない。[`ligature::Table`] ができる前の組版の途中で呼ぶ。
    pub(crate) fn keep_unsplit(&mut self, at: u32) {
        let chapter = u32::try_from(self.chapter_index).unwrap_or(u32::MAX);
        Arc::make_mut(self.ligatures.get_or_insert_with(Arc::default)).add_unsplit(chapter, at);
    }

    /// `g` が [`Page::parts`] で分かれうるか。行を探す前に見る。
    fn may_split(&self, g: &PageGlyph<'_>) -> bool {
        g.may_be_ligature() && self.ligatures.is_some()
    }

    /// 合字 `g` の分け方。分けない字形は `None`。`vertical` は字形の行の向き。
    fn split_of(&self, g: &PageGlyph<'_>, vertical: bool) -> Option<&ligature::Split> {
        if !self.may_split(g) {
            return None;
        }
        let key = ligature::Key {
            font: g.font_id,
            weight: g.weight,
            glyph: g.glyph_id,
            chars: g.char_len,
            // 組んだときに立てた字か。丸ごと回した字は、組んだ行の向きが今の行と直角。
            upright: match g.orientation() {
                GlyphOrientation::Upright => vertical,
                GlyphOrientation::TurnedRight | GlyphOrientation::TurnedLeft => !vertical,
                GlyphOrientation::Sideways => false,
            },
        };
        let chapter = u32::try_from(self.chapter_index).unwrap_or(u32::MAX);
        self.ligatures.as_ref()?.find(chapter, &key, g.char_offset)
    }

    /// 合字 `g` の部分。本文の順で、それぞれ字の範囲と、字のマスの中の矩形（`transform` を掛ける前）。
    /// 分けない字形は `None`。`line` は字形の行。`right_to_left` は [`Page::right_to_left`] の値。
    fn parts(
        &self,
        g: &PageGlyph<'_>,
        line: Option<&LineBox>,
        right_to_left: bool,
    ) -> Option<Vec<Part>> {
        let vertical = self.reading_direction(g, line).is_vertical();
        let split = self.split_of(g, vertical)?;
        let count = split.chars.len();
        let mut from = g.char_offset as usize;
        Some(
            split
                .chars
                .iter()
                .enumerate()
                .map(|(i, &chars)| {
                    let drawn = if right_to_left { count - 1 - i } else { i };
                    let part = Part {
                        from,
                        to: from + usize::from(chars),
                        rect: part_rect(g, split, vertical, drawn),
                    };
                    from = part.to;
                    part
                })
                .collect(),
        )
    }

    /// 点（`x`, `y`）を組んだときのマスの上に戻した点が、`parts` のどれの上か（外なら近い方）。
    fn part_at<'p>(&self, parts: &'p [Part], vertical: bool, x: f32, y: f32) -> Option<&'p Part> {
        let gap = |part: &&Part| {
            let (from, length, at) = if vertical {
                (part.rect.y, part.rect.height, y)
            } else {
                (part.rect.x, part.rect.width, x)
            };
            (from - at).max(at - (from + length)).max(0.0)
        };
        parts.iter().min_by(|a, b| gap(a).total_cmp(&gap(b)))
    }

    /// Move every item, link rectangle and the
    /// [content rectangle](Page::content_rect) by (`dx`, `dy`). The page
    /// number boxes a page draws move with the rest.
    pub fn translate(&mut self, dx: f32, dy: f32) {
        self.content.x += dx;
        self.content.y += dy;
        self.shift_from(PlacedFrom::default(), dx, dy);
    }

    /// Uniformly scale every item and link rectangle about the
    /// origin, then translate by (`dx`, `dy`). Glyph font sizes,
    /// shadow offsets and the moves of `transform` effects scale
    /// too.
    pub(crate) fn scale_translate(&mut self, scale: f32, dx: f32, dy: f32) {
        group::place(&mut self.groups, 0, scale, dx, dy);
        fn scale_effects(effects: &mut Option<Arc<DisplayEffects>>, scale: f32, dx: f32, dy: f32) {
            move_page_clip(effects, scale, dx, dy);
            if let Some(effects) = effects {
                let effects = Arc::make_mut(effects);
                // A transform is about the item's own corner, so only its
                // move is a length of the page.
                if let Some(Transform([.., e, f])) = &mut effects.transform {
                    *e *= scale;
                    *f *= scale;
                }
                if let Some(stroke) = &mut effects.stroke {
                    stroke.width *= scale;
                }
                if let Some(tile) = &mut effects.tile {
                    tile.scale(scale);
                }
                if let Some(r) = &mut effects.reference_box {
                    *r = Rect::new(r.x * scale, r.y * scale, r.width * scale, r.height * scale);
                }
                for shadow in &mut effects.shadow {
                    shadow.dx *= scale;
                    shadow.dy *= scale;
                    shadow.blur *= scale;
                    shadow.spread *= scale;
                }
            }
        }
        for line in &mut self.lines {
            line.scale_translate(scale, dx, dy);
        }
        for layer in &mut self.text_layers {
            layer.scale_translate(scale, dx, dy);
        }
        for item in self.items.open() {
            match item {
                DisplayItem::Glyph(g) => {
                    g.x = g.x * scale + dx;
                    g.y = g.y * scale + dy;
                    g.cell_w *= scale;
                    g.cell_h *= scale;
                    g.font_size *= scale;
                    scale_effects(&mut g.effects, scale, dx, dy);
                }
                DisplayItem::Rect(r) => {
                    r.rect.x = r.rect.x * scale + dx;
                    r.rect.y = r.rect.y * scale + dy;
                    r.rect.width *= scale;
                    r.rect.height *= scale;
                    for radius in &mut r.corner_radii {
                        *radius *= scale;
                    }
                    scale_effects(&mut r.effects, scale, dx, dy);
                    if let RectMark::Glyph(anchor) = &mut r.mark {
                        anchor.iter_mut().for_each(|v| *v *= scale);
                    }
                }
                DisplayItem::Image(img) => {
                    img.rect.x = img.rect.x * scale + dx;
                    img.rect.y = img.rect.y * scale + dy;
                    img.rect.width *= scale;
                    img.rect.height *= scale;
                    img.corner_radius *= scale;
                    if img.meta.as_ref().is_some_and(|meta| meta.corners.is_some()) {
                        let corners = img.meta.get_or_insert_default().corners.as_mut();
                        for radius in corners.into_iter().flatten() {
                            *radius *= scale;
                        }
                    }
                    scale_effects(&mut img.effects, scale, dx, dy);
                }
            }
        }
        self.content = Rect::new(
            self.content.x * scale + dx,
            self.content.y * scale + dy,
            self.content.width * scale,
            self.content.height * scale,
        );
        for link in &mut self.links {
            link.rect.x = link.rect.x * scale + dx;
            link.rect.y = link.rect.y * scale + dy;
            link.rect.width *= scale;
            link.rect.height *= scale;
        }
    }

    /// The chapter that `glyph`, a glyph of this page, belongs to. It is the
    /// chapter of [`range`](Page::range), except on a spread composed from
    /// fixed-layout pages of different chapters, where it is the chapter of
    /// the page the glyph comes from. The
    /// [`text_range`](crate::Glyph::text_range) of the glyph is in the text
    /// of this chapter.
    pub fn chapter_of(&self, glyph: Glyph<'_>) -> usize {
        self.placement_chapter(glyph.placement())
    }

    fn placement_chapter<E: EffectsRef>(&self, glyph: &GlyphPlacement<E>) -> usize {
        self.spread_page_of(glyph)
            .map_or(self.chapter_index, |part| part.chapter)
    }

    /// The chapter of the page an item of this page comes from: what
    /// [`chapter_of`](Page::chapter_of) says of a glyph, for rectangles and
    /// images as well.
    pub fn chapter_of_item(&self, item: Item<'_>) -> usize {
        let effects = match item {
            Item::Glyphs(run) => {
                return run
                    .glyphs()
                    .next()
                    .map_or(self.chapter_index, |glyph| self.chapter_of(glyph));
            }
            Item::Rect(rect) => Some(rect.effects()),
            Item::Image(image) => {
                if let Some(chapter) = image.meta.as_ref().and_then(|meta| meta.chapter) {
                    return chapter;
                }
                image.effects.as_deref()
            }
            // A layer holds items of its own; ask them.
            Item::PushLayer(_) | Item::PopLayer => return self.chapter_index,
        };
        effects
            .and_then(|e| e.spread_page.checked_sub(1))
            .and_then(|i| self.spread_pages.get(usize::from(i)))
            .map_or(self.chapter_index, |part| part.chapter)
    }

    /// The range of text of the page a glyph comes from: that of
    /// [`range`](Page::range), except on a spread composed from typeset pages
    /// of different chapters, where it is the range of the glyph's own page.
    pub fn range_of(&self, glyph: Glyph<'_>) -> ChapterRange {
        self.spread_page_of(glyph.placement())
            .map_or_else(|| self.range(), |p| ChapterRange::new(p.chapter, p.text))
    }

    /// The ranges of text the page shows: one for each typeset page of a
    /// spread composed from pages of different chapters, one for each side of
    /// a spread of picture pages with text positions, and otherwise
    /// [`range`](Page::range) alone.
    pub fn ranges(&self) -> Vec<ChapterRange> {
        if self.spread_pages.is_empty() {
            return vec![self.range()];
        }
        self.spread_pages
            .iter()
            .map(|p| ChapterRange::new(p.chapter, p.text))
            .collect()
    }

    fn spread_page_of<E: EffectsRef>(&self, glyph: &GlyphPlacement<E>) -> Option<&SpreadPage> {
        let index = usize::from(glyph.effects().spread_page.checked_sub(1)?);
        self.spread_pages.get(index)
    }

    /// 2 つの字が同じ字のページのものか。章の違うページを合わせていなければ、いつも同じ。
    fn same_spread_page(&self, a: &PageGlyph<'_>, b: &PageGlyph<'_>) -> bool {
        self.spread_pages.is_empty() || a.effects().spread_page == b.effects().spread_page
    }

    /// 字のあるページを読み進む向き。行の分からない字に使う。
    fn page_direction(&self, glyph: &PageGlyph<'_>) -> FlowDirection {
        self.spread_page_of(glyph).map_or_else(
            || inline_flow(self.vertical, self.inline_reversed),
            |part| part.inline,
        )
    }

    /// `line` に置いた本文の字形か。章の違うページの行は、同じ位置の字を持つことがある。
    fn on_line(&self, line: &LineBox, glyph: &PageGlyph<'_>) -> bool {
        (self.spread_pages.is_empty()
            || line.range().chapter_index() == self.placement_chapter(glyph))
            && line.has_glyph(glyph)
    }

    /// [`Page::line_holding`] を、行の一覧 `lines` から引く。
    fn line_from<'a>(&self, lines: &LineLookup<'a>, glyph: &PageGlyph<'_>) -> Option<&'a LineBox> {
        let chapter = (!self.spread_pages.is_empty()).then(|| self.placement_chapter(glyph));
        lines.holding(glyph, chapter)
    }

    /// 章の違う字のページ `other` を、後ろに足す。`other` の項目に、何枚目のページの物かの印を付ける。
    pub(crate) fn append_spread_page(&mut self, mut other: Page) {
        debug_assert!(
            self.text_layers.is_empty() && other.text_layers.is_empty(),
            "字形の見開きは字の層のページと合わせない"
        );
        let Ok(part) = u16::try_from(self.spread_pages.len() + 1) else {
            return;
        };
        self.spread_pages.push(SpreadPage {
            chapter: other.chapter_index,
            inline: inline_flow(other.vertical, other.inline_reversed),
            text: TextRange::new(other.char_start, other.char_end),
        });
        // 装飾は 1 つの区間の項目で分け合っているので、印を付けた写しも分け合う。
        let mut marked: HashMap<*const DisplayEffects, Arc<DisplayEffects>> = HashMap::new();
        let mut originals = Vec::new();
        for item in other.items.open() {
            let own = match item {
                DisplayItem::Glyph(glyph) => &mut glyph.effects,
                DisplayItem::Rect(rect) => &mut rect.effects,
                DisplayItem::Image(image) => &mut image.effects,
            };
            let key = own.as_ref().map_or(std::ptr::null(), Arc::as_ptr);
            let effects = marked.entry(key).or_insert_with(|| {
                originals.extend(own.clone());
                let mut effects = own.as_deref().cloned().unwrap_or_default();
                effects.spread_page = part;
                Arc::new(effects)
            });
            *own = Some(Arc::clone(effects));
        }
        self.append(other);
    }

    /// Whether the page holds any text of the book. A page of images, rules
    /// or nothing does not, and its range of text is empty; a page of text
    /// does, whether or not its range is.
    ///
    /// A picture page that has the positions of the text in it (see
    /// [`FixedLayoutPage::has_text_positions`](crate::book::FixedLayoutPage::has_text_positions)) draws no
    /// glyph but holds that text: this is true, its range is the whole text of
    /// its chapter, and [`lines`](Page::lines) gives where the lines are on
    /// the picture. To tell whether a page draws text, look for an
    /// [`Item::Glyphs`] among its
    /// [`items`](Page::items).
    pub fn has_text(&self) -> bool {
        if !self.text_layers.is_empty() {
            return self.layer_has_text();
        }
        self.base_glyphs().next().is_some()
    }

    fn base_glyphs(&self) -> impl DoubleEndedIterator<Item = PageGlyph<'_>> {
        self.items
            .source()
            .entries()
            .filter_map(|item| match item {
                Entry::Glyph(g) if !g.annotation() => Some(g),
                _ => None,
            })
            .inspect(|_| {
                #[cfg(test)]
                GLYPH_VISITS.with(|visits| visits.set(visits.get() + 1));
            })
    }

    /// 点や範囲で指せる本文の字。`visibility: hidden` の字は除く。
    fn shown_glyphs(&self) -> impl Iterator<Item = PageGlyph<'_>> {
        self.base_glyphs().filter(|g| !g.hidden())
    }

    /// The caret position nearest to a point on the page, for text
    /// selection: the glyph cell containing the point (or the nearest cell
    /// when the point falls in a gap), resolved to the offset before or after
    /// that glyph by which half of the cell along the flow axis the point is
    /// in. In text that runs right to left, the right half is before the
    /// glyph. `None` on pages with no base text.
    ///
    /// On a ruby reading or an emphasis mark, the position is one in the text
    /// that it belongs to.
    ///
    /// Text hidden with `visibility: hidden` cannot be pointed at: the
    /// position is that of the nearest text that shows. Text made transparent
    /// with `opacity: 0` or a transparent colour is not treated as hidden.
    ///
    /// This is a place between characters. For the character under the point,
    /// use [`Page::char_at_point`].
    pub fn position_at_point(&self, point: impl Into<Point>) -> Option<BookPosition> {
        let Point { x, y } = point.into();
        if !self.text_layers.is_empty() {
            return self.layer_position_at_point(x, y);
        }
        // 読みや圏点の上の点は、その親文字の中から位置を選ぶ。
        let within = match self.glyph_at_point(x, y) {
            Some(g) if g.of_base() => Some((g, g.text_range())),
            _ => None,
        }
        .filter(|&(of, r)| {
            self.shown_glyphs()
                .any(|g| self.same_spread_page(&g, &of) && in_range(&g, r.start(), r.end()))
        });
        // 字の無い所で空行の中なら、その改行の位置。
        if self.glyph_at_point(x, y).is_none() {
            let blank = self.lines.iter().rfind(|l| {
                l.flags & (LINE_BLANK | LINE_UNCOUNTED_BLANK) != 0 && l.rect.contains((x, y))
            });
            if let Some(line) = blank {
                let chapter = if self.spread_pages.is_empty() {
                    self.chapter_index
                } else {
                    line.range().chapter_index()
                };
                return Some(BookPosition::new(
                    chapter,
                    CharOffset::new(line.start as usize),
                ));
            }
        }
        let shown = self.shown_glyphs().filter(|g| {
            within.is_none_or(|(of, r)| {
                self.same_spread_page(g, &of) && in_range(g, r.start(), r.end())
            })
        });
        let glyph = nearest_glyph(shown, x, y)?;
        let offset = self.offset_beside(&glyph, self.line_holding(&glyph), x, y);
        Some(BookPosition::new(
            self.placement_chapter(&glyph),
            CharOffset::new(offset),
        ))
    }

    /// 点（`x`, `y`）が指す、`glyph` の前か後ろの位置。`line` は字形の行。
    fn offset_beside(
        &self,
        glyph: &PageGlyph<'_>,
        line: Option<&LineBox>,
        x: f32,
        y: f32,
    ) -> usize {
        let g = glyph;
        if let Some(all) = self.cell_of_same_chars(glyph, line) {
            // 行で分かれた式は、先頭の行を指すと前、最後の行を指すと後ろ。
            let far_side = match self.lines_around(glyph, line) {
                (false, true) => false,
                (true, false) => true,
                // 式は左から右に組むので、右から左の段落でも向きを反転しない。反転するのは、
                // 回したページの逆に読む行だけ。
                _ => {
                    let past_middle = if self.reading_direction(glyph, line).is_vertical() {
                        y > all.y + all.height / 2.0
                    } else {
                        x > all.x + all.width / 2.0
                    };
                    past_middle != line.is_some_and(LineBox::is_reversed)
                }
            };
            return g.char_offset as usize + if far_side { usize::from(g.char_len) } else { 0 };
        }
        // Which half of the cell: undo the glyph's transform and look at the
        // point in the cell as it was laid out.
        let (x, y) = in_cell(g, x, y);
        let vertical = self.reading_direction(g, line).is_vertical();
        let right_to_left = self.right_to_left(g, line);
        let parts = self.parts(g, line, right_to_left);
        let part = parts
            .as_deref()
            .and_then(|parts| self.part_at(parts, vertical, x, y));
        let (cell, from, to) = part.map_or_else(
            || {
                let from = g.char_offset as usize;
                (g.cell(), from, from + g.char_len as usize)
            },
            |part| (part.rect, part.from, part.to),
        );
        if far_side(cell, self.reading_direction(g, line), x, y) != right_to_left {
            to
        } else {
            from
        }
    }

    /// `glyph` と同じ範囲を持つ字形（`alttext` の式）がほかにもあれば、まとめて囲む矩形。`line` を
    /// 渡したときは、その行の字形だけを囲む。
    fn cell_of_same_chars(&self, glyph: &PageGlyph<'_>, line: Option<&LineBox>) -> Option<Rect> {
        // 式の字形でなければ、ページの字形をなめない。
        if !glyph.described() || glyph.char_len == 0 {
            return None;
        }
        let mut count = 0usize;
        let all = self
            .shown_glyphs()
            .filter(|g| same_chars(g, glyph))
            .inspect(|_| count += 1)
            .filter(|g| line.is_none_or(|l| self.on_line(l, g)))
            .map(|g| g.cell())
            .reduce(union_rect);
        all.filter(|_| count > 1)
    }

    /// `glyph` と同じ範囲の字形が、`line` より前の行と後ろの行にあるか。
    fn lines_around(&self, glyph: &PageGlyph<'_>, line: Option<&LineBox>) -> (bool, bool) {
        let Some(at) = line.and_then(|line| self.lines.iter().position(|l| l == line)) else {
            return (false, false);
        };
        let mut row = at;
        self.shown_glyphs()
            .filter(|g| same_chars(g, glyph))
            .filter_map(|g| {
                let index = self.line_index_from(&g, row);
                row = index.unwrap_or(row);
                index
            })
            .fold((false, false), |(before, after), i| {
                (before || i < at, after || i > at)
            })
    }

    /// `glyph` を置いた行。
    fn line_holding(&self, glyph: &PageGlyph<'_>) -> Option<&LineBox> {
        self.line_index(glyph).map(|i| &self.lines[i])
    }

    /// `glyph` を置いた行の番号。
    fn line_index(&self, glyph: &PageGlyph<'_>) -> Option<usize> {
        self.lines.iter().rposition(|l| self.on_line(l, glyph))
    }

    /// 式の字形を置いた行の番号。`from` の行から先を先に探す。字形は行の順に並ぶので、続けて
    /// 引くと、行の数だけなめ直さずに済む。
    fn line_index_from(&self, glyph: &PageGlyph<'_>, from: usize) -> Option<usize> {
        let from = from.min(self.lines.len());
        (from..self.lines.len())
            .chain(0..from)
            .find(|&i| self.on_line(&self.lines[i], glyph))
    }

    /// The text of the glyph under a point, for a long press on a word or a
    /// character. Of a ligature, the characters of the letter under the point
    /// are given, a letter being a grapheme cluster: an accented letter or an
    /// emoji sequence is not divided.
    ///
    /// A ruby reading or an emphasis mark gives the text that it belongs to,
    /// the space between the letters of a reading included. A reading may
    /// belong to text that goes on past the line or the page it is on. A
    /// `ruby` is one unit: however many `rt` it has, the range is that of its
    /// whole base, not of the part that one `rt` reads.
    ///
    /// `None` when there is no such glyph under the point: on text hidden
    /// with `visibility: hidden`, in a margin, in the space between lines or
    /// letters of the text, and on a list marker. Where the nearest character
    /// is wanted, use [`Page::position_at_point`].
    pub fn char_at_point(&self, point: impl Into<Point>) -> Option<ChapterRange> {
        let Point { x, y } = point.into();
        if !self.text_layers.is_empty() {
            return self.layer_char_at_point(x, y);
        }
        let found = self.glyph_at_point(x, y)?;
        let mut holder = found;
        if found.text_range().is_empty() && found.continues_cluster() {
            // まとまりの続きの字形は範囲を持たない。終わりが同じ、前の字形の範囲を返す。
            holder = self
                .base_glyphs()
                .filter(|g| self.same_spread_page(g, &found))
                .find(|g| {
                    let range = g.text_range();
                    !range.is_empty() && range.end() == found.text_range().end()
                })?;
        }
        let mut range = holder.text_range();
        if !found.annotation() {
            // 合字は、点の下の部分の字だけ。
            let line = self.line_holding(&holder);
            let right_to_left = self.right_to_left(&holder, line);
            if let Some(parts) = self.parts(&holder, line, right_to_left) {
                let (x, y) = in_cell(&found, x, y);
                if let Some(part) = self.part_at(
                    &parts,
                    self.reading_direction(&holder, line).is_vertical(),
                    x,
                    y,
                ) {
                    range = TextRange::new(CharOffset::new(part.from), CharOffset::new(part.to));
                }
            }
        }
        (!range.is_empty()).then(|| ChapterRange::new(self.placement_chapter(&found), range))
    }

    /// 点の下にある、本文の字か、親文字の読みと圏点の字形。
    fn glyph_at_point(&self, x: f32, y: f32) -> Option<PageGlyph<'_>> {
        let glyphs = || {
            self.items.source().entries().filter_map(|item| match item {
                Entry::Glyph(g) if (!g.annotation() || g.of_base()) && !g.hidden() => Some(g),
                _ => None,
            })
        };
        let mut found: Option<(PageGlyph<'_>, i32)> = None;
        for g in glyphs().filter(|g| covers_point(g, x, y)) {
            let layer = paint_layer(g.z_index);
            // 同じ層なら本文の字を先にする。本文どうし、読みどうしは `paints_over` で決める。
            let above = |(top, k): (PageGlyph<'_>, i32)| {
                layer > k
                    || (layer == k
                        && (top.annotation() && !g.annotation()
                            || top.annotation() == g.annotation() && paints_over(layer, k)))
            };
            if found.is_none_or(above) {
                found = Some((g, layer));
            }
        }
        if let Some((g, _)) = found {
            return Some(g);
        }
        // 読みの字の間。同じ行に続く、同じ親文字の読みは、ひと続きとして扱う。
        let mut run: Option<(PageGlyph<'_>, Rect)> = None;
        for g in glyphs().filter(|g| g.of_base() && g.effects().transform.is_none()) {
            run = match run {
                Some((first, around))
                    if g.text_range() == first.text_range()
                        && self.same_spread_page(&g, &first)
                        && if self.page_direction(&first).is_vertical() {
                            (g.x - first.x).abs() < 1.0
                        } else {
                            (g.y - first.y).abs() < 1.0
                        } =>
                {
                    let around = union_rect(around, g.cell());
                    if around.contains((x, y)) {
                        return Some(first);
                    }
                    Some((first, around))
                }
                _ => Some((g, g.cell())),
            };
        }
        None
    }

    /// Rectangles covering the chars of `range` on this
    /// page, merged per column/row segment. A character drawn with a
    /// `transform` is covered where it is drawn: a segment holding one is the
    /// rectangle around the transformed cells, as for a [`LinkArea`]. Used for
    /// selection and marker/highlight backgrounds. Text hidden with
    /// `visibility: hidden` is not covered. Ranges are clamped to the
    /// page; an empty or off-page range yields no rectangles.
    ///
    /// Ruby readings and emphasis marks are not covered. To cover them too,
    /// take the cells of the annotation glyphs whose
    /// [`Glyph::text_range`](crate::Glyph::text_range) meets the range.
    ///
    /// It takes a [`ChapterRange`] or a [`BookRange`], so that a selection
    /// that crosses chapters can be given to every page as it is: each page
    /// covers the part that is in its chapter. A spread of fixed-layout pages
    /// of different chapters covers, on each of its pages, the part that is in
    /// the chapter of that page.
    pub fn rects_for_range(&self, range: impl Into<BookRange>) -> Vec<Rect> {
        let range = range.into();
        if !self.text_layers.is_empty() {
            return self.layer_rects(range);
        }
        if self.spread_pages.is_empty() {
            return self.rects_in_chapter(range, self.chapter_index, 0);
        }
        (1..=u16::MAX)
            .zip(&self.spread_pages)
            .flat_map(|(part, p)| self.rects_in_chapter(range, p.chapter, part))
            .collect()
    }

    /// `range` のうち、章 `chapter` の字のページ `part`（0 はページ全体）にある分の矩形。
    fn rects_in_chapter(&self, range: BookRange, chapter: usize, part: u16) -> Vec<Rect> {
        let (start, end) = (range.start(), range.end());
        if chapter < start.chapter_index || chapter > end.chapter_index {
            return Vec::new();
        }
        let from = if chapter == start.chapter_index {
            start.char_offset
        } else {
            CharOffset::new(0)
        };
        let to = if chapter == end.chapter_index {
            end.char_offset
        } else {
            CharOffset::new(usize::MAX)
        };
        self.rects_in(TextRange::new(from, to), part)
    }

    /// [`Page::rects_for_range`] の中身。章は字のページ `part` の章。
    fn rects_in(&self, range: TextRange, part: u16) -> Vec<Rect> {
        let vertical = part
            .checked_sub(1)
            .and_then(|i| self.spread_pages.get(usize::from(i)))
            .map_or(self.vertical, |p| p.inline.is_vertical());
        let (start, end) = (range.start(), range.end());
        if range.is_empty() {
            return Vec::new();
        }
        let mut rects: Vec<Rect> = Vec::new();
        // 区間ごとの、描く所を囲む矩形と、`transform` のある字があるか。
        let mut drawn: Vec<(Rect, bool)> = Vec::new();
        let mut previous: Option<PageGlyph<'_>> = None;
        // 直前の字形の行（式の字形だけ）と、次の式の字形の行を探し始める行。
        let (mut row, mut hint) = (None, 0);
        // 向きの違う行か、逆に読む行（回したページだけ）があるページだけ、字の行を引く。
        let lookup = self
            .lines
            .iter()
            .any(|l| {
                l.flags & LINE_REVERSED != 0
                    || (l.writing_mode() == WritingMode::Vertical) != vertical
            })
            .then(|| LineLookup::new(&self.lines));
        for g in self.shown_glyphs() {
            if !in_range(&g, start, end) || (part != 0 && g.effects().spread_page != part) {
                continue;
            }
            // 同じ範囲の字形（`alttext` の式）は、行ごとにまとめて 1 つの矩形にする。
            let above = row;
            row = g
                .described()
                .then(|| self.line_index_from(&g, hint))
                .flatten();
            hint = row.unwrap_or(hint);
            let joined = previous.is_some_and(|p| same_chars(&p, &g)) && above == row;
            previous = Some(g);
            let mut r = g.cell();
            // 合字は、範囲に入る部分だけ。全部の字が入る合字はマスのままなので、部分を求めない。
            let at_char = g.char_offset as usize;
            let cut_by_range =
                at_char < start.get() || at_char + usize::from(g.char_len) > end.get();
            let parts = (cut_by_range && self.may_split(&g))
                .then(|| {
                    let line = self.line_holding(&g);
                    self.parts(&g, line, self.right_to_left(&g, line))
                })
                .flatten();
            if let Some(parts) = parts {
                let inside = parts
                    .iter()
                    .filter(|p| p.to > start.get() && p.from < end.get())
                    .map(|p| p.rect)
                    .reduce(union_rect);
                match inside {
                    Some(inside) => r = inside,
                    None => continue,
                }
            }
            // 逆に読む行は、次の字が手前（左か上）に来る。
            let (vertical, reversed) = lookup.as_ref().map_or((vertical, false), |lines| {
                let direction = self.reading_direction(&g, self.line_from(lines, &g));
                (direction.is_vertical(), direction.is_reversed())
            });
            let merged = merge_rect(&mut rects, r, vertical, reversed, joined);
            if !merged {
                rects.push(r);
            }
            let transform = g.effects().transform;
            let mine = transformed_part(g.cell(), r, transform);
            match drawn.get_mut(rects.len() - 1) {
                Some(d) => *d = (union_rect(d.0, mine), d.1 || transform.is_some()),
                None => drawn.push((mine, transform.is_some())),
            }
        }
        for (rect, (around, transformed)) in rects.iter_mut().zip(drawn) {
            if transformed {
                *rect = around;
            }
        }
        rects
    }

    /// Background rectangles for a highlight/marker over the char
    /// range, ready for [`Page::insert_behind_text`] (behind the glyphs)
    /// or to draw as an overlay.
    pub fn highlight_rects(&self, range: impl Into<BookRange>, color: Color) -> Vec<RectPlacement> {
        self.rects_for_range(range)
            .into_iter()
            .map(|r| RectPlacement::new(r, color))
            .collect()
    }

    /// Insert rectangles behind the text of this page. A rectangle covers the
    /// glyphs whose cell centre, as drawn, lies inside it, and a ligature when
    /// the centre of one of its letters does. It goes just before the first of
    /// those in the topmost layer (a larger `z-index`, or a box out of the flow
    /// or moved by its insets), so it paints over the backgrounds drawn before
    /// that glyph and under the glyph. A rectangle that covers no glyph goes before the first glyph of the page, or at the
    /// end of the items when the page has no glyph. Rectangles that end up in
    /// front of the same glyph keep the order they were given in. The page's
    /// own items keep their order, so inserting nothing leaves `items`
    /// unchanged.
    ///
    /// A picture page has no glyph, so the rectangles are drawn over the
    /// picture: give them a translucent colour.
    pub fn insert_behind_text(&mut self, rects: Vec<RectPlacement>) {
        self.insert_behind_glyphs(rects, None);
    }

    /// [`Page::insert_behind_text`]。`range` があれば、その範囲の字を覆う所を先に探す。
    fn insert_behind_glyphs(&mut self, rects: Vec<RectPlacement>, range: Option<ChapterRange>) {
        if rects.is_empty() {
            return;
        }
        // どの字も同じ層にあるページ（ほとんどのページ）は、最初の覆う字が答え。
        let flat = self.items.source().all_z_indices(|z| paint_layer(z) == 0);
        // 行の向きが混じるページだけ、合字の行を探す。
        let turned = self
            .lines
            .iter()
            .any(|line| (line.writing_mode() == WritingMode::Vertical) != self.vertical);
        for mut rect in rects {
            rect.mark = RectMark::Added;
            let area = rect.rect;
            // `Rect::contains` と違い、右と下の辺も含める。行の端の字の枠にちょうど合わせた
            // 四角は、丸めで中心が辺に乗っても、その字を覆うと数える。
            let holds_centre = |cell: Rect| {
                let (cx, cy) = (cell.x + cell.width / 2.0, cell.y + cell.height / 2.0);
                cx >= area.x
                    && cx <= area.x + area.width
                    && cy >= area.y
                    && cy <= area.y + area.height
            };
            // 合字は、どれかの部分の中心が入れば覆う。部分を求めるのは、四角が字の一部にだけ重なるとき。
            let covers = |glyph: &PageGlyph<'_>| {
                let transform = glyph.effects().transform;
                let cell = transformed_bounds(glyph.cell(), transform);
                if !self.may_split(glyph) {
                    return holds_centre(cell);
                }
                let (right, bottom) = (area.x + area.width, area.y + area.height);
                if cell.x >= area.x
                    && cell.y >= area.y
                    && cell.x + cell.width <= right
                    && cell.y + cell.height <= bottom
                {
                    return true;
                }
                if cell.x > right
                    || cell.y > bottom
                    || cell.x + cell.width < area.x
                    || cell.y + cell.height < area.y
                {
                    return false;
                }
                let vertical = if turned {
                    self.reading_direction(glyph, self.line_holding(glyph))
                        .is_vertical()
                } else {
                    self.vertical
                };
                // どの字がどの部分かは要らないので、描く順の矩形だけを見る。
                match self.split_of(glyph, vertical) {
                    Some(split) => (0..split.chars.len()).any(|drawn| {
                        let part = part_rect(glyph, split, vertical, drawn);
                        holds_centre(transformed_part(glyph.cell(), part, transform))
                    }),
                    None => holds_centre(cell),
                }
            };
            // 覆う字のうち、上に描くものの中で最初の字。
            let covering = |wanted: Option<ChapterRange>| {
                let mut found: Option<(usize, i32)> = None;
                for (index, item) in self.items.source().entries().enumerate() {
                    let Entry::Glyph(glyph) = item else {
                        continue;
                    };
                    let glyph = &glyph;
                    let wanted = wanted.is_none_or(|r| {
                        !glyph.annotation()
                            && (self.spread_pages.is_empty()
                                || self.placement_chapter(glyph) == r.chapter_index())
                            && in_range(glyph, r.range().start(), r.range().end())
                    });
                    let layer = paint_layer(glyph.z_index);
                    if wanted && covers(glyph) && found.is_none_or(|(_, l)| layer > l) {
                        found = Some((index, layer));
                    }
                    if flat && found.is_some() {
                        break;
                    }
                }
                found.map(|(index, _)| index)
            };
            let covered = covering(range).or_else(|| range.and_then(|_| covering(None)));
            // 覆う字が無ければ、最初の字の下に敷く。
            let glyph = covered.or_else(|| {
                self.items
                    .source()
                    .entries()
                    .position(|item| matches!(item, Entry::Glyph(_)))
            });
            if let Some(Entry::Glyph(glyph)) =
                glyph.map(|i| self.items.source().entry(i, &mut Default::default()))
            {
                rect.z_index = glyph.z_index;
            }
            // 覆う字の下に敷く矩形は、その字と同じまとまりに入る。覆う字の無い矩形は、
            // どのまとまりにも入れない。
            let index = match covered {
                Some(index) => {
                    group::inserted(&mut self.groups, index);
                    index
                }
                None => {
                    let index = glyph.unwrap_or(self.items.len());
                    group::inserted_outside(&mut self.groups, index)
                }
            };
            self.items.insert_rect(index, rect);
        }
    }

    /// Draw highlights (search hits, markers) as background rectangles
    /// behind the glyphs of this page, with
    /// [`Page::insert_behind_text`]. Only the highlights of this page's
    /// chapter are used. Call it on a page you got from the engine; the
    /// page boundaries do not change.
    ///
    /// This writes the highlight into the page, which suits a page that is
    /// saved or drawn once. For a highlight that moves (a selection, the
    /// current search hit), draw the rectangles of
    /// [`Page::highlight_rects`] over or under the page yourself, or take them
    /// out again with [`Page::clear_highlights`].
    ///
    /// On a picture page with text positions the highlight is drawn over the
    /// picture, so give it a translucent colour.
    pub fn apply_highlights(&mut self, highlights: &[crate::Highlight]) {
        for highlight in highlights {
            let chapter = highlight.range.chapter_index();
            let here = if self.spread_pages.is_empty() {
                chapter == self.chapter_index
            } else {
                self.spread_pages.iter().any(|p| p.chapter == chapter)
            };
            if here {
                let rects = self.highlight_rects(highlight.range, highlight.color);
                self.insert_behind_glyphs(rects, Some(highlight.range));
            }
        }
    }

    /// Remove every rectangle that [`Page::apply_highlights`] and
    /// [`Page::insert_behind_text`] added, leaving the page as it was laid out.
    /// That includes the rectangles you gave to `insert_behind_text` yourself:
    /// put the ones to keep in again afterwards. A rectangle added with
    /// [`push_rect`](Page::push_rect), or put into `items` directly, stays.
    pub fn clear_highlights(&mut self) {
        if self.groups.is_some() && self.items.has_added_rects() {
            let mut count = 0u32;
            let kept: Vec<u32> = std::iter::once(0)
                .chain(self.items.source().entries().map(|item| {
                    count += u32::from(!matches!(item, Entry::Rect(rect) if rect.is_added()));
                    count
                }))
                .collect();
            group::renumber(&mut self.groups, &kept);
        }
        self.items.remove_added_rects();
    }

    /// Put the items in painting order: a stable sort by `z-index`, and within
    /// one value the boxes that are out of the flow or moved by their insets
    /// after the rest, so that the others keep the order they were laid out in.
    /// The links are ordered the same way, the topmost last. The engine
    /// calls this once on every page it hands out, after the page is composed.
    pub(crate) fn sort_by_paint_order(&mut self) {
        // 組版がまとまりを出すようになったら、まとまりを 1 つの物として並べる。
        debug_assert!(self.groups.is_none(), "sorting would tear layers apart");
        if !self.items.source().is_sorted_by_z(paint_layer) {
            self.edit(|page| {
                page.items
                    .open()
                    .sort_by_key(|item| paint_layer(item.z_index()));
            });
        }
        // 押した所のリンクは後ろから探すので、リンクも描く順に並べる。
        self.links.sort_by_key(|link| paint_layer(link.z_index));
    }

    /// Images placed on this page, in drawing order.
    pub fn images(&self) -> impl Iterator<Item = &ImagePlacement> {
        self.items.source().images()
    }

    /// Topmost image drawn at the point (see [`ImagePlacement::contains`]), for
    /// tap-to-zoom. `None` when the point is not on an image.
    pub fn image_at_point(&self, point: impl Into<Point>) -> Option<&ImagePlacement> {
        let point = point.into();
        self.items
            .source()
            .images()
            .rev()
            .find(|img| img.contains(point))
    }
}

/// 組んでいる間の `z_index` は、位置指定の箱の項目に、この値を足して印を付ける。CSS の
/// `z-index` は 10 万で切るので、印の無い値とは重ならない。
const POSITIONED: i32 = 1 << 30;

/// 点にいちばん近いマスの字形。
/// 本文の同じ字の並びを指す字形か。
fn same_chars(a: &PageGlyph<'_>, b: &PageGlyph<'_>) -> bool {
    a.described()
        && b.described()
        // 章の違う見開きでは、左右のページが同じ番号の字を持つ。
        && a.effects().spread_page == b.effects().spread_page
        && a.char_offset == b.char_offset
        && a.char_len == b.char_len
        && a.char_len > 0
}

fn nearest_glyph<'a>(
    glyphs: impl Iterator<Item = PageGlyph<'a>>,
    x: f32,
    y: f32,
) -> Option<PageGlyph<'a>> {
    // 同じ距離なら、上に描いた字を選ぶ。
    let mut best: Option<(PageGlyph<'_>, f32, i32)> = None;
    // Marks have an empty cell; their base glyph carries the same chars.
    for g in glyphs.filter(|g| g.cell_w > 0.0 && g.cell_h > 0.0) {
        let dist = distance_squared(transformed_bounds(g.cell(), g.effects().transform), x, y);
        let layer = paint_layer(g.z_index);
        // 重なる箱どうしでは、後に組んだ字が上になる。
        let above = |k: i32| layer > k || (dist == 0.0 && paints_over(layer, k));
        if best.is_none_or(|(_, d, k)| dist < d || (dist == d && above(k))) {
            best = Some((g, dist, layer));
        }
    }
    best.map(|(g, ..)| g)
}

/// 点から矩形までの距離の 2 乗。中なら 0。
fn distance_squared(rect: Rect, x: f32, y: f32) -> f32 {
    let dx = (rect.x - x).max(x - (rect.x + rect.width)).max(0.0);
    let dy = (rect.y - y).max(y - (rect.y + rect.height)).max(0.0);
    dx * dx + dy * dy
}

/// 点が、`direction` に読み進む字の枠の、後ろの半分にあるか。
fn far_side(cell: Rect, direction: FlowDirection, x: f32, y: f32) -> bool {
    let past_middle = if direction.is_vertical() {
        y > cell.y + cell.height / 2.0
    } else {
        x > cell.x + cell.width / 2.0
    };
    past_middle != direction.is_reversed()
}

/// `drawn` の字の手前か、`far` なら後ろの端に立てるキャレット。行の直角の向きは `across` いっぱい。
fn caret_along(drawn: Rect, across: Rect, vertical: bool, far: bool) -> Rect {
    // 字の境の線の上の点は、隣の字とどちらとも取れるので、字の内側へわずかに寄せる。
    let along = |from: f32, len: f32| {
        let inset = (len / 4.0).min(0.01);
        if far {
            from + len - inset
        } else {
            from + inset
        }
    };
    if vertical {
        Rect::new(across.x, along(drawn.y, drawn.height), across.width, 0.0)
    } else {
        Rect::new(along(drawn.x, drawn.width), across.y, 0.0, across.height)
    }
}

/// 行の箱 `row` でキャレットを伸ばす幅。`line-height` を詰めた行は箱が字より低いので、字の
/// 端まで伸ばす。
fn caret_across(row: Rect, letter: Rect, vertical: bool) -> Rect {
    if vertical && row.width < letter.width {
        let x = row.x.min(letter.x);
        let right = (row.x + row.width).max(letter.x + letter.width);
        Rect::new(x, row.y, right - x, row.height)
    } else if !vertical && row.height < letter.height {
        let y = row.y.min(letter.y);
        let bottom = (row.y + row.height).max(letter.y + letter.height);
        Rect::new(row.x, y, row.width, bottom - y)
    } else {
        row
    }
}

/// `r` を、直前の矩形と同じ行（縦なら列）で続いていればつなぐ。つないだら `true`。`joined` は、
/// 直前の字と同じ 1 つの物（式）で、いつもつなぐ。
fn merge_rect(rects: &mut [Rect], r: Rect, vertical: bool, reversed: bool, joined: bool) -> bool {
    let Some(last) = rects.last_mut() else {
        return false;
    };
    let same_line = if vertical {
        (last.x - r.x).abs() < 1.0 && (last.width - r.width).abs() < 1.0
    } else {
        (last.y - r.y).abs() < 1.0 && (last.height - r.height).abs() < 1.0
    };
    let contiguous = if vertical {
        (r.y - (last.y + last.height)).abs() < 2.0
    } else {
        (r.x - (last.x + last.width)).abs() < 2.0
    };
    if joined {
        *last = union_rect(*last, r);
        return true;
    }
    // 逆に読む行は、次の字が手前（左か上）に来る。
    let before = if vertical {
        (last.y - (r.y + r.height)).abs() < 2.0
    } else {
        (last.x - (r.x + r.width)).abs() < 2.0
    };
    if same_line && reversed && before {
        if vertical {
            last.height = last.y + last.height - r.y;
            last.y = r.y;
        } else {
            last.width = last.x + last.width - r.x;
            last.x = r.x;
        }
        true
    } else if same_line && contiguous {
        if vertical {
            last.height = r.y + r.height - last.y;
        } else {
            last.width = r.x + r.width - last.x;
        }
        true
    } else {
        false
    }
}

/// 描く順の鍵。小さいほど先に描く。同じ `z-index` では、位置指定の箱が後で、鍵は奇数になる。
pub(crate) fn paint_layer(z_index: i32) -> i32 {
    if z_index > POSITIONED / 2 {
        (z_index - POSITIONED) * 2 + 1
    } else {
        z_index * 2
    }
}

/// `z_index` に、位置指定の箱の印を付ける。自分の `z-index` が無ければ、箱の `box_z` を持つ。
pub(crate) fn mark_positioned(z_index: i32, box_z: i32) -> i32 {
    let own = if z_index > POSITIONED / 2 {
        z_index - POSITIONED
    } else {
        z_index
    };
    POSITIONED + if own != 0 { own } else { box_z }
}

/// `z_index` の値を `box_z` に置き換える。位置指定の箱の印は残す。
pub(crate) fn restack(z_index: i32, box_z: i32) -> i32 {
    if z_index > POSITIONED / 2 {
        POSITIONED + box_z
    } else {
        box_z
    }
}

/// 点を、字の `transform` を掛ける前のマスの上に戻す。戻せない変形は、中心どうしを合わせる。
fn in_cell(g: &PageGlyph<'_>, x: f32, y: f32) -> (f32, f32) {
    let Some(m) = g.effects().transform else {
        return (x, y);
    };
    match inverse(m) {
        Some(back) => {
            let Point { x: lx, y: ly } = back.apply((x - g.x, y - g.y));
            (g.x + lx, g.y + ly)
        }
        None => {
            let drawn = transformed_bounds(g.cell(), Some(m));
            (
                x - (drawn.x + drawn.width / 2.0) + (g.x + g.cell_w / 2.0),
                y - (drawn.y + drawn.height / 2.0) + (g.y + g.cell_h / 2.0),
            )
        }
    }
}

/// 字が `start..end` の範囲にあるか。クラスタの 2 つ目からの字は、そこで終わる字と一緒に扱う。
/// 点が、描いた字のマスの中にあるか。
fn covers_point(g: &PageGlyph<'_>, x: f32, y: f32) -> bool {
    if g.cell_w <= 0.0 || g.cell_h <= 0.0 {
        return false;
    }
    let cell = g.cell();
    // 変形のある字は、戻せるなら組んだときのマスの上で調べる。
    let (cell, x, y) = match g.effects().transform {
        None => (cell, x, y),
        Some(m) => match inverse(m) {
            Some(back) => {
                let Point { x: lx, y: ly } = back.apply((x - g.x, y - g.y));
                (cell, g.x + lx, g.y + ly)
            }
            None => (transformed_bounds(cell, Some(m)), x, y),
        },
    };
    x >= cell.x && x < cell.x + cell.width && y >= cell.y && y < cell.y + cell.height
}

fn in_range(g: &PageGlyph<'_>, start: CharOffset, end: CharOffset) -> bool {
    let at = g.char_offset as usize;
    if g.continues_cluster() {
        at > start.get() && at <= end.get()
    } else {
        at + g.char_len as usize > start.get() && at < end.get()
    }
}

/// A tappable/clickable link area in page coordinates.
#[derive(Debug, Clone)]
pub struct LinkArea {
    pub(crate) rect: Rect,
    pub(crate) target: LinkTarget,
    /// この矩形の字が入る表示項目の範囲。組む間だけ使い、描く順に並べた後は意味を持たない。
    /// 画像のリンクは空。
    pub(crate) glyphs: std::ops::Range<u32>,
    /// 項目の `z_index` と同じ形の、描く順の鍵。
    pub(crate) z_index: i32,
}

impl LinkArea {
    /// The area on the page.
    pub fn rect(&self) -> Rect {
        self.rect
    }

    /// Where the link leads.
    pub fn target(&self) -> &LinkTarget {
        &self.target
    }
}

/// Where a [`LinkArea`] leads.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LinkTarget {
    /// A place in the book: the link's `href` names a chapter.
    Internal {
        /// Resolved target: archive path, with `#fragment` when the link has one.
        href: Arc<str>,
        /// Index of the target chapter.
        chapter_index: usize,
    },
    /// Anything else: an external URL, or an archive path that is not a chapter.
    External {
        /// The link's target as written, resolved against the chapter's path.
        href: Arc<str>,
    },
}

impl LinkTarget {
    /// The link's target as a string, whichever kind it is.
    pub fn href(&self) -> &str {
        match self {
            LinkTarget::Internal { href, .. } | LinkTarget::External { href } => href,
        }
    }
}

/// One drawable element on a page.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub(crate) enum DisplayItem {
    /// A glyph (one character of text, a ruby character, a marker).
    Glyph(GlyphPlacement),
    /// A filled rectangle (a background, a border, a rule).
    Rect(RectPlacement),
    /// A raster image.
    Image(ImagePlacement),
}

/// An item of a page that can be changed where it is; see
/// [`Page::for_each_item_mut`].
#[derive(Debug)]
#[non_exhaustive]
pub enum ItemMut<'a> {
    /// A glyph, of which only the decorations can be changed.
    Glyph(GlyphMut<'a>),
    /// A filled rectangle.
    Rect(&'a mut RectPlacement),
    /// A raster image.
    Image(&'a mut ImagePlacement),
}

/// A glyph on a page to change: read it with [`GlyphMut::glyph`], and change
/// its decorations with [`GlyphMut::effects_mut`].
#[derive(Debug)]
pub struct GlyphMut<'a> {
    // `DerefMut` は作らない。字形はそのページの字体の貸し出しに結び付いているので、
    // 中身を入れ替えられてはいけない。
    glyph: &'a mut GlyphPlacement,
}

impl GlyphMut<'_> {
    /// The glyph, to read.
    pub fn glyph(&self) -> Glyph<'_> {
        Glyph::new(self.glyph)
    }

    /// Mutable decorations, allocating (or unsharing) on first use.
    pub fn effects_mut(&mut self) -> &mut DisplayEffects {
        self.glyph.effects_mut()
    }
}

/// A direction on the page, along which lines or characters follow one
/// another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FlowDirection {
    /// Towards the right.
    LeftToRight,
    /// Towards the left.
    RightToLeft,
    /// Downwards.
    TopToBottom,
    /// Upwards.
    BottomToTop,
}

/// Which way the lines of a page follow one another and which way the
/// characters of a line do. See [`Page::flow`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PageFlow {
    lines: FlowDirection,
    inline: FlowDirection,
}

impl PageFlow {
    /// Rows from top to bottom, read from left to right (`horizontal-tb`).
    pub const HORIZONTAL: Self = Self {
        lines: FlowDirection::TopToBottom,
        inline: FlowDirection::LeftToRight,
    };
    /// Columns from right to left, read downwards (`vertical-rl` and
    /// `sideways-rl`).
    pub const VERTICAL_RL: Self = Self {
        lines: FlowDirection::RightToLeft,
        inline: FlowDirection::TopToBottom,
    };
    /// Columns from left to right, read downwards (`vertical-lr`).
    pub const VERTICAL_LR: Self = Self {
        lines: FlowDirection::LeftToRight,
        inline: FlowDirection::TopToBottom,
    };
    /// Columns from left to right, read upwards (`sideways-lr`).
    pub const SIDEWAYS_LR: Self = Self {
        lines: FlowDirection::LeftToRight,
        inline: FlowDirection::BottomToTop,
    };

    /// The direction in which each line follows the one before it.
    pub fn lines(&self) -> FlowDirection {
        self.lines
    }

    /// The direction in which the characters of a line follow one another.
    pub fn inline(&self) -> FlowDirection {
        self.inline
    }
}

impl FlowDirection {
    fn is_vertical(self) -> bool {
        matches!(self, Self::TopToBottom | Self::BottomToTop)
    }

    fn is_reversed(self) -> bool {
        matches!(self, Self::RightToLeft | Self::BottomToTop)
    }
}

/// 行を読み進む向き。`reversed` は、いつもの向き（横は左から右、縦は上から下）の逆。
pub(crate) fn inline_flow(vertical: bool, reversed: bool) -> FlowDirection {
    match (vertical, reversed) {
        (false, false) => FlowDirection::LeftToRight,
        (false, true) => FlowDirection::RightToLeft,
        (true, false) => FlowDirection::TopToBottom,
        (true, true) => FlowDirection::BottomToTop,
    }
}

/// How a glyph sits in its cell.
///
/// A renderer that does not draw [`TurnedRight`](Self::TurnedRight) and
/// [`TurnedLeft`](Self::TurnedLeft) shows the characters of a turned page
/// standing upright.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GlyphOrientation {
    /// Upright: the glyph's baseline runs along the line, as in horizontal text.
    Upright,
    /// Turned 90 degrees clockwise inside its cell: sideways Latin text in
    /// vertical writing.
    Sideways,
    /// Set as in horizontal text and then turned 90 degrees clockwise with
    /// the whole page: the line runs from top to bottom. It differs from
    /// [`Sideways`](Self::Sideways) in where the baseline is; a renderer that
    /// places the glyph with [`Glyph::image_position`](crate::Glyph::image_position) or
    /// [`Glyph::outline_transform`](crate::Glyph::outline_transform) does not need to know.
    TurnedRight,
    /// Set as in horizontal text and then turned 90 degrees counterclockwise
    /// with the whole page: the line runs from bottom to top.
    TurnedLeft,
}

/// What a glyph is in the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GlyphRole {
    /// A character of the text itself.
    Base,
    /// Not base text: a ruby reading, an emphasis mark or a list marker. It is
    /// left out of selection and out of a page's char range.
    Annotation,
}

/// A single glyph placed in a cell.
///
/// Its fields are not public, so that how a glyph is kept can change without
/// changing this API (a glyph is the item of which a book has millions, and
/// this struct is 64 bytes, and the [`DisplayItem`] that holds it takes 72).
/// Read it with [`Glyph::cell`](crate::Glyph::cell), [`Glyph::font`](crate::Glyph::font) and the
/// other methods. To draw it, get its image from
/// [`crate::Fonts::glyph_image`] and put the image at
/// [`Glyph::image_position`](crate::Glyph::image_position): the baseline rule and the way a
/// sideways glyph is centred in its cell are only there, so a renderer does
/// not repeat them.
///
/// Rare decorations (shadow/transform/clip/filter/mask) live in the
/// shared [`DisplayEffects`] behind [`Glyph::effects`](crate::Glyph::effects), so the common
/// glyph stays small.
///
/// `E` is how the decorations are held: a stored item owns them, and a
/// [`Glyph`](crate::Glyph) borrows them from the page, so that it is `Copy`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct GlyphPlacement<E = Option<Arc<DisplayEffects>>> {
    /// The font of the glyph.
    pub(crate) font_id: FontId,
    /// Shared decorations; `None` for undecorated glyphs (the
    /// overwhelmingly common case). Glyphs shaped from one run
    /// share a single allocation.
    pub(crate) effects: E,
    /// Left edge of the glyph's cell.
    pub(crate) x: f32,
    /// Top edge of the glyph's cell.
    pub(crate) y: f32,
    /// Width of the cell.
    pub(crate) cell_w: f32,
    /// Height of the cell.
    pub(crate) cell_h: f32,
    /// Font size in page units.
    pub(crate) font_size: f32,
    /// Char offset in the chapter plain text (see [`Self::text_range`]).
    /// Chapters are capped far below `u32::MAX` chars.
    pub(crate) char_offset: u32,
    /// `z-index` stacking order, used only while a page is composed: the
    /// items of a finished page are already in painting order.
    pub(crate) z_index: i32,
    /// Text color, RGBA 0..=255 per channel.
    pub(crate) color: Color,
    /// Source character, kept for debugging / text extraction.
    pub(crate) ch: char,
    /// The [`GlyphFlags`] bits and, above them, the crate's own marks: a later
    /// glyph of a cluster, and a glyph mask rotated 90 degrees clockwise
    /// inside its cell.
    pub(crate) draw: u8,
    /// Where the image is drawn relative to the cell, in 1/64 of a page unit,
    /// right and down. The cell does not move: it is the box of hit-testing
    /// and selection.
    pub(crate) offset: [i16; 2],
    /// Index of the glyph in its font.
    pub(crate) glyph_id: u16,
    /// The weight to draw with.
    pub(crate) weight: FontWeight,
    /// Chars covered by this glyph (ligatures cover several),
    /// saturating at `u16::MAX`.
    pub(crate) char_len: u16,
    pub(crate) kind: GlyphKind,
}

/// 字形が本文の何か。表示項目を大きくしないよう、1 バイトに収める。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GlyphKind {
    Text,
    /// Annotation glyph (ruby reading, emphasis mark, list marker).
    Annotation,
    /// `alttext` の式の本文の字形。どれも式の全体を指す。
    Described,
}

/// Bits of [`Glyph::draw`](crate::Glyph::draw) above the [`GlyphFlags`] bits.
const SIDEWAYS: u8 = 0x80;
/// [`GlyphFlags`] の中だけの印のうち、まとまりの続きの位。
const CONTINUES_CLUSTER: u8 = 0x40;
/// [`GlyphFlags`] の中だけの印のうち、`visibility: hidden` の位。
const HIDDEN: u8 = 0x10;
/// [`GlyphFlags`] の中だけの印のうち、親文字の読みと圏点の位。
const OF_BASE: u8 = 0x20;
/// ページと一緒に回した字の位。`SIDEWAYS` も立っていれば左回り、無ければ右回り。
/// `GlyphFlags` の「分けない」の印と同じ位で、その印は組む間の字形だけが持つ。
const TURNED: u8 = 0x08;
// 組む間の字形の「分けない」の印と同じ位であること。`draw_bits` はこの位を落とす。
const _: () = assert!(GlyphFlags::HELD.bits() == TURNED as u32);
// 公開の印は、中だけの位の下に収める。
const _: () = assert!(GlyphFlags::from_bits_truncate(u32::MAX).bits() < 0x08);

/// Baseline of an upright glyph, as a fraction of the font size below the
/// top of its cell (the ascent ratio of the fonts we target).
pub(crate) const BASELINE_RATIO: f32 = 0.88;

/// 飾りの持ち方。持っている物と、借りている物。
pub(crate) trait EffectsRef {
    fn shared(&self) -> Option<&Arc<DisplayEffects>>;
}

impl EffectsRef for Option<Arc<DisplayEffects>> {
    fn shared(&self) -> Option<&Arc<DisplayEffects>> {
        self.as_ref()
    }
}

impl EffectsRef for Option<&Arc<DisplayEffects>> {
    fn shared(&self) -> Option<&Arc<DisplayEffects>> {
        *self
    }
}

impl GlyphPlacement<Option<&Arc<DisplayEffects>>> {
    /// 飾りを持つ形の写し。
    fn owned(self) -> GlyphPlacement {
        let GlyphPlacement {
            font_id,
            effects,
            x,
            y,
            cell_w,
            cell_h,
            font_size,
            char_offset,
            z_index,
            color,
            ch,
            draw,
            offset,
            glyph_id,
            weight,
            char_len,
            kind,
        } = self;
        GlyphPlacement {
            font_id,
            effects: effects.cloned(),
            x,
            y,
            cell_w,
            cell_h,
            font_size,
            char_offset,
            z_index,
            color,
            ch,
            draw,
            offset,
            glyph_id,
            weight,
            char_len,
            kind,
        }
    }
}

impl GlyphPlacement {
    /// 飾りを借りる形の写し。
    pub(crate) fn borrowed(&self) -> GlyphPlacement<Option<&Arc<DisplayEffects>>> {
        let &GlyphPlacement {
            font_id,
            ref effects,
            x,
            y,
            cell_w,
            cell_h,
            font_size,
            char_offset,
            z_index,
            color,
            ch,
            draw,
            offset,
            glyph_id,
            weight,
            char_len,
            kind,
        } = self;
        GlyphPlacement {
            font_id,
            effects: effects.as_ref(),
            x,
            y,
            cell_w,
            cell_h,
            font_size,
            char_offset,
            z_index,
            color,
            ch,
            draw,
            offset,
            glyph_id,
            weight,
            char_len,
            kind,
        }
    }

    pub(crate) fn draw_bits(flags: GlyphFlags, sideways: bool) -> u8 {
        flags.bits() as u8 & !TURNED | if sideways { SIDEWAYS } else { 0 }
    }

    /// Mutable decorations, allocating (or unsharing) on first use. The
    /// glyphs of a page are changed through [`Page::for_each_item_mut`].
    ///
    /// On a spread composed from pages of different chapters, the decorations
    /// also carry which page the glyph comes from, so change their fields
    /// rather than replace the whole value.
    pub fn effects_mut(&mut self) -> &mut DisplayEffects {
        Arc::make_mut(
            self.effects
                .get_or_insert_with(|| Arc::new(DisplayEffects::default())),
        )
    }
}

impl<E: EffectsRef> GlyphPlacement<E> {
    /// Annotation glyph (ruby reading, emphasis mark, list marker).
    pub(crate) fn annotation(&self) -> bool {
        self.kind == GlyphKind::Annotation
    }

    /// 何字もまとめた 1 つの字形（合字）でありうるか。`alttext` の式の字形は、式の本文を全部
    /// 持つだけなので、数えない。
    pub(crate) fn may_be_ligature(&self) -> bool {
        self.kind == GlyphKind::Text && self.char_len >= 2
    }

    fn described(&self) -> bool {
        self.kind == GlyphKind::Described
    }

    /// The font of the glyph. Its glyph index is [`Glyph::glyph_id`](crate::Glyph::glyph_id).
    pub fn font(&self) -> FontId {
        self.font_id
    }

    /// Index of the glyph in its font. It means something only together with
    /// [`Glyph::font`](crate::Glyph::font).
    pub fn glyph_id(&self) -> u16 {
        self.glyph_id
    }

    /// Font size in page units.
    pub fn font_size(&self) -> f32 {
        self.font_size
    }

    /// The weight to draw with (the `wght` axis of a variable font).
    pub fn weight(&self) -> FontWeight {
        self.weight
    }

    /// Flags that change how the glyph is drawn (synthetic italic, hinting
    /// off, and so on).
    pub fn flags(&self) -> GlyphFlags {
        // 中だけで使う印は渡さない（字形の画像の鍵にも入らないように）。
        GlyphFlags::from_bits_truncate(u32::from(self.draw))
    }

    fn centred_across(&self) -> bool {
        // 中だけで使う印は `flags` が落とすので、そのままのビットから読む。
        GlyphFlags::keep_all_bits(self.draw).centred_across()
    }

    #[cfg(test)]
    pub(crate) fn rotate_cw(&self) -> bool {
        self.draw & (SIDEWAYS | TURNED) == SIDEWAYS
    }

    /// ページを回した後の字の向きの印。180 度回した字は無いので、そうなる組み合わせと
    /// 縦組みの横倒しの字は `None`（向きを変えない）。
    fn turned_bits(&self, turn: PageTurn) -> Option<u8> {
        use GlyphOrientation::{TurnedLeft, TurnedRight, Upright};
        match (turn, self.orientation()) {
            (PageTurn::Mirror, _) => Some(self.draw & (SIDEWAYS | TURNED)),
            (PageTurn::Right, Upright) => Some(TURNED),
            (PageTurn::Left, Upright) => Some(TURNED | SIDEWAYS),
            (PageTurn::Left, TurnedRight) | (PageTurn::Right, TurnedLeft) => Some(0),
            _ => None,
        }
    }

    pub(crate) const fn hidden(&self) -> bool {
        self.draw & HIDDEN != 0
    }

    pub(crate) const fn continues_cluster(&self) -> bool {
        self.draw & CONTINUES_CLUSTER != 0
    }

    pub(crate) const fn of_base(&self) -> bool {
        self.draw & OF_BASE != 0
    }

    pub(crate) fn set_of_base(&mut self) {
        self.draw |= OF_BASE;
    }

    /// Text color, RGBA 0..=255 per channel.
    pub fn color(&self) -> Color {
        self.color
    }

    /// The glyph's cell: the box that selection, hit-testing and underlines
    /// use. For a glyph taller or wider than its cell, the cell is still the
    /// box the layout gave it.
    pub fn cell(&self) -> Rect {
        Rect {
            x: self.x,
            y: self.y,
            width: self.cell_w,
            height: self.cell_h,
        }
    }

    /// How the glyph sits in its cell.
    pub fn orientation(&self) -> GlyphOrientation {
        match (self.draw & TURNED != 0, self.draw & SIDEWAYS != 0) {
            (false, false) => GlyphOrientation::Upright,
            (false, true) => GlyphOrientation::Sideways,
            (true, false) => GlyphOrientation::TurnedRight,
            (true, true) => GlyphOrientation::TurnedLeft,
        }
    }

    /// What the glyph is in the text: base text or an annotation.
    pub fn role(&self) -> GlyphRole {
        if self.annotation() {
            GlyphRole::Annotation
        } else {
            GlyphRole::Base
        }
    }

    /// The chars of the chapter's plain text the glyph covers (a ligature
    /// covers several). A glyph that stands for no char of the text (a space
    /// widened from a tab, generated content) has an empty range where it sits.
    /// Where a cluster is drawn with more than one glyph (`ｶﾞ`), the first
    /// covers it and the others have an empty range at its end.
    ///
    /// The glyphs of a formula set from its `alttext` each carry the range of
    /// the whole text, so several glyphs can share one range; glyphs that only
    /// draw a part of the formula, such as a stretched bracket, have an empty
    /// range.
    ///
    /// Annotations lie in the text too: a ruby reading carries the range of its
    /// base, an emphasis mark that of its character, a list marker and `::before`
    /// content an empty range at the first char of the block, `::after` content
    /// one at its end, and the text of a page margin box one at the start of
    /// the page.
    pub fn text_range(&self) -> crate::TextRange {
        let start = self.char_offset as usize;
        crate::TextRange::new(
            CharOffset::new(start),
            CharOffset::new(start + self.char_len as usize),
        )
    }

    /// The source character, kept for debugging and text extraction.
    pub fn source_char(&self) -> char {
        self.ch
    }

    // 公開の口は `Glyph` にある。ここの 3 つは、クレートの中のテストが使う。
    #[cfg(test)]
    pub(crate) fn image_position(&self, image: &crate::GlyphImage) -> Point {
        self.image_position_at(self.x, self.y, image)
    }

    #[cfg(test)]
    pub(crate) fn outline_transform(&self, outline: &crate::GlyphOutline) -> Transform {
        self.em_transform_at(self.x, self.y, outline.bounds())
    }

    #[cfg(test)]
    pub(crate) fn paint_transform(&self, paint: &crate::GlyphPaint) -> Transform {
        self.em_transform_at(self.x, self.y, paint.bounds())
    }

    /// [`crate::Glyph::offset`]。
    fn offset(&self) -> Point {
        let [right, down] = self.offset.map(|units| f32::from(units) / 64.0);
        Point { x: right, y: down }
    }

    /// [`crate::Glyph::image_position`] を、字形の場所を (`x`, `y`) にして数える。
    fn image_position_at(&self, x: f32, y: f32, image: &crate::GlyphImage) -> Point {
        let scale = image.scale();
        let (x, y) = (x * scale, y * scale);
        let (cell_w, cell_h) = (self.cell_w * scale, self.cell_h * scale);
        let font_size = self.font_size * scale;
        let [right, down] = self.offset.map(|units| f32::from(units) / 64.0 * scale);
        // まっすぐに置いたときの、マスの左上からの画像の位置。回した字はこれをマスごと回す。
        let along_line = image.left as f32 + right;
        let below_top = font_size * BASELINE_RATIO - image.top as f32 + down;
        let orientation = self.orientation();
        if orientation == GlyphOrientation::TurnedRight {
            Point {
                x: x + cell_w - below_top - image.height as f32,
                y: y + along_line,
            }
        } else if orientation == GlyphOrientation::TurnedLeft {
            Point {
                x: x + below_top,
                y: y + cell_h - along_line - image.width as f32,
            }
        } else if orientation == GlyphOrientation::Sideways {
            let baseline_x = x + (cell_w + font_size) / 2.0 - font_size * BASELINE_RATIO;
            // A glyph without an advance (a mark) keeps its own side bearing:
            // there is no cell height to centre it in.
            // A turned bracket keeps its side bearing too: centring would move
            // its ink away from the text it encloses.
            let along = if self.cell_h == 0.0 || is_fullwidth_bracket(self.ch) {
                image.left as f32
            } else {
                (cell_h - image.width as f32) / 2.0
            };
            // 回したダッシュ・リーダー・罫線は、墨を列の中央に置く。欧文の字のように低い位置に
            // 線や点を持つ字体でも、列の中央から外れない。欧文の中のものは基線でそろえる。
            let left = if self.centred_across() {
                x + (cell_w - image.height as f32) / 2.0
            } else {
                baseline_x + image.top as f32 - image.height as f32
            };
            // The offset turns with the glyph.
            Point {
                x: left - down,
                y: y + along + right,
            }
        } else {
            let baseline = y + font_size * BASELINE_RATIO;
            Point {
                x: x + image.left as f32 + right,
                y: baseline - image.top as f32 + down,
            }
        }
    }

    /// 墨の範囲が `ink`（em 単位）の字形を、ページに置く変換。
    fn em_transform_at(&self, at_x: f32, at_y: f32, ink: Rect) -> Transform {
        let [right, down] = self.offset.map(|units| f32::from(units) / 64.0);
        let size = self.font_size;
        let below_top = size * BASELINE_RATIO + down;
        match self.orientation() {
            GlyphOrientation::Upright => {
                let baseline = at_y + size * BASELINE_RATIO;
                return Transform([size, 0.0, 0.0, size, at_x + right, baseline + down]);
            }
            GlyphOrientation::TurnedRight => {
                let x = at_x + self.cell_w - below_top;
                return Transform([0.0, size, -size, 0.0, x, at_y + right]);
            }
            GlyphOrientation::TurnedLeft => {
                let y = at_y + self.cell_h - right;
                return Transform([0.0, -size, size, 0.0, at_x + below_top, y]);
            }
            GlyphOrientation::Sideways => {}
        }
        let (left, top) = (ink.x * size, ink.y * size);
        let (end, bottom) = (left + ink.width * size, top + ink.height * size);
        // `image_position` の横倒しと同じ置き方を、画像の代わりに輪郭の範囲で求める。
        let y = if self.cell_h == 0.0 || is_fullwidth_bracket(self.ch) {
            at_y
        } else {
            at_y + (self.cell_h - left - end) / 2.0
        };
        let x = if self.centred_across() {
            at_x + (self.cell_w + top + bottom) / 2.0
        } else {
            at_x + (self.cell_w + self.font_size) / 2.0 - self.font_size * BASELINE_RATIO
        };
        // 右回りの 90 度: (x, y) → (-y, x)。ずれも字と一緒に回る。
        Transform([0.0, size, -size, 0.0, x - down, y + right])
    }

    /// The decorations of the glyph (an empty set when it has none).
    pub fn effects(&self) -> &DisplayEffects {
        self.effects.shared().map_or(&NO_EFFECTS, |e| e)
    }
}

impl<'a> GlyphPlacement<Option<&'a Arc<DisplayEffects>>> {
    /// [`GlyphPlacement::effects`], borrowed for as long as the page.
    pub(crate) fn page_effects(&self) -> &'a DisplayEffects {
        self.effects.map_or(&NO_EFFECTS, |e| e)
    }
}

/// 全角の括弧（UAX #50 の `Tr` のうち、開きと閉じ）。
fn is_fullwidth_bracket(c: char) -> bool {
    matches!(
        c,
        '\u{2329}'..='\u{232a}'
            | '\u{3008}'..='\u{3011}'
            | '\u{3014}'..='\u{301b}'
            | '\u{301d}'..='\u{301f}'
            | '\u{fe59}'..='\u{fe5e}'
            | '\u{ff08}'..='\u{ff09}'
            | '\u{ff3b}'
            | '\u{ff3d}'
            | '\u{ff5b}'
            | '\u{ff5d}'
            | '\u{ff5f}'..='\u{ff60}'
    )
}

/// What [`Glyph::effects`](crate::Glyph::effects) and its siblings return for an item that
/// has no decorations.
static NO_EFFECTS: DisplayEffects = DisplayEffects {
    shadow: Vec::new(),
    transform: None,
    clip: None,
    filter: Vec::new(),
    mask: None,
    mask_image: None,
    mask_luminance: false,
    gradient: None,
    tile: None,
    reference_box: None,
    blend_mode: None,
    backdrop_filter: Vec::new(),
    stroke: None,
    paint_marks: 0,
    paint_faded: 0,
    spread_page: 0,
    clip_center_px: (0.0, 0.0),
};

/// How a decorated item is blended with what is behind it: the values of the
/// CSS `mix-blend-mode` (and `background-blend-mode`) other than `normal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum BlendMode {
    /// `multiply`
    Multiply,
    /// `screen`
    Screen,
    /// `overlay`
    Overlay,
    /// `darken`
    Darken,
    /// `lighten`
    Lighten,
    /// `color-dodge`
    ColorDodge,
    /// `color-burn`
    ColorBurn,
    /// `hard-light`
    HardLight,
    /// `soft-light`
    SoftLight,
    /// `difference`
    Difference,
    /// `exclusion`
    Exclusion,
    /// `hue`
    Hue,
    /// `saturation`
    Saturation,
    /// `color`
    Color,
    /// `luminosity`
    Luminosity,
}

impl BlendMode {
    /// The mode a CSS keyword names, or `None` for `normal` and for anything
    /// that is not a blend mode. The keyword is matched ignoring case.
    pub fn from_css(keyword: &str) -> Option<Self> {
        const ALL: [BlendMode; 15] = [
            BlendMode::Multiply,
            BlendMode::Screen,
            BlendMode::Overlay,
            BlendMode::Darken,
            BlendMode::Lighten,
            BlendMode::ColorDodge,
            BlendMode::ColorBurn,
            BlendMode::HardLight,
            BlendMode::SoftLight,
            BlendMode::Difference,
            BlendMode::Exclusion,
            BlendMode::Hue,
            BlendMode::Saturation,
            BlendMode::Color,
            BlendMode::Luminosity,
        ];
        ALL.into_iter()
            .find(|mode| mode.css_keyword().eq_ignore_ascii_case(keyword.trim()))
    }

    /// The CSS keyword of the mode.
    pub fn css_keyword(self) -> &'static str {
        match self {
            BlendMode::Multiply => "multiply",
            BlendMode::Screen => "screen",
            BlendMode::Overlay => "overlay",
            BlendMode::Darken => "darken",
            BlendMode::Lighten => "lighten",
            BlendMode::ColorDodge => "color-dodge",
            BlendMode::ColorBurn => "color-burn",
            BlendMode::HardLight => "hard-light",
            BlendMode::SoftLight => "soft-light",
            BlendMode::Difference => "difference",
            BlendMode::Exclusion => "exclusion",
            BlendMode::Hue => "hue",
            BlendMode::Saturation => "saturation",
            BlendMode::Color => "color",
            BlendMode::Luminosity => "luminosity",
        }
    }
}

/// One tile of a fill that repeats, or that does not cover its item.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct PaintTile {
    /// One copy of the tile, from the top-left corner of the item. It may
    /// start left of or above the item, or lie outside it. A width or height
    /// that is not above zero paints nothing.
    pub rect: Rect,
    /// The distance from the start of a copy to the start of the next one
    /// across; the copies then go on in both directions from
    /// [`rect`](Self::rect). `None`, or a distance that is not above zero:
    /// one copy across. A distance larger than the tile leaves a gap. Copies
    /// that overlap (a distance smaller than the tile) are painted once: a
    /// point takes its colour from the last copy that starts at or before it.
    pub step_x: Option<f32>,
    /// The same, downwards.
    pub step_y: Option<f32>,
}

impl PaintTile {
    /// One copy at `rect`, from the top-left corner of the item.
    #[must_use]
    pub fn new(rect: Rect) -> Self {
        Self {
            rect,
            step_x: None,
            step_y: None,
        }
    }

    /// The same tile repeated every `step_x` across and `step_y` downwards
    /// (see [`step_x`](Self::step_x)).
    #[must_use]
    pub fn with_steps(mut self, step_x: Option<f32>, step_y: Option<f32>) -> Self {
        self.step_x = step_x;
        self.step_y = step_y;
        self
    }

    pub(crate) fn scale(&mut self, scale: f32) {
        let r = &mut self.rect;
        *r = Rect::new(r.x * scale, r.y * scale, r.width * scale, r.height * scale);
        self.step_x = self.step_x.map(|step| step * scale);
        self.step_y = self.step_y.map(|step| step * scale);
    }
}

/// Decorations that only a minority of display items carry:
/// shadows, transforms, clipping, filters, masks, gradient fills
/// and blending. Keeping them behind one shared allocation keeps
/// glyphs, [`RectPlacement`] / [`ImagePlacement`]
/// (and therefore every page's item vector) small, while items
/// from one styled run share a single `Arc`.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct DisplayEffects {
    /// `box-shadow` / `text-shadow` layers (first painted on top).
    pub shadow: Vec<Shadow>,
    /// Affine `transform` about the element's `transform-origin` (its centre by
    /// default), when set. The matrix takes coordinates from the item's
    /// top-left corner (a glyph's cell), so it holds the move to that origin and
    /// back.
    pub transform: Option<Transform>,
    /// `clip-path`, resolved against the item box, or against
    /// [`reference_box`](Self::reference_box) when that is set.
    pub clip: Option<ClipPath>,
    /// `filter` functions, applied in order.
    pub filter: Vec<FilterFn>,
    /// `mask` gradient, when set.
    pub mask: Option<Gradient>,
    /// `mask-image: url(...)` decoded image, stretched over
    /// the item box.
    pub mask_image: Option<ImageHandle>,
    /// Which part of [`mask`](Self::mask) and [`mask_image`](Self::mask_image)
    /// hides the item. `false` (`mask-mode: match-source` or `alpha`, the CSS
    /// default for images and gradients): their opacity alone. `true`
    /// (`mask-mode: luminance`): brightness times opacity, so black hides.
    pub mask_luminance: bool,
    /// Gradient fill (rectangles); replaces the flat colour.
    pub gradient: Option<Gradient>,
    /// The rectangle is filled with copies of one tile: the gradient or the
    /// picture is laid over [`PaintTile::rect`] instead of over the whole
    /// item, and only what lies in the item is painted. For a picture the
    /// item's rectangle is then the area that is painted, not the place of the
    /// picture; [`ImagePlacement::crop`] cuts the picture before it is laid
    /// in the tile. A renderer that does not read this would draw one copy
    /// stretched over the whole rectangle, which is usually worse than leaving
    /// the item out.
    pub tile: Option<PaintTile>,
    /// The box that [`clip`](Self::clip), [`mask`](Self::mask) and
    /// [`mask_image`](Self::mask_image) are resolved against, from the
    /// top-left corner of the item, when it is not the item's own rectangle:
    /// a background painted inside the padding of a box that has a
    /// `clip-path` or a mask. Only the item's rectangle is painted.
    /// `transform` and `shadow` keep to the item's own rectangle.
    pub reference_box: Option<Rect>,
    /// `mix-blend-mode`, when not `normal`.
    pub blend_mode: Option<BlendMode>,
    /// `backdrop-filter` functions (rectangles/images).
    pub backdrop_filter: Vec<FilterFn>,
    /// `-webkit-text-stroke` (glyphs). A renderer draws it: text whose fill is
    /// transparent is only seen through its stroke.
    pub stroke: Option<TextStroke>,
    /// [`PaintMarks`]。`::first-line` を当てるための控えで、ページを組み終えたら消す。
    pub(crate) paint_marks: u8,
    /// 字の塗りと線の色の濃さを `opacity` と `visibility` がどれだけ下げたか（0 は下げない）。
    /// [`Self::paint_marks`] と同じく、ページを組む間だけ持つ。
    pub(crate) paint_faded: u8,
    // 章の違うページを合わせた見開きで、字がどのページのものか（1 から。0 は印なし）。
    // 装飾ではないが、字の大きさを増やさずに持てる所がここしかない。
    pub(crate) spread_page: u16,
    /// `clip-path` の中心の位置の長さの分（px）。組版が箱の大きさで割って割合に足し、出来上がりの
    /// ページでは 0 になる。
    pub(crate) clip_center_px: (f32, f32),
}

/// [`DisplayEffects::paint_marks`] の位。`::first-line` の色の当て方を決める。
pub(crate) struct PaintMarks;

impl PaintMarks {
    /// 塗りの色が `-webkit-text-fill-color` から来た。
    pub(crate) const OWN_FILL: u8 = 1;
    /// 線の色が `currentColor`。
    pub(crate) const CURRENT_STROKE: u8 = 2;
}

/// The line drawn along the outline of a glyph (`-webkit-text-stroke`). Half
/// of the width lies outside the outline; the joins are round.
/// [`Fonts::glyph_stroke_image`](crate::Fonts::glyph_stroke_image) draws it.
/// A renderer that strokes the outline itself puts the outline on the page
/// first and strokes it there: the width is not in the outline's ems.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct TextStroke {
    /// Width of the line in page units, at most the font size of the glyph.
    pub width: f32,
    /// Colour of the line.
    pub color: Color,
    /// Whether the line is drawn over the fill of the glyph or under it
    /// (`paint-order`).
    pub order: StrokeOrder,
}

impl TextStroke {
    /// A line of `width` page units in `color`, over the fill.
    #[must_use]
    pub fn new(width: f32, color: Color) -> Self {
        Self {
            width,
            color,
            order: StrokeOrder::AboveFill,
        }
    }

    /// The same line drawn in `order`.
    #[must_use]
    pub fn with_order(mut self, order: StrokeOrder) -> Self {
        self.order = order;
        self
    }
}

/// Which of the fill and the line of a glyph is drawn first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum StrokeOrder {
    /// The fill, then the line over it (the default).
    #[default]
    AboveFill,
    /// The line, then the fill over it (`paint-order: stroke`).
    BelowFill,
}

impl DisplayEffects {
    /// Whether no decoration is set.
    pub fn is_empty(&self) -> bool {
        self.shadow.is_empty()
            && self.transform.is_none()
            && self.clip.is_none()
            && self.filter.is_empty()
            && self.mask.is_none()
            && self.mask_image.is_none()
            && self.gradient.is_none()
            && self.tile.is_none()
            && self.reference_box.is_none()
            && self.blend_mode.is_none()
            && self.backdrop_filter.is_empty()
            && self.stroke.is_none()
    }

    /// 飾りも見開きの印も持たないか。
    fn is_unset(&self) -> bool {
        self.is_empty() && self.spread_page == 0
    }

    /// Wrap in the shared allocation, or `None` when empty so
    /// undecorated items pay nothing.
    pub fn into_arc(self) -> Option<Arc<Self>> {
        if self.is_unset() {
            None
        } else {
            Some(Arc::new(self))
        }
    }
}

/// 四角の出どころ。2 つの印は使う時が重ならないので、1 つの欄に持つ（表示項目の大きさを増やさないため）。
#[derive(Debug, Clone, Copy)]
pub(crate) enum RectMark {
    Plain,
    /// 字と一緒に描く四角（下線・傍線・背景）の、字の枠の四角からの位置と字の大きさ。
    /// ページを組む間だけ使い、ブロックの `transform` を字と同じように掛ける。
    Glyph([f32; 3]),
    /// [`Page::insert_behind_text`]・[`Page::apply_highlights`] で後から足した四角。
    Added,
}

/// A filled rectangle: a background, a border, a rule or a table cell.
///
/// ```
/// use hayate_kumihan::{Color, Rect, RectPlacement};
///
/// let area = Rect::new(10.0, 20.0, 100.0, 24.0);
/// let marker = RectPlacement::new(area, Color::rgb(255, 230, 0)).rounded(4.0);
/// assert_eq!(marker.rect().width, 100.0);
/// assert_eq!(marker.corner_radii(), [4.0; 4]);
/// ```
#[derive(Debug, Clone)]
pub struct RectPlacement {
    pub(crate) rect: Rect,
    pub(crate) color: Color,
    // 左上・右上・右下・左下の順。
    pub(crate) corner_radii: [f32; 4],
    // 飾りの無い四角は `None`。
    pub(crate) effects: Option<Arc<DisplayEffects>>,
    /// `z-index` stacking order, used only while a page is composed: the
    /// items of a finished page are already in painting order.
    pub(crate) z_index: i32,
    /// 組版の途中と、組み上がったページとで使う印。
    pub(crate) mark: RectMark,
}

impl RectPlacement {
    /// What drawing the rectangle can change, as [`Item::paint_bounds`].
    pub fn paint_bounds(&self) -> Rect {
        paint_bounds_of(self.rect, None, self.effects())
    }

    /// The rectangle on the page.
    pub fn rect(&self) -> Rect {
        self.rect
    }

    /// The fill color, RGBA 0..=255 per channel.
    pub fn color(&self) -> Color {
        self.color
    }

    /// Radius of each corner in page units (`border-radius`), in the order
    /// top-left, top-right, bottom-right, bottom-left; all 0 for a square
    /// rectangle. Renderers that ignore it still draw a correct box.
    pub fn corner_radii(&self) -> [f32; 4] {
        self.corner_radii
    }

    /// This rectangle at another place or size on the page.
    pub fn with_rect(mut self, rect: Rect) -> Self {
        self.rect = rect;
        self
    }

    /// This rectangle filled with another color.
    pub fn with_color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }

    /// This rectangle with each corner rounded by its own radius, in the order
    /// of [`RectPlacement::corner_radii`] (negative values count as 0).
    pub fn with_corner_radii(mut self, radii: [f32; 4]) -> Self {
        self.corner_radii = radii.map(|radius| radius.max(0.0));
        self
    }

    /// The decorations of the rectangle (an empty set when it has none).
    pub fn effects(&self) -> &DisplayEffects {
        self.effects.as_deref().unwrap_or(&NO_EFFECTS)
    }

    /// Mutable decorations, allocating (or unsharing) on first use: for
    /// adding e.g. a transform, to a placement of your own or to one on a page
    /// (through [`Page::for_each_item_mut`]).
    pub fn effects_mut(&mut self) -> &mut DisplayEffects {
        Arc::make_mut(
            self.effects
                .get_or_insert_with(|| Arc::new(DisplayEffects::default())),
        )
    }

    /// A square, flat-coloured rectangle with no decorations.
    pub fn new(rect: Rect, color: Color) -> Self {
        Self {
            rect,
            color,
            corner_radii: [0.0; 4],
            effects: None,
            z_index: 0,
            mark: RectMark::Plain,
        }
    }

    /// This rectangle with rounded corners of `radius` page units (negative values count as 0).
    pub fn rounded(mut self, radius: f32) -> Self {
        self.corner_radii = [radius.max(0.0); 4];
        self
    }
}

/// A decoded raster image placed on the page, scaled to the size of its
/// [rectangle](ImagePlacement::rect).
///
/// ```
/// use hayate_kumihan::{ImagePlacement, Page, Rect};
///
/// // Show the first image of `from` again, half as large, at the top left of `to`.
/// fn thumbnail(from: &Page, to: &mut Page) {
///     if let Some(image) = from.images().next() {
///         let rect = image.rect();
///         let half = Rect {
///             x: 0.0,
///             y: 0.0,
///             width: rect.width / 2.0,
///             height: rect.height / 2.0,
///         };
///         to.push_image(image.clone().with_rect(half));
///     }
/// }
/// ```
#[derive(Debug, Clone)]
pub struct ImagePlacement {
    pub(crate) rect: Rect,
    pub(crate) image: ImageHandle,
    // 表示項目の列を小さく保つために、参照先・代替の文・切り抜きは箱に入れる。
    pub(crate) meta: Option<Box<ImageMeta>>,
    // `image` の画素の大きさと同じ値。
    pub(crate) intrinsic_width: u32,
    pub(crate) intrinsic_height: u32,
    pub(crate) corner_radius: f32,
    // 飾りの無い画像は `None`。
    pub(crate) effects: Option<Arc<DisplayEffects>>,
    /// `z-index` stacking order, used only while a page is composed: the
    /// items of a finished page are already in painting order.
    pub(crate) z_index: i32,
}

/// 画像 1 枚ごとの、描く位置の外の情報。
#[derive(Debug, Clone, Default)]
pub(crate) struct ImageMeta {
    // 本の中の画像の場所（`Book::images` の鍵）。行内の SVG は持たない。
    pub(crate) href: Option<String>,
    // `alt` の文。無ければ空。
    pub(crate) alt: String,
    // 切り抜く範囲（元の画素）。`None` は全体。
    pub(crate) crop: Option<Rect>,
    // 画像を囲むリンクの行き先。組版の最後に、この画像の `LinkArea` を作る。
    pub(crate) link: Option<Arc<str>>,
    // `image-rendering`。
    pub(crate) rendering: ImageRendering,
    // 章の違うページを合わせた見開きに置いた、画像だけのページの章。ほかは `None`。
    pub(crate) chapter: Option<usize>,
    /// 角ごとに違う半径。4 つが同じなら持たない。
    pub(crate) corners: Option<[f32; 4]>,
}

/// How the pixels of an image are meant to be shown when it is drawn larger
/// than it is: the value of the CSS `image-rendering` of the element it comes
/// from. It says nothing about an image drawn smaller than it is, which is to
/// be drawn smoothly either way; an image enlarged along one axis and shrunk
/// along the other follows this along the enlarged axis only. Read it with
/// [`ImagePlacement::image_rendering`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ImageRendering {
    /// `auto`, `smooth`, `high-quality` and `-webkit-optimize-contrast`:
    /// enlarge smoothly.
    #[default]
    Auto,
    /// `pixelated`, `crisp-edges` and `-moz-crisp-edges`: keep the shape of
    /// the pixels when enlarging (nearest neighbour), for pixel art.
    Pixelated,
}

impl ImagePlacement {
    /// What drawing the image can change, as [`Item::paint_bounds`].
    pub fn paint_bounds(&self) -> Rect {
        paint_bounds_of(self.rect, None, self.effects())
    }

    /// The whole of `image`, scaled to `rect`, with square corners and no
    /// decorations, `href` or `alt` text.
    pub fn new(rect: Rect, image: ImageHandle) -> Self {
        Self {
            rect,
            intrinsic_width: image.width(),
            intrinsic_height: image.height(),
            image,
            meta: None,
            corner_radius: 0.0,
            effects: None,
            z_index: 0,
        }
    }

    /// The rectangle on the page the image is scaled to.
    pub fn rect(&self) -> Rect {
        self.rect
    }

    /// The image, shared with every other placement of it. Its
    /// [`width`](ImageHandle::width) and [`height`](ImageHandle::height) are
    /// the intrinsic size of the image in pixels.
    pub fn image(&self) -> &ImageHandle {
        &self.image
    }

    /// How the image is meant to be enlarged (the CSS `image-rendering`).
    pub fn image_rendering(&self) -> ImageRendering {
        self.meta
            .as_deref()
            .map_or_else(Default::default, |m| m.rendering)
    }

    /// This image with another [`ImageRendering`].
    pub fn with_image_rendering(mut self, rendering: ImageRendering) -> Self {
        if rendering != self.image_rendering() {
            self.meta.get_or_insert_default().rendering = rendering;
        }
        self
    }

    /// `border-radius` of the placed image in page units; 0 for square corners.
    /// When the corners differ, the smallest of
    /// [`corner_radii`](Self::corner_radii).
    pub fn corner_radius(&self) -> f32 {
        self.corner_radius
    }

    /// The radius of each corner of the placed image in page units, in the
    /// order of [`RectPlacement::corner_radii`]. A renderer that rounds the
    /// picture uses these.
    pub fn corner_radii(&self) -> [f32; 4] {
        self.meta
            .as_ref()
            .and_then(|meta| meta.corners)
            .unwrap_or([self.corner_radius; 4])
    }

    /// This image at another place or size on the page.
    pub fn with_rect(mut self, rect: Rect) -> Self {
        self.rect = rect;
        self
    }

    /// This image with corners rounded by `radius` page units (negative values count as 0).
    pub fn with_corner_radius(mut self, radius: f32) -> Self {
        self.corner_radius = radius.max(0.0);
        if self
            .meta
            .as_ref()
            .is_some_and(|meta| meta.corners.is_some())
        {
            self.meta.get_or_insert_default().corners = None;
        }
        self
    }

    /// This image with a radius for each corner, as
    /// [`corner_radii`](Self::corner_radii) gives them (negative values count
    /// as 0).
    #[must_use]
    pub fn with_corner_radii(self, radii: [f32; 4]) -> Self {
        let radii = radii.map(|radius| radius.max(0.0));
        let smallest = radii.into_iter().fold(f32::INFINITY, f32::min);
        let mut image = self.with_corner_radius(smallest);
        // 4 つが同じ形は、足しの欄を持たない。
        if radii.iter().any(|radius| *radius != smallest) {
            image.meta.get_or_insert_default().corners = Some(radii);
        }
        image
    }

    /// Whether the placement has a source reference, `alt` text or a crop
    /// recorded, even an empty one. For this repository's layout checks.
    #[doc(hidden)]
    pub fn has_meta(&self) -> bool {
        self.meta.is_some()
    }

    /// Archive path of the source image (`Book::images` key), for showing the
    /// original bytes when zooming. `None` for inline SVG markup, which has no
    /// archive entry.
    pub fn href(&self) -> Option<&str> {
        self.meta.as_deref().and_then(|m| m.href.as_deref())
    }
    /// The text that stands for the image: the `alt` of an `img` as written, or,
    /// for SVG written in the chapter, the name it has in the accessibility tree
    /// (`aria-label`, else its `title`, else its text). Empty when absent.
    pub fn alt(&self) -> &str {
        self.meta.as_deref().map_or("", |m| &m.alt)
    }
    /// Source crop rectangle in intrinsic pixels (`object-fit: cover` / `none`
    /// with `object-position`); `None` draws the whole image into
    /// [`ImagePlacement::rect`]. When the pixels you decoded have another size
    /// than the image (an SVG can come back smaller), scale the rectangle by
    /// their width and height over the image's.
    pub fn crop(&self) -> Option<Rect> {
        self.meta.as_deref().and_then(|m| m.crop)
    }
    /// The decorations of the image (an empty set when it has none).
    pub fn effects(&self) -> &DisplayEffects {
        self.effects.as_deref().unwrap_or(&NO_EFFECTS)
    }
    /// Mutable decorations, allocating (or unsharing) on first use: for
    /// adding e.g. a transform, to a placement of your own or to one on a page
    /// (through [`Page::for_each_item_mut`]).
    pub fn effects_mut(&mut self) -> &mut DisplayEffects {
        Arc::make_mut(
            self.effects
                .get_or_insert_with(|| Arc::new(DisplayEffects::default())),
        )
    }

    /// True when the point is inside the placed rectangle, or, for an image
    /// drawn with a `transform`, inside the rectangle around its transformed
    /// corners, as for a [`LinkArea`].
    pub fn contains(&self, point: impl Into<Point>) -> bool {
        let point = point.into();
        transformed_bounds(self.rect, self.effects().transform).contains((point.x, point.y))
    }

    /// Width / height of the intrinsic image.
    pub fn aspect_ratio(&self) -> f32 {
        if self.intrinsic_height == 0 {
            1.0
        } else {
            self.intrinsic_width as f32 / self.intrinsic_height as f32
        }
    }

    /// True when the page shows the image larger than its
    /// intrinsic size (zooming further only softens it).
    pub fn is_upscaled(&self) -> bool {
        self.rect.width > self.intrinsic_width as f32
            || self.rect.height > self.intrinsic_height as f32
    }

    /// Scale factor that fits the intrinsic image inside a
    /// `max_w` x `max_h` viewport (zoom-to-fit). Above 1.0 the
    /// image would be upscaled; hosts that avoid that clamp to
    /// 1.0 themselves.
    pub fn fit_scale(&self, max: impl Into<Size>) -> f32 {
        let Size {
            width: max_w,
            height: max_h,
        } = max.into();
        if self.intrinsic_width == 0 || self.intrinsic_height == 0 {
            return 1.0;
        }
        (max_w / self.intrinsic_width as f32).min(max_h / self.intrinsic_height as f32)
    }

    /// Display size when zoomed to fit a viewport, keeping the
    /// aspect ratio.
    pub fn fit_size(&self, max: impl Into<Size>) -> Size {
        let max = max.into();
        let scale = self.fit_scale(max);
        Size::new(
            self.intrinsic_width as f32 * scale,
            self.intrinsic_height as f32 * scale,
        )
    }
}

/// How the pixels of a [`DecodedImage`] are laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PixelFormat {
    /// Four bytes a pixel: red, green, blue and alpha, with each colour
    /// channel already multiplied by alpha.
    Rgba8Premultiplied,
    /// One byte a pixel: an opaque gray level.
    Gray8,
}

impl PixelFormat {
    /// The bytes one pixel takes.
    pub fn bytes_per_pixel(self) -> usize {
        match self {
            PixelFormat::Rgba8Premultiplied => 4,
            PixelFormat::Gray8 => 1,
        }
    }
}

/// Decoded image pixels, row-major without padding, in the layout
/// [`format`](DecodedImage::format) names: `width * height *`
/// [`bytes_per_pixel`](PixelFormat::bytes_per_pixel) bytes. RGBA has
/// **premultiplied** alpha, the form tiny-skia and most GPU pipelines blend
/// with.
#[derive(Debug)]
pub struct DecodedImage {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) format: PixelFormat,
    pub(crate) data: Vec<u8>,
    pub(crate) left_out: Vec<LeftOutImage>,
}

/// An image inside an SVG that could not be decoded, so the pixels of the SVG
/// lack it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LeftOutImage {
    /// The [`ImageId`] of the bytes of the image.
    pub id: ImageId,
    /// The name of the image in the book; `None` for a `data:` image.
    pub href: Option<String>,
}

impl DecodedImage {
    /// Pixels from a premultiplied RGBA8 buffer. The buffer is kept as it is,
    /// without a copy.
    ///
    /// Fails with [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput)
    /// when the buffer is not `width * height * 4` bytes long, which includes a
    /// size too large to count.
    ///
    /// ```
    /// use hayate_kumihan::display::DecodedImage;
    /// use hayate_kumihan::ErrorKind;
    ///
    /// let image = DecodedImage::new(2, 1, vec![0; 8])?;
    /// assert_eq!((image.width(), image.height(), image.pixels().len()), (2, 1, 8));
    /// let short = DecodedImage::new(2, 1, vec![0; 4]).unwrap_err();
    /// assert_eq!(short.kind(), ErrorKind::InvalidInput);
    /// # Ok::<(), hayate_kumihan::Error>(())
    /// ```
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> crate::Result<Self> {
        let len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4));
        if len != Some(rgba.len()) {
            return Err(crate::Error::new(
                crate::ErrorKind::InvalidInput,
                format!(
                    "{width}x{height} pixels of RGBA do not fit {} bytes",
                    rgba.len()
                ),
            ));
        }
        Ok(Self {
            width,
            height,
            format: PixelFormat::Rgba8Premultiplied,
            data: rgba,
            left_out: Vec::new(),
        })
    }

    /// Opaque gray pixels, one byte each, from 0 (black) to 255 (white). The
    /// buffer is kept as it is, without a copy. As a mask, the value is taken
    /// as the luminance.
    ///
    /// Fails with [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput)
    /// when the buffer is not `width * height` bytes long, which includes a
    /// size too large to count.
    ///
    /// ```
    /// use hayate_kumihan::display::{DecodedImage, PixelFormat};
    ///
    /// let image = DecodedImage::new_gray(2, 1, vec![0, 255])?;
    /// assert_eq!(image.format(), PixelFormat::Gray8);
    /// assert_eq!(*image.to_rgba(), [0, 0, 0, 255, 255, 255, 255, 255]);
    /// # Ok::<(), hayate_kumihan::Error>(())
    /// ```
    pub fn new_gray(width: u32, height: u32, gray: Vec<u8>) -> crate::Result<Self> {
        if (width as usize).checked_mul(height as usize) != Some(gray.len()) {
            return Err(crate::Error::new(
                crate::ErrorKind::InvalidInput,
                format!(
                    "{width}x{height} pixels of gray do not fit {} bytes",
                    gray.len()
                ),
            ));
        }
        Ok(Self {
            width,
            height,
            format: PixelFormat::Gray8,
            data: gray,
            left_out: Vec::new(),
        })
    }

    /// Half the width and half the height, an odd side rounded up: each pixel
    /// is the average of two by two pixels, the last row or column counted
    /// twice on an odd side. An image of 1 × 1 keeps its size. The images left
    /// out of an SVG ([`images_left_out`](DecodedImage::images_left_out)) are
    /// carried over.
    ///
    /// # Errors
    ///
    /// None for pixels made by [`new`](DecodedImage::new) or
    /// [`new_gray`](DecodedImage::new_gray), which fill their size. The result
    /// has the layout of the original.
    pub fn halved(&self) -> crate::Result<Self> {
        let (width, height) = (self.width as usize, self.height as usize);
        let (half_width, half_height) = (width.div_ceil(2) as u32, height.div_ceil(2) as u32);
        let mut half = match self.format {
            PixelFormat::Rgba8Premultiplied => {
                let rgba = crate::layout::halve(&self.data, width, height, |pixel: [u8; 4]| pixel);
                Self::new(half_width, half_height, rgba)?
            }
            PixelFormat::Gray8 => {
                let gray = crate::layout::halve(&self.data, width, height, |pixel: [u8; 1]| pixel);
                Self::new_gray(half_width, half_height, gray)?
            }
        };
        half.left_out = self.left_out.clone();
        Ok(half)
    }

    /// The images inside an SVG that could not be decoded, so these pixels
    /// lack them, each once. Empty for every other image.
    pub fn images_left_out(&self) -> &[LeftOutImage] {
        &self.left_out
    }

    /// Width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// How [`pixels`](DecodedImage::pixels) are laid out.
    pub fn format(&self) -> PixelFormat {
        self.format
    }

    /// The pixels as they are held. Read [`format`](DecodedImage::format)
    /// before them: they are not always RGBA. To read one layout only, use
    /// [`as_rgba`](DecodedImage::as_rgba) or
    /// [`as_gray`](DecodedImage::as_gray).
    pub fn pixels(&self) -> &[u8] {
        &self.data
    }

    /// The pixels when they are held as
    /// [`PixelFormat::Rgba8Premultiplied`], `width * height * 4` bytes.
    pub fn as_rgba(&self) -> Option<&[u8]> {
        (self.format == PixelFormat::Rgba8Premultiplied).then_some(&self.data)
    }

    /// The pixels when they are held as [`PixelFormat::Gray8`],
    /// `width * height` bytes.
    pub fn as_gray(&self) -> Option<&[u8]> {
        (self.format == PixelFormat::Gray8).then_some(&self.data)
    }

    /// The pixels as premultiplied RGBA8, `width * height * 4` bytes:
    /// borrowed when they are held that way, else a copy that is made on every
    /// call and not kept, so call it once and keep the result to read it more
    /// than once.
    pub fn to_rgba(&self) -> Cow<'_, [u8]> {
        match self.format {
            PixelFormat::Rgba8Premultiplied => Cow::Borrowed(&self.data),
            PixelFormat::Gray8 => {
                Cow::Owned(self.data.iter().flat_map(|&l| [l, l, l, 255]).collect())
            }
        }
    }
}

/// Identifies the source image behind an [`ImageHandle`]: the same image
/// has the same id on every page and in every chapter. A renderer can key a
/// texture or decoded-pixel cache on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ImageId(u64);

impl ImageId {
    /// The id of an image from its encoded bytes (FNV-1a over the bytes, so
    /// it does not depend on the Rust version).
    pub(crate) fn of_bytes(bytes: &[u8]) -> Self {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for &byte in bytes {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        Self(hash)
    }

    /// The id of pixels made by the caller, from the size and the pixels.
    fn of_pixels(image: &DecodedImage) -> Self {
        let mut key = Vec::with_capacity(image.data.len() + 9);
        // 灰の絵には形の印を付ける。RGBA の番号は、印の無い今までの作り方。
        if image.format == PixelFormat::Gray8 {
            key.push(b'g');
        }
        key.extend_from_slice(&image.width.to_le_bytes());
        key.extend_from_slice(&image.height.to_le_bytes());
        key.extend_from_slice(&image.data);
        Self::of_bytes(&key)
    }

    /// The id of an image file placed as `orientation` turns it.
    fn of_file(bytes: &[u8], orientation: image::metadata::Orientation) -> Self {
        let id = Self::of_bytes(bytes);
        if orientation == image::metadata::Orientation::NoTransforms {
            return id;
        }
        // 同じファイルを向けずに置いた画像と、別の絵。
        let mut key = id.get().to_le_bytes().to_vec();
        key.push(orientation.to_exif());
        Self::of_bytes(&key)
    }

    /// The id as a number, for logs and keys of your own.
    pub fn get(self) -> u64 {
        self.0
    }
}

/// An image placed on a page: its size and a way to get the pixels.
///
/// Cloning is cheap. Get the pixels with [`ImageHandle::decode`]: the pages
/// of a book hold the files of its raster images, not their pixels.
/// The handle keeps the image alive, also after the book is closed.
#[derive(Clone)]
pub struct ImageHandle {
    // One pointer, so that an `ImagePlacement` stays small.
    inner: Arc<ImageSource>,
}

struct ImageSource {
    /// [`ImageHandle::id`]。ラスター画像のファイルは中身の全部を読んで作るので、
    /// 初めて聞かれたときに作る。ほかは作るときに入れる。
    id: std::sync::OnceLock<ImageId>,
    width: u32,
    height: u32,
    /// 本の中の画像の名前。
    href: Option<Arc<str>>,
    data: ImageData,
}

/// An SVG with the images of the book it shows put inside it, as
/// [`ImageHandle::self_contained_svg`] gives it.
#[derive(Clone)]
#[non_exhaustive]
pub struct SelfContainedSvg {
    /// The text of the document (`image/svg+xml`).
    pub bytes: Arc<[u8]>,
    /// Whether an image the SVG names is not in the document: it is not in the
    /// book, is not a JPEG, PNG, GIF or WebP, was not read when the handle was
    /// made, or is past the limits.
    pub left_out: bool,
}

impl std::fmt::Debug for SelfContainedSvg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SelfContainedSvg")
            .field("bytes", &self.bytes.len())
            .field("left_out", &self.left_out)
            .finish()
    }
}

/// The file behind an [`ImageHandle`], as [`ImageHandle::encoded`] gives it.
#[derive(Clone)]
#[non_exhaustive]
pub struct EncodedImage {
    /// The bytes of the file. For an SVG, its text (an SVGZ file is given
    /// unpacked).
    pub bytes: Arc<[u8]>,
    /// The media type, such as `image/png` or `image/svg+xml`.
    pub media_type: &'static str,
    /// The EXIF orientation (1 to 8) that the handle applies to the pixels of
    /// the file: 1 is none. A decoder of your own has to turn its pixels the
    /// same way to match [`ImageHandle::width`] and
    /// [`ImageHandle::height`].
    pub exif_orientation: u8,
}

impl std::fmt::Debug for EncodedImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EncodedImage")
            .field("bytes", &self.bytes.len())
            .field("media_type", &self.media_type)
            .field("exif_orientation", &self.exif_orientation)
            .finish()
    }
}

/// `max_width`×`max_height` に収まる、`width`×`height` と同じ比の大きさ。大きくはしない。
fn fitted((width, height): (u32, u32), (max_width, max_height): (u32, u32)) -> (u32, u32) {
    if width <= max_width && height <= max_height {
        return (width, height);
    }
    let scaled = |length: u32, max: u32, of: u32| {
        u32::try_from(u64::from(length) * u64::from(max) / u64::from(of.max(1)))
            .unwrap_or(u32::MAX)
            .max(1)
    };
    if u64::from(max_width) * u64::from(height) <= u64::from(max_height) * u64::from(width) {
        (max_width, scaled(height, max_width, width))
    } else {
        (scaled(width, max_height, height), max_height)
    }
}

/// 画素を縮める（灰は灰のまま）。縮める前の画素の平均を取る。
fn shrunk(pixels: &DecodedImage, (width, height): (u32, u32)) -> crate::Result<Arc<DecodedImage>> {
    if pixels.format == PixelFormat::Gray8 {
        let own = (pixels.width, pixels.height);
        let gray = crate::layout::shrink_gray(&pixels.data, own, (width, height))?;
        let mut small = DecodedImage::new_gray(width, height, gray)?;
        small.left_out = pixels.left_out.clone();
        return Ok(Arc::new(small));
    }
    let view = image::ImageBuffer::<image::Rgba<u8>, &[u8]>::from_raw(
        pixels.width,
        pixels.height,
        &pixels.data,
    )
    .ok_or_else(|| crate::Error::new(crate::ErrorKind::Corrupt, "the pixels do not fit"))?;
    let mut rgba = image::imageops::thumbnail(&view, width, height).into_raw();
    // 丸めで色が不透明度を超えないようにする（乗算済みの画素の決まり）。
    for px in rgba.as_chunks_mut::<4>().0 {
        let alpha = px[3];
        px[..3].iter_mut().for_each(|c| *c = (*c).min(alpha));
    }
    let mut small = DecodedImage::new(width, height, rgba)?;
    small.left_out = pixels.left_out.clone();
    Ok(Arc::new(small))
}

/// 画素の持ち方。
enum ImageData {
    /// ラスター画像のファイルの中身と、掛ける向きと、ヘッダーから分かる画素の形。画素は
    /// [`ImageHandle::decode`] のたびに作る。
    Encoded(Arc<[u8]>, image::metadata::Orientation, PixelFormat),
    /// 作り終えた画素。
    Decoded(Arc<DecodedImage>),
    /// 検査を通った SVG と、その絵を見分ける値。画素は描くたびに作る。
    Svg(Box<crate::layout::SvgImage>, ImageId),
}

/// 画像を作る途中で panic しても、呼んだ側まで落ちないようにする。
fn caught(make: &dyn Fn() -> crate::Result<Arc<DecodedImage>>) -> crate::Result<Arc<DecodedImage>> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(make)).unwrap_or_else(|payload| {
        crate::book::reraise_in_tests(payload);
        Err(crate::Error::new(
            crate::ErrorKind::Panicked,
            "the image decoder panicked",
        ))
    })
}

/// [`caught`] と同じ。`make` が `None`（その道で扱わない絵）なら `None`。
fn caught_optional(
    make: &dyn Fn() -> Option<crate::Result<Arc<DecodedImage>>>,
) -> Option<crate::Result<Arc<DecodedImage>>> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(make)).unwrap_or_else(|payload| {
        crate::book::reraise_in_tests(payload);
        Some(Err(crate::Error::new(
            crate::ErrorKind::Panicked,
            "the image decoder panicked",
        )))
    })
}

/// `pixels` を `max` に収まるまで半分にする。
pub(crate) fn halved_until(
    mut pixels: Arc<DecodedImage>,
    (width, height): (u32, u32),
) -> crate::Result<Arc<DecodedImage>> {
    while pixels.width > width || pixels.height > height {
        pixels = Arc::new(pixels.halved()?);
    }
    Ok(pixels)
}

/// 0 の大きさは描けない。
fn check_size(width: u32, height: u32) -> crate::Result<()> {
    if width == 0 || height == 0 {
        return Err(crate::Error::new(
            crate::ErrorKind::InvalidInput,
            "a width or height of 0 cannot be drawn",
        ));
    }
    Ok(())
}

impl ImageHandle {
    /// 絵が `svg` なら、解く字面。
    #[cfg(all(test, feature = "svg"))]
    pub(crate) fn svg_source(&self) -> Option<Arc<[u8]>> {
        match &self.inner.data {
            ImageData::Svg(svg, _) => Some(svg.source()),
            _ => None,
        }
    }

    /// A handle for an image file in one of the raster formats that can be
    /// decoded (PNG, JPEG, GIF, WebP, BMP). Only the header is read here;
    /// [`ImageHandle::decode`] makes the pixels. SVG is not accepted.
    ///
    /// A JPEG, PNG or WebP file with an EXIF orientation is turned as it says:
    /// [`width`](ImageHandle::width), [`height`](ImageHandle::height) and the
    /// pixels are those after turning.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Unsupported`](crate::ErrorKind::Unsupported) for a format
    /// that is not decoded,
    /// [`ErrorKind::Corrupt`](crate::ErrorKind::Corrupt) when the header cannot
    /// be read, and
    /// [`ErrorKind::LimitExceeded`](crate::ErrorKind::LimitExceeded) when a side
    /// is over 8192 pixels, or the file holds more than 128 MiB of pixels in
    /// its own form. The pixels that decoding gives are `width * height` times
    /// the [bytes of a pixel](PixelFormat::bytes_per_pixel) of
    /// [`pixel_format`](ImageHandle::pixel_format), at most 256 MiB.
    pub fn from_encoded(bytes: impl Into<Arc<[u8]>>) -> crate::Result<Self> {
        Self::from_file(bytes.into(), None, true)
    }

    /// A handle for pixels you made yourself. Its [`ImageId`] is taken from
    /// the pixels and the size, so handles with the same picture share it.
    pub fn from_decoded(image: DecodedImage) -> Self {
        Self::rasterized(ImageId::of_pixels(&image), Arc::new(image), None)
    }

    pub(crate) fn from_file(
        bytes: Arc<[u8]>,
        href: Option<&str>,
        from_image: bool,
    ) -> crate::Result<Self> {
        let (width, height, orientation, format) =
            crate::layout::raster_header(&bytes, from_image)?;
        Ok(Self {
            inner: Arc::new(ImageSource {
                id: std::sync::OnceLock::new(),
                width,
                height,
                href: href.map(Arc::from),
                data: ImageData::Encoded(bytes, orientation, format),
            }),
        })
    }

    /// A handle for an SVG that passed the checks.
    pub(crate) fn svg(id: ImageId, svg: crate::layout::SvgImage, href: Option<&str>) -> Self {
        let (width, height) = svg.raster_size();
        let picture = ImageId(svg.key());
        Self {
            inner: Arc::new(ImageSource {
                id: id.into(),
                width,
                height,
                href: href.map(Arc::from),
                data: ImageData::Svg(Box::new(svg), picture),
            }),
        }
    }

    /// A handle for an image whose pixels are already made.
    pub(crate) fn rasterized(id: ImageId, pixels: Arc<DecodedImage>, href: Option<&str>) -> Self {
        Self {
            inner: Arc::new(ImageSource {
                id: id.into(),
                width: pixels.width,
                height: pixels.height,
                href: href.map(Arc::from),
                data: ImageData::Decoded(pixels),
            }),
        }
    }

    /// Whether this is an SVG that refers to an image which cannot be drawn.
    pub(crate) fn lacks_an_image(&self) -> bool {
        matches!(&self.inner.data, ImageData::Svg(svg, _) if svg.refused_image())
    }

    /// 字が多すぎて、字を描かない SVG か。
    pub(crate) fn text_left_out(&self) -> bool {
        matches!(&self.inner.data, ImageData::Svg(svg, _) if svg.text_left_out())
    }

    /// 字体の写しが上限を超え、使わない面がある SVG か。
    pub(crate) fn faces_left_out(&self) -> bool {
        matches!(&self.inner.data, ImageData::Svg(svg, _) if svg.faces_left_out())
    }

    /// 中の画像のうち、描けないと分かり名前で指されたもの。
    pub(crate) fn refused_names(&self) -> &[String] {
        match &self.inner.data {
            ImageData::Svg(svg, _) => svg.refused_names(),
            _ => &[],
        }
    }

    /// Width of the image in pixels (for an SVG, its intrinsic size, capped at
    /// 1600 px on the long side).
    pub fn width(&self) -> u32 {
        self.inner.width
    }

    /// Height of the decoded image in pixels.
    pub fn height(&self) -> u32 {
        self.inner.height
    }

    /// The layout of the pixels [`decode`](ImageHandle::decode) gives, known
    /// without decoding.
    pub fn pixel_format(&self) -> PixelFormat {
        match &self.inner.data {
            ImageData::Encoded(_, _, format) => *format,
            ImageData::Decoded(pixels) => pixels.format,
            ImageData::Svg(..) => PixelFormat::Rgba8Premultiplied,
        }
    }

    /// Identifies the source image; see [`ImageId`].
    pub fn id(&self) -> ImageId {
        *self.inner.id.get_or_init(|| match &self.inner.data {
            ImageData::Encoded(bytes, orientation, _) => ImageId::of_file(bytes, *orientation),
            // 作るときに入れてあるので、ここへは来ない。
            ImageData::Decoded(image) => ImageId::of_pixels(image),
            ImageData::Svg(_, picture) => *picture,
        })
    }

    #[cfg(test)]
    pub(crate) fn has_made_its_id(&self) -> bool {
        self.inner.id.get().is_some()
    }

    /// The name of the image in the book, when it is a file of the book.
    pub fn href(&self) -> Option<&str> {
        self.inner.href.as_deref()
    }

    /// Whether `other` is a handle of the same picture: the same file, or the
    /// same pixels. [`id`](ImageHandle::id) is a fingerprint that two different
    /// images can share, so a cache of pixels checks with this as well.
    pub fn same_image(&self, other: &ImageHandle) -> bool {
        if Arc::ptr_eq(&self.inner, &other.inner) {
            return true;
        }
        match (&self.inner.data, &other.inner.data) {
            // Comparing the pointers first: `==` of two `Arc<[u8]>` reads them.
            (ImageData::Encoded(a, turn, _), ImageData::Encoded(b, other, _)) => {
                turn == other && (Arc::ptr_eq(a, b) || a == b)
            }
            (ImageData::Decoded(a), ImageData::Decoded(b)) => {
                Arc::ptr_eq(a, b)
                    || (a.width, a.height, a.format) == (b.width, b.height, b.format)
                        && a.data == b.data
            }
            (ImageData::Svg(a, _), ImageData::Svg(b, _)) => a.same_picture(b),
            _ => false,
        }
    }

    /// Whether [`decode`](ImageHandle::decode) only hands out pixels that the
    /// handle already holds. A backend that keeps decoded pixels has no need
    /// to keep these.
    pub fn holds_pixels(&self) -> bool {
        matches!(self.inner.data, ImageData::Decoded(_))
    }

    /// Whether [`decode_at`](ImageHandle::decode_at) draws the image at the size
    /// asked for (an SVG).
    pub fn is_scalable(&self) -> bool {
        matches!(self.inner.data, ImageData::Svg(..))
    }

    /// The key of a cache of pixels. It is [`id`](ImageHandle::id) except for
    /// an SVG, whose picture also depends on the images of the book it draws
    /// and the fonts of its text; an SVG also differs by the size it is drawn
    /// at, so put that in the key too, and check [`same_image`](ImageHandle::same_image)
    /// when a key is found. [`id`](ImageHandle::id) is what names the file of
    /// the book, in a report of an image that could not be drawn.
    pub fn cache_key(&self) -> ImageId {
        match &self.inner.data {
            ImageData::Svg(_, picture) => *picture,
            _ => self.id(),
        }
    }

    /// The pixels of a [scalable](ImageHandle::is_scalable) image drawn at
    /// `width` by `height`. The result can have another size, to be stretched
    /// to the one asked for: smaller when that size is over the limits on an
    /// image or on the work of drawing it, and drawn from the image's own size
    /// when the ratio asked for is over them. To save work alone it is not made
    /// smaller than a sixteenth of the pixels of the image's own size (and a
    /// size asked for below that is not made smaller at all). Read the size of
    /// the result. For other
    /// images the size is ignored: the result is that of
    /// [`decode`](ImageHandle::decode). A width or height of 0 is an error.
    ///
    /// # Errors
    ///
    /// As [`decode`](ImageHandle::decode).
    pub fn decode_at(&self, size: impl Into<Size<u32>>) -> crate::Result<Arc<DecodedImage>> {
        let Size { width, height } = size.into();
        check_size(width, height)?;
        self.pixels(Some((width, height)))
    }

    /// The pixels, shrunk to fit in `max_width` by `max_height` with the ratio
    /// of the image kept. An image that already fits is not enlarged. Read the
    /// size of the result: it can be smaller than the space asked for in one
    /// or both directions.
    ///
    /// A raster image is decoded whole and then shrunk, so this takes the time
    /// of [`decode`](ImageHandle::decode). While it runs it holds the pixels of
    /// the image at its own size: as [`decode`](ImageHandle::decode) gives
    /// them, but colour with 8 bits a channel, no transparency and no
    /// orientation to apply takes three bytes a pixel, as in the file. An SVG
    /// is drawn at the smaller size.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput) when a
    /// width or height is 0, and otherwise as
    /// [`decode`](ImageHandle::decode).
    pub fn decode_scaled(&self, max: impl Into<Size<u32>>) -> crate::Result<Arc<DecodedImage>> {
        let Size {
            width: max_width,
            height: max_height,
        } = max.into();
        check_size(max_width, max_height)?;
        let own = (self.inner.width, self.inner.height);
        let size = fitted(own, (max_width, max_height));
        if let (ImageData::Encoded(bytes, orientation, _), true) = (&self.inner.data, size != own) {
            let made =
                caught_optional(&|| crate::layout::decode_shrunk(bytes, *orientation, own, size));
            if let Some(made) = made {
                return made;
            }
        }
        let scalable = self.is_scalable() && size != own;
        let pixels = self.pixels(scalable.then_some(size))?;
        let made = (pixels.width, pixels.height);
        if made.0 <= max_width && made.1 <= max_height {
            return Ok(pixels);
        }
        caught(&|| shrunk(&pixels, fitted(made, (max_width, max_height))))
    }

    /// The pixels halved, again and again, until they fit in `max_width` by
    /// `max_height`: each halving averages two by two pixels, and an odd side
    /// rounds up. The result is the first such step that fits, so it is not
    /// stretched to the space asked for: a side is at most what was asked for
    /// and can be much smaller. For an exact fit use
    /// [`decode_scaled`](ImageHandle::decode_scaled). An image that already
    /// fits comes as [`decode`](ImageHandle::decode) gives it. There is no
    /// limit on the number of halvings.
    ///
    /// An SVG is drawn at its own size and then halved; to draw one at another
    /// size use [`decode_at`](ImageHandle::decode_at) (see
    /// [`is_scalable`](ImageHandle::is_scalable)). A handle made
    /// [from pixels](ImageHandle::from_decoded) halves the pixels it holds.
    ///
    /// The result is the same as halving the pixels of
    /// [`decode`](ImageHandle::decode) with [`DecodedImage::halved`], but a
    /// raster image with 8 bits a channel, without transparency and without an
    /// orientation to apply is halved as it comes out of its file, so the
    /// pixels of its own size are never held as RGBA.
    ///
    /// # Errors
    ///
    /// As [`decode_scaled`](ImageHandle::decode_scaled).
    pub fn decode_halved(&self, max: impl Into<Size<u32>>) -> crate::Result<Arc<DecodedImage>> {
        let Size {
            width: max_width,
            height: max_height,
        } = max.into();
        check_size(max_width, max_height)?;
        let (width, height) = (self.inner.width, self.inner.height);
        if let ImageData::Encoded(bytes, orientation, _) = &self.inner.data {
            if width > max_width || height > max_height {
                let made = caught_optional(&|| {
                    let max = (max_width, max_height);
                    crate::layout::decode_halved(bytes, *orientation, (width, height), max)
                });
                if let Some(made) = made {
                    return made;
                }
            }
        }
        halved_until(self.decode()?, (max_width, max_height))
    }

    /// An SVG as one document that reads nothing outside itself: the images of
    /// the book it shows are inside as `data:` URLs. The document is written
    /// each time this is called. `None` for an image that is not an SVG.
    ///
    /// The document is written from the tree of the SVG, so it differs from
    /// [`encoded`](Self::encoded) in its text. Only SVG elements are kept,
    /// without scripts, `foreignObject` and animation. A reference stays only
    /// if it is `#…` or a `data:` URL of a raster image or a font (a link of
    /// an `a` element may also be `http:`, `https:` or `mailto:`; its `ping`
    /// is dropped), and CSS that would read something else is made invalid
    /// (the namespace names of `@namespace` stay). This is not a sanitizer
    /// for showing the SVG of a book you do not trust as a page of your own.
    ///
    /// Only the first 16 references to an image that is found (in the book or
    /// in a `data:` URL) are tried, those that turn out not to be a raster
    /// image included, and at most 64 MiB of image files are put in;
    /// [`SelfContainedSvg::left_out`] tells whether any image is missing.
    ///
    /// Text is left as text, to be set in the fonts of whoever draws it.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Cancelled`](crate::ErrorKind::Cancelled) once `cancel` is
    /// cancelled, [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput)
    /// if the SVG cannot be read again,
    /// [`ErrorKind::LimitExceeded`](crate::ErrorKind::LimitExceeded) if the
    /// document would be longer than 32 MiB not counting the images put in, and
    /// [`ErrorKind::Panicked`](crate::ErrorKind::Panicked) if writing it
    /// panics.
    pub fn self_contained_svg(
        &self,
        cancel: &crate::CancelToken,
    ) -> crate::Result<Option<SelfContainedSvg>> {
        match &self.inner.data {
            ImageData::Svg(svg, _) => crate::book::guard(|| {
                let (bytes, left_out) = svg.self_contained(cancel)?;
                Ok(Some(SelfContainedSvg {
                    bytes: bytes.into(),
                    left_out,
                }))
            }),
            ImageData::Encoded(..) | ImageData::Decoded(_) => Ok(None),
        }
    }

    /// The file the image is made from, to hand it to a decoder or a drawing
    /// surface of your own. `None` for a handle made
    /// [from pixels](ImageHandle::from_decoded).
    ///
    /// For an `<svg>` written in a chapter this is the SVG cut out of the
    /// chapter, before any style of the book is applied. An SVG can name
    /// images of the book, which are not inside these bytes.
    ///
    /// # Errors
    ///
    /// None at present: the bytes are held by the handle. A later version may
    /// read them when they are asked for, and report a failure to read.
    pub fn encoded(&self) -> crate::Result<Option<EncodedImage>> {
        Ok(match &self.inner.data {
            ImageData::Encoded(bytes, orientation, _) => Some(EncodedImage {
                bytes: Arc::clone(bytes),
                media_type: image::guess_format(bytes)
                    .map_or("application/octet-stream", |format| format.to_mime_type()),
                exif_orientation: orientation.to_exif(),
            }),
            ImageData::Decoded(_) => None,
            ImageData::Svg(svg, _) => Some(EncodedImage {
                bytes: svg.source(),
                media_type: "image/svg+xml",
                exif_orientation: 1,
            }),
        })
    }

    /// An estimate of the work of [`decode_at`](ImageHandle::decode_at), to
    /// compare with a budget for one drawing. It is counted in bytes, but it is
    /// not the memory that is allocated. For
    /// [`decode`](ImageHandle::decode),
    /// [`decode_scaled`](ImageHandle::decode_scaled) and
    /// [`decode_halved`](ImageHandle::decode_halved), ask with
    /// [`width`](ImageHandle::width) and [`height`](ImageHandle::height).
    ///
    /// 0 for an image that [holds its pixels](ImageHandle::holds_pixels). For
    /// another image that is not [scalable](ImageHandle::is_scalable) it is four
    /// times the number of its pixels, whatever
    /// [`pixel_format`](ImageHandle::pixel_format) is, and the size is ignored.
    /// The memory the pixels take is `width * height` times the
    /// [bytes of a pixel](PixelFormat::bytes_per_pixel).
    /// For an SVG it adds up the
    /// pixels of the result, the images it decodes, its parsing, its shapes,
    /// text and dashed lines and the area its shapes and filters paint.
    pub fn decode_cost(&self, size: impl Into<Size<u32>>) -> u64 {
        let Size { width, height } = size.into();
        match &self.inner.data {
            ImageData::Svg(svg, _) => svg.decode_cost(width, height),
            ImageData::Decoded(_) => 0,
            ImageData::Encoded(..) => {
                u64::from(self.inner.width) * u64::from(self.inner.height) * 4
            }
        }
    }

    /// The bytes this handle keeps that are not those of a file of the book.
    pub(crate) fn copied_bytes(&self) -> usize {
        match &self.inner.data {
            ImageData::Svg(svg, _) => svg.copied_bytes(),
            _ => 0,
        }
    }

    /// The pixels, at the size of the image, in the layout
    /// [`pixel_format`](ImageHandle::pixel_format) names: an opaque gray image
    /// comes as [`PixelFormat::Gray8`], every other as
    /// [`PixelFormat::Rgba8Premultiplied`]. An SVG that costs much to draw
    /// comes back smaller, to be stretched to that size: read the size of the
    /// result. To save work alone it keeps at least a sixteenth of the pixels
    /// (a quarter of each side).
    ///
    /// An image of a book is decoded (an SVG is drawn) on every call and the
    /// result is not kept here: keep it yourself if you draw it more than once,
    /// as the renderer does.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Corrupt`](crate::ErrorKind::Corrupt),
    /// [`LimitExceeded`](crate::ErrorKind::LimitExceeded) or
    /// [`Unsupported`](crate::ErrorKind::Unsupported) when the image cannot be
    /// decoded within the safety limits (the header can be sound and the rest
    /// damaged), and [`ErrorKind::Panicked`](crate::ErrorKind::Panicked) when
    /// the decoder panicked.
    pub fn decode(&self) -> crate::Result<Arc<DecodedImage>> {
        self.pixels(None)
    }

    fn pixels(&self, size: Option<(u32, u32)>) -> crate::Result<Arc<DecodedImage>> {
        match &self.inner.data {
            ImageData::Decoded(pixels) => Ok(Arc::clone(pixels)),
            ImageData::Encoded(bytes, orientation, _) => {
                let pixels = caught(&|| crate::layout::decode_raster(bytes, *orientation))?;
                // The page was laid out with the size in the header.
                if (pixels.width, pixels.height) != (self.inner.width, self.inner.height) {
                    return Err(crate::Error::new(
                        crate::ErrorKind::Corrupt,
                        "the image does not have the size its header gives",
                    ));
                }
                Ok(pixels)
            }
            ImageData::Svg(svg, _) => caught(&|| {
                svg.render(size).ok_or_else(|| {
                    crate::Error::new(crate::ErrorKind::Corrupt, "the SVG cannot be drawn")
                })
            }),
        }
    }
}

impl std::fmt::Debug for ImageHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageHandle")
            .field("id", &self.id())
            .field("width", &self.inner.width)
            .field("height", &self.inner.height)
            .finish_non_exhaustive()
    }
}

/// Affine transform matrix `[a, b, c, d, e, f]` mapping
/// `(x, y)` to `(a*x + c*y + e, b*x + d*y + f)`.
///
/// Where `(0, 0)` is depends on what holds the matrix: in
/// [`DisplayEffects::transform`] it is the top-left corner of the item, not of
/// the page.
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(
    clippy::exhaustive_structs,
    reason = "a 2D affine transform is always six numbers"
)]
pub struct Transform(
    /// The six values `[a, b, c, d, e, f]`: a point `(x, y)` maps to
    /// `(a*x + c*y + e, b*x + d*y + f)`.
    pub [f32; 6],
);

impl Transform {
    /// The transform that changes nothing.
    pub fn identity() -> Self {
        Self([1.0, 0.0, 0.0, 1.0, 0.0, 0.0])
    }
    /// A move by `dx` and `dy`.
    pub fn translate(dx: f32, dy: f32) -> Self {
        Self([1.0, 0.0, 0.0, 1.0, dx, dy])
    }
    /// `self ∘ other` (apply `other` first, then `self`).
    pub fn then(self, other: Transform) -> Transform {
        let [a, b, c, d, e, f] = self.0;
        let [g, h, i, j, k, l] = other.0;
        Transform([
            a * g + c * h,
            b * g + d * h,
            a * i + c * j,
            b * i + d * j,
            a * k + c * l + e,
            b * k + d * l + f,
        ])
    }
    /// Where `point` goes. A `(x, y)` pair is taken as well as a [`Point`].
    pub fn apply(&self, point: impl Into<Point>) -> Point {
        let Point { x, y } = point.into();
        let [a, b, c, d, e, f] = self.0;
        Point {
            x: a * x + c * y + e,
            y: b * x + d * y + f,
        }
    }
    /// Whether this is the transform that changes nothing.
    pub fn is_identity(&self) -> bool {
        self.0 == [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]
    }
}

/// One `box-shadow` / `text-shadow` layer. Lengths are in page units.
///
/// The shadow of a glyph is cast by its shape, the fill and the line, as if
/// both were opaque: a see-through or transparent text colour does not make
/// the shadow fainter. It is drawn under the item (an [`inset`](Shadow::inset)
/// one over it). The `drop-shadow()` of a filter is different: it is cast by
/// the picture as it was drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(
    clippy::exhaustive_structs,
    reason = "a shadow is fixed by the CSS box-shadow shape"
)]
pub struct Shadow {
    /// Horizontal offset of the shadow.
    pub dx: f32,
    /// Vertical offset of the shadow.
    pub dy: f32,
    /// Blur radius, as in CSS: the standard deviation of the blur is half of
    /// it.
    pub blur: f32,
    /// Spread radius (positive grows the shadow).
    pub spread: f32,
    /// Colour of the shadow.
    pub color: Color,
    /// Whether the shadow is drawn inside the box (`inset`) instead of outside.
    pub inset: bool,
}

/// Gradient fill for a rectangle.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Gradient {
    /// The shape of the gradient.
    pub kind: GradientKind,
    /// Colour stops as (position, colour). Positions are fractions along the gradient line, in ascending order.
    pub stops: Vec<(f32, Color)>,
    /// Whether the gradient repeats (`repeating-*-gradient`).
    pub repeating: bool,
    /// 中心の位置の長さの分（px）。組版が箱の大きさで割って [`GradientKind`] の割合に足す。
    pub(crate) center_px: (f32, f32),
    /// 止まりを上限で切った。組版が本ごとの知らせに使う。
    pub(crate) cut: bool,
}

/// The shape of a [`Gradient`]. Positions are fractions of the box (0.0 to 1.0).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum GradientKind {
    /// `linear-gradient`.
    Linear {
        /// The CSS angle in degrees (0 is towards the top, 90 towards the right).
        angle_deg: f32,
    },
    /// `radial-gradient`.
    Radial {
        /// Horizontal centre.
        cx: f32,
        /// Vertical centre.
        cy: f32,
        /// Radius of the 100% stop.
        radius: f32,
    },
    /// `conic-gradient`.
    Conic {
        /// Horizontal centre.
        cx: f32,
        /// Vertical centre.
        cy: f32,
        /// Angle in degrees where the first stop starts.
        from_deg: f32,
    },
}

impl Gradient {
    /// The colour at the point `at`, given as fractions of the box (0.0 to 1.0 on both axes).
    ///
    /// The stops are searched by their positions, so the answer is unspecified
    /// when [`stops`](Self::stops) is not in ascending order.
    pub fn sample(&self, at: impl Into<Point>) -> Color {
        let Point { x: fx, y: fy } = at.into();
        if self.stops.is_empty() {
            return Color::TRANSPARENT;
        }
        let t = match self.kind {
            GradientKind::Linear { angle_deg } => {
                let rad = angle_deg.to_radians();
                let (dx, dy) = (rad.sin(), -rad.cos());
                0.5 + (fx - 0.5) * dx + (fy - 0.5) * dy
            }
            GradientKind::Radial { cx, cy, radius } => {
                let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
                if radius > 0.0 {
                    d / radius
                } else {
                    1.0
                }
            }
            GradientKind::Conic { cx, cy, from_deg } => {
                let ang = (fx - cx).atan2(-(fy - cy)).to_degrees();
                (ang - from_deg).rem_euclid(360.0) / 360.0
            }
        };
        let t = if self.repeating {
            let first = self.stops.first().map(|s| s.0).unwrap_or(0.0);
            let last = self.stops.last().map(|s| s.0).unwrap_or(1.0);
            let span = (last - first).max(1e-6);
            first + (t - first).rem_euclid(span)
        } else {
            t.clamp(0.0, 1.0)
        };
        let stops = &self.stops;
        if t <= stops[0].0 {
            return stops[0].1;
        }
        // 位置は昇順なので二分して探す。止まりが多くても、1 点の手間はほとんど増えない。
        let after = stops.partition_point(|stop| stop.0 < t).max(1);
        if let Some(pair) = stops.get(after - 1..=after) {
            let (p0, c0) = (pair[0].0, pair[0].1.to_array());
            let (p1, c1) = (pair[1].0, pair[1].1.to_array());
            if t <= p1 {
                let f = if p1 > p0 { (t - p0) / (p1 - p0) } else { 0.0 };
                let mut out = [0u8; 4];
                for i in 0..4 {
                    out[i] = (f32::from(c0[i]) + (f32::from(c1[i]) - f32::from(c0[i])) * f)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                }
                return Color::from(out);
            }
        }
        stops[stops.len() - 1].1
    }
}

/// A length that may be a percentage of the reference box.
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(
    clippy::exhaustive_structs,
    reason = "a clip coordinate is either a length or a percentage of the box"
)]
pub struct ClipCoord {
    /// The number: pixels, or percent when `percent` is set.
    pub value: f32,
    /// Whether `value` is a percentage of the box side.
    pub percent: bool,
}
impl ClipCoord {
    /// The length in pixels, given the box side `base` that a percentage refers to.
    pub fn resolve(&self, base: f32) -> f32 {
        if self.percent {
            self.value / 100.0 * base
        } else {
            self.value
        }
    }
}

/// Scale (about the origin) and then move the page-space clip rectangle of
/// `effects`, if it has one. The other clip shapes are laid over the item box.
fn move_page_clip_path(clip: &mut Option<ClipPath>, scale: f32, dx: f32, dy: f32) {
    if let Some(ClipPath::PageRect { x, y, w, h }) = clip {
        *x = *x * scale + dx;
        *y = *y * scale + dy;
        *w *= scale;
        *h *= scale;
    }
}

fn move_page_clip(effects: &mut Option<Arc<DisplayEffects>>, scale: f32, dx: f32, dy: f32) {
    if !matches!(
        effects.as_deref().and_then(|e| e.clip.as_ref()),
        Some(ClipPath::PageRect { .. })
    ) {
        return;
    }
    if let Some(effects) = effects {
        move_page_clip_path(&mut Arc::make_mut(effects).clip, scale, dx, dy);
    }
}

/// `clip-path` basic shapes, resolved against the element box.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ClipPath {
    /// `inset()`: the box shrunk by the four distances.
    Inset {
        /// Distance from the top edge.
        top: ClipCoord,
        /// Distance from the right edge.
        right: ClipCoord,
        /// Distance from the bottom edge.
        bottom: ClipCoord,
        /// Distance from the left edge.
        left: ClipCoord,
        /// Corner radius in page units, the same circular arc at all four corners
        /// (0 for square corners). A radius larger than half the width or the
        /// height of the shrunk box counts as that half.
        radius: f32,
    },
    /// `circle()`.
    Circle {
        /// Radius. A percentage is of `sqrt(w² + h²) / √2`, with `w` and `h`
        /// the width and height of the element box.
        radius: ClipCoord,
        /// Horizontal centre.
        cx: ClipCoord,
        /// Vertical centre.
        cy: ClipCoord,
    },
    /// `ellipse()`.
    Ellipse {
        /// Horizontal radius.
        rx: ClipCoord,
        /// Vertical radius.
        ry: ClipCoord,
        /// Horizontal centre.
        cx: ClipCoord,
        /// Vertical centre.
        cy: ClipCoord,
    },
    /// `polygon()`: the corner points, in order, filled by the nonzero rule (the CSS default).
    ///
    /// Border sides that meet at a miter, dashes on a curve and translucent frames are
    /// filled rectangles clipped by this shape. A renderer that cannot clip with it should
    /// skip the item rather than fill the whole rectangle, and then draws no line there.
    Polygon(Vec<(ClipCoord, ClipCoord)>),
    /// `polygon(evenodd, …)`: the corner points, in order, filled by the even-odd rule.
    EvenOddPolygon(Vec<(ClipCoord, ClipCoord)>),
    /// Absolute page-space rectangle (overflow clipping).
    PageRect {
        /// Left edge.
        x: f32,
        /// Top edge.
        y: f32,
        /// Width.
        w: f32,
        /// Height.
        h: f32,
    },
}
impl ClipPath {
    /// Whether the point `(px, py)` is inside the shape, for an element box at `(x, y)` of size `w` x `h`.
    pub fn contains(&self, rect: Rect, point: impl Into<Point>) -> bool {
        let point = point.into();
        let Rect {
            x,
            y,
            width: w,
            height: h,
        } = rect;
        let Point { x: px, y: py } = point;
        match self {
            ClipPath::Inset {
                top,
                right,
                bottom,
                left,
                radius,
            } => {
                let (x0, x1) = (x + left.resolve(w), x + w - right.resolve(w));
                let (y0, y1) = (y + top.resolve(h), y + h - bottom.resolve(h));
                if !(px >= x0 && px <= x1 && py >= y0 && py <= y1) {
                    return false;
                }
                let r = radius.min((x1 - x0) / 2.0).min((y1 - y0) / 2.0);
                if r <= 0.0 {
                    return true;
                }
                // 角の円の中心からの隔たり。角の外の点は 0 になる。
                let dx = (x0 + r - px).max(px - (x1 - r)).max(0.0);
                let dy = (y0 + r - py).max(py - (y1 - r)).max(0.0);
                dx * dx + dy * dy <= r * r
            }
            ClipPath::Circle { radius, cx, cy } => {
                let r = radius.resolve((w * w + h * h).sqrt() / std::f32::consts::SQRT_2);
                let (cx, cy) = (x + cx.resolve(w), y + cy.resolve(h));
                (px - cx).powi(2) + (py - cy).powi(2) <= r * r
            }
            ClipPath::Ellipse { rx, ry, cx, cy } => {
                let (rx, ry) = (rx.resolve(w).max(0.01), ry.resolve(h).max(0.01));
                let (cx, cy) = (x + cx.resolve(w), y + cy.resolve(h));
                ((px - cx) / rx).powi(2) + ((py - cy) / ry).powi(2) <= 1.0
            }
            ClipPath::PageRect { x, y, w, h } => px >= *x && px <= x + w && py >= *y && py <= y + h,
            ClipPath::Polygon(points) | ClipPath::EvenOddPolygon(points) => {
                if points.len() < 3 {
                    return true;
                }
                let pts: Vec<(f32, f32)> = points
                    .iter()
                    .map(|(a, b)| (x + a.resolve(w), y + b.resolve(h)))
                    .collect();
                // Crossings to the right of the point: their count for the even-odd
                // rule, their directions summed for the nonzero rule.
                let (mut inside, mut winding) = (false, 0i32);
                let mut j = pts.len() - 1;
                for i in 0..pts.len() {
                    let (xi, yi) = pts[i];
                    let (xj, yj) = pts[j];
                    if (yi > py) != (yj > py) {
                        let x_at = xi + (py - yi) / (yj - yi) * (xj - xi);
                        if px < x_at {
                            inside = !inside;
                            winding += if yi > yj { 1 } else { -1 };
                        }
                    }
                    j = i;
                }
                if matches!(self, ClipPath::EvenOddPolygon(_)) {
                    inside
                } else {
                    winding != 0
                }
            }
        }
    }
}

/// One `filter` function.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum FilterFn {
    /// `blur()`: blur radius.
    Blur(f32),
    /// `brightness()`: 1.0 is unchanged.
    Brightness(f32),
    /// `contrast()`: 1.0 is unchanged.
    Contrast(f32),
    /// `grayscale()`: 0.0 is unchanged, 1.0 is fully grey.
    Grayscale(f32),
    /// `sepia()`: 0.0 is unchanged, 1.0 is fully sepia.
    Sepia(f32),
    /// `saturate()`: 1.0 is unchanged.
    Saturate(f32),
    /// `hue-rotate()`: the angle in degrees.
    HueRotate(f32),
    /// `invert()`: 0.0 is unchanged, 1.0 is fully inverted.
    Invert(f32),
    /// `opacity()`: 1.0 is unchanged.
    Opacity(f32),
    /// `drop-shadow()`.
    DropShadow(Shadow),
}
impl FilterFn {
    /// The result of this function on one straight-alpha RGBA pixel. `Blur` and `DropShadow` need neighbouring pixels and return the pixel unchanged.
    pub fn apply_pixel(&self, px: [u8; 4]) -> [u8; 4] {
        let [r, g, b, a] = px;
        let (r, g, b) = (f32::from(r), f32::from(g), f32::from(b));
        let clamp = |v: f32| v.round().clamp(0.0, 255.0) as u8;
        match *self {
            FilterFn::Brightness(f) => [clamp(r * f), clamp(g * f), clamp(b * f), a],
            FilterFn::Contrast(f) => [
                clamp((r - 127.5) * f + 127.5),
                clamp((g - 127.5) * f + 127.5),
                clamp((b - 127.5) * f + 127.5),
                a,
            ],
            FilterFn::Grayscale(f) => {
                let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                [
                    clamp(r + (lum - r) * f),
                    clamp(g + (lum - g) * f),
                    clamp(b + (lum - b) * f),
                    a,
                ]
            }
            FilterFn::Sepia(f) => {
                let (sr, sg, sb) = (
                    0.393 * r + 0.769 * g + 0.189 * b,
                    0.349 * r + 0.686 * g + 0.168 * b,
                    0.272 * r + 0.534 * g + 0.131 * b,
                );
                [
                    clamp(r + (sr - r) * f),
                    clamp(g + (sg - g) * f),
                    clamp(b + (sb - b) * f),
                    a,
                ]
            }
            FilterFn::Saturate(f) => {
                let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                [
                    clamp(lum + (r - lum) * f),
                    clamp(lum + (g - lum) * f),
                    clamp(lum + (b - lum) * f),
                    a,
                ]
            }
            FilterFn::HueRotate(deg) => {
                let rad = deg.to_radians();
                let (cos, sin) = (rad.cos(), rad.sin());
                let m = [
                    [
                        0.213 + cos * 0.787 - sin * 0.213,
                        0.715 - cos * 0.715 - sin * 0.715,
                        0.072 - cos * 0.072 + sin * 0.928,
                    ],
                    [
                        0.213 - cos * 0.213 + sin * 0.143,
                        0.715 + cos * 0.285 + sin * 0.140,
                        0.072 - cos * 0.072 - sin * 0.283,
                    ],
                    [
                        0.213 - cos * 0.213 - sin * 0.787,
                        0.715 - cos * 0.715 + sin * 0.715,
                        0.072 + cos * 0.928 + sin * 0.072,
                    ],
                ];
                [
                    clamp(m[0][0] * r + m[0][1] * g + m[0][2] * b),
                    clamp(m[1][0] * r + m[1][1] * g + m[1][2] * b),
                    clamp(m[2][0] * r + m[2][1] * g + m[2][2] * b),
                    a,
                ]
            }
            FilterFn::Invert(f) => [
                clamp(r + (255.0 - 2.0 * r) * f),
                clamp(g + (255.0 - 2.0 * g) * f),
                clamp(b + (255.0 - 2.0 * b) * f),
                a,
            ],
            FilterFn::Opacity(f) => [px[0], px[1], px[2], clamp(f32::from(a) * f)],
            FilterFn::Blur(_) | FilterFn::DropShadow(_) => px,
        }
    }
}

/// [`Item::paint_bounds`](crate::Item::paint_bounds) の中身。`glyph` は字の大きさと向き。
fn paint_bounds_of(
    base: Rect,
    glyph: Option<(f32, GlyphOrientation)>,
    effects: &DisplayEffects,
) -> Rect {
    // 装置の画素への丸めと、輪郭のぼかし。
    const ROUNDING: f32 = 4.0;
    let mut ink = base;
    if let Some((em, orientation)) = glyph {
        let (width, height) = (base.width.max(em), base.height.max(em));
        // 回した字は、まっすぐな字の範囲をマスごと回した範囲。
        let (x, y) = match orientation {
            GlyphOrientation::TurnedRight => (base.x + base.width - width, base.y),
            GlyphOrientation::TurnedLeft => (base.x, base.y + base.height - height),
            _ => (base.x, base.y),
        };
        ink = Rect::new(x - em, y - em, width + em * 2.0, height + em * 2.0);
    }
    let dropped = effects.filter.iter().filter_map(|filter| match filter {
        FilterFn::DropShadow(shadow) => Some(shadow),
        _ => None,
    });
    let mut reach = 0.0f32;
    for shadow in effects.shadow.iter().chain(dropped) {
        let offset = shadow.dx.abs().max(shadow.dy.abs());
        reach = reach.max(offset + 2.0 * (shadow.blur.abs() + shadow.spread.abs()));
    }
    for filter in &effects.filter {
        if let FilterFn::Blur(radius) = filter {
            reach = reach.max(2.0 * radius.abs());
        }
    }
    // 線は輪郭の外へ太さの半分だけ出る。角は丸いので、それより外へは出ない。
    let line = effects.stroke.map_or(0.0, |s| s.width.abs() / 2.0);
    let reach = reach + line + ROUNDING;
    let (left, top) = (ink.x - reach, ink.y - reach);
    let (right, bottom) = (ink.x + ink.width + reach, ink.y + ink.height + reach);
    let (mut x0, mut y0, mut x1, mut y1) = (left, top, right, bottom);
    if let Some(matrix) = effects.transform {
        // 変形は、要素の箱の左上を原点にした行列。
        let matrix = Transform::translate(base.x, base.y)
            .then(matrix)
            .then(Transform::translate(-base.x, -base.y));
        for (x, y) in [(left, top), (right, top), (left, bottom), (right, bottom)] {
            let Point { x, y } = matrix.apply((x, y));
            (x0, y0) = (x0.min(x - ROUNDING), y0.min(y - ROUNDING));
            (x1, y1) = (x1.max(x + ROUNDING), y1.max(y + ROUNDING));
        }
    }
    Rect::new(x0, y0, x1 - x0, y1 - y0)
}

impl DisplayItem {
    /// Move the item by (`dx`, `dy`) page units. [`Page::translate`] moves
    /// every item of a page, and its links, at once.
    pub fn translate(&mut self, dx: f32, dy: f32) {
        let effects = match self {
            DisplayItem::Glyph(g) => &mut g.effects,
            DisplayItem::Rect(r) => &mut r.effects,
            DisplayItem::Image(img) => &mut img.effects,
        };
        // A page-space clip rectangle belongs to the item and moves with it.
        move_page_clip(effects, 1.0, dx, dy);
        match self {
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

    pub(crate) fn z_index_mut(&mut self) -> &mut i32 {
        match self {
            DisplayItem::Glyph(g) => &mut g.z_index,
            DisplayItem::Rect(r) => &mut r.z_index,
            DisplayItem::Image(img) => &mut img.z_index,
        }
    }

    /// `z-index` stacking order of the item, used while a page is composed.
    pub(crate) fn z_index(&self) -> i32 {
        match self {
            DisplayItem::Glyph(g) => g.z_index,
            DisplayItem::Rect(r) => r.z_index,
            DisplayItem::Image(img) => img.z_index,
        }
    }

    /// The rectangle the item occupies: a glyph's cell, a rectangle's or an
    /// image's own rectangle.
    pub fn bounds(&self) -> Rect {
        match self {
            DisplayItem::Glyph(g) => g.cell(),
            DisplayItem::Rect(r) => r.rect,
            DisplayItem::Image(img) => img.rect,
        }
    }

    /// The rectangle, in page units, that drawing the item can change: its
    /// box, what a shadow or a blur spreads past it, and where a `transform`
    /// takes it. It is wider than what is drawn, never narrower, with one
    /// exception: for a glyph it takes the cell and one em on each side,
    /// without reading the font, and a font can hold a glyph that reaches
    /// farther. A few units are added for the rounding to device pixels at a
    /// drawing scale of 1 or more.
    pub fn paint_bounds(&self) -> Rect {
        let glyph = match self {
            DisplayItem::Glyph(g) => Some((g.font_size, g.orientation())),
            _ => None,
        };
        paint_bounds_of(self.bounds(), glyph, self.effects())
    }

    /// The decorations of the item (an empty set when it has none).
    pub fn effects(&self) -> &DisplayEffects {
        match self {
            DisplayItem::Glyph(g) => g.effects(),
            DisplayItem::Rect(r) => r.effects(),
            DisplayItem::Image(img) => img.effects(),
        }
    }
}

#[cfg(test)]
mod tests {
    const SERIF: &[u8] = include_bytes!("../tests/fonts/HayateTestSerif.ttf");

    fn test_engine() -> crate::Engine {
        let mut engine = crate::Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        engine.load_user_font_bytes(SERIF).unwrap();
        engine
    }

    /// 返すページは、行の配列に余りを持たない。
    #[test]
    fn the_lines_of_a_returned_page_take_no_spare_room() {
        let engine = test_engine();
        let html = "<p>あい</p>".repeat(40);
        let book = crate::Book::from_html(&html, "c").unwrap();
        let mut session = engine.session(book).unwrap();
        let settings = crate::LayoutSettings::default();
        let mut pages = session.layout(&settings).unwrap().pages;
        pages.push(
            session
                .layout_chapter_scroll(0, &settings, crate::ScrollMode::Flow)
                .unwrap()
                .page,
        );
        for page in &pages {
            assert_eq!(page.lines.capacity(), page.lines.len());
        }
    }

    /// 章の違うページを合わせた固定レイアウトの見開きは範囲が空だが、キャレットは章の側に出る。
    #[test]
    fn a_spread_keeps_the_chapter_of_each_line_and_has_a_caret_in_each() {
        let mut book = crate::Book::default();
        for i in 0..2 {
            let chapter = crate::book::ChapterPart {
                href: format!("c{i}.xhtml"),
                xhtml: "<html><body><p>あい</p></body></html>".to_string().into(),
                linear: true,
                ..Default::default()
            };
            book.chapters.push(chapter);
            book.fixed_layout_pages.push(crate::book::FixedLayoutPage {
                spine_index: i,
                chapter_index: Some(i),
                href: format!("c{i}.xhtml"),
                idref: None,
                linear: true,
                width: Some(600),
                height: Some(800),
                image: None,
                page_spread: None,
                text_map: None,
                has_more_than_image: false,
                reflowable: false,
                stretched: Default::default(),
            });
        }
        let spread = crate::fixed_layout::FixedSpread {
            placements: (0..2)
                .map(|page_index| crate::reading::PagePlacement {
                    page_index,
                    rect: Rect::new(600.0 * page_index as f32, 0.0, 600.0, 800.0),
                    side: crate::book::PageSpreadSide::Center,
                    scale: 1.0,
                })
                .collect(),
        };
        let page = test_engine()
            .session(book)
            .unwrap()
            .fixed_layout_spread_page_typeset(
                &spread,
                Size::new(1200.0, 800.0),
                &crate::LayoutSettings::default(),
            )
            .unwrap()
            .page;
        let chapters: Vec<usize> = page
            .lines()
            .iter()
            .map(|l| l.range().chapter_index())
            .collect();
        assert_eq!(chapters, [0, 1]);
        assert!(page.range().range().is_empty());
        for chapter in 0..2 {
            for offset in 0..3 {
                let at = BookPosition::new(chapter, CharOffset::new(offset));
                let caret = page.caret_rect(at).expect("キャレット");
                assert_eq!(caret.x >= 600.0, chapter == 1, "{chapter} {offset}");
            }
        }
    }

    /// 1 つの式を折ると、続く行の範囲が重なる。重なる位置は先の行にする。
    #[test]
    fn a_position_on_two_lines_belongs_to_the_first() {
        let line = |y: f32, start: u32, end: u32| LineBox {
            rect: Rect::new(0.0, y, 100.0, 10.0),
            text: Rect::new(0.0, y, 100.0, 10.0),
            chapter: 0,
            start,
            end,
            flags: 0,
        };
        let mut page = Page::new((100.0, 100.0));
        page.lines = vec![line(0.0, 0, 8), line(10.0, 4, 12)];
        let of = |offset| {
            page.line_of(BookPosition::new(0, CharOffset::new(offset)))
                .map(|l| l.rect().y)
        };
        assert_eq!(of(3), Some(0.0));
        assert_eq!(of(4), Some(0.0));
        assert_eq!(of(7), Some(0.0));
        assert_eq!(of(8), Some(10.0));
    }

    use super::*;

    /// `polygon()` は CSS の既定の nonzero で塗り、`evenodd` の指定があれば従う。
    #[test]
    fn a_polygon_follows_its_fill_rule() {
        // 中央が 2 回巻く五芒星。
        let px = |value| ClipCoord {
            value,
            percent: false,
        };
        let star: Vec<(ClipCoord, ClipCoord)> = [
            (50.0, 0.0),
            (79.0, 90.0),
            (2.0, 35.0),
            (98.0, 35.0),
            (21.0, 90.0),
        ]
        .into_iter()
        .map(|(x, y)| (px(x), px(y)))
        .collect();
        let inside = |clip: ClipPath| {
            clip.contains(Rect::new(0.0, 0.0, 100.0, 100.0), Point::new(50.0, 50.0))
        };
        assert!(inside(ClipPath::Polygon(star.clone())));
        assert!(!inside(ClipPath::EvenOddPolygon(star)));
    }

    /// The display list is the dominant allocation of a laid-out
    /// book (one item per glyph), so its element size is pinned:
    /// decorations live behind `effects`, not inline.
    #[test]
    fn display_item_stays_small() {
        assert_eq!(std::mem::size_of::<GlyphPlacement>(), 64);
        assert!(std::mem::size_of::<RectPlacement>() <= 64);
        assert!(std::mem::size_of::<ImagePlacement>() <= 64);
        assert!(std::mem::size_of::<DisplayItem>() <= 72);
    }

    fn image(x: f32, y: f32, z_index: i32, tag: u8) -> ImagePlacement {
        let pixels = Arc::new(DecodedImage::new(1, 1, vec![tag; 4]).expect("1x1"));
        let handle = ImageHandle::rasterized(ImageId::of_bytes(&[tag]), pixels, None);
        ImagePlacement {
            rect: Rect {
                x,
                y,
                width: 20.0,
                height: 20.0,
            },
            intrinsic_width: 1,
            intrinsic_height: 1,
            image: handle,
            meta: None,
            corner_radius: 0.0,
            effects: None,
            z_index,
        }
    }

    fn link(x: f32, y: f32, href: &str) -> LinkArea {
        LinkArea {
            glyphs: 0..0,
            z_index: 0,
            rect: Rect {
                x,
                y,
                width: 20.0,
                height: 20.0,
            },
            target: LinkTarget::External { href: href.into() },
        }
    }

    /// 画像の `transform` の移動の長さも、ページの倍率で大きくなる。形は変わらない。
    #[test]
    fn scaling_a_page_scales_the_move_of_an_image_transform() {
        let mut placed = image(10.0, 20.0, 0, 1);
        placed.effects = Some(Arc::new(DisplayEffects {
            transform: Some(Transform([0.0, 1.0, -1.0, 0.0, 30.0, -4.0])),
            ..Default::default()
        }));
        let mut page = Page::new((100.0, 100.0));
        *page.items = vec![DisplayItem::Image(placed)];
        page.scale_translate(2.0, 5.0, 7.0);
        assert_eq!(
            page.items[0].effects().transform,
            Some(Transform([0.0, 1.0, -1.0, 0.0, 60.0, -8.0]))
        );
    }

    /// その場の書き換えでは、項目の数と順、リンク、本文の範囲が変わらない。
    #[test]
    fn changing_items_in_place_keeps_their_number_and_order() {
        let mut page = Page::new((100.0, 100.0));
        *page.items = vec![
            DisplayItem::Image(image(0.0, 0.0, 0, 1)),
            DisplayItem::Rect(RectPlacement::new(
                Rect::new(1.0, 2.0, 3.0, 4.0),
                Color::rgb(0, 0, 0),
            )),
        ];
        page.links = vec![link(0.0, 0.0, "a")];
        page.for_each_item_mut(|item| match item {
            ItemMut::Rect(rect) => *rect = rect.clone().with_color(Color::rgb(9, 8, 7)),
            ItemMut::Image(image) => *image = image.clone().with_corner_radius(5.0),
            ItemMut::Glyph(_) => unreachable!("the page has no glyph"),
        });
        page.set_background(Some(Color::rgb(1, 2, 3)));
        let DisplayItem::Image(first) = &page.items[0] else {
            panic!("the image moved");
        };
        let DisplayItem::Rect(second) = &page.items[1] else {
            panic!("the rectangle moved");
        };
        assert_eq!(first.corner_radius(), 5.0);
        assert_eq!(second.color(), Color::rgb(9, 8, 7));
        assert_eq!(page.items.len(), 2);
        assert_eq!(page.links.len(), 1);
        assert_eq!(page.background(), Some(Color::rgb(1, 2, 3)));
    }

    /// 画素の数とバッファの長さが合わなければ作らない。掛け算があふれる大きさも同じ。
    #[test]
    fn decoded_images_need_a_buffer_of_the_right_length() {
        for (width, height, len) in [(2, 2, 15), (2, 2, 17), (u32::MAX, u32::MAX, 0)] {
            let error = DecodedImage::new(width, height, vec![0; len]).unwrap_err();
            assert_eq!(error.kind(), crate::ErrorKind::InvalidInput);
        }
        assert!(DecodedImage::new(0, 0, Vec::new()).is_ok());
    }

    /// リンクの矩形の中だけに当たり、重なる所は後に足したものに当たる。
    #[test]
    fn a_point_on_overlapping_links_hits_the_later_one() {
        let mut page = Page::new((100.0, 100.0));
        page.links = vec![link(0.0, 0.0, "a"), link(10.0, 10.0, "b")];
        let href = |x, y| page.link_at_point((x, y)).map(|l| l.target.href());
        assert_eq!(href(0.0, 0.0), Some("a"));
        assert_eq!(href(15.0, 15.0), Some("b"));
        assert_eq!(href(29.9, 29.9), Some("b"));
        // 右と下の辺は含まない。
        assert_eq!(href(30.0, 15.0), None);
        assert_eq!(href(15.0, 30.0), None);
        assert_eq!(href(50.0, 50.0), None);
    }

    /// 重なる画像では、`items` の後ろ（上に描かれるもの）に当たる。
    #[test]
    fn a_point_on_overlapping_images_hits_the_one_painted_on_top() {
        let mut page = Page::new((100.0, 100.0));
        *page.items = vec![
            DisplayItem::Image(image(0.0, 0.0, 0, 1)),
            DisplayItem::Image(image(10.0, 10.0, 0, 2)),
        ];
        let id = |p: &Page, x, y| p.image_at_point((x, y)).map(|i| i.image.id());
        let (below, above) = (ImageId::of_bytes(&[1]), ImageId::of_bytes(&[2]));
        assert_eq!(id(&page, 15.0, 15.0), Some(above));
        assert_eq!(id(&page, 5.0, 5.0), Some(below));
        assert_eq!(id(&page, 25.0, 25.0), Some(above));
        assert_eq!(id(&page, 50.0, 50.0), None);
    }

    /// 描く順は `z_index` の小さい順で、同じ値は組んだ順のまま。
    #[test]
    fn sorting_by_paint_order_is_stable() {
        let mut page = Page::new((100.0, 100.0));
        let order = [(0.0, 2), (1.0, 0), (2.0, 2), (3.0, -1), (4.0, 0)];
        page.items = order
            .iter()
            .map(|&(x, z)| DisplayItem::Image(image(x, 0.0, z, 9)))
            .collect::<Vec<_>>()
            .into();
        page.sort_by_paint_order();
        let xs: Vec<f32> = page.items.iter().map(|i| i.bounds().x).collect();
        assert_eq!(xs, vec![3.0, 1.0, 4.0, 0.0, 2.0]);
        // もう並んでいれば何も動かさない。
        page.sort_by_paint_order();
        assert_eq!(
            page.items.iter().map(|i| i.bounds().x).collect::<Vec<_>>(),
            xs
        );
    }
}

#[cfg(test)]
mod rect_tests {
    use super::{Point, Rect};

    #[test]
    fn a_rectangle_answers_about_its_edges_and_neighbours() {
        let a = Rect::new(10.0, 20.0, 30.0, 40.0);
        assert_eq!((a.right(), a.bottom()), (40.0, 60.0));
        assert_eq!(a.center(), Point { x: 25.0, y: 40.0 });
        assert!(a.contains((10.0, 20.0)) && !a.contains((40.0, 20.0)) && !a.contains((10.0, 60.0)));
        assert!(a.intersects(Rect::new(39.0, 59.0, 5.0, 5.0)));
        assert!(!a.intersects(Rect::new(40.0, 20.0, 5.0, 5.0)));
        assert_eq!(
            a.union(Rect::new(0.0, 0.0, 5.0, 5.0)),
            Rect::new(0.0, 0.0, 40.0, 60.0)
        );
        let empty = Rect::new(500.0, 500.0, 0.0, 10.0);
        assert!(empty.is_empty());
        assert_eq!(a.union(empty), a);
        assert_eq!(empty.union(a), a);
    }

    #[test]
    fn a_point_is_taken_as_a_pair_or_a_point() {
        let rect = Rect::new(0.0, 0.0, 10.0, 10.0);
        assert!(rect.contains((5.0, 5.0)));
        assert!(rect.contains(rect.center()));
        assert!(!rect.contains(Point { x: 10.0, y: 5.0 }));
    }

    #[test]
    fn the_shared_area_and_the_size_of_a_rectangle() {
        let rect = Rect::new(0.0, 0.0, 10.0, 8.0);
        assert_eq!(
            rect.intersection(Rect::new(4.0, -2.0, 10.0, 5.0)),
            Some(Rect::new(4.0, 0.0, 6.0, 3.0))
        );
        // 辺が触れるだけ、または空の四角とは、重ならない。
        assert_eq!(rect.intersection(Rect::new(10.0, 0.0, 5.0, 5.0)), None);
        assert_eq!(rect.intersection(Rect::new(1.0, 1.0, 0.0, 5.0)), None);
        assert_eq!(rect.size(), crate::display::Size::new(10.0, 8.0));
    }
}
