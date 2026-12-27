//! MathML Core の演算子の辞書。`mo` の字と形（前置・中置・後置）から、空きと性質を引く。

mod table;

use table::{BY_FORM, CATEGORIES, INLINE_AXIS, TWO_ASCII};

/// 演算子の形。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Form {
    Infix,
    Prefix,
    Postfix,
}

/// 仕様の表の分類。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Category {
    Default,
    ForceDefault,
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H,
    I,
    J,
    K,
    L,
    M,
}

/// 辞書から決まる性質。`lspace`・`rspace` は 1/18 em。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Properties {
    pub(super) lspace: u8,
    pub(super) rspace: u8,
    pub(super) stretchy: bool,
    pub(super) symmetric: bool,
    pub(super) largeop: bool,
    pub(super) movablelimits: bool,
}

fn contains(ranges: &[(u32, u32)], c: char) -> bool {
    ranges
        .iter()
        .any(|&(from, to)| (from..=to).contains(&(c as u32)))
}

/// 伸びる向きが行の向きの字（横に伸びる矢印や上線）。
pub(super) fn inline_axis(c: char) -> bool {
    contains(INLINE_AXIS, c)
}

/// `(字, 形)` の分類。
fn category(content: &str, form: Form) -> Category {
    let mut chars = content.chars();
    let units = content.encode_utf16().count();
    let (Some(first), second) = (chars.next(), chars.next()) else {
        return Category::Default;
    };
    if !(1..=2).contains(&units) {
        return Category::Default;
    }
    let c = match second {
        None if ('\u{320}'..='\u{3ff}').contains(&first) => return Category::Default,
        None => {
            if matches!(first, '\u{1eef0}' | '\u{1eef1}') && form == Form::Postfix {
                return Category::I;
            }
            first
        }
        // 打ち消しの線が重なる字は、元の字で引く。
        Some('\u{338}' | '\u{20d2}') => first,
        Some(_) => match TWO_ASCII.iter().position(|&two| two == content) {
            Some(i) => match char::from_u32(0x320 + i as u32) {
                Some(c) => c,
                None => return Category::Default,
            },
            None => return Category::Default,
        },
    };
    if form == Form::Infix && matches!(c, '|' | '\u{223c}') {
        return Category::ForceDefault;
    }
    BY_FORM
        .iter()
        .find(|(f, _, ranges, _)| *f == form && contains(ranges, c))
        .map_or(Category::Default, |&(_, category, _, _)| category)
}

/// 形を決めていない字が、その形に無ければ、ほかの形（中置、後置、前置の順）で引き直した分類。
fn resolved_category(content: &str, form: Form, explicit: bool) -> Category {
    let found = category(content, form);
    if found != Category::Default || explicit {
        return found;
    }
    [Form::Infix, Form::Postfix, Form::Prefix]
        .into_iter()
        .map(|form| category(content, form))
        .find(|&c| c != Category::Default)
        .unwrap_or(Category::Default)
}

/// 式を行に分けるときの、演算子の役目。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BreakClass {
    Relation,
    Binary,
    Separator,
    Open,
    Close,
    Other,
}

pub(super) fn break_class(content: &str, form: Form, explicit: bool) -> BreakClass {
    if matches!(content, "," | ";") {
        return BreakClass::Separator;
    }
    // 見えない演算子と、字の名前の演算子では分けない。
    if content
        .chars()
        .all(|c| c.is_alphabetic() || ('\u{2061}'..='\u{2064}').contains(&c))
    {
        return BreakClass::Other;
    }
    match resolved_category(content, form, explicit) {
        Category::F => BreakClass::Open,
        Category::G => BreakClass::Close,
        Category::Default | Category::A if form == Form::Infix => BreakClass::Relation,
        Category::B | Category::C | Category::K if form == Form::Infix => BreakClass::Binary,
        _ => BreakClass::Other,
    }
}

/// `mo` の性質。`explicit` は `form` 属性で形を決めたか。決めていなければ、
/// その形に無い字はほかの形（中置、後置、前置の順）で引き直す。
pub(super) fn properties(content: &str, form: Form, explicit: bool) -> Properties {
    let found = resolved_category(content, form, explicit);
    let (lspace, rspace, names) = CATEGORIES
        .iter()
        .find(|(c, ..)| *c == found)
        .map_or((5, 5, &[][..]), |&(_, l, r, names)| (l, r, names));
    let has = |name: &str| names.contains(&name);
    Properties {
        lspace,
        rspace,
        stretchy: has("stretchy"),
        symmetric: has("symmetric"),
        largeop: has("largeop"),
        movablelimits: has("movablelimits"),
    }
}

