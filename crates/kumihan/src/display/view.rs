//! ページの項目を外へ見せる形。中の持ち方（字形 1 つが 1 要素の列）はここで隠し、隣り合う
//! 同じ見た目の字形はまとめて返す。どれも確保しない。

use super::packed::{Cursor, Found, Packed, PackedGlyph};
use super::{group, Layer, NO_EFFECTS};
use super::{paint_bounds_of, GlyphOrientation, ImagePlacement, RectMark, RectPlacement};
use super::{union_rect, DisplayEffects, DisplayItem, GlyphPlacement, GlyphRole, Rect};
use crate::{Color, FontId, FontWeight, GlyphFlags, Point, TextRange, Transform};
use std::ops::Range;
use std::sync::Arc;

/// One drawable element of a page, as [`Page::items`](crate::Page::items)
/// gives them.
///
/// How a page stores its items is not part of the API: there is no type for
/// one stored item or for a stored glyph to name.
///
/// ```compile_fail,E0432
/// use hayate_kumihan::DisplayItem;
/// ```
///
/// ```compile_fail,E0432
/// use hayate_kumihan::GlyphPlacement;
/// ```
///
/// ```compile_fail,E0603
/// use hayate_kumihan::display::DisplayItem;
/// ```
///
/// ```compile_fail,E0603
/// use hayate_kumihan::display::GlyphPlacement;
/// ```
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum Item<'a> {
    /// Glyphs drawn one after another that share the font, size, weight,
    /// flags, colour and effects.
    Glyphs(GlyphRun<'a>),
    /// A filled rectangle (a background, a border, a rule).
    Rect(RectView<'a>),
    /// A raster image.
    Image(&'a ImagePlacement),
    /// The items from here to the matching [`Item::PopLayer`] are drawn
    /// together and then put on the page with the effects of the layer.
    ///
    /// Read backwards, a layer gives its [`Item::PopLayer`] first and its
    /// `PushLayer` after the items in it.
    PushLayer(Layer<'a>),
    /// The end of the innermost open layer.
    PopLayer,
}

/// A filled rectangle of a page, as [`Item::Rect`] gives it: it reads the
/// rectangle and cannot change it (see
/// [`Page::for_each_item_mut`](crate::Page::for_each_item_mut) for that).
#[derive(Clone, Copy)]
pub struct RectView<'a> {
    // 詰めたページは矩形と書式を別に持つので、欄を写して持つ。
    rect: Rect,
    color: Color,
    corner_radii: [f32; 4],
    effects: &'a Option<Arc<DisplayEffects>>,
    z_index: i32,
    mark: RectMark,
}

// 項目の矩形と同じ書き方にする。
impl std::fmt::Debug for RectView<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RectView")
            .field("rect", &self.placement())
            .finish()
    }
}

impl<'a> RectView<'a> {
    pub(crate) fn new(rect: &'a RectPlacement) -> Self {
        Self::from_parts(
            rect.rect,
            rect.color,
            rect.corner_radii,
            &rect.effects,
            rect.z_index,
            rect.mark,
        )
    }

    pub(super) fn from_parts(
        rect: Rect,
        color: Color,
        corner_radii: [f32; 4],
        effects: &'a Option<Arc<DisplayEffects>>,
        z_index: i32,
        mark: RectMark,
    ) -> Self {
        Self {
            rect,
            color,
            corner_radii,
            effects,
            z_index,
            mark,
        }
    }

    /// `apply_highlights` と `insert_behind_text` が足した矩形か。
    pub(super) fn is_added(&self) -> bool {
        matches!(self.mark, RectMark::Added)
    }

    // 持っている値のままの項目。
    pub(super) fn placement(&self) -> RectPlacement {
        RectPlacement {
            rect: self.rect,
            color: self.color,
            corner_radii: self.corner_radii,
            effects: self.effects.clone(),
            z_index: self.z_index,
            mark: self.mark,
        }
    }

    /// The rectangle on the page.
    pub fn rect(&self) -> Rect {
        self.rect
    }

    /// The fill color, RGBA 0..=255 per channel.
    pub fn color(&self) -> Color {
        self.color
    }

    /// Radius of each corner in page units, as
    /// [`RectPlacement::corner_radii`] describes it.
    pub fn corner_radii(&self) -> [f32; 4] {
        self.corner_radii
    }

