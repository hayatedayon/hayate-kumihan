//! The public types around fonts.
//!
//! The glyphs of the display list ([`Glyph`])
//! and the fonts a renderer needs ([`Fonts`]) are types of this crate; which
//! font library works inside is not visible from outside. A renderer gets the
//! image of a glyph from its placement and the [`Fonts`] with
//! [`Fonts::glyph_image`].

use std::borrow::Borrow;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};

use swash::scale::image::Content as SwashContent;
use swash::scale::outline::Outline;
use swash::scale::{ScaleContext, Source, StrikeWith};
use swash::zeno::{Command, Format, Mask, Origin, PathData, Scratch, Transform};

mod cblc;
pub(crate) mod cff_bound;
mod color_bitmap;
mod colr_v1;
#[cfg(feature = "color-glyphs")]
mod draw;
mod generic;
mod lazy;
mod outline;
mod outline_cost;
mod paint;
mod system;

/// 面 `id` が字 `c` の字形を持つか。面を読めなければ、持たないとする。
pub(crate) fn face_has_char(db: &fontdb::Database, id: fontdb::ID, c: char) -> bool {
    use skrifa::MetadataProvider as _;
    db.with_face_data(id, |data, index| {
        skrifa::FontRef::from_index(data, index).is_ok_and(|font| font.charmap().map(c).is_some())
    })
    .unwrap_or(false)
}

pub use outline::{GlyphOutline, PathCommand};

pub(crate) use generic::resolve_generic_families;
pub(crate) use lazy::{can_wait, expand, expanded_limit, LazyFont};
pub(crate) use system::{system_locale_and_db, Face, Font, FontSystem};

use crate::cache::KeyWriter;
use crate::display::{EffectsRef, Glyph, GlyphPlacement, Rect};
use crate::layout::hyphenate::Dictionaries;

/// Names the fonts a layout was made with, to tell a layout that can be kept
/// from one that must be made again.
///
/// Page boundaries depend on the fonts: the same book under the same settings
/// breaks at other places when a font is added, or when the machine has other
/// fonts. [`Engine::layout_environment_key`](crate::Engine::layout_environment_key)
/// and [`BookSession::layout_environment_key`](crate::BookSession::layout_environment_key)
/// give the key of the fonts now, [`Layout::layout_environment_key`](crate::Layout::layout_environment_key)
/// and [`PageLayout::layout_environment_key`](crate::PageLayout::layout_environment_key)
/// the key they were laid out with, and
/// [`PaginationCache`](crate::cache::PaginationCache) keeps it next to the book
/// and the settings.
///
/// Two keys are equal when the fonts that matter are the same: for each font
/// of the system, its family names, weight, style, width, face number (the
/// index inside a font collection), whether it is monospaced and its PostScript
/// name; the region whose glyph forms stand in for Han characters (Japan,
/// Korea, mainland China, Taiwan or Hong Kong, chosen from the locale of the
/// system); the families the generic names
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
/// Besides the fonts, the key covers the limits an
/// [`EngineBuilder`](crate::EngineBuilder) lowered
/// ([`max_display_items`](crate::EngineBuilder::max_display_items),
/// [`max_pages`](crate::EngineBuilder::max_pages)), because they can change the
/// pages: two engines with the same fonts and different limits give different
/// keys.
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
pub struct LayoutEnvironmentKey(pub(crate) u64);

/// Identifies one font (one face of a font file) inside one [`Fonts`].
///
/// An id of another [`Fonts`] (another `Engine`) cannot be compared with it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct FontId(pub(crate) fontdb::ID);

impl fmt::Debug for FontId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

/// Flags that change how a glyph is drawn.
///
/// What [`Fonts::glyph_image`], [`Fonts::glyph_outline`] and
/// [`Fonts::glyph_paint`] give has the flags and the weight of the glyph in it
/// already: a renderer that draws from them does not slant or embolden.
///
/// `bits()` can be stored and compared (`FAKE_ITALIC` is 1,
/// `DISABLE_HINTING` is 2, `PIXEL_FONT` is 4).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct GlyphFlags(u8);

impl GlyphFlags {
    /// Slant the glyph by 14 degrees: the run asks for italic and the face has none.
    /// A face of a book is italic when its `@font-face` rule says so, or, when the rule
    /// has no `font-style`, when its font does.
    pub const FAKE_ITALIC: Self = Self(1);
    /// Turn hinting off.
    pub const DISABLE_HINTING: Self = Self(2);
    /// Draw as a bitmap font.
    pub const PIXEL_FONT: Self = Self(4);
    /// まとまりの 2 つ目より後の字形（位置はまとまりの終わりで、長さ 0）。クレートの中だけで使い、
    /// `Glyph::flags` は落とす。表示項目の大きさを変えないために、ここに置く。
    /// 印は 1 バイトに収める（`Glyph` と `Glyph` の大きさに効く）。
    const CONTINUES_CLUSTER: Self = Self(1 << 6);
    /// 90 度回して描くとき、墨を列の中央に置く（縦組みのダッシュ・リーダー・罫線）。同じ字でも
    /// 欧文の中のものには付けず、基線でそろえる。`CONTINUES_CLUSTER` と同じく中だけで使う。
    const CENTRED_ACROSS: Self = Self(1 << 5);

    pub(crate) fn set_centred_across(&mut self, centred: bool) {
        self.0 =
            (self.0 & !Self::CENTRED_ACROSS.0) | if centred { Self::CENTRED_ACROSS.0 } else { 0 };
    }

    pub(crate) const fn centred_across(self) -> bool {
        self.contains(Self::CENTRED_ACROSS)
    }

    /// 整形で 1 まとまりになった字形の 2 つ目より後。前の字形との間で、行もページも分けない。
    pub(crate) const HELD: Self = Self(1 << 3);

    pub(crate) fn set_held(&mut self) {
        self.0 |= Self::HELD.0;
    }

    pub(crate) fn clear_held(&mut self) {
        self.0 &= !Self::HELD.0;
    }

    pub(crate) const fn held(self) -> bool {
        self.contains(Self::HELD)
    }

    /// `visibility: hidden` の字（場所だけがあり、指せない）。同じくクレートの中だけで使う。
    const HIDDEN: Self = Self(1 << 4);

    pub(crate) fn set_hidden(&mut self) {
        self.0 |= Self::HIDDEN.0;
    }

    /// 親文字の読みや圏点の字形（範囲は親文字のもの）。同じくクレートの中だけで使う。
    const OF_BASE: Self = Self(1 << 5);

    pub(crate) fn set_of_base(&mut self) {
        self.0 |= Self::OF_BASE.0;
    }

    pub(crate) fn set_continues_cluster(&mut self) {
        self.0 |= Self::CONTINUES_CLUSTER.0;
    }

    pub(crate) const fn continues_cluster(self) -> bool {
        self.contains(Self::CONTINUES_CLUSTER)
    }

    /// 描く欄のビットから、中で使う印も落とさずに作る。
    /// 描く欄の 8 の位は、ページと一緒に回した字の印で、ここの「分けない」の印ではない。
    pub(crate) const fn keep_all_bits(bits: u8) -> Self {
        Self(bits)
    }

    /// No flag set.
    pub const fn empty() -> Self {
        Self(0)
    }

    /// The flags as an integer.
    pub const fn bits(self) -> u32 {
        self.0 as u32
    }

    /// From an integer. Bits of unknown flags are dropped.
    pub const fn from_bits_truncate(bits: u32) -> Self {
        Self((bits & 7) as u8)
    }

    /// Whether every flag of `other` is set.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// Whether no flag is set.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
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
pub struct FontWeight(
    /// The weight on the CSS scale, 1 to 1000.
    pub u16,
);

/// Where a face that glyphs are drawn from comes from.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[non_exhaustive]
pub enum FaceSource {
    /// A font of the operating system.
    System,
    /// A font the app added with [`Engine::load_user_font_bytes`] or
    /// [`Engine::load_user_font_file`].
    ///
    /// [`Engine::load_user_font_bytes`]: crate::Engine::load_user_font_bytes
    /// [`Engine::load_user_font_file`]: crate::Engine::load_user_font_file
    User,
    /// A font embedded in a book.
    Book,
}

/// What is known about the face behind a [`FontId`], as
/// [`Fonts::face_info`] gives it. It holds no path of a file.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FaceInfo {
    family: String,
    weight: FontWeight,
    italic: bool,
    source: FaceSource,
}

impl FaceInfo {
    fn of(face: &fontdb::FaceInfo, source: FaceSource) -> Option<Self> {
        Some(Self {
            family: face.families.first()?.0.clone(),
            weight: FontWeight(face.weight.0),
            italic: face.style != fontdb::Style::Normal,
            source,
        })
    }

    /// The family name the font itself gives (for a font of a book, not the
    /// name its `@font-face` rule gives).
    pub fn family(&self) -> &str {
        &self.family
    }

    /// The weight the face says it has. A variable font can be drawn with
    /// another weight, which the glyph tells.
    pub fn weight(&self) -> FontWeight {
        self.weight
    }

    /// Whether the face is italic or oblique.
    pub fn is_italic(&self) -> bool {
        self.italic
    }

    /// Where the face comes from.
    pub fn source(&self) -> FaceSource {
        self.source
    }
}

/// What the pixels of a [`GlyphImage`] mean.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub enum GlyphImageKind {
    /// Coverage only, one byte per pixel. The renderer paints it in the text colour.
    Mask,
    /// Coloured pixels, four bytes (RGBA) per pixel: colour emoji and the like.
    Color,
}

/// Whether `scale` is a drawing scale: a finite number from [`Fonts::MIN_GLYPH_SCALE`] to
/// [`Fonts::MAX_GLYPH_SCALE`].
pub(crate) fn is_valid_scale(scale: f32) -> bool {
    (Fonts::MIN_GLYPH_SCALE..=Fonts::MAX_GLYPH_SCALE).contains(&scale)
}

/// Why [`Fonts::glyph_image`] could not draw a glyph, or
/// [`Fonts::glyph_outline`] could not give its outline. A glyph with nothing to
/// draw (a space) is not an error: that is `Ok(None)`.
///
/// New reasons may be added in a minor release, so a `match` needs a
/// wildcard arm.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub enum GlyphError {
    /// The scale is not a number from [`Fonts::MIN_GLYPH_SCALE`] to [`Fonts::MAX_GLYPH_SCALE`].
    InvalidScale,
    /// The font of the glyph is not in these `Fonts`: the glyph belongs to
    /// another engine, or to a book font that has been released.
    UnknownFont,
    /// The glyph is larger than is drawn: the size on the device is over
    /// 16,384 px, the image would have more than 16 Mpx, or reading its
    /// outline from the font would take more work than is allowed.
    TooLarge,
    /// The font could not draw the glyph: its data cannot be read, or the
    /// font code failed on it.
    Failed,
    /// The glyph is drawn from colour layers or a bitmap, so it has no outline
    /// to give. [`Fonts::glyph_outline`] and [`Fonts::glyph_stroke_image`]
    /// return it.
    NoOutline,
    /// The [`CancelToken`](crate::CancelToken) given to
    /// [`Fonts::glyph_image_with_cancel`] or
    /// [`Fonts::glyph_stroke_image_with_cancel`] was cancelled before the image
    /// was made.
    Cancelled,
}

impl fmt::Display for GlyphError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidScale => "the drawing scale is out of range",
            Self::UnknownFont => "the font of the glyph is not loaded",
            Self::TooLarge => "the glyph is too large to draw",
            Self::Failed => "the font could not draw the glyph",
            Self::NoOutline => "the glyph has no outline",
            Self::Cancelled => "drawing was cancelled",
        })
    }
}

impl std::error::Error for GlyphError {}

/// What is remembered about one glyph: its image, nothing to draw, or why it
/// cannot be drawn.
type Drawing = std::result::Result<Option<GlyphImage>, GlyphError>;

/// The image of a glyph, from [`Fonts::glyph_image`].
///
/// The pixels are in device pixels: the image was drawn at the scale that was
/// given to [`Fonts::glyph_image`], which [`GlyphImage::scale`] returns, and
/// [`Glyph::image_position`](crate::Glyph::image_position)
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
    /// `width * height * 4` bytes (RGBA, not premultiplied by alpha) for
    /// `Color`, row by row from the top.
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

/// 後でほどく面だけが 3 つ目の家族名として持つ印。
const BOOK_LATE_MARKER: &str = "\u{1}kumihan-book-late";

/// 初めて読むときにほどく本の面か（[`Fonts::add_lazy_book_font`]）。そういう面のデータベースの太さと
/// 傾きは宣言の値なので、字体の値は中身から読む（`FontSystem::traits`）。字体の中の名前に依らないよう、
/// 登録のときに付ける印の家族名で見分ける（すぐほどく面の家族名は、登録のときに置き換える）。
pub(crate) fn is_read_late(face: &fontdb::FaceInfo) -> bool {
    is_book_face(face)
        && face
            .families
            .iter()
            .any(|(name, _)| name == BOOK_LATE_MARKER)
}

/// `FontSystem` を作る（主の `FontSystem`、作業者、字体を外したあとの作り直しのすべてがここを通る）。
///
/// 組版が代わりの字体を探すときは、最後に字体のデータベースの全部の面を順に試す。それが別の本の
/// 字体を選ぶと、組んだ字がその本を閉じたときに消え、組版も開いている本の組み合わせで変わる。
/// 本の字体は、その本の `font-family` で名指しされたときだけ使う（`font_order` が、本の面の印
/// `BOOK_FAMILY_MARKER` を持つ面を、代わりの字体の探し方から除く）。
pub(crate) fn new_font_system(locale: String, db: fontdb::Database) -> FontSystem {
    FontSystem::new_with_locale_and_db(locale, db)
}

/// `new_font_system` と同じで、OS の言語でなく、決めた地域を渡す（作業用の `FontSystem` と作り直し）。
pub(crate) fn new_font_system_with_han(
    han: crate::font_order::HanForm,
    db: fontdb::Database,
) -> FontSystem {
    FontSystem::new_with_han_and_db(han, db)
}

/// 字形が要る字か。空白、制御文字、描かない字（Default_Ignorable_Code_Point）には要らない。
pub(crate) fn needs_glyph(c: char) -> bool {
    !c.is_whitespace() && !c.is_control() && !crate::speech::is_default_ignorable(c)
}

/// 面が本の字体のものか。
pub(crate) fn is_book_face(face: &fontdb::FaceInfo) -> bool {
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
    pub(crate) ids: Vec<fontdb::ID>,
    /// `ids` の面それぞれの、字体が名乗る家族名。データベースの面は内部の名前にするので控える。
    /// 初めて読むときにほどく字体では空で、[`LazyFont::family`] が答える。
    families: Vec<String>,
    /// 初めて読むときにほどく字体。このとき `weight` と `italic` は字体の値でなく、宣言の値。
    pub(crate) lazy: Option<Arc<LazyFont>>,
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

    /// この本が自分の字体を借りているか。
    pub(crate) fn has_book_fonts(&self) -> bool {
        !self.keys.is_empty()
    }

    /// 借りている字体を置く場所。
    pub(crate) fn fonts(&self) -> &Fonts {
        &self.fonts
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
        let released = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            fonts.release_book_fonts(&keys);
        }));
        // 巻き戻しの途中なら、落とし直さない（重ねて落とすと中断する）。
        if let Err(payload) = released {
            if !std::thread::panicking() {
                crate::book::reraise_in_tests(payload);
            }
        }
    }
}

/// FNV-1a 64。バイト列の指紋で、実行のたびに同じ値になる。
pub(crate) fn fnv1a64(bytes: &[u8]) -> u64 {
    fnv1a64_update(FNV1A64_START, bytes)
}

/// 何も足していない FNV-1a 64 の値。
pub(crate) const FNV1A64_START: u64 = 0xcbf2_9ce4_8422_2325;

/// `hash` に続きのバイト列を足す。分けて足しても、まとめて足した値と同じになる。
pub(crate) fn fnv1a64_update(mut hash: u64, bytes: &[u8]) -> u64 {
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
    /// データベースに入れた面と、外したあとに描くための持ち手。engine が持ち、この字体で組んだページも持つ。
    pub(crate) hold: Arc<UserFontHold>,
}

/// 利用者の字体の 1 回の読み込み。`Engine` が字体を外すと、面は字体の一覧から抜けて、この持ち手に
/// 移る。この字体で組んだページが持ち手を持つので、最後のページが落ちるまでは描ける。
pub(crate) struct UserFontHold {
    state: Weak<Mutex<FontState>>,
    /// データベースに入れた面（TTC なら複数）。システムの字体の鍵から外すためにも使う。
    pub(crate) ids: Vec<fontdb::ID>,
    /// 外したあとに描くための面。外すまでは空。
    removed: OnceLock<Vec<RemovedFace>>,
}

/// 外した利用者の字体の面 1 つの、番号と描く面と素性。
type RemovedFace = (fontdb::ID, Option<RenderFont>, Option<FaceInfo>);

impl UserFontHold {
    fn removed_face(&self, id: fontdb::ID) -> Option<&RemovedFace> {
        self.removed.get()?.iter().find(|face| face.0 == id)
    }

    fn face(&self, id: fontdb::ID) -> Option<&Option<RenderFont>> {
        self.removed_face(id).map(|face| &face.1)
    }
}

impl Drop for UserFontHold {
    /// 外した字体の最後の持ち手なら、覚えた字形の画像を捨てる。`Fonts::lock` を持ったまま落とさない。
    fn drop(&mut self) {
        if self.removed.get().is_none() {
            return;
        }
        let Some(shared) = self.state.upgrade() else {
            return;
        };
        let released = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut state = shared.lock().unwrap_or_else(PoisonError::into_inner);
            state.glyphs.forget_fonts(&self.ids);
            state.paints.forget_fonts(&self.ids);
            for id in &self.ids {
                state.retired.remove(id);
            }
        }));
        // 巻き戻しの途中なら、落とし直さない（重ねて落とすと中断する）。
        if let Err(payload) = released {
            if !std::thread::panicking() {
                crate::book::reraise_in_tests(payload);
            }
        }
    }
}

pub(crate) struct FontState {
    /// アプリが載せた辞書。組版の呼び出しは、始めに一式を受け取る。
    pub(crate) dictionaries: Arc<Dictionaries>,
    pub(crate) system: FontSystem,
    /// The worker font systems no layout is using now. A layout takes what it
    /// needs and puts them back when it ends normally; one that finds the
    /// pool empty builds its own and never waits.
    pub(crate) layout_workers: Option<WorkerPool>,
    /// 利用者が足した字体。同じ字体を 2 度足しても面を二重に登録しない。
    pub(crate) loaded_fonts: HashMap<FontKey, UserFont>,
    /// 外した利用者の字体の面のうち、ページがまだ持っているもの。
    pub(crate) retired: HashMap<fontdb::ID, Weak<UserFontHold>>,
    /// 利用者の字体を足す前の、総称の行き先（`GENERICS` の順）。字体を外したあと、ここから決め直す。
    base_generics: [String; 5],
    /// 本の字体。中身が同じ字体は、何冊の本が使っても面を 1 つだけ、内部の家族名で登録する。
    pub(crate) book_fonts: HashMap<FontKey, BookFont>,
    /// 字体のデータベースに面を足した・外したときだけ増える番号。作業者の写しが古いかは、
    /// 写しを取ったときの番号と比べて見分ける。面を足さなかった・外さなかった（読めない字体、
    /// 登録済みの字体、参照の数の増減）ときは増やさない。
    pub(crate) generation: u64,
    /// 覚えを手放した回数。借りた作業者を戻すときに、借りたときの数と比べる。
    pub(crate) releases: u64,
    /// システムと利用者の字体の環境の鍵。システムの字体と利用者の字体が変わるときだけ作り直す
    /// （本の字体は鍵に入れないので、本の字体の出入りでは変わらない）。
    pub(crate) environment_key: LayoutEnvironmentKey,
    /// What a glyph is drawn with. A glyph is drawn without keeping the image in swash's own
    /// cache, which has no limit; what is kept is in `glyphs`.
    scaling: Scaling,
    /// The faces a glyph was drawn from, with the key swash tells them apart by. A face that is
    /// in the database but cannot be read is remembered as `None`; a face that is not in the
    /// database is not remembered. Forgotten with the glyph images of the face.
    render_fonts: HashMap<fontdb::ID, Option<RenderFont>>,
    glyphs: GlyphCache,
    /// 色の字形の手順の覚え。
    paints: paint::PaintCache,
    /// 上限を超えて画像や線を作らなかった回数。色の層の分は `paints` で数える。
    refused: usize,
}

impl FontState {
    /// 外した利用者の字体の面 `id` を持つ持ち手。返り値は、`FontState` のロックより後に落とす
    /// （最後の持ち手は、落ちるときに同じロックを取る）。
    pub(crate) fn held(&self, id: fontdb::ID) -> Option<Arc<UserFontHold>> {
        self.retired.get(&id).and_then(Weak::upgrade)
    }
}

/// 字形を 1 つ描くのに使い回す物。
#[derive(Default)]
struct Scaling {
    context: ScaleContext,
    /// 大きさを確かめた輪郭。単色の字形は、この輪郭をそのまま塗る。
    outline: Outline,
    /// 塗るときの作業域。
    raster: Scratch,
    /// 塗る手間を見積もる作業域。
    rows: RowWork,
    /// 字形の輪郭をたどる手間の覚え。
    costs: outline_cost::Costs,
}

