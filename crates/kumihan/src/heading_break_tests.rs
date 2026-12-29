//! 見出しを次のブロックと同じページに置く（`break-after: avoid`）ことのテスト。

use crate::book::{BookParts, ChapterPart};
use crate::display::{DisplayItem, Page};
use crate::{Engine, LayoutSettings};

fn lay(body: &str, css: &str, vertical: bool) -> Vec<Page> {
    let book = BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        vertical,
        css: css.to_string(),
        ..Default::default()
    }
    .into_book();
    let settings = LayoutSettings {
        page_width: 400.0,
        page_height: 400.0,
        margin: Some(40.0),
        font_size: 20.0,
        ..LayoutSettings::default()
    };
    Engine::new()
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
}

/// `ch` の字がある最初のページの番号。
fn page_of(pages: &[Page], ch: char) -> Option<usize> {
    pages.iter().position(|p| {
        p.items
            .iter()
            .any(|i| matches!(i, DisplayItem::Glyph(g) if g.ch == ch))
    })
}

/// 1 行の段落を `n` 個並べた後ろに、見出しと本文を置いた本。
fn book_body(n: usize, heading: &str) -> String {
    format!("{}{heading}<p>本文</p><p>続き</p>", "<p>あ</p>".repeat(n))
}

/// 見出しの位置を 1 行ずつずらして、見出しがページの最後の行になる場合を必ず通す。
fn sweep(heading: &str, css: &str, vertical: bool) -> Vec<(usize, usize, usize)> {
    (1..=40)
        .map(|n| {
            let pages = lay(&book_body(n, heading), css, vertical);
            (
                n,
                page_of(&pages, '見').expect("見出しが組まれている"),
                page_of(&pages, '本').expect("本文が組まれている"),
            )
        })
        .collect()
}

#[test]
fn a_heading_never_ends_a_page_when_the_next_block_starts_on_the_next() {
    for vertical in [false, true] {
        for tag in ["h1", "h2", "h3", "h4", "h5", "h6"] {
            let heading = format!("<{tag}>見出し</{tag}>");
            let rows = sweep(&heading, "", vertical);
            // 後ろの本文が次のページへ回る位置があった（掃引が見出しの取り残しを通った）。
            assert!(
                rows.iter().any(|&(_, h, b)| b > h || h > 0),
                "{tag}: 掃引が 1 ページに収まった"
            );
            for (n, h, b) in rows {
                assert_eq!(h, b, "{tag} 縦={vertical} n={n}: 見出しが次と別のページ");
            }
        }
    }
}

#[test]
fn break_after_auto_lets_a_heading_end_a_page() {
    for vertical in [false, true] {
        let rows = sweep("<h2>見出し</h2>", "h2{break-after:auto}", vertical);
        assert!(
            rows.iter().any(|&(_, h, b)| h != b),
            "縦={vertical}: auto なら取り残しが起きる"
        );
    }
}

#[test]
fn break_after_avoid_works_on_any_block_and_in_the_old_spelling() {
    for css in [".k{break-after:avoid}", ".k{page-break-after:avoid}"] {
        let rows = sweep("<p class=\"k\">見出し</p>", css, false);
        for (n, h, b) in rows {
            assert_eq!(h, b, "{css} n={n}");
        }
    }
    // 指定が無い段落は、これまでどおりページの最後の行に置かれる。
    let rows = sweep("<p>見出し</p>", "", false);
    assert!(rows.iter().any(|&(_, h, b)| h != b));
}

#[test]
fn a_heading_stays_with_the_first_lines_of_a_block_longer_than_a_page() {
    // 次のブロックが 1 ページに入らない長さでも、先頭の行が見出しと同じページにある。
    let long = format!("本文{}", "あ".repeat(900));
    for n in 1..=40 {
        let body = format!("{}<h2>見出し</h2><p>{long}</p>", "<p>あ</p>".repeat(n));
        let pages = lay(&body, "", false);
        assert!(pages.len() >= 2, "n={n}: 長い段落が複数のページにまたがる");
        assert_eq!(page_of(&pages, '見'), page_of(&pages, '本'), "n={n}");
    }
}

/// `unit` を `n` 個並べた本を組むときの、先読みの仕事の回数。
fn lookahead_work(unit: &str, n: usize) -> usize {
    crate::layout::AVOID_LOOKAHEAD_WORK.with(|w| w.set(0));
    lay(&unit.repeat(n), "", false);
    crate::layout::AVOID_LOOKAHEAD_WORK.with(|w| w.get())
}

#[test]
fn a_long_run_of_blocks_kept_with_the_next_is_not_rescanned_for_every_block() {
    for unit in [
        "<h2>あ</h2>",
        "<p style=\"break-after:avoid\">あ</p>",
        "<p style=\"break-after:avoid;margin:0\">あ</p>",
    ] {
        let small = lookahead_work(unit, 500);
        let large = lookahead_work(unit, 2000);
        // 4 倍の数なら、仕事も 4 倍ほど。並びの終わりまで毎回見ると 16 倍になる。
        assert!(small > 0, "{unit}");
        assert!(large < small * 6, "{unit}: {small} -> {large}");
    }
}
