//! 木と組んだページを結ぶ口。ページの字は、行と一緒に 1 回だけなめる（`Page::walk_chars`）。

use super::{A11yDirection, A11yNode, A11yTree};
use crate::display::{Page, PlacedChars, Point, Rect};
use crate::location::{BookPosition, ChapterRange, CharOffset, TextRange};
use crate::FlowDirection;

/// Characters of one node that stand together on one line of a page and are
/// read in one direction, as [`A11yTree::line_runs_on`] gives them. The tree
/// and the page must be made from the same book and the same settings: with
/// another, the calls that take a [`Page`] answer without meaning.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct A11yLineRun {
    node: usize,
    line: usize,
    range: ChapterRange,
    rect: Rect,
    direction: A11yDirection,
}

impl A11yLineRun {
    /// The index of the node, for [`A11yTree::node`]. It is not the
    /// [`A11yNodeId`](crate::A11yNodeId) of the node.
    pub fn node(&self) -> usize {
        self.node
    }

    /// The index of the line in [`Page::lines`].
    pub fn line(&self) -> usize {
        self.line
    }

    /// The characters of the run.
    pub fn range(&self) -> ChapterRange {
        self.range
    }

    /// The rectangle around these characters where they are drawn, in the
    /// coordinates of the page. It is not the box of the line.
    pub fn rect(&self) -> Rect {
        self.rect
    }

    /// Which way the characters of the run are read where they are drawn: left
    /// to right or right to left in a row, and top to bottom or bottom to top
    /// in a column. Digits set side by side in a column have the direction of
    /// the column.
    pub fn direction(&self) -> A11yDirection {
        self.direction
    }
}

