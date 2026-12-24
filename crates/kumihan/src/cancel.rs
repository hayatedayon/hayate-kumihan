//! Stopping the opening of a book part way.
//!
//! The token of [`OpenOptions`](crate::OpenOptions) is kept for the thread
//! while the book is opened, so that the readers can look at it without passing
//! it along. They look once for each piece of data: at every read, which is at
//! most [`STEP`] bytes, and at every record, entry or page of a loop.
//!
//! The token is that of the thread that opens the book. Work that an opening
//! hands to other threads would not see it, and would have to be given the
//! token itself. An opening made inside another without a token is not stopped
//! by the outer one, whose last look still turns its own result into
//! `Cancelled`.

use std::cell::RefCell;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::book::{Error, Result};
use crate::CancelToken;

/// The most that is read between two looks at the token.
const STEP: usize = 64 * 1024;

thread_local! {
    static CURRENT: RefCell<Option<CancelToken>> = const { RefCell::new(None) };
}

/// Puts back the token of the caller, also when a panic unwinds.
struct Restore(Option<CancelToken>);

impl Drop for Restore {
    fn drop(&mut self) {
        CURRENT.set(self.0.take());
    }
}

/// Run `open` so that `token` stops it. Once the token is cancelled the result
/// is [`ErrorKind::Cancelled`](crate::ErrorKind::Cancelled), whatever `open`
/// made of the reads that were refused.
pub(crate) fn scope<T>(token: Option<&CancelToken>, open: impl FnOnce() -> Result<T>) -> Result<T> {
    let _restore = Restore(CURRENT.replace(token.cloned()));
    check()?;
    let result = open();
    check()?;
    result
}

/// `Err` once the token of the opening in progress is cancelled.
pub(crate) fn check() -> Result<()> {
    if is_cancelled() {
        Err(Error::open_cancelled())
    } else {
        Ok(())
    }
}

/// Whether the token of the opening in progress is cancelled.
pub(crate) fn is_cancelled() -> bool {
    CURRENT.with_borrow(|token| {
        token.as_ref().is_some_and(|token| {
            #[cfg(test)]
            tests::count(token);
            token.is_cancelled()
        })
    })
}

/// Looks at the token once for every [`STEP`] of a loop that walks a long text
/// character by character.
#[derive(Default)]
pub(crate) struct Pace {
    next: usize,
}

impl Pace {
    /// Whether to stop, with `position` the place the loop has got to.
    pub(crate) fn stop(&mut self, position: usize) -> bool {
        if position < self.next {
            return false;
        }
        self.next = position.saturating_add(STEP);
        is_cancelled()
    }
}

/// A reader that looks at the token at every read.
pub(crate) struct Stoppable<R>(pub(crate) R);

impl<R: Read> Read for Stoppable<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if is_cancelled() {
            // Not `Interrupted`, which `read_to_end` would try again.
            return Err(std::io::Error::other("the opening was cancelled"));
        }
        let len = buf.len().min(STEP);
        self.0.read(&mut buf[..len])
    }
}

impl<R: Seek> Seek for Stoppable<R> {
    fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
        self.0.seek(position)
    }
}

/// [`std::fs::read`] that can be stopped.
#[allow(dead_code)] // 形式の feature がどれも無いと、呼ぶ所が無い
pub(crate) fn read_file(path: &Path) -> Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    let size = file.metadata().map_or(0, |meta| meta.len());
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(usize::try_from(size).unwrap_or(usize::MAX))
        .map_err(|_| Error::limit_exceeded("file size"))?;
    Stoppable(file).read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::Cell;

    use crate::CancelToken;

    thread_local! {
        static LOOKS: Cell<usize> = const { Cell::new(0) };
        static CANCEL_AT: Cell<usize> = const { Cell::new(usize::MAX) };
    }

    pub(super) fn count(token: &CancelToken) {
        let looks = LOOKS.get() + 1;
        LOOKS.set(looks);
        if looks >= CANCEL_AT.get() {
            token.cancel();
        }
    }

    /// Run `f`, cancelling its token at the `at`-th look, and give the number
    /// of looks there were.
    pub(crate) fn cancelling_at<T>(at: usize, f: impl FnOnce() -> T) -> (T, usize) {
        LOOKS.set(0);
        CANCEL_AT.set(at);
        let result = f();
        CANCEL_AT.set(usize::MAX);
        (result, LOOKS.get())
    }
}
