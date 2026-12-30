//! 表の組み方。行の指定を作り、升目に置き、枠と背景を描く。

use super::table_pictures::{line_picture_of, picture_of, Part, Picture, Pictures, Placed};
use super::*;
use crate::html::ElemChain;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// 表の枠の線（幅、色、種類）。四辺をまとめて 1 つの線で引くので、種類は線のある最初の辺のもの。
/// セルの指定。
#[derive(Debug, Clone, PartialEq)]
pub(super) struct CellSpec {
    pub(super) background: Option<[u8; 4]>,
    pub(super) picture: Option<Picture>,
    pub(super) edges: table_borders::Edges,
    /// 上・右・下・左。書いていない辺は `None`（既定の余白にする）。
    pub(super) padding: [Option<f32>; 4],
    pub(super) align: TextAlign,
    pub(super) colspan: usize,
    pub(super) rowspan: usize,
    /// CSS の幅と高さの指定。
    pub(super) sizes: table_widths::Sizes,
    /// `white-space: nowrap`（折り返さない長さが列の最小）。
    pub(super) nowrap: bool,
    pub(super) valign: crate::css::CellVAlign,
    /// `border-radius`（左上・右上・右下・左下）。`separate` の表だけで使う。
    pub(super) radius: [f32; 4],
    /// 紙の版面の、セルの行の高さ。
    pub(super) height: Option<BlockHeight>,
    /// セルの行分けの指定。
    pub(super) line_style: BreakStyle,
}

impl CellSpec {
    pub(super) fn plain() -> Self {
        CellSpec {
            background: None,
            picture: None,
            edges: [None; 4],
            padding: [None; 4],
            align: TextAlign::Start,
            colspan: 1,
            rowspan: 1,
            sizes: table_widths::Sizes::default(),
            nowrap: false,
            radius: [0.0; 4],
            valign: crate::css::CellVAlign::Top,
            height: None,
            line_style: BreakStyle::default(),
        }
    }
}

/// 直前と同じ指定のセルは、指定を共に持つ。
pub(super) fn shared_cell_spec(last: &mut Option<Arc<CellSpec>>, spec: CellSpec) -> Arc<CellSpec> {
    match last {
        Some(shared) if **shared == spec => Arc::clone(shared),
        _ => Arc::clone(last.insert(Arc::new(spec))),
    }
}

/// 枠や背景の無い、直前と同じ指定の行は、指定を共に持つ。
pub(super) fn shared_row_spec(last: &mut Option<Arc<RowSpec>>, spec: RowSpec) -> Arc<RowSpec> {
    match last {
        Some(shared)
            if spec.decor.is_none()
                && shared.decor.is_none()
                && shared.valign == spec.valign
                && Arc::ptr_eq(&shared.table, &spec.table)
                && shared.group.as_ref().map(Arc::as_ptr)
                    == spec.group.as_ref().map(Arc::as_ptr) =>
        {
            Arc::clone(shared)
        }
        _ => Arc::clone(last.insert(Arc::new(spec))),
    }
}

/// 表の指定。表の要素ごとに 1 回作り、行の区間が共に持つ。
#[derive(Debug)]
pub(super) struct TableSpec {
    /// 表の要素の番号（`table` の要素の無い行の並びは 0）。続く行の番号が違えば、別の表。
    pub(super) id: u32,
    pub(super) edges: table_borders::Edges,
    pub(super) background: Option<[u8; 4]>,
    pub(super) picture: Option<Picture>,
    pub(super) collapse: bool,
    pub(super) spacing: (f32, f32),
    pub(super) empty_hide: bool,
    pub(super) fixed: bool,
    pub(super) sizes: table_widths::Sizes,
    /// 列の指定。`span` の分を並べたもの（指定の無い表は空）。
    pub(super) columns: Vec<TableColumn>,
    /// 表を囲む、枠か背景のある要素のうち、いちばん内側のもの。
    pub(super) wrapper: Option<std::sync::Arc<ComputedStyle>>,
    /// `margin` が `auto` の辺（物理の辺の順）。
    pub(super) auto_margins: [bool; 4],
    /// `direction: rtl`。横組みの表は、列を右から左へ並べる。
    pub(super) rtl: bool,
    /// `border-radius`。`separate` の描き方だけで使う。
    pub(super) radius: [f32; 4],
    /// 表の外の要素の `margin` の和（行の始め・終わり。物理の辺は `line_margins` と同じ）。
    pub(super) around: (f32, f32),
    /// 表の要素の `margin`（`around` と同じ並び）。`%` の幅の基準は狭めない。
    pub(super) own: (f32, f32),
    /// `wrapper` の要素の番号。
    pub(super) wrapper_id: u32,
    /// 表の前と後に、`wrapper` の中の別のブロックがある。その側の余白は、そのブロックが取る。
    pub(super) beside: [AtomicBool; 2],
}

/// 1 列の指定。
#[derive(Debug, Clone, Default)]
pub(super) struct TableColumn {
    pub(super) sizes: table_widths::Sizes,
    pub(super) edges: table_borders::Edges,
    pub(super) background: Option<[u8; 4]>,
    pub(super) picture: Option<Picture>,
    /// 列の属する `colgroup`（番号は表の中の 1 からの順）。
    pub(super) group: Option<ColumnGroupSpec>,
}

#[derive(Debug, Clone)]
pub(super) struct ColumnGroupSpec {
    pub(super) id: u32,
    pub(super) edges: table_borders::Edges,
    pub(super) background: Option<[u8; 4]>,
    pub(super) picture: Option<Picture>,
}

#[cfg(test)]
thread_local! {
    pub(crate) static COLUMN_SPEC_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// 表の要素の列の要素を読み、列ごとの指定にする。
pub(super) fn column_specs(
    path: &[&ElemRef],
    table_style: &ComputedStyle,
    css: &StyleSheet,
    resolve_ctx: &ResolveContext,
) -> Vec<TableColumn> {
    #[cfg(test)]
    COLUMN_SPEC_CALLS.set(COLUMN_SPEC_CALLS.get() + 1);
    let Some(table) = path.last() else {
        return Vec::new();
    };
    let span = |e: &ElemRef| {
        e.attr("span")
            .and_then(|v| v.trim().parse::<usize>().ok())
            .unwrap_or(1)
            .clamp(1, crate::html::MAX_COLUMNS)
    };
    let spec = |style: &ComputedStyle| {
        (
            table_widths::Sizes::of(style),
            table_borders::edges_of(style),
            faded(style.background_color, style.opacity),
        )
    };

    let mut out: Vec<TableColumn> = Vec::new();
    let mut groups = 0u32;
    for child in table.columns() {
        if out.len() >= crate::html::MAX_COLUMNS {
            break;
        }
        let mut full = path.to_vec();
        full.push(child);
        let style = css.resolve_step(&full, table_style, resolve_ctx, false);
        let grouped = tag_role(&child.tag) == Some(TableRole::ColumnGroup);
        let group = grouped.then(|| {
            groups += 1;
            let (_, edges, background) = spec(&style);
            ColumnGroupSpec {
                id: groups,
                edges,
                background,
                picture: line_picture_of(&style),
            }
        });
        let push = |out: &mut Vec<TableColumn>, column: TableColumn, times: usize| {
            let room = crate::html::MAX_COLUMNS - out.len();
            out.extend(std::iter::repeat_n(column, times.min(room)));
        };
        if !grouped {
            let (sizes, edges, background) = spec(&style);
            push(
                &mut out,
                TableColumn {
                    sizes,
                    edges,
                    background,
                    picture: line_picture_of(&style),
                    group: None,
                },
                span(child),
            );
        } else if child.columns().is_empty() {
            push(
                &mut out,
                TableColumn {
                    sizes: table_widths::Sizes::of(&style),
                    group,
                    ..TableColumn::default()
                },
                span(child),
            );
        } else {
            for col in child.columns() {
                if out.len() >= crate::html::MAX_COLUMNS {
                    break;
                }
                let mut full = full.clone();
                full.push(col);
                let col_style = css.resolve_step(&full, &style, resolve_ctx, false);
                let (sizes, edges, background) = spec(&col_style);
                push(
                    &mut out,
                    TableColumn {
                        sizes,
                        edges,
                        background,
                        picture: line_picture_of(&col_style),
                        group: group.clone(),
                    },
                    span(col),
                );
            }
        }
    }
    out
}

/// 行の集まり（`thead`・`tbody`・`tfoot`）。
#[derive(Debug)]
pub(super) struct RowGroup {
    pub(super) id: u32,
    pub(super) header: bool,
    pub(super) footer: bool,
    pub(super) edges: table_borders::Edges,
    pub(super) background: Option<[u8; 4]>,
    pub(super) picture: Option<Picture>,
    pub(super) valign: crate::css::CellVAlign,
}

/// 1 行の指定。行の数だけ持つので、ふつうの行が使わない指定は [`RowDecor`] に分ける。
#[derive(Debug)]
pub(super) struct RowSpec {
    pub(super) table: Arc<TableSpec>,
    pub(super) group: Option<Arc<RowGroup>>,
    pub(super) decor: Option<Box<RowDecor>>,
    pub(super) valign: crate::css::CellVAlign,
}

/// 行に書いた枠・背景・`height`。
#[derive(Debug)]
pub(super) struct RowDecor {
    edges: table_borders::Edges,
    background: Option<[u8; 4]>,
    picture: Option<Picture>,
    sizes: table_widths::Sizes,
}

impl RowSpec {
    /// この行のセルが指定を持たないときの寄せ。行、行の集まりの順に見て、無ければ中央。
    fn cell_valign(&self) -> crate::css::CellVAlign {
        use crate::css::CellVAlign::{Middle, Unset};
        let group = self.group.as_ref().map_or(Unset, |g| g.valign);
        [self.valign, group]
            .into_iter()
            .find(|v| *v != Unset)
            .unwrap_or(Middle)
    }

    pub(super) fn edges(&self) -> table_borders::Edges {
        self.decor.as_ref().map_or([None; 4], |d| d.edges)
    }

    pub(super) fn background(&self) -> Option<[u8; 4]> {
        self.decor.as_ref().and_then(|d| d.background)
    }

    pub(super) fn picture(&self) -> Option<&Picture> {
        self.decor.as_ref().and_then(|d| d.picture.as_ref())
    }

    /// 行の `height`（行を積む向きの長さ）。
    fn height(&self, vertical: bool) -> Option<f32> {
        self.decor.as_ref().and_then(|d| d.sizes.block(vertical))
    }

    pub(super) fn plain() -> Self {
        RowSpec {
            table: Arc::new(TableSpec {
                id: 0,
                edges: [None; 4],
                background: None,
                picture: None,
                columns: Vec::new(),
                sizes: Default::default(),
                collapse: false,
                spacing: (0.0, 0.0),
                empty_hide: false,
                fixed: false,
                wrapper: None,
                auto_margins: [false; 4],
                rtl: false,
                radius: [0.0; 4],
                around: (0.0, 0.0),
                own: (0.0, 0.0),
                wrapper_id: 0,
                beside: Default::default(),
            }),
            group: None,
            decor: None,
            valign: crate::css::CellVAlign::Unset,
        }
    }

    pub(super) fn is_header(&self) -> bool {
        self.group.as_ref().is_some_and(|g| g.header)
    }
}

/// 表の行（`tr`）の指定を、祖先の要素の鎖から作る。表の指定は、同じ表の要素の行で共に持つ。
#[allow(clippy::too_many_arguments)]
pub(super) fn row_spec_of(
    chain: &[(u32, std::sync::Arc<ComputedStyle>)],
    path: &[&ElemRef],
    settings: &LayoutSettings,
    css: &StyleSheet,
    resolve_ctx: &ResolveContext,
    cache: &mut std::collections::HashMap<u32, Arc<TableSpec>>,
    // 直前の行の集まり。同じ集まりの行は、指定を共に持つ。
    last_group: &mut Option<Arc<RowGroup>>,
    // 余白の向きと `%` の基準になる行の長さ。
    (vertical, length, paper): (bool, f32, bool),
) -> RowSpec {
    let last = chain.len() - 1;
    let row = &chain[last].1;
    let table_at = path[..last]
        .iter()
        .rposition(|e| tag_role(&e.tag) == Some(TableRole::Table));
    let id = table_at.map_or(0, |i| chain[i].0);
    // `table` の無い行（番号 0）は、行の指定から作るので、値が同じ間だけ使い回す。
    let table = match cache.get(&id).filter(|spec| {
        table_at.is_some()
            || (spec.collapse == row.border_collapse
                && spec.spacing == row.border_spacing
                && spec.empty_hide == (row.empty_cells == EmptyCells::Hide)
                && spec.fixed == (row.table_layout == TableLayout::Fixed)
                && spec.rtl == row.direction_rtl)
    }) {
        Some(spec) => Arc::clone(spec),
        None => {
            let st = table_at.map(|i| &chain[i].1);
            let inherited = st.unwrap_or(row);
            // 根の要素の背景はページの地。`body` の背景も地になるときがある。
            let ground_body = chain.first().is_some_and(|(_, html)| {
                body_is_ground(
                    path.get(1).is_some_and(|e| e.tag == "body"),
                    html,
                    paper || settings.background_color.is_some(),
                )
            });
            let wrapper = table_at.and_then(|i| {
                chain[..i]
                    .iter()
                    .enumerate()
                    .rev()
                    .find(|(depth, (_, st))| {
                        let ground = *depth == 0 || (*depth == 1 && ground_body);
                        st.border_width > 0.0
                            || (!ground && st.background_color.is_some())
                            || st.padding_sides.iter().any(|v| *v > 0.0)
                    })
                    .map(|(depth, (id, st))| (depth, *id, std::sync::Arc::clone(st)))
            });
            // 囲む箱の余白は箱が持つので、行の空きには足さない。
            let boxed = wrapper.as_ref().map(|(depth, ..)| *depth);
            let (wrapper_id, wrapper) = wrapper.map_or((0, None), |(_, id, st)| (id, Some(st)));
            // 表の分の余白は、段落と同じく祖先との和に範囲を当ててから、祖先の分を引く。
            let around = table_at.map_or((0.0, 0.0), |i| {
                line_margins(
                    &chain[..i],
                    vertical,
                    length,
                    None,
                    paper,
                    boxed,
                    true,
                    ground_body,
                )
            });
            let own = table_at.map_or((0.0, 0.0), |i| {
                let total = line_margins(
                    &chain[..=i],
                    vertical,
                    length,
                    None,
                    paper,
                    boxed,
                    true,
                    ground_body,
                );
                (total.0 - around.0, total.1 - around.1)
            });
            let spec = Arc::new(TableSpec {
                id,
                edges: st.map_or([None; 4], |st| table_borders::edges_of(st)),
                auto_margins: st.map_or([false; 4], |st| {
                    std::array::from_fn(|side| st.margin_auto & (1 << side) != 0)
                }),
                background: st.and_then(|st| faded(st.background_color, st.opacity)),
                picture: st.and_then(|st| picture_of(st)),
                collapse: inherited.border_collapse,
                spacing: inherited.border_spacing,
                empty_hide: inherited.empty_cells == EmptyCells::Hide,
                fixed: inherited.table_layout == TableLayout::Fixed,
                sizes: st.map_or_else(Default::default, |st| table_widths::Sizes::of(st)),
                columns: table_at.map_or_else(Vec::new, |i| {
                    column_specs(&path[..=i], &chain[i].1, css, resolve_ctx)
                }),
                wrapper,
                rtl: inherited.direction_rtl,
                radius: st.map_or([0.0; 4], |st| radii_of(st)),
                around,
                own,
                wrapper_id,
                beside: Default::default(),
            });
            cache.insert(id, Arc::clone(&spec));
            spec
        }
    };
    let group = path[table_at.map_or(0, |i| i + 1)..last]
        .iter()
        .rposition(|e| matches!(tag_role(&e.tag), Some(TableRole::RowGroup(_))))
        .map(|i| {
            let i = i + table_at.map_or(0, |i| i + 1);
            let st = &chain[i].1;
            match last_group {
                Some(group) if group.id == chain[i].0 => Arc::clone(group),
                _ => {
                    let group = Arc::new(RowGroup {
                        id: chain[i].0,
                        header: tag_role(&path[i].tag)
                            == Some(TableRole::RowGroup(GroupKind::Header)),
                        footer: tag_role(&path[i].tag)
                            == Some(TableRole::RowGroup(GroupKind::Footer)),
                        edges: table_borders::edges_of(st),
                        background: faded(st.background_color, st.opacity),
                        picture: line_picture_of(st),
                        valign: st.cell_valign,
                    });
                    *last_group = Some(Arc::clone(&group));
                    group
                }
            }
        });
    let decor = RowDecor {
        edges: table_borders::edges_of(row),
        background: faded(row.background_color, row.opacity),
        picture: line_picture_of(row),
        sizes: table_widths::Sizes::of(row),
    };
    let written = decor.edges != [None; 4]
        || decor.background.is_some()
        || decor.picture.is_some()
        || decor.sizes != table_widths::Sizes::default();
    RowSpec {
        table,
        group,
        decor: written.then(|| Box::new(decor)),
        valign: row.cell_valign,
    }
}

/// 角の丸い背景か枠。`edges` の色は、濃さを掛けた後の色。
pub(super) fn rounded_box(
    (x, y, w, h): (f32, f32, f32, f32),
    radius: [f32; 4],
    background: Option<[u8; 4]>,
    edges: Option<table_borders::Edges>,
) -> Vec<DisplayItem> {
    // 指定を丸ごと作るのは重いので、1 つを使い回し、枠に使う欄だけを毎回書き直す。
    thread_local! {
        static SCRATCH: std::cell::RefCell<ComputedStyle> = Default::default();
    }
    SCRATCH.with_borrow_mut(|style| {
        style.border_radii = radius;
        style.background_color = background;
        style.border_width = 0.0;
        style.border_widths = [0.0; 4];
        style.border_colors = [None; 4];
        style.border_styles = [None; 4];
        for (side, edge) in edges.into_iter().flatten().enumerate() {
            let Some(edge) = edge else { continue };
            style.border_widths[side] = edge.width;
            style.border_colors[side] = Some(edge.color);
            style.border_styles[side] = Some(edge.style);
            style.border_width = style.border_width.max(edge.width);
        }
        paint_box(style, x, y, w, h, &[], None, None)
    })
}

pub(super) struct TableCell {
    pub(super) items: Vec<Item>,
    pub(super) spec: Arc<CellSpec>,
}

/// A cell placed on the table grid (after colspan/rowspan
/// occupancy resolution).
pub(super) struct PlacedCell<'a> {
    pub(super) row: usize,
    pub(super) col: usize,
    pub(super) colspan: usize,
    /// 行の集まりの残りの行で切った `rowspan`。
    pub(super) rowspan: usize,
    pub(super) cell: &'a TableCell,
}

