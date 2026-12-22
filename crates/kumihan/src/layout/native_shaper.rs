//! 整形。属性 1 つの文字列を、行（`\r`・`\n` の区切り）ごとに、向きの規則（UAX #9）で区間に分け、
//! 語に分け、字体の候補の順に整形して、画面の左から右の順の字形にする。右から左・タブを含む。
//!
//! 手順:
//! 0. 文字列を `\r`・`\n` で行に分ける（`\r\n`・`\n\r` は 1 つの行末）。行ごとに `unicode_bidi` で段落の向きと
//!    文字ごとの水準を決め（`adjust_levels`、行末の空白などを段落の水準に戻す L1）、水準が同じ続きを
//!    区間にして、次の 1〜3 を区間ごとに行う。行の向きと区間の向きが違う区間は、語の並びを逆にする。
//!    行が右から左なら、語の中の字形を逆にする。区間は L2 の規則で並べ替え、行が右から左なら逆の順に
//!    出す。タブは空白として整形し、前進幅を「空白の前進幅 × タブ幅（8）」の区切りまで伸ばす。
//! 1. 語に分ける。`unicode_linebreak::linebreaks` の切れ目ごとに語を作り、末尾の空白は 1 文字ずつ
//!    空白の語にする。切れ目が ASCII 約物 2 つの間のときは、その 2 文字を整形して合字か文脈による
//!    代替が起きるなら切らない（探りの整形）。
//! 2. 語ごとに、語に出てくる文字種（Common・Inherited・Latin・Unknown を除く）を集め、候補の順の
//!    最初の面で整形する。字形番号 0 の字は、次の候補で整形し直して差し替える。
//! 3. 字形の前進幅は `x_advance / units_per_em` に字の大きさを掛けた値。面が斜体でなく指定が
//!    斜体なら `FAKE_ITALIC` を足す。字形の終わりは、次の字形の始まり。
//!
//! 字形の番号が 16 ビットに収まらない字体（壊れた字体）の字形は、無いものとして扱い、次の候補で組む。
//! 整形の結果は、cosmic-text で整形していたときの結果と同じ（`shaper_golden` の控えと突き合わせる）。
//! 右から左の整形のうち、harfrust 0.5.2（cosmic-text が使っていた版）と 0.16.2 とで出力が違う
//! 場合（同じ cluster の字形の順と、対の字間調整が付く字形）は、HarfBuzz の今の出力と同じ 0.16.2 に従う。

use crate::font_order::Request;
use crate::fonts::{Face, FontSystem, GlyphFlags};
use fontdb::{Family, Stretch, Style, Weight, ID};
use unicode_script::{Script, UnicodeScript};

/// 探りの整形をした回数（テストで、探りの道を通ったことを確かめる）。
#[cfg(test)]
pub(super) static PROBES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// 整形した字形 1 つ（行の中の位置は、バイトで数える）。
#[derive(Clone, Debug)]
pub(super) struct RawGlyph {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) font_id: ID,
    pub(super) glyph_id: u16,
    pub(super) font_weight: Weight,
    pub(super) cache_key_flags: GlyphFlags,
    pub(super) font_size: f32,
    /// 字形の前進幅（画素）。`x_advance / units_per_em` に字の大きさを掛けた値。
    pub(super) w: f32,
}

/// 整形した字形と、em に対する前進幅（タブの前進幅を伸ばすために覚える）。
#[derive(Clone, Debug)]
struct Sg {
    glyph: RawGlyph,
    x_advance: f32,
}

/// 語。
struct Word {
    glyphs: Vec<Sg>,
}

/// 同じ水準の字の続きを整形した区間。
struct Span {
    level: unicode_bidi::Level,
    words: Vec<Word>,
}

/// 整形の指定。
pub(super) struct Spec<'a> {
    /// 字の大きさ（画素）。
    pub(super) size: f32,
    pub(super) family: Family<'a>,
    pub(super) weight: Weight,
    pub(super) stretch: Stretch,
    pub(super) style: Style,
    /// 字体の機能（4 文字の名前と値）。
    pub(super) features: &'a [([u8; 4], u32)],
    /// 本の字体の印（総当たりで選ばない家族）。
    pub(super) extra_forbidden: &'a [&'a str],
}

/// 整形の状態（今は持つものが無い。読み込んだ面は `FontSystem` が覚える）。
#[derive(Default)]
pub(super) struct NativeShaper;

