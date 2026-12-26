//! 解析した CSS の控え。同じ CSS は 1 度だけ解析して、章と組版の間で使い回す。
//!
//! 鍵は CSS の文字列と、重ねる利用者のスタイルシートの文字列。解析の結果はこの 2 つだけで決まり、
//! 照合の間にも書き換わらない。控えは 2 段で、本が持つ表は上限を超えると古いものから捨て、
//! 組版 1 回の表はその回が終わるまで持つ。

use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use crate::css::StyleSheet;

/// 本が持つ控えの本数の上限。
const MAX_SHEETS: usize = 32;

/// 本が持つ控えの、解析結果の大きさの見積もりの合計の上限（バイト）。これより大きい 1 本は
/// 入れない。
const MAX_KEPT_BYTES: usize = 32 * 1024 * 1024;

/// 解析結果の大きさの見積もり（バイト）。元の CSS が小さくても既定のシートの分があり、大きい
/// シートでは元の CSS の 40 倍ほどになる。
fn estimated_bytes(source_bytes: usize) -> usize {
    source_bytes.saturating_mul(48).saturating_add(160 * 1024)
}

/// CSS の文字列と、その指紋。同じ中身の章は 1 つを分け合う。
#[derive(PartialEq, Eq)]
pub(crate) struct CssText {
    text: Box<str>,
    hash: u64,
    /// 2 つ以上の章がこの CSS を読む。
    repeated: bool,
}

impl CssText {
    fn new(text: impl Into<Box<str>>, repeated: bool) -> Self {
        let text = text.into();
        Self {
            hash: hash_of(&text),
            text,
            repeated,
        }
    }

    /// 章ごとの CSS を、同じ中身は 1 つにまとめる。
    pub(crate) fn shared(texts: Vec<Option<String>>) -> Vec<Option<Arc<CssText>>> {
        let mut count: HashMap<&str, usize> = HashMap::new();
        for text in texts.iter().flatten() {
            *count.entry(text).or_default() += 1;
        }
        let mut made: HashMap<&str, Arc<CssText>> = HashMap::new();
        texts
            .iter()
            .map(|text| {
                let text = text.as_deref()?;
                let one = made
                    .entry(text)
                    .or_insert_with(|| Arc::new(Self::new(text, count[text] > 1)));
                Some(Arc::clone(one))
            })
            .collect()
    }
}

impl std::ops::Deref for CssText {
    type Target = str;

    fn deref(&self) -> &str {
        &self.text
    }
}

impl std::fmt::Debug for CssText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CssText({} bytes)", self.text.len())
    }
}

