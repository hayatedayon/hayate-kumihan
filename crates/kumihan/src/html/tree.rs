//! 章の要素の木と、そこから引く関係の一覧。

use std::cell::OnceCell;
use std::collections::HashMap;
use std::sync::Arc;

use super::*;

/// 要素の、まれな欄のうち、木の要素ごとに 1 つ持つもの（名前空間と属性）。木と行が共有する。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub(crate) struct AttrData {
    pub(super) namespace: Option<String>,
    pub(super) attr_namespaces: Vec<(String, String)>,
    /// 属性の名前と値。同じ名前（と短い値）は、章の中で 1 つの確保を共有する。
    pub(super) attrs: Box<[(Tag, Tag)]>,
    /// 要素の木の値の上限より長い、音声・映像の `src`。行の写しどうしで分け合う。
    pub(super) media_src: Option<Arc<str>>,
    /// 表の列の要素（`table` の子の `colgroup`・`col`、`colgroup` の子の `col`）。組みが読む。
    pub(super) columns: Vec<ElemRef>,
}

/// 要素の開きタグ自身から取る、まれな欄（`style`・`epub:type`・リンク先）。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub(crate) struct OwnData {
    /// `style` に `lh` の字がある。要素を作るときに調べる。
    pub(super) style_lh: bool,
    pub(super) style: Option<String>,
    pub(super) epub_type: Option<String>,
    pub(super) href: Option<String>,
}

/// 「関係なし」を表す要素の番号と、「前の兄弟の窓は要素の持ち分」を表す窓の先頭。
pub(super) const NO_NODE: u32 = u32::MAX;
pub(super) const FULL_VIEW: u32 = u32::MAX;

/// 関係の一覧（前・次・後ろの兄弟、子、子孫）は、要素ごとに確保せず、章の木（`ElemTree`）の中の
/// 親の子の並びの範囲として引く。この値は、どの木のどの要素か（と、前の兄弟の窓の先頭）だけを持つ。
#[derive(Clone)]
pub(super) struct Rel {
    pub(super) tree: Option<Arc<ElemTree>>,
    pub(super) node: u32,
    /// `FULL_VIEW` なら、前・次・後ろの兄弟、子、子孫の全部を引ける要素。そうでなければ、
    /// 前の兄弟の一覧だけを持つ要素（`:has()` の候補や `of S` の兄弟）で、窓は並びの `[prev_lo, 自分の位置)`。
    pub(super) prev_lo: u32,
}

impl Default for Rel {
    fn default() -> Self {
        Rel {
            tree: None,
            node: NO_NODE,
            prev_lo: FULL_VIEW,
        }
    }
}

impl std::fmt::Debug for Rel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.tree.is_some() {
            write!(f, "Rel(node {}, from {})", self.node, self.prev_lo)
        } else {
            f.write_str("Rel(none)")
        }
    }
}

/// 関係の一覧の長さの上限（前・次・子）。
const MAX_RELATED_SIBLINGS: usize = 64;
/// 子孫・後ろの兄弟の一覧の長さの上限。
const MAX_RELATED_LIST: usize = 128;
// 一覧の長さは `TreeNode` の `u8` に入れる。
const _: () = assert!(MAX_RELATED_LIST <= u8::MAX as usize);
/// 子孫を深さ優先で歩くとき、待っている要素の数がこの値に届いたら、その先の子は足さない。
const MAX_RELATED_PENDING: usize = 256;

/// 章の 1 つ目の読みが作る、要素の木。文書順の要素と、親ごとの子の並びを持つ。
/// 要素の行（`ElemRef`）は、この木の要素の番号を持ち、関係の一覧をここから引く。
pub(crate) struct ElemTree {
    nodes: Vec<TreeNode>,
    /// 親ごとの子の並び（要素の番号）。ある要素の子は連続していて、根の並びは `roots`。
    kids: Vec<u32>,
    roots: (u32, u32),
    need_prev: bool,
    need_next: bool,
    has_tree: bool,
    /// 要素の番号を持つ読みで、ほかの要素を指す属性があったか。
    pub(super) has_references: bool,
}

impl std::fmt::Debug for ElemTree {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ElemTree({} nodes)", self.nodes.len())
    }
}

