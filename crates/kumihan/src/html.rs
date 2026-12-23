//! Chapter markup: XHTML into blocks and inlines.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::book::*;
use crate::location::CharOffset;

/// 要素の名前・`class`・`id`・リンク先などの短い文字列。`Arc<str>` を持ち、複製は参照の数を 1 つ増やすだけ。
/// 章の読みは、同じ名前（タグ・class）を 1 つの確保に集めて共有する（`Interner`）。
/// `Option<Tag>` は、欄が無いこと（`None`）と、空の値（`Some("")`）を分けて 16 バイトで持つ。
#[derive(Clone)]
pub struct Tag(Arc<str>);

fn empty_tag() -> Arc<str> {
    static EMPTY: std::sync::LazyLock<Arc<str>> = std::sync::LazyLock::new(|| Arc::from(""));
    EMPTY.clone()
}

impl Default for Tag {
    fn default() -> Self {
        Tag(empty_tag())
    }
}

impl Tag {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for Tag {
    fn from(s: &str) -> Self {
        if s.is_empty() {
            Tag(empty_tag())
        } else {
            Tag(Arc::from(s))
        }
    }
}

impl From<String> for Tag {
    fn from(s: String) -> Self {
        Tag::from(s.as_str())
    }
}

impl From<&String> for Tag {
    fn from(s: &String) -> Self {
        Tag::from(s.as_str())
    }
}

impl std::ops::Deref for Tag {
    type Target = str;
    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl std::borrow::Borrow<str> for Tag {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<str> for Tag {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl std::fmt::Debug for Tag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self.as_str(), f)
    }
}

impl std::fmt::Display for Tag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl PartialEq for Tag {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for Tag {}

impl std::hash::Hash for Tag {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

impl PartialEq<str> for Tag {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for Tag {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for Tag {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other.as_str()
    }
}

/// 同じ文字列を 1 つの確保に集める表。タグ名と class は何万個の要素が同じ値を持つので、行ごとに確保しない。
/// 集める文字列の数と長さに上限があり（超えたら、その文字列は集めずに確保する）、表自身は大きくならない。
#[derive(Default)]
pub(crate) struct Interner {
    set: HashSet<Tag>,
}

impl Interner {
    const MAX_ENTRIES: usize = 1 << 16;
    const MAX_LEN: usize = 128;

    pub(crate) fn tag(&mut self, s: &str) -> Tag {
        if s.is_empty() {
            return Tag::default();
        }
        if s.len() > Self::MAX_LEN {
            return Tag::from(s);
        }
        if let Some(t) = self.set.get(s) {
            return t.clone();
        }
        let t = Tag::from(s);
        if self.set.len() < Self::MAX_ENTRIES {
            self.set.insert(t.clone());
        }
        t
    }

    pub(crate) fn opt(&mut self, s: Option<String>) -> Option<Tag> {
        s.map(|s| self.tag(&s))
    }
}

/// 要素の、まれな欄のうち、木の要素ごとに 1 つ持つもの（名前空間と属性）。木と行が共有する。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub(crate) struct AttrData {
    namespace: Option<String>,
    attr_namespaces: Vec<(String, String)>,
    /// 属性の名前と値。同じ名前（と短い値）は、章の中で 1 つの確保を共有する。
    attrs: Box<[(Tag, Tag)]>,
}

/// 要素の開きタグ自身から取る、まれな欄（`style`・`epub:type`・リンク先）。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub(crate) struct OwnData {
    style: Option<String>,
    epub_type: Option<String>,
    href: Option<String>,
}

/// 「関係なし」を表す要素の番号と、「前の兄弟の窓は要素の持ち分」を表す窓の先頭。
const NO_NODE: u32 = u32::MAX;
const FULL_VIEW: u32 = u32::MAX;

/// 関係の一覧（前・次・後ろの兄弟、子、子孫）は、要素ごとに確保せず、章の木（`ElemTree`）の中の
/// 親の子の並びの範囲として引く。この値は、どの木のどの要素か（と、前の兄弟の窓の先頭）だけを持つ。
#[derive(Clone)]
struct Rel {
    tree: Option<Arc<ElemTree>>,
    node: u32,
    /// `FULL_VIEW` なら、前・次・後ろの兄弟、子、子孫の全部を引ける要素。そうでなければ、
    /// 前の兄弟の一覧だけを持つ要素（`:has()` の候補や `of S` の兄弟）で、窓は並びの `[prev_lo, 自分の位置)`。
    prev_lo: u32,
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
}

impl std::fmt::Debug for ElemTree {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ElemTree({} nodes)", self.nodes.len())
    }
}

struct TreeNode {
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

impl ElemTree {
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
    fn prev_ids(&self, n: u32, lo: Option<u32>) -> (&[u32], u32) {
        if !self.need_prev {
            return (&[], 0);
        }
        let pos = self.nodes[n as usize].pos;
        let start = self.prev_start(n, lo);
        (&self.siblings(n)[start as usize..pos as usize], start)
    }

    fn next_ids(&self, n: u32) -> &[u32] {
        if !self.need_next {
            return &[];
        }
        let pos = self.nodes[n as usize].pos as usize;
        let sib = self.siblings(n);
        let end = (pos + 1 + MAX_RELATED_SIBLINGS).min(sib.len());
        &sib[pos + 1..end]
    }

