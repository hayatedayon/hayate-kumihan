//! `display: table` 系を指定した要素（`table` などでない要素）の表を、表の組版に渡す。
//!
//! 表の組版は、経路の要素の名前で行とセルを見分ける。そこで、スタイルを解いた後の経路の要素の名前を
//! [`table_roles`] の決めた役の名前に替え、足りない表・行・セルの要素を差し込む。CSS の照合は
//! 元の経路で済んでいるので、規則の当たり方は変わらない。

use super::*;
use table_roles::{
    own_cell_at, role_of, tag_role, BoxKey, Fixup, GroupKind, Link, TableBox, TableRole,
};

#[cfg(test)]
thread_local!(static BLOCKS_SEEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

#[cfg(test)]
pub(crate) fn blocks_seen_reset() {
    BLOCKS_SEEN.set(0);
}

/// 流すかを決める先読みで読んだ塊の数。
#[cfg(test)]
pub(crate) fn blocks_seen() -> usize {
    BLOCKS_SEEN.get()
}

#[cfg(test)]
thread_local!(static ELEMENTS_SEEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

#[cfg(test)]
pub(crate) fn column_elements_seen_reset() {
    ELEMENTS_SEEN.set(0);
}

/// `display` の列を拾うのに見た要素の数。
#[cfg(test)]
pub(crate) fn column_elements_seen() -> usize {
    ELEMENTS_SEEN.get()
}

/// この値の `display`（や `style` 属性）が、表の役を作りうるか。
pub(crate) fn may_name_table(value: &str) -> bool {
    let value = value.to_ascii_lowercase();
    ["table", "var(", "inherit"]
        .iter()
        .any(|w| value.contains(w))
}

/// 章の中で持つ、役の組み立ての状態。
#[derive(Default)]
pub(super) struct VirtualTables {
    /// この章のシートか `style` 属性に、表の `display` を指定しうる宣言がある。無ければ塊は
    /// そのまま組む。
    possible: bool,
    fixup: Fixup,
    /// 前の塊が表の中。
    inside: bool,
    /// 表ごとの、塊のまま流すかの答え。
    flowing: HashMap<BoxKey, bool>,
    /// 表の要素ごとの、`display` の列。
    columns: HashMap<BoxKey, Columns>,
}

/// `table` と `leaf` の間の要素を文書の順に 1 回読んで、列と列の集まりを拾う。最初の行で止める。
fn read_columns(
    table: ElemId,
    leaf: ElemId,
    elems: &ElemTable,
    resolve: &mut Resolve<'_>,
    cancelled: &dyn Fn() -> bool,
) -> Columns {
    let mut columns = Columns::default();
    // 子の列を足している途中の列の集まり。
    let mut group: Option<(ElemId, ElemRef)> = None;
    let mut taken = 0;
    for id in (table.index() + 1..leaf.index()).filter_map(|i| elems.id(i)) {
        if taken >= crate::html::MAX_COLUMNS || cancelled() {
            break;
        }
        #[cfg(test)]
        ELEMENTS_SEEN.set(ELEMENTS_SEEN.get() + 1);
        let parent = elems.parent(id);
        let in_group = group.as_ref().is_some_and(|(g, _)| parent == Some(*g));
        if !in_group && parent != Some(table) {
            continue;
        }
        let chain = resolve(id);
        let Some((_, style)) = chain.last() else {
            continue;
        };
        let role = role_of(style.display);
        if matches!(
            role,
            Some(TableRole::Row | TableRole::RowGroup(_) | TableRole::Cell)
        ) {
            break;
        }
        let tag = match role {
            Some(TableRole::Column) => "col",
            Some(TableRole::ColumnGroup) if !in_group => "colgroup",
            _ => continue,
        };
        columns.decorated |=
            style_has_box(style) || table_widths::Sizes::of(style) != Default::default();
        taken += 1;
        let mut column = elems.get(id).clone();
        column.tag = tag.into();
        if let Some((_, g)) = group.as_mut().filter(|_| in_group) {
            g.add_column(column);
            continue;
        }
        if let Some((_, done)) = group.take() {
            add_to(&mut columns, table, elems, done);
        }
        if role == Some(TableRole::ColumnGroup) {
            group = Some((id, column));
        } else {
            add_to(&mut columns, table, elems, column);
        }
    }
    if let Some((_, done)) = group {
        add_to(&mut columns, table, elems, done);
    }
    columns
}

fn add_to(columns: &mut Columns, table: ElemId, elems: &ElemTable, column: ElemRef) {
    columns
        .table
        .get_or_insert_with(|| elems.get(table).clone())
        .add_column(column);
}

/// 表の要素の子に書いた `display` の列。
#[derive(Default)]
struct Columns {
    /// 列を持たせた表の要素の写し。列が無ければ `None`。
    table: Option<ElemRef>,
    /// 幅・枠・背景を持つ列がある。表を塊のまま流すと消えるので、流さない。
    decorated: bool,
}

/// 先読みの中で、まだ表の外に出ていない表。
struct Open {
    /// 箱の並びの中の位置。
    at: usize,
    key: BoxKey,
    cell: Option<(BoxKey, BoxKey)>,
    multiple: bool,
    decorated: bool,
}

impl Open {
    /// これ以上読んでも、流さないと分かっている。
    fn settled(&self) -> bool {
        self.multiple || self.decorated
    }

    /// 升が 1 つで、表にもその升にも枠と背景の無い表は、包むだけなので塊のまま組む。
    fn flows(&self) -> bool {
        self.cell.is_some() && !self.settled()
    }
}

/// 差し込んだ後の経路。
pub(super) struct Spliced {
    /// 経路の要素。`chain` と同じ並び。
    pub(super) refs: Vec<ElemRef>,
    pub(super) rows: Vec<ElemId>,
    /// 塊が入る行と、その中のセル。
    pub(super) row: Option<BoxKey>,
    pub(super) cell: Option<BoxKey>,
    /// 解析がセルの区切りを作らないセル。塊の終わりに区切りを足す。
    pub(super) end_cell: bool,
}

pub(super) enum Splice {
    /// 経路はそのまま組む。
    Plain,
    /// 表と行の間の空白などで、組まない。
    Skip,
    Table(Spliced),
}

/// 塊の経路のスタイルを解く。
pub(super) type Resolve<'a> = dyn FnMut(ElemId) -> Vec<(u32, Arc<ComputedStyle>)> + 'a;

/// この経路に、要素の名前では分からない役があるか。
fn is_virtual(chain: &[(u32, Arc<ComputedStyle>)], refs: &[&ElemRef]) -> bool {
    chain
        .iter()
        .zip(refs)
        .any(|((_, st), elem)| role_of(st.display).is_some() && tag_role(&elem.tag).is_none())
}

fn links(chain: &[(u32, Arc<ComputedStyle>)], rows: &[ElemId], refs: &[&ElemRef]) -> Vec<Link> {
    chain
        .iter()
        .zip(rows)
        .zip(refs)
        .map(|(((_, st), row), elem)| Link {
            node: row.index() as u32,
            // HTML の表の要素は、本が `display` を変えても要素の役で組む。
            display: tag_role(&elem.tag).map_or(st.display, display_of),
            floated: st.float != Float::None,
            out_of_flow: matches!(st.position, Position::Absolute | Position::Fixed),
            inline: false,
            html_table: &*elem.tag == "table",
        })
        .collect()
}

fn display_of(role: TableRole) -> Display {
    match role {
        TableRole::Table => Display::Table,
        TableRole::RowGroup(GroupKind::Header) => Display::TableHeaderGroup,
        TableRole::RowGroup(GroupKind::Body) => Display::TableRowGroup,
        TableRole::RowGroup(GroupKind::Footer) => Display::TableFooterGroup,
        TableRole::Row => Display::TableRow,
        TableRole::Cell => Display::TableCell,
        TableRole::ColumnGroup => Display::TableColumnGroup,
        TableRole::Column => Display::TableColumn,
        TableRole::Caption => Display::TableCaption,
    }
}

fn tag_of(role: TableRole) -> &'static str {
    match role {
        TableRole::Table => "table",
        TableRole::RowGroup(GroupKind::Header) => "thead",
        TableRole::RowGroup(GroupKind::Body) => "tbody",
        TableRole::RowGroup(GroupKind::Footer) => "tfoot",
        TableRole::Row => "tr",
        TableRole::Cell => "td",
        TableRole::ColumnGroup => "colgroup",
        TableRole::Column => "col",
        TableRole::Caption => "caption",
    }
}

fn blank(block: &Block) -> bool {
    block
        .inlines
        .iter()
        .all(|inline| matches!(inline, Inline::Text { text, .. } if text.trim().is_empty()))
}

impl VirtualTables {
    pub(super) fn new(possible: bool) -> Self {
        Self {
            possible,
            ..Self::default()
        }
    }

    /// 塊の経路に、役と名無しの箱を差し込む。`rest` はこの後の塊。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn splice(
        &mut self,
        chain: &mut Vec<(u32, Arc<ComputedStyle>)>,
        rows: &[ElemId],
        refs: &[&ElemRef],
        block: &Block,
        rest: &[Block],
        elems: &ElemTable,
        resolve: &mut Resolve<'_>,
        cancelled: &dyn Fn() -> bool,
    ) -> Splice {
        if !self.possible || !is_virtual(chain, refs) {
            if self.inside {
                self.inside = false;
                self.fixup.reset();
            }
            return Splice::Plain;
        }
        self.inside = true;
        let before = self.fixup.clone();
        let Some(mut path) = self
            .fixup
            .place(&links(chain, rows, refs), blank(block))
            .map(<[TableBox]>::to_vec)
        else {
            return Splice::Skip;
        };
        if path
            .iter()
            .any(|b| b.role == TableRole::Table && !self.flowing.contains_key(&b.key))
        {
            self.decide(before, chain, rows, refs, rest, elems, resolve, cancelled);
        }
        self.prepare_columns(&path, block.elem, elems, resolve, cancelled);
        // 流す表と、その中の行と升は、箱の並びから外す。内側の表は、そのまま組む。
        let mut skip = false;
        path.retain(|b| {
            if b.role == TableRole::Table {
                skip = self.flowing.get(&b.key) == Some(&true)
                    && !self.columns.get(&b.key).is_some_and(|c| c.decorated);
            }
            !skip
        });
        if path.is_empty() {
            return Splice::Plain;
        }
        Splice::Table(splice_path(&path, chain, rows, refs, &self.columns))
    }

    /// 今の塊の経路の表と、その後に出てくる中の表が流れるかを、1 回の読みで決める。
    #[allow(clippy::too_many_arguments)]
    fn decide(
        &mut self,
        mut ahead: Fixup,
        chain: &[(u32, Arc<ComputedStyle>)],
        rows: &[ElemId],
        refs: &[&ElemRef],
        rest: &[Block],
        elems: &ElemTable,
        resolve: &mut Resolve<'_>,
        cancelled: &dyn Fn() -> bool,
    ) {
        let mut open: Vec<Open> = Vec::new();
        let visit = |open: &mut Vec<Open>,
                     flowing: &mut HashMap<BoxKey, bool>,
                     path: &[TableBox],
                     chain: &[(u32, Arc<ComputedStyle>)],
                     rows: &[ElemId]|
         -> bool {
            #[cfg(test)]
            BLOCKS_SEEN.set(BLOCKS_SEEN.get() + 1);
            let boxed = |key: BoxKey| match key {
                BoxKey::Element(node) => chain
                    .iter()
                    .zip(rows)
                    .any(|((_, st), row)| row.index() as u32 == node && style_has_box(st)),
                BoxKey::Anonymous { .. } => false,
            };
            while open
                .last()
                .is_some_and(|top| path.get(top.at).is_none_or(|b| b.key != top.key))
            {
                if let Some(top) = open.pop() {
                    flowing.insert(top.key, top.flows());
                }
            }
            let from = open.last().map_or(0, |top| top.at + 1);
            for (at, b) in path.iter().enumerate().skip(from) {
                if b.role == TableRole::Table && !flowing.contains_key(&b.key) {
                    open.push(Open {
                        at,
                        key: b.key,
                        cell: None,
                        multiple: false,
                        decorated: boxed(b.key),
                    });
                }
            }
            for table in open.iter_mut().filter(|t| !t.settled()) {
                if let Some(cell) = own_cell_at(table.at, path) {
                    match table.cell {
                        None => {
                            table.cell = Some(cell);
                            // 流すと行や升は塊の箱になり、背景の置き方が表と変わるので、間の箱の飾りも数える。
                            table.decorated |= path[table.at + 1..]
                                .iter()
                                .take_while(|b| b.role != TableRole::Table)
                                .any(|b| boxed(b.key));
                        }
                        Some(first) if first == cell => {}
                        Some(_) => table.multiple = true,
                    }
                }
            }
            // どれも答えが出たら、後は読まない。
            !open.iter().all(Open::settled)
        };
        let first = ahead
            .place(&links(chain, rows, refs), false)
            .map(<[TableBox]>::to_vec)
            .unwrap_or_default();
        if visit(&mut open, &mut self.flowing, &first, chain, rows) {
            for block in rest {
                if cancelled() {
                    break;
                }
                let rows = elems.chain(block.elem).ids();
                let refs: Vec<&ElemRef> = rows.iter().map(|&id| elems.get(id)).collect();
                let chain = resolve(block.elem);
                // 空白の塊は、表の中にいるまま。
                let path = ahead
                    .place(&links(&chain, &rows, &refs), blank(block))
                    .map(<[TableBox]>::to_vec)
                    .unwrap_or_else(|| ahead.current().to_vec());
                if !visit(&mut open, &mut self.flowing, &path, &chain, &rows) {
                    break;
                }
            }
        }
        for table in open {
            self.flowing.insert(table.key, table.flows());
        }
    }

    /// `display` の列は中身の無い要素なので塊にならない。表の要素とその最初の塊の間にある子から
    /// 拾う。行より後に書いた列は拾わない。
    fn prepare_columns(
        &mut self,
        path: &[TableBox],
        leaf: ElemId,
        elems: &ElemTable,
        resolve: &mut Resolve<'_>,
        cancelled: &dyn Fn() -> bool,
    ) {
        for b in path.iter().filter(|b| b.role == TableRole::Table) {
            let BoxKey::Element(node) = b.key else {
                continue;
            };
            if self.columns.contains_key(&b.key) {
                continue;
            }
            let columns = elems
                .id(node as usize)
                .filter(|&id| tag_role(&elems.get(id).tag).is_none())
                .map(|table| read_columns(table, leaf, elems, resolve, cancelled))
                .unwrap_or_default();
            self.columns.insert(b.key, columns);
        }
    }
}

