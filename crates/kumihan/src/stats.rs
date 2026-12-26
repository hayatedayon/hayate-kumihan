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
}
