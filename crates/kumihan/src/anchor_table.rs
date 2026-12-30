//! 本の中のリンクを解くための表。章のファイル名から章の番号を引き、章ごとの `id` の位置を持つ。
//!
//! 本は変わらないので、セッションで 1 つ持てば、章の解析は章ごとに 1 度で済む。

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use crate::book::{Book, MediaOverlay};
use crate::overlay_data::OverlayIndex;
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
    /// 上限で一覧に入れなかった注がある。
    pub(crate) truncated: bool,
}

/// `id` の表に使ってよいバイト数（見積もり）。超えれば、長く使っていない章の表から捨てる。
const ANCHOR_BYTES: usize = 4 << 20;

/// 章 1 つの項目の決まった分の見積もり。
const ENTRY_BYTES: usize = 96;

#[derive(Debug)]
struct Entry<T> {
    found: Result<T>,
    bytes: usize,
    used: u64,
}

/// 章ごとの表の覚え。上限を超えれば、長く使っていない章から捨てる。
#[derive(Debug)]
struct Memo<T> {
    chapters: HashMap<usize, Entry<T>>,
    bytes: usize,
    clock: u64,
}

impl<T> Default for Memo<T> {
    fn default() -> Self {
        Memo {
            chapters: HashMap::new(),
            bytes: 0,
            clock: 0,
        }
    }
}

/// `id` を名前に持つ表が確保するバイト数（見積もり）。
fn table_bytes<V>(table: &HashMap<String, V>) -> usize {
    let names: usize = table.keys().map(String::capacity).sum();
    names + table.capacity() * (size_of::<(String, V)>() + 1)
}

impl<T: Clone> Memo<T> {
    fn get(&mut self, index: usize) -> Option<Result<T>> {
        self.clock += 1;
        let entry = self.chapters.get_mut(&index)?;
        entry.used = self.clock;
        Some(entry.found.clone())
    }

    /// 入れた章の表は、1 つで `limit` を超えても残す。
    fn insert(&mut self, index: usize, found: Result<T>, heap: usize, limit: usize) {
        let bytes = ENTRY_BYTES + heap;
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

/// 覚えてよい失敗。読み直しても変わらない物。取り消しと、読み直せる失敗は覚えない。
fn is_lasting(error: &crate::Error) -> bool {
    !matches!(error.kind(), ErrorKind::Io | ErrorKind::Cancelled)
}

#[derive(Debug, Default)]
pub(crate) struct AnchorTable {
    /// 章のファイル名から章の番号。同じ名前が 2 度あれば、先の章。
    chapters: OnceLock<HashMap<String, usize>>,
    anchors: Mutex<Memo<Anchors>>,
    /// 録音の区切りが名指す要素の範囲。
    spans: Mutex<Memo<Arc<crate::media_overlay::Spans>>>,
    /// 録音の区切りを引く表。
    overlay_index: Mutex<Option<Arc<OverlayIndex>>>,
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
        let released = std::mem::take(&mut *lock(&self.spans));
        drop(released);
        let released = lock(&self.notes).take();
        drop(released);
        let released = lock(&self.overlay_index).take();
        drop(released);
    }

    /// 章の `id` の表。無ければ `read` で本文を読んで解析し、残す。
    ///
    /// 読めないと分かった章は誤りごと覚え、読み直さない。ほかの失敗は残さず、次の呼び出しが
    /// 読み直す。
    pub(crate) fn anchors<'b>(
        &self,
        chapter_index: usize,
        read: impl FnOnce() -> Result<(Arc<String>, &'b str)>,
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
            Ok(Arc::new(crate::html::parse_chapter_anchors(&xhtml, href)))
        })
        .map_err(|error| error.in_chapter(chapter_index));
        if found.as_ref().is_err_and(|error| !is_lasting(error)) {
            return found;
        }
        self.remember(chapter_index, found.clone());
        found
    }

    /// 章を解析した側が、分かった `id` の表を残す。読めない章は誤りを残す。
    pub(crate) fn keep(&self, chapter_index: usize, found: Result<Anchors>) {
        if found.as_ref().is_err_and(|error| !is_lasting(error)) {
            return;
        }
        self.remember(chapter_index, found);
    }

    fn remember(&self, chapter_index: usize, found: Result<Anchors>) {
        let heap = found.as_ref().map_or(0, |anchors| table_bytes(anchors));
        lock(&self.anchors).insert(chapter_index, found, heap, ANCHOR_BYTES);
    }

    /// 章の区切りの範囲の表。無ければ `make` で作る。[`AnchorTable::anchors`] と同じく、
    /// 読み直せる失敗と取り消しは覚えない。
    pub(crate) fn spans(
        &self,
        chapter_index: usize,
        make: impl FnOnce() -> Result<Arc<crate::media_overlay::Spans>>,
    ) -> Result<Arc<crate::media_overlay::Spans>> {
        let known = lock(&self.spans).get(chapter_index);
        if let Some(known) = known {
            return known;
        }
        let found = crate::book::guard(make).map_err(|error| error.in_chapter(chapter_index));
        if found.as_ref().is_err_and(|error| !is_lasting(error)) {
            return found;
        }
        let heap = found.as_ref().map_or(0, |spans| table_bytes(spans));
        lock(&self.spans).insert(chapter_index, found.clone(), heap, ANCHOR_BYTES);
        found
    }

    /// 録音の区切りを引く表。本ごとに 1 度作る。
    pub(crate) fn overlay_index(&self, overlays: &[MediaOverlay]) -> Arc<OverlayIndex> {
        Arc::clone(
            lock(&self.overlay_index).get_or_insert_with(|| Arc::new(OverlayIndex::new(overlays))),
        )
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
        if made.as_ref().is_err_and(|error| !is_lasting(error)) {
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
        let table = |name: &str| Arc::new(HashMap::from([(name.to_string(), 0)]));
        let put = |memo: &mut Memo<Anchors>, index, name: &str, limit| {
            let found = table(name);
            let heap = table_bytes(&found);
            memo.insert(index, Ok(found), heap, limit);
        };
        let mut memo = Memo::default();
        put(&mut memo, 0, "a", usize::MAX);
        let one = memo.bytes;
        let limit = one * 2;
        put(&mut memo, 1, "b", limit);
        assert!(memo.get(0).is_some());
        put(&mut memo, 2, "c", limit);
        assert!(memo.get(1).is_none());
        assert!(memo.get(0).is_some() && memo.get(2).is_some());
        assert_eq!(memo.bytes, limit);
        // 1 つで上限を超える表も、入れた直後は残す。
        put(&mut memo, 3, "d", 1);
        assert_eq!(memo.chapters.len(), 1);
        assert_eq!(memo.bytes, one);
    }

    /// 録音の区切りの範囲の表も、`id` の表と同じ上限で古い章から捨てる。
    #[test]
    fn the_tables_of_clip_ranges_are_dropped_over_the_limit() {
        let table = AnchorTable::default();
        for chapter in 0..8 {
            let spans = HashMap::from([("x".repeat(ANCHOR_BYTES / 4), (0, 0))]);
            table.spans(chapter, || Ok(Arc::new(spans))).unwrap();
        }
        let memo = lock(&table.spans);
        assert!(memo.chapters.len() < 4, "{}", memo.chapters.len());
        assert!(memo.bytes <= ANCHOR_BYTES);
    }
}