/// Assign each cell a grid position, skipping slots already
/// covered by an earlier cell's colspan/rowspan.
pub(super) fn place_cells(rows: &[TableRow]) -> (Vec<PlacedCell<'_>>, usize, bool) {
    let spans_rows = rows
        .iter()
        .any(|row| row.cells.iter().any(|c| c.spec.rowspan != 1));
    // 行をまたぐセルの無い表では、行の集まりを調べない。
    let left = spans_rows.then(|| rows_left_of(rows));
    let mut budget = table_borders::MAX_TABLE_SLOTS;
    let mut cut = false;
    // 行の順のセルの `(colspan, rowspan)`。
    let mut spans = Vec::with_capacity(rows.iter().map(|row| row.cells.len()).sum());
    for (r, row) in rows.iter().enumerate() {
        for cell in &row.cells {
            let colspan = cell.spec.colspan.max(1);
            let (rowspan, over_budget) = left.as_ref().map_or((1, false), |left| {
                covered_rows(&mut budget, colspan, cell.spec.rowspan, left[r])
            });
            cut |= over_budget;
            spans.push((colspan, rowspan));
        }
    }
    let mut next = spans.iter().copied();
    let grid = crate::html::place_in_grid(
        rows.iter()
            .map(|row| next.by_ref().take(row.cells.len()).collect::<Vec<_>>()),
        table_borders::MAX_TABLE_SLOTS,
    );
    #[cfg(test)]
    PLACED_TABLES.with(|tables| {
        tables.borrow_mut().push(
            grid.cells
                .iter()
                .zip(&spans)
                .map(|(&(r, c), &(colspan, rowspan))| (r, c, colspan, rowspan))
                .collect(),
        );
    });
    let cells = rows.iter().flat_map(|row| row.cells.iter()).zip(grid.cells);
    let placed = cells
        .zip(spans)
        .map(|((cell, (row, col)), (colspan, rowspan))| PlacedCell {
            row,
            col,
            colspan,
            rowspan,
            cell,
        })
        .collect();
    (placed, grid.columns, grid.dropped || cut)
}

/// 行ごとの、置いたセルの番号（`placed` の並びのまま）と、前の行から続く rowspan に
/// 覆われている行。行ごとに全部のセルを調べ直すと、行の数の 2 乗の時間になる。
pub(super) struct RowIndex {
    pub(super) cells: Vec<Vec<usize>>,
    pub(super) covered: Vec<bool>,
}

pub(super) fn index_rows(placed: &[PlacedCell], rows: usize) -> RowIndex {
    let mut cells = vec![Vec::new(); rows];
    // `covered[r]`: 自分より前の行で始まった rowspan が、行 r にもかかっている。
    let mut starts = vec![0i64; rows + 1];
    for (i, pc) in placed.iter().enumerate() {
        cells[pc.row].push(i);
        if pc.rowspan > 1 {
            let first = pc.row + 1;
            let last = (pc.row + pc.rowspan - 1).min(rows - 1);
            if first <= last {
                starts[first] += 1;
                starts[last + 1] -= 1;
            }
        }
    }
    let mut running = 0i64;
    let covered = starts[..rows]
        .iter()
        .map(|d| {
            running += d;
            running > 0
        })
        .collect();
    RowIndex { cells, covered }
}

/// 表を包む箱から見た、いま読んでいるブロックの場所。
pub(super) struct BlockPlace<'a> {
    /// ブロックが表の行なら、その指定。
    pub(super) row: Option<&'a RowSpec>,
    /// ブロックと祖先の、節の番号とスタイル。
    pub(super) chain: &'a [(u32, Arc<ComputedStyle>)],
    /// 祖先の深さごとの要素。
    pub(super) block_rows: &'a [ElemId],
    /// 直前のブロックの祖先。
    pub(super) previous: Option<ElemChain<'a>>,
    /// このブロックで表の指定を作った（表の最初の行）。
    pub(super) new_table: bool,
    /// 下の題を、表の後ろに置くまで持っている。
    pub(super) caption_waiting: bool,
}

/// 包む箱の前後の余白を表の前後に足すか（[`TableSpec::beside`]）を、ブロックの来る順から立てる。
/// `open` は、まだ閉じていない、包む箱を持つ表。
pub(super) fn mark_box_sides(open: &mut Vec<Arc<TableSpec>>, place: BlockPlace<'_>) {
    // このブロックが表の外なら、表は閉じた。包む箱の中にまだ中身があれば、後ろの余白は
    // 表の後ろに足さない。
    let inside = |id: u32| place.chain.iter().any(|(node, _)| *node == id);
    while let Some(t) = open.pop_if(|t| !inside(t.id)) {
        if inside(t.wrapper_id) {
            t.beside[1].store(true, Relaxed);
        }
    }
    let entered = place.row.filter(|row| {
        row.table.wrapper.is_some() && open.last().is_none_or(|t| !Arc::ptr_eq(t, &row.table))
    });
    if let Some(row) = entered {
        // 表の指定を作った行で、前のブロックが同じ箱にあれば、前の余白は表の前に足さない。
        // 入れ子の表の後で外の表に戻る行は、指定を作らない。
        let wrapper_row = place
            .chain
            .iter()
            .position(|(node, _)| *node == row.table.wrapper_id)
            .map(|depth| place.block_rows[depth]);
        let filled_before = place.new_table
            && place
                .previous
                .zip(wrapper_row)
                .is_some_and(|(previous, wrapper)| previous.ids().contains(&wrapper));
        if filled_before {
            row.table.beside[0].store(true, Relaxed);
        }
        open.push(Arc::clone(&row.table));
    }
    // 下の題は表の後ろに置くので、待っている間は、開いた表の後ろに囲む箱の中身がある。
    if place.caption_waiting {
        for table in open.iter() {
            table.beside[1].store(true, Relaxed);
        }
    }
}

/// 最初の `thead` の行を表の先頭へ、最初の `tfoot` の行を末尾へ移す。ほかの行の順は変えない。
/// 2 つ目以降の `thead`・`tfoot` は本体の行として書いた所に置く。
/// 移した行の字の範囲（章の中の字の位置）を返す。書いた所が移した先と同じ行は、移していない。
pub(super) fn order_row_groups(rows: &mut [TableRow]) -> impl Iterator<Item = (u32, u32)> {
    let first = |footer: bool| {
        rows.iter()
            .filter(|row| Arc::ptr_eq(&row.spec.table, &rows[0].spec.table))
            .filter_map(|row| row.spec.group.as_ref())
            .find(|g| if footer { g.footer } else { g.header })
            .map(|g| g.id)
    };
    let (head, foot) = (first(false), first(true));
    let none = [None, None];
    if head.is_none() && foot.is_none() {
        return none.into_iter().flatten();
    }
    let place = |row: &TableRow| {
        let id = row.spec.group.as_ref().map(|g| g.id);
        match id {
            Some(_) if id == head => 0u8,
            Some(_) if id == foot => 2,
            _ => 1,
        }
    };
    // 書いた順のままの表は、移した行が無い。
    if rows.is_sorted_by_key(place) {
        return none.into_iter().flatten();
    }
    // `thead` は前に本体の行があるとき、`tfoot` は後ろに本体や `thead` の行があるときに移る。
    let head_moves = rows
        .iter()
        .skip_while(|row| place(row) == 0)
        .any(|row| place(row) == 0);
    let foot_moves = rows
        .iter()
        .skip_while(|row| place(row) != 2)
        .any(|row| place(row) != 2);
    let mut moved = none;
    for (kind, moves) in [(0u8, head_moves), (2, foot_moves)] {
        if moves {
            moved[usize::from(kind / 2)] =
                glyph_extent(rows.iter_mut().filter(|r| place(r) == kind));
        }
    }
    rows.sort_by_key(place);
    moved.into_iter().flatten()
}

/// `rows` の升の字の、章の中の位置の範囲。注釈の字は数えない。字が無ければ `None`。
fn glyph_extent<'a>(rows: impl Iterator<Item = &'a mut TableRow>) -> Option<(u32, u32)> {
    rows.flat_map(|row| &mut row.cells)
        .filter_map(|cell| text_extent(&mut cell.items))
        .reduce(|(lo, hi), (next_lo, next_hi)| (lo.min(next_lo), hi.max(next_hi)))
}

pub(super) struct TableRow {
    pub(super) cells: Vec<TableCell>,
    pub(super) spec: Arc<RowSpec>,
}

/// 列の数の上限を超える升は、次の行に置く（字は落とさない）。列は、上の行から続く升を飛ばした
/// 後で数える。超えた行があれば `true`。
pub(super) fn wrap_columns(rows: &mut Vec<TableRow>) -> (bool, bool) {
    let max = crate::html::MAX_COLUMNS;
    // 上の行から続く升を全部足しても上限に届かない表は、並びに手を付けない。
    let (mut widest, mut spanning) = (0usize, 0usize);
    for row in rows.iter() {
        let mut width = 0usize;
        for cell in &row.cells {
            let span = cell.spec.colspan.max(1);
            width = width.saturating_add(span);
            if cell.spec.rowspan != 1 {
                spanning = spanning.saturating_add(span);
            }
        }
        widest = widest.max(width);
    }
    if widest.saturating_add(spanning) <= max {
        return (false, false);
    }
    let left = rows_left_of(rows);
    let mut budget = table_borders::MAX_TABLE_SLOTS;
    let mut slots = crate::html::Slots::new(table_borders::MAX_TABLE_SLOTS);
    let (mut over, mut cut) = (false, false);
    for (r, row) in std::mem::take(rows).into_iter().enumerate() {
        let mut cells: Vec<TableCell> = Vec::new();
        let mut column = 0usize;
        for mut cell in row.cells {
            let mut span = cell.spec.colspan.max(1);
            column = slots.free_from(column);
            if column + span > max && !cells.is_empty() {
                over = true;
                rows.push(TableRow {
                    cells: std::mem::take(&mut cells),
                    spec: Arc::clone(&row.spec),
                });
                slots.end_row();
                column = slots.free_from(0);
            }
            // 行の先頭でも入りきらない升は、空いた分の幅にする。
            if column + span > max {
                over = true;
                span = max - column;
                Arc::make_mut(&mut cell.spec).colspan = span;
            }
            // `place_cells` と同じく、行の集まりの終わりで切り、予算を超える結合は効かせない。
            let (rowspan, over_budget) =
                covered_rows(&mut budget, span, cell.spec.rowspan, left[r]);
            cut |= over_budget;
            slots.cover(column, span, rowspan);
            column += span;
            cells.push(cell);
        }
        rows.push(TableRow {
            cells,
            spec: row.spec,
        });
        slots.end_row();
    }
    (over, cut)
}

/// 行ごとの、同じ行の集まりに残る行の数（`rows_left`）。
fn rows_left_of(rows: &[TableRow]) -> Vec<usize> {
    crate::html::rows_left(rows.iter().map(|row| {
        (
            Arc::as_ptr(&row.spec.table) as usize,
            row.spec.group.as_ref().map(|g| g.id),
        )
    }))
}

/// `rowspan` のうち効かせる行の数と、予算を超えて効かせなかったか。
fn covered_rows(budget: &mut usize, colspan: usize, rowspan: usize, left: usize) -> (usize, bool) {
    let wanted = crate::html::clip_rowspan(rowspan, left);
    let rows = crate::html::within_budget(budget, colspan, wanted);
    (rows, rows != wanted)
}

