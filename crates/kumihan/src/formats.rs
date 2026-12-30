//! Additional book formats beyond EPUB: single HTML, Markdown,
//! FB2, PalmDOC PDB, and plain ZIP (Aozora text with illustrations, or comic
//! images) using the same ZIP discrimination as Hayate Reader.
//!
//! Everything converts into the same [`Book`] shape (chapters of
//! XHTML), so layout/search/CFI work unchanged.
//! MOBI/AZW3 (a PalmDB container with its own compression and index
//! records) is opened here too.
//!
//! A file is opened with [`crate::open`], and memory with [`crate::open_bytes`];
//! [`crate::OpenOptions`] opens either with options. The format of a file is
//! chosen by [`Format::from_path`].

// Every way to open a book, in one place. The engine registers the embedded
// fonts of a book from any of them when it first lays the book out.
#[cfg(feature = "aozora")]
pub(crate) use crate::aozora::open_aozora;
#[cfg(feature = "aozora")]
pub(crate) use crate::aozora::parse_aozora_text;
use crate::book::{
    Book, BookParts, BookWarningKind, ChapterPart, Error, Metadata, OpenOptions,
    PageProgressionDirection, Result, TocEntry, Warnings,
};
#[cfg(feature = "comic")]
pub(crate) use crate::comic::open_cbt;
#[cfg(feature = "comic")]
pub(crate) use crate::comic::parse_cbt_book;
#[cfg(feature = "documents")]
pub(crate) use crate::documents::{open_docx, open_odt, open_rtf, open_xps};
#[cfg(feature = "epub")]
pub use crate::epub::list_epub_renditions;
#[cfg(feature = "epub")]
pub(crate) use crate::epub::open_epub_bytes;
#[cfg(feature = "kfx")]
pub(crate) use crate::kfx::open_kfx;
#[cfg(feature = "kfx")]
pub(crate) use crate::kfx::parse_kfx_book;
use crate::location::CharOffset;
#[cfg(feature = "mobi")]
pub(crate) use crate::mobi::open_mobi;
#[cfg(feature = "mobi")]
pub(crate) use crate::mobi::parse_mobi_book;
#[cfg(feature = "pdf")]
pub(crate) use crate::pdf::open_pdf;
#[cfg(feature = "pdf")]
pub(crate) use crate::pdf::parse_pdf_book;
pub use crate::text_decode::decode_text_bytes;
#[cfg_attr(not(feature = "full"), allow(dead_code, unused_imports))]
use std::collections::HashMap;
#[cfg_attr(not(feature = "full"), allow(unused_imports))]
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

#[cfg(test)]
use crate::open_bytes;

pub(crate) const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
/// The title of a book held in memory that has none of its own.
pub(crate) const NO_TITLE: &str = "無題";
/// 大きさの上限は、PDB をパスで開くときもメモリの bytes で開くときも同じにする。
#[cfg_attr(not(feature = "full"), allow(dead_code, unused_imports))]
pub(crate) const MAX_PDB_FILE_BYTES: u64 = 128 * 1024 * 1024;
#[cfg_attr(not(feature = "full"), allow(dead_code, unused_imports))]
const MAX_ZIP_ENTRIES: usize = 10_000;
pub(crate) const MAX_IMAGE_BYTES: usize = 64 * 1024 * 1024;
#[cfg_attr(not(feature = "full"), allow(dead_code, unused_imports))]
const MAX_TOTAL_IMAGE_BYTES: usize = 768 * 1024 * 1024;
#[cfg_attr(not(feature = "full"), allow(dead_code, unused_imports))]
const MAX_CHAPTERS: usize = 5_000;

/// 呼び出し側が文字列で渡す本にも、ファイルで開くときと同じ長さの上限を掛ける。
pub(crate) fn check_text_length(text: &str) -> Result<()> {
    if text.len() as u64 > MAX_FILE_BYTES {
        return Err(Error::limit_exceeded("text length"));
    }
    Ok(())
}

/// `path` が単一ファイルのテキストの本（青空文庫のテキスト・HTML・Markdown・FB2）の
/// 拡張子で、大きさが `max_text_bytes`（と `MAX_FILE_BYTES`）を超えていたら、開く前に断る。
/// `open_bytes` が bytes に掛けているのと同じ上限を、パスで開くときにも掛ける。
pub(crate) fn check_text_book_size(path: &Path, max_text_bytes: u64) -> Result<()> {
    let is_text = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .is_some_and(|e| {
            matches!(
                e.as_str(),
                "txt" | "text" | "html" | "htm" | "xhtml" | "md" | "markdown" | "fb2"
            )
        });
    if !is_text {
        return Ok(());
    }
    // 大きさが読めないときは、開く側が同じ失敗を正しい種類で返す。
    match std::fs::metadata(path) {
        Ok(meta) if meta.len() > max_text_bytes.min(MAX_FILE_BYTES) => {
            Err(Error::limit_exceeded("file size"))
        }
        _ => Ok(()),
    }
}

