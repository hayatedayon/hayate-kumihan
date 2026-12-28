//! 式を組む寸法。数学用の字体が持つ OpenType MATH 表から取り、表の無い字体では固定の比を使う。

use ttf_parser::{RawFace, Tag};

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
        let face = ttf_parser::Face::parse(data, index).ok()?;
        // 定数の表が決まった長さに足りなければ、表なしとして扱う。足りない所は 0 に読めて、
        // 間の無い式になる。
        let table = face
            .raw_face()
            .table(ttf_parser::Tag::from_bytes(b"MATH"))?;
        let start = usize::from(u16::from_be_bytes([*table.get(4)?, *table.get(5)?]));
        if table.len() < start.checked_add(CONSTANTS_LEN)? {
            return None;
        }
        let constants = face.tables().math?.constants?;
        let units = f32::from(face.units_per_em());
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
            num_shift: length(constants.fraction_numerator_shift_up().value, 0.0),
            num_shift_display: length(
                constants.fraction_numerator_display_style_shift_up().value,
                0.0,
            ),
            den_shift: length(constants.fraction_denominator_shift_down().value, 0.0),
            den_shift_display: length(
                constants
                    .fraction_denominator_display_style_shift_down()
                    .value,
                0.0,
            ),
            num_gap: length(constants.fraction_numerator_gap_min().value, 0.12),
            num_gap_display: length(constants.fraction_num_display_style_gap_min().value, 0.12),
            den_gap: length(constants.fraction_denominator_gap_min().value, 0.12),
            den_gap_display: length(constants.fraction_denom_display_style_gap_min().value, 0.12),
            radical_gap: length(constants.radical_vertical_gap().value, 0.1),
            radical_gap_display: length(constants.radical_display_style_vertical_gap().value, 0.1),
            radical_rule: within(
                constants.radical_rule_thickness().value,
                positive,
                0.2,
                fixed.rule,
            ),
            radical_extra: length(constants.radical_extra_ascender().value, 0.0),
            kern_before: kern(constants.radical_kern_before_degree().value),
            kern_after: kern(constants.radical_kern_after_degree().value),
            degree_raise: {
                let value = constants.radical_degree_bottom_raise_percent();
                if (0..=100).contains(&value) {
                    f32::from(value) / 100.0
                } else {
                    0.6
                }
            },
            sup_bottom_min: length(constants.superscript_bottom_min().value, 0.0),
            sup_drop_max: length(constants.superscript_baseline_drop_max().value, 2.0),
            sub_top_max: length(constants.subscript_top_max().value, 2.0),
            sub_drop_min: length(constants.subscript_baseline_drop_min().value, 0.0),
            sub_sup_gap: length(constants.sub_superscript_gap_min().value, 0.0),
            sup_bottom_max_with_sub: length(
                constants.superscript_bottom_max_with_subscript().value,
                0.0,
            ),
            space_after_script: length(constants.space_after_script().value, 0.0),
            upper_gap: length(constants.upper_limit_gap_min().value, 0.08),
            upper_rise: length(constants.upper_limit_baseline_rise_min().value, 0.0),
            lower_gap: length(constants.lower_limit_gap_min().value, 0.08),
            lower_drop: length(constants.lower_limit_baseline_drop_min().value, 0.0),
            accent_base: length(constants.accent_base_height().value, 0.45),
            display_op_height: {
                let ratio = f32::from(constants.display_operator_min_height()) / units;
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
            axis: within(constants.axis_height().value, positive, 1.0, fixed.axis),
            rule: within(
                constants.fraction_rule_thickness().value,
                positive,
                0.2,
                fixed.rule,
            ),
            sup_raise: within(
                constants.superscript_shift_up().value,
                0.0,
                2.0,
                fixed.sup_raise,
            ),
            sub_lower: within(
                constants.subscript_shift_down().value,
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
    let face = ttf_parser::Face::parse(data, index).ok()?;
    let units = f32::from(face.units_per_em());
    let id = ttf_parser::GlyphId(glyph);
    let bounds = match face.tables().glyf {
        Some(glyf) => glyf.bbox(id)?,
        None if walk_cff => face.glyph_bounding_box(id)?,
        None => return None,
    };
    (units > 0.0).then(|| GlyphBox {
        units,
        x_max: f32::from(bounds.x_max),
        y_min: f32::from(bounds.y_min),
        y_max: f32::from(bounds.y_max),
    })
}

/// CFF の輪郭しか持たず、囲みをたどらずには読めない字体。
pub(super) fn needs_outline_for_box(data: &[u8], index: u32) -> bool {
    ttf_parser::Face::parse(data, index)
        .is_ok_and(|face| face.tables().glyf.is_none() && face.tables().cff.is_some())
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
const MAX_VARIANTS: u16 = 64;
pub(super) const MAX_PARTS: usize = 64;
/// 版と部品の寸法の上限（字の大きさに対する比）。
const MAX_PIECE_EM: f32 = 16.0;

/// MATH 表だけを読む。返すのは、`units_per_em` と表。
fn math_table(data: &[u8], index: u32) -> Option<(f32, ttf_parser::math::Table<'_>, RawFace<'_>)> {
    let raw = RawFace::parse(data, index).ok()?;
    let head = raw.table(Tag::from_bytes(b"head"))?;
    let units = f32::from(u16::from_be_bytes([*head.get(18)?, *head.get(19)?]));
    let table = ttf_parser::math::Table::parse(raw.table(Tag::from_bytes(b"MATH"))?)?;
    (units > 0.0).then_some((units, table, raw))
}

/// `glyph` を縦（`vertical`）か横に伸ばす版と部品。無ければ `None`。字形の番号が字形の数を超えるもの、
/// 送りが 0 の部品、つなぎが送りを超える部品は捨てる。
pub(super) fn construction(
    data: &[u8],
    index: u32,
    glyph: u16,
    vertical: bool,
) -> Option<Construction> {
    let (units, math, raw) = math_table(data, index)?;
    let maxp = raw.table(Tag::from_bytes(b"maxp"))?;
    let glyphs = u16::from_be_bytes([*maxp.get(4)?, *maxp.get(5)?]);
    let hhea = raw.table(Tag::from_bytes(b"hhea"))?;
    let metrics_count = u16::from_be_bytes([*hhea.get(34)?, *hhea.get(35)?]);
    let hmtx = std::num::NonZeroU16::new(glyphs).and_then(|glyphs| {
        ttf_parser::hmtx::Table::parse(metrics_count, glyphs, raw.table(Tag::from_bytes(b"hmtx"))?)
    });
    let table = math.variants?;
    let found = if vertical {
        table.vertical_constructions
    } else {
        table.horizontal_constructions
    }
    .get(ttf_parser::GlyphId(glyph))?;
    let advance = |id: ttf_parser::GlyphId| {
        let advance = hmtx.and_then(|t| t.advance(id)).unwrap_or_default();
        (f32::from(advance) / units).min(MAX_PIECE_EM)
    };
    let mut built = Construction {
        min_overlap: f32::from(table.min_connector_overlap) / units,
        ..Construction::default()
    };
    for i in 0..found.variants.len().min(MAX_VARIANTS) {
        let Some(v) = found.variants.get(i) else {
            continue;
        };
        if v.variant_glyph.0 < glyphs {
            built.variants.push((
                v.variant_glyph.0,
                (f32::from(v.advance_measurement) / units).min(MAX_PIECE_EM),
                advance(v.variant_glyph),
            ));
        }
    }
    if let Some(assembly) = found.assembly {
        built.italics = ratio_within_2em(assembly.italics_correction.value, units);
        if usize::from(assembly.parts.len()) <= MAX_PARTS {
            for part in assembly.parts {
                let full = (f32::from(part.full_advance) / units).min(MAX_PIECE_EM);
                let start = f32::from(part.start_connector_length) / units;
                let end = f32::from(part.end_connector_length) / units;
                if part.glyph_id.0 >= glyphs || full <= 0.0 || start > full || end > full {
                    built.parts.clear();
                    break;
                }
                built.parts.push(Part {
                    glyph: part.glyph_id.0,
                    start,
                    end,
                    full,
                    advance: advance(part.glyph_id),
                    extender: part.part_flags.extender(),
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
    let info = math.glyph_info?;
    let id = ttf_parser::GlyphId(glyph);
    let ratio = |value: i16| ratio_within_2em(value, units);
    let corner = |kern: Option<ttf_parser::math::Kern>| {
        let Some(kern) = kern.filter(|k| k.count() <= MAX_KERN_STEPS) else {
            return Corner::default();
        };
        Corner {
            heights: (0..kern.count())
                .filter_map(|i| kern.height(i).map(|v| ratio(v.value)))
                .collect(),
            kerns: (0..=kern.count())
                .filter_map(|i| kern.kern(i).map(|v| ratio(v.value)))
                .collect(),
        }
    };
    let italics = info
        .italic_corrections
        .and_then(|t| t.get(id))
        .map_or(0.0, |v| ratio(v.value));
    let kerns = info.kern_infos.and_then(|t| t.get(id));
    let top_accent = info
        .top_accent_attachments
        .and_then(|t| t.get(id))
        .map(|v| ratio(v.value));
    if italics == 0.0 && kerns.is_none() && top_accent.is_none() {
        return None;
    }
    let (top_right, top_left, bottom_right, bottom_left) = kerns
        .map_or((None, None, None, None), |k| {
            (k.top_right, k.top_left, k.bottom_right, k.bottom_left)
        });
    Some(GlyphMath {
        italics,
        top_accent,
        top_right: corner(top_right),
        top_left: corner(top_left),
        bottom_right: corner(bottom_right),
        bottom_left: corner(bottom_left),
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
        let face = ttf_parser::Face::parse(GOOD, 0).unwrap();
        let glyph = face.glyph_index('1').unwrap();
        let raw = face.raw_face();
        let table = |tag: &[u8; 4]| raw.table(ttf_parser::Tag::from_bytes(tag)).unwrap();
        let long = table(b"head")[51] == 1;
        let loca = table(b"loca");
        let at = usize::from(glyph.0);
        let offset = if long {
            u32::from_be_bytes(loca[at * 4..at * 4 + 4].try_into().unwrap()) as usize
        } else {
            usize::from(u16::from_be_bytes([loca[at * 2], loca[at * 2 + 1]])) * 2
        };
        // 字形の頭は、輪郭の数、xMin、yMin、xMax、yMax。
        let start = table(b"glyf").as_ptr() as usize - GOOD.as_ptr() as usize + offset;
        let mut patched = GOOD.to_vec();
        patched[start + 8..start + 10].copy_from_slice(&1234i16.to_be_bytes());
        let units = f32::from(face.units_per_em());
        let (top, _) = ink(&patched, 0, glyph.0, false).unwrap();
        assert!((top - 1234.0 / units).abs() < 1e-6, "{top}");
        let cff_glyph = ttf_parser::Face::parse(CFF, 0)
            .unwrap()
            .glyph_index('A')
            .unwrap();
        assert!(ink(CFF, 0, cff_glyph.0, false).is_none());
        assert!(ink(CFF, 0, cff_glyph.0, true).is_some());
        assert!(needs_outline_for_box(CFF, 0));
        assert!(!needs_outline_for_box(GOOD, 0));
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
        let face = ttf_parser::Face::parse(GOOD, 0).unwrap();
        let paren = face.glyph_index('(').unwrap().0;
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