    /// The decorations of the rectangle (an empty set when it has none).
    pub fn effects(&self) -> &'a DisplayEffects {
        self.effects.as_deref().unwrap_or(&NO_EFFECTS)
    }

    /// What drawing the rectangle can change, as [`Item::paint_bounds`].
    pub fn paint_bounds(&self) -> Rect {
        paint_bounds_of(self.rect, None, self.effects())
    }

    /// A rectangle of its own with the same place, color, corners and
    /// decorations, to change it or to add it to a page with
    /// [`Page::push_rect`](crate::Page::push_rect). It is a rectangle like one
    /// made with [`RectPlacement::new`]: a copy of a highlight is not one, and
    /// [`Page::clear_highlights`](crate::Page::clear_highlights) leaves it.
    pub fn to_placement(&self) -> RectPlacement {
        let mut rect = self.placement();
        rect.z_index = 0;
        rect.mark = RectMark::Plain;
        rect
    }
}

impl<'a> Item<'a> {
    /// The rectangle the item occupies: the cells of the glyphs, or the
    /// rectangle of a rectangle or an image. For [`Item::PushLayer`] it is
    /// [`Layer::bounds`], and for [`Item::PopLayer`] it is empty.
    pub fn bounds(&self) -> Rect {
        match self {
            Item::Glyphs(run) => run.bounds(),
            Item::Rect(rect) => rect.rect(),
            Item::Image(image) => image.rect(),
            Item::PushLayer(layer) => layer.bounds(),
            Item::PopLayer => Rect::new(0.0, 0.0, 0.0, 0.0),
        }
    }

    /// The rectangle, in page units, that drawing the item can change: its
    /// box, what a shadow or a blur spreads past it, and where a `transform`
    /// takes it. See [`Glyph::paint_bounds`] for what is taken for a glyph.
    pub fn paint_bounds(&self) -> Rect {
        match self {
            Item::Glyphs(run) => run.paint_bounds(),
            Item::Rect(rect) => rect.paint_bounds(),
            Item::Image(image) => paint_bounds_of(image.rect(), None, image.effects()),
            Item::PushLayer(layer) => layer.bounds(),
            Item::PopLayer => Rect::new(0.0, 0.0, 0.0, 0.0),
        }
    }

    /// The decorations of the item (an empty set when it has none). The
    /// effects of a layer are not these, and are of another type: see
    /// [`Layer::effects`].
    pub fn effects(&self) -> &'a DisplayEffects {
        match *self {
            Item::Glyphs(run) => run.effects(),
            Item::Rect(rect) => rect.effects(),
            Item::Image(image) => image.effects(),
            Item::PushLayer(_) | Item::PopLayer => &NO_EFFECTS,
        }
    }
}

/// Glyphs that follow one another in painting order and share the font, the
/// size, the weight, the flags, the colour and the effects.
///
/// Where one run ends and the next begins is not fixed: glyphs that share all
/// of these may still come in several runs, so the number of runs does not
/// count anything.
#[derive(Clone, Copy)]
pub struct GlyphRun<'a> {
    glyphs: Run<'a>,
}

// 並びの字の持ち方。どちらも空でない。
#[derive(Clone, Copy)]
enum Run<'a> {
    // 全部が `DisplayItem::Glyph`。
    Open(&'a [DisplayItem]),
    // 字の番号 `first` から `len` 個。`cursor` は `first` の近くの印。
    Packed {
        packed: &'a Packed,
        first: u32,
        len: u32,
        cursor: Cursor,
    },
}

#[derive(Clone)]
enum RunGlyphs<'a> {
    Open(std::slice::Iter<'a, DisplayItem>),
    // `front..back` の字の番号。`ahead` と `behind` は両端の近くの印。
    Packed {
        packed: &'a Packed,
        front: u32,
        back: u32,
        ahead: Cursor,
        behind: Cursor,
    },
}

impl<'a> Iterator for RunGlyphs<'a> {
    type Item = Glyph<'a>;

    #[inline]
    fn next(&mut self) -> Option<Glyph<'a>> {
        match self {
            RunGlyphs::Open(items) => items.next().map(|item| Glyph::new(glyph_of(item))),
            RunGlyphs::Packed {
                packed,
                front,
                back,
                ahead,
                ..
            } => {
                if front == back {
                    return None;
                }
                let glyph = Glyph::from_value(packed.glyph(*front, ahead));
                *front += 1;
                Some(glyph)
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = match self {
            RunGlyphs::Open(items) => items.len(),
            RunGlyphs::Packed { front, back, .. } => (back - front) as usize,
        };
        (len, Some(len))
    }
}

impl<'a> DoubleEndedIterator for RunGlyphs<'a> {
    #[inline]
    fn next_back(&mut self) -> Option<Glyph<'a>> {
        match self {
            RunGlyphs::Open(items) => items.next_back().map(|item| Glyph::new(glyph_of(item))),
            RunGlyphs::Packed {
                packed,
                front,
                back,
                behind,
                ..
            } => {
                if front == back {
                    return None;
                }
                *back -= 1;
                Some(Glyph::from_value(packed.glyph(*back, behind)))
            }
        }
    }
}

