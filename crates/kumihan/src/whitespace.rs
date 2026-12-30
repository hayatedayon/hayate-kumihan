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
        let preformatted = self.is_preformatted();
        let mut edges = self.flips().iter().copied().peekable();
        let mut flipped = false;
        let mut chars = text.chars().zip(0u32..).peekable();
        std::iter::from_fn(move || {
            let (c, i) = chars.next()?;
            Some(if preformatted {
                // CR と LF の組は改行 1 字。
                c != '\r' || chars.peek().is_none_or(|&(next, _)| next != '\n')
            } else {
                while edges.next_if_eq(&i).is_some() {
                    flipped = !flipped;
                }
                !is_dropped_from_plain(c) ^ flipped
            })
        })
    }

    /// 字の番号がそのまま本文の位置になる（すべての字が本文の字）か。
    pub fn is_default(&self, text: &str) -> bool {
        match self.is_preformatted() {
            true => !text.contains("\r\n"),
            false => self.flips().is_empty() && !text.bytes().any(is_dropped_byte),
        }
    }

    /// `text` の本文の字の数。
    pub fn count(&self, text: &str) -> usize {
        if self.is_default(text) {
            return text.chars().count();
        }
        if self.is_preformatted() {
            return text.chars().count() - text.matches("\r\n").count();
        }
        // [`PlainMask::counted`] と同じ判定。反復子を通すと、展開されるかどうかで手間が 2 倍変わる。
        let mut edges = self.flips().iter().copied().peekable();
        let mut flipped = false;
        let mut count = 0;
        for (c, i) in text.chars().zip(0u32..) {
            while edges.next_if_eq(&i).is_some() {
                flipped = !flipped;
            }
            count += usize::from(!is_dropped_from_plain(c) ^ flipped);
        }
        count
    }

    /// `text` の本文の字を `out` に足し、足した字数を返す。空白 1 つになる改行とタブは、空白に
    /// する。`pre` の類の要素の中は、タブと改行を書いたとおりに残す（CR だけの改行は LF にする）。
    pub fn push_plain(&self, text: &str, out: &mut String) -> usize {
        if self.is_preformatted() && text.contains('\r') {
            let lines = text.replace("\r\n", "\n").replace('\r', "\n");
            out.push_str(&lines);
            return lines.chars().count();
        }
        if self.is_preformatted() || self.is_default(text) {
            out.push_str(text);
            return text.chars().count();
        }
        // 境から境までをまとめて足す。境の番号は字の番号なので、ASCII だけならバイトの番号と同じ。
        let ascii = text.is_ascii();
        let mut rest = text;
        let (mut start, mut count, mut flipped) = (0u32, 0usize, false);
        let mut edges = self.flips().iter().copied();
        loop {
            let edge = edges.next();
            let len = match edge {
                Some(edge) => {
                    let chars = (edge - start) as usize;
                    start = edge;
                    match ascii {
                        true => chars,
                        false => rest
                            .char_indices()
                            .nth(chars)
                            .map_or(rest.len(), |(at, _)| at),
                    }
                }
                None => rest.len(),
            };
            let (mut part, after) = rest.split_at(len);
            rest = after;
            // 改行・CR・タブは、境の外では落とし、中ではそれだけを空白にして残す。
            while let Some(at) = part.bytes().position(is_dropped_byte) {
                if flipped {
                    out.push(' ');
                    count += 1;
                } else {
                    out.push_str(&part[..at]);
                    count += part[..at].chars().count();
                }
                part = &part[at + 1..];
            }
            if !flipped {
                out.push_str(part);
                count += match ascii {
                    true => part.len(),
                    false => part.chars().count(),
                };
            }
            if edge.is_none() {
                return count;
            }
            flipped = !flipped;
        }
    }

    /// 字ごとの「本文の字か」から印を作る。`pre` の類の要素の外の字にだけ使う。
    pub fn from_counted(text: &str, counted: impl IntoIterator<Item = bool>) -> PlainMask {
        let mut flips = Vec::new();
        let mut flipped = false;
        for ((c, i), counted) in text.chars().zip(0u32..).zip(counted) {
            if (!is_dropped_from_plain(c) ^ flipped) != counted {
                flipped = !flipped;
                flips.push(i);
            }
        }
        PlainMask((!flips.is_empty()).then(|| Box::new(flips)))
    }

    /// `white-space: normal` の処理（組版と同じ [`process`]）で `text` に残る字を、本文の字にする印。
    /// 本文の印には字の並びは要らないので、[`Run`] は作らない。
    #[cfg(test)]
    pub fn from_process(text: &str, carry: &mut Carry, ahead: Ahead) -> PlainMask {
        Self::write_process(text, carry, ahead, true, None).0
    }

    /// [`from_process`](PlainMask::from_process) の印を作りながら、同じ 1 回の走査で本文の字を
    /// `out` に足し、足した字数も返す。印が要らない読みは `keep` を偽にして、印を作らない。
    pub(crate) fn write_process(
        text: &str,
        carry: &mut Carry,
        ahead: Ahead,
        keep: bool,
        out: Option<&mut String>,
    ) -> (PlainMask, usize) {
        let mut marks = Marks {
            keep,
            out,
            edges: Vec::new(),
            flipped: false,
            count: 0,
        };
        walk(text, Mode::Collapse, 0, carry, ahead, &mut marks);
        let count = marks.count;
        let mut edges = marks.edges;
        edges.shrink_to_fit();
        (
            PlainMask((!edges.is_empty()).then(|| Box::new(edges))),
            count,
        )
    }
}