pub(super) struct TreeNode {
    tag: Tag,
    attr_data: Option<Arc<AttrData>>,
    /// 親の番号。根の並びの要素は `NO_NODE`。
    parent: u32,
    /// 兄弟の並びの中の位置（0 から）。
    pos: u32,
    kids_start: u32,
    kids_len: u32,
    sib_count: u32,
    type_index: u32,
    type_count: u32,
    depth: u32,
    /// 子孫・後ろの兄弟の一覧の長さ（上限 128）。
    desc_len: u8,
    fol_len: u8,
    is_empty: bool,
}

/// 1 つの表、1 つの `colgroup` から読む列の要素の数の上限。
pub(crate) const MAX_COLUMNS: usize = 1000;

impl ElemTree {
    /// 列の要素 1 つ。スタイルを解くのに要る欄（`class`・`id`・`style`・属性）を持つ。
    fn column_elem(&self, n: u32) -> ElemRef {
        let node = &self.nodes[n as usize];
        let mut out = ElemRef {
            tag: node.tag.clone(),
            depth: node.depth,
            sibling_index: node.pos + 1,
            sibling_count: node.sib_count,
            type_index: node.type_index,
            type_count: node.type_count,
            is_empty: node.is_empty,
            attr_data: node.attr_data.clone(),
            colspan: 1,
            rowspan: 1,
            ..ElemRef::default()
        };
        let class = out.attr("class").map(Tag::from);
        let id = out.attr("id").map(Tag::from);
        let own = OwnData {
            style: out.attr("style").map(str::to_string),
            ..OwnData::default()
        };
        out.set_own(class, id, own, 1, 1);
        out
    }

    fn siblings(&self, n: u32) -> &[u32] {
        let (start, len) = match self.nodes[n as usize].parent {
            NO_NODE => self.roots,
            p => {
                let node = &self.nodes[p as usize];
                (node.kids_start, node.kids_len)
            }
        };
        &self.kids[start as usize..(start + len) as usize]
    }

    fn kids_of(&self, n: u32) -> &[u32] {
        let node = &self.nodes[n as usize];
        &self.kids[node.kids_start as usize..(node.kids_start + node.kids_len) as usize]
    }

    /// 要素 `n` の、前の兄弟の窓の先頭（兄弟の並びの中の位置）。`lo` があって窓が空でなければ、それを使う。
    fn prev_start(&self, n: u32, lo: Option<u32>) -> u32 {
        let pos = self.nodes[n as usize].pos;
        match lo {
            Some(lo) if lo < pos => lo,
            _ => pos.saturating_sub(MAX_RELATED_SIBLINGS as u32),
        }
    }

    /// 前の兄弟の一覧（古いほうから）と、その先頭の位置。スタイルシートが要るときだけ引ける。
    pub(super) fn prev_ids(&self, n: u32, lo: Option<u32>) -> (&[u32], u32) {
        if !self.need_prev {
            return (&[], 0);
        }
        let pos = self.nodes[n as usize].pos;
        let start = self.prev_start(n, lo);
        (&self.siblings(n)[start as usize..pos as usize], start)
    }

    pub(super) fn next_ids(&self, n: u32) -> &[u32] {
        if !self.need_next {
            return &[];
        }
        let pos = self.nodes[n as usize].pos as usize;
        let sib = self.siblings(n);
        let end = (pos + 1 + MAX_RELATED_SIBLINGS).min(sib.len());
        &sib[pos + 1..end]
    }

    pub(super) fn children_ids(&self, n: u32) -> &[u32] {
        if !self.has_tree {
            return &[];
        }
        let kids = self.kids_of(n);
        &kids[..kids.len().min(MAX_RELATED_SIBLINGS)]
    }

    /// 親（`:has()` の鎖をたどるときだけ引ける）。
    pub(crate) fn parent_of(&self, n: u32) -> Option<u32> {
        if !self.has_tree {
            return None;
        }
        match self.nodes[n as usize].parent {
            NO_NODE => None,
            p => Some(p),
        }
    }