impl ExactSizeIterator for RunGlyphs<'_> {}

impl<'a> GlyphRun<'a> {
    fn first(&self) -> Glyph<'a> {
        match self.glyphs {
            Run::Open(items) => Glyph::new(glyph_of(&items[0])),
            Run::Packed {
                packed,
                first,
                mut cursor,
                ..
            } => Glyph::from_value(packed.glyph(first, &mut cursor)),
        }
    }

    /// The font of the glyphs. Their glyph indices are [`Glyph::glyph_id`].
    pub fn font(&self) -> FontId {
        self.first().font()
    }

    /// Font size in page units.
    pub fn font_size(&self) -> f32 {
        self.first().font_size()
    }

    /// The weight to draw with (the `wght` axis of a variable font).
    pub fn weight(&self) -> FontWeight {
        self.first().weight()
    }

    /// Flags that change how the glyphs are drawn.
    pub fn flags(&self) -> GlyphFlags {
        self.first().flags()
    }

    /// Text color, RGBA 0..=255 per channel.
    pub fn color(&self) -> Color {
        self.first().color()
    }

    /// The decorations of the glyphs (an empty set when they have none).
    pub fn effects(&self) -> &'a DisplayEffects {
        self.first().effects()
    }

    /// The glyphs, in painting order. There is at least one.
    pub fn glyphs(
        &self,
    ) -> impl DoubleEndedIterator<Item = Glyph<'a>> + ExactSizeIterator + Clone + 'a {
        match self.glyphs {
            Run::Open(items) => RunGlyphs::Open(items.iter()),
            Run::Packed {
                packed,
                first,
                len,
                cursor,
            } => RunGlyphs::Packed {
                packed,
                front: first,
                back: first + len,
                ahead: cursor,
                behind: cursor,
            },
        }
    }

    /// The smallest rectangle around the cells of the glyphs.
    pub fn bounds(&self) -> Rect {
        self.glyphs()
            .map(|glyph| glyph.cell())
            .reduce(union_rect)
            .unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0))
    }

    /// The smallest rectangle around [`Glyph::paint_bounds`] of the glyphs.
    pub fn paint_bounds(&self) -> Rect {
        self.glyphs()
            .map(|glyph| glyph.paint_bounds())
            .reduce(union_rect)
            .unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0))
    }
}

impl std::fmt::Debug for GlyphRun<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.glyphs()).finish()
    }
}

/// 列の `Glyph` を取り出す。並びは字形の項目だけで作るので、ほかの項目は来ない。
fn glyph_of(item: &DisplayItem) -> &GlyphPlacement {
    match item {
        DisplayItem::Glyph(glyph) => glyph,
        _ => unreachable!("a run holds glyphs only"),
    }
}

/// One glyph on a page: one character of text, a ruby character, a marker.
///
/// It holds the values of one glyph as read from the page and borrows its
/// decorations, so making and copying it allocates nothing. The values that a
/// [`GlyphRun`] shares can be read from each glyph too.
#[derive(Clone, Copy)]
pub struct Glyph<'a> {
    // ページの持ち方に依らないように、値の写しで持つ（飾りはページから借りる）。
    // 描く側がずらすのは写しの位置で、ページの中身は変わらない。
    glyph: GlyphPlacement<Option<&'a Arc<DisplayEffects>>>,
}

impl<'a> Glyph<'a> {
    pub(crate) fn new(glyph: &'a GlyphPlacement) -> Self {
        Self {
            glyph: glyph.borrowed(),
        }
    }

    pub(super) fn from_value(glyph: PackedGlyph<'a>) -> Self {
        Self { glyph }
    }