    fn children_ids(&self, n: u32) -> &[u32] {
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

    fn descendant_ids(&self, n: u32) -> Vec<u32> {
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

    fn following_ids(&self, n: u32) -> Vec<u32> {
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
    fn view(&self) -> Option<(&Arc<ElemTree>, u32)> {
        self.tree.as_ref().map(|t| (t, self.node))
    }

    fn lens(&self) -> [usize; 5] {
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
    fn hash_rel<H: std::hash::Hasher>(&self, state: &mut H) {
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
    fn eq_rel(&self, other: &Rel) -> bool {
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

#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct ElemRef {
    pub tag: Tag,
    pub class: Option<Tag>,
    pub id: Option<Tag>,
    /// Depth in the element tree (root element = 0).
    pub depth: u32,
    /// 1-based position among element siblings (0 = unknown).
    pub sibling_index: u32,
    pub sibling_count: u32,
    /// 1-based position among same-tag siblings.
    pub type_index: u32,
    pub type_count: u32,
    /// `colspan` attribute (`td`/`th` only, default 1).
    pub colspan: u8,
    /// `rowspan` attribute (`td`/`th` only, default 1).
    pub rowspan: u8,
    /// No element children and no text (`:empty`).
    pub is_empty: bool,
    /// 名前空間と属性（木の要素と共有する）。
    attr_data: Option<Arc<AttrData>>,
    /// `style`・`epub:type`・`href`。
    own: Option<Arc<OwnData>>,
    /// 前・次・後ろの兄弟、子、子孫の一覧を引く元。
    rel: Rel,
}

impl PartialEq for ElemRef {
    fn eq(&self, other: &Self) -> bool {
        self.sibling_index == other.sibling_index
            && self.depth == other.depth
            && self.tag == other.tag
            && self.type_index == other.type_index
            && self.sibling_count == other.sibling_count
            && self.type_count == other.type_count
            && self.is_empty == other.is_empty
            && self.colspan == other.colspan
            && self.rowspan == other.rowspan
            && self.class == other.class
            && self.id == other.id
            && self.style() == other.style()
            && self.href() == other.href()
            && self.epub_type() == other.epub_type()
            && self.namespace() == other.namespace()
            && self.attrs() == other.attrs()
            && self.attr_namespaces() == other.attr_namespaces()
            && self.rel.eq_rel(&other.rel)
    }
}

impl Eq for ElemRef {}

impl std::hash::Hash for ElemRef {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        // 関係は、一覧の長さと、前・次の兄弟と子の印を入れる（`Rel::hash_rel`）。
        // 等しい要素どうしは同じ hash 値になる。
        self.tag.hash(state);
        self.namespace().hash(state);
        self.attr_namespaces().hash(state);
        self.depth.hash(state);
        self.class.hash(state);
        self.id.hash(state);
        self.style().hash(state);
        self.href().hash(state);
        self.colspan.hash(state);
        self.rowspan.hash(state);
        self.epub_type().hash(state);
        self.attrs().hash(state);
        self.sibling_index.hash(state);
        self.sibling_count.hash(state);
        self.type_index.hash(state);
        self.type_count.hash(state);
        self.is_empty.hash(state);
        self.rel.hash_rel(state);
    }
}

/// 属性 1 組（名前と値の `String` 2 つ）の入れ物の大きさ（バイト）。
const PAIR_BYTES: usize = std::mem::size_of::<(String, String)>();

/// 文字列 1 つの確保のおよその大きさ。空の文字列は確保しない。
/// 短い文字列も、確保の最小の単位と管理の分で 16 バイト単位に切り上がる。
pub(crate) fn string_heap_bytes(s: &str) -> usize {
    if s.is_empty() {
        0
    } else {
        (s.len() + 23) & !15
    }
}

impl ElemRef {
    pub(crate) fn new(tag: &str) -> Self {
        Self {
            tag: Tag::from(tag),
            colspan: 1,
            rowspan: 1,
            sibling_index: 1,
            sibling_count: 1,
            type_index: 1,
            type_count: 1,
            ..Self::default()
        }
    }

    /// 位置の欄（兄弟・同じタグの中の位置）が 0（不明）の要素。合成の経路の要素に使う。
    pub(crate) fn bare(tag: &str) -> Self {
        Self {
            tag: Tag::from(tag),
            colspan: 1,
            rowspan: 1,
            ..Self::default()
        }
    }

    /// Namespace URI of the element (`None` = no namespace).
    pub fn namespace(&self) -> Option<&str> {
        self.attr_data
            .as_deref()
            .and_then(|d| d.namespace.as_deref())
    }

    /// Prefixed attributes as (qualified name, namespace URI).
    pub fn attr_namespaces(&self) -> &[(String, String)] {
        self.attr_data
            .as_deref()
            .map_or(&[], |d| &d.attr_namespaces)
    }

    /// All attributes (lower-cased names, capped count/length), for attribute selectors and
    /// `attr()` in generated content.
    pub fn attrs(&self) -> &[(Tag, Tag)] {
        self.attr_data.as_deref().map_or(&[], |d| &d.attrs)
    }

    /// Raw `style` attribute, if any.
    pub fn style(&self) -> Option<&str> {
        self.own.as_deref().and_then(|o| o.style.as_deref())
    }

    /// Raw `href` attribute (`a` elements only).
    pub fn href(&self) -> Option<&str> {
        self.own.as_deref().and_then(|o| o.href.as_deref())
    }

    /// `epub:type` semantic values, space-separated as declared
    /// (`chapter`, `footnote`, `noteref`, ...).
    pub fn epub_type(&self) -> Option<&str> {
        self.own.as_deref().and_then(|o| o.epub_type.as_deref())
    }

    fn attr_data_mut(&mut self) -> &mut AttrData {
        Arc::make_mut(self.attr_data.get_or_insert_with(Default::default))
    }

    fn own_mut(&mut self) -> &mut OwnData {
        Arc::make_mut(self.own.get_or_insert_with(Default::default))
    }

    pub(crate) fn set_namespace(&mut self, v: Option<String>) {
        self.attr_data_mut().namespace = v;
    }

    #[cfg(test)]
    pub(crate) fn set_attr_namespaces(&mut self, v: Vec<(String, String)>) {
        self.attr_data_mut().attr_namespaces = v;
    }

    pub(crate) fn set_attrs(&mut self, v: Vec<(String, String)>) {
        self.attr_data_mut().attrs = v
            .into_iter()
            .map(|(k, v)| (Tag::from(k), Tag::from(v)))
            .collect();
    }

    #[cfg(test)]
    pub(crate) fn set_style(&mut self, v: Option<String>) {
        self.own_mut().style = v;
    }

    pub(crate) fn set_href(&mut self, v: Option<String>) {
        self.own_mut().href = v;
    }

    #[cfg(test)]
    pub(crate) fn set_epub_type(&mut self, v: Option<String>) {
        self.own_mut().epub_type = v;
    }

    /// 開きタグ自身の文字から取る欄（`class`・`id`・`style`・`href`・`colspan`・`rowspan`・`epub:type`）を入れる。
    /// 全部が空なら、まれな欄の入れ物は確保しない。
    pub(crate) fn set_own(
        &mut self,
        class: Option<Tag>,
        id: Option<Tag>,
        own: OwnData,
        colspan: usize,
        rowspan: usize,
    ) {
        self.class = class;
        self.id = id;
        self.own = if own == OwnData::default() {
            None
        } else {
            Some(Arc::new(own))
        };
        self.colspan = colspan.min(255) as u8;
        self.rowspan = rowspan.min(255) as u8;
    }

    /// 前の兄弟の一覧（古いほうから）と、その要素を引く木、窓の先頭の位置。
    pub(crate) fn prev_window(&self) -> Option<(&Arc<ElemTree>, &[u32], u32)> {
        let (t, n) = self.rel.view()?;
        let lo = (self.rel.prev_lo != FULL_VIEW).then_some(self.rel.prev_lo);
        let (ids, start) = t.prev_ids(n, lo);
        (!ids.is_empty()).then_some((t, ids, start))
    }

    /// 次の兄弟の一覧（全部引ける要素だけ）。
    pub(crate) fn next_window(&self) -> Option<(&Arc<ElemTree>, &[u32])> {
        let (t, n) = self.rel.view()?;
        (self.rel.prev_lo == FULL_VIEW).then(|| (t, t.next_ids(n)))
    }

    /// `:has()` が候補にする要素の一覧。`sibling` は `+`・`~`（後ろの兄弟とその子孫）、
    /// `child_first` は `>`（子）、どちらでもなければ子孫。
    pub(crate) fn has_candidates(
        &self,
        sibling: bool,
        child_first: bool,
    ) -> Option<(&Arc<ElemTree>, Vec<u32>)> {
        let (t, n) = self.rel.view()?;
        if self.rel.prev_lo != FULL_VIEW {
            return None;
        }
        let ids = if sibling {
            t.following_ids(n)
        } else {
            let children = t.children_ids(n);
            if child_first && !children.is_empty() {
                children.to_vec()
            } else {
                let desc = t.descendant_ids(n);
                if !desc.is_empty() {
                    desc
                } else {
                    children.to_vec()
                }
            }
        };
        Some((t, ids))
    }

    /// 要素が確保するバイト数のおよその値（`ElemRef` 本体の大きさは含まない）。
    /// 文字列は確保の端数（16 バイト単位）まで、属性の組は入れ物（1 組 48 バイト）まで数える。
    /// 値の空の属性を多く並べても、数えもれが出ない。
    pub(crate) fn heap_bytes(&self) -> usize {
        let opt = |s: Option<&str>| s.map_or(0, string_heap_bytes);
        let tag_opt = |s: &Option<Tag>| s.as_ref().map_or(0, |s| string_heap_bytes(s));
        let pairs = |v: &[(String, String)]| {
            v.iter()
                .map(|(k, x)| PAIR_BYTES + string_heap_bytes(k) + string_heap_bytes(x))
                .sum::<usize>()
        };
        let tag_pairs = |v: &[(Tag, Tag)]| {
            v.iter()
                .map(|(k, x)| PAIR_BYTES + string_heap_bytes(k) + string_heap_bytes(x))
                .sum::<usize>()
        };
        string_heap_bytes(&self.tag)
            + opt(self.namespace())
            + tag_opt(&self.class)
            + tag_opt(&self.id)
            + opt(self.style())
            + opt(self.href())
            + opt(self.epub_type())
            + pairs(self.attr_namespaces())
            + tag_pairs(self.attrs())
    }

    /// 属性とスタイルを落とし、クラスと `id` を短くした要素。リンク先（`href`）は残す。
    /// 表の文字列の合計が上限を超えたあとで、文字列の大きい要素を行にするときに使う。
    /// `href` は `MAX_ATTR_VALUE_BYTES` で切れていて、その要素の開きタグ自身の文字から取った値。
    /// 1 つの開きタグから行は高々 2 つ（本体と合成の行）なので、残しても、行の `href` の合計は
    /// 入力の長さの 2 倍を超えない。`<html>` の作り直しで写す分は、作り直しの予算が別に抑える。
    /// 残さないと、リンクが効かなくなる。
    fn slimmed(&self) -> ElemRef {
        let short = |s: &Option<Tag>| {
            s.as_ref().map(|v| {
                let mut v = v.as_str().to_string();
                crate::book::truncate_to_char_boundary(&mut v, 256);
                Tag::from(v)
            })
        };
        let mut out = ElemRef {
            class: short(&self.class),
            id: short(&self.id),
            attr_data: None,
            own: None,
            ..self.clone()
        };
        if let Some(ns) = self.namespace() {
            out.set_namespace(Some(ns.to_string()));
        }
        if let Some(href) = self.href() {
            out.set_href(Some(href.to_string()));
        }
        out
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs()
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
    /// True when `epub:type` contains `value`.
    pub fn has_epub_type(&self, value: &str) -> bool {
        self.epub_type()
            .map(|t| t.split_whitespace().any(|x| x == value))
            .unwrap_or(false)
    }
    pub fn has_class(&self, class: &str) -> bool {
        self.class
            .as_deref()
            .map(|c| c.split_whitespace().any(|x| x == class))
            .unwrap_or(false)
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

#[cfg(test)]
impl ElemRef {
    /// 関係の一覧（前・次・子・子孫・後ろ）の長さ。
    pub(crate) fn relation_lens(&self) -> [usize; 5] {
        self.rel.lens()
    }

    /// 関係の一覧を引く元（木・要素の番号・前の兄弟の窓の先頭）と、一覧（前・次・子・子孫・後ろ）。
    #[allow(clippy::type_complexity)]
    pub(crate) fn relation_lists(
        &self,
    ) -> Option<((usize, u32, u32), Arc<ElemTree>, [Vec<u32>; 5])> {
        let (t, n) = self.rel.view()?;
        let lo = (self.rel.prev_lo != FULL_VIEW).then_some(self.rel.prev_lo);
        let full = self.rel.prev_lo == FULL_VIEW;
        let key = (Arc::as_ptr(t) as usize, n, self.rel.prev_lo);
        Some((
            key,
            t.clone(),
            [
                t.prev_ids(n, lo).0.to_vec(),
                if full {
                    t.next_ids(n).to_vec()
                } else {
                    Vec::new()
                },
                if full {
                    t.children_ids(n).to_vec()
                } else {
                    Vec::new()
                },
                if full {
                    t.descendant_ids(n)
                } else {
                    Vec::new()
                },
                if full { t.following_ids(n) } else { Vec::new() },
            ],
        ))
    }
}

/// 章の要素の表の行の番号。`Block` と `InlineContext` は、祖先の経路を写さずにこの番号を持つ。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct ElemId(u32);

impl ElemId {
    pub(crate) fn index(self) -> usize {
        self.0 as usize
    }

    /// 行の番号から作る（テストが、表の全部の行を順に引く）。
    #[cfg(test)]
    pub(crate) fn from_index_for_test(i: usize) -> Self {
        ElemId(i as u32)
    }
}

/// 表の 1 行。`parent` は「この要素の前に経路にあったもの」（鎖の親）で、DOM の親とは限らない。
#[derive(Debug, Clone)]
struct Row {
    elem: ElemRef,
    /// 鎖の親の行の番号（根の行は `NO_NODE`）。
    parent: u32,
    /// 根からこの行までの鎖の長さ（この行を含む）。
    len: u32,
}

impl Row {
    fn parent(&self) -> Option<ElemId> {
        (self.parent != NO_NODE).then_some(ElemId(self.parent))
    }
}

/// 1 章の要素の表。木の要素の行のほかに、閉じタグや `q`・`video` の 2 度目の要素など、
/// 経路にだけ現れる要素の行（合成の行）を持つ。行は作った順に並び、後から消えない。
#[derive(Debug, Clone, Default)]
pub struct ElemTable {
    rows: Vec<Row>,
    /// 行が持つ文字列と属性の入れ物の合計（バイト）。
    heap: usize,
}

impl ElemTable {
    /// 行の数の上限。タグ 1 つにつき行は高々 2 つ（本体と合成の行）なので、
    /// 章の節の数の上限（`MAX_CHAPTER_NODES`）の 2 倍に、先頭の 2 行と置き換えの分を足した大きさ。
    pub(crate) const MAX_ROWS: usize = 2 * MAX_CHAPTER_NODES + 1024;

    /// 行の文字列と属性の入れ物の合計の上限（バイト）。ふつうの要素（class・`id`・`epub:type` を
    /// 数個持つ）なら、行の数の上限（`MAX_ROWS`）のほうが先に当たる大きさ。超えたあとは、文字列が
    /// `HEAVY_ELEMENT_HEAP_BYTES` を超える要素の行は、属性を落とし、class と `id` を短くして作る。
    /// 行の数だけでは、属性の多い要素を並べた章で、行の大きさが入力の何倍にもなりうる。
    pub(crate) const MAX_HEAP_BYTES: usize = 3 << 27;

    pub(crate) fn push(&mut self, elem: ElemRef, parent: Option<ElemId>) -> ElemId {
        self.push_within(elem, parent, Self::MAX_HEAP_BYTES)
    }

    #[cfg(test)]
    pub(crate) fn push_within_for_test(
        &mut self,
        elem: ElemRef,
        parent: Option<ElemId>,
        budget: usize,
    ) -> ElemId {
        self.push_within(elem, parent, budget)
    }

    /// `push`。文字列の合計の上限を引数で渡す（テストが小さい上限で確かめる）。
    fn push_within(&mut self, mut elem: ElemRef, parent: Option<ElemId>, budget: usize) -> ElemId {
        let mut heap = elem.heap_bytes();
        if heap > HEAVY_ELEMENT_HEAP_BYTES && self.heap + heap > budget {
            elem = elem.slimmed();
            heap = elem.heap_bytes();
        }
        self.heap += heap;
        let len = parent.map_or(1, |p| self.rows[p.index()].len + 1);
        let id = ElemId(self.rows.len() as u32);
        self.rows.push(Row {
            elem,
            parent: parent.map_or(NO_NODE, |p| p.0),
            len,
        });
        id
    }

    /// 行の数の上限。テストは、小さい上限に替えて、上限に届いたあとの動きを小さい入力で確かめる。
    pub(crate) fn max_rows() -> usize {
        #[cfg(test)]
        {
            if let Some(n) = TEST_MAX_ROWS.with(|c| c.get()) {
                return n;
            }
        }
        Self::MAX_ROWS
    }

    #[cfg(test)]
    pub(crate) fn with_max_rows_for_test<R>(n: usize, f: impl FnOnce() -> R) -> R {
        TEST_MAX_ROWS.with(|c| c.set(Some(n)));
        let out = f();
        TEST_MAX_ROWS.with(|c| c.set(None));
        out
    }

    pub(crate) fn is_full(&self) -> bool {
        self.rows.len() >= Self::max_rows()
    }

    pub(crate) fn len(&self) -> usize {
        self.rows.len()
    }

    /// 表の 1 行と、木の 1 要素の大きさ（バイト）。型の大きさのテストが読む。
    #[cfg(test)]
    pub(crate) fn row_and_tree_node_sizes_for_test() -> (usize, usize) {
        (std::mem::size_of::<Row>(), std::mem::size_of::<TreeNode>())
    }

    /// タグが `tag` の行の番号（作った順）。テストが、読んだ章の要素を取り出す。
    #[cfg(test)]
    pub(crate) fn ids_for_test(&self, tag: &str) -> Vec<ElemId> {
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, r)| r.elem.tag == tag)
            .map(|(i, _)| ElemId(i as u32))
            .collect()
    }

    /// 最初に見つかる、タグが `tag` の要素（テストが、読んだ章の要素を取り出す）。
    #[cfg(test)]
    pub(crate) fn find_for_test(&self, tag: &str) -> Option<ElemRef> {
        self.rows
            .iter()
            .map(|r| &r.elem)
            .find(|e| e.tag == tag)
            .cloned()
    }

    pub(crate) fn get(&self, id: ElemId) -> &ElemRef {
        &self.rows[id.index()].elem
    }

    /// 行 `leaf` までの鎖。
    pub(crate) fn chain(&self, leaf: ElemId) -> ElemChain<'_> {
        ElemChain { table: self, leaf }
    }

    /// 表が確保する文字列と属性の入れ物のおよその大きさ（バイト）。
    #[cfg(test)]
    pub(crate) fn heap_bytes(&self) -> usize {
        self.heap
    }
}

#[cfg(test)]
thread_local! {
    static TEST_MAX_ROWS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// 根から `leaf` までの要素の鎖（`leaf` を含む）。
#[derive(Clone, Copy)]
pub struct ElemChain<'a> {
    table: &'a ElemTable,
    leaf: ElemId,
}

impl<'a> ElemChain<'a> {
    pub(crate) fn len(&self) -> usize {
        self.table.rows[self.leaf.index()].len as usize
    }

    /// 根から末尾へ、行の番号を並べる。
    pub(crate) fn ids(&self) -> Vec<ElemId> {
        let mut out = vec![self.leaf; self.len()];
        let mut id = self.leaf;
        for slot in out.iter_mut().rev() {
            *slot = id;
            match self.table.rows[id.index()].parent() {
                Some(p) => id = p,
                None => break,
            }
        }
        out
    }

    /// 根から末尾へ、要素を並べる。照合の関数が取る形。呼び出しごとに 1 度だけ広げる。
    pub(crate) fn refs(&self) -> Vec<&'a ElemRef> {
        self.ids()
            .into_iter()
            .map(|id| &self.table.rows[id.index()].elem)
            .collect()
    }

    pub(crate) fn any(&self, mut f: impl FnMut(&ElemRef) -> bool) -> bool {
        let mut id = Some(self.leaf);
        while let Some(i) = id {
            let row = &self.table.rows[i.index()];
            if f(&row.elem) {
                return true;
            }
            id = row.parent();
        }
        false
    }

    pub(crate) fn root(&self) -> &'a ElemRef {
        let mut id = self.leaf;
        while let Some(p) = self.table.rows[id.index()].parent() {
            id = p;
        }
        &self.table.rows[id.index()].elem
    }

    #[cfg(test)]
    pub(crate) fn to_vec(self) -> Vec<ElemRef> {
        self.refs().into_iter().cloned().collect()
    }
}

/// Style/link context of an inline: the ancestor chain from `body`
/// down to the inline element itself, plus the enclosing link target.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct InlineContext {
    /// The element the inline sits in: the end of its ancestor chain in the chapter's [`ElemTable`].
    pub elem: ElemId,
    /// Enclosing `<a href>`, resolved to an archive path (+ `#fragment`)
    /// for in-book targets, raw for external ones.
    pub link: Option<String>,
}

impl InlineContext {
    /// True when any element on the chain carries `class`.
    pub(crate) fn has_class(&self, table: &ElemTable, class: &str) -> bool {
        table.chain(self.elem).any(|e| e.has_class(class))
    }

    /// True when any element on the chain declares the
    /// `epub:type` value (e.g. `footnote`, `noteref`).
    pub(crate) fn has_epub_type(&self, table: &ElemTable, value: &str) -> bool {
        table.chain(self.elem).any(|e| e.has_epub_type(value))
    }
}

/// Inline content extracted from XHTML.
///
/// `char_offset` is the offset in the chapter's plain text
/// ([`chapter_plain_text`]) where this inline starts. Plain text
/// excludes ruby readings (`rt`/`rp`), image alt text and markup;
/// blocks are separated by one `\n`, `<br>` counts as one `\n`, and
/// `\n`/`\r`/`\t` inside text are dropped.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Inline {
    Text {
        text: String,
        ctx: InlineContext,
        char_offset: usize,
    },
    Ruby {
        base: String,
        rt: String,
        ctx: InlineContext,
        char_offset: usize,
    },
    /// `<img>`; `src` is resolved to an archive path keying
    /// [`Book::images`].
    Image {
        src: String,
        alt: String,
        ctx: InlineContext,
        char_offset: usize,
    },
    /// Inline MathML. `markup` is the raw `<math>` element for
    /// typesetting; `text` is the flattened approximation that
    /// plain text, search and offsets are based on (unchanged
    /// from the text-only handling). When the author supplied
    /// `alttext`, that text is used as a plain Text inline
    /// instead and no Math inline is produced.
    Math {
        markup: String,
        text: String,
        ctx: InlineContext,
        char_offset: usize,
    },
    /// Inline `<svg>` element; `markup` is the raw SVG document.
    Svg {
        markup: String,
        ctx: InlineContext,
        char_offset: usize,
    },
    Break {
        char_offset: usize,
    },
    /// End of a table cell (`</td>`/`</th>`). Counts as one
    /// full-width space in plain text, like the separator it
    /// replaces, so offsets are unchanged.
    CellEnd {
        ctx: InlineContext,
        char_offset: usize,
    },
}

impl Inline {
    pub fn char_offset(&self) -> usize {
        match self {
            Inline::Text { char_offset, .. }
            | Inline::Ruby { char_offset, .. }
            | Inline::Image { char_offset, .. }
            | Inline::Math { char_offset, .. }
            | Inline::Svg { char_offset, .. }
            | Inline::Break { char_offset }
            | Inline::CellEnd { char_offset, .. } => *char_offset,
        }
    }

