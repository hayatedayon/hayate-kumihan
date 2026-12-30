//! `mstack` と `mlongdiv`。行を桁の列にそろえて積む。
//!
//! 桁の番号は、基準の位置の左隣が 0 で、左へ 1 ずつ増える。`stackalign` が既定の
//! `decimalpoint` のときは、基準の位置が小数点になる。

use super::*;

/// 積める行の数。
const MAX_ROWS: usize = 64;
/// 使える桁の数。`position` と `shift` もこの中。
const MAX_COLUMNS: i32 = 64;
/// 行の間の空き（em）。
const ROW_GAP: f32 = 0.2;
/// 繰り上がりの字の大きさの比。
const CARRY_SCALE: f32 = 0.6;

#[derive(Clone, Copy, PartialEq)]
enum Align {
    Decimal,
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Division {
    /// 除数は被除数の左、商は上。
    LeftTop,
    /// 除数は被除数の右、商はその下。
    StackedRight,
}

/// 読み取った行。`T` は行の中の要素。
#[derive(Debug)]
enum Row<T> {
    /// 要素と、その左端の字の桁、字の数。
    Cells(Vec<(T, i32, usize)>),
    /// 下の行の上に小さく置く、繰り上がりと桁。
    Carries(Vec<(T, i32)>),
    Line {
        position: i32,
        /// 0 は式の端まで。
        length: i32,
        thickness: Option<Thickness>,
    },
}

/// `mlongdiv` の除数と、右に置くときの商。
#[derive(Debug)]
struct Head<T> {
    division: Division,
    divisor: T,
    /// 右に置く形のときだけ。左上の形の商は、先頭の行に積む。
    quotient: Option<T>,
    /// 左上の形の、被除数の行の番号（商の行の数）。
    dividend: usize,
}

#[derive(Debug)]
pub(super) struct Stack {
    rows: Vec<Row<MathNode>>,
    head: Option<Head<Box<MathNode>>>,
}

impl Stack {
    /// 中の要素。
    pub(super) fn nodes_mut(&mut self) -> impl Iterator<Item = &mut MathNode> {
        let head = self.head.iter_mut().flat_map(|head| {
            std::iter::once(&mut *head.divisor).chain(head.quotient.as_deref_mut())
        });
        let rows = self.rows.iter_mut().flat_map(|row| match row {
            Row::Cells(cells) => cells.iter_mut().map(|c| &mut c.0).collect::<Vec<_>>(),
            Row::Carries(cells) => cells.iter_mut().map(|c| &mut c.0).collect(),
            Row::Line { .. } => Vec::new(),
        });
        head.chain(rows)
    }
}

pub(super) fn is_stack(tag: &str) -> bool {
    matches!(tag, "mstack" | "mlongdiv")
}

/// 積める行か桁の数を超える `mstack`・`mlongdiv` がある。
pub(super) fn too_large(elem: &MathElem) -> bool {
    (is_stack(&elem.tag) && plan(elem).is_none()) || elem.children.iter().any(too_large)
}

/// 上限を超える式は、呼ぶ前に [`too_large`] で除いてある。
pub(super) fn read(elem: &MathElem) -> MathNode {
    let Some((rows, head)) = plan(elem) else {
        return MathNode::Empty;
    };
    let rows = rows
        .into_iter()
        .map(|row| match row {
            Row::Cells(cells) => Row::Cells(
                cells
                    .into_iter()
                    .map(|(e, column, chars)| (math_node(e), column, chars))
                    .collect(),
            ),
            Row::Carries(cells) => Row::Carries(
                cells
                    .into_iter()
                    .map(|(e, column)| (math_node(e), column))
                    .collect(),
            ),
            Row::Line {
                position,
                length,
                thickness,
            } => Row::Line {
                position,
                length,
                thickness,
            },
        })
        .collect();
    let head = head.map(|head| Head {
        division: head.division,
        divisor: Box::new(math_node(head.divisor)),
        quotient: head.quotient.map(|q| Box::new(math_node(q))),
        dividend: head.dividend,
    });
    MathNode::Stack(Box::new(Stack { rows, head }))
}

type Plan<'e> = (Vec<Row<&'e MathElem>>, Option<Head<&'e MathElem>>);

fn plan(elem: &MathElem) -> Option<Plan<'_>> {
    let align = match elem.attr("stackalign").map(str::trim) {
        Some("left") => Align::Left,
        Some("center") => Align::Center,
        Some("right") => Align::Right,
        _ => Align::Decimal,
    };
    let point = elem
        .attr("decimalpoint")
        .and_then(|v| v.trim().chars().next())
        .unwrap_or('.');
    let mut reader = Reader {
        align,
        point,
        rows: Vec::new(),
    };
    let mut rest: &[MathElem] = &elem.children;
    let mut head = None;
    if elem.tag == "mlongdiv" {
        if let [divisor, quotient, others @ ..] = rest {
            let division = match elem.attr("longdivstyle").map(str::trim) {
                Some("stackedrightright") => Division::StackedRight,
                _ => Division::LeftTop,
            };
            if division == Division::LeftTop {
                reader.element(quotient, 0)?;
            }
            head = Some(Head {
                division,
                divisor,
                quotient: (division == Division::StackedRight).then_some(quotient),
                dividend: reader.rows.len(),
            });
            rest = others;
        }
    }
    for child in rest {
        reader.element(child, 0)?;
    }
    let (mut low, mut high) = (0, 0);
    for row in &reader.rows {
        let (from, to) = match row {
            Row::Cells(cells) => cells
                .iter()
                .fold((0, 0), |(low, high), &(_, column, chars)| {
                    (low.min(column + 1 - chars as i32), high.max(column))
                }),
            Row::Carries(cells) => cells.iter().fold((0, 0), |(low, high), &(_, column)| {
                (low.min(column), high.max(column))
            }),
            Row::Line {
                position, length, ..
            } => (*position, position + (length - 1).max(0)),
        };
        (low, high) = (low.min(from), high.max(to));
    }
    (high - low < MAX_COLUMNS).then_some((reader.rows, head))
}

