//! 無効な feature の形式の枠。
//!
//! 公開する関数の形は feature で変えず、feature が無効なときは、開こうとすると
//! `Unsupported`（文に feature の名前）を返す。その形式の解析器は、ビルドに入らない。
#![allow(unused_imports, unused_variables)]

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

/// EPUB の rendition の一覧を返す。feature `epub` が無効なので、常に `Unsupported` を返す。
#[cfg(not(feature = "epub"))]
pub fn list_epub_renditions(path: &Path) -> Result<Vec<crate::book::PublicationRendition>> {
    Err(disabled!("epub"))
}
