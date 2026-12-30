//! 本の資源を 1 つずつ読む口。[`Book::resource`] と [`Book::open_resource`]。
//!
//! EPUB と Web Publication の本は、開いた元（ファイルのパスか読み手）を覚えておき、メモリに無い資源は
//! そこから読む。zip の項目の表は、初めて呼ばれたときに作る。呼ばない本は、パスとファイルの大きさ・
//! 更新時刻を覚えるだけになる。

use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::Arc;

use crate::book::{Book, MAX_RESOURCE_BYTES};
use crate::formats::Format;
use crate::CancelToken;
use crate::{Error, ErrorKind, Result};

#[cfg(any(feature = "epub", feature = "web"))]
mod source;
#[cfg(feature = "epub")]
pub(crate) use source::Heads;
#[cfg(any(feature = "epub", feature = "web"))]
pub(crate) use source::{keep_bytes, keep_path, keep_reader, Source, Stamp};

/// 元を持たない build では、どの本も元を持たない。
#[cfg(not(any(feature = "epub", feature = "web")))]
mod no_source {
    #[derive(Debug)]
    pub(crate) enum Source {}
    pub(crate) struct Stamp;

    pub(crate) fn keep_path(_: &mut crate::book::Book, _: &std::path::Path, _: Option<Stamp>) {}

    pub(crate) fn keep_reader<R>(_: &mut crate::book::Book, _: R, _: bool) {}

    pub(crate) fn keep_bytes(_: &mut crate::book::Book, _: &[u8], _: bool) -> crate::Result<()> {
        Ok(())
    }

    impl Stamp {
        pub(crate) fn before(_: &std::path::Path, _: crate::formats::Format) -> Option<Self> {
            None
        }
    }
}
#[cfg(not(any(feature = "epub", feature = "web")))]
pub(crate) use no_source::{keep_bytes, keep_path, keep_reader, Source, Stamp};

/// 暗号の一覧に載る項目の、中身の種類。
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(not(feature = "epub"), allow(dead_code))]
pub(crate) enum Held {
    Image,
    Font,
    /// spine の章の文書。
    Document,
}

/// BOM と空白の後の字。
#[cfg_attr(not(any(feature = "epub", feature = "web")), allow(dead_code))]
fn after_blank(head: &[u8]) -> &[u8] {
    head.strip_prefix(b"\xef\xbb\xbf")
        .unwrap_or(head)
        .trim_ascii_start()
}

/// `head` が、暗号化していない `kind` の印で始まるか。SVG は根の要素が入る所まで要る。
#[cfg_attr(not(any(feature = "epub", feature = "web")), allow(dead_code))]
pub(crate) fn looks_plain(head: &[u8], kind: Held) -> bool {
    // UTF-16 の文書は、BOM の次が `<` か空白。BOM の 2 バイトだけでは、たまたま合う。
    let utf16 = match head {
        [0xFF, 0xFE, first, 0, ..] | [0xFE, 0xFF, 0, first, ..] => {
            matches!(first, b'<' | b' ' | b'\t' | b'\r' | b'\n')
        }
        _ => false,
    };
    match kind {
        Held::Font => [
            &[0x00, 0x01, 0x00, 0x00][..],
            b"OTTO",
            b"true",
            b"ttcf",
            b"wOFF",
            b"wOF2",
        ]
        .iter()
        .any(|magic| head.starts_with(magic)),
        Held::Image => {
            utf16
                || head.starts_with(b"\x89PNG")
                || head.starts_with(&[0xFF, 0xD8])
                || head.starts_with(b"GIF8")
                || head.starts_with(&[0x1F, 0x8B])
                || head.starts_with(b"BM")
                || head.get(4..8) == Some(b"ftyp")
                || (head.starts_with(b"RIFF") && head.get(8..12) == Some(b"WEBP"))
                || crate::image::root_is_svg(head)
        }
        Held::Document => {
            let text = after_blank(head);
            let starts = |mark: &[u8]| {
                text.get(..mark.len())
                    .is_some_and(|found| found.eq_ignore_ascii_case(mark))
            };
            // 根の要素の名前は、接頭辞を除いて比べる。
            let root = || {
                let name = text
                    .strip_prefix(b"<")?
                    .split(|b| b.is_ascii_whitespace() || matches!(b, b'>' | b'/'))
                    .next()?;
                name.rsplit(|&b| b == b':').next()
            };
            utf16
                || [&b"<?xml"[..], b"<!doctype", b"<!--"]
                    .iter()
                    .any(|mark| starts(mark))
                || root().is_some_and(|name| {
                    name.eq_ignore_ascii_case(b"html") || name.eq_ignore_ascii_case(b"svg")
                })
        }
    }
}

/// 本の一覧表の項目の種類が、音声か動画か。
#[cfg_attr(not(any(feature = "epub", feature = "web")), allow(dead_code))]
pub(crate) fn is_media(media_type: &str) -> bool {
    media_type.starts_with("audio/") || media_type.starts_with("video/")
}

