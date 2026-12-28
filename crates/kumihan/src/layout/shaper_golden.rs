//! 整形の控えとの突き合わせ（テスト専用）。
//!
//! 整形の結果を、字形ごとの欄（字体の面、字形の番号、前進幅のビット、文字と、その位置と長さ、縦組みで
//! 回すか、旗、描く位置のずれ）にして、全部の入力の分を FNV-1a 64 に通した値を、`tests/golden/shaping-corpus.tsv` の
//! 控えと比べる。FNV に通すのは、欄ごとに決めたバイト（`GlyphRecord::feed`）で、`Debug` の文字列ではない
//! （`char` などの `Debug` の書き方は Rust の版で変わるので、文字列から作った値は版で変わる）。控えは、cosmic-text で整形していたときの結果で、cosmic-text を外す前に書いた
//! （テスト用の字体の一覧で、文字の種類の見本を、太さ・傾き・幅・縦横・機能の組み合わせで回した全部）。
//! 入力は `corpus` が持つ。

use super::{FamilyChoice, Glyph, RunStyle};
use crate::fonts::{FontSystem, BOOK_FAMILY_MARKER};
/// 字形 1 つの、比べる欄。字体の面は番号ではなく、面の名前（家族名・太さ・傾きと幅の番号）で書く。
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
    /// 字形の元の文字。
    pub(super) ch: char,
    /// 縦組みの `“”` を 90 度回して描くか。
    pub(super) turned: bool,
    /// 描く位置のずれ（1/64 画素、右と下が正）。
    pub(super) offset: [i16; 2],
}

impl GlyphRecord {
    /// FNV-1a 64 に通すバイトを、欄ごとに決まった形で渡す。数は決まった幅の little endian、文字は
    /// `u32`、面の名前は長さ（`u32`）つきの UTF-8、真偽は 1 バイト。`Debug` の書き方や std の字の表に
    /// 頼らないので、Rust の版が変わっても値は変わらない。
    fn feed(&self, put: &mut impl FnMut(&[u8])) {
        put(&u32::try_from(self.face.len())
            .unwrap_or(u32::MAX)
            .to_le_bytes());
        put(self.face.as_bytes());
        put(&self.glyph_id.to_le_bytes());
        put(&self.advance_bits.to_le_bytes());
        put(&self.char_offset.to_le_bytes());
        put(&self.char_len.to_le_bytes());
        put(&self.flags.to_le_bytes());
        put(&self.font_size_bits.to_le_bytes());
        put(&self.weight.to_le_bytes());
        put(&u32::from(self.ch).to_le_bytes());
        put(&[u8::from(self.turned)]);
        for axis in self.offset {
            put(&axis.to_le_bytes());
        }
    }
}

/// 字形の列の FNV-1a 64。字形の数、そのあとに字形ごとの欄（`GlyphRecord::feed`）を通す。
pub(super) fn fnv(records: &[GlyphRecord]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut put = |bytes: &[u8]| {
        for &byte in bytes {
            h ^= u64::from(byte);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    put(&(records.len() as u64).to_le_bytes());
    for record in records {
        record.feed(&mut put);
    }
    h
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
            ch: g.ch,
            turned: g.turned,
            offset: g.offset,
        })
        .collect()
}