    /// `out` が `limit` 個になるまで、`range` の要素とその子孫を、深さ優先で文書順に足す。
    /// 待っている要素が `MAX_RELATED_PENDING` 個に届いたら、その先の子は足さない。
    fn walk(&self, range: (u32, u32), limit: usize, out: &mut Vec<u32>) {
        let mut frames: Vec<(u32, u32)> = vec![(range.0, range.0 + range.1)];
        let mut pending = range.1 as usize;
        while let Some(top) = frames.last_mut() {
            if out.len() >= limit {
                break;
            }
            if top.0 >= top.1 {
                frames.pop();
                continue;
            }
            let d = self.kids[top.0 as usize];
            top.0 += 1;
            pending -= 1;
            out.push(d);
            let node = &self.nodes[d as usize];
            if pending < MAX_RELATED_PENDING && node.kids_len > 0 {
                frames.push((node.kids_start, node.kids_start + node.kids_len));
                pending += node.kids_len as usize;
            }
        }
    }

    pub(super) fn descendant_ids(&self, n: u32) -> Vec<u32> {
        let mut out = Vec::new();
        if self.has_tree {
            self.descendants_into(n, &mut out);
        }
        out
    }

    fn descendants_into(&self, n: u32, out: &mut Vec<u32>) {
        let node = &self.nodes[n as usize];
        self.walk((node.kids_start, node.kids_len), MAX_RELATED_LIST, out);
    }

    pub(super) fn following_ids(&self, n: u32) -> Vec<u32> {
        let mut out = Vec::new();
        if self.has_tree {
            self.following_into(n, &mut out);
        }
        out
    }

    fn following_into(&self, n: u32, out: &mut Vec<u32>) {
        let pos = self.nodes[n as usize].pos as usize;
        let sib = self.siblings(n);
        for &s in &sib[pos + 1..] {
            if out.len() >= MAX_RELATED_LIST {
                break;
            }
            out.push(s);
            let node = &self.nodes[s as usize];
            self.walk((node.kids_start, node.kids_len), MAX_RELATED_LIST, out);
        }
    }

    /// 関係の一覧の長さ（前・次・子・子孫・後ろ）。`FULL_VIEW` の要素のもの。
    fn lens(&self, n: u32) -> [usize; 5] {
        let node = &self.nodes[n as usize];
        [
            self.prev_ids(n, None).0.len(),
            self.next_ids(n).len(),
            self.children_ids(n).len(),
            if self.has_tree {
                node.desc_len as usize
            } else {
                0
            },
            if self.has_tree {
                node.fol_len as usize
            } else {
                0
            },
        ]
    }

    /// 木の要素 `seq`（文書順の番号）を、全部の関係が引ける要素として取り出す。
    /// 関係の一覧がどれも空なら、木を持たない（どの章の同じ形の要素とも等しい）。
    pub(crate) fn elem(self: &Arc<Self>, seq: usize) -> ElemRef {
        let Some(node) = self.nodes.get(seq) else {
            return ElemRef::default();
        };
        let n = seq as u32;
        let any_related = self.lens(n).iter().any(|&l| l > 0);
        ElemRef {
            tag: node.tag.clone(),
            depth: node.depth,
            sibling_index: node.pos + 1,
            sibling_count: node.sib_count,
            type_index: node.type_index,
            type_count: node.type_count,
            is_empty: node.is_empty,
            attr_data: node.attr_data.clone(),
            rel: if any_related {
                Rel {
                    tree: Some(self.clone()),
                    node: n,
                    prev_lo: FULL_VIEW,
                }
            } else {
                Rel::default()
            },
            ..ElemRef::default()
        }
    }

    /// 関係の一覧に入っていた要素 `n` を、要素として取り出す（`:has()` の候補、`+`・`~` の相手、`of S` の兄弟）。
    /// 前の兄弟の一覧だけを持ち、窓は `lo` から（空なら、その要素の持ち分）。
    pub(crate) fn candidate(self: &Arc<Self>, n: u32, lo: Option<u32>) -> ElemRef {
        let node = &self.nodes[n as usize];
        let attrs = node.attr_data.as_deref();
        let attr = |k: &str| {
            attrs.and_then(|a| {
                a.attrs
                    .iter()
                    .find(|(name, _)| name == k)
                    .map(|(_, v)| v.clone())
            })
        };
        let (window, start) = self.prev_ids(n, lo);
        ElemRef {
            tag: node.tag.clone(),
            class: attr("class"),
            id: attr("id"),
            depth: node.depth,
            sibling_index: node.pos + 1,
            sibling_count: node.sib_count,
            type_index: node.type_index,
            type_count: node.type_count,
            is_empty: node.is_empty,
            colspan: 1,
            rowspan: 1,
            attr_data: node.attr_data.clone(),
            rel: if window.is_empty() {
                Rel::default()
            } else {
                Rel {
                    tree: Some(self.clone()),
                    node: n,
                    prev_lo: start,
                }
            },
            ..ElemRef::default()
        }
    }

