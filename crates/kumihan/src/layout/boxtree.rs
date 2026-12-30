//! 章の箱の木。ブロックの列と要素の表から、要素 1 つに箱 1 つを持つ木を作る。
//!
//! 組版はまだこの木を読まない。今の流し込みは平らな区間の列を読むので、木は作り方と性質だけを
//! テストで確かめている。つなぐときに、行の葉（[`LineRun`]）へ組んだ項目を足す。
//!
//! 木は `u32` の番号でたどる 1 本の配列で、親は必ず子より前にある（前順）。スタイルを `Arc` で
//! 持つので組版の中で使い捨て、`Send + Sync` の型（組んだページやキャッシュ）には持たせない。

use std::ops::Range;
use std::sync::Arc;

use super::list_numbers::ListNumbers;
use super::table_roles::{tag_role, TableRole};
use super::StyleCache;
use crate::css::{ComputedStyle, Display, PageParity, ResolveContext, StyleSheet};
use crate::html::{Block, ElemId, ElemRef, ElemTable};

/// 箱の番号。
pub(super) type BoxId = u32;

/// 「箱が無い」を表す番号（根の親、最後の子の次の兄弟）。
pub(super) const NO_BOX: BoxId = BoxId::MAX;

/// 根の箱の番号。根は `html` の箱で、`body` はその子の箱。`html` と `body` の余白や幅は、
/// 組む側が読まない。
pub(super) const ROOT: BoxId = 0;

/// 1 章の箱の木。
pub(super) struct BoxTree {
    pub(super) nodes: Vec<BoxNode>,
    pub(super) runs: Vec<LineRun>,
    /// 行の葉が並べる区間。[`LineRun::segs`] がこの中の範囲を指す。
    pub(super) segs: Vec<Seg>,
    /// 一覧の項目の番号。中身を飛ばす項目も数えて決めるので、木に入らないブロックの分も持つ。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) list_numbers: ListNumbers,
    /// 作るのに回った回数（開いた行と、祖先をたどった段の数）。章の長さと深さの積にならないことを
    /// テストが数える。
    #[cfg(test)]
    pub(super) work: u64,
}

/// 箱 1 つ。
pub(super) struct BoxNode {
    pub(super) parent: BoxId,
    pub(super) first_child: BoxId,
    pub(super) next_sibling: BoxId,
    pub(super) kind: BoxKind,
    /// この箱が覆う本文の字の範囲 `[start, end)`。字の無い葉は、前の葉の終わりの空の範囲。
    pub(super) span: (u32, u32),
    /// この箱の要素。根は `html` の行。要素の無い箱（疑似要素や名無しの箱）は `anonymous` を立て、
    /// ここにはその箱を生んだ要素を、`style` にはその箱のために作った値を置く。
    pub(super) elem: ElemId,
    /// この箱に元の要素が無い。今は立てる所が無い。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) anonymous: bool,
    /// `style` を引いた [`StyleCache`] の節の番号。親の節をたどると、箱を作らない要素も含めて、
    /// 根からこの要素までの値が取れる。スタイルを引いていない根は `u32::MAX`。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) style_node: u32,
    /// この箱の要素の計算済みスタイル。葉はブロックの要素のもので、箱を作らない要素
    /// （`display: contents`）の直下の字の葉だけは親の箱と違う。葉からは箱の指定を読まない。
    pub(super) style: Arc<ComputedStyle>,
}

/// 箱の種類。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum BoxKind {
    /// 通常の流れのブロック。
    Block,
    /// 行の葉。番号は [`BoxTree::runs`] の添字。
    Lines(u32),
    /// 改ページの葉。`after` は、直前の行の葉の後ろの改ページ。
    PageBreak {
        parity: Option<PageParity>,
        after: bool,
    },
    Table,
    TableRow,
    TableCell,
    ListItem,
    Flex,
    Grid,
    MultiCol,
}

/// 行の葉の中身。1 つの行の並び（行内の整形の文脈）で、区間の列を持つ。行の中に箱が
/// 並ぶと、1 つの行の並びが複数のブロックにまたがるので、区間ごとにブロックを指す。
pub(super) struct LineRun {
    /// [`BoxTree::segs`] の中の範囲。
    pub(super) segs: Range<u32>,
}

/// 行の並びの区間 1 つ。
pub(super) enum Seg {
    /// ブロックの行内の範囲。表のセルや行内の箱で、1 つのブロックを分けるために範囲で持つ。
    Text {
        /// ブロックの列の中の番号。
        block: u32,
        inlines: Range<u32>,
    },
    /// 行の中に 1 つの字のように並ぶ箱（`inline-block` など）。その箱は、行の葉と同じ親の
    /// 子として葉の後ろに置く。まだ作らない。
    #[allow(dead_code, reason = "no box is laid as part of a line yet")]
    Atom(BoxId),
}

