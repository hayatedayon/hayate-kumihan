//! EPUB Canonical Fragment Identifiers (CFI).
//!
//! Converts between this core's position model (chapter index +
//! char offset in the chapter plain text, ruby readings excluded)
//! and standard `epubcfi(...)` strings, so bookmarks and markers
//! can be stored in the interoperable form other reading systems
//! understand.
//!
//! Generated CFIs address the spine item
//! (`/6/4[itemref id]!...`, with the spine step taken from the actual
//! package document), then walk the content document DOM: even
//! steps for element children, odd steps for text chunks, ID
//! assertions where elements carry `id`, and a terminating
//! character offset counted in UTF-16 code units as the CFI
//! specification requires. Range CFIs
//! (`epubcfi(parent,start,end)`) are supported for markers.
//!
//! [`Book::cfi_for_position`] and [`Book::resolve_cfi`] read the chapter
//! on every call. To convert many positions of one chapter, make one
//! [`ChapterCfi`] with [`Chapter::cfi`](crate::book::Chapter::cfi) and reuse it.
//!
//! CFIs are untrusted input like the book itself. Resolving one fails
//! with [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput) when
//! it is malformed or oversized, and with
//! [`ErrorKind::NotFound`](crate::ErrorKind::NotFound) when it names a
//! chapter or a place the book does not have.
//!
//! When the numeric path has drifted, a step with an `id` assertion is
//! taken from the element with that `id`, and a text assertion moves the
//! position to the matching text nearest to where the path leads. Text is
//! compared without white space, and a short assertion moves a position
//! only when it matches in one place. [`CfiMatch`] tells whether any of
//! this happened. Positions inside excluded text (ruby readings, head
//! matter) resolve to the nearest plain-text position.

use crate::control::{stop_if_cancelled, CancelToken};
use std::collections::HashMap;
use std::sync::Arc;

use crate::book::Book;
use crate::book::ChapterPart;
use crate::error::{Error, Result};
use crate::html::{
    heap_of, trace_origins, CharCursor, CountNode, CountOrder, CountTree, OriginKind,
    MAX_COUNT_BYTES,
};
use crate::location::{BookPosition, BookRange, ChapterRange, CharOffset, TextRange};

const MAX_CFI_BYTES: usize = 8192;
const MAX_CFI_STEPS: usize = 512;
const MAX_CFI_OFFSET: usize = 10_000_000;
/// The characters on each side of a position that the CFIs made by [`Book`]'s methods assert.
const STORED_CONTEXT_CHARS: usize = 16;

/// How closely a CFI names the place it was resolved to, from the closest to
/// the loosest. A caller that stores positions can keep a new CFI in place of
/// one that did not resolve [`Exact`](Self::Exact)ly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum CfiMatch {
    /// The path, and the text assertion if there is one, name the place as
    /// they are written.
    Exact,
    /// The path leads to the place only roughly: it points into text that the
    /// plain text leaves out, or past the end of a run of text, or the text
    /// assertion does not hold there, or an `id` it asserts does not hold and
    /// the place could not be found by it.
    Snapped,
    /// The numeric path has drifted, and the place was found by an `id` or by
    /// the text assertion.
    Relocated,
}

/// Where a CFI led, and how.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct CfiResolution<T> {
    /// The range the CFI names. A point CFI gives an empty range.
    pub range: T,
    /// The looser of the two ends' [`CfiMatch`].
    pub how: CfiMatch,
}

/// The CFIs of one chapter.
///
/// Holds where every character of the chapter plain text sits in the
/// chapter's element tree, so that any number of positions can be converted
/// after reading the chapter once. Make one with [`Chapter::cfi`](crate::book::Chapter::cfi). It
/// borrows the book, which keeps the chapters it has read, so making one again
/// is cheap: make it where it is needed rather than keeping it.
///
/// Making one has read the chapter, so asking which chapter it is for reads
/// nothing and returns no `Result`.
pub struct ChapterCfi<'a> {
    paths: ChapterPaths,
    book: &'a Book,
}

/// 1 つの章の、本文の位置と CFI の道の対応。どの章を指す CFI かを読むには本が別に要る。
struct ChapterPaths {
    chapter_index: usize,
    /// The two steps that name this chapter, in front of the `!`.
    head: [Component; 2],
    map: Arc<ChapterMap>,
    /// 絵を置くだけの、ライブラリが作った章。
    picture: bool,
}

impl std::fmt::Debug for ChapterCfi<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChapterCfi")
            .field("chapter_index", &self.paths.chapter_index)
            .finish_non_exhaustive()
    }
}

impl ChapterCfi<'_> {
    /// The chapter these CFIs are about.
    pub fn chapter_index(&self) -> usize {
        self.paths.chapter_index
    }

    /// The CFI of a position in this chapter. Offsets past the chapter end
    /// clamp to the end. `None` if no CFI leads back to the position, which
    /// can happen only in markup nested too deeply.
    ///
    /// The other functions here that write a CFI answer `None` in that same case
    /// (a place in a part of the chapter nested too deeply to be named) and fail
    /// in the same way.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Panicked`](crate::ErrorKind::Panicked) if the library
    /// panics on the chapter.
    ///
    /// The CFI is the numeric path alone. At a line break or a tab that counts
    /// as a space of the plain text, it ends in the parameter
    /// `[;vnd.hayate.ws=1]`, and so does the start of a range CFI there:
    /// `vnd.hayate.ws` says by which rule white space is counted, and `1` is the
    /// first one, where such a space counts as the page shows it. It tells the
    /// CFI from a bare path written when line breaks and tabs did not count.
    /// Other reading systems can ignore it: the number is the offset in front of
    /// the character in the document. For a position that is stored, use
    /// [`cfi_with_text`](Self::cfi_with_text).
    pub fn cfi_for(&self, offset: CharOffset) -> Result<Option<String>> {
        crate::book::guard(|| {
            Ok(self
                .paths
                .point(offset.get())
                .map(|point| format!("epubcfi({})", format_components(&point))))
        })
    }

    /// Like [`cfi_for`](Self::cfi_for), with a text assertion: up to
    /// `context_chars` characters (64 at most) on each side of the position,
    /// so that the position can be found again when the numeric path has
    /// drifted. A position that is not inside a run of text gets no assertion.
    ///
    /// The characters are those of the document, with each run of white space as one
    /// space. Characters that the chapter plain text does not have, such as the reading in
    /// an `rt`, are left out, which differs from the specification; a reading system that
    /// does not find the asserted text in its document should ignore it.
    pub fn cfi_with_text(
        &self,
        offset: CharOffset,
        context_chars: usize,
    ) -> Result<Option<String>> {
        crate::book::guard(|| Ok(self.paths.cfi_with_text(offset, context_chars)))
    }

    /// The range CFI of a range in this chapter. A range that starts inside a
    /// formula starts at the formula. For a range that is stored, use
    /// [`cfi_for_range_with_text`](Self::cfi_for_range_with_text).
    pub fn cfi_for_range(&self, range: TextRange) -> Result<Option<String>> {
        crate::book::guard(|| {
            let ends = self.paths.ends(range.start().get(), range.end().get());
            Ok(ends.map(|(start, end)| format_range(&start, &end)))
        })
    }

    /// Like [`cfi_for_range`](Self::cfi_for_range), with a text assertion at
    /// both ends as [`cfi_with_text`](Self::cfi_with_text) writes it.
    pub fn cfi_for_range_with_text(
        &self,
        range: TextRange,
        context_chars: usize,
    ) -> Result<Option<String>> {
        crate::book::guard(|| Ok(self.paths.cfi_for_range_with_text(range, context_chars)))
    }

    /// The position a CFI names in this chapter. A range CFI gives its start.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput) if the CFI
    /// is malformed or oversized;
    /// [`ErrorKind::NotFound`](crate::ErrorKind::NotFound) if it names another
    /// chapter, or a place this chapter does not have.
    pub fn resolve(&self, cfi: &str) -> Result<CharOffset> {
        crate::book::guard(|| {
            let (start, _) = parse(cfi)?;
            Ok(self.end(&start, true)?.0)
        })
    }

    /// The range a range CFI names in this chapter. A point CFI gives an
    /// empty range at that point. Fails as [`resolve`](Self::resolve) does,
    /// for either end.
    pub fn resolve_range(&self, cfi: &str) -> Result<TextRange> {
        crate::book::guard(|| Ok(self.resolve_detailed(cfi)?.range))
    }

    /// Like [`resolve_range`](Self::resolve_range), and also tells how closely
    /// the CFI named the range.
    pub fn resolve_detailed(&self, cfi: &str) -> Result<CfiResolution<TextRange>> {
        crate::book::guard(|| {
            let (start, end) = parse(cfi)?;
            let (start, mut how) = self.end(&start, true)?;
            let end = match &end {
                Some(end) => {
                    let (end, end_how) = self.end(end, false)?;
                    how = how.max(end_how);
                    end
                }
                None => start,
            };
            Ok(CfiResolution {
                range: TextRange::new(start, end),
                how,
            })
        })
    }

    /// Where one end of a CFI leads.
    fn end(&self, target: &Target, starts: bool) -> Result<(CharOffset, CfiMatch)> {
        // 章を指す名前は、CFI を解くときにだけ本の章の列から探す。
        let (chapter_index, chapter_how) = chapter_of(
            spine_step(self.book),
            spine_entries(self.book),
            None,
            target,
        )?;
        if chapter_index != self.paths.chapter_index {
            return Err(Error::not_found("the CFI names another chapter"));
        }
        self.paths.locate(target, chapter_how, starts)
    }
}

impl ChapterPaths {
    fn build(book: &Book, chapter_index: usize) -> Result<Self> {
        Self::try_build(book, chapter_index)?
            .ok_or_else(|| Error::limit_exceeded("chapter size for CFIs"))
    }

    /// [`ChapterPaths::build`] と同じ。CFI には大きすぎる章は `None`。
    fn try_build(book: &Book, chapter_index: usize) -> Result<Option<Self>> {
        let chapter = book
            .chapter(chapter_index)
            .ok_or_else(|| Error::invalid_input("the book has no such chapter"))?;
        // 番号の付いた章があれば、本に番号は付いている。ほかの章を見るのは、この章の番号が 0 の
        // ときだけでよい。
        let spine_index = match chapter.spine_index() {
            0 if is_unnumbered(book) => chapter_index,
            number => number,
        };
        let head = [
            Component::Step {
                index: spine_step(book),
                assertion: None,
            },
            Component::Step {
                index: (spine_index + 1) * 2,
                assertion: chapter.itemref_id().map(str::to_string),
            },
        ];
        // 読めない章は、覚えを引く前にエラーにする。
        let xhtml = chapter.shared_xhtml()?;
        if xhtml.len() > max_count_bytes() {
            return Ok(None);
        }
        let map = book.chapter_cache().map(chapter_index, |text| {
            #[cfg(test)]
            crate::location::count_chapter_read();
            Ok(ChapterMap::build(
                &book.chapters[chapter_index],
                xhtml,
                text,
            ))
        })?;
        Ok(Some(Self {
            chapter_index,
            head,
            map,
            picture: book.chapters[chapter_index].marks.picture,
        }))
    }

    fn cfi_with_text(&self, offset: CharOffset, context_chars: usize) -> Option<String> {
        let mut point = self.point(offset.get())?;
        self.assert_text(&mut point, offset.get(), context_chars);
        Some(format!("epubcfi({})", format_components(&point)))
    }

    fn cfi_for_range_with_text(&self, range: TextRange, context_chars: usize) -> Option<String> {
        if self.picture {
            // 両端が同じ点なので、範囲の形にしない。
            return self.cfi_with_text(CharOffset::new(0), context_chars);
        }
        let (mut start, mut end) = self.ends(range.start().get(), range.end().get())?;
        self.assert_text(&mut start, range.start().get(), context_chars);
        self.assert_text(&mut end, range.end().get(), context_chars);
        Some(format_range(&start, &end))
    }

    /// The components of a position.
    fn point(&self, offset: usize) -> Option<Vec<Component>> {
        let mut components = self.point_at(offset, false)?;
        self.mark_counted_break(&mut components);
        Some(components)
    }

    /// The components of the two ends of a range.
    fn ends(&self, start: usize, end: usize) -> Option<(Vec<Component>, Vec<Component>)> {
        let mut first = self.point_at(start, start < end)?;
        self.mark_counted_break(&mut first);
        Some((first, self.point_at(end, false)?))
    }

    /// 本文の空白 1 字に数える改行やタブを指す番号には、独自のパラメータを付ける。かっこの無い
    /// 番号は、改行とタブを数えなかった版の書いた物と読み、1 字先へ送るため（[`ChapterMap`] の
    /// `past_unasserted_space`）。
    ///
    /// EPUB CFI 1.1 の 3.4 節が範囲の端に禁じているのは side bias（`s`）だけで、独自の
    /// パラメータを範囲の端に書いてよいかは仕様に書かれていない。知らないパラメータは読み手が
    /// 無視する（4 節）。
    fn mark_counted_break(&self, components: &mut [Component]) {
        let Some(at) = components.iter().position(|c| *c == Component::Indirection) else {
            return;
        };
        if !self.map.follow(&components[at + 1..]).at_break {
            return;
        }
        if let Some(last) = components.last_mut() {
            if let Component::Offset(offset) = *last {
                *last = Component::CountedBreak(offset);
            }
        }
    }

    fn point_at(&self, offset: usize, starts_range: bool) -> Option<Vec<Component>> {
        // 作った章の文書は本に無いので、中への道は書かない。ほかの読み手が解けるのは spine の段まで。
        if self.picture {
            return Some(self.head.to_vec());
        }
        let formula = starts_range
            .then(|| self.map.formula_around(offset))
            .flatten();
        let inside_formula = formula.is_some();
        let content = formula.unwrap_or_else(|| self.map.components_for_offset(offset));
        // In a chapter nested beyond the depth cap, the tree is flattened and a path can
        // lead back to another position. Such a position gets no CFI.
        if self.map.flattened()
            && !inside_formula
            && self.map.follow(&content).offset != offset.min(self.map.plain.len)
        {
            return None;
        }
        let mut components = self.head.to_vec();
        components.push(Component::Indirection);
        components.extend(content);
        Some(components)
    }

    /// Put a text assertion on a point that ends in a character offset.
    fn assert_text(&self, point: &mut [Component], offset: usize, context_chars: usize) {
        let mut offset = offset.min(self.map.plain.len);
        // Where the path cannot name the position (inside a formula, say), assert the text
        // at the place it does name, so that the CFI resolves there.
        if let Some(at) = point.iter().position(|c| *c == Component::Indirection) {
            let followed = self.map.follow(&point[at + 1..]);
            if followed.found {
                offset = followed.offset;
            }
        }
        let context = context_chars.min(64);
        if let Some(last) = point.last_mut() {
            if let Component::Offset(n) | Component::CountedBreak(n) = *last {
                let before = self.map.text_before(offset, context);
                let after = self.map.text_after(offset, context);
                // 主張が空になる所は、数える改行の印を残す。
                let marked = matches!(last, Component::CountedBreak(_));
                if !(marked && Assertion::new(&before, &after).is_empty()) {
                    *last = Component::TextOffset {
                        offset: n,
                        before,
                        after,
                    };
                }
            }
        }
    }

    /// Where one end of a CFI that names this chapter leads.
    /// 1 つの端を解く。`starts` は、点と範囲の頭（字を指す端）か。
    fn locate(
        &self,
        target: &Target,
        chapter_how: CfiMatch,
        starts: bool,
    ) -> Result<(CharOffset, CfiMatch)> {
        let mut located = self.map.locate(&target.content)?;
        if starts {
            located.offset = self.map.past_unasserted_space(&target.content, &located);
        }
        Ok((
            CharOffset::new(located.offset),
            located.how.max(chapter_how),
        ))
    }
}

/// The step of the `spine` element in the package document.
fn spine_step(book: &Book) -> usize {
    // A book made by hand has no package document; `spine` is its third child then.
    if book.spine_cfi_step == 0 {
        6
    } else {
        book.spine_cfi_step
    }
}

/// A book made by hand may leave every `spine_index` at 0; the chapter
/// index stands in for it then.
fn is_unnumbered(book: &Book) -> bool {
    book.chapters().all(|c| {
        #[cfg(test)]
        count_spine_look();
        c.spine_index() == 0
    })
}

#[cfg(test)]
thread_local! {
    /// How many chapters were looked at to tell the chapters apart.
    static SPINE_LOOKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// A lower limit of the size of a chapter for one test.
    static MAX_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_COUNT_BYTES) };
}

#[cfg(test)]
fn count_spine_look() {
    SPINE_LOOKS.set(SPINE_LOOKS.get() + 1);
}

/// The largest chapter whose positions and numbers fit in 32 bits with room to spare.
fn max_count_bytes() -> usize {
    #[cfg(test)]
    return MAX_BYTES.get();
    #[cfg(not(test))]
    MAX_COUNT_BYTES
}

/// What one chapter is named by: `(itemref id, idref, spine_index)`.
type SpineEntry<'a> = (Option<&'a str>, Option<&'a str>, usize);

fn spine_entries(book: &Book) -> impl ExactSizeIterator<Item = SpineEntry<'_>> + Clone {
    book.chapters().map(|c| {
        #[cfg(test)]
        count_spine_look();
        (c.itemref_id(), c.idref(), c.spine_index())
    })
}

