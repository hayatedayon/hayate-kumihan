use super::super::group::{add, Groups};
use super::super::view::Source;
use super::super::{
    ClipCoord, ClipPath, DisplayEffects, DisplayItem, FilterFn, GlyphKind, GlyphPlacement,
    ImageHandle, ImageMeta, ImagePlacement, PaintTile, Rect, RectMark, RectPlacement, Shadow,
    Transform, CONTINUES_CLUSTER, HIDDEN, SIDEWAYS,
};
use super::super::{GroupEffects, Item, Items};
use super::{Packed, REWRITTEN, SAME_RUN, SECOND_PAIR};
use crate::color::Color;
use crate::fonts::{FontId, FontWeight};
use crate::DecodedImage;
use std::sync::Arc;

fn glyph(x: f32, y: f32, at: u32) -> GlyphPlacement {
    GlyphPlacement {
        font_id: FontId(fontdb::ID::dummy()),
        effects: None,
        x,
        y,
        cell_w: 16.0,
        cell_h: 16.0,
        font_size: 16.0,
        char_offset: at,
        z_index: 0,
        color: Color::rgb(0, 0, 0),
        ch: 'あ',
        draw: 0,
        offset: [0, 0],
        glyph_id: 7,
        weight: FontWeight(400),
        char_len: 1,
        kind: GlyphKind::Text,
    }
}

fn line(count: u32) -> Vec<DisplayItem> {
    (0..count)
        .map(|i| DisplayItem::Glyph(glyph(i as f32 * 16.0, 8.0, i)))
        .collect()
}

fn rect(x: f32, effects: Option<Arc<DisplayEffects>>, mark: RectMark) -> DisplayItem {
    DisplayItem::Rect(RectPlacement {
        rect: Rect {
            x,
            y: -0.0,
            width: f32::NAN,
            height: 1.0,
        },
        color: Color::rgb(1, 2, 3),
        corner_radii: [0.0, -0.0, 2.0, f32::NAN],
        effects,
        z_index: -1,
        mark,
    })
}

fn image() -> DisplayItem {
    DisplayItem::Image(ImagePlacement {
        rect: Rect {
            x: 1.0,
            y: 2.0,
            width: 3.0,
            height: 4.0,
        },
        image: ImageHandle::from_decoded(DecodedImage::new(1, 1, vec![0; 4]).expect("one pixel")),
        meta: Some(Box::new(ImageMeta::default())),
        intrinsic_width: 3,
        intrinsic_height: 4,
        corner_radius: 0.0,
        effects: None,
        z_index: 0,
    })
}

fn same_effects_ptr(a: &Option<Arc<DisplayEffects>>, b: &Option<Arc<DisplayEffects>>) {
    match (a, b) {
        (None, None) => {}
        (Some(a), Some(b)) => assert!(Arc::ptr_eq(a, b), "effects are another allocation"),
        _ => panic!("effects differ"),
    }
}

fn assert_same(before: &DisplayItem, after: &DisplayItem) {
    let rect_bits = |r: &Rect| [r.x, r.y, r.width, r.height].map(f32::to_bits);
    match (before, after) {
        (DisplayItem::Glyph(a), DisplayItem::Glyph(b)) => {
            let GlyphPlacement {
                font_id,
                effects,
                x,
                y,
                cell_w,
                cell_h,
                font_size,
                char_offset,
                z_index,
                color,
                ch,
                draw,
                offset,
                glyph_id,
                weight,
                char_len,
                kind,
            } = a;
            same_effects_ptr(effects, &b.effects);
            assert!(*font_id == b.font_id);
            assert_eq!(
                [x, y, cell_w, cell_h, font_size].map(|v| v.to_bits()),
                [b.x, b.y, b.cell_w, b.cell_h, b.font_size].map(f32::to_bits)
            );
            assert_eq!(
                (char_offset, z_index, color, ch, draw, offset),
                (
                    &b.char_offset,
                    &b.z_index,
                    &b.color,
                    &b.ch,
                    &b.draw,
                    &b.offset
                )
            );
            assert_eq!(
                (glyph_id, weight, char_len, kind),
                (&b.glyph_id, &b.weight, &b.char_len, &b.kind)
            );
        }
        (DisplayItem::Rect(a), DisplayItem::Rect(b)) => {
            assert_eq!(rect_bits(&a.rect), rect_bits(&b.rect));
            assert_eq!(a.color, b.color);
            assert_eq!(
                a.corner_radii.map(f32::to_bits),
                b.corner_radii.map(f32::to_bits)
            );
            assert_eq!(a.z_index, b.z_index);
            assert_eq!(format!("{:?}", a.mark), format!("{:?}", b.mark));
        }
        (DisplayItem::Image(a), DisplayItem::Image(b)) => {
            assert_eq!(rect_bits(&a.rect), rect_bits(&b.rect));
            assert_eq!(format!("{a:?}"), format!("{b:?}"));
        }
        _ => panic!("another kind of item: {before:?} / {after:?}"),
    }
}

