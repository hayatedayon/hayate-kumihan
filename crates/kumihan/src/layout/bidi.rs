//! 右から左の字がある文字列の段（UAX #9 の embedding level）。
//!
//! ブロックの文字列に 1 度だけ段を決め（`block_levels`）、行を割った後に、行ごとに空白の段を戻して
//! （`BlockLevels::line_levels`、L1）、画面の左から右の順に並べ直す（`reorder_line`、L2）ための関数。
//! 整形器には段を渡して、区間の向きを決めさせる（`native_shaper::ShapeLevels`）。
//!
//! 文字列の中の区切り（`\n`・U+2029 などの B）は、UAX #9 のとおりに段落を分ける。U+2028（WS）は
//! 段落を分けない。CSS Writing Modes でも、強制の改行（`br` と残る改行）は段落を切る。
//!
//! 段落の段は `block_levels` の `base` で渡す。`Some` は入れ物のブロックの `direction` で、すべての段落に
//! 使う。`None` は `unicode-bidi: plaintext` で、段落ごとに P2・P3 で決める。
//!
//! 段落を切ると、埋め込み・分離・上書きはそこで閉じる。本文の制御の字の効き目はそれで終わりだが、CSS が
//! 開いた分は次の段落の頭で開き直す決まりなので、段落ごとに開き直しの制御の字を足して渡すのは呼ぶ側の
//! 仕事になる。
//!
//! 行は 1 つの段落の中に収まる。整形器が行に分けるのは `\r`・`\n` なので、ほかの段落の区切り（U+2029・
//! U+0085・U+001C〜001E）を含む文字列を作る側は、そこで行を割るか、区切りでない字に置き換える。

use std::ops::Range;

use unicode_bidi::{BidiClass, BidiInfo, Level, ParagraphInfo};

/// 1 本の文字列の段。
#[cfg_attr(not(test), allow(dead_code, reason = "行を割った後の並べ直しで使う"))]
pub(super) struct BlockLevels {
    /// 段落ごとの範囲と段。`needs_reorder` が偽なら空（どの段落も左から右）。
    paragraphs: Vec<ParagraphInfo>,
    /// バイトごとの段（L1 の前）。`needs_reorder` が偽なら空。
    pub(super) levels: Vec<Level>,
    /// 段を引いて行ごとに並べ直す必要があるか。右から左の字か向きの制御があるか、段落の段が右から左。
    /// 偽なら、どの字も段 0。
    pub(super) needs_reorder: bool,
}

/// 右から左の段になりうる字（右から左の字、アラビアの数字、明示の制御文字）か。
pub(super) fn may_reorder(c: char) -> bool {
    // 表を引く前に、これらの種類の字が無い範囲を落とす（全部の符号位置で表と同じになることは、テストで
    // 確かめる）。
    matches!(
        c,
        '\u{590}'..='\u{8ff}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
            | '\u{fb1d}'..='\u{fdff}'
            | '\u{fe70}'..='\u{feff}'
            | '\u{10800}'..='\u{10fff}'
            | '\u{1e800}'..='\u{1efff}'
    ) && reorders(unicode_bidi::bidi_class(c))
}

fn reorders(class: BidiClass) -> bool {
    use BidiClass::{AL, AN, FSI, LRE, LRI, LRO, PDF, PDI, R, RLE, RLI, RLO};
    matches!(
        class,
        R | AL | AN | RLE | LRE | RLO | LRO | PDF | RLI | LRI | FSI | PDI
    )
}

/// `text` に UAX #9 を掛ける。`base` が `Some` ならすべての段落の段をそれにし、`None` なら段落ごとに
/// 最初の強い字で決める（P2・P3）。
///
/// 基準が右から左でなく、右から左の字も制御文字も無ければ、段を作らない（確保もしない）。
#[cfg_attr(not(test), allow(dead_code, reason = "行を割った後の並べ直しで使う"))]
pub(super) fn block_levels(text: &str, base: Option<Level>) -> BlockLevels {
    if !base.is_some_and(|level| level.is_rtl()) && !text.chars().any(may_reorder) {
        return BlockLevels {
            paragraphs: Vec::new(),
            levels: Vec::new(),
            needs_reorder: false,
        };
    }
    let info = BidiInfo::new(text, base);
    BlockLevels {
        paragraphs: info.paragraphs,
        levels: info.levels,
        needs_reorder: true,
    }
}

