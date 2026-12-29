//! `margin` と `padding` の割合が、包む箱の行の方向の内容の長さに掛かることのテスト。

use crate::book::{BookParts, ChapterPart};
use crate::display::DisplayItem;
use crate::{Engine, LayoutSettings};

const SIZE: f32 = 20.0;
const MARGIN: f32 = 50.0;

/// 1 ページ目の字の位置（横書きは x と y、縦書きは行の方向の y と積む向きの x）。
/// 版面は 200×200px。
fn places(css: &str, body: &str, vertical: bool) -> Vec<(char, f32, f32)> {
    let book = BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        vertical,
        css: format!("p, div {{ margin: 0 }} p {{ text-indent: 0 }} {css}"),
        ..Default::default()
    }
    .into_book();
    let settings = LayoutSettings {
        page_width: 300.0,
        page_height: 300.0,
        margin: Some(MARGIN),
        font_size: SIZE,
        ..LayoutSettings::default()
    };
    let page = Engine::new()
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
        .remove(0);
    page.items
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) if vertical => Some((g.ch, g.y, g.x)),
            DisplayItem::Glyph(g) => Some((g.ch, g.x, g.y)),
            _ => None,
        })
        .collect()
}

/// 字 `ch` の（行の方向、積む向き）の位置。
fn at(css: &str, body: &str, vertical: bool, ch: char) -> (f32, f32) {
    places(css, body, vertical)
        .iter()
        .find(|g| g.0 == ch)
        .map(|g| (g.1, g.2))
        .unwrap()
}

/// `css` と `same` で、すべての字が同じ位置にある。
fn same(css: &str, same: &str, body: &str) {
    for vertical in [false, true] {
        let (a, b) = (places(css, body, vertical), places(same, body, vertical));
        assert_eq!(a.len(), b.len(), "{vertical} {css}");
        for (a, b) in a.iter().zip(&b) {
            assert!(
                a.0 == b.0 && (a.1 - b.1).abs() < 0.1 && (a.2 - b.2).abs() < 0.1,
                "{vertical} {css}: {a:?} {b:?}"
            );
        }
    }
}

const TWO: &str = "<p>あ</p><div class=\"b\"><p>いいいい</p></div><p>う</p>";

#[test]
fn padding_is_taken_from_the_line_length_on_every_side() {
    same(".b { padding: 10% }", ".b { padding: 20px }", TWO);
    same(
        ".b { padding: 5% 10% 15% 20% }",
        ".b { padding: 10px 20px 30px 40px }",
        TWO,
    );
    same(
        ".b { padding-inline-start: 10%; padding-block-start: 5% }",
        ".b { padding-inline-start: 20px; padding-block-start: 10px }",
        TWO,
    );
}

#[test]
fn a_nested_percentage_is_taken_from_the_containing_box() {
    let body = "<div class=\"a\"><div class=\"b\"><p>いい</p></div></div>";
    // 外の箱の内側は 200 - 2×40 = 120px。
    same(
        ".a { margin: 20% } .b { padding-left: 10%; padding-top: 10% }",
        ".a { margin: 40px } .b { padding-left: 12px; padding-top: 12px }",
        body,
    );
    same(
        ".a { padding: 20% } .b { margin: 10% }",
        ".a { padding: 40px } .b { margin: 12px }",
        body,
    );
}

#[test]
fn margins_are_taken_from_the_line_length() {
    same(".b { margin: 10% }", ".b { margin: 20px }", TWO);
    same(
        ".b { margin-block: 25% 5% }",
        ".b { margin-block: 50px 10px }",
        TWO,
    );
    // 積む向きの辺が効いている。
    for vertical in [false, true] {
        let step = |css: &str| {
            let body = "<p>あ</p><p class=\"b\">いい</p>";
            let first = at(css, body, vertical, 'あ').1;
            (at(css, body, vertical, 'い').1 - first).abs()
        };
        let moved = step(".b { margin-block-start: 25% }") - step("");
        assert!((moved - 50.0).abs() < 0.5, "{vertical}: {moved}");
    }
}

