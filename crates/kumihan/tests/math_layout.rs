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
    lay_spaced(body, vertical, math_font, None)
}

/// `line_height` は、字の大きさを 1 とした行送り。
fn lay_spaced(body: &str, vertical: bool, math_font: bool, line_height: Option<f32>) -> Vec<Page> {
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
    settings.line_pitch = line_height.map(|n| n * settings.font_size);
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
    let base = lay("<mn>1</mn><mo lspace=\"0\" rspace=\"0\">+</mo><mn>2</mn>");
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

/// 「前」に続く、`pairs` 組の `1+` の式。行を分けられない式にする。
fn sum(pairs: usize) -> String {
    format!(
        "前<math xmlns=\"http://www.w3.org/1998/Math/MathML\">{}</math>",
        "<mn>1</mn><mo linebreak=\"nobreak\">+</mo>".repeat(pairs)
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
            "<p><span style=\"opacity:0\">{}</span></p><p>次</p>",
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

fn table(attrs: &str, rows: &[&[&str]]) -> String {
    let rows: String = rows
        .iter()
        .map(|row| {
            let cells: String = row.iter().map(|c| format!("<mtd>{c}</mtd>")).collect();
            format!("<mtr>{cells}</mtr>")
        })
        .collect();
    format!("<mtable {attrs}>{rows}</mtable>")
}

#[test]
fn table_cells_keep_the_size_and_share_a_baseline() {
    let page = lay(&table(
        "",
        &[&["<msup><mn>1</mn><mn>2</mn></msup>", "<mn>3</mn>"]],
    ));
    close(size(&page, '3'), em(&page));
    close(y(&page, '1'), y(&page, '3'));
}

#[test]
fn column_align_and_spacing_line_up_equations() {
    let page = lay(&table(
        "columnalign=\"right left\" columnspacing=\"0em\"",
        &[
            &["<mn>1</mn>", "<mo>=</mo><mn>2</mn>"],
            &["<mn>333</mn>", "<mo>=</mo><mn>4</mn>"],
        ],
    ));
    let equals: Vec<f32> = glyphs(&page)
        .iter()
        .filter(|g| g.source_char() == '=')
        .map(|g| g.cell().x)
        .collect();
    close(equals[0], equals[1]);
    let one = glyph(&page, '1').cell();
    assert!(
        equals[0] - (one.x + one.width) < em(&page) * 0.5,
        "{equals:?}"
    );
}

#[test]
fn row_align_moves_a_short_cell_in_its_row() {
    let tall = "<mfrac><mn>1</mn><mn>2</mn></mfrac>";
    let top = lay(&table("rowalign=\"top\"", &[&[tall, "<mn>3</mn>"]]));
    let bottom = lay(&table("rowalign=\"bottom\"", &[&[tall, "<mn>3</mn>"]]));
    assert!(y(&top, '3') + 3.0 < y(&bottom, '3'));
}

#[test]
fn table_lines_and_frame_are_drawn() {
    let cells: &[&[&str]] = &[&["<mn>1</mn>", "<mn>2</mn>"], &["<mn>3</mn>", "<mn>4</mn>"]];
    assert_eq!(rects(&lay(&table("", cells))).len(), 0);
    let lined = lay(&table(
        "frame=\"solid\" columnlines=\"solid\" rowlines=\"solid\"",
        cells,
    ));
    assert_eq!(rects(&lined).len(), 6, "{:?}", rects(&lined));
    let dashed = lay(&table("columnlines=\"dashed\"", cells));
    assert!(rects(&dashed).len() > 2, "{:?}", rects(&dashed));
}

#[test]
fn equal_columns_and_column_spacing_set_the_column_positions() {
    let cells: &[&[&str]] = &[&["<mn>1</mn>", "<mn>22222</mn>", "<mn>3</mn>"]];
    let equal = lay(&table("equalcolumns=\"true\" columnalign=\"left\"", cells));
    close(
        x(&equal, '2') - x(&equal, '1'),
        x(&equal, '3') - x(&equal, '2'),
    );
    let pair: &[&[&str]] = &[&["<mn>1</mn>", "<mn>2</mn>"]];
    let close_by = lay(&table("columnspacing=\"0.8em\"", pair));
    let apart = lay(&table("columnspacing=\"2em\"", pair));
    close(x(&apart, '2') - x(&close_by, '2'), 1.2 * em(&close_by));
}

#[test]
fn table_cells_are_inline_style_unless_asked() {
    let cells: &[&[&str]] = &[&["<mo>∑</mo><mn>1</mn>"]];
    let small = lay(&table("", cells));
    let large = lay(&table("displaystyle=\"true\"", cells));
    assert!(size(&large, '∑') > size(&small, '∑') + 1.0);
}

/// 行より背の高い表は、行の中に収める（次の行やページの外にはみ出さない）。
#[test]
fn a_tall_table_stays_inside_its_line() {
    let rows = "<mtr><mtd><mn>1</mn></mtd></mtr>".repeat(8);
    let body = format!(
        "<p>前<math xmlns=\"http://www.w3.org/1998/Math/MathML\"><mtable>{rows}</mtable></math>後</p><p>次</p>"
    );
    let page = lay_with(&body, false, false).remove(0);
    let next = glyph(&page, '次').cell().y;
    for g in glyphs(&page).iter().filter(|g| g.source_char() == '1') {
        let cell = g.cell();
        assert!(cell.y + cell.height <= next, "{cell:?} {next}");
    }
}

#[test]
fn numalign_and_denomalign_move_the_shorter_part() {
    let frac = |attrs: &str| lay(&format!("<mfrac {attrs}><mn>1</mn><mn>222222</mn></mfrac>"));
    let (centre, left, right) = (
        frac(""),
        frac("numalign=\"left\""),
        frac("numalign=\"right\""),
    );
    assert!(x(&left, '1') < x(&centre, '1') && x(&centre, '1') < x(&right, '1'));
    close(x(&left, '1'), x(&left, '2'));
    let under = lay("<mfrac denomalign=\"right\"><mn>111111</mn><mn>2</mn></mfrac>");
    assert!(x(&under, '2') > x(&under, '1') + em(&under));
}

#[test]
fn ms_shows_the_quotes_it_names_and_none_by_default() {
    assert_eq!(drawn(&lay("<ms>ab</ms>")), "前ab後");
    assert_eq!(
        drawn(&lay("<ms lquote=\"[\" rquote=\"]\">ab</ms>")),
        "前[ab]後"
    );
}

/// 行より背の高い式は、行ごと置き場所を動かして、前後の行の字に重ねない。行の中の字と式の軸の
/// 位置の差は、式の高さで変わらない。
#[test]
fn a_formula_taller_than_the_text_does_not_overlap_the_neighbouring_lines() {
    let table = |rows: usize| {
        format!(
            "<mtable>{}</mtable>",
            "<mtr><mtd><mn>1</mn></mtd></mtr>".repeat(rows)
        )
    };
    let fraction =
        "<mfrac><mfrac><mn>1</mn><mn>1</mn></mfrac><mfrac><mn>1</mn><mn>1</mn></mfrac></mfrac>";
    let formulas = [2, 3, 4, 5]
        .map(table)
        .into_iter()
        .chain([fraction.to_string()]);
    let mut report = String::new();
    let mut axis = None;
    for (at, inner) in formulas.enumerate() {
        let body = format!(
            "<p>上</p><p>前<math xmlns=\"http://www.w3.org/1998/Math/MathML\">{inner}</math>後</p><p>次</p>"
        );
        let page = lay_with(&body, false, false).remove(0);
        let bottom = |ch: char| {
            let cell = glyph(&page, ch).cell();
            cell.y + cell.height
        };
        let ink: Vec<(f32, f32)> = glyphs(&page)
            .iter()
            .filter(|g| g.source_char() == '1')
            .map(|g| (g.cell().y, g.cell().y + g.cell().height))
            .chain(rects(&page).iter().map(|(r, _)| (r.y, r.y + r.height)))
            .collect();
        let top = ink.iter().map(|i| i.0).fold(f32::MAX, f32::min);
        let low = ink.iter().map(|i| i.1).fold(f32::MIN, f32::max);
        let above = bottom('上') - top;
        let below = low - glyph(&page, '次').cell().y;
        if above > 0.01 || below > 0.01 {
            report.push_str(&format!("#{at}: above {above} below {below}\n"));
        }
        if at < 4 {
            // 表は軸を中心に置くので、墨の中央と字の位置の差は行の数で変わらない。
            let offset = (top + low) / 2.0 - glyph(&page, '前').cell().y;
            let first = *axis.get_or_insert(offset);
            if (offset - first).abs() > 0.5 {
                report.push_str(&format!("#{at}: axis {offset} {first}\n"));
            }
        }
    }
    // 縦書きは、行の幅の中央に式を置くので、隣の行に掛からない。
    let body = format!(
        "<p>上</p><p>前<math xmlns=\"http://www.w3.org/1998/Math/MathML\">{}</math>後</p><p>次</p>",
        table(4)
    );
    let page = lay_with(&body, true, false).remove(0);
    let (before, after) = (glyph(&page, '上').cell().x, glyph(&page, '次').cell());
    for g in glyphs(&page).iter().filter(|g| g.source_char() == '1') {
        let cell = g.cell();
        if cell.x + cell.width > before + 0.01 || cell.x < after.x + after.width - 0.01 {
            report.push_str(&format!("vertical: {cell:?} {before} {after:?}\n"));
        }
    }
    assert!(report.is_empty(), "{report}");
}

/// 式を 1 つ持つ本の、章の本文の字と、描いた字。
fn body_and_drawn(inner: &str) -> (String, String) {
    let book = OpenOptions::default()
        .open_bytes(&single_chapter_epub("t", "", &math(inner)), Format::Epub)
        .unwrap();
    let plain = hayate_kumihan::book::chapter_plain_text(&book.chapters()[0]);
    let drawn = drawn(&lay(inner));
    (plain.trim().to_string(), drawn)
}

fn same_body_and_drawn(inner: &str, expected: &str) {
    let (body, drawn) = body_and_drawn(inner);
    let expected = format!("前{expected}後");
    assert_eq!((body, drawn), (expected.clone(), expected), "{inner}");
}

#[test]
fn maction_takes_the_selected_child_in_the_text_and_on_the_page() {
    let action = |attrs: &str, children: &str| format!("<maction {attrs}>{children}</maction>");
    let three = "<mn>1</mn><mn>2</mn><mn>3</mn>";
    for (attrs, expected) in [
        ("", "1"),
        ("selection=\"2\"", "2"),
        ("selection=\"9\"", "1"),
        ("selection=\"0\"", "1"),
        ("selection=\"x\"", "1"),
    ] {
        same_body_and_drawn(&action(attrs, three), expected);
    }
    let nested = action(
        "selection=\"2\"",
        &format!("<mn>1</mn>{}", action("selection=\"3\"", three)),
    );
    same_body_and_drawn(&nested, "3");
    same_body_and_drawn(
        &action(
            "selection=\"2\"",
            "<mphantom><mn>9</mn></mphantom><mn>2</mn><annotation>8</annotation>",
        ),
        "2",
    );
    same_body_and_drawn(
        &action("selection=\"2\"", "<mn>1</mn><mn>2</mn><mspace/>"),
        "2",
    );
    // 子が自己終了の要素でも、後ろの子の番号はずれない。
    same_body_and_drawn(&action("selection=\"2\"", "<mspace/><mn>2</mn>"), "2");
}

#[test]
fn a_position_after_an_maction_comes_back_from_its_cfi() {
    let book = OpenOptions::default()
        .open_bytes(
            &single_chapter_epub(
                "t",
                "",
                &math("<maction selection=\"2\"><mn>11</mn><mn>2</mn></maction>"),
            ),
            Format::Epub,
        )
        .unwrap();
    let plain = hayate_kumihan::book::chapter_plain_text(&book.chapters()[0]);
    let at = plain.chars().position(|c| c == '後').unwrap();
    let position = hayate_kumihan::BookPosition::new(0, hayate_kumihan::CharOffset::new(at));
    let cfi = book.cfi_for_position(position).unwrap();
    assert_eq!(book.resolve_cfi(&cfi).unwrap(), position, "{cfi}");
}

#[test]
fn mglyph_and_ms_quotes_read_the_same_in_the_text_and_on_the_page() {
    same_body_and_drawn("<mi><mglyph alt=\"A\"/>b</mi>", "Ab");
    same_body_and_drawn("<mi> a <mglyph alt=\"A\"></mglyph> b </mi>", "aAb");
    same_body_and_drawn("<mi><mglyph/>b</mi>", "b");
    same_body_and_drawn("<mrow><mglyph alt=\"A\"/><mn>1</mn></mrow>", "1");
    same_body_and_drawn(
        "<mphantom><mi><mglyph alt=\"A\"/></mi></mphantom><mn>1</mn>",
        "1",
    );
    same_body_and_drawn("<ms lquote=\"[\" rquote=\"]\">ab</ms>", "[ab]");
    same_body_and_drawn("<ms lquote=\"[\" rquote=\"]\"/>", "[]");
    same_body_and_drawn("<ms lquote=\"[\" rquote=\"]\"><mi>a</mi></ms>", "[a]");
    same_body_and_drawn("<ms>ab</ms>", "ab");
}

/// `of` の墨の右端から `to` の左端までの空き。
fn gap(page: &Page, of: char, to: char) -> f32 {
    let cell = glyph(page, of).cell();
    glyph(page, to).cell().x - (cell.x + cell.width)
}

#[test]
fn the_place_in_the_row_decides_the_operator_form() {
    let infix = lay("<mn>1</mn><mo>-</mo><mn>2</mn>");
    let prefix = lay("<mo>-</mo><mn>2</mn>");
    assert!(gap(&infix, '-', '2') > 1.0);
    close(gap(&prefix, '-', '2'), 0.0);
    close(
        gap(
            &lay("<mn>1</mn><mo form=\"prefix\">-</mo><mn>2</mn>"),
            '-',
            '2',
        ),
        0.0,
    );
    // 空白の類いは位置に数えない。
    close(
        gap(&lay("<mtext>t</mtext><mo>-</mo><mn>2</mn>"), '-', '2'),
        0.0,
    );
    // 添字の付いた演算子の空きは、外の行が添字ごとに足す。
    let scripted = lay("<mn>1</mn><msup><mo>+</mo><mn>3</mn></msup><mn>2</mn>");
    assert!(gap(&scripted, '1', '+') > 1.0 && gap(&scripted, '3', '2') > 1.0);
    // 添字の中の演算子は後置で、空きを持たない。
    let script = lay("<msup><mn>1</mn><mo>+</mo></msup><mn>2</mn>");
    close(gap(&script, '1', '+'), 0.0);
    // 式全体が演算子 1 つのときも、空きを持つ。
    let alone = lay("<mo lspace=\"2em\" rspace=\"0\">+</mo>");
    close(gap(&alone, '前', '+'), em(&alone) * 2.0);
}

#[test]
fn operator_attributes_win_over_the_dictionary() {
    let tall = "<mfrac><mn>1</mn><mn>2</mn></mfrac>";
    let fence = |attrs: &str| lay(&format!("<mrow><mo {attrs}>(</mo>{tall}<mo>)</mo></mrow>"));
    let height = |page: &Page| {
        page.items()
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Glyph(g)
                    if matches!(g.source_char(), '(' | '\u{239b}'..='\u{239d}') =>
                {
                    Some((g.cell().y, g.cell().y + g.cell().height))
                }
                _ => None,
            })
            .fold((f32::MAX, f32::MIN), |a, b| (a.0.min(b.0), a.1.max(b.1)))
    };
    let reach = |page: &Page| {
        let (top, bottom) = height(page);
        bottom - top
    };
    assert!(reach(&fence("")) > reach(&fence("stretchy=\"false\"")) + 1.0);
    assert!(reach(&fence("")) > reach(&fence("maxsize=\"1em\"")) + 1.0);
    assert!(reach(&fence("minsize=\"8em\"")) > reach(&fence("")) + 1.0);
    // 左右対称でない伸びは、中身の上下に合わせる。
    let lopsided = |symmetric: &str| {
        height(&lay(&format!(
            "<mrow><mo {symmetric}>(</mo><msup><mn>1</mn><mfrac><mn>2</mn><mn>3</mn></mfrac></msup></mrow>"
        )))
    };
    assert_ne!(lopsided(""), lopsided("symmetric=\"false\""));
    // `lspace` の割合は、辞書の値に掛ける。
    let plain = lay("<mn>1</mn><mo>+</mo><mn>2</mn>");
    let doubled = lay("<mn>1</mn><mo lspace=\"200%\">+</mo><mn>2</mn>");
    close(gap(&doubled, '1', '+'), gap(&plain, '1', '+') * 2.0);
}

/// 行の中の式（`display="block"` でない）は `displaystyle` が偽で、大型の演算子は大きくせず、
/// 添え物は右に置く。
#[test]
fn a_formula_is_inline_style_unless_it_is_a_block() {
    let sum = "<munder><mo>∑</mo><mn>1</mn></munder><mn>2</mn>";
    let inline = lay(sum);
    let displayed = lay_with(
        &format!("<math display=\"block\">{sum}</math>"),
        false,
        false,
    )
    .remove(0);
    close(size(&inline, '∑'), size(&inline, '2'));
    assert!(x(&inline, '1') > x(&inline, '∑') + 1.0);
    assert!(size(&displayed, '∑') > size(&displayed, '2') * 1.2);
    assert!(y(&displayed, '1') > y(&displayed, '∑') + size(&displayed, '2') * 0.5);
    let large = |attrs: &str| {
        lay(&format!(
            "<mstyle displaystyle=\"true\"><mo {attrs}>∑</mo><mn>2</mn></mstyle>"
        ))
    };
    assert!(size(&large(""), '∑') > size(&large("largeop=\"false\""), '∑') * 1.2);
}

#[test]
fn accents_keep_the_size_of_the_script() {
    let over = |attr: &str| lay(&format!("<mover {attr}><mn>1</mn><mn>2</mn></mover>"));
    assert!(size(&over("accent=\"true\""), '2') > size(&over(""), '2'));
    let under = |attr: &str| lay(&format!("<munder {attr}><mn>1</mn><mn>2</mn></munder>"));
    assert!(size(&under("accentunder=\"true\""), '2') > size(&under(""), '2'));
}

#[test]
fn negative_room_pulls_back_but_stays_near_the_formula() {
    let plain = lay("<mn>1</mn><mn>2</mn>");
    let back = lay("<mn>1</mn><mspace width=\"-0.2em\"/><mn>2</mn>");
    assert!(x(&back, '2') < x(&plain, '2') && x(&back, '後') < x(&plain, '後'));
    let pulled = lay("<mn>1</mn><mo lspace=\"-0.2em\" rspace=\"0\">+</mo>");
    assert!(gap(&pulled, '1', '+') < -1.0);
    // 式の頭より 1em より左へは出さない。
    let far = lay("<mn>1111111111</mn><mspace width=\"-100em\"/><mn>2</mn>");
    assert!(x(&far, '2') >= x(&far, '1') - em(&far) - 0.01);
    // 幅が無くなる式は、本文の字になる。
    let none = lay("<mn>1</mn><mspace width=\"-100em\"/>");
    // 本文の形は `mspace` の分の空白を持つ。
    assert_eq!(drawn(&none), "前1 後");
    assert!(x(&none, '後') >= x(&none, '1'));
}

#[test]
fn table_spacing_and_alignment_attributes_take_effect() {
    let table = |attrs: &str, rows: &str| lay(&format!("<mtable {attrs}>{rows}</mtable>"));
    let two = "<mtr><mtd><mn>1</mn></mtd></mtr><mtr><mtd><mn>2</mn></mtd></mtr>";
    let framed = table("frame=\"solid\"", two);
    let wide = table("frame=\"solid\" framespacing=\"2em 1em\"", two);
    assert!(x(&wide, '1') > x(&framed, '1') + em(&framed));
    let uneven = "<mtr><mtd><mfrac><mn>8</mn><mn>9</mn></mfrac></mtd></mtr>\
                  <mtr><mtd><mn>1</mn></mtd></mtr><mtr><mtd><mn>2</mn></mtd></mtr>";
    let pitch = |page: &Page| y(page, '2') - y(page, '1');
    assert!(pitch(&table("equalrows=\"true\"", uneven)) > pitch(&table("", uneven)) + 1.0);
    // 欄、行、表の順で指定が勝つ。
    let rows = |row: &str, cell: &str| {
        format!(
            "<mtr {row}><mtd {cell}><mn>1</mn></mtd></mtr><mtr><mtd><mn>222222</mn></mtd></mtr>"
        )
    };
    let left = table("columnalign=\"left\"", &rows("", ""));
    let by_row = table("columnalign=\"left\"", &rows("columnalign=\"right\"", ""));
    let by_cell = table("", &rows("columnalign=\"right\"", "columnalign=\"left\""));
    assert!(x(&by_row, '1') > x(&left, '1') + em(&left));
    close(x(&by_cell, '1'), x(&left, '1'));
    let beside = "<mtr><mtd><mn>1</mn></mtd><mtd><mfrac><mn>8</mn><mn>9</mn></mfrac></mtd></mtr>";
    let tall = |row: &str, cell: &str| {
        y(
            &table(
                "",
                &beside
                    .replacen("<mtr>", &format!("<mtr {row}>"), 1)
                    .replacen("<mtd>", &format!("<mtd {cell}>"), 1),
            ),
            '1',
        )
    };
    assert!(tall("rowalign=\"top\"", "") < tall("rowalign=\"bottom\"", ""));
    close(
        tall("rowalign=\"top\"", "rowalign=\"bottom\""),
        tall("rowalign=\"bottom\"", ""),
    );
    let spanned = table(
        "",
        "<mtr><mtd rowspan=\"2\"><mn>1</mn></mtd><mtd><mn>2</mn></mtd></mtr>\
         <mtr><mtd><mn>3</mn></mtd></mtr>",
    );
    assert!(x(&spanned, '3') > x(&spanned, '1'));
    assert!(y(&spanned, '2') < y(&spanned, '1') && y(&spanned, '1') < y(&spanned, '3'));
    // 縦書きでも、欄は式の向きに並ぶ。
    let vertical = lay_with(&math(&format!("<mtable>{two}</mtable>")), true, false).remove(0);
    assert_eq!(drawn(&vertical), "前12後");
}

/// 破線の点が上限を使い切った後の線は、実線にする。
#[test]
fn dashed_lines_past_the_dot_allowance_are_drawn_solid() {
    let row = format!("<mtr>{}</mtr>", "<mtd><mn>1</mn></mtd>".repeat(30));
    let page = lay(&format!(
        "<mtable rowlines=\"dashed\" columnlines=\"dashed\">{}</mtable>",
        row.repeat(30)
    ));
    let lengths: Vec<f32> = rects(&page)
        .iter()
        .map(|(r, _)| r.width.max(r.height))
        .collect();
    let dash = em(&page) * 0.31;
    let dashed = lengths.iter().filter(|&&l| l <= dash).count();
    let solid = lengths.iter().filter(|&&l| l > em(&page) * 10.0).count();
    assert!(
        dashed > 1000 && dashed <= 4096 && solid > 0,
        "{dashed} {solid}"
    );
}

/// `alttext` が組める長さの上限ちょうどでも超えても、本文の字と後ろの位置は同じ決まりになる。
#[test]
fn alttext_at_the_length_limit_keeps_the_positions_after_it() {
    for length in [4096, 4097] {
        let alt = "1".repeat(length);
        let body = format!("<p>前<math alttext=\"{alt}\"><mn>9</mn></math>後</p>");
        let pages = lay_with(&body, false, false);
        let after = pages
            .iter()
            .flat_map(glyphs)
            .find(|g| g.source_char() == '後')
            .unwrap();
        assert_eq!(after.text_range().start().get(), 1 + length);
        let typeset = pages
            .iter()
            .flat_map(glyphs)
            .any(|g| g.source_char() == '9');
        assert_eq!(typeset, length == 4096);
    }
}

/// 右から左の段落の中でも、式の中は左から右に並ぶ。
#[test]
fn a_formula_in_a_right_to_left_paragraph_keeps_its_own_order() {
    for alttext in ["", " alttext=\"one plus two\""] {
        let body = format!(
            "<p dir=\"rtl\">\u{5d0}\u{5d1} <math{alttext}><mn>1</mn><mo>+</mo><mn>2</mn></math> \u{5d2}\u{5d3}</p>"
        );
        let page = lay_with(&body, false, false).remove(0);
        assert!(x(&page, '1') < x(&page, '+') && x(&page, '+') < x(&page, '2'));
    }
}

/// 段組の中の式は、1 つの式の字形が同じ段に入る。
#[test]
fn a_described_formula_stays_in_one_column() {
    let formula = "<math alttext=\"sum\"><mn>1</mn><mo>+</mo><mn>2</mn></math>";
    let body = format!(
        "<div style=\"column-count:2\">{}</div>",
        format!("<p>x{formula}</p>").repeat(150)
    );
    let pages = lay_with(&body, false, false);
    let mut formulas = 0;
    for page in &pages {
        let drawn: Vec<&GlyphPlacement> = glyphs(page)
            .into_iter()
            .filter(|g| matches!(g.source_char(), '1' | '+' | '2'))
            .collect();
        for one in drawn.chunks(3) {
            assert_eq!(one.len(), 3);
            assert!(one.iter().all(|g| g.text_range() == one[0].text_range()));
            assert!(one[2].cell().x - one[0].cell().x < 100.0, "{one:?}");
            assert!((one[2].cell().y - one[0].cell().y).abs() < 1.0, "{one:?}");
            formulas += 1;
        }
    }
    assert_eq!(formulas, 150);
}

/// `alttext` の空白が本文で畳まれても、式の字形の範囲は、後ろの字の始まりで終わる。
#[test]
fn the_range_of_a_described_formula_ends_where_the_next_character_starts() {
    for alt in [
        "a b", "a\n b", "a\t\tb", "  a  b  ", "a   b\n", "\n\ta", "あ\nい",
    ] {
        let body = format!("<p>前<math alttext=\"{alt}\"><mn>9</mn></math>後</p>");
        let page = lay_with(&body, false, false).remove(0);
        let formula = glyph(&page, '9').text_range();
        assert_eq!(formula.start().get(), 1, "{alt:?}");
        assert_eq!(
            formula.end(),
            glyph(&page, '後').text_range().start(),
            "{alt:?}"
        );
    }
}

/// 背の高い式の、描いた字と線の上の端と下の端。式の字は `1` だけにする。
fn formula_ink(page: &Page) -> (f32, f32) {
    let ink: Vec<(f32, f32)> = glyphs(page)
        .iter()
        .filter(|g| g.source_char() == '1')
        .map(|g| (g.cell().y, g.cell().y + g.cell().height))
        .chain(
            rects(page)
                .iter()
                // 赤は箱の枠、青は次の行の式。
                .filter(|(r, c)| r.width < 100.0 && c[..3] != [255, 0, 0] && c[..3] != [0, 0, 255])
                .map(|(r, _)| (r.y, r.y + r.height)),
        )
        .collect();
    (
        ink.iter().map(|i| i.0).fold(f32::MAX, f32::min),
        ink.iter().map(|i| i.1).fold(f32::MIN, f32::max),
    )
}

const TALL: [&str; 2] = [
    "<mtable><mtr><mtd><mn>1</mn></mtd></mtr><mtr><mtd><mn>1</mn></mtd></mtr><mtr><mtd><mn>1</mn></mtd></mtr></mtable>",
    "<mfrac><mfrac><mn>1</mn><mn>1</mn></mfrac><mfrac><mn>1</mn><mn>1</mn></mfrac></mfrac>",
];

/// 式の行の次の行に何があっても、行送りが狭くても、式は上下の行の字に掛からない。
#[test]
fn a_tall_formula_stays_clear_of_what_the_next_line_holds() {
    let pitch = |line_height| {
        let page = lay_spaced("<p>上<br/>次</p>", false, false, Some(line_height)).remove(0);
        glyph(&page, '次').cell().y - glyph(&page, '上').cell().y
    };
    assert!(pitch(1.2) < pitch(1.5) && pitch(1.5) < pitch(1.8));
    let nexts = [
        "次次次",
        "<ruby>次<rt>つぎ</rt></ruby>次",
        "<span style=\"text-emphasis: filled\">次次</span>",
        "次<sup>2</sup>次",
        "<span style=\"font-size:0.7em\">次次次次</span>",
        "<span style=\"font-size:1.5em\">次次</span>",
        "次<math xmlns=\"http://www.w3.org/1998/Math/MathML\"><msup><mn>2</mn><mn>2</mn></msup></math>",
        // 上へは出ず、下に深い式だけの行。行ごと上がる。
        "<math xmlns=\"http://www.w3.org/1998/Math/MathML\" mathcolor=\"#00f\"><munder><mn>2</mn><mfrac><mn>2</mn><mn>2</mn></mfrac></munder></math>",
        "<math xmlns=\"http://www.w3.org/1998/Math/MathML\" mathcolor=\"#00f\"><mi>次</mi></math>",
        "次<math xmlns=\"http://www.w3.org/1998/Math/MathML\" mathcolor=\"#00f\"><mfrac><mn>2</mn><mn>2</mn></mfrac></math>次",
    ];
    let mut report = String::new();
    for line_height in [1.2, 1.5, 1.8] {
        for inner in TALL {
            for next in nexts
                .iter()
                .map(|n| format!("<br/>{n}"))
                .chain(["</p><p>次".to_string(), String::new()])
            {
                let body = format!(
                    "<p>上上<br/>前<math xmlns=\"http://www.w3.org/1998/Math/MathML\">{inner}</math>後{next}</p>"
                );
                let page = lay_spaced(&body, false, false, Some(line_height)).remove(0);
                let (top, low) = formula_ink(&page);
                let above = glyph(&page, '上').cell();
                if above.y + above.height > top + 0.01 {
                    report.push_str(&format!("{line_height} {next}: above {top}\n"));
                }
                let below = glyphs(&page)
                    .iter()
                    .filter(|g| !"上前後1".contains(g.source_char()))
                    .map(|g| g.cell().y)
                    .chain(
                        rects(&page)
                            .iter()
                            .filter(|(_, c)| c[..3] == [0, 0, 255])
                            .map(|(r, _)| r.y),
                    )
                    .fold(f32::MAX, f32::min);
                if low > below + 0.01 {
                    report.push_str(&format!("{line_height} {next}: below {low} {below}\n"));
                }
            }
        }
    }
    assert!(report.is_empty(), "{report}");
}

/// 箱の最後の行とページの最後の行の式は、箱とページの本文の中に収まる。
#[test]
fn a_tall_formula_on_the_last_line_stays_in_the_box_and_the_page() {
    for line_height in [1.2, 1.5, 1.8] {
        for inner in TALL {
            let formula =
                format!("<math xmlns=\"http://www.w3.org/1998/Math/MathML\">{inner}</math>");
            let body = format!("<div style=\"border:1px solid #f00\"><p>前{formula}後</p></div>");
            let page = lay_spaced(&body, false, false, Some(line_height)).remove(0);
            let (_, low) = formula_ink(&page);
            let bottom = rects(&page)
                .iter()
                .filter(|(_, c)| c[0] == 255 && c[1] == 0)
                .map(|(r, _)| r.y + r.height)
                .fold(f32::MIN, f32::max);
            assert!(low <= bottom - 1.0 + 0.01, "{line_height}: {low} {bottom}");

            // ページの終わりに来る高さを総当たりで含める。
            for spacer in 0..30 {
                let body = format!(
                    "<div style=\"height:{}px\"></div><p>{}</p>",
                    1700 + spacer * 9,
                    format!("前{formula}後<br/>").repeat(3)
                );
                let pages = lay_spaced(&body, false, false, Some(line_height));
                for page in &pages {
                    if glyphs(page).iter().any(|g| g.source_char() == '1') {
                        let (_, low) = formula_ink(page);
                        assert!(low <= 1970.0 + 0.01, "{line_height} {spacer}: {low}");
                    }
                }
            }
        }
    }
}

/// 次の行が普通の字だけのとき、行送りの空きに収まる式は、行を広げず、後ろの行を動かさない。
#[test]
fn a_formula_that_fits_the_room_between_lines_moves_no_other_line() {
    let next_top = |formula: &str| {
        let body = format!(
            "<p>前<math xmlns=\"http://www.w3.org/1998/Math/MathML\">{formula}</math>後<br/>次</p>"
        );
        let page = lay_with(&body, false, false).remove(0);
        (glyph(&page, '前').cell().y, glyph(&page, '次').cell().y)
    };
    let plain = next_top("<mn>1</mn>");
    assert_eq!(next_top("<mfrac><mn>1</mn><mn>1</mn></mfrac>"), plain);
}

/// 次の行に式があっても、普通の式どうしの行は広がらない。
#[test]
fn lines_of_ordinary_formulas_keep_the_line_pitch() {
    let pitch = |first: &str, second: &str| {
        let body = format!("<p>前{first}後<br/>次{second}</p>");
        let page = lay_with(&body, false, false).remove(0);
        page.lines()[1].rect().y - page.lines()[0].rect().y
    };
    let plain = pitch("", "");
    for inner in [
        "<mi>x</mi>",
        "<msup><mi>x</mi><mn>2</mn></msup>",
        "<mfrac><mn>1</mn><mn>2</mn></mfrac>",
    ] {
        let formula = format!("<math xmlns=\"http://www.w3.org/1998/Math/MathML\">{inner}</math>");
        close(pitch(&formula, &formula), plain);
    }
}

/// 2 行以上にわたる欄の高い式も、欄の中に収まる。
#[test]
fn a_tall_formula_in_a_spanning_cell_stays_in_the_cell() {
    for inner in TALL {
        let formula = format!("<math xmlns=\"http://www.w3.org/1998/Math/MathML\">{inner}</math>");
        let cell = "style=\"border:1px solid #f00\"";
        let body = format!(
            "<table><tr><td rowspan=\"2\" {cell}>甲<br/>前{formula}後<br/>前{formula}後<br/>前{formula}後</td>\
             <td>乙</td></tr><tr><td>丙</td></tr></table>"
        );
        let page = lay_with(&body, false, false).remove(0);
        let (_, low) = formula_ink(&page);
        let bottom = rects(&page)
            .iter()
            .filter(|(_, c)| c[..3] == [255, 0, 0])
            .map(|(r, _)| r.y + r.height)
            .fold(f32::MIN, f32::max);
        assert!(low <= bottom + 0.01, "{low} {bottom}");
    }
}

/// 背の高い式で見出しが広がっても、後の本文は行送りの格子に残る。
#[test]
fn a_heading_widened_by_a_tall_formula_keeps_the_line_grid() {
    let settings = LayoutSettings::default();
    let after = |inner: &str| {
        let body = format!(
            "<h2 style=\"margin:0;font-size:1em\">前<math xmlns=\"http://www.w3.org/1998/Math/MathML\">{inner}</math></h2>\
             <p style=\"margin:0\">次</p>"
        );
        let page = lay_spaced(&body, false, false, Some(1.5)).remove(0);
        glyph(&page, '次').cell().y
    };
    let pitch = 1.5 * settings.font_size;
    let plain = after("<mn>1</mn>");
    for inner in TALL {
        let steps = (after(inner) - plain) / pitch;
        assert!(steps > 0.5, "{steps}");
        close(steps, steps.round());
    }
}

/// `break-inside: avoid` の段落は、広がった行の分も数えて、次のページへ送る。
#[test]
fn a_block_that_avoids_breaks_counts_its_widened_lines() {
    for inner in TALL {
        let formula = format!("<math xmlns=\"http://www.w3.org/1998/Math/MathML\">{inner}</math>");
        // ブロックの上の余白を変えて、ページの終わりに来る所を総当たりする。
        for margin in 0..150 {
            let body = format!(
                "<p>{}</p><p style=\"break-inside:avoid;margin-top:{}px\">{}</p>",
                "あ<br/>".repeat(50),
                margin * 4,
                format!("前{formula}後<br/>").repeat(6)
            );
            let pages = lay_spaced(&body, false, false, Some(1.2));
            let holding = pages
                .iter()
                .filter(|page| glyphs(page).iter().any(|g| g.source_char() == '前'))
                .count();
            assert_eq!(holding, 1, "{margin}");
        }
    }
}

/// 帯のような長いページでも、式の数に対して、強調とキャレットの時間は 2 乗にならない。
#[test]
fn highlighting_many_described_formulas_takes_linear_time() {
    let formula = "<math xmlns=\"http://www.w3.org/1998/Math/MathML\" alttext=\"a+b\">\
                   <mi>a</mi><mo>+</mo><mi>b</mi></math>";
    let run = |n: usize| {
        let body = format!("<p>{}</p>", format!("前{formula}後<br/>").repeat(n));
        let book = OpenOptions::default()
            .open_bytes(&single_chapter_epub("t", "", &body), Format::Epub)
            .unwrap();
        let mut engine = Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        let font = engine.load_user_font_file(SERIF).unwrap();
        let mut settings = LayoutSettings::default();
        settings.font_family = font.families[0].clone();
        settings.page_height = 30_000.0;
        let mut session = engine.session(book).unwrap();
        let pages = session.layout(&settings).unwrap().pages;
        assert_eq!(pages.len(), 1);
        let page = &pages[0];
        let start = Stopwatch::start();
        for _ in 0..50 {
            assert!(!page.rects_for_range(page.range()).is_empty());
            assert!(page.caret_rect(page.range().start()).is_some());
        }
        start.elapsed()
    };
    scaling::assert_not_quadratic("式の数", 100, run);
}
