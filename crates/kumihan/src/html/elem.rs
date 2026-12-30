//! 経路の要素 1 つ（`ElemRef`）。

use std::sync::Arc;

use super::*;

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
    /// `rowspan` attribute (`td`/`th` only, default 1; 0 spans to the end of the row group).
    pub rowspan: u16,
    /// No element children and no text (`:empty`).
    pub is_empty: bool,
    /// 名前空間と属性（木の要素と共有する）。
    pub(super) attr_data: Option<Arc<AttrData>>,
    /// `style`・`epub:type`・`href`。
    pub(super) own: Option<Arc<OwnData>>,
    /// 前・次・後ろの兄弟、子、子孫の一覧を引く元。
    pub(super) rel: Rel,
}

impl PartialEq for ElemRef {
    fn eq(&self, other: &Self) -> bool {
        self.sibling_index == other.sibling_index
            && self.type_index == other.type_index
            && self.sibling_count == other.sibling_count
            && self.type_count == other.type_count
            && self.eq_apart_from_position(other)
    }
}

impl Eq for ElemRef {}

impl ElemRef {
    /// 兄弟の中の位置（何番目か・何個あるか）を除いて等しいか。位置を見る指定の無いスタイルシートでは、
    /// 親が同じでこれが真の要素どうしは、同じスタイルになる。
    pub(crate) fn eq_apart_from_position(&self, other: &Self) -> bool {
        self.depth == other.depth
            && self.tag == other.tag
            && self.is_empty == other.is_empty
            && self.colspan == other.colspan
            && self.rowspan == other.rowspan
            && self.class == other.class
            && self.id == other.id
            && self.style() == other.style()
            && self.href() == other.href()
            && self.epub_type() == other.epub_type()
            && self.namespace() == other.namespace()
            && self.media_src_len() == other.media_src_len()
            && self.full_src() == other.full_src()
            && self.attrs() == other.attrs()
            && self.attr_namespaces() == other.attr_namespaces()
            && self.columns() == other.columns()
            && self.rel.eq_rel(&other.rel)
    }
}

impl std::hash::Hash for ElemRef {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.sibling_index.hash(state);
        self.sibling_count.hash(state);
        self.type_index.hash(state);
        self.type_count.hash(state);
        self.hash_apart_from_position(state);
    }
}

impl ElemRef {
    /// `eq_apart_from_position` と合う hash。
    pub(crate) fn hash_apart_from_position<H: std::hash::Hasher>(&self, state: &mut H) {
        use std::hash::Hash;
        // 関係は、一覧の長さと、前・次の兄弟と子の印を入れる（`Rel::hash_rel`）。
        // 等しい要素どうしは同じ hash 値になる。
        self.tag.hash(state);
        self.namespace().hash(state);
        self.attr_namespaces().hash(state);
        self.columns().len().hash(state);
        self.depth.hash(state);
        self.class.hash(state);
        self.id.hash(state);
        self.style().hash(state);
        self.href().hash(state);
        self.colspan.hash(state);
        self.rowspan.hash(state);
        self.epub_type().hash(state);
        self.attrs().hash(state);
        self.media_src_len().hash(state);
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

    /// `style` に `lh` の字があるか。
    pub(crate) fn style_mentions_lh(&self) -> bool {
        self.own.as_deref().is_some_and(|o| o.style_lh)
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

    pub(super) fn drop_relations(&mut self) {
        self.rel = Rel::default();
    }

    /// `keep` の属性と、`epub:type`・リンク先のほかを手放す。
    pub(super) fn keep_attrs(&mut self, keep: &[&str]) {
        self.class = None;
        if let Some(data) = &self.attr_data {
            let extra = data.namespace.is_some()
                || !data.attr_namespaces.is_empty()
                || data.attrs.iter().any(|(k, _)| !keep.contains(&k.as_str()));
            if extra {
                let attrs: Box<[_]> = data
                    .attrs
                    .iter()
                    .filter(|(k, _)| keep.contains(&k.as_str()))
                    .cloned()
                    .collect();
                self.attr_data = (!attrs.is_empty()).then(|| {
                    Arc::new(AttrData {
                        attrs,
                        ..AttrData::default()
                    })
                });
            }
        }
        if let Some(own) = &self.own {
            if own.style.is_some() {
                let own = OwnData {
                    style: None,
                    style_lh: false,
                    ..OwnData::clone(own)
                };
                self.own = (own != OwnData::default()).then(|| Arc::new(own));
            }
        }
    }

    fn attr_data_mut(&mut self) -> &mut AttrData {
        Arc::make_mut(self.attr_data.get_or_insert_with(Default::default))
    }

    fn own_mut(&mut self) -> &mut OwnData {
        Arc::make_mut(self.own.get_or_insert_with(Default::default))
    }

    /// `display` で作る表の列の要素を足す。
    pub(crate) fn add_column(&mut self, column: ElemRef) {
        self.attr_data_mut().columns.push(column);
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
        let own = self.own_mut();
        own.style_lh = v.as_deref().is_some_and(|s| s.contains("lh"));
        own.style = v;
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
        let mut own = own;
        own.style_lh = own.style.as_deref().is_some_and(|s| s.contains("lh"));
        self.own = if own == OwnData::default() {
            None
        } else {
            Some(Arc::new(own))
        };
        self.colspan = colspan.min(255) as u8;
        self.rowspan = u16::try_from(rowspan).unwrap_or(u16::MAX);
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
            + self.media_src_len()
            + opt(self.namespace())
            + tag_opt(&self.class)
            + tag_opt(&self.id)
            + opt(self.style())
            + opt(self.href())
            + opt(self.epub_type())
            + pairs(self.attr_namespaces())
            + tag_pairs(self.attrs())
            + self
                .columns()
                .iter()
                .map(|c| std::mem::size_of::<ElemRef>() + c.heap_bytes())
                .sum::<usize>()
    }

    /// 属性とスタイルを落とし、クラスと `id` を短くした要素。リンク先（`href`）は残す。
    /// 表の文字列の合計が上限を超えたあとで、文字列の大きい要素を行にするときに使う。
    /// `href` は `MAX_DESTINATION_VALUE_BYTES` で切れていて、その要素の開きタグ自身の文字から取った値。
    /// 1 つの開きタグから行は高々 2 つ（本体と合成の行）なので、残しても、行の `href` の合計は
    /// 入力の長さの 2 倍を超えない。`<html>` の作り直しで写す分は、作り直しの予算が別に抑える。
    /// 残さないと、リンクが効かなくなる。
    pub(super) fn slimmed(&self) -> ElemRef {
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

    /// 表の列の要素（`table` と `colgroup` だけが持つ）。
    pub(crate) fn columns(&self) -> &[ElemRef] {
        self.attr_data.as_deref().map_or(&[], |d| &d.columns)
    }

    /// 音声・映像の `src` の全部。要素の木の値の上限より短ければ、属性の値と同じ。
    pub(crate) fn full_src(&self) -> Option<&str> {
        self.attr_data
            .as_deref()
            .and_then(|d| d.media_src.as_deref())
            .or_else(|| self.attr("src"))
    }

    /// [`Self::full_src`] を、写さずに分け合う形で返す。長い値のときだけ `Some`。
    pub(crate) fn long_src(&self) -> Option<&Arc<str>> {
        self.attr_data.as_deref().and_then(|d| d.media_src.as_ref())
    }

    fn media_src_len(&self) -> usize {
        self.long_src().map_or(0, |src| src.len())
    }

    pub(super) fn set_media_src(&mut self, src: Arc<str>) {
        self.attr_data_mut().media_src = Some(src);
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
