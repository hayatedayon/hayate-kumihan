//! 表の升目。セルが結合で覆う升をよけて、行と列の番号を決める。組版と、ほかの読み手が同じ
//! 数え方を使う。

use std::collections::{HashSet, VecDeque};

/// [`place_in_grid`] の結果。
pub(crate) struct Grid {
    /// 渡した順のセルごとの（行, 列）。
    pub(crate) cells: Vec<(usize, usize)>,
    /// 列の数。
    pub(crate) columns: usize,
    /// 覚える升が上限に達して、上の行からの結合を覚えるのをやめたか。
    pub(crate) dropped: bool,
}

/// 行ごとのセルの `(colspan, rowspan)` を、前のセルの結合が覆う升を飛ばしながら置く。
/// 上の行から続く升は、同時に `max_slots` まで覚える。超える分の結合は覚えない。
pub(crate) fn place_in_grid<R, C>(rows: R, max_slots: usize) -> Grid
where
    R: IntoIterator<Item = C>,
    C: IntoIterator<Item = (usize, usize)>,
{
    let mut slots = Slots::new(max_slots);
    let mut cells = Vec::new();
    let mut columns = 0usize;
    for (r, row) in rows.into_iter().enumerate() {
        let mut c = 0usize;
        for (colspan, rowspan) in row {
            c = slots.free_from(c);
            slots.cover(c, colspan, rowspan);
            columns = columns.max(c + colspan);
            cells.push((r, c));
            c += colspan;
        }
        slots.end_row();
    }
    Grid {
        cells,
        columns,
        dropped: slots.dropped,
    }
}

/// 上の行から続く升の覚え。先頭が今の行。
pub(crate) struct Slots {
    occupied: VecDeque<HashSet<usize>>,
    live: usize,
    max_slots: usize,
    dropped: bool,
}

impl Slots {
    pub(crate) fn new(max_slots: usize) -> Self {
        Self {
            occupied: VecDeque::new(),
            live: 0,
            max_slots,
            dropped: false,
        }
    }

    /// 今の行の `column` から数えて、覆われていない最初の列。
    pub(crate) fn free_from(&self, mut column: usize) -> usize {
        while self
            .occupied
            .front()
            .is_some_and(|row| row.contains(&column))
        {
            column += 1;
        }
        column
    }

    /// 今の行の `column` に置いた升が、後ろの行で覆う列を覚える。表の最後の列は覚えないので、
    /// 列の上限のある表では、覆われない列が行ごとに 1 つは残る。
    pub(crate) fn cover(&mut self, column: usize, colspan: usize, rowspan: usize) {
        if rowspan <= 1 {
            return;
        }
        if self.live >= self.max_slots {
            self.dropped = true;
            return;
        }
        if self.occupied.len() < rowspan {
            self.occupied.resize_with(rowspan, HashSet::new);
        }
        let end = (column + colspan).min(super::MAX_COLUMNS - 1);
        for covered in self.occupied.iter_mut().take(rowspan).skip(1) {
            for slot in column..end {
                self.live += usize::from(covered.insert(slot));
            }
        }
    }

    pub(crate) fn end_row(&mut self) {
        self.live -= self.occupied.pop_front().map_or(0, |row| row.len());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(rows: &[&[(usize, usize)]]) -> (Vec<(usize, usize)>, usize) {
        let grid = place_in_grid(rows.iter().map(|row| row.iter().copied()), usize::MAX);
        (grid.cells, grid.columns)
    }

    #[test]
    fn a_cell_skips_the_slots_that_spans_above_cover() {
        let rows: &[&[(usize, usize)]] = &[&[(1, 2), (2, 1)], &[(1, 1), (1, 1)]];
        assert_eq!(grid(rows), (vec![(0, 0), (0, 1), (1, 1), (1, 2)], 3));
    }

    #[test]
    fn rows_that_are_done_do_not_count_against_the_limit() {
        let row: &[(usize, usize)] = &[(1, 2), (1, 2)];
        let rows = vec![row; 100];
        let grid = place_in_grid(rows.iter().map(|row| row.iter().copied()), 4);
        assert!(!grid.dropped);
        assert_eq!(grid.columns, 4);
    }

    #[test]
    fn a_column_span_widens_the_table() {
        let rows: &[&[(usize, usize)]] = &[&[(1, 1)], &[(1, 1), (3, 1)], &[]];
        assert_eq!(grid(rows), (vec![(0, 0), (1, 0), (1, 1)], 4));
    }
}