/// 詰めて解き、項目が全部ビットで戻ることを確かめる。`effects` は重ねた矩形だけ別の `Arc` でよい。
fn round_trip(items: Vec<DisplayItem>, vertical: bool) -> Packed {
    let packed =
        Packed::pack(items.clone(), vertical).unwrap_or_else(|_| panic!("the page should pack"));
    let back = packed.unpack();
    assert_eq!(items.len(), back.len());
    for (a, b) in items.iter().zip(&back) {
        assert_same(a, b);
    }
    packed
}

#[test]
fn a_line_of_the_same_style_is_one_segment() {
    for vertical in [false, true] {
        let packed = round_trip(line(100), vertical);
        // 縦に並べると字ごとに `main` が同じになり、交わる向きが変わる。
        if !vertical {
            assert_eq!((packed.segments.len(), packed.styles.len()), (1, 1));
        }
        assert_eq!(packed.glyphs.len(), 100);
    }
}

#[test]
fn an_empty_page_round_trips() {
    round_trip(Vec::new(), false);
}

#[test]
fn glyphs_stay_small() {
    assert_eq!(std::mem::size_of::<super::Glyph12>(), 12);
    assert_eq!(std::mem::size_of::<super::Segment>(), 36);
}

#[test]
fn values_keep_their_bits() {
    let mut a = glyph(-0.0, f32::NAN, 0);
    a.cell_w = -0.0;
    a.cell_h = f32::NAN;
    a.font_size = f32::from_bits(0x7fc0_0001);
    a.ch = '\u{10ffff}';
    a.glyph_id = u16::MAX;
    a.offset = [i16::MIN, i16::MAX];
    a.z_index = i32::MIN;
    a.draw = SIDEWAYS | CONTINUES_CLUSTER | HIDDEN;
    a.kind = GlyphKind::Described;
    let mut b = a.clone();
    b.x = 0.0;
    b.offset = [0, 0];
    b.draw = SIDEWAYS;
    let items = vec![DisplayItem::Glyph(a), DisplayItem::Glyph(b)];
    round_trip(items.clone(), false);
    round_trip(items, true);
}

#[test]
fn lengths_and_offsets_past_their_fields_round_trip() {
    let lens = [0, 1, 6, 7, 8, 65535, 7, 65535, 65535, 1];
    let offsets = [
        70_000,
        0,
        65_535,
        65_536,
        u32::MAX,
        3,
        2,
        1,
        200_000,
        200_001,
    ];
    let items = lens
        .iter()
        .zip(offsets)
        .enumerate()
        .map(|(i, (&len, at))| {
            let mut g = glyph(i as f32, 0.0, at);
            g.char_len = len;
            DisplayItem::Glyph(g)
        })
        .collect();
    round_trip(items, false);
}

