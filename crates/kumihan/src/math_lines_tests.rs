//! 式を行に分ける所と、独立した行の式のテスト。分ける候補は試験の印で作る。

use crate::book::Inner;
use crate::book::{Book, ChapterPart};
use crate::display::{DisplayItem, GlyphPlacement, Page};
use crate::layout::{FORCE_BREAKS, NO_BREAKS, WHOLE_PAGE};
use crate::{
    BookPosition, ChapterRange, CharOffset, Engine, LayoutSettings, LayoutWarningKind, Limit,
    TextRange, WritingMode,
};

const BASELINE_RATIO: f32 = crate::display::BASELINE_RATIO;
const SERIF: &[u8] = include_bytes!("../tests/fonts/HayateTestSerif.ttf");

/// `body` だけの章を 1 つ持つ本。
fn book(body: &str) -> Book {
    // 章の中の `<style>` は読まないので、本の CSS に移す。
    let (css, body) = match body
        .strip_prefix("<style>")
        .and_then(|s| s.split_once("</style>"))
    {
        Some((css, body)) => (css.to_string(), body),
        None => (String::new(), body),
    };
    Inner {
        css,
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        ..Default::default()
    }
    .into_test_book()
}

/// 幅 600px（余白 30px、行の長さ 540px）のページに組む。`split` は試験の分ける候補を作り、
/// 偽なら候補を持たない式にする。
fn lay(body: &str, split: bool, mode: Option<WritingMode>) -> Vec<Page> {
    lay_book(book(body), split, mode)
}

fn lay_book(book: Book, split: bool, mode: Option<WritingMode>) -> Vec<Page> {
    lay_pitched(book, split, mode, None)
}

/// `pitch` は行送りの設定。
fn lay_pitched(
    book: Book,
    split: bool,
    mode: Option<WritingMode>,
    pitch: Option<f32>,
) -> Vec<Page> {
    NO_BREAKS.with(|f| f.set(!split));
    FORCE_BREAKS.with(|f| f.set(split));
    let pages = lay_with(book, mode, pitch);
    NO_BREAKS.with(|f| f.set(false));
    FORCE_BREAKS.with(|f| f.set(false));
    pages
}

/// 演算子の辞書から決まる候補のまま組む。
fn lay_as_published(book: Book, mode: Option<WritingMode>) -> Vec<Page> {
    lay_with(book, mode, None)
}

fn lay_with(book: Book, mode: Option<WritingMode>, pitch: Option<f32>) -> Vec<Page> {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let family = engine
        .load_user_font_bytes(SERIF)
        .unwrap()
        .families
        .remove(0);
    let settings = LayoutSettings {
        font_family: family,
        page_width: 600.0,
        page_height: 600.0,
        margin: Some(30.0),
        writing_mode: mode,
        line_pitch: pitch,
        ..Default::default()
    };
    engine
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
}

fn glyphs(pages: &[Page]) -> Vec<&GlyphPlacement> {
    pages
        .iter()
        .flat_map(|p| p.items.iter())
        .filter_map(|i| match i {
            DisplayItem::Glyph(g) => Some(g),
            _ => None,
        })
        .collect()
}

fn math(inner: &str) -> String {
    format!("<math xmlns=\"http://www.w3.org/1998/Math/MathML\">{inner}</math>")
}

/// `a` + 演算子の並びを式にする。数字は 1 字ずつ。
fn formula(source: &str) -> String {
    math(
        &source
            .chars()
            .map(|c| {
                if c.is_ascii_digit() {
                    format!("<mn>{c}</mn>")
                } else {
                    format!("<mo>{c}</mo>")
                }
            })
            .collect::<String>(),
    )
}

/// 横組みの行ごとの字の並び。
fn rows(pages: &[Page]) -> Vec<String> {
    let mut rows: Vec<(f32, String)> = Vec::new();
    for g in glyphs(pages) {
        // 同じ行の字は、大きさが違っても高さの範囲の中ほどが近い。
        let cell = g.cell();
        let middle = cell.y + cell.height / 2.0;
        match rows.iter_mut().find(|(at, _)| (at - middle).abs() < 10.0) {
            Some((_, row)) => row.push(g.source_char()),
            None => rows.push((middle, g.source_char().to_string())),
        }
    }
    rows.into_iter().map(|(_, row)| row).collect()
}

/// 1 行に約 13 字の式が入る段落。
fn narrow(inner: &str) -> String {
    format!("<p style=\"padding-left:340px\">{inner}</p>")
}

#[test]
fn a_formula_is_split_after_a_relation_before_a_binary_operator() {
    let pages = lay(&narrow(&formula("1+2+3=4+5+6+7+8")), true, None);
    assert_eq!(rows(&pages)[0], "1+2+3=");
}

#[test]
fn a_formula_is_split_at_the_last_binary_operator_that_fits() {
    let pages = lay(&narrow(&formula("1+2+3+4+5+6+7+8+9")), true, None);
    let rows = rows(&pages);
    assert!(rows.len() >= 2, "{rows:?}");
    assert!(rows[0].ends_with('+'), "{rows:?}");
    assert_eq!(rows.concat(), "1+2+3+4+5+6+7+8+9");
}

#[test]
fn a_forced_break_splits_a_formula_that_fits() {
    let pages = lay(&format!("<p>{}</p>", formula("1;2")), true, None);
    assert_eq!(rows(&pages), ["1;", "2"]);
}

#[test]
fn a_formula_fills_the_rest_of_a_line_before_the_next() {
    let body = narrow(&format!("前の文{}", formula("1+2+3+4+5+6+7+8+9")));
    let rows = rows(&lay(&body, true, None));
    assert!(rows[0].starts_with("前の文1+"), "{rows:?}");
}

/// 割っても、字と本文の位置は変わらない。位置の矩形は字を覆う。
#[test]
fn splitting_keeps_positions_and_rectangles() {
    let body = narrow(&format!("前{}後", formula("1+2+3+4+5=6+7+8+9")));
    let (whole, split) = (lay(&body, false, None), lay(&body, true, None));
    let text = |pages: &[Page]| -> Vec<(char, usize, usize)> {
        glyphs(pages)
            .iter()
            .map(|g| {
                let r = g.text_range();
                (g.source_char(), r.start().get(), r.end().get())
            })
            .collect()
    };
    assert_eq!(text(&split), text(&whole));
    let formula_rows = |pages: &[Page]| {
        rows(pages)
            .iter()
            .filter(|row| row.contains(['+', '=']))
            .count()
    };
    assert_eq!(formula_rows(&whole), 1);
    assert!(formula_rows(&split) >= 2);
    // 式の本文の形の全体を選ぶと、どの行の字も矩形の中にある。
    let range = crate::TextRange::new(
        glyphs(&split)[1].text_range().start(),
        glyphs(&split)[glyphs(&split).len() - 2].text_range().end(),
    );
    let rects = split[0].rects_for_range(crate::ChapterRange::new(
        split[0].range().chapter_index(),
        range,
    ));
    for g in &glyphs(&split)[1..glyphs(&split).len() - 1] {
        let c = g.cell();
        let (x, y) = (c.x + c.width / 2.0, c.y + c.height / 2.0);
        assert!(
            rects
                .iter()
                .any(|r| x >= r.x && x <= r.x + r.width && y >= r.y && y <= r.y + r.height),
            "{c:?} {rects:?}"
        );
    }
}

/// 同じ行のベースラインは、どの区切りでも行の中の同じ所にある。
#[test]
fn pieces_keep_the_baseline_of_the_formula() {
    for mode in [None, Some(WritingMode::Vertical)] {
        let body = format!(
            "<p style=\"padding-left:340px\">{}</p>",
            math(&format!(
                "<mfrac><mn>1</mn><mn>2</mn></mfrac>{}",
                "<mo>+</mo><mn>3</mn>".repeat(30)
            ))
        );
        let pages = lay(&body, true, mode);
        // 分数の外の字。大きさが同じ字は、行の中の同じ位置に並ぶ。
        let plus: Vec<(f32, f32)> = glyphs(&pages)
            .iter()
            .filter(|g| g.source_char() == '+')
            .map(|g| (g.cell().x, g.cell().y))
            .collect();
        let mut lines: Vec<f32> = plus
            .iter()
            .map(|&(x, y)| if mode.is_some() { x } else { y })
            .collect();
        lines.sort_by(f32::total_cmp);
        lines.dedup_by(|a, b| (*a - *b).abs() < 0.5);
        assert!(lines.len() > 1, "{mode:?} {lines:?}");
        // 行の間隔はどこも同じ。最後の行は下に行が無く、式を上げる量が違うことがあるので除く。
        let mut steps: Vec<f32> = lines.windows(2).map(|w| w[1] - w[0]).collect();
        steps.pop();
        assert!(
            !steps.is_empty() && steps.iter().all(|s| (s - steps[0]).abs() < 0.5),
            "{mode:?} {lines:?}"
        );
    }
}

#[test]
fn a_formula_that_can_only_split_past_the_line_shrinks_that_piece() {
    let body = narrow(&formula("111111111111111111111111+2"));
    let pages = lay(&body, true, None);
    for g in glyphs(&pages) {
        assert!(g.cell().x + g.cell().width <= 570.5, "{:?}", g.cell());
    }
    assert_eq!(rows(&pages).len(), 2);
}

#[test]
fn a_formula_whose_longest_piece_cannot_shrink_enough_is_set_as_text() {
    let body = format!(
        "<p style=\"padding-left:480px\">{}</p>",
        formula(&format!("{}+2", "1".repeat(40)))
    );
    let pages = lay(&body, true, None);
    for g in glyphs(&pages) {
        assert!(g.font_size() > 12.0, "{}", g.font_size());
    }
}

/// 欄の最小の幅は、割れる所の間のいちばん長い幅。
#[test]
fn a_table_column_can_be_as_narrow_as_the_longest_piece() {
    let body = format!(
        "<table><tr><td>{}</td><td>{}</td></tr></table>",
        formula("1+".repeat(30).trim_end_matches('+')),
        "あ".repeat(60),
    );
    let width = |split| {
        let pages = lay(&body, split, None);
        glyphs(&pages)
            .iter()
            .find(|g| g.source_char() == 'あ')
            .expect("the second column")
            .cell()
            .x
    };
    assert!(
        width(true) <= width(false),
        "{} {}",
        width(true),
        width(false)
    );
}

/// `display="block"` の式は、段落の途中でも独立した行の中央に置く。
#[test]
fn a_display_formula_is_on_its_own_centred_line() {
    let block = formula("1+2").replace("<math ", "<math display=\"block\" ");
    for (body, expected) in [
        (format!("<p>前{block}後</p>"), vec!["前", "1+2", "後"]),
        (format!("<p>{block}後</p>"), vec!["1+2", "後"]),
        (format!("<p>前{block}</p>"), vec!["前", "1+2"]),
        (
            format!("<p style=\"text-indent:2em\">{block}後</p>"),
            vec!["1+2", "後"],
        ),
    ] {
        let pages = lay(&body, false, None);
        assert_eq!(rows(&pages), expected, "{body}");
        let formula: Vec<_> = glyphs(&pages)
            .iter()
            .filter(|g| matches!(g.source_char(), '1' | '+' | '2'))
            .map(|g| g.cell())
            .collect();
        let middle = (formula[0].x + formula[2].x + formula[2].width) / 2.0;
        assert!((middle - 300.0).abs() < 1.0, "{body} {middle}");
        // 後ろの行は字下げせず、行の頭から。
        for g in glyphs(&pages).iter().filter(|g| g.source_char() == '後') {
            assert!((g.cell().x - 30.0).abs() < 0.5, "{body} {:?}", g.cell());
        }
    }
}

#[test]
fn a_display_formula_in_a_vertical_book_is_centred_in_its_column() {
    let block = formula("1+2").replace("<math ", "<math display=\"block\" ");
    let pages = lay(
        &format!("<p>前{block}後</p>"),
        false,
        Some(WritingMode::Vertical),
    );
    let all = glyphs(&pages);
    let at = |c: char| all.iter().find(|g| g.source_char() == c).unwrap().cell();
    assert!(at('1').x < at('前').x && at('後').x < at('1').x);
    let (top, bottom) = (at('1').y, at('2').y + at('2').height);
    assert!(((top + bottom) / 2.0 - 300.0).abs() < 1.0, "{top} {bottom}");
}

/// `math` 要素に効く CSS の大きさと色が式に届き、`math` も兄弟の 1 つに数える。
#[test]
fn css_on_the_math_element_reaches_the_formula() {
    let body = format!(
        "<style>math{{font-size:200%;color:#f00}} p span:nth-child(2){{color:#00f}}</style>\
         <p>{}<span>後</span></p>",
        formula("1")
    );
    let pages = lay(&body, false, None);
    let all = glyphs(&pages);
    let one = all.iter().find(|g| g.source_char() == '1').unwrap();
    let after = all.iter().find(|g| g.source_char() == '後').unwrap();
    assert!(
        (one.font_size() - 2.0 * after.font_size()).abs() < 0.5,
        "{} {} {:?}",
        one.font_size(),
        after.font_size(),
        one.color()
    );
    assert_eq!(one.color().r, 255);
    assert_eq!(after.color().b, 255);
}

/// 行の全長に入る式は、行の残りに入らなくても分けずに次の行へ送る。
#[test]
fn a_formula_no_longer_than_the_line_is_not_split() {
    let body = narrow(&format!("前の文前の文{}", formula("1+2+3=4")));
    let rows = rows(&lay(&body, true, None));
    assert_eq!(rows, ["前の文前の文", "1+2+3=4"]);
}

/// 分ける候補が無いときは、行より長い式は縮め、ほかの式は丸ごと置く。
#[test]
fn formulas_without_break_candidates_are_laid_out_as_before() {
    let body = narrow(&format!(
        "前の文前の文{}後の文{}。{}",
        formula("1+2=3"),
        formula("1+2+3+4+5+6+7+8+9"),
        formula("4;5")
    ));
    let rows = rows(&lay(&body, false, None));
    assert_eq!(
        rows,
        ["前の文前の文", "1+2=3後の文", "1+2+3+4+5+6+7+8+9。", "4;5"]
    );
}

/// 独立した行の式は `text-align-last` によらず中央。前の行は `text-align-last` に従う。
#[test]
fn a_display_formula_is_centred_whatever_text_align_last_says() {
    let body = format!(
        "<p style=\"text-align:justify;text-align-last:right\">前の文{}後の文</p>",
        display("1+2")
    );
    let pages = lay(&body, false, None);
    let all = glyphs(&pages);
    let at = |c: char| all.iter().find(|g| g.source_char() == c).unwrap().cell();
    let (start, end) = (at('1').x, at('2').x + at('2').width);
    assert!(((start + end) / 2.0 - 300.0).abs() < 1.0, "{start} {end}");
    assert!((at('文').x + at('文').width - 570.0).abs() < 1.0);
}

