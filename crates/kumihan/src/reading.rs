//! Reading-experience helpers built on the core types:
//! spread (two-page) placement, reading progress, page-number
//! labels and dictionary-lookup context. All pure functions over
//! [`Book`] / [`Page`], so hosts can call them without the
//! layout engine.

use crate::assist::char_cuts;
use crate::book::{Book, NonLinear, PageProgressionDirection, PageSpreadSide};
use crate::chapter_cache::Admit;
use crate::control::{stop_if_cancelled, CancelToken};
use crate::display::{Page, Rect};
use crate::location::{moved_page, pages_among, PageBounds};
use crate::pagination::ChapterSpans;
use crate::search::UnreadChapter;
use crate::{BookPosition, ChapterRange, CharOffset, TextRange, WritingMode};

// ---------------------------------------------------------------- spread

/// Parameters for [`spread_layout`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct SpreadOptions {
    /// Width of one page.
    pub page_width: f32,
    /// Height of one page.
    pub page_height: f32,
    /// Gap between the two pages at the gutter.
    pub gutter: f32,
    /// Show the first page (cover) alone before pairing starts.
    pub cover_alone: bool,
    /// Which way the pages turn. With `Rtl` the first page of a pair is on
    /// the right.
    pub direction: PageProgressionDirection,
}

impl Default for SpreadOptions {
    fn default() -> Self {
        Self {
            page_width: 1200.0,
            page_height: 1600.0,
            gutter: 0.0,
            cover_alone: true,
            direction: PageProgressionDirection::Rtl,
        }
    }
}

/// One page placed in a spread, a scrolled strip or a viewport. The calls of
/// this module and of [`fixed_layout`](crate::fixed_layout) both answer with
/// it.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct PagePlacement {
    /// Index of the page: into the laid-out page list for
    /// [`spread_layout`], into
    /// [`Book::fixed_layout_pages`](crate::Book::fixed_layout_pages) for the
    /// fixed-layout calls.
    pub page_index: usize,
    /// Where the page goes, in the coordinates of the spread or viewport.
    pub rect: Rect,
    /// The half the page is put on, or [`PageSpreadSide::Center`] for a page
    /// that is alone in the middle or in a strip. The two sets of calls differ
    /// for a page that is alone in its spread: [`spread_layout`] keeps it on
    /// its half, while the fixed-layout calls centre it.
    pub side: PageSpreadSide,
    /// Factor from the page's own size to [`rect`](PagePlacement::rect).
    /// [`spread_layout`] places pages at their size, so it answers 1.
    pub scale: f32,
}

/// One spread: up to two facing pages.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Spread {
    /// Index of the spread, counted from 0.
    pub index: usize,
    /// Page shown on the left, if any.
    pub left_page: Option<usize>,
    /// Page shown on the right, if any.
    pub right_page: Option<usize>,
    /// The pages of the spread with their positions.
    pub placements: Vec<PagePlacement>,
}

/// Pair `page_count` pages into spreads. With `cover_alone`,
/// page 0 stands alone on the opening side (right for
/// right-to-left books, left otherwise) and pairing starts at
/// page 1; the final spread may hold a single page.
pub fn spread_layout(page_count: usize, options: &SpreadOptions) -> Vec<Spread> {
    let rtl = options.direction.is_rtl();
    let placement = |page_index: usize, left: bool| PagePlacement {
        page_index,
        rect: Rect::new(
            if left {
                0.0
            } else {
                options.page_width + options.gutter
            },
            0.0,
            options.page_width,
            options.page_height,
        ),
        side: if left {
            PageSpreadSide::Left
        } else {
            PageSpreadSide::Right
        },
        scale: 1.0,
    };
    let mut spreads = Vec::new();
    let mut next = 0usize;
    if options.cover_alone && page_count > 0 {
        // Cover alone on the opening side.
        let left = !rtl;
        spreads.push(Spread {
            index: 0,
            left_page: if left { Some(0) } else { None },
            right_page: if left { None } else { Some(0) },
            placements: vec![placement(0, left)],
        });
        next = 1;
    }
    while next < page_count {
        let first = next;
        let second = (next + 1 < page_count).then_some(next + 1);
        // In reading order the first page of a pair sits on the
        // opening side: right for RTL, left for LTR.
        let (left_page, right_page) = if rtl {
            (second, Some(first))
        } else {
            (Some(first), second)
        };
        let mut placements = vec![placement(first, !rtl)];
        if let Some(second) = second {
            placements.push(placement(second, rtl));
        }
        spreads.push(Spread {
            index: spreads.len(),
            left_page,
            right_page,
            placements,
        });
        next += 2;
    }
    spreads
}

/// Index of the spread containing `page_index`, if any.
pub fn spread_for_page(spreads: &[Spread], page_index: usize) -> Option<usize> {
    spreads
        .iter()
        .position(|s| s.left_page == Some(page_index) || s.right_page == Some(page_index))
}

// ---------------------------------------------------------------- progress

