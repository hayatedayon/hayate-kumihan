//! PDF の字の場所。内容の流れの字の状態を追い、今の行の文字列の横で、字ごとの
//! 場所を控える。行の切れ目と空白の決まりは、本文を作る側に任せて変えない。
//!
//! 座標はページの座標（PDF の利用者空間、y は上向き）で持つ。画像の上の割合へは、
//! 画像を置いた変形を渡して直す。
//!
//! 字の高さは、フォントの寸法を読まず、字の大きさの -0.12〜0.88 倍の全角の枠とする
//! （縦書きの原点の既定の値 880 と揃う）。

use std::collections::HashMap;
use std::rc::Rc;

use lopdf::{Dictionary, Document, Object};

use super::{
    core14, deref, dict_num, dict_nums, dict_of, get, matrix_compose, Matrix, Operand, IDENTITY,
};
use super::{name_of, obj_num, MAX_CONTENT_BYTES, MAX_COORDINATE, MAX_GRAPHICS_STACK};

/// 1 ページの続きの数の上限。超えたページは字の場所を作らない。
const MAX_PAGE_RUNS: usize = 200_000;
/// 1 ページの場所を持つ字の数の上限。超えたページは字の場所を作らない。
const MAX_PAGE_CHARS: usize = 1_000_000;
/// 1 バイトのフォントの幅の数の上限。
const MAX_SIMPLE_WIDTHS: usize = 256;
/// CID のフォントの `W`・`W2` の範囲の数の上限。
const MAX_CID_RANGES: usize = 16_384;
/// `W`・`W2` の配列で読む要素の数の上限。
const MAX_CID_ELEMENTS: usize = 262_144;
/// 本 1 冊で控える幅の数の上限。超えた分のフォントは、幅の無いフォントとして扱う。
const MAX_BOOK_WIDTHS: usize = 4 * 1024 * 1024;
/// 本文に空白を足す `TJ` の飛びの大きさ。これより大きく飛ぶ所で続きを切る。
const JUMP: f64 = 250.0;
/// 全角の枠の下端と上端（字の大きさを 1 とする）。
const EM_BOTTOM: f64 = -0.12;
const EM_TOP: f64 = 0.88;

/// CID の範囲ごとの値。`values` が 1 つなら範囲の全部に、そうでなければ
/// 範囲の先頭から 1 つずつに当たる。
#[derive(Debug)]
struct CidRange<T> {
    first: u32,
    last: u32,
    values: Vec<T>,
}

fn lookup<T: Copy>(ranges: &[CidRange<T>], cid: u32) -> Option<T> {
    let at = ranges.partition_point(|range| range.first <= cid);
    let range = ranges.get(at.checked_sub(1)?)?;
    if cid > range.last {
        return None;
    }
    match range.values.as_slice() {
        [only] => Some(*only),
        values => values.get((cid - range.first) as usize).copied(),
    }
}

/// フォントの幅。どの値も、字の大きさ 1 のときの字の空間の長さ。
#[derive(Debug)]
pub(super) struct Metrics {
    widths: Widths,
    vertical: Option<Vertical>,
}

#[derive(Debug)]
enum Widths {
    /// 幅の分からないフォント。
    Unknown { width: f64 },
    /// 幅の表が無くても、どの字も同じ幅だと決まっている標準のフォント。
    Fixed { width: f64 },
    /// 幅の表の無い標準の Helvetica・Times。符号化を通した、コードごとの幅（1/1000）。
    /// 表に字の無いコードは [`core14::N`]。
    Standard { widths: Box<[u16; 256]> },
    Simple {
        first: u32,
        widths: Vec<f32>,
        missing: f32,
    },
    Cid {
        default: f32,
        ranges: Vec<CidRange<f32>>,
        /// 文字コードが CID そのものか。そうでないと `W` を引けない。
        identity: bool,
    },
}

#[derive(Debug)]
struct Vertical {
    /// `DW2` の縦の進み（下向きが負）。
    advance: f32,
    /// `W2` の縦の進みと、原点の横の位置。
    ranges: Vec<CidRange<(f32, f32)>>,
}

impl Metrics {
    fn unknown(width: f64) -> Metrics {
        Metrics {
            widths: Widths::Unknown { width },
            vertical: None,
        }
    }

    fn fixed(width: f64) -> Metrics {
        Metrics {
            widths: Widths::Fixed { width },
            vertical: None,
        }
    }

    /// 文字コードの幅と、幅が近似か。
    fn width(&self, code: u32) -> (f64, bool) {
        match &self.widths {
            Widths::Unknown { width } => (*width, true),
            Widths::Fixed { width } => (*width, false),
            Widths::Standard { widths } => match widths.get(code as usize) {
                Some(&width) if width != core14::N => (f64::from(width) / 1000.0, false),
                _ => (0.5, true),
            },
            Widths::Simple {
                first,
                widths,
                missing,
            } => {
                let width = code
                    .checked_sub(*first)
                    .and_then(|at| widths.get(at as usize))
                    .copied()
                    .unwrap_or(*missing);
                (f64::from(width), false)
            }
            Widths::Cid {
                default,
                ranges,
                identity,
            } => {
                let found = identity.then(|| lookup(ranges, code)).flatten();
                (f64::from(found.unwrap_or(*default)), !identity)
            }
        }
    }

    /// 縦書きの、文字コードの進みと原点の横の位置。横書きのフォントは `None`。
    fn vertical(&self, code: u32) -> Option<(f64, f64)> {
        let vertical = self.vertical.as_ref()?;
        let found = match &self.widths {
            Widths::Cid { identity: true, .. } => lookup(&vertical.ranges, code),
            _ => None,
        };
        Some(match found {
            Some((advance, x)) => (f64::from(advance), f64::from(x)),
            None => (f64::from(vertical.advance), self.width(code).0 / 2.0),
        })
    }
}

