//! 固定レイアウトの本の、字を組む口（`fixed_layout_single_page_typeset`）の出方。
#![cfg(feature = "epub")]

mod common;

use common::png_gray1;
use hayate_kumihan::{
    display::{ClipCoord, ClipPath, GradientKind, ImageRendering, Transform},
    formats::Format,
    BookPosition, BookRange, BookSession, CharOffset, Color, ColorScheme, DisplayItem, Engine,
    LayoutSettings, LinePitchMode, LinkTarget, OpenOptions, PageLayout, Rect, TextRange,
    WritingMode,
};
use std::io::Write;

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);
const PAGE_W: f32 = 800.0;
const PAGE_H: f32 = 1200.0;
const WHOLE: Rect = Rect {
    x: 0.0,
    y: 0.0,
    width: PAGE_W,
    height: PAGE_H,
};

/// 1 ページの固定レイアウトの EPUB。`p.png` はページと同じ大きさ、`q.png` は上半分の大きさ。
fn book(head: &str, body: &str) -> Vec<u8> {
    pages_book(head, &[(body, "")])
}

/// ページごとの本文と itemref の `properties` から作る固定レイアウトの EPUB。
fn pages_book(head: &str, pages: &[(&str, &str)]) -> Vec<u8> {
    overlaid_book(head, pages, None)
}

/// [`pages_book`] の 1 ページ目に、`smil` の音声の重ね合わせを付けた本。
fn overlaid_book(head: &str, pages: &[(&str, &str)], smil: Option<&str>) -> Vec<u8> {
    let xhtml = |body: &str| {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>t</title><meta name="viewport" content="width=800, height=1200"/>{head}</head><body>{body}</body></html>"#
        )
    };
    let items: String = (0..pages.len())
        .map(|i| {
            let overlay = match smil {
                Some(_) if i == 0 => r#" media-overlay="s""#,
                _ => "",
            };
            format!(
                r#"<item id="c{i}" href="c{i}.xhtml" media-type="application/xhtml+xml"{overlay}/>"#
            )
        })
        .chain(smil.map(|_| {
            r#"<item id="s" href="s.smil" media-type="application/smil+xml"/>"#.to_string()
        }))
        .collect();
    let refs: String = pages
        .iter()
        .enumerate()
        .map(|(i, (_, props))| format!(r#"<itemref idref="c{i}" properties="{props}"/>"#))
        .collect();
    let opf = format!(
        r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">x</dc:identifier><dc:title>t</dc:title><dc:language>ja</dc:language><meta property="rendition:layout">pre-paginated</meta></metadata><manifest>{items}<item id="p" href="p.png" media-type="image/png"/><item id="q" href="q.png" media-type="image/png"/></manifest><spine>{refs}</spine></package>"#
    );
    let container = r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
    let mut buf = Vec::new();
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
    for (name, data) in [
        (
            "META-INF/container.xml".to_string(),
            container.as_bytes().to_vec(),
        ),
        ("content.opf".to_string(), opf.as_bytes().to_vec()),
        ("p.png".to_string(), png_gray1(800, 1200)),
        ("q.png".to_string(), png_gray1(800, 600)),
    ]
    .into_iter()
    .chain(
        pages
            .iter()
            .enumerate()
            .map(|(i, (body, _))| (format!("c{i}.xhtml"), xhtml(body).into_bytes())),
    )
    .chain(smil.map(|smil| ("s.smil".to_string(), smil.as_bytes().to_vec())))
    {
        zip.start_file(name.as_str(), zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(&data).unwrap();
    }
    zip.finish().unwrap();
    buf
}

fn typeset_with(head: &str, body: &str, change: impl FnOnce(&mut LayoutSettings)) -> PageLayout {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    change(&mut settings);
    let book = OpenOptions::default()
        .open_bytes(&book(head, body), Format::Epub)
        .unwrap();
    let mut session = engine.session(book).unwrap();
    session
        .fixed_layout_single_page_typeset(0, PAGE_W, PAGE_H, &settings)
        .unwrap()
        .expect("page 0")
}

/// テスト用の字体で組むセッションと設定。
fn session_of(head: &str, pages: &[(&str, &str)]) -> (BookSession, LayoutSettings) {
    session_on(&pages_book(head, pages))
}

fn session_on(epub: &[u8]) -> (BookSession, LayoutSettings) {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    let book = OpenOptions::default()
        .open_bytes(epub, Format::Epub)
        .unwrap();
    (engine.session(book).unwrap(), settings)
}

fn typeset(head: &str, body: &str) -> PageLayout {
    typeset_with(head, body, |_| {})
}

/// 相対配置の要素の中の箱が流れに置かれても、要素の背景はその字と後の本文より先に描く。
#[test]
fn the_decoration_of_a_relative_element_is_drawn_under_the_text_in_the_flow() {
    let layout = typeset(
        "<style>body,p,div{margin:0}</style>",
        r#"<p>本</p><div style="position:relative;width:600px;height:420px;background:#eef"><div style="position:absolute;top:10px;left:0;width:300px">外</div></div><p>後</p>"#,
    );
    let items = layout.page.items();
    let at = |c: char| {
        items
            .iter()
            .position(|i| matches!(i, DisplayItem::Glyph(g) if g.source_char() == c))
            .expect("the glyph")
    };
    let background = items
        .iter()
        .position(|i| (i.bounds().height - 420.0).abs() < 0.5)
        .expect("the background");
    assert!(background < at('外') && background < at('後'), "{items:?}");
}

fn glyph(layout: &PageLayout, c: char) -> Rect {
    let found: Vec<Rect> = layout
        .page
        .items()
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) if g.source_char() == c => Some(g.cell()),
            _ => None,
        })
        .collect();
    assert_eq!(found.len(), 1, "{c:?} is drawn once: {found:?}");
    found[0]
}

fn images(layout: &PageLayout) -> Vec<Rect> {
    layout
        .page
        .items()
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Image(i) => Some(i.rect()),
            _ => None,
        })
        .collect()
}

/// 画像を 1 枚置くだけのページは、本文を組まずに画像を配置いっぱいに置く（漫画の出方は変えない）。
#[test]
fn a_page_that_only_shows_one_image_is_placed_as_that_image() {
    let img = r#"<img src="p.png" alt="とても長い代わりの字"/>"#;
    let svg = |inner: &str| {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 800 1200" width="100%" height="100%">{inner}</svg>"#
        )
    };
    let image = r#"<image width="800" height="1200" xlink:href="p.png"/>"#;
    let cases = [
        ("bare", img.to_string()),
        (
            "empty boxes",
            format!(r#"<div>{img}<div class="zoom"><a></a></div></div>"#),
        ),
        ("link", format!(r#"<a href="c0.xhtml">{img}</a>"#)),
        (
            "figure",
            format!("<section><figure><span>{img}</span></figure></section>"),
        ),
        (
            "sized",
            r#"<img src="p.png" width="800" height="1200" style="width:100%"/>"#.to_string(),
        ),
        (
            "hidden text",
            format!(r#"{img}<p style="display: none">よみ</p><p hidden="hidden">よみ</p>"#),
        ),
        ("spaces", format!("<p>&#x3000;{img}&#160;</p>")),
        ("script", format!("{img}<script>var a = 1;</script>")),
        (
            "fallback text",
            format!("{img}<noscript>あ</noscript><video>再生できません</video><object>x</object>"),
        ),
        ("svg", svg(&format!("<title>題</title><g>{image}</g>"))),
        (
            "svg link",
            svg(&format!(
                r#"{image}<a href="c0.xhtml"><rect width="10" height="10" fill-opacity="0"/></a>"#
            )),
        ),
    ];
    for (name, body) in cases {
        let layout = typeset("", &body);
        assert_eq!(layout.page.items().len(), 1, "{name}");
        assert_eq!(images(&layout), [WHOLE], "{name}");
    }
}

/// 画像のほかに字があるページは、字も画像も出す。
#[test]
fn text_over_an_image_is_drawn() {
    let body = r#"<img src="p.png" style="position:absolute;left:0;top:0"/><p style="position:absolute;left:100px;top:200px;margin:0">あ</p>"#;
    let layout = typeset("", body);
    assert_eq!(images(&layout), [WHOLE]);
    assert_eq!(glyph(&layout, 'あ').x, 100.0);
}

#[cfg(feature = "svg")]
#[test]
fn the_text_of_an_svg_page_is_drawn_as_part_of_the_picture() {
    let body = r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 800 1200" width="800" height="1200"><image width="800" height="1200" xlink:href="p.png"/><text x="100" y="200">あ</text></svg>"#;
    let layout = typeset("", body);
    assert_eq!(images(&layout).len(), 1);
    // resvg が描いた 1 枚になる（元の PNG の参照は残らない）。
    let Some(image) = layout.page.items().iter().find_map(|item| match item {
        DisplayItem::Image(image) => Some(image),
        _ => None,
    }) else {
        panic!("an image");
    };
    assert!(image.href().is_none());
}

/// 紙の左上が原点で、設定の余白も本の `@page` の余白も引かない。
#[test]
fn positions_are_measured_from_the_corner_of_the_paper() {
    let head = "<style>@page{margin:50px} body,p{margin:0}</style>";
    let body = r#"<p>ゆ</p><p style="position:absolute;left:100px;top:200px">あ</p>"#;
    let layout = typeset_with(head, body, |s| {
        s.margin = Some(90.0);
        s.margin_left = Some(70.0);
        s.max_line_length = Some(100.0);
        s.letter_spacing = 0.5;
    });
    // 流れの字は紙の左端から。字下げもしない。
    assert_eq!(glyph(&layout, 'ゆ').x, 0.0);
    assert_eq!(glyph(&layout, 'あ').x, 100.0);
}

/// 本が指定していなければ、行は両端に揃えない。
#[test]
fn lines_are_not_justified_unless_the_book_asks() {
    let body =
        r#"<p style="position:absolute;left:0;top:0;width:90px;margin:0">あいうえおかきくけこ</p>"#;
    let layout = typeset("", body);
    assert_eq!(glyph(&layout, 'い').x - glyph(&layout, 'あ').x, 16.0);
}

/// 上下に並べた 2 枚の画像は、合わせて紙の高さでも両方出る。
#[test]
fn two_images_that_fill_the_paper_are_both_shown() {
    let body = r#"<div><img src="q.png"/></div><div><img src="q.png"/></div>"#;
    let layout = typeset("<style>body,div{margin:0}</style>", body);
    let half = |y| Rect {
        x: 0.0,
        y,
        width: 800.0,
        height: 600.0,
    };
    assert_eq!(images(&layout), [half(0.0), half(600.0)]);
}

/// 紙からあふれる本文の後ろに書いた位置指定の箱も、指定の所に出る。
#[test]
fn a_box_written_after_overflowing_text_stays_on_the_page() {
    let long = "<p>いろはにほへと</p>".repeat(80);
    let body =
        format!(r#"{long}<p style="position:absolute;left:300px;top:400px;margin:0">あ</p>"#);
    let layout = typeset("", &body);
    assert_eq!(glyph(&layout, 'あ').x, 300.0);
}

/// 流し込みで読むための色と書字方向の設定は、版面に掛けない。
#[test]
fn reading_colors_and_forced_writing_mode_do_not_change_the_page() {
    let body = r#"<p style="margin:0">あい</p>"#;
    let head = "<style>p{color:#ff0000}</style>";
    let layout = typeset_with(head, body, |s| {
        s.text_color = Some(Color::rgb(255, 255, 255));
        s.background_color = Some(Color::rgb(0, 0, 0));
        s.override_css_color = true;
        s.writing_mode = Some(WritingMode::Vertical);
    });
    let glyphs: Vec<_> = layout
        .page
        .items()
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) => Some(g),
            _ => None,
        })
        .collect();
    assert_eq!(glyphs[0].color(), Color::rgb(255, 0, 0));
    assert_eq!(glyph(&layout, 'あ').y, glyph(&layout, 'い').y);
    assert_eq!(layout.page.background(), None);
    assert_eq!(layout.page.items().len(), 3, "white ground and two glyphs");
}

/// 本の地の色は、ページ全体の背景でなく、紙の大きさの矩形になる。
#[test]
fn the_book_background_covers_only_the_paper() {
    let mut engine = Engine::builder().system_fonts(false).build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    let bytes = book("<style>body{background-color:#000000}</style>", "<p>あ</p>");
    let book = OpenOptions::default()
        .open_bytes(&bytes, Format::Epub)
        .unwrap();
    // 紙より横長の置き場所。左右に余りができる。
    let layout = engine
        .session(book)
        .unwrap()
        .fixed_layout_single_page_typeset(0, 1600.0, 1200.0, &settings)
        .unwrap()
        .unwrap();
    assert_eq!(layout.page.background(), None);
    let DisplayItem::Rect(ground) = &layout.page.items()[0] else {
        panic!("the ground is painted first");
    };
    assert_eq!(ground.color(), Color::rgb(0, 0, 0));
    assert_eq!(ground.rect(), Rect { x: 400.0, ..WHOLE });
}

/// 紙の外に出る字は、紙の矩形で切る。
#[test]
fn what_leaves_the_paper_is_clipped() {
    let body = "<p>いろはにほへと</p>".repeat(80);
    let layout = typeset("<style>body,p{margin:0}</style>", &body);
    let mut outside = 0;
    for item in layout.page.items() {
        let r = item.bounds();
        let clipped = matches!(
            item.effects().clip,
            Some(ClipPath::PageRect { x, y, w, h }) if (x, y, w, h) == (0.0, 0.0, PAGE_W, PAGE_H)
        );
        if r.y + r.height > PAGE_H + 0.5 {
            outside += 1;
            assert!(clipped, "{r:?}");
        } else {
            assert!(!clipped, "{r:?}");
        }
    }
    assert!(outside > 0);
}

/// 行の高さは本の `line-height` で、字は行の箱の中央に置く。
#[test]
fn lines_follow_the_line_height_of_the_book() {
    let block = |size: u32, line: u32, top: u32, text: &str| {
        format!(
            r#"<p style="position:absolute;left:0;top:{top}px;margin:0;font-size:{size}px;line-height:{line}px">{text}</p>"#
        )
    };
    let body = [
        block(40, 80, 100, "あ<br/>い"),
        block(64, 64, 500, "う"),
        block(12, 12, 700, "え"),
    ]
    .concat();
    let layout = typeset("", &body);
    let near = |got: f32, want: f32| assert!((got - want).abs() < 0.1, "{got} != {want}");
    near(glyph(&layout, 'あ').y, 120.0);
    near(glyph(&layout, 'い').y, 200.0);
    near(glyph(&layout, 'う').y, 500.0);
    near(glyph(&layout, 'え').y, 700.0);
}

/// `line-height` を書かない本は、流し込みの本の 1.8 でなく CSS の `normal` で積む。
#[test]
fn lines_without_a_line_height_are_not_spread_out() {
    let body = r#"<p style="margin:0;font-size:40px">あ<br/>い</p>"#;
    let layout = typeset("", body);
    let step = glyph(&layout, 'い').y - glyph(&layout, 'あ').y;
    assert!((step - 48.0).abs() < 0.1, "{step}");
}

/// 画像を並べるだけの SVG は、絵 1 枚に描かずに、元の画像をそれぞれの位置に置く。
#[cfg(feature = "svg")]
#[test]
fn an_svg_of_images_keeps_the_original_images() {
    let body = r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 800 1200" width="800" height="1200"><image width="800" height="600" xlink:href="q.png"/><g transform="translate(0,600)"><image width="800" height="600" xlink:href="q.png"/></g></svg>"#;
    let layout = typeset("<style>body{margin:0}</style>", body);
    let placed: Vec<_> = layout
        .page
        .items()
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Image(i) => Some((i.rect(), i.href(), i.image().width())),
            _ => None,
        })
        .collect();
    let half = |y| Rect {
        x: 0.0,
        y,
        width: 800.0,
        height: 600.0,
    };
    assert_eq!(
        placed,
        [
            (half(0.0), Some("q.png"), 800),
            (half(600.0), Some("q.png"), 800)
        ]
    );
}

