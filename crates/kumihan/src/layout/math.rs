//! MathML の数式を、箱の寸法を持つ `Item::Math` に組む。

mod stack;

use super::math_dict::{self, Form, Properties};
use super::math_table::MathMetrics;
use super::{FamilyChoice, Glyph, Item, MathExtra, PlainBefore, RunStyle, ShapeStyle, Shaper};
use crate::display::BASELINE_RATIO;
use crate::html::{mathml_to_text_traced, MathPart};
use std::collections::HashMap;

/// 式を行やページに合わせて縮める倍率の下限。これより小さくなる式は、本文の字にする。
pub(super) const MIN_FORMULA_SCALE: f32 = consts::MIN_SIZE;

/// 組版の比と上限。比は字の大きさに対する値。
mod consts {
    /// 字の大きさの下限と上限（式の元の字の大きさに対する比）。
    pub(super) const MIN_SIZE: f32 = 0.3;
    pub(super) const MAX_SIZE: f32 = 6.0;
    /// 属性で指定する長さの上限（字の大きさに対する比）。
    pub(super) const MAX_LENGTH: f32 = 100.0;
    /// 表の行と列の上限。`columnspan`・`rowspan` もこの数まで。
    pub(super) const MAX_TRACKS: usize = 64;
    /// `mmultiscripts` の添字の組の上限（前後それぞれ）。
    pub(super) const MAX_SCRIPT_PAIRS: usize = 64;
    /// 斜めの線と円を描く点の数の上限。
    pub(super) const MAX_DOTS: usize = 128;
    /// 1 つの式が持つ、行を分ける候補の数の上限（1 つの式を割る回数も、これより多くならない）。
    pub(super) const MAX_BREAKS: usize = 64;
    /// 続きの行の字下げの上限（式の字の大きさに対する比）。
    pub(super) const MAX_INDENT: f32 = 8.0;
    /// 1 つの式が斜めの線と円に使う点の数の上限。超える線は矩形 1 つで描く。
    pub(super) const MAX_FORMULA_DOTS: usize = 4096;
    /// 1 つの式の、伸ばす演算子の部品に使える字形の数の上限。試験の式で使うのは多くて 31 個。
    pub(super) const MAX_FORMULA_PIECES: usize = 4096;
}

// ---------- MathML typesetting ----------
//
// A small box model: every MathML node becomes a box with width,
// ascent and descent relative to its baseline. Fractions stack
// numerator over denominator with a rule, roots get a radical
// sign and overline, scripts shrink and shift. This is not a
// full TeX engine (stretchy fences are scaled glyphs, not
// OpenType MATH variants),
// but it reads as mathematics instead of flattened text. Plain
// text / offsets still come from the flattened approximation.
//
// 数学用の字体の OpenType MATH 表があれば寸法と伸びる字形をそこから取り、無ければ `consts` の比を使う。

#[derive(Debug)]
enum MathNode {
    Stack(Box<stack::Stack>),
    /// 記号・数・文字の並び。`mi` が 1 字なら斜体。
    Token {
        text: String,
        identifier: bool,
        /// `mtext` は、演算子の位置を数えるときに飛ばす。
        space_like: bool,
        /// `mo` のとき。
        op: Option<Box<Op>>,
        source: TokenSource,
    },
    Row(Vec<MathNode>),
    Frac {
        num: Box<MathNode>,
        den: Box<MathNode>,
        thickness: Option<Thickness>,
        bevelled: bool,
        /// `numalign` と `denomalign`。
        num_align: CellAlign,
        den_align: CellAlign,
    },
    /// 2 つ目は、開きの根号を持つ要素の開きタグの番号（[`MathTrace::at`]）。
    Sqrt(Box<MathNode>, u32),
    Root(Box<MathNode>, Box<MathNode>, u32),
    Sup(Box<MathNode>, Box<MathNode>),
    Sub(Box<MathNode>, Box<MathNode>),
    SubSup(Box<MathNode>, Box<MathNode>, Box<MathNode>),
    /// Centered under/over scripts (munder/mover/munderover):
    /// large operators (sum, product, integral) and accents.
    UnderOver {
        base: Box<MathNode>,
        under: Option<Box<MathNode>>,
        over: Option<Box<MathNode>>,
        /// `accent`・`accentunder`。真の側の添字は小さくしない。
        accent: bool,
        accent_under: bool,
    },
    /// `mmultiscripts`: 添字の組を、基の後ろと前に並べる。
    Multi {
        base: Box<MathNode>,
        post: Vec<(MathNode, MathNode)>,
        pre: Vec<(MathNode, MathNode)>,
    },
    /// mtable: rows of cells, grid-aligned.
    Table {
        rows: Vec<TableRow>,
        attrs: Box<TableAttrs>,
    },
    /// `mspace`。
    Space {
        width: Option<Length>,
        height: Option<Length>,
        depth: Option<Length>,
        linebreak: Option<LineBreakHint>,
    },
    /// `mphantom`: 場所だけ取り、描かず、字の位置も数えない。
    Phantom(Box<MathNode>),
    Enclose {
        notations: Vec<String>,
        child: Box<MathNode>,
    },
    Padded {
        width: Option<PadLength>,
        height: Option<PadLength>,
        depth: Option<PadLength>,
        lspace: Option<PadLength>,
        voffset: Option<PadLength>,
        child: Box<MathNode>,
    },
    /// 字の大きさ・色・書体などを変える属性を持つ要素。
    Styled {
        attrs: StyleAttrs,
        child: Box<MathNode>,
    },
    Empty,
}

#[derive(Debug)]
struct Cell {
    node: MathNode,
    columns: usize,
    rows: usize,
    /// `mtd` の `columnalign` と `rowalign`。
    align: Option<CellAlign>,
    valign: Option<RowAlign>,
}

#[derive(Debug)]
struct TableRow {
    cells: Vec<Cell>,
    /// `mtr` の `columnalign`（列ごと）と `rowalign`。
    align: Vec<CellAlign>,
    valign: Option<RowAlign>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CellAlign {
    Left,
    Center,
    Right,
}

impl CellAlign {
    fn parse(text: &str) -> Self {
        match text {
            "left" => CellAlign::Left,
            "right" => CellAlign::Right,
            _ => CellAlign::Center,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowAlign {
    Baseline,
    Top,
    Bottom,
    Center,
}

impl RowAlign {
    fn parse(text: &str) -> Self {
        match text {
            "top" => RowAlign::Top,
            "bottom" => RowAlign::Bottom,
            // `axis` は中央と同じに置く。
            "center" | "axis" => RowAlign::Center,
            _ => RowAlign::Baseline,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum LineStyle {
    #[default]
    None,
    Solid,
    Dashed,
}

impl LineStyle {
    fn parse(text: &str) -> Self {
        match text {
            "solid" => LineStyle::Solid,
            "dashed" => LineStyle::Dashed,
            _ => LineStyle::None,
        }
    }
}

/// `mtable` の指定。列ごと・行ごとの並びは、足りない分に最後の値を使う。
#[derive(Debug, Default)]
struct TableAttrs {
    align: Vec<CellAlign>,
    valign: Vec<RowAlign>,
    column_lines: Vec<LineStyle>,
    row_lines: Vec<LineStyle>,
    frame: LineStyle,
    column_spacing: Vec<Length>,
    row_spacing: Vec<Length>,
    /// 枠と欄の間（横、縦）。
    frame_spacing: Vec<Length>,
    equal_rows: bool,
    equal_columns: bool,
    /// `displaystyle`。指定が無ければ行の中の組み方。
    display: bool,
}

/// 空白で区切った属性の値の並び。
fn list<T>(elem: &MathElem, name: &str, parse: impl Fn(&str) -> T) -> Vec<T> {
    elem.attr(name)
        .map(|v| {
            v.split_whitespace()
                .take(consts::MAX_TRACKS)
                .map(|a| parse(&a.to_ascii_lowercase()))
                .collect()
        })
        .unwrap_or_default()
}

/// 並びの `i` 番目。足りなければ最後の値。
fn nth_or_last<T: Copy>(values: &[T], i: usize) -> Option<T> {
    values.get(i).or_else(|| values.last()).copied()
}

/// `mo` の指定と、置き場所で決まる形。
#[derive(Debug)]
struct Op {
    /// `form` 属性。
    explicit: Option<Form>,
    /// 置き場所で決まる形（`explicit` があれば使わない）。
    form: Form,
    lspace: Option<Length>,
    rspace: Option<Length>,
    stretchy: Option<bool>,
    symmetric: Option<bool>,
    largeop: Option<bool>,
    movablelimits: Option<bool>,
    minsize: Option<Length>,
    maxsize: Option<Length>,
    linebreak: Option<LineBreakHint>,
    /// `linebreakstyle`。行を演算子の前で分けるか（後ろなら偽）。
    break_before: Option<bool>,
    /// 引いた性質。形を決めた後に、初めて使うときに入れる。
    found: std::cell::OnceCell<Properties>,
}

impl Op {
    fn read(elem: &MathElem) -> Op {
        let flag = |name: &str| {
            elem.attr(name)
                .and_then(|v| match v.trim().to_ascii_lowercase().as_str() {
                    "true" => Some(true),
                    "false" => Some(false),
                    _ => None,
                })
        };
        let length = |name: &str| elem.attr(name).and_then(Length::parse);
        Op {
            explicit: elem.attr("form").and_then(|v| {
                match v.trim().to_ascii_lowercase().as_str() {
                    "infix" => Some(Form::Infix),
                    "prefix" => Some(Form::Prefix),
                    "postfix" => Some(Form::Postfix),
                    _ => None,
                }
            }),
            form: Form::Infix,
            lspace: length("lspace"),
            rspace: length("rspace"),
            stretchy: flag("stretchy"),
            symmetric: flag("symmetric"),
            largeop: flag("largeop"),
            movablelimits: flag("movablelimits"),
            minsize: length("minsize"),
            maxsize: length("maxsize"),
            linebreak: LineBreakHint::read(elem),
            break_before: elem.attr("linebreakstyle").and_then(|v| {
                match v.trim().to_ascii_lowercase().as_str() {
                    "before" => Some(true),
                    "after" => Some(false),
                    _ => None,
                }
            }),
            found: std::cell::OnceCell::new(),
        }
    }

    /// 辞書と属性を合わせた性質。
    fn properties(&self, text: &str) -> Properties {
        *self.found.get_or_init(|| {
            let form = self.explicit.unwrap_or(self.form);
            let mut found = math_dict::properties(text, form, self.explicit.is_some());
            found.stretchy = self.stretchy.unwrap_or(found.stretchy);
            found.symmetric = self.symmetric.unwrap_or(found.symmetric);
            found.largeop = self.largeop.unwrap_or(found.largeop);
            found.movablelimits = self.movablelimits.unwrap_or(found.movablelimits);
            found
        })
    }

    /// 前後の空き（画素）。割合は辞書の値に掛ける。
    fn spaces(&self, text: &str, size: f32) -> (f32, f32) {
        let found = self.properties(text);
        let of = |attr: Option<Length>, dictionary: u8| {
            let dictionary = f32::from(dictionary) / 18.0 * size;
            attr.map_or(dictionary, |l| l.px(size, dictionary))
        };
        (of(self.lspace, found.lspace), of(self.rspace, found.rspace))
    }
}

/// 長さの指定。
#[derive(Debug, Clone, Copy, PartialEq)]
enum Length {
    Em(f32),
    Px(f32),
    /// 割合（100% が 1.0）。
    Ratio(f32),
}

impl Length {
    /// `size` を 1em として画素にする。割合は `whole` に掛ける。
    fn px(self, size: f32, whole: f32) -> f32 {
        let value = match self {
            Length::Em(v) => v * size,
            Length::Px(v) => v,
            Length::Ratio(v) => v * whole,
        };
        let cap = consts::MAX_LENGTH * size;
        if value.is_finite() {
            value.clamp(-cap, cap)
        } else {
            0.0
        }
    }

    fn parse(text: &str) -> Option<Length> {
        let text = text.trim();
        // 名前のある空き（`thinmathspace` など）は 1/18em の何倍か。
        let named = [
            "veryverythinmathspace",
            "verythinmathspace",
            "thinmathspace",
            "mediummathspace",
            "thickmathspace",
            "verythickmathspace",
            "veryverythickmathspace",
        ];
        let (sign, bare) = match text.strip_prefix("negative") {
            Some(rest) => (-1.0, rest),
            None => (1.0, text),
        };
        if let Some(i) = named.iter().position(|&n| n == bare) {
            return Some(Length::Em(sign * (i + 1) as f32 / 18.0));
        }
        let split = text
            .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '+' | '-')))
            .unwrap_or(text.len());
        let (number, unit) = text.split_at(split);
        let value: f32 = number.parse().ok()?;
        Some(match unit.trim() {
            "em" => Length::Em(value),
            "ex" => Length::Em(value * 0.5),
            "%" => Length::Ratio(value / 100.0),
            "px" => Length::Px(value),
            "pt" => Length::Px(value * 4.0 / 3.0),
            "pc" => Length::Px(value * 16.0),
            "in" => Length::Px(value * 96.0),
            "cm" => Length::Px(value * 96.0 / 2.54),
            "mm" => Length::Px(value * 96.0 / 25.4),
            // 単位の無い数は倍率（MathML 3 の書き方）。
            "" if value == 0.0 => Length::Px(0.0),
            "" => Length::Ratio(value),
            _ => return None,
        })
    }
}

/// `linethickness`。
#[derive(Debug, Clone, Copy)]
enum Thickness {
    /// 既定の太さの何倍か。
    Factor(f32),
    Length(Length),
}

impl Thickness {
    fn parse(text: &str) -> Option<Thickness> {
        Some(match text.trim() {
            "thin" => Thickness::Factor(0.5),
            "medium" => Thickness::Factor(1.0),
            "thick" => Thickness::Factor(2.0),
            other => match Length::parse(other)? {
                Length::Ratio(f) => Thickness::Factor(f),
                length => Thickness::Length(length),
            },
        })
    }

    fn px(self, size: f32) -> f32 {
        let standard = (size * MathMetrics::FIXED.rule).max(1.0);
        let px = match self {
            Thickness::Factor(f) => standard * f,
            Thickness::Length(l) => l.px(size, standard),
        };
        if px.is_finite() {
            px.clamp(0.0, size)
        } else {
            standard
        }
    }
}

/// `mpadded` の寸法。`+`・`-` で始まれば今の値への足し引き。
#[derive(Debug, Clone, Copy)]
struct PadLength {
    sign: f32,
    value: f32,
    unit: PadUnit,
}

#[derive(Debug, Clone, Copy)]
enum PadUnit {
    Absolute(Length),
    Width,
    Height,
    Depth,
    /// 単位の無い数と `%`: その属性の元の寸法の何倍か。
    Own,
}

impl PadLength {
    fn parse(text: &str) -> Option<PadLength> {
        let text = text.trim();
        let (sign, rest) = if let Some(rest) = text.strip_prefix('+') {
            (1.0, rest)
        } else if let Some(rest) = text.strip_prefix('-') {
            (-1.0, rest)
        } else {
            (0.0, text)
        };
        let split = rest
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .unwrap_or(rest.len());
        let (number, unit) = rest.split_at(split);
        let mut value: f32 = if number.is_empty() {
            1.0
        } else {
            number.parse().ok()?
        };
        let mut unit = unit.trim();
        if let Some(of) = unit.strip_prefix('%') {
            value /= 100.0;
            unit = of.trim();
        }
        let unit = match unit {
            "width" => PadUnit::Width,
            "height" => PadUnit::Height,
            "depth" => PadUnit::Depth,
            "" => PadUnit::Own,
            other => match Length::parse(&format!("{value}{other}"))? {
                Length::Ratio(_) => return None,
                length => {
                    value = 1.0;
                    PadUnit::Absolute(length)
                }
            },
        };
        Some(PadLength { sign, value, unit })
    }

    /// `own` は指定する寸法の今の値、`(width, height, depth)` は中身の寸法。
    fn apply(self, own: f32, size: f32, content: (f32, f32, f32)) -> f32 {
        let unit = match self.unit {
            PadUnit::Absolute(length) => length.px(size, own),
            PadUnit::Width => content.0,
            PadUnit::Height => content.1,
            PadUnit::Depth => content.2,
            PadUnit::Own => own,
        };
        let value = self.value * unit;
        let cap = consts::MAX_LENGTH * size;
        let result = if self.sign == 0.0 {
            value
        } else {
            own + self.sign * value
        };
        if result.is_finite() {
            result.clamp(-cap, cap)
        } else {
            own
        }
    }
}

/// `mstyle` と字の要素の、下の要素にも効く属性。
#[derive(Debug, Default, Clone)]
struct StyleAttrs {
    size: Option<MathSize>,
    color: Option<[u8; 4]>,
    background: Option<[u8; 4]>,
    variant: Option<Variant>,
    display: Option<bool>,
    /// 添字の段。`(相対か, 値)`。
    script_level: Option<(bool, i8)>,
}

#[derive(Debug, Clone, Copy)]
enum MathSize {
    /// 元の大きさの何倍か。
    Factor(f32),
    Length(Length),
}

impl StyleAttrs {
    fn read(elem: &MathElem) -> Option<StyleAttrs> {
        let size = elem.attr("mathsize").and_then(|v| match v.trim() {
            "small" => Some(MathSize::Factor(MathMetrics::FIXED.script_scale)),
            "normal" => Some(MathSize::Factor(1.0)),
            "big" => Some(MathSize::Factor(1.0 / MathMetrics::FIXED.script_scale)),
            other => Length::parse(other).map(MathSize::Length),
        });
        let script_level = elem.attr("scriptlevel").and_then(|v| {
            let v = v.trim();
            let relative = v.starts_with('+') || v.starts_with('-');
            v.parse::<i8>().ok().map(|n| (relative, n.clamp(-8, 8)))
        });
        let display = elem
            .attr("displaystyle")
            .map(|v| v.trim() == "true")
            .or_else(|| {
                (elem.tag == "math" && elem.attr("display") == Some("block")).then_some(true)
            });
        let attrs = StyleAttrs {
            size,
            color: elem.attr("mathcolor").and_then(crate::css::parse_color),
            background: elem
                .attr("mathbackground")
                .and_then(crate::css::parse_color),
            variant: elem.attr("mathvariant").and_then(Variant::parse),
            display,
            script_level,
        };
        (attrs.size.is_some()
            || attrs.color.is_some()
            || attrs.background.is_some()
            || attrs.variant.is_some()
            || attrs.display.is_some()
            || attrs.script_level.is_some())
        .then_some(attrs)
    }
}

/// `mathvariant`。数学用英数字の符号位置へ移す書体。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Variant {
    Normal,
    Bold,
    Italic,
    BoldItalic,
    DoubleStruck,
    Script,
    BoldScript,
    Fraktur,
    BoldFraktur,
    SansSerif,
    BoldSansSerif,
    SansSerifItalic,
    SansSerifBoldItalic,
    Monospace,
}

impl Variant {
    fn parse(name: &str) -> Option<Variant> {
        Some(match name.trim() {
            "normal" => Variant::Normal,
            "bold" => Variant::Bold,
            "italic" => Variant::Italic,
            "bold-italic" => Variant::BoldItalic,
            "double-struck" => Variant::DoubleStruck,
            "script" => Variant::Script,
            "bold-script" => Variant::BoldScript,
            "fraktur" => Variant::Fraktur,
            "bold-fraktur" => Variant::BoldFraktur,
            "sans-serif" => Variant::SansSerif,
            "bold-sans-serif" => Variant::BoldSansSerif,
            "sans-serif-italic" => Variant::SansSerifItalic,
            "sans-serif-bold-italic" => Variant::SansSerifBoldItalic,
            "monospace" => Variant::Monospace,
            _ => return None,
        })
    }

    /// `c` をこの書体の符号位置に移す。移す先が無い字はそのまま。
    fn map(self, c: char) -> char {
        use Variant::*;
        // Unicode が先に別の区画に置いた字（数学用英数字の区画では抜けている）。
        let hole = match (self, c) {
            (Italic, 'h') => 0x210E,
            (Script, 'B') => 0x212C,
            (Script, 'E') => 0x2130,
            (Script, 'F') => 0x2131,
            (Script, 'H') => 0x210B,
            (Script, 'I') => 0x2110,
            (Script, 'L') => 0x2112,
            (Script, 'M') => 0x2133,
            (Script, 'R') => 0x211B,
            (Script, 'e') => 0x212F,
            (Script, 'g') => 0x210A,
            (Script, 'o') => 0x2134,
            (Fraktur, 'C') => 0x212D,
            (Fraktur, 'H') => 0x210C,
            (Fraktur, 'I') => 0x2111,
            (Fraktur, 'R') => 0x211C,
            (Fraktur, 'Z') => 0x2128,
            (DoubleStruck, 'C') => 0x2102,
            (DoubleStruck, 'H') => 0x210D,
            (DoubleStruck, 'N') => 0x2115,
            (DoubleStruck, 'P') => 0x2119,
            (DoubleStruck, 'Q') => 0x211A,
            (DoubleStruck, 'R') => 0x211D,
            (DoubleStruck, 'Z') => 0x2124,
            (Italic, '\u{131}') => 0x1D6A4,
            (Italic, '\u{237}') => 0x1D6A5,
            _ => 0,
        };
        if hole != 0 {
            return char::from_u32(hole).unwrap_or(c);
        }
        // (大文字 A、小文字 a、数字 0、ギリシャ文字の Α)。0 はその書体に無い。
        let (upper, digit, greek) = match self {
            Normal => return c,
            Bold => (0x1D400, 0x1D7CE, 0x1D6A8),
            Italic => (0x1D434, 0, 0x1D6E2),
            BoldItalic => (0x1D468, 0, 0x1D71C),
            Script => (0x1D49C, 0, 0),
            BoldScript => (0x1D4D0, 0, 0),
            Fraktur => (0x1D504, 0, 0),
            DoubleStruck => (0x1D538, 0x1D7D8, 0),
            BoldFraktur => (0x1D56C, 0, 0),
            SansSerif => (0x1D5A0, 0x1D7E2, 0),
            BoldSansSerif => (0x1D5D4, 0x1D7EC, 0x1D756),
            SansSerifItalic => (0x1D608, 0, 0),
            SansSerifBoldItalic => (0x1D63C, 0, 0x1D790),
            Monospace => (0x1D670, 0x1D7F6, 0),
        };
        let code = u32::from(c);
        let mapped = match c {
            'A'..='Z' => upper + (code - u32::from('A')),
            'a'..='z' => upper + 26 + (code - u32::from('a')),
            '0'..='9' if digit != 0 => digit + (code - u32::from('0')),
            _ if greek != 0 => {
                // 区画の並び: Α〜Ρ、ϴ、Σ〜Ω、∇、α〜ω、∂ϵϑϰϕϱϖ。
                let index = match c {
                    '\u{391}'..='\u{3a1}' => code - 0x391,
                    '\u{3f4}' => 17,
                    '\u{3a3}'..='\u{3a9}' => code - 0x3a3 + 18,
                    '\u{2207}' => 25,
                    '\u{3b1}'..='\u{3c9}' => code - 0x3b1 + 26,
                    '\u{2202}' => 51,
                    '\u{3f5}' => 52,
                    '\u{3d1}' => 53,
                    '\u{3f0}' => 54,
                    '\u{3d5}' => 55,
                    '\u{3f1}' => 56,
                    '\u{3d6}' => 57,
                    _ => return c,
                };
                greek + index
            }
            _ => return c,
        };
        char::from_u32(mapped).unwrap_or(c)
    }
}

/// 字の並びが、本文の形のどの字に当たるか。
#[derive(Debug, Clone, Copy, Default)]
struct TokenSource {
    /// 要素の開きタグの番号（[`MathTrace::at`]）。
    at: u32,
    /// 字の並びを作った順の、本文の部分。本文に無い字の並び（区切り）は空。
    parts: &'static [MathPart],
}

/// `mo`・`mspace` の `linebreak`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineBreakHint {
    Newline,
    NoBreak,
    Good,
    Bad,
}

impl LineBreakHint {
    fn read(elem: &MathElem) -> Option<LineBreakHint> {
        match elem.attr("linebreak")?.trim().to_ascii_lowercase().as_str() {
            "newline" => Some(LineBreakHint::Newline),
            "nobreak" => Some(LineBreakHint::NoBreak),
            "goodbreak" => Some(LineBreakHint::Good),
            "badbreak" => Some(LineBreakHint::Bad),
            _ => None,
        }
    }
}

/// 分ける行の直接の子が、行の中で占める所。
struct Slot {
    /// 子の左端と、後ろの空きの右端。
    before: f32,
    after: f32,
    /// 子の前と後ろの、字形と矩形の数。
    from: (usize, usize),
    to: (usize, usize),
    /// 子の中で見つけた所の、[`BreakScratch::found`] の中の範囲。
    inner: (usize, usize),
}

/// 分ける所を探すのに使う入れ物。章の間、使い回す。
#[derive(Default)]
pub(super) struct BreakScratch {
    /// 分ける行の子の占める所。入れ子の行の分は、外の行の分の後ろに積む。
    slots: Vec<Slot>,
    /// 子ごとの演算子の役目と、括弧の深さ。
    classes: Vec<(Option<math_dict::BreakClass>, i64)>,
    /// 見つけた分けられる所。入れ子の行の分も同じ列に積む。
    found: Vec<Found>,
    /// 伸ばす前の字形の番号ごとの、伸ばした後の番号。
    moved: Vec<usize>,
    glyphs: Sides,
    rects: Sides,
}

/// 見つけた分けられる所。
#[derive(Clone, Copy)]
struct Found {
    x: f32,
    glyphs: usize,
    rects: usize,
    kind: super::MathBreakKind,
    rank: u8,
    /// 続きの行が関係の記号で始まるか。
    relation_head: bool,
}

impl BreakScratch {
    /// 1 つの要素数がこれを超えた入れ物は、持ち続けない。
    const MAX_KEPT_CAPACITY: usize = 4096;

