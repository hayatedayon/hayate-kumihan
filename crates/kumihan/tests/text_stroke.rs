//! `-webkit-text-stroke`, `-webkit-text-fill-color` and `paint-order`.

#![cfg(feature = "epub")]

mod items;
use items::{flat, Flat};
mod common;

use common::{epub_bytes, xhtml, EpubItem};
use hayate_kumihan::formats::Format;
use hayate_kumihan::{
    Color, Engine, Glyph, LayoutSettings, OpenOptions, Page, StrokeOrder, TextStroke, WritingMode,
};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);

const BLACK: Color = Color::rgb(0, 0, 0);
const RED: Color = Color::rgb(255, 0, 0);
const BLUE: Color = Color::rgb(0, 0, 255);
const WHITE: Color = Color::rgb(255, 255, 255);

fn engine() -> (Engine, String) {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    (engine, font.families[0].clone())
}

fn settings(family: &str) -> LayoutSettings {
    let mut settings = LayoutSettings::default();
    settings.font_family = family.to_string();
    settings.font_size = 20.0;
    settings.page_width = 400.0;
    settings.page_height = 600.0;
    settings.margin = Some(40.0);
    settings.writing_mode = Some(WritingMode::Horizontal);
    settings
}

fn page_in(engine: &Engine, css: &str, body: &str, settings: &LayoutSettings) -> Page {
    let chapter = xhtml(&format!("<style>{css}</style>"), body);
    let epub = epub_bytes(
        "t",
        &[EpubItem {
            id: "c1",
            href: "c1.xhtml",
            media: "application/xhtml+xml",
        }],
        &["c1"],
        &[("c1.xhtml", chapter.into_bytes())],
    );
    let book = OpenOptions::default()
        .open_bytes(&epub, Format::Epub)
        .unwrap();
    let mut pages = engine
        .session(book)
        .unwrap()
        .layout(settings)
        .unwrap()
        .pages;
    pages.swap_remove(0)
}

fn page(css: &str, body: &str) -> Page {
    let (engine, family) = engine();
    page_in(&engine, css, body, &settings(&family))
}

fn glyphs(page: &Page) -> Vec<Glyph<'_>> {
    flat(page)
        .into_iter()
        .filter_map(|item| match item {
            Flat::Glyph(glyph) => Some(glyph),
            _ => None,
        })
        .collect()
}