#[cfg_attr(not(feature = "full"), allow(dead_code, unused_imports))]
fn read_capped(path: &Path) -> Result<Vec<u8>> {
    let metadata = std::fs::metadata(path)?;
    if metadata.len() > MAX_FILE_BYTES {
        return Err(Error::limit_exceeded("file size"));
    }
    let bytes = crate::cancel::read_file(path)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(Error::limit_exceeded("file size"));
    }
    Ok(bytes)
}

/// KFX の入れ物の頭の長さ。
pub(crate) const KFX_HEADER_BYTES: usize = 18;
/// KFX のファイルの大きさの上限。
pub(crate) const MAX_KFX_BYTES: u64 = 512 * 1024 * 1024;

/// `CONT` の入れ物の頭。KFX の読み手と [`Format::sniff`] が同じ読み方を使う。
pub(crate) struct KfxHeader {
    pub(crate) version: u16,
    pub(crate) header_len: usize,
    pub(crate) info_offset: usize,
    pub(crate) info_length: usize,
}

impl KfxHeader {
    /// `CONT` で始まり、頭の長さに足りる並びだけを読む。
    pub(crate) fn read(bytes: &[u8]) -> Option<KfxHeader> {
        let head: &[u8; KFX_HEADER_BYTES] = bytes.first_chunk()?;
        if !head.starts_with(b"CONT") {
            return None;
        }
        let le_u32 = |at: usize| {
            u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]) as usize
        };
        Some(KfxHeader {
            version: u16::from_le_bytes([head[4], head[5]]),
            header_len: le_u32(6),
            info_offset: le_u32(10),
            info_length: le_u32(14),
        })
    }

    /// 頭が指す範囲が、大きさ `total` のファイルに収まるか。
    pub(crate) fn fits(&self, total: u64) -> bool {
        self.header_len as u64 <= total
            && (self.info_offset as u64).saturating_add(self.info_length as u64) <= total
    }
}

/// 先頭の並びが、大きさ `total` の KFX の入れ物の頭か。`CONT` は英単語の始まりでもあるので、版と、
/// 頭が指す範囲まで見る。版は、読み手は使わないが、ここでは知っている 1 と 2 だけを当てる。
fn is_kfx_header(bytes: &[u8], total: u64) -> bool {
    KfxHeader::read(bytes)
        .is_some_and(|header| matches!(header.version, 1 | 2) && header.fits(total))
}

/// [`is_kfx_header`]。ファイルの全部は無いことがあるので、範囲は大きさの上限と比べる。
fn sniff_kfx(bytes: &[u8]) -> bool {
    is_kfx_header(bytes, MAX_KFX_BYTES)
}

/// 文字で書く形式（HTML・FB2・MHTML）を、始まりの部分から見分ける。
fn sniff_markup(head: &[u8]) -> Option<Format> {
    let head = head.strip_prefix(b"\xef\xbb\xbf").unwrap_or(head);
    let head = String::from_utf8_lossy(head).to_ascii_lowercase();
    let head = head.trim_start();
    if head.starts_with('<') {
        if head.contains("<fictionbook") {
            return Some(Format::Fb2);
        }
        let html = head.contains("<!doctype html") || head.contains("<html");
        return html.then_some(Format::Html);
    }
    // MHTML は、メールの形の見出しで始まる。
    let mail = ["mime-version:", "from:", "snapshot-content-location:"]
        .iter()
        .any(|name| head.starts_with(name));
    (mail && head.contains("multipart/related")).then_some(Format::Mhtml)
}

/// The format of a book.
///
/// A file path says its format by its extension ([`Format::from_path`]);
/// bytes in memory do not, so the caller says it ([`crate::open_bytes`]), or
/// finds it from the start of the file ([`Format::sniff`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "kebab-case")
)]
pub enum Format {
    /// EPUB (a zip with `META-INF/container.xml`).
    Epub,
    /// Aozora Bunko text, in any encoding [`decode_text_bytes`] knows.
    Aozora,
    /// A single HTML document.
    Html,
    /// A single Markdown document.
    Markdown,
    /// FictionBook 2.
    Fb2,
    /// MOBI, AZW and AZW3.
    Mobi,
    /// KFX.
    Kfx,
    /// PalmDOC (PDB).
    Pdb,
    /// PDF.
    Pdf,
    /// A zip of comic pages (CBZ).
    Cbz,
    /// A 7-zip of comic pages (CB7).
    Cb7,
    /// A tar of comic pages (CBT), plain or gzipped.
    Cbt,
    /// An MHTML web archive.
    Mhtml,
    /// A WARC web archive, plain or gzipped.
    Warc,
    /// A Readium Web Publication (`.webpub`).
    Webpub,
    /// A zipped FictionBook 2 (`.fbz`).
    Fbz,
    /// reStructuredText.
    Rst,
    /// Org mode.
    Org,
    /// AsciiDoc.
    AsciiDoc,
    /// TeX and LaTeX.
    Tex,
    /// Rich Text Format.
    Rtf,
    /// Word (`.docx`).
    Docx,
    /// OpenDocument text (`.odt`).
    Odt,
    /// XML Paper Specification (`.xps`, `.oxps`).
    Xps,
    /// A ZIP: an EPUB, DOCX, XPS, ODT, a Web Publication, a KFX package,
    /// FBZ, Aozora text with illustrations, comic pages or one text file.
    /// Which one it is, is decided by the entries when the file is opened.
    Zip,
}