impl NativeShaper {
    /// 文字列を整形する。`\r`・`\n` で行に分け、字形の位置は文字列の中のバイトで返す。
    /// 字形は、行ごとに、画面の左から右の順に並べる。
    pub(super) fn shape_line(
        &mut self,
        fs: &mut FontSystem,
        text: &str,
        spec: &Spec<'_>,
    ) -> Vec<RawGlyph> {
        let mut out = Vec::new();
        let mut start = 0;
        while start <= text.len() {
            let rest = &text[start..];
            let (end, ending) = match rest.find(['\r', '\n']) {
                Some(i) => {
                    let after = &rest[i..];
                    let ending = if after.starts_with("\r\n") || after.starts_with("\n\r") {
                        2
                    } else {
                        1
                    };
                    (start + i, ending)
                }
                None => (text.len(), 0),
            };
            let line = &text[start..end];
            let before = out.len();
            self.shape_one_line(fs, line, spec, &mut out);
            for glyph in &mut out[before..] {
                glyph.start += start;
                glyph.end += start;
            }
            if ending == 0 {
                break;
            }
            start = end + ending;
        }
        out
    }

    /// 1 行（改行を含まない）を整形して、画面の左から右の順に `out` へ足す。
    fn shape_one_line(
        &mut self,
        fs: &mut FontSystem,
        line: &str,
        spec: &Spec<'_>,
        out: &mut Vec<RawGlyph>,
    ) {
        let bidi = unicode_bidi::BidiInfo::new(line, None);
        let rtl = bidi.paragraphs.first().is_some_and(|p| p.level.is_rtl());
        let mut spans: Vec<Span> = Vec::new();
        for para_info in &bidi.paragraphs {
            let line_rtl = para_info.level.is_rtl();
            let line_range = para_info.range.clone();
            let levels = adjust_levels(&unicode_bidi::Paragraph::new(&bidi, para_info));
            let mut start = line_range.start;
            let mut run_level = levels[start];
            for (i, &new_level) in levels
                .iter()
                .enumerate()
                .take(line_range.end)
                .skip(start + 1)
            {
                if new_level != run_level {
                    spans.push(self.shape_span(fs, line, start..i, line_rtl, run_level, spec));
                    start = i;
                    run_level = new_level;
                }
            }
            spans.push(self.shape_span(fs, line, start..line_range.end, line_rtl, run_level, spec));
        }
        // タブは空白として整形してあるので、前進幅は空白と同じ。区切りまで伸ばす。
        let mut x = 0.0f32;
        for span in &mut spans {
            for word in &mut span.words {
                for sg in &mut word.glyphs {
                    if line.get(sg.glyph.start..sg.glyph.end) == Some("\t") {
                        let tab_x_advance = f32::from(TAB_WIDTH) * sg.x_advance;
                        let tab_stop = ((x / tab_x_advance).floor() + 1.0) * tab_x_advance;
                        sg.x_advance = tab_stop - x;
                    }
                    x += sg.x_advance;
                }
            }
        }
        // 区間（空でないもの）を L2 の規則で並べ替え、行が右から左なら逆の順に出す。
        let ranges: Vec<usize> = (0..spans.len())
            .filter(|&i| !spans[i].words.is_empty())
            .collect();
        let levels: Vec<unicode_bidi::Level> = ranges.iter().map(|&i| spans[i].level).collect();
        let mut order = reorder(&levels);
        if rtl {
            order.reverse();
        }
        for position in order {
            for word in &spans[ranges[position]].words {
                for sg in &word.glyphs {
                    let mut glyph = sg.glyph.clone();
                    glyph.w = spec.size.mul_add(sg.x_advance, 0.0);
                    out.push(glyph);
                }
            }
        }
    }

