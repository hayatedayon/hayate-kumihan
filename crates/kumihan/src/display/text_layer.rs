//! 絵のページに重ねる字の位置（字の層）。描く項目は持たず、位置を引く口だけが読む。
//!
//! 字形と字の層は、同じページには置かない。字のあるページは組んだ字から位置を引き、
//! 字の層は、字の無い絵のページにだけ載せる（[`Page::add_text_layer`] が確かめる）。

use std::sync::Arc;

use super::{
    caret_across, caret_along, distance_squared, far_side, inline_flow, merge_rect, FlowDirection,
    LineBox, Page, PageTurn, Rect, LINE_ENDS_PARAGRAPH, LINE_REVERSED, LINE_VERTICAL,
};
use crate::location::{BookPosition, BookRange, ChapterRange, CharOffset, TextRange};
use crate::text_map::{PageTextMap, RunDirection, EDGE_STRIDE, UNIT};

/// 画像 1 枚の上の字の位置。画像の割合 (u, v) は、ページの
/// `origin + u * across + v * down` にある。
#[derive(Clone)]
pub(crate) struct TextLayer {
    map: Arc<PageTextMap>,
    origin: (f32, f32),
    across: (f32, f32),
    down: (f32, f32),
    pub(crate) chapter: usize,
}

/// 字 1 つの枠。
#[derive(Clone, Copy)]
struct Cell {
    rect: Rect,
    /// 章の中の字の位置。
    at: usize,
    /// 字を読み進む向き。
    direction: FlowDirection,
}

impl TextLayer {
    /// ページの座標の矩形。引数は画像の割合。
    fn rect(&self, (u0, v0): (f32, f32), (u1, v1): (f32, f32)) -> Rect {
        let point = |u: f32, v: f32| {
            (
                self.origin.0 + u * self.across.0 + v * self.down.0,
                self.origin.1 + u * self.across.1 + v * self.down.1,
            )
        };
        let (a, b) = (point(u0, v0), point(u1, v1));
        Rect::new(
            a.0.min(b.0),
            a.1.min(b.1),
            (a.0 - b.0).abs(),
            (a.1 - b.1).abs(),
        )
    }

    fn direction(&self, run: RunDirection) -> FlowDirection {
        let (x, y) = match run {
            RunDirection::Right => self.across,
            RunDirection::Left => (-self.across.0, -self.across.1),
            RunDirection::Down => self.down,
            RunDirection::Up => (-self.down.0, -self.down.1),
        };
        if x.abs() >= y.abs() {
            inline_flow(false, x < 0.0)
        } else {
            inline_flow(true, y < 0.0)
        }
    }

