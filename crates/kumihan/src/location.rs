//! Where something is in a book: the types for positions and offsets.

use crate::book::Book;
use crate::display::Page;
use crate::search::UnreadChapter;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::ops::{Add, AddAssign};

/// A character offset in the plain text of one chapter, counted in Unicode
/// scalar values (what `str::chars` counts).
///
/// This is the unit the whole crate uses. A host that counts UTF-16 code
/// units, as web pages do, converts at its own edge.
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
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CharOffset(usize);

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

/// A range of characters in the plain text of one chapter: [`start`](Self::start)
/// is the first character and [`end`](Self::end) is the offset after the last
/// one, so the range holds `end - start` characters.
///
/// `start` is never after `end`: [`TextRange::new`] puts the two offsets in
/// order, so a selection dragged backwards can be passed as it is. A range with
/// `start == end` is empty.
///
/// ```
/// use hayate_kumihan::{CharOffset, TextRange};
///
/// let range = TextRange::new(CharOffset::new(5), CharOffset::new(3));
/// assert_eq!(range.start(), CharOffset::new(3));
/// assert_eq!(range.len(), 2);
/// assert!(range.contains(CharOffset::new(4)));
/// assert!(!range.contains(CharOffset::new(5)));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(from = "crate::serde_shapes::TextRangeShape")
)]
pub struct TextRange {
    start: CharOffset,
    end: CharOffset,
}

impl TextRange {
    /// The characters between `a` and `b`, given in either order.
    pub const fn new(a: CharOffset, b: CharOffset) -> Self {
        if a.0 <= b.0 {
            Self { start: a, end: b }
        } else {
            Self { start: b, end: a }
        }
    }

    /// The empty range at `at`.
    pub const fn empty_at(at: CharOffset) -> Self {
        Self { start: at, end: at }
    }

    /// Offset of the first character.
    pub const fn start(&self) -> CharOffset {
        self.start
    }

    /// Offset after the last character.
    pub const fn end(&self) -> CharOffset {
        self.end
    }

    /// The number of characters in the range.
    pub const fn len(&self) -> usize {
        self.end.0 - self.start.0
    }

    /// Whether the range holds no characters.
    pub const fn is_empty(&self) -> bool {
        self.end.0 == self.start.0
    }

    /// Whether the character at `offset` is inside the range.
    pub const fn contains(&self, offset: CharOffset) -> bool {
        self.start.0 <= offset.0 && offset.0 < self.end.0
    }

    /// Whether the two ranges share a character.
    pub const fn intersects(&self, other: TextRange) -> bool {
        !self.is_empty()
            && !other.is_empty()
            && self.start.0 < other.end.0
            && other.start.0 < self.end.0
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
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(
        from = "crate::serde_shapes::ChapterRangeShape",
        into = "crate::serde_shapes::ChapterRangeShape"
    )
)]
pub struct ChapterRange {
    chapter_index: usize,
    range: TextRange,
}

impl ChapterRange {
    /// The chapter index of a page that was laid out without a book to keep,
    /// by [`Engine::layout_html`](crate::Engine::layout_html) or
    /// [`Engine::layout_text`](crate::Engine::layout_text). No book has a
    /// chapter with this index, so the calls of a [`Book`](crate::Book) find
    /// nothing at it, and a highlight of an open book never lands on such a page.
    /// It is a mark and not a number to count from: adding to it overflows.
    pub const DETACHED: usize = usize::MAX;