/// 開いている要素 1 つ（根からの鎖の 1 段）。
struct Open {
    row: ElemId,
    /// この要素の箱。字を持つ子が現れるまで作らない（`display: none` や空の要素の箱を残さない）。
    node: Option<BoxId>,
    style_node: u32,
    style: Arc<ComputedStyle>,
}

/// ブロックの列から箱の木を作る。
///
/// スタイルは `cache` で引き、今の区間を作る側と同じ値を共有する（新しく解かない）。
pub(super) fn build_box_tree(
    cache: &mut StyleCache,
    blocks: &[Block],
    elems: &ElemTable,
    css: &StyleSheet,
    resolve_ctx: &ResolveContext,
) -> BoxTree {
    // `rem` は根の要素（`html`）の字の大きさで、区間を作る側と同じく章の最初の経路から決める。
    let rooted = blocks
        .first()
        .map(|b| css.with_root_rem(elems.chain(b.elem).root(), resolve_ctx));
    let resolve_ctx = rooted.as_ref().unwrap_or(resolve_ctx);
    let root_default = Arc::new(ComputedStyle {
        font_size: resolve_ctx.root_font_size,
        ..ComputedStyle::default()
    });
    let mut tree = Builder {
        nodes: vec![BoxNode {
            parent: NO_BOX,
            first_child: NO_BOX,
            next_sibling: NO_BOX,
            kind: BoxKind::Block,
            span: (0, 0),
            elem: ElemId::default(),
            anonymous: false,
            style_node: u32::MAX,
            style: Arc::clone(&root_default),
        }],
        last_child: vec![NO_BOX],
        runs: Vec::new(),
        segs: Vec::new(),
        list_numbers: ListNumbers::default(),
        work: 0,
    };
    let mut open: Vec<Open> = Vec::new();
    // `open` と同じ並びの要素の参照。セレクタの照合は、根からの鎖を続いた列で受け取る。
    let mut refs: Vec<&ElemRef> = Vec::new();
    // 同じ並びの行の番号とスタイル。一覧の番号を数える時に、ブロックごとに作り直さない。
    let mut rows: Vec<ElemId> = Vec::new();
    let mut styles: Vec<Arc<ComputedStyle>> = Vec::new();
    // `open` の先頭から、箱を作り終えた段の数。
    let mut made = 0usize;
    let mut pending: Vec<ElemId> = Vec::new();
    let mut end = 0u32;
    for (index, block) in blocks.iter().enumerate() {
        // 開いている鎖と共通の先頭を探す。根まで毎回たどらず、違う段だけを戻る。
        let mut id = block.elem;
        let mut depth = elems.chain(id).len();
        pending.clear();
        while depth
            .checked_sub(1)
            .and_then(|d| open.get(d))
            .map(|o| o.row)
            != Some(id)
        {
            tree.work += 1;
            pending.push(id);
            match elems.parent(id) {
                Some(parent) => {
                    id = parent;
                    depth = depth.saturating_sub(1);
                }
                None => {
                    depth = 0;
                    break;
                }
            }
        }
        open.truncate(depth);
        refs.truncate(depth);
        rows.truncate(depth);
        styles.truncate(depth);
        made = made.min(depth);
        for &row in pending.iter().rev() {
            refs.push(elems.get(row));
            let (parent_node, parent_style) = match open.last() {
                Some(o) => (o.style_node, Arc::clone(&o.style)),
                None => (u32::MAX, Arc::clone(&root_default)),
            };
            let is_root = refs.len() == 1;
            let position_free = css.selector_relations().position_free();
            let style_node = cache.child(elems, parent_node, row, position_free, || {
                css.resolve_step(&refs, &parent_style, resolve_ctx, is_root)
            });
            let style = Arc::clone(&cache.nodes[style_node as usize].2);
            // `html` は根の箱そのもの。隠した本文だけの章でも、根は `html` の指定を持つ。
            let node = (is_root && &*refs[0].tag == "html").then(|| {
                let kind = kind_of("html", &style);
                tree.set_root(kind, row, style_node, &style);
                ROOT
            });
            rows.push(row);
            styles.push(Arc::clone(&style));
            open.push(Open {
                row,
                node,
                style_node,
                style,
            });
        }
        let Some(own) = open.last() else { continue };
        let (style_node, style) = (own.style_node, Arc::clone(&own.style));
        if refs.iter().any(|e| e.tag == "li") {
            tree.list_numbers.count(&rows, &refs, &styles, |_| {});
        }
        // 中身を飛ばす要素は、区間を作る側と同じく、その要素の行を木に入れない（子孫は
        // `display_none` になる）。
        if style.display_none
            || style.content_hidden
            || (style.visibility_hidden && style.visibility_collapse)
        {
            continue;
        }
        while made < open.len() {
            if open[made].node.is_none() {
                let parent = made
                    .checked_sub(1)
                    .and_then(|i| open[i].node)
                    .unwrap_or(ROOT);
                let o = &open[made];
                // `display: contents` の要素は箱を作らず、子は親の箱に下げる。
                let node = if o.style.display == Display::Contents {
                    parent
                } else {
                    let kind = kind_of(&refs[made].tag, &o.style);
                    tree.push(parent, kind, (0, 0), o.row, (o.style_node, &o.style))
                };
                open[made].node = Some(node);
            }
            made += 1;
        }
        let parent = open.last().and_then(|o| o.node).unwrap_or(ROOT);
        let elem = block.elem;
        let mut span: Option<(u32, u32)> = None;
        for (_, range) in block.inline_ranges() {
            let (start, stop) = (range.start().get() as u32, range.end().get() as u32);
            span = Some(span.map_or((start, stop), |(a, b)| (a.min(start), b.max(stop))));
        }
        let span = span.unwrap_or((end, end));
        if style.page_break_before {
            let at = (span.0, span.0);
            let kind = BoxKind::PageBreak {
                parity: style.break_before_parity,
                after: false,
            };
            tree.push(parent, kind, at, elem, (style_node, &style));
        }
        let run = tree.runs.len() as u32;
        let seg = tree.segs.len() as u32;
        tree.segs.push(Seg::Text {
            block: index as u32,
            inlines: 0..block.inlines.len() as u32,
        });
        tree.runs.push(LineRun { segs: seg..seg + 1 });
        tree.push(
            parent,
            BoxKind::Lines(run),
            span,
            elem,
            (style_node, &style),
        );
        end = span.1;
        if style.page_break_after {
            let kind = BoxKind::PageBreak {
                parity: style.break_after_parity,
                after: true,
            };
            tree.push(parent, kind, (end, end), elem, (style_node, &style));
        }
    }
    tree.finish()
}

