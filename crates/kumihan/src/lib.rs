//! hayate-kumihan: WebView-free EPUB typesetting for Hayate Reader.
//!
//! This crate opens a book ([`epub`]), resolves its CSS ([`css`]) and
//! describes pages as display-list items ([`display`]) that any renderer
//! can draw. The library owns no window and no CLI.

pub mod css;
pub mod display;
pub mod epub;

pub use css::{
    AlignItems, Clear, ComputedStyle, Display, FlexDirection, Float, FontFace, JustifyContent,
    ResolveContext, StyleSheet, TextAlign, TrackSize,
};
pub use display::{
    ClipCoord, ClipPath, DecodedImage, DisplayEffects, DisplayItem, FilterFn, GlyphPlacement,
    Gradient, GradientKind, ImageMeta, ImagePlacement, LinkRect, Page, Rect, RectPlacement, Shadow,
    Transform,
};
pub use epub::{
    authors_display, chapter_plain_text, list_renditions, normalize_role, open_with_options,
    parse_chapter, AccessibilityMetadata, Block, Book, Chapter, Cover, Creator, ElemRef,
    ElemSummary, FixedLayoutImage, FixedLayoutPage, GuideEntry, ImageInfo, Inline, InlineContext,
    MediaOverlay, Metadata, OpenOptions, OverlayClip, PageProgressionDirection, PageSpreadSide,
    ParsedChapter, PublicationRendition, Rendition, SemanticEntry, TocEntry,
};
