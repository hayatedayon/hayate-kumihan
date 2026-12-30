//! 1 つの `ruby` に `br` や要素がいくつ並んでも、組む時間が数に比例すること。
#![cfg(feature = "epub")]

mod common;

use std::time::Duration;

use common::{epub_bytes, scaling, xhtml, EpubItem};
use hayate_kumihan::{assist::A11yOptions, formats::Format, Engine, LayoutSettings, OpenOptions};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);

/// `ruby` の中身を 1 つ持つ章を開いて組み、`tree` なら読み上げの木も作る時間。
fn lay_time(engine: &mut Engine, settings: &LayoutSettings, ruby: &str, tree: bool) -> Duration {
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
    let mut session = engine.session(book).unwrap();
    let pages = session.layout(settings).unwrap().pages;
    if tree {
        session
            .accessibility_tree(0, settings, &A11yOptions::new())
            .unwrap();
    }
    let took = started.elapsed();
    assert!(!pages.is_empty());
    took
}

fn grows_linearly(label: &str, count: usize, make: impl Fn(usize) -> String) {
    measure_growth(label, count, false, make);
}

fn measure_growth(label: &str, count: usize, tree: bool, make: impl Fn(usize) -> String) {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    scaling::assert_not_quadratic(label, count, |n| {
        lay_time(&mut engine, &settings, &make(n), tree)
    });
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

/// 組が並ぶ所を、深い入れ子で包む。
fn deep_pairs(n: usize) -> String {
    format!(
        "{}{}{}",
        "<b>".repeat(200),
        "字<rt>よ</rt>".repeat(n),
        "</b>".repeat(200)
    )
}

#[test]
fn pairs_inside_deeply_nested_elements_are_laid_in_linear_time() {
    measure_growth("深い入れ子の中の組", 500, false, deep_pairs);
}

#[test]
fn the_tree_of_pairs_and_breaks_is_built_in_linear_time() {
    measure_growth("深い入れ子の中の組の読み上げの木", 500, true, deep_pairs);
    measure_growth("親文字の br の読み上げの木", 500, true, |n| {
        format!("{}<rt>よみ</rt>", "<b>字</b>字<br/>".repeat(n))
    });
}
