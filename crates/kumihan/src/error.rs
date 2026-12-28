//! The error type shared by opening, laying out and exporting books.
//!
//! One type for every failure that a caller can hit, with a
//! [`ErrorKind`] to branch on. Errors of the libraries behind the
//! scenes (zip, XML) never appear in the public API: their message
//! is kept in the text of the error, not as a typed source, so a
//! major update of those libraries cannot break callers. The one
//! exception is a search pattern that does not compile: the
//! compiler's error is the `source`, to be read as text. Its type
//! is not part of the API.

use std::fmt;

/// What went wrong, in terms a caller can act on.
///
/// New kinds may be added in a minor release, so a `match` needs a
/// wildcard arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// Reading a file failed (it does not exist, it cannot be read, ...).
    /// [`Error::io_error_kind`] tells which.
    Io,
    /// The input is damaged, malformed or lacks a required part.
    Corrupt,
    /// The input is recognised but deliberately not supported
    /// (for example a DRM-protected book), or the format is not
    /// compiled in (the `pdf` and `cb7` features).
    Unsupported,
    /// The input exceeded a resource limit meant to protect the
    /// host from hostile books (see `crates/kumihan/docs/security.md` in the repository).
    LimitExceeded,
    /// No font is available, so nothing can be laid out. Install a
    /// system font or load one with
    /// [`Engine::load_user_font_bytes`](crate::Engine::load_user_font_bytes).
    NoFonts,
    /// A panic inside the library was caught at a public entry
    /// point and turned into this error.
    Panicked,
    /// An argument has a value that is never valid, such as a drawing scale
    /// that is zero, negative, not a number or far outside the supported range,
    /// a number in [`LayoutSettings`](crate::LayoutSettings) that cannot be laid
    /// out (see [`LayoutSettings::validate`](crate::LayoutSettings::validate)),
    /// or a chapter index that is not a chapter of the book.
    InvalidInput,
    /// The call was stopped by its [`CancelToken`](crate::CancelToken). No
    /// book, facts or pages were returned, and a session can be used again.
    Cancelled,
    /// What was asked for is not in the book, such as the chapter or the
    /// place an EPUB CFI names.
    NotFound,
    /// A PDF is encrypted with a password, and
    /// [`OpenOptions::password`](crate::OpenOptions::password) gave none or a
    /// wrong one.
    PasswordRequired,
    /// The regular expression of a search did not compile, or regular
    /// expressions are not compiled in (the `regex` feature). When the
    /// expression did not compile, the
    /// [`source`](std::error::Error::source) says where it is wrong.
    InvalidRegex,
}

/// The error of every fallible public function that opens, lays out
/// or exports a book.
///
/// Use [`Error::kind`] to branch; `Display` gives a message that is
/// meant for logs and for showing to a user as is.
#[derive(Debug)]
pub struct Error {
    kind: ErrorKind,
    detail: Detail,
    chapter: Option<usize>,
}

