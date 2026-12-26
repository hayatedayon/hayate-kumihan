//! 本文の空白と改行の処理（CSS Text Level 3 の `white-space: normal`・`nowrap`・`pre-line`）。
//!
//! HTML の本文では、行の終わりの改行（segment break）で単語を分けた本が多い。
//! 改行をそのまま消すと「confess one\nthing」が「confess onething」になるため、
//! CSS Text 3 の決まり（4.1.1 の空白の処理、4.1.2 の segment break の変換）どおりに、
//! 改行を空白に直すか、取り除くかを決める。
//!
//! [`Run::offset`] は、処理の前の本文の字の番号で、取り除いた字の分は次の [`Run`] の `offset` の
//! 隙間として残す。
//!
//! 本文（`plain_text`）の字も、ここの処理の結果で決める（[`PlainMask`]）。`white-space: normal` で
//! 画面に出る字が本文の字で、改行やタブから足した空白は本文でも空白 1 つになる。`pre` の類の要素の
//! 中は、改行・CR・タブを数えず、ほかの字をすべて数える。

use crate::html::is_dropped_from_plain;

/// 行内の字のうち、どれが本文の字かの決め。既定の決め（改行・CR・タブのほかはすべて本文の字）と
/// 逆になる範囲の、始まりと終わりの字の番号を順に持つ（続いた字は 2 つの番号で済む）。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
#[expect(clippy::box_collection, reason = "空のときの大きさを小さくするため")]
pub struct PlainMask(Option<Box<Vec<u32>>>);

impl PlainMask {
    /// `pre` の類の要素の中の印（字の番号ではない値を 1 つ持つ）。
    pub fn preformatted() -> PlainMask {
        PlainMask(Some(Box::new(vec![u32::MAX])))
    }

    pub fn is_preformatted(&self) -> bool {
        self.flips().first() == Some(&u32::MAX)
    }

    fn flips(&self) -> &[u32] {
        self.0.as_deref().map_or(&[], Vec::as_slice)
    }

    /// `text`（印を作った文字列）の、字ごとの「本文の字か」。
    pub fn counted<'a>(&'a self, text: &'a str) -> impl Iterator<Item = bool> + 'a {
        let mut edges = self.flips().iter().copied().peekable();
        let mut flipped = false;
        text.chars().zip(0u32..).map(move |(c, i)| {
            while edges.next_if_eq(&i).is_some() {
                flipped = !flipped;
            }
            !is_dropped_from_plain(c) ^ flipped
        })
    }

    /// 字の番号がそのまま本文の位置になる（すべての字が本文の字）か。
    pub fn is_default(&self, text: &str) -> bool {
        self.flips().iter().all(|&i| i == u32::MAX) && !text.contains(is_dropped_from_plain)
    }

    /// `text` の本文の字の数。
    pub fn count(&self, text: &str) -> usize {
        self.counted(text).filter(|&counted| counted).count()
    }

    /// `text` の本文の字を `out` に足す。空白 1 つになる改行とタブは、空白にする。
    pub fn push_plain(&self, text: &str, out: &mut String) {
        for (c, counted) in text.chars().zip(self.counted(text)) {
            if counted {
                out.push(if is_dropped_from_plain(c) { ' ' } else { c });
            }
        }
    }

    /// `white-space: normal` の処理（組版と同じ [`process`]）で `text` に残る字を、本文の字にする印。
    /// 本文の印には字の並びは要らないので、[`Run`] は作らない。
    pub fn from_process(text: &str, carry: &mut Carry, ahead: Ahead) -> PlainMask {
        let mut edges = Vec::new();
        let mut flipped = false;
        let mut chars = text.chars().zip(0usize..);
        let mut mark = |to: usize, kept_at_end: bool| {
            // `to` の手前までは落ちた字、`to` の字は `kept_at_end`。
            for (c, i) in chars.by_ref() {
                let kept = i == to && kept_at_end;
                if (kept == is_dropped_from_plain(c)) != flipped {
                    flipped = !flipped;
                    edges.extend(u32::try_from(i).ok());
                }
                if i == to {
                    break;
                }
            }
        };
        walk(text, Mode::Collapse, 0, carry, ahead, |_, raw, _| {
            mark(raw, true)
        });
        mark(usize::MAX, false);
        edges.shrink_to_fit();
        PlainMask((!edges.is_empty()).then(|| Box::new(edges)))
    }
}

