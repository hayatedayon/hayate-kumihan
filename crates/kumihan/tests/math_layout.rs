//! MathML の各要素と属性が、描く字と線の位置に出ること。
#![cfg(feature = "epub")]

mod common;

use common::scaling::{self, Stopwatch};
use common::{epub_bytes, single_chapter_epub, xhtml, EpubItem};
use hayate_kumihan::{
    formats::Format, DisplayItem, Engine, GlyphPlacement, LayoutSettings, OpenOptions, Page, Rect,
};

const SERIF: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);
/// U+1D465 と U+1D42F だけを持つ字体。
const MATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestMath.ttf"
);
/// `SERIF` と同じ家族の斜体。`x` だけを持つ。
const ITALIC: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerifItalic.ttf"
);

fn lay_with(body: &str, vertical: bool, math_font: bool) -> Vec<Page> {
    let mode = if vertical {
        "vertical-rl"
    } else {
        "horizontal-tb"
    };
    let head = format!("<style>html{{writing-mode:{mode}}}</style>");
    let book = OpenOptions::default()
        .open_bytes(&single_chapter_epub("t", &head, body), Format::Epub)
        .unwrap();
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(SERIF).unwrap();
    if math_font {
        engine.load_user_font_file(MATH).unwrap();
    }
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    settings.page_width = 2000.0;
    settings.page_height = 2000.0;
    settings.margin = Some(30.0);
    let mut session = engine.session(book).unwrap();
    session.layout(&settings).unwrap().pages
}

fn math(inner: &str) -> String {
    format!("<p>前<math xmlns=\"http://www.w3.org/1998/Math/MathML\">{inner}</math>後</p>")
}

fn lay(inner: &str) -> Page {
    lay_with(&math(inner), false, false).remove(0)
}

fn glyphs(page: &Page) -> Vec<&GlyphPlacement> {
    page.items()
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) => Some(g),
            _ => None,
        })
        .collect()
}

fn rects(page: &Page) -> Vec<(Rect, [u8; 4])> {
    page.items()
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Rect(r) => {
                let c = r.color();
                Some((r.rect(), [c.r, c.g, c.b, c.a]))
            }
            _ => None,
        })
        .collect()
}

fn glyph(page: &Page, c: char) -> &GlyphPlacement {
    glyphs(page)
        .into_iter()
        .find(|g| g.source_char() == c)
        .unwrap_or_else(|| panic!("{c} is not drawn"))
}

fn drawn(page: &Page) -> String {
    glyphs(page).iter().map(|g| g.source_char()).collect()
}

fn x(page: &Page, c: char) -> f32 {
    glyph(page, c).cell().x
}

fn y(page: &Page, c: char) -> f32 {
    glyph(page, c).cell().y
}

fn size(page: &Page, c: char) -> f32 {
    glyph(page, c).font_size()
}

/// 本文の字の大きさ。
fn em(page: &Page) -> f32 {
    size(page, '前')
}

fn close(a: f32, b: f32) {
    assert!((a - b).abs() < 0.5, "{a} != {b}");
}

#[test]
fn mphantom_takes_room_but_draws_nothing_and_counts_no_chars() {
    let shown = lay("<mn>1</mn><mn>2</mn><mn>3</mn>");
    let hidden = lay("<mn>1</mn><mphantom><mn>2</mn></mphantom><mn>3</mn>");
    assert_eq!(drawn(&hidden), "前13後");
    close(x(&hidden, '3'), x(&shown, '3'));
    close(x(&hidden, '後'), x(&shown, '後'));
    let without = lay("<mn>1</mn><mn>3</mn>");
    assert_eq!(
        glyph(&hidden, '後').text_range(),
        glyph(&without, '後').text_range()
    );
}

#[test]
fn mspace_takes_the_given_width_and_none_when_unset() {
    let base = lay("<mn>1</mn><mn>2</mn>");
    let spaced = lay("<mn>1</mn><mspace width=\"3em\"/><mn>2</mn>");
    close(x(&spaced, '2') - x(&base, '2'), 3.0 * em(&base));
    let unset = lay("<mn>1</mn><mspace/><mn>2</mn>");
    close(x(&unset, '2'), x(&base, '2'));
    let filled = lay(
        "<mspace width=\"2em\" height=\"1em\" depth=\"1em\" mathbackground=\"#ff0000\"/><mn>1</mn>",
    );
    let (rect, color) = rects(&filled)[0];
    assert_eq!(color, [255, 0, 0, 255]);
    close(rect.width, 2.0 * em(&filled));
    close(rect.height, 2.0 * em(&filled));
}

