//! 章の HTML の読みの出力（ブロック・行内・文字位置・祖先の経路・アンカー）を、合成の章ごとに
//! 文字に起こし、リポジトリの中の基準のファイル（`tests/html-structure/structure.txt`）と比べる。
//! 読みの作りを変えても、この出力が 1 行も変わらないことを確かめるためのもの。
//!
//! 意図して変えたときは、`UPDATE_HTML_STRUCTURE=1 cargo test -p hayate-kumihan --lib
//! html_structure` で書き直し、差が変えた所だけかを確かめる。
//! 祖先の経路は長いことがあるので、長さ・全体の hash・末尾の 2 要素だけを書く。

use std::path::PathBuf;

use crate::css::SelectorRelations;
use crate::html::{
    parse_blocks_for_layout, parse_chapter, parse_chapter_without_relations, ElemId, ElemRef,
    ElemTable, Inline, InlineContext,
};

#[allow(dead_code)]
mod shared {
    include!("../tests/html-cases/cases.rs");
}
use shared::{cases, raw_cases};

fn fnv(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// 表に書く文字列の逃がし方。Rust の版で変わる `Debug` の書き方は使わず、ここで決める。
/// `\\`・`"`・改行・復帰・タブと、制御文字・書式文字・行や段落の区切り・私用領域・非文字は `\u{16 進}` で書く。
/// そのほかの文字は、そのまま書く。
fn escaped(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control()
                || matches!(c as u32,
                    0xA0 | 0xAD | 0x61C | 0x1680 | 0x180E | 0x2000..=0x200F | 0x2028..=0x202F
                    | 0x205F | 0x3000
                    | 0x2060..=0x206F | 0xFEFF | 0xFFF9..=0xFFFB
                    | 0xE000..=0xF8FF | 0xFDD0..=0xFDEF | 0xF0000..=0x10FFFF)
                || (c as u32 & 0xFFFE) == 0xFFFE =>
            {
                out.push_str(&format!("\\u{{{:x}}}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

/// 引用符で囲んだ、逃がした文字列。
pub(crate) fn quoted(s: &str) -> String {
    format!("\"{}\"", escaped(s))
}

/// `Some` なら `Some(..)`、なければ `None`。
pub(crate) fn opt_quoted(s: Option<&str>) -> String {
    s.map_or_else(|| "None".to_string(), |s| format!("Some({})", quoted(s)))
}

/// hash に通す値の、欄ごとの決まったバイト。文字列は長さ（8 バイト、リトルエンディアン）を前に付ける。
#[derive(Default)]
struct Bytes(Vec<u8>);

impl Bytes {
    fn num(&mut self, n: u64) -> &mut Self {
        self.0.extend_from_slice(&n.to_le_bytes());
        self
    }
    fn text(&mut self, s: &str) -> &mut Self {
        self.num(s.len() as u64);
        self.0.extend_from_slice(s.as_bytes());
        self
    }
    fn hash(&self) -> u64 {
        self.0.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        })
    }
}

/// アンカーの表（名前の順）の、書き方と hash 用のバイト。
fn anchors_text(anchors: &[(&String, &usize)]) -> String {
    let items: Vec<String> = anchors
        .iter()
        .map(|(k, v)| format!("({}, {v})", quoted(k)))
        .collect();
    format!("[{}]", items.join(", "))
}

fn anchors_hash(anchors: &[(&String, &usize)]) -> u64 {
    let mut b = Bytes::default();
    b.num(anchors.len() as u64);
    for (k, v) in anchors {
        b.text(k).num(**v as u64);
    }
    b.hash()
}

/// 一覧を引く元（木の位置・要素の番号・窓の先頭）。
type ListSource = (usize, u32, u32);

thread_local! {
    /// 一覧を引く元 → 中身の hash。同じ章の要素は同じ木を共有するので、
    /// 1 回だけ数える。章を読み直すたびに、`block_lines` が空にする（木の位置が使い回されるため）。
    static LIST_HASHES: std::cell::RefCell<std::collections::HashMap<Option<ListSource>, u64>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// 関係の一覧の中身（どの要素が、どの順で入るか）と、属性の値の hash。
/// 一覧を木から計算し直したときの取り違えが、長さが同じでも表に出るようにする。
fn detail_hash(e: &ElemRef) -> u64 {
    let lists = e.relation_lists();
    let key = lists.as_ref().map(|(k, _, _)| *k);
    let lists_hash = LIST_HASHES.with(|cache| {
        if let Some(&h) = cache.borrow().get(&key) {
            return h;
        }
        let mut text = String::new();
        let names = ["prev", "next", "children", "descendants", "following"];
        for (i, name) in names.iter().enumerate() {
            text.push_str(name);
            text.push('\n');
            if let Some((_, tree, lists)) = &lists {
                for &n in &lists[i] {
                    text.push_str(&tree.summary_line(n));
                    text.push('\n');
                }
            }
        }
        let h = fnv(&text);
        cache.borrow_mut().insert(key, h);
        h
    });
    let mut b = Bytes::default();
    b.num(e.attrs().len() as u64);
    for (name, value) in e.attrs() {
        b.text(name).text(value);
    }
    match e.namespace() {
        Some(ns) => b.num(1).text(ns),
        None => b.num(0),
    };
    b.num(e.attr_namespaces().len() as u64);
    for (prefix, uri) in e.attr_namespaces() {
        b.text(prefix).text(uri);
    }
    b.num(lists_hash).hash()
}

/// 要素 1 つの、組版と CSS の照合が読む欄。
fn describe(e: &ElemRef) -> String {
    format!(
        "{}{}{}#{}:{}/{}:{}/{}{}{}:{}x{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:d{:016x}",
        e.tag,
        e.class
            .as_deref()
            .map_or(String::new(), |c| format!(".{c}")),
        e.id.as_deref().map_or(String::new(), |c| format!("@{c}")),
        e.depth,
        e.sibling_index,
        e.sibling_count,
        e.type_index,
        e.type_count,
        if e.is_empty { "E" } else { "" },
        e.namespace().map_or("", |_| "N"),
        e.colspan,
        e.rowspan,
        e.style().map_or("-", |s| s),
        e.href().map_or("-", |s| s),
        e.epub_type().map_or("-", |s| s),
        e.attrs().len(),
        e.attr_namespaces().len(),
        e.relation_lens()[0],
        e.relation_lens()[1],
        e.relation_lens()[2],
        e.relation_lens()[3] * 1000 + e.relation_lens()[4],
        detail_hash(e),
    )
}

fn path_summary(elems: &ElemTable, leaf: ElemId) -> String {
    let path = elems.chain(leaf).refs();
    let all: Vec<String> = path.iter().map(|e| describe(e)).collect();
    let tail: Vec<&str> = all.iter().rev().take(2).rev().map(String::as_str).collect();
    format!(
        "len={} hash={:016x} tail=[{}]",
        path.len(),
        fnv(&all.join("|")),
        tail.join(" | ")
    )
}

fn ctx_summary(elems: &ElemTable, ctx: &InlineContext) -> String {
    format!(
        "link={} {}",
        ctx.link.as_deref().unwrap_or("-"),
        path_summary(elems, ctx.elem)
    )
}

fn inline_line(elems: &ElemTable, inline: &Inline) -> String {
    match inline {
        Inline::Text {
            text,
            ctx,
            char_offset,
            ..
        } => format!(
            "T@{char_offset} {} {}",
            quoted(text),
            ctx_summary(elems, ctx)
        ),
        Inline::Ruby {
            base,
            rt,
            ctx,
            char_offset,
            ..
        } => format!(
            "R@{char_offset} {}/{} {}",
            quoted(base),
            quoted(rt),
            ctx_summary(elems, ctx)
        ),
        Inline::Image {
            src,
            alt,
            ctx,
            char_offset,
            ..
        } => format!(
            "I@{char_offset} {} {} {}",
            quoted(src),
            quoted(alt),
            ctx_summary(elems, ctx)
        ),
        Inline::Math {
            markup,
            text,
            ctx,
            elem: _,
            char_offset,
            ..
        } => format!(
            "M@{char_offset} {} {} {}",
            fnv(markup),
            quoted(text),
            ctx_summary(elems, ctx)
        ),
        Inline::Svg {
            markup,
            ctx,
            char_offset,
        } => format!(
            "S@{char_offset} {} {}",
            fnv(markup),
            ctx_summary(elems, ctx)
        ),
        Inline::Break { char_offset, .. } => format!("BR@{char_offset}"),
        Inline::CellEnd { ctx, char_offset } => {
            format!("CE@{char_offset} {}", ctx_summary(elems, ctx))
        }
    }
}

fn block_lines(blocks: &[crate::html::Block], elems: &ElemTable) -> Vec<String> {
    LIST_HASHES.with(|cache| cache.borrow_mut().clear());
    let mut out = Vec::new();
    for (i, block) in blocks.iter().enumerate() {
        out.push(format!(
            "B{i} tag={} class={} {}",
            block.tag,
            block.class.as_deref().unwrap_or("-"),
            path_summary(elems, block.elem)
        ));
        out.extend(
            block
                .inlines
                .iter()
                .map(|inline| format!("  {}", inline_line(elems, inline))),
        );
    }
    out
}

/// 章の名前・今の値の注記・`html` と `body` を含む文書全体の XHTML。
pub(crate) type Item = (String, &'static str, String);

pub(crate) fn items() -> Vec<Item> {
    let mut out: Vec<Item> = cases()
        .into_iter()
        .map(|c| {
            let html = format!(
                "<html><head><title>t</title></head><body>{}</body></html>",
                c.body
            );
            (c.name.to_string(), c.note, html)
        })
        .collect();
    out.extend(
        raw_cases()
            .into_iter()
            .map(|c| (c.name.to_string(), c.note, c.xhtml)),
    );
    out
}

/// 章 1 つの、読みの出力の文字。
fn dump_chapter(html: &str, with_all_relations: bool) -> String {
    let mut out = String::new();
    let parsed = if with_all_relations {
        parse_chapter(html, "OEBPS/c.xhtml")
    } else {
        parse_chapter_without_relations(html, "OEBPS/c.xhtml")
    };
    out.push_str(&format!("plain\t{}\n", escaped(&parsed.plain_text)));
    let mut anchors: Vec<_> = parsed.anchors.iter().collect();
    anchors.sort();
    out.push_str(&format!("anchors\t{}\n", anchors_text(&anchors)));
    let semantics: Vec<String> = parsed
        .semantics
        .iter()
        .map(|s| {
            let types: Vec<String> = s.types.iter().map(|t| quoted(t)).collect();
            format!(
                "[{}]/{}/{}/{}",
                types.join(", "),
                s.tag,
                opt_quoted(s.id.as_deref()),
                s.char_offset.get()
            )
        })
        .collect();
    out.push_str(&format!(
        "semantics\t[{}]\n",
        semantics
            .iter()
            .map(|s| quoted(s))
            .collect::<Vec<_>>()
            .join(", ")
    ));
    for line in block_lines(&parsed.blocks, &parsed.elems) {
        out.push_str(&line);
        out.push('\n');
    }
    let mut layouts = vec![("layout-no-relations", SelectorRelations::default())];
    if with_all_relations {
        layouts.push(("layout-all", SelectorRelations::all()));
    }
    for (name, relations) in layouts {
        let (blocks, elems, anchors) =
            parse_blocks_for_layout(html, "OEBPS/c.xhtml", relations, false);
        let lines = block_lines(&blocks, &elems);
        let mut anchors: Vec<_> = anchors.iter().collect();
        anchors.sort();
        out.push_str(&format!(
            "{name}\tblocks={} hash={:016x} anchors={}\n",
            blocks.len(),
            fnv(&lines.join("\n")),
            anchors_text(&anchors)
        ));
    }
    out
}

fn dump(items: &[Item]) -> String {
    let mut out = String::from(
        "# 章ごとの、読みの出力。`parse_chapter` の全部と、組版用の読み（関係なし・全部の関係）の hash。\n",
    );
    out.push_str(
        "# 関係の一覧は、中身（どの要素が入るか、親の鎖）と属性の値を `d` の hash に入れてある。\n",
    );
    out.push_str("# `note` の行は、今の動きが不具合だと分かっている章の、今の値の説明。直したときは、その章の行が変わる。\n");
    for (name, note, html) in items {
        out.push_str(&format!("\n## {name}\n"));
        if !note.is_empty() {
            out.push_str(&format!("note\t{note}\n"));
        }
        // 深さの境の章は、全部の関係を作るのに時間がかかるので、関係なしの読みだけ並べる。
        out.push_str(&dump_chapter(html, !name.starts_with("depth-")));
    }
    out
}

fn baseline_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/html-structure/structure.txt")
}

#[test]
fn html_structure_of_the_synthetic_chapters_does_not_change() {
    let actual = dump(&items());
    let path = baseline_path();
    if std::env::var_os("UPDATE_HTML_STRUCTURE").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &actual).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path).expect("the baseline file exists");
    if actual != expected {
        let mut shown = false;
        for (n, (a, e)) in actual.lines().zip(expected.lines()).enumerate() {
            if a != e {
                eprintln!("line {}:\n  expected {e}\n  actual   {a}", n + 1);
                shown = true;
                break;
            }
        }
        if !shown {
            // `lines()` は CRLF と LF を同じに数えるので、差が改行だけのときは行の比べに出ない。
            eprintln!(
                "no line differs; the line endings differ (expected has CR: {})",
                expected.contains('\r')
            );
        }
        panic!(
            "the parse output differs from the baseline ({} lines vs {})",
            actual.lines().count(),
            expected.lines().count()
        );
    }
}

/// 大きい章。出力は長さと hash だけにする（表は `tests/html-structure/large.txt`）。
fn large_chapters() -> Vec<(&'static str, String)> {
    let shell = |body: String| format!("<html><body>{body}</body></html>");
    let mut out = Vec::new();
    // アンカーの上限（10,000）の境。
    out.push((
        "anchors-10001",
        shell(
            (0..10_001)
                .map(|i| format!("<p id=\"a{i}\">x</p>"))
                .collect(),
        ),
    ));
    // 要素の記録の上限（200,000）の境。`html`・`body`・`p` と合わせて、ちょうど 200,000 個と 200,001 個。
    for (name, spans) in [("elements-200000", 199_997), ("elements-200001", 199_998)] {
        out.push((
            name,
            shell(format!("<p>{}</p>", "<span>a</span>".repeat(spans))),
        ));
    }
    // 深さ 100 の入れ子に、段落を 21,000 個。祖先の経路を段落ごとに写していたころは、写す要素の数の上限（2^21）を超えた形。
    out.push((
        "path-budget-exceeded",
        shell(format!(
            "{}{}{}",
            "<div>".repeat(100),
            "<p>a</p>".repeat(21_000),
            "</div>".repeat(100)
        )),
    ));
    out
}

/// 章 1 つの読み（関係なし）の要約。ブロックの数・経路の長さの合計・本文とアンカーの hash・末尾の要素の hash。
fn summary(html: &str) -> String {
    let parsed = parse_chapter_without_relations(html, "OEBPS/c.xhtml");
    let path_total: usize = parsed
        .blocks
        .iter()
        .map(|b| parsed.elems.chain(b.elem).len())
        .sum();
    let tails: Vec<String> = parsed
        .blocks
        .iter()
        .map(|b| {
            let chain = parsed.elems.chain(b.elem);
            let refs = chain.refs();
            let tail: Vec<String> = refs.iter().rev().take(2).map(|e| describe(e)).collect();
            format!("{}:{}", chain.len(), tail.join(","))
        })
        .collect();
    // 行内の文脈の、末尾の要素。要素の記録の上限の境は、上限を超えた要素の欄に出る。
    let inline_tails: Vec<String> = parsed
        .blocks
        .iter()
        .flat_map(|b| b.inlines.iter())
        .filter_map(|i| match i {
            Inline::Text { ctx, .. } => Some(describe(parsed.elems.get(ctx.elem))),
            _ => None,
        })
        .collect();
    let mut anchors: Vec<_> = parsed.anchors.iter().collect();
    anchors.sort();
    format!(
        "blocks={} path_total={path_total} plain={} anchors={} anchors_hash={:016x} tails_hash={:016x} inline_tails_hash={:016x}",
        parsed.blocks.len(),
        fnv(&parsed.plain_text),
        parsed.anchors.len(),
        anchors_hash(&anchors),
        fnv(&tails.join("\n")),
        fnv(&inline_tails.join("\n")),
    )
}

fn large_dump() -> String {
    let mut out = String::from(
        "# 大きい章の読み（関係なし）。ブロックの数・経路の長さの合計・本文とアンカーの hash・末尾の要素の hash だけを置く。\n",
    );
    out.push_str("# `path-budget-exceeded` は、深い入れ子の下に段落を並べた章。祖先の経路は写さないので、どの段落も、根までの全部の祖先（`html`・`body`・100 個の `div`・段落）を持つ。\n");
    for (name, html) in large_chapters() {
        out.push_str(&format!("\n## {name}\n{}\n", summary(&html)));
    }
    out
}

/// 重いので `#[ignore]`。CI の `cargo test` では動かない。
/// 流すとき: `cargo test --release -p hayate-kumihan --lib large_chapters -- --ignored`
/// （書き直しは `UPDATE_HTML_STRUCTURE=1` を付ける。`path-budget-exceeded` は、確保が数百 MiB まで増える）。
#[test]
#[ignore = "heavy: allocates several hundred MiB"]
fn large_chapters_do_not_change() {
    let actual = large_dump();
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/html-structure/large.txt");
    if std::env::var_os("UPDATE_HTML_STRUCTURE").is_some() {
        std::fs::write(&path, &actual).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path).expect("the baseline file exists");
    assert_eq!(
        actual, expected,
        "the large chapters differ from the baseline"
    );
}

/// 名前の合わないタグからの引き、入れ子の切れ目、深さの上限の境を突く章。
fn edge_chapters() -> Vec<(String, String)> {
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
    let mut out: Vec<(String, String)> = list
        .into_iter()
        .enumerate()
        .map(|(i, xhtml)| (format!("crafted {i}"), xhtml))
        .collect();
    // 深さの上限（256）の境で、対応する閉じタグを探す所。
    for name in ["template", "epub:switch", "epub:trigger", "svg", "math"] {
        for depth in [1, 2, 254, 255, 256, 257, 258] {
            let open = format!("<{name}>").repeat(depth);
            let close = format!("</{name}>").repeat(depth);
            for closes in [depth, depth - 1, 1, 0] {
                let close = &close[..closes * (name.len() + 3)];
                out.push((
                    format!("{name} {depth} {closes}"),
                    format!("<body><p>a{open}b{close}c<i>d</i></p></body>"),
                ));
                // 閉じたあとに、同じ名前がもう 1 度開く形。
                out.push((
                    format!("{name} again {depth} {closes}"),
                    format!("<body>{open}x{close}<{name}>y</{name}>z</body>"),
                ));
            }
        }
    }
    // `epub:switch` の入れ子（枝の中の読み直しは 8 段まで）。
    for depth in [1, 7, 8, 9, 10, 12] {
        let open = "<epub:switch><epub:default>".repeat(depth);
        let close = "</epub:default></epub:switch>".repeat(depth);
        out.push((
            format!("nested switch {depth}"),
            format!("<body>{open}<template>t</template><p>a</p>{close}</body>"),
        ));
    }
    out
}

/// 閉じタグの対応の切れ目を突く章の読みが、控え（`tests/html-structure/edges.txt`）と同じであること。
/// 書き直しは `UPDATE_HTML_STRUCTURE=1` を付ける。
#[test]
fn edge_chapters_do_not_change() {
    let mut actual = String::from(
        "# 閉じタグの対応の切れ目を突く章の読み（関係なし）。欄は `large.txt` と同じで、1 章を 1 行に置く。\n",
    );
    for (name, html) in edge_chapters() {
        actual.push_str(&format!("{name}\t{}\n", summary(&html)));
    }
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/html-structure/edges.txt");
    if std::env::var_os("UPDATE_HTML_STRUCTURE").is_some() {
        std::fs::write(&path, &actual).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path).expect("the baseline file exists");
    let differs: Vec<&str> = actual
        .lines()
        .zip(expected.lines())
        .filter(|(a, e)| a != e)
        .map(|(a, _)| a)
        .collect();
    assert!(differs.is_empty(), "these chapters differ: {differs:#?}");
    assert_eq!(actual, expected, "the chapters differ from the baseline");
}

/// 組版の読みで、空の字の印を除いた行内の字・字の位置・段落の数・アンカー。
fn without_marks(html: &str, mark_empty: bool) -> (Vec<String>, Vec<(String, usize)>) {
    let (blocks, _, anchors) = parse_blocks_for_layout(
        html,
        "OEBPS/c.xhtml",
        SelectorRelations::default(),
        mark_empty,
    );
    let mut lines = vec![format!("blocks={}", blocks.len())];
    for inline in blocks.iter().flat_map(|b| &b.inlines) {
        lines.push(match inline {
            Inline::Text { text, .. } if text.is_empty() => continue,
            Inline::Text {
                text, char_offset, ..
            } => format!("T@{char_offset} {}", quoted(text)),
            Inline::Ruby {
                base,
                rt,
                char_offset,
                ..
            } => format!("R@{char_offset} {}/{}", quoted(base), quoted(rt)),
            Inline::Image { char_offset, .. } => format!("I@{char_offset}"),
            Inline::Math { char_offset, .. } => format!("M@{char_offset}"),
            Inline::Svg { char_offset, .. } => format!("S@{char_offset}"),
            Inline::Break { char_offset, .. } => format!("BR@{char_offset}"),
            Inline::CellEnd { char_offset, .. } => format!("CE@{char_offset}"),
        });
    }
    let mut anchors: Vec<_> = anchors.into_iter().collect();
    anchors.sort();
    (lines, anchors)
}

#[test]
fn marking_empty_elements_keeps_text_positions() {
    let extra = [
        "<p>a<ruby><span>b</span><rt><i>c</i></rt></ruby><span></span>d</p>",
        "<p><a id=\"p1\"/>a<span id=\"s\"></span></p><p><span></span><br/></p>",
        "<div><span><p>a</p></span>b</div>",
    ]
    .map(|body| format!("<html><body>{body}</body></html>"));
    let all = items().into_iter().map(|item| item.2).chain(extra);
    for html in all {
        assert_eq!(
            without_marks(&html, true),
            without_marks(&html, false),
            "{html}"
        );
    }
}

#[test]
fn marking_empty_elements_near_the_row_limit_keeps_the_text() {
    let body = "<a id=\"p\"/>a<span></span>".repeat(40);
    let html = format!("<html><body><p>{body}</p></body></html>");
    for rows in [4, 16, 64] {
        ElemTable::with_max_rows_for_test(rows, || {
            assert_eq!(without_marks(&html, true).0, without_marks(&html, false).0);
        });
    }
}
