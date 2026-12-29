//! 分かち書きする文字の語と、`word-break: keep-all` の字の並びが、行の途中で切れないことのテスト。

use crate::book::ChapterPart;
use crate::book::Inner;
use crate::display::{DisplayItem, GlyphPlacement, Page};
use crate::{BookSession, Engine, Hyphenation, LayoutSettings};

/// システムの字体を読まないエンジン。機械が変わっても字の幅が同じになるように、テスト用の字体
/// だけを使う（和文と欧文は `build` が登録する。ハングルを持つ字体は無く、代わりの字の幅で組む）。
fn engine() -> Engine {
    let mut engine = Engine::builder().system_fonts(false).build();
    for font in [
        include_bytes!("../tests/fonts/rtl/HayateTestHebrew.ttf").as_slice(),
        include_bytes!("../tests/fonts/rtl/HayateTestArabic.ttf").as_slice(),
        include_bytes!("../tests/fonts/HayateTestIndic.ttf").as_slice(),
    ] {
        engine.load_user_font_bytes(font).unwrap();
    }
    engine
}

/// 字 21 px、行の長さ `width` px で組んだ、全部のページ。
fn pages(body: &str, css: &str, vertical: bool, width: f32) -> Vec<Page> {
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
        page_width: if vertical { 400.0 } else { width + 80.0 },
        page_height: if vertical { width + 80.0 } else { 400.0 },
        margin: Some(40.0),
        font_size: 21.0,
        ..LayoutSettings::default()
    };
    engine()
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
}

/// 行ごとの字形（行の積む向きの位置が同じもの）。
fn lines(body: &str, css: &str, vertical: bool, width: f32) -> Vec<Vec<GlyphPlacement>> {
    let mut out = Vec::new();
    for page in pages(body, css, vertical, width) {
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
        out.extend(rows.into_values());
    }
    out
}

/// `text` を組んだとき、`words` の語がどれも 1 つの行にあること。行は 2 つ以上になること。
fn assert_whole(text: &str, words: &[&str], css: &str, vertical: bool, width: f32) {
    let lines = lines(&format!("<p>{text}</p>"), css, vertical, width);
    assert!(lines.len() > 1, "{text}: 折り返していない");
    let mut from = 0;
    for word in words {
        let at = from + text[from..].find(word).expect("語がある");
        from = at + word.len();
        let start = text[..at].chars().count();
        let end = start + word.chars().count();
        let on: Vec<usize> = lines
            .iter()
            .enumerate()
            .filter(|(_, line)| {
                line.iter()
                    .any(|g| (start..end).contains(&(g.char_offset as usize)))
            })
            .map(|(i, _)| i)
            .collect();
        assert_eq!(on.len(), 1, "{word} が {on:?} 行目に分かれた（{vertical}）");
    }
}

#[test]
fn hebrew_and_arabic_words_are_not_split() {
    let text = "שלום עולם ראשון שלום עולם אחרון";
    let words: Vec<&str> = text.split(' ').collect();
    for vertical in [false, true] {
        for width in [100.0, 130.0, 170.0] {
            assert_whole(text, &words, "", vertical, width);
        }
    }
    let text = "مرحبا بالعالم العربي الجميل مرحبا بالعالم";
    let words: Vec<&str> = text.split(' ').collect();
    for width in [120.0, 160.0] {
        assert_whole(text, &words, "p { text-align: justify }", false, width);
    }
}

#[test]
fn a_hebrew_prefix_keeps_its_hyphenated_number_and_latin_word() {
    for word in ["ב-2024", "ה-GPS"] {
        let text = format!("שלום עולם {word} שלום עולם {word}");
        for width in (90..220).step_by(10) {
            assert_whole(&text, &[word], "", false, width as f32);
        }
    }
}

#[test]
fn indic_words_are_not_split() {
    let text = "नमस्ते क्षत्रिय विद्यालय नमस्ते क्षत्रिय विद्यालय";
    let words: Vec<&str> = text.split(' ').collect();
    for width in [200.0, 240.0, 280.0] {
        assert_whole(text, &words, "", false, width);
    }
}

#[test]
fn justification_does_not_open_gaps_inside_a_word() {
    let body = "<p>שלום עולם ראשון שלום עולם ראשון שלום</p>";
    let natural = lines(body, "p { text-align: left }", false, 190.0);
    let justified = lines(body, "p { text-align: justify }", false, 190.0);
    let inner = |lines: &[Vec<GlyphPlacement>]| -> Vec<f32> {
        lines[0]
            .windows(2)
            .filter(|w| w[0].ch != ' ' && w[1].ch != ' ')
            .map(|w| ((w[1].x - w[0].x).abs() * 8.0).round() / 8.0)
            .collect()
    };
    assert_eq!(inner(&natural), inner(&justified));
}

