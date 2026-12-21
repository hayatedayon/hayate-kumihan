//! The public types around fonts.
//!
//! The glyphs of the display list ([`GlyphPlacement`])
//! and the fonts a renderer needs ([`Fonts`]) are types of this crate; which
//! font library works inside is not visible from outside. A renderer gets the
//! image of a glyph from its placement and the [`Fonts`] with
//! [`Fonts::glyph_image`].

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use cosmic_text::{CacheKeyFlags, FontSystem};
use swash::scale::image::Content as SwashContent;
use swash::scale::{Render, ScaleContext, Source, StrikeWith};
use swash::zeno::{Angle, Command, Format, Transform, Vector};

use crate::cache::KeyWriter;
use crate::display::GlyphPlacement;

/// Names the fonts a layout was made with, to tell a layout that can be kept
/// from one that must be made again.
///
/// Page boundaries depend on the fonts: the same book under the same settings
/// breaks at other places when a font is added, or when the machine has other
/// fonts. [`Engine::font_environment_key`](crate::Engine::font_environment_key)
/// and [`BookSession::font_environment_key`](crate::BookSession::font_environment_key)
/// give the key of the fonts now, [`Layout::font_environment_key`](crate::Layout::font_environment_key)
/// and [`PageLayout::font_environment_key`](crate::PageLayout::font_environment_key)
/// the key they were laid out with, and
/// [`PaginationCache`](crate::cache::PaginationCache) keeps it next to the book
/// and the settings.
///
/// Two keys are equal when the fonts that matter are the same: for each font
/// of the system, its family names, weight, style, width, face number (the
/// index inside a font collection), whether it is monospaced and its PostScript
/// name; the locale the fonts are matched in; the families the generic names
/// `serif`, `sans-serif`, `monospace`, `cursive` and `fantasy` point to; the
/// bytes of every font loaded with
/// [`Engine::load_user_font_bytes`](crate::Engine::load_user_font_bytes); and,
/// for a session, the bytes of the fonts the book embeds. Fonts of other open
/// books do not count, because a book never uses them.
///
/// The order of the fonts is told apart for the fonts you load and not for the
/// fonts of the system. Two fonts you load give another key when they are
/// added in the other order, because a tie between two fonts that fit equally
/// well goes to the one added first. A font you load after a book was closed
/// can take a place before the fonts you loaded earlier, and the key follows
/// the order the fonts really have. The faces of the system are put in order
/// before they are mixed in, so the order the system lists them in (for
/// example, the order a directory is read in) does not change the key. In the
/// rare case where that order decides which font stands in for another, one
/// key can go with different page boundaries.
///
/// The key does not look inside the fonts of the system, so a system font that
/// is updated in place under the same name, weight, style, width and face
/// number gives the same key. It is a
/// way to tell different fonts apart, not a protection against someone who
/// builds a font to collide with another: it is 64 bits, and a cache file that
/// was edited by hand is not detected by it.
///
/// The value is the same on every run, Rust version and platform for the same
/// fonts, but it is opaque: compare keys, and keep them inside a
/// [`PaginationCache`](crate::cache::PaginationCache), which saves it in the form
/// of version 9 of the cache (a `fonts` line of 16 hexadecimal digits). A key
/// saved by another version of the cache is not read.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct FontEnvironmentKey(pub(crate) u64);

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

/// The smallest drawing scale [`Fonts::glyph_image`] accepts (and a renderer
/// should accept): 1/64.
pub const MIN_SCALE: f32 = 1.0 / 64.0;
/// The largest drawing scale [`Fonts::glyph_image`] accepts (and a renderer
/// should accept): 64.
pub const MAX_SCALE: f32 = 64.0;

/// Whether `scale` is a drawing scale: a finite number from [`MIN_SCALE`] to
/// [`MAX_SCALE`].
pub(crate) fn is_valid_scale(scale: f32) -> bool {
    (MIN_SCALE..=MAX_SCALE).contains(&scale)
}

/// The image of a glyph, from [`Fonts::glyph_image`].
///
/// The pixels are in device pixels: the image was drawn at the scale that was
/// given to [`Fonts::glyph_image`], which [`GlyphImage::scale`] returns, and
/// [`GlyphPlacement::image_position`](crate::GlyphPlacement::image_position)
/// uses the same scale to say where the image goes.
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
    data: Arc<[u8]>,
    // The bits of the scale the image was drawn at (`f32` is not `Eq`). Not
    // public, so that it cannot be changed to a value the pixels were not
    // drawn at.
    scale_bits: u32,
}

