//! 式を組む寸法。数学用の字体が持つ OpenType MATH 表から取り、表の無い字体では固定の比を使う。

use read_fonts::tables::math::{MathKern, MathKernCorner, StretchAxis};
use read_fonts::types::{GlyphId, Tag};
use read_fonts::{FontRef, TableProvider};

/// 式を組む寸法の比（字の大きさに対する）。
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct MathMetrics {
    /// 上下の添字の字の大きさ。
    pub(super) script_scale: f32,
    /// 分数の分子と分母の字の大きさ。
    pub(super) fraction_scale: f32,
    /// 冪根の指数の字の大きさ。
    pub(super) index_scale: f32,
    /// 大きな演算子（∑ など）の字の大きさ。
    pub(super) large_op_scale: f32,
    /// 字の上下の枠。
    pub(super) ascent: f32,
    pub(super) descent: f32,
    /// 分数の横線の高さと太さ。
    pub(super) axis: f32,
    pub(super) rule: f32,
    /// 上付きを上げる量と下付きを下げる量。
    pub(super) sup_raise: f32,
    pub(super) sub_lower: f32,
    /// 表を読んだときだけ使う、位置と間の決まり。固定の比では無い。
    pub(super) table: Option<TableMetrics>,
}

/// MATH 表の位置と間の定数（字の大きさに対する比）。範囲を外れた定数は、固定の比と同じ形になる値にする。
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct TableMetrics {
    /// 分子と分母の基線を軸の上下に置く量。`display` は独立した行の式。
    pub(super) num_shift: f32,
    pub(super) num_shift_display: f32,
    pub(super) den_shift: f32,
    pub(super) den_shift_display: f32,
    /// 分子と分母の墨と横線の間の最小。
    pub(super) num_gap: f32,
    pub(super) num_gap_display: f32,
    pub(super) den_gap: f32,
    pub(super) den_gap_display: f32,
    /// 根号の横線と中身の間、横線の太さと、その上の余白。
    pub(super) radical_gap: f32,
    pub(super) radical_gap_display: f32,
    pub(super) radical_rule: f32,
    pub(super) radical_extra: f32,
    /// 根号の指数の前後に足す空き（後ろは負になる）と、指数の下端を置く高さの割合。
    pub(super) kern_before: f32,
    pub(super) kern_after: f32,
    pub(super) degree_raise: f32,
    /// 上付きの墨の下端の最小、基の上端から基線を下げる量の上限。
    pub(super) sup_bottom_min: f32,
    pub(super) sup_drop_max: f32,
    /// 下付きの墨の上端の上限、基の下端から基線を下げる量の下限。
    pub(super) sub_top_max: f32,
    pub(super) sub_drop_min: f32,
    /// 上下の添字の間の最小と、間を広げるために上付きの下端を上げる上限。
    pub(super) sub_sup_gap: f32,
    pub(super) sup_bottom_max_with_sub: f32,
    pub(super) space_after_script: f32,
    /// 大きな演算子の上下の添え物の、墨の間の最小と基線の離れの最小。
    pub(super) upper_gap: f32,
    pub(super) upper_rise: f32,
    pub(super) lower_gap: f32,
    pub(super) lower_drop: f32,
    /// 独立した行の式の大きな演算子の、墨の高さの最小。
    pub(super) display_op_height: f32,
    /// アクセントの字形が、基の高さがこれまでなら基線に置いてよい高さ。
    pub(super) accent_base: f32,
}

/// MATH 表の定数の表の決まった長さ（バイト）。
const CONSTANTS_LEN: usize = 214;

impl MathMetrics {
    /// 字体の表を読まないときの組。
    pub(super) const FIXED: MathMetrics = MathMetrics {
        script_scale: 0.7,
        fraction_scale: 0.72,
        index_scale: 0.55,
        large_op_scale: 1.35,
        // 字の枠の上端は、基線の 0.88em 上（描く側と同じ）。式の中の座標は基線にそろえる。
        ascent: crate::display::BASELINE_RATIO,
        descent: 1.0 - crate::display::BASELINE_RATIO,
        axis: 0.28,
        rule: 0.045,
        sup_raise: 0.45,
        sub_lower: 0.25,
        table: None,
    };