    pub(crate) fn placement(&self) -> &GlyphPlacement<Option<&'a Arc<DisplayEffects>>> {
        &self.glyph
    }

    /// This glyph moved by (`dx`, `dy`) page units, for drawing it somewhere
    /// else: a renderer that draws a part of a page, or a layer of its own,
    /// takes the corner of that part off here. [`Glyph::cell`],
    /// [`Glyph::image_position`], [`Glyph::outline_transform`],
    /// [`Glyph::paint_transform`] and [`Glyph::paint_bounds`] follow. The page
    /// is not changed, and neither are the [effects](Glyph::effects): a clip
    /// given in page coordinates ([`ClipPath::PageRect`](crate::ClipPath)) is
    /// for the renderer to move. A rectangle is moved with
    /// [`RectPlacement::with_rect`] on [`RectView::to_placement`], and an
    /// image with [`ImagePlacement::with_rect`] on a copy.
    #[must_use]
    pub fn translated(mut self, dx: f32, dy: f32) -> Self {
        self.glyph.x += dx;
        self.glyph.y += dy;
        self
    }

    /// The font of the glyph. Its glyph index is [`Glyph::glyph_id`].
    pub fn font(&self) -> FontId {
        self.glyph.font()
    }

    /// Index of the glyph in its font. It means something only together with
    /// [`Glyph::font`].
    pub fn glyph_id(&self) -> u16 {
        self.glyph.glyph_id()
    }

    /// Font size in page units.
    pub fn font_size(&self) -> f32 {
        self.glyph.font_size()
    }

    /// The weight to draw with (the `wght` axis of a variable font).
    pub fn weight(&self) -> FontWeight {
        self.glyph.weight()
    }

    /// Flags that change how the glyph is drawn (synthetic italic, hinting
    /// off, and so on).
    pub fn flags(&self) -> GlyphFlags {
        self.glyph.flags()
    }

    /// Text color, RGBA 0..=255 per channel.
    pub fn color(&self) -> Color {
        self.glyph.color()
    }

    /// The decorations of the glyph (an empty set when it has none).
    pub fn effects(&self) -> &'a DisplayEffects {
        self.glyph.page_effects()
    }

    /// The glyph's cell: the box that selection, hit-testing and underlines
    /// use. For a glyph taller or wider than its cell, the cell is still the
    /// box the layout gave it.
    pub fn cell(&self) -> Rect {
        self.glyph.cell()
    }

    /// How far, right and down in page units, shaping moved the glyph from
    /// where its cell would put it (a mark onto its base, the halved space of
    /// punctuation). [`Glyph::image_position`] and
    /// [`Glyph::outline_transform`] have it in them already; for a turned
    /// glyph it turns with the cell.
    pub fn offset(&self) -> Point {
        self.glyph.offset()
    }

    /// How the glyph sits in its cell.
    pub fn orientation(&self) -> GlyphOrientation {
        self.glyph.orientation()
    }

    /// What the glyph is in the text: base text or an annotation.
    pub fn role(&self) -> GlyphRole {
        self.glyph.role()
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
    pub fn text_range(&self) -> TextRange {
        self.glyph.text_range()
    }

    /// The source character, kept for debugging and text extraction.
    pub fn source_char(&self) -> char {
        self.glyph.source_char()
    }

    /// Where to put the top-left corner of the glyph's image (from
    /// [`crate::Fonts::glyph_image`]) on the page, in device pixels.
    ///
    /// The image remembers the scale it was drawn at, and the point is the
    /// glyph's place on the page multiplied by that scale, so the image and the
    /// point always agree and a scale cannot be passed twice or mixed up. The
    /// other rules below hold in page units and carry over to device pixels
    /// unchanged. To find the glyph again from a point in device pixels (a
    /// click), divide the point by the scale first.
    ///
    /// An upright glyph's baseline lies `0.88` of the font size below the top
    /// of its cell, and the image sits `left` right of the cell's left edge.
    /// A turned glyph ([`GlyphOrientation::TurnedRight`] and
    /// [`GlyphOrientation::TurnedLeft`]) is placed as an upright one in a cell
    /// of the swapped size and then turned with the cell, the offset included.
    ///
    /// A sideways glyph is turned 90 degrees clockwise about its baseline:
    /// the em box (a square of the font size) is centred across the cell's
    /// width, so the baseline lies `0.88` of the font size left of the box's
    /// right edge and every glyph of a run shares it whatever its image size;
    /// along the line the image is centred in the cell's height (a full-width
    /// bracket instead keeps its side bearing, as a mark without an advance
    /// does). The point
    /// returned for a sideways or turned glyph is the top-left corner of the
    /// image after it has been turned.
    ///
    /// Some marks of vertical text, such as dashes, leaders and rule lines
    /// that are turned to run along the column, have their ink centred across
    /// the column instead of placed by the baseline. [`Glyph::flags`]
    /// does not tell these glyphs apart, so a renderer of its own must take
    /// the position from this method.
    pub fn image_position(&self, image: &crate::GlyphImage) -> Point {
        self.glyph
            .image_position_at(self.glyph.x, self.glyph.y, image)
    }

    /// Where the outline of the glyph (from [`crate::Fonts::glyph_outline`])
    /// goes on the page: the transform from the outline's coordinates (ems) to
    /// page units. It scales the outline to the font size of the glyph, places
    /// the baseline and turns a sideways glyph as
    /// [`Glyph::image_position`] does for the image. The item's own
    /// [effects](Glyph::effects), such as a CSS `transform`, apply on
    /// top of it.
    pub fn outline_transform(&self, outline: &crate::GlyphOutline) -> Transform {
        self.glyph
            .em_transform_at(self.glyph.x, self.glyph.y, outline.bounds())
    }

    /// Where the steps of the glyph (from [`crate::Fonts::glyph_paint`]) go on
    /// the page: the transform from their coordinates (ems) to page units. It
    /// places them as [`Glyph::outline_transform`] places an outline.
    pub fn paint_transform(&self, paint: &crate::GlyphPaint) -> Transform {
        self.glyph
            .em_transform_at(self.glyph.x, self.glyph.y, paint.bounds())
    }

    /// The rectangle, in page units, that drawing the glyph can change: its
    /// cell, what a shadow or a blur spreads past it, and where a `transform`
    /// takes it. It is wider than what is drawn, never narrower, with one
    /// exception: it takes the cell and one em on each side, without reading
    /// the font, and a font can hold a glyph that reaches farther; to allow for
    /// those, see [`Fonts::font_bounds`](crate::Fonts::font_bounds). A few
    /// units are added for the rounding to device pixels at a drawing scale of
    /// 1 or more.
    pub fn paint_bounds(&self) -> Rect {
        paint_bounds_of(
            self.cell(),
            Some((self.glyph.font_size(), self.glyph.orientation())),
            self.effects(),
        )
    }
}