/// 章を引く表。多くの CFI を解くときに 1 度だけ作る。同じ鍵の章が複数あれば先の章。
struct SpineTable<'a> {
    unnumbered: bool,
    itemrefs: HashMap<&'a str, usize>,
    idrefs: HashMap<&'a str, usize>,
    numbers: HashMap<usize, usize>,
}

impl<'a> SpineTable<'a> {
    fn of(chapters: impl ExactSizeIterator<Item = SpineEntry<'a>>) -> Self {
        let mut table = Self {
            unnumbered: true,
            itemrefs: HashMap::new(),
            idrefs: HashMap::new(),
            numbers: HashMap::with_capacity(chapters.len()),
        };
        for (index, (itemref, idref, number)) in chapters.enumerate() {
            table.unnumbered &= number == 0;
            if let Some(id) = itemref {
                table.itemrefs.entry(id).or_insert(index);
            }
            if let Some(id) = idref {
                table.idrefs.entry(id).or_insert(index);
            }
            table.numbers.entry(number).or_insert(index);
        }
        table
    }
}

/// The chapter a CFI names, and how closely its two spine steps named it.
fn chapter_of<'a>(
    step: usize,
    mut chapters: impl ExactSizeIterator<Item = SpineEntry<'a>> + Clone,
    table: Option<&SpineTable<'_>>,
    target: &Target,
) -> Result<(usize, CfiMatch)> {
    if target.spine_step != step {
        return Err(Error::invalid_input("the CFI does not start at the spine"));
    }
    let unnumbered = match table {
        Some(table) => table.unnumbered,
        None => chapters.clone().all(|c| c.2 == 0),
    };
    // The assertion is the `id` of the spine `itemref`. CFIs that write
    // the manifest id it refers to are read too.
    let by_id = target.id.as_deref().and_then(|id| match table {
        Some(table) => table
            .itemrefs
            .get(id)
            .or_else(|| table.idrefs.get(id))
            .copied(),
        None => chapters
            .clone()
            .position(|c| c.0 == Some(id))
            .or_else(|| chapters.clone().position(|c| c.1 == Some(id))),
    });
    if let Some(index) = by_id {
        let number = if unnumbered {
            Some(index)
        } else {
            chapters.nth(index).map(|c| c.2)
        };
        let how = if number == Some(target.spine_index) {
            CfiMatch::Exact
        } else {
            CfiMatch::Relocated
        };
        return Ok((index, how));
    }
    let by_number = if unnumbered {
        (target.spine_index < chapters.len()).then_some(target.spine_index)
    } else {
        match table {
            Some(table) => table.numbers.get(&target.spine_index).copied(),
            None => chapters.position(|c| c.2 == target.spine_index),
        }
    };
    // An `id` that no chapter has says the book is not the one the CFI was made from.
    let how = if target.id.is_some() {
        CfiMatch::Snapped
    } else {
        CfiMatch::Exact
    };
    by_number
        .map(|index| (index, how))
        .ok_or_else(|| Error::not_found("the CFI names a chapter the book does not have"))
}

/// One end of a parsed CFI.
struct Target {
    spine_step: usize,
    spine_index: usize,
    id: Option<String>,
    /// The components inside the chapter.
    content: Vec<Component>,
}

impl Target {
    fn new(components: Vec<Component>) -> Option<Self> {
        // Expect: /spineStep /itemStep [! content...]. The
        // indirection is required by the spec but some generators
        // omit it; accept both.
        let mut steps = components.into_iter();
        let spine_step = match steps.next()? {
            Component::Step { index, .. } if index % 2 == 0 => index,
            _ => return None,
        };
        let (item, id) = match steps.next()? {
            Component::Step { index, assertion } if index % 2 == 0 => (index, assertion),
            _ => return None,
        };
        let mut content: Vec<Component> = steps.collect();
        if content.first() == Some(&Component::Indirection) {
            content.remove(0);
        }
        Some(Self {
            spine_step,
            spine_index: item / 2 - 1,
            id,
            content,
        })
    }
}

fn parse(cfi: &str) -> Result<(Target, Option<Target>)> {
    let invalid = || Error::invalid_input("not an EPUB CFI, or too long a one");
    let (start, end) = parse_cfi(cfi).ok_or_else(invalid)?;
    let start = Target::new(start).ok_or_else(invalid)?;
    let end = match end {
        Some(end) => Some(Target::new(end).ok_or_else(invalid)?),
        None => None,
    };
    Ok((start, end))
}

/// `epubcfi(parent,start,end)` of two points.
fn format_range(start: &[Component], end: &[Component]) -> String {
    // Longest common prefix, but never absorb a terminating
    // offset into the parent: offsets stay in the local paths.
    let common = start
        .iter()
        .zip(end)
        .take_while(|(a, b)| {
            a == b
                && !matches!(
                    a,
                    Component::Offset(_)
                        | Component::CountedBreak(_)
                        | Component::TextOffset { .. }
                )
        })
        .count();
    // The parent must at least address the spine element so the
    // local paths stay unambiguous across chapters.
    let common = common.max(1).min(start.len()).min(end.len());
    format!(
        "epubcfi({},{},{})",
        format_components(&start[..common]),
        format_components(&start[common..]),
        format_components(&end[common..])
    )
}

/// The chapters read while resolving CFIs, the last used first. Two are kept,
/// for ranges that cross from one chapter into the next.
struct Chapters<'a> {
    book: &'a Book,
    /// 本は借りている間は変わらないので、呼び出しの間は持てる。無ければ章を頭から探す。
    table: Option<SpineTable<'a>>,
    read: Vec<ChapterPaths>,
}

impl<'a> Chapters<'a> {
    fn new(book: &'a Book) -> Self {
        Self {
            book,
            table: None,
            read: Vec::new(),
        }
    }

    fn chapter_of(&self, target: &Target) -> Result<(usize, CfiMatch)> {
        chapter_of(
            spine_step(self.book),
            spine_entries(self.book),
            self.table.as_ref(),
            target,
        )
    }

    fn end(&mut self, target: &Target, starts: bool) -> Result<(BookPosition, CfiMatch)> {
        let (chapter_index, chapter_how) = self.chapter_of(target)?;
        match self
            .read
            .iter()
            .position(|c| c.chapter_index == chapter_index)
        {
            Some(at) => {
                let chapter = self.read.remove(at);
                self.read.insert(0, chapter);
            }
            None => {
                self.read.truncate(1);
                let chapter = ChapterPaths::build(self.book, chapter_index)?;
                self.read.insert(0, chapter);
            }
        }
        let (offset, how) = self.read[0].locate(target, chapter_how, starts)?;
        Ok((BookPosition::new(chapter_index, offset), how))
    }

    fn range(&mut self, cfi: &str) -> Result<CfiResolution<BookRange>> {
        let (start, end) = parse(cfi)?;
        let (a, mut how) = self.end(&start, true)?;
        let b = match &end {
            Some(end) => {
                let (b, end_how) = self.end(end, false)?;
                how = how.max(end_how);
                b
            }
            None => a,
        };
        Ok(CfiResolution {
            range: BookRange::new(a, b),
            how,
        })
    }
}

impl Book {
    /// The EPUB CFI of a position. Offsets past the chapter end clamp to the
    /// end. `None` if the book has no such chapter, or if no CFI leads back to
    /// the position (which can happen only in markup nested too deeply).
    ///
    /// The CFI asserts the text around the position, as
    /// [`ChapterCfi::cfi_with_text`] does with 16 characters on each side, so
    /// that a stored one can still be resolved after the book changes.
    ///
    /// Each call reads the chapter. For many positions of one chapter, use
    /// [`Chapter::cfi`](crate::book::Chapter::cfi).
    ///
    /// The string holds up to 16 characters of the book's text on each side
    /// of the position. Where the book's text must not leave the app (a log,
    /// a server), use [`ChapterCfi::cfi_for`], which writes the numeric path
    /// alone.
    ///
    /// ```
    /// use hayate_kumihan::{BookBuilder, BookPosition, CharOffset};
    ///
    /// let xhtml = "<html><head></head><body><p>本文です。</p></body></html>";
    /// let book = BookBuilder::new().chapter_html("c.xhtml", xhtml).build()?;
    ///
    /// let position = BookPosition::new(0, CharOffset::new(2));
    /// let cfi = book.cfi_for_position(position)?.unwrap();
    /// assert_eq!(cfi, "epubcfi(/6/2!/4/2/1:2[本文,です。])");
    /// assert_eq!(book.resolve_cfi(&cfi).unwrap(), position);
    /// # Ok::<(), hayate_kumihan::Error>(())
    /// ```
    ///
    /// `None` means that the position has no CFI: a chapter too large for CFIs, or a
    /// place that no CFI can name. Keep the position alone then.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Io`](crate::ErrorKind::Io): reading a chapter may succeed
    /// if tried again.
    /// [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput): the book has
    /// no such chapter, so the argument needs fixing.
    /// Other kinds: the chapter is broken, and only the position can be kept.
    pub fn cfi_for_position(&self, position: BookPosition) -> Result<Option<String>> {
        crate::book::guard(|| {
            let Some(paths) = ChapterPaths::try_build(self, position.chapter_index)? else {
                return Ok(None);
            };
            Ok(paths.cfi_with_text(position.char_offset, STORED_CONTEXT_CHARS))
        })
    }

    /// The range CFI of a range, which may cross chapters. Other reading
    /// systems often cannot use a range that does; to store a highlight, split
    /// it with [`BookRange::chapter_ranges`]. Both ends assert the text around
    /// them, as [`cfi_for_position`](Self::cfi_for_position) does, so the
    /// string holds text of the book; [`ChapterCfi::cfi_for_range`] writes a
    /// range in one chapter without it.
    ///
    /// `None` means that the range has no CFI: a chapter too large for CFIs, or a
    /// place that no CFI can name. Keep the position alone then.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Io`](crate::ErrorKind::Io): reading a chapter may succeed
    /// if tried again.
    /// [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput): the book has
    /// no such chapter, so the argument needs fixing.
    /// Other kinds: the chapter is broken, and only the position can be kept.
    pub fn cfi_for_range(&self, range: BookRange) -> Result<Option<String>> {
        crate::book::guard(|| {
            let (start, end) = (range.start(), range.end());
            let build = |index| {
                ChapterPaths::try_build(self, index).map_err(|error| error.in_chapter(index))
            };
            let Some(first) = build(start.chapter_index)? else {
                return Ok(None);
            };
            if end.chapter_index == start.chapter_index {
                let range = TextRange::new(start.char_offset, end.char_offset);
                return Ok(first.cfi_for_range_with_text(range, STORED_CONTEXT_CHARS));
            }
            let Some(last) = build(end.chapter_index)? else {
                return Ok(None);
            };
            let (Some(mut a), Some(mut b)) = (
                first.point_at(start.char_offset.get(), true),
                last.point(end.char_offset.get()),
            ) else {
                return Ok(None);
            };
            first.assert_text(&mut a, start.char_offset.get(), STORED_CONTEXT_CHARS);
            last.assert_text(&mut b, end.char_offset.get(), STORED_CONTEXT_CHARS);
            Ok(Some(format_range(&a, &b)))
        })
    }

    /// The range CFI of a range within one chapter, with text assertions as
    /// [`cfi_for_position`](Self::cfi_for_position) writes them, so the string
    /// holds text of the book; [`ChapterCfi::cfi_for_range`] writes the range
    /// without it.
    ///
    /// To convert many ranges of one chapter, make one
    /// [`Chapter::cfi`](crate::book::Chapter::cfi) and ask its
    /// [`cfi_for_range_with_text`](ChapterCfi::cfi_for_range_with_text) for
    /// each, with 16 characters of context to get the same string: every call
    /// here first compares the chapter with the one it remembers reading.
    ///
    /// `None` means that the range has no CFI: a chapter too large for CFIs, or a
    /// place that no CFI can name. Keep the position alone then.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Io`](crate::ErrorKind::Io): reading a chapter may succeed
    /// if tried again.
    /// [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput): the book has
    /// no such chapter, so the argument needs fixing.
    /// Other kinds: the chapter is broken, and only the position can be kept.
    pub fn cfi_for_chapter_range(&self, range: ChapterRange) -> Result<Option<String>> {
        crate::book::guard(|| {
            let Some(paths) = ChapterPaths::try_build(self, range.chapter_index())? else {
                return Ok(None);
            };
            Ok(paths.cfi_for_range_with_text(range.range(), STORED_CONTEXT_CHARS))
        })
    }

    /// The position an EPUB CFI names. A range CFI gives its start.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput) if the CFI
    /// is malformed or oversized;
    /// [`ErrorKind::NotFound`](crate::ErrorKind::NotFound) if the book has no
    /// such chapter or place.
    pub fn resolve_cfi(&self, cfi: &str) -> Result<BookPosition> {
        crate::book::guard(|| {
            let (start, _) = parse(cfi)?;
            Ok(Chapters::new(self).end(&start, true)?.0)
        })
    }

    /// The range an EPUB range CFI names. A point CFI gives an empty range at
    /// that point. Fails as [`resolve_cfi`](Self::resolve_cfi) does, for
    /// either end.
    pub fn resolve_cfi_range(&self, cfi: &str) -> Result<BookRange> {
        crate::book::guard(|| Ok(Chapters::new(self).range(cfi)?.range))
    }

    /// Resolve many CFIs, reading each chapter they name once. The answers are
    /// in the order of `cfis`, each as
    /// [`resolve_cfi_range`](Self::resolve_cfi_range) would give it, together
    /// with how closely the CFI named the range.
    pub fn resolve_cfis<S: AsRef<str>>(&self, cfis: &[S]) -> Vec<Result<CfiResolution<BookRange>>> {
        self.resolve_cfis_inner(cfis, None)
    }

    /// [`Book::resolve_cfis`] that stops when `cancel` is cancelled. It looks at
    /// the token before each CFI, and every CFI not resolved by then is
    /// answered with [`ErrorKind::Cancelled`](crate::ErrorKind::Cancelled); the
    /// answers already made are kept.
    pub fn resolve_cfis_with<S: AsRef<str>>(
        &self,
        cfis: &[S],
        cancel: &CancelToken,
    ) -> Vec<Result<CfiResolution<BookRange>>> {
        self.resolve_cfis_inner(cfis, Some(cancel))
    }

    fn resolve_cfis_inner<S: AsRef<str>>(
        &self,
        cfis: &[S],
        cancel: Option<&CancelToken>,
    ) -> Vec<Result<CfiResolution<BookRange>>> {
        crate::book::guarded(
            || {
                cfis.iter()
                    .map(|_| Err(Error::panicked("the CFIs could not be resolved")))
                    .collect()
            },
            || {
                let mut chapters = Chapters::new(self);
                // 1 件なら、表を作るより頭から探すほうが軽い。
                if cfis.len() > 1 {
                    chapters.table = Some(SpineTable::of(spine_entries(self)));
                }
                // Take the CFIs chapter by chapter, so that a chapter is read once.
                let mut order: Vec<(Option<usize>, usize)> = cfis
                    .iter()
                    .enumerate()
                    .map(|(i, cfi)| {
                        let chapter =
                            parse(cfi.as_ref()).and_then(|(start, _)| chapters.chapter_of(&start));
                        (chapter.ok().map(|(index, _)| index), i)
                    })
                    .collect();
                order.sort_unstable();
                let mut out: Vec<(usize, Result<CfiResolution<BookRange>>)> = order
                    .into_iter()
                    .map(|(_, i)| {
                        let answer = crate::book::guard(|| {
                            stop_if_cancelled(cancel)?;
                            chapters.range(cfis[i].as_ref())
                        });
                        (i, answer)
                    })
                    .collect();
                out.sort_unstable_by_key(|&(i, _)| i);
                out.into_iter().map(|(_, answer)| answer).collect()
            },
        )
    }

    pub(crate) fn chapter_cfi(&self, chapter_index: usize) -> Result<ChapterCfi<'_>> {
        crate::book::guard(|| {
            Ok(ChapterCfi {
                paths: ChapterPaths::build(self, chapter_index)?,
                book: self,
            })
        })
    }
}

// ----------------------------------------------------------------
// CFI syntax
// ----------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Component {
    Step {
        index: usize,
        assertion: Option<String>,
    },
    Indirection,
    Offset(usize),
    /// 書く時だけの形。数える改行やタブを指す番号（`mark_counted_break`）。読んだ物は、
    /// 中身の無い [`Component::TextOffset`] になる。
    CountedBreak(usize),
    /// Character offset with a text assertion: the text
    /// immediately before and after the point.
    TextOffset {
        offset: usize,
        before: String,
        after: String,
    },
}

fn escape_assertion(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '^' | '[' | ']' | '(' | ')' | ',' | ';' | '=') {
            out.push('^');
        }
        out.push(c);
    }
    out
}

fn format_components(components: &[Component]) -> String {
    let mut out = String::new();
    for component in components {
        match component {
            Component::Step { index, assertion } => {
                out.push('/');
                out.push_str(&index.to_string());
                if let Some(assertion) = assertion {
                    out.push('[');
                    out.push_str(&escape_assertion(assertion));
                    out.push(']');
                }
            }
            Component::Indirection => out.push('!'),
            Component::Offset(offset) => {
                out.push(':');
                out.push_str(&offset.to_string());
            }
            Component::CountedBreak(offset) => {
                out.push(':');
                out.push_str(&offset.to_string());
                out.push_str("[;vnd.hayate.ws=1]");
            }
            Component::TextOffset {
                offset,
                before,
                after,
            } => {
                out.push(':');
                out.push_str(&offset.to_string());
                out.push('[');
                out.push_str(&escape_assertion(before));
                out.push(',');
                out.push_str(&escape_assertion(after));
                out.push(']');
            }
        }
    }
    out
}