    /// 同じ水準の区間を、語に分けて整形する。
    fn shape_span(
        &mut self,
        fs: &mut FontSystem,
        line: &str,
        span_range: std::ops::Range<usize>,
        line_rtl: bool,
        level: unicode_bidi::Level,
        spec: &Spec<'_>,
    ) -> Span {
        let span = &line[span_range.clone()];
        let mut words: Vec<Word> = Vec::new();
        let mut start_word = 0;
        for (end_lb, _) in unicode_linebreak::linebreaks(span) {
            if end_lb > 0
                && end_lb < span.len()
                && self.probe_keeps_together(fs, span, end_lb, spec)
            {
                continue;
            }
            let mut start_lb = end_lb;
            for (i, c) in span[start_word..end_lb].char_indices().rev() {
                if c.is_whitespace() {
                    start_lb = start_word + i;
                } else {
                    break;
                }
            }
            if start_word < start_lb {
                let range = span_range.start + start_word..span_range.start + start_lb;
                words.push(Word {
                    glyphs: self.shape_word(fs, line, range, level.is_rtl(), spec),
                });
            }
            if start_lb < end_lb {
                for (i, c) in span[start_lb..end_lb].char_indices() {
                    let from = span_range.start + start_lb + i;
                    words.push(Word {
                        glyphs: self.shape_word(
                            fs,
                            line,
                            from..from + c.len_utf8(),
                            level.is_rtl(),
                            spec,
                        ),
                    });
                }
            }
            start_word = end_lb;
        }
        // 行が右から左なら、語の中の字形を逆にする。行と向きが違う区間は、語の並びを逆にする。
        if line_rtl {
            for word in &mut words {
                word.glyphs.reverse();
            }
        }
        if line_rtl != level.is_rtl() {
            words.reverse();
        }
        Span { level, words }
    }

    /// 約物 2 つの間の切れ目で、その 2 文字が合字になるか、文脈によって別の字形になるか。
    fn probe_keeps_together(
        &mut self,
        fs: &mut FontSystem,
        line: &str,
        at: usize,
        spec: &Spec<'_>,
    ) -> bool {
        let (Some(c1), Some(c2)) = (line[..at].chars().last(), line[at..].chars().next()) else {
            return false;
        };
        if !(c1.is_ascii_punctuation() && c2.is_ascii_punctuation()) {
            return false;
        }
        #[cfg(test)]
        PROBES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let probe = format!("{c1}{c2}");
        let candidates = self.candidates(fs, spec, &[], &probe);
        let Some(face) = candidates.iter().find_map(|id| fs.face(id, spec.weight.0)) else {
            return false;
        };
        let (glyphs, _) = shape_with_face(&face, &probe, 0, probe.len(), false, spec);
        if glyphs.len() < probe.chars().count() {
            return true;
        }
        if glyphs.len() == probe.chars().count() {
            let shaper = harfrust::ShaperFont::new(&face.font);
            for (sg, c) in glyphs.iter().zip(probe.chars()) {
                let standard = shaper
                    .nominal_glyph(c as u32)
                    .map_or(0, |id| id.to_u32() as u16);
                if sg.glyph.glyph_id != standard {
                    return true;
                }
            }
        }
        false
    }

    fn candidates(
        &self,
        fs: &mut FontSystem,
        spec: &Spec<'_>,
        scripts: &[Script],
        word: &str,
    ) -> crate::font_order::Order {
        fs.candidates(
            spec.extra_forbidden,
            &Request {
                family: spec.family,
                weight: spec.weight,
                stretch: spec.stretch,
                style: spec.style,
            },
            scripts,
            word,
        )
    }

    /// 語を整形して、字形を返す。
    fn shape_word(
        &mut self,
        fs: &mut FontSystem,
        line: &str,
        range: std::ops::Range<usize>,
        rtl: bool,
        spec: &Spec<'_>,
    ) -> Vec<Sg> {
        let mut out: Vec<Sg> = Vec::new();
        let mut scripts: Vec<Script> = Vec::new();
        for c in line[range.clone()].chars() {
            match c.script() {
                Script::Common | Script::Inherited | Script::Latin | Script::Unknown => (),
                script => {
                    if !scripts.contains(&script) {
                        scripts.push(script);
                    }
                }
            }
        }
        let candidates = self.candidates(fs, spec, &scripts, &line[range.clone()]);
        let mut faces = candidates
            .iter()
            .filter_map(|id| fs.face(id, spec.weight.0).map(|face| (id, face)));
        let Some((_, first)) = faces.next() else {
            return out;
        };
        let (glyphs, mut missing) =
            shape_with_face(&first, line, range.start, range.end, rtl, spec);
        out.extend(glyphs);
        while !missing.is_empty() {
            let Some((_, face)) = faces.next() else {
                break;
            };
            let (mut fallback, fb_missing) =
                shape_with_face(&face, line, range.start, range.end, rtl, spec);
            let mut fb_i = 0;
            while fb_i < fallback.len() {
                let start = fallback[fb_i].glyph.start;
                let end = fallback[fb_i].glyph.end;
                if !missing.contains(&start) || fb_missing.contains(&start) {
                    fb_i += 1;
                    continue;
                }
                let mut missing_i = 0;
                while missing_i < missing.len() {
                    if missing[missing_i] >= start && missing[missing_i] < end {
                        missing.remove(missing_i);
                    } else {
                        missing_i += 1;
                    }
                }
                let mut i = 0;
                while i < out.len() {
                    if out[i].glyph.start >= start && out[i].glyph.end <= end {
                        break;
                    }
                    i += 1;
                }
                while i < out.len() {
                    if out[i].glyph.start >= start && out[i].glyph.end <= end {
                        out.remove(i);
                    } else {
                        break;
                    }
                }
                while fb_i < fallback.len() {
                    if fallback[fb_i].glyph.start >= start && fallback[fb_i].glyph.end <= end {
                        let glyph = fallback.remove(fb_i);
                        out.insert(i, glyph);
                        i += 1;
                    } else {
                        break;
                    }
                }
            }
        }
        out
    }
}

