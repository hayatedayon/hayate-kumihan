//! ページの境と、それを作った本・設定・字体の鍵。
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use crate::cache::keyed_book;
use crate::fonts::LayoutEnvironmentKey;
use crate::location::{
    moved_page, resume_point, resume_points, settle_moved, MovedText, PageBounds, ResumePoint,
};
use crate::{Book, BookPosition, ChapterRange, CharOffset, Page, TextRange};

/// Where the pages of a layout begin and end, and the keys of the book, the
/// settings and the fonts they were made with. It holds no page content: get one
/// from [`BookSession::paginate`](crate::BookSession::paginate), which lays the
/// book out without keeping its pages, or from
/// [`Layout::pagination`](crate::Layout::pagination).
///
/// Two are equal when their keys and their pages are the same and both are of
/// the whole book or both are of one chapter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pagination {
    book_key: u64,
    settings_key: u64,
    environment_key: LayoutEnvironmentKey,
    spans: Arc<Spans>,
}

impl Pagination {
    /// The number of pages.
    pub fn page_count(&self) -> usize {
        self.spans.pages.len()
    }

    /// The range of the text on the page at `page_index`, the
    /// [`Page::range`] of that page. `None` when there is no such page.
    pub fn page_range(&self, page_index: usize) -> Option<ChapterRange> {
        let span = self.spans.pages.get(page_index)?;
        // ページの無い章は、次の章と同じ始まりになる。始まりがページの番号以下の最後の章が持つ。
        let after = self
            .spans
            .chapters
            .partition_point(|chapter| chapter.first_page <= page_index);
        let chapter = &self.spans.chapters[after - 1];
        Some(ChapterRange::new(
            chapter.chapter_index,
            TextRange::new(span.start, span.end),
        ))
    }

    /// The indices of the chapters that were laid out, in the order of their
    /// pages.
    pub fn chapters(&self) -> impl Iterator<Item = usize> + '_ {
        self.spans.chapters.iter().map(|c| c.chapter_index)
    }

    /// The indices, as [`page_range`](Self::page_range) takes them, of the pages
    /// of the chapter `chapter_index`: its first page and how many there are.
    /// `None` when that chapter was not laid out.
    pub fn chapter_page_range(&self, chapter_index: usize) -> Option<Range<usize>> {
        // 章は番号の順に組むので、番号で二分探索できる。
        let chapters = &self.spans.chapters;
        let i = chapters
            .binary_search_by_key(&chapter_index, |c| c.chapter_index)
            .ok()?;
        let end = chapters
            .get(i + 1)
            .map_or(self.spans.pages.len(), |next| next.first_page);
        Some(chapters[i].first_page..end)
    }

    /// The index of the page that holds `position`, the answer
    /// [`BookPosition::page_in`] gives for the pages of the same layout,
    /// including pages with no text. `None` when the chapter was not laid out.
    pub fn page_for_position(&self, position: BookPosition) -> Option<usize> {
        let range = self.chapter_page_range(position.chapter_index)?;
        let pages = self.spans.pages.get(range.clone())?;
        if let Some(page) = moved_page(&self.spans.moved, range.clone(), position.char_offset) {
            return Some(page);
        }
        position
            .page_among(pages.iter().map(|span| PageBounds {
                chapter_index: position.chapter_index,
                start: span.start,
                end: span.end,
                has_text: span.has_text,
            }))
            .map(|i| range.start + i)
    }

    /// A position to save for the page at `page_index`, the answer
    /// [`Page::resume_position`](crate::Page::resume_position) gives for the
    /// pages of the same layout: [`page_for_position`](Self::page_for_position)
    /// returns that page for it. `None` when there is no such page, and for the
    /// pages no position leads back to.
    pub fn position_of_page(&self, page_index: usize) -> Option<BookPosition> {
        let page = self.spans.pages.get(page_index)?;
        let chapters = &self.spans.chapters;
        let after = chapters.partition_point(|c| c.first_page <= page_index);
        let chapter = chapters[..after].last()?.chapter_index;
        resume_point(&self.spans.resume, page_index, page.start)
            .map(|point| BookPosition::new(chapter, point.offset))
    }

    /// The key of the fonts and limits the pages were made with. See
    /// [`Layout::layout_environment_key`](crate::Layout::layout_environment_key).
    pub fn layout_environment_key(&self) -> LayoutEnvironmentKey {
        self.environment_key
    }

    /// 章ごとの番号とページと、章の中の番号で表した移して置いた字。ページ割りの記録を作る側が読む。
    pub(crate) fn chapter_spans(
        &self,
    ) -> impl Iterator<Item = (usize, &[PageSpan], Vec<MovedText>)> {
        let pages = &self.spans.pages;
        let moved = &self.spans.moved;
        let chapters = &self.spans.chapters;
        chapters.iter().enumerate().map(move |(i, chapter)| {
            let end = chapters
                .get(i + 1)
                .map_or(pages.len(), |next| next.first_page);
            let first = chapter.first_page;
            let from = moved.partition_point(|m| m.page < first);
            let to = moved.partition_point(|m| m.page < end);
            let local = moved[from..to]
                .iter()
                .map(|m| MovedText {
                    page: m.page - first,
                    ..*m
                })
                .collect();
            (chapter.chapter_index, &pages[first..end], local)
        })
    }

    /// 移して置いた字（本の中のページの番号）。
    pub(crate) fn moved_text(&self) -> &[MovedText] {
        &self.spans.moved
    }

    /// 本全体を組んだものか。`false` は章 1 つだけを組んだもの。
    pub(crate) fn is_whole_book(&self) -> bool {
        self.spans.whole_book
    }

    /// 本の鍵（[`book_cache_key`]）。
    pub(crate) fn book_key(&self) -> u64 {
        self.book_key
    }

    /// 設定の鍵（[`crate::LayoutSettings::pagination_key`]）。
    pub(crate) fn settings_key(&self) -> u64 {
        self.settings_key
    }
}