/// What a glyph image is looked up by: the face, the glyph, the size in device pixels (as bits),
/// the weight, the flags and, for a glyph drawn with it, the colour of the text. Two glyphs with the same key are drawn the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct GlyphKey {
    font_id: fontdb::ID,
    glyph_id: u16,
    size_bits: u32,
    weight: u16,
    flags: GlyphFlags,
    /// 字の色で絵が変わる字形だけ `Some`。ほかの字形は、どの色の字も同じ 1 つの絵。
    foreground: Option<[u8; 4]>,
    /// 線の画像なら、装置の画素で測った太さ（1/8 画素の数）。塗りの画像は 0。
    stroke: u32,
}

/// A face as swash needs it: the loaded face (it keeps the bytes), the offset of the face in them
/// and the key that swash keeps what it computed for the face under.
struct RenderFont {
    font: Arc<Font>,
    /// The index of the face in the font file.
    index: u32,
    offset: u32,
    key: swash::CacheKey,
    /// `COLR` の表があるか。無い字体では、色の層を探さない。
    colr: bool,
    /// [`Fonts::font_bounds`] の答え。面を読むときに 1 度だけ求める。
    bounds: Option<Rect>,
    /// OS が入れている字体。本の字体と、アプリがバイト列やファイルで渡した字体は、どれも
    /// 中身の形で登録するので、ファイルのままの面は OS の物だけである。
    trusted: bool,
    /// 輪郭をたどる前の調べが、面ごとに 1 度だけ読む物。
    prep: std::sync::OnceLock<outline_cost::Prep>,
}

impl RenderFont {
    fn new(system: &mut FontSystem, id: fontdb::ID) -> Option<Self> {
        let (font, index) = loaded_face(system, id)?;
        let font_ref = swash::FontRef::from_index(font.data(), index as usize)?;
        let (offset, key) = (font_ref.offset, font_ref.key);
        let face = skrifa::FontRef::from_index(font.data(), index).ok();
        let colr = face
            .as_ref()
            .is_some_and(|face| skrifa::raw::TableProvider::colr(face).is_ok());
        let bounds = face.as_ref().and_then(stated_bounds);
        let trusted = !matches!(system.db().face(id)?.source, fontdb::Source::Binary(_));
        Some(Self {
            font,
            index,
            offset,
            key,
            colr,
            bounds,
            trusted,
            prep: std::sync::OnceLock::new(),
        })
    }

    fn font_ref(&self) -> swash::FontRef<'_> {
        swash::FontRef {
            data: self.font.data(),
            offset: self.offset,
            key: self.key,
        }
    }
}

/// The box of `head`, in ems with y down, for a face whose glyphs are all
/// drawn from the outlines that box is about. A variable face can go past it,
/// and the pictures of colour layers and bitmaps are not in it.
fn stated_bounds(face: &skrifa::FontRef<'_>) -> Option<Rect> {
    use skrifa::raw::TableProvider as _;
    use skrifa::Tag;
    let others: [&[u8; 4]; 6] = [b"fvar", b"COLR", b"sbix", b"CBDT", b"EBDT", b"SVG "];
    if others
        .iter()
        .any(|tag| face.data_for_tag(Tag::new(tag)).is_some())
    {
        return None;
    }
    let head = face.head().ok()?;
    let em = f32::from(head.units_per_em());
    let (left, right) = (f32::from(head.x_min()), f32::from(head.x_max()));
    let (bottom, top) = (f32::from(head.y_min()), f32::from(head.y_max()));
    (em > 0.0 && left <= right && bottom <= top).then(|| {
        Rect::new(
            left / em,
            -top / em,
            (right - left) / em,
            (top - bottom) / em,
        )
    })
}

/// The face `id` as swash needs it, remembered. `Ok(None)` for a face that cannot be read.
///
/// What draws from a face by its id after layout takes it from here: a user font that was
/// removed is no longer in the database, and `held` (from [`FontState::held`]) has its faces.
///
/// A face that is not in the database any more (a book font that was released) is not
/// remembered, so nothing stays behind for a face that has gone.
fn render_font<'a>(
    system: &mut FontSystem,
    render_fonts: &'a mut HashMap<fontdb::ID, Option<RenderFont>>,
    held: Option<&'a UserFontHold>,
    id: fontdb::ID,
) -> std::result::Result<Option<&'a RenderFont>, GlyphError> {
    // 外した字体の面は持ち手が持つ。`render_fonts` に覚えると、ページが落ちても残る。
    if let Some(font) = held.and_then(|hold| hold.face(id)) {
        return Ok(font.as_ref());
    }
    Ok(match render_fonts.entry(id) {
        std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut().as_ref(),
        std::collections::hash_map::Entry::Vacant(entry) => {
            let font = RenderFont::new(system, id);
            if font.is_none() && system.db().face(id).is_none() {
                return Err(GlyphError::UnknownFont);
            }
            entry.insert(font).as_ref()
        }
    })
}

/// The loaded face and its index in the font file. A face that is read from a file is mapped into
/// memory the first time it is asked for, which is why this takes the `FontSystem` mutably.
pub(crate) fn loaded_face(system: &mut FontSystem, id: fontdb::ID) -> Option<(Arc<Font>, u32)> {
    let index = system.db().face(id)?.index;
    Some((system.get_font(id)?, index))
}

/// The range of the `wght` axis of a face, or `None` for a face without the axis (or one that
/// cannot be read).
pub(crate) fn weight_axis_of(system: &mut FontSystem, id: fontdb::ID) -> Option<(f32, f32)> {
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
///
/// The character map is read by swash, as it was before glyph images were drawn by swash directly:
/// a symbol subtable first, then the last format 12 subtable, or else the first Unicode one.
/// (skrifa chooses among several Unicode subtables in another order, and a glyph number past
/// `u16` would have to be cut.)
/// 面の `vert`・`vrt2` の単独の置き換え。縦用の字形かどうかを、選ばれた字形で見るのに使う。
#[derive(Debug, Default)]
pub(crate) struct VerticalForms {
    /// 置き換えた先の字形。小さい順で、重なりは無い。
    results: Vec<u16>,
    /// 置き換える前の字形と、先の字形。前の字形の小さい順で、重なりは無い。言語を指定しない
    /// ときの置き換えだけを持つ（中国語や韓国語の字形を、引き直しに使わない）。
    by_source: Vec<(u16, u16)>,
    /// 1 対 1 でない `vert`・`vrt2`（文脈つきなど）か、GSUB の代わりの `morx` を持つ。
    contextual: bool,
}

impl VerticalForms {
    /// `glyph` を縦用の字形とみなすか。`plain` は同じ字の cmap の字形。1 対 1 でない形でも
    /// 縦用の字形を出し得る面では、cmap の字形と違い、その字に 1 対 1 の縦用が無いときも縦用と
    /// みなす（欧文用に替わった字形を立てることがあるが、縦用の字形をもう一度回さない側を取る）。
    pub(crate) fn is_vertical(&self, glyph: u16, plain: Option<u16>) -> bool {
        self.results.binary_search(&glyph).is_ok()
            || (self.contextual
                && plain != Some(glyph)
                && plain.is_none_or(|plain| self.substitute(plain).is_none()))
    }

    /// `glyph` の縦用の字形。
    pub(crate) fn substitute(&self, glyph: u16) -> Option<u16> {
        let at = self
            .by_source
            .binary_search_by_key(&glyph, |&(from, _)| from)
            .ok()?;
        Some(self.by_source[at].1)
    }
}

/// `u16` の値の集まり。大きさが決まっているので、同じ所を何度も指す表を読んでも増えない。
struct U16Set([u64; 1024]);

impl U16Set {
    fn new() -> Self {
        Self([0; 1024])
    }

    /// 足す。まだ無かったら `true`。
    fn insert(&mut self, value: u16) -> bool {
        let word = &mut self.0[usize::from(value / 64)];
        let bit = 1 << (value % 64);
        let added = *word & bit == 0;
        *word |= bit;
        added
    }

    fn contains(&self, value: u16) -> bool {
        self.0[usize::from(value / 64)] & (1 << (value % 64)) != 0
    }

    /// 持つ値を、小さい順に並べる。
    fn to_sorted(&self) -> Vec<u16> {
        let len = self.0.iter().map(|word| word.count_ones() as usize).sum();
        let mut out = Vec::with_capacity(len);
        for (at, &word) in (0u16..).zip(&self.0) {
            let mut rest = word;
            while rest != 0 {
                out.push(at * 64 + rest.trailing_zeros() as u16);
                rest &= rest - 1;
            }
        }
        out
    }
}

/// 読んでいる途中の [`VerticalForms`]。
struct FormsReader {
    results: U16Set,
    sources: U16Set,
    by_source: Vec<(u16, u16)>,
    contextual: bool,
}

impl FormsReader {
    /// 置き換えを 1 つ足す。同じ字形の置き換えは、先に読んだ物を使う。
    fn add(&mut self, from: u16, to: u16, default: bool) {
        self.results.insert(to);
        if default && self.sources.insert(from) {
            self.by_source.push((from, to));
        }
    }

    fn finish(mut self) -> VerticalForms {
        self.by_source.sort_unstable_by_key(|&(from, _)| from);
        self.by_source.shrink_to_fit();
        VerticalForms {
            results: self.results.to_sorted(),
            by_source: self.by_source,
            contextual: self.contextual,
        }
    }
}

/// 壊れた GSUB や、同じ範囲を何度も指す表を読み続けないための、読む数の上限。
const VERTICAL_FORMS_BUDGET: usize = 1 << 20;

pub(crate) fn vertical_forms_of(system: &mut FontSystem, id: fontdb::ID) -> VerticalForms {
    let mut forms = FormsReader {
        results: U16Set::new(),
        sources: U16Set::new(),
        by_source: Vec::new(),
        contextual: false,
    };
    // 途中で読むのをやめても、そこまでに読んだ分は使う。
    if let Some((font, index)) = loaded_face(system, id) {
        read_vertical_forms(font.data(), index, &mut forms);
    }
    forms.finish()
}

fn read_vertical_forms(data: &[u8], index: u32, forms: &mut FormsReader) -> Option<()> {
    use skrifa::raw::tables::gsub::{SingleSubst, SubstitutionSubtables};
    use skrifa::raw::{FontRef, TableProvider};

    let font = FontRef::from_index(data, index).ok()?;
    let morx = font
        .table_data(skrifa::raw::types::Tag::new(b"morx"))
        .is_some();
    let Ok(gsub) = font.gsub() else {
        forms.contextual = morx;
        return None;
    };
    let features = gsub.feature_list().ok()?;
    let lookups = gsub.lookup_list().ok()?.lookups();
    let mut budget = VERTICAL_FORMS_BUDGET;
    // 文字体系の既定の言語が使う機能。
    let mut defaults = U16Set::new();
    let scripts = gsub.script_list().ok()?;
    for record in scripts.script_records() {
        budget = budget.checked_sub(1)?;
        let Ok(script) = record.script(scripts.offset_data()) else {
            continue;
        };
        let Some(Ok(language)) = script.default_lang_sys() else {
            continue;
        };
        for feature in language.feature_indices() {
            budget = budget.checked_sub(1)?;
            defaults.insert(feature.get());
        }
    }
    // 参照の番号と、既定の言語の機能が使うか。
    let mut wanted = BTreeMap::new();
    for (at, record) in (0u16..).zip(features.feature_records()) {
        budget = budget.checked_sub(1)?;
        if !matches!(&record.feature_tag().to_be_bytes(), b"vert" | b"vrt2") {
            continue;
        }
        let Ok(feature) = record.feature(features.offset_data()) else {
            continue;
        };
        for lookup in feature.lookup_list_indices() {
            budget = budget.checked_sub(1)?;
            *wanted.entry(usize::from(lookup.get())).or_insert(false) |= defaults.contains(at);
        }
    }
    // GSUB に縦の置き換えが無い面は、`morx` が縦用の字形を出し得る。
    forms.contextual = wanted.is_empty() && morx;
    for (lookup, default) in wanted {
        budget = budget.checked_sub(1)?;
        let Ok(subtables) = lookups.get(lookup).and_then(|l| l.subtables()) else {
            continue;
        };
        let SubstitutionSubtables::Single(subtables) = subtables else {
            forms.contextual = true;
            continue;
        };
        for subtable in subtables.iter() {
            budget = budget.checked_sub(1)?;
            match subtable {
                Ok(SingleSubst::Format1(table)) => {
                    let delta = table.delta_glyph_id();
                    for from in table.coverage().ok()?.iter() {
                        budget = budget.checked_sub(1)?;
                        let from = from.to_u16();
                        let to = from.wrapping_add_signed(delta);
                        forms.add(from, to, default);
                    }
                }
                Ok(SingleSubst::Format2(table)) => {
                    let substitutes = table.substitute_glyph_ids();
                    for (from, to) in table.coverage().ok()?.iter().zip(substitutes) {
                        budget = budget.checked_sub(1)?;
                        let to = to.get().to_u16();
                        forms.add(from.to_u16(), to, default);
                    }
                }
                Err(_) => {}
            }
        }
    }
    Some(())
}

/// 字形の横の送りを、em を 1 とした値で返す。
pub(crate) fn advance_of(system: &mut FontSystem, id: fontdb::ID, glyph: u16) -> Option<f32> {
    let (font, index) = loaded_face(system, id)?;
    let font = swash::FontRef::from_index(font.data(), index as usize)?;
    let units = f32::from(font.metrics(&[]).units_per_em);
    (units > 0.0).then(|| font.glyph_metrics(&[]).advance_width(glyph) / units)
}

pub(crate) fn cmap_glyph_of(system: &mut FontSystem, id: fontdb::ID, ch: char) -> Option<u16> {
    let (font, index) = loaded_face(system, id)?;
    let font = swash::FontRef::from_index(font.data(), index as usize)?;
    Some(font.charmap().map(ch))
}

/// What [`Fonts`] remembers of drawn glyphs, with a ceiling.
///
/// The oldest image goes first. A glyph that was drawn and came out empty
/// (a space) or unusable is remembered as `Ok(None)` or `Err`, so it is not
/// drawn again.
struct GlyphCache {
    images: HashMap<GlyphKey, Drawing>,
    /// The keys in the order they were added; every key of `images` is here once.
    order: VecDeque<GlyphKey>,
    bytes: usize,
    max_bytes: usize,
    max_entries: usize,
    /// 色のビットマップで復号した PNG の、少しだけの覚え。画像の覚えと一緒に捨てる。
    png: color_bitmap::PngCache,
}

/// The most bytes of glyph images [`Fonts`] keeps (the pixels, plus
/// [`GLYPH_ENTRY_BYTES`] for each image). The image of a stroke counts here
/// too; it is larger than the fill image of the same glyph.
const MAX_GLYPH_CACHE_BYTES: usize = 64 * 1024 * 1024;
/// The most glyph images [`Fonts`] keeps. A few thousand are enough for a
/// page of Japanese text at one size; this is room for several sizes and fonts.
const MAX_GLYPH_CACHE_ENTRIES: usize = 32 * 1024;
/// What an image costs besides its pixels (the key, the map and the queue).
const GLYPH_ENTRY_BYTES: usize = 128;
// 鍵は表と順番の列の 2 か所に持つ。
const _: () = assert!(2 * std::mem::size_of::<GlyphKey>() <= GLYPH_ENTRY_BYTES);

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
            png: color_bitmap::PngCache::new(),
        }
    }

    fn cost(image: &Drawing) -> usize {
        GLYPH_ENTRY_BYTES
            + image
                .as_ref()
                .ok()
                .and_then(Option::as_ref)
                .map_or(0, |i| i.data.len())
    }

    fn insert(&mut self, key: GlyphKey, image: Drawing) {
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
    fn forget_fonts(&mut self, gone: &[fontdb::ID]) {
        self.png.forget_fonts(gone);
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
        self.png.clear();
    }

    /// 画像を、覚えの場所ごと手放して、空にする。上限は変えない。
    fn release(&mut self) -> Self {
        std::mem::replace(self, Self::with_ceiling(self.max_bytes, self.max_entries))
    }
}

/// The most pixels the image of one glyph may have. A glyph can only get this
/// large from a font size close to the largest page, so it never shows up in
/// a book that is laid out for a screen.
const MAX_GLYPH_PIXELS: u64 = 16 * 1024 * 1024;

/// 1 字形の道を塗る手間（[`RowWork`]）の天井。塗る手間は、画素の数とは別に、行を横切る辺の数の
/// 2 乗で増えるので、画素の上限とは別に数える。天井いっぱいの形でも、1 字形の塗りは 1 秒ほどで
/// 終わる。
const MAX_ROW_WORK: u64 = 100_000_000;

/// 上限の下限。ごく小さい字でも、ふつうの形が当たらない。
const MIN_ROW_WORK: u64 = 65_536;

/// 字の縁の下限。小さい字の込んだ字形は線が隣の画に重なり、手間が大きさの 2 乗ほどには
/// 減らないので、単色の塗りより高くする。13 画素までがこの下限に当たる。OS の字体のいちばん
/// 込んだ字で測り、太さが大きさの 1/4 でも、6〜64 画素のどの大きさにも 4 倍以上の余裕がある。
const MIN_LINE_ROW_WORK: u64 = 1 << 20;

/// 色の層は 1 字形で道を何度も塗り、小さい字でも手間があまり減らないので、下限を高くする。
const MIN_COLOR_ROW_WORK: u64 = 3 << 22;
/// 色の層の字形と字の縁の天井。どちらも行を横切る辺が多いので、単色の塗りより高くする。
/// 天井いっぱいの形では、1 字形に数秒かかる。
const MAX_DENSE_ROW_WORK: u64 = 480_000_000;

/// 画像の 1 行あたり、行を横切る辺をこの数まで通す（幅がこれより狭ければ、幅いっぱいまで）。
const ROW_EDGES: u64 = 256;

/// 上限に使う箱の縦横は、装置の画素で測った字の大きさのこの倍までにする。箱の大きさは字体が
/// 決めるので、そのまま使うと、小さい字でも上限が天井まで上がる。同梱の字体と OS の字体の
/// 輪郭の箱は 3 倍まで、色の字は 2 倍までだった。
const FILL_BOX_EMS: f32 = 6.0;
#[cfg(feature = "color-glyphs")]
const COLOR_BOX_EMS: f32 = 4.0;

/// 箱の 1 辺を、字の大きさの `ems` 倍（と、端の 1 画素）で頭打ちにする。
fn capped(side: u32, size: f32, ems: f32) -> u32 {
    side.min(((size * ems).ceil() as u32).saturating_add(1))
}

/// `width`×`height` の画像の、どの行も辺が [`ROW_EDGES`] のときの手間。
fn full_rows(width: u32, height: u32) -> u64 {
    u64::from(height) * u64::from(width).min(ROW_EDGES) * ROW_EDGES
}

/// 単色の字の塗りの上限。`size` は装置の画素で測った字の大きさ。
fn fill_work_limit(width: u32, height: u32, size: f32) -> u64 {
    full_rows(
        capped(width, size, FILL_BOX_EMS),
        capped(height, size, FILL_BOX_EMS),
    )
    .clamp(MIN_ROW_WORK, MAX_ROW_WORK)
}

/// 色の層の字形の上限。どの層の手間も足した値と比べる。
#[cfg(feature = "color-glyphs")]
fn color_work_limit(width: u32, height: u32, size: f32) -> u64 {
    full_rows(
        capped(width, size, COLOR_BOX_EMS),
        capped(height, size, COLOR_BOX_EMS),
    )
    .saturating_mul(32)
    .clamp(MIN_COLOR_ROW_WORK, MAX_DENSE_ROW_WORK)
}

/// 字の縁の上限。線の太さは字の大きさに合わせて決めることが多く、手間は大きさの 2 乗に
/// 近く増える。縁は字より太って重なるので、画像の画素でなく字の大きさで決める。手間は
/// 線にした道で数える。
fn line_work_limit(size: f32) -> u64 {
    ((f64::from(size) * f64::from(size) * 6144.0) as u64)
        .clamp(MIN_LINE_ROW_WORK, MAX_DENSE_ROW_WORK)
}

/// 道を塗る手間の見積もり。zeno は、行ごとの升の並びを先頭から辿って升を足すので、手間は行に
/// 足す升の数と並びの長さの積で増える。画像の行ごとに、辺が足す升の数を合計し、
/// その数 × min(その数, 幅) を足し合わせる。
#[derive(Default)]
struct RowWork {
    /// 行ごとの升の数の、前の行との差。使い終えた所は 0 に戻す。
    rows: Vec<f64>,
}