impl std::fmt::Debug for Glyph<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.glyph.fmt(f)
    }
}

/// 同じ並びに入れる字形か。
fn same_style(a: &GlyphPlacement, b: &GlyphPlacement) -> bool {
    let same_effects = match (&a.effects, &b.effects) {
        (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    };
    same_effects
        && a.font_id == b.font_id
        && a.font_size.to_bits() == b.font_size.to_bits()
        && a.weight == b.weight
        && a.flags() == b.flags()
        && a.color == b.color
}

/// The items of a page in painting order; see [`Page::items`](crate::Page::items).
#[derive(Clone)]
pub struct Items<'a> {
    state: State<'a>,
}

#[derive(Clone)]
enum State<'a> {
    // まとまりの無いページ。歩きながら数える（確保しない）。
    Flat(Flat<'a>),
    // まとまりのあるページは、先に並べておく。
    Listed(std::vec::IntoIter<Item<'a>>),
}

impl<'a> Items<'a> {
    pub(super) fn new(source: Source<'a>, groups: &'a group::Groups, within: Option<Rect>) -> Self {
        match groups {
            None => Self {
                state: State::Flat(source.flat(0..source.len(), within)),
            },
            Some(groups) => Self {
                state: State::Listed(group::listed(source, groups, within).into_iter()),
            },
        }
    }
}

/// 並びにまとめない項目 1 つ。
pub(super) enum Entry<'a> {
    Glyph(PackedGlyph<'a>),
    Rect(RectView<'a>),
    Image(&'a ImagePlacement),
}

impl Entry<'_> {
    pub(super) fn z_index(&self) -> i32 {
        match self {
            Entry::Glyph(glyph) => glyph.z_index,
            Entry::Rect(rect) => rect.z_index,
            Entry::Image(image) => image.z_index,
        }
    }
}

/// 項目の持ち方。どちらも項目の番号で読む。
#[derive(Clone, Copy)]
pub(super) enum Source<'a> {
    Open(&'a [DisplayItem]),
    Packed(&'a Packed),
}

impl<'a> Source<'a> {
    pub(super) fn len(self) -> usize {
        match self {
            Source::Open(items) => items.len(),
            Source::Packed(packed) => packed.len(),
        }
    }

    /// 項目を 1 つずつ、描く順に。まとまりは考えない。どちらの端からも読める。
    pub(super) fn entries(self) -> Entries<'a> {
        Entries {
            source: self,
            front: 0,
            back: self.len(),
            ahead: Cursor::default(),
            behind: Cursor::default(),
        }
    }

    /// 項目の番号 `at`（項目の数より小さい）の項目。`cursor` は前に読んだ所の印
    /// （どれでもよいが、近いほど速い）。
    pub(super) fn entry(self, at: usize, cursor: &mut Cursor) -> Entry<'a> {
        match self {
            Source::Open(items) => match &items[at] {
                DisplayItem::Glyph(glyph) => Entry::Glyph(glyph.borrowed()),
                DisplayItem::Rect(rect) => Entry::Rect(RectView::new(rect)),
                DisplayItem::Image(image) => Entry::Image(image),
            },
            Source::Packed(packed) => match packed.find(at as u32, cursor) {
                Found::Glyph(number) => Entry::Glyph(packed.glyph(number, cursor)),
                Found::Rect(rect) => Entry::Rect(rect),
                Found::Image(image) => Entry::Image(image),
            },
        }
    }

    /// 画像を描く順に。詰めた形では、字と矩形を読まない。
    pub(super) fn images(self) -> impl DoubleEndedIterator<Item = &'a ImagePlacement> {
        let (open, packed) = match self {
            Source::Open(items) => (Some(items), None),
            Source::Packed(packed) => (None, Some(packed)),
        };
        open.into_iter()
            .flatten()
            .filter_map(|item| match item {
                DisplayItem::Image(image) => Some(image),
                _ => None,
            })
            .chain(packed.into_iter().flat_map(Packed::images))
    }

    /// 矩形の飾りのどれかが `test` を満たすか。詰めた形では、矩形の書式だけを読む。
    pub(super) fn any_rect_effects(self, test: impl Fn(&DisplayEffects) -> bool) -> bool {
        match self {
            Source::Open(items) => items.iter().any(|item| {
                matches!(item, DisplayItem::Rect(r) if r.effects.as_deref().is_some_and(&test))
            }),
            Source::Packed(packed) => packed.rect_effects().any(test),
        }
    }

    /// どの項目の `z_index` も `test` を満たすか。詰めた形では、書式と画像だけを読む。
    pub(super) fn all_z_indices(self, test: impl Fn(i32) -> bool) -> bool {
        match self {
            Source::Open(items) => items.iter().all(|item| test(item.z_index())),
            Source::Packed(packed) => packed.z_indices().all(test),
        }
    }

    /// 項目の `z_index` から出した `key` が、項目の順に下がらないか。
    pub(super) fn is_sorted_by_z<K: PartialOrd>(self, key: impl Fn(i32) -> K) -> bool {
        match self {
            Source::Open(items) => items
                .windows(2)
                .all(|w| key(w[0].z_index()) <= key(w[1].z_index())),
            Source::Packed(_) => self.entries().map(|item| key(item.z_index())).is_sorted(),
        }
    }

    // まとまりを考えない歩き方。`range` は項目の数の中。
    pub(super) fn flat(self, range: Range<usize>, within: Option<Rect>) -> Flat<'a> {
        match self {
            Source::Open(items) => Flat::Open {
                rest: &items[range],
                within,
            },
            Source::Packed(packed) => Flat::Packed {
                packed,
                from: range.start as u32,
                to: range.end as u32,
                within,
                ahead: Cursor::default(),
                behind: Cursor::default(),
            },
        }
    }

    // 項目ごとの描きうる範囲を順に合わせた物。範囲の外の番号は読まない。項目ごとに
    // 合わせるので、どちらの持ち方でも丸めまで同じになる。
    pub(super) fn paint_bounds(self, range: Range<usize>) -> Option<Rect> {
        let end = range.end.min(self.len());
        let range = range.start.min(end)..end;
        match self {
            Source::Open(items) => items[range]
                .iter()
                .map(DisplayItem::paint_bounds)
                .reduce(union_rect),
            Source::Packed(packed) => {
                let mut cursor = Cursor::default();
                range
                    .map(|at| match packed.find(at as u32, &mut cursor) {
                        Found::Glyph(number) => {
                            Glyph::from_value(packed.glyph(number, &mut cursor)).paint_bounds()
                        }
                        Found::Rect(rect) => rect.paint_bounds(),
                        Found::Image(image) => paint_bounds_of(image.rect(), None, image.effects()),
                    })
                    .reduce(union_rect)
            }
        }
    }
}

