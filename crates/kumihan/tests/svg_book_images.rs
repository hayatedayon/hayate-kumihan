//! 章に書かれた `<svg>` の中の `<image>` が、本の中の画像を描くことを確かめる。
//! 本は、テストの中で小さく作る。
#![cfg(all(feature = "epub", feature = "svg"))]
mod common;

use common::*;
use hayate_kumihan::DisplayItem;

fn solid_png(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut bytes = Vec::new();
    image::RgbaImage::from_pixel(w, h, image::Rgba(rgba))
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    bytes
}

fn svg_cover(href: &str) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" version="1.1" width="100%" height="100%" viewBox="0 0 40 60" preserveAspectRatio="none"><image width="40" height="60" xlink:href="{href}"/></svg>"#
    )
}

/// 組んだページの画像の、中心の画素の並び。
fn drawn_centres(tag: &str, bytes: &[u8]) -> Vec<[u8; 4]> {
    let (book, pages, errors, _) = open_and_layout(tag, "epub", bytes, &small_settings());
    assert!(book.is_ok(), "{:?}", book.err());
    assert!(errors.is_empty(), "{errors:?}");
    pages
        .iter()
        .flat_map(|p| p.items())
        .filter_map(|i| match i {
            DisplayItem::Image(img) => {
                let d = img.image().decode().unwrap();
                let at = (((d.height() / 2) * d.width() + d.width() / 2) * 4) as usize;
                Some([
                    d.to_rgba()[at],
                    d.to_rgba()[at + 1],
                    d.to_rgba()[at + 2],
                    d.to_rgba()[at + 3],
                ])
            }
            _ => None,
        })
        .collect()
}

#[test]
fn a_cover_wrapped_in_svg_draws_the_image_of_the_book() {
    // 表紙の定番: `<svg>` の子が `<image>` 1 つだけ。画像は章の隣の `images/` にある。
    let epub = epub_bytes(
        "t",
        &[
            EpubItem {
                id: "c1",
                href: "text/cover.xhtml",
                media: "application/xhtml+xml",
            },
            EpubItem {
                id: "i",
                href: "images/cover.png",
                media: "image/png",
            },
        ],
        &["c1"],
        &[
            (
                "text/cover.xhtml",
                xhtml("", &svg_cover("../images/cover.png")).into_bytes(),
            ),
            ("images/cover.png", solid_png(40, 60, [200, 20, 20, 255])),
        ],
    );
    let centres = drawn_centres("svg-cover-ok", &epub);
    assert_eq!(centres.len(), 1, "{centres:?}");
    let [r, g, b, a] = centres[0];
    assert!(r > 190 && g < 30 && b < 30 && a == 255, "{:?}", centres[0]);
}

#[test]
fn the_same_svg_in_two_chapters_resolves_against_each_chapter() {
    // 同じ `<svg>` の文字列でも、章の場所が違えば別の画像を指す。
    let markup = svg_cover("img/p.png");
    let epub = epub_bytes(
        "t",
        &[
            EpubItem {
                id: "a",
                href: "a/c.xhtml",
                media: "application/xhtml+xml",
            },
            EpubItem {
                id: "b",
                href: "b/c.xhtml",
                media: "application/xhtml+xml",
            },
            EpubItem {
                id: "ia",
                href: "a/img/p.png",
                media: "image/png",
            },
            EpubItem {
                id: "ib",
                href: "b/img/p.png",
                media: "image/png",
            },
        ],
        &["a", "b"],
        &[
            ("a/c.xhtml", xhtml("", &markup).into_bytes()),
            ("b/c.xhtml", xhtml("", &markup).into_bytes()),
            ("a/img/p.png", solid_png(40, 60, [200, 20, 20, 255])),
            ("b/img/p.png", solid_png(40, 60, [20, 20, 200, 255])),
        ],
    );
    let centres = drawn_centres("svg-cover-two", &epub);
    assert_eq!(centres.len(), 2, "{centres:?}");
    assert!(
        centres[0][0] > 190 && centres[0][2] < 30,
        "{:?}",
        centres[0]
    );
    assert!(
        centres[1][2] > 190 && centres[1][0] < 30,
        "{:?}",
        centres[1]
    );
}

