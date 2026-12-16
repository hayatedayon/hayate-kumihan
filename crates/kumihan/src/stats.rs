//! What an [`Engine`](crate::Engine) holds.

/// What an [`Engine`](crate::Engine) holds right now, from
/// [`Engine::stats`](crate::Engine::stats).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct EngineStats {
    /// Fonts embedded in books that the engine has registered.
    pub embedded_fonts: usize,
    /// Glyph images that [`Fonts::glyph_image`](crate::fonts::Fonts::glyph_image)
    /// remembers. At most 32,768: past that, the oldest are forgotten.
    pub glyph_cache_images: usize,
    /// Bytes those glyph images take (the pixels, and a fixed amount for each
    /// image). At most 64 MiB, with the oldest forgotten first.
    /// [`Fonts::clear_glyph_cache`](crate::fonts::Fonts::clear_glyph_cache) empties it.
    pub glyph_cache_bytes: usize,
}
