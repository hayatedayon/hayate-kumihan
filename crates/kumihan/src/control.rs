//! 組版 1 回ごとに渡すもの。取り消しの印と、進み具合を受け取る関数。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::{Error, Result};

/// A flag that stops layout calls and the opening of a book, set from any thread.
///
/// The same token may be given to an opening, with
/// [`OpenOptions::with_cancel_token`](crate::OpenOptions::with_cancel_token),
/// and to layout calls, so that giving up on a book is said once.
///
/// For a layout call, make one, keep a clone, and give it to the call with
/// [`LayoutControl::cancel_token`]. [`CancelToken::cancel`] makes the call return
/// [`ErrorKind::Cancelled`](crate::ErrorKind::Cancelled) instead of pages; the
/// session can lay out again right away.
///
/// A token cannot be reset. A call given a token that is already cancelled
/// returns `Cancelled` without laying out anything, so make a new token for the
/// next layout or opening.
#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    cancelled: Arc<AtomicBool>,
}

/// Two tokens are equal when they are the same token: one is a clone of the
/// other, and cancelling either cancels both. Two new tokens are not equal.
impl PartialEq for CancelToken {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.cancelled, &other.cancelled)
    }
}

impl Eq for CancelToken {}

impl CancelToken {
    /// A token that is not cancelled.
    pub fn new() -> Self {
        Self::default()
    }

    /// Cancel every call this token (or a clone of it) was given to.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    /// Whether [`CancelToken::cancel`] was called.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
}

/// `Err` of the kind [`ErrorKind::Cancelled`](crate::ErrorKind::Cancelled)
/// once `cancel` is cancelled.
pub(crate) fn stop_if_cancelled(cancel: Option<&CancelToken>) -> Result<()> {
    match cancel {
        Some(cancel) if cancel.is_cancelled() => Err(Error::cancelled()),
        _ => Ok(()),
    }
}

/// How far a layout call has got. See [`LayoutControl::on_progress`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Progress {
    /// The number of chapters finished so far, from 1 up to `total`.
    pub done: usize,
    /// The number of chapters this call lays out. When it is 0, the function is
    /// not called at all.
    pub total: usize,
    /// The index of the chapter that was just finished. Chapters laid out in
    /// parallel finish in any order.
    pub chapter_index: usize,
}

/// What one layout call takes besides the settings: a way to cancel it and a
/// function to report progress to. Both are optional.
///
/// It is used by [`BookSession::layout_with`](crate::BookSession::layout_with)
/// and the other `_with` methods.
///
/// ```
/// use hayate_kumihan::{CancelToken, Engine, ErrorKind, LayoutControl, LayoutSettings};
///
/// # fn main() -> hayate_kumihan::Result<()> {
/// let mut engine = Engine::new();
/// # // The test font is not part of the published crate, so end without typesetting where it is missing.
/// # let font = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fonts/HayateTestSerif.ttf");
/// # let Ok(font) = std::fs::read(font) else { return Ok(()) };
/// # engine.load_user_font_bytes(&font)?;
/// let book = hayate_kumihan::Book::from_html("<p>text</p>", "title")?;
/// let mut session = engine.session(&book)?;
/// let token = CancelToken::new();
/// // Keep a clone to cancel from another thread.
/// let for_ui = token.clone();
/// let control = LayoutControl::new()
///     .cancel_token(&token)
///     .on_progress(move |progress| {
///         println!("{}/{}", progress.done, progress.total);
///         // Stop after the first chapter, as a user might.
///         for_ui.cancel();
///     });
/// let result = session.layout_with(&LayoutSettings::default(), control);
/// assert_eq!(result.unwrap_err().kind(), ErrorKind::Cancelled);
/// # Ok(())
/// # }
/// ```
///
/// `LayoutControl` is not `Send`, because its progress function runs on the
/// thread that calls the layout method and so need not be `Send`: make it on
/// that thread, and give other threads a clone of the [`CancelToken`].
#[derive(Default)]
pub struct LayoutControl<'a> {
    cancel: Option<CancelToken>,
    progress: Option<Box<dyn FnMut(Progress) + 'a>>,
}

impl<'a> LayoutControl<'a> {
    /// Nothing to cancel and no progress: the same as the methods without
    /// `_with`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Stop the call when `token` is cancelled. The call then returns
    /// [`ErrorKind::Cancelled`](crate::ErrorKind::Cancelled) and no pages. A
    /// cancellation that comes just as the call returns may be too late, and the
    /// call returns its pages.
    ///
    /// The call does not stop at once. It looks at the token between steps of
    /// the work, such as two lines of a paragraph or two rows of a table, and
    /// a single step such as parsing a large chapter or decoding one image runs
    /// to its end first.
    ///
    /// A cancelled call may still return another failure that happened at about
    /// the same time, such as a part of the book that could not be read; look at
    /// the token to tell whether the call was cancelled.
    pub fn cancel_token(mut self, token: &CancelToken) -> Self {
        self.cancel = Some(token.clone());
        self
    }

    /// Call `report` each time a chapter is finished, with `done` going from 1
    /// to `total` one at a time. It is called on the thread that called the
    /// layout method, also when the chapters are laid out in parallel, so it
    /// should return quickly. It is not called any more after the call has been
    /// cancelled. A panic in it makes the call return
    /// [`ErrorKind::Panicked`](crate::ErrorKind::Panicked); the session stays
    /// usable.
    pub fn on_progress(mut self, report: impl FnMut(Progress) + 'a) -> Self {
        self.progress = Some(Box::new(report));
        self
    }

    pub(crate) fn token(&self) -> Option<&CancelToken> {
        self.cancel.as_ref()
    }

    /// 取り消されていれば、その誤り。
    pub(crate) fn check(&self) -> Result<()> {
        match &self.cancel {
            Some(token) if token.is_cancelled() => Err(Error::cancelled()),
            _ => Ok(()),
        }
    }

    pub(crate) fn report(&mut self, done: usize, total: usize, chapter_index: usize) {
        if self.check().is_err() {
            return;
        }
        if let Some(report) = &mut self.progress {
            report(Progress {
                done,
                total,
                chapter_index,
            });
        }
    }
}

/// The same as `LayoutControl::new().cancel_token(token)`.
impl<'a> From<&CancelToken> for LayoutControl<'a> {
    fn from(token: &CancelToken) -> Self {
        Self::new().cancel_token(token)
    }
}

impl std::fmt::Debug for LayoutControl<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LayoutControl")
            .field("cancel", &self.cancel)
            .field("on_progress", &self.progress.is_some())
            .finish()
    }
}
