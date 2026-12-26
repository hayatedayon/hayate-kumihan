//! 取り出した字の場所を、章の本文の字の番号に合わせて、本が持つ形にする。
//!
//! 字の番号は、章を読んだ本文で数える。章の XHTML は行を 1 段落ずつ書くので、
//! 章を読まずに、行の字へ読みと同じ空白の決まり（[`mask_text`]）を掛けて番号を決める。

use crate::html::mask_text;
use crate::text_map::{
    MapLine, MapRun, PageTextMap, RunDirection, EDGE_STRIDE, RUN_APPROXIMATE, RUN_INVISIBLE, UNIT,
};
use crate::whitespace::{Carry, Next, PlainMask};

use super::position::{Cell, Direction, PageText, Placement, Straight};
use super::Matrix;

/// 画像がページの箱を覆う割合が、これ以上なら「ほぼ全体」とする。
const COVERS_PAGE: f64 = 0.95;
/// 前の字の終わりから次の字の始まりまでが、字の大きさのこの割合を超えて
/// 離れる所で続きを切る。続きは字の終わりしか持たないので、空きを失わないため。
const GAP: f64 = 0.25;

/// 1 行を 1 段落として読んだときの、本文の字の印。
fn mask_line(line: &str) -> PlainMask {
    let mut carry = Carry::LINE_START;
    mask_text(line, &mut carry, Next::LineEnd.into())
}

/// 画像を置いた矩形が、ページの箱のどれだけを覆うか。
fn coverage(placement: &Matrix, page_box: (f64, f64, f64, f64)) -> f64 {
    let corners = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)]
        .map(|(u, v)| super::matrix_apply(placement, u, v));
    let low_x = corners.iter().map(|c| c.0).fold(f64::INFINITY, f64::min);
    let high_x = corners
        .iter()
        .map(|c| c.0)
        .fold(f64::NEG_INFINITY, f64::max);
    let low_y = corners.iter().map(|c| c.1).fold(f64::INFINITY, f64::min);
    let high_y = corners
        .iter()
        .map(|c| c.1)
        .fold(f64::NEG_INFINITY, f64::max);
    let (x0, y0, x1, y1) = page_box;
    let width = (high_x.min(x1) - low_x.max(x0)).max(0.0);
    let height = (high_y.min(y1) - low_y.max(y0)).max(0.0);
    let area = (x1 - x0) * (y1 - y0);
    if area > 0.0 {
        width * height / area
    } else {
        0.0
    }
}

fn unit(value: f64) -> u16 {
    // 範囲に収めた値は負でないので、0.5 を足して切り捨てると四捨五入になる。字ごとに呼ぶので、
    // 命令にならない `round` は使わない。非数は 0。
    ((value * UNIT).clamp(0.0, UNIT) + 0.5) as u16
}

fn across_of(cell: &Cell) -> f64 {
    match cell.direction {
        Direction::Right | Direction::Left => cell.y1 - cell.y0,
        Direction::Down | Direction::Up => cell.x1 - cell.x0,
    }
}

/// 続きに足している字。
#[derive(Default)]
struct Group {
    first: u32,
    cells: Vec<Cell>,
}

/// 続きを作る領域。本 1 冊で使い回す。
#[derive(Default)]
pub(super) struct Builder {
    lines: Vec<MapLine>,
    runs: Vec<MapRun>,
    edges: Vec<u16>,
    edge_starts: Vec<u32>,
    group: Group,
    /// まとめて作る道を使わない（結果を比べるテストで使う）。
    #[cfg(test)]
    cells_only: bool,
}

impl Builder {
    /// 集めた字を続きにして、空にする。
    fn flush(&mut self) {
        let mut cells = std::mem::take(&mut self.group.cells);
        self.push(self.group.first, &cells);
        cells.clear();
        self.group.cells = cells;
    }

    fn takes_straight(&self) -> bool {
        #[cfg(test)]
        let cells_only = self.cells_only;
        #[cfg(not(test))]
        let cells_only = false;
        !cells_only
    }

    /// 字 1 つを足す。前の字に続かなければ、そこまでを続きにする。
    fn add(&mut self, number: u32, c: Cell, size: (f64, f64)) {
        let group = &self.group;
        let joins = group.cells.last().is_some_and(|last| joins(last, &c, size))
            && group.first + group.cells.len() as u32 == number
            && group.cells.len() < usize::from(u16::MAX);
        if !joins {
            self.flush();
            self.group.first = number;
        }
        self.group.cells.push(c);
    }

