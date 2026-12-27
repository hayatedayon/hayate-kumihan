//! A float takes up room by where it lies, not by how many lines follow it.
#![cfg(feature = "epub")]

mod common;

use common::{epub_bytes, png_gray1, xhtml, EpubItem};
use hayate_kumihan::formats::Format;
use hayate_kumihan::{
    DisplayItem, Engine, LayoutSettings, LineBox, OpenOptions, Page, Rect, WritingMode,
};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);

const H: WritingMode = WritingMode::Horizontal;
const V: WritingMode = WritingMode::Vertical;
const MARGIN: f32 = 40.0;
const PAGE: (f32, f32) = (400.0, 600.0);

/// The pages of a floated 100x100 picture and `body` after it.
fn pages(body: &str, mode: WritingMode) -> Vec<Page> {
    lay_out(
        &format!(r#"<div><img style="float:left" src="f.png" alt=""/></div>{body}"#),
        mode,
    )
}

/// The pages of `body` alone.
fn pages_without_picture(body: &str, mode: WritingMode) -> Vec<Page> {
    lay_out(body, mode)
}

fn lay_out(body: &str, mode: WritingMode) -> Vec<Page> {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    settings.font_size = 16.0;
    settings.page_width = PAGE.0;
    settings.page_height = PAGE.1;
    settings.margin = Some(MARGIN);
    settings.writing_mode = Some(mode);
    let item = |id, href, media| EpubItem { id, href, media };
    let epub = epub_bytes(
        "t",
        &[
            item("c1", "c1.xhtml", "application/xhtml+xml"),
            item("f", "f.png", "image/png"),
        ],
        &["c1"],
        &[
            ("c1.xhtml", xhtml("", body).into_bytes()),
            ("f.png", png_gray1(100, 100)),
        ],
    );
    let book = OpenOptions::default()
        .open_bytes(&epub, Format::Epub)
        .unwrap();
    engine
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
}

/// The first of [`pages`].
fn page(body: &str, mode: WritingMode) -> Page {
    pages(body, mode).swap_remove(0)
}

fn picture(page: &Page) -> Rect {
    page.items()
        .iter()
        .find_map(|item| match item {
            DisplayItem::Image(image) => Some(image.rect()),
            _ => None,
        })
        .unwrap()
}

/// How far from the start edge of the page a line starts, in the direction in
/// which lines follow each other, and where its characters start in it.
fn place(line: &LineBox, mode: WritingMode) -> (f32, f32) {
    let rect = line.rect();
    if mode == H {
        (rect.y - MARGIN, rect.x - MARGIN)
    } else {
        (PAGE.0 - MARGIN - (rect.x + rect.width), rect.y - MARGIN)
    }
}

/// Lines past the picture start at the edge of the page again, and the lines
/// beside it do not. The first line of a paragraph may be indented.
fn assert_beside_only_where_the_picture_is(body: &str, mode: WritingMode) {
    let page = page(body, mode);
    let picture = picture(&page);
    let lines = page.lines();
    let pitch = lines
        .windows(2)
        .map(|pair| place(&pair[1], mode).0 - place(&pair[0], mode).0)
        .fold(f32::MAX, f32::min);
    // A float takes whole line pitches.
    let along = if mode == H {
        picture.height
    } else {
        picture.width
    };
    let end = (along / pitch).ceil() * pitch;
    let (mut beside, mut past) = (0, 0);
    for line in lines {
        let (top, start) = place(line, mode);
        if top + 0.5 >= end {
            past += 1;
            assert!(start < 20.0, "{body}: a line at {top} starts at {start}");
        } else {
            beside += 1;
            assert!(start > 90.0, "{body}: a line at {top} starts at {start}");
        }
    }
    assert!(beside > 0 && past > 2, "{body}: {beside} {past}");
}

fn text() -> String {
    "あ".repeat(240)
}

#[test]
fn a_margin_beside_a_float_counts() {
    for mode in [H, V] {
        let edge = if mode == H { "top" } else { "right" };
        // A margin at the head of a page is dropped, so a line comes first.
        let body = format!(
            r#"<p>あ</p><p style="margin-{edge}: 70px">{}</p>"#,
            "あ".repeat(160)
        );
        assert_beside_only_where_the_picture_is(&body, mode);
    }
}

#[test]
fn a_heading_beside_a_float_counts_its_whole_height() {
    for mode in [H, V] {
        // Short enough for the heading and the paragraph to share the page.
        let body = format!(
            r#"<h1 style="font-size: 3em; margin: 0">あ</h1><p>{}</p>"#,
            "あ".repeat(200)
        );
        assert_beside_only_where_the_picture_is(&body, mode);
    }
}

#[test]
fn lines_of_one_pitch_beside_a_float_are_as_before() {
    for mode in [H, V] {
        assert_beside_only_where_the_picture_is(&format!("<p>{}</p>", text()), mode);
    }
}

/// Where each line of the `い` paragraph starts, on every page after the first.
fn starts_after_the_first_page(pages: &[Page], mode: WritingMode) -> Vec<f32> {
    let mut starts = Vec::new();
    for page in &pages[1..] {
        // A page with the picture on it has lines beside the picture.
        if page
            .items()
            .iter()
            .any(|item| matches!(item, DisplayItem::Image(_)))
        {
            continue;
        }
        let mut lines: Vec<(f32, f32)> = Vec::new();
        for item in page.items() {
            let DisplayItem::Glyph(glyph) = item else {
                continue;
            };
            if glyph.source_char() != 'い' {
                continue;
            }
            let cell = glyph.cell();
            let (across, along) = if mode == H {
                (cell.y, cell.x - MARGIN)
            } else {
                (cell.x, cell.y - MARGIN)
            };
            match lines.iter_mut().find(|line| (line.0 - across).abs() < 1.0) {
                Some(line) => line.1 = line.1.min(along),
                None => lines.push((across, along)),
            }
        }
        starts.extend(lines.iter().map(|line| line.1));
    }
    starts
}

/// The picture stays on the first page: what starts beside it and runs onto the
/// next page does not leave the lines there narrowed.
fn assert_the_next_page_is_clear(block: impl Fn(usize) -> String) {
    for mode in [H, V] {
        let mut crossed = 0;
        for count in 1..60 {
            let body = format!("{}<p>{}</p>", block(count), "い".repeat(120));
            let pages = pages(&body, mode);
            if pages.len() < 2 {
                continue;
            }
            crossed += 1;
            for start in starts_after_the_first_page(&pages, mode) {
                assert!(start < 20.0, "{mode:?}, {count}: a line starts at {start}");
            }
        }
        assert!(crossed > 0);
    }
}

#[test]
fn a_float_does_not_narrow_the_page_after_a_table() {
    assert_the_next_page_is_clear(|rows| {
        format!("<table>{}</table>", "<tr><td>あ</td></tr>".repeat(rows))
    });
}

#[test]
fn a_float_does_not_narrow_the_page_after_columns() {
    assert_the_next_page_is_clear(|lines| {
        format!(
            r#"<div style="column-count: 2"><p>{}</p></div>"#,
            "あ".repeat(lines * 20)
        )
    });
}

#[test]
fn a_float_does_not_narrow_the_page_after_a_box_of_the_other_direction() {
    for (mode, turned) in [(H, "vertical-rl"), (V, "horizontal-tb")] {
        let mut crossed = 0;
        for count in 1..60 {
            let body = format!(
                r#"<div style="writing-mode: {turned}"><p>{}</p></div><p>{}</p>"#,
                "あ".repeat(count * 20),
                "い".repeat(120)
            );
            let pages = pages(&body, mode);
            if pages.len() < 2 {
                continue;
            }
            crossed += 1;
            for start in starts_after_the_first_page(&pages, mode) {
                assert!(start < 20.0, "{mode:?}, {count}: a line starts at {start}");
            }
        }
        assert!(crossed > 0);
    }
}

/// A heading stays with the start of the paragraph after it, whatever the length
/// of the paragraph and with or without a picture beside them.
fn assert_heading_keeps_its_paragraph(picture: bool) {
    for mode in [H, V] {
        for count in 1..80 {
            let body = format!(
                r#"<h1 style="font-size: 3em; margin: 0">う</h1><p>{}</p>"#,
                "い".repeat(count * 8)
            );
            let pages = if picture {
                pages(&body, mode)
            } else {
                pages_without_picture(&body, mode)
            };
            let has = |page: &Page, ch| {
                page.items()
                    .iter()
                    .any(|item| matches!(item, DisplayItem::Glyph(g) if g.source_char() == ch))
            };
            for (n, page) in pages.iter().enumerate() {
                assert!(
                    !has(page, 'う') || has(page, 'い'),
                    "{mode:?}, {count}: the heading is alone on page {n}"
                );
            }
        }
    }
}

#[test]
fn a_heading_is_not_left_behind_by_its_paragraph() {
    assert_heading_keeps_its_paragraph(false);
}

#[test]
fn a_heading_beside_a_float_is_not_left_behind_by_its_paragraph() {
    assert_heading_keeps_its_paragraph(true);
}

/// A paragraph beside a picture moves to the next page whole only when it would
/// leave a single line there, counted as the lines are laid out.
#[test]
fn a_paragraph_beside_a_float_is_measured_at_the_width_it_gets() {
    let has = |page: &Page| {
        page.items()
            .iter()
            .any(|item| matches!(item, DisplayItem::Glyph(g) if g.source_char() == 'い'))
    };
    for mode in [H, V] {
        for count in 200..400 {
            let text = "い".repeat(count);
            let split = pages(
                &format!(r#"<p>あ</p><p style="widows: 1; orphans: 1">{text}</p>"#),
                mode,
            );
            if split.len() < 2 {
                continue;
            }
            let carried = split[1]
                .lines()
                .iter()
                .filter(|line| !line.rect().is_empty())
                .count();
            let kept = pages(&format!("<p>あ</p><p>{text}</p>"), mode);
            assert!(
                carried < 2 || has(&kept[0]),
                "{mode:?}, {count}: the whole paragraph moved"
            );
        }
    }
}

/// A line cut short by a picture at the foot of a page is cut again on the next.
#[test]
fn a_line_carried_to_the_next_page_has_the_length_of_that_page() {
    for mode in [H, V] {
        let edge = if mode == H { "top" } else { "right" };
        for lead in 1..30 {
            let body = format!(
                r#"{}<div><img style="float:left" src="f.png" alt=""/></div><p style="margin: 0; margin-{edge}: 10px">{}</p>"#,
                r#"<p style="margin: 0">あ</p>"#.repeat(lead),
                "い".repeat(300)
            );
            let pages = pages_without_picture(&body, mode);
            for start in starts_after_the_first_page(&pages, mode) {
                assert!(start < 20.0, "{mode:?}, {lead}: a line starts at {start}");
            }
        }
    }
}