/// Reading position expressed as fractions and character counts. It depends
/// only on the book; page numbers are in [`PageProgress`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct ReadingProgress {
    /// The position, with the offset clamped to the end of its chapter.
    pub position: BookPosition,
    /// 0.0..=1.0 within the chapter.
    pub chapter_fraction: f32,
    /// 0.0..=1.0 across the whole book (the chapters in the
    /// reading flow, see [`NonLinear`]).
    pub book_fraction: f32,
    /// Characters before the position in reading order.
    pub chars_before: usize,
    /// Total characters in the chapters of the reading flow.
    pub total_chars: usize,
    /// Characters after the position in the reading flow.
    pub remaining_chars: usize,
    /// The chapters that could not be read, in reading order. Their
    /// characters are not counted in the numbers above.
    pub unread: Vec<UnreadChapter>,
}

/// Page numbers of a position in a list of laid-out pages, from
/// [`BookPosition::page_progress_in`]. The indices start at 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct PageProgress {
    /// Page holding the position.
    pub page_index: usize,
    /// Pages in the list: the pages of the book when the list holds the whole
    /// book, those of one chapter when it holds only that chapter.
    pub total_pages: usize,
    /// Pages after the current one.
    pub remaining_pages: usize,
    /// Index of the page among the pages of its chapter.
    pub chapter_page_index: usize,
    /// Pages of the chapter.
    pub chapter_total_pages: usize,
    /// Pages of the chapter after the current one.
    pub chapter_remaining_pages: usize,
}

impl BookPosition {
    /// The page numbers of this position in `pages`, on the page that
    /// [`BookPosition::page_in`] finds. `None` when no page of the position's
    /// chapter is in the list.
    pub fn page_progress_in(&self, pages: &[Page]) -> Option<PageProgress> {
        let page_index = self.page_in(pages)?;
        let chapter = self.chapter_index;
        let in_chapter = |pages: &[Page]| {
            pages
                .iter()
                .filter(|page| page.range().chapter_index() == chapter)
                .count()
        };
        let chapter_page_index = in_chapter(&pages[..page_index]);
        let chapter_remaining_pages = in_chapter(&pages[page_index + 1..]);
        Some(PageProgress {
            page_index,
            total_pages: pages.len(),
            remaining_pages: pages.len() - 1 - page_index,
            chapter_page_index,
            chapter_total_pages: chapter_page_index + 1 + chapter_remaining_pages,
            chapter_remaining_pages,
        })
    }
}

impl Book {
    /// Progress at `position`. Character
    /// counts use chapter plain text (ruby readings excluded),
    /// matching every other offset in this crate.
    ///
    /// `non_linear` says how `linear="no"` chapters are counted. Pass the
    /// value used for [`crate::LayoutSettings::non_linear`] when the book is
    /// also laid out, so the character totals and the page counts describe
    /// the same chapters. With [`NonLinear::OutOfFlow`], the default, they do not count
    /// toward the book total. With [`NonLinear::InFlow`] every chapter counts,
    /// and a position inside a non-linear chapter adds its offset to
    /// `chars_before` like any other.
    ///
    /// # Errors
    ///
    /// When reading a chapter that has to be counted fails in a way that may
    /// succeed if tried again ([`ErrorKind::Io`](crate::ErrorKind::Io));
    /// [`Error::chapter_index`](crate::Error::chapter_index) says which. A chapter
    /// that is broken counts as empty and is listed in [`ReadingProgress::unread`].
    pub fn reading_progress(
        &self,
        position: BookPosition,
        non_linear: NonLinear,
    ) -> crate::Result<ReadingProgress> {
        self.reading_progress_inner(position, non_linear, None)
    }

    /// [`Book::reading_progress`] that stops when `cancel` is cancelled. It looks at the
    /// token before each chapter it reads, so the chapter being read is
    /// finished first, and a cancellation that comes during the last one may
    /// be too late.
    ///
    /// # Errors
    ///
    /// Those of [`Book::reading_progress`], and
    /// [`ErrorKind::Cancelled`](crate::ErrorKind::Cancelled).
    pub fn reading_progress_with(
        &self,
        position: BookPosition,
        non_linear: NonLinear,
        cancel: &CancelToken,
    ) -> crate::Result<ReadingProgress> {
        self.reading_progress_inner(position, non_linear, Some(cancel))
    }

    fn reading_progress_inner(
        &self,
        position: BookPosition,
        non_linear: NonLinear,
        cancel: Option<&CancelToken>,
    ) -> crate::Result<ReadingProgress> {
        crate::book::guard(|| {
            let (chapter_index, char_offset) = (position.chapter_index, position.char_offset);
            stop_if_cancelled(cancel)?;
            let mut unread = Vec::new();
            let mut chapter_len = 0usize;
            let mut chars_before = 0usize;
            let mut total_chars = 0usize;
            for (i, chapter) in self.chapters.iter().enumerate() {
                stop_if_cancelled(cancel)?;
                let counted = non_linear.includes_linear(chapter.linear);
                // 位置の章は、流れの外でも章の中の割合に長さが要る。
                if !counted && i != chapter_index {
                    continue;
                }
                let len = self.chapter_chars_or_note(i, &mut unread)?;
                if i == chapter_index {
                    chapter_len = len;
                }
                if !counted {
                    continue;
                }
                total_chars += len;
                if i < chapter_index {
                    chars_before += len;
                }
            }
            let char_offset = char_offset.min(CharOffset::new(chapter_len));
            let current_linear = self
                .chapters
                .get(chapter_index)
                .map(|c| non_linear.includes_linear(c.linear))
                .unwrap_or(false);
            if current_linear {
                chars_before += char_offset.get();
            }
            Ok(ReadingProgress {
                position: BookPosition::new(chapter_index, char_offset),
                chapter_fraction: if chapter_len > 0 {
                    char_offset.get() as f32 / chapter_len as f32
                } else {
                    0.0
                },
                book_fraction: if total_chars > 0 {
                    chars_before as f32 / total_chars as f32
                } else {
                    0.0
                },
                chars_before,
                total_chars,
                remaining_chars: total_chars.saturating_sub(chars_before),
                unread,
            })
        })
    }
}

