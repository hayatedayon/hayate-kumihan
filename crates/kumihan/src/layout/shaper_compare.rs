//! 整形の新旧を突き合わせる道具（テスト専用）。
//!
//! 同じ文字列・同じ字体の一覧を、旧（今の整形）と新（作っている整形）で整形し、字形ごとに
//! （字体の面、字形の番号、前進幅のビット、文字の位置と長さ、旗）を比べて、最初に違う所を出す。
//! 入力は `corpus` が持つ。文字の種類の見本を、太さ・傾き・幅・縦横・機能の組み合わせで回す。
//!
//! 新の整形はまだ無いので、いまは「同じ整形を 2 度」と「わざと入れた違い」で、道具が違いを見つけることを
//! 確かめている。新しい整形ができたら、`compare_all` に旧と新の整形を渡す。
//! 違いは字形の列の最初の 1 か所を、入力の分類（`Input::class`）ごとにまとめて返す。

use super::{FamilyChoice, Glyph, RunStyle};
use crate::fonts::BOOK_FAMILY_MARKER;
use cosmic_text::FontSystem;
use std::collections::BTreeMap;

/// 字形 1 つの、比べる欄。字体の面は番号ではなく、面の名前（家族名・太さ・傾き）で書く。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct GlyphRecord {
    pub(super) face: String,
    pub(super) glyph_id: u16,
    pub(super) advance_bits: u32,
    pub(super) char_offset: u32,
    pub(super) char_len: u16,
    pub(super) flags: u32,
    pub(super) font_size_bits: u32,
    pub(super) weight: u16,
}

/// 整形の結果を、比べる欄にする。
pub(super) fn records(fs: &FontSystem, glyphs: &[Glyph]) -> Vec<GlyphRecord> {
    glyphs
        .iter()
        .map(|g| GlyphRecord {
            face: face_label(fs, g.font_id),
            glyph_id: g.glyph_id,
            advance_bits: g.advance.to_bits(),
            char_offset: g.char_offset,
            char_len: g.char_len,
            flags: g.flags.bits(),
            font_size_bits: g.font_size.to_bits(),
            weight: g.weight.0,
        })
        .collect()
}

/// 面の名前。本の字体は内部の家族名に依らず `book` と書く。
fn face_label(fs: &FontSystem, id: cosmic_text::fontdb::ID) -> String {
    let Some(face) = fs.db().face(id) else {
        return "?".to_string();
    };
    let family = if face.families.iter().any(|(n, _)| n == BOOK_FAMILY_MARKER) {
        "book".to_string()
    } else {
        face.families
            .first()
            .map_or_else(|| "?".to_string(), |(n, _)| n.clone())
    };
    format!(
        "{family}/{}/{:?}/{:?}",
        face.weight.0, face.style, face.stretch
    )
}

/// 最初に違う欄の位置と、その欄の名前と値。長さが違うときは、短い列の終わりで違う。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FirstDifference {
    pub(super) index: usize,
    pub(super) field: &'static str,
    pub(super) old: String,
    pub(super) new: String,
}

/// 2 つの字形の列で、最初に違う所。同じなら `None`。
pub(super) fn first_difference(
    old: &[GlyphRecord],
    new: &[GlyphRecord],
) -> Option<FirstDifference> {
    for (index, (a, b)) in old.iter().zip(new).enumerate() {
        let found = |field: &'static str, a: String, b: String| {
            Some(FirstDifference {
                index,
                field,
                old: a,
                new: b,
            })
        };
        if a.face != b.face {
            return found("face", a.face.clone(), b.face.clone());
        }
        if a.glyph_id != b.glyph_id {
            return found("glyph_id", a.glyph_id.to_string(), b.glyph_id.to_string());
        }
        if a.advance_bits != b.advance_bits {
            return found(
                "advance",
                format!(
                    "{:#010x} ({})",
                    a.advance_bits,
                    f32::from_bits(a.advance_bits)
                ),
                format!(
                    "{:#010x} ({})",
                    b.advance_bits,
                    f32::from_bits(b.advance_bits)
                ),
            );
        }
        if a.char_offset != b.char_offset {
            return found(
                "char_offset",
                a.char_offset.to_string(),
                b.char_offset.to_string(),
            );
        }
        if a.char_len != b.char_len {
            return found("char_len", a.char_len.to_string(), b.char_len.to_string());
        }
        if a.flags != b.flags {
            return found("flags", a.flags.to_string(), b.flags.to_string());
        }
        if a.font_size_bits != b.font_size_bits {
            return found(
                "font_size",
                f32::from_bits(a.font_size_bits).to_string(),
                f32::from_bits(b.font_size_bits).to_string(),
            );
        }
        if a.weight != b.weight {
            return found("weight", a.weight.to_string(), b.weight.to_string());
        }
    }
    (old.len() != new.len()).then(|| FirstDifference {
        index: old.len().min(new.len()),
        field: "length",
        old: old.len().to_string(),
        new: new.len().to_string(),
    })
}