impl A11yTree {
    /// The leaves on `page`, in document order: those that
    /// [`A11yTree::nodes_in`] gives for the range of the page, and those that
    /// a line of the page shows from outside it (rows of a table that are
    /// shown at its start although they are written after it). An empty leaf
    /// at the end of the chapter is on the last page. On a spread composed from
    /// pages of different chapters, the leaves of the part of this chapter;
    /// nothing for a page without this chapter.
    ///
    /// A node whose characters run over a page break is on both pages.
    /// Pictures are not tied to the place on the page where they are shown
    /// yet: they are listed by their position in the text.
    pub fn nodes_on(&self, page: &Page) -> impl Iterator<Item = A11yNode<'_>> {
        let range = page
            .ranges()
            .into_iter()
            .filter(|r| r.chapter_index() == self.chapter_index)
            .map(|r| r.range())
            .reduce(|a, b| TextRange::new(a.start().min(b.start()), a.end().max(b.end())));
        let mut found = Vec::new();
        if let Some(range) = range {
            let in_range =
                |range: TextRange| self.nodes_in(ChapterRange::new(self.chapter_index, range));
            found.extend(in_range(range).map(|n| n.at));
            // 範囲の外の字を見せる行（表の後ろに書いた見出しの行）の葉。
            for line in page.lines() {
                let shown = line.range();
                let text = shown.range();
                if shown.chapter_index() == self.chapter_index
                    && !text.is_empty()
                    && (text.start() < range.start() || text.end() > range.end())
                {
                    found.extend(in_range(text).map(|n| n.at));
                }
            }
            // 章の終わりの位置にある空の葉は、章の終わりまでのページに入れる。
            let chars = self.offsets.len() - 1;
            if range.end().get() == chars {
                let first = self
                    .nodes
                    .partition_point(|n| (n.start_char as usize) < chars);
                found.extend(
                    (first..self.nodes.len())
                        .filter(|&at| self.nodes[at].end as usize == at + 1)
                        .map(|at| at as u32),
                );
            }
            found.sort_unstable();
            found.dedup();
        }
        found.into_iter().map(move |at| A11yNode { tree: self, at })
    }

    /// Where the characters of the text nodes are shown on `page`. `out` is
    /// cleared first, so it can be used again.
    ///
    /// A run is a stretch of the characters of one node, next to each other in
    /// the text, that stand together on one line and are read in one
    /// direction. A node can have more than one run on a line: where letters of
    /// both directions are mixed, and where its characters stand more than one
    /// character apart, as with a wide `letter-spacing`. The runs are ordered
    /// by node, then line, then first character, and no character is in two of
    /// them.
    ///
    /// Runs are of characters only: pictures and separators have none, and a
    /// hyphen added at the end of a line does not widen the rectangle of a
    /// run. Text
    /// that is not drawn (hidden with `visibility: hidden`) has no run, and so
    /// have characters that are drawn but are in no node, as those hidden with
    /// `aria-hidden`. Ruby readings are not part of a run; a run of a ruby node
    /// covers its base. Nothing for a page without this chapter.
    ///
    /// For the rectangles of every node of a page, add the runs up to the
    /// parents of their nodes: that reads the page once, where
    /// [`A11yTree::bounds_of`] reads it once for each node asked for.
    pub fn line_runs_on(&self, page: &Page, out: &mut Vec<A11yLineRun>) {
        out.clear();
        // 直前の字形の節と、そのマス。
        let mut node: Option<(TextRange, usize)> = None;
        let mut tail = Rect::new(0.0, 0.0, 0.0, 0.0);
        // 最後の続きが 1 つの字だけか（向きがまだ並びから決まらない）と、その強い字の向き。
        let (mut single, mut class) = (true, None);
        self.each_placed(page, |placed| {
            let at = placed.chars.start();
            let held = node.filter(|(range, _)| range.start() <= at && at < range.end());
            let Some((range, index)) = held.or_else(|| self.leaf_at(at)) else {
                return;
            };
            node = Some((range, index));
            let Some(chars) = within(placed.chars, range) else {
                return;
            };
            if let Some(run) = out.last_mut() {
                let so_far = run.range.range();
                if run.node == index && run.line == placed.line {
                    // マスが続くのが、行の向きか、その逆か。
                    let toward = [placed.direction, reversed(placed.direction)]
                        .into_iter()
                        .find(|&way| follows(tail, placed.cell, way, placed.size));
                    let joined = if placed.attached
                        || (chars.start() < so_far.end() && so_far.start() < chars.end())
                    {
                        toward.is_some() || placed.attached
                    } else {
                        // 番号の増える字はマスの続く向きに、減る字はその逆に読む。
                        let read = toward.and_then(|way| {
                            if chars.start() == so_far.end() {
                                Some(way)
                            } else if chars.end() == so_far.start() {
                                Some(reversed(way))
                            } else {
                                None
                            }
                        });
                        let strong = class.zip(placed.rtl).is_none_or(|(a, b)| a == b);
                        match read.map(direction_of) {
                            Some(read) if strong && (single || read == run.direction) => {
                                run.direction = read;
                                single = false;
                                true
                            }
                            _ => false,
                        }
                    };
                    if joined {
                        let all = TextRange::new(
                            so_far.start().min(chars.start()),
                            so_far.end().max(chars.end()),
                        );
                        run.range = ChapterRange::new(self.chapter_index, all);
                        run.rect = around(run.rect, placed.drawn);
                        class = class.or(placed.rtl);
                        tail = match placed.attached {
                            true => around(tail, placed.cell),
                            false => placed.cell,
                        };
                        return;
                    }
                }
            }
            // 字の無い字形（行末のハイフン）だけの続きは作らない。
            if chars.is_empty() {
                return;
            }
            tail = placed.cell;
            (single, class) = (true, placed.rtl);
            let in_row = matches!(
                placed.direction,
                FlowDirection::LeftToRight | FlowDirection::RightToLeft
            );
            // 横の行の向きは左から右の本文の向き（回したページだけ逆）という前提。行の向きが
            // 段落の向きを表すようになったら、ここを字の向きそのものにする。
            let against = placed.rtl == Some(true) && in_row;
            out.push(A11yLineRun {
                node: index,
                line: placed.line,
                range: ChapterRange::new(self.chapter_index, chars),
                rect: placed.drawn,
                direction: direction_of(match against {
                    true => reversed(placed.direction),
                    false => placed.direction,
                }),
            });
        });
        out.sort_unstable_by_key(|run| (run.node, run.line, run.range.range().start()));
    }

    /// The rectangles around the characters of the node at `node` on `page`,
    /// one for each line that shows them, in the order of [`Page::lines`]. A
    /// node with children covers theirs. `out` is cleared first. Nothing for a
    /// number that is not one of the nodes, and for a node without characters:
    /// pictures and separators are not tied to their place on the page yet.
    /// Ruby readings are not covered. A node with children also covers the
    /// characters between them that are in no node.
    pub fn bounds_of(&self, page: &Page, node: usize, out: &mut Vec<Rect>) {
        out.clear();
        let Some(node) = self.node(node) else {
            return;
        };
        let range = node.range().range();
        if range.is_empty() {
            return;
        }
        let (mut last, mut in_order) = (None, true);
        self.each_placed(page, |placed| {
            if within(placed.chars, range).is_none() {
                return;
            }
            match out.last_mut() {
                Some(rect) if last == Some(placed.line) => *rect = around(*rect, placed.drawn),
                _ => {
                    in_order &= last.is_none_or(|line| line < placed.line);
                    last = Some(placed.line);
                    out.push(placed.drawn);
                }
            }
        });
        if in_order {
            return;
        }
        // 字形が行の順に並ばないページだけ、行の番号を控えてまとめ直す。
        let mut found: Vec<(usize, Rect)> = Vec::new();
        self.each_placed(page, |placed| {
            if within(placed.chars, range).is_some() {
                found.push((placed.line, placed.drawn));
            }
        });
        found.sort_by_key(|&(line, _)| line);
        out.clear();
        let mut last = None;
        for (line, drawn) in found {
            match out.last_mut() {
                Some(rect) if last == Some(line) => *rect = around(*rect, drawn),
                _ => out.push(drawn),
            }
            last = Some(line);
        }
    }

    /// The node of the character drawn under the point, as
    /// [`Page::char_at_point`] finds it: the deepest node holding it. A point on
    /// the reading of a ruby gives the node of its base. `None` where there is no
    /// character, and on a page of another chapter. On a character that is in
    /// no node, the node around it.
    pub fn node_at_point(&self, page: &Page, point: impl Into<Point>) -> Option<A11yNode<'_>> {
        let point = point.into();
        let at = page.char_at_point(point)?;
        if at.chapter_index() != self.chapter_index {
            return None;
        }
        self.node_at(BookPosition::new(self.chapter_index, at.range().start()))
    }

    /// `offset` の字を持つ葉の範囲と番号。葉の無い字（木から外した字）は `None`。
    fn leaf_at(&self, offset: CharOffset) -> Option<(TextRange, usize)> {
        let node = self.node_at(BookPosition::new(self.chapter_index, offset))?;
        if node.children().next().is_some() {
            return None;
        }
        let range = node.range().range();
        (range.start() <= offset && offset < range.end()).then(|| (range, node.index()))
    }

    /// この章の字を描く字形を、節の境目にかかる合字は字ごとに分けて渡す。
    fn each_placed(&self, page: &Page, mut each: impl FnMut(&PlacedChars<'_>)) {
        page.walk_chars(self.chapter_index, |placed| {
            let chars = placed.chars;
            // 分けるのは、頭の字の葉と最後の字の葉が違う時だけ。どちらにも葉が無ければ、分けた
            // 部分は全部捨てる。
            let crosses = chars.len() > 1 && {
                let leaf = |at| self.leaf_at(at).map(|(_, index)| index);
                leaf(chars.start()) != leaf(CharOffset::new(chars.end().get() - 1))
            };
            match crosses.then(|| page.split_chars(&placed)).flatten() {
                Some(parts) => parts.iter().for_each(&mut each),
                None => each(&placed),
            }
        });
    }
}