    /// 木の要素の「浅い」等しさ。同じ要素か、照合が読む欄が全部等しく、親が同じ要素（`:has()` を使わない
    /// スタイルシートでは、どちらも親なし）で、前の兄弟の窓が同じ並び（か両方空）。一覧の要素の先（その要素の
    /// 次・子など）までは比べない。比べると、一覧の中の要素ごとに一覧を作ることになるため。
    fn node_eq(&self, a: u32, other: &ElemTree, b: u32) -> bool {
        if std::ptr::eq(self, other) && a == b {
            return true;
        }
        let (x, y) = (&self.nodes[a as usize], &other.nodes[b as usize]);
        let (xa, ya) = (x.attr_data.as_deref(), y.attr_data.as_deref());
        fn attrs_of(d: Option<&AttrData>) -> &[(Tag, Tag)] {
            d.map_or(&[], |d| &d.attrs)
        }
        fn attr_ns_of(d: Option<&AttrData>) -> &[(String, String)] {
            d.map_or(&[], |d| &d.attr_namespaces)
        }
        fn class_id<'a>(d: Option<&'a AttrData>, k: &str) -> Option<&'a str> {
            d.and_then(|d| {
                d.attrs
                    .iter()
                    .find(|(n, _)| n == k)
                    .map(|(_, v)| v.as_str())
            })
        }
        if !(x.tag == y.tag
            && xa.and_then(|d| d.namespace.as_deref()) == ya.and_then(|d| d.namespace.as_deref())
            && attr_ns_of(xa) == attr_ns_of(ya)
            && x.depth == y.depth
            && class_id(xa, "class") == class_id(ya, "class")
            && class_id(xa, "id") == class_id(ya, "id")
            && attrs_of(xa) == attrs_of(ya)
            && x.pos == y.pos
            && x.sib_count == y.sib_count
            && x.type_index == y.type_index
            && x.type_count == y.type_count
            && x.is_empty == y.is_empty)
        {
            return false;
        }
        let parent_ok = match (self.parent_of(a), other.parent_of(b)) {
            (None, None) => true,
            (Some(p), Some(q)) => std::ptr::eq(self, other) && p == q,
            _ => false,
        };
        if !parent_ok {
            return false;
        }
        let (wa, wb) = (self.prev_ids(a, None).0, other.prev_ids(b, None).0);
        wa.len() == wb.len() && (wa.is_empty() || (std::ptr::eq(self, other) && wa == wb))
    }
}

impl ElemTree {
    /// hash に入れる、要素の印。浅く等しい（`node_eq`）要素どうしは、同じ値になる。
    /// 浅く等しいのに別の要素になりうるのは、親を引けず、前の兄弟の窓が空の要素だけ
    /// （親を引けるなら同じ親・同じ位置で同じ要素、窓が空でなければ同じ並びの続きで同じ要素）。
    /// そのときだけ、`node_eq` が見る欄の hash を使い、ほかは要素の番号を使う。
    fn node_sig(&self, n: u32) -> u64 {
        use std::hash::{Hash, Hasher};
        if self.parent_of(n).is_none() && self.prev_ids(n, None).0.is_empty() {
            let node = &self.nodes[n as usize];
            let mut h = std::collections::hash_map::DefaultHasher::new();
            node.tag.hash(&mut h);
            node.attr_data.hash(&mut h);
            (node.depth, node.pos, node.sib_count).hash(&mut h);
            (node.type_index, node.type_count, node.is_empty).hash(&mut h);
            h.finish()
        } else {
            u64::from(n)
        }
    }
}

/// 2 つの一覧が、浅い等しさ（`node_eq`）で等しいか。同じ要素の並びか、長さが同じで、要素ごとに浅く等しい。
fn id_lists_eq(ta: &ElemTree, a: &[u32], tb: &ElemTree, b: &[u32]) -> bool {
    a.len() == b.len()
        && ((std::ptr::eq(ta, tb) && a == b)
            || a.iter().zip(b).all(|(&x, &y)| ta.node_eq(x, tb, y)))
}

