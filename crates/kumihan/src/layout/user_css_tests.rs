//! 利用者のスタイルシート（`LayoutSettings::user_css`）。

use crate::book::Inner;
use crate::book::{Book, ChapterPart, FixedLayoutPage};
use crate::display::{DisplayItem, Page};
use crate::{cache, css, Engine, LayoutSettings, ScrollMode};

fn book_and_engine(body: &str, css: &str) -> (Book, Engine, LayoutSettings) {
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
    (book, engine, settings)
}

fn first_page(body: &str, css: &str, user: Option<&str>) -> Page {
    let (book, engine, mut settings) = book_and_engine(body, css);
    settings.user_css = user.map(Into::into);
    let mut session = engine.session(book).unwrap();
    session
        .layout_chapter(0, &settings)
        .unwrap()
        .pages
        .remove(0)
}

fn rects(page: &Page) -> usize {
    page.items
        .iter()
        .filter(|item| matches!(item, DisplayItem::Rect(r) if r.color.a > 0))
        .count()
}

fn glyphs(page: &Page) -> Vec<(f32, f32)> {
    page.items
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) => Some((g.x, g.y)),
            _ => None,
        })
        .collect()
}

const BOXED: &str = "<div class=\"b\"><p>あいうえお</p></div>";
const BOXED_CSS: &str = ".b { background-color: #eee }";

#[test]
fn no_sheet_and_an_empty_sheet_lay_out_the_same() {
    let plain = first_page(BOXED, BOXED_CSS, None);
    let empty = first_page(BOXED, BOXED_CSS, Some(""));
    assert_eq!(format!("{plain:?}"), format!("{empty:?}"));
}

#[test]
fn an_important_rule_removes_the_background_of_a_box_of_the_book() {
    assert_eq!(rects(&first_page(BOXED, BOXED_CSS, None)), 1);
    let user = "* { background-color: transparent !important }";
    assert_eq!(rects(&first_page(BOXED, BOXED_CSS, Some(user))), 0);
}

#[test]
fn the_user_sheet_applies_to_pseudo_elements_and_chapter_sheets() {
    let plain = glyphs(&first_page("<p>あ</p>", "", None)).len();
    let with = first_page("<p>あ</p>", "", Some("p::before { content: \"い\" }"));
    assert_eq!(glyphs(&with).len(), plain + 1);

    let (mut book, engine, mut settings) = book_and_engine("<p>あ</p>", "");
    book.chapters[0].xhtml =
        "<html><head><style>p { color: red }</style></head><body><p>あ</p></body></html>"
            .to_string()
            .into();
    settings.user_css = Some("p::after { content: \"う\" }".into());
    let mut session = engine.session(book).unwrap();
    let laid = session.layout_chapter(0, &settings).unwrap();
    assert_eq!(glyphs(&laid.pages[0]).len(), 2);
}

#[test]
fn one_layout_of_a_book_parses_the_user_sheet_once() {
    let (mut book, engine, mut settings) = book_and_engine("<p>あ</p>", "");
    let chapter = |n: usize| {
        ChapterPart {
        href: format!("c{n}.xhtml"),
        xhtml: format!(
            "<html><head><style>p {{ margin-left: {n}px }}</style></head><body><p>あ</p></body></html>"
        ).into(),
        linear: true,
        ..Default::default()
    }
    };
    book.chapters = (0..8).map(chapter).collect();
    let user = "p { margin-top: 1px } /* parsed once */";
    settings.user_css = Some(user.into());
    engine.session(book).unwrap().layout(&settings).unwrap();
    let parsed = css::PARSED_USER_SHEETS.lock().unwrap();
    assert_eq!(parsed.iter().filter(|css| *css == user).count(), 1);
}

