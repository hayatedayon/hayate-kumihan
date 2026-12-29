//! `display: none`・`visibility: hidden`・`hidden` 属性で隠した所の組みのテスト。

use crate::book::Inner;
use crate::book::{Book, ChapterPart};
use crate::display::{DisplayItem, Page};
use crate::location::{BookPosition, CharOffset};
use crate::{Engine, HitVisibility, LayoutSettings, SearchOptions, SpeechOptions};

fn book(css: &str, bodies: &[&str]) -> Book {
    let mut book = Inner {
        chapters: bodies
            .iter()
            .enumerate()
            .map(|(i, body)| ChapterPart {
                href: format!("c{i}.xhtml"),
                xhtml: format!("<html><body>{body}</body></html>").into(),
                linear: true,
                spine_index: i,
                ..Default::default()
            })
            .collect(),
        css: css.to_string(),
        ..Default::default()
    }
    .into_test_book();
    book.images.insert("i.png".into(), tiny_png(40, 40).into());
    book
}

fn pages(css: &str, body: &str) -> Vec<Page> {
    let settings = LayoutSettings {
        page_width: 600.0,
        page_height: 800.0,
        margin: Some(40.0),
        font_size: 20.0,
        ..LayoutSettings::default()
    };
    Engine::new()
        .session(book(css, &[body]))
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
}

/// 描く字（字・文字位置・横位置・行位置・不透明度）。
fn glyphs(pages: &[Page]) -> Vec<(char, u32, i32, i32, u8)> {
    pages
        .iter()
        .flat_map(|p| &p.items)
        .filter_map(|i| match i {
            DisplayItem::Glyph(g) => Some((
                g.ch,
                g.char_offset,
                g.x.round() as i32,
                g.y.round() as i32,
                g.color.a,
            )),
            _ => None,
        })
        .collect()
}

fn text(pages: &[Page]) -> String {
    glyphs(pages).iter().map(|g| g.0).collect()
}

/// 塗る四角（不透明なもの）の数と、画像の数。
fn painted(pages: &[Page]) -> (usize, usize) {
    let items = || pages.iter().flat_map(|p| &p.items);
    (
        items()
            .filter(|i| matches!(i, DisplayItem::Rect(r) if r.color.a > 0))
            .count(),
        items()
            .filter(|i| matches!(i, DisplayItem::Image(_)))
            .count(),
    )
}

const BOXED: &str = "<div class=\"w\"><div style=\"border: 2px solid; background: #ccc\">\
    <p>ab<img src=\"i.png\"/><ruby>c<rt>d</rt></ruby></p></div>\
    <p><img src=\"i.png\"/></p></div><p>ef</p>";

#[test]
fn a_hidden_wrapper_hides_everything_inside() {
    let shown = pages("", BOXED);
    assert_eq!(text(&shown), "abcdef");
    assert!(painted(&shown).0 > 0 && painted(&shown).1 == 2);
    for css in [
        ".w { display: none }",
        ".w { display: none } .w * { display: block }",
    ] {
        let hidden = pages(css, BOXED);
        assert_eq!(text(&hidden), "ef", "{css}");
        assert_eq!(painted(&hidden), (0, 0), "{css}");
        // 文字位置は、隠した字も数えたまま。
        let at = |p: &[Page]| glyphs(p).iter().find(|g| g.0 == 'e').unwrap().1;
        assert_eq!(at(&hidden), at(&shown), "{css}");
    }
}

#[test]
fn the_hidden_attribute_reaches_descendants() {
    let hidden = pages(
        "",
        "<div hidden><p>ab</p></div><p><span hidden><em>cd</em></span>ef</p>",
    );
    assert_eq!(text(&hidden), "ef");
}

#[test]
fn a_hidden_inline_hides_its_ruby_and_image() {
    let hidden = pages(
        ".n { display: none }",
        "<p>a<span class=\"n\"><ruby>b<rt>c</rt></ruby><img src=\"i.png\"/></span>d</p>",
    );
    assert_eq!(text(&hidden), "ad");
    assert_eq!(painted(&hidden).1, 0);
}