impl Rel {
    pub(super) fn view(&self) -> Option<(&Arc<ElemTree>, u32)> {
        self.tree.as_ref().map(|t| (t, self.node))
    }

    pub(super) fn lens(&self) -> [usize; 5] {
        match self.view() {
            None => [0; 5],
            Some((t, n)) if self.prev_lo == FULL_VIEW => t.lens(n),
            Some((t, n)) => [t.prev_ids(n, Some(self.prev_lo)).0.len(), 0, 0, 0, 0],
        }
    }

    /// hash に入れる、関係の中身の印。一覧の長さに加えて、前・次の兄弟と子は、要素ごとの印（と、子の子の数）を入れる。
    /// 関係だけが違うよく似た要素が、同じ hash に集まらないようにするため。
    /// 子孫・後ろの兄弟は、歩く手間がかかるので長さだけにする（残りは `StyleCache` の比べる数の上限が受ける）。
    /// 等しい（`eq_rel`）関係どうしは、同じ値になる。前の兄弟だけを持つ要素は、次・子を空として書く。
    pub(super) fn hash_rel<H: std::hash::Hasher>(&self, state: &mut H) {
        use std::hash::Hash;
        self.lens().hash(state);
        let Some((t, n)) = self.view() else {
            return;
        };
        let full = self.prev_lo == FULL_VIEW;
        let lo = (!full).then_some(self.prev_lo);
        for &p in t.prev_ids(n, lo).0 {
            t.node_sig(p).hash(state);
        }
        if full {
            for &x in t.next_ids(n) {
                t.node_sig(x).hash(state);
            }
            for &c in t.children_ids(n) {
                t.node_sig(c).hash(state);
                t.nodes[c as usize].kids_len.hash(state);
            }
        }
    }

    /// 関係の等しさ。5 つの一覧の長さが等しく、一覧の要素が 1 つずつ浅く等しい（`node_eq`）こと。
    /// 前の兄弟だけを持つ要素（`:has()` の候補など）は、次・子・子孫・後ろを持たない。
    pub(super) fn eq_rel(&self, other: &Rel) -> bool {
        match (self.view(), other.view()) {
            (None, None) => true,
            (Some((ta, a)), Some((tb, b))) => {
                if Arc::ptr_eq(ta, tb) && a == b && self.prev_lo == other.prev_lo {
                    return true;
                }
                if self.lens() != other.lens() {
                    return false;
                }
                let full_a = self.prev_lo == FULL_VIEW;
                let full_b = other.prev_lo == FULL_VIEW;
                // 子孫まで引ける同じ木の、別々の要素: 一覧のどれかは空でなく、空でない一覧の先頭は、
                // 直前の兄弟・直後の兄弟・先頭の子のどれかで、それで要素が決まる。等しくなるのは同じ要素だけ。
                if full_a && full_b && ta.has_tree && Arc::ptr_eq(ta, tb) {
                    return false;
                }
                let lo = |r: &Rel| (r.prev_lo != FULL_VIEW).then_some(r.prev_lo);
                let (pa, pb) = (ta.prev_ids(a, lo(self)).0, tb.prev_ids(b, lo(other)).0);
                if !id_lists_eq(ta, pa, tb, pb) {
                    return false;
                }
                if !(full_a && full_b) {
                    // 長さが等しいので、全部引ける側の次・子・子孫・後ろも空。
                    return true;
                }
                if !ta.has_tree && !tb.has_tree {
                    return id_lists_eq(ta, ta.next_ids(a), tb, tb.next_ids(b));
                }
                // 別々の木（章をまたぐ比べ）だけ、一覧を作って比べる。
                let nonprev = |t: &ElemTree, n: u32| {
                    [
                        t.next_ids(n).to_vec(),
                        t.children_ids(n).to_vec(),
                        t.descendant_ids(n),
                        t.following_ids(n),
                    ]
                };
                let (la, lb) = (nonprev(ta, a), nonprev(tb, b));
                la.iter().zip(&lb).all(|(x, y)| id_lists_eq(ta, x, tb, y))
            }
            _ => false,
        }
    }
}

