//! 表の枠の持ち方と、`border-collapse: collapse` の決着（CSS 2.2 の 17.6.2.1）。
//!
//! 格子は論理の向きで解く。辺は「行の前・行の後・列の始め・列の終わり」の順に持ち、物理の辺
//! （上・右・下・左）との対応は縦組みかどうかで決まる。

use crate::css::{ComputedStyle, LineStyle};

/// 枠の 1 辺。`hidden` の辺は幅 0 で種類を残す。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Edge {
    pub(super) width: f32,
    pub(super) color: [u8; 4],
    pub(super) style: LineStyle,
}

/// 物理の辺。上・右・下・左の順。
pub(super) type Edges = [Option<Edge>; 4];

/// 論理の辺の番号。
pub(super) const BEFORE: usize = 0;
pub(super) const AFTER: usize = 1;
pub(super) const START: usize = 2;
pub(super) const END: usize = 3;

/// 論理の辺の並び（行の前・後、列の始め・終わり）。
pub(super) type LogicalEdges = [Option<Edge>; 4];

/// スタイルの 4 辺の枠。幅の無い辺と `none` の辺は `None`。
pub(super) fn edges_of(style: &ComputedStyle) -> Edges {
    std::array::from_fn(|side| {
        let line = style.border_styles[side];
        if line == Some(LineStyle::Hidden) {
            return Some(Edge {
                width: 0.0,
                color: [0; 4],
                style: LineStyle::Hidden,
            });
        }
        let width = style.border_widths[side];
        (width > 0.0 && line != Some(LineStyle::None)).then(|| Edge {
            width,
            color: style.border_colors[side].unwrap_or(style.color),
            style: line.unwrap_or(LineStyle::Solid),
        })
    })
}

/// 物理の辺の番号。横組みは 行の前 = 上、縦組み（行は右から左）は 行の前 = 右。
pub(super) fn physical_side(logical: usize, vertical: bool) -> usize {
    match (logical, vertical) {
        (BEFORE, false) | (START, true) => 0,
        (END, false) | (BEFORE, true) => 1,
        (AFTER, false) | (END, true) => 2,
        _ => 3,
    }
}

/// 物理の辺を論理の並びにする。
pub(super) fn logical(edges: &Edges, vertical: bool) -> LogicalEdges {
    std::array::from_fn(|side| edges[physical_side(side, vertical)])
}

/// 決着で線を出した要素の種類。同じ太さと線の種類なら、小さいほうが勝つ。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Origin {
    Cell,
    Row,
    RowGroup,
    Column,
    ColumnGroup,
    Table,
}

/// 決着の途中の 1 本。候補は、列の始め・行の前の側のものから順に入れる。
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Contest {
    hidden: bool,
    best: Option<(Edge, Origin)>,
}

/// 線の種類の強さ。大きいほうが勝つ。
fn style_rank(style: LineStyle) -> u8 {
    match style {
        LineStyle::Double => 8,
        LineStyle::Solid => 7,
        LineStyle::Dashed => 6,
        LineStyle::Dotted => 5,
        LineStyle::Ridge => 4,
        LineStyle::Outset => 3,
        LineStyle::Groove => 2,
        LineStyle::Inset => 1,
        _ => 0,
    }
}

impl Contest {
    pub(super) fn add(&mut self, edge: Option<Edge>, origin: Origin) {
        let Some(edge) = edge else { return };
        if edge.style == LineStyle::Hidden {
            self.hidden = true;
            return;
        }
        let stronger = match &self.best {
            None => true,
            Some((best, from)) => {
                let key = |e: &Edge| (e.width, style_rank(e.style));
                key(&edge) > key(best) || (key(&edge) == key(best) && origin < *from)
            }
        };
        if stronger {
            self.best = Some((edge, origin));
        }
    }

    /// 勝った線。`hidden` があれば無い。`collapse` では `outset` は `groove`、`inset` は
    /// `ridge` として描く（17.6.3）。
    pub(super) fn winner(&self) -> Option<Edge> {
        self.winner_as_drawn().map(|mut edge| {
            edge.style = match edge.style {
                LineStyle::Outset => LineStyle::Groove,
                LineStyle::Inset => LineStyle::Ridge,
                other => other,
            };
            edge
        })
    }

    /// 勝った線を、種類を読み替えずに返す（すでに読み替えた線の間の決着に使う）。
    pub(super) fn winner_as_drawn(&self) -> Option<Edge> {
        if self.hidden {
            return None;
        }
        self.best.map(|(edge, _)| edge)
    }
}

/// 決着の計算をする格子の升（行 × 列）の上限。超える表は `separate` で描いて知らせる。
pub(crate) const MAX_TABLE_SLOTS: usize = 1 << 18;