/// 箱の種類。表の行とセルは、区間を作る側と同じくタグで見分ける。
fn kind_of(tag: &str, style: &ComputedStyle) -> BoxKind {
    match tag_role(tag) {
        Some(TableRole::Table) => BoxKind::Table,
        Some(TableRole::Row) => BoxKind::TableRow,
        Some(TableRole::Cell) => BoxKind::TableCell,
        _ => match style.display {
            Display::Table | Display::InlineTable => BoxKind::Table,
            Display::Flex | Display::InlineFlex => BoxKind::Flex,
            Display::Grid | Display::InlineGrid => BoxKind::Grid,
            _ if style.column_count.is_some() || style.column_width.is_some() => BoxKind::MultiCol,
            Display::ListItem => BoxKind::ListItem,
            _ if tag == "li" => BoxKind::ListItem,
            _ => BoxKind::Block,
        },
    }
}

struct Builder {
    nodes: Vec<BoxNode>,
    /// 箱ごとの最後の子。子を足すのを 1 回で済ませる。
    last_child: Vec<BoxId>,
    runs: Vec<LineRun>,
    segs: Vec<Seg>,
    list_numbers: ListNumbers,
    #[cfg_attr(not(test), allow(dead_code))]
    work: u64,
}

impl Builder {
    fn set_root(
        &mut self,
        kind: BoxKind,
        elem: ElemId,
        style_node: u32,
        style: &Arc<ComputedStyle>,
    ) {
        let root = &mut self.nodes[ROOT as usize];
        (root.kind, root.elem) = (kind, elem);
        (root.style_node, root.style) = (style_node, Arc::clone(style));
    }

    fn push(
        &mut self,
        parent: BoxId,
        kind: BoxKind,
        span: (u32, u32),
        elem: ElemId,
        (style_node, style): (u32, &Arc<ComputedStyle>),
    ) -> BoxId {
        let id = self.nodes.len() as BoxId;
        self.work += 1;
        self.nodes.push(BoxNode {
            parent,
            first_child: NO_BOX,
            next_sibling: NO_BOX,
            kind,
            span,
            elem,
            anonymous: false,
            style_node,
            style: Arc::clone(style),
        });
        self.last_child.push(NO_BOX);
        let previous = std::mem::replace(&mut self.last_child[parent as usize], id);
        if previous == NO_BOX {
            self.nodes[parent as usize].first_child = id;
        } else {
            self.nodes[previous as usize].next_sibling = id;
        }
        id
    }

    /// 親の範囲を子から決める。親は子より前にあるので、後ろから 1 回なめれば足りる。
    fn finish(mut self) -> BoxTree {
        let mut covered = vec![false; self.nodes.len()];
        for id in (1..self.nodes.len()).rev() {
            let (parent, span) = (self.nodes[id].parent as usize, self.nodes[id].span);
            let p = &mut self.nodes[parent].span;
            *p = if covered[parent] {
                (p.0.min(span.0), p.1.max(span.1))
            } else {
                span
            };
            covered[parent] = true;
        }
        BoxTree {
            nodes: self.nodes,
            runs: self.runs,
            segs: self.segs,
            list_numbers: self.list_numbers,
            #[cfg(test)]
            work: self.work,
        }
    }
}

#[cfg(test)]
mod tests;