impl GlyphImage {
    /// The scale the image was drawn at: device pixels per page unit.
    pub fn scale(&self) -> f32 {
        f32::from_bits(self.scale_bits)
    }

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
/// a chapter on the thread that called holds the same lock, so a glyph is not
/// drawn while such a chapter is being laid out on another thread. The chapters
/// that the worker threads of a whole-book layout lay out use font systems of
/// their own and do not hold it. The contents are not public.
///
/// The worker threads' font systems that a whole-book layout keeps between
/// calls are kept here too, so every [`BookSession`](crate::BookSession) of
/// the engine shares them, and they are released only when the last clone of
/// the `Fonts` is dropped.
///
/// The fonts a book embeds are borrowed from here by its
/// [`BookSession`](crate::BookSession) and by every [`Page`](crate::Page) it
/// returned, and they leave when the last of those is dropped. A page that
/// outlives its session keeps the fonts it needs, and a glyph of a page whose
/// book was closed (with its pages) has no image. The fonts of a book are used
/// only for text that names them: a glyph that a book's fonts lack is looked up
/// in the system and user fonts, never in the fonts of another open book, so
/// the pages of a book do not depend on which other books are open. (The
/// generic `monospace` can still pick a monospaced font of a book, because it
/// looks at every monospaced font.) An engine that has no system or user
/// font cannot lay out a book that brings no font of its own
/// ([`ErrorKind::NoFonts`](crate::ErrorKind::NoFonts)), even while other books
/// are open. A page holds a clone of these `Fonts`, so the fonts, the glyph
/// images and the layout workers stay while any page of the engine is alive,
/// even after the `Engine` is dropped.
///
/// The lock is held for the whole layout of one chapter that is laid out on the
/// thread that called, so drawing a glyph waits for it, and dropping the last
/// page or session of a book waits for the chapters that other sessions are
/// laying out that way at that moment.
#[derive(Clone)]
pub struct Fonts {
    shared: Arc<Mutex<FontState>>,
}

/// Font systems of the worker threads of a parallel whole-book layout, kept
/// between calls so their font-matching caches stay warm (a cold worker
/// re-matches against every system face and takes longer than a serial
/// layout would). Each holds a clone of the font database as it was when the
/// pool was built, so the pool is good only while the database is the same:
/// `generation` is [`FontState::generation`] at that time.
pub(crate) struct WorkerPool {
    pub(crate) generation: u64,
    pub(crate) workers: Vec<FontSystem>,
}

/// 本の字体の中身を見分ける印: (バイト列の FNV-1a 64, 長さ)。
pub(crate) type FontKey = (u64, usize);

/// 本の字体を、字体のデータベースで呼ぶ内部の家族名の頭。利用者に見せる一覧には出さない。
pub(crate) const BOOK_FAMILY_PREFIX: &str = "\u{1}kumihan-book-";

/// 本の字体の面すべてが 2 つ目の家族名として持つ、全本共通の印。代わりの字体を探す最後の総当たりが
/// 本の面を選ばないように、`BookFallback` がこの名前を禁じる。`BOOK_FAMILY_PREFIX` で始まるので、
/// 利用者に見せる一覧には出ない（本ごとの名前は 16 桁の 16 進数なので、これとは重ならない）。
pub(crate) const BOOK_FAMILY_MARKER: &str = "\u{1}kumihan-book-any";

/// 代わりの字体の探し方。プラットフォームの既定に、本の字体を使わない決まりを足す。
///
/// 組版が代わりの字体を探すときは、最後に字体のデータベースの全部の面を順に試す。それが別の本の
/// 字体を選ぶと、組んだ字がその本を閉じたときに消え、組版も開いている本の組み合わせで変わる。
/// 本の字体は、その本の `font-family` で名指しされたときだけ使う。
///
/// `FontSystem` を作る場所は `new_font_system` の 1 つだけにする。この決まりは cosmic-text の
/// `Fallback` の仕組みに依るので、cosmic-text をやめるときは、この型と関数を書き直す。
struct BookFallback {
    inner: cosmic_text::PlatformFallback,
    forbidden: Vec<&'static str>,
}

impl BookFallback {
    fn new() -> Self {
        use cosmic_text::Fallback;
        let inner = cosmic_text::PlatformFallback;
        let mut forbidden = inner.forbidden_fallback().to_vec();
        forbidden.push(BOOK_FAMILY_MARKER);
        Self { inner, forbidden }
    }
}

impl cosmic_text::Fallback for BookFallback {
    fn common_fallback(&self) -> &[&'static str] {
        self.inner.common_fallback()
    }

    fn forbidden_fallback(&self) -> &[&'static str] {
        &self.forbidden
    }

    fn script_fallback(&self, script: unicode_script::Script, locale: &str) -> &[&'static str] {
        self.inner.script_fallback(script, locale)
    }
}

/// `FontSystem` を作る（主の `FontSystem`、作業者、字体を外したあとの作り直しのすべてがここを通る）。
pub(crate) fn new_font_system(locale: String, db: cosmic_text::fontdb::Database) -> FontSystem {
    FontSystem::new_with_locale_and_db_and_fallback(locale, db, BookFallback::new())
}

/// 面が本の字体のものか。
pub(crate) fn is_book_face(face: &cosmic_text::fontdb::FaceInfo) -> bool {
    face.families
        .iter()
        .any(|(name, _)| name == BOOK_FAMILY_MARKER)
}

/// 本の字体 1 つ（1 つのファイル）の、データベースでの登録。
#[derive(Clone)]
pub(crate) struct BookFont {
    /// データベースの面につけた内部の家族名。
    pub(crate) internal: String,
    /// 最初の面の太さと、斜体か。`@font-face` に指定が無いときに使う。
    pub(crate) weight: u16,
    pub(crate) italic: bool,
    /// データベースに入れた面（TTC なら複数）。
    pub(crate) ids: Vec<cosmic_text::fontdb::ID>,
    /// この字体を借りている [`FontLease`] の数。0 になったら面を外す。
    pub(crate) refs: usize,
}

/// 本の字体を借りている印。session が 1 つ、組んだ各ページが 1 つずつ持ち、最後の持ち手が
/// 落ちたときに、借りた字体の参照を 1 つずつ返して、0 になった字体の面を外す。
///
/// 持ち手は `Arc` で共有するので、ページを複製しても、session を先に落としても、ページが
/// 残る間は字体が残る。
pub(crate) struct FontLease {
    fonts: Fonts,
    /// 借りた字体。1 つの印で同じ字体を 2 度は借りない。
    keys: Vec<FontKey>,
}

impl FontLease {
    pub(crate) fn new(fonts: &Fonts) -> Self {
        Self {
            fonts: fonts.clone(),
            keys: Vec::new(),
        }
    }

    pub(crate) fn holds(&self, key: &FontKey) -> bool {
        self.keys.contains(key)
    }

    /// 参照を 1 つ借りた字体を、返す印に足す。
    pub(crate) fn add(&mut self, key: FontKey) {
        self.keys.push(key);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// 借りている字体。
    pub(crate) fn keys(&self) -> &[FontKey] {
        &self.keys
    }
}

impl Drop for FontLease {
    /// 巻き戻しの途中でも呼ばれるので、失敗しても panic を重ねない。
    fn drop(&mut self) {
        if self.keys.is_empty() {
            return;
        }
        let keys = std::mem::take(&mut self.keys);
        let fonts = &self.fonts;
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            fonts.release_book_fonts(&keys);
        }));
    }
}

/// FNV-1a 64。バイト列の指紋で、実行のたびに同じ値になる。
pub(crate) fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

pub(crate) fn font_key(bytes: &[u8]) -> FontKey {
    (fnv1a64(bytes), bytes.len())
}

/// 同じバイト列は同じ名前になり、別のバイト列は（64 ビットの衝突を除いて）別の名前になる。
pub(crate) fn internal_family_name(key: FontKey) -> String {
    format!("{BOOK_FAMILY_PREFIX}{:016x}-{:x}", key.0, key.1)
}

/// 利用者が `load_user_font_*` で足した字体 1 つ。
pub(crate) struct UserFont {
    /// 最初の家族名。
    pub(crate) family: String,
    /// データベースに入れた面（TTC なら複数）。システムの字体の鍵から外すために覚える。
    pub(crate) ids: Vec<cosmic_text::fontdb::ID>,
}

