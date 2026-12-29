//! 章の読み（本文と CFI の対応）の、本ごとの上限つきの覚え。
//!
//! 読みの入力は章の `xhtml` と `href` だけで、本の CSS や設定に依らない。依る形にするなら、
//! [`Source`] にそれも持たせる。
//!
//! 本の中身は作った後に変わらないので、章の番号だけで引ける。
//! (テストは章を書き換えられる。書き換える口が覚えを空にする。)

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::book::Book;
use crate::cfi::ChapterMap;
use crate::error::Result;

/// 覚えに使ってよいバイト数（見積もり）。
pub(crate) const CHAPTER_CACHE_BYTES: usize = 16 << 20;

/// 1 つの章の項目の上限。[`CHAPTER_CACHE_BYTES`] を超える章も、この大きさまでは最後に使った 1 章
/// として持つ。これより大きい章は持たない。
const LARGEST_ENTRY_BYTES: usize = 64 << 20;

/// 項目 1 つの決まった分（表の席、参照の数、項目そのもの、割り当ての端数）の見積もり。
const ENTRY_BYTES: usize = 256;

#[derive(Clone, Copy)]
struct Limits {
    total: usize,
    largest: usize,
}

const LIMITS: Limits = Limits {
    total: CHAPTER_CACHE_BYTES,
    largest: LARGEST_ENTRY_BYTES,
};

/// 覚えへの入れ方。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Admit {
    /// 空きを作って入れる。
    Evict,
    /// 空きがあるときだけ入れる。本の全部の章をなめる読みは、これにする。順に入れては捨てると、
    /// よく使う章の項目まで追い出すため。
    IfRoom,
}

/// 1 つの章について持つ物。CFI の対応は本文を持つので、`text` はそれと同じ物を指す。
#[derive(Clone)]
struct Entry {
    text: Option<Arc<str>>,
    map: Option<Arc<ChapterMap>>,
    bytes: usize,
    used: u64,
}

#[derive(Default)]
struct Entries {
    chapters: HashMap<usize, Entry>,
    bytes: usize,
    clock: u64,
}

impl Entries {
    fn remove(&mut self, index: usize) -> Option<Entry> {
        let entry = self.chapters.remove(&index)?;
        self.bytes -= entry.bytes;
        Some(entry)
    }

    /// `index` の項目を置き換えて `bytes` の項目を入れても、ほかを捨てずに収まるか。
    fn has_room(&self, index: usize, bytes: usize, limits: Limits) -> bool {
        let replaced = self.chapters.get(&index).map_or(0, |entry| entry.bytes);
        self.bytes - replaced + bytes <= limits.total
    }

    /// 返すのは、表から外した項目と、入れなかった項目。大きい項目の解放は重いので、呼ぶ側が鍵を
    /// 放してから捨てる。
    ///
    /// 全体の上限を超える項目は、ほかを全部捨てて 1 つだけ持つ。
    #[must_use]
    fn insert(
        &mut self,
        index: usize,
        mut entry: Entry,
        admit: Admit,
        limits: Limits,
    ) -> Vec<Entry> {
        // 同じ章を同時に読んだときに、本文だけの項目で対応を持つ項目を上書きしない。
        let keeps_map = entry.map.is_none()
            && self
                .chapters
                .get(&index)
                .is_some_and(|held| held.map.is_some());
        if keeps_map
            || entry.bytes > limits.largest
            || (admit == Admit::IfRoom && !self.has_room(index, entry.bytes, limits))
        {
            return vec![entry];
        }
        let mut out: Vec<Entry> = self.remove(index).into_iter().collect();
        while self.bytes + entry.bytes > limits.total {
            let Some(oldest) = self
                .chapters
                .iter()
                .min_by_key(|(_, entry)| entry.used)
                .map(|(&index, _)| index)
            else {
                break;
            };
            out.extend(self.remove(oldest));
        }
        self.clock += 1;
        entry.used = self.clock;
        self.bytes += entry.bytes;
        self.chapters.insert(index, entry);
        out
    }
}

/// [`Book`] が持つ覚え。写した本（`Clone`）は空から始める。
#[derive(Default)]
pub(crate) struct ChapterCache(Mutex<Entries>);

impl Clone for ChapterCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl std::fmt::Debug for ChapterCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ChapterCache")
    }
}

impl ChapterCache {
    fn lock(&self) -> MutexGuard<'_, Entries> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 覚えた章を全部手放す。
    pub(crate) fn release(&self) {
        // 鍵を放してから捨てる。
        let released = std::mem::take(&mut *self.lock());
        drop(released);
    }

