//! 枠の線の画素のテスト。

use hayate_kumihan::{Book, Engine, LayoutSettings};
use hayate_kumihan_render_tiny_skia::{RenderOptions, Renderer};

const SIZE: (u32, u32) = (240, 100);

/// `css` を当てた箱 1 つを描いた画素。
fn render(css: &str, scale: f32) -> (Vec<[u8; 4]>, u32) {
    let book = Book::from_html(
        &format!(
            "<html><head><style>div {{ width: 200px; height: 40px; color: transparent; {css} }}</style></head>\
             <body><div>.</div></body></html>"
        ),
        "t",
    )
    .unwrap();
    let mut settings = LayoutSettings::default();
    settings.page_width = SIZE.0 as f32;
    settings.page_height = SIZE.1 as f32;
    settings.margin = Some(10.0);
    let page = Engine::new()
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
        .remove(0);
    let pixmap = Renderer::new()
        .render(&page, &RenderOptions::new(scale))
        .unwrap()
        .into_pixmap();
    let width = pixmap.width();
    let pixels = pixmap
        .pixels()
        .iter()
        .map(|p| [p.red(), p.green(), p.blue(), p.alpha()])
        .collect();
    (pixels, width)
}

/// 直角の角で色の違う辺（45 度に分ける多角形）の直線は、同じ色の四角の辺と同じ濃さで描く。
#[test]
fn mitred_sides_are_as_dense_as_plain_ones() {
    let sides = ["#f00", "#00f", "#0a0", "#a0a"];
    for scale in [1.0, 1.5, 2.0] {
        let mixed = render(
            &format!("border: 1px solid; border-color: {}", sides.join(" ")),
            scale,
        );
        let plain = sides.map(|color| render(&format!("border: 1px solid {color}"), scale));
        let width = mixed.1;
        let height = mixed.0.len() as u32 / width;
        // 箱の中ほどを通る縦の列は上と下の辺、横の行は右と左の辺を切る。
        let column = (110.0 * scale) as u32;
        let row = (30.0 * scale) as u32;
        let mut painted = 0;
        for y in 0..height {
            let at = (y * width + column) as usize;
            let side = if y < row { 0 } else { 2 };
            assert_eq!(mixed.0[at], plain[side].0[at], "x{scale} column y={y}");
            painted += usize::from(mixed.0[at] != [255; 4]);
        }
        assert!(painted >= 2, "x{scale}: {painted}");
        let mut painted = 0;
        for x in 0..width {
            let at = (row * width + x) as usize;
            let side = if x < column { 3 } else { 1 };
            assert_eq!(mixed.0[at], plain[side].0[at], "x{scale} row x={x}");
            painted += usize::from(mixed.0[at] != [255; 4]);
        }
        assert!(painted >= 2, "x{scale}: {painted}");
    }
}

/// 半透明の線は、角でも 1 回だけ塗る（下地が白なので、2 回塗ると濃くなる）。
#[test]
fn translucent_lines_are_not_painted_twice_at_the_corners() {
    let black = "rgba(0, 0, 0, 0.5)";
    let mixed = "border-color: rgba(255,0,0,.5) rgba(0,0,255,.5) rgba(0,128,0,.5) rgba(0,0,0,.5)";
    for css in [
        format!("border: 8px solid {black}"),
        format!("border: 8px solid; {mixed}"),
        format!("border: 8px inset {black}"),
        format!("border: 9px double {black}"),
        format!("border: 8px dashed {black}"),
        format!("border: 8px dotted {black}"),
        format!("border: 1px dotted {black}"),
        format!("outline: 8px dashed {black}; margin: 10px"),
    ] {
        for scale in [1.0, 2.0] {
            let (pixels, width) = render(&css, scale);
            // 1 回の塗りは、どの色の成分も半分より濃くならない。
            for (i, p) in pixels.iter().enumerate() {
                let darkest = u16::from(p[0]) + u16::from(p[1]) + u16::from(p[2]);
                let at = (i as u32 % width, i as u32 / width);
                assert!(darkest >= 126, "{css} x{scale} {at:?}: {p:?}");
                assert!(
                    p[0].max(p[1]).max(p[2]) >= 126,
                    "{css} x{scale} {at:?}: {p:?}"
                );
            }
        }
    }
}

/// 破線の左・右の辺と、破線でない上・下の辺が出会う直角の角に欠けが無い。角の四角は上と下の
/// 辺が持つ。二重線は外と内の帯を見る。
#[test]
fn a_dashed_side_leaves_no_notch_in_the_corner() {
    for style in ["solid", "double", "groove", "ridge", "inset", "outset"] {
        for (top, side) in [(9, 9), (9, 6), (6, 12)] {
            for alpha in ["1", "0.5"] {
                let css = format!(
                    "border-style: {style} dashed; border-width: {top}px {side}px; \
                     border-color: rgba(255,0,0,{alpha}) rgba(0,0,255,{alpha})"
                );
                let scale = 4.0;
                let (pixels, width) = render(&css, scale);
                let painted = |x: u32, y: u32| pixels[(y * width + x) as usize] != [255; 4];
                let height = pixels.len() as u32 / width;
                let (mut x0, mut y0, mut x1, mut y1) = (width, height, 0, 0);
                for y in 0..height {
                    for x in 0..width {
                        if painted(x, y) {
                            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
                        }
                    }
                }
                let (w, h) = (side * 4, top * 4);
                // 端の画素は縁のぼかしがあるので、2 画素内側を見る。
                let mut rows: Vec<u32> = (2..h - 2).collect();
                if style == "double" {
                    rows.retain(|r| *r < h / 3 - 2 || *r > h * 2 / 3 + 2);
                }
                for dx in 2..w - 2 {
                    for &dy in &rows {
                        for (x, y) in [
                            (x0 + dx, y0 + dy),
                            (x1 - dx, y0 + dy),
                            (x0 + dx, y1 - dy),
                            (x1 - dx, y1 - dy),
                        ] {
                            assert!(painted(x, y), "{css}: ({dx}, {dy}) of {x} {y}");
                        }
                    }
                }
            }
        }
    }
}
