//! 整形の呼び出し（行内の要素の境や small-caps）で断片に分かれた欧文の語を、語全体で辞書に引き直し、
//! 切れ目を断片へ配る。

use super::hyphenate::{Dictionaries, WordLang};
use super::{
    is_word_joiner, is_word_letter, word_points, Glyph, GlyphDeco, Item, RunStyle, Shaper,
    WordSplit,
};
use crate::css::Hyphens;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};

/// 項目の番号が `from` より後の並びを捨て、`from` をまたぐ並びは `from` までにする。
pub(super) fn forget_from(runs: &mut Vec<WordRun>, from: usize) {
    runs.retain_mut(|run| {
        run.items.end = run.items.end.min(from);
        if let Some(others) = &mut run.lazy {
            others.retain(|&i| i < from);
        }
        run.items.start < from
    });
}

/// 本文の 1 つの文字の並び（要素 1 つ分）から組んだ項目と、辞書を引くのに要る物。
pub(super) struct WordRun {
    /// この並びから組んだ項目の番号。
    pub(super) items: Range<usize>,
    /// `chars` の頭の、章の本文の中の字の番号。
    pub(super) base: usize,
    /// この並びの本文の字（字形の `char_offset` が指すもの）。
    pub(super) chars: Vec<char>,
    pub(super) style: RunStyle,
    /// [`mark`] が語を後で引く形にした並びは `Some`。中身は、字を 1 つずつ置かない項目（3 桁以上の
    /// 数字）の番号。並びをまたぐ語と、この項目を含む語だけを、項目を組んだ後で引く。
    pub(super) lazy: Option<Vec<usize>>,
}

/// 縦組みの横倒しの語（1 字ずつの項目の並び）を分ける所を引くための材料。並びの欧文の字が
/// 分け合って持つ。語ごとには何も確保しない。
#[cfg_attr(test, derive(Debug))]
pub(super) struct LazyWord {
    lang: WordLang,
    limits: (usize, usize, usize),
    hyphen: Arc<Glyph>,
    /// 並びの本文の字と、その頭の章の本文の中の番号。
    chars: Vec<char>,
    base: usize,
    cache: Arc<PointCache>,
}

/// 辞書で引いた語の切れ目の覚え。同じ語が何度も出る本で、引き直さない。
#[derive(Default)]
pub(super) struct PointCache {
    /// 語を引く辞書。呼び出しの間は変わらない。
    dictionaries: Arc<Dictionaries>,
    remembered: Mutex<Remembered>,
}

/// 覚えは項目の欄ではないので、項目の列を比べる出力には中身を出さない（表の順も定まらない）。
#[cfg(test)]
impl std::fmt::Debug for PointCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PointCache")
    }
}

/// 言語と字数の下限ごとの、語の字から切れ目への表と、覚えた語の数。
#[derive(Default)]
struct Remembered {
    count: usize,
    words: HashMap<(WordLang, (usize, usize, usize)), Words>,
}

/// 語の字から、切れ目への表。
type Words = HashMap<Box<[char]>, Arc<[usize]>>;

/// 覚える語の数と、覚える語の字数の上限。
const MAX_REMEMBERED_WORDS: usize = 4096;
const MAX_REMEMBERED_CHARS: usize = 64;

impl PointCache {
    /// `dictionaries` を引く覚え。
    pub(super) fn new(dictionaries: Arc<Dictionaries>) -> Self {
        Self {
            dictionaries,
            remembered: Mutex::default(),
        }
    }

    /// [`word_points`] の結果。
    pub(super) fn get(
        &self,
        chars: &[char],
        lang: WordLang,
        limits: (usize, usize, usize),
    ) -> Arc<[usize]> {
        if chars.len() > MAX_REMEMBERED_CHARS {
            return word_points(chars, Some(lang), &self.dictionaries, limits).into();
        }
        let key = (lang, limits);
        let mut remembered = self
            .remembered
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(points) = remembered.words.get(&key).and_then(|w| w.get(chars)) {
            return Arc::clone(points);
        }
        let points: Arc<[usize]> =
            word_points(chars, Some(lang), &self.dictionaries, limits).into();
        if remembered.count < MAX_REMEMBERED_WORDS {
            remembered.count += 1;
            remembered
                .words
                .entry(key)
                .or_default()
                .insert(chars.into(), Arc::clone(&points));
        }
        points
    }
}

