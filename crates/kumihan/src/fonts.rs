//! The public types around fonts.
//!
//! The glyphs of the display list ([`GlyphPlacement`])
//! and the fonts a renderer needs ([`Fonts`]) are types of this crate; which
//! font library works inside is not visible from outside. A renderer gets the
//! image of a glyph from its placement and the [`Fonts`] with
//! [`Fonts::glyph_image`].

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use cosmic_text::{CacheKey, CacheKeyFlags, Command, FontSystem, SwashCache, SwashContent};

use crate::display::GlyphPlacement;

/// Identifies one font (one face of a font file) inside one [`Fonts`].
///
/// An id of another [`Fonts`] (another `Engine`) cannot be compared with it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct FontId(pub(crate) cosmic_text::fontdb::ID);

impl fmt::Debug for FontId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

/// Flags that change how a glyph is drawn.
///
/// `bits()` can be stored and compared (`FAKE_ITALIC` is 1,
/// `DISABLE_HINTING` is 2, `PIXEL_FONT` is 4).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct GlyphFlags(u32);

impl GlyphFlags {
    /// When the font has no italic, slant the glyph by 14 degrees.
    pub const FAKE_ITALIC: Self = Self(1);
    /// Turn hinting off.
    pub const DISABLE_HINTING: Self = Self(2);
    /// Draw as a bitmap font.
    pub const PIXEL_FONT: Self = Self(4);

    /// No flag set.
    pub const fn empty() -> Self {
        Self(0)
    }

    /// The flags as an integer.
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// From an integer. Bits of unknown flags are dropped.
    pub const fn from_bits_truncate(bits: u32) -> Self {
        Self(bits & 7)
    }

    /// Whether every flag of `other` is set.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// Whether no flag is set.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub(crate) fn from_cache_key_flags(flags: CacheKeyFlags) -> Self {
        Self::from_bits_truncate(flags.bits())
    }

    fn to_cache_key_flags(self) -> CacheKeyFlags {
        CacheKeyFlags::from_bits_truncate(self.0)
    }
}

impl fmt::Debug for GlyphFlags {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const NAMES: [(GlyphFlags, &str); 3] = [
            (GlyphFlags::FAKE_ITALIC, "FAKE_ITALIC"),
            (GlyphFlags::DISABLE_HINTING, "DISABLE_HINTING"),
            (GlyphFlags::PIXEL_FONT, "PIXEL_FONT"),
        ];
        f.write_str("GlyphFlags(")?;
        let mut first = true;
        for (flag, name) in NAMES {
            if self.contains(flag) {
                if !first {
                    f.write_str(" | ")?;
                }
                f.write_str(name)?;
                first = false;
            }
        }
        if first {
            f.write_str("empty")?;
        }
        f.write_str(")")
    }
}

/// Font weight: the CSS `font-weight` scale, 1 to 1000 (400 is regular, 700 is bold).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[allow(clippy::exhaustive_structs, reason = "a weight is one number")]
pub struct FontWeight(pub u16);

/// What the pixels of a [`GlyphImage`] mean.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub enum GlyphImageKind {
    /// Coverage only, one byte per pixel. The renderer paints it in the text colour.
    Mask,
    /// Coloured pixels, four bytes (RGBA) per pixel: colour emoji and the like.
    Color,
}

/// The image of a glyph, from [`Fonts::glyph_image`].
#[derive(Clone, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub struct GlyphImage {
    /// Whether the pixels are a coverage mask or colours.
    pub kind: GlyphImageKind,
    /// Distance from the glyph origin to the left edge of the image (right is positive).
    pub left: i32,
    /// Distance from the glyph origin (baseline) to the top edge of the image (up is positive).
    pub top: i32,
    /// Width of the image in pixels.
    pub width: u32,
    /// Height of the image in pixels.
    pub height: u32,
    // Not public, so that how the pixels are kept (copied for each call, or
    // shared with a cache) can change without changing this API.
    data: Vec<u8>,
}

impl GlyphImage {
    /// The pixels: `width * height` bytes for `Mask` and
    /// `width * height * 4` bytes (RGBA) for `Color`, row by row from the
    /// top.
    pub fn data(&self) -> &[u8] {
        &self.data
    }
}

/// The bytes of a font file and which face of it a [`FontId`] is, from
/// [`Fonts::font_data`]. A renderer that draws glyph outlines itself (on a
/// GPU, or as vectors) loads the face from these.
///
/// Cloning is cheap: the bytes are shared, not copied.
#[derive(Clone)]
#[non_exhaustive]
pub struct FontData {
    bytes: Arc<dyn AsRef<[u8]> + Send + Sync>,
    face_index: u32,
}