/// [`walk`] の結果から [`PlainMask`] の境を作り、本文の字を書き出す。残る字は [`Sink::text`] と
/// [`Sink::space`] に渡る字で、改行やタブから残る 1 字も空白なので、ここで書ける。
struct Marks<'a> {
    keep: bool,
    out: Option<&'a mut String>,
    edges: Vec<u32>,
    flipped: bool,
    /// 本文の字の数。
    count: usize,
}

impl Marks<'_> {
    /// `raw` 字目から、残る（`kept`）かどうかと、改行・タブか（`dropped`）が同じ字が続く。
    fn mark(&mut self, raw: usize, kept: bool, dropped: bool) {
        if self.keep && (kept == dropped) != self.flipped {
            self.flipped = !self.flipped;
            self.edges.extend(u32::try_from(raw).ok());
        }
    }
}

impl Sink for Marks<'_> {
    fn text(&mut self, _off: usize, raw: usize, text: &str, chars: usize) {
        self.mark(raw, true, false);
        self.count += chars;
        if let Some(out) = self.out.as_deref_mut() {
            out.push_str(text);
        }
    }

    // `Collapse` の処理で残る空白は、元が改行やタブでも空白 1 つ。
    fn space(&mut self, _off: usize, raw: usize, c: char, from: u8) {
        self.mark(raw, true, is_dropped_byte(from));
        self.count += 1;
        if let Some(out) = self.out.as_deref_mut() {
            out.push(c);
        }
    }

    fn dropped(&mut self, raw: usize, from: u8) {
        self.mark(raw, false, is_dropped_byte(from));
    }
}