impl LazyWord {
    /// `word`（語の項目の並び）に、辞書の切れ目の印を入れる。分けない語は、そのまま。
    /// 入れた後の字は、もう辞書を引く対象ではない。
    pub(super) fn expand(&self, word: &mut Vec<Item>) {
        let points = self.points(word);
        unmark(word);
        if points.is_empty() {
            return;
        }
        let mut out = Vec::with_capacity(word.len() + points.len());
        let mut points = points.into_iter().peekable();
        for (k, mut item) in word.drain(..).enumerate() {
            if points.next_if_eq(&k).is_some() {
                if let Some(g) = item.first_glyph_mut() {
                    let mut glyph = Glyph::clone(&self.hyphen);
                    glyph.char_offset = g.char_offset;
                    g.marks.set_joined(false);
                    out.push(Item::Hyphen {
                        glyph,
                        active: false,
                    });
                }
            }
            out.push(item);
        }
        *word = out;
    }

    /// `word` の、この番号の項目の前で分ける（1 以上、小さい順）。語の中に別の並びの字や数字の組が
    /// あれば、分けない。
    fn points(&self, word: &[Item]) -> Vec<usize> {
        // 語を開くたびに確保しないように、入れ物を使い回す。
        let (mut chars, mut heads) = POINTS_BUFFERS.take();
        chars.clear();
        heads.clear();
        let points = self.points_in(word, &mut chars, &mut heads);
        if chars.capacity() <= MAX_KEPT_CAPACITY && heads.capacity() <= MAX_KEPT_CAPACITY {
            POINTS_BUFFERS.set((chars, heads));
        }
        points
    }

    /// [`Self::points`] の本体。`chars` と `heads`（項目ごとの、頭の字の語の中の番号）は作業に使う。
    fn points_in(
        &self,
        word: &[Item],
        chars: &mut Vec<char>,
        heads: &mut Vec<usize>,
    ) -> Vec<usize> {
        for item in word {
            let Item::Glyph(g) = item else {
                return Vec::new();
            };
            if !lazy_word(item).is_some_and(|w| std::ptr::eq(Arc::as_ptr(w), self)) {
                return Vec::new();
            }
            let start = (g.char_offset as usize).checked_sub(self.base);
            let Some(text) = start.and_then(|a| self.chars.get(a..a + usize::from(g.char_len)))
            else {
                return Vec::new();
            };
            heads.push(chars.len());
            chars.extend_from_slice(text);
        }
        self.cache
            .get(chars, self.lang, self.limits)
            .iter()
            .filter_map(|point| heads.binary_search(point).ok().filter(|&k| k > 0))
            // 字のまとまりの途中では分けない。
            .filter(|&k| !word[k].first_glyph().is_some_and(|g| g.flags.held()))
            .collect()
    }
}

/// 行ごとに使い回す入れ物は、この大きさを超えたら捨てる（長い行が 1 度あっても持ち続けない）。
pub(super) const MAX_KEPT_CAPACITY: usize = 4096;

thread_local! {
    /// [`LazyWord::points`] の作業の入れ物。
    static POINTS_BUFFERS: std::cell::Cell<(Vec<char>, Vec<usize>)> =
        const { std::cell::Cell::new((Vec::new(), Vec::new())) };
}

/// `items` の字から、辞書を後で引くための材料を外す。
fn unmark(items: &mut [Item]) {
    // 同じ並びの字は飾りを分け合うので、外した飾りも分け合う。
    let mut last: Option<(Arc<GlyphDeco>, Option<Arc<GlyphDeco>>)> = None;
    for item in items {
        let Item::Glyph(g) = item else {
            continue;
        };
        let Some(deco) = g.deco.as_ref().filter(|d| d.word.is_some()) else {
            continue;
        };
        let plain = match &last {
            Some((from, to)) if Arc::ptr_eq(from, deco) => to.clone(),
            _ => {
                let mut to = GlyphDeco::clone(deco);
                to.word = None;
                let to = (!to.is_default()).then(|| Arc::new(to));
                last = Some((Arc::clone(deco), to.clone()));
                to
            }
        };
        g.deco = plain;
    }
}