/// 呼び手が 1 度に組む、位置の続く文字列。
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Run {
    pub text: String,
    /// この本文の先頭から数えた、`text` の 1 字目が処理の前の何字目か。
    pub offset: usize,
    jumps: Jumps,
}

/// `text` の中で、処理の前の字の番号が前の字の次でない所の（`text` の字の番号、処理の前の番号）。
/// 多くの [`Run`] は空で、`pre` の長い段落は行の数だけ `Run` を作るので、空のときに場所を
/// 取らない形（`Vec` は 24 バイト、これは 8 バイト）にする。
#[derive(Debug, Default, PartialEq, Eq)]
#[expect(clippy::box_collection, reason = "空のときの大きさを小さくするため")]
struct Jumps(Option<Box<Vec<(usize, usize)>>>);

impl Jumps {
    fn push(&mut self, index: usize, raw: usize) {
        self.0.get_or_insert_default().push((index, raw));
    }
}

impl Run {
    /// `text` の各字が、処理の前の `raws` 字目から来た `Run`。`raws` は字の数だけある。
    pub fn from_raws(text: String, raws: &[usize]) -> Run {
        let mut jumps = Jumps::default();
        for (index, pair) in raws.windows(2).enumerate() {
            if pair[1] != pair[0] + 1 {
                jumps.push(index + 1, pair[1]);
            }
        }
        Run {
            text,
            offset: raws.first().copied().unwrap_or(0),
            jumps,
        }
    }

    /// `text` の各字が、処理の前の何字目か。
    pub fn raws(&self) -> impl Iterator<Item = usize> + '_ {
        let mut jumps = self.jumps.0.iter().flat_map(|j| j.iter()).peekable();
        let mut next = self.offset;
        self.text.chars().enumerate().map(move |(index, _)| {
            let raw = jumps
                .next_if(|jump| jump.0 == index)
                .map_or(next, |jump| jump.1);
            next = raw + 1;
            raw
        })
    }

    /// `text` が処理の前の字の並びのまま（間が抜けていない）か。
    pub fn is_contiguous(&self) -> bool {
        self.jumps.0.is_none()
    }
}

/// 続く本文に引き継ぐ状態。
#[derive(Debug, Clone, Copy)]
pub(crate) struct Carry {
    /// 直前が空白、または行の初め。この後の空白は 1 つにまとめて消す。
    pub at_space: bool,
    /// 直前の字（空白は `' '`）。改行の前の字として使う。
    pub prev: Option<char>,
    /// 直前まで続く空白のまとまりに改行があった。まとまりは行内の境をまたいで 1 つに扱う。
    pub broke: bool,
}