/// 段落の中身が式だけなら、字下げを掛けず、空の行も作らない。
#[test]
fn a_formula_only_paragraph_drops_the_indent() {
    for body in [
        format!(
            "<p style=\"text-indent:2em\">{}</p><p>次</p>",
            display("1+2")
        ),
        format!(
            "<p style=\"text-indent:2em\"> {} </p><p>次</p>",
            display("1+2")
        ),
    ] {
        let pages = lay(&body, false, None);
        let all = glyphs(&pages);
        let at = |c: char| all.iter().find(|g| g.source_char() == c).unwrap().cell();
        let (start, end) = (at('1').x, at('2').x + at('2').width);
        assert!(((start + end) / 2.0 - 300.0).abs() < 1.0, "{start} {end}");
        assert!(at('1').y - 30.0 < at('1').height, "{:?}", at('1'));
        assert!(at('次').y - at('1').y < 3.0 * at('1').height);
    }
}

/// `math` の指定で読むのは、大きさ・色・字体・表示するかどうかだけ。`display: block` は属性と同じ。
#[test]
fn css_on_the_math_element_is_limited() {
    let laid = |css: &str| {
        lay(
            &format!("<style>math{{{css}}}</style><p>前{}後</p>", formula("1+2")),
            false,
            None,
        )
    };
    let shapes = |pages: &[Page]| {
        pages
            .iter()
            .flat_map(|p| p.items.iter())
            .filter(|i| matches!(i, DisplayItem::Rect(_)))
            .count()
    };
    assert_eq!(rows(&laid("display:none")), ["前後"]);
    let hidden = laid("visibility:hidden");
    assert!(glyphs(&hidden)
        .iter()
        .filter(|g| "1+2".contains(g.source_char()))
        .all(|g| g.color().a == 0));
    // `visibility: collapse` は、表の行と列のほかは `hidden` と同じで、場所は残る。
    let collapsed = laid("visibility:collapse");
    assert_eq!(glyphs(&collapsed).len(), glyphs(&hidden).len());
    assert_eq!(glyphs(&collapsed)[4].cell(), glyphs(&hidden)[4].cell());
    for block in ["block", "block math", "math block"] {
        assert_eq!(
            rows(&laid(&format!("display:{block}"))),
            ["前", "1+2", "後"],
            "{block}"
        );
    }
    for inline in ["inline math", "math inline", "math"] {
        assert_eq!(rows(&laid(&format!("display:{inline}"))), ["前1+2後"]);
    }
    let boxed = laid("border:2px solid; background:#f00; margin:3em; padding:2em");
    assert_eq!(rows(&boxed), ["前1+2後"]);
    assert_eq!(shapes(&boxed), 0);
    assert_eq!(glyphs(&boxed)[1].cell(), glyphs(&laid(""))[1].cell());
}

/// 表のセル、回り込みの横、リンクの中、折り返さない段落でも、独立した行になる。
#[test]
fn a_display_formula_is_on_its_own_line_inside_other_boxes() {
    let inner = format!("前{}後", display("1+2"));
    for body in [
        format!("<table><tr><td>{inner}</td></tr></table>"),
        format!("<p><a href=\"#x\">{inner}</a></p>"),
        format!("<p style=\"white-space:nowrap\">{inner}</p>"),
        format!("<div style=\"float:right;width:100px\">浮</div><p>{inner}</p>"),
    ] {
        let rows = rows(&lay(&body, false, None));
        let at = rows.iter().position(|row| row == "1+2");
        assert!(at.is_some(), "{body}: {rows:?}");
    }
}

/// 独立した行の式の直後の読点は、次の行の頭に置く。式の行は変わらない。
#[test]
fn punctuation_after_a_display_formula_starts_the_next_line() {
    let body = format!("<p>前{}、後</p>", display("1+2"));
    assert_eq!(rows(&lay(&body, false, None)), ["前", "1+2", "、後"]);
}

/// ページを分けない式は、続きの行まで同じページに置く。
#[test]
fn a_formula_that_must_stay_on_one_page_is_moved_as_a_whole() {
    let pages_of = |pages: &[Page]| -> Vec<usize> {
        pages
            .iter()
            .map(|p| {
                p.items
                    .iter()
                    .filter(|i| matches!(i, DisplayItem::Glyph(g) if g.source_char() == '+'))
                    .count()
            })
            .collect()
    };
    let spacer = (1..40)
        .map(|n| {
            format!(
                "{}{}",
                "<p style=\"margin:0\">文</p>".repeat(n),
                narrow(&formula("1+2+3+4+5+6+7+8+9+1+2+3+4+5+6+7+8+9"))
            )
        })
        .find(|body| {
            pages_of(&lay(body, true, None))
                .iter()
                .filter(|&&n| n > 0)
                .count()
                == 2
        });
    let body = spacer.expect("印を立てなければ 2 ページにまたがる本文");
    WHOLE_PAGE.with(|f| f.set(true));
    let kept = pages_of(&lay(&body, true, None));
    WHOLE_PAGE.with(|f| f.set(false));
    assert_eq!(kept.iter().filter(|&&n| n > 0).count(), 1, "{kept:?}");
}

/// 表の列の最小の幅は、式を下限まで縮めた幅。長い式の列が、隣の字の列をつぶさない。
#[test]
fn a_long_formula_does_not_squeeze_the_next_table_column() {
    let body = format!(
        "<table><tr><td>{}</td><td>列の文字</td></tr></table>",
        formula(&"1+".repeat(40))
    );
    let pages = lay(&body, false, None);
    let all = glyphs(&pages);
    let at = |c: char| all.iter().find(|g| g.source_char() == c).unwrap().cell();
    assert_eq!(at('列').y, at('の').y, "{:?}", rows(&pages));
}

/// `mphantom` と `mspace` だけの式も、場所を空ける。
#[test]
fn a_formula_without_glyphs_keeps_its_space() {
    let x = |inner: &str| {
        let pages = lay(&format!("<p>前{inner}後</p>"), false, None);
        glyphs(&pages)[1].cell().x
    };
    let plain = x("");
    assert!(x(&math("<mphantom><mn>123</mn></mphantom>")) > plain + 20.0);
    assert!(x(&math("<mspace width=\"3em\"/>")) > plain + 40.0);
}

/// 字下げが行の長さと同じでも、式の前に字下げだけの行は作らない。
#[test]
fn a_formula_after_an_indent_as_wide_as_the_line_makes_no_empty_line() {
    let at = |style: &str| {
        let pages = lay(
            &format!("<p style=\"{style}\">{}</p>", formula("1+2")),
            false,
            None,
        );
        glyphs(&pages)[0].cell().y
    };
    assert_eq!(at("text-indent:540px"), at("text-indent:0"));
}

/// 置き換えの字は、行に入る語なら語の途中で分けない（`overflow-wrap: anywhere` と同じ）。
#[test]
fn text_in_place_of_a_formula_is_not_broken_in_a_word_that_fits() {
    let body = narrow(&format!("前の文{}", formula(&"1+".repeat(40))));
    let rows = rows(&lay(&body, false, None));
    assert_eq!(rows[0], "前の文", "{rows:?}");
}

/// `display="block"` の式。
fn display(source: &str) -> String {
    formula(source).replacen("<math ", "<math display=\"block\" ", 1)
}

/// 割った式の字をまたぐ検索の当たりと読み上げの文は、割らないときと同じ範囲で、矩形は両方の行に出る。
#[test]
fn search_hits_and_speech_reach_both_lines_of_a_split_formula() {
    let body = narrow(&format!("前{}後。", formula("1+2+3+4+5=6+7+8+9")));
    let hits = crate::search::search_book(&book(&body), "5=6", &Default::default())
        .unwrap()
        .hits;
    assert_eq!(hits.len(), 1);
    let range = hits[0].range;
    let pages = lay(&body, true, None);
    let rects = pages[0].rects_for_range(range);
    let all = glyphs(&pages);
    for c in ['5', '=', '6'] {
        let cell = all.iter().find(|g| g.source_char() == c).unwrap().cell();
        let (x, y) = (cell.x + cell.width / 2.0, cell.y + cell.height / 2.0);
        assert!(
            rects
                .iter()
                .any(|r| x >= r.x && x <= r.x + r.width && y >= r.y && y <= r.y + r.height),
            "{c}: {cell:?} {rects:?}"
        );
    }
    assert!(rects.len() >= 2, "{rects:?}");
    let spoken = book(&body)
        .chapter(0)
        .unwrap()
        .speech_segments(&Default::default())
        .unwrap()
        .segments;
    assert_eq!(spoken.len(), 1);
    let covered = pages[0].rects_for_range(spoken[0].range);
    for g in &all {
        let c = g.cell();
        let (x, y) = (c.x + c.width / 2.0, c.y + c.height / 2.0);
        assert!(covered
            .iter()
            .any(|r| x >= r.x && x <= r.x + r.width && y >= r.y && y <= r.y + r.height));
    }
}

/// 式の数や、式の中の候補の数を増やしても、時間は大きさに比例する。ページを分けない式も同じ。
#[test]
fn splitting_takes_time_in_proportion_to_the_formulas() {
    let run = |body: String, whole: bool| {
        WHOLE_PAGE.with(|f| f.set(whole));
        // 組版は 1 スレッドで、呼び出し元で動く（`lay_book`）ので、CPU 時間で測れる。
        let start = crate::test_scaling::Stopwatch::start();
        lay(&body, true, None);
        let taken = start.elapsed();
        WHOLE_PAGE.with(|f| f.set(false));
        taken
    };
    let narrowest = |inner: &str| format!("<p style=\"padding-left:500px\">{inner}</p>");
    crate::test_scaling::assert_not_quadratic("割る式の数", 250, |n| {
        run(narrowest(&formula(&"1+".repeat(20)).repeat(n)), false)
    });
    crate::test_scaling::assert_not_quadratic("ページを分けない式の数", 250, |n| {
        run(narrowest(&formula(&"1+".repeat(30)).repeat(n)), true)
    });
    crate::test_scaling::assert_not_quadratic("1 段落の短い式の数", 2_500, |n| {
        run(format!("<p>{}</p>", formula("1+2").repeat(n)), false)
    });
}

/// 候補の多い式と、均して折る見出しの式も、組み終わる。
#[test]
fn many_candidates_and_balanced_lines_are_laid_out() {
    let long = math(&"<mn>1</mn><mo>+</mo>".repeat(999));
    let pages = lay(&format!("<p>{long}</p>"), true, None);
    assert_eq!(glyphs(&pages).len(), 1998);
    let title = |style: &str| {
        let inner = formula(&"1+".repeat(20)).repeat(3);
        lay(&format!("<h1 style=\"{style}\">{inner}</h1>"), true, None)
    };
    let balanced = title("text-wrap:balance");
    assert_eq!(glyphs(&balanced).len(), glyphs(&title("")).len());
    assert!(rows(&balanced).len() >= 2);
    for g in glyphs(&balanced) {
        let cell = g.cell();
        assert!(cell.x >= 29.5 && cell.x + cell.width <= 570.5, "{cell:?}");
    }
}

/// 割った式の最後の区切りの後ろの句読点は、行の頭に置かない。空の行も作らない。
#[test]
fn punctuation_after_the_last_piece_of_a_split_formula_is_not_left_at_a_line_head() {
    for terms in 2..30 {
        let source = format!("{}1", "1+".repeat(terms));
        let body = narrow(&format!("{}。後", formula(&source)));
        let lines = rows(&lay(&body, true, None));
        assert!(
            lines.iter().all(|l| !l.is_empty() && !l.starts_with('。')),
            "{terms}: {lines:?}"
        );
        assert_eq!(lines.concat(), format!("{source}。後"), "{terms}");
    }
}

/// 両端揃えの段落でも、式は同じ所で割れ、行からはみ出さない。
#[test]
fn a_split_formula_in_a_justified_paragraph_stays_in_the_line() {
    let inner = format!("前の文の字{}後の文", formula(&"1+".repeat(20)));
    let justified = lay(
        &format!("<p style=\"padding-left:340px;text-align:justify\">{inner}</p>"),
        true,
        None,
    );
    assert_eq!(rows(&justified), rows(&lay(&narrow(&inner), true, None)));
    for g in glyphs(&justified) {
        let cell = g.cell();
        assert!(cell.x + cell.width <= 570.5, "{cell:?}");
    }
}

/// 白い PNG。
fn png(width: u32, height: u32) -> Vec<u8> {
    use std::io::Write;
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let mut crc = flate2::Crc::new();
        crc.update(kind);
        crc.update(data);
        out.extend_from_slice(&crc.sum().to_be_bytes());
    }
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[1, 0, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    let row = vec![0u8; 1 + (width as usize).div_ceil(8)];
    let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    for _ in 0..height {
        enc.write_all(&row).unwrap();
    }
    chunk(&mut out, b"IDAT", &enc.finish().unwrap());
    chunk(&mut out, b"IEND", &[]);
    out
}

/// 幅 400px の画像を左に浮かせた段落。
fn beside_image(inner: &str) -> Vec<Page> {
    let mut book = book(&format!(
        "<p><img src=\"p.png\" style=\"float:left;width:400px;height:60px\"/>{inner}</p>"
    ));
    book.images
        .insert("OEBPS/p.png".to_string(), png(400, 60).into());
    lay_book(book, true, None)
}

/// 回り込みの横に入らず、回り込みの下の行には丸ごと入る式は、割らずに下へ送る。
/// 行より長い式は、横の行から割る。
#[test]
fn a_formula_that_fits_below_a_float_is_not_split_beside_it() {
    let source = "1+2+3+4+5+6+7+8+9+1+2";
    let pages = beside_image(&formula(source));
    assert_eq!(rows(&pages), [source]);
    assert!(
        glyphs(&pages)[0].cell().y >= 90.0,
        "{:?}",
        glyphs(&pages)[0]
    );
    let long = format!("{}1", "1+".repeat(100));
    let pages = beside_image(&formula(&long));
    let first = glyphs(&pages)[0].cell();
    assert!(first.x >= 430.0 && first.y < 90.0, "{first:?}");
    assert_eq!(rows(&pages).concat(), long);
}

/// 箇条書きの行頭の印だけが前にある独立した行の式は、印と同じ行に置く。
#[test]
fn a_display_formula_at_the_head_of_a_list_item_stays_beside_the_marker() {
    let body = format!("<ul><li>{}後</li></ul>", display("1+2"));
    let lines = rows(&lay(&body, false, None));
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].ends_with("1+2") && lines[0].len() > 3, "{lines:?}");
    assert_eq!(lines[1], "後");
}

/// 行の半分より手前でしか分けられない関係の記号より、後ろの演算子で分ける。
#[test]
fn a_break_early_in_the_line_gives_way_to_a_later_one() {
    let lines = rows(&lay(
        &narrow(&formula("1=2+3+4+5+6+7+8+9+1+2+3+4")),
        true,
        None,
    ));
    assert!(lines[0].ends_with('+'), "{lines:?}");
}

