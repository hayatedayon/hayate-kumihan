//! 字体まわりの公開の型。
//!
//! 表示リストの字形（[`GlyphPlacement`](crate::display::GlyphPlacement)）と、
//! 描画器へ渡す字体の入れ物（[`Fonts`]）を、組版コア自身の型で表す。
//! 中で何の字体のライブラリを使うかは、この型の外に見せない。
//! 描画器は、表示リストの字形と [`Fonts`] から [`Fonts::glyph_image`] で字形の画像を得る。

use std::fmt;

use cosmic_text::{CacheKey, CacheKeyFlags, FontSystem, SwashCache, SwashContent};

use crate::display::GlyphPlacement;

/// 字体の識別子。同じ [`Fonts`] の中の 1 つの字体（ファイル内の 1 つの面）を指す。
///
/// 別の [`Fonts`]（別の `Engine`）の識別子とは比べられない。
/// `Debug` の書式は `ID(1v1)` の形で、これまでの字体の識別子と同じにしてある。
/// 基準の比較は、この書式の文字列をそのまま比べている。
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct FontId(pub(crate) cosmic_text::fontdb::ID);

impl fmt::Debug for FontId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

/// 字形の描画を変える旗。
///
/// `bits()` の値は、描画の旗として保存や比較に使える（`FAKE_ITALIC` が 1、`DISABLE_HINTING` が 2、
/// `PIXEL_FONT` が 4）。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct GlyphFlags(u32);

impl GlyphFlags {
    /// 字体に斜体が無いとき、14 度傾けて斜体に見せる。
    pub const FAKE_ITALIC: Self = Self(1);
    /// ヒンティングを切る。
    pub const DISABLE_HINTING: Self = Self(2);
    /// ビットマップ字体として描く。
    pub const PIXEL_FONT: Self = Self(4);

    /// どの旗も立っていない値。
    pub const fn empty() -> Self {
        Self(0)
    }

    /// 旗を並べた整数。
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// 整数から作る。知らない旗の位は捨てる。
    pub const fn from_bits_truncate(bits: u32) -> Self {
        Self(bits & 7)
    }

    /// `other` の旗がすべて立っているか。
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// どの旗も立っていないか。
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

/// 字体の太さ。CSS の `font-weight` と同じ 1〜1000 の数（標準が 400、太字が 700）。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[allow(clippy::exhaustive_structs, reason = "a weight is one number")]
pub struct FontWeight(pub u16);

/// 字形の画像の種類。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub enum GlyphImageKind {
    /// 濃さだけの画像（1 画素 1 バイト）。描画器が文字の色で塗る。
    Mask,
    /// 色つきの画像（1 画素 4 バイトの RGBA）。絵文字など。
    Color,
}

/// [`Fonts::glyph_image`] が返す字形の画像。
#[derive(Clone, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub struct GlyphImage {
    pub kind: GlyphImageKind,
    /// 字形の原点から画像の左端までの距離（右が正）。
    pub left: i32,
    /// 字形の原点（ベースライン）から画像の上端までの距離（上が正）。
    pub top: i32,
    pub width: u32,
    pub height: u32,
    /// 画素の並び。大きさは `Mask` が `width * height`、`Color` が `width * height * 4`。
    pub data: Vec<u8>,
}

/// 字体の入れ物。システムの字体と、読み込んだ字体を持つ。
///
/// 表示リストの字形の [`FontId`] は、この入れ物の中で意味を持つ。
/// 描画器は [`Engine::fonts_mut`](crate::Engine::fonts_mut) で借りて、字形の画像を作る。
/// 中身は公開しない。
pub struct Fonts {
    pub(crate) system: FontSystem,
    glyph_cache: SwashCache,
}

impl Fonts {
    pub(crate) fn new() -> Self {
        Self {
            system: FontSystem::new(),
            glyph_cache: SwashCache::new(),
        }
    }

    /// 字形 1 つの画像を作る（作った画像は入れ物の中に覚えておく）。
    ///
    /// 字体がこの入れ物に無いとき、字形が空のとき、サブピクセルの画像のときは `None` を返す。
    pub fn glyph_image(&mut self, glyph: &GlyphPlacement) -> Option<GlyphImage> {
        let (key, _, _) = CacheKey::new(
            glyph.font_id.0,
            glyph.glyph_id,
            glyph.font_size,
            (0.0, 0.0),
            cosmic_text::fontdb::Weight(glyph.weight.0),
            glyph.flags.to_cache_key_flags(),
        );
        let image = self.glyph_cache.get_image(&mut self.system, key).as_ref()?;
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
    fn glyph_image_comes_from_a_loaded_font() {
        use crate::display::DisplayItem;
        use crate::{formats::parse_markdown_book, Engine, LayoutSettings};
        let mut engine = Engine::new();
        let book = parse_markdown_book("# Title\n\nHello, world.", "t");
        let pages = engine.layout(&book, &LayoutSettings::default()).unwrap();
        let fonts = engine.fonts_mut();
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
                        image.data.len(),
                        image.width as usize * image.height as usize * pixel
                    );
                    masks += 1;
                }
            }
        }
        assert!(masks > 0, "テスト用の字体で字形の画像が 1 つも作れなかった");
    }
}