/// 本 1 冊で使い回すフォントの幅。鍵はフォントの辞書の場所。
#[derive(Default)]
pub(super) struct MetricsCache {
    fonts: HashMap<usize, Rc<Metrics>>,
    widths: usize,
    /// 次のページで使い回す領域。
    spare: PageText,
}

impl MetricsCache {
    /// 使い終えたページの領域を、次のページのために受け取る。
    pub(super) fn recycle(&mut self, mut page: PageText) {
        // 場所を追わなかったページの空の領域で、大きい方を捨てない。
        if page.ends.capacity() < self.spare.ends.capacity() {
            return;
        }
        page.lines.clear();
        page.runs.clear();
        page.ends.clear();
        page.overflow = false;
        self.spare = page;
    }

    fn get(&mut self, doc: &Document, font: &Dictionary) -> Rc<Metrics> {
        let key = std::ptr::from_ref(font) as usize;
        if let Some(found) = self.fonts.get(&key) {
            return found.clone();
        }
        let room = MAX_BOOK_WIDTHS.saturating_sub(self.widths);
        let (metrics, used) = read_metrics(doc, font, room);
        self.widths += used;
        let metrics = Rc::new(metrics);
        self.fonts.insert(key, metrics.clone());
        metrics
    }
}

/// 有限で、座標の上限の中の数。
fn number(doc: &Document, obj: &Object) -> Option<f64> {
    obj_num(doc, obj).filter(|v| v.is_finite() && v.abs() <= MAX_COORDINATE)
}

/// フォントの辞書から幅を読む。2 つ目は控えた幅の数で、`room` を超えない。
fn read_metrics(doc: &Document, font: &Dictionary, room: usize) -> (Metrics, usize) {
    let subtype = get(doc, font, "Subtype")
        .and_then(name_of)
        .unwrap_or_default();
    if subtype == "Type0" {
        return read_cid_metrics(doc, font, room);
    }
    // Type3 の字の空間は `FontMatrix` が決め、ほかは 1/1000。
    let unit = if subtype == "Type3" {
        dict_nums(doc, font, "FontMatrix")
            .and_then(|m| m.first().copied())
            .filter(|v| v.is_finite() && v.abs() <= MAX_COORDINATE)
            .unwrap_or(0.001)
    } else {
        0.001
    };
    let base_font = get(doc, font, "BaseFont").and_then(name_of);
    let unknown = match base_font.as_deref() {
        Some("Courier" | "Courier-Bold" | "Courier-Oblique" | "Courier-BoldOblique") => {
            (Metrics::fixed(0.6), 0)
        }
        _ => (Metrics::unknown(0.5), 0),
    };
    let Some(Object::Array(items)) = get(doc, font, "Widths") else {
        let face = base_font.as_deref().and_then(standard_face);
        let widths = face
            .filter(|_| subtype != "Type3" && room >= 256)
            .and_then(|face| standard_widths(doc, font, face));
        return match widths {
            Some(widths) => {
                let metrics = Metrics {
                    widths: Widths::Standard { widths },
                    vertical: None,
                };
                (metrics, 256)
            }
            None => unknown,
        };
    };
    let first = dict_num(doc, font, "FirstChar").unwrap_or(0.0).max(0.0) as u32;
    let len = items.len().min(MAX_SIMPLE_WIDTHS).min(room);
    if len == 0 {
        return unknown;
    }
    let missing = get(doc, font, "FontDescriptor")
        .and_then(|o| dict_of(doc, o))
        .and_then(|d| get(doc, d, "MissingWidth"))
        .and_then(|o| number(doc, o))
        .unwrap_or(0.0);
    let widths = items[..len]
        .iter()
        .map(|o| (number(doc, o).unwrap_or(missing) * unit) as f32)
        .collect();
    let metrics = Metrics {
        widths: Widths::Simple {
            first,
            widths,
            missing: (missing * unit) as f32,
        },
        vertical: None,
    };
    (metrics, len)
}

/// 幅の表を省ける標準の書体の名前と、[`core14::WIDTHS`] の列。別名は PDF Reference の
/// 付録の、標準の 14 書体の代わりの名前。
fn standard_face(base_font: &str) -> Option<usize> {
    Some(match base_font {
        "Helvetica" | "Helvetica-Oblique" | "Arial" | "Arial,Italic" => 0,
        "Helvetica-Bold" | "Helvetica-BoldOblique" | "Arial,Bold" | "Arial,BoldItalic" => 1,
        "Times-Roman" | "TimesNewRoman" => 2,
        "Times-Bold" | "TimesNewRoman,Bold" => 3,
        "Times-Italic" | "TimesNewRoman,Italic" => 4,
        "Times-BoldItalic" | "TimesNewRoman,BoldItalic" => 5,
        _ => return None,
    })
}