#[test]
fn linethickness_and_bevelled_change_the_fraction_line() {
    let fraction = |attrs: &str| lay(&format!("<mfrac {attrs}><mn>1</mn><mn>2</mn></mfrac>"));
    let plain = fraction("");
    let [(line, _)] = rects(&plain)[..] else {
        panic!("one line: {:?}", rects(&plain));
    };
    assert!(rects(&fraction("linethickness=\"0\"")).is_empty());
    let thick = rects(&fraction("linethickness=\"300%\""));
    close(thick[0].0.height, 3.0 * line.height);
    let beveled = fraction("bevelled=\"true\"");
    assert!(rects(&beveled).is_empty());
    assert_eq!(drawn(&beveled), "前1/2後");
    assert!(x(&beveled, '1') < x(&beveled, '/') && x(&beveled, '/') < x(&beveled, '2'));
    assert!(y(&beveled, '1') < y(&beveled, '2'));
}

#[test]
fn a_single_letter_mi_and_mathvariant_use_the_math_alphanumeric_code_point() {
    let mixed = |math_font| {
        lay_with(
            &math("<mi>x</mi><mi mathvariant=\"bold\">v</mi><mi mathvariant=\"normal\">x</mi>"),
            false,
            math_font,
        )
        .remove(0)
    };
    let without = mixed(false);
    let with = mixed(true);
    // 字の番号と読みは変わらず、字形だけが数学用の字体のものになる。
    assert_eq!(drawn(&with), drawn(&without));
    let (a, b) = (glyphs(&with), glyphs(&without));
    for (mapped, original) in [(1, 1), (2, 2)] {
        assert_eq!(a[mapped].text_range(), b[original].text_range());
        assert_ne!(a[mapped].glyph_id(), b[original].glyph_id());
    }
    // `normal` は移さない。
    assert_eq!(a[3].glyph_id(), b[3].glyph_id());
    // 字体に移す先が無ければ、元の字で描く。
    assert_eq!(b[1].glyph_id(), b[3].glyph_id());
    // 2 字以上の mi は斜体にしない。
    let name = lay_with(&math("<mi>xx</mi>"), false, true).remove(0);
    assert_eq!(glyphs(&name)[1].glyph_id(), b[3].glyph_id());
}

#[test]
fn mmultiscripts_places_prescripts_before_the_base() {
    let page = lay(
        "<mmultiscripts><mn>5</mn><mn>1</mn><mn>2</mn><mprescripts/><mn>3</mn><mn>4</mn></mmultiscripts>",
    );
    assert!(x(&page, '3') < x(&page, '5') && x(&page, '4') < x(&page, '5'));
    assert!(x(&page, '1') > x(&page, '5') && x(&page, '2') > x(&page, '5'));
    assert!(y(&page, '4') < y(&page, '3'));
    assert!(y(&page, '2') < y(&page, '1'));
    assert!(size(&page, '1') < size(&page, '5'));
}

#[test]
fn menclose_draws_the_named_lines() {
    let lines = |notation: &str| {
        rects(&lay(&format!(
            "<menclose notation=\"{notation}\"><mn>1</mn></menclose>"
        )))
    };
    assert_eq!(lines("box").len(), 4);
    assert_eq!(lines("top bottom").len(), 2);
    assert_eq!(lines("horizontalstrike").len(), 1);
    assert!(lines("updiagonalstrike").len() > 4);
    assert!(lines("circle").len() > 4);
    assert!(lines("unknown-notation").is_empty());
}

#[test]
fn mpadded_changes_the_room_of_its_content() {
    let base = lay("<mn>1</mn><mn>2</mn>");
    let padded = lay("<mpadded width=\"+2em\" lspace=\"1em\"><mn>1</mn></mpadded><mn>2</mn>");
    close(x(&padded, '1') - x(&base, '1'), em(&base));
    close(x(&padded, '2') - x(&base, '2'), 2.0 * em(&base));
}