    fn trim(&mut self) {
        fn trim<T>(v: &mut Vec<T>) {
            if v.capacity() > BreakScratch::MAX_KEPT_CAPACITY {
                *v = Vec::new();
            }
        }
        trim(&mut self.slots);
        trim(&mut self.classes);
        trim(&mut self.found);
        trim(&mut self.moved);
        for sides in [&mut self.glyphs, &mut self.rects] {
            trim(&mut sides.right);
            trim(&mut sides.left);
        }
    }
}

/// 式を分ける所の作り方。
struct Breaking {
    /// 独立した行の式は、演算子の前で分けて、続きの行を字下げする。
    block: bool,
    /// `indentshift`。
    shift: Option<f32>,
    /// `indentalign="left"`。
    left: bool,
    size: f32,
    max_length: f32,
}

impl Breaking {
    fn read(root: &MathElem, size: f32, max_length: f32) -> Breaking {
        let attr = |name: &str| root.attr(name).map(str::trim);
        Breaking {
            block: attr("display").is_some_and(|v| v.eq_ignore_ascii_case("block")),
            shift: attr("indentshift")
                .and_then(Length::parse)
                .map(|l| l.px(size, 0.0)),
            left: attr("indentalign").is_some_and(|v| v.eq_ignore_ascii_case("left")),
            size,
            max_length,
        }
    }

    /// 続きの行の字下げ。`relation` は最初の関係の記号の頭と後ろの位置。関係の記号で始まる行は
    /// 頭に、ほかは後ろにそろえる。
    fn indent(&self, relation: Option<(f32, f32)>, relation_head: bool) -> f32 {
        if !self.block {
            return 0.0;
        }
        let fallback = self.size * 2.0;
        let indent = match (self.shift, self.left) {
            (Some(shift), _) => shift,
            (None, true) => 0.0,
            (None, false) => relation
                .map(|(head, after)| if relation_head { head } else { after })
                .filter(|&x| x <= self.max_length / 2.0)
                .unwrap_or(fallback),
        };
        indent.clamp(0.0, self.size * consts::MAX_INDENT)
    }

    /// 行 `children` の直接の子の所で分けられる所を `scratch.found` に積み、この行の最初の
    /// 関係の記号の頭と後ろを返す。子の占める所は `scratch.slots` の `mark` から後ろ、`bx` は
    /// 伸ばした後の行。`depth` は入れ子の深さ。
    fn row(
        &self,
        children: &[MathNode],
        bx: &MathBox,
        scratch: &mut BreakScratch,
        mark: usize,
        depth: u8,
    ) -> Option<(f32, f32)> {
        use math_dict::BreakClass as Class;
        let BreakScratch {
            slots,
            classes,
            found,
            ..
        } = scratch;
        classes.clear();
        // 平らに並んだ括弧の中では分けない。対にならなければ、深さは見ない。
        let mut open = 0i64;
        let mut lowest = 0i64;
        classes.extend(children.iter().map(|child| {
            let class = core_op(child).map(|(text, op)| {
                let form = op.explicit.unwrap_or(op.form);
                math_dict::break_class(text, form, op.explicit.is_some())
            });
            if class == Some(Class::Close) {
                open -= 1;
                lowest = lowest.min(open);
            }
            let here = open;
            if class == Some(Class::Open) {
                open += 1;
            }
            (class, here)
        }));
        let balanced = open == 0 && lowest == 0;
        let mut relation = None;
        let mut previous = None;
        for (i, (child, slot)) in children.iter().zip(&slots[mark..]).enumerate() {
            let (class, here) = classes[i];
            let after_operator = matches!(
                previous,
                Some(Class::Relation | Class::Binary | Class::Separator | Class::Open)
            );
            if !is_space_like(child) {
                previous = class;
            }
            if balanced && here != 0 {
                // 括弧の中の入れ子の行の所も捨てる（字形の無い所は後で落ちる）。
                for inner in &mut found[slot.inner.0..slot.inner.1] {
                    inner.glyphs = 0;
                }
                continue;
            }
            let (hint, style) = match (child, core_op(child)) {
                (MathNode::Space { linebreak, .. }, _) => (*linebreak, None),
                (_, Some((_, op))) => (op.linebreak, op.break_before),
                _ => (None, None),
            };
            let kind = match class {
                // 演算子の直後の演算子は、符号。
                Some(Class::Relation | Class::Binary) if after_operator => None,
                Some(Class::Relation) => Some(super::MathBreakKind::Relation),
                Some(Class::Binary) => Some(super::MathBreakKind::Binary),
                Some(Class::Separator) => Some(super::MathBreakKind::Separator),
                _ => None,
            };
            let space = matches!(child, MathNode::Space { .. });
            let kind = match (hint, kind) {
                (Some(LineBreakHint::NoBreak), _) => None,
                (Some(LineBreakHint::Newline), _) if space || class.is_some() => {
                    Some(super::MathBreakKind::Forced)
                }
                (Some(LineBreakHint::Good), None) if space || class.is_some() => {
                    Some(super::MathBreakKind::Binary)
                }
                (_, kind) => kind,
            };
            if kind == Some(super::MathBreakKind::Relation) && relation.is_none() {
                relation = Some((slot.before, slot.after));
            }
            let Some(kind) = kind else {
                continue;
            };
            let rank = match hint {
                Some(LineBreakHint::Good) => super::MathBreak::GOOD,
                Some(LineBreakHint::Bad) => super::MathBreak::BAD,
                _ => super::MathBreak::NORMAL,
            };
            let before =
                style.unwrap_or(self.block && !space && kind != super::MathBreakKind::Separator);
            let (x, (glyphs, rects)) = if before {
                (slot.before, slot.from)
            } else {
                (slot.after, slot.to)
            };
            if x < bx.width && glyphs < bx.glyphs.len() {
                found.push(Found {
                    x,
                    glyphs,
                    rects,
                    kind,
                    rank: rank.saturating_sub(depth),
                    relation_head: before && class == Some(Class::Relation),
                });
            }
        }
        relation
    }

    /// 積んだ所を前から順に並べ、前にも後ろにも字形がある所だけを候補にする。
    fn collect(
        &self,
        found: &mut Vec<Found>,
        relation: Option<(f32, f32)>,
        width: f32,
        glyphs: usize,
    ) -> Vec<super::MathBreak> {
        // 同じ位置では、浅い行の所を残す。
        found.sort_by(|a, b| a.x.total_cmp(&b.x).then(b.rank.cmp(&a.rank)));
        let mut breaks: Vec<super::MathBreak> = Vec::with_capacity(found.len());
        for f in found.drain(..) {
            let (x, last) = breaks.last().map_or((0.0, 0), |b| (b.x, b.glyphs));
            if f.x > x && f.x < width && f.glyphs > last && f.glyphs < glyphs {
                breaks.push(super::MathBreak {
                    x: f.x,
                    glyphs: f.glyphs,
                    rects: f.rects,
                    kind: f.kind,
                    rank: f.rank,
                    indent: self.indent(relation, f.relation_head),
                });
            }
        }
        breaks
    }
}

/// 子の中も分けるか。素の行（括弧で囲んだ行と、演算子を芯に持つ行を除く）は分ける。背景の無い
/// 指定と、子が 1 つの行は、中を見る。
fn splits_inside(node: &MathNode) -> bool {
    use math_dict::BreakClass as Class;
    match node {
        MathNode::Row(children) if children.len() == 1 => splits_inside(&children[0]),
        MathNode::Styled { attrs, child } => attrs.background.is_none() && splits_inside(child),
        MathNode::Row(children) => {
            let class = |child: Option<&MathNode>| {
                child.and_then(core_op).map(|(text, op)| {
                    let form = op.explicit.unwrap_or(op.form);
                    math_dict::break_class(text, form, op.explicit.is_some())
                })
            };
            let fenced = class(children.first()) == Some(Class::Open)
                && class(children.last()) == Some(Class::Close);
            !fenced && embellished(children).is_none()
        }
        _ => false,
    }
}

/// 開きタグの番号と部分から、本文の字と位置を引く表。本文の字に数えない字は位置を持たない。
type BodyParts = HashMap<(u32, MathPart), Vec<(char, Option<u32>)>>;

/// 本文の形の字と、本文の中の位置。
#[derive(Default)]
struct BodyText {
    /// 要素の部分ごとの字と位置。
    parts: BodyParts,
    /// 式の本文の字のうち、式の字の並びが指すもの。`start` 字目からの番号。
    pointed: Vec<bool>,
    start: u32,
}

impl BodyText {
    /// `markup` の本文の形。式の本文は章の `start` 字目から始まる。
    fn new(markup: &str, start: u32, before: &PlainBefore) -> Self {
        let (text, trace) = mathml_to_text_traced(markup);
        let mut parts = BodyParts::new();
        let (mut byte, mut index) = (0usize, 0usize);
        for piece in &trace {
            index += text[byte..piece.from].chars().count();
            let list = parts.entry((piece.at, piece.part)).or_default();
            for c in text[piece.from..piece.to].chars() {
                let position = before
                    .is_counted(index)
                    .then(|| start.saturating_add(before.at(index)));
                list.push((c, position));
                index += 1;
            }
            byte = piece.to;
        }
        let count = before.at(text.chars().count()) as usize;
        BodyText {
            parts,
            pointed: vec![false; count],
            start,
        }
    }

    /// `text` の字ごとの本文の位置。
    fn positions(&mut self, text: &str, source: TokenSource) -> Vec<Option<u32>> {
        let mut candidates = source
            .parts
            .iter()
            .filter_map(|&part| self.parts.get(&(source.at, part)))
            .flatten();
        let positions: Vec<Option<u32>> = text
            .chars()
            // 本文と組む字で、前後の空白の落とし方が違うことがあるので、同じ字を前から探す。
            .map(|c| {
                candidates
                    .clone()
                    .position(|&(other, _)| other == c)
                    .and_then(|skip| candidates.nth(skip))
                    .and_then(|&(_, position)| position)
            })
            .collect();
        for &position in positions.iter().flatten() {
            if let Some(mark) = self.pointed.get_mut((position - self.start) as usize) {
                *mark = true;
            }
        }
        positions
    }

    /// 本文より組んだ字が多く、区切りの字形がどれも長さ 0 になる区切りには、前の区切りが持つ
    /// 最後の字（無ければ後ろの最初の字）を持たせて、当たりと選択が効くようにする。持たせたら真。
    fn fill_empty_segments(
        &self,
        glyphs: &mut [(Glyph, f32, f32)],
        breaks: &[super::MathBreak],
    ) -> bool {
        if breaks.is_empty() {
            return false;
        }
        let starts = std::iter::once(0).chain(breaks.iter().map(|b| b.glyphs));
        let ends = breaks.iter().map(|b| b.glyphs).chain([glyphs.len()]);
        let (mut last, mut filled) = (None, false);
        for (from, to) in starts.zip(ends) {
            let own = glyphs[from..to]
                .iter()
                .filter(|(g, ..)| g.char_len > 0)
                .map(|(g, ..)| g.char_offset + u32::from(g.char_len) - 1)
                .max();
            if own.is_some() {
                last = own;
                continue;
            }
            let carried = last.or_else(|| {
                glyphs[to..]
                    .iter()
                    .find(|(g, ..)| g.char_len > 0)
                    .map(|(g, ..)| g.char_offset)
            });
            if let (Some(offset), Some((g, ..))) = (carried, glyphs[from..to].first_mut()) {
                g.char_offset = offset;
                g.char_len = 1;
                filled = true;
            }
        }
        filled
    }