pub(crate) struct FontState {
    pub(crate) system: FontSystem,
    /// The worker font systems no layout is using now. A layout takes what it
    /// needs and puts them back when it ends normally; one that finds the
    /// pool empty builds its own and never waits.
    pub(crate) layout_workers: Option<WorkerPool>,
    /// 利用者が足した字体。同じ字体を 2 度足しても面を二重に登録しない。
    pub(crate) loaded_fonts: HashMap<FontKey, UserFont>,
    /// 本の字体。中身が同じ字体は、何冊の本が使っても面を 1 つだけ、内部の家族名で登録する。
    pub(crate) book_fonts: HashMap<FontKey, BookFont>,
    /// 字体のデータベースに面を足した・外したときだけ増える番号。作業者の写しが古いかは、
    /// 写しを取ったときの番号と比べて見分ける。面を足さなかった・外さなかった（読めない字体、
    /// 登録済みの字体、参照の数の増減）ときは増やさない。
    pub(crate) generation: u64,
    /// システムと利用者の字体の環境の鍵。システムの字体と利用者の字体が変わるときだけ作り直す
    /// （本の字体は鍵に入れないので、本の字体の出入りでは変わらない）。
    pub(crate) environment_key: FontEnvironmentKey,
    /// The scaling context of swash. A glyph is drawn without keeping the image in swash's own
    /// cache, which has no limit; what is kept is in `glyphs`.
    scale_context: ScaleContext,
    /// The faces a glyph was drawn from, with the key swash tells them apart by. A face that
    /// cannot be read is remembered as `None`. Forgotten with the glyph images of the face.
    render_fonts: HashMap<cosmic_text::fontdb::ID, Option<RenderFont>>,
    glyphs: GlyphCache,
}

/// What a glyph image is looked up by: the face, the glyph, the size in device pixels (as bits),
/// the weight and the flags. Two glyphs with the same key are drawn the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct GlyphKey {
    font_id: cosmic_text::fontdb::ID,
    glyph_id: u16,
    size_bits: u32,
    weight: u16,
    flags: GlyphFlags,
}

/// A face as swash needs it: the loaded face (it keeps the bytes), the offset of the face in them
/// and the key that swash keeps what it computed for the face under.
struct RenderFont {
    font: Arc<cosmic_text::Font>,
    offset: u32,
    key: swash::CacheKey,
}

impl RenderFont {
    fn new(system: &mut FontSystem, id: cosmic_text::fontdb::ID) -> Option<Self> {
        let (font, index) = loaded_face(system, id)?;
        let font_ref = swash::FontRef::from_index(font.data(), index as usize)?;
        let (offset, key) = (font_ref.offset, font_ref.key);
        Some(Self { font, offset, key })
    }

    fn font_ref(&self) -> swash::FontRef<'_> {
        swash::FontRef {
            data: self.font.data(),
            offset: self.offset,
            key: self.key,
        }
    }
}

/// The loaded face and its index in the font file. A face that is read from a file is mapped into
/// memory the first time it is asked for, which is why this takes the `FontSystem` mutably.
pub(crate) fn loaded_face(
    system: &mut FontSystem,
    id: cosmic_text::fontdb::ID,
) -> Option<(Arc<cosmic_text::Font>, u32)> {
    let face = system.db().face(id)?;
    let (index, weight) = (face.index, face.weight);
    Some((system.get_font(id, weight)?, index))
}

/// The range of the `wght` axis of a face, or `None` for a face without the axis (or one that
/// cannot be read).
pub(crate) fn weight_axis_of(
    system: &mut FontSystem,
    id: cosmic_text::fontdb::ID,
) -> Option<(f32, f32)> {
    use skrifa::{FontRef, MetadataProvider as _, Tag};
    let (font, index) = loaded_face(system, id)?;
    let font = FontRef::from_index(font.data(), index).ok()?;
    let axis = font
        .axes()
        .iter()
        .find(|axis| axis.tag() == Tag::new(b"wght"))?;
    Some((axis.min_value(), axis.max_value()))
}

/// The glyph a face gives to `ch` in its character map, before any substitution (`0` when it has none).
pub(crate) fn cmap_glyph_of(
    system: &mut FontSystem,
    id: cosmic_text::fontdb::ID,
    ch: char,
) -> Option<u16> {
    use skrifa::{FontRef, MetadataProvider as _};
    let (font, index) = loaded_face(system, id)?;
    let font = FontRef::from_index(font.data(), index).ok()?;
    Some(
        font.charmap()
            .map(ch)
            .map_or(0, |glyph| glyph.to_u32() as u16),
    )
}

/// What [`Fonts`] remembers of drawn glyphs, with a ceiling.
///
/// The oldest image goes first. A glyph that was drawn and came out empty
/// (a space) or unusable is remembered as `None`, so it is not drawn again.
struct GlyphCache {
    images: HashMap<GlyphKey, Option<GlyphImage>>,
    /// The keys in the order they were added; every key of `images` is here once.
    order: VecDeque<GlyphKey>,
    bytes: usize,
    max_bytes: usize,
    max_entries: usize,
}

/// The most bytes of glyph images [`Fonts`] keeps (the pixels, plus
/// [`GLYPH_ENTRY_BYTES`] for each image).
const MAX_GLYPH_CACHE_BYTES: usize = 64 * 1024 * 1024;
/// The most glyph images [`Fonts`] keeps. A few thousand are enough for a
/// page of Japanese text at one size; this is room for several sizes and fonts.
const MAX_GLYPH_CACHE_ENTRIES: usize = 32 * 1024;
/// What an image costs besides its pixels (the key, the map and the queue).
const GLYPH_ENTRY_BYTES: usize = 128;

impl GlyphCache {
    fn new() -> Self {
        Self::with_ceiling(MAX_GLYPH_CACHE_BYTES, MAX_GLYPH_CACHE_ENTRIES)
    }

    fn with_ceiling(max_bytes: usize, max_entries: usize) -> Self {
        Self {
            images: HashMap::new(),
            order: VecDeque::new(),
            bytes: 0,
            max_bytes,
            max_entries,
        }
    }

    fn cost(image: &Option<GlyphImage>) -> usize {
        GLYPH_ENTRY_BYTES + image.as_ref().map_or(0, |i| i.data.len())
    }

