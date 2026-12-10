//! 本文の空白と改行の処理（CSS Text Level 3 の `white-space: normal`・`nowrap`・`pre-line`）。
//!
//! HTML の本文では、行の終わりの改行（segment break）で単語を分けた本が多い。
//! 改行をそのまま消すと「confess one\nthing」が「confess onething」になるため、
//! CSS Text 3 の決まり（4.1.1 の空白の処理、4.1.2 の segment break の変換）どおりに、
//! 改行を空白に直すか、取り除くかを決める。
//!
//! 文字位置の数え方は変えない。呼び手（`layout.rs`）が字形に付ける `char_offset` は、
//! 以前と同じく、改行と、通常の組みでのタブを数えない位置である。
//! そのため、ここで足す空白は位置を持たない字（`synth_tail`）として返し、
//! 取り除いた字の分は次の [`Run`] の `offset` の隙間として残す。

/// 呼び手が 1 度に組む、位置の続く文字列。
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Run {
    pub text: String,
    /// 本文の先頭からの位置（呼び手の `char_offset` に足す）。
    pub offset: usize,
    /// `text` の最後の字が、改行やタブから足した空白で、位置を持たない（字形の `char_len` を 0 にする）。
    pub synth_tail: bool,
}

/// 続く本文に引き継ぐ状態。
#[derive(Debug, Clone, Copy)]
pub(crate) struct Carry {
    /// 直前が空白、または行の初め。この後の空白は 1 つにまとめて消す。
    pub at_space: bool,
    /// 直前の字（空白は `' '`）。改行の前の字として使う。
    pub prev: Option<char>,
}

impl Carry {
    /// ブロックの初め、または強制改行の直後。
    pub const LINE_START: Carry = Carry {
        at_space: true,
        prev: None,
    };
}

/// 本文の後ろに続くもの。本文の終わりにある改行の扱いを決める。
#[derive(Debug, Clone, Copy)]
pub(crate) enum Next {
    Char(char),
    /// ブロックの終わり、または強制改行。行末の空白は残さない。
    LineEnd,
    /// 画像など、字でないもの。
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    /// `normal` と `nowrap`。改行は空白にするか消す。
    Collapse,
    /// `pre-line`。改行は残し、改行以外の空白を CSS の決まりでまとめる。
    PreLine,
}

#[derive(Clone, Copy)]
enum Unit {
    Space { tab: bool },
    Break,
    Char(char),
}

/// 続いた空白と改行を、CSS Text 3 の決まりで処理する。
///
/// `tab_width` は `pre-line` のタブが位置の数え方で占める字数（以前の数え方のまま）。
pub(crate) fn process(
    text: &str,
    mode: Mode,
    tab_width: usize,
    carry: &mut Carry,
    next: Next,
) -> Vec<Run> {
    let units = tokenize(text, mode);
    let width = |u: &Unit| -> usize {
        match (u, mode) {
            (Unit::Space { tab: true }, Mode::PreLine) => tab_width,
            (Unit::Space { tab: true }, Mode::Collapse) => 0,
            (Unit::Space { tab: false }, _) | (Unit::Char(_), _) => 1,
            (Unit::Break, Mode::PreLine) => 1,
            (Unit::Break, Mode::Collapse) => 0,
        }
    };

    let mut runs: Vec<Run> = Vec::new();
    let mut cur: Option<Run> = None;
    // 実際の字を続けて載せられる位置（現在の `cur` の次の字の位置）。
    let mut expected = 0usize;
    let mut off = 0usize;
    let mut at_space = carry.at_space;
    let mut prev = carry.prev;

    let mut i = 0usize;
    while i < units.len() {
        match units[i] {
            Unit::Char(c) => {
                push_real(&mut runs, &mut cur, &mut expected, off, c);
                off += 1;
                at_space = false;
                prev = Some(c);
                i += 1;
            }
            _ => {
                // 空白と改行のまとまり。
                let start = i;
                while i < units.len() && !matches!(units[i], Unit::Char(_)) {
                    i += 1;
                }
                let group = &units[start..i];
                let has_break = group.iter().any(|u| matches!(u, Unit::Break));
                let following = if i < units.len() {
                    match units[i] {
                        Unit::Char(c) => Next::Char(c),
                        _ => Next::Other,
                    }
                } else {
                    next
                };
                if has_break && mode == Mode::PreLine {
                    // 改行は残し、周りの空白は消す。
                    for u in group {
                        if matches!(u, Unit::Break) {
                            push_real(&mut runs, &mut cur, &mut expected, off, '\n');
                        }
                        off += width(u);
                    }
                    at_space = true;
                    prev = Some('\n');
                } else if has_break {
                    // segment break の変換。前後の空白ごと、空白 1 つか何もなしにする。
                    let keep = !matches!(following, Next::LineEnd)
                        && !joins_without_space(prev, following)
                        && !at_space;
                    for u in group {
                        off += width(u);
                    }
                    if keep {
                        push_synth(&mut runs, &mut cur, off);
                        at_space = true;
                        prev = Some(' ');
                    }
                } else {
                    // 改行のない空白の列。1 つにまとめ、行の初めや空白の直後なら消す。
                    let survivor = group
                        .iter()
                        .position(|u| matches!(u, Unit::Space { tab: false }))
                        .or(Some(0));
                    for (k, u) in group.iter().enumerate() {
                        if Some(k) == survivor && !at_space {
                            if matches!(u, Unit::Space { tab: false })
                                || (matches!(u, Unit::Space { tab: true }) && mode == Mode::PreLine)
                            {
                                push_real(&mut runs, &mut cur, &mut expected, off, ' ');
                            } else {
                                // 通常の組みのタブは位置を持たない。
                                push_synth(&mut runs, &mut cur, off);
                            }
                            at_space = true;
                            prev = Some(' ');
                        }
                        off += width(u);
                    }
                }
            }
        }
    }
    if let Some(run) = cur.take() {
        runs.push(run);
    }
    *carry = Carry { at_space, prev };
    runs
}

