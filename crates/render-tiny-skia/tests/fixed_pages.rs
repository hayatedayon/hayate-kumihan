//! What a fixed-layout text page draws stays on its paper, after `transform` too.

use std::io::Write;

use hayate_kumihan::{formats::Format, Engine, LayoutSettings, OpenOptions, Page};
use hayate_kumihan_render_tiny_skia::{RenderOptions, Renderer};
use tiny_skia::{Pixmap, PremultipliedColorU8};

/// The page is wider than the paper, so the paper is from x = 100 to 900.
const PAGE_W: f32 = 1000.0;
const PAGE_H: f32 = 1200.0;

fn book(body: &str) -> Vec<u8> {
    let xhtml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>t</title><meta name="viewport" content="width=800, height=1200"/></head><body>{body}</body></html>"#
    );
    let opf = r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">x</dc:identifier><dc:title>t</dc:title><dc:language>ja</dc:language><meta property="rendition:layout">pre-paginated</meta></metadata><manifest><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c"/></spine></package>"#;
    let container = r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
    let mut buf = Vec::new();
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
    for (name, data) in [
        ("META-INF/container.xml", container),
        ("content.opf", opf),
        ("c.xhtml", xhtml.as_str()),
    ] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(data.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    buf
}

/// The drawn page.
fn drawn(body: &str) -> Pixmap {
    drawn_at(body, 1.0)
}

fn drawn_at(body: &str, scale: f32) -> Pixmap {
    let mut engine = Engine::new();
    let mut settings = LayoutSettings::default();
    settings.font_family = engine
        .load_user_font_bytes(include_bytes!(
            "../../kumihan/tests/fonts/HayateTestSerif.ttf"
        ))
        .expect("test font")
        .families
        .remove(0);
    let book = OpenOptions::default()
        .open_bytes(&book(body), Format::Epub)
        .unwrap();
    let mut session = engine.session(book).unwrap();
    let page: Page = session
        .fixed_layout_single_page_typeset(0, PAGE_W, PAGE_H, &settings)
        .unwrap()
        .expect("page 0")
        .page;
    Renderer::new()
        .render(&page, &RenderOptions::new(scale))
        .unwrap()
        .into_pixmap()
}

fn dark(pixel: &PremultipliedColorU8) -> bool {
    pixel.alpha() > 128 && pixel.red() < 96
}

/// The columns of the drawn page that have dark pixels.
fn inked_columns(body: &str) -> Vec<bool> {
    let pixmap = drawn(body);
    let width = pixmap.width() as usize;
    let mut columns = vec![false; width];
    for (i, pixel) in pixmap.pixels().iter().enumerate() {
        if dark(pixel) {
            columns[i % width] = true;
        }
    }
    columns
}

#[test]
fn what_a_transform_moves_across_the_edge_is_cut_at_the_edge() {
    for transform in [
        "translate(150px,0)",
        "translate(150px,0) scale(1.5)",
        "translate(150px,0) rotate(20deg)",
    ] {
        let columns = inked_columns(&format!(
            r#"<div style="position:absolute;left:600px;top:300px;width:200px;font-size:100px;transform:{transform}">口口</div>"#
        ));
        assert!(
            columns[850..900].contains(&true),
            "{transform}: nothing near the edge"
        );
        assert!(
            !columns[901..].contains(&true),
            "{transform}: drawn outside the paper"
        );
    }
}

#[test]
fn rounded_corners_stay_round_when_the_box_is_cut_at_the_edge() {
    let pixmap = drawn(
        r#"<div style="position:absolute;left:600px;top:300px;box-sizing:border-box;width:400px;height:400px;padding:180px 0 0 100px;background:#000;clip-path:inset(0 round 100px)">口</div>"#,
    );
    let top = |column: u32| {
        (0..pixmap.height()).find(|&row| pixmap.pixel(column, row).is_some_and(|p| dark(&p)))
    };
    let corner = top(702).expect("the box");
    let middle = top(850).expect("the box");
    assert!(
        corner > middle + 50,
        "the corner is square: {corner} {middle}"
    );
    assert!(top(905).is_none(), "drawn outside the paper");
}

#[test]
fn a_round_clip_cut_at_the_edge_stays_round_when_drawn_large() {
    const SCALE: f32 = 4.0;
    let pixmap = drawn_at(
        r#"<div style="position:absolute;left:400px;top:0;width:800px;height:800px;background:#000;clip-path:circle(400px at 400px 400px)">口</div>"#,
        SCALE,
    );
    // 紙は x=100 から始まるので、円の中心は (900, 400)。右の半分は紙の外で切れる。
    // 左上の弧の上で、円周から内へ 0.3px の点は塗り、外へ 0.3px の点は塗らない。
    for step in 0..40 {
        let angle = (180.0 + 2.0 * step as f32 + 0.3).to_radians();
        let at = |radius: f32| {
            let x = (900.0 + radius * angle.cos()) * SCALE;
            let y = (400.0 + radius * angle.sin()) * SCALE;
            pixmap.pixel(x as u32, y as u32).is_some_and(|p| dark(&p))
        };
        assert!(at(399.7), "inside is not filled at {step}");
        assert!(!at(400.5), "outside is filled at {step}");
    }
}

#[test]
fn a_book_made_large_and_scaled_down_keeps_what_is_on_the_paper() {
    let columns = inked_columns(
        r#"<div style="margin:0 0 0 200px;font-size:400px;white-space:nowrap;transform:scale(0.25);transform-origin:0 0">口口口口口口口口口口</div>"#,
    );
    assert!(
        columns[860..890].contains(&true),
        "the glyph at the edge is cut away"
    );
    assert!(!columns[901..].contains(&true), "drawn outside the paper");
}

#[test]
fn a_box_past_the_edge_is_as_wide_as_its_line_that_cannot_break() {
    let columns = inked_columns(
        r#"<div style="position:absolute;left:100%;top:300px;font-size:100px;white-space:nowrap;transform:translateX(-50%)">口口口口</div>"#,
    );
    assert!(
        columns[720..790].contains(&true),
        "the box is not moved back by half of its line"
    );
    assert!(!columns[901..].contains(&true), "drawn outside the paper");
}
