//! 行の途中で切らない所の印（`Glyph::joined`）。
//!
//! 分かち書きする文字（ヘブライ・アラビア・インド系など）の語と、`word-break: keep-all` の字の並びは、
//! 字形ごとの項目のまま、直前の字形との間で行を折り返さない印を付ける。行に入らない並びは、行の側で
//! 字形の境で切る（はみ出さない）。漢字・かな・ハングルと、辞書で語に分ける文字（タイ・ラオ・
//! クメール・ミャンマーなど）には、keep-all でないかぎり付けない。

use super::{is_word_joiner, is_word_letter, Glyph, Item};
use crate::css::OverflowWrap;

/// 字の語を、行の途中でどう分けてよいか（`word-break: break-all` と `overflow-wrap`）。
#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
pub(super) enum WordWrap {
    Normal,
    BreakWord,
    Anywhere,
    BreakAll,
    /// `line-break: anywhere`。`break-all` と違い、禁則もどの字の並びの決まりも掛けない。
    LineAnywhere,
}

impl WordWrap {
    pub(super) fn of(line_anywhere: bool, break_all: bool, overflow_wrap: OverflowWrap) -> Self {
        match overflow_wrap {
            _ if line_anywhere => Self::LineAnywhere,
            _ if break_all => Self::BreakAll,
            OverflowWrap::BreakWord => Self::BreakWord,
            OverflowWrap::Anywhere => Self::Anywhere,
            _ => Self::Normal,
        }
    }
}

impl WordWrap {
    /// 語の区切りを見ずに、どの字の間でも折り返すか。
    pub(super) fn breaks_in_words(self) -> bool {
        matches!(self, Self::BreakAll | Self::LineAnywhere)
    }
}

/// UTF-8 でこのバイトから始まる字に、[`in_spaced_script`] の字がありうるか。欧文（`0xD3` まで）と
/// 仮名と漢字とハングル（`0xE3`〜`0xE9`、`0xEB`〜`0xEE`）には無い。
fn may_lead_spaced(byte: u8) -> bool {
    matches!(byte, 0xd4..=0xe2 | 0xea | 0xef..=0xff)
}

/// 空白などで語を分けて書き、語の途中で折り返さない文字の字か。
#[inline]
fn is_spaced_script_letter(c: char) -> bool {
    in_spaced_script(c) && c.is_alphanumeric()
}

/// 分かち書きする文字の区画の字か（記号と数字も含む）。
#[inline]
pub(super) fn in_spaced_script(c: char) -> bool {
    matches!(u32::from(c),
        // アルメニア・ヘブライ・アラビア・シリア・ターナ・ンコ・サマリア・マンダ
        0x0530..=0x08ff
        // インド系（デーヴァナーガリー〜シンハラ）とチベット
        | 0x0900..=0x0dff | 0x0f00..=0x0fff
        // ジョージア・エチオピア・チェロキー・カナダ先住民
        | 0x10a0..=0x10ff | 0x1200..=0x167f | 0x1c90..=0x1cbf | 0x2d00..=0x2d2f | 0x2d80..=0x2ddf
        // コプト・デーヴァナーガリー拡張
        | 0x2c80..=0x2cff | 0xa8e0..=0xa8ff
        // 互換の形（アルメニア・ヘブライ・アラビア）
        | 0xfb13..=0xfdff | 0xfe70..=0xfefc
        // ハニフィ・ロヒンギャ、アドラム
        | 0x10d00..=0x10d3f | 0x1e900..=0x1e95f)
}