/// 行より長い語と keep-all の並びは、行の中で切る（はみ出さない）。字は失われない。
#[test]
fn a_run_longer_than_a_line_is_cut_and_stays_inside() {
    let cases = [
        ("ש".repeat(60), ""),
        ("가".repeat(60), "p { word-break: keep-all }"),
        ("漢".repeat(60), "p { word-break: keep-all }"),
    ];
    for (text, css) in cases {
        for vertical in [false, true] {
            let lines = lines(&format!("<p>{text}</p>"), css, vertical, 150.0);
            assert_eq!(lines.iter().map(Vec::len).sum::<usize>(), 60, "{text}");
            for g in lines.iter().flatten() {
                let end = if vertical {
                    g.y + g.cell_h
                } else {
                    g.x + g.cell_w
                };
                assert!(end <= 40.0 + 150.0 + 0.5, "{css} {vertical}: {end}");
            }
        }
    }
}

#[test]
fn keep_all_breaks_only_after_spaces_and_punctuation() {
    let css = "p { word-break: keep-all }";
    for (text, words) in [
        (
            "우리는 학교에서 친구들과 공부를 합니다 우리는 학교에서",
            "우리는 학교에서 친구들과 공부를 합니다 우리는 학교에서",
        ),
        (
            "東京都内の、大阪府内の、京都府内の、福岡県内の",
            "東京都内の 大阪府内の 京都府内の 福岡県内の",
        ),
        (
            "第2章の説明 第3章の説明 第4章の説明",
            "第2章の説明 第3章の説明 第4章の説明",
        ),
    ] {
        let words: Vec<&str> = words.split(' ').collect();
        for vertical in [false, true] {
            for width in [150.0, 170.0, 200.0] {
                assert_whole(text, &words, css, vertical, width);
            }
        }
    }
}

#[test]
fn keep_all_keeps_punctuation_off_the_line_head() {
    let text = "東京都内の。大阪府内の。京都府内の。";
    for width in (110..260).step_by(5) {
        for line in lines(
            &format!("<p>{text}</p>"),
            "p { word-break: keep-all }",
            false,
            width as f32,
        ) {
            assert_ne!(line[0].ch, '。', "{width}");
        }
    }
}

#[test]
fn keep_all_is_inherited_and_reset() {
    let body = "<div style=\"word-break: keep-all\"><p style=\"word-break: normal\">가나다라마바사아자차카타파하</p></div>";
    assert!(lines(body, "", false, 150.0)[0].len() >= 6);
}

/// 切れ目の無い長い字の列でも、時間が 2 乗に増えない。
#[test]
fn long_unbroken_runs_do_not_take_quadratic_time() {
    for (unit, css) in [
        ("ש", ""),
        ("가", "p { word-break: keep-all }"),
        ("(가", "p { word-break: keep-all }"),
    ] {
        crate::test_scaling::assert_not_quadratic(unit, 4_000, |n| {
            let body = format!("<p>{}</p>", unit.repeat(n));
            let stopwatch = crate::test_scaling::Stopwatch::start();
            let laid = pages(&body, css, false, 300.0);
            assert!(!laid.is_empty());
            stopwatch.elapsed()
        });
    }
}

#[test]
fn overflow_wrap_keeps_words_that_fit_on_a_line() {
    let latin = "alpha bravo charlie delta echo foxtrot golf hotel";
    let hebrew = "שלום עולם ראשון שלום עולם אחרון";
    for value in ["break-word", "anywhere"] {
        let css = format!("p {{ overflow-wrap: {value}; hyphens: none }}");
        for text in [latin, hebrew] {
            let words: Vec<&str> = text.split(' ').collect();
            for width in [120.0, 150.0, 200.0] {
                assert_whole(text, &words, &css, false, width);
            }
        }
    }
}

/// 行より長い語は、ブロックに指定しても行内の要素に指定しても、行の中で切る。
#[test]
fn overflow_wrap_cuts_only_a_word_longer_than_a_line() {
    let word = "abcdefghij".repeat(5);
    for value in ["break-word", "anywhere"] {
        for body in [
            format!("<p style=\"overflow-wrap: {value}\">{word}</p>"),
            format!("<p><span style=\"overflow-wrap: {value}\">{word}</span></p>"),
        ] {
            for vertical in [false, true] {
                let lines = lines(&body, "", vertical, 150.0);
                assert!(lines.len() > 1, "{body} {vertical}");
                assert_eq!(lines.iter().map(Vec::len).sum::<usize>(), 50, "{body}");
                for g in lines.iter().flatten() {
                    let end = if vertical {
                        g.y + g.cell_h
                    } else {
                        g.x + g.cell_w
                    };
                    assert!(end <= 40.0 + 150.0 + 0.5, "{body} {vertical}: {end}");
                }
            }
        }
    }
}

#[test]
fn break_all_still_splits_words_that_fit() {
    let css = "p { word-break: break-all }";
    let lines = lines("<p>abcdefgh ijklmnop</p>", css, false, 150.0);
    assert!(lines[0].iter().any(|g| g.ch == 'i'), "1 行目が空きを残した");
}