impl Carry {
    /// ブロックの初め、または強制改行の直後。
    pub const LINE_START: Carry = Carry {
        at_space: true,
        prev: None,
        broke: false,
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

/// 本文の後ろに続くものと、その前の空白のまとまりに改行があるか。
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ahead {
    pub next: Next,
    pub broke: bool,
}

impl From<Next> for Ahead {
    fn from(next: Next) -> Ahead {
        Ahead { next, broke: false }
    }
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
    Break { len: u8 },
    Char(char),
}

/// 続いた空白と改行を、CSS Text 3 の決まりで処理する。
///
/// `tab_width` は `pre-line` のタブが [`Run`] の区切り方で占める字数。
pub(crate) fn process(
    text: &str,
    mode: Mode,
    tab_width: usize,
    carry: &mut Carry,
    ahead: impl Into<Ahead>,
) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    let mut cur: Option<Open> = None;
    // 実際の字を続けて載せられる位置（現在の `cur` の次の字の位置）。
    let mut expected = 0usize;
    walk(text, mode, tab_width, carry, ahead.into(), |off, raw, c| {
        push_real(&mut runs, &mut cur, &mut expected, (off, raw), c)
    });
    if let Some(open) = cur.take() {
        runs.push(open.run);
    }
    runs
}

/// [`process`] の中身。残る字を順に `emit`（処理の後の位置、処理の前の番号、字）へ渡す。
fn walk(
    text: &str,
    mode: Mode,
    tab_width: usize,
    carry: &mut Carry,
    ahead: Ahead,
    mut emit: impl FnMut(usize, usize, char),
) {
    let next = ahead.next;
    // 字の列は溜めず、空白と改行のまとまりの分だけを `group` に持つ。
    let mut units = tokenize(text, mode).peekable();
    let mut group: Vec<Unit> = Vec::new();
    let width = |u: &Unit| -> usize {
        match (u, mode) {
            (Unit::Space { tab: true }, Mode::PreLine) => tab_width,
            (Unit::Space { tab: true }, Mode::Collapse) => 0,
            (Unit::Space { tab: false }, _) | (Unit::Char(_), _) => 1,
            (Unit::Break { .. }, Mode::PreLine) => 1,
            (Unit::Break { .. }, Mode::Collapse) => 0,
        }
    };

    // 元の文字列で占める字数。CR と LF の組は、改行 1 つで 2 字。
    let raw_width = |u: &Unit| -> usize {
        match u {
            Unit::Break { len } => usize::from(*len),
            _ => 1,
        }
    };

    let mut off = 0usize;
    let mut raw = 0usize;
    let mut at_space = carry.at_space;
    let mut prev = carry.prev;
    let mut broke = carry.broke;

    // まだ何も読んでいない（行内の頭）。
    let mut at_head = true;
    while let Some(unit) = units.next() {
        let head = std::mem::replace(&mut at_head, false);
        match unit {
            Unit::Char(c) => {
                emit(off, raw, c);
                off += 1;
                raw += 1;
                at_space = false;
                broke = false;
                prev = Some(c);
            }
            _ => {
                // 空白と改行のまとまり。
                group.clear();
                group.push(unit);
                while let Some(more) = units.next_if(|u| !matches!(u, Unit::Char(_))) {
                    group.push(more);
                }
                let breaks_here = group.iter().any(|u| matches!(u, Unit::Break { .. }));
                // 行内の境で切れたまとまりは、前後の行内の改行も合わせて見る。
                let has_break =
                    breaks_here || (head && carry.broke) || (units.peek().is_none() && ahead.broke);
                broke = has_break;
                let following = match units.peek() {
                    Some(&Unit::Char(c)) => Next::Char(c),
                    Some(_) => Next::Other,
                    None => next,
                };
                // 空白 1 つにまとめるときに残す字。半角の空白があればその 1 字、無ければ初めの字。
                let survivor = group
                    .iter()
                    .position(|u| matches!(u, Unit::Space { tab: false }))
                    .unwrap_or(0);
                if breaks_here && mode == Mode::PreLine {
                    // 改行は残し、周りの空白は消す。
                    for u in &group {
                        if matches!(u, Unit::Break { .. }) {
                            emit(off, raw, '\n');
                        }
                        off += width(u);
                        raw += raw_width(u);
                    }
                    at_space = true;
                    prev = Some('\n');
                } else {
                    let keep = !at_space
                        && if has_break && mode == Mode::Collapse {
                            // segment break の変換。前後の空白ごと、空白 1 つか何もなしにする。
                            !matches!(following, Next::LineEnd)
                                && !joins_without_space(prev, following)
                        } else {
                            // 行の末の空白は残さない。
                            mode == Mode::PreLine || !matches!(following, Next::LineEnd)
                        };
                    for (k, u) in group.iter().enumerate() {
                        if k == survivor && keep {
                            emit(off, raw, ' ');
                            at_space = true;
                            prev = Some(' ');
                        }
                        off += width(u);
                        raw += raw_width(u);
                    }
                }
            }
        }
    }
    *carry = Carry {
        at_space,
        prev,
        broke,
    };
}

fn tokenize(text: &str, mode: Mode) -> impl Iterator<Item = Unit> + '_ {
    let mut chars = text.chars().peekable();
    std::iter::from_fn(move || {
        Some(match chars.next()? {
            ' ' => Unit::Space { tab: false },
            '\t' => Unit::Space { tab: true },
            '\n' => Unit::Break { len: 1u8 },
            // HTML は CRLF も CR だけも 1 つの改行として読む。`pre-line` では以前のまま字として残す。
            '\r' if mode == Mode::Collapse => {
                let len = 1 + u8::from(chars.next_if_eq(&'\n').is_some());
                Unit::Break { len }
            }
            c => Unit::Char(c),
        })
    })
}