    fn put(&self, index: usize, entry: Entry, admit: Admit) {
        let removed = self.lock().insert(index, entry, admit, LIMITS);
        // 鍵を放してから捨てる。
        drop(removed);
    }

    /// `index` の章の項目。
    fn get(&self, index: usize) -> Option<Entry> {
        let mut entries = self.lock();
        entries.clock += 1;
        let clock = entries.clock;
        let entry = entries.chapters.get_mut(&index)?;
        entry.used = clock;
        Some(entry.clone())
    }

    /// 章の本文。覚えに無ければ `read` で読む。読めなければ何も覚えない。
    pub(crate) fn text(
        &self,
        index: usize,
        admit: Admit,
        read: impl FnOnce() -> Result<String>,
    ) -> Result<Arc<str>> {
        if let Some(text) = self.get(index).and_then(|entry| entry.text) {
            return Ok(text);
        }
        let text: Arc<str> = Arc::from(read()?);
        let entry = Entry {
            bytes: ENTRY_BYTES + text.len(),
            text: Some(Arc::clone(&text)),
            map: None,
            used: 0,
        };
        self.put(index, entry, admit);
        Ok(text)
    }

    /// 章の CFI の対応。覚えに無ければ `build` で作る。`build` には、覚えている本文を渡す。
    pub(crate) fn map(
        &self,
        index: usize,
        build: impl FnOnce(Option<Arc<str>>) -> Result<ChapterMap>,
    ) -> Result<Arc<ChapterMap>> {
        let known = self.get(index);
        if let Some(map) = known.as_ref().and_then(|entry| entry.map.clone()) {
            return Ok(map);
        }
        let text = known.and_then(|entry| entry.text);
        let map = Arc::new(build(text.clone())?);
        // 章の XHTML は本と分け合うので、数えない。
        let bytes = ENTRY_BYTES + map.heap_bytes();
        let entry = Entry {
            // 覚えた本文があれば、置き換えない。対応の読みと同じなら、対応も同じ物を持つ。
            text: Some(text.unwrap_or_else(|| map.text())),
            map: Some(Arc::clone(&map)),
            bytes,
            used: 0,
        };
        self.put(index, entry, Admit::Evict);
        Ok(map)
    }
}