#[test]
fn displaystyle_false_keeps_limits_beside_the_operator() {
    let sum = |style: &str| {
        lay(&format!(
            "<mstyle displaystyle=\"{style}\"><munder><mo movablelimits=\"true\">a</mo><mn>1</mn></munder></mstyle>"
        ))
    };
    let display = sum("true");
    let inline = sum("false");
    assert!(x(&display, '1') < x(&inline, '1'));
    assert!(x(&inline, '1') >= x(&inline, 'a') + size(&inline, 'a') * 0.3);
    let leveled = lay("<mn>1</mn><mstyle scriptlevel=\"+1\"><mn>2</mn></mstyle>");
    close(size(&leveled, '2'), size(&leveled, '1') * 0.7);
}

#[test]
fn mathsize_mathcolor_and_mathbackground_apply_to_the_token() {
    let page = lay(
        "<mn mathsize=\"200%\" mathcolor=\"#0000ff\" mathbackground=\"#00ff00\">1</mn><mn>2</mn>",
    );
    close(size(&page, '1'), 2.0 * em(&page));
    close(size(&page, '2'), em(&page));
    assert_eq!(glyph(&page, '1').color().b, 255);
    assert_eq!(glyph(&page, '2').color().b, glyph(&page, '前').color().b);
    let [(back, color)] = rects(&page)[..] else {
        panic!("one background");
    };
    assert_eq!(color, [0, 255, 0, 255]);
    assert!(back.width >= glyph(&page, '1').cell().width - 0.5);
}

#[test]
fn mo_lspace_and_rspace_add_room_around_the_operator() {
    let base = lay("<mn>1</mn><mo>+</mo><mn>2</mn>");
    let spaced = lay("<mn>1</mn><mo lspace=\"1em\" rspace=\"2em\">+</mo><mn>2</mn>");
    close(x(&spaced, '+') - x(&base, '+'), em(&base));
    close(x(&spaced, '2') - x(&base, '2'), 3.0 * em(&base));
}

#[test]
fn columnspan_and_rowspan_take_the_grid_cells_they_name() {
    let page = lay("<mtable>\
         <mtr><mtd columnspan=\"2\"><mn>7</mn></mtd></mtr>\
         <mtr><mtd rowspan=\"2\"><mn>1</mn></mtd><mtd><mn>2</mn></mtd></mtr>\
         <mtr><mtd><mn>3</mn></mtd></mtr>\
         </mtable>");
    // 3 は 1 が使う列を飛ばして 2 の下に来る。
    close(x(&page, '3'), x(&page, '2'));
    assert!(x(&page, '1') < x(&page, '7') && x(&page, '7') < x(&page, '2'));
    assert!(y(&page, '2') < y(&page, '1') && y(&page, '1') < y(&page, '3'));
}

#[test]
fn vertical_text_turns_the_formula_with_its_lines() {
    let page = lay_with(
        &math("<mfrac linethickness=\"300%\"><mn>123456</mn><mn>2</mn></mfrac>"),
        true,
        false,
    )
    .remove(0);
    let [(line, _)] = rects(&page)[..] else {
        panic!("one line");
    };
    assert!(line.height > line.width, "{line:?}");
}

#[test]
fn a_formula_longer_than_the_line_is_shrunk_to_fit_it() {
    let long = "<mn>1</mn><mo>+</mo>".repeat(200);
    for vertical in [false, true] {
        let page = lay_with(&math(&long), vertical, false).remove(0);
        for g in glyphs(&page) {
            let cell = g.cell();
            assert!(cell.x >= 0.0 && cell.x + cell.width <= 2000.0, "{cell:?}");
            assert!(cell.y >= 0.0 && cell.y + cell.height <= 2000.0, "{cell:?}");
        }
    }
}

