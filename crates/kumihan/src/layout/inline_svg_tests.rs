//! 本文に直接書いた `svg` は、同じ絵を指す `img` と同じに置く。

use crate::book::{ChapterPart, Inner};
use crate::css::ResolveContext;
use crate::display::{DisplayItem, Page};
use crate::{Engine, LayoutSettings};

/// 10 × 10 の絵。`attrs` は `svg` の始まりのタグに足す。
fn svg(attrs: &str) -> String {
    format!(
        "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 10 10' {attrs}>\
         <rect width='10' height='10'/></svg>"
    )
}

/// 1 ページ目。`%` は、本文に直接書くなら `svg`、そうでなければ同じ絵の `img`。
fn page(body: &str, css: &str, vertical: bool, dir: &str, markup: &str, written: bool) -> Page {
    let drawing = if written {
        markup.to_string()
    } else {
        "<img class='i' src='a.svg' alt=''/>".to_string()
    };
    let mut book = Inner {
        vertical,
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: format!(
                "<html{dir}><body>{}</body></html>",
                body.replace('%', &drawing)
            )
            .into(),
            linear: true,
            ..Default::default()
        }],
        css: css.to_string(),
        ..Default::default()
    }
    .into_test_book();
    book.insert_image("a.svg", markup.as_bytes().to_vec());
    let mut engine = Engine::builder().system_fonts(false).build();
    let family = engine
        .load_user_font_bytes(include_bytes!("../../tests/fonts/HayateTestSerif.ttf"))
        .unwrap()
        .families[0]
        .clone();
    let settings = LayoutSettings {
        font_family: family,
        ..LayoutSettings::default()
    };
    let mut session = engine.session(book).unwrap();
    session
        .layout_chapter(0, &settings)
        .unwrap()
        .pages
        .remove(0)
}

/// 字（本文の番号つき）か絵の、置き場。
type Placed = (Option<(char, u32)>, [f32; 4]);

/// 字の位置と本文の番号、絵の置き場。
fn placed(page: &Page) -> Vec<Placed> {
    page.items
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) => Some((
                Some((g.ch, g.char_offset)),
                [g.x, g.y, g.font_size, g.cell_w],
            )),
            DisplayItem::Image(i) => {
                Some((None, [i.rect.x, i.rect.y, i.rect.width, i.rect.height]))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn a_written_svg_takes_the_place_an_img_of_it_takes() {
    let sized = svg("class='i' width='10' height='10'");
    let by_css = svg("class='i'");
    let wide = "<svg xmlns='http://www.w3.org/2000/svg' class='i' viewBox='0 0 900 900'>\
                <rect width='900' height='900'/></svg>";
    let css_size = ".i { width: 1em; height: 1em }";
    let up = ".i { vertical-align: super; width: 1em }";
    let margins = ".i { margin: 0 1em; width: 1em }";
    for (markup, css) in [
        (sized.as_str(), ""),
        (by_css.as_str(), css_size),
        (by_css.as_str(), up),
        (sized.as_str(), margins),
        (wide, ""),
    ] {
        for body in [
            "<p>x%y</p>",
            "<p>x<sup>%</sup>y</p>",
            "<table><tr><td>x%y</td></tr></table>",
            "<table><tr><td>%</td><td>x</td></tr></table>",
        ] {
            for (vertical, dir) in [(false, ""), (true, ""), (false, " dir='rtl'")] {
                let written = placed(&page(body, css, vertical, dir, markup, true));
                let shown = placed(&page(body, css, vertical, dir, markup, false));
                assert_eq!(written, shown, "{vertical} {dir} {css} {body} {markup}");
            }
        }
    }
}

#[test]
fn a_small_written_svg_stays_in_the_line() {
    for vertical in [false, true] {
        let markup = svg("width='10' height='10'");
        let items = placed(&page("<p>x%y</p>", "", vertical, "", &markup, true));
        let along = |i: usize| {
            if vertical {
                items[i].1[1]
            } else {
                items[i].1[0]
            }
        };
        let across = |i: usize| {
            if vertical {
                items[i].1[0]
            } else {
                items[i].1[1]
            }
        };
        assert_eq!(items.len(), 3, "{items:?}");
        assert_eq!(across(0), across(2), "{vertical}");
        assert!(along(0) < along(1) && along(1) < along(2), "{vertical}");
        // 絵は本文の番号を持たない。
        assert_eq!(items[0].0, Some(('x', 0)));
        assert_eq!(items[2].0, Some(('y', 1)));
    }
}

#[test]
fn a_written_svg_alone_keeps_its_own_block() {
    let markup = svg("width='10' height='10'");
    let body = "<p>x</p><div>%</div><p>y</p>";
    let items = placed(&page(body, "", false, "", &markup, true));
    assert_eq!(items.len(), 3, "{items:?}");
    assert!(items[0].1[1] < items[1].1[1] && items[1].1[1] < items[2].1[1]);
}

/// 大きさの決まらない絵は、行を分けずに字の大きさで置く。
#[test]
fn a_written_svg_without_a_size_does_not_break_the_line() {
    let markup = "<svg xmlns='http://www.w3.org/2000/svg'><rect width='1' height='1'/></svg>";
    let items = placed(&page("<p>x%y</p>", "", false, "", markup, true));
    assert_eq!(items.len(), 3, "{items:?}");
    assert_eq!(items[0].1[1], items[2].1[1]);
    let size = items[0].1[2];
    assert_eq!(items[1].1[2], size);
    assert_eq!(items[1].1[3], size);
}

const MARGIN: f32 = 20.0;

/// 章を `font_size` の字で組んだ 1 ページ目の、絵の幅と高さと代わりの文、本文の字の大きさ。
fn pictures(body: &str, css: &str, font_size: f32) -> (Vec<(f32, f32, String)>, f32, f32) {
    let mut book = Inner {
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        css: css.to_string(),
        ..Default::default()
    }
    .into_test_book();
    book.insert_image("unused.svg", Vec::new());
    let mut engine = Engine::builder().system_fonts(false).build();
    let family = engine
        .load_user_font_bytes(include_bytes!("../../tests/fonts/HayateTestSerif.ttf"))
        .unwrap()
        .families[0]
        .clone();
    let settings = LayoutSettings {
        font_family: family,
        font_size,
        margin: Some(MARGIN),
        ..LayoutSettings::default()
    };
    let mut session = engine.session(book).unwrap();
    let page = session
        .layout_chapter(0, &settings)
        .unwrap()
        .pages
        .remove(0);
    let shown = page
        .items
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Image(i) => Some((i.rect.width, i.rect.height, i.alt().to_string())),
            _ => None,
        })
        .collect();
    let glyph = page
        .items
        .iter()
        .find_map(|item| match item {
            DisplayItem::Glyph(g) => Some(g.font_size),
            _ => None,
        })
        .unwrap_or(0.0);
    (shown, glyph, settings.page_width - 2.0 * MARGIN)
}

