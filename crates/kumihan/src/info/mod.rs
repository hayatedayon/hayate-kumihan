//! The bibliographic facts of a book, read without opening it: the title, the
//! metadata, the cover and the like, for a list of many books.
//!
//! EPUB and comic zips are read from their central directory and the few
//! entries that hold those facts, MOBI and AZW3 from their header records and
//! cover, KFX from the index of its container, its metadata and cover. Every
//! other format is opened in full.
//!
//! This module reads books; it must not depend on how they are laid out
//! (`layout`, `session` and `fonts`). A test checks that.

#[cfg(feature = "comic")]
mod comic;
#[cfg(feature = "epub")]
mod epub;
#[cfg(feature = "kfx")]
mod kfx;
#[cfg(feature = "mobi")]
mod mobi;
#[cfg(feature = "pdf")]
mod pdf;
#[cfg(test)]
pub(crate) mod tests;

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;

use crate::book::{Book, Cover, Metadata, PageProgressionDirection, PublicationRendition};
use crate::book::{BookWarning, Error, OpenOptions, Result};
use crate::formats::{Format, NO_TITLE};
use crate::image::{image_dimensions, svg_dimensions};
use crate::WritingMode;

/// What keeps parts of a book from being read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Protection {
    /// Nothing: the book can be opened.
    #[default]
    Unprotected,
    /// The content is encrypted by a digital rights system.
    Drm,
    /// The content is encrypted and opens with a password. Only a PDF takes one,
    /// by [`OpenOptions::password`](crate::OpenOptions::password): a comic
    /// archive that needs one cannot be opened.
    PasswordRequired,
}

/// The bibliographic facts of a book: what a list of books shows.
///
/// [`open_info`] reads them without opening the book, and [`Book::info`] gives
/// the facts of a book that is open. The two agree field by field where both
/// know, but `==` between them does not hold in general: [`open_info`] leaves
/// some things unknown (see [`BookInfo::writing_mode`]).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct BookInfo {
    format: Option<Format>,
    title: String,
    metadata: Metadata,
    cover: Option<Cover>,
    writing_mode: Option<WritingMode>,
    page_progression: Option<PageProgressionDirection>,
    fixed_layout: Option<bool>,
    chapter_count: Option<usize>,
    protection: Protection,
    renditions: Vec<PublicationRendition>,
    warnings: Vec<BookWarning>,
}

impl BookInfo {
    /// The format of the content: a `.zip` that holds an EPUB says
    /// [`Format::Epub`]. `None` for the book of a [`Book`] built by hand.
    pub fn format(&self) -> Option<Format> {
        self.format
    }

    /// Title of the book. A protected book whose own title cannot be read goes
    /// by its file name, or by the title of a book held in memory that has none.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The metadata the book declares.
    pub fn metadata(&self) -> &Metadata {
        &self.metadata
    }

    /// The cover, when the book declares one. It carries the image bytes when
    /// the image is within the cover limit (16 MiB).
    pub fn cover(&self) -> Option<&Cover> {
        self.cover.as_ref()
    }

    /// The writing direction of the book, when it is known.
    ///
    /// [`Book::info`] always knows it. [`open_info`] does not read the
    /// stylesheets of an EPUB, so it says `Some(Vertical)` when the package
    /// document says so and `None` otherwise, never `Some(Horizontal)`: open
    /// the book to know. A `Some` is what opening the book would say. Of a
    /// MOBI or AZW3 book it says `None`.
    pub fn writing_mode(&self) -> Option<WritingMode> {
        self.writing_mode
    }

    /// Which way the pages are turned, when it is known: what
    /// `Book::page_progression` holds once the book is open. A vertical book
    /// that declares no direction may say left to right here;
    /// [`crate::effective_page_progression`] gives the way its pages are turned.
    ///
    /// [`Book::info`] always knows it. [`open_info`] says `None` where what it
    /// reads does not give the direction: an EPUB whose package document has no
    /// `page-progression-direction`, a MOBI or AZW3 book whose header has none,
    /// and a protected book whose direction cannot be read. A `Some` is what
    /// opening the book would say.
    pub fn page_progression(&self) -> Option<PageProgressionDirection> {
        self.page_progression
    }