    /// The characters `range` of chapter `chapter_index`.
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
            object_index: None,
        }
    }

    /// The position after the last character.
    pub const fn end(&self) -> BookPosition {
        BookPosition {
            chapter_index: self.chapter_index,
            char_offset: self.range.end,
            object_index: None,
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
        self.chapter_index == other.chapter_index && self.range.intersects(other.range)
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static CHAPTER_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Count a reading of a chapter, for tests that hold the number of them down.
#[cfg(test)]
pub(crate) fn count_chapter_read() {
    CHAPTER_READS.with(|reads| reads.set(reads.get() + 1));
}

/// A stretch of a book from one position to another, which may run over
/// several chapters: a selection or a marker.
///
/// [`start`](Self::start) is never after [`end`](Self::end):
/// [`BookRange::new`] puts the two positions in order. The end is the position
/// after the last character.
///
/// ```
/// use hayate_kumihan::{BookPosition, BookRange, CharOffset};
///
/// let at = |chapter, offset| BookPosition::new(chapter, CharOffset::new(offset));
/// let range = BookRange::new(at(2, 1), at(0, 4));
/// assert_eq!((range.start(), range.end()), (at(0, 4), at(2, 1)));
/// assert!(!range.is_empty());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(from = "crate::serde_shapes::BookRangeShape")
)]
pub struct BookRange {
    start: BookPosition,
    end: BookPosition,
}

impl BookRange {
    /// The stretch between `a` and `b`, given in either order. A range is a
    /// stretch of text, so the object index of either position is dropped
    /// ([`BookPosition::text`]).
    pub fn new(a: BookPosition, b: BookPosition) -> Self {
        let (a, b) = (a.text(), b.text());
        Self {
            start: a.min(b),
            end: a.max(b),
        }
    }

    /// The position of the first character.
    pub const fn start(&self) -> BookPosition {
        self.start
    }

    /// The position after the last character.
    pub const fn end(&self) -> BookPosition {
        self.end
    }

    /// Whether the two ends are the same position.
    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }

    /// The part of the range inside each chapter, in chapter order.
    ///
    /// The first chapter runs from the start offset to its end, a chapter in
    /// the middle is whole, and the last chapter runs up to the end offset. A
    /// chapter missing from `book` is skipped, and so is a chapter where the
    /// range holds no characters.
    ///
    /// A range inside one chapter is given back as it is, without reading the
    /// chapter. A range that crosses chapters reads every chapter but the
    /// last to learn its length; a start past the end of its chapter stops at
    /// that end, while the last end offset is kept as written.
    ///
    /// # Errors
    ///
    /// When reading a chapter whose length is needed fails in a way that may
    /// succeed if tried again ([`ErrorKind::Io`](crate::ErrorKind::Io));
    /// [`Error::chapter_index`](crate::Error::chapter_index) says which. A
    /// chapter that is broken gets no range and is listed in
    /// [`ChapterRanges::unread`].
    pub fn chapter_ranges(&self, book: &Book) -> crate::Result<ChapterRanges> {
        crate::book::guard(|| {
            let (start, end) = (self.start, self.end);
            let last = end.chapter_index.min(book.chapters.len().saturating_sub(1));
            let mut out = Vec::new();
            let mut unread = Vec::new();
            for chapter_index in start.chapter_index..=last {
                if chapter_index >= book.chapters.len() {
                    continue;
                }
                let from = if chapter_index == start.chapter_index {
                    start.char_offset
                } else {
                    CharOffset::new(0)
                };
                let (from, to) = if chapter_index == end.chapter_index {
                    (from, end.char_offset)
                } else {
                    #[cfg(test)]
                    count_chapter_read();
                    let length =
                        CharOffset::new(book.chapter_chars_or_note(chapter_index, &mut unread)?);
                    (from.min(length), length)
                };
                if from < to {
                    out.push(ChapterRange::new(chapter_index, TextRange::new(from, to)));
                }
            }
            Ok(ChapterRanges {
                ranges: out,
                unread,
            })
        })
    }
}

/// What [`BookRange::chapter_ranges`] found.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct ChapterRanges {
    /// The part of the range inside each chapter, in chapter order.
    pub ranges: Vec<ChapterRange>,
    /// The chapters that could not be read, in reading order. They have no
    /// range.
    pub unread: Vec<UnreadChapter>,
}

impl From<BookPosition> for BookRange {
    /// The empty range at `position`, without its object index.
    fn from(position: BookPosition) -> Self {
        let position = position.text();
        Self {
            start: position,
            end: position,
        }
    }
}

impl From<ChapterRange> for BookRange {
    fn from(range: ChapterRange) -> Self {
        Self {
            start: range.start(),
            end: range.end(),
        }
    }
}