/// 面の名前。本の字体は内部の家族名に依らず `book` と書く。
fn face_label(fs: &FontSystem, id: fontdb::ID) -> String {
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
    // 傾きと幅は、`Debug` の名前でなく番号で書く（名前の書き方に頼らない）。
    let style = match face.style {
        fontdb::Style::Normal => 0,
        fontdb::Style::Italic => 1,
        fontdb::Style::Oblique => 2,
    };
    let stretch = match face.stretch {
        fontdb::Stretch::UltraCondensed => 1,
        fontdb::Stretch::ExtraCondensed => 2,
        fontdb::Stretch::Condensed => 3,
        fontdb::Stretch::SemiCondensed => 4,
        fontdb::Stretch::Normal => 5,
        fontdb::Stretch::SemiExpanded => 6,
        fontdb::Stretch::Expanded => 7,
        fontdb::Stretch::ExtraExpanded => 8,
        fontdb::Stretch::UltraExpanded => 9,
    };
    format!("{family}/{}/{style}/{stretch}", face.weight.0)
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
            &Default::default(),
        );
        std::sync::Arc::make_mut(&mut style.shape).family = family.clone();
        std::sync::Arc::make_mut(&mut style.shape).fallback_family = family;
        std::sync::Arc::make_mut(&mut style.shape).weight = self.weight;
        std::sync::Arc::make_mut(&mut style.shape).italic = self.italic;
        std::sync::Arc::make_mut(&mut style.shape).font_stretch = self.stretch;
        std::sync::Arc::make_mut(&mut style.shape).font_features = self.features.clone();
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
    (
        "ascii-punctuation",
        "a-(b) x/(y) [p]-[q] (a)(b) f(x)!=y \"-\" ->> |> <= :: ... ?! @# 50%-(z)",
    ),
    ("mixed", "日本語 and English と 한국어 العربية 123"),
    ("controls", "a\u{1c}b\u{85}c\u{2028}d\u{ad}e\ttab"),
    ("newlines", "ab\ncd\r\nef\n\rgh\rij\n\n日本\n"),
    ("tabs", "a\tb\t\tc 日\t本\t\t\tx\tعربي\tabc"),
    (
        "rtl-lines",
        "abc العربية def\nעברית abc 123\n\nمرحبا (بالعالم) [x] 12.5%\tعربي",
    ),
    ("rtl-first", "العربية abc 日本語 עברית\nabc"),
    (
        "bidi-marks",
        "a\u{200f}b\u{200e}ع\u{202b}x\u{202c}y\u{2067}ع1\u{2069} \u{061c}!",
    ),
    (
        "zero-advance",
        "a\u{200b}b\u{200d}\u{200c}c \u{feff}d\u{2060}e\u{0301}\u{0300} \u{200b}",
    ),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::shaper::Shaper;

    /// テスト用の字体だけを持つ字体の一覧（OS の字体は使わない）。総称の家族（serif・sans-serif・
    /// monospace）は、テスト用の字体に向ける。
    fn engine_fonts() -> FontSystem {
        let mut db = fontdb::Database::new();
        crate::test_faces::install(&mut db);
        db.load_font_data(include_bytes!("../../tests/fonts/HayateTestSerif.ttf").to_vec());
        db.set_serif_family("HayateTestSerif");
        db.set_sans_serif_family("HayateTestSerif");
        db.set_monospace_family("HayateTestSerif");
        // 控えは Linux などの表（`Os::Unix`）で取った。Windows・macOS の表には別の家族（`Segoe UI` など）が
        // あり、合成の面にも同じ名前の家族があるので、動いている OS の表で整形すると別の面が選ばれる。
        // どの OS で動かしても、同じ表で整形する。
        crate::fonts::new_font_system("ja".to_string(), db).with_os(crate::font_order::Os::Unix)
    }

    /// 入力の字形を、比べる欄にする。
    fn shape(fs: &mut FontSystem, input: &Input) -> Vec<GlyphRecord> {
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

    const GOLDEN: &str = include_str!("../../tests/golden/shaping-corpus.tsv");

    /// 全部の入力（右から左・改行・タブ・区切り・前進幅 0・縦組み・機能・幅・可変の太さ・傾きを含む）の
    /// 整形が、控えと字形ごとの欄まで同じ。控えは cosmic-text で整形していたときに取り、そのあとに変えた
    /// 規則（前進幅の無い字形は送らない、まとまりの中は親の字を先にする）の分は書き直してある。
    #[test]
    fn the_shaping_equals_the_recorded_shaping_of_cosmic_text() {
        let inputs = corpus();
        let mut fs = engine_fonts();
        // 控えを意図して変えるとき（harfrust を上げた、テスト用の字体や `test_faces` の一覧を変えた）は、
        // `HAYATE_UPDATE_GOLDEN=1 cargo test ... the_shaping_equals` で控えを書き直す。書き直した差分を
        // 見て、変わった入力が意図したものだけであることを確かめてから、コミットする。
        if std::env::var_os("HAYATE_UPDATE_GOLDEN").is_some() {
            let mut text = String::new();
            for (i, input) in inputs.iter().enumerate() {
                text.push_str(&format!(
                    "{i}\t{}\t{:016x}\n",
                    input.class,
                    fnv(&shape(&mut fs, input))
                ));
            }
            let path = concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/golden/shaping-corpus.tsv"
            );
            std::fs::write(path, text).expect("控えを書く");
            return;
        }
        let lines: Vec<&str> = GOLDEN.lines().collect();
        assert_eq!(lines.len(), inputs.len());
        let mut wrong = Vec::new();
        let mut detail = String::new();
        for (i, (input, line)) in inputs.iter().zip(&lines).enumerate() {
            let records = shape(&mut fs, input);
            let expected = format!("{i}\t{}\t{:016x}", input.class, fnv(&records));
            if expected != *line {
                wrong.push(format!("{}: {expected} / {line}", input.describe()));
                // 落ちた入力の字形の列（先頭の 3 つの入力）。何が変わったかを見るため。
                if wrong.len() <= 3 {
                    detail.push_str(&format!("{}\n", input.describe()));
                    for record in &records {
                        detail.push_str(&format!("    {record:?}\n"));
                    }
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "{} 件が控えと違う（意図した変更なら HAYATE_UPDATE_GOLDEN=1 で控えを書き直す）{:#?}\n{detail}",
            wrong.len(),
            &wrong[..wrong.len().min(10)]
        );
        // 約物 2 つの間の切れ目の探りの整形も通った。
        assert!(super::super::native_shaper::PROBES.load(std::sync::atomic::Ordering::Relaxed) > 0);
    }

    /// 右から左の字は画面の左から右の順（文字の位置が逆に並ぶ）に出る。タブは空白より広く、
    /// 区切りまで伸びる。行は改行（`\n`・`\r\n`）で分かれて、文字の位置は文字列の中のものになる。
    #[test]
    fn the_shaping_reorders_right_to_left_and_stretches_tabs() {
        let mut fs = engine_fonts();
        let mut input = Input {
            class: "rtl-lines",
            text: "abc עבר def".to_string(),
            weight: 400,
            italic: false,
            stretch: 100.0,
            vertical: false,
            features: Vec::new(),
            size: 18.0,
        };
        let glyphs = shape(&mut fs, &input);
        let offsets: Vec<u32> = glyphs.iter().map(|g| g.char_offset).collect();
        assert_eq!(
            offsets,
            vec![0, 1, 2, 3, 6, 5, 4, 7, 8, 9, 10],
            "{offsets:?}"
        );
        input.text = "ab\tc".to_string();
        let glyphs = shape(&mut fs, &input);
        assert_eq!(glyphs.len(), 4);
        let space = shape(
            &mut fs,
            &Input {
                text: " ".to_string(),
                ..input.clone()
            },
        );
        let tab = f32::from_bits(glyphs[2].advance_bits);
        assert!(tab > f32::from_bits(space[0].advance_bits), "{tab}");
        input.text = "x\ny\r\nz".to_string();
        let offsets: Vec<u32> = shape(&mut fs, &input)
            .iter()
            .map(|g| g.char_offset)
            .collect();
        assert_eq!(offsets, vec![0, 2, 5]);
    }

    /// 等幅の指定（`font_order` の等幅の道）を通す入力。総称の `monospace` が指す家族の、指定の太さの
    /// 面で組まれ、その面に無い字（アラビア文字）は次の面に回る。
    #[test]
    fn the_monospace_request_takes_the_monospace_face_of_its_weight() {
        let mut db = fontdb::Database::new();
        crate::test_faces::install(&mut db);
        db.set_monospace_family("Noto Sans Mono");
        let mut fs = crate::fonts::new_font_system("ja".to_string(), db);
        for (text, weight, face) in [
            ("abc 123", 400, "Noto Sans Mono/400"),
            ("fn main() {}", 700, "Noto Sans Mono/700"),
            ("見る abc", 400, "Noto Sans Mono/400"),
        ] {
            let input = Input {
                class: "mono",
                text: text.to_string(),
                weight,
                italic: false,
                stretch: 100.0,
                vertical: false,
                features: Vec::new(),
                size: 18.0,
            };
            let glyphs = {
                let mut shaper = Shaper::new(&mut fs);
                shaper.shape(
                    &input.text,
                    input.size,
                    false,
                    &input.style(FamilyChoice::Monospace),
                    0,
                )
            };
            let records = records(&fs, &glyphs);
            assert!(!records.is_empty(), "{text:?}");
            for record in &records {
                assert!(record.face.starts_with(face), "{text:?} {record:?}");
                assert_ne!(record.glyph_id, 0, "{text:?} {record:?}");
            }
        }
        // 等幅の面に無い字（アラビア文字）は、次の面（アラビア文字の面）で組まれる。
        let glyphs = {
            let mut shaper = Shaper::new(&mut fs);
            shaper.shape(
                "\u{628}",
                18.0,
                false,
                &Input {
                    class: "mono",
                    text: String::new(),
                    weight: 400,
                    italic: false,
                    stretch: 100.0,
                    vertical: false,
                    features: Vec::new(),
                    size: 18.0,
                }
                .style(FamilyChoice::Monospace),
                0,
            )
        };
        let records = records(&fs, &glyphs);
        assert!(
            records
                .iter()
                .all(|r| r.face.starts_with("Noto Sans Arabic")),
            "{records:?}"
        );
    }

    #[test]
    fn the_corpus_covers_every_script_and_every_axis() {
        let inputs = corpus();
        assert_eq!(inputs.len(), SCRIPT_SAMPLES.len() * 4 * 2 * 3 * 2 * 3);
        for (class, _) in SCRIPT_SAMPLES {
            assert!(inputs.iter().any(|i| i.class == *class), "{class}");
        }
        assert!(inputs.iter().any(|i| i.vertical) && inputs.iter().any(|i| i.italic));
        assert!(inputs.iter().any(|i| !i.features.is_empty()));
        assert!(inputs.iter().any(|i| (i.stretch - 75.0).abs() < 0.1));
        assert!(inputs.iter().any(|i| i.italic && i.stretch < 100.0));
        assert!(inputs.iter().any(|i| i.weight == 900 && i.italic));
    }

    /// `records` は、整形の結果の字形の欄を全部写す（写し忘れがあれば、ここで落ちる）。
    #[test]
    fn records_copies_every_compared_field() {
        let fs = engine_fonts();
        let id = fs.db().faces().next().expect("面がある").id;
        let glyph = Glyph {
            font_id: id,
            glyph_id: 7,
            font_size: 18.5,
            weight: fontdb::Weight(700),
            flags: crate::fonts::GlyphFlags::FAKE_ITALIC,
            advance: 9.25,
            color: [1, 2, 3, 4],
            deco: None,
            char_offset: 11,
            char_len: 2,
            ch: '“',
            annotation: false,
            turned: true,
            joined: false,
            marks: Default::default(),
            wrap: crate::layout::word_joins::WordWrap::Normal,
            offset: [0, 0],
            effects: None,
            z_index: 0,
        };
        let got = records(&fs, std::slice::from_ref(&glyph));
        assert_eq!(got.len(), 1);
        let r = &got[0];
        assert_eq!(r.glyph_id, 7);
        assert_eq!(r.advance_bits, 9.25f32.to_bits());
        assert_eq!(r.char_offset, 11);
        assert_eq!(r.char_len, 2);
        assert_eq!(r.flags, crate::fonts::GlyphFlags::FAKE_ITALIC.bits());
        assert_eq!(r.font_size_bits, 18.5f32.to_bits());
        assert_eq!(r.weight, 700);
        assert_eq!(r.ch, '“');
        assert!(r.turned);
        assert!(r.face.contains('/'));
        // 欄を 1 つずつ変えた字形は、records のあとでも、違う値の列になる（FNV の値が変わる）。
        let base = fnv(&got);
        let differs = |edit: &dyn Fn(&mut Glyph)| {
            let mut other = glyph.clone();
            edit(&mut other);
            fnv(&records(&fs, &[other])) != base
        };
        assert!(differs(&|g| g.glyph_id = 8));
        assert!(differs(&|g| g.advance = 9.5));
        assert!(differs(&|g| g.char_offset = 12));
        assert!(differs(&|g| g.char_len = 3));
        assert!(differs(&|g| g.flags = crate::fonts::GlyphFlags::empty()));
        assert!(differs(&|g| g.font_size = 19.0));
        assert!(differs(&|g| g.weight = fontdb::Weight(400)));
        assert!(differs(&|g| g.ch = '”'));
        assert!(differs(&|g| g.turned = false));
        let other_face = fs
            .db()
            .faces()
            .map(|face| face.id)
            .find(|other| *other != id && face_label(&fs, *other) != r.face)
            .expect("a second face with its own label");
        assert!(differs(&|g| g.font_id = other_face));
    }
}
