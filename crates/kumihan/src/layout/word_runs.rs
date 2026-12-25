//! 整形の呼び出し（行内の要素の境や small-caps）で断片に分かれた欧文の語を、語全体で辞書に引き直し、
//! 切れ目を断片へ配る。

use super::{
    is_word_joiner, is_word_letter, word_points, Glyph, Item, RunStyle, Shaper, WordSplit,
};
use crate::css::Hyphens;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

/// 項目の番号が `from` より後の並びを捨て、`from` をまたぐ並びは `from` までにする。
pub(super) fn forget_from(runs: &mut Vec<WordRun>, from: usize) {
    runs.retain_mut(|run| {
        run.items.end = run.items.end.min(from);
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

/// `items[i]` が、直前の項目の語の続きか。
fn continues(items: &[Item], i: usize, vertical: bool) -> bool {
    word_glyphs(&items[i], vertical).is_some()
        && items[i].joined()
        && i.checked_sub(1)
            .is_some_and(|p| word_glyphs(&items[p], vertical).is_some())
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
    let mut start = 0;
    while start < items.len() {
        let mut end = start + 1;
        while end < items.len() && continues(items, end, vertical) {
            end += 1;
        }
        if end - start > 1 {
            split_word(&mut hyphens, items, start..end, &mut marks);
        }
        start = end;
    }
    insert_marks(items, marks);
}

/// `marks`（番号の小さい順）の番号の項目の前に、分ける位置の印を入れる。1 つずつ差し込むと後ろの
/// 項目を印の数だけずらすので、1 回で写す。
fn insert_marks(items: &mut Vec<Item>, marks: Vec<(usize, Glyph)>) {
    if marks.is_empty() {
        return;
    }
    let old = std::mem::replace(items, Vec::with_capacity(items.len() + marks.len()));
    let mut marks = marks.into_iter().peekable();
    for (at, mut item) in old.into_iter().enumerate() {
        if let Some((_, glyph)) = marks.next_if(|(mark, _)| *mark == at) {
            if let Some(g) = item.first_glyph_mut() {
                g.joined = false;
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
    cache: HashMap<(usize, u32), Option<Glyph>>,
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
    let points = match pieces.first() {
        Some(head)
            if !soft
                && pieces.iter().all(|p| {
                    p.run.style.shape.hyphens == Hyphens::Auto && lang_of(p) == lang_of(head)
                }) =>
        {
            word_points(
                &chars,
                lang_of(head),
                head.run.style.shape.hyphenate_limit_chars,
            )
        }
        _ => Vec::new(),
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
        match glyphs.iter().position(|g| at(g) == point) {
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
                    points,
                    hyphen: Arc::new(hyphen),
                })
            });
        }
    }
    for k in heads {
        // 行の末尾になる前の断片の書式で描く。
        if let Some(mut hyphen) = hyphen_of(cx, items, &pieces[k - 1]) {
            if let Some(next) =
                word_glyphs(&items[pieces[k].item], vertical).and_then(<[Glyph]>::first)
            {
                hyphen.char_offset = next.char_offset;
                marks.push((pieces[k].item, hyphen));
            }
        }
    }
}

fn hyphen_of(cx: &mut Hyphenator<'_, '_>, items: &[Item], piece: &Piece<'_>) -> Option<Glyph> {
    let size = word_glyphs(&items[piece.item], cx.vertical)?
        .last()?
        .font_size;
    let run = cx.runs.partition_point(|r| r.items.end <= piece.item);
    let (shaper, vertical) = (&mut *cx.shaper, cx.vertical);
    cx.cache
        .entry((run, size.to_bits()))
        .or_insert_with(|| {
            let style = &piece.run.style;
            let text = style.shape.hyphenate_character.as_deref().unwrap_or("-");
            let mut hyphen = shaper
                .shape(text, size, false, style, 0)
                .into_iter()
                .next()?;
            hyphen.annotation = true;
            hyphen.char_len = 0;
            // 横倒しの語に付くハイフンは、語に合わせて倒す。
            hyphen.turned |= vertical;
            Some(hyphen)
        })
        .clone()
}