/// 縦組みの並び `items`（`run` の項目）の欧文の字に、辞書を行に入りきらないときまで引かないための
/// 材料を持たせて、[`WordRun::lazy`] の値を返す。その形にできない並びは `None`
/// （[`split_joined_words`] で引く）。
pub(super) fn mark(
    shaper: &mut Shaper,
    items: &mut [Item],
    run: &WordRun,
    soft_hyphens: bool,
) -> Option<Vec<usize>> {
    #[cfg(test)]
    if eager_for_test() {
        return None;
    }
    let lang = run.style.shape.word_lang.or(shaper.word_lang())?;
    shaper.dictionaries().of(lang)?;
    if soft_hyphens || run.style.shape.hyphens != Hyphens::Auto {
        return None;
    }
    // 字の大きさが並びの中で変わる（small-caps）と、ハイフンの大きさも切れ目ごとに変わる。
    let mut size = None;
    let mut others = Vec::new();
    for (i, item) in items.iter().enumerate() {
        match item {
            Item::Glyph(g) if word_glyphs(item, true).is_some() => {
                if *size.get_or_insert(g.font_size.to_bits()) != g.font_size.to_bits() {
                    return None;
                }
            }
            // 横倒しの字を 1 つずつ置く並び（`text-orientation: sideways`）。
            Item::Sideways(glyphs, _) if glyphs.iter().any(|g| g.ch.is_alphabetic()) => {
                return None;
            }
            Item::Sideways(..) => others.push(run.items.start + i),
            _ => {}
        }
    }
    let Some(size) = size.map(f32::from_bits) else {
        return Some(others);
    };
    let hyphen = shaper.hyphen(&run.style, size, true)?;
    let word = Arc::new(LazyWord {
        lang,
        limits: run.style.shape.hyphenate_limit_chars,
        hyphen,
        chars: run.chars.clone(),
        base: run.base,
        cache: Arc::clone(shaper.point_cache()),
    });
    // 飾りは並びで分け合うので、材料を足した飾りも分け合う。
    type Deco = Option<Arc<GlyphDeco>>;
    let mut last: Option<(Deco, Arc<GlyphDeco>)> = None;
    for item in items.iter_mut() {
        if word_glyphs(item, true).is_none() {
            continue;
        }
        let Item::Glyph(g) = item else {
            continue;
        };
        let shared = match &last {
            Some((from, to))
                if from.as_ref().map(Arc::as_ptr) == g.deco.as_ref().map(Arc::as_ptr) =>
            {
                Arc::clone(to)
            }
            _ => {
                let mut to = g.deco.as_deref().cloned().unwrap_or_default();
                to.word = Some(Arc::clone(&word));
                let to = Arc::new(to);
                last = Some((g.deco.clone(), Arc::clone(&to)));
                to
            }
        };
        g.deco = Some(shared);
    }
    Some(others)
}

/// `items[start]` から始まる縦組みの語が占める項目の数。
pub(super) fn word_len(items: &[Item], start: usize) -> usize {
    word_at(items[start..].iter()).count()
}

/// 頭から始まる縦組みの語の項目。
pub(super) fn word_at<'a>(items: impl Iterator<Item = &'a Item>) -> impl Iterator<Item = &'a Item> {
    let mut head = true;
    items.take_while(move |item| {
        let first = std::mem::take(&mut head);
        first || (item.joined() && word_glyphs(item, true).is_some())
    })
}

/// `item` が、まだ辞書を引いていない縦組みの語の字なら、その材料。
pub(super) fn lazy_word(item: &Item) -> Option<&Arc<LazyWord>> {
    match item {
        Item::Glyph(g) => g.deco.as_deref()?.word.as_ref(),
        _ => None,
    }
}

#[cfg(test)]
thread_local! {
    /// 辞書を項目を作るときに引く（後で引いた結果と比べるテストのため）。
    pub(super) static EAGER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(super) fn eager_for_test() -> bool {
    EAGER.get()
}

/// 語の 1 つの断片。
struct Piece<'a> {
    item: usize,
    run: &'a WordRun,
    /// 語の中の、この断片の頭の字の番号。
    at: usize,
}

/// 語の一部になる項目の字形。横組みは語 1 つ（分かれた語は断片）の項目、縦組みは横倒しの欧文の
/// 1 字ずつの項目（3 桁以上の数字は、まとめて 1 つ）。
fn word_glyphs(item: &Item, vertical: bool) -> Option<&[Glyph]> {
    match item {
        Item::Sideways(glyphs, _) if !glyphs.is_empty() => Some(glyphs),
        Item::Glyph(g)
            if vertical
                && g.rotated_in_vertical()
                && (is_word_letter(g.ch) || is_word_joiner(g.ch)) =>
        {
            Some(std::slice::from_ref(g))
        }
        _ => None,
    }
}

/// 縦組みで、`items[i]` が直前の項目の語の続きか。
pub(super) fn is_continuation(items: &[Item], i: usize) -> bool {
    continues(items, i, true)
}

/// 縦組みの語の一部になる項目か。
pub(super) fn is_word_item(item: &Item) -> bool {
    word_glyphs(item, true).is_some()
}

