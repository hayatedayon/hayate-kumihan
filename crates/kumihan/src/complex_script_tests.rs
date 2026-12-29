//! タイ語・ラオ語・クメール語・ビルマ語の行が、辞書の語の区切りで折れることのテスト
//! （機能 `complex-scripts`）。語の列は、辞書が分けるとおりに書いた短い例。テスト用の字体には
//! これらの字形が無いが、行の切れ目は字形が無くても決まる。

use crate::book::{ChapterPart, Inner};
use crate::display::{DisplayItem, GlyphPlacement};
use crate::{Engine, LayoutSettings};

const SENTENCES: [&[&str]; 4] = [
    &["ภาษา", "ไทย", "เป็น", "ภาษา", "ที่", "สวยงาม"],
    &["ພາສາ", "ລາວ", "ເປັນ", "ພາສາ", "ທີ່", "ງາມ"],
    &["ខ្មែរ", "ជា", "ភាសា", "ដ៏", "ស្អាត"],
    &["မြန်မာဘာသာ", "စကား", "လှပ", "သည်"],
];

/// 行ごとの字形（行の積む向きの位置が同じもの）。字の位置の順に並べる。
fn lines(body: &str, css: &str, vertical: bool, width: f32) -> Vec<Vec<GlyphPlacement>> {
    let book = Inner {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        vertical,
        css: format!("p {{ text-indent: 0; margin: 0 }} {css}"),
        ..Default::default()
    }
    .into_test_book();
    let settings = LayoutSettings {
        page_width: if vertical { 4000.0 } else { width + 80.0 },
        page_height: if vertical { width + 80.0 } else { 4000.0 },
        margin: Some(40.0),
        font_size: 20.0,
        ..LayoutSettings::default()
    };
    let pages = Engine::builder()
        .system_fonts(false)
        .build()
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    let mut out = Vec::new();
    for page in pages {
        let mut rows: std::collections::BTreeMap<i64, Vec<GlyphPlacement>> = Default::default();
        for item in &page.items {
            if let DisplayItem::Glyph(g) = item {
                let at = if vertical {
                    -(g.x + g.cell_w / 2.0)
                } else {
                    g.y
                };
                rows.entry(at.round() as i64).or_default().push(g.clone());
            }
        }
        out.extend(rows.into_values().map(|mut row| {
            row.sort_by_key(|g| g.char_offset);
            row
        }));
    }
    out
}

/// 各行の最初の字の位置。
fn starts(lines: &[Vec<GlyphPlacement>]) -> Vec<usize> {
    lines.iter().map(|l| l[0].char_offset as usize).collect()
}

/// `words` をつないだ文の、語の先頭の字の位置。
fn word_starts(words: &[&str]) -> Vec<usize> {
    let mut at = 0;
    words
        .iter()
        .map(|w| {
            let start = at;
            at += w.chars().count();
            start
        })
        .collect()
}

/// どの行も語の先頭から始まること。行に入らない長さの語（字は 20 の幅）は、中で切ってよい。
fn assert_breaks_at_words(body: &str, words: &[&str], css: &str, vertical: bool, width: f32) {
    let lines = lines(body, css, vertical, width);
    assert!(lines.len() > 1, "{body}: 折り返していない");
    let words_at = word_starts(words);
    for at in starts(&lines) {
        let word = words_at.partition_point(|&start| start <= at) - 1;
        let longer_than_line = words[word].chars().count() as f32 * 20.0 > width;
        assert!(
            words_at.contains(&at) || longer_than_line,
            "{body}: 語の途中の {at} 字目で折り返した（幅 {width}、縦 {vertical}）"
        );
    }
}

#[cfg(feature = "complex-scripts")]
#[test]
fn lines_break_at_dictionary_words() {
    for words in SENTENCES {
        // どの文も折り返すように、3 回くり返す。
        let words = &words.repeat(3)[..];
        let body = format!("<p>{}</p>", words.concat());
        // いちばん長い語（7 字）が入る幅。
        for width in [160.0, 200.0, 260.0] {
            assert_breaks_at_words(&body, words, "", false, width);
            assert_breaks_at_words(&body, words, "", true, width);
        }
    }
}

#[cfg(feature = "complex-scripts")]
#[test]
fn a_word_split_by_elements_or_fonts_stays_whole() {
    for words in SENTENCES {
        let words = &words.repeat(3)[..];
        let text = words.concat();
        // どの字の境にも要素の境を置いた形。
        let spans: String = text
            .chars()
            .enumerate()
            .map(|(i, c)| {
                if i % 2 == 0 {
                    format!("<b>{c}</b>")
                } else {
                    c.to_string()
                }
            })
            .collect();
        // 要素の中の結合する記号は別に整形され、幅が広がることがあるので、広めの幅にする。
        for width in [260.0, 340.0] {
            assert_breaks_at_words(&format!("<p>{spans}</p>"), words, "", false, width);
        }
    }
}