fn drawing(attrs: &str, content: &str) -> String {
    format!("<svg xmlns='http://www.w3.org/2000/svg' {attrs}>{content}</svg>")
}

const RECT: &str = "<rect width='10' height='10'/>";

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.6
}

#[test]
fn the_lengths_of_a_written_svg_follow_the_font_size_of_the_book() {
    for font_size in [18.0, 30.0] {
        for (attrs, em) in [
            ("width='1em' height='1em'", 1.0),
            ("width='2ex' height='2ex'", 1.0),
            ("width='1rem' height='1rem'", 1.0),
        ] {
            let markup = drawing(&format!("viewBox='0 0 10 10' {attrs}"), RECT);
            for body in [
                format!("<p>x{markup}y</p>"),
                format!("<p>x</p><div>{markup}</div>"),
            ] {
                let (shown, glyph, _) = pictures(&body, "", font_size);
                let (w, h, _) = shown[0];
                assert!(
                    near(w, glyph * em) && near(h, glyph * em),
                    "{font_size} {attrs} {body} {w} {h} {glyph}"
                );
            }
        }
    }
}

#[test]
fn an_em_of_a_written_svg_is_the_font_size_of_its_element() {
    let markup = drawing("viewBox='0 0 10 10' width='1em' height='1em'", RECT);
    let body = format!("<p>x<span style='font-size: 0.5em'>{markup}</span>y</p>");
    let (shown, glyph, _) = pictures(&body, "", 30.0);
    assert!(near(shown[0].0, glyph * 0.5), "{shown:?} {glyph}");
}

/// 片方の長さだけを持つ絵は、`viewBox` の比を保つ。
#[test]
fn a_written_svg_with_one_length_keeps_the_ratio_of_its_view_box() {
    for (attrs, w, h) in [
        ("width='1em'", 18.0, 9.0),
        ("height='1em'", 36.0, 18.0),
        ("width='20'", 20.0, 10.0),
    ] {
        let markup = drawing(&format!("viewBox='0 0 20 10' {attrs}"), RECT);
        let (shown, ..) = pictures(&format!("<p>x{markup}y</p>"), "", 18.0);
        assert!(
            near(shown[0].0, w) && near(shown[0].1, h),
            "{attrs} {shown:?}"
        );
    }
}

#[test]
fn a_percent_width_of_a_written_svg_in_a_line_is_of_the_line() {
    let markup = drawing("viewBox='0 0 20 10' width='10%'", RECT);
    let (shown, _, width) = pictures(&format!("<p>x{markup}y</p>"), "", 18.0);
    assert!(near(shown[0].0, width * 0.1), "{shown:?} {width}");
    assert!(near(shown[0].1, width * 0.05), "{shown:?} {width}");
}