/// 字形の字のうち、範囲 `range` に入る分。字の無い字形は、範囲の中ほどにある時だけ。
fn within(chars: TextRange, range: TextRange) -> Option<TextRange> {
    let start = chars.start().max(range.start());
    let end = chars.end().min(range.end());
    let inside = match chars.is_empty() {
        true => range.start() < chars.start() && chars.start() < range.end(),
        false => start < end,
    };
    inside.then(|| TextRange::new(start, end))
}

fn reversed(direction: FlowDirection) -> FlowDirection {
    match direction {
        FlowDirection::LeftToRight => FlowDirection::RightToLeft,
        FlowDirection::RightToLeft => FlowDirection::LeftToRight,
        FlowDirection::TopToBottom => FlowDirection::BottomToTop,
        FlowDirection::BottomToTop => FlowDirection::TopToBottom,
    }
}

fn direction_of(direction: FlowDirection) -> A11yDirection {
    match direction {
        FlowDirection::LeftToRight => A11yDirection::LeftToRight,
        FlowDirection::RightToLeft => A11yDirection::RightToLeft,
        FlowDirection::TopToBottom => A11yDirection::TopToBottom,
        FlowDirection::BottomToTop => A11yDirection::BottomToTop,
    }
}

/// 2 つの矩形を囲む矩形。
fn around(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    let right = (a.x + a.width).max(b.x + b.width);
    let bottom = (a.y + a.height).max(b.y + b.height);
    Rect::new(x, y, right - x, bottom - y)
}

/// マス `next` が、`direction` に読む行で `tail` の続きに立つか。離れていれば（間が 1 字より
/// 広い、戻る、行の幅の方向にずれる）続きにしない。
fn follows(tail: Rect, next: Rect, direction: FlowDirection, size: f32) -> bool {
    // 読む向きに沿った始まりと長さ、横切る向きの始まりと長さ。
    let along = |r: Rect| match direction {
        FlowDirection::LeftToRight => (r.x, r.width, r.y, r.height),
        FlowDirection::RightToLeft => (-(r.x + r.width), r.width, r.y, r.height),
        FlowDirection::TopToBottom => (r.y, r.height, r.x, r.width),
        FlowDirection::BottomToTop => (-(r.y + r.height), r.height, r.x, r.width),
    };
    let (start, length, side, across) = along(tail);
    let (next_start, _, next_side, next_across) = along(next);
    let slack = size * 0.25;
    next_start >= start - slack
        && next_start - (start + length) <= size
        && next_side <= side + across + slack
        && side <= next_side + next_across + slack
}

#[cfg(test)]
mod tests {
    use super::super::A11yRole;
    use super::*;
    use crate::book::{Book, ChapterPart};
    use crate::text_map::{MapLine, MapRun, PageTextMap, RunDirection, UNIT};
    use crate::{Engine, LayoutSettings, ScrollMode};

    fn laid(vertical: bool, body: &str, settings: &LayoutSettings) -> (A11yTree, Vec<Page>) {
        let mut book = Book::default();
        book.metadata.language = Some("ja".to_string());
        book.chapters.push(ChapterPart {
            xhtml: format!("<html><body>{body}</body></html>").into(),
            href: "c.xhtml".to_string(),
            linear: true,
            ..ChapterPart::default()
        });
        book.vertical = vertical;
        let tree = super::super::accessibility_tree(&book, 0).expect("chapter 0");
        let mut engine = Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        engine
            .load_user_font_bytes(include_bytes!("../../../tests/fonts/HayateTestSerif.ttf"))
            .expect("font");
        let mut session = engine.session(book).expect("session");
        let pages = session.layout(settings).expect("layout").pages;
        (tree, pages)
    }