/// `items[i]` が、直前の項目の語の続きか。
fn continues(items: &[Item], i: usize, vertical: bool) -> bool {
    word_glyphs(&items[i], vertical).is_some()
        && items[i].joined()
        && i.checked_sub(1)
            .is_some_and(|p| word_glyphs(&items[p], vertical).is_some())
}

/// `items[at]` を含む語の範囲。`from` より前へはさかのぼらない。
fn word_around(items: &[Item], at: usize, from: usize, vertical: bool) -> Range<usize> {
    let mut start = at;
    while start > from && continues(items, start, vertical) {
        start -= 1;
    }
    let mut end = at + 1;
    while end < items.len() && continues(items, end, vertical) {
        end += 1;
    }
    start..end
}

/// [`super::word_joins::join_across_items`] の後で呼ぶ。`runs` は項目の番号の順。
pub(super) fn split_joined_words(
    shaper: &mut Shaper,
    items: &mut Vec<Item>,
    runs: &[WordRun],
    vertical: bool,
) {
    // 断片の頭に入れる分ける位置の印（項目の番号とハイフン）。
    let mut marks: Vec<(usize, Glyph)> = Vec::new();
    let mut hyphens = Hyphenator {
        shaper,
        runs,
        vertical,
        cache: HashMap::new(),
    };
    // ここより前の項目の語は、引き終えた。
    let mut done = 0;
    for run in runs {
        // 本文の外の項目を抜いた後（段落の頭の式の字下げ）は、末尾の並びが項目より後まで指すことがある。
        let (start, end) = (run.items.start, run.items.end.min(items.len()));
        let Some(others) = &run.lazy else {
            let mut from = start.max(done);
            while from < end {
                let word = word_around(items, from, done, vertical);
                from = word.end;
                if word.len() > 1 {
                    unmark(&mut items[word.clone()]);
                    split_word(&mut hyphens, items, word, &mut marks);
                }
            }
            done = done.max(from);
            continue;
        };
        for &other in others {
            if other >= done {
                let word = word_around(items, other, done, vertical);
                if word.len() > 1 {
                    done = word.end;
                    unmark(&mut items[word.clone()]);
                    split_word(&mut hyphens, items, word, &mut marks);
                }
            }
        }
        // 後で引く並びは、境をまたぐ語と、境でソフトハイフンに接する語だけを見る。
        let soft = |i: usize| matches!(items.get(i), Some(Item::Hyphen { .. }));
        let (soft_before, soft_after) = (start.checked_sub(1).is_some_and(soft), soft(end));
        if soft_before && start < end {
            let word = word_around(items, start, done, vertical);
            unmark(&mut items[word]);
        }
        if soft_after && start < end {
            let word = word_around(items, end - 1, done, vertical);
            unmark(&mut items[word]);
        }
        if end < items.len() && end > done && continues(items, end, vertical) {
            let word = word_around(items, end, done, vertical);
            done = word.end;
            unmark(&mut items[word.clone()]);
            split_word(&mut hyphens, items, word, &mut marks);
        }
    }
    insert_marks(items, marks);
}

/// `marks`（番号の小さい順）の番号の項目の前に、分ける位置の印を入れる。1 つずつ差し込むと後ろの
/// 項目を印の数だけずらすので、1 回で写す。
fn insert_marks(items: &mut Vec<Item>, marks: Vec<(usize, Glyph)>) {
    debug_assert!(marks.windows(2).all(|w| w[0].0 < w[1].0));
    if marks.is_empty() {
        return;
    }
    let old = std::mem::replace(items, Vec::with_capacity(items.len() + marks.len()));
    let mut marks = marks.into_iter().peekable();
    for (at, mut item) in old.into_iter().enumerate() {
        if let Some((_, glyph)) = marks.next_if(|(mark, _)| *mark == at) {
            if let Some(g) = item.first_glyph_mut() {
                g.marks.set_joined(false);
            }
            items.push(Item::Hyphen {
                glyph,
                active: false,
            });
        }
        items.push(item);
    }
}

/// 1 つのブロックの中で使い回す、整形の道具とハイフンの字形（並びの番号と字の大きさごと）。
struct Hyphenator<'a, 's> {
    shaper: &'a mut Shaper<'s>,
    runs: &'a [WordRun],
    vertical: bool,
    cache: HashMap<(usize, u32), Option<Arc<Glyph>>>,
}