/// 接頭辞の付いた名前の `mphantom` も、場所を空ける。
#[test]
fn a_prefixed_formula_without_glyphs_keeps_its_space() {
    let body = "<p>前<m:math xmlns:m=\"http://www.w3.org/1998/Math/MathML\">\
                <m:mphantom><m:mn>123</m:mn></m:mphantom></m:math>後</p>";
    let pages = lay(body, false, None);
    let all = glyphs(&pages);
    assert_eq!(all.len(), 2);
    assert!(all[1].cell().x - all[0].cell().x > all[0].cell().width * 2.0);
}

/// 回り込みの下へ送った式の上の空いた行は、段落の 1 行目に数えない。字下げと `::first-line` は
/// 式の行に掛かる。
#[test]
fn skipping_below_a_float_keeps_the_first_line_for_the_formula() {
    let mut book = book(&format!(
        "<style>p {{ text-indent: 2em }} p::first-line {{ color: #ff0000 }}</style>\
         <p><img src=\"p.png\" style=\"float:left;width:400px;height:60px\"/>{}</p>",
        formula("1+2+3+4+5+6+7+8+9+1+2")
    ));
    book.images
        .insert("OEBPS/p.png".to_string(), png(400, 60).into());
    let pages = lay_book(book, true, None);
    let first = glyphs(&pages)[0];
    assert_eq!((first.color.r, first.color.g), (255, 0), "{first:?}");
    assert!(first.cell().x >= 55.0, "{first:?}");
    assert!(first.cell().y >= 90.0, "{first:?}");
}

/// 回り込みの下へ送った式の行も、割合の字下げをする段落の 1 行目として下がる。
#[test]
fn skipping_below_a_float_keeps_the_percentage_indent_for_the_formula() {
    let first = |indent: &str| {
        let mut book = book(&format!(
            "<style>p {{ text-indent: {indent} }}</style>\
             <p><img src=\"p.png\" style=\"float:left;width:400px;height:60px\"/>{}</p>",
            formula("1+2+3+4+5+6+7+8+9+1+2")
        ));
        book.images
            .insert("OEBPS/p.png".to_string(), png(400, 60).into());
        glyphs(&lay_book(book, true, None))[0].cell()
    };
    let (indented, plain) = (first("10%"), first("0"));
    assert!(plain.y >= 90.0, "{plain:?}");
    assert!(indented.x > plain.x + 20.0, "{indented:?} {plain:?}");
}

/// 1 つ目の字の高さ。
fn height_of(pages: &[Page], c: char) -> f32 {
    glyphs(pages)
        .iter()
        .find(|g| g.source_char() == c)
        .unwrap()
        .cell()
        .height
}

/// 本文に入る表では、列をまたぐセルの式も縮めない。
#[test]
fn a_formula_spanning_columns_keeps_its_size_when_the_table_fits() {
    let long = "1+".repeat(12);
    let small = lay(&format!("<p>{}</p>", formula("1+2")), false, None);
    let alone = lay(&format!("<p>{}</p>", formula(&long)), false, None);
    let table = lay(
        &format!(
            "<table><tr><td>あ</td><td>い</td></tr><tr><td colspan=\"2\">{}</td></tr></table>",
            formula(&long)
        ),
        false,
        None,
    );
    // 単独で行に入る式なので、表の中でも同じ大きさの式として、1 行に同じ並びで置く。字で置き換えた
    // 行は、演算子の前後の空きが違う。
    assert_eq!(height_of(&alone, '1'), height_of(&small, '1'));
    let spread = |pages: &[Page]| {
        let cells: Vec<_> = glyphs(pages)
            .iter()
            .filter(|g| matches!(g.source_char(), '1' | '+'))
            .map(|g| g.cell())
            .collect();
        let (first, last) = (cells[0], cells[cells.len() - 1]);
        (first.height, last.x - first.x, last.y - first.y)
    };
    let (a, t) = (spread(&alone), spread(&table));
    assert!(
        a.0 == t.0 && (a.1 - t.1).abs() < 0.1 && (a.2 - t.2).abs() < 0.1,
        "{a:?} {t:?}"
    );
}

/// 行頭の印の無い箇条書きでは、独立した行の式を中央に置く。
#[test]
fn a_display_formula_in_a_list_without_markers_is_centred() {
    let body = format!(
        "<ul style=\"list-style: none\"><li>{}</li></ul>",
        display("1+2")
    );
    let pages = lay(&body, false, None);
    assert!(
        glyphs(&pages)[0].cell().x > 200.0,
        "{:?}",
        glyphs(&pages)[0]
    );
}

/// 大きすぎて組まない式。本文には `alttext` を置く。
fn oversized(attrs: &str, alttext: &str) -> String {
    format!(
        "<math {attrs} alttext=\"{alttext}\"><annotation>{}</annotation></math>",
        "z".repeat(257 * 1024)
    )
}

/// 組まない式も、`display="block"` なら行を改めて中央に置く。
#[test]
fn replaced_display_formulas_are_on_their_own_centred_line() {
    let described = oversized("display=\"block\"", "x plus&#10;y");
    let big = format!(
        "<math display=\"block\"><mn>7</mn><annotation>{}</annotation></math>",
        "z".repeat(257 * 1024)
    );
    for (inner, expected) in [(described, "x plus y"), (big, "7")] {
        let pages = lay(&format!("<p>前{inner}後</p>"), false, None);
        let lines = rows(&pages);
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert_eq!(lines[1], expected, "{lines:?}");
        let x = glyphs(&pages)[1].cell().x;
        assert!(x > 200.0, "{x}");
    }
    let inline = oversized("", "x plus&#10;y");
    let pages = lay(&format!("<p>前{inline}後</p>"), false, None);
    assert_eq!(rows(&pages), ["前x plus y後"]);
}

/// 字で置く独立した行の式にも、`math` 要素の `display: none` が効く。行内の `alttext` の改行は、
/// 本文の空白として置く。
#[test]
fn replaced_formulas_follow_display_none_and_collapse_line_breaks() {
    let hidden = "display=\"block\" style=\"display: none\"";
    let typeset = format!("<math {hidden} alttext=\"xy\"><mi>x</mi></math>");
    for inner in [oversized(hidden, "xy"), typeset] {
        let pages = lay(&format!("<p>前{inner}後</p>"), false, None);
        assert_eq!(rows(&pages), ["前後"]);
    }
    // 中身が無くて組めない式の `alttext` も、改行を空白にする。
    let inline = "<p>前<math alttext=\"x&#10;y\"></math>後</p>";
    assert_eq!(rows(&lay(inline, false, None)), ["前x y後"]);
}

/// 独立した行の式を `noteref` の字にしたリンクも、注の参照に数える。
#[test]
fn a_formula_with_alttext_can_label_a_note_reference() {
    let body = "<p>本文<a epub:type=\"noteref\" href=\"#n\">\
                <math display=\"block\" alttext=\"*\"><mo>*</mo></math></a></p>\
                <aside epub:type=\"footnote\" id=\"n\"><p>注の中身</p></aside>";
    let references = crate::notes::note_references(&book(body))
        .unwrap()
        .references;
    assert_eq!(references.len(), 1, "{references:?}");
    assert_eq!(references[0].label, "*");
}

/// 読み上げの木にも式の字を出し、節の範囲に含める。`display: none` の式は出さない。
#[test]
fn a_formula_is_spoken_in_the_language_of_its_element() {
    let body = "<p>式。</p><p><math xml:lang=\"en\"><mi>x</mi></math></p>";
    let spoken = book(body)
        .chapter(0)
        .unwrap()
        .speech_segments(&Default::default())
        .unwrap()
        .segments;
    let languages: Vec<_> = spoken.iter().map(|s| s.language.as_deref()).collect();
    assert_eq!(languages.last(), Some(&Some("en")), "{spoken:?}");
    assert_ne!(languages[0], Some("en"));
}

#[test]
fn the_accessibility_tree_reads_formulas() {
    let alt = |attrs: &str| format!("<math {attrs} alttext=\"甲\"><mi>x</mi></math>");
    let block = "display=\"block\"";
    let body = format!(
        "<p>{}</p><p>{}後</p><p>前{}</p><p>前{}後</p><p>{}</p><p>{}</p>\
         <p>前<math style=\"display: none\"><mi>z</mi></math>後</p>",
        math("<mi>a</mi>"),
        math("<mi>b</mi>"),
        math("<mi>c</mi>"),
        alt(""),
        alt(block),
        alt(&format!("{block} style=\"display: none\"")),
    );
    // 本だけの木は CSS を見ないので、`display: none` の式も入る。
    let tree = crate::assist::accessibility_tree(&book(&body), 0).expect("chapter 0");
    let paragraphs: Vec<_> = tree
        .root()
        .children()
        .filter(|n| n.role() == crate::assist::A11yRole::Paragraph)
        .collect();
    let texts: Vec<String> = paragraphs
        .iter()
        .map(|p| p.descendants().map(|n| n.text()).collect())
        .collect();
    assert_eq!(texts, ["a", "b後", "前c", "前甲後", "甲", "甲", "前z後"]);
    for (node, text) in paragraphs.iter().zip(&texts) {
        let length = node.range().range().len();
        assert_eq!(length, text.chars().count(), "{node:?}");
    }
}

/// 組む式を `noteref` の字にしたリンクも、注の参照に数える。
#[test]
fn a_typeset_formula_can_label_a_note_reference() {
    let body = format!(
        "<p>本文<a epub:type=\"noteref\" href=\"#n\">{}</a></p>\
         <aside epub:type=\"footnote\" id=\"n\"><p>注の中身</p></aside>",
        math("<mn>1</mn>")
    );
    let references = crate::notes::note_references(&book(&body))
        .unwrap()
        .references;
    assert_eq!(references.len(), 1, "{references:?}");
    assert_eq!(references[0].label, "1");
}

/// 字で置く独立した行の式の直後の空白は、次の行の頭に見えない。
#[test]
fn a_space_after_a_display_formula_with_alttext_does_not_indent_the_next_line() {
    let x = |space: &str| {
        let body =
            format!("<p>前<math display=\"block\" alttext=\"甲\"><mi>x</mi></math>{space}後</p>");
        let pages = lay(&body, false, None);
        glyphs(&pages)
            .iter()
            .find(|g| g.source_char() == '後')
            .unwrap()
            .cell()
            .x
    };
    assert_eq!(x(" "), x(""));
}

/// `alttext` のある式も数式に組む。本文の字は `alttext` で、どの字形もその全体を指すので、
/// 一部に当たった検索は式の全体を強調する。
#[test]
fn a_formula_with_alttext_is_typeset_and_points_at_the_whole_text() {
    let body = "<p>前<math alttext=\"甲乙丙\"><mn>1</mn><mo>+</mo><mn>2</mn></math>後</p>";
    let pages = lay(body, false, None);
    assert_eq!(rows(&pages), ["前1+2後"]);
    let all = glyphs(&pages);
    for g in &all[1..4] {
        let range = g.text_range();
        assert_eq!((range.start().get(), range.end().get()), (1, 4), "{g:?}");
    }
    let hits = crate::search::search_book(&book(body), "乙", &Default::default())
        .unwrap()
        .hits;
    let range = hits[0].range;
    let rects = pages[0].rects_for_range(range);
    for g in &all[1..4] {
        let c = g.cell();
        let x = c.x + c.width / 2.0;
        assert!(
            rects.iter().any(|r| x >= r.x && x <= r.x + r.width),
            "{rects:?}"
        );
    }
}

/// 長すぎる `alttext` の式は組まず、中身の無い式は `alttext` を置く。
#[test]
fn a_formula_keeps_its_alttext_when_it_cannot_be_typeset() {
    // 属性の値は 8192 バイトで切れるので、上限を超える字の数は 1 バイトの字で作る。
    let long = "1".repeat(4097);
    let body = format!("<p><math alttext=\"{long}\"><mi>x</mi></math></p>");
    assert_eq!(rows(&lay(&body, false, None)).concat(), long);
    let body = "<p>前<math alttext=\"甲\"></math>後</p>";
    assert_eq!(rows(&lay(body, false, None)), ["前甲後"]);
}

/// 行を分けた `alttext` の式は、区切りがすべて同じ範囲を持つので、ページをまたがせない。
#[test]
fn a_split_formula_with_alttext_stays_on_one_page() {
    let source = formula("1+2+3+4+5+6+7+8+9").replacen("<math ", "<math alttext=\"甲\" ", 1);
    let pages_of = |pages: &[Page]| -> Vec<usize> {
        pages
            .iter()
            .map(|p| {
                p.items
                    .iter()
                    .filter(|i| matches!(i, DisplayItem::Glyph(g) if g.source_char() == '+'))
                    .count()
            })
            .collect()
    };
    let spacer = (1..40).map(|n| {
        format!(
            "<div style=\"height:{}px\"></div>{}",
            n * 14,
            narrow(&source)
        )
    });
    // 割った式がページの境に掛かる高さを、総当たりで含める。
    for body in spacer {
        let kept = pages_of(&lay(&body, true, None));
        assert_eq!(kept.iter().filter(|&&n| n > 0).count(), 1, "{kept:?}");
    }
}

/// 分けた式の終わりの行には、次の分けてページを分けない式の頭を置かない。組が行でつながると、
/// ページより長くなったときに、どちらの式もページの途中で分かれる。
#[test]
fn a_split_formula_does_not_start_on_the_last_line_of_the_one_before() {
    let first = formula("1+2+3+4+5+6");
    let second = math(&format!("<mi>a</mi>{}", "<mo>+</mo><mi>a</mi>".repeat(8)));
    WHOLE_PAGE.with(|f| f.set(true));
    let pages = lay(&narrow(&format!("{first}{second}")), true, None);
    WHOLE_PAGE.with(|f| f.set(false));
    let lines = rows(&pages);
    assert!(lines.len() >= 4, "{lines:?}");
    assert!(
        !lines
            .iter()
            .any(|l| l.contains(|c: char| c.is_ascii_digit()) && l.contains('a')),
        "{lines:?}"
    );
}

