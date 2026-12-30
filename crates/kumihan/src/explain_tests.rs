//! `BookSession::explain_style`。

use crate::book::{Book, BookParts, ChapterPart};
use crate::display::Item;
use crate::location::{BookPosition, CharOffset};
use crate::{
    Engine, ErrorKind, ExplainOptions, IgnoredReason, LayoutSettings, PropertyTrace, StyleOrigin,
};

fn engine() -> Engine {
    Engine::builder().system_fonts(false).build()
}

fn book(css: &str, body: &str) -> Book {
    BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        css: css.to_string(),
        ..Default::default()
    }
    .into_book()
}

fn at(offset: usize) -> BookPosition {
    BookPosition::new(0, CharOffset::new(offset))
}

fn explain(book: Book, offset: usize, settings: &LayoutSettings) -> Vec<PropertyTrace> {
    engine()
        .session(book)
        .unwrap()
        .explain_style(at(offset), settings, &ExplainOptions::new())
        .unwrap()
        .properties()
        .to_vec()
}

fn property<'a>(properties: &'a [PropertyTrace], name: &str) -> &'a PropertyTrace {
    properties
        .iter()
        .find(|p| p.name() == name)
        .unwrap_or_else(|| panic!("{name} in {properties:?}"))
}

const CSS: &str = "body { color: #222222 } p { color: red; margin: 1em 0; font-size: 2em } \
                   p.note { color: blue } p { color: nonsense; text-indent: inherit }";

