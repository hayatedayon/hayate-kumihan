//! PDF 対応を外したビルド（feature `pdf` が無効）。
//!
//! 公開する関数の形は変えず、開こうとすると `Unsupported` を返す。
//! 解析器（lopdf）は依存に入らない。

use std::path::Path;

use crate::book::{Book, Error, Result};

/// PDF を開く。feature `pdf` が無効なので、常に `Unsupported` を返す。
pub(crate) fn open_pdf(_path: &Path) -> Result<Book> {
    Err(Error::unsupported("pdf (feature `pdf` is disabled)"))
}

/// PDF のバイト列から本を作る。feature `pdf` が無効なので、常に `Unsupported` を返す。
pub fn parse_pdf_book(_bytes: &[u8], _path: &Path) -> Result<Book> {
    Err(Error::unsupported("pdf (feature `pdf` is disabled)"))
}
