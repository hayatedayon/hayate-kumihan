//! 1 つの `ruby` に `br` や要素がいくつ並んでも、組む時間が数に比例すること。
#![cfg(feature = "epub")]

mod common;

use std::time::Duration;

use common::{epub_bytes, scaling, xhtml, EpubItem};
use hayate_kumihan::{formats::Format, Engine, LayoutSettings, OpenOptions};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);

/// `ruby` の中身を 1 つ持つ章を開いて組む時間。
fn lay_time(engine: &mut Engine, settings: &LayoutSettings, ruby: &str) -> Duration {
    let item = EpubItem {
        id: "c",
        href: "c.xhtml",
        media: "application/xhtml+xml",
    };
    let body = format!("<p><ruby>{ruby}</ruby></p>");
    let bytes = epub_bytes(
        "t",
        &[item],
        &["c"],
        &[("c.xhtml", xhtml("", &body).into_bytes())],
    );
    let started = scaling::Stopwatch::start();
    let book = OpenOptions::default()
        .open_bytes(&bytes, Format::Epub)
        .unwrap();
    let pages = engine
        .session(book)
        .unwrap()
        .layout(settings)
        .unwrap()
        .pages;
    let took = started.elapsed();
    assert!(!pages.is_empty());
    took
}

fn grows_linearly(label: &str, count: usize, make: impl Fn(usize) -> String) {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    scaling::assert_not_quadratic(label, count, |n| lay_time(&mut engine, &settings, &make(n)));
}

#[test]
fn breaks_in_one_ruby_are_laid_in_linear_time() {
    grows_linearly("親文字の br", 1_000, |n| {
        format!("{}<rt>よみ</rt>", "字<br/>".repeat(n))
    });
}

#[test]
fn elements_in_one_reading_are_laid_in_linear_time() {
    grows_linearly("読みの中の要素", 10_000, |n| {
        format!("字<rt>{}</rt>", "<b>よ</b>み".repeat(n))
    });
}

#[test]
fn elements_and_breaks_in_one_base_are_laid_in_linear_time() {
    grows_linearly("親文字の要素と br", 500, |n| {
        format!("{}<rt>よみ</rt>", "<b>字</b>字<br/>".repeat(n))
    });
}