    /// 字体の MATH 表の寸法。表が無いか読めなければ `None`。範囲を外れた値は、固定の比のままにする。
    pub(super) fn read(data: &[u8], index: u32) -> Option<MathMetrics> {
        let Face { font, units, .. } = face(data, index)?;
        // 定数の表が決まった長さに足りなければ、表なしとして扱う。足りない所は 0 に読めて、
        // 間の無い式になる。
        let table = font.table_data(Tag::new(b"MATH"))?;
        let table = table.as_bytes();
        let start = usize::from(u16::from_be_bytes([*table.get(4)?, *table.get(5)?]));
        if table.len() < start.checked_add(CONSTANTS_LEN)? {
            return None;
        }
        let constants = math(&font)?.math_constants().ok()?;
        let units = f32::from(units);
        let percent = |value: i16, fixed: f32| {
            if (30..=100).contains(&value) {
                f32::from(value) / 100.0
            } else {
                fixed
            }
        };
        let within = |value: i16, low: f32, high: f32, fixed: f32| {
            let ratio = f32::from(value) / units;
            if ratio >= low && ratio <= high {
                ratio
            } else {
                fixed
            }
        };
        // 太さと軸の高さは 0 より大きい値だけ。
        let positive = 1.0 / units;
        let fixed = MathMetrics::FIXED;
        // 位置と間（0〜2em）。外れた値は `fixed` にする。
        let length = |value: i16, fixed: f32| within(value, 0.0, 2.0, fixed);
        let kern = |value: i16| within(value, -2.0, 2.0, 0.0);
        let table = TableMetrics {
            num_shift: length(
                constants.fraction_numerator_shift_up().value().to_i16(),
                0.0,
            ),
            num_shift_display: length(
                constants
                    .fraction_numerator_display_style_shift_up()
                    .value()
                    .to_i16(),
                0.0,
            ),
            den_shift: length(
                constants.fraction_denominator_shift_down().value().to_i16(),
                0.0,
            ),
            den_shift_display: length(
                constants
                    .fraction_denominator_display_style_shift_down()
                    .value()
                    .to_i16(),
                0.0,
            ),
            num_gap: length(
                constants.fraction_numerator_gap_min().value().to_i16(),
                0.12,
            ),
            num_gap_display: length(
                constants
                    .fraction_num_display_style_gap_min()
                    .value()
                    .to_i16(),
                0.12,
            ),
            den_gap: length(
                constants.fraction_denominator_gap_min().value().to_i16(),
                0.12,
            ),
            den_gap_display: length(
                constants
                    .fraction_denom_display_style_gap_min()
                    .value()
                    .to_i16(),
                0.12,
            ),
            radical_gap: length(constants.radical_vertical_gap().value().to_i16(), 0.1),
            radical_gap_display: length(
                constants
                    .radical_display_style_vertical_gap()
                    .value()
                    .to_i16(),
                0.1,
            ),
            radical_rule: within(
                constants.radical_rule_thickness().value().to_i16(),
                positive,
                0.2,
                fixed.rule,
            ),
            radical_extra: length(constants.radical_extra_ascender().value().to_i16(), 0.0),
            kern_before: kern(constants.radical_kern_before_degree().value().to_i16()),
            kern_after: kern(constants.radical_kern_after_degree().value().to_i16()),
            degree_raise: {
                let value = constants.radical_degree_bottom_raise_percent();
                if (0..=100).contains(&value) {
                    f32::from(value) / 100.0
                } else {
                    0.6
                }
            },
            sup_bottom_min: length(constants.superscript_bottom_min().value().to_i16(), 0.0),
            sup_drop_max: length(
                constants.superscript_baseline_drop_max().value().to_i16(),
                2.0,
            ),
            sub_top_max: length(constants.subscript_top_max().value().to_i16(), 2.0),
            sub_drop_min: length(
                constants.subscript_baseline_drop_min().value().to_i16(),
                0.0,
            ),
            sub_sup_gap: length(constants.sub_superscript_gap_min().value().to_i16(), 0.0),
            sup_bottom_max_with_sub: length(
                constants
                    .superscript_bottom_max_with_subscript()
                    .value()
                    .to_i16(),
                0.0,
            ),
            space_after_script: length(constants.space_after_script().value().to_i16(), 0.0),
            upper_gap: length(constants.upper_limit_gap_min().value().to_i16(), 0.08),
            upper_rise: length(
                constants.upper_limit_baseline_rise_min().value().to_i16(),
                0.0,
            ),
            lower_gap: length(constants.lower_limit_gap_min().value().to_i16(), 0.08),
            lower_drop: length(
                constants.lower_limit_baseline_drop_min().value().to_i16(),
                0.0,
            ),
            accent_base: length(constants.accent_base_height().value().to_i16(), 0.45),
            display_op_height: {
                let ratio = f32::from(constants.display_operator_min_height().to_u16()) / units;
                if ratio <= 4.0 {
                    ratio
                } else {
                    0.0
                }
            },
        };
        Some(MathMetrics {
            table: Some(table),
            script_scale: percent(constants.script_percent_scale_down(), fixed.script_scale),
            index_scale: percent(
                constants.script_script_percent_scale_down(),
                fixed.index_scale,
            ),
            axis: within(
                constants.axis_height().value().to_i16(),
                positive,
                1.0,
                fixed.axis,
            ),
            rule: within(
                constants.fraction_rule_thickness().value().to_i16(),
                positive,
                0.2,
                fixed.rule,
            ),
            sup_raise: within(
                constants.superscript_shift_up().value().to_i16(),
                0.0,
                2.0,
                fixed.sup_raise,
            ),
            sub_lower: within(
                constants.subscript_shift_down().value().to_i16(),
                0.0,
                2.0,
                fixed.sub_lower,
            ),
            ..fixed
        })
    }
}

