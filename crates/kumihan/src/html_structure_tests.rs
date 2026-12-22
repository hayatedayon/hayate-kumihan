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
    ElemSummary, ElemTable, Inline, InlineContext,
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

fn escaped(s: &str) -> String {
    s.chars().flat_map(char::escape_debug).collect()
}

/// 関係の一覧に入る要素 1 つの、全部の欄と親の鎖。
fn summary_line(s: &ElemSummary) -> String {
    let mut parents = Vec::new();
    let mut up = s.parent.as_deref();
    while let Some(p) = up {
        parents.push(format!("{}#{}", p.tag, p.depth));
        up = p.parent.as_deref();
    }
    format!(
        "{}|{:?}|{:?}|{}|{:?}|{:?}|{:?}|{}/{}|{}/{}|{}|{}|{}",
        s.tag,
        s.namespace,
        s.attr_namespaces,
        s.depth,
        s.class,
        s.id,
        s.attrs,
        s.sibling_index,
        s.sibling_count,
        s.type_index,
        s.type_count,
        s.is_empty,
        s.prev_siblings.len(),
        parents.join("<"),
    )
}

thread_local! {
    /// 一覧の Arc の位置と長さ → 中身の hash。同じ章の要素は一覧を共有するので、1 回だけ数える。
    /// 章を読み直すたびに、`block_lines` が空にする（Arc の位置が使い回されるため）。
    static LIST_HASHES: std::cell::RefCell<std::collections::HashMap<Vec<(usize, usize)>, u64>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// 関係の一覧の中身（どの要素が、どの順で入るか）と、属性の値の hash。
/// 一覧を木から計算し直したときの取り違えが、長さが同じでも表に出るようにする。
fn detail_hash(e: &ElemRef) -> u64 {
    let lists = [
        ("prev", &e.prev_siblings),
        ("next", &e.next_siblings),
        ("children", &e.children),
        ("descendants", &e.descendants),
        ("following", &e.following),
    ];
    let key: Vec<(usize, usize)> = lists
        .iter()
        .map(|(_, l)| (l.as_ptr() as usize, l.len()))
        .collect();
    let lists_hash = LIST_HASHES.with(|cache| {
        if let Some(&h) = cache.borrow().get(&key) {
            return h;
        }
        let mut text = String::new();
        for (name, list) in lists {
            text.push_str(name);
            text.push('\n');
            for summary in list.iter() {
                text.push_str(&summary_line(summary));
                text.push('\n');
            }
        }
        let h = fnv(&text);
        cache.borrow_mut().insert(key, h);
        h
    });
    fnv(&format!(
        "{:?}|{:?}|{lists_hash}",
        e.attrs, e.attr_namespaces
    ))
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
        e.namespace.as_deref().map_or("", |_| "N"),
        e.colspan,
        e.rowspan,
        e.style.as_deref().map_or("-", |s| s),
        e.href.as_deref().map_or("-", |s| s),
        e.epub_type.as_deref().map_or("-", |s| s),
        e.attrs.len(),
        e.attr_namespaces.len(),
        e.prev_siblings.len(),
        e.next_siblings.len(),
        e.children.len(),
        e.descendants.len() * 1000 + e.following.len(),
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
        } => format!(
            "T@{char_offset} {:?} {}",
            escaped(text),
            ctx_summary(elems, ctx)
        ),
        Inline::Ruby {
            base,
            rt,
            ctx,
            char_offset,
        } => format!(
            "R@{char_offset} {:?}/{:?} {}",
            escaped(base),
            escaped(rt),
            ctx_summary(elems, ctx)
        ),
        Inline::Image {
            src,
            alt,
            ctx,
            char_offset,
        } => format!(
            "I@{char_offset} {src:?} {:?} {}",
            escaped(alt),
            ctx_summary(elems, ctx)
        ),
        Inline::Math {
            markup,
            text,
            ctx,
            char_offset,
        } => format!(
            "M@{char_offset} {} {:?} {}",
            fnv(markup),
            escaped(text),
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
        Inline::Break { char_offset } => format!("BR@{char_offset}"),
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
type Item = (String, &'static str, String);

fn items() -> Vec<Item> {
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
    out.push_str(&format!("anchors\t{anchors:?}\n"));
    let semantics: Vec<String> = parsed
        .semantics
        .iter()
        .map(|s| format!("{:?}/{}/{:?}/{}", s.types, s.tag, s.id, s.char_offset.get()))
        .collect();
    out.push_str(&format!("semantics\t{semantics:?}\n"));
    for line in block_lines(&parsed.blocks, &parsed.elems) {
        out.push_str(&line);
        out.push('\n');
    }
    let mut layouts = vec![("layout-no-relations", SelectorRelations::default())];
    if with_all_relations {
        layouts.push(("layout-all", SelectorRelations::all()));
    }
    for (name, relations) in layouts {
        let (blocks, elems, anchors) = parse_blocks_for_layout(html, "OEBPS/c.xhtml", relations);
        let lines = block_lines(&blocks, &elems);
        let mut anchors: Vec<_> = anchors.iter().collect();
        anchors.sort();
        out.push_str(&format!(
            "{name}\tblocks={} hash={:016x} anchors={anchors:?}\n",
            blocks.len(),
            fnv(&lines.join("\n"))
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

fn large_dump() -> String {
    let mut out = String::from(
        "# 大きい章の読み（関係なし）。ブロックの数・経路の長さの合計・本文とアンカーの hash・末尾の要素の hash だけを置く。\n",
    );
    out.push_str("# `path-budget-exceeded` は、深い入れ子の下に段落を並べた章。祖先の経路は写さないので、どの段落も、根までの全部の祖先（`html`・`body`・100 個の `div`・段落）を持つ。\n");
    for (name, html) in large_chapters() {
        let parsed = parse_chapter_without_relations(&html, "OEBPS/c.xhtml");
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
        out.push_str(&format!(
            "\n## {name}\nblocks={} path_total={path_total} plain={} anchors={} anchors_hash={:016x} tails_hash={:016x} inline_tails_hash={:016x}\n",
            parsed.blocks.len(),
            fnv(&parsed.plain_text),
            parsed.anchors.len(),
            fnv(&format!("{anchors:?}")),
            fnv(&tails.join("\n")),
            fnv(&inline_tails.join("\n")),
        ));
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
