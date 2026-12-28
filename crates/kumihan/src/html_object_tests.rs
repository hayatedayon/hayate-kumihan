//! 画像・罫線・埋め込みの要素の場所（字の位置と、その位置の中の番号）。

use crate::css::SelectorRelations;
use crate::html::{
    parse_chapter, parse_chapter_light, parse_chapter_numbered, parse_chapter_numbered_for_screen,
    parse_chapter_without_relations, MediaTarget, ObjectPlace, ParsedChapter,
};

#[allow(dead_code)]
mod shared {
    include!("../tests/html-cases/cases.rs");
}

fn places(parsed: &ParsedChapter) -> Vec<(usize, u32)> {
    parsed
        .objects
        .iter()
        .map(|&ObjectPlace { char_offset, index }| (char_offset as usize, index))
        .collect()
}

fn of(body: &str) -> Vec<(usize, u32)> {
    let xhtml = format!("<html><body>{body}</body></html>");
    places(&parse_chapter(&xhtml, "c.xhtml"))
}

#[test]
fn pictures_at_one_offset_are_numbered_in_document_order() {
    // 「あ」の後ろの 2 枚は字の位置 1、次の段落は区切りの後ろから。
    assert_eq!(
        of(r#"<p>あ<img src="a.png"/><img src="b.png"/>い</p>"#),
        [(1, 0), (1, 1)]
    );
    assert_eq!(
        of(r#"<p><img src="a.png"/></p><p><img src="b.png"/></p>"#),
        [(0, 0), (1, 0)]
    );
}

#[test]
fn every_counted_element_is_counted_whether_or_not_it_makes_an_item() {
    let body = r#"<p><img/><video></video><audio></audio><iframe></iframe><embed/><canvas></canvas><object><img src="c.png"/></object><svg><image href="x.png"/></svg>字</p>"#;
    let found = of(body);
    assert_eq!(found, (0..9).map(|k| (0, k)).collect::<Vec<_>>());
}

#[test]
fn nothing_inside_svg_or_math_or_a_template_is_counted() {
    assert_eq!(
        of(r#"<p><svg><image href="x.png"/><image href="y.png"/></svg>字</p>"#),
        [(0, 0)]
    );
    assert_eq!(
        of(
            r#"<p><math><mglyph/><img src="a.png"/></math><template><img src="b.png"/></template>字</p>"#
        ),
        []
    );
}

#[test]
fn a_rule_between_blocks_is_at_the_start_of_the_text_after_it() {
    assert_eq!(of("<p>あ</p><hr/><p>い</p>"), [(2, 0)]);
    assert_eq!(
        of(r#"<p>あ</p><hr/><hr/><p><img src="a.png"/>い</p>"#),
        [(2, 0), (2, 1), (2, 2)]
    );
    assert_eq!(of("<p>あ<hr/>い</p>"), [(1, 0)]);
}

#[test]
fn an_end_tag_of_a_rule_moves_no_other_object() {
    assert_eq!(of(r#"<p><img src="a.png"/>あ</p></hr><p>い</p>"#), [(0, 0)]);
}

#[test]
fn offsets_of_objects_never_go_back() {
    let found = of("<p>あ</p><hr/><p><audio></audio></p><p>い</p>");
    assert_eq!(found, [(2, 0), (2, 1)]);
}

#[test]
fn a_chapter_of_text_has_no_objects() {
    assert_eq!(of("<p>字だけの章。</p>"), []);
}

#[test]
fn every_reading_that_keeps_objects_numbers_them_alike() {
    let mut chapters: Vec<String> = shared::cases()
        .into_iter()
        .map(|case| format!("<html><body>{}</body></html>", case.body))
        .chain(shared::raw_cases().into_iter().map(|case| case.xhtml))
        .collect();
    chapters.push(
        r#"<html><body><h1 id="t">題<img src="h.png"/></h1><hr/><p><ruby>漢<img src="r.png"/><rt>かん</rt></ruby></p>
<picture><source media="(min-width: 1px)" srcset="w.png"/><img src="p.png"/></picture>
<table><tr><td><img src="t.png"/></td></tr></table><p><audio></audio></p><video poster="v.png"></video>
<p style="display:none"><img src="n.png"/></p><p><br/><img data-src="d.png"/></p></body></html>"#
            .to_string(),
    );
    let media = MediaTarget {
        width: 600.0,
        height: 800.0,
        color_scheme: crate::ColorScheme::Light,
    };
    let mut seen = 0;
    for xhtml in &chapters {
        let expected = places(&parse_chapter(xhtml, "c.xhtml"));
        seen += expected.len();
        let readings = [
            parse_chapter_without_relations(xhtml, "c.xhtml"),
            parse_chapter_numbered(xhtml, "c.xhtml"),
            parse_chapter_numbered_for_screen(
                xhtml,
                "c.xhtml",
                SelectorRelations::all(),
                None,
                false,
            ),
            parse_chapter_numbered_for_screen(
                xhtml,
                "c.xhtml",
                SelectorRelations::all(),
                Some(media),
                true,
            ),
            parse_chapter_light(xhtml, "c.xhtml", true),
        ];
        for (i, parsed) in readings.iter().enumerate() {
            assert_eq!(places(parsed), expected, "reading {i}: {xhtml}");
        }
        let text_only = parse_chapter_light(xhtml, "c.xhtml", false);
        assert_eq!(places(&text_only), [], "{xhtml}");
        assert!(
            expected.windows(2).all(|w| w[0] < w[1]),
            "{expected:?}: {xhtml}"
        );
    }
    assert!(seen > 10, "{seen}");
}

/// `mark_empty` の読みは、字の無い要素と塊を残す。残しても残さなくても、同じ番号になる。
#[test]
fn keeping_empty_elements_moves_no_object() {
    const PARTS: &[&str] = &[
        "<p>",
        "</p>",
        "<div>",
        "</div>",
        "<span>",
        "</span>",
        "<em></em>",
        "<span/>",
        "<p> </p>",
        "<p></p>",
        " ",
        "あ",
        "<br/>",
        "<hr/>",
        "<img src=\"a.png\"/>",
        "<audio></audio>",
        "<audio/>",
        "<video></video>",
        "<canvas></canvas>",
        "<p><audio></audio></p>",
        "<div><span></span><video></video></div>",
        "<table><tr><td>",
        "</td><td>",
        "</td></tr></table>",
        "<ruby>",
        "<rt>",
        "</rt>",
        "</ruby>",
        "<pre>",
        "</pre>",
        "<ul><li>",
        "</li></ul>",
        "<svg></svg>",
        "<q></q>",
    ];
    // 固定のくじ（xorshift）。失敗した章は文字列ごと出る。
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let mut next = |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n as u64) as usize
    };
    let media = MediaTarget {
        width: 600.0,
        height: 800.0,
        color_scheme: crate::ColorScheme::Light,
    };
    let mut seen = 0;
    for _ in 0..20_000 {
        let body: String = (0..1 + next(14))
            .map(|_| PARTS[next(PARTS.len())])
            .collect();
        let xhtml = format!("<html><body>{body}</body></html>");
        let expected = places(&parse_chapter(&xhtml, "c.xhtml"));
        seen += expected.len();
        for mark_empty in [false, true] {
            let parsed = parse_chapter_numbered_for_screen(
                &xhtml,
                "c.xhtml",
                SelectorRelations::all(),
                Some(media),
                mark_empty,
            );
            assert_eq!(places(&parsed), expected, "mark_empty {mark_empty}: {body}");
        }
    }
    assert!(seen > 10_000, "{seen}");
}