#[cfg(test)]
mod tests {
    use super::table::{FENCE, SEPARATOR};
    use super::*;

    fn size(ranges: &[(u32, u32)]) -> usize {
        ranges.iter().map(|&(a, b)| (b - a + 1) as usize).sum()
    }

    #[test]
    fn the_tables_hold_the_number_of_characters_the_spec_states() {
        // 仕様の図 24・25・28 の数。
        let by_form: Vec<usize> = BY_FORM.iter().map(|(_, _, r, _)| size(r)).collect();
        assert_eq!(by_form, [313, 108, 64, 52, 40, 30, 30, 27, 22, 22, 8, 6, 3]);
        assert!(BY_FORM.iter().all(|(_, _, r, n)| size(r) == *n));
        assert_eq!(TWO_ASCII.len(), 18);
        assert_eq!((size(FENCE), size(SEPARATOR)), (61, 3));
        assert_eq!(size(INLINE_AXIS), 246);
    }

    #[test]
    fn the_form_and_the_character_pick_the_category() {
        let plus = properties("+", Form::Infix, false);
        assert_eq!((plus.lspace, plus.rspace), (4, 4));
        let sign = properties("+", Form::Prefix, false);
        assert_eq!((sign.lspace, sign.rspace), (0, 0));
        let comma = properties(",", Form::Infix, false);
        assert_eq!((comma.lspace, comma.rspace), (0, 3));
        let sum = properties("∑", Form::Prefix, false);
        assert!(sum.largeop && sum.movablelimits && sum.symmetric && !sum.stretchy);
        let integral = properties("∫", Form::Prefix, false);
        assert!(integral.largeop && !integral.movablelimits);
        assert!(properties("(", Form::Prefix, false).stretchy);
        // 形の無い字は、ほかの形で引く。形を決めたときは引き直さない。
        assert!(properties("(", Form::Infix, false).stretchy);
        assert!(!properties("(", Form::Infix, true).stretchy);
        // 2 字の演算子と、打ち消しの重なった字。
        assert_eq!(properties("<=", Form::Infix, false).lspace, 5);
        assert_eq!(properties("−\u{338}", Form::Infix, false).lspace, 4);
        assert!(!properties("|", Form::Infix, false).stretchy);
    }

    #[test]
    fn the_ranges_of_one_form_are_sorted_and_do_not_overlap() {
        for form in [Form::Infix, Form::Prefix, Form::Postfix] {
            let mut all: Vec<(u32, u32)> = Vec::new();
            for (_, _, ranges, _) in BY_FORM.iter().filter(|(f, ..)| *f == form) {
                assert!(ranges.windows(2).all(|w| w[0].1 < w[1].0), "{ranges:?}");
                all.extend_from_slice(ranges);
            }
            all.sort_unstable();
            assert!(all.iter().all(|r| r.0 <= r.1), "{form:?}");
            assert!(all.windows(2).all(|w| w[0].1 < w[1].0), "{form:?}");
        }
    }

    #[test]
    fn every_character_form_and_category_is_as_generated() {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for &(form, category, ranges, _) in BY_FORM {
            for c in ranges.iter().flat_map(|&(a, b)| a..=b) {
                for byte in format!("{c:x} {form:?} {category:?};").bytes() {
                    hash = (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
                }
            }
        }
        assert_eq!(hash, 0x2336_d894_305e_2e32, "{hash:#x}");
    }

    #[test]
    fn each_category_has_its_typical_characters() {
        use Category as C;
        use Form::{Infix, Postfix, Prefix};
        for (content, form, expected) in [
            ("\u{2192}", Infix, C::A),
            ("+", Infix, C::B),
            ("*", Infix, C::C),
            ("-", Prefix, C::D),
            ("!", Postfix, C::E),
            ("(", Prefix, C::F),
            (")", Postfix, C::G),
            ("\u{222b}", Prefix, C::H),
            ("^", Postfix, C::I),
            ("\u{2211}", Prefix, C::J),
            ("/", Infix, C::K),
            ("\u{221a}", Prefix, C::L),
            (",", Infix, C::M),
            ("|", Infix, C::ForceDefault),
        ] {
            assert_eq!(category(content, form), expected, "{content:?} {form:?}");
        }
    }
}