/// 大きさも `viewBox` も無い絵は、行の太さの向きを字の大きさにして、比を保つ。
#[test]
fn a_wide_written_svg_without_a_size_keeps_its_ratio() {
    let markup = drawing("", "<rect width='40' height='10'/>");
    let (shown, glyph, _) = pictures(&format!("<p>x{markup}y</p>"), "", 18.0);
    let (w, h, _) = shown[0];
    assert!(near(h, glyph) && near(w, glyph * 4.0), "{shown:?}");
}

#[test]
fn a_written_svg_is_named_as_in_the_accessibility_tree() {
    for (attrs, content, name) in [
        ("aria-label='丸'", "<title>四角</title>", "丸"),
        ("", "<title>四角</title>", "四角"),
        ("", "<text>ab</text>", "ab"),
        ("", "", ""),
    ] {
        let markup = drawing(
            &format!("viewBox='0 0 10 10' width='10' height='10' {attrs}"),
            &format!("{content}{RECT}"),
        );
        let (shown, ..) = pictures(&format!("<p>x{markup}y</p>"), "", 18.0);
        assert_eq!(shown[0].2, name, "{attrs} {content}");
        // 画像の一覧も同じ代わりの文を返す。
        let book = Inner {
            chapters: vec![ChapterPart {
                href: "c.xhtml".into(),
                xhtml: format!("<html><body><p>x{markup}y</p></body></html>").into(),
                linear: true,
                ..Default::default()
            }],
            ..Default::default()
        }
        .into_test_book();
        assert_eq!(
            crate::contents::book_images(&book).unwrap()[0].alt,
            name,
            "{attrs} {content}"
        );
    }
}

/// 同じ絵でも、要素の名前が違えば代わりの文は違う。
#[test]
fn the_same_drawing_takes_the_name_of_its_element() {
    let named = |label: &str| {
        drawing(
            &format!("width='10' height='10' {label}"),
            "<text>ab</text>",
        )
    };
    let body = format!(
        "<p>x{}{}{}y</p>",
        named("aria-label='丸'"),
        named(""),
        named("")
    );
    let (shown, ..) = pictures(&body, "", 18.0);
    let names: Vec<&str> = shown.iter().map(|s| s.2.as_str()).collect();
    assert_eq!(names, ["丸", "ab", "ab"]);
}

/// 字のある欄の中の `%` の幅の絵は、行に入らなくても、行の長さに対する割合で置く。
#[test]
fn a_percent_width_in_a_text_cell_stays_a_share_of_the_line() {
    let wide = drawing("viewBox='0 0 20 10' width='50%'", RECT);
    let body = format!("<table><tr><td>x{wide}y</td><td>x</td></tr></table>");
    let (cell, _, width) = pictures(&body, "", 18.0);
    assert!(
        cell[0].0 > 100.0 && cell[0].0 <= width * 0.5 + 0.6,
        "{cell:?}"
    );
    assert!(near(cell[0].0, cell[0].1 * 2.0), "{cell:?}");
}

/// 設定の字が 16px の本の文脈。
const CONTEXT: ResolveContext<'static> = ResolveContext {
    root_font_size: 16.0,
    rem_font_size: 16.0,
    page_width: 600.0,
    page_height: 800.0,
    font_size_cap: 800.0,
    line_height: 1.8,
    root_line_height: 1.8,
    abs_scale: 1.0,
    color_scheme: crate::ColorScheme::Light,
    match_work: None,
    media_answers: None,
    forced_vertical: None,
    setting_vertical: None,
    unmarked_vertical: false,
    turned: false,
};

fn context(families: &[String]) -> super::SvgContext<'_> {
    super::SvgContext {
        font: 18.0,
        resolve: &CONTEXT,
        color: [0x12, 0x34, 0x56, 0xff],
        families,
        weight: 400,
        italic: false,
        letter_spacing: 0.0,
        declared: 0,
    }
}

/// 書き直した字面。直すものが無ければ元のまま。
fn rewritten(markup: &str, cx: super::SvgContext<'_>) -> String {
    match super::sized_svg(markup, super::SvgUses::of(markup), cx) {
        Some(out) => String::from_utf8(out.to_vec()).unwrap(),
        None => markup.to_string(),
    }
}

fn sized(markup: &str) -> String {
    rewritten(markup, context(&[]))
}