/// 行で分かれた `alttext` の式は、頭のキャレットが先頭の行、後ろのキャレットが最後の行に立ち、
/// 強調の矩形は行ごとに 1 つになる。
#[test]
fn a_split_formula_with_alttext_puts_the_caret_and_selection_on_its_lines() {
    let source = formula("1+2+3+4+5+6+7").replacen("<math ", "<math alttext=\"甲乙丙\" ", 1);
    for (body, vertical, published) in [
        (
            format!("<p style=\"padding-left:340px\">ab{source}</p>"),
            false,
            false,
        ),
        // 向きを設定で縦にした本では、左の余白が行の始まりになる。
        (
            format!("<p style=\"padding-left:340px\">ab{source}</p>"),
            true,
            false,
        ),
        (
            format!("<p style=\"padding-left:340px\">ab{source}</p>"),
            false,
            true,
        ),
        (
            format!("<p style=\"padding-left:340px\">ab{source}</p>"),
            true,
            true,
        ),
    ] {
        let mode = vertical.then_some(WritingMode::Vertical);
        let pages = if published {
            lay_as_published(book(&body), mode)
        } else {
            lay(&body, true, mode)
        };
        let page = &pages[0];
        let parts: Vec<&GlyphPlacement> = glyphs(&pages)
            .into_iter()
            .filter(|g| g.char_len == 3)
            .collect();
        // 行に沿った向きの位置と、行を重ねる向きの位置。
        let along = |r: crate::Rect| {
            if vertical {
                (r.y, r.y + r.height)
            } else {
                (r.x, r.x + r.width)
            }
        };
        let across = |r: crate::Rect| {
            if vertical {
                r.x + r.width / 2.0
            } else {
                r.y + r.height / 2.0
            }
        };
        let mut lines: Vec<Vec<crate::Rect>> = Vec::new();
        for part in &parts {
            let cell = part.cell();
            match lines
                .iter_mut()
                .find(|l| (across(l[0]) - across(cell)).abs() < 10.0)
            {
                Some(line) => line.push(cell),
                None => lines.push(vec![cell]),
            }
        }
        assert_eq!(lines.len(), 2, "{vertical}: {parts:?}");
        let edges: Vec<(f32, f32)> = lines
            .iter()
            .map(|l| {
                l.iter()
                    .map(|&r| along(r))
                    .fold((f32::MAX, f32::MIN), |(from, to), (a, b)| {
                        (from.min(a), to.max(b))
                    })
            })
            .collect();
        let start = BookPosition::new(0, CharOffset::new(2));
        let end = BookPosition::new(0, CharOffset::new(5));
        let pointed = |line: usize, part: f32| {
            let (from, to) = edges[line];
            let at = from + (to - from) * part;
            let other = across(lines[line][0]);
            let (x, y) = if vertical { (other, at) } else { (at, other) };
            page.position_at_point(x, y).unwrap()
        };
        for part in [0.1, 0.9] {
            assert_eq!(pointed(0, part), start, "{vertical} {part}");
            assert_eq!(pointed(1, part), end, "{vertical} {part}");
        }
        for (position, line, trailing) in [(start, 0, false), (end, 1, true)] {
            let caret = page.caret_rect(position).unwrap();
            let edge = if trailing {
                edges[line].1
            } else {
                edges[line].0
            };
            assert!(
                (along(caret).0 - edge).abs() < 1.0,
                "{vertical} {position:?}: {caret:?} {edge}"
            );
            assert!(
                (across(caret) - across(lines[line][0])).abs() < 20.0,
                "{vertical} {position:?}: {caret:?}"
            );
        }
        let range = TextRange::new(start.char_offset, end.char_offset);
        let rects = page.rects_for_range(ChapterRange::new(0, range));
        assert_eq!(rects.len(), 2, "{vertical}: {rects:?}");
        for (rect, (line, edge)) in rects.iter().zip(lines.iter().zip(&edges)) {
            assert!((across(*rect) - across(line[0])).abs() < 20.0, "{rects:?}");
            assert!(along(*rect).1 >= edge.1 - 0.5, "{rects:?} {edge:?}");
        }
    }
}

/// `alttext` が 1 字の式も、キャレットと選択では 1 つの大きな字になる。
#[test]
fn a_formula_with_a_one_character_alttext_is_one_character() {
    let source = formula("1+2+3").replacen("<math ", "<math alttext=\"甲\" ", 1);
    let pages = lay(&format!("<p>ab{source}</p>"), false, None);
    let page = &pages[0];
    let parts: Vec<&GlyphPlacement> = glyphs(&pages)
        .into_iter()
        .filter(|g| g.char_len == 1 && "1+23".contains(g.source_char()))
        .collect();
    assert_eq!(parts.len(), 5);
    let from = parts[0].cell().x;
    let to = parts[4].cell().x + parts[4].cell().width;
    let middle = parts[0].cell().y + parts[0].cell().height / 2.0;
    for (part, offset) in [(0.25, 2), (0.75, 3)] {
        let at = page
            .position_at_point(from + (to - from) * part, middle)
            .unwrap();
        assert_eq!(at.char_offset.get(), offset, "{part}");
    }
    let range = TextRange::new(CharOffset::new(2), CharOffset::new(3));
    let rects = page.rects_for_range(ChapterRange::new(0, range));
    assert_eq!(rects.len(), 1, "{rects:?}");
}

/// 行送りより幅の広い立てた式は、列を広げて置き、式の強調は 1 つの矩形になる。
#[test]
fn an_upright_formula_wider_than_the_line_pitch_is_highlighted_as_one() {
    let formula =
        math("<mn>111</mn>").replace("<math ", "<math alttext=\"one\" style=\"font-size:3em\" ");
    let body = format!("<p>前{formula}後</p>");
    // 式を大きくし、行送りを狭くする。
    let pages = lay_pitched(book(&body), false, Some(WritingMode::Vertical), Some(4.0));
    let all = glyphs(&pages);
    let range = all
        .iter()
        .find(|g| g.source_char() == '1')
        .unwrap()
        .text_range();
    let digits = all.iter().filter(|g| g.text_range() == range).count();
    assert_eq!(digits, 3);
    let chapter = pages[0].range().chapter_index();
    let rects = pages[0].rects_for_range(ChapterRange::new(chapter, range));
    assert_eq!(rects.len(), 1, "{rects:?}");
    let column = pages[0].lines()[0].rect();
    assert!(column.width > 90.0, "{column:?}");
}

/// 縦組みの本の横の段落は、式のために足した厚みも数えて、箱の高さに収める。
#[test]
fn rows_with_tall_formulas_in_a_turned_paragraph_stay_in_the_page() {
    let tall = math("<mfrac><mfrac><mn>1</mn><mn>2</mn></mfrac><mn>3</mn></mfrac>");
    let body = format!(
        "<p style=\"writing-mode: horizontal-tb\">{}</p>",
        format!("前の文前の文{tall}<br/>").repeat(30)
    );
    let mut vertical_book = book(&body);
    vertical_book.vertical = true;
    let pages = lay_book(vertical_book, false, None);
    assert_eq!(
        glyphs(&pages)
            .iter()
            .filter(|g| g.source_char() == '3')
            .count(),
        30
    );
    for g in glyphs(&pages) {
        let cell = g.cell();
        assert!(
            cell.y + cell.height <= 570.5,
            "{:?} {cell:?}",
            g.source_char()
        );
    }
}

/// 行を分ける候補を、演算子の辞書から作る。
fn real(body: &str) -> Vec<String> {
    rows(&lay_as_published(book(body), None))
}

#[test]
fn a_long_inline_formula_is_split_after_its_operators() {
    let pages = lay_as_published(book(&narrow(&formula("1+2+3+4+5+6+7+8+9"))), None);
    let rows = rows(&pages);
    assert!(rows.len() >= 2, "{rows:?}");
    assert!(
        rows[..rows.len() - 1].iter().all(|r| r.ends_with('+')),
        "{rows:?}"
    );
    assert_eq!(rows.concat(), "1+2+3+4+5+6+7+8+9");
    // 分けるので、字は縮めない。
    let size = glyphs(&pages)[0].font_size;
    assert!(glyphs(&pages)
        .iter()
        .all(|g| g.font_size == size && size > 15.0));
}

#[test]
fn a_long_display_formula_is_split_before_its_operators_and_indented() {
    let source = formula("1=2+3+4+5+6+7+8+9+1+2").replace("<math ", "<math display=\"block\" ");
    let pages = lay_as_published(book(&narrow(&source)), None);
    let rows = rows(&pages);
    assert!(rows.len() >= 2, "{rows:?}");
    assert!(rows[1..].iter().all(|r| r.starts_with('+')), "{rows:?}");
    // 続きの行の頭は、最初の関係の記号の後ろの字にそろう。
    let all = glyphs(&pages);
    let second = all.iter().position(|g| g.source_char() == '2').unwrap();
    let first_of = |row: usize| {
        let at: usize = rows[..row].iter().map(|r| r.chars().count()).sum();
        all[at].cell().x
    };
    assert!(first_of(1) >= all[second].cell().x - 0.5, "{rows:?}");
}

#[test]
fn a_formula_is_not_split_inside_parentheses_or_after_a_sign() {
    let body = narrow(&formula("1+2+(3+4+5+6+7)+8"));
    for row in real(&body) {
        let open = row.matches('(').count();
        assert_eq!(open, row.matches(')').count(), "{row:?}");
    }
    let body = narrow(&formula("1234567890=-12345"));
    assert!(
        real(&body).iter().all(|r| !r.ends_with('-')),
        "{:?}",
        real(&body)
    );
}

#[test]
fn a_formula_is_split_through_wrappers_but_not_inside_fractions_or_backgrounds() {
    let row = |inner: &str| {
        (1..=9)
            .map(|i| format!("<mn>{i}</mn><mo>+</mo>"))
            .collect::<String>()
            + inner
    };
    for wrapped in [
        math(&format!(
            "<mstyle><mrow>{}</mrow></mstyle>",
            row("<mn>1</mn>")
        )),
        math(&format!(
            "<semantics><mrow>{}</mrow></semantics>",
            row("<mn>1</mn>")
        )),
    ] {
        assert!(real(&narrow(&wrapped)).len() >= 2, "{wrapped}");
    }
    let frac = math(&format!(
        "<mfrac><mrow>{}</mrow><mn>2</mn></mfrac>",
        row("<mn>1</mn>")
    ));
    let shaded = math(&format!(
        "<mstyle mathbackground=\"#ff0\"><mrow>{}</mrow></mstyle>",
        row("<mn>1</mn>")
    ));
    for whole in [frac, shaded] {
        let pages = lay_as_published(book(&narrow(&whole)), None);
        let top = glyphs(&pages)[0].cell().y;
        assert!(
            glyphs(&pages)[..9]
                .iter()
                .all(|g| (g.cell().y - top).abs() < 1.0),
            "{whole}"
        );
    }
}

#[test]
fn linebreak_on_an_operator_and_a_space_is_followed() {
    let body = math("<mn>1</mn><mo linebreak=\"newline\">+</mo><mn>2</mn>");
    assert_eq!(real(&format!("<p>{body}</p>")), ["1+", "2"]);
    let body = math("<mn>1</mn><mo>+</mo><mn>2</mn><mspace linebreak=\"newline\"/><mn>3</mn>");
    assert_eq!(real(&format!("<p>{body}</p>")), ["1+2", "3"]);
    let body =
        math("<mn>1</mn><mo linebreak=\"newline\" linebreakstyle=\"before\">+</mo><mn>2</mn>");
    assert_eq!(real(&format!("<p>{body}</p>")), ["1", "+2"]);
    let source = "<mn>1</mn><mo linebreak=\"nobreak\">+</mo>".repeat(12) + "<mn>2</mn>";
    let pages = lay_as_published(book(&narrow(&math(&source))), None);
    assert_eq!(rows(&pages).len(), 1, "{:?}", rows(&pages));
}

#[test]
fn a_long_formula_in_a_vertical_book_is_split() {
    let pages = lay_as_published(
        book(&format!("<p>{}</p>", formula(&"1+".repeat(60)))),
        Some(WritingMode::Vertical),
    );
    let mut columns: Vec<f32> = Vec::new();
    for g in glyphs(&pages) {
        let x = g.cell().x;
        if !columns.iter().any(|c| (c - x).abs() < 10.0) {
            columns.push(x);
        }
    }
    assert!(columns.len() >= 2, "{columns:?}");
}

/// 辞書の候補で分けても、字形の指す本文の位置は変わらず、背の高い区切りの行は広がって、
/// 前の行にも次の行にも掛からない。
#[test]
fn split_rows_with_tall_pieces_keep_positions_and_their_own_space() {
    let formula = math(&"<mfrac><mn>1</mn><mn>2</mn></mfrac><mo>+</mo>".repeat(12));
    let body = narrow(&format!("前の行の字<br/>{formula}<br/>次の行の字"));
    let split = lay_as_published(book(&body), None);
    let whole = lay(&body, false, None);
    let text = |pages: &[Page]| -> Vec<(char, usize, usize)> {
        glyphs(pages)
            .iter()
            .map(|g| {
                let r = g.text_range();
                (g.source_char(), r.start().get(), r.end().get())
            })
            .collect()
    };
    assert_eq!(text(&split), text(&whole));
    assert_eq!(split.len(), 1);
    let lines: Vec<crate::Rect> = split[0].lines().iter().map(|l| l.rect()).collect();
    assert!(lines.len() >= 4, "{lines:?}");
    for pair in lines.windows(2) {
        assert!(pair[0].y + pair[0].height <= pair[1].y + 0.5, "{pair:?}");
    }
    // 字の中ほどで行を決め、別の行の字どうしが重ならないことを見る。
    let cells: Vec<(usize, crate::Rect)> = glyphs(&split)
        .iter()
        .map(|g| {
            let c = g.cell();
            let middle = c.y + c.height / 2.0;
            let line = lines
                .iter()
                .position(|l| middle >= l.y && middle < l.y + l.height)
                .unwrap_or_else(|| panic!("{c:?} {lines:?}"));
            (line, c)
        })
        .collect();
    for (i, &(line, a)) in cells.iter().enumerate() {
        for &(other, b) in &cells[i + 1..] {
            let across = a.x < b.x + b.width - 0.5 && b.x < a.x + a.width - 0.5;
            let along = a.y < b.y + b.height - 0.5 && b.y < a.y + a.height - 0.5;
            assert!(line == other || !(across && along), "{a:?} {b:?} {lines:?}");
        }
    }
}

/// 組める大きさで演算子の多い式は、分ける回数が上限までで、時間は演算子の数の 2 乗にならない。
/// 要素が上限を超える数千の演算子の式は、本文の字になり、これも 2 乗にならない。
#[test]
fn a_formula_with_many_operators_is_split_a_bounded_number_of_times() {
    let body = |n: usize| format!("<p>{}</p>", math(&"<mn>1</mn><mo>+</mo>".repeat(n)));
    let lay_one = |n: usize| {
        let book = book(&body(n));
        let start = crate::test_scaling::Stopwatch::start();
        let pages = lay_as_published(book, None);
        (start.elapsed(), pages)
    };
    let pages = lay_one(999).1;
    assert_eq!(glyphs(&pages).len(), 1998);
    let lines: usize = pages.iter().map(|p| p.lines().len()).sum();
    assert!((2..=65).contains(&lines), "{lines}");
    assert_eq!(glyphs(&lay_one(3000).1).len(), 6000);
    crate::test_scaling::assert_not_quadratic("1 つの式の演算子の数", 200, |n| {
        lay_one(n).0
    });
    crate::test_scaling::assert_not_quadratic("字になる式の演算子の数", 2_000, |n| {
        lay_one(n).0
    });
}

