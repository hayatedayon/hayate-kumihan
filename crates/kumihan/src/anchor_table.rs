//! 本の中のリンクを解くための表。章のファイル名から章の番号を引き、章ごとの `id` の位置を持つ。
//!
//! 本は変わらないので、セッションで 1 つ持てば、章の解析は章ごとに 1 度で済む。

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use crate::book::Book;
use crate::{ErrorKind, Result};

/// 章の `id` から字の位置への対応。
pub(crate) type Anchors = Arc<HashMap<String, usize>>;

/// 本全体の注の一覧。
#[derive(Debug, Default)]
pub(crate) struct Notes {
    /// 文書の順の注。字は持たない。行き先の章を読んだときに、範囲から作り直す。
    pub(crate) notes: Vec<crate::notes::Footnote>,
    /// 字の無い注の要素の (章, id)。
    pub(crate) textless: HashSet<(usize, String)>,
    /// 読めず、注の無い章として扱った章。
    pub(crate) unread: Vec<crate::search::UnreadChapter>,
}

/// `id` の表に使ってよいバイト数（見積もり）。超えれば、長く使っていない章の表から捨てる。
const ANCHOR_BYTES: usize = 4 << 20;

/// 章 1 つの項目の決まった分の見積もり。
const ENTRY_BYTES: usize = 96;

#[derive(Debug)]
struct Entry {
    found: Result<Anchors>,
    bytes: usize,
    used: u64,
}

#[derive(Debug, Default)]
struct Memo {
    chapters: HashMap<usize, Entry>,
    bytes: usize,
    clock: u64,
}

impl Memo {
    fn get(&mut self, index: usize) -> Option<Result<Anchors>> {
        self.clock += 1;
        let entry = self.chapters.get_mut(&index)?;
        entry.used = self.clock;
        Some(entry.found.clone())
    }

    /// 入れた章の表は、1 つで `limit` を超えても残す。
    fn insert(&mut self, index: usize, found: Result<Anchors>, limit: usize) {
        let bytes = ENTRY_BYTES
            + found.as_ref().map_or(0, |anchors| {
                let names: usize = anchors.keys().map(String::capacity).sum();
                names + anchors.capacity() * (size_of::<(String, usize)>() + 1)
            });
        if let Some(old) = self.chapters.remove(&index) {
            self.bytes -= old.bytes;
        }
        while self.bytes + bytes > limit {
            let Some(oldest) = self
                .chapters
                .iter()
                .min_by_key(|(_, entry)| entry.used)
                .map(|(&index, _)| index)
            else {
                break;
            };
            if let Some(old) = self.chapters.remove(&oldest) {
                self.bytes -= old.bytes;
            }
        }
        self.clock += 1;
        self.bytes += bytes;
        let used = self.clock;
        self.chapters.insert(index, Entry { found, bytes, used });
    }
}

/// 覚えてよい失敗。中身が壊れていると分かった物だけ。取り消し、上限、読み直せる失敗は覚えない。
fn is_broken(error: &crate::Error) -> bool {
    matches!(error.kind(), ErrorKind::Corrupt | ErrorKind::Panicked)
}

#[derive(Debug, Default)]
pub(crate) struct AnchorTable {
    /// 章のファイル名から章の番号。同じ名前が 2 度あれば、先の章。
    chapters: OnceLock<HashMap<String, usize>>,
    anchors: Mutex<Memo>,
    /// 本全体の注の一覧。[`crate::Book::link_action`] が、初めて要るときに作る。
    notes: Mutex<Option<Result<Arc<Notes>>>>,
    /// 章を解析した回数。
    #[cfg(test)]
    pub(crate) parses: std::sync::atomic::AtomicUsize,
}

