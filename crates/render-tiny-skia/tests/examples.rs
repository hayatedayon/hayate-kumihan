//! 使い方の見本（`examples/`）を、組み立てる本とテスト用の字体で通して動かす。

// 見本の `main` はここからは呼ばない。`sample` は見本ごとに読み込まれる。
#![allow(dead_code, clippy::duplicate_mod)]

#[path = "../examples/book_info.rs"]
mod book_info;
#[path = "../examples/export_svg.rs"]
mod export_svg;
#[path = "../examples/extract_text.rs"]
mod extract_text;
#[path = "../examples/fixed_layout.rs"]
mod fixed_layout;
#[path = "../examples/html_card.rs"]
mod html_card;
#[path = "../examples/library_scan.rs"]
mod library_scan;
#[path = "../examples/narration.rs"]
mod narration;
#[path = "../examples/navigate.rs"]
mod navigate;
#[path = "../examples/progress.rs"]
mod progress;
#[path = "../examples/read_aloud.rs"]
mod read_aloud;
#[path = "../examples/reading_app.rs"]
mod reading_app;
#[path = "../examples/render_page.rs"]
mod render_page;
#[path = "../examples/search_and_select.rs"]
mod search_and_select;
#[path = "../examples/selection.rs"]
mod selection;
#[path = "../examples/two_pages.rs"]
mod two_pages;

use std::path::PathBuf;

use hayate_kumihan::display::ImagePlacement;
use hayate_kumihan::{
    DecodedImage, Engine, ImageHandle, Item, LayoutSettings, Page, Rect, WritingMode,
};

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
    example!(selection, ["selected.png"]);
    example!(progress, ["slider-start.png", "slider-middle.png"]);
    example!(two_pages, ["two-pages.png"]);
    example!(narration, ["narration-1.png", "narration-2.png"]);
    example!(fixed_layout, ["spread.png", "spread-typeset.png"]);
    example!(extract_text, [] as [&str; 0]);
    example!(html_card, ["card.png", "caption.png", "clamped.png"]);
    example!(library_scan, ["sample.epub.cover.png"]);
    #[cfg(feature = "serde")]
    assert!(out.join("books.json").is_file());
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

/// 行数で切る見本。行数を超える文は、省略の記号で終わる指定の行数になる。
#[test]
fn a_text_is_clamped_to_a_number_of_lines() {
    let mut engine = Engine::builder().system_fonts(false).build();
    let font = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../kumihan/tests/fonts/HayateTestSerif.ttf"
    );
    let family = engine.load_user_font_file(font).unwrap().families.remove(0);
    let mut settings = LayoutSettings::default().with_font_family(family);
    settings.margin = Some(0.0);
    // 行の頭に置けない字が、切る位置の近くに来る長さも通す。
    let text = "朝の空に鳥が来て、長く鳴いていた。\r\n夕方には「帰る」と言った。".repeat(4);
    for writing in [WritingMode::Horizontal, WritingMode::Vertical] {
        for width in 0..12 {
            let mut settings = settings.clone().with_writing_mode(writing);
            settings.page_width = 150.0 + 7.0 * width as f32;
            settings.page_height = settings.page_width;
            for max in 1..4 {
                let clamped = html_card::clamp_lines(&engine, &text, &settings, max).unwrap();
                assert_eq!(clamped.page.lines().len(), max, "{width} {max}");
                assert_eq!(last_char(&clamped.page), Some('…'), "{width} {max}");
            }
        }
    }
    settings.page_width = 2000.0;
    let short = html_card::clamp_lines(&engine, "朝の空。", &settings, 1).unwrap();
    assert_eq!(last_char(&short.page), Some('。'));
}

fn last_char(page: &Page) -> Option<char> {
    page.items().rev().find_map(|item| match item {
        Item::Glyphs(run) => run.glyphs().next_back().map(|glyph| glyph.source_char()),
        _ => None,
    })
}
