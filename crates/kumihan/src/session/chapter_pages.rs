//! 章 1 つのページを 1 枚ずつ渡す。今は最初の呼び出しで章を全部組み、ページの列を持って順に渡す。
use std::collections::VecDeque;
use std::sync::Arc;

use super::{settled_key, BookSession, Laid};
use crate::cache::settings_cache_key;
use crate::fonts::LayoutEnvironmentKey;
use crate::location::{moved_page, PageBounds};
use crate::pagination::{ChapterSpans, PaginationSource, Spans};
use crate::{
    layout, BookPosition, ChapterRange, CharOffset, Error, ErrorKind, LayoutControl,
    LayoutSettings, LayoutWarning, Page, Pagination, Result,
};

/// The pages of one chapter, taken one at a time: make one with
/// [`BookSession::chapter_pages`].
///
/// Collecting [`next_page`](Self::next_page) to the end gives the pages of
/// [`BookSession::layout_chapter`] for the same book, settings and fonts, with
/// the same warnings. [`skip_page`](Self::skip_page) gives the range of the page
/// without handing it over, and the two can be mixed in any order. The position
/// only moves forward; to go back, make a new one and use
/// [`skip_to`](Self::skip_to).
///
/// It does not borrow the session: the session is passed to each call, and can
/// be used for other work, including other `ChapterPages`, in between. It must
/// be the session that made it, or the call fails with
/// [`ErrorKind::InvalidInput`].
///
/// For now the first call that moves it lays out the whole chapter before it
/// returns: that call takes as long as laying out the chapter, and uses the
/// memory of all its pages. The pages not yet taken are held until it is
/// dropped.
///
/// Once a call has returned an error, every later call returns an error of the
/// same kind; make a new one to carry on. This includes
/// [`ErrorKind::Cancelled`].
pub struct ChapterPages {
    session: Arc<()>,
    chapter_index: usize,
    settings: LayoutSettings,
    /// 組んだ後だけ `Some`。
    laid: Option<LaidChapter>,
    next: usize,
    warnings: Vec<LayoutWarning>,
    failed: Option<(ErrorKind, String)>,
}

struct LaidChapter {
    /// まだ渡していないページ。
    pages: VecDeque<Page>,
    /// 章の全ページの境。
    spans: ChapterSpans,
    /// 組んだときの字体の鍵。
    key: LayoutEnvironmentKey,
    /// 最後のページまで進んだときに決まる、`Pagination` の元。
    finished: Option<(PaginationSource, LayoutEnvironmentKey)>,
}

impl std::fmt::Debug for ChapterPages {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChapterPages")
            .field("chapter_index", &self.chapter_index)
            .field("next_page_index", &self.next)
            .finish_non_exhaustive()
    }
}

impl BookSession {
    /// Take the pages of one chapter one at a time. Nothing is laid out here:
    /// only `settings` and `chapter_index` are checked, and the other errors of
    /// [`BookSession::layout_chapter`] come from the first call that moves the
    /// result.
    ///
    /// ```
    /// # use hayate_kumihan::{Book, Engine, LayoutControl, LayoutSettings};
    /// # fn main() -> hayate_kumihan::Result<()> {
    /// # let mut engine = Engine::builder().system_fonts(false).build();
    /// # engine.load_user_font_bytes(include_bytes!("../../tests/fonts/HayateTestSerif.ttf"))?;
    /// # let mut session = engine.session(&Book::from_text("a", "t")?)?;
    /// let settings = LayoutSettings::default();
    /// let mut chapter = session.chapter_pages(0, &settings)?;
    /// while let Some(page) = chapter.next_page(&mut session, LayoutControl::new())? {
    ///     // draw `page`
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn chapter_pages(
        &mut self,
        chapter_index: usize,
        settings: &LayoutSettings,
    ) -> Result<ChapterPages> {
        let settings = settings.checked()?;
        if chapter_index >= self.book.chapter_len() {
            return Err(super::chapter_out_of_range(
                chapter_index,
                self.book.chapter_len(),
            ));
        }
        Ok(ChapterPages {
            session: Arc::clone(&self.identity),
            chapter_index,
            settings,
            laid: None,
            next: 0,
            warnings: Vec::new(),
            failed: None,
        })
    }
}

impl ChapterPages {
    /// The next page. `None` when the chapter has no more.
    ///
    /// `control` is always taken, here and in [`skip_page`](Self::skip_page) and
    /// [`skip_to`](Self::skip_to), because the first call typesets the whole
    /// chapter and a caller has to be able to stop it: pass
    /// [`LayoutControl::new`] to run to the end. The progress function of
    /// `control` is not called.
    pub fn next_page(
        &mut self,
        session: &mut BookSession,
        control: LayoutControl<'_>,
    ) -> Result<Option<Page>> {
        self.ready(session, &control)?;
        Ok(self.take(session))
    }

    /// Move past the next page, giving its [`Page::range`] only. `None` when the
    /// chapter has no more.
    pub fn skip_page(
        &mut self,
        session: &mut BookSession,
        control: LayoutControl<'_>,
    ) -> Result<Option<ChapterRange>> {
        self.ready(session, &control)?;
        Ok(self.take(session).map(|page| page.range()))
    }

