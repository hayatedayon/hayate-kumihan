//! 取り出した字の場所を、章の本文の字の番号に合わせて、本が持つ形にする。
//!
//! 字の番号は、章を読んだ結果の本文で数える。行は本文の段落と 1 対 1 に並び、
//! 読みが落とした字や置き換えた字は、段落ごとに突き合わせて外す。

use crate::text_map::{
    MapLine, MapRun, PageTextMap, RunDirection, EDGE_STRIDE, RUN_APPROXIMATE, RUN_INVISIBLE, UNIT,
};

use super::position::{Cell, Direction, PageText, Placement};
use super::Matrix;

/// 画像がページの箱を覆う割合が、これ以上なら「ほぼ全体」とする。
const COVERS_PAGE: f64 = 0.95;
/// 行の字（空白を除く）のうち、本文の字に合った割合がページ全体でこれを
/// 下回る時は、行と段落がずれているとみて位置を出さない。今の読みは行の字を
/// どれも本文に残すので、正しく並んだページは 1 になる。1 割は読みの決まりが
/// 変わって少しの字が合わなくなる時の余裕。
const MIN_MATCHED: f64 = 0.9;

/// 前の字の終わりから次の字の始まりまでが、字の大きさのこの割合を超えて
/// 離れる所で続きを切る。続きは字の終わりしか持たないので、空きを失わないため。
const GAP: f64 = 0.25;

/// 行の字が本文の段落の何字目かを、行の頭から順に突き合わせる。段落は
/// 写さずに 1 回だけなめる。
struct Align<'a> {
    line: std::str::Chars<'a>,
    /// 次に読む、行の中の字の番号。
    next: usize,
    paragraph: std::iter::Peekable<std::str::Chars<'a>>,
    /// 次に読む、段落の中の字の番号。
    at: u32,
    /// 読んだ行の字のうち空白でない物の数と、そのうち合った数。
    seen: usize,
    matched: usize,
}

impl<'a> Align<'a> {
    fn new(line: &'a str, paragraph: &'a str) -> Align<'a> {
        Align {
            line: line.chars(),
            next: 0,
            paragraph: paragraph.chars().peekable(),
            at: 0,
            seen: 0,
            matched: 0,
        }
    }

    /// 行の残りを突き合わせて、空白でない字の数と合った数を返す。
    fn finish(mut self) -> (usize, usize) {
        while let Some(c) = self.line.next() {
            self.step(c);
        }
        (self.seen, self.matched)
    }

    /// 行の `index` 字目の、段落の中の番号。本文に無い字は `None`。
    /// `index` は呼ぶたびに大きくする。
    fn find(&mut self, index: usize) -> Option<u32> {
        let mut found = None;
        while self.next <= index {
            self.next += 1;
            let c = self.line.next()?;
            found = self.step(c);
        }
        found
    }

    fn step(&mut self, c: char) -> Option<u32> {
        let found = self.matching(c);
        if !c.is_whitespace() {
            self.seen += 1;
            self.matched += usize::from(found.is_some());
        }
        found
    }

    fn matching(&mut self, c: char) -> Option<u32> {
        let mut p = *self.paragraph.peek()?;
        if p != c {
            while p.is_whitespace() && !c.is_whitespace() {
                self.paragraph.next();
                self.at += 1;
                p = *self.paragraph.peek()?;
                if p == c {
                    break;
                }
            }
            if p != c && !(c.is_ascii_whitespace() && p.is_whitespace()) {
                return None;
            }
        }
        self.paragraph.next();
        self.at += 1;
        Some(self.at - 1)
    }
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
    (value * UNIT).round().clamp(0.0, UNIT) as u16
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
}

impl Builder {
    /// 集めた字を続きにして、空にする。
    fn flush(&mut self) {
        let mut cells = std::mem::take(&mut self.group.cells);
        self.push(self.group.first, &cells);
        cells.clear();
        self.group.cells = cells;
    }

    fn push(&mut self, first: u32, cells: &[Cell]) {
        let Some(head) = cells.first() else {
            return;
        };
        let union = cells.iter().fold(*head, |mut all, c| {
            all.x0 = all.x0.min(c.x0);
            all.y0 = all.y0.min(c.y0);
            all.x1 = all.x1.max(c.x1);
            all.y1 = all.y1.max(c.y1);
            all
        });
        // 傾きの大きい続きは、囲む矩形が字よりずっと太るので、字ごとに分ける。
        let thickest = cells.iter().map(across_of).fold(0.0, f64::max);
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
        if self.runs.len().is_multiple_of(EDGE_STRIDE) {
            // 字の数の上限より、ずっと小さい。
            self.edge_starts.push(self.edges.len() as u32);
        }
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

/// ページの字の場所を作る。行と本文の段落が合わない時と、場所のある字が無い時は
/// `None`。`body` は章を読んだ本文で、先頭の段落から行が並ぶ。
pub(super) fn build(
    builder: &mut Builder,
    text: &PageText,
    lines: &[String],
    body: &str,
    image: &Matrix,
    page_box: (f64, f64, f64, f64),
) -> Option<PageTextMap> {
    let placement = Placement::new(image)?;
    let map = (text.lines.len() == lines.len())
        .then(|| fill(builder, text, lines, body, &placement))
        .flatten()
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

/// 行を順に突き合わせて、続きを `builder` に足す。段落が足りない時は `None`。
fn fill(
    builder: &mut Builder,
    text: &PageText,
    lines: &[String],
    body: &str,
    placement: &Placement,
) -> Option<()> {
    let size = (placement.width, placement.height);
    let mut paragraphs = body.split('\n');
    let mut start = 0u32;
    let (mut seen, mut matched) = (0usize, 0usize);
    for (index, line) in lines.iter().enumerate() {
        let paragraph = paragraphs.next()?;
        let mut align = Align::new(line, paragraph);
        text.each_cell(index, placement, |at, c| {
            // 本文に無い字は飛ばす。
            let Some(at) = align.find(at) else { return };
            let number = start.saturating_add(at);
            let group = &builder.group;
            let joins = group.cells.last().is_some_and(|last| {
                last.direction == c.direction
                    && last.invisible == c.invisible
                    && last.approximate == c.approximate
                    // 同じ線の上に並ぶ字だけを 1 つにする。
                    && same_line(last, &c)
                    && follows(last, &c, size)
            }) && group.first + group.cells.len() as u32 == number
                && group.cells.len() < usize::from(u16::MAX);
            if !joins {
                builder.flush();
                builder.group.first = number;
            }
            builder.group.cells.push(c);
        });
        builder.flush();
        let (line_seen, line_matched) = align.finish();
        seen += line_seen;
        matched += line_matched;
        let chars = paragraph.chars().count() as u32;
        builder.lines.push(MapLine { start, chars });
        // 段落の区切りの改行も 1 字。
        start = start.saturating_add(chars).saturating_add(1);
    }
    // 行より段落が多い本文は、どこかで並びがずれている。
    let left = paragraphs.all(str::is_empty);
    (left && matched as f64 >= seen as f64 * MIN_MATCHED).then_some(())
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