#[test]
fn a_scroll_reads_the_user_sheet_and_a_fixed_layout_text_page_does_not() {
    let user = "p { display: none }";
    let (book, engine, mut settings) = book_and_engine("<p>あ</p>", "");
    settings.user_css = Some(user.into());
    let mut session = engine.session(book).unwrap();
    for mode in [ScrollMode::Flow, ScrollMode::Stacked] {
        let page = session
            .layout_chapter_scroll(0, &settings, mode)
            .unwrap()
            .page;
        assert!(glyphs(&page).is_empty(), "{mode:?}");
    }

    let (mut book, engine, mut settings) = book_and_engine("<p>あ</p>", "");
    book.fixed_layout = true;
    book.fixed_layout_pages = vec![FixedLayoutPage {
        spine_index: 0,
        chapter_index: Some(0),
        href: "c.xhtml".to_string(),
        idref: None,
        linear: true,
        width: Some(600),
        height: Some(800),
        image: None,
        has_more_than_image: false,
        reflowable: false,
        stretched: Default::default(),
        page_spread: None,
        text_map: None,
    }];
    settings.user_css = Some(user.into());
    let page = engine
        .session(book)
        .unwrap()
        .fixed_layout_single_page_typeset(0, 600.0, 800.0, &settings)
        .unwrap()
        .unwrap()
        .page;
    assert_eq!(glyphs(&page).len(), 1);
}

#[test]
fn the_sheet_is_part_of_the_settings_key_and_is_bounded() {
    let settings = LayoutSettings::default();
    let key = cache::settings_cache_key(&settings);
    assert_eq!(
        cache::settings_cache_key(&settings.clone().with_user_css("")),
        key
    );
    let one = settings.clone().with_user_css("p { color: red }");
    let two = settings.clone().with_user_css("p { color: blue }");
    assert_ne!(cache::settings_cache_key(&one), key);
    assert_ne!(
        cache::settings_cache_key(&one),
        cache::settings_cache_key(&two)
    );
    assert!(settings
        .clone()
        .with_user_css(" ".repeat(256 * 1024))
        .validate()
        .is_ok());
    let error = settings
        .with_user_css(" ".repeat(256 * 1024 + 1))
        .validate()
        .unwrap_err();
    assert!(error.to_string().contains("user_css"), "{error}");
}

#[test]
fn the_user_sheet_does_not_name_a_page_of_the_book() {
    let css = "@page wide { margin: 100px }";
    let plain = glyphs(&first_page("<p>あ</p>", css, None));
    let named = glyphs(&first_page("<p style=\"page: wide\">あ</p>", css, None));
    assert_ne!(plain, named);
    let user = "p { page: wide !important; PAGE: wide !important }";
    assert_eq!(glyphs(&first_page("<p>あ</p>", css, Some(user))), plain);
}

/// 利用者のシートの規則の照合も、本と同じ仕事量の上限から引く。使い切った後は、本の規則も当たらない。
/// 使い切ったことは、本のシートだけのときも、章ごとに 1 件知らせる。
#[test]
fn a_user_sheet_draws_on_the_same_matching_work_as_the_book() {
    // 段落を 1 つずつ違う形にする（同じ形の段落はスタイルを分け合い、照合が増えない）。
    let body: String = (0..50).map(|i| format!("<p id=\"p{i}\">あ</p>")).collect();
    let red = |user: Option<String>| {
        let (book, engine, mut settings) = book_and_engine(&body, "p { color: #f00 }");
        settings.user_css = user.map(Into::into);
        crate::layout::TEST_MATCH_WORK.set(Some(2_000));
        let laid = engine.session(book).unwrap().layout_chapter(0, &settings);
        crate::layout::TEST_MATCH_WORK.set(None);
        let laid = laid.unwrap();
        let kinds: Vec<_> = laid.warnings.iter().map(|w| w.kind).collect();
        let spent = [crate::LayoutWarningKind::LimitReached(
            crate::Limit::SelectorMatching,
        )];
        assert!(kinds.is_empty() || kinds == spent, "{kinds:?}");
        assert_eq!(kinds.is_empty(), settings.user_css.is_none(), "{kinds:?}");
        laid.pages
            .iter()
            .flat_map(|page| &page.items)
            .filter(|item| {
                matches!(item, DisplayItem::Glyph(g) if g.color() == crate::Color::rgb(255, 0, 0))
            })
            .count()
    };
    assert_eq!(red(None), 50);
    let rules: String = (0..500)
        .map(|i| format!("div p {{ margin-left: {i}px }}\n"))
        .collect();
    assert!(red(Some(rules)) < 50);
}

