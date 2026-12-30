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
#[cfg(test)]
mod navigation_tests;
#[cfg(feature = "epub")]
mod opf;
#[cfg(all(test, feature = "epub"))]
mod package_tests;
#[cfg(feature = "pdf")]
mod pdf;
#[cfg(test)]
pub(crate) mod tests;

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;

use crate::book::{cap_contents, cap_metadata, Warnings};
use crate::book::{Book, Cover, Metadata, PageProgressionDirection, PublicationRendition};
use crate::book::{BookWarning, Error, OpenOptions, Result};
use crate::book::{BookWarningKind, GuideEntry, TocEntry};
use crate::formats::{Format, NO_TITLE};
use crate::image::{image_dimensions, svg_dimensions};
use crate::ErrorKind;
use crate::WritingMode;

/// The version of the shape of [`BookInfo`] and of the types that are only
/// used inside it (such as [`Cover`](crate::book::Cover) and
/// [`BookNavigation`]), when they are written with the `serde` feature. It is
/// raised when the meaning or the shape of a field that is already there
/// changes, not when a field is added. Those types can be read back on their
/// own too, under the same number. A warning read on its own, outside a
/// [`BookInfo`], is an error when its kind is not known to the reading
/// version.
///
/// ```
/// use hayate_kumihan::{BookInfo, BOOK_INFO_FORMAT};
/// # fn keep(info: &BookInfo) {
/// # #[cfg(feature = "serde")] {
/// let saved = serde_json::json!({ "format": BOOK_INFO_FORMAT, "info": info });
/// let read: BookInfo = serde_json::from_value(saved["info"].clone()).unwrap();
/// # let _ = read;
/// # }
/// # let _ = (info, BOOK_INFO_FORMAT);
/// # }
/// ```
pub const BOOK_INFO_FORMAT: u32 = 1;

/// What keeps parts of a book from being read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "kebab-case")
)]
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
///
/// With the `serde` feature the facts can be written and read back, to keep
/// them for a list of books. Keep [`BOOK_INFO_FORMAT`] next to them, and write
/// them in a self-describing format; this is tested with JSON. Reading back
/// checks how many entries each list has, not how long its strings are. The
/// bytes of the cover are not written: what is read back has the place, kind
/// and size of the cover and no picture, so keep the thumbnail you made beside
/// it. The key `encrypted` of the cover says that the image is encrypted, so
/// that there is no picture to read.
///
/// What an older version wrote is read by a newer one. A field that a later
/// version adds is read as its default when it is missing, and the fields of
/// 0.2.0 stay. In the other direction, a warning of a kind that the reading
/// version does not know is left out, and
/// [`has_all_warnings`](BookInfo::has_all_warnings) then says false; another
/// name it does not know, such as a new [`Format`](crate::Format) or
/// [`Protection`], is an error. A later version may also raise the limit of a
/// list, so that what it writes has more entries than this version reads. When
/// the facts cannot be read, read them again from the file with [`open_info`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(from = "crate::serde_shapes::BookInfoShape")
)]
pub struct BookInfo {
    pub(crate) format: Option<Format>,
    pub(crate) title: String,
    pub(crate) metadata: Metadata,
    pub(crate) cover: Option<Cover>,
    pub(crate) writing_mode: Option<WritingMode>,
    pub(crate) page_progression: Option<PageProgressionDirection>,
    pub(crate) fixed_layout: Option<bool>,
    pub(crate) chapter_count: Option<usize>,
    pub(crate) protection: Protection,
    pub(crate) renditions: Vec<PublicationRendition>,
    pub(crate) warnings: Vec<BookWarning>,
    /// 表紙を読んだか。`warnings` が本を開いたときと同じか。
    #[cfg_attr(feature = "serde", serde(rename = "cover_known"))]
    pub(crate) cover_read: bool,
    pub(crate) all_warnings: bool,
    // 目次を読まない一覧の書誌が大きくならないように Box に入れる。
    pub(crate) navigation: Option<Box<BookNavigation>>,
}