/// Max-content length of a cell: the longest unbroken segment
/// (between `<br>`s) at full width.
pub(super) fn content_len(items: &[Item]) -> f32 {
    let mut best = 0.0f32;
    let mut segment = 0.0f32;
    // 区間の終わりの空白の幅。行の終わりでは消える（CSS Text 3 §4.1.2）。
    let mut spaces = 0.0f32;
    // 独立した行の式の中。
    let mut own_line = false;
    // 区間に項目がある。行の頭の空きは、行を組むときに消える。
    let mut started = false;
    // 右の端の側を空ける長さ。
    let mut inset = 0.0f32;
    for item in items {
        match item {
            Item::EndInset(px) => {
                best = best.max(segment - spaces + inset);
                (segment, spaces, started) = (0.0, 0.0, false);
                inset = *px;
            }
            Item::Break(_) => {
                best = best.max(segment - spaces + inset);
                (segment, spaces, started) = (0.0, 0.0, false);
            }
            // 独立した行の式の前後は、行が分かれる。ほかの揃えの指定は分けない。
            Item::AlignChange(_, every_line) => {
                if *every_line || own_line {
                    best = best.max(segment - spaces + inset);
                    (segment, spaces, started) = (0.0, 0.0, false);
                }
                own_line = *every_line;
            }
            // ぶら下げ（負の字下げ）は、列を狭めない。
            Item::Indent(px) => {
                segment += px.max(0.0);
                spaces = 0.0;
                started = true;
            }
            Item::Space(px, _) => {
                if started {
                    segment += px;
                    spaces += px;
                }
            }
            other => {
                started = true;
                let advance = other.advance();
                segment += advance;
                spaces = match other {
                    Item::Glyph(g) if g.ch == ' ' => spaces + advance,
                    _ => 0.0,
                };
            }
        }
    }
    best.max(segment - spaces + inset)
}

/// Min-content length of a cell: the longest unbreakable unit
/// (one glyph, one sideways word, one ruby base, or the glyphs that
/// kinsoku keeps on one line). Below this a
/// column would clip content instead of wrapping it.
/// 組にして、式を縮めない幅と、下限まで縮めた幅を返す。式の無いセルでは 2 つは同じ。
pub(super) fn min_content_len(items: &[Item], available: f32) -> (f32, f32) {
    // 折り返さない印でつながる項目は、合わせて 1 つ。
    let mut best = 0.0f32;
    let mut shrunk = 0.0f32;
    let mut run = 0.0f32;
    // 直前の字の項目との間の空き。つながる並びの中なら、並びの幅に含める。
    let mut space = 0.0f32;
    // 行の頭の字下げ。最初の並びの幅に含める。
    let mut lead = 0.0f32;
    // 直前の字の項目の末尾が、行末に置けない字（始め括弧など）か。
    let mut after_opening = false;
    // 右の端の側を空ける長さと、それを足した幅。
    let mut inset = 0.0f32;
    let mut inset_best = 0.0f32;
    let mut inset_shrunk = 0.0f32;
    // `anywhere` の字のまとまりの、ここまでの幅。
    let mut cluster = 0.0f32;
    // 縦組みの語は、分ける位置の印を入れて数える。写すのは、その語の項目だけ。
    let mut next = 0;
    let words = std::iter::from_fn(|| {
        let item = items.get(next)?;
        let Some(word) = word_runs::lazy_word(item) else {
            next += 1;
            return Some(std::borrow::Cow::Borrowed(std::slice::from_ref(item)));
        };
        let end = next + word_runs::word_len(items, next);
        let mut pieces = items[next..end].to_vec();
        word.expand(&mut pieces);
        next = end;
        Some(std::borrow::Cow::Owned(pieces))
    });
    for chunk in words {
        for item in chunk.iter() {
            if let Item::Space(width, _) = item {
                space += width;
            }
            // 語を分ける所で折り返す行には、ハイフンの幅も要る。
            if let Item::Hyphen { glyph, .. } = item {
                best = best.max(run + glyph.advance);
                shrunk = shrunk.max(run + glyph.advance);
                if inset > 0.0 {
                    inset_best = inset_best.max(run + glyph.advance + inset);
                    inset_shrunk = inset_shrunk.max(run + glyph.advance + inset);
                }
            }
            if matches!(item, Item::Break(_)) {
                (run, space, lead) = (0.0, 0.0, 0.0);
            }
            if let Item::Indent(px) = item {
                lead += px.max(0.0);
            }
            if let Item::EndInset(px) = item {
                // 空ける前後の並びは、行が分かれている。
                inset = *px;
                (run, space, lead) = (0.0, 0.0, 0.0);
                continue;
            }
            if matches!(item, Item::Indent(_) | Item::Space(..) | Item::Break(_)) {
                after_opening &= !matches!(item, Item::Break(_));
                continue;
            }
            // 場所を取らない字（方向の制御や重ねる記号）は、前後の字のつながりを変えない。
            if matches!(item, Item::Glyph(_)) && item.advance() == 0.0 {
                continue;
            }
            // `anywhere` の字は、どこでも折り返せるものとして最小の幅を数える。
            if let Some(width) = anywhere_width(item) {
                // まとまりの続きの字は `anywhere` でも分けないので、前の字と合わせて数える。
                cluster = match item {
                    Item::Glyph(g) if g.flags.held() => cluster + width,
                    _ => width,
                };
                let width = cluster + std::mem::take(&mut lead);
                best = best.max(width);
                shrunk = shrunk.max(width);
                if inset > 0.0 {
                    inset_best = inset_best.max(width + inset);
                    inset_shrunk = inset_shrunk.max(width + inset);
                }
                run = 0.0;
                after_opening = false;
                continue;
            }
            if let Item::Math { extra, .. } = item {
                // 式の幅は、分けられる区間の幅。
                let width = item.min_width();
                let lead = std::mem::take(&mut lead);
                let small = width * (math::MIN_FORMULA_SCALE / extra.scale).min(1.0);
                best = best.max(width + lead);
                shrunk = shrunk.max(small + lead);
                if inset > 0.0 {
                    inset_best = inset_best.max(width + lead + inset);
                    inset_shrunk = inset_shrunk.max(small + lead + inset);
                }
                (run, space) = (0.0, 0.0);
                continue;
            }
            let gap = std::mem::take(&mut space);
            // 行頭に置けない約物は前の字と、行末に置けない括弧は次の字と、行を分けられない。分けて
            // 数えると列がその分狭くなり、行が列の外へ出る。
            let was_after = std::mem::replace(
                &mut after_opening,
                item.kinsoku_tail_char().is_some_and(end_prohibited),
            );
            let glued =
                item.joined() || was_after || item.kinsoku_head_char().is_some_and(head_prohibited);
            // 分けられる語は、割らずに断片の幅を順に数える。分ける位置の無い語は `/` の後で割れる。
            let cuts = match item {
                Item::Sideways(word, split) => {
                    // 語を分ける位置と `/` の後の、どちらでも割れる。前者で割ればハイフンが付く。
                    let mut points: Vec<(usize, f32)> = split.as_ref().map_or_else(Vec::new, |s| {
                        let hyphen = s.hyphen.advance;
                        s.points(word).iter().map(|&p| (p, hyphen)).collect()
                    });
                    points.extend(slash_points(word).into_iter().map(|p| (p, 0.0)));
                    points.sort_by_key(|&(p, _)| p);
                    points.dedup_by_key(|&mut (p, _)| p);
                    (!points.is_empty()).then_some((word, points))
                }
                _ => None,
            };
            if let Some((word, points)) = cuts {
                let mut start = 0;
                let mut first = glued;
                for &(point, hyphen_advance) in points.iter().chain([(word.len(), 0.0)].iter()) {
                    let width: f32 = word
                        .get(start..point)
                        .into_iter()
                        .flatten()
                        .map(|g| g.advance)
                        .sum();
                    if std::mem::take(&mut first) {
                        run += gap + width + std::mem::take(&mut lead);
                    } else {
                        run = width + std::mem::take(&mut lead);
                    }
                    // ハイフンで割る所で行が終わると、その幅も要る。
                    best = best.max(run + hyphen_advance);
                    shrunk = shrunk.max(run + hyphen_advance);
                    if inset > 0.0 {
                        inset_best = inset_best.max(run + hyphen_advance + inset);
                        inset_shrunk = inset_shrunk.max(run + hyphen_advance + inset);
                    }
                    start = point;
                }
                continue;
            }
            let mut width = item.advance();
            // 表に入る長さのルビは割らずに数える。表より長いルビは行で分けるので、いちばん
            // 広いまとまりが入ればよい。
            if let Item::Ruby { base, rt, .. } = item {
                if width > available {
                    width = ruby_cluster_width(base, rt).min(available);
                }
            }
            if glued {
                run += gap + width + std::mem::take(&mut lead);
            } else {
                run = width + std::mem::take(&mut lead);
            }
            best = best.max(run);
            shrunk = shrunk.max(run);
            if inset > 0.0 {
                inset_best = inset_best.max(run + inset);
                inset_shrunk = inset_shrunk.max(run + inset);
            }
        }
    }
    (best.max(inset_best), shrunk.max(inset_shrunk))
}

/// `overflow-wrap: anywhere` の本文の項目なら、その中の一番広い字の送り。
pub(super) fn anywhere_width(item: &Item) -> Option<f32> {
    // 割注は行をまたげるので、いちばん長い 1 字が入ればよい。
    if let Item::Warichu { content, .. } = item {
        return Some(content.iter().map(Item::advance).fold(0.0, f32::max));
    }
    let anywhere = |g: &Glyph| matches!(g.wrap, WordWrap::Anywhere | WordWrap::LineAnywhere);
    match item {
        Item::Glyph(g) if anywhere(g) => Some(g.advance),
        Item::Sideways(glyphs, _) if glyphs.first().is_some_and(anywhere) => Some(
            glyphs
                .chunk_by(|_, b| b.flags.held())
                .map(|c| c.iter().map(|g| g.advance).sum::<f32>())
                .fold(0.0, f32::max),
        ),
        _ => None,
    }
}