#[test]
fn an_invisible_box_keeps_its_place_and_paints_nothing() {
    let shown = pages("", BOXED);
    let hidden = pages(".w { visibility: hidden }", BOXED);
    let place = |p: &[Page]| -> Vec<(char, u32, i32, i32)> {
        glyphs(p).iter().map(|g| (g.0, g.1, g.2, g.3)).collect()
    };
    assert_eq!(place(&hidden), place(&shown));
    assert_eq!(painted(&hidden), (0, 0));
    assert!(glyphs(&hidden)
        .iter()
        .all(|g| (g.4 == 0) == !"ef".contains(g.0)));
}

#[test]
fn a_visible_child_of_an_invisible_box_is_painted() {
    let p = pages(
        ".w { visibility: hidden; background: #ccc } .v { visibility: visible }",
        "<div class=\"w\"><p>a</p><p class=\"v\">b</p></div>",
    );
    let alpha: Vec<u8> = glyphs(&p).iter().map(|g| g.4).collect();
    assert_eq!(alpha, [0, 255]);
}

#[test]
fn a_link_into_a_hidden_place_leads_to_what_follows_it() {
    let settings = LayoutSettings {
        page_width: 600.0,
        page_height: 800.0,
        margin: Some(40.0),
        font_size: 20.0,
        ..LayoutSettings::default()
    };
    let linked = book(
        ".n { display: none } .b { page-break-before: always }",
        &["<p><a href=\"#t\">go</a></p>\
               <p class=\"b\">one</p>\
               <div class=\"n\"><p id=\"t\">secret</p></div>\
               <p class=\"b\">two</p>"],
    );
    let pages = Engine::new()
        .session(linked.clone())
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    let BookPosition {
        chapter_index,
        char_offset: offset,
        ..
    } = linked
        .link_position(&pages[0].links[0].target)
        .unwrap()
        .unwrap_or_else(|| panic!("{:?}", pages[0].links))
        .position;
    let page = BookPosition::new(chapter_index, offset)
        .page_in(&pages)
        .unwrap();
    assert_eq!(page, 2);
    assert!(pages[page].char_start > offset && offset > CharOffset::new(0));
}

fn tiny_png(width: u32, height: u32) -> Vec<u8> {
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

/// 見えない字と画像のリンクは付けない。
#[test]
fn an_invisible_link_cannot_be_followed() {
    let links = |css: &str| {
        pages(css, "<p><a class=\"a\" href=\"c0.xhtml#x\">ab</a> cd</p>")[0]
            .links
            .len()
    };
    assert!(links("") > 0);
    assert_eq!(links(".a { visibility: hidden }"), 0);
}

/// 隠した行と行の組は表に数えない。行をまたぐセルは、残った次の行にかかる。
#[test]
fn hidden_table_rows_leave_the_columns_in_place() {
    let left_of = |css: &str, ch: char| {
        let body = "<table><tbody class=\"g\"><tr><td>p</td><td>q</td></tr></tbody>\
            <tr><td rowspan=\"2\">a</td><td>b</td></tr><tr class=\"r\"><td>c</td></tr>\
            <tr><td>d</td></tr></table>";
        glyphs(&pages(css, body))
            .iter()
            .find(|g| g.0 == ch)
            .map(|g| g.2)
    };
    let css = ".g { display: none }";
    assert_eq!(left_of(css, 'd'), left_of(css, 'a'));
    assert_eq!(left_of(css, 'p'), None);
    let css = ".r { display: none }";
    assert_eq!(left_of(css, 'c'), None);
    assert_eq!(left_of(css, 'd'), left_of(css, 'b'));
}

/// 本文を丸ごと隠した章は、ページが無くても、前後の章と目次の行き先が崩れない。
#[test]
fn a_chapter_with_a_hidden_body_leaves_the_others_readable() {
    let settings = LayoutSettings {
        page_width: 600.0,
        page_height: 800.0,
        margin: Some(40.0),
        font_size: 20.0,
        ..LayoutSettings::default()
    };
    let mut hidden = book("", &["<p>ab</p>", "<p>cd</p>", "<p>ef</p>"]);
    hidden.chapters[1].xhtml = "<html><body style=\"display: none\"><p>cd</p></body></html>"
        .to_string()
        .into();
    let layout = Engine::new()
        .session(hidden)
        .unwrap()
        .layout(&settings)
        .unwrap();
    assert_eq!(text(&layout.pages), "abef");
}

/// `display: none` の `<br>` は改行しない。
#[test]
fn a_hidden_break_does_not_break_the_line() {
    let lines = |css: &str| {
        let mut tops: Vec<i32> = pages(css, "<p>ab<br class=\"x\"/>cd</p>")[0]
            .items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Glyph(g) => Some(g.y.round() as i32),
                _ => None,
            })
            .collect();
        tops.dedup();
        tops.len()
    };
    assert_eq!(lines(""), 2);
    assert_eq!(lines(".x { display: none }"), 1);
    assert_eq!(lines("br { display: none }"), 1);
    assert_eq!(lines("p br { display: none }"), 1);
}