    /// Whether the book is fixed layout: pages that are not typeset anew.
    ///
    /// `None` for a protected book when what can be read does not say.
    /// [`Book::info`] always knows it, and a `Some` is what opening the book
    /// would say.
    pub fn is_fixed_layout(&self) -> Option<bool> {
        self.fixed_layout
    }

    /// The number of chapters of the book: the documents of the reading order
    /// of an EPUB, which in a fixed-layout one are its pages, and the pages of
    /// a comic. `None` for a protected book, and from [`open_info`] for a
    /// MOBI, AZW3 or KFX book that is read in part.
    pub fn chapter_count(&self) -> Option<usize> {
        self.chapter_count
    }

    /// What keeps parts of the book from being read.
    pub fn protection(&self) -> Protection {
        self.protection
    }

    /// The renditions of the book; the facts here are those of the selected one.
    pub fn renditions(&self) -> &[PublicationRendition] {
        &self.renditions
    }

    /// What opening the book left out or could not read: for an open book, what
    /// [`Book::warnings`] says. The facts read without opening a book
    /// come with none, unless its format had to be opened in full. So an empty
    /// list does not mean that opening the book gives no warning.
    pub fn warnings(&self) -> &[BookWarning] {
        &self.warnings
    }

    /// The facts of an open book, from its fields.
    pub(crate) fn of_book(book: &Book) -> Self {
        Self::of_book_with(book, Limits::default())
    }

    fn of_book_with(book: &Book, limits: Limits) -> Self {
        let cover = book.cover.as_ref().map(|declared| {
            let mut cover = Cover::new(declared.href(), declared.media_type());
            cover.encrypted = declared.encrypted;
            if let Some(bytes) = book.image(declared.href()).filter(|_| !declared.encrypted) {
                if bytes.len() as u64 <= limits.max_cover_bytes {
                    attach(&mut cover, bytes);
                }
            }
            cover
        });
        let comic = matches!(book.format, Some(Format::Cbz | Format::Cb7 | Format::Cbt));
        let count = if comic {
            book.fixed_layout_pages.len()
        } else {
            book.chapters.len()
        };
        Self {
            format: book.format,
            title: book.title.clone(),
            metadata: book.metadata.clone(),
            cover,
            writing_mode: Some(if book.vertical {
                WritingMode::Vertical
            } else {
                WritingMode::Horizontal
            }),
            page_progression: Some(book.page_progression),
            fixed_layout: Some(book.fixed_layout),
            chapter_count: (book.protection == Protection::Unprotected).then_some(count),
            protection: book.protection,
            renditions: book.renditions.clone(),
            warnings: book.warnings.clone(),
        }
    }

    /// A book that cannot be opened because it is protected: its name, format
    /// and protection are all that is known.
    fn closed(format: Format, title: String, protection: Protection) -> Self {
        Self {
            format: Some(format),
            title,
            metadata: Metadata::default(),
            cover: None,
            writing_mode: None,
            page_progression: None,
            fixed_layout: None,
            chapter_count: None,
            protection,
            renditions: Vec::new(),
            warnings: Vec::new(),
        }
    }
}

/// Limits of the reading of bibliographic facts.
#[derive(Debug, Clone, Copy)]
struct Limits {
    /// The largest cover image that is read; 0 reads none.
    max_cover_bytes: u64,
}

impl Limits {
    fn of(options: &OpenOptions) -> Self {
        let fixed = Self::default().max_cover_bytes;
        Self {
            max_cover_bytes: options.max_cover_bytes.map_or(fixed, |max| max.min(fixed)),
        }
    }
}