fn split_word(
    cx: &mut Hyphenator<'_, '_>,
    items: &mut [Item],
    word: Range<usize>,
    marks: &mut Vec<(usize, Glyph)>,
) {
    let vertical = cx.vertical;
    let runs = cx.runs;
    let mut chars: Vec<char> = Vec::new();
    let mut pieces = Vec::with_capacity(word.len());
    for item in word.clone() {
        let found = runs.partition_point(|r| r.items.end <= item);
        let Some(run) = runs.get(found).filter(|r| r.items.contains(&item)) else {
            return;
        };
        let Some(glyphs) = word_glyphs(&items[item], vertical) else {
            return;
        };
        let offsets = glyphs.iter().map(|g| g.char_offset as usize);
        let (Some(first), Some(last)) = (
            offsets.clone().min(),
            glyphs
                .iter()
                .map(|g| g.char_offset as usize + usize::from(g.char_len))
                .max(),
        ) else {
            return;
        };
        let Some(text) = first
            .checked_sub(run.base)
            .zip(last.checked_sub(run.base))
            .and_then(|(a, b)| run.chars.get(a..b))
        else {
            return;
        };
        pieces.push(Piece {
            item,
            run,
            at: chars.len(),
        });
        chars.extend_from_slice(text);
    }
    // 本が分ける所を決めた語（ソフトハイフンに接する語）と、言語や `hyphens` が途中で変わる語は、
    // 分けない。
    let marked = |i: usize| matches!(items.get(i), Some(Item::Hyphen { .. }));
    let soft = word.start.checked_sub(1).is_some_and(marked) || marked(word.end);
    let lang_of = |p: &Piece<'_>| p.run.style.shape.word_lang.or(cx.shaper.word_lang());
    let head = pieces.first().filter(|head| {
        !soft
            && pieces
                .iter()
                .all(|p| p.run.style.shape.hyphens == Hyphens::Auto && lang_of(p) == lang_of(head))
    });
    let lang = head.and_then(lang_of);
    let limits = head.map(|head| head.run.style.shape.hyphenate_limit_chars);
    let points = match limits {
        Some(limits) => word_points(&chars, lang, cx.shaper.dictionaries(), limits),
        None => Vec::new(),
    };
    let mut own: Vec<Vec<usize>> = vec![Vec::new(); pieces.len()];
    let mut heads = Vec::new();
    for point in points {
        let k = pieces.partition_point(|p| p.at <= point).saturating_sub(1);
        let piece = &pieces[k];
        let Some(glyphs) = word_glyphs(&items[piece.item], vertical) else {
            continue;
        };
        let from = glyphs.iter().map(|g| g.char_offset).min().unwrap_or(0);
        // 合字の中に落ちた切れ目は使わない。
        let at = |g: &Glyph| (g.char_offset - from) as usize + piece.at;
        // 字のまとまりの途中では分けない。
        match glyphs
            .iter()
            .position(|g| at(g) == point)
            .filter(|&j| !glyphs[j].flags.held())
        {
            Some(0) if k > 0 => heads.push(k),
            Some(j) if j > 0 => own[k].push(j),
            _ => {}
        }
    }
    for (k, piece) in pieces.iter().enumerate() {
        let points = std::mem::take(&mut own[k]);
        let hyphen = (!points.is_empty())
            .then(|| hyphen_of(cx, items, piece))
            .flatten();
        if let Item::Sideways(_, split) = &mut items[piece.item] {
            *split = hyphen.map(|hyphen| {
                Arc::new(WordSplit {
                    hyphen,
                    chars: Arc::from([]),
                    lead: 0,
                    range: 0..0,
                    lang: WordLang::UNKNOWN,
                    limits: (0, 0, 0),
                    points: std::sync::OnceLock::from(points),
                    cache: Arc::clone(cx.shaper.point_cache()),
                })
            });
        }
    }
    for k in heads {
        // 行の末尾になる前の断片の書式で描く。
        if let Some(mut hyphen) = hyphen_of(cx, items, &pieces[k - 1]).map(|h| Glyph::clone(&h)) {
            if let Some(next) =
                word_glyphs(&items[pieces[k].item], vertical).and_then(<[Glyph]>::first)
            {
                hyphen.char_offset = next.char_offset;
                marks.push((pieces[k].item, hyphen));
            }
        }
    }
}

fn hyphen_of(cx: &mut Hyphenator<'_, '_>, items: &[Item], piece: &Piece<'_>) -> Option<Arc<Glyph>> {
    let size = word_glyphs(&items[piece.item], cx.vertical)?
        .last()?
        .font_size;
    let run = cx.runs.partition_point(|r| r.items.end <= piece.item);
    let (shaper, vertical) = (&mut *cx.shaper, cx.vertical);
    cx.cache
        .entry((run, size.to_bits()))
        .or_insert_with(|| shaper.hyphen(&piece.run.style, size, vertical))
        .clone()
}
