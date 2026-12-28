//! 表の列の幅（CSS 2.2 17.5.2、CSS Tables 3 の列の寸法と配り方）。行の向きの長さで考える。

use super::{allocate_columns, ColumnSpec, PlacedCell, TableColumn};
use crate::css::{BoxSizing, ComputedStyle};

/// 指定の長さ。`Pct` は割合（1.0 が 100%）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Len {
    Px(f32),
    Pct(f32),
}

impl Len {
    pub(super) fn resolve(self, base: f32) -> f32 {
        match self {
            Len::Px(px) => px,
            Len::Pct(p) => base * p,
        }
    }
}

/// 要素の大きさの指定。組みの向きで、行の向きの値を取り出す。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Sizes {
    width: Option<Len>,
    height: Option<Len>,
    min_width: Option<Len>,
    min_height: Option<Len>,
    max_width: Option<Len>,
    max_height: Option<Len>,
    pub(super) border_box: bool,
}

/// 行の向きの (指定, 最小, 最大)。
pub(super) type InlineSizes = (Option<Len>, Option<Len>, Option<Len>);

impl Sizes {
    pub(super) fn of(style: &ComputedStyle) -> Sizes {
        let len = |px: Option<f32>, pct: u16| {
            if pct == crate::css::ZERO_PERCENT {
                Some(Len::Pct(0.0))
            } else if pct > 0 {
                Some(Len::Pct(f32::from(pct) / 10_000.0))
            } else {
                px.filter(|v| *v >= 0.0).map(Len::Px)
            }
        };
        let [w, h, max_w, max_h, min_w, min_h] = style.size_pct;
        Sizes {
            width: len(style.width, w),
            height: len(style.height, h),
            min_width: len(style.min_width, min_w),
            min_height: len(style.min_height, min_h),
            max_width: len(style.max_width, max_w),
            max_height: len(style.max_height, max_h),
            border_box: style.box_sizing == BoxSizing::BorderBox,
        }
    }

    /// 行を積む向きの指定の長さ（px だけ。`%` の高さは決める基準が無いので読まない）。
    pub(super) fn block(&self, vertical: bool) -> Option<f32> {
        let len = if vertical { self.width } else { self.height };
        match len {
            Some(Len::Px(px)) => Some(px),
            _ => None,
        }
    }

    pub(super) fn inline(&self, vertical: bool) -> InlineSizes {
        if vertical {
            (self.height, self.min_height, self.max_height)
        } else {
            (self.width, self.min_width, self.max_width)
        }
    }
}

/// 1 列の寸法。長さはセルの枠と余白を含む。
#[derive(Debug, Clone, Copy)]
pub(super) struct Column {
    /// 中身を語の途中で切らない最小の長さ（と `min-width`）。
    min: f32,
    /// 式を下限まで縮めたときの `min`。式の無い列は `min` と同じ。
    floor: f32,
    /// 式の列を縮めないと入らない表で、式の無い列に残す幅。
    comfort: f32,
    /// 折り返さないときの長さ。
    max: f32,
    /// 指定の px。
    px: Option<f32>,
    /// 指定の割合（無ければ 0）。
    pct: f32,
}

impl Column {
    fn sized(&self) -> bool {
        self.px.is_some() || self.pct > 0.0
    }

    /// 割合の指定の無いときに取りたい長さ。
    fn target(&self) -> f32 {
        self.px.unwrap_or(self.max).max(self.min)
    }
}

/// `total` を `items` の列へ、`weight` の比で足す（比が全部 0 なら等分）。
fn spread(values: &mut [f32], items: &[usize], total: f32, weight: impl Fn(usize) -> f32) {
    if items.is_empty() || total <= 0.0 {
        return;
    }
    let sum: f32 = items.iter().map(|&c| weight(c)).sum();
    for &c in items {
        values[c] += if sum > 0.0 {
            total * weight(c) / sum
        } else {
            total / items.len() as f32
        };
    }
}

