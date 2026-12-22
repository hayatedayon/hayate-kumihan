//! Chapter markup: XHTML into blocks and inlines.

use std::collections::HashMap;
use std::sync::Arc;

use crate::book::*;
use crate::location::CharOffset;

/// One element on the ancestor chain of a block or inline, kept for
/// CSS selector matching (descendant/child combinators, inheritance).
/// Flat summary of a related element (sibling/child/descendant),
/// kept for `:has()`, sibling combinators and structural
/// pseudo-classes without retaining the whole DOM.
#[derive(Debug, Clone, Eq, Default)]
#[non_exhaustive]
pub struct ElemSummary {
    pub tag: String,
    /// Namespace URI of the element (`None` = no namespace),
    /// resolved from in-scope `xmlns` declarations. CSS
    /// namespace selectors (`ns|tag`) match against this.
    pub namespace: Option<String>,
    /// Prefixed attributes as (qualified name, namespace URI),
    /// for CSS attribute namespace selectors (`[ns|attr]`).
    /// Unprefixed attributes are in no namespace and absent here.
    pub attr_namespaces: Vec<(String, String)>,
    /// Parent element summary, for `:has()` complex selectors
    /// (the intermediate ancestors between the `:has` element
    /// and a candidate descendant). `None` at the root.
    pub parent: Option<Arc<ElemSummary>>,
    /// Depth in the element tree (root element = 0).
    pub depth: usize,
    /// Previous element siblings (capped, shared), so sibling
    /// combinators work for `:has()` candidates too.
    pub prev_siblings: Arc<[Arc<ElemSummary>]>,
    pub class: Option<String>,
    pub id: Option<String>,
    pub attrs: Vec<(String, String)>,
    pub sibling_index: usize,
    pub sibling_count: usize,
    pub type_index: usize,
    pub type_count: usize,
    pub is_empty: bool,
}

impl Drop for ElemSummary {
    fn drop(&mut self) {
        // Parent and previous-sibling chains must not drop
        // recursively: a crafted document with thousands of
        // siblings (or deep nesting) would overflow the stack
        // when the last reference to the chain head goes away.
        // Unwind iteratively while uniquely owned; shared
        // summaries are left to their other owners.
        let mut work: Vec<Arc<ElemSummary>> = Vec::new();
        if let Some(parent) = self.parent.take() {
            work.push(parent);
        }
        let prev = std::mem::replace(&mut self.prev_siblings, Arc::from([]));
        work.extend(prev.iter().cloned());
        drop(prev);
        while let Some(arc) = work.pop() {
            if let Ok(mut node) = Arc::try_unwrap(arc) {
                if let Some(parent) = node.parent.take() {
                    work.push(parent);
                }
                let prev = std::mem::replace(&mut node.prev_siblings, Arc::from([]));
                work.extend(prev.iter().cloned());
                drop(prev);
                // `node` drops here with both chains detached.
            }
        }
    }
}

impl PartialEq for ElemSummary {
    fn eq(&self, other: &Self) -> bool {
        // Shallow comparison plus identity of the shared
        // parent / previous-sibling summaries. Deep comparison
        // would recurse through the whole tree for every style
        // cache lookup; identity is exact within one chapter
        // parse, where summaries are shared Arcs.
        self.tag == other.tag
            && self.namespace == other.namespace
            && self.attr_namespaces == other.attr_namespaces
            && self.depth == other.depth
            && self.class == other.class
            && self.id == other.id
            && self.attrs == other.attrs
            && self.sibling_index == other.sibling_index
            && self.sibling_count == other.sibling_count
            && self.type_index == other.type_index
            && self.type_count == other.type_count
            && self.is_empty == other.is_empty
            && match (&self.parent, &other.parent) {
                (None, None) => true,
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                _ => false,
            }
            && (Arc::ptr_eq(&self.prev_siblings, &other.prev_siblings)
                || (self.prev_siblings.len() == other.prev_siblings.len()
                    && self
                        .prev_siblings
                        .iter()
                        .zip(other.prev_siblings.iter())
                        .all(|(a, b)| Arc::ptr_eq(a, b))))
    }
}

impl std::hash::Hash for ElemSummary {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        // `parent` is excluded: hashing it would walk the whole
        // ancestor chain for every summary in a sibling /
        // descendant list. Equal summaries still hash equally
        // (the hashed fields are a subset of the compared ones).
        self.tag.hash(state);
        self.namespace.hash(state);
        self.attr_namespaces.hash(state);
        self.depth.hash(state);
        self.class.hash(state);
        self.id.hash(state);
        self.attrs.hash(state);
        self.sibling_index.hash(state);
        self.sibling_count.hash(state);
        self.type_index.hash(state);
        self.type_count.hash(state);
        self.is_empty.hash(state);
    }
}