impl BlockLevels {
    /// バイトの位置 `at` がある段落の段。文字列の終わりより後ろは、最後の段落のもの。
    #[cfg_attr(not(test), allow(dead_code, reason = "行を割った後の並べ直しで使う"))]
    pub(super) fn paragraph_level(&self, at: usize) -> Level {
        let before = self.paragraphs.partition_point(|p| p.range.end <= at);
        self.paragraphs
            .get(before)
            .or_else(|| self.paragraphs.last())
            .map_or_else(Level::ltr, |p| p.level)
    }

    /// `text`（`block_levels` に渡した文字列）の `line`（バイトの範囲。1 つの段落の中）を 1 行にしたときの段。
    /// 行の終わりの空白などはその段落の段に戻す（L1）。`needs_reorder` が偽なら空。
    ///
    /// 呼ぶたびに行の長さの並びを作る。
    #[cfg_attr(not(test), allow(dead_code, reason = "行を割った後の並べ直しで使う"))]
    pub(super) fn line_levels(&self, text: &str, line: Range<usize>) -> Vec<Level> {
        if !self.needs_reorder || line.is_empty() {
            return Vec::new();
        }
        let at = self
            .paragraphs
            .partition_point(|p| p.range.end <= line.start);
        debug_assert!(
            self.paragraphs
                .get(at)
                .is_some_and(|p| line.end <= p.range.end),
            "行が段落をまたぐ: {line:?}"
        );
        let base = self.paragraph_level(line.start);
        let part = &text[line.clone()];
        let mut levels = self.levels[line].to_vec();
        reset_trailing(part, |_, c| unicode_bidi::bidi_class(c), base, &mut levels);
        levels
    }
}

/// L1: 段落の区切り・タブの段と、それらと行の終わりの前に続く空白などの段を、基準の段に戻す。
/// `class` はバイトの位置と字から、解く前の双方向の種類を返す。`levels` はバイトごと。
pub(super) fn reset_trailing(
    text: &str,
    class: impl Fn(usize, char) -> BidiClass,
    base: Level,
    levels: &mut [Level],
) {
    use BidiClass::{B, BN, FSI, LRE, LRI, LRO, PDF, PDI, RLE, RLI, RLO, S, WS};
    let mut reset_from: Option<usize> = Some(0);
    let mut reset_to: Option<usize> = None;
    for (i, c) in text.char_indices() {
        match class(i, c) {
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
            for level in &mut levels[from..to] {
                *level = base;
            }
            reset_from = None;
            reset_to = None;
        }
    }
    if let Some(from) = reset_from {
        for level in &mut levels[from..] {
            *level = base;
        }
    }
}

