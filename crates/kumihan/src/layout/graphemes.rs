//! 字のまとまり（書記素）の途中では行を分けない。
//!
//! まとまりは段落の画面の字の並びから引くので、途中で要素や字体が変わっても分かれない。折り方の
//! 指定（`break-all` と `line-break: anywhere`）にも、辞書の有無にも関わらない。2 字目からの字形には
//! 整形で 1 まとまりになった字形と同じ印を付けるので、両端揃えもこの間は空けない。

use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory as _};
use unicode_segmentation::UnicodeSegmentation as _;

use super::{Glyph, Item};
use crate::html::Inline;

/// 段落の画面の字の並び。
pub(super) struct DisplayChars {
    pub(super) chars: Vec<char>,
    /// 行内の要素ごとの、最初の字の番号。
    starts: Vec<usize>,
}

impl DisplayChars {
    /// `wanted` に当たる文字の無い段落は `None`。
    pub(super) fn of(inlines: &[Inline], wanted: impl Fn(&str) -> bool) -> Option<Self> {
        fn text_of(inline: &Inline) -> Option<&str> {
            match inline {
                Inline::Text { text, .. } | Inline::Ruby { base: text, .. } => Some(text),
                _ => None,
            }
        }
        if !inlines.iter().filter_map(text_of).any(wanted) {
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
        Some(Self { chars, starts })
    }

    /// `inline` 番目の要素の `raw` 字目の、並びの中の番号。大文字にする指定などで字がずれて、
    /// その字が `glyph` の字でなければ `None`。
    pub(super) fn position(&self, inline: usize, raw: usize, glyph: &Glyph) -> Option<usize> {
        let at = self.starts.get(inline)? + raw;
        (self.chars.get(at) == Some(&glyph.ch)).then_some(at)
    }
}

/// 前の字と 1 つのまとまりになり得る字があるか。仮名と漢字と ASCII だけの文は、調べない。
fn may_combine(text: &str) -> bool {
    let bytes = text.as_bytes();
    // 先頭のバイトだけで、まとまりを作る字が無いと分かる字は、字にほどかずに読み飛ばす。
    let mut at = 0;
    while let Some(&lead) = bytes.get(at) {
        if !PLAIN_LEAD[usize::from(lead)]
            && !plain_by_more_bytes(lead, &bytes[at + 1..])
            && text[at..].chars().next().is_some_and(combines)
        {
            return true;
        }
        // 次の字の頭へ進む。
        at += match lead {
            0x00..=0xbf => 1,
            0xc0..=0xdf => 2,
            0xe0..=0xef => 3,
            _ => 4,
        };
    }
    false
}

/// 先頭のバイト `lead` と続きのバイト `rest` だけで、[`combines`] が偽と分かる字か。本文によく
/// 出る字を、字にほどかずに読み飛ばす。
fn plain_by_more_bytes(lead: u8, rest: &[u8]) -> bool {
    let (Some(&second), third) = (rest.first(), rest.get(1).copied()) else {
        return false;
    };
    match lead {
        // ヘブライの字母 U+05D0〜05EA
        0xd7 => (0x90..=0xaa).contains(&second),
        // アラビアの字母 U+0621〜064A と U+0671〜06D3
        0xd8 => second >= 0xa1,
        0xd9 => second <= 0x8a || second >= 0xb1,
        0xda => true,
        0xdb => second <= 0x93,
        0xe3 => match second {
            // U+3040〜307F と U+30C0〜30FF（仮名の大半）
            0x81 | 0x83 => true,
            // U+3000〜303F の句読点と括弧（声調の記号 U+302A〜302F は外に出る）
            0x80 => third.is_some_and(|b| !(0xaa..=0xaf).contains(&b)),
            // U+3080〜30BF（濁点などの結合記号 U+3099・309A は外に出る）
            0x82 => third.is_some_and(|b| !matches!(b, 0x99 | 0x9a)),
            _ => false,
        },
        // 全角の英数字と記号 U+FF00〜FF7F
        0xef => matches!(second, 0xbc | 0xbd),
        _ => false,
    }
}

/// このバイトで始まる UTF-8 の字には、[`combines`] が真になる字が無い（続きのバイトも含む）。
const PLAIN_LEAD: [bool; 256] = {
    let mut table = [false; 256];
    let mut byte = 0;
    while byte < table.len() {
        table[byte] = matches!(
            byte,
            // ASCII と続きのバイト、U+02FF まで
            0x00..=0xcb
            // U+0380〜047F と U+04C0〜057F（ギリシャとキリル）
            | 0xce..=0xd1 | 0xd3..=0xd5
            // U+4000〜9FFF（漢字）と U+B000〜CFFF（ハングルの音節）
            | 0xe4..=0xe9 | 0xeb | 0xec
        );
        byte += 1;
    }
    table
};

/// 前の字（絵文字の旗は後の字も）と 1 つのまとまりになり得る字か。`unicode-segmentation` の表の
/// うち、結合記号（General_Category の M）と、まとまりを作るほかの字を挙げる。キリル文字や
/// ギリシャ文字やハングルの音節だけの段落は、まとまりを引かずに済む。抜けが無いことは、テストで
/// 全部の字を確かめる。
fn combines(c: char) -> bool {
    // 結合記号より前の区画と、本文によく出る字の範囲には、まとまりを作る字が無いので、表を引かない。
    c >= '\u{300}'
        && !matches!(
            c,
            // ギリシャとキリルとアルメニアの字（間の結合記号は外に出る）
            '\u{370}'..='\u{482}' | '\u{48a}'..='\u{590}'
            // ヘブライとアラビアの字母（母音の記号は外に出る）
            | '\u{5d0}'..='\u{5ea}' | '\u{621}'..='\u{64a}' | '\u{671}'..='\u{6d3}'
            // 仮名（濁点などの結合記号は外に出る）と漢字とハングルの音節と全角の英数字
            | '\u{3000}'..='\u{3029}' | '\u{3030}'..='\u{3098}' | '\u{309b}'..='\u{30ff}'
            | '\u{4e00}'..='\u{9fff}' | '\u{ac00}'..='\u{d7a3}' | '\u{ff00}'..='\u{ff9d}'
        )
        && (matches!(
            c,
            // ZWNJ・ZWJ
            '\u{200c}' | '\u{200d}'
            // 半角の濁点と半濁点
            | '\u{ff9e}' | '\u{ff9f}'
            // タイ・ラオの AM
            | '\u{0e33}' | '\u{0eb3}'
            // 前に付く字（Prepend）
            | '\u{600}'..='\u{605}' | '\u{6dd}' | '\u{70f}' | '\u{890}' | '\u{891}'
            | '\u{8e2}' | '\u{d4e}' | '\u{110bd}' | '\u{110cd}' | '\u{111c2}' | '\u{111c3}'
            | '\u{113d1}' | '\u{1193f}' | '\u{11941}' | '\u{11a3a}' | '\u{11a84}'..='\u{11a89}'
            | '\u{11d46}' | '\u{11f02}'
            // ハングルの字母
            | '\u{1100}'..='\u{11ff}' | '\u{a960}'..='\u{a97f}' | '\u{d7b0}'..='\u{d7ff}'
            // 旗の地域の文字、肌の色、タグ
            | '\u{1f1e6}'..='\u{1f1ff}' | '\u{1f3fb}'..='\u{1f3ff}' | '\u{e0020}'..='\u{e007f}'
            // キラート・ライの母音（ハングルの中声と同じ扱い）
            | '\u{16d63}' | '\u{16d67}'..='\u{16d6a}'
        ) || c.general_category_group() == GeneralCategoryGroup::Mark)
}

/// まとまりの 2 字目からの字の番号（小さい順）。
fn inside(chars: &[char]) -> Vec<usize> {
    let text: String = chars.iter().collect();
    let mut out = Vec::new();
    let mut at = 0;
    for grapheme in text.graphemes(true) {
        let len = grapheme.chars().count();
        out.extend(at + 1..at + len);
        at += len;
    }
    out
}

fn join(glyph: &mut Glyph) {
    // 幅の無い見えない字は、印が無くても前の字と同じ行に置く。印を付けると、行を追い出すときに
    // 前の字まで連れて行く。
    if glyph.is_unseen() {
        return;
    }
    glyph.marks.set_joined(true);
    glyph.flags.set_held();
}

/// 整形した字形のうち、`at` がまとまりの 2 字目からの番号を返すものに、印を付ける。
fn mark_glyphs(items: &mut [Item], inside: &[usize], at: impl Fn(&Glyph) -> Option<usize>) {
    let mark = |glyph: &mut Glyph| {
        if at(glyph).is_some_and(|at| inside.binary_search(&at).is_ok()) {
            join(glyph);
        }
    };
    for item in items {
        match item {
            Item::Glyph(glyph) => mark(glyph),
            Item::Sideways(glyphs, _) | Item::VerticalRun(glyphs) => {
                glyphs.iter_mut().for_each(mark);
            }
            _ => {}
        }
    }
}

/// `::before` などで作った内容 `text` の字形に、印を付ける。字形の位置は `text` の字の番号。
pub(super) fn mark_generated(items: &mut [Item], text: &str) {
    if !may_combine(text) {
        return;
    }
    let chars: Vec<char> = text.chars().collect();
    mark_glyphs(items, &inside(&chars), |glyph| {
        let at = glyph.char_offset as usize;
        (chars.get(at) == Some(&glyph.ch)).then_some(at)
    });
}

/// ルビの読み `text` の字形に、まとまりの印を付ける。字形の位置は `start` から数えた読みの字の番号。
/// 読みは両端揃えをしないので、行を分けない印だけを付ける。
pub(super) fn mark_reading(glyphs: &mut [Glyph], text: &str, start: usize) {
    if !may_combine(text) {
        return;
    }
    let chars: Vec<char> = text.chars().collect();
    let inside = inside(&chars);
    for glyph in glyphs.iter_mut().filter(|g| !g.is_unseen()) {
        let at = (glyph.char_offset as usize).checked_sub(start);
        if at
            .is_some_and(|at| chars.get(at) == Some(&glyph.ch) && inside.binary_search(&at).is_ok())
        {
            glyph.flags.set_held();
        }
    }
}

/// 段落の本文の、字のまとまり。
pub(super) struct DisplayGraphemes {
    display: DisplayChars,
    inside: Vec<usize>,
}

impl DisplayGraphemes {
    /// まとまりになる字の無い段落は `None`。
    pub(super) fn of(inlines: &[Inline]) -> Option<Self> {
        let display = DisplayChars::of(inlines, may_combine)?;
        let inside = inside(&display.chars);
        (!inside.is_empty()).then_some(Self { display, inside })
    }