    /// Number of plain-text characters this inline contributes.
    pub fn char_len(&self) -> usize {
        match self {
            Inline::Text { text, .. } | Inline::Math { text, .. } => plain_char_count(text),
            Inline::Ruby { base, .. } => plain_char_count(base),
            Inline::Image { .. } | Inline::Svg { .. } => 0,
            Inline::Break { .. } | Inline::CellEnd { .. } => 1,
        }
    }
}

/// The empty text an `<hr>` leaves in its block (see `parse_chapter`).
pub(crate) fn is_rule_mark(elems: &ElemTable, inline: &Inline) -> bool {
    matches!(inline, Inline::Text { text, ctx, .. }
        if text.is_empty() && elems.get(ctx.elem).tag == "hr")
}

/// A text of only collapsible white space (space, tab, line feed, form feed, carriage
/// return). No-break and ideographic spaces are not collapsible: they are characters
/// of their own, so a block holding only those is a blank line, not an empty block.
fn is_collapsible_blank(text: &str) -> bool {
    text.chars().all(|c| c.is_ascii_whitespace())
}

/// 改行しない空白と全角空白（と、まとまる空白）だけの段落。空行として組むが、字を数えず、
/// 区切りの 1 字も足さない（`hr` の印と同じ。位置は次の字に寄せる）ので、保存した位置が動かない。
/// `<br/>` を含む段落は、今までどおり字として数える。
pub(crate) fn is_blank_line_block(inlines: &[Inline]) -> bool {
    inlines
        .iter()
        .any(|i| matches!(i, Inline::Text { text, .. } if !is_collapsible_blank(text)))
        && inlines.iter().all(|i| {
            matches!(i, Inline::Text { text, .. }
                if text.chars().all(|c| c.is_ascii_whitespace() || matches!(c, '\u{a0}' | '\u{3000}')))
        })
}

pub(crate) fn is_blank_text(inline: &Inline) -> bool {
    matches!(inline, Inline::Text { text, .. } if is_collapsible_blank(text))
}

/// Characters counted in plain text: everything except `\n`/`\r`/`\t`.
pub fn plain_char_count(s: &str) -> usize {
    s.chars()
        .filter(|c| !matches!(c, '\n' | '\r' | '\t'))
        .count()
}

pub(crate) fn plain_text_of(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, '\n' | '\r' | '\t'))
        .collect()
}

/// A block (paragraph-ish unit) of inline content.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Block {
    /// Lower-cased tag name (`p`, `h1`, `div`, ...; `body` for loose text).
    /// `hr` is a thematic break between blocks: its one inline is an empty
    /// text, so the block adds no character to the chapter text.
    pub tag: String,
    pub class: Option<String>,
    /// The end of the ancestor chain (including this block element) in the chapter's
    /// [`ElemTable`], for CSS matching and inheritance.
    pub elem: ElemId,
    pub inlines: Vec<Inline>,
}