/// The version of the shape of the values that carry no number of their own,
/// when they are written with the `serde` feature: [`BookPosition`],
/// [`CharOffset`], [`Color`](crate::Color) and
/// [`Rect`](crate::display::Rect), and the enums of the settings written on
/// their own ([`WritingMode`](crate::WritingMode),
/// [`PageSide`](crate::PageSide), [`NonLinear`](crate::NonLinear),
/// [`Hyphenation`](crate::Hyphenation),
/// [`GenericFamily`](crate::GenericFamily) and
/// [`ColorScheme`](crate::ColorScheme)). It is raised when one of those shapes
/// changes. The shapes may change between versions of the library, and what an
/// older version saved can still be read by a newer one: where a value cannot
/// be read as it is, the version that changes the shape also gives a way to
/// convert it. Version 2 added `object_index` to [`BookPosition`]; what
/// version 1 wrote in a self-describing format such as JSON is read as it is
/// (see [`BookPosition`] for the other formats). Settings as a whole have
/// their own number,
/// [`LayoutSettings::FORMAT`](crate::LayoutSettings::FORMAT).
///
/// The same number covers [`TextRange`], [`ChapterRange`], [`BookRange`],
/// [`Highlight`](crate::Highlight) and
/// [`SearchOptions`](crate::SearchOptions), which are written and read back.
/// The facts of a book ([`BookInfo`](crate::BookInfo)) have their own number,
/// [`BOOK_INFO_FORMAT`](crate::BOOK_INFO_FORMAT). The results that calls give
/// (search hits, notes, progress, the accessibility tree and the like) are
/// only written, under the names of their fields or of the methods that read
/// them; fields may be added to them.
///
/// Reading a value back checks its shape only, and positions past the end of a
/// book are taken as such by the calls they are given to. How deep the input
/// may be nested is for the reader of the format to limit (`serde_json` stops
/// at 128 levels).
///
/// These values are small and often many, so an application that saves them by
/// themselves keeps this number next to them, and checks it when it reads them
/// back:
///
/// ```
/// use hayate_kumihan::{BookPosition, CharOffset, VALUE_FORMAT};
///
/// let position = BookPosition::new(3, CharOffset::new(123));
/// # #[cfg(feature = "serde")] {
/// let saved = serde_json::json!({ "format": VALUE_FORMAT, "position": position });
///
/// assert_eq!(saved["format"], VALUE_FORMAT);
/// let read: BookPosition = serde_json::from_value(saved["position"].clone()).unwrap();
/// assert_eq!(read, position);
/// # }
/// # let _ = (position, VALUE_FORMAT);
/// ```
pub const VALUE_FORMAT: u32 = 2;

/// A position in a book: a chapter, a character offset in that chapter's
/// plain text, and, for a picture or another object that has no characters,
/// which object at that offset.
///
/// It does not depend on font size, margin or page size, so it survives a
/// new layout: capture it from a page with [`BookPosition::at_page`] before
/// changing the settings, then find the page that holds it in the new
/// layout with [`BookPosition::page_in`]. It is also what an EPUB CFI is
/// resolved to and made from.
///
/// Positions are ordered by chapter first, by offset second and by
/// [`object_index`](Self::object_index) third, which is reading order: the
/// objects at an offset come before the text there. So a position with an
/// object index is not equal to the text position at the same offset; compare
/// [`text`](Self::text) of both when only the place in the text matters.
///
/// # Saving positions
///
/// With the `serde` feature a position is written as
/// `{"chapter":3,"offset":123}`, with `"object":0` added when there is an
/// object index, and [`VALUE_FORMAT`](crate::VALUE_FORMAT) tells the version
/// of that shape. A format that is not human readable (`is_human_readable`
/// is false) always holds all three, so that it can be read by the order of
/// the fields; a human readable one leaves `object` out when there is no
/// object index, so a table such as CSV needs a column of its own for the
/// text position and one for the index. A position that version 0.1 saved in
/// a format that is not human readable cannot be read as a `BookPosition`:
/// read it into a struct of your own that holds the two numbers, and make the
/// position with [`BookPosition::new`]. An older version that reads a position
/// with an object index from JSON drops the index. The offset counts characters of the text as
/// this library reads it, so the same number may point at another character
/// after the way of reading a book changes. For a bookmark or a note that is
/// kept for a long time, save an EPUB CFI
/// ([`Book::cfi_for_position`](crate::Book::cfi_for_position)) instead.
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize))]
#[non_exhaustive]
pub struct BookPosition {
    /// Index of the chapter in the book.
    #[cfg_attr(feature = "serde", serde(rename = "chapter"))]
    pub chapter_index: usize,
    /// Character offset in the chapter's plain text.
    #[cfg_attr(feature = "serde", serde(rename = "offset"))]
    pub char_offset: CharOffset,
    /// `None` for the text at [`char_offset`](Self::char_offset).
    /// `Some(k)` for the k-th object at that offset, counted from 0 in the
    /// order of the chapter's markup: a picture (`img`, `image`, `svg`), a
    /// rule (`hr`) or embedded content (`video`, `audio`, `object`, `embed`,
    /// `iframe`, `canvas`), whether it is shown or not.
    #[cfg_attr(feature = "serde", serde(rename = "object", default))]
    pub object_index: Option<u32>,
}