    /// 2 章の本の、章 0 の木。ページは `chapter` を帯にした物。
    fn band_of(chapter: usize, body: &str) -> (A11yTree, Vec<Page>) {
        let mut book = Book::default();
        for href in ["a.xhtml", "b.xhtml"] {
            book.chapters.push(ChapterPart {
                xhtml: format!("<html><body>{body}</body></html>").into(),
                href: href.to_string(),
                linear: true,
                ..ChapterPart::default()
            });
        }
        let tree = super::super::accessibility_tree(&book, 0).expect("chapter 0");
        let mut engine = Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        engine
            .load_user_font_bytes(include_bytes!("../../../tests/fonts/HayateTestSerif.ttf"))
            .expect("font");
        let mut session = engine.session(book).expect("session");
        let page = session
            .layout_chapter_scroll(chapter, &small(), ScrollMode::Flow)
            .expect("layout")
            .page;
        let pages = vec![Page::clone(&page)];
        (tree, pages)
    }

    fn small() -> LayoutSettings {
        LayoutSettings {
            page_width: 240.0,
            page_height: 240.0,
            ..LayoutSettings::default()
        }
    }

    const LONG: &str =
        "<p>あいうえおかきくけこさしすせそたちつてと<em>なにぬねの</em>はひふへほ</p>";

    #[test]
    fn line_runs_cover_each_text_node_once_on_each_line() {
        let body = LONG.repeat(6);
        for vertical in [false, true] {
            let (tree, pages) = laid(vertical, &body, &small());
            assert!(pages.len() > 1, "{vertical}");
            let mut runs = Vec::new();
            let mut covered = 0;
            for page in &pages {
                tree.line_runs_on(page, &mut runs);
                for run in &runs {
                    let node = tree.node(run.node()).expect("node");
                    let line = &page.lines()[run.line()];
                    assert_eq!(
                        within(run.range().range(), node.range().range()),
                        Some(run.range().range())
                    );
                    assert_eq!(
                        within(run.range().range(), line.range().range()),
                        Some(run.range().range())
                    );
                    assert_eq!(
                        run.direction() == A11yDirection::TopToBottom,
                        vertical,
                        "{run:?}"
                    );
                    covered += run.range().range().len();
                }
                assert!(runs
                    .windows(2)
                    .all(|w| (w[0].node, w[0].line) < (w[1].node, w[1].line)));
            }
            assert_eq!(covered, 6 * 30, "{vertical}");
        }
    }

    #[test]
    fn a_point_in_a_run_is_the_node_of_the_run() {
        let (tree, pages) = laid(false, &LONG.repeat(3), &small());
        let mut runs = Vec::new();
        tree.line_runs_on(&pages[0], &mut runs);
        assert!(!runs.is_empty());
        for run in &runs {
            let rect = run.rect();
            let found = tree
                .node_at_point(&pages[0], (rect.x + 1.0, rect.y + rect.height / 2.0))
                .expect("a node");
            assert_eq!(found.index(), run.node());
        }
        assert!(tree.node_at_point(&pages[0], (-5.0, -5.0)).is_none());
    }

    #[test]
    fn bounds_of_a_paragraph_are_one_rect_for_each_of_its_lines() {
        let (tree, pages) = laid(
            false,
            "<p>あいうえおかきくけこさしすせそたちつてと</p>",
            &small(),
        );
        let paragraph = tree
            .nodes()
            .find(|n| n.role() == A11yRole::Paragraph)
            .expect("p");
        let mut rects = Vec::new();
        tree.bounds_of(&pages[0], paragraph.index(), &mut rects);
        assert_eq!(rects.len(), pages[0].lines().len());
        assert!(rects.len() > 1);
        tree.bounds_of(&pages[0], usize::MAX, &mut rects);
        assert!(rects.is_empty());
    }

    #[test]
    fn every_leaf_is_on_some_page_and_a_trailing_empty_one_on_the_last() {
        let body = format!("{}<hr/>", LONG.repeat(5));
        let (tree, pages) = laid(false, &body, &small());
        let leaves: Vec<usize> = tree
            .nodes()
            .filter(|n| n.children().next().is_none() && n.index() != 0)
            .map(|n| n.index())
            .collect();
        let on: Vec<Vec<usize>> = pages
            .iter()
            .map(|page| tree.nodes_on(page).map(|n| n.index()).collect())
            .collect();
        for leaf in &leaves {
            assert!(on.iter().any(|page| page.contains(leaf)), "{leaf}");
        }
        let separator = tree
            .nodes()
            .find(|n| n.role() == A11yRole::Separator)
            .expect("hr")
            .index();
        assert!(on.last().expect("a page").contains(&separator));
    }

    #[test]
    fn text_that_is_not_drawn_has_no_run() {
        let body = r#"<p>あい</p><p><span style="visibility:hidden">うえ</span></p>"#;
        let (tree, pages) = laid(false, body, &small());
        let mut runs = Vec::new();
        tree.line_runs_on(&pages[0], &mut runs);
        let shown: Vec<(&str, A11yDirection)> = runs
            .iter()
            .map(|run| {
                let node = tree.node(run.node()).expect("node");
                (node.text(), run.direction())
            })
            .collect();
        assert_eq!(shown, [("あい", A11yDirection::LeftToRight)]);
    }

    #[test]
    fn a_point_on_a_ruby_reading_is_the_ruby_node() {
        let (tree, pages) = laid(false, "<p><ruby>漢<rt>かん</rt></ruby></p>", &small());
        let mut runs = Vec::new();
        tree.line_runs_on(&pages[0], &mut runs);
        let base = runs[0].rect();
        let reading = pages[0]
            .items()
            .filter_map(|item| match item {
                crate::Item::Glyphs(run) => Some(run),
                _ => None,
            })
            .flat_map(|run| run.glyphs())
            .map(|glyph| glyph.cell())
            .find(|cell| cell.y + cell.height <= base.y + 0.5)
            .expect("a reading above its base");
        let found = tree
            .node_at_point(
                &pages[0],
                (
                    reading.x + reading.width / 2.0,
                    reading.y + reading.height / 2.0,
                ),
            )
            .expect("a node");
        assert_eq!(found.role(), A11yRole::Ruby);
    }