#[cfg(feature = "complex-scripts")]
#[test]
fn keep_all_and_overflow_wrap_keep_dictionary_words() {
    for words in SENTENCES {
        // どの文も折り返すように、3 回くり返す。
        let words = &words.repeat(3)[..];
        let body = format!("<p>{}</p>", words.concat());
        for css in [
            "p { word-break: keep-all }",
            "p { overflow-wrap: anywhere }",
            "p { overflow-wrap: break-word }",
        ] {
            assert_breaks_at_words(&body, words, css, false, 180.0);
        }
    }
}

#[cfg(feature = "complex-scripts")]
#[test]
fn break_all_splits_dictionary_words() {
    let words = SENTENCES[0];
    let body = format!("<p>{}</p>", words.concat());
    let lines = lines(&body, "p { word-break: break-all }", false, 90.0);
    let words_at = word_starts(words);
    assert!(starts(&lines).iter().any(|at| !words_at.contains(at)));
}

#[test]
fn a_word_longer_than_a_line_is_cut_and_keeps_every_character() {
    for words in SENTENCES {
        let text = words.concat();
        let lines = lines(&format!("<p>{text}</p>"), "", false, 30.0);
        let drawn: usize = lines
            .iter()
            .flatten()
            .map(|g| usize::from(g.char_len))
            .sum();
        assert!(drawn >= text.chars().count(), "{text}: {drawn}");
        // 結合する字（前進幅の無い母音や声調の記号）は、行の頭に来ない。
        for line in &lines {
            let head = text.chars().nth(line[0].char_offset as usize).unwrap();
            assert!(
                !is_mark(head),
                "{text}: 行の頭に結合する記号 U+{:04X}",
                u32::from(head)
            );
        }
    }
}

fn is_mark(c: char) -> bool {
    matches!(u32::from(c),
        0x0e31 | 0x0e34..=0x0e3a | 0x0e47..=0x0e4e
        | 0x0eb1 | 0x0eb4..=0x0ebc | 0x0ec8..=0x0ecd
        | 0x102d..=0x1030 | 0x1032..=0x1037 | 0x1039..=0x103a | 0x103d..=0x103e
        | 0x17b4..=0x17b5 | 0x17b7..=0x17bd | 0x17c6 | 0x17c9..=0x17d3)
}

#[cfg(feature = "complex-scripts")]
#[test]
fn justification_opens_gaps_only_between_words() {
    let words = SENTENCES[0];
    let body = format!("<p>{}</p>", words.concat());
    let lines = lines(&body, "p { text-align: justify }", false, 200.0);
    assert!(lines.len() > 1);
    let words_at = word_starts(words);
    let mut opened = false;
    for line in &lines[..lines.len() - 1] {
        for pair in line.windows(2) {
            let gap = pair[1].x - (pair[0].x + pair[0].cell_w);
            if words_at.contains(&(pair[1].char_offset as usize)) {
                opened |= gap > 0.5;
            } else {
                assert!(gap < 0.5, "語の中が {gap} 開いた");
            }
        }
    }
    assert!(opened, "語の間も空いていない");
}

#[cfg(not(feature = "complex-scripts"))]
#[test]
fn without_the_feature_lines_break_inside_words() {
    let words = SENTENCES[0];
    let body = format!("<p>{}</p>", words.concat());
    let lines = lines(&body, "", false, 90.0);
    let words_at = word_starts(words);
    assert!(starts(&lines).iter().any(|at| !words_at.contains(at)));
}

#[test]
fn a_very_long_paragraph_does_not_take_quadratic_time() {
    let text = SENTENCES[0].concat().repeat(2000);
    let started = std::time::Instant::now();
    let lines = lines(&format!("<p>{text}</p>"), "", false, 300.0);
    assert!(lines.len() > 100);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(60),
        "{:?}",
        started.elapsed()
    );
}

/// 行ごとの字形の数から、各行の最初の字が画面の文字列の何字目かを求める。テスト用の字体には
/// これらの字形が無く、1 字が 1 つの字形になる。
#[cfg(feature = "complex-scripts")]
fn displayed_starts(lines: &[Vec<GlyphPlacement>], total: usize) -> Vec<usize> {
    let mut at = 0;
    let starts = lines
        .iter()
        .map(|l| {
            let start = at;
            at += l.len();
            start
        })
        .collect();
    assert_eq!(at, total, "字形の数が字の数と違う");
    starts
}