impl RowWork {
    /// `commands` は `width`×`height` の画像の座標。曲線は制御点の折れ線で数え、
    /// 閉じていない輪郭は閉じる辺も数える。
    fn of(
        &mut self,
        commands: impl IntoIterator<Item = impl Borrow<Command>>,
        width: u32,
        height: u32,
    ) -> u64 {
        if width == 0 || height == 0 {
            return 0;
        }
        self.rows.resize(height as usize + 1, 0.0);
        let (wide, last) = (f64::from(width), f64::from(height - 1));
        let rows = &mut self.rows;
        let (mut first, mut end) = (usize::MAX, 0);
        // `low`..=`high` の行に、`cells` 個ずつ升を足す。
        let mut add = |low: f64, high: f64, cells: f64| {
            if high < 0.0 || low >= f64::from(height) {
                return;
            }
            let top = low.max(0.0) as usize;
            let bottom = high.min(last) as usize + 1;
            rows[top] += cells;
            rows[bottom] -= cells;
            (first, end) = (first.min(top), end.max(bottom));
        };
        let mut line = |from: &mut (f32, f32), to: (f32, f32)| {
            let dx = f64::from((to.0 - from.0).abs());
            let (low, high) = (f64::from(from.1.min(to.1)), f64::from(from.1.max(to.1)));
            *from = to;
            // 真横の辺は、zeno が終点の升へ移るだけで、行を辿らない。
            let cells = if low == high {
                1.0
            } else {
                (dx / (high - low).max(1.0) + 1.0).min(wide + 1.0)
            };
            add(low, high, cells);
        };
        let (mut start, mut at) = ((0.0f32, 0.0f32), None);
        // 移るだけの所と、始点に居るときの閉じには、辺が無い。
        for command in commands {
            match *command.borrow() {
                Command::MoveTo(a) => {
                    if let Some(from) = at.as_mut().filter(|from| **from != start) {
                        line(from, start);
                    }
                    (start, at) = ((a.x, a.y), Some((a.x, a.y)));
                }
                Command::LineTo(a) => line(at.get_or_insert(start), (a.x, a.y)),
                Command::QuadTo(a, b) => {
                    let from = at.get_or_insert(start);
                    line(from, (a.x, a.y));
                    line(from, (b.x, b.y));
                }
                Command::CurveTo(a, b, c) => {
                    let from = at.get_or_insert(start);
                    line(from, (a.x, a.y));
                    line(from, (b.x, b.y));
                    line(from, (c.x, c.y));
                }
                Command::Close => {
                    if let Some(from) = at.as_mut().filter(|from| **from != start) {
                        line(from, start);
                    }
                }
            }
        }
        if let Some(from) = at.as_mut().filter(|from| **from != start) {
            line(from, start);
        }
        if first > end {
            return 0;
        }
        let (mut cells, mut work) = (0.0f64, 0.0f64);
        for difference in &mut self.rows[first..=end] {
            cells += std::mem::take(difference);
            work += cells * cells.min(wide);
        }
        work as u64
    }
}

/// 道の箱に合わせた画像で、[`RowWork`] を数える。
/// 数でない座標と、字を描く大きさを大きく超える箱は `u64::MAX`。
fn path_cost<C: Borrow<Command>>(
    rows: &mut RowWork,
    commands: impl IntoIterator<Item = C> + Clone,
) -> (u64, u32, u32) {
    let mut low = swash::zeno::Point::new(f32::INFINITY, f32::INFINITY);
    let mut high = swash::zeno::Point::new(f32::NEG_INFINITY, f32::NEG_INFINITY);
    let mut see = |point: swash::zeno::Point| {
        (low.x, low.y) = (low.x.min(point.x), low.y.min(point.y));
        (high.x, high.y) = (high.x.max(point.x), high.y.max(point.y));
    };
    for command in commands.clone() {
        match *command.borrow() {
            Command::MoveTo(a) | Command::LineTo(a) => see(a),
            Command::QuadTo(a, b) => [a, b].into_iter().for_each(&mut see),
            Command::CurveTo(a, b, c) => [a, b, c].into_iter().for_each(&mut see),
            Command::Close => {}
        }
    }
    if low.x > high.x {
        return (0, 0, 0);
    }
    let width = (high.x - low.x).ceil() + 1.0;
    let height = (high.y - low.y).ceil() + 1.0;
    let most = 4.0 * MAX_GLYPH_DEVICE_SIZE;
    if !(width <= most && height <= most) {
        return (u64::MAX, 0, 0);
    }
    let at = |p: swash::zeno::Point| swash::zeno::Point::new(p.x - low.x, p.y - low.y);
    let moved = commands.into_iter().map(|command| match *command.borrow() {
        Command::MoveTo(a) => Command::MoveTo(at(a)),
        Command::LineTo(a) => Command::LineTo(at(a)),
        Command::QuadTo(a, b) => Command::QuadTo(at(a), at(b)),
        Command::CurveTo(a, b, c) => Command::CurveTo(at(a), at(b), at(c)),
        Command::Close => Command::Close,
    });
    let (width, height) = (width as u32, height as u32);
    (rows.of(moved, width, height), width, height)
}

/// The largest size, in device pixels, that a glyph is drawn at. A glyph of
/// this size is already past [`MAX_GLYPH_PIXELS`], so a larger one is refused
/// before the font code is asked: what the rasteriser does with a size near
/// the end of the `f32` range is not the same on every system.
const MAX_GLYPH_DEVICE_SIZE: f32 = 16_384.0;

/// The pixels the outline of a glyph covers, bounded from its control points
/// (a curve stays inside the box of its points). `Some(u64::MAX)` for
/// coordinates that are not finite.
fn outline_pixels(commands: impl IntoIterator<Item = impl Borrow<Command>>) -> Option<u64> {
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
        match command.borrow() {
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
        builder = builder.normalized_coords(
            font.variations().normalized_coords([(
                wght,
                // 細工された字体は、軸の最小が最大より大きいことがある（`clamp` は、そのときパニックする）。
                f32::from(key.weight)
                    .max(axis.min_value())
                    .min(axis.max_value()),
            )]),
        );
    }
    builder.build()
}

/// The shear of the slant of a glyph drawn for a face that has no italic: the tangent of 14
/// degrees, as the bits of the `f32` that `Transform::skew` gives on x86-64 Linux. It is a
/// constant, and not computed with `tan()`, because the result of `tan()` depends on the maths
/// library of the system, and the slanted glyphs would be drawn differently from one system to
/// the next.
const FAKE_ITALIC_SHEAR_BITS: u32 = 0x3e7f_4fd8;

/// The slant of a glyph drawn for a face that has no italic.
fn fake_italic() -> Transform {
    Transform {
        xx: 1.0,
        xy: 0.0,
        yx: f32::from_bits(FAKE_ITALIC_SHEAR_BITS),
        yy: 1.0,
        x: 0.0,
        y: 0.0,
    }
}

/// 色の層の字形を、手順から描く。上限を超える字形は、単色の輪郭の絵にする。字の色を使う字形は、
/// `key` に色を入れる。
#[cfg(feature = "color-glyphs")]
#[allow(clippy::too_many_arguments)]
fn draw_layers(
    scaling: &mut Scaling,
    png_cache: &mut color_bitmap::PngCache,
    paints: &mut paint::PaintCache,
    font: &RenderFont,
    key: &mut GlyphKey,
    color: crate::Color,
    scale: f32,
    cancel: Option<&crate::CancelToken>,
) -> Drawing {
    use crate::glyph_paint::GlyphPaintFeatures;

    let paint_key = paint::PaintKey::of(key);
    let stopped = || cancel.is_some_and(crate::CancelToken::is_cancelled);
    let painted = paint::color_paint(
        &mut scaling.context,
        &mut scaling.outline,
        paints,
        font,
        paint_key,
        &mut outline_cost::Gate::new(&mut scaling.costs, font, key.font_id, key.weight, &stopped),
    )?;
    let Some(painted) = painted else {
        return Ok(None);
    };
    if painted.features().contains(GlyphPaintFeatures::REDUCED) {
        return draw_glyph(scaling, png_cache, font, key, scale, cancel);
    }
    if painted.uses_foreground() {
        // 字体だけで決まるので、この後で取り消されて覚えが残っても結果は変わらない。
        paints.foreground.insert(paint_key);
        key.foreground = Some(color.to_array());
    }
    let size = f32::from_bits(key.size_bits);
    let image = |drawn: Option<draw::Drawn>| {
        drawn.map(|drawn| GlyphImage {
            kind: GlyphImageKind::Color,
            left: drawn.left,
            top: drawn.top,
            width: drawn.width,
            height: drawn.height,
            data: drawn.data.into(),
            scale_bits: scale.to_bits(),
        })
    };
    match draw::render(&painted, size, color, cancel) {
        Ok(drawn) => Ok(image(drawn)),
        Err(draw::OverLimit) => {
            // 途中でやめたときも `OverLimit` で戻る。版 0 や単色に落とさない。
            if stopped() {
                return Err(GlyphError::Cancelled);
            }
            // 版 1 が描けなくても、同じ字形に版 0 の色の層があれば、それを描く。
            let older = paint::older_layers(
                &mut scaling.context,
                &mut scaling.outline,
                font,
                paint_key,
                &mut outline_cost::Gate::new(
                    &mut scaling.costs,
                    font,
                    key.font_id,
                    key.weight,
                    &stopped,
                ),
            );
            if let Some(older) = older {
                if let Ok(drawn) = draw::render(&older, size, color, cancel) {
                    if older.uses_foreground() {
                        paints.foreground.insert(paint_key);
                        key.foreground = Some(color.to_array());
                    }
                    return Ok(image(drawn));
                }
            }
            if stopped() {
                return Err(GlyphError::Cancelled);
            }
            // 単色の絵は字の色に依らないので、色なしの鍵で覚える。
            key.foreground = None;
            let plain = draw_glyph(scaling, png_cache, font, key, scale, cancel);
            if plain == Err(GlyphError::Cancelled) {
                return plain;
            }
            if matches!(plain, Ok(Some(_))) {
                paints.reduced += 1;
                plain
            } else {
                paints.refused += 1;
                Err(GlyphError::TooLarge)
            }
        }
    }
}

/// 太さは、面が実際に使う値にそろえる。太さの軸の無い面は、求めた太さによらず同じ絵なので 0、
/// 軸のある面は、軸の範囲に収めた値。別の太さを求めた同じ絵を、太さの数だけ覚えない。
fn drawn_weight<E>(font: Option<&RenderFont>, glyph: &GlyphPlacement<E>) -> u16 {
    match font.and_then(|font| font.font.weight_axis()) {
        None => 0,
        Some((low, high)) => {
            let (low, high) = (low.ceil() as u16, high.floor() as u16);
            if low <= high {
                glyph.weight.0.clamp(low, high)
            } else {
                glyph.weight.0
            }
        }
    }
}

/// 線を引く輪郭の手順の上限。線を引く手間は手順の数に比例し、太い線では 1 手順が重い。
const MAX_STROKE_COMMANDS: usize = 16 * 1024;

/// 線にした道の手順の上限。道の手順 1 つは、線にすると多くの手順になるので、作りながら数えて
/// 超えた分を捨てる。この数の手順が取るメモリは、字の画像の画素の上限より小さい。
const MAX_LINE_COMMANDS: usize = 512 * 1024;
const _: () = assert!(MAX_LINE_COMMANDS * size_of::<Command>() <= MAX_GLYPH_PIXELS as usize);

/// 手順を [`MAX_LINE_COMMANDS`] まで受け取り、超えた分は捨てる。
/// 超えた後も `apply` は残りの輪郭を最後まで回し、出てきた手順を捨てるだけになる。輪郭は
/// [`MAX_STROKE_COMMANDS`] 手順までで、1 手順から出る数にも限りがあるので、手間は短く終わる。
#[derive(Default)]
struct Capped {
    commands: Vec<Command>,
    over: bool,
}

impl Capped {
    fn push(&mut self, command: Command) -> &mut Self {
        if self.commands.len() < MAX_LINE_COMMANDS {
            self.commands.push(command);
        } else {
            self.over = true;
        }
        self
    }
}

impl swash::zeno::PathBuilder for Capped {
    fn current_point(&self) -> swash::zeno::Point {
        self.commands.current_point()
    }

    fn move_to(&mut self, to: impl Into<swash::zeno::Point>) -> &mut Self {
        self.push(Command::MoveTo(to.into()))
    }

    fn line_to(&mut self, to: impl Into<swash::zeno::Point>) -> &mut Self {
        self.push(Command::LineTo(to.into()))
    }

    fn quad_to(
        &mut self,
        control: impl Into<swash::zeno::Point>,
        to: impl Into<swash::zeno::Point>,
    ) -> &mut Self {
        self.push(Command::QuadTo(control.into(), to.into()))
    }

    fn curve_to(
        &mut self,
        control1: impl Into<swash::zeno::Point>,
        control2: impl Into<swash::zeno::Point>,
        to: impl Into<swash::zeno::Point>,
    ) -> &mut Self {
        self.push(Command::CurveTo(
            control1.into(),
            control2.into(),
            to.into(),
        ))
    }

    fn close(&mut self) -> &mut Self {
        self.push(Command::Close)
    }
}

/// `path` を太さ `width` の線にした道。角と端は丸くする。座標が数でなくなる道と、手順が
/// [`MAX_LINE_COMMANDS`] を超える道は `None`。
fn stroked(path: impl swash::zeno::PathData, width: f32) -> Option<Vec<Command>> {
    let mut stroke = swash::zeno::Stroke::new(width);
    stroke
        .join(swash::zeno::Join::Round)
        .cap(swash::zeno::Cap::Round);
    let mut capped = Capped::default();
    swash::zeno::apply(path, stroke, None, &mut capped);
    if capped.over {
        return None;
    }
    let line = capped.commands;
    let finite = |p: &swash::zeno::Point| p.x.is_finite() && p.y.is_finite();
    line.iter()
        .all(|command| match command {
            Command::MoveTo(a) | Command::LineTo(a) => finite(a),
            Command::QuadTo(a, b) => finite(a) && finite(b),
            Command::CurveTo(a, b, c) => finite(a) && finite(b) && finite(c),
            Command::Close => true,
        })
        .then_some(line)
}

/// 線を引く字形の輪郭を作る。塗りと同じ縮尺・ヒンティング・斜体の輪郭。線を引くまでもなく
/// 答えが決まる字形は `Err` でその答え。字体と覚えを使うので、ロックの中で呼ぶ。
#[allow(clippy::too_many_arguments)]
fn stroke_outline(
    scaling: &mut Scaling,
    png_cache: &mut color_bitmap::PngCache,
    #[cfg(feature = "color-glyphs")] paints: &mut paint::PaintCache,
    font: &RenderFont,
    key: &GlyphKey,
    scale: f32,
    cancel: Option<&crate::CancelToken>,
) -> std::result::Result<Vec<Command>, Drawing> {
    // 塗りが色の絵になる字形には、線を引かない。色の層や絵があっても、塗りが単色の画像に
    // なる字形には引く。
    #[cfg_attr(not(feature = "color-glyphs"), allow(unused_mut))]
    let mut fill = GlyphKey { stroke: 0, ..*key };
    #[cfg(feature = "color-glyphs")]
    let layered = paint::has_color_layers(font, key.glyph_id);
    #[cfg(not(feature = "color-glyphs"))]
    let layered = false;
    if layered || color_bitmap::has_bitmap(font.font.data(), font.index, key.glyph_id) {
        #[cfg(feature = "color-glyphs")]
        let image = if layered {
            // 断った数と落とした数は、塗りを描くときに数える。ここでは変えない。
            let counted = (paints.reduced, paints.refused);
            let color = crate::Color::from([0, 0, 0, 255]);
            let image = draw_layers(
                scaling, png_cache, paints, font, &mut fill, color, scale, cancel,
            );
            (paints.reduced, paints.refused) = counted;
            image
        } else {
            draw_glyph(scaling, png_cache, font, &fill, scale, cancel)
        };
        #[cfg(not(feature = "color-glyphs"))]
        let image = draw_glyph(scaling, png_cache, font, &fill, scale, cancel);
        match image {
            Ok(Some(image)) if image.kind == GlyphImageKind::Mask => {}
            Err(GlyphError::Cancelled) => return Err(Err(GlyphError::Cancelled)),
            _ => return Err(Err(GlyphError::NoOutline)),
        }
    }
    let stopped = || cancel.is_some_and(crate::CancelToken::is_cancelled);
    let mut gate =
        outline_cost::Gate::new(&mut scaling.costs, font, key.font_id, key.weight, &stopped);
    match scale_glyph(
        &mut scaling.context,
        &mut scaling.outline,
        font,
        key,
        &mut gate,
    )
    .map_err(Err)?
    {
        Some(Scaled::Plain) => {}
        Some(Scaled::Layers) => return Err(Err(GlyphError::NoOutline)),
        None if has_nothing_to_draw(font, key) => return Err(Ok(None)),
        None => return Err(Err(GlyphError::Failed)),
    }
    let commands = scaling.outline.path().commands();
    if commands.clone().count() > MAX_STROKE_COMMANDS {
        return Err(Err(GlyphError::TooLarge));
    }
    Ok(commands.collect())
}

/// 輪郭に沿った線の画像。時間がかかるので、字体のロックの外で呼ぶ。
fn paint_stroke(
    outline: &[Command],
    raster: &mut Scratch,
    rows: &mut RowWork,
    key: &GlyphKey,
    scale: f32,
    cancel: Option<&crate::CancelToken>,
) -> Drawing {
    // zeno は、折り返す曲線の制御点を輪郭から太さの何千倍も離れた所へ置くことがある。手間も
    // 画像の大きさも、輪郭と太さから見積もらずに、線にした道で確かめる。
    let Some(line) = stroked(outline, key.stroke as f32 / 8.0) else {
        return Err(GlyphError::TooLarge);
    };
    // 線にするのに時間がかかったあとは、塗る前にもう一度だけ確かめる。
    if cancel.is_some_and(crate::CancelToken::is_cancelled) {
        return Err(GlyphError::Cancelled);
    }
    // 画像は丸ごと確保するので、先に大きさを確かめる。
    match outline_pixels(&line) {
        None => return Ok(None),
        Some(pixels) if pixels > MAX_GLYPH_PIXELS => return Err(GlyphError::TooLarge),
        Some(_) => {}
    }
    if path_cost(rows, line.iter()).0 > line_work_limit(f32::from_bits(key.size_bits)) {
        return Err(GlyphError::TooLarge);
    }
    // `render` は大きさを決める前に上端を計算するので、swash の塗りと同じく、大きさを受け取って
    // から `render_into` で描く。
    let mut data = Vec::new();
    let placement = swash::zeno::Mask::with_scratch(&line, raster)
        .format(Format::Alpha)
        .origin(swash::zeno::Origin::BottomLeft)
        .inspect(|format, width, height| data.resize(format.buffer_size(width, height), 0))
        .render_into(&mut data[..], None);
    if placement.width == 0 || placement.height == 0 {
        return Ok(None);
    }
    Ok(Some(GlyphImage {
        kind: GlyphImageKind::Mask,
        left: placement.left,
        top: placement.top,
        width: placement.width,
        height: placement.height,
        data: data.into(),
        scale_bits: scale.to_bits(),
    }))
}

/// Draw the glyph of `key`: its image, `Ok(None)` when it has nothing to
/// draw, or why it cannot be drawn.
fn draw_glyph(
    scaling: &mut Scaling,
    png_cache: &mut color_bitmap::PngCache,
    font: &RenderFont,
    key: &GlyphKey,
    scale: f32,
    cancel: Option<&crate::CancelToken>,
) -> Drawing {
    // Size the glyph before drawing it: the image is allocated whole, and an allocation
    // that fails ends the process, which no guard can stop. An outline is sized from its
    // points; a colour bitmap sizes itself before it is decoded.
    let stopped = || cancel.is_some_and(crate::CancelToken::is_cancelled);
    let mut gate =
        outline_cost::Gate::new(&mut scaling.costs, font, key.font_id, key.weight, &stopped);
    let scaled = scale_glyph(
        &mut scaling.context,
        &mut scaling.outline,
        font,
        key,
        &mut gate,
    );
    // 輪郭をたどれない字形も、色のビットマップがあればそれを描く。
    let (scaled, refused) = match scaled {
        Ok(scaled) => (scaled, None),
        Err(GlyphError::Cancelled) => return Err(GlyphError::Cancelled),
        Err(refused) => (None, Some(refused)),
    };
    if scaled.is_some() {
        let commands = scaling.outline.path().commands();
        if outline_pixels(commands.clone()).is_some_and(|pixels| pixels > MAX_GLYPH_PIXELS) {
            return Err(GlyphError::TooLarge);
        }
        let (work, width, height) = path_cost(&mut scaling.rows, commands);
        if work > fill_work_limit(width, height, f32::from_bits(key.size_bits)) {
            return Err(GlyphError::TooLarge);
        }
    }
    let image = match render_image(scaling, png_cache, font, key, scaled) {
        Rendering::Image(image) => image,
        Rendering::Refused => return Err(GlyphError::TooLarge),
        Rendering::Nothing => {
            if let Some(refused) = refused {
                return Err(refused);
            }
            return if has_nothing_to_draw(font, key) {
                Ok(None)
            } else {
                Err(GlyphError::Failed)
            };
        }
    };
    // An image with no pixels is an empty glyph, however it came about
    // (a size so large that the rasteriser's box collapses to nothing).
    let pixels = u64::from(image.placement.width) * u64::from(image.placement.height);
    if pixels == 0 {
        return if has_colors(font, key) {
            Err(GlyphError::Failed)
        } else {
            Ok(None)
        };
    }
    if pixels > MAX_GLYPH_PIXELS {
        return Err(GlyphError::TooLarge);
    }
    let kind = match image.content {
        SwashContent::Mask => GlyphImageKind::Mask,
        SwashContent::Color => GlyphImageKind::Color,
        SwashContent::SubpixelMask => return Err(GlyphError::Failed),
    };
    Ok(Some(GlyphImage {
        kind,
        left: image.placement.left,
        top: image.placement.top,
        width: image.placement.width,
        height: image.placement.height,
        data: image.data.into(),
        scale_bits: scale.to_bits(),
    }))
}