/// 章の `<base href>` があっても、SVG の中の画像は土台から引いて、本の中の名前で置く。
#[cfg(feature = "svg")]
#[test]
fn an_svg_of_images_is_opened_from_the_base_of_the_chapter() {
    // `../q.png` は章の場所からでは本の外になり、土台の `sub/` からたどると引ける。
    let body = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 800 1200" width="800" height="1200"><image width="800" height="600" href="../q.png"/></svg>"#;
    // 本文の字があるので、画像だけのページではなく、字を組むページになる。
    let body = format!("{body}<p>あ</p>");
    let layout = typeset(r#"<base href="sub/"/><style>body{margin:0}</style>"#, &body);
    let placed: Vec<_> = layout
        .page
        .items()
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Image(i) => Some((i.href(), i.image().width())),
            _ => None,
        })
        .collect();
    assert_eq!(placed, [(Some("q.png"), 800)]);
}

/// 紙のページにも行がある。行の箱は CSS の line-height の高さで隙間なく並び、キャレットは
/// 字のマスの端に立つ。
#[test]
fn a_typeset_page_has_its_lines_and_carets() {
    let body = r#"<p style="position:absolute;left:0;top:100px;margin:0;font-size:20px;line-height:40px">あい<br/>うえ</p>"#;
    let layout = typeset("", body);
    let near = |got: f32, want: f32| assert!((got - want).abs() < 0.1, "{got} != {want}");
    let lines = layout.page.lines();
    assert_eq!(lines.len(), 2, "{lines:?}");
    near(lines[0].rect().y, 100.0);
    near(lines[0].rect().height, 40.0);
    near(lines[1].rect().y, 140.0);
    near(lines[1].rect().height, 40.0);
    assert_eq!(lines[1].range().chapter_index(), 0);
    let at = |n| hayate_kumihan::BookPosition::new(0, hayate_kumihan::CharOffset::new(n));
    let caret = layout.page.caret_rect(at(1)).expect("caret");
    near(caret.x, glyph(&layout, 'い').x);
    let second = glyph(&layout, 'え');
    let caret = layout.page.caret_rect_on(&lines[1], at(5)).expect("caret");
    near(caret.x, second.x + second.width);
}

/// 紙をはみ出す行の箱は紙で切り、全部が紙の外の行は持たない。
#[test]
fn line_boxes_are_cut_to_the_paper() {
    let block = |left: u32, top: u32, text: &str| {
        format!(
            r#"<p style="position:absolute;left:{left}px;top:{top}px;width:200px;margin:0;font-size:20px;line-height:40px">{text}</p>"#
        )
    };
    let body = [block(700, 1180, "あ"), block(900, 100, "い")].concat();
    let layout = typeset("", &body);
    let lines = layout.page.lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    let r = lines[0].rect();
    assert!(
        (r.x + r.width - PAGE_W).abs() < 0.1 && (r.y + r.height - PAGE_H).abs() < 0.1,
        "{r:?}"
    );
}

/// 紙を超えた流れは作らないので、大量の画像の後ろに flex や段組があっても終わる。
#[test]
fn flow_past_the_paper_is_not_built() {
    let images_ = r#"<img src="p.png"/>"#.repeat(2000);
    let body = format!(
        r#"{images_}<div style="display:flex"><p>あ</p></div><div style="column-count:2"><p>い</p></div>"#
    );
    let layout = typeset("", &body);
    assert!(images(&layout).len() <= 2, "{}", images(&layout).len());
    assert!(layout.page.items().len() <= 3);
}

/// flex の寄せは、紙の長さに対して解く。
#[test]
fn flex_alignment_is_resolved_against_the_paper() {
    let layout = typeset(
        "",
        r#"<div style="display:flex;flex-direction:column;justify-content:center;height:100vh"><p style="margin:0">あ</p></div>"#,
    );
    let at = glyph(&layout, 'あ');
    assert!(
        (at.y + at.height / 2.0 - PAGE_H / 2.0).abs() < 12.0,
        "{at:?}"
    );
}

