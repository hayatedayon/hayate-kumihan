//! 字句解析と木に替える前の読み（下ごしらえ・要素の木・本文の読み）を、そのまま凍結した写し。
//! 新旧の差分テスト（`diff_tests.rs`）だけが使う。直さず、読みの出力を初めて意図して変える変更で消す。
//!
//! 写したのは読みの流れだけで、`tag_qname`・`tag_attr`・`decode_entities`・`ElemTable` などは今の
//! ものを呼ぶ。それらの変更は新旧の両方に入るので、差分テストでは分からない。
//!
//! 消すときは、`tree.rs` の `ElemTree`・`TreeNode` の欄と `descendants_into`・`following_into` の
//! `pub(super)` を外す。

use std::collections::HashMap;
use std::sync::Arc;

use super::*;
use crate::book::*;
use crate::location::CharOffset;

/// Drop HTML comments so that a `>` inside one cannot end a
/// "tag" early and leak the rest of the comment into the text.
/// Text inside `script` / `style` and CDATA sections is left as
/// it is, because `<!--` there is not a comment start for the
/// scanners that skip them.
pub(crate) fn old_strip_html_comments(xhtml: &str) -> std::borrow::Cow<'_, str> {
    if !xhtml.contains("<!--") {
        return std::borrow::Cow::Borrowed(xhtml);
    }
    let mut out = String::with_capacity(xhtml.len());
    let mut rest = xhtml;
    while let Some(lt) = rest.find('<') {
        out.push_str(&rest[..lt]);
        let tail = &rest[lt..];
        if let Some(len) = html_comment_len(tail) {
            rest = &tail[len..];
            continue;
        }
        if tail.starts_with("<![CDATA[") {
            let end = tail.find("]]>").map_or(tail.len(), |e| e + 3);
            out.push_str(&tail[..end]);
            rest = &tail[end..];
            continue;
        }
        let starts_tag = tail[1..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?'));
        if !starts_tag {
            out.push('<');
            rest = &tail[1..];
            continue;
        }
        let Some(gt) = tag_end(tail) else {
            out.push_str(tail);
            return std::borrow::Cow::Owned(out);
        };
        out.push_str(&tail[..=gt]);
        rest = &tail[gt + 1..];
        let tag = &tail[1..gt];
        let raw = ["script", "style"].into_iter().find(|name| {
            !tag.ends_with('/')
                && tag.len() >= name.len()
                && tag.as_bytes()[..name.len()].eq_ignore_ascii_case(name.as_bytes())
                && tag[name.len()..]
                    .chars()
                    .next()
                    .is_none_or(|c| c.is_ascii_whitespace())
        });
        if let Some(name) = raw {
            let end = find_ascii_ci(rest, &format!("</{name}")).unwrap_or(rest.len());
            out.push_str(&rest[..end]);
            rest = &rest[end..];
        }
    }
    out.push_str(rest);
    std::borrow::Cow::Owned(out)
}

/// Span (start, end) of the element whose opening tag is at
/// `tail[0]`, counting nested elements with the same qualified
/// name. `None` when unbalanced or deeper than the cap.
pub(crate) fn old_qname_element_span(tail: &str, qname: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut pos = 0usize;
    while let Some(lt) = tail[pos..].find('<') {
        let lt = pos + lt;
        let gt = lt + tag_end(&tail[lt..])?;
        let tag = &tail[lt + 1..gt];
        let closing = tag.starts_with('/');
        let self_closing = tag.trim_end().ends_with('/');
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
            .collect::<String>()
            .to_ascii_lowercase();
        if name == qname {
            if closing {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(gt + 1);
                }
            } else if !self_closing {
                depth += 1;
                if depth > MAX_ELEMENT_DEPTH {
                    return None;
                }
            }
        }
        pos = gt + 1;
    }
    None
}

/// Inner content of the element spanning `markup` (opening tag
/// through its matching close tag).
pub(crate) fn old_element_inner(markup: &str) -> &str {
    let Some(gt) = tag_end(markup) else {
        return "";
    };
    let inner = &markup[gt + 1..];
    match inner.rfind("</") {
        Some(pos) => &inner[..pos],
        None => inner,
    }
}

/// Choose the branch of an `epub:switch`: the first
/// `epub:case` whose `required-namespace` this core supports,
/// else the `epub:default` content, else nothing. Returns the
/// chosen inner markup (the case/default wrapper is dropped).
pub(crate) fn old_switch_branch(markup: &str) -> String {
    let inner = old_element_inner(markup);
    let mut default: Option<String> = None;
    let mut rest = inner;
    while let Some(lt) = rest.find('<') {
        let tail = &rest[lt..];
        let Some(gt) = tag_end(tail) else { break };
        let tag = &tail[1..gt];
        let (prefix, local) = tag_qname(tag);
        let is_epub = prefix.as_deref() == Some("epub");
        if is_epub && (local == "case" || local == "default") && !tag.starts_with('/') {
            let qname = format!("epub:{local}");
            let Some(span) = old_qname_element_span(tail, &qname) else {
                break;
            };
            let branch = &tail[..span];
            if local == "default" {
                if default.is_none() {
                    default = Some(old_element_inner(branch).to_string());
                }
            } else {
                let required = tag_attr(tag, "required-namespace")
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if SUPPORTED_SWITCH_NS.contains(&required.trim()) {
                    return old_element_inner(branch).to_string();
                }
            }
            rest = &tail[span..];
        } else {
            rest = &tail[gt + 1..];
        }
    }
    default.unwrap_or_default()
}