/// 字形の囲み。単位は字体の単位で、`units` が 1em。
pub(super) struct GlyphBox {
    pub(super) units: f32,
    pub(super) x_max: f32,
    pub(super) y_min: f32,
    pub(super) y_max: f32,
}

/// 字形の囲みを読む。TrueType の字形は、字形の頭に書いてある囲みを読み、輪郭はたどらない。
/// CFF の字形は輪郭をたどらないと分からないので、`walk_cff` が偽（本に入った字体）なら読まない。
pub(super) fn glyph_box(data: &[u8], index: u32, glyph: u16, walk_cff: bool) -> Option<GlyphBox> {
    let face = face(data, index)?;
    let [x_max, y_min, y_max] = match face.truetype() {
        Some((loca, glyf)) => {
            // 字形の頭は、輪郭の数、xMin、yMin、xMax、yMax。
            let head = glyf.get(loca.range(glyph)?).filter(|g| g.len() >= 10)?;
            let at = |i: usize| i16::from_be_bytes([head[i], head[i + 1]]);
            [at(6), at(4), at(8)]
        }
        None if walk_cff && face.font.cff().is_ok() => outline_box(data, index, glyph)?,
        None => return None,
    };
    Some(GlyphBox {
        units: f32::from(face.units),
        x_max: f32::from(x_max),
        y_min: f32::from(y_min),
        y_max: f32::from(y_max),
    })
}

/// CFF の字形の輪郭をたどって、制御点を含む囲みの右端と下端と上端を返す。点が無いか、整数の幅を
/// 超えるときは `None`。
fn outline_box(data: &[u8], index: u32, glyph: u16) -> Option<[i16; 3]> {
    use skrifa::instance::{LocationRef, Size};
    use skrifa::outline::{DrawSettings, OutlinePen};
    use skrifa::MetadataProvider as _;

    struct Bounds {
        min: (f32, f32),
        max: (f32, f32),
    }
    impl Bounds {
        fn add(&mut self, x: f32, y: f32) {
            self.min = (self.min.0.min(x), self.min.1.min(y));
            self.max = (self.max.0.max(x), self.max.1.max(y));
        }
    }
    impl OutlinePen for Bounds {
        fn move_to(&mut self, x: f32, y: f32) {
            self.add(x, y);
        }
        fn line_to(&mut self, x: f32, y: f32) {
            self.add(x, y);
        }
        fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
            self.add(cx, cy);
            self.add(x, y);
        }
        fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
            self.add(cx0, cy0);
            self.add(cx1, cy1);
            self.add(x, y);
        }
        fn close(&mut self) {}
    }

    let font = skrifa::FontRef::from_index(data, index).ok()?;
    let outline = font
        .outline_glyphs()
        .get(skrifa::GlyphId::new(u32::from(glyph)))?;
    let mut bounds = Bounds {
        min: (f32::MAX, f32::MAX),
        max: (f32::MIN, f32::MIN),
    };
    let settings = DrawSettings::unhinted(Size::unscaled(), LocationRef::default());
    outline.draw(settings, &mut bounds).ok()?;
    let whole = |v: f32| (v >= f32::from(i16::MIN) && v <= f32::from(i16::MAX)).then_some(v as i16);
    whole(bounds.min.0)?;
    Some([
        whole(bounds.max.0)?,
        whole(bounds.min.1)?,
        whole(bounds.max.1)?,
    ])
}

/// CFF の輪郭しか持たず、囲みをたどらずには読めない字体。
pub(super) fn needs_outline_for_box(data: &[u8], index: u32) -> bool {
    face(data, index).is_some_and(|face| face.truetype().is_none() && face.font.cff().is_ok())
}

/// 見出しの表が読める字体。
struct Face<'a> {
    font: FontRef<'a>,
    /// 1em の単位。
    units: u16,
    glyphs: u16,
    /// `loca` の 1 項目が 4 バイト（`head` の indexToLocFormat が 1）。
    long_offsets: bool,
}