/// 兄弟の並びで `<br>` を選ぶ指定は、`<br>` ごとに当たる。
#[test]
fn a_rule_about_the_order_of_siblings_picks_each_break_by_itself() {
    let lines = |css: &str, body: &str| {
        let mut tops: Vec<i32> = pages(css, body)[0]
            .items
            .iter()
            .filter_map(|item| match item {
                crate::display::DisplayItem::Glyph(glyph) => Some(glyph.y as i32),
                _ => None,
            })
            .collect();
        tops.sort_unstable();
        tops.dedup();
        tops.len()
    };
    let after = "<p><i>x</i><br/>ab<br/>cd</p>";
    assert_eq!(lines("", after), 3);
    // `i` の直後の改行だけを隠す。2 つ目の改行は残る。
    assert_eq!(lines("i + br { display: none }", after), 2);
    let twice = "<p>ab<br/><br/>cd</p>";
    assert_eq!(lines("br + br { display: none }", twice), 2);
    assert_eq!(lines("br ~ br { display: none }", twice), 2);
    assert_eq!(lines("p > :not(br + br) { display: none }", twice), 2);
    let three = "<p>ab<br/>cd<br/>ef</p>";
    for css in [
        "br:first-child { display: none }",
        "br:last-of-type { display: none }",
        "*:nth-of-type(2) { display: none }",
        "br:is(:first-of-type) { display: none }",
    ] {
        assert_eq!(lines(css, three), 2, "{css}");
    }
}

/// 利用者のシートの指定も、本のシートと同じく `<br>` ごとに当たる。
#[test]
fn a_user_rule_about_the_order_of_siblings_picks_each_break_by_itself() {
    let lines = |user: &str| {
        let settings = LayoutSettings {
            user_css: Some(user.into()),
            ..LayoutSettings::default()
        };
        let mut tops: Vec<i32> = Engine::new()
            .session(book("", &["<p>ab<br/><br/>cd</p>"]))
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages[0]
            .items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(glyph) => Some(glyph.y as i32),
                _ => None,
            })
            .collect();
        tops.sort_unstable();
        tops.dedup();
        tops
    };
    let spread = |user: &str| {
        let tops = lines(user);
        (tops.len(), tops[tops.len() - 1] - tops[0])
    };
    let (_, plain) = spread("p { margin: 0 }");
    // 2 つ続く改行の空き行が消える。
    let (count, joined) = spread("p { margin: 0 } br + br { display: none }");
    assert_eq!(count, 2);
    assert!((joined * 2 - plain).abs() <= 1, "{joined} {plain}");
    assert_eq!(
        spread("p { margin: 0 } img + br, br:first-of-type { display: none }").0,
        2
    );
}

/// 隠した `<br>` の前後の空白や改行は 1 つの空白になり、欧文の語はつながらない。空白が無ければ、
/// ブラウザと同じく続けて組む。
#[test]
fn spaces_around_a_hidden_break_keep_words_apart() {
    let words = |body: &str| text(&pages(".x { display: none }", body));
    for body in [
        "<p>ab <br class=\"x\"/> cd</p>",
        "<p>ab<br class=\"x\"/> cd</p>",
        "<p>ab <br class=\"x\"/>cd</p>",
        "<p>ab<br class=\"x\"/>\ncd</p>",
        "<p>ab\n<br class=\"x\"></br>\ncd</p>",
    ] {
        assert_eq!(words(body), "ab cd", "{body}");
    }
    assert_eq!(words("<p>ab<br class=\"x\"/>cd</p>"), "abcd");
}