/// 大きすぎる値、深すぎる入れ子、多すぎる添字とセルでも、有限の位置に描いて終わる。
#[test]
fn hostile_values_stay_finite_and_bounded() {
    let many = "<mn>1</mn>".repeat(900);
    let deep = format!(
        "{}<mn>1</mn>{}",
        "<mrow>".repeat(500),
        "</mrow>".repeat(500)
    );
    let cells = "<mtd columnspan=\"99999\" rowspan=\"99999\"><mn>1</mn></mtd>".repeat(40);
    let cases = [
        "<mspace width=\"1e38em\" height=\"1e38em\"/><mn>1</mn>".to_string(),
        "<mpadded width=\"+1e38em\" lspace=\"-1e38em\" voffset=\"1e38em\"><mn>1</mn></mpadded>"
            .to_string(),
        "<mn mathsize=\"1e38em\">1</mn>".to_string(),
        format!(
            "{}<mn>1</mn>{}",
            "<mstyle mathsize=\"200%\" scriptlevel=\"-8\">".repeat(30),
            "</mstyle>".repeat(30)
        ),
        "<mfrac linethickness=\"1e38px\"><mn>1</mn><mn>2</mn></mfrac>".to_string(),
        format!("<mmultiscripts><mn>1</mn>{many}<mprescripts/>{many}</mmultiscripts>"),
        format!(
            "<mtable>{}</mtable>",
            format!("<mtr>{cells}</mtr>").repeat(40)
        ),
        deep,
    ];
    for case in &cases {
        let page = lay_with(&math(case), false, false).remove(0);
        assert!(page.items().len() < 20_000, "{}", page.items().len());
        for g in glyphs(&page) {
            let cell = g.cell();
            assert!(cell.x.is_finite() && cell.y.is_finite());
            assert!(g.font_size() <= 6.0 * em(&page) + 0.5);
        }
        for (r, _) in rects(&page) {
            assert!([r.x, r.y, r.width, r.height].iter().all(|v| v.is_finite()));
        }
    }
}

/// 要素の数に対して、仕事が二乗で増えない。
#[test]
fn many_elements_take_linear_time() {
    let unit = "<menclose notation=\"circle\"><mn>1</mn></menclose>\
                <mmultiscripts><mn>2</mn><mn>3</mn><mn>4</mn></mmultiscripts>\
                <mtable><mtr><mtd rowspan=\"64\"><mn>5</mn></mtd></mtr></mtable>";
    let run = |n: usize| {
        let body = math(&unit.repeat(5)).repeat(n);
        let start = Stopwatch::start();
        let pages = lay_with(&body, false, false);
        let elapsed = start.elapsed();
        assert!(!pages.is_empty());
        elapsed
    };
    scaling::assert_not_quadratic("数式の数", 50, run);
}

/// 本文の字体に本物の斜体があれば、ほかの字体の数学用英数字より先に使う。
#[test]
fn a_single_letter_mi_prefers_the_italic_of_the_body_font_to_another_font() {
    let book = OpenOptions::default()
        .open_bytes(
            &single_chapter_epub("t", "", &math("<mi>x</mi><mn>x</mn>")),
            Format::Epub,
        )
        .unwrap();
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(SERIF).unwrap();
    engine.load_user_font_file(ITALIC).unwrap();
    engine.load_user_font_file(MATH).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    let mut session = engine.session(book).unwrap();
    let page = session.layout(&settings).unwrap().pages.remove(0);
    let shown = glyphs(&page);
    assert_eq!(drawn(&page), "前xx後");
    // `mi` は本文の家族の斜体の面、`mn` は立体の面。
    assert_ne!(shown[1].font(), shown[2].font());
    assert_eq!(shown[2].font(), shown[0].font());
}

/// 斜めの線と円を山ほど指定しても、点の数は 1 つの式の上限で止まる。
#[test]
fn diagonal_lines_and_circles_use_a_bounded_number_of_dots() {
    let one = "<menclose notation=\"circle updiagonalstrike downdiagonalstrike phasorangle radical\"><mn>1</mn></menclose>";
    let page = lay(&one.repeat(400));
    // 点は 4096 まで。超えた線と円は、矩形 1 つになる。
    let count = rects(&page).len();
    assert!(count < 4096 + 400 * 8, "{count}");
    // 上限の無い式の数は、章の上限で止まる。
    let chapter = math(&one.repeat(100)).repeat(20);
    let pages = lay_with(&chapter, false, false);
    let total: usize = pages.iter().map(|p| rects(p).len()).sum();
    assert!(total < 200_000 + 2_000 * 8, "{total}");
}

/// 組める数を超える式は、途中で切らずに、本文の字として全部を描く。
#[test]
fn a_formula_over_the_limits_is_set_as_text_in_full() {
    let cases = [
        "<mn>1</mn>".repeat(2100),
        format!("{}<mn>1</mn>{}", "<mrow>".repeat(40), "</mrow>".repeat(40)),
        format!(
            "<mtable>{}</mtable>",
            "<mtr><mtd><mn>1</mn></mtd></mtr>".repeat(65)
        ),
        format!(
            "<mmultiscripts><mn>1</mn>{}</mmultiscripts>",
            "<mn>1</mn><mn>1</mn>".repeat(65)
        ),
    ];
    let ones = [2100, 1, 65, 131];
    for (case, expected) in cases.iter().zip(ones) {
        let pages = lay_with(&math(case), false, false);
        let shown: usize = pages.iter().map(|p| drawn(p).matches('1').count()).sum();
        assert_eq!(shown, expected, "{}", &case[..40]);
    }
}