/// The contents of a book: what [`open_info`] gives besides the facts when
/// [`OpenOptions::with_navigation`] asks for it.
///
/// It is what the opened book says, with one difference. To find the position an
/// entry leads to, open the book and ask
/// [`Book::toc_position`](crate::Book::toc_position) about the entry of the
/// opened book's [`toc`](crate::Book::toc): the opened book of a KF8 file (most
/// AZW3 books) also looks each label up in the text of its chapter, and the
/// entries read in part do not carry what that found, so they lead to the start
/// of the chapter.
///
/// | Format | Read for the contents |
/// |---|---|
/// | EPUB | the navigation document or NCX |
/// | Comic zip | nothing (a comic has no contents) |
/// | PDF | the page tree and the outline, not the content of any page |
/// | KF8 | the indexes of the contents and of the chapters, not the text |
/// | KFX | the reading order, the sections, the storylines and the contents, not the text |
/// | MOBI6 and every other format | the whole book |
///
/// The chapters of a MOBI6 book end at marks in its text, so it is read whole,
/// as is a PDF, a KF8 book or a KFX book that cannot be read in part: parts it
/// needs are compressed where that is not taken, not laid out as expected, or,
/// for some of the size limits of a partial reading, too large (of a KFX book:
/// its metadata, without which it has no title).
///
/// A PDF or a KF8 book whose parts would take too much memory once read (for
/// example very large objects, or more labels than a partial reading takes) is
/// not opened for that: it comes with no contents and the warning
/// [`BookWarningKind::LimitReached`](crate::BookWarningKind::LimitReached) with
/// [`Limit::InfoBytes`](crate::Limit::InfoBytes). Asked for without the
/// contents, such a PDF comes with the same warning, and without a number of
/// chapters when that could not be told. The entries of a table of contents past
/// the cap on the length of the titles are left out, with
/// [`Limit::TocEntries`](crate::Limit::TocEntries).
///
/// A KFX book over a size limit of a partial reading (for example a storyline
/// of more than 1 MiB) is not opened in full either. It comes with the same
/// warning, asked for with or without the contents. What could not be told is
/// left unknown: the contents, the number of chapters, the cover
/// ([`BookInfo::is_cover_known`] is `false`), whether it has a fixed layout or
/// the direction of its pages.
///
/// A book read in part can give its contents although text that was not read is
/// broken and opening it fails. Its warnings are not collected (see
/// [`BookInfo::has_all_warnings`]). In a file made to say different things in
/// different places, the contents read in part may differ from those of the
/// opened book.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BookNavigation {
    #[cfg_attr(
        feature = "serde",
        serde(
            deserialize_with = "crate::serde_shapes::at_most::<_, _, { crate::book::MAX_TOC_ENTRIES }>"
        )
    )]
    pub(crate) toc: Vec<TocEntry>,
    #[cfg_attr(
        feature = "serde",
        serde(
            deserialize_with = "crate::serde_shapes::at_most::<_, _, { crate::book::MAX_TOC_ENTRIES }>"
        )
    )]
    pub(crate) landmarks: Vec<TocEntry>,
    #[cfg_attr(
        feature = "serde",
        serde(
            deserialize_with = "crate::serde_shapes::at_most::<_, _, { crate::book::MAX_TOC_ENTRIES }>"
        )
    )]
    pub(crate) page_list: Vec<TocEntry>,
    #[cfg_attr(
        feature = "serde",
        serde(
            deserialize_with = "crate::serde_shapes::at_most::<_, _, { crate::book::MAX_TOC_ENTRIES }>"
        )
    )]
    pub(crate) guide: Vec<GuideEntry>,
    #[cfg_attr(
        feature = "serde",
        serde(
            deserialize_with = "crate::serde_shapes::at_most::<_, _, { crate::book::MAX_CHAPTERS }>"
        )
    )]
    pub(crate) chapters: Vec<ChapterInfo>,
}

impl BookNavigation {
    /// The table of contents, in document order.
    pub fn toc(&self) -> &[TocEntry] {
        &self.toc
    }

    /// The landmarks of an EPUB 3 navigation document.
    pub fn landmarks(&self) -> &[TocEntry] {
        &self.landmarks
    }

    /// The page list: the pages of the printed edition.
    pub fn page_list(&self) -> &[TocEntry] {
        &self.page_list
    }

    /// The references of an EPUB 2 `guide`.
    pub fn guide(&self) -> &[GuideEntry] {
        &self.guide
    }

    /// The chapters in reading order. Of a comic these are its pages.
    pub fn chapters(&self) -> &[ChapterInfo] {
        &self.chapters
    }