/// Whether the target named by a link, an entry of the contents or a clip was
/// found. See [`AnchoredPosition`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize),
    serde(rename_all = "kebab-case")
)]
pub enum AnchorMatch {
    /// The target was found. A target without `#` is the start of its chapter,
    /// and found.
    Matched,
    /// The chapter was read and has no element with the `id` after `#`.
    MissingId,
    /// The chapter is broken, so its `id`s cannot be told. Reading it again
    /// gives the same answer.
    UnreadableChapter,
}

impl AnchorMatch {
    /// Whether the target was found.
    pub fn is_matched(self) -> bool {
        self == Self::Matched
    }
}

/// Where an entry of the contents or a link leads, and whether its target was
/// found. See [`Book::position_for_href`](crate::Book::position_for_href).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct AnchoredPosition {
    /// The place. Unless [`anchor`](AnchoredPosition::anchor) is
    /// [`AnchorMatch::Matched`] it is only the start of the chapter.
    pub position: BookPosition,
    /// Whether the target was found, and if not, why.
    pub anchor: AnchorMatch,
}

impl AnchoredPosition {
    /// 章 `chapter` の中の `#` の後ろ `fragment` の行き先。`fragment` が無いか空なら章の初め。
    /// `anchors` は章の `id` の表で、`None` は読めない章。
    pub(crate) fn in_chapter(
        chapter: usize,
        anchors: Option<&std::collections::HashMap<String, usize>>,
        fragment: Option<&str>,
    ) -> Self {
        let (offset, anchor) = match fragment.filter(|fragment| !fragment.is_empty()) {
            None => (0, AnchorMatch::Matched),
            Some(fragment) => match anchors.map(|anchors| anchors.get(fragment)) {
                Some(Some(&offset)) => (offset, AnchorMatch::Matched),
                Some(None) => (0, AnchorMatch::MissingId),
                None => (0, AnchorMatch::UnreadableChapter),
            },
        };
        Self {
            position: BookPosition::new(chapter, CharOffset::new(offset)),
            anchor,
        }
    }
}

impl Ord for BookPosition {
    fn cmp(&self, other: &Self) -> Ordering {
        let text = |p: &Self| (p.chapter_index, p.char_offset);
        text(self)
            .cmp(&text(other))
            .then_with(|| match (self.object_index, other.object_index) {
                (Some(a), Some(b)) => a.cmp(&b),
                // The objects at an offset come before its text.
                (a, b) => a.is_none().cmp(&b.is_none()),
            })
    }
}

impl PartialOrd for BookPosition {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for BookPosition {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        // A format that is not human readable may read the fields by their order.
        let write_object = self.object_index.is_some() || !serializer.is_human_readable();
        let fields = 2 + usize::from(write_object);
        let mut out = serializer.serialize_struct("BookPosition", fields)?;
        out.serialize_field("chapter", &self.chapter_index)?;
        out.serialize_field("offset", &self.char_offset)?;
        if write_object {
            out.serialize_field("object", &self.object_index)?;
        } else {
            out.skip_field("object")?;
        }
        out.end()
    }
}