fn tokenize(text: &str, mode: Mode) -> Vec<Unit> {
    let mut units = Vec::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        units.push(match c {
            ' ' => Unit::Space { tab: false },
            '\t' => Unit::Space { tab: true },
            '\n' => Unit::Break,
            // HTML は CRLF も CR だけも 1 つの改行として読む。`pre-line` では以前のまま字として残す。
            '\r' if mode == Mode::Collapse => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                Unit::Break
            }
            c => Unit::Char(c),
        });
    }
    units
}

/// 本文の字を `cur` の続きに足す。位置が続かないときは、新しい [`Run`] を始める。
fn push_real(
    runs: &mut Vec<Run>,
    cur: &mut Option<Run>,
    expected: &mut usize,
    off: usize,
    c: char,
) {
    if cur.is_some() && *expected != off {
        runs.extend(cur.take());
    }
    cur.get_or_insert_with(|| Run {
        text: String::new(),
        offset: off,
        synth_tail: false,
    })
    .text
    .push(c);
    *expected = off + 1;
}

/// 位置を持たない空白を足し、そこで `Run` を閉じる（この後の字は位置が 1 つ前の字とつながらない）。
fn push_synth(runs: &mut Vec<Run>, cur: &mut Option<Run>, off: usize) {
    let mut run = cur.take().unwrap_or(Run {
        text: String::new(),
        offset: off,
        synth_tail: false,
    });
    run.text.push(' ');
    run.synth_tail = true;
    runs.push(run);
}

/// CSS Text 3 の segment break の変換。前後がどちらも幅の広い字（ハングルを除く）か、
/// どちらかがゼロ幅の空白なら、改行は空白にならない。
fn joins_without_space(before: Option<char>, after: Next) -> bool {
    let Some(before) = before else { return false };
    let Next::Char(after) = after else {
        return false;
    };
    before == '\u{200b}'
        || after == '\u{200b}'
        || (is_wide_non_hangul(before) && is_wide_non_hangul(after))
}