#[test]
fn the_winner_and_the_losers_of_each_property() {
    let properties = explain(
        book(CSS, r#"<p class="note" style="color: #008000">abc</p>"#),
        1,
        &LayoutSettings::default(),
    );
    let color = property(&properties, "color");
    let winner = color.winner().unwrap();
    assert_eq!(winner.origin(), StyleOrigin::Inline);
    assert_eq!(winner.value(), "#008000");
    assert_eq!(color.computed(), Some("#008000ff"));
    let losers: Vec<_> = color
        .overridden()
        .iter()
        .map(|d| (d.value(), d.ignored()))
        .collect();
    assert_eq!(
        losers,
        [
            ("blue", None),
            ("nonsense", Some(IgnoredReason::InvalidValue)),
            ("red", None),
        ]
    );
    assert_eq!(color.inherited_from(), None);
    let margin = property(&properties, "margin-top");
    assert_eq!(margin.winner().unwrap().written_name(), "margin");
    assert_eq!(margin.winner().unwrap().origin(), StyleOrigin::Book);
}

#[test]
fn an_inherited_property_names_the_element_that_declared_it() {
    let book = book(CSS, "<p>ab<span>cd</span></p>");
    let explanation = engine()
        .session(book)
        .unwrap()
        .explain_style(
            at(2),
            &LayoutSettings::default(),
            &ExplainOptions::new()
                .property("color")
                .property("margin-top")
                .property("font-size"),
        )
        .unwrap();
    let tags: Vec<_> = explanation.element_path().iter().map(|s| s.tag()).collect();
    assert_eq!(tags, ["html", "body", "p", "span"]);
    let properties = explanation.properties();
    assert_eq!(properties.len(), 3);
    assert_eq!(property(properties, "color").inherited_from(), Some(2));
    assert_eq!(
        property(properties, "color").winner().unwrap().value(),
        "red"
    );
    // 余白は継がないので、段落の宣言は出さない。
    let margin = property(properties, "margin-top");
    assert!(margin.winner().is_none());
    assert_eq!(margin.inherited_from(), None);
    assert_eq!(margin.computed(), Some("0px"));
    assert_eq!(property(properties, "font-size").inherited_from(), Some(2));
}

#[test]
fn the_computed_colour_and_size_are_those_of_the_glyphs() {
    let css = "body { color: #111111 } h1 { font-size: 2em; color: maroon } \
               span.a { color: teal; font-size: 0.5em } em { color: inherit }";
    let body = r#"<h1>ab<span class="a">cd<em>ef</em></span></h1><p>gh<span style="color:navy">ij</span></p>"#;
    let settings = LayoutSettings::default();
    let laid = engine()
        .session(book(css, body))
        .unwrap()
        .layout(&settings)
        .unwrap();
    let mut seen = 0;
    for page in &laid.pages {
        for item in page.items() {
            let Item::Glyphs(run) = item else { continue };
            for glyph in run.glyphs() {
                let explanation = engine()
                    .session(book(css, body))
                    .unwrap()
                    .explain_style(
                        at(glyph.text_range().start().get()),
                        &settings,
                        &ExplainOptions::new()
                            .property("color")
                            .property("font-size"),
                    )
                    .unwrap();
                let properties = explanation.properties();
                let colour = glyph.color();
                assert_eq!(
                    property(properties, "color").computed().unwrap(),
                    format!(
                        "#{:02x}{:02x}{:02x}{:02x}",
                        colour.r, colour.g, colour.b, colour.a
                    )
                );
                assert_eq!(
                    property(properties, "font-size").computed().unwrap(),
                    format!("{}px", glyph.font_size())
                );
                seen += 1;
            }
        }
    }
    assert_eq!(seen, 10);
}

#[test]
fn user_css_and_attributes_have_their_own_origins() {
    let settings = LayoutSettings {
        user_css: Some("p { color: red !important }".to_string().into()),
        ..LayoutSettings::default()
    };
    let properties = explain(
        book("p { color: blue !important }", "<p>abc</p>"),
        0,
        &settings,
    );
    let winner = property(&properties, "color").winner().unwrap();
    assert_eq!(winner.origin(), StyleOrigin::UserCss);
    assert!(winner.is_important());
    let heading = explain(book("", "<h1>abc</h1>"), 0, &LayoutSettings::default());
    let size = property(&heading, "font-size").winner().unwrap();
    assert_eq!(size.origin(), StyleOrigin::UserAgent);
}

#[test]
fn the_selector_layer_and_conditions_of_a_declaration() {
    let css =
        "/* a\nb */ @layer base { @media (min-width: 1px) { div { & p.x, p#y { color: red } } } }";
    let body = r#"<div><p class="x">abc</p></div>"#;
    let settings = LayoutSettings {
        user_css: Some("body, p { text-indent: 1em }".to_string().into()),
        ..LayoutSettings::default()
    };
    let properties = explain(book(css, body), 0, &settings);
    let color = property(&properties, "color").winner().unwrap();
    assert_eq!(color.selector(), Some("div p.x"));
    assert_eq!(color.layer(), Some("base"));
    assert_eq!(color.conditions(), ["@media (min-width: 1px)"]);
    // 本全体の CSS は、どのシートかが分からない。
    assert_eq!((color.href(), color.line()), (None, None));
    let indent = property(&properties, "text-indent").winner().unwrap();
    assert_eq!(indent.selector(), Some("p"));
    assert_eq!(indent.origin(), StyleOrigin::UserCss);
    assert_eq!((indent.href(), indent.line()), (None, Some(1)));
    let ua = explain(book("", "<h1>abc</h1>"), 0, &LayoutSettings::default());
    let size = property(&ua, "font-size").winner().unwrap();
    assert_eq!(size.selector(), Some("h1"));
}

#[test]
fn a_rule_of_a_chapter_sheet_names_its_file_and_line() {
    let xhtml = r#"<html><head><link rel="stylesheet" href="s.css"/><style>
/* a
   comment */ h1 { color: red }
</style></head><body><h1>a</h1><p class="b">cd</p><p><em>e</em></p></body></html>"#;
    let sheets = [
        (
            "OEBPS/s.css",
            "@import \"t.css\" screen;\n\n/* c */\np {\n  color: blue;\n  & em { color: teal }\n}\n",
        ),
        ("OEBPS/t.css", "\n.b { font-weight: bold }"),
    ];
    let mut css_files: Vec<(String, String)> = sheets
        .iter()
        .map(|&(href, css)| (href.to_string(), css.to_string()))
        .collect();
    let chapters = vec![ChapterPart {
        href: "OEBPS/c.xhtml".to_string(),
        xhtml: xhtml.to_string().into(),
        linear: true,
        ..Default::default()
    }];
    let prepared = crate::book::prepare::chapter_css(
        &chapters,
        &mut css_files,
        &mut crate::chapter_fonts::DataFonts::new(0, usize::MAX),
        &mut Default::default(),
        &mut |_| crate::book::prepare::SheetRead::Missing,
        false,
    )
    .unwrap();
    let book = BookParts {
        chapters,
        css_files,
        chapter_css: prepared.chapter_css,
        ..Default::default()
    }
    .into_book();
    let place = |offset, name| {
        let properties = explain(book.clone(), offset, &LayoutSettings::default());
        let winner = property(&properties, name).winner().unwrap().clone();
        (winner.href().map(str::to_string), winner.line())
    };
    let at = |href: &str, line| (Some(href.to_string()), Some(line));
    assert_eq!(place(0, "color"), at("OEBPS/c.xhtml", 3));
    assert_eq!(place(2, "color"), at("OEBPS/s.css", 4));
    assert_eq!(place(2, "font-weight"), at("OEBPS/t.css", 2));
    // 入れ子の子の規則は、子の始まりの行。
    assert_eq!(place(5, "color"), at("OEBPS/s.css", 6));
}

#[test]
fn an_image_position_explains_the_image() {
    let book = book(
        "img { margin-left: 3px }",
        r#"<p>ab<img src="a.png" alt=""/>cd</p>"#,
    );
    let explanation = engine()
        .session(book)
        .unwrap()
        .explain_style(
            at(2).with_object(0),
            &LayoutSettings::default(),
            &ExplainOptions::new(),
        )
        .unwrap();
    assert_eq!(explanation.element_path().last().unwrap().tag(), "img");
}

#[test]
fn what_cannot_be_explained_is_an_error() {
    let mut session = engine().session(book(CSS, "<p>abc</p>")).unwrap();
    let settings = LayoutSettings::default();
    let kind = |result: crate::Result<crate::StyleExplanation>| result.unwrap_err().kind();
    let none = ExplainOptions::new();
    assert_eq!(
        kind(session.explain_style(at(99), &settings, &none)),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        kind(session.explain_style(BookPosition::new(7, CharOffset::new(0)), &settings, &none)),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        kind(session.explain_style(at(0).with_object(0), &settings, &none)),
        ErrorKind::InvalidInput
    );
    let many = (0..65).fold(ExplainOptions::new(), |o, i| o.property(format!("p{i}")));
    assert_eq!(
        kind(session.explain_style(at(0), &settings, &many)),
        ErrorKind::InvalidInput
    );
}

#[test]
fn a_cancelled_call_returns_no_explanation() {
    let mut session = engine().session(book(CSS, "<p>abc</p>")).unwrap();
    let token = crate::CancelToken::new();
    token.cancel();
    let error = session
        .explain_style_with(
            at(0),
            &LayoutSettings::default(),
            &ExplainOptions::new(),
            &token,
        )
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Cancelled);
}