/// `anywhere` は表の列の最小の幅を字の単位にする。`break-word` は語の単位のまま。
#[test]
fn only_anywhere_narrows_a_table_column_below_its_longest_word() {
    let word = "abcdefghijklmnopqr";
    let filler = "漢字".repeat(20);
    let word_lines = |value: &str| {
        let body = format!(
            "<table><tr><td style=\"overflow-wrap: {value}\">{word}</td><td>{filler}</td></tr></table>"
        );
        let mut rows = std::collections::BTreeSet::new();
        for page in pages(&body, "", false, 300.0) {
            for item in &page.items {
                if let DisplayItem::Glyph(g) = item {
                    if g.ch.is_ascii() {
                        rows.insert(g.y.round() as i64);
                    }
                }
            }
        }
        rows.len()
    };
    assert_eq!(word_lines("break-word"), 1);
    assert!(word_lines("anywhere") > 1);
}

#[test]
fn inter_character_justification_opens_keep_all_runs_but_not_spaced_scripts() {
    // 1 行目の字の間（空白をまたがない）の送り。
    let inner = |text: &str, css: &str| -> Vec<f32> {
        lines(&format!("<p>{text}</p>"), css, false, 190.0)[0]
            .windows(2)
            .filter(|w| w[0].ch != ' ' && w[1].ch != ' ')
            .map(|w| ((w[1].x - w[0].x).abs() * 8.0).round() / 8.0)
            .collect()
    };
    let left = "p { text-align: left; word-break: keep-all }";
    let auto = "p { text-align: justify; word-break: keep-all }";
    let inter = "p { text-align: justify; word-break: keep-all; text-justify: inter-character }";
    let korean = "우리는 학교에서 친구들과 공부를 합니다 우리는";
    assert_eq!(inner(korean, left), inner(korean, auto));
    assert_ne!(inner(korean, left), inner(korean, inter));
    let hebrew = "שלום עולם ראשון שלום עולם ראשון שלום";
    assert_eq!(inner(hebrew, left), inner(hebrew, inter));
}

/// ルビと縦中横を含む keep-all の並びと、約物の前の並びも、行の途中で切れない。
#[test]
fn keep_all_covers_ruby_and_combined_digits() {
    let css = "p { word-break: keep-all }";
    let body = "<p>東京<ruby>都内<rt>とない</rt></ruby>で2024年の春。大阪府内で2025年の秋。京都府内で2026年の夏。</p>";
    for vertical in [false, true] {
        // どの並びも行に収まる幅。
        for width in 270..420 {
            for line in lines(body, css, vertical, width as f32) {
                let first = line.iter().min_by_key(|g| g.char_offset).unwrap();
                assert!(
                    "東大京".contains(first.ch) || "とない".contains(first.ch),
                    "{width} {vertical}: {}",
                    first.ch
                );
            }
        }
    }
}

/// `anywhere` の語が段落の途中から始まるときは、まず次の行へ送り、行より長い分だけを切る。
#[test]
fn a_long_anywhere_word_moves_to_the_next_line_before_it_is_cut() {
    let word = "abcdefghij".repeat(5);
    let body = format!("<p style=\"overflow-wrap: anywhere\">xy {word}</p>");
    let lines = lines(&body, "p { hyphens: none }", false, 150.0);
    let text = |line: &[GlyphPlacement]| line.iter().map(|g| g.ch).collect::<String>();
    assert_eq!(text(&lines[0]).trim_end(), "xy");
    assert!(lines[1].len() > 1 && text(&lines[1]).starts_with("abc"));
    assert_eq!(lines[1..].iter().map(Vec::len).sum::<usize>(), 50);
}

/// 語の途中の行内要素から `anywhere` になるときは、指定のある側だけを切る。
#[test]
fn overflow_wrap_that_changes_inside_a_word_cuts_the_marked_part() {
    let tail = "abcdefghij".repeat(5);
    let body = format!("<p>xyz<span style=\"overflow-wrap: anywhere\">{tail}</span></p>");
    for vertical in [false, true] {
        let lines = lines(&body, "p { hyphens: none }", vertical, 150.0);
        assert!(lines.len() > 2, "{vertical}");
        assert_eq!(
            lines[0].iter().take(3).map(|g| g.ch).collect::<String>(),
            "xyz"
        );
        assert_eq!(lines.iter().map(Vec::len).sum::<usize>(), 53, "{vertical}");
        for g in lines.iter().flatten() {
            let end = if vertical {
                g.y + g.cell_h
            } else {
                g.x + g.cell_w
            };
            assert!(end <= 40.0 + 150.0 + 0.5, "{vertical}: {end}");
        }
    }
}

/// `hyphens: manual` の `anywhere` の語は、ハイフンの位置を推測せず、行に入る語を丸ごと次の行へ送る。
#[test]
fn manual_hyphens_add_no_guessed_break_to_an_anywhere_word() {
    let text = "letter letter letter letter letter";
    let css = "p { overflow-wrap: anywhere; hyphens: manual }";
    let words: Vec<&str> = text.split(' ').collect();
    for width in [100.0, 130.0, 160.0] {
        assert_whole(text, &words, css, false, width);
        let lines = lines(&format!("<p>{text}</p>"), css, false, width);
        assert!(lines.iter().flatten().all(|g| g.ch != '-'), "{width}");
    }
}