/// タブの幅（空白の何個分か）。
const TAB_WIDTH: u16 = 8;

/// 文字ごとの水準のうち、行の終わりの空白などを段落の水準に戻す（UAX #9 の L1）。
/// 行末の空白などを段落の水準に戻す（段落の区切りの表明は置かない）。
fn adjust_levels(para: &unicode_bidi::Paragraph<'_, '_>) -> Vec<unicode_bidi::Level> {
    use unicode_bidi::BidiClass::{B, BN, FSI, LRE, LRI, LRO, PDF, PDI, RLE, RLI, RLO, S, WS};
    let text = para.info.text;
    let mut levels = para.info.levels.clone();
    let line_classes = &para.info.original_classes[..];
    let line_levels = &mut levels[..];
    let mut reset_from: Option<usize> = Some(0);
    let mut reset_to: Option<usize> = None;
    for (i, c) in text.char_indices() {
        match line_classes[i] {
            RLE | LRE | RLO | LRO | PDF | BN => {}
            B | S => {
                reset_to = Some(i + c.len_utf8());
                if reset_from.is_none() {
                    reset_from = Some(i);
                }
            }
            WS | FSI | LRI | RLI | PDI => {
                if reset_from.is_none() {
                    reset_from = Some(i);
                }
            }
            _ => {
                reset_from = None;
            }
        }
        if let (Some(from), Some(to)) = (reset_from, reset_to) {
            for level in &mut line_levels[from..to] {
                *level = para.para.level;
            }
            reset_from = None;
            reset_to = None;
        }
    }
    if let Some(from) = reset_from {
        for level in &mut line_levels[from..] {
            *level = para.para.level;
        }
    }
    levels
}

/// 区間の水準から、画面の左から右の並びになる区間の番号の順を返す（UAX #9 の L2）。
/// 水準の列の並べ替え。
fn reorder(line: &[unicode_bidi::Level]) -> Vec<usize> {
    let count = line.len();
    if count == 0 {
        return Vec::new();
    }
    let mut elements: Vec<usize> = (0..count).collect();
    let mut min_level = line[0];
    let mut max_level = line[0];
    for &level in &line[1..] {
        min_level = min_level.min(level);
        max_level = max_level.max(level);
    }
    let Ok(min_level) = min_level.new_lowest_ge_rtl() else {
        return elements;
    };
    while max_level >= min_level {
        let mut seq_start = 0;
        while seq_start < count {
            if line[elements[seq_start]] < max_level {
                seq_start += 1;
                continue;
            }
            let mut seq_end = seq_start + 1;
            while seq_end < count {
                if line[elements[seq_end]] < max_level {
                    break;
                }
                seq_end += 1;
            }
            elements[seq_start..seq_end].reverse();
            seq_start = seq_end;
        }
        if max_level.lower(1).is_err() {
            break;
        }
    }
    elements
}