    fn insert(&mut self, key: GlyphKey, image: Option<GlyphImage>) {
        let cost = Self::cost(&image);
        // One image larger than the whole budget is drawn but not kept.
        if cost > self.max_bytes {
            return;
        }
        while !self.order.is_empty()
            && (self.bytes + cost > self.max_bytes || self.order.len() >= self.max_entries)
        {
            if let Some(old) = self.order.pop_front() {
                if let Some(gone) = self.images.remove(&old) {
                    self.bytes -= Self::cost(&gone);
                }
            }
        }
        if self.images.insert(key, image).is_none() {
            self.order.push_back(key);
        }
        self.bytes += cost;
    }

    /// 外した字体の画像だけを捨てる。ほかの字体の画像と、その順番は残す。
    fn forget_fonts(&mut self, gone: &[cosmic_text::fontdb::ID]) {
        let before = self.images.len();
        self.images.retain(|key, image| {
            let keep = !gone.contains(&key.font_id);
            if !keep {
                self.bytes -= Self::cost(image);
            }
            keep
        });
        if self.images.len() != before {
            let images = &self.images;
            self.order.retain(|key| images.contains_key(key));
        }
    }

    fn clear(&mut self) {
        self.images.clear();
        self.order.clear();
        self.bytes = 0;
    }
}

/// The most pixels the image of one glyph may have. A glyph can only get this
/// large from a font size close to the largest page, so it never shows up in
/// a book that is laid out for a screen.
const MAX_GLYPH_PIXELS: u64 = 16 * 1024 * 1024;

/// The largest size, in device pixels, that a glyph is drawn at. A glyph of
/// this size is already past [`MAX_GLYPH_PIXELS`], so a larger one is refused
/// before the font code is asked: what the rasteriser does with a size near
/// the end of the `f32` range is not the same on every system.
const MAX_GLYPH_DEVICE_SIZE: f32 = 16_384.0;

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

/// A scaler for the face, at the size and the weight of the key (a `wght` axis is set to the
/// weight, kept inside its range).
fn scaler<'a>(
    context: &'a mut ScaleContext,
    font: swash::FontRef<'a>,
    key: &GlyphKey,
) -> swash::scale::Scaler<'a> {
    let wght = swash::Tag::from_be_bytes(*b"wght");
    let mut builder = context
        .builder(font)
        .size(f32::from_bits(key.size_bits))
        .hint(!key.flags.contains(GlyphFlags::DISABLE_HINTING));
    if let Some(axis) = font.variations().find_by_tag(wght) {
        builder = builder.normalized_coords(font.variations().normalized_coords([(
            wght,
            f32::from(key.weight).clamp(axis.min_value(), axis.max_value()),
        )]));
    }
    builder.build()
}

/// The slant of a glyph drawn for a face that has no italic.
fn fake_italic() -> Transform {
    Transform::skew(Angle::from_degrees(14.0), Angle::from_degrees(0.0))
}

/// Draws a glyph: a colour outline with the first palette, then a colour bitmap of the best
/// fit, then the outline.
fn render_image(
    context: &mut ScaleContext,
    font: &RenderFont,
    key: &GlyphKey,
) -> Option<swash::scale::image::Image> {
    let mut scaler = scaler(context, font.font_ref(), key);
    Render::new(&[
        Source::ColorOutline(0),
        Source::ColorBitmap(StrikeWith::BestFit),
        Source::Outline,
    ])
    .format(Format::Alpha)
    .offset(Vector::new(0.0, 0.0))
    .transform(
        key.flags
            .contains(GlyphFlags::FAKE_ITALIC)
            .then(fake_italic),
    )
    .render(&mut scaler, key.glyph_id)
}

/// The commands of the outline of a glyph (used to size it before it is drawn).
fn outline_commands(
    context: &mut ScaleContext,
    font: &RenderFont,
    key: &GlyphKey,
) -> Option<Box<[Command]>> {
    use swash::zeno::PathData as _;
    let mut scaler = scaler(context, font.font_ref(), key);
    let mut outline = scaler
        .scale_outline(key.glyph_id)
        .or_else(|| scaler.scale_color_outline(key.glyph_id))?;
    if key.flags.contains(GlyphFlags::FAKE_ITALIC) {
        outline.transform(&fake_italic());
    }
    let commands: Box<[Command]> = outline.path().commands().collect();
    Some(commands)
}

/// 字体の環境の鍵のうち、システムの字体の部分。家族名・太さ・傾き・幅・面の番号・等幅か・PostScript 名を面ごとに混ぜてから、
/// 面の並びに依らないよう整列して使う。字体の中身は読まない（読まずに長さが分からない物があるので）。
/// 本の字体と、利用者が足した字体（そちらは中身で見分ける）は含めない。
///
/// 字体のデータベースの型に触れるのはこの関数と `environment_key_of` だけにする。
fn system_faces_key(system: &FontSystem, user: &HashMap<FontKey, UserFont>, h: &mut KeyWriter) {
    use cosmic_text::fontdb::Style;
    let mut faces: Vec<u64> = system
        .db()
        .faces()
        .filter(|face| {
            !is_book_face(face) && !user.values().any(|font| font.ids.contains(&face.id))
        })
        .map(|face| {
            let mut f = KeyWriter::new();
            let mut names: Vec<&str> = face.families.iter().map(|(n, _)| n.as_str()).collect();
            names.sort_unstable();
            names.dedup();
            f.usize(names.len());
            for name in names {
                f.str(name);
            }
            f.u64(u64::from(face.weight.0));
            f.u8(match face.style {
                Style::Normal => 0,
                Style::Italic => 1,
                Style::Oblique => 2,
            });
            f.u8(face.stretch as u8);
            f.u64(u64::from(face.index));
            f.u8(u8::from(face.monospaced));
            // 代わりの字体の順位づけに使われる名前（絵文字の字体の判定）。
            f.str(&face.post_script_name);
            f.finish()
        })
        .collect();
    faces.sort_unstable();
    h.usize(faces.len());
    for face in faces {
        h.u64(face);
    }
}

