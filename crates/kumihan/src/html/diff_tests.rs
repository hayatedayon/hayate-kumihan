//! 凍結した前の読み（`frozen.rs`）と今の読みが、同じ入力に同じ出力を返すことを確かめる。
//! 比べるのは、下ごしらえの後の文字、要素の木の全部の欄、読みの出力（ブロックと行内、要素の表の
//! 全部の行、本文、アンカー、意味の印）。
//!
//! 違ってよい形は `<epub:template>` の 1 つだけで、期待する結果は
//! `the_one_allowed_difference_is_epub_template` に固定している。ほかの入力の欠片には入れない。
//!
//! 入力の数は `HTML_DIFF_CASES` で、乱数の種は `HTML_DIFF_SEED` で替えられる。

use super::frozen::{
    old_element_tree, old_parse_chapter_inner, old_strip_html_comments, old_strip_inert_markup,
};
use super::*;
use crate::css::SelectorRelations;
use crate::html_test_inputs::{Xorshift, FRAGMENTS};

/// 下ごしらえ（コメントと読まない所の除去）と、タグの対応を取る所に効く欠片。
const EXTRA: &[&str] = &[
    "<",
    "<<",
    "<!",
    "<!-",
    "--",
    "!>",
    "->",
    ">",
    "<!-->",
    "<!--->",
    "<!-- a -->",
    "<!-- a --!>",
    "<!-- <p> -->",
    "<!-- </template> -->",
    "&am",
    "p;",
    "&#x30",
    "42;",
    "br>",
    "p>",
    "template>",
    "/template>",
    "<temp",
    "late>",
    "switch",
    "template",
    "trigger",
    "<template>",
    "</template>",
    "<template/>",
    "<template />",
    "<template x=\">\">",
    "<TEMPLATE>",
    "</TEMPLATE>",
    "<h:template>",
    "</h:template>",
    "<epub:switch>",
    "</epub:switch>",
    "<EPUB:SWITCH>",
    "</epub:switch a=\"</\">",
    "<epub:case>",
    "<epub:case/>",
    "<epub:case required-namespace=\"http://www.w3.org/2000/svg\">",
    "<epub:case required-namespace=\"x:unknown\">",
    "</epub:case>",
    "<epub:default>",
    "<epub:default/>",
    "</epub:default>",
    "<epub:trigger>",
    "</epub:trigger>",
    "<epub:trigger />",
    "<svg>",
    "<svg/>",
    "<svg />",
    "</svg>",
    "<s:svg>",
    "</s:svg>",
    "<SVG>",
    "<svg a=\">\">",
    "<math>",
    "<m:math>",
    "</math>",
    "</m:math>",
    "<mi>x</mi>",
    "<script>",
    "</script>",
    "</SCRIPT >",
    "<style>",
    "</style>",
    "<scripts>",
    "<![CDATA[",
    "]]>",
    "]>",
    "<!DOCTYPE x [ <!ENTITY a \"b>c\"> ]>",
    "<a title=\"x>",
    "<p title='<!--'>",
    "\"",
    "'",
    "a",
    "<hr/>",
    " ",
    "<b> </b>",
    "<p epub:type=\"a b\">",
    "<span epub:type=\"c\" id=\"s\">",
    "<svg:rect xmlns:svg=\"u\"/>",
    "<EPUB:switch>",
    "<epub:Switch>",
    "<Template>",
    "</Template>",
    "<epub:switch/>",
    "< template>",
    "<template\n>",
    "</ template>",
    "</template/>",
    "<//template>",
    "</template a=\"</\">",
    "<x:template>",
    "</x:template>",
    "<template.x>",
    "<epub:switch:x>",
    "<epub:switch.x>",
    "<templates>",
    "<epub:case required-namespace=' HTTP://www.w3.org/1998/Math/MathML '>",
    "<EPUB:CASE>",
    "<epub:Default>",
    "<x:case>",
    "<case>",
    "</default>",
    "<EPUB:TRIGGER>",
    "<x:trigger>",
    "<trigger>",
    "</epub:trigger a='>'>",
    "</epub:case a=\"</\">",
    "</epub:default a='</'>",
    "<a:b:svg>",
    "<svg.x>",
    "<MATH>",
    "</Math>",
    "<math />",
    "</svg/>",
    "</svg x=\">",
    "<svgあ>",
    "<templateあ>",
    "</",
    "<>",
    "<//svg>",
    "<//epub:switch>",
    "<あ>",
    "あ<",
    "<é",
    "<head>",
    "</head>",
    "<SCRIPT x>",
    "<script/>",
    "<ruby>",
    "<rt>",
    "</ruby>",
    "<pre>",
    "\n",
    "<epub:switch id=\"s\"><epub:case required-namespace=\"http://www.w3.org/1998/Math/MathML\">",
    "<epub:switch><epub:default>",
    "</epub:default></epub:switch>",
    "</epub:case></epub:switch>",
];