/// Split on top-level commas (range separators), honouring
/// bracketed assertions and `^` escapes.
fn split_range_parts(inner: &str) -> Option<Vec<String>> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut chars = inner.chars();
    let mut in_bracket = false;
    while let Some(c) = chars.next() {
        match c {
            '^' => {
                current.push(c);
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            '[' => {
                in_bracket = true;
                current.push(c);
            }
            ']' => {
                in_bracket = false;
                current.push(c);
            }
            ',' if !in_bracket => {
                parts.push(std::mem::take(&mut current));
                if parts.len() > 3 {
                    return None;
                }
            }
            _ => current.push(c),
        }
    }
    if in_bracket {
        return None;
    }
    parts.push(current);
    Some(parts)
}

fn parse_components(s: &str) -> Option<Vec<Component>> {
    let bytes = s.as_bytes();
    let mut components = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'/' => {
                i += 1;
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                if start == i {
                    return None;
                }
                let index: usize = s[start..i].parse().ok()?;
                if index == 0 || index > 1_000_000 {
                    return None;
                }
                let assertion = if i < bytes.len() && bytes[i] == b'[' {
                    // Parameters (side bias etc.) are not part of the ID.
                    let (fields, _, next) = parse_assertion(s, i)?;
                    i = next;
                    let id = fields.join(",").trim().to_string();
                    if id.is_empty() {
                        None
                    } else {
                        Some(id)
                    }
                } else {
                    None
                };
                components.push(Component::Step { index, assertion });
            }
            b'!' => {
                components.push(Component::Indirection);
                i += 1;
            }
            b':' => {
                i += 1;
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                if start == i {
                    return None;
                }
                let offset: usize = s[start..i].parse().ok()?;
                if offset > MAX_CFI_OFFSET {
                    return None;
                }
                // Optional text assertion `[before,after]` or
                // `[before]` plus `;` parameters (side bias).
                let mut text_assertion: Option<(String, String)> = None;
                if i < bytes.len() && bytes[i] == b'[' {
                    let (fields, parameters, next) = parse_assertion(s, i)?;
                    i = next;
                    let mut fields = fields.into_iter();
                    let before = fields.next().unwrap_or_default();
                    let after = fields.collect::<Vec<_>>().join(",");
                    // パラメータのあるかっこは、中身が空でも残す（`past_unasserted_space`）。
                    if parameters || !(before.is_empty() && after.is_empty()) {
                        text_assertion = Some((before, after));
                    }
                }
                components.push(match text_assertion {
                    Some((before, after)) => Component::TextOffset {
                        offset,
                        before,
                        after,
                    },
                    None => Component::Offset(offset),
                });
            }
            // Temporal (`~`) and spatial (`@x:y`) offsets, after a step or a character
            // offset. They name a time or a point of an image, not a place in the text.
            marker @ (b'~' | b'@') if !components.is_empty() => {
                i += 1;
                let number = |i: &mut usize| {
                    while *i < bytes.len() && (bytes[*i].is_ascii_digit() || bytes[*i] == b'.') {
                        *i += 1;
                    }
                };
                number(&mut i);
                if marker == b'@' && bytes.get(i) == Some(&b':') {
                    i += 1;
                    number(&mut i);
                }
                if bytes.get(i) == Some(&b'[') {
                    let (_, _, next) = parse_assertion(s, i)?;
                    i = next;
                }
            }
            _ => return None,
        }
        if components.len() > MAX_CFI_STEPS {
            return None;
        }
    }
    Some(components)
}

/// Parse `[...]` at `start`: the comma-separated values in front of the
/// parameters, unescaped, and the index just past the closing bracket. Only a
/// `,` or `;` written without `^` separates. The middle of the result says
/// whether the brackets hold parameters.
fn parse_assertion(s: &str, start: usize) -> Option<(Vec<String>, bool, usize)> {
    let mut fields = vec![String::new()];
    let mut in_parameters = false;
    let mut length = 0usize;
    let mut chars = s[start + 1..].char_indices();
    while let Some((rel, c)) = chars.next() {
        let c = match c {
            '^' => match chars.next() {
                Some((_, escaped)) => escaped,
                None => break,
            },
            ']' => return Some((fields, in_parameters, start + 1 + rel + 1)),
            ';' => {
                in_parameters = true;
                continue;
            }
            ',' if !in_parameters => {
                fields.push(String::new());
                continue;
            }
            c => c,
        };
        length += c.len_utf8();
        if length > 1024 {
            return None;
        }
        if !in_parameters {
            if let Some(field) = fields.last_mut() {
                field.push(c);
            }
        }
    }
    None
}

/// Parse a CFI string into (start, optional end) component paths.
fn parse_cfi(cfi: &str) -> Option<(Vec<Component>, Option<Vec<Component>>)> {
    let trimmed = cfi.trim();
    if trimmed.len() > MAX_CFI_BYTES {
        return None;
    }
    // Accept a full fragment URI (`book.epub#epubcfi(...)`) and a
    // bare path (`/6/4!/4/2:3`) as well as the canonical form.
    let inner = if let Some(pos) = trimmed.find("epubcfi(") {
        let rest = &trimmed[pos + "epubcfi(".len()..];
        rest.strip_suffix(')')?
    } else if trimmed.starts_with('/') {
        trimmed
    } else {
        return None;
    };
    let parts = split_range_parts(inner)?;
    match parts.len() {
        1 => Some((parse_components(&parts[0])?, None)),
        3 => {
            let parent = parse_components(&parts[0])?;
            let mut start = parent.clone();
            start.extend(parse_components(&parts[1])?);
            let mut end = parent;
            end.extend(parse_components(&parts[2])?);
            if start.len() > MAX_CFI_STEPS || end.len() > MAX_CFI_STEPS {
                return None;
            }
            Some((start, Some(end)))
        }
        _ => None,
    }
}

// ----------------------------------------------------------------
// Chapter tree + plain-text mapping
// ----------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SegmentKind {
    /// Characters written in a text chunk of the chapter.
    Text {
        chunk: u32,
        /// Counted chars of the chunk in front of this segment.
        base: u32,
    },
    /// Characters the text reading adds for an element (`<br>`, table cell end, quotes,
    /// form values, MathML).
    Synthetic,
    /// The value or placeholder a form control shows.
    Value,
    /// Zero-width anchor (image, inline SVG, ruby).
    Zero,
}

/// What a segment's CFI path leads to.
#[derive(Debug, Clone, Copy)]
enum SegmentNode {
    /// The text chunk of a [`SegmentKind::Text`] segment.
    Text,
    Element(u32),
    /// The text behind an element (the closing quote of `q`).
    After(u32),
}

#[derive(Debug, Clone, Copy)]
struct Segment {
    kind: SegmentKind,
    node: SegmentNode,
    /// Where `node` stands in document order, as [`CountTree::walk`] gives it.
    order: CountOrder,
    start: u32,
    len: u32,
    /// Whether the segment's block survived plain-text filtering.
    counted: bool,
}

impl Segment {
    fn plain_start(&self) -> usize {
        self.start as usize
    }

    fn plain_len(&self) -> usize {
        self.len as usize
    }

    fn plain_end(&self) -> usize {
        self.plain_start() + self.plain_len()
    }

    fn is_text(&self) -> bool {
        matches!(self.kind, SegmentKind::Text { .. })
    }
}

/// The chapter plain text, with a table to find a character without counting from the start.
struct Plain {
    text: Arc<str>,
    /// The byte offset of every [`Plain::STRIDE`]th character.
    marks: Vec<u32>,
    len: usize,
}

impl Plain {
    const STRIDE: usize = 512;

    fn new(text: Arc<str>) -> Self {
        let mut marks = Vec::new();
        let mut len = 0;
        for (byte, _) in text.char_indices() {
            if len % Self::STRIDE == 0 {
                marks.push(byte as u32);
            }
            len += 1;
        }
        marks.shrink_to_fit();
        Self { text, marks, len }
    }

    fn byte_of(&self, index: usize) -> usize {
        if index >= self.len {
            return self.text.len();
        }
        let from = self.marks[index / Self::STRIDE] as usize;
        self.text[from..]
            .char_indices()
            .nth(index % Self::STRIDE)
            .map_or(self.text.len(), |(byte, _)| from + byte)
    }
}

/// Where every part of the chapter plain text sits in the element tree that CFI steps count.
/// The characters come from the text reading itself ([`trace_origins`]); the tree only says
/// which child each element and text chunk is.
pub(crate) struct ChapterMap {
    tree: CountTree,
    /// In the order of the plain text.
    segments: Vec<Segment>,
    /// The segments that count, as indices into `segments`.
    counted: Vec<u32>,
    /// `(chunk, index into segments)` of the text segments, sorted.
    by_chunk: Vec<(u32, u32)>,
    /// Indices into `segments` in document order, which the plain text does not always follow.
    by_order: Vec<u32>,
    plain: Plain,
    /// The chapter the tree was built from: a chunk written as it reads holds no text.
    source: Arc<String>,
    /// Where the white space of the document differs from that of the plain text.
    spaces: Spaces,
}

/// The specification takes the asserted text from the document, ignoring element boundaries,
/// with each run of white space collapsed to one space. The plain text drops some of the
/// document's white space (at the ends of blocks, say) and adds line ends of its own between
/// blocks, so both are noted here as plain-text offsets, in order.
#[derive(Default)]
struct Spaces {
    /// The document has white space, which the plain text may not have, in front of the
    /// character at this offset.
    dropped: Vec<u32>,
    /// The white space at this offset is not in the document.
    added: Vec<u32>,
}

/// The text chunk being read, and how far into it.
struct ChunkCursor {
    chunk: usize,
    byte: usize,
    /// Characters in front of `byte`.
    read: usize,
}

/// The bytes the first `characters` of `text` take, or all of `text` if it is shorter.
/// The characters are counted a block at a time, without decoding them.
fn bytes_of_chars(text: &str, characters: usize) -> usize {
    const BLOCK: usize = 64;
    // Every byte but a continuation byte starts a character.
    let starts = |byte: &u8| (*byte as i8) >= -0x40;
    let mut left = characters;
    let mut at = 0;
    for block in text.as_bytes().as_chunks::<BLOCK>().0 {
        // Summed in a byte, which the compiler turns into wide vector instructions.
        let found = usize::from(block.iter().map(|b| u8::from(starts(b))).sum::<u8>());
        if found > left {
            break;
        }
        left -= found;
        at += BLOCK;
    }
    text.as_bytes()[at..]
        .iter()
        .enumerate()
        .filter(|(_, b)| starts(b))
        .nth(left)
        .map_or(text.len(), |(byte, _)| at + byte)
}

fn has_space(text: &str) -> bool {
    text.bytes().any(|b| is_space(char::from(b)))
}

impl Spaces {
    fn of(tree: &CountTree, xhtml: &str, segments: &[Segment], plain: &str) -> Self {
        let mut spaces = Self::default();
        let texts = segments.iter().filter(|s| s.is_text() && s.len > 0);
        let mut cursor: Option<ChunkCursor> = None;
        // The first chunk that has not been looked at.
        let mut unseen = 0;
        for segment in texts.clone() {
            let SegmentKind::Text { chunk, base } = segment.kind else {
                continue;
            };
            let (chunk, base) = (chunk as usize, base as usize);
            let mut space = false;
            let at = match &mut cursor {
                Some(at) if at.chunk == chunk && at.read <= base => at,
                _ => {
                    // What is left of the chunk before, and the chunks that are not read at
                    // all, such as the indentation between two blocks.
                    if let Some(previous) = cursor.as_ref().filter(|c| c.chunk < chunk) {
                        space |=
                            has_space(&tree.chunk_text(previous.chunk, xhtml)[previous.byte..]);
                        space |= (unseen.min(chunk)..chunk)
                            .any(|c| has_space(tree.chunk_text(c, xhtml)));
                    }
                    unseen = unseen.max(chunk + 1);
                    cursor.insert(ChunkCursor {
                        chunk,
                        byte: 0,
                        read: 0,
                    })
                }
            };
            let text = tree.chunk_text(chunk, xhtml);
            let passed = bytes_of_chars(&text[at.byte..], base - at.read);
            space |= has_space(&text[at.byte..at.byte + passed]);
            at.byte += passed;
            at.byte += bytes_of_chars(&text[at.byte..], segment.plain_len());
            at.read = base + segment.plain_len();
            if space {
                spaces.dropped.push(segment.start);
            }
        }
        // White space that no written text holds, such as the line end between blocks:
        // only what stands between two written texts is read.
        let (mut at, mut byte) = (0, 0);
        let ends = texts.map(|s| (s.plain_start(), s.plain_end()));
        for (start, end) in ends.chain([(usize::MAX, usize::MAX)]) {
            if start > at {
                let gap = &plain[byte..byte + bytes_of_chars(&plain[byte..], start - at)];
                for (i, c) in gap.chars().enumerate() {
                    if is_space(c) {
                        spaces.added.push((at + i) as u32);
                    }
                }
                byte += gap.len();
                at = start;
            }
            if end > at {
                byte += bytes_of_chars(&plain[byte..], end - at);
                at = end;
            }
        }
        spaces.dropped.sort_unstable();
        // 章の対応は覚えて使うので、余りを持たない。
        spaces.dropped.shrink_to_fit();
        spaces.added.shrink_to_fit();
        spaces
    }

    fn drops_before(&self, offset: usize) -> bool {
        self.dropped.binary_search(&(offset as u32)).is_ok()
    }

    fn adds(&self, offset: usize) -> bool {
        self.added.binary_search(&(offset as u32)).is_ok()
    }
}

/// Where a CFI leads in a chapter.
struct Located {
    offset: usize,
    /// CFI の番号が、区画の中の改行かタブを指していた。
    at_break: bool,
    how: CfiMatch,
}

impl ChapterMap {
    /// この対応が持つ本文。
    pub(crate) fn text(&self) -> Arc<str> {
        Arc::clone(&self.plain.text)
    }

    /// 持っているヒープの見積もり（バイト）。欄を全部並べて取り出し、欄を足したらここが
    /// コンパイルで落ちるようにする。
    pub(crate) fn heap_bytes(&self) -> usize {
        let Self {
            tree,
            segments,
            counted,
            by_chunk,
            by_order,
            plain:
                Plain {
                    text,
                    marks,
                    len: _,
                },
            spaces: Spaces { dropped, added },
            // 本と分け合う。
            source: _,
        } = self;
        size_of::<Self>()
            + tree.heap_bytes()
            + heap_of(segments)
            + heap_of(counted)
            + heap_of(by_chunk)
            + heap_of(by_order)
            + heap_of(marks)
            + text.len()
            + heap_of(dropped)
            + heap_of(added)
    }

    /// `text` は、この章の本文を覚えていればそれ。同じ本文を 2 本持たないために、そちらを持つ。
    fn build(chapter: &ChapterPart, source: Arc<String>, text: Option<Arc<str>>) -> Self {
        let xhtml: &str = &source;
        let (plain, runs) = trace_origins(xhtml, &chapter.href);
        let plain = match text {
            Some(known) => {
                debug_assert_eq!(*known, plain, "the two readings of a chapter");
                if *known == plain {
                    known
                } else {
                    Arc::from(plain)
                }
            }
            None => Arc::from(plain),
        };
        let tree = CountTree::build(xhtml);
        let closed: HashMap<usize, usize> = tree
            .elements
            .iter()
            .enumerate()
            .filter_map(|(element, e)| Some((e.close()?, element)))
            .collect();
        let mut segments: Vec<Segment> = Vec::with_capacity(runs.len());
        let mut cursor = CharCursor::default();
        for run in runs {
            let (kind, node, order) = match run.kind {
                OriginKind::Text => {
                    let Some(chunk) = tree.chunk_at(run.src) else {
                        continue;
                    };
                    let base = tree.chars_before(chunk, run.src, xhtml, &mut cursor);
                    // One chunk read in several pieces (split by a comment, say) is one segment.
                    if let Some(last) = segments.last_mut() {
                        if let SegmentKind::Text {
                            chunk: previous,
                            base: from,
                        } = last.kind
                        {
                            if previous as usize == chunk
                                && last.counted == run.counted
                                && from as usize + last.plain_len() == base
                                && last.plain_end() == run.plain_start
                            {
                                last.len += run.plain_len as u32;
                                continue;
                            }
                        }
                    }
                    (
                        SegmentKind::Text {
                            chunk: chunk as u32,
                            base: base as u32,
                        },
                        SegmentNode::Text,
                        tree.chunk_order(chunk),
                    )
                }
                OriginKind::Added | OriginKind::Anchor => {
                    let (node, order) = if let Some(element) = tree.opened_at(run.src) {
                        (
                            SegmentNode::Element(element as u32),
                            tree.element_order(element),
                        )
                    } else if let Some(&element) = closed.get(&run.src) {
                        // The closing quote of `q` stands behind the element, at the start of
                        // the text that follows. A cell end belongs to the cell.
                        let e = &tree.elements[element];
                        match e.parent() {
                            Some(parent) if &*e.name == "q" => (
                                SegmentNode::After(element as u32),
                                tree.gap_order(parent, e.step() + 1),
                            ),
                            _ => (
                                SegmentNode::Element(element as u32),
                                tree.element_order(element),
                            ),
                        }
                    } else {
                        continue;
                    };
                    let kind = match run.kind {
                        OriginKind::Added
                            if tree
                                .opened_at(run.src)
                                .is_some_and(|e| &*tree.elements[e].name == "input") =>
                        {
                            SegmentKind::Value
                        }
                        OriginKind::Added => SegmentKind::Synthetic,
                        _ => SegmentKind::Zero,
                    };
                    (kind, node, order)
                }
            };
            segments.push(Segment {
                kind,
                node,
                order,
                start: run.plain_start as u32,
                len: run.plain_len as u32,
                counted: run.counted,
            });
        }
        debug_assert!(segments.windows(2).all(|w| w[0].start <= w[1].start));
        let mut counted: Vec<u32> = (0..segments.len() as u32)
            .filter(|&i| segments[i as usize].counted)
            .collect();
        let mut by_chunk: Vec<(u32, u32)> = segments
            .iter()
            .enumerate()
            .filter_map(|(i, s)| match s.kind {
                SegmentKind::Text { chunk, .. } => Some((chunk, i as u32)),
                _ => None,
            })
            .collect();
        by_chunk.sort_unstable();
        let mut by_order: Vec<u32> = (0..segments.len() as u32).collect();
        by_order.sort_by_key(|&i| segments[i as usize].order);
        // 覚えに持つので、伸ばしながら作った余りを返す。
        segments.shrink_to_fit();
        counted.shrink_to_fit();
        by_chunk.shrink_to_fit();
        by_order.shrink_to_fit();
        let spaces = Spaces::of(&tree, xhtml, &segments, &plain);
        let plain = Plain::new(plain);
        Self {
            spaces,
            plain,
            tree,
            segments,
            counted,
            by_chunk,
            by_order,
            source,
        }
    }