impl Format {
    /// The format a file name says it has, from its extension and name only.
    /// The file is not read, and need not exist.
    ///
    /// An extension this crate does not know, and one it knows but does not
    /// support (DjVu, CBR, CHM, LIT and DRM wrappers), is an
    /// [`ErrorKind::Unsupported`](crate::ErrorKind::Unsupported) error, never
    /// a guess that the file is an EPUB.
    pub fn from_path(path: &Path) -> Result<Format> {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if name.ends_with(".warc.gz") {
            return Ok(Format::Warc);
        }
        if name.ends_with(".cbt.gz") || name.ends_with(".tar.gz") {
            return Ok(Format::Cbt);
        }
        match path.extension() {
            Some(extension) => Format::from_extension(&extension.to_string_lossy()),
            None => Err(Error::unsupported("file without an extension")),
        }
    }

    /// How many bytes from the start of a file [`Format::sniff`] looks at.
    /// Giving it more changes nothing.
    pub const SNIFF_LEN: usize = 1024;

    /// The format the first bytes of a file say, or `None` when they do not
    /// tell. Give it the first [`Format::SNIFF_LEN`] bytes, or the whole file
    /// when it is shorter. The contents are looked at, never the name (the
    /// reverse of [`Format::from_path`]).
    ///
    /// Markup is recognised when it is written in UTF-8 or ASCII; HTML or FB2
    /// in UTF-16 gives `None`. Plain text, Markdown and the other lightweight
    /// markups have no mark, so they give `None`, as does a gzip file.
    ///
    /// A ZIP is not looked into: one that begins with the `mimetype` entry of
    /// EPUB or OpenDocument is told apart, and every other ZIP is
    /// [`Format::Zip`]. Opening as [`Format::Zip`] looks at the names of the
    /// entries and reads an EPUB, DOCX, XPS, ODT, a Web Publication, a KFX
    /// package, FBZ, comic pages, Aozora text with its illustrations, or one
    /// text file.
    ///
    /// ```
    /// use hayate_kumihan::Format;
    ///
    /// assert_eq!(Format::sniff(b"%PDF-1.7\n"), Some(Format::Pdf));
    /// assert_eq!(Format::sniff(b"just some text"), None);
    /// ```
    ///
    /// With a reader, read the start, then hand the same reader to
    /// [`OpenOptions::open_reader`](crate::OpenOptions::open_reader), which
    /// reads it from the beginning again:
    ///
    /// ```no_run
    /// use std::io::Read;
    /// use hayate_kumihan::{Format, OpenOptions};
    ///
    /// let mut file = std::fs::File::open("book-without-extension")?;
    /// let mut start = Vec::new();
    /// (&mut file)
    ///     .take(Format::SNIFF_LEN as u64)
    ///     .read_to_end(&mut start)?;
    /// if let Some(format) = Format::sniff(&start) {
    ///     let book = OpenOptions::default().open_reader(file, format)?;
    /// }
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn sniff(bytes: &[u8]) -> Option<Format> {
        let at = |from: usize, mark: &[u8]| bytes.get(from..).is_some_and(|b| b.starts_with(mark));
        if at(0, b"PK\x03\x04") {
            // EPUB と OpenDocument は、無圧縮の `mimetype` を最初の項目に置く。
            return Some(if at(30, b"mimetypeapplication/epub+zip") {
                Format::Epub
            } else if at(30, b"mimetypeapplication/vnd.oasis.opendocument.text") {
                Format::Odt
            } else {
                Format::Zip
            });
        }
        // 短い印は、文章の始まりにも現れないように、後ろに続く字まで見る。
        let version_follows = |mark: &[u8]| {
            bytes
                .strip_prefix(mark)
                .is_some_and(|rest| rest.first().is_some_and(u8::is_ascii_digit))
        };
        let magic = [
            (60, &b"BOOKMOBI"[..], Format::Mobi),
            (60, b"TEXtREAd", Format::Pdb),
            (0, b"7z\xbc\xaf\x27\x1c", Format::Cb7),
            (257, b"ustar\0", Format::Cbt),
            (257, b"ustar  \0", Format::Cbt),
            (0, b"{\\rtf", Format::Rtf),
        ];
        if let Some((_, _, format)) = magic.iter().find(|(from, mark, _)| at(*from, mark)) {
            return Some(*format);
        }
        if version_follows(b"%PDF-") {
            return Some(Format::Pdf);
        }
        if version_follows(b"WARC/") {
            return Some(Format::Warc);
        }
        if sniff_kfx(bytes) {
            return Some(Format::Kfx);
        }
        sniff_markup(&bytes[..bytes.len().min(Format::SNIFF_LEN)])
    }