#[test]
fn a_percentage_beside_a_float_and_on_the_float_is_taken_from_the_containing_box() {
    let body = "<div class=\"f\">浮</div><div class=\"b\"><p>いい<br/>いい</p></div>";
    let float = ".f { float: left; width: 2em; height: 2em }";
    same(
        &format!("{float} .b {{ padding-top: 10% }}"),
        &format!("{float} .b {{ padding-top: 20px }}"),
        body,
    );
}

#[test]
fn a_flex_item_takes_the_padding_from_its_container() {
    let body = "<div class=\"f\"><div class=\"i\">いい</div><div>う</div></div>";
    same(
        ".f { display: flex; margin: 10% } .i { padding: 10% }",
        ".f { display: flex; margin: 20px } .i { padding: 20px }",
        body,
    );
}

/// 1 ページ目の画像の幅。版面は 200×200px、画像は 400×40px。
fn image_widths(css: &str, body: &str) -> Vec<f32> {
    let mut book = BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        css: format!("p, div {{ margin: 0 }} p {{ text-indent: 0 }} {css}"),
        ..Default::default()
    };
    let mut png = Vec::new();
    image::RgbImage::new(400, 40)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    book.images.insert("OEBPS/a.png".to_string(), png.into());
    let settings = LayoutSettings {
        page_width: 300.0,
        page_height: 300.0,
        margin: Some(MARGIN),
        font_size: SIZE,
        ..LayoutSettings::default()
    };
    let page = Engine::new()
        .session(book.into_book())
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
        .remove(0);
    page.items
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Image(image) => Some(image.rect.width.round()),
            _ => None,
        })
        .collect()
}

#[test]
fn an_image_width_percentage_is_taken_from_the_containing_box() {
    let block = "<p><img src=\"a.png\"/></p>";
    let in_text = "<p>あ<img src=\"a.png\"/></p>";
    let nested = "<div class=\"o\"><p><img src=\"a.png\"/></p></div>";
    for body in [block, in_text] {
        assert_eq!(image_widths("img { width: 50% }", body), [100.0], "{body}");
    }
    assert_eq!(
        image_widths(
            ".o { margin: 0 20px; padding: 0 20px } img { width: 50% }",
            nested
        ),
        [60.0]
    );
    assert_eq!(
        image_widths("img { display: block; width: 50%; margin: 0 20px }", block),
        [100.0]
    );
}

#[test]
fn a_flex_item_width_percentage_is_taken_from_its_container() {
    let body = "<div class=\"f\"><div class=\"a\">あ</div><div class=\"b\">い</div></div>";
    let flex = ".f { display: flex }";
    for (percent, px) in [
        (".a { width: 50% }", ".a { width: 100px }"),
        (".a { min-width: 50% }", ".a { min-width: 100px }"),
        (
            ".a { width: 100%; max-width: 25% }",
            ".a { width: 200px; max-width: 50px }",
        ),
    ] {
        assert_eq!(
            places(&format!("{flex} {percent}"), body, false),
            places(&format!("{flex} {px}"), body, false),
            "{percent}"
        );
    }
    let column = ".f { display: flex; flex-direction: column; \
                  align-items: flex-start }";
    assert_eq!(
        places(&format!("{column} .a {{ width: 50% }}"), body, false),
        places(&format!("{column} .a {{ width: 100px }}"), body, false),
    );
}

#[test]
fn a_flex_basis_and_a_column_gap_percentage_are_taken_from_the_container() {
    let body = "<div class=\"f\"><div class=\"a\">あ</div><div class=\"b\">い</div></div>";
    let flex = ".f { display: flex }";
    let grid = ".f { display: grid; grid-template-columns: 1fr 1fr }";
    for vertical in [false, true] {
        for (css, percent, px) in [
            (flex, ".a { flex-basis: 25% }", ".a { flex-basis: 50px }"),
            (flex, ".a { flex: 0 0 25% }", ".a { flex: 0 0 50px }"),
            (flex, ".f { column-gap: 10% }", ".f { column-gap: 20px }"),
            (flex, ".f { gap: 5% 10% }", ".f { gap: 10px 20px }"),
            (grid, ".f { column-gap: 10% }", ".f { column-gap: 20px }"),
        ] {
            assert_eq!(
                places(&format!("{css} {percent}"), body, vertical),
                places(&format!("{css} {px}"), body, vertical),
                "{vertical}: {css} {percent}"
            );
        }
    }
}