/// 外の CSS で紙の外へ隠した字は、画像をずらさず、出力にも残らない。
#[test]
fn text_pushed_off_the_paper_leaves_the_image_in_place() {
    let head =
        r#"<style>body{margin:0}img{display:block}p{position:absolute;left:-9999px}</style>"#;
    let layout = typeset(head, r#"<img src="p.png"/><p>よみ</p>"#);
    assert_eq!(images(&layout), [WHOLE]);
    assert!(layout
        .page
        .items()
        .iter()
        .all(|item| !matches!(item, DisplayItem::Glyph(_))));
}

/// 本が地の色を書かないページは、白い紙になる。`html` の色は `body` より先に使う。
#[test]
fn the_paper_is_white_unless_the_book_says_otherwise() {
    let ground = |head: &str| {
        typeset(head, "<p>あ</p>")
            .page
            .items()
            .iter()
            .find_map(|item| match item {
                DisplayItem::Rect(r) if r.rect() == WHOLE => Some(r.color()),
                _ => None,
            })
    };
    assert_eq!(ground(""), Some(Color::WHITE));
    let only_body = typeset("<style>body{background:#00ff00}</style>", "");
    assert!(only_body
        .page
        .items()
        .iter()
        .any(|item| matches!(item, DisplayItem::Rect(r) if r.color() == Color::rgb(0, 255, 0))));
    let both = "<style>html{background:#ff0000}body{background:#0000ff}</style>";
    assert_eq!(ground(both), Some(Color::rgb(255, 0, 0)));
}

/// 長さで書いた `line-height` は、字の大きさの違う子にもその長さで継ぐ。`%` と `em` も長さに
/// してから継ぎ、数は倍率のまま継ぐ。
#[test]
fn a_length_line_height_is_inherited_as_a_length() {
    for (name, parent, step) in [
        ("px", "line-height:24px", 24.0),
        ("percent", "line-height:150%", 30.0),
        ("em", "line-height:1.5em", 30.0),
        ("number", "line-height:1.5", 60.0),
        ("shorthand", "font:20px/24px serif", 24.0),
    ] {
        let layout = typeset(
            "",
            &format!(
                r#"<div style="font-size:20px;{parent}"><p style="margin:0;font-size:40px">あ<br/>い</p></div>"#
            ),
        );
        let got = glyph(&layout, 'い').y - glyph(&layout, 'あ').y;
        assert!((got - step).abs() < 0.5, "{name}: {got}");
    }
}

/// 行の高さは、行の字が小さくても、ブロックの字の大きさの分より低くならない。
#[test]
fn small_text_does_not_lower_the_line_of_its_block() {
    let span = r#"<span style="font-size:10px">"#;
    let layout = typeset(
        "",
        &format!(r#"<p style="margin:0;font-size:20px">{span}あ</span><br/>{span}い</span></p>"#),
    );
    let got = glyph(&layout, 'い').y - glyph(&layout, 'あ').y;
    assert!((got - 24.0).abs() < 0.5, "{got}");
}

/// SVG の図形か `foreignObject` があるページは、画像だけの道にしない。
#[cfg(feature = "svg")]
#[test]
fn a_page_with_drawn_shapes_is_typeset() {
    let svg = |inner: &str| {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 800 1200"><image width="800" height="1200" xlink:href="p.png"/>{inner}</svg>"#
        )
    };
    for inner in [
        r#"<rect width="10" height="10"/>"#,
        r#"<g><path d="M0 0L9 9"></path></g>"#,
        r#"<foreignObject width="10" height="10"/>"#,
    ] {
        let layout = typeset("", &svg(inner));
        let items = layout.page.items();
        assert!(items.len() > 1, "{inner}: {}", items.len());
    }
    let hidden = r#"<defs><rect width="10" height="10"/></defs>"#;
    assert_eq!(typeset("", &svg(hidden)).page.items().len(), 1);
}

/// 紙の版面と流し込みは UA の既定が違うので、片方で解析した CSS をもう片方が使わない。
#[test]
fn a_typeset_page_does_not_change_how_the_chapter_flows() {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    let bytes = book("<style>i{color:red}</style>", "<p>あ</p><p>い</p>");
    let flow = |typeset_first: bool| {
        let book = OpenOptions::default()
            .open_bytes(&bytes, Format::Epub)
            .unwrap();
        let mut session = engine.session(book).unwrap();
        if typeset_first {
            session
                .fixed_layout_single_page_typeset(0, PAGE_W, PAGE_H, &settings)
                .unwrap()
                .expect("page 0");
        }
        let page = session
            .layout_chapter_scroll(0, &settings, hayate_kumihan::ScrollMode::Flow)
            .unwrap()
            .page;
        page.items()
            .iter()
            .map(|item| item.bounds())
            .collect::<Vec<_>>()
    };
    assert_eq!(flow(true), flow(false));
}

/// 画像の縦横比がページと違うときは、比を保って中央に置く。比が同じ画像は紙いっぱいのまま。
#[test]
fn an_image_only_page_keeps_the_aspect_ratio_of_the_image() {
    let svg = |attr: &str, href: &str| {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 800 1200" {attr}><image width="800" height="1200" {attr} xlink:href="{href}"/></svg>"#
        )
    };
    let centered = Rect {
        x: 0.0,
        y: 300.0,
        width: PAGE_W,
        height: 600.0,
    };
    for (name, body, expected) in [
        ("same ratio", r#"<img src="p.png"/>"#.to_string(), WHOLE),
        ("img", r#"<img src="q.png"/>"#.to_string(), centered),
        (
            "one side",
            r#"<img src="q.png" style="width:100%"/>"#.to_string(),
            centered,
        ),
        (
            "both sides",
            r#"<img src="q.png" style="width:100%;height:100%"/>"#.to_string(),
            WHOLE,
        ),
        (
            "both attributes",
            r#"<img src="q.png" width="800" height="1200"/>"#.to_string(),
            WHOLE,
        ),
        (
            "contain",
            r#"<img src="q.png" style="width:100%;height:100%;object-fit:contain"/>"#.to_string(),
            centered,
        ),
        (
            "none elsewhere",
            format!(r#"<!-- preserveAspectRatio="none" -->{}"#, svg("", "q.png")),
            centered,
        ),
        ("svg", svg("", "q.png"), centered),
        (
            "svg none",
            svg(r#"preserveAspectRatio="none""#, "q.png"),
            WHOLE,
        ),
    ] {
        assert_eq!(images(&typeset("", &body)), [expected], "{name}");
    }
}

/// `body` の余白を書かない本は、ブラウザーの既定（`body` は 8px、`p` は上下 1em）で置く。
/// 隣り合う余白は重ね、位置指定の箱は紙を基準にする。
#[test]
fn default_margins_are_those_of_a_browser() {
    let body =
        r#"<p>あ</p><p>い</p><p style="position:absolute;left:100px;top:200px;margin:0">う</p>"#;
    let layout = typeset("", body);
    let (first, second) = (glyph(&layout, 'あ'), glyph(&layout, 'い'));
    assert_eq!(first.x, 8.0);
    // 1 行は 16px の 1.2 倍。最初の行は `p` の余白 16px（`body` の 8px と重ねる）の下。
    assert!((first.y - (16.0 + 1.6)).abs() < 1.0, "{}", first.y);
    assert!(
        (second.y - first.y - (19.2 + 16.0)).abs() < 0.5,
        "{}",
        second.y - first.y
    );
    assert_eq!(glyph(&layout, 'う').x, 100.0);
    let none = typeset("<style>body,p{margin:0}</style>", "<p>あ</p>");
    assert_eq!(glyph(&none, 'あ').x, 0.0);
}

/// 行内の要素が自分の `line-height` を持つ行は、その高さまで広がる。
#[test]
fn an_inline_line_height_widens_the_line() {
    let layout = typeset(
        "",
        r#"<p style="margin:0;line-height:20px">あ<span style="line-height:50px">い</span><br/>う</p>"#,
    );
    let got = glyph(&layout, 'う').y - glyph(&layout, 'あ').y;
    assert!((got - 35.0).abs() < 0.5, "{got}");
}

/// 外の CSS で字を隠した漫画は、ブラウザーと同じ見た目になる。画像の幅か高さを 100% にすれば紙
/// いっぱい、指定が無ければ元の大きさで出る。
#[test]
fn hidden_text_over_a_comic_keeps_the_size_the_book_asks_for() {
    let layout_of = |rule: &str, src: &str| {
        let head = format!("<style>body{{margin:0}}p{{display:none}}{rule}</style>");
        images(&typeset(
            &head,
            &format!(r#"<img src="{src}"/><p>よみ</p>"#),
        ))
    };
    assert_eq!(layout_of("img{width:100%}", "p.png"), [WHOLE]);
    assert_eq!(layout_of("img{height:100%}", "p.png"), [WHOLE]);
    assert_eq!(layout_of("img{width:100%;height:100%}", "q.png"), [WHOLE]);
    let natural = Rect {
        x: 0.0,
        y: 0.0,
        width: 800.0,
        height: 600.0,
    };
    assert_eq!(layout_of("", "q.png"), [natural]);
}

/// 見開きの 2 ページとも字のページは、それぞれの紙に地の色と字を置き、隣へ出ない。
#[test]
fn a_spread_of_two_text_pages_keeps_each_page_on_its_own_paper() {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    let head = "<style>body,p{margin:0}.a{background:#ff0000}.b{background:#0000ff}</style>";
    let bytes = pages_book(
        head,
        &[
            (r#"<div class="a"><p>あ</p></div>"#, "page-spread-left"),
            (r#"<div class="b"><p>い</p></div>"#, "page-spread-right"),
        ],
    );
    let book = OpenOptions::default()
        .open_bytes(&bytes, Format::Epub)
        .unwrap();
    let spreads =
        hayate_kumihan::fixed_layout::fixed_layout_spreads(&book, 2.0 * PAGE_W, PAGE_H, false);
    assert_eq!(spreads.len(), 1);
    let mut session = engine.session(book).unwrap();
    let layout = session
        .fixed_layout_spread_page_typeset(&spreads[0], 2.0 * PAGE_W, PAGE_H, &settings)
        .unwrap();
    let (left, right) = (glyph(&layout, 'あ'), glyph(&layout, 'い'));
    assert!(left.x + left.width <= PAGE_W, "{left:?}");
    assert!(right.x >= PAGE_W, "{right:?}");
    // 行は、どちらの章の物かが分かる。
    let chapters: Vec<_> = layout
        .page
        .lines()
        .iter()
        .map(|l| (l.range().chapter_index(), l.rect().x >= PAGE_W))
        .collect();
    assert_eq!(chapters, [(0, false), (1, true)]);
    // 紙の白と、本が塗った箱は、どれも自分の紙の中にある。
    let rects: Vec<_> = layout
        .page
        .items()
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Rect(r) => Some((r.rect(), r.color())),
            _ => None,
        })
        .collect();
    assert!(rects
        .iter()
        .all(|(r, _)| r.x + r.width <= PAGE_W || r.x >= PAGE_W));
    for (color, page_x) in [
        (Color::rgb(255, 0, 0), 0.0),
        (Color::rgb(0, 0, 255), PAGE_W),
    ] {
        assert!(rects.iter().any(|(r, c)| *c == color && r.x == page_x));
    }
}

/// 流し込みと指定した項目は、紙に切らずに 1 ページ目を出し、章として見分けて組める。
#[test]
fn the_color_scheme_reaches_the_sheet_and_the_reflowable_first_page() {
    let head =
        "<style>p{color:#000000}@media (prefers-color-scheme:dark){p{color:#ff0000}}</style>";
    let bytes = pages_book(
        head,
        &[
            ("<p>あ</p>", ""),
            ("<p>い</p>", "rendition:layout-reflowable"),
        ],
    );
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let settings = LayoutSettings::default()
        .with_font_family(font.families[0].clone())
        .with_color_scheme(ColorScheme::Dark);
    let book = OpenOptions::default()
        .open_bytes(&bytes, Format::Epub)
        .unwrap();
    let mut session = engine.session(book).unwrap();
    for index in 0..2 {
        let layout = session
            .fixed_layout_single_page_typeset(index, PAGE_W, PAGE_H, &settings)
            .unwrap()
            .expect("a page");
        let colors: Vec<Color> = layout
            .page
            .items()
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(run) => Some(run.color()),
                _ => None,
            })
            .collect();
        assert!(!colors.is_empty(), "page {index}");
        assert!(
            colors.iter().all(|&c| c == Color::rgb(255, 0, 0)),
            "page {index}: {colors:?}"
        );
    }
}

#[test]
fn a_reflowable_item_of_a_mixed_book_is_a_chapter() {
    let body = "<p>いろはにほへと</p>".repeat(200);
    let bytes = pages_book(
        "",
        &[("<p>あ</p>", ""), (&body, "rendition:layout-reflowable")],
    );
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    let book = OpenOptions::default()
        .open_bytes(&bytes, Format::Epub)
        .unwrap();
    let mut session = engine.session(book).unwrap();
    let layout = session
        .fixed_layout_single_page_typeset(1, PAGE_W, PAGE_H, &settings)
        .unwrap()
        .expect("page 1");
    // 1 枚目は出る。項目が流し込みであることはアプリから見分けられ、章は全部組める。
    assert!(!layout.page.items().is_empty());
    assert!(!session.book().fixed_layout_pages()[0].is_reflowable());
    let fixed = &session.book().fixed_layout_pages()[1];
    assert!(fixed.is_reflowable());
    let chapter_index = fixed.chapter_index.unwrap();
    let chapter = session.layout_chapter(chapter_index, &settings).unwrap();
    assert!(chapter.pages.len() > 1);
}

/// 表のセルと flex・grid の項目の行も、本の `line-height` で積む。
#[test]
fn lines_in_cells_and_flex_items_follow_the_line_height() {
    let text = "あ".repeat(30);
    let head =
        "<style>body,div,table,td{margin:0;padding:0;font-size:100px;line-height:150px}</style>";
    for body in [
        format!("<table><tr><td>{text}</td></tr></table>"),
        format!(r#"<div style="display:flex"><div>{text}</div></div>"#),
        format!(r#"<div style="display:grid"><div>{text}</div></div>"#),
    ] {
        let layout = typeset(head, &body);
        let mut tops: Vec<f32> = layout
            .page
            .items()
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) => Some(g.cell().y),
                _ => None,
            })
            .collect();
        tops.sort_by(f32::total_cmp);
        tops.dedup_by(|a, b| (*a - *b).abs() < 0.5);
        assert!(tops.len() > 2, "{body}");
        let step = tops[1] - tops[0];
        assert!((step - 150.0).abs() < 0.5, "{step} {body}");
    }
}

/// 変形で紙の外へ出る項目は、切るか落とす。
#[test]
fn what_a_transform_moves_off_the_paper_is_clipped() {
    let head = "<style>body,div{margin:0;padding:0}</style>";
    let letter = |shift: &str| {
        let body = format!(r#"<div style="transform:translate({shift},0)">あ</div>"#);
        typeset(head, &body)
            .page
            .items()
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(_) => Some(matches!(
                    item.effects().clip,
                    Some(ClipPath::PageRect { .. })
                )),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(letter("100px"), [false]);
    assert_eq!(letter("790px"), [true]);
    assert_eq!(letter("-500px"), [] as [bool; 0]);
}

/// 字のページの位置は、字の番号・CFI・検索・点のあいだを往復する。
#[test]
fn a_position_on_a_text_page_goes_round_trip() {
    use hayate_kumihan::{
        fixed_layout::fixed_layout_spreads,
        search::{search_book, SearchOptions},
        BookPosition, ChapterRange, CharOffset, TextRange,
    };
    let data = pages_book("", &[("<p>あいうえお</p>", ""), ("<p>かきくけこ</p>", "")]);
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    let book = OpenOptions::default()
        .open_bytes(&data, Format::Epub)
        .unwrap();
    let spreads = fixed_layout_spreads(&book, PAGE_W * 2.0, PAGE_H, false);
    let mut session = engine.session(book).unwrap();
    let whole = |chapter| {
        ChapterRange::new(
            chapter,
            TextRange::new(CharOffset::new(0), CharOffset::new(5)),
        )
    };
    for (index, letter, word) in [(0, 'う', "うえ"), (1, 'く', "くけ")] {
        let laid = session
            .fixed_layout_single_page_typeset(index, PAGE_W, PAGE_H, &settings)
            .unwrap()
            .unwrap();
        let page = &laid.page;
        assert_eq!(page.range(), whole(index));
        let cell = glyph(&laid, letter);
        let at = page
            .position_at_point(cell.x + cell.width * 0.25, cell.y + cell.height * 0.25)
            .expect("a caret");
        assert_eq!(at, BookPosition::new(index, CharOffset::new(2)));
        let rects = page.rects_for_range(ChapterRange::new(
            index,
            TextRange::new(at.char_offset, CharOffset::new(3)),
        ));
        assert!(
            rects.iter().any(|r| {
                let (x, y) = (cell.x + cell.width * 0.5, cell.y + cell.height * 0.5);
                x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height
            }),
            "{rects:?} {cell:?}"
        );
        let cfi = session.book().cfi_for_position(at).unwrap().expect("a CFI");
        assert_eq!(session.book().resolve_cfi(&cfi).unwrap(), at);
        let hits = search_book(session.book(), word, &SearchOptions::default())
            .unwrap()
            .hits;
        assert_eq!(hits[0].position(), at);
    }
    let spread = session
        .fixed_layout_spread_page_typeset(&spreads[0], PAGE_W * 2.0, PAGE_H, &settings)
        .unwrap()
        .page;
    // 章の違う 2 ページを合わせた見開きは、範囲が空。
    assert!(spread.range().range().is_empty(), "{:?}", spread.range());

    // 画像だけのページと字のページの見開きは、字のページの章の全体。
    let data = pages_book(
        "",
        &[(r#"<img src="p.png"/>"#, ""), ("<p>かきくけこ</p>", "")],
    );
    let book = OpenOptions::default()
        .open_bytes(&data, Format::Epub)
        .unwrap();
    let spreads = fixed_layout_spreads(&book, PAGE_W * 2.0, PAGE_H, false);
    let mut session = engine.session(book).unwrap();
    let spread = session
        .fixed_layout_spread_page_typeset(&spreads[0], PAGE_W * 2.0, PAGE_H, &settings)
        .unwrap()
        .page;
    assert_eq!(spread.range(), whole(1));
}

/// 画像 1 枚のページの引き伸ばしは、読む配色で本の CSS を解いて決める。配色を替えても前の答えを
/// 使わない。
#[test]
fn a_one_image_page_is_stretched_by_the_css_of_the_reading_colors() {
    let head = "<style>@media (prefers-color-scheme: dark){img{width:100%;height:100%}}</style>";
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let book = OpenOptions::default()
        .open_bytes(&book(head, r#"<img src="q.png"/>"#), Format::Epub)
        .unwrap();
    let mut session = engine.session(book).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    let contained = Rect::new(0.0, 300.0, PAGE_W, 600.0);
    for (scheme, want) in [
        (ColorScheme::Light, contained),
        (ColorScheme::Dark, WHOLE),
        (ColorScheme::Light, contained),
    ] {
        settings.color_scheme = scheme;
        let layout = session
            .fixed_layout_single_page_typeset(0, PAGE_W, PAGE_H, &settings)
            .unwrap()
            .expect("page 0");
        assert_eq!(images(&layout), [want], "{scheme:?}");
    }
}

/// 画像 1 枚だけのページの画像にも、本の `image-rendering` が当たる。
#[test]
fn a_one_image_page_follows_the_image_rendering_of_the_book() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 800 1200"><image width="800" height="1200" xlink:href="p.png"/></svg>"#;
    let pixelated = "<style>img, svg { image-rendering: pixelated }</style>";
    for (head, body, want) in [
        ("", r#"<img src="p.png"/>"#, ImageRendering::Auto),
        (
            pixelated,
            r#"<img src="p.png"/>"#,
            ImageRendering::Pixelated,
        ),
        (
            "",
            r#"<img src="p.png" style="image-rendering: pixelated"/>"#,
            ImageRendering::Pixelated,
        ),
        (pixelated, svg, ImageRendering::Pixelated),
        (
            "<style>body { image-rendering: pixelated }</style>",
            r#"<img src="p.png"/>"#,
            ImageRendering::Pixelated,
        ),
    ] {
        let layout = typeset(head, body);
        let got: Vec<_> = layout.page.images().map(|i| i.image_rendering()).collect();
        assert_eq!(got, [want], "{head} {body}");
    }
}

#[test]
fn a_display_formula_wider_than_the_sheet_is_shrunk_onto_it() {
    let formula = format!(
        r#"<math xmlns="http://www.w3.org/1998/Math/MathML" display="block"><mn>{}</mn></math>"#,
        "2".repeat(100)
    );
    let layout = typeset("", &format!("<p>あ</p>{formula}<p>い</p>"));
    let cells: Vec<Rect> = layout
        .page
        .items()
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) if g.source_char() == '2' => Some(g.cell()),
            _ => None,
        })
        .collect();
    assert_eq!(cells.len(), 100);
    assert!(cells
        .iter()
        .all(|c| c.x >= 0.0 && c.x + c.width <= PAGE_W + 0.5 && (c.y - cells[0].y).abs() < 0.5));
    assert!(glyph(&layout, 'い').y > cells[0].y);
}

/// 800×1200 のページの左上に置いた 400×200 の箱の、画素を塗る項目。
fn positioned_box(style: &str) -> PageLayout {
    typeset(
        "",
        &format!(
            r#"<div style="position:absolute;left:0;top:0;width:400px;height:200px;{style}">口</div>"#
        ),
    )
}

#[test]
fn background_positions_read_lengths_and_edge_offsets() {
    let at = |position: &str| {
        let layout = positioned_box(&format!(
            "background-image:url(p.png);background-size:80px 40px;background-repeat:no-repeat;background-position:{position}"
        ));
        let found = images(&layout);
        assert_eq!(found.len(), 1, "{position}: {found:?}");
        (found[0].x, found[0].y)
    };
    assert_eq!(at("10px 20px"), (10.0, 20.0));
    assert_eq!(at("-10px 0"), (-10.0, 0.0));
    assert_eq!(at("right 10px bottom 20px"), (310.0, 140.0));
    assert_eq!(at("bottom 20px left 10px"), (10.0, 140.0));
    assert_eq!(at("center right"), (320.0, 80.0));
    assert_eq!(at("top left"), (0.0, 0.0));
    assert_eq!(at("50px"), (50.0, 80.0));
    assert_eq!(at("calc(100% - 30px) 25%"), (290.0, 40.0));
    // 読めない値は宣言ごと捨てる（初期値の左上のまま）。
    assert_eq!(at("10px left"), (0.0, 0.0));
    assert_eq!(at("left right"), (0.0, 0.0));
    assert_eq!(at("10px 20px;background-position:top 5px"), (10.0, 20.0));
}

#[test]
fn gradient_and_clip_centers_read_lengths() {
    let center = |layout: &PageLayout| {
        layout.page.items().iter().find_map(|item| match item {
            DisplayItem::Rect(r) => r.effects().gradient.as_ref().map(|g| g.kind),
            _ => None,
        })
    };
    let layout = positioned_box("background-image:radial-gradient(circle at 100px 50px,#000,#fff)");
    let Some(GradientKind::Radial { cx, cy, .. }) = center(&layout) else {
        panic!("no radial gradient");
    };
    assert_eq!((cx, cy), (0.25, 0.25));
    let layout = positioned_box(
        "background-image:radial-gradient(circle at right 100px bottom 50px,#000,#fff)",
    );
    let Some(GradientKind::Radial { cx, cy, .. }) = center(&layout) else {
        panic!("no radial gradient");
    };
    assert_eq!((cx, cy), (0.75, 0.75));
    let clip = |shape: &str| {
        let layout = positioned_box(&format!("background:#000;clip-path:{shape}"));
        layout
            .page
            .items()
            .iter()
            .find_map(|item| match item {
                DisplayItem::Rect(r) => r.effects().clip.clone(),
                _ => None,
            })
            .expect("a clip")
    };
    let px = |value| ClipCoord {
        value,
        percent: false,
    };
    let ClipPath::Circle { cx, cy, .. } = clip("circle(10px at 10px 20px)") else {
        panic!("not a circle");
    };
    assert_eq!((cx, cy), (px(10.0), px(20.0)));
    let ClipPath::Ellipse { cx, cy, .. } = clip("ellipse(10px 10px at right 10px bottom 20px)")
    else {
        panic!("not an ellipse");
    };
    assert_eq!((cx.resolve(400.0), cy.resolve(200.0)), (390.0, 180.0));
}

#[test]
fn transform_origins_read_lengths() {
    let translation = |origin: &str| {
        let layout = typeset(
            "",
            &format!(
                r#"<div style="position:absolute;left:0;top:0;width:400px;height:200px;background:#000;transform:scale(0.5);transform-origin:{origin}">口</div>"#
            ),
        );
        layout
            .page
            .items()
            .iter()
            .find_map(|item| match item {
                DisplayItem::Rect(r) if r.rect().width == 400.0 => r.effects().transform,
                _ => None,
            })
            .expect("a transform")
    };
    let moved = |x: f32, y: f32| Transform([0.5, 0.0, 0.0, 0.5, x * 0.5, y * 0.5]);
    assert_eq!(translation("0 0"), moved(0.0, 0.0));
    assert_eq!(translation("100px 40px 5px"), moved(100.0, 40.0));
    assert_eq!(translation("top left"), moved(0.0, 0.0));
    assert_eq!(
        translation("0 0;transform-origin:top 10px"),
        moved(0.0, 0.0)
    );
    assert_eq!(
        translation("0 0;transform-origin:left 10px top 5px"),
        moved(0.0, 0.0)
    );
}

#[test]
fn object_positions_read_lengths() {
    let placed = |position: &str| {
        let layout = typeset(
            "",
            &format!(
                r#"<p>あ</p><img src="p.png" style="position:absolute;left:0;top:0;width:400px;height:300px;object-fit:contain;object-position:{position}"/>"#
            ),
        );
        let found = images(&layout);
        assert_eq!(found.len(), 1, "{found:?}");
        found[0].x
    };
    assert_eq!(placed("0 0"), 0.0);
    assert_eq!(placed("right 10px top 0"), 190.0);
    assert_eq!(placed("30px 0"), 30.0);
}

#[test]
fn a_transform_on_the_body_or_the_root_scales_the_whole_sheet() {
    let corner = |layout: &PageLayout, c: char| -> (f32, f32) {
        layout
            .page
            .items()
            .iter()
            .find_map(|item| match item {
                DisplayItem::Glyph(g) if g.source_char() == c => {
                    let cell = g.cell();
                    let at = g.effects().transform.map_or((0.0, 0.0), |m| {
                        let p = m.apply((0.0, 0.0));
                        (p.x, p.y)
                    });
                    Some((cell.x + at.0, cell.y + at.1))
                }
                _ => None,
            })
            .expect("the glyph")
    };
    let body =
        r#"<div style="position:absolute;left:200px;top:400px">口</div><p style="margin:0">字</p>"#;
    let plain = typeset("", body);
    for selector in ["body", "html"] {
        let head =
            format!("<style>{selector}{{transform:scale(0.5);transform-origin:0 0}}</style>");
        let scaled = typeset(&head, body);
        for c in ['口', '字'] {
            let (before, after) = (corner(&plain, c), corner(&scaled, c));
            // `body` の原点は余白の内側の角。
            let origin = if selector == "body" { 8.0 } else { 0.0 };
            let expected = |v: f32| origin + (v - origin) * 0.5;
            assert!(
                (after.0 - expected(before.0)).abs() < 0.5
                    && (after.1 - expected(before.1)).abs() < 0.5,
                "{selector} {c}: {before:?} {after:?}"
            );
        }
    }
    // 子の `transform` は `body` の内側で当たる。
    let moved = typeset(
        "<style>body{margin:0;transform:scale(0.5);transform-origin:0 0}</style>",
        r#"<div style="position:absolute;left:0;top:0;transform:translate(100px,0)">口</div>"#,
    );
    assert!((corner(&moved, '口').0 - 50.0).abs() < 0.5);
}

/// 静的な位置の絶対配置の箱は、祖先の余白に加えて、箱自身の余白の分も内へ寄る。
#[test]
fn an_absolute_box_at_its_static_position_keeps_its_own_margin() {
    let body = r#"<div style="margin-left:100px"><p style="position:absolute;margin:20px 0 0 30px">あ</p></div>"#;
    let layout = typeset("<style>body{margin:0}</style>", body);
    let at = glyph(&layout, 'あ');
    assert!((at.x - 130.0).abs() < 0.5, "{at:?}");
    assert!((at.y - (20.0 + 1.6)).abs() < 1.0, "{at:?}");
}

/// 縦組みの紙でも、静的な位置の絶対配置の箱は、自身の右の余白の分だけ左へ寄る。
#[test]
fn an_absolute_box_on_a_vertical_page_keeps_its_own_margin() {
    let body = r#"<p style="position:absolute;margin:0 30px 0 0">あ</p>"#;
    let layout = typeset(
        "<style>body{margin:0;writing-mode:vertical-rl}</style>",
        body,
    );
    let at = glyph(&layout, 'あ');
    let bare = typeset(
        "<style>body{margin:0;writing-mode:vertical-rl}</style>",
        r#"<p style="position:absolute;margin:0">あ</p>"#,
    );
    let bare = glyph(&bare, 'あ');
    assert!((bare.x - at.x - 30.0).abs() < 0.5, "{at:?} {bare:?}");
}

/// 大きさが CSS で決まる `relative`・`transform` の祖先の中の位置指定の箱は、祖先を基準に置いて、
/// 祖先の変形を掛ける（紙の大きさの 20 倍で組んで 1/20 に縮める形）。
#[test]
fn a_box_in_a_scaled_wrapper_is_placed_from_the_wrapper() {
    let body = r#"<div style="position:relative;width:16000px;height:24000px;transform:scale(0.05);transform-origin:0 0"><p style="position:absolute;left:2000px;top:4000px;margin:0;font-size:320px;line-height:320px">あ</p></div>"#;
    let layout = typeset("<style>body{margin:0}</style>", body);
    let item = layout
        .page
        .items()
        .iter()
        .find(|item| matches!(item, DisplayItem::Glyph(_)))
        .expect("a glyph");
    let cell = item.bounds();
    let moved = item.effects().transform.expect("scaled").apply((0.0, 0.0));
    let at = (moved.x, moved.y);
    assert!((cell.x + at.0 - 100.0).abs() < 1.0, "{cell:?} {at:?}");
    assert!((cell.y + at.1 - 200.0).abs() < 2.0, "{cell:?} {at:?}");
}

/// `relative` の祖先の中の位置指定は、祖先の余白と `inset` の分ずれる。
#[test]
fn a_box_in_a_relative_wrapper_is_placed_from_the_wrapper() {
    let body = r#"<div style="position:relative;left:30px;top:40px;margin:10px;width:600px;height:900px;border:5px solid"><p style="position:absolute;left:100px;top:200px;margin:0">あ</p></div>"#;
    let layout = typeset("<style>body{margin:0}</style>", body);
    let at = glyph(&layout, 'あ');
    assert!((at.x - 145.0).abs() < 0.5, "{at:?}");
    assert!((at.y - (255.0 + 1.6)).abs() < 1.0, "{at:?}");
}

/// 絶対配置の包みの中の絶対配置は、包みから置く。`right` と `bottom` は包みの端から数える。
#[test]
fn a_box_in_an_absolute_wrapper_is_placed_from_the_wrapper() {
    let body = r#"<div style="position:absolute;left:100px;top:200px;width:600px;height:900px"><div style="position:absolute;left:50px;top:60px;width:400px;height:500px"><p style="position:absolute;left:10px;top:20px;margin:0">あ</p><p style="position:absolute;right:0;bottom:0;width:32px;height:32px;margin:0">い</p></div></div>"#;
    let layout = typeset("<style>body{margin:0}</style>", body);
    let a = glyph(&layout, 'あ');
    assert!((a.x - 160.0).abs() < 0.5, "{a:?}");
    assert!((a.y - (280.0 + 1.6)).abs() < 1.0, "{a:?}");
    let i = glyph(&layout, 'い');
    assert!((i.x - 518.0).abs() < 0.5, "{i:?}");
    assert!((i.y - (728.0 + 1.6)).abs() < 1.0, "{i:?}");
}

/// `margin: 0 auto` の包みは中央に寄り、中の位置指定はそこから置く。
#[test]
fn a_box_in_a_centred_wrapper_is_placed_from_the_wrapper() {
    let body = r#"<div style="position:relative;width:400px;height:600px;margin:0 auto"><p style="position:absolute;left:10px;top:20px;margin:0">あ</p></div>"#;
    let layout = typeset("<style>body{margin:0}</style>", body);
    let a = glyph(&layout, 'あ');
    assert!((a.x - 210.0).abs() < 0.5, "{a:?}");
    assert!((a.y - (20.0 + 1.6)).abs() < 1.0, "{a:?}");
}

/// 祖先の `opacity` は、祖先から置いた字にも掛かる。
#[test]
fn a_box_in_a_faded_wrapper_is_faded() {
    let body = r#"<div style="position:absolute;left:0;top:0;width:400px;height:600px;opacity:0"><p style="position:absolute;left:10px;top:20px;margin:0">あ</p></div>"#;
    let layout = typeset("<style>body{margin:0}</style>", body);
    let alpha = layout.page.items().iter().find_map(|item| match item {
        DisplayItem::Glyph(g) => Some(g.color().a),
        _ => None,
    });
    assert_eq!(alpha, Some(0));
}

/// 塗りの矩形と、その色。紙の地の色は除く。
fn fills(layout: &PageLayout) -> Vec<(Rect, Color)> {
    layout
        .page
        .items()
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Rect(r) if r.color() != Color::WHITE => Some((r.rect(), r.color())),
            _ => None,
        })
        .collect()
}

const RED: Color = Color::rgb(255, 0, 0);
const BLUE: Color = Color::rgb(0, 0, 255);

/// 中身の無い位置指定の箱の背景と、位置指定の包みの背景を描く。
#[test]
fn empty_boxes_and_wrappers_are_painted() {
    let body = r#"<div style="position:absolute;left:10px;top:20px;width:30px;height:40px;background:#f00"></div><div style="position:absolute;left:100px;top:200px;width:300px;height:400px;background:#00f"><p style="position:absolute;left:10px;top:10px;margin:0">あ</p></div>"#;
    let layout = typeset("<style>body{margin:0}</style>", body);
    let rect = |x, y, width, height| Rect {
        x,
        y,
        width,
        height,
    };
    assert_eq!(
        fills(&layout),
        [
            (rect(10.0, 20.0, 30.0, 40.0), RED),
            (rect(100.0, 200.0, 300.0, 400.0), BLUE),
        ]
    );
}

/// 流れの中の中身の無い箱は、幅を埋めて高さだけ流れを進める。
#[test]
fn an_empty_block_in_the_flow_takes_its_height() {
    let body = r#"<div style="height:100px;background:#f00"></div><div style="height:50px"></div><p style="margin:0">あ</p>"#;
    let layout = typeset("<style>body{margin:8px}</style>", body);
    assert_eq!(
        fills(&layout),
        [(
            Rect {
                x: 8.0,
                y: 8.0,
                width: 784.0,
                height: 100.0
            },
            RED
        )]
    );
    let a = glyph(&layout, 'あ');
    assert!((a.y - (158.0 + 1.6)).abs() < 1.0, "{a:?}");
}

/// `top` と `bottom` の両方がある箱は、高さを紙から決める。
#[test]
fn an_empty_box_stretches_between_its_sides() {
    let body = r#"<div style="position:absolute;left:0;right:0;top:100px;bottom:200px;background:#f00"></div>"#;
    let layout = typeset("<style>body{margin:0}</style>", body);
    assert_eq!(
        fills(&layout),
        [(
            Rect {
                x: 0.0,
                y: 100.0,
                width: 800.0,
                height: 900.0
            },
            RED
        )]
    );
}

/// `body` の背景画像は紙いっぱいに 1 度だけ描き、段落の後ろには敷かない。
#[test]
fn the_background_picture_of_the_body_covers_the_paper_once() {
    let head =
        "<style>body{margin:0;background:url(p.png) no-repeat;background-size:100% 100%}</style>";
    let layout = typeset(head, "<p>あ</p><p>い</p>");
    assert_eq!(images(&layout), [WHOLE]);
}

#[test]
fn a_positioned_span_leaves_its_paragraph_whole() {
    let line = "margin:0;font-size:20px;line-height:20px";
    let body = format!(
        r#"<p style="{line}">あ<span style="position:absolute;left:100px;top:50px">い<br/>え</span>う</p>"#
    );
    let layout = typeset("<style>body{margin:0}</style>", &body);
    let (a, i, u, e) = (
        glyph(&layout, 'あ'),
        glyph(&layout, 'い'),
        glyph(&layout, 'う'),
        glyph(&layout, 'え'),
    );
    // 段落は割れず、抜いた箱の分も空かない。
    assert_eq!((u.x, u.y), (a.x + a.width, a.y));
    // 箱は指定の位置に置く。箱の中の改行は箱の中に残る。
    assert_eq!((i.x, i.y), (100.0, a.y + 50.0));
    assert_eq!((e.x, e.y), (100.0, i.y + 20.0));
}

#[test]
fn a_positioned_span_without_a_position_starts_at_the_head_of_its_paragraph() {
    let line = "margin:0;font-size:20px;line-height:20px";
    let body = format!(
        r#"<p style="{line}">あ<br/>い<span style="position:absolute"><img src="q.png" style="width:30px;height:40px"/>え</span></p>"#
    );
    let layout = typeset("<style>body{margin:0}</style>", &body);
    let (a, i) = (glyph(&layout, 'あ'), glyph(&layout, 'い'));
    assert_eq!(i.y, a.y + 20.0);
    let picture = images(&layout)[0];
    assert_eq!(
        (picture.x, picture.y, picture.width, picture.height),
        (0.0, 0.0, 30.0, 40.0)
    );
    // 箱の中の行より高い画像は、後の字と同じ行に並ぶ。
    let e = glyph(&layout, 'え');
    assert_eq!((e.x, e.y), (30.0, a.y + 20.0));
}

#[test]
fn a_positioned_box_is_set_in_its_own_direction() {
    let style = "position:absolute;left:100px;top:100px;margin:0;font-size:20px;line-height:20px";
    for (page, own) in [
        ("horizontal-tb", "vertical-rl"),
        ("vertical-rl", "horizontal-tb"),
    ] {
        let head = format!("<style>html{{writing-mode:{page}}} body{{margin:0}}</style>");
        let block = format!(r#"<div style="{style};writing-mode:{own}">あい</div>"#);
        let span = format!(r#"<p><span style="{style};writing-mode:{own}">あい</span></p>"#);
        for body in [block, span] {
            let layout = typeset(&head, &body);
            let (a, i) = (glyph(&layout, 'あ'), glyph(&layout, 'い'));
            let (dx, dy, end) = if own == "vertical-rl" {
                (0.0, 20.0, (i.x + i.width / 2.0, i.y + i.height * 0.75))
            } else {
                (20.0, 0.0, (i.x + i.width * 0.75, i.y + i.height / 2.0))
            };
            assert_eq!((i.x - a.x, i.y - a.y), (dx, dy), "{page} {body}");
            // 当たり判定と選択の矩形も、箱の向きで決まる。
            let after = layout.page.position_at_point(end.0, end.1).unwrap();
            assert_eq!(after.char_offset.get(), 2, "{page} {body}");
            let both = TextRange::new(CharOffset::new(0), CharOffset::new(2));
            let rects = layout
                .page
                .rects_for_range(hayate_kumihan::ChapterRange::new(0, both));
            assert_eq!(rects.len(), 1, "{page} {body} {rects:?}");
        }
    }
}

#[test]
fn the_direction_of_a_text_page_comes_from_its_style_sheet() {
    let body = r#"<p style="margin:0">あい</p>"#;
    let flat = typeset("", body);
    assert_eq!(flat.page.writing_mode(), WritingMode::Horizontal);
    let upright = typeset("<style>body{writing-mode:vertical-rl}</style>", body);
    assert_eq!(upright.page.writing_mode(), WritingMode::Vertical);
}

#[test]
fn a_child_stays_inside_the_stacking_order_of_its_wrapper() {
    let at = "position:absolute;left:0;top:0;margin:0;font-size:20px;line-height:20px";
    let board = "position:absolute;left:0;top:0;width:100px;height:100px";
    // 下の板の中の字は、`z-index` が大きくても、上の板の下に描く。板の中の順は `z-index` どおり。
    for context in [
        "z-index:1",
        "z-index:1;opacity:0.9",
        "transform:translate(0,0)",
    ] {
        let body = format!(
            r#"<div style="{board};{context};background:red"><p style="{at};z-index:100">あ</p><p style="{at};z-index:50">い</p></div><div style="{board};z-index:2;background:blue"></div>"#
        );
        let layout = typeset("<style>body{margin:0}</style>", &body);
        let order: Vec<char> = layout
            .page
            .items()
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) => Some(g.source_char()),
                // 包みの `opacity` は色の不透明度に掛かるので、色味だけを見る。
                DisplayItem::Rect(r) if (r.color().r, r.color().b) == (255, 0) => Some('R'),
                DisplayItem::Rect(r) if (r.color().r, r.color().b) == (0, 255) => Some('B'),
                _ => None,
            })
            .collect();
        assert_eq!(order, ['R', 'い', 'あ', 'B'], "{context}");
    }
}

#[test]
fn each_page_of_a_spread_keeps_its_own_direction_for_hit_testing() {
    let head = "<style>body,p{margin:0;font-size:20px;line-height:20px}</style>";
    let across = r#"<p>あい</p>"#;
    let down =
        r#"<p style="position:absolute;left:100px;top:100px;writing-mode:vertical-rl">うえ</p>"#;
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    let book = OpenOptions::default()
        .open_bytes(
            &pages_book(
                head,
                &[(across, "page-spread-left"), (down, "page-spread-right")],
            ),
            Format::Epub,
        )
        .unwrap();
    let spreads = hayate_kumihan::fixed_layout::fixed_layout_spreads(&book, 1600.0, 1200.0, false);
    let spread = spreads
        .iter()
        .find(|s| s.placements.len() == 2)
        .expect("a spread of two pages");
    let mut session = engine.session(book).unwrap();
    let laid = session
        .fixed_layout_spread_page_typeset(spread, 1600.0, 1200.0, &settings)
        .unwrap();
    for (c, after) in [('い', (0.75, 0.5)), ('え', (0.5, 0.75))] {
        let cell = glyph(&laid, c);
        let at = (
            cell.x + cell.width * after.0,
            cell.y + cell.height * after.1,
        );
        let hit = laid.page.position_at_point(at.0, at.1).unwrap();
        assert_eq!(hit.char_offset.get(), 2, "{c}");
    }
}

/// 描く順。字はその字、赤・緑・青の矩形は `R`・`G`・`B`。
fn painted(body: &str) -> String {
    let layout = typeset("<style>body,p{margin:0}</style>", body);
    layout
        .page
        .items()
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) => Some(g.source_char()),
            // `opacity` は色の不透明度に掛かるので、色味だけを見る。
            DisplayItem::Rect(r) => match (r.color().r, r.color().g, r.color().b) {
                (255, 0, 0) => Some('R'),
                (0, 255, 0) => Some('G'),
                (0, 0, 255) => Some('B'),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

const BOARD: &str = "position:absolute;left:0;top:0;width:200px;height:200px";

/// `z-index: 0` の包みは重なりの文脈を作り、`auto` の包みは作らない。
#[test]
fn a_zero_z_index_contains_its_children_and_auto_does_not() {
    for (wrapper, order) in [
        ("z-index:0", "RB"),
        ("z-index:auto", "BR"),
        ("", "BR"),
        // 読めない値の宣言は捨てる。
        ("z-index:2;z-index:front", "BR"),
        // `initial` は auto に戻る。
        ("z-index:2;z-index:initial", "BR"),
    ] {
        let body = format!(
            r#"<div style="{BOARD};{wrapper}"><div style="{BOARD};z-index:5;background:#f00"></div></div><div style="{BOARD};z-index:1;background:#00f"></div>"#
        );
        // 包みが文脈を作れば中の箱は包みの順位（0）、作らなければ自分の順位（5）。
        assert_eq!(painted(&body), order, "{wrapper}");
    }
}

/// 負の `z-index` の箱は、流れの字より下、重なりの文脈の根の背景より上に描く。
#[test]
fn a_negative_z_index_goes_under_the_text_of_its_context() {
    let under = format!(r#"<div style="{BOARD};z-index:-1;background:#00f"></div>"#);
    assert_eq!(painted(&format!("<p>あ</p>{under}")), "Bあ");
    for context in [
        "z-index:0",
        "z-index:2",
        "opacity:0.9",
        "transform:translate(0,0)",
        "filter:blur(1px)",
        "isolation:isolate",
        "mix-blend-mode:multiply",
        "clip-path:inset(0)",
    ] {
        let body =
            format!(r#"<div style="{BOARD};{context};background:#f00"><p>あ</p>{under}</div>"#);
        assert_eq!(painted(&body), "RBあ", "{context}");
    }
    // 包みが文脈を作らなければ、負の箱は包みの背景より下。
    let body = format!(r#"<div style="{BOARD};background:#f00"><p>あ</p>{under}</div>"#);
    assert_eq!(painted(&body), "BRあ");
}

/// `opacity` と `transform` の箱は、`z-index` が 0 の位置指定の箱と同じ順位で、文書の順に描く。
#[test]
fn opacity_and_transform_paint_in_document_order_with_positioned_boxes() {
    let positioned = format!(r#"<div style="{BOARD};background:#f00"></div>"#);
    for context in ["opacity:0.9", "transform:translate(0,0)"] {
        let later =
            format!(r#"<div style="width:200px;height:200px;{context};background:#00f"></div>"#);
        assert_eq!(painted(&format!("{positioned}{later}")), "RB", "{context}");
        let higher = format!(r#"<div style="{BOARD};z-index:1;background:#0f0"></div>"#);
        let wrapper = format!(
            r#"<div style="{BOARD};{context}"><div style="{BOARD};z-index:5;background:#00f"></div></div>"#
        );
        assert_eq!(painted(&format!("{higher}{wrapper}")), "BG", "{context}");
    }
}

/// 本文の後ろの `relative` の包みの中の、入れ子の位置指定は、外の箱と一緒に流れに残る。
#[test]
fn a_box_in_a_box_in_a_wrapper_after_text_stays_below_the_text() {
    let body = r#"<p>前</p><div style="position:relative"><div style="position:absolute;top:0;left:0"><p style="position:absolute;left:0;top:0">後</p></div></div>"#;
    let layout = typeset("<style>body,p{margin:0}</style>", body);
    let (before, after) = (glyph(&layout, '前'), glyph(&layout, '後'));
    assert!(after.y >= before.y + before.height, "{before:?} {after:?}");
}

/// 位置の基準にするだけの低い包みの中の箱は、はみ出して全部見える。
#[test]
fn a_box_in_a_short_wrapper_shows_every_line() {
    for height in ["0", "10px"] {
        let body = format!(
            r#"<div style="position:relative;height:{height}"><p style="position:absolute;left:0;top:0;width:200px">あい<br>うえ</p></div>"#
        );
        let layout = typeset("<style>body,p{margin:0}</style>", &body);
        assert!(glyph(&layout, 'う').y > glyph(&layout, 'あ').y, "{height}");
    }
}

/// 位置指定の箱の中身の途中に別の箱があっても、外の箱は 1 つに置く。
#[test]
fn a_box_split_by_an_inner_box_is_still_one_box() {
    let body = r#"<div style="position:absolute;left:10px;top:20px;width:300px;height:400px;background:#00f"><p>あ</p><p style="position:absolute;left:200px;top:200px">ぴ</p><p>い</p></div>"#;
    let layout = typeset("<style>body,p{margin:0}</style>", body);
    assert_eq!(fills(&layout).len(), 1, "{:?}", fills(&layout));
    let (first, second) = (glyph(&layout, 'あ'), glyph(&layout, 'い'));
    assert!(second.y >= first.y + first.height, "{first:?} {second:?}");
}

/// 位置指定の箱の中の、中身の無い静的な箱は、紙の流れに出ないし、流れも進めない。
#[test]
fn an_empty_box_inside_an_absolute_box_does_not_move_the_paper_flow() {
    let outer = |inner: &str| {
        format!(
            r#"<div style="position:absolute;left:10px;top:300px;width:300px"><p>あ</p>{inner}<p>い</p></div><p>う</p>"#
        )
    };
    let head = "<style>body,p{margin:0}</style>";
    let plain = typeset(head, &outer(""));
    let with = typeset(
        head,
        &outer(r#"<div style="height:20px;background:#f00"></div>"#),
    );
    assert_eq!(glyph(&with, 'う'), glyph(&plain, 'う'));
    let (first, second) = (glyph(&with, 'あ'), glyph(&with, 'い'));
    assert!(second.y >= first.y + first.height, "{first:?} {second:?}");
}

/// 中身の無い行内の要素は、高さがあっても流れを進めない（行内の要素は高さを持たない）。
#[test]
fn an_empty_inline_element_does_not_move_the_flow() {
    let head = "<style>body,p{margin:0}</style>";
    let plain = typeset(head, "<p>あ</p>");
    for span in [
        r#"<span style="width:10px;height:100px"></span>"#,
        r#"<i style="height:100px"></i>"#,
    ] {
        let with = typeset(head, &format!("{span}<p>あ</p>"));
        assert_eq!(glyph(&with, 'あ'), glyph(&plain, 'あ'), "{span}");
    }
}

/// 段落から抜いた行内の位置指定の箱は、外の箱の背景より後に描く。
#[test]
fn an_inline_box_is_painted_over_the_background_of_its_box() {
    let body = r#"<div style="position:absolute;left:0;top:0;width:300px;height:300px;background:#f00"><p>あ<span style="position:absolute;left:10px;top:10px">い</span></p></div>"#;
    let order = painted(body);
    assert!(
        order.find('R').unwrap() < order.find('い').unwrap(),
        "{order}"
    );
}

/// 中の箱が外の箱の字より前に書かれていても、外の箱の背景より後に描く。
#[test]
fn an_inner_box_written_first_is_painted_over_the_outer_box() {
    let body = r#"<div style="position:absolute;left:0;top:0;width:300px;height:300px;background:#f00"><p style="position:absolute;left:10px;top:10px">い</p><p>あ</p></div>"#;
    let order = painted(body);
    assert!(
        order.find('R').unwrap() < order.find('い').unwrap(),
        "{order}"
    );
}

/// 位置指定の行内の箱の末尾の改行は、箱の中の改行で、段落の行を増やさない。
#[test]
fn a_break_at_the_end_of_an_inline_box_stays_in_the_box() {
    let head = "<style>body,p{margin:0}</style>";
    let plain = typeset(head, "<p>あ</p>");
    let with = typeset(
        head,
        r#"<p><span style="position:absolute;left:200px;top:100px">い<br></span>あ</p>"#,
    );
    assert_eq!(glyph(&with, 'あ'), glyph(&plain, 'あ'));
}

/// 重なりの順に箱を並べ直しても、間にある流れの字のリンクは、同じ字を指す。
#[test]
fn a_link_between_reordered_boxes_keeps_its_glyph() {
    let body = r##"<p style="position:absolute;left:100px;top:100px;z-index:2;background:#f00">あ</p><p><a href="#x">リ</a></p><p style="position:absolute;left:100px;top:300px;z-index:1;background:#00f;transform:translate(300px,0)">いうえお</p>"##;
    let layout = typeset("<style>body,p{margin:0}</style>", body);
    let item = layout
        .page
        .items()
        .iter()
        .find(|item| matches!(item, DisplayItem::Glyph(g) if g.source_char() == 'リ'))
        .expect("the link text");
    let at = item
        .effects()
        .transform
        .map(|m| m.apply((0.0, 0.0)))
        .unwrap_or((0.0, 0.0).into());
    let drawn = item.bounds();
    let link = &layout.page.links()[0];
    assert!(
        (link.rect().x - (drawn.x + at.x)).abs() < 0.5,
        "{:?} {drawn:?}",
        link.rect()
    );
}

/// 位置指定でない縦書きの `div` は、横書きのページでも、指定の幅の右上から字を並べる。
#[test]
fn a_vertical_block_in_a_horizontal_page_starts_at_the_top_right() {
    let layout = typeset(
        "<style>body,div{margin:0;font-size:40px}</style>",
        r#"<div style="writing-mode:vertical-rl;width:800px;height:600px">あい</div>"#,
    );
    let (first, second) = (glyph(&layout, 'あ'), glyph(&layout, 'い'));
    assert!(first.right() > PAGE_W - 40.0 && first.y < 40.0, "{first:?}");
    assert!(second.y > first.y && second.x == first.x, "{second:?}");
}

/// 幅の指定の無い縦書きの `div` の列は、紙の中に収まる。
#[test]
fn a_vertical_block_without_a_width_stays_on_the_paper() {
    let layout = typeset(
        "<style>body,div{margin:0;font-size:40px}</style>",
        r#"<div style="writing-mode:vertical-rl;height:600px">あい</div>"#,
    );
    let first = glyph(&layout, 'あ');
    assert!(first.x >= 0.0 && first.x < 40.0, "{first:?}");
}

/// 位置指定の行内の要素の `::after` は、その箱の中に出す。
#[test]
fn the_generated_text_of_a_positioned_span_stays_in_its_box() {
    let layout = typeset(
        r#"<style>body,p{margin:0;font-size:40px}span::after{content:"後"}</style>"#,
        r#"<p>本<span style="position:absolute;left:300px;top:300px">注</span>文</p>"#,
    );
    let (note, after) = (glyph(&layout, '注'), glyph(&layout, '後'));
    assert!((after.y - note.y).abs() < 1.0, "{note:?} {after:?}");
    assert!((after.x - note.right()).abs() < 1.0, "{note:?} {after:?}");
}

/// 字のページは、1 章分の範囲を 1 つだけ持つ。
#[test]
fn a_single_typeset_page_has_one_range() {
    let layout = typeset("", "<p>あい</p>");
    let page = &layout.page;
    assert_eq!(page.ranges(), [page.range()]);
    let g = page
        .items()
        .iter()
        .find_map(|item| match item {
            DisplayItem::Glyph(g) => Some(g),
            _ => None,
        })
        .expect("a glyph");
    assert_eq!(page.range_of(g), page.range());
}

/// 本文の後ろに始まる相対配置の要素の中の絶対配置の箱は、要素の始まる位置から置く。
#[test]
fn a_box_in_a_relative_element_after_text_is_placed_from_that_element() {
    let layout = typeset(
        "<style>body,p,div{margin:0;font-size:40px}</style>",
        r#"<p>本</p><div style="position:relative"><p>前</p><div style="position:absolute;top:0;left:100px">注</div></div>"#,
    );
    let (before, note) = (glyph(&layout, '前'), glyph(&layout, '注'));
    assert!((note.x - 100.0).abs() < 1.0, "{note:?}");
    assert!((note.y - before.y).abs() < 1.0, "{note:?} {before:?}");
}

/// 縦書きでは、相対配置の要素の始まる右端から置く。
#[test]
fn a_box_in_a_relative_element_after_vertical_text_is_placed_from_that_element() {
    let layout = typeset(
        "<style>body{writing-mode:vertical-rl}body,p,div{margin:0;font-size:40px}</style>",
        r#"<p>本</p><div style="position:relative"><p>前</p><div style="position:absolute;top:100px;right:0">注</div></div>"#,
    );
    let (before, note) = (glyph(&layout, '前'), glyph(&layout, '注'));
    assert!((note.y - 100.0).abs() < 1.0, "{note:?}");
    assert!(
        (note.right() - before.right()).abs() < 1.0,
        "{note:?} {before:?}"
    );
}

/// 紙の版面は改ページしないので、紙より長い本文と float があっても、紙の分だけを組んで終わる。
#[test]
fn a_long_text_beside_a_float_ends_on_one_sheet() {
    let text = "長い本文を続ける。".repeat(2000);
    for mode in ["horizontal-tb", "vertical-rl"] {
        let layout = typeset(
            &format!("<style>body{{writing-mode:{mode};font-size:40px}}</style>"),
            &format!(
                r#"<h2>見出し</h2><div style="float:left;width:300px;height:2000px">浮</div><p>始{text}</p><h2>次</h2><p>{text}</p>"#
            ),
        );
        glyph(&layout, '浮');
        glyph(&layout, '始');
    }
}

/// 行の高さは CSS の行の箱のとおり。長さで書いた `line-height` を大きい字が継ぐと、基線より
/// 上は大きい字、下は小さい字が決めるので、その行は指定より高くなる。
#[test]
fn a_line_of_mixed_sizes_is_as_tall_as_the_css_line_box() {
    let head = "<style>body,p{margin:0;padding:0;font-size:100px;line-height:200px}\
                span{font-size:200px}</style>";
    let layout = typeset(head, "<p>前<span>大</span></p><p>後</p>");
    // 1 行目は、上が 176px（大きい字）、下が 62px（小さい字）で 238px。2 行目の字はその下の
    // 半分の行間 50px の次。
    let next = glyph(&layout, '後');
    assert!((next.y - 288.0).abs() < 1.0, "{next:?}");
}

/// 行送りを上書きする設定で開いても、字のページの行内の要素の `line-height` は本の指定のまま。
#[test]
fn an_inline_line_height_is_kept_under_a_line_pitch_of_the_settings() {
    let head = "<style>body,p{margin:0;padding:0;font-size:40px;line-height:50px}\
                span{line-height:200px}</style>";
    let body = "<p>前<span>高</span></p><p>後</p>";
    let tall = |layout: &PageLayout| glyph(layout, '後').y - glyph(layout, '前').y;
    let as_published = typeset(head, body);
    let overridden = typeset_with(head, body, |settings| {
        settings.line_pitch = Some(20.0);
        settings.line_pitch_mode = LinePitchMode::Override;
    });
    assert!(tall(&as_published) > 100.0, "{}", tall(&as_published));
    assert!((tall(&overridden) - tall(&as_published)).abs() < 0.01);
}

/// 位置指定の祖先が無く、行の向きの位置の指定も無い絶対配置の箱は、静的な祖先の余白の内側の
/// 位置に置く。
#[test]
fn an_absolute_box_at_its_static_place_keeps_the_margins_of_its_ancestors() {
    let head = "<style>body,p,div{margin:0;padding:0}</style>";
    let x = |body: &str| glyph(&typeset(head, body), '字').x;
    let under = x("<div style='margin-left:100px'><p style='position:absolute'>字</p></div>");
    assert!((under - 100.0).abs() < 0.01, "{under}");
    let inset =
        x("<div style='margin-left:100px'><p style='position:absolute;left:0'>字</p></div>");
    assert!(inset.abs() < 0.01, "{inset}");
}

/// 紙の版面でも、セルの中の段落・一覧・画像は、行を分けずにその欄の中に縦に並ぶ。
#[test]
fn blocks_in_a_table_cell_stay_in_their_row_on_paper() {
    for vertical in [false, true] {
        let mode = if vertical {
            "html{writing-mode:vertical-rl}"
        } else {
            ""
        };
        // 行の位置を比べるので、セルの中身は上に寄せる（既定は中央）。
        let head = format!(
            "<style>{mode}body,p,ul,table{{margin:0}}ul{{padding:0}}td{{vertical-align:top}}</style>"
        );
        let body = r#"<table><tr><td><p>あ</p><p>い</p></td><td><ul><li>う</li></ul></td><td><p><img src="q.png" style="width:40px"/></p></td></tr><tr><td>え</td></tr></table>"#;
        let layout = typeset(&head, body);
        // `(行の向きの始まりと終わり, 行を重ねる向きの始まりと終わり)`。
        let turn = |r: Rect| {
            if vertical {
                (r.y, r.y + r.height, -(r.x + r.width), -r.x)
            } else {
                (r.x, r.x + r.width, r.y, r.y + r.height)
            }
        };
        let [a, b, c, d] = ['あ', 'い', 'う', 'え'].map(|ch| turn(glyph(&layout, ch)));
        let found = images(&layout);
        assert_eq!(found.len(), 1, "{vertical} {found:?}");
        let image = turn(found[0]);
        let what = format!("{vertical} {a:?} {b:?} {c:?} {d:?} {image:?}");
        let line_end = if vertical { PAGE_H } else { PAGE_W };
        // 行は分かれず、セルは行の向きに並ぶ。
        assert!((a.2 - c.2).abs() < 8.0 && a.1 <= c.0, "{what}");
        assert!((image.2 - a.2).abs() < 16.0, "{what}");
        // 1 つのセルの段落は、縦に並ぶ。
        assert!(b.2 >= a.3 - 2.0, "{what}");
        // 画像は自分の欄の中で、紙からはみ出さない。
        assert!(c.1 <= image.0 && image.1 <= line_end, "{what}");
        assert!(image.1 > image.0 && image.3 > image.2, "{what}");
        // 行の厚みは中身を含むので、次の行は画像と段落の後から始まる。
        assert!(d.2 >= image.3 - 2.0 && d.2 >= b.3 - 2.0, "{what}");
    }
}

/// 紙の版面では行の高さをブロックが持つ。セルより高い `line-height` の段落も、その高さで積む。
#[test]
fn a_paragraph_in_a_table_cell_keeps_its_line_height_on_paper() {
    let head = "<style>body,p,table{margin:0}.tall{line-height:3}td{vertical-align:top}</style>";
    let body = r#"<table><tr><td><p>あ</p><p class="tall">い</p><p class="tall">う</p></td><td>え</td></tr></table>"#;
    let layout = typeset(head, body);
    let [a, b, c, d] = ['あ', 'い', 'う', 'え'].map(|ch| glyph(&layout, ch));
    assert!((a.y - d.y).abs() < 8.0 && a.x < d.x, "{a:?} {d:?}");
    assert!((c.y - b.y - 48.0).abs() < 2.0, "{b:?} {c:?}");
}

/// セルの中の相対配置の段落は、行の位置を動かさない。
#[test]
fn a_relative_paragraph_in_a_table_cell_does_not_move_the_row_on_paper() {
    let head = "<style>body,p,table{margin:0}</style>";
    let at = |style: &str| {
        let body = format!(
            r#"<table><tr><td><p style="{style}">あ</p></td><td>い</td></tr><tr><td>う</td></tr></table>"#
        );
        let layout = typeset(head, &body);
        ['あ', 'い', 'う'].map(|ch| glyph(&layout, ch))
    };
    assert_eq!(at("position:relative"), at(""));
}

/// 紙の版面のセルの画像は、段落や箱と同じく縮めず、宣言した大きさで置く。次の行は、その下か
/// 次のページから始まる。
#[test]
fn an_image_in_a_table_cell_keeps_its_declared_size_on_paper() {
    // 欄を画像より狭く決めた表でも、縮めない。
    let head = "<style>body,p,table{margin:0}table{table-layout:fixed;background:#eee}\
                td.n{width:40px}</style>";
    for (style, width, height) in [
        ("width:40px", 40.0, 30.0),
        ("width:100px;height:1199px", 100.0, 1199.0),
    ] {
        let body = format!(
            r#"<table><tr><td class="n"><p><img src="q.png" style="{style}"/></p></td><td>い</td></tr><tr><td>あ</td></tr></table>"#
        );
        let layout = typeset(head, &body);
        let found = images(&layout);
        assert_eq!(found.len(), 1, "{style} {found:?}");
        let image = found[0];
        assert!(
            (image.width - width).abs() < 0.5 && (image.height - height).abs() < 0.5,
            "{image:?}"
        );
        // 次の行の字は、画像の下か、次のページに移る。
        for item in layout.page.items() {
            if let DisplayItem::Glyph(g) = item {
                if g.source_char() == 'あ' {
                    assert!(
                        g.cell().y >= image.y + image.height - 2.0,
                        "{image:?} {g:?}"
                    );
                }
            }
        }
    }
}

/// 紙の版面の画像は、行の頭に来ても本の宣言した大きさで置き、箱より広ければはみ出す。
#[test]
fn a_picture_on_a_fixed_page_is_not_shrunk_to_its_box() {
    let body = r#"<div style="position:absolute;left:0;top:0;width:20px;margin:0"><p style="margin:0;font-size:20px"><img src="q.png" style="width:30px;height:40px"/>え</p></div>"#;
    let layout = typeset("<style>body{margin:0}</style>", body);
    let picture = images(&layout)[0];
    assert_eq!((picture.width, picture.height), (30.0, 40.0));
}

/// 縦組みの固定レイアウトの箱の中の画像は、次の列の位置を画像の幅で決める。
#[test]
fn a_column_beside_a_wide_picture_in_a_box_on_a_vertical_page_is_close_to_it() {
    let body = r#"<div style="position:absolute;top:0;right:0;width:200px;height:600px"><p style="margin:0;font-size:20px;line-height:24px">あ<img src="q.png" style="width:30px;height:100px"/><br/>い</p></div>"#;
    let layout = typeset(
        "<style>html{writing-mode:vertical-rl}body{margin:0}</style>",
        body,
    );
    let (a, i) = (glyph(&layout, 'あ'), glyph(&layout, 'い'));
    assert!(a.x - i.x <= 34.0, "{a:?} {i:?}");
}

/// 表のセルの画像も、固定レイアウトの本では宣言した大きさで置く。
#[test]
fn a_picture_in_a_table_cell_on_a_fixed_page_is_not_shrunk() {
    let body =
        r#"<table><tr><td><img src="q.png" style="width:1000px;height:40px"/>え</td></tr></table>"#;
    let layout = typeset("<style>body{margin:0}td{padding:0}</style>", body);
    let picture = images(&layout)[0];
    assert_eq!((picture.width, picture.height), (1000.0, 40.0));
}

/// 紙の座標で組んだ 1 ページは、宣言の大きさで、章の本文の全体を範囲にする。画面に収めた
/// 1 ページは、それを縮めて置いたものになる。
#[test]
fn a_page_on_its_own_paper_is_what_the_fitted_page_scales_down() {
    let body = r#"<p style="position:absolute;left:100px;top:200px;margin:0">あい</p>"#;
    let (mut session, settings) = session_of("", &[(body, "")]);
    let paper = session
        .fixed_layout_page_typeset(0, &settings)
        .unwrap()
        .expect("page 0");
    assert_eq!((paper.page.width(), paper.page.height()), (PAGE_W, PAGE_H));
    assert_eq!(
        paper.page.range().range(),
        TextRange::new(CharOffset::new(0), CharOffset::new(2))
    );
    let fitted = session
        .fixed_layout_single_page_typeset(0, PAGE_W / 2.0, PAGE_H / 2.0, &settings)
        .unwrap()
        .expect("page 0");
    for c in ['あ', 'い'] {
        let (a, b) = (glyph(&paper, c), glyph(&fitted, c));
        assert_eq!(
            (a.x * 0.5, a.y * 0.5, a.width * 0.5),
            (b.x, b.y, b.width),
            "{c}"
        );
    }
    assert!(session
        .fixed_layout_page_typeset(1, &settings)
        .unwrap()
        .is_none());
}

/// 画像だけのページも、同じ形で紙の座標に置く。
#[test]
fn a_picture_page_on_its_own_paper_fills_it() {
    let (mut session, settings) = session_of("", &[(r#"<img src="p.png"/>"#, "")]);
    let paper = session
        .fixed_layout_page_typeset(0, &settings)
        .unwrap()
        .expect("page 0");
    assert_eq!(images(&paper), [WHOLE]);
}

/// 位置の章が載るページの番号を答える。無い章は `None`。
#[test]
fn a_position_finds_the_page_that_shows_its_chapter() {
    let (session, _) = session_of("", &[(r#"<img src="p.png"/>"#, ""), ("<p>あ</p>", "")]);
    let book = session.book();
    let at = |chapter| book.fixed_layout_page_at(BookPosition::new(chapter, CharOffset::new(0)));
    assert_eq!((at(0), at(1), at(2)), (Some(0), Some(1), None));
}

/// 画像を置くだけのページは `true`、字を組むページは `false`。
#[test]
fn picture_pages_are_told_apart_from_text_pages() {
    let (session, _) = session_of("", &[(r#"<img src="p.png"/>"#, ""), ("<p>あ</p>", "")]);
    let only: Vec<bool> = session
        .book()
        .fixed_layout_pages()
        .iter()
        .map(|page| page.is_image_only().unwrap())
        .collect();
    assert_eq!(only, [true, false]);
}

fn links(head: &str, body: &str) -> Vec<(Rect, LinkTarget)> {
    let (mut session, settings) = session_of(head, &[(body, ""), ("<p>次</p>", "")]);
    let layout = session
        .fixed_layout_page_typeset(0, &settings)
        .unwrap()
        .expect("the page");
    layout
        .page
        .links()
        .iter()
        .map(|link| (link.rect(), link.target().clone()))
        .collect()
}

fn next_page() -> LinkTarget {
    let (mut session, settings) = session_of(
        "",
        &[
            ("<p><a href=\"c1.xhtml\">字</a></p>", ""),
            ("<p>次</p>", ""),
        ],
    );
    let layout = session
        .fixed_layout_page_typeset(0, &settings)
        .unwrap()
        .expect("the page");
    layout.page.links()[0].target().clone()
}

fn assert_near(found: Rect, wanted: Rect) {
    let gaps = [
        found.x - wanted.x,
        found.y - wanted.y,
        found.width - wanted.width,
        found.height - wanted.height,
    ];
    assert!(
        gaps.iter().all(|gap| gap.abs() < 0.001),
        "{found:?} {wanted:?}"
    );
}

/// リンクは次のページへの 1 つだけで、矩形は `wanted`。
#[cfg(feature = "svg")]
fn assert_only(found: &[(Rect, LinkTarget)], wanted: Rect) {
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].1, next_page());
    assert_near(found[0].0, wanted);
}

#[test]
fn a_picture_in_a_link_is_a_link() {
    assert_eq!(
        links(
            "<style>body{margin:0}</style>",
            r#"<a href="c1.xhtml"><img src="p.png" alt=""/></a>"#
        ),
        [(WHOLE, next_page())]
    );
}

#[test]
fn the_links_of_an_svg_page_lie_on_the_picture() {
    let body = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 800 1200"><image width="800" height="1200" xlink:href="p.png"/><a xlink:href="c1.xhtml"><rect x="80" y="120" width="160" height="240" fill-opacity="0"/></a><g transform="translate(400,600)"><a href="https://example.com/"><path d="M0 0h80v40h-80z" fill="none"/></a></g><a href="javascript:x()"><rect width="9" height="9"/></a></svg>"##;
    let found = links("", body);
    let expected = [
        (Rect::new(80.0, 120.0, 160.0, 240.0), next_page()),
        (
            Rect::new(400.0, 600.0, 80.0, 40.0),
            LinkTarget::External {
                href: "https://example.com/".into(),
            },
        ),
    ];
    assert_eq!(found.len(), expected.len(), "{found:?}");
    for ((rect, target), (wanted, to)) in found.iter().zip(&expected) {
        assert_eq!(target, to);
        assert_near(*rect, *wanted);
    }

    // 紙より小さい表示域に置いた絵では、リンクも一緒に縮む。
    let (mut session, settings) = session_of("", &[(body, ""), ("<p>次</p>", "")]);
    let layout = session
        .fixed_layout_single_page_typeset(0, PAGE_W / 2.0, PAGE_H / 2.0, &settings)
        .unwrap()
        .expect("the page");
    assert_near(
        layout.page.links()[0].rect(),
        Rect::new(40.0, 60.0, 80.0, 120.0),
    );
}

#[test]
fn a_link_around_an_svg_picture_covers_it() {
    let body = r#"<a href="c1.xhtml"><svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 800 1200"><image width="800" height="1200" xlink:href="p.png"/></svg></a>"#;
    assert_eq!(links("", body), [(WHOLE, next_page())]);
}

const SVG_LINKS_OPEN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 800 1200">"#;
const PAGE_IMAGE: &str = r#"<image width="800" height="1200" href="p.png"/>"#;

#[cfg(feature = "svg")]
#[test]
fn the_links_of_a_picture_start_from_the_base_of_the_chapter() {
    // 相対の行き先は、章の場所ではなく土台の `sub/` からたどる。
    let head = r#"<base href="sub/"/>"#;
    let inside = format!(
        r#"{SVG_LINKS_OPEN}<image width="800" height="1200" href="../p.png"/><a href="../c1.xhtml"><rect width="80" height="40"/></a></svg>"#
    );
    assert_only(&links(head, &inside), Rect::new(0.0, 0.0, 80.0, 40.0));
    let under = inside.replace("../c1.xhtml", "c1.xhtml");
    let missing = LinkTarget::External {
        href: "sub/c1.xhtml".into(),
    };
    assert_eq!(links(head, &under)[0].1, missing);
    let around = r#"<a href="../c1.xhtml"><img src="../p.png"/></a>"#;
    assert_eq!(links(head, around), [(WHOLE, next_page())]);
}

#[cfg(feature = "svg")]
#[test]
fn a_circle_drawn_with_two_arcs_is_a_link() {
    for d in [
        "M100 200a50 50 0 1 0 100 0a50 50 0 1 0 -100 0z",
        "M100 200a50,50 0 10100,0a50 50 0 10-100 0z",
        "M100 200A50 50 0 1 0 200 200A50 50 0 1 0 100 200Z",
        // 両端に届かない半径は、届くまで広げる。
        "M100 200a1 1 0 1 0 100 0a1 1 0 1 0 -100 0z",
    ] {
        let body =
            format!(r#"{SVG_LINKS_OPEN}{PAGE_IMAGE}<a href="c1.xhtml"><path d="{d}"/></a></svg>"#);
        let found = links("", &body);
        assert_eq!(found.len(), 1, "{d}");
        assert_near(found[0].0, Rect::new(100.0, 150.0, 100.0, 100.0));
    }
}

#[cfg(feature = "svg")]
#[test]
fn a_link_that_cannot_be_placed_is_left_out() {
    let link = r#"<a href="c1.xhtml"><rect width="80" height="40"/></a>"#;
    let nested =
        format!(r#"{SVG_LINKS_OPEN}{PAGE_IMAGE}<svg x="400" y="600">{link}</svg>{link}</svg>"#);
    assert_only(&links("", &nested), Rect::new(0.0, 0.0, 80.0, 40.0));
    // 絵が入れ子の `svg` か `defs` にしか無いと、絵の位置が決まらない。外の `a` は残る。
    for image in [
        format!(r#"<svg x="400">{PAGE_IMAGE}</svg>"#),
        format!(r##"<defs><g id="g">{PAGE_IMAGE}</g></defs><use href="#g"/>"##),
        format!(r#"<g transform="rotate(10)">{PAGE_IMAGE}</g>"#),
    ] {
        let body = format!(r#"<a href="c1.xhtml">{SVG_LINKS_OPEN}{image}{link}</svg></a>"#);
        for (rect, _) in links("", &body) {
            assert_eq!(rect, WHOLE, "{image}");
        }
    }
}

/// 絵の置き方の指定と `transform` に合わせて、リンクは絵に対する位置を保つ。
#[cfg(feature = "svg")]
#[test]
fn the_links_follow_where_the_picture_sits_in_the_svg() {
    // 画素が 800x1200 の絵を、幅 400 の倍の箱に左へ寄せて置く。
    let body = format!(
        r#"{SVG_LINKS_OPEN}<g transform="translate(0,600) scale(0.5)"><image width="1600" height="1200" preserveAspectRatio="xMinYMid meet" href="p.png"/></g><a href="c1.xhtml"><rect x="200" y="900" width="200" height="300"/></a></svg>"#
    );
    let found = links("", &body);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_near(found[0].0, Rect::new(400.0, 600.0, 400.0, 600.0));
}

#[cfg(feature = "svg")]
#[test]
fn the_link_drawn_later_wins_where_two_overlap() {
    let body = format!(
        r#"{SVG_LINKS_OPEN}{PAGE_IMAGE}<a href="c1.xhtml"><rect width="200" height="200"/></a><a href="https://example.com/"><rect x="100" y="100" width="200" height="200"/></a></svg>"#
    );
    let (mut session, settings) = session_of("", &[(&body, ""), ("<p>次</p>", "")]);
    let layout = session
        .fixed_layout_page_typeset(0, &settings)
        .unwrap()
        .expect("the page");
    let at = |x, y| {
        layout
            .page
            .link_at_point(x, y)
            .map(|link| link.target().clone())
    };
    let outside = LinkTarget::External {
        href: "https://example.com/".into(),
    };
    assert_eq!(at(150.0, 150.0), Some(outside));
    assert_eq!(at(50.0, 50.0), Some(next_page()));
}

/// 音声の重ね合わせの区切りが指す字は、字のページの上の矩形になる。
#[test]
fn the_clips_of_a_media_overlay_are_found_on_a_text_page() {
    let smil = r#"<?xml version="1.0"?><smil xmlns="http://www.w3.org/ns/SMIL" version="3.0"><body><par><text src="c0.xhtml#a"/><audio src="a.mp3" clipBegin="0s" clipEnd="1s"/></par><par><text src="c0.xhtml#b"/><audio src="a.mp3" clipBegin="1s" clipEnd="2s"/></par></body></smil>"#;
    let body = r#"<p><span id="a">前の文</span><span id="b">後の文</span></p>"#;
    let (mut session, settings) = session_on(&overlaid_book("", &[(body, "")], Some(smil)));
    let layout = session
        .fixed_layout_page_typeset(0, &settings)
        .unwrap()
        .expect("the page");
    let chapter = session.book().chapter(0).expect("the chapter");
    let first = chapter
        .overlay_position_at(0)
        .unwrap()
        .expect("the first clip");
    let second = chapter
        .overlay_position_at(1_000)
        .unwrap()
        .expect("the second clip");
    assert!(first.anchor.is_matched() && second.anchor.is_matched());
    let rects = layout
        .page
        .rects_for_range(BookRange::new(first.position, second.position));
    assert!(!rects.is_empty());
    let holds = |c: char| {
        let cell = glyph(&layout, c);
        let (x, y) = (cell.x + cell.width / 2.0, cell.y + cell.height / 2.0);
        rects
            .iter()
            .any(|r| x >= r.x && x <= r.x + r.width && y >= r.y && y <= r.y + r.height)
    };
    assert!(holds('前') && !holds('後'), "{rects:?}");
}

#[test]
fn a_reflowable_item_on_its_own_paper_keeps_the_range_of_its_chapter() {
    let body = "<p>あいうえおかきくけこ</p>".repeat(200);
    let (mut session, settings) = session_of("", &[(&body, "rendition:layout-reflowable")]);
    let layout = session
        .fixed_layout_page_typeset(0, &settings)
        .unwrap()
        .expect("the page");
    let drawn = layout
        .page
        .items()
        .iter()
        .filter(|item| matches!(item, DisplayItem::Glyph(_)))
        .count();
    assert!(
        drawn > 0 && drawn < 2000,
        "only the first page is set: {drawn}"
    );
    let chars = session.book().chapter(0).unwrap().plain_text().unwrap();
    let range = layout.page.range().range();
    assert_eq!(range.start(), CharOffset::new(0));
    assert_eq!(range.end(), CharOffset::new(chars.chars().count()));
}

/// 字のページの本文の `<svg>` の中の `a` は、置いた絵の上のリンクになる。画像だけの `<svg>` は、
/// 絵を画像ごとに分けた後も、同じ所がリンクになる。
#[cfg(feature = "svg")]
#[test]
fn a_link_in_an_svg_of_a_text_page_is_an_area() {
    let svg = |inside: &str| {
        format!(
            "<p>あ</p><svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" viewBox=\"0 0 200 100\" width=\"200\" height=\"100\">{inside}</svg>"
        )
    };
    for inside in [
        "<a xlink:href=\"c0.xhtml\"><rect x=\"60\" y=\"10\" width=\"40\" height=\"40\"/></a>",
        "<a xlink:href=\"c0.xhtml\"><image x=\"60\" y=\"10\" width=\"40\" height=\"40\" preserveAspectRatio=\"none\" xlink:href=\"p.png\"/></a><image x=\"0\" y=\"60\" width=\"40\" height=\"40\" xlink:href=\"p.png\"/>",
    ] {
        let layout = typeset("", &svg(inside));
        let links = layout.page.links();
        assert_eq!(links.len(), 1, "{inside}: {links:?}");
        let area = links[0].rect();
        assert!(
            (area.width - 40.0).abs() < 0.01 && (area.height - 40.0).abs() < 0.01,
            "{inside}: {area:?}"
        );
    }
}