/// 物理の辺の順の padding を論理の辺の順にする。
pub(super) fn logical_padding(padding: &[f32; 4], vertical: bool) -> [f32; 4] {
    std::array::from_fn(|side| padding[physical_side(side, vertical)])
}

/// 右から左の横組みの表は、左右を入れ替えた辺で考える（列の始めが右になる）。
pub(super) fn mirrored<T: Copy>(sides: &[T; 4], rtl: bool) -> [T; 4] {
    if rtl {
        [sides[0], sides[3], sides[2], sides[1]]
    } else {
        *sides
    }
}

/// `collapse` の決着を済ませた線。
pub(super) struct Grid {
    rows: usize,
    cols: usize,
    /// 行の境（`rows + 1` 本）の、列ごとの線。
    horizontal: Vec<Option<Edge>>,
    /// 列の境（`cols + 1` 本）の、行ごとの線。
    vertical: Vec<Option<Edge>>,
}

impl Grid {
    pub(super) fn horizontal(&self, boundary: usize, col: usize) -> Option<Edge> {
        self.horizontal[boundary * self.cols + col]
    }

    pub(super) fn vertical_line(&self, boundary: usize, row: usize) -> Option<Edge> {
        self.vertical[boundary * self.rows + row]
    }

    /// 列の境ごとの帯の幅（その境の線の最大の幅を整数の px にした値）。
    pub(super) fn column_bands(&self) -> Vec<f32> {
        self.vertical.chunks(self.rows).map(widest).collect()
    }

    /// 行の境ごとの帯の幅。
    pub(super) fn row_bands(&self) -> Vec<f32> {
        self.horizontal.chunks(self.cols).map(widest).collect()
    }

    pub(super) fn resolve(
        rows: &[super::TableRow],
        placed: &[super::PlacedCell],
        cols: usize,
        vertical: bool,
        rtl: bool,
    ) -> Grid {
        let flow = |edges: &Edges| logical(&mirrored(edges, rtl), vertical);
        let n = rows.len();
        // 升を覆うセル（番号 + 1、0 は空き）。
        let mut slots = vec![0usize; n * cols];
        for (i, pc) in placed.iter().enumerate() {
            for r in pc.row..pc.row + pc.rowspan {
                for c in pc.col..pc.col + pc.colspan {
                    let slot = &mut slots[r * cols + c];
                    if *slot == 0 {
                        *slot = i + 1;
                    }
                }
            }
        }
        let cells: Vec<LogicalEdges> = placed.iter().map(|pc| flow(&pc.cell.spec.edges)).collect();
        let row_edges: Vec<LogicalEdges> = rows.iter().map(|row| flow(&row.spec.edges())).collect();
        let groups: Vec<Option<(u32, LogicalEdges)>> = rows
            .iter()
            .map(|row| row.spec.group.as_ref().map(|g| (g.id, flow(&g.edges))))
            .collect();
        let table = flow(&rows[0].spec.table.edges);
        let group_of = |r: usize| groups[r].map(|g| g.0);
        let columns = &rows[0].spec.table.columns;
        let col_edges: Vec<LogicalEdges> =
            columns.iter().take(cols).map(|c| flow(&c.edges)).collect();
        let col_groups: Vec<Option<(u32, LogicalEdges)>> = columns
            .iter()
            .take(cols)
            .map(|c| c.group.as_ref().map(|g| (g.id, flow(&g.edges))))
            .collect();
        let col_group_of = |c: usize| col_groups.get(c).copied().flatten();
        let cell_at = |r: usize, c: usize| slots[r * cols + c].checked_sub(1);
        let mut horizontal = vec![None; (n + 1) * cols];
        for j in 0..=n {
            for c in 0..cols {
                let above = j.checked_sub(1).and_then(|r| cell_at(r, c));
                let below = (j < n).then(|| cell_at(j, c)).flatten();
                if above.is_some() && above == below {
                    continue;
                }
                let mut contest = Contest::default();
                contest.add(above.and_then(|i| cells[i][AFTER]), Origin::Cell);
                contest.add(below.and_then(|i| cells[i][BEFORE]), Origin::Cell);
                if j > 0 {
                    contest.add(row_edges[j - 1][AFTER], Origin::Row);
                }
                if j < n {
                    contest.add(row_edges[j][BEFORE], Origin::Row);
                }
                if j > 0 && (j == n || group_of(j - 1) != group_of(j)) {
                    contest.add(groups[j - 1].and_then(|g| g.1[AFTER]), Origin::RowGroup);
                }
                if j < n && (j == 0 || group_of(j - 1) != group_of(j)) {
                    contest.add(groups[j].and_then(|g| g.1[BEFORE]), Origin::RowGroup);
                }
                if j == 0 {
                    contest.add(col_edges.get(c).and_then(|e| e[BEFORE]), Origin::Column);
                    contest.add(
                        col_group_of(c).and_then(|g| g.1[BEFORE]),
                        Origin::ColumnGroup,
                    );
                    contest.add(table[BEFORE], Origin::Table);
                }
                if j == n {
                    contest.add(col_edges.get(c).and_then(|e| e[AFTER]), Origin::Column);
                    contest.add(
                        col_group_of(c).and_then(|g| g.1[AFTER]),
                        Origin::ColumnGroup,
                    );
                    contest.add(table[AFTER], Origin::Table);
                }
                horizontal[j * cols + c] = contest.winner();
            }
        }
        let mut vertical_lines = vec![None; (cols + 1) * n];
        for i in 0..=cols {
            for r in 0..n {
                let start = i.checked_sub(1).and_then(|c| cell_at(r, c));
                let end = (i < cols).then(|| cell_at(r, i)).flatten();
                if start.is_some() && start == end {
                    continue;
                }
                let mut contest = Contest::default();
                contest.add(start.and_then(|s| cells[s][END]), Origin::Cell);
                contest.add(end.and_then(|e| cells[e][START]), Origin::Cell);
                let before = i.checked_sub(1);
                let after = (i < cols).then_some(i);
                contest.add(
                    before.and_then(|c| col_edges.get(c)).and_then(|e| e[END]),
                    Origin::Column,
                );
                contest.add(
                    after.and_then(|c| col_edges.get(c)).and_then(|e| e[START]),
                    Origin::Column,
                );
                let group_before = before.and_then(col_group_of);
                let group_after = after.and_then(col_group_of);
                if group_before.map(|g| g.0) != group_after.map(|g| g.0) {
                    contest.add(group_before.and_then(|g| g.1[END]), Origin::ColumnGroup);
                    contest.add(group_after.and_then(|g| g.1[START]), Origin::ColumnGroup);
                }
                for (at_edge, side) in [(i == 0, START), (i == cols, END)] {
                    if at_edge {
                        contest.add(row_edges[r][side], Origin::Row);
                        contest.add(groups[r].and_then(|g| g.1[side]), Origin::RowGroup);
                        contest.add(table[side], Origin::Table);
                    }
                }
                vertical_lines[i * n + r] = contest.winner();
            }
        }
        Grid {
            rows: n,
            cols,
            horizontal,
            vertical: vertical_lines,
        }
    }
}