impl AnchorTable {
    /// `href` の章の番号。
    pub(crate) fn chapter(&self, book: &Book, href: &str) -> Option<usize> {
        let chapters = self.chapters.get_or_init(|| {
            let mut chapters = HashMap::with_capacity(book.chapter_len());
            for chapter in book.chapters() {
                chapters
                    .entry(chapter.href().to_string())
                    .or_insert(chapter.index());
            }
            chapters
        });
        chapters.get(href).copied()
    }

    /// 覚えた章の `id` の表と注の一覧を手放す。章の名前の表は小さいので残す。
    pub(crate) fn release(&self) {
        // 鎖を放してから捨てる。
        let released = std::mem::take(&mut *lock(&self.anchors));
        drop(released);
        let released = lock(&self.notes).take();
        drop(released);
    }

    /// 章の `id` の表。無ければ `read` で本文を読んで解析し、残す。
    ///
    /// 壊れていると分かった章は誤りごと覚え、読み直さない。ほかの失敗は残さず、次の呼び出しが
    /// 読み直す。
    pub(crate) fn anchors<'b>(
        &self,
        chapter_index: usize,
        read: impl FnOnce() -> Result<(&'b str, &'b str)>,
    ) -> Result<Anchors> {
        let known = lock(&self.anchors).get(chapter_index);
        if let Some(known) = known {
            return known;
        }
        // 解析の間は鎖を持たない。同じ章を 2 つのスレッドが同時に求めれば 2 度解析するが、結果は同じ。
        let found = crate::book::guard(|| {
            let (xhtml, href) = read()?;
            #[cfg(test)]
            self.parses
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(Arc::new(crate::html::parse_chapter_anchors(xhtml, href)))
        })
        .map_err(|error| error.in_chapter(chapter_index));
        if found.as_ref().is_err_and(|error| !is_broken(error)) {
            return found;
        }
        lock(&self.anchors).insert(chapter_index, found.clone(), ANCHOR_BYTES);
        found
    }

    /// 章を解析した側が、分かった `id` の表を残す。壊れた章は誤りを残す。
    pub(crate) fn keep(&self, chapter_index: usize, found: Result<Anchors>) {
        if found.as_ref().is_err_and(|error| !is_broken(error)) {
            return;
        }
        lock(&self.anchors).insert(chapter_index, found, ANCHOR_BYTES);
    }

    /// 覚えた注の一覧。
    pub(crate) fn kept_notes(&self) -> Option<Result<Arc<Notes>>> {
        lock(&self.notes).clone()
    }

    /// 本全体の注の一覧。無ければ `make` で作る。読み直せる失敗と取り消しは覚えず、ほかの失敗は
    /// 覚えて、呼ぶたびに本全体を読み直さないようにする。
    pub(crate) fn notes(&self, make: impl FnOnce() -> Result<Notes>) -> Result<Arc<Notes>> {
        if let Some(known) = self.kept_notes() {
            return known;
        }
        let made = crate::book::guard(|| make().map(Arc::new));
        if made
            .as_ref()
            .is_err_and(|error| matches!(error.kind(), ErrorKind::Io | ErrorKind::Cancelled))
        {
            return made;
        }
        lock(&self.notes).get_or_insert(made).clone()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_used_longest_ago_goes_first_over_the_limit() {
        let table = |name: &str| Ok(Arc::new(HashMap::from([(name.to_string(), 0)])));
        let mut memo = Memo::default();
        memo.insert(0, table("a"), usize::MAX);
        let one = memo.bytes;
        let limit = one * 2;
        memo.insert(1, table("b"), limit);
        assert!(memo.get(0).is_some());
        memo.insert(2, table("c"), limit);
        assert!(memo.get(1).is_none());
        assert!(memo.get(0).is_some() && memo.get(2).is_some());
        assert_eq!(memo.bytes, limit);
        // 1 つで上限を超える表も、入れた直後は残す。
        memo.insert(3, table("d"), 1);
        assert_eq!(memo.chapters.len(), 1);
        assert_eq!(memo.bytes, one);
    }
}