    fn of_book(book: &Book) -> Self {
        let chapters = if matches!(book.format, Some(Format::Cbz | Format::Cb7 | Format::Cbt)) {
            book.fixed_layout_pages()
                .iter()
                .map(|page| ChapterInfo {
                    href: page.href.clone(),
                    linear: page.linear,
                    spine_index: page.spine_index,
                    idref: page.idref.clone(),
                })
                .collect()
        } else {
            book.chapters()
                .map(|chapter| ChapterInfo {
                    href: chapter.href().to_string(),
                    linear: chapter.linear(),
                    spine_index: chapter.spine_index(),
                    idref: chapter.idref().map(str::to_string),
                })
                .collect()
        };
        Self {
            toc: book.toc().to_vec(),
            landmarks: book.landmarks().to_vec(),
            page_list: book.page_list().to_vec(),
            guide: book.guide().to_vec(),
            chapters,
        }
    }
}

/// One chapter of a [`BookNavigation`], without its text.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ChapterInfo {
    pub(crate) href: String,
    pub(crate) linear: bool,
    pub(crate) spine_index: usize,
    pub(crate) idref: Option<String>,
}

impl ChapterInfo {
    /// Archive path of the chapter document, or of the page of a comic.
    pub fn href(&self) -> &str {
        &self.href
    }

    /// Whether the chapter is in the main reading flow.
    pub fn linear(&self) -> bool {
        self.linear
    }

    /// Zero-based position in the spine once `itemref`s that name no manifest
    /// item are left out, as `Chapter::spine_index` of the opened book. Comics
    /// number their pages in order.
    pub fn spine_index(&self) -> usize {
        self.spine_index
    }

    /// Manifest id from the spine `itemref`, when there is one.
    pub fn idref(&self) -> Option<&str> {
        self.idref.as_deref()
    }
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

    /// The cover, when the book declares one and holds it. It carries the
    /// image bytes when the image is within the cover limit (16 MiB).
    pub fn cover(&self) -> Option<&Cover> {
        self.cover.as_ref()
    }

    /// Whether [`BookInfo::cover`] says what the book has: `true` when it gives
    /// a cover, or when a `None` means the book has none. It is `false` when the
    /// cover was not looked for, as for a PDF read by [`open_info`], or could
    /// not be read, because the book is protected or, of a KFX book, its parts
    /// are over a size limit of a partial reading: open the book to know.
    pub fn is_cover_known(&self) -> bool {
        self.cover.is_some() || self.cover_read
    }

    /// Whether [`BookInfo::warnings`] is what [`Book::warnings`] would say.
    /// The facts read without opening a book say `false`, although
    /// [`BookInfo::warnings`] may then hold some of them: open the book to
    /// know.
    pub fn has_all_warnings(&self) -> bool {
        self.all_warnings
    }

    /// The writing direction of the book, when it is known.
    ///
    /// [`Book::info`] always knows it. [`open_info`] does not read the
    /// stylesheets of an EPUB, so it says `Some(Vertical)` when the package
    /// document says so and `None` otherwise, never `Some(Horizontal)`: open
    /// the book to know. A `Some` is what opening the book would say. Of a
    /// MOBI or AZW3 book it says `Some(Vertical)` when the header says so and
    /// `None` otherwise, in the same way.
    pub fn writing_mode(&self) -> Option<WritingMode> {
        self.writing_mode
    }

    /// Which way the pages are turned, when it is known: what
    /// `Book::page_progression` holds once the book is open. A vertical book
    /// that declares no direction may say left to right here;
    /// [`Book::effective_page_progression`] gives the way its pages are turned.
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
    /// `None` for a protected book when what can be read does not say, and
    /// from [`open_info`] for a PDF that is not opened in full: a PDF is fixed
    /// layout only when every page is nothing but an image, which takes the
    /// content of every page to tell. It is also `None` for a KFX book whose
    /// parts that would say are over a size limit of a partial reading.
    /// [`Book::info`] always knows it, and a
    /// `Some` is what opening the book would say.
    pub fn is_fixed_layout(&self) -> Option<bool> {
        self.fixed_layout
    }

    /// The number of chapters of the book: the documents of the reading order
    /// of an EPUB, which in a fixed-layout one are its pages, and the pages of
    /// a comic. `None` for a protected book, from [`open_info`] for a MOBI,
    /// AZW3 or KFX book that is read in part without its contents, and for a
    /// book whose chapters are over a size limit of a partial reading.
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
    /// come with what that reading met, such as the limits of its lists, unless
    /// its format had to be opened in full. So an empty list does not mean that
    /// opening the book gives no warning.
    ///
    /// The warnings of the limits of the lists that both ways give come in the
    /// same order. Opening a book can give others among them, and one that gives
    /// more than 256 keeps only the first.
    pub fn warnings(&self) -> &[BookWarning] {
        &self.warnings
    }