struct Reader<'e> {
    align: Align,
    point: char,
    rows: Vec<Row<&'e MathElem>>,
}

/// `position` と `shift`。読めない値は 0、桁の上限を超える値は `None`。
fn columns(elem: &MathElem, name: &str) -> Option<i32> {
    let value = elem
        .attr(name)
        .and_then(|v| v.trim().parse::<i64>().ok())
        .unwrap_or(0);
    (value.unsigned_abs() <= MAX_COLUMNS as u64).then_some(value as i32)
}

fn within(column: i32) -> Option<i32> {
    (column.abs() <= MAX_COLUMNS).then_some(column)
}

/// 要素が使う桁の数。字の要素は字の数、ほかは 1。
fn chars_of(elem: &MathElem) -> Option<usize> {
    if !crate::html::is_math_token(&elem.tag) {
        return Some(1);
    }
    let chars = elem.text.chars().take(MAX_COLUMNS as usize + 1).count();
    (chars <= MAX_COLUMNS as usize).then_some(chars)
}

impl<'e> Reader<'e> {
    fn push(&mut self, row: Row<&'e MathElem>) -> Option<()> {
        self.rows.push(row);
        (self.rows.len() <= MAX_ROWS).then_some(())
    }

    /// `shift` は、外の `msgroup` が左へずらす桁の数。
    fn element(&mut self, elem: &'e MathElem, shift: i32) -> Option<()> {
        match elem.tag.as_str() {
            "msgroup" => {
                let mut at = within(shift + columns(elem, "position")?)?;
                let step = columns(elem, "shift")?;
                for child in &elem.children {
                    let rows = self.rows.len();
                    self.element(child, within(at)?)?;
                    // 行を作った子の後ろだけをずらす。
                    if self.rows.len() > rows {
                        at += step;
                    }
                }
                Some(())
            }
            "mstyle" => {
                for child in &elem.children {
                    self.element(child, shift)?;
                }
                Some(())
            }
            "msrow" => {
                let shift = within(shift + columns(elem, "position")?)?;
                let cells: Vec<&MathElem> = elem.children.iter().collect();
                self.cells(&cells, shift)
            }
            "msline" => {
                let position = within(shift + columns(elem, "position")?)?;
                let length = columns(elem, "length")?.max(0);
                self.push(Row::Line {
                    position,
                    length,
                    thickness: elem.attr("mslinethickness").and_then(Thickness::parse),
                })
            }
            "mscarries" => {
                let shift = within(shift + columns(elem, "position")?)?;
                if elem.children.len() > MAX_COLUMNS as usize {
                    return None;
                }
                // 右端の子が `position` の桁。
                let count = elem.children.len() as i32;
                let cells = elem
                    .children
                    .iter()
                    .enumerate()
                    .map(|(i, child)| (child, shift + count - 1 - i as i32))
                    .collect();
                self.push(Row::Carries(cells))
            }
            _ => self.cells(&[elem], shift),
        }
    }