/// 式の演算子 `target` がある行の数。横組みは字の縦の位置、縦組みは横の位置で数える。
fn lines_with(pages: &[Page], target: char, vertical: bool) -> usize {
    let mut at: Vec<(usize, f32)> = pages
        .iter()
        .enumerate()
        .flat_map(|(page, p)| {
            glyphs(std::slice::from_ref(p))
                .into_iter()
                .filter(|g| g.source_char() == target)
                .map(move |g| {
                    let cell = g.cell();
                    (page, if vertical { cell.x } else { cell.y })
                })
        })
        .collect();
    at.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    at.dedup_by(|a, b| a.0 == b.0 && (a.1 - b.1).abs() < 8.0);
    at.len()
}

fn mathml(inner: &str, block: bool) -> String {
    let display = if block { " display=\"block\"" } else { "" };
    format!("<math xmlns=\"http://www.w3.org/1998/Math/MathML\"{display}>{inner}</math>")
}

/// `1+2+…` の形の行の中身。
fn sum(terms: usize) -> String {
    (0..terms)
        .map(|n| format!("<mn>{}</mn>", n % 9 + 1))
        .collect::<Vec<_>>()
        .join("<mo>+</mo>")
}

fn as_published(body: &str) -> Vec<Page> {
    lay_as_published(book(body), None)
}

/// 伸ばした括弧が隣にはみ出しても、ほかの所では分ける。
#[test]
fn a_formula_with_tall_fences_is_still_split() {
    let tall =
        "<mfrac><mfrac><mn>1</mn><mn>2</mn></mfrac><mfrac><mn>3</mn><mn>4</mn></mfrac></mfrac>";
    for (open, close) in [("⟨", "⟩"), ("⌈", "⌉"), ("⌊", "⌋")] {
        let inner = format!(
            "<mi>x</mi><mo>=</mo><mo>{open}</mo>{tall}<mo>{close}</mo><mo>+</mo>{}",
            sum(12)
        );
        let pages = as_published(&narrow(&mathml(&inner, true)));
        assert!(
            lines_with(&pages, '+', false) >= 2,
            "{open}{close}: {:?}",
            rows(&pages)
        );
    }
}

/// 括弧で囲んでいない入れ子の行の中でも分ける。括弧で囲んだ行の中では分けない。
#[test]
fn a_formula_is_split_inside_nested_rows() {
    for wrap in ["mrow", "mstyle"] {
        let inner = format!("<mi>a</mi><mo>=</mo><{wrap}>{}</{wrap}>", sum(14));
        let pages = as_published(&narrow(&mathml(&inner, false)));
        let rows = rows(&pages);
        assert!(rows.len() >= 2, "{wrap}: {rows:?}");
        assert!(rows[0].ends_with('+'), "{wrap}: {rows:?}");
        assert_eq!(rows.concat().matches('+').count(), 13, "{wrap}: {rows:?}");
    }
    let fenced = format!(
        "<mi>a</mi><mo>=</mo><mrow><mo>(</mo>{}<mo>)</mo></mrow>",
        sum(14)
    );
    let pages = as_published(&narrow(&mathml(&fenced, false)));
    assert_eq!(lines_with(&pages, '+', false), 1, "{:?}", rows(&pages));
}

/// 浅い行で分けられるなら、入れ子の中では分けない。
#[test]
fn a_shallow_row_is_split_first() {
    let term = "<mrow><mn>1</mn><mo>+</mo><mn>2</mn></mrow>";
    let inner = [term; 8].join("<mo>+</mo>");
    let rows = rows(&as_published(&narrow(&mathml(&inner, false))));
    for row in &rows[..rows.len() - 1] {
        assert!(row.ends_with("2+"), "{rows:?}");
    }
}

/// 本文より字の多い式（空の区切りに足した区切り記号）も、どの字も本文の字を指し、
/// ページの範囲は重ならない。
#[test]
fn characters_added_to_empty_pieces_point_into_the_body() {
    let inner = "<mfenced open=\"\" close=\"\" separators=\";\"><mi>x</mi>\
                 <mspace width=\"7em\"/><mspace width=\"7em\"/></mfenced>";
    for lead in 1..30 {
        let body = format!(
            "{}{}<p>後の文</p>",
            "<p style=\"margin:0\">文</p>".repeat(lead),
            narrow(&mathml(inner, false))
        );
        let pages = as_published(&body);
        let mut lines: Vec<(f32, bool)> = Vec::new();
        for g in glyphs(&pages) {
            let (y, chars) = (g.cell().y, !g.text_range().is_empty());
            match lines.iter_mut().find(|l| (l.0 - y).abs() < 8.0) {
                Some(line) => line.1 |= chars,
                None => lines.push((y, chars)),
            }
        }
        assert!(
            lines.iter().all(|l| l.1),
            "{lead}: {lines:?} {:?}",
            rows(&pages)
        );
        for pair in pages.windows(2) {
            assert!(
                pair[0].range().end() <= pair[1].range().start(),
                "{lead}: {:?} {:?}",
                pair[0].range(),
                pair[1].range()
            );
        }
    }
}

/// 分かれる式を含む行が次のページに回って分け直されても、字は 1 度ずつ出る。
#[test]
fn a_split_formula_cut_again_on_the_next_page_keeps_every_character() {
    let image = "<div style=\"float:left;width:200px;height:200px\">浮</div>";
    let formula = mathml(&format!("<mi>a</mi><mo>=</mo>{}", sum(40)), false);
    let shapes: [(Option<WritingMode>, &str, bool); 4] = [
        (None, "", false),
        (Some(WritingMode::Vertical), "", false),
        (None, "column-count:2", false),
        (None, "", true),
    ];
    for (mode, style, fixed) in shapes {
        for lead in 1..40 {
            let body = format!(
                "<div style=\"{style}\">{}{image}<p style=\"margin:0\">{formula}</p></div>",
                "<p style=\"margin:0\">文</p>".repeat(lead)
            );
            let mut source = book(&body);
            source.fixed_layout = fixed;
            let pages = lay_as_published(source, mode);
            let all: String = glyphs(&pages)
                .iter()
                .map(|g| g.source_char())
                .filter(|c| c.is_ascii_digit() || matches!(c, 'a' | '=' | '+'))
                .collect();
            if !fixed {
                assert_eq!(all.matches('+').count(), 39, "{mode:?} {style} {lead}");
                assert_eq!(all.chars().count(), 81, "{mode:?} {style} {lead}");
            }
            for pair in pages.windows(2) {
                assert!(
                    pair[0].range().end() <= pair[1].range().start(),
                    "{mode:?} {style} {lead}"
                );
            }
        }
    }
}

/// 続きの行は、関係の記号で始まれば最初の関係の記号の頭に、ほかはその後ろにそろえる。
#[test]
fn continuation_lines_align_to_the_first_relation() {
    let terms = format!("<mi>a</mi><mo>=</mo>{}<mo>=</mo>{}", sum(4), sum(12));
    let pages = as_published(&narrow(&mathml(&terms, true)));
    let all = glyphs(&pages);
    let first = all.iter().find(|g| g.source_char() == '=').unwrap().cell();
    let mut lines: Vec<(f32, f32, char)> = Vec::new();
    for g in &all {
        let c = g.cell();
        match lines.iter_mut().find(|l| (l.0 - c.y).abs() < 8.0) {
            Some(l) if c.x < l.1 => *l = (l.0, c.x, g.source_char()),
            Some(_) => {}
            None => lines.push((c.y, c.x, g.source_char())),
        }
    }
    assert!(lines.len() >= 3, "{:?}", rows(&pages));
    assert!(lines[1..].iter().any(|l| l.2 == '='), "{:?}", rows(&pages));
    assert!(lines[1..].iter().any(|l| l.2 == '+'), "{:?}", rows(&pages));
    // 続きの行は行ごとに中央へ寄せず、同じ位置から始める。
    let plus: Vec<f32> = lines[1..]
        .iter()
        .filter(|l| l.2 == '+')
        .map(|l| l.1)
        .collect();
    assert!(
        plus.windows(2).all(|w| (w[0] - w[1]).abs() < 0.01),
        "{plus:?}"
    );
    for &(_, x, c) in &lines[1..] {
        match c {
            '=' => assert!((x - first.x).abs() < 1.0, "{x} {} {lines:?}", first.x),
            '+' => assert!(x > first.x + first.width / 2.0, "{x} {lines:?}"),
            _ => {}
        }
    }
}

/// 斜線と下線の所では分けない。
#[test]
fn a_formula_is_not_split_at_a_slash() {
    for op in ["/", "_", "\\"] {
        let inner = ["<mn>12</mn>"; 16].join(&format!("<mo>{op}</mo>"));
        let pages = as_published(&narrow(&mathml(&inner, false)));
        assert_eq!(rows(&pages).len(), 1, "{op}: {:?}", rows(&pages));
    }
}

/// `goodbreak` は演算子でない記号の後ろも候補にし、`badbreak` はほかに分けられる所が
/// あれば選ばない。
#[test]
fn line_break_hints_add_and_demote_candidates() {
    let digits = ["<mn>1</mn>"; 8].join("");
    let inner = format!("{digits}<mo linebreak=\"goodbreak\">!</mo>{digits}");
    let good = rows(&as_published(&narrow(&mathml(&inner, false))));
    assert!(good.len() == 2 && good[0].ends_with('!'), "{good:?}");

    let inner = "<mn>1</mn><mo>+</mo>".repeat(5)
        + "<mo linebreak=\"badbreak\">=</mo>"
        + &"<mn>1</mn><mo>+</mo>".repeat(5)
        + "<mn>1</mn>";
    let bad = rows(&as_published(&narrow(&mathml(&inner, false))));
    assert!(bad[0].ends_with('+'), "{bad:?}");
}

#[test]
fn a_display_formula_is_broken_into_lines_on_a_fixed_sheet() {
    let terms = formula("1+1;1+1").replace("<math ", "<math display=\"block\" ");
    let book = crate::book::BookParts {
        chapters: vec![crate::book::ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{}{terms}</body></html>", "<p>a</p>".repeat(2)).into(),
            linear: true,
            ..Default::default()
        }],
        fixed_layout: true,
        fixed_layout_pages: vec![crate::book::FixedLayoutPage {
            spine_index: 0,
            chapter_index: Some(0),
            href: "OEBPS/c.xhtml".to_string(),
            idref: None,
            linear: true,
            width: Some(600),
            height: Some(400),
            image: None,
            page_spread: None,
            text_map: None,
            has_more_than_image: false,
            reflowable: false,
            stretched: Default::default(),
        }],
        ..Default::default()
    };
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let family = engine
        .load_user_font_bytes(SERIF)
        .unwrap()
        .families
        .remove(0);
    let settings = LayoutSettings {
        font_family: family,
        ..Default::default()
    };
    FORCE_BREAKS.with(|f| f.set(true));
    let laid = engine
        .session(book.into_book())
        .unwrap()
        .fixed_layout_single_page_typeset(0, 600.0, 400.0, &settings)
        .unwrap()
        .expect("page 0");
    FORCE_BREAKS.with(|f| f.set(false));
    let ones: Vec<(f32, f32)> = glyphs(std::slice::from_ref(&laid.page))
        .iter()
        .filter(|g| g.source_char() == '1')
        .map(|g| (g.cell().x, g.cell().y))
        .collect();
    // 紙の版面は 1 枚なので、行に分けた式は全部同じ紙に積む。
    assert_eq!(ones.len(), 4);
    assert!(
        ones.iter().all(|&(x, _)| (0.0..600.0).contains(&x)),
        "{ones:?}"
    );
    assert!(ones[3].1 > ones[0].1, "{ones:?}");
}

/// MATH 表の寸法で組む。分数の分子と分母の基線は表の量だけ離れ、大きな演算子の上の添え物は、
/// 基の字の墨の上端から表の間だけ離れる。
#[test]
fn a_formula_takes_its_positions_and_glyph_heights_from_the_math_table() {
    const TABLE: &[u8] = include_bytes!("../tests/fonts/HayateTestMathTable.ttf");
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let body = engine
        .load_user_font_bytes(SERIF)
        .unwrap()
        .families
        .remove(0);
    engine.load_user_font_bytes(TABLE).unwrap();
    let inner = "<mfrac><mn>1</mn><mn>2</mn></mfrac><mover><mn>5</mn><mo>=</mo></mover>";
    let style = format!("<math style=\"font-family:'{body}',HayateTestMathTable\" ");
    let xhtml = mathml(inner, true).replace("<math ", &style);
    let settings = LayoutSettings {
        font_family: body,
        ..Default::default()
    };
    let pages = engine
        .session(book(&xhtml))
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    let all = glyphs(&pages);
    let of = |c| all.iter().find(|g| g.source_char() == c).unwrap();
    let (num, den) = (of('1'), of('2'));
    let size = num.font_size();
    let apart = den.cell().y - num.cell().y;
    assert!((apart - size * 1.7).abs() < 0.05, "{apart} {size}");
    let (base, over) = (of('5'), of('='));
    let baseline = |g: &GlyphPlacement| g.cell().y + g.font_size() * BASELINE_RATIO;
    let rise = baseline(base) - baseline(over);
    assert!((rise - size * 0.8).abs() < 0.05, "{rise} {size}");
}

/// 罫線と字形は同じ基線で組む。伸ばした矢印の軸と矢じりの墨の中央、分数の横線と「−」の墨の
/// 中央がそれぞれ同じ高さで、分子の墨と横線の間は表の値になる。
#[test]
fn rules_and_glyphs_of_a_formula_share_one_baseline() {
    const TABLE: &[u8] = include_bytes!("../tests/fonts/HayateTestMathTable.ttf");
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let body = engine
        .load_user_font_bytes(SERIF)
        .unwrap()
        .families
        .remove(0);
    engine.load_user_font_bytes(TABLE).unwrap();
    let inner = "<mfrac><mn>1</mn><mn>2</mn></mfrac><mo>\u{2212}</mo><mn>3</mn>\
                 <mover><mn>456789</mn><mo>\u{2192}</mo></mover>";
    let style = "<math style=\"font-family:HayateTestMathTable\" ";
    let xhtml = mathml(inner, true).replace("<math ", style);
    let settings = LayoutSettings {
        font_family: body,
        ..Default::default()
    };
    let pages = engine
        .session(book(&xhtml))
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    let all = glyphs(&pages);
    let of = |c| *all.iter().find(|g| g.source_char() == c).unwrap();
    let mut rects: Vec<_> = pages
        .iter()
        .flat_map(|p| &p.items)
        .filter_map(|i| match i {
            DisplayItem::Rect(r) => Some(r.rect()),
            _ => None,
        })
        .collect();
    rects.sort_by(|a, b| a.x.total_cmp(&b.x));
    let [bar, shaft] = rects.as_slice() else {
        panic!("{rects:?}");
    };
    let centre = |r: &crate::Rect| r.y + r.height / 2.0;
    // 試験の字体の「−」と矢印の墨は、基線の 0.32em 上が中央。
    let ink_centre = |g: &GlyphPlacement| g.cell().y + g.font_size() * (BASELINE_RATIO - 0.32);
    let (minus, arrow) = (of('\u{2212}'), of('\u{2192}'));
    assert!((centre(bar) - ink_centre(minus)).abs() < 0.05, "{bar:?}");
    assert!(
        (centre(shaft) - ink_centre(arrow)).abs() < 0.05,
        "{shaft:?}"
    );
    // 分子の字の墨の下端は基線。横線との間は、分子の上げから軸と線の太さの半分を引いた量。
    let numerator = of('1');
    let size = of('3').font_size();
    let gap = bar.y - (numerator.cell().y + numerator.font_size() * BASELINE_RATIO);
    assert!((gap - size * 0.54).abs() < 0.05, "{gap} {size}");
}