    /// まとめて持っていた続き `pending` を、字ごとの枠にする。
    fn spread(&mut self, pending: &mut Option<(u32, Straight<'_>)>) {
        if let Some((first, run)) = pending.take() {
            self.group.first = first;
            self.group.cells.extend((0..run.len()).map(|i| run.cell(i)));
        }
    }

    /// まとめて持っていた続き `pending` を、続きにする。[`Builder::push`] に字ごとの枠を
    /// 渡したのと同じ値になる。
    fn settle(&mut self, pending: &mut Option<(u32, Straight<'_>)>) {
        let Some((first, run)) = pending.take() else {
            return;
        };
        let x0 = run.cell(0).x0;
        let x1 = run.cell(run.len() - 1).x1;
        let along = x1 - x0;
        self.start_edges();
        // 右端は戻らないので、前の終わりに揃える手間は要らない。
        self.edges.extend(run.rights().map(|right| {
            unit(if along > 0.0 {
                (right - x0) / along
            } else {
                0.0
            })
        }));
        self.runs.push(MapRun {
            first,
            chars: run.len() as u16,
            direction: RunDirection::Right,
            flags: if run.invisible { RUN_INVISIBLE } else { 0 },
            x: unit(x0),
            y: unit(run.y0),
            along: unit(along),
            across: unit(run.y1 - run.y0),
        });
    }

    /// 次の続きの、端の値の始まりを控える。
    fn start_edges(&mut self) {
        if self.runs.len().is_multiple_of(EDGE_STRIDE) {
            // 字の数の上限より、ずっと小さい。
            self.edge_starts.push(self.edges.len() as u32);
        }
    }

    fn push(&mut self, first: u32, cells: &[Cell]) {
        let Some(head) = cells.first() else {
            return;
        };
        let (mut union, mut thickest) = (*head, 0.0f64);
        for cell in cells {
            union.x0 = union.x0.min(cell.x0);
            union.y0 = union.y0.min(cell.y0);
            union.x1 = union.x1.max(cell.x1);
            union.y1 = union.y1.max(cell.y1);
            thickest = thickest.max(across_of(cell));
        }
        // 傾きの大きい続きは、囲む矩形が字よりずっと太るので、字ごとに分ける。
        if cells.len() > 1 && across_of(&union) > 2.0 * thickest {
            for (i, cell) in cells.iter().enumerate() {
                self.push(first + i as u32, std::slice::from_ref(cell));
            }
            return;
        }
        let horizontal = matches!(head.direction, Direction::Right | Direction::Left);
        let (along, across) = if horizontal {
            (union.x1 - union.x0, union.y1 - union.y0)
        } else {
            (union.y1 - union.y0, union.x1 - union.x0)
        };
        self.start_edges();
        if cells.len() > 1 {
            // 読む向きの始まりから測った字の終わり。戻る字は前の終わりに揃える。
            let mut last = 0.0f64;
            for cell in cells {
                let end = match head.direction {
                    Direction::Right => cell.x1 - union.x0,
                    Direction::Left => union.x1 - cell.x0,
                    Direction::Down => cell.y1 - union.y0,
                    Direction::Up => union.y1 - cell.y0,
                };
                last = last.max(if along > 0.0 { end / along } else { 0.0 });
                self.edges.push(unit(last));
            }
        }
        let mut flags = 0;
        if head.invisible {
            flags |= RUN_INVISIBLE;
        }
        if head.approximate {
            flags |= RUN_APPROXIMATE;
        }
        self.runs.push(MapRun {
            first,
            chars: cells.len() as u16,
            direction: match head.direction {
                Direction::Right => RunDirection::Right,
                Direction::Left => RunDirection::Left,
                Direction::Down => RunDirection::Down,
                Direction::Up => RunDirection::Up,
            },
            flags,
            x: unit(union.x0),
            y: unit(union.y0),
            along: unit(along),
            across: unit(across),
        });
    }
}

/// 2 つの字が、読む向きに続けて置かれているか。`size` は画像の横と縦の長さで、
/// 割合で持つ向きごとの尺度をそろえる。
fn follows(a: &Cell, b: &Cell, size: (f64, f64)) -> bool {
    let (gap, along_size, across_size) = match a.direction {
        Direction::Right => (b.x0 - a.x1, size.0, size.1),
        Direction::Left => (a.x0 - b.x1, size.0, size.1),
        Direction::Down => (b.y0 - a.y1, size.1, size.0),
        Direction::Up => (a.y0 - b.y1, size.1, size.0),
    };
    (gap * along_size).abs() <= GAP * across_of(a) * across_size
}

/// 2 つの字を、同じ続きにできるか（番号と数は別に見る）。
fn joins(last: &Cell, c: &Cell, size: (f64, f64)) -> bool {
    last.direction == c.direction
        && last.invisible == c.invisible
        && last.approximate == c.approximate
        // 同じ線の上に並ぶ字だけを 1 つにする。
        && same_line(last, c)
        && follows(last, c, size)
}

/// ページの字の場所を作る。行の字の数が合わない時と、場所のある字が無い時は `None`。
pub(super) fn build(
    builder: &mut Builder,
    text: &PageText,
    lines: &[String],
    image: &Matrix,
    page_box: (f64, f64, f64, f64),
) -> Option<PageTextMap> {
    let placement = Placement::new(image)?;
    let map = (text.lines.len() == lines.len())
        .then(|| fill(builder, text, lines, &placement))
        .filter(|()| !builder.runs.is_empty())
        .map(|()| PageTextMap {
            lines: builder.lines.as_slice().into(),
            runs: builder.runs.as_slice().into(),
            edges: builder.edges.as_slice().into(),
            edge_starts: builder.edge_starts.as_slice().into(),
            covers_page: coverage(image, page_box) >= COVERS_PAGE,
        });
    builder.lines.clear();
    builder.runs.clear();
    builder.edges.clear();
    builder.edge_starts.clear();
    builder.group.cells.clear();
    map
}

/// 行を順に読んで、続きを `builder` に足す。
fn fill(builder: &mut Builder, text: &PageText, lines: &[String], placement: &Placement) {
    let size = (placement.width, placement.height);
    let mut start = 0u32;
    for (index, line) in lines.iter().enumerate() {
        let mask = mask_line(line);
        // 全部の字が本文の字の行は、行の中の番号がそのまま段落の中の番号になる。
        let simple = mask.is_default(line);
        let mut counted = mask.counted(line);
        // 次に `counted` から読む行の中の番号と、そこまでの本文の字の数。
        let (mut next, mut before) = (0usize, 0u32);
        // まとめて持つ続き。これがある間、`builder` の字の枠は空。
        let mut pending: Option<(u32, Straight<'_>)> = None;
        for run in text.line_runs(index) {
            // 本文に無い字のある行は、字ごとに見る。
            let straight = (simple && builder.takes_straight())
                .then(|| text.straight(run, placement))
                .flatten();
            if let Some(straight) = straight {
                let number = start.saturating_add(straight.first);
                let head = straight.cell(0);
                let joined = match &pending {
                    Some((first, last)) => {
                        first + last.len() as u32 == number
                            && joins(&last.cell(last.len() - 1), &head, size)
                    }
                    None => builder.group.cells.last().is_some_and(|last| {
                        builder.group.first + builder.group.cells.len() as u32 == number
                            && joins(last, &head, size)
                    }),
                };
                if !joined {
                    builder.settle(&mut pending);
                    builder.flush();
                    pending = Some((number, straight));
                    continue;
                }
            }
            // 続く字があるかもしれないので、まとめて持っていた続きは字の枠に戻す。
            builder.spread(&mut pending);
            text.run_cells(run, placement, |at, c| {
                let within = if simple {
                    at as u32
                } else {
                    while next < at {
                        before += u32::from(counted.next() == Some(true));
                        next += 1;
                    }
                    next += 1;
                    // 本文に無い字は飛ばす。
                    if counted.next() != Some(true) {
                        return;
                    }
                    before += 1;
                    before - 1
                };
                builder.add(start.saturating_add(within), c, size);
            });
        }
        builder.settle(&mut pending);
        builder.flush();
        let chars = mask.count(line) as u32;
        builder.lines.push(MapLine { start, chars });
        // 段落の区切りの改行も 1 字。
        start = start.saturating_add(chars).saturating_add(1);
    }
}

/// 2 つの字の枠が、読む向きに直角の方向で半分より多く重なるか。
fn same_line(a: &Cell, b: &Cell) -> bool {
    let (low, high, size) = match a.direction {
        Direction::Right | Direction::Left => (a.y0.max(b.y0), a.y1.min(b.y1), across_of(a)),
        Direction::Down | Direction::Up => (a.x0.max(b.x0), a.x1.min(b.x1), across_of(a)),
    };
    high - low > size / 2.0
}

#[cfg(test)]
mod tests;