/// 整形の入力 1 つ。
#[derive(Clone, Debug)]
pub(super) struct Input {
    /// 文字の種類などの分類（違いを分類ごとにまとめるため）。
    pub(super) class: &'static str,
    pub(super) text: String,
    pub(super) weight: u16,
    pub(super) italic: bool,
    /// CSS の `font-stretch` の割合（100 が標準）。
    pub(super) stretch: f32,
    pub(super) vertical: bool,
    /// `font-feature-settings`（4 文字の名前と値）。
    pub(super) features: Vec<(String, u32)>,
    pub(super) size: f32,
}

impl Input {
    /// 入力の `RunStyle`。字体の家族は呼ぶ側が決める。
    pub(super) fn style(&self, family: FamilyChoice) -> RunStyle {
        let mut style = RunStyle::from_computed(
            &crate::css::ComputedStyle::default(),
            &crate::LayoutSettings::default(),
            &[],
        );
        style.family = family.clone();
        style.fallback_family = family;
        style.weight = self.weight;
        style.italic = self.italic;
        style.font_stretch = self.stretch;
        style.font_features = self.features.clone();
        style
    }

    /// 違いを知らせるときの、入力の短い説明。
    pub(super) fn describe(&self) -> String {
        format!(
            "{} {:?} w{} {}{} {}{}",
            self.class,
            self.text.chars().take(12).collect::<String>(),
            self.weight,
            if self.italic { "italic " } else { "" },
            if (self.stretch - 100.0).abs() > 0.5 {
                format!("stretch{} ", self.stretch)
            } else {
                String::new()
            },
            if self.vertical {
                "vertical"
            } else {
                "horizontal"
            },
            if self.features.is_empty() {
                String::new()
            } else {
                format!(" {:?}", self.features)
            },
        )
    }
}

/// 文字の種類の見本。分類の名前と文字列。
pub(super) const SCRIPT_SAMPLES: &[(&str, &str)] = &[
    ("latin-accents", "Café déjà vu Åström naïve Ærø"),
    ("greek", "Ελληνικά αβγδ ΑΒΓΔ"),
    ("cyrillic", "Кириллица абвг ЁЖЗ"),
    ("arabic", "العربية مرحبا بالعالم ١٢٣"),
    ("hebrew", "עברית שלום עולם"),
    ("devanagari", "हिन्दी नमस्ते क्षत्र"),
    ("thai", "ภาษาไทย สวัสดี"),
    ("hangul", "한국어 안녕하세요"),
    ("kana", "ひらがな カタカナ ゐゑ ヰヱ ー"),
    ("kanji", "吾輩は猫である 漢字 骨直今 𠮷𩸽"),
    ("halfwidth-kana", "ｶﾀｶﾅ ﾊﾝｶｸ ﾞﾟ"),
    ("symbols", "※〒♪☆★→← ① ㈱ ℃ ‼ ⁉ …—"),
    ("emoji", "😀 👍🏽 👨‍👩‍👧 🇯🇵 ❤️ 1️⃣ 🎉"),
    (
        "combining",
        "e\u{301} a\u{308}\u{323} が ぱ か\u{3099} ま\u{309A}",
    ),
    (
        "variation-selectors",
        "葛\u{E0100} 辻\u{E0101} 𠮷\u{E0100} ☺\u{FE0E} ☺\u{FE0F}",
    ),
    ("latin-ligature", "office fi fl ffi AVATAR To"),
    ("mixed", "日本語 and English と 한국어 العربية 123"),
    ("controls", "a\u{1c}b\u{85}c\u{2028}d\u{ad}e\ttab"),
];