#[test]
fn two_pairs_alternate_within_a_segment_and_a_third_starts_another() {
    let mut items = Vec::new();
    for i in 0..40u32 {
        let mut g = glyph(i as f32, if i % 2 == 0 { 0.0 } else { 3.0 }, i);
        g.color = Color::rgb((i % 2) as u8, 0, 0);
        items.push(DisplayItem::Glyph(g));
    }
    let packed = round_trip(items.clone(), false);
    assert_eq!((packed.segments.len(), packed.styles.len()), (1, 2));
    assert_eq!(packed.segments[0].flags, SECOND_PAIR);

    items.push(DisplayItem::Glyph(glyph(0.0, 9.0, 40)));
    let packed = round_trip(items, false);
    assert_eq!((packed.segments.len(), packed.styles.len()), (2, 2));
}

#[test]
fn pairs_that_differ_only_in_position_share_a_run() {
    let items = vec![
        DisplayItem::Glyph(glyph(0.0, 0.0, 0)),
        DisplayItem::Glyph(glyph(16.0, 2.0, 1)),
    ];
    let packed = round_trip(items, false);
    assert_eq!(packed.segments[0].flags, SECOND_PAIR | SAME_RUN);
}

#[test]
fn every_glyph_in_its_own_column_round_trips() {
    let items = (0..500u32)
        .map(|i| DisplayItem::Glyph(glyph(8.0, i as f32 * 16.0, i)))
        .collect();
    round_trip(items, false);
}

#[test]
fn more_sizes_than_the_table_holds_round_trip() {
    let items = (0..200u32)
        .map(|i| {
            let mut g = glyph(i as f32, 0.0, i);
            g.cell_w = (i % 100) as f32;
            DisplayItem::Glyph(g)
        })
        .collect();
    let packed = round_trip(items, false);
    assert_eq!(packed.extents.len(), 63);
    assert_eq!(packed.extent_more.len(), 74);
}

#[test]
fn more_styles_than_u16_holds_round_trip() {
    let items = (0..70_000u32)
        .map(|i| {
            let mut g = glyph(i as f32, 0.0, i);
            g.z_index = i as i32;
            DisplayItem::Glyph(g)
        })
        .collect();
    let packed = round_trip(items, false);
    assert_eq!(packed.styles.len(), 70_000);
}

#[test]
fn glyph_effects_keep_their_allocation() {
    let effects = Arc::new(DisplayEffects::default());
    let other = Arc::new(DisplayEffects::default());
    let items = (0..30u32)
        .map(|i| {
            let mut g = glyph(i as f32, 0.0, i);
            g.effects = match i % 3 {
                0 => None,
                1 => Some(effects.clone()),
                _ => Some(other.clone()),
            };
            DisplayItem::Glyph(g)
        })
        .collect();
    let packed = round_trip(items, false);
    assert_eq!(packed.styles.len(), 3);
    drop(packed);
    assert_eq!(Arc::strong_count(&effects), 1);
}

#[test]
fn items_keep_their_order() {
    let marks = [
        RectMark::Plain,
        RectMark::Glyph([1.0, -0.0, f32::NAN]),
        RectMark::Added,
    ];
    let mut items = vec![rect(0.0, None, marks[0]), image()];
    for i in 0..9 {
        items.push(DisplayItem::Glyph(glyph(i as f32, 0.0, i)));
        items.push(rect(i as f32, None, marks[i as usize % 3]));
        if i % 4 == 0 {
            items.push(image());
        }
    }
    items.push(image());
    let packed = round_trip(items, true);
    assert_eq!(packed.rect_styles.len(), 3);
}

#[test]
fn rectangle_styles_merge_only_when_every_bit_is_the_same() {
    let shadow = |blur: f32| {
        Arc::new(DisplayEffects {
            shadow: vec![Shadow {
                dx: 1.0,
                dy: 1.0,
                blur,
                spread: 0.0,
                color: Color::rgb(0, 0, 0),
                inset: false,
            }],
            ..DisplayEffects::default()
        })
    };
    let first = shadow(0.0);
    let items = vec![
        rect(0.0, Some(first.clone()), RectMark::Plain),
        rect(1.0, Some(first.clone()), RectMark::Plain),
        rect(2.0, Some(shadow(0.0)), RectMark::Plain),
        rect(3.0, Some(shadow(-0.0)), RectMark::Plain),
        rect(4.0, None, RectMark::Plain),
        rect(
            5.0,
            Some(Arc::new(DisplayEffects::default())),
            RectMark::Plain,
        ),
    ];
    let packed = Packed::pack(items, false).unwrap_or_else(|_| panic!("the page should pack"));
    assert_eq!(packed.rect_styles.len(), 4);
}