    /// Up to `most` characters of the document in front of the character at `offset`, as an
    /// assertion writes them.
    fn text_before(&self, offset: usize, most: usize) -> String {
        let mut out: Vec<char> = Vec::new();
        if self.spaces.drops_before(offset) {
            push_collapsed(&mut out, ' ', most);
        }
        let head = &self.plain.text[..self.plain.byte_of(offset)];
        for (at, c) in (0..offset.min(self.plain.len))
            .rev()
            .zip(head.chars().rev())
        {
            if out.len() >= most {
                break;
            }
            if !self.spaces.adds(at) {
                push_collapsed(&mut out, c, most);
            }
            if self.spaces.drops_before(at) {
                push_collapsed(&mut out, ' ', most);
            }
        }
        out.into_iter().rev().collect()
    }

    /// Up to `most` characters of the document from the character at `offset` on.
    fn text_after(&self, offset: usize, most: usize) -> String {
        let mut out: Vec<char> = Vec::new();
        let tail = &self.plain.text[self.plain.byte_of(offset)..];
        for (at, c) in (offset..).zip(tail.chars()) {
            if out.len() >= most {
                break;
            }
            if at > offset && self.spaces.drops_before(at) {
                push_collapsed(&mut out, ' ', most);
            }
            if !self.spaces.adds(at) {
                push_collapsed(&mut out, c, most);
            }
        }
        out.into_iter().collect()
    }

    /// Some elements were nested too deeply and flattened, so the tree does not follow the
    /// markup there.
    fn flattened(&self) -> bool {
        self.tree.flattened
    }

    fn segment(&self, index: u32) -> &Segment {
        &self.segments[index as usize]
    }

    /// The counted segments that start at or in front of `offset`, the nearest first, as far
    /// back as one that could hold `offset` or end at it.
    fn around(&self, offset: usize) -> impl Iterator<Item = &Segment> {
        let after = self
            .counted
            .partition_point(|&i| self.segment(i).plain_start() <= offset);
        self.counted[..after]
            .iter()
            .rev()
            .map(|&i| self.segment(i))
            .take_while(move |s| s.plain_end() >= offset)
    }

    /// The formula that `char_offset` is inside of. A point inside one moves on to what
    /// follows it, which would leave the formula out of a range that starts there.
    fn formula_around(&self, char_offset: usize) -> Option<Vec<Component>> {
        // Only a formula adds several characters that the file does not hold.
        self.around(char_offset)
            .find(|s| {
                s.kind == SegmentKind::Synthetic
                    && s.plain_start() < char_offset
                    && char_offset < s.plain_end()
            })
            .map(|s| self.path_of(s))
    }

    /// The components of a segment's chunk or element.
    fn path_of(&self, segment: &Segment) -> Vec<Component> {
        match (segment.node, segment.kind) {
            (SegmentNode::Element(element), _) => element_components(&self.tree, element as usize),
            (SegmentNode::After(element), _) => {
                let mut path = element_components(&self.tree, element as usize);
                if let Some(Component::Step { index, assertion }) = path.last_mut() {
                    *index += 1;
                    *assertion = None;
                }
                path
            }
            (SegmentNode::Text, SegmentKind::Text { chunk, .. }) => {
                let chunk = &self.tree.chunks[chunk as usize];
                let mut path = element_components(&self.tree, chunk.parent());
                path.push(Component::Step {
                    index: chunk.step(),
                    assertion: None,
                });
                path
            }
            (SegmentNode::Text, _) => Vec::new(),
        }
    }

    /// DOM components for a plain-text offset.
    fn components_for_offset(&self, char_offset: usize) -> Vec<Component> {
        let path = self.path_for_offset(char_offset);
        // A chapter may end in characters that no path names (a line break, the end of a
        // table cell): the end of the body stands for the end of the chapter then.
        if char_offset >= self.plain.len && self.follow(&path).offset != self.plain.len {
            if let Some(end) = self.end_of_body() {
                if self.follow(&end).offset == self.plain.len {
                    return end;
                }
            }
        }
        path
    }

    /// The odd step behind the last element child of the body (of the root, where the
    /// chapter's text is not in a child of it).
    fn end_of_body(&self) -> Option<Vec<Component>> {
        let last = self.counted.last().map(|&i| self.segment(i))?;
        let mut path = self.path_of(last);
        path.truncate(1);
        let (body, mut components) = match path.first() {
            Some(Component::Step { index, assertion }) => {
                match self.tree.walk(&[(*index, assertion.as_deref())]).node {
                    CountNode::Element(element) => (element, path.clone()),
                    _ => (self.tree.root, Vec::new()),
                }
            }
            _ => (self.tree.root, Vec::new()),
        };
        components.push(Component::Step {
            index: self.tree.last_element_step(body) + 1,
            assertion: None,
        });
        Some(components)
    }

    fn path_for_offset(&self, char_offset: usize) -> Vec<Component> {
        let offset = char_offset.min(self.plain.len);
        // Prefer a text segment containing the offset.
        if let Some(segment) = self
            .around(offset)
            .find(|s| s.is_text() && offset < s.plain_end() && offset >= s.plain_start())
        {
            return self.text_components(segment, offset - segment.plain_start());
        }
        // Offset at a segment end (including block separators and
        // synthetic characters): end of the preceding text.
        if let Some(segment) = self
            .around(offset)
            .find(|s| s.is_text() && s.plain_end() == offset)
        {
            return self.text_components(segment, segment.plain_len());
        }
        // Inside the value a form control shows: the control itself. (A position inside a
        // formula moves on to what follows it.)
        if let Some(segment) = self.around(offset).find(|s| {
            s.kind == SegmentKind::Value && offset > s.plain_start() && offset < s.plain_end()
        }) {
            return self.path_of(segment);
        }
        // Zero-width / synthetic anchor exactly here, else the
        // next segment's start, else the last segment.
        let next = self
            .counted
            .partition_point(|&i| self.segment(i).plain_start() < offset);
        // An element's path leads to the first character in it, so the end of a table cell
        // or a break behind other content of its element would lead back: such a segment
        // is passed over for the next one.
        let passed = next
            .checked_sub(1)
            .map(|previous| self.segment(self.counted[previous]).order);
        let ahead = self.counted[next..]
            .iter()
            .map(|&i| self.segment(i))
            .find(|s| s.is_text() || passed.is_none_or(|passed| passed < s.order));
        if let Some(segment) = ahead {
            return if segment.is_text() {
                self.text_components(segment, 0)
            } else {
                self.path_of(segment)
            };
        }
        // Only such segments are left: the end of the body stands behind them.
        if next < self.counted.len() {
            if let Some(end) = self.end_of_body() {
                return end;
            }
        }
        match self.counted.last().map(|&i| self.segment(i)) {
            Some(segment) if segment.is_text() => {
                self.text_components(segment, segment.plain_len())
            }
            Some(segment) => self.path_of(segment),
            None => Vec::new(),
        }
    }

    /// Follow the steps of `content`, and give the offset they lead to.
    fn follow(&self, content: &[Component]) -> Followed {
        let (steps, utf16) = match content.last() {
            Some(Component::Offset(offset) | Component::CountedBreak(offset)) => {
                (&content[..content.len() - 1], Some(*offset))
            }
            Some(Component::TextOffset { offset, .. }) => {
                (&content[..content.len() - 1], Some(*offset))
            }
            _ => (content, None),
        };
        let written: Option<Vec<(usize, Option<&str>)>> = steps
            .iter()
            .map(|component| match component {
                Component::Step { index, assertion } => Some((*index, assertion.as_deref())),
                _ => None,
            })
            .collect();
        let Some(written) = written else {
            return Followed {
                offset: self.plain.len,
                at_break: false,
                found: false,
                exact: false,
                moved_by_id: false,
                id_failed: false,
                id_element: None,
            };
        };
        if written.is_empty() {
            return Followed {
                offset: 0,
                at_break: false,
                found: true,
                exact: true,
                moved_by_id: false,
                id_failed: false,
                id_element: None,
            };
        }
        let walked = self.tree.walk(&written);
        let id_element = walked.id_element;
        let found = walked.node != CountNode::Missing;
        // A chunk can be read as several segments; take the one that holds the offset, or the
        // last one that starts in front of it.
        if let CountNode::Chunk(chunk) = walked.node {
            let chunk = chunk as u32;
            let from = self.by_chunk.partition_point(|&(c, _)| c < chunk);
            let text = self.tree.chunk_text(chunk as usize, &self.source);
            let within = utf16.map_or(0, |utf16| plain_within_text(text, utf16));
            let mut picked: Option<(&Segment, usize, usize)> = None;
            let mut inside_text = false;
            for &(_, i) in self.by_chunk[from..]
                .iter()
                .take_while(|&&(c, _)| c == chunk)
            {
                let segment = self.segment(i);
                let SegmentKind::Text { base, .. } = segment.kind else {
                    continue;
                };
                let base = base as usize;
                if picked.is_none() || base <= within {
                    let inside = within.saturating_sub(base).min(segment.plain_len());
                    picked = Some((segment, base, inside));
                    inside_text = base <= within && within <= base + segment.plain_len();
                    if within <= base + segment.plain_len() {
                        break;
                    }
                }
            }
            if let Some((segment, base, inside)) = picked {
                // 指す字が、この区切りの本文の字（数える字）か。
                let counts_it =
                    segment.counted && base <= within && within < base + segment.plain_len();
                // An offset past the text, or between the two halves of a surrogate
                // pair, is not a place of the text.
                let written_length = utf16.is_none_or(|u| is_boundary(text, u));
                return Followed {
                    offset: (segment.plain_start() + inside).min(self.plain.len),
                    at_break: utf16.is_some()
                        && counts_it
                        && matches!(text.chars().nth(within), Some('\n' | '\t')),
                    found,
                    exact: segment.counted && inside_text && written_length,
                    moved_by_id: walked.moved_by_id,
                    id_failed: walked.id_failed,
                    id_element,
                };
            }
        }
        // Element (or excluded text) target: first counted
        // segment at or after the target in document order wins;
        // a target inside an element resolves to its first text.
        let segment = self
            .counted
            .iter()
            .map(|&i| self.segment(i))
            .find(|s| s.order >= walked.order);
        let exact = match (walked.node, segment) {
            (CountNode::Element(element), Some(segment)) => {
                segment.order <= self.tree.element_end_order(element)
            }
            _ => false,
        };
        Followed {
            offset: segment.map_or(self.plain.len, |s| s.plain_start().min(self.plain.len)),
            at_break: false,
            found,
            exact,
            moved_by_id: walked.moved_by_id,
            id_failed: walked.id_failed,
            id_element,
        }
    }

    /// 本文が改行とタブを落としていたころの CFI は、その次の字を改行やタブの番号で書いている。
    ///
    /// 主張があるときは、主張の後ろが空白で始まらないのに解いた位置が空白なら、主張の言う字まで
    /// 送る。かっこの無い番号は、指す改行やタブが今の本文で空白 1 字に数えられていれば、
    /// その 1 字だけ送る。数えない改行やタブ（消えた物、空白の隣の物、`pre` の中の物）なら、
    /// 解いた位置がそのまま次の字になるので送らない。
    fn past_unasserted_space(&self, content: &[Component], located: &Located) -> usize {
        let offset = located.offset;
        let assertion = match content.last() {
            Some(Component::Offset(_)) => return offset + usize::from(located.at_break),
            Some(Component::TextOffset { before, after, .. }) => Assertion::new(before, after),
            _ => return offset,
        };
        let old = assertion.len() != assertion.split
            && !assertion.after_starts_with_space
            && assertion.matches_at(&self.plain, offset);
        if !old {
            return offset;
        }
        let rest = &self.plain.text[self.plain.byte_of(offset)..];
        offset
            + rest
                .chars()
                .zip(offset..)
                .take_while(|&(c, at)| is_space(c) && !self.spaces.adds(at))
                .count()
    }

    /// The plain-text offset the components inside the chapter lead to, or an
    /// error if the chapter has no such place.
    fn locate(&self, content: &[Component]) -> Result<Located> {
        // A further `!` leads into another document, which is not part of the chapter.
        if content.contains(&Component::Indirection) {
            return Err(Error::not_found("the CFI leads out of the chapter"));
        }
        let followed = self.follow(content);
        let mut offset = followed.offset;
        let mut found = followed.found;
        let mut relocated = followed.moved_by_id;
        let mut as_written = true;
        if let Some(Component::TextOffset {
            offset: written,
            before,
            after,
        }) = content.last()
        {
            let assertion = Assertion::new(before, after);
            if !assertion.is_empty() && !(found && assertion.matches_at(&self.plain, offset)) {
                as_written = false;
                // Text assertion relocation: the text around the point is not what the CFI
                // says (the book changed since the CFI was minted), so look for that text.
                // A short one that occurs more than once says too little to move by.
                // Where the path's last asserted `id` holds, the book has that element:
                // text is looked for inside it only, so that a repeated phrase elsewhere
                // does not take a position out of it.
                let within = followed.id_element.map(|e| self.plain_range(e));
                // A point at the head of a text node stands behind what parts it from the
                // text before; any other point stands in front of that.
                let search = assertion.search(&self.plain, offset, within, *written == 0);
                match (search.nearest, search.within) {
                    // The path is the one written for that place (a position inside a
                    // formula, say): the assertion only says which of its places.
                    (Some(pos), _)
                        if found && same_place(&self.components_for_offset(pos), content) =>
                    {
                        offset = pos;
                        as_written = true;
                    }
                    (_, Some(pos)) if assertion.len() >= LONG_ASSERTION || search.matches == 1 => {
                        offset = pos;
                        found = true;
                        relocated = true;
                    }
                    _ => {}
                }
            }
        }
        if !found {
            return Err(Error::not_found("the chapter has no such place"));
        }
        let how = if relocated {
            CfiMatch::Relocated
        } else if as_written
            && !followed.id_failed
            && (followed.exact || same_place(&self.components_for_offset(offset), content))
        {
            CfiMatch::Exact
        } else {
            CfiMatch::Snapped
        };
        Ok(Located {
            offset,
            at_break: followed.at_break && offset == followed.offset,
            how,
        })
    }

    /// The stretch of the plain text that an element's segments cover.
    fn plain_range(&self, element: usize) -> (usize, usize) {
        let first = self.tree.element_order(element);
        let last = self.tree.element_end_order(element);
        let from = self
            .by_order
            .partition_point(|&i| self.segment(i).order < first);
        let inside = self.by_order[from..]
            .iter()
            .map(|&i| self.segment(i))
            .take_while(|s| s.order <= last);
        inside
            .map(|s| (s.plain_start(), s.plain_end()))
            .reduce(|(start, end), (a, b)| (start.min(a), end.max(b)))
            .unwrap_or((0, 0))
    }

    /// Components addressing `plain_within` chars into a text segment.
    fn text_components(&self, segment: &Segment, plain_within: usize) -> Vec<Component> {
        let mut components = self.path_of(segment);
        if let SegmentKind::Text { chunk, base } = segment.kind {
            components.push(Component::Offset(utf16_offset_for_plain(
                self.tree.chunk_text(chunk as usize, &self.source),
                base as usize + plain_within,
            )));
        }
        components
    }
}

