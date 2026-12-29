//! `ruby` の中で始まる要素が、親文字の字ごとに効くこと。
#![cfg(feature = "epub")]

mod common;

use common::{epub_bytes, xhtml, EpubItem};
use hayate_kumihan::{
    display::{GlyphRole, LinkTarget},
    formats::Format,
    Book, DisplayItem, Engine, GlyphPlacement, LayoutSettings, OpenOptions, Page,
};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);

const CSS: &str = "a:link{color:#ff0000} p{text-indent:0}";

fn open(body: &str, vertical: bool, css: &str) -> Book {
    let mode = if vertical {
        "vertical-rl"
    } else {
        "horizontal-tb"
    };
    let head = format!("<style>html{{writing-mode:{mode}}} {CSS} {css}</style>");
    let item = |id, href, media| EpubItem { id, href, media };
    let bytes = epub_bytes(
        "t",
        &[item("c", "c.xhtml", "application/xhtml+xml")],
        &["c"],
        &[("c.xhtml", xhtml(&head, body).into_bytes())],
    );
    OpenOptions::default()
        .open_bytes(&bytes, Format::Epub)
        .unwrap()
}

fn lay_with(body: &str, vertical: bool, css: &str) -> Page {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    settings.page_width = 500.0;
    settings.page_height = 500.0;
    settings.margin = Some(40.0);
    let mut pages = engine
        .session(open(body, vertical, css))
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    pages.remove(0)
}

fn lay(body: &str, vertical: bool) -> Page {
    lay_with(body, vertical, "")
}

fn glyphs(page: &Page) -> impl Iterator<Item = &GlyphPlacement> {
    page.items().iter().filter_map(|item| match item {
        DisplayItem::Glyph(glyph) => Some(glyph),
        _ => None,
    })
}

fn base(page: &Page, c: char) -> &GlyphPlacement {
    glyphs(page)
        .find(|g| g.role() == GlyphRole::Base && g.source_char() == c)
        .unwrap_or_else(|| panic!("no glyph {c}"))
}

/// 字の中心にあるリンクの、行き先の `#` より後ろ。
fn link_on(page: &Page, c: char) -> Option<String> {
    let cell = base(page, c).cell();
    let link = page.link_at_point(cell.x + cell.width / 2.0, cell.y + cell.height / 2.0)?;
    match link.target() {
        LinkTarget::Internal { href, .. } => href.split_once('#').map(|(_, f)| f.to_owned()),
        other => panic!("{other:?}"),
    }
}

/// 字の位置と大きさ、親の字の色、矩形、リンクの範囲。読みの色は `ruby` の要素の指定のままなので、
/// `a` が `ruby` を囲む形とは違う。
fn picture(page: &Page) -> String {
    let mut out = String::new();
    for item in page.items() {
        match item {
            DisplayItem::Glyph(g) => out.push_str(&format!(
                "{} {:?} {} {:?} {:?}\n",
                g.source_char(),
                g.cell(),
                g.font_size(),
                (g.role() == GlyphRole::Base).then(|| g.color()),
                g.text_range(),
            )),
            DisplayItem::Rect(r) => out.push_str(&format!("{:?} {:?}\n", r.rect(), r.color())),
            _ => out.push_str("other\n"),
        }
    }
    for link in page.links() {
        out.push_str(&format!("link {:?} {:?}\n", link.rect(), link.target()));
    }
    out
}

const TARGET: &str = "<p id=\"x\">先</p><p id=\"y\">先</p>";

#[test]
fn a_link_opened_inside_ruby_is_drawn_as_one_opened_around_it() {
    for vertical in [false, true] {
        let inside = lay(
            &format!("<p><ruby><a href=\"#x\">漢字</a><rt>かんじ</rt></ruby>だ</p>{TARGET}"),
            vertical,
        );
        let around = lay(
            &format!("<p><a href=\"#x\"><ruby>漢字<rt>かんじ</rt></ruby></a>だ</p>{TARGET}"),
            vertical,
        );
        assert_eq!(picture(&inside), picture(&around), "vertical {vertical}");
        assert_eq!(link_on(&inside, '漢').as_deref(), Some("x"));
    }
}

