//! 行の途中で切らない所の印（`Glyph::joined`）。
//!
//! 分かち書きする文字（ヘブライ・アラビア・インド系など）の語と、`word-break: keep-all` の字の並びは、
//! 字形ごとの項目のまま、直前の字形との間で行を折り返さない印を付ける。行に入らない並びは、行の側で
//! 字形の境で切る（はみ出さない）。漢字・かな・ハングルと、辞書で語に分ける文字（タイ・ラオ・
//! クメール・ミャンマーなど）には、keep-all でないかぎり付けない。

use super::Glyph;

/// 空白などで語を分けて書き、語の途中で折り返さない文字の字か。
fn is_spaced_script_letter(c: char) -> bool {
    in_spaced_script(c) && c.is_alphanumeric()
}

/// 分かち書きする文字の区画の字か（記号と数字も含む）。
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
    if !text.chars().any(is_spaced_script_letter) {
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
        g.joined = previous.is_some_and(|(before, ch)| {
            before == at
                || (!ch.is_whitespace()
                    && !g.ch.is_whitespace()
                    && joined.get(at.max(before)).copied().unwrap_or(false))
        });
        previous = Some((at, g.ch));
    }
}

/// `keep-all` で、前後の字の間を切らない字（字と数字。約物と空白は含めない）。
pub(super) fn is_letter_unit(c: char) -> bool {
    c.is_alphanumeric()
        // 結合する濁点・半濁点と、字形の指定。
        || matches!(u32::from(c), 0x3099 | 0x309a | 0xfe00..=0xfe0f | 0xe0100..=0xe01ef)
}