#[test]
fn explaining_leaves_the_layout_as_it_was() {
    let settings = LayoutSettings::default();
    let mut session = engine().session(book(CSS, "<p>abc</p>")).unwrap();
    let before = format!("{:?}", session.layout_chapter(0, &settings).unwrap().pages);
    session
        .explain_style(at(0), &settings, &ExplainOptions::new())
        .unwrap();
    let after = format!("{:?}", session.layout_chapter(0, &settings).unwrap().pages);
    assert_eq!(before, after);
}

/// どこかで勝つ宣言だけを残しても、全部の字の値は変わらない。
#[test]
fn a_sheet_of_the_winning_declarations_computes_the_same_values() {
    let rules = [
        ("body", "color", "#111111"),
        ("p", "color", "red"),
        ("p", "color", "green"),
        ("div p", "color", "blue"),
        ("p.a", "margin", "1em"),
        ("p", "margin-top", "3em"),
        ("span", "font-size", "2em"),
        ("span", "font-size", "nonsense"),
        ("em", "font-weight", "bold"),
        ("p em", "font-weight", "normal"),
        ("h1", "text-indent", "2em"),
        ("li", "color", "maroon"),
    ];
    let body = "<h1>a</h1><p>b<em>c</em></p><div><p class=\"a\">d<span>e</span></p></div>";
    let names = [
        "color",
        "margin-top",
        "margin-left",
        "font-size",
        "font-weight",
        "text-indent",
    ];
    let options = names
        .iter()
        .fold(ExplainOptions::new(), |o, &name| o.property(name));
    let settings = LayoutSettings::default();
    let explain_all = |kept: &[(&str, &str, &str)]| {
        let css: String = kept
            .iter()
            .map(|(s, n, v)| format!("{s} {{ {n}: {v} }}\n"))
            .collect();
        (0..5)
            .map(|offset| {
                engine()
                    .session(book(&css, body))
                    .unwrap()
                    .explain_style(at(offset), &settings, &options)
                    .unwrap()
                    .properties()
                    .to_vec()
            })
            .collect::<Vec<_>>()
    };
    let all = explain_all(&rules);
    let kept: Vec<_> = rules
        .iter()
        .copied()
        .filter(|&(selector, name, value)| {
            all.iter().flatten().any(|property| {
                property.winner().is_some_and(|winner| {
                    winner.selector() == Some(selector)
                        && winner.written_name() == name
                        && winner.value() == value
                })
            })
        })
        .collect();
    assert!(kept.len() < rules.len(), "{kept:?}");
    let computed = |explained: &[Vec<PropertyTrace>]| -> Vec<Vec<Option<String>>> {
        explained
            .iter()
            .map(|properties| {
                properties
                    .iter()
                    .map(|p| p.computed().map(str::to_string))
                    .collect()
            })
            .collect()
    };
    assert_eq!(computed(&explain_all(&kept)), computed(&all), "{kept:?}");
}

/// 記録の数と字の長さの上限。
#[test]
fn the_recorded_declarations_and_texts_are_limited() {
    let long = "x".repeat(400);
    let css = format!(
        "{} p {{ font-family: {long} }}",
        "p { color: red } ".repeat(5000)
    );
    let explanation = engine()
        .session(book(&css, "<p>a</p>"))
        .unwrap()
        .explain_style(at(0), &LayoutSettings::default(), &ExplainOptions::new())
        .unwrap();
    assert!(explanation.is_truncated());
    let color = property(explanation.properties(), "color");
    assert_eq!(color.overridden().len(), 64);
    let css = format!("p {{ font-family: {long} }}");
    let properties = explain(book(&css, "<p>a</p>"), 0, &LayoutSettings::default());
    let family = property(&properties, "font-family");
    assert_eq!(family.winner().unwrap().value().chars().count(), 256);
    assert_eq!(family.computed().unwrap().chars().count(), 256);
}