    /// 字の並びが指さない字（`/` や足した区切り）を、前の字形の範囲に入れる。
    fn cover(&self, glyph: &mut Glyph) {
        if glyph.marks.annotation() || glyph.char_len == 0 {
            return;
        }
        let from = glyph.char_offset.saturating_sub(self.start) as usize;
        let mut to = from + usize::from(glyph.char_len);
        while self.pointed.get(to) == Some(&false) {
            to += 1;
        }
        glyph.char_len = u16::try_from(to - from).unwrap_or(u16::MAX);
    }
}

#[derive(Default)]
struct MathElem {
    /// 開きタグが何番目のタグか。
    at: u32,
    tag: String,
    children: Vec<MathElem>,
    text: String,
    attrs: Vec<(String, String)>,
}

impl MathElem {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// Parse attributes out of a raw MathML tag body.
fn math_attrs(tag: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = tag;
    // Skip the element name.
    if let Some(pos) = rest.find(char::is_whitespace) {
        rest = &rest[pos..];
    } else {
        return out;
    }
    while let Some(eq) = rest.find('=') {
        let name = rest[..eq]
            .split_whitespace()
            .last()
            .unwrap_or("")
            .to_ascii_lowercase();
        let after = rest[eq + 1..].trim_start();
        let mut chars = after.chars();
        let Some(quote) = chars.next() else { break };
        if quote != '"' && quote != '\'' {
            break;
        }
        let Some(end) = after[1..].find(quote) else {
            break;
        };
        let value = &after[1..1 + end];
        if !name.is_empty() && out.len() < 32 {
            out.push((name, crate::html::decode_entities(value)));
        }
        rest = &after[1 + end + 1..];
    }
    out
}

/// Parse MathML markup into a shallow element tree. Bounded:
/// node count and depth are capped, malformed markup degrades
/// to whatever was parsed.
fn parse_math_elems(markup: &str) -> Option<MathElem> {
    const MAX_NODES: usize = 2000;
    const MAX_DEPTH: usize = 32;
    let mut nodes = 0usize;
    let mut stack: Vec<MathElem> = vec![MathElem {
        at: 0,
        tag: "math".to_string(),
        children: Vec::new(),
        text: String::new(),
        attrs: Vec::new(),
    }];
    // 本文と同じ区切り方で読む。
    let mut lexer = crate::html::Lexer::new(markup);
    // タグで区切れるまでの字。本文と同じに、区切りごとに前後の空白を落とす。
    let mut pending = String::new();
    // タグの番号は、本文の形を作る所（`mathml_to_text_traced`）と同じに数える。
    let mut tags = 0u32;
    while let Some(lexeme) = lexer.next_lexeme() {
        pending.push_str(&crate::html::decode_entities(lexeme.text));
        if let Some(literal) = lexer.literal(&lexeme) {
            pending.push_str(literal);
            continue;
        }
        if let Some(top) = stack.last_mut() {
            top.text.push_str(pending.trim());
        }
        pending.clear();
        let Some(tag) = lexer.body(&lexeme) else {
            break;
        };
        let number = tags;
        tags = tags.saturating_add(1);
        let closing = tag.starts_with('/');
        let self_closing = tag.ends_with('/');
        let name = crate::html::tag_local_name(tag);
        if name.is_empty() {
            continue;
        }
        if name == "math" && !closing {
            // 一番外の `math` の属性（`display` など）は根に持つ。
            if let [root] = stack.as_mut_slice() {
                if nodes == 0 && root.attrs.is_empty() {
                    root.attrs = math_attrs(tag);
                }
            }
            continue;
        }
        if closing {
            if stack.len() > 1 {
                if let Some(pos) = stack.iter().rposition(|e| e.tag == name) {
                    while stack.len() > pos {
                        let done = stack.pop().unwrap();
                        if let Some(parent) = stack.last_mut() {
                            parent.children.push(done);
                        }
                    }
                }
            }
            continue;
        }
        nodes += 1;
        // 上限を超える式は、途中で切って組まずに、全体を代わりの出し方に任せる。
        if nodes > MAX_NODES || (!self_closing && stack.len() >= MAX_DEPTH) {
            return None;
        }
        let elem = MathElem {
            at: number,
            tag: name.into_owned(),
            children: Vec::new(),
            text: String::new(),
            attrs: math_attrs(tag),
        };
        // `mglyph` は画像を使わず、`alt` の字を、字を持つ要素の中の字の並びに足す。
        if elem.tag == "mglyph" {
            if let Some(parent) = stack.last_mut() {
                if crate::html::is_math_token(&parent.tag) {
                    parent.text.push_str(elem.attr("alt").unwrap_or(""));
                }
            }
        }
        if self_closing {
            if let Some(parent) = stack.last_mut() {
                parent.children.push(elem);
            }
        } else {
            stack.push(elem);
        }
    }
    while stack.len() > 1 {
        let done = stack.pop().unwrap();
        if let Some(parent) = stack.last_mut() {
            parent.children.push(done);
        }
    }
    stack.pop().filter(|root| !exceeds_grid(root))
}

/// 表の行と列、`mmultiscripts` の添字の組が、組める数を超える。
fn exceeds_grid(elem: &MathElem) -> bool {
    let many = |tags: &[&str], elem: &MathElem, limit: usize| {
        elem.children
            .iter()
            .filter(|c| tags.contains(&c.tag.as_str()))
            .count()
            > limit
    };
    (elem.tag == "mtable" && many(&["mtr", "mlabeledtr"], elem, consts::MAX_TRACKS))
        || ((elem.tag == "mtr" || elem.tag == "mlabeledtr")
            && many(&["mtd"], elem, consts::MAX_TRACKS))
        || (elem.tag == "mmultiscripts" && {
            // 基の後ろの子を、`mprescripts` で区切って 2 つずつ組にする。
            let scripts = elem.children.get(1..).unwrap_or_default();
            scripts
                .split(|c| c.tag == "mprescripts")
                .any(|side| side.len() > consts::MAX_SCRIPT_PAIRS * 2)
        })
        || elem.children.iter().any(exceeds_grid)
}

fn math_node(elem: &MathElem) -> MathNode {
    let node = math_element(elem);
    match StyleAttrs::read(elem) {
        Some(attrs) => MathNode::Styled {
            attrs,
            child: Box::new(node),
        },
        None => node,
    }
}

fn math_element(elem: &MathElem) -> MathNode {
    let kids = || -> Vec<MathNode> { elem.children.iter().map(math_node).collect() };
    let nth = |i: usize| {
        Box::new(
            elem.children
                .get(i)
                .map(math_node)
                .unwrap_or(MathNode::Empty),
        )
    };
    let length = |name: &str| elem.attr(name).and_then(Length::parse);
    let flag = |name: &str| {
        elem.attr(name)
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
    };
    match elem.tag.as_str() {
        "mstack" | "mlongdiv" => stack::read(elem),
        "mi" | "mn" | "mo" | "mtext" | "ms" | "mchar" => {
            // `ms` の引用符は、指定があるときだけ出す（MathML Core は既定で出さない）。
            let quote = |name: &str| {
                elem.attr(name)
                    .filter(|_| elem.tag == "ms")
                    .unwrap_or_default()
            };
            if elem.text.is_empty() && !elem.children.is_empty() {
                let token = |text: &str, parts| MathNode::Token {
                    text: text.to_string(),
                    identifier: false,
                    space_like: false,
                    op: None,
                    source: TokenSource { at: elem.at, parts },
                };
                let mut row = kids();
                if !quote("lquote").is_empty() {
                    row.insert(0, token(quote("lquote"), &[MathPart::Open]));
                }
                if !quote("rquote").is_empty() {
                    row.push(token(quote("rquote"), &[MathPart::Close]));
                }
                return MathNode::Row(row);
            }
            let text = format!("{}{}{}", quote("lquote"), elem.text, quote("rquote"));
            MathNode::Token {
                text,
                identifier: elem.tag == "mi",
                space_like: elem.tag == "mtext",
                op: (elem.tag == "mo").then(|| Box::new(Op::read(elem))),
                source: TokenSource {
                    at: elem.at,
                    parts: &[MathPart::Open, MathPart::Content, MathPart::Close],
                },
            }
        }
        "mfrac" => MathNode::Frac {
            num: nth(0),
            den: nth(1),
            thickness: elem.attr("linethickness").and_then(Thickness::parse),
            bevelled: elem.attr("bevelled").is_some_and(|v| v.trim() == "true"),
            num_align: list(elem, "numalign", CellAlign::parse)
                .first()
                .copied()
                .unwrap_or(CellAlign::Center),
            den_align: list(elem, "denomalign", CellAlign::parse)
                .first()
                .copied()
                .unwrap_or(CellAlign::Center),
        },
        "msqrt" => MathNode::Sqrt(Box::new(MathNode::Row(kids())), elem.at),
        "mroot" => MathNode::Root(nth(0), nth(1), elem.at),
        "msup" => MathNode::Sup(nth(0), nth(1)),
        "msub" => MathNode::Sub(nth(0), nth(1)),
        "msubsup" => MathNode::SubSup(nth(0), nth(1), nth(2)),
        "mover" => MathNode::UnderOver {
            base: nth(0),
            under: None,
            over: Some(nth(1)),
            accent: flag("accent"),
            accent_under: false,
        },
        "munder" => MathNode::UnderOver {
            base: nth(0),
            under: Some(nth(1)),
            over: None,
            accent: false,
            accent_under: flag("accentunder"),
        },
        "munderover" => MathNode::UnderOver {
            base: nth(0),
            under: Some(nth(1)),
            over: Some(nth(2)),
            accent: flag("accent"),
            accent_under: flag("accentunder"),
        },
        "mmultiscripts" => {
            let mut post = Vec::new();
            let mut pre = Vec::new();
            let mut before = false;
            let mut scripts = elem.children.iter().skip(1);
            let script = |e: &MathElem| {
                if e.tag == "none" {
                    MathNode::Empty
                } else {
                    math_node(e)
                }
            };
            while let Some(sub) = scripts.next() {
                if sub.tag == "mprescripts" {
                    before = true;
                    continue;
                }
                let sup = scripts.next();
                let list: &mut Vec<_> = if before { &mut pre } else { &mut post };
                if list.len() < consts::MAX_SCRIPT_PAIRS {
                    list.push((script(sub), sup.map_or(MathNode::Empty, script)));
                }
            }
            MathNode::Multi {
                base: nth(0),
                post,
                pre,
            }
        }
        "mtable" => {
            // Rows are mtr/mlabeledtr children; cap the grid so a
            // hostile table cannot explode layout work.
            let span = |cell: &MathElem, name: &str| {
                cell.attr(name)
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .unwrap_or(1)
                    .clamp(1, consts::MAX_TRACKS)
            };
            let rows: Vec<TableRow> = elem
                .children
                .iter()
                .filter(|row| row.tag == "mtr" || row.tag == "mlabeledtr")
                .take(consts::MAX_TRACKS)
                .map(|row| TableRow {
                    cells: row
                        .children
                        .iter()
                        .filter(|cell| cell.tag == "mtd")
                        .take(consts::MAX_TRACKS)
                        .map(|cell| Cell {
                            node: math_node(cell),
                            columns: span(cell, "columnspan"),
                            rows: span(cell, "rowspan"),
                            align: list(cell, "columnalign", CellAlign::parse).first().copied(),
                            valign: list(cell, "rowalign", RowAlign::parse).first().copied(),
                        })
                        .collect(),
                    align: list(row, "columnalign", CellAlign::parse),
                    valign: list(row, "rowalign", RowAlign::parse).first().copied(),
                })
                .collect();
            if rows.is_empty() {
                MathNode::Row(kids())
            } else {
                let lengths = |name: &str| -> Vec<Length> {
                    list(elem, name, Length::parse)
                        .into_iter()
                        .flatten()
                        .collect()
                };
                let flag = |name: &str| elem.attr(name).is_some_and(|v| v.trim() == "true");
                let attrs = TableAttrs {
                    align: list(elem, "columnalign", CellAlign::parse),
                    valign: list(elem, "rowalign", RowAlign::parse),
                    column_lines: list(elem, "columnlines", LineStyle::parse),
                    row_lines: list(elem, "rowlines", LineStyle::parse),
                    frame: list(elem, "frame", LineStyle::parse)
                        .first()
                        .copied()
                        .unwrap_or_default(),
                    column_spacing: lengths("columnspacing"),
                    row_spacing: lengths("rowspacing"),
                    frame_spacing: lengths("framespacing"),
                    equal_rows: flag("equalrows"),
                    equal_columns: flag("equalcolumns"),
                    display: flag("displaystyle"),
                };
                MathNode::Table {
                    rows,
                    attrs: Box::new(attrs),
                }
            }
        }
        "mspace" => MathNode::Space {
            linebreak: LineBreakHint::read(elem),
            width: length("width"),
            height: length("height"),
            depth: length("depth"),
        },
        "mphantom" => MathNode::Phantom(Box::new(MathNode::Row(kids()))),
        "menclose" => MathNode::Enclose {
            notations: elem
                .attr("notation")
                .unwrap_or("longdiv")
                .split_whitespace()
                .take(16)
                .map(str::to_string)
                .collect(),
            child: Box::new(MathNode::Row(kids())),
        },
        "mpadded" => {
            let pad = |name: &str| elem.attr(name).and_then(PadLength::parse);
            MathNode::Padded {
                width: pad("width"),
                height: pad("height"),
                depth: pad("depth"),
                lspace: pad("lspace"),
                voffset: pad("voffset"),
                child: Box::new(MathNode::Row(kids())),
            }
        }
        "mfenced" => {
            let open = elem.attr("open").unwrap_or("(").to_string();
            let close = elem.attr("close").unwrap_or(")").to_string();
            let separators: Vec<char> = elem
                .attr("separators")
                .unwrap_or(",")
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            let token = |text: String, form: Form, parts| MathNode::Token {
                source: TokenSource { at: elem.at, parts },
                text,
                identifier: false,
                space_like: false,
                op: Some(Box::new(Op {
                    explicit: Some(form),
                    ..Op::read(&MathElem::default())
                })),
            };
            let mut row = vec![token(open, Form::Prefix, &[MathPart::Open])];
            for (i, kid) in kids().into_iter().enumerate() {
                if i > 0 && !separators.is_empty() {
                    let sep = separators[(i - 1).min(separators.len() - 1)];
                    row.push(token(sep.to_string(), Form::Infix, &[]));
                }
                row.push(kid);
            }
            row.push(token(close, Form::Postfix, &[MathPart::Close]));
            MathNode::Row(row)
        }
        "semantics" => kids().into_iter().next().unwrap_or(MathNode::Empty),
        // 選ばれた子（1 始まり。無いか範囲の外なら 1 つ目）だけを組む。
        "maction" => {
            let selected = elem
                .attr("selection")
                .and_then(|v| v.trim().parse::<usize>().ok())
                .filter(|&n| n >= 1 && n <= elem.children.len())
                .unwrap_or(1);
            *nth(selected - 1)
        }
        "annotation" | "annotation-xml" => MathNode::Empty,
        // math, mrow, mstyle, merror, mtr/mtd, and anything
        // unknown: sequence of children, or its own text when it
        // has no element children.
        _ => {
            if elem.children.is_empty() {
                let text = elem.text.trim().to_string();
                if text.is_empty() {
                    MathNode::Empty
                } else {
                    MathNode::Token {
                        text,
                        identifier: false,
                        space_like: false,
                        op: None,
                        source: TokenSource {
                            at: elem.at,
                            parts: &[MathPart::Content],
                        },
                    }
                }
            } else {
                MathNode::Row(kids())
            }
        }
    }
}

/// 数式の中の塗る矩形。位置は箱の左端とベースラインから。
#[derive(Debug, Clone, Copy)]
pub(super) struct MathRect {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) w: f32,
    pub(super) h: f32,
    pub(super) color: [u8; 4],
}

/// 行は式の基線を字の枠の下端の、この比（em）だけ上に置く。
pub(super) const LINE_DESCENT: f32 = 0.2;

/// 字の枠の上端から式の基線までの比。
const LINE_ASCENT: f32 = 1.0 - LINE_DESCENT;

/// 縦に伸ばした字形。`glyphs` の 2 つ目は、墨の上端を 0 とした字の枠の上端。
struct Tall {
    glyphs: Vec<(Glyph, f32)>,
    advance: f32,
    height: f32,
    /// 斜体の補正（画素）。
    italics: f32,
}

/// A laid-out math box: glyphs and rules positioned relative to
/// the box's left edge and baseline (y down, so glyph tops are
/// negative).
struct MathBox {
    glyphs: Vec<(Glyph, f32, f32)>,
    rects: Vec<MathRect>,
    width: f32,
    ascent: f32,
    descent: f32,
    /// 大きな演算子の斜体の補正（画素）。上下と横の添え物の位置をずらす。
    italics: f32,
}

impl MathBox {
    /// 中身を全部 `by` だけ下げ、箱の上下も同じだけ直す。
    fn shift_down(&mut self, by: f32) {
        for (_, _, y) in &mut self.glyphs {
            *y += by;
        }
        for rect in &mut self.rects {
            rect.y += by;
        }
        self.ascent -= by;
        self.descent += by;
    }

    fn empty() -> Self {
        MathBox {
            glyphs: Vec::new(),
            rects: Vec::new(),
            width: 0.0,
            ascent: 0.0,
            descent: 0.0,
            italics: 0.0,
        }
    }
    fn shift(&mut self, dx: f32, dy: f32) {
        for (_, x, y) in &mut self.glyphs {
            *x += dx;
            *y += dy;
        }
        for r in &mut self.rects {
            r.x += dx;
            r.y += dy;
        }
    }
    fn absorb(&mut self, mut other: MathBox, dx: f32, dy: f32) {
        other.shift(dx, dy);
        self.glyphs.extend(other.glyphs);
        self.rects.extend(other.rects);
    }
    fn rule(&mut self, x: f32, y: f32, w: f32, h: f32, color: [u8; 4]) {
        if w > 0.0 && h > 0.0 {
            self.rects.push(MathRect { x, y, w, h, color });
        }
    }
    /// 斜めの線や弧は、`thick` 角の点を並べて描く。`budget` は式に残る点の数で、足りなければ
    /// 線の長いほうの向きに渡した矩形 1 つにする。
    fn line(
        &mut self,
        from: (f32, f32),
        to: (f32, f32),
        thick: f32,
        color: [u8; 4],
        budget: &mut usize,
    ) -> bool {
        let length = (to.0 - from.0).hypot(to.1 - from.1);
        let dots = ((length / thick.max(0.5)).ceil() as usize).clamp(1, consts::MAX_DOTS);
        let Some(left) = budget.checked_sub(dots + 1) else {
            let (dx, dy) = ((to.0 - from.0).abs(), (to.1 - from.1).abs());
            let (mid_x, mid_y) = ((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0);
            if dx >= dy {
                self.rule(from.0.min(to.0), mid_y - thick / 2.0, dx, thick, color);
            } else {
                self.rule(mid_x - thick / 2.0, from.1.min(to.1), thick, dy, color);
            }
            return false;
        };
        *budget = left;
        for i in 0..=dots {
            let t = i as f32 / dots as f32;
            let x = from.0 + (to.0 - from.0) * t;
            let y = from.1 + (to.1 - from.1) * t;
            self.rule(x - thick / 2.0, y - thick / 2.0, thick, thick, color);
        }
        true
    }
    fn scale(&mut self, factor: f32) {
        for (g, x, y) in &mut self.glyphs {
            *x *= factor;
            *y *= factor;
            g.scale(factor);
        }
        for r in &mut self.rects {
            r.x *= factor;
            r.y *= factor;
            r.w *= factor;
            r.h *= factor;
        }
        self.width *= factor;
        self.ascent *= factor;
        self.descent *= factor;
    }
}

/// `variant` が本文の書体で斜体・太字にできるか。
fn faces_of(variant: Variant) -> (bool, bool) {
    match variant {
        Variant::Italic => (true, false),
        Variant::Bold => (false, true),
        Variant::BoldItalic => (true, true),
        _ => (false, false),
    }
}

/// 下の要素へ引き継ぐ組み方。
#[derive(Clone, Copy)]
struct Context {
    size: f32,
    /// 式の元の字の大きさ。
    base: f32,
    color: [u8; 4],
    /// 本文の指定（`visibility`・`opacity`）で、`mathcolor` などの色に掛ける濃さ。
    paint: f32,
    variant: Option<Variant>,
    /// `displaystyle`。`display="block"` でも指定でもない式は偽。
    display: bool,
    script_level: i8,
}

impl Context {
    fn clamp(&self, size: f32) -> f32 {
        if size.is_finite() {
            size.clamp(self.base * consts::MIN_SIZE, self.base * consts::MAX_SIZE)
        } else {
            self.base
        }
    }