fn widest(lines: &[Option<Edge>]) -> f32 {
    lines
        .iter()
        .flatten()
        .map(|e| e.width)
        .fold(0.0, f32::max)
        .ceil()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edge(width: f32, style: LineStyle) -> Option<Edge> {
        Some(Edge {
            width,
            color: [0, 0, 0, 255],
            style,
        })
    }

    fn resolve(candidates: &[(Option<Edge>, Origin)]) -> Option<(f32, LineStyle)> {
        let mut contest = Contest::default();
        for &(e, origin) in candidates {
            contest.add(e, origin);
        }
        contest.winner().map(|e| (e.width, e.style))
    }

    #[test]
    fn hidden_suppresses_the_line() {
        let got = resolve(&[
            (edge(8.0, LineStyle::Solid), Origin::Cell),
            (edge(0.0, LineStyle::Hidden), Origin::Table),
        ]);
        assert_eq!(got, None);
    }

    #[test]
    fn wider_wins_then_the_style_then_the_origin_then_the_first() {
        use LineStyle::{Dashed, Double, Solid};
        let got = resolve(&[
            (edge(1.0, Double), Origin::Cell),
            (edge(2.0, Dashed), Origin::Table),
        ]);
        assert_eq!(got, Some((2.0, Dashed)));
        let got = resolve(&[
            (edge(2.0, Solid), Origin::Cell),
            (edge(2.0, Double), Origin::Table),
        ]);
        assert_eq!(got, Some((2.0, Double)));
        let mut contest = Contest::default();
        let colored = |r| {
            Some(Edge {
                width: 1.0,
                color: [r, 0, 0, 255],
                style: Solid,
            })
        };
        contest.add(colored(1), Origin::Row);
        contest.add(colored(2), Origin::Cell);
        contest.add(colored(3), Origin::Cell);
        assert_eq!(contest.winner().unwrap().color[0], 2);
    }

    #[test]
    fn logical_sides_follow_the_writing_mode() {
        let edges: Edges = std::array::from_fn(|i| edge(i as f32 + 1.0, LineStyle::Solid));
        let widths = |vertical| logical(&edges, vertical).map(|e| e.unwrap().width);
        // 行の前・後、列の始め・終わり。
        assert_eq!(widths(false), [1.0, 3.0, 4.0, 2.0]);
        assert_eq!(widths(true), [2.0, 4.0, 1.0, 3.0]);
    }
}
