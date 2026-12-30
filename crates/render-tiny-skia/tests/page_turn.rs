//! 回したページ（`Page::turn_for_tests`）を描いた画素が、元の画素を回した物と合うこと。

use hayate_kumihan::{Book, Engine, LayoutSettings, Page, PageTurn};
use hayate_kumihan_render_tiny_skia::{RenderOptions, Renderer};

const SIZE: (u32, u32) = (240, 100);
// 縁のぼかしの丸めと、グラデーションの画素の中心のずれ。
const SLACK: u8 = 16;

fn page(css: &str, body: &str) -> Page {
    let book = Book::from_html(
        &format!(
            "<html><head><style>body {{ margin: 0 }} div {{ {css} }}</style></head>\
             <body>{body}</body></html>"
        ),
        "t",
    )
    .unwrap();
    let mut settings = LayoutSettings::default();
    settings.page_width = SIZE.0 as f32;
    settings.page_height = SIZE.1 as f32;
    settings.margin = Some(10.0);
    Engine::new()
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
        .remove(0)
}

struct Image {
    width: usize,
    height: usize,
    pixels: Vec<[u8; 4]>,
}

fn render(page: &Page, scale: f32) -> Image {
    let pixmap = Renderer::new()
        .render(page, &RenderOptions::new(scale))
        .unwrap()
        .into_pixmap();
    Image {
        width: pixmap.width() as usize,
        height: pixmap.height() as usize,
        pixels: pixmap
            .pixels()
            .iter()
            .map(|p| [p.red(), p.green(), p.blue(), p.alpha()])
            .collect(),
    }
}

fn turned(image: &Image, turn: PageTurn) -> Image {
    let (w, h) = (image.width, image.height);
    let (width, height) = match turn {
        PageTurn::Mirror => (w, h),
        _ => (h, w),
    };
    let mut pixels = vec![[0; 4]; w * h];
    for y in 0..h {
        for x in 0..w {
            let (tx, ty) = match turn {
                PageTurn::Right => (h - 1 - y, x),
                PageTurn::Left => (y, w - 1 - x),
                _ => (w - 1 - x, y),
            };
            pixels[ty * width + tx] = image.pixels[y * w + x];
        }
    }
    Image {
        width,
        height,
        pixels,
    }
}

/// `a` の画素のうち、色が `b` の同じ場所の周り `reach` px の色の範囲に入らないもの（縁のぼかしは、
/// 隣り合う 2 色の間の色になる）。
fn unmatched(a: &Image, b: &Image, reach: usize) -> Vec<(usize, usize, [u8; 4], [u8; 4])> {
    let mut found = Vec::new();
    // ページの端は、周りがそろわないので比べない。
    for y in reach..a.height - reach {
        for x in reach..a.width - reach {
            let p = a.pixels[y * a.width + x];
            let (mut low, mut high) = ([255; 4], [0; 4]);
            for j in y - reach..=y + reach {
                for i in x - reach..=x + reach {
                    let q = b.pixels[j * b.width + i];
                    for c in 0..4 {
                        low[c] = q[c].min(low[c]);
                        high[c] = q[c].max(high[c]);
                    }
                }
            }
            if (0..4).any(|c| {
                p[c] < low[c].saturating_sub(SLACK) || p[c] > high[c].saturating_add(SLACK)
            }) {
                found.push((x, y, p, b.pixels[y * b.width + x]));
            }
        }
    }
    found
}

fn assert_turns(name: &str, page: &Page, turns: &[PageTurn]) {
    for scale in [1.0, 2.0] {
        let upright = render(page, scale);
        assert!(
            upright.pixels.iter().any(|&p| p != [255; 4]),
            "{name}: nothing is drawn"
        );
        for &turn in turns {
            let mut moved = page.clone();
            moved.turn_for_tests(turn).unwrap();
            let drawn = render(&moved, scale);
            let expected = turned(&upright, turn);
            assert_eq!(
                (drawn.width, drawn.height),
                (expected.width, expected.height),
                "{name} {turn:?}"
            );
            // 丸い切り抜きは、描画器が画素の内か外かを画素の左上の角で決める。左右を反転すると
            // 角の側が逆になり、縁が 2 px まで寄る。
            let round = ["circle(", "ellipse("].iter().any(|s| name.contains(s));
            let reach = if turn == PageTurn::Mirror && round {
                2
            } else {
                1
            };
            for (a, b) in [(&drawn, &expected), (&expected, &drawn)] {
                let found = unmatched(a, b, reach);
                assert!(
                    found.is_empty(),
                    "{name} {turn:?} x{scale}: {} pixels, first {:?}",
                    found.len(),
                    &found[..found.len().min(4)]
                );
            }
        }
    }
}

