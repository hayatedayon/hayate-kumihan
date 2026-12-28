//! ずらして置く箱（`position: relative` や余白の指定）で、切り抜きと行列が箱についていくこと。
#![cfg(feature = "epub")]

mod items;
use items::flat;
mod common;

use common::{epub_bytes, png_gray1, xhtml, EpubItem};
use hayate_kumihan::{
    display::{ClipPath, Transform},
    formats::Format,
    Engine, LayoutSettings, OpenOptions, Page,
};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);

fn lay(body: &str, vertical: bool, margin_top: Option<f32>) -> Vec<Page> {
    let mode = if vertical {
        "vertical-rl"
    } else {
        "horizontal-tb"
    };
    let head = format!("<style>html{{writing-mode:{mode}}}</style>");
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
    // 本文の高さは変えずに、上の余白だけを変える。
    settings.margin_top = margin_top;
    settings.margin_bottom = margin_top.map(|top| 80.0 - top);
    let book = OpenOptions::default()
        .open_bytes(&bytes, Format::Epub)
        .unwrap();
    let mut session = engine.session(book).unwrap();
    session.layout(&settings).unwrap().pages
}

const STYLES: [&str; 5] = [
    "overflow:hidden",
    "overflow:hidden;background:#eee",
    "clip-path:inset(1px)",
    "transform:rotate(10deg)",
    "overflow:hidden;transform:rotate(10deg);border:2px solid",
];

fn bodies(style: &str) -> String {
    format!("<div style=\"{style}\"><p>あいうえお</p><p>かきくけこ</p></div>")
}

/// `moved` は `base` を (`dx`, `dy`) だけ動かしたものと同じであること。
fn assert_moved(base: &[Page], moved: &[Page], dx: f32, dy: f32, label: &str) {
    assert_eq!(base.len(), moved.len(), "{label}");
    for (a, b) in base.iter().zip(moved) {
        assert_eq!(flat(a).len(), flat(b).len(), "{label}");
        for (a, b) in flat(a).into_iter().zip(flat(b)) {
            let (ra, rb) = (a.bounds(), b.bounds());
            assert!(
                (ra.x + dx - rb.x).abs() < 0.01 && (ra.y + dy - rb.y).abs() < 0.01,
                "{label}: {ra:?} {rb:?}"
            );
            // 行列の移動の量は、項目の位置から求めるので、置く所で丸めの末尾が変わる。
            match (a.effects().transform, b.effects().transform) {
                (Some(Transform(t)), Some(Transform(u))) => assert!(
                    t.iter().zip(u).all(|(t, u)| (t - u).abs() < 0.001),
                    "{label}: transforms are about the item itself: {t:?} {u:?}"
                ),
                (a, b) => assert_eq!(a, b, "{label}"),
            }
            match (&a.effects().clip, &b.effects().clip) {
                (
                    Some(ClipPath::PageRect { x, y, w, h }),
                    Some(ClipPath::PageRect {
                        x: x2,
                        y: y2,
                        w: w2,
                        h: h2,
                    }),
                ) => assert!(
                    (x + dx - x2).abs() < 0.01
                        && (y + dy - y2).abs() < 0.01
                        && (w - w2).abs() < 0.01
                        && (h - h2).abs() < 0.01,
                    "{label}: clip ({x}, {y}, {w}, {h}) is not moved with the box: ({x2}, {y2}, {w2}, {h2})"
                ),
                (a, b) => assert_eq!(a, b, "{label}"),
            }
        }
    }
}

#[test]
fn a_relative_box_takes_its_clip_and_transform_along() {
    for vertical in [false, true] {
        for style in STYLES {
            let base = lay(
                &bodies(&format!("position:relative;{style}")),
                vertical,
                None,
            );
            let moved = lay(
                &bodies(&format!("position:relative;top:25px;left:15px;{style}")),
                vertical,
                None,
            );
            assert_moved(
                &base,
                &moved,
                15.0,
                25.0,
                &format!("{style} vertical={vertical}"),
            );
        }
    }
}

#[test]
fn a_per_side_margin_moves_the_clip_with_the_page() {
    for vertical in [false, true] {
        for style in STYLES {
            let base = lay(&bodies(style), vertical, Some(30.0));
            let moved = lay(&bodies(style), vertical, Some(50.0));
            let dy = 20.0;
            assert_moved(
                &base,
                &moved,
                0.0,
                dy,
                &format!("{style} vertical={vertical}"),
            );
        }
    }
}