#[test]
fn a_rule_of_the_book_wide_css_names_its_file_and_line() {
    let sheets = [
        ("OEBPS/a.css", "p { color: red }"),
        ("OEBPS/b.css", "\n/* x\n */\nem {\n  color: blue\n}"),
    ];
    let book = BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: "<html><body><p>a<em>b</em></p></body></html>"
                .to_string()
                .into(),
            linear: true,
            ..Default::default()
        }],
        css: sheets.iter().map(|(_, css)| format!("{css}\n")).collect(),
        css_files: sheets
            .iter()
            .map(|&(href, css)| (href.to_string(), css.to_string()))
            .collect(),
        ..Default::default()
    }
    .into_book();
    let place = |offset| {
        let properties = explain(book.clone(), offset, &LayoutSettings::default());
        let winner = property(&properties, "color").winner().unwrap().clone();
        (winner.href().map(str::to_string), winner.line())
    };
    assert_eq!(place(0), (Some("OEBPS/a.css".to_string()), Some(1)));
    assert_eq!(place(1), (Some("OEBPS/b.css".to_string()), Some(4)));
}

/// `p` の中の `a` の字の、性質 `names` の説明。
fn explain_p(css: &str, user: Option<&str>, names: &[&str]) -> Vec<PropertyTrace> {
    let settings = LayoutSettings {
        user_css: user.map(|css| css.to_string().into()),
        ..LayoutSettings::default()
    };
    let options = names
        .iter()
        .fold(ExplainOptions::new(), |o, &name| o.property(name));
    engine()
        .session(book(css, "<p>a</p>"))
        .unwrap()
        .explain_style(at(0), &settings, &options)
        .unwrap()
        .properties()
        .to_vec()
}

fn winning<'a>(properties: &'a [PropertyTrace], name: &str) -> (&'a str, &'a str) {
    let winner = property(properties, name).winner().unwrap();
    (winner.written_name(), winner.value())
}

#[test]
fn a_revert_reports_the_declaration_it_goes_back_to() {
    let css = "p { color: red } p { color: blue } p { color: revert }";
    let properties = explain_p(css, Some("p { color: green }"), &["color"]);
    let color = property(&properties, "color");
    assert_eq!(color.winner().unwrap().origin(), StyleOrigin::UserCss);
    assert_eq!(winning(&properties, "color"), ("color", "green"));
    assert_eq!(color.computed(), Some("#008000ff"));
    let losers: Vec<_> = color
        .overridden()
        .iter()
        .map(|d| (d.value(), d.ignored()))
        .collect();
    assert_eq!(
        losers,
        [
            ("revert", Some(IgnoredReason::Reverted)),
            ("blue", None),
            ("red", None)
        ]
    );
    // 戻る先が無ければ `unset` で、`revert` の宣言が値をくれる。
    let properties = explain_p("p { color: revert }", None, &["color"]);
    assert_eq!(winning(&properties, "color"), ("color", "revert"));
}

#[test]
fn shorthands_and_all_write_their_longhands() {
    let css = "p { border-top-width: 2px; border: 0; text-decoration-color: red; \
                   text-decoration: underline; font-variant-caps: small-caps; font: 12px serif; \
                   margin-top: 1px; page-break-before: always }";
    let properties = explain_p(
        css,
        None,
        &[
            "border-top-width",
            "text-decoration-color",
            "font-variant-caps",
            " Margin-Top ",
            "break-before",
            "margin",
        ],
    );
    assert_eq!(winning(&properties, "border-top-width"), ("border", "0"));
    assert_eq!(
        winning(&properties, "text-decoration-color"),
        ("text-decoration", "underline")
    );
    assert_eq!(
        winning(&properties, "font-variant-caps"),
        ("font", "12px serif")
    );
    assert_eq!(winning(&properties, "margin-top"), ("margin-top", "1px"));
    assert_eq!(winning(&properties, "break-before").1, "always");
    // まとめ書きの名前では答えない。
    assert!(property(&properties, "margin").is_winner_unknown());
    let css = "p { color: red; margin-top: 1px } p { all: unset }";
    let properties = explain_p(css, None, &["color", "margin-top", "text-indent"]);
    for name in ["color", "margin-top", "text-indent"] {
        assert_eq!(winning(&properties, name), ("all", "unset"), "{name}");
    }
}

#[test]
fn what_the_tables_cannot_tell_is_unknown() {
    let css = "p { width: 1px; inline-size: 3px; align-items: center; place-items: end; \
                   color-scheme: light }";
    let properties = explain_p(css, None, &["width", "align-items", "color-scheme"]);
    for name in ["width", "align-items", "color-scheme"] {
        let property = property(&properties, name);
        assert!(property.is_winner_unknown(), "{name}");
        assert!(property.winner().is_none(), "{name}");
        assert!(!property.overridden().is_empty(), "{name}");
    }
    // 後の個別の指定が勝つなら、分かる。
    let properties = explain_p("p { inline-size: 3px; width: 1px }", None, &["width"]);
    assert_eq!(winning(&properties, "width"), ("width", "1px"));
}

#[test]
fn prefixed_names_and_inherited_properties_are_followed() {
    let book = book(
        "p { -epub-writing-mode: vertical-rl; -epub-text-emphasis-style: open sesame; \
             text-align-last: center }",
        "<p><span>a</span></p>",
    );
    let properties = explain(book, 0, &LayoutSettings::default());
    for name in ["writing-mode", "text-emphasis-style", "text-align-last"] {
        assert_eq!(
            property(&properties, name).inherited_from(),
            Some(2),
            "{name}: {:?}",
            property(&properties, name)
        );
    }
}

