//! 使い方の見本（`examples/`）を、組み立てる本とテスト用の字体で通して動かす。

// 見本の `main` はここからは呼ばない。`sample` は見本ごとに読み込まれる。
#![allow(dead_code, clippy::duplicate_mod)]

#[path = "../examples/book_info.rs"]
mod book_info;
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