/// [`Source::entries`]。両端の印は別に持つ。
#[derive(Clone)]
pub(super) struct Entries<'a> {
    source: Source<'a>,
    front: usize,
    back: usize,
    ahead: Cursor,
    behind: Cursor,
}

impl<'a> Iterator for Entries<'a> {
    type Item = Entry<'a>;

    #[inline]
    fn next(&mut self) -> Option<Entry<'a>> {
        (self.front < self.back).then(|| {
            self.front += 1;
            self.source.entry(self.front - 1, &mut self.ahead)
        })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.back - self.front, Some(self.back - self.front))
    }
}

impl DoubleEndedIterator for Entries<'_> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        (self.front < self.back).then(|| {
            self.back -= 1;
            self.source.entry(self.back, &mut self.behind)
        })
    }
}

impl ExactSizeIterator for Entries<'_> {}

impl<'a> Iterator for Items<'a> {
    type Item = Item<'a>;

    #[inline]
    fn next(&mut self) -> Option<Item<'a>> {
        match &mut self.state {
            State::Flat(flat) => flat.next(),
            State::Listed(listed) => listed.next(),
        }
    }
}

impl<'a> DoubleEndedIterator for Items<'a> {
    #[inline]
    fn next_back(&mut self) -> Option<Item<'a>> {
        match &mut self.state {
            State::Flat(flat) => flat.next_back(),
            State::Listed(listed) => listed.next_back(),
        }
    }
}