    /// The contents, when [`OpenOptions::with_navigation`] asked for them.
    ///
    /// `None` when they were not asked for, for a protected book (see
    /// [`BookInfo::protection`]) and when the text that holds them could not be
    /// read (see [`BookInfo::warnings`]). [`Book::info`] gives `None`: the
    /// book itself has its contents.
    pub fn navigation(&self) -> Option<&BookNavigation> {
        self.navigation.as_deref()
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
            cover_read: true,
            all_warnings: true,
            navigation: None,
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
            cover_read: false,
            all_warnings: false,
            navigation: None,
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
    let info = capped(info);
    let over = info
        .chapter_count
        .zip(options.max_chapters)
        .is_some_and(|(count, max)| count > max);
    if over {
        return Err(Error::limit_exceeded("chapter count"));
    }
    Ok(info)
}

/// 本を開かずに読んだ書誌の並びを、開いた本と同じ上限までにして、同じ知らせを足す。開いた本から
/// 作った書誌は切る物が無い。
fn capped(mut info: BookInfo) -> BookInfo {
    let mut warnings = Warnings(std::mem::take(&mut info.warnings));
    if cap_metadata(&mut info.metadata, &mut info.renditions) {
        warnings.push(
            BookWarningKind::LimitReached(crate::Limit::MetadataEntries),
            None,
        );
    }
    if let Some(navigation) = &mut info.navigation {
        if cap_contents(
            &mut navigation.toc,
            &mut navigation.landmarks,
            &mut navigation.page_list,
            &mut navigation.guide,
        ) {
            warnings.push(
                BookWarningKind::LimitReached(crate::Limit::TocEntries),
                None,
            );
        }
    }
    info.warnings = warnings.0;
    info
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
    crate::book::read_sized(entry.take(cap + 1), size as usize, cap)
}

/// The bibliographic facts of the book at `path`, without opening it where the
/// format allows: an EPUB, a comic zip, a MOBI or AZW3 file, a KFX file and a
/// PDF are read in part, every other format is opened in full, as is a KFX book
/// or a PDF whose facts cannot be found from its index (a KFX zip among them).
/// The format is chosen as by [`crate::open`].
///
/// Of a PDF the content of no page is read, so there is no cover and whether it
/// is fixed layout is not said, also when the contents are asked for, unless
/// the file had to be read whole.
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

/// The facts of a package document (OPF) that stands on its own, such as the
/// `metadata.opf` calibre writes beside a book. Only `bytes` are read: no file
/// the document names is opened.
///
/// The title and the metadata are read as for an EPUB. The cover is the
/// manifest item an EPUB would take, or else the `reference` of type `cover`
/// in the guide. Its [`href`](crate::Cover::href) is a path from the folder of
/// the document, with `/` between the names, and it has no bytes and no size.
/// A cover that points outside that folder, or is not a path, is left out with
/// a warning. [`BookInfo::format`] is `None`, and so is everything only the
/// book itself can say, such as the number of chapters.
/// [`BookInfo::protection`] is [`Protection::Unprotected`], because a package
/// document alone cannot say whether the book is encrypted.
///
/// The errors are those of a package document inside an EPUB, and
/// [`ErrorKind::Unsupported`](crate::ErrorKind::Unsupported) without the
/// `epub` feature.
pub fn opf_info(bytes: &[u8]) -> Result<BookInfo> {
    #[cfg(feature = "epub")]
    {
        crate::book::guard(|| opf::read(bytes).map(capped))
    }
    #[cfg(not(feature = "epub"))]
    {
        let _ = bytes;
        Err(crate::book::Error::unsupported(
            "OPF without the epub feature",
        ))
    }
}

#[allow(unused_variables)] // どの feature も無効だと、ファイルを開く枝が無い
pub(crate) fn info_of_path(path: &Path, options: &OpenOptions) -> Result<BookInfo> {
    crate::cancel::scope(options.cancel_token.as_ref(), || {
        within_limits(read_path(path, options)?, options)
    })
}

fn read_path(path: &Path, options: &OpenOptions) -> Result<BookInfo> {
    read_path_from(path, options, &|| std::fs::File::open(path))
}

/// [`read_path`] の中身。本を開かずに読む道は `source` が開く物を読む。
#[allow(unused_variables, clippy::only_used_in_recursion)] // feature が無いと、開く枝が無い
pub(crate) fn read_path_from<R: Read + Seek>(
    path: &Path,
    options: &OpenOptions,
    source: &dyn Fn() -> std::io::Result<R>,
) -> Result<BookInfo> {
    let limits = Limits::of(options);
    let format = Format::from_path(path)?;
    let file = || -> Result<crate::cancel::Stoppable<std::io::BufReader<std::fs::File>>> {
        Ok(crate::cancel::Stoppable(std::io::BufReader::new(
            std::fs::File::open(path)?,
        )))
    };
    // 一部読みは読めない所を壊れた所と同じに扱うので、読み込みの失敗は見張って返す。
    #[cfg(feature = "pdf")]
    if options.navigation && format == Format::Pdf {
        let password = options.password.as_deref();
        let found = crate::cancel::watched_unbuffered(source()?, |file| {
            Ok(pdf::in_part(file, path, password, true))
        })?;
        if let Some(info) = found {
            return Ok(info);
        }
        crate::cancel::check()?;
    }
    #[cfg(feature = "mobi")]
    if options.navigation && format == Format::Mobi {
        // 壊れた本の失敗は、全部開く道が同じように失敗して伝える。
        let found = crate::cancel::watched(source()?, |file| {
            Ok(mobi::read(file, path, limits, true).ok())
        })?;
        if let Some(info) = found {
            // 目次が大きすぎる本は、開いても大きいので、開かずに警告を添えて答える。
            if info.navigation.is_some() || !info.warnings.is_empty() {
                return Ok(info);
            }
        }
        crate::cancel::check()?;
    }
    #[cfg(feature = "kfx")]
    if options.navigation && format == Format::Kfx {
        let found = crate::cancel::watched(source()?, |file| {
            Ok(kfx::read(file, path, limits, true).ok().flatten())
        })?;
        if let Some(info) = found {
            return Ok(info);
        }
        crate::cancel::check()?;
    }
    if options.navigation && opens_for_contents(format) {
        let (plain, whole) = split_for_contents(options);
        return opened_for_contents(whole.open(path), format, path, limits, || {
            read_path_from(path, &plain, source)
        });
    }
    match format {
        #[cfg(feature = "epub")]
        Format::Epub => epub::read(file()?, limits, options),
        #[cfg(feature = "comic")]
        Format::Cbz => comic::read(file()?, path, limits, options.navigation),
        #[cfg(feature = "mobi")]
        Format::Mobi => {
            crate::cancel::watched(source()?, |file| mobi::read(file, path, limits, false))
        }
        #[cfg(feature = "kfx")]
        Format::Kfx => {
            match crate::cancel::watched(source()?, |file| kfx::read(file, path, limits, false))? {
                Some(info) => Ok(info),
                None => full(options.open(path), format, path, limits, options.navigation),
            }
        }
        #[cfg(feature = "pdf")]
        Format::Pdf => match pdf::read_file(source()?, path, options.password.as_deref())? {
            Some(info) => Ok(info),
            None => full(options.open(path), format, path, limits, options.navigation),
        },
        #[cfg(feature = "aozora")]
        Format::Zip => match zip_fast(&mut file()?, path, options)? {
            Some(info) => Ok(info),
            None => full(options.open(path), format, path, limits, options.navigation),
        },
        _ => full(options.open(path), format, path, limits, options.navigation),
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
            within_limits(read_from(&mut { reader }, format, options)?, options)
        })
    })
}

