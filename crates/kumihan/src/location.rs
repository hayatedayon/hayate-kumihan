//! Where something is in a book: the types for positions and offsets.

use crate::display::Page;
use std::fmt;
use std::ops::{Add, AddAssign};

/// A character offset in the plain text of one chapter, counted in Unicode
/// scalar values (what `str::chars` counts).
///
/// This is the unit the whole crate uses. Hayate Reader counts UTF-16 code
/// units instead; those are [`Utf16Offset`], and the two cannot be mixed up
/// because they are different types.
///
/// ```
/// use hayate_kumihan::CharOffset;
///
/// let offset = CharOffset::new(10);
/// assert_eq!(offset + 5, CharOffset::new(15));
/// assert_eq!(CharOffset::new(15).distance(offset), 5);
/// assert_eq!(offset.distance(CharOffset::new(15)), 0);
/// assert_eq!(usize::from(offset), 10);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct CharOffset(usize);

/// An offset counted in UTF-16 code units, as Hayate Reader counts the text
/// of a chapter. See [`CharOffset`] for the unit this crate uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Utf16Offset(usize);

macro_rules! offset_type {
    ($name:ident) => {
        impl $name {
            /// An offset of `value` units.
            pub const fn new(value: usize) -> Self {
                Self(value)
            }

            /// The number of units.
            pub const fn get(self) -> usize {
                self.0
            }

            /// The offset `count` units earlier, or zero when that would
            /// be before the start.
            pub const fn saturating_sub(self, count: usize) -> Self {
                Self(self.0.saturating_sub(count))
            }

            /// How many units `self` is after `earlier`, or 0 when `self`
            /// is not after it. Unlike a subtraction, it never panics.
            pub const fn distance(self, earlier: Self) -> usize {
                self.0.saturating_sub(earlier.0)
            }
        }

        impl From<usize> for $name {
            fn from(value: usize) -> Self {
                Self(value)
            }
        }

        impl From<$name> for usize {
            fn from(value: $name) -> usize {
                value.0
            }
        }

        /// Adding stops at `usize::MAX` instead of overflowing.
        impl Add<usize> for $name {
            type Output = $name;
            fn add(self, rhs: usize) -> $name {
                Self(self.0.saturating_add(rhs))
            }
        }

        /// Adding stops at `usize::MAX` instead of overflowing.
        impl AddAssign<usize> for $name {
            fn add_assign(&mut self, rhs: usize) {
                self.0 = self.0.saturating_add(rhs);
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }
    };
}

offset_type!(CharOffset);
offset_type!(Utf16Offset);

/// A range of characters in the plain text of one chapter: `start` is the
/// first character and `end` is the offset after the last one, so the range
/// holds `end - start` characters.
///
/// Whoever builds a range keeps `start <= end`; every range this crate
/// returns does. A range with `start == end` is empty.
///
/// ```
/// use hayate_kumihan::{CharOffset, TextRange};
///
/// let range = TextRange::new(CharOffset::new(3), CharOffset::new(5));
/// assert_eq!(range.len(), 2);
/// assert!(range.contains(CharOffset::new(4)));
/// assert!(!range.contains(CharOffset::new(5)));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[allow(
    clippy::exhaustive_structs,
    reason = "a range is always a start and an end, and both are public on purpose"
)]
pub struct TextRange {
    /// Offset of the first character.
    pub start: CharOffset,
    /// Offset after the last character.
    pub end: CharOffset,
}

impl TextRange {
    /// The range from `start` up to, and not including, `end`.
    pub const fn new(start: CharOffset, end: CharOffset) -> Self {
        Self { start, end }
    }

    /// The number of characters in the range (0 when `end` is not after
    /// `start`).
    pub const fn len(&self) -> usize {
        self.end.0.saturating_sub(self.start.0)
    }

    /// Whether the range holds no characters.
    pub const fn is_empty(&self) -> bool {
        self.end.0 <= self.start.0
    }