impl std::iter::FusedIterator for Items<'_> {}

impl std::fmt::Debug for Items<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.clone()).finish()
    }
}

#[derive(Clone)]
pub(super) enum Flat<'a> {
    Open {
        rest: &'a [DisplayItem],
        // この矩形に掛かる項目だけを返す（`Page::items_in`）。
        within: Option<Rect>,
    },
    Packed {
        packed: &'a Packed,
        // 残りの項目の番号は `from..to`。
        from: u32,
        to: u32,
        within: Option<Rect>,
        // `from` と `to` の近くの印。
        ahead: Cursor,
        behind: Cursor,
    },
}

fn wanted(within: Option<Rect>, item: &DisplayItem) -> bool {
    within.is_none_or(|rect| item.paint_bounds().intersects(rect))
}

fn joins(within: Option<Rect>, first: &GlyphPlacement, item: &DisplayItem) -> bool {
    matches!(item, DisplayItem::Glyph(glyph) if same_style(first, glyph)) && wanted(within, item)
}

fn open_next<'a>(rest: &mut &'a [DisplayItem], within: Option<Rect>) -> Option<Item<'a>> {
    let all: &'a [DisplayItem] = rest;
    let Some(start) = all.iter().position(|item| wanted(within, item)) else {
        *rest = &[];
        return None;
    };
    let from = &all[start..];
    let (length, item) = match &from[0] {
        DisplayItem::Glyph(first) => {
            let length = 1 + from[1..]
                .iter()
                .take_while(|item| joins(within, first, item))
                .count();
            let run = GlyphRun {
                glyphs: Run::Open(&from[..length]),
            };
            (length, Item::Glyphs(run))
        }
        DisplayItem::Rect(rect) => (1, Item::Rect(RectView::new(rect))),
        DisplayItem::Image(image) => (1, Item::Image(image)),
    };
    *rest = &from[length..];
    Some(item)
}

fn open_next_back<'a>(rest: &mut &'a [DisplayItem], within: Option<Rect>) -> Option<Item<'a>> {
    let all: &'a [DisplayItem] = rest;
    let Some(end) = all.iter().rposition(|item| wanted(within, item)) else {
        *rest = &[];
        return None;
    };
    let (from, item) = match &all[end] {
        DisplayItem::Glyph(last) => {
            let before = all[..end]
                .iter()
                .rev()
                .take_while(|item| joins(within, last, item))
                .count();
            let from = end - before;
            let run = GlyphRun {
                glyphs: Run::Open(&all[from..=end]),
            };
            (from, Item::Glyphs(run))
        }
        DisplayItem::Rect(rect) => (end, Item::Rect(RectView::new(rect))),
        DisplayItem::Image(image) => (end, Item::Image(image)),
    };
    *rest = &all[..from];
    Some(item)
}