#[test]
fn a_cover_that_points_outside_the_book_stays_blank() {
    // 本の外へ出る参照・`file:`・ネットワークは、引かずに SVG だけが描かれる（透明）。
    for (n, href) in [
        "../../../x.png",
        "file:///etc/hostname",
        "http://example.com/x.png",
    ]
    .into_iter()
    .enumerate()
    {
        let epub = epub_bytes(
            "t",
            &[
                EpubItem {
                    id: "c1",
                    href: "text/cover.xhtml",
                    media: "application/xhtml+xml",
                },
                EpubItem {
                    id: "i",
                    href: "x.png",
                    media: "image/png",
                },
            ],
            &["c1"],
            &[
                ("text/cover.xhtml", xhtml("", &svg_cover(href)).into_bytes()),
                ("x.png", solid_png(40, 60, [200, 20, 20, 255])),
            ],
        );
        let centres = drawn_centres(&format!("svg-cover-out-{n}"), &epub);
        assert_eq!(centres.len(), 1, "{href}: {centres:?}");
        assert_eq!(centres[0][3], 0, "{href}: {:?}", centres[0]);
    }
}

/// 章の `<svg>` を 1 つだけ持つ本を組む。画像は `images/a.png`（40×60）。
fn laid_out(tag: &str, svg_inner: &str) -> (usize, std::time::Duration) {
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="400" height="600" viewBox="0 0 400 600">{svg_inner}</svg>"#
    );
    let epub = epub_bytes(
        "t",
        &[
            EpubItem {
                id: "c1",
                href: "text/c.xhtml",
                media: "application/xhtml+xml",
            },
            EpubItem {
                id: "i",
                href: "images/a.png",
                media: "image/png",
            },
        ],
        &["c1"],
        &[
            ("text/c.xhtml", xhtml("", &svg).into_bytes()),
            ("images/a.png", solid_png(40, 60, [200, 20, 20, 255])),
        ],
    );
    let (book, pages, errors, elapsed) = open_and_layout(tag, "epub", &epub, &small_settings());
    assert!(book.is_ok(), "{tag}: {:?}", book.err());
    assert!(errors.is_empty(), "{tag}: {errors:?}");
    let drawn = pages
        .iter()
        .flat_map(|p| p.items())
        .filter(|i| matches!(i, DisplayItem::Image(_)))
        .count();
    (drawn, elapsed)
}

#[test]
fn svgs_with_many_or_odd_image_references_are_laid_out_quickly() {
    let limit = std::time::Duration::from_secs(20);
    let image = r#"<image xlink:href="../images/a.png" width="40" height="60"/>"#;
    // 1,000 個の `<image>`: 引くのは先頭の分だけで、SVG は 1 つの画像として描かれる。
    let many = image.repeat(1000);
    // 大きい画像を `<use>` で何万回も置く（描くたびの復号を避けるため、画像は引かれない）。
    let uses = format!(
        r##"<defs><image id="i" xlink:href="../images/a.png" width="40" height="60"/></defs>{}"##,
        r##"<use xlink:href="#i"/>"##.repeat(20_000)
    );
    // 参照の形がおかしいもの（長い・NUL・バックスラッシュ・不正なパーセント・空）。
    let odd: String = [
        "..\\images\\a.png".to_string(),
        "%".to_string(),
        "%zz%00".to_string(),
        "../images/a.png%00".to_string(),
        "x".repeat(10_000),
        String::new(),
        "  ".to_string(),
        "#".to_string(),
        "?".to_string(),
    ]
    .iter()
    .map(|h| format!(r#"<image xlink:href="{h}" width="40" height="60"/>"#))
    .collect();
    for (n, (tag, inner)) in [("many", many), ("uses", uses), ("odd", odd)]
        .into_iter()
        .enumerate()
    {
        let (drawn, elapsed) = laid_out(&format!("svg-odd-{n}"), &inner);
        assert_eq!(drawn, 1, "{tag}");
        assert!(elapsed < limit, "{tag}: {elapsed:?}");
    }
}