impl FontData {
    /// The whole font file. A `.ttc` collection holds several faces; pick
    /// the one named by [`FontData::face_index`].
    pub fn bytes(&self) -> &[u8] {
        (*self.bytes).as_ref()
    }

    /// The index of the face inside the file (0 for a file with one face).
    pub fn face_index(&self) -> u32 {
        self.face_index
    }
}

impl fmt::Debug for FontData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FontData")
            .field("len", &self.bytes().len())
            .field("face_index", &self.face_index)
            .finish()
    }
}

/// The fonts of an [`Engine`](crate::Engine), shared with renderers.
///
/// A glyph of the display list names its font by [`FontId`], and the id means
/// something only inside the `Fonts` it came from. A renderer turns a glyph
/// into pixels with [`Fonts::glyph_image`].
///
/// `Fonts` is a handle: cloning is cheap, all clones see the same fonts
/// (fonts the engine loads later are visible to clones taken earlier), and it
/// is `Send + Sync`, so a renderer can live on another thread than the
/// engine. Rasterised glyphs are remembered inside, behind a lock; laying out
/// a chapter holds the same lock, so a glyph is not drawn while a chapter is
/// being laid out on another thread. The contents are not public.
#[derive(Clone)]
pub struct Fonts {
    shared: Arc<Mutex<FontState>>,
}

pub(crate) struct FontState {
    pub(crate) system: FontSystem,
    glyph_cache: SwashCache,
}

/// The most pixels the image of one glyph may have. A glyph can only get this
/// large from a font size close to the largest page, so it never shows up in
/// a book that is laid out for a screen.
const MAX_GLYPH_PIXELS: u64 = 16 * 1024 * 1024;

/// The pixels the outline of a glyph covers, bounded from its control points
/// (a curve stays inside the box of its points). `Some(u64::MAX)` for
/// coordinates that are not finite.
fn outline_pixels(commands: &[Command]) -> Option<u64> {
    let (mut min_x, mut min_y) = (f32::INFINITY, f32::INFINITY);
    let (mut max_x, mut max_y) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
    let mut any = false;
    let mut add = |x: f32, y: f32| {
        any = true;
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    };
    for command in commands {
        match command {
            Command::MoveTo(a) | Command::LineTo(a) => add(a.x, a.y),
            Command::QuadTo(a, b) => {
                add(a.x, a.y);
                add(b.x, b.y);
            }
            Command::CurveTo(a, b, c) => {
                add(a.x, a.y);
                add(b.x, b.y);
                add(c.x, c.y);
            }
            Command::Close => {}
        }
    }
    if !any {
        return None;
    }
    let (width, height) = (max_x - min_x, max_y - min_y);
    if !width.is_finite() || !height.is_finite() {
        return Some(u64::MAX);
    }
    // `f32 as u64` saturates, and the two edge pixels the rasteriser adds are counted.
    Some((width.ceil() as u64 + 2).saturating_mul(height.ceil() as u64 + 2))
}

impl Fonts {
    pub(crate) fn new(system: FontSystem) -> Self {
        Self {
            shared: Arc::new(Mutex::new(FontState {
                system,
                glyph_cache: SwashCache::new(),
            })),
        }
    }

    /// Take the lock. This is the only place that does, and it ignores
    /// poisoning: a panic while the lock was held (a caught panic inside a
    /// layout) leaves a font database that only ever grows and glyph caches
    /// that can be rebuilt, so the data is still sound and refusing it would
    /// make every glyph of every later page fail to draw.
    pub(crate) fn lock(&self) -> MutexGuard<'_, FontState> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The image of one glyph (remembered inside for the next call).
    ///
    /// Returns `None` when the font is not in these `Fonts`, when the glyph
    /// is empty (a space), for sub-pixel images, which Hayate Kumihan does
    /// not use, and when the image would have more than 16 Mpx (a glyph as
    /// large as that is not worth drawing, and its bitmap alone would take
    /// 16 MB to 64 MB). A renderer skips a glyph that has no image.
    pub fn glyph_image(&self, glyph: &GlyphPlacement) -> Option<GlyphImage> {
        let (key, _, _) = CacheKey::new(
            glyph.font_id.0,
            glyph.glyph_id,
            glyph.font_size,
            (0.0, 0.0),
            cosmic_text::fontdb::Weight(glyph.weight.0),
            glyph.flags.to_cache_key_flags(),
        );
        let mut state = self.lock();
        let FontState {
            system,
            glyph_cache,
        } = &mut *state;
        // Size the outline before drawing it: the bitmap is allocated whole,
        // and an allocation that fails ends the process, which no guard can stop.
        if !glyph_cache.image_cache.contains_key(&key) {
            let commands = glyph_cache.get_outline_commands_uncached(system, key);
            if commands
                .as_deref()
                .and_then(outline_pixels)
                .is_some_and(|pixels| pixels > MAX_GLYPH_PIXELS)
            {
                return None;
            }
        }
        let image = glyph_cache.get_image(system, key).as_ref()?;
        if u64::from(image.placement.width) * u64::from(image.placement.height) > MAX_GLYPH_PIXELS {
            return None;
        }
        let kind = match image.content {
            SwashContent::Mask => GlyphImageKind::Mask,
            SwashContent::Color => GlyphImageKind::Color,
            SwashContent::SubpixelMask => return None,
        };
        Some(GlyphImage {
            kind,
            left: image.placement.left,
            top: image.placement.top,
            width: image.placement.width,
            height: image.placement.height,
            data: image.data.clone(),
        })
    }
}