#[cfg(test)]
std::thread_local! {
    /// またぐセルの分を配る所で書いた列の数。列の数でなく、またぐ列の数に比例することを
    /// テストが数える。
    static SPREAD_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// 使い回す `values` の `items` の列だけを 0 に戻してから、[`spread`] で配る。
fn spread_afresh(values: &mut [f32], items: &[usize], total: f32, weight: impl Fn(usize) -> f32) {
    #[cfg(test)]
    SPREAD_WORK.with(|work| work.set(work.get() + items.len()));
    for &c in items {
        values[c] = 0.0;
    }
    spread(values, items, total, weight);
}

/// 置いたセルと列の指定から、列の寸法を作る。`extra` はセルごとの行の向きの枠と余白、
/// `gaps[c]` は列 `c` の前のすき間と線の帯。
#[allow(clippy::too_many_arguments)]
pub(super) fn measure(
    placed: &[PlacedCell],
    cols: usize,
    specs: &[TableColumn],
    vertical: bool,
    base_font: f32,
    extra: &[f32],
    gaps: &[f32],
    // 中身の (折り返せる最小, 式を下限まで縮めた最小, 折り返さない長さ)。
    content: impl Fn(usize) -> (f32, f32, f32),
) -> Vec<Column> {
    let mut columns = vec![
        Column {
            min: base_font,
            floor: base_font,
            comfort: base_font,
            max: base_font * 2.0,
            px: None,
            pct: 0.0,
        };
        cols
    ];
    let set = |column: &mut Column, len: Option<Len>, extra: f32| match len {
        Some(Len::Px(px)) => column.px = Some(column.px.unwrap_or(0.0).max(px + extra)),
        Some(Len::Pct(p)) => column.pct = column.pct.max(p),
        None => {}
    };
    for (column, spec) in columns.iter_mut().zip(specs) {
        set(column, spec.sizes.inline(vertical).0, 0.0);
    }
    // セルの (最小, 式を縮めた最小, 最大, 指定の px, 指定に足す枠と余白)。
    let cell = |i: usize| {
        let pc = &placed[i];
        let sizes = &pc.cell.spec.sizes;
        let (width, min_width, max_width) = sizes.inline(vertical);
        let add = if sizes.border_box { 0.0 } else { extra[i] };
        let (min, shrunk, max) = content(i);
        // 列の `min-width` の `%` は、表の幅が決まる前には解けないので読まない。
        let asked = match min_width {
            Some(Len::Px(w)) => w + add,
            _ => 0.0,
        };
        let floor = (min + extra[i]).max(asked);
        let lowest = (shrunk + extra[i]).max(asked);
        let mut ceil = max + extra[i];
        if let Some(Len::Px(cap)) = max_width {
            ceil = ceil.min(cap + add);
        }
        (floor, lowest, ceil.max(floor), width, add)
    };
    let mut spanning = Vec::new();
    for (i, pc) in placed.iter().enumerate() {
        if pc.colspan != 1 {
            spanning.push(i);
            continue;
        }
        let (min, floor, max, width, add) = cell(i);
        let column = &mut columns[pc.col];
        column.min = column.min.max(min);
        column.floor = column.floor.max(floor);
        column.comfort = column.comfort.max(max.min(base_font * 4.0 + extra[i]));
        column.max = column.max.max(max);
        set(column, width, add);
    }
    // 複数の列にまたがるセルは、結合の小さいものから、足りない分を指定の無い列へ配る。
    spanning.sort_by_key(|&i| placed[i].colspan);
    let mut values = vec![0.0f32; cols];
    for i in spanning {
        let pc = &placed[i];
        let range = pc.col..pc.col + pc.colspan;
        let inner: f32 = gaps[pc.col + 1..range.end].iter().sum();
        let (min, floor, max, width, add) = cell(i);
        // セルの `%` は、またぐ列の % を引いた残りを、`%` の無い列へ中身の長さの比で配る
        // （CSS Tables 3）。
        if let Some(Len::Pct(asked)) = width {
            let have: f32 = range.clone().map(|c| columns[c].pct).sum();
            let free: Vec<usize> = range.clone().filter(|&c| columns[c].pct <= 0.0).collect();
            if asked > have && !free.is_empty() {
                spread_afresh(&mut values, &free, asked - have, |c| columns[c].max);
                for &c in &free {
                    columns[c].pct = values[c];
                }
            }
        }
        let max = match width {
            Some(Len::Px(px)) => (px + add).max(min),
            _ => max,
        };
        let auto: Vec<usize> = range.clone().filter(|&c| !columns[c].sized()).collect();
        let items = if auto.is_empty() {
            range.clone().collect()
        } else {
            auto
        };
        let have: f32 = range.clone().map(|c| columns[c].floor).sum();
        if floor - inner > have {
            spread_afresh(&mut values, &items, floor - inner - have, |c| {
                columns[c].max
            });
            for &c in &items {
                columns[c].floor += values[c];
            }
        }
        for (need, of_min) in [(min - inner, true), (max - inner, false)] {
            let get = |c: &Column| {
                if of_min {
                    c.min
                } else {
                    c.target()
                }
            };
            let have: f32 = range.clone().map(|c| get(&columns[c])).sum();
            if need <= have {
                continue;
            }
            spread_afresh(&mut values, &items, need - have, |c| columns[c].max);
            for &c in &items {
                let column = &mut columns[c];
                if of_min {
                    column.min += values[c];
                    column.max = column.max.max(column.min);
                } else if let Some(px) = column.px.as_mut() {
                    *px += values[c];
                } else {
                    column.max = column.target() + values[c];
                }
            }
        }
    }
    // 書かれた幅を超える読める幅は残さない。下限は最小を超えない。
    for column in &mut columns {
        if let Some(px) = column.px {
            column.comfort = column.comfort.min(px);
        }
        column.floor = column.floor.min(column.min);
    }
    columns
}

/// 表の幅の指定が無いときの、列の幅の和（`available` で頭打ち）。
pub(super) fn auto_total(columns: &[Column], available: f32) -> f32 {
    let pct: f32 = columns.iter().map(|c| c.pct).sum();
    if pct <= 0.0 {
        return columns
            .iter()
            .map(Column::target)
            .sum::<f32>()
            .min(available);
    }
    let others: f32 = columns
        .iter()
        .filter(|c| c.pct <= 0.0)
        .map(Column::target)
        .sum();
    if pct >= 1.0 {
        return available;
    }
    columns
        .iter()
        .filter(|c| c.pct > 0.0)
        .map(|c| c.max / c.pct)
        .fold(others / (1.0 - pct), f32::max)
        .min(available)
}

pub(super) fn min_total(columns: &[Column]) -> f32 {
    columns.iter().map(|c| c.min).sum()
}

/// 列の幅の和が `total` になるように配る。
pub(super) fn distribute(columns: &[Column], total: f32) -> Vec<f32> {
    // 最小の和が入らないときは、式の列を先に縮め、なお入らなければ比例で縮める。
    if min_total(columns) >= total {
        let specs: Vec<ColumnSpec> = columns
            .iter()
            .map(|c| ColumnSpec {
                min: c.min,
                floor: c.floor,
                comfort: c.comfort,
                max: c.target(),
                preferred: c.px,
                cap: None,
            })
            .collect();
        return allocate_columns(&specs, total);
    }
    let auto: Vec<usize> = (0..columns.len())
        .filter(|&c| !columns[c].sized())
        .collect();
    // 指定のある列が先に取る。割合の和が 100% を超えた分は、後ろの列から削る。
    let mut left = 1.0f32;
    let mut widths: Vec<f32> = columns
        .iter()
        .map(|c| {
            if c.pct > 0.0 {
                let pct = c.pct.min(left);
                left -= pct;
                (pct * total).max(c.min)
            } else {
                c.px.map_or(0.0, |px| px.max(c.min))
            }
        })
        .collect();
    let auto_min: f32 = auto.iter().map(|&c| columns[c].min).sum();
    let rest = total - widths.iter().sum::<f32>();
    if rest < auto_min {
        // 指定の列が広すぎる。最小より広い分を、比例で縮める。
        for &c in &auto {
            widths[c] = columns[c].min;
        }
        let slack: f32 = (0..columns.len()).map(|c| widths[c] - columns[c].min).sum();
        let over = widths.iter().sum::<f32>() - total;
        if slack > 0.0 {
            for (w, c) in widths.iter_mut().zip(columns) {
                *w -= over * (*w - c.min) / slack;
            }
        }
    } else if !auto.is_empty() {
        let specs: Vec<ColumnSpec> = auto
            .iter()
            .map(|&c| ColumnSpec {
                min: columns[c].min,
                floor: columns[c].min,
                comfort: columns[c].min,
                max: columns[c].max,
                preferred: None,
                cap: None,
            })
            .collect();
        let mut parts = allocate_columns(&specs, rest);
        let extra = rest - parts.iter().sum::<f32>();
        if extra > 0.0 {
            let items: Vec<usize> = (0..parts.len()).collect();
            spread(&mut parts, &items, extra, |i| columns[auto[i]].max);
        }
        for (&c, w) in auto.iter().zip(parts) {
            widths[c] = w;
        }
    } else if rest > 0.0 {
        let percent: Vec<usize> = (0..columns.len())
            .filter(|&c| columns[c].pct > 0.0)
            .collect();
        let items = if percent.is_empty() {
            (0..columns.len()).collect()
        } else {
            percent
        };
        let weights = widths.clone();
        spread(&mut widths, &items, rest, |c| weights[c]);
    }
    widths
}

/// `table-layout: fixed`: 列の指定、無ければ 1 行目のセルの指定、残りは等分（17.5.2.1）。
pub(super) fn fixed(
    placed: &[PlacedCell],
    cols: usize,
    specs: &[TableColumn],
    vertical: bool,
    extra: &[f32],
    // 指定の表の幅と、行に入る長さ。
    (total, avail): (f32, f32),
    least: f32,
) -> Vec<f32> {
    let mut given: Vec<Option<f32>> = (0..cols)
        .map(|c| {
            let len = specs.get(c)?.sizes.inline(vertical).0?;
            Some(len.resolve(total))
        })
        .collect();
    for (i, pc) in placed.iter().enumerate().filter(|(_, pc)| pc.row == 0) {
        let sizes = &pc.cell.spec.sizes;
        let Some(len) = sizes.inline(vertical).0 else {
            continue;
        };
        let add = if sizes.border_box || matches!(len, Len::Pct(_)) {
            0.0
        } else {
            extra[i]
        };
        let each = (len.resolve(total) + add) / pc.colspan as f32;
        for width in given.iter_mut().skip(pc.col).take(pc.colspan) {
            width.get_or_insert(each);
        }
    }
    let sum: f32 = given.iter().flatten().sum();
    let unset = given.iter().filter(|w| w.is_none()).count();
    let each = if unset > 0 {
        ((total - sum) / unset as f32).max(least)
    } else {
        0.0
    };
    let mut widths: Vec<f32> = given.iter().map(|w| w.unwrap_or(each)).collect();
    if unset == 0 && sum > 0.0 && sum < total {
        for w in &mut widths {
            *w *= total / sum;
        }
    }
    // 行に入らない分は、ほかの表と同じく、下限より広い分から比例で縮める。
    let wide: f32 = widths.iter().sum();
    if wide <= avail {
        return widths;
    }
    let columns: Vec<Column> = widths
        .iter()
        .map(|&w| Column {
            min: least.min(w),
            floor: least.min(w),
            comfort: w,
            max: w,
            px: Some(w),
            pct: 0.0,
        })
        .collect();
    distribute(&columns, avail)
}

#[cfg(test)]
mod tests {
    use super::super::table::{CellSpec, TableCell};
    use super::*;
    use std::sync::Arc;

    #[test]
    fn spanning_percent_cells_cost_their_own_span_not_the_column_count() {
        let cell = TableCell {
            items: Vec::new(),
            spec: Arc::new(CellSpec {
                colspan: 2,
                sizes: Sizes {
                    width: Some(Len::Pct(0.5)),
                    ..Sizes::default()
                },
                ..CellSpec::plain()
            }),
        };
        let work = |n: usize| {
            let placed: Vec<PlacedCell> = (0..n)
                .map(|i| PlacedCell {
                    row: 0,
                    col: 2 * i,
                    colspan: 2,
                    rowspan: 1,
                    cell: &cell,
                })
                .collect();
            let cols = 2 * n;
            let extra = vec![0.0; n];
            let gaps = vec![0.0; cols + 1];
            SPREAD_WORK.with(|work| work.set(0));
            let columns = measure(&placed, cols, &[], false, 16.0, &extra, &gaps, |_| {
                (1.0, 1.0, 1.0)
            });
            std::hint::black_box(columns);
            SPREAD_WORK.with(std::cell::Cell::get)
        };
        // 1 つのセルが配る回数は、またぐ 2 列の分だけで、列の数によらない。
        assert!(work(500) > 0);
        assert_eq!(work(1_000), 2 * work(500));
    }
}