/// 1 ページの境。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PageSpan {
    pub(crate) start: CharOffset,
    pub(crate) end: CharOffset,
    pub(crate) has_text: bool,
    pub(crate) vertical: bool,
}

impl PageSpan {
    pub(crate) fn of(page: &Page) -> Self {
        Self {
            start: page.char_start,
            end: page.char_end,
            has_text: page.char_start < page.char_end || page.has_text(),
            vertical: page.vertical,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct ChapterStart {
    chapter_index: usize,
    first_page: usize,
}

/// 組んだ章の順に積んだ、ページの境。
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Spans {
    /// 本全体を組んだ印。
    whole_book: bool,
    chapters: Vec<ChapterStart>,
    pages: Vec<PageSpan>,
    /// 移して置いた字の範囲（[`MovedText`]）。章の順で、章の中は [`settle_moved`] の並び。
    moved: Vec<MovedText>,
    /// 始まりの位置で引き直すと戻れないページ（[`resume_points`]）。
    resume: Vec<(usize, Option<ResumePoint>)>,
}

/// 1 章分のページの境。`moved` のページの番号は章の中の番号。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct ChapterSpans {
    pub(crate) pages: Vec<PageSpan>,
    pub(crate) moved: Vec<MovedText>,
}

impl ChapterSpans {
    pub(crate) fn of(pages: &[Page]) -> Self {
        let mut spans = Self::default();
        spans.extend(pages);
        spans.moved = settle_moved(spans.moved, |page| pages[page].chapter_index);
        spans
    }

    /// 後ろに `pages` の境を足す。
    pub(crate) fn extend(&mut self, pages: &[Page]) {
        for page in pages {
            let index = self.pages.len();
            self.moved
                .extend(page.moved.iter().map(|&(start, end)| MovedText {
                    page: index,
                    start,
                    end,
                }));
            self.pages.push(PageSpan::of(page));
        }
    }
}

impl Spans {
    pub(crate) fn push_chapter(&mut self, chapter_index: usize, chapter: ChapterSpans) {
        let first = self.pages.len();
        self.chapters.push(ChapterStart {
            chapter_index,
            first_page: first,
        });
        // `extend` で後ろに足した分があるので、並べ直す。
        let moved = settle_moved(chapter.moved, |_| 0);
        let bounds: Vec<_> = chapter
            .pages
            .iter()
            .map(|span| PageBounds {
                chapter_index,
                start: span.start,
                end: span.end,
                has_text: span.has_text,
            })
            .collect();
        self.resume.extend(
            resume_points(&bounds, &moved)
                .into_iter()
                .map(|(page, point)| (page + first, point)),
        );
        self.pages.extend(chapter.pages);
        self.moved.extend(moved.into_iter().map(|moved| MovedText {
            page: moved.page + first,
            ..moved
        }));
    }

    /// 本全体を組み終えた印を付ける。
    pub(crate) fn mark_whole_book(&mut self) {
        self.whole_book = true;
    }

    /// 組み終えたあと、伸ばすときに余った分を返す。
    pub(crate) fn shrink_to_fit(&mut self) {
        self.chapters.shrink_to_fit();
        self.pages.shrink_to_fit();
        self.moved.shrink_to_fit();
        self.resume.shrink_to_fit();
    }
}

/// 本の鍵は本の全部の章を読んで作るので、頼まれるまで作らず、作った値は session と分け合う。
/// 本は変わらないので、値も変わらない。
#[derive(Clone)]
pub(crate) struct BookKey {
    book: Book,
    key: Arc<OnceLock<u64>>,
}

impl BookKey {
    pub(crate) fn new(book: Book) -> Self {
        Self {
            book,
            key: Arc::default(),
        }
    }

    pub(crate) fn get(&self) -> u64 {
        if let Some(&key) = self.key.get() {
            return key;
        }
        // 読み直せば読めるかもしれない失敗があった回の鍵は覚えない。
        let (key, retry) = keyed_book(&self.book);
        if retry.is_none() {
            let _ = self.key.set(key);
        }
        key
    }
}

/// `Book` の中身を書き出さない。
impl std::fmt::Debug for BookKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BookKey")
            .field("key", &self.key.get())
            .finish_non_exhaustive()
    }
}