/// Lay out a table (consecutive `<tr>` rows of one `<table>`), honouring
/// `colspan`/`rowspan` via grid placement. 列の並ぶ向き（inline）と行を積む向き（block）で
/// 組み、描く直前に紙の上の向きへ写す: 横組みは行を上から下へ積み、縦組みは右から左へ積んで
/// セルを上から下へ並べる。A row-span that would cross a page break moves whole to the
/// next page when it starts there; page breaks never split an already-started span.
/// `false` は、取り消しや上限で、残りを組まないこと。
pub(super) fn emit_table(
    paged: &mut Pager,
    flow: &mut Flow,
    run: LayoutRun,
    rows: &[TableRow],
    (book, bg_cache): (&Book, &mut ImageCache),
) -> bool {
    let vertical = flow.open[0].vertical;
    let pitch = flow.pitch;
    let settings = run.settings;
    let shared = run.shared;
    let over_slots = &run.state.table_over_slots;
    let geo = paged.geo;
    let geo = &geo;
    let (text_w, text_h) = (paged.text_w, paged.text_h);
    // 行を積む向きの 1 ページの長さ。紙の版面は大きい値で、表の中では改ページしない。
    let cross_limit = paged.flow_cross(vertical);
    let (placed, cell_cols, dropped) = place_cells(rows);
    if cell_cols == 0 {
        return true;
    }
    let spec = std::sync::Arc::clone(&rows[0].spec.table);
    let cols = spec
        .columns
        .iter()
        .rposition(|c| c.sizes.inline(vertical).0.is_some())
        .map_or(cell_cols, |last| cell_cols.max(last + 1));
    let n = rows.len();
    let over = n.saturating_mul(cols) > MAX_TABLE_SLOTS;
    let collapse = spec.collapse && !over;
    if dropped || (spec.collapse && over) {
        over_slots.set(true);
    }
    // 列の向きと行の向きのすき間。`border-spacing` は横と縦で書く。
    let (space_i, space_b) = if collapse {
        (0.0, 0.0)
    } else if vertical {
        (spec.spacing.1, spec.spacing.0)
    } else {
        spec.spacing
    };
    let rtl = spec.rtl && !vertical;
    let logical = |edges: &table_borders::Edges| {
        table_borders::logical(&table_borders::mirrored(edges, rtl), vertical)
    };
    let inline_len = if vertical { text_h } else { text_w };
    let mut block_len = cross_limit;
    let table_edges = logical(&spec.edges);
    // `separate` の表の枠の幅（行の前・後、列の始め・終わり）。
    let frame: [f32; 4] = std::array::from_fn(|side| {
        if collapse {
            0.0
        } else {
            table_edges[side].map_or(0.0, |e| e.width)
        }
    });
    // 表を囲む箱の余白と枠（列の始め・終わり、行の前・後）。
    let wrap_insets = spec
        .wrapper
        .as_deref()
        .map_or((0.0, 0.0, 0.0, 0.0), |st| box_insets(st, vertical));
    // 表の前後に同じ箱のブロックがある側は、そのブロックが取る余白を重ねない（枠は残す）。
    let mut wrap_insets = wrap_insets;
    if let Some(st) = spec.wrapper.as_deref() {
        let p = st.padding_sides;
        let (before, after) = if vertical { (p[1], p[3]) } else { (p[0], p[2]) };
        let [has_before, has_after] = spec.beside.each_ref().map(|b| b.load(Relaxed));
        if has_before {
            wrap_insets.2 -= before;
        }
        if has_after {
            wrap_insets.3 -= after;
        }
    }
    // `box_insets` は横組みで左・右の順なので、右から左では入れ替える。
    let wrap_insets = if rtl {
        (wrap_insets.1, wrap_insets.0, wrap_insets.2, wrap_insets.3)
    } else {
        wrap_insets
    };
    let grid = collapse.then(|| table_borders::Grid::resolve(rows, &placed, cols, vertical, rtl));
    // 格子の線の帯の幅。`separate` では 0。
    let vband = grid
        .as_ref()
        .map_or_else(|| vec![0.0; cols + 1], |g| g.column_bands());
    let hband = grid
        .as_ref()
        .map_or_else(|| vec![0.0; n + 1], |g| g.row_bands());
    let edge_width = |i: usize, side: usize| {
        if collapse {
            0.0
        } else {
            logical(&placed[i].cell.spec.edges)[side].map_or(0.0, |e| e.width)
        }
    };
    // セルの中身のまわりの幅（枠と余白）。列の始め・終わり、行の前・後の順。
    let insets_of = |i: usize| -> (f32, f32, f32, f32) {
        // 指定の無いセル（組版が足したセル）は、字の大きさの 0.22 倍。`td`・`th` の余白は既定の CSS が持つ。
        let padding = placed[i]
            .cell
            .spec
            .padding
            .map(|p| p.unwrap_or(settings.font_size * 0.22));
        let padding =
            table_borders::logical_padding(&table_borders::mirrored(&padding, rtl), vertical);
        // 並びを持たず、使うたびに作る（セルごとに 4 辺を覚えると、表の分だけ記憶が増える）。
        let edges = if collapse {
            [None; 4]
        } else {
            logical(&placed[i].cell.spec.edges)
        };
        let edge = |side: usize| edges[side].map_or(0.0, |e| e.width);
        use table_borders::{AFTER, BEFORE, END, START};
        (
            padding[START] + edge(START),
            padding[END] + edge(END),
            padding[BEFORE] + edge(BEFORE),
            padding[AFTER] + edge(AFTER),
        )
    };
    // 同じ指定のセルは指定を共に持つので、指定ごとに 1 回求めれば足りる。
    let last_insets = std::cell::Cell::new(None);
    let insets = |i: usize| -> (f32, f32, f32, f32) {
        let spec = Arc::as_ptr(&placed[i].cell.spec);
        match last_insets.get() {
            Some((from, value)) if from == spec => value,
            _ => {
                let value = insets_of(i);
                last_insets.set(Some((spec, value)));
                value
            }
        }
    };
    // 表の外の要素と表の `margin`。右から左では左右を入れ替える。
    let swap = |(start, end): (f32, f32)| if rtl { (end, start) } else { (start, end) };
    let (around, own) = (swap(spec.around), swap(spec.own));
    // 表を入れる行の長さ（表の幅の `%` の基準）。
    let line = (inline_len - around.0 - around.1 - wrap_insets.0 - wrap_insets.1).max(10.0);
    // 表の `margin` を引いた、表が使える長さ。
    let room = (line - own.0 - own.1).max(10.0);
    // すき間の和が行の長さの半分を超える表は、半分に収まるまですき間を縮める。
    let space_i = space_i.min(line * 0.5 / (cols + 1) as f32);
    // 列の外に使う長さ（すき間・線の帯と、`separate` の表の枠）。
    let inner = space_i * (cols + 1) as f32 + vband.iter().sum::<f32>();
    let outer = inner + frame[table_borders::START] + frame[table_borders::END];
    let avail = (room - outer).max(10.0);
    let gaps: Vec<f32> = vband.iter().map(|band| space_i + band).collect();
    let extra: Vec<f32> = (0..placed.len())
        .map(|i| {
            let (start, end, _, _) = insets(i);
            start + end
        })
        .collect();
    // 中身の (折り返せる最小, 式を下限まで縮めた最小, 折り返さない長さ)。
    let measured: Vec<(f32, f32, f32)> = placed
        .iter()
        .zip(&extra)
        .map(|(pc, pad)| {
            let (full, shrunk) = min_content_len(&pc.cell.items, avail - pad);
            (full, shrunk, content_len(&pc.cell.items))
        })
        .collect();
    let columns = table_widths::measure(
        &placed,
        cols,
        &spec.columns,
        vertical,
        settings.font_size,
        &extra,
        &gaps,
        |i| {
            let (full, shrunk, content) = measured[i];
            if placed[i].cell.spec.nowrap {
                (content, content, content)
            } else {
                (full, shrunk, content)
            }
        },
    );
    // 指定の長さを、列の幅の和にする。`border-box` の表の幅は枠を含む。
    let (width, min_width, max_width) = spec.sizes.inline(vertical);
    let frames = if spec.sizes.border_box { outer } else { inner };
    let floor = table_widths::min_total(&columns);
    let of_columns = |len: f32| (len - frames).max(floor);
    let mut total = match width {
        Some(len) => of_columns(len.resolve(line)),
        None => table_widths::auto_total(&columns, avail),
    };
    if let Some(len) = max_width {
        total = total.min(of_columns(len.resolve(line)));
    }
    if let Some(len) = min_width {
        total = total.max(of_columns(len.resolve(line)));
    }
    let total = total.min(avail);
    // `fixed` は表の幅があるときだけ。
    let widths = if spec.fixed && width.is_some() {
        table_widths::fixed(
            &placed,
            cols,
            &spec.columns,
            vertical,
            &extra,
            (total, avail),
            settings.font_size,
        )
    } else {
        table_widths::distribute(&columns, total)
    };
    // `collapse` の線は画素の並びに寄せる（線と交点の継ぎ目が薄くならない）。
    let snap = |v: f32| if collapse { v.round() } else { v };
    let mut widths = widths;
    if collapse {
        let fits = widths.iter().map(|w| w.ceil()).sum::<f32>() <= avail;
        for w in &mut widths {
            *w = if fits { w.ceil() } else { w.floor() };
        }
    }
    // `margin: auto` の表は、行の余りを始めの側か両側に分ける。
    let (auto_start, auto_end) = if vertical {
        (spec.auto_margins[0], spec.auto_margins[2])
    } else {
        (spec.auto_margins[3], spec.auto_margins[1])
    };
    let (auto_start, auto_end) = if rtl {
        (auto_end, auto_start)
    } else {
        (auto_start, auto_end)
    };
    let spare = (room - outer - widths.iter().sum::<f32>()).max(0.0);
    let auto_offset = match (auto_start, auto_end) {
        (true, true) => spare / 2.0,
        (true, false) => spare,
        _ => 0.0,
    };
    let inline0 = snap(
        (if vertical { geo.top } else { geo.left })
            + around.0
            + own.0
            + auto_offset
            + wrap_insets.0
            + frame[table_borders::START]
            + space_i,
    );
    let col_pos: Vec<f32> = {
        let mut positions = Vec::with_capacity(cols);
        let mut at = inline0 + vband[0];
        for (c, w) in widths.iter().enumerate() {
            positions.push(at);
            at += w + space_i + vband[c + 1];
        }
        positions
    };
    // 位置の差でなく幅の和で数える（丸めの誤差で字が折り返さないように）。
    let span_w = |pc: &PlacedCell| -> f32 {
        // `cols` はどのセルの終わりより大きいか同じ。
        let end = pc.col + pc.colspan;
        widths[pc.col..end].iter().sum::<f32>()
            + (pc.col + 1..end).map(|c| space_i + vband[c]).sum::<f32>()
    };
    let advance = if vertical { pitch } else { pitch * 0.9 };
    // 1 行の厚み。紙の版面の行は本の行の高さで積む。
    let step_of = |line: &Line| {
        if shared.paper {
            line_cross_advance(line, pitch, vertical)
        } else {
            // 位置と同じ行の厚みにする（画像の行は送りより厚い。`line_slots`）。
            tall_image_step(line, pitch, vertical).map_or(advance, |step| step.max(advance))
        }
    };
    // Wrap every cell once; row sizes from single-rowspan cells, then grow the last
    // spanned row for rowspan cells.
    let mut wrapped: Vec<Vec<Line>> = Vec::with_capacity(placed.len());
    for (i, pc) in placed.iter().enumerate() {
        // 取り消されたら、表は置かない。
        if shared.cancelled() {
            return true;
        }
        let (start, end, _, _) = insets(i);
        let len = span_w(pc) - (start + end);
        // 紙の版面のセルの画像は、段落や箱と同じく、宣言した大きさのまま置く。
        let mut items = match shared.paper {
            true => std::borrow::Cow::Borrowed(pc.cell.items.as_slice()),
            false => {
                // 画像のある行が 1 ページに入るように、表の間隔と余白と枠の分を引く。表の間隔は、
                // 横組みは行の前後に、縦組みは行の後ろだけに置く。
                let (_, _, before, after) = insets(i);
                let gaps = if vertical { space_b } else { 2.0 * space_b };
                let across = cross_limit - gaps - before - after;
                images_within(&pc.cell.items, len.max(10.0), across.max(10.0))
            }
        };
        cap_cell_spaces(&mut items, len, settings.font_size);
        let mut breaker = LineBreaker::with_style(
            &items,
            pc.cell.spec.align,
            &pc.cell.spec.line_style,
            Strut::boxed(pitch, pc.cell.spec.height, vertical),
        );
        // 列が紙の幅に収まらないときは、`nowrap` でも折り返す（字を紙の外に出さない）。
        breaker.nowrap = pc.cell.spec.nowrap && measured[i].2 <= len + 0.5;
        breaker.shared = Some(shared);
        // ぶら下げは、行末の側の内側の余白まで（枠は足さない）。
        breaker.overflow_room = end - edge_width(i, table_borders::END);
        let mut lines = Vec::new();
        while let Some(line) = breaker.next_line(len.max(10.0)) {
            lines.push(line);
        }
        wrapped.push(lines);
    }
    // 行の厚みが行ごとに違うセル（紙の版面、背の高い画像の行のあるセル）。
    let slotted: Vec<bool> = wrapped
        .iter()
        .map(|lines| has_image_line(lines) || shared.paper)
        .collect();
    // 中身の行の、行を積む向きの長さ。
    let content_of = |i: usize| {
        let lines = &wrapped[i];
        let extent: f32 = if slotted[i] {
            lines.iter().map(step_of).sum()
        } else {
            lines.len() as f32 * advance
        };
        // 横組みは、背の高い式の分を足す。
        if vertical {
            extent.max(pitch)
        } else {
            let added: f32 = fit_rows(lines, step_of)
                .iter()
                .map(|(_, fit)| fit.extra)
                .sum();
            extent + added
        }
    };
    let contents: Vec<f32> = (0..placed.len()).map(content_of).collect();
    let need = |i: usize| {
        let (_, _, before, after) = insets(i);
        let content = contents[i] + before + after;
        // セルの `height`。`border-box` の指定は枠と余白を含む。
        let sizes = &placed[i].cell.spec.sizes;
        let height = sizes.block(vertical).map_or(0.0, |h| {
            if sizes.border_box {
                h
            } else {
                h + before + after
            }
        });
        content.max(height)
    };
    let mut row_size: Vec<f32> = rows
        .iter()
        .map(|row| pitch.max(row.spec.height(vertical).unwrap_or(0.0)))
        .collect();
    for (i, pc) in placed.iter().enumerate() {
        if pc.rowspan == 1 {
            row_size[pc.row] = row_size[pc.row].max(need(i));
        }
    }
    // 行の間のすき間（`separate` は `border-spacing`、`collapse` は線の帯）。
    let gap = |j: usize| space_b + hband[j];
    for (i, pc) in placed.iter().enumerate() {
        if pc.rowspan > 1 {
            let last = pc.row + pc.rowspan - 1;
            let have: f32 = row_size[pc.row..=last].iter().sum::<f32>()
                + (pc.row + 1..=last).map(gap).sum::<f32>();
            let need = need(i);
            if need > have {
                row_size[last] += need - have;
            }
        }
    }
    if collapse {
        for size in &mut row_size {
            *size = size.ceil();
        }
    }
    // 表の `height` が行の和より大きいときは、足りない分を行の大きさの比で配る。
    if let Some(asked) = spec.sizes.block(vertical) {
        let spacing: f32 = (0..=n).map(gap).sum();
        let outside = frame[table_borders::BEFORE] + frame[table_borders::AFTER];
        let asked = if spec.sizes.border_box {
            asked - outside
        } else {
            asked
        };
        let have: f32 = row_size.iter().sum();
        let extra = asked - spacing - have;
        if extra > 0.0 && have > 0.0 {
            for size in &mut row_size {
                *size += extra * *size / have;
            }
            if collapse {
                for size in &mut row_size {
                    *size = size.ceil();
                }
            }
        }
    }
    let row_index = index_rows(&placed, n);
    let mut fragment = TableFragment::default();
    let paint = TablePaint {
        spec: &spec,
        collapse,
        rows,
        placed: &placed,
        grid: grid.as_ref(),
        widths: &widths,
        col_pos: &col_pos,
        vband: &vband,
        hband: &hband,
        frame,
        wrap_insets,
        space_i,
        space_b,
        geo,
        vertical,
        mirror: rtl.then_some(2.0 * geo.left + text_w),
        row_size: &row_size,
        pictures: None,
    };
    // セルに塗る物（背景か枠）が 1 つも無い表は、セルごとの描画を飛ばす。
    let paints = placed
        .iter()
        .any(|pc| pc.cell.spec.background.is_some() || pc.cell.spec.edges != [None; 4])
        || rows.iter().any(|row| {
            row.spec.background().is_some()
                || row
                    .spec
                    .group
                    .as_ref()
                    .is_some_and(|g| g.background.is_some())
        })
        || spec.columns.iter().any(|c| {
            c.background.is_some() || c.group.as_ref().is_some_and(|g| g.background.is_some())
        });
    let pictured = spec.picture.is_some()
        || spec
            .columns
            .iter()
            .any(|c| c.picture.is_some() || c.group.as_ref().is_some_and(|g| g.picture.is_some()))
        || rows.iter().any(|row| {
            row.spec.picture().is_some()
                || row.spec.group.as_ref().is_some_and(|g| g.picture.is_some())
        })
        || placed.iter().any(|pc| pc.cell.spec.picture.is_some());
    let paint = TablePaint {
        pictures: pictured.then(|| std::cell::RefCell::new(paint.pictures_of(book, bg_cache))),
        ..paint
    };
    let paints = paints || pictured;
    // 分けるセル `i` の中の行（字の並び）の置き方。
    let rows_of = |i: usize| -> Vec<RowAt> {
        let mut at_line = 0usize;
        // ここまでの行の厚みと、足した分。
        let (mut before, mut added) = (0.0, 0.0);
        // 送りより厚い画像の行が、多く取った分の合計。
        let mut taller = 0.0;
        fit_rows(&wrapped[i], step_of)
            .into_iter()
            .zip(&wrapped[i])
            .map(|((_, fit), line)| {
                #[cfg(test)]
                LINE_WORK.set(LINE_WORK.get() + 1);
                let step = step_of(line);
                // 流し込みの行の位置は番号から掛けて出す（足し込むと端数が変わる）。
                let at = if shared.paper {
                    before
                } else {
                    at_line as f32 * advance + taller
                };
                let row = RowAt {
                    step,
                    at,
                    added,
                    fit,
                };
                at_line += 1;
                before += step;
                taller += step - advance;
                // 横組みは、背の高い式と画像の行の下を空ける。
                if !vertical {
                    added += fit.extra;
                }
                row
            })
            .collect()
    };
    // 分けるセル `i` の行 `lines` を置く。`top` は先頭の行の始めで、`skip` はその行より前の長さ。
    let place_lines =
        |page: &mut Page, i: usize, lines: &[Line], rows: &[RowAt], top: f32, skip: f32| {
            let pc = &placed[i];
            let (pad_start, pad_end, _, _) = insets(i);
            let inline = col_pos[pc.col];
            let length = (span_w(pc) - (pad_start + pad_end)).max(10.0);
            for (line, row) in lines.iter().zip(rows) {
                #[cfg(test)]
                LINE_WORK.set(LINE_WORK.get() + 1);
                let at = top + row.at + row.added - skip;
                let step = row.step;
                if vertical {
                    let x_center = geo.width - geo.right - at - step * 0.5;
                    emit_column(page, line, x_center, inline + pad_start, step, length);
                } else {
                    emit_row(
                        page,
                        line,
                        geo.top + at,
                        paint.across(inline + pad_start, length),
                        step,
                        row.fit,
                        (length - end_inset(line)).max(10.0),
                    );
                }
            }
        };
    // 欠片の先頭の行の始め。`lead` は行を積む向きの今の位置から空ける長さ。
    let start_of = |cursor: f32, lead: f32| {
        // 行を積む向きの紙の上の位置を整数にする。
        let origin = if vertical {
            geo.width - geo.right
        } else {
            geo.top
        };
        if collapse {
            let at = if vertical {
                origin - (cursor + lead)
            } else {
                origin + (cursor + lead)
            };
            (at.round() - origin).abs()
        } else {
            cursor + lead
        }
    };
    // ページを分けた行の、ここより前は置き終えた。
    let mut next_row = 0;
    'rows: for r in 0..n {
        if shared.cancelled() {
            break;
        }
        if r < next_row {
            continue;
        }
        // Page break before this row unless a span started on an earlier row covers it
        // (never split a span), or a span starting here needs the whole span to fit.
        let covered = row_index.covered[r];
        let mut last_needed = r;
        for &i in &row_index.cells[r] {
            last_needed = last_needed.max(placed[i].row + placed[i].rowspan - 1);
        }
        let span_to = |to: usize| -> f32 {
            row_size[r..=to].iter().sum::<f32>() + (r + 1..=to).map(gap).sum::<f32>()
        };
        let lead = |first: bool, r: usize| {
            if first {
                wrap_insets.2 + frame[table_borders::BEFORE] + gap(r)
            } else {
                gap(r)
            }
        };
        // 表の枠と囲む箱の余白は、表の終わりの行の後ろにだけ付く。
        let trail_of = |to: usize| {
            let table_end = if to + 1 == n {
                frame[table_borders::AFTER] + wrap_insets.3
            } else {
                0.0
            };
            space_b + hband[to + 1] + table_end
        };
        // 空のページでの行の始めまで。
        let fresh = if r == 0 { lead(true, r) } else { gap(r) };
        let unfit = |to: usize| fresh + span_to(to) + trail_of(to) > block_len + 0.5;
        // `rowspan` が後の行のセルのある行まで伸びる行は、伸びた先までを 1 つの組にする。
        let close = |mut end: usize| {
            let mut k = r + 1;
            while k <= end {
                for &i in &row_index.cells[k] {
                    end = end.max(placed[i].row + placed[i].rowspan - 1);
                }
                k += 1;
            }
            end
        };
        // 見出しの行だけがページの末尾に残らないように、見出しの始めでは次の本体の行まで見る。
        // まとめると空のページにも収まらないときは、まとめない。
        if r == 0 && rows[0].spec.is_header() {
            let head = rows[0].spec.group.as_ref().map(|g| g.id);
            let is_head = |k: usize| rows[k].spec.group.as_ref().map(|g| g.id) == head;
            let mut with_body = last_needed;
            while with_body + 1 < n && is_head(with_body) {
                with_body += 1;
            }
            if !unfit(close(with_body)) {
                last_needed = with_body;
            }
        }
        // 空のページにも収まらない行と組は、セルの中の行の境で分ける。覆われた行は、組の先頭の行で
        // 済んでいる。
        let group_end = if covered {
            last_needed
        } else {
            close(last_needed)
        };
        let spanning = (r + 1..=group_end).any(|k| !row_index.cells[k].is_empty());
        let split = !shared.paper
            && !covered
            && (spanning || !row_index.cells[r].is_empty())
            && unfit(group_end);
        // 分けない組も、伸びる先が次々に続く分までを一緒に置く。途中の行は覆われていて、そこでは
        // ページを改められない。
        if !covered {
            last_needed = group_end;
        }
        let span = span_to(last_needed);
        let trail = trail_of(last_needed);
        if !split
            && flow.cursor > 0.0
            && !covered
            && flow.cursor + lead(fragment.rows.is_empty(), r) + span + trail > block_len + 0.5
        {
            paint.finish(
                &mut paged.page,
                paged.pages.len(),
                &mut flow.cursor,
                &mut fragment,
                false,
            );
            let next = paged.next_page(
                &mut flow.cursor,
                &mut flow.floats,
                &mut flow.lines_per_page,
                vertical,
                pitch,
                run,
            );
            match next {
                Some(len) => block_len = len,
                None => return false,
            }
        }
        // このページに置くセルの行の始め（セルごと）と、分けた行の 2 つ目より後の欠片か。
        let cells: std::borrow::Cow<[usize]> = match split && spanning {
            true => (r..=last_needed)
                .flat_map(|k| row_index.cells[k].iter().copied())
                .collect::<Vec<_>>()
                .into(),
            false => row_index.cells[r].as_slice().into(),
        };
        // 分けるセルの行の置き方は、欠片をまたいで使うので 1 度だけ作る。
        let cell_rows: Vec<Vec<RowAt>> = match split {
            true => cells.iter().map(|&i| rows_of(i)).collect(),
            false => Vec::new(),
        };
        // 行の始めの、中身の始めからの長さ。末尾は中身の長さ。
        let offsets: Vec<Vec<f32>> = cell_rows
            .iter()
            .zip(cells.iter())
            .map(|(lines, &i)| {
                let mut offsets: Vec<f32> = lines.iter().map(|r| r.at + r.added).collect();
                offsets.push(lines.last().map_or(0.0, |r| {
                    let own = if slotted[i] { r.step } else { advance };
                    r.at + r.added + own + if vertical { 0.0 } else { r.fit.extra }
                }));
                offsets
            })
            .collect();
        let mut from = vec![0usize; offsets.len()];
        let mut continued = false;
        // ページの字の範囲に残すセル。行が重ならないセルは、本文の順がページの順と同じになるので、
        // そういう組み合わせのうち中身の長さの和がいちばん大きいものを残す（同じなら後のセル）。
        // どのページにもなるべく範囲が付くようにする。組でない行は、いちばん長いセル 1 つ。
        let kept = match split {
            true => kept_cells(
                &offsets
                    .iter()
                    .zip(cells.iter())
                    .map(|(at, &i)| {
                        let pc = &placed[i];
                        let (a, b) = match spanning {
                            true => (pc.row - r, pc.row + pc.rowspan - 1 - r),
                            false => (0, 0),
                        };
                        (a, b, *at.last().unwrap())
                    })
                    .collect::<Vec<_>>(),
            ),
            false => Vec::new(),
        };
        // ほかのセルの、前の欠片までの字の範囲の終わり。
        let mut moved_to: Vec<Option<u32>> = vec![None; offsets.len()];
        if split {
            // 組の行は、高さの指定を除いた中身の高さで積み、1 本の帯にしてページごとに切り出す。
            // 組でない行は、帯が 1 行だけ。
            let count = if spanning { last_needed - r + 1 } else { 1 };
            let at_row: Vec<usize> = cells
                .iter()
                .map(|&i| if spanning { placed[i].row - r } else { 0 })
                .collect();
            let to_row: Vec<usize> = cells
                .iter()
                .map(|&i| match spanning {
                    true => placed[i].row + placed[i].rowspan - 1 - r,
                    false => 0,
                })
                .collect();
            let mut sizes = vec![pitch; count];
            let mut tops = vec![0.0f32; count];
            if spanning {
                let mut ending: Vec<Vec<usize>> = vec![Vec::new(); count];
                for (k, &j) in to_row.iter().enumerate() {
                    ending[j].push(k);
                }
                // 行の頭を前から決め、各行は、そこで終わるセルが入る高さにする。
                for j in 0..count {
                    if j > 0 {
                        tops[j] = tops[j - 1] + sizes[j - 1] + gap(r + j);
                    }
                    for &k in &ending[j] {
                        let (_, _, before, after) = insets(cells[k]);
                        let content = offsets[k].last().unwrap().max(contents[cells[k]]);
                        let end = tops[at_row[k]] + before + content + after;
                        sizes[j] = sizes[j].max(end - tops[j]);
                    }
                    if collapse {
                        sizes[j] = sizes[j].ceil();
                    }
                }
            }
            let total = tops[count - 1] + sizes[count - 1];
            // `collapse` の線は、分けない行と同じく整数の位置に置く。
            let snap = |v: f32| if collapse { v.round() } else { v };
            // このページの始めの、帯の中の位置。
            let mut window = 0.0f32;
            // 始まった行の順に足す、まだ終わっていないセル。
            let mut live: Vec<usize> = Vec::new();
            let mut waiting = 0;
            // 前のページまでに置いたセル。
            let mut drawn = vec![false; cells.len()];
            let mut to = from.clone();
            // 欠片の中の、セルの 1 行目までの長さ。
            let mut lead_in = vec![0.0f32; cells.len()];
            // ここより前の行は、置き終えた。
            let mut top_row = 0;
            // 置き始めた行の次の行。
            let mut begun = 1;
            // 前の欠片が行の境で終わったときの、次の行。
            let mut boundary: Option<usize> = None;
            loop {
                if shared.cancelled() {
                    break 'rows;
                }
                let first = fragment.rows.is_empty();
                // 切れ目にはすき間も空けない。行の境で分かれた続きは、ふつうの改ページと同じ。
                let lead = match boundary {
                    Some(j) => gap(r + j),
                    None if continued => 0.0,
                    None if first && r > 0 => gap(r),
                    None => lead(first, r),
                };
                let start = start_of(flow.cursor, lead);
                // 空のページでは、置ける長さが無くても送り 1 つ分は進む。
                let avail = block_len + 0.5 - start;
                let avail = if flow.cursor <= 0.0 {
                    avail.max(pitch)
                } else {
                    avail
                };
                while waiting < cells.len() && tops[at_row[waiting]] - window <= avail.max(0.0) {
                    live.push(waiting);
                    waiting += 1;
                }
                // 切れた側には余白が無いので、続きの先頭の行のルビと傍点が出る分を空ける。
                let mut rest = if spanning { total - window } else { 0.0 };
                for &k in &live {
                    let (_, _, before, after) = insets(cells[k]);
                    let top = tops[at_row[k]] - window;
                    lead_in[k] = if (drawn[k] || from[k] > 0) && top <= 0.5 {
                        wrapped[cells[k]].get(from[k]).map_or(0.0, |line| {
                            head_room(line, cell_rows[k][from[k]].step, vertical)
                        })
                    } else {
                        top.max(0.0) + before
                    };
                    let left = offsets[k].last().unwrap() - offsets[k][from[k]];
                    rest = rest.max(lead_in[k] + left + after);
                }
                // ここに残りがすべて入るか。
                let mut done = start + rest + trail <= block_len + 0.5;
                // 入らなければ、セルごとに入る行まで置く。
                for &k in &live {
                    let room = avail - lead_in[k];
                    let count = offsets[k].len() - 1;
                    to[k] = from[k];
                    while to[k] < count && offsets[k][to[k] + 1] - offsets[k][from[k]] <= room {
                        to[k] += 1;
                    }
                }
                let all_placed = |live: &[usize], waiting: usize, to: &[usize]| {
                    waiting == cells.len() && live.iter().all(|&k| to[k] + 1 == offsets[k].len())
                };
                if !done && all_placed(&live, waiting, &to) {
                    // 末尾の行だけは、下の余白と一緒に次の欠片へ送る。
                    for &k in &live {
                        if to[k] > from[k] && to_row[k] + 1 == count {
                            to[k] -= 1;
                        }
                    }
                }
                // 次の行が 1 行も置けず、前の行がここで終わるときは、行の境で分ける。
                let mut cut_at = None;
                if spanning && !done {
                    let j = live
                        .iter()
                        .filter(|&&k| {
                            to[k] > 0
                                || drawn[k]
                                || (offsets[k].len() == 1
                                    && tops[to_row[k]] + sizes[to_row[k]] - window <= avail)
                        })
                        .map(|&k| at_row[k] + 1)
                        .fold(begun, usize::max);
                    if j < count {
                        let end = tops[j] - gap(r + j) - window;
                        let closed = live
                            .iter()
                            .all(|&k| to_row[k] >= j || to[k] + 1 == offsets[k].len());
                        if end > 0.5 && end <= avail && closed {
                            let uncut = to.clone();
                            for &k in &live {
                                while to[k] > from[k]
                                    && lead_in[k] + offsets[k][to[k]] - offsets[k][from[k]] > end
                                {
                                    to[k] -= 1;
                                }
                            }
                            // 次のページは行 `j` の頭から始める。置き残した行がそれより前から
                            // 始まるセルは、帯より下に置くことになるので、行の境の切れ目にしない。
                            let below = live.iter().all(|&k| {
                                at_row[k] >= j || to[k] + 1 == offsets[k].len() || {
                                    let (_, _, before, _) = insets(cells[k]);
                                    let line = &wrapped[cells[k]][to[k]];
                                    let at = tops[at_row[k]] + before + offsets[k][to[k]];
                                    at - head_room(line, cell_rows[k][to[k]].step, vertical)
                                        >= tops[j] - 0.5
                                }
                            });
                            if below {
                                cut_at = Some((j, end));
                            } else {
                                to = uncut;
                            }
                        }
                    }
                }
                // 始まっているセルに、置いていない字があるか。
                let lines_left = live.iter().any(|&k| from[k] + 1 < offsets[k].len());
                // 伸びたセルと行の残りだけを置くこともある。入る長さが無ければ次のページへ送る。
                let stuck = lines_left || (flow.cursor > 0.0 && avail <= 1.0);
                if !done && cut_at.is_none() && stuck && live.iter().all(|&k| to[k] == from[k]) {
                    if flow.cursor > 0.0 {
                        paint.finish(
                            &mut paged.page,
                            paged.pages.len(),
                            &mut flow.cursor,
                            &mut fragment,
                            false,
                        );
                        let next = paged.next_page(
                            &mut flow.cursor,
                            &mut flow.floats,
                            &mut flow.lines_per_page,
                            vertical,
                            pitch,
                            run,
                        );
                        match next {
                            Some(len) => block_len = len,
                            None => return false,
                        }
                        continue;
                    }
                    // 1 行がページより長いときは、はみ出しても 1 行は置く。ページの頭にあるセルに
                    // 字が残っていなければ、残っているセルのいちばん前の行を置く。
                    let unfinished = |k: usize| from[k] + 1 < offsets[k].len();
                    let at_head = |k: usize| tops[at_row[k]] - window <= 0.5;
                    if live.iter().any(|&k| unfinished(k) && at_head(k)) {
                        for &k in &live {
                            if at_head(k) {
                                to[k] = (from[k] + 1).min(offsets[k].len() - 1);
                            }
                        }
                    } else {
                        let line_at = |k: usize| tops[at_row[k]] + offsets[k][from[k]];
                        let next = live.iter().copied().filter(|&k| unfinished(k));
                        if let Some(k) = next.min_by(|&a, &b| line_at(a).total_cmp(&line_at(b))) {
                            to[k] += 1;
                        }
                    }
                    done = all_placed(&live, waiting, &to);
                }
                // 置く字も帯の残りも無ければ、下の枠と余白が入らなくても終える。
                if !done
                    && cut_at.is_none()
                    && waiting == cells.len()
                    && live.iter().all(|&k| to[k] + 1 == offsets[k].len())
                    && total - window <= 0.5
                    && spanning
                {
                    done = true;
                }
                if done {
                    while waiting < cells.len() {
                        live.push(waiting);
                        lead_in[waiting] =
                            (tops[at_row[waiting]] - window).max(0.0) + insets(cells[waiting]).2;
                        waiting += 1;
                    }
                    for &k in &live {
                        to[k] = offsets[k].len() - 1;
                    }
                }
                let h = match cut_at {
                    _ if done => rest,
                    Some((_, end)) => end,
                    None => {
                        let mut h = live
                            .iter()
                            .filter(|&&k| {
                                !spanning || to[k] > from[k] || tops[at_row[k]] - window <= 0.5
                            })
                            .map(|&k| lead_in[k] + offsets[k][to[k]] - offsets[k][from[k]])
                            .fold(0.0, f32::max);
                        // 始まっているセルに置く字が残っていなければ、伸びたセルと行の残りを
                        // 入るだけ置く（次の行は、このページより後で始まる）。
                        if spanning && live.iter().all(|&k| to[k] + 1 == offsets[k].len()) {
                            h = h.max((total - window).min(avail - 0.5));
                        }
                        h
                    }
                };
                // `collapse` の線は、分けない行と同じく整数の位置に置く。
                let h = if collapse { h.ceil() } else { h };
                if first {
                    fragment.item_start = paged.page.items.len();
                    // 行の境の切れ目は、表の切れ目にしない。
                    fragment.cut_before = continued && boundary.is_none();
                }
                if spanning {
                    let placed_rows = fragment.rows.len();
                    for j in top_row..count {
                        let from_top = tops[j] - window;
                        if from_top >= h {
                            break;
                        }
                        let a = snap(from_top).max(0.0);
                        let b = snap(from_top + sizes[j]).min(h);
                        if b > a {
                            fragment.rows.push(PlacedRow {
                                top: r + j,
                                bottom: r + j,
                                start: start + a,
                                end: start + b,
                            });
                        }
                    }
                    // 欠片の終わりは、行の間のすき間に掛かっても、置いた長さの終わりにする。
                    if let Some(row) = fragment.rows[placed_rows..].last_mut() {
                        row.end = start + h;
                    }
                } else {
                    fragment.rows.push(PlacedRow {
                        top: r,
                        bottom: last_needed,
                        start,
                        end: start + h,
                    });
                }
                for &k in &live {
                    let i = cells[k];
                    let pc = &placed[i];
                    let (w, inline) = (span_w(pc), col_pos[pc.col]);
                    // 欠片の中の、セルの箱の始めと終わり。切れ目の印はセルごとに持つ。
                    let (area, cut) = if spanning {
                        let top = tops[at_row[k]] - window;
                        let mut end = tops[to_row[k]] + sizes[to_row[k]] - window;
                        if done && to_row[k] + 1 == count {
                            end = h;
                        }
                        if top >= h && to[k] == from[k] {
                            continue;
                        }
                        let (a, b) = (snap(top).max(0.0), snap(end).min(h));
                        let cut = (
                            (drawn[k] || from[k] > 0) && top < 0.5,
                            !done && (end > h + 0.5 || to[k] + 1 < offsets[k].len()),
                        );
                        ((inline, start + a, w, (b - a).max(0.0)), cut)
                    } else {
                        ((inline, start, w, h), (continued, !done))
                    };
                    let hidden = !paints || paint.hidden_cell(i);
                    if !hidden {
                        let page = paged.pages.len();
                        paint.cell_background(
                            &mut paged.page,
                            i,
                            area,
                            cut,
                            (page, &fragment.rows),
                        );
                    }
                    // 帯の位置より上に置くことはあっても下へは置かないので、行は箱の中に収まる。
                    // 1.0 は丸めと切り上げの分。試験は字の箱で同じことを見る。
                    debug_assert!(
                        !spanning
                            || to[k] == from[k]
                            || lead_in[k] + offsets[k][to[k]] - offsets[k][from[k]]
                                <= tops[to_row[k]] + sizes[to_row[k]] - window + 1.0,
                        "a line leaves the box of its cell"
                    );
                    let placed_from = paged.page.items.len();
                    place_lines(
                        &mut paged.page,
                        i,
                        &wrapped[i][from[k]..to[k]],
                        &cell_rows[k][from[k]..to[k]],
                        start + lead_in[k],
                        offsets[k][from[k]],
                    );
                    // 同じページにほかのセルの字も置くので、ページの字の範囲が本文の順に並ぶように、
                    // 残すセルのほかの欠片の字は、移した字として欠片ごとに控える。欠片の間の、字に
                    // ならない位置も引けるように、前の欠片の終わりから続ける。
                    if (continued || !done) && !kept[k] {
                        if let Some((start, end)) = text_range(paged.page.items.read(placed_from..))
                        {
                            let chapter = paged.page.chapter_index;
                            let start = moved_to[k].map_or(start, |at| at.min(start));
                            moved_to[k] = Some(end);
                            paged.moved_text.push((chapter, start, end));
                            paged.piece_starts.insert((chapter, start));
                        }
                    }
                    if !hidden {
                        paint.cell_border(&mut paged.page, i, area, cut);
                    }
                }
                if done {
                    flow.cursor = start + h;
                    break;
                }
                for &k in &live {
                    from[k] = to[k];
                    drawn[k] |= tops[at_row[k]] - window < h;
                    if drawn[k] || from[k] > 0 {
                        begun = begun.max(at_row[k] + 1);
                    }
                }
                boundary = cut_at.map(|(j, _)| j);
                // 次のページは、置いていない行のうちいちばん前の行から始める。
                window = match boundary {
                    Some(j) => tops[j],
                    None => live
                        .iter()
                        .filter(|&&k| from[k] + 1 < offsets[k].len())
                        .map(|&k| {
                            let (_, _, before, _) = insets(cells[k]);
                            let line = &wrapped[cells[k]][from[k]];
                            let at = tops[at_row[k]] + before + offsets[k][from[k]];
                            at - head_room(line, cell_rows[k][from[k]].step, vertical)
                        })
                        .fold(window + h, f32::min)
                        .max(window),
                };
                if spanning {
                    live.retain(|&k| {
                        from[k] + 1 < offsets[k].len()
                            || tops[to_row[k]] + sizes[to_row[k]] > window
                    });
                    while top_row + 1 < count && tops[top_row] + sizes[top_row] <= window {
                        top_row += 1;
                    }
                }
                fragment.cut_after = boundary.is_none();
                flow.cursor = start + h;
                paint.finish(
                    &mut paged.page,
                    paged.pages.len(),
                    &mut flow.cursor,
                    &mut fragment,
                    false,
                );
                continued = true;
                let next = paged.next_page(
                    &mut flow.cursor,
                    &mut flow.floats,
                    &mut flow.lines_per_page,
                    vertical,
                    pitch,
                    run,
                );
                match next {
                    Some(len) => block_len = len,
                    None => return false,
                }
            }
            next_row = last_needed + 1;
            continue;
        }
        let first = fragment.rows.is_empty();
        if first {
            fragment.item_start = paged.page.items.len();
        }
        // 見開きの先頭の欠片の上だけに、囲む箱の余白と表の枠を置く。
        let lead = if first && r > 0 {
            gap(r)
        } else {
            lead(first, r)
        };
        let start = start_of(flow.cursor, lead);
        fragment.rows.push(PlacedRow {
            top: r,
            bottom: r,
            start,
            end: start + row_size[r],
        });
        for &i in &row_index.cells[r] {
            let pc = &placed[i];
            let w = span_w(pc);
            let last = pc.row + pc.rowspan - 1;
            let h: f32 = row_size[pc.row..=last].iter().sum::<f32>()
                + (pc.row + 1..=last).map(gap).sum::<f32>();
            let inline = col_pos[pc.col];
            let (_, _, pad_before, pad_after) = insets(i);
            let spare = (h - pad_before - pad_after - contents[i]).max(0.0);
            let valign = match pc.cell.spec.valign {
                crate::css::CellVAlign::Unset => rows[pc.row].spec.cell_valign(),
                valign => valign,
            };
            let shift = match valign {
                crate::css::CellVAlign::Middle => spare / 2.0,
                crate::css::CellVAlign::Bottom => spare,
                // 行の基準の線でそろえる `baseline` は、今は上に寄せる。
                crate::css::CellVAlign::Top
                | crate::css::CellVAlign::Baseline
                | crate::css::CellVAlign::Unset => 0.0,
            };
            let hidden = !paints || paint.hidden_cell(i);
            if !hidden {
                let page = paged.pages.len();
                paint.cell_background(
                    &mut paged.page,
                    i,
                    (inline, start, w, h),
                    (false, false),
                    (page, &fragment.rows),
                );
            }
            let pc_lines = &wrapped[i];
            let (pad_start, pad_end, _, _) = insets(i);
            let length = (w - (pad_start + pad_end)).max(10.0);
            // 横組みは、背の高い式と画像の行の下を空ける。
            let fits = fit_rows(pc_lines, step_of);
            // ここまでの行の厚みと、足した分。
            let (mut before, mut added) = (0.0, 0.0);
            // 送りより厚い画像の行が、多く取った分の合計。
            let mut taller = 0.0;
            for (k, (line, (_, fit))) in pc_lines.iter().zip(fits).enumerate() {
                let step = step_of(line);
                // 流し込みの行の位置は番号から掛けて出す（足し込むと端数が変わる）。
                let at = if shared.paper {
                    before
                } else {
                    k as f32 * advance + taller
                };
                before += step;
                taller += step - advance;
                let at = start + pad_before + shift + at + added;
                if vertical {
                    let x_center = geo.width - geo.right - at - step * 0.5;
                    emit_column(
                        &mut paged.page,
                        line,
                        x_center,
                        inline + pad_start,
                        step,
                        length,
                    );
                } else {
                    emit_row(
                        &mut paged.page,
                        line,
                        geo.top + at,
                        paint.across(inline + pad_start, length),
                        step,
                        fit,
                        (length - end_inset(line)).max(10.0),
                    );
                    added += fit.extra;
                }
            }
            if !hidden {
                paint.cell_border(&mut paged.page, i, (inline, start, w, h), (false, false));
            }
        }
        flow.cursor = start + row_size[r];
    }
    let last = fragment.rows.last().map_or(0, |r| r.bottom + 1);
    paint.finish(
        &mut paged.page,
        paged.pages.len(),
        &mut flow.cursor,
        &mut fragment,
        last == n,
    );
    paint.settle_pictures(&mut paged.pages, &mut paged.page);
    true
}