    /// The format an extension says, without the dot and in any case
    /// (`"epub"`, `"EPUB"`). See [`Format::from_path`] for the errors.
    pub fn from_extension(extension: &str) -> Result<Format> {
        let extension = extension.trim_start_matches('.').to_ascii_lowercase();
        Ok(match extension.as_str() {
            "epub" | "kepub" | "ibooks" => Format::Epub,
            "txt" | "text" => Format::Aozora,
            "html" | "htm" | "xhtml" => Format::Html,
            "md" | "markdown" => Format::Markdown,
            "fb2" => Format::Fb2,
            "fbz" => Format::Fbz,
            "mobi" | "azw" | "azw3" | "prc" => Format::Mobi,
            "kfx" | "azw8" | "kfx-zip" => Format::Kfx,
            "pdb" => Format::Pdb,
            "pdf" => Format::Pdf,
            "cbz" => Format::Cbz,
            "cb7" | "7z" => Format::Cb7,
            "cbt" | "tar" => Format::Cbt,
            "mhtml" | "mht" => Format::Mhtml,
            "warc" => Format::Warc,
            "webpub" => Format::Webpub,
            "rst" => Format::Rst,
            "org" => Format::Org,
            "adoc" | "asciidoc" => Format::AsciiDoc,
            "tex" | "latex" => Format::Tex,
            "rtf" => Format::Rtf,
            "docx" => Format::Docx,
            "odt" => Format::Odt,
            "xps" | "oxps" => Format::Xps,
            "zip" => Format::Zip,
            // DjVu は、解析器の保守の状況から対応を外した。
            "djvu" | "djv" => return Err(Error::unsupported("djvu format")),
            // CBR（RAR の漫画）は、解析器の保守の状況と上限の問題から対応を外した。
            "cbr" | "rar" => return Err(Error::unsupported("cbr format")),
            // Microsoft Compiled HTML Help: the LZX-compressed container has
            // no reader with a clear provenance; see docs/epub-coverage.md.
            "chm" => return Err(Error::unsupported("chm format")),
            // Microsoft Reader LIT: not supported by policy.
            "lit" => return Err(Error::unsupported("lit format")),
            // iBooks Author project: a proprietary layout document, not a
            // reading format. The exported `.ibooks` package is an EPUB.
            "iba" => return Err(Error::unsupported("iba format")),
            // DRM wrappers and proprietary containers with no DRM-free
            // reading path in this core.
            "azw4" | "azw1" | "tpz" | "topaz" | "acsm" | "lrf" | "cba" | "cbc" => {
                return Err(Error::unsupported("drm or proprietary ebook format"))
            }
            _ => return Err(Error::unsupported("unknown file extension")),
        })
    }
}

/// Open a book from a file with `options`. The format is chosen by the extension of `path`.
/// A book written as a single text file that is larger than the text limit of `options` is
/// refused before it is read.
///
/// This does not catch a panic; the public entry points ([`OpenOptions::open`] and the
/// functions built on it) do.
pub(crate) fn open_with_options(path: &Path, options: &OpenOptions) -> Result<Book> {
    check_text_book_size(path, text_limit(options))?;
    open_with_options_unguarded(path, options)
}

/// The largest single-text-file book `options` allows: the fixed limit, or the lower limit the
/// caller asked for.
pub(crate) fn text_limit(options: &OpenOptions) -> u64 {
    options
        .max_text_bytes
        .map_or(MAX_FILE_BYTES, |limit| limit.min(MAX_FILE_BYTES))
}

fn open_with_options_unguarded(path: &Path, options: &OpenOptions) -> Result<Book> {
    #[cfg(test)]
    crate::book::fault::check("open");
    // The extension says the format; an extension this crate does not know
    // is `Unsupported`, never an EPUB (see `Format::from_path`).
    let format = crate::formats::Format::from_path(path)?;
    crate::formats::open_path(path, format, options)
}

/// Open the file at `path` as `format`. A plain `.zip` is told apart here:
/// an EPUB renamed `.zip` still opens as an EPUB.
#[allow(unused_variables)] // どの feature も無効だと、どの枝も引数を使わない
pub(crate) fn open_path(path: &Path, format: Format, options: &OpenOptions) -> Result<Book> {
    crate::cancel::scope(options.cancel_token.as_ref(), || {
        let stamp = crate::resource::Stamp::before(path, format);
        let parts = open_path_as(path, format, options)?;
        let mut book = within_limits(with_format(parts, format).into_book(), options)?;
        crate::resource::keep_path(&mut book, path, stamp);
        Ok(book)
    })
}