/// 中身が高い括弧は版の字形を、版より高ければ部品をつないだ字形を使う。版で幅が変わった分は
/// 後ろの字をずらす。大きな演算子も版で大きくする。
#[test]
fn a_formula_grows_its_fences_and_operators_with_the_glyphs_of_the_font() {
    const TABLE: &[u8] = include_bytes!("../tests/fonts/HayateTestMathTable.ttf");
    let laid = |inner: &str| {
        let mut engine = Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        let body = engine
            .load_user_font_bytes(SERIF)
            .unwrap()
            .families
            .remove(0);
        engine.load_user_font_bytes(TABLE).unwrap();
        let style = format!("<math style=\"font-family:HayateTestMathTable,'{body}'\" ");
        let xhtml = mathml(inner, true).replace("<math ", &style);
        let settings = LayoutSettings {
            font_family: body,
            ..Default::default()
        };
        let pages = engine
            .session(book(&xhtml))
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        glyphs(&pages)
            .iter()
            .map(|g| (g.source_char(), g.glyph_id, g.font_size(), g.cell().x))
            .collect::<Vec<_>>()
    };
    let count = |all: &[(char, u16, f32, f32)], c| all.iter().filter(|g| g.0 == c).count();
    let ids = |all: &[(char, u16, f32, f32)], c| {
        all.iter()
            .filter(|g| g.0 == c)
            .map(|g| g.1)
            .collect::<Vec<_>>()
    };
    let small = laid("<mrow><mo>(</mo><mn>1</mn><mo>)</mo></mrow>");
    let high = |rows: usize| {
        let tall = (0..rows).fold(String::from("<mn>1</mn>"), |inner, _| {
            format!("<mfrac>{inner}<mn>2</mn></mfrac>")
        });
        laid(&format!("<mrow><mo>(</mo>{tall}<mn>3</mn></mrow>"))
    };
    let (two, many) = (high(1), high(5));
    assert_eq!(count(&two, '('), 1);
    assert_ne!(ids(&two, '('), ids(&small, '('), "{two:?}");
    assert!(many.len() > two.len() + 4, "{many:?}");
    assert!(count(&many, '(') >= 3, "{many:?}");
    // 版の幅は元より広いので、後ろの字は右へ寄る。
    let x = |all: &[(char, u16, f32, f32)], c| all.iter().find(|g| g.0 == c).unwrap().3;
    let gap = x(&two, '3') - x(&two, '(');
    assert!(gap > x(&small, ')') - x(&small, '('), "{two:?} {small:?}");

    let base = test_glyph(TABLE, '∑');
    let sum = laid("<mo>∑</mo>");
    assert_eq!(count(&sum, '∑'), 1);
    assert_ne!(ids(&sum, '∑'), vec![base], "{sum:?}");
}

/// 字体の cmap が `c` に当てる字形。
fn test_glyph(data: &[u8], c: char) -> u16 {
    use read_fonts::TableProvider as _;
    let font = read_fonts::FontRef::from_index(data, 0).unwrap();
    let id = font.cmap().unwrap().map_codepoint(c).unwrap();
    u16::try_from(id.to_u32()).unwrap()
}

/// 添字は字体の添字向けの字形を使い、斜体の補正と角の寄せで基の右からずらす。
#[test]
fn a_formula_places_scripts_with_the_corrections_of_the_font() {
    const TABLE: &[u8] = include_bytes!("../tests/fonts/HayateTestMathTable.ttf");
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let body = engine
        .load_user_font_bytes(SERIF)
        .unwrap()
        .families
        .remove(0);
    engine.load_user_font_bytes(TABLE).unwrap();
    let inner = "<msup><mn>a</mn><mn>2</mn></msup><mo>+</mo><msup><mn>b</mn><mn>2</mn></msup>\
                 <mn>2</mn>";
    let style = format!("<math style=\"font-family:HayateTestMathTable,'{body}'\" ");
    let xhtml = mathml(inner, true).replace("<math ", &style);
    let settings = LayoutSettings {
        font_family: body,
        ..Default::default()
    };
    let pages = engine
        .session(book(&xhtml))
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    let all = glyphs(&pages);
    let of = |c| {
        all.iter()
            .filter(|g| g.source_char() == c)
            .collect::<Vec<_>>()
    };
    let (a, b, twos) = (of('a')[0], of('b')[0], of('2'));
    let step = |base: &GlyphPlacement, script: &GlyphPlacement| script.cell().x - base.cell().x;
    // 補正 0.1em と寄せ -0.05em の分だけ、`a` の上付きは `b` より右。
    let more = step(a, twos[0]) - step(b, twos[1]);
    assert!((more - a.font_size() * 0.05).abs() < 0.05, "{more}");
    let plain = test_glyph(TABLE, '2');
    assert_eq!(twos[2].glyph_id, plain);
    assert_ne!(twos[0].glyph_id, plain);
}

/// 表の無い字体でも、伸びる添え物は基の幅に合わせる。上線は矩形、`^` は字を大きくする。
#[test]
fn an_accent_stretches_to_the_width_of_its_base_without_a_math_table() {
    let base = "<mrow><mn>1</mn><mn>2</mn><mn>3</mn><mn>4</mn><mn>5</mn><mn>6</mn></mrow>";
    let laid = |accent: &str| {
        let inner = format!("<mover>{base}<mo>{accent}</mo></mover>");
        as_published(&mathml(&inner, true))
    };
    let widest = |pages: &[Page]| {
        pages
            .iter()
            .flat_map(|p| &p.items)
            .filter_map(|i| match i {
                DisplayItem::Rect(r) => Some(r.rect().width),
                _ => None,
            })
            .fold(0.0, f32::max)
    };
    let span = |pages: &[Page]| {
        let all = glyphs(pages);
        let digits: Vec<_> = all
            .iter()
            .filter(|g| g.source_char().is_ascii_digit())
            .collect();
        let right = digits.last().unwrap().cell();
        right.x + right.width - digits[0].cell().x
    };
    let line = laid("\u{af}");
    assert!(
        (widest(&line) - span(&line)).abs() < 0.5,
        "{}",
        widest(&line)
    );
    let hat = laid("^");
    let size = |c| {
        glyphs(&hat)
            .iter()
            .find(|g| g.source_char() == c)
            .unwrap()
            .font_size()
    };
    assert!(size('^') > size('1') * 1.5, "{} {}", size('^'), size('1'));
}

/// 同じ家族名で MATH 表の値だけが違う字体は、環境の鍵が違う。ページの割りの控えを使い回さない。
#[test]
fn a_font_that_differs_only_in_its_math_table_changes_the_environment_key() {
    const TABLE: &[u8] = include_bytes!("../tests/fonts/HayateTestMathTable.ttf");
    let records = u16::from_be_bytes([TABLE[4], TABLE[5]]) as usize;
    let math = (0..records)
        .map(|i| &TABLE[12 + i * 16..28 + i * 16])
        .find(|record| &record[..4] == b"MATH")
        .map(|record| u32::from_be_bytes(record[8..12].try_into().unwrap()) as usize)
        .unwrap();
    // 定数の表の先頭は、添字の大きさの百分率。
    let constants = math + u16::from_be_bytes([TABLE[math + 4], TABLE[math + 5]]) as usize;
    let mut changed = TABLE.to_vec();
    changed[constants..constants + 2].copy_from_slice(&50i16.to_be_bytes());
    let laid = |bytes: &[u8]| {
        let mut engine = Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        engine.load_user_font_bytes(SERIF).unwrap();
        engine.load_user_font_bytes(bytes).unwrap();
        let inner = "<msup><mn>2</mn><mn>3</mn></msup>";
        let styled = "<math style=\"font-family:HayateTestMathTable\" ";
        let xhtml = format!("<p>{}</p>", mathml(inner, false).replace("<math ", styled));
        let layout = engine
            .session(book(&xhtml))
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap();
        let script = glyphs(&layout.pages)
            .iter()
            .find(|g| g.source_char() == '3')
            .unwrap()
            .font_size();
        (engine.layout_environment_key(), script)
    };
    let (before, after) = (laid(TABLE), laid(&changed));
    assert!(after.1 < before.1, "{before:?} {after:?}");
    assert_ne!(before.0, after.0);
}

/// `math` の CSS の家族に MATH 表を持つものがあれば、式の字はその字体で組み、寸法を表から取る。
/// `mtext` と式の外の字は家族の先頭の字体のまま。指定が無ければ固定の比。
#[test]
fn a_formula_in_a_font_with_a_math_table_takes_its_metrics() {
    const TABLE: &[u8] = include_bytes!("../tests/fonts/HayateTestMathTable.ttf");
    let laid = |style: &str| {
        let mut engine = Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        let body = engine
            .load_user_font_bytes(SERIF)
            .unwrap()
            .families
            .remove(0);
        engine.load_user_font_bytes(TABLE).unwrap();
        let style = style.replace("BODY", &body);
        let settings = LayoutSettings {
            font_family: body,
            ..Default::default()
        };
        let inner = "<msup><mn>2</mn><mn>3</mn></msup><mtext>ab</mtext>";
        let xhtml = format!("<p>1{}</p>", mathml(inner, false).replace("<math ", &style));
        let pages = engine
            .session(book(&xhtml))
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        glyphs(&pages)
            .iter()
            .map(|g| (g.source_char(), g.font_id, g.font_size()))
            .collect::<Vec<_>>()
    };
    let of = |all: &[(char, _, f32)], c| all.iter().find(|g| g.0 == c).map(|g| (g.1, g.2)).unwrap();
    let fixed = laid("<math ");
    let table = laid("<math style=\"font-family:'BODY',HayateTestMathTable\" ");
    for all in [&fixed, &table] {
        let (base, script) = (of(all, '2').1, of(all, '3').1);
        let scale = if all == &fixed { 0.7 } else { 0.6 };
        assert!((script - base * scale).abs() < 0.01, "{all:?}");
    }
    assert_eq!(of(&table, '1').0, of(&fixed, '1').0);
    assert_eq!(of(&table, 'a').0, of(&fixed, 'a').0);
    assert_ne!(of(&table, '2').0, of(&fixed, '2').0);
}

/// MATH 表を持つ試験の字体を足し、`style` を付けた別行立ての式を組んだ字。
fn with_test_table(
    inner: &str,
    style: &str,
    generics: &[crate::GenericFamily],
) -> Vec<GlyphPlacement> {
    const TABLE: &[u8] = include_bytes!("../tests/fonts/HayateTestMathTable.ttf");
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let body = engine
        .load_user_font_bytes(SERIF)
        .unwrap()
        .families
        .remove(0);
    engine.load_user_font_bytes(TABLE).unwrap();
    let xhtml = mathml(inner, true).replace("<math ", &format!("<math {style} "));
    let settings = LayoutSettings {
        font_family: body,
        generic_families: generics
            .iter()
            .map(|&g| (g, vec!["HayateTestMathTable".to_string()]))
            .collect(),
        ..Default::default()
    };
    let pages = engine
        .session(book(&xhtml))
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    glyphs(&pages).into_iter().cloned().collect()
}

const TABLE_STYLE: &str = "style=\"font-family:HayateTestMathTable\"";

fn first(all: &[GlyphPlacement], c: char) -> GlyphPlacement {
    all.iter().find(|g| g.source_char() == c).unwrap().clone()
}

/// 1 字の基に載せるアクセントは、表の取り付け位置をそろえ、基が `AccentBaseHeight` より高い分だけ
/// 上げる。取り付け位置の無い字形は送り幅の中央を使う。
#[test]
fn an_accent_on_one_glyph_is_attached_where_the_font_says() {
    // 基が `mrow` に包んだ 1 字でも、同じ位置に載せる。
    let laid = |base: char, open: &str, close: &str| {
        let inner = format!(
            "<mover accent=\"true\">{open}<mn>{base}</mn>{close}<mo stretchy=\"false\">^</mo></mover>"
        );
        let all = with_test_table(&inner, TABLE_STYLE, &[]);
        let (base, hat) = (first(&all, base), first(&all, '^'));
        let size = base.font_size();
        (
            (hat.cell().x - base.cell().x) / size,
            (base.cell().y - hat.cell().y) / size,
        )
    };
    // 取り付け位置は `x` が 0.4em、`^` が 0.2em。`a` には無いので送り幅の中央の 0.3em。
    // 箱の上端は `x` と `a` が 0.7em、「−」が 0.36em。
    for (base, shift, raise) in [('x', 0.2, 0.25), ('a', 0.1, 0.25), ('\u{2212}', 0.1, 0.0)] {
        for (open, close) in [("", ""), ("<mrow>", "</mrow>")] {
            let got = laid(base, open, close);
            assert!(
                (got.0 - shift).abs() < 0.01 && (got.1 - raise).abs() < 0.01,
                "{base} {open} {got:?}"
            );
        }
    }
}

/// 大きな演算子の斜体の補正は、上下の添え物を左右に分け、横の添え物では上付きを右へ寄せる。
#[test]
fn scripts_of_a_large_operator_follow_its_italic_correction() {
    for element in ["munderover", "msubsup"] {
        let inner = format!("<{element}><mo>∑</mo><mn>1</mn><mn>3</mn></{element}>");
        let all = with_test_table(&inner, TABLE_STYLE, &[]);
        let apart = first(&all, '3').cell().x - first(&all, '1').cell().x;
        let size = first(&all, '∑').font_size();
        assert!(
            (apart - size * 0.2).abs() < 0.05,
            "{element} {apart} {size}"
        );
    }
}

/// 総称の `math` は、アプリが選んだ家族。CSS に書いた `math` が解けなければ次の家族を見る。
/// 式の外の字は、`math` を無い家族として扱う。
#[test]
fn the_math_generic_stands_for_the_font_of_formulas() {
    use crate::GenericFamily::Math;
    let scale = |style: &str, generics: &[crate::GenericFamily]| {
        let all = with_test_table("<msup><mn>2</mn><mn>3</mn></msup>", style, generics);
        first(&all, '3').font_size() / first(&all, '2').font_size()
    };
    for (style, generics, expected) in [
        ("", &[][..], 0.7),
        ("", &[Math][..], 0.6),
        ("style=\"font-family:math\"", &[Math][..], 0.6),
        ("style=\"font-family:math\"", &[][..], 0.7),
        (
            "style=\"font-family:math,HayateTestMathTable\"",
            &[][..],
            0.6,
        ),
    ] {
        let got = scale(style, generics);
        assert!((got - expected).abs() < 0.01, "{style} {generics:?} {got}");
    }
    let outside = |style: &str| {
        let inner = format!("<mtext {style}>ab</mtext>");
        first(&with_test_table(&inner, "", &[Math]), 'a').font_id
    };
    assert_eq!(outside("style=\"font-family:math\""), outside(""));
}

