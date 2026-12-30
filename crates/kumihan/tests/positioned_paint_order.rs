//! 重なる箱の描く順。位置指定のある箱は、位置指定の無い本文より後に描く。
#![cfg(feature = "epub")]

mod items;
use items::{flat, Flat};
mod common;

use common::{epub_bytes, png_gray1, xhtml, EpubItem};
use hayate_kumihan::{
    formats::Format, BookPosition, ChapterRange, CharOffset, Color, Engine, Highlight,
    LayoutSettings, OpenOptions, Page, TextRange,
};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);

fn lay(body: &str, vertical: bool) -> Page {
    let mode = if vertical {
        "vertical-rl"
    } else {
        "horizontal-tb"
    };
    let head = format!("<style>html{{writing-mode:{mode}}}p{{margin:0}}</style>");
    let item = |id, href, media| EpubItem { id, href, media };
    let bytes = epub_bytes(
        "t",
        &[
            item("c", "c.xhtml", "application/xhtml+xml"),
            item("p", "p.png", "image/png"),
        ],
        &["c"],
        &[
            ("c.xhtml", xhtml(&head, body).into_bytes()),
            ("p.png", png_gray1(40, 40)),
        ],
    );
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    settings.page_width = 400.0;
    settings.page_height = 600.0;
    settings.margin = Some(30.0);
    let book = OpenOptions::default()
        .open_bytes(&bytes, Format::Epub)
        .unwrap();
    let mut session = engine.session(book).unwrap();
    session.layout(&settings).unwrap().pages.remove(0)
}

/// 項目を描く順に 1 字ずつ書く。字はその字、画像は `#`、矩形は `.`。
fn order(page: &Page) -> String {
    flat(page)
        .into_iter()
        .map(|item| match item {
            Flat::Glyph(g) => g.source_char(),
            Flat::Image(_) => '#',
            _ => '.',
        })
        .collect()
}

const BOX: &str = "background:#eee";

#[test]
fn a_box_out_of_the_flow_or_shifted_is_painted_after_the_text() {
    let positions = [
        "position:absolute;top:0;left:0",
        "position:fixed;top:0;left:0",
        "position:relative;top:40px",
        "position:relative;left:5px;z-index:3",
    ];
    for vertical in [false, true] {
        for position in positions {
            let body = format!("<div style=\"{BOX};{position}\"><p>うえ</p></div><p>かき</p>");
            let got = order(&lay(&body, vertical));
            assert_eq!(got, "かき.うえ", "{position} vertical={vertical}");
        }
        // 画像だけの箱と、下線を持つ字の箱。
        let at = "position:absolute;top:0;left:0";
        let body = format!(
            "<img style=\"{at}\" src=\"p.png\"/><div style=\"{at};z-index:2\"><p><u>う</u></p></div>\
             <p>かき</p>"
        );
        assert_eq!(
            order(&lay(&body, vertical)),
            "かき#.う",
            "vertical={vertical}"
        );
    }
}

#[test]
fn a_box_with_a_negative_z_index_stays_behind_the_text() {
    for position in [
        "position:absolute;top:0;left:0",
        "position:relative;top:40px",
    ] {
        let body =
            format!("<p>かき</p><div style=\"{BOX};{position};z-index:-1\"><p><u>う</u></p></div>");
        assert_eq!(order(&lay(&body, false)), "..うかき", "{position}");
    }
}

#[test]
fn a_box_that_is_not_moved_keeps_its_place_in_the_order() {
    for position in [
        "position:static",
        "position:relative",
        "position:relative;top:0",
    ] {
        let body = format!("<div style=\"{BOX};{position}\"><p>うえ</p></div><p>かき</p>");
        assert_eq!(order(&lay(&body, false)), ".うえかき", "{position}");
    }
}