#[test]
fn a_chapter_that_uses_up_the_matching_work_is_not_explained() {
    let rules: String = (0..500)
        .map(|i| format!("div p {{ margin-left: {i}px }}\n"))
        .collect();
    let body: String = (0..50).map(|i| format!("<p id=\"p{i}\">a</p>")).collect();
    let mut session = engine().session(book(&rules, &body)).unwrap();
    crate::layout::TEST_MATCH_WORK.set(Some(2_000));
    let result = session.explain_style(at(0), &LayoutSettings::default(), &ExplainOptions::new());
    crate::layout::TEST_MATCH_WORK.set(None);
    assert_eq!(result.unwrap_err().kind(), ErrorKind::LimitExceeded);
}

/// 深い入れ子でも、持つ宣言の数は増え続けない。
#[test]
fn the_declarations_kept_along_a_deep_path_are_limited() {
    let css = format!("div {{ {} }}", "color: red; margin: 1px; ".repeat(60));
    let body = format!("{}a{}", "<div>".repeat(100), "</div>".repeat(100));
    let properties = explain(book(&css, &body), 0, &LayoutSettings::default());
    let kept: usize = properties.iter().map(|p| p.overridden().len()).sum();
    assert!(kept <= 4096, "{kept}");
}

/// 表にあるまとめ書きの中身は、当てる側が書き込む物を漏らさない。
#[test]
fn every_longhand_a_shorthand_writes_is_listed() {
    let cases = [
        ("font", "italic small-caps bold 20px/2 serif"),
        ("font-variant", "small-caps"),
        ("margin", "3px"),
        ("padding", "3px"),
        ("border", "3px dotted red"),
        ("border-top", "3px dotted red"),
        ("border-width", "3px"),
        ("border-color", "red"),
        ("border-style", "dotted"),
        ("border-radius", "3px"),
        ("outline", "3px dotted red"),
        ("column-rule", "3px dotted red"),
        ("columns", "2 100px"),
        ("list-style", "square inside"),
        ("text-decoration", "underline wavy red 3px"),
        ("text-emphasis", "filled sesame red"),
        ("background", "url(a.png) no-repeat red"),
        ("inset", "3px"),
        ("overflow", "hidden"),
        ("gap", "3px 4px"),
        ("flex", "2 3 4px"),
        ("flex-flow", "column wrap"),
        ("text-stroke", "3px red"),
        ("mask", "url(a.png) luminance"),
        ("border-image", "url(a.png) 3 round"),
    ];
    // どの個別の指定も初期値でない値にしてから、まとめ書きを重ねる。まとめ書きが値を変えた
    // 性質は、中身に並んでいる。
    let names: Vec<String> = cases
        .iter()
        .flat_map(|&(name, _)| {
            crate::css::explain::written(name)
                .into_iter()
                .map(|w| w.name.to_string())
                .collect::<Vec<_>>()
        })
        .collect();
    crate::css::explain::assert_longhands_cover(&cases, &names);
}

#[test]
fn a_value_the_layout_does_not_read_does_not_win() {
    let cases = [
        ("font-size", "font-size", "20px"),
        ("font", "font-size", "20px serif"),
        ("line-height", "line-height", "2"),
        ("text-indent", "text-indent", "2em"),
        ("margin", "margin-top", "3px"),
        ("margin-top", "margin-top", "3px"),
        ("padding", "padding-top", "3px"),
        ("padding-top", "padding-top", "3px"),
    ];
    for (written, name, value) in cases {
        let css = format!("p {{ {written}: {value} }} p {{ {written}: nonsense }}");
        let properties = explain_p(&css, None, &[name]);
        assert_eq!(winning(&properties, name), (written, value), "{written}");
        let ignored: Vec<_> = property(&properties, name)
            .overridden()
            .iter()
            .filter_map(crate::StyleDeclaration::ignored)
            .collect();
        assert_eq!(ignored, [IgnoredReason::InvalidValue], "{written}");
    }
}

