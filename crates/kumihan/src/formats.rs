//! Additional book formats beyond EPUB: single HTML, Markdown,
//! FB2, PalmDOC PDB, and plain ZIP (Aozora text with illustrations, or comic
//! images) using the same ZIP discrimination as Hayate Reader.
//!
//! Everything converts into the same [`Book`] shape (chapters of
//! XHTML), so layout/search/CFI work unchanged.
//! MOBI/AZW3 (a PalmDB container with its own compression and index
//! records, read by [`parse_mobi_book`]) is opened here too.
//!
//! A file is opened through [`Format::from_path`] and `Engine::open_book`;
//! memory is opened through [`open_bytes`]. The `parse_*` functions turn text
//! or bytes the caller already holds into a [`Book`].

// Every way to open a book other than `Engine::open_book`, in one place. The
// engine registers the embedded fonts of a book from any of them when it
// first lays the book out.
pub(crate) use crate::aozora::open_aozora;
pub use crate::aozora::{decode_text_bytes, parse_aozora_text};
use crate::book::{
    Book, Chapter, Error, Metadata, OpenOptions, PageProgressionDirection, Result, TocEntry,
};
pub(crate) use crate::comic::open_cbt;
pub use crate::comic::parse_cbt_book;
pub(crate) use crate::documents::{open_docx, open_odt, open_rtf, open_xps};
pub use crate::epub::{list_renditions, open_epub_bytes, open_with_options};
pub(crate) use crate::kfx::open_kfx;
pub use crate::kfx::parse_kfx_book;
use crate::location::CharOffset;
pub(crate) use crate::mobi::open_mobi;
pub use crate::mobi::parse_mobi_book;
pub(crate) use crate::pdf::open_pdf;
pub use crate::pdf::parse_pdf_book;
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
/// The title of a book held in memory that has none of its own.
pub(crate) const NO_TITLE: &str = "無題";
/// 大きさの上限は、PDB をパスで開くときもメモリの bytes で開くときも同じにする。
const MAX_PDB_FILE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_ZIP_ENTRIES: usize = 10_000;
pub(crate) const MAX_IMAGE_BYTES: usize = 64 * 1024 * 1024;
const MAX_TOTAL_IMAGE_BYTES: usize = 768 * 1024 * 1024;
const MAX_CHAPTERS: usize = 5_000;

/// `path` が単一ファイルのテキストの本（青空文庫のテキスト・HTML・Markdown・FB2）の
/// 拡張子で、大きさが `max_text_bytes`（と `MAX_FILE_BYTES`）を超えていたら、開く前に断る。
/// `Engine::open_bytes` が bytes に掛けているのと同じ上限を、パスで開くときにも掛ける。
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

fn read_capped(path: &Path) -> Result<Vec<u8>> {
    let metadata = std::fs::metadata(path)?;
    if metadata.len() > MAX_FILE_BYTES {
        return Err(Error::limit_exceeded("file size"));
    }
    let bytes = std::fs::read(path)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(Error::limit_exceeded("file size"));
    }
    Ok(bytes)
}

/// The format of a book.
///
/// A file path says its format by its extension ([`Format::from_path`]);
/// bytes in memory do not, so the caller says it ([`Engine::open_bytes`]).
///
/// [`Engine::open_bytes`]: crate::Engine::open_bytes
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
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
    /// A plain `.zip`: an EPUB, Aozora text with illustrations, comic
    /// pages or one text file. Which one it is, is decided when the file is
    /// opened.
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

/// Open the file at `path` as `format`. A plain `.zip` is told apart here:
/// an EPUB renamed `.zip` still opens as an EPUB.
pub(crate) fn open_path(path: &Path, format: Format, options: &OpenOptions) -> Result<Book> {
    match format {
        Format::Epub => crate::epub::open_epub_path(path, options),
        Format::Zip => {
            let file = std::io::BufReader::new(std::fs::File::open(path)?);
            let Ok(mut zip) = zip::ZipArchive::new(file) else {
                return open_zip_book(path);
            };
            match classify_archive(&mut zip)? {
                ArchiveKind::Epub => crate::epub::open_epub_path(path, options),
                ArchiveKind::Zip(kind) => open_zip_kind(path, zip, kind),
            }
        }
        Format::Aozora => open_aozora(path),
        Format::Html => open_html(path),
        Format::Markdown => open_markdown(path),
        Format::Fb2 => open_fb2(path),
        Format::Fbz => open_fbz(path),
        Format::Mobi => open_mobi(path),
        Format::Kfx => open_kfx(path),
        Format::Pdb => open_pdb(path),
        Format::Pdf => open_pdf(path),
        Format::Cbz => crate::comic::open_cbz(path),
        Format::Cb7 => crate::comic::open_cb7(path),
        Format::Cbt => open_cbt(path),
        Format::Mhtml => open_mhtml(path),
        Format::Warc => open_warc(path),
        Format::Webpub => open_webpub(path),
        Format::Rst => open_markup(path, MarkupKind::RestructuredText),
        Format::Org => open_markup(path, MarkupKind::Org),
        Format::AsciiDoc => open_markup(path, MarkupKind::AsciiDoc),
        Format::Tex => open_markup(path, MarkupKind::Tex),
        Format::Rtf => open_rtf(path),
        Format::Docx => open_docx(path),
        Format::Odt => open_odt(path),
        Format::Xps => open_xps(path),
    }
}