    /// 要素の属性の色を、本文の指定の濃さで塗る色。
    fn painted(&self, mut color: [u8; 4]) -> [u8; 4] {
        color[3] = (f32::from(color[3]) * self.paint) as u8;
        color
    }

    /// 字の大きさを `factor` 倍にした組み方。
    fn scaled(&self, factor: f32) -> Context {
        Context {
            size: self.clamp(self.size * factor),
            ..*self
        }
    }

    /// 添字の組み方。
    fn script(&self, factor: f32) -> Context {
        Context {
            display: false,
            script_level: self.script_level.saturating_add(1),
            ..self.scaled(factor)
        }
    }

    fn with(&self, attrs: &StyleAttrs, metrics: &MathMetrics) -> Context {
        let mut next = *self;
        if let Some((relative, level)) = attrs.script_level {
            let level = if relative {
                self.script_level.saturating_add(level)
            } else {
                level
            };
            let steps = i32::from(level) - i32::from(self.script_level);
            next.script_level = level;
            next.size = self.clamp(self.size * metrics.script_scale.powi(steps.clamp(-8, 8)));
        }
        match attrs.size {
            Some(MathSize::Factor(f)) => next.size = self.clamp(next.size * f),
            Some(MathSize::Length(l)) => next.size = self.clamp(l.px(next.size, next.size)),
            None => {}
        }
        next.color = attrs.color.map_or(next.color, |c| next.painted(c));
        next.variant = attrs.variant.or(next.variant);
        next.display = attrs.display.unwrap_or(next.display);
        next
    }
}

struct Typesetter<'a, 'b> {
    shaper: &'a mut Shaper<'b>,
    style: &'a RunStyle,
    offset: usize,
    body: BodyText,
    /// `mathsize` で大きさを変えた所がある。
    resized: bool,
    /// 寸法の比。
    metrics: MathMetrics,
    /// 式の字（`mtext` のほか）を組む、MATH 表を持つ家族。無ければ本文の字体。
    math_family: Option<FamilyChoice>,
    /// 組んでいる token が本文の字体のもの（`mtext`）。
    text_font: bool,
    /// 添字の深さごとの、式の字体の整形の指定。
    shapes: [Option<std::sync::Arc<ShapeStyle>>; 3],
    /// 字体に無い字の代わりの字形（U+FFFD）。
    missing: Option<(fontdb::ID, u16)>,
    /// 斜めの線と円に残る点の数。
    dots: usize,
    /// 残りの、伸ばす演算子の部品の字形の数。
    pieces: usize,
    /// 部品か点の残りが足りず、式の形を略した所がある。
    spent: bool,
    /// 上限を超えて、中身の一部を組めなかった。
    truncated: bool,
    /// 書体を移した字をどう組むか（字と書体ごとに 1 度だけ決める）。
    choices: HashMap<(String, Variant, bool), Choice>,
    /// 次に組む行が、分ける行になりうるか。
    collect: bool,
    /// 分ける行の入れ子の深さ。
    nest: u8,
    /// 直前に組んだ分ける行の、最初の関係の記号の頭と後ろ。
    relation: Option<(f32, f32)>,
    breaking: Breaking,
}

/// `mathvariant` の字の組み方。
#[derive(Clone, Copy, PartialEq)]
enum Choice {
    /// 数学用英数字の字形。
    Mapped,
    /// 元の字を、本文の字体の本物の斜体・太字で。
    Face,
    /// 元の字をそのまま。
    Plain,
}

impl Typesetter<'_, '_> {
    /// 式の字を組む指定。
    fn formula_style(&mut self, cx: &Context) -> RunStyle {
        let mut style = self.style.clone();
        style.paint.color = cx.color;
        let Some(family) = self.math_family.as_ref().filter(|_| !self.text_font) else {
            return style;
        };
        // 添字は、字体が持つ添字向けの字形にする。
        let level = match self.metrics.table {
            Some(_) => cx.script_level.clamp(0, 2),
            None => 0,
        };
        let shape = self.shapes[usize::from(level.unsigned_abs())].get_or_insert_with(|| {
            let mut shape = (*self.style.shape).clone();
            shape.family = family.clone();
            if level > 0 {
                shape
                    .font_features
                    .push(("ssty".to_string(), u32::from(level.unsigned_abs())));
            }
            std::sync::Arc::new(shape)
        });
        style.shape = std::sync::Arc::clone(shape);
        style
    }

    fn shape(&mut self, text: &str, cx: &Context) -> Vec<Glyph> {
        let style = self.formula_style(cx);
        self.shaper.shape(text, cx.size, false, &style, self.offset)
    }

    /// `text` の字を `variant` の書体で整形する。字形の `ch` は元の字にする。順に、本文の字体が持つ
    /// 数学用英数字、本文の字体の本物の斜体・太字、ほかの字体の数学用英数字、元の字。
    fn shape_variant(&mut self, text: &str, variant: Variant, cx: &Context) -> Vec<Glyph> {
        let mapped: String = text.chars().map(|c| variant.map(c)).collect();
        if mapped == text {
            return self.shape(text, cx);
        }
        let key = (text.to_string(), variant, self.text_font);
        let choice = match self.choices.get(&key) {
            Some(&choice) => choice,
            None => {
                // 選ぶための整形は描かないので、無い字を控えない。
                let noted = self.shaper.take_missing();
                let choice = self.choose(text, &mapped, variant, cx);
                self.shaper.restore_missing(noted);
                self.choices.insert(key, choice);
                choice
            }
        };
        match choice {
            Choice::Plain => self.shape(text, cx),
            Choice::Face => self.shape_face(text, variant, cx),
            Choice::Mapped => {
                let mut glyphs = self.shape(&mapped, cx);
                let originals: Vec<char> = text.chars().collect();
                for g in &mut glyphs {
                    let at = (g.char_offset as usize).saturating_sub(self.offset);
                    if let Some(&c) = originals.get(at) {
                        g.ch = c;
                    }
                }
                glyphs
            }
        }
    }

    fn choose(&mut self, text: &str, mapped: &str, variant: Variant, cx: &Context) -> Choice {
        if self.missing.is_none() {
            self.missing = self
                .shape("\u{fffd}", cx)
                .first()
                .map(|g| (g.font_id, g.glyph_id));
        }
        let missing = self.missing;
        let present = |glyphs: &[Glyph]| {
            !glyphs.iter().any(|g| {
                !g.ch.is_whitespace()
                    && (g.glyph_id == 0 || missing == Some((g.font_id, g.glyph_id)))
            })
        };
        let plain = self.shape(text, cx);
        let math = self.shape(mapped, cx);
        let math_present = present(&math);
        if math_present
            && math
                .iter()
                .all(|m| plain.iter().any(|p| p.font_id == m.font_id))
        {
            return Choice::Mapped;
        }
        let (italic, bold) = faces_of(variant);
        if italic || bold {
            let face = self.shape_face(text, variant, cx);
            if present(&face) && self.is_real_face(&plain, &face, italic, bold) {
                return Choice::Face;
            }
        }
        if math_present {
            Choice::Mapped
        } else {
            Choice::Plain
        }
    }

    /// 本文の書体を斜体・太字にして `text` を整形する。
    fn shape_face(&mut self, text: &str, variant: Variant, cx: &Context) -> Vec<Glyph> {
        let (italic, bold) = faces_of(variant);
        let mut style = self.formula_style(cx);
        std::sync::Arc::make_mut(&mut style.shape).italic |= italic;
        if bold {
            std::sync::Arc::make_mut(&mut style.shape).weight = 700;
        }
        self.shaper.shape(text, cx.size, false, &style, self.offset)
    }

    /// `face` の字形が、`plain` と同じ家族の本物の斜体・太字か（傾けただけの合成は含まない）。
    fn is_real_face(&mut self, plain: &[Glyph], face: &[Glyph], italic: bool, bold: bool) -> bool {
        let traits: Vec<_> = face
            .iter()
            .map(|g| self.shaper.fs.traits(g.font_id))
            .collect();
        let db = self.shaper.fs.db();
        let family = |id| db.face(id).and_then(|f| f.families.first().map(|n| &n.0));
        face.iter().zip(traits).all(|(g, traits)| {
            let Some((weight, slanted)) = traits else {
                return false;
            };
            plain.iter().any(|p| family(p.font_id) == family(g.font_id))
                && (!italic || slanted)
                && (!bold || weight >= 600)
        })
    }

    fn token(
        &mut self,
        text: &str,
        identifier: bool,
        source: TokenSource,
        cx: &Context,
    ) -> MathBox {
        if text.is_empty() {
            return MathBox::empty();
        }
        let mut chars = text.chars();
        let single = chars.next().is_some() && chars.next().is_none();
        let variant = cx
            .variant
            .or((identifier && single).then_some(Variant::Italic));
        let mut glyphs = match variant {
            Some(variant) => self.shape_variant(text, variant, cx),
            None => self.shape(text, cx),
        };
        // 整形した位置は `text` の中の番号なので、本文の位置に直す。本文に無い字の字形は、
        // 前の字の後ろで長さ 0。
        let positions = self.body.positions(text, source);
        for g in &mut glyphs {
            let from = (g.char_offset as usize).saturating_sub(self.offset);
            let to = (from + usize::from(g.char_len)).min(positions.len());
            let mut covered = positions.get(from..to).unwrap_or_default().iter().flatten();
            match covered.next() {
                Some(&first) => {
                    let end = covered.next_back().copied().unwrap_or(first) + 1;
                    g.char_offset = first;
                    g.char_len = u16::try_from(end.saturating_sub(first)).unwrap_or(u16::MAX);
                }
                None => {
                    g.char_offset = u32::try_from(self.offset).unwrap_or(u32::MAX);
                    g.char_len = 0;
                }
            }
        }
        if let Some(&last) = positions.iter().flatten().next_back() {
            self.offset = last as usize + 1;
        }
        let width: f32 = glyphs.iter().map(|g| g.advance).sum();
        let (ascent, descent) = self.ink_extent(&glyphs).map_or(
            (self.metrics.ascent, self.metrics.descent),
            |(top, bottom)| (top, (-bottom).max(0.0)),
        );
        let mut bx = MathBox {
            width,
            ascent: cx.size * ascent,
            descent: cx.size * descent,
            ..MathBox::empty()
        };
        let mut x = 0.0;
        for g in glyphs {
            let advance = g.advance;
            bx.glyphs.push((g, x, -cx.size * self.metrics.ascent));
            x += advance;
        }
        bx
    }

    /// 表のある字体の字なら、字形の墨の上端と下端（比）。
    fn ink_extent(&mut self, glyphs: &[Glyph]) -> Option<(f32, f32)> {
        if self.metrics.table.is_none() || self.text_font {
            return None;
        }
        glyphs
            .iter()
            .filter_map(|g| self.shaper.glyph_ink(g.font_id, g.glyph_id))
            .reduce(|a, b| (a.0.max(b.0), a.1.min(b.1)))
    }

    /// `g` を縦に `target`（画素）以上へ伸ばした版か組み立て。表を持たない字体の字や、版も部品も無い
    /// 字では `None`。版が届かず組み立てもできなければ、いちばん大きい版。
    fn tall(&mut self, g: &Glyph, target: f32) -> Option<Tall> {
        self.metrics.table?;
        let size = g.font_size;
        let built = self.shaper.math_construction(g.font_id, g.glyph_id, true)?;
        let em = target / size;
        let baseline = size * self.metrics.ascent;
        let variant = built.variants.iter().find(|v| v.1 >= em);
        if variant.is_none() {
            if let Some((parts, length)) =
                super::math_table::assemble(&built.parts, built.min_overlap, em).filter(
                    |(parts, _)| {
                        let fits = parts.len() <= self.pieces;
                        self.spent |= !fits;
                        fits
                    },
                )
            {
                let mut glyphs = Vec::with_capacity(parts.len());
                let mut advance = 0.0_f32;
                for (part, at) in parts {
                    let (_, bottom) = self.shaper.glyph_ink(g.font_id, part.glyph)?;
                    let mut piece = g.clone();
                    piece.glyph_id = part.glyph;
                    piece.advance = part.advance * size;
                    advance = advance.max(piece.advance);
                    // 部品の墨の下端を、下から `at` の所に置く。
                    let y = (length - at + bottom) * size - baseline;
                    glyphs.push((piece, y));
                }
                // 墨の取れない字体はここまで来ないので、置く部品だけを残りから引く。
                self.pieces -= glyphs.len();
                return Some(Tall {
                    glyphs,
                    advance,
                    height: length * size,
                    italics: built.italics * size,
                });
            }
        }
        let &(id, _, width) =
            variant.or_else(|| built.variants.iter().max_by(|a, b| a.1.total_cmp(&b.1)))?;
        let (top, bottom) = self.shaper.glyph_ink(g.font_id, id)?;
        let italics = self
            .shaper
            .glyph_math(g.font_id, id)
            .map_or(0.0, |m| m.italics * size);
        let mut tall = g.clone();
        tall.glyph_id = id;
        tall.advance = width * size;
        Some(Tall {
            advance: tall.advance,
            glyphs: vec![(tall, top * size - baseline)],
            height: (top - bottom) * size,
            italics,
        })
    }

    /// 添え物の 1 字を `target` の幅へ伸ばす。表があれば横の版と組み立て、無ければ上線と下線は
    /// 矩形、矢印は矩形と矢じりの字、ほかは字を大きくする（3.5 倍まで）。
    /// 伸ばしたら `true`。
    fn stretch_wide(&mut self, bx: &mut MathBox, target: f32) -> bool {
        let ([(g, x, y)], true) = (bx.glyphs.as_slice(), bx.rects.is_empty()) else {
            return false;
        };
        if g.advance >= target * 0.95 || !target.is_finite() {
            return false;
        }
        let (g, x, y) = (g.clone(), *x, *y);
        if let Some((glyphs, width)) = self.wide_glyphs(&g, target) {
            bx.glyphs = glyphs
                .into_iter()
                .map(|(piece, dx)| (piece, x + dx, y))
                .collect();
            bx.width = bx.width.max(width);
            return true;
        }
        let size = g.font_size;
        let thick = (size * self.metrics.rule).max(1.0);
        let color = g.color;
        if matches!(
            g.ch,
            '_' | '\u{af}' | '\u{203e}' | '\u{2015}' | '\u{305}' | '\u{332}'
        ) {
            // 線は矩形で描き、字は本文の位置のためだけに見えなくして残す。
            let mut hidden = g;
            hidden.color[3] = 0;
            bx.glyphs = vec![(hidden, x, y)];
            bx.rects.clear();
            bx.ascent = thick + size * 0.1;
            bx.descent = 0.0;
            bx.width = target;
            bx.rule(0.0, -thick, target, thick, color);
            return true;
        }
        let ink = self.shaper.glyph_ink(g.font_id, g.glyph_id);
        if let (true, Some((top, bottom))) = (matches!(g.ch, '\u{2192}' | '\u{2190}'), ink) {
            // 矢じりの字を端に置き、残りを軸の高さの矩形でつなぐ。
            let baseline = y + size * BASELINE_RATIO;
            let middle = baseline - (top + bottom) / 2.0 * size;
            let head = g.advance;
            let (glyph_x, from) = if g.ch == '\u{2192}' {
                (target - head, 0.0)
            } else {
                (0.0, head / 2.0)
            };
            bx.glyphs = vec![(g, glyph_x, y)];
            bx.width = target;
            bx.rule(
                from,
                middle - thick / 2.0,
                target - head / 2.0,
                thick,
                color,
            );
            return true;
        }
        let factor = (target / g.advance).min(3.5);
        if factor.is_finite() && factor > 1.0 {
            let mut scaled = g;
            scaled.scale(factor);
            bx.width = bx.width.max(scaled.advance);
            bx.glyphs = vec![(scaled, x, y * factor)];
            bx.ascent *= factor;
            bx.descent *= factor;
            return true;
        }
        false
    }

    /// `g` を横に `target`（画素）以上へ伸ばした版か組み立て。表の無い字体の字では `None`。
    /// 字形と、左端からの位置と、全体の幅を返す。
    fn wide_glyphs(&mut self, g: &Glyph, target: f32) -> Option<(Vec<(Glyph, f32)>, f32)> {
        self.metrics.table?;
        let size = g.font_size;
        let built = self
            .shaper
            .math_construction(g.font_id, g.glyph_id, false)?;
        let em = target / size;
        let variant = built.variants.iter().find(|v| v.1 >= em);
        if variant.is_none() {
            if let Some((parts, length)) =
                super::math_table::assemble(&built.parts, built.min_overlap, em).filter(
                    |(parts, _)| {
                        let fits = parts.len() <= self.pieces;
                        self.spent |= !fits;
                        fits
                    },
                )
            {
                self.pieces -= parts.len();
                let glyphs = parts
                    .into_iter()
                    .map(|(part, at)| {
                        let mut piece = g.clone();
                        piece.glyph_id = part.glyph;
                        piece.advance = part.advance * size;
                        (piece, at * size)
                    })
                    .collect();
                return Some((glyphs, length * size));
            }
        }
        let &(id, _, width) =
            variant.or_else(|| built.variants.iter().max_by(|a, b| a.1.total_cmp(&b.1)))?;
        let mut wide = g.clone();
        wide.glyph_id = id;
        wide.advance = width * size;
        Some((vec![(wide, 0.0)], width * size))
    }

    /// 表の版で大きくした大きな演算子。中心は軸の高さ。版が無ければ `None`。
    fn large_operator(
        &mut self,
        text: &str,
        identifier: bool,
        source: TokenSource,
        cx: &Context,
    ) -> Option<MathBox> {
        let table = self.metrics.table?;
        let offset = self.offset;
        let mut bx = self.token(text, identifier, source, cx);
        let grown = match bx.glyphs.as_slice() {
            [(g, ..)] => self.tall(g, cx.size * table.display_op_height),
            _ => None,
        };
        let Some(grown) = grown else {
            self.offset = offset;
            return None;
        };
        let (_, x, _) = bx.glyphs.remove(0);
        let axis = cx.size * self.metrics.axis;
        let top = -axis - grown.height / 2.0;
        bx.width = x + grown.advance;
        bx.ascent = -top;
        bx.descent = top + grown.height;
        bx.italics = grown.italics;
        bx.glyphs
            .extend(grown.glyphs.into_iter().map(|(g, y)| (g, x, top + y)));
        Some(bx)
    }

