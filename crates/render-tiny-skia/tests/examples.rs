//! 使い方の見本（`examples/`）を、組み立てる本とテスト用の字体で通して動かす。

// 見本の `main` はここからは呼ばない。`sample` は見本ごとに読み込まれる。
#![allow(dead_code, clippy::duplicate_mod)]

#[path = "../examples/book_info.rs"]
mod book_info;
#[path = "../examples/export_svg.rs"]
mod export_svg;
#[path = "../examples/navigate.rs"]
mod navigate;
#[path = "../examples/read_aloud.rs"]
mod read_aloud;
#[path = "../examples/reading_app.rs"]
mod reading_app;
#[path = "../examples/render_page.rs"]
mod render_page;
#[path = "../examples/search_and_select.rs"]
mod search_and_select;

use std::path::PathBuf;

use hayate_kumihan::display::ImagePlacement;
use hayate_kumihan::{DecodedImage, ImageHandle, Rect};

type Run<A> = fn(&A) -> Result<(), Box<dyn std::error::Error>>;

/// 見本を 1 本動かし、書き出すはずの PNG が字の入った絵であることを確かめる。
fn check<A>(run: Run<A>, args: A, out: &std::path::Path, pictures: &[&str]) {
    run(&args).unwrap();
    for name in pictures {
        let picture = tiny_skia::Pixmap::load_png(out.join(name)).unwrap();
        let first = picture.pixels()[0];
        assert!(picture.pixels().iter().any(|&p| p != first), "{name}");
    }
}

#[test]
fn examples_run_with_the_test_font() {
    let out = std::env::temp_dir().join(format!("hayate-examples-{}", std::process::id()));
    let font = PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../kumihan/tests/fonts/HayateTestSerif.ttf"
    ));
    macro_rules! example {
        ($name:ident, $pictures:expr) => {{
            let args = $name::sample::Args {
                book: None,
                font: Some(font.clone()),
                out: out.clone(),
            };
            check($name::run, args, &out, &$pictures);
        }};
    }
    example!(render_page, ["horizontal.png", "vertical.png"]);
    example!(reading_app, ["first.png", "turned.png", "larger.png"]);
    example!(search_and_select, ["search.png", "selection.png"]);
    example!(navigate, ["toc.png"]);
    example!(book_info, ["cover.png"]);
    example!(read_aloud, ["aloud-1.png"]);
    std::fs::remove_dir_all(&out).unwrap();
}

/// SVG への書き出し。本の字に加えて、罫線・背景・飾り・画像も文書に入ることを確かめる。
#[test]
fn a_page_is_exported_as_svg() {
    let out = std::env::temp_dir().join(format!("hayate-svg-{}", std::process::id()));
    let font = PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../kumihan/tests/fonts/HayateTestSerif.ttf"
    ));
    let args = export_svg::sample::Args {
        book: None,
        font: Some(font),
        out: out.clone(),
    };
    export_svg::run(&args).unwrap();
    for name in ["horizontal.svg", "vertical.svg"] {
        let svg = std::fs::read_to_string(out.join(name)).unwrap();
        assert!(
            svg.starts_with("<svg ") && svg.ends_with("</svg>\n"),
            "{name}"
        );
        assert!(svg.contains("<use href="), "{name}");
    }
    std::fs::remove_dir_all(&out).unwrap();

    let (engine, settings) = args.engine().unwrap();
    let html = "<style>div { margin: 0; text-indent: 0 } \
        .a { border: 2px solid #246; border-radius: 8px; background: #fe9; box-shadow: 3px 3px 2px #000 } \
        .b { background: linear-gradient(60deg, #f00, #00f) } \
        .c { background: conic-gradient(#f00, #00f); clip-path: circle(40%) } \
        .d { transform: rotate(5deg); filter: grayscale(1); -webkit-text-stroke: 1px #c00 }</style>\
        <div class=\"a\">朝</div><div class=\"b\">空</div><div class=\"c\">鳥</div><div class=\"d\">声</div>";
    let mut page = engine.layout_html(html, &settings).unwrap().page;
    let pixels = [255, 0, 0, 255].repeat(4);
    let image = ImageHandle::from_decoded(DecodedImage::new(2, 2, pixels).unwrap());
    page.push_image(
        ImagePlacement::new(Rect::new(4.0, 4.0, 20.0, 20.0), image).with_corner_radius(4.0),
    );
    let svg = export_svg::svg(&page, page.fonts().unwrap()).unwrap();
    for part in [
        "<linearGradient ",
        "<clipPath ",
        "<circle ",
        "<feGaussianBlur ",
        "filter:grayscale(1)",
        " stroke-width=",
        "transform=\"translate(",
        "data:image/png;base64,iVBORw0KGgo",
    ] {
        assert!(svg.contains(part), "{part}");
    }
}