/// Reads one resource of a book, as [`Book::open_resource`] gives it.
///
/// A failure of `read` is a [`std::io::Error`] that holds the library's
/// [`Error`]: `error.get_ref().and_then(|e| e.downcast_ref::<hayate_kumihan::Error>())`
/// gives its [`ErrorKind`]. [`Error::in_io`] does the same.
///
/// Seeking costs nothing for a resource that is stored without compression.
/// For a compressed one, seeking forward reads and drops what is in between,
/// and seeking back expands it again from its beginning. The check value of
/// the archive is verified only when the resource is read from beginning to
/// end without skipping.
///
/// A reader of a book opened by a path holds its own open file until it is
/// dropped.
pub struct ResourceReader {
    body: Body,
    pos: u64,
    media_type: Option<String>,
    cancel: Option<CancelToken>,
    /// 読みか移動の途中で落ちた。中の位置と展開の進みが分からないので、もう読まない。
    broken: bool,
}

enum Body {
    Held(Arc<[u8]>),
    #[cfg(any(feature = "epub", feature = "web"))]
    Entry(Box<source::Entry>),
}

impl ResourceReader {
    /// Stops reading once `cancel` is cancelled: `read` then fails with
    /// [`ErrorKind::Cancelled`], also in the middle of a long seek forward.
    /// The reader can be read again with another token.
    #[must_use]
    pub fn with_cancel(mut self, cancel: CancelToken) -> Self {
        self.cancel = Some(cancel);
        self
    }

    /// The size of the resource in bytes.
    ///
    /// For a resource read from the archive this is the size the archive
    /// declares. No more than this is ever given, and reading fails when the
    /// resource turns out shorter or longer, so do not allocate this much
    /// ahead of reading.
    pub fn len(&self) -> u64 {
        match &self.body {
            Body::Held(bytes) => bytes.len() as u64,
            #[cfg(any(feature = "epub", feature = "web"))]
            Body::Entry(entry) => entry.len(),
        }
    }

    /// Whether the resource has no bytes.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The media type the book declares for the resource, when it declares
    /// one and the resource is read from the file of the book.
    pub fn media_type(&self) -> Option<&str> {
        self.media_type.as_deref()
    }
}

impl fmt::Debug for ResourceReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResourceReader")
            .field("len", &self.len())
            .field("position", &self.pos)
            .field("media_type", &self.media_type)
            .finish_non_exhaustive()
    }
}

impl ResourceReader {
    fn guard<T>(&mut self, run: impl FnOnce(&mut Self) -> io::Result<T>) -> io::Result<T> {
        if self.broken {
            return Err(io::Error::other(Error::corrupt(
                "resource: the reader failed before",
            )));
        }
        match crate::book::guard(|| Ok(run(self))) {
            Ok(result) => result,
            Err(panicked) => {
                self.broken = true;
                Err(io::Error::other(panicked))
            }
        }
    }

    fn read_now(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        // 取り消しを持たない読み手は、呼ぶ側の印を消さない。
        let _watch = self
            .cancel
            .as_ref()
            .map(|cancel| crate::cancel::watch(Some(cancel)));
        crate::cancel::check().map_err(io::Error::other)?;
        let read = match &mut self.body {
            Body::Held(bytes) => {
                let from = usize::try_from(self.pos).map_or(bytes.len(), |at| at.min(bytes.len()));
                let read = buf.len().min(bytes.len() - from);
                buf[..read].copy_from_slice(&bytes[from..from + read]);
                read
            }
            #[cfg(any(feature = "epub", feature = "web"))]
            Body::Entry(entry) => entry.read_at(self.pos, buf)?,
        };
        self.pos += read as u64;
        Ok(read)
    }
}

impl Read for ResourceReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.guard(|reader| reader.read_now(buf))
    }
}

impl Seek for ResourceReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.guard(|reader| reader.seek_now(to))
    }
}

impl ResourceReader {
    fn seek_now(&mut self, to: SeekFrom) -> io::Result<u64> {
        let to = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(by) => self.len().checked_add_signed(by),
            SeekFrom::Current(by) => self.pos.checked_add_signed(by),
        };
        self.pos = to.ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "seek before the beginning")
        })?;
        Ok(self.pos)
    }
}

/// 資源の名前。`href` が持っている名前ならそのまま、違えば `#` と `?` から後ろを落とす。
fn name_of(href: &str, holds: impl Fn(&str) -> bool) -> &str {
    if holds(href) {
        href
    } else {
        href.split(['#', '?']).next().unwrap_or(href)
    }
}

