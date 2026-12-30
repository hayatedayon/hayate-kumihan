//! ページに描いた本文の字を、置いた行と一緒に 1 回だけなめて渡す。

use super::*;

/// 本文の 1 つの字形か字の層の 1 字が、ページのどこに何の字を持つか。
pub(crate) struct PlacedChars<'a> {
    /// 字の層の字は `None`。
    glyph: Option<PageGlyph<'a>>,
    /// [`Page::lines`] の番号。
    pub(crate) line: usize,
    /// 章の字の範囲。行末に足したハイフンのような字の無い字形は空。
    pub(crate) chars: TextRange,
    /// 字のマス。
    pub(crate) cell: Rect,
    /// 描く所を囲む矩形。`transform` が無ければマスと同じ。
    pub(crate) drawn: Rect,
    /// 行と字形の読む向き。字の層の字は、層の続きの向き。
    pub(crate) direction: FlowDirection,
    /// 右から左の強い字なら `Some(true)`、左から右の字と数字なら `Some(false)`。空白と約物と
    /// 字の層の字は `None`。
    pub(crate) rtl: Option<bool>,
    /// 文字の大きさ。
    pub(crate) size: f32,
    /// 直前の字形と一緒に 1 つの字を描く（結合する記号、式の 2 つ目から後の字形）。
    pub(crate) attached: bool,
}

impl Page {
    /// 章 `chapter` の字を描く字形を、描く順に `each` に渡す。ページの字形を 1 回だけなめる。
    /// 字の層のある絵のページでは、層の字を本文の順に渡す。
    ///
    /// 読みと圏点の字形と、`visibility: hidden` の字は渡さない。
    pub(crate) fn walk_chars<'a>(&'a self, chapter: usize, mut each: impl FnMut(PlacedChars<'a>)) {
        if self.spread_pages.is_empty() && chapter != self.chapter_index {
            return;
        }
        if !self.text_layers.is_empty() {
            self.walk_layer_chars(chapter, each);
            return;
        }
        // 字形はほとんど行の順に並ぶので、直前の行とその少し先を先に見る。外れた時だけ引く表を作る。
        const AHEAD: usize = 4;
        let mut at_line: Option<usize> = None;
        let mut lookup: Option<LineLookup<'a>> = None;
        let mut previous: Option<(PageGlyph<'a>, usize)> = None;
        for glyph in self.shown_glyphs() {
            if self.placement_chapter(&glyph) != chapter {
                continue;
            }
            let offset = glyph.char_offset as usize;
            let continued = glyph.continues_cluster();
            let from = at_line.unwrap_or(0);
            // 範囲の重なる行は、`rects_for_range` と同じく後の行にする。
            let near = (from..self.lines.len().min(from + AHEAD))
                .rev()
                .find(|&i| self.on_line(&self.lines[i], &glyph));
            let found = near.or_else(|| {
                // 続きの字形と字の無い字形は、行の範囲の終わりの位置を持つことがある。
                if continued || glyph.char_len == 0 {
                    return at_line;
                }
                let lines = lookup.get_or_insert_with(|| LineLookup::new(&self.lines));
                let of_chapter = (!self.spread_pages.is_empty()).then_some(chapter);
                lines
                    .holding_index(&glyph, of_chapter)
                    .or_else(|| at_line.filter(|&i| self.lines[i].holds(offset)))
            });
            let Some(line) = found else {
                continue;
            };
            at_line = Some(line);
            let chars = if continued {
                TextRange::new(
                    CharOffset::new(offset.saturating_sub(1)),
                    CharOffset::new(offset),
                )
            } else {
                glyph.text_range()
            };
            let attached = continued
                || previous
                    .as_ref()
                    .is_some_and(|(p, l)| *l == line && same_chars(p, &glyph));
            let cell = glyph.cell();
            let drawn = transformed_part(cell, cell, glyph.effects().transform);
            let direction = self.reading_direction(&glyph, Some(&self.lines[line]));
            let size = glyph.font_size;
            let rtl = {
                use unicode_bidi::BidiClass::{AL, AN, EN, L, R};
                match unicode_bidi::bidi_class(glyph.source_char()) {
                    R | AL => Some(true),
                    L | EN | AN => Some(false),
                    _ => None,
                }
            };
            previous = Some((glyph, line));
            each(PlacedChars {
                glyph: Some(glyph),
                line,
                chars,
                cell,
                drawn,
                direction,
                rtl,
                size,
                attached,
            });
        }
    }

    /// [`Page::walk_chars`] の、字の層のページの分。
    fn walk_layer_chars<'a>(&'a self, chapter: usize, mut each: impl FnMut(PlacedChars<'a>)) {
        let holds =
            |line: &LineBox, at: usize| line.range().chapter_index() == chapter && line.holds(at);
        let mut at_line = 0;
        self.each_layer_cell(chapter, |at, rect, direction| {
            // 層の字は本文の順なので、直前の行から先を探す。
            let Some(line) = (at_line..self.lines.len())
                .chain(0..at_line)
                .find(|&i| holds(&self.lines[i], at))
            else {
                return;
            };
            at_line = line;
            each(PlacedChars {
                glyph: None,
                line,
                chars: TextRange::new(CharOffset::new(at), CharOffset::new(at + 1)),
                cell: rect,
                drawn: rect,
                direction,
                rtl: None,
                size: match direction.is_vertical() {
                    true => rect.width,
                    false => rect.height,
                },
                attached: false,
            });
        });
    }

    /// 合字の字形を、字ごとの部分に分ける。合字でなければ `None`。
    pub(crate) fn split_chars<'a>(&self, placed: &PlacedChars<'a>) -> Option<Vec<PlacedChars<'a>>> {
        let glyph = placed.glyph.as_ref()?;
        let line = Some(&self.lines[placed.line]);
        // 分け方の表に無い字形では、ページの字形をなめる向きの判定をしない。
        let vertical = self.reading_direction(glyph, line).is_vertical();
        self.split_of(glyph, vertical)?;
        let parts = self.parts(glyph, line, self.right_to_left(glyph, line))?;
        let transform = glyph.effects().transform;
        Some(
            parts
                .into_iter()
                .map(|part| PlacedChars {
                    glyph: Some(*glyph),
                    line: placed.line,
                    chars: TextRange::new(CharOffset::new(part.from), CharOffset::new(part.to)),
                    cell: part.rect,
                    drawn: transformed_part(glyph.cell(), part.rect, transform),
                    direction: placed.direction,
                    rtl: placed.rtl,
                    size: placed.size,
                    attached: false,
                })
                .collect(),
        )
    }
}
