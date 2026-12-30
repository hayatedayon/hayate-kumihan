//! Layers in the items of a page: where they open and close, and what keeps
//! them in step with the items when the page changes.

use hayate_kumihan::Color;
use hayate_kumihan::{FilterFn, GroupEffects, Item, Page, Rect, RectPlacement};

fn page(count: u32) -> Page {
    let mut page = Page::new((400.0, 400.0));
    for i in 0..count {
        let x = (i * 10) as f32;
        page.push_rect(RectPlacement::new(
            Rect::new(x, 0.0, 10.0, 10.0),
            Color::rgb(i as u8, 0, 0),
        ));
    }
    page
}

fn layer(page: &mut Page, range: std::ops::Range<usize>) {
    let mut effects = GroupEffects::default();
    effects.opacity = 0.5;
    page.layer_for_tests(range, Rect::new(0.0, 0.0, 400.0, 400.0), None, effects)
        .unwrap();
}

/// The items as text: `(` and `)` for a layer, the red of a rectangle.
fn shape<'a>(items: impl Iterator<Item = Item<'a>>) -> String {
    items
        .map(|item| match item {
            Item::PushLayer(_) => "(".to_owned(),
            Item::PopLayer => ")".to_owned(),
            Item::Rect(rect) => rect.color().r.to_string(),
            _ => "?".to_owned(),
        })
        .collect()
}

#[test]
fn layers_open_and_close_around_their_items() {
    let mut page = page(6);
    layer(&mut page, 1..5);
    layer(&mut page, 2..4);
    layer(&mut page, 5..6);
    assert_eq!(shape(page.items()), "0(1(23)4)(5)");
    assert_eq!(shape(page.items().rev()), ")5()4)32(1(0");
}

#[test]
fn a_layer_may_not_overlap_another_in_part() {
    let mut page = page(6);
    layer(&mut page, 1..4);
    let outside = Rect::new(0.0, 0.0, 400.0, 400.0);
    assert!(page
        .layer_for_tests(3..5, outside, None, GroupEffects::default())
        .is_err());
    assert!(page
        .layer_for_tests(2..2, outside, None, GroupEffects::default())
        .is_err());
    assert_eq!(shape(page.items()), "0(123)45");
}

#[test]
fn only_the_layers_that_hold_wanted_items_are_given() {
    let mut page = page(6);
    layer(&mut page, 0..2);
    layer(&mut page, 3..6);
    let near = Rect::new(31.0, 1.0, 18.0, 5.0);
    let items = shape(page.items_in(near));
    assert!(items.contains("(34") && !items.contains("(0"), "{items}");
}

#[test]
fn removing_items_keeps_the_layers_around_the_rest() {
    let mut page = page(6);
    layer(&mut page, 1..5);
    layer(&mut page, 2..4);
    page.retain_items(
        |item| !matches!(item, Item::Rect(r) if r.color().r == 2 || r.color().r == 3),
    );
    assert_eq!(shape(page.items()), "0(14)5");
}

#[test]
fn a_moved_page_moves_the_layer_with_its_items() {
    let mut page = page(3);
    layer(&mut page, 0..3);
    page.translate(5.0, 7.0);
    let Some(Item::PushLayer(layer)) = page.items().next() else {
        panic!("a layer");
    };
    assert_eq!(layer.frame(), Rect::new(5.0, 7.0, 400.0, 400.0));
    assert!(layer.bounds().contains((6.0, 8.0)), "{:?}", layer.bounds());
}

#[test]
fn the_bounds_of_a_layer_add_up_the_reach_of_the_layers_inside() {
    let mut page = page(1);
    let outside = Rect::new(0.0, 0.0, 400.0, 400.0);
    for radius in [1.0, 2.0, 4.0] {
        let mut effects = GroupEffects::default();
        effects.filter.push(FilterFn::Blur(radius));
        page.layer_for_tests(0..1, outside, None, effects).unwrap();
    }
    let bounds: Vec<Rect> = page
        .items()
        .filter_map(|item| match item {
            Item::PushLayer(layer) => Some(layer.bounds()),
            _ => None,
        })
        .collect();
    // A blur reaches twice its radius to every side.
    let item = page
        .items()
        .find(|item| matches!(item, Item::Rect(_)))
        .expect("a rect")
        .paint_bounds();
    let grown = |by: f32| {
        Rect::new(
            item.x - by,
            item.y - by,
            item.width + 2.0 * by,
            item.height + 2.0 * by,
        )
    };
    assert_eq!(bounds, [grown(14.0), grown(12.0), grown(8.0)]);
}

#[test]
fn a_page_takes_layers_only_so_deep_and_so_many() {
    let outside = Rect::new(0.0, 0.0, 400.0, 400.0);
    let mut deep = page(1);
    for _ in 0..8 {
        layer(&mut deep, 0..1);
    }
    assert!(deep
        .layer_for_tests(0..1, outside, None, GroupEffects::default())
        .is_err());

    let mut many = page(1025);
    for i in 0..1024 {
        layer(&mut many, i..i + 1);
    }
    assert!(many
        .layer_for_tests(1024..1025, outside, None, GroupEffects::default())
        .is_err());
}

#[test]
fn a_page_says_whether_it_has_a_backdrop_filter() {
    let mut page = page(3);
    assert!(!page.has_backdrop_filters());
    let mut frosted = RectPlacement::new(Rect::new(0.0, 0.0, 10.0, 10.0), Color::rgb(0, 0, 0));
    frosted
        .effects_mut()
        .backdrop_filter
        .push(FilterFn::Blur(2.0));
    page.push_rect(frosted);
    assert!(page.has_backdrop_filters());
}
