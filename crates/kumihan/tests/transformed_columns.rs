//! 段組の箱でも `transform` が描かれること。
#![cfg(feature = "epub")]

mod items;
use items::{flat, Flat};
mod common;

use common::{epub_bytes, xhtml, EpubItem};
use hayate_kumihan::{
    display::Transform, formats::Format, Engine, LayoutSettings, OpenOptions, Page,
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

/// 項目の左上が描かれる所。
fn drawn_at(item: Flat<'_>) -> (f32, f32) {
    let r = item.bounds();
    let m = item.effects().transform.unwrap_or(Transform::identity());
    let p = m.apply((0.0, 0.0));
    (r.x + p.x, r.y + p.y)
}

fn text(n: usize) -> String {
    "あいうえおかきくけこさしすせそたちつてと".repeat(n)
}

/// （本文, `transform` を付ける所の目印 `{T}`）
fn bodies() -> Vec<String> {
    vec![
        format!(
            "<div style=\"column-count:2;{{T}}\"><p>{}</p><p>{}</p></div>",
            text(2),
            text(2)
        ),
        format!(
            "<div style=\"column-count:2;column-rule:1px solid;background:#eee;{{T}}\"><p>{}</p></div>",
            text(3)
        ),
        format!(
            "<div style=\"column-count:2\"><p style=\"{{T}}\">{}</p></div>",
            text(3)
        ),
    ]
}

#[test]
fn a_column_box_is_drawn_with_its_transform() {
    for vertical in [false, true] {
        for body in bodies() {
            let base = lay(&body.replace("{T}", ""), vertical);
            let moved = lay(
                &body.replace("{T}", "transform:translate(20px,10px)"),
                vertical,
            );
            let label = format!("{body} vertical={vertical}");
            assert_eq!(base.len(), moved.len(), "{label}");
            assert_eq!(flat(&base[0]).len(), flat(&moved[0]).len(), "{label}");
            for (a, b) in flat(&base[0]).into_iter().zip(flat(&moved[0])) {
                let (a_at, b_at) = (drawn_at(a), drawn_at(b));
                assert!(
                    (a_at.0 + 20.0 - b_at.0).abs() < 0.05 && (a_at.1 + 10.0 - b_at.1).abs() < 0.05,
                    "{label}: {a_at:?} is drawn at {b_at:?}: {a:?}"
                );
            }
        }
    }
}

/// 箱の違う段落は、まとめて 1 つの段組にせず、それぞれの `transform` を持つ。
#[test]
fn a_transformed_paragraph_in_columns_keeps_to_itself() {
    let body = format!(
        "<div style=\"column-count:2\"><p style=\"transform:translate(0,100px)\">{}</p><p>か</p></div>",
        "あ".repeat(10)
    );
    let pages = lay(&body, false);
    for item in flat(&pages[0]) {
        let Flat::Glyph(g) = item else {
            continue;
        };
        let moved = drawn_at(item).1 - g.cell().y;
        let expected = if g.source_char() == 'か' { 0.0 } else { 100.0 };
        assert!((moved - expected).abs() < 0.05, "{:?}: {moved}", g.cell());
    }
}
