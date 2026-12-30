//! A rectangle read from a page can be put on another page.

use hayate_kumihan::{Color, Item, Page, Rect, RectPlacement};

#[test]
fn a_copy_of_a_highlight_is_an_ordinary_rectangle() {
    let mut first = Page::new((100.0, 100.0));
    first.insert_behind_text(vec![RectPlacement::new(
        Rect::new(10.0, 10.0, 20.0, 20.0),
        Color::rgb(255, 230, 0),
    )]);
    let Some(Item::Rect(highlight)) = first.items().next() else {
        panic!("the highlight is a rectangle");
    };

    let mut second = Page::new((100.0, 100.0));
    second.push_rect(highlight.to_placement());
    second.clear_highlights();
    assert_eq!(second.items().count(), 1);

    // The page it was read from still takes its highlight away.
    first.clear_highlights();
    assert_eq!(first.items().count(), 0);
}