/// 辺ごとの枠。上と下の辺が角の四角を持つ。点線は両端が点で終わるので、左右の辺も端まで引く。
pub(super) fn edges_items(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    edges: table_borders::Edges,
) -> Vec<DisplayItem> {
    let width = |side: usize| edges[side].map_or(0.0, |e| e.width);
    let (top, bottom) = (width(0), width(2));
    let mut items = Vec::new();
    // 点線は両端が点で終わるので、同じ位置の角の点を 1 つにする。
    let mut dots: std::collections::HashSet<(i32, i32)> = Default::default();
    for side in [0, 2, 3, 1] {
        let Some(edge) = edges[side].filter(|e| e.width > 0.0) else {
            continue;
        };
        let t = edge.width;
        let (from, tall) = if edge.style == LineStyle::Dotted {
            (y, h)
        } else {
            (y + top, h - top - bottom)
        };
        let rect = match side {
            0 => (x, y, w, t),
            2 => (x, y + h - t, w, t),
            3 => (x, from, t, tall),
            _ => (x + w - t, from, t, tall),
        };
        if rect.2 <= 0.0 || rect.3 <= 0.0 {
            continue;
        }
        items.extend(
            line_parts(
                rect,
                side % 2 == 0,
                t,
                edge.style,
                round_border::shades(edge.style, side, edge.color),
                side == 1 || side == 2,
            )
            .into_iter()
            .filter(|(piece, _)| {
                edge.style != LineStyle::Dotted
                    || match *piece {
                        round_border::Piece::Rect((x, y, ..))
                        | round_border::Piece::Dot((x, y, _)) => {
                            dots.insert(((x * 2.0).round() as i32, (y * 2.0).round() as i32))
                        }
                        _ => true,
                    }
            })
            .filter_map(line_item),
        );
    }
    items
}