/// 頭と本文の `<style>`・`<link>` を持つ 1 章の EPUB を、ファイルに書いて開く。
#[cfg(feature = "epub")]
fn open_epub(chapter: &str, sheets: &[(&str, &str)]) -> (Book, std::path::PathBuf) {
    use std::io::Write;

    let container = "<?xml version=\"1.0\"?><container version=\"1.0\" \
         xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\"><rootfiles>\
         <rootfile full-path=\"OEBPS/content.opf\" \
         media-type=\"application/oebps-package+xml\"/></rootfiles></container>";
    let opf = "<?xml version=\"1.0\"?><package xmlns=\"http://www.idpf.org/2007/opf\" \
         version=\"3.0\" unique-identifier=\"u\">\
         <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\
         <dc:identifier id=\"u\">x</dc:identifier><dc:title>t</dc:title></metadata>\
         <manifest><item id=\"c\" href=\"c.xhtml\" media-type=\"application/xhtml+xml\"/>\
         </manifest><spine><itemref idref=\"c\"/></spine></package>";
    let own = [
        ("META-INF/container.xml", container),
        ("OEBPS/content.opf", opf),
        ("OEBPS/c.xhtml", chapter),
    ];
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let entry = zip::write::SimpleFileOptions::default();
    for (name, text) in own.iter().chain(sheets) {
        zip.start_file(*name, entry).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    let bytes = zip.finish().unwrap().into_inner();
    let path = std::env::temp_dir().join(format!(
        "explain-{}-{}.epub",
        std::process::id(),
        chapter.len()
    ));
    std::fs::write(&path, bytes).unwrap();
    (crate::open(&path).unwrap(), path)
}

#[cfg(feature = "epub")]
#[test]
fn sheets_of_the_head_and_the_body_name_their_places() {
    let chapter = "<html><head>\n\
        <link rel=\"stylesheet\" href=\"a.css\"/>\n\
        <link rel=\"stylesheet\" href=\"print.css\" media=\"print\"/>\n\
        </head><body>\n\
        <style>\n\
        .s { color: red }\n\
        </style>\n\
        <link rel=\"stylesheet\" href=\"body.css\"/>\n\
        <link rel=\"stylesheet\" href=\"a.css\"/>\n\
        <p class=\"s\">a</p><p class=\"b\">b</p><p class=\"a\">c</p>\n\
        </body></html>";
    let (book, path) = open_epub(
        chapter,
        &[
            ("OEBPS/a.css", "\n.a { color: green }\n"),
            ("OEBPS/print.css", ".a, .b, .s { color: black }"),
            ("OEBPS/body.css", "/* b */\n\n.b { color: blue }\n"),
        ],
    );
    let place = |offset| {
        let properties = explain(book.clone(), offset, &LayoutSettings::default());
        let winner = property(&properties, "color").winner().unwrap().clone();
        (
            winner.value().to_string(),
            winner.href().map(str::to_string),
            winner.line(),
        )
    };
    let at =
        |value: &str, href: &str, line| (value.to_string(), Some(href.to_string()), Some(line));
    assert_eq!(place(0), at("red", "OEBPS/c.xhtml", 6));
    assert_eq!(place(2), at("blue", "OEBPS/body.css", 3));
    assert_eq!(place(4), at("green", "OEBPS/a.css", 2));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_position_in_a_chapter_that_cannot_be_read_is_an_error() {
    let mut book = BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            linear: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    book.chapters[0].marks.unreadable = Some(ErrorKind::Corrupt);
    let error = engine()
        .session(book.into_book())
        .unwrap()
        .explain_style(at(0), &LayoutSettings::default(), &ExplainOptions::new())
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Corrupt);
}

/// 多くのセレクタと宣言を持つ 1 つの規則でも、照合の仕事量は使い切らない。
#[test]
fn a_rule_with_many_selectors_and_declarations_stays_within_the_work() {
    let selectors = (0..4095)
        .map(|i| format!("q{i}"))
        .chain(["div".to_string()])
        .collect::<Vec<_>>()
        .join(",");
    let decls = "color: red;".repeat(4096);
    let css = format!("{selectors} {{ {decls} }}");
    let body = "<div><div><div><div><p>あ</p></div></div></div></div>";
    let properties = explain(book(&css, body), 0, &LayoutSettings::default());
    assert_eq!(winning(&properties, "color"), ("color", "red"));
}

/// 検査は通っても当てる側が読まないことのある値は、勝ちにしない。下の読めた宣言の上に、読めない
/// 宣言を置く。
#[test]
fn an_unread_value_never_wins_over_a_read_one() {
    let cases = [
        ("font-feature-settings", "'liga' 1"),
        ("font-variation-settings", "'wght' 700"),
        ("text-combine-upright", "all"),
        ("-epub-text-combine", "horizontal"),
        ("tab-size", "4"),
        ("quotes", "'a' 'b'"),
        ("text-shadow", "1px 1px red"),
        ("text-underline-offset", "3px"),
        ("text-emphasis-position", "under left"),
        ("text-decoration-skip-ink", "none"),
        ("caret-color", "red"),
        ("orphans", "3"),
        ("widows", "3"),
        ("list-style-image", "url(a.png)"),
        ("border-spacing", "3px"),
        ("text-decoration-thickness", "3px"),
        ("initial-letter", "2"),
        ("aspect-ratio", "2 / 1"),
        ("inset", "3px"),
        ("opacity", "0.5"),
        ("column-rule-style", "solid"),
        ("background-position", "3px 3px"),
        ("border-image", "url(a.png) 3"),
        ("border-image-source", "url(a.png)"),
        ("border-image-slice", "3"),
        ("border-image-width", "3"),
        ("border-image-outset", "3"),
        ("border-width", "3px"),
        ("border-top-width", "3px"),
        ("border-right-width", "3px"),
        ("border-bottom-width", "3px"),
        ("border-left-width", "3px"),
        ("border-radius", "3px"),
        ("border-top-left-radius", "3px"),
        ("border-top-right-radius", "3px"),
        ("border-bottom-right-radius", "3px"),
        ("border-bottom-left-radius", "3px"),
        ("box-shadow", "1px 1px red"),
        ("object-position", "3px 3px"),
        ("transform", "rotate(3deg)"),
        ("transform-origin", "3px 3px"),
        ("filter", "blur(3px)"),
        ("backdrop-filter", "blur(3px)"),
        ("clip-path", "circle(3px)"),
        ("mask", "url(a.png)"),
        ("mask-image", "url(a.png)"),
        ("-webkit-mask-image", "url(a.png)"),
        ("mask-mode", "alpha"),
        ("accent-color", "red"),
        ("flex-flow", "column wrap"),
        ("row-gap", "3px"),
        ("grid-row-gap", "3px"),
        ("flex-grow", "3"),
        ("flex-shrink", "3"),
        ("order", "3"),
        ("grid-template-columns", "1fr 2fr"),
        ("grid-template-rows", "1fr 2fr"),
        ("grid-auto-columns", "3px"),
        ("grid-auto-rows", "3px"),
        ("color-scheme", "dark"),
        ("column-rule-width", "3px"),
        ("grid-column", "1 / 3"),
        ("font-optical-sizing", "none"),
        ("content-visibility", "hidden"),
    ];
    for (name, value) in cases {
        for unread in ["zzz", "zzz zzz", "-1zzz9"] {
            let css = format!("p {{ {name}: {value} }} p {{ {name}: {unread} }}");
            let properties = explain_p(&css, None, &[name]);
            let winner = property(&properties, name).winner();
            // 勝ちにしてよいのは、当て方が下の宣言の値を消す時だけ。
            if winner.is_some_and(|w| w.value() == unread) {
                assert!(
                    crate::css::probe_tests::erases(name, value, unread),
                    "{name}: {unread}"
                );
            }
        }
    }
}

/// 読んだと言える宣言は、当てる前と同じ値でも勝ちになる。
#[test]
fn a_value_equal_to_the_initial_one_still_wins_when_it_can_be_told() {
    for (name, value) in [
        ("opacity", "1"),
        ("text-align", "justify"),
        ("font-style", "normal"),
        ("display", "block"),
        ("width", "auto"),
    ] {
        let css = format!("p {{ {name}: {value} }}");
        let properties = explain_p(&css, None, &[name]);
        assert_eq!(winning(&properties, name), (name, value));
    }
}

/// 継がない性質は、子の宣言が読めなければ、親の宣言を継いだとは言わない。
#[test]
fn an_unread_declaration_does_not_inherit_a_property_that_is_not_inherited() {
    for (name, parent, child) in [
        ("margin-top", "10px", "nonsense"),
        ("padding-left", "10px", "nonsense"),
    ] {
        let css = format!("div {{ {name}: {parent} }} p {{ {name}: {child} }}");
        let properties = explain(
            book(&css, "<div><p>a</p></div>"),
            0,
            &LayoutSettings::default(),
        );
        let found = property(&properties, name);
        assert!(
            found
                .winner()
                .is_none_or(|w| w.origin() == StyleOrigin::UserAgent),
            "{found:?}"
        );
        assert_eq!(found.inherited_from(), None, "{found:?}");
        assert!(
            found.overridden().iter().any(|d| d.value() == child),
            "{found:?}"
        );
    }
}

/// 設定が決めて読まない利用者の `writing-mode` は、勝ちにせず、理由を付けて残す。
#[test]
fn a_declaration_the_settings_decide_does_not_win() {
    let settings = LayoutSettings {
        writing_mode: Some(crate::WritingMode::Vertical),
        user_css: Some("p { writing-mode: horizontal-tb }".to_string().into()),
        ..LayoutSettings::default()
    };
    let css = "div { writing-mode: vertical-rl }";
    let properties = explain(book(css, "<div><p>a</p></div>"), 0, &settings);
    let found = property(&properties, "writing-mode");
    let value = found.winner().map(|w| w.value());
    assert_ne!(value, Some("horizontal-tb"), "{found:?}");
    assert!(
        found
            .overridden()
            .iter()
            .any(|d| d.ignored() == Some(IgnoredReason::SettingDecides)),
        "{found:?}"
    );
}

/// 多くのセレクタを持つ親の下の、`&` を多く書いた子は、文を作らずにセレクタを言わない。
#[test]
fn nested_selectors_too_long_to_write_out_are_left_unsaid() {
    let parents = (0..4095)
        .map(|i| format!("q{i}"))
        .chain(["p".to_string()])
        .collect::<Vec<_>>()
        .join(",");
    let child = vec!["& & & &"; 1024].join(",");
    let css = format!("{parents} {{ {child} {{ color: blue }} color: red }}");
    let properties = explain(book(&css, "<p>a</p>"), 0, &LayoutSettings::default());
    assert_eq!(winning(&properties, "color"), ("color", "red"));
    let winner = property(&properties, "color").winner().unwrap();
    assert!(winner.selector().is_some_and(|s| s == "p"), "{winner:?}");
}

/// 読めても読めなくても前の値を消す当て方は、その宣言が値を決めている。
#[test]
fn a_value_that_replaces_the_earlier_one_wins() {
    for (name, value) in [
        ("box-shadow", "none"),
        ("transform", "none"),
        ("word-break", "normal"),
        ("hyphens", "manual"),
        ("text-emphasis-style", "sesame"),
        ("text-shadow", "none"),
        ("font-feature-settings", "normal"),
        ("quotes", "zzz zzz"),
    ] {
        let css = format!("p {{ {name}: {value} }}");
        let properties = explain_p(&css, None, &[name]);
        assert_eq!(winning(&properties, name), (name, value));
    }
}

/// 控えの上限を超える数の宣言がある要素では、弱い宣言を勝ちと言わない。
#[test]
fn an_element_with_more_declarations_than_are_kept_does_not_name_a_weaker_winner() {
    for (name, value, stronger) in [
        ("color", "red", "blue"),
        ("box-shadow", "1px 1px red", "none"),
        ("margin-block", "1px", "2px"),
    ] {
        let decls = format!("{name}: {value};").repeat(4096);
        let css = format!("p {{ {decls} }} p.x {{ {name}: {stronger} }}");
        let asked = if name == "margin-block" {
            "margin-top"
        } else {
            name
        };
        let properties = explain(
            book(&css, "<p class=\"x\">a</p>"),
            0,
            &LayoutSettings::default(),
        );
        let found = property(&properties, asked);
        assert!(found.is_winner_unknown(), "{name}: {found:?}");
        assert!(found.winner().is_none(), "{name}: {found:?}");
    }
}

/// 1 つの段で跡を取る性質の数を超えても、継ぐ性質で上の段の宣言を勝ちと言わない。
#[test]
fn a_property_left_out_at_an_element_does_not_inherit_the_winner_above() {
    let custom: String = (0..300).map(|i| format!("x-a{i}: 1; ")).collect();
    let css = format!("div {{ color: red }} p {{ {custom} color: blue }}");
    let body = "<div><p>a</p></div>";
    for names in [&[][..], &["color"][..]] {
        let options = names
            .iter()
            .fold(ExplainOptions::new(), |o, &name| o.property(name));
        let explanation = engine()
            .session(book(&css, body))
            .unwrap()
            .explain_style(at(0), &LayoutSettings::default(), &options)
            .unwrap();
        assert!(explanation.is_truncated() || !names.is_empty());
        let color = property(explanation.properties(), "color");
        assert_eq!(color.computed(), Some("#0000ffff"), "{color:?}");
        match color.winner() {
            Some(winner) => assert_eq!(winner.value(), "blue", "{color:?}"),
            None => assert!(color.is_winner_unknown(), "{color:?}"),
        }
    }
}

/// 長い名前の独自の性質は、頭が同じでも別の性質で、頼んだ名前で引ける。
#[test]
fn long_custom_property_names_are_not_merged() {
    let long = format!("--{}", "n".repeat(300));
    let css = format!("p {{ {long}a: 1; {long}b: 2 }}");
    for (suffix, value) in [("a", "1"), ("b", "2")] {
        let name = format!("{long}{suffix}");
        let properties = explain_p(&css, None, &[&name]);
        let winner = properties[0].winner().map(|w| w.value());
        assert_eq!(winner, Some(value), "{suffix}");
    }
}

/// 読めない値で前の値が消えない性質は、読めない値の宣言を勝ちと言わない。
#[test]
fn an_unread_value_that_keeps_the_earlier_one_does_not_win() {
    for (written, name, value) in [
        ("column-gap", "column-gap", "10px"),
        ("translate", "transform", "10px"),
        ("rotate", "transform", "3deg"),
        ("scale", "transform", "2"),
    ] {
        let css = format!("p {{ {written}: {value} }} p {{ {written}: zzz }}");
        let properties = explain_p(&css, None, &[name]);
        let winner = property(&properties, name).winner();
        assert_ne!(winner.map(|w| w.value()), Some("zzz"), "{written}");
    }
}

/// 継ぐ性質の勝ちを外した段の下で `inherit` と書いた時は、外した段から継いだと答える。
fn inherits_from_the_element_above(css: &str) {
    let explanation = engine()
        .session(book(css, "<div><p><span>a</span></p></div>"))
        .unwrap()
        .explain_style(at(0), &LayoutSettings::default(), &ExplainOptions::new())
        .unwrap();
    let parent = explanation.element_path().len() - 2;
    let color = property(explanation.properties(), "color");
    assert_eq!(color.inherited_from(), Some(parent), "{color:?}");
}

/// 控えが切れた段で全部の勝ちを外した下。
#[test]
fn inherit_below_an_element_whose_record_was_cut_names_that_element() {
    let filler = "margin-top: 1px;".repeat(4096);
    let css = format!(
        "div {{ color: red }} p {{ color: blue }} p {{ {filler} }} span {{ color: inherit }}"
    );
    inherits_from_the_element_above(&css);
}

/// 落とした性質だけの勝ちを外した下。
#[test]
fn inherit_below_an_element_that_left_the_property_out_names_that_element() {
    let names =
        |prefix: &str| -> String { (0..200).map(|i| format!("{prefix}{i}: 1; ")).collect() };
    let (x, y) = (names("x-a"), names("x-b"));
    let css = format!(
        "body {{ {x} color: red }} div {{ {y} }} p {{ {x} {y} color: blue }} \
         span {{ color: inherit }}"
    );
    inherits_from_the_element_above(&css);
}