/// 整形の入力の一覧。文字の種類の見本を、太さ・傾き・幅・縦横・機能で回す。
pub(super) fn corpus() -> Vec<Input> {
    let mut inputs = Vec::new();
    let features: [&[(&str, u32)]; 3] = [
        &[],
        &[("palt", 1), ("kern", 0)],
        &[("liga", 0), ("vert", 1)],
    ];
    for (class, text) in SCRIPT_SAMPLES {
        for weight in [100, 400, 700, 900] {
            for italic in [false, true] {
                for stretch in [100.0, 75.0, 125.0] {
                    for vertical in [false, true] {
                        for feature in features {
                            inputs.push(Input {
                                class,
                                text: (*text).to_string(),
                                weight,
                                italic,
                                stretch,
                                vertical,
                                features: feature
                                    .iter()
                                    .map(|(t, v)| ((*t).to_string(), *v))
                                    .collect(),
                                size: 18.0,
                            });
                        }
                    }
                }
            }
        }
    }
    inputs
}

/// 旧と新の整形を全部の入力で突き合わせる。違った入力ごとに、最初の違いを返す
/// （分類ごとの件数は `by_class` で数える）。
pub(super) fn compare_all(
    inputs: &[Input],
    old: &mut dyn FnMut(&Input) -> Vec<GlyphRecord>,
    new: &mut dyn FnMut(&Input) -> Vec<GlyphRecord>,
) -> Vec<(usize, FirstDifference)> {
    inputs
        .iter()
        .enumerate()
        .filter_map(|(i, input)| first_difference(&old(input), &new(input)).map(|d| (i, d)))
        .collect()
}