/// アプリが `math` に複数の家族を並べたときは、MATH 表を持つ最初の家族にする。
#[test]
fn the_math_generic_skips_a_chosen_family_without_a_math_table() {
    const TABLE: &[u8] = include_bytes!("../tests/fonts/HayateTestMathTable.ttf");
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let body = engine
        .load_user_font_bytes(SERIF)
        .unwrap()
        .families
        .remove(0);
    engine.load_user_font_bytes(TABLE).unwrap();
    let settings = LayoutSettings {
        font_family: body.clone(),
        generic_families: [(
            crate::GenericFamily::Math,
            vec![body, "HayateTestMathTable".to_string()],
        )]
        .into(),
        ..Default::default()
    };
    let xhtml = mathml("<msup><mn>2</mn><mn>3</mn></msup>", true);
    let pages = engine
        .session(book(&xhtml))
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    let all = glyphs(&pages);
    let size = |c| {
        all.iter()
            .find(|g| g.source_char() == c)
            .unwrap()
            .font_size()
    };
    let got = size('3') / size('2');
    assert!((got - 0.6).abs() < 0.01, "{got}");
}

/// 本の字体の指定を使わない設定では、式の `font-family` も見ず、総称の `math` で組む。
#[test]
fn overriding_the_book_fonts_leaves_the_math_generic_for_formulas() {
    const TABLE: &[u8] = include_bytes!("../tests/fonts/HayateTestMathTable.ttf");
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let family = engine
        .load_user_font_bytes(SERIF)
        .unwrap()
        .families
        .remove(0);
    engine.load_user_font_bytes(TABLE).unwrap();
    let xhtml = mathml("<msup><mn>2</mn><mn>3</mn></msup>", true)
        .replace("<math ", &format!("<math {TABLE_STYLE} "));
    let settings = LayoutSettings {
        font_family: family,
        override_css_font_family: true,
        ..Default::default()
    };
    let pages = engine
        .session(book(&xhtml))
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    let all = glyphs(&pages);
    let size = |c| {
        all.iter()
            .find(|g| g.source_char() == c)
            .unwrap()
            .font_size()
    };
    let got = size('3') / size('2');
    assert!((got - 0.7).abs() < 0.01, "{got}");
}

/// 試験の字体を足し、式をその字体にする CSS を付けて組む。
fn laid_in_test_table(body: &str, css: &str, mode: Option<WritingMode>) -> Vec<Page> {
    const TABLE: &[u8] = include_bytes!("../tests/fonts/HayateTestMathTable.ttf");
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let family = engine
        .load_user_font_bytes(SERIF)
        .unwrap()
        .families
        .remove(0);
    engine.load_user_font_bytes(TABLE).unwrap();
    let settings = LayoutSettings {
        font_family: family,
        page_width: 600.0,
        page_height: 600.0,
        margin: Some(30.0),
        writing_mode: mode,
        ..Default::default()
    };
    let body = format!("<style>math {{ font-family: HayateTestMathTable }} {css}</style>{body}");
    engine
        .session(book(&body))
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
}

/// 添字の大きさの比。表の値は 0.6、固定の比は 0.7。
fn script_scale(pages: &[Page]) -> Vec<f32> {
    let all = glyphs(pages);
    let sizes = |c| {
        all.iter()
            .filter(move |g| g.source_char() == c)
            .map(|g| g.font_size())
    };
    sizes('3')
        .zip(sizes('2'))
        .map(|(script, base)| script / base)
        .collect()
}

/// 縦組みでも、立てて置く短い式と横倒しの長い式の両方が表の値で組まれる。
#[test]
fn formulas_in_vertical_text_take_the_metrics_of_the_table() {
    let short = mathml("<msup><mn>2</mn><mn>3</mn></msup>", false);
    let long = mathml(
        &format!(
            "<msup><mn>2</mn><mn>3</mn></msup><mo>+</mo>{}",
            sum(6).replace('3', "4").replace('2', "5")
        ),
        false,
    );
    let body = format!("<p>a{short}b</p><p>{long}</p>");
    let pages = laid_in_test_table(&body, "", Some(WritingMode::Vertical));
    let scales = script_scale(&pages);
    assert_eq!(scales.len(), 2, "{scales:?}");
    assert!(scales.iter().all(|s| (s - 0.6).abs() < 0.01), "{scales:?}");
}

/// 版で幅が変わった括弧のある式も、行に分けた後の字が版面からはみ出さず、行の中で重ならない。
#[test]
fn a_formula_with_stretched_fences_from_the_font_is_split_in_place() {
    let tall = "<mfrac><mfrac><mn>1</mn><mn>2</mn></mfrac><mn>1</mn></mfrac>";
    let inner = format!("<mo>(</mo>{tall}<mo>)</mo><mo>+</mo>{}", sum(14));
    let body = narrow(&mathml(&inner, true));
    let pages = laid_in_test_table(&body, "", None);
    assert!(lines_with(&pages, '+', false) >= 2, "{:?}", rows(&pages));
    let mut on_line: Vec<(f32, f32, f32)> = glyphs(&pages)
        .iter()
        .filter(|g| g.source_char() == '+')
        .map(|g| (g.cell().y, g.cell().x, g.cell().width))
        .collect();
    on_line.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    for pair in on_line.windows(2) {
        if pair[0].0 == pair[1].0 {
            assert!(pair[0].1 + pair[0].2 <= pair[1].1 + 0.5, "{pair:?}");
        }
    }
    assert!(
        on_line.iter().all(|&(_, x, w)| x + w <= 570.5),
        "{on_line:?}"
    );
}

/// 表のセルの列の幅は、組んだ後の式の幅を使う。隣の列の字は式の右端より右にある。
#[test]
fn a_table_cell_is_as_wide_as_its_formula() {
    let fence = mathml(
        "<mo>(</mo><mfrac><mn>1</mn><mn>2</mn></mfrac><mn>4</mn><mo>)</mo>",
        false,
    );
    let body = format!("<table><tr><td>{fence}</td><td>Z</td></tr></table>");
    let pages = laid_in_test_table(&body, "td { padding: 0 }", None);
    let all = glyphs(&pages);
    let right = all
        .iter()
        .filter(|g| g.source_char() != 'Z')
        .map(|g| g.cell().x + g.cell().width)
        .fold(0.0, f32::max);
    let next = first(&all.iter().map(|g| (*g).clone()).collect::<Vec<_>>(), 'Z');
    assert!(next.cell().x >= right - 0.5, "{right} {}", next.cell().x);
}