#[cfg(feature = "complex-scripts")]
#[test]
fn generated_content_is_split_into_words() {
    let words = &SENTENCES[0].repeat(2)[..];
    let text = words.concat();
    let words_at = word_starts(words);
    let part = |a: usize, b: usize| text.chars().skip(a).take(b - a).collect::<String>();
    let end = text.chars().count();
    // 語の境で、本文と生成した内容に分ける。
    for cut in [11, 18, 24] {
        for (css, body) in [
            (
                format!("p::before {{ content: \"{}\" }}", part(0, cut)),
                format!("<p>{}</p>", part(cut, end)),
            ),
            (
                format!("p::after {{ content: \"{}\" }}", part(cut, end)),
                format!("<p>{}</p>", part(0, cut)),
            ),
            (
                format!(
                    "i::before {{ content: \"{}\" }} i {{ font-style: normal }}",
                    part(0, cut)
                ),
                format!("<p><i>{}</i></p>", part(cut, end)),
            ),
        ] {
            for width in [160.0, 200.0, 260.0] {
                let lines = lines(&body, &css, false, width);
                for at in displayed_starts(&lines, end) {
                    assert!(
                        words_at.contains(&at),
                        "{css}: 語の途中の {at} 字目で折り返した（幅 {width}）"
                    );
                }
            }
        }
    }
}

/// 生成した内容と本文は別のまとまりで、語の途中で分かれていても、境で折り返せる。
#[cfg(feature = "complex-scripts")]
#[test]
fn a_line_can_break_between_generated_content_and_the_body() {
    let css = "p::before { content: \"ภา\" }";
    let found = (40..=100).step_by(2).any(|width| {
        let lines = lines("<p>ษาไทย</p>", css, false, width as f32);
        displayed_starts(&lines, 7).contains(&2)
    });
    assert!(found);
}

/// 各語の 2 字目の前に、語をつなぐ見えない字（`joiner`）を入れた語の列。
#[cfg(feature = "complex-scripts")]
fn with_joiner(words: &[&str], joiner: char) -> Vec<String> {
    words
        .iter()
        .map(|w| {
            let mut chars = w.chars();
            let head = chars.next().into_iter();
            head.chain([joiner]).chain(chars).collect()
        })
        .collect()
}

#[cfg(feature = "complex-scripts")]
#[test]
fn invisible_joiners_do_not_split_a_word() {
    for words in SENTENCES {
        for joiner in ['\u{200c}', '\u{200d}', '\u{2060}', '\u{fe00}'] {
            let words = with_joiner(&words.repeat(3), joiner);
            let words: Vec<&str> = words.iter().map(String::as_str).collect();
            let body = format!("<p>{}</p>", words.concat());
            for width in [180.0, 260.0] {
                assert_breaks_at_words(&body, &words, "", false, width);
            }
        }
    }
}

/// WJ と ZWJ の直後は、辞書の語の境でも折らない。
#[cfg(feature = "complex-scripts")]
#[test]
fn a_word_joiner_keeps_the_next_word_on_the_line() {
    let words = &SENTENCES[0];
    let head = words[0].chars().count() + words[1].chars().count() + 1;
    for joiner in ['\u{2060}', '\u{200d}'] {
        let text = format!("{}{}{joiner}{}", words[0], words[1], words[2]);
        // つないだ 2 語が 1 行に入る幅にする。狭ければ、どこかで折るしかない。
        for width in (180..=240).step_by(10) {
            for at in starts(&lines(&format!("<p>{text}</p>"), "", false, width as f32)) {
                assert_ne!(at, head, "幅 {width}");
            }
        }
    }
}

#[cfg(feature = "complex-scripts")]
#[test]
fn a_word_partly_in_ruby_stays_whole() {
    let words = &SENTENCES[0].repeat(3)[..];
    let text = words.concat();
    let words_at = word_starts(words);
    // 語の後ろの半分だけ、前の半分だけ、語をまたぐ所に、ルビを置く。
    for (from, to) in [(2, 4), (4, 6), (13, 17)] {
        let part = |a: usize, b: usize| text.chars().skip(a).take(b - a).collect::<String>();
        let body = format!(
            "<p>{}<ruby>{}<rt>x</rt></ruby>{}</p>",
            part(0, from),
            part(from, to),
            part(to, text.chars().count())
        );
        for width in (160..=260).step_by(10) {
            let mut lines = lines(&body, "", false, width as f32);
            // 読みだけの並びは行に数えない。
            lines.retain_mut(|line| {
                line.retain(|g| !g.annotation());
                !line.is_empty()
            });
            for at in starts(&lines) {
                assert!(
                    words_at.contains(&at),
                    "ルビ {from}..{to}: 語の途中の {at} 字目で折り返した（幅 {width}）"
                );
            }
        }
    }
}