    /// 字の枠を、続きの順に。
    fn cells(&self) -> impl Iterator<Item = Cell> + '_ {
        self.cells_from(0)
    }

    /// 位置 `at` 以後の字を持つ、最初の続きの番号。続きは本文の順に並ぶ。
    fn run_at(&self, at: usize) -> usize {
        self.map
            .runs
            .partition_point(|run| run.first as usize + usize::from(run.chars) <= at)
    }

    /// `first` 番の続きからの字の枠。前の続きは、端の値の始まりを数えるだけで読み飛ばす。
    fn cells_from(&self, first: usize) -> impl Iterator<Item = Cell> + '_ {
        let runs = self.map.runs.get(first..).unwrap_or_default();
        let block = first / EDGE_STRIDE;
        let skipped: usize = self
            .map
            .runs
            .get(block * EDGE_STRIDE..first)
            .unwrap_or_default()
            .iter()
            .map(|run| edge_count(run.chars))
            .sum();
        let start = self
            .map
            .edge_starts
            .get(block)
            .map_or(self.map.edges.len(), |&start| start as usize + skipped);
        let mut edges = self.map.edges.get(start..).unwrap_or_default();
        runs.iter().flat_map(move |run| {
            let chars = usize::from(run.chars);
            let (ends, rest) = edges.split_at(edge_count(run.chars).min(edges.len()));
            edges = rest;
            let share = |value: u16| (f64::from(value) / UNIT) as f32;
            let (x, y) = (share(run.x), share(run.y));
            let (along, across) = (share(run.along), share(run.across));
            let direction = self.direction(run.direction);
            (0..chars).map(move |i| {
                let from = i.checked_sub(1).and_then(|i| ends.get(i)).copied();
                let start = from.map_or(0.0, share) * along;
                let end = ends.get(i).copied().map_or(1.0, share) * along;
                let (near, far) = match run.direction {
                    RunDirection::Right => ((x + start, y), (x + end, y + across)),
                    RunDirection::Left => ((x + along - end, y), (x + along - start, y + across)),
                    RunDirection::Down => ((x, y + start), (x + across, y + end)),
                    RunDirection::Up => ((x, y + along - end), (x + across, y + along - start)),
                };
                Cell {
                    rect: self.rect(near, far),
                    at: run.first as usize + i,
                    direction,
                }
            })
        })
    }

    pub(crate) fn shift(&mut self, dx: f32, dy: f32) {
        self.origin.0 += dx;
        self.origin.1 += dy;
    }

    pub(crate) fn scale_translate(&mut self, scale: f32, dx: f32, dy: f32) {
        self.origin = (self.origin.0 * scale + dx, self.origin.1 * scale + dy);
        self.across = (self.across.0 * scale, self.across.1 * scale);
        self.down = (self.down.0 * scale, self.down.1 * scale);
    }

    /// 大きさ `page` のページと一緒に回す。
    pub(super) fn turn(&mut self, turn: PageTurn, page: (f32, f32)) {
        let at = turn.rect(
            Rect::new(self.origin.0, self.origin.1, 0.0, 0.0),
            page.0,
            page.1,
        );
        self.origin = (at.x, at.y);
        self.across = turn.vector(self.across.0, self.across.1);
        self.down = turn.vector(self.down.0, self.down.1);
    }
}

fn is_pointed(cell: &Cell) -> bool {
    // 幅か高さの無い字は指せない。
    cell.rect.width > 0.0 && cell.rect.height > 0.0
}

/// 続きが持つ端の値の数。1 字の続きは持たない。
fn edge_count(chars: u16) -> usize {
    if chars >= 2 {
        usize::from(chars)
    } else {
        0
    }
}

impl Page {
    /// 章 `chapter` の字の位置を、画像を置いた矩形 `rect` の上に載せ、行を足す。
    pub(crate) fn add_text_layer(&mut self, map: Arc<PageTextMap>, rect: Rect, chapter: usize) {
        debug_assert!(
            self.base_glyphs().next().is_none(),
            "字形のあるページには字の層を載せない"
        );
        let layer = TextLayer {
            map,
            origin: (rect.x, rect.y),
            across: (rect.width, 0.0),
            down: (0.0, rect.height),
            chapter,
        };
        // 行の範囲と、そこに入る字の枠の囲み。
        let mut boxes: Vec<Option<(Rect, FlowDirection)>> = vec![None; layer.map.lines.len()];
        for cell in layer.cells() {
            let line = layer
                .map
                .lines
                .partition_point(|line| line.start as usize <= cell.at)
                .checked_sub(1);
            let Some(found) = line.and_then(|line| boxes.get_mut(line)) else {
                continue;
            };
            *found = Some(match *found {
                Some((around, direction)) => (super::union_rect(around, cell.rect), direction),
                None => (cell.rect, cell.direction),
            });
        }
        let chapter = u32::try_from(chapter).unwrap_or(u32::MAX);
        for (line, found) in layer.map.lines.iter().zip(boxes) {
            let Some((around, direction)) = found else {
                continue;
            };
            let mut flags = LINE_ENDS_PARAGRAPH;
            if direction.is_vertical() {
                flags |= LINE_VERTICAL;
            }
            if direction.is_reversed() {
                flags |= LINE_REVERSED;
            }
            self.lines.push(LineBox {
                rect: around,
                text: around,
                chapter,
                start: line.start,
                end: line.start.saturating_add(line.chars),
                flags,
            });
        }
        self.text_layers.push(layer);
    }