impl Block {
    /// `epub:type` declared on the block element itself.
    pub(crate) fn epub_type<'a>(&self, table: &'a ElemTable) -> Option<&'a str> {
        table.get(self.elem).epub_type()
    }

    pub fn is_heading(&self) -> bool {
        matches!(
            self.tag.as_str(),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "doctitle" | "covertitle" | "bridgehead"
        )
    }
}

pub(crate) fn decode_entities(s: &str) -> String {
    // Only the five predefined entities and numeric references
    // are expanded; unknown entities (including any defined by a
    // DOCTYPE internal subset) stay literal, so entity-expansion
    // attacks (billion laughs) and XXE have no foothold. The
    // ';' search is windowed: an unbounded scan per '&' would be
    // quadratic on crafted text like "&&&&...&;".
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        let mut window = tail.len().min(34);
        while !tail.is_char_boundary(window) {
            window -= 1;
        }
        let Some(end) = tail[..window].find(';') else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..end];
        match entity {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            "nbsp" => out.push('\u{00a0}'),
            _ => {
                let code = entity
                    .strip_prefix("#x")
                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                    .or_else(|| entity.strip_prefix('#').and_then(|d| d.parse().ok()));
                match code.and_then(char::from_u32) {
                    Some(c) => out.push(c),
                    None => out.push_str(&tail[..=end]),
                }
            }
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Parse a `colspan`/`rowspan` attribute (1 when absent/invalid).
pub(crate) fn span_attr(tag: &str, name: &str) -> usize {
    tag_attr(tag, name)
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n >= 1)
        .unwrap_or(1)
        .min(64)
}