#[test]
fn rectangle_styles_that_differ_only_in_effects_stay_apart() {
    let turned = |at: f32| {
        Arc::new(DisplayEffects {
            transform: Some(Transform([1.0, 0.0, 0.0, 1.0, at, 0.0])),
            ..DisplayEffects::default()
        })
    };
    let items = (0..5_000u32)
        .map(|i| rect(i as f32, Some(turned((i % 2_500) as f32)), RectMark::Plain))
        .collect();
    let packed = Packed::pack(items, false).unwrap_or_else(|_| panic!("the page should pack"));
    assert_eq!(packed.rect_styles.len(), 2_500);
}

#[test]
fn every_effect_field_is_compared() {
    let base = DisplayEffects::default;
    let area = Rect {
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
    };
    let tile = PaintTile::new(area);
    let changed: Vec<DisplayEffects> = vec![
        DisplayEffects {
            clip: Some(ClipPath::Circle {
                radius: ClipCoord {
                    value: 1.0,
                    percent: false,
                },
                cx: ClipCoord {
                    value: 1.0,
                    percent: true,
                },
                cy: ClipCoord {
                    value: 1.0,
                    percent: true,
                },
            }),
            ..base()
        },
        DisplayEffects {
            clip: Some(ClipPath::PageRect {
                x: 0.0,
                y: 0.0,
                w: 1.0,
                h: 1.0,
            }),
            ..base()
        },
        DisplayEffects {
            filter: vec![FilterFn::Blur(1.0)],
            ..base()
        },
        DisplayEffects {
            backdrop_filter: vec![FilterFn::Blur(1.0)],
            ..base()
        },
        DisplayEffects {
            filter: vec![FilterFn::Opacity(1.0)],
            ..base()
        },
        DisplayEffects {
            filter: vec![FilterFn::DropShadow(Shadow {
                dx: 1.0,
                dy: 0.0,
                blur: 0.0,
                spread: 0.0,
                color: Color::rgb(0, 0, 0),
                inset: false,
            })],
            ..base()
        },
        DisplayEffects {
            paint_marks: 1,
            ..base()
        },
        DisplayEffects {
            paint_faded: 1,
            ..base()
        },
        DisplayEffects {
            spread_page: 1,
            ..base()
        },
        DisplayEffects {
            clip_center_px: (-0.0, 0.0),
            ..base()
        },
        DisplayEffects {
            tile: Some(tile),
            ..base()
        },
        DisplayEffects {
            tile: Some(tile.with_steps(Some(0.0), None)),
            ..base()
        },
        DisplayEffects {
            tile: Some(tile.with_steps(None, Some(0.0))),
            ..base()
        },
        DisplayEffects {
            tile: Some(PaintTile::new(Rect { x: -0.0, ..area })),
            ..base()
        },
        DisplayEffects {
            reference_box: Some(area),
            ..base()
        },
        DisplayEffects {
            reference_box: Some(Rect { x: -0.0, ..area }),
            ..base()
        },
    ];
    for one in &changed {
        assert!(super::same_bits(one, &one.clone()), "{one:?}");
        for other in changed.iter().chain([&base()]) {
            if !std::ptr::eq(one, other) {
                assert!(!super::same_bits(one, other), "{one:?} / {other:?}");
            }
        }
    }
}

fn shown(packed: &Packed, items: &[DisplayItem]) {
    let back = packed.unpack();
    assert_eq!(items.len(), back.len());
    assert_eq!(items.len(), packed.len());
    for (a, b) in items.iter().zip(&back) {
        assert_same(a, b);
    }
}