fn is_dropped_byte(byte: u8) -> bool {
    matches!(byte, b'\n' | b'\r' | b'\t')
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

/// [`walk`] の行き先。処理の前の字は順に渡る。続けて取り除く半角の空白は、初めの 1 字だけを
/// [`Sink::dropped`] へ渡す。
trait Sink {
    /// そのまま残る字の続き（字と字の間の半角の空白 1 つを含む）。`chars` は字数。
    fn text(&mut self, off: usize, raw: usize, text: &str, chars: usize);
    /// 残る空白か改行。`c` は処理の後の字、`from` は処理の前のバイト。
    fn space(&mut self, off: usize, raw: usize, c: char, from: u8);
    /// 取り除く空白か改行。
    fn dropped(&mut self, raw: usize, from: u8);
}

/// [`Run`] を作る行き先。
#[derive(Default)]
struct Runs {
    runs: Vec<Run>,
    cur: Option<Open>,
    /// 実際の字を続けて載せられる位置（現在の `cur` の次の字の位置）。
    expected: usize,
}

impl Runs {
    /// `off` の位置の字を載せる [`Run`]。位置が続かないときは、新しい [`Run`] を始める。
    fn at(&mut self, off: usize, raw: usize) -> &mut Open {
        if self.cur.is_some() && self.expected != off {
            self.runs.extend(self.cur.take().map(|open| open.run));
        }
        self.cur.get_or_insert_with(|| Open::new(raw))
    }
}

impl Sink for Runs {
    fn text(&mut self, off: usize, raw: usize, text: &str, chars: usize) {
        self.at(off, raw).push_str(text, chars, raw);
        self.expected = off + chars;
    }

    fn space(&mut self, off: usize, raw: usize, c: char, _from: u8) {
        self.at(off, raw)
            .push_str(c.encode_utf8(&mut [0; 4]), 1, raw);
        self.expected = off + 1;
    }

    fn dropped(&mut self, _raw: usize, _from: u8) {}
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
    let mut sink = Runs::default();
    walk(text, mode, tab_width, carry, ahead.into(), &mut sink);
    sink.runs.extend(sink.cur.take().map(|open| open.run));
    sink.runs
}

/// [`process`] の中身。そのまま残る字の続きはまとめて、ほかの空白と改行は 1 つずつ `sink` へ渡す。
fn walk(
    text: &str,
    mode: Mode,
    tab_width: usize,
    carry: &mut Carry,
    ahead: Ahead,
    sink: &mut impl Sink,
) {
    let bytes = text.as_bytes();
    // `pre-line` では CR を字として残す。`normal` では CRLF も CR だけも 1 つの改行。
    let collapse = mode == Mode::Collapse;
    let is_white = |b: u8| matches!(b, b' ' | b'\t' | b'\n') || (b == b'\r' && collapse);
    let width = |b: u8| -> usize {
        match (b, mode) {
            (b'\t', Mode::PreLine) => tab_width,
            (b'\t', Mode::Collapse) => 0,
            (b' ', _) => 1,
            (_, Mode::PreLine) => 1,
            (_, Mode::Collapse) => 0,
        }
    };
    // まとまりの中の、空白か改行の 1 つ分の（元のバイト、元の字数）。
    let units = |group: std::ops::Range<usize>| {
        let mut at = group.start;
        std::iter::from_fn(move || {
            let b = *bytes[..group.end].get(at)?;
            let len = 1 + usize::from(b == b'\r' && bytes[..group.end].get(at + 1) == Some(&b'\n'));
            at += len;
            Some((b, len))
        })
    };

    let mut off = 0usize;
    let mut raw = 0usize;
    let mut at = 0usize;
    let mut at_space = carry.at_space;
    let mut prev = carry.prev;
    let mut broke = carry.broke;

    while at < bytes.len() {
        if !is_white(bytes[at]) {
            // 字と字の間の半角の空白 1 つは、どちらの扱いでもそのまま残るので、続きに含める。
            let mut end = at + 1;
            while let Some(&b) = bytes.get(end) {
                if !is_white(b) {
                    end += 1;
                } else if b == b' ' && bytes.get(end + 1).is_some_and(|&next| !is_white(next)) {
                    end += 2;
                } else {
                    break;
                }
            }
            let run = &text[at..end];
            let chars = run.chars().count();
            // 字の後ろの続いた半角の空白は、次も字なら、1 つが必ず残る。空白ばかりの本文のために、
            // 残る 1 つは字の続きと一緒に渡し、次の字まで進む。
            let spaces = bytes[end..].iter().take_while(|&&b| b == b' ').count();
            if spaces > 0 && bytes.get(end + spaces).is_some_and(|&next| !is_white(next)) {
                sink.text(off, raw, &text[at..end + 1], chars + 1);
                // ここに来るのは、続きに含めなかった 2 つ以上の空白だけ。
                sink.dropped(raw + chars + 1, b' ');
                off += chars + spaces;
                raw += chars + spaces;
                at_space = false;
                broke = false;
                at = end + spaces;
                prev = Some(' ');
                continue;
            }
            sink.text(off, raw, run, chars);
            off += chars;
            raw += chars;
            at_space = false;
            broke = false;
            prev = run.chars().next_back();
            at = end;
            continue;
        }
        // 半角の空白だけのまとまりは、改行の扱いを見ずに決まる。
        let spaces = bytes[at..].iter().take_while(|&&b| b == b' ').count();
        if spaces > 0 && bytes.get(at + spaces).is_none_or(|&b| !is_white(b)) {
            let end = at + spaces;
            let has_break = (at == 0 && carry.broke) || (end == bytes.len() && ahead.broke);
            if !(has_break && collapse) {
                broke = has_break;
                let line_end = end == bytes.len() && matches!(ahead.next, Next::LineEnd);
                let keep = !at_space && (mode == Mode::PreLine || !line_end);
                if keep {
                    sink.space(off, raw, ' ', b' ');
                    at_space = true;
                    prev = Some(' ');
                }
                let kept = usize::from(keep);
                if spaces > kept {
                    sink.dropped(raw + kept, b' ');
                }
                off += spaces;
                raw += spaces;
                at = end;
                continue;
            }
        }
        // 空白と改行のまとまり。
        let end = bytes[at..]
            .iter()
            .position(|&b| !is_white(b))
            .map_or(bytes.len(), |n| at + n);
        let breaks_here = bytes[at..end]
            .iter()
            .any(|&b| b == b'\n' || (b == b'\r' && collapse));
        // 行内の境で切れたまとまりは、前後の行内の改行も合わせて見る。
        let has_break =
            breaks_here || (at == 0 && carry.broke) || (end == bytes.len() && ahead.broke);
        broke = has_break;
        let following = text[end..].chars().next().map_or(ahead.next, Next::Char);
        if breaks_here && mode == Mode::PreLine {
            // 改行は残し、周りの空白は消す。
            for (b, len) in units(at..end) {
                if b == b'\n' {
                    sink.space(off, raw, '\n', b);
                } else {
                    sink.dropped(raw, b);
                }
                off += width(b);
                raw += len;
            }
            at_space = true;
            prev = Some('\n');
        } else {
            let keep = !at_space
                && if has_break && collapse {
                    // segment break の変換。前後の空白ごと、空白 1 つか何もなしにする。
                    !matches!(following, Next::LineEnd) && !joins_without_space(prev, following)
                } else {
                    // 行の末の空白は残さない。
                    mode == Mode::PreLine || !matches!(following, Next::LineEnd)
                };
            // 空白 1 つにまとめるときに残す字。半角の空白があればその 1 字、無ければ初めの字。
            let survivor = units(at..end).position(|(b, _)| b == b' ').unwrap_or(0);
            for (k, (b, len)) in units(at..end).enumerate() {
                if k == survivor && keep {
                    sink.space(off, raw, ' ', b);
                    at_space = true;
                    prev = Some(' ');
                } else {
                    sink.dropped(raw, b);
                }
                if len == 2 {
                    sink.dropped(raw + 1, b'\n');
                }
                off += width(b);
                raw += len;
            }
        }
        at = end;
    }
    *carry = Carry {
        at_space,
        prev,
        broke,
    };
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

    /// 処理の前の番号が `raw` から続く `chars` 字の `text` を足す。
    fn push_str(&mut self, text: &str, chars: usize, raw: usize) {
        if self.chars > 0 && raw != self.last + 1 {
            self.run.jumps.push(self.chars, raw);
        }
        self.last = raw + chars - 1;
        self.run.text.push_str(text);
        self.chars += chars;
    }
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

    /// [`PlainMask::count`] は、どの印でも [`PlainMask::counted`] の数と同じ。
    #[test]
    fn the_count_of_a_mask_is_the_number_of_counted_characters() {
        let text = "ab \n\tc\r\nd\r漢 \n  e";
        let mut masks = vec![PlainMask::default(), PlainMask::preformatted()];
        let len = text.chars().count();
        for step in 1..4 {
            masks.push(PlainMask::from_counted(
                text,
                (0..len).map(|i| i % (step + 1) != 0),
            ));
        }
        for mask in masks {
            let expected = mask.counted(text).filter(|&counted| counted).count();
            assert_eq!(mask.count(text), expected, "{mask:?}");
        }
    }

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
