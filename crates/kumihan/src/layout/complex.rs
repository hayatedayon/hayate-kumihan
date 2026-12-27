//! 空白で語を区切らない文字（タイ・ラオ・クメール・ミャンマー）の語の区切り。
//!
//! 語の辞書は `icu_segmenter` のもの。機能 `complex-scripts` が有効なときだけ組み込む。
//! 区切りは段落の本文の文字の並びから引くので、語の途中で要素や字体が変わっても、語は分かれない。
//! `::before` などで作った字は、その内容だけで語に分ける。番号や見出しの語のように本文とは別の
//! まとまりなので、本文との境では折り返せる。

use icu_segmenter::LineSegmenter;

use super::{Glyph, Item, WordWrap};
use crate::html::Inline;

/// 語の区切りを決める crate と辞書の版。依存を上げると行の分け方が変わりうるので、組みの鍵に入れる。
pub(crate) const DICTIONARY_VERSIONS: [(&str, &str); 2] =
    [("icu_segmenter", "2.4.0"), ("icu_segmenter_data", "2.4.0")];

/// 辞書で語に分ける文字の区画の字か（記号と数字も含む）。
fn is_dictionary_script(c: char) -> bool {
    matches!(u32::from(c),
        // タイ・ラオ
        0x0e00..=0x0eff
        // ミャンマーと拡張 A・B
        | 0x1000..=0x109f | 0xa9e0..=0xa9ff | 0xaa60..=0xaa7f
        // クメール
        | 0x1780..=0x17ff)
}

/// 語の中に置く見えない字（ZWNJ・ZWJ・WJ・字形の指定）。語を分けず、辞書には渡さない。
/// ZWSP は折り返せる所なので、含めない。
fn is_invisible_joiner(c: char) -> bool {
    matches!(
        c,
        '\u{200c}' | '\u{200d}' | '\u{2060}' | '\u{fe00}'..='\u{fe0f}'
    )
}

/// 対象の文字の並びの、語の境（折り返せる所）の字の番号。並びの先頭と末尾は含めない。
fn word_starts(segmenter: &icu_segmenter::LineSegmenterBorrowed<'_>, run: &[char]) -> Vec<usize> {
    // 見えない字を除いて引き、除いた後のバイト位置を、元の字の番号へ戻す。
    let mut text = String::new();
    let mut at = Vec::new();
    for (index, &c) in run.iter().enumerate() {
        if !is_invisible_joiner(c) {
            at.push((text.len(), index));
            text.push(c);
        }
    }
    let mut found = segmenter.segment_str(&text).peekable();
    at.into_iter()
        .skip(1)
        .filter(|&(byte, _)| {
            while found.next_if(|&b| b < byte).is_some() {}
            found.peek() == Some(&byte)
        })
        .map(|(_, index)| index)
        // WJ と ZWJ の前後では折らない。辞書の語の境がその直後に当たっても、切れ目にしない。
        .filter(|&index| {
            !run[..index]
                .iter()
                .rev()
                .take_while(|&&c| is_invisible_joiner(c))
                .any(|&c| matches!(c, '\u{200d}' | '\u{2060}'))
        })
        .collect()
}

/// 画面の文字の並びの、行を分けてよいかの表。位置は並びの中の字の番号（小さい順）。
#[derive(Default)]
struct WordBreaks {
    /// 語の途中の字。この字の前では折り返さない。
    inside: Vec<usize>,
    /// 語の先頭の字（並びの先頭を除く）。この字の前では折り返せる。
    starts: Vec<usize>,
}

impl WordBreaks {
    fn of(chars: &[char]) -> Self {
        let segmenter = LineSegmenter::new_dictionary(Default::default());
        let mut out = Self::default();
        let mut start = 0;
        while let Some(first) = chars[start..].iter().position(|&c| is_dictionary_script(c)) {
            start += first;
            let len = chars[start..]
                .iter()
                .take_while(|&&c| is_dictionary_script(c) || is_invisible_joiner(c))
                .count();
            let mut found = word_starts(&segmenter, &chars[start..start + len])
                .into_iter()
                .peekable();
            for index in 1..len {
                if found.next_if_eq(&index).is_some() {
                    out.starts.push(start + index);
                } else {
                    out.inside.push(start + index);
                }
            }
            start += len;
        }
        out
    }

    /// `at` の字の前で折り返さないか（`true`）、折り返せるか（`false`）。表に無ければ `None`。
    fn joined_at(&self, at: usize) -> Option<bool> {
        if self.inside.binary_search(&at).is_ok() {
            Some(true)
        } else if self.starts.binary_search(&at).is_ok() {
            Some(false)
        } else {
            None
        }
    }
}