/// East Asian Width が F・W・H で、ハングルでない字。
/// 絵文字など、日本語の本文に混ざらない範囲は含めない（改行は空白になる）。
fn is_wide_non_hangul(c: char) -> bool {
    let u = c as u32;
    let hangul = matches!(u,
        0x1100..=0x11FF | 0x3130..=0x318F | 0x3200..=0x321E | 0x3260..=0x327E
        | 0xA960..=0xA97F | 0xAC00..=0xD7FF | 0xFFA0..=0xFFDC);
    !hangul
        && matches!(u,
            0x2E80..=0x303E
            | 0x3041..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0xA4CF
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE52
            | 0xFE54..=0xFE66
            | 0xFE68..=0xFE6B
            | 0xFF01..=0xFF60
            | 0xFF61..=0xFF9F
            | 0xFFE0..=0xFFE6
            | 0xFFE8..=0xFFEE
            | 0x16FE0..=0x16FE4
            | 0x17000..=0x18CFF
            | 0x1B000..=0x1B2FF
            | 0x20000..=0x2FFFD
            | 0x30000..=0x3FFFD)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str, mode: Mode, next: Next) -> (Vec<(String, usize, bool)>, Carry) {
        let mut carry = Carry::LINE_START;
        let runs = process(text, mode, 4, &mut carry, next);
        (
            runs.into_iter()
                .map(|r| (r.text, r.offset, r.synth_tail))
                .collect(),
            carry,
        )
    }

    fn joined(text: &str) -> String {
        let (runs, _) = run(text, Mode::Collapse, Next::Other);
        runs.into_iter().map(|r| r.0).collect()
    }

    #[test]
    fn english_break_becomes_space_without_taking_a_position() {
        let (runs, _) = run("one\nthing", Mode::Collapse, Next::Other);
        assert_eq!(
            runs,
            vec![
                ("one ".to_string(), 0, true),
                ("thing".to_string(), 3, false)
            ]
        );
    }

    #[test]
    fn breaks_between_wide_characters_vanish() {
        assert_eq!(joined("日本\n語"), "日本語");
        assert_eq!(joined("日本 \n 語"), "日本語");
        assert_eq!(joined("ａ\nｂ"), "ａｂ");
    }

    #[test]
    fn break_next_to_latin_or_hangul_is_a_space() {
        assert_eq!(joined("日本\nabc"), "日本 abc");
        assert_eq!(joined("abc\n日本"), "abc 日本");
        assert_eq!(joined("한\n글"), "한 글");
    }

    #[test]
    fn zero_width_space_swallows_the_break() {
        assert_eq!(joined("a\u{200b}\nb"), "a\u{200b}b");
    }

    #[test]
    fn spaces_collapse_and_tabs_become_spaces() {
        assert_eq!(joined("a   b"), "a b");
        assert_eq!(joined("a \t b"), "a b");
        assert_eq!(joined("a \n \n b"), "a b");
        assert_eq!(joined("  a"), "a");
        assert_eq!(joined("a\u{3000}\u{3000}b"), "a\u{3000}\u{3000}b");
    }

    #[test]
    fn leading_break_and_line_end_leave_no_space() {
        assert_eq!(joined("\n    本文"), "本文");
        let (runs, _) = run("本文\n", Mode::Collapse, Next::LineEnd);
        assert_eq!(runs, vec![("本文".to_string(), 0, false)]);
    }

    #[test]
    fn space_does_not_double_across_nodes() {
        let mut carry = Carry::LINE_START;
        let a = process("one ", Mode::Collapse, 4, &mut carry, Next::Other);
        assert_eq!(a[0].text, "one ");
        let b = process("\ntwo", Mode::Collapse, 4, &mut carry, Next::Other);
        assert_eq!(b[0].text, "two");
        let c = process("\n", Mode::Collapse, 4, &mut carry, Next::Char('x'));
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].text, " ");
        let d = process("\n x", Mode::Collapse, 4, &mut carry, Next::Other);
        assert_eq!(d[0].text, "x");
    }

    #[test]
    fn break_between_nodes_uses_the_characters_on_both_sides() {
        let mut carry = Carry::LINE_START;
        process("日本", Mode::Collapse, 4, &mut carry, Next::Other);
        assert!(process("\n", Mode::Collapse, 4, &mut carry, Next::Char('語')).is_empty());
    }

    #[test]
    fn positions_skip_only_what_was_removed() {
        // a(0) 空白(1) 空白(2) b(3): 2 つ目の空白を取り除くので b は 3 のまま。
        let (runs, _) = run("a  b", Mode::Collapse, Next::Other);
        assert_eq!(
            runs,
            vec![("a ".to_string(), 0, false), ("b".to_string(), 3, false)]
        );
    }

    #[test]
    fn pre_line_keeps_breaks_and_collapses_the_rest() {
        let (runs, carry) = run("a   b \n  c", Mode::PreLine, Next::Other);
        let text: String = runs.iter().map(|r| r.0.as_str()).collect();
        assert_eq!(text, "a b\nc");
        assert!(runs.iter().all(|r| !r.2));
        assert_eq!(runs.last().map(|r| r.1), Some(9));
        assert!(!carry.at_space);
    }
}