    /// 上付きを上げる量と下付きを下げる量。表があれば、基と添字の墨の高さも見る。
    fn script_shifts(
        &self,
        size: f32,
        base: &MathBox,
        sub: Option<&MathBox>,
        sup: Option<&MathBox>,
    ) -> (f32, f32) {
        let mut raise = size * self.metrics.sup_raise;
        let mut lower = size * self.metrics.sub_lower;
        let Some(t) = self.metrics.table else {
            return (raise, lower);
        };
        if let Some(sup) = sup {
            raise = raise
                .max(sup.descent + size * t.sup_bottom_min)
                .max(base.ascent - size * t.sup_drop_max);
        }
        if let Some(sub) = sub {
            lower = lower
                .max(sub.ascent - size * t.sub_top_max)
                .max(base.descent + size * t.sub_drop_min);
        }
        if let (Some(sub), Some(sup)) = (sub, sup) {
            let gap = (raise - sup.descent) - (sub.ascent - lower);
            let short = size * t.sub_sup_gap - gap;
            if short > 0.0 {
                // まず上付きを上げ、上げ切れない分は下付きを下げる。
                let room = size * t.sup_bottom_max_with_sub - (raise - sup.descent);
                let up = short.min(room.max(0.0));
                raise += up;
                lower += short - up;
            }
        }
        (raise, lower)
    }

    /// 添字を基の右端から横に寄せる量（上付き、下付き）。基が 1 字で、表の字体のときだけ寄せる。
    fn script_offsets(
        &mut self,
        base: &MathBox,
        sub: Option<(&MathBox, f32)>,
        sup: Option<(&MathBox, f32)>,
    ) -> (f32, f32) {
        let ([(g, ..)], true) = (base.glyphs.as_slice(), base.rects.is_empty()) else {
            // 部品で組み立てた大きな演算子は、組み立ての補正だけ上付きを右へ寄せる。
            return (base.italics, 0.0);
        };
        if self.metrics.table.is_none() {
            return (0.0, 0.0);
        }
        let (size, ascent, descent) = (g.font_size, base.ascent, base.descent);
        let Some(of_base) = self.shaper.glyph_math(g.font_id, g.glyph_id) else {
            return (0.0, 0.0);
        };
        let mut script = |bx: &MathBox| {
            bx.glyphs
                .first()
                .map(|(g, ..)| (self.shaper.glyph_math(g.font_id, g.glyph_id), g.font_size))
        };
        // 2 つの高さ（添字の墨の端と基の墨の端）で角の寄せを足し、小さいほうを使う。
        let at = |heights: [f32; 2],
                  rise: f32,
                  ssize: f32,
                  base_corner: &dyn Fn(f32) -> f32,
                  script_corner: &dyn Fn(f32) -> f32| {
            heights
                .into_iter()
                .map(|h| base_corner(h / size) * size + script_corner((h - rise) / ssize) * ssize)
                .fold(f32::INFINITY, f32::min)
        };
        let sup = sup.map_or(0.0, |(bx, raise)| {
            let (of_script, ssize) = script(bx).unwrap_or((None, size));
            let kern = at(
                [raise - bx.descent, ascent],
                raise,
                ssize,
                &|h| of_base.top_right.at(h),
                &|h| of_script.as_ref().map_or(0.0, |m| m.bottom_left.at(h)),
            );
            of_base.italics * size + kern
        });
        let sub = sub.map_or(0.0, |(bx, lower)| {
            let (of_script, ssize) = script(bx).unwrap_or((None, size));
            at(
                [bx.ascent - lower, -descent],
                -lower,
                ssize,
                &|h| of_base.bottom_right.at(h),
                &|h| of_script.as_ref().map_or(0.0, |m| m.top_left.at(h)),
            )
        });
        (sup, sub)
    }

    /// 添字の後ろに足す空き。
    fn after_script(&self, size: f32) -> f32 {
        self.metrics
            .table
            .map_or(0.0, |t| size * t.space_after_script)
    }

    /// 本文の字ではない字形（分数の斜線など）。字の位置を数えない。
    fn decoration(&mut self, ch: char, size: f32, cx: &Context) -> Option<Glyph> {
        self.text_font = false;
        let mut style = self.formula_style(cx);
        std::sync::Arc::make_mut(&mut style.shape).emphasis = false;
        let mut glyph = self
            .shaper
            .shape(&ch.to_string(), size, false, &style, 0)
            .into_iter()
            .next()
            .filter(|g| g.glyph_id != 0)?;
        glyph.marks.set_annotation(true);
        glyph.char_offset = u32::try_from(self.offset).unwrap_or(u32::MAX);
        glyph.char_len = 0;
        Some(glyph)
    }

    fn layout(&mut self, node: &MathNode, cx: &Context) -> MathBox {
        let size = cx.size;
        // 式の全体を分ける行は、外側の 1 子の行と、背景の無い指定だけをたどった先。
        let collect = std::mem::take(&mut self.collect);
        self.collect = collect
            && match node {
                MathNode::Row(children) => children.len() == 1,
                MathNode::Styled { attrs, .. } => attrs.background.is_none(),
                _ => false,
            };
        match node {
            MathNode::Empty => MathBox {
                width: 0.0,
                ascent: size * self.metrics.ascent,
                descent: size * self.metrics.descent,
                ..MathBox::empty()
            },
            MathNode::Token {
                text,
                identifier,
                op,
                source,
                space_like,
            } => {
                // 空白扱いの token は `mtext` で、本文の字体で組む。
                self.text_font = *space_like;
                // 大きな演算子は、行の中の式（`displaystyle` が偽）でなければ大きく組む。
                let large = op.as_ref().is_some_and(|op| op.properties(text).largeop);
                if large && cx.display {
                    if let Some(bx) = self.large_operator(text, *identifier, *source, cx) {
                        return bx;
                    }
                    self.token(
                        text,
                        *identifier,
                        *source,
                        &cx.scaled(self.metrics.large_op_scale),
                    )
                } else {
                    self.token(text, *identifier, *source, cx)
                }
            }
            MathNode::Space {
                width,
                height,
                depth,
                ..
            } => {
                let of = |l: &Option<Length>| l.map_or(0.0, |l| l.px(size, 0.0).max(0.0));
                MathBox {
                    // 幅は負にでき、後ろの中身を前へ戻す。
                    width: width.map_or(0.0, |l| l.px(size, 0.0)),
                    ascent: of(height),
                    descent: of(depth),
                    ..MathBox::empty()
                }
            }
            MathNode::Styled { attrs, child } => {
                self.resized |= attrs.size.is_some();
                let next = cx.with(attrs, &self.metrics);
                let mut bx = self.layout(child, &next);
                if let Some(color) = attrs.background {
                    let mut behind = MathBox::empty();
                    let color = next.painted(color);
                    behind.rule(0.0, -bx.ascent, bx.width, bx.ascent + bx.descent, color);
                    behind.rects.append(&mut bx.rects);
                    bx.rects = behind.rects;
                }
                bx
            }
            MathNode::Phantom(child) => {
                let offset = self.offset;
                let mut bx = self.layout(child, cx);
                // 見えない中身は本文の形にも無いので、字の位置を進めない。
                self.offset = offset;
                bx.glyphs.clear();
                bx.rects.clear();
                bx
            }
            MathNode::Padded {
                width,
                height,
                depth,
                lspace,
                voffset,
                child,
            } => {
                let mut bx = self.layout(child, cx);
                let content = (bx.width, bx.ascent, bx.descent);
                let set = |length: &Option<PadLength>, own: f32| {
                    length.map_or(own, |l| l.apply(own, size, content))
                };
                let left = set(lspace, 0.0);
                let up = set(voffset, 0.0);
                bx.shift(left, -up);
                bx.width = set(width, bx.width).max(0.0);
                bx.ascent = set(height, bx.ascent).max(0.0);
                bx.descent = set(depth, bx.descent).max(0.0);
                bx
            }
            MathNode::Enclose { notations, child } => {
                let inner = self.layout(child, cx);
                self.enclose(notations, inner, cx)
            }
            MathNode::Row(children) => {
                let mut bx = MathBox::empty();
                // この行が直接持つ伸びる演算子の字形の番号。
                let mut fences = Vec::new();
                // 行そのものが演算子なら、空きは外の行が足す。
                let add_space = embellished(children).is_none();
                let collect = collect && children.len() > 1;
                let scratch = &self.shaper.break_scratch;
                let (slot_mark, found_mark) = (scratch.slots.len(), scratch.found.len());
                let mut inner_relation = None;
                for child in children {
                    let from = (bx.glyphs.len(), bx.rects.len());
                    let inside = collect && splits_inside(child);
                    let inner_mark = self.shaper.break_scratch.found.len();
                    if inside {
                        self.collect = true;
                        self.nest = self.nest.saturating_add(1);
                        self.relation = None;
                    }
                    let child_box = self.layout(child, cx);
                    if inside {
                        self.nest = self.nest.saturating_sub(1);
                    }
                    let (lspace, rspace) = match core_op(child) {
                        Some((text, op)) if add_space => op.spaces(text, cx.size),
                        _ => (0.0, 0.0),
                    };
                    if let Some(stretch) = stretch_of(child) {
                        let from = bx.glyphs.len();
                        fences.extend((from..from + child_box.glyphs.len()).map(|i| (i, stretch)));
                    }
                    bx.ascent = bx.ascent.max(child_box.ascent);
                    bx.descent = bx.descent.max(child_box.descent);
                    let dx = bx.width + lspace;
                    bx.width = dx + child_box.width + rspace;
                    bx.absorb(child_box, dx, 0.0);
                    if collect {
                        let scratch = &mut self.shaper.break_scratch;
                        let inner = (inner_mark, scratch.found.len());
                        // 入れ子の行で見つけた所を、この行の位置と番号にする。
                        for found in &mut scratch.found[inner.0..inner.1] {
                            found.x += dx;
                            found.glyphs += from.0;
                            found.rects += from.1;
                        }
                        if inside {
                            inner_relation = inner_relation
                                .or(self.relation.map(|(head, after)| (head + dx, after + dx)));
                        }
                        scratch.slots.push(Slot {
                            before: dx,
                            after: bx.width,
                            from,
                            to: (bx.glyphs.len(), bx.rects.len()),
                            inner,
                        });
                    }
                }
                // 負の空きで戻しても、行の幅は負にしない。
                bx.width = bx.width.max(0.0);
                if bx.ascent == 0.0 && bx.descent == 0.0 {
                    bx.ascent = size * self.metrics.ascent;
                    bx.descent = size * self.metrics.descent;
                }
                let moved = self.stretch(&mut bx, &fences, cx, collect);
                if collect {
                    let scratch = &mut self.shaper.break_scratch;
                    if moved {
                        for slot in &mut scratch.slots[slot_mark..] {
                            slot.from.0 = scratch.moved[slot.from.0];
                            slot.to.0 = scratch.moved[slot.to.0];
                        }
                        for found in &mut scratch.found[found_mark..] {
                            found.glyphs = scratch.moved[found.glyphs];
                        }
                    }
                    let own = self
                        .breaking
                        .row(children, &bx, scratch, slot_mark, self.nest);
                    scratch.slots.truncate(slot_mark);
                    self.relation = own.or(inner_relation);
                }
                bx
            }
            MathNode::Frac {
                num,
                den,
                thickness,
                bevelled,
                num_align,
                den_align,
            } => {
                let small = if cx.display {
                    Context {
                        display: false,
                        ..*cx
                    }
                } else {
                    cx.script(self.metrics.fraction_scale)
                };
                let num_box = self.layout(num, &small);
                let den_box = self.layout(den, &small);
                let rule_h = thickness.map_or((size * self.metrics.rule).max(1.0), |t| t.px(size));
                let rule_y = -size * self.metrics.axis;
                if *bevelled {
                    return self.bevel(num_box, den_box, cx);
                }
                let pad = size * 0.18;
                let width = num_box.width.max(den_box.width) + pad * 2.0;
                let gap = size * 0.12;
                let mut rule_y = rule_y;
                let mut num_baseline = rule_y - gap - num_box.descent;
                let mut den_baseline = rule_y + rule_h + gap + den_box.ascent;
                if let Some(t) = self.metrics.table {
                    // 表の軸は横線の中心。
                    rule_y -= rule_h / 2.0;
                    let pick = |display, plain| size * if cx.display { display } else { plain };
                    num_baseline = (-pick(t.num_shift_display, t.num_shift))
                        .min(rule_y - pick(t.num_gap_display, t.num_gap) - num_box.descent);
                    den_baseline = pick(t.den_shift_display, t.den_shift)
                        .max(rule_y + rule_h + pick(t.den_gap_display, t.den_gap) + den_box.ascent);
                }
                let mut bx = MathBox {
                    width,
                    ascent: -(num_baseline - num_box.ascent),
                    descent: den_baseline + den_box.descent,
                    ..MathBox::empty()
                };
                let shift = |align: CellAlign, w: f32| match align {
                    CellAlign::Left => pad,
                    CellAlign::Right => width - pad - w,
                    CellAlign::Center => (width - w) / 2.0,
                };
                let num_dx = shift(*num_align, num_box.width);
                bx.absorb(num_box, num_dx, num_baseline);
                bx.rule(0.0, rule_y, width, rule_h, cx.color);
                let den_dx = shift(*den_align, den_box.width);
                bx.absorb(den_box, den_dx, den_baseline);
                bx
            }
            MathNode::Sqrt(inner, at) | MathNode::Root(inner, _, at) => {
                let index = match node {
                    MathNode::Root(_, index, _) => {
                        Some(self.layout(index, &cx.script(self.metrics.index_scale)))
                    }
                    _ => None,
                };
                let inner_box = self.layout(inner, cx);
                // 根号は本文の「√(」を指す。中身より後の位置は、この字で戻さない。
                let end = self.offset;
                let source = TokenSource {
                    at: *at,
                    parts: &[MathPart::Open],
                };
                self.text_font = false;
                let radical = self.token("√", false, source, cx).glyphs;
                self.offset = end;
                let mut rad_w = radical.first().map(|g| g.0.advance).unwrap_or(size * 0.6);
                let table = self.metrics.table;
                let mut index_w = index.as_ref().map(|b| b.width * 0.7).unwrap_or(0.0);
                let mut index_dx = 0.0;
                let mut gap = size * 0.1;
                let mut rule_h = (size * self.metrics.rule).max(1.0);
                let mut extra = 0.0;
                if let Some(t) = table {
                    let display = if cx.display {
                        t.radical_gap_display
                    } else {
                        t.radical_gap
                    };
                    gap = size * display;
                    rule_h = (size * t.radical_rule).max(1.0);
                    extra = size * t.radical_extra;
                    if let Some(index_box) = &index {
                        index_dx = size * t.kern_before;
                        index_w = (index_dx + index_box.width + size * t.kern_after).max(0.0);
                    }
                }
                // 表があれば、横線の上端から中身の下端までを覆う版か組み立てにする。
                let top = -(inner_box.ascent + gap + rule_h);
                let grown = match radical.first() {
                    Some((g, ..)) => self.tall(g, inner_box.descent - top),
                    None => None,
                };
                if let Some(grown) = &grown {
                    rad_w = grown.advance;
                }
                let mut bx = MathBox {
                    width: index_w + rad_w + inner_box.width + gap,
                    ascent: inner_box.ascent + gap + rule_h + extra,
                    descent: inner_box.descent,
                    ..MathBox::empty()
                };
                if let Some(index_box) = index {
                    let mut dy = -inner_box.ascent * 0.55;
                    if let Some(t) = table {
                        // 指数の下端を、根号の高さのこの割合の所に置く。
                        let height = inner_box.ascent + gap + rule_h + inner_box.descent;
                        dy = inner_box.descent - height * t.degree_raise - index_box.descent;
                        bx.ascent = bx.ascent.max(index_box.ascent - dy);
                    }
                    bx.absorb(index_box, index_dx, dy);
                }
                match grown {
                    Some(grown) => {
                        bx.descent = bx.descent.max(top + grown.height);
                        bx.glyphs
                            .extend(grown.glyphs.into_iter().map(|(g, y)| (g, index_w, top + y)));
                    }
                    None => {
                        for (g, x, _) in radical {
                            bx.glyphs.push((g, index_w + x, -inner_box.ascent));
                        }
                    }
                }
                let inner_dx = index_w + rad_w;
                bx.rule(
                    inner_dx,
                    -(inner_box.ascent + gap),
                    inner_box.width + gap,
                    rule_h,
                    cx.color,
                );
                bx.absorb(inner_box, inner_dx, 0.0);
                bx
            }
            MathNode::Sup(base, sup) => {
                let base_box = self.layout(base, cx);
                let sup_box = self.layout(sup, &cx.script(self.metrics.script_scale));
                let (raise, _) = self.script_shifts(size, &base_box, None, Some(&sup_box));
                let (kern, _) = self.script_offsets(&base_box, None, Some((&sup_box, raise)));
                // 寄せが基の幅より大きく左へ戻らないようにする。
                let kern = kern.max(-base_box.width);
                let mut bx = MathBox {
                    width: base_box.width + sup_box.width + kern + self.after_script(size),
                    ascent: base_box.ascent.max(raise + sup_box.ascent),
                    descent: base_box.descent,
                    ..MathBox::empty()
                };
                let dx = base_box.width + kern;
                bx.absorb(base_box, 0.0, 0.0);
                bx.absorb(sup_box, dx, -raise);
                bx
            }
            MathNode::Sub(base, sub) => {
                let base_box = self.layout(base, cx);
                let sub_box = self.layout(sub, &cx.script(self.metrics.script_scale));
                let (_, lower) = self.script_shifts(size, &base_box, Some(&sub_box), None);
                let (_, kern) = self.script_offsets(&base_box, Some((&sub_box, lower)), None);
                let kern = kern.max(-base_box.width);
                let mut bx = MathBox {
                    width: base_box.width + sub_box.width + kern + self.after_script(size),
                    ascent: base_box.ascent,
                    descent: base_box.descent.max(lower + sub_box.descent),
                    ..MathBox::empty()
                };
                let dx = base_box.width + kern;
                bx.absorb(base_box, 0.0, 0.0);
                bx.absorb(sub_box, dx, lower);
                bx
            }
            MathNode::SubSup(base, sub, sup) => {
                let base_box = self.layout(base, cx);
                self.sub_sup(base_box, sub, sup, cx)
            }
            MathNode::Multi { base, post, pre } => {
                // 字の位置は本文の形と同じく、基、後ろの添字、前の添字の順に数える。
                let base_box = self.layout(base, cx);
                let script = cx.script(self.metrics.script_scale);
                let post: Vec<(MathBox, MathBox)> = post
                    .iter()
                    .map(|(sub, sup)| (self.layout(sub, &script), self.layout(sup, &script)))
                    .collect();
                let pre: Vec<(MathBox, MathBox)> = pre
                    .iter()
                    .map(|(sub, sup)| (self.layout(sub, &script), self.layout(sup, &script)))
                    .collect();
                // 全部の添字の組で、同じ上げ下げにする。
                let (mut raise, mut lower) = self.script_shifts(size, &base_box, None, None);
                for (sub, sup) in pre.iter().chain(&post) {
                    let (up, down) = self.script_shifts(size, &base_box, Some(sub), Some(sup));
                    (raise, lower) = (raise.max(up), lower.max(down));
                }
                let after = self.after_script(size);
                let mut bx = MathBox {
                    ascent: base_box.ascent,
                    descent: base_box.descent,
                    ..MathBox::empty()
                };
                let attach = |bx: &mut MathBox, sub: MathBox, sup: MathBox, right: bool| {
                    let width = sub.width.max(sup.width);
                    // 前の添字は基に寄せる。
                    let (sub_dx, sup_dx) = if right {
                        (width - sub.width, width - sup.width)
                    } else {
                        (0.0, 0.0)
                    };
                    bx.ascent = bx.ascent.max(raise + sup.ascent);
                    bx.descent = bx.descent.max(lower + sub.descent);
                    let x = bx.width;
                    bx.absorb(sup, x + sup_dx, -raise);
                    bx.absorb(sub, x + sub_dx, lower);
                    bx.width += width + after;
                };
                for (sub, sup) in pre {
                    attach(&mut bx, sub, sup, true);
                }
                let x = bx.width;
                bx.width += base_box.width;
                bx.absorb(base_box, x, 0.0);
                for (sub, sup) in post {
                    attach(&mut bx, sub, sup, false);
                }
                bx
            }
            MathNode::UnderOver {
                base,
                under,
                over,
                accent,
                accent_under,
            } => self.under_over(base, under, over, (*accent, *accent_under), cx),
            MathNode::Table { rows, attrs } => self.table(rows, attrs, cx),
            MathNode::Stack(stack) => self.stack(stack, cx),
        }
    }