/// How the message is held. Messages built from `&'static str`
/// parts need no allocation, because many call sites build an
/// error eagerly (`ok_or(Error::missing(..))`) and then succeed.
#[derive(Debug)]
enum Detail {
    Static(&'static str),
    Prefixed(&'static str, &'static str),
    Owned(String),
    Io(std::io::Error),
    /// An `Unsupported` failure because the book is protected.
    Protected(crate::info::Protection, &'static str),
    /// A search pattern that did not compile.
    #[cfg(feature = "regex")]
    Regex(regex::Error),
    Cache(crate::cache::CacheError),
}

/// `Result` with [`Error`] as the default error type.
pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    /// The kind of failure.
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// For [`ErrorKind::Io`], the kind of the underlying I/O error
    /// (file not found, permission denied, ...). `None` for other
    /// kinds.
    pub fn io_error_kind(&self) -> Option<std::io::ErrorKind> {
        match &self.detail {
            Detail::Io(error) => Some(error.kind()),
            _ => None,
        }
    }

    /// The chapter the failure is about, as an index in the reading order.
    ///
    /// These set it when one chapter cannot be read:
    /// [`book_stats`](crate::contents::book_stats),
    /// [`book_links`](crate::contents::book_links),
    /// [`external_links`](crate::contents::external_links),
    /// [`book_images`](crate::contents::book_images),
    /// [`footnotes`](crate::notes::footnotes),
    /// [`note_references`](crate::notes::note_references),
    /// [`footnote_for_href`](crate::notes::footnote_for_href),
    /// [`reading_progress`](crate::reading::reading_progress),
    /// [`Book::position_at_fraction`](crate::book::Book::position_at_fraction),
    /// [`BookRange::chapter_ranges`](crate::location::BookRange::chapter_ranges),
    /// [`Book::cfi_for_range`](crate::book::Book::cfi_for_range),
    /// [`Book::text_in`](crate::book::Book::text_in),
    /// [`speech::book_ssml`](crate::speech::book_ssml),
    /// [`BookSession::book_ssml`](crate::BookSession::book_ssml), the `_with`
    /// forms of these, and the [`error`](crate::UnreadChapter::error) of a
    /// chapter that a search could not read. A function that takes a position
    /// or one chapter may leave it `None`, as the caller knows the chapter.
    /// The message does not name it.
    pub fn chapter_index(&self) -> Option<usize> {
        self.chapter
    }

    /// 文を `max` バイトまでに、字の切れ目で切る。切った文の終わりには `…` を付ける。
    pub(crate) fn shortened(mut self, max: usize) -> Self {
        const MARK: char = '…';
        if let Detail::Owned(text) = &mut self.detail {
            if text.len() > max {
                let room = max.saturating_sub(MARK.len_utf8());
                text.truncate(text.floor_char_boundary(room));
                text.push(MARK);
                text.shrink_to_fit();
            }
        }
        self
    }

    pub(crate) fn in_chapter(mut self, chapter_index: usize) -> Self {
        self.chapter = Some(chapter_index);
        self
    }

    /// Build an error of `kind` with a human-readable message.
    ///
    /// For code that builds on this crate (for example a renderer) and
    /// reports failures with the same error type.
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            detail: Detail::Owned(message.into()),
            chapter: None,
        }
    }

    pub(crate) fn io(error: std::io::Error) -> Self {
        Self {
            kind: ErrorKind::Io,
            detail: Detail::Io(error),
            chapter: None,
        }
    }

    cfg_zip! {
        pub(crate) fn zip(error: zip::result::ZipError) -> Self {
            Self::new(ErrorKind::Corrupt, format!("zip: {error}"))
        }
    }

    cfg_xml! {
        pub(crate) fn xml(error: quick_xml::Error) -> Self {
            Self::new(ErrorKind::Corrupt, format!("xml: {error}"))
        }
    }

    pub(crate) fn open_cancelled() -> Self {
        Self {
            kind: ErrorKind::Cancelled,
            detail: Detail::Static("the opening was cancelled"),
            chapter: None,
        }
    }

    pub(crate) fn cancelled() -> Self {
        Self {
            kind: ErrorKind::Cancelled,
            detail: Detail::Static("the layout was cancelled"),
            chapter: None,
        }
    }

    #[cfg(feature = "regex")]
    pub(crate) fn regex(error: regex::Error) -> Self {
        Self {
            kind: ErrorKind::InvalidRegex,
            detail: Detail::Regex(error),
            chapter: None,
        }
    }

    #[cfg(not(feature = "regex"))]
    pub(crate) fn regex_off() -> Self {
        Self {
            kind: ErrorKind::InvalidRegex,
            detail: Detail::Static(
                "invalid regular expression: regular expressions (feature `regex` is disabled)",
            ),
            chapter: None,
        }
    }

    pub(crate) fn invalid_input(message: &'static str) -> Self {
        Self {
            kind: ErrorKind::InvalidInput,
            detail: Detail::Static(message),
            chapter: None,
        }
    }

    pub(crate) fn not_found(message: &'static str) -> Self {
        Self {
            kind: ErrorKind::NotFound,
            detail: Detail::Static(message),
            chapter: None,
        }
    }

    pub(crate) fn corrupt(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Corrupt, message)
    }

    pub(crate) fn missing(what: &'static str) -> Self {
        Self {
            kind: ErrorKind::Corrupt,
            detail: Detail::Prefixed("missing", what),
            chapter: None,
        }
    }

    pub(crate) fn limit_exceeded(what: &'static str) -> Self {
        Self {
            kind: ErrorKind::LimitExceeded,
            detail: Detail::Prefixed("limit exceeded", what),
            chapter: None,
        }
    }

    pub(crate) fn unsupported(what: &'static str) -> Self {
        Self {
            kind: ErrorKind::Unsupported,
            detail: Detail::Prefixed("unsupported", what),
            chapter: None,
        }
    }

    /// A book whose content is protected: `Unsupported` for a full opening, and
    /// a mark on the bibliographic facts ([`Error::protection`]).
    pub(crate) fn protected(protection: crate::info::Protection, what: &'static str) -> Self {
        Self {
            kind: ErrorKind::Unsupported,
            detail: Detail::Protected(protection, what),
            chapter: None,
        }
    }

    /// A PDF that the empty password and the one given, if any, do not open.
    #[cfg(feature = "pdf")]
    pub(crate) fn password_required(what: &'static str) -> Self {
        Self {
            kind: ErrorKind::PasswordRequired,
            detail: Detail::Protected(crate::info::Protection::PasswordRequired, what),
            chapter: None,
        }
    }

    /// What protects the book, when that is why it could not be opened.
    pub(crate) fn protection(&self) -> Option<crate::info::Protection> {
        match &self.detail {
            Detail::Protected(protection, _) => Some(*protection),
            _ => None,
        }
    }

    pub(crate) fn cache(kind: ErrorKind, error: crate::cache::CacheError) -> Self {
        Self {
            kind,
            detail: Detail::Cache(error),
            chapter: None,
        }
    }

    pub(crate) fn no_fonts() -> Self {
        Self {
            kind: ErrorKind::NoFonts,
            detail: Detail::Static(
                "no fonts available: install a system font or load one with load_user_font_bytes",
            ),
            chapter: None,
        }
    }

    pub(crate) fn panicked(message: impl fmt::Display) -> Self {
        Self::new(
            ErrorKind::Panicked,
            format!("internal error (panic caught): {message}"),
        )
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.detail {
            Detail::Static(text) => f.write_str(text),
            Detail::Prefixed(prefix, what) => write!(f, "{prefix}: {what}"),
            Detail::Owned(text) => f.write_str(text),
            Detail::Io(error) => write!(f, "io: {error}"),
            Detail::Protected(_, what) if self.kind == ErrorKind::PasswordRequired => {
                write!(f, "password required: {what}")
            }
            Detail::Protected(_, what) => write!(f, "unsupported: {what}"),
            #[cfg(feature = "regex")]
            Detail::Regex(error) => write!(f, "invalid regular expression: {error}"),
            Detail::Cache(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.detail {
            Detail::Io(error) => Some(error),
            #[cfg(feature = "regex")]
            Detail::Regex(error) => Some(error),
            Detail::Cache(error) => Some(error),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::io(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error as _;

    #[test]
    fn messages_keep_the_wording_of_the_old_variants() {
        assert_eq!(
            Error::missing("container").to_string(),
            "missing: container"
        );
        assert_eq!(
            Error::limit_exceeded("zip entry count").to_string(),
            "limit exceeded: zip entry count"
        );
        assert_eq!(
            Error::unsupported("cbr format").to_string(),
            "unsupported: cbr format"
        );
        assert_eq!(
            Error::panicked("boom").to_string(),
            "internal error (panic caught): boom"
        );
    }

    #[test]
    fn kinds_follow_the_constructors() {
        assert_eq!(Error::missing("x").kind(), ErrorKind::Corrupt);
        assert_eq!(Error::limit_exceeded("x").kind(), ErrorKind::LimitExceeded);
        assert_eq!(Error::unsupported("x").kind(), ErrorKind::Unsupported);
        assert_eq!(Error::panicked("x").kind(), ErrorKind::Panicked);
        assert_eq!(Error::no_fonts().kind(), ErrorKind::NoFonts);
    }

    #[test]
    fn only_io_errors_have_a_source() {
        let io = Error::from(std::io::Error::from(std::io::ErrorKind::NotFound));
        assert_eq!(io.kind(), ErrorKind::Io);
        assert_eq!(io.io_error_kind(), Some(std::io::ErrorKind::NotFound));
        assert!(io.source().is_some());
        let other = Error::missing("x");
        assert_eq!(other.io_error_kind(), None);
        assert!(other.source().is_none());
    }

    #[test]
    fn the_error_is_send_and_sync() {
        fn assert<T: Send + Sync>() {}
        assert::<Error>();
        assert::<ErrorKind>();
    }
}