/// `book`, when it is within the limits `options` ask for. The readers hold the
/// fixed limits, and some stop early at the asked ones; this holds every format
/// to what was asked.
fn within_limits(mut book: Book, options: &OpenOptions) -> Result<Book> {
    let font_limit = options.font_byte_limit();
    if font_limit != crate::book::MAX_TOTAL_FONT_BYTES {
        book.inner_mut().font_byte_limit = Some(font_limit);
    }
    let comic = matches!(book.format, Some(Format::Cbz | Format::Cb7 | Format::Cbt));
    let chapters = if comic {
        book.fixed_layout_pages.len()
    } else {
        book.chapters.len()
    };
    if options.max_chapters.is_some_and(|max| chapters > max) {
        return Err(Error::limit_exceeded("chapter count"));
    }
    let over = |max: Option<u64>, lens: &mut dyn Iterator<Item = usize>| {
        max.is_some_and(|max| lens.map(|len| len as u64).sum::<u64>() > max)
    };
    if over(
        options.max_total_chapter_bytes,
        &mut book.chapters.iter().map(|chapter| chapter.xhtml.len()),
    ) {
        return Err(Error::limit_exceeded("total chapter size"));
    }
    if over(
        options.max_total_image_bytes,
        &mut book.images.values().map(|bytes| bytes.len()),
    ) {
        return Err(Error::limit_exceeded("total image size"));
    }
    drop_fonts_past_limit(&mut book, options);
    Ok(book)
}

/// Leave out the embedded fonts past the limit the caller asked for, taking
/// them in the order of their names so that the outcome does not change from
/// one opening to another. An EPUB has already done this as it was read.
fn drop_fonts_past_limit(book: &mut Book, options: &OpenOptions) {
    let limit = options.font_byte_limit();
    if book.fonts.values().map(|bytes| bytes.len()).sum::<usize>() <= limit {
        return;
    }
    let inner = book.inner_mut();
    let mut names: Vec<String> = inner.fonts.keys().cloned().collect();
    names.sort();
    let mut warnings = Warnings(std::mem::take(&mut inner.warnings));
    let mut total = 0usize;
    for name in names {
        let len = inner.fonts.get(&name).map_or(0, |bytes| bytes.len());
        if total + len > limit {
            inner.fonts.remove(&name);
            warnings.push(
                BookWarningKind::LimitReached(crate::Limit::FontBytes),
                Some(&name),
            );
        } else {
            total += len;
        }
    }
    inner.warnings = warnings.0;
}

/// `html` as a book, for [`Book::from_html`].
pub(crate) fn html_into_book(html: &str, title_hint: &str) -> Book {
    with_format(html_book(html, title_hint), Format::Html).into_book()
}

/// `book` with `format`, unless its reader has already said what it was (a
/// `.zip` that holds an EPUB or a comic).
fn with_format(mut book: BookParts, format: Format) -> BookParts {
    book.format.get_or_insert(format);
    book
}

#[allow(unused_variables)] // どの feature も無効だと、どの枝も引数を使わない
fn open_path_as(path: &Path, format: Format, options: &OpenOptions) -> Result<BookParts> {
    match format {
        #[cfg(feature = "epub")]
        Format::Epub => crate::epub::open_epub_path(path, options),
        #[cfg(not(feature = "epub"))]
        Format::Epub => Err(stub::disabled!("epub")),
        #[cfg(feature = "aozora")]
        Format::Zip => crate::cancel::watched(std::fs::File::open(path)?, |file| {
            let Ok(mut zip) = zip::ZipArchive::new(file) else {
                return open_zip_book(path);
            };
            match classify_archive(&mut zip)? {
                #[cfg(feature = "epub")]
                ArchiveKind::Epub => crate::epub::open_epub_path(path, options),
                #[cfg(not(feature = "epub"))]
                ArchiveKind::Epub => Err(stub::disabled!("epub")),
                ArchiveKind::Packaged(format) => match not_built(format) {
                    Some(error) => Err(error),
                    None => {
                        open_path_as(path, format, options).map(|book| with_format(book, format))
                    }
                },
                ArchiveKind::Zip(kind) => {
                    open_zip_kind(path, zip, kind, options.image_byte_limit())
                }
            }
        }),
        #[cfg(feature = "aozora")]
        Format::Aozora => open_aozora(path),
        #[cfg(not(feature = "aozora"))]
        Format::Aozora | Format::Zip => Err(stub::disabled!("aozora")),
        #[cfg(feature = "web")]
        Format::Html => open_html(path),
        #[cfg(not(feature = "web"))]
        Format::Html => Err(stub::disabled!("web")),
        #[cfg(feature = "markup")]
        Format::Markdown => open_markdown(path),
        #[cfg(not(feature = "markup"))]
        Format::Markdown => Err(stub::disabled!("markup")),
        #[cfg(feature = "fb2")]
        Format::Fb2 => open_fb2(path),
        #[cfg(feature = "fb2")]
        Format::Fbz => open_fbz(path),
        #[cfg(not(feature = "fb2"))]
        Format::Fb2 | Format::Fbz => Err(stub::disabled!("fb2")),
        #[cfg(feature = "mobi")]
        Format::Mobi => open_mobi(path),
        #[cfg(not(feature = "mobi"))]
        Format::Mobi => Err(stub::disabled!("mobi")),
        #[cfg(feature = "kfx")]
        Format::Kfx => open_kfx(path, !options.skip_page_text_positions),
        #[cfg(not(feature = "kfx"))]
        Format::Kfx => Err(stub::disabled!("kfx")),
        #[cfg(feature = "mobi")]
        Format::Pdb => open_pdb(path),
        #[cfg(not(feature = "mobi"))]
        Format::Pdb => Err(stub::disabled!("mobi")),
        #[cfg(feature = "pdf")]
        Format::Pdf => open_pdf(
            path,
            options.password.as_deref(),
            !options.skip_page_text_positions,
        ),
        #[cfg(not(feature = "pdf"))]
        Format::Pdf => Err(stub::disabled!("pdf")),
        #[cfg(feature = "comic")]
        Format::Cbz => crate::comic::open_cbz(path, options.image_byte_limit()),
        #[cfg(feature = "comic")]
        Format::Cb7 => crate::comic::open_cb7(path),
        #[cfg(feature = "comic")]
        Format::Cbt => open_cbt(path),
        #[cfg(not(feature = "comic"))]
        Format::Cbz | Format::Cbt => Err(stub::disabled!("comic")),
        #[cfg(not(feature = "comic"))]
        Format::Cb7 => Err(stub::disabled!("cb7")),
        #[cfg(feature = "web")]
        Format::Mhtml => open_mhtml(path),
        #[cfg(feature = "web")]
        Format::Warc => open_warc(path),
        #[cfg(feature = "web")]
        Format::Webpub => open_webpub(path),
        #[cfg(not(feature = "web"))]
        Format::Mhtml | Format::Warc | Format::Webpub => Err(stub::disabled!("web")),
        #[cfg(feature = "markup")]
        Format::Rst => open_markup(path, MarkupKind::RestructuredText),
        #[cfg(feature = "markup")]
        Format::Org => open_markup(path, MarkupKind::Org),
        #[cfg(feature = "markup")]
        Format::AsciiDoc => open_markup(path, MarkupKind::AsciiDoc),
        #[cfg(feature = "markup")]
        Format::Tex => open_markup(path, MarkupKind::Tex),
        #[cfg(not(feature = "markup"))]
        Format::Rst | Format::Org | Format::AsciiDoc | Format::Tex => {
            Err(stub::disabled!("markup"))
        }
        #[cfg(feature = "documents")]
        Format::Rtf => open_rtf(path),
        #[cfg(feature = "documents")]
        Format::Docx => open_docx(path),
        #[cfg(feature = "documents")]
        Format::Odt => open_odt(path),
        #[cfg(feature = "documents")]
        Format::Xps => open_xps(path),
        #[cfg(not(feature = "documents"))]
        Format::Rtf | Format::Docx | Format::Odt | Format::Xps => Err(stub::disabled!("documents")),
    }
}