/// L2: 1 行の中の並び（字、字形のまとまり、区間など）の段から、画面の左から右の順を返す。
/// 戻り値の i 番目は、見た目の i 番目が論理の何番目かを表す。L1 は呼ぶ前に済ませる。
pub(super) fn reorder_line(line: &[Level]) -> Vec<usize> {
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

#[cfg(all(test, feature = "epub"))]
#[path = "../../tests/rtl_books/mod.rs"]
mod rtl_books;

#[cfg(test)]
mod tests {
    use super::super::native_shaper::{NativeShaper, RawGlyph, ShapeLevels, ShapeOrder, Spec};
    use super::{block_levels, may_reorder, reorder_line, reorders, BlockLevels};
    use crate::fonts::FontSystem;
    use unicode_bidi::{BidiClass, Level};

    /// UAX #9 の適合試験の 1 行: 字、基準の段、段落の段、字ごとの段（X9 で消える字は `x`）、見た目の順。
    fn check(line: &str) {
        let mut fields = line.split(';');
        let mut field = || fields.next().expect("field").split_whitespace();
        let text: String = field()
            .map(|hex| char::from_u32(u32::from_str_radix(hex, 16).expect("hex")).expect("a char"))
            .collect();
        let base = match field().next().expect("direction") {
            "0" => Some(Level::ltr()),
            "1" => Some(Level::rtl()),
            _ => None,
        };
        let paragraph: u8 = field().next().expect("level").parse().expect("level");
        let expected: Vec<Option<u8>> = field().map(|level| level.parse().ok()).collect();
        let order: Vec<usize> = field().map(|i| i.parse().expect("index")).collect();

        let block = block_levels(&text, base);
        assert_eq!(block.paragraph_level(0).number(), paragraph, "{line}");
        let bytes = block.line_levels(&text, 0..text.len());
        let levels: Vec<Level> = text
            .char_indices()
            .map(|(i, _)| bytes.get(i).copied().unwrap_or_else(Level::ltr))
            .collect();
        let kept: Vec<usize> = (0..expected.len())
            .filter(|&i| expected[i].is_some())
            .collect();
        for &i in &kept {
            assert_eq!(Some(levels[i].number()), expected[i], "{line}: char {i}");
        }
        let line_levels: Vec<Level> = kept.iter().map(|&i| levels[i]).collect();
        let visual: Vec<usize> = reorder_line(&line_levels)
            .iter()
            .map(|&k| kept[k])
            .collect();
        assert_eq!(visual, order, "{line}");
    }

    fn check_all(data: &str) -> usize {
        let mut count = 0;
        for line in data.lines() {
            if !line.is_empty() && !line.starts_with('#') {
                check(line);
                count += 1;
            }
        }
        count
    }

    /// 適合試験の抜粋を通す。環境変数 `HAYATE_BIDI_TEST` に `BidiCharacterTest.txt` の場所を指定すると、
    /// 全部の行も通す。
    #[test]
    fn the_levels_and_the_order_follow_the_conformance_data() {
        let excerpt = include_str!("../../tests/bidi/BidiCharacterTest-excerpt.txt");
        assert_eq!(check_all(excerpt), 459);
        if let Some(path) = std::env::var_os("HAYATE_BIDI_TEST") {
            let all = std::fs::read_to_string(path).expect("the data file");
            assert!(check_all(&all) > 90_000);
        }
    }

    #[test]
    fn a_string_without_right_to_left_characters_gets_no_levels() {
        for text in [
            "",
            "吾輩は猫である。",
            "Plain ASCII, 1234.\n",
            "Ελλάδα Москва",
        ] {
            for base in [None, Some(Level::ltr())] {
                let block = block_levels(text, base);
                assert!(!block.needs_reorder && block.levels.is_empty(), "{text:?}");
                assert!(block.line_levels(text, 0..text.len()).is_empty());
            }
        }
        // 基準が右から左なら、欧文だけでも段が要る。
        assert!(block_levels("a.", Some(Level::rtl())).needs_reorder);
        for text in [
            "a\u{5d0}",
            "\u{627}",
            "\u{661}",
            "a\u{2067}b\u{2069}",
            "\u{202e}ab",
        ] {
            assert!(block_levels(text, None).needs_reorder, "{text:?}");
        }
    }

    /// 行にしたときの段を数にする。段がない文字列は全部 0。
    fn numbers(text: &str, block: &BlockLevels, line: std::ops::Range<usize>) -> Vec<u8> {
        let levels = block.line_levels(text, line.clone());
        text[line.clone()]
            .char_indices()
            .map(|(i, _)| levels.get(i).map_or(0, |level| level.number()))
            .collect()
    }

    #[test]
    fn a_line_feed_ends_a_paragraph_and_a_line_separator_does_not() {
        // plaintext: 段落ごとに最初の強い字で決める。
        let text = "\u{5d0}\nabc ";
        let block = block_levels(text, None);
        assert_eq!(block.paragraph_level(0), Level::rtl());
        assert_eq!(block.paragraph_level(3), Level::ltr());
        assert_eq!(block.paragraph_level(text.len()), Level::ltr());
        assert_eq!(numbers(text, &block, 3..text.len()), [0, 0, 0, 0]);
        let text = "abc\n\u{5d0} ";
        let block = block_levels(text, None);
        assert_eq!(block.paragraph_level(4), Level::rtl());
        // 行の終わりの空白は、その段落の段に戻る。
        assert_eq!(numbers(text, &block, 4..text.len()), [1, 1]);

        let text = "\u{5d0}\u{2028}abc";
        let block = block_levels(text, None);
        assert_eq!(block.paragraph_level(text.len() - 1), Level::rtl());
        assert_eq!(numbers(text, &block, 5..text.len()), [2, 2, 2]);
    }

    #[test]
    fn a_given_direction_applies_to_every_paragraph() {
        for (base, text) in [
            (Level::rtl(), "abc\ndef"),
            (Level::ltr(), "abc\n\u{5d0}\u{5d1}"),
        ] {
            let block = block_levels(text, Some(base));
            assert_eq!(block.paragraph_level(0), base, "{text:?}");
            assert_eq!(block.paragraph_level(4), base, "{text:?}");
        }
    }

    #[test]
    fn an_embedding_ends_with_its_paragraph() {
        let text = "\u{202b}ab\ncd";
        let block = block_levels(text, Some(Level::ltr()));
        assert_eq!(numbers(text, &block, text.len() - 2..text.len()), [0, 0]);
    }

    fn fonts() -> FontSystem {
        let mut db = fontdb::Database::new();
        db.load_font_data(include_bytes!("../../tests/fonts/HayateTestSerif.ttf").to_vec());
        db.set_serif_family("HayateTestSerif");
        db.load_font_data(include_bytes!("../../tests/fonts/rtl/HayateTestArabic.ttf").to_vec());
        db.load_font_data(include_bytes!("../../tests/fonts/rtl/HayateTestHebrew.ttf").to_vec());
        crate::fonts::new_font_system("ja".to_string(), db)
    }

    fn spec() -> Spec<'static> {
        Spec {
            declared_italic: None,
            group: None,
            size: 18.0,
            family: fontdb::Family::Name("HayateTestSerif"),
            monospace: false,
            mincho: false,
            weight: fontdb::Weight(400),
            asked: fontdb::Weight(400),
            stretch: fontdb::Stretch::Normal,
            style: fontdb::Style::Normal,
            features: &[],
            extra_forbidden: &[],
            han: crate::font_order::HanForm::DEFAULT,
            han_decided: false,
            stop: None,
            top_to_bottom: false,
        }
    }

    /// 段を渡さない整形と、渡した整形（どちらの順でも）が同じ字形を組むことを確かめる。`text` は
    /// 段落の区切りを含まない 1 行。
    fn same_glyphs(fs: &mut FontSystem, text: &str) {
        let block = block_levels(text, None);
        let base = block.paragraph_level(0);
        let levels = if block.needs_reorder {
            block.line_levels(text, 0..text.len())
        } else {
            vec![Level::ltr(); text.len()]
        };
        let mut shape = |order: Option<ShapeOrder>| {
            let direction = order.map_or(ShapeLevels::Detect, |order| ShapeLevels::Given {
                levels: &levels,
                order,
            });
            NativeShaper::new(usize::MAX).shape_line(fs, text, &spec(), &direction)
        };
        // 右から左の段があると、タブの前進幅は字形を足す順で変わりうるので、幅を比べない。論理順は
        // タブを伸ばさないので、いつも比べない。
        let mixed = levels.iter().any(|level| level.number() > 0);
        let key = |g: &RawGlyph, skip_tab: bool| {
            let tab = skip_tab && text.get(g.start..g.end) == Some("\t");
            let w = if tab { 0 } else { g.w.to_bits() };
            let offset = (g.x_offset.to_bits(), g.y_offset.to_bits());
            (
                g.start,
                g.end,
                g.font_id,
                g.glyph_id,
                w,
                offset,
                g.span_level,
            )
        };
        let old = shape(None);
        let given = shape(Some(ShapeOrder::LegacyVisual { base }));
        assert_eq!(
            given.iter().map(|g| key(g, mixed)).collect::<Vec<_>>(),
            old.iter().map(|g| key(g, mixed)).collect::<Vec<_>>(),
            "{text:?}"
        );

        let logical = shape(Some(ShapeOrder::Logical));
        let clusters = clusters_in_text_order(&logical, text);
        // 並べ直しの段は、整形した区間の段でなく、行にしたときの段を引く。
        let of_clusters: Vec<Level> = clusters.iter().map(|c| levels[c[0].start]).collect();
        let mut order = reorder_line(&of_clusters);
        // 段を渡さないときの順は、右から左の行では左右が鏡に映っている（まとまりの中の順は同じ）。
        if base.is_rtl() {
            order.reverse();
        }
        let visual: Vec<_> = order
            .iter()
            .flat_map(|&i| clusters[i].iter().map(|g| key(g, true)))
            .collect();
        assert_eq!(
            visual,
            old.iter().map(|g| key(g, true)).collect::<Vec<_>>(),
            "{text:?}"
        );
    }

    /// 字形のまとまり。順が字の位置の増える順であることを確かめる。
    fn clusters_in_text_order<'a>(glyphs: &'a [RawGlyph], text: &str) -> Vec<&'a [RawGlyph]> {
        let clusters: Vec<&[RawGlyph]> = glyphs.chunk_by(|a, b| a.start == b.start).collect();
        assert!(
            clusters.windows(2).all(|w| w[0][0].start < w[1][0].start),
            "{text:?}: not in the order of the text"
        );
        clusters
    }

    /// 段を渡して論理順で整形し、行の段で並べ直して、字の始まりの位置を見た目の順に返す。
    fn visual_starts(fs: &mut FontSystem, text: &str, base: Option<Level>) -> Vec<usize> {
        let block = block_levels(text, base);
        let levels = block.line_levels(text, 0..text.len());
        let glyphs = NativeShaper::new(usize::MAX).shape_line(
            fs,
            text,
            &spec(),
            &ShapeLevels::Given {
                levels: &levels,
                order: ShapeOrder::Logical,
            },
        );
        let clusters = clusters_in_text_order(&glyphs, text);
        let of_clusters: Vec<Level> = clusters.iter().map(|c| levels[c[0].start]).collect();
        reorder_line(&of_clusters)
            .iter()
            .map(|&i| clusters[i][0].start)
            .collect()
    }

    /// 段落の段を渡すと、字だけからは決まらない並びになる。
    #[test]
    fn a_given_paragraph_direction_decides_the_order_of_shaped_glyphs() {
        let mut fs = fonts();
        // 右から左の段落の欧文だけ。句点が左の端へ動く。
        let visual = visual_starts(&mut fs, "ab.", Some(Level::rtl()));
        assert_eq!(visual, [2, 0, 1]);
        // 左から右の段落の右から左だけ。
        let visual = visual_starts(&mut fs, "\u{5d0}\u{5d1} \u{5d2}", Some(Level::ltr()));
        assert_eq!(visual, [5, 4, 2, 0]);
    }

    #[test]
    fn a_text_with_line_feeds_is_shaped_with_its_slice_of_the_levels() {
        let text = "ab \u{5d0}\u{5d1}\n\u{5d2} cd";
        let block = block_levels(text, None);
        let mut fs = fonts();
        let glyphs = NativeShaper::new(usize::MAX).shape_line(
            &mut fs,
            text,
            &spec(),
            &ShapeLevels::Given {
                levels: &block.levels,
                order: ShapeOrder::Logical,
            },
        );
        let starts: Vec<usize> = clusters_in_text_order(&glyphs, text)
            .iter()
            .map(|c| c[0].start)
            .collect();
        assert_eq!(starts, [0, 1, 2, 3, 5, 8, 10, 11, 12]);
        for g in &glyphs {
            assert_eq!(g.span_level.is_rtl(), block.levels[g.start].is_rtl());
        }
    }

    /// 長い語は分けて整形する。右から左の語でも、まとまりの順は字の位置の順のまま。
    #[test]
    fn a_very_long_right_to_left_word_shapes_the_same_with_given_levels() {
        let mut fs = fonts();
        let word = "\u{5d0}\u{5d1}\u{5d2}".repeat(1000);
        same_glyphs(&mut fs, &word);
        same_glyphs(&mut fs, &format!("ab {word} cd"));
    }

    /// 折り返した行の終わりの空白は、段落の段に戻る。
    #[test]
    fn a_space_at_the_end_of_a_wrapped_line_takes_the_paragraph_level() {
        let text = "ab \u{5d0}\u{5d1} \u{5d2} cd";
        let block = block_levels(text, None);
        let space_at_end = text.find('\u{5d2}').expect("a letter");
        // 語の間の空白は右から左の段。そこで行が終わると、段 0 に戻る。
        assert_eq!(block.levels[space_at_end - 1].number(), 1);
        assert_eq!(numbers(text, &block, 0..space_at_end), [0, 0, 0, 1, 1, 0]);
    }

    /// 全部左から右と分かっている呼び方は、段を整形器に決めさせるのと同じ字形を返す。
    #[test]
    fn a_text_known_to_be_left_to_right_shapes_as_it_is_detected() {
        let mut fs = fonts();
        for text in ["", "ab\tcd ef", "あ、漢 Word 12.\nnext"] {
            let mut shape = |levels: &ShapeLevels<'_>| {
                let glyphs =
                    NativeShaper::new(usize::MAX).shape_line(&mut fs, text, &spec(), levels);
                format!("{glyphs:?}")
            };
            assert_eq!(
                shape(&ShapeLevels::Ltr),
                shape(&ShapeLevels::Detect),
                "{text:?}"
            );
        }
    }

    #[test]
    fn the_range_filter_agrees_with_the_table_for_every_code_point() {
        for c in (0..=u32::from(char::MAX)).filter_map(char::from_u32) {
            assert_eq!(
                may_reorder(c),
                reorders(unicode_bidi::bidi_class(c)),
                "U+{:04X}",
                u32::from(c)
            );
        }
    }

    /// 右から左の合成の本の、すべての行。
    #[cfg(feature = "epub")]
    #[test]
    fn the_right_to_left_books_shape_the_same_with_given_levels() {
        let mut fs = fonts();
        let mut lines = 0;
        for book in super::rtl_books::books() {
            let book = crate::open_bytes(&book.epub, crate::formats::Format::Epub).expect("open");
            for chapter in &book.chapters {
                // `same_glyphs` は段落の区切りを含まない 1 行を受ける。区切りは UAX #9 の B の字
                // （改行のほか U+2029 など）。
                let text = crate::book::chapter_plain_text(chapter);
                for line in
                    text.split(|c| unicode_bidi::bidi_class(c) == unicode_bidi::BidiClass::B)
                {
                    same_glyphs(&mut fs, line);
                    lines += usize::from(!line.is_empty());
                }
            }
        }
        assert!(lines > 20, "{lines}");
    }

    /// 向きの違う字を混ぜた乱数の文字列 10,000 本。
    #[test]
    fn random_mixed_strings_shape_the_same_with_given_levels() {
        const PIECES: &[&str] = &[
            "a",
            "Word",
            " ",
            " ",
            "\t",
            "1",
            "23",
            ".",
            ",",
            "-",
            "(",
            ")",
            "[",
            "]",
            "\"",
            "%",
            "$",
            "+",
            "あ",
            "漢",
            "。",
            "（",
            "\u{5d0}",
            "\u{5e9}\u{5c1}\u{5b8}",
            "\u{5dc}",
            "\u{5be}",
            "\u{627}",
            "\u{644}\u{627}",
            "\u{645}\u{64e}",
            "\u{640}",
            "\u{660}",
            "\u{6f1}",
            "\u{60c}",
            "\u{200e}",
            "\u{200f}",
            "\u{200d}",
            "\u{301}",
            "\u{202b}",
            "\u{202a}",
            "\u{202e}",
            "\u{202c}",
            "\u{2067}",
            "\u{2066}",
            "\u{2068}",
            "\u{2069}",
        ];
        let mut fs = fonts();
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = |n: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % n as u64) as usize
        };
        for _ in 0..10_000 {
            let text: String = (0..next(12) + 1)
                .map(|_| PIECES[next(PIECES.len())])
                .collect();
            assert!(text
                .chars()
                .all(|c| unicode_bidi::bidi_class(c) != BidiClass::B));
            same_glyphs(&mut fs, &text);
        }
    }
}