    /// Whether the character at `offset` is inside the range.
    pub const fn contains(&self, offset: CharOffset) -> bool {
        self.start.0 <= offset.0 && offset.0 < self.end.0
    }
}

/// A position in a book: a chapter and a character offset in that
/// chapter's plain text.
///
/// It does not depend on font size, margin or page size, so it survives a
/// new layout: capture it from a page with [`BookPosition::at_page`] before
/// changing the settings, then find the page that holds it in the new
/// layout with [`BookPosition::page_in`]. It is also what an EPUB CFI is
/// resolved to and made from.
///
/// Positions are ordered by chapter first and by offset second, which is
/// reading order.
///
/// # How positions are written in this crate
///
/// - A range inside one chapter is a [`TextRange`] (`range`), together with
///   the chapter's index where the chapter matters.
/// - A place that has both a chapter and an offset, and where the two move
///   together, is a `BookPosition`. Functions that take "where in the book"
///   take one `BookPosition`, not a chapter index and an offset side by side.
/// - A place that may have no target is an `Option<BookPosition>`.
/// - The `u32` and `u16` fields of a glyph are sizes, kept small on purpose,
///   and are the only exception.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub struct BookPosition {
    /// Index of the chapter in the book.
    pub chapter_index: usize,
    /// Character offset in the chapter's plain text.
    pub char_offset: CharOffset,
}

impl BookPosition {
    /// The position `char_offset` characters into chapter `chapter_index`.
    pub fn new(chapter_index: usize, char_offset: CharOffset) -> Self {
        Self {
            chapter_index,
            char_offset,
        }
    }

    /// The position of the first character of a laid-out page.
    pub fn at_page(pages: &[Page], page_index: usize) -> Option<Self> {
        pages.get(page_index).map(|page| Self {
            chapter_index: page.chapter_index,
            char_offset: page.char_start,
        })
    }

    /// The page holding this position in a (re-)layout, clamped to the
    /// chapter's first or last page when the offset falls outside it (for
    /// example when the book changed under a saved position).
    ///
    /// When an empty page and a page with text start at the same offset, the
    /// position is found on the page that holds the offset, and an empty page
    /// is found only by its index.
    pub fn page_in(&self, pages: &[Page]) -> Option<usize> {
        self.page_among(
            pages
                .iter()
                .map(|page| (page.chapter_index, page.char_start, page.char_end)),
        )
    }