/// 1 章を組んだ、全ページの字と画像の位置。画像は `a.png`（400×40px）。
fn all_places(css: &str, body: &str, vertical: bool) -> Vec<(usize, char, f32, f32)> {
    let mut book = BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        vertical,
        css: format!("p, div {{ margin: 0 }} p {{ text-indent: 0 }} {css}"),
        ..Default::default()
    };
    let mut png = Vec::new();
    image::RgbImage::new(400, 40)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    book.images.insert("OEBPS/a.png".to_string(), png.into());
    let settings = LayoutSettings {
        page_width: 300.0,
        page_height: 300.0,
        margin: Some(MARGIN),
        font_size: SIZE,
        ..LayoutSettings::default()
    };
    let out = Engine::new()
        .session(book.into_book())
        .unwrap()
        .layout(&settings)
        .unwrap();
    out.pages
        .iter()
        .enumerate()
        .flat_map(|(n, page)| {
            page.items.iter().filter_map(move |item| match item {
                DisplayItem::Glyph(g) => Some((n, g.ch, g.x, g.y)),
                DisplayItem::Image(i) => Some((n, '絵', i.rect.x, i.rect.y)),
                _ => None,
            })
        })
        .collect()
}

#[test]
fn a_ratio_box_that_holds_positioned_content_does_not_open_a_gap() {
    let bodies = [
        "<iframe class=\"a\">代わり</iframe>",
        "<video class=\"a\">代わり</video>",
        "\n <img class=\"a\" src=\"a.png\"/>\n <img class=\"a\" src=\"a.png\"/>\n ",
        "<div class=\"a\"><p>代わり</p></div>",
    ];
    let abs = ".a { position: absolute; top: 0; left: 0 }";
    for vertical in [false, true] {
        for body in bodies {
            let body = format!("<p>あ</p><div class=\"v\">{body}</div><p>う</p>");
            for height in ["", "height: 0;"] {
                for side in ["top", "bottom", "left", "right"] {
                    // 行の方向の辺は、割合のとおりに空ける。
                    let across = if vertical {
                        matches!(side, "top" | "bottom")
                    } else {
                        matches!(side, "left" | "right")
                    };
                    if across {
                        continue;
                    }
                    let lay = |pad: &str| {
                        let css = format!(
                            ".v {{ position: relative; {height} padding-{side}: {pad} }} {abs}"
                        );
                        all_places(&css, &body, vertical)
                    };
                    // 置き換えない割合は、直す前と同じく字の大きさに掛かる。
                    assert_eq!(
                        lay("56.25%"),
                        lay("11.25px"),
                        "{vertical} {height} {side} {body}"
                    );
                }
            }
        }
    }
}

/// 流れの中の子がある箱と、中身の無い空き取りの箱は、割合のとおりに空ける。
#[test]
fn a_box_with_content_in_the_flow_keeps_its_ratio_padding() {
    for body in [
        "<p>い</p>",
        "<p class=\"a\">い</p><p>え</p>",
        "<br/>",
        "\u{3000}",
    ] {
        let body = format!("<p>あ</p><div class=\"v\">{body}</div><p>う</p>");
        let lay = |pad: &str| {
            let css = format!(".v {{ padding-top: {pad} }} .a {{ position: absolute }}");
            all_places(&css, &body, false)
        };
        assert_eq!(lay("50%"), lay("100px"), "{body}");
        assert_ne!(lay("50%"), lay("0"), "{body}");
    }
}

#[test]
fn a_percentage_base_is_inside_the_borders() {
    same(
        ".b { border: 20px solid } .b p { padding: 10% }",
        ".b { border: 20px solid } .b p { padding: 16px }",
        TWO,
    );
}