    /// 章 `chapter` の層の字の、章の中の位置と枠と読む向き。
    pub(super) fn each_layer_cell(
        &self,
        chapter: usize,
        mut each: impl FnMut(usize, Rect, FlowDirection),
    ) {
        for cell in self.layers_of(chapter).flat_map(TextLayer::cells) {
            each(cell.at, cell.rect, cell.direction);
        }
    }

    /// 章の番号と字の枠を、すべての層から。
    fn layer_cells(&self) -> impl Iterator<Item = (usize, Cell)> + '_ {
        self.text_layers
            .iter()
            .flat_map(|layer| layer.cells().map(move |cell| (layer.chapter, cell)))
    }

    /// 点で指せる字の枠。
    fn pointed_cells(&self) -> impl Iterator<Item = (usize, Cell)> + '_ {
        self.layer_cells().filter(|(_, cell)| is_pointed(cell))
    }

    fn layers_of(&self, chapter: usize) -> impl DoubleEndedIterator<Item = &TextLayer> {
        self.text_layers
            .iter()
            .filter(move |layer| layer.chapter == chapter)
    }

    /// 章の、本文の順で最後の指せる字。後ろの続きから探す。
    fn last_cell(&self, chapter: usize) -> Option<Cell> {
        self.layers_of(chapter)
            .filter_map(|layer| {
                (0..layer.map.runs.len()).rev().find_map(|run| {
                    let chars = usize::from(layer.map.runs[run].chars);
                    layer.cells_from(run).take(chars).filter(is_pointed).last()
                })
            })
            .reduce(|a, b| if b.at > a.at { b } else { a })
    }

    pub(super) fn layer_has_text(&self) -> bool {
        self.layer_cells().next().is_some()
    }

    pub(super) fn layer_position_at_point(&self, x: f32, y: f32) -> Option<BookPosition> {
        let mut best: Option<(usize, Cell, f32)> = None;
        for (chapter, cell) in self.pointed_cells() {
            let distance = distance_squared(cell.rect, x, y);
            // 同じ距離なら先の字。重なる枠の中では、後の字。
            if best.is_none_or(|(_, _, d)| distance < d || distance == 0.0) {
                best = Some((chapter, cell, distance));
            }
        }
        let (chapter, cell, _) = best?;
        let after = far_side(cell.rect, cell.direction, x, y);
        Some(BookPosition::new(
            chapter,
            CharOffset::new(cell.at + usize::from(after)),
        ))
    }

    pub(super) fn layer_char_at_point(&self, x: f32, y: f32) -> Option<ChapterRange> {
        let (chapter, cell) = self
            .pointed_cells()
            .filter(|(_, cell)| cell.rect.contains((x, y)))
            .last()?;
        let range = TextRange::new(CharOffset::new(cell.at), CharOffset::new(cell.at + 1));
        Some(ChapterRange::new(chapter, range))
    }

    /// 字形のページと同じ順で字を選ぶ。その位置の字の手前、直前の字の後ろ、次の字の手前、
    /// 最後の字の後ろ。`line` を渡したときは、その行の終わりでは直前の字の後ろ。
    pub(super) fn layer_caret(&self, at: BookPosition, line: Option<&LineBox>) -> Option<Rect> {
        let offset = at.char_offset.get();
        if offset < self.layer_start(at.chapter_index)? || offset > self.layer_end(at.chapter_index)
        {
            return None;
        }
        let at_end = line.is_some_and(|line| {
            let range = line.range();
            range.chapter_index() == at.chapter_index && range.range().end().get() == offset
        });
        let (mut holding, mut ending, mut following) = (None, None, None);
        for layer in self.layers_of(at.chapter_index) {
            // 直前の字から読み、後ろの字が 1 つ見つかれば終わる。
            let before = offset.saturating_sub(1);
            for cell in layer.cells_from(layer.run_at(before)).filter(is_pointed) {
                if cell.at == offset {
                    holding = Some(cell);
                } else if cell.at + 1 == offset {
                    ending = Some(cell);
                } else if cell.at > offset {
                    if following.is_none_or(|f: Cell| cell.at < f.at) {
                        following = Some(cell);
                    }
                    break;
                }
            }
        }
        let (cell, after) = ending
            .filter(|_| at_end)
            .map(|c| (c, true))
            .or_else(|| holding.map(|c| (c, false)))
            .or_else(|| ending.map(|c| (c, true)))
            .or_else(|| following.map(|c| (c, false)))
            .or_else(|| self.last_cell(at.chapter_index).map(|c| (c, true)))?;
        let vertical = cell.direction.is_vertical();
        let (x, y) = (
            cell.rect.x + cell.rect.width / 2.0,
            cell.rect.y + cell.rect.height / 2.0,
        );
        let row = self
            .lines
            .iter()
            .rfind(|l| l.range().chapter_index() == at.chapter_index && l.rect.contains((x, y)));
        let across = row.map_or(cell.rect, |l| caret_across(l.rect, cell.rect, vertical));
        Some(caret_along(
            cell.rect,
            across,
            vertical,
            after != cell.direction.is_reversed(),
        ))
    }

    /// 章の、ページにある字の範囲の始め。層の無い章は `None`。
    fn layer_start(&self, chapter: usize) -> Option<usize> {
        self.text_layers
            .iter()
            .any(|layer| layer.chapter == chapter)
            .then_some(0)
    }

    fn layer_end(&self, chapter: usize) -> usize {
        if self.spread_pages.is_empty() {
            return self.char_end.get();
        }
        self.spread_pages
            .iter()
            .find(|p| p.chapter == chapter)
            .map_or(0, |p| p.text.end().get())
    }

    pub(super) fn layer_rects(&self, range: BookRange) -> Vec<Rect> {
        let (start, end) = (range.start(), range.end());
        let mut rects: Vec<Rect> = Vec::new();
        for layer in &self.text_layers {
            let chapter = layer.chapter;
            if chapter < start.chapter_index || chapter > end.chapter_index {
                continue;
            }
            let from = if chapter == start.chapter_index {
                start.char_offset.get()
            } else {
                0
            };
            let to = if chapter == end.chapter_index {
                end.char_offset.get()
            } else {
                usize::MAX
            };
            let cells = layer
                .cells_from(layer.run_at(from))
                .skip_while(|cell| cell.at < from)
                .take_while(|cell| cell.at < to);
            for cell in cells {
                let vertical = cell.direction.is_vertical();
                let reversed = cell.direction.is_reversed();
                if !merge_rect(&mut rects, cell.rect, vertical, reversed, false) {
                    rects.push(cell.rect);
                }
            }
        }
        rects
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text_map::{MapLine, MapRun};

    const SERIF: &[u8] = include_bytes!("../../tests/fonts/HayateTestSerif.ttf");
    const WIDTH: f32 = 400.0;
    const HEIGHT: f32 = 400.0;

    /// 組んだページ。
    fn glyph_page(vertical: bool) -> Page {
        let mut engine = crate::Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        engine.load_user_font_bytes(SERIF).unwrap();
        let book = crate::Book::from_html("<p>あいうえお</p><p>かきく</p>", "c").unwrap();
        let settings = crate::LayoutSettings {
            page_width: WIDTH,
            page_height: HEIGHT,
            margin: Some(20.0),
            font_size: 20.0,
            writing_mode: Some(if vertical {
                crate::WritingMode::Vertical
            } else {
                crate::WritingMode::Horizontal
            }),
            default_language: Some("ja".to_string()),
            ..crate::LayoutSettings::default()
        };
        let mut session = engine.session(book).unwrap();
        session.layout(&settings).unwrap().pages.swap_remove(0)
    }

    fn range(start: usize, end: usize) -> BookRange {
        BookRange::new(
            BookPosition::new(0, CharOffset::new(start)),
            BookPosition::new(0, CharOffset::new(end)),
        )
    }

    /// `page` の字を同じ位置に置いた、字の層のページ。字の層の行の枠は字の枠の囲みなので、
    /// `page` の行の枠も同じ囲みにする。
    fn layer_page(page: &mut Page, vertical: bool) -> Page {
        let ratio = |value: f32, size: f32| (f64::from(value / size) * UNIT).round() as u16;
        let (mut lines, mut runs, mut edges) = (Vec::new(), Vec::new(), Vec::new());
        assert!(
            page.lines.iter().all(|line| line.end > line.start),
            "{:?}",
            page.lines
        );
        for i in 0..page.lines.len() {
            let (first, last) = (page.lines[i].start, page.lines[i].end);
            let (start, end) = (first as usize, last as usize);
            let cells: Vec<Rect> = (start..end)
                .map(|at| page.rects_for_range(range(at, at + 1))[0])
                .collect();
            let around = cells[1..]
                .iter()
                .fold(cells[0], |a, &b| super::super::union_rect(a, b));
            (page.lines[i].rect, page.lines[i].text) = (around, around);
            let (along, across) = if vertical {
                (around.height, around.width)
            } else {
                (around.width, around.height)
            };
            for cell in &cells {
                let end = if vertical {
                    cell.y + cell.height - around.y
                } else {
                    cell.x + cell.width - around.x
                };
                edges.push(ratio(end, along));
            }
            lines.push(MapLine {
                start: first,
                chars: last - first,
            });
            let page_size = if vertical {
                (HEIGHT, WIDTH)
            } else {
                (WIDTH, HEIGHT)
            };
            runs.push(MapRun {
                first,
                chars: (end - start) as u16,
                direction: if vertical {
                    RunDirection::Down
                } else {
                    RunDirection::Right
                },
                flags: 0,
                x: ratio(around.x, WIDTH),
                y: ratio(around.y, HEIGHT),
                along: ratio(along, page_size.0),
                across: ratio(across, page_size.1),
            });
        }
        let map = PageTextMap {
            lines: lines.into(),
            runs: runs.into(),
            edges: edges.into(),
            edge_starts: Box::new([0]),
        };
        let mut layer = Page::new((WIDTH, HEIGHT));
        layer.vertical = vertical;
        layer.char_end = page.char_end;
        layer.add_text_layer(Arc::new(map), Rect::new(0.0, 0.0, WIDTH, HEIGHT), 0);
        layer
    }

    fn near(a: Rect, b: Rect) -> bool {
        (a.x - b.x).abs() < 0.1
            && (a.y - b.y).abs() < 0.1
            && (a.width - b.width).abs() < 0.1
            && (a.height - b.height).abs() < 0.1
    }

    #[test]
    fn a_layer_answers_like_glyphs_at_the_same_places() {
        for vertical in [false, true] {
            let mut glyphs = glyph_page(vertical);
            let layer = layer_page(&mut glyphs, vertical);
            assert!(layer.items.is_empty() && layer.has_text());
            assert_eq!(layer.lines.len(), glyphs.lines.len());
            let end = glyphs.char_end.get();
            // 字の枠の中の 4 か所と、行の始まりの手前と終わりの先。
            let mut points = Vec::new();
            // 段落の区切りには字が無い。
            for at in glyphs
                .lines
                .iter()
                .flat_map(|l| l.start as usize..l.end as usize)
            {
                let cell = glyphs.rects_for_range(range(at, at + 1))[0];
                for (u, v) in [(0.2, 0.3), (0.8, 0.3), (0.2, 0.7), (0.8, 0.7)] {
                    points.push((cell.x + cell.width * u, cell.y + cell.height * v));
                }
            }
            for line in &glyphs.lines {
                let around = line.rect;
                let (x, y) = (
                    around.x + around.width / 2.0,
                    around.y + around.height / 2.0,
                );
                if vertical {
                    points.push((x + 1.0, around.y - 7.0));
                    points.push((x + 1.0, around.y + around.height + 7.0));
                } else {
                    points.push((around.x - 7.0, y + 1.0));
                    points.push((around.x + around.width + 7.0, y + 1.0));
                }
            }
            for (x, y) in points {
                assert_eq!(
                    layer.position_at_point((x, y)),
                    glyphs.position_at_point((x, y)),
                    "{vertical} ({x}, {y})"
                );
                assert_eq!(
                    layer.char_at_point((x, y)),
                    glyphs.char_at_point((x, y)),
                    "{vertical} ({x}, {y})"
                );
            }
            for at in 0..=end {
                let position = BookPosition::new(0, CharOffset::new(at));
                let (a, b) = (layer.caret_rect(position), glyphs.caret_rect(position));
                assert!(
                    matches!((a, b), (Some(a), Some(b)) if near(a, b)),
                    "{vertical} {at}: {a:?} {b:?}"
                );
                for to in at + 1..=end {
                    let a = layer.rects_for_range(range(at, to));
                    let b = glyphs.rects_for_range(range(at, to));
                    assert!(
                        a.len() == b.len() && a.iter().zip(&b).all(|(&a, &b)| near(a, b)),
                        "{vertical} {at}..{to}: {a:?} {b:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn lines_of_a_layer_are_found() {
        for vertical in [false, true] {
            let mut glyphs = glyph_page(vertical);
            let layer = layer_page(&mut glyphs, vertical);
            for at in 0..=glyphs.char_end.get() {
                let position = BookPosition::new(0, CharOffset::new(at));
                assert_eq!(
                    layer.line_index_of(position),
                    glyphs.line_index_of(position),
                    "{vertical} {at}"
                );
            }
        }
    }

    /// ページを回すと、字の位置も一緒に回る。
    #[test]
    fn a_layer_turns_with_the_page() {
        let mut glyphs = glyph_page(false);
        let layer = layer_page(&mut glyphs, false);
        let end = glyphs.char_end.get();
        for turn in [PageTurn::Right, PageTurn::Left] {
            let mut turned = layer.clone();
            turned.turn_for_tests(turn).unwrap();
            let back = |rect| turn.rect(rect, WIDTH, HEIGHT);
            for at in 0..end {
                let expected: Vec<Rect> = layer
                    .rects_for_range(range(at, at + 1))
                    .into_iter()
                    .map(back)
                    .collect();
                let found = turned.rects_for_range(range(at, at + 1));
                assert_eq!(found.len(), expected.len(), "{turn:?} {at}");
                for (&a, &b) in found.iter().zip(&expected) {
                    assert!(near(a, b), "{turn:?} {at}: {a:?} {b:?}");
                    // 字の枠の中の点は、その字を指す。
                    let centre = (a.x + a.width / 2.0, a.y + a.height / 2.0);
                    let found = turned.char_at_point((centre.0, centre.1)).unwrap();
                    assert_eq!(found.range().start().get(), at, "{turn:?}");
                }
            }
        }
    }

    /// 幅の無い字は、点では指せない。
    #[test]
    fn a_character_without_width_is_not_pointed_at() {
        let map = PageTextMap {
            lines: vec![MapLine { start: 0, chars: 3 }].into(),
            runs: vec![MapRun {
                first: 0,
                chars: 3,
                direction: RunDirection::Right,
                flags: 0,
                x: 0,
                y: 0,
                along: (UNIT / 2.0) as u16,
                across: (UNIT / 10.0) as u16,
            }]
            .into(),
            // 2 字目の幅が 0。
            edges: vec![(UNIT / 2.0) as u16, (UNIT / 2.0) as u16, UNIT as u16].into(),
            edge_starts: Box::new([0]),
        };
        let mut page = Page::new((WIDTH, HEIGHT));
        page.char_end = CharOffset::new(3);
        page.add_text_layer(Arc::new(map), Rect::new(0.0, 0.0, WIDTH, HEIGHT), 0);
        for x in 0..220 {
            let hit = page.char_at_point((x as f32, 10.0));
            assert_ne!(hit.map(|r| r.range().start().get()), Some(1), "{x}");
        }
    }
}