/// 箱の飾りを 1 つずつ。字は描かない。
#[test]
fn turned_boxes_are_drawn_as_the_picture_turned() {
    let base = "color: transparent; background-color: #48c;";
    for css in [
        "border-style: solid; border-width: 2px 4px 6px 8px; border-color: #f00 #0a0 #00f #000",
        "border-radius: 18px 0 8px 2px",
        "box-shadow: 9px 5px 0 #222",
        "box-shadow: inset -7px 4px 2px #222",
        "filter: drop-shadow(6px -8px 1px #222)",
        "background-image: linear-gradient(30deg, #f00, #ff0 40%, #00f)",
        "background-image: radial-gradient(circle at 20% 70%, #f00, #00f)",
        "background-image: conic-gradient(from 40deg at 30% 60%, #f00, #0f0, #00f)",
        "background-image: linear-gradient(90deg, #f00 50%, #00f 50%); \
         background-size: 13px 29px; background-position: 3px 5px; \
         background-repeat: repeat space",
        "border: 9px solid; border-image: linear-gradient(30deg, #f00, #00f) 30%",
        "background-color: transparent; padding: 9px 14px 3px 5px; \
         background-image: linear-gradient(30deg, #f00, #00f); \
         background-clip: content-box; clip-path: inset(2px 10px 8px 30px)",
        "clip-path: inset(2px 10px 8px 30px)",
        "clip-path: circle(30px at 25% 70%)",
        "clip-path: ellipse(40px 12px at 30px 25%)",
        "clip-path: polygon(10% 0, 80% 0, 100% 50%, 90% 100%, 20% 100%, 0 30%)",
        "transform: translate(12px, 5px) rotate(14deg) scale(0.8, 1.2)",
        "transform: rotate(-30deg); transform-origin: left top",
        "overflow: hidden; border-left: 20px solid #000",
    ] {
        let across = page(&format!("{base} {css}"), "<div>.</div>");
        assert_turns(css, &across, &[PageTurn::Right, PageTurn::Left]);
        // 左右の反転は縦のページで見る。
        // 箱が広くなるように、列を何本も作る（字は透明）。
        let columns = page(
            &format!("{base} {css}; writing-mode: vertical-rl; width: 200px; height: 70px"),
            &format!("<div>{}</div>", "永".repeat(8)),
        );
        assert_turns(css, &columns, &[PageTurn::Mirror]);
    }
}

/// 繰り返す円すいのグラデーションは、周期が 1 周を割り切らなくても反転が合う。
#[test]
fn a_mirrored_repeating_conic_gradient_keeps_its_phase() {
    let columns = page(
        "color: transparent; writing-mode: vertical-rl; width: 200px; height: 70px; \
         background-image: repeating-conic-gradient(from 20deg at 30% 60%, \
         #f00 0 15%, #00f 15% 40%)",
        "<div>永</div>",
    );
    assert_turns("repeating conic", &columns, &[PageTurn::Mirror]);
}

/// 字は字の形ごと回る。
#[test]
fn turned_text_is_drawn_as_the_picture_turned() {
    for css in [
        "",
        "text-shadow: 7px 4px 0 #f00",
        "transform: rotate(10deg)",
        "font-style: italic; font-size: 28px",
    ] {
        let page = page(css, "<div>縦横「あ」永</div>");
        assert_turns(css, &page, &[PageTurn::Right, PageTurn::Left]);
    }
}

/// 色の層を持つ絵文字の字体。
const COLOR_LAYERS: &[u8] = include_bytes!("../../kumihan/tests/fonts/HayateTestColorLayers.ttf");