impl BookPosition {
    /// Whether this is a position on a page that was laid out without a book to
    /// keep: its chapter index is [`ChapterRange::DETACHED`].
    pub const fn is_detached(&self) -> bool {
        self.chapter_index == ChapterRange::DETACHED
    }

    /// The position `char_offset` characters into chapter `chapter_index`.
    pub fn new(chapter_index: usize, char_offset: CharOffset) -> Self {
        Self {
            chapter_index,
            char_offset,
            object_index: None,
        }
    }

    /// The position of the `index`-th object at this offset
    /// ([`object_index`](Self::object_index)).
    pub const fn with_object(self, index: u32) -> Self {
        Self {
            object_index: Some(index),
            ..self
        }
    }

    /// The same place in the text, without the object index.
    pub const fn text(self) -> Self {
        Self {
            object_index: None,
            ..self
        }
    }

    /// The position of the first character of a laid-out page.
    pub fn at_page(pages: &[Page], page_index: usize) -> Option<Self> {
        pages.get(page_index).map(|page| Self {
            chapter_index: page.chapter_index,
            char_offset: page.char_start,
            object_index: None,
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
    ///
    /// The rows of a table that are set at its start or end although they are
    /// written elsewhere (`thead`, `tfoot`) are outside the ranges of the
    /// pages; an offset in their text belongs to the page that shows them. To
    /// save the place being read on a page, use
    /// [`Page::resume_position`](crate::Page::resume_position).
    pub fn page_in(&self, pages: &[Page]) -> Option<usize> {
        self.moved_page_in(pages)
            .or_else(|| self.page_among(pages.iter().map(PageBounds::of)))
    }

    /// 位置の字を、書いた順と違う所へ移して置いたページ（[`MovedText`]）。
    pub(crate) fn moved_page_in(&self, pages: &[Page]) -> Option<usize> {
        pages.iter().position(|page| {
            page.chapter_index == self.chapter_index && page.holds_moved(self.char_offset)
        })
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

/// 書いた順と違う所へ移して置いた字（表の先頭へ移した `thead`、末尾へ移した `tfoot` の行）の
/// 範囲と、その字を置いたページ。ページの字の範囲には含めないので、位置からページを引くときは
/// ページの境より先に見る。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MovedText {
    pub(crate) page: usize,
    pub(crate) start: CharOffset,
    pub(crate) end: CharOffset,
}

/// 移した字を、章ごとに始まりの順の重ならない範囲にする。同じ字を 2 ページ以上が持つときは、
/// 前のページに付ける。位置からの引き当て（[`moved_page`]）とページ割りの控えは、この並びを使う。
/// `chapter_of` はページの番号の章。同じ章のページは続いて並ぶ。
pub(crate) fn settle_moved(
    mut moved: Vec<MovedText>,
    chapter_of: impl Fn(usize) -> usize,
) -> Vec<MovedText> {
    if moved.is_empty() {
        return moved;
    }
    moved.sort_by_key(|m| m.page);
    let mut settled = Vec::with_capacity(moved.len());
    for chapter in moved.chunk_by(|a, b| chapter_of(a.page) == chapter_of(b.page)) {
        // 始まりから、終わりとページを引く。
        let mut spans: BTreeMap<CharOffset, (CharOffset, usize)> = BTreeMap::new();
        for m in chapter {
            let mut at = spans
                .range(..=m.start)
                .next_back()
                .map_or(m.start, |(_, &(end, _))| m.start.max(end));
            while at < m.end {
                let next = spans.range(at..).next().map(|(&s, &(e, _))| (s, e));
                let Some((start, end)) = next.filter(|&(start, _)| start < m.end) else {
                    spans.insert(at, (m.end, m.page));
                    break;
                };
                if at < start {
                    spans.insert(at, (start, m.page));
                }
                at = end.max(at);
            }
        }
        settled.extend(spans.into_iter().map(|(start, (end, page))| MovedText {
            page,
            start,
            end,
        }));
    }
    settled
}

/// `pages`（1 つの章のページの番号）に移して置いた字の中で、`offset` を持つページ。`moved` は
/// [`settle_moved`] の並び。
pub(crate) fn moved_page(
    moved: &[MovedText],
    pages: std::ops::Range<usize>,
    offset: CharOffset,
) -> Option<usize> {
    if moved.is_empty() {
        return None;
    }
    let from = moved.partition_point(|m| {
        count_moved_work();
        m.page < pages.start
    });
    let chapter = &moved[from..];
    let chapter = &chapter[..chapter.partition_point(|m| {
        count_moved_work();
        m.page < pages.end
    })];
    let after = chapter.partition_point(|m| {
        count_moved_work();
        m.start <= offset
    });
    chapter[..after]
        .last()
        .filter(|m| offset < m.end)
        .map(|m| m.page)
}

/// 移した字の範囲と比べた回数。手間が範囲の数の 2 乗にならないことを、時間でなく回数で確かめる。
pub(crate) fn count_moved_work() {
    #[cfg(test)]
    MOVED_WORK.with(|work| work.set(work.get() + 1));
}

#[cfg(test)]
thread_local! {
    pub(crate) static MOVED_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// ページに戻る位置。章の中の文字の位置と、同じ文字の位置にある字の無い物の番号。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ResumePoint {
    pub(crate) offset: CharOffset,
    /// 字の無い物の番号。今の引き当ては物を区別しないので、いつも `None`。
    pub(crate) object: Option<u32>,
}

/// ページ `index`（始まりは `start`）の、`resume_points` の一覧から引いた位置。
pub(crate) fn resume_point(
    points: &[(usize, Option<ResumePoint>)],
    index: usize,
    start: CharOffset,
) -> Option<ResumePoint> {
    points
        .binary_search_by_key(&index, |&(page, _)| page)
        .map_or(
            Some(ResumePoint {
                offset: start,
                object: None,
            }),
            |i| points[i].1,
        )
}

/// ページの位置を引き直すと同じページに戻る位置が、そのページの始まりと違うページの一覧。ページの
/// 番号の順で、`None` はどの位置でも戻れないページ。引き方は [`moved_page`] と
/// [`BookPosition::page_among`] に合わせる。`moved` は [`settle_moved`] の並び。
pub(crate) fn resume_points(
    pages: &[PageBounds],
    moved: &[MovedText],
) -> Vec<(usize, Option<ResumePoint>)> {
    // 移した字のあるページの、最初の字。
    let mut firsts: Vec<(usize, CharOffset)> = moved.iter().map(|m| (m.page, m.start)).collect();
    firsts.sort_unstable();
    firsts.dedup_by_key(|&mut (page, _)| page);
    let mut points = Vec::new();
    let mut base = 0;
    for chapter in pages.chunk_by(|a, b| a.chapter_index == b.chapter_index) {
        let range = base..base + chapter.len();
        base = range.end;
        // 後ろの、字のあるページの始まりのうち、最初のもの。
        let mut next_text = vec![None; chapter.len()];
        let mut next = None;
        for (at, page) in next_text.iter_mut().zip(chapter).rev() {
            *at = next;
            if page.has_text {
                next = Some(page.start);
            }
        }
        // 前の字のあるページが引き受ける位置の終わりと、前の字の無いページの位置。
        let mut taken = CharOffset::new(0);
        let mut blank = None;
        for ((index, page), next) in range.clone().zip(chapter).zip(next_text) {
            let moved_first = firsts
                .binary_search_by_key(&index, |&(page, _)| page)
                .ok()
                .map(|i| firsts[i].1);
            let offset = if page.start < page.end {
                // 前のページと重なる所は避ける。
                page.start
                    .max(taken)
                    .min(CharOffset::new(page.end.get() - 1))
            } else {
                moved_first.filter(|_| page.has_text).unwrap_or(page.start)
            };
            let found = match moved_page(moved, range.clone(), offset) {
                Some(found) => found == index,
                None => {
                    offset >= taken
                        && if page.start < page.end {
                            true
                        } else {
                            offset == page.start
                                && (page.has_text
                                    || (blank != Some(offset) && next.is_none_or(|s| s > offset)))
                        }
                }
            };
            let point = found.then_some(offset);
            if point != Some(page.start) {
                points.push((
                    index,
                    point.map(|offset| ResumePoint {
                        offset,
                        object: None,
                    }),
                ));
            }
            if page.has_text {
                let end = page.end.max(CharOffset::new(page.start.get() + 1));
                taken = taken.max(end);
            } else {
                blank = Some(page.start);
            }
        }
    }
    points
}

/// What the search for the page of a position needs to know of one page.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PageBounds {
    pub(crate) chapter_index: usize,
    pub(crate) start: CharOffset,
    pub(crate) end: CharOffset,
    pub(crate) has_text: bool,
}

impl PageBounds {
    pub(crate) fn of(page: &Page) -> Self {
        PageBounds {
            chapter_index: page.chapter_index,
            start: page.char_start,
            end: page.char_end,
            has_text: page.char_start < page.char_end || page.has_text(),
        }
    }
}

/// What [`BookPosition::page_among`] answers for each of `positions`, given as
/// chapter and offset, with one pass over the pages. The pages may be in any
/// order.
pub(crate) fn pages_among(
    positions: &[(usize, CharOffset)],
    bounds: impl Iterator<Item = PageBounds>,
) -> Vec<Option<usize>> {
    let mut answers = vec![None; positions.len()];
    let mut waiting: BTreeSet<(usize, CharOffset, usize)> = positions
        .iter()
        .enumerate()
        .map(|(n, &(chapter, offset))| (chapter, offset, n))
        .collect();
    // The first page without text at a place, and for a chapter its last page
    // and its last page with text.
    let mut sitting: HashMap<(usize, CharOffset), usize> = HashMap::new();
    let mut last: HashMap<usize, (usize, Option<usize>)> = HashMap::new();
    for (i, page) in bounds.enumerate() {
        let chapter = page.chapter_index;
        let seen = last.entry(chapter).or_insert((i, None));
        seen.0 = i;
        if !page.has_text {
            sitting.entry((chapter, page.start)).or_insert(i);
            continue;
        }
        seen.1 = Some(i);
        // Every position still waiting that is before the end of this page is
        // on it, or before it.
        let end = page.end.max(page.start + 1);
        let before_end = (chapter, CharOffset::new(0), 0)..(chapter, end, 0);
        let found: Vec<_> = waiting.range(before_end).copied().collect();
        for key @ (_, offset, n) in found {
            waiting.remove(&key);
            answers[n] = if offset >= page.start {
                Some(i)
            } else {
                Some(sitting.get(&(chapter, offset)).copied().unwrap_or(i))
            };
        }
    }
    for (chapter, offset, n) in waiting {
        answers[n] = sitting
            .get(&(chapter, offset))
            .copied()
            .or_else(|| last.get(&chapter).map(|&(any, text)| text.unwrap_or(any)));
    }
    answers
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::Page;

    fn page(chapter_index: usize, start: usize, end: usize) -> Page {
        let mut page = Page::new((100.0, 100.0));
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
        assert_eq!(empty, TextRange::empty_at(CharOffset::new(4)));
        assert_eq!(TextRange::default().len(), 0);
    }

    #[test]
    fn a_range_is_the_same_whichever_end_is_given_first() {
        let offsets = [0, 1, 2, 7, usize::MAX];
        for a in offsets {
            for b in offsets {
                let (a, b) = (CharOffset::new(a), CharOffset::new(b));
                let range = TextRange::new(a, b);
                assert_eq!(range, TextRange::new(b, a));
                assert!(range.start() <= range.end());
                assert_eq!(range.len(), range.end().distance(range.start()));
                for chapter in [0, 1] {
                    let (p, q) = (BookPosition::new(chapter, a), BookPosition::new(1, b));
                    let range = BookRange::new(p, q);
                    assert_eq!(range, BookRange::new(q, p));
                    assert!(range.start() <= range.end());
                }
            }
        }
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