/// 分かち書きする文字の語を含む `text` の字形に、切らない印を付ける。`text` は整形した文字列で、
/// `base_offset` はその先頭の字の位置。そういう字が無ければ、何も確保せずに戻る。
pub(super) fn mark_spaced_words(glyphs: &mut [Glyph], text: &str, base_offset: usize) {
    // 欧文だけ、仮名と漢字だけの並びは、字にほどかずに戻る。
    if !text.bytes().any(may_lead_spaced) || !text.chars().any(is_spaced_script_letter) {
        return;
    }
    // 字ごとの「この字の前で切らない」。UAX #14 の切れ目から切れ目までの区切りに分かち書きの字が
    // あれば、区切りの中を全部切らない。
    let mut joined = Vec::with_capacity(text.len());
    let mut start = 0;
    for (end, _) in unicode_linebreak::linebreaks(text) {
        let segment = &text[start..end];
        let whole = segment.chars().any(is_spaced_script_letter);
        for (i, c) in segment.chars().enumerate() {
            joined.push(whole && i > 0 && !c.is_whitespace());
        }
        start = end;
    }
    let index = |g: &Glyph| (g.char_offset as usize).saturating_sub(base_offset);
    // 字形は画面の順（右から左の語は後ろの字が先）なので、隣り合う 2 つの後ろの字の前を見る。
    let mut previous: Option<(usize, char)> = None;
    for g in glyphs {
        let at = index(g);
        // 同じ字の範囲の字形（1 つの字の形を分けて描くもの）は、切らない。
        let joins = previous.is_some_and(|(before, ch)| {
            before == at
                || (!ch.is_whitespace()
                    && !g.ch.is_whitespace()
                    && joined.get(at.max(before)).copied().unwrap_or(false))
        });
        g.marks.set_joined(joins);
        previous = Some((at, g.ch));
    }
}

/// `keep-all` で、前後の字の間を切らない字（字と数字。約物と空白は含めない）。
pub(super) fn is_letter_unit(c: char) -> bool {
    c.is_alphanumeric()
        // 結合する濁点・半濁点と、字形の指定。
        || matches!(u32::from(c), 0x3099 | 0x309a | 0xfe00..=0xfe0f | 0xe0100..=0xe01ef)
}

/// 語の字か、空白の字形の項目でなければ `None`。つなぐのは、本文の字の項目の間だけ。
fn text_glyphs(item: &Item) -> Option<&[Glyph]> {
    match item {
        // 改行できない空白は語をつなぐ字なので、除くのは折り返せる空白だけ。
        Item::Glyph(g) if !g.ch.is_whitespace() || is_word_joiner(g.ch) => {
            Some(std::slice::from_ref(g))
        }
        Item::Sideways(glyphs, _) if !glyphs.is_empty() => Some(glyphs),
        _ => None,
    }
}

/// [`join_chain`] の項目の字形。`text_glyphs` が返すと分かっているので、空白かは調べ直さない。
fn chain_glyphs(item: &Item) -> &[Glyph] {
    match item {
        Item::Glyph(g) => std::slice::from_ref(g),
        Item::Sideways(glyphs, _) => glyphs,
        _ => &[],
    }
}

/// ブロックの項目がそろった後で、整形の呼び出し（行内要素）の境にも、切らない印を付ける。
/// 間に何も無く隣り合う本文の項目の並びを 1 つずつ調べるので、時間は項目の数に比例する。
pub(super) fn join_across_items(items: &mut [Item], vertical: bool) {
    let mut start = 0;
    while start < items.len() {
        // 並びの長さと、分かち書きする文字の字があるかを 1 回で調べる。
        let mut len = 0;
        let mut spaced = false;
        for glyphs in items[start..].iter().map_while(text_glyphs) {
            len += 1;
            spaced |= glyphs
                .iter()
                .any(|g| !g.marks.annotation() && is_spaced_script_letter(g.ch));
        }
        if len > 1 {
            join_chain(&mut items[start..start + len], vertical, spaced);
        }
        start += len.max(1);
    }
    if vertical {
        join_slash_digits(items);
    }
}

/// 縦中横の数字と `/` の間では折り返さない（日付や分数）。
fn join_slash_digits(items: &mut [Item]) {
    // 縦中横はまれなので、その項目の前後だけを調べる。
    for i in 0..items.len() {
        let Item::Tcy { glyphs, .. } = &items[i] else {
            continue;
        };
        let slash = |item: Option<&Item>| matches!(item, Some(Item::Glyph(g)) if g.ch == '/');
        let before =
            i > 0 && glyphs.first().is_some_and(|d| d.ch.is_numeric()) && slash(items.get(i - 1));
        let after = slash(items.get(i + 1));
        for at in [before.then_some(i), after.then_some(i + 1)]
            .into_iter()
            .flatten()
        {
            if let Some(g) = items[at].first_glyph_mut() {
                g.marks.set_joined(true);
            }
        }
    }
}