#[test]
fn a_written_svg_is_given_the_font_size_of_its_element() {
    let plain = drawing("viewBox='0 0 10 10' width='10' height='10'", RECT);
    assert!(sized(&plain).starts_with("<svg font-size=\"18\" "));
    // 根が持つ `font-size` は変えず、根の長さもそれで解く。
    let own = drawing("font-size='10' width='2em' height='1rem'", RECT);
    let out = sized(&own);
    assert!(
        out.contains("font-size='10'") && out.contains("width='20'") && out.contains("height='16'"),
        "{out}"
    );
    // 要素の字に比べる `font-size` は px に直す。
    for (value, px) in [
        ("2em", "36"),
        ("150%", "27"),
        ("2ex", "18"),
        ("2rem", "32"),
        ("large", "19.2"),
        ("x-large", "24"),
        ("inherit", "18"),
    ] {
        let markup = drawing(&format!("font-size='{value}'"), RECT);
        assert!(
            sized(&markup).contains(&format!("font-size='{px}'")),
            "{value}"
        );
    }
    // `style` の字の大きさは、CSS が解いた値を後ろに足して勝たせる。
    let styled = drawing("style='font-size: 2em'", RECT);
    assert!(sized(&styled).contains("style='font-size: 2em;font-size:18px'"));
}

/// 根のタグの書き方が変わっていても、直す場所を取り違えない。
#[test]
fn the_root_tag_of_a_written_svg_is_rewritten_where_it_stands() {
    for (markup, out) in [
        ("<svg/>", "<svg font-size=\"18\"/>"),
        (
            "<svg:svg height=1em></svg:svg>",
            "<svg:svg font-size=\"18\" height=18></svg:svg>",
        ),
        (
            "<svg data-a='>' width=\"1em\"></svg>",
            "<svg font-size=\"18\" data-a='>' width=\"18\"></svg>",
        ),
        // 同じ名前の属性は、値のある最初のものを読む。
        (
            "<svg width='1em' width='9em'></svg>",
            "<svg font-size=\"18\" width='18' width='9em'></svg>",
        ),
        // 実体参照を持つ値と、長さとして読めない値は、書き直さない。
        (
            "<svg width='1&#101;m' height='NaNem'></svg>",
            "<svg font-size=\"18\" width='1&#101;m' height='NaNem'></svg>",
        ),
        (
            "<svg width='1e3em' height='-1em'></svg>",
            "<svg font-size=\"18\" width='1e3em' height='-1em'></svg>",
        ),
    ] {
        assert_eq!(sized(markup), out, "{markup}");
    }
    let long = format!("<svg width='{}em'></svg>", "9".repeat(60));
    assert!(sized(&long).contains("em'>"), "{}", sized(&long));
    // 引用符の閉じていないタグでも、落ちない。
    let _ = sized("<svg width='1em></svg>");
    let _ = sized("<svg");
}

#[test]
fn a_written_svg_is_given_the_color_and_the_family_it_uses() {
    let markup = drawing(
        "viewBox='0 0 10 10'",
        "<rect fill='CurrentColor' width='1' height='1'/><text>a</text>",
    );
    // 組版が渡すのは、引用符の無い名前の並び。
    let names = ["A & B 2.0".to_string(), "Serif (JP)".to_string()];
    let out = rewritten(&markup, context(&names));
    assert!(
        out.contains("color=\"#123456\"")
            && out.contains("font-family=\"'A &amp; B 2.0', 'Serif (JP)'\""),
        "{out}"
    );
    assert!(
        !out.contains("font-weight") && !out.contains("letter-spacing"),
        "{out}"
    );
    // 使わない絵と、根に自分の指定がある絵には足さない。
    let plain = drawing("viewBox='0 0 10 10'", RECT);
    let out = rewritten(&plain, context(&names));
    assert!(
        !out.contains("color=") && !out.contains("font-family="),
        "{out}"
    );
    let own = drawing(
        "color='red' font-family='sans-serif' font-weight='100'",
        "<rect fill='currentColor'/><text>a</text>",
    );
    let out = rewritten(
        &own,
        super::SvgContext {
            weight: 700,
            ..context(&names)
        },
    );
    assert!(
        !out.contains("#123456") && !out.contains("Serif (JP)") && !out.contains("700"),
        "{out}"
    );
}

#[test]
fn a_written_svg_is_given_the_weight_the_slant_and_the_spacing_of_the_text() {
    let markup = drawing("viewBox='0 0 10 10'", "<text>a</text>");
    let cx = super::SvgContext {
        weight: 700,
        italic: true,
        letter_spacing: 1.5,
        ..context(&[])
    };
    let out = rewritten(&markup, cx);
    assert!(
        out.contains("font-weight=\"700\" font-style=\"italic\" letter-spacing=\"1.5\""),
        "{out}"
    );
    // 字の無い絵には書かない。
    let out = rewritten(&drawing("viewBox='0 0 10 10'", RECT), cx);
    assert!(
        !out.contains("font-weight") && !out.contains("letter-spacing"),
        "{out}"
    );
}