    fn sub_sup(
        &mut self,
        base_box: MathBox,
        sub: &MathNode,
        sup: &MathNode,
        cx: &Context,
    ) -> MathBox {
        let script = cx.script(self.metrics.script_scale);
        let sub_box = self.layout(sub, &script);
        let sup_box = self.layout(sup, &script);
        let (raise, lower) = self.script_shifts(cx.size, &base_box, Some(&sub_box), Some(&sup_box));
        let (sup_kern, sub_kern) =
            self.script_offsets(&base_box, Some((&sub_box, lower)), Some((&sup_box, raise)));
        let script_w =
            (sup_kern + sup_box.width).max(sub_kern + sub_box.width) + self.after_script(cx.size);
        let mut bx = MathBox {
            width: base_box.width + script_w,
            ascent: base_box.ascent.max(raise + sup_box.ascent),
            descent: base_box.descent.max(lower + sub_box.descent),
            ..MathBox::empty()
        };
        let dx = base_box.width;
        bx.absorb(base_box, 0.0, 0.0);
        bx.absorb(sup_box, dx + sup_kern, -raise);
        bx.absorb(sub_box, dx + sub_kern, lower);
        bx
    }

    /// Large operators get a bigger base glyph; scripts centre
    /// over/under it instead of sitting at the upper/lower right
    /// like msup/msub. `displaystyle` が偽で `movablelimits` なら、上下の添字は右に置く。
    fn under_over(
        &mut self,
        base: &MathNode,
        under: &Option<Box<MathNode>>,
        over: &Option<Box<MathNode>>,
        (accent, accent_under): (bool, bool),
        cx: &Context,
    ) -> MathBox {
        let size = cx.size;
        let movable = core_op(base).is_some_and(|(text, op)| op.properties(text).movablelimits);
        if !cx.display && movable {
            let base_box = self.layout(base, cx);
            return match (under, over) {
                (Some(under), Some(over)) => self.sub_sup(base_box, under, over, cx),
                (Some(script), None) | (None, Some(script)) => {
                    let up = over.is_some();
                    let script_box = self.layout(script, &cx.script(self.metrics.script_scale));
                    let shift = if up {
                        -self
                            .script_shifts(size, &base_box, None, Some(&script_box))
                            .0
                    } else {
                        self.script_shifts(size, &base_box, Some(&script_box), None)
                            .1
                    };
                    let mut bx = MathBox {
                        width: base_box.width + script_box.width,
                        ascent: base_box.ascent.max(script_box.ascent - shift),
                        descent: base_box.descent.max(script_box.descent + shift),
                        ..MathBox::empty()
                    };
                    let dx = base_box.width;
                    bx.absorb(base_box, 0.0, 0.0);
                    bx.absorb(script_box, dx, shift);
                    bx
                }
                (None, None) => base_box,
            };
        }
        let base_box = self.layout(base, cx);
        let script = cx.script(self.metrics.script_scale);
        let under_cx = if accent_under { cx } else { &script };
        let over_cx = if accent { cx } else { &script };
        let mut under_box = under.as_ref().map(|n| self.layout(n, under_cx));
        let mut over_box = over.as_ref().map(|n| self.layout(n, over_cx));
        // 横に伸びる添え物は、基の幅に合わせる。
        let mut stretched = false;
        for (node, bx) in [(under, &mut under_box), (over, &mut over_box)] {
            if let (Some(node), Some(bx)) = (node, bx.as_mut()) {
                if stretches_across(node) {
                    stretched |= self.stretch_wide(bx, base_box.width);
                }
            }
        }
        let attach = match over_box.as_ref() {
            Some(over) if accent && !stretched => self.accent_attachment(&base_box, over, size),
            _ => None,
        };
        let width = base_box
            .width
            .max(under_box.as_ref().map(|b| b.width).unwrap_or(0.0))
            .max(over_box.as_ref().map(|b| b.width).unwrap_or(0.0));
        let gap = size * 0.08;
        // 基の上端と下端から、添え物の基線までの離れ。表があれば、大きな演算子の決まりを使う。
        let table = self.metrics.table;
        let over_rise = over_box.as_ref().map_or(0.0, |b| match attach {
            // アクセントの字形は、基線に置けば x の高さの字の上に来るように作られている。
            Some((raise, _)) => raise - base_box.ascent,
            None => table.filter(|_| !accent).map_or(gap + b.descent, |t| {
                (size * t.upper_gap + b.descent).max(size * t.upper_rise)
            }),
        });
        let under_drop = under_box.as_ref().map_or(0.0, |b| {
            table.filter(|_| !accent_under).map_or(gap + b.ascent, |t| {
                (size * t.lower_gap + b.ascent).max(size * t.lower_drop)
            })
        });
        let over_h = over_box
            .as_ref()
            .map_or(0.0, |b| (over_rise + b.ascent).max(0.0));
        let under_h = under_box.as_ref().map_or(0.0, |b| under_drop + b.descent);
        let mut bx = MathBox {
            width,
            ascent: base_box.ascent + over_h,
            descent: base_box.descent + under_h,
            ..MathBox::empty()
        };
        // 大きな演算子が基なら、上を斜体の補正の半分だけ右へ、下を左へ寄せる。
        let lean = base_box.italics / 2.0;
        if let Some(over_box) = over_box {
            let base_dx = (width - base_box.width) / 2.0;
            let dx = match attach {
                Some((_, shift)) => base_dx + shift,
                None => (width - over_box.width) / 2.0 + lean,
            };
            let dy = -(base_box.ascent + over_rise);
            bx.absorb(over_box, dx, dy);
        }
        let base_dx = (width - base_box.width) / 2.0;
        bx.absorb(base_box, base_dx, 0.0);
        if let Some(under_box) = under_box {
            let dx = (width - under_box.width) / 2.0 - lean;
            // Base descent is not in scope after absorb; use
            // the box descent minus the under script height.
            let dy = bx.descent - under_h + under_drop;
            bx.absorb(under_box, dx, dy);
        }
        bx
    }

    /// 1 字の基に 1 字のアクセントを載せる位置。基線から上げる量と、基の左端からの横の位置。
    /// 表が無いか、アクセントの字形が基線より上に浮いていなければ `None`。
    fn accent_attachment(
        &mut self,
        base: &MathBox,
        over: &MathBox,
        size: f32,
    ) -> Option<(f32, f32)> {
        let t = self.metrics.table?;
        let (([(b, bx, _)], true), ([(a, ax, _)], true)) = (
            (base.glyphs.as_slice(), base.rects.is_empty()),
            (over.glyphs.as_slice(), over.rects.is_empty()),
        ) else {
            return None;
        };
        let (b, bx, a, ax) = (b.clone(), *bx, a.clone(), *ax);
        let (_, bottom) = self.shaper.glyph_ink(a.font_id, a.glyph_id)?;
        let floating = bottom * a.font_size;
        if floating <= 0.0 {
            return None;
        }
        let mut point = |g: &Glyph| {
            self.shaper
                .glyph_math(g.font_id, g.glyph_id)
                .and_then(|m| m.top_accent)
                .map_or(g.advance / 2.0, |v| v * g.font_size)
        };
        let shift = bx + point(&b) - ax - point(&a);
        Some((
            (base.ascent - (size * t.accent_base).min(floating)).max(0.0),
            shift,
        ))
    }

    fn table(&mut self, rows: &[TableRow], attrs: &TableAttrs, cx: &Context) -> MathBox {
        let size = cx.size;
        let cell_cx = Context {
            display: attrs.display,
            ..*cx
        };
        // 各セルの置き場（行、列、行の数、列の数）。上の行の `rowspan` が使う列は飛ばす。
        let mut taken = vec![0usize; consts::MAX_TRACKS];
        let mut placed: Vec<(usize, usize, usize, usize, &Cell, MathBox)> = Vec::new();
        let mut cols = 0;
        for (r, row) in rows.iter().enumerate() {
            let mut c = 0;
            for cell in &row.cells {
                while c < consts::MAX_TRACKS && taken[c] > r {
                    c += 1;
                }
                if c >= consts::MAX_TRACKS {
                    self.truncated = true;
                    break;
                }
                let width = cell.columns.min(consts::MAX_TRACKS - c);
                let height = cell.rows.min(rows.len() - r);
                for until in &mut taken[c..c + width] {
                    *until = (*until).max(r + height);
                }
                let bx = self.layout(&cell.node, &cell_cx);
                placed.push((r, c, height, width, cell, bx));
                c += width;
                cols = cols.max(c);
            }
        }
        // 欄の間。指定が無ければ、欄の余白 0.5ex と 0.4em の 2 つ分。
        let (pad_x, pad_y) = (size * 0.4, size * 0.25);
        let gaps = |values: &[Length], count: usize, default: f32| -> Vec<f32> {
            (0..count.saturating_sub(1))
                .map(|i| nth_or_last(values, i).map_or(default, |l| l.px(size, size).max(0.0)))
                .collect()
        };
        let col_gaps = gaps(&attrs.column_spacing, cols, pad_x * 2.0);
        let row_gaps = gaps(&attrs.row_spacing, rows.len(), pad_y * 2.0);
        // 表の外側と欄の間。
        let edge = |i: usize, default: f32| match attrs.frame {
            LineStyle::None => default,
            _ => attrs
                .frame_spacing
                .get(i)
                .map_or(default, |l| l.px(size, size).max(0.0)),
        };
        let (edge_x, edge_y) = (edge(0, pad_x), edge(1, pad_y));
        let valign = |r: usize, rowspan: usize, cell: &Cell| {
            let align = cell
                .valign
                .or(rows[r].valign)
                .or_else(|| nth_or_last(&attrs.valign, r))
                .unwrap_or(RowAlign::Baseline);
            // 複数の行にまたがる欄は、どの行のベースラインにもそろえない。
            match align {
                RowAlign::Baseline if rowspan > 1 => RowAlign::Center,
                other => other,
            }
        };
        let mut col_w = vec![0.0f32; cols];
        // 行ごとの、ベースラインにそろえる欄の上と下の高さと、ほかの欄の高さ。
        let mut above = vec![0.0f32; rows.len()];
        let mut below = vec![0.0f32; rows.len()];
        let mut other = vec![size; rows.len()];
        for (r, c, height, width, cell, bx) in &placed {
            if *width == 1 {
                col_w[*c] = col_w[*c].max(bx.width);
            }
            if *height == 1 {
                if valign(*r, 1, cell) == RowAlign::Baseline {
                    above[*r] = above[*r].max(bx.ascent);
                    below[*r] = below[*r].max(bx.descent);
                } else {
                    other[*r] = other[*r].max(bx.ascent + bx.descent);
                }
            }
        }
        let mut row_h: Vec<f32> = (0..rows.len())
            .map(|r| (above[r] + below[r]).max(other[r]))
            .collect();
        // またがるセルが入りきらない分は、最後の列と行に足す。
        for (r, c, height, width, _, bx) in &placed {
            if *width > 1 {
                let have: f32 = col_w[*c..c + width].iter().sum::<f32>()
                    + col_gaps[*c..c + width - 1].iter().sum::<f32>();
                col_w[c + width - 1] += (bx.width - have).max(0.0);
            }
            if *height > 1 {
                let have: f32 = row_h[*r..r + height].iter().sum::<f32>()
                    + row_gaps[*r..r + height - 1].iter().sum::<f32>();
                row_h[r + height - 1] += (bx.ascent + bx.descent - have).max(0.0);
            }
        }
        let equalize = |sizes: &mut [f32]| {
            let largest = sizes.iter().copied().fold(0.0, f32::max);
            sizes.fill(largest);
        };
        if attrs.equal_columns {
            equalize(&mut col_w);
        }
        if attrs.equal_rows {
            equalize(&mut row_h);
        }
        let starts = |sizes: &[f32], gaps: &[f32], from: f32| -> Vec<f32> {
            let mut at = from;
            sizes
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    let start = at;
                    at += s + gaps.get(i).copied().unwrap_or(0.0);
                    start
                })
                .collect()
        };
        let col_x = starts(&col_w, &col_gaps, edge_x);
        let row_y = starts(&row_h, &row_gaps, edge_y);
        let width: f32 = col_w.iter().sum::<f32>() + col_gaps.iter().sum::<f32>() + edge_x * 2.0;
        let height: f32 = row_h.iter().sum::<f32>() + row_gaps.iter().sum::<f32>() + edge_y * 2.0;
        // 表の中ほどを、数式の軸に合わせる。
        let ascent = height / 2.0 + size * self.metrics.axis;
        let mut bx = MathBox {
            width,
            ascent,
            descent: height - ascent,
            ..MathBox::empty()
        };
        for (r, c, rowspan, colspan, cell, cell_box) in placed {
            let area_w = col_x[c + colspan - 1] + col_w[c + colspan - 1] - col_x[c];
            let area_h = row_y[r + rowspan - 1] + row_h[r + rowspan - 1] - row_y[r];
            let align = cell
                .align
                .or_else(|| nth_or_last(&rows[r].align, c))
                .or_else(|| nth_or_last(&attrs.align, c))
                .unwrap_or(CellAlign::Center);
            let dx = col_x[c]
                + match align {
                    CellAlign::Left => 0.0,
                    CellAlign::Right => (area_w - cell_box.width).max(0.0),
                    CellAlign::Center => (area_w - cell_box.width) / 2.0,
                };
            let top = -ascent + row_y[r];
            let dy = top
                + match valign(r, rowspan, cell) {
                    RowAlign::Baseline => above[r],
                    RowAlign::Top => cell_box.ascent,
                    RowAlign::Bottom => area_h - cell_box.descent,
                    RowAlign::Center => {
                        (area_h - (cell_box.ascent + cell_box.descent)) / 2.0 + cell_box.ascent
                    }
                };
            bx.absorb(cell_box, dx, dy);
        }
        // 罫線は、欄の間の真ん中に引く。
        let thick = (size * self.metrics.rule).max(1.0);
        for i in 0..cols.saturating_sub(1) {
            let style = nth_or_last(&attrs.column_lines, i).unwrap_or_default();
            let x = col_x[i] + col_w[i] + col_gaps[i] / 2.0 - thick / 2.0;
            self.stroke(&mut bx, style, (x, -ascent), true, height, thick, cx);
        }
        for i in 0..rows.len().saturating_sub(1) {
            let style = nth_or_last(&attrs.row_lines, i).unwrap_or_default();
            let y = -ascent + row_y[i] + row_h[i] + row_gaps[i] / 2.0 - thick / 2.0;
            self.stroke(&mut bx, style, (0.0, y), false, width, thick, cx);
        }
        let bottom = height - ascent;
        for (at, upright, length) in [
            ((0.0, -ascent), false, width),
            ((0.0, bottom - thick), false, width),
            ((0.0, -ascent), true, height),
            ((width - thick, -ascent), true, height),
        ] {
            self.stroke(&mut bx, attrs.frame, at, upright, length, thick, cx);
        }
        bx
    }

    /// `from` から横か縦に `length` の罫線を引く。破線の短い矩形は式の点の上限に数え、
    /// 足りなければ実線にする。
    #[allow(clippy::too_many_arguments)]
    fn stroke(
        &mut self,
        bx: &mut MathBox,
        style: LineStyle,
        (x, y): (f32, f32),
        upright: bool,
        length: f32,
        thick: f32,
        cx: &Context,
    ) {
        let mut piece = |from: f32, len: f32| {
            if upright {
                bx.rule(x, y + from, thick, len, cx.color);
            } else {
                bx.rule(x + from, y, len, thick, cx.color);
            }
        };
        match style {
            LineStyle::None => {}
            LineStyle::Solid => piece(0.0, length),
            LineStyle::Dashed => {
                let (dash, gap) = (cx.size * 0.3, cx.size * 0.2);
                let count = (length / (dash + gap)).ceil().max(1.0) as usize;
                let Some(left) = self.dots.checked_sub(count) else {
                    piece(0.0, length);
                    self.spent = true;
                    return;
                };
                self.dots = left;
                for i in 0..count {
                    let from = i as f32 * (dash + gap);
                    piece(from, dash.min(length - from));
                }
            }
        }
    }

    /// `bevelled` の分数: 分子を左上、分母を右下に置き、間に斜線を引く。
    fn bevel(&mut self, num: MathBox, den: MathBox, cx: &Context) -> MathBox {
        let size = cx.size;
        let shift = size * self.metrics.axis;
        let slash = self.decoration('/', size, cx);
        let slash_w = slash.as_ref().map_or(size * 0.3, |g| g.advance);
        let mut bx = MathBox {
            width: num.width + slash_w + den.width,
            ascent: (num.ascent + shift).max(size * self.metrics.ascent),
            descent: (den.descent + shift).max(size * self.metrics.descent),
            ..MathBox::empty()
        };
        let (num_w, den_x) = (num.width, num.width + slash_w);
        bx.absorb(num, 0.0, -shift);
        if let Some(g) = slash {
            bx.glyphs.push((g, num_w, -size * self.metrics.ascent));
        }
        bx.absorb(den, den_x, shift);
        bx
    }