/// keep-all の並びが表の列の中にあるときは、和欧間の空きも含めた幅の列にする。
#[test]
fn a_table_column_holds_a_keep_all_run_with_its_automatic_spaces() {
    let body = "<table><tr><td>2024年で2025年</td><td>春夏秋冬春夏秋冬春夏秋冬春夏秋冬春夏秋冬春夏秋冬</td></tr></table>";
    let css = "td { word-break: keep-all; padding: 0 } td + td { word-break: normal }";
    // 並びと、隣の列の 1 字が入る幅から。
    for width in 250..420 {
        let rows = lines(body, css, false, width as f32);
        let first: Vec<&GlyphPlacement> = rows
            .iter()
            .flatten()
            .filter(|g| g.char_offset < 11)
            .collect();
        assert!(
            first.iter().all(|g| (g.y - first[0].y).abs() < 1.0),
            "{width}"
        );
    }
}

/// 空きが大量に続く段落でも、空きの次の項目を調べる数は、空きの数に比例する。
#[test]
fn many_spaces_do_not_take_quadratic_lookahead() {
    use crate::layout::SPACE_LOOKAHEAD_WORK;
    let run = "\u{3000}".repeat(500);
    for (text, runs) in [
        (format!("あ{run}い{run}う"), 2),
        // 行末に置けない括弧は次の行へ送るので、同じ並びをもう一度調べる。
        (format!("ああああああああ（{run}い（{run}う"), 2),
    ] {
        for width in (60..260).step_by(7) {
            SPACE_LOOKAHEAD_WORK.with(|c| c.set(0));
            let laid = pages(&format!("<p>{text}</p>"), "", true, width as f32);
            assert!(!laid.is_empty());
            let work = SPACE_LOOKAHEAD_WORK.with(std::cell::Cell::get);
            assert!(work > 0 && work <= 2 * 500 * runs, "{width}: {work}");
        }
    }
}

/// 行内要素が語の途中で始まっても終わっても、そこでは折り返さない。
#[test]
fn inline_elements_do_not_open_a_break_inside_a_word() {
    for (body, words) in [
        (
            "con<em>cern</em>ed con<a href=\"#x\">cern</a>ed con<span>cern</span>ed",
            "concerned concerned concerned",
        ),
        (
            "“<em>again</em>,” “<em>again</em>,” “<em>again</em>,”",
            "“again,” “again,” “again,”",
        ),
        (
            "note<a href=\"#n\">1</a> note<a href=\"#n\">2</a> note<a href=\"#n\">3</a>",
            "note1 note2 note3",
        ),
        (
            "של<em>ום</em> של<em>ום</em> של<em>ום</em> של<em>ום</em>",
            "שלום שלום שלום שלום",
        ),
    ] {
        let words: Vec<&str> = words.split(' ').collect();
        // どの語も行に収まる幅。
        for width in (130..230).step_by(10) {
            let lines = lines(
                &format!("<p>{body}</p>"),
                "p { hyphens: none }",
                false,
                width as f32,
            );
            let chars: Vec<char> = words.join(" ").chars().collect();
            for pair in lines.windows(2) {
                let end = pair[0].iter().map(|g| g.char_offset).max().unwrap() as usize;
                let next = pair[1].iter().map(|g| g.char_offset).min().unwrap() as usize;
                assert!(
                    chars[end..next].contains(&' ') || chars[next - 1] == ' ',
                    "{body} {width}: {end} {next}"
                );
            }
        }
    }
}

#[test]
fn soft_hyphens_break_only_when_hyphens_allow_them() {
    let body = "<p>aaaa abcdef\u{ad}ghijkl aaaa abcdef\u{ad}ghijkl</p>";
    let split = |css: &str| {
        (150..220).step_by(5).any(|width| {
            lines(body, css, false, width as f32)
                .iter()
                .any(|line| line.first().is_some_and(|g| g.ch == 'g'))
        })
    };
    assert!(split("p { hyphens: manual }"));
    assert!(!split("p { hyphens: none }"));
}

#[test]
fn break_all_and_japanese_still_break_at_element_boundaries() {
    let break_all = lines(
        "<p>abcd<em>efgh</em>ijkl</p>",
        "p { word-break: break-all }",
        false,
        100.0,
    );
    assert!(break_all.len() > 1);
    let japanese =
        |body: &str| -> Vec<usize> { lines(body, "", false, 150.0).iter().map(Vec::len).collect() };
    assert_eq!(
        japanese("<p>吾輩は猫である。名前はまだ無い。どこで生れたか見当がつかぬ。</p>"),
        japanese("<p>吾輩は<em>猫で</em>ある。名前は<a href=\"#x\">まだ無い</a>。どこで生<span>れたか見当</span>がつかぬ。</p>"),
    );
}