/// システムと利用者の字体の環境の鍵を作る。システムか利用者の字体が変わるたびに `FontState` が
/// 作り直す。
fn environment_key_of(
    system: &FontSystem,
    user: &HashMap<FontKey, UserFont>,
) -> FontEnvironmentKey {
    let mut h = KeyWriter::new();
    h.str("font-environment");
    // 代わりの字体の選び方が、ロケールで変わる（漢字の字体の地域の割り当て）。
    h.str(system.locale());
    system_faces_key(system, user, &mut h);
    // 総称の家族名（serif などの行き先）。面が同じでも行き先が違えば、選ばれる字体が変わる。
    {
        use cosmic_text::fontdb::Family;
        let db = system.db();
        for family in [
            Family::Serif,
            Family::SansSerif,
            Family::Monospace,
            Family::Cursive,
            Family::Fantasy,
        ] {
            h.str(db.family_name(&family));
        }
    }
    // 利用者の字体は、面の番号の順に混ぜる。同じ点数の字体は面の番号の小さいほうが選ばれるので、
    // 足した順（番号の順）が違えば組みが変わりうる。番号は同じ Engine の中でだけ比べる。
    let mut users: Vec<(cosmic_text::fontdb::ID, FontKey)> = user
        .iter()
        .filter_map(|(key, font)| font.ids.iter().min().map(|id| (*id, *key)))
        .collect();
    users.sort_unstable();
    h.usize(users.len());
    for (_, (hash, len)) in users {
        h.u64(hash);
        h.usize(len);
    }
    FontEnvironmentKey(h.finish())
}

impl FontState {
    /// 鍵を作り直す。システムの字体か利用者の字体が変わったあとに呼ぶ。
    pub(crate) fn refresh_environment_key(&mut self) {
        self.environment_key = environment_key_of(&self.system, &self.loaded_fonts);
    }
}

impl Fonts {
    pub(crate) fn new(system: FontSystem) -> Self {
        let environment_key = environment_key_of(&system, &HashMap::new());
        Self {
            shared: Arc::new(Mutex::new(FontState {
                system,
                layout_workers: None,
                loaded_fonts: HashMap::new(),
                book_fonts: HashMap::new(),
                generation: 0,
                environment_key,
                scale_context: ScaleContext::new(),
                render_fonts: HashMap::new(),
                glyphs: GlyphCache::new(),
            })),
        }
    }

    /// システムと利用者の字体の環境の鍵。`Fonts::lock` を持ったまま呼ばない（ここで同じ錠を取るので、
    /// 持ったまま呼ぶと固まる）。
    pub(crate) fn environment_key(&self) -> FontEnvironmentKey {
        self.lock().environment_key
    }

    /// システムと利用者の字体に、本が借りている字体（`books`）を足した環境の鍵。本の字体が無ければ、
    /// システムと利用者の字体の鍵のまま。`Fonts::lock` を持ったまま呼ばない（`environment_key` と同じ）。
    pub(crate) fn environment_key_with(&self, books: &[FontKey]) -> FontEnvironmentKey {
        let base = self.environment_key();
        if books.is_empty() {
            return base;
        }
        let mut books = books.to_vec();
        books.sort_unstable();
        books.dedup();
        let mut h = KeyWriter::new();
        h.str("font-environment-with-book-fonts");
        h.u64(base.0);
        h.usize(books.len());
        for (hash, len) in books {
            h.u64(hash);
            h.usize(len);
        }
        FontEnvironmentKey(h.finish())
    }

    /// Take the lock. This is the only place that does, and it ignores
    /// poisoning: a panic while the lock was held (a caught panic inside a
    /// layout, or inside a release of fonts, which changes the state only
    /// after everything that can fail has been done) leaves a font database
    /// that is whole, and glyph caches that can be rebuilt, so the data is
    /// still sound and refusing it would make every glyph of every later page
    /// fail to draw.
    pub(crate) fn lock(&self) -> MutexGuard<'_, FontState> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 組める字体があるか。システムや利用者の字体の面があるか、組む本が自分の字体を持つとき（`own`）。
    /// 本の字体は、その本の `font-family` で名指しされたときしか使わないので、ほかの本の字体は数えない。
    pub(crate) fn has_fonts(&self, own: bool) -> bool {
        own || self
            .lock()
            .system
            .db()
            .faces()
            .any(|face| !is_book_face(face))
    }

    /// 借りていた本の字体の参照を返し、参照が 0 になった字体の面を外す。
    ///
    /// 面を外すときは、残す面だけの新しい `FontSystem` を先に組んでから入れ替える（途中で
    /// 失敗しても、元のままが残る）。字形の画像は外した字体の分だけ捨てる。置き場の作業者は、外した面に
    /// 等幅のものがあるときだけ、世代を進めて捨てる。古い `FontSystem` と作業者は、ロックの外で落とす。
    pub(crate) fn release_book_fonts(&self, keys: &[FontKey]) {
        let stale_workers;
        let old_system;
        {
            let mut state = self.lock();
            // 参照が 0 になる字体と、その面を調べる。ここではまだ何も変えない。
            let gone: Vec<FontKey> = keys
                .iter()
                .filter(|key| state.book_fonts.get(key).is_some_and(|font| font.refs <= 1))
                .copied()
                .collect();
            let gone_ids: Vec<cosmic_text::fontdb::ID> = gone
                .iter()
                .flat_map(|key| state.book_fonts[key].ids.iter().copied())
                .collect();
            let new_system = (!gone_ids.is_empty()).then(|| {
                let mut db = state.system.db().clone();
                for id in &gone_ids {
                    db.remove_face(*id);
                }
                new_font_system(state.system.locale().to_string(), db)
            });
            #[cfg(test)]
            crate::book::fault::check("font_release");
            // ここから先は失敗しない。
            for key in keys {
                if let Some(font) = state.book_fonts.get_mut(key) {
                    font.refs = font.refs.saturating_sub(1);
                }
            }
            for key in &gone {
                state.book_fonts.remove(key);
            }
            match new_system {
                Some(system) => {
                    // 作業者の写しは、外した面を持ったままでよい。本の面は代わりの字体に選ばれず、家族名も
                    // 本ごとに別なので、使われないから。ただし総称の `monospace` は、データベースの等幅の面を
                    // 全部見るので、等幅の面を外したときだけは、作業者を捨てて世代を進める。
                    let monospaced = gone_ids.iter().any(|id| {
                        state
                            .system
                            .db()
                            .face(*id)
                            .is_some_and(|face| face.monospaced)
                    });
                    if monospaced {
                        stale_workers = state.layout_workers.take();
                        state.generation += 1;
                    } else {
                        stale_workers = None;
                    }
                    old_system = Some(std::mem::replace(&mut state.system, system));
                    state.glyphs.forget_fonts(&gone_ids);
                    for id in &gone_ids {
                        state.render_fonts.remove(id);
                    }
                }
                None => {
                    stale_workers = None;
                    old_system = None;
                }
            }
        }
        drop(stale_workers);
        drop(old_system);
    }