/// `head`・`hhea`・`maxp` の長さや値がおかしい字体は `None`。単位は 16〜16384、字形は 1 つ以上。
fn face(data: &[u8], index: u32) -> Option<Face<'_>> {
    let font = FontRef::from_index(data, index).ok()?;
    let table = |tag: &[u8; 4]| Some(font.table_data(Tag::new(tag))?.as_bytes());
    let head = table(b"head").filter(|t| t.len() >= 54)?;
    let units = read_u16(head, 18).filter(|u| (16..=16384).contains(u))?;
    let long_offsets = match read_u16(head, 50)? {
        0 => false,
        1 => true,
        _ => return None,
    };
    table(b"hhea").filter(|t| t.len() >= 36)?;
    let maxp = table(b"maxp")?;
    if !matches!(maxp.get(..4)?, [0, 0, 0x50, 0] | [0, 1, 0, 0]) {
        return None;
    }
    let glyphs = read_u16(maxp, 4).filter(|&n| n > 0)?;
    Some(Face {
        font,
        units,
        glyphs,
        long_offsets,
    })
}

/// 読める範囲に切った `loca`。
struct Loca<'a> {
    data: &'a [u8],
    long: bool,
    /// 項目の数。字形の数より 1 つ多いか、表が短ければ表に入る数。
    entries: usize,
}

impl<'a> Loca<'a> {
    fn new(data: &'a [u8], long: bool, glyphs: u16) -> Self {
        let size = if long { 4 } else { 2 };
        Loca {
            data,
            long,
            entries: (usize::from(glyphs) + 1).min(data.len() / size),
        }
    }

    /// `glyf` の中の字形の範囲。空の字形と、項目の無い字形は `None`。
    fn range(&self, glyph: u16) -> Option<std::ops::Range<usize>> {
        let glyph = usize::from(glyph);
        let next = Some(glyph + 1).filter(|&n| n < self.entries)?;
        let at = |i: usize| {
            if self.long {
                let b = self.data.get(i * 4..i * 4 + 4)?;
                usize::try_from(u32::from_be_bytes([b[0], b[1], b[2], b[3]])).ok()
            } else {
                read_u16(self.data, i * 2).map(|v| usize::from(v) * 2)
            }
        };
        let range = at(glyph)?..at(next)?;
        (!range.is_empty()).then_some(range)
    }
}

impl<'a> Face<'a> {
    /// TrueType の輪郭の表。`loca` と `glyf` の両方が読めるとき。
    fn truetype(&self) -> Option<(Loca<'a>, &'a [u8])> {
        let data = self.font.table_data(Tag::new(b"loca"))?.as_bytes();
        let loca = Loca::new(data, self.long_offsets, self.glyphs);
        let glyf = self.font.table_data(Tag::new(b"glyf"))?.as_bytes();
        Some((loca, glyf))
    }
}

/// 版 1 の MATH 表。下位の番号は見ない。
fn math<'a>(font: &FontRef<'a>) -> Option<read_fonts::tables::math::Math<'a>> {
    let math = font.math().ok()?;
    (math.version().major == 1).then_some(math)
}

/// 字形の墨の上端と下端（字の大きさに対する比、基線から上が正）。読めなければ `None`。
pub(super) fn ink(data: &[u8], index: u32, glyph: u16, walk_cff: bool) -> Option<(f32, f32)> {
    let b = glyph_box(data, index, glyph, walk_cff)?;
    Some((
        (b.y_max / b.units).clamp(-2.0, 4.0),
        (b.y_min / b.units).clamp(-4.0, 2.0),
    ))
}

/// 1 つの字形を縦か横に伸ばすための版と部品。寸法は字の大きさに対する比。
#[derive(Debug, Default, PartialEq)]
pub(super) struct Construction {
    /// 大きい順ではなく字体の並びのままの版（字形、伸びる向きの寸法、前進幅）。
    pub(super) variants: Vec<(u16, f32, f32)>,
    pub(super) parts: Vec<Part>,
    pub(super) min_overlap: f32,
    /// 組み立てた字形の斜体の補正。
    pub(super) italics: f32,
}

/// 組み立ての部品。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Part {
    pub(super) glyph: u16,
    /// 前の部品、後の部品とつなげる長さ。
    pub(super) start: f32,
    pub(super) end: f32,
    pub(super) full: f32,
    pub(super) advance: f32,
    pub(super) extender: bool,
}

/// 版と部品の上限。
const MAX_VARIANTS: usize = 64;
pub(super) const MAX_PARTS: usize = 64;
/// 版と部品の寸法の上限（字の大きさに対する比）。
const MAX_PIECE_EM: f32 = 16.0;

/// MATH 表だけを読む。返すのは、`units_per_em` と表。
fn math_table(
    data: &[u8],
    index: u32,
) -> Option<(f32, read_fonts::tables::math::Math<'_>, FontRef<'_>)> {
    let font = FontRef::from_index(data, index).ok()?;
    let head = font.table_data(Tag::new(b"head"))?;
    let units = f32::from(read_u16(head.as_bytes(), 18)?);
    let table = math(&font)?;
    (units > 0.0).then_some((units, table, font))
}

fn read_u16(data: &[u8], at: usize) -> Option<u16> {
    data.get(at..at + 2)
        .map(|b| u16::from_be_bytes([b[0], b[1]]))
}