#[test]
fn a_book_sheet_that_uses_up_the_matching_work_warns_once() {
    let rules: String = (0..500)
        .map(|i| format!("div p {{ margin-left: {i}px }}\n"))
        .collect();
    let body: String = (0..50).map(|i| format!("<p id=\"p{i}\">あ</p>")).collect();
    let (book, engine, settings) = book_and_engine(&body, &rules);
    crate::layout::TEST_MATCH_WORK.set(Some(2_000));
    let laid = engine.session(book).unwrap().layout_chapter(0, &settings);
    crate::layout::TEST_MATCH_WORK.set(None);
    let kinds: Vec<_> = laid.unwrap().warnings.iter().map(|w| w.kind).collect();
    assert_eq!(
        kinds,
        [crate::LayoutWarningKind::LimitReached(
            crate::Limit::SelectorMatching
        )]
    );
}

/// CSS を読む上限で当たらなくなった規則があることは、章ごとに 1 件知らせる。
#[test]
fn rules_left_out_at_a_limit_of_reading_css_warn_once() {
    let warnings = |css: &str, user: Option<&str>| -> Vec<crate::LayoutWarningKind> {
        let (book, engine, mut settings) = book_and_engine("<p>あ</p>", css);
        settings.user_css = user.map(Into::into);
        let laid = engine.session(book).unwrap().layout_chapter(0, &settings);
        laid.unwrap().warnings.iter().map(|w| w.kind).collect()
    };
    let left_out = [crate::LayoutWarningKind::LimitReached(
        crate::Limit::StyleRules,
    )];
    let rules = "p{color:red}".repeat(10_001);
    assert_eq!(warnings(&rules, None), left_out);
    let spaces = " ".repeat(5_000);
    for query in [
        format!("@media screen{spaces}and (min-width:1px){{p{{color:red}}}}"),
        format!("@container style(--a:{spaces}1){{p{{color:red}}}}"),
    ] {
        assert_eq!(warnings(&query, None), left_out);
    }
    let mut nested = "color:red".to_string();
    for _ in 0..6 {
        nested = format!("&&&&&&&&{{{nested}}}");
    }
    assert_eq!(warnings(&format!("p{{{nested}}}"), None), left_out);
    // 利用者のシートの上限も同じ。
    assert_eq!(warnings("", Some(&format!("p{{{nested}}}"))), left_out);
    let ordinary = "p{color:red} .a{& p{color:blue}} @media screen{p{color:red}}";
    assert_eq!(warnings(ordinary, Some(ordinary)), []);
}

#[test]
fn line_pitch_wins_over_the_line_height_of_the_reader_sheet() {
    let (book, engine, settings) = book_and_engine("<p>あ<br/>い</p>", "");
    let mut session = engine.session(book).unwrap();
    let mut first = |settings: &LayoutSettings| {
        let page = session.layout_chapter(0, settings).unwrap().pages.remove(0);
        glyphs(&page)
    };
    let sheet = "body, p { line-height: 5 !important }";
    let pitch = LayoutSettings {
        line_pitch: Some(60.0),
        ..settings.clone()
    };
    assert_eq!(first(&pitch), first(&pitch.clone().with_user_css(sheet)));
    // シートそのものは効いている（欄が無ければ組みが変わる）。
    assert_ne!(
        first(&settings),
        first(&settings.clone().with_user_css(sheet))
    );
}
