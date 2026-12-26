//! Word boundaries of UAX #29, from the `Word_Break` property in swash.

use swash::text::{Codepoint, WordBreak};

/// Whether this is a format character, such as a soft hyphen. It stays with the
/// word before it without being part of its spelling.
pub(super) fn is_format(c: char) -> bool {
    c.properties().word_break() == WordBreak::FO
}

/// Whether this is a mark or format character that the rules join to the
/// character before it.
pub(crate) fn is_attached(c: char) -> bool {
    matches!(
        c.properties().word_break(),
        WordBreak::Extend | WordBreak::FO | WordBreak::ZWJ
    )
}

/// For each place between characters, from before the first to after the last,
/// whether UAX #29 puts a word boundary there.
pub(crate) fn word_boundaries(text: &[char]) -> Vec<bool> {
    use WordBreak::{CR, DQ, EX, HL, KA, LE, LF, MB, ML, MN, NL, NU, RI, SQ};
    let classes: Vec<WordBreak> = text.iter().map(|c| c.properties().word_break()).collect();
    let ignored = |i: usize| {
        matches!(
            classes[i],
            WordBreak::Extend | WordBreak::FO | WordBreak::ZWJ
        )
    };
    // The next character the rules see, at or after each place.
    let mut following: Vec<Option<WordBreak>> = vec![None; text.len() + 1];
    for i in (0..text.len()).rev() {
        following[i] = if ignored(i) {
            following[i + 1]
        } else {
            Some(classes[i])
        };
    }

    let letter = |c: WordBreak| matches!(c, LE | HL);
    let mid_letter = |c: WordBreak| matches!(c, ML | MB | SQ);
    let mid_number = |c: WordBreak| matches!(c, MN | MB | SQ);
    let newline = |c: WordBreak| matches!(c, NL | CR | LF);

    let mut boundaries = vec![true; text.len() + 1];
    // The last two characters the rules see before the place, and how many
    // regional indicators end there.
    let mut last: Option<WordBreak> = None;
    let mut before_last: Option<WordBreak> = None;
    let mut indicators = 0usize;
    for i in 0..text.len() {
        let b = classes[i];
        if i > 0 {
            let raw = classes[i - 1];
            boundaries[i] = if raw == CR && b == LF {
                false
            } else if newline(raw) || newline(b) {
                true
            } else if (raw == WordBreak::ZWJ && text[i].properties().is_extended_pictographic())
                || (raw == WordBreak::WSegSpace && b == WordBreak::WSegSpace)
                || ignored(i)
            {
                false
            } else if let Some(a) = last {
                let next = following[i + 1];
                let z = before_last;
                let joined = (letter(a) && letter(b))
                    || (letter(a) && mid_letter(b) && next.is_some_and(letter))
                    || (z.is_some_and(letter) && mid_letter(a) && letter(b))
                    || (a == HL && b == SQ)
                    || (a == HL && b == DQ && next == Some(HL))
                    || (z == Some(HL) && a == DQ && b == HL)
                    || (a == NU && b == NU)
                    || (letter(a) && b == NU)
                    || (a == NU && letter(b))
                    || (z == Some(NU) && mid_number(a) && b == NU)
                    || (a == NU && mid_number(b) && next == Some(NU))
                    || (a == KA && b == KA)
                    || ((letter(a) || matches!(a, NU | KA | EX)) && b == EX)
                    || (a == EX && (letter(b) || matches!(b, NU | KA)))
                    || (a == RI && b == RI && indicators % 2 == 1);
                !joined
            } else {
                true
            };
        }
        if !ignored(i) || last.is_none() {
            indicators = if b == RI { indicators + 1 } else { 0 };
            before_last = last;
            last = Some(b);
        }
    }
    boundaries
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pieces of `text` between boundaries, with `|` between them.
    fn split(text: &str) -> String {
        let chars: Vec<char> = text.chars().collect();
        let boundaries = word_boundaries(&chars);
        let mut out = String::new();
        for (i, c) in chars.iter().enumerate() {
            if i > 0 && boundaries[i] {
                out.push('|');
            }
            out.push(*c);
        }
        out
    }

    #[test]
    fn words_split_as_uax29_says() {
        for (text, expected) in [
            ("The cat.", "The| |cat|."),
            ("can't stop", "can't| |stop"),
            ("e.g. 3.14,x", "e.g|.| |3.14|,|x"),
            ("a_b 1st", "a_b| |1st"),
            ("co-op  x", "co|-|op|  |x"),
            ("regu\u{ad}lar ca\u{301}fe", "regu\u{ad}lar| |ca\u{301}fe"),
            ("カタカナの本を読む", "カタカナ|の|本|を|読|む"),
            ("ﾃﾞｰﾀ量", "ﾃﾞｰﾀ|量"),
            ("한국어 책", "한국어| |책"),
            ("\u{5d0}\"\u{5d1} \u{5d2}'", "\u{5d0}\"\u{5d1}| |\u{5d2}'"),
            ("a\r\nb", "a|\r\n|b"),
            ("🇯🇵🇺🇸👩\u{200d}💻", "🇯🇵|🇺🇸|👩\u{200d}💻"),
        ] {
            assert_eq!(split(text), expected, "{text:?}");
        }
        assert_eq!(word_boundaries(&[]), [true]);
    }
}
