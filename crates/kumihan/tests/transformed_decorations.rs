//! `transform` のある字の下線・傍線・背景が、字と同じ行列で描かれること。
#![cfg(feature = "epub")]

mod common;

use common::{epub_bytes, xhtml, EpubItem};
use hayate_kumihan::{
    display::Transform, formats::Format, DisplayItem, Engine, LayoutSettings, OpenOptions, Page,
};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);

fn lay(body: &str, vertical: bool) -> Vec<Page> {
    let mode = if vertical {
        "vertical-rl"
    } else {
        "horizontal-tb"
    };
    let head = format!("<style>html{{writing-mode:{mode}}}</style>");
    let bytes = epub_bytes(
        "t",
        &[EpubItem {
            id: "c",
            href: "c.xhtml",
            media: "application/xhtml+xml",
        }],
        &["c"],
        &[("c.xhtml", xhtml(&head, body).into_bytes())],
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
    session.layout(&settings).unwrap().pages
}

/// 項目の行列を、ページの座標の行列にする（描く側は項目の左上を原点にする）。
fn page_matrix(item: &DisplayItem) -> Transform {
    let o = item.bounds();
    let own = item.effects().transform.unwrap_or(Transform::identity());
    Transform::translate(o.x, o.y)
        .then(own)
        .then(Transform::translate(-o.x, -o.y))
}

/// 項目の 4 隅が描かれる所。
fn corners(item: &DisplayItem) -> [(f32, f32); 4] {
    let (r, m) = (item.bounds(), page_matrix(item));
    [
        (r.x, r.y),
        (r.x + r.width, r.y),
        (r.x, r.y + r.height),
        (r.x + r.width, r.y + r.height),
    ]
    .map(|point| {
        let p = m.apply(point);
        (p.x, p.y)
    })
}

const BODIES: [&str; 3] = [
    "<p style=\"{T}\"><span style=\"text-decoration:underline overline;background:#ddd\">あい</span></p>",
    "<p style=\"{T}\"><a href=\"#x\">あい</a></p>",
    "<p style=\"{T}\"><span style=\"text-decoration:line-through\">あい</span></p>",
];

fn body(template: &str, transform: &str) -> String {
    template.replace("{T}", transform)
}

/// 平行移動は、字と飾りを同じだけ動かす。
#[test]
fn decorations_move_with_their_transformed_characters() {
    for vertical in [false, true] {
        for template in BODIES {
            let base = lay(&body(template, ""), vertical);
            let moved = lay(&body(template, "transform:translate(20px,10px)"), vertical);
            let label = format!("{template} vertical={vertical}");
            assert_eq!(base[0].items().len(), moved[0].items().len(), "{label}");
            assert!(base[0]
                .items()
                .iter()
                .any(|i| matches!(i, DisplayItem::Rect(_))));
            for (a, b) in base[0].items().iter().zip(moved[0].items()) {
                for ((ax, ay), (bx, by)) in corners(a).into_iter().zip(corners(b)) {
                    assert!(
                        (ax + 20.0 - bx).abs() < 0.01 && (ay + 10.0 - by).abs() < 0.01,
                        "{label}: ({ax}, {ay}) is drawn at ({bx}, {by}): {a:?}"
                    );
                }
            }
        }
    }
}

/// 回転は、字と飾りを同じ行列で描く。
#[test]
fn decorations_share_the_matrix_of_their_transformed_characters() {
    for vertical in [false, true] {
        for template in BODIES {
            let pages = lay(&body(template, "transform:rotate(10deg)"), vertical);
            let items = pages[0].items();
            let glyph = items
                .iter()
                .find(|i| matches!(i, DisplayItem::Glyph(_)))
                .map(page_matrix)
                .unwrap();
            for item in items {
                let m = page_matrix(item);
                assert!(
                    m.0.iter().zip(glyph.0).all(|(a, b)| (a - b).abs() < 0.01),
                    "{template} vertical={vertical}: {m:?} is not {glyph:?}: {item:?}"
                );
            }
        }
    }
}

/// 字ごとに `transform` を持つ区間では、飾りも字ごとの行列になる。
#[test]
fn decorations_of_a_transformed_span_follow_each_character() {
    for vertical in [false, true] {
        let pages = lay(
            "<p><span style=\"transform:rotate(30deg);text-decoration:underline;background:#ddd\">あい</span></p>",
            vertical,
        );
        let items = pages[0].items();
        let glyphs: Vec<Transform> = items
            .iter()
            .filter(|i| matches!(i, DisplayItem::Glyph(_)))
            .map(page_matrix)
            .collect();
        assert_eq!(glyphs.len(), 2);
        for item in items.iter().filter(|i| matches!(i, DisplayItem::Rect(_))) {
            let m = page_matrix(item);
            assert!(
                glyphs
                    .iter()
                    .any(|g| m.0.iter().zip(g.0).all(|(a, b)| (a - b).abs() < 0.01)),
                "vertical={vertical}: {item:?}"
            );
        }
    }
}