/// フォントの `Encoding` を通した、コードごとの幅。知らない符号化は `None`。
fn standard_widths(doc: &Document, font: &Dictionary, face: usize) -> Option<Box<[u16; 256]>> {
    let table = |name: &[u8]| match name {
        b"StandardEncoding" => Some(&core14::STANDARD),
        b"WinAnsiEncoding" => Some(&core14::WIN_ANSI),
        b"MacRomanEncoding" => Some(&core14::MAC_ROMAN),
        _ => None,
    };
    let mut differences = None;
    let base = match get(doc, font, "Encoding") {
        None => &core14::STANDARD,
        Some(Object::Name(name)) => table(name)?,
        Some(encoding) => {
            let encoding = dict_of(doc, encoding)?;
            differences = get(doc, encoding, "Differences");
            match get(doc, encoding, "BaseEncoding") {
                Some(Object::Name(name)) => table(name)?,
                _ => &core14::STANDARD,
            }
        }
    };
    let width = |at: u16| {
        core14::WIDTHS
            .get(usize::from(at))
            .map_or(core14::N, |widths| widths[face])
    };
    let mut widths = Box::new([core14::N; 256]);
    for (to, &at) in widths.iter_mut().zip(base) {
        *to = width(at);
    }
    if let Some(Object::Array(items)) = differences {
        let mut code = None;
        for item in items {
            match item {
                Object::Integer(from) => code = usize::try_from(*from).ok(),
                Object::Name(name) => {
                    let Some(at) = code else {
                        continue;
                    };
                    if let Some(to) = widths.get_mut(at) {
                        *to = core14::NAMES
                            .binary_search_by(|known| known.as_bytes().cmp(name))
                            .map_or(core14::N, |found| width(found as u16));
                    }
                    code = at.checked_add(1);
                }
                _ => {}
            }
        }
    }
    Some(widths)
}

fn read_cid_metrics(doc: &Document, font: &Dictionary, room: usize) -> (Metrics, usize) {
    let descendant = match get(doc, font, "DescendantFonts") {
        Some(Object::Array(items)) => items.first().and_then(|o| dict_of(doc, o)),
        _ => None,
    };
    let (vertical_mode, identity) = writing_mode(doc, font);
    let mut used = 0;
    let default = descendant
        .and_then(|d| get(doc, d, "DW"))
        .and_then(|o| number(doc, o))
        .unwrap_or(1000.0);
    let ranges = descendant
        .and_then(|d| get(doc, d, "W"))
        .map(|w| {
            cid_ranges(doc, w, 1, room, &mut used, |values| {
                (values[0] / 1000.0) as f32
            })
        })
        .unwrap_or_default();
    let vertical = vertical_mode.then(|| {
        let advance = descendant
            .and_then(|d| dict_nums(doc, d, "DW2"))
            .and_then(|v| v.get(1).copied())
            .filter(|v| v.is_finite() && v.abs() <= MAX_COORDINATE)
            .unwrap_or(-1000.0);
        let ranges = descendant
            .and_then(|d| get(doc, d, "W2"))
            .map(|w| {
                let room = room.saturating_sub(used);
                cid_ranges(doc, w, 3, room, &mut used, |values| {
                    ((values[0] / 1000.0) as f32, (values[1] / 1000.0) as f32)
                })
            })
            .unwrap_or_default();
        Vertical {
            advance: (advance / 1000.0) as f32,
            ranges,
        }
    });
    let metrics = Metrics {
        widths: Widths::Cid {
            default: (default / 1000.0) as f32,
            ranges,
            identity,
        },
        vertical,
    };
    (metrics, used)
}

/// Type0 のフォントが縦書きか、文字コードが CID そのものか。
fn writing_mode(doc: &Document, font: &Dictionary) -> (bool, bool) {
    match get(doc, font, "Encoding") {
        Some(Object::Name(name)) => (name.ends_with(b"-V"), name.starts_with(b"Identity-")),
        Some(Object::Stream(cmap)) => {
            let mode = cmap
                .dict
                .get(b"WMode")
                .ok()
                .and_then(|o| number(doc, o))
                .or_else(|| cmap_writing_mode(cmap));
            (mode == Some(1.0), false)
        }
        _ => (false, false),
    }
}

/// CMap の本文の `/WMode 1 def`。
fn cmap_writing_mode(cmap: &lopdf::Stream) -> Option<f64> {
    let data = cmap
        .decompressed_content_with_limit(MAX_CONTENT_BYTES)
        .unwrap_or_else(|_| cmap.content.clone());
    let text = String::from_utf8_lossy(&data);
    let after = text.split_once("/WMode")?.1;
    after.split_whitespace().next()?.parse().ok()
}

/// `W`（値 1 つずつ）と `W2`（値 3 つずつ。控えるのは先の 2 つ）の配列を、
/// 範囲の並びにする。`c [..]` と `first last 値..` の 2 つの形がある。
fn cid_ranges<T: Copy>(
    doc: &Document,
    array: &Object,
    step: usize,
    room: usize,
    used: &mut usize,
    make: impl Fn(&[f64]) -> T,
) -> Vec<CidRange<T>> {
    let Some(Object::Array(items)) = deref(doc, array) else {
        return Vec::new();
    };
    let items = &items[..items.len().min(MAX_CID_ELEMENTS)];
    let mut ranges: Vec<CidRange<T>> = Vec::new();
    let mut taken = 0usize;
    let mut i = 0usize;
    let cid = |obj: &Object| number(doc, obj).filter(|v| *v >= 0.0).map(|v| v as u32);
    while i < items.len() && ranges.len() < MAX_CID_RANGES && taken < room {
        let Some(first) = cid(&items[i]) else { break };
        let Some(next) = items.get(i + 1).and_then(|o| deref(doc, o)) else {
            break;
        };
        if let Object::Array(list) = next {
            let count = (list.len().min(MAX_CID_ELEMENTS) / step).min(room - taken);
            let mut values = Vec::with_capacity(count);
            for group in list.chunks_exact(step).take(count) {
                let Some(nums) = group
                    .iter()
                    .map(|o| number(doc, o))
                    .collect::<Option<Vec<f64>>>()
                else {
                    break;
                };
                values.push(make(&nums));
            }
            if !values.is_empty() {
                taken += values.len();
                ranges.push(CidRange {
                    first,
                    last: first.saturating_add(values.len() as u32 - 1),
                    values,
                });
            }
            i += 2;
        } else {
            let Some(last) = cid(next).filter(|last| *last >= first) else {
                break;
            };
            let Some(nums) = items
                .get(i + 2..i + 2 + step)
                .and_then(|group| group.iter().map(|o| number(doc, o)).collect())
            else {
                break;
            };
            let nums: Vec<f64> = nums;
            taken += 1;
            ranges.push(CidRange {
                first,
                last,
                values: vec![make(&nums)],
            });
            i += 2 + step;
        }
    }
    *used += taken;
    ranges.sort_by_key(|range| range.first);
    ranges
}