/// 鍵に入れる辞書の版が、ビルドに使う版と同じこと。依存を上げたら、定数も上げる。
#[cfg(feature = "complex-scripts")]
#[test]
fn the_dictionary_versions_in_the_key_are_the_ones_in_the_lock_file() {
    let lock = concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.lock");
    // crates.io から取った crate には、ロックファイルが無い。
    let Ok(lock) = std::fs::read_to_string(lock) else {
        return;
    };
    // 改行を CRLF に変えて取り出した作業ツリーでも読む。
    let lock = lock.replace("\r\n", "\n");
    for (name, version) in crate::layout::complex::DICTIONARY_VERSIONS {
        assert!(
            lock.contains(&format!("name = \"{name}\"\nversion = \"{version}\"\n")),
            "{name} {version}"
        );
    }
}

#[test]
fn line_break_anywhere_ignores_words_and_kinsoku() {
    let css = "p { line-break: anywhere }";
    let text = "internationalization";
    let split = starts(&lines(&format!("<p>{text}</p>"), css, false, 70.0));
    assert!(split.len() > 2, "欧文の語が分かれない: {split:?}");

    // 行頭に置けない字の前と、行末に置けない字の後でも折り返せる。
    let text = "ああああ。「ああ";
    let heads: std::collections::BTreeSet<usize> = (20..=200)
        .step_by(2)
        .flat_map(|w| starts(&lines(&format!("<p>{text}</p>"), css, false, w as f32)))
        .collect();
    assert!(heads.contains(&4), "句点の前: {heads:?}");
    assert!(heads.contains(&6), "始め括弧の後: {heads:?}");

    // keep-all より優先する。
    let split = starts(&lines(
        "<p>한국어한국어한국어</p>",
        "p { line-break: anywhere; word-break: keep-all }",
        false,
        70.0,
    ));
    assert!(split.len() > 1, "{split:?}");
}

/// 字のまとまり（書記素）の先頭の字の番号。
fn grapheme_starts(text: &str) -> Vec<usize> {
    use unicode_segmentation::UnicodeSegmentation as _;
    let mut at = 0;
    text.graphemes(true)
        .map(|g| {
            let start = at;
            at += g.chars().count();
            start
        })
        .collect()
}

/// `body` をいろいろな幅で組んだとき、どの行も字のまとまりの先頭から始まること。
fn assert_breaks_between_graphemes(body: &str, text: &str, css: &str) {
    let heads = grapheme_starts(text);
    for width in (20..=200).step_by(6) {
        for vertical in [false, true] {
            for at in starts(&lines(body, css, vertical, width as f32)) {
                assert!(
                    heads.contains(&at),
                    "{body}: 字のまとまりの途中の {at} 字目で折り返した（幅 {width}、縦 {vertical}、{css}）"
                );
            }
        }
    }
}

#[test]
fn lines_never_break_inside_a_grapheme_cluster() {
    let latin = "e\u{301}a\u{308}o\u{302}u\u{304}e\u{301}a\u{308}o\u{302}u\u{304}";
    let texts = SENTENCES.iter().map(|words| words.concat());
    for text in texts.chain([latin.to_string()]) {
        // どの字の境にも要素の境を置いた形でも確かめる。
        let spans: String = text.chars().map(|c| format!("<b>{c}</b>")).collect();
        for body in [format!("<p>{text}</p>"), format!("<p>{spans}</p>")] {
            for css in [
                "",
                "p { word-break: break-all }",
                "p { line-break: anywhere }",
                "p { line-break: anywhere; word-break: keep-all }",
            ] {
                assert_breaks_between_graphemes(&body, &text, css);
            }
        }
    }
}