/// 背の高すぎる式は、ページの本文の長さに収まるまで縮める。
#[test]
fn a_formula_taller_than_the_page_is_shrunk_to_fit_it() {
    let rows = "<mtr><mtd><mn>1</mn></mtd></mtr>".repeat(64);
    for vertical in [false, true] {
        let page = lay_with(&math(&format!("<mtable>{rows}</mtable>")), vertical, false).remove(0);
        for g in glyphs(&page) {
            let cell = g.cell();
            assert!(cell.x >= 0.0 && cell.x + cell.width <= 2000.0, "{cell:?}");
            assert!(cell.y >= 0.0 && cell.y + cell.height <= 2000.0, "{cell:?}");
        }
    }
}

/// 幅 600px（余白 30px、行の長さ 540px）のページに組む。
fn lay_narrow(body: &str) -> Vec<Page> {
    lay_narrow_bytes(single_chapter_epub("t", "", body))
}

fn lay_narrow_bytes(bytes: Vec<u8>) -> Vec<Page> {
    let book = OpenOptions::default()
        .open_bytes(&bytes, Format::Epub)
        .unwrap();
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(SERIF).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    settings.page_width = 600.0;
    settings.page_height = 2000.0;
    settings.margin = Some(30.0);
    let mut session = engine.session(book).unwrap();
    session.layout(&settings).unwrap().pages
}

/// 「前」に続く、`pairs` 組の `1+` の式。
fn sum(pairs: usize) -> String {
    format!(
        "前<math xmlns=\"http://www.w3.org/1998/Math/MathML\">{}</math>",
        "<mn>1</mn><mo>+</mo>".repeat(pairs)
    )
}

/// 式の字が `fits` の枠に収まり、`pairs` 組が 1 行に並んでいる（本文の字に置き換わっていない）。
fn assert_formula_fits(name: &str, body: &str, pairs: usize, fits: impl Fn(f32, f32) -> bool) {
    let pages = lay_narrow(body);
    let mut ones = Vec::new();
    for g in pages.iter().flat_map(|p| glyphs(p)) {
        let cell = g.cell();
        if matches!(g.source_char(), '1' | '+') {
            assert!(fits(cell.x, cell.x + cell.width), "{name}: {cell:?}");
        }
        if g.source_char() == '1' {
            ones.push(cell.y);
        }
    }
    assert_eq!(ones.len(), pairs, "{name}");
    assert!(
        ones.iter().all(|y| (y - ones[0]).abs() < 0.5),
        "{name}: {ones:?}"
    );
}

/// 段落の中身が式だけでも描く。
#[test]
fn a_paragraph_with_only_a_formula_is_drawn() {
    let body = "<p><math xmlns=\"http://www.w3.org/1998/Math/MathML\"><mn>1</mn></math></p>";
    let pages = lay_narrow(body);
    assert_eq!(pages.iter().map(drawn).collect::<String>(), "1");
}

/// 式は、ページの幅でなく、置く行の長さに収める。
#[test]
fn a_formula_is_shrunk_to_the_line_it_is_set_on() {
    let f = sum(14);
    let right = |limit: f32| move |_: f32, end: f32| end <= limit + 0.5;
    // 「前」を除いた式だけ。字下げや始め括弧の後ろは、同じ行に収める。
    let alone = f.trim_start_matches('前');
    for (name, body, limit) in [
        (
            "字下げ",
            format!("<p style=\"text-indent:300px\">{alone}</p>"),
            570.0,
        ),
        (
            "始め括弧の後ろ",
            format!("<p style=\"padding-left:300px\">（{alone}</p>"),
            570.0,
        ),
        (
            "内側の余白",
            format!("<p style=\"padding-left:300px\">{f}</p>"),
            570.0,
        ),
        (
            "引用",
            format!("<blockquote style=\"padding-left:300px\"><p>{f}</p></blockquote>"),
            570.0,
        ),
        (
            "箇条書き",
            format!("<ul style=\"padding-left:300px\"><li>{f}</li></ul>"),
            570.0,
        ),
        (
            "脚注",
            format!(
                "<aside epub:type=\"footnote\" style=\"padding-left:300px\"><p>{f}</p></aside>"
            ),
            570.0,
        ),
        (
            "行の長さをそろえる見出し",
            format!("<p style=\"padding-left:300px;text-wrap:balance\">{f}後の文が続く。</p>"),
            570.0,
        ),
    ] {
        assert_formula_fits(name, &body, 14, right(limit));
    }
    assert_formula_fits(
        "段組み",
        &format!("<div style=\"column-count:2\"><p>{f}</p><p>{f}</p></div>"),
        28,
        |start, end| end <= 300.5 || start >= 300.0,
    );
}