    /// 登録済みの本の字体の参照を 1 つ借りて返す。無ければ `None`。
    pub(crate) fn acquire_book_font(&self, key: FontKey) -> Option<BookFont> {
        let mut state = self.lock();
        let font = state.book_fonts.get_mut(&key)?;
        font.refs += 1;
        Some(font.clone())
    }

    /// 登録済みの本の字体を、参照を借りずに返す。
    pub(crate) fn book_font(&self, key: FontKey) -> Option<BookFont> {
        self.lock().book_fonts.get(&key).cloned()
    }

    /// 可変の本の字体の `wght` 軸の範囲。可変でなければ `None`。
    pub(crate) fn weight_axis(&self, font: &BookFont) -> Option<(u16, u16)> {
        let id = *font.ids.first()?;
        let mut state = self.lock();
        let (lo, hi) = weight_axis_of(&mut state.system, id)?;
        Some((lo.ceil() as u16, hi.floor() as u16))
    }

    /// 本の字体を、内部の家族名で字体のデータベースに登録して、参照を 1 つ借りる。同じ中身の字体が
    /// 登録済みなら、面は足さず参照だけを借りる。読めない字体は `None`。
    ///
    /// 面は一時のデータベースで読み、家族名だけを内部の名前に替えて本体へ入れる。
    /// 家族名で引くと、前に開いた別の本の字体と取り違えないようにするため。
    pub(crate) fn add_book_font(&self, key: FontKey, sfnt: Arc<Vec<u8>>) -> Option<BookFont> {
        use cosmic_text::fontdb::{Database, Language, Source, Style};
        if let Some(known) = self.acquire_book_font(key) {
            return Some(known);
        }
        let mut scratch = Database::new();
        let ids = scratch.load_font_source(Source::Binary(sfnt));
        let mut faces: Vec<_> = ids
            .iter()
            .filter_map(|id| scratch.face(*id).cloned())
            .collect();
        let first = faces.first()?;
        first.families.first()?;
        let (weight, italic) = (first.weight.0, first.style != Style::Normal);
        let internal = internal_family_name(key);
        for face in &mut faces {
            face.families = vec![
                (internal.clone(), Language::English_UnitedStates),
                (
                    BOOK_FAMILY_MARKER.to_string(),
                    Language::English_UnitedStates,
                ),
            ];
        }
        let mut state = self.lock();
        // 別のスレッドが先に登録したときは、その登録の参照を借りる。
        if let Some(known) = state.book_fonts.get_mut(&key) {
            known.refs += 1;
            return Some(known.clone());
        }
        let ids = faces
            .into_iter()
            .map(|face| state.system.db_mut().push_face_info(face))
            .collect();
        state.generation += 1;
        let font = BookFont {
            internal,
            weight,
            italic,
            ids,
            refs: 1,
        };
        state.book_fonts.insert(key, font.clone());
        Some(font)
    }

    /// The image of one glyph drawn at `scale` device pixels per page unit
    /// (remembered inside for the next call).
    ///
    /// A page is laid out in page units (CSS pixels), and `scale` is what a
    /// renderer multiplies them by to get device pixels: `1.0` draws the glyph
    /// at its font size in pixels, `2.0` at twice that. The glyph is drawn at
    /// the scaled size, not drawn at one size and stretched, so a larger scale
    /// gives a sharper image. Put the image on the page at
    /// [`GlyphPlacement::image_position`](crate::GlyphPlacement::image_position),
    /// which uses the scale kept in the image.
    ///
    /// Returns `None` when `scale` is not a number from [`MIN_SCALE`] to
    /// [`MAX_SCALE`], when the font is not in these `Fonts`, when the glyph
    /// is empty (a space), for sub-pixel images, which Hayate Kumihan does
    /// not use, and when the image would have more than 16 Mpx (a glyph as
    /// large as that is not worth drawing, and its bitmap alone would take
    /// 16 MB to 64 MB), or when the size on the device is over 16,384 px. A renderer skips a glyph that has no image.
    pub fn glyph_image(&self, glyph: &GlyphPlacement, scale: f32) -> Option<GlyphImage> {
        if !is_valid_scale(scale) {
            return None;
        }
        // The font code is given sizes and glyph numbers that a book chose; a
        // panic in it is an empty glyph, not a crashed renderer.
        crate::book::guarded_default(|| self.glyph_image_unguarded(glyph, scale))
    }