/// 隣り合う字 `a`・`b` が欧文の語の続きで、間で行を折り返さないか。
pub(super) fn continues_latin_word(a: &Glyph, b: &Glyph, vertical: bool) -> bool {
    // 縦書きでは、横倒しにする字の並びを語にする（立てる字は 1 字ずつ折れる）。
    let word = |c: char| is_word_letter(c) || is_word_joiner(c);
    // 本文の大半は語の字かで外れるので、それを先に見る。
    word(a.ch)
        && word(b.ch)
        && (!vertical || (a.rotated_in_vertical() && b.rotated_in_vertical()))
        // 引用符どうしは字ごと。改行できない空白の前後では、要素が無くても折れない。
        && !(is_word_joiner(a.ch)
            && is_word_joiner(b.ch)
            && !a.ch.is_whitespace()
            && !b.ch.is_whitespace())
        // URL などは `/` の後の字の前で折り返せる。
        && !super::breaks_after_slash(a.ch, b.ch)
}

/// `chain` は [`text_glyphs`] が返す項目だけの並び。`has_spaced` は、分かち書きする文字の字があるか。
fn join_chain(chain: &mut [Item], vertical: bool, has_spaced: bool) {
    let breaks = has_spaced.then(|| spaced_breaks(chain));
    for i in 1..chain.len() {
        let (before, after) = chain.split_at_mut(i);
        let (Some(a), Some(b)) = (
            chain_glyphs(&before[i - 1]).last(),
            chain_glyphs(&after[0]).first(),
        ) else {
            continue;
        };
        if b.marks.joined() || a.wrap.breaks_in_words() || b.wrap.breaks_in_words() {
            continue;
        }
        // 本文の大半はここで外れる。関数は展開されないので、呼ぶ前に 1 字目を見る。
        let latin =
            (is_word_letter(a.ch) || is_word_joiner(a.ch)) && continues_latin_word(a, b, vertical);
        // 分かち書きする文字。2 つの字の範囲の間に、UAX #14 の切れ目が無いこと。
        let spaced = breaks.is_some()
            && !a.marks.annotation()
            && !b.marks.annotation()
            && (in_spaced_script(a.ch) || in_spaced_script(b.ch))
            && breaks.as_ref().is_some_and(|breaks| {
                let (low, high) = (
                    a.char_offset.min(b.char_offset),
                    a.char_offset.max(b.char_offset),
                );
                let next = breaks.partition_point(|&at| at <= low);
                breaks.get(next).is_none_or(|&at| at > high)
            });
        if latin || spaced {
            if let Some(g) = after[0].first_glyph_mut() {
                g.marks.set_joined(true);
            }
        }
    }
}

/// 分かち書きする文字を含む並びの、本文の順の文字列で折り返せる所（字の位置。小さい順）。
fn spaced_breaks(chain: &[Item]) -> Vec<u32> {
    let glyphs = || {
        chain
            .iter()
            .filter_map(text_glyphs)
            .flatten()
            .filter(|g| !g.marks.annotation())
    };
    let mut chars: Vec<(u32, char)> = glyphs().map(|g| (g.char_offset, g.ch)).collect();
    chars.sort_by_key(|&(at, _)| at);
    chars.dedup_by_key(|&mut (at, _)| at);
    let mut text = String::with_capacity(chars.iter().map(|&(_, c)| c.len_utf8()).sum());
    text.extend(chars.iter().map(|&(_, c)| c));
    // 切れ目はバイトの位置の小さい順に来るので、字を前から 1 度だけたどって字の位置に直す。
    let mut rest = chars.iter();
    let mut next = rest.next();
    let mut start = 0;
    unicode_linebreak::linebreaks(&text)
        .filter_map(|(byte, _)| {
            while let Some(&(_, c)) = next.filter(|_| start < byte) {
                start += c.len_utf8();
                next = rest.next();
            }
            next.filter(|_| start == byte).map(|&(at, _)| at)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 先頭のバイトで読み飛ばす字に、分かち書きする文字の字は無い。
    #[test]
    fn every_spaced_script_character_has_a_lead_byte_that_is_looked_at() {
        for c in (0..=0x10ffff).filter_map(char::from_u32) {
            let lead = c.encode_utf8(&mut [0; 4]).as_bytes()[0];
            assert!(
                !in_spaced_script(c) || may_lead_spaced(lead),
                "U+{:04X}",
                u32::from(c)
            );
        }
    }
}