    /// 1 字ごとに節が分かれる段落。
    fn a_node_for_each_character() -> String {
        format!("<p>{}</p>", "<em>あ</em>い".repeat(60))
    }

    #[test]
    fn the_cost_grows_with_the_glyphs_of_the_page() {
        let settings = LayoutSettings {
            page_width: 1000.0,
            page_height: 1000.0,
            ..LayoutSettings::default()
        };
        let (tree, pages) = laid(false, &a_node_for_each_character(), &settings);
        assert_eq!(pages.len(), 1);
        let glyphs = 120;
        let visits = |work: &mut dyn FnMut()| {
            crate::display::GLYPH_VISITS.with(|v| v.set(0));
            work();
            crate::display::GLYPH_VISITS.with(|v| v.get())
        };
        let mut runs = Vec::new();
        let seen = visits(&mut || tree.line_runs_on(&pages[0], &mut runs));
        assert_eq!(runs.len(), glyphs);
        assert!(seen <= glyphs, "{seen}");
        let mut rects = Vec::new();
        let paragraph = tree
            .nodes()
            .find(|n| n.role() == A11yRole::Paragraph)
            .expect("p");
        let seen = visits(&mut || tree.bounds_of(&pages[0], paragraph.index(), &mut rects));
        assert_eq!(rects.len(), pages[0].lines().len());
        assert!(seen <= glyphs, "{seen}");
    }

    #[test]
    fn characters_that_stand_apart_do_not_follow() {
        use FlowDirection::{BottomToTop, LeftToRight, RightToLeft, TopToBottom};
        let cell = |x: f32, y: f32| Rect::new(x, y, 16.0, 16.0);
        let at = cell(100.0, 100.0);
        for (direction, dx, dy) in [
            (LeftToRight, 1.0, 0.0),
            (RightToLeft, -1.0, 0.0),
            (TopToBottom, 0.0, 1.0),
            (BottomToTop, 0.0, -1.0),
        ] {
            let ahead = |by: f32| cell(100.0 + dx * by, 100.0 + dy * by);
            assert!(follows(at, ahead(16.0), direction, 16.0), "{direction:?}");
            // 両端そろえの空きと、重ねた字。
            assert!(follows(at, ahead(30.0), direction, 16.0), "{direction:?}");
            assert!(follows(at, ahead(0.0), direction, 16.0), "{direction:?}");
            // 間が 1 字より広い、戻る、行の幅の方向にずれる。
            assert!(!follows(at, ahead(48.0), direction, 16.0), "{direction:?}");
            assert!(!follows(at, ahead(-16.0), direction, 16.0), "{direction:?}");
            let aside = cell(100.0 + dx * 16.0 + dy * 40.0, 100.0 + dy * 16.0 + dx * 40.0);
            assert!(!follows(at, aside, direction, 16.0), "{direction:?}");
        }
    }

    #[test]
    fn a_ligature_over_two_nodes_gives_a_run_to_each() {
        // 要素の境目では字の組みが切れるので、ページは区切りの無い本から組み、木は同じ字を
        // 2 つの節に分ける本から作る。
        let split = Book::from_html("<p>f<abbr>i</abbr></p>", "t").expect("book");
        let tree = super::super::accessibility_tree(&split, 0).expect("chapter 0");
        let book = Book::from_html("<p>fi</p>", "t").expect("book");
        let mut engine = Engine::builder().system_fonts(false).build();
        let font = engine
            .load_user_font_bytes(include_bytes!(
                "../../../tests/fonts/HayateTestLigatures.ttf"
            ))
            .expect("font");
        let settings = LayoutSettings {
            font_family: font.families[0].clone(),
            ..LayoutSettings::default()
        };
        let mut session = engine.session(book).expect("session");
        let page = session.layout(&settings).expect("layout").pages.remove(0);
        crate::display::GLYPH_VISITS.with(|v| v.set(0));
        let mut runs = Vec::new();
        tree.line_runs_on(&page, &mut runs);
        // 1 つの字形が 2 つの節の字を描いている。
        assert_eq!(crate::display::GLYPH_VISITS.with(|v| v.get()), 1);
        let spans: Vec<(usize, usize)> = runs
            .iter()
            .map(|run| {
                let range = run.range().range();
                (range.start().get(), range.end().get())
            })
            .collect();
        assert_eq!(spans, [(0, 1), (1, 2)]);
        assert!(runs[0].node() != runs[1].node());
        assert!(runs[0].rect().x + runs[0].rect().width <= runs[1].rect().x + 0.01);
    }

