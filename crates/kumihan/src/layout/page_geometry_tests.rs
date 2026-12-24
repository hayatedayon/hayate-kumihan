//! 余白の合成（`PageGeometry`）と、ページの箱を基準にする長さ。

use super::PageGeometry;
use crate::book::{Book, Chapter};
use crate::display::DisplayItem;
use crate::{Engine, LayoutSettings, WritingMode};

fn page(width: f32, height: f32, margin: f32) -> LayoutSettings {
    LayoutSettings {
        page_width: width,
        page_height: height,
        margin,
        ..LayoutSettings::default()
    }
}

fn insets(g: PageGeometry) -> [f32; 4] {
    [g.top, g.right, g.bottom, g.left]
}

#[test]
fn sides_beat_the_page_rule_which_beats_the_margin() {
    let rule = Some([10.0, 20.0, 30.0, 40.0]);
    let mut s = page(600.0, 900.0, 45.0);
    assert_eq!(insets(PageGeometry::compose(&s, false, None)), [45.0; 4]);
    assert_eq!(
        insets(PageGeometry::compose(&s, false, rule)),
        [10.0, 20.0, 30.0, 40.0]
    );
    assert_eq!(
        insets(PageGeometry::compose(&s, false, Some([0.0; 4]))),
        [45.0; 4]
    );
    s.margin_left = Some(80.0);
    assert_eq!(
        insets(PageGeometry::compose(&s, false, rule)),
        [45.0, 45.0, 45.0, 80.0]
    );
}

#[test]
fn the_max_line_length_goes_to_both_ends_of_the_line() {
    let mut s = page(600.0, 900.0, 45.0);
    s.max_line_length = Some(300.0);
    let horizontal = PageGeometry::compose(&s, false, None);
    assert_eq!(insets(horizontal), [45.0, 150.0, 45.0, 150.0]);
    assert_eq!(horizontal.content_width(), 300.0);
    let vertical = PageGeometry::compose(&s, true, None);
    assert_eq!(insets(vertical), [300.0, 45.0, 300.0, 45.0]);
    assert_eq!(vertical.content_height(), 300.0);
}

#[test]
fn each_margin_is_at_most_a_third_of_the_page() {
    let s = page(600.0, 900.0, 45.0);
    let geometry = PageGeometry::compose(&s, false, Some([1000.0; 4]));
    assert_eq!(insets(geometry), [300.0, 200.0, 300.0, 200.0]);
}

#[test]
fn the_same_margin_on_both_sides_gives_the_same_area_as_twice_the_margin() {
    let (width, height, margin) = (1086.7193_f32, 1545.1112_f32, 43.44671_f32);
    let geometry = PageGeometry::compose(&page(width, height, margin), false, None);
    assert_eq!(geometry.content_width(), width - margin * 2.0);
    assert_eq!(geometry.content_height(), height - margin * 2.0);
}

/// `vh` と `vw` は、余白を引く前のページの大きさを指す。
#[test]
fn viewport_units_read_the_page_whatever_the_margins() {
    let book = Book {
        chapters: vec![Chapter {
            href: "c.xhtml".into(),
            xhtml: "<html><body><p><span style=\"font-size:5vw\">あ</span><span style=\"font-size:5vh\">い</span></p></body></html>".into(),
            linear: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    let mut engine = Engine::builder().system_fonts(false).build();
    let family = engine
        .load_user_font_bytes(include_bytes!("../../tests/fonts/HayateTestSerif.ttf"))
        .unwrap()
        .families[0]
        .clone();
    for (margin, left) in [(0.0, None), (80.0, None), (45.0, Some(120.0))] {
        let mut settings = page(600.0, 900.0, margin);
        settings.margin_left = left;
        settings.writing_mode = Some(WritingMode::Horizontal);
        settings.font_family = family.clone();
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let widths: Vec<f32> = pages[0]
            .items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) => Some(g.cell_w),
                _ => None,
            })
            .collect();
        assert_eq!(widths, [30.0, 45.0], "{margin} {left:?}");
    }
}