/// `line[start_run..end_run]` を `face` で整形する。字形番号 0 の字の位置（行の中のバイト）も返す。
fn shape_with_face(
    face: &Face,
    line: &str,
    start_run: usize,
    end_run: usize,
    rtl: bool,
    spec: &Spec<'_>,
) -> (Vec<Sg>, Vec<usize>) {
    let run = &line[start_run..end_run];
    let mut buffer = BUFFER.with(|b| b.take()).unwrap_or_default();
    buffer.set_direction(if rtl {
        harfrust::Direction::RightToLeft
    } else {
        harfrust::Direction::LeftToRight
    });
    if run.contains('\t') {
        buffer.push_str(&run.replace('\t', " "));
    } else {
        buffer.push_str(run);
    }
    buffer.guess_segment_properties();
    let features: Vec<harfrust::Feature> = spec
        .features
        .iter()
        .map(|(tag, value)| harfrust::Feature::new(harfrust::Tag::new(tag), *value, 0..usize::MAX))
        .collect();
    let plan = face.plan(
        buffer.direction(),
        buffer.script(),
        buffer.language(),
        &features,
    );
    let shaper = harfrust::ShaperFont::new(&face.font);
    if harfrust::shape(
        &shaper,
        &mut buffer,
        harfrust::ShapeOptions::new()
            .features(&features)
            .plan(Some(&plan)),
    )
    .is_err()
    {
        return (Vec::new(), Vec::new());
    }
    let infos = buffer.glyph_infos();
    let positions = buffer.glyph_positions();
    let fake_italic =
        !face.italic_or_oblique && (spec.style == Style::Italic || spec.style == Style::Oblique);
    let flags = if fake_italic {
        GlyphFlags::FAKE_ITALIC
    } else {
        GlyphFlags::empty()
    };
    let mut missing = Vec::new();
    let mut glyphs: Vec<Sg> = Vec::with_capacity(infos.len());
    for (info, position) in infos.iter().zip(positions.iter()) {
        let start = start_run + info.cluster as usize;
        // 字形の番号が 16 ビットに収まらない字体（壊れた字体）の字形は、無いものとして扱う。
        let glyph_id = u16::try_from(info.glyph_id).unwrap_or(0);
        if glyph_id == 0 {
            missing.push(start);
        }
        glyphs.push(Sg {
            glyph: RawGlyph {
                start,
                end: end_run,
                font_id: face.id,
                glyph_id,
                font_weight: spec.weight,
                cache_key_flags: flags,
                font_size: spec.size,
                w: 0.0,
            },
            x_advance: position.x_advance as f32 / face.units_per_em,
        });
    }
    // 字形の終わりは、次の字形の始まり（右から左では、前の字形の始まり）。
    if rtl {
        for i in 1..glyphs.len() {
            let next_start = glyphs[i - 1].glyph.start;
            let next_end = glyphs[i - 1].glyph.end;
            let prev = &mut glyphs[i].glyph;
            prev.end = if prev.start == next_start {
                next_end
            } else {
                next_start
            };
        }
    } else {
        for i in (1..glyphs.len()).rev() {
            let next_start = glyphs[i].glyph.start;
            let next_end = glyphs[i].glyph.end;
            let prev = &mut glyphs[i - 1].glyph;
            prev.end = if prev.start == next_start {
                next_end
            } else {
                next_start
            };
        }
    }
    // 次の語で使い回す（大きくなりすぎた入れ物は持ち続けない）。
    if infos.len() <= BUFFER_KEEP_GLYPHS {
        let mut buffer = buffer;
        buffer.clear();
        BUFFER.with(|b| b.set(Some(buffer)));
    }
    (glyphs, missing)
}

/// 使い回す入れ物に残す字形の数の上限。
const BUFFER_KEEP_GLYPHS: usize = 4096;