/// CSS が `svg` の要素に指定した性質は、根の属性より勝つ。
#[test]
fn a_style_sheet_rule_on_a_written_svg_wins_over_its_root_attribute() {
    let markup = drawing(
        "color='red' font-size='9' style='opacity:1'",
        "<rect fill='currentColor'/><text>a</text>",
    );
    let names = ["A".to_string()];
    let cx = super::SvgContext {
        declared: super::SVG_COLOR | super::SVG_FONT_SIZE | super::SVG_FAMILY,
        ..context(&names)
    };
    let out = rewritten(&markup, cx);
    assert!(
        out.contains("style='opacity:1;font-size:18px;color:#123456'")
            && out.contains("font-family=\"'A'\""),
        "{out}"
    );
}

#[test]
fn a_translucent_colour_of_a_written_svg_keeps_its_alpha() {
    let markup = drawing("viewBox='0 0 10 10'", "<rect fill='currentColor'/>");
    let cx = super::SvgContext {
        color: [255, 0, 0, 0],
        ..context(&[])
    };
    let out = rewritten(&markup, cx);
    assert!(out.contains("color=\"rgba(255,0,0,0)\""), "{out}");
}

#[test]
fn a_name_that_cannot_be_written_is_left_out_of_the_list() {
    let names = [
        "a'b".to_string(),
        "a\\b".to_string(),
        "a\u{1}b".to_string(),
        "x".repeat(257),
        "a\"b".to_string(),
        "a\tb".to_string(),
        "ok<".to_string(),
    ];
    assert_eq!(
        super::svg_family_list(&names, "'"),
        "'ok<'".replace('<', "&lt;")
    );
    let many: Vec<String> = (0..20).map(|i| format!("f{i}")).collect();
    let list = super::svg_family_list(&many, "'");
    assert_eq!(list.split(", ").count(), super::MAX_FAMILY_CANDIDATES + 1);
}

/// `style` の値が閉じていない文字列で終わるときは、後ろに足した宣言は値の中に入る（絵の側の読み方に
/// 任せる）。
#[test]
fn an_unclosed_string_in_the_root_style_is_left_as_it_stands() {
    let markup = drawing("style='font-size:10px;font-family:\"a'", RECT);
    assert!(
        sized(&markup).contains("style='font-size:10px;font-family:\"a;font-size:18px'"),
        "{}",
        sized(&markup)
    );
}

/// 章を組んだ 1 ページ目の、絵の左上の画素。
fn pixels(body: &str, css: &str, settings: &LayoutSettings) -> Vec<[u8; 4]> {
    let book = Inner {
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        css: css.to_string(),
        ..Default::default()
    }
    .into_test_book();
    let engine = Engine::builder().system_fonts(false).build();
    let mut session = engine.session(book).unwrap();
    let page = session.layout_chapter(0, settings).unwrap().pages.remove(0);
    page.items
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Image(i) => {
                let decoded = i.image().decode().unwrap();
                Some(decoded.pixels()[..4].try_into().unwrap())
            }
            _ => None,
        })
        .collect()
}

/// `currentColor` は、要素の字の色になる。背景と字の色を利用者が選んだときも同じで、色が違えば
/// 覚えた絵を使い回さない。
#[test]
fn current_color_of_a_written_svg_is_the_color_of_the_text() {
    let markup = drawing(
        "viewBox='0 0 1 1' width='10' height='10'",
        "<rect width='1' height='1' fill='currentColor'/>",
    );
    let body = format!("<p>x<span class='r'>{markup}</span>y</p>");
    let red = pixels(&body, ".r { color: #ff0000 }", &LayoutSettings::default());
    assert_eq!(red, [[255, 0, 0, 255]]);
    // 透けた色の中の `currentColor` は見えない。
    let none = pixels(
        &body,
        ".r { color: transparent }",
        &LayoutSettings::default(),
    );
    assert_eq!(none[0][3], 0);
    let dark = LayoutSettings {
        text_color: Some(crate::Color::rgba(0, 255, 0, 255)),
        background_color: Some(crate::Color::rgba(0, 0, 0, 255)),
        ..LayoutSettings::default()
    };
    assert_eq!(pixels(&body, "", &dark), [[0, 255, 0, 255]]);
    // 同じ章の同じ絵でも、色が違えば別の絵になる。
    let both = format!("<p><span class='r'>{markup}</span></p><p>{markup}</p>");
    assert_eq!(
        pixels(&both, ".r { color: #ff0000 }", &dark),
        [[255, 0, 0, 255], [0, 255, 0, 255]]
    );
}

const SERIF: &[u8] = include_bytes!("../../tests/fonts/HayateTestSerif.ttf");
/// `HayateTestSerif` と字の形の違う字体。
const CFF: &[u8] = include_bytes!("../../tests/fonts/HayateTestCff.otf");

