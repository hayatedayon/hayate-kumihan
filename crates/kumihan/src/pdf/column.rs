//! 横書きのフォントで 1 字ずつ下へ置いた縦の文（OCR の層に多い）を、1 つの行に
//! まとめ直す。行の切れ目は字の位置を作らない時も同じになるように、位置の控えとは
//! 別に、字を置いた所だけを追う。

use std::ops::Range;

use super::{matrix_compose, Matrix, Operand, IDENTITY, MAX_GRAPHICS_STACK};

/// まとめる、続く 1 字の行の数の下限。表の上下に並ぶ 2 つの字はまとめない。
const MIN_CHARS: usize = 3;
/// 次の字が下へ進む量の範囲（字の大きさを 1 とする）。
const STEP: (f64, f64) = (0.75, 1.3);
/// 次の字の横へのずれの上限（字の大きさを 1 とする）。
const SIDE: f64 = 0.25;

/// 行の先頭の字を置いた所。
#[derive(Debug, Clone, Copy)]
pub(super) struct Mark {
    matrix: Matrix,
    size: f64,
    /// 同じなら、今の変形が同じ。
    ctm: u32,
}

impl Mark {
    /// `previous` の字の、真下に続く字の所か。
    fn follows(&self, previous: &Mark) -> bool {
        let [a, b, c, d, e, f] = self.matrix;
        let same = self.ctm == previous.ctm
            && self.size == previous.size
            && [a, b, c, d]
                .iter()
                .zip(&previous.matrix)
                .all(|(x, y)| (x - y).abs() <= 1e-3 * (c.abs() + d.abs()));
        // 字の上の向きと、字の大きさ。
        let tall = c.hypot(d);
        let em = self.size.abs() * tall;
        if !(same && em > 0.0 && em.is_finite()) {
            return false;
        }
        let (up_x, up_y) = (c / tall, d / tall);
        let (dx, dy) = (e - previous.matrix[4], f - previous.matrix[5]);
        let down = -(dx * up_x + dy * up_y);
        let side = (dx * up_y - dy * up_x).abs();
        down >= STEP.0 * em && down <= STEP.1 * em && side <= SIDE * em
    }
}

/// 字を置く所の追跡。
pub(super) struct Column {
    line: Matrix,
    /// 行の行列が分かるか。行送りで動いた後は、次の指定まで分からない。
    known: bool,
    size: f64,
    ctm: u32,
    stack: Vec<u32>,
    last_ctm: u32,
    /// 今の行の先頭の字を置いた所。
    mark: Option<Mark>,
}

impl Default for Column {
    fn default() -> Column {
        Column {
            line: IDENTITY,
            known: true,
            size: 0.0,
            ctm: 0,
            stack: Vec::new(),
            last_ctm: 0,
            mark: None,
        }
    }
}

impl Column {
    pub(super) fn operator(&mut self, word: &str, operands: &[Operand]) {
        let number = |back: usize| match operands.iter().rev().nth(back) {
            Some(Operand::Num(value)) => Some(*value),
            _ => None,
        };
        match word {
            "BT" => {
                self.line = IDENTITY;
                self.known = true;
            }
            "Tm" => {
                let values: Option<Vec<f64>> = (0..6).rev().map(number).collect();
                if let Some(Ok(matrix)) = values.map(Matrix::try_from) {
                    self.line = matrix;
                    self.known = true;
                }
            }
            "Td" | "TD" => {
                if let (Some(x), Some(y)) = (number(1), number(0)) {
                    self.line = matrix_compose(&self.line, &[1.0, 0.0, 0.0, 1.0, x, y]);
                }
            }
            "T*" | "'" | "\"" => self.known = false,
            "Tf" => self.size = number(0).unwrap_or(0.0),
            "cm" => self.ctm = self.new_ctm(),
            "q" => {
                if self.stack.len() < MAX_GRAPHICS_STACK {
                    self.stack.push(self.ctm);
                }
            }
            "Q" => {
                if let Some(ctm) = self.stack.pop() {
                    self.ctm = ctm;
                }
            }
            _ => {}
        }
    }

    fn new_ctm(&mut self) -> u32 {
        self.last_ctm = self.last_ctm.wrapping_add(1);
        self.last_ctm
    }

    /// フォームに入る。返す値を [`Column::leave`] に渡す。
    pub(super) fn enter(&mut self) -> u32 {
        let before = self.ctm;
        self.ctm = self.new_ctm();
        before
    }

    pub(super) fn leave(&mut self, before: u32) {
        self.ctm = before;
    }

    /// 字を描いた。
    pub(super) fn shown(&mut self) {
        if self.mark.is_none() && self.known {
            self.mark = Some(Mark {
                matrix: self.line,
                size: self.size,
                ctm: self.ctm,
            });
        }
    }

    /// 行が終わった。`line` が和文の 1 字だけなら、置いた所を返す。
    pub(super) fn end_line(&mut self, line: &str) -> Option<Mark> {
        let mark = self.mark.take()?;
        let mut chars = line.chars();
        let single = chars
            .next()
            .is_some_and(crate::whitespace::is_wide_non_hangul);
        (single && chars.next().is_none()).then_some(mark)
    }
}

/// まとめる行の範囲。`marks` は行と 1 対 1 に並ぶ。
pub(super) fn columns(marks: &[Option<Mark>]) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    for at in 1..=marks.len() {
        let joins = match (marks.get(at - 1), marks.get(at)) {
            (Some(Some(previous)), Some(Some(next))) => next.follows(previous),
            _ => false,
        };
        if !joins {
            if at - start >= MIN_CHARS {
                out.push(start..at);
            }
            start = at;
        }
    }
    out
}

/// `groups` の行を、それぞれ 1 つの行につなぐ。
pub(super) fn join_lines(lines: &mut Vec<String>, groups: &[Range<usize>]) {
    if groups.is_empty() {
        return;
    }
    let mut joined = Vec::with_capacity(lines.len());
    let mut old = std::mem::take(lines).into_iter().enumerate();
    let mut groups = groups.iter().peekable();
    while let Some((at, mut line)) = old.next() {
        if let Some(group) = groups.next_if(|group| group.start == at) {
            for (_, next) in old.by_ref().take(group.len() - 1) {
                line.push_str(&next);
            }
        }
        joined.push(line);
    }
    *lines = joined;
}

#[cfg(test)]
mod tests;
