//! 細工した章の読みの時間が、章の長さに比例すること。測り方は `test_scaling.rs`。

use std::time::Duration;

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
        },
    );
    let full = parse_chapter_without_relations(xhtml, "c.xhtml");
    let layout = parse_blocks_for_layout(xhtml, "c.xhtml", crate::css::SelectorRelations::all());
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

#[test]
fn unclosed_quotes_and_comment_starts_are_read_in_linear_time() {
    grows_linearly("閉じない引用符", 3_000, |n| {
        body(&"<p title=\"a>x</p>".repeat(n))
    });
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