#[cfg(test)]
impl ElemTree {
    /// 関係の一覧に入る要素 1 つの、全部の欄と親の鎖（読みの出力の表に書く形）。
    pub(crate) fn summary_line(&self, n: u32) -> String {
        use crate::html_structure_tests::{opt_quoted, quoted};
        let node = &self.nodes[n as usize];
        let data = node.attr_data.as_deref();
        let get = |k: &str| {
            data.and_then(|d| {
                d.attrs
                    .iter()
                    .find(|(a, _)| a == k)
                    .map(|(_, v)| v.as_str())
            })
        };
        let mut parents = Vec::new();
        let mut up = self.parent_of(n);
        while let Some(p) = up {
            let pn = &self.nodes[p as usize];
            parents.push(format!("{}#{}", pn.tag, pn.depth));
            up = self.parent_of(p);
        }
        let attr_namespaces: Vec<String> = data.map_or(Vec::new(), |d| {
            d.attr_namespaces
                .iter()
                .map(|(p, u)| format!("({}, {})", quoted(p), quoted(u)))
                .collect()
        });
        let attrs: Vec<String> = data.map_or(Vec::new(), |d| {
            d.attrs
                .iter()
                .map(|(k, v)| format!("({}, {})", quoted(k), quoted(v)))
                .collect()
        });
        format!(
            "{}|{}|[{}]|{}|{}|{}|[{}]|{}/{}|{}/{}|{}|{}|{}",
            node.tag,
            opt_quoted(data.and_then(|d| d.namespace.as_deref())),
            attr_namespaces.join(", "),
            node.depth,
            opt_quoted(get("class")),
            opt_quoted(get("id")),
            attrs.join(", "),
            node.pos + 1,
            node.sib_count,
            node.type_index,
            node.type_count,
            node.is_empty,
            self.prev_ids(n, None).0.len(),
            parents.join("<"),
        )
    }
}

/// 接頭辞 `pre` が指す名前空間。要素自身の宣言、祖先の宣言（近い順）、根の宣言の順に引く。
fn resolve_ns<'a>(
    pre: &str,
    decls: &'a [(String, String)],
    ns_frames: &'a [Vec<(String, String)>],
    root_decls: &'a [(String, String)],
) -> Option<&'a str> {
    match pre {
        "xml" => return Some("http://www.w3.org/XML/1998/namespace"),
        "xmlns" => return Some("http://www.w3.org/2000/xmlns/"),
        _ => {}
    }
    decls
        .iter()
        .rev()
        .chain(ns_frames.iter().rev().flatten())
        .chain(root_decls.iter().rev())
        .find(|(p, _)| p == pre)
        .map(|(_, uri)| uri.as_str())
        .filter(|uri| !uri.is_empty())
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
/// 読み上げの木が要素から読む属性。`class`・`style` などは持たずに、確保を減らす。
fn is_reading_attr(name: &str) -> bool {
    matches!(
        name,
        "alt"
            | "aria-hidden"
            | "aria-label"
            | "dir"
            | "headers"
            | "hidden"
            | "id"
            | "lang"
            | "media"
            | "reversed"
            | "role"
            | "scope"
            | "src"
            | "start"
            | "title"
            | "type"
            | "value"
            | "xml:lang"
    )
}

/// ほかの要素を指すか、説明を持つ属性。[`is_reading_attr`] の外で、別に数える。
fn is_reference_attr(name: &str) -> bool {
    matches!(
        name,
        "aria-describedby" | "aria-description" | "aria-labelledby"
    )
}