    #[test]
    fn the_runs_of_a_turned_page_go_the_way_of_its_lines() {
        use crate::PageTurn;
        use A11yDirection::{BottomToTop, LeftToRight, RightToLeft, TopToBottom};
        for (vertical, turn, expected) in [
            (false, PageTurn::Left, BottomToTop),
            (false, PageTurn::Right, TopToBottom),
            (true, PageTurn::Right, RightToLeft),
            (true, PageTurn::Left, LeftToRight),
        ] {
            let (tree, mut pages) = laid(vertical, "<p>あいうえお</p>", &small());
            pages[0].turn_for_tests(turn).expect("turned");
            let mut runs = Vec::new();
            tree.line_runs_on(&pages[0], &mut runs);
            assert_eq!(runs.len(), 1, "{vertical} {turn:?} {runs:?}");
            assert_eq!(runs[0].direction(), expected, "{vertical} {turn:?}");
        }
    }

    #[test]
    fn rows_shown_outside_the_range_of_the_page_are_on_the_page() {
        let rows = "<tr><td>かきくけこ</td></tr>".repeat(40);
        let body =
            format!("<table><tbody>{rows}</tbody><thead><tr><th>みだし</th></tr></thead></table>");
        let (tree, pages) = laid(false, &body, &small());
        assert!(pages.len() > 2);
        let head = tree
            .nodes()
            .filter(|n| n.role() == A11yRole::Text)
            .last()
            .expect("the head");
        // 見出しは後ろに書いたので、1 ページ目の範囲の外。
        assert!(head.range().range().start() >= pages[0].range().range().end());
        let mut runs = Vec::new();
        tree.line_runs_on(&pages[0], &mut runs);
        assert!(runs.iter().any(|run| run.node() == head.index()));
        for page in &pages {
            let on: Vec<usize> = tree.nodes_on(page).map(|n| n.index()).collect();
            assert!(on.windows(2).all(|w| w[0] < w[1]), "{on:?}");
            tree.line_runs_on(page, &mut runs);
            for run in &runs {
                assert!(on.contains(&run.node()), "{} {on:?}", run.node());
            }
        }
    }

    #[test]
    fn a_spread_of_two_chapters_answers_for_the_chapter_of_the_tree() {
        let (tree, pages) = laid(false, "<p>あいうえお</p>", &small());
        let (_, mut other) = band_of(1, "<p>かきく</p>");
        let mut spread = Page::new((480.0, 240.0));
        spread.append_spread_page(pages[0].clone());
        spread.append_spread_page(other.remove(0));
        let on: Vec<usize> = tree.nodes_on(&spread).map(|n| n.index()).collect();
        assert_eq!(
            on,
            tree.nodes_on(&pages[0])
                .map(|n| n.index())
                .collect::<Vec<_>>()
        );
        assert!(!on.is_empty());
        let (mut runs, mut alone) = (Vec::new(), Vec::new());
        tree.line_runs_on(&spread, &mut runs);
        tree.line_runs_on(&pages[0], &mut alone);
        assert_eq!(runs.len(), alone.len());
    }

    #[test]
    fn a_band_page_has_the_whole_chapter() {
        let body = LONG.repeat(6);
        let (tree, pages) = band_of(0, &body);
        assert_eq!(pages.len(), 1);
        let leaves = tree.nodes_on(&pages[0]).count();
        assert_eq!(leaves, tree.nodes_in(pages[0].range()).count());
        let mut runs = Vec::new();
        tree.line_runs_on(&pages[0], &mut runs);
        let covered: usize = runs.iter().map(|run| run.range().range().len()).sum();
        let written: usize = tree
            .nodes()
            .filter(|n| matches!(n.role(), A11yRole::Text))
            .map(|n| n.range().range().len())
            .sum();
        assert_eq!(covered, written);
    }

    #[test]
    fn a_page_of_another_chapter_has_nothing() {
        let (tree, pages) = band_of(1, LONG);
        let page = &pages[0];
        assert_eq!(tree.nodes_on(page).count(), 0);
        let mut runs = Vec::new();
        tree.line_runs_on(page, &mut runs);
        assert!(runs.is_empty());
        let mut rects = Vec::new();
        tree.bounds_of(page, 0, &mut rects);
        assert!(rects.is_empty());
        let first = TextRange::new(CharOffset::new(0), CharOffset::new(1));
        let drawn = page.rects_for_range(ChapterRange::new(1, first))[0];
        let (x, y) = (drawn.x + drawn.width / 2.0, drawn.y + drawn.height / 2.0);
        assert!(page.char_at_point((x, y)).is_some());
        assert!(tree.node_at_point(page, (x, y)).is_none());
    }

    #[test]
    fn a_picture_page_with_a_text_layer_gives_runs() {
        let (tree, _) = laid(false, "<p>あいうえお</p>", &small());
        let share = |value: f64| (value * UNIT) as u16;
        let map = PageTextMap {
            lines: vec![MapLine { start: 0, chars: 5 }].into(),
            runs: vec![MapRun {
                first: 0,
                chars: 5,
                direction: RunDirection::Right,
                flags: 0,
                x: 0,
                y: share(0.1),
                along: share(0.5),
                across: share(0.1),
            }]
            .into(),
            edges: [0.2, 0.4, 0.6, 0.8].map(share).to_vec().into(),
            edge_starts: Box::new([0]),
        };
        let mut page = Page::new((200.0, 200.0));
        page.add_text_layer(
            std::sync::Arc::new(map),
            Rect::new(0.0, 0.0, 200.0, 200.0),
            0,
        );
        let mut runs = Vec::new();
        tree.line_runs_on(&page, &mut runs);
        assert_eq!(runs.len(), 1, "{runs:?}");
        assert_eq!(runs[0].range().range().len(), 5);
        assert_eq!(runs[0].direction(), A11yDirection::LeftToRight);
        let paragraph = tree
            .nodes()
            .find(|n| n.role() == A11yRole::Paragraph)
            .expect("p");
        let mut rects = Vec::new();
        tree.bounds_of(&page, paragraph.index(), &mut rects);
        assert_eq!(rects.len(), 1);
        assert_eq!(rects[0], runs[0].rect());
    }