    /// 本文の要素から組んだ字形に、印を付ける。引数は `complex::DisplayWords::mark` と同じ。
    pub(super) fn mark(&self, items: &mut [Item], inline: usize, raws: &[usize], base: usize) {
        mark_glyphs(items, &self.inside, |glyph| {
            let at = (glyph.char_offset as usize).checked_sub(base)?;
            self.display.position(inline, *raws.get(at)?, glyph)
        });
    }

    /// ルビの親の字に、印を付ける。
    pub(super) fn mark_base(&self, base: &mut [Glyph], inline: usize) {
        let Some(start) = base.first().map(|g| g.char_offset) else {
            return;
        };
        for glyph in base {
            let at = glyph
                .char_offset
                .checked_sub(start)
                .and_then(|raw| self.display.position(inline, raw as usize, glyph));
            if at.is_some_and(|at| self.inside.binary_search(&at).is_ok()) {
                join(glyph);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 読み飛ばす先頭のバイトの字は、どれもまとまりを作らない。
    #[test]
    fn a_skipped_lead_byte_has_no_character_that_joins() {
        for c in (0..=0x10ffff).filter_map(char::from_u32) {
            let lead = c.encode_utf8(&mut [0; 4]).as_bytes()[0];
            assert!(
                !PLAIN_LEAD[usize::from(lead)] || !combines(c),
                "U+{:04X}",
                u32::from(c)
            );
        }
    }

    /// 後ろのバイトで読み飛ばす字も、どれもまとまりを作らない。
    #[test]
    fn a_character_skipped_by_later_bytes_does_not_join() {
        for c in (0x80..=0x10ffff).filter_map(char::from_u32) {
            let mut bytes = [0; 4];
            let bytes = c.encode_utf8(&mut bytes).as_bytes();
            assert!(
                !plain_by_more_bytes(bytes[0], &bytes[1..]) || !combines(c),
                "U+{:04X}",
                u32::from(c)
            );
        }
    }

    /// どの字も、まとまりになる相手と並べると [`may_combine`] が見つける。
    #[test]
    fn every_character_that_joins_a_cluster_is_found() {
        let count = |text: &str| text.graphemes(true).count();
        // ハングルの字母と音節、旗、絵文字の連結、インドの文字の結合は、相手の字で決まる。
        let bases = [
            "a",
            "\u{1100}",
            "\u{1161}",
            "\u{11a8}",
            "\u{ac00}",
            "\u{ac01}",
            "\u{1f1e6}",
            "\u{1f469}\u{200d}",
            "\u{915}\u{94d}",
        ];
        let mut missed = Vec::new();
        for c in (0..=0x10ffff).filter_map(char::from_u32) {
            if c == '\r' || c == '\n' {
                continue;
            }
            for base in bases {
                for text in [format!("{base}{c}"), format!("{c}{base}")] {
                    let joined = count(&text) < count(base) + count(&c.to_string());
                    if joined && !may_combine(&text) {
                        missed.push(format!("U+{:04X}", u32::from(c)));
                    }
                }
            }
        }
        missed.dedup();
        assert!(missed.is_empty(), "{missed:?}");
    }
}
