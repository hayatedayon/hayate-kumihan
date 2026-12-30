use std::collections::BTreeSet;

use super::*;
use crate::book::{Book, BookParts, ChapterPart};
use crate::css::explain::computed_text;
use crate::layout::{resolve_cached, RunShared, Source, StyleCache};
use crate::LayoutSettings;

/// `computed()` が答える性質。
const COMPUTED: &[&str] = &[
    "color",
    "display",
    "font-family",
    "font-size",
    "font-style",
    "font-weight",
    "line-height",
    "margin-bottom",
    "margin-left",
    "margin-right",
    "margin-top",
    "padding-bottom",
    "padding-left",
    "padding-right",
    "padding-top",
    "text-align",
    "text-indent",
    "writing-mode",
];

fn context(settings: &LayoutSettings, vertical: bool) -> ResolveContext<'static> {
    ResolveContext {
        root_font_size: settings.font_size,
        rem_font_size: settings.font_size,
        page_width: settings.page_width,
        page_height: settings.page_height,
        font_size_cap: settings.page_width.max(settings.page_height),
        line_height: 1.8,
        root_line_height: 1.8,
        abs_scale: settings.font_size / 16.0,
        color_scheme: settings.color_scheme,
        match_work: None,
        media_answers: None,
        forced_vertical: None,
        setting_vertical: None,
        unmarked_vertical: vertical,
        turned: false,
    }
}

/// 章の全部の要素を、章ごとに `each` へ渡す。返すのは渡した要素の数。
fn every_element(
    book: &Book,
    mut each: impl FnMut(usize, &StyleSheet, &ElemTable, &ResolveContext, &[ElemId]),
) -> usize {
    let settings = LayoutSettings::default();
    let shared = RunShared::for_call(None, Default::default());
    let ctx = context(&settings, book.is_vertical());
    let mut seen = 0;
    for index in 0..book.chapter_len() {
        let chapter = book.chapter(index).unwrap();
        let css = match chapter.css().unwrap() {
            Some(own) => shared.sheet(book, Source::Chapter(own), &settings),
            None => shared.book_sheet(book, &settings),
        };
        let xhtml = chapter.shared_xhtml().unwrap();
        let (blocks, elems, _) = crate::html::parse_blocks_for_screen(
            &xhtml,
            chapter.href(),
            css.selector_relations(),
            None,
            false,
        );
        let Some(first) = blocks.first() else {
            continue;
        };
        let ctx = css.with_root_rem(elems.chain(first.elem).root(), &ctx);
        let mut done = BTreeSet::new();
        let mut all = Vec::new();
        let targets = blocks.iter().flat_map(|block| {
            std::iter::once(block.elem).chain(block.inlines.iter().map(Inline::elem))
        });
        for target in targets {
            for elem in elems.chain(target).ids() {
                if done.insert(elem.index()) {
                    all.push(elem);
                }
            }
        }
        seen += all.len();
        each(index, &css, &elems, &ctx, &all);
    }
    seen
}

fn root_style(ctx: &ResolveContext) -> std::sync::Arc<ComputedStyle> {
    std::sync::Arc::new(ComputedStyle {
        font_size: ctx.root_font_size,
        text_align: crate::css::TextAlign::Justify,
        ..ComputedStyle::default()
    })
}

fn trace(
    elems: &ElemTable,
    elem: ElemId,
    css: &StyleSheet,
    ctx: &ResolveContext,
    root: &ComputedStyle,
) -> Box<Folded> {
    let options = ExplainOptions {
        every_custom_property: true,
        ..ExplainOptions::new()
    };
    let Traced::Found(folded) =
        levels(elems, elem, css, ctx, root, &options, u64::MAX - 1, &|| {
            false
        })
    else {
        panic!("no trace for element {}", elem.index());
    };
    folded
}

/// 章の全部の要素で、組版が節を分け合って解いた指定と、跡を取って解いた指定を比べる。
pub(super) fn compare_every_element(book: &Book) -> usize {
    every_element(book, |index, css, elems, ctx, all| {
        let root = root_style(ctx);
        let mut cache = StyleCache::new();
        for &elem in all {
            let laid = resolve_cached(&mut cache, elems, css, ctx, &root, elem);
            let traced = trace(elems, elem, css, ctx, &root);
            assert_eq!(
                format!("{:?}", *laid),
                format!("{:?}", traced.style().unwrap()),
                "chapter {index}, element {}",
                elem.index()
            );
        }
    })
}

/// どこかの要素で勝った宣言だけを残したシートで、全部の要素の `computed()` が同じになる。
pub(super) fn winners_compute_the_same(book: &Book) -> usize {
    every_element(book, |index, css, elems, ctx, all| {
        let root = root_style(ctx);
        let mut keep = std::collections::HashSet::new();
        for &elem in all {
            for candidate in trace(elems, elem, css, ctx, &root).winners() {
                keep.insert((
                    candidate.slot as u8,
                    candidate.order,
                    candidate.name.clone(),
                    candidate.value.clone(),
                ));
            }
        }
        let only = css.with_only(&keep);
        let mut full = StyleCache::new();
        let mut less = StyleCache::new();
        for &elem in all {
            let a = resolve_cached(&mut full, elems, css, ctx, &root, elem);
            let b = resolve_cached(&mut less, elems, &only, ctx, &root, elem);
            for name in COMPUTED {
                assert_eq!(
                    computed_text(&a, name),
                    computed_text(&b, name),
                    "chapter {index}, element {}, {name}",
                    elem.index()
                );
            }
        }
    })
}

