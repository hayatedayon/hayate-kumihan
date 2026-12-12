//! Persistent pagination cache.
//!
//! Full display lists cannot be persisted portably (glyph
//! placements reference font-database ids of a live
//! [`crate::Engine`]), but page boundaries can: chapter index
//! plus char range per page, keyed by a fingerprint of the
//! book and the layout settings. A host that restores this
//! cache knows the page count, progress and the page holding
//! any position immediately after restart, and only typesets
//! chapters as they are displayed
//! ([`crate::Engine::layout_chapter`]).
//!
//! The serialised form is a small line-based text format with
//! bounded parsing, because cache files may come from sync or
//! import and are untrusted input.

use crate::display::Page;
use crate::epub::Book;
use crate::LayoutSettings;
use std::hash::{Hash, Hasher};

pub const PAGINATION_CACHE_VERSION: u32 = 3;
const MAX_CACHE_BYTES: usize = 16 * 1024 * 1024;
const MAX_CACHED_PAGES: usize = 200_000;

/// One cached page boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct CachedPage {
    pub chapter_index: usize,
    pub char_start: usize,
    pub char_end: usize,
    pub vertical: bool,
}

/// Page boundaries for one (book, settings) pair.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PaginationCache {
    pub version: u32,
    pub book_fingerprint: u64,
    pub settings_fingerprint: u64,
    pub pages: Vec<CachedPage>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CacheError {
    Invalid(String),
    UnsupportedVersion(u32),
    /// Cache belongs to another book or other settings.
    Mismatch,
}

impl std::fmt::Display for CacheError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CacheError::Invalid(m) => write!(f, "invalid pagination cache: {m}"),
            CacheError::UnsupportedVersion(v) => {
                write!(f, "unsupported pagination cache version {v}")
            }
            CacheError::Mismatch => write!(f, "pagination cache does not match book/settings"),
        }
    }
}

impl std::error::Error for CacheError {}

// テスト用：`book_fingerprint` が本の中身を全部なめた回数（スレッドごと）。
#[cfg(test)]
thread_local! {
    pub(crate) static FINGERPRINT_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Fingerprint of the book identity and chapter shape. Two
/// different editions of a book (different chapter lengths)
/// must not share a cache.
pub fn book_fingerprint(book: &Book) -> u64 {
    #[cfg(test)]
    FINGERPRINT_CALLS.with(|c| c.set(c.get() + 1));
    let mut h = std::collections::hash_map::DefaultHasher::new();
    book.title.hash(&mut h);
    book.metadata.identifier.hash(&mut h);
    book.chapters.len().hash(&mut h);
    for chapter in &book.chapters {
        chapter.href.hash(&mut h);
        // Hash the content itself, not just its length: two
        // different books (or editions) with equal-length
        // chapters must not share cached pages.
        chapter.xhtml.hash(&mut h);
        chapter.linear.hash(&mut h);
    }
    book.css.hash(&mut h);
    book.vertical.hash(&mut h);
    book.images.len().hash(&mut h);
    for (href, bytes) in &book.images {
        href.hash(&mut h);
        bytes.len().hash(&mut h);
    }
    h.finish()
}

/// Fingerprint of every layout-affecting setting. Highlight
/// ranges are excluded: they do not move page boundaries.
pub fn settings_fingerprint(settings: &LayoutSettings) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for v in [
        settings.page_width,
        settings.page_height,
        settings.margin,
        settings.font_size,
        settings.ruby_scale,
        settings.letter_spacing,
    ] {
        v.to_bits().hash(&mut h);
    }
    settings.font_family.hash(&mut h);
    settings.line_pitch.map(f32::to_bits).hash(&mut h);
    (settings.writing_mode as Option<crate::WritingMode>)
        .map(|m| m as u8)
        .hash(&mut h);
    for v in [
        settings.margin_top,
        settings.margin_right,
        settings.margin_bottom,
        settings.margin_left,
        settings.max_line_length,
    ] {
        v.map(f32::to_bits).hash(&mut h);
    }
    settings.gutter.to_bits().hash(&mut h);
    (settings.page_side as u8).hash(&mut h);
    settings.ruby_visible.hash(&mut h);
    settings.text_color.hash(&mut h);
    settings.background_color.hash(&mut h);
    settings.override_css_color.hash(&mut h);
    // Hashed only for `InFlow`, so a cache made under the default
    // stays valid and the two values never share one.
    if settings.non_linear == crate::NonLinear::InFlow {
        "non-linear-in-flow".hash(&mut h);
    }
    h.finish()
}

impl PaginationCache {
    /// Capture page boundaries from a completed layout.
    pub fn from_pages(book: &Book, settings: &LayoutSettings, pages: &[Page]) -> Self {
        Self {
            version: PAGINATION_CACHE_VERSION,
            book_fingerprint: book_fingerprint(book),
            settings_fingerprint: settings_fingerprint(settings),
            pages: pages
                .iter()
                .take(MAX_CACHED_PAGES)
                .map(|p| CachedPage {
                    chapter_index: p.chapter_index,
                    char_start: p.char_start,
                    char_end: p.char_end,
                    vertical: p.vertical,
                })
                .collect(),
        }
    }

    /// True when this cache was made for exactly this book and
    /// these settings.
    pub fn matches(&self, book: &Book, settings: &LayoutSettings) -> bool {
        self.version == PAGINATION_CACHE_VERSION
            && self.book_fingerprint == book_fingerprint(book)
            && self.settings_fingerprint == settings_fingerprint(settings)
    }