/// 図形の状態と一緒に `q`・`Q` で積む、字の状態と今の変形。
#[derive(Clone)]
struct State {
    ctm: Matrix,
    font: Option<Rc<Metrics>>,
    size: f64,
    char_space: f64,
    word_space: f64,
    /// 横の倍率（`Tz` の 1/100）。
    scale: f64,
    leading: f64,
    rise: f64,
    render: i64,
}

impl Default for State {
    fn default() -> State {
        State {
            ctm: IDENTITY,
            font: None,
            size: 0.0,
            char_space: 0.0,
            word_space: 0.0,
            scale: 1.0,
            leading: 0.0,
            rise: 0.0,
            render: 0,
        }
    }
}

/// フォームや透明の覆いの中へ入る前の状態。
pub(super) struct Saved {
    state: State,
    stack: Vec<State>,
    dropped: usize,
    text: Matrix,
    line: Matrix,
    hidden: bool,
}

/// 1 回の字を描く演算子が出した、まっすぐな字の続き。
#[derive(Debug, Clone)]
pub(super) struct Run {
    /// 続きの始まりの、字の空間からページの座標への変形。
    matrix: Matrix,
    vertical: bool,
    /// 行の中で、続きの先頭の字が何字目か。
    first: u32,
    /// `PageText::ends` の中の、この続きの字の位置と数。
    ends_at: u32,
    chars: u32,
    /// 先頭の字の始まり。続きの始まりから、進む向きに測る。
    start: f32,
    /// 進みと直角の向きの、字の枠の両端。
    low: f32,
    high: f32,
    pub(super) invisible: bool,
    pub(super) approximate: bool,
}

/// ページの 1 行。
#[derive(Debug, Clone)]
pub(super) struct Line {
    /// 行の字数。
    #[cfg(test)]
    pub(super) chars: u32,
    /// `PageText::runs` の中の、この行の続き。
    pub(super) runs: std::ops::Range<usize>,
}

/// 1 ページの字の場所。行は本文の行と 1 対 1 に並ぶ。
#[derive(Debug, Default)]
pub(super) struct PageText {
    pub(super) lines: Vec<Line>,
    pub(super) runs: Vec<Run>,
    /// 字ごとの終わり。続きの始まりから、進む向きに測る。
    ends: Vec<f32>,
    /// 上限を超えて、場所を作らなかった。
    overflow: bool,
}

/// 作っている途中の続き。
struct Open {
    run: Run,
    /// 続きの始まりから今の位置まで。
    pen: f64,
}

/// 内容の流れを読む側が呼ぶ、字の場所の控え。`cache` が無いと何もしない。
#[derive(Default)]
pub(super) struct Positions {
    pub(super) cache: Option<MetricsCache>,
    state: State,
    stack: Vec<State>,
    /// 積み上げの上限で捨てた `q` の数。同じ数の `Q` は何も戻さない。
    dropped: usize,
    /// 今の状態と変形が使える数か。`None` はまだ見ていない。
    checked: Option<bool>,
    text: Matrix,
    line: Matrix,
    /// 中の字に場所を付けない（透明の覆いの中）。
    hidden: bool,
    open: Option<Open>,
    page: PageText,
    /// 今の行の字数。
    chars: u32,
    /// 今の行の最初の続き。
    line_runs: usize,
}

fn usable(values: &[f64]) -> bool {
    values
        .iter()
        .all(|v| v.is_finite() && v.abs() <= MAX_COORDINATE)
}

/// 末尾の `N` 個の数。
fn tail<const N: usize>(operands: &[Operand]) -> Option<[f64; N]> {
    let from = operands.len().checked_sub(N)?;
    let mut out = [0.0; N];
    for (slot, operand) in out.iter_mut().zip(&operands[from..]) {
        let Operand::Num(value) = operand else {
            return None;
        };
        *slot = *value;
    }
    Some(out)
}

impl Positions {
    pub(super) fn new(mut cache: MetricsCache) -> Positions {
        Positions {
            page: std::mem::take(&mut cache.spare),
            cache: Some(cache),
            text: IDENTITY,
            line: IDENTITY,
            ..Positions::default()
        }
    }

    pub(super) fn ctm(&self) -> Matrix {
        self.state.ctm
    }

    pub(super) fn is_hidden(&self) -> bool {
        self.hidden
    }