/// [`Pagination`] を作るまで、組んだ結果が持つ控え。
#[derive(Clone, Debug)]
pub(crate) struct PaginationSource {
    pub(crate) book_key: BookKey,
    pub(crate) settings_key: u64,
    pub(crate) spans: Arc<Spans>,
}

impl PaginationSource {
    pub(crate) fn pagination(&self, environment_key: LayoutEnvironmentKey) -> Pagination {
        Pagination {
            book_key: self.book_key.get(),
            settings_key: self.settings_key,
            environment_key,
            spans: Arc::clone(&self.spans),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::{CacheError, PaginationCache};
    use crate::{Engine, LayoutControl, LayoutSettings};

    /// `Pagination` から作った記録は、組んだページの列から作ったものと同じ。
    #[test]
    fn a_cache_of_a_pagination_is_the_one_of_the_pages() {
        let mut engine = Engine::builder().system_fonts(false).build();
        engine
            .load_user_font_bytes(include_bytes!("../tests/fonts/HayateTestSerif.ttf"))
            .unwrap();
        let book = Book::from_html("<p>本文の段落です。</p>", "t").unwrap();
        let mut session = engine.session(book.clone()).unwrap();
        let settings = LayoutSettings::default();
        let layout = session.layout(&settings).unwrap();
        let counted = session.paginate(&settings, LayoutControl::new()).unwrap();
        let cache = PaginationCache::from_pages(
            &book,
            &settings,
            layout.layout_environment_key(),
            &layout.pages,
        );
        for pagination in [layout.pagination(), counted.pagination] {
            assert_eq!(
                PaginationCache::from_pagination(&pagination).unwrap(),
                cache
            );
        }
    }

    /// `count` ページの章を 1 つ持つ境。
    fn many_pages(count: usize) -> Pagination {
        let span = PageSpan {
            start: CharOffset::new(0),
            end: CharOffset::new(0),
            has_text: false,
            vertical: false,
        };
        let mut spans = Spans::default();
        spans.push_chapter(
            0,
            ChapterSpans {
                pages: std::iter::repeat_n(span, count).collect(),
                moved: Vec::new(),
            },
        );
        spans.mark_whole_book();
        Pagination {
            book_key: crate::cache::book_cache_key(&Book::from_html("<p>あ</p>", "t").unwrap()),
            settings_key: LayoutSettings::default().pagination_key(),
            environment_key: LayoutEnvironmentKey(0),
            spans: Arc::new(spans),
        }
    }

    #[test]
    fn more_pages_than_a_cache_holds_are_refused_not_cut_off() {
        let most = PaginationCache::from_pagination(&many_pages(200_000)).unwrap();
        assert_eq!(PaginationCache::from_text(&most.to_text()).unwrap(), most);
        let over = many_pages(200_001);
        assert_eq!(
            PaginationCache::from_pagination(&over),
            Err(CacheError::TooManyPages)
        );
        let book = Book::from_html("<p>あ</p>", "t").unwrap();
        let mut builder =
            PaginationCache::builder(&book, &LayoutSettings::default(), LayoutEnvironmentKey(0))
                .unwrap();
        assert_eq!(builder.push(&over), Err(CacheError::TooManyPages));
    }

    #[test]
    fn a_chapter_given_twice_with_other_pages_is_refused() {
        let book = Book::from_html("<p>あ</p>", "t").unwrap();
        let mut builder =
            PaginationCache::builder(&book, &LayoutSettings::default(), LayoutEnvironmentKey(0))
                .unwrap();
        builder.push(&many_pages(2)).unwrap();
        builder.push(&many_pages(2)).unwrap();
        assert_eq!(
            builder.push(&many_pages(3)),
            Err(CacheError::ChapterConflict(0))
        );
        assert_eq!(builder.finish().unwrap().page_count(), 2);
    }
}