/// 浮かせた画像の横の式は、画像の横の行の長さに収める。
#[test]
fn a_formula_beside_a_floated_image_fits_the_shorter_line() {
    let body = format!(
        "<p><img src=\"p.png\" style=\"float:left;width:250px;height:200px\"/>{}</p>",
        sum(14)
    );
    let items = [
        EpubItem {
            id: "a",
            href: "a.xhtml",
            media: "application/xhtml+xml",
        },
        EpubItem {
            id: "p",
            href: "p.png",
            media: "image/png",
        },
    ];
    let bytes = epub_bytes(
        "t",
        &items,
        &["a"],
        &[
            ("a.xhtml", xhtml("", &body).into_bytes()),
            ("p.png", common::png_gray1(250, 200)),
        ],
    );
    let pages = lay_narrow_bytes(bytes);
    let formula: Vec<Rect> = glyphs(&pages[0])
        .iter()
        .filter(|g| matches!(g.source_char(), '1' | '+'))
        .map(|g| g.cell())
        .collect();
    assert_eq!(formula.len(), 28);
    for cell in formula {
        // 画像の横にあり、行の外へ出ない。
        assert!(
            cell.x >= 280.0 && cell.x + cell.width <= 570.5 && cell.y < 200.0,
            "{cell:?}"
        );
    }
}

/// 表の欄の式は、隣の欄へ出ない。
#[test]
fn a_formula_in_a_table_cell_stays_in_the_cell() {
    let body = format!(
        "<table style=\"table-layout:fixed;width:100%\"><tr><td>{}</td><td>隣</td><td>次</td></tr></table>",
        sum(8)
    );
    let pages = lay_narrow(&body);
    let next = glyphs(&pages[0])
        .iter()
        .find(|g| g.source_char() == '隣')
        .expect("the next cell")
        .cell()
        .x;
    assert_formula_fits("表", &body, 8, |_, end| end <= next + 0.5);
}

/// 下限まで縮めても行に入らない式は、本文の字にして折り返し、欠けずに全部を描く。
#[test]
fn a_formula_too_long_for_the_line_is_set_as_text() {
    for body in [
        format!("<p style=\"padding-left:480px\">{}</p>", sum(30)),
        format!("<p>{}</p>", sum(200)),
    ] {
        let pages = lay_narrow(&body);
        let text: String = pages.iter().map(drawn).collect();
        let ones = text.matches('1').count();
        assert!(ones == 30 || ones == 200, "{ones}");
        assert_eq!(text.matches('+').count(), ones);
        for g in pages.iter().flat_map(|p| glyphs(p)) {
            let cell = g.cell();
            assert!(cell.x + cell.width <= 570.5, "{cell:?}");
            assert!(g.font_size() > 12.0, "{}", g.font_size());
        }
    }
}

/// 点の数の上限は章ごとなので、本をまとめて組んでも、章ごとに組んでも、同じ結果になる。
#[test]
fn the_dot_allowance_is_the_same_for_the_whole_book_and_one_chapter() {
    let line = format!(
        "<p>前<math xmlns=\"http://www.w3.org/1998/Math/MathML\" mathsize=\"600%\">{}</math></p>",
        "<menclose notation=\"updiagonalstrike downdiagonalstrike circle\"><mn>1</mn></menclose>"
            .repeat(12)
    );
    let chapters = [xhtml("", &line.repeat(80)), xhtml("", &line)];
    let items = [
        EpubItem {
            id: "a",
            href: "a.xhtml",
            media: "application/xhtml+xml",
        },
        EpubItem {
            id: "b",
            href: "b.xhtml",
            media: "application/xhtml+xml",
        },
    ];
    let bytes = epub_bytes(
        "t",
        &items,
        &["a", "b"],
        &[
            ("a.xhtml", chapters[0].clone().into_bytes()),
            ("b.xhtml", chapters[1].clone().into_bytes()),
        ],
    );
    let book = OpenOptions::default()
        .open_bytes(&bytes, Format::Epub)
        .unwrap();
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(SERIF).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    settings.page_width = 2000.0;
    settings.page_height = 2000.0;
    let whole = engine
        .session(book.clone())
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    let chapter = |n: usize| {
        engine
            .session(book.clone())
            .unwrap()
            .layout_chapter(n, &settings)
            .unwrap()
            .pages
    };
    let (first, second) = (chapter(0), chapter(1));
    let count = |pages: &[Page]| -> usize { pages.iter().map(|p| rects(p).len()).sum() };
    assert_eq!(whole.len(), first.len() + second.len());
    // 前の章は上限を使い切り、次の章の式は点で描く。
    assert!(count(&first) > 190_000, "{}", count(&first));
    assert!(count(&second) > 100, "{}", count(&second));
    assert_eq!(count(&whole[first.len()..]), count(&second));
}