    /// 字の状態と変形を変える演算子。字を描く演算子は `'`・`"` の改行と
    /// 間隔の指定だけを受ける。
    pub(super) fn operator(
        &mut self,
        doc: &Document,
        resources: Option<&Dictionary>,
        word: &str,
        operands: &[Operand],
    ) {
        if self.cache.is_none() {
            return;
        }
        self.checked = None;
        match word {
            "cm" => {
                if let Some(m) = tail::<6>(operands) {
                    self.state.ctm = matrix_compose(&self.state.ctm, &m);
                }
            }
            "q" => {
                if self.stack.len() < MAX_GRAPHICS_STACK {
                    self.stack.push(self.state.clone());
                } else {
                    self.dropped += 1;
                }
            }
            "Q" => {
                if self.dropped > 0 {
                    self.dropped -= 1;
                } else if let Some(state) = self.stack.pop() {
                    self.state = state;
                }
            }
            "BT" => {
                self.text = IDENTITY;
                self.line = IDENTITY;
            }
            "Tf" => {
                if let [.., Operand::Name(name), Operand::Num(size)] = operands {
                    self.state.size = *size;
                    let font = resources
                        .and_then(|r| get(doc, r, "Font"))
                        .and_then(|o| dict_of(doc, o))
                        .and_then(|d| d.get(name.as_bytes()).ok())
                        .and_then(|o| dict_of(doc, o));
                    self.state.font = match (font, &mut self.cache) {
                        (Some(font), Some(cache)) => Some(cache.get(doc, font)),
                        _ => None,
                    };
                }
            }
            "Tc" | "Tw" | "Tz" | "TL" | "Ts" | "Tr" => {
                if let Some([value]) = tail::<1>(operands) {
                    match word {
                        "Tc" => self.state.char_space = value,
                        "Tw" => self.state.word_space = value,
                        "Tz" => self.state.scale = value / 100.0,
                        "TL" => self.state.leading = value,
                        "Ts" => self.state.rise = value,
                        _ => self.state.render = value as i64,
                    }
                }
            }
            "Tm" => {
                if let Some(m) = tail::<6>(operands) {
                    self.text = m;
                    self.line = m;
                }
            }
            "Td" | "TD" => {
                if let Some([x, y]) = tail::<2>(operands) {
                    if word == "TD" {
                        self.state.leading = -y;
                    }
                    self.move_line(x, y);
                }
            }
            "T*" | "'" => self.move_line(0.0, -self.state.leading),
            "\"" => {
                if let [Operand::Num(word_space), Operand::Num(char_space), _] = operands {
                    self.state.word_space = *word_space;
                    self.state.char_space = *char_space;
                }
                self.move_line(0.0, -self.state.leading);
            }
            _ => {}
        }
    }

    fn move_line(&mut self, x: f64, y: f64) {
        self.line = matrix_compose(&self.line, &[1.0, 0.0, 0.0, 1.0, x, y]);
        self.text = self.line;
    }

    /// フォームや透明の覆いに入る。`matrix` はその中の変形。
    pub(super) fn enter(&mut self, matrix: &Matrix, hidden: bool) -> Saved {
        self.close_run();
        let saved = Saved {
            state: self.state.clone(),
            stack: std::mem::take(&mut self.stack),
            dropped: std::mem::take(&mut self.dropped),
            text: self.text,
            line: self.line,
            hidden: self.hidden,
        };
        self.state.ctm = matrix_compose(&self.state.ctm, matrix);
        self.checked = None;
        self.hidden |= hidden;
        saved
    }

    pub(super) fn leave(&mut self, saved: Saved) {
        self.close_run();
        self.state = saved.state;
        self.stack = saved.stack;
        self.dropped = saved.dropped;
        self.checked = None;
        self.text = saved.text;
        self.line = saved.line;
        self.hidden = saved.hidden;
    }

    /// 文字コード 1 つを描いた。`text` は本文に足した字。
    pub(super) fn glyph(&mut self, code: u32, single_byte: bool, text: &str) {
        if self.cache.is_none() {
            return;
        }
        // 字の場所を追うときだけ数える。
        let chars = text.chars().count();
        let first = self.chars;
        self.chars = self
            .chars
            .saturating_add(u32::try_from(chars).unwrap_or(u32::MAX));
        if self.hidden || self.page.overflow {
            return;
        }
        let state = &self.state;
        let metrics = state.font.as_deref();
        let (width, approximate) = metrics.map_or((0.5, true), |m| m.width(code));
        let vertical = metrics.and_then(|m| m.vertical(code));
        let word_space = if single_byte && code == 32 {
            state.word_space
        } else {
            0.0
        };
        // 字の枠の進み、進みと直角の両端。縦書きには横の倍率が掛からない。
        let (advance, low, high) = match vertical {
            Some((w1, origin_x)) => {
                let advance = -(w1 * state.size + state.char_space + word_space);
                let size = state.size * state.scale;
                let left = -origin_x * size;
                (advance, left, left + width * size)
            }
            None => (
                (width * state.size + state.char_space + word_space) * state.scale,
                EM_BOTTOM * state.size,
                EM_TOP * state.size,
            ),
        };
        let vertical = vertical.is_some();
        let (ctm, rise, invisible) = (state.ctm, state.rise, matches!(state.render, 3 | 7));
        // 状態と変形は、変える演算子が来た時にだけ見直す。字ごとに変わるのは、
        // 進みと字の枠と、今の位置。
        let settled = *self.checked.get_or_insert_with(|| {
            state.size != 0.0
                && usable(&[
                    state.size,
                    state.char_space,
                    state.word_space,
                    state.scale,
                    state.rise,
                ])
                && usable(&self.text[..4])
                && usable(&state.ctm)
        });
        let drawable = settled && usable(&[advance, low, high, self.text[4], self.text[5]]);
        // 大半の字はここ: 開いている横書きの続きに、1 字を足す。続きは字を描く文字列 1 つの中で
        // しか開いていないので、字の枠の両端は変わらない。
        if let Some(open) = &mut self.open {
            if drawable
                && chars == 1
                && !vertical
                && !open.run.vertical
                && self.page.ends.len() < MAX_PAGE_CHARS
                && self.page.runs.len() < MAX_PAGE_RUNS
            {
                open.run.approximate |= approximate;
                open.pen += advance;
                self.page.ends.push(open.pen as f32);
                open.run.chars += 1;
                self.advance(false, advance);
                return;
            }
        }
        if !drawable {
            self.close_run();
        } else if chars > 0 || self.open.is_some() {
            if self
                .open
                .as_ref()
                .is_some_and(|o| o.run.vertical != vertical)
            {
                self.close_run();
            }
            let room = MAX_PAGE_CHARS.saturating_sub(self.page.ends.len());
            if chars > room || self.page.runs.len() >= MAX_PAGE_RUNS {
                self.open = None;
                self.page = PageText {
                    overflow: true,
                    ..PageText::default()
                };
                return;
            }
            let open = self.open.get_or_insert_with(|| Open {
                run: Run {
                    matrix: matrix_compose(
                        &matrix_compose(&ctm, &self.text),
                        &[1.0, 0.0, 0.0, 1.0, 0.0, rise],
                    ),
                    vertical,
                    first,
                    ends_at: self.page.ends.len() as u32,
                    chars: 0,
                    start: 0.0,
                    low: low as f32,
                    high: high as f32,
                    invisible,
                    approximate: false,
                },
                pen: 0.0,
            });
            open.run.low = open.run.low.min(low as f32);
            open.run.high = open.run.high.max(high as f32);
            open.run.approximate |= approximate;
            // 1 つのコードが何字にもなる時は、幅を等しく分ける。
            for i in 1..=chars {
                let end = open.pen + advance * i as f64 / chars as f64;
                self.page.ends.push(end as f32);
                open.run.chars += 1;
            }
            open.pen += advance;
        }
        self.advance(vertical, advance);
    }

