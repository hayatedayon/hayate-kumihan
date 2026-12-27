//! 本の中のリンクを解くための表。章のファイル名から章の番号を引き、章ごとの `id` の位置を持つ。
//!
//! 本は変わらないので、セッションで 1 つ持てば、章の解析は章ごとに 1 度で済む。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use crate::book::Book;

/// 章の `id` から字の位置への対応。
pub(crate) type Anchors = Arc<HashMap<String, usize>>;

#[derive(Debug, Default)]
pub(crate) struct AnchorTable {
    /// 章のファイル名から章の番号。同じ名前が 2 度あれば、先の章。
    chapters: OnceLock<HashMap<String, usize>>,
    anchors: Mutex<HashMap<usize, Anchors>>,
    /// 章を解析した回数。
    #[cfg(test)]
    pub(crate) parses: std::sync::atomic::AtomicUsize,
}

impl AnchorTable {
    /// `href` の章の番号。
    pub(crate) fn chapter(&self, book: &Book, href: &str) -> Option<usize> {
        let chapters = self.chapters.get_or_init(|| {
            let mut chapters = HashMap::with_capacity(book.chapter_len());
            for chapter in book.chapter_refs() {
                chapters
                    .entry(chapter.href().to_string())
                    .or_insert(chapter.index());
            }
            chapters
        });
        chapters.get(href).copied()
    }

    /// 章の `id` の表。無ければ `read` で本文を読んで解析し、残す。`read` が `None`（読めない）なら
    /// 残さず、次の呼び出しが読み直す。
    pub(crate) fn anchors<'b>(
        &self,
        chapter_index: usize,
        read: impl FnOnce() -> Option<(&'b str, &'b str)>,
    ) -> Option<Anchors> {
        let known = self
            .anchors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&chapter_index)
            .cloned();
        if known.is_some() {
            return known;
        }
        // 解析の間は鎖を持たない。同じ章を 2 つのスレッドが同時に求めれば 2 度解析するが、結果は同じ。
        let (xhtml, href) = read()?;
        #[cfg(test)]
        self.parses
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let parsed = Arc::new(crate::html::parse_chapter_anchors(xhtml, href));
        Some(Arc::clone(
            self.anchors
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(chapter_index)
                .or_insert(parsed),
        ))
    }
}