// ---------------------------------------------------------------- page labels

/// Where a page label came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize),
    serde(rename_all = "kebab-case")
)]
pub enum PageLabelSource {
    /// Print page number from the EPUB page-list (incremented
    /// numerically between listed breaks when possible).
    Print,
    /// Sequential number (1-based) because no print number
    /// applies.
    Sequential,
}

/// Display label for one laid-out page.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct PageLabel {
    /// Index of the page in the laid-out page list.
    pub page_index: usize,
    /// The label to show.
    pub label: String,
    /// The page-list label this derives from, when any.
    pub print_label: Option<String>,
    /// Where the label came from.
    pub source: PageLabelSource,
}

impl Book {
    /// Labels for `pages`: print page numbers from the book's
    /// page-list where declared (numeric labels increment across
    /// unlisted pages), sequential numbers elsewhere.
    ///
    /// # Errors
    ///
    /// When reading a chapter that has pages and entries of the page list fails in
    /// a way that may succeed if tried again; no page is labelled then, and a
    /// caller that goes on shows its own numbers. A broken chapter has its entries
    /// at its start.
    pub fn page_labels(&self, pages: &[Page]) -> crate::Result<Vec<PageLabel>> {
        // 移した字は、印の数だけ引くので、並べた範囲から引く。
        let moved = if pages.iter().any(|page| !page.moved.is_empty()) {
            ChapterSpans::of(pages).moved
        } else {
            Vec::new()
        };
        labels_of(self, pages.iter().map(PageBounds::of), |chapter, offset| {
            if moved.is_empty() {
                return None;
            }
            let from = pages.partition_point(|page| page.chapter_index < chapter);
            let len = pages[from..].partition_point(|page| page.chapter_index == chapter);
            moved_page(&moved, from..from + len, offset)
        })
    }
}

/// [`Book::page_labels`] の中身。ページは境の並びで受け取る。ページ割りの記録からも引く。
/// `moved` は、その字を移して置いたページ（[`crate::location::MovedText`]）。
pub(crate) fn labels_of(
    book: &Book,
    pages: impl Iterator<Item = PageBounds> + Clone,
    moved: impl Fn(usize, CharOffset) -> Option<usize>,
) -> crate::Result<Vec<PageLabel>> {
    // `id` の位置を引くために章を読むのは、ページのある章と、そのページより前で項目のある
    // 最も近い章（最初のページの番号はそこの最後の項目で決まる）だけ。ほかの章の項目は
    // 章の番号で比べる。
    let listed: std::collections::BTreeSet<usize> = book
        .page_list
        .iter()
        .filter_map(|entry| entry.chapter_index)
        .collect();
    let mut needed = std::collections::BTreeSet::new();
    let mut last = None;
    for page in pages.clone() {
        if last != Some(page.chapter_index) {
            last = Some(page.chapter_index);
            needed.insert(page.chapter_index);
            needed.extend(listed.range(..page.chapter_index).next_back());
        }
    }
    // (chapter, offset, label) in document order.
    let mut breaks: Vec<(usize, CharOffset, String)> = Vec::new();
    for entry in &book.page_list {
        let Some(chapter) = entry.chapter_index else {
            continue;
        };
        let offset = match entry.at {
            Some(at) => Some(at),
            None if needed.contains(&chapter) => {
                book.toc_position(entry)?.map(|at| at.position.char_offset)
            }
            None => None,
        };
        breaks.push((chapter, offset.unwrap_or_default(), entry.label.clone()));
    }
    breaks.sort_by_key(|(chapter, offset, _)| (*chapter, *offset));
    let places: Vec<_> = breaks
        .iter()
        .map(|(chapter, offset, _)| (*chapter, *offset))
        .collect();
    let mut break_pages = pages_among(&places, pages.clone());
    for (found, &(chapter, offset)) in break_pages.iter_mut().zip(&places) {
        *found = moved(chapter, offset).or(*found);
    }

    Ok(pages
        .enumerate()
        .map(|(page_index, page)| {
            // Latest break at or before this page's last char.
            let page_end = page.end.saturating_sub(1).max(page.start);
            let before = places.partition_point(|&at| at <= (page.chapter_index, page_end));
            match before.checked_sub(1) {
                Some(break_index) => {
                    // Pages since the break's own page increment
                    // a trailing number in the print label.
                    let print = &breaks[break_index].2;
                    let delta = break_pages[break_index].map(|bp| page_index.saturating_sub(bp));
                    let label = match delta {
                        Some(0) | None => print.clone(),
                        Some(delta) => increment_label(print, delta)
                            .unwrap_or_else(|| (page_index + 1).to_string()),
                    };
                    PageLabel {
                        page_index,
                        label,
                        print_label: Some(print.clone()),
                        source: PageLabelSource::Print,
                    }
                }
                None => PageLabel {
                    page_index,
                    label: (page_index + 1).to_string(),
                    print_label: None,
                    source: PageLabelSource::Sequential,
                },
            }
        })
        .collect())
}