fn mixed() -> Vec<DisplayItem> {
    let mut items = vec![image()];
    for i in 0..8 {
        items.push(DisplayItem::Glyph(glyph(i as f32, -0.0, i)));
        items.push(rect(i as f32, None, RectMark::Plain));
    }
    items.push(image());
    items
}

#[test]
fn a_rectangle_goes_in_at_any_item_number() {
    let added = || match rect(99.0, None, RectMark::Added) {
        DisplayItem::Rect(r) => r,
        _ => unreachable!(),
    };
    for at in [0, 1, 2, 9, mixed().len()] {
        let mut items = mixed();
        let mut packed = round_trip(items.clone(), false);
        packed.insert_rect(at, added());
        items.insert(at, DisplayItem::Rect(added()));
        shown(&packed, &items);
    }
    // 同じ字の前へ続けて入れると、与えた順になる。
    let mut items = mixed();
    let mut packed = round_trip(items.clone(), false);
    for (n, x) in [(3, 1.0), (4, 2.0)] {
        let DisplayItem::Rect(r) = rect(x, None, RectMark::Added) else {
            unreachable!()
        };
        packed.insert_rect(n, r.clone());
        items.insert(n, DisplayItem::Rect(r));
    }
    shown(&packed, &items);
}

#[test]
fn many_rectangles_keep_the_style_table_flat() {
    let mut packed = round_trip(line(10), false);
    for i in 0..20_000u32 {
        let DisplayItem::Rect(mut r) = rect(i as f32, None, RectMark::Added) else {
            unreachable!()
        };
        r.color = Color::rgb((i % 2) as u8, 0, 0);
        packed.insert_rect(packed.len(), r);
    }
    assert_eq!(packed.len(), 20_010);
    packed.remove_added_rects();
    assert_eq!((packed.len(), packed.rect_styles.len()), (10, 0));
    shown(&packed, &line(10));
}

#[test]
fn removing_added_rectangles_leaves_the_others_in_place() {
    let mut items = mixed();
    for at in [0, 3, 3, 7, 12] {
        items.insert(at, rect(50.0, None, RectMark::Added));
    }
    let mut packed = round_trip(items.clone(), false);
    packed.remove_added_rects();
    items.retain(|item| !matches!(item, DisplayItem::Rect(r) if matches!(r.mark, RectMark::Added)));
    shown(&packed, &items);
    assert_eq!(packed.rect_styles.len(), 1);
    packed.remove_added_rects();
    shown(&packed, &items);
}

#[test]
fn moving_the_packed_form_is_moving_every_item() {
    let clipped = Arc::new(DisplayEffects {
        clip: Some(ClipPath::PageRect {
            x: -0.0,
            y: 1.0,
            w: 2.0,
            h: 3.0,
        }),
        ..DisplayEffects::default()
    });
    let mut items = mixed();
    for item in &mut items {
        match item {
            DisplayItem::Glyph(g) => g.effects = Some(clipped.clone()),
            DisplayItem::Rect(r) => r.effects = Some(clipped.clone()),
            DisplayItem::Image(i) => i.effects = Some(clipped.clone()),
        }
    }
    let mut far = glyph(-0.0, -0.0, 8);
    far.color = Color::rgb(9, 9, 9);
    far.effects = Some(clipped.clone());
    items.push(DisplayItem::Glyph(far));
    for vertical in [false, true] {
        for (dx, dy) in [(0.0, 0.0), (1.25, -3.0)] {
            let mut moved = items.clone();
            for item in &mut moved {
                item.translate(dx, dy);
            }
            let mut packed = round_trip(items.clone(), vertical);
            packed.translate(dx, dy);
            let back = packed.unpack();
            for (a, b) in moved.iter().zip(&back) {
                // 動かすと飾りは別の割り当てになるので、中身で比べる。
                let (mut a, mut b) = (a.clone(), b.clone());
                let (left, right) = (take_effects(&mut a), take_effects(&mut b));
                assert!(super::same_effects(&left, &right));
                assert_same(&a, &b);
            }
            // 分け合う飾りは分け合ったまま。
            let shared: std::collections::HashSet<usize> = packed
                .styles
                .iter()
                .map(|s| super::address(&s.effects))
                .collect();
            assert_eq!(shared.len(), 1);
        }
    }
}