    /// 続きの約束。範囲は重ならず、続きの字は描いた字のうち葉のある字の全部で、字の矩形は
    /// 続きの矩形の中にあり、節は葉で `nodes_on` にある。
    fn assert_runs(tree: &A11yTree, pages: &[Page], label: &str) {
        let one = |from: usize, to: usize| {
            ChapterRange::new(
                0,
                TextRange::new(CharOffset::new(from), CharOffset::new(to)),
            )
        };
        let leaf = |at: usize| {
            tree.node_at(BookPosition::new(0, CharOffset::new(at)))
                .is_some_and(|node| {
                    let range = node.range().range();
                    node.children().next().is_none()
                        && range.start().get() <= at
                        && at < range.end().get()
                })
        };
        let mut runs = Vec::new();
        for page in pages {
            tree.line_runs_on(page, &mut runs);
            let on: Vec<usize> = tree.nodes_on(page).map(|n| n.index()).collect();
            let mut covered = vec![0; tree.offsets.len() - 1];
            for run in &runs {
                let node = tree.node(run.node()).expect("node");
                assert!(node.children().next().is_none(), "{label}: {runs:?}");
                assert!(on.contains(&run.node()), "{label}: {runs:?} {on:?}");
                let range = run.range().range();
                covered[range.start().get()..range.end().get()]
                    .iter_mut()
                    .for_each(|count| *count += 1);
                let (rect, inner) = (run.rect(), page.rects_for_range(run.range()));
                for r in inner {
                    assert!(
                        r.x >= rect.x - 0.5
                            && r.y >= rect.y - 0.5
                            && r.x + r.width <= rect.x + rect.width + 0.5
                            && r.y + r.height <= rect.y + rect.height + 0.5,
                        "{label}: {run:?} {r:?}"
                    );
                }
                // 横の行の 2 字より長い続きの向きは、最初の字と最後の字を描いた位置と合う。
                if range.len() > 1 {
                    let x = |at: usize| page.rects_for_range(one(at, at + 1)).first().map(|r| r.x);
                    let ends = x(range.start().get()).zip(x(range.end().get() - 1));
                    match (run.direction(), ends) {
                        (A11yDirection::LeftToRight, Some((first, last))) => {
                            assert!(first <= last, "{label}: {run:?}");
                        }
                        (A11yDirection::RightToLeft, Some((first, last))) => {
                            assert!(first >= last, "{label}: {run:?}");
                        }
                        _ => {}
                    }
                }
            }
            let drawn: Vec<usize> = (0..covered.len())
                .map(|at| {
                    usize::from(leaf(at) && !page.rects_for_range(one(at, at + 1)).is_empty())
                })
                .collect();
            assert_eq!(covered, drawn, "{label}: {runs:?}");
        }
    }

    #[test]
    fn the_runs_keep_their_promise_in_every_kind_of_line() {
        let wide = LayoutSettings {
            page_width: 800.0,
            page_height: 400.0,
            ..LayoutSettings::default()
        };
        for (label, vertical, body) in [
            ("横", false, LONG.to_string()),
            ("縦", true, LONG.to_string()),
            (
                "混じる",
                false,
                "<p>abc \u{5d0}\u{5d1}\u{5d2} def</p>".to_string(),
            ),
            (
                "右から左",
                false,
                "<p dir=\"rtl\">\u{5d0}\u{5d1}\u{5d2} \u{5d3}\u{5d4}\u{5d5}</p>".to_string(),
            ),
            (
                "右から左の中の数字",
                false,
                "<p>\u{5d0}\u{5d1}\u{5d2} 12 \u{5d3}\u{5d4}\u{5d5}</p>".to_string(),
            ),
            (
                "語の途中の要素",
                false,
                "<p>abc \u{5d0}<em>\u{5d1}</em>\u{5d2} def</p>".to_string(),
            ),
            (
                "右から左の間の要素",
                false,
                "<p>abc \u{5d0}\u{5d1}<em>\u{5d2}\u{5d3}</em>\u{5d4}\u{5d5} def</p>".to_string(),
            ),
            (
                "木に無い字",
                false,
                "<p>あい<span aria-hidden=\"true\">★</span>うえ<em>お</em></p>".to_string(),
            ),
            (
                "木に無い字が頭",
                false,
                "<p><span aria-hidden=\"true\">★</span>あい</p>".to_string(),
            ),
            (
                "割注",
                false,
                "<p>あい<span class=\"warichu\">かきくけこさしすせそ</span>うえ</p>".to_string(),
            ),
            (
                "縦中横",
                true,
                "<p>あい<span style=\"text-combine-upright: all\">12</span>うえ</p>".to_string(),
            ),
            (
                "ルビ",
                false,
                "<p>あい<ruby>漢字漢字<rt>ながいながいながいよみがな</rt></ruby>うえ</p>"
                    .to_string(),
            ),
            (
                "表",
                false,
                "<table><tr><th>みだし</th><td>なかみ</td></tr></table>".to_string(),
            ),
        ] {
            for settings in [&small(), &wide] {
                let (tree, pages) = laid(vertical, &body, settings);
                assert_runs(&tree, &pages, label);
            }
        }
    }