pub(crate) const BLOCK_TAGS: &[&str] = &[
    "p",
    "div",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "li",
    "blockquote",
    "section",
    "article",
    // Footnote bodies live in <aside epub:type="footnote">; treating
    // it as a block keeps its anchor on its own content.
    "aside",
    "tr",
    "dt",
    "dd",
    "figcaption",
    "pre",
    // DAISY DTBook structure.
    "level1",
    "level2",
    "level3",
    "level4",
    "level5",
    "level6",
    "sidebar",
    "note",
    "epigraph",
    "poem",
    "linegroup",
    "line",
    "list",
    "annotation",
    "author",
    "byline",
    "dateline",
    "docauthor",
    "doctitle",
    "covertitle",
    "bridgehead",
    "caption",
    "figure",
    "details",
    "summary",
    "header",
    "footer",
    "main",
    "nav",
    "address",
    "fieldset",
    "form",
    "hgroup",
    "search",
    "dl",
    "ol",
    "ul",
    "table",
    "prodnote",
    "imggroup",
];
pub(crate) const SKIP_TAGS: &[&str] = &["head", "style", "script", "title"];

/// Attribute values longer than this are truncated (a crafted
/// 30 MiB `style`/`class` attribute must not become one huge string
/// in the element table or be re-parsed per element).
pub(crate) const MAX_ATTR_VALUE_BYTES: usize = 8192;
/// Element nesting deeper than this is flattened: every block and inline
/// walks its chain of ancestors (once per block for the style lookup and the
/// selector matching), and the open-element stack grows with the depth, so
/// unbounded depth is a CPU amplifier proportional to depth × blocks.
pub(crate) const MAX_ELEMENT_DEPTH: usize = 256;
/// 上限を超えたあとの表の行で、文字列がこのバイト数を超える要素は、属性を落として作る。
pub(crate) const HEAVY_ELEMENT_HEAP_BYTES: usize = 1024;
/// Blocks + inlines per chapter. A chapter of nothing but
/// `<br>` would otherwise mint millions of layout items/pages.
pub(crate) const MAX_CHAPTER_NODES: usize = 1_000_000;
pub(crate) const MAX_ANCHORS: usize = 10_000;