/// 語を分けた要素が長い段落でも、時間が 2 乗に増えない。
#[test]
fn many_inline_elements_do_not_take_quadratic_time() {
    for unit in [
        "<span>a</span>",
        "<span>ש</span>",
        "<em>ab</em>\u{ad}",
        "<span>漢</span>",
    ] {
        crate::test_scaling::assert_not_quadratic(unit, 2_000, |n| {
            let body = format!("<p>{}</p>", unit.repeat(n));
            let stopwatch = crate::test_scaling::Stopwatch::start();
            let laid = pages(&body, "", false, 300.0);
            assert!(!laid.is_empty());
            stopwatch.elapsed()
        });
    }
}

/// 要素で分かれた語をハイフンの位置まで戻して分けるときは、行末にハイフンを描く。
#[cfg(feature = "hyphenation-en")]
#[test]
fn a_hyphenated_word_split_by_an_element_draws_its_hyphen() {
    let body =
        "<p lang=\"en\">consider<em>ation</em> consider<em>ation</em> consider<em>ation</em></p>";
    let text: Vec<char> = "consideration consideration consideration"
        .chars()
        .collect();
    let mut hyphenated = 0;
    for width in (130..330).step_by(1) {
        let lines = lines(body, "", false, width as f32);
        for pair in lines.windows(2) {
            let next = pair[1].iter().map(|g| g.char_offset).min().unwrap() as usize;
            if text[next - 1] == ' ' || text[next] == ' ' {
                continue;
            }
            let end = pair[0].iter().map(|g| g.x + g.cell_w).fold(0.0, f32::max);
            assert!(pair[0].iter().any(|g| g.ch == '-'), "{width}: {next}");
            assert!(end <= 40.0 + width as f32 + 0.5, "{width}: {end}");
            hyphenated += 1;
        }
    }
    assert!(hyphenated > 0);
}

/// 行ごとの、置いた字の位置。
fn offsets(body: &str, css: &str, width: f32) -> Vec<Vec<u32>> {
    lines(body, css, false, width)
        .iter()
        .map(|line| {
            let mut at: Vec<u32> = line.iter().map(|g| g.char_offset).collect();
            at.sort_unstable();
            at
        })
        .collect()
}

#[test]
fn an_element_holding_only_a_no_break_space_changes_no_line() {
    for (plain, marked) in [
        (
            "10\u{a0}000 10\u{a0}000 10\u{a0}000 10\u{a0}000",
            "10<span>\u{a0}</span>000 10<span>\u{a0}</span>000 10<span>\u{a0}</span>000 10<span>\u{a0}</span>000",
        ),
        (
            "le «\u{202f}mot » le «\u{202f}mot » le «\u{202f}mot »",
            "le «<span>\u{202f}</span>mot » le «<span>\u{202f}</span>mot » le «<span>\u{202f}</span>mot »",
        ),
    ] {
        for css in ["p { hyphens: none }", ""] {
            for width in (90..260).step_by(3) {
                assert_eq!(
                    offsets(&format!("<p>{marked}</p>"), css, width as f32),
                    offsets(&format!("<p>{plain}</p>"), css, width as f32),
                    "{marked} {width}"
                );
            }
        }
    }
}

#[test]
fn a_wbr_still_breaks_a_word() {
    for (body, css) in [
        ("<p>abcdefgh<wbr>ijklmnop</p>", "p { hyphens: none }"),
        (
            "<p>가나다라마바<wbr>사아자차카타</p>",
            "p { word-break: keep-all }",
        ),
    ] {
        let lines = lines(body, css, false, 150.0);
        assert_eq!(lines.len(), 2, "{body}");
    }
}

#[test]
fn right_to_left_words_split_by_elements_stay_whole() {
    let text = "שלום עולם שלום עולם שלום עולם";
    let body = "<p>ש<b>לו</b>ם עו<i>לם</i> ש<b>לו</b>ם עו<i>לם</i> ש<b>לו</b>ם עו<i>לם</i></p>";
    let words: Vec<&str> = text.split(' ').collect();
    for width in (100..240).step_by(3) {
        let lines = offsets(body, "", width as f32);
        let mut from = 0u32;
        for word in &words {
            let end = from + word.chars().count() as u32;
            let on = lines
                .iter()
                .filter(|line| line.iter().any(|at| (from..end).contains(at)))
                .count();
            assert_eq!(on, 1, "{word} {width}");
            from = end + 1;
        }
    }
}

#[test]
fn keep_all_stays_across_soft_hyphens_when_hyphens_are_none() {
    let css = "p { word-break: keep-all; hyphens: none }";
    for word in [
        "가나\u{ad}다라",
        "가나\u{ad}\u{ad}다라",
        "가나\u{ad}<b>다라</b>",
        "가나<b>\u{ad}다라</b>",
    ] {
        let body = format!("<p>{word} {word} {word} {word}</p>");
        for width in (90..220).step_by(5) {
            for line in lines(&body, css, false, width as f32) {
                let letters = line.iter().filter(|g| g.ch != ' ').count();
                assert_eq!(letters % 4, 0, "{word} {width}");
            }
        }
    }
}

/// 横書きの本文 1 つ分の組版。幅と設定を変えて何度も組む。
fn session(body: &str, css: &str) -> BookSession {
    let book = Inner {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html lang=\"en\"><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        css: format!("p {{ text-indent: 0; margin: 0 }} {css}"),
        ..Default::default()
    }
    .into_test_book();
    engine().session(book).unwrap()
}