fn hash_of(text: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// 解析を 1 度だけ走らせる入れ物。
type Slot = Arc<OnceLock<Arc<StyleSheet>>>;

/// 引く CSS。
#[derive(Clone, Copy)]
pub(crate) enum Source<'a> {
    /// 本全体の CSS。
    Book(&'a str),
    /// 章が自分で読むシート。
    Chapter(&'a Arc<CssText>),
}

impl Source<'_> {
    pub(crate) fn text(&self) -> &str {
        match self {
            Self::Book(text) => text,
            Self::Chapter(css) => css,
        }
    }
}

struct Entry {
    css: Arc<CssText>,
    user: Option<Arc<str>>,
    slot: Slot,
}

impl Entry {
    fn bytes(&self) -> usize {
        estimated_bytes(self.css.len() + self.user.as_deref().map_or(0, str::len))
    }
}

#[derive(Default)]
struct Table {
    entries: HashMap<u64, Vec<Entry>>,
    /// 古い順の指紋。上限のある表だけが持つ。
    order: VecDeque<(u64, Slot)>,
    bytes: usize,
}

impl Table {
    fn find(&self, hash: u64, text: &str, user: Option<&str>) -> Option<Slot> {
        // 指紋で絞ってから中身を比べる（同じ文字列は番地で済む）。
        let same = |a: &str, b: &str| std::ptr::eq(a, b) || a == b;
        self.entries
            .get(&hash)?
            .iter()
            .find(|entry| {
                same(&entry.css, text)
                    && match (entry.user.as_deref(), user) {
                        (Some(a), Some(b)) => same(a, b),
                        (a, b) => a.is_none() && b.is_none(),
                    }
            })
            .map(|entry| Arc::clone(&entry.slot))
    }

    fn insert(&mut self, hash: u64, entry: Entry) {
        self.bytes += entry.bytes();
        self.entries.entry(hash).or_default().push(entry);
    }

    fn drop_oldest(&mut self) {
        let Some((hash, slot)) = self.order.pop_front() else {
            return;
        };
        let Some(bucket) = self.entries.get_mut(&hash) else {
            return;
        };
        if let Some(at) = bucket.iter().position(|e| Arc::ptr_eq(&e.slot, &slot)) {
            self.bytes -= bucket.swap_remove(at).bytes();
        }
        if bucket.is_empty() {
            self.entries.remove(&hash);
        }
    }
}

/// 解析した CSS の表。
#[derive(Default)]
pub(crate) struct SheetCache {
    table: Mutex<Table>,
}

impl SheetCache {
    fn lock(&self) -> std::sync::MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 本の表から引く。無ければ入れる。上限を超える 1 本は入れずに返す。
    fn kept(&self, hash: u64, source: Source<'_>, user: Option<&Arc<str>>) -> Slot {
        let text = source.text();
        let mut table = self.lock();
        if let Some(slot) = table.find(hash, text, user.map(|u| &**u)) {
            if let Some(at) = table.order.iter().position(|(_, s)| Arc::ptr_eq(s, &slot)) {
                if let Some(used) = table.order.remove(at) {
                    table.order.push_back(used);
                }
            }
            return slot;
        }
        let slot = Slot::default();
        let bytes = estimated_bytes(text.len() + user.map_or(0, |u| u.len()));
        if bytes > MAX_KEPT_BYTES {
            return slot;
        }
        while table.order.len() >= MAX_SHEETS || table.bytes + bytes > MAX_KEPT_BYTES {
            table.drop_oldest();
        }
        table.order.push_back((hash, Arc::clone(&slot)));
        table.insert(hash, entry(source, user, &slot));
        slot
    }

    /// `source` を解析した結果。`self` は組版 1 回の表で、`book` は本の表。ほかの章も読む
    /// CSS は、本の表から捨てられてもこの回の終わりまで持つ。
    pub(crate) fn sheet(
        &self,
        book: &SheetCache,
        source: Source<'_>,
        user: Option<&Arc<str>>,
        parse: impl FnOnce() -> StyleSheet,
    ) -> Arc<StyleSheet> {
        let (hash, repeated) = match source {
            Source::Book(text) => (hash_of(text), true),
            Source::Chapter(css) => (css.hash, css.repeated),
        };
        let user_text = user.map(|u| &**u);
        let slot = if repeated {
            let found = self.lock().find(hash, source.text(), user_text);
            found.unwrap_or_else(|| {
                let slot = book.kept(hash, source, user);
                let mut table = self.lock();
                // ほかのスレッドが先に入れていれば、そちらを使う。
                table
                    .find(hash, source.text(), user_text)
                    .unwrap_or_else(|| {
                        table.insert(hash, entry(source, user, &slot));
                        slot
                    })
            })
        } else {
            book.kept(hash, source, user)
        };
        Arc::clone(slot.get_or_init(|| Arc::new(parse())))
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.lock().entries.values().map(Vec::len).sum()
    }
}

fn entry(source: Source<'_>, user: Option<&Arc<str>>, slot: &Slot) -> Entry {
    Entry {
        css: match source {
            Source::Book(text) => Arc::new(CssText::new(text, true)),
            Source::Chapter(css) => Arc::clone(css),
        },
        user: user.cloned(),
        slot: Arc::clone(slot),
    }
}

impl std::fmt::Debug for SheetCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SheetCache")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Cache {
        run: SheetCache,
        parsed: std::cell::Cell<usize>,
    }

    impl Cache {
        fn new() -> Self {
            Self {
                run: SheetCache::default(),
                parsed: Default::default(),
            }
        }

        fn get(
            &self,
            book: &SheetCache,
            source: Source<'_>,
            user: Option<&str>,
        ) -> Arc<StyleSheet> {
            let user: Option<Arc<str>> = user.map(Arc::from);
            self.run.sheet(book, source, user.as_ref(), || {
                self.parsed.set(self.parsed.get() + 1);
                StyleSheet::parse(source.text())
            })
        }
    }

    fn chapters(texts: &[&str]) -> Vec<Arc<CssText>> {
        CssText::shared(texts.iter().map(|t| Some((*t).to_string())).collect())
            .into_iter()
            .flatten()
            .collect()
    }

    #[test]
    fn chapters_with_the_same_css_share_one_text_and_one_parse() {
        let css = chapters(&["p{color:red}", "p{color:red}", "p{color:blue}"]);
        assert!(Arc::ptr_eq(&css[0], &css[1]));
        assert!(css[0].repeated && !css[2].repeated);
        let (book, run) = (SheetCache::default(), Cache::new());
        let first = run.get(&book, Source::Chapter(&css[0]), None);
        let second = run.get(&book, Source::Chapter(&css[1]), None);
        assert!(Arc::ptr_eq(&first, &second));
        let next = Cache::new();
        assert!(Arc::ptr_eq(
            &first,
            &next.get(&book, Source::Chapter(&css[0]), None)
        ));
        assert_eq!((run.parsed.get(), next.parsed.get()), (1, 0));
    }

    #[test]
    fn another_user_sheet_is_another_entry() {
        let (book, run) = (SheetCache::default(), Cache::new());
        let plain = run.get(&book, Source::Book("p{}"), None);
        let user = run.get(&book, Source::Book("p{}"), Some("p{color:red}"));
        assert!(!Arc::ptr_eq(&plain, &user));
        assert_eq!((run.parsed.get(), book.len()), (2, 2));
    }

    #[test]
    fn the_book_keeps_a_bounded_number_and_the_run_keeps_what_it_reads_again() {
        let texts: Vec<String> = (0..MAX_SHEETS * 2).map(|n| format!(".a{n}{{}}")).collect();
        let twice: Vec<&str> = texts.iter().chain(&texts).map(String::as_str).collect();
        let css = chapters(&twice);
        let (book, run) = (SheetCache::default(), Cache::new());
        for one in &css {
            run.get(&book, Source::Chapter(one), None);
        }
        assert_eq!(run.parsed.get(), texts.len());
        assert_eq!(book.len(), MAX_SHEETS);
    }

    #[test]
    fn the_run_does_not_hold_a_sheet_that_one_chapter_reads() {
        let css = chapters(&["p{}", "q{}"]);
        let (book, run) = (SheetCache::default(), Cache::new());
        for one in &css {
            run.get(&book, Source::Chapter(one), None);
        }
        assert_eq!(run.run.len(), 0);
    }

    #[test]
    fn large_sheets_are_bounded_by_the_size_they_parse_to() {
        let comment = "x".repeat(MAX_KEPT_BYTES / 48 / 4);
        let texts: Vec<String> = (0..8).map(|n| format!(".a{n}{{}}/*{comment}*/")).collect();
        let css = chapters(&texts.iter().map(String::as_str).collect::<Vec<_>>());
        let (book, run) = (SheetCache::default(), Cache::new());
        for one in &css {
            run.get(&book, Source::Chapter(one), None);
        }
        assert_eq!(book.len(), 3);
    }

    #[test]
    fn css_over_the_ceiling_is_kept_for_the_run_only() {
        let big = format!("p{{}}/*{}*/", "x".repeat(MAX_KEPT_BYTES / 48));
        let css = chapters(&[&big, &big]);
        let (book, run) = (SheetCache::default(), Cache::new());
        run.get(&book, Source::Chapter(&css[0]), None);
        run.get(&book, Source::Chapter(&css[1]), None);
        assert_eq!((run.parsed.get(), book.len()), (1, 0));
    }
}