/// Whether the face draws the glyph with colour layers or an SVG document.
/// Such a glyph often has no outline of its own, so an empty result does not
/// mean that it is blank.
fn has_colors(font: &RenderFont, key: &GlyphKey) -> bool {
    use skrifa::raw::TableProvider as _;
    use skrifa::{FontRef, GlyphId, MetadataProvider as _};

    let Ok(face) = FontRef::from_index(font.font.data(), font.index) else {
        return false;
    };
    let glyph = GlyphId::new(u32::from(key.glyph_id));
    face.color_glyphs().get(glyph).is_some()
        || face
            .svg()
            .is_ok_and(|svg| matches!(svg.glyph_data(glyph), Ok(Some(_))))
}

/// Whether a glyph that nothing could draw has nothing to draw: the face has
/// no outline and no colour bitmap for it (a space of a font of bitmaps), or
/// its outline is empty. A glyph number past the end of the face, a glyph of
/// colours, or an outline that cannot be read, is a failure.
fn has_nothing_to_draw(font: &RenderFont, key: &GlyphKey) -> bool {
    use skrifa::outline::{DrawSettings, OutlinePen};
    use skrifa::{FontRef, GlyphId, MetadataProvider as _};

    #[derive(Default)]
    struct Drawn(bool);
    impl OutlinePen for Drawn {
        fn move_to(&mut self, _: f32, _: f32) {}
        fn line_to(&mut self, _: f32, _: f32) {
            self.0 = true;
        }
        fn quad_to(&mut self, _: f32, _: f32, _: f32, _: f32) {
            self.0 = true;
        }
        fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {
            self.0 = true;
        }
        fn close(&mut self) {}
    }

    let Ok(face) = FontRef::from_index(font.font.data(), font.index) else {
        return false;
    };
    let glyph = GlyphId::new(u32::from(key.glyph_id));
    let count = face.glyph_metrics(
        skrifa::instance::Size::unscaled(),
        skrifa::instance::LocationRef::default(),
    );
    if u32::from(key.glyph_id) >= count.glyph_count() {
        return false;
    }
    if color_bitmap::has_bitmap(font.font.data(), font.index, key.glyph_id) || has_colors(font, key)
    {
        return false;
    }
    match face.outline_glyphs().get(glyph) {
        None => face.outline_glyphs().format().is_none(),
        Some(outline) => {
            let mut drawn = Drawn::default();
            let settings = DrawSettings::unhinted(
                skrifa::instance::Size::unscaled(),
                skrifa::instance::LocationRef::default(),
            );
            outline.draw(settings, &mut drawn).is_ok() && !drawn.0
        }
    }
}

/// What [`render_image`] made of a glyph.
enum Rendering {
    Image(swash::scale::image::Image),
    /// A colour bitmap that is too large to draw.
    Refused,
    /// Nothing drew it.
    Nothing,
}

/// Which outline [`scale_glyph`] left in the buffer.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scaled {
    /// The glyph's own outline.
    Plain,
    /// The outlines of its colour layers: the glyph has none of its own.
    Layers,
}

/// Scale the outline of the glyph into `outline`, slanted if the key says so.
fn scale_glyph(
    context: &mut ScaleContext,
    outline: &mut Outline,
    font: &RenderFont,
    key: &GlyphKey,
    gate: &mut outline_cost::Gate<'_>,
) -> std::result::Result<Option<Scaled>, GlyphError> {
    gate.glyph(key.glyph_id)?;
    let mut scaler = scaler(context, font.font_ref(), key);
    let scaled = if scaler.scale_outline_into(key.glyph_id, outline) {
        Scaled::Plain
    } else if scaler.has_color_outlines() && paint::has_layers_v0(font, key.glyph_id) {
        // 層の輪郭は色の手順が作る。ここでは、層があることだけを見る。
        Scaled::Layers
    } else {
        return Ok(None);
    };
    if key.flags.contains(GlyphFlags::FAKE_ITALIC) {
        outline.transform(&fake_italic());
    }
    Ok(Some(scaled))
}

/// 字形を描く。最も合う大きさの色のビットマップ、輪郭の順に試す（色の層の字形は、先に
/// `draw_layers` が手順から描く）。
///
/// 色のビットマップは swash に描かせず、[`color_bitmap`] で読み、大きさを決め、確保する前に断る
/// （字体は、運ぶときは小さく拡大すると大きいビットマップを持てるし、実際より小さいと言い張る
/// こともできる）。単色の輪郭は、大きさを確かめたときの物を塗る
/// （縮尺とヒンティングを 2 回しない）。
fn render_image(
    scaling: &mut Scaling,
    png_cache: &mut color_bitmap::PngCache,
    font: &RenderFont,
    key: &GlyphKey,
    scaled: Option<Scaled>,
) -> Rendering {
    match color_bitmap::render(
        key.font_id,
        font.font.data(),
        font.index,
        key.glyph_id,
        f32::from_bits(key.size_bits),
        png_cache,
    ) {
        color_bitmap::Drawn::Refused => return Rendering::Refused,
        color_bitmap::Drawn::Unusable => {}
        color_bitmap::Drawn::Image(bitmap) => {
            let mut image = swash::scale::image::Image::new();
            image.placement = swash::zeno::Placement {
                left: bitmap.left,
                top: bitmap.top,
                width: bitmap.width,
                height: bitmap.height,
            };
            image.content = SwashContent::Color;
            image.source = Source::ColorBitmap(StrikeWith::BestFit);
            image.data = bitmap.rgba;
            return Rendering::Image(image);
        }
    }
    if scaled != Some(Scaled::Plain) {
        return Rendering::Nothing;
    }
    Rendering::Image(fill_outline(&scaling.outline, &mut scaling.raster))
}

/// Fill a one-colour outline into a mask, the way swash's `Render` does for `Source::Outline`.
fn fill_outline(outline: &Outline, raster: &mut Scratch) -> swash::scale::image::Image {
    let mut image = swash::scale::image::Image::new();
    let data = &mut image.data;
    image.placement = Mask::with_scratch(outline.path(), raster)
        .format(Format::Alpha)
        .origin(Origin::BottomLeft)
        .inspect(|format, width, height| data.resize(format.buffer_size(width, height), 0))
        .render_into(&mut data[..], None);
    image.content = SwashContent::Mask;
    image.source = Source::Outline;
    image
}