/// 字 21 px、行の長さ `width` px で組んだ行。置いた順に、行の位置が変わる所で分ける
/// （段組でも、隣の段の行を 1 つにまとめない）。
fn rows(
    session: &mut BookSession,
    hyphenation: Hyphenation,
    width: f32,
) -> Vec<Vec<GlyphPlacement>> {
    let settings = LayoutSettings {
        page_width: width + 80.0,
        page_height: 400.0,
        margin: Some(40.0),
        font_size: 21.0,
        hyphenation,
        ..LayoutSettings::default()
    };
    let pages = session.layout(&settings).unwrap().pages;
    let mut out: Vec<Vec<GlyphPlacement>> = Vec::new();
    for page in pages {
        let mut previous: Option<(f32, f32)> = None;
        for item in &page.items {
            if let DisplayItem::Glyph(g) = item {
                if previous.is_none_or(|(x, y)| (g.y - y).abs() > 1.0 || g.x < x) {
                    out.push(Vec::new());
                }
                previous = Some((g.x, g.y));
                out.last_mut().unwrap().push(g.clone());
            }
        }
    }
    out
}

/// 1 px ずつ幅を変えて組み、語の途中で終わる行がどれもハイフンを描いていて、行からはみ出さない
/// ことを確かめる。ハイフンが無くてよいのは、行が語の頭（か途中）から始まっていて、その語が行より
/// 長いときだけ。`text` は本文の字（要素の印を除いたもの）。描いたハイフンの数を返す。
fn assert_no_bare_word_break(
    body: &str,
    text: &str,
    css: &str,
    hyphenation: Hyphenation,
    widths: std::ops::Range<u32>,
    line_width: impl Fn(f32) -> f32,
) -> usize {
    let text: Vec<char> = text.chars().collect();
    let letter = |i: usize| text[i].is_ascii_alphabetic() || text[i] == '\u{ad}';
    // 語を 1 行に組んだ幅。
    let mut widths_of_words = std::collections::HashMap::new();
    let mut word_width = |word: String| {
        *widths_of_words.entry(word.clone()).or_insert_with(|| {
            rows(
                &mut session(&format!("<p>{word}</p>"), ""),
                Hyphenation::Off,
                4000.0,
            )
            .iter()
            .flatten()
            .map(|g| g.x + g.cell_w - 40.0)
            .fold(0.0, f32::max)
        })
    };
    let mut hyphens = 0;
    let mut laid = session(body, css);
    for width in widths {
        let width = width as f32;
        let lines = rows(&mut laid, hyphenation, width);
        for pair in lines.windows(2) {
            let next = pair[1].iter().map(|g| g.char_offset).min().unwrap() as usize;
            if next == 0 || next >= text.len() || !letter(next) || !letter(next - 1) {
                continue;
            }
            if pair[0].iter().any(|g| g.ch == '-') {
                hyphens += 1;
                continue;
            }
            let chunk = |i: usize| {
                let c = text[i];
                c == '\u{ad}' || c.is_ascii_graphic() || matches!(c, '“' | '”' | '‘' | '’')
            };
            let start = (0..next).rev().take_while(|&i| chunk(i)).last().unwrap();
            let end = (next..text.len()).take_while(|&i| chunk(i)).last().unwrap() + 1;
            let first = pair[0].iter().map(|g| g.char_offset).min().unwrap() as usize;
            let word: String = text[start..end]
                .iter()
                .filter(|c| **c != '\u{ad}')
                .collect();
            assert!(
                // 分けて整形すると字詰めの分だけ広くなるので、1 px の差は許す。
                first >= start && word_width(word.clone()) + 1.0 > line_width(width),
                "幅 {width}: {word} が {next} 字目でハイフンなしに切れた（{css} {hyphenation:?}）"
            );
        }
    }
    hyphens
}

#[test]
fn a_line_never_ends_inside_a_word_without_a_hyphen() {
    let plain = "consideration consideration consideration";
    let mixed = "A little consideration of the international organization, \
                 (responsibility) and “understanding” is necessary.";
    let japanese = "これは consideration という語と internationalization という語を含む文章です。\
                    「responsibility」も含みます。";
    let soft = "aaaa incom\u{ad}pre\u{ad}hen\u{ad}si\u{ad}bil\u{ad}ity bb \
                incom\u{ad}pre\u{ad}hen\u{ad}si\u{ad}bil\u{ad}ity";
    let split = "a consider<em>ation</em> of inter<span>national</span>iza<a href=\"#x\">tion</a> \
                 and con<em>sid</em>eration";
    let split_text = "a consideration of internationalization and consideration";
    let mut drawn = 0;
    for (css, setting) in [
        ("", Hyphenation::Auto),
        ("", Hyphenation::FollowCss),
        ("", Hyphenation::Off),
        ("p { hyphens: auto }", Hyphenation::Off),
        ("p { hyphens: manual }", Hyphenation::Auto),
        ("p { hyphens: none }", Hyphenation::Auto),
        ("p { text-align: justify }", Hyphenation::Auto),
        ("p { text-wrap: balance }", Hyphenation::Auto),
    ] {
        for text in [plain, mixed, japanese, soft] {
            let body = format!("<p>{text}</p>");
            drawn += assert_no_bare_word_break(&body, text, css, setting, 60..260, |w| w);
        }
        let body = format!("<p>{split}</p>");
        drawn += assert_no_bare_word_break(&body, split_text, css, setting, 60..260, |w| w);
    }
    assert!(drawn > 0);
}

