//! How a glyph is painted, as clips, fills and layers.
//!
//! [`Fonts::glyph_paint`](crate::Fonts::glyph_paint) turns a glyph into a
//! list of [`GlyphPaintStep`]s that a renderer of vectors (a PDF writer, a
//! GPU, a printer) can replay. A one-colour glyph is three steps: clip to its
//! outline, fill with the colour of the text, and release the clip. A glyph
//! of colour layers (the `COLR` table) is a list of such steps in the colours
//! of the first palette of the font.
//!
//! Only the first palette is used: the palette flags for dark backgrounds and
//! the CSS `font-palette` property have no effect. A variable font is read at
//! the weight of the glyph.
//!
//! # Coordinates
//!
//! Everything is in the units of [`GlyphOutline`]: ems (1.0 is the font
//! size), down is positive, the origin is the point of the baseline where the
//! glyph starts, and angles go clockwise from the positive x axis. Where the
//! glyph goes on the page is
//! [`GlyphPlacement::paint_transform`](crate::GlyphPlacement::paint_transform).
//!
//! # Drawing the steps
//!
//! Draw them on a transparent surface of their own and put that over the page
//! with the usual (source-over) blending. [`GlyphPaint::bounds`] is large
//! enough for that surface. [`GlyphComposite`] blends only within the glyph,
//! never with what is already on the page.
//!
//! The list keeps these rules:
//!
//! - every [`PushClip`](GlyphPaintStep::PushClip) has its
//!   [`PopClip`](GlyphPaintStep::PopClip), and every
//!   [`PushLayer`](GlyphPaintStep::PushLayer) its
//!   [`PopLayer`](GlyphPaintStep::PopLayer), properly nested;
//! - a clip never crosses a layer: one pushed inside a layer is popped inside
//!   it, and one pushed outside is popped outside;
//! - at most 16 layers are open at a time;
//! - gradient stops are two or more, in order, the first at offset 0 and the
//!   last at offset 1, with at most two at the same offset;
//! - points, radii and transforms are finite, and transforms can be inverted.
//!
//! The colours of the stops are sRGB values, not premultiplied by alpha, and
//! are mixed as such. This is how Skia draws them and differs from what the
//! OpenType specification says.

use std::sync::Arc;

use crate::display::{BlendMode, Point, Rect, Transform};
use crate::{Color, GlyphOutline};

/// What a glyph is painted with: the steps, and what they cover.
///
/// Get one from [`Fonts::glyph_paint`](crate::Fonts::glyph_paint). It does not
/// depend on the size or the place of the glyph, so one serves every place
/// where the same font, glyph number, weight and flags are used. Cloning it is
/// cheap.
#[derive(Clone, Debug)]
pub struct GlyphPaint {
    pub(crate) data: Arc<PaintData>,
}

impl PartialEq for GlyphPaint {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.data, &other.data) || self.data == other.data
    }
}

#[derive(Debug, PartialEq)]
pub(crate) struct PaintData {
    pub(crate) steps: Vec<GlyphPaintStep>,
    pub(crate) bounds: Rect,
    pub(crate) features: GlyphPaintFeatures,
}

impl GlyphPaint {
    pub(crate) fn new(
        steps: Vec<GlyphPaintStep>,
        bounds: Rect,
        features: GlyphPaintFeatures,
    ) -> Self {
        Self {
            data: Arc::new(PaintData {
                steps,
                bounds,
                features,
            }),
        }
    }

    /// The steps, in the order to draw them.
    pub fn steps(&self) -> &[GlyphPaintStep] {
        &self.data.steps
    }

    /// A rectangle, in ems, that nothing the steps draw goes outside of.
    pub fn bounds(&self) -> Rect {
        self.data.bounds
    }

    /// What the steps need from a renderer.
    pub fn features(&self) -> GlyphPaintFeatures {
        self.data.features
    }