pub(super) fn color_rect(rect: (f32, f32, f32, f32), color: [u8; 4]) -> DisplayItem {
    let (x, y, w, h) = rect;
    DisplayItem::Rect(RectPlacement::new(Rect::new(x, y, w, h), color.into()))
}

/// 切れ目で引かない辺と丸めない角を除いた、枠と角の丸み。
fn cut_edges(
    mut edges: table_borders::Edges,
    radius: [f32; 4],
    cut: (bool, bool),
    vertical: bool,
) -> (table_borders::Edges, [f32; 4]) {
    let sides = round_border::cut_sides(cut, vertical);
    for (edge, cut) in edges.iter_mut().zip(sides) {
        if cut {
            *edge = None;
        }
    }
    (edges, round_border::cut_radius(radius, sides))
}

/// 行の中の字とルビと傍点が、厚み `step` の行の箱より頭の側（横組みの上、縦組みの右）へ出る長さ。
fn head_room(line: &Line, step: f32, vertical: bool) -> f32 {
    let top = line.items.iter().map(item_top).fold(0.0, f32::max);
    let room = if vertical {
        (step + text_size(line)) / 2.0
    } else {
        line_bottom(line, step)
    };
    (top - room).max(0.0)
}

/// `items` の本文の字の範囲（始め、終わり）。
fn text_range(items: &[DisplayItem]) -> Option<(u32, u32)> {
    items
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) if !g.annotation() => {
                Some((g.char_offset, g.char_offset + u32::from(g.char_len)))
            }
            _ => None,
        })
        .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
}

/// セルの中の行の置き方。
#[derive(Clone, Copy)]
struct RowAt {
    step: f32,
    /// セルの中身の始めから、行の始めまで（式の空けた分を除く）。
    at: f32,
    /// 前の行の式が空けた分の合計。
    added: f32,
    fit: RowFit,
}