/// Read an attribute value out of a raw tag body like `img src="a.png"`.
pub(crate) fn tag_attr(tag: &str, name: &str) -> Option<String> {
    for quote in ['"', '\''] {
        let pat = format!("{name}={quote}");
        if let Some(pos) = tag.find(&pat) {
            let rest = &tag[pos + pat.len()..];
            if let Some(end) = rest.find(quote) {
                let mut value = &rest[..end];
                if value.len() > MAX_ATTR_VALUE_BYTES {
                    value = &value[..value.floor_char_boundary(MAX_ATTR_VALUE_BYTES)];
                }
                return Some(decode_entities(value));
            }
        }
    }
    None
}

/// Split a raw tag body into (prefix, local name), lowercased.
/// `epub:switch` -> (`Some("epub")`, `"switch"`); hyphenated
/// custom-element names keep their hyphens.
pub(crate) fn tag_qname(tag: &str) -> (Option<String>, String) {
    let qname: String = tag
        .trim_start_matches('/')
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
        .collect::<String>()
        .to_ascii_lowercase();
    match qname.split_once(':') {
        Some((prefix, local)) => (Some(prefix.to_string()), local.to_string()),
        None => (None, qname),
    }
}

/// Local name of a raw tag body (see [`tag_qname`]).
pub(crate) fn tag_local_name(tag: &str) -> String {
    tag_qname(tag).1
}

pub(crate) const EPUB_OPS_NS: &str = "http://www.idpf.org/2007/ops";
/// Namespaces whose content this core can render, for
/// `epub:case required-namespace` selection.
pub(crate) const SUPPORTED_SWITCH_NS: &[&str] = &[
    "http://www.w3.org/1999/xhtml",
    "http://www.w3.org/2000/svg",
    "http://www.w3.org/1998/math/mathml",
    EPUB_OPS_NS,
];

/// Byte index of the `>` ending the tag that starts at
/// `tail[0] == '<'`, honouring quoted attribute values.
pub(crate) fn tag_end(tail: &str) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (i, c) in tail.char_indices() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                }
            }
            None => match c {
                '"' | '\'' => quote = Some(c),
                '>' => return Some(i),
                _ => {}
            },
        }
    }
    None
}

/// Elements whose start tag is followed by a newline that the HTML
/// parser drops (HTML Standard, "tree construction": `pre`,
/// `listing` and `textarea`).
pub(crate) fn starts_preformatted(name: &str) -> bool {
    matches!(name, "pre" | "listing" | "textarea")
}

/// `text` without one leading newline (`\r\n`, `\n` or `\r`), the
/// one a browser drops right after a `pre` start tag.
pub(crate) fn without_leading_newline(text: String) -> String {
    let skip = if text.starts_with("\r\n") {
        2
    } else if text.starts_with(['\n', '\r']) {
        1
    } else {
        0
    };
    if skip == 0 {
        text
    } else {
        text[skip..].to_string()
    }
}

/// Byte length of the HTML comment that starts at `tail[0]`
/// (`<!--` ...), or `None` when `tail` does not start a comment.
/// The end follows the HTML tokenizer: the first `-->` or `--!>`,
/// and `<!-->` / `<!--->` close at once. A comment that is never
/// closed runs to the end of `tail`, as it does in a browser. A
/// `>` inside the comment does not end it, so text like
/// `<!-- a > b -->` must not be read as a tag.
pub(crate) fn html_comment_len(tail: &str) -> Option<usize> {
    let body = tail.strip_prefix("<!--")?;
    if body.starts_with('>') {
        return Some(5);
    }
    if body.starts_with("->") {
        return Some(6);
    }
    let bytes = body.as_bytes();
    let mut i = 0usize;
    while let Some(dash) = body[i..].find("--") {
        let at = i + dash;
        match bytes.get(at + 2) {
            Some(b'>') => return Some(4 + at + 3),
            Some(b'!') if bytes.get(at + 3) == Some(&b'>') => return Some(4 + at + 4),
            // `--->`: the second and third dashes close the comment.
            Some(b'-') => i = at + 1,
            _ => i = at + 2,
        }
    }
    Some(tail.len())
}

/// Byte index of the first `needle` in `haystack`, ignoring ASCII
/// case. `needle` must be lowercase ASCII.
pub(crate) fn find_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    (0..=h.len() - n.len()).find(|&i| h[i..i + n.len()].eq_ignore_ascii_case(n))
}