/// Open a book from bytes in memory. See [`Engine::open_bytes`].
///
/// [`Engine::open_bytes`]: crate::Engine::open_bytes
pub fn open_bytes(bytes: &[u8], format: Format) -> Result<Book> {
    open_bytes_within(bytes, format, MAX_FILE_BYTES)
}

/// [`open_bytes`] with a stricter limit on single-file text books.
pub(crate) fn open_bytes_within(bytes: &[u8], format: Format, max_text_bytes: u64) -> Result<Book> {
    let text_limit = |bytes: &[u8]| {
        if bytes.len() as u64 > max_text_bytes.min(MAX_FILE_BYTES) {
            Err(Error::limit_exceeded("file size"))
        } else {
            Ok(())
        }
    };
    let no_title = Path::new(NO_TITLE);
    crate::book::guard(|| match format {
        Format::Epub => open_epub_bytes(bytes, &OpenOptions::default()),
        Format::Aozora => {
            text_limit(bytes)?;
            parse_aozora_text(&decode_text_bytes(bytes), None)
        }
        Format::Html => {
            text_limit(bytes)?;
            parse_html_book(&decode_text_bytes(bytes), NO_TITLE)
        }
        Format::Markdown => {
            text_limit(bytes)?;
            parse_markdown_book(&decode_text_bytes(bytes), NO_TITLE)
        }
        Format::Fb2 => {
            text_limit(bytes)?;
            parse_fb2_book(&fb2_text(bytes), NO_TITLE)
        }
        Format::Mobi => parse_mobi_book(bytes, NO_TITLE),
        Format::Kfx => parse_kfx_book(bytes),
        Format::Pdb => {
            if bytes.len() as u64 > MAX_PDB_FILE_BYTES {
                return Err(Error::limit_exceeded("pdb file size"));
            }
            parse_pdb_book(bytes, NO_TITLE)
        }
        Format::Pdf => {
            // feature `pdf` を外したビルドでは、`parse_pdf_book` が `Unsupported` を返す。
            #[cfg(feature = "pdf")]
            if bytes.len() as u64 > crate::pdf::MAX_PDF_BYTES {
                return Err(Error::limit_exceeded("pdf file bytes"));
            }
            parse_pdf_book(bytes, Path::new(""))
        }
        Format::Cbz => crate::comic::open_cbz_reader(std::io::Cursor::new(bytes), no_title),
        Format::Cb7 => crate::comic::open_cb7_reader(std::io::Cursor::new(bytes), no_title),
        Format::Cbt => {
            if bytes.len() as u64 > crate::comic::MAX_CBT_FILE_BYTES {
                return Err(Error::limit_exceeded("cbt file size"));
            }
            parse_cbt_book(bytes, no_title)
        }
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
        Format::Webpub => webpub::open_webpub_reader(std::io::Cursor::new(bytes), no_title),
        Format::Fbz => open_fbz_reader(std::io::Cursor::new(bytes), no_title),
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
        Format::Zip => zip_book::open_zip_bytes(bytes, &OpenOptions::default()),
    })
}

mod common;
mod ereader;
mod fb2;
mod json;
mod markdown;
mod markup;
mod palmdoc;
mod single_html;
#[cfg(test)]
mod tests;
mod web_archive;
mod webpub;
mod zip_book;

#[cfg(test)]
pub(crate) use self::common::percent_decode;
pub(crate) use self::common::{decode_entities, escape_html, heading_toc, is_image_name};
pub(crate) use self::single_html::html_book;
pub(crate) use self::zip_book::{classify_archive, open_zip_kind, ArchiveKind, ZipKind};
#[cfg(test)]
use self::{common::*, markup::*, zip_book::*};
use self::{ereader::*, fb2::*, json::*};
pub use self::{
    fb2::parse_fb2_book,
    markdown::parse_markdown_book,
    markup::{parse_markup_book, MarkupKind},
    palmdoc::parse_pdb_book,
    single_html::parse_html_book,
};
pub(crate) use self::{
    fb2::{open_fb2, open_fbz},
    markdown::open_markdown,
    markup::open_markup,
    palmdoc::open_pdb,
    single_html::open_html,
    web_archive::{open_mhtml, open_warc},
    webpub::open_webpub,
    zip_book::open_zip_book,
};