    fn glyph_image_unguarded(&self, glyph: &GlyphPlacement, scale: f32) -> Option<GlyphImage> {
        let device_size = glyph.font_size * scale;
        if !device_size.is_finite() || device_size > MAX_GLYPH_DEVICE_SIZE {
            return None;
        }
        let key = GlyphKey {
            font_id: glyph.font_id.0,
            glyph_id: glyph.glyph_id,
            size_bits: device_size.to_bits(),
            weight: glyph.weight.0,
            flags: glyph.flags,
        };
        let mut state = self.lock();
        let FontState {
            system,
            scale_context,
            render_fonts,
            glyphs,
            ..
        } = &mut *state;
        if let Some(image) = glyphs.images.get(&key) {
            return image.clone().map(|image| GlyphImage {
                scale_bits: scale.to_bits(),
                ..image
            });
        }
        #[cfg(test)]
        crate::book::fault::check("glyph");
        let font = render_fonts
            .entry(key.font_id)
            .or_insert_with(|| RenderFont::new(system, key.font_id))
            .as_ref();
        // Size the outline before drawing it: the bitmap is allocated whole,
        // and an allocation that fails ends the process, which no guard can stop.
        let commands = font.and_then(|font| outline_commands(scale_context, font, &key));
        if commands
            .as_deref()
            .and_then(outline_pixels)
            .is_some_and(|pixels| pixels > MAX_GLYPH_PIXELS)
        {
            return None;
        }
        let image = font
            .and_then(|font| render_image(scale_context, font, &key))
            .and_then(|image| {
                // An image with no pixels is an empty glyph, however it came about
                // (a size so large that the rasteriser's box collapses to nothing).
                let pixels = u64::from(image.placement.width) * u64::from(image.placement.height);
                if pixels == 0 || pixels > MAX_GLYPH_PIXELS {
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
                    data: image.data.into(),
                    scale_bits: scale.to_bits(),
                })
            });
        glyphs.insert(key, image.clone());
        image
    }

    /// Forget every glyph image that is remembered, to give the memory back.
    /// The next [`Fonts::glyph_image`] draws the glyph again.
    ///
    /// The images are remembered up to 32,768 images or 64 MiB (the counts are
    /// in [`EngineStats::glyph_cache_images`] and
    /// [`EngineStats::glyph_cache_bytes`]); past that the oldest are
    /// forgotten first, so calling this is never needed to stay within
    /// memory. Laying out a chapter does **not** drop the glyph images, so a
    /// reader that lays out chapter after chapter does not draw the same
    /// glyphs again each time.
    ///
    /// [`EngineStats::glyph_cache_images`]: crate::EngineStats::glyph_cache_images
    /// [`EngineStats::glyph_cache_bytes`]: crate::EngineStats::glyph_cache_bytes
    pub fn clear_glyph_cache(&self) {
        self.lock().glyphs.clear();
    }

    /// How many glyph images are remembered and how many bytes they take
    /// (the pixels, and a fixed amount for each image). Both stay under a
    /// ceiling (32,768 images and 64 MiB): when it is reached, the oldest
    /// images are forgotten first.
    pub(crate) fn glyph_cache_size(&self) -> (usize, usize) {
        let state = self.lock();
        (state.glyphs.order.len(), state.glyphs.bytes)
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
        use crate::{Book, Engine, LayoutSettings};
        let engine = Engine::new();
        let book = Book::from_html("<h1>Title</h1><p>Hello, world.</p>", "t").unwrap();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap()
            .pages;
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
        use crate::{Book, Engine, LayoutSettings};
        let engine = Engine::new();
        let book = Book::from_html("<h1>Title</h1><p>Hello, world.</p>", "t").unwrap();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap()
            .pages;
        let fonts = engine.fonts();
        let mut masks = 0;
        for item in pages.iter().flat_map(|page| &page.items) {
            if let DisplayItem::Glyph(g) = item {
                if let Some(image) = fonts.glyph_image(g, 1.0) {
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
        use crate::{Book, Engine, LayoutSettings};
        let engine = Engine::new();
        let book = Book::from_html("<p>Hello</p>", "t").unwrap();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap()
            .pages;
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
            fonts.glyph_image(&g, 1.0)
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
        // whatever the size, an image that comes back has pixels and stays within the cap
        for size in [
            0.0,
            -1.0,
            -200.0,
            1.0,
            5_000.0,
            1e6,
            1e10,
            1e20,
            1e30,
            f32::MAX,
            f32::MIN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NAN,
        ] {
            if let Some(image) = sized(size) {
                let pixels = u64::from(image.width) * u64::from(image.height);
                assert!(
                    pixels > 0 && pixels <= MAX_GLYPH_PIXELS,
                    "size {size}: {}x{}",
                    image.width,
                    image.height
                );
            }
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

    fn key(glyph_id: u16) -> GlyphKey {
        GlyphKey {
            font_id: cosmic_text::fontdb::ID::dummy(),
            glyph_id,
            size_bits: 20.0f32.to_bits(),
            weight: 400,
            flags: GlyphFlags::empty(),
        }
    }

    fn image(bytes: usize) -> Option<GlyphImage> {
        Some(GlyphImage {
            kind: GlyphImageKind::Mask,
            left: 0,
            top: 0,
            width: bytes as u32,
            height: 1,
            data: vec![1; bytes].into(),
            scale_bits: 1.0f32.to_bits(),
        })
    }

    #[test]
    fn the_glyph_cache_forgets_the_oldest_first() {
        // room for 3 images of 100 bytes
        let mut cache = GlyphCache::with_ceiling(3 * (100 + GLYPH_ENTRY_BYTES), 1000);
        for id in 0..5 {
            cache.insert(key(id), image(100));
            assert!(cache.bytes <= cache.max_bytes);
        }
        assert_eq!(cache.order.len(), 3);
        assert_eq!(cache.images.len(), 3);
        assert!(!cache.images.contains_key(&key(0)));
        assert!(!cache.images.contains_key(&key(1)));
        assert!(cache.images.contains_key(&key(2)));
        assert!(cache.images.contains_key(&key(4)));
        // by count, too, and an empty glyph (a space) is remembered as `None`
        let mut cache = GlyphCache::with_ceiling(usize::MAX, 2);
        cache.insert(key(0), None);
        cache.insert(key(1), image(10));
        cache.insert(key(2), image(10));
        assert_eq!(cache.order.len(), 2);
        assert!(!cache.images.contains_key(&key(0)));
        assert_eq!(cache.bytes, 2 * GLYPH_ENTRY_BYTES + 20);
        // an image larger than the whole budget is not kept, and nothing is thrown out for it
        let mut cache = GlyphCache::with_ceiling(1000, 10);
        cache.insert(key(0), image(100));
        cache.insert(key(1), image(5000));
        assert_eq!(cache.order.len(), 1);
        assert!(cache.images.contains_key(&key(0)));
        cache.clear();
        assert_eq!(
            (cache.order.len(), cache.images.len(), cache.bytes),
            (0, 0, 0)
        );
    }

    #[test]
    fn glyph_images_are_counted_and_can_be_cleared() {
        use crate::display::DisplayItem;
        use crate::{Book, Engine, LayoutSettings};
        let engine = Engine::new();
        let book = Book::from_html("<p>Hello, world.</p>", "t").unwrap();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap()
            .pages;
        assert_eq!(engine.stats().glyph_cache_images, 0);
        let fonts = engine.fonts().clone();
        for item in pages.iter().flat_map(|page| &page.items) {
            if let DisplayItem::Glyph(g) = item {
                let _ = fonts.glyph_image(g, 1.0);
            }
        }
        let stats = engine.stats();
        assert!(stats.glyph_cache_images >= 8, "{stats:?}");
        assert!(stats.glyph_cache_bytes > stats.glyph_cache_images * GLYPH_ENTRY_BYTES);
        fonts.clear_glyph_cache();
        let stats = engine.stats();
        assert_eq!((stats.glyph_cache_images, stats.glyph_cache_bytes), (0, 0));
    }

    #[test]
    fn a_scale_that_is_not_a_scale_gives_no_image() {
        use crate::display::DisplayItem;
        use crate::{Book, Engine, LayoutSettings};
        let engine = Engine::new();
        let book = Book::from_html("<p>Hello</p>", "t").unwrap();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap()
            .pages;
        let glyph = pages
            .iter()
            .flat_map(|page| &page.items)
            .find_map(|item| match item {
                DisplayItem::Glyph(g) if g.ch == 'H' => Some(g.clone()),
                _ => None,
            })
            .expect("a glyph");
        let fonts = engine.fonts();
        for scale in [
            0.0,
            -1.0,
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::MAX,
            MAX_SCALE * 1.01,
            MIN_SCALE * 0.99,
        ] {
            assert!(fonts.glyph_image(&glyph, scale).is_none(), "{scale}");
        }
        // Nothing was remembered for them.
        assert_eq!(engine.stats().glyph_cache_images, 0);
        for scale in [MIN_SCALE, 0.5, 1.0, 1.25, 1.5, 2.0, 3.0, MAX_SCALE] {
            if let Some(image) = fonts.glyph_image(&glyph, scale) {
                assert_eq!(image.scale(), scale);
            }
        }
    }

    /// The same size of glyph is one image whichever way the size is reached: a
    /// font size of 20 at the scale 2 and a font size of 40 at the scale 1 share
    /// an entry, and each call is given the scale it asked for.
    #[test]
    fn glyphs_of_one_device_size_share_an_image_and_each_has_its_scale() {
        use crate::display::DisplayItem;
        use crate::{Book, Engine, LayoutSettings};
        let engine = Engine::new();
        let book = Book::from_html("<p>Hello</p>", "t").unwrap();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap()
            .pages;
        let glyph = pages
            .iter()
            .flat_map(|page| &page.items)
            .find_map(|item| match item {
                DisplayItem::Glyph(g) if g.ch == 'H' => Some(g.clone()),
                _ => None,
            })
            .expect("a glyph");
        let fonts = engine.fonts();
        let mut small = glyph.clone();
        small.font_size = glyph.font_size / 2.0;
        let twice = fonts.glyph_image(&small, 2.0).expect("an image");
        let after_one = engine.stats().glyph_cache_images;
        let once = fonts.glyph_image(&glyph, 1.0).expect("an image");
        assert_eq!(engine.stats().glyph_cache_images, after_one, "one entry");
        assert_eq!((twice.scale(), once.scale()), (2.0, 1.0));
        assert_eq!(twice.data(), once.data());
        // and again, from the cache, the scale is the one asked for
        assert_eq!(fonts.glyph_image(&small, 2.0).unwrap().scale(), 2.0);
        assert_eq!(fonts.glyph_image(&glyph, 1.0).unwrap().scale(), 1.0);
    }

    /// Drawing the same page at two scales over and over keeps the images of
    /// those two scales and no more, and drawing at many scales stays under
    /// the ceiling of the cache.
    #[test]
    fn alternating_scales_do_not_grow_the_glyph_cache() {
        use crate::display::DisplayItem;
        use crate::{Book, Engine, LayoutSettings};
        let engine = Engine::new();
        let book = Book::from_html("<p>Hello, world. 東京の朝は早い。</p>", "t").unwrap();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap()
            .pages;
        let fonts = engine.fonts().clone();
        let draw_all = |scale: f32| {
            for item in pages.iter().flat_map(|page| &page.items) {
                if let DisplayItem::Glyph(g) = item {
                    let _ = fonts.glyph_image(g, scale);
                }
            }
        };
        draw_all(1.0);
        draw_all(2.0);
        let settled = engine.stats();
        assert!(settled.glyph_cache_images >= 16, "{settled:?}");
        for _ in 0..400 {
            draw_all(1.0);
            draw_all(2.0);
        }
        let after = engine.stats();
        assert_eq!(
            (after.glyph_cache_images, after.glyph_cache_bytes),
            (settled.glyph_cache_images, settled.glyph_cache_bytes),
            "the cache grew while two scales alternated"
        );
        // Many different scales: more images, never past the ceiling.
        for i in 0..300 {
            draw_all(1.0 + i as f32 * 0.01);
        }
        let many = engine.stats();
        assert!(many.glyph_cache_images > settled.glyph_cache_images);
        assert!(
            many.glyph_cache_images <= MAX_GLYPH_CACHE_ENTRIES,
            "{many:?}"
        );
        assert!(many.glyph_cache_bytes <= MAX_GLYPH_CACHE_BYTES, "{many:?}");
    }

    #[test]
    fn a_panic_while_drawing_a_glyph_is_an_empty_glyph() {
        use crate::display::DisplayItem;
        use crate::{book, Book, Engine, LayoutSettings};
        let engine = Engine::new();
        let book = Book::from_html("<p>Hello</p>", "t").unwrap();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap()
            .pages;
        let glyph = pages
            .iter()
            .flat_map(|page| &page.items)
            .find_map(|item| match item {
                DisplayItem::Glyph(g) if g.ch == 'H' => Some(g.clone()),
                _ => None,
            })
            .expect("a glyph");
        let fonts = engine.fonts();
        book::fault::arm("glyph");
        let failed = fonts.glyph_image(&glyph, 1.0);
        book::fault::disarm();
        assert!(failed.is_none());
        // the failure was not remembered, and the lock still works
        assert_eq!(engine.stats().glyph_cache_images, 0);
        assert!(fonts.glyph_image(&glyph, 1.0).is_some());
    }

    #[test]
    fn glyphs_still_draw_after_a_panic_inside_a_layout() {
        use crate::display::DisplayItem;
        use crate::{book, Book, Engine, LayoutSettings};
        let engine = Engine::new();
        let book = Book::from_html("<h1>Title</h1><p>Hello, world.</p>", "t").unwrap();
        // The fault fires while the font lock is held, which poisons it.
        book::fault::arm("layout");
        let failed = engine
            .session(book.clone())
            .unwrap()
            .layout(&LayoutSettings::default());
        book::fault::disarm();
        // A chapter that panics is replaced by a page that says so, not returned as an error.
        assert!(failed.is_ok());
        assert!(engine.fonts().shared.is_poisoned());
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap()
            .pages;
        let drawn = pages
            .iter()
            .flat_map(|page| &page.items)
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) => engine.fonts().glyph_image(g, 1.0),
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
        use crate::{Book, Engine, LayoutSettings};
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Fonts>();
        let engine = Engine::new();
        let early = engine.fonts().clone();
        let book = Book::from_html("<p>Hello</p>", "t").unwrap();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap()
            .pages;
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
                .filter(|g| early.glyph_image(g, 1.0).is_some())
                .count()
        })
        .join()
        .unwrap();
        assert!(drawn > 0);
    }
}