    /// Whether any step uses the colour of the text
    /// ([`PaintColor::Foreground`]). If so, a drawing of the glyph that is
    /// kept must be kept per colour.
    pub fn uses_foreground(&self) -> bool {
        self.data.features.contains(GlyphPaintFeatures::FOREGROUND)
    }
}

/// One step of painting a glyph.
///
/// New steps may be added in a minor release, so a `match` needs a wildcard
/// arm.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum GlyphPaintStep {
    /// Narrow the area that is painted to the inside of this outline (nonzero
    /// rule), together with the clips already in place.
    PushClip(GlyphOutline),
    /// Undo the last [`PushClip`](Self::PushClip).
    PopClip,
    /// Fill all of the area inside the clips (inside
    /// [`GlyphPaint::bounds`] when there is no clip).
    #[non_exhaustive]
    Fill {
        /// What to fill with.
        brush: GlyphBrush,
        /// From the coordinates of the brush to the coordinates of the glyph.
        transform: Transform,
    },
    /// Start a transparent layer of its own.
    PushLayer,
    /// Put the layer on what is below it in this way.
    PopLayer(GlyphComposite),
}

/// What an area is filled with.
///
/// New brushes may be added in a minor release, so a `match` needs a wildcard
/// arm.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum GlyphBrush {
    /// One colour.
    Solid(PaintColor),
    /// A gradient along a line.
    Linear(LinearBrush),
    /// A gradient between two circles.
    Radial(RadialBrush),
    /// A gradient around a point.
    Sweep(SweepBrush),
}

/// A colour of a brush.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum PaintColor {
    /// The colour of the text, with its alpha multiplied by this.
    #[non_exhaustive]
    Foreground {
        /// From 0 to 1.
        alpha: f32,
    },
    /// A colour of the font, not premultiplied by alpha.
    Color(Color),
}

/// A colour at a place of a gradient.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct ColorStop {
    /// The place, from 0 to 1.
    pub offset: f32,
    /// The colour there.
    pub color: PaintColor,
}

/// What a gradient paints outside of its stops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GradientSpread {
    /// The colour of the nearest end.
    Pad,
    /// The gradient again from the start.
    Repeat,
    /// The gradient again, every other time backwards.
    Reflect,
}

/// A gradient along the line from `p0` to `p1`.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct LinearBrush {
    /// Where offset 0 is.
    pub p0: Point,
    /// Where offset 1 is.
    pub p1: Point,
    /// The colours.
    pub stops: Vec<ColorStop>,
    /// What is outside of the stops.
    pub spread: GradientSpread,
}

/// A gradient from the circle of centre `c0` and radius `r0` to the circle of
/// centre `c1` and radius `r1`.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct RadialBrush {
    /// The centre of the circle at offset 0.
    pub c0: Point,
    /// The radius of that circle.
    pub r0: f32,
    /// The centre of the circle at offset 1.
    pub c1: Point,
    /// The radius of that circle.
    pub r1: f32,
    /// The colours.
    pub stops: Vec<ColorStop>,
    /// What is outside of the stops.
    pub spread: GradientSpread,
}

/// A gradient around `center`, from `start_deg` to `end_deg`, clockwise from
/// the positive x axis. Only the angles from 0 to 360 are painted, so a
/// gradient that starts or ends outside of them is cut there.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct SweepBrush {
    /// The centre.
    pub center: Point,
    /// The angle at offset 0, in degrees.
    pub start_deg: f32,
    /// The angle at offset 1, in degrees. Not less than `start_deg`.
    pub end_deg: f32,
    /// The colours.
    pub stops: Vec<ColorStop>,
    /// What is outside of the stops.
    pub spread: GradientSpread,
}

/// How a layer is put on what is below it.
///
/// New modes may be added in a minor release, so a `match` needs a wildcard
/// arm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GlyphComposite {
    /// The usual source-over.
    Over,
    /// One of the CSS blend modes.
    Blend(BlendMode),
    /// One of the other Porter-Duff operators.
    PorterDuff(PorterDuff),
}