/// Add `delta` to a trailing integer in a label (`12` -> `14`,
/// `A-12` -> `A-14`); `None` when there is no trailing number.
fn increment_label(label: &str, delta: usize) -> Option<String> {
    let digits_start = label
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_ascii_digit())
        .last()
        .map(|(i, _)| i)?;
    let number: usize = label[digits_start..].parse().ok()?;
    Some(format!("{}{}", &label[..digits_start], number + delta))
}

// ---------------------------------------------------------------- dictionary

/// Selection plus surrounding context for dictionary lookup.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct DictionaryContext {
    /// The selected characters; empty for a caret.
    pub selection: ChapterRange,
    /// The characters of the chapter that `context_text` holds.
    pub context: TextRange,
    /// `before`, `selected` and `after` in one string.
    pub context_text: String,
    /// The selected text.
    pub selected: String,
    /// Text just before the selection (within the context window).
    pub before: String,
    /// Text just after the selection (within the context window).
    pub after: String,
}

impl Book {
    /// A selection with the text around it: up to `context_chars` characters on
    /// each side, cut at the ends of the chapter. A caret (empty selection) gives
    /// the surrounding text with an empty `selected`. `None` when the book has no
    /// such chapter.
    ///
    /// # Errors
    ///
    /// When the chapter cannot be read.
    pub fn dictionary_context(
        &self,
        selection: ChapterRange,
        context_chars: usize,
    ) -> crate::Result<Option<DictionaryContext>> {
        crate::book::guard(|| {
            let chapter_index = selection.chapter_index();
            let range = selection.range();
            let (char_start, char_end) = (range.start(), range.end());
            let Some(text) = self.cached_text(chapter_index, Admit::Evict)? else {
                return Ok(None);
            };
            let [(_, lo), (_, hi)] = char_cuts(
                &text,
                [
                    char_start.min(char_end).get(),
                    char_start.max(char_end).get(),
                ],
            );
            let [from, selection_start, selection_end, to] = char_cuts(
                &text,
                [
                    lo.saturating_sub(context_chars),
                    lo,
                    hi,
                    hi.saturating_add(context_chars),
                ],
            );
            let (context_start, context_end) = (from.1, to.1);
            let selected = text[selection_start.0..selection_end.0].to_string();
            let before = text[from.0..selection_start.0].to_string();
            let after = text[selection_end.0..to.0].to_string();
            Ok(Some(DictionaryContext {
                selection: ChapterRange::new(
                    chapter_index,
                    TextRange::new(CharOffset::new(lo), CharOffset::new(hi)),
                ),
                context: TextRange::new(
                    CharOffset::new(context_start),
                    CharOffset::new(context_end),
                ),
                context_text: format!("{before}{selected}{after}"),
                selected,
                before,
                after,
            }))
        })
    }
}

// ---------------------------------------------------------------- headings

/// Whether a heading only numbers its section (「五」,
/// "Chapter 3") and names nothing a reader would recognise.
pub(crate) fn is_weak_heading_label(label: &str) -> bool {
    let mut rest = label.to_string();
    for word in ["part", "chapter", "section", "book", "volume", "vol", "no"] {
        // Whole-word removal only, so titles like "Rain" stay.
        let lower = rest.to_ascii_lowercase();
        let mut cleaned = String::new();
        let mut at = 0usize;
        while let Some(found) = lower[at..].find(word) {
            let start = at + found;
            let end = start + word.len();
            let before_ok = start == 0
                || !lower[..start]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_alphanumeric());
            let after_ok = end >= lower.len()
                || !lower[end..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_alphanumeric());
            if before_ok && after_ok {
                cleaned.push_str(&rest[at..start]);
                at = end;
            } else {
                cleaned.push_str(&rest[at..end]);
                at = end;
            }
        }
        cleaned.push_str(&rest[at..]);
        rest = cleaned;
    }
    rest.chars().all(|c| {
        c.is_whitespace()
            || c.is_ascii_digit()
            || "０１２３４５６７８９一二三四五六七八九十百千万零壱弐参第章話節巻篇編部回幕其之の.．,、・:：;；()（）「」『』［］[]{}<>-‐―ー〜~"
                .contains(c)
    })
}

