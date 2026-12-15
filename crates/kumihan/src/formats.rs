//! Additional book formats beyond EPUB: single HTML, Markdown,
//! FB2, PalmDOC PDB, and plain ZIP (Aozora text with illustrations, or comic
//! images) using the same ZIP discrimination as Hayate Reader.
//!
//! Everything converts into the same [`Book`] shape (chapters of
//! XHTML), so layout/search/CFI work unchanged.
//! MOBI/AZW3 ([`open_mobi`], a PalmDB container with its own compression
//! and index records) is opened here too.

// Every way to open a book other than `Engine::open_book`, in one place. The
// engine registers the embedded fonts of a book from any of them when it
// first lays the book out.
pub use crate::aozora::{decode_text_bytes, open_aozora, parse_aozora_text};
use crate::book::{Book, Chapter, Error, Metadata, PageProgressionDirection, Result, TocEntry};
pub use crate::comic::{open_cbt, parse_cbt_book};
pub use crate::documents::{open_docx, open_odt, open_rtf, open_xps};
pub use crate::epub::{list_renditions, open_epub_bytes, open_with_options};
pub use crate::kfx::{open_kfx, parse_kfx_book};
use crate::location::CharOffset;
pub use crate::mobi::{open_mobi, parse_mobi_book};
pub use crate::pdf::{open_pdf, parse_pdf_book};
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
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

/// The format of a book held in memory, for [`Engine::open_bytes`].
///
/// A file path says its format by its extension; bytes in memory do not,
/// so the caller says it.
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
}

/// Open a book from bytes in memory. See [`Engine::open_bytes`].
///
/// [`Engine::open_bytes`]: crate::Engine::open_bytes
pub fn open_bytes(bytes: &[u8], format: Format) -> Result<Book> {
    open_bytes_within(bytes, format, MAX_FILE_BYTES)
}

/// [`open_bytes`] with a stricter limit on single-file text books.
pub(crate) fn open_bytes_within(bytes: &[u8], format: Format, max_text_bytes: u64) -> Result<Book> {
    const NO_TITLE: &str = "無題";
    let text_limit = |bytes: &[u8]| {
        if bytes.len() as u64 > max_text_bytes.min(MAX_FILE_BYTES) {
            Err(Error::limit_exceeded("file size"))
        } else {
            Ok(())
        }
    };
    crate::book::guard(|| match format {
        Format::Epub => open_epub_bytes(bytes, &crate::OpenOptions::default()),
        Format::Aozora => {
            text_limit(bytes)?;
            Ok(parse_aozora_text(&decode_text_bytes(bytes), None))
        }
        Format::Html => {
            text_limit(bytes)?;
            Ok(parse_html_book(&decode_text_bytes(bytes), NO_TITLE))
        }
        Format::Markdown => {
            text_limit(bytes)?;
            Ok(parse_markdown_book(&decode_text_bytes(bytes), NO_TITLE))
        }
        Format::Fb2 => {
            text_limit(bytes)?;
            Ok(parse_fb2_book(&fb2_text(bytes), NO_TITLE))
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
pub(crate) use self::zip_book::{classify_archive, open_zip_kind, ArchiveKind, ZipKind};
#[cfg(test)]
use self::{common::*, markup::*, zip_book::*};
use self::{ereader::*, fb2::*, json::*};
pub use self::{
    fb2::{open_fb2, open_fbz, parse_fb2_book},
    markdown::{open_markdown, parse_markdown_book},
    markup::{open_markup, parse_markup_book, MarkupKind},
    palmdoc::{open_pdb, parse_pdb_book},
    single_html::{open_html, parse_html_book},
    web_archive::{open_mhtml, open_warc},
    webpub::open_webpub,
    zip_book::open_zip_book,
};