    /// The index of the page that holds this position, given each page's
    /// chapter and character range in page order. Both [`BookPosition::page_in`]
    /// and the pagination cache search through this one function.
    ///
    /// Offsets before the first page of the chapter map to that page; offsets
    /// past its end map to its last page; a page with an empty range holds
    /// only the offset it starts at.
    pub(crate) fn page_among(
        &self,
        bounds: impl Iterator<Item = (usize, CharOffset, CharOffset)>,
    ) -> Option<usize> {
        let mut first = None;
        let mut last = None;
        for (i, (chapter_index, start, end)) in bounds.enumerate() {
            if chapter_index != self.chapter_index {
                continue;
            }
            if first.is_none() {
                first = Some(i);
            }
            last = Some(i);
            let offset = self.char_offset;
            if offset >= start && offset < end.max(start + 1) {
                return Some(i);
            }
            if offset < start {
                return Some(i);
            }
        }
        last.or(first)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::Page;

    fn page(chapter_index: usize, start: usize, end: usize) -> Page {
        let mut page = Page::new(100.0, 100.0);
        page.chapter_index = chapter_index;
        page.char_start = CharOffset::new(start);
        page.char_end = CharOffset::new(end);
        page
    }

    #[test]
    fn offsets_count_and_convert() {
        let a = CharOffset::new(10);
        assert_eq!((a + 5).get(), 15);
        assert_eq!(CharOffset::new(15).distance(a), 5);
        assert_eq!(a.distance(CharOffset::new(15)), 0);
        assert_eq!(a.saturating_sub(3), CharOffset::new(7));
        assert_eq!(a.saturating_sub(99), CharOffset::new(0));
        let mut b = CharOffset::new(1);
        b += 2;
        assert_eq!(b, CharOffset::new(3));
        assert_eq!(usize::from(b), 3);
        assert_eq!(CharOffset::from(4), CharOffset::new(4));
        assert_eq!(a.to_string(), "10");
        assert!(CharOffset::new(1) < CharOffset::new(2));
    }

    #[test]
    fn adding_and_measuring_offsets_never_panic() {
        let top = CharOffset::new(usize::MAX);
        assert_eq!(top + 1, top);
        let mut at = CharOffset::new(usize::MAX - 1);
        at += 5;
        assert_eq!(at, top);
        assert_eq!(CharOffset::new(3).distance(CharOffset::new(9)), 0);
        assert_eq!(top.distance(CharOffset::new(0)), usize::MAX);
        assert_eq!(
            Utf16Offset::new(usize::MAX) + 1,
            Utf16Offset::new(usize::MAX)
        );
    }

    #[test]
    fn positions_are_ordered_by_chapter_and_then_offset() {
        let at = |chapter, offset| BookPosition::new(chapter, CharOffset::new(offset));
        assert!(at(0, 99) < at(1, 0));
        assert!(at(1, 0) < at(1, 1));
        assert!(at(2, 0) > at(1, 500));
        assert_eq!(at(1, 4).cmp(&at(1, 4)), std::cmp::Ordering::Equal);
        let mut shuffled = vec![at(2, 0), at(0, 5), at(1, 9), at(0, 1)];
        shuffled.sort();
        assert_eq!(shuffled, vec![at(0, 1), at(0, 5), at(1, 9), at(2, 0)]);
    }

    #[test]
    fn a_text_range_counts_and_contains() {
        let range = TextRange::new(CharOffset::new(3), CharOffset::new(5));
        assert_eq!(range.len(), 2);
        assert!(!range.is_empty());
        assert!(range.contains(CharOffset::new(3)));
        assert!(range.contains(CharOffset::new(4)));
        assert!(!range.contains(CharOffset::new(5)));
        assert!(!range.contains(CharOffset::new(2)));
        let empty = TextRange::new(CharOffset::new(4), CharOffset::new(4));
        assert!(empty.is_empty());
        assert!(!empty.contains(CharOffset::new(4)));
        let backwards = TextRange::new(CharOffset::new(5), CharOffset::new(3));
        assert_eq!(backwards.len(), 0);
        assert!(backwards.is_empty());
        assert_eq!(TextRange::default().len(), 0);
    }

    #[test]
    fn utf16_offsets_behave_the_same_but_are_a_separate_type() {
        let a = Utf16Offset::new(7);
        assert_eq!((a + 1).get(), 8);
        assert_eq!(Utf16Offset::new(9).distance(a), 2);
        assert_eq!(a.saturating_sub(10), Utf16Offset::new(0));
        assert_eq!(a.to_string(), "7");
    }

    #[test]
    fn a_position_is_captured_from_a_page_and_found_again() {
        let pages = vec![page(0, 0, 10), page(0, 10, 20), page(1, 0, 5)];
        let position = BookPosition::at_page(&pages, 1).unwrap();
        assert_eq!(position, BookPosition::new(0, CharOffset::new(10)));
        assert_eq!(position.page_in(&pages), Some(1));
        // a re-layout with different page breaks
        let relaid = vec![page(0, 0, 14), page(0, 14, 20), page(1, 0, 5)];
        assert_eq!(position.page_in(&relaid), Some(0));
        assert_eq!(BookPosition::at_page(&pages, 9), None);
    }

    #[test]
    fn a_position_past_the_chapter_end_clamps_to_its_last_page() {
        let pages = vec![page(0, 0, 10), page(0, 10, 20)];
        let position = BookPosition::new(0, CharOffset::new(500));
        assert_eq!(position.page_in(&pages), Some(1));
        assert_eq!(
            BookPosition::new(3, CharOffset::new(0)).page_in(&pages),
            None
        );
    }
}