/// 色の層から描く字形も、字の形ごと回る。
#[test]
fn turned_colour_layers_are_drawn_as_the_picture_turned() {
    let mut engine = Engine::builder().system_fonts(false).build();
    let font = engine.load_user_font_bytes(COLOR_LAYERS).unwrap();
    let book = Book::from_html(
        "<html><head><style>body { margin: 0 }</style></head>\
         <body><div>\u{1F600}\u{1F600}\u{1F600}</div></body></html>",
        "t",
    )
    .unwrap();
    let mut settings = LayoutSettings::default();
    settings.page_width = SIZE.0 as f32;
    settings.page_height = SIZE.1 as f32;
    settings.margin = Some(10.0);
    settings.font_family = font.families[0].clone();
    settings.font_size = 40.0;
    let page = engine
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
        .remove(0);
    assert!(
        render(&page, 1.0)
            .pixels
            .iter()
            .any(|p| p[0] != p[1] || p[1] != p[2]),
        "色が無い"
    );
    assert_turns("colour layers", &page, &[PageTurn::Right, PageTurn::Left]);

    // 線を頼んでも、色の層の絵には引かない。字の色の控えと取り違えないことも合わせて見る。
    let book = Book::from_html(
        "<html><head><style>body { margin: 0 } \
         div { color: #00f; -webkit-text-stroke: 4px #f00 }</style></head>\
         <body><div>\u{1F600}\u{1F600}\u{1F600}</div></body></html>",
        "t",
    )
    .unwrap();
    let lined = engine
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
        .remove(0);
    assert_turns(
        "lined colour layers",
        &lined,
        &[PageTurn::Right, PageTurn::Left],
    );
}

/// 回転を合わせて見るための、リポジトリの明朝。
const SERIF: &[u8] = include_bytes!("../../kumihan/tests/fonts/HayateTestSerif.ttf");

const LINE_WIDTH: f32 = 6.0;

/// `永AV` を `css` で組んだページ。
fn stroked_page(css: &str) -> Page {
    let mut engine = Engine::builder().system_fonts(false).build();
    let font = engine.load_user_font_bytes(SERIF).unwrap();
    let book = Book::from_html(
        &format!(
            "<html><head><style>body {{ margin: 0 }} div {{ {css} }}</style></head>\
             <body><div>永AV</div></body></html>"
        ),
        "t",
    )
    .unwrap();
    let mut settings = LayoutSettings::default();
    settings.page_width = SIZE.0 as f32;
    settings.page_height = SIZE.1 as f32;
    settings.margin = Some(10.0);
    settings.font_family = font.families[0].clone();
    settings.font_size = 36.0;
    engine
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
        .remove(0)
}

/// 白でない画素を囲む箱（左、上、右、下）。
fn ink(image: &Image) -> (usize, usize, usize, usize) {
    let (mut left, mut top, mut right, mut bottom) = (usize::MAX, usize::MAX, 0, 0);
    for y in 0..image.height {
        for x in 0..image.width {
            if image.pixels[y * image.width + x] != [255; 4] {
                left = left.min(x);
                top = top.min(y);
                right = right.max(x + 1);
                bottom = bottom.max(y + 1);
            }
        }
    }
    assert!(left < right, "墨が無い");
    (left, top, right, bottom)
}

/// 字の線は塗りと同じ原点で回り、塗りを太さの半分ずつ囲む。
#[test]
fn the_line_of_a_turned_glyph_surrounds_its_fill() {
    let filled = stroked_page("color: #00f");
    let lined = stroked_page(&format!(
        "-webkit-text-fill-color: transparent; -webkit-text-stroke: {LINE_WIDTH}px #f00"
    ));
    for turn in [PageTurn::Right, PageTurn::Left] {
        for scale in [1.0, 2.0] {
            let drawn = |page: &Page| {
                let mut page = page.clone();
                page.turn_for_tests(turn).unwrap();
                ink(&render(&page, scale))
            };
            let (fill, line) = (drawn(&filled), drawn(&lined));
            let half = LINE_WIDTH * scale / 2.0;
            let grown = [
                fill.0 as f32 - line.0 as f32,
                fill.1 as f32 - line.1 as f32,
                line.2 as f32 - fill.2 as f32,
                line.3 as f32 - fill.3 as f32,
            ];
            assert!(
                grown.iter().all(|g| (g - half).abs() <= 1.5),
                "{turn:?} x{scale}: {grown:?}, {fill:?} {line:?}"
            );
        }
    }
}

/// 縁のある字も、字の形ごと回る。
#[test]
fn turned_stroked_text_is_drawn_as_the_picture_turned() {
    for css in [
        "color: #00f; -webkit-text-stroke: 6px #f00",
        "color: #00f; -webkit-text-stroke: 6px #f00; paint-order: stroke",
        "color: #00f; -webkit-text-stroke: 6px #f00; text-shadow: 7px 4px 0 #0a0",
        "color: #00f; -webkit-text-stroke: 6px rgb(255 0 0 / 50%); filter: blur(1px)",
    ] {
        let page = stroked_page(css);
        assert_turns(css, &page, &[PageTurn::Right, PageTurn::Left]);
    }
}