/// 箱と本文の字が同じ所にあるときは、上に描く箱の字とリンクを返す。
#[test]
fn a_point_where_boxes_overlap_answers_with_what_is_on_top() {
    for vertical in [false, true] {
        for position in ["top:0;left:0", "top:0;right:0"] {
            // 本文の 1 字目と同じ所に置く。縦組みは右上、横組みは左上。
            if vertical != position.contains("right") {
                continue;
            }
            let body = format!(
                "<div style=\"{BOX};position:absolute;{position}\"><p><a href=\"http://b/\">うえ</a></p></div>\
                 <p><a href=\"http://a/\">かき</a></p>"
            );
            let page = lay(&body, vertical);
            let cell = |c: char| {
                flat(&page)
                    .into_iter()
                    .find_map(|item| match item {
                        Flat::Glyph(g) if g.source_char() == c => Some(g.cell()),
                        _ => None,
                    })
                    .unwrap()
            };
            let (top, under) = (cell('う'), cell('か'));
            assert_eq!(top, under, "the two glyphs overlap, vertical={vertical}");
            let (x, y) = (top.x + top.width * 0.25, top.y + top.height * 0.25);
            assert_eq!(
                page.position_at_point((x, y)),
                Some(BookPosition::new(0, CharOffset::new(0)))
            );
            let link = page.link_at_point((x, y)).unwrap();
            assert!(format!("{:?}", link.target()).contains("http://b/"));
        }
    }
}

/// 箱の字の検索の色は箱の背景の上、本文の字の色は本文の字の下に敷く。
#[test]
fn highlights_go_just_under_the_glyphs_of_their_range() {
    let body =
        format!("<div style=\"{BOX};position:absolute;top:0;left:0\"><p>うえ</p></div><p>かき</p>");
    let yellow = Color::rgb(255, 255, 0);
    let highlight = |from, to| {
        let range = TextRange::new(CharOffset::new(from), CharOffset::new(to));
        Highlight::new(ChapterRange::new(0, range), yellow)
    };
    let mut page = lay(&body, false);
    page.apply_highlights(&[highlight(0, 2)]);
    assert_eq!(order(&page), "かき..うえ");
    let mut page = lay(&body, false);
    page.apply_highlights(&[highlight(2, 4)]);
    assert_eq!(order(&page), ".かき.うえ");
}

/// 描く順を変えても、ページの本文の範囲と、範囲の矩形は変わらない。
#[test]
fn ranges_do_not_depend_on_the_painting_order() {
    let at = |position: &str| {
        let body = format!("<div style=\"{BOX};{position}\"><p>うえ</p></div><p>かき</p>");
        lay(&body, false)
    };
    let (moved, still) = (at("position:relative;left:100px"), at("position:static"));
    assert_ne!(order(&moved), order(&still));
    assert_eq!(moved.range(), still.range());
    let rects = |page: &Page, from, to| {
        page.rects_for_range(ChapterRange::new(
            page.range().chapter_index(),
            TextRange::new(CharOffset::new(from), CharOffset::new(to)),
        ))
    };
    assert_eq!(rects(&moved, 2, 4), rects(&still, 2, 4));
    let (a, b) = (rects(&moved, 0, 2), rects(&still, 0, 2));
    assert_eq!((a.len(), a[0].x, a[0].y), (1, b[0].x + 100.0, b[0].y));
}

/// 流れの中の `z-index` の箱は、位置指定の箱より上に描くので、重なる所のリンクも返す。
#[test]
fn a_link_in_a_stacked_box_of_the_flow_is_on_top() {
    let above = "<p><a href=\"http://a/\">かき</a></p>";
    let shapes = [
        format!("<div style=\"z-index:5\">{above}</div>"),
        format!("<div style=\"display:flex\"><div style=\"z-index:5\">{above}</div></div>"),
    ];
    for shape in shapes {
        let body = format!(
            "<div style=\"position:absolute;top:0;left:0\"><p><a href=\"http://b/\">うえ</a></p>\
             </div>{shape}"
        );
        let page = lay(&body, false);
        let cell = |c: char| {
            flat(&page)
                .into_iter()
                .find_map(|item| match item {
                    Flat::Glyph(g) if g.source_char() == c => Some(g.cell()),
                    _ => None,
                })
                .unwrap()
        };
        let (top, under) = (cell('か'), cell('う'));
        assert_eq!(top, under, "the two glyphs overlap: {body}");
        let (x, y) = (top.x + top.width * 0.5, top.y + top.height * 0.5);
        let link = page.link_at_point((x, y)).unwrap();
        assert!(
            format!("{:?}", link.target()).contains("http://a/"),
            "{body}"
        );
    }
}