    pub fn check(&self, book: &Book, settings: &LayoutSettings) -> Result<(), CacheError> {
        if self.version != PAGINATION_CACHE_VERSION {
            return Err(CacheError::UnsupportedVersion(self.version));
        }
        if self.matches(book, settings) {
            Ok(())
        } else {
            Err(CacheError::Mismatch)
        }
    }

    /// Page index holding a position, from boundaries alone.
    pub fn page_for_position(&self, chapter_index: usize, char_offset: usize) -> Option<usize> {
        self.pages
            .iter()
            .position(|p| {
                p.chapter_index == chapter_index
                    && char_offset >= p.char_start
                    && (char_offset < p.char_end || p.char_end == p.char_start)
            })
            .or_else(|| {
                self.pages
                    .iter()
                    .rposition(|p| p.chapter_index == chapter_index)
            })
    }

    /// Serialise to the line-based cache format.
    pub fn to_text(&self) -> String {
        let mut out = String::with_capacity(64 + self.pages.len() * 24);
        out.push_str(&format!(
            "hayate-pagination-cache {}\nbook {:016x}\nsettings {:016x}\npages {}\n",
            self.version,
            self.book_fingerprint,
            self.settings_fingerprint,
            self.pages.len()
        ));
        for p in &self.pages {
            out.push_str(&format!(
                "{} {} {} {}\n",
                p.chapter_index,
                p.char_start,
                p.char_end,
                u8::from(p.vertical)
            ));
        }
        out
    }

    /// Parse the cache format with bounds on size and counts.
    pub fn from_text(text: &str) -> Result<Self, CacheError> {
        if text.len() > MAX_CACHE_BYTES {
            return Err(CacheError::Invalid("input too large".into()));
        }
        let mut lines = text.lines();
        let header = lines
            .next()
            .ok_or_else(|| CacheError::Invalid("empty".into()))?;
        let version: u32 = header
            .strip_prefix("hayate-pagination-cache ")
            .and_then(|v| v.trim().parse().ok())
            .ok_or_else(|| CacheError::Invalid("bad header".into()))?;
        if version != PAGINATION_CACHE_VERSION {
            return Err(CacheError::UnsupportedVersion(version));
        }
        let parse_hex = |line: Option<&str>, key: &str| -> Result<u64, CacheError> {
            line.and_then(|l| l.strip_prefix(key))
                .and_then(|v| u64::from_str_radix(v.trim(), 16).ok())
                .ok_or_else(|| CacheError::Invalid(format!("bad {key} line")))
        };
        let book_fingerprint = parse_hex(lines.next(), "book ")?;
        let settings_fingerprint = parse_hex(lines.next(), "settings ")?;
        let count: usize = lines
            .next()
            .and_then(|l| l.strip_prefix("pages "))
            .and_then(|v| v.trim().parse().ok())
            .ok_or_else(|| CacheError::Invalid("bad pages line".into()))?;
        if count > MAX_CACHED_PAGES {
            return Err(CacheError::Invalid("too many pages".into()));
        }
        let mut pages = Vec::with_capacity(count);
        for _ in 0..count {
            let line = lines
                .next()
                .ok_or_else(|| CacheError::Invalid("truncated".into()))?;
            let mut parts = line.split_whitespace();
            let mut next_usize = || -> Result<usize, CacheError> {
                parts
                    .next()
                    .and_then(|v| v.parse().ok())
                    .ok_or_else(|| CacheError::Invalid("bad page line".into()))
            };
            let chapter_index = next_usize()?;
            let char_start = next_usize()?;
            let char_end = next_usize()?;
            let vertical = next_usize()? != 0;
            if char_end < char_start {
                return Err(CacheError::Invalid("inverted char range".into()));
            }
            pages.push(CachedPage {
                chapter_index,
                char_start,
                char_end,
                vertical,
            });
        }
        Ok(Self {
            version,
            book_fingerprint,
            settings_fingerprint,
            pages,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::epub::Chapter;

    #[test]
    fn cache_round_trip_and_match() {
        let book = Book {
            title: "t".into(),
            chapters: vec![Chapter {
                href: "c.xhtml".into(),
                xhtml: "<html><body><p>本文</p></body></html>".into(),
                linear: true,
                spine_index: 0,
                idref: None,
                semantic_types: Vec::new(),
            }],
            ..Book::default()
        };
        let settings = LayoutSettings::default();
        let pages = vec![Page {
            width: 1200.0,
            height: 1600.0,
            items: Vec::new(),
            links: Vec::new(),
            chapter_index: 0,
            char_start: 0,
            char_end: 2,
            vertical: true,
            background: None,
        }];
        let cache = PaginationCache::from_pages(&book, &settings, &pages);
        let restored = PaginationCache::from_text(&cache.to_text()).unwrap();
        assert_eq!(restored, cache);
        assert!(restored.matches(&book, &settings));
        assert_eq!(restored.page_for_position(0, 1), Some(0));
        let other = LayoutSettings {
            font_size: 20.0,
            ..LayoutSettings::default()
        };
        assert_eq!(restored.check(&book, &other), Err(CacheError::Mismatch));
        assert!(PaginationCache::from_text("garbage").is_err());
    }

    /// 縦中横、横に倒した字、欧文の語のまとめ方と引用符の禁則の直しでページの区切りが変わりうるので、
    /// 版 1 と版 2 の記録は読まない。
    #[test]
    fn a_cache_from_a_previous_version_is_not_reused() {
        for old in [1, 2] {
            let text = format!(
                "hayate-pagination-cache {old}\nbook 0000000000000000\nsettings 0000000000000000\npages 0\n"
            );
            assert_eq!(
                PaginationCache::from_text(&text),
                Err(CacheError::UnsupportedVersion(old))
            );
        }
        assert_eq!(PAGINATION_CACHE_VERSION, 3);
    }
}