/// The facts, when the book they describe is within the limits that can be told
/// from them.
fn within_limits(info: BookInfo, options: &OpenOptions) -> Result<BookInfo> {
    let over = info
        .chapter_count
        .zip(options.max_chapters)
        .is_some_and(|(count, max)| count > max);
    if over {
        return Err(Error::limit_exceeded("chapter count"));
    }
    Ok(info)
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_cover_bytes: 16 * 1024 * 1024,
        }
    }
}

/// Put the image of `cover` in it, with its size.
fn attach(cover: &mut Cover, bytes: Arc<[u8]>) {
    if let Some((width, height)) = image_dimensions(&bytes).or_else(|| svg_dimensions(&bytes)) {
        cover.width = Some(width);
        cover.height = Some(height);
    }
    cover.bytes = Some(bytes);
}

/// The entry `name` of a zip, when it is within the cover limit.
#[cfg(any(feature = "epub", feature = "comic"))]
fn read_cover<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    name: &str,
    limits: Limits,
) -> Option<Arc<[u8]>> {
    let cap = limits.max_cover_bytes;
    if cap == 0 {
        return None;
    }
    let entry = zip.by_name(name).ok()?;
    let size = entry.size();
    if size > cap {
        return None;
    }
    read_sized(entry.take(cap + 1), size as usize, cap)
}