/// `path` の箱を経路に差し込む。名無しの箱は、親の要素のすぐ内側に並ぶ。
fn splice_path(
    path: &[TableBox],
    chain: &mut Vec<(u32, Arc<ComputedStyle>)>,
    rows: &[ElemId],
    refs: &[&ElemRef],
    columns: &HashMap<BoxKey, Columns>,
) -> Spliced {
    let mut out = Vec::with_capacity(chain.len() + path.len());
    let mut new_refs = Vec::with_capacity(out.capacity());
    let mut new_rows = Vec::with_capacity(out.capacity());
    let mut end_cell = false;
    let mut boxes = path.iter().peekable();
    for ((entry, &row), &elem) in chain.drain(..).zip(rows).zip(refs) {
        let mut elem = elem.clone();
        let node = row.index() as u32;
        if let Some(b) = boxes.next_if(|b| b.key == BoxKey::Element(node)) {
            if let Some(prepared) = columns.get(&b.key).and_then(|c| c.table.as_ref()) {
                elem = prepared.clone();
            }
            if tag_role(&elem.tag) != Some(b.role) {
                elem.tag = tag_of(b.role).into();
                if b.role == TableRole::Cell {
                    elem.colspan = 1;
                    elem.rowspan = 1;
                    end_cell = true;
                } else if b.role != TableRole::Caption {
                    end_cell = false;
                }
            } else if b.role == TableRole::Cell {
                end_cell = false;
            }
        }
        let style = Arc::clone(&entry.1);
        new_refs.push(elem);
        new_rows.push(row);
        out.push(entry);
        while let Some(b) = boxes
            .next_if(|b| matches!(b.key, BoxKey::Anonymous { parent: Some(p), .. } if p == node))
        {
            let BoxKey::Anonymous { serial, .. } = b.key else {
                unreachable!()
            };
            let mut anonymous = new_refs.last().expect("a parent").clone();
            anonymous.tag = tag_of(b.role).into();
            anonymous.class = None;
            anonymous.id = None;
            anonymous.colspan = 1;
            anonymous.rowspan = 1;
            if b.role == TableRole::Cell {
                end_cell = true;
            }
            new_refs.push(anonymous);
            new_rows.push(row);
            out.push((
                u32::MAX - serial,
                Arc::new(crate::css::inherit_from_parent(&style)),
            ));
        }
    }
    *chain = out;
    let row = path
        .iter()
        .rposition(|b| matches!(b.role, TableRole::Row | TableRole::Table))
        .filter(|&at| path[at].role == TableRole::Row);
    let cell = row.and_then(|at| path[at..].iter().find(|b| b.role == TableRole::Cell));
    Spliced {
        refs: new_refs,
        rows: new_rows,
        row: row.map(|at| path[at].key),
        cell: cell.map(|b| b.key),
        end_cell: end_cell && cell.is_some(),
    }
}