/// Open a book held in memory with `options`. See [`OpenOptions::open_bytes`].
///
/// This does not catch a panic; the public entry points do.
#[allow(unused_variables)] // どの feature も無効だと、どの枝も引数を使わない
pub(crate) fn open_bytes_with(bytes: &[u8], format: Format, options: &OpenOptions) -> Result<Book> {
    crate::cancel::scope(options.cancel_token.as_ref(), || {
        let parts = open_bytes_as(bytes, format, options)?;
        let media = parts.media;
        let mut book = within_limits(with_format(parts, format).into_book(), options)?;
        crate::resource::keep_bytes(&mut book, bytes, media)?;
        Ok(book)
    })
}

/// Open a book from a reader with `options`. See [`OpenOptions::open_reader`].
///
/// This does not catch a panic; the public entry points do.
#[allow(unused_variables, unused_mut)] // どの feature も無効だと、どの枝も引数を使わない
pub(crate) fn open_reader_with<R: Read + Seek + Send + 'static>(
    reader: R,
    format: Format,
    options: &OpenOptions,
) -> Result<Book> {
    crate::cancel::scope(options.cancel_token.as_ref(), || {
        let mut reader = reader;
        reader.seek(SeekFrom::Start(0))?;
        let book = match format {
            #[cfg(feature = "epub")]
            Format::Epub => crate::cancel::watched(&mut reader, |reader| {
                crate::epub::open_epub_archive(reader, options)
            })?,
            #[cfg(feature = "comic")]
            Format::Cbz => crate::cancel::watched(&mut reader, |reader| {
                crate::comic::open_cbz_reader(
                    reader,
                    Path::new(NO_TITLE),
                    options.image_byte_limit(),
                )
            })?,
            #[cfg(feature = "cb7")]
            Format::Cb7 => crate::cancel::watched(&mut reader, |reader| {
                crate::comic::open_cb7_reader(reader, Path::new(NO_TITLE))
            })?,
            // A format that is not built is refused before anything is read.
            _ if !crate::info::is_built(format) => open_bytes_as(&[], format, options)?,
            _ => {
                let cap = crate::info::reader_cap(format);
                let mut bytes = Vec::new();
                crate::cancel::Stoppable(&mut reader)
                    .take(cap + 1)
                    .read_to_end(&mut bytes)?;
                if bytes.len() as u64 > cap {
                    return Err(Error::limit_exceeded("file size"));
                }
                open_bytes_as(&bytes, format, options)?
            }
        };
        let media = book.media;
        let mut book = within_limits(with_format(book, format).into_book(), options)?;
        crate::resource::keep_reader(&mut book, reader, media);
        Ok(book)
    })
}