#[cfg(feature = "complex-scripts")]
#[test]
fn inter_character_justification_opens_gaps_between_clusters_only() {
    for words in SENTENCES {
        let words = &words.repeat(3)[..];
        let text = words.concat();
        let words_at = word_starts(words);
        let heads = grapheme_starts(&text);
        let css = "p { text-align: justify; text-justify: inter-character }";
        let lines = lines(&format!("<p>{text}</p>"), css, false, 210.0);
        assert!(lines.len() > 1);
        let mut inside_a_word = false;
        for line in &lines[..lines.len() - 1] {
            for pair in line.windows(2) {
                let gap = pair[1].x - (pair[0].x + pair[0].cell_w);
                let at = pair[1].char_offset as usize;
                if pair[1].char_len == 0 || !heads.contains(&at) {
                    assert!(
                        gap < 0.5,
                        "{text}: 字のまとまりの中が {gap} 開いた（{at}）{:?}",
                        line.iter()
                            .map(|g| (g.char_offset, g.x, g.cell_w))
                            .collect::<Vec<_>>()
                    );
                } else if !words_at.contains(&at) {
                    inside_a_word |= gap > 0.5;
                }
            }
        }
        assert!(inside_a_word, "{text}: 語の中の字の間が空かない");
    }
}

#[test]
fn lines_of_clusters_stay_within_the_width() {
    let marks = "か\u{3099}".repeat(20);
    let texts = SENTENCES.iter().map(|words| words.repeat(3).concat());
    for text in texts.chain([marks]) {
        for body in [format!("<p>{text}</p>"), format!("<p><b>{text}</b></p>")] {
            for css in ["", "p { line-break: anywhere }"] {
                let got = lines(&body, css, false, 210.0);
                for line in &got {
                    let right = line.iter().map(|g| g.x + g.cell_w).fold(0.0, f32::max);
                    // 版面は左の余白 40 から幅 210。
                    assert!(right <= 250.5, "{body}: 行の右端が {right}（{css}）");
                }
            }
        }
    }
}

/// 幅のある字が幾らでも続く 1 まとまり（ハングルの初声の字母）でも、行の数え直しは項目の数に比例し、
/// 1 行の字は上限を超えない。
#[test]
fn a_huge_grapheme_cluster_is_cut_and_stays_linear() {
    for count in [20_000, 40_000] {
        let text = "\u{1100}".repeat(count);
        crate::layout::CLUSTER_CHECK_WORK.with(|c| c.set(0));
        let got = lines(&format!("<p>{text}</p>"), "", false, 210.0);
        let work = crate::layout::CLUSTER_CHECK_WORK.with(|c| c.get());
        assert!(work <= count * 2, "{count}: {work}");
        assert_eq!(got.iter().map(Vec::len).sum::<usize>(), count);
        let longest = got.iter().map(Vec::len).max().unwrap();
        assert!(longest <= crate::layout::MAX_CLUSTER_GLYPHS, "{longest}");
    }
}

/// 一覧の印のすぐ後ろが行より長い語でも、語の頭は印と同じ行に入る。欄の中でも同じ。
#[test]
fn a_word_longer_than_the_line_starts_beside_its_list_marker() {
    // 途中に分ける所（斜線やハイフン）の無い語にする。
    let word = "abcdefghijklmnopqrstuvwxyz".repeat(3);
    let list = format!("<ul><li>{word}</li></ul>");
    for body in [
        list.clone(),
        format!("<table><tr><td>{list}</td></tr></table>"),
        format!("<div dir=\"rtl\">{list}</div>"),
    ] {
        let got = lines(&body, "ul { margin: 0; padding: 0 0 0 20px }", false, 210.0);
        assert!(got.len() > 2, "{body}");
        assert!(got[0].len() > 3, "{body}: 印だけの行 {}", got[0].len());
    }
}

/// 生成した字が行をほぼ埋めていて、語の頭の 1 字も入らないときは、語を次の行へ送る。
#[test]
fn a_long_word_after_a_full_line_of_generated_text_stays_inside_the_line() {
    let css = "p::before { content: \"ああああああああああ\" }";
    let word = "abcdefghijklmnopqrstuvwxyz".repeat(3);
    for width in [201.0, 203.0, 205.0] {
        let got = lines(&format!("<p>{word}</p>"), css, false, width);
        for (at, line) in got.iter().enumerate() {
            let right = line.iter().map(|g| g.x + g.cell_w).fold(0.0, f32::max);
            // 版面は左の余白 40 から幅 `width`。
            assert!(right <= 40.5 + width, "幅 {width} の {at} 行目: {right}");
        }
    }
}

/// 大文字にする指定で字が変わり、字の数が増えた後ろでも、まとまりの途中では折らない。
#[test]
fn text_transform_keeps_clusters_together() {
    let text = format!("ß{}", "a\u{903}".repeat(12));
    let css = "p { text-transform: uppercase; overflow-wrap: anywhere }";
    for width in (20..=120).step_by(4) {
        let got = lines(&format!("<p>{text}</p>"), css, false, width as f32);
        for line in got {
            let at = line[0].char_offset as usize;
            assert_ne!(text.chars().nth(at), Some('\u{903}'), "幅 {width}");
        }
    }
}
