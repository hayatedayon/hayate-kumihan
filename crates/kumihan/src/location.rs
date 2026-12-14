//! Where something is in a book: the types for positions and offsets.

use crate::display::Page;
use std::fmt;
use std::ops::{Add, AddAssign, Sub};

/// A character offset in the plain text of one chapter, counted in Unicode
/// scalar values (what `str::chars` counts).
///
/// This is the unit the whole crate uses. Hayate Reader counts UTF-16 code
/// units instead; those are [`Utf16Offset`], and the two cannot be mixed up
/// because they are different types. `TextPositionMap` converts between them.
///
/// ```
/// use hayate_kumihan::CharOffset;
///
/// let offset = CharOffset::new(10);
/// assert_eq!(offset + 5, CharOffset::new(15));
/// assert_eq!(CharOffset::new(15) - offset, 5);
/// assert_eq!(usize::from(offset), 10);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[allow(
    clippy::exhaustive_structs,
    reason = "an offset is always one number, and the number is public on purpose"
)]
pub struct CharOffset(pub usize);

/// An offset counted in UTF-16 code units, as Hayate Reader counts the text
/// of a chapter. See [`CharOffset`] for the unit this crate uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[allow(
    clippy::exhaustive_structs,
    reason = "an offset is always one number, and the number is public on purpose"
)]
pub struct Utf16Offset(pub usize);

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

        impl Add<usize> for $name {
            type Output = $name;
            fn add(self, rhs: usize) -> $name {
                Self(self.0 + rhs)
            }
        }

        impl AddAssign<usize> for $name {
            fn add_assign(&mut self, rhs: usize) {
                self.0 += rhs;
            }
        }

        impl Sub<$name> for $name {
            type Output = usize;
            fn sub(self, rhs: $name) -> usize {
                self.0 - rhs.0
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
    pub fn page_in(&self, pages: &[Page]) -> Option<usize> {
        crate::page_for_offset(pages, self.chapter_index, self.char_offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::Page;

    fn page(chapter_index: usize, start: usize, end: usize) -> Page {
        let mut page = Page::new(100.0, 100.0);
        page.chapter_index = chapter_index;
        page.char_start = CharOffset(start);
        page.char_end = CharOffset(end);
        page
    }

    #[test]
    fn offsets_count_and_convert() {
        let a = CharOffset::new(10);
        assert_eq!((a + 5).get(), 15);
        assert_eq!(CharOffset(15) - a, 5);
        assert_eq!(a.saturating_sub(3), CharOffset(7));
        assert_eq!(a.saturating_sub(99), CharOffset(0));
        let mut b = CharOffset(1);
        b += 2;
        assert_eq!(b, CharOffset(3));
        assert_eq!(usize::from(b), 3);
        assert_eq!(CharOffset::from(4), CharOffset(4));
        assert_eq!(a.to_string(), "10");
        assert!(CharOffset(1) < CharOffset(2));
    }

    #[test]
    fn a_text_range_counts_and_contains() {
        let range = TextRange::new(CharOffset(3), CharOffset(5));
        assert_eq!(range.len(), 2);
        assert!(!range.is_empty());
        assert!(range.contains(CharOffset(3)));
        assert!(range.contains(CharOffset(4)));
        assert!(!range.contains(CharOffset(5)));
        assert!(!range.contains(CharOffset(2)));
        let empty = TextRange::new(CharOffset(4), CharOffset(4));
        assert!(empty.is_empty());
        assert!(!empty.contains(CharOffset(4)));
        let backwards = TextRange::new(CharOffset(5), CharOffset(3));
        assert_eq!(backwards.len(), 0);
        assert!(backwards.is_empty());
        assert_eq!(TextRange::default().len(), 0);
    }

    #[test]
    fn utf16_offsets_behave_the_same_but_are_a_separate_type() {
        let a = Utf16Offset::new(7);
        assert_eq!((a + 1).get(), 8);
        assert_eq!(Utf16Offset(9) - a, 2);
        assert_eq!(a.saturating_sub(10), Utf16Offset(0));
        assert_eq!(a.to_string(), "7");
    }

    #[test]
    fn a_position_is_captured_from_a_page_and_found_again() {
        let pages = vec![page(0, 0, 10), page(0, 10, 20), page(1, 0, 5)];
        let position = BookPosition::at_page(&pages, 1).unwrap();
        assert_eq!(position, BookPosition::new(0, CharOffset(10)));
        assert_eq!(position.page_in(&pages), Some(1));
        // a re-layout with different page breaks
        let relaid = vec![page(0, 0, 14), page(0, 14, 20), page(1, 0, 5)];
        assert_eq!(position.page_in(&relaid), Some(0));
        assert_eq!(BookPosition::at_page(&pages, 9), None);
    }

    #[test]
    fn a_position_past_the_chapter_end_clamps_to_its_last_page() {
        let pages = vec![page(0, 0, 10), page(0, 10, 20)];
        let position = BookPosition::new(0, CharOffset(500));
        assert_eq!(position.page_in(&pages), Some(1));
        assert_eq!(BookPosition::new(3, CharOffset(0)).page_in(&pages), None);
    }
}