/// 表の中の割合は包む箱の長さが分からないので解かず、表の外の祖先の割合は解く。
#[test]
fn a_table_leaves_its_percentages_and_its_ancestors_are_resolved() {
    let body = "<p>あ</p><div class=\"b\"><table><tr><td><p>い</p></td></tr></table></div>";
    same(".b { padding: 10% }", ".b { padding: 20px }", body);
}

#[test]
fn contents_right_to_left_and_negative_percentages_are_resolved() {
    same(
        ".f { display: flex } .c { display: contents } .i { padding: 10% }",
        ".f { display: flex } .c { display: contents } .i { padding: 20px }",
        "<div class=\"f\"><div class=\"c\"><div class=\"i\">あ</div></div></div>",
    );
    same(
        ".b { direction: rtl; margin-left: 10% }",
        ".b { direction: rtl; margin-left: 20px }",
        TWO,
    );
    same(
        ".b { margin: 0 20px } .b p { margin-left: -5% }",
        ".b { margin: 0 20px } .b p { margin-left: -8px }",
        TWO,
    );
}

/// 字を直に持つ箱は、重ねる箱ではないので、割合のとおりに空ける。
#[test]
fn a_box_with_its_own_text_is_not_a_ratio_box() {
    let body = "<p>あ</p><p class=\"v\">い<span class=\"a\">う</span></p><p>え</p>";
    let lay = |pad: &str| {
        let css = format!(".v {{ padding-top: {pad} }} .a {{ position: absolute }}");
        all_places(&css, body, false)
    };
    assert_eq!(lay("50%"), lay("100px"));
    assert_ne!(lay("50%"), lay("0"));
}

#[test]
fn a_multicolumn_gap_percentage_is_taken_from_the_columns_box() {
    let body = format!("<div class=\"c\"><p>{}</p></div>", "あ".repeat(30));
    for vertical in [false, true] {
        for (percent, px) in [
            (
                ".c { column-count: 2; column-gap: 10% }",
                ".c { column-count: 2; column-gap: 20px }",
            ),
            (
                ".c { column-count: 2; gap: 0 20% }",
                ".c { column-count: 2; column-gap: 40px }",
            ),
        ] {
            assert_eq!(
                places(percent, &body, vertical),
                places(px, &body, vertical),
                "{vertical}: {percent}"
            );
        }
    }
}

#[test]
fn a_row_gap_percentage_is_taken_from_a_given_height_and_is_zero_without_one() {
    let body = "<div class=\"f\"><p>あ</p><p>い</p></div>";
    let flex = "display: flex; flex-direction: column";
    for vertical in [false, true] {
        let size = if vertical { "width" } else { "height" };
        let css = |gap: &str, len: &str| format!(".f {{ {flex}; {len} {gap} }}");
        let given = format!("{size}: 200px;");
        assert_eq!(
            places(&css("row-gap: 10%", &given), body, vertical),
            places(&css("row-gap: 20px", &given), body, vertical),
            "{flex} {vertical}"
        );
        assert_eq!(
            places(&css("gap: 10% 0", ""), body, vertical),
            places(&css("gap: 0", ""), body, vertical),
            "{flex} {vertical}"
        );
    }
}

#[test]
fn a_height_percentage_of_a_vertical_flex_item_is_taken_from_the_container() {
    let body = "<div class=\"f\"><p class=\"a\">あ</p><p>い</p></div>";
    for direction in ["row", "column"] {
        let css = |height: &str| {
            format!(".f {{ display: flex; flex-direction: {direction} }} .a {{ height: {height} }}")
        };
        assert_eq!(
            places(&css("50%"), body, true),
            places(&css("100px"), body, true),
            "{direction}"
        );
    }
}