/// 違いを分類ごとの件数にする。
pub(super) fn by_class(
    inputs: &[Input],
    differences: &[(usize, FirstDifference)],
) -> BTreeMap<&'static str, usize> {
    let mut counts = BTreeMap::new();
    for (i, _) in differences {
        *counts.entry(inputs[*i].class).or_insert(0) += 1;
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::shaper::Shaper;

    fn engine_fonts() -> FontSystem {
        let mut fs = FontSystem::new();
        fs.db_mut()
            .load_font_data(include_bytes!("../../tests/fonts/HayateTestSerif.ttf").to_vec());
        fs
    }

    /// 今の整形で、入力の字形を比べる欄にする。
    fn shape_old(fs: &mut FontSystem, input: &Input) -> Vec<GlyphRecord> {
        let glyphs = {
            let mut shaper = Shaper::new(fs);
            shaper.shape(
                &input.text,
                input.size,
                input.vertical,
                &input.style(FamilyChoice::Serif),
                0,
            )
        };
        records(fs, &glyphs)
    }

    /// 一部の入力だけを使う（全部だと時間がかかるので、分類ごとに先頭の組み合わせを何件か）。
    fn some_inputs() -> Vec<Input> {
        let mut taken: BTreeMap<&str, usize> = BTreeMap::new();
        corpus()
            .into_iter()
            .filter(|input| {
                let n = taken.entry(input.class).or_insert(0);
                *n += 1;
                *n % 37 == 1
            })
            .collect()
    }

    #[test]
    fn the_corpus_covers_every_script_and_every_axis() {
        let inputs = corpus();
        assert_eq!(inputs.len(), SCRIPT_SAMPLES.len() * 4 * 2 * 3 * 2 * 3);
        for class in [
            "latin-accents",
            "greek",
            "cyrillic",
            "arabic",
            "hebrew",
            "devanagari",
            "thai",
            "hangul",
            "kana",
            "kanji",
            "halfwidth-kana",
            "symbols",
            "emoji",
            "combining",
            "variation-selectors",
        ] {
            assert!(inputs.iter().any(|i| i.class == class), "{class}");
        }
        assert!(inputs.iter().any(|i| i.vertical) && inputs.iter().any(|i| i.italic));
        assert!(inputs.iter().any(|i| !i.features.is_empty()));
        assert!(inputs.iter().any(|i| (i.stretch - 75.0).abs() < 0.1));
    }

    /// 同じ整形を 2 度回すと、違いは 1 つも出ない（道具が偽の違いを出さない）。
    #[test]
    fn the_same_shaping_twice_has_no_difference() {
        let inputs = some_inputs();
        let mut a = engine_fonts();
        let mut b = engine_fonts();
        let differences = compare_all(
            &inputs,
            &mut |input| shape_old(&mut a, input),
            &mut |input| shape_old(&mut b, input),
        );
        let shown: Vec<String> = differences
            .iter()
            .map(|(i, d)| format!("{}: {d:?}", inputs[*i].describe()))
            .collect();
        assert!(differences.is_empty(), "{shown:#?}");
    }

    /// わざと入れた違いを、欄の名前と位置で見つける。
    #[test]
    fn a_planted_difference_is_found_by_field_and_index() {
        let mut fs = engine_fonts();
        let input = Input {
            class: "latin-accents",
            text: "Café au lait".to_string(),
            weight: 400,
            italic: false,
            stretch: 100.0,
            vertical: false,
            features: Vec::new(),
            size: 18.0,
        };
        let base = shape_old(&mut fs, &input);
        assert!(base.len() >= 8);
        assert_eq!(first_difference(&base, &base), None);
        let plant = |edit: &dyn Fn(&mut GlyphRecord)| {
            let mut changed = base.clone();
            edit(&mut changed[5]);
            first_difference(&base, &changed)
        };
        let field = |d: Option<FirstDifference>| d.map(|d| (d.index, d.field));
        assert_eq!(field(plant(&|g| g.glyph_id ^= 1)), Some((5, "glyph_id")));
        // 前進幅は 1 ビットの違いも見つける（浮動小数の計算の順が変わったとき）。
        assert_eq!(field(plant(&|g| g.advance_bits ^= 1)), Some((5, "advance")));
        assert_eq!(
            field(plant(&|g| g.char_offset += 1)),
            Some((5, "char_offset"))
        );
        assert_eq!(field(plant(&|g| g.char_len += 1)), Some((5, "char_len")));
        assert_eq!(field(plant(&|g| g.flags ^= 1)), Some((5, "flags")));
        assert_eq!(field(plant(&|g| g.face.push('x'))), Some((5, "face")));
        assert_eq!(field(plant(&|g| g.weight += 100)), Some((5, "weight")));
        assert_eq!(
            field(plant(&|g| g.font_size_bits ^= 1)),
            Some((5, "font_size"))
        );
        // いちばん前の違いを返す（後ろにも違いがあっても）。
        let mut two = base.clone();
        two[2].glyph_id ^= 1;
        two[6].advance_bits ^= 1;
        assert_eq!(field(first_difference(&base, &two)), Some((2, "glyph_id")));
        // 字形が増えた・減った。
        let mut shorter = base.clone();
        shorter.pop();
        let d = first_difference(&base, &shorter).expect("長さが違う");
        assert_eq!((d.index, d.field), (shorter.len(), "length"));
    }

    /// 違いは入力の分類ごとに数えられる。
    #[test]
    fn differences_are_counted_by_class() {
        let inputs = some_inputs();
        let mut a = engine_fonts();
        let mut b = engine_fonts();
        let differences = compare_all(
            &inputs,
            &mut |input| shape_old(&mut a, input),
            &mut |input| {
                let mut records = shape_old(&mut b, input);
                // 分類が arabic の入力だけ、最初の字形の前進幅をずらす。
                if input.class == "arabic" {
                    if let Some(first) = records.first_mut() {
                        first.advance_bits ^= 1;
                    }
                }
                records
            },
        );
        let counts = by_class(&inputs, &differences);
        assert_eq!(counts.keys().copied().collect::<Vec<_>>(), vec!["arabic"]);
        assert!(differences
            .iter()
            .all(|(_, d)| d.index == 0 && d.field == "advance"));
    }
}