impl Book {
    /// Heading for a bookmark list entry: the governing table of
    /// contents label, with its parent prepended when the label
    /// only numbers the section (`上 › 五`). The label is not cut to a length.
    ///
    /// # Errors
    ///
    /// As [`Book::toc_path_at`].
    pub fn heading_at(&self, position: BookPosition) -> crate::Result<Option<String>> {
        let path = self.toc_path_at(position)?;
        let Some(label) = path.last().map(|entry| entry.label.trim().to_string()) else {
            return Ok(None);
        };
        if label.is_empty() {
            return Ok(None);
        }
        let heading = if is_weak_heading_label(&label) && path.len() >= 2 {
            let parent = path[path.len() - 2].label.trim();
            if parent.is_empty() {
                label
            } else {
                format!("{parent} › {label}")
            }
        } else {
            label
        };
        Ok(Some(heading))
    }
}

// ---------------------------------------------------------------- pane geometry

/// Narrowest spread gutter for horizontal text, in characters, so
/// facing lines do not read as one line.
const MIN_HORIZONTAL_GUTTER_CHARS: f32 = 2.0;

/// Effective spread gutter: horizontal text keeps at least
/// two characters between facing pages even when the setting is 0.
pub fn spread_gutter(mode: WritingMode, gutter: f32, font_size: f32) -> f32 {
    match mode {
        WritingMode::Horizontal => gutter.max(MIN_HORIZONTAL_GUTTER_CHARS * font_size),
        WritingMode::Vertical => gutter,
    }
}