fn book(css: &str, body: &str) -> Book {
    BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html class=\"r\"><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        css: css.to_string(),
        ..Default::default()
    }
    .into_book()
}

#[test]
fn every_element_is_traced_to_the_style_the_layout_uses() {
    let css = "html { font-size: 110% } body { color: #222; line-height: 1.6; --ink: teal } \
               li:first-child { color: red } li:nth-child(2n) { font-style: italic } \
               li + li + li { font-weight: bold } h1 ~ p { text-indent: 1em } \
               p > span.a { color: var(--ink); font-size: 1.2rem } a[href] { color: navy } \
               td { padding: 2px 3px } div p { margin: 1em auto } \
               em { color: inherit; margin-left: inherit } q { display: contents } \
               .v { visibility: hidden; background: yellow } \
               h1 { font: italic 20px serif; font-size: 10px } \
               h1 { font-size: 30px; font: bold 12px/2 serif } \
               p { color: maroon; color: nonsense } a { color: revert } \
               ul { border: 1px solid; border-top-width: 2px; place-items: center }";
    let item = "<li><span class=\"a\">x</span><em>y</em></li>";
    let body = format!(
        "<h1>a</h1><p><span class=\"a\">b</span> <a href=\"#c\">c</a></p><ul>{}</ul>\
         <div><p style=\"color: green\">d<q>e</q><span class=\"v\">f</span></p>\
         <p align=\"center\">g<br/>h</p></div><table><tr><td width=\"40\">i</td></tr></table>",
        item.repeat(5)
    );
    assert!(compare_every_element(&book(css, &body)) > 30);
    assert!(winners_compute_the_same(&book(css, &body)) > 30);
}

#[test]
fn a_spent_budget_of_matching_gives_no_trace() {
    let book = book(
        "div div div p { color: red }",
        "<div><div><div><p>a</p></div></div></div>",
    );
    let shared = RunShared::for_call(None, Default::default());
    let css = shared.book_sheet(&book, &LayoutSettings::default());
    let chapter = book.chapter(0).unwrap();
    let (blocks, elems, _) = crate::html::parse_blocks_for_screen(
        &chapter.shared_xhtml().unwrap(),
        chapter.href(),
        css.selector_relations(),
        None,
        false,
    );
    let work = std::cell::Cell::new(0);
    let ctx = ResolveContext {
        root_font_size: 16.0,
        rem_font_size: 16.0,
        page_width: 600.0,
        page_height: 800.0,
        font_size_cap: 800.0,
        line_height: 1.8,
        root_line_height: 1.8,
        abs_scale: 1.0,
        color_scheme: crate::ColorScheme::Light,
        match_work: Some(&work),
        media_answers: None,
        forced_vertical: None,
        setting_vertical: None,
        unmarked_vertical: false,
        turned: false,
    };
    let elem = blocks.first().unwrap().elem;
    let root = ComputedStyle::default();
    assert!(matches!(
        levels(
            &elems,
            elem,
            &css,
            &ctx,
            &root,
            &ExplainOptions::new(),
            1,
            &|| false
        ),
        Traced::Exhausted
    ));
}

/// セレクタも宣言も多い規則を深い鎖に当てても、跡の仕事量は組版の照合と同じ桁で済む。
#[test]
fn a_rule_with_many_declarations_costs_each_element_one_look() {
    let selectors = (0..4095)
        .map(|i| format!("q{i}"))
        .chain(["div".to_string()])
        .collect::<Vec<_>>()
        .join(",");
    let css = format!("{selectors} {{ {} }}", "color: red;".repeat(4096));
    let book = book(&css, &format!("{}a", "<div>".repeat(64)));
    let shared = RunShared::for_call(None, Default::default());
    let css = shared.book_sheet(&book, &LayoutSettings::default());
    let chapter = book.chapter(0).unwrap();
    let (blocks, elems, _) = crate::html::parse_blocks_for_screen(
        &chapter.shared_xhtml().unwrap(),
        chapter.href(),
        css.selector_relations(),
        None,
        false,
    );
    let ctx = ResolveContext {
        root_font_size: 16.0,
        rem_font_size: 16.0,
        page_width: 600.0,
        page_height: 800.0,
        font_size_cap: 800.0,
        line_height: 1.8,
        root_line_height: 1.8,
        abs_scale: 1.0,
        color_scheme: crate::ColorScheme::Light,
        match_work: None,
        media_answers: None,
        forced_vertical: None,
        setting_vertical: None,
        unmarked_vertical: false,
        turned: false,
    };
    let deepest = blocks.first().unwrap().elem;
    let levels_deep = elems.chain(deepest).refs().len() as u64;
    assert!(levels_deep > 60);
    // 段ごとに、照合で 1 回と、当たったセレクタ探しで 1 回、4,096 のセレクタを見る。
    let budget = levels_deep * 4096 * 3;
    let root = ComputedStyle::default();
    assert!(matches!(
        levels(
            &elems,
            deepest,
            &css,
            &ctx,
            &root,
            &ExplainOptions::new(),
            budget,
            &|| false
        ),
        Traced::Found(_)
    ));
}