#[derive(Debug, Clone, Eq, Default)]
#[non_exhaustive]
pub struct ElemRef {
    pub tag: String,
    /// Namespace URI of the element (`None` = no namespace).
    pub namespace: Option<String>,
    /// Prefixed attributes as (qualified name, namespace URI).
    pub attr_namespaces: Vec<(String, String)>,
    /// Depth in the element tree (root element = 0).
    pub depth: usize,
    pub class: Option<String>,
    pub id: Option<String>,
    /// Raw `style` attribute, if any.
    pub style: Option<String>,
    /// Raw `href` attribute (`a` elements only).
    pub href: Option<String>,
    /// `colspan` attribute (`td`/`th` only, default 1).
    pub colspan: usize,
    /// `rowspan` attribute (`td`/`th` only, default 1).
    pub rowspan: usize,
    /// `epub:type` semantic values, space-separated as declared
    /// (`chapter`, `footnote`, `noteref`, ...).
    pub epub_type: Option<String>,
    /// All attributes (lower-cased names, capped count/length),
    /// for attribute selectors and `attr()` in generated content.
    pub attrs: Vec<(String, String)>,
    /// 1-based position among element siblings (0 = unknown).
    pub sibling_index: usize,
    pub sibling_count: usize,
    /// 1-based position among same-tag siblings.
    pub type_index: usize,
    pub type_count: usize,
    /// No element children and no text (`:empty`).
    pub is_empty: bool,
    /// Previous / next element siblings (capped), for `+` / `~`
    /// combinators and `:has(+ ...)` / `:has(~ ...)`.
    pub prev_siblings: Arc<[Arc<ElemSummary>]>,
    pub next_siblings: Arc<[Arc<ElemSummary>]>,
    /// Direct element children (capped), for `:has(> ...)`.
    pub children: Arc<[Arc<ElemSummary>]>,
    /// All descendants in document order (capped), for `:has(...)`.
    pub descendants: Arc<[Arc<ElemSummary>]>,
    /// Following siblings and their descendants in document
    /// order (capped), for `:has(~ ...)` / `:has(+ ...)` with
    /// complex selectors.
    pub following: Arc<[Arc<ElemSummary>]>,
}

pub(crate) fn summary_slice_eq(a: &Arc<[Arc<ElemSummary>]>, b: &Arc<[Arc<ElemSummary>]>) -> bool {
    Arc::ptr_eq(a, b)
        || (a.len() == b.len()
            && a.iter()
                .zip(b.iter())
                .all(|(x, y)| Arc::ptr_eq(x, y) || x == y))
}

impl PartialEq for ElemRef {
    fn eq(&self, other: &Self) -> bool {
        // 同一章の要素は関係スライスの Arc を共有するため、ポインタ比較で O(1) に判定する。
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
            && self.style == other.style
            && self.href == other.href
            && self.epub_type == other.epub_type
            && self.namespace == other.namespace
            && self.attrs == other.attrs
            && self.attr_namespaces == other.attr_namespaces
            && summary_slice_eq(&self.prev_siblings, &other.prev_siblings)
            && summary_slice_eq(&self.next_siblings, &other.next_siblings)
            && summary_slice_eq(&self.children, &other.children)
            && summary_slice_eq(&self.descendants, &other.descendants)
            && summary_slice_eq(&self.following, &other.following)
    }
}

