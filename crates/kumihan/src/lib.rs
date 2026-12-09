//! hayate-kumihan: WebView-free EPUB typesetting for Hayate Reader.
//!
//! This crate describes pages as display-list items ([`display`]) that
//! any renderer can draw. The library owns no window and no CLI.

pub mod display;

pub use display::{
    ClipCoord, ClipPath, DecodedImage, DisplayEffects, DisplayItem, FilterFn, GlyphPlacement,
    Gradient, GradientKind, ImageMeta, ImagePlacement, LinkRect, Page, Rect, RectPlacement, Shadow,
    Transform,
};