/// `glyph` を縦（`vertical`）か横に伸ばす版と部品。無ければ `None`。字形の番号が字形の数を超えるもの、
/// 送りが 0 の部品、つなぎが送りを超える部品は捨てる。版の並びが表の中に収まらない字形は `None`。
pub(super) fn construction(
    data: &[u8],
    index: u32,
    glyph: u16,
    vertical: bool,
) -> Option<Construction> {
    let (units, math, font) = math_table(data, index)?;
    let glyphs = read_u16(font.table_data(Tag::new(b"maxp"))?.as_bytes(), 4)?;
    let metrics_count = read_u16(font.table_data(Tag::new(b"hhea"))?.as_bytes(), 34)?;
    let hmtx = font
        .table_data(Tag::new(b"hmtx"))
        .filter(|t| metrics_count > 0 && t.as_bytes().len() >= usize::from(metrics_count) * 4);
    let table = math.math_variants().ok()?;
    let axis = if vertical {
        StretchAxis::Vertical
    } else {
        StretchAxis::Horizontal
    };
    // 字形の数だけの項目が表に収まらなければ使わない。
    if table.vert_glyph_construction_offsets().len() != usize::from(table.vert_glyph_count())
        || table.horiz_glyph_construction_offsets().len() != usize::from(table.horiz_glyph_count())
    {
        return None;
    }
    let found = table.glyph_construction(GlyphId::new(u32::from(glyph)), axis)?;
    // 送りの表の後ろの字形は、最後の送りを使う。
    let advance = |id: u16| {
        let advance = hmtx
            .filter(|_| id < glyphs)
            .and_then(|t| read_u16(t.as_bytes(), usize::from(id.min(metrics_count - 1)) * 4))
            .unwrap_or_default();
        (f32::from(advance) / units).min(MAX_PIECE_EM)
    };
    let mut built = Construction {
        min_overlap: f32::from(table.min_connector_overlap().to_u16()) / units,
        ..Construction::default()
    };
    let variants = found.math_glyph_variant_records();
    if variants.len() != usize::from(found.variant_count()) {
        return None;
    }
    for v in variants.iter().take(MAX_VARIANTS) {
        let id = v.variant_glyph().to_u16();
        if id < glyphs {
            built.variants.push((
                id,
                (f32::from(v.advance_measurement().to_u16()) / units).min(MAX_PIECE_EM),
                advance(id),
            ));
        }
    }
    let assembly = found
        .glyph_assembly()
        .and_then(Result::ok)
        .filter(|a| a.part_records().len() == usize::from(a.part_count()));
    if let Some(assembly) = assembly {
        built.italics = ratio_within_2em(assembly.italics_correction().value().to_i16(), units);
        if usize::from(assembly.part_count()) <= MAX_PARTS {
            for part in assembly.part_records() {
                let id = part.glyph_id().to_u16();
                let full = (f32::from(part.full_advance().to_u16()) / units).min(MAX_PIECE_EM);
                let start = f32::from(part.start_connector_length().to_u16()) / units;
                let end = f32::from(part.end_connector_length().to_u16()) / units;
                if id >= glyphs || full <= 0.0 || start > full || end > full {
                    built.parts.clear();
                    break;
                }
                built.parts.push(Part {
                    glyph: id,
                    start,
                    end,
                    full,
                    advance: advance(id),
                    extender: part
                        .part_flags()
                        .contains(read_fonts::tables::math::PartFlags::EXTENDER_FLAG),
                });
            }
        }
    }
    (!built.variants.is_empty() || !built.parts.is_empty()).then_some(built)
}

/// 部品を `target` の長さにつなぐ。返すのは、部品と始まりの位置の並びと、全体の長さ。伸ばす部品を
/// 繰り返しても届かないか、部品が上限を超えるときは `None`。
pub(super) fn assemble(
    parts: &[Part],
    min_overlap: f32,
    target: f32,
) -> Option<(Vec<(Part, f32)>, f32)> {
    let mut before = 0.0;
    for repeat in 0..=MAX_PARTS {
        let count: usize = parts
            .iter()
            .map(|p| if p.extender { repeat } else { 1 })
            .sum();
        if count > MAX_PARTS {
            return None;
        }
        if count == 0 {
            continue;
        }
        let sequence: Vec<Part> = parts
            .iter()
            .flat_map(|p| std::iter::repeat_n(*p, if p.extender { repeat } else { 1 }))
            .collect();
        // つなぎ目ごとの、重ねる長さの下限と上限。
        let joints: Vec<(f32, f32)> = sequence
            .windows(2)
            .map(|w| {
                let most = w[0].end.min(w[1].start);
                (min_overlap.min(most), most)
            })
            .collect();
        let full: f32 = sequence.iter().map(|p| p.full).sum();
        let longest = full - joints.iter().map(|j| j.0).sum::<f32>();
        if longest < target {
            // 1 回増やしても長くならなければ、届かない。
            if repeat > 0 && longest <= before {
                return None;
            }
            before = longest;
            continue;
        }
        // 伸びない部品が長く、目標の 2 倍を超える組み立ては使わない（版を使う）。
        if target > 0.0 && longest - joints.iter().map(|j| j.1 - j.0).sum::<f32>() > target * 2.0 {
            return None;
        }
        let spread = (longest - target) / joints.len().max(1) as f32;
        let mut at = 0.0;
        let mut placed = Vec::with_capacity(sequence.len());
        let mut length = 0.0;
        for (i, part) in sequence.iter().enumerate() {
            placed.push((*part, at));
            length = at + part.full;
            if let Some((least, most)) = joints.get(i) {
                at += part.full - (least + spread).min(*most);
            }
        }
        return Some((placed, length));
    }
    None
}