    fn cells(&mut self, elems: &[&'e MathElem], shift: i32) -> Option<()> {
        let mut counts = Vec::new();
        let mut length = 0;
        for elem in elems {
            let count = chars_of(elem)?;
            counts.push(count);
            length += count;
            if length > MAX_COLUMNS as usize {
                return None;
            }
        }
        // 基準の位置（行の左から何字目の前か）。
        let anchor = match self.align {
            Align::Left => 0,
            Align::Center => length.div_ceil(2),
            Align::Right => length,
            Align::Decimal => {
                let mut before = 0;
                let (mut first_end, mut point) = (None, None);
                for (elem, &count) in elems.iter().zip(&counts) {
                    if elem.tag == "mn" {
                        first_end.get_or_insert(before + count);
                        point = point.or(elem
                            .text
                            .chars()
                            .position(|c| c == self.point)
                            .map(|i| before + i));
                    }
                    before += count;
                }
                point.or(first_end).unwrap_or(length)
            }
        };
        let mut before = 0;
        let cells = elems
            .iter()
            .zip(counts)
            .map(|(&elem, count)| {
                let column = anchor as i32 - 1 - before + shift;
                before += count as i32;
                (elem, column, count)
            })
            .collect();
        self.push(Row::Cells(cells))
    }
}

/// 組んだ行。
struct Set {
    /// 箱と、左端の桁、使う桁の数。
    cells: Vec<(MathBox, i32, i32)>,
    line: Option<(i32, i32, f32)>,
    /// 左端の要素が記号の行の、その桁。
    symbol: Option<i32>,
    ascent: f32,
    descent: f32,
}

fn is_operator(node: &MathNode) -> bool {
    matches!(node, MathNode::Token { op: Some(_), .. })
}

/// 字の数だけの字形が並ぶ箱は、1 字ずつに分ける。
fn split(bx: MathBox, column: i32, chars: usize, cells: &mut Vec<(MathBox, i32, i32)>) {
    if chars == 0 {
        return;
    }
    if chars == 1 || bx.glyphs.len() != chars || !bx.rects.is_empty() {
        cells.push((bx, column, chars as i32));
        return;
    }
    for (i, (glyph, _, y)) in bx.glyphs.into_iter().enumerate() {
        let piece = MathBox {
            width: glyph.advance,
            ascent: bx.ascent,
            descent: bx.descent,
            glyphs: vec![(glyph, 0.0, y)],
            ..MathBox::empty()
        };
        cells.push((piece, column - i as i32, 1));
    }
}

impl Typesetter<'_, '_> {
    pub(super) fn stack(&mut self, stack: &Stack, cx: &Context) -> MathBox {
        let size = cx.size;
        // 字は文書の順（除数、商、行）に組み、本文の位置がその順に進むようにする。
        let head = stack.head.as_ref().map(|head| {
            let divisor = self.layout(&head.divisor, cx);
            let quotient = head.quotient.as_ref().map(|q| self.layout(q, cx));
            (head.division, divisor, quotient, head.dividend)
        });
        let rule = (size * self.metrics.rule).max(1.0);
        let gap = size * ROW_GAP;
        let mut set: Vec<Set> = Vec::with_capacity(stack.rows.len());
        for row in &stack.rows {
            let mut done = Set {
                cells: Vec::new(),
                line: None,
                symbol: None,
                ascent: 0.0,
                descent: 0.0,
            };
            match row {
                Row::Cells(cells) => {
                    done.symbol = cells
                        .iter()
                        .max_by_key(|cell| cell.1)
                        .filter(|cell| is_operator(&cell.0))
                        .map(|cell| cell.1);
                    for (node, column, chars) in cells {
                        let bx = self.layout(node, cx);
                        split(bx, *column, *chars, &mut done.cells);
                    }
                }
                Row::Carries(cells) => {
                    let small = cx.script(CARRY_SCALE);
                    for (node, column) in cells {
                        done.cells.push((self.layout(node, &small), *column, 1));
                    }
                }
                Row::Line {
                    position,
                    length,
                    thickness,
                } => {
                    let thick = thickness.map_or(rule, |t| t.px(size));
                    done.line = Some((*position, *length, thick));
                    done.ascent = thick;
                }
            }
            for (bx, ..) in &done.cells {
                done.ascent = done.ascent.max(bx.ascent);
                done.descent = done.descent.max(bx.descent);
            }
            set.push(done);
        }

        // 桁の幅。空いた桁は半角ぶん。
        let (mut low, mut high) = (0, 0);
        for row in &set {
            for &(_, column, chars) in &row.cells {
                (low, high) = (low.min(column + 1 - chars), high.max(column));
            }
            if let Some((position, length, _)) = row.line {
                low = low.min(position);
                high = high.max(position + (length - 1).max(0));
            }
        }
        // `widths` と `lefts` は左の桁から。
        let count = (high - low + 1) as usize;
        let at = |column: i32| (high - column) as usize;
        let mut widths = vec![0.0f32; count];
        for row in &set {
            for (bx, column, chars) in &row.cells {
                // 行の左端の記号は、桁を広げずに左へはみ出させる。
                if row.symbol == Some(*column) {
                    continue;
                }
                let each = bx.width / *chars as f32;
                for c in 0..*chars {
                    let width = &mut widths[at(column - c)];
                    *width = width.max(each);
                }
            }
        }
        let mut lefts = Vec::with_capacity(count + 1);
        let mut x = 0.0;
        for width in &mut widths {
            if *width <= 0.0 {
                *width = size * 0.5;
            }
            lefts.push(x);
            x += *width;
        }
        lefts.push(x);
        // 記号が式の左端を超える分だけ、全体を右へ寄せる。
        let mut over = 0.0f32;
        for row in &set {
            for (cell, column, chars) in &row.cells {
                if row.symbol == Some(*column) {
                    over = over.max(cell.width - lefts[at(column + 1 - chars) + 1]);
                }
            }
        }
        for left in &mut lefts {
            *left += over;
        }
        let total = x + over;

        let mut bx = MathBox::empty();
        let mut y = 0.0f32;
        // 行の基線と、上端、下端。
        let mut bands: Vec<(f32, f32, f32)> = Vec::with_capacity(set.len());
        for (i, row) in set.into_iter().enumerate() {
            if i > 0 {
                y += gap;
            }
            let baseline = y + row.ascent;
            bands.push((baseline, y, baseline + row.descent));
            if let Some((position, length, thick)) = row.line {
                let (from, to) = if length > 0 {
                    // 左端の桁まで届く線は、はみ出した記号の下まで引く。
                    let left = at(position + length - 1);
                    let from = if left == 0 { 0.0 } else { lefts[left] };
                    (from, lefts[at(position) + 1])
                } else if position == 0 {
                    // 長さの無い線は、小数の桁まで引く。
                    (0.0, total)
                } else {
                    (0.0, lefts[at(position) + 1])
                };
                bx.rule(from, y, to - from, thick, cx.color);
            }
            for (cell, column, chars) in row.cells {
                // 桁の中は右にそろえる。
                let right = lefts[at(column + 1 - chars) + 1];
                let x = right - cell.width;
                bx.absorb(cell, x, baseline);
            }
            y = baseline + row.descent;
        }
        let mut width = total;
        let mut height = y;
        match head {
            Some((Division::LeftTop, divisor, _, dividend)) => {
                // 商の行の下の行が被除数。無ければ商の行に並べる。
                let (baseline, top, _) = bands.get(dividend).or(bands.last()).copied().unwrap_or((
                    divisor.ascent,
                    0.0,
                    0.0,
                ));
                let paren = self.decoration(')', size, cx);
                let paren_width = paren.as_ref().map_or(0.0, |g| g.advance);
                let shift = divisor.width + paren_width;
                bx.shift(shift, 0.0);
                bx.rule(
                    divisor.width + paren_width / 2.0,
                    top - gap / 2.0 - rule / 2.0,
                    shift + total - (divisor.width + paren_width / 2.0),
                    rule,
                    cx.color,
                );
                if let Some(paren) = paren {
                    let y = baseline - size * self.metrics.ascent;
                    bx.glyphs.push((paren, divisor.width, y));
                }
                height = height.max(baseline + divisor.descent);
                width = shift + total;
                bx.absorb(divisor, 0.0, baseline);
            }
            Some((Division::StackedRight, divisor, quotient, _)) => {
                let baseline = bands.first().map_or(divisor.ascent, |b| b.0);
                let bar = total + gap;
                let left = bar + rule + gap;
                let right = left
                    + divisor
                        .width
                        .max(quotient.as_ref().map_or(0.0, |q| q.width));
                let line = baseline + divisor.descent + gap / 2.0;
                bx.rule(bar, line, right - bar, rule, cx.color);
                height = height.max(line + rule);
                width = right;
                bx.absorb(divisor, left, baseline);
                if let Some(quotient) = quotient {
                    let baseline = line + rule + gap / 2.0 + quotient.ascent;
                    height = height.max(baseline + quotient.descent);
                    bx.absorb(quotient, left, baseline);
                }
                bx.rule(bar, 0.0, rule, height, cx.color);
            }
            None => {}
        }
        // 表と同じに、全体の中ほどを式の軸にそろえる。
        let ascent = height / 2.0 + size * self.metrics.axis;
        bx.shift(0.0, -ascent);
        bx.width = width;
        bx.ascent = ascent;
        bx.descent = height - ascent;
        bx
    }
}