/// Remove inert / conditional markup before parsing, so the
/// metadata pre-scan and the main parser see the same tree:
/// `epub:switch` is replaced by its chosen branch,
/// `epub:trigger` (deprecated media control; playback is out
/// of scope) and `<template>` contents are dropped. Nested
/// switches inside a chosen branch are resolved recursively.
pub(crate) fn old_strip_inert_markup(xhtml: &str, depth: usize) -> String {
    if depth > 8
        || (!xhtml.contains("switch") && !xhtml.contains("template") && !xhtml.contains("trigger"))
    {
        return xhtml.to_string();
    }
    let mut out = String::with_capacity(xhtml.len());
    let mut rest = xhtml;
    while let Some(lt) = rest.find('<') {
        out.push_str(&rest[..lt]);
        let tail = &rest[lt..];
        let Some(gt) = tag_end(tail) else {
            out.push_str(tail);
            return out;
        };
        let tag = &tail[1..gt];
        let (prefix, local) = tag_qname(tag);
        let closing = tag.starts_with('/');
        let self_closing = tag.trim_end().ends_with('/');
        let epub = prefix.as_deref() == Some("epub");
        if !closing && !self_closing && ((epub && local == "switch") || local == "template") {
            let qname = if epub {
                format!("epub:{local}")
            } else {
                local.clone()
            };
            if let Some(span) = old_qname_element_span(tail, &qname) {
                if epub {
                    let branch = old_switch_branch(&tail[..span]);
                    out.push_str(&old_strip_inert_markup(&branch, depth + 1));
                }
                // <template> content is inert: dropped whole.
                rest = &tail[span..];
                continue;
            }
        }
        if epub && local == "trigger" {
            if !closing && !self_closing {
                if let Some(span) = old_qname_element_span(tail, "epub:trigger") {
                    rest = &tail[span..];
                    continue;
                }
            }
            rest = &tail[gt + 1..];
            continue;
        }
        out.push_str(&tail[..=gt]);
        rest = &tail[gt + 1..];
    }
    out.push_str(rest);
    out
}

/// Byte index just past the closing tag matching the element
/// that starts at `tail[0]` (`<name ...>`), counting nested
/// elements of the same name. Nested `<svg>` (a badge inside a
/// figure) and `<math>` inside annotation-xml used to end the
/// capture at the inner close tag, truncating the markup and
/// leaking the remainder into the body text. Depth is capped;
/// unbalanced markup returns None.
pub(crate) fn old_element_end(tail: &str, name: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut pos = 0usize;
    while let Some(lt) = tail[pos..].find('<') {
        let lt = pos + lt;
        let gt = tail[lt..].find('>')? + lt;
        let tag = &tail[lt + 1..gt];
        let closing = tag.starts_with('/');
        let self_closing = tag.ends_with('/');
        if tag_local_name(tag) == name {
            if closing {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(gt + 1);
                }
            } else if !self_closing {
                depth += 1;
                if depth > MAX_ELEMENT_DEPTH {
                    return None;
                }
            }
        }
        pos = gt + 1;
    }
    None
}

