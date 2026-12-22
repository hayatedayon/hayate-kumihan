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

/// A range of characters in one chapter: the chapter's index and a
/// [`TextRange`] in that chapter's plain text.
///
/// It is what a result that says "where in the book" holds when the place
/// is a stretch of text, such as a sentence to read aloud. Convert with
/// [`ChapterRange::range`] to pass the characters to a function that takes
/// a [`TextRange`], for example `Page::rects_for_range`.
///
/// ```
/// use hayate_kumihan::{CharOffset, ChapterRange, TextRange};
///
/// let range = ChapterRange::new(2, TextRange::new(CharOffset::new(3), CharOffset::new(5)));
/// assert_eq!(range.chapter_index(), 2);
/// assert_eq!(range.len(), 2);
/// assert!(range.contains(range.start()));
/// assert!(!range.contains(range.end()));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ChapterRange {
    chapter_index: usize,
    range: TextRange,
}

impl ChapterRange {
    /// The characters `range` of chapter `chapter_index`. Like
    /// [`TextRange::new`] it takes a `range` whose end is before its start
    /// as it is: the range then holds no characters.
    pub const fn new(chapter_index: usize, range: TextRange) -> Self {
        Self {
            chapter_index,
            range,
        }
    }

    /// Index of the chapter in the book.
    pub const fn chapter_index(&self) -> usize {
        self.chapter_index
    }

    /// The characters of the range, counted in the chapter's plain text.
    pub const fn range(&self) -> TextRange {
        self.range
    }

    /// The position of the first character.
    pub const fn start(&self) -> BookPosition {
        BookPosition {
            chapter_index: self.chapter_index,
            char_offset: self.range.start,
        }
    }

    /// The position after the last character.
    pub const fn end(&self) -> BookPosition {
        BookPosition {
            chapter_index: self.chapter_index,
            char_offset: self.range.end,
        }
    }

    /// The number of characters in the range.
    pub const fn len(&self) -> usize {
        self.range.len()
    }

    /// Whether the range holds no characters.
    pub const fn is_empty(&self) -> bool {
        self.range.is_empty()
    }

    /// Whether the character at `position` is inside the range (the range
    /// is half open, so an empty range holds nothing).
    pub fn contains(&self, position: BookPosition) -> bool {
        position.chapter_index == self.chapter_index && self.range.contains(position.char_offset)
    }

    /// Whether the two ranges are in the same chapter and share a character.
    pub fn intersects(&self, other: ChapterRange) -> bool {
        self.chapter_index == other.chapter_index
            && !self.is_empty()
            && !other.is_empty()
            && self.range.start.0 < other.range.end.0
            && other.range.start.0 < self.range.end.0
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
    /// A page with text holds the offsets of its range, and an offset between
    /// two pages with text belongs to the later one. A page with no text (an
    /// image, a rule, a blank page; see [`Page::has_text`]) has an empty range
    /// and holds only the offset it sits at. When a page with text starts at
    /// that same offset, the position is found on the page with text, and the
    /// page without text is found only by its index.
    pub fn page_in(&self, pages: &[Page]) -> Option<usize> {
        self.page_among(pages.iter().map(|page| PageBounds {
            chapter_index: page.chapter_index,
            start: page.char_start,
            end: page.char_end,
            has_text: page.char_start < page.char_end || page.has_text(),
        }))
    }

    /// The index of the page that holds this position, given each page's
    /// bounds in page order. Both [`BookPosition::page_in`] and the pagination
    /// cache search through this one function.
    ///
    /// Offsets before the first page with text map to it, and offsets past
    /// the end of the chapter map to its last page with text. The page without
    /// text that sits at the offset wins only when no page with text starts
    /// there or earlier. A chapter without any text maps to the page without
    /// text at the offset, else to its last page.
    pub(crate) fn page_among(&self, bounds: impl Iterator<Item = PageBounds>) -> Option<usize> {
        let offset = self.char_offset;
        let mut first = None;
        let mut last = None;
        let mut last_with_text = None;
        let mut sitting_here = None;
        for (i, page) in bounds.enumerate() {
            if page.chapter_index != self.chapter_index {
                continue;
            }
            first.get_or_insert(i);
            last = Some(i);
            if !page.has_text {
                if offset == page.start {
                    sitting_here.get_or_insert(i);
                }
                continue;
            }
            last_with_text = Some(i);
            if offset >= page.start && offset < page.end.max(page.start + 1) {
                return Some(i);
            }
            if offset < page.start {
                return sitting_here.or(Some(i));
            }
        }
        sitting_here.or(last_with_text).or(last).or(first)
    }
}

/// What the search for the page of a position needs to know of one page.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PageBounds {
    pub(crate) chapter_index: usize,
    pub(crate) start: CharOffset,
    pub(crate) end: CharOffset,
    pub(crate) has_text: bool,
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
    fn a_chapter_range_names_its_chapter_and_is_half_open() {
        let at = |chapter, offset| BookPosition::new(chapter, CharOffset::new(offset));
        let range = ChapterRange::new(1, TextRange::new(CharOffset::new(3), CharOffset::new(5)));
        assert_eq!((range.start(), range.end()), (at(1, 3), at(1, 5)));
        assert_eq!(range.len(), 2);
        assert!(range.contains(at(1, 3)) && range.contains(at(1, 4)));
        assert!(!range.contains(at(1, 5)) && !range.contains(at(0, 4)));
        let empty = ChapterRange::new(1, TextRange::new(CharOffset::new(4), CharOffset::new(4)));
        assert!(empty.is_empty() && !empty.contains(at(1, 4)));
        let next = ChapterRange::new(1, TextRange::new(CharOffset::new(4), CharOffset::new(9)));
        assert!(range.intersects(next) && next.intersects(range));
        let touching = ChapterRange::new(1, TextRange::new(CharOffset::new(5), CharOffset::new(9)));
        assert!(!range.intersects(touching));
        assert!(!range.intersects(ChapterRange::new(2, next.range())));
        assert!(!range.intersects(empty));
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