/// 組み立てている途中の [`Run`] と、その `text` の字数（字を足すたびに数え直さないため）。
struct Open {
    run: Run,
    chars: usize,
    /// 足した最後の字の、処理の前の番号。
    last: usize,
}

impl Open {
    fn new(offset: usize) -> Open {
        Open {
            run: Run {
                text: String::new(),
                offset,
                jumps: Jumps::default(),
            },
            chars: 0,
            last: 0,
        }
    }

    fn push(&mut self, c: char, raw: usize) {
        if self.chars > 0 && raw != self.last + 1 {
            self.run.jumps.push(self.chars, raw);
        }
        self.last = raw;
        self.run.text.push(c);
        self.chars += 1;
    }
}

/// 本文の字を `cur` の続きに足す。位置が続かないときは、新しい [`Run`] を始める。
fn push_real(
    runs: &mut Vec<Run>,
    cur: &mut Option<Open>,
    expected: &mut usize,
    (off, raw): (usize, usize),
    c: char,
) {
    if cur.is_some() && *expected != off {
        runs.extend(cur.take().map(|open| open.run));
    }
    cur.get_or_insert_with(|| Open::new(raw)).push(c, raw);
    *expected = off + 1;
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
pub(crate) fn is_wide_non_hangul(c: char) -> bool {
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

    fn run(text: &str, mode: Mode, next: Next) -> (Vec<(String, usize)>, Carry) {
        let mut carry = Carry::LINE_START;
        let runs = process(text, mode, 4, &mut carry, next);
        (
            runs.into_iter().map(|r| (r.text, r.offset)).collect(),
            carry,
        )
    }

    fn joined(text: &str) -> String {
        let (runs, _) = run(text, Mode::Collapse, Next::Other);
        runs.into_iter().map(|r| r.0).collect()
    }

    #[test]
    fn english_break_becomes_a_space_at_its_own_position() {
        let (runs, _) = run("one\nthing", Mode::Collapse, Next::Other);
        assert_eq!(
            runs,
            vec![("one ".to_string(), 0), ("thing".to_string(), 4)]
        );
    }

    #[test]
    fn a_run_tells_which_character_each_of_its_characters_came_from() {
        let mut carry = Carry::LINE_START;
        let runs = process("和\n和", Mode::Collapse, 0, &mut carry, Next::LineEnd);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].raws().collect::<Vec<_>>(), [0, 2]);
        assert_eq!(Run::from_raws("和和".to_string(), &[0, 2]), runs[0]);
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
        assert_eq!(runs, vec![("本文".to_string(), 0)]);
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
    fn many_tabs_in_one_run_take_linear_time() {
        // タブが 1 字の幅なら、タブで区切った字はすべて 1 つの `Run` に続く。
        crate::test_scaling::assert_not_quadratic("pre-line のタブ", 20_000, |n| {
            let text = "a\t".repeat(n);
            let start = crate::test_scaling::Stopwatch::start();
            let mut carry = Carry::LINE_START;
            let runs = process(&text, Mode::PreLine, 1, &mut carry, Next::Other);
            let spent = start.elapsed();
            assert_eq!(runs.len(), 1);
            assert_eq!(runs[0].text.len(), 2 * n);
            spent
        });
    }

    #[test]
    fn positions_skip_only_what_was_removed() {
        // a(0) 空白(1) 空白(2) b(3): 2 つ目の空白を取り除くので b は 3 のまま。
        let (runs, _) = run("a  b", Mode::Collapse, Next::Other);
        assert_eq!(runs, vec![("a ".to_string(), 0), ("b".to_string(), 3)]);
    }

    #[test]
    fn pre_line_keeps_breaks_and_collapses_the_rest() {
        let (runs, carry) = run("a   b \n  c", Mode::PreLine, Next::Other);
        let text: String = runs.iter().map(|r| r.0.as_str()).collect();
        assert_eq!(text, "a b\nc");
        // 位置は、処理の前の字の番号。
        assert_eq!(runs.last().map(|r| r.1), Some(9));
        assert!(!carry.at_space);
    }
}