    /// 今の位置を、進む向きに `along` だけ動かす。
    fn advance(&mut self, vertical: bool, along: f64) {
        let (x, y) = if vertical {
            (0.0, -along)
        } else {
            (along, 0.0)
        };
        // 平行移動を掛けると、変わるのは移動の 2 項だけ。
        let [a, b, c, d, e, f] = &mut self.text;
        *e += *a * x + *c * y;
        *f += *b * x + *d * y;
    }

    /// `TJ` の数。大きく飛ぶ所で続きを切る。
    pub(super) fn adjust(&mut self, amount: f64) {
        if self.cache.is_none() || !amount.is_finite() {
            return;
        }
        if amount.abs() > JUMP {
            self.close_run();
        }
        let vertical = self
            .state
            .font
            .as_deref()
            .is_some_and(|m| m.vertical.is_some());
        let scale = if vertical { 1.0 } else { self.state.scale };
        // 数は今の位置から引く。縦書きでは上向きが正なので、下へ測る進みには足す。
        let toward = if vertical { 1.0 } else { -1.0 };
        let along = toward * amount / 1000.0 * self.state.size * scale;
        if let Some(open) = &mut self.open {
            open.pen += along;
        }
        self.advance(vertical, along);
    }

    /// 本文に、描かない空白を 1 つ足した。直前の続きの終わりに幅 0 で寄せる。
    pub(super) fn space(&mut self) {
        if self.cache.is_none() {
            return;
        }
        self.close_run();
        let at = self.chars;
        self.chars = self.chars.saturating_add(1);
        if self.page.runs.len() <= self.line_runs || self.page.ends.len() >= MAX_PAGE_CHARS {
            return;
        }
        let Some(run) = self.page.runs.last_mut() else {
            return;
        };
        if run.first + run.chars == at && run.chars > 0 {
            if let Some(&end) = self.page.ends.last() {
                self.page.ends.push(end);
                run.chars += 1;
            }
        }
    }

    /// 字を描く演算子の終わりと、続きの切れ目。
    pub(super) fn close_run(&mut self) {
        if let Some(open) = self.open.take() {
            if open.run.chars > 0 {
                self.page.runs.push(open.run);
            }
        }
    }

    /// 本文の行が終わった。行の頭の `lead` 字を落とし、`keep` 字を残す。
    /// 行を本文に足さない時は `keep` が `None`。
    pub(super) fn end_line(&mut self, lead: usize, keep: Option<usize>) {
        if self.cache.is_none() {
            return;
        }
        self.close_run();
        self.chars = 0;
        let from = self.line_runs.min(self.page.runs.len());
        let Some(keep) = keep.filter(|_| !self.page.overflow) else {
            if let Some(run) = self.page.runs.get(from) {
                self.page.ends.truncate(run.ends_at as usize);
            }
            self.page.runs.truncate(from);
            return;
        };
        let lead = u32::try_from(lead).unwrap_or(u32::MAX);
        let keep = u32::try_from(keep).unwrap_or(u32::MAX);
        let limit = lead.saturating_add(keep);
        let mut to = from;
        for at in from..self.page.runs.len() {
            let mut run = self.page.runs[at].clone();
            let skip = lead.saturating_sub(run.first).min(run.chars);
            if skip > 0 {
                run.start = self.page.ends[(run.ends_at + skip - 1) as usize];
                run.ends_at += skip;
                run.chars -= skip;
                run.first += skip;
            }
            run.chars = run.chars.min(limit.saturating_sub(run.first));
            if run.chars > 0 {
                run.first -= lead;
                self.page.runs[to] = run;
                to += 1;
            }
        }
        self.page.runs.truncate(to);
        self.page.lines.push(Line {
            #[cfg(test)]
            chars: keep,
            runs: from..to,
        });
        self.line_runs = to;
    }