#[test]
fn a_link_covers_only_the_letters_of_the_base_it_holds() {
    for vertical in [false, true] {
        for (ruby, linked) in [
            ("<a href=\"#x\">漢</a>字", [Some("x"), None]),
            ("漢<a href=\"#x\">字</a>", [None, Some("x")]),
            (
                "<a href=\"#x\">漢</a><a href=\"#y\">字</a>",
                [Some("x"), Some("y")],
            ),
        ] {
            let body = format!("<p><ruby>{ruby}<rt>かんじ</rt></ruby></p>{TARGET}");
            let page = lay(&body, vertical);
            for (c, want) in ['漢', '字'].into_iter().zip(linked) {
                assert_eq!(link_on(&page, c).as_deref(), want, "{ruby} {c} {vertical}");
                let red = base(&page, c).color() != base(&page, '先').color();
                assert_eq!(red, want.is_some(), "{ruby} {c} {vertical}");
            }
            assert_eq!(
                page.links().len(),
                linked.iter().flatten().count(),
                "{ruby}"
            );
        }
    }
}

#[test]
fn the_look_of_an_element_opened_inside_ruby_is_kept() {
    for vertical in [false, true] {
        let body = "<p><ruby><span style=\"color:#0000ff\">青</span>\
                    <span style=\"font-size:2em\">大</span>地<rt>あおだいち</rt></ruby></p>";
        let page = lay(body, vertical);
        let plain = base(&page, '地');
        assert_ne!(base(&page, '青').color(), plain.color(), "{vertical}");
        assert_eq!(base(&page, '大').font_size(), plain.font_size() * 2.0);
        assert_eq!(base(&page, '大').color(), plain.color());
    }
}

/// 熟語ルビと、改行をまたぐルビ。
#[test]
fn a_link_on_one_part_of_a_group_ruby_keeps_the_positions_of_the_text() {
    for vertical in [false, true] {
        for ruby in [
            "<rb><a href=\"#x\">東</a></rb><rb>京</rb><rt>とう</rt><rt>きょう</rt>",
            "<a href=\"#x\">東</a><rt>とう</rt>京<rt>きょう</rt>",
            "\n  <a href=\"#x\">東</a>\n  京\n  <rt>とうきょう</rt>\n",
        ] {
            let linked = lay(&format!("<p>前<ruby>{ruby}</ruby>後</p>{TARGET}"), vertical);
            let bare = ruby.replace("<a href=\"#x\">", "").replace("</a>", "");
            let plain = lay(&format!("<p>前<ruby>{bare}</ruby>後</p>{TARGET}"), vertical);
            assert_eq!(link_on(&linked, '東').as_deref(), Some("x"), "{ruby}");
            assert_eq!(link_on(&linked, '京'), None, "{ruby}");
            assert_eq!(linked.range(), plain.range(), "{ruby}");
            let places = |page: &Page| -> Vec<_> {
                glyphs(page)
                    .map(|g| (g.source_char(), g.cell(), g.text_range()))
                    .collect()
            };
            assert_eq!(places(&linked), places(&plain), "{ruby}");
        }
    }
}

#[test]
fn what_an_element_inside_ruby_adds_takes_its_link() {
    let page = lay_with(
        &format!("<p><ruby><a href=\"#x\">漢</a>字<rt>かんじ</rt></ruby></p>{TARGET}"),
        false,
        "a::after{content:\"※\"}",
    );
    let added = glyphs(&page).find(|g| g.source_char() == '※').expect("※");
    let cell = added.cell();
    let link = page.link_at_point(cell.x + cell.width / 2.0, cell.y + cell.height / 2.0);
    assert!(link.is_some(), "※");
    assert_eq!(link_on(&page, '字'), None);
}

#[test]
fn the_lists_of_links_and_notes_see_a_link_opened_inside_ruby() {
    let body =
        "<p>本<ruby><a role=\"doc-noteref\" href=\"#n\">注</a>文<rt>ちゅうぶん</rt></ruby></p>\
                <aside id=\"n\"><p>説明。</p></aside>";
    let book = open(body, false, "");
    let links = hayate_kumihan::contents::book_links(&book).unwrap();
    assert_eq!(links.len(), 1, "{links:?}");
    assert_eq!(links[0].text, "注");
    let notes = hayate_kumihan::notes::note_references(&book)
        .unwrap()
        .references;
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(notes[0].label, "注");
}

/// 読みの中だけにあるリンクは、読みの字を押すと開く。親の字はリンクにならない。
#[test]
fn a_link_only_in_the_reading_is_on_the_letters_of_the_reading() {
    for vertical in [false, true] {
        let page = lay(
            &format!("<p><ruby>漢<rt><a href=\"#x\">かん</a></rt></ruby>だ</p>{TARGET}"),
            vertical,
        );
        assert_eq!(link_on(&page, '漢'), None, "{vertical}");
        for g in glyphs(&page).filter(|g| g.role() == GlyphRole::Annotation) {
            let cell = g.cell();
            let hit = page.link_at_point(cell.x + cell.width / 2.0, cell.y + cell.height / 2.0);
            assert!(hit.is_some(), "{vertical} {}", g.source_char());
        }
    }
}