/// Pre-scan the chapter building just enough tree structure to
/// answer structural pseudo-classes, sibling combinators and
/// `:has()`. The tree has one node per opening tag, in
/// the same order `parse_chapter` encounters opening elements
/// (skip-tag contents and math/svg interiors excluded, matching
/// the main parser). The sibling / child / descendant lists are not built per element:
/// they are looked up as ranges of the parent's child list, with the same caps as before
/// (64 for previous / next siblings and children, 128 for descendants and following,
/// 256 pending when walking descendants), so selector matching cannot turn quadratic.
pub(crate) fn old_element_tree(
    xhtml: &str,
    rel: crate::css::SelectorRelations,
    interner: &mut Interner,
) -> Arc<ElemTree> {
    const MAX_META_NODES: usize = 200_000;
    let mut nodes: Vec<TreeNode> = Vec::new();
    let mut has_text: Vec<bool> = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    // Namespace declaration frames parallel to `stack`, plus
    // the declarations on the (skipped) <html> element.
    let mut ns_frames: Vec<Vec<(String, String)>> = Vec::new();
    let mut root_decls: Vec<(String, String)> = Vec::new();
    let mut skip_depth = 0usize;
    let mut rest = xhtml;
    while let Some(lt) = rest.find('<') {
        let (text, tail) = rest.split_at(lt);
        if skip_depth == 0 && !text.is_empty() {
            if let Some(&top) = stack.last() {
                has_text[top] = true;
            }
        }
        let Some(gt) = tail.find('>') else { break };
        let tag = &tail[1..gt];
        rest = &tail[gt + 1..];
        let closing = tag.starts_with('/');
        let self_closing = tag.ends_with('/');
        let (prefix, name) = tag_qname(tag);
        if name.is_empty() {
            continue;
        }
        if name == "html" {
            if !closing {
                root_decls = xmlns_decls(&parse_attrs(tag));
            }
            continue;
        }
        if SKIP_TAGS.contains(&name.as_str()) {
            if closing {
                skip_depth = skip_depth.saturating_sub(1);
            } else if !self_closing {
                skip_depth += 1;
            }
            continue;
        }
        if skip_depth > 0 {
            continue;
        }
        if closing {
            if let Some(pos) = stack.iter().rposition(|&i| nodes[i].tag == name) {
                stack.truncate(pos);
                ns_frames.truncate(pos);
            }
            continue;
        }
        if nodes.len() >= MAX_META_NODES {
            break;
        }
        let idx = nodes.len();
        let parent = stack.last().copied();
        let attrs = parse_attrs(tag);
        let decls = xmlns_decls(&attrs);
        let resolve_ns = |pre: &str| -> Option<String> {
            match pre {
                "xml" => return Some("http://www.w3.org/XML/1998/namespace".to_string()),
                "xmlns" => return Some("http://www.w3.org/2000/xmlns/".to_string()),
                _ => {}
            }
            decls
                .iter()
                .rev()
                .chain(ns_frames.iter().rev().flatten())
                .chain(root_decls.iter().rev())
                .find(|(p, _)| p == pre)
                .map(|(_, uri)| uri.clone())
                .filter(|uri| !uri.is_empty())
        };
        let namespace = resolve_ns(prefix.as_deref().unwrap_or(""));
        let attr_namespaces: Vec<(String, String)> = attrs
            .iter()
            .filter_map(|(k, _)| {
                let (pre, _) = k.split_once(':')?;
                if pre == "xmlns" {
                    return None;
                }
                resolve_ns(pre).map(|uri| (k.clone(), uri))
            })
            .take(32)
            .collect();
        let attr_data = if namespace.is_none() && attr_namespaces.is_empty() && attrs.is_empty() {
            None
        } else {
            Some(Arc::new(AttrData {
                namespace,
                attr_namespaces,
                attrs: attrs
                    .iter()
                    .map(|(k, v)| (interner.tag(k), interner.tag(v)))
                    .collect(),
            }))
        };
        nodes.push(TreeNode {
            tag: interner.tag(&name),
            attr_data,
            parent: parent.map_or(NO_NODE, |p| p as u32),
            pos: 0,
            kids_start: 0,
            kids_len: 0,
            sib_count: 0,
            type_index: 0,
            type_count: 0,
            depth: stack.len() as u32,
            desc_len: 0,
            fol_len: 0,
            is_empty: false,
        });
        has_text.push(false);
        // Math/SVG interiors are consumed whole by the main parser.
        if (name == "math" || name == "svg") && !self_closing {
            if let Some(end) = old_element_end(tail, &name) {
                // Interior text counts as content for :empty.
                has_text[idx] = end > gt + 2;
                rest = &tail[end..];
                continue;
            }
        }
        const VOID_TAGS: &[&str] = &[
            "br", "img", "image", "hr", "meta", "link", "input", "source", "col", "wbr", "track",
            "area", "base",
        ];
        if !VOID_TAGS.contains(&name.as_str()) && !self_closing && stack.len() < MAX_ELEMENT_DEPTH {
            stack.push(idx);
            ns_frames.push(decls);
        }
    }

    // 親ごとの子の並びを、1 本の配列に連続して置く（要素ごとに `Vec` を持たない）。
    let n = nodes.len();
    let mut kids_len = vec![0u32; n];
    let mut roots_len = 0u32;
    for node in &nodes {
        match node.parent {
            NO_NODE => roots_len += 1,
            p => kids_len[p as usize] += 1,
        }
    }
    let mut offset = 0u32;
    for (node, &len) in nodes.iter_mut().zip(&kids_len) {
        node.kids_start = offset;
        node.kids_len = len;
        offset += len;
    }
    let roots = (offset, roots_len);
    let mut kids = vec![0u32; (offset + roots_len) as usize];
    let mut filled = vec![0u32; n];
    let mut roots_filled = 0u32;
    for i in 0..n {
        let (start, slot) = match nodes[i].parent {
            NO_NODE => (roots.0, &mut roots_filled),
            p => (nodes[p as usize].kids_start, &mut filled[p as usize]),
        };
        kids[(start + *slot) as usize] = i as u32;
        nodes[i].pos = *slot;
        *slot += 1;
    }
    // 兄弟の位置と、同じタグの中の位置は、並びごとに 1 度だけ数える（兄弟が何万個あっても 2 乗にしない）。
    let mut lists: Vec<(u32, u32)> = vec![roots];
    lists.extend(
        nodes
            .iter()
            .filter(|n| n.kids_len > 0)
            .map(|n| (n.kids_start, n.kids_len)),
    );
    for (start, len) in lists {
        let list = &kids[start as usize..(start + len) as usize];
        let mut type_counts: HashMap<Tag, u32> = HashMap::new();
        for &i in list {
            let c = type_counts
                .entry(nodes[i as usize].tag.clone())
                .or_insert(0);
            *c += 1;
            nodes[i as usize].type_index = *c;
        }
        for &i in list {
            let count = type_counts[&nodes[i as usize].tag];
            nodes[i as usize].type_count = count;
            nodes[i as usize].sib_count = len;
        }
    }
    for (node, &text) in nodes.iter_mut().zip(&has_text) {
        node.is_empty = node.kids_len == 0 && !text;
    }
    // スタイルシートが兄弟・子孫関係を参照しないときは、関係を引かない。
    let need_prev = rel.prev_siblings || rel.has_tree;
    let need_next = rel.next_siblings || rel.has_tree;
    let mut tree = ElemTree {
        nodes,
        kids,
        roots,
        need_prev,
        need_next,
        has_tree: rel.has_tree,
    };
    if tree.has_tree {
        let mut scratch: Vec<u32> = Vec::new();
        for i in 0..n {
            scratch.clear();
            tree.descendants_into(i as u32, &mut scratch);
            let desc = scratch.len() as u8;
            scratch.clear();
            tree.following_into(i as u32, &mut scratch);
            tree.nodes[i].desc_len = desc;
            tree.nodes[i].fol_len = scratch.len() as u8;
        }
    }
    Arc::new(tree)
}

/// 開いている要素。`id` は表の行（軽い読みでは使わない）、`tag` は閉じタグの突き合わせに使う。
struct Open {
    id: ElemId,
    tag: String,
}

/// 表に行を足す。表が上限（`ElemTable::MAX_ROWS`）に届いていたら足さず、親の行をそのまま使う。
/// そのあとの要素は、親の要素の行を持つ（親のスタイルで組まれる）。`<html>` の作り直しの予算が
/// 小さいので、ふつうの章や、タグを並べただけの章（1 タグにつき行は高々 2 つ）では届かない。
fn add_row(elems: &mut ElemTable, elem: ElemRef, parent: ElemId) -> ElemId {
    if elems.is_full() {
        parent
    } else {
        elems.push(elem, Some(parent))
    }
}