    /// ページの字の場所と、次のページで使い回すフォントの幅を取り出す。
    pub(super) fn finish(self) -> (PageText, Option<MetricsCache>) {
        (self.page, self.cache)
    }
}

/// 画像の上で字の進む向き。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Direction {
    Right,
    Left,
    Down,
    Up,
}

/// 画像の上の割合（左上が 0,0、右下が 1,1）で表した、字 1 つの場所。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Cell {
    pub(super) x0: f64,
    pub(super) y0: f64,
    pub(super) x1: f64,
    pub(super) y1: f64,
    pub(super) direction: Direction,
    pub(super) invisible: bool,
    pub(super) approximate: bool,
}

/// 同じ画像を何度も置いた時は、いちばん広く置いた時の変形を使う。
/// `draws` は `images` と同じ並びの、置いた変形。
pub(super) fn placement_of(
    images: &[Object],
    draws: &[Option<Matrix>],
    image: &Object,
) -> Option<Matrix> {
    images
        .iter()
        .zip(draws)
        .filter(|(drawn, _)| *drawn == image)
        .filter_map(|(_, matrix)| *matrix)
        .filter(|m| usable(m))
        .max_by(|a, b| determinant(a).abs().total_cmp(&determinant(b).abs()))
}

fn determinant(m: &Matrix) -> f64 {
    m[0] * m[3] - m[1] * m[2]
}

impl PageText {
    /// `groups` の行を、それぞれ 1 つの行につなぐ。`lines` はつなぐ前の行の数で、
    /// 場所を持たないページ（行が合わない）では何もしない。
    pub(super) fn join(&mut self, lines: usize, groups: &[std::ops::Range<usize>]) {
        if groups.is_empty() || self.lines.len() != lines {
            return;
        }
        let mut to = 0;
        let mut at = 0;
        let mut groups = groups.iter().peekable();
        while at < self.lines.len() {
            let end = groups
                .next_if(|group| group.start == at)
                .map_or(at + 1, |group| group.end);
            // まとめる行は 1 字ずつなので、k 番目の行の字は k 字目になる。
            for (k, line) in (at..end).enumerate() {
                for run in &mut self.runs[self.lines[line].runs.clone()] {
                    run.first += k as u32;
                }
            }
            let runs = self.lines[at].runs.start..self.lines[end - 1].runs.end;
            self.lines[to] = Line {
                #[cfg(test)]
                chars: self.lines[at..end].iter().map(|line| line.chars).sum(),
                runs,
            };
            to += 1;
            at = end;
        }
        self.lines.truncate(to);
    }

    /// 上限を超えて、このページの場所を作らなかった。
    pub(super) fn overflowed(&self) -> bool {
        self.overflow
    }

    /// `line` 行目の字の数。
    #[cfg(test)]
    pub(super) fn chars(&self, line: usize) -> usize {
        self.lines.get(line).map_or(0, |line| line.chars as usize)
    }

    /// [`PageText::each_cell`] を、行の字の数の並びにする。場所の無い字は `None`。
    #[cfg(test)]
    pub(super) fn cells(&self, line: usize, image: &Matrix) -> Vec<Option<Cell>> {
        let mut cells = vec![None; self.chars(line)];
        if let Some(placement) = Placement::new(image) {
            self.each_cell(line, &placement, |at, cell| {
                if let Some(slot) = cells.get_mut(at) {
                    *slot = Some(cell);
                }
            });
        }
        cells
    }

    /// `line` 行目の字ごとの場所を、画像の上の割合にして、行の中の順に渡す。
    /// 場所の無い字は渡さない。
    #[cfg(test)]
    pub(super) fn each_cell(
        &self,
        line: usize,
        image: &Placement,
        mut each: impl FnMut(usize, Cell),
    ) {
        for run in self.line_runs(line) {
            self.run_cells(run, image, &mut each);
        }
    }

    /// `line` 行目の続き。
    pub(super) fn line_runs(&self, line: usize) -> &[Run] {
        self.lines
            .get(line)
            .map_or(&[], |line| &self.runs[line.runs.clone()])
    }

    fn ends_of(&self, run: &Run) -> &[f32] {
        &self.ends[run.ends_at as usize..(run.ends_at + run.chars) as usize]
    }

    /// 続き 1 つの [`PageText::each_cell`]。
    pub(super) fn run_cells(
        &self,
        run: &Run,
        image: &Placement,
        mut each: impl FnMut(usize, Cell),
    ) {
        let m = &run.matrix;
        if determinant(m).abs() < 1e-9 || !m.iter().all(|v| v.is_finite()) {
            return;
        }
        // 字の空間から画像の割合への変形。続きの中の字は同じ変形を使う。
        let [ux, vx, uy, vy, u0, v0] = matrix_compose(&image.ratio, m);
        // 進む向きと直角の向きに 1 進むと動く量。
        let (along, across) = if run.vertical {
            ((-uy, -vy), (ux, vx))
        } else {
            ((ux, vx), (uy, vy))
        };
        // 割合は縦と横で尺度が違うので、画像の辺の長さで比べる。
        let (dx, dy) = (along.0 * image.width, along.1 * image.height);
        let direction = match (dx.abs() >= dy.abs(), dx >= 0.0, dy >= 0.0) {
            (true, true, _) => Direction::Right,
            (true, false, _) => Direction::Left,
            (false, _, true) => Direction::Down,
            (false, _, false) => Direction::Up,
        };
        let (low, high) = (f64::from(run.low), f64::from(run.high));
        let u_low = u0 + (across.0 * low).min(across.0 * high);
        let u_high = u0 + (across.0 * low).max(across.0 * high);
        let v_low = v0 + (across.1 * low).min(across.1 * high);
        let v_high = v0 + (across.1 * low).max(across.1 * high);
        let from = f64::from(run.start);
        let mut before = (along.0 * from, along.1 * from);
        for (i, &end) in self.ends_of(run).iter().enumerate() {
            let end = f64::from(end);
            let after = (along.0 * end, along.1 * end);
            let x0 = u_low + before.0.min(after.0);
            let x1 = u_high + before.0.max(after.0);
            let y0 = v_low + before.1.min(after.1);
            let y1 = v_high + before.1.max(after.1);
            before = after;
            // 全部が画像の外の字は落とし、またぐ字は端で切る。
            if !(x1 >= 0.0 && x0 <= 1.0 && y1 >= 0.0 && y0 <= 1.0) {
                continue;
            }
            each(
                run.first as usize + i,
                Cell {
                    x0: x0.clamp(0.0, 1.0),
                    y0: y0.clamp(0.0, 1.0),
                    x1: x1.clamp(0.0, 1.0),
                    y1: y1.clamp(0.0, 1.0),
                    direction,
                    invisible: run.invisible,
                    approximate: run.approximate,
                },
            );
        }
    }