#[cfg(feature = "hyphenation-en")]
#[test]
fn a_line_in_a_column_or_a_cell_never_ends_inside_a_word_without_a_hyphen() {
    let text = "A little consideration of the international organization is necessary.";
    let columns = format!("<div style=\"column-count: 2; column-gap: 20px\"><p>{text}</p></div>");
    let drawn = assert_no_bare_word_break(&columns, text, "", Hyphenation::Auto, 200..520, |w| {
        (w - 20.0) / 2.0
    });
    assert!(drawn > 0);
    let table = format!("<table><tr><td><p>{text}</p></td></tr></table>");
    let drawn =
        assert_no_bare_word_break(&table, text, "", Hyphenation::Auto, 80..300, |w| w - 30.0);
    assert!(drawn > 0);
}

/// 分ける位置の多い語が並んでも、行より長い語でも、時間が 2 乗に増えない。
#[test]
fn hyphenated_words_do_not_take_quadratic_time() {
    for unit in ["consideration ", "consideration", "con<em>sider</em>ation "] {
        crate::test_scaling::assert_not_quadratic(unit, 1_000, |n| {
            let body = format!("<p>{}</p>", unit.repeat(n));
            let stopwatch = crate::test_scaling::Stopwatch::start();
            let laid = pages(&body, "", false, 130.0);
            assert!(!laid.is_empty());
            stopwatch.elapsed()
        });
    }
}

/// 字 1 つより狭い行でも、止まらず、字が消えない。
#[test]
fn very_narrow_lines_keep_every_character() {
    let text = "consideration (international) organization";
    let soft = "incom\u{ad}pre\u{ad}hen\u{ad}sible";
    for (body, css) in [
        (format!("<p>{text}</p>"), ""),
        (format!("<p>{text}</p>"), "p { overflow-wrap: anywhere }"),
        (
            format!("<p>{text}</p>"),
            "p { overflow-wrap: break-word; text-align: justify }",
        ),
        (format!("<p>{soft}</p>"), "p { hyphens: manual }"),
    ] {
        let mut laid = session(&body, css);
        for width in 1..60 {
            let lines = rows(&mut laid, Hyphenation::Auto, width as f32);
            let drawn: String = lines
                .iter()
                .flatten()
                .filter(|g| g.ch != '-' && g.ch != ' ')
                .map(|g| g.ch)
                .collect();
            let want: String = body[3..body.len() - 4]
                .chars()
                .filter(|&c| c != ' ' && c != '\u{ad}')
                .collect();
            assert_eq!(drawn, want, "{css} {width}");
        }
    }
}

#[test]
fn justified_lines_open_no_gap_at_a_hyphenation_point() {
    let plain = "A little consideration of the international organization is \
                 necessary, and responsibility develops through conversation.";
    let soft = "A little con\u{ad}sid\u{ad}er\u{ad}a\u{ad}tion of the \
                in\u{ad}ter\u{ad}na\u{ad}tion\u{ad}al or\u{ad}gan\u{ad}i\u{ad}za\u{ad}tion is here.";
    let split = "A little consider<em>ation</em> of the inter<span>national</span> \
                 organiza<em>tion</em> is necessary here.";
    let mut checked = 0;
    for body in [plain, soft, split] {
        let mut laid = session(&format!("<p>{body}</p>"), "p { text-align: justify }");
        for width in 120..400 {
            for line in rows(&mut laid, Hyphenation::Auto, width as f32) {
                for pair in line.windows(2) {
                    let (a, b) = (&pair[0], &pair[1]);
                    if !(a.ch.is_ascii_alphabetic() && (b.ch.is_ascii_alphabetic() || b.ch == '-'))
                    {
                        continue;
                    }
                    // 本文の位置が続いていない 2 字は、ソフトハイフンを挟むか、間に空白がある。
                    if b.ch != '-' && b.char_offset > a.char_offset + 1 && body != soft {
                        continue;
                    }
                    let gap = b.x - (a.x + a.cell_w);
                    // ソフトハイフンの本文では、語の間の空きは空白の字の位置なので、ここに来ない。
                    let spaced = line.iter().any(|g| {
                        g.ch == ' '
                            && g.char_offset > a.char_offset
                            && g.char_offset < b.char_offset
                    });
                    if !spaced {
                        checked += 1;
                        assert!(
                            gap.abs() < 1.0,
                            "{body} {width}: {} {} の間が {gap}",
                            a.ch,
                            b.ch
                        );
                    }
                }
            }
        }
    }
    assert!(checked > 1000);
}