#[allow(unused_variables)] // どの feature も無効だと、どの枝も引数を使わない
fn open_bytes_as(bytes: &[u8], format: Format, options: &OpenOptions) -> Result<BookParts> {
    let max_text_bytes = text_limit(options);
    let text_limit = |bytes: &[u8]| {
        if bytes.len() as u64 > max_text_bytes {
            Err(Error::limit_exceeded("file size"))
        } else {
            Ok(())
        }
    };
    #[cfg(test)]
    crate::book::fault::check("open_bytes");
    let no_title = Path::new(NO_TITLE);
    match format {
        #[cfg(feature = "epub")]
        Format::Epub => open_epub_bytes(bytes, options),
        #[cfg(not(feature = "epub"))]
        Format::Epub => Err(stub::disabled!("epub")),
        #[cfg(feature = "aozora")]
        Format::Aozora => {
            text_limit(bytes)?;
            parse_aozora_text(&decode_text_bytes(bytes), None)
        }
        #[cfg(not(feature = "aozora"))]
        Format::Aozora | Format::Zip => Err(stub::disabled!("aozora")),
        #[cfg(feature = "web")]
        Format::Html => {
            text_limit(bytes)?;
            parse_html_book(&decode_text_bytes(bytes), NO_TITLE)
        }
        #[cfg(not(feature = "web"))]
        Format::Html => Err(stub::disabled!("web")),
        #[cfg(feature = "markup")]
        Format::Markdown => {
            text_limit(bytes)?;
            parse_markdown_book(&decode_text_bytes(bytes), NO_TITLE)
        }
        #[cfg(not(feature = "markup"))]
        Format::Markdown => Err(stub::disabled!("markup")),
        #[cfg(feature = "fb2")]
        Format::Fb2 => {
            text_limit(bytes)?;
            parse_fb2_book(&fb2_text(bytes), NO_TITLE)
        }
        #[cfg(not(feature = "fb2"))]
        Format::Fb2 => Err(stub::disabled!("fb2")),
        #[cfg(feature = "mobi")]
        Format::Mobi => parse_mobi_book(bytes, NO_TITLE),
        #[cfg(not(feature = "mobi"))]
        Format::Mobi => Err(stub::disabled!("mobi")),
        #[cfg(feature = "kfx")]
        Format::Kfx => parse_kfx_book(bytes, !options.skip_page_text_positions),
        #[cfg(not(feature = "kfx"))]
        Format::Kfx => Err(stub::disabled!("kfx")),
        #[cfg(feature = "mobi")]
        Format::Pdb => {
            if bytes.len() as u64 > MAX_PDB_FILE_BYTES {
                return Err(Error::limit_exceeded("pdb file size"));
            }
            parse_pdb_book(bytes, NO_TITLE)
        }
        #[cfg(not(feature = "mobi"))]
        Format::Pdb => Err(stub::disabled!("mobi")),
        #[cfg(feature = "pdf")]
        Format::Pdf => {
            if bytes.len() as u64 > crate::pdf::MAX_PDF_BYTES {
                return Err(Error::limit_exceeded("pdf file bytes"));
            }
            parse_pdf_book(
                bytes,
                Path::new(""),
                options.password.as_deref(),
                !options.skip_page_text_positions,
            )
        }
        #[cfg(not(feature = "pdf"))]
        Format::Pdf => Err(stub::disabled!("pdf")),
        #[cfg(feature = "comic")]
        Format::Cbz => crate::comic::open_cbz_reader(
            std::io::Cursor::new(bytes),
            no_title,
            options.image_byte_limit(),
        ),
        #[cfg(feature = "comic")]
        Format::Cb7 => crate::comic::open_cb7_reader(std::io::Cursor::new(bytes), no_title),
        #[cfg(feature = "comic")]
        Format::Cbt => {
            if bytes.len() as u64 > crate::comic::MAX_CBT_FILE_BYTES {
                return Err(Error::limit_exceeded("cbt file size"));
            }
            parse_cbt_book(bytes, no_title)
        }
        #[cfg(not(feature = "comic"))]
        Format::Cbz | Format::Cbt => Err(stub::disabled!("comic")),
        #[cfg(not(feature = "comic"))]
        Format::Cb7 => Err(stub::disabled!("cb7")),
        #[cfg(feature = "web")]
        Format::Mhtml | Format::Warc => {
            if bytes.len() as u64 > web_archive::MAX_ARCHIVE_FILE_BYTES {
                return Err(Error::limit_exceeded("file size"));
            }
            if format == Format::Mhtml {
                web_archive::mhtml_from_bytes(bytes, no_title)
            } else {
                web_archive::warc_from_bytes(bytes.to_vec(), no_title)
            }
        }
        #[cfg(feature = "web")]
        Format::Webpub => webpub::open_webpub_reader(std::io::Cursor::new(bytes), no_title),
        #[cfg(not(feature = "web"))]
        Format::Mhtml | Format::Warc | Format::Webpub => Err(stub::disabled!("web")),
        #[cfg(feature = "fb2")]
        Format::Fbz => open_fbz_reader(std::io::Cursor::new(bytes), no_title),
        #[cfg(not(feature = "fb2"))]
        Format::Fbz => Err(stub::disabled!("fb2")),
        #[cfg(feature = "markup")]
        Format::Rst | Format::Org | Format::AsciiDoc | Format::Tex => {
            text_limit(bytes)?;
            let kind = match format {
                Format::Rst => MarkupKind::RestructuredText,
                Format::Org => MarkupKind::Org,
                Format::AsciiDoc => MarkupKind::AsciiDoc,
                _ => MarkupKind::Tex,
            };
            markup::markup_from_bytes(bytes, no_title, kind)
        }
        #[cfg(feature = "documents")]
        Format::Rtf | Format::Docx | Format::Odt | Format::Xps => {
            if bytes.len() as u64 > crate::documents::MAX_FILE_BYTES {
                return Err(Error::limit_exceeded("file size"));
            }
            match format {
                Format::Rtf => crate::documents::rtf_book(bytes, no_title),
                Format::Docx => crate::documents::docx_from_bytes(bytes, no_title),
                Format::Odt => crate::documents::odt_from_bytes(bytes, no_title),
                _ => crate::documents::xps_from_bytes(bytes, no_title),
            }
        }
        #[cfg(not(feature = "markup"))]
        Format::Rst | Format::Org | Format::AsciiDoc | Format::Tex => {
            Err(stub::disabled!("markup"))
        }
        #[cfg(not(feature = "documents"))]
        Format::Rtf | Format::Docx | Format::Odt | Format::Xps => Err(stub::disabled!("documents")),
        #[cfg(feature = "aozora")]
        Format::Zip => zip_book::open_zip_bytes(bytes, options),
    }
}