fn take_effects(item: &mut DisplayItem) -> Option<Arc<DisplayEffects>> {
    match item {
        DisplayItem::Glyph(g) => g.effects.take(),
        DisplayItem::Rect(r) => r.effects.take(),
        DisplayItem::Image(i) => i.effects.take(),
    }
}

#[test]
fn an_image_goes_on_top() {
    let mut items = mixed();
    let mut packed = round_trip(items.clone(), false);
    let DisplayItem::Image(added) = image() else {
        unreachable!()
    };
    // 画像は同じ字の物なので、持ち手を分け合う写しで比べる。
    packed.push_image(added.clone());
    items.push(DisplayItem::Image(added));
    shown(&packed, &items);
}

// 字体・色・飾り・位置・大きさと、間の矩形・画像が混ざる列。種ごとに同じ物になる。
fn shuffled(seed: u64, count: usize, vertical: bool) -> Vec<DisplayItem> {
    let mut state = seed;
    let mut next = move |below: u64| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) % below
    };
    let shared = Arc::new(DisplayEffects {
        shadow: vec![Shadow {
            dx: 2.0,
            dy: 2.0,
            blur: 1.0,
            spread: 0.0,
            color: Color::rgb(9, 9, 9),
            inset: false,
        }],
        ..DisplayEffects::default()
    });
    let mut items = Vec::new();
    let mut at = 0;
    for _ in 0..count {
        match next(20) {
            0 => items.push(rect(next(400) as f32, None, RectMark::Plain)),
            1 => items.push(image()),
            _ => {
                let main = next(40) as f32 * 16.0;
                let cross = [8.0, 24.0, 40.0][next(8).saturating_sub(5) as usize];
                let (x, y) = if vertical {
                    (cross, main)
                } else {
                    (main, cross)
                };
                let mut g = glyph(x, y, at);
                at += 1;
                if next(10) == 0 {
                    g.color = Color::rgb(200, 0, 0);
                }
                if next(10) == 0 {
                    g.z_index = 1;
                }
                if next(12) == 0 {
                    g.effects = Some(Arc::clone(&shared));
                }
                if next(12) == 0 {
                    g.offset = [next(5) as i16, -1];
                }
                if next(9) == 0 {
                    g.cell_w = 8.0 + next(80) as f32;
                }
                if next(9) == 0 {
                    g.draw = CONTINUES_CLUSTER;
                }
                items.push(DisplayItem::Glyph(g));
            }
        }
    }
    items
}

fn walked(source: Source<'_>, groups: &Groups, within: Option<Rect>) -> (String, String) {
    let items = Items::new(source, groups, within);
    let back: Vec<_> = items
        .clone()
        .rev()
        .map(|item| match item {
            Item::Glyphs(run) => format!("{:?}", run.glyphs().rev().collect::<Vec<_>>()),
            other => format!("{other:?}"),
        })
        .collect();
    let bounds: Vec<_> = items.clone().map(|item| item.paint_bounds()).collect();
    (format!("{items:?} {bounds:?}"), format!("{back:?}"))
}

// 表に入らない大きさ、下がる字の番号、`offset` のある字を混ぜた列。
fn crowded(seed: u64, count: usize, vertical: bool) -> Vec<DisplayItem> {
    let mut items = shuffled(seed, count, vertical);
    let mut number = 0;
    for (i, item) in items.iter_mut().enumerate() {
        let DisplayItem::Glyph(g) = item else {
            continue;
        };
        let size = 1.0 + ((i as u64 * 7 + seed) % 150) as f32;
        if vertical {
            g.cell_h = size;
        } else {
            g.cell_w = size;
        }
        number += 1;
        if seed % 2 == 0 {
            g.char_offset = (count - number) as u32;
        }
        if i % 3 != 0 {
            g.offset = [1, (i % 7) as i16];
        }
    }
    items
}

