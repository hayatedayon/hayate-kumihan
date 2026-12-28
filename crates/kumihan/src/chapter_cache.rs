//! 章の読み（本文と CFI の対応）の、本ごとの上限つきの覚え。
//!
//! 読みの入力は章の `xhtml` と `href` だけで、本の CSS や設定に依らない。依る形にするなら、
//! [`Source`] にそれも持たせる。
//!
//! 章は公開の欄（`Book::chapters`、`Chapter::xhtml`）で、呼ぶ側がいつでも書き換えられる。
//! 項目は作ったときの章の写しを持ち、引くたびに今の章と中身を比べる（[`Source::is_of`]）。
//! 章の本文を非公開にしたら、写しと中身の比べは要らなくなる。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::book::{Book, ChapterPart};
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

/// 項目を作ったときの章の写し。CFI の対応は、区画の字をここから読む。
#[derive(PartialEq, Eq)]
pub(crate) struct Source {
    /// `xhtml` の後ろに `href` を続けた物。
    written: Box<str>,
    xhtml_len: usize,
}

impl Source {
    pub(crate) fn of(chapter: &ChapterPart) -> Self {
        let mut written = String::with_capacity(chapter.xhtml.len() + chapter.href.len());
        written.push_str(&chapter.xhtml);
        written.push_str(&chapter.href);
        Self {
            written: written.into_boxed_str(),
            xhtml_len: chapter.xhtml.len(),
        }
    }

    pub(crate) fn xhtml(&self) -> &str {
        &self.written[..self.xhtml_len]
    }

    /// 章が項目を作ったときのままか。長さと `href` を先に見て、同じなら中身を比べる。
    fn is_of(&self, chapter: &ChapterPart) -> bool {
        if self.xhtml_len != chapter.xhtml.len() {
            return false;
        }
        let (xhtml, href) = self.written.split_at(self.xhtml_len);
        *href == *chapter.href && *xhtml == *chapter.xhtml
    }

    /// `chapter` の項目のうち、読みの結果でない分の見積もり。写しを作る前に分かる。
    fn bytes(chapter: &ChapterPart) -> usize {
        chapter.xhtml.len() + chapter.href.len() + ENTRY_BYTES
    }
}

/// 1 つの章について持つ物。CFI の対応は本文を持つので、`text` はそれと同じ物を指す。
#[derive(Clone)]
struct Entry {
    source: Arc<Source>,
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
                .is_some_and(|held| held.map.is_some() && held.source == entry.source);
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

    /// `index` の章の、今の章と中身が同じ項目。比べる間は鍵を持たない。
    fn get(&self, index: usize, chapter: &ChapterPart) -> Option<Entry> {
        let entry = {
            let mut entries = self.lock();
            entries.clock += 1;
            let clock = entries.clock;
            let entry = entries.chapters.get_mut(&index)?;
            entry.used = clock;
            entry.clone()
        };
        entry.source.is_of(chapter).then_some(entry)
    }

    /// 章の本文。覚えに無ければ `read` で読む。読めなければ何も覚えない。
    pub(crate) fn text(
        &self,
        index: usize,
        chapter: &ChapterPart,
        admit: Admit,
        read: impl FnOnce() -> Result<String>,
    ) -> Result<Arc<str>> {
        let known = self.get(index, chapter);
        if let Some(text) = known.as_ref().and_then(|entry| entry.text.clone()) {
            return Ok(text);
        }
        let text: Arc<str> = Arc::from(read()?);
        let bytes = Source::bytes(chapter) + text.len();
        // 持てないと分かれば、章の写しを作らない。
        if bytes > LIMITS.largest
            || (admit == Admit::IfRoom && !self.lock().has_room(index, bytes, LIMITS))
        {
            return Ok(text);
        }
        let entry = Entry {
            source: Arc::new(Source::of(chapter)),
            text: Some(Arc::clone(&text)),
            map: None,
            bytes,
            used: 0,
        };
        self.put(index, entry, admit);
        Ok(text)
    }

    /// 章の CFI の対応。覚えに無ければ `build` で作る。`build` には、覚えている本文を渡す。
    pub(crate) fn map(
        &self,
        index: usize,
        chapter: &ChapterPart,
        build: impl FnOnce(Option<Arc<Source>>, Option<Arc<str>>) -> Result<ChapterMap>,
    ) -> Result<Arc<ChapterMap>> {
        let known = self.get(index, chapter);
        if let Some(map) = known.as_ref().and_then(|entry| entry.map.clone()) {
            return Ok(map);
        }
        let text = known.as_ref().and_then(|entry| entry.text.clone());
        let map = Arc::new(build(known.map(|entry| entry.source), text.clone())?);
        // 対応も指す章の写しは、ここで 1 回だけ数える。
        let bytes = Source::bytes(chapter) + map.heap_bytes();
        if bytes > LIMITS.largest {
            return Ok(map);
        }
        let entry = Entry {
            source: map.source(),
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
            .text(index, chapter, admit, || {
                crate::book::try_chapter_plain_text(chapter)
            })
            .map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::Inner;
    use crate::location::{BookPosition, CharOffset};

    const SMALL: Limits = Limits {
        total: 100,
        largest: 200,
    };

    fn entry(bytes: usize) -> Entry {
        Entry {
            source: Arc::new(Source {
                written: "".into(),
                xhtml_len: 0,
            }),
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
            xhtml: format!("<html><head></head><body>{body}</body></html>"),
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

    #[test]
    fn a_chapter_changed_in_place_is_read_again() {
        let mut book = book_of(vec![chapter(0, "<p>朝の海辺</p>")]);
        let text = |book: &Book| book.cached_text(0, Admit::Evict).unwrap().unwrap();
        let first = text(&book);
        assert!(Arc::ptr_eq(&first, &text(&book)));
        assert_reads_as_a_fresh_copy(&book, 0);
        let before = book
            .cfi_for_position(BookPosition::new(0, CharOffset::new(3)))
            .unwrap();
        // 同じ場所の、同じ長さの書き換え。
        let at = book.chapters[0].xhtml.as_ptr();
        let from = book.chapters[0].xhtml.find('朝').unwrap();
        book.chapters[0]
            .xhtml
            .replace_range(from..from + "朝".len(), "夜");
        assert_eq!(book.chapters[0].xhtml.as_ptr(), at);
        assert_eq!(&*text(&book), "夜の海辺");
        assert_reads_as_a_fresh_copy(&book, 0);
        let after = book
            .cfi_for_position(BookPosition::new(0, CharOffset::new(3)))
            .unwrap();
        assert_ne!(before, after, "the CFI asserts the new text");
    }

    #[test]
    fn a_chapter_whose_href_changed_or_moved_is_read_again() {
        let mut book = book_of(vec![
            chapter(0, "<p>朝の海辺</p>"),
            chapter(1, "<p>夜の山道</p>"),
        ]);
        let first = book.cached_text(0, Admit::Evict).unwrap().unwrap();
        book.chapters[0].href = "a.xhtml".to_string();
        assert!(!Arc::ptr_eq(
            &first,
            &book.cached_text(0, Admit::Evict).unwrap().unwrap()
        ));
        assert_reads_as_a_fresh_copy(&book, 1);
        // 章を前に足すと、番号がずれる。
        book.chapters.insert(0, chapter(2, "<p>昼の川原</p>"));
        for index in 0..3 {
            assert_reads_as_a_fresh_copy(&book, index);
        }
    }
}
