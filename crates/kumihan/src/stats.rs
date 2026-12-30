//! What an [`Engine`](crate::Engine) holds.

/// What an [`Engine`](crate::Engine) holds right now, from
/// [`Engine::stats`](crate::Engine::stats).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct EngineStats {
    /// Fonts added with `Engine::load_user_font_bytes` and `load_user_font_file`. They stay until the engine is
    /// dropped or `Engine::remove_user_font` removes them; a removed font that pages still hold is
    /// not counted.
    pub user_fonts: usize,
    /// Fonts of books that are open now. A font leaves this count when the
    /// last session and the last page of the books that bring it are dropped.
    pub book_fonts: usize,
    /// Glyph images that [`Fonts::glyph_image`](crate::fonts::Fonts::glyph_image)
    /// remembers. At most 32,768: past that, the oldest are forgotten.
    pub glyph_cache_images: usize,
    /// Bytes those glyph images take (the pixels, and a fixed amount for each
    /// image). At most 64 MiB, with the oldest forgotten first.
    /// [`Fonts::clear_glyph_cache`](crate::fonts::Fonts::clear_glyph_cache) empties it.
    pub glyph_cache_bytes: usize,
    /// How many times a glyph of colour layers was over a limit and was reduced
    /// to its one-colour outline, since the engine was made. A glyph given from
    /// the glyph caches is not counted again; one that is drawn or built again
    /// (another size or colour, or after the caches are cleared) is.
    pub reduced_color_glyphs: usize,
    /// How many times such a glyph had no one-colour outline either, and could
    /// not be drawn.
    pub refused_color_glyphs: usize,
    /// How many times any other glyph image or line was not made because it
    /// was over a limit ([`GlyphError::TooLarge`](crate::fonts::GlyphError::TooLarge)):
    /// too many pixels, or too much work to draw for the size of the glyph.
    /// The answer is remembered with the glyph images, so asking again does not
    /// count. A renderer that asks for glyph images leaves such a glyph out.
    pub refused_glyphs: usize,
    /// Font systems of layout worker threads that are idle and kept for the
    /// next parallel layout. Those a layout is using now are not counted.
    /// [`Engine::release_memory`](crate::Engine::release_memory) drops them.
    pub layout_workers: usize,
}