#[test]
fn a_packed_form_read_from_both_ends_gives_the_same_items() {
    for seed in 0..20 {
        let items = crowded(seed, 400, seed % 3 == 0);
        let packed = round_trip(items.clone(), seed % 3 == 0);
        let open = Source::Open(&items);
        let closed = Source::Packed(&packed);
        let glyphs = |source: Source<'_>, groups: &Groups| {
            let mut out = Vec::new();
            for item in Items::new(source, groups, None) {
                let Item::Glyphs(run) = item else {
                    out.push(format!("{item:?}"));
                    continue;
                };
                let mut both = run.glyphs();
                while let Some(glyph) = both.next() {
                    out.push(format!("{glyph:?}"));
                    out.extend(both.next_back().map(|glyph| format!("{glyph:?}")));
                }
            }
            out
        };
        assert_eq!(glyphs(open, &None), glyphs(closed, &None), "seed {seed}");
        let entries = |source: Source<'_>| {
            let mut both = source.entries();
            let mut out = Vec::new();
            while let Some(entry) = both.next() {
                out.push(entry.z_index());
                out.extend(both.next_back().map(|entry| entry.z_index()));
            }
            out
        };
        assert_eq!(entries(open), entries(closed), "seed {seed}");
        for from in [1, 37, 200, 399] {
            let part = from..items.len().min(from + 90);
            // 大きさが NaN の矩形があるので、文字列で比べる。
            assert_eq!(
                format!("{:?}", open.paint_bounds(part.clone())),
                format!("{:?}", closed.paint_bounds(part.clone())),
                "seed {seed}, {part:?}"
            );
            let walk = |source: Source<'_>| {
                let flat = source.flat(part.clone(), None);
                let back: Vec<_> = flat.clone().rev().map(|item| format!("{item:?}")).collect();
                (
                    flat.map(|item| format!("{item:?}")).collect::<Vec<_>>(),
                    back,
                )
            };
            assert_eq!(walk(open), walk(closed), "seed {seed}, {part:?}");
        }
    }
}

#[test]
fn falling_char_numbers_are_rewritten_once_for_each_glyph() {
    let count = 5000;
    let items: Vec<DisplayItem> = (0..count)
        .map(|i| DisplayItem::Glyph(glyph(i as f32, 0.0, count - i)))
        .collect();
    let before = REWRITTEN.with(std::cell::Cell::get);
    let packed = round_trip(items, false);
    assert_eq!(packed.segments.len(), 1);
    assert_eq!(
        REWRITTEN.with(std::cell::Cell::get) - before,
        count as usize
    );
}

#[test]
fn walking_the_packed_form_gives_the_same_items() {
    for seed in 0..90 {
        let vertical = seed % 2 == 0;
        let items = if seed < 60 {
            shuffled(seed, 200, vertical)
        } else {
            crowded(seed, 200, vertical)
        };
        let packed = Packed::pack(items.clone(), vertical).expect("few items");
        let mut groups = None;
        if seed % 3 == 0 {
            for range in [10..90, 20..40, 150..151] {
                let frame = Rect::new(0.0, 0.0, 100.0, 100.0);
                add(
                    &mut groups,
                    200,
                    range,
                    frame,
                    None,
                    GroupEffects::default(),
                )
                .unwrap();
            }
        }
        for within in [
            None,
            Some(Rect::new(100.0, 0.0, 200.0, 30.0)),
            Some(Rect::new(-50.0, -50.0, 1.0, 1.0)),
        ] {
            let open = walked(Source::Open(&items), &groups, within);
            let closed = walked(Source::Packed(&packed), &groups, within);
            assert_eq!(open, closed, "seed {seed}, within {within:?}");
        }
    }
}
