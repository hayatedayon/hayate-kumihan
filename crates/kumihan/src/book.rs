//! The data model of an opened book.
//!
//! [`Book`] and the types it holds. The most used ones are also at the
//! crate root; the rest are here. These types are the same whichever format
//! the book was opened from.

pub use crate::epub::{
    authors_display, chapter_plain_text, normalize_role, AccessibilityMetadata, Book, Chapter,
    Cover, Creator, FixedLayoutImage, FixedLayoutPage, GuideEntry, ImageInfo, MediaOverlay,
    Metadata, NonLinear, OpenOptions, OverlayClip, PageProgressionDirection, PageSpreadSide,
    PublicationRendition, Rendition, SemanticEntry, TocEntry,
};