/// Whether a spread is typeset as one continuous page:
/// vertical text with a zero gutter.
pub fn joins_spread(mode: WritingMode, gutter: f32) -> bool {
    mode == WritingMode::Vertical && gutter == 0.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::TocEntry;
    use crate::book::{BookParts, ChapterPart};
    use crate::BookPosition;
    use std::sync::Arc;

    fn book_with_chapters(texts: &[&str]) -> Book {
        BookParts {
            title: "作例".to_string(),
            chapters: texts
                .iter()
                .enumerate()
                .map(|(i, text)| ChapterPart {
                    href: format!("chap{i}.xhtml"),
                    xhtml: format!("<html><body><p>{text}</p></body></html>").into(),
                    linear: true,
                    spine_index: i,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
        .into_book()
    }

    fn page(chapter_index: usize, char_start: usize, char_end: usize) -> Page {
        Page {
            width: 1200.0,
            height: 1600.0,
            content: crate::Rect::new(0.0, 0.0, 1200.0, 1600.0),
            items: Vec::new(),
            links: Vec::new(),
            lines: Vec::new(),
            ligatures: None,
            groups: None,
            spread_pages: Vec::new(),
            chapter_index,
            char_start: CharOffset::new(char_start),
            char_end: CharOffset::new(char_end),
            moved: Box::default(),
            resume: None,
            vertical: true,
            lines_reversed: false,
            inline_reversed: false,
            background: None,
            lease: None,
            user_fonts: None,
            flow_used: 0.0,
        }
    }

    #[test]
    fn spread_right_to_left_with_cover() {
        let options = SpreadOptions {
            page_width: 100.0,
            page_height: 150.0,
            gutter: 10.0,
            cover_alone: true,
            direction: PageProgressionDirection::Rtl,
        };
        let spreads = spread_layout(6, &options);
        assert_eq!(spreads.len(), 4);
        // Cover alone on the right.
        assert_eq!(spreads[0].right_page, Some(0));
        assert_eq!(spreads[0].left_page, None);
        // Then pairs: earlier page right, later page left.
        assert_eq!(
            (spreads[1].right_page, spreads[1].left_page),
            (Some(1), Some(2))
        );
        assert_eq!(
            (spreads[2].right_page, spreads[2].left_page),
            (Some(3), Some(4))
        );
        assert_eq!(
            (spreads[3].right_page, spreads[3].left_page),
            (Some(5), None)
        );
        let placement = spreads[1]
            .placements
            .iter()
            .find(|p| p.page_index == 1)
            .unwrap();
        assert_eq!(placement.rect.x, 110.0);
        assert_eq!(spread_for_page(&spreads, 4), Some(2));
    }

    #[test]
    fn spread_left_to_right_without_cover() {
        let options = SpreadOptions {
            cover_alone: false,
            direction: PageProgressionDirection::Ltr,
            ..Default::default()
        };
        let spreads = spread_layout(3, &options);
        assert_eq!(spreads.len(), 2);
        assert_eq!(
            (spreads[0].left_page, spreads[0].right_page),
            (Some(0), Some(1))
        );
        assert_eq!(
            (spreads[1].left_page, spreads[1].right_page),
            (Some(2), None)
        );
        assert!(spread_layout(0, &options).is_empty());
    }

    #[test]
    fn progress_fractions_and_remaining() {
        let book = book_with_chapters(&["あいうえお", "かきくけこさしすせそ"]);
        let pages = vec![page(0, 0, 5), page(1, 0, 5), page(1, 5, 10)];
        let at = BookPosition::new(1, CharOffset::new(5));
        let progress = book.reading_progress(at, NonLinear::OutOfFlow).unwrap();
        assert_eq!(progress.total_chars, 15);
        assert_eq!(progress.chars_before, 10);
        assert_eq!(progress.remaining_chars, 5);
        assert!((progress.chapter_fraction - 0.5).abs() < 0.001);
        assert!((progress.book_fraction - 10.0 / 15.0).abs() < 0.001);
        assert_eq!(progress.position, at);
        let numbers = at.page_progress_in(&pages).unwrap();
        assert_eq!((numbers.page_index, numbers.total_pages), (2, 3));
        assert_eq!(numbers.remaining_pages, 0);
        assert_eq!(
            (numbers.chapter_page_index, numbers.chapter_total_pages),
            (1, 2)
        );
        let numbers = BookPosition::new(0, CharOffset::new(2))
            .page_progress_in(&pages)
            .unwrap();
        assert_eq!(
            (numbers.remaining_pages, numbers.chapter_total_pages),
            (2, 1)
        );
        assert_eq!(
            BookPosition::new(9, CharOffset::new(0)).page_progress_in(&pages),
            None
        );
        assert_eq!(at.page_progress_in(&[]), None);
    }

    #[test]
    fn a_fraction_of_the_book_gives_the_position_back() {
        let mut book = book_with_chapters(&["あいうえお", "注", "かきくけこさしすせそ"]);
        book.chapters[1].linear = false;
        let at = |chapter, offset| BookPosition::new(chapter, CharOffset::new(offset));
        for position in (0..5).map(|i| at(0, i)).chain((0..=10).map(|i| at(2, i))) {
            let fraction = book
                .reading_progress(position, NonLinear::OutOfFlow)
                .unwrap()
                .book_fraction;
            assert_eq!(
                book.position_at_fraction(fraction, NonLinear::OutOfFlow)
                    .unwrap()
                    .position,
                position
            );
        }
        for low in [0.0, -1.0, f32::NAN, f32::NEG_INFINITY] {
            assert_eq!(
                book.position_at_fraction(low, NonLinear::OutOfFlow)
                    .unwrap()
                    .position,
                at(0, 0)
            );
        }
        for high in [1.0, 2.0, f32::INFINITY] {
            assert_eq!(
                book.position_at_fraction(high, NonLinear::OutOfFlow)
                    .unwrap()
                    .position,
                at(2, 10)
            );
        }
        assert_eq!(
            Book::default()
                .position_at_fraction(0.5, NonLinear::OutOfFlow)
                .unwrap()
                .position,
            at(0, 0)
        );
    }

    /// The labels as they were worked out one page at a time: the list of
    /// breaks read from its end for every page, and the page of the break
    /// searched again each time.
    fn labels_one_page_at_a_time(book: &Book, pages: &[Page]) -> Vec<(String, Option<String>)> {
        let mut breaks: Vec<(usize, CharOffset, String)> = book
            .page_list
            .iter()
            .filter_map(|e| {
                let offset = e.at.unwrap_or(CharOffset::new(0));
                Some((e.chapter_index?, offset, e.label.clone()))
            })
            .collect();
        breaks.sort_by_key(|(chapter, offset, _)| (*chapter, *offset));
        pages
            .iter()
            .enumerate()
            .map(|(index, page)| {
                let last = page.char_end.saturating_sub(1).max(page.char_start);
                let found = breaks
                    .iter()
                    .rfind(|(c, o, _)| (*c, *o) <= (page.chapter_index, last));
                let Some((chapter, offset, print)) = found else {
                    return ((index + 1).to_string(), None);
                };
                let label = match BookPosition::new(*chapter, *offset)
                    .page_in(pages)
                    .filter(|&i| pages[i].chapter_index == *chapter)
                    .map(|at| index.saturating_sub(at))
                {
                    Some(0) | None => print.clone(),
                    Some(delta) => {
                        increment_label(print, delta).unwrap_or_else(|| (index + 1).to_string())
                    }
                };
                (label, Some(print.clone()))
            })
            .collect()
    }

    #[test]
    fn page_labels_are_those_worked_out_one_page_at_a_time() {
        let book = book_with_chapters(&["あいうえおかきくけこ"]);
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = move |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % below as u64) as usize
        };
        for round in 0..4_000 {
            let mut pages: Vec<Page> = (0..next(12))
                .map(|_| {
                    let start = next(20);
                    page(next(3), start, start + next(5))
                })
                .collect();
            // Half of the rounds have the pages in book order, as a layout does.
            if round % 2 == 0 {
                pages.sort_by_key(|p| (p.chapter_index, p.char_start, p.char_end));
            }
            let mut book = book.clone();
            book.page_list = (0..next(10))
                .map(|n| TocEntry {
                    label: if next(4) == 0 {
                        format!("p{n}x")
                    } else {
                        format!("{}", next(90))
                    },
                    chapter_index: (next(8) != 0).then(|| next(3)),
                    at: (next(8) != 0).then(|| CharOffset::new(next(24))),
                    ..Default::default()
                })
                .collect();
            let labels: Vec<_> = book
                .page_labels(&pages)
                .unwrap()
                .into_iter()
                .map(|l| (l.label, l.print_label))
                .collect();
            assert_eq!(
                labels,
                labels_one_page_at_a_time(&book, &pages),
                "round {round}"
            );
        }
    }

    /// 目印が `id` を指すとき、ページのある章と、その前で目印のある最も近い章だけを引いて、
    /// 番号は全部の章を引いたときと同じになる。
    #[test]
    fn page_labels_read_only_the_chapters_the_numbers_come_from() {
        use crate::book::read_fault::{arm, Part};
        let mut book = book_with_chapters(&["", "", ""]);
        book.chapters[0].href = "fault-first.xhtml".to_string();
        for chapter in &mut book.chapters {
            chapter.xhtml =
                Arc::new("<html><body><p>あいう<b id=\"a\">え</b>お</p></body></html>".to_string());
        }
        let entry = |chapter: usize, label: &str| TocEntry {
            label: label.to_string(),
            chapter_index: Some(chapter),
            fragment: Some("a".to_string()),
            ..Default::default()
        };
        book.page_list = vec![entry(0, "3"), entry(1, "7"), entry(2, "9")];
        let pages = vec![page(2, 0, 3), page(2, 3, 5)];
        // 2 つ前の章は、番号を決めないので読まない。
        let _armed = arm("fault-first.xhtml", Part::Xhtml, crate::ErrorKind::Io);
        let labels: Vec<_> = book
            .page_labels(&pages)
            .unwrap()
            .into_iter()
            .map(|label| label.label)
            .collect();
        assert_eq!(labels, ["7", "9"]);
    }

    #[test]
    fn page_labels_print_and_sequential() {
        let mut book = book_with_chapters(&["あいうえおかきくけこ"]);
        let pages = vec![page(0, 0, 3), page(0, 3, 6), page(0, 6, 10)];
        // No page-list: sequential.
        let labels = book.page_labels(&pages).unwrap();
        assert_eq!(labels[1].label, "2");
        assert_eq!(labels[1].source, PageLabelSource::Sequential);
        // Print break "12" on the second page increments.
        book.page_list = vec![TocEntry {
            label: "12".to_string(),
            href: "chap0.xhtml".to_string(),
            chapter_index: Some(0),
            at: Some(CharOffset::new(3)),
            ..Default::default()
        }];
        let labels = book.page_labels(&pages).unwrap();
        assert_eq!(labels[0].label, "1");
        assert_eq!(labels[0].source, PageLabelSource::Sequential);
        assert_eq!(labels[1].label, "12");
        assert_eq!(labels[2].label, "13");
        assert_eq!(labels[2].print_label.as_deref(), Some("12"));
        assert_eq!(labels[2].source, PageLabelSource::Print);
    }

    #[test]
    fn a_print_break_is_on_the_page_with_text_not_on_a_page_without_text_at_the_same_offset() {
        let mut book = book_with_chapters(&["あいうえおかきくけこ"]);
        // A picture page sits at offset 3, where the next page with text starts.
        let pages = vec![page(0, 0, 3), page(0, 3, 3), page(0, 3, 6), page(0, 6, 10)];
        book.page_list = vec![TocEntry {
            label: "12".to_string(),
            href: "chap0.xhtml".to_string(),
            chapter_index: Some(0),
            at: Some(CharOffset::new(3)),
            ..Default::default()
        }];
        let labels = book.page_labels(&pages).unwrap();
        assert_eq!(labels[2].label, "12");
        assert_eq!(labels[3].label, "13");
    }

    #[test]
    fn dictionary_context_clamps() {
        let book = book_with_chapters(&["朝の光が窓辺に差し込む"]);
        let ctx = book
            .dictionary_context(
                ChapterRange::new(0, TextRange::new(CharOffset::new(4), CharOffset::new(6))),
                3,
            )
            .unwrap()
            .expect("context");
        assert_eq!(ctx.selected, "窓辺");
        assert_eq!(ctx.before, "の光が");
        assert_eq!(ctx.after, "に差し");
        assert_eq!(ctx.context_text, "の光が窓辺に差し");
        let caret = book
            .dictionary_context(
                ChapterRange::new(0, TextRange::new(CharOffset::new(0), CharOffset::new(0))),
                2,
            )
            .unwrap()
            .expect("caret");
        assert_eq!(caret.selected, "");
        assert_eq!(caret.after, "朝の");
        assert!(book
            .dictionary_context(
                ChapterRange::new(9, TextRange::new(CharOffset::new(0), CharOffset::new(1))),
                2
            )
            .unwrap()
            .is_none());
    }

    #[test]
    fn dictionary_context_with_a_huge_window_is_cut_at_the_chapter() {
        let book = book_with_chapters(&["朝の光"]);
        let ctx = book
            .dictionary_context(
                ChapterRange::new(0, TextRange::new(CharOffset::new(1), CharOffset::new(2))),
                usize::MAX,
            )
            .unwrap()
            .expect("context");
        assert_eq!(ctx.context_text, "朝の光");
        assert_eq!(ctx.context.start(), CharOffset::new(0));
        assert_eq!(ctx.context.end(), CharOffset::new(3));
        let far = book
            .dictionary_context(
                ChapterRange::new(
                    0,
                    TextRange::new(CharOffset::new(usize::MAX), CharOffset::new(usize::MAX)),
                ),
                5,
            )
            .unwrap()
            .expect("context");
        assert_eq!(far.selected, "");
        assert_eq!(far.context_text, "朝の光");
    }

    #[test]
    fn reading_anchor_survives_relayout() {
        let pages = vec![page(0, 0, 100), page(0, 100, 200), page(1, 0, 50)];
        let anchor = BookPosition::at_page(&pages, 1).expect("anchor");
        assert_eq!(anchor, BookPosition::new(0, CharOffset::new(100)));
        // A denser layout packs the same text into fewer pages.
        let relaid = vec![page(0, 0, 200), page(1, 0, 50)];
        assert_eq!(anchor.page_in(&relaid), Some(0));
        assert_eq!(anchor.page_in(&pages), Some(1));
        assert!(BookPosition::at_page(&pages, 9).is_none());
        assert_eq!(
            BookPosition::new(7, CharOffset::new(0)).page_in(&pages),
            None
        );
    }

    #[test]
    fn a_heading_prepends_the_parent_of_a_numbered_heading() {
        let mut book =
            book_with_chapters(&["　朝の光が窓辺に差し込むころ、彼女はまだ眠っていた。"]);
        assert!(is_weak_heading_label("五"));
        assert!(is_weak_heading_label("Chapter 3"));
        assert!(!is_weak_heading_label("Rain"));
        assert!(!is_weak_heading_label("上"));
        book.toc = vec![
            TocEntry {
                label: "上".into(),
                chapter_index: Some(0),
                at: None,
                level: 0,
                ..Default::default()
            },
            TocEntry {
                label: "五".into(),
                chapter_index: Some(0),
                at: None,
                level: 1,
                ..Default::default()
            },
        ];
        assert_eq!(
            book.heading_at(BookPosition::new(0, CharOffset::new(0)))
                .unwrap()
                .as_deref(),
            Some("上 › 五")
        );
    }

    #[test]
    fn a_long_heading_is_not_cut() {
        let label = "長い見出し".repeat(20);
        let mut book = book_with_chapters(&["本文。"]);
        book.toc = vec![TocEntry {
            label: label.clone(),
            chapter_index: Some(0),
            ..Default::default()
        }];
        assert_eq!(
            book.heading_at(BookPosition::new(0, CharOffset::new(0)))
                .unwrap(),
            Some(label)
        );
    }

    #[test]
    fn spread_gutter_keeps_horizontal_pages_apart() {
        assert_eq!(spread_gutter(WritingMode::Horizontal, 0.0, 20.0), 40.0);
        assert_eq!(spread_gutter(WritingMode::Vertical, 0.0, 20.0), 0.0);
        assert!(joins_spread(WritingMode::Vertical, 0.0));
        assert!(!joins_spread(WritingMode::Horizontal, 0.0));
    }

    #[test]
    fn each_chapter_is_counted_once_while_its_text_stays() {
        let mut book = book_with_chapters(&["あいうえお", "かきく", ""]);
        let counted = || crate::book::CHAPTERS_COUNTED.with(std::cell::Cell::get);
        let before = counted();
        for step in 0..=10 {
            let at = book
                .position_at_fraction(step as f32 / 10.0, NonLinear::OutOfFlow)
                .unwrap()
                .position;
            book.reading_progress(at, NonLinear::OutOfFlow).unwrap();
        }
        assert_eq!(counted() - before, 3);
        // 本文を差し替えた章は数え直す。
        book.chapters[1].xhtml = book.chapters[0].xhtml.clone();
        assert_eq!(
            book.position_at_fraction(0.5, NonLinear::OutOfFlow)
                .unwrap()
                .position,
            BookPosition::new(1, CharOffset::new(0))
        );
        assert_eq!(counted() - before, 4);
        assert_eq!(
            book.reading_progress(
                BookPosition::new(0, CharOffset::new(0)),
                NonLinear::OutOfFlow
            )
            .unwrap()
            .total_chars,
            10
        );
    }

    #[test]
    fn a_fraction_at_a_chapter_boundary_is_the_start_of_the_next_chapter() {
        let mut book = book_with_chapters(&["あいうえお", "", "かきくけこ", "注"]);
        book.chapters[3].linear = false;
        let at = |chapter, offset| BookPosition::new(chapter, CharOffset::new(offset));
        for end in [at(0, 5), at(1, 0), at(2, 0)] {
            let fraction = book
                .reading_progress(end, NonLinear::OutOfFlow)
                .unwrap()
                .book_fraction;
            assert_eq!(
                book.position_at_fraction(fraction, NonLinear::OutOfFlow)
                    .unwrap()
                    .position,
                at(2, 0),
                "{end:?}"
            );
        }
        for position in [at(2, 3), at(3, 0), at(3, 1)] {
            let fraction = book
                .reading_progress(position, NonLinear::InFlow)
                .unwrap()
                .book_fraction;
            let found = book
                .position_at_fraction(fraction, NonLinear::InFlow)
                .unwrap()
                .position;
            // 章の終わりは、後に章があれば次の章の頭になる。
            assert_eq!(found, position, "{position:?}");
        }
    }

    #[test]
    fn a_page_without_text_has_page_numbers() {
        let pages = vec![page(0, 0, 3), page(0, 3, 3), page(0, 3, 6)];
        let numbers = BookPosition::new(0, CharOffset::new(3))
            .page_progress_in(&pages)
            .unwrap();
        assert_eq!(
            (numbers.page_index, numbers.chapter_total_pages),
            (
                BookPosition::new(0, CharOffset::new(3))
                    .page_in(&pages)
                    .unwrap(),
                3
            )
        );
    }
}