/// The Porter-Duff operators other than source-over. The layer is the source,
/// what is below it is the destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PorterDuff {
    /// Neither.
    Clear,
    /// The source alone.
    Src,
    /// The destination alone.
    Dest,
    /// The destination over the source.
    DestOver,
    /// The source where the destination is.
    SrcIn,
    /// The destination where the source is.
    DestIn,
    /// The source where the destination is not.
    SrcOut,
    /// The destination where the source is not.
    DestOut,
    /// The source over the destination, where the destination is.
    SrcAtop,
    /// The destination over the source, where the source is.
    DestAtop,
    /// Each where the other is not.
    Xor,
    /// The two added (`lighter` of a canvas).
    Plus,
}

/// What the steps of a glyph need from a renderer, as a set of flags.
///
/// A renderer that finds a flag it does not know should draw the glyph from
/// its image ([`Fonts::glyph_image`](crate::Fonts::glyph_image)) instead.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct GlyphPaintFeatures(u32);

impl std::ops::BitOr for GlyphPaintFeatures {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        self.union(other)
    }
}

impl GlyphPaintFeatures {
    /// Uses the colour of the text.
    pub const FOREGROUND: Self = Self(1);
    /// Has a gradient.
    pub const GRADIENT: Self = Self(1 << 1);
    /// Has a gradient around a point.
    pub const SWEEP: Self = Self(1 << 2);
    /// Has layers.
    pub const LAYER: Self = Self(1 << 3);
    /// Has a blend mode.
    pub const BLEND: Self = Self(1 << 4);
    /// Has a Porter-Duff operator.
    pub const PORTER_DUFF: Self = Self(1 << 5);
    /// A gradient has stops of different alpha.
    pub const GRADIENT_ALPHA: Self = Self(1 << 6);
    /// A gradient repeats or reflects.
    pub const SPREAD_REPEAT: Self = Self(1 << 7);
    /// The colours of the glyph could not be drawn (it is over a limit, or its
    /// layers cannot be read), and these steps draw its one-colour outline
    /// instead.
    pub const REDUCED: Self = Self(1 << 8);

    /// The set with no flag.
    pub const fn empty() -> Self {
        Self(0)
    }

    /// The flags that are in this set or in `other`, so that a renderer can
    /// put together the set of what it draws.
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Whether the set has no flag.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Whether all flags of `other` are in this set.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// The flags as bits.
    pub const fn bits(self) -> u32 {
        self.0
    }

    pub(crate) fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

impl std::fmt::Debug for GlyphPaintFeatures {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        const NAMES: [(GlyphPaintFeatures, &str); 9] = [
            (GlyphPaintFeatures::FOREGROUND, "FOREGROUND"),
            (GlyphPaintFeatures::GRADIENT, "GRADIENT"),
            (GlyphPaintFeatures::SWEEP, "SWEEP"),
            (GlyphPaintFeatures::LAYER, "LAYER"),
            (GlyphPaintFeatures::BLEND, "BLEND"),
            (GlyphPaintFeatures::PORTER_DUFF, "PORTER_DUFF"),
            (GlyphPaintFeatures::GRADIENT_ALPHA, "GRADIENT_ALPHA"),
            (GlyphPaintFeatures::SPREAD_REPEAT, "SPREAD_REPEAT"),
            (GlyphPaintFeatures::REDUCED, "REDUCED"),
        ];
        let names: Vec<&str> = NAMES
            .iter()
            .filter(|(flag, _)| self.contains(*flag))
            .map(|(_, name)| *name)
            .collect();
        if names.is_empty() {
            f.write_str("GlyphPaintFeatures(empty)")
        } else {
            write!(f, "GlyphPaintFeatures({})", names.join(" | "))
        }
    }
}