#[cfg(test)]
thread_local!(pub(crate) static LINE_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

/// `cells`（始めの行、終わりの行、中身の長さ。始めの行の順）から、行が重ならず長さの和がいちばん
/// 大きいセルを選ぶ。同じ長さなら後のセルを選ぶ。
fn kept_cells(cells: &[(usize, usize, f32)]) -> Vec<bool> {
    let rows = cells.iter().map(|c| c.1 + 1).max().unwrap_or(0);
    let mut ending: Vec<Vec<usize>> = vec![Vec::new(); rows];
    for (k, &(_, end, _)) in cells.iter().enumerate() {
        ending[end].push(k);
    }
    // `best[j]`: `j` 行目より前に収まるセルの長さの和の最大と、その最後のセル。
    let mut best: Vec<(f32, Option<usize>)> = vec![(0.0, None); rows + 1];
    for (j, ending) in ending.iter().enumerate() {
        let mut top = best[j];
        for &k in ending {
            let (start, _, len) = cells[k];
            let sum = best[start].0 + len;
            if sum >= top.0 {
                top = (sum, Some(k));
            }
        }
        best[j + 1] = top;
    }
    let mut kept = vec![false; cells.len()];
    let mut at = rows;
    while let Some(k) = best[at].1 {
        kept[k] = true;
        at = cells[k].0;
    }
    kept
}

/// 欠片に置いた行。分けた伸びた組は行ごとに置き、次の行にセルの無い行を分けた時は、覆われた行も
/// 合わせて `top` から `bottom` までを 1 つに持つ。
#[derive(Clone, Copy)]
pub(super) struct PlacedRow {
    pub(super) top: usize,
    pub(super) bottom: usize,
    /// 行を積む向きの始めと終わり。
    pub(super) start: f32,
    pub(super) end: f32,
}

/// ページに置いた表の一部。行は置いた順。
#[derive(Default)]
pub(super) struct TableFragment {
    pub(super) rows: Vec<PlacedRow>,
    pub(super) item_start: usize,
    /// 先頭の行が、前のページから続く。
    cut_before: bool,
    /// 末尾の行が、次のページへ続く。
    cut_after: bool,
}

/// 表の欠片の背景と枠を描くのに要るもの。
pub(super) struct TablePaint<'a, 'p, 'c> {
    pub(super) spec: &'a TableSpec,
    /// `collapse` の描き方をするか（上限を超える表は `separate` で描く）。
    pub(super) collapse: bool,
    pub(super) rows: &'a [TableRow],
    pub(super) placed: &'a [PlacedCell<'a>],
    pub(super) grid: Option<&'a table_borders::Grid>,
    pub(super) widths: &'a [f32],
    pub(super) col_pos: &'a [f32],
    pub(super) vband: &'a [f32],
    pub(super) hband: &'a [f32],
    /// `separate` の表の枠の幅（論理の辺の順）。
    pub(super) frame: [f32; 4],
    pub(super) wrap_insets: (f32, f32, f32, f32),
    pub(super) space_i: f32,
    pub(super) space_b: f32,
    pub(super) geo: &'a PageGeometry,
    pub(super) vertical: bool,
    /// 右から左の横組みの表の、左右を写す軸（`x' = mirror - x - 幅`）。
    pub(super) mirror: Option<f32>,
    /// 行の厚み。
    pub(super) row_size: &'a [f32],
    /// 背景の絵のある表だけ持つ。
    pub(super) pictures: Option<std::cell::RefCell<Pictures<'p, 'c>>>,
}

impl<'p, 'c> TablePaint<'_, 'p, 'c> {
    /// 列の向き・行の向きの四角を、紙の上の (x, y, 幅, 高さ) にする。
    fn rect(&self, inline: f32, block: f32, ilen: f32, blen: f32) -> (f32, f32, f32, f32) {
        let geo = self.geo;
        if self.vertical {
            (geo.width - geo.right - block - blen, inline, blen, ilen)
        } else {
            (self.across(inline, ilen), geo.top + block, ilen, blen)
        }
    }

    /// 横組みの、列の始めから測った位置を、紙の x にする。
    fn across(&self, inline: f32, len: f32) -> f32 {
        self.mirror.map_or(inline, |m| m - inline - len)
    }

    fn hidden_cell(&self, i: usize) -> bool {
        self.spec.empty_hide
            && self.placed[i]
                .cell
                .items
                .iter()
                .all(|item| matches!(item, Item::Break(_) | Item::Space(..)))
    }

    fn cell_background(
        &self,
        page: &mut Page,
        i: usize,
        (inline, block, w, h): (f32, f32, f32, f32),
        cut: (bool, bool),
        (page_index, fragment): (usize, &[PlacedRow]),
    ) {
        let pc = &self.placed[i];
        // `collapse` は、となりの線の帯の半分まで塗る。
        let half = |band: f32| band / 2.0;
        let (a, b) = (
            half(self.vband[pc.col]),
            half(self.vband[pc.col + pc.colspan]),
        );
        let (c, d) = (
            if cut.0 { 0.0 } else { half(self.hband[pc.row]) },
            if cut.1 {
                0.0
            } else {
                half(self.hband[pc.row + pc.rowspan])
            },
        );
        let rect = self.rect(inline - a, block - c, w + a + b, h + c + d);
        let radius = round_border::cut_radius(
            pc.cell.spec.radius,
            round_border::cut_sides(cut, self.vertical),
        );
        let rounded = !self.collapse && radius.iter().any(|r| *r > 0.0);
        // `separate` では、列の集まり・列・行の集まり・行の背景も、セルの中だけに重ねて塗る
        // （すき間には表の背景が見える）。`collapse` の列と行の背景は `finish` が塗る。
        let row = &self.rows[pc.row].spec;
        let column = self.spec.columns.get(pc.col).filter(|_| !self.collapse);
        let layers = [
            column.and_then(|c| c.group.as_ref()?.background),
            column.and_then(|c| c.background),
            row.group
                .as_ref()
                .and_then(|g| g.background)
                .filter(|_| !self.collapse),
            row.background().filter(|_| !self.collapse),
            pc.cell.spec.background,
        ];
        let paint = |page: &mut Page, color: Option<[u8; 4]>| {
            let Some(color) = color else { return };
            if rounded {
                page.items
                    .extend(rounded_box(rect, radius, Some(color), None));
            } else {
                page.items.push(color_rect(rect, color));
            }
        };
        let Some(pictures) = &self.pictures else {
            layers.into_iter().for_each(|color| paint(page, color));
            return;
        };
        let mut pictures = pictures.borrow_mut();
        pictures.add(Part::Cell(i), h);
        let piece = (inline - a, block - c, w + a + b, h + c + d);
        let radius = if self.collapse { [0.0; 4] } else { radius };
        let top = fragment.first().map_or(block, |r| r.start);
        // 欠片に無い行は、前の欠片に置き終えた行。
        let start_of = |r: usize| {
            fragment
                .get(fragment.partition_point(|p| p.bottom < r))
                .filter(|p| p.top <= r)
                .map_or(top, |p| p.start)
        };
        let n = self.rows.len();
        let column_layer = |first: usize, last: usize| Placed {
            part: Part::Rows,
            across: (
                self.col_pos[first],
                self.col_pos[last] + self.widths[last] - self.col_pos[first],
            ),
            along: (top, 0.0),
            expected: self.extent(0, n - 1),
            bands: (0.0, 0.0),
            piece,
            own_box: false,
            radius,
        };
        let row_layer = |part, first: usize, last: usize| Placed {
            part,
            across: self.rows_across(),
            along: (start_of(first), 0.0),
            expected: self.extent(first, last),
            bands: (0.0, 0.0),
            piece,
            own_box: false,
            radius,
        };
        for (at, color) in layers.into_iter().enumerate() {
            paint(page, color);
            let layer = match at {
                0 => column.and_then(|c| c.group.as_ref()).and_then(|g| {
                    let &(first, last) = pictures.column_groups.get(&g.id)?;
                    Some((g.picture.as_ref()?, column_layer(first, last)))
                }),
                1 => column
                    .and_then(|c| c.picture.as_ref())
                    .map(|p| (p, column_layer(pc.col, pc.col))),
                2 => row.group.as_ref().filter(|_| !self.collapse).and_then(|g| {
                    let &(first, last) = pictures.row_groups.get(&g.id)?;
                    let part = Part::RowGroup(g.id);
                    Some((g.picture.as_ref()?, row_layer(part, first, last)))
                }),
                3 => row
                    .picture()
                    .filter(|_| !self.collapse)
                    .map(|p| (p, row_layer(Part::Row(pc.row), pc.row, pc.row))),
                _ => pc.cell.spec.picture.as_ref().map(|p| {
                    let cell = Placed {
                        part: Part::Cell(i),
                        across: (piece.0, piece.2),
                        along: (block, h),
                        expected: self.extent(pc.row, pc.row + pc.rowspan - 1),
                        bands: (
                            half(self.hband[pc.row]),
                            half(self.hband[pc.row + pc.rowspan]),
                        ),
                        piece,
                        own_box: true,
                        radius,
                    };
                    (p, cell)
                }),
            };
            if let Some((picture, placed)) = layer {
                let at = (page_index, page.items.len(), false);
                let mut items = Vec::new();
                pictures.paint(&mut items, picture, placed, at, |i, b, il, bl| {
                    self.rect(i, b, il, bl)
                });
                page.items.extend(items);
            }
        }
    }

    /// 行 `first` から `last` までの、切れる前の長さ。
    fn extent(&self, first: usize, last: usize) -> f32 {
        self.row_size[first..=last].iter().sum::<f32>()
            + (first + 1..=last)
                .map(|r| self.space_b + self.hband[r])
                .sum::<f32>()
    }

    /// 行の箱の、列の向きの始めと長さ。
    fn rows_across(&self) -> (f32, f32) {
        let cols = self.widths.len();
        let start = self.col_pos[0];
        (
            start,
            self.col_pos[cols - 1] + self.widths[cols - 1] - start,
        )
    }

    fn pictures_of(&self, book: &'p Book, cache: &'p mut ImageCache<'c>) -> Pictures<'p, 'c> {
        let mut pictures = Pictures::new(book, cache);
        for (r, row) in self.rows.iter().enumerate() {
            if let Some(group) = &row.spec.group {
                pictures.row_groups.entry(group.id).or_insert((r, r)).1 = r;
            }
        }
        let columns = self.spec.columns.iter().take(self.widths.len());
        for (c, column) in columns.enumerate() {
            if let Some(group) = &column.group {
                pictures.column_groups.entry(group.id).or_insert((c, c)).1 = c;
            }
        }
        pictures
    }

    fn settle_pictures(mut self, pages: &mut [Page], current: &mut Page) {
        if let Some(pictures) = self.pictures.take() {
            pictures
                .into_inner()
                .settle(pages, current, |i, b, il, bl| self.rect(i, b, il, bl));
        }
    }

    fn cell_border(
        &self,
        page: &mut Page,
        i: usize,
        (inline, block, w, h): (f32, f32, f32, f32),
        cut: (bool, bool),
    ) {
        if self.collapse {
            return;
        }
        let (x, y, w, h) = self.rect(inline, block, w, h);
        let spec = &self.placed[i].cell.spec;
        let (edges, radius) = cut_edges(spec.edges, spec.radius, cut, self.vertical);
        if radius.iter().any(|r| *r > 0.0) {
            page.items
                .extend(rounded_box((x, y, w, h), radius, None, Some(edges)));
        } else {
            page.items.extend(edges_items(x, y, w, h, edges));
        }
    }

    /// 欠片の背景を後ろに差し、枠を上に描いて、行を積む位置を表の終わりの分だけ進める。
    /// `end` は表の最後の欠片。
    fn finish(
        &self,
        page: &mut Page,
        page_index: usize,
        cursor: &mut f32,
        fragment: &mut TableFragment,
        end: bool,
    ) {
        use table_borders::{AFTER, BEFORE, END, START};
        let rows = std::mem::take(&mut fragment.rows);
        let cut = (
            std::mem::take(&mut fragment.cut_before),
            std::mem::take(&mut fragment.cut_after),
        );
        let (Some(&head), Some(&tail)) = (rows.first(), rows.last()) else {
            return;
        };
        let (first, start, last, stop) = (head.top, head.start, tail.bottom, tail.end);
        let cols = self.widths.len();
        let after_band = if cut.1 { 0.0 } else { self.hband[last + 1] };
        let after_gap = if cut.1 {
            0.0
        } else {
            self.space_b + after_band
        };
        let starts = first == 0 && !cut.0;
        *cursor = stop + after_gap;
        if end {
            *cursor += self.frame[AFTER];
        }
        // 表の箱。切れ目の側には枠を置かない。
        let inline0 = self.col_pos[0] - self.vband[0] - self.space_i - self.frame[START];
        let inline1 = self.col_pos[cols - 1]
            + self.widths[cols - 1]
            + self.vband[cols]
            + self.space_i
            + self.frame[END];
        let top_frame = if starts { self.frame[BEFORE] } else { 0.0 };
        let before_band = if cut.0 { 0.0 } else { self.hband[first] };
        let before_gap = if cut.0 { 0.0 } else { self.space_b };
        let block0 = start - before_gap - before_band - top_frame;
        let block1 = *cursor;
        let table_box = self.rect(inline0, block0, inline1 - inline0, block1 - block0);
        let (mut behind, below) = self.wrapper_box(
            (inline0, block0, inline1 - inline0, block1 - block0),
            starts,
            end,
        );
        *cursor += below;
        let radius = round_border::cut_radius(
            self.spec.radius,
            round_border::cut_sides((!starts, !end), self.vertical),
        );
        let rounded = !self.collapse && radius.iter().any(|r| *r > 0.0);
        self.backgrounds(
            &mut behind,
            (inline0, block0, inline1 - inline0, block1 - block0),
            rounded.then_some(radius),
            &rows,
            page_index,
        );
        let count = behind.len();
        if !behind.is_empty() {
            page.items.insert_behind(fragment.item_start, behind);
        }
        if let Some(pictures) = &self.pictures {
            pictures
                .borrow_mut()
                .end_fragment(fragment.item_start, count);
        }
        match self.grid {
            Some(grid) => self.collapsed_lines(page, grid, &rows, cut),
            None => self.frame_lines(page, table_box, starts, end),
        }
    }

    /// 表を囲む箱の欠片と、表の後ろに足す余白。`table` は表の箱（列の始め、行の前、幅、高さ）。
    fn wrapper_box(
        &self,
        (inline, block, ilen, blen): (f32, f32, f32, f32),
        starts: bool,
        end: bool,
    ) -> (Vec<DisplayItem>, f32) {
        let Some(st) = self.spec.wrapper.as_deref() else {
            return (Vec::new(), 0.0);
        };
        let (is, ie, before, after) = self.wrap_insets;
        let before = if starts { before } else { 0.0 };
        let after = if end { after } else { 0.0 };
        let (x, y, w, h) = self.rect(
            inline - is,
            block - before,
            ilen + is + ie,
            blen + before + after,
        );
        (paint_box(st, x, y, w, h, &[], None, None), after)
    }

    /// 表の背景と、`collapse` の列と行の背景（`separate` の分はセルごとに塗ってある）。
    /// `table` は表の欠片の箱（論理の向き）。
    fn backgrounds(
        &self,
        behind: &mut Vec<DisplayItem>,
        table: (f32, f32, f32, f32),
        radius: Option<[f32; 4]>,
        rows: &[PlacedRow],
        page_index: usize,
    ) {
        use table_borders::{AFTER, BEFORE};
        let (Some(&head), Some(&tail)) = (rows.first(), rows.last()) else {
            return;
        };
        let (from, to) = (head.start, tail.end);
        let n = self.rows.len();
        let cols = self.widths.len();
        let table_box = self.rect(table.0, table.1, table.2, table.3);
        if let Some(color) = self.spec.background {
            if let Some(radius) = radius {
                behind.extend(rounded_box(table_box, radius, Some(color), None));
            } else {
                behind.push(color_rect(table_box, color));
            }
        }
        let mut pictures = self.pictures.as_ref().map(|p| p.borrow_mut());
        // 集まりの行の表は、下の置き方と同時に引くので、この間だけ取り出す。
        let groups = pictures
            .as_deref_mut()
            .map(|p| std::mem::take(&mut p.row_groups))
            .unwrap_or_default();
        // この欠片の要素の箱 `piece` を基準に、絵を置いて切る。
        let mut picture = |behind: &mut Vec<DisplayItem>,
                           picture: Option<&Picture>,
                           part: Part,
                           piece: (f32, f32, f32, f32),
                           expected: f32| {
            let (Some(pictures), Some(picture)) = (pictures.as_deref_mut(), picture) else {
                return;
            };
            let placed = Placed {
                part,
                across: (piece.0, piece.2),
                along: (piece.1, piece.3),
                expected,
                bands: (0.0, 0.0),
                piece,
                own_box: true,
                radius: if part == Part::Table {
                    radius.unwrap_or_default()
                } else {
                    [0.0; 4]
                },
            };
            let at = (page_index, 0, true);
            pictures.paint(behind, picture, placed, at, |i, b, il, bl| {
                self.rect(i, b, il, bl)
            });
        };
        let whole_table = self.frame[BEFORE]
            + self.extent(0, n - 1)
            + 2.0 * self.space_b
            + self.hband[0]
            + self.hband[n]
            + self.frame[AFTER];
        picture(
            behind,
            self.spec.picture.as_ref(),
            Part::Table,
            table,
            whole_table,
        );
        if self.collapse {
            // 列の集まり・列の背景は、欠片の行の始めから終わりまでの長方形にする。
            let columns = &self.spec.columns[..self.spec.columns.len().min(cols)];
            let column_box = |a: usize, b: usize| {
                let x = self.col_pos[a];
                (x, from, self.col_pos[b] + self.widths[b] - x, to - from)
            };
            let rect = |(i, b, il, bl): (f32, f32, f32, f32)| self.rect(i, b, il, bl);
            let mut c = 0;
            while c < columns.len() {
                let group = columns[c].group.as_ref();
                let mut d = c;
                while d + 1 < columns.len()
                    && columns[d + 1].group.as_ref().map(|g| g.id) == group.map(|g| g.id)
                {
                    d += 1;
                }
                if let Some(color) = group.and_then(|g| g.background) {
                    behind.push(color_rect(rect(column_box(c, d)), color));
                }
                picture(
                    behind,
                    group.and_then(|g| g.picture.as_ref()),
                    Part::Rows,
                    column_box(c, d),
                    self.extent(0, n - 1),
                );
                c = d + 1;
            }
            for (c, column) in columns.iter().enumerate() {
                if let Some(color) = column.background {
                    behind.push(color_rect(rect(column_box(c, c)), color));
                }
                picture(
                    behind,
                    column.picture.as_ref(),
                    Part::Rows,
                    column_box(c, c),
                    self.extent(0, n - 1),
                );
            }
            // 行の集まりと行の背景。列の始めから終わりまでの長方形にする。
            let (span_i, span_len) = self.rows_across();
            let mut k = 0;
            while k < rows.len() {
                let group = self.rows[rows[k].top].spec.group.as_ref();
                let mut j = k;
                while j + 1 < rows.len()
                    && self.rows[rows[j + 1].top].spec.group.as_ref().map(|g| g.id)
                        == group.map(|g| g.id)
                {
                    j += 1;
                }
                let part = (span_i, rows[k].start, span_len, rows[j].end - rows[k].start);
                if let Some(color) = group.and_then(|g| g.background) {
                    behind.push(color_rect(rect(part), color));
                }
                if let Some(group) = group.filter(|g| g.picture.is_some()) {
                    let expected = groups.get(&group.id).map_or(0.0, |&(a, b)| {
                        #[cfg(test)]
                        LINE_WORK.set(LINE_WORK.get() + 1);
                        self.extent(a, b)
                    });
                    picture(
                        behind,
                        group.picture.as_ref(),
                        Part::RowGroup(group.id),
                        part,
                        expected,
                    );
                }
                k = j + 1;
            }
            for &PlacedRow {
                top, start, end, ..
            } in rows
            {
                let row = &self.rows[top].spec;
                let part = (span_i, start, span_len, end - start);
                if let Some(color) = row.background() {
                    behind.push(color_rect(rect(part), color));
                }
                picture(
                    behind,
                    row.picture(),
                    Part::Row(top),
                    part,
                    self.row_size[top],
                );
            }
        }
        // この欠片で置いた長さを控える。
        if let Some(pictures) = pictures.as_deref_mut() {
            pictures.row_groups = groups;
            pictures.add(Part::Table, table.3);
            pictures.add(Part::Rows, to - from);
            let group_of = |row: &PlacedRow| self.rows[row.top].spec.group.as_ref().map(|g| g.id);
            for row in rows {
                pictures.add(Part::Row(row.top), row.end - row.start);
            }
            // 行の集まりは、行の間のすき間も数える。
            for part in rows.chunk_by(|a, b| group_of(a) == group_of(b)) {
                if let Some(id) = group_of(&part[0]) {
                    pictures.add(Part::RowGroup(id), part[part.len() - 1].end - part[0].start);
                }
            }
        }
    }

    /// `separate` の表の枠。切れ目の側の辺は引かない。`collapse` の指定のまま升の上限を超えた表も
    /// ここを通る。
    fn frame_lines(
        &self,
        page: &mut Page,
        table_box: (f32, f32, f32, f32),
        starts: bool,
        end: bool,
    ) {
        if self.collapse {
            return;
        }
        let (edges, radius) = cut_edges(
            self.spec.edges,
            self.spec.radius,
            (!starts, !end),
            self.vertical,
        );
        if radius.iter().any(|r| *r > 0.0) {
            page.items
                .extend(rounded_box(table_box, radius, None, Some(edges)));
        } else {
            let (x, y, w, h) = table_box;
            page.items.extend(edges_items(x, y, w, h, edges));
        }
    }

    /// `collapse` の線。帯の中央に線を置き、交点の四角は集まる線のうち勝つ 1 本で 1 回だけ
    /// 塗る。同じ指定で続く区間は 1 本につなぐ（点線・破線の目がそろう）。
    fn collapsed_lines(
        &self,
        page: &mut Page,
        grid: &table_borders::Grid,
        rows: &[PlacedRow],
        cut: (bool, bool),
    ) {
        use table_borders::{Contest, Edge, Origin};
        let cols = self.widths.len();
        let count = rows.len();
        // k 本目の横の帯の、表の行の間の番号。欠片の中の境は、次の行の上の境。
        let boundary = |k: usize| {
            rows.get(k)
                .map_or_else(|| rows[count - 1].bottom + 1, |r| r.top)
        };
        // k 本目の横の帯の厚み。行を分けた切れ目には線を引かない。
        let band_of = |k: usize| {
            if (k == 0 && cut.0) || (k == count && cut.1) {
                0.0
            } else {
                self.hband[boundary(k)]
            }
        };
        // 欠片の中の k 本目の横の帯（0..=count）の、行を積む向きの始め。
        let band_at = |k: usize| {
            if k == 0 {
                rows[0].start - band_of(0)
            } else {
                rows[k - 1].end
            }
        };
        let column_band_at = |i: usize| {
            if i < cols {
                self.col_pos[i] - self.vband[i]
            } else {
                self.col_pos[cols - 1] + self.widths[cols - 1]
            }
        };
        let junction = |i: usize, k: usize| -> Option<Edge> {
            let j = boundary(k);
            let mut contest = Contest::default();
            if i > 0 {
                contest.add(grid.horizontal(j, i - 1), Origin::Cell);
            }
            if i < cols {
                contest.add(grid.horizontal(j, i), Origin::Cell);
            }
            if k > 0 {
                contest.add(grid.vertical_line(i, rows[k - 1].bottom), Origin::Cell);
            }
            if k < count {
                contest.add(grid.vertical_line(i, rows[k].top), Origin::Cell);
            }
            contest.winner_as_drawn()
        };
        // 二重線が曲がるか分かれる交点は、線を通さず、外側と内側の線をつないで描く。
        // 向きは、列の始め・終わりと行の前・後。
        let arms = |i: usize, k: usize| {
            let j = boundary(k);
            let has = |e: Option<Edge>| e.is_some_and(|e| e.width > 0.0);
            [
                i > 0 && has(grid.horizontal(j, i - 1)),
                i < cols && has(grid.horizontal(j, i)),
                k > 0 && has(grid.vertical_line(i, rows[k - 1].bottom)),
                k < count && has(grid.vertical_line(i, rows[k].top)),
            ]
        };
        let special = |i: usize, k: usize| -> bool {
            let [start, end, before, after] = arms(i, k);
            let straight =
                (start && end && !before && !after) || (before && after && !start && !end);
            let count = [start, end, before, after]
                .into_iter()
                .filter(|a| *a)
                .count();
            count >= 2
                && !straight
                && junction(i, k).is_some_and(|e| e.style == LineStyle::Double && e.width >= 3.0)
        };
        let mut painted = vec![false; (cols + 1) * (count + 1)];
        let mut draw =
            |inline: f32, block: f32, ilen: f32, blen: f32, edge: Edge, along_i: bool| {
                let (x, y, w, h) = self.rect(inline, block, ilen, blen);
                // 紙の上で横の線は上の辺、縦の線は左の辺の明暗にする。
                let horizontal = along_i != self.vertical;
                let side = if horizontal { 0 } else { 3 };
                let style = edge.style;
                page.items.extend(
                    line_parts(
                        (x, y, w, h),
                        horizontal,
                        edge.width,
                        style,
                        round_border::shades(style, side, edge.color),
                        false,
                    )
                    .into_iter()
                    .filter_map(line_item),
                );
            };
        let offset = |band: f32, width: f32| ((band - width) / 2.0).max(0.0).floor();
        // 列の並ぶ向きの線（行の境）。
        for k in 0..=count {
            let j = boundary(k);
            let (block, band) = (band_at(k), band_of(k));
            if band <= 0.0 {
                continue;
            }
            // 交点 `c` の四角を、幅 `w` の線が通るときの、列の向きの (始め, 終わり)。
            let through = |c: usize, w: f32| {
                let ilen = self.vband[c];
                let from = column_band_at(c) + offset(ilen, w.min(ilen));
                (from, from + w.min(ilen))
            };
            walk_boundary(
                cols,
                |c| grid.horizontal(j, c),
                |c| (self.col_pos[c], self.col_pos[c] + self.widths[c]),
                |c, at_end, e| {
                    let i = c + usize::from(at_end);
                    let at = k * (cols + 1) + i;
                    // 次の区間の線が違えば、交点は次の区間に譲る。
                    let yields = at_end && i < cols && grid.horizontal(j, i) != Some(e);
                    if yields || painted[at] || special(i, k) || junction(i, k) != Some(e) {
                        return None;
                    }
                    painted[at] = true;
                    let (from, to) = through(i, e.width);
                    Some(if at_end { to } else { from })
                },
                |from, to, e| {
                    let at = block + offset(band, e.width);
                    draw(from, at, to - from, e.width, e, true);
                },
            );
        }
        // 行を積む向きの線（列の境）。
        for (i, &band) in self.vband.iter().enumerate() {
            let inline = column_band_at(i);
            if band <= 0.0 {
                continue;
            }
            walk_boundary(
                count,
                |k| grid.vertical_line(i, rows[k].top),
                |k| (rows[k].start, rows[k].end),
                |k, at_end, e| {
                    let row = k + usize::from(at_end);
                    let at = row * (cols + 1) + i;
                    if painted[at] || special(i, row) || junction(i, row) != Some(e) {
                        return None;
                    }
                    painted[at] = true;
                    let blen = band_of(row);
                    let width = e.width.min(blen);
                    let near = band_at(row) + offset(blen, width);
                    Some(if at_end { near + width } else { near })
                },
                |from, to, e| {
                    let at = inline + offset(band, e.width);
                    draw(at, from, e.width, to - from, e, false);
                },
            );
        }
        // 残りの交点。
        for k in 0..=count {
            for (i, &ilen) in self.vband.iter().enumerate() {
                let blen = band_of(k);
                if painted[k * (cols + 1) + i] || ilen <= 0.0 || blen <= 0.0 {
                    continue;
                }
                let Some(e) = junction(i, k).filter(|e| e.width > 0.0) else {
                    continue;
                };
                let inline = column_band_at(i) + offset(ilen, e.width.min(ilen));
                let block = band_at(k) + offset(blen, e.width.min(blen));
                let (across, down) = (e.width.min(ilen), e.width.min(blen));
                if !special(i, k) {
                    let rect = self.rect(inline, block, across, down);
                    page.items.push(color_rect(rect, e.color));
                    continue;
                }
                // 二重線の交点は 3×3 の升。四隅はいつも塗り、辺の中ほどは、その向きに線が
                // 出ていないときに塗る（線の通り道を開ける）。
                let line = (e.width / 3.0).max(1.0);
                let cut = |len: f32| [(0.0, line), (line, len - line * 2.0), (len - line, line)];
                let [start, end, before, after] = arms(i, k);
                for (col, (x, w)) in cut(across).into_iter().enumerate() {
                    for (row, (y, h)) in cut(down).into_iter().enumerate() {
                        let paint = match (col, row) {
                            (1, 1) => false,
                            (1, 0) => !before,
                            (1, _) => !after,
                            (0, 1) => !start,
                            (_, 1) => !end,
                            _ => true,
                        };
                        if paint && w > 0.0 && h > 0.0 {
                            let rect = self.rect(inline + x, block + y, w, h);
                            page.items.push(color_rect(rect, e.color));
                        }
                    }
                }
            }
        }
    }
}

