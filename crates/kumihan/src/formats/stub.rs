//! 無効な feature の形式の枠。
//!
//! 公開する関数の形は feature で変えず、feature が無効なときは、開こうとすると
//! `Unsupported`（文に feature の名前）を返す。その形式の解析器は、ビルドに入らない。
#![allow(unused_imports)]

use crate::book::{Book, Result};
use crate::formats::MarkupKind;
use std::path::Path;

/// 無効な feature の形式を開こうとしたときのエラー。
#[allow(unused_macros)]
macro_rules! disabled {
    ($feature:literal) => {
        crate::book::Error::unsupported(concat!(
            $feature,
            " (feature `",
            $feature,
            "` is disabled)"
        ))
    };
}
#[allow(unused_imports)]
pub(crate) use disabled;

/// PDF のバイト列から本を作る。feature `pdf` が無効なので、常に `Unsupported` を返す。
#[cfg(not(feature = "pdf"))]
pub fn parse_pdf_book(_bytes: &[u8], _path: &Path) -> Result<Book> {
    Err(disabled!("pdf"))
}

/// MOBI のバイト列から本を作る。feature `mobi` が無効なので、常に `Unsupported` を返す。
#[cfg(not(feature = "mobi"))]
pub fn parse_mobi_book(_bytes: &[u8], _title_hint: &str) -> Result<Book> {
    Err(disabled!("mobi"))
}

/// PalmDOC（PDB）のバイト列から本を作る。feature `mobi` が無効なので、常に `Unsupported` を返す。
#[cfg(not(feature = "mobi"))]
pub fn parse_pdb_book(_bytes: &[u8], _title_hint: &str) -> Result<Book> {
    Err(disabled!("mobi"))
}

/// KFX のバイト列から本を作る。feature `kfx` が無効なので、常に `Unsupported` を返す。
#[cfg(not(feature = "kfx"))]
pub fn parse_kfx_book(_bytes: &[u8]) -> Result<Book> {
    Err(disabled!("kfx"))
}

/// FB2 の XML から本を作る。feature `fb2` が無効なので、常に `Unsupported` を返す。
#[cfg(not(feature = "fb2"))]
pub fn parse_fb2_book(_xml: &str, _title_hint: &str) -> Result<Book> {
    Err(disabled!("fb2"))
}

/// Markdown から本を作る。feature `markup` が無効なので、常に `Unsupported` を返す。
#[cfg(not(feature = "markup"))]
pub fn parse_markdown_book(_markdown: &str, _title_hint: &str) -> Result<Book> {
    Err(disabled!("markup"))
}

/// 軽量マークアップから本を作る。feature `markup` が無効なので、常に `Unsupported` を返す。
#[cfg(not(feature = "markup"))]
pub fn parse_markup_book(_text: &str, _title_hint: &str, _kind: MarkupKind) -> Result<Book> {
    Err(disabled!("markup"))
}

/// 青空文庫のテキストから本を作る。feature `aozora` が無効なので、常に `Unsupported` を返す。
#[cfg(not(feature = "aozora"))]
pub fn parse_aozora_text(_text: &str, _title_hint: Option<&str>) -> Result<Book> {
    Err(disabled!("aozora"))
}

/// CBT のバイト列から本を作る。feature `comic` が無効なので、常に `Unsupported` を返す。
#[cfg(not(feature = "comic"))]
pub fn parse_cbt_book(_bytes: &[u8], _path: &Path) -> Result<Book> {
    Err(disabled!("comic"))
}

/// メモリの EPUB から本を作る。feature `epub` が無効なので、常に `Unsupported` を返す。
#[cfg(not(feature = "epub"))]
pub fn open_epub_bytes(_bytes: &[u8], _options: &crate::OpenOptions) -> Result<Book> {
    Err(disabled!("epub"))
}

/// EPUB の rendition の一覧を返す。feature `epub` が無効なので、常に `Unsupported` を返す。
#[cfg(not(feature = "epub"))]
pub fn list_renditions(_path: &Path) -> Result<Vec<crate::book::PublicationRendition>> {
    Err(disabled!("epub"))
}