thread_local! {
    /// この実行の流れで使い回す、整形の入れ物（1 つだけ持つ）。
    static BUFFER: std::cell::Cell<Option<harfrust::Buffer>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
mod tests {
    use super::super::shaper::Shaper;
    use super::super::{FamilyChoice, RunStyle};
    use crate::fonts::FontSystem;

    const BROKEN: &[u8] = include_bytes!("../../tests/regress/glyph-id-over-u16.ttf");

    fn fonts_with_broken_font() -> (FontSystem, String) {
        let mut db = fontdb::Database::new();
        crate::test_faces::install(&mut db);
        db.load_font_data(include_bytes!("../../tests/fonts/HayateTestSerif.ttf").to_vec());
        db.set_serif_family("HayateTestSerif");
        let before = db.len();
        db.load_font_data(BROKEN.to_vec());
        assert_eq!(db.len(), before + 1, "the font loads");
        let family = db
            .faces()
            .last()
            .and_then(|face| face.families.first().map(|(name, _)| name.clone()))
            .expect("a family");
        (crate::fonts::new_font_system("ja".to_string(), db), family)
    }

    fn style(family: &str) -> RunStyle {
        let mut style = RunStyle::from_computed(
            &crate::css::ComputedStyle::default(),
            &crate::LayoutSettings::default(),
            &[],
        );
        style.family = FamilyChoice::Name(family.to_string());
        style.fallback_family = style.family.clone();
        style
    }

    const TEXT: &str = "吾輩は猫である😀ABC abc 0123";

    /// fuzz が見つけた字体。GSUB が壊れていて、字形の番号が 65535 を超える。cosmic-text で整形して
    /// いたときは、`expect("failed to cast glyph ID")` で落ちていた。今は、その字を「字形が無い」と
    /// して次の面で組み、落ちない。製品の道（`Shaper::shape`）で確かめる。
    #[test]
    fn a_glyph_number_that_does_not_fit_16_bits_is_a_missing_glyph() {
        let (mut fs, family) = fonts_with_broken_font();
        let mut shaper = Shaper::new(&mut fs);
        let glyphs = shaper.shape(TEXT, 18.0, false, &style(&family), 0);
        assert!(glyphs.len() >= TEXT.chars().count() - 1);
        // 縦組みでも、改行や右から左を混ぜても、落ちない。
        for (text, vertical) in [
            (TEXT, true),
            ("abc\nأ\tب 日本", false),
            ("\u{200f}\u{64b}あ", false),
        ] {
            let glyphs = shaper.shape(text, 18.0, vertical, &style(&family), 0);
            assert!(!glyphs.is_empty(), "{text:?}");
        }
    }

    /// 右から左の語 `U+064B U+00AD U+0301` は、3 つとも同じ cluster にまとまる（HarfBuzz 12.3.2 に
    /// 語だけを渡した結果と同じで、harfrust 0.5.2 は cluster が 0 と 2 に割れていた）。割れていると、
    /// 字体の候補の先頭が `U+00AD U+0301` だけ持つとき、語の中で字体が混ざる。同じ cluster の字形は、
    /// 同じ面から出る。
    #[test]
    fn marks_and_a_soft_hyphen_in_a_right_to_left_word_share_one_cluster() {
        let (mut fs, _) = crate::test_faces::font_system("ja");
        let id = fs
            .db()
            .faces()
            .find(|f| f.families.iter().any(|(n, _)| n == "Noto Sans Arabic"))
            .map(|f| f.id)
            .expect("アラビア文字の面");
        let face = fs.face(id, 400).expect("読める");
        let spec = super::Spec {
            size: 18.0,
            family: fontdb::Family::Name("Noto Sans Arabic"),
            weight: fontdb::Weight(400),
            stretch: fontdb::Stretch::Normal,
            style: fontdb::Style::Normal,
            features: &[],
            extra_forbidden: &[],
        };
        let word = "\u{64b}\u{ad}\u{301}";
        let (glyphs, missing) = super::shape_with_face(&face, word, 0, word.len(), true, &spec);
        let ids: Vec<u16> = glyphs.iter().map(|g| g.glyph.glyph_id).collect();
        // HarfBuzz の並び: 字形 1（U+00AD）、169（U+064B）、0（U+0301。この字体には無い）。
        assert_eq!(ids, vec![1, 169, 0]);
        assert!(glyphs
            .iter()
            .all(|g| g.glyph.start == 0 && g.glyph.end == word.len()));
        assert_eq!(missing, vec![0]);
    }

    /// 面ごとの整形計画の覚えは、同じ条件なら同じ計画を返し、条件がいくら増えても上限を超えない。
    #[test]
    fn the_plans_a_face_remembers_are_shared_and_limited() {
        let (mut fs, _) = crate::test_faces::font_system("ja");
        let id = fs.db().faces().next().expect("面がある").id;
        let face = fs.face(id, 400).expect("読める");
        let dir = harfrust::Direction::LeftToRight;
        let first = face.plan(dir, None, None, &[]);
        assert!(std::sync::Arc::ptr_eq(
            &first,
            &face.plan(dir, None, None, &[])
        ));
        for value in 0..100u32 {
            let features = [harfrust::Feature::new(
                harfrust::Tag::new(b"ss01"),
                value,
                0..usize::MAX,
            )];
            face.plan(dir, None, None, &features);
        }
        assert!(face.plan_count() <= 16, "{}", face.plan_count());
    }
}