/// What [`ChapterMap::follow`] found.
struct Followed {
    offset: usize,
    /// [`Located::at_break`]。
    at_break: bool,
    /// The chapter has the place the steps name.
    found: bool,
    /// The steps and the offset name a place of the plain text as they are.
    exact: bool,
    moved_by_id: bool,
    /// A step's `id` matched nothing, so the place was found by the numbers.
    id_failed: bool,
    /// The deepest element of the path whose `id` is the one the step asserts.
    id_element: Option<usize>,
}

/// Whether two component paths name the same steps and offset.
fn same_place(a: &[Component], b: &[Component]) -> bool {
    let key = |c: &Component| match c {
        Component::Step { index, .. } => (0, *index),
        Component::Indirection => (1, 0),
        Component::Offset(offset)
        | Component::CountedBreak(offset)
        | Component::TextOffset { offset, .. } => (2, *offset),
    };
    a.iter().map(key).eq(b.iter().map(key))
}

/// An assertion this long (in characters, without white space) may move a position even when
/// it occurs more than once.
const LONG_ASSERTION: usize = 8;

/// The white space of XML, which assertions are compared without: the specification
/// collapses it, and the plain text drops line ends and adds its own between blocks.
fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

/// Adds `c` to asserted text, where a run of white space is one space.
fn push_collapsed(out: &mut Vec<char>, c: char, most: usize) {
    let c = if is_space(c) { ' ' } else { c };
    if out.len() < most && !(c == ' ' && out.last() == Some(&' ')) {
        out.push(c);
    }
}

/// A text assertion, ready to be compared with plain text.
struct Assertion {
    /// The text in front and behind, without white space.
    needle: Vec<char>,
    /// How many characters of `needle` stand in front of the point.
    split: usize,
    before_ends_with_space: bool,
    after_starts_with_space: bool,
}

impl Assertion {
    fn new(before: &str, after: &str) -> Self {
        let mut needle: Vec<char> = before.chars().filter(|&c| !is_space(c)).collect();
        let split = needle.len();
        needle.extend(after.chars().filter(|&c| !is_space(c)));
        Self {
            needle,
            split,
            before_ends_with_space: before.ends_with(is_space),
            after_starts_with_space: after.starts_with(is_space),
        }
    }

    fn is_empty(&self) -> bool {
        self.needle.is_empty()
    }

    fn len(&self) -> usize {
        self.needle.len()
    }

    /// Whether the text around `offset` is the asserted one. Reads only that far.
    fn matches_at(&self, plain: &Plain, offset: usize) -> bool {
        let byte = plain.byte_of(offset);
        let (before, after) = plain.text.split_at(byte);
        let solid = |c: &char| !is_space(*c);
        let (front, back) = self.needle.split_at(self.split);
        let mut behind = before.chars().rev().filter(solid);
        let mut ahead = after.chars().filter(solid);
        front.iter().rev().all(|&c| behind.next() == Some(c))
            && back.iter().all(|&c| ahead.next() == Some(c))
    }

    /// Every place of the asserted text, read once from the start: how many there are, the
    /// one nearest to `near`, and the nearest one inside `within`. Takes time linear in the
    /// chapter and in the assertion.
    ///
    /// A place can be written in more than one way where white space, or nothing but the
    /// end of a block, stands between the two sides. White space in the assertion says on
    /// which side the point is; without it, `starts_node` does.
    fn search(
        &self,
        plain: &Plain,
        near: usize,
        within: Option<(usize, usize)>,
        starts_node: bool,
    ) -> Search {
        let needle = &self.needle;
        // Knuth-Morris-Pratt: the longest proper border of every prefix of the needle.
        let mut border = vec![0usize; needle.len()];
        let mut k = 0;
        for i in 1..needle.len() {
            while k > 0 && needle[i] != needle[k] {
                k = border[k - 1];
            }
            if needle[i] == needle[k] {
                k += 1;
            }
            border[i] = k;
        }
        // The places of the last characters that are not white space, to turn a match back
        // into plain-text offsets.
        let mut recent = vec![0usize; needle.len() + 1];
        let mut solid = 0usize;
        let mut matched = 0usize;
        let mut count = 0usize;
        let mut nearest: Option<usize> = None;
        let mut nearest_within: Option<usize> = None;
        let chars = plain.text.chars().enumerate();
        // A match that ends in front of the point waits for the next character to know how
        // far the point may go.
        let mut open: Option<usize> = None;
        let mut take = |lo: usize, hi: usize| {
            let pos = if self.before_ends_with_space {
                hi
            } else if self.after_starts_with_space || !starts_node {
                lo
            } else {
                hi
            };
            count += 1;
            let closer = |best: Option<usize>| {
                best.is_none_or(|best| pos.abs_diff(near) < best.abs_diff(near))
            };
            if closer(nearest) {
                nearest = Some(pos);
            }
            if within.is_none_or(|(from, to)| from <= pos && pos <= to) && closer(nearest_within) {
                nearest_within = Some(pos);
            }
        };
        for (at, c) in chars {
            if is_space(c) {
                continue;
            }
            if let Some(lo) = open.take() {
                take(lo, at);
            }
            let ring = recent.len();
            recent[solid % ring] = at;
            solid += 1;
            while matched > 0 && (matched == needle.len() || needle[matched] != c) {
                matched = border[matched - 1];
            }
            if needle[matched] == c {
                matched += 1;
            }
            if matched != needle.len() {
                continue;
            }
            // The place of the `n`th character of this match.
            let place = |n: usize| recent[(solid - needle.len() + n) % recent.len()];
            if self.split == needle.len() {
                open = Some(at + 1);
            } else {
                let lo = if self.split > 0 {
                    place(self.split - 1) + 1
                } else if solid > needle.len() {
                    recent[(solid - needle.len() - 1) % recent.len()] + 1
                } else {
                    0
                };
                take(lo, place(self.split));
            }
        }
        if let Some(lo) = open {
            take(lo, plain.len);
        }
        Search {
            matches: count,
            nearest,
            within: nearest_within,
        }
    }
}

/// What [`Assertion::search`] found.
#[derive(Debug, PartialEq)]
struct Search {
    matches: usize,
    nearest: Option<usize>,
    within: Option<usize>,
}

/// Steps from the root element down to `element`.
fn element_components(tree: &CountTree, element: usize) -> Vec<Component> {
    tree.path(element)
        .into_iter()
        .map(|(index, id)| Component::Step {
            index,
            assertion: id.map(str::to_string),
        })
        .collect()
}

/// UTF-16 code-unit offset of the position after `plain_within`
/// chars of a chunk.
fn utf16_offset_for_plain(text: &str, plain_within: usize) -> usize {
    text.chars().take(plain_within).map(char::len_utf16).sum()
}

/// Whether `utf16_offset` falls between two characters of `text`, or at either end.
fn is_boundary(text: &str, utf16_offset: usize) -> bool {
    let mut utf16 = 0usize;
    for c in text.chars() {
        if utf16 >= utf16_offset {
            break;
        }
        utf16 += c.len_utf16();
    }
    utf16 == utf16_offset
}

/// Counted plain chars before a UTF-16 code-unit offset.
fn plain_within_text(text: &str, utf16_offset: usize) -> usize {
    let mut counted = 0usize;
    let mut utf16 = 0usize;
    for c in text.chars() {
        if utf16 >= utf16_offset {
            break;
        }
        utf16 += c.len_utf16();
        counted += 1;
    }
    counted
}