fn read_from<R: Read + Seek>(
    reader: &mut R,
    format: Format,
    options: &OpenOptions,
) -> Result<BookInfo> {
    let limits = Limits::of(options);
    let no_title = Path::new(NO_TITLE);
    #[cfg(feature = "pdf")]
    if options.navigation && format == Format::Pdf {
        let password = options.password.as_deref();
        if let Some(info) = pdf::in_part(&mut *reader, Path::new(""), password, true) {
            return Ok(info);
        }
        crate::cancel::check()?;
    }
    #[cfg(feature = "mobi")]
    if options.navigation && format == Format::Mobi {
        if let Ok(info) = mobi::read(&mut *reader, no_title, limits, true) {
            // 目次が大きすぎる本は、開いても大きいので、開かずに警告を添えて答える。
            if info.navigation.is_some() || !info.warnings.is_empty() {
                return Ok(info);
            }
        }
        crate::cancel::check()?;
    }
    #[cfg(feature = "kfx")]
    if options.navigation && format == Format::Kfx {
        if let Ok(Some(info)) = kfx::read(&mut *reader, no_title, limits, true) {
            return Ok(info);
        }
        crate::cancel::check()?;
    }
    if options.navigation && opens_for_contents(format) {
        let (plain, whole) = split_for_contents(options);
        let opened = read_to_cap(reader, format).and_then(|bytes| whole.open_bytes(&bytes, format));
        return opened_for_contents(opened, format, no_title, limits, || {
            read_from(reader, format, &plain)
        });
    }
    match format {
        #[cfg(feature = "epub")]
        Format::Epub => epub::read(reader, limits, options),
        #[cfg(feature = "comic")]
        Format::Cbz => comic::read(reader, no_title, limits, options.navigation),
        #[cfg(feature = "mobi")]
        Format::Mobi => mobi::read(reader, no_title, limits, false),
        _ => {
            #[cfg(feature = "kfx")]
            if format == Format::Kfx {
                if let Some(info) = kfx::read(&mut *reader, no_title, limits, false)? {
                    return Ok(info);
                }
            }
            #[cfg(feature = "pdf")]
            if format == Format::Pdf {
                // A book held in memory has no file name to go by.
                let password = options.password.as_deref();
                if let Some(info) = pdf::in_part(&mut *reader, Path::new(""), password, false) {
                    return Ok(info);
                }
            }
            #[cfg(feature = "aozora")]
            if format == Format::Zip {
                if let Some(info) = zip_fast(&mut *reader, no_title, options)? {
                    return Ok(info);
                }
            }
            // A format that is not built is refused before anything is read.
            if !is_built(format) {
                return full(
                    options.open_bytes(&[], format),
                    format,
                    no_title,
                    limits,
                    false,
                );
            }
            let bytes = read_to_cap(reader, format)?;
            #[cfg(feature = "pdf")]
            if format == Format::Pdf {
                // A book held in memory has no file name to go by.
                let password = options.password.as_deref();
                if let Some(info) = pdf::read(&bytes, Path::new(""), password) {
                    return Ok(info);
                }
            }
            full(
                options.open_bytes(&bytes, format),
                format,
                no_title,
                limits,
                options.navigation,
            )
        }
    }
}