// 字の番号 `number` の字が `within` に掛かるか。
fn packed_wanted(packed: &Packed, within: Option<Rect>, number: u32, cursor: &mut Cursor) -> bool {
    within.is_none_or(|rect| {
        Glyph::from_value(packed.glyph(number, cursor))
            .paint_bounds()
            .intersects(rect)
    })
}

// 字でない項目。`within` に掛からなければ無し。
fn packed_other(found: Found<'_>, within: Option<Rect>) -> Option<Item<'_>> {
    let item = match found {
        Found::Rect(rect) => Item::Rect(rect),
        Found::Image(image) => Item::Image(image),
        Found::Glyph(_) => return None,
    };
    within
        .is_none_or(|rect| item.paint_bounds().intersects(rect))
        .then_some(item)
}

fn packed_next<'a>(
    packed: &'a Packed,
    from: &mut u32,
    to: u32,
    within: Option<Rect>,
    cursor: &mut Cursor,
) -> Option<Item<'a>> {
    while *from < to {
        let number = match packed.find(*from, cursor) {
            Found::Glyph(number) => number,
            other => {
                *from += 1;
                match packed_other(other, within) {
                    Some(item) => return Some(item),
                    None => continue,
                }
            }
        };
        if !packed_wanted(packed, within, number, cursor) {
            *from += 1;
            continue;
        }
        let mut last = packed.segment_of(number, cursor);
        let start = *cursor;
        // 次の字でない項目の手前までは、番号の続く字。
        let limit = packed.next_other(*from, cursor).min(to) - *from;
        // 掛かる字を選ばなければ、区切りの中はまとめて進む。
        let whole = |number, segment, limit| match within {
            None => packed.run_within(number, segment, limit),
            Some(_) => 1,
        };
        let mut len = whole(number, last, limit);
        if within.is_none() {
            last = packed.segment_of(number + len - 1, cursor);
        }
        while len < limit {
            let next = number + len;
            let in_next = packed.segment_of(next, cursor);
            if !packed.same_run(number + len - 1, last, next, in_next)
                || !packed_wanted(packed, within, next, cursor)
            {
                break;
            }
            last = in_next;
            len += whole(next, in_next, limit - len);
        }
        *from += len;
        return Some(Item::Glyphs(GlyphRun {
            glyphs: Run::Packed {
                packed,
                first: number,
                len,
                cursor: start,
            },
        }));
    }
    None
}

fn packed_next_back<'a>(
    packed: &'a Packed,
    from: u32,
    to: &mut u32,
    within: Option<Rect>,
    cursor: &mut Cursor,
) -> Option<Item<'a>> {
    while *to > from {
        let number = match packed.find(*to - 1, cursor) {
            Found::Glyph(number) => number,
            other => {
                *to -= 1;
                match packed_other(other, within) {
                    Some(item) => return Some(item),
                    None => continue,
                }
            }
        };
        if !packed_wanted(packed, within, number, cursor) {
            *to -= 1;
            continue;
        }
        let mut segment = packed.segment_of(number, cursor);
        let limit = *to - packed.after_previous_other(*to - 1, cursor).max(from);
        let mut len = 1;
        while len < limit {
            let next = number - len;
            let in_next = packed.segment_of(next, cursor);
            if !packed.same_run(next, in_next, next + 1, segment)
                || !packed_wanted(packed, within, next, cursor)
            {
                break;
            }
            segment = in_next;
            len += 1;
        }
        *to -= len;
        cursor.segment = segment as u32;
        return Some(Item::Glyphs(GlyphRun {
            glyphs: Run::Packed {
                packed,
                first: number + 1 - len,
                len,
                cursor: *cursor,
            },
        }));
    }
    None
}

impl<'a> Iterator for Flat<'a> {
    type Item = Item<'a>;

    #[inline]
    fn next(&mut self) -> Option<Item<'a>> {
        match self {
            Flat::Open { rest, within } => open_next(rest, *within),
            Flat::Packed {
                packed,
                from,
                to,
                within,
                ahead,
                ..
            } => packed_next(packed, from, *to, *within, ahead),
        }
    }
}

impl<'a> DoubleEndedIterator for Flat<'a> {
    #[inline]
    fn next_back(&mut self) -> Option<Item<'a>> {
        match self {
            Flat::Open { rest, within } => open_next_back(rest, *within),
            Flat::Packed {
                packed,
                from,
                to,
                within,
                behind,
                ..
            } => packed_next_back(packed, *from, to, *within, behind),
        }
    }
}
