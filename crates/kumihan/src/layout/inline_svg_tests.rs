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
            ),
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
            xhtml: format!("<html><body>{body}</body></html>"),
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
                xhtml: format!("<html><body><p>x{markup}y</p></body></html>"),
                linear: true,
                ..Default::default()
            }],
            ..Default::default()
        }
        .into_test_book();
        assert_eq!(
            crate::contents::book_images(&book)[0].alt,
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

fn context() -> super::SvgContext<'static> {
    super::SvgContext {
        font: 18.0,
        resolve: &CONTEXT,
    }
}

fn sized(markup: &str) -> String {
    super::sized_svg(markup, context()).into_owned()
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