fn fragment<'a>(rng: &mut Xorshift) -> &'a str {
    if rng.below(2) == 0 {
        FRAGMENTS[rng.below(FRAGMENTS.len())]
    } else {
        EXTRA[rng.below(EXTRA.len())]
    }
}

pub(super) fn input(rng: &mut Xorshift) -> String {
    let count = 1 + rng.below(24);
    let body: String = (0..count).map(|_| fragment(rng)).collect();
    match rng.below(4) {
        0 => body,
        _ => format!("<html><head><title>t</title></head><body>{body}</body></html>"),
    }
}

fn tree_text(tree: &ElemTree) -> String {
    let mut out = format!(
        "roots {:?} kids {:?} flags {} {} {}\n",
        tree.roots, tree.kids, tree.need_prev, tree.need_next, tree.has_tree
    );
    for n in &tree.nodes {
        out.push_str(&format!(
            "{:?} {:?} {} {} {} {} {} {} {} {} {} {} {}\n",
            n.tag,
            n.attr_data,
            n.parent,
            n.pos,
            n.kids_start,
            n.kids_len,
            n.sib_count,
            n.type_index,
            n.type_count,
            n.depth,
            n.desc_len,
            n.fol_len,
            n.is_empty
        ));
    }
    out
}

fn parsed_text(p: &ParsedChapter) -> String {
    let mut anchors: Vec<_> = p.anchors.iter().collect();
    anchors.sort();
    format!(
        "blocks {:#?}\nelems {:#?}\nplain {:?}\nanchors {anchors:?}\nsemantics {:?}",
        p.blocks, p.elems, p.plain_text, p.semantics
    )
}

fn option_sets() -> Vec<ParseChapterOpts> {
    let prev_only = SelectorRelations {
        prev_siblings: true,
        ..SelectorRelations::default()
    };
    let next_only = SelectorRelations {
        next_siblings: true,
        ..SelectorRelations::default()
    };
    let opts = |relations, build_plain_text, build_semantics, build_blocks| ParseChapterOpts {
        relations,
        build_plain_text,
        build_semantics,
        build_blocks,
    };
    vec![
        // 本文だけ、アンカーだけ。
        opts(None, true, false, false),
        opts(None, false, false, false),
        // `parse_chapter` と、関係なしの読み。
        opts(Some(SelectorRelations::all()), true, true, true),
        opts(Some(SelectorRelations::default()), true, true, true),
        // 組版用の読み。
        opts(Some(SelectorRelations::all()), false, false, true),
        opts(Some(prev_only), false, false, true),
        opts(Some(next_only), false, false, true),
    ]
}

/// 今の読みと前の読みが同じであることを確かめる。
pub(super) fn assert_same(xhtml: &str, context: &str) {
    let old_clean = old_strip_inert_markup(&old_strip_html_comments(xhtml), 0);
    let new_clean = prepare(xhtml);
    assert_eq!(&*new_clean, &old_clean, "{context}: {xhtml:?}");
    for rel in [SelectorRelations::all(), SelectorRelations::default()] {
        let old = old_element_tree(&old_clean, rel, &mut Interner::default());
        let new = element_tree(
            &new_clean,
            rel,
            &mut Interner::default(),
            &Default::default(),
        );
        assert_eq!(tree_text(&new), tree_text(&old), "{context}: {xhtml:?}");
    }
    for (i, opts) in option_sets().into_iter().enumerate() {
        let old = old_parse_chapter_inner(xhtml, "OEBPS/c.xhtml", opts);
        let new = parse_chapter_inner(xhtml, "OEBPS/c.xhtml", opts);
        assert_eq!(
            parsed_text(&new),
            parsed_text(&old),
            "{context} opts {i}: {xhtml:?}"
        );
    }
}