/// Drop HTML comments so that a `>` inside one cannot end a
/// "tag" early and leak the rest of the comment into the text.
/// Text inside `script` / `style` and CDATA sections is left as
/// it is, because `<!--` there is not a comment start for the
/// scanners that skip them.
pub(crate) fn strip_html_comments(xhtml: &str) -> std::borrow::Cow<'_, str> {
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
pub(crate) fn qname_element_span(tail: &str, qname: &str) -> Option<usize> {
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
pub(crate) fn element_inner(markup: &str) -> &str {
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
pub(crate) fn switch_branch(markup: &str) -> String {
    let inner = element_inner(markup);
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
            let Some(span) = qname_element_span(tail, &qname) else {
                break;
            };
            let branch = &tail[..span];
            if local == "default" {
                if default.is_none() {
                    default = Some(element_inner(branch).to_string());
                }
            } else {
                let required = tag_attr(tag, "required-namespace")
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if SUPPORTED_SWITCH_NS.contains(&required.trim()) {
                    return element_inner(branch).to_string();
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
pub(crate) fn strip_inert_markup(xhtml: &str, depth: usize) -> String {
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
            if let Some(span) = qname_element_span(tail, &qname) {
                if epub {
                    let branch = switch_branch(&tail[..span]);
                    out.push_str(&strip_inert_markup(&branch, depth + 1));
                }
                // <template> content is inert: dropped whole.
                rest = &tail[span..];
                continue;
            }
        }
        if epub && local == "trigger" {
            if !closing && !self_closing {
                if let Some(span) = qname_element_span(tail, "epub:trigger") {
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

/// Pick an image URL from a `srcset` value: the widest `w`
/// candidate, else the densest `x` candidate (capped at 2x so
/// a 4x asset does not crowd out the page), else the first.
/// Data URIs (which contain commas) are kept whole.
pub(crate) fn srcset_pick(srcset: &str) -> Option<String> {
    let mut best: Option<(f64, String)> = None;
    let mut rest = srcset.trim();
    while !rest.is_empty() {
        // URL: up to whitespace. A trailing comma on a bare URL
        // (no descriptors) is the candidate separator.
        let url_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let mut url = &rest[..url_end];
        let mut after = &rest[url_end..];
        let mut score = 1.0f64;
        if let Some(stripped) = url.strip_suffix(',') {
            if !url.starts_with("data:") {
                url = stripped;
            }
        } else {
            // Descriptors up to the next comma.
            let desc_end = after.find(',').unwrap_or(after.len());
            for token in after[..desc_end].split_whitespace() {
                if let Some(w) = token.strip_suffix('w') {
                    if let Ok(w) = w.parse::<f64>() {
                        score = w;
                    }
                } else if let Some(x) = token.strip_suffix('x') {
                    if let Ok(x) = x.parse::<f64>() {
                        score = x.min(2.0) * 1000.0;
                    }
                }
            }
            after = &after[desc_end..];
        }
        if !url.is_empty() && best.as_ref().is_none_or(|(s, _)| score > *s) {
            best = Some((score, url.to_string()));
        }
        rest = after.trim_start_matches([',', ' ', '\t', '\n', '\r']);
    }
    best.map(|(_, url)| url)
}

/// Byte index just past the closing tag matching the element
/// that starts at `tail[0]` (`<name ...>`), counting nested
/// elements of the same name. Nested `<svg>` (a badge inside a
/// figure) and `<math>` inside annotation-xml used to end the
/// capture at the inner close tag, truncating the markup and
/// leaking the remainder into the body text. Depth is capped;
/// unbalanced markup returns None.
pub(crate) fn element_end(tail: &str, name: &str) -> Option<usize> {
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

/// A parsed chapter: blocks plus derived plain text and anchors.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ParsedChapter {
    pub blocks: Vec<Block>,
    /// The elements that blocks and inlines point at (see [`ElemId`]).
    pub elems: ElemTable,
    /// Plain text of the chapter (see [`Inline`] for the counting
    /// rules). Inline `char_offset`s index into this string by char.
    pub plain_text: String,
    /// Element `id` -> char offset in `plain_text`.
    pub anchors: HashMap<String, usize>,
    /// Elements carrying `epub:type`, in document order.
    #[cfg_attr(
        not(test),
        allow(
            dead_code,
            reason = "only the tests read it since the module became private"
        )
    )]
    pub semantics: Vec<SemanticEntry>,
}

/// One `epub:type`-annotated element in a chapter.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct SemanticEntry {
    /// The `epub:type` values (`chapter`, `footnote`, ...).
    pub types: Vec<String>,
    /// Tag name of the element (`section`, `aside`, ...).
    pub tag: String,
    /// The `id` attribute, if any.
    pub id: Option<String>,
    /// Char offset where the element starts in the plain text.
    pub char_offset: CharOffset,
}

/// Flatten MathML to a text approximation so formulae are not
/// dropped: `alttext` wins when present; otherwise text nodes in
/// document order with `/` for fractions, `^`/`_` for super/
/// subscripts and `√` for roots. This is deliberately not a
/// math typesetter (see README).
pub(crate) fn mathml_to_text(markup: &str) -> String {
    if let Some(alt) = tag_attr(markup, "alttext") {
        if !alt.trim().is_empty() {
            return alt;
        }
    }
    let mut out = String::new();
    // (tag, element children seen)
    let mut stack: Vec<(String, usize, String)> = Vec::new();
    // Inside mphantom / annotation / annotation-xml the content
    // is not rendered (phantom reserves space only; annotations
    // duplicate the presentation), so it must not enter the
    // plain text either.
    let mut hidden_depth = 0usize;
    let mut rest = markup;
    while let Some(lt) = rest.find('<') {
        let (text, tail) = rest.split_at(lt);
        if hidden_depth == 0 {
            let text = decode_entities(text);
            if !text.trim().is_empty() {
                out.push_str(text.trim());
            }
        }
        let Some(gt) = tail.find('>') else { break };
        let tag = &tail[1..gt];
        rest = &tail[gt + 1..];
        let closing = tag.starts_with('/');
        let self_closing = tag.ends_with('/');
        let name = tag_local_name(tag);
        if closing {
            if matches!(name.as_str(), "mphantom" | "annotation" | "annotation-xml")
                && hidden_depth > 0
            {
                hidden_depth -= 1;
            }
            let close_text = stack
                .iter()
                .rposition(|(t, _, _)| *t == name)
                .map(|pos| stack[pos].2.clone());
            if let Some(pos) = stack.iter().rposition(|(t, _, _)| *t == name) {
                stack.truncate(pos);
            }
            if hidden_depth == 0 {
                match name.as_str() {
                    "msqrt" | "mroot" => out.push(')'),
                    "mfenced" => out.push_str(close_text.as_deref().unwrap_or(")")),
                    "mtable" => out.push(']'),
                    "mtr" | "mlabeledtr" => out.push(';'),
                    _ => {}
                }
            }
            continue;
        }
        if matches!(name.as_str(), "mphantom" | "annotation" | "annotation-xml") && !self_closing {
            hidden_depth += 1;
        }
        if hidden_depth > 0 {
            if !self_closing && stack.len() < MAX_ELEMENT_DEPTH {
                stack.push((name, 0, String::new()));
            }
            continue;
        }
        // Separators before the 2nd/3rd element child of the
        // script/fraction/table constructs, so the flattened
        // text keeps the structure searchable: a/b, x^2, x_i,
        // x_i^2, sum_(i=0)^(n), matrix cells a,b;c,d.
        if let Some((parent, count, _)) = stack.last_mut() {
            if *count >= 1 {
                match (parent.as_str(), *count) {
                    ("mfrac", 1) => out.push('/'),
                    ("msup" | "mover", 1) => out.push('^'),
                    ("msub" | "munder", 1) => out.push('_'),
                    ("msubsup" | "munderover", 1) => out.push('_'),
                    ("msubsup" | "munderover", 2) => out.push('^'),
                    ("mroot", 1) => out.push_str(")^("),
                    ("mtd", _) => {}
                    ("mtr" | "mlabeledtr", _) => out.push(','),
                    _ => {}
                }
            }
            *count += 1;
        }
        let mut close_text = String::new();
        match name.as_str() {
            "msqrt" | "mroot" => out.push_str("√("),
            "mfenced" => {
                let open = tag_attr(tag, "open").unwrap_or_else(|| "(".to_string());
                close_text = tag_attr(tag, "close").unwrap_or_else(|| match open.as_str() {
                    "[" => "]".to_string(),
                    "{" => "}".to_string(),
                    _ => ")".to_string(),
                });
                out.push_str(&open);
            }
            "mtable" => out.push('['),
            "mspace" => out.push(' '),
            _ => {}
        }
        if name == "mfenced" && self_closing {
            out.push_str(&close_text);
        }
        if !self_closing && stack.len() < MAX_ELEMENT_DEPTH {
            stack.push((name, 0, close_text));
        }
        if out.len() > 64 * 1024 {
            break;
        }
    }
    out
}

/// Plain text of one chapter, for search and position anchoring.
pub fn chapter_plain_text(chapter: &Chapter) -> String {
    crate::book::guarded_default(|| {
        #[cfg(test)]
        fault::check("content");
        parse_chapter_inner(
            &chapter.xhtml,
            &chapter.href,
            ParseChapterOpts {
                relations: None,
                build_plain_text: true,
                build_semantics: false,
                build_blocks: false,
            },
        )
        .plain_text
    })
}

/// Extract blocks of inline content (text, ruby, images) from an XHTML
/// document. `chapter_href` is the archive path of the document, used to
/// resolve relative image sources. Deliberately minimal: no nested-block
/// layout; block tags simply delimit blocks and carry tag/class for CSS.
#[cfg(test)]
pub fn parse_blocks(xhtml: &str, chapter_href: &str) -> Vec<Block> {
    crate::book::guarded_default(|| parse_chapter(xhtml, chapter_href).blocks)
}

/// 根の要素（`html`）の属性のうち、言語（`xml:lang`・`lang`）だけ。根の行はほかの属性を持たないので、
/// 言語だけを足す。要素の言語が漢字の字形を選ぶ道（`ElemRef::attrs`）は、根の要素にも通る。
fn root_language_attrs(tag: &str) -> Vec<(String, String)> {
    parse_attrs(tag)
        .into_iter()
        .filter(|(name, _)| name == "lang" || name == "xml:lang")
        .collect()
}

/// Parse all attributes out of a raw tag body (capped).
pub(crate) fn parse_attrs(tag: &str) -> Vec<(String, String)> {
    let mut attrs = Vec::new();
    let bytes = tag.as_bytes();
    let mut i = 0usize;
    // Skip the tag name.
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'/' {
        i += 1;
    }
    while i < bytes.len() && attrs.len() < 32 {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
        {
            i += 1;
        }
        if start == i {
            i += 1;
            continue;
        }
        let name = tag[start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let quote = bytes[i];
                i += 1;
                let vstart = i;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                value = tag[vstart..i.min(tag.len())].to_string();
                i = (i + 1).min(bytes.len());
            } else {
                let vstart = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'/' {
                    i += 1;
                }
                value = tag[vstart..i].to_string();
            }
        }
        truncate_to_char_boundary(&mut value, MAX_ATTR_VALUE_BYTES);
        attrs.push((name, decode_entities(&value)));
    }
    attrs
}

/// `xmlns` / `xmlns:prefix` declarations in an attribute list
/// as (prefix, URI) pairs; the default namespace has prefix "".
pub(crate) fn xmlns_decls(attrs: &[(String, String)]) -> Vec<(String, String)> {
    attrs
        .iter()
        .filter_map(|(k, v)| {
            if k == "xmlns" {
                Some((String::new(), v.clone()))
            } else {
                k.strip_prefix("xmlns:")
                    .map(|pre| (pre.to_string(), v.clone()))
            }
        })
        .take(32)
        .collect()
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
pub(crate) fn element_tree(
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
            if let Some(end) = element_end(tail, &name) {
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

#[derive(Clone, Copy)]
pub(crate) struct ParseChapterOpts {
    relations: Option<crate::css::SelectorRelations>,
    build_plain_text: bool,
    build_semantics: bool,
    build_blocks: bool,
}

/// 組版用にブロックと章内アンカーだけを抽出する。
/// スタイルシートが要求する要素関係だけを構築し、本文文字列や意味情報の生成を省く。
pub(crate) fn parse_blocks_for_layout(
    xhtml: &str,
    chapter_href: &str,
    relations: crate::css::SelectorRelations,
) -> (Vec<Block>, ElemTable, HashMap<String, usize>) {
    let parsed = parse_chapter_inner(
        xhtml,
        chapter_href,
        ParseChapterOpts {
            relations: Some(relations),
            build_plain_text: false,
            build_semantics: false,
            build_blocks: true,
        },
    );
    (parsed.blocks, parsed.elems, parsed.anchors)
}

/// 章内の `id -> 文字位置` 対応だけを抽出する。
/// 要素の親子・兄弟メタデータやインライン経路の複製を省き、リンク先の解決
/// （組版の章内リンク、本を開くときの目次とメディアオーバーレイ）を高速化する。
/// 返す文字位置は `parse_chapter` の `anchors` と同じ。
pub(crate) fn parse_chapter_anchors(xhtml: &str, chapter_href: &str) -> HashMap<String, usize> {
    parse_chapter_inner(
        xhtml,
        chapter_href,
        ParseChapterOpts {
            relations: None,
            build_plain_text: false,
            build_semantics: false,
            build_blocks: false,
        },
    )
    .anchors
}

/// Like [`parse_blocks`], plus plain text and `id` anchors.
#[cfg_attr(
    not(test),
    allow(
        dead_code,
        reason = "呼び手は関係なしの読みに替えた。全部の関係を作る読みはテストが使う"
    )
)]
pub fn parse_chapter(xhtml: &str, chapter_href: &str) -> ParsedChapter {
    crate::book::guarded(
        || ParsedChapter {
            blocks: Vec::new(),
            elems: ElemTable::default(),
            plain_text: String::new(),
            anchors: HashMap::new(),
            semantics: Vec::new(),
        },
        || {
            parse_chapter_inner(
                xhtml,
                chapter_href,
                ParseChapterOpts {
                    relations: Some(crate::css::SelectorRelations::all()),
                    build_plain_text: true,
                    build_semantics: true,
                    build_blocks: true,
                },
            )
        },
    )
}

/// 兄弟・子孫の一覧を作らない `parse_chapter`。
/// 本文・ブロック・意味の印・アンカーは `parse_chapter` と同じで、要素の関係
/// （前・次の兄弟、子、子孫、後ろの兄弟）だけが引けなくなる。CSS を照合しない呼び手が使う。
pub(crate) fn parse_chapter_without_relations(xhtml: &str, chapter_href: &str) -> ParsedChapter {
    crate::book::guarded(
        || ParsedChapter {
            blocks: Vec::new(),
            elems: ElemTable::default(),
            plain_text: String::new(),
            anchors: HashMap::new(),
            semantics: Vec::new(),
        },
        || {
            parse_chapter_inner(
                xhtml,
                chapter_href,
                ParseChapterOpts {
                    relations: Some(crate::css::SelectorRelations::default()),
                    build_plain_text: true,
                    build_semantics: true,
                    build_blocks: true,
                },
            )
        },
    )
}

/// `<html>` を読み直すときの作り直しの予算。1 章の合計で、行の数（新しい根の行を含む）と、
/// 写す行の文字列のバイト数。ふつうの章の `<html>` は 1 度か 2 度で、深さ 256 でも 16 回ほどの
/// 作り直しが収まる大きさにしてある。小さい入力から大きな確保が起きないよう、章の節の数の上限や
/// 表の文字列の上限（`ElemTable::MAX_HEAP_BYTES`）とは別に、小さく置く。
pub(crate) const HTML_REBUILD_MAX_ROWS: usize = 4096;
pub(crate) const HTML_REBUILD_MAX_HEAP_BYTES: usize = 4 << 20;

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

pub(crate) fn parse_chapter_inner(
    xhtml: &str,
    chapter_href: &str,
    opts: ParseChapterOpts,
) -> ParsedChapter {
    #[cfg(test)]
    fault::check("content");
    // epub:switch branch selection, epub:trigger and
    // <template> removal happen before both passes so their
    // element sequences stay aligned.
    let uncommented = strip_html_comments(xhtml);
    let cleaned = strip_inert_markup(&uncommented, 0);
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
        .map(|rel| element_tree(xhtml, rel, &mut interner));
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
            if let Some(end) = element_end(tail, "math") {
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
            if let Some(end) = element_end(tail, "svg") {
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

/// Resolve an `<a href>` against the chapter: in-book targets become
/// archive paths with the fragment kept; allowed external URLs
/// (http/https/mailto/tel) stay raw. Dangerous schemes
/// (`javascript:`, `data:`, `file:`, `vbscript:`, obfuscated
/// variants included) resolve to an empty string, which callers
/// treat as "no link".
pub fn resolve_link(chapter_href: &str, href: &str) -> String {
    let href = href.trim();
    match url_scheme(href) {
        Some(scheme) if scheme_allowed(&scheme) => return href.to_string(),
        Some(_) => return String::new(),
        None => {}
    }
    match href.split_once('#') {
        Some((path, frag)) if !path.is_empty() => {
            format!("{}#{}", resolve(chapter_href, path), percent_decode(frag))
        }
        Some((_, frag)) => format!("{}#{}", chapter_href, percent_decode(frag)),
        None => resolve(chapter_href, href),
    }
}