/// 伸びる括弧は、その行が直接持つ演算子だけで、`stretchy="false"` と内側の行は伸ばさない。
#[test]
fn only_the_stretchy_operators_of_the_row_grow() {
    let fraction = "<mfrac><mfrac><mn>1</mn><mn>2</mn></mfrac><mn>3</mn></mfrac>";
    let glyph_count = |inner: &str| glyphs(&lay(inner)).len();
    let stretched = glyph_count(&format!("<mo>(</mo>{fraction}"));
    let fixed = glyph_count(&format!("<mo stretchy=\"false\">(</mo>{fraction}"));
    assert!(stretched > fixed, "{stretched} {fixed}");
    assert_eq!(
        glyph_count(&format!("<mrow><mo>(</mo></mrow>{fraction}")),
        fixed
    );
}

/// 祖先の `display: none` と `visibility: hidden` は、式の字にも、属性で色を指定した字と地にも効く。
#[test]
fn hiding_a_formula_hides_its_colored_glyphs_and_lines() {
    let inner = "<mfrac><mn mathcolor=\"#f00\">1</mn><mn>2</mn></mfrac>\
                 <mstyle mathbackground=\"#0f0\"><mi>x</mi></mstyle>\
                 <menclose notation=\"box\"><mn>3</mn></menclose>";
    let shown = lay(inner);
    assert!(!rects(&shown).is_empty());
    let wrapped = |css: &str| {
        lay_with(
            &format!("<div style=\"{css}\">{}</div><p>次</p>", math(inner)),
            false,
            false,
        )
        .remove(0)
    };
    let none = wrapped("display:none");
    assert_eq!(drawn(&none), "次");
    assert!(rects(&none).is_empty());

    // `opacity` は継がないので、式を直に囲む要素に指定する。
    let faded = lay_with(
        &format!(
            "<div><span style=\"opacity:0\">{}</span></div><p>次</p>",
            math(inner)
                .trim_start_matches("<p>")
                .trim_end_matches("</p>")
        ),
        false,
        false,
    )
    .remove(0);
    for (css, hidden) in [
        ("visibility:hidden", wrapped("visibility:hidden")),
        ("opacity:0", faded),
    ] {
        for g in glyphs(&hidden).iter().filter(|g| g.source_char() != '次') {
            assert_eq!(g.color().a, 0, "{css} {}", g.source_char());
        }
        assert!(rects(&hidden).iter().all(|(_, c)| c[3] == 0), "{css}");
        assert_eq!(
            x(&hidden, '3'),
            x(&wrapped("display:block"), '3'),
            "場所は残る"
        );
    }
    // `display: contents` の中でも、式は同じ所に同じ形で出る。
    let (plain, contents) = (wrapped("display:block"), wrapped("display:contents"));
    assert_eq!(drawn(&plain), drawn(&contents));
    assert_eq!(rects(&plain), rects(&contents));
}

/// `menclose` の線は `notation` で決まる。CSS の枠の指定の有無では変わらない。
#[test]
fn menclose_lines_do_not_depend_on_css_border_style() {
    let inner = "<menclose notation=\"box\"><mn>1</mn></menclose>";
    let styled = lay_with(
        &format!("<style>menclose{{border-width:5px}}</style>{}", math(inner)),
        false,
        false,
    )
    .remove(0);
    assert_eq!(rects(&styled), rects(&lay(inner)));
    assert_eq!(rects(&styled).len(), 4);
}