impl Book {
    /// `chapter_plain_text` と同じ本文を、覚えを通して得る。章が無ければ `Ok(None)`。
    pub(crate) fn cached_text(&self, index: usize, admit: Admit) -> Result<Option<Arc<str>>> {
        let Some(chapter) = self.chapters.get(index) else {
            return Ok(None);
        };
        if let Some(handle) = self.chapter(index) {
            handle.xhtml_str()?;
        }
        self.chapter_cache()
            .text(index, admit, || {
                crate::book::try_chapter_plain_text(chapter)
            })
            .map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{ChapterPart, Inner};
    use crate::location::{BookPosition, CharOffset};

    const SMALL: Limits = Limits {
        total: 100,
        largest: 200,
    };

    fn entry(bytes: usize) -> Entry {
        Entry {
            text: None,
            map: None,
            bytes,
            used: 0,
        }
    }

    fn put(entries: &mut Entries, index: usize, bytes: usize, admit: Admit) {
        drop(entries.insert(index, entry(bytes), admit, SMALL));
    }

    fn held(entries: &Entries) -> Vec<usize> {
        let mut held: Vec<usize> = entries.chapters.keys().copied().collect();
        held.sort_unstable();
        held
    }

    #[test]
    fn the_entry_used_longest_ago_goes_first_and_a_sweep_puts_nothing_out() {
        let mut entries = Entries::default();
        put(&mut entries, 0, 40, Admit::Evict);
        put(&mut entries, 1, 40, Admit::Evict);
        put(&mut entries, 2, 40, Admit::IfRoom);
        assert_eq!(held(&entries), [0, 1]);
        entries.clock += 1;
        entries.chapters.get_mut(&0).unwrap().used = entries.clock;
        put(&mut entries, 2, 40, Admit::Evict);
        assert_eq!(held(&entries), [0, 2]);
        assert_eq!(entries.bytes, 80);
    }

    #[test]
    fn a_chapter_over_the_limit_is_the_only_one_held() {
        let mut entries = Entries::default();
        put(&mut entries, 0, 40, Admit::Evict);
        // 本の全部をなめる読みは、大きい章を入れない。
        put(&mut entries, 1, 150, Admit::IfRoom);
        assert_eq!(held(&entries), [0]);
        put(&mut entries, 1, 150, Admit::Evict);
        assert_eq!(held(&entries), [1]);
        put(&mut entries, 2, 40, Admit::IfRoom);
        assert_eq!(held(&entries), [1]);
        // 持てないほど大きい項目は入れず、同じ章の今の項目も残す。
        put(&mut entries, 1, 201, Admit::Evict);
        assert_eq!(held(&entries), [1]);
        assert_eq!(entries.bytes, 150);
        put(&mut entries, 2, 40, Admit::Evict);
        assert_eq!(held(&entries), [2]);
    }

    fn chapter(number: usize, body: &str) -> ChapterPart {
        ChapterPart {
            href: format!("{number}.xhtml"),
            xhtml: format!("<html><head></head><body>{body}</body></html>").into(),
            spine_index: number,
            ..Default::default()
        }
    }

    fn book_of(chapters: Vec<ChapterPart>) -> Book {
        Inner {
            chapters,
            ..Default::default()
        }
        .into_test_book()
    }

    /// 覚えのある本の、本文と CFI の答えが、覚えの無い写しと同じ。
    fn assert_reads_as_a_fresh_copy(book: &Book, index: usize) {
        let fresh = book.clone();
        assert_eq!(
            book.cached_text(index, Admit::Evict).unwrap(),
            fresh.cached_text(index, Admit::Evict).unwrap()
        );
        let at = BookPosition::new(index, CharOffset::new(3));
        let cfi = fresh.cfi_for_position(at).unwrap().unwrap();
        assert_eq!(book.cfi_for_position(at).unwrap().as_ref(), Some(&cfi));
        assert_eq!(book.resolve_cfi(&cfi).unwrap(), at);
    }

    /// 空白の決まりが効く章でも、本文を先に覚えた本と CFI の対応を先に作った本のどちらも、
    /// 本文と CFI の答えが覚えの無い読みと同じ。
    #[test]
    fn the_held_text_and_cfis_follow_the_rules_for_white_space() {
        let bodies = [
            "<p>hello\nworld\ttab\r\nend</p>",
            "<p>  lead  and   trail  </p>\n  <p>\n朝の\n海辺\n</p>",
            "<pre>a\n  b\tc</pre><textarea>x\ny</textarea><p>a <span> b </span> c</p>",
            "<p><ruby>漢\n<rt>か ん</rt></ruby>\nword<br/>\nnext</p><p>a<![CDATA[\n b ]]>c &#10; d</p>",
        ];
        for body in bodies {
            let fresh = book_of(vec![chapter(0, body)]);
            let expected = crate::book::chapter_plain_text(&fresh.chapters[0]);
            let text_first = fresh.clone();
            assert_eq!(
                *text_first.cached_text(0, Admit::Evict).unwrap().unwrap(),
                expected
            );
            let map_first = fresh.clone();
            map_first
                .cfi_for_position(BookPosition::new(0, CharOffset::new(0)))
                .unwrap();
            assert_eq!(
                *map_first.cached_text(0, Admit::Evict).unwrap().unwrap(),
                expected
            );
            for offset in 0..=expected.chars().count() {
                let at = BookPosition::new(0, CharOffset::new(offset));
                let cfi = fresh.clone().cfi_for_position(at).unwrap();
                assert_eq!(
                    text_first.cfi_for_position(at).unwrap(),
                    cfi,
                    "{body:?} {offset}"
                );
                assert_eq!(
                    map_first.cfi_for_position(at).unwrap(),
                    cfi,
                    "{body:?} {offset}"
                );
                let Some(cfi) = cfi else { continue };
                let resolved = fresh.clone().resolve_cfi(&cfi).ok();
                assert_eq!(text_first.resolve_cfi(&cfi).ok(), resolved, "{cfi}");
                assert_eq!(map_first.resolve_cfi(&cfi).ok(), resolved, "{cfi}");
            }
        }
    }

    /// 覚えは章の番号で引くので、テストで章を書き換える口は覚えを空にする。
    #[test]
    fn a_chapter_rewritten_by_a_test_is_read_again() {
        let mut book = book_of(vec![chapter(0, "<p>朝の海辺</p>")]);
        let text = |book: &Book| book.cached_text(0, Admit::Evict).unwrap().unwrap();
        let first = text(&book);
        assert!(Arc::ptr_eq(&first, &text(&book)));
        assert_reads_as_a_fresh_copy(&book, 0);
        book.chapters[0] = chapter(0, "<p>夜の山道</p>");
        assert_eq!(&*text(&book), "夜の山道");
        assert_reads_as_a_fresh_copy(&book, 0);
    }

    #[test]
    fn the_xhtml_of_a_chapter_is_shared_with_the_book() {
        let book = book_of(vec![chapter(0, "<p>朝の海辺</p>")]);
        let xhtml = book.chapter(0).unwrap().xhtml().unwrap();
        assert!(Arc::ptr_eq(&xhtml, &book.chapters[0].xhtml));
    }
}