    /// `menclose` の囲みと打ち消しの線。
    fn enclose(&mut self, notations: &[String], inner: MathBox, cx: &Context) -> MathBox {
        let size = cx.size;
        let thick = (size * self.metrics.rule).max(1.0);
        let pad = size * 0.15 + thick;
        let has = |name: &str| notations.iter().any(|n| n == name);
        let mut bx = MathBox {
            width: inner.width + pad * 2.0,
            ascent: inner.ascent + pad,
            descent: inner.descent + pad,
            ..MathBox::empty()
        };
        let (w, top, bottom) = (bx.width, -bx.ascent, bx.descent);
        bx.absorb(inner, pad, 0.0);
        let color = cx.color;
        let boxed = has("box") || has("roundedbox");
        if boxed || has("top") || has("actuarial") || has("longdiv") || has("radical") {
            bx.rule(0.0, top, w, thick, color);
        }
        if boxed || has("bottom") || has("madruwb") || has("phasorangle") {
            bx.rule(0.0, bottom - thick, w, thick, color);
        }
        if boxed || has("left") || has("longdiv") {
            bx.rule(0.0, top, thick, bottom - top, color);
        }
        if boxed || has("right") || has("actuarial") || has("madruwb") {
            bx.rule(w - thick, top, thick, bottom - top, color);
        }
        if has("radical") {
            self.spent |= !bx.line(
                (0.0, (top + bottom) / 2.0),
                (pad / 2.0, bottom),
                thick,
                color,
                &mut self.dots,
            );
            self.spent |= !bx.line(
                (pad / 2.0, bottom),
                (pad, top),
                thick,
                color,
                &mut self.dots,
            );
        }
        if has("horizontalstrike") {
            bx.rule(0.0, (top + bottom - thick) / 2.0, w, thick, color);
        }
        if has("verticalstrike") {
            bx.rule((w - thick) / 2.0, top, thick, bottom - top, color);
        }
        if has("updiagonalstrike") {
            self.spent |= !bx.line((0.0, bottom), (w, top), thick, color, &mut self.dots);
        }
        if has("downdiagonalstrike") {
            self.spent |= !bx.line((0.0, top), (w, bottom), thick, color, &mut self.dots);
        }
        if has("phasorangle") {
            self.spent |= !bx.line((0.0, bottom), (pad, top), thick, color, &mut self.dots);
        }
        if has("circle") {
            // 中身を囲む楕円。
            let (rx, ry) = (w / 2.0, (bottom - top) / 2.0);
            let (center_x, center_y) = (rx, top + ry);
            // 点が足りなければ、下の辺の矩形 1 つにする。
            let dots = if self.dots >= consts::MAX_DOTS {
                self.dots -= consts::MAX_DOTS;
                consts::MAX_DOTS
            } else {
                bx.rule(0.0, bottom - thick, w, thick, color);
                self.spent = true;
                0
            };
            for i in 0..dots {
                let angle = i as f32 / dots as f32 * std::f32::consts::TAU;
                let (sin, cos) = sin_cos(angle);
                bx.rule(
                    center_x + rx * cos - thick / 2.0,
                    center_y + ry * sin - thick / 2.0,
                    thick,
                    thick,
                    color,
                );
            }
        }
        bx
    }

    /// Stretchy fences: brackets around a tall row (matrix,
    /// fraction) are assembled from top/extension/middle/bottom
    /// pieces (⎛⎜⎝ etc.) stacked to the row height — the OpenType
    /// MATH glyph-assembly approach, without needing a MATH table
    /// in the font. Fences without pieces fall back to a scaled
    /// glyph.
    /// `track` が真で字形の数が変わりうるときは、前の番号（末尾の次を含む）ごとの新しい番号を
    /// [`BreakScratch::moved`] に入れて真を返す。
    fn stretch(
        &mut self,
        bx: &mut MathBox,
        fences: &[(usize, Stretch)],
        cx: &Context,
        track: bool,
    ) -> bool {
        let size = cx.size;
        if fences.is_empty() {
            return false;
        }
        let mut moved = Vec::new();
        if track {
            std::mem::swap(&mut moved, &mut self.shaper.break_scratch.moved);
            moved.clear();
        }
        // 伸ばす先の寸法は、伸ばす前の中身から決める。
        let (content_ascent, content_descent) = (bx.ascent, bx.descent);
        let axis = size * self.metrics.axis;
        fn pieces(ch: char) -> Option<(char, char, Option<char>, char)> {
            // (top, extension, middle, bottom)
            Some(match ch {
                '(' => ('\u{239b}', '\u{239c}', None, '\u{239d}'),
                ')' => ('\u{239e}', '\u{239f}', None, '\u{23a0}'),
                '[' => ('\u{23a1}', '\u{23a2}', None, '\u{23a3}'),
                ']' => ('\u{23a4}', '\u{23a5}', None, '\u{23a6}'),
                '{' => ('\u{23a7}', '\u{23aa}', Some('\u{23a8}'), '\u{23a9}'),
                '}' => ('\u{23ab}', '\u{23aa}', Some('\u{23ac}'), '\u{23ad}'),
                '|' => ('\u{2502}', '\u{2502}', None, '\u{2502}'),
                _ => return None,
            })
        }
        let mut assembled: Vec<(Glyph, f32, f32)> = Vec::new();
        // 版で幅が変わった分。その右端より右のものをずらす。
        let mut shifts: Vec<(f32, f32)> = Vec::new();
        // `fences` は字形の番号の昇順。
        let mut next = fences.iter().peekable();
        // 何番目の伸ばす字か。括弧は開きと閉じの順に並ぶので、2 つずつを対として扱う。行の伸ばす字が
        // 4 つまでなら、`|` をはさむ括弧のように全部を 1 組にする。
        let mut fence = 0usize;
        let group = if fences.len() <= 4 { fences.len() } else { 2 };
        // 組の一部だけが伸びないように、残りが組の数の分に満たなければ部品を使わせない。その間、
        // 残りは `aside` に預かる。1 度預けたら、この行の終わりまで預ける（残りは増えない）。
        let (mut hold, mut aside) = (false, 0usize);
        for (index, (g, x, y)) in bx.glyphs.drain(..).enumerate() {
            self.pieces += std::mem::take(&mut aside);
            if track {
                moved.push(assembled.len());
            }
            let Some(&(_, stretch)) = next.next_if(|(i, _)| *i == index) else {
                assembled.push((g, x, y));
                continue;
            };
            if !hold && group > 1 && fence.is_multiple_of(group) {
                hold = self.pieces < group * super::math_table::MAX_PARTS;
            }
            fence += 1;
            if hold {
                aside = std::mem::take(&mut self.pieces);
            }
            let (mut ascent, mut descent) = (content_ascent, content_descent);
            if stretch.symmetric {
                let half = (ascent - axis).max(descent + axis);
                (ascent, descent) = (half + axis, half - axis);
            }
            // `minsize`・`maxsize` の割合は、伸ばす前の大きさに掛ける。
            let natural = size;
            let least = stretch.minsize.map_or(natural, |l| l.px(size, natural));
            let most = stretch
                .maxsize
                .map_or(f32::INFINITY, |l| l.px(size, natural));
            let height = (ascent + descent).min(most).max(least);
            if height <= size * 1.25 {
                assembled.push((g, x, y));
                continue;
            }
            let cut = (ascent + descent - height) / 2.0;
            (ascent, descent) = (ascent - cut, descent - cut);
            bx.ascent = bx.ascent.max(ascent);
            bx.descent = bx.descent.max(descent);
            if let Some(grown) = self.tall(&g, height) {
                let top = -ascent + (height - grown.height) / 2.0;
                let wider = grown.advance - g.advance;
                if wider != 0.0 {
                    shifts.push((x + g.advance, wider));
                }
                bx.ascent = bx.ascent.max(-top);
                bx.descent = bx.descent.max(top + grown.height);
                assembled.extend(grown.glyphs.into_iter().map(|(g, y)| (g, x, top + y)));
                continue;
            }
            let Some((top, ext, mid, bottom)) = pieces(g.ch) else {
                let mut scaled = g.clone();
                let factor = (height / size).min(3.5);
                scaled.scale(factor);
                assembled.push((scaled, x, -ascent + (height - size * factor * 0.8) / 2.0));
                continue;
            };
            let count = ((height / (size * 0.85)).ceil() as usize).clamp(2, 24);
            // 部品の字を持つ字で残りが足りなければ、伸ばさない字を置く。
            if count > self.pieces {
                self.spent = true;
                assembled.push((g, x, y));
                continue;
            }
            let step = height / count as f32;
            // 部品は 4 種類なので、括弧 1 つにつき 1 度ずつ整形する。
            let mut piece_style = self.style.clone();
            std::sync::Arc::make_mut(&mut piece_style.shape).emphasis = false;
            piece_style.paint.color = g.color;
            let shaped: Vec<Option<Glyph>> = [Some(top), Some(ext), mid, Some(bottom)]
                .iter()
                .map(|ch| {
                    let ch = (*ch)?;
                    self.shaper
                        .shape(&ch.to_string(), size, false, &piece_style, 0)
                        .into_iter()
                        .next()
                        .filter(|pg| pg.glyph_id != 0)
                })
                .collect();
            for i in 0..count {
                let which = if i == 0 {
                    0
                } else if i == count - 1 {
                    3
                } else if i == count / 2 && mid.is_some() {
                    2
                } else {
                    1
                };
                let Some(piece) = &shaped[which] else {
                    // Font lacks the piece: scaled original glyph, once.
                    if i == 0 {
                        let mut scaled = g.clone();
                        let factor = (height / size).min(3.5);
                        scaled.scale(factor);
                        assembled.push((scaled, x, -ascent + (height - size * factor * 0.8) / 2.0));
                    }
                    break;
                };
                let mut pg = piece.clone();
                // 部品は括弧 1 字の続き。位置は後でまとまりにそろえる。
                pg.marks.set_annotation(g.marks.annotation());
                pg.char_offset = g.char_offset;
                pg.char_len = g.char_len;
                assembled.push((pg, x, -ascent + step * i as f32));
                self.pieces -= 1;
            }
        }
        self.pieces += aside;
        if track {
            moved.push(assembled.len());
            self.shaper.break_scratch.moved = moved;
        }
        bx.glyphs = assembled;
        if !shifts.is_empty() {
            let shifts = Shifts::new(shifts);
            let moved_x = |x: f32| x + shifts.at(x);
            for (_, x, _) in &mut bx.glyphs {
                *x = moved_x(*x);
            }
            for r in &mut bx.rects {
                r.x = moved_x(r.x);
            }
            if track {
                for found in &mut self.shaper.break_scratch.found {
                    found.x = moved_x(found.x);
                }
                for slot in &mut self.shaper.break_scratch.slots {
                    slot.before = moved_x(slot.before);
                    slot.after = moved_x(slot.after);
                }
            }
            bx.width = moved_x(bx.width).max(0.0);
        }
        track
    }
}

/// 版で幅が変わった所と、その右を動かす量。どの位置の量も、括弧の数に比例しない手間で引く。
struct Shifts(
    // (位置, そこまでの量の和)。位置の順。
    Vec<(f32, f32)>,
);

impl Shifts {
    fn new(mut shifts: Vec<(f32, f32)>) -> Self {
        shifts.retain(|(from, _)| !from.is_nan());
        shifts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut sum = 0.0;
        for (_, by) in &mut shifts {
            sum += *by;
            *by = sum;
        }
        Self(shifts)
    }