    /// Skip up to the page that holds `offset`, as [`BookPosition::page_in`]
    /// finds it, so that the next [`next_page`](Self::next_page) returns that
    /// page. An offset past the end of the chapter stops before the last page.
    /// When that page is already behind, nothing moves.
    pub fn skip_to(
        &mut self,
        session: &mut BookSession,
        offset: CharOffset,
        control: LayoutControl<'_>,
    ) -> Result<()> {
        self.ready(session, &control)?;
        let target = self.page_holding(offset);
        while self.next < target && self.take(session).is_some() {}
        Ok(())
    }

    /// The index in the chapter of the page that the next call returns or
    /// skips.
    pub fn next_page_index(&self) -> usize {
        self.next
    }

    /// The warnings of the chapter so far. More can appear until the chapter is
    /// finished; then they are those of [`BookSession::layout_chapter`].
    pub fn warnings(&self) -> &[LayoutWarning] {
        &self.warnings
    }

    /// The ranges of the pages of the chapter and the keys they were made with.
    /// `None` until the last page has been returned or skipped.
    ///
    /// When fonts were added after the chapter was begun and before its last
    /// page, the [`layout_environment_key`](Pagination::layout_environment_key)
    /// is one no set of fonts has, as for
    /// [`Layout::layout_environment_key`](crate::Layout::layout_environment_key).
    pub fn pagination(&self) -> Option<Pagination> {
        let (source, key) = self.laid.as_ref()?.finished.as_ref()?;
        Some(source.pagination(*key))
    }

    /// 呼び出しを受けられる状態にする。まだなら章を組む。`Err` を返したら、以後ずっと `Err`。
    fn ready(&mut self, session: &mut BookSession, control: &LayoutControl<'_>) -> Result<()> {
        if let Some((kind, message)) = &self.failed {
            return Err(Error::new(*kind, message.clone()));
        }
        let result = self.lay(session, control);
        if let Err(error) = &result {
            self.failed = Some((
                error.kind(),
                format!("the chapter pages ended with an earlier error: {error}"),
            ));
            self.laid = None;
        }
        result
    }

    fn lay(&mut self, session: &mut BookSession, control: &LayoutControl<'_>) -> Result<()> {
        if !Arc::ptr_eq(&self.session, &session.identity) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "the chapter pages were made by another session",
            ));
        }
        control.check()?;
        if self.laid.is_some() {
            return Ok(());
        }
        let (key, laid) = session.catch_panic(stringify!(chapter_pages), |session| {
            let shared = layout::RunShared::for_call(control.token(), session.fonts.dictionaries())
                .with_ceilings(session.ceilings);
            let held = session.fonts.user_font_holds();
            let laid =
                session.layout_chapter_unguarded(self.chapter_index, &self.settings, &shared)?;
            control.check()?;
            Ok(laid.keeping(&held))
        })?;
        let Laid {
            mut pages,
            mut warnings,
        } = laid;
        for page in &mut pages {
            page.lease = Some(Arc::clone(&session.lease));
        }
        warnings.extend(session.font_warnings());
        self.warnings = warnings;
        self.laid = Some(LaidChapter {
            spans: ChapterSpans::of(&pages),
            pages: pages.into(),
            key,
            finished: None,
        });
        self.finish_if_done(session);
        Ok(())
    }

    /// 組んだページの列から 1 枚取る。
    fn take(&mut self, session: &BookSession) -> Option<Page> {
        let page = self.laid.as_mut()?.pages.pop_front()?;
        self.next += 1;
        self.finish_if_done(session);
        Some(page)
    }

    fn finish_if_done(&mut self, session: &BookSession) {
        let Some(laid) = self.laid.as_mut() else {
            return;
        };
        if !laid.pages.is_empty() || laid.finished.is_some() {
            return;
        }
        let mut spans = Spans::default();
        spans.push_chapter(self.chapter_index, laid.spans.clone());
        let source = PaginationSource {
            book_key: session.book_key.clone(),
            settings_key: settings_cache_key(&self.settings),
            spans: Arc::new(spans),
        };
        let key = settled_key(laid.key, session.layout_environment_key());
        laid.finished = Some((source, key));
    }

    /// `offset` を持つページの番号。章の終わりより後ろなら最後のページ。
    fn page_holding(&self, offset: CharOffset) -> usize {
        let Some(laid) = self.laid.as_ref() else {
            return 0;
        };
        let count = laid.spans.pages.len();
        let last = count.saturating_sub(1);
        if let Some(page) = moved_page(&laid.spans.moved, 0..count, offset) {
            return page;
        }
        if laid.spans.pages.iter().all(|span| span.end < offset) {
            return last;
        }
        BookPosition::new(self.chapter_index, offset)
            .page_among(laid.spans.pages.iter().map(|span| PageBounds {
                chapter_index: self.chapter_index,
                start: span.start,
                end: span.end,
                has_text: span.has_text,
            }))
            .unwrap_or(last)
    }
}
