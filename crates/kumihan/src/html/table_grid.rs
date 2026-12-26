//! 表の升目。セルが結合で覆う升をよけて、行と列の番号を決める。組版と、ほかの読み手が同じ
//! 数え方を使う。

/// [`place_in_grid`] の結果。
pub(crate) struct Grid {
    /// 渡した順のセルごとの（行, 列）。
    pub(crate) cells: Vec<(usize, usize)>,
    /// 列の数。
    pub(crate) columns: usize,
}

/// 行ごとのセルの `(colspan, rowspan)` を、前のセルの結合が覆う升を飛ばしながら置く。
pub(crate) fn place_in_grid<R, C>(rows: R) -> Grid
where
    R: IntoIterator<Item = C>,
    C: IntoIterator<Item = (usize, usize)>,
{
    let mut occupied: std::collections::HashSet<(usize, usize)> = Default::default();
    let mut cells = Vec::new();
    let mut columns = 0usize;
    for (r, row) in rows.into_iter().enumerate() {
        let mut c = 0usize;
        for (colspan, rowspan) in row {
            while occupied.contains(&(r, c)) {
                c += 1;
            }
            for dr in 0..rowspan {
                for dc in 0..colspan {
                    occupied.insert((r + dr, c + dc));
                }
            }
            columns = columns.max(c + colspan);
            cells.push((r, c));
            c += colspan;
        }
    }
    Grid { cells, columns }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(rows: &[&[(usize, usize)]]) -> (Vec<(usize, usize)>, usize) {
        let grid = place_in_grid(rows.iter().map(|row| row.iter().copied()));
        (grid.cells, grid.columns)
    }

    #[test]
    fn a_cell_skips_the_slots_that_spans_above_cover() {
        let rows: &[&[(usize, usize)]] = &[&[(1, 2), (2, 1)], &[(1, 1), (1, 1)]];
        assert_eq!(grid(rows), (vec![(0, 0), (0, 1), (1, 1), (1, 2)], 3));
    }

    #[test]
    fn a_column_span_widens_the_table() {
        let rows: &[&[(usize, usize)]] = &[&[(1, 1)], &[(1, 1), (3, 1)], &[]];
        assert_eq!(grid(rows), (vec![(0, 0), (1, 0), (1, 1)], 4));
    }
}