/// `content-visibility: hidden` の要素は、中身の無い要素と同じに組む。中の指定では戻らない。
#[test]
fn skipped_contents_are_not_laid_out() {
    for css in [
        ".w { content-visibility: hidden }",
        ".w { content-visibility: hidden } \
         .w * { content-visibility: visible; visibility: visible; display: block }",
        ".w { CONTENT-VISIBILITY: HIDDEN } .w::before { content: \"z\" }",
    ] {
        let skipped = pages(css, BOXED);
        assert_eq!(text(&skipped), "ef", "{css}");
        assert_eq!(painted(&skipped), (0, 0), "{css}");
    }
    for css in [
        ".w { content-visibility: visible }",
        ".w { content-visibility: auto }",
    ] {
        assert_eq!(text(&pages(css, BOXED)), "abcdef", "{css}");
    }
    // 自分の字、`br`、一覧の印、擬似要素も中身。
    let body = "<ul><li class=\"w\">a<br/>b</li></ul><p>c</p>";
    let skipped = pages(
        ".w { content-visibility: hidden } .w::after { content: \"z\" }",
        body,
    );
    assert_eq!(text(&skipped), "c");
}

/// 箱の大きさを中身から切り離せない行内の要素には効かない。置き換える要素と行内の箱には効く。
#[test]
fn skipping_does_not_apply_to_inline_boxes() {
    let body = "<p>a<span class=\"w\">b<img src=\"i.png\"/></span>c</p>";
    let hidden = ".w { content-visibility: hidden }";
    assert_eq!(text(&pages(hidden, body)), "abc");
    assert_eq!(painted(&pages(hidden, body)).1, 1);
    for display in ["inline-block", "block"] {
        let css = format!(".w {{ display: {display}; content-visibility: hidden }}");
        assert_eq!(text(&pages(&css, body)), "ac", "{display}");
        assert_eq!(painted(&pages(&css, body)).1, 0, "{display}");
    }
    let image = pages(hidden, "<p>a<img class=\"w\" src=\"i.png\"/>b</p>");
    assert_eq!(painted(&image).1, 0);
}

/// 表のセルは、中身を飛ばしても列の場所を持つ。
#[test]
fn a_cell_with_skipped_contents_keeps_its_column() {
    let body =
        "<table><tr><td class=\"w\">p</td><td>q</td></tr><tr><td>a</td><td>b</td></tr></table>";
    let shown = glyphs(&pages(".w { content-visibility: hidden }", body));
    let left_of = |ch: char| shown.iter().find(|g| g.0 == ch).map(|g| g.2);
    assert_eq!(left_of('p'), None);
    assert_eq!(left_of('q'), left_of('b'));
    assert!(left_of('q') > left_of('a'));
}

/// 検索と読み上げも、飛ばした中身を隠れた字にする。字の位置は変わらない。
#[test]
fn skipped_contents_are_hidden_from_search_and_speech() {
    let settings = LayoutSettings::default();
    let mut session = Engine::new()
        .session(book(
            ".w { content-visibility: hidden }",
            &["<p>ねこ。</p><div class=\"w\"><p>ねこ。</p></div><p class=\"w\">ねこ。</p><p>ねこ。</p>"],
        ))
        .unwrap();
    let options = SearchOptions::default();
    let all = session.search(&settings, "ねこ", &options).unwrap().hits;
    let seen: Vec<_> = all.iter().map(|hit| hit.visibility).collect();
    assert_eq!(
        seen,
        [
            HitVisibility::Visible,
            HitVisibility::Hidden,
            HitVisibility::Hidden,
            HitVisibility::Visible,
        ]
    );
    let spoken: String = session
        .speech_segments(0, &settings, &SpeechOptions::default())
        .unwrap()
        .segments
        .iter()
        .map(|s| s.text.as_str())
        .collect();
    assert_eq!(spoken.matches("ねこ").count(), 2);
}