/// grid は、高さの指定が無ければ行の間を 0 にした高さに割合を掛けて並べ直し、行は下へはみ出す。
#[test]
fn a_grid_row_gap_percentage_without_a_height_is_taken_from_the_content_height() {
    let body = "<div class=\"f\"><p>あ</p><p>い</p></div><p>う</p>";
    for vertical in [false, true] {
        let lay = |gap: &str| {
            let css = format!(".f {{ display: grid; grid-template-columns: 1fr; {gap} }}");
            places(&css, body, vertical)
        };
        let block = |p: &(char, f32, f32)| if vertical { -p.2 } else { p.2 };
        let (none, some) = (lay(""), lay("row-gap: 10%"));
        let row = block(&none[1]) - block(&none[0]);
        let shifted = block(&some[1]) - block(&none[1]);
        assert!(
            (shifted - row * 0.2).abs() < 0.5,
            "{vertical}: {shifted} {row}"
        );
        // 入れ物の高さは変わらないので、後ろの段落は動かない。
        assert_eq!(block(&some[2]), block(&none[2]), "{vertical}");
    }
}

/// 段の間の割合は、段を持つ箱の内容の長さに掛け、中の段落の余白は引かない。
#[test]
fn a_multicolumn_gap_percentage_ignores_the_margins_inside_the_columns() {
    let body = format!("<div class=\"c\"><p>{}</p></div>", "あ".repeat(30));
    for vertical in [false, true] {
        let lay = |gap: &str| {
            let side = if vertical { "top" } else { "left" };
            let css = format!(
                ".c {{ column-count: 2; padding: 20px; column-gap: {gap} }} \
                 .c p {{ margin-{side}: 10px }}"
            );
            places(&css, &body, vertical)
        };
        assert_eq!(lay("10%"), lay("16px"), "{vertical}");
    }
}

/// 字と、塊の位置指定の子の両方を持つ箱は、どの塊から見ても重ねる箱ではない。
#[test]
fn a_box_with_text_and_positioned_blocks_keeps_its_ratio_padding() {
    for body in ["い<div class=\"a\">う</div>", "<div class=\"a\">う</div>い"] {
        let body = format!("<p>あ</p><div class=\"v\">{body}</div><p>え</p>");
        let lay = |pad: &str| {
            let css = format!(".v {{ padding-top: {pad} }} .a {{ position: absolute }}");
            all_places(&css, &body, false)
        };
        assert_eq!(lay("50%"), lay("100px"), "{body}");
    }
}

#[test]
fn a_row_gap_percentage_follows_box_sizing_wrapping_and_a_later_length() {
    let body = "<div class=\"f\"><p class=\"w\">あ</p><p class=\"w\">い</p></div>";
    let same_places = |a: &str, b: &str| {
        assert_eq!(places(a, body, false), places(b, body, false), "{a}");
    };
    let column = "display: flex; flex-direction: column";
    same_places(
        &format!(".f {{ {column}; height: 200px; padding: 20px; box-sizing: border-box; row-gap: 10% }}"),
        &format!(".f {{ {column}; height: 200px; padding: 20px; box-sizing: border-box; row-gap: 16px }}"),
    );
    let wrap = "display: flex; flex-wrap: wrap; height: 200px";
    same_places(
        &format!(".f {{ {wrap}; row-gap: 10% }} .w {{ width: 100% }}"),
        &format!(".f {{ {wrap}; row-gap: 20px }} .w {{ width: 100% }}"),
    );
    same_places(
        &format!(".f {{ {column}; height: 200px; row-gap: 10%; row-gap: 8px }}"),
        &format!(".f {{ {column}; height: 200px; row-gap: 8px }}"),
    );
}

/// 縦組みの行に並べる flex の主の向きは高さなので、`min-height` と `max-height` が効く。
#[test]
fn a_vertical_flex_row_reads_the_minimum_and_maximum_height() {
    let body = "<div class=\"f\"><p class=\"a\">あ</p><p>い</p></div>";
    let lay = |item: &str| {
        let css = format!(".f {{ display: flex }} .a {{ {item} }}");
        places(&css, body, true)
    };
    let gap = |p: &[(char, f32, f32)]| p[1].1 - p[0].1;
    assert!(gap(&lay("min-height: 150px")) >= 149.0);
    assert_eq!(lay("min-height: 75%"), lay("min-height: 150px"));
    assert_eq!(lay("height: 150px; max-height: 50%"), lay("height: 100px"));
    assert_eq!(lay("min-width: 150px"), lay(""));
}