/// 添字の横の寄せに使う、字形ごとの値（字の大きさに対する比）。
#[derive(Debug, Default, PartialEq)]
pub(super) struct GlyphMath {
    /// 斜体の字の上付きを右へ寄せる量。
    pub(super) italics: f32,
    /// アクセントを載せる位置（左端から、字の大きさに対する比）。指定が無ければ `None`。
    pub(super) top_accent: Option<f32>,
    pub(super) top_right: Corner,
    pub(super) top_left: Corner,
    pub(super) bottom_right: Corner,
    pub(super) bottom_left: Corner,
}

/// 字形の 1 つの角の、高さごとの寄せ（`MathKernInfo`）。`kerns` は `heights` より 1 つ多い。
#[derive(Debug, Default, PartialEq)]
pub(super) struct Corner {
    heights: Vec<f32>,
    kerns: Vec<f32>,
}

impl Corner {
    /// 基線からの高さ `height` での寄せ。
    pub(super) fn at(&self, height: f32) -> f32 {
        let i = self
            .heights
            .iter()
            .position(|&h| height < h)
            .unwrap_or(self.heights.len());
        self.kerns.get(i).copied().unwrap_or(0.0)
    }
}

/// 1 つの角の段の上限。
const MAX_KERN_STEPS: u16 = 64;

/// `glyph` の斜体の補正と角の寄せ。どちらも無ければ `None`。±2em を超える値は 0 にする。
pub(super) fn glyph_math(data: &[u8], index: u32, glyph: u16) -> Option<GlyphMath> {
    let (units, math, _) = math_table(data, index)?;
    let info = math.math_glyph_info().ok()?;
    let id = GlyphId::new(u32::from(glyph));
    let ratio = |value: i32| ratio_within_2em(value as i16, units);
    let kern_info = info.math_kern_info().and_then(Result::ok);
    let corner = |corner: MathKernCorner| {
        let kern: Option<MathKern> =
            kern_info
                .as_ref()
                .and_then(|t| t.kern(id, corner))
                .filter(|k| {
                    let count = k.height_count();
                    count <= MAX_KERN_STEPS
                        && k.correction_height().len() == usize::from(count)
                        && k.kern_values().len() == usize::from(count) + 1
                });
        let Some(kern) = kern else {
            return Corner::default();
        };
        let values = |records: &[read_fonts::tables::math::MathValueRecord]| {
            records
                .iter()
                .map(|v| ratio(i32::from(v.value().to_i16())))
                .collect()
        };
        Corner {
            heights: values(kern.correction_height()),
            kerns: values(kern.kern_values()),
        }
    };
    let italics = info
        .math_italics_correction_info()
        .and_then(Result::ok)
        .and_then(|t| t.correction(id))
        .map_or(0.0, ratio);
    let kerned = kern_info.as_ref().is_some_and(|t| {
        t.math_kern_coverage()
            .ok()
            .and_then(|c| c.get(id))
            .is_some_and(|i| (i as usize) < t.math_kern_info_records().len())
    });
    let top_accent = info
        .math_top_accent_attachment()
        .and_then(Result::ok)
        .and_then(|t| t.attachment(id))
        .map(ratio);
    if italics == 0.0 && !kerned && top_accent.is_none() {
        return None;
    }
    Some(GlyphMath {
        italics,
        top_accent,
        top_right: corner(MathKernCorner::TopRight),
        top_left: corner(MathKernCorner::TopLeft),
        bottom_right: corner(MathKernCorner::BottomRight),
        bottom_left: corner(MathKernCorner::BottomLeft),
    })
}

/// 寸法の比。±2em を超える値は 0 にする。
fn ratio_within_2em(value: i16, units: f32) -> f32 {
    let ratio = f32::from(value) / units;
    if ratio.abs() <= 2.0 {
        ratio
    } else {
        0.0
    }
}