impl Book {
    /// The whole of one resource of the book: an image, a font, a stylesheet,
    /// an audio or a video file, by the name the book gives it, such as
    /// [`OverlayClip::audio_href`](crate::book::OverlayClip::audio_href) or a
    /// name of [`image_infos`](Book::image_infos). A fragment or a query is
    /// ignored. Every entry of the archive can be read by its name, also one
    /// the package document does not list, such as those under `META-INF`.
    ///
    /// Images and fonts the book holds are given from memory, for every book.
    /// Anything else is read from the file of the book, which only EPUB and
    /// Web Publication books keep: those opened by a path, and, when they list
    /// an audio or video file or have a media overlay, those opened by
    /// [`open_reader`](crate::open_reader) or
    /// [`open_bytes`](crate::open_bytes).
    ///
    /// For such a book `open_bytes` keeps a copy of the whole file as long as
    /// the book or a copy of it lives, which
    /// [`release_memory`](Book::release_memory) does not give back. To have no
    /// second copy, pass the bytes to `open_reader` in a
    /// [`std::io::Cursor`].
    ///
    /// Fonts that are obfuscated are restored. Nothing that is encrypted is
    /// given, and no address outside the book is fetched. An image or a font
    /// that `encryption.xml` lists but that starts like a plain one is not
    /// taken to be encrypted: the book holds it. Where `encryption.xml` cannot
    /// be read, nothing is read from the file.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::NotFound`] when the book has no such resource,
    /// [`ErrorKind::Unsupported`] when it cannot be given (the book keeps no
    /// file, the resource is encrypted, or its compression is not supported),
    /// [`ErrorKind::LimitExceeded`] above 64 MiB (use
    /// [`open_resource`](Book::open_resource)), [`ErrorKind::Corrupt`] when it
    /// is damaged, [`ErrorKind::Io`] when the file cannot be read, for example
    /// because it was removed or moved,
    /// [`ErrorKind::SourceChanged`] when the file changed after the book was
    /// opened, and [`ErrorKind::Cancelled`].
    pub fn resource(&self, href: &str, cancel: &CancelToken) -> Result<Arc<[u8]>> {
        crate::book::guard(|| {
            crate::cancel::scope(Some(cancel), || {
                if let Some(bytes) = self.held_resource(href) {
                    return Ok(bytes);
                }
                let (name, source) = self.source_of(href)?;
                #[cfg(any(feature = "epub", feature = "web"))]
                return source.read_whole(self, name, MAX_RESOURCE_BYTES);
                #[cfg(not(any(feature = "epub", feature = "web")))]
                {
                    let _ = name;
                    match *source {}
                }
            })
        })
    }

    /// One resource of the book as a reader, without a limit on its size: for
    /// audio and video files. It reads only as much as it is asked for, and
    /// dropping it stops the reading. The names and the books it serves are
    /// those of [`resource`](Book::resource).
    ///
    /// ```no_run
    /// use std::io::Read;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let book = hayate_kumihan::open("book.epub")?;
    /// if let Some(clip) = book.media_overlays().first().and_then(|o| o.clips().next()) {
    ///     let mut audio = book.open_resource(&clip.audio_href)?;
    ///     let mut start = [0; 4096];
    ///     audio.read(&mut start)?;
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Those of [`resource`](Book::resource), without the limit on the size.
    /// What goes wrong while reading is reported by the reader: see
    /// [`ResourceReader`].
    pub fn open_resource(&self, href: &str) -> Result<ResourceReader> {
        crate::book::guard(|| {
            if let Some(bytes) = self.held_resource(href) {
                return Ok(ResourceReader {
                    body: Body::Held(bytes),
                    pos: 0,
                    media_type: None,
                    cancel: None,
                    broken: false,
                });
            }
            let (name, source) = self.source_of(href)?;
            #[cfg(any(feature = "epub", feature = "web"))]
            {
                let (entry, media_type) = source.entry(self, name)?;
                Ok(ResourceReader {
                    body: Body::Entry(Box::new(entry)),
                    pos: 0,
                    media_type,
                    cancel: None,
                    broken: false,
                })
            }
            #[cfg(not(any(feature = "epub", feature = "web")))]
            {
                let _ = name;
                match *source {}
            }
        })
    }

    /// 本がメモリに持つ画像と字体。
    fn held_resource(&self, href: &str) -> Option<Arc<[u8]>> {
        let name = name_of(href, |name| {
            self.images.contains_key(name) || self.fonts.contains_key(name)
        });
        self.image(name).or_else(|| {
            self.fonts
                .get(name)
                .map(|bytes| Arc::from(bytes.as_slice()))
        })
    }

    /// メモリに無い資源を読む元。
    fn source_of<'a>(&self, href: &'a str) -> Result<(&'a str, &Source)> {
        if crate::data_url::is_name(href) || crate::book::is_outside_url(href) {
            return Err(Error::not_found("no such resource in the book"));
        }
        match &self.source {
            Some(source) => Ok((href, source)),
            None if matches!(self.format, Some(Format::Epub | Format::Webpub)) => Err(Error::new(
                ErrorKind::Unsupported,
                "the book does not keep its file: open it by a path",
            )),
            None => Err(Error::not_found("no such resource in the book")),
        }
    }
}

#[cfg(all(test, feature = "epub"))]
mod tests;