/// 字体を入れて章を組み、最初の絵の画素を返す。総称の `serif` と `sans-serif` は、アプリが
/// `HayateTestCff` を選んでいる。
fn drawn(svg_attrs: &str, css: &str, settings: LayoutSettings) -> Vec<u8> {
    let markup = drawing(
        &format!("viewBox='0 0 40 20' width='40' height='20' {svg_attrs}"),
        "<text x='2' y='16'>AB</text>",
    );
    let book = Inner {
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: format!("<html><body><p class='p'>x{markup}y</p></body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        css: css.to_string(),
        ..Default::default()
    }
    .into_test_book();
    let mut engine = Engine::builder().system_fonts(false).build();
    engine.load_user_font_bytes(SERIF).unwrap();
    engine.load_user_font_bytes(CFF).unwrap();
    let chosen = vec!["HayateTestCff".to_string()];
    let settings = LayoutSettings {
        generic_families: [
            (crate::GenericFamily::Serif, chosen.clone()),
            (crate::GenericFamily::SansSerif, chosen),
        ]
        .into(),
        ..settings
    };
    let mut session = engine.session(book).unwrap();
    let page = session
        .layout_chapter(0, &settings)
        .unwrap()
        .pages
        .remove(0);
    page.items
        .iter()
        .find_map(|item| match item {
            DisplayItem::Image(i) => Some(i.image().decode().unwrap().pixels().to_vec()),
            _ => None,
        })
        .unwrap()
}

fn serif_body() -> LayoutSettings {
    LayoutSettings {
        font_family: "HayateTestSerif".into(),
        ..LayoutSettings::default()
    }
}

/// 要素の `serif` は、和文の本では本文の家族になる。絵の字も同じ家族で描き、アプリが選んだ総称の
/// `serif` には移らない。
#[test]
fn the_text_of_a_written_svg_is_drawn_with_the_family_of_the_text_around_it() {
    let written = |family: &str| drawn(&format!("font-family='{family}'"), "", serif_body());
    let (body, app) = (written("HayateTestSerif"), written("HayateTestCff"));
    assert!(body != app);
    for css in [
        ".p { font-family: serif }",
        ".p { font-family: Nosuch, serif }",
        "",
    ] {
        assert!(drawn("", css, serif_body()) == body, "{css}");
    }
    assert!(drawn("", ".p { font-family: sans-serif }", serif_body()) == app);
    // 欧文の字体を選んでいれば、本文の欧文と同じく、その字体。
    let latin = LayoutSettings {
        latin_font_family: Some("HayateTestCff".into()),
        ..serif_body()
    };
    assert!(drawn("", ".p { font-family: serif }", latin) == app);
}

/// 字間も、周りの字と同じ。
#[test]
fn the_text_of_a_written_svg_takes_the_spacing_of_the_text_around_it() {
    // CSS の `px` は、本の字と同じく字の大きさの設定に合わせて伸びる（この設定では 4px が 5.25）。
    let spaced = drawn("", ".p { letter-spacing: 4px }", serif_body());
    assert!(spaced == drawn("letter-spacing='5.25'", "", serif_body()));
    assert!(spaced != drawn("", "", serif_body()));
    // 根の属性より、`svg` に指定した CSS が勝つ。
    let css = "svg { letter-spacing: 4px }";
    assert!(spaced == drawn("letter-spacing='9'", css, serif_body()));
}

/// 本の字体を指定した字の中の絵は、本の字体で描く。
#[test]
fn the_text_of_a_written_svg_is_drawn_with_the_font_of_the_book() {
    let css = "@font-face { font-family: Emb; src: url(f.ttf) } .p { font-family: Emb }";
    let markup = drawing(
        "viewBox='0 0 40 20' width='40' height='20'",
        "<text x='2' y='16'>AB</text>",
    );
    let drawn = |css: &str| {
        let mut book = Inner {
            chapters: vec![ChapterPart {
                href: "c.xhtml".into(),
                xhtml: format!("<html><body><p class='p'>x{markup}y</p></body></html>").into(),
                linear: true,
                ..Default::default()
            }],
            css_files: vec![("style.css".to_string(), css.to_string())],
            css: css.to_string(),
            ..Default::default()
        }
        .into_test_book();
        book.fonts
            .insert("f.ttf".to_string(), std::sync::Arc::new(CFF.to_vec()));
        let mut engine = Engine::builder().system_fonts(false).build();
        engine.load_user_font_bytes(SERIF).unwrap();
        let mut session = engine.session(book).unwrap();
        let page = session
            .layout_chapter(0, &serif_body())
            .unwrap()
            .pages
            .remove(0);
        page.items
            .iter()
            .find_map(|item| match item {
                DisplayItem::Image(i) => Some(i.image().decode().unwrap().pixels().to_vec()),
                _ => None,
            })
            .unwrap()
    };
    // 本文と同じく、本の字体で描く。
    let body = drawn("");
    let book = drawn(css);
    assert!(book != body);
}

/// 入っていない名前や本の字体の名前を絵ごとに変えても、字体の一覧は作り直さない。
#[test]
fn a_name_that_is_not_installed_does_not_rebuild_the_font_list() {
    let builds = |names: usize| {
        let body: String = (0..names)
            .map(|i| {
                let markup = drawing(
                    "viewBox='0 0 40 20' width='40' height='20'",
                    &format!("<text x='2' y='16' font-family='Nosuch{i}'>A</text>"),
                );
                format!("<p>x{markup}y</p>")
            })
            .collect();
        let before = super::svg::BUILDS.with(std::cell::Cell::get);
        pixels(&body, "", &LayoutSettings::default());
        super::svg::BUILDS.with(std::cell::Cell::get) - before
    };
    assert_eq!(builds(1), 1);
    assert_eq!(builds(20), 1);
}

/// システムの字体があっても、本の字体を指定した字の中の絵は本の字体で描く。
#[test]
fn the_font_of_the_book_is_used_with_system_fonts_too() {
    let css = "@font-face { font-family: Emb; src: url(f.ttf) } .p { font-family: Emb }";
    let markup = drawing(
        "viewBox='0 0 40 20' width='40' height='20'",
        "<text x='2' y='16'>AB</text>",
    );
    let drawn = |css: &str| {
        let mut book = Inner {
            chapters: vec![ChapterPart {
                href: "c.xhtml".into(),
                xhtml: format!("<html><body><p class='p'>x{markup}y</p></body></html>").into(),
                linear: true,
                ..Default::default()
            }],
            css_files: vec![("style.css".to_string(), css.to_string())],
            css: css.to_string(),
            ..Default::default()
        }
        .into_test_book();
        book.fonts
            .insert("f.ttf".to_string(), std::sync::Arc::new(CFF.to_vec()));
        let mut engine = Engine::builder().build();
        engine.load_user_font_bytes(SERIF).unwrap();
        let mut session = engine.session(book).unwrap();
        let page = session
            .layout_chapter(0, &serif_body())
            .unwrap()
            .pages
            .remove(0);
        page.items
            .iter()
            .find_map(|item| match item {
                DisplayItem::Image(i) => Some(i.image().decode().unwrap().pixels().to_vec()),
                _ => None,
            })
            .unwrap()
    };
    assert!(drawn(css) != drawn(""));
}

/// 欧文の字体を選んだ明朝の本で、欧文の字体に無い字は、一覧の先の面でなく本文の家族で描く。
#[test]
fn a_letter_missing_from_the_latin_family_is_drawn_with_the_family_of_the_body() {
    let drawn = |attrs: &str| {
        let markup = drawing(
            &format!("viewBox='0 0 60 20' width='60' height='20' {attrs}"),
            "<text x='2' y='16'>AB吾</text>",
        );
        let book = Inner {
            chapters: vec![ChapterPart {
                href: "c.xhtml".into(),
                xhtml: format!("<html><body><p>x{markup}y</p></body></html>").into(),
                linear: true,
                ..Default::default()
            }],
            ..Default::default()
        }
        .into_test_book();
        let mut engine = Engine::builder().system_fonts(false).build();
        engine.load_user_font_bytes(CFF).unwrap();
        engine.load_user_font_bytes(SERIF).unwrap();
        engine
            .load_user_font_bytes(include_bytes!("../../tests/fonts/HayateTestLigatures.ttf"))
            .unwrap();
        let settings = LayoutSettings {
            latin_font_family: Some("HayateTestLigatures".into()),
            ..serif_body()
        };
        let mut session = engine.session(book).unwrap();
        let page = session
            .layout_chapter(0, &settings)
            .unwrap()
            .pages
            .remove(0);
        page.items
            .iter()
            .find_map(|item| match item {
                DisplayItem::Image(i) => Some(i.image().decode().unwrap().to_rgba().to_vec()),
                _ => None,
            })
            .unwrap()
    };
    let written = |family: &str| drawn(&format!("font-family='HayateTestLigatures, {family}'"));
    let (body, other) = (written("HayateTestSerif"), written("HayateTestCff"));
    assert!(body != other);
    assert!(drawn("") == body);
}

/// 合成の字体の一覧で章を組み、絵ごとの見分ける値と字面を返す。
#[cfg(feature = "svg")]
fn drawn_with_faces(body: &str, font_family: &str) -> Vec<(crate::display::ImageId, String)> {
    let book = Inner {
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        ..Default::default()
    }
    .into_test_book();
    let mut fs = super::book_language_tests::font_system(crate::font_order::Os::Unix, "ja");
    let settings = LayoutSettings {
        font_family: font_family.to_string(),
        ..LayoutSettings::default()
    };
    let outcome = super::layout_chapter(&mut fs, &book, 0, &settings, &[]);
    outcome
        .pages
        .iter()
        .flat_map(|page| &page.items)
        .filter_map(|item| match item {
            DisplayItem::Image(i) => {
                let source = i.image().svg_source().unwrap();
                Some((
                    i.image().id(),
                    String::from_utf8_lossy(&source).into_owned(),
                ))
            }
            _ => None,
        })
        .collect()
}

#[cfg(feature = "svg")]
fn lettered(text: &str) -> String {
    drawing(
        "viewBox='0 0 40 20' width='40' height='20'",
        &format!("<text x='2' y='16' font-size='16'>{text}</text>"),
    )
}

/// 漢字の家族は要素の言語で変わるので、字面の同じ絵でも、言語が違えば覚えた絵を使い回さない。
#[cfg(feature = "svg")]
#[test]
fn a_drawing_in_another_language_is_not_taken_from_the_first_one() {
    let markup = lettered("漢");
    let body = format!("<p>{markup}</p><p lang='zh-CN'>{markup}</p><p>{markup}</p>");
    // 本文の家族が漢字を持たないので、漢字の家族は地域で決まる。
    let drawn = drawn_with_faces(&body, "Noto Sans Arabic");
    assert_eq!(drawn.len(), 3);
    assert!(drawn[0].0 != drawn[1].0);
    assert!(drawn[0].0 == drawn[2].0);
}

/// 漢字のほかの字も、本文がその字を引く家族を字面に書く。
#[cfg(feature = "svg")]
#[test]
fn a_drawing_names_the_families_of_the_scripts_it_has() {
    for (text, family) in [
        ("\u{627}", "Noto Sans Arabic"),
        ("&#x5d0;", "Noto Sans Hebrew"),
        ("\u{1f600}", "Emoji"),
    ] {
        let body = format!("<p>{}</p>", lettered(text));
        let drawn = drawn_with_faces(&body, "");
        assert_eq!(drawn.len(), 1, "{text}");
        assert!(drawn[0].1.contains(family), "{}", drawn[0].1);
    }
    // 漢字の家族にあるかなは、別の家族を足さない。
    let families = |text: &str| {
        let body = format!("<p>{}</p>", lettered(text));
        let source = drawn_with_faces(&body, "").remove(0).1;
        source.split('>').next().unwrap().to_string()
    };
    assert_eq!(families("漢"), families("漢あ"));
    // 欧文の字と引用符だけの絵は、漢字の家族を足さず、写す面も増えない。
    assert_eq!(families("A"), families("é “x” — ©"));
}

#[test]
fn one_letter_of_each_script_is_picked_from_a_drawing() {
    let picked = |text: &str| -> String {
        super::svg_probes(text)
            .iter()
            .filter(|&&c| c != '\0')
            .collect()
    };
    // 欧文と漢字は拾わない。かなはまとめて 1 つ、絵文字と記号は別々。
    assert_eq!(picked("abc é 漢字 あア"), "あ");
    // 拡張の区画の字も、書記体系の決まった字で家族を引く。
    assert_eq!(picked("ἀ Ѣ"), "αб");
    assert_eq!(picked("БВ αβ ไท 한글 😀😁 ★☆ «»"), "бαก한😀★");
    // 数には上限がある。
    assert_eq!(picked("БαไהاހԱაअআ").chars().count(), super::MAX_SVG_SCRIPTS);
    // 数値の参照の字も拾う。名前の参照は、5 つのほかは絵を解く側が読めないので、数に入れない。
    let uses = super::SvgUses::of("<svg><text>&#1041;</text></svg>");
    assert!(uses.wide && !uses.cjk && uses.probes[0] == 'б');
    assert!(!super::SvgUses::of("<svg><text>&eacute;</text></svg>").wide);
    // 拾うのは描く字だけ。
    let uses = super::SvgUses::of(
        "<svg id='Б' aria-label='א'><style>/* α */</style><!-- ก -->\
         <title>ا</title><text x='>'>ア<tspan>.</tspan></text><text/>한</svg>",
    );
    assert!(uses.cjk);
    assert_eq!(uses.probes[..2], ['あ', '\0']);
}

#[test]
fn elements_that_are_not_drawn_are_passed_over_once() {
    for markup in [
        format!("<svg>{}</svg>", "<desc>".repeat(2_000)),
        format!(
            "<svg>{}{}</svg>",
            "<title><g>".repeat(2_000),
            "</g></title>".repeat(2_000)
        ),
    ] {
        super::SVG_SCANNED.set(0);
        super::svg_drawn_text(&markup);
        let scanned = super::SVG_SCANNED.get();
        assert!(scanned <= markup.len(), "{scanned} > {}", markup.len());
    }
}