/// 語の末尾のソフトハイフンの後ろが句読点やルビのときは、ハイフンを描かず、句読点を行の頭に
/// 出さない。
#[test]
fn a_soft_hyphen_before_punctuation_or_ruby_draws_no_hyphen() {
    for tail in ["。cc", "」cc", "<ruby>漢<rt>かん</rt></ruby>cc"] {
        let mut laid = session(&format!("<p>bbbb abcdefgh\u{ad}{tail}</p>"), "");
        // 語が行に収まる幅だけ。
        for width in 130..260 {
            let lines = rows(&mut laid, Hyphenation::Auto, width as f32);
            for pair in lines.windows(2) {
                let head = pair[1][0].ch;
                assert!(
                    !matches!(head, '。' | '」'),
                    "{tail} {width}: 行頭に {head}"
                );
                assert!(
                    !(pair[0].last().unwrap().ch == '-' && !head.is_ascii()),
                    "{tail} {width}: {head} の前にハイフン"
                );
            }
        }
    }
}

/// 分かち書きする文字の語の中の分ける位置にも、両端揃えの空きを入れない。
#[test]
fn justified_lines_open_no_gap_at_a_soft_hyphen_in_a_spaced_script() {
    let word = "कमलकम\u{ad}लकमल";
    let mut laid = session(
        &format!("<p>aaaa {word} bbbb {word} cccc {word} dddd</p>"),
        "p { text-align: justify }",
    );
    let mut checked = 0;
    for width in 150..400 {
        for line in rows(&mut laid, Hyphenation::Auto, width as f32) {
            for pair in line.windows(2) {
                let (a, b) = (&pair[0], &pair[1]);
                // 本文の位置が 2 つ飛ぶのは、ソフトハイフンを挟んだ 2 字。
                if b.char_offset == a.char_offset + 2 && !a.ch.is_ascii() && !b.ch.is_ascii() {
                    checked += 1;
                    let gap = b.x - (a.x + a.cell_w);
                    assert!(gap.abs() < 1.0, "{width}: {} {} の間が {gap}", a.ch, b.ch);
                }
            }
        }
    }
    assert!(checked > 50, "{checked}");
}

/// 分ける位置の前後にルビがある語でも、語の途中でハイフンなしに行が終わらず、字が消えない。
#[cfg(feature = "hyphenation-en")]
#[test]
fn words_next_to_ruby_never_break_without_a_hyphen() {
    let ruby = "<ruby>語<rt>ごのよみ</rt></ruby>";
    let body = format!(
        "<p>aa {ruby}consideration{ruby} bb internationalization{ruby} cc {ruby}responsibility dd</p>"
    );
    let mut laid = session(&body, "");
    for width in 180..320 {
        // ルビの読みは別の段に置くので、行を比べる前に除く。
        let mut lines = rows(&mut laid, Hyphenation::Auto, width as f32);
        lines
            .iter_mut()
            .for_each(|line| line.retain(|g| !g.annotation() || g.ch == '-'));
        lines.retain(|line| !line.is_empty());
        let letters: String = lines
            .iter()
            .flatten()
            .map(|g| g.ch)
            .filter(char::is_ascii_alphabetic)
            .collect();
        assert_eq!(
            letters, "aaconsiderationbbinternationalizationccresponsibilitydd",
            "{width}"
        );
        for pair in lines.windows(2) {
            let head = &pair[1][0];
            let last = pair[0].last().unwrap();
            assert!(
                !(last.ch.is_ascii_alphabetic()
                    && head.ch.is_ascii_alphabetic()
                    && head.char_offset == last.char_offset + 1),
                "{width}: {} と {} の間でハイフンなしに切れた {:?}",
                last.ch,
                head.ch,
                lines
                    .iter()
                    .map(|l| l.iter().map(|g| g.ch).collect::<String>())
                    .collect::<Vec<_>>()
            );
        }
    }
}

/// タブの展開で組む字が本文より長くなっても、要素で分かれた語は、本文の同じ所で分ける。
#[cfg(feature = "hyphenation-en")]
#[test]
fn an_expanded_tab_does_not_move_the_hyphenation_points() {
    let body = |gap: &str| {
        format!(
            "<p lang=\"en\">aaaaaaaa{gap}incompre<em>hensibili</em>ties{gap}\
             incompre<em>hensibili</em>ties</p>"
        )
    };
    // 行末にハイフンを描いた所の、次の行の頭の本文の位置。
    let splits = |gap: &str| -> std::collections::BTreeSet<u32> {
        let mut out = std::collections::BTreeSet::new();
        for width in (140..420).step_by(3) {
            let lines = lines(
                &body(gap),
                "p { white-space: pre-wrap; tab-size: 4 }",
                false,
                width as f32,
            );
            for pair in lines.windows(2) {
                if pair[0].iter().any(|g| g.ch == '-') {
                    out.extend(pair[1].iter().map(|g| g.char_offset).min());
                }
            }
        }
        out
    };
    let (space, tab) = (splits(" "), splits("\t"));
    assert!(!tab.is_empty());
    assert_eq!(tab, space);
}