/// 対象の文字があるか。対象の字の UTF-8 の先頭のバイトは 0xE0・0xE1・0xEA のどれかなので、多くの
/// 文はバイトを見るだけで済む。
fn has_dictionary_script(text: &str) -> bool {
    text.bytes().any(|b| matches!(b, 0xe0 | 0xe1 | 0xea)) && text.chars().any(is_dictionary_script)
}

/// 整形した字形の項目に、切らない印を付ける。`joined` は、字形の前で折り返さないか（`true`）、
/// 折り返せるか（`false`）を返し、表に無い字形は `None`。
fn mark_glyphs(items: &mut [Item], joined: impl Fn(&Glyph) -> Option<bool>) {
    let mut previous = None;
    let mut mark = |glyph: &mut Glyph| {
        let same = previous.replace(glyph.char_offset) == Some(glyph.char_offset);
        if glyph.wrap == WordWrap::BreakAll
            || !(is_dictionary_script(glyph.ch) || is_invisible_joiner(glyph.ch))
        {
            return;
        }
        // 同じ字の範囲の字形（1 つの字の形を分けて描くもの）は、切らない。
        if let Some(joined) = joined(glyph) {
            glyph.joined = joined || same;
        }
    };
    for item in items {
        match item {
            Item::Glyph(glyph) => mark(glyph),
            Item::Sideways(glyphs, _) | Item::VerticalRun(glyphs) => {
                glyphs.iter_mut().for_each(&mut mark);
            }
            _ => {}
        }
    }
}

/// `::before` などで作った内容 `text` の字形に、切らない印を付ける。字形の位置は `text` の字の番号。
pub(super) fn mark_generated(items: &mut [Item], text: &str) {
    if !has_dictionary_script(text) {
        return;
    }
    let chars: Vec<char> = text.chars().collect();
    let words = WordBreaks::of(&chars);
    mark_glyphs(items, |glyph| {
        let at = glyph.char_offset as usize;
        (chars.get(at) == Some(&glyph.ch))
            .then(|| words.joined_at(at))
            .flatten()
    });
}

/// 段落の本文の文字の並びと、その語の区切り。
pub(super) struct DisplayWords {
    chars: Vec<char>,
    /// 行内の要素ごとの、最初の字の番号。
    starts: Vec<usize>,
    words: WordBreaks,
}

impl DisplayWords {
    /// 対象の文字の無い段落は `None`。
    pub(super) fn of(inlines: &[Inline]) -> Option<Self> {
        fn text_of(inline: &Inline) -> Option<&str> {
            match inline {
                Inline::Text { text, .. } | Inline::Ruby { base: text, .. } => Some(text),
                _ => None,
            }
        }
        let has = inlines
            .iter()
            .filter_map(text_of)
            .any(has_dictionary_script);
        if !has {
            return None;
        }
        let mut chars = Vec::new();
        let mut starts = Vec::with_capacity(inlines.len());
        for inline in inlines {
            starts.push(chars.len());
            match text_of(inline) {
                Some(text) => chars.extend(text.chars()),
                // 画像や改行などは、語を区切る。
                None => chars.push('\n'),
            }
        }
        let words = WordBreaks::of(&chars);
        Some(Self {
            chars,
            starts,
            words,
        })
    }

    /// `inline` 番目の要素の `raw` 字目の、字形 `glyph` の前で折り返さないか。
    fn joined_before(&self, inline: usize, raw: usize, glyph: &Glyph) -> Option<bool> {
        let at = self.starts.get(inline)? + raw;
        // 大文字にする指定などで字がずれた所は、そのままにする。
        if self.chars.get(at) != Some(&glyph.ch) {
            return None;
        }
        self.words.joined_at(at)
    }

    /// 本文の要素から組んだ字形の項目に、切らない印を付ける。字形の位置は、まだ組んだ文字列の番号
    /// （`base` から数える）で、`raws` はその番号の字が要素の何字目かを示す。
    pub(super) fn mark(&self, items: &mut [Item], inline: usize, raws: &[usize], base: usize) {
        mark_glyphs(items, |glyph| {
            let at = (glyph.char_offset as usize).checked_sub(base)?;
            self.joined_before(inline, *raws.get(at)?, glyph)
        });
    }

    /// ルビの親の字の並びの前で、語が分かれないようにする。親の字の中は分けない。
    pub(super) fn mark_base(&self, base: &mut [Glyph], inline: usize) {
        let Some(first) = base.first_mut() else {
            return;
        };
        if first.wrap != WordWrap::BreakAll && self.joined_before(inline, 0, first) == Some(true) {
            first.joined = true;
        }
    }
}