pub(super) fn element_tree(
    xhtml: &str,
    rel: crate::css::SelectorRelations,
    reading_only: bool,
    numbered: bool,
    interner: &mut Interner,
    foreign: &OnceCell<CloseTags>,
) -> Arc<ElemTree> {
    let mut nodes: Vec<TreeNode> = Vec::new();
    let mut has_references = false;
    let mut has_text: Vec<bool> = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    // Namespace declaration frames parallel to `stack`, plus
    // the declarations on the (skipped) <html> element.
    let mut ns_frames: Vec<Vec<(String, String)>> = Vec::new();
    let mut root_decls: Vec<(String, String)> = Vec::new();
    // 属性の無い要素の入れ物。直前に作った 1 つを持つ。
    let mut bare: Option<Arc<AttrData>> = None;
    let mut skip_depth = 0usize;
    let mut lexer = Lexer::new(xhtml);
    while let Some(lexeme) = lexer.next_lexeme() {
        if skip_depth == 0 && !lexeme.text.is_empty() {
            if let Some(&top) = stack.last() {
                has_text[top] = true;
            }
        }
        if let Some(literal) = lexer.literal(&lexeme) {
            // CDATA の区画の字も、`:empty` の中身に数える。
            if skip_depth == 0 && !literal.is_empty() {
                if let Some(&top) = stack.last() {
                    has_text[top] = true;
                }
            }
            continue;
        }
        let Some(tag) = lexer.body(&lexeme) else {
            break;
        };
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
        if SKIP_TAGS.contains(&&*name) {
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
            if let Some(pos) = stack.iter().rposition(|&i| *nodes[i].tag == *name) {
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
        let namespace = resolve_ns(
            prefix.as_deref().unwrap_or(""),
            &decls,
            &ns_frames,
            &root_decls,
        );
        let attr_namespaces: Vec<(String, String)> = attrs
            .iter()
            .filter_map(|(k, _)| {
                let (pre, _) = k.split_once(':')?;
                if pre == "xmlns" {
                    return None;
                }
                resolve_ns(pre, &decls, &ns_frames, &root_decls)
                    .map(|uri| (k.clone(), uri.to_string()))
            })
            .take(if reading_only { 0 } else { 32 })
            .collect();
        let mut attrs = attrs;
        if reading_only {
            attrs.retain(|(k, _)| {
                let reference = is_reference_attr(k);
                has_references |= reference;
                reference || is_reading_attr(k)
            });
        } else if numbered {
            has_references |= attrs.iter().any(|(k, _)| is_reference_attr(k));
        }
        let attr_data = if namespace.is_none() && attr_namespaces.is_empty() && attrs.is_empty() {
            None
        } else if attr_namespaces.is_empty()
            && attrs.is_empty()
            && bare
                .as_ref()
                .is_some_and(|data| data.namespace.as_deref() == namespace)
        {
            // 属性の無い要素は、名前空間が同じなら入れ物を分け合う。
            bare.clone()
        } else {
            let data = Arc::new(AttrData {
                media_src: None,
                namespace: namespace.map(str::to_string),
                attr_namespaces,
                attrs: attrs
                    .iter()
                    .map(|(k, v)| (interner.tag(k), interner.tag(v)))
                    .collect(),
                columns: Vec::new(),
            });
            if attrs.is_empty() && data.attr_namespaces.is_empty() {
                bare = Some(Arc::clone(&data));
            }
            Some(data)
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
            let kind = if name == "math" {
                CloseTags::MATH
            } else {
                CloseTags::SVG
            };
            let spans = foreign.get_or_init(|| foreign_close_tags(xhtml));
            if let Some(end) = spans.end_at(kind, lexeme.start) {
                // Interior text counts as content for :empty.
                has_text[idx] = end > lexeme.end + 1;
                lexer.seek(end);
                continue;
            }
        }
        const VOID_TAGS: &[&str] = &[
            "br", "img", "image", "hr", "meta", "link", "input", "source", "col", "wbr", "track",
            "area", "base",
        ];
        if !VOID_TAGS.contains(&&*name) && !self_closing && stack.len() < MAX_ELEMENT_DEPTH {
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
        has_references,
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
    // 列の要素は子のほうから作る（`colgroup` の中の `col` を先に）。
    for i in (0..n).rev() {
        let tag = tree.nodes[i].tag.as_str();
        if !matches!(tag, "table" | "colgroup") {
            continue;
        }
        let columns: Vec<ElemRef> = tree
            .kids_of(i as u32)
            .iter()
            .filter(|&&k| {
                let child = tree.nodes[k as usize].tag.as_str();
                child == "col" || (tag == "table" && child == "colgroup")
            })
            .take(MAX_COLUMNS)
            .map(|&k| tree.column_elem(k))
            .collect();
        if !columns.is_empty() {
            let data = tree.nodes[i].attr_data.get_or_insert_with(Default::default);
            Arc::make_mut(data).columns = columns;
        }
    }
    Arc::new(tree)
}