#[cfg_attr(not(feature = "full"), allow(dead_code, unused_imports))]
mod common;
#[cfg(feature = "mobi")]
mod ereader;
#[cfg(feature = "fb2")]
mod fb2;
#[cfg_attr(not(feature = "full"), allow(dead_code, unused_imports))]
mod json;
#[cfg(feature = "markup")]
mod markdown;
#[cfg(feature = "markup")]
mod markup;
#[cfg(feature = "mobi")]
mod palmdoc;
mod single_html;
mod stub;
#[cfg(test)]
mod tests;
#[cfg(feature = "web")]
pub(crate) mod web_archive;
#[cfg(feature = "web")]
mod webpub;
#[cfg(feature = "web")]
pub(crate) use webpub::resource_facts as webpub_resource_facts;
#[cfg(feature = "aozora")]
mod zip_book;

pub(crate) use self::common::chapter;
#[cfg(test)]
pub(crate) use self::common::percent_decode;
#[cfg(feature = "kfx")]
pub(crate) use self::common::push_escaped;
#[cfg_attr(not(feature = "full"), allow(dead_code, unused_imports))]
pub(crate) use self::common::{decode_entities, escape_html, heading_toc, is_image_name};
#[cfg(feature = "epub")]
pub(crate) use self::common::{is_picture_media, picture_xhtml};
#[cfg(feature = "mobi")]
use self::ereader::*;
#[cfg(feature = "fb2")]
pub(crate) use self::fb2::parse_fb2_book;
#[cfg(feature = "fb2")]
use self::fb2::*;
#[cfg(feature = "fb2")]
pub(crate) use self::fb2::{open_fb2, open_fbz};
#[cfg_attr(not(feature = "full"), allow(dead_code, unused_imports))]
use self::json::*;
#[cfg(feature = "markup")]
pub(crate) use self::markdown::parse_markdown_book;
#[cfg(all(test, feature = "markup"))]
pub(crate) use self::markup::parse_markup_book;
#[cfg(all(test, feature = "markup"))]
use self::markup::*;
#[cfg(feature = "mobi")]
pub(crate) use self::palmdoc::open_pdb;
#[cfg(feature = "mobi")]
pub(crate) use self::palmdoc::parse_pdb_book;
pub(crate) use self::single_html::parse_html_book;
pub(crate) use self::single_html::{html_book, text_book, text_xhtml};
#[allow(unused_imports)]
pub use self::stub::*;
#[cfg(feature = "aozora")]
pub(crate) use self::zip_book::open_zip_book;
#[cfg(all(test, feature = "aozora"))]
use self::zip_book::*;
#[cfg(feature = "aozora")]
pub(crate) use self::zip_book::{classify_archive, not_built, open_zip_kind, ArchiveKind, ZipKind};
#[cfg(feature = "markup")]
pub(crate) use self::{markdown::open_markdown, markup::open_markup};
#[cfg(feature = "web")]
pub(crate) use self::{
    single_html::open_html,
    web_archive::{open_mhtml, open_warc},
    webpub::open_webpub,
};

/// Which lightweight markup dialect a Rst, Org, AsciiDoc or Tex book is
/// read as. Only the common heading/paragraph/list/emphasis
/// core is converted; macros and includes are never executed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MarkupKind {
    /// reStructuredText.
    RestructuredText,
    /// Org mode.
    Org,
    /// AsciiDoc.
    AsciiDoc,
    /// TeX / LaTeX.
    Tex,
}