/// 1 本の境を区間の順にたどり、同じ指定で交点まで続く区間を 1 本の線にまとめる。`claim` は
/// 区間の端（`at_end` は終わりの側）の交点をこの線が塗るときに、交点まで伸ばした端を返す。
pub(super) fn walk_boundary(
    len: usize,
    edge_at: impl Fn(usize) -> Option<table_borders::Edge>,
    extent: impl Fn(usize) -> (f32, f32),
    mut claim: impl FnMut(usize, bool, table_borders::Edge) -> Option<f32>,
    mut line: impl FnMut(f32, f32, table_borders::Edge),
) {
    let mut run: Option<(f32, f32, table_borders::Edge)> = None;
    // 前の区間が、この区間との交点まで線を伸ばした。
    let mut reached = false;
    for s in 0..len {
        let Some(e) = edge_at(s).filter(|e| e.width > 0.0) else {
            if let Some((from, to, e)) = run.take() {
                line(from, to, e);
            }
            reached = false;
            continue;
        };
        let joined = reached && run.is_some_and(|r| r.2 == e);
        let (mut from, mut to) = extent(s);
        if let Some(near) = claim(s, false, e) {
            from = near;
        }
        let far = claim(s, true, e);
        reached = far.is_some();
        to = far.unwrap_or(to);
        match run.as_mut() {
            Some(r) if joined => r.1 = to,
            _ => {
                if let Some((from, to, e)) = run.replace((from, to, e)) {
                    line(from, to, e);
                }
            }
        }
    }
    if let Some((from, to, e)) = run {
        line(from, to, e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_span_sweeps_stop_at_the_budget() {
        let mut budget = table_borders::MAX_TABLE_SLOTS;
        let (mut swept, mut dropped) = (0, false);
        for _ in 0..10_000 {
            let (rows, cut) = covered_rows(&mut budget, 1, 65_534, 65_534);
            swept += rows - 1;
            dropped |= cut;
        }
        assert!(swept <= table_borders::MAX_TABLE_SLOTS, "{swept}");
        assert!(dropped);
    }
}