impl<'a> crate::book::Chapter<'a> {
    /// Read one chapter for converting many of its positions and CFIs. The
    /// book keeps the chapters it has read, so this is cheap to call again.
    ///
    /// ```
    /// use hayate_kumihan::{Book, CharOffset};
    ///
    /// let book = Book::from_html("<html><body><p>朝の海辺</p></body></html>", "作例")?;
    /// let chapter = book.chapter(0).expect("a chapter");
    /// // Made where it is needed, and not kept.
    /// let cfi = chapter.cfi()?.cfi_with_text(CharOffset::new(2), 16)?;
    /// let position = chapter.cfi()?.resolve(&cfi.expect("a CFI"))?;
    /// assert_eq!(position, CharOffset::new(2));
    /// # Ok::<(), hayate_kumihan::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Io`](crate::ErrorKind::Io): reading the chapter may succeed
    /// if tried again.
    /// [`ErrorKind::LimitExceeded`](crate::ErrorKind::LimitExceeded): the
    /// chapter is too large for CFIs, so keep positions alone.
    /// Other kinds: the chapter is broken.
    pub fn cfi(self) -> crate::Result<ChapterCfi<'a>> {
        self.book.chapter_cfi(self.index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{chapter_plain_text, BookParts, ChapterPart};
    use crate::error::ErrorKind;
    use crate::html::MAX_COUNT_DEPTH;

    /// The path of a CFI, without the text assertions the book's methods add.
    fn path_only(cfi: String) -> String {
        let mut out = String::new();
        let mut chars = cfi.chars().peekable();
        let mut after_offset = false;
        while let Some(c) = chars.next() {
            if c == '[' && after_offset {
                while let Some(c) = chars.next() {
                    match c {
                        '^' => drop(chars.next()),
                        ']' => break,
                        _ => {}
                    }
                }
                after_offset = false;
                continue;
            }
            after_offset = c == ':' || (after_offset && c.is_ascii_digit());
            out.push(c);
        }
        out
    }

    fn cfi_for_position(book: &Book, position: BookPosition) -> Option<String> {
        book.cfi_for_position(position).unwrap().map(path_only)
    }

    fn resolve_cfi(book: &Book, cfi: &str) -> Option<BookPosition> {
        book.resolve_cfi(cfi).ok()
    }

    fn cfi_for_range(book: &Book, start: BookPosition, end: BookPosition) -> Option<String> {
        book.cfi_for_range(BookRange::new(start, end))
            .unwrap()
            .map(path_only)
    }

    fn resolve_cfi_range(book: &Book, cfi: &str) -> Option<BookRange> {
        book.resolve_cfi_range(cfi).ok()
    }

    fn cfi_for_position_with_text_assertion(
        book: &Book,
        position: BookPosition,
        context_chars: usize,
    ) -> Option<String> {
        book.chapter_cfi(position.chapter_index)
            .ok()?
            .cfi_with_text(position.char_offset, context_chars)
            .unwrap()
    }

    #[test]
    fn the_map_of_a_chapter_full_of_ruby_stays_within_a_multiple_of_the_xhtml() {
        let paragraph = format!("<p>{}</p>\n", "<ruby>漢<rt>かん</rt></ruby>".repeat(20));
        let xhtml = format!(
            "<html><head><title>t</title></head><body>{}</body></html>",
            paragraph.repeat(200)
        );
        let chapter = crate::book::ChapterPart {
            href: "c.xhtml".into(),
            xhtml: xhtml.into(),
            ..Default::default()
        };
        let map = ChapterMap::build(&chapter, Arc::clone(&chapter.xhtml), None);
        // 章の写しと本文も合わせて、覚えに置く 1 章分。
        let held = chapter.xhtml.len() + map.heap_bytes();
        assert!(held <= 15 * chapter.xhtml.len(), "{held}");
    }

    fn numbered_book(chapters: usize) -> Book {
        BookParts {
            chapters: (0..chapters)
                .map(|i| ChapterPart {
                    href: format!("{i}.xhtml"),
                    xhtml: "<html><body><p>あ</p></body></html>".to_string().into(),
                    linear: true,
                    spine_index: i,
                    idref: Some(format!("c{i}")),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
        .into_book()
    }

    #[test]
    fn reading_one_chapter_looks_at_no_more_of_the_spine_in_a_longer_book() {
        let looks = |chapters: usize| {
            let book = numbered_book(chapters);
            SPINE_LOOKS.set(0);
            crate::location::CHAPTER_READS.set(0);
            book.chapter_cfi(1).unwrap();
            (crate::location::CHAPTER_READS.get(), SPINE_LOOKS.get())
        };
        assert_eq!(looks(300), looks(3));
    }

    #[test]
    fn a_chapter_over_the_size_the_positions_fit_in_has_no_cfi() {
        let book = numbered_book(2);
        let at = |chapter| BookPosition::new(chapter, CharOffset::new(0));
        let part = ChapterRange::new(0, TextRange::new(CharOffset::new(0), CharOffset::new(1)));
        MAX_BYTES.set(8);
        let error = book.chapter_cfi(0).unwrap_err();
        let position = book.cfi_for_position(at(0));
        let across = book.cfi_for_range(BookRange::new(at(0), at(1)));
        let within = book.cfi_for_chapter_range(part);
        MAX_BYTES.set(MAX_COUNT_BYTES);
        assert_eq!(error.kind(), ErrorKind::LimitExceeded);
        assert_eq!(position.unwrap(), None);
        assert_eq!(across.unwrap(), None);
        assert_eq!(within.unwrap(), None);
        assert!(book.chapter_cfi(0).is_ok());
    }

    fn kind_of(book: &Book, cfi: &str) -> ErrorKind {
        book.resolve_cfi(cfi).expect_err(cfi).kind()
    }

    #[test]
    fn a_cfi_that_cannot_be_read_and_a_place_the_book_lacks_are_told_apart() {
        let book = book();
        for bad in ["", "abc", "epubcfi(", "epubcfi(/6)", "epubcfi(/7/2!/4)"] {
            assert_eq!(kind_of(&book, bad), ErrorKind::InvalidInput, "{bad}");
        }
        let long = format!("epubcfi(/6/4!{})", "/4".repeat(MAX_CFI_BYTES));
        assert_eq!(kind_of(&book, &long), ErrorKind::InvalidInput);
        for missing in [
            // 本に無い章。
            "epubcfi(/6/100!/4/2/1:0)",
            "epubcfi(/6/2!/4/2/1:0)",
            // 無い要素、要素の無い所の下、字の区画の下、途中の奇数の段。
            "epubcfi(/6/4[chap01ref]!/4/100/1:0)",
            "epubcfi(/6/4[chap01ref]!/4/2/2/1:0)",
            "epubcfi(/6/4[chap01ref]!/4/3/2:0)",
            "epubcfi(/6/4[chap01ref]!/4/2/9:0)",
        ] {
            assert_eq!(kind_of(&book, missing), ErrorKind::NotFound, "{missing}");
        }
        // 字の無い区画は、隣の要素があれば指せる。
        for there in [
            "epubcfi(/6/4[chap01ref]!/4/1:0)",
            "epubcfi(/6/4[chap01ref]!/4/7:0)",
            "epubcfi(/6/4[chap01ref]!/4)",
            "epubcfi(/6/4[chap01ref])",
        ] {
            assert!(book.resolve_cfi(there).is_ok(), "{there}");
        }
        // 道が無くなっていても、前後の字があれば見つかる。
        let at = BookPosition::new(0, CharOffset::new(5));
        let cfi = cfi_for_position_with_text_assertion(&book, at, 4).unwrap();
        let drifted = cfi.replace("/4[para05]/", "/40/");
        assert_ne!(cfi, drifted);
        assert_eq!(book.resolve_cfi(&drifted).unwrap(), at);
    }

    /// `html` の無い章では、最初の要素の外にある物を、その要素の子として続きの段で指す。
    /// 前にある物の数は、後ろの物の段を変えない。
    #[test]
    fn steps_behind_the_first_element_do_not_count_what_stands_in_front() {
        let mut book = book();
        book.chapters[0].xhtml = "<meta/><link/><div>あ</div><p>い</p>".to_string().into();
        let at = BookPosition::new(0, CharOffset::new(2));
        let cfi = book.cfi_for_position(at).unwrap().unwrap();
        assert_eq!(cfi, "epubcfi(/6/4[chap01ref]!/4/1:0[あ,い])");
        assert_eq!(book.resolve_cfi(&cfi).unwrap(), at);
    }

    fn html_chapter(body: &str) -> Book {
        one_chapter(format!("<html><head></head><body>{body}</body></html>"))
    }

    fn plain_of(book: &Book) -> Vec<char> {
        chapter_plain_text(&book.chapters[0]).chars().collect()
    }

    /// 塊ごとに数える数え方は、1 字ずつ数えるのと同じ所で切れる。
    #[test]
    fn counting_characters_by_blocks_cuts_where_decoding_does() {
        for text in [
            "a".repeat(200),
            "a朝𠮷é".repeat(40),
            format!("a{}", "朝".repeat(100)),
        ] {
            for characters in 0..=text.chars().count() + 1 {
                let decoded = text
                    .char_indices()
                    .nth(characters)
                    .map_or(text.len(), |(byte, _)| byte);
                assert_eq!(bytes_of_chars(&text, characters), decoded, "{characters}");
            }
        }
    }

    fn resolved_offset(book: &Book, cfi: &str) -> Option<usize> {
        resolve_cfi(book, cfi).map(|at| at.char_offset.get())
    }

    /// 仕様は、主張の字を要素の境を無視して文書から取り、空白の並びを 1 つの空白にする。
    /// 本文が足す改行は入れず、本文が落とした空白は空白として入れる。
    #[test]
    fn a_text_assertion_has_the_white_space_of_the_document() {
        let asserted = |body: &str, offset: usize| {
            let book = html_chapter(body);
            let at = BookPosition::new(0, CharOffset::new(offset));
            let cfi = cfi_for_position_with_text_assertion(&book, at, 8).unwrap();
            assert_eq!(resolve_cfi(&book, &cfi), Some(at), "{cfi}");
            cfi.rsplit_once('[')
                .unwrap()
                .1
                .trim_end_matches("])")
                .to_string()
        };
        // ブロックの間に空白が無ければ、つながる。
        assert_eq!(asserted("<p>朝だ</p><p>夕だ</p>", 3), "朝だ,夕だ");
        // 字下げや改行は、空白 1 つ。どちら側かは位置で決まる。
        assert_eq!(asserted("<p>朝だ</p>\n  <p>夕だ</p>", 3), "朝だ ,夕だ");
        assert_eq!(asserted("<p>朝だ</p>\n  <p>夕だ</p>", 2), "朝だ, 夕だ");
        // 段落の頭と終わりの空白。
        assert_eq!(asserted("<p>朝だ\n</p><p>\n  夕だ</p>", 3), "朝だ ,夕だ");
        assert_eq!(asserted("<p>朝だ\n</p><p>\n  夕だ</p>", 2), "朝だ, 夕だ");
        // 段落の中の行末と、並んだ空白。
        assert_eq!(asserted("<p>a  b c</p>", 1), "a, b c");
        // `pre` の改行は本文の字だが、主張の中では文書の空白と同じに比べる。
        assert_eq!(asserted("<pre>四\n\n五</pre>", 1), "四, 五");
        assert_eq!(asserted("<pre>四\n\n五</pre>", 2), "四 , 五");
        // `br` は文書の字ではない。
        assert_eq!(asserted("<p>朝<br/>夕</p>", 1), "朝,夕");
        // 要素の境は無視する（仕様の形の文書）。
        assert_eq!(asserted("<p>xxx<em>yyy</em>0123</p>", 3), "xxx,yyy0123");
    }

    /// 前の段落を足しても消しても、後ろへ足しても、全部の位置が元の字の所へ戻る。
    #[test]
    fn a_text_assertion_brings_every_position_back_after_the_chapter_changed() {
        const PREFACE: &str = "<p>前書きの段落</p>";
        for body in [
            "<p>朝だよ今日は</p><p>夕だね明日も</p>",
            "<p>朝だよ今日は</p>\n  <p>夕だね明日も</p>",
            "<p>朝が来て<br/>夕が来る</p>",
            "<p>朝だよ今日は\n</p><p>\n  夕だね明日も</p>",
            "<p><b>朝だよ</b><i>今日は</i></p><p><b>夕だね</b>\n<i>明日も</i></p>",
        ] {
            let original = html_chapter(body);
            let length = plain_of(&original).len();
            for preface in [PREFACE.to_string(), format!("{PREFACE}\n")] {
                let grown = html_chapter(&format!("{preface}{body}"));
                let shift = plain_of(&grown).len() - length;
                let longer = html_chapter(&format!("{body}<p>後書きの段落</p>"));
                for offset in 0..=length {
                    // 段落を消す向きは、主張が消す段落にかからない位置と長さで確かめる。
                    let removed =
                        (offset >= 3).then_some((&grown, offset + shift, &original, offset, 3));
                    for (from, from_offset, to, to_offset, context) in [
                        Some((&original, offset, &grown, offset + shift, 16)),
                        removed,
                        Some((&original, offset, &longer, offset, 16)),
                    ]
                    .into_iter()
                    .flatten()
                    {
                        let at = BookPosition::new(0, CharOffset::new(from_offset));
                        let cfi = cfi_for_position_with_text_assertion(from, at, context).unwrap();
                        // 章の端の位置などは、章が同じでも戻らないので除く。
                        if resolved_offset(from, &cfi) != Some(from_offset) {
                            continue;
                        }
                        // 章の端は、足した段落との境になるので除く。
                        if offset == length {
                            continue;
                        }
                        assert_eq!(
                            resolved_offset(to, &cfi),
                            Some(to_offset),
                            "{body:?} {preface:?} {offset} {cfi:?}"
                        );
                    }
                }
            }
        }
    }

    /// ほかの読み手が仕様のとおりに書いた CFI は、道がずれていても、主張の字で元の位置へ戻る。
    #[test]
    fn a_text_assertion_of_the_specification_finds_its_place_when_the_path_drifted() {
        let tight = html_chapter("<p>朝だよ今日は</p><p>夕だね明日も</p>");
        for (cfi, offset) in [
            ("/4/40/1:0[朝だよ今日は,夕だね明日も]", 7),
            ("/4/40/1:6[朝だよ今日は,夕だね明日も]", 6),
        ] {
            let cfi = format!("epubcfi(/6/4[chap01ref]!{cfi})");
            assert_eq!(resolved_offset(&tight, &cfi), Some(offset), "{cfi}");
        }
    }

    /// 前の版が書いた文字列。保存してある CFI の戻り先は変わらない。
    #[test]
    fn text_assertions_written_by_earlier_versions_resolve_to_the_same_places() {
        let written: &[(&str, &[(&str, usize)])] = &[
            (
                "<p>朝だよ今日は</p><p>夕だね明日も</p>",
                &[
                    ("/4/2/1:6[朝だよ今日は,\n夕だね明日も]", 6),
                    ("/4/4/1:0[朝だよ今日は\n,夕だね明日も]", 7),
                    ("/4/4/1:2[だよ今日は\n夕だ,ね明日も]", 9),
                ],
            ),
            (
                "<p>朝が来て<br/>夕が来る</p>",
                &[
                    ("/4/2/1:4[朝が来て,\n夕が来る]", 4),
                    ("/4/2/3:0[朝が来て\n,夕が来る]", 5),
                ],
            ),
            (
                "<p>一行目は\n二行目です</p>\n  <p>夜になる</p>",
                &[
                    ("/4/2/1:3[一行目,は二行目です\n夜]", 3),
                    ("/4/2/1:5[一行目は,二行目です\n夜に]", 4),
                    ("/4/4/1:0[目は二行目です\n,夜になる]", 10),
                ],
            ),
        ];
        for (body, cfis) in written {
            let book = html_chapter(body);
            for (cfi, offset) in *cfis {
                let cfi = format!("epubcfi(/6/4[chap01ref]!{cfi})");
                assert_eq!(resolved_offset(&book, &cfi), Some(*offset), "{cfi:?}");
                // 道がずれていても、主張の字で同じ所へ戻る。
                let drifted = cfi.replacen("!/4/", "!/4/40/", 1);
                assert_eq!(
                    resolved_offset(&book, &drifted),
                    Some(*offset),
                    "{drifted:?}"
                );
            }
        }
    }

    #[test]
    fn a_chapter_cfi_answers_like_the_one_call_entries() {
        fn send_and_sync<T: Send + Sync>() {}
        send_and_sync::<ChapterCfi<'_>>();

        for book in [book(), book_with_rules()] {
            for (index, chapter) in book.chapters.iter().enumerate() {
                let cfis = book.chapter_cfi(index).unwrap();
                assert_eq!(cfis.chapter_index(), index);
                let len = chapter_plain_text(chapter).chars().count();
                for offset in (0..=len + 1).map(CharOffset::new) {
                    let at = BookPosition::new(index, offset);
                    let cfi = book.cfi_for_position(at).unwrap();
                    assert_eq!(
                        cfis.cfi_with_text(offset, STORED_CONTEXT_CHARS).unwrap(),
                        cfi
                    );
                    let cfi = cfi.unwrap();
                    assert_eq!(
                        cfis.resolve(&cfi).unwrap(),
                        book.resolve_cfi(&cfi).unwrap().char_offset
                    );
                    let range = TextRange::new(offset, CharOffset::new(len));
                    let ranged = book
                        .cfi_for_chapter_range(ChapterRange::new(index, range))
                        .unwrap();
                    assert_eq!(
                        cfis.cfi_for_range_with_text(range, STORED_CONTEXT_CHARS)
                            .unwrap(),
                        ranged
                    );
                    let ranged = ranged.unwrap();
                    let back = cfis.resolve_range(&ranged).unwrap();
                    let whole = book.resolve_cfi_range(&ranged).unwrap();
                    assert_eq!(whole.start(), BookPosition::new(index, back.start()));
                    assert_eq!(whole.end(), BookPosition::new(index, back.end()));
                }
            }
        }
        let book = book();
        let first = book.chapter_cfi(0).unwrap();
        let other = book
            .cfi_for_position(BookPosition::new(1, CharOffset::new(1)))
            .unwrap()
            .unwrap();
        assert_eq!(
            first.resolve(&other).unwrap_err().kind(),
            ErrorKind::NotFound
        );
        assert_eq!(
            book.chapter_cfi(2).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }

    fn book() -> Book {
        let chapter = |href: &str, xhtml: &str, spine_index: usize, idref: &str| ChapterPart {
            href: href.to_string(),
            xhtml: xhtml.to_string().into(),
            linear: true,
            spine_index,
            itemref_id: Some(idref.to_string()),
            ..Default::default()
        };
        BookParts {
            title: "CFIの本".to_string(),
            chapters: vec![
                chapter(
                    "OEBPS/chap1.xhtml",
                    r#"<html><head><title>一</title></head><body id="body01"><h1>第一章</h1><p id="para05">彼は<ruby>漢字<rt>かんじ</rt></ruby>を書いた。😀次の文。</p><p>海が見えた。</p></body></html>"#,
                    1,
                    "chap01ref",
                ),
                chapter(
                    "OEBPS/chap2.xhtml",
                    r#"<html><body><p>第二章の本文です。</p></body></html>"#,
                    3,
                    "chap02ref",
                ),
            ],
            spine_cfi_step: 6,
            ..Default::default()
        }.into_book()
    }

    /// 罫線（`<hr>`）のまわりの本。期待する CFI は、EPUB CFI の決まりどおりに XHTML の木から
    /// 手で数えた値（`body` は `html` の 2 番目の要素なので `/4`、要素の子は偶数、文字の節は
    /// `/1`・`/3`…）。位置の数え方（core の文字数）から作った値ではない。
    fn book_with_rules() -> Book {
        let chapter = |xhtml: &str, spine_index: usize, idref: &str| ChapterPart {
            href: format!("OEBPS/{idref}.xhtml"),
            xhtml: xhtml.to_string().into(),
            linear: true,
            spine_index,
            itemref_id: Some(idref.to_string()),
            ..Default::default()
        };
        let head = "<head><title>x</title></head>";
        BookParts {
            chapters: vec![
                chapter(
                    &format!("<html>{head}<body><p>あいう</p><hr/><p>えおか</p></body></html>"),
                    0,
                    "a",
                ),
                chapter(
                    &format!("<html>{head}<body><p>す</p><hr/><hr/><p>た</p></body></html>"),
                    1,
                    "b",
                ),
                chapter(
                    &format!("<html>{head}<body><p>の<hr/>ひ</p></body></html>"),
                    2,
                    "c",
                ),
                chapter(
                    &format!("<html>{head}<body><hr/><p>き</p></body></html>"),
                    3,
                    "d",
                ),
            ],
            spine_cfi_step: 6,
            ..Default::default()
        }
        .into_book()
    }

    #[test]
    fn cfi_around_an_hr_follows_the_dom() {
        let book = book_with_rules();
        // (章, 字, core の位置, 期待する CFI)
        let cases = [
            (0, 'あ', 0, "epubcfi(/6/2[a]!/4/2/1:0)"),
            (0, 'う', 2, "epubcfi(/6/2[a]!/4/2/1:2)"),
            (0, 'え', 4, "epubcfi(/6/2[a]!/4/6/1:0)"),
            (0, 'か', 6, "epubcfi(/6/2[a]!/4/6/1:2)"),
            (1, 'す', 0, "epubcfi(/6/4[b]!/4/2/1:0)"),
            (1, 'た', 2, "epubcfi(/6/4[b]!/4/8/1:0)"),
            (2, 'の', 0, "epubcfi(/6/6[c]!/4/2/1:0)"),
            (2, 'ひ', 1, "epubcfi(/6/6[c]!/4/2/3:0)"),
            (3, 'き', 0, "epubcfi(/6/8[d]!/4/4/1:0)"),
        ];
        for (chapter, ch, offset, expected) in cases {
            let plain: Vec<char> = chapter_plain_text(&book.chapters[chapter])
                .chars()
                .collect();
            assert_eq!(plain[offset], ch, "章 {chapter} の {offset} 字目");
            assert_eq!(
                cfi_for_position(&book, BookPosition::new(chapter, CharOffset::new(offset)))
                    .as_deref(),
                Some(expected),
                "{ch}"
            );
            assert_eq!(
                resolve_cfi(&book, expected),
                Some(BookPosition {
                    chapter_index: chapter,
                    char_offset: CharOffset::new(offset),
                    object_index: None,
                }),
                "{expected}"
            );
        }
    }

    #[test]
    fn a_cfi_made_before_hr_added_no_characters_still_resolves() {
        // 罫線が字を足していたころは、罫線より後ろの字の CFI が、どれも本文の端
        // （`/4/6/1:3`）になっていた。その形の CFI は、今も落ちずに、CFI が指す本文の位置に解ける。
        let book = book_with_rules();
        assert_eq!(
            resolve_cfi(&book, "epubcfi(/6/2[a]!/4/6/1:3)"),
            Some(BookPosition {
                chapter_index: 0,
                char_offset: CharOffset::new(7),
                object_index: None,
            })
        );
        for old in [
            "epubcfi(/6/4[b]!/4/8/1:3)",
            "epubcfi(/6/6[c]!/4/2/3:2)",
            "epubcfi(/6/8[d]!/4/4/1:3)",
            "epubcfi(/6/2[a]!/4/6/1:99)",
        ] {
            let resolved = resolve_cfi(&book, old).expect(old);
            let end = chapter_plain_text(&book.chapters[resolved.chapter_index])
                .chars()
                .count();
            assert!(resolved.char_offset.get() <= end, "{old}");
        }
    }

    #[test]
    fn cfi_text_assertion_roundtrips_and_relocates() {
        let book = book();
        let plain = chapter_plain_text(&book.chapters[0]);
        let offset = plain.chars().position(|c| c == '海').expect("umi");
        let cfi = cfi_for_position_with_text_assertion(
            &book,
            BookPosition::new(0, CharOffset::new(offset)),
            4,
        )
        .expect("cfi");
        assert!(cfi.contains('[') && cfi.contains(','), "{cfi}");
        assert_eq!(
            resolve_cfi(&book, &cfi),
            Some(BookPosition {
                chapter_index: 0,
                char_offset: CharOffset::new(offset),
                object_index: None,
            })
        );
        // Drifted numeric offset: the assertion relocates to
        // the asserted context.
        let colon = cfi.rfind(':').expect("offset");
        let bracket = cfi.rfind('[').expect("assertion");
        let drifted = format!("{}:0{}", &cfi[..colon], &cfi[bracket..]);
        assert_eq!(
            resolve_cfi(&book, &drifted),
            Some(BookPosition {
                chapter_index: 0,
                char_offset: CharOffset::new(offset),
                object_index: None,
            }),
            "drifted {drifted}"
        );
    }

    #[test]
    fn cfi_roundtrips_every_plain_offset() {
        let book = book();
        for (ci, chapter) in book.chapters.iter().enumerate() {
            let plain = chapter_plain_text(chapter);
            for offset in 0..=plain.chars().count() {
                let cfi = cfi_for_position(&book, BookPosition::new(ci, CharOffset::new(offset)))
                    .expect("cfi");
                let resolved = resolve_cfi(&book, &cfi).expect("resolves");
                assert_eq!(
                    resolved,
                    BookPosition {
                        chapter_index: ci,
                        char_offset: CharOffset::new(offset),
                        object_index: None,
                    },
                    "offset {offset} cfi {cfi} plain {plain:?}"
                );
            }
        }
    }

    #[test]
    fn cfi_uses_spine_position_id_assertions_and_utf16() {
        let book = book();
        let plain = chapter_plain_text(&book.chapters[0]);
        // Spine index 1 (a cover item precedes it) -> step /4.
        let start = cfi_for_position(&book, BookPosition::new(0, CharOffset::new(0))).unwrap();
        assert!(
            start.starts_with("epubcfi(/6/4[chap01ref]!/4[body01]/"),
            "{start}"
        );
        // Offset just after the emoji: UTF-16 units, not chars.
        let emoji = plain.chars().position(|c| c == '😀').unwrap();
        let cfi =
            cfi_for_position(&book, BookPosition::new(0, CharOffset::new(emoji + 1))).unwrap();
        assert!(cfi.ends_with(":7)"), "{cfi}");
        assert_eq!(
            resolve_cfi(&book, &cfi).unwrap().char_offset,
            CharOffset::new(emoji + 1)
        );
        // External CFI with text assertion and side bias parses.
        let external = "epubcfi(/6/4[chap01ref]!/4[body01]/4[para05]/1:2[彼は,漢字;s=b])";
        let resolved = resolve_cfi(&book, external).unwrap();
        assert_eq!(resolved.chapter_index, 0);
        assert_eq!(
            plain.chars().nth(resolved.char_offset.get()),
            Some('漢'),
            "plain {plain:?} resolved {resolved:?}"
        );
        // Full fragment URI form.
        let uri = format!("book.epub#{start}");
        assert_eq!(
            resolve_cfi(&book, &uri).unwrap().char_offset,
            CharOffset::new(0)
        );
    }

    #[test]
    fn cfi_range_roundtrips() {
        let book = book();
        let plain = chapter_plain_text(&book.chapters[0]);
        let sea = plain.chars().position(|c| c == '海').unwrap();
        let range = BookRange::new(
            BookPosition {
                chapter_index: 0,
                char_offset: CharOffset::new(sea),
                object_index: None,
            },
            BookPosition {
                chapter_index: 0,
                char_offset: CharOffset::new(sea + 3),
                object_index: None,
            },
        );
        let cfi = cfi_for_range(&book, range.start(), range.end()).unwrap();
        assert_eq!(resolve_cfi_range(&book, &cfi), Some(range), "{cfi}");
        // Across chapters.
        let cross = BookRange::new(
            BookPosition {
                chapter_index: 0,
                char_offset: CharOffset::new(sea),
                object_index: None,
            },
            BookPosition {
                chapter_index: 1,
                char_offset: CharOffset::new(3),
                object_index: None,
            },
        );
        let cfi = cfi_for_range(&book, cross.start(), cross.end()).unwrap();
        assert_eq!(resolve_cfi_range(&book, &cfi), Some(cross), "{cfi}");
        // Backwards endpoints are ordered.
        let cfi = cfi_for_range(&book, cross.end(), cross.start()).unwrap();
        assert_eq!(resolve_cfi_range(&book, &cfi), Some(cross), "{cfi}");
    }

    #[test]
    fn malformed_cfi_is_none_not_panic() {
        let book = book();
        for bad in [
            "",
            "epubcfi(",
            "epubcfi(/6)",
            "epubcfi(/6/4!/4/2:99999999999)",
            "epubcfi(/6/4!/4/2[unclosed)",
            "epubcfi(/6/999999!/4/2:0)",
            "javascript:alert(1)",
            &format!("epubcfi(/6/4!{})", "/2".repeat(600)),
            &"x".repeat(9000),
        ] {
            assert_eq!(resolve_cfi(&book, bad), None, "{bad:.60}");
        }
        let missing = book.cfi_for_position(BookPosition::new(99, CharOffset::new(0)));
        assert_eq!(missing.unwrap_err().kind(), ErrorKind::InvalidInput);
    }

    /// 隠す指定があっても、CFI の段は元の XHTML の木で数える。
    #[test]
    fn hidden_elements_are_counted_as_steps() {
        let head =
            "<head><style>.gone { display: none } .unseen { visibility: hidden }</style></head>";
        for hidden in [
            "<p class=\"gone\">隠</p>",
            "<p class=\"unseen\">隠</p>",
            "<p style=\"display: none\">隠</p>",
            "<p hidden=\"hidden\">隠</p>",
        ] {
            let xhtml = format!("<html>{head}<body>{hidden}<p>後ろ</p></body></html>");
            let book = BookParts {
                chapters: vec![ChapterPart {
                    href: "a.xhtml".to_string(),
                    xhtml: xhtml.into(),
                    linear: true,
                    ..Default::default()
                }],
                spine_cfi_step: 6,
                ..Default::default()
            }
            .into_book();
            let plain = chapter_plain_text(&book.chapters[0]);
            let offset = plain.chars().position(|c| c == 'ろ').unwrap();
            let position = at(0, offset);
            let cfi = book
                .chapter_cfi(0)
                .unwrap()
                .cfi_for(position.char_offset)
                .unwrap()
                .unwrap();
            assert_eq!(cfi, "epubcfi(/6/2!/4/4/1:1)", "{hidden}");
            assert_eq!(book.resolve_cfi(&cfi).unwrap(), position, "{hidden}");
        }
    }

    /// 5 字の章を 3 つ並べた本（各章の本文は `<p>` 1 つ）。
    fn three_chapter_book() -> Book {
        let chapter = |href: &str, text: &str, spine_index: usize| ChapterPart {
            href: href.to_string(),
            xhtml: format!("<html><body><p>{text}</p></body></html>").into(),
            linear: true,
            spine_index,
            ..Default::default()
        };
        BookParts {
            chapters: vec![
                chapter("OEBPS/chap1.xhtml", "あいうえお", 0),
                chapter("OEBPS/chap2.xhtml", "かきくけこ", 1),
                chapter("OEBPS/chap3.xhtml", "さしすせそ", 2),
            ],
            ..Default::default()
        }
        .into_book()
    }

    fn at(chapter_index: usize, char_offset: usize) -> BookPosition {
        BookPosition {
            chapter_index,
            char_offset: CharOffset::new(char_offset),
            object_index: None,
        }
    }

    fn range(start: usize, end: usize) -> TextRange {
        TextRange::new(CharOffset::new(start), CharOffset::new(end))
    }

    #[test]
    fn chapter_ranges_split_a_range_across_chapters() {
        let book = three_chapter_book();
        let spanning = BookRange::new(at(0, 3), at(2, 2));
        assert_eq!(
            spanning.chapter_ranges(&book).unwrap().ranges,
            vec![
                ChapterRange::new(0, range(3, 5)),
                ChapterRange::new(1, range(0, 5)),
                ChapterRange::new(2, range(0, 2))
            ]
        );
        let inside = BookRange::new(at(1, 1), at(1, 4));
        assert_eq!(
            inside.chapter_ranges(&book).unwrap().ranges,
            vec![ChapterRange::new(1, range(1, 4))]
        );
    }

    #[test]
    fn chapter_ranges_read_a_backwards_range_from_its_earlier_end() {
        let book = three_chapter_book();
        let backwards = BookRange::new(at(2, 2), at(0, 3));
        let forwards = BookRange::new(at(0, 3), at(2, 2));
        assert_eq!(
            backwards.chapter_ranges(&book).unwrap().ranges,
            forwards.chapter_ranges(&book).unwrap().ranges
        );
        let same_chapter = BookRange::new(at(1, 4), at(1, 1));
        assert_eq!(
            same_chapter.chapter_ranges(&book).unwrap().ranges,
            vec![ChapterRange::new(1, range(1, 4))]
        );
    }

    #[test]
    fn chapter_ranges_clamp_offsets_and_skip_empty_pieces() {
        let book = three_chapter_book();
        // A range inside one chapter is given back as it is.
        let inside = BookRange::new(at(0, 2), at(0, 99));
        assert_eq!(
            inside.chapter_ranges(&book).unwrap().ranges,
            vec![ChapterRange::new(0, range(2, 99))]
        );
        // A start past the chapter's end stops at the end.
        let past_end = BookRange::new(at(0, 99), at(1, 2));
        assert_eq!(
            past_end.chapter_ranges(&book).unwrap().ranges,
            vec![ChapterRange::new(1, range(0, 2))]
        );
        // A start at the end of its chapter leaves nothing in that chapter.
        let from_end = BookRange::new(at(0, 5), at(1, 2));
        assert_eq!(
            from_end.chapter_ranges(&book).unwrap().ranges,
            vec![ChapterRange::new(1, range(0, 2))]
        );
        // An empty range, and a range in a chapter the book does not have.
        let empty = BookRange::new(at(1, 2), at(1, 2));
        assert!(empty.chapter_ranges(&book).unwrap().ranges.is_empty());
        let missing = BookRange::new(at(1, 3), at(7, 1));
        assert_eq!(
            missing.chapter_ranges(&book).unwrap().ranges,
            vec![
                ChapterRange::new(1, range(3, 5)),
                ChapterRange::new(2, range(0, 5))
            ]
        );
    }

    /// 空の表のセルを深く入れ子にした章。深さの上限（256 段）を超える。
    fn nested_empty_tables(depth: usize) -> Book {
        let mut xhtml = String::from("<html><body><p>あ</p>");
        xhtml.push_str(&"<table><tr><td>".repeat(depth));
        xhtml.push_str(&"</td></tr></table>".repeat(depth));
        xhtml.push_str("<p>い</p></body></html>");
        BookParts {
            chapters: vec![ChapterPart {
                href: "OEBPS/deep.xhtml".to_string(),
                xhtml: xhtml.into(),
                linear: true,
                spine_index: 0,
                idref: Some("deep".to_string()),
                ..Default::default()
            }],
            spine_cfi_step: 6,
            ..Default::default()
        }
        .into_book()
    }

    /// 深さの上限を超えた章では、CFI を作れる位置は、読み戻すと同じ位置へ戻り、
    /// 戻らない位置では CFI を作らない（別の位置へ戻る CFI を渡さない）。
    #[test]
    fn a_cfi_in_a_chapter_nested_beyond_the_cap_returns_to_its_position_or_is_not_made() {
        let depth = MAX_COUNT_DEPTH + 44;
        let book = nested_empty_tables(depth);
        let total = chapter_plain_text(&book.chapters[0]).chars().count();
        let mut made = 0;
        let mut refused = 0;
        let probes = (0..=total)
            .filter(|o| *o < 6 || *o % 37 == 0 || *o + 40 >= total)
            .collect::<Vec<_>>();
        for offset in probes {
            let position = BookPosition::new(0, CharOffset::new(offset));
            match cfi_for_position(&book, position) {
                Some(cfi) => {
                    made += 1;
                    assert_eq!(
                        resolve_cfi(&book, &cfi),
                        Some(position),
                        "offset {offset} cfi {cfi}"
                    );
                }
                None => refused += 1,
            }
        }
        assert!(made > 0, "the first paragraph must still get a CFI");
        assert!(
            refused > 0,
            "the chapter has positions that cannot round-trip"
        );
    }

    fn one_chapter(xhtml: String) -> Book {
        let mut book = book();
        book.chapters[0].xhtml = xhtml.into();
        book
    }

    fn all_cfis(book: &Book) -> Vec<Option<String>> {
        let len = chapter_plain_text(&book.chapters[0]).chars().count();
        (0..=len)
            .map(|offset| cfi_for_position(book, BookPosition::new(0, CharOffset::new(offset))))
            .collect()
    }

    /// XML は読むときに `\r\n` と単独の `\r` を `\n` 1 つにする（XML 1.0 の 2.11）ので、行末の書き方が
    /// 違うだけの章には同じ CFI を出す。
    #[test]
    fn line_ends_are_counted_as_xml_reads_them() {
        let lf = "<html><head></head><body><p>一行目\n二行目\n\n三行目</p><pre>四\n五</pre>\
                  <p><![CDATA[六\n七]]>八</p></body></html>";
        let expected = all_cfis(&one_chapter(lf.to_string()));
        assert!(expected
            .iter()
            .flatten()
            .any(|cfi| cfi.ends_with("/4/2/1:5)")));
        for end in ["\r\n", "\r"] {
            let book = one_chapter(lf.replace('\n', end));
            assert_eq!(all_cfis(&book), expected, "{end:?}");
        }
    }

    /// 文字の主張の中の `;`・`,` などは、`^` を付けて書いた字で、区切りではない。
    #[test]
    fn a_text_assertion_keeps_the_characters_that_are_written_with_a_circumflex() {
        let book = one_chapter(
            "<html><head></head><body><p>abc; def, [x] (y) ^ z=w; end, abc; d</p></body></html>"
                .to_string(),
        );
        let len = chapter_plain_text(&book.chapters[0]).chars().count();
        for offset in 0..=len {
            let at = BookPosition::new(0, CharOffset::new(offset));
            let cfi = cfi_for_position_with_text_assertion(&book, at, 8).unwrap();
            assert_eq!(resolve_cfi(&book, &cfi), Some(at), "{cfi}");
            // 道の数を崩しても、主張の字で同じ位置へ戻る。
            let drifted = cfi.replace("/4/2/1:", "/4/2/9:");
            assert_ne!(drifted, cfi);
            assert_eq!(resolve_cfi(&book, &drifted), Some(at), "{drifted}");
        }
    }

    /// 数式の中から始まる範囲は数式の頭から始める。点は数式の後ろへ寄るが、範囲の始まりを後ろへ
    /// 寄せると数式が範囲から落ちる。
    #[test]
    fn a_range_that_starts_inside_a_formula_keeps_the_formula() {
        let book = one_chapter(
            "<html><head></head><body><p>前<math><mi>a</mi><mi>b</mi><mi>c</mi></math>後</p>\
             </body></html>"
                .to_string(),
        );
        assert_eq!(chapter_plain_text(&book.chapters[0]), "前abc後");
        let at = |offset| BookPosition::new(0, CharOffset::new(offset));
        for start in [2, 3] {
            let cfi = cfi_for_range(&book, at(start), at(5)).unwrap();
            assert_eq!(resolve_cfi(&book, &cfi), Some(at(1)), "{cfi}");
        }
    }

    fn resolved(book: &Book, cfi: &str) -> (usize, CfiMatch) {
        let answer = book.chapter_cfi(0).unwrap().resolve_detailed(cfi).unwrap();
        (answer.range.start().get(), answer.how)
    }

    /// 番号の指す要素の `id` が主張と違うときは、その `id` の要素が 1 つなら、そこから続ける。
    #[test]
    fn a_step_whose_id_moved_is_followed_by_the_id() {
        let book = one_chapter(
            "<html><head></head><body><p>まえ</p><p id=\"a\">あいう</p><p id=\"d\">か</p>\
             <p id=\"d\">き</p></body></html>"
                .to_string(),
        );
        let prefix = "epubcfi(/6/4[chap01ref]!/4";
        let exact = format!("{prefix}/4[a]/1:1)");
        assert_eq!(resolved(&book, &exact), (4, CfiMatch::Exact));
        for moved in ["/2[a]/1:1", "/40[a]/1:1", "/8[a]/1:1"] {
            let cfi = format!("{prefix}{moved})");
            assert_eq!(resolved(&book, &cfi), (4, CfiMatch::Relocated), "{cfi}");
        }
        // 章に 2 つある `id` と、無い `id` は使わない。番号のまま引くが、書かれたとおりではない。
        let twice = format!("{prefix}/2[d]/1:1)");
        assert_eq!(resolved(&book, &twice), (1, CfiMatch::Snapped));
        let none = format!("{prefix}/40[z]/1:0)");
        assert_eq!(kind_of(&book, &none), ErrorKind::NotFound);
    }

    #[test]
    fn a_text_assertion_is_compared_without_white_space_and_moves_only_when_it_says_enough() {
        let book = one_chapter(
            "<html><head></head><body><p>one two\nthree four</p><p>two</p></body></html>"
                .to_string(),
        );
        let plain = chapter_plain_text(&book.chapters[0]);
        assert_eq!(plain, "one two three four\ntwo");
        let prefix = "epubcfi(/6/4[chap01ref]!/4/2/1";
        // 文書の改行は、主張でも本文でも空白 1 つ。
        assert_eq!(
            resolved(&book, &format!("{prefix}:8[one two ,three])")),
            (8, CfiMatch::Exact)
        );
        // 合わない主張で、本に無い字を言うものは、道の指す所のまま。
        assert_eq!(
            resolved(&book, &format!("{prefix}:3[zzz])")),
            (3, CfiMatch::Snapped)
        );
        // 短く、2 か所に合う主張では移らない。1 か所なら移る。
        assert_eq!(
            resolved(&book, &format!("{prefix}:1[two])")),
            (1, CfiMatch::Snapped)
        );
        assert_eq!(
            resolved(&book, &format!("{prefix}:1[four])")),
            (18, CfiMatch::Relocated)
        );
        // 長い主張は、2 か所に合っても、近い方へ移る。
        let long = one_chapter(
            "<html><head></head><body><p>abcdefghij.abcdefghij.</p></body></html>".to_string(),
        );
        assert_eq!(
            resolved(&long, &format!("{prefix}:20[abcdefgh])")),
            (19, CfiMatch::Relocated)
        );
    }

    /// 主張の探し方（1 度読むだけ）が、全部の位置を 1 つずつ比べる素朴な探し方と同じ答えを返す。
    #[test]
    fn the_search_agrees_with_comparing_at_every_place() {
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = move |bound: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % bound as u64) as usize
        };
        const CHARS: &[char] = &['a', 'a', 'a', 'b', 'あ', ' ', '\n'];
        let word = |next: &mut dyn FnMut(usize) -> usize, most: usize| -> String {
            (0..next(most + 1))
                .map(|_| CHARS[next(CHARS.len())])
                .collect()
        };
        let mut matched = 0;
        for _ in 0..20_000 {
            let text = word(&mut next, 40);
            let (before, after) = (word(&mut next, 4), word(&mut next, 4));
            let assertion = Assertion::new(&before, &after);
            if assertion.is_empty() {
                continue;
            }
            let plain = Plain::new(Arc::from(text.as_str()));
            let chars: Vec<char> = text.chars().collect();
            let near = next(chars.len() + 1);
            let starts_node = next(2) == 0;
            let solid = |from: &[char]| -> Vec<char> {
                from.iter().copied().filter(|&c| !is_space(c)).collect()
            };
            // 合う位置は、間の空白を挟んで何通りも書ける。空白でない字の境目ごとに 1 つ数える。
            let mut places: Vec<(usize, Vec<usize>)> = Vec::new();
            for pos in 0..=chars.len() {
                let (front, back) = (solid(&chars[..pos]), solid(&chars[pos..]));
                let ok = front.ends_with(&assertion.needle[..assertion.split])
                    && back.starts_with(&assertion.needle[assertion.split..]);
                assert_eq!(assertion.matches_at(&plain, pos), ok, "{text:?} {pos}");
                if ok {
                    match places.last_mut() {
                        Some((boundary, at)) if *boundary == front.len() => at.push(pos),
                        _ => places.push((front.len(), vec![pos])),
                    }
                }
            }
            let expected = places
                .iter()
                .map(|(_, at)| {
                    let (low, high) = (at[0], at[at.len() - 1]);
                    if assertion.before_ends_with_space {
                        high
                    } else if assertion.after_starts_with_space {
                        low
                    } else if starts_node {
                        high
                    } else {
                        low
                    }
                })
                .min_by_key(|pos| pos.abs_diff(near));
            let Search {
                matches: count,
                nearest: found,
                ..
            } = assertion.search(&plain, near, None, starts_node);
            assert_eq!(count, places.len(), "{text:?} {before:?} {after:?}");
            assert_eq!(
                found.map(|p| p.abs_diff(near)),
                expected.map(|p| p.abs_diff(near)),
                "{text:?} {before:?} {after:?} {near}"
            );
            matched += usize::from(count > 1);
        }
        assert!(matched > 500, "{matched}");
    }

    /// 同じ字の続く長い章で、長い主張が合わなくても、時間は章の長さに比例し、主張の長さは掛からない。
    /// 位置ごとに主張を比べ直しても章の長さには比例するので、大きさの比でなく、短い主張との比で確かめる。
    #[test]
    fn a_long_assertion_against_one_repeated_letter_takes_linear_time() {
        let plain = Plain::new(Arc::from("a".repeat(200_000)));
        let time = |assertion_letters: usize| {
            let assertion = Assertion::new(&"a".repeat(assertion_letters), "b");
            let stopwatch = crate::test_scaling::Stopwatch::start();
            assert_eq!(assertion.search(&plain, 0, None, false).matches, 0);
            stopwatch.elapsed()
        };
        crate::test_scaling::assert_within_factor(
            "同じ字の続く章の長い主張",
            4.0,
            || time(1000),
            || time(10),
        );
    }

    #[test]
    fn many_cfis_resolve_like_one_at_a_time() {
        let book = book();
        let mut cfis: Vec<String> = Vec::new();
        for offset in [0, 3, 7] {
            for chapter in [1, 0] {
                let at = BookPosition::new(chapter, CharOffset::new(offset));
                cfis.push(book.cfi_for_position(at).unwrap().unwrap());
            }
        }
        let across = BookRange::new(at(0, 2), BookPosition::new(1, CharOffset::new(3)));
        cfis.push(book.cfi_for_range(across).unwrap().unwrap());
        cfis.push("epubcfi(/6/100!/4/2/1:0)".to_string());
        cfis.push("nonsense".to_string());
        let answers = book.resolve_cfis(&cfis);
        assert_eq!(answers.len(), cfis.len());
        for (cfi, answer) in cfis.iter().zip(&answers) {
            match (answer, book.resolve_cfi_range(cfi)) {
                (Ok(answer), Ok(range)) => {
                    assert_eq!(answer.range, range, "{cfi}");
                    assert_eq!(answer.how, CfiMatch::Exact, "{cfi}");
                }
                (Err(a), Err(b)) => assert_eq!(a.kind(), b.kind(), "{cfi}"),
                other => panic!("{cfi}: {other:?}"),
            }
        }
        // 番号がずれても `id` で見つかる章は、そう知らせる。
        let renumbered = cfis[1].replacen("/6/4[", "/6/8[", 1);
        assert_eq!(resolved(&book, &renumbered), (0, CfiMatch::Relocated));
        let with_text = book
            .chapter_cfi(0)
            .unwrap()
            .cfi_for_range_with_text(TextRange::new(CharOffset::new(2), CharOffset::new(6)), 4)
            .unwrap()
            .unwrap();
        // 両端に、章の字の主張が付く。
        assert!(
            with_text.contains("第一") && with_text.contains("漢字"),
            "{with_text}"
        );
        assert_eq!(
            book.resolve_cfi_range(&with_text).unwrap().start(),
            at(0, 2)
        );
    }

    /// 自分で出した CFI は、どの位置でも書いたとおりに解ける。
    #[test]
    fn a_cfi_this_library_writes_resolves_exactly() {
        let chapters = [
            "<p>彼は<ruby>漢字<rt>かんじ</rt></ruby>を<q>引く</q>。</p><table><tr><td>甲</td>\
             <td/></tr></table><p><math><mi>x</mi></math><br/><input value=\"v\"/>\
             <img src=\"a.png\"/></p><hr/><pre>一\n二</pre>",
            "<q>a</q><p/><div><q/></div>",
        ];
        for body in chapters {
            let book = one_chapter(format!("<html><head></head><body>{body}</body></html>"));
            let chapter = book.chapter_cfi(0).unwrap();
            for offset in 0..=chapter_plain_text(&book.chapters[0]).chars().count() {
                for cfi in [
                    chapter.cfi_for(CharOffset::new(offset)).unwrap().unwrap(),
                    chapter
                        .cfi_with_text(CharOffset::new(offset), 6)
                        .unwrap()
                        .unwrap(),
                ] {
                    let answer = chapter.resolve_detailed(&cfi).unwrap();
                    assert_eq!(answer.how, CfiMatch::Exact, "{body} {offset} {cfi}");
                }
            }
        }
    }

    /// 同じ章の位置を続けて CFI にして読み戻すと、章の解析は 1 回。複数のスレッドから引いても同じ答え。
    #[test]
    fn a_chapter_is_read_once_for_positions_asked_one_by_one() {
        let book = book();
        let convert = |book: &Book| -> Vec<String> {
            (0..3)
                .map(|offset| {
                    let position = BookPosition::new(0, CharOffset::new(offset));
                    let cfi = book.cfi_for_position(position).unwrap().unwrap();
                    assert_eq!(book.resolve_cfi(&cfi).unwrap(), position);
                    cfi
                })
                .collect()
        };
        crate::location::CHAPTER_READS.with(|reads| reads.set(0));
        let alone = convert(&book);
        assert_eq!(crate::location::CHAPTER_READS.with(std::cell::Cell::get), 1);
        std::thread::scope(|scope| {
            let threads: Vec<_> = (0..4).map(|_| scope.spawn(|| convert(&book))).collect();
            for thread in threads {
                assert_eq!(thread.join().unwrap(), alone);
            }
        });
    }

    #[test]
    fn highlights_split_by_chapter_read_each_chapter_once() {
        let book = book();
        let chapters = book.chapters.len();
        assert!(chapters >= 2);
        let cfis: Vec<String> = (0..1000)
            .map(|i| {
                let range = TextRange::new(CharOffset::new(i % 3), CharOffset::new(i % 3 + 2));
                book.cfi_for_chapter_range(ChapterRange::new(i % chapters, range))
                    .unwrap()
                    .unwrap()
            })
            .collect();
        // 写しは章の読みの覚えを共有するので、作り直した本で読みを数える。
        let mut book = self::book();
        crate::location::CHAPTER_READS.with(|reads| reads.set(0));
        let ranges: Vec<ChapterRange> = book
            .resolve_cfis(&cfis)
            .into_iter()
            .flat_map(|answer| answer.unwrap().range.chapter_ranges(&book).unwrap().ranges)
            .collect();
        assert_eq!(ranges.len(), 1000);
        assert_eq!(
            crate::location::CHAPTER_READS.with(std::cell::Cell::get),
            chapters
        );
        book.chapters.clear();
    }

    #[test]
    fn a_chapter_that_ends_in_added_characters_ends_where_it_is_said_to() {
        for body in [
            "<p>ab</p><br/>",
            "<p>ab<br/></p>",
            "ab<br/>",
            "<p>ab<br/></p>\n",
            "<table><tr><td>ab</td></tr></table>",
            "<table><tr><td>ab</td><td/></tr></table>\n",
            "<div><p>ab</p><p><br/><br/></p></div>",
            "<p>ab<math><mi>x</mi><mi>y</mi></math></p>",
            "<p>ab<input value=\"cd\"/></p>",
        ] {
            let book = one_chapter(format!("<html><head></head><body>{body}</body></html>"));
            let len = chapter_plain_text(&book.chapters[0]).chars().count();
            let cfi = cfi_for_position(&book, at(0, len)).unwrap();
            assert_eq!(resolve_cfi(&book, &cfi), Some(at(0, len)), "{body}: {cfi}");
            assert_eq!(
                resolved(&book, &cfi),
                (len, CfiMatch::Exact),
                "{body}: {cfi}"
            );
        }
    }

    #[test]
    fn a_position_inside_a_long_formula_is_written_where_its_path_leads() {
        let book = one_chapter(
            "<html><head></head><body><p>これは式の前の文です<math><mi>abcdefgh</mi></math>\
             そして式の後の文が続きます</p></body></html>"
                .to_string(),
        );
        let chapter = book.chapter_cfi(0).unwrap();
        let len = chapter_plain_text(&book.chapters[0]).chars().count();
        for offset in 0..=len {
            let cfi = chapter
                .cfi_with_text(CharOffset::new(offset), 16)
                .unwrap()
                .unwrap();
            let (_, how) = resolved(&book, &cfi);
            assert_eq!(how, CfiMatch::Exact, "{offset}: {cfi}");
        }
    }

    #[test]
    fn an_assertion_does_not_take_a_position_out_of_the_element_its_id_names() {
        let book = one_chapter(
            "<html><head></head><body><p id=\"a\">ここは書き換えた段落の本文です</p>\
             <p id=\"b\">同じ言い回しが何度も出てくる</p></body></html>"
                .to_string(),
        );
        // The path holds; the text it asserts now stands in the other paragraph only.
        let cfi = "epubcfi(/6/4!/4/2[a]/1:3[同じ言い回しが何,度も出てくる])";
        assert_eq!(resolved(&book, cfi), (3, CfiMatch::Snapped));
        // Without the `id`, the assertion moves the position there.
        let cfi = "epubcfi(/6/4!/4/2/1:3[同じ言い回しが何,度も出てくる])";
        assert_eq!(resolved(&book, cfi).1, CfiMatch::Relocated);
    }

    #[test]
    fn what_the_book_does_not_have_is_not_an_exact_match() {
        let book = one_chapter(
            "<html><head></head><body><p id=\"a\">本文😀です</p></body></html>".to_string(),
        );
        assert_eq!(
            resolved(&book, "epubcfi(/6/4!/4/2[a]/1:2)"),
            (2, CfiMatch::Exact)
        );
        assert_eq!(
            resolved(&book, "epubcfi(/6/4!/4/2[z]/1:2)"),
            (2, CfiMatch::Snapped)
        );
        assert_eq!(
            resolved(&book, "epubcfi(/6/4[z]!/4/2/1:2)"),
            (2, CfiMatch::Snapped)
        );
        // Between the two halves of a surrogate pair.
        assert_eq!(
            resolved(&book, "epubcfi(/6/4!/4/2/1:3)").1,
            CfiMatch::Snapped
        );
        assert_eq!(
            resolved(&book, "epubcfi(/6/4!/4/2/1:4)"),
            (3, CfiMatch::Exact)
        );
        // A time or a point of an image is read past.
        for tail in ["~23.5", "@50:50", "~3@1.5:2", "@50:50[;s=a]"] {
            let cfi = format!("epubcfi(/6/4!/4/2{tail})");
            assert_eq!(resolved(&book, &cfi).0, 0, "{cfi}");
        }
        assert_eq!(
            kind_of(&book, "epubcfi(/4/4!/4/2/1:0)"),
            ErrorKind::InvalidInput
        );
        assert_eq!(
            kind_of(&book, "epubcfi(/6/4!/4/2!/4/2:0)"),
            ErrorKind::NotFound
        );
    }

    /// Chapters with characters that the DOM does not hold, to take every
    /// position of back and forth.
    const UNWRITTEN: &[&str] = &[
        "<table><tr><td><p>あ</p></td><td>い</td></tr></table>",
        "<table><tr><td>あ<br/></td><td>い</td></tr></table>",
        "<table><tr><td><div><p>あ</p></div></td><td></td><td>う</td></tr></table><p>後</p>",
        "<table><tr><td></td><td></td></tr><tr><td><table><tr><td><p>内</p></td></tr></table></td><td>外</td></tr></table>",
        "<p>前</p><table><tr><td><ul><li>一</li><li>二</li></ul></td></tr></table>",
        "<p>a<br/>b<br/></p><hr/><p><br/></p><p><img src=\"x.png\"/></p><p></p><p>c</p>",
        "<p>前<math><mfrac><mi>a</mi><mn>2</mn></mfrac></math></p><p>後</p>",
        "<ul><li><p>あ</p></li><li>い<ol><li>う</li></ol></li></ul><blockquote><p>え</p></blockquote>",
        "<p><q>引</q>と<ruby>漢<rt>かん</rt></ruby></p><table><tr><td><hr/></td><td><img src=\"x.png\"/></td></tr></table>",
    ];

    /// Whether `from` and `to` name the same place to look at: nothing but the
    /// breaks and blanks that the DOM does not hold stands between them.
    fn same_look(plain: &[char], from: usize, to: usize) -> bool {
        from <= to && plain[from..to].iter().all(|c| c.is_whitespace())
    }

    #[test]
    fn every_position_comes_back_to_itself_or_to_the_same_look_behind_it() {
        let mut bad = Vec::new();
        for body in UNWRITTEN {
            let book = BookParts {
                chapters: vec![ChapterPart {
                    href: "c.xhtml".to_string(),
                    xhtml: format!("<html><body>{body}</body></html>").into(),
                    linear: true,
                    ..Default::default()
                }],
                ..Default::default()
            }
            .into_book();
            let plain: Vec<char> = chapter_plain_text(&book.chapters[0]).chars().collect();
            let cfi = book.chapter_cfi(0).unwrap();
            // Positions inside a formula move on to what follows it.
            let formula = |offset: usize| cfi.paths.map.formula_around(offset).is_some();
            let same = |offset: usize, back: usize| {
                same_look(&plain, offset, back) || (formula(offset) && back > offset)
            };
            for offset in 0..=plain.len() {
                let at = CharOffset::new(offset);
                for written in [cfi.cfi_for(at).unwrap(), cfi.cfi_with_text(at, 16).unwrap()] {
                    let written = written.unwrap();
                    let back = cfi.resolve(&written).unwrap().get();
                    if !same(offset, back) {
                        bad.push(format!("{body}: {offset} -> {back} {written}"));
                    }
                }
            }
            for start in 0..=plain.len() {
                for end in start..=plain.len() {
                    let range = TextRange::new(CharOffset::new(start), CharOffset::new(end));
                    let written = cfi.cfi_for_range(range).unwrap().unwrap();
                    let back = cfi.resolve_range(&written).unwrap();
                    let (a, b) = (back.start().get(), back.end().get());
                    let start_ok = same(start, a) || (formula(start) && a < start);
                    if !(start_ok && same(end, b)) {
                        bad.push(format!("{body}: {start}..{end} -> {a}..{b} {written}"));
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{} bad\n{}", bad.len(), bad.join("\n"));
    }

    #[test]
    fn many_cfis_name_the_chapters_that_one_at_a_time_names() {
        for numbered in [false, true] {
            let mut book = Book::default();
            for i in 0..6 {
                book.chapters.push(crate::book::ChapterPart {
                    href: format!("{i}.xhtml"),
                    xhtml: "<html><head></head><body><p>本文です。</p></body></html>"
                        .to_string()
                        .into(),
                    // 同じ番号、同じ id の章と、`itemref` の id と `idref` がぶつかる章を置く。
                    spine_index: if numbered { i / 2 } else { 0 },
                    itemref_id: (i % 3 != 0).then(|| format!("i{}", i / 3)),
                    idref: Some(format!("i{}", i % 2)),
                    ..Default::default()
                });
            }
            let mut cfis = Vec::new();
            for step in [2, 4, 6, 12, 40] {
                for id in ["", "[i0]", "[i1]", "[none]"] {
                    cfis.push(format!("epubcfi(/6/{step}{id}!/4/2/1:2)"));
                }
            }
            for (cfi, many) in cfis.iter().zip(book.resolve_cfis(&cfis)) {
                // 1 件だけの呼び出しは、表を作らずに章を頭から探す。
                let one = book.resolve_cfis(&[cfi]).remove(0);
                let answer = many.ok().map(|a| (a.range, a.how));
                assert_eq!(answer, one.ok().map(|a| (a.range, a.how)), "{cfi}");
                assert_eq!(
                    answer.map(|a| a.0),
                    book.resolve_cfi_range(cfi).ok(),
                    "{cfi}"
                );
            }
        }
    }

    /// 同じ id の `itemref` を持つ章が 2 つあるときは、章を 1 つ読んだ形（[`ChapterCfi`]）でも
    /// 本をじかに読む形でも、先の章を指す。
    #[test]
    fn the_first_of_two_chapters_of_one_id_is_named() {
        let mut book = Book::default();
        for i in 0..3 {
            let chapter = crate::book::ChapterPart {
                href: format!("{i}.xhtml"),
                xhtml: "<html><head></head><body><p>本文です。</p></body></html>"
                    .to_string()
                    .into(),
                spine_index: i,
                itemref_id: (i > 0).then(|| "same".to_string()),
                ..Default::default()
            };
            book.chapters.push(chapter);
        }
        let cfi = "epubcfi(/6/6[same]!/4/2/1:2)";
        let found = book.resolve_cfis(&[cfi]).remove(0).unwrap();
        assert_eq!(found.range.start().chapter_index, 1);
        assert_eq!(found.how, CfiMatch::Relocated);
        assert!(book.chapter_cfi(1).unwrap().resolve(cfi).is_ok());
        assert!(book.chapter_cfi(2).unwrap().resolve(cfi).is_err());
    }
}