#[cfg(any(feature = "epub", feature = "comic"))]
/// `source` の全部を、長さが `size` と分かっているものとして読む。そのとおりなら、確保は 1 回で
/// 写しを作らない。`size` が違っていたら読めた長さで返し、`cap` を超えれば `None`。
fn read_sized(mut source: impl Read, size: usize, cap: u64) -> Option<Arc<[u8]>> {
    let mut bytes: Arc<[u8]> = std::iter::repeat_n(0, size).collect();
    let buffer = Arc::get_mut(&mut bytes)?;
    let mut read = 0;
    while read < size {
        match source.read(&mut buffer[read..]) {
            Ok(0) => break,
            Ok(n) => read += n,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
    let mut rest = Vec::new();
    source.read_to_end(&mut rest).ok()?;
    if read == size && rest.is_empty() {
        return Some(bytes);
    }
    let mut all = bytes[..read].to_vec();
    all.append(&mut rest);
    (all.len() as u64 <= cap).then(|| all.into())
}

/// The bibliographic facts of the book at `path`, without opening it where the
/// format allows: an EPUB, a comic zip, a MOBI or AZW3 file, a KFX file and a
/// PDF are read in part, every other format is opened in full, as is a KFX book
/// or a PDF whose facts cannot be found from its index (a KFX zip among them).
/// The format is chosen as by [`crate::open`].
///
/// Of a PDF no page is read, so there is no cover and whether it is fixed
/// layout is not said.
///
/// The facts of a format that is opened in full cost what opening the book
/// costs.
///
/// A protected book is not an error: [`BookInfo::protection`] says so. An
/// EPUB whose encrypted content is only pictures of a book that is not fixed
/// layout is not seen to be protected: that would take reading the chapters. A broken
/// book, an unknown format and a format whose feature is off are the errors
/// that [`crate::open`] would give. A book read in part can give facts although
/// text that was not read is broken and [`crate::open`] fails. The page count of
/// a PDF read in part is the one its page tree states, which a broken file can
/// state wrongly.
pub fn open_info(path: impl AsRef<Path>) -> Result<BookInfo> {
    OpenOptions::default().open_info(path)
}

/// [`open_info`] for a book that can be read and sought, of the given format.
/// The book is read from its beginning, wherever the reader is. The title of a
/// book that has none is that of [`crate::open_bytes`].
pub fn open_info_reader<R: Read + Seek>(reader: R, format: Format) -> Result<BookInfo> {
    OpenOptions::default().open_info_reader(reader, format)
}

#[allow(unused_variables)] // どの feature も無効だと、ファイルを開く枝が無い
pub(crate) fn info_of_path(path: &Path, options: &OpenOptions) -> Result<BookInfo> {
    crate::cancel::scope(options.cancel_token.as_ref(), || {
        within_limits(read_path(path, options)?, options)
    })
}

#[allow(unused_variables)]
fn read_path(path: &Path, options: &OpenOptions) -> Result<BookInfo> {
    let limits = Limits::of(options);
    let format = Format::from_path(path)?;
    let file = || -> Result<crate::cancel::Stoppable<std::io::BufReader<std::fs::File>>> {
        Ok(crate::cancel::Stoppable(std::io::BufReader::new(
            std::fs::File::open(path)?,
        )))
    };
    match format {
        #[cfg(feature = "epub")]
        Format::Epub => epub::read(file()?, limits, options),
        #[cfg(feature = "comic")]
        Format::Cbz => comic::read(file()?, path, limits),
        #[cfg(feature = "mobi")]
        Format::Mobi => mobi::read(file()?, path, limits),
        #[cfg(feature = "kfx")]
        Format::Kfx => match kfx::read(file()?, path, limits)? {
            Some(info) => Ok(info),
            None => full(options.open(path), format, path, limits),
        },
        #[cfg(feature = "pdf")]
        Format::Pdf => match pdf::read_file(path, options.password.as_deref())? {
            Some(info) => Ok(info),
            None => full(options.open(path), format, path, limits),
        },
        #[cfg(feature = "aozora")]
        Format::Zip => match zip_fast(&mut file()?, path, options)? {
            Some(info) => Ok(info),
            None => full(options.open(path), format, path, limits),
        },
        _ => full(options.open(path), format, path, limits),
    }
}

pub(crate) fn info_of_reader<R: Read + Seek>(
    reader: R,
    format: Format,
    options: &OpenOptions,
) -> Result<BookInfo> {
    crate::cancel::scope(options.cancel_token.as_ref(), || {
        // A failed read is an error, not facts with parts missing.
        crate::cancel::watched_unbuffered(reader, |reader| {
            within_limits(read_from(reader, format, options)?, options)
        })
    })
}

fn read_from<R: Read + Seek>(
    mut reader: R,
    format: Format,
    options: &OpenOptions,
) -> Result<BookInfo> {
    let limits = Limits::of(options);
    let no_title = Path::new(NO_TITLE);
    match format {
        #[cfg(feature = "epub")]
        Format::Epub => epub::read(reader, limits, options),
        #[cfg(feature = "comic")]
        Format::Cbz => comic::read(reader, no_title, limits),
        #[cfg(feature = "mobi")]
        Format::Mobi => mobi::read(reader, no_title, limits),
        _ => {
            #[cfg(feature = "kfx")]
            if format == Format::Kfx {
                if let Some(info) = kfx::read(&mut reader, no_title, limits)? {
                    return Ok(info);
                }
            }
            #[cfg(feature = "pdf")]
            if format == Format::Pdf {
                // A book held in memory has no file name to go by.
                let password = options.password.as_deref();
                if let Some(info) = pdf::in_part(&mut reader, Path::new(""), password) {
                    return Ok(info);
                }
            }
            #[cfg(feature = "aozora")]
            if format == Format::Zip {
                if let Some(info) = zip_fast(&mut reader, no_title, options)? {
                    return Ok(info);
                }
            }
            // A format that is not built is refused before anything is read.
            if !is_built(format) {
                return full(options.open_bytes(&[], format), format, no_title, limits);
            }
            let cap = reader_cap(format);
            reader.seek(SeekFrom::Start(0))?;
            let mut bytes = Vec::new();
            reader.take(cap + 1).read_to_end(&mut bytes)?;
            #[cfg(feature = "pdf")]
            if format == Format::Pdf && bytes.len() as u64 <= cap {
                // A book held in memory has no file name to go by.
                let password = options.password.as_deref();
                if let Some(info) = pdf::read(&bytes, Path::new(""), password) {
                    return Ok(info);
                }
            }
            if bytes.len() as u64 > cap {
                return Err(Error::limit_exceeded("file size"));
            }
            full(options.open_bytes(&bytes, format), format, no_title, limits)
        }
    }
}

/// The facts of a `.zip` that holds an EPUB or a comic; `None` for the others,
/// which are opened in full.
#[cfg(feature = "aozora")]
fn zip_fast<R: Read + Seek>(
    reader: &mut R,
    path: &Path,
    options: &OpenOptions,
) -> Result<Option<BookInfo>> {
    use crate::formats::{classify_archive, ArchiveKind, ZipKind};
    let limits = Limits::of(options);
    let _ = (path, limits);
    let Ok(mut zip) = zip::ZipArchive::new(&mut *reader) else {
        return Ok(None);
    };
    let kind = classify_archive(&mut zip)?;
    drop(zip);
    reader.seek(SeekFrom::Start(0))?;
    Ok(match kind {
        #[cfg(feature = "epub")]
        ArchiveKind::Epub => Some(epub::read(reader, limits, options)?),
        #[cfg(feature = "comic")]
        ArchiveKind::Zip(ZipKind::Comic) => Some(comic::read(reader, path, limits)?),
        _ => None,
    })
}

/// The most that is read of a book that must be opened in full from a reader:
/// the file limit of its format, from the format's own reader. Formats whose
/// reader has none are bounded at 1 GiB.
pub(crate) fn reader_cap(format: Format) -> u64 {
    const UNBOUNDED: u64 = 1024 * 1024 * 1024;
    match format {
        Format::Aozora
        | Format::Html
        | Format::Markdown
        | Format::Fb2
        | Format::Fbz
        | Format::Rst
        | Format::Org
        | Format::AsciiDoc
        | Format::Tex => crate::formats::MAX_FILE_BYTES,
        #[cfg(feature = "comic")]
        Format::Cbt => crate::comic::MAX_CBT_FILE_BYTES,
        Format::Pdb => crate::formats::MAX_PDB_FILE_BYTES,
        #[cfg(feature = "documents")]
        Format::Rtf | Format::Docx | Format::Odt | Format::Xps => crate::documents::MAX_FILE_BYTES,
        #[cfg(feature = "web")]
        Format::Mhtml | Format::Warc | Format::Webpub => {
            crate::formats::web_archive::MAX_ARCHIVE_FILE_BYTES
        }
        #[cfg(feature = "mobi")]
        Format::Mobi => crate::mobi::MAX_FILE_BYTES,
        #[cfg(feature = "kfx")]
        Format::Kfx => crate::kfx::MAX_FILE_BYTES,
        #[cfg(feature = "pdf")]
        Format::Pdf => crate::pdf::MAX_PDF_BYTES,
        _ => UNBOUNDED,
    }
}

/// Whether this build reads `format`.
pub(crate) fn is_built(format: Format) -> bool {
    match format {
        Format::Epub => cfg!(feature = "epub"),
        Format::Aozora | Format::Zip => cfg!(feature = "aozora"),
        Format::Html | Format::Mhtml | Format::Warc | Format::Webpub => cfg!(feature = "web"),
        Format::Fb2 | Format::Fbz => cfg!(feature = "fb2"),
        Format::Markdown | Format::Rst | Format::Org | Format::AsciiDoc | Format::Tex => {
            cfg!(feature = "markup")
        }
        Format::Mobi | Format::Pdb => cfg!(feature = "mobi"),
        Format::Kfx => cfg!(feature = "kfx"),
        Format::Pdf => cfg!(feature = "pdf"),
        Format::Cbz | Format::Cbt => cfg!(feature = "comic"),
        Format::Cb7 => cfg!(feature = "cb7"),
        Format::Rtf | Format::Docx | Format::Odt | Format::Xps => cfg!(feature = "documents"),
    }
}

/// The facts of a book that was opened in full, or of one that stayed closed
/// because it is protected.
fn full(opened: Result<Book>, format: Format, path: &Path, limits: Limits) -> Result<BookInfo> {
    match opened {
        Ok(book) => Ok(BookInfo::of_book_with(&book, limits)),
        Err(error) => match error.protection() {
            Some(protection) => {
                let title = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                Ok(BookInfo::closed(format, title, protection))
            }
            None => Err(error),
        },
    }
}
