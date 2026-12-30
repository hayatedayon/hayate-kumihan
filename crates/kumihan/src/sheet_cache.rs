//! 解析した CSS の控え。同じ CSS は 1 度だけ解析して、章と組版の間で使い回す。
//!
//! 鍵は CSS の文字列と、重ねる利用者のスタイルシートの文字列。解析の結果はこの 2 つだけで決まり、
//! 照合の間にも書き換わらない。控えは 2 段で、本が持つ表と組版 1 回の表がある。どちらも上限を
//! 超えると古いものから捨て、組版 1 回の表はその回で終わる。

use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

use crate::css::StyleSheet;

/// 本が持つ控えの本数の上限。
const MAX_SHEETS: usize = 32;

/// 控えの、解析結果の大きさの見積もりの合計の上限（バイト）。本の表は、これより大きい 1 本を
/// 入れない。
const MAX_KEPT_BYTES: usize = 32 * 1024 * 1024;

/// 解析結果の大きさの見積もりで、元の CSS の 1 バイトに当てる量。ふつうの規則が並ぶ CSS の
/// 結果は元の 10〜13 倍で、これに確保の管理の分を足した値。
const BYTES_PER_SOURCE_BYTE: usize = 16;

/// 見積もりで、セレクタか中の指定 1 つ（`,`・`{`・`[`・`(` の数）に足す量。短いセレクタを並べた CSS は、
/// 1 バイトあたりの量だけでは 3 倍ほど足りない。
const BYTES_PER_SELECTOR: usize = 96;

/// 組版 1 回の表の本数の上限。引くたびに並びを探すので、短いシートを多く持つ本でも長くしない。
const MAX_RUN_SHEETS: usize = 1024;

/// 空の CSS の結果も持つ分。
const BYTES_PER_SHEET: usize = 4 * 1024;

/// CSS `text` の解析結果の大きさの見積もりのうち、中身に比例する分（バイト）。
fn parsed_cost(text: &str) -> usize {
    let selectors = text
        .bytes()
        .filter(|&b| matches!(b, b',' | b'{' | b'[' | b'('))
        .count();
    text.len()
        .saturating_mul(BYTES_PER_SOURCE_BYTE)
        .saturating_add(selectors.saturating_mul(BYTES_PER_SELECTOR))
}

/// 本の章が読む違うシートの本数と、解析結果の見積もりの合計。
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct SheetTotals {
    count: usize,
    cost: usize,
}

impl SheetTotals {
    /// `chapters` の章と、本全体の CSS を数える。同じ中身は 1 本。
    pub(crate) fn of(chapters: &[Option<Arc<CssText>>], book_css: &str) -> Self {
        let mut seen: HashMap<*const CssText, &CssText> = HashMap::new();
        for css in chapters.iter().flatten() {
            seen.entry(Arc::as_ptr(css)).or_insert(css);
        }
        let mut totals = Self {
            count: seen.len(),
            cost: seen.values().map(|css| css.cost).sum(),
        };
        if !seen.values().any(|css| &***css == book_css) {
            totals.count += 1;
            totals.cost = totals.cost.saturating_add(parsed_cost(book_css));
        }
        totals
    }

    /// 利用者のシート `user` を重ねると、全部は本の表に入りきらないか。利用者のシートの解析結果は
    /// 1 つを分け合うので、1 度だけ数える。
    pub(crate) fn overflow(&self, user: Option<&str>) -> bool {
        self.count > MAX_SHEETS
            || self
                .count
                .saturating_mul(BYTES_PER_SHEET)
                .saturating_add(self.cost)
                .saturating_add(user.map_or(0, parsed_cost))
                > MAX_KEPT_BYTES
    }
}

/// CSS の文字列と、その指紋。同じ中身の章は 1 つを分け合う。
#[derive(PartialEq, Eq)]
pub(crate) struct CssText {
    text: Arc<str>,
    hash: u64,
    /// 解析結果の見積もりのうち、中身に比例する分。
    cost: usize,
    /// 2 つ以上の章がこの CSS を読む。
    repeated: bool,
}

impl CssText {
    fn new(text: impl Into<Arc<str>>, repeated: bool) -> Self {
        let text = text.into();
        Self {
            hash: hash_of(&text),
            cost: parsed_cost(&text),
            text,
            repeated,
        }
    }