impl std::hash::Hash for ElemRef {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        // 兄弟・子孫の要約リスト本体はハッシュに含めず長さだけを使う。
        // 同一の要素どうしは同じハッシュ値になり、1 回の照会で数百要素を走査しない。
        self.tag.hash(state);
        self.namespace.hash(state);
        self.attr_namespaces.hash(state);
        self.depth.hash(state);
        self.class.hash(state);
        self.id.hash(state);
        self.style.hash(state);
        self.href.hash(state);
        self.colspan.hash(state);
        self.rowspan.hash(state);
        self.epub_type.hash(state);
        self.attrs.hash(state);
        self.sibling_index.hash(state);
        self.sibling_count.hash(state);
        self.type_index.hash(state);
        self.type_count.hash(state);
        self.is_empty.hash(state);
        self.prev_siblings.len().hash(state);
        self.next_siblings.len().hash(state);
        self.children.len().hash(state);
        self.descendants.len().hash(state);
        self.following.len().hash(state);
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
            tag: tag.to_string(),
            colspan: 1,
            rowspan: 1,
            sibling_index: 1,
            sibling_count: 1,
            type_index: 1,
            type_count: 1,
            ..Self::default()
        }
    }
    /// 要素が確保するバイト数のおよその値（`ElemRef` 本体の大きさは含まない）。
    /// 文字列は確保の端数（16 バイト単位）まで、属性の組は入れ物（1 組 48 バイト）まで数える。
    /// 値の空の属性を多く並べても、数えもれが出ない。
    pub(crate) fn heap_bytes(&self) -> usize {
        let opt = |s: &Option<String>| s.as_ref().map_or(0, |s| string_heap_bytes(s));
        let pairs = |v: &[(String, String)]| {
            v.iter()
                .map(|(k, x)| PAIR_BYTES + string_heap_bytes(k) + string_heap_bytes(x))
                .sum::<usize>()
        };
        string_heap_bytes(&self.tag)
            + opt(&self.namespace)
            + opt(&self.class)
            + opt(&self.id)
            + opt(&self.style)
            + opt(&self.href)
            + opt(&self.epub_type)
            + pairs(&self.attr_namespaces)
            + pairs(&self.attrs)
    }

    /// 属性とスタイルを落とし、クラスと `id` を短くした要素。リンク先（`href`）は残す。
    /// 表の文字列の合計が上限を超えたあとで、文字列の大きい要素を行にするときに使う。
    /// `href` は `MAX_ATTR_VALUE_BYTES` で切れていて、その要素の開きタグ自身の文字から取った値。
    /// 1 つの開きタグから行は高々 2 つ（本体と合成の行）なので、残しても、行の `href` の合計は
    /// 入力の長さの 2 倍を超えない。`<html>` の作り直しで写す分は、作り直しの予算が別に抑える。
    /// 残さないと、リンクが効かなくなる。
    fn slimmed(&self) -> ElemRef {
        let short = |s: &Option<String>| {
            s.as_ref().map(|v| {
                let mut v = v.clone();
                crate::book::truncate_to_char_boundary(&mut v, 256);
                v
            })
        };
        ElemRef {
            class: short(&self.class),
            id: short(&self.id),
            style: None,
            epub_type: None,
            attrs: Vec::new(),
            attr_namespaces: Vec::new(),
            ..self.clone()
        }
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
    /// This element as a flat summary.
    /// True when `epub:type` contains `value`.
    pub fn has_epub_type(&self, value: &str) -> bool {
        self.epub_type
            .as_deref()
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

/// 章の要素の表の行の番号。`Block` と `InlineContext` は、祖先の経路を写さずにこの番号を持つ。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct ElemId(u32);

impl ElemId {
    pub(crate) fn index(self) -> usize {
        self.0 as usize
    }
}

/// 表の 1 行。`parent` は「この要素の前に経路にあったもの」（鎖の親）で、DOM の親とは限らない。
#[derive(Debug, Clone)]
struct Row {
    elem: ElemRef,
    parent: Option<ElemId>,
    /// 根からこの行までの鎖の長さ（この行を含む）。
    len: u32,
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
        self.rows.push(Row { elem, parent, len });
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
            match self.table.rows[id.index()].parent {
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
            id = row.parent;
        }
        false
    }

    pub(crate) fn root(&self) -> &'a ElemRef {
        let mut id = self.leaf;
        while let Some(p) = self.table.rows[id.index()].parent {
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
        table.get(self.elem).epub_type.as_deref()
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

pub(crate) struct MetaNode {
    tag: String,
    namespace: Option<String>,
    attr_namespaces: Vec<(String, String)>,
    depth: usize,
    attrs: Vec<(String, String)>,
    parent: Option<usize>,
    children: Vec<usize>,
    has_text: bool,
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
/// `:has()`. Returns one metadata record per opening tag, in
/// the same order `parse_chapter` encounters opening elements
/// (skip-tag contents and math/svg interiors excluded, matching
/// the main parser). All collections are capped: crafted books
/// must not turn selector matching quadratic.
pub(crate) fn element_metadata(xhtml: &str, rel: crate::css::SelectorRelations) -> Vec<ElemRef> {
    const MAX_META_NODES: usize = 200_000;
    let mut nodes: Vec<MetaNode> = Vec::new();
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
                nodes[top].has_text = true;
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
        nodes.push(MetaNode {
            tag: name.clone(),
            namespace,
            attr_namespaces,
            depth: stack.len(),
            attrs,
            parent,
            children: Vec::new(),
            has_text: false,
        });
        if let Some(p) = parent {
            nodes[p].children.push(idx);
        }
        // Math/SVG interiors are consumed whole by the main parser.
        if (name == "math" || name == "svg") && !self_closing {
            if let Some(end) = element_end(tail, &name) {
                // Interior text counts as content for :empty.
                nodes[idx].has_text = end > gt + 2;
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
    let roots: Vec<usize> = nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.parent.is_none())
        .map(|(i, _)| i)
        .collect();
    // Sibling positions precomputed once (a chapter with tens of
    // thousands of siblings must not make this quadratic).
    let mut pos_of = vec![0usize; nodes.len()];
    let mut tpos_of = vec![0usize; nodes.len()];
    let mut tcount_of = vec![0usize; nodes.len()];
    {
        let mut lists: Vec<&[usize]> = vec![&roots];
        for n in &nodes {
            if !n.children.is_empty() {
                lists.push(&n.children);
            }
        }
        for list in lists {
            let mut type_counts: std::collections::HashMap<&str, usize> =
                std::collections::HashMap::new();
            for (pos, &i) in list.iter().enumerate() {
                pos_of[i] = pos;
                let c = type_counts.entry(nodes[i].tag.as_str()).or_insert(0);
                tpos_of[i] = *c;
                *c += 1;
            }
            for &i in list {
                tcount_of[i] = type_counts[nodes[i].tag.as_str()];
            }
        }
    }
    // スタイルシートが兄弟・子孫関係を参照しないときは要約リストの構築を省く。
    if !rel.prev_siblings && !rel.next_siblings && !rel.has_tree {
        let empty: Arc<[Arc<ElemSummary>]> = Arc::from([]);
        let mut out = Vec::with_capacity(nodes.len());
        for (i, n) in nodes.iter().enumerate() {
            let siblings_len = match n.parent {
                Some(p) => nodes[p].children.len(),
                None => roots.len(),
            };
            out.push(ElemRef {
                tag: n.tag.clone(),
                namespace: n.namespace.clone(),
                attr_namespaces: n.attr_namespaces.clone(),
                depth: n.depth,
                attrs: n.attrs.clone(),
                sibling_index: pos_of[i] + 1,
                sibling_count: siblings_len,
                type_index: tpos_of[i] + 1,
                type_count: tcount_of[i],
                is_empty: n.children.is_empty() && !n.has_text,
                prev_siblings: empty.clone(),
                next_siblings: empty.clone(),
                children: empty.clone(),
                descendants: empty.clone(),
                following: empty.clone(),
                ..ElemRef::default()
            });
        }
        return out;
    }
    let empty: Arc<[Arc<ElemSummary>]> = Arc::from([]);
    let need_prev = rel.prev_siblings || rel.has_tree;
    let need_next = rel.next_siblings || rel.has_tree;
    // One shared summary per node: sibling/child/descendant
    // lists hold Arc pointers to these instead of deep copies.
    // Deep copies made a 60k-char chapter allocate ~150 MiB
    // (every paragraph carried up to 256 cloned summaries,
    // cloned again into every block/inline path).
    // Parents are created before children, so each summary can
    // point at its parent summary (the `:has()` ancestor chain).
    let mut summaries: Vec<Arc<ElemSummary>> = Vec::with_capacity(nodes.len());
    for i in 0..nodes.len() {
        let summary = {
            let n = &nodes[i];
            let siblings_len = match n.parent {
                Some(p) => nodes[p].children.len(),
                None => roots.len(),
            };
            let get = |k: &str| n.attrs.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone());
            Arc::new(ElemSummary {
                tag: n.tag.clone(),
                namespace: n.namespace.clone(),
                attr_namespaces: n.attr_namespaces.clone(),
                parent: if rel.has_tree {
                    n.parent.map(|p| summaries[p].clone())
                } else {
                    None
                },
                depth: n.depth,
                prev_siblings: if need_prev {
                    let siblings: &[usize] = match n.parent {
                        Some(p) => &nodes[p].children,
                        None => &roots,
                    };
                    siblings[..pos_of[i]]
                        .iter()
                        .rev()
                        .take(64)
                        .rev()
                        .map(|&x| summaries[x].clone())
                        .collect()
                } else {
                    empty.clone()
                },
                class: get("class"),
                id: get("id"),
                attrs: n.attrs.clone(),
                sibling_index: pos_of[i] + 1,
                sibling_count: siblings_len,
                type_index: tpos_of[i] + 1,
                type_count: tcount_of[i],
                is_empty: n.children.is_empty() && !n.has_text,
            })
        };
        summaries.push(summary);
    }
    let mut out = Vec::with_capacity(nodes.len());
    for i in 0..nodes.len() {
        let siblings: &[usize] = match nodes[i].parent {
            Some(p) => &nodes[p].children,
            None => &roots,
        };
        let pos = pos_of[i];
        let me = &summaries[i];
        let prev: Arc<[Arc<ElemSummary>]> = if need_prev {
            siblings[..pos]
                .iter()
                .rev()
                .take(64)
                .rev()
                .map(|&x| summaries[x].clone())
                .collect()
        } else {
            empty.clone()
        };
        let next: Arc<[Arc<ElemSummary>]> = if need_next {
            siblings[pos + 1..]
                .iter()
                .take(64)
                .map(|&x| summaries[x].clone())
                .collect()
        } else {
            empty.clone()
        };
        let (children, descendants, following) = if rel.has_tree {
            let children: Arc<[Arc<ElemSummary>]> = nodes[i]
                .children
                .iter()
                .take(64)
                .map(|&x| summaries[x].clone())
                .collect();
            // Descendants, document order, capped.
            let mut descendants = Vec::new();
            let mut stack: Vec<usize> = nodes[i].children.iter().rev().copied().collect();
            while let Some(d) = stack.pop() {
                if descendants.len() >= 128 {
                    break;
                }
                descendants.push(summaries[d].clone());
                if stack.len() < 256 {
                    stack.extend(nodes[d].children.iter().rev().copied());
                }
            }
            // Following siblings + their descendants, capped.
            let mut following = Vec::new();
            for &sib in &siblings[pos + 1..] {
                if following.len() >= 128 {
                    break;
                }
                following.push(summaries[sib].clone());
                let mut stack: Vec<usize> = nodes[sib].children.iter().rev().copied().collect();
                while let Some(d) = stack.pop() {
                    if following.len() >= 128 {
                        break;
                    }
                    following.push(summaries[d].clone());
                    if stack.len() < 256 {
                        stack.extend(nodes[d].children.iter().rev().copied());
                    }
                }
            }
            (children, descendants.into(), following.into())
        } else {
            (empty.clone(), empty.clone(), empty.clone())
        };
        out.push(ElemRef {
            tag: nodes[i].tag.clone(),
            namespace: nodes[i].namespace.clone(),
            attr_namespaces: nodes[i].attr_namespaces.clone(),
            depth: nodes[i].depth,
            attrs: nodes[i].attrs.clone(),
            sibling_index: me.sibling_index,
            sibling_count: me.sibling_count,
            type_index: me.type_index,
            type_count: me.type_count,
            is_empty: me.is_empty,
            prev_siblings: prev,
            next_siblings: next,
            children,
            descendants,
            following,
            ..ElemRef::default()
        });
    }
    out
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
/// 本文・ブロック・意味の印・アンカーは `parse_chapter` と同じで、要素の兄弟・子孫の一覧
/// （`prev_siblings` など）だけが空になる。CSS を照合しない呼び手が使う。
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
                    .href
                    .as_ref()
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

    let mut metas = match opts.relations {
        Some(rel) => element_metadata(xhtml, rel),
        None => Vec::new(),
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
                let root = ElemRef {
                    tag: name.clone(),
                    class: tag_attr(tag, "class"),
                    id: tag_attr(tag, "id"),
                    style: tag_attr(tag, "style"),
                    epub_type: tag_attr(tag, "epub:type"),
                    ..ElemRef::new("html")
                };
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
                    let meta = cur_seq
                        .and_then(|s| metas.get_mut(s))
                        .map(std::mem::take)
                        .unwrap_or_default();
                    let svg = ElemRef {
                        tag: "svg".to_string(),
                        class: tag_attr(tag, "class"),
                        id: tag_attr(tag, "id"),
                        style: tag_attr(tag, "style"),
                        href: None,
                        colspan: 1,
                        rowspan: 1,
                        epub_type: tag_attr(tag, "epub:type"),
                        ..meta
                    };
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
            ElemRef {
                tag: name.clone(),
                class: tag_attr(tag, "class"),
                id: tag_attr(tag, "id"),
                style: tag_attr(tag, "style"),
                href: if name == "a" {
                    tag_attr(tag, "href").map(|h| decode_entities(&h))
                } else {
                    None
                },
                colspan: span_attr(tag, "colspan"),
                rowspan: span_attr(tag, "rowspan"),
                epub_type: tag_attr(tag, "epub:type"),
                ..cur_seq
                    .and_then(|s| metas.get_mut(s))
                    .map(std::mem::take)
                    .unwrap_or_default()
            }
        } else {
            ElemRef {
                tag: name.clone(),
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