    /// `x` にある字形を動かす量。`x` 以下（誤差を含む）の位置の量の和。
    fn at(&self, x: f32) -> f32 {
        let below = self.0.partition_point(|(from, _)| x >= from - 0.01);
        below.checked_sub(1).map_or(0.0, |i| self.0[i].1)
    }
}

/// 伸ばす演算子の指定。
#[derive(Debug, Clone, Copy)]
struct Stretch {
    symmetric: bool,
    minsize: Option<Length>,
    maxsize: Option<Length>,
}

/// 行の直接の子が、高さに合わせて伸びる演算子なら、その指定。
fn stretch_of(node: &MathNode) -> Option<Stretch> {
    match node {
        MathNode::Token {
            text, op: Some(op), ..
        } => {
            let found = op.properties(text);
            let mut chars = text.chars();
            let block = matches!(
                (chars.next(), chars.next()),
                (Some(c), None) if !math_dict::inline_axis(c)
            );
            (found.stretchy && block).then_some(Stretch {
                symmetric: found.symmetric,
                minsize: op.minsize,
                maxsize: op.maxsize,
            })
        }
        MathNode::Styled { child, .. } => stretch_of(child),
        _ => None,
    }
}

/// 基の幅に合わせて横に伸びる演算子 1 字の添え物なら真。
fn stretches_across(node: &MathNode) -> bool {
    match node {
        MathNode::Token {
            text, op: Some(op), ..
        } => {
            let mut chars = text.chars();
            matches!(
                (chars.next(), chars.next()),
                (Some(c), None) if math_dict::inline_axis(c)
            ) && op.properties(text).stretchy
        }
        MathNode::Styled { child, .. } => stretches_across(child),
        _ => false,
    }
}

/// 中身が演算子 1 つと空白の類いだけの行なら、その子の番号。
fn embellished(children: &[MathNode]) -> Option<usize> {
    let mut found = children
        .iter()
        .enumerate()
        .filter(|(_, c)| !is_space_like(c));
    match (found.next(), found.next()) {
        (Some((i, child)), None) if core_op(child).is_some() => Some(i),
        _ => None,
    }
}

fn is_space_like(node: &MathNode) -> bool {
    match node {
        MathNode::Empty | MathNode::Space { .. } => true,
        MathNode::Token { space_like, .. } => *space_like,
        MathNode::Row(children) => children.iter().all(is_space_like),
        MathNode::Styled { child, .. }
        | MathNode::Padded { child, .. }
        | MathNode::Phantom(child) => is_space_like(child),
        _ => false,
    }
}

/// 演算子を芯に持つ中身の、次に内側の子の番号を含めた辿り方。
fn core_child(node: &MathNode) -> Option<&MathNode> {
    match node {
        MathNode::Row(children) => embellished(children).map(|i| &children[i]),
        MathNode::Styled { child, .. }
        | MathNode::Padded { child, .. }
        | MathNode::Phantom(child) => Some(child),
        MathNode::Frac { num: base, .. }
        | MathNode::Sup(base, _)
        | MathNode::Sub(base, _)
        | MathNode::SubSup(base, _, _)
        | MathNode::UnderOver { base, .. }
        | MathNode::Multi { base, .. } => Some(base),
        _ => None,
    }
}

/// 芯の演算子の字と指定。添字や分数の付いた演算子は、基（分子）の演算子を返す。
fn core_op(node: &MathNode) -> Option<(&str, &Op)> {
    match node {
        MathNode::Token {
            text, op: Some(op), ..
        } => Some((text.trim(), op)),
        _ => core_child(node).and_then(core_op),
    }
}

/// 芯の演算子の形を、置き場所の形にする。
fn set_form(node: &mut MathNode, form: Form) {
    match node {
        MathNode::Token { op: Some(op), .. } => op.form = form,
        MathNode::Row(children) => {
            if let Some(i) = embellished(children) {
                set_form(&mut children[i], form);
            }
        }
        MathNode::Styled { child, .. }
        | MathNode::Padded { child, .. }
        | MathNode::Phantom(child) => set_form(child, form),
        MathNode::Frac { num: base, .. }
        | MathNode::Sup(base, _)
        | MathNode::Sub(base, _)
        | MathNode::SubSup(base, _, _)
        | MathNode::UnderOver { base, .. }
        | MathNode::Multi { base, .. } => set_form(base, form),
        _ => {}
    }
}

/// `form` 属性の無い `mo` の形を、行の中の位置から決める。内側を先に決め、
/// 外の位置で決め直す。
fn assign_forms(node: &mut MathNode) {
    let postfix = |node: &mut MathNode| {
        assign_forms(node);
        set_form(node, Form::Postfix);
    };
    match node {
        MathNode::Row(children) => {
            children.iter_mut().for_each(assign_forms);
            let placed: Vec<usize> = (0..children.len())
                .filter(|&i| !is_space_like(&children[i]))
                .collect();
            if placed.len() > 1 {
                for (n, &i) in placed.iter().enumerate() {
                    let form = if n == 0 {
                        Form::Prefix
                    } else if n + 1 == placed.len() {
                        Form::Postfix
                    } else {
                        Form::Infix
                    };
                    set_form(&mut children[i], form);
                }
            }
        }
        MathNode::Styled { child, .. }
        | MathNode::Padded { child, .. }
        | MathNode::Phantom(child)
        | MathNode::Enclose { child, .. }
        | MathNode::Sqrt(child, _) => assign_forms(child),
        MathNode::Frac { num, den, .. } => {
            assign_forms(num);
            assign_forms(den);
        }
        MathNode::Root(base, index, _) => {
            assign_forms(base);
            assign_forms(index);
        }
        MathNode::Sup(base, script) | MathNode::Sub(base, script) => {
            assign_forms(base);
            postfix(script);
        }
        MathNode::SubSup(base, sub, sup) => {
            assign_forms(base);
            postfix(sub);
            postfix(sup);
        }
        MathNode::UnderOver {
            base, under, over, ..
        } => {
            assign_forms(base);
            under.iter_mut().chain(over).for_each(|s| postfix(s));
        }
        MathNode::Multi { base, post, pre } => {
            assign_forms(base);
            for (sub, sup) in post.iter_mut().chain(pre) {
                postfix(sub);
                postfix(sup);
            }
        }
        MathNode::Table { rows, .. } => rows
            .iter_mut()
            .flat_map(|row| &mut row.cells)
            .for_each(|cell| assign_forms(&mut cell.node)),
        MathNode::Stack(stack) => stack.nodes_mut().for_each(assign_forms),
        MathNode::Token { .. } | MathNode::Space { .. } | MathNode::Empty => {}
    }
}

/// 楕円の点の向き。結果が数学の実装（OS）に依らないよう、多項式で求める。
fn sin_cos(angle: f32) -> (f32, f32) {
    fn sin(mut x: f32) -> f32 {
        use std::f32::consts::{PI, TAU};
        x %= TAU;
        if x > PI {
            x -= TAU;
        }
        if x > PI / 2.0 {
            x = PI - x;
        } else if x < -PI / 2.0 {
            x = -PI - x;
        }
        let x2 = x * x;
        x * (1.0 - x2 / 6.0 * (1.0 - x2 / 20.0 * (1.0 - x2 / 42.0 * (1.0 - x2 / 72.0))))
    }
    (sin(angle), sin(angle + std::f32::consts::FRAC_PI_2))
}

/// Typeset a `<math>` element into an item. Falls back to the
/// flattened text when the markup yields no glyphs.
pub(super) fn math_item(
    markup: &str,
    size: f32,
    vertical: bool,
    // (行の長さ, 行を重ねる向きのページの本文の長さ)
    (max_length, max_block): (f32, f32),
    shaper: &mut Shaper,
    // (本文の指定, `mathcolor` などの色に掛ける濃さ)
    (style, paint): (&RunStyle, f32),
    // (式の本文が章で始まる字の番号, 章の本文の数え方)
    (base_offset, before): (usize, &PlainBefore),
) -> Option<Item> {
    let root = parse_math_elems(markup)?;
    if stack::too_large(&root) {
        // 全体を本文の字にする。
        shaper.shape_spent = true;
        return None;
    }
    let mut node = math_node(&root);
    assign_forms(&mut node);
    let dots = shaper.math_dots.min(consts::MAX_FORMULA_DOTS);
    let pieces = shaper.math_pieces.min(consts::MAX_FORMULA_PIECES);
    shaper.break_scratch.slots.clear();
    shaper.break_scratch.found.clear();
    let font = shaper.math_font(&style.shape);
    let metrics = font.as_ref().map_or(MathMetrics::FIXED, |f| f.1);
    let mut typesetter = Typesetter {
        dots,
        pieces,
        spent: false,
        truncated: false,
        shapes: Default::default(),
        choices: HashMap::new(),
        shaper,
        style,
        offset: base_offset,
        body: BodyText::new(
            markup,
            u32::try_from(base_offset).unwrap_or(u32::MAX),
            before,
        ),
        resized: false,
        metrics,
        math_family: font.map(|f| f.0),
        text_font: false,
        missing: None,
        collect: false,
        breaking: Breaking::read(&root, size, max_length),
        nest: 0,
        relation: None,
    };
    let cx = Context {
        size,
        base: size,
        color: style.paint.color,
        paint,
        variant: None,
        display: false,
        script_level: 0,
    };
    typesetter.collect = true;
    let mut bx = typesetter.layout(&node, &cx);
    // 式全体が演算子 1 つなら、空きはここで足す。
    if let MathNode::Row(children) = &node {
        if let (Some(_), Some((text, op))) = (embellished(children), core_op(&node)) {
            let (lspace, rspace) = op.spaces(text, size);
            bx.shift(lspace, 0.0);
            bx.width = (bx.width + lspace + rspace).max(0.0);
        }
    }
    // 組んだ部品は同じ位置の字形が続くので、本文をなめるのは最初の 1 つだけにする。
    let mut covered: Option<((u32, u16), u16)> = None;
    for (glyph, x, _) in &mut bx.glyphs {
        *x = x.max(-size);
        let key = (glyph.char_offset, glyph.char_len);
        match covered {
            Some((last, len)) if last == key && !glyph.marks.annotation() => glyph.char_len = len,
            _ => {
                typesetter.body.cover(glyph);
                if !glyph.marks.annotation() {
                    covered = Some((key, glyph.char_len));
                }
            }
        }
    }
    for rect in &mut bx.rects {
        rect.x = rect.x.max(-size);
    }
    // 式の中の座標は字の基線にそろえて組んである。行は式の基線を字の枠の下端の 0.2em 上に置き、
    // 本文の字の基線はその 0.08em 下にあるので、式の全体をその分だけ下げる。
    bx.shift_down(size * (BASELINE_RATIO - LINE_ASCENT));
    let resized = typesetter.resized;
    let truncated = typesetter.truncated;
    let used = dots - typesetter.dots;
    typesetter.shaper.math_dots -= used;
    typesetter.shaper.math_pieces -= pieces - typesetter.pieces;
    typesetter.shaper.shape_spent |= typesetter.spent;
    if truncated || bx.width <= 0.0 {
        return None;
    }
    // A formula too wide for a vertical column is set sideways
    // (rotated), like a long Latin run, instead of shrinking to
    // the column width. A formula longer than the line is shrunk
    // uniformly to fit it, upright or sideways.
    let sideways = vertical && bx.width > size * 1.7;
    let upright = vertical && !sideways;
    let tall = bx.ascent + bx.descent;
    // 行に沿う長さと、行を重ねる向きの長さ。立てて置く式は、高さが行に沿う。
    let (along, across) = if upright {
        (tall, bx.width)
    } else {
        (bx.width, tall)
    };
    let mut breaks = if upright {
        typesetter.shaper.break_scratch.found.clear();
        Vec::new()
    } else {
        let found = &mut typesetter.shaper.break_scratch.found;
        typesetter
            .breaking
            .collect(found, typesetter.relation, bx.width, bx.glyphs.len())
    };
    #[cfg(test)]
    if NO_BREAKS.with(std::cell::Cell::get) {
        breaks.clear();
    }
    #[cfg(test)]
    if FORCE_BREAKS.with(std::cell::Cell::get) {
        breaks = test_breaks(&bx.glyphs, &bx.rects, upright);
    }
    // 分けられる式の行の長さは、行に分けるときに区切りごとに合わせる。
    let mut scale = 1.0f32;
    if along > max_length && max_length > 0.0 && breaks.is_empty() {
        scale = max_length / along;
    }
    // 行を重ねる向きの寸法も、ページの本文の長さに収める。
    if across > max_block && max_block > 0.0 {
        scale = scale.min(max_block / across);
    }
    // 下限より小さく縮める式は読めないので、本文の字にする。
    if scale < consts::MIN_SIZE {
        return None;
    }
    if scale < 1.0 {
        bx.scale(scale);
        for b in &mut breaks {
            b.x *= scale;
            b.indent *= scale;
        }
    }
    let height = bx.ascent + bx.descent;
    let (advance, cross) = if sideways {
        (bx.width, height)
    } else if vertical {
        (height, bx.width)
    } else {
        (bx.width, height)
    };
    // ベースラインは、大きさを変えた式では式の字の大きさから、ほかは今までどおり最初の字から決める。
    let baseline_size = match bx.glyphs.first() {
        Some((g, ..)) if !resized => g.font_size,
        _ => size,
    };
    let breaks = if breaks.is_empty() {
        breaks
    } else {
        checked_breaks(
            breaks,
            bx.glyphs.iter().map(|(g, x, _)| (*x, x + g.advance)),
            bx.rects.iter().map(|r| (r.x, r.x + r.w)),
            bx.width,
            size * scale,
            &mut typesetter.shaper.break_scratch,
        )
    };
    typesetter.shaper.break_scratch.trim();
    // 本文の字を持たせた区切りがある式は、同じ字が 2 つのページに出ないように、ページを分けない。
    let whole_page = typesetter.body.fill_empty_segments(&mut bx.glyphs, &breaks);
    #[cfg(test)]
    let whole_page = whole_page || WHOLE_PAGE.with(std::cell::Cell::get);
    Some(Item::Math {
        glyphs: bx.glyphs,
        baseline_size,
        extra: Box::new(MathExtra {
            rects: bx.rects,
            scale,
            fallback: Vec::new(),
            breaks,
            split: false,
            display: typesetter.breaking.block,
            measure: 0.0,
            lift: 0.0,
            continues: false,
            described: false,
            whole_page,
            unshrunk: None,
        }),
        width: bx.width,
        ascent: bx.ascent,
        height,
        advance,
        cross,
        sideways,
    })
}

/// 分ける候補が、式の中の所を前から順に指しているか。順か範囲が 1 つでも外れていれば、すべて
/// 捨てる。字形か矩形を左右に分けない候補（拡大した括弧がはみ出す所など）は、それだけを落とす。候補が多すぎるときは、種類の強いものから上限の数だけ残す。
fn checked_breaks(
    mut breaks: Vec<super::MathBreak>,
    // 字形と矩形の、左端と右端。
    glyphs: impl DoubleEndedIterator<Item = (f32, f32)> + ExactSizeIterator + Clone,
    rects: impl DoubleEndedIterator<Item = (f32, f32)> + ExactSizeIterator + Clone,
    width: f32,
    size: f32,
    scratch: &mut BreakScratch,
) -> Vec<super::MathBreak> {
    if breaks.is_empty() {
        return breaks;
    }
    // 丸めの誤差を許す幅。
    const SLACK: f32 = 0.5;
    let (glyph_count, rect_count) = (glyphs.len(), rects.len());
    scratch.glyphs.fill(glyphs);
    scratch.rects.fill(rects);
    let (glyph_sides, rect_sides) = (&scratch.glyphs, &scratch.rects);
    let mut last = (0.0f32, 0usize, 0usize);
    let good = breaks.iter().all(|b| {
        let next = b.x > last.0 && b.glyphs >= last.1 && b.rects >= last.2;
        let inside = b.x < width && b.glyphs <= glyph_count && b.rects <= rect_count;
        let indent = b.indent >= 0.0 && b.indent <= size * consts::MAX_INDENT;
        last = (b.x, b.glyphs, b.rects);
        next && inside && indent
    });
    if !good {
        return Vec::new();
    }
    breaks.retain(|b| {
        glyph_sides.splits(b.glyphs, b.x, SLACK) && rect_sides.splits(b.rects, b.x, SLACK)
    });
    if breaks.len() > consts::MAX_BREAKS {
        // 種類の強いものから残す。入りきらない種類は、左に寄せず、式の全体に間を空けて残す。
        breaks.sort_by_key(|b| b.kind);
        let mut kept: Vec<super::MathBreak> = Vec::with_capacity(consts::MAX_BREAKS);
        for group in breaks.chunk_by(|a, b| a.kind == b.kind) {
            let room = consts::MAX_BREAKS - kept.len();
            if group.len() <= room {
                kept.extend_from_slice(group);
            } else {
                kept.extend((0..room).map(|i| group[(2 * i + 1) * group.len() / (2 * room)]));
                break;
            }
        }
        kept.sort_by(|a, b| a.x.total_cmp(&b.x));
        breaks = kept;
    }
    breaks
}

/// 番号で前後に分けたときの、前の組の右端と後ろの組の左端。
#[derive(Default)]
struct Sides {
    /// `right[n]` は前の `n` 個の右端。
    right: Vec<f32>,
    /// `left[n]` は `n` 番目より後ろの左端。
    left: Vec<f32>,
}

impl Sides {
    fn fill(
        &mut self,
        spans: impl DoubleEndedIterator<Item = (f32, f32)> + ExactSizeIterator + Clone,
    ) {
        let n = spans.len();
        self.right.clear();
        self.right.reserve(n + 1);
        let mut end = f32::NEG_INFINITY;
        self.right.push(end);
        for (_, right) in spans.clone() {
            end = end.max(right);
            self.right.push(end);
        }
        self.left.clear();
        self.left.resize(n + 1, f32::INFINITY);
        for (i, (start, _)) in spans.enumerate().rev() {
            self.left[i] = self.left[i + 1].min(start);
        }
    }

    fn splits(&self, n: usize, x: f32, slack: f32) -> bool {
        self.right[n] <= x + slack && self.left[n] >= x - slack
    }
}

#[cfg(test)]
thread_local! {
    /// 立てると、試験の間の式は、行を分けてもページを分けない。
    pub(crate) static WHOLE_PAGE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// 立てると、試験の間、`=`・`+`・`,` の後ろに分ける候補を作る（`;` は必ず分ける）。
    pub(crate) static FORCE_BREAKS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// 立てると、試験の間の式は、分ける候補を持たない。
    pub(crate) static NO_BREAKS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
fn test_breaks(
    glyphs: &[(Glyph, f32, f32)],
    rects: &[MathRect],
    upright: bool,
) -> Vec<super::MathBreak> {
    use super::{MathBreak, MathBreakKind};
    if !FORCE_BREAKS.with(std::cell::Cell::get) || upright {
        return Vec::new();
    }
    let mut breaks = Vec::new();
    for (i, pair) in glyphs.windows(2).enumerate() {
        let kind = match pair[0].0.ch {
            '=' => MathBreakKind::Relation,
            '+' => MathBreakKind::Binary,
            ',' => MathBreakKind::Separator,
            ';' => MathBreakKind::Forced,
            _ => continue,
        };
        let x = pair[1].1;
        breaks.push(MathBreak {
            x,
            glyphs: i + 1,
            rects: rects.iter().filter(|r| r.x + r.w <= x + 0.5).count(),
            kind,
            rank: MathBreak::NORMAL,
            indent: 0.0,
        });
    }
    breaks
}

#[cfg(test)]
mod break_tests {
    use super::super::{MathBreak, MathBreakKind};
    use super::BreakScratch;
    use super::{checked_breaks, consts};

    fn at(x: f32, glyphs: usize, rects: usize, indent: f32) -> MathBreak {
        MathBreak {
            x,
            glyphs,
            rects,
            kind: MathBreakKind::Binary,
            rank: MathBreak::NORMAL,
            indent,
        }
    }

    /// 字形 4 個（幅 8、10 ずつ）と矩形 2 個（3 個目の字の下）の、幅 100 の式。
    fn kept(breaks: &[MathBreak]) -> usize {
        let glyphs: Vec<(f32, f32)> = (0..4)
            .map(|i| i as f32 * 10.0)
            .map(|x| (x, x + 8.0))
            .collect();
        let rects = [(20.0, 24.0), (24.0, 28.0)];
        checked_breaks(
            breaks.to_vec(),
            glyphs.iter().copied(),
            rects.iter().copied(),
            100.0,
            16.0,
            &mut BreakScratch::default(),
        )
        .len()
    }

    #[test]
    fn breaks_out_of_order_or_outside_the_formula_are_all_dropped() {
        assert_eq!(kept(&[at(10.0, 1, 0, 0.0), at(30.0, 3, 2, 5.0)]), 2);
        for bad in [
            [at(30.0, 3, 2, 0.0), at(10.0, 4, 2, 0.0)],
            [at(10.0, 3, 0, 0.0), at(30.0, 2, 2, 0.0)],
            [at(10.0, 1, 2, 0.0), at(30.0, 3, 1, 0.0)],
            [at(10.0, 1, 0, 0.0), at(100.0, 4, 2, 0.0)],
            [at(10.0, 1, 0, 0.0), at(30.0, 5, 2, 0.0)],
            [at(10.0, 1, 0, 0.0), at(30.0, 3, 3, 0.0)],
            [at(10.0, 1, 0, 0.0), at(30.0, 3, 2, -1.0)],
            [at(10.0, 1, 0, 0.0), at(f32::NAN, 3, 2, 0.0)],
            [
                at(10.0, 1, 0, 0.0),
                at(30.0, 3, 2, 16.0 * consts::MAX_INDENT + 1.0),
            ],
        ] {
            assert_eq!(kept(&bad), 0, "{:?}", bad);
        }
    }

    /// 番号では分けても、字形や矩形の位置が左右に分かれない候補は使わない。
    #[test]
    fn a_break_that_does_not_split_glyphs_and_rectangles_by_position_is_dropped() {
        // 前の組の右端（18）より左に `x` がある。
        assert_eq!(kept(&[at(15.0, 2, 0, 0.0)]), 0);
        // 後ろの組の左端（30）より右に `x` がある。
        assert_eq!(kept(&[at(35.0, 3, 2, 0.0)]), 0);
        // 矩形（20 から 28）の途中。
        assert_eq!(kept(&[at(26.0, 3, 1, 0.0)]), 0);
    }

    #[test]
    fn a_formula_keeps_the_strongest_breaks_up_to_the_limit() {
        let glyphs: Vec<(f32, f32)> = (0..200)
            .map(|i| i as f32 * 10.0)
            .map(|x| (x, x + 8.0))
            .collect();
        let breaks: Vec<MathBreak> = (1..200)
            .map(|i| MathBreak {
                kind: if i % 50 == 0 {
                    MathBreakKind::Relation
                } else {
                    MathBreakKind::Binary
                },
                ..at(i as f32 * 10.0, i, 0, 0.0)
            })
            .collect();
        let kept = checked_breaks(
            breaks,
            glyphs.iter().copied(),
            [(0.0f32, 0.0f32); 0].into_iter(),
            2000.0,
            16.0,
            &mut BreakScratch::default(),
        );
        assert_eq!(kept.len(), consts::MAX_BREAKS);
        assert!(kept.windows(2).all(|p| p[0].x < p[1].x));
        let relations = kept
            .iter()
            .filter(|b| b.kind == MathBreakKind::Relation)
            .count();
        assert_eq!(relations, 3);
        // 残す候補は式の全体に散らす。区切りの無い長い区間を残さない。
        let mut ends = vec![0.0];
        ends.extend(kept.iter().map(|b| b.x));
        ends.push(2000.0);
        let longest = ends.windows(2).map(|p| p[1] - p[0]).fold(0.0, f32::max);
        assert!(longest <= 60.0, "{longest}");
    }
}

#[cfg(test)]
mod reading_tests {
    use super::*;

    /// 式の組版の読みも、本文と同じ区切り方で読む。
    #[test]
    fn attribute_values_cdata_and_a_lone_less_than_are_read_as_in_the_body() {
        let root = parse_math_elems(
            "<math><mi title=\"a>b\">x</mi><mo><![CDATA[<]]></mo><mn>1<2</mn></math>",
        )
        .expect("a math tree");
        let texts: Vec<&str> = root.children.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["x", "<", "1<2"]);
    }

    #[test]
    fn mathvariant_maps_to_the_math_alphanumeric_code_points() {
        let map = |v: Variant, text: &str| text.chars().map(|c| v.map(c)).collect::<String>();
        // 区画の抜けは、Unicode が先に置いた字に移す。
        assert_eq!(map(Variant::Italic, "xh"), "\u{1d465}\u{210e}");
        assert_eq!(map(Variant::Script, "BLg"), "\u{212c}\u{2112}\u{210a}");
        assert_eq!(map(Variant::Fraktur, "CA"), "\u{212d}\u{1d504}");
        assert_eq!(map(Variant::DoubleStruck, "R1"), "\u{211d}\u{1d7d9}");
        assert_eq!(map(Variant::Bold, "\u{3b1}\u{3a9}"), "\u{1d6c2}\u{1d6c0}");
        // その書体に無い字と、ラテン文字・数字・ギリシャ文字でない字はそのまま。
        assert_eq!(map(Variant::Italic, "1+あ"), "1+あ");
    }

    #[test]
    fn lengths_read_units_and_named_spaces() {
        assert_eq!(Length::parse("2em"), Some(Length::Em(2.0)));
        assert_eq!(Length::parse("50%"), Some(Length::Ratio(0.5)));
        assert_eq!(
            Length::parse("negativethinmathspace"),
            Some(Length::Em(-3.0 / 18.0))
        );
        assert_eq!(Length::parse("wide"), None);
    }

    /// 位置の順の累積の和は、位置を 1 つずつ比べて足した量と同じ。
    #[test]
    fn shifts_add_up_the_same_amount_as_adding_them_one_by_one() {
        let shifts = vec![
            (40.0, 2.0),
            (10.0, 1.5),
            (40.0, -0.5),
            (25.0, 0.25),
            (5.0, 3.0),
        ];
        let sorted = Shifts::new(shifts.clone());
        for x in [-1.0, 0.0, 4.98, 4.995, 5.0, 10.0, 24.99, 25.0, 40.0, 41.0] {
            let one_by_one: f32 = shifts
                .iter()
                .filter(|(from, _)| x >= from - 0.01)
                .map(|(_, by)| by)
                .sum();
            assert!((sorted.at(x) - one_by_one).abs() < 1e-4, "{x}");
        }
    }
}