/// 章の `@font-face` で読み込んだ字体の MATH 表も使う。
#[test]
fn a_font_of_the_book_with_a_math_table_is_used_for_formulas() {
    const TABLE: &[u8] = include_bytes!("../tests/fonts/HayateTestMathTable.ttf");
    let css = "@font-face { font-family: emb; src: url(f.ttf) } math { font-family: emb }";
    let inner = mathml("<msup><mn>2</mn><mn>3</mn></msup>", true);
    let book = Inner {
        css: css.to_string(),
        css_files: vec![("OEBPS/c.css".to_string(), css.to_string())],
        chapters: vec![crate::book::ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{inner}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        fonts: [(
            "OEBPS/f.ttf".to_string(),
            std::sync::Arc::new(TABLE.to_vec()),
        )]
        .into_iter()
        .collect(),
        ..Default::default()
    }
    .into_test_book();
    let pages = lay_as_published(book, None);
    let scales = script_scale(&pages);
    assert_eq!(scales.len(), 1, "{scales:?}");
    assert!((scales[0] - 0.6).abs() < 0.01, "{scales:?}");
}

/// 添字の添字は、字体の 2 つ目の添字向けの字形にする。
#[test]
fn a_second_level_script_takes_the_second_script_glyph() {
    let inner = mathml(
        "<msup><mn>1</mn><msup><mn>2</mn><mn>2</mn></msup></msup>",
        true,
    );
    let pages = laid_in_test_table(&inner, "", None);
    let twos: Vec<u16> = glyphs(&pages)
        .iter()
        .filter(|g| g.source_char() == '2')
        .map(|g| g.glyph_id)
        .collect();
    assert_eq!(twos.len(), 2, "{twos:?}");
    assert_ne!(twos[0], twos[1], "{twos:?}");
}

/// 部品を組んだ字形でも、本文の字の位置を指す字形が 1 つ残る。
#[test]
fn an_assembled_glyph_still_points_at_the_character_it_came_from() {
    let tall = (0..5).fold(String::from("<mn>1</mn>"), |inner, _| {
        format!("<mfrac>{inner}<mn>2</mn></mfrac>")
    });
    let inner = format!("<mrow><mo>(</mo>{tall}<mn>3</mn></mrow>");
    let pages = laid_in_test_table(&mathml(&inner, true), "", None);
    let fences: Vec<(bool, u16)> = glyphs(&pages)
        .iter()
        .filter(|g| g.source_char() == '(')
        .map(|g| (g.annotation(), g.char_len))
        .collect();
    assert!(fences.len() >= 3, "{fences:?}");
    let pointing: Vec<_> = fences.iter().filter(|f| f.1 > 0).collect();
    assert_eq!(pointing, [&(false, 1)], "{fences:?}");
}

/// 部品を組む括弧を `count` 個並べ、10 個ごとに式を分けられる演算子を置いた行。
fn tall_fences(count: usize) -> String {
    let fences: String = (0..count)
        .map(|i| {
            if i % 10 == 9 {
                "<mo stretchy=\"true\">(</mo><mi>x</mi><mo>+</mo>"
            } else {
                "<mo stretchy=\"true\">(</mo>"
            }
        })
        .collect();
    format!("<mspace height=\"8em\"/>{fences}")
}

/// 括弧の字形の数と、本文の字を指す括弧の数。
fn fence_glyphs(pages: &[Page]) -> (usize, usize) {
    let all = glyphs(pages);
    let fences: Vec<_> = all
        .iter()
        .filter(|g| !matches!(g.source_char(), 'x' | '+'))
        .collect();
    let pointed = fences.iter().filter(|g| !g.text_range().is_empty()).count();
    (fences.len(), pointed)
}

/// 伸ばす演算子の部品は式ごとに数を限り、尽きた後の括弧は部品を使わずに置く。
#[test]
fn the_parts_of_stretched_fences_are_limited_in_one_formula() {
    let body = format!("<p>{}</p>", mathml(&tall_fences(600), true));
    let pages = laid_in_test_table(&body, "", None);
    let (all, pointed) = fence_glyphs(&pages);
    assert_eq!(pointed, 600);
    assert!((4096..=4096 + 600).contains(&all), "{all}");
}

/// 部品の残りは章の全部の式で分け合う。
#[test]
fn the_parts_of_stretched_fences_are_limited_in_a_chapter() {
    let formula = format!("<p>{}</p>", mathml(&tall_fences(200), true));
    let pages = laid_in_test_table(&formula.repeat(60), "", None);
    let (all, pointed) = fence_glyphs(&pages);
    assert_eq!(pointed, 60 * 200);
    assert!((200_000..=200_000 + 60 * 200).contains(&all), "{all}");
}

/// 式の字形の知らせの数。
fn math_limit_notices(body: &str) -> usize {
    const TABLE: &[u8] = include_bytes!("../tests/fonts/HayateTestMathTable.ttf");
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let family = engine
        .load_user_font_bytes(SERIF)
        .unwrap()
        .families
        .remove(0);
    engine.load_user_font_bytes(TABLE).unwrap();
    let settings = LayoutSettings {
        font_family: family,
        ..Default::default()
    };
    let body = format!("<style>math {{ font-family: HayateTestMathTable }}</style>{body}");
    engine
        .session(book(&body))
        .unwrap()
        .layout(&settings)
        .unwrap()
        .warnings
        .iter()
        .filter(|w| w.kind == LayoutWarningKind::LimitReached(Limit::MathGlyphs))
        .count()
}

/// 部品や点の残りが尽きて式の形を略したときは、章に 1 回だけ知らせる。
#[test]
fn running_out_of_math_glyphs_is_reported_once_for_a_chapter() {
    let fences = format!("<p>{}</p>", mathml(&tall_fences(600), true));
    assert_eq!(math_limit_notices(&fences.repeat(3)), 1);
    let circles = "<menclose notation=\"circle\"><mi>x</mi></menclose>".repeat(40);
    let circles = format!("<p>{}</p>", mathml(&circles, true));
    assert_eq!(math_limit_notices(&circles), 1);
    let plain = format!("<p>{}</p>", mathml(&tall_fences(3), true));
    assert_eq!(math_limit_notices(&plain), 0);
}

/// 表の無い字体の部品も、同じ残りから使う。
#[test]
fn the_parts_of_fences_without_a_table_are_limited_too() {
    const PIECES: &[u8] = include_bytes!("../tests/fonts/HayateTestMathPieces.ttf");
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let family = engine
        .load_user_font_bytes(SERIF)
        .unwrap()
        .families
        .remove(0);
    engine.load_user_font_bytes(PIECES).unwrap();
    let settings = LayoutSettings {
        font_family: family,
        ..Default::default()
    };
    let inner = mathml(&tall_fences(600), true).replace(
        "<math ",
        "<math style=\"font-family:HayateTestMathPieces\" ",
    );
    let pages = engine
        .session(book(&format!("<p>{inner}</p>")))
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    let (all, pointed) = fence_glyphs(&pages);
    assert_eq!(pointed, 600);
    assert!((4096..=4096 + 600).contains(&all), "{all}");
}

/// 部品を組んだ括弧は、部品が全部で 1 つの字。どの部品を押しても同じ字が返り、その字の矩形は
/// 部品の全部を囲む。コピーする字は 1 つのまま。
#[test]
fn every_part_of_a_stretched_fence_stands_for_the_same_character() {
    let inner = "<mspace height=\"8em\"/><mo stretchy=\"true\">(</mo><mn>1</mn>";
    let body = format!("<p>a{}b</p>", mathml(inner, false));
    let pages = laid_in_test_table(&body, "", None);
    let page = &pages[0];
    let parts: Vec<_> = page
        .items
        .iter()
        .filter_map(|i| match i {
            DisplayItem::Glyph(g) if g.source_char() == '(' => Some(g.clone()),
            _ => None,
        })
        .collect();
    assert!(parts.len() > 3, "{}", parts.len());
    let cell = parts[0].cell();
    let range = page
        .char_at_point(cell.x + cell.width / 2.0, cell.y + cell.height / 2.0)
        .unwrap();
    let rects = page.rects_for_range(range);
    for part in &parts {
        let cell = part.cell();
        let (x, y) = (cell.x + cell.width / 2.0, cell.y + cell.height / 2.0);
        assert_eq!(page.char_at_point(x, y), Some(range), "{cell:?}");
        assert!(
            rects
                .iter()
                .any(|r| r.x <= x && x <= r.x + r.width && r.y <= y && y <= r.y + r.height),
            "{cell:?} {rects:?}"
        );
    }
    assert_eq!(
        range.end().char_offset.get() - range.start().char_offset.get(),
        1,
        "{range:?}"
    );
    assert_eq!(
        parts.iter().filter(|g| !g.text_range().is_empty()).count(),
        1
    );
}

/// 試験の CFF の字体を本の `@font-face` として持つ本。
fn book_with_cff_math(body: &str) -> Book {
    let css = "@font-face { font-family: emb; src: url(f.otf) } math { font-family: emb }";
    book_with_cff_math_styled(body, css)
}

fn book_with_cff_math_styled(body: &str, css: &str) -> Book {
    const CFF: &[u8] = include_bytes!("../tests/fonts/HayateTestMathCff.otf");
    Inner {
        css: css.to_string(),
        css_files: vec![("OEBPS/c.css".to_string(), css.to_string())],
        chapters: vec![crate::book::ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        fonts: [("OEBPS/f.otf".to_string(), std::sync::Arc::new(CFF.to_vec()))]
            .into_iter()
            .collect(),
        ..Default::default()
    }
    .into_test_book()
}

/// 横に伸びる字は本の CFF の字体でも表の組み立てを使い、部品は同じ高さに並ぶ。
#[test]
fn a_cff_font_of_the_book_assembles_a_wide_arrow_on_one_line() {
    let inner = mathml(
        "<mover><mrow><mn>1</mn><mn>2</mn><mn>3</mn><mn>4</mn><mn>5</mn><mn>6</mn></mrow>\
         <mo stretchy=\"true\">\u{2192}</mo></mover>",
        false,
    );
    let pages = lay_as_published(book_with_cff_math(&format!("<p>{inner}</p>")), None);
    let arrows: Vec<_> = glyphs(&pages)
        .into_iter()
        .filter(|g| g.source_char() == '\u{2192}')
        .collect();
    assert!(arrows.len() > 1, "{}", arrows.len());
    assert!(
        arrows.iter().all(|g| g.cell().y == arrows[0].cell().y),
        "{arrows:?}"
    );
}

/// 残りが尽きる所でも、括弧の対は 2 つとも伸ばすか、2 つとも部品を使わずに置く。
#[test]
fn a_pair_of_fences_is_stretched_or_left_together() {
    let pair = "<mrow><mo stretchy=\"true\">(</mo><mspace height=\"8em\"/>\
                <mo stretchy=\"true\">(</mo></mrow>";
    // 式が分かれず縮まないように、ページを広くする。
    // 尽きる所が対の境目にも中にも来るように、単独の括弧を前に置く場合も組む。
    let solo = "<mrow><mo stretchy=\"true\">(</mo><mspace height=\"8em\"/></mrow>";
    for (head, lone) in [("", 0), (solo, 1)] {
        let inner = format!("{head}{}", pair.repeat(200));
        let body = format!("<p>{}</p>", mathml(&inner, true));
        let mut engine = Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        let family = engine
            .load_user_font_bytes(SERIF)
            .unwrap()
            .families
            .remove(0);
        engine
            .load_user_font_bytes(include_bytes!("../tests/fonts/HayateTestMathTable.ttf"))
            .unwrap();
        let settings = LayoutSettings {
            font_family: family,
            page_width: 20_000.0,
            page_height: 600.0,
            ..Default::default()
        };
        let body = format!("<style>math {{ font-family: HayateTestMathTable }}</style>{body}");
        let pages = engine
            .session(book(&body))
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        // 括弧ごとの字形の数。本文の字を指すのは最初の部品だけで、残りはその続き。
        let mut fences: Vec<usize> = Vec::new();
        for g in glyphs(&pages) {
            if matches!(g.source_char(), 'x' | '+') {
                continue;
            }
            match fences.last_mut() {
                Some(count) if g.text_range().is_empty() => *count += 1,
                _ => fences.push(1),
            }
        }
        assert_eq!(fences.len(), 400 + lone);
        let split: Vec<_> = fences[lone..]
            .chunks(2)
            .filter(|pair| (pair[0] > 1) != (pair[1] > 1))
            .collect();
        assert!(split.is_empty(), "{split:?}");
        assert!(fences.iter().any(|&f| f > 1) && fences.contains(&1));
    }
}

/// 残りが尽きる所でも、同じ行に 3 つ並ぶ伸ばす字は 3 つとも伸ばすか、3 つとも部品を使わずに置く。
#[test]
fn three_fences_of_one_row_are_stretched_or_left_together() {
    let three = "<mrow><mo stretchy=\"true\">(</mo><mspace height=\"8em\"/>\
                 <mo stretchy=\"true\">(</mo><mo stretchy=\"true\">(</mo></mrow>";
    // 式が分かれず縮まないように、ページを広くする。
    // 尽きる所が 3 つの境目にも中にも来るように、単独の括弧を前に置く場合も組む。
    let solo = "<mrow><mo stretchy=\"true\">(</mo><mspace height=\"8em\"/></mrow>";
    for (head, lone) in [("", 0), (solo, 1)] {
        let inner = format!("{head}{}", three.repeat(200));
        let body = format!("<p>{}</p>", mathml(&inner, true));
        let mut engine = Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        let family = engine
            .load_user_font_bytes(SERIF)
            .unwrap()
            .families
            .remove(0);
        engine
            .load_user_font_bytes(include_bytes!("../tests/fonts/HayateTestMathTable.ttf"))
            .unwrap();
        let settings = LayoutSettings {
            font_family: family,
            page_width: 20_000.0,
            page_height: 600.0,
            ..Default::default()
        };
        let body = format!("<style>math {{ font-family: HayateTestMathTable }}</style>{body}");
        let pages = engine
            .session(book(&body))
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        // 括弧ごとの字形の数。本文の字を指すのは最初の部品だけで、残りはその続き。
        let mut fences: Vec<usize> = Vec::new();
        for g in glyphs(&pages) {
            if matches!(g.source_char(), 'x' | '+') {
                continue;
            }
            match fences.last_mut() {
                Some(count) if g.text_range().is_empty() => *count += 1,
                _ => fences.push(1),
            }
        }
        assert_eq!(fences.len(), 600 + lone);
        let split: Vec<_> = fences[lone..]
            .chunks(3)
            .filter(|row| row.iter().any(|&f| (f > 1) != (row[0] > 1)))
            .collect();
        assert!(split.is_empty(), "{split:?}");
        assert!(fences.iter().any(|&f| f > 1) && fences.contains(&1));
    }
}

/// 同じ CFF の字体を、本の `@font-face` でなく利用者の字体として使ったときのページ。
fn lay_with_user_cff(body: &str, language: Option<&str>) -> Vec<Page> {
    const CFF: &[u8] = include_bytes!("../tests/fonts/HayateTestMathCff.otf");
    let css = "math, i { font-family: HayateTestMathCff }";
    let book = Inner {
        css: css.to_string(),
        css_files: vec![("OEBPS/c.css".to_string(), css.to_string())],
        chapters: vec![crate::book::ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        ..Default::default()
    }
    .into_test_book();
    let mut book = book;
    book.metadata.language = language.map(str::to_string);
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let family = engine
        .load_user_font_bytes(SERIF)
        .unwrap()
        .families
        .remove(0);
    engine.load_user_font_bytes(CFF).unwrap();
    let settings = LayoutSettings {
        font_family: family,
        page_width: 600.0,
        page_height: 600.0,
        margin: Some(30.0),
        ..Default::default()
    };
    engine
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
}

/// 本の CFF の字体も字形を量り、同じ字体を利用者が入れたときと同じに組む。伸ばす字形と部品、
/// 根号、大きな演算子、アクセント、約物の詰めを見る。
#[test]
fn a_cff_font_of_the_book_is_measured_like_the_same_user_font() {
    let formula = |inner: &str| format!("<p>a{}b</p>", mathml(inner, true));
    for body in [
        formula("<mspace height=\"1em\"/><mo stretchy=\"true\">(</mo><mn>1</mn>"),
        formula("<mspace height=\"8em\"/><mo stretchy=\"true\">(</mo><mn>1</mn>"),
        formula("<msqrt><mfrac><mn>1</mn><mn>2</mn></mfrac></msqrt>"),
        formula("<munderover><mo>\u{2211}</mo><mn>1</mn><mn>2</mn></munderover><mi>x</mi>"),
        formula("<mover accent=\"true\"><mi>x</mi><mo>^</mo></mover>"),
        "<p><i>\u{3002}\u{3002}</i>\u{3042}</p>".to_string(),
    ] {
        let css = "@font-face { font-family: emb; src: url(f.otf) } math, i { font-family: emb }";
        let mut book = book_with_cff_math_styled(&body, css);
        // 量れないと、約物の詰めは言語だけで決まる。繁体の本で、字形から決まることを見る。
        book.metadata.language = Some("zh-Hant".to_string());
        let placed = |pages: &[Page]| -> Vec<(u16, [i32; 4])> {
            glyphs(pages)
                .iter()
                .map(|g| {
                    let c = g.cell();
                    let px = [c.x, c.y, c.width, c.height].map(|v| (v * 16.0).round() as i32);
                    (g.glyph_id, px)
                })
                .collect()
        };
        assert_eq!(
            placed(&lay_as_published(book, None)),
            placed(&lay_with_user_cff(&body, Some("zh-Hant"))),
            "{body}"
        );
    }
}

#[path = "math_stack_tests.rs"]
mod stacks;

/// 試験の間だけ、章の量りの上限を下げる。
struct ChapterLimit;

impl ChapterLimit {
    fn set(limit: u32) -> Self {
        crate::fonts::cff_bound::CHAPTER_LIMIT.with(|l| l.set(limit));
        Self
    }
}

impl Drop for ChapterLimit {
    fn drop(&mut self) {
        crate::fonts::cff_bound::CHAPTER_LIMIT
            .with(|l| l.set(crate::fonts::cff_bound::MAX_CHAPTER_BYTES));
    }
}

/// 約物だけが上限で量れない章も知らせる。
#[test]
fn punctuation_over_the_limit_is_reported_once() {
    let css = "@font-face { font-family: emb; src: url(f.otf) } body { font-family: emb }";
    let lay = || {
        let mut book = book_with_cff_math_styled("<p>\u{3042}\u{3002}\u{3002}</p>", css);
        book.metadata.language = Some("ja".to_string());
        let mut engine = Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        engine.load_user_font_bytes(SERIF).unwrap();
        let layout = engine
            .session(book)
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap();
        layout
            .warnings
            .iter()
            .filter(|w| w.kind == LayoutWarningKind::LimitReached(Limit::GlyphBounds))
            .count()
    };
    assert_eq!(lay(), 0);
    let _limit = ChapterLimit::set(1);
    assert_eq!(lay(), 1);
}

/// 数式の字と約物の両方が量れなくても、知らせは章に 1 つ。
#[test]
fn a_chapter_over_the_limit_is_reported_once() {
    let css = "@font-face { font-family: emb; src: url(f.otf) } body, math { font-family: emb }";
    let formula = mathml("<msqrt><mn>1</mn></msqrt><mo>\u{2211}</mo><mn>2</mn>", true);
    let body = format!("<p>{formula}</p><p>\u{3042}\u{3002}\u{3002}</p><p>{formula}</p>");
    let mut book = book_with_cff_math_styled(&body, css);
    book.metadata.language = Some("ja".to_string());
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    engine.load_user_font_bytes(SERIF).unwrap();
    let _limit = ChapterLimit::set(1);
    let layout = engine
        .session(book)
        .unwrap()
        .layout(&LayoutSettings::default())
        .unwrap();
    let reported = layout
        .warnings
        .iter()
        .filter(|w| w.kind == LayoutWarningKind::LimitReached(Limit::GlyphBounds))
        .count();
    assert_eq!(reported, 1);
}

/// 部品の上限と量りの上限が同じ章で起きたら、両方を 1 回ずつ知らせる。数式の無い章の量りの知らせは
/// MathML を言わない。
#[test]
fn both_glyph_limits_of_a_chapter_are_reported() {
    let css = "@font-face { font-family: emb; src: url(f.otf) } body, math { font-family: emb }";
    let kinds = |body: &str| {
        let mut book = book_with_cff_math_styled(body, css);
        book.metadata.language = Some("ja".to_string());
        let mut engine = Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        engine.load_user_font_bytes(SERIF).unwrap();
        let _limit = ChapterLimit::set(1);
        engine
            .session(book)
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap()
            .warnings
            .into_iter()
            .filter_map(|w| match w.kind {
                LayoutWarningKind::LimitReached(
                    limit @ (Limit::MathGlyphs | Limit::GlyphBounds),
                ) => Some((limit, w.message.contains("MathML"))),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let tall = format!("<mstack>{}</mstack>", "<mn>1</mn>".repeat(65));
    let body = format!(
        "<p>{}</p><p>{}</p><p>\u{3042}\u{3002}\u{3002}</p>",
        mathml(&tall, true),
        mathml("<msqrt><mn>1</mn></msqrt>", true)
    );
    assert_eq!(
        kinds(&body),
        [(Limit::MathGlyphs, true), (Limit::GlyphBounds, false)]
    );
    assert_eq!(
        kinds("<p>\u{3042}\u{3002}\u{3002}</p>"),
        [(Limit::GlyphBounds, false)]
    );
}

/// 欄外の字は、本文の量りが上限を使い切った章でも、同じに詰める。上限で量れない数式は知らせる。
#[test]
fn margin_boxes_are_measured_with_a_budget_of_their_own() {
    let css = "@font-face { font-family: emb; src: url(f.otf) } body, math { font-family: emb } \
               @page { margin: 40px; @top-center { content: \"\\3002\\3002\" } }";
    let lay = |body: &str| {
        let mut book = book_with_cff_math_styled(body, css);
        book.metadata.language = Some("zh-Hant".to_string());
        let mut engine = Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        engine.load_user_font_bytes(SERIF).unwrap();
        engine
            .session(book)
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap()
    };
    let margin = |layout: &crate::Layout| -> Vec<i32> {
        glyphs(&layout.pages)
            .iter()
            .filter(|g| g.source_char() == '\u{3002}')
            .map(|g| (g.cell().width * 16.0).round() as i32)
            .collect()
    };
    let formula = format!(
        "<p>{}</p>",
        mathml(
            "<msqrt><mfrac><mn>1</mn><mn>2</mn></mfrac></msqrt><mo>\u{2211}</mo>",
            true
        )
    );
    let _limit = ChapterLimit::set(400);
    let plain = lay("<p> </p><p>\u{3042}</p>");
    let spent = lay(&formula);
    assert_eq!(margin(&plain).len(), 2);
    assert_eq!(margin(&spent), margin(&plain));
    assert!(spent
        .warnings
        .iter()
        .any(|w| w.kind == LayoutWarningKind::LimitReached(Limit::GlyphBounds)));
}
