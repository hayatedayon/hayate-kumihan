//! 表の升目。セルが結合で覆う升をよけて、行と列の番号を決める。組版と、ほかの読み手が同じ
//! 数え方を使う。

use std::collections::{HashMap, VecDeque};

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

/// 行ごとの、自分を含めて同じ行の集まりに残る行の数。`rows` は行ごとの（表, 集まり）で、別の表の
/// 行（入れ子の表の行）は、外の表の集まりを分けない。
pub(crate) fn rows_left<G: PartialEq + Copy>(
    rows: impl DoubleEndedIterator<Item = (usize, G)> + ExactSizeIterator,
) -> Vec<usize> {
    // 表ごとの、今の集まりと、その最後の行。
    let mut last: HashMap<usize, (G, usize)> = HashMap::new();
    let mut left = vec![0; rows.len()];
    for (r, (table, group)) in rows.enumerate().rev() {
        let end = match last.get(&table) {
            Some(&(same, end)) if same == group => end,
            _ => {
                last.insert(table, (group, r));
                r
            }
        };
        left[r] = end - r + 1;
    }
    left
}

/// `rowspan` が覆う行の数。行の集まりの終わりで切る（HTML の決まり）。0 は集まりの終わりまで。
pub(crate) fn clip_rowspan(rowspan: usize, left: usize) -> usize {
    match rowspan {
        0 => left,
        n => n.min(left),
    }
    .max(1)
}

/// 1 行の、覆われた列のビットの並び。
type Columns = [u64; COLUMN_WORDS];
const COLUMN_WORDS: usize = super::MAX_COLUMNS.div_ceil(64);

/// 表全体の `rowspan` が下の行で覆う升の数を `left` までにして、認める `rowspan` を返す。超える
/// 結合は効かせない（1）。行をまたぐセルを行ごとにたどる手間を、升の数の上限で抑える。
pub(crate) fn within_budget(left: &mut usize, colspan: usize, rowspan: usize) -> usize {
    let cost = rowspan.saturating_sub(1).saturating_mul(colspan);
    if cost > *left {
        return 1;
    }
    *left -= cost;
    rowspan
}

/// 上の行から続く升の覚え。先頭が今の行。
pub(crate) struct Slots {
    occupied: VecDeque<Columns>,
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
        let Some(row) = self.occupied.front() else {
            return column;
        };
        while column < super::MAX_COLUMNS {
            // 語の中の、`column` から後ろの最初の 0。
            let free = !row[column / 64] & (u64::MAX << (column % 64));
            if free != 0 {
                return column / 64 * 64 + free.trailing_zeros() as usize;
            }
            column = (column / 64 + 1) * 64;
        }
        column
    }

    /// 今の行の `column` に置いた升が、後ろの行で覆う列を覚える。表の最後の列は覚えないので、
    /// 列の上限のある表では、覆われない列が行ごとに 1 つは残る。
    pub(crate) fn cover(&mut self, column: usize, colspan: usize, rowspan: usize) {
        // 印を付ける列が無ければ、行の覚えを伸ばさずに戻る。
        let end = (column + colspan).min(super::MAX_COLUMNS - 1);
        if rowspan <= 1 || column >= end {
            return;
        }
        if self.live >= self.max_slots {
            self.dropped = true;
            return;
        }
        if self.occupied.len() < rowspan {
            self.occupied.resize(rowspan, [0; COLUMN_WORDS]);
        }
        // 語ごとにまとめて印を付ける（行の数だけの手間にする）。
        for covered in self.occupied.iter_mut().take(rowspan).skip(1) {
            let mut from = column;
            while from < end {
                let word = from / 64;
                let to = end.min((word + 1) * 64);
                let mask = (u64::MAX >> (64 - (to - from))) << (from % 64);
                self.live += (mask & !covered[word]).count_ones() as usize;
                covered[word] |= mask;
                from = to;
            }
        }
    }

    pub(crate) fn end_row(&mut self) {
        let done = self.occupied.pop_front();
        self.live -= done.map_or(0, |row| {
            row.iter().map(|word| word.count_ones() as usize).sum()
        });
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
    fn free_columns_are_found_across_words() {
        let mut slots = Slots::new(usize::MAX);
        slots.cover(0, 130, 2);
        slots.cover(131, 2, 2);
        slots.end_row();
        assert_eq!(slots.free_from(0), 130);
        assert_eq!(slots.free_from(131), 133);
        assert_eq!(slots.free_from(5000), 5000);
        slots.end_row();
        assert_eq!(slots.free_from(0), 0);
    }

    #[test]
    fn a_span_in_the_last_column_keeps_no_rows() {
        let mut slots = Slots::new(usize::MAX);
        slots.cover(super::super::MAX_COLUMNS - 1, 1, 65_534);
        assert_eq!(slots.occupied.len(), 0);
    }

    #[test]
    fn row_spans_end_at_their_row_group() {
        // 表 0 は 2 行と 1 行の集まり。間の表 1 の行は、表 0 の集まりを分けない。
        let rows = [(0, 'a'), (1, 'x'), (0, 'a'), (0, 'b')];
        assert_eq!(rows_left(rows.into_iter()), [3, 1, 1, 1]);
        assert_eq!(clip_rowspan(0, 3), 3);
        assert_eq!(clip_rowspan(9, 2), 2);
        assert_eq!(clip_rowspan(2, 3), 2);
        assert_eq!(clip_rowspan(1, 3), 1);
    }

    #[test]
    fn a_column_span_widens_the_table() {
        let rows: &[&[(usize, usize)]] = &[&[(1, 1)], &[(1, 1), (3, 1)], &[]];
        assert_eq!(grid(rows), (vec![(0, 0), (1, 0), (1, 1)], 4));
    }
}
