//! 式を組む寸法。数学用の字体が持つ OpenType MATH 表から取り、表の無い字体では固定の比を使う。

/// 式を組む寸法の比（字の大きさに対する）。
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct MathMetrics {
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
pub(super) struct TableMetrics {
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
}

impl MathMetrics {
    /// 字体の表を読まないときの組。
    pub(super) const FIXED: MathMetrics = MathMetrics {
        script_scale: 0.7,
        fraction_scale: 0.72,
        index_scale: 0.55,
        large_op_scale: 1.35,
        ascent: 0.8,
        descent: 0.2,
        axis: 0.28,
        rule: 0.045,
        sup_raise: 0.45,
        sub_lower: 0.25,
        table: None,
    };

    /// 字体の MATH 表の寸法。表が無いか読めなければ `None`。範囲を外れた値は、固定の比のままにする。
    pub(super) fn read(data: &[u8], index: u32) -> Option<MathMetrics> {
        let face = ttf_parser::Face::parse(data, index).ok()?;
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

/// 字形の墨の上端と下端（字の大きさに対する比、基線から上が正）。読めなければ `None`。
pub(super) fn ink(data: &[u8], index: u32, glyph: u16) -> Option<(f32, f32)> {
    let face = ttf_parser::Face::parse(data, index).ok()?;
    let units = f32::from(face.units_per_em());
    let bounds = face.glyph_bounding_box(ttf_parser::GlyphId(glyph))?;
    let (top, bottom) = (f32::from(bounds.y_max), f32::from(bounds.y_min));
    (units > 0.0).then(|| {
        (
            (top / units).clamp(-2.0, 4.0),
            (bottom / units).clamp(-4.0, 2.0),
        )
    })
}

/// 1 つの字形を縦か横に伸ばすための版と部品。寸法は字の大きさに対する比。
#[derive(Debug, Default, PartialEq)]
pub(super) struct Construction {
    /// 大きい順ではなく字体の並びのままの版（字形、伸びる向きの寸法、前進幅）。
    pub(super) variants: Vec<(u16, f32, f32)>,
    pub(super) parts: Vec<Part>,
    pub(super) min_overlap: f32,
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
const MAX_PARTS: usize = 64;

/// `glyph` を縦（`vertical`）か横に伸ばす版と部品。無ければ `None`。字形の番号が字形の数を超えるもの、
/// 送りが 0 の部品、つなぎが送りを超える部品は捨てる。
pub(super) fn construction(
    data: &[u8],
    index: u32,
    glyph: u16,
    vertical: bool,
) -> Option<Construction> {
    let face = ttf_parser::Face::parse(data, index).ok()?;
    let units = f32::from(face.units_per_em());
    if units <= 0.0 {
        return None;
    }
    let glyphs = face.number_of_glyphs();
    let table = face.tables().math?.variants?;
    let found = if vertical {
        table.vertical_constructions
    } else {
        table.horizontal_constructions
    }
    .get(ttf_parser::GlyphId(glyph))?;
    let advance =
        |id: ttf_parser::GlyphId| f32::from(face.glyph_hor_advance(id).unwrap_or_default()) / units;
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
                f32::from(v.advance_measurement) / units,
                advance(v.variant_glyph),
            ));
        }
    }
    if let Some(assembly) = found.assembly {
        if usize::from(assembly.parts.len()) <= MAX_PARTS {
            for part in assembly.parts {
                let full = f32::from(part.full_advance) / units;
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
    let face = ttf_parser::Face::parse(data, index).ok()?;
    let units = f32::from(face.units_per_em());
    if units <= 0.0 {
        return None;
    }
    let info = face.tables().math?.glyph_info?;
    let id = ttf_parser::GlyphId(glyph);
    let ratio = |value: i16| {
        let ratio = f32::from(value) / units;
        if ratio.abs() <= 2.0 {
            ratio
        } else {
            0.0
        }
    };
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
    if italics == 0.0 && kerns.is_none() {
        return None;
    }
    let (top_right, top_left, bottom_right, bottom_left) = kerns
        .map_or((None, None, None, None), |k| {
            (k.top_right, k.top_left, k.bottom_right, k.bottom_left)
        });
    Some(GlyphMath {
        italics,
        top_right: corner(top_right),
        top_left: corner(top_left),
        bottom_right: corner(bottom_right),
        bottom_left: corner(bottom_left),
    })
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