pub(crate) fn old_parse_chapter_inner(
    xhtml: &str,
    chapter_href: &str,
    opts: ParseChapterOpts,
) -> ParsedChapter {
    #[cfg(test)]
    fault::check("content");
    // epub:switch branch selection, epub:trigger and
    // <template> removal happen before both passes so their
    // element sequences stay aligned.
    let uncommented = old_strip_html_comments(xhtml);
    let cleaned = old_strip_inert_markup(&uncommented, 0);
    let xhtml = cleaned.as_str();
    let mut blocks: Vec<Block> = Vec::new();
    // <picture><source srcset> candidate for the next <img>.
    let mut picture_source: Option<String> = None;
    let mut cur_tag = "body".to_string();
    let mut cur_class: Option<String> = None;
    // 経路の要素は章の表（`elems`）の行で持つ。`html` と `body` はいつも先頭の 2 行。
    // 軽い読み（ブロックを作らない設定）は、行を作らず、開いている要素のタグだけを覚える。
    let mut elems = ElemTable::default();
    let (html_row, body_row) = if opts.build_blocks {
        let html = elems.push(ElemRef::new("html"), None);
        let body = elems.push(ElemRef::new("body"), Some(html));
        (html, body)
    } else {
        (ElemId::default(), ElemId::default())
    };
    let mut cur_elem: ElemId = body_row;
    let mut current: Vec<Inline> = Vec::new();
    let mut skip_depth = 0usize;
    // Open `<ruby>` elements, innermost last: (base, rt, in_rt, ctx at
    // <ruby>). The converter for Aozora Bunko emits nested `<ruby>` when
    // readings follow one another, so this is a stack.
    let mut ruby: Vec<(String, String, bool, InlineContext)> = Vec::new();
    let mut rp_depth = 0usize;
    // Open elements, from the root element (`html`) down. `html` and `body` are always the first
    // two: a document that does not write them gets plain ones, so a rule for the root element
    // (`html`, `:root`) has an element to match and `rem` has a root to follow.
    // 鎖の親は 1 つ下の要素の行で、ブロックと行内の文脈は、その時の末尾の行の番号だけを持つ（経路を写さない）。
    let mut stack: Vec<Open> = vec![
        Open {
            id: html_row,
            tag: "html".to_string(),
        },
        Open {
            id: body_row,
            tag: "body".to_string(),
        },
    ];
    // `<html>` が今の根と違う値を持つたびに、開いている要素の行を作り直す。その作り直しの予算
    // （行の数と、写す文字列のバイト数。根の行も数える）。使い切ったら、以後の `<html>` は無視する。
    let mut html_rebuild_rows_left = HTML_REBUILD_MAX_ROWS;
    let mut html_rebuild_heap_left = HTML_REBUILD_MAX_HEAP_BYTES;
    // Anchors as (block index, inline index) at encounter time; resolved
    // to char offsets after offsets are assigned.
    let mut anchor_marks: Vec<(String, usize, usize)> = Vec::new();
    // (types, tag, id, block index, inline index)
    type SemanticMark = (Vec<String>, String, Option<String>, usize, usize);
    let mut semantic_marks: Vec<SemanticMark> = Vec::new();
    // Blocks that hold only an `<hr>` mark, in order.
    let mut rule_blocks: Vec<usize> = Vec::new();

    let flush = |blocks: &mut Vec<Block>,
                 tag: &str,
                 class: &Option<String>,
                 elem: ElemId,
                 current: &mut Vec<Inline>| {
        if !current.is_empty() {
            blocks.push(Block {
                tag: if opts.build_blocks {
                    tag.to_string()
                } else {
                    String::new()
                },
                class: if opts.build_blocks {
                    class.clone()
                } else {
                    None
                },
                elem: if opts.build_blocks {
                    elem
                } else {
                    ElemId::default()
                },
                inlines: std::mem::take(current),
            });
        }
    };

    let context = |elems: &ElemTable, stack: &[Open], chapter_href: &str| -> InlineContext {
        if !opts.build_blocks {
            return InlineContext::default();
        }
        let link = stack.iter().rev().find_map(|open| {
            if open.tag == "a" {
                elems
                    .get(open.id)
                    .href()
                    .map(|href| resolve_link(chapter_href, href))
                    .filter(|href| !href.is_empty())
            } else {
                None
            }
        });
        InlineContext {
            elem: stack.last().map_or(ElemId::default(), |o| o.id),
            link,
        }
    };

    let mut interner = Interner::default();
    // 1 つ目の読みが作る木。要素の行は、この木の要素の番号を持ち、関係の一覧を木から引く。
    let tree: Option<Arc<ElemTree>> = opts
        .relations
        .map(|rel| old_element_tree(xhtml, rel, &mut interner));
    let tree_elem = |seq: Option<usize>| -> ElemRef {
        match (&tree, seq) {
            (Some(t), Some(s)) => t.elem(s),
            _ => ElemRef::default(),
        }
    };
    let mut elem_seq = 0usize;
    // The tag just read opens `pre` / `textarea` / `listing`: a browser
    // drops one newline that comes right after it.
    let mut after_pre_start = false;
    let mut rest = xhtml;
    let mut node_count = 0usize;
    while let Some(lt) = rest.find('<') {
        node_count += 1;
        if node_count > MAX_CHAPTER_NODES {
            break;
        }
        let (text, tail) = rest.split_at(lt);
        let after_pre = std::mem::take(&mut after_pre_start);
        if skip_depth == 0 && rp_depth == 0 {
            let mut text = decode_entities(text);
            if after_pre {
                text = without_leading_newline(text);
            }
            if !text.is_empty() {
                if let Some((base, rt, in_rt, _)) = ruby.last_mut() {
                    if *in_rt {
                        rt.push_str(&text);
                    } else {
                        base.push_str(&text);
                    }
                } else {
                    current.push(Inline::Text {
                        text,
                        ctx: context(&elems, &stack, chapter_href),
                        char_offset: 0,
                    });
                }
            }
        }
        let Some(gt) = tail.find('>') else { break };
        let tag = &tail[1..gt];
        rest = &tail[gt + 1..];

        let closing = tag.starts_with('/');
        let self_closing = tag.ends_with('/');
        let name = tag_local_name(tag);
        if name.is_empty() {
            continue;
        }
        if name == "html" {
            // The root element keeps its place at the bottom of the stack; only its attributes
            // (`class`, `id`, `style`) are read, for the rules that match it.
            if !closing && opts.build_blocks && html_rebuild_rows_left > 0 {
                let mut root = ElemRef::new("html");
                root.set_own(
                    interner.opt(tag_attr(tag, "class")),
                    tag_attr(tag, "id").map(Tag::from),
                    OwnData {
                        style: tag_attr(tag, "style"),
                        epub_type: tag_attr(tag, "epub:type"),
                        href: None,
                    },
                    1,
                    1,
                );
                let language = root_language_attrs(tag);
                if !language.is_empty() {
                    root.set_attrs(language);
                }
                // 根の値が今の根と同じなら何もしない（同じ `<html>` を繰り返しても行は増えない）。
                // 比べるのは `ElemRef` の `PartialEq` で、レイアウトが読む欄（関係の一覧を含む）の全部。
                if elems.get(stack[0].id) != &root {
                    // 新しい根の行を作り、開いている要素の行を新しい根の下に作り直す。作り直しは
                    // 「全部写すか、何もしないか」のどちらか。始める前に、行（根の行を含む）と文字列の
                    // 両方が予算と表の上限に収まるかを見る。収まらないとき、予算は使い切ったことにして、
                    // 以後の `<html>` は無視する（根の行も足さない）。
                    let rows = stack.len();
                    let heap = root.heap_bytes()
                        + stack
                            .iter()
                            .skip(1)
                            .map(|o| elems.get(o.id).heap_bytes())
                            .sum::<usize>();
                    if rows <= html_rebuild_rows_left
                        && heap <= html_rebuild_heap_left
                        && elems.len() + rows <= ElemTable::max_rows()
                    {
                        html_rebuild_rows_left -= rows;
                        html_rebuild_heap_left -= heap;
                        let mut parent = elems.push(root, None);
                        stack[0].id = parent;
                        for open in stack.iter_mut().skip(1) {
                            let copy = elems.get(open.id).clone();
                            parent = add_row(&mut elems, copy, parent);
                            open.id = parent;
                        }
                    } else {
                        html_rebuild_rows_left = 0;
                    }
                }
            }
            continue;
        }
        if SKIP_TAGS.contains(&name.as_str()) {
            if closing {
                skip_depth = skip_depth.saturating_sub(1);
            } else if !self_closing {
                skip_depth += 1;
            }
            continue;
        }
        if skip_depth > 0 {
            continue;
        }
        after_pre_start = !closing && !self_closing && starts_preformatted(name.as_str());
        let cur_seq = if closing {
            None
        } else {
            let s = elem_seq;
            elem_seq += 1;
            Some(s)
        };
        if opts.build_semantics && !closing && semantic_marks.len() < MAX_ANCHORS {
            if let Some(epub_type) = tag_attr(tag, "epub:type") {
                let types: Vec<String> = epub_type
                    .split_whitespace()
                    .take(16)
                    .map(|t| t.to_string())
                    .collect();
                if !types.is_empty() {
                    let (block_idx, inline_idx) = if BLOCK_TAGS.contains(&name.as_str()) {
                        (blocks.len() + usize::from(!current.is_empty()), 0)
                    } else {
                        (blocks.len(), current.len())
                    };
                    semantic_marks.push((
                        types,
                        name.clone(),
                        tag_attr(tag, "id"),
                        block_idx,
                        inline_idx,
                    ));
                }
            }
        }
        if !closing && anchor_marks.len() < MAX_ANCHORS {
            if let Some(id) = tag_attr(tag, "id") {
                if BLOCK_TAGS.contains(&name.as_str()) {
                    // The id is on the block being opened; the pending
                    // inlines still belong to the previous block, which
                    // flushes first when non-empty.
                    let block_idx = blocks.len() + usize::from(!current.is_empty());
                    anchor_marks.push((id, block_idx, 0));
                } else {
                    anchor_marks.push((id, blocks.len(), current.len()));
                }
            }
        }

        // MathML: keep the markup for typesetting, with the
        // flattened text approximation as the plain-text form.
        // Author-supplied alttext stays plain text.
        if name == "math" && !closing && !self_closing {
            if let Some(end) = old_element_end(tail, "math") {
                let markup = &tail[..end];
                rest = &tail[end..];
                let text = mathml_to_text(markup);
                if !text.is_empty() {
                    let ctx = context(&elems, &stack, chapter_href);
                    if tag_attr(tag, "alttext").is_some_and(|a| !a.trim().is_empty()) {
                        current.push(Inline::Text {
                            text,
                            ctx,
                            char_offset: 0,
                        });
                    } else if markup.len() <= 256 * 1024 {
                        current.push(Inline::Math {
                            markup: markup.to_string(),
                            text,
                            ctx,
                            char_offset: 0,
                        });
                    } else {
                        current.push(Inline::Text {
                            text,
                            ctx,
                            char_offset: 0,
                        });
                    }
                }
                continue;
            }
        }

        // Inline SVG: capture the raw markup as one inline and
        // skip its children (their text is SVG text, not body text).
        if name == "svg" && !closing && !self_closing {
            if let Some(end) = old_element_end(tail, "svg") {
                if end > 8 * 1024 * 1024 {
                    // Oversized inline SVG: skip it entirely
                    // (decode_svg enforces the same cap).
                    rest = &tail[end..];
                    continue;
                }
                let markup = if opts.build_blocks {
                    tail[..end].to_string()
                } else {
                    String::new()
                };
                rest = &tail[end..];
                let mut ctx = context(&elems, &stack, chapter_href);
                if opts.build_blocks {
                    let mut svg = tree_elem(cur_seq);
                    svg.tag = interner.tag("svg");
                    svg.set_own(
                        interner.opt(tag_attr(tag, "class")),
                        tag_attr(tag, "id").map(Tag::from),
                        OwnData {
                            style: tag_attr(tag, "style"),
                            epub_type: tag_attr(tag, "epub:type"),
                            href: None,
                        },
                        1,
                        1,
                    );
                    ctx.elem = add_row(&mut elems, svg, ctx.elem);
                }
                current.push(Inline::Svg {
                    markup,
                    ctx,
                    char_offset: 0,
                });
                continue;
            }
        }

        let mut elem = if opts.build_blocks {
            let mut e = tree_elem(cur_seq);
            e.tag = interner.tag(&name);
            e.set_own(
                interner.opt(tag_attr(tag, "class")),
                tag_attr(tag, "id").map(Tag::from),
                OwnData {
                    style: tag_attr(tag, "style"),
                    epub_type: tag_attr(tag, "epub:type"),
                    href: if name == "a" {
                        tag_attr(tag, "href").map(|h| decode_entities(&h))
                    } else {
                        None
                    },
                },
                span_attr(tag, "colspan"),
                span_attr(tag, "rowspan"),
            );
            e
        } else {
            ElemRef {
                tag: interner.tag(&name),
                ..ElemRef::default()
            }
        };
        const VOID_TAGS: &[&str] = &[
            "br", "img", "image", "hr", "meta", "link", "input", "source", "col", "wbr", "track",
            "area", "base",
        ];
        let is_void = VOID_TAGS.contains(&name.as_str()) || self_closing;

        // 閉じタグが指す、開いていた要素の行（`td`・`th` の閉じタグだけが使う）。
        let popped = if closing && opts.build_blocks {
            stack.iter().rev().find(|o| o.tag == name).map(|o| o.id)
        } else {
            None
        };
        // 行内の文脈に、いまの鎖の末尾の次の要素として足す行（`q`・`video`・`img` など）が要るタグ。
        // 開いた要素は、積む行のほかに、同じ中身のもう 1 行を鎖の末尾に足す。
        let adds_row = matches!(
            name.as_str(),
            "img" | "image" | "hr" | "wbr" | "q" | "video" | "input"
        ) || (closing && matches!(name.as_str(), "td" | "th"));
        if closing {
            // Pop up to and including the matching open element.
            if let Some(pos) = stack.iter().rposition(|o| o.tag == name) {
                // `html` and `body` stay: text after `</body>` still has a root and a body.
                stack.truncate(pos.max(2));
            }
        } else if name == "body" && stack.len() >= 2 && stack[1].tag == "body" {
            // `<body>` fills the place kept for it (it does not open a second one).
            stack.truncate(2);
            if opts.build_blocks {
                let row = if adds_row {
                    elem.clone()
                } else {
                    std::mem::take(&mut elem)
                };
                stack[1].id = add_row(&mut elems, row, stack[0].id);
            }
        } else if !is_void && stack.len() < MAX_ELEMENT_DEPTH {
            let id = if opts.build_blocks {
                let row = if adds_row {
                    elem.clone()
                } else {
                    std::mem::take(&mut elem)
                };
                add_row(&mut elems, row, stack.last().map_or(html_row, |o| o.id))
            } else {
                ElemId::default()
            };
            stack.push(Open {
                id,
                tag: name.clone(),
            });
        }

        match name.as_str() {
            "ruby" => {
                if closing {
                    if let Some((base, rt, _, ctx)) = ruby.pop() {
                        if rt.is_empty() {
                            current.push(Inline::Text {
                                text: base,
                                ctx,
                                char_offset: 0,
                            });
                        } else {
                            current.push(Inline::Ruby {
                                base,
                                rt,
                                ctx,
                                char_offset: 0,
                            });
                        }
                    }
                } else if ruby.len() < MAX_ELEMENT_DEPTH {
                    // A ruby opened inside another one: the text the outer
                    // one collected so far stays in front of it, as plain
                    // text, so the reading order is kept and the outer
                    // reading only covers the text after the inner ruby.
                    if let Some((base, _, false, ctx)) = ruby.last_mut() {
                        if !base.is_empty() {
                            current.push(Inline::Text {
                                text: std::mem::take(base),
                                ctx: ctx.clone(),
                                char_offset: 0,
                            });
                        }
                    }
                    ruby.push((
                        String::new(),
                        String::new(),
                        false,
                        context(&elems, &stack, chapter_href),
                    ));
                }
            }
            "rt" => {
                if let Some((_, _, in_rt, _)) = ruby.last_mut() {
                    *in_rt = !closing;
                }
            }
            "rp" | "rtc" => {
                // rp: fallback parentheses. rtc: a second ruby
                // annotation (e.g. romaji) — the core renders
                // one reading, and the extra annotation must
                // not pollute the base text / plain text.
                if closing {
                    rp_depth = rp_depth.saturating_sub(1);
                } else {
                    rp_depth += 1;
                }
            }
            "picture" => {
                if closing {
                    picture_source = None;
                }
            }
            "source" => {
                // <picture><source srcset type>: pick the first
                // source whose type this core can decode and
                // which carries no media condition (the img
                // fallback covers conditional sources).
                if !closing && picture_source.is_none() && stack.iter().any(|o| o.tag == "picture")
                {
                    let media_ok = tag_attr(tag, "media").is_none();
                    let type_ok = tag_attr(tag, "type").is_none_or(|t| {
                        matches!(
                            t.trim().to_ascii_lowercase().as_str(),
                            "image/png"
                                | "image/jpeg"
                                | "image/gif"
                                | "image/webp"
                                | "image/svg+xml"
                                | "image/avif"
                                | "image/bmp"
                        )
                    });
                    if media_ok && type_ok {
                        picture_source = tag_attr(tag, "srcset")
                            .and_then(|set| srcset_pick(&set))
                            .or_else(|| tag_attr(tag, "src"));
                    }
                }
            }
            "img" | "image" => {
                if !closing {
                    if let Some(src) = picture_source
                        .take()
                        .or_else(|| tag_attr(tag, "srcset").and_then(|set| srcset_pick(&set)))
                        .or_else(|| tag_attr(tag, "src"))
                        .or_else(|| tag_attr(tag, "xlink:href"))
                        .or_else(|| tag_attr(tag, "href"))
                    {
                        let mut ctx = context(&elems, &stack, chapter_href);
                        if opts.build_blocks {
                            ctx.elem = add_row(&mut elems, elem.clone(), ctx.elem);
                        }
                        current.push(Inline::Image {
                            src: if opts.build_blocks {
                                resolve(chapter_href, &src)
                            } else {
                                String::new()
                            },
                            alt: if opts.build_blocks {
                                tag_attr(tag, "alt").unwrap_or_default()
                            } else {
                                String::new()
                            },
                            ctx,
                            char_offset: 0,
                        });
                    }
                }
            }
            "br" => current.push(Inline::Break { char_offset: 0 }),
            "hr" => {
                // Thematic break. The inline is an empty text that marks the
                // place: the layout draws the rule from the element's style,
                // and it adds no character (not even a block separator) to
                // the chapter text, so offsets are the same with or without
                // it. Between blocks the mark gets a block of its own, so the
                // rule takes the element's margins; inside running text it
                // stays in the block, so the text around it is not split.
                let alone = current.iter().all(is_blank_text);
                if alone {
                    flush(&mut blocks, &cur_tag, &cur_class, cur_elem, &mut current);
                }
                let mut ctx = context(&elems, &stack, chapter_href);
                if opts.build_blocks {
                    ctx.elem = add_row(&mut elems, elem.clone(), ctx.elem);
                }
                let rule_elem = ctx.elem;
                current.push(Inline::Text {
                    text: String::new(),
                    ctx,
                    char_offset: 0,
                });
                if alone {
                    // The element's own `id` points at its block, not at the
                    // blank text before it.
                    if let (Some(id), Some(mark)) = (tag_attr(tag, "id"), anchor_marks.last_mut()) {
                        if mark.0 == id {
                            *mark = (id, blocks.len(), 0);
                        }
                    }
                    rule_blocks.push(blocks.len());
                    flush(
                        &mut blocks,
                        "hr",
                        &tag_attr(tag, "class"),
                        rule_elem,
                        &mut current,
                    );
                }
            }
            "wbr" => {
                // Break opportunity: zero-width space, which the
                // line breaker may split at without painting.
                let mut ctx = context(&elems, &stack, chapter_href);
                if opts.build_blocks {
                    ctx.elem = add_row(&mut elems, elem.clone(), ctx.elem);
                }
                current.push(Inline::Text {
                    text: "\u{200b}".to_string(),
                    ctx,
                    char_offset: 0,
                });
            }
            "q" => {
                // Inline quotation: paint the quote marks the
                // element implies (CSS `quotes` customisation is
                // approximated with Japanese corner brackets in
                // vertical text via vert glyphs, curly otherwise
                // is not distinguished here).
                let mut ctx = context(&elems, &stack, chapter_href);
                if opts.build_blocks {
                    ctx.elem = add_row(&mut elems, elem.clone(), ctx.elem);
                }
                current.push(Inline::Text {
                    text: if closing { "」" } else { "「" }.to_string(),
                    ctx,
                    char_offset: 0,
                });
            }
            "video" if !closing => {
                // No playback in this core; the poster frame is
                // the readable stand-in, fallback text follows
                // as normal inlines.
                if let Some(poster) = tag_attr(tag, "poster") {
                    let mut ctx = context(&elems, &stack, chapter_href);
                    if opts.build_blocks {
                        ctx.elem = add_row(&mut elems, elem.clone(), ctx.elem);
                    }
                    current.push(Inline::Image {
                        src: if opts.build_blocks {
                            resolve(chapter_href, &poster)
                        } else {
                            String::new()
                        },
                        alt: if opts.build_blocks {
                            tag_attr(tag, "aria-label").unwrap_or_default()
                        } else {
                            String::new()
                        },
                        ctx,
                        char_offset: 0,
                    });
                }
            }
            "input" if !closing => {
                // Form controls are not interactive here; show
                // the value/placeholder so the text is not lost.
                // Hidden inputs carry no reader-visible text.
                let hidden =
                    tag_attr(tag, "type").is_some_and(|t| t.eq_ignore_ascii_case("hidden"));
                if !hidden {
                    if let Some(value) =
                        tag_attr(tag, "value").or_else(|| tag_attr(tag, "placeholder"))
                    {
                        if !value.is_empty() {
                            let mut ctx = context(&elems, &stack, chapter_href);
                            if opts.build_blocks {
                                ctx.elem = add_row(&mut elems, elem.clone(), ctx.elem);
                            }
                            current.push(Inline::Text {
                                text: value,
                                ctx,
                                char_offset: 0,
                            });
                        }
                    }
                }
            }
            // Table cells: separate with a full-width space so cell
            // text does not run together (rows are blocks).
            "td" | "th" if closing => {
                // Cell context must include the cell element itself
                // for its border/background; the stack has already
                // popped it, so append it back.
                let mut ctx = context(&elems, &stack, chapter_href);
                if opts.build_blocks {
                    // The closing tag carries no attributes; use the
                    // opening element so colspan/rowspan survive. 開いていた行は、閉じたあとの
                    // 鎖の末尾の子なので、そのまま鎖の末尾にできる。
                    ctx.elem = match popped {
                        Some(open) => open,
                        None => add_row(&mut elems, elem.clone(), ctx.elem),
                    };
                }
                current.push(Inline::CellEnd {
                    ctx,
                    char_offset: 0,
                });
            }
            _ if BLOCK_TAGS.contains(&name.as_str()) => {
                flush(&mut blocks, &cur_tag, &cur_class, cur_elem, &mut current);
                if opts.build_blocks {
                    if closing {
                        cur_tag = "body".to_string();
                        cur_class = None;
                        cur_elem = stack.last().map_or(html_row, |o| o.id);
                    } else {
                        cur_tag = name.clone();
                        cur_class = tag_attr(tag, "class");
                        cur_elem = stack.last().map_or(html_row, |o| o.id);
                    }
                }
            }
            _ => {}
        }
    }
    flush(&mut blocks, &cur_tag, &cur_class, cur_elem, &mut current);

    // Assign char offsets and build plain text. Blocks without
    // countable content (whitespace-only) neither emit a separator nor
    // advance the offset; they are dropped afterwards.
    let has_content = |b: &Block| {
        !is_blank_line_block(&b.inlines)
            && b.inlines.iter().any(|i| match i {
                Inline::Text { text, .. } => !is_collapsible_blank(text),
                Inline::Ruby { .. }
                | Inline::Break { .. }
                | Inline::Image { .. }
                | Inline::Math { .. }
                | Inline::Svg { .. }
                | Inline::CellEnd { .. } => true,
            })
    };
    let mut plain_text = String::new();
    let mut pos = 0usize;
    let mut first = true;
    // pos_at[block][inline] = char offset; extra slot for end-of-block.
    let mut pos_at: Vec<Vec<usize>> = Vec::with_capacity(blocks.len());
    for block in &mut blocks {
        let mut positions = Vec::with_capacity(block.inlines.len() + 1);
        if has_content(block) {
            if !first {
                if opts.build_plain_text {
                    plain_text.push('\n');
                }
                pos += 1;
            }
            first = false;
            for inline in &mut block.inlines {
                positions.push(pos);
                match inline {
                    Inline::Text {
                        text, char_offset, ..
                    } => {
                        *char_offset = pos;
                        if opts.build_plain_text {
                            plain_text.push_str(&plain_text_of(text));
                        }
                        pos += plain_char_count(text);
                    }
                    Inline::Ruby {
                        base, char_offset, ..
                    } => {
                        *char_offset = pos;
                        if opts.build_plain_text {
                            plain_text.push_str(&plain_text_of(base));
                        }
                        pos += plain_char_count(base);
                    }
                    Inline::Math {
                        text, char_offset, ..
                    } => {
                        *char_offset = pos;
                        if opts.build_plain_text {
                            plain_text.push_str(&plain_text_of(text));
                        }
                        pos += plain_char_count(text);
                    }
                    Inline::Image { char_offset, .. } | Inline::Svg { char_offset, .. } => {
                        *char_offset = pos
                    }
                    Inline::Break { char_offset } => {
                        *char_offset = pos;
                        if opts.build_plain_text {
                            plain_text.push('\n');
                        }
                        pos += 1;
                    }
                    Inline::CellEnd { char_offset, .. } => {
                        *char_offset = pos;
                        if opts.build_plain_text {
                            plain_text.push('\u{3000}');
                        }
                        pos += 1;
                    }
                }
            }
        } else {
            for inline in &mut block.inlines {
                positions.push(pos);
                match inline {
                    Inline::Text { char_offset, .. }
                    | Inline::Ruby { char_offset, .. }
                    | Inline::Image { char_offset, .. }
                    | Inline::Math { char_offset, .. }
                    | Inline::Svg { char_offset, .. }
                    | Inline::Break { char_offset }
                    | Inline::CellEnd { char_offset, .. } => *char_offset = pos,
                }
            }
        }
        positions.push(pos);
        pos_at.push(positions);
    }

    // A rule between blocks has no character of its own: a position on it
    // is where the text after it starts, as for the rule's own place on the
    // page. (With nothing after it, it stays at the end.)
    {
        let mut pending = rule_blocks.iter().rev().peekable();
        let mut next_start: Option<usize> = None;
        for idx in (0..blocks.len()).rev() {
            if has_content(&blocks[idx]) {
                next_start = pos_at[idx].first().copied();
            } else if pending.peek().is_some_and(|&&b| b == idx)
                || is_blank_line_block(&blocks[idx].inlines)
            {
                if pending.peek().is_some_and(|&&b| b == idx) {
                    pending.next();
                }
                if let Some(start) = next_start {
                    pos_at[idx].iter_mut().for_each(|p| *p = start);
                    for inline in &mut blocks[idx].inlines {
                        if let Inline::Text { char_offset, .. } = inline {
                            *char_offset = start;
                        }
                    }
                }
            }
        }
    }

    let mut anchors = HashMap::new();
    for (id, block_idx, inline_idx) in anchor_marks {
        let offset = pos_at
            .get(block_idx)
            .and_then(|positions| {
                positions
                    .get(inline_idx)
                    .copied()
                    .or_else(|| positions.last().copied())
            })
            .unwrap_or(pos);
        anchors.entry(id).or_insert(offset);
    }

    let semantics = if opts.build_semantics {
        semantic_marks
            .into_iter()
            .map(|(types, tag, id, block_idx, inline_idx)| {
                let char_offset = pos_at
                    .get(block_idx)
                    .and_then(|positions| {
                        positions
                            .get(inline_idx)
                            .copied()
                            .or_else(|| positions.last().copied())
                    })
                    .unwrap_or(pos);
                // A mark on a container element can land on the
                // block separator before its first content; step
                // over it so the offset points at the content.
                let char_offset = if plain_text.chars().nth(char_offset) == Some('\n') {
                    char_offset + 1
                } else {
                    char_offset
                };
                SemanticEntry {
                    types,
                    tag,
                    id,
                    char_offset: CharOffset::new(char_offset),
                }
            })
            .collect()
    } else {
        Vec::new()
    };

    if opts.build_blocks {
        blocks.retain(|b| {
            has_content(b)
                || is_blank_line_block(&b.inlines)
                || b.inlines.iter().any(|i| is_rule_mark(&elems, i))
        });
    } else {
        blocks.clear();
    }
    ParsedChapter {
        blocks,
        elems,
        plain_text,
        anchors,
        semantics,
    }
}