fn env_number(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

#[test]
fn the_new_read_matches_the_frozen_read_on_random_fragments() {
    let cases = env_number("HTML_DIFF_CASES", 3000);
    let mut rng = Xorshift(env_number("HTML_DIFF_SEED", 0x2545_F491_4F6C_DD1D));
    for case in 0..cases {
        let xhtml = input(&mut rng);
        assert_same(&xhtml, &format!("case {case}"));
    }
}

#[test]
fn the_new_read_matches_the_frozen_read_on_the_listed_chapters() {
    for (name, _, html) in crate::html_structure_tests::items() {
        assert_same(&html, &name);
    }
}

/// 深さの上限（256）の境で、対応する閉じタグを探す所の結果が同じであること。
#[test]
fn matching_close_tags_stops_at_the_same_depth() {
    for name in ["template", "epub:switch", "epub:trigger", "svg", "math"] {
        for depth in [1, 2, 254, 255, 256, 257, 258] {
            let open = format!("<{name}>").repeat(depth);
            let close = format!("</{name}>").repeat(depth);
            for closes in [depth, depth - 1, 1, 0] {
                let close = &close[..closes * (name.len() + 3)];
                let xhtml = format!("<body><p>a{open}b{close}c<i>d</i></p></body>");
                assert_same(&xhtml, &format!("{name} {depth} {closes}"));
                // 閉じたあとに、同じ名前がもう 1 度開く形。
                let again = format!("<body>{open}x{close}<{name}>y</{name}>z</body>");
                assert_same(&again, &format!("{name} again {depth} {closes}"));
            }
        }
    }
    // `epub:switch` の入れ子（枝の中の読み直しは 8 段まで）。
    for depth in [1, 7, 8, 9, 10, 12] {
        let open = "<epub:switch><epub:default>".repeat(depth);
        let close = "</epub:default></epub:switch>".repeat(depth);
        let xhtml = format!("<body>{open}<template>t</template><p>a</p>{close}</body>");
        assert_same(&xhtml, &format!("nested switch {depth}"));
    }
}

/// 作った章。欠片の並びでは出にくい、名前の合わないタグからの引きと、入れ子の切れ目。
#[test]
fn the_new_read_matches_the_frozen_read_on_crafted_chapters() {
    let mut list: Vec<String> = [
        "<p>a<EPUB:SWITCH><epub:default>X</epub:default></EPUB:SWITCH>switch</p>",
        "<p>a<x:template>X<template>Y</template>Z</x:template>w</p>",
        "<x:template>a<template></template>b<x:template>c<template></x:template></template>d",
        "<template><x:template></template>a<template>b</template>c",
        "<template><template></template><x:template></template></x:template>a<template></template>b",
        "<epub:switch><epub:case/><epub:case required-namespace=\"http://www.w3.org/2000/svg\">S\
         </epub:case><epub:default>D</epub:default></epub:switch>",
        "<epub:switch><epub:default>D<epub:switch><epub:default>E</epub:switch>F\
         </epub:default></epub:switch>G",
        "<epub:switch><epub:default>D<template>t</epub:default></epub:switch>G</template>H",
        "<epub:switch><epub:default>D<epub:trigger>t</epub:default></epub:switch>G</epub:trigger>H",
        "<epub:switch><epub:default>あ</epub:default a=\"</\"></epub:switch a=\"</\">い",
        "<p>a<svg><math><svg></math></svg>b</svg>c</p>",
        "<math><svg></math>x</svg>y<svg>z</svg>",
        "<head><svg></head><p>a</p></svg>b<svg>c</svg>d",
        "<script><svg></script><p>a</p></svg>b<svg>c</svg>d",
        "<svg><!--</svg>-->a</svg>b",
        "<a title=\"x><template>y</template>\">z</a>",
        "<svg a='>'>x</svg>y",
        "</svg><svg>a</svg>b</svg><svg>c",
        "<template />a</template><template >b</template >c",
        "<p>a<!--x-->b<!--y-->c</p><template>t</template>d<!--z-->",
        "<<!---->br>x<temp<!---->late>y</template>z",
        // 対応の無い閉じタグが続いた後ろ。
        "a</template></template><x:template></template>b<template>c</template>d",
        // 枝より前に開いた `template` が枝の中で閉じる形。閉じタグを表に残さない組の中から引く。
        "<epub:switch><template><epub:default><x:template></template>a<template>b</template>c\
         </epub:default></epub:switch>d",
        "&am<!---->p;<epub:swi<!---->tch><epub:default>q</epub:default></epub:switch>",
    ]
    .map(String::from)
    .to_vec();
    // 深さの上限の前後。
    for name in ["template", "epub:switch", "epub:trigger", "svg", "m:math"] {
        for depth in [255usize, 256, 257, 258] {
            let open = format!("<{name}>").repeat(depth);
            let close = format!("</{name}>").repeat(depth);
            let inner_open = format!("<{name}>").repeat(depth - 1);
            let inner_close = format!("</{name}>").repeat(depth - 1);
            list.push(format!(
                "<{name}>{inner_open}x{inner_close}{inner_open}y{inner_close}</{name}>z"
            ));
            list.push(format!("<{name}><{name}>{open}b{close}c"));
            list.push(format!("<{name}>{open}b{close}</{name}>c{close}"));
            list.push(format!(
                "</{name}>{open}b{close}</{name}></{name}><{name}>q</{name}>"
            ));
            list.push(format!(
                "<x:template>{open}<x:template>{close}<x:template>b"
            ));
        }
    }
    for (i, xhtml) in list.iter().enumerate() {
        assert_same(xhtml, &format!("crafted {i}"));
    }
}

/// `epub:template` という要素は EPUB に無い。今の読みは、ほかの接頭辞の付いた `template` と同じに扱い、
/// 中身を残す。前の読みは、`epub:switch` と同じに枝を選んで、ほかを除いた。
#[test]
fn the_one_allowed_difference_is_epub_template() {
    for (xhtml, old, new, old_plain, new_plain) in [
        (
            "<p><epub:template>abc</epub:template>z</p>",
            "<p>z</p>",
            "<p><epub:template>abc</epub:template>z</p>",
            "z",
            "abcz",
        ),
        (
            "<p><epub:template>a<epub:default>X</epub:default></epub:template>z</p>",
            "<p>Xz</p>",
            "<p><epub:template>a<epub:default>X</epub:default></epub:template>z</p>",
            "Xz",
            "aXz",
        ),
    ] {
        assert_eq!(
            old_strip_inert_markup(&old_strip_html_comments(xhtml), 0),
            old
        );
        assert_eq!(prepare(xhtml), new);
        let opts = option_sets()[2];
        let before = old_parse_chapter_inner(xhtml, "OEBPS/c.xhtml", opts);
        let after = parse_chapter_inner(xhtml, "OEBPS/c.xhtml", opts);
        assert_eq!(before.plain_text, old_plain);
        assert_eq!(after.plain_text, new_plain);
    }
}

/// 除く所の無い章は、下ごしらえで写しを作らない。
#[test]
fn chapters_with_nothing_to_remove_are_borrowed() {
    for xhtml in [
        "<html><body><p>本文</p></body></html>",
        // 名前の文字はあるが、除く要素は無い。
        "<p class=\"template switch trigger\">template</p></epub:switch>",
        // `<!--` はあるが、コメントではない。
        "<p title=\"<!--\">a</p><script>if (a<!--b) {}</script><![CDATA[<!-- c -->]]>",
    ] {
        match prepare(xhtml) {
            std::borrow::Cow::Borrowed(s) => assert_eq!(s, xhtml),
            std::borrow::Cow::Owned(s) => panic!("{xhtml:?} was copied into {s:?}"),
        }
    }
    // 末尾だけを除くときも、先頭の部分を借りる。
    assert!(matches!(
        prepare("<p>a</p><!-- c -->"),
        std::borrow::Cow::Borrowed("<p>a</p>")
    ));
}