    #[test]
    fn a_right_to_left_word_drawn_from_the_right_is_one_run() {
        let (tree, pages) = laid(false, "<p>abc \u{5d0}\u{5d1}\u{5d2} def</p>", &small());
        let mut runs = Vec::new();
        tree.line_runs_on(&pages[0], &mut runs);
        let read: Vec<(usize, usize, A11yDirection)> = runs
            .iter()
            .map(|run| {
                let range = run.range().range();
                (range.start().get(), range.end().get(), run.direction())
            })
            .collect();
        use A11yDirection::{LeftToRight, RightToLeft};
        // 右から左の語の後ろの空白には字形が無い。
        assert_eq!(
            read,
            [
                (0, 4, LeftToRight),
                (4, 7, RightToLeft),
                (8, 11, LeftToRight)
            ]
        );
    }

    #[test]
    fn every_base_character_of_a_ruby_with_an_element_inside_has_a_run() {
        let (tree, pages) = laid(
            false,
            "<p><ruby>\u{6f22}<em>\u{5b57}</em>\u{6f22}<rt>かんじかん</rt></ruby></p>",
            &small(),
        );
        assert_runs(&tree, &pages, "ルビの中の要素");
        let mut runs = Vec::new();
        tree.line_runs_on(&pages[0], &mut runs);
        let covered: usize = runs.iter().map(|run| run.range().range().len()).sum();
        assert_eq!(covered, 3, "{runs:?}");
    }

    #[test]
    fn ligatures_outside_the_tree_do_not_cost_a_pass_over_the_page_each() {
        // 木から外した字の中の、右から左の合字を並べる。
        let hidden = "\u{644}\u{64e}\u{627} ".repeat(100);
        let book = Book::from_html(
            &format!("<p><span aria-hidden=\"true\">{hidden}</span>a</p>"),
            "t",
        )
        .expect("book");
        let tree = super::super::accessibility_tree(&book, 0).expect("chapter 0");
        let mut engine = Engine::builder().system_fonts(false).build();
        let font = engine
            .load_user_font_bytes(include_bytes!(
                "../../../tests/fonts/HayateTestLigatures.ttf"
            ))
            .expect("font");
        let settings = LayoutSettings {
            font_family: font.families[0].clone(),
            page_width: 2000.0,
            page_height: 2000.0,
            ..LayoutSettings::default()
        };
        let mut session = engine.session(book).expect("session");
        let mut pages = session.layout(&settings).expect("layout").pages;
        assert_eq!(pages.len(), 1);
        let page = pages.remove(0);
        crate::display::GLYPH_VISITS.with(|v| v.set(0));
        let mut runs = Vec::new();
        tree.line_runs_on(&page, &mut runs);
        let seen = crate::display::GLYPH_VISITS.with(|v| v.get());
        assert!(seen <= 500, "{seen}");
        crate::display::GLYPH_VISITS.with(|v| v.set(0));
        let mut rects = Vec::new();
        tree.bounds_of(&page, 0, &mut rects);
        let seen = crate::display::GLYPH_VISITS.with(|v| v.get());
        assert!(seen <= 1000, "{seen}");
    }

    #[test]
    fn a_short_right_to_left_paragraph_is_one_run_where_it_is_drawn() {
        // 今の描画はこの段落を並べ替えず、本文の順に左から右へ置く。並べ替えが入ると
        // 向きの答えが変わる。
        let (tree, pages) = laid(
            false,
            "<p dir=\"rtl\">\u{5d0}\u{5d1}\u{5d2} \u{5d3}\u{5d4}\u{5d5}</p>",
            &small(),
        );
        let mut runs = Vec::new();
        tree.line_runs_on(&pages[0], &mut runs);
        let read: Vec<(usize, usize, A11yDirection)> = runs
            .iter()
            .map(|run| {
                let range = run.range().range();
                (range.start().get(), range.end().get(), run.direction())
            })
            .collect();
        // 語の間の空白には字形が無い。
        let direction = A11yDirection::LeftToRight;
        assert_eq!(read, [(0, 3, direction), (4, 7, direction)]);
    }

    #[test]
    fn a_character_without_a_leaf_has_no_run() {
        let (tree, pages) = laid(
            false,
            "<p>あい<span aria-hidden=\"true\">★</span>うえ</p>",
            &small(),
        );
        let mut runs = Vec::new();
        tree.line_runs_on(&pages[0], &mut runs);
        let spans: Vec<(usize, usize)> = runs
            .iter()
            .map(|run| {
                let range = run.range().range();
                (range.start().get(), range.end().get())
            })
            .collect();
        assert_eq!(spans, [(0, 2), (3, 5)], "{runs:?}");
    }

    #[test]
    fn a_page_without_text_has_nothing() {
        let (tree, _) = laid(false, "<p>あ</p>", &small());
        let empty = Page::new((240.0, 240.0));
        let mut runs = Vec::new();
        tree.line_runs_on(&empty, &mut runs);
        assert!(runs.is_empty());
        assert!(tree.node_at_point(&empty, (1.0, 1.0)).is_none());
    }
}
