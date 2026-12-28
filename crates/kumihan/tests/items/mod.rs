//! The items of a page one at a time, for tests that look at single glyphs.
#![allow(dead_code)]

use hayate_kumihan::display::{DisplayEffects, Rect};
use hayate_kumihan::{Glyph, ImagePlacement, Item, Page, RectPlacement};

/// One glyph, rectangle or image of a page.
#[derive(Clone, Copy, Debug)]
pub enum Flat<'a> {
    Glyph(Glyph<'a>),
    Rect(&'a RectPlacement),
    Image(&'a ImagePlacement),
}

impl<'a> Flat<'a> {
    /// The cell of a glyph, or the rectangle of a rectangle or an image.
    pub fn bounds(&self) -> Rect {
        match self {
            Flat::Glyph(glyph) => glyph.cell(),
            Flat::Rect(rect) => rect.rect(),
            Flat::Image(image) => image.rect(),
        }
    }

    pub fn paint_bounds(&self) -> Rect {
        match *self {
            Flat::Glyph(glyph) => glyph.paint_bounds(),
            Flat::Rect(rect) => Item::Rect(rect).paint_bounds(),
            Flat::Image(image) => Item::Image(image).paint_bounds(),
        }
    }

    pub fn effects(&self) -> &'a DisplayEffects {
        match *self {
            Flat::Glyph(glyph) => glyph.effects(),
            Flat::Rect(rect) => rect.effects(),
            Flat::Image(image) => image.effects(),
        }
    }

    pub fn glyph(&self) -> Option<Glyph<'a>> {
        match *self {
            Flat::Glyph(glyph) => Some(glyph),
            _ => None,
        }
    }
}

/// Every glyph, rectangle and image of `page`, in painting order.
pub fn flat(page: &Page) -> Vec<Flat<'_>> {
    let mut out = Vec::new();
    for item in page.items() {
        match item {
            Item::Glyphs(run) => out.extend(run.glyphs().map(Flat::Glyph)),
            Item::Rect(rect) => out.push(Flat::Rect(rect)),
            Item::Image(image) => out.push(Flat::Image(image)),
            other => panic!("a kind of item the tests do not know: {other:?}"),
        }
    }
    out
}