/// The stroke of the first glyph of `<p>あ</p>` styled by `declarations`.
fn stroke_of(declarations: &str) -> Option<TextStroke> {
    let page = page("", &format!(r#"<p style="{declarations}">あ</p>"#));
    let stroke = glyphs(&page)[0].effects().stroke;
    stroke
}

fn line(width: f32, color: Color) -> Option<TextStroke> {
    Some(TextStroke::new(width, color))
}

#[test]
fn the_shorthand_and_the_longhands_give_a_stroke() {
    assert_eq!(stroke_of("-webkit-text-stroke: 2px red"), line(2.0, RED));
    assert_eq!(stroke_of("-webkit-text-stroke: red 2px"), line(2.0, RED));
    assert_eq!(
        stroke_of("-webkit-text-stroke-width: 2px; -webkit-text-stroke-color: red"),
        line(2.0, RED)
    );
    // The side left out is the initial value.
    assert_eq!(
        stroke_of("color: blue; -webkit-text-stroke: 2px"),
        line(2.0, BLUE)
    );
    assert_eq!(
        stroke_of("-webkit-text-stroke: 2px; -webkit-text-stroke: red"),
        None
    );
    assert_eq!(stroke_of("-webkit-text-stroke: thin red"), line(1.0, RED));
    assert_eq!(stroke_of("-webkit-text-stroke: medium red"), line(3.0, RED));
    assert_eq!(stroke_of("-webkit-text-stroke: thick red"), line(5.0, RED));
}

#[test]
fn a_value_that_cannot_be_read_leaves_the_one_before() {
    for bad in ["-2px red", "10% red", "2px red blue", "2px 3px", "red red"] {
        let css = format!("-webkit-text-stroke: 1px red; -webkit-text-stroke: {bad}");
        assert_eq!(stroke_of(&css), line(1.0, RED), "{bad}");
    }
}

#[test]
fn a_width_in_em_is_computed_on_the_element_and_inherited_as_pixels() {
    let page = page(
        "",
        r#"<p style="-webkit-text-stroke: 0.1em red">あ<span style="font-size:10px">あ</span></p>"#,
    );
    let found: Vec<_> = glyphs(&page).iter().map(|g| g.effects().stroke).collect();
    assert_eq!(found, [line(2.0, RED), line(2.0, RED)]);
}

#[test]
fn the_current_colour_is_that_of_each_element() {
    let page = page(
        "",
        r#"<p style="-webkit-text-stroke: 1px">あ<span style="color:blue">あ</span></p>"#,
    );
    let found: Vec<_> = glyphs(&page).iter().map(|g| g.effects().stroke).collect();
    assert_eq!(found, [line(1.0, BLACK), line(1.0, BLUE)]);
}

#[test]
fn the_fill_colour_colours_the_glyph_and_not_its_underline() {
    let page = page(
        "",
        r#"<p style="color:blue;-webkit-text-fill-color:red;text-decoration:underline">あ</p>"#,
    );
    assert_eq!(glyphs(&page)[0].color(), RED);
    let underline: Vec<Color> = flat(&page)
        .into_iter()
        .filter_map(|item| match item {
            Flat::Rect(rect) => Some(rect.color()),
            _ => None,
        })
        .collect();
    assert_eq!(underline, [BLUE]);
}

#[test]
fn paint_order_puts_the_stroke_under_the_fill() {
    let below = |order: &str| {
        stroke_of(&format!(
            "-webkit-text-stroke: 1px red; paint-order: {order}"
        ))
        .unwrap()
        .order
            == StrokeOrder::BelowFill
    };
    for order in ["stroke", "stroke fill", "stroke markers", "markers stroke"] {
        assert!(below(order), "{order}");
    }
    for order in [
        "normal",
        "fill",
        "fill stroke",
        "fill markers",
        "markers",
        "stroke stroke",
    ] {
        assert!(!below(order), "{order}");
    }
}

#[test]
fn inherit_and_unset_take_the_values_of_the_parent() {
    let css = "div { -webkit-text-stroke: 1px red } p { -webkit-text-stroke: 3px blue }";
    for keyword in ["inherit", "unset"] {
        let page = page(
            css,
            &format!(r#"<div><p style="-webkit-text-stroke: {keyword}">あ</p></div>"#),
        );
        assert_eq!(
            glyphs(&page)[0].effects().stroke,
            line(1.0, RED),
            "{keyword}"
        );
    }
}

#[test]
fn text_without_a_line_has_no_effects() {
    for declarations in [
        "",
        "-webkit-text-stroke: 0 red",
        "-webkit-text-stroke: 1px transparent",
    ] {
        let page = page("", &format!(r#"<p style="{declarations}">あ</p>"#));
        assert!(glyphs(&page)[0].effects().is_empty(), "{declarations}");
    }
}

#[test]
fn a_clear_fill_keeps_the_line() {
    let page = page(
        "",
        r#"<p style="color:transparent;-webkit-text-stroke:1px red">あ</p>"#,
    );
    let glyph = glyphs(&page)[0];
    assert_eq!(glyph.color().a, 0);
    assert_eq!(glyph.effects().stroke, line(1.0, RED));
}

#[test]
fn a_line_is_not_wider_than_the_font_size() {
    assert_eq!(stroke_of("-webkit-text-stroke: 500px red"), line(20.0, RED));
}

#[test]
fn hidden_text_and_opacity() {
    assert_eq!(
        stroke_of("visibility:hidden;-webkit-text-stroke:1px red"),
        None
    );
    let stroke = stroke_of("opacity:0.5;-webkit-text-stroke:1px red").unwrap();
    assert_eq!(stroke.color.a, 127);
}

#[test]
fn a_line_on_a_part_of_a_word_does_not_move_the_glyphs() {
    let places = |body: &str| {
        let page = page("", body);
        let found: Vec<(f32, u16)> = glyphs(&page)
            .iter()
            .map(|g| (g.cell().x, g.glyph_id()))
            .collect();
        found
    };
    assert_eq!(
        places(r#"<p>AV<span style="color:red">AT</span>AR</p>"#),
        places(r#"<p>AV<span style="-webkit-text-stroke:2px red">AT</span>AR</p>"#)
    );
}

#[test]
fn a_theme_that_overrides_colours_drops_the_line() {
    let (engine, family) = engine();
    let mut settings = settings(&family);
    settings.text_color = Some(WHITE);
    settings.override_css_color = true;
    let page = page_in(
        &engine,
        "",
        r#"<p style="-webkit-text-fill-color:red;-webkit-text-stroke:1px blue">あ</p>"#,
        &settings,
    );
    let glyph = glyphs(&page)[0];
    assert_eq!(glyph.color(), WHITE);
    assert!(glyph.effects().stroke.is_none());
}

#[test]
fn background_clip_text_does_not_hide_the_text() {
    let glyph_color = |declarations: &str| {
        let page = page(
            "",
            &format!(r#"<div style="color:blue"><p style="{declarations}">あ</p></div>"#),
        );
        glyphs(&page)[0].color()
    };
    let fill = "color:red;-webkit-text-fill-color:transparent";
    assert_eq!(glyph_color(fill).a, 0);
    assert_eq!(
        glyph_color(&format!("{fill};-webkit-background-clip:text")),
        RED
    );
    assert_eq!(glyph_color("color:transparent;background-clip:text"), BLUE);
    assert_eq!(
        glyph_color("color:transparent;-webkit-background-clip:text"),
        BLUE
    );
    // The later of the two names wins.
    assert_eq!(
        glyph_color("color:transparent;-webkit-background-clip:text;background-clip:border-box").a,
        0
    );
}

#[test]
fn first_line_keeps_the_fill_and_recolours_a_current_colour_line() {
    let css = "p::first-line { color: blue }";
    let first = |declarations: &str| {
        let page = page(css, &format!(r#"<p style="{declarations}">あ</p>"#));
        let glyph = glyphs(&page)[0];
        (glyph.color(), glyph.effects().stroke)
    };
    assert_eq!(
        first("-webkit-text-fill-color:red;-webkit-text-stroke:1px"),
        (RED, line(1.0, BLUE))
    );
    assert_eq!(first("-webkit-text-stroke:1px red"), (BLUE, line(1.0, RED)));
}

#[test]
fn first_line_can_give_the_line_itself() {
    let page = page(
        "p::first-line { -webkit-text-stroke: 1px red }",
        "<p>あ<br/>あ</p>",
    );
    let found: Vec<_> = glyphs(&page).iter().map(|g| g.effects().stroke).collect();
    assert_eq!(found, [line(1.0, RED), None]);
}

#[test]
fn an_emphasis_mark_has_the_text_colour_and_the_line() {
    let page = page(
        "",
        r#"<p style="color:blue;-webkit-text-fill-color:red;-webkit-text-stroke:1px;text-emphasis:filled dot">あ</p>"#,
    );
    let found: Vec<_> = glyphs(&page)
        .iter()
        .map(|g| (g.color(), g.effects().stroke))
        .collect();
    assert_eq!(found.len(), 2);
    assert!(found.contains(&(RED, line(1.0, BLUE))), "{found:?}");
    assert!(found.contains(&(BLUE, line(1.0, BLUE))), "{found:?}");
}

#[test]
fn the_paint_bounds_reach_past_the_line() {
    let bounds = |declarations: &str| {
        let page = page("", &format!(r#"<p style="{declarations}">あ</p>"#));
        flat(&page)[0].paint_bounds()
    };
    let (plain, lined) = (bounds(""), bounds("-webkit-text-stroke:8px red"));
    assert!(
        (plain.x - lined.x - 4.0).abs() < 0.01,
        "{plain:?} {lined:?}"
    );
    assert!((lined.width - plain.width - 8.0).abs() < 0.01);
}

#[test]
fn the_line_image_reaches_past_the_fill_image() {
    let (engine, family) = engine();
    let page = page_in(
        &engine,
        "",
        r#"<p>あ<span style="-webkit-text-stroke:6px red">あ</span></p>"#,
        &settings(&family),
    );
    let found = glyphs(&page);
    let fonts = engine.fonts();
    assert!(fonts.glyph_stroke_image(found[0], 1.0).unwrap().is_none());
    for scale in [1.0, 2.0] {
        let fill = fonts.glyph_image(found[1], scale).unwrap().unwrap();
        let line = fonts.glyph_stroke_image(found[1], scale).unwrap().unwrap();
        assert!(
            line.left < fill.left && line.top > fill.top,
            "{} {} / {} {}",
            line.left,
            line.top,
            fill.left,
            fill.top
        );
        assert!(line.width > fill.width && line.height > fill.height);
    }
    // Thinner than 1/16 of a device pixel.
    let thin = page_in(
        &engine,
        "",
        r#"<p><span style="-webkit-text-stroke:0.01px red">あ</span></p>"#,
        &settings(&family),
    );
    let thin = glyphs(&thin)[0];
    assert!(thin.effects().stroke.is_some());
    assert!(fonts.glyph_stroke_image(thin, 1.0).unwrap().is_none());
}

#[test]
fn supports_knows_the_properties() {
    let css = "@supports (-webkit-text-stroke: 1px red) and (paint-order: stroke) { p { -webkit-text-stroke: 1px red } }";
    let page = page(css, "<p>あ</p>");
    assert_eq!(glyphs(&page)[0].effects().stroke, line(1.0, RED));
}

#[test]
fn a_fill_colour_alone_leaves_the_effects_empty() {
    let page = page("", r#"<p style="-webkit-text-fill-color:red">あ</p>"#);
    assert!(glyphs(&page)[0].effects().is_empty());
}

#[test]
fn the_first_line_does_not_show_what_is_hidden_or_clear() {
    let css =
        "p::first-line { -webkit-text-stroke: 1px red; -webkit-text-fill-color: red; color: blue }";
    let page = page(
        css,
        r#"<p>あ<span style="visibility:hidden">い</span><span style="opacity:.5">う</span></p>"#,
    );
    let found: Vec<_> = glyphs(&page)
        .iter()
        .map(|g| (g.color().a, g.effects().stroke.map(|stroke| stroke.color.a)))
        .collect();
    assert_eq!(found, [(255, Some(255)), (0, None), (127, Some(127))]);
}

#[test]
fn the_first_line_leaves_the_own_line_and_fill_of_a_span() {
    let css = "p::first-line { -webkit-text-stroke: 1px red; -webkit-text-fill-color: red }";
    let page = page(
        css,
        r#"<p>あ<span style="-webkit-text-stroke:2px blue;-webkit-text-fill-color:blue">い</span></p>"#,
    );
    let found: Vec<_> = glyphs(&page)
        .iter()
        .map(|g| (g.color(), g.effects().stroke))
        .collect();
    assert_eq!(found, [(RED, line(1.0, RED)), (BLUE, line(2.0, BLUE))]);
}