/// 本を開くために持つ全部のバイト。形式ごとのファイルの上限まで読む。
fn read_to_cap<R: Read + Seek>(reader: &mut R, format: Format) -> Result<Vec<u8>> {
    let cap = reader_cap(format);
    reader.seek(SeekFrom::Start(0))?;
    let mut bytes = Vec::new();
    reader.take(cap + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > cap {
        return Err(Error::limit_exceeded("file size"));
    }
    Ok(bytes)
}

/// MOBI・KFX・PDF の目次は本文の側にあるので、本を開いて読む。
/// 本文が読めないときも、部分の読みで分かる書誌は返す。
fn opened_for_contents(
    opened: Result<Book>,
    format: Format,
    path: &Path,
    limits: Limits,
    in_part: impl FnOnce() -> Result<BookInfo>,
) -> Result<BookInfo> {
    match opened {
        Err(error) if !matches!(error.kind(), ErrorKind::Cancelled | ErrorKind::Io) => {
            let mut info = in_part()?;
            if info.protection == Protection::Unprotected {
                info.warnings.push(BookWarning {
                    kind: BookWarningKind::TocUnreadable,
                    href: None,
                });
            }
            Ok(info)
        }
        opened => full(opened, format, path, limits, true),
    }
}

/// 書誌は部分の読みで分かるが、目次には本を開く必要がある形式か。
fn opens_for_contents(format: Format) -> bool {
    matches!(format, Format::Mobi | Format::Kfx | Format::Pdf) && is_built(format)
}

/// 書誌だけを読むときの指定と、目次のためだけに本を開くときの指定。
/// 後者ではページの上の字の位置は要らない。
fn split_for_contents(options: &OpenOptions) -> (OpenOptions, OpenOptions) {
    (
        options.clone().with_navigation(false),
        options.clone().with_page_text_positions(false),
    )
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
        ArchiveKind::Zip(ZipKind::Comic) => {
            Some(comic::read(reader, path, limits, options.navigation)?)
        }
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
fn full(
    opened: Result<Book>,
    format: Format,
    path: &Path,
    limits: Limits,
    navigation: bool,
) -> Result<BookInfo> {
    match opened {
        Ok(book) => {
            let mut info = BookInfo::of_book_with(&book, limits);
            if navigation && info.protection == Protection::Unprotected {
                info.navigation = Some(Box::new(BookNavigation::of_book(&book)));
            }
            Ok(info)
        }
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