    /// 続きの字が、画像の上で右へ隙間なく並び、どれも画像の中に収まる時の、まとめた形。
    /// そうでない続き（傾き、縦、戻る字、はみ出る字、幅の分からない字、1 字）は `None`。
    pub(super) fn straight(&self, run: &Run, image: &Placement) -> Option<Straight<'_>> {
        if run.vertical || run.approximate || run.chars < 2 || run.chars > u32::from(u16::MAX) {
            return None;
        }
        let m = &run.matrix;
        if determinant(m).abs() < 1e-9 || !m.iter().all(|v| v.is_finite()) {
            return None;
        }
        let [ux, vx, uy, vy, u0, v0] = matrix_compose(&image.ratio, m);
        if !(vx == 0.0 && uy == 0.0 && ux > 0.0) {
            return None;
        }
        // 計算の順は [`PageText::run_cells`] と同じ（結果を 1 ビットも違えないため）。
        let (low, high) = (f64::from(run.low), f64::from(run.high));
        let ends = self.ends_of(run);
        let straight = Straight {
            left: u0 + (uy * low).min(uy * high),
            right: u0 + (uy * low).max(uy * high),
            y0: v0 + (vy * low).min(vy * high),
            y1: v0 + (vy * low).max(vy * high),
            scale: ux,
            start: run.start,
            ends,
            first: run.first,
            invisible: run.invisible,
        };
        // 終わりが戻らなければ、左端は先頭の字、右端は末尾の字が持つ。
        let mut last = run.start;
        let forward = ends.iter().fold(true, |ok, &end| {
            ok & (std::mem::replace(&mut last, end) <= end)
        });
        let inside = straight.cell(0).x0 >= 0.0
            && straight.cell(ends.len() - 1).x1 <= 1.0
            && straight.y0 >= 0.0
            && straight.y1 <= 1.0
            && straight.y1 > straight.y0;
        (forward && inside).then_some(straight)
    }
}

/// 右へ隙間なく並ぶ続き（[`PageText::straight`]）。字の上下はどれも同じ。
pub(super) struct Straight<'a> {
    left: f64,
    right: f64,
    pub(super) y0: f64,
    pub(super) y1: f64,
    /// 進む向きに 1 進むと、画像の割合で右へ動く量。
    scale: f64,
    start: f32,
    ends: &'a [f32],
    /// 行の中で、先頭の字が何字目か。
    pub(super) first: u32,
    pub(super) invisible: bool,
}

impl Straight<'_> {
    pub(super) fn len(&self) -> usize {
        self.ends.len()
    }

    /// `index` 字目の枠。
    pub(super) fn cell(&self, index: usize) -> Cell {
        let from = index.checked_sub(1).map_or(self.start, |at| self.ends[at]);
        Cell {
            x0: self.left + self.scale * f64::from(from),
            y0: self.y0,
            x1: self.right + self.scale * f64::from(self.ends[index]),
            y1: self.y1,
            direction: Direction::Right,
            invisible: self.invisible,
            approximate: false,
        }
    }

    /// 字ごとの右端。
    pub(super) fn rights(&self) -> impl ExactSizeIterator<Item = f64> + '_ {
        self.ends
            .iter()
            .map(|&end| self.right + self.scale * f64::from(end))
    }
}

/// 画像を置いた変形から求める、ページの座標と画像の割合の関係。
pub(super) struct Placement {
    /// ページの座標から、画像の割合（左上が 0,0）への変形。
    ratio: Matrix,
    /// ページの座標で測った画像の横と縦の長さ。
    pub(super) width: f64,
    pub(super) height: f64,
}

impl Placement {
    /// `image` は画像の単位の正方形からページの座標への変形。潰れた変形は `None`。
    pub(super) fn new(image: &Matrix) -> Option<Placement> {
        let det = determinant(image);
        if !usable(image) || det.abs() < 1e-9 {
            return None;
        }
        let [a, b, c, d, e, f] = *image;
        // 画像の正方形は下が 0 なので、上下を返す。
        Some(Placement {
            ratio: [
                d / det,
                b / det,
                -c / det,
                -a / det,
                (c * f - d * e) / det,
                1.0 + (a * f - b * e) / det,
            ],
            width: a.hypot(b),
            height: c.hypot(d),
        })
    }
}

#[cfg(test)]
mod tests;