/// OS によくある数学用の字体。CSS の指定に MATH 表を持つ字体が無いときに、この順で引く。
pub(super) const SYSTEM_MATH_FONTS: [&str; 10] = [
    "Latin Modern Math",
    "STIX Two Math",
    "Cambria Math",
    "Noto Sans Math",
    "TeX Gyre Termes Math",
    "TeX Gyre Pagella Math",
    "TeX Gyre Schola Math",
    "DejaVu Math TeX Gyre",
    "XITS Math",
    "Libertinus Math",
];

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &[u8] = include_bytes!("../../tests/fonts/HayateTestMathTable.ttf");
    const BAD: &[u8] = include_bytes!("../../tests/fonts/HayateTestMathTableBad.ttf");
    const PLAIN: &[u8] = include_bytes!("../../tests/fonts/HayateTestSerif.ttf");

    fn glyph_of(data: &[u8], c: char) -> u16 {
        let font = FontRef::from_index(data, 0).unwrap();
        let id = font.cmap().unwrap().map_codepoint(c).unwrap();
        u16::try_from(id.to_u32()).unwrap()
    }

    #[test]
    fn a_constants_table_that_is_too_short_is_ignored() {
        let records = u16::from_be_bytes([GOOD[4], GOOD[5]]);
        let record = (0..usize::from(records))
            .map(|i| 12 + i * 16)
            .find(|&at| &GOOD[at..at + 4] == b"MATH")
            .unwrap();
        let offset = u32::from_be_bytes(GOOD[record + 8..record + 12].try_into().unwrap()) as usize;
        let start = usize::from(u16::from_be_bytes([GOOD[offset + 4], GOOD[offset + 5]]));
        let cut = |length: usize| {
            let mut font = GOOD.to_vec();
            font[record + 12..record + 16].copy_from_slice(&(length as u32).to_be_bytes());
            MathMetrics::read(&font, 0)
        };
        assert!(cut(start + CONSTANTS_LEN).is_some());
        assert!(cut(start + CONSTANTS_LEN - 2).is_none());
    }

    /// TrueType の字形の墨は、字形の頭の囲みをそのまま読む（輪郭はたどらない）。CFF は、
    /// たどってよい字体だけ量る。
    #[test]
    fn glyph_ink_does_not_walk_the_outline() {
        const CFF: &[u8] = include_bytes!("../../tests/fonts/HayateTestCff.otf");
        let font = FontRef::from_index(GOOD, 0).unwrap();
        let glyph = glyph_of(GOOD, '1');
        let table = |tag: &[u8; 4]| font.table_data(Tag::new(tag)).unwrap().as_bytes();
        let long = table(b"head")[51] == 1;
        let loca = table(b"loca");
        let at = usize::from(glyph);
        let offset = if long {
            u32::from_be_bytes(loca[at * 4..at * 4 + 4].try_into().unwrap()) as usize
        } else {
            usize::from(u16::from_be_bytes([loca[at * 2], loca[at * 2 + 1]])) * 2
        };
        // 字形の頭は、輪郭の数、xMin、yMin、xMax、yMax。
        let start = table(b"glyf").as_ptr() as usize - GOOD.as_ptr() as usize + offset;
        let mut patched = GOOD.to_vec();
        patched[start + 8..start + 10].copy_from_slice(&1234i16.to_be_bytes());
        let units = f32::from(font.head().unwrap().units_per_em());
        let (top, _) = ink(&patched, 0, glyph, false).unwrap();
        assert!((top - 1234.0 / units).abs() < 1e-6, "{top}");
        let cff_glyph = glyph_of(CFF, 'A');
        assert!(ink(CFF, 0, cff_glyph, false).is_none());
        assert!(ink(CFF, 0, cff_glyph, true).is_some());
        assert!(needs_outline_for_box(CFF, 0));
        assert!(!needs_outline_for_box(GOOD, 0));
    }

    /// 見出しの表が壊れた字体と、項目が収まらない表は使わない。
    #[test]
    fn broken_headers_are_refused() {
        let font = FontRef::from_index(GOOD, 0).unwrap();
        let glyph = glyph_of(GOOD, '1');
        let paren = glyph_of(GOOD, '(');
        let patched = |tag: &[u8; 4], at: usize, value: u16| {
            let table = font.table_data(Tag::new(tag)).unwrap().as_bytes();
            let at = table.as_ptr() as usize - GOOD.as_ptr() as usize + at;
            let mut out = GOOD.to_vec();
            out[at..at + 2].copy_from_slice(&value.to_be_bytes());
            out
        };
        assert!(MathMetrics::read(GOOD, 0).is_some());
        for (tag, at, value) in [
            (b"head", 18, 8), // unitsPerEm
            (b"head", 50, 2), // indexToLocFormat
            (b"maxp", 0, 2),  // version
            (b"maxp", 4, 0),  // numGlyphs
        ] {
            let data = patched(tag, at, value);
            assert!(MathMetrics::read(&data, 0).is_none(), "{tag:?} {at}");
            assert!(ink(&data, 0, glyph, false).is_none(), "{tag:?} {at}");
        }
        // 字形の数より短い `loca` は、入る項目だけを読む。
        assert!(ink(&patched(b"maxp", 4, u16::MAX), 0, glyph, false).is_some());
        // MathVariants の横に伸ばす字の数。
        let math = font.table_data(Tag::new(b"MATH")).unwrap().as_bytes();
        let variants = usize::from(u16::from_be_bytes([math[8], math[9]]));
        assert!(construction(GOOD, 0, paren, true).is_some());
        let data = patched(b"MATH", variants + 8, u16::MAX);
        assert!(construction(&data, 0, paren, true).is_none());
    }

    /// 字形が 65535 個ある字体の `loca` は 65536 項目で、最後の字形まで読める。
    #[test]
    fn the_last_glyph_of_a_full_font_has_a_range() {
        let mut data = vec![0; 65536 * 2];
        data[65535 * 2 + 1] = 6;
        let loca = Loca::new(&data, false, u16::MAX);
        assert_eq!(loca.range(65534), Some(0..12));
        assert_eq!(loca.range(65535), None);
        assert_eq!(loca.range(0), None);
    }

    /// 大きな演算子の最小の高さは、2em を超えても捨てない。
    #[test]
    fn a_display_operator_height_over_two_em_is_kept() {
        let records = u16::from_be_bytes([GOOD[4], GOOD[5]]);
        let offset = (0..usize::from(records))
            .map(|i| 12 + i * 16)
            .find(|&at| &GOOD[at..at + 4] == b"MATH")
            .map(|at| u32::from_be_bytes(GOOD[at + 8..at + 12].try_into().unwrap()) as usize)
            .unwrap();
        // 定数の表は、百分率 2 つと高さ 2 つで始まる。4 つ目が大きな演算子の最小の高さ。
        let start = offset + usize::from(u16::from_be_bytes([GOOD[offset + 4], GOOD[offset + 5]]));
        let mut font = GOOD.to_vec();
        font[start + 6..start + 8].copy_from_slice(&2500i16.to_be_bytes());
        let table = MathMetrics::read(&font, 0).unwrap().table.unwrap();
        assert!((table.display_op_height - 2.5).abs() < 1e-6);
    }

    #[test]
    fn metrics_come_from_the_math_table() {
        let read = MathMetrics::read(GOOD, 0).unwrap();
        let table = read.table.unwrap();
        assert_eq!(
            MathMetrics {
                table: None,
                ..read
            },
            MathMetrics {
                script_scale: 0.6,
                index_scale: 0.4,
                axis: 0.32,
                rule: 0.08,
                sup_raise: 0.5,
                sub_lower: 0.3,
                ..MathMetrics::FIXED
            }
        );
        assert_eq!(
            (table.num_shift, table.num_shift_display, table.kern_after),
            (0.7, 0.9, -0.2)
        );
    }

    #[test]
    fn a_tall_glyph_comes_from_a_variant_or_the_parts() {
        let paren = glyph_of(GOOD, '(');
        let built = construction(GOOD, 0, paren, true).unwrap();
        assert_eq!(built.variants.len(), 2);
        assert_eq!(built.parts.len(), 3);
        assert_eq!(built.min_overlap, 0.1);
        assert_eq!(construction(GOOD, 0, paren, false), None);
        assert_eq!(construction(BAD, 0, paren, true), None);

        // 伸ばす部品 2 つで 2.0em。重なりは 0.1em から 0.2em の間。
        let (placed, length) = assemble(&built.parts, built.min_overlap, 2.0).unwrap();
        assert!((length - 2.0).abs() < 1e-5, "{length}");
        assert_eq!(placed.len(), 4);
        assert!(placed.windows(2).all(|w| w[1].1 > w[0].1));
        assert_eq!(assemble(&built.parts, built.min_overlap, 1000.0), None);
        // 伸ばす部品が無ければ、それより長くできない。
        let fixed: Vec<Part> = built
            .parts
            .iter()
            .copied()
            .filter(|p| !p.extender)
            .collect();
        assert_eq!(assemble(&fixed, built.min_overlap, 5.0), None);
    }

    #[test]
    fn values_outside_the_range_stay_fixed() {
        let read = MathMetrics::read(BAD, 0).unwrap();
        assert_eq!(
            MathMetrics {
                table: None,
                ..read
            },
            MathMetrics::FIXED
        );
        assert_eq!(MathMetrics::read(PLAIN, 0), None);
        assert_eq!(MathMetrics::read(b"not a font", 0), None);
        assert_eq!(MathMetrics::read(&GOOD[..GOOD.len() / 2], 0), None);
    }
}
