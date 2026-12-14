//! The protective limits of an [`Engine`](crate::Engine), and what it holds.

/// The limits an [`Engine`](crate::Engine) keeps to, so that one long
/// session or one hostile book cannot use unbounded memory.
///
/// `Limits::default()` holds the values the engine has always used. A
/// limit can be made **stricter** (a server that serves many small
/// requests), never looser: a value above the default is lowered to the
/// default. Raising a limit is a security decision that belongs in this
/// crate, not in the caller.
///
/// ```
/// use hayate_kumihan::{Engine, Limits};
///
/// let engine = Engine::builder()
///     .limits(Limits::default().with_max_cached_pages(500))
///     .build();
/// assert_eq!(engine.limits().max_cached_pages(), 500);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Limits {
    max_cached_chapters: usize,
    max_cached_pages: usize,
    max_text_bytes: u64,
}

impl Limits {
    const DEFAULT_CACHED_CHAPTERS: usize = 128;
    const DEFAULT_CACHED_PAGES: usize = 4000;
    const DEFAULT_TEXT_BYTES: u64 = 32 * 1024 * 1024;

    /// How many laid-out chapters the layout cache keeps (default 128).
    pub fn max_cached_chapters(&self) -> usize {
        self.max_cached_chapters
    }

    /// How many laid-out pages the layout cache keeps (default 4000).
    pub fn max_cached_pages(&self) -> usize {
        self.max_cached_pages
    }

    /// The size of the largest single-file text book (Aozora text, HTML,
    /// Markdown, FB2) that [`Engine::open_bytes`](crate::Engine::open_bytes),
    /// [`Engine::open_book`](crate::Engine::open_book) and
    /// [`Engine::open_book_with_options`](crate::Engine::open_book_with_options)
    /// accept (default 32 MiB). `open_book` tells a single-file text book by
    /// the extension of the path (`txt`, `text`, `html`, `htm`, `xhtml`, `md`,
    /// `markdown`, `fb2`).
    pub fn max_text_bytes(&self) -> u64 {
        self.max_text_bytes
    }

    /// Keep at most `chapters` chapters in the layout cache. A value above
    /// the default is lowered to it.
    pub fn with_max_cached_chapters(mut self, chapters: usize) -> Self {
        self.max_cached_chapters = chapters.min(Self::DEFAULT_CACHED_CHAPTERS);
        self
    }

    /// Keep at most `pages` pages in the layout cache. A value above the
    /// default is lowered to it.
    pub fn with_max_cached_pages(mut self, pages: usize) -> Self {
        self.max_cached_pages = pages.min(Self::DEFAULT_CACHED_PAGES);
        self
    }

    /// Accept single-file text books up to `bytes` long. A value above the
    /// default is lowered to it.
    pub fn with_max_text_bytes(mut self, bytes: u64) -> Self {
        self.max_text_bytes = bytes.min(Self::DEFAULT_TEXT_BYTES);
        self
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_cached_chapters: Self::DEFAULT_CACHED_CHAPTERS,
            max_cached_pages: Self::DEFAULT_CACHED_PAGES,
            max_text_bytes: Self::DEFAULT_TEXT_BYTES,
        }
    }
}

/// What an [`Engine`](crate::Engine) holds right now, from
/// [`Engine::stats`](crate::Engine::stats).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct EngineStats {
    /// Chapters in the layout cache.
    pub cached_chapters: usize,
    /// Pages in the layout cache.
    pub cached_pages: usize,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_can_be_lowered_but_not_raised() {
        let defaults = Limits::default();
        let lower = Limits::default()
            .with_max_cached_chapters(2)
            .with_max_cached_pages(10)
            .with_max_text_bytes(1024);
        assert_eq!(lower.max_cached_chapters(), 2);
        assert_eq!(lower.max_cached_pages(), 10);
        assert_eq!(lower.max_text_bytes(), 1024);
        let higher = Limits::default()
            .with_max_cached_chapters(usize::MAX)
            .with_max_cached_pages(usize::MAX)
            .with_max_text_bytes(u64::MAX);
        assert_eq!(higher, defaults);
    }
}
