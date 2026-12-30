//! 細工した章の読みの時間が、章の長さに比例すること。測り方は `test_scaling.rs`。

use std::time::Duration;

use super::lex::take_scanned;
use super::*;
use crate::test_scaling as scaling;

/// 本文だけの読みと、CSS を照合しない呼び手の読み（意味の印も作る）と、組版用の読みの時間。
fn read_time(xhtml: &str) -> Duration {
    let started = scaling::Stopwatch::start();
    let plain = parse_chapter_inner(
        xhtml,
        "c.xhtml",
        ParseChapterOpts {
            relations: None,
            build_plain_text: true,
            build_semantics: false,
            build_blocks: false,
            mark_headings: false,
            keep_blocks: false,
            media: None,
            mark_empty: false,
            number_elements: false,
            mark_places: false,
            all_attrs: false,
        },
    );
    let full = parse_chapter_without_relations(xhtml, "c.xhtml");
    let layout = parse_blocks_for_layout(
        xhtml,
        "c.xhtml",
        crate::css::SelectorRelations::all(),
        false,
    );
    let took = started.elapsed();
    assert_eq!(plain.plain_text, full.plain_text);
    drop(layout);
    took
}

fn body(inner: &str) -> String {
    format!("<html><body>{inner}</body></html>")
}

fn grows_linearly(label: &str, count: usize, make: impl Fn(usize) -> String) {
    scaling::assert_not_quadratic(label, count, |n| read_time(&make(n)));
}

/// 閉じていない開きタグの後ろに要素を並べた章。閉じタグを開きタグごとに探し直すと、
/// 開きタグの数（深さの上限まで）の倍率で、後ろを何度もなめる。大きさを変えても倍率は変わらないので、
/// 同じ数の、対応を取らない要素（`i`）を開いたままにした章と比べる。
#[test]
fn unclosed_elements_do_not_rescan_the_rest_of_the_chapter() {
    for name in ["svg", "math", "template", "epub:switch", "epub:trigger"] {
        let tail = "<b>x</b>".repeat(5_000);
        let open = body(&format!("{}{tail}", format!("<{name}>").repeat(200)));
        let plain = body(&format!("{}{tail}", "<i>".repeat(200)));
        scaling::assert_within_factor(
            &format!("閉じない {name}"),
            8.0,
            || read_time(&open),
            || read_time(&plain),
        );
    }
}

/// 閉じない引用符が並んでも、区切りで読む量は章の長さに比例する。時間でなく読んだ量で確かめるので、
/// 混んだマシンでも結果は変わらない。
#[test]
fn unclosed_quotes_are_read_without_rescanning() {
    let xhtml = body(&"<p title=\"a>x</p>".repeat(3_000));
    take_scanned();
    read_time(&xhtml);
    let work = take_scanned();
    // 引用符を読みに行ったこと（数えが働いていること）と、読み直していないこと。
    assert!(
        work >= xhtml.len() && work <= 24 * xhtml.len(),
        "{work} for {} bytes",
        xhtml.len()
    );
}

#[test]
fn comment_starts_are_read_in_linear_time() {
    grows_linearly("コメントの始まりの繰り返し", 20_000, |n| {
        body(&"<p>a<!--".repeat(n))
    });
    grows_linearly("閉じたコメントの繰り返し", 20_000, |n| {
        body(&"a<!--x-->".repeat(n))
    });
}

#[test]
fn deep_nesting_and_long_runs_are_read_in_linear_time() {
    grows_linearly("深い入れ子", 3_000, |n| {
        body(&"<div><span>x".repeat(n))
    });
    grows_linearly("似た要素の並び", 2_000, |n| {
        body(&"<p class=\"c\">a<em>b</em></p>".repeat(n))
    });
    grows_linearly("epub:switch の入れ子", 300, |n| {
        let one = format!(
            "{}<p>a</p>{}",
            "<epub:switch><epub:default>".repeat(8),
            "</epub:default></epub:switch>".repeat(8)
        );
        body(&one.repeat(n))
    });
}