impl Fonts {
    /// The font file behind a [`FontId`], for a renderer that draws the
    /// outlines itself instead of asking for [`Fonts::glyph_image`].
    ///
    /// Returns `None` when the font is not in these `Fonts`, or when its
    /// file can no longer be read (a system font that was uninstalled).
    pub fn font_data(&self, id: FontId) -> Option<FontData> {
        use cosmic_text::fontdb::Source;
        let state = self.lock();
        let face = state.system.db().face(id.0)?;
        let face_index = face.index;
        let bytes: Arc<dyn AsRef<[u8]> + Send + Sync> = match &face.source {
            Source::Binary(data) => Arc::clone(data),
            Source::SharedFile(_, data) => Arc::clone(data),
            Source::File(path) => Arc::new(std::fs::read(path).ok()?),
        };
        Some(FontData { bytes, face_index })
    }
}

impl fmt::Debug for Fonts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Fonts").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyph_flags_keep_the_bit_values() {
        assert_eq!(
            GlyphFlags::FAKE_ITALIC.bits(),
            CacheKeyFlags::FAKE_ITALIC.bits()
        );
        assert_eq!(
            GlyphFlags::DISABLE_HINTING.bits(),
            CacheKeyFlags::DISABLE_HINTING.bits()
        );
        assert_eq!(
            GlyphFlags::PIXEL_FONT.bits(),
            CacheKeyFlags::PIXEL_FONT.bits()
        );
        let both = GlyphFlags::from_bits_truncate(3);
        assert!(both.contains(GlyphFlags::FAKE_ITALIC));
        assert!(both.contains(GlyphFlags::DISABLE_HINTING));
        assert!(!both.contains(GlyphFlags::PIXEL_FONT));
        assert_eq!(GlyphFlags::from_bits_truncate(0x18), GlyphFlags::empty());
        assert!(GlyphFlags::default().is_empty());
        assert_eq!(
            GlyphFlags::from_cache_key_flags(CacheKeyFlags::FAKE_ITALIC),
            GlyphFlags::FAKE_ITALIC
        );
    }

    #[test]
    fn glyph_flags_debug_names_the_flags() {
        assert_eq!(format!("{:?}", GlyphFlags::empty()), "GlyphFlags(empty)");
        assert_eq!(
            format!("{:?}", GlyphFlags::from_bits_truncate(3)),
            "GlyphFlags(FAKE_ITALIC | DISABLE_HINTING)"
        );
    }

    #[test]
    fn font_id_debug_matches_the_wrapped_id() {
        let id = cosmic_text::fontdb::ID::dummy();
        assert_eq!(format!("{:?}", FontId(id)), format!("{id:?}"));
    }

    #[test]
    fn font_data_is_the_file_behind_a_glyph() {
        use crate::display::DisplayItem;
        use crate::{formats::parse_markdown_book, Engine, LayoutSettings};
        let mut engine = Engine::new();
        let book = parse_markdown_book("# Title\n\nHello, world.", "t");
        let pages = engine.layout(&book, &LayoutSettings::default()).unwrap();
        let fonts = engine.fonts();
        let glyph = pages
            .iter()
            .flat_map(|page| &page.items)
            .find_map(|item| match item {
                DisplayItem::Glyph(g) => Some(g),
                _ => None,
            })
            .expect("a glyph");
        let data = fonts.font_data(glyph.font_id).expect("font data");
        // sfnt, TrueType collection or CFF-flavoured OpenType
        assert!(matches!(
            data.bytes().get(..4),
            Some(b"\0\x01\0\0" | b"OTTO" | b"ttcf" | b"true")
        ));
        assert!(data.face_index() < 64);
        assert!(format!("{data:?}").contains("face_index"));
        let unknown = FontId(cosmic_text::fontdb::ID::dummy());
        assert!(fonts.font_data(unknown).is_none());
    }

    #[test]
    fn glyph_image_comes_from_a_loaded_font() {
        use crate::display::DisplayItem;
        use crate::{formats::parse_markdown_book, Engine, LayoutSettings};
        let mut engine = Engine::new();
        let book = parse_markdown_book("# Title\n\nHello, world.", "t");
        let pages = engine.layout(&book, &LayoutSettings::default()).unwrap();
        let fonts = engine.fonts();
        let mut masks = 0;
        for item in pages.iter().flat_map(|page| &page.items) {
            if let DisplayItem::Glyph(g) = item {
                if let Some(image) = fonts.glyph_image(g) {
                    let pixel = if image.kind == GlyphImageKind::Color {
                        4
                    } else {
                        1
                    };
                    assert_eq!(
                        image.data().len(),
                        image.width as usize * image.height as usize * pixel
                    );
                    masks += 1;
                }
            }
        }
        assert!(masks > 0, "テスト用の字体で字形の画像が 1 つも作れなかった");
    }

    #[test]
    fn a_glyph_that_would_be_too_large_has_no_image() {
        use crate::display::DisplayItem;
        use crate::{formats::parse_markdown_book, Engine, LayoutSettings};
        let mut engine = Engine::new();
        let book = parse_markdown_book("Hello", "t");
        let pages = engine.layout(&book, &LayoutSettings::default()).unwrap();
        let fonts = engine.fonts();
        let glyph = pages
            .iter()
            .flat_map(|page| &page.items)
            .find_map(|item| match item {
                DisplayItem::Glyph(g) if g.ch == 'H' => Some(g.clone()),
                _ => None,
            })
            .expect("a glyph");
        let sized = |size: f32| {
            let mut g = glyph.clone();
            g.font_size = size;
            fonts.glyph_image(&g)
        };
        let image = sized(200.0).expect("a glyph of 200 px is drawn");
        assert!(u64::from(image.width) * u64::from(image.height) < MAX_GLYPH_PIXELS);
        // 30,000 px would be hundreds of MB; it is refused before it is drawn.
        assert!(sized(30_000.0).is_none());
        assert!(sized(f32::MAX).is_none());
        // not a number is not a size either; whatever comes of it stays within the cap
        if let Some(image) = sized(f32::NAN) {
            assert!(u64::from(image.width) * u64::from(image.height) <= MAX_GLYPH_PIXELS);
        }
        // refusing one size does not stop the others
        assert!(sized(200.0).is_some());
    }

    #[test]
    fn outline_pixels_counts_the_box_of_the_points() {
        use cosmic_text::Command;
        assert_eq!(outline_pixels(&[]), None);
        assert_eq!(outline_pixels(&[Command::Close]), None);
    }

    #[test]
    fn glyphs_still_draw_after_a_panic_inside_a_layout() {
        use crate::display::DisplayItem;
        use crate::{epub, formats::parse_markdown_book, Engine, LayoutSettings};
        let mut engine = Engine::new();
        let book = parse_markdown_book("# Title\n\nHello, world.", "t");
        // The fault fires while the font lock is held, which poisons it.
        epub::fault::arm("layout");
        let failed = engine.layout(&book, &LayoutSettings::default());
        epub::fault::disarm();
        // A chapter that panics is replaced by a page that says so, not returned as an error.
        assert!(failed.is_ok());
        assert!(engine.fonts().shared.is_poisoned());
        // The replacement pages are cached like any other, so lay out afresh.
        engine.clear_layout_cache();
        let pages = engine.layout(&book, &LayoutSettings::default()).unwrap();
        let drawn = pages
            .iter()
            .flat_map(|page| &page.items)
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) => engine.fonts().glyph_image(g),
                _ => None,
            })
            .count();
        assert!(
            drawn > 0,
            "a poisoned lock must not stop glyphs from drawing"
        );
    }

    #[test]
    fn clones_share_the_fonts_and_cross_threads() {
        use crate::{formats::parse_markdown_book, Engine, LayoutSettings};
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Fonts>();
        let mut engine = Engine::new();
        let early = engine.fonts().clone();
        let book = parse_markdown_book("Hello", "t");
        let pages = engine.layout(&book, &LayoutSettings::default()).unwrap();
        let glyphs: Vec<_> = pages
            .iter()
            .flat_map(|page| &page.items)
            .filter_map(|item| match item {
                crate::display::DisplayItem::Glyph(g) => Some(g.clone()),
                _ => None,
            })
            .collect();
        let drawn = std::thread::spawn(move || {
            glyphs
                .iter()
                .filter(|g| early.glyph_image(g).is_some())
                .count()
        })
        .join()
        .unwrap();
        assert!(drawn > 0);
    }
}