/// 字体の環境の鍵のうち、システムの字体の部分。家族名・太さ・傾き・幅・面の番号・等幅か・PostScript 名を面ごとに混ぜてから、
/// 面の並びに依らないよう整列して使う。字体の中身は読まない（読まずに長さが分からない物があるので）。
/// 本の字体と、利用者が足した字体（そちらは中身で見分ける）は含めない。
///
/// 字体のデータベースの型に触れるのはこの関数と `environment_key_of` だけにする。
fn system_faces_key(system: &FontSystem, user: &HashMap<FontKey, UserFont>, h: &mut KeyWriter) {
    use fontdb::Style;
    let mut faces: Vec<u64> = system
        .db()
        .faces()
        .filter(|face| {
            !is_book_face(face) && !user.values().any(|font| font.hold.ids.contains(&face.id))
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
    dictionaries: &Dictionaries,
) -> LayoutEnvironmentKey {
    let mut h = KeyWriter::new();
    h.str("font-environment");
    // 代わりの字体の選び方が、漢字の字体の地域で変わる（ロケールの文字列でなく、そこから決めた地域）。
    h.u8(system.han().code());
    system_faces_key(system, user, &mut h);
    // 総称の家族名（serif などの行き先）。面が同じでも行き先が違えば、選ばれる字体が変わる。
    {
        use fontdb::Family;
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
    let mut users: Vec<(fontdb::ID, FontKey)> = user
        .iter()
        .filter_map(|(key, font)| font.hold.ids.iter().min().map(|id| (*id, *key)))
        .collect();
    users.sort_unstable();
    h.usize(users.len());
    for (_, (hash, len)) in users {
        h.u64(hash);
        h.usize(len);
    }
    // アプリが載せた辞書は、語の分け方、つまりページの切れ目を変える。
    dictionaries.hash_into(&mut h);
    // 同梱の英語の型が無いビルドは、英語の語の分け方が違う。
    #[cfg(not(feature = "hyphenation-en"))]
    h.str("no-bundled-english");
    // タイ語などを辞書で語に分ける機能は、行の分け方を変える。字のまとまりの表
    // （`unicode-segmentation`）は、ほかの Unicode の表と同じで鍵に入れない。
    #[cfg(feature = "complex-scripts")]
    {
        h.str("complex-scripts");
        for (_, version) in crate::layout::complex::DICTIONARY_VERSIONS {
            h.str(version);
        }
    }
    LayoutEnvironmentKey(h.finish())
}

impl FontState {
    /// 鍵を作り直す。システムの字体か利用者の字体が変わったあとに呼ぶ。
    pub(crate) fn refresh_environment_key(&mut self) {
        self.environment_key =
            environment_key_of(&self.system, &self.loaded_fonts, &self.dictionaries);
    }
}

impl Fonts {
    /// The smallest drawing scale [`Fonts::glyph_image`] accepts (and a renderer
    /// should accept): 1/64.
    pub const MIN_GLYPH_SCALE: f32 = 1.0 / 64.0;
    /// The largest drawing scale [`Fonts::glyph_image`] accepts (and a renderer
    /// should accept): 64.
    pub const MAX_GLYPH_SCALE: f32 = 64.0;

    pub(crate) fn new(system: FontSystem) -> Self {
        let environment_key =
            environment_key_of(&system, &HashMap::new(), &Dictionaries::default());
        let base_generics = generic::current_generic_families(system.db());
        Self {
            shared: Arc::new(Mutex::new(FontState {
                system,
                layout_workers: None,
                loaded_fonts: HashMap::new(),
                dictionaries: Arc::default(),
                retired: HashMap::new(),
                base_generics,
                book_fonts: HashMap::new(),
                generation: 0,
                releases: 0,
                environment_key,
                scaling: Scaling::default(),
                render_fonts: HashMap::new(),
                glyphs: GlyphCache::new(),
                paints: paint::PaintCache::default(),
                refused: 0,
            })),
        }
    }

    /// 利用者の字体の持ち手を作る。
    pub(crate) fn user_font_hold(&self, ids: Vec<fontdb::ID>) -> Arc<UserFontHold> {
        Arc::new(UserFontHold {
            state: Arc::downgrade(&self.shared),
            ids,
            removed: OnceLock::new(),
        })
    }

    /// 今ある利用者の字体の持ち手。組み始める前に取り、組んだページに使った分を持たせる。
    pub(crate) fn user_font_holds(&self) -> Vec<Arc<UserFontHold>> {
        self.lock()
            .loaded_fonts
            .values()
            .map(|font| Arc::clone(&font.hold))
            .collect()
    }

    /// 家族名が `family` の利用者の字体を外す。外した物が無ければ `false`。
    ///
    /// 名前は設定の `font_family` と同じく引く。同じ綴りの家族があればそれだけ、無ければ大文字と
    /// 小文字の違いを区別しない。
    pub(crate) fn remove_user_font(&self, family: &str) -> bool {
        // 外した持ち手と古い字体の一覧は、ロックを放してから落とす。
        let gone: Vec<UserFont>;
        let stale_workers;
        let old_system;
        {
            let mut state = self.lock();
            let matching = |same: &dyn Fn(&str) -> bool| -> Vec<FontKey> {
                state
                    .loaded_fonts
                    .iter()
                    .filter(|(_, font)| {
                        font.hold.ids.iter().any(|id| {
                            state.system.db().face(*id).is_some_and(|face| {
                                face.families.iter().any(|(name, _)| same(name))
                            })
                        })
                    })
                    .map(|(key, _)| *key)
                    .collect()
            };
            let mut keys = matching(&|name| name == family);
            if keys.is_empty() {
                keys = matching(&|name| name.eq_ignore_ascii_case(family));
            }
            if keys.is_empty() {
                return false;
            }
            let ids: Vec<fontdb::ID> = keys
                .iter()
                .flat_map(|key| state.loaded_fonts[key].hold.ids.iter().copied())
                .collect();
            // ページが持つ字体は、一覧から抜く前に、描く面を読んでおく。
            for key in &keys {
                let hold = Arc::clone(&state.loaded_fonts[key].hold);
                let faces = hold
                    .ids
                    .iter()
                    .map(|&id| {
                        let info = state.system.db().face(id);
                        let info = info.and_then(|face| FaceInfo::of(face, FaceSource::User));
                        (id, RenderFont::new(&mut state.system, id), info)
                    })
                    .collect();
                let _ = hold.removed.set(faces);
                // ここで持ち手は `loaded_fonts` にもあるので、ロックの中で最後にはならない。
            }
            let mut db = state.system.db().clone();
            for id in &ids {
                db.remove_face(*id);
            }
            generic::set_generic_families(&mut db, &state.base_generics);
            resolve_generic_families(&mut db, state.system.os());
            let system = new_font_system_with_han(state.system.han(), db);
            gone = keys
                .iter()
                .filter_map(|key| state.loaded_fonts.remove(key))
                .collect();
            state.retired.retain(|_, hold| hold.strong_count() > 0);
            for font in &gone {
                for &id in &font.hold.ids {
                    state.retired.insert(id, Arc::downgrade(&font.hold));
                }
            }
            old_system = std::mem::replace(&mut state.system, system);
            stale_workers = state.layout_workers.take();
            state.generation += 1;
            state.glyphs.forget_fonts(&ids);
            state.paints.forget_fonts(&ids);
            for id in &ids {
                state.render_fonts.remove(id);
            }
            state.refresh_environment_key();
        }
        drop(gone);
        drop(stale_workers);
        drop(old_system);
        true
    }

    /// システムと利用者の字体の環境の鍵。`Fonts::lock` を持ったまま呼ばない（ここで同じ錠を取るので、
    /// 持ったまま呼ぶと固まる）。
    pub(crate) fn dictionaries(&self) -> Arc<Dictionaries> {
        Arc::clone(&self.lock().dictionaries)
    }

    /// `language` の辞書を足すか置き換える。
    pub(crate) fn set_hyphenation(
        &self,
        language: &str,
        patterns: crate::HyphenationPatterns,
    ) -> crate::Result<()> {
        let mut state = self.lock();
        let mut dictionaries = Dictionaries::clone(&state.dictionaries);
        dictionaries.insert(language, patterns)?;
        state.dictionaries = Arc::new(dictionaries);
        state.refresh_environment_key();
        Ok(())
    }

    /// `language` の辞書を外す。載っていなければ `false`。
    pub(crate) fn remove_hyphenation(&self, language: &str) -> bool {
        let mut state = self.lock();
        let mut dictionaries = Dictionaries::clone(&state.dictionaries);
        if !dictionaries.remove(language) {
            return false;
        }
        state.dictionaries = Arc::new(dictionaries);
        state.refresh_environment_key();
        true
    }

    pub(crate) fn environment_key(&self) -> LayoutEnvironmentKey {
        self.lock().environment_key
    }

    /// システムと利用者の字体に、本が借りている字体（`books`）を足した環境の鍵。本の字体が無ければ、
    /// システムと利用者の字体の鍵のまま。`Fonts::lock` を持ったまま呼ばない（`environment_key` と同じ）。
    pub(crate) fn environment_key_with(&self, books: &[FontKey]) -> LayoutEnvironmentKey {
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
        LayoutEnvironmentKey(h.finish())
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

    /// 本の字体を除く面（利用者の字体と OS の字体）が、`text` の字をすべて持つか。どの面を
    /// 代わりに選ぶかの総当たりと同じく、OS の表が禁じる家族は数えない。合成済みの字は、分解した
    /// 字をすべて持つ面があれば持つとする（整形で分けて組める）。
    pub(crate) fn covers(&self, text: &str) -> bool {
        use skrifa::MetadataProvider as _;
        use unicode_normalization::UnicodeNormalization as _;
        let mut wanted: std::collections::BTreeSet<char> =
            text.chars().filter(|&c| needs_glyph(c)).collect();
        if wanted.is_empty() {
            return true;
        }
        let state = self.lock();
        let db = state.system.db();
        let forbidden = state.system.os().forbidden();
        for face in db.faces() {
            if is_book_face(face)
                || forbidden.iter().any(|name| {
                    face.families
                        .iter()
                        .any(|(family, _)| family.as_str() == *name)
                })
            {
                continue;
            }
            db.with_face_data(face.id, |data, index| {
                if let Ok(font) = skrifa::FontRef::from_index(data, index) {
                    let map = font.charmap();
                    wanted.retain(|&c| {
                        map.map(c).is_none()
                            && !std::iter::once(c).nfd().all(|part| map.map(part).is_some())
                    });
                }
            });
            if wanted.is_empty() {
                return true;
            }
        }
        false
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
            let gone_ids: Vec<fontdb::ID> = gone
                .iter()
                .flat_map(|key| state.book_fonts[key].ids.iter().copied())
                .collect();
            let new_system = (!gone_ids.is_empty()).then(|| {
                let mut db = state.system.db().clone();
                for id in &gone_ids {
                    db.remove_face(*id);
                }
                new_font_system_with_han(state.system.han(), db)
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
                    state.paints.forget_fonts(&gone_ids);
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
        use fontdb::{Database, Language, Source, Style};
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
        let families = faces
            .iter()
            .map(|face| {
                face.families
                    .first()
                    .map_or_else(String::new, |f| f.0.clone())
            })
            .collect();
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
            families,
            lazy: None,
            refs: 1,
        };
        state.book_fonts.insert(key, font.clone());
        Some(font)
    }

    /// The family, weight, style and origin of the face `id`, or `None` when
    /// the face is not loaded (a font of a book whose pages are all gone).
    /// A user font that was removed is still told of while a page laid out
    /// with it lives.
    pub fn face_info(&self, id: FontId) -> Option<FaceInfo> {
        // 持ち手は、ロックより後に落ちるように先に置く（落ちるときに同じロックを取る）。
        let held;
        let state = self.lock();
        held = state.held(id.0);
        if let Some(hold) = &held {
            if let Some(face) = hold.removed_face(id.0) {
                return face.2.clone();
            }
        }
        let face = state.system.db().face(id.0)?;
        for book in state.book_fonts.values() {
            if let Some(at) = book.ids.iter().position(|&known| known == id.0) {
                let mut info = FaceInfo::of(face, FaceSource::Book)?;
                let Some(lazy) = &book.lazy else {
                    info.family.clone_from(book.families.get(at)?);
                    return Some(info);
                };
                // ほどくのは一覧の錠の外で。持ち手は、錠より後に落ちる。
                let lazy = Arc::clone(lazy);
                drop(state);
                let (weight, italic) = lazy.metadata()?;
                info.family = lazy.family()?.to_string();
                info.weight = FontWeight(weight);
                info.italic = italic;
                return Some(info);
            }
        }
        let user = state
            .loaded_fonts
            .values()
            .any(|font| font.hold.ids.contains(&id.0));
        let source = if user {
            FaceSource::User
        } else {
            FaceSource::System
        };
        FaceInfo::of(face, source)
    }

    /// The box that the face states holds every one of its glyphs, in ems from
    /// the origin of a glyph on its baseline, with y down. It is one box for
    /// the whole face (the `head` table), not the box of a glyph, and it is the
    /// value the font states: it is not checked against the outlines.
    ///
    /// A renderer can use it to tell which glyphs are too far from a part of a
    /// page to reach it. To bound how far a glyph goes past each side of its
    /// [`Glyph::cell`], in page units: take the distance from the origin to the
    /// farthest side of this box; add one em for the place of the origin in the
    /// cell; take at least three ems for that sum, whatever the box says,
    /// because a font can state too small a box; for [`GlyphFlags::FAKE_ITALIC`], add a quarter of the farther of
    /// its top and bottom; multiply by [`Glyph::font_size`]; then add half the
    /// width of a stroke and the larger absolute coordinate of
    /// [`Glyph::offset`]. On the device, leave about two pixels more on every
    /// side for antialiasing and hinting.
    ///
    /// `None` when the box does not say that much: a variable face, a face
    /// with colour layers or bitmaps, one that cannot be read, or one that is
    /// not in these `Fonts`. Asking reads the face, which stays read as after
    /// drawing a glyph of it.
    pub fn font_bounds(&self, id: FontId) -> Option<Rect> {
        // 持ち手は、ロックより後に落ちるように先に置く（落ちるときに同じロックを取る）。
        let held;
        let mut state = self.lock();
        held = state.held(id.0);
        let FontState {
            system,
            render_fonts,
            ..
        } = &mut *state;
        crate::book::guarded(
            || None,
            || {
                render_font(system, render_fonts, held.as_deref(), id.0)
                    .ok()
                    .flatten()
                    .and_then(|font| font.bounds)
            },
        )
    }

    /// [`Fonts::add_book_font`] と同じく登録して参照を 1 つ借りるが、中身は読まず、初めて
    /// 読むときにほどく。面は 1 つで、太さと斜体は宣言の値を使う。
    pub(crate) fn add_lazy_book_font(
        &self,
        key: FontKey,
        packed: Arc<Vec<u8>>,
        weight: u16,
        italic: bool,
    ) -> BookFont {
        let mut state = self.lock();
        if let Some(known) = state.book_fonts.get_mut(&key) {
            known.refs += 1;
            return known.clone();
        }
        let lazy = Arc::new(LazyFont::new(packed));
        let internal = internal_family_name(key);
        let english = fontdb::Language::English_UnitedStates;
        let id = state.system.db_mut().push_face_info(fontdb::FaceInfo {
            id: fontdb::ID::dummy(),
            source: fontdb::Source::Binary(Arc::clone(&lazy) as _),
            index: 0,
            families: vec![
                (internal.clone(), english),
                (BOOK_FAMILY_MARKER.to_string(), english),
                (BOOK_LATE_MARKER.to_string(), english),
            ],
            post_script_name: internal.clone(),
            style: if italic {
                fontdb::Style::Italic
            } else {
                fontdb::Style::Normal
            },
            weight: fontdb::Weight(weight),
            stretch: fontdb::Stretch::Normal,
            monospaced: false,
        });
        state.generation += 1;
        let font = BookFont {
            internal,
            weight,
            italic,
            ids: vec![id],
            families: Vec::new(),
            lazy: Some(lazy),
            refs: 1,
        };
        state.book_fonts.insert(key, font.clone());
        font
    }

    /// ほどいた、遅らせた本の字体の数と、遅らせた本の字体の数。
    #[cfg(test)]
    pub(crate) fn lazy_fonts(&self) -> (usize, usize) {
        let state = self.lock();
        let lazy = state.book_fonts.values().filter_map(|f| f.lazy.as_ref());
        lazy.fold((0, 0), |(expanded, all), font| {
            (expanded + usize::from(font.was_expanded()), all + 1)
        })
    }

    /// The image of one glyph drawn at `scale` device pixels per page unit
    /// (remembered inside for the next call).
    ///
    /// A page is laid out in page units (CSS pixels), and `scale` is what a
    /// renderer multiplies them by to get device pixels: `1.0` draws the glyph
    /// at its font size in pixels, `2.0` at twice that. The glyph is drawn at
    /// the scaled size, not drawn at one size and stretched, so a larger scale
    /// gives a sharper image. Put the image on the page at
    /// [`Glyph::image_position`](crate::Glyph::image_position),
    /// which uses the scale kept in the image.
    ///
    /// Returns `Ok(None)` when there is nothing to draw (a space), and a
    /// [`GlyphError`] when the glyph should be drawn and cannot be: `scale`
    /// is not a number from [`Fonts::MIN_GLYPH_SCALE`] to [`Fonts::MAX_GLYPH_SCALE`], the font is not
    /// in these `Fonts`, the image would have more than 16 Mpx or the size on
    /// the device is over 16,384 px, the outline has so many edges across the
    /// same rows that filling it would take too long, or the font could not
    /// draw it. A renderer skips a glyph that has no image.
    ///
    /// How long filling may take grows with the pixels of the image, up to a
    /// fixed ceiling, so a very intricate outline that is drawn in small text
    /// may be refused when it is drawn large. Ordinary fonts stay well inside
    /// the limit. [`EngineStats::refused_glyphs`](crate::EngineStats::refused_glyphs)
    /// counts the glyphs that are refused as [`GlyphError::TooLarge`].
    ///
    /// Reading an outline is limited too, whatever the size, for a font of a
    /// book and for a font the app loaded: the steps of a CFF or CFF2 glyph
    /// may be at most 65,536 bytes, counting a subroutine each time it is
    /// called, and a composite TrueType or `VARC` glyph may have at most
    /// 65,536 points and call at most 2,048 parts. A glyph of colour layers is
    /// held to these limits with all of its layers together. The fonts that
    /// the operating system installed are trusted and are not held to them.
    /// The time that the hinting instructions of a TrueType font take is not
    /// counted.
    ///
    /// A glyph of colour layers (the `COLR` table, versions 0 and 1) is drawn in
    /// colour, in the first palette of the font, from the steps that
    /// [`Fonts::glyph_paint`] gives; a layer in the colour of the text takes
    /// the [colour](Glyph::color) of the glyph. When it has too many
    /// layers or would take too much painting at this size (too many pixels, or
    /// paths with too many edges across the same rows), or when the
    /// `color-glyphs` feature is off, its one-colour outline is drawn as a mask
    /// instead, and a glyph without one is a [`GlyphError`]. A glyph with layers
    /// of both versions is drawn from those of version 0 when version 1 is over
    /// a limit and they are not.
    /// These glyphs are not hinted: their steps are the same at every size.
    ///
    /// A glyph that a colour bitmap font (`sbix`, or `CBLC` and `CBDT`) holds as a PNG is drawn from that
    /// PNG. It gets no image, and its outline is not drawn in its place, when the PNG says it is more
    /// than 2,048 pixels on a side or more than 4 Mpx, when the PNG is too short to hold the pixels
    /// that it says it has, or when the bitmap scaled to the size on the device would be over the
    /// 16 Mpx above. The check is made from the header of the PNG, before anything is decoded. A
    /// bitmap that is not a PNG (raw BGRA, a black and white mask), a `CBLC` strike that does not
    /// say its bit depth is 32, and a PNG that does not decode are not used as bitmaps: a glyph
    /// that has an outline is drawn from the outline then.
    pub fn glyph_image(
        &self,
        glyph: Glyph<'_>,
        scale: f32,
    ) -> std::result::Result<Option<GlyphImage>, GlyphError> {
        let glyph = glyph.placement();
        if !is_valid_scale(scale) {
            return Err(GlyphError::InvalidScale);
        }
        // The font code is given sizes and glyph numbers that a book chose; a
        // panic in it is a failed glyph, not a crashed renderer.
        crate::book::guarded(
            || Err(GlyphError::Failed),
            || self.glyph_image_unguarded(glyph, scale, 0, None),
        )
    }

    /// [`Fonts::glyph_image`], given up when `cancel` is cancelled. A colour
    /// glyph made of layers can take long, and is looked at between its
    /// layers. A glyph that was given up is not remembered and not counted as
    /// refused, so the next call draws it.
    ///
    /// # Errors
    ///
    /// As [`Fonts::glyph_image`], and [`GlyphError::Cancelled`].
    pub fn glyph_image_with_cancel(
        &self,
        glyph: Glyph<'_>,
        scale: f32,
        cancel: &crate::CancelToken,
    ) -> std::result::Result<Option<GlyphImage>, GlyphError> {
        let glyph = glyph.placement();
        if !is_valid_scale(scale) {
            return Err(GlyphError::InvalidScale);
        }
        if cancel.is_cancelled() {
            return Err(GlyphError::Cancelled);
        }
        crate::book::guarded(
            || Err(GlyphError::Failed),
            || self.glyph_image_unguarded(glyph, scale, 0, Some(cancel)),
        )
    }

    /// The image of the line of a glyph (`-webkit-text-stroke`), placed like
    /// [`Fonts::glyph_image`]: a mask to be painted in the colour of
    /// [`DisplayEffects::stroke`]. The line lies half inside and half outside
    /// the outline the fill is drawn from, with round joins.
    ///
    /// Draw the fill first and the line over it, or the other way round for
    /// [`StrokeOrder::BelowFill`]. So that the line of one glyph is not covered
    /// by the next, draw all the fills of consecutive glyphs that have the same
    /// stroke and no other effect, then all their lines (or the other way round).
    ///
    /// Returns `Ok(None)` when the glyph has no stroke, when the line is thinner
    /// than 1/16 of a device pixel, or when there is nothing to draw (a space).
    /// When no line is drawn (it cannot be, or it is too thin) and the fill is
    /// transparent, paint the glyph in the colour of the line so that the text
    /// does not vanish.
    ///
    /// The work allowed for one line grows with the text only up to a fixed
    /// amount, so at very large sizes dense glyphs lose a wide line and the
    /// same text can look different when the drawing is enlarged. In a
    /// measurement with a dense CJK font, a line 1/3 of the size wide was
    /// first refused at about 1,300 device pixels and one 1/4 of the size at
    /// about 2,200. At 4,000 most such lines are refused because their images
    /// would be too large. [`EngineStats::refused_glyphs`] counts the
    /// refusals.
    ///
    /// # Errors
    ///
    /// As [`Fonts::glyph_image`], and [`GlyphError::NoOutline`] for a glyph
    /// whose fill is a colour picture, [`GlyphError::TooLarge`] when the
    /// line along the outline would be too large or take too long to draw (a
    /// very wide line on a very large glyph, a line that is very wide for
    /// small text, or an outline with very many steps).
    ///
    /// [`DisplayEffects::stroke`]: crate::DisplayEffects::stroke
    /// [`StrokeOrder::BelowFill`]: crate::StrokeOrder::BelowFill
    /// [`EngineStats::refused_glyphs`]: crate::EngineStats::refused_glyphs
    pub fn glyph_stroke_image(
        &self,
        glyph: Glyph<'_>,
        scale: f32,
    ) -> std::result::Result<Option<GlyphImage>, GlyphError> {
        let glyph = glyph.placement();
        self.stroke_image(glyph, scale, None)
    }

    /// [`Fonts::glyph_stroke_image`], given up when `cancel` is cancelled. For
    /// a glyph that has colour layers, finding out whether it takes a line
    /// draws those layers, which can take long.
    ///
    /// The token is looked at between glyphs, between the steps of colour
    /// layers and before a line is painted. A glyph of one colour, and one line
    /// being painted, are not stopped partway.
    ///
    /// # Errors
    ///
    /// As [`Fonts::glyph_stroke_image`], and [`GlyphError::Cancelled`].
    pub fn glyph_stroke_image_with_cancel(
        &self,
        glyph: Glyph<'_>,
        scale: f32,
        cancel: &crate::CancelToken,
    ) -> std::result::Result<Option<GlyphImage>, GlyphError> {
        let glyph = glyph.placement();
        if cancel.is_cancelled() {
            return Err(GlyphError::Cancelled);
        }
        self.stroke_image(glyph, scale, Some(cancel))
    }

    fn stroke_image<E: EffectsRef>(
        &self,
        glyph: &GlyphPlacement<E>,
        scale: f32,
        cancel: Option<&crate::CancelToken>,
    ) -> std::result::Result<Option<GlyphImage>, GlyphError> {
        if !is_valid_scale(scale) {
            return Err(GlyphError::InvalidScale);
        }
        let Some(line) = glyph.effects().stroke else {
            return Ok(None);
        };
        // 装置の画素で 1/8 きざみに丸める。非数と 0 以下は、線が無い。
        let units = (line.width * scale * 8.0).round();
        if units.is_nan() || units < 1.0 {
            return Ok(None);
        }
        if units > MAX_GLYPH_DEVICE_SIZE * 8.0 {
            return Err(GlyphError::TooLarge);
        }
        crate::book::guarded(
            || Err(GlyphError::Failed),
            || self.glyph_image_unguarded(glyph, scale, units as u32, cancel),
        )
    }

    fn glyph_image_unguarded<E: EffectsRef>(
        &self,
        glyph: &GlyphPlacement<E>,
        scale: f32,
        stroke: u32,
        cancel: Option<&crate::CancelToken>,
    ) -> Drawing {
        let device_size = glyph.font_size * scale;
        if !device_size.is_finite() || device_size > MAX_GLYPH_DEVICE_SIZE {
            return Err(GlyphError::TooLarge);
        }
        // 持ち手は、ロックより後に落ちるように先に置く（落ちるときに同じロックを取る）。
        let held;
        let mut state = self.lock();
        held = state.held(glyph.font_id.0);
        let FontState {
            system,
            scaling,
            render_fonts,
            glyphs,
            paints,
            refused,
            ..
        } = &mut *state;
        let font = render_font(system, render_fonts, held.as_deref(), glyph.font_id.0)?;
        let weight = drawn_weight(font, glyph);
        #[cfg_attr(not(feature = "color-glyphs"), allow(unused_mut))]
        let mut key = GlyphKey {
            font_id: glyph.font_id.0,
            glyph_id: glyph.glyph_id,
            size_bits: device_size.to_bits(),
            weight,
            flags: glyph.flags(),
            foreground: None,
            stroke,
        };
        // 線は覆いの画像で、字の色で絵が変わらない。
        if stroke == 0
            && !paints.foreground.is_empty()
            && paints.foreground.contains(&paint::PaintKey::of(&key))
            && !glyphs.images.contains_key(&key)
        {
            key.foreground = Some(glyph.color().to_array());
        }
        if let Some(drawing) = glyphs.images.get(&key) {
            return drawing.clone().map(|image| {
                image.map(|image| GlyphImage {
                    scale_bits: scale.to_bits(),
                    ..image
                })
            });
        }
        #[cfg(test)]
        crate::book::fault::check("glyph");
        // Size the glyph before drawing it: the image is allocated whole, and an allocation
        // that fails ends the process, which no guard can stop. An outline is sized from its
        // points; a colour bitmap sizes itself before it is decoded.
        let refused_color = paints.refused;
        let drawing = match font {
            None => Err(GlyphError::Failed),
            Some(font) if key.stroke > 0 => {
                match stroke_outline(
                    scaling,
                    &mut glyphs.png,
                    #[cfg(feature = "color-glyphs")]
                    paints,
                    font,
                    &key,
                    scale,
                    cancel,
                ) {
                    Ok(outline) => {
                        // 塗る道具と字体の版は、輪郭を作ったロックの中で取る。放してから取ると、その
                        // 間の入れ替わりを見落とし、古い字体の線を覚える。
                        let painting = Painting {
                            raster: std::mem::take(&mut scaling.raster),
                            rows: std::mem::take(&mut scaling.rows),
                            fonts_at: (state.generation, state.releases),
                        };
                        drop(state);
                        return self.paint_stroke_unlocked(&outline, painting, key, scale, cancel);
                    }
                    Err(drawing) => drawing,
                }
            }
            #[cfg(feature = "color-glyphs")]
            Some(font) if paint::has_color_layers(font, key.glyph_id) => draw_layers(
                scaling,
                &mut glyphs.png,
                paints,
                font,
                &mut key,
                glyph.color(),
                scale,
                cancel,
            ),
            Some(font) => draw_glyph(scaling, &mut glyphs.png, font, &key, scale, cancel),
        };
        // 途中でやめた字形は、覚えも数えもしない。
        if drawing == Err(GlyphError::Cancelled) {
            return drawing;
        }
        // 色の層の字形を単色でも出せなかった分は、描く所で数えてある。
        if drawing == Err(GlyphError::TooLarge) && paints.refused == refused_color {
            *refused += 1;
        }
        glyphs.insert(key, drawing.clone());
        drawing
    }

    /// 線の画像を、字体のロックを持たずに描いて覚える。待っている組版や字形の取得は、その間も
    /// 進める。
    fn paint_stroke_unlocked(
        &self,
        outline: &[Command],
        painting: Painting,
        key: GlyphKey,
        scale: f32,
        cancel: Option<&crate::CancelToken>,
    ) -> Drawing {
        let Painting {
            mut raster,
            mut rows,
            fonts_at,
        } = painting;
        #[cfg(test)]
        tests::while_painting_a_stroke(self);
        let drawing = paint_stroke(outline, &mut raster, &mut rows, &key, scale, cancel);
        let mut state = self.lock();
        // 描いている間に字体の出入りか手放しがあれば、何も覚えない。
        let unchanged = fonts_at == (state.generation, state.releases);
        if unchanged {
            state.scaling.raster = raster;
            state.scaling.rows = rows;
        }
        // 途中でやめた字形は、覚えも数えもしない。
        if drawing == Err(GlyphError::Cancelled) {
            return drawing;
        }
        if drawing == Err(GlyphError::TooLarge) {
            state.refused += 1;
        }
        // ほかのスレッドが先に同じ線を覚えていれば、そのままにする。
        if unchanged && !state.glyphs.images.contains_key(&key) {
            state.glyphs.insert(key, drawing.clone());
        }
        drawing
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
    ///
    /// It forgets the glyph images and the outlines of colour glyphs, and keeps
    /// their storage. [`Fonts::release_memory`] also gives back the storage and
    /// what else the fonts remember.
    pub fn clear_glyph_cache(&self) {
        let mut state = self.lock();
        state.glyphs.clear();
        state.paints.clear();
    }

    /// The same as [`Engine::release_memory`](crate::Engine::release_memory),
    /// for code that holds the `Fonts` only, such as one that keeps pages after
    /// the engine is dropped.
    pub fn release_memory(&self) {
        // 手放す物は、ロックを返してから落とす。
        let released = {
            let mut state = self.lock();
            state.releases += 1;
            (
                state.layout_workers.take(),
                std::mem::take(&mut state.render_fonts),
                std::mem::take(&mut state.scaling),
                state.glyphs.release(),
                state.paints.release(),
                state.system.release(),
            )
        };
        drop(released);
    }

    /// 休んでいて、次の組版のために持っている働き手の数。
    pub(crate) fn idle_workers(&self) -> usize {
        let state = self.lock();
        state
            .layout_workers
            .as_ref()
            .map_or(0, |pool| pool.workers.len())
    }

    /// How many glyph images are remembered and how many bytes they take
    /// (the pixels, and a fixed amount for each image). Both stay under a
    /// ceiling (32,768 images and 64 MiB): when it is reached, the oldest
    /// images are forgotten first.
    pub(crate) fn glyph_cache_size(&self) -> (usize, usize) {
        let state = self.lock();
        (state.glyphs.order.len(), state.glyphs.bytes)
    }

    /// 上限を超えて画像や線を作らなかった回数。
    pub(crate) fn refused_glyphs(&self) -> usize {
        self.lock().refused
    }

    /// 上限を超えて単色にした色の字形の数と、単色でも出せなかった数。
    pub(crate) fn color_glyph_limits(&self) -> (usize, usize) {
        let state = self.lock();
        (state.paints.reduced, state.paints.refused)
    }
}

impl Fonts {
    /// The font file behind a [`FontId`], for a renderer that draws the
    /// outlines itself instead of asking for [`Fonts::glyph_image`].
    ///
    /// Returns `None` when the font is not in these `Fonts`, or when its
    /// file could not be read the first time it was needed (a system font
    /// that was uninstalled). The file is read once and shared, so a file
    /// that becomes unreadable later does not change the answer while these
    /// `Fonts` live.
    pub fn font_data(&self, id: FontId) -> Option<FontData> {
        // 持ち手は、ロックより後に落ちるように先に置く。
        let held;
        let mut state = self.lock();
        held = state.held(id.0);
        let FontState {
            system,
            render_fonts,
            ..
        } = &mut *state;
        // 一度使った面は、同じ写し（mmap）を返す。ファイルを毎回読み直さない。swash が読めない
        // 面も、ファイルは返せる。
        let font = match render_font(system, render_fonts, held.as_deref(), id.0) {
            Ok(Some(font)) => Arc::clone(&font.font),
            _ => system.get_font(id.0)?,
        };
        let (bytes, face_index) = (font.shared(), font.index());
        Some(FontData { bytes, face_index })
    }
}

impl fmt::Debug for Fonts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Fonts").finish_non_exhaustive()
    }
}

/// 線をロックの外で塗るために、輪郭を作ったロックの中で取る物。
struct Painting {
    raster: Scratch,
    rows: RowWork,
    /// 輪郭を作ったときの、字体の世代と手放しの回数。
    fonts_at: (u64, u64),
}

#[cfg(test)]
mod tests {
    use super::*;

    type Hook = fn(&Fonts);
    thread_local! {
        static WHILE_PAINTING: std::cell::Cell<Option<Hook>> = const { std::cell::Cell::new(None) };
    }

    /// 線を塗っている間（ロックの外）に呼ぶ。
    pub(super) fn while_painting_a_stroke(fonts: &Fonts) {
        if let Some(hook) = WHILE_PAINTING.take() {
            hook(fonts);
        }
    }

    #[test]
    fn a_line_is_painted_without_the_font_lock() {
        use crate::display::DisplayItem;
        use crate::{Book, LayoutSettings};
        let mut engine = crate::Engine::builder().system_fonts(false).build();
        let family = engine
            .load_user_font_bytes(include_bytes!("../tests/fonts/HayateTestSerif.ttf"))
            .unwrap()
            .families
            .remove(0);
        let settings = LayoutSettings {
            font_family: family,
            ..LayoutSettings::default()
        };
        let html = "<p style=\"-webkit-text-stroke:2px red\">\u{25CB}</p>";
        let pages = engine
            .session(Book::from_html(html, "t").unwrap())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let glyph = pages
            .iter()
            .flat_map(|page| page.items.iter())
            .find_map(|item| match item {
                DisplayItem::Glyph(g) => Some(g.clone()),
                _ => None,
            })
            .expect("the glyph");
        let fonts = engine.fonts();
        let paint = || {
            fonts
                .glyph_stroke_image(crate::Glyph::new(&glyph), 1.0)
                .unwrap()
                .unwrap()
        };
        // 輪郭を作ったロックを放した直後に手放すか字体を足すと、描いた物は覚えない。
        let changes: [Hook; 2] = [
            |fonts| {
                assert!(fonts.shared.try_lock().is_ok());
                fonts.release_memory();
            },
            |fonts| {
                let font = include_bytes!("../tests/fonts/HayateTestSerif.ttf").to_vec();
                fonts
                    .add_book_font((1, font.len()), std::sync::Arc::new(font))
                    .expect("the book font");
            },
        ];
        let mut first = None;
        for change in changes {
            WHILE_PAINTING.set(Some(change));
            first = Some(paint());
            assert!(WHILE_PAINTING.take().is_none(), "the line was painted");
            assert!(fonts.lock().glyphs.images.is_empty());
        }
        let first = first.expect("painted");
        let again = fonts
            .glyph_stroke_image(crate::Glyph::new(&glyph), 1.0)
            .unwrap()
            .unwrap();
        assert_eq!(first.data, again.data);
        assert_eq!(fonts.lock().glyphs.images.len(), 1);
    }

    fn path_work<C: Borrow<Command>>(
        rows: &mut RowWork,
        commands: impl IntoIterator<Item = C> + Clone,
    ) -> u64 {
        path_cost(rows, commands).0
    }

    #[test]
    fn the_limits_grow_with_the_picture_between_a_floor_and_a_ceiling() {
        assert_eq!(fill_work_limit(8, 8, 8.0), MIN_ROW_WORK);
        assert_eq!(fill_work_limit(100, 100, 100.0), 100 * 100 * 256);
        assert_eq!(fill_work_limit(1000, 100, 1000.0), 100 * 256 * 256);
        assert_eq!(fill_work_limit(1000, 4000, 1000.0), MAX_ROW_WORK);
        // 箱が字の大きさよりずっと大きいと言っても、上限は字の大きさで決まる。
        assert_eq!(fill_work_limit(3000, 3000, 10.0), 61 * 61 * 256);
        assert_eq!(line_work_limit(2.0), MIN_LINE_ROW_WORK);
        assert_eq!(line_work_limit(10.0), MIN_LINE_ROW_WORK);
        assert_eq!(line_work_limit(100.0), 100 * 100 * 6144);
        assert_eq!(line_work_limit(1000.0), MAX_DENSE_ROW_WORK);
    }

    #[cfg(feature = "color-glyphs")]
    #[test]
    fn the_colour_limit_grows_with_the_picture_between_a_floor_and_a_ceiling() {
        assert_eq!(color_work_limit(16, 16, 16.0), MIN_COLOR_ROW_WORK);
        assert_eq!(color_work_limit(100, 100, 100.0), 100 * 100 * 256 * 32);
        assert_eq!(color_work_limit(1000, 1000, 1000.0), MAX_DENSE_ROW_WORK);
        assert_eq!(color_work_limit(3000, 3000, 10.0), 41 * 41 * 256 * 32);
    }

    /// 字体が遠くに点を置いて箱を大きく言っても、小さい字の上限は上がらない。
    #[test]
    fn the_box_a_font_claims_does_not_raise_the_limit() {
        use swash::zeno::Point;
        let mut commands = Vec::new();
        for x in 0..100 {
            let x = x as f32;
            commands.push(Command::MoveTo(Point::new(x, 0.0)));
            commands.push(Command::LineTo(Point::new(x, 200.0)));
            commands.push(Command::Close);
        }
        let mut rows = RowWork::default();
        let (small, width, height) = path_cost(&mut rows, commands.iter());
        let limit = fill_work_limit(width, height, 10.0);
        assert!(small > limit, "{small} {limit}");
        commands.push(Command::MoveTo(Point::new(5000.0, 5000.0)));
        let (claimed, width, height) = path_cost(&mut rows, commands.iter());
        assert!(claimed > fill_work_limit(width, height, 10.0));
        assert_eq!(fill_work_limit(width, height, 10.0), 61 * 61 * 256);
    }

    #[test]
    fn no_glyph_of_the_ordinary_test_fonts_is_refused_at_any_size() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fonts");
        let mut context = ScaleContext::new();
        let mut rows = RowWork::default();
        let mut seen = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            // 上限を超えるように作った字体は除く。
            if ![".ttf", ".otf", ".ttc"]
                .iter()
                .any(|end| name.ends_with(end))
                || ["Bomb", "ColorPaint", "ColorLayers", "Cbdt", "Stroke"]
                    .iter()
                    .any(|made| name.contains(made))
            {
                continue;
            }
            let data = std::fs::read(&path).unwrap();
            for font in (0..).map_while(|face| swash::FontRef::from_index(&data, face)) {
                for size in [6.0f32, 10.0, 16.0, 48.0, 256.0, 2048.0, 4000.0] {
                    let mut scaler = context.builder(font).size(size).hint(true).build();
                    for id in 0..font.glyph_metrics(&[]).glyph_count() {
                        let Some(outline) = scaler.scale_outline(id) else {
                            continue;
                        };
                        if outline_pixels(outline.path().commands())
                            .is_some_and(|pixels| pixels > MAX_GLYPH_PIXELS)
                        {
                            continue;
                        }
                        let (work, width, height) = path_cost(&mut rows, outline.path().commands());
                        assert!(
                            work <= fill_work_limit(width, height, size),
                            "{name} {id} {size}: {work}"
                        );
                        seen += 1;
                        // 縁も同じ字形で確かめる。太さは字の大きさに合わせた 4 通りと、
                        // 小さい字の 1 画素。4000 画素の太い縁は上限に当たることがあるので、
                        // 細い縁だけを確かめる。
                        let parts: &[f32] = if size > 2048.0 {
                            &[32.0]
                        } else {
                            &[32.0, 16.0, 8.0, 4.0]
                        };
                        let thin = (size <= 16.0).then_some(1.0);
                        for width in parts.iter().map(|part| size / part).chain(thin) {
                            let line = stroked(outline.path(), width).expect(&name);
                            if outline_pixels(&line).is_some_and(|pixels| pixels > MAX_GLYPH_PIXELS)
                            {
                                continue;
                            }
                            let work = path_cost(&mut rows, line.iter()).0;
                            assert!(
                                work <= line_work_limit(size),
                                "{name} {id} {size} {width}: {work}"
                            );
                        }
                    }
                }
            }
        }
        assert!(seen > 1000, "{seen}");
    }

    #[test]
    fn glyph_flags_keep_the_bit_values() {
        // 旗の値は、字形の画像の鍵と公開の `bits()` に出るので、数で固定する。
        assert_eq!(GlyphFlags::FAKE_ITALIC.bits(), 1);
        assert_eq!(GlyphFlags::DISABLE_HINTING.bits(), 2);
        assert_eq!(GlyphFlags::PIXEL_FONT.bits(), 4);
        let both = GlyphFlags::from_bits_truncate(3);
        assert!(both.contains(GlyphFlags::FAKE_ITALIC));
        assert!(both.contains(GlyphFlags::DISABLE_HINTING));
        assert!(!both.contains(GlyphFlags::PIXEL_FONT));
        assert_eq!(GlyphFlags::from_bits_truncate(0x18), GlyphFlags::empty());
        assert!(GlyphFlags::default().is_empty());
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
        let id = fontdb::ID::dummy();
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
        // 一度使った面は、呼ぶたびに同じ中身（ファイルの字体は同じ写し）を返す。読み直さない。
        let again = fonts.font_data(glyph.font_id).expect("font data");
        assert_eq!(data.bytes().as_ptr(), again.bytes().as_ptr());
        let unknown = FontId(fontdb::ID::dummy());
        assert!(fonts.font_data(unknown).is_none());
    }

    /// ファイルの字体は、1 度読んだ面を同じ写しで返す（`font_data` も、整形も同じ写しを通る）。
    #[test]
    fn a_font_file_is_mapped_once_and_shared() {
        let path = std::env::temp_dir().join(format!("hayate-font-map-{}.ttf", std::process::id()));
        std::fs::write(&path, include_bytes!("../tests/fonts/HayateTestSerif.ttf")).unwrap();
        let mut db = fontdb::Database::new();
        db.load_font_source(fontdb::Source::File(path.clone()));
        let id = db.faces().next().expect("a face").id;
        let mut system = FontSystem::new_with_locale_and_db("ja".to_string(), db);
        let first = system.get_font(id).expect("loads");
        let second = system.get_font(id).expect("loads");
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(first.data().as_ptr(), (*second.shared()).as_ref().as_ptr());
        std::fs::remove_file(&path).unwrap();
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
                if let Some(image) = fonts.glyph_image(crate::Glyph::new(g), 1.0).ok().flatten() {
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
            fonts.glyph_image(crate::Glyph::new(&g), 1.0).ok().flatten()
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
        assert_eq!(outline_pixels([Command::Close; 0]), None);
        assert_eq!(outline_pixels([Command::Close]), None);
    }

    fn key(glyph_id: u16) -> GlyphKey {
        GlyphKey {
            font_id: fontdb::ID::dummy(),
            glyph_id,
            size_bits: 20.0f32.to_bits(),
            stroke: 0,
            weight: 400,
            flags: GlyphFlags::empty(),
            foreground: None,
        }
    }

    fn image(bytes: usize) -> Drawing {
        Ok(Some(GlyphImage {
            kind: GlyphImageKind::Mask,
            left: 0,
            top: 0,
            width: bytes as u32,
            height: 1,
            data: vec![1; bytes].into(),
            scale_bits: 1.0f32.to_bits(),
        }))
    }

    fn line_work(path: &[Command], width: f32) -> u64 {
        let line = stroked(path, width).unwrap();
        path_work(&mut RowWork::default(), line.iter())
    }

    #[test]
    fn a_line_over_a_limit_is_refused_and_counted_and_the_fill_is_drawn() {
        use crate::display::DisplayItem;
        use crate::{Book, Engine, LayoutSettings};
        const STROKE: &[u8] = include_bytes!("../tests/fonts/HayateTestStroke.ttf");
        let mut engine = Engine::builder().system_fonts(false).build();
        let family = engine
            .load_user_font_bytes(STROKE)
            .unwrap()
            .families
            .remove(0);
        let settings = LayoutSettings {
            font_family: family,
            font_size: 2048.0,
            page_width: 4096.0,
            page_height: 4096.0,
            ..LayoutSettings::default()
        };
        // 制御点が遠くへ置かれて線の画像が画素の上限を超える字と、線の手間が上限を超える字。
        for (ch, width) in [('\u{25CB}', 40), ('\u{2605}', 512)] {
            let html = format!("<p style=\"-webkit-text-stroke:{width}px red\">{ch}</p>");
            let pages = engine
                .session(Book::from_html(&html, "t").unwrap())
                .unwrap()
                .layout(&settings)
                .unwrap()
                .pages;
            let glyph = pages
                .iter()
                .flat_map(|page| page.items.iter())
                .find_map(|item| match item {
                    DisplayItem::Glyph(g) => Some(g.clone()),
                    _ => None,
                })
                .expect("the glyph");
            let before = engine.stats().refused_glyphs;
            assert_eq!(
                engine
                    .fonts()
                    .glyph_stroke_image(crate::Glyph::new(&glyph), 1.0),
                Err(GlyphError::TooLarge),
                "{ch}"
            );
            assert_eq!(engine.stats().refused_glyphs, before + 1, "{ch}");
            assert!(
                matches!(
                    engine.fonts().glyph_image(crate::Glyph::new(&glyph), 1.0),
                    Ok(Some(_))
                ),
                "{ch}"
            );
        }
    }

    /// 字体の素性は、足した字体か本の字体かで分けて返し、本の字体は字体が名乗る家族名を返す。
    /// 外した字体も、その字体で組んだページがある間は返る。
    #[test]
    fn a_face_tells_its_family_and_where_it_comes_from() {
        use crate::{Book, BookBuilder, Engine, LayoutSettings};
        const ADDED: &[u8] = include_bytes!("../tests/fonts/HayateTestVariable.ttf");
        let mut engine = Engine::builder().system_fonts(false).build();
        let family = engine
            .load_user_font_bytes(ADDED)
            .unwrap()
            .families
            .remove(0);
        let mut settings = LayoutSettings::default();
        settings.font_family.clone_from(&family);
        let first_face = |pages: &[crate::Page]| {
            pages[0]
                .items()
                .find_map(|item| match item {
                    crate::Item::Glyphs(run) => Some(run.font()),
                    _ => None,
                })
                .expect("a glyph")
        };
        let pages = engine
            .session(Book::from_html("<p>A</p>", "t").unwrap())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let user = first_face(&pages);
        let info = engine.fonts().face_info(user).expect("loaded");
        assert_eq!(info.family(), family);
        assert_eq!(info.source(), FaceSource::User);
        assert!(!info.is_italic());
        engine.remove_user_font(&family);
        assert_eq!(engine.fonts().face_info(user), Some(info.clone()));

        let style = "<html><head><style>@font-face { font-family: Emb; src: url(../fonts/a.ttf) } \
            p { font-family: Emb }</style></head><body><p>A</p></body></html>";
        let book = BookBuilder::new()
            .font("fonts/a.ttf", ADDED.to_vec())
            .chapter_html("text/c.xhtml", style)
            .build()
            .unwrap();
        let pages = engine
            .session(book)
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let embedded = first_face(&pages);
        let of_book = engine
            .fonts()
            .face_info(embedded)
            .expect("held by the page");
        assert_eq!(of_book.family(), family);
        assert_eq!(of_book.source(), FaceSource::Book);
        drop(pages);
        assert_eq!(engine.fonts().face_info(embedded), None);
    }

    /// 線にしたあと、塗る前にも印を確かめる。入口の確かめを通った後に立った印と同じ。
    #[test]
    fn a_cancelled_line_is_not_painted() {
        use crate::display::DisplayItem;
        use crate::{Book, CancelToken, Engine, LayoutSettings};
        const STROKE: &[u8] = include_bytes!("../tests/fonts/HayateTestStroke.ttf");
        let mut engine = Engine::builder().system_fonts(false).build();
        let family = engine
            .load_user_font_bytes(STROKE)
            .unwrap()
            .families
            .remove(0);
        let settings = LayoutSettings {
            font_family: family,
            ..LayoutSettings::default()
        };
        let html = "<p style=\"-webkit-text-stroke:2px red\">\u{25CB}</p>";
        let pages = engine
            .session(Book::from_html(html, "t").unwrap())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let glyph = pages
            .iter()
            .flat_map(|page| page.items.iter())
            .find_map(|item| match item {
                DisplayItem::Glyph(g) => Some(g.clone()),
                _ => None,
            })
            .expect("the glyph");
        let token = CancelToken::new();
        token.cancel();
        assert_eq!(
            engine.fonts().stroke_image(&glyph, 1.0, Some(&token)),
            Err(GlyphError::Cancelled)
        );
        // 取り消した結果は覚えない。
        assert!(matches!(
            engine
                .fonts()
                .glyph_stroke_image(crate::Glyph::new(&glyph), 1.0),
            Ok(Some(_))
        ));
    }

    /// 線にした道の手順は、上限まで受け取って、超えた分を捨てる。
    #[test]
    fn the_commands_of_a_line_are_not_kept_past_the_limit() {
        use swash::zeno::PathBuilder as _;
        let mut capped = Capped::default();
        for _ in 0..MAX_LINE_COMMANDS {
            capped.line_to((0.0, 0.0));
        }
        assert!(!capped.over);
        capped.line_to((0.0, 0.0));
        assert!(capped.over);
        assert_eq!(capped.commands.len(), MAX_LINE_COMMANDS);
    }

    #[test]
    fn a_path_that_crosses_itself_many_times_is_not_stroked() {
        let point = |x: f32, y: f32| swash::zeno::Point::new(x, y);
        let zigzag = |count: usize, em: f32| {
            let mut path = vec![Command::MoveTo(point(0.0, 0.0))];
            for i in 1..count {
                let y = if i % 2 == 1 { em } else { 0.0 };
                path.push(Command::LineTo(point(i as f32 * em / count as f32, y)));
            }
            path.push(Command::Close);
            path
        };
        assert!(line_work(&zigzag(1024, 256.0), 16.0) > MAX_ROW_WORK);
        // 本文と見出しの大きさの、手順の多い字は通る。
        assert!(line_work(&zigzag(400, 16.0), 2.0) < MAX_ROW_WORK);
        assert!(line_work(&zigzag(60, 200.0), 20.0) < MAX_ROW_WORK);
    }

    #[test]
    fn a_path_with_many_edges_across_the_same_rows_is_over_the_limit() {
        let point = |x: f32, y: f32| swash::zeno::Point::new(x, y);
        // 幅と高さが `em` の箱を、縦の辺 `count` 本で往復する。
        let columns = |count: usize, em: f32| {
            let mut path = vec![Command::MoveTo(point(0.0, 0.0))];
            for i in 1..count {
                let y = if i % 2 == 1 { em } else { 0.0 };
                path.push(Command::LineTo(point(i as f32 * em / count as f32, y)));
            }
            path.push(Command::Close);
            path
        };
        assert!(path_work(&mut RowWork::default(), &columns(400, 4000.0)) > MAX_ROW_WORK);
        assert!(path_work(&mut RowWork::default(), &columns(60, 4000.0)) < MAX_ROW_WORK);
        // 手順が多くても、行ごとに重ならなければ通る。
        let steps: Vec<Command> = (0..10_000)
            .map(|i| {
                let at = point((i % 2) as f32 * 40.0, i as f32 * 0.4);
                if i == 0 {
                    Command::MoveTo(at)
                } else {
                    Command::LineTo(at)
                }
            })
            .collect();
        assert!(path_work(&mut RowWork::default(), &steps) < MAX_ROW_WORK);
        let broken = [
            Command::MoveTo(point(0.0, 0.0)),
            Command::LineTo(point(f32::INFINITY, 1.0)),
        ];
        assert_eq!(path_work(&mut RowWork::default(), &broken), u64::MAX);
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
        cache.insert(key(0), Ok(None));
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

    /// [`Fonts::font_bounds`] の元になる `head` の箱は、リポジトリの字体では実際に全部の字形を
    /// 囲んでいる。可変の字体と色の字体は箱を答えない。
    #[test]
    fn the_stated_box_holds_every_glyph_of_the_test_fonts() {
        use skrifa::instance::{LocationRef, Size};
        use skrifa::outline::{DrawSettings, OutlinePen};
        use skrifa::MetadataProvider as _;

        /// The points of each contour.
        #[derive(Default)]
        struct Points(Vec<Vec<(f32, f32)>>);
        impl Points {
            fn add(&mut self, points: &[(f32, f32)]) {
                if let Some(contour) = self.0.last_mut() {
                    contour.extend_from_slice(points);
                }
            }
        }
        impl OutlinePen for Points {
            fn move_to(&mut self, x: f32, y: f32) {
                self.0.push(vec![(x, y)]);
            }
            fn line_to(&mut self, x: f32, y: f32) {
                self.add(&[(x, y)]);
            }
            fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
                self.add(&[(cx, cy), (x, y)]);
            }
            fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
                self.add(&[(a, b), (c, d), (x, y)]);
            }
            fn close(&mut self) {}
        }

        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fonts");
        let (mut stated, mut silent) = (0, Vec::new());
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if !["ttf", "otf", "ttc"]
                .iter()
                .any(|kind| name.ends_with(&format!(".{kind}")))
            {
                continue;
            }
            let data = std::fs::read(&path).unwrap();
            for index in 0.. {
                let Ok(face) = skrifa::FontRef::from_index(&data, index) else {
                    break;
                };
                let Some(bounds) = stated_bounds(&face) else {
                    silent.push(name.clone());
                    continue;
                };
                stated += 1;
                let em = f32::from(
                    skrifa::raw::TableProvider::head(&face)
                        .unwrap()
                        .units_per_em(),
                );
                // In font units, y up. A left side bearing that disagrees with
                // the glyph moves the outline by the difference: a few units in
                // one of the test fonts, well inside what a renderer adds.
                let slack = em / 64.0;
                let (left, right) = (
                    bounds.x * em - slack,
                    (bounds.x + bounds.width) * em + slack,
                );
                let (low, high) = (
                    -(bounds.y + bounds.height) * em - slack,
                    -bounds.y * em + slack,
                );
                for (id, glyph) in face.outline_glyphs().iter() {
                    let mut points = Points::default();
                    let settings = DrawSettings::unhinted(Size::unscaled(), LocationRef::default());
                    if glyph.draw(settings, &mut points).is_err() {
                        continue;
                    }
                    // A contour of one place holds no ink (some fonts keep
                    // such points to line parts up).
                    let inked = points
                        .0
                        .iter()
                        .filter(|contour| contour.iter().any(|point| *point != contour[0]))
                        .flatten();
                    for &(x, y) in inked {
                        assert!(
                            (left..=right).contains(&x) && (low..=high).contains(&y),
                            "{name} glyph {id:?}: {x},{y} outside {bounds:?}"
                        );
                    }
                }
            }
        }
        assert!(stated > 10, "{stated}");
        for name in [
            "HayateTestVariable.ttf",
            "HayateTestColorLayers.ttf",
            "HayateTestCbdt.ttf",
        ] {
            assert!(silent.iter().any(|silent| silent == name), "{name}");
        }
    }

    /// 単色の字形は `Render` を通さずに塗るので、`Render` が描く画素と同じことを確かめる。
    #[test]
    fn an_outline_is_filled_as_swash_renders_it() {
        use crate::display::DisplayItem;
        use crate::{Book, Engine, LayoutSettings};
        use swash::scale::Render;
        use swash::zeno::Vector;
        let cases: [(&str, &[u8]); 4] = [
            (
                "HayateTestSerif",
                include_bytes!("../tests/fonts/HayateTestSerif.ttf"),
            ),
            (
                "HayateTestHinted",
                include_bytes!("../tests/fonts/HayateTestHinted.ttf"),
            ),
            (
                "HayateTestCff",
                include_bytes!("../tests/fonts/HayateTestCff.otf"),
            ),
            (
                "HayateTestVariable",
                include_bytes!("../tests/fonts/HayateTestVariable.ttf"),
            ),
        ];
        for (family, bytes) in cases {
            let mut engine = Engine::builder().system_fonts(false).build();
            engine.load_user_font_bytes(bytes).unwrap();
            let book = Book::from_html("<p>abgあ永、。</p>", "t").unwrap();
            let settings = LayoutSettings {
                font_family: family.to_string(),
                ..Default::default()
            };
            let pages = engine
                .session(book)
                .unwrap()
                .layout(&settings)
                .unwrap()
                .pages;
            let mut context = ScaleContext::new();
            let mut drawn = 0;
            for item in &pages[0].items {
                let DisplayItem::Glyph(g) = item else {
                    continue;
                };
                for (size, flags) in [
                    (13.0, GlyphFlags::empty()),
                    (21.0, GlyphFlags::FAKE_ITALIC),
                    (21.0, GlyphFlags::DISABLE_HINTING),
                    (400.0, GlyphFlags::empty()),
                ] {
                    let mut g = g.clone();
                    g.font_size = size;
                    g.draw = GlyphPlacement::draw_bits(flags, false);
                    let key = GlyphKey {
                        font_id: g.font_id.0,
                        glyph_id: g.glyph_id,
                        size_bits: size.to_bits(),
                        weight: g.weight.0,
                        flags,
                        foreground: None,
                        stroke: 0,
                    };
                    // その字を実際に持つ面から描く。
                    let data = engine.fonts().font_data(g.font_id).expect("a face");
                    let font = swash::FontRef::from_index(data.bytes(), data.face_index() as usize)
                        .unwrap();
                    let mut scaler = scaler(&mut context, font, &key);
                    let expected = Render::new(&[Source::Outline])
                        .format(Format::Alpha)
                        .offset(Vector::new(0.0, 0.0))
                        .transform(flags.contains(GlyphFlags::FAKE_ITALIC).then(fake_italic))
                        .render(&mut scaler, key.glyph_id);
                    let actual = engine
                        .fonts()
                        .glyph_image(crate::Glyph::new(&g), 1.0)
                        .expect("drawn");
                    let expected =
                        expected.filter(|image| image.placement.width * image.placement.height > 0);
                    assert_eq!(
                        actual.as_ref().map(|i| (i.left, i.top, i.width, i.height)),
                        expected.as_ref().map(|i| {
                            let p = i.placement;
                            (p.left, p.top, p.width, p.height)
                        }),
                        "{family} {} {size} {flags:?}",
                        g.ch
                    );
                    if let (Some(actual), Some(expected)) = (actual, expected) {
                        assert!(
                            *actual.data == expected.data[..],
                            "{family} {} {size} {flags:?}",
                            g.ch
                        );
                        drawn += 1;
                    }
                }
            }
            assert!(drawn >= 8, "{family} {drawn}");
        }
    }

    #[test]
    fn a_glyph_that_cannot_be_drawn_says_why() {
        use crate::display::DisplayItem;
        use crate::{Book, Engine, LayoutSettings};
        // A family that no other test face has, so that the text is drawn with it.
        const HINTED: &[u8] = include_bytes!("../tests/fonts/HayateTestHinted.ttf");
        let first_glyph = |font: &[u8]| {
            let mut engine = Engine::builder().system_fonts(false).build();
            engine.load_user_font_bytes(font).unwrap();
            let book = Book::from_html("<p>a b</p>", "t").unwrap();
            let settings = LayoutSettings {
                font_family: "HayateTestHinted".to_string(),
                ..Default::default()
            };
            let pages = engine
                .session(book)
                .unwrap()
                .layout(&settings)
                .unwrap()
                .pages;
            let glyphs: Vec<_> = pages[0]
                .items
                .iter()
                .filter_map(|item| match item {
                    DisplayItem::Glyph(g) => Some(g.clone()),
                    _ => None,
                })
                .collect();
            (engine, glyphs)
        };
        let (engine, glyphs) = first_glyph(HINTED);
        let fonts = engine.fonts();
        let a = glyphs.iter().find(|g| g.ch == 'a').expect("the letter");
        assert!(fonts
            .glyph_image(crate::Glyph::new(a), 1.0)
            .expect("drawn")
            .is_some());
        for space in glyphs.iter().filter(|g| g.ch == ' ') {
            assert_eq!(fonts.glyph_image(crate::Glyph::new(space), 1.0), Ok(None));
        }
        for scale in [f32::NAN, 0.0, 65.0] {
            assert_eq!(
                fonts.glyph_image(crate::Glyph::new(a), scale),
                Err(GlyphError::InvalidScale),
                "{scale}"
            );
        }
        let mut huge = a.clone();
        huge.font_size = 1.0e6;
        assert_eq!(
            fonts.glyph_image(crate::Glyph::new(&huge), 1.0),
            Err(GlyphError::TooLarge)
        );
        let mut unknown = a.clone();
        unknown.font_id = FontId(fontdb::ID::dummy());
        assert_eq!(
            fonts.glyph_image(crate::Glyph::new(&unknown), 1.0),
            Err(GlyphError::UnknownFont)
        );
        let mut past = a.clone();
        past.glyph_id = u16::MAX;
        assert_eq!(
            fonts.glyph_image(crate::Glyph::new(&past), 1.0),
            Err(GlyphError::Failed)
        );

        // A font whose outlines cannot be read: the letters are there, and
        // their data is not.
        let (broken, glyphs) = first_glyph(&with_broken_outlines(HINTED));
        let a = glyphs.iter().find(|g| g.ch == 'a').expect("the letter");
        assert_eq!(
            broken.fonts().glyph_image(crate::Glyph::new(a), 1.0),
            Err(GlyphError::Failed)
        );
    }

    #[test]
    fn a_colour_glyph_whose_layers_draw_nothing_is_not_blank() {
        use crate::display::DisplayItem;
        use crate::{Book, Engine, LayoutSettings};
        const COLOR: &[u8] = include_bytes!("../tests/fonts/HayateTestColor.ttf");
        // Every outline is empty, the layers of the colour glyph among them.
        let mut engine = Engine::builder().system_fonts(false).build();
        engine
            .load_user_font_bytes(&with_table_filled(COLOR, b"loca", 0))
            .unwrap();
        let book = Book::from_html("<p>a\u{1F600}</p>", "t").unwrap();
        let settings = LayoutSettings {
            font_family: "HayateTestColor".to_string(),
            ..Default::default()
        };
        let pages = engine
            .session(book)
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let image = |ch: char| {
            let glyph = pages[0]
                .items
                .iter()
                .find_map(|item| match item {
                    DisplayItem::Glyph(g) if g.ch == ch => Some(g),
                    _ => None,
                })
                .expect("the glyph");
            engine.fonts().glyph_image(crate::Glyph::new(glyph), 1.0)
        };
        assert_eq!(image('a'), Ok(None));
        assert_eq!(image('\u{1F600}'), Err(GlyphError::Failed));
    }

    /// The font with every byte of its `glyf` table set to 0xff.
    fn with_broken_outlines(font: &[u8]) -> Vec<u8> {
        with_table_filled(font, b"glyf", 0xff)
    }

    /// The font with every byte of one of its tables set to `byte`.
    fn with_table_filled(font: &[u8], tag: &[u8; 4], byte: u8) -> Vec<u8> {
        let mut font = font.to_vec();
        let be32 = |b: &[u8]| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize;
        let tables = usize::from(u16::from_be_bytes([font[4], font[5]]));
        for i in 0..tables {
            let record = 12 + i * 16;
            if &font[record..record + 4] == tag {
                let (offset, length) = (be32(&font[record + 8..]), be32(&font[record + 12..]));
                font[offset..offset + length].fill(byte);
            }
        }
        font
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
                let _ = fonts.glyph_image(crate::Glyph::new(g), 1.0);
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
            Fonts::MAX_GLYPH_SCALE * 1.01,
            Fonts::MIN_GLYPH_SCALE * 0.99,
        ] {
            assert!(
                fonts
                    .glyph_image(crate::Glyph::new(&glyph), scale)
                    .ok()
                    .flatten()
                    .is_none(),
                "{scale}"
            );
        }
        // Nothing was remembered for them.
        assert_eq!(engine.stats().glyph_cache_images, 0);
        for scale in [
            Fonts::MIN_GLYPH_SCALE,
            0.5,
            1.0,
            1.25,
            1.5,
            2.0,
            3.0,
            Fonts::MAX_GLYPH_SCALE,
        ] {
            if let Some(image) = fonts
                .glyph_image(crate::Glyph::new(&glyph), scale)
                .ok()
                .flatten()
            {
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
        let twice = fonts
            .glyph_image(crate::Glyph::new(&small), 2.0)
            .ok()
            .flatten()
            .expect("an image");
        let after_one = engine.stats().glyph_cache_images;
        let once = fonts
            .glyph_image(crate::Glyph::new(&glyph), 1.0)
            .ok()
            .flatten()
            .expect("an image");
        assert_eq!(engine.stats().glyph_cache_images, after_one, "one entry");
        assert_eq!((twice.scale(), once.scale()), (2.0, 1.0));
        assert_eq!(twice.data(), once.data());
        // and again, from the cache, the scale is the one asked for
        assert_eq!(
            fonts
                .glyph_image(crate::Glyph::new(&small), 2.0)
                .ok()
                .flatten()
                .unwrap()
                .scale(),
            2.0
        );
        assert_eq!(
            fonts
                .glyph_image(crate::Glyph::new(&glyph), 1.0)
                .ok()
                .flatten()
                .unwrap()
                .scale(),
            1.0
        );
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
                    let _ = fonts.glyph_image(crate::Glyph::new(g), scale);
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
        let failed = fonts
            .glyph_image(crate::Glyph::new(&glyph), 1.0)
            .ok()
            .flatten();
        book::fault::disarm();
        assert!(failed.is_none());
        // the failure was not remembered, and the lock still works
        assert_eq!(engine.stats().glyph_cache_images, 0);
        assert!(fonts
            .glyph_image(crate::Glyph::new(&glyph), 1.0)
            .ok()
            .flatten()
            .is_some());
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
                DisplayItem::Glyph(g) => engine
                    .fonts()
                    .glyph_image(crate::Glyph::new(g), 1.0)
                    .ok()
                    .flatten(),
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
                .filter(|g| {
                    early
                        .glyph_image(crate::Glyph::new(g), 1.0)
                        .ok()
                        .flatten()
                        .is_some()
                })
                .count()
        })
        .join()
        .unwrap();
        assert!(drawn > 0);
    }

    const BITMAP_FONT: &[u8] = include_bytes!("../tests/fonts/HayateTestBitmap.ttf");
    const CBDT_FONT: &[u8] = include_bytes!("../tests/fonts/HayateTestCbdt.ttf");
    const BITMAP_DUPE_FONT: &[u8] = include_bytes!("../tests/fonts/HayateTestBitmapDupe.ttf");
    const CBDT_IHDR_FONT: &[u8] = include_bytes!("../tests/fonts/HayateTestCbdtIhdr.ttf");
    const CBDT_DEPTH8_FONT: &[u8] = include_bytes!("../tests/fonts/HayateTestCbdtDepth8.ttf");
    const CFF_FONT: &[u8] = include_bytes!("../tests/fonts/HayateTestCff.otf");
    const COLLECTION_FONT: &[u8] = include_bytes!("../tests/fonts/HayateTestCollection.ttc");
    const HINTED_FONT: &[u8] = include_bytes!("../tests/fonts/HayateTestHinted.ttf");
    const SERIF_FONT: &[u8] = include_bytes!("../tests/fonts/HayateTestSerif.ttf");

    /// The glyph of `ch` as laid out in `family` (a test font only; no system font is loaded).
    fn test_font_glyph(font: &[u8], family: &str, ch: char) -> (crate::Engine, GlyphPlacement) {
        use crate::display::DisplayItem;
        use crate::{Book, Engine, LayoutSettings};
        let mut engine = Engine::builder().system_fonts(false).build();
        engine
            .load_user_font_bytes(font)
            .expect("the test font loads");
        let html = format!("<p style=\"font-family:{family}\">{ch}</p>");
        let book = Book::from_html(&html, "t").unwrap();
        let pages = engine
            .session(book)
            .unwrap()
            .layout(&LayoutSettings {
                font_family: family.to_string(),
                ..LayoutSettings::default()
            })
            .unwrap()
            .pages;
        let glyph = pages
            .iter()
            .flat_map(|page| &page.items)
            .find_map(|item| match item {
                DisplayItem::Glyph(g) if g.ch == ch => Some(g.clone()),
                _ => None,
            })
            .expect("a glyph");
        (engine, glyph)
    }

    /// A glyph image is remembered by the weight the face really uses: a face without a weight axis
    /// draws the same image at any weight (one entry), a face with an axis draws one image for each
    /// weight inside the axis range (a weight past the range is the end of the range).
    #[test]
    fn a_glyph_image_is_remembered_by_the_weight_the_face_uses() {
        const VARIABLE_FONT: &[u8] = include_bytes!("../tests/fonts/HayateTestVariable.ttf");
        let weights = |font: &[u8], family: &str, tried: &[u16]| {
            let (engine, glyph) = test_font_glyph(font, family, 'A');
            let fonts = engine.fonts();
            let before = engine.stats().glyph_cache_images;
            for &weight in tried {
                let mut g = glyph.clone();
                g.weight = FontWeight(weight);
                fonts
                    .glyph_image(crate::Glyph::new(&g), 1.0)
                    .ok()
                    .flatten()
                    .expect("an image");
            }
            engine.stats().glyph_cache_images - before
        };
        let tried = [600, 700, 800, 900, 900, 1000, 2000];
        // 軸の無い面: 求めた太さによらず 1 つ。
        assert_eq!(weights(SERIF_FONT, "HayateTestSerif", &tried), 1);
        // 100〜900 の軸のある面: 600・700・800・900 の 4 つ（900 を超える太さは 900）。
        assert_eq!(weights(VARIABLE_FONT, "HayateTestVariable", &tried), 4);
        // 軸の範囲の内では、太さごとに違う絵になる。
        let (engine, glyph) = test_font_glyph(VARIABLE_FONT, "HayateTestVariable", 'A');
        let draw = |weight: u16| {
            let mut g = glyph.clone();
            g.weight = FontWeight(weight);
            engine
                .fonts()
                .glyph_image(crate::Glyph::new(&g), 1.0)
                .ok()
                .flatten()
                .expect("an image")
        };
        assert_ne!(draw(100).data, draw(900).data);
        assert_eq!(draw(900).data, draw(2000).data);
    }

    /// The two kinds of colour bitmap font: `sbix` and CBLC/CBDT.
    const BITMAP_FONTS: [(&[u8], &str); 2] = [
        (BITMAP_FONT, "HayateTestBitmap"),
        (CBDT_FONT, "HayateTestCbdt"),
    ];

    #[test]
    fn a_colour_bitmap_that_is_large_once_scaled_is_refused_before_it_is_drawn() {
        // The glyph stores 255 x 255 pixels at 1 ppem. At 18 px it would be 4,590 x 4,590
        // (21 Mpx), so it is refused: the size is asked before swash allocates the bitmap.
        for (font, family) in BITMAP_FONTS {
            let (engine, big) = test_font_glyph(font, family, '\u{1F600}');
            let fonts = engine.fonts();
            let at = |size: f32, scale: f32| {
                let mut g = big.clone();
                g.font_size = size;
                fonts
                    .glyph_image(crate::Glyph::new(&g), scale)
                    .ok()
                    .flatten()
            };
            assert!(at(18.0, 1.0).is_none(), "{family}");
            assert!(at(18.0, 2.0).is_none(), "{family}");
            assert!(at(72.0, 2.0).is_none(), "{family}");
            // A size at which the scaled bitmap is within the cap is drawn: 255 px at 1 ppem.
            let image = at(1.0, 1.0).expect("a bitmap at its own size is drawn");
            assert_eq!((image.width, image.height), (255, 255), "{family}");
            assert_eq!(image.kind, GlyphImageKind::Color);
            // The size is asked, not drawn: the refused glyphs keep no pixels, only the one that
            // was drawn (255 x 255 x 4 bytes) is kept.
            assert!(
                engine.stats().glyph_cache_bytes < 255 * 255 * 4 + 64 * 1024,
                "{family}"
            );
        }
    }

    #[test]
    fn the_size_of_a_colour_bitmap_is_asked_before_it_is_decoded() {
        use super::color_bitmap::{drawn_size, has_bitmap, Skip};
        for (data, family) in BITMAP_FONTS {
            let (_engine, big) = test_font_glyph(data, family, '\u{1F600}');
            let id = big.glyph_id;
            // 255 x 255 as stored at 1 ppem; the same bitmap at 36 px is 9,180 x 9,180.
            assert_eq!(
                drawn_size(data, 0, id, 1.0),
                Some(Ok((255, 255))),
                "{family}"
            );
            assert_eq!(
                drawn_size(data, 0, id, 36.0),
                Some(Err(Skip::Refused)),
                "{family}"
            );
            assert!(has_bitmap(data, 0, id), "{family}");
        }
        // A glyph that has no bitmap has none.
        let (_engine, plain) = test_font_glyph(SERIF_FONT, "HayateTestSerif", 'A');
        assert_eq!(drawn_size(SERIF_FONT, 0, plain.glyph_id, 18.0), None);
        assert!(!has_bitmap(SERIF_FONT, 0, plain.glyph_id));
    }

    /// How many PNGs were decoded on this thread so far.
    fn decoded() -> u32 {
        color_bitmap::tests::DECODED.with(std::cell::Cell::get)
    }

    #[test]
    fn a_dupe_of_a_large_bitmap_is_refused_before_it_is_decoded() {
        // U+1F601 is a `dupe` of the glyph of 255 x 255 pixels at 1 ppem: the glyph it points
        // to is the one that is sized (a reader that does not follow a `dupe` sees no bitmap
        // and draws nothing, and the glyph is still allocated by one that does).
        use super::color_bitmap::{drawn_size, Skip};
        let (engine, glyph) =
            test_font_glyph(BITMAP_DUPE_FONT, "HayateTestBitmapDupe", '\u{1F601}');
        let id = glyph.glyph_id;
        assert_eq!(
            drawn_size(BITMAP_DUPE_FONT, 0, id, 1.0),
            Some(Ok((255, 255)))
        );
        assert_eq!(
            drawn_size(BITMAP_DUPE_FONT, 0, id, 72.0),
            Some(Err(Skip::Refused))
        );
        let before = decoded();
        for (size, scale) in [(18.0, 2.0), (72.0, 2.0)] {
            let mut g = glyph.clone();
            g.font_size = size;
            assert!(engine
                .fonts()
                .glyph_image(crate::Glyph::new(&g), scale)
                .ok()
                .flatten()
                .is_none());
        }
        assert_eq!(decoded(), before, "nothing was decoded");
        let mut g = glyph.clone();
        g.font_size = 1.0;
        let image = engine
            .fonts()
            .glyph_image(crate::Glyph::new(&g), 1.0)
            .ok()
            .flatten()
            .expect("at its own size");
        assert_eq!((image.width, image.height), (255, 255));
        assert_eq!(decoded(), before + 1);
    }

    #[test]
    fn a_png_that_claims_more_than_it_holds_is_refused_before_it_is_decoded() {
        // The metrics of U+1F601 say 2 x 2 pixels; the header of its PNG says 4000 x 4000, and
        // the PNG holds the pixels of 2 x 2.
        use super::color_bitmap::{drawn_size, Skip};
        let (engine, glyph) = test_font_glyph(CBDT_IHDR_FONT, "HayateTestCbdtIhdr", '\u{1F601}');
        let id = glyph.glyph_id;
        // Scaled up it is 8,000 x 8,000; at its own size, 4,000 x 4,000 pixels from a PNG of
        // a hundred bytes (a deflate stream does not pack that much into so little).
        for size in [1.0, 2.0, 18.0] {
            assert_eq!(
                drawn_size(CBDT_IHDR_FONT, 0, id, size),
                Some(Err(Skip::Refused)),
                "{size}"
            );
        }
        let before = decoded();
        for (size, scale) in [(1.0, 1.0), (1.0, 2.0), (18.0, 2.0)] {
            let mut g = glyph.clone();
            g.font_size = size;
            assert!(engine
                .fonts()
                .glyph_image(crate::Glyph::new(&g), scale)
                .ok()
                .flatten()
                .is_none());
        }
        assert_eq!(decoded(), before, "nothing was decoded");
        // The other glyph of the font is an honest one.
        let (_engine, honest) = test_font_glyph(CBDT_IHDR_FONT, "HayateTestCbdtIhdr", '\u{1F600}');
        assert_eq!(
            drawn_size(CBDT_IHDR_FONT, 0, honest.glyph_id, 1.0),
            Some(Ok((255, 255)))
        );
    }

    #[test]
    fn a_strike_that_says_its_bit_depth_is_8_has_no_colour_bitmap() {
        // The PNGs are in colour and the strike says 8 bits: such a strike is not read as a
        // colour bitmap, and the glyph (which has no outline) is not drawn.
        use super::color_bitmap::has_bitmap;
        let before = decoded();
        for ch in ['\u{1F600}', '\u{1F601}'] {
            let (engine, glyph) = test_font_glyph(CBDT_DEPTH8_FONT, "HayateTestCbdtDepth8", ch);
            assert!(!has_bitmap(CBDT_DEPTH8_FONT, 0, glyph.glyph_id));
            for (size, scale) in [(1.0, 1.0), (18.0, 2.0), (72.0, 2.0)] {
                let mut g = glyph.clone();
                g.font_size = size;
                assert!(engine
                    .fonts()
                    .glyph_image(crate::Glyph::new(&g), scale)
                    .ok()
                    .flatten()
                    .is_none());
            }
        }
        assert_eq!(decoded(), before, "nothing was decoded");
    }

    /// Draws every glyph of the first page of `text` set in the font of a fuzz seed (4 bytes,
    /// the font, the text), the way the fuzz target `shape_text` does.
    fn draw_fuzz_input(input: &[u8], scale: f32) {
        use crate::display::DisplayItem;
        use crate::{Book, Engine, LayoutSettings};
        let len = usize::from(input[1]) << 16 | usize::from(input[2]) << 8 | usize::from(input[3]);
        let (font, text) = input[4..].split_at(len);
        let mut engine = Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        let test = engine.load_user_font_bytes(SERIF_FONT).expect("loads");
        let family = match engine.load_user_font_bytes(font) {
            Ok(loaded) if !loaded.families.is_empty() => loaded.families[0].clone(),
            _ => test.families[0].clone(),
        };
        let body = String::from_utf8_lossy(text);
        let html =
            format!("<p>{body}</p><p style=\"font-weight:700;font-style:italic\">{body}</p>");
        let book = Book::from_html(&html, "t").expect("a book");
        let mut session = engine.session(book).expect("a session");
        let settings = LayoutSettings {
            font_family: family,
            page_width: 300.0,
            page_height: 400.0,
            ..LayoutSettings::default()
        };
        let laid = session.layout(&settings).expect("laid out");
        let fonts = session.fonts();
        for item in &laid.pages[0].items {
            if let DisplayItem::Glyph(glyph) = item {
                let _ = fonts.glyph_image(crate::Glyph::new(glyph), scale);
            }
        }
    }

    #[test]
    fn a_font_whose_tables_are_shifted_is_drawn_in_no_time() {
        // Two inputs that the fuzz target found: a byte was inserted in the `name` table of a
        // font with an `sbix` table, so the tables after it were out of place. They took four
        // minutes and 570 MB each when the bitmaps were drawn by swash, which read the shifted
        // table as it could and allocated what it found there.
        let seeds: [&[u8]; 2] = [
            include_bytes!("../fuzz/seeds/shape_text/sbix-shifted-1"),
            include_bytes!("../fuzz/seeds/shape_text/sbix-shifted-2"),
        ];
        let start = std::time::Instant::now();
        for seed in seeds {
            for scale in [1.0, 2.0] {
                draw_fuzz_input(seed, scale);
            }
        }
        assert!(
            start.elapsed() < std::time::Duration::from_secs(60),
            "{:?}",
            start.elapsed()
        );
    }

    #[test]
    fn a_colour_bitmap_is_drawn_from_the_nearest_strike() {
        // The small bitmap (2 x 2 at 1 ppem) is drawn scaled up; the exact one (8 x 8 at 8 ppem)
        // is drawn from its own strike.
        for (font, family) in BITMAP_FONTS {
            let (engine, small) = test_font_glyph(font, family, '\u{1F601}');
            let mut g = small.clone();
            g.font_size = 18.0;
            let image = engine
                .fonts()
                .glyph_image(crate::Glyph::new(&g), 1.0)
                .ok()
                .flatten()
                .expect("drawn");
            assert_eq!(image.kind, GlyphImageKind::Color, "{family}");
            assert_eq!((image.width, image.height), (36, 36), "{family}");
            assert_eq!(image.data().len(), 36 * 36 * 4, "{family}");
        }
        let (engine, exact) = test_font_glyph(BITMAP_FONT, "HayateTestBitmap", '\u{1F602}');
        let mut g = exact.clone();
        g.font_size = 8.0;
        let image = engine
            .fonts()
            .glyph_image(crate::Glyph::new(&g), 1.0)
            .ok()
            .flatten()
            .expect("drawn");
        assert_eq!((image.width, image.height), (8, 8));
    }

    #[test]
    fn instructions_of_a_glyph_change_the_pixels_unless_hinting_is_disabled() {
        // `A` of the hinted font has instructions that round every point to the grid (along y:
        // the smooth hinting mode ignores moves along x). With hinting the outline differs from
        // the one drawn with `DISABLE_HINTING`.
        let drawn = |font: &[u8], family: &str, flags: GlyphFlags, size: f32| {
            let (engine, glyph) = test_font_glyph(font, family, 'A');
            let mut g = glyph.clone();
            g.font_size = size;
            g.draw = crate::GlyphPlacement::draw_bits(flags, g.rotate_cw());
            let image = engine
                .fonts()
                .glyph_image(crate::Glyph::new(&g), 1.0)
                .ok()
                .flatten()
                .expect("drawn");
            (
                image.left,
                image.top,
                image.width,
                image.height,
                image.data().to_vec(),
            )
        };
        let differs = [11.0f32, 13.0, 17.0, 23.0].iter().any(|&size| {
            drawn(HINTED_FONT, "HayateTestHinted", GlyphFlags::empty(), size)
                != drawn(
                    HINTED_FONT,
                    "HayateTestHinted",
                    GlyphFlags::DISABLE_HINTING,
                    size,
                )
        });
        assert!(differs, "the instructions changed nothing at any size");
    }

    #[test]
    fn the_slant_of_a_synthetic_italic_is_a_constant_next_to_the_tangent() {
        // A constant is used so that the slant does not depend on the maths library of the
        // system; it is the tangent of 14 degrees to within one step of an `f32`.
        let tan = swash::zeno::Transform::skew(
            swash::zeno::Angle::from_degrees(14.0),
            swash::zeno::Angle::from_degrees(0.0),
        )
        .yx;
        let shear = fake_italic().yx;
        assert!(
            (tan.to_bits() as i64 - shear.to_bits() as i64).abs() <= 1,
            "{tan} {shear}"
        );
        assert_eq!(shear.to_bits(), 0x3e7f_4fd8);
        // On the system the constant was taken from, the tangent is the constant to the bit.
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        assert_eq!(tan.to_bits(), shear.to_bits());
        let slant = fake_italic();
        assert_eq!(
            (slant.xx, slant.xy, slant.yy, slant.x, slant.y),
            (1.0, 0.0, 1.0, 0.0, 0.0)
        );
    }

    #[test]
    fn a_character_that_the_face_does_not_map_has_glyph_zero() {
        // `cmap_glyph_of` gives 0 (no glyph) for a character the face does not map (also one
        // that is past the Basic Multilingual Plane), and the glyph for one it does.
        let (engine, glyph) = test_font_glyph(SERIF_FONT, "HayateTestSerif", 'A');
        let mut state = engine.fonts().lock();
        let id = glyph.font_id.0;
        assert_eq!(
            cmap_glyph_of(&mut state.system, id, 'A'),
            Some(glyph.glyph_id)
        );
        assert_eq!(cmap_glyph_of(&mut state.system, id, '\u{10FFFE}'), Some(0));
    }

    #[test]
    fn a_face_that_is_gone_is_not_remembered_by_the_drawing() {
        let (engine, glyph) = test_font_glyph(SERIF_FONT, "HayateTestSerif", 'A');
        let fonts = engine.fonts();
        let mut g = glyph.clone();
        g.font_id = FontId(fontdb::ID::dummy());
        assert!(fonts
            .glyph_image(crate::Glyph::new(&g), 1.0)
            .ok()
            .flatten()
            .is_none());
        assert!(fonts.lock().render_fonts.is_empty());
        // A face that is there is remembered.
        assert!(fonts
            .glyph_image(crate::Glyph::new(&glyph), 1.0)
            .ok()
            .flatten()
            .is_some());
        assert_eq!(fonts.lock().render_fonts.len(), 1);
    }

    const CBDT_INDEX_FONT: &[u8] = include_bytes!("../tests/fonts/HayateTestCbdtIndex.ttf");
    const BITMAP_PNG_FONT: &[u8] = include_bytes!("../tests/fonts/HayateTestBitmapPng.ttf");
    const BITMAP_BIG_FONT: &[u8] = include_bytes!("../tests/fonts/HayateTestBitmapBig.ttf");
    const CBDT_WIDE_FONT: &[u8] = include_bytes!("../tests/fonts/HayateTestCbdtWide.ttf");

    /// The glyph of `ch` drawn at `size` pixels, and its pixels as `[r, g, b, a]` groups.
    fn drawn_pixels(
        engine: &crate::Engine,
        glyph: &GlyphPlacement,
        size: f32,
    ) -> Option<(GlyphImage, Vec<[u8; 4]>)> {
        let mut g = glyph.clone();
        g.font_size = size;
        let image = engine
            .fonts()
            .glyph_image(crate::Glyph::new(&g), 1.0)
            .ok()
            .flatten()?;
        let pixels = image.data().as_chunks::<4>().0.to_vec();
        Some((image, pixels))
    }

    #[test]
    fn a_colour_bitmap_is_found_through_every_kind_of_index() {
        // Index formats 1 to 5 of CBLC, with the image formats 17, 18 and 19 of CBDT. Each glyph
        // is 8 x 8 pixels of a colour of its own, with the bearing (1, 7), in a strike of 8 ppem.
        // The glyphs are, in order: index 1 (formats 17, 17, 18), index 2 (19, 19), index 3 (17,
        // 18), index 4 (17, 17, 18; the pairs are in the order of the glyphs and the last pair of
        // the table is only there for the end of the data), index 5 (19, a glyph with no bitmap,
        // 19).
        let names = [
            "i1f17a", "i1f17b", "i1f18", "i2f19a", "i2f19b", "i3f17", "i3f18", "i4f17a", "i4f17b",
            "i4f18", "i5f19a", "i5gap", "i5f19b",
        ];
        let mut drawn = 0;
        for (n, name) in names.iter().enumerate() {
            let ch = char::from_u32(0x1F610 + n as u32).unwrap();
            if *name == "i5gap" {
                // No bitmap, and no entry in the cmap.
                continue;
            }
            let (engine, glyph) = test_font_glyph(CBDT_INDEX_FONT, "HayateTestCbdtIndex", ch);
            let n = n as u32;
            let colour = [
                (40 + 17 * n % 200) as u8,
                (220 - 11 * n % 200) as u8,
                (30 + 53 * n % 220) as u8,
                255,
            ];
            let (image, pixels) =
                drawn_pixels(&engine, &glyph, 8.0).unwrap_or_else(|| panic!("{name} is drawn"));
            assert_eq!(image.kind, GlyphImageKind::Color, "{name}");
            assert_eq!((image.width, image.height), (8, 8), "{name}");
            assert_eq!((image.left, image.top), (1, 7), "{name}");
            assert!(pixels.iter().all(|p| *p == colour), "{name}: {pixels:?}");
            // At twice the size it is scaled up from the same strike (the filter that scales it
            // rounds, so the colour may come out a little off).
            let (image, pixels) = drawn_pixels(&engine, &glyph, 16.0).unwrap();
            assert_eq!((image.width, image.height), (16, 16), "{name}");
            assert_eq!((image.left, image.top), (2, 14), "{name}");
            assert!(
                pixels
                    .iter()
                    .all(|p| p.iter().zip(colour).all(|(a, b)| a.abs_diff(b) <= 3)),
                "{name}"
            );
            drawn += 1;
        }
        assert_eq!(drawn, 12);
    }

    #[test]
    fn a_png_of_any_kind_of_pixel_is_drawn_in_its_colour() {
        // 8 x 8 pixels of one colour in every kind of PNG that a bitmap font may hold: colour with
        // or without alpha, a palette (with a transparent entry, and with 4 bits), grey (1 and
        // 2 bytes, and 4 bits), grey with alpha, each of 8 and 16 bits where the PNG allows both.
        // The colours come out as 8 bit RGBA that is not premultiplied (a sixteen bit sample of
        // `v * 257` is `v`).
        let cases: [(&str, [u8; 4]); 11] = [
            ("rgba8", [200, 30, 30, 255]),
            ("rgba16", [200, 30, 30, 255]),
            ("rgb8", [10, 200, 60, 255]),
            ("rgb16", [10, 200, 60, 255]),
            ("palette8", [30, 30, 200, 128]),
            ("palette4", [30, 30, 200, 255]),
            ("grey8", [120, 120, 120, 255]),
            ("grey4", [136, 136, 136, 255]),
            ("grey16", [120, 120, 120, 255]),
            ("grey-alpha8", [90, 90, 90, 200]),
            ("grey-alpha16", [90, 90, 90, 200]),
        ];
        for (n, (name, colour)) in cases.into_iter().enumerate() {
            let ch = char::from_u32(0x1F600 + n as u32).unwrap();
            let (engine, glyph) = test_font_glyph(BITMAP_PNG_FONT, "HayateTestBitmapPng", ch);
            let (image, pixels) =
                drawn_pixels(&engine, &glyph, 8.0).unwrap_or_else(|| panic!("{name} is drawn"));
            assert_eq!(image.kind, GlyphImageKind::Color, "{name}");
            assert_eq!((image.width, image.height), (8, 8), "{name}");
            assert!(
                pixels.iter().all(|p| *p == colour),
                "{name}: {:?}",
                pixels[0]
            );
        }
    }

    #[test]
    fn a_colour_bitmap_table_that_crosses_itself_gives_no_bitmap_and_the_outline_is_drawn() {
        // 40 strikes share one array of 1000 records and one list of 1000 glyph numbers, and the
        // glyph is in none of them. The glyph is found in no strike, so it is drawn as an outline.
        // (How many elements are seen is counted in `fonts::cblc`.)
        let (engine, glyph) = test_font_glyph(CBDT_WIDE_FONT, "HayateTestCbdtWide", 'あ');
        let image = engine
            .fonts()
            .glyph_image(crate::Glyph::new(&glyph), 1.0)
            .ok()
            .flatten()
            .expect("the outline is drawn");
        assert!(image.width > 0 && image.height > 0);
    }

    #[test]
    fn a_png_past_the_limits_of_a_glyph_is_refused_before_it_is_decoded() {
        // A glyph image holds at most 2048 pixels on a side and 4 Mpx (a colour emoji font has
        // bitmaps of a few hundred pixels at the most), well under what a book's image may hold.
        use super::color_bitmap::{drawn_size, Skip};
        let glyph = |name_index: u32| {
            let ch = char::from_u32(0x1F600 + name_index).unwrap();
            test_font_glyph(BITMAP_BIG_FONT, "HayateTestBitmapBig", ch)
        };
        // limit (2000 x 2000 = 4 Mpx), wide (2049 x 8), tall (8 x 2049), huge (8192 x 4096).
        let (engine, limit) = glyph(0);
        assert_eq!(
            drawn_size(BITMAP_BIG_FONT, 0, limit.glyph_id, 16.0),
            Some(Ok((2000, 2000)))
        );
        let before = decoded();
        for (n, why) in [(1, "wide"), (2, "tall"), (3, "huge")] {
            let (_engine, g) = glyph(n);
            for size in [16.0, 8.0, 1.0] {
                assert_eq!(
                    drawn_size(BITMAP_BIG_FONT, 0, g.glyph_id, size),
                    Some(Err(Skip::Refused)),
                    "{why} at {size}"
                );
            }
            assert!(drawn_pixels(&engine, &g, 16.0).is_none(), "{why}");
        }
        assert_eq!(decoded(), before, "nothing was decoded");
        // The one at the limit is drawn.
        let (image, _) = drawn_pixels(&engine, &limit, 16.0).expect("the limit is drawn");
        assert_eq!((image.width, image.height), (2000, 2000));
        assert_eq!(decoded(), before + 1);
    }

    /// The glyphs of `chars` as laid out in one paragraph of `family` (a test font only).
    fn test_font_glyphs(
        font: &[u8],
        family: &str,
        chars: &[char],
    ) -> (crate::Engine, Vec<GlyphPlacement>) {
        use crate::display::DisplayItem;
        use crate::{Book, Engine, LayoutSettings};
        let mut engine = Engine::builder().system_fonts(false).build();
        engine
            .load_user_font_bytes(font)
            .expect("the test font loads");
        let text: String = chars.iter().collect();
        let html = format!("<p style=\"font-family:{family}\">{text}</p>");
        let book = Book::from_html(&html, "t").unwrap();
        let pages = engine
            .session(book)
            .unwrap()
            .layout(&LayoutSettings {
                font_family: family.to_string(),
                ..LayoutSettings::default()
            })
            .unwrap()
            .pages;
        let glyphs: Vec<_> = pages
            .iter()
            .flat_map(|page| &page.items)
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) => Some(g.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(glyphs.len(), chars.len());
        (engine, glyphs)
    }

    #[test]
    fn a_png_that_many_glyphs_share_is_decoded_once() {
        // `d00` and the others are `dupe`s of `limit` (2000 x 2000): a font like this has one
        // glyph for every character and one bitmap behind them all. Each glyph is drawn, and
        // the bitmap is decoded once, not once for each glyph (the count is what is checked, not
        // the time, which varies from machine to machine).
        let chars: Vec<char> = (4..16)
            .map(|n| char::from_u32(0x1F600 + n).unwrap())
            .collect();
        let (engine, glyphs) = test_font_glyphs(BITMAP_BIG_FONT, "HayateTestBitmapBig", &chars);
        let before = decoded();
        let mut first = None;
        for glyph in &glyphs {
            let (image, _) = drawn_pixels(&engine, glyph, 16.0).expect("a dupe is drawn");
            assert_eq!((image.width, image.height), (2000, 2000));
            let first = first.get_or_insert_with(|| image.data().to_vec());
            assert!(image.data() == first.as_slice());
        }
        assert_eq!(decoded(), before + 1, "twelve glyphs, one PNG");
        // Forgetting the glyph images forgets the decoded PNG too.
        engine.fonts().clear_glyph_cache();
        drawn_pixels(&engine, &glyphs[0], 16.0).expect("drawn again");
        assert_eq!(decoded(), before + 2);
    }

    #[test]
    fn a_cff_outline_is_drawn_with_and_without_hinting() {
        let drawn = |flags: GlyphFlags| {
            let (engine, glyph) = test_font_glyph(CFF_FONT, "HayateTestCff", 'A');
            let mut g = glyph.clone();
            g.font_size = 17.0;
            g.draw = crate::GlyphPlacement::draw_bits(flags, g.rotate_cw());
            let image = engine
                .fonts()
                .glyph_image(crate::Glyph::new(&g), 1.0)
                .ok()
                .flatten()
                .expect("drawn");
            assert_eq!(image.kind, GlyphImageKind::Mask);
            assert!(image.data().iter().any(|&p| p > 0));
            image.data().to_vec()
        };
        // Both draw; whether hinting moves a pixel is up to the font code.
        let _ = (
            drawn(GlyphFlags::empty()),
            drawn(GlyphFlags::DISABLE_HINTING),
        );
    }

    #[test]
    fn the_second_face_of_a_collection_is_drawn_from_its_own_outlines() {
        use crate::display::DisplayItem;
        use crate::{Book, Engine, LayoutSettings};
        let mut engine = Engine::builder().system_fonts(false).build();
        let loaded = engine.load_user_font_bytes(COLLECTION_FONT).expect("loads");
        assert!(!loaded.families.is_empty());
        let families = engine.available_font_families();
        assert!(
            families.contains(&"HayateTestCollA".to_string()),
            "{families:?}"
        );
        assert!(
            families.contains(&"HayateTestCollB".to_string()),
            "{families:?}"
        );
        let image_of = |family: &str| {
            let html = format!("<p style=\"font-family:{family}\">A</p>");
            let pages = engine
                .session(Book::from_html(&html, "t").unwrap())
                .unwrap()
                .layout(&LayoutSettings {
                    font_family: family.to_string(),
                    ..LayoutSettings::default()
                })
                .unwrap()
                .pages;
            let glyph = pages
                .iter()
                .flat_map(|page| &page.items)
                .find_map(|item| match item {
                    DisplayItem::Glyph(g) if g.ch == 'A' => Some(g.clone()),
                    _ => None,
                })
                .expect("a glyph");
            let image = engine
                .fonts()
                .glyph_image(crate::Glyph::new(&glyph), 2.0)
                .ok()
                .flatten()
                .expect("drawn");
            (image.width, image.height, image.data().to_vec())
        };
        let (a, b) = (image_of("HayateTestCollA"), image_of("HayateTestCollB"));
        // The second face is wider and flatter.
        assert!(b.0 > a.0 && b.1 < a.1, "{:?} {:?}", (a.0, a.1), (b.0, b.1));
    }

    /// 本文の明朝は字体の一覧にあるかで決まるので、明朝を後から入れた機械では字体の環境の鍵が変わり、
    /// 前に保存したページ割りは使われない。
    #[test]
    fn installing_a_mincho_changes_the_layout_environment_key() {
        let (mut system, _) = crate::test_faces::font_system("ja");
        crate::test_faces::remove_mincho(system.db_mut());
        let before = environment_key_of(&system, &HashMap::new(), &Dictionaries::default());
        let mut info = system.db().faces().next().expect("面がある").clone();
        info.families = vec![(
            "Yu Mincho".to_string(),
            fontdb::Language::English_UnitedStates,
        )];
        info.post_script_name = "YuMincho-Regular".to_string();
        system.db_mut().push_face_info(info);
        assert_ne!(
            environment_key_of(&system, &HashMap::new(), &Dictionaries::default()),
            before
        );
    }

    #[test]
    fn a_vertical_form_read_first_wins_and_the_lists_are_sorted() {
        let mut reader = FormsReader {
            results: U16Set::new(),
            sources: U16Set::new(),
            by_source: Vec::new(),
            contextual: false,
        };
        reader.add(u16::MAX, 3, true);
        reader.add(64, u16::MAX, true);
        reader.add(64, 7, true);
        reader.add(5, 3, false);
        let forms = reader.finish();
        assert_eq!(forms.results, [3, 7, u16::MAX]);
        assert_eq!(forms.substitute(64), Some(u16::MAX));
        assert_eq!(forms.substitute(u16::MAX), Some(3));
        assert_eq!(forms.substitute(5), None);
        assert!(forms.is_vertical(7, None) && !forms.is_vertical(5, None));
    }
}