/// `::before`・`::after` のある本の読みは、`ruby` の中の要素を控える。控える量が要素の数に
/// 比例し、開くたびに数え直さない。
#[test]
fn elements_in_one_ruby_are_recorded_in_linear_time() {
    for inner in ["<b>字</b>", "<rb>字</rb>", "<b/>"] {
        scaling::assert_not_quadratic(inner, 5_000, |n| {
            let xhtml = body(&format!("<ruby>{}<rt>よみ</rt></ruby>", inner.repeat(n)));
            let started = scaling::Stopwatch::start();
            let parsed = parse_blocks_for_layout(
                &xhtml,
                "c.xhtml",
                crate::css::SelectorRelations::all(),
                true,
            );
            let took = started.elapsed();
            drop(parsed);
            took
        });
    }
    // 長い親文字の後ろに要素が並ぶ形。要素を開くたびに親文字を数え直さない。
    scaling::assert_not_quadratic("長い親文字の後ろの空の要素", 5_000, |n| {
        let xhtml = body(&format!(
            "<ruby>{}{}<rt>よみ</rt></ruby>",
            "字".repeat(n * 20),
            "<b/>".repeat(n)
        ));
        let started = scaling::Stopwatch::start();
        let parsed = parse_blocks_for_layout(
            &xhtml,
            "c.xhtml",
            crate::css::SelectorRelations::all(),
            true,
        );
        let took = started.elapsed();
        drop(parsed);
        took
    });
}

/// 印や `<hr>` ごとに、それまでの本文や行内を数え直さない。
#[test]
fn marks_and_rules_do_not_recount_what_came_before() {
    grows_linearly("epub:type の印", 2_500, |n| {
        body(&"<p epub:type=\"a\">あいうえおかきくけこさしすせそ</p>".repeat(n))
    });
    // 空白の行内は長くする。短いと、数え直しても時間の比に現れない。
    let blank = format!("<b>{}</b>", " ".repeat(500));
    grows_linearly("空白の行内の後ろの hr", 400, |n| {
        body(&format!("<p>{}a{}</p>", blank.repeat(n), "<hr/>".repeat(n)))
    });
}

/// ブロックを包む行内の要素を閉じた後の字は、`::before`・`::after` の有る無しによらず、
/// 外の要素の段落にする。
#[test]
fn the_block_after_a_wrapping_element_belongs_to_the_outer_element() {
    let xhtml = body("<div><span><p>a</p></span>b</div>");
    for mark_empty in [false, true] {
        let (blocks, elems, _) = parse_blocks_for_layout(
            &xhtml,
            "c.xhtml",
            crate::css::SelectorRelations::all(),
            mark_empty,
        );
        let last = blocks.last().unwrap();
        assert_eq!(elems.get(last.elem).tag, "div", "{mark_empty}");
    }
}

/// 読みの無いルビと入れ子のルビの本文の字は、`::before`・`::after` の有る無しで変わらない。
#[test]
fn the_text_of_rubies_does_not_depend_on_generated_content() {
    let xhtml =
        body("<p><ruby><b></b><i>漢</i>字</ruby><ruby>前<ruby>中<rt>なか</rt></ruby></ruby></p>");
    let text = |mark_empty: bool| {
        let (blocks, _, _) = parse_blocks_for_layout(
            &xhtml,
            "c.xhtml",
            crate::css::SelectorRelations::all(),
            mark_empty,
        );
        blocks
            .iter()
            .flat_map(|block| &block.inlines)
            .map(|inline| match inline {
                Inline::Text { text, .. } => text.as_str(),
                Inline::Ruby { base, .. } => base.as_str(),
                _ => "",
            })
            .collect::<String>()
    };
    assert_eq!(text(true), "漢字前中");
    assert_eq!(text(false), "漢字前中");
}