    /// 章ごとの CSS を、同じ中身は 1 つにまとめる。
    /// `under` は章の解析結果が一緒に持つ CSS（無ければ空）で、大きさの見積もりに足す。
    pub(crate) fn shared_over(
        texts: Vec<Option<Arc<str>>>,
        under: &str,
    ) -> Vec<Option<Arc<CssText>>> {
        let under = if under.is_empty() {
            0
        } else {
            parsed_cost(under)
        };
        let mut count: HashMap<&str, usize> = HashMap::new();
        for text in texts.iter().flatten() {
            *count.entry(text).or_default() += 1;
        }
        let mut made: HashMap<&str, Arc<CssText>> = HashMap::new();
        texts
            .iter()
            .map(|text| {
                let shared = text.as_ref()?;
                let text: &str = shared;
                let one = made.entry(text).or_insert_with(|| {
                    let mut css = Self::new(Arc::clone(shared), count[text] > 1);
                    css.cost = css.cost.saturating_add(under);
                    Arc::new(css)
                });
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

    /// 表に入れる CSS の写し。
    fn css(self) -> Arc<CssText> {
        match self {
            Self::Book(text) => Arc::new(CssText::new(text, true)),
            Self::Chapter(css) => Arc::clone(css),
        }
    }
}

struct Entry {
    css: Arc<CssText>,
    user: Option<Arc<str>>,
    slot: Slot,
}

impl Entry {
    fn shared(&self) -> (Slot, Arc<CssText>) {
        (Arc::clone(&self.slot), Arc::clone(&self.css))
    }

    /// 利用者のシートの分を除く大きさ。
    fn bytes(&self) -> usize {
        BYTES_PER_SHEET.saturating_add(self.css.cost)
    }
}

#[derive(Default)]
struct Table {
    entries: HashMap<u64, Vec<Entry>>,
    /// 古い順の指紋。
    order: VecDeque<(u64, Slot)>,
    bytes: usize,
    /// 重ねている利用者のシートと、それを持つ入れ物の数。大きさはシートごとに 1 度だけ数える。
    users: HashMap<Arc<str>, usize>,
}

impl Table {
    fn find(&self, hash: u64, text: &str, user: Option<&str>) -> Option<&Entry> {
        // 指紋で絞ってから中身を比べる（同じ文字列は番地で済む）。
        let same = |a: &str, b: &str| std::ptr::eq(a, b) || a == b;
        self.entries.get(&hash)?.iter().find(|entry| {
            same(&entry.css, text)
                && match (entry.user.as_deref(), user) {
                    (Some(a), Some(b)) => same(a, b),
                    (a, b) => a.is_none() && b.is_none(),
                }
        })
    }

    /// `entry` を入れる。本数か見積もりの合計が上限を超える分は、古い物から捨てる。
    /// 1 本だけで上限を超える物は、ほかを捨てて入れる。捨てた物は返すので、呼ぶ側は錠を
    /// 手放してから落とす（解析結果の解放は重く、ほかの働き手を待たせる）。
    #[must_use]
    fn keep(&mut self, hash: u64, entry: Entry, max_entries: usize) -> Vec<Entry> {
        let mut dropped = Vec::new();
        while !self.order.is_empty()
            && (self.order.len() >= max_entries
                || self.bytes + entry.bytes() + self.added_by_user(entry.user.as_ref())
                    > MAX_KEPT_BYTES)
        {
            dropped.extend(self.drop_oldest());
        }
        self.bytes += entry.bytes() + self.added_by_user(entry.user.as_ref());
        if let Some(user) = &entry.user {
            *self.users.entry(Arc::clone(user)).or_insert(0) += 1;
        }
        self.order.push_back((hash, Arc::clone(&entry.slot)));
        self.entries.entry(hash).or_default().push(entry);
        dropped
    }

    /// `user` を重ねた入れ物を足すと、利用者のシートの分として増える大きさ。
    fn added_by_user(&self, user: Option<&Arc<str>>) -> usize {
        user.filter(|user| !self.users.contains_key(*user))
            .map_or(0, |user| parsed_cost(user))
    }

    /// 引いた物を、いちばん新しい物にする。
    fn touch(&mut self, slot: &Slot) {
        // 続けて引く物は新しい側にあるので、後ろから探す。
        if let Some(at) = self.order.iter().rposition(|(_, s)| Arc::ptr_eq(s, slot)) {
            if let Some(used) = self.order.remove(at) {
                self.order.push_back(used);
            }
        }
    }

    /// いちばん古い物を表から外して返す。
    fn drop_oldest(&mut self) -> Option<Entry> {
        let (hash, slot) = self.order.pop_front()?;
        let bucket = self.entries.get_mut(&hash)?;
        let at = bucket.iter().position(|e| Arc::ptr_eq(&e.slot, &slot))?;
        let entry = bucket.swap_remove(at);
        self.bytes -= entry.bytes();
        if let Some(user) = &entry.user {
            if let Some(holders) = self.users.get_mut(user) {
                *holders -= 1;
                if *holders == 0 {
                    self.users.remove(user);
                    self.bytes -= parsed_cost(user);
                }
            }
        }
        if bucket.is_empty() {
            self.entries.remove(&hash);
        }
        Some(entry)
    }
}

/// 解析した CSS の表。
#[derive(Default)]
pub(crate) struct SheetCache {
    table: Mutex<Table>,
    /// 解析した利用者のシート。どれかの結果が使っている間は、次の呼び出しもそれを重ねる。
    users: Mutex<Vec<(Arc<str>, Weak<StyleSheet>)>>,
    /// この表を本の表にして引き、解析した回数。
    #[cfg(test)]
    parsed: std::sync::atomic::AtomicUsize,
}

impl SheetCache {
    fn lock(&self) -> std::sync::MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 覚えた解析結果を全部手放す。組んでいる最中の組版は、自分の分を持ち続ける。
    pub(crate) fn release(&self) {
        // 鍵を放してから捨てる。
        let released = (
            std::mem::take(&mut *self.lock()),
            std::mem::take(&mut *self.users.lock().unwrap_or_else(PoisonError::into_inner)),
        );
        drop(released);
    }

    /// 利用者のシート `text` の解析結果。使われている物があれば、それを返す。
    pub(crate) fn user_sheet(&self, text: &Arc<str>) -> Arc<StyleSheet> {
        let mut users = self.users.lock().unwrap_or_else(PoisonError::into_inner);
        users.retain(|(_, sheet)| sheet.strong_count() > 0);
        let found = users
            .iter()
            .find(|(known, _)| known == text)
            .and_then(|(_, sheet)| sheet.upgrade());
        found.unwrap_or_else(|| {
            let sheet = Arc::new(StyleSheet::parse_user(text));
            users.push((Arc::clone(text), Arc::downgrade(&sheet)));
            sheet
        })
    }

    /// 本の表から引く。無ければ入れる。上限を超える 1 本は入れずに返す。CSS の写しも返し、
    /// 組版 1 回の表はそれを使う（本全体の CSS を組版のたびに写して数え直さない）。
    fn kept(&self, hash: u64, source: Source<'_>, user: Option<&Arc<str>>) -> (Slot, Arc<CssText>) {
        let text = source.text();
        // 表から外した物は、錠を手放したあとで落とす（`table` より前に宣言する）。
        let _dropped;
        let mut table = self.lock();
        if let Some((slot, css)) = table
            .find(hash, text, user.map(|u| &**u))
            .map(Entry::shared)
        {
            table.touch(&slot);
            return (slot, css);
        }
        let slot = Slot::default();
        let css = source.css();
        let entry = entry(Arc::clone(&css), user, &slot);
        if entry.bytes() > MAX_KEPT_BYTES {
            return (slot, css);
        }
        _dropped = table.keep(hash, entry, MAX_SHEETS);
        (slot, css)
    }

    /// `source` を解析した結果。`self` は組版 1 回の表で、`book` は本の表。`keep_single` が
    /// `false` なら、1 章だけが読むシートは本の表から引くだけで入れない。ほかの章も読む
    /// CSS は、本の表から捨てられても持つ（見積もりの合計が上限を超えたら、古い物から捨てる）。
    pub(crate) fn sheet(
        &self,
        book: &SheetCache,
        source: Source<'_>,
        user: Option<&Arc<str>>,
        keep_single: bool,
        parse: impl FnOnce() -> StyleSheet,
    ) -> Arc<StyleSheet> {
        let (hash, repeated) = match source {
            Source::Book(text) => (hash_of(text), true),
            Source::Chapter(css) => (css.hash, css.repeated),
        };
        let user_text = user.map(|u| &**u);
        let slot = if repeated {
            let found = {
                let mut table = self.lock();
                let found = table
                    .find(hash, source.text(), user_text)
                    .map(|entry| Arc::clone(&entry.slot));
                if let Some(slot) = &found {
                    table.touch(slot);
                }
                found
            };
            found.unwrap_or_else(|| {
                let (slot, css) = book.kept(hash, source, user);
                let (slot, _dropped) = {
                    let mut table = self.lock();
                    // ほかのスレッドが先に入れていれば、そちらを使う。
                    match table.find(hash, source.text(), user_text) {
                        Some(found) => (Arc::clone(&found.slot), Vec::new()),
                        None => {
                            let entry = entry(css, user, &slot);
                            let dropped = table.keep(hash, entry, MAX_RUN_SHEETS);
                            (slot, dropped)
                        }
                    }
                };
                slot
            })
        } else if keep_single {
            book.kept(hash, source, user).0
        } else {
            let table = book.lock();
            let found = table.find(hash, source.text(), user_text);
            found
                .map(|entry| Arc::clone(&entry.slot))
                .unwrap_or_default()
        };
        Arc::clone(slot.get_or_init(|| {
            #[cfg(test)]
            book.parsed
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Arc::new(parse())
        }))
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.lock().entries.values().map(Vec::len).sum()
    }

    #[cfg(test)]
    pub(crate) fn parsed(&self) -> usize {
        self.parsed.load(std::sync::atomic::Ordering::Relaxed)
    }
}

fn entry(css: Arc<CssText>, user: Option<&Arc<str>>, slot: &Slot) -> Entry {
    Entry {
        css,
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
            self.run.sheet(book, source, user.as_ref(), true, || {
                self.parsed.set(self.parsed.get() + 1);
                StyleSheet::parse(source.text())
            })
        }
    }

    fn chapters(texts: &[&str]) -> Vec<Arc<CssText>> {
        CssText::shared_over(texts.iter().map(|t| Some((*t).into())).collect(), "")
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
        let comment = "x".repeat(MAX_KEPT_BYTES / BYTES_PER_SOURCE_BYTE / 4);
        let texts: Vec<String> = (0..8).map(|n| format!(".a{n}{{}}/*{comment}*/")).collect();
        let css = chapters(&texts.iter().map(String::as_str).collect::<Vec<_>>());
        let (book, run) = (SheetCache::default(), Cache::new());
        for one in &css {
            run.get(&book, Source::Chapter(one), None);
        }
        assert_eq!(book.len(), 3);
    }

    #[test]
    fn the_run_drops_the_oldest_sheets_over_the_ceiling() {
        let comment = "x".repeat(MAX_KEPT_BYTES / BYTES_PER_SOURCE_BYTE / 4);
        let texts: Vec<String> = (0..8).map(|n| format!(".a{n}{{}}/*{comment}*/")).collect();
        let twice: Vec<&str> = texts.iter().flat_map(|t| [t.as_str(), t]).collect();
        let css = chapters(&twice);
        let (book, run) = (SheetCache::default(), Cache::new());
        for one in &css {
            run.get(&book, Source::Chapter(one), None);
        }
        assert_eq!((run.parsed.get(), run.run.len()), (8, 3));
    }

    #[test]
    fn a_user_sheet_is_counted_once_however_many_sheets_it_lies_over() {
        let user = format!(
            "/*{}*/",
            "x".repeat(MAX_KEPT_BYTES / BYTES_PER_SOURCE_BYTE / 4)
        );
        let totals = SheetTotals { count: 20, cost: 0 };
        assert!(!totals.overflow(Some(&user)));
        let texts: Vec<String> = (0..8).map(|n| format!(".a{n}{{}}")).collect();
        let css = chapters(&texts.iter().map(String::as_str).collect::<Vec<_>>());
        let (book, run) = (SheetCache::default(), Cache::new());
        let user: Arc<str> = Arc::from(user);
        for one in &css {
            run.run
                .sheet(&book, Source::Chapter(one), Some(&user), true, || {
                    StyleSheet::parse(one)
                });
        }
        assert_eq!(book.len(), 8);
    }

    #[test]
    fn the_run_keeps_a_bounded_number_of_sheets() {
        let texts: Vec<String> = (0..1500).map(|n| format!(".a{n}{{}}")).collect();
        let twice: Vec<&str> = texts.iter().flat_map(|t| [t.as_str(), t]).collect();
        let css = chapters(&twice);
        let (book, run) = (SheetCache::default(), Cache::new());
        for one in &css {
            run.get(&book, Source::Chapter(one), None);
        }
        assert!(run.run.len() <= 1024, "{}", run.run.len());
    }

    #[test]
    fn dense_selectors_count_more_than_their_bytes() {
        let dense = format!("{}{{x:y}}", vec!["a"; 64].join(",")).repeat(1000);
        assert!(parsed_cost(&dense) > 6_500_000);
        // 属性だけのセレクタと、括弧で入れ子にする擬似クラスも数える。
        for one in ["[a]", "()"] {
            let text = one.repeat(1000);
            assert!(
                parsed_cost(&text) >= text.len() * BYTES_PER_SOURCE_BYTE + 96_000,
                "{one}"
            );
        }
    }

    #[test]
    fn css_over_the_ceiling_is_kept_for_the_run_only() {
        let big = format!(
            "p{{}}/*{}*/",
            "x".repeat(MAX_KEPT_BYTES / BYTES_PER_SOURCE_BYTE)
        );
        let css = chapters(&[&big, &big]);
        let (book, run) = (SheetCache::default(), Cache::new());
        run.get(&book, Source::Chapter(&css[0]), None);
        run.get(&book, Source::Chapter(&css[1]), None);
        assert_eq!((run.parsed.get(), book.len()), (1, 0));
    }
}
