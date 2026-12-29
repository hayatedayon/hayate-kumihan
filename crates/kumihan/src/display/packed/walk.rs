//! 詰めた形を、開かずに項目の番号で読む。
//!
//! 項目の番号は、詰める前の列の番号。矩形と画像はそれぞれ番号の順に持ち、残りの番号が
//! 順に字になる。

use super::super::{DisplayEffects, GlyphPlacement, ImagePlacement, RectView, CONTINUES_CLUSTER};
use super::{
    Packed, Segment, CONTINUES_SHIFT, EXTENT_ELSEWHERE, EXTENT_SHIFT, LEN_SHIFT, LONG_LEN,
    PAIR_SHIFT, SAME_RUN, VERTICAL,
};
use crate::display::Rect;
use std::sync::Arc;

/// 詰めた形の字 1 つ。飾りはページから借りる。
pub(in crate::display) type PackedGlyph<'a> = GlyphPlacement<Option<&'a Arc<DisplayEffects>>>;

/// ある番号の項目。
pub(in crate::display) enum Found<'a> {
    /// 字の番号。
    Glyph(u32),
    Rect(RectView<'a>),
    Image(&'a ImagePlacement),
}

impl Packed {
    /// 項目の番号 `at` より前の、字でない項目の数。
    fn others_before(&self, at: u32) -> (usize, usize) {
        (
            self.rects.partition_point(|r| r.item < at),
            self.images.partition_point(|(item, _)| *item < at),
        )
    }

    /// 項目の番号 `at`（項目の数より小さい）にある物。
    pub(in crate::display) fn find(&self, at: u32) -> Found<'_> {
        let (rect, image) = self.others_before(at);
        if let Some(r) = self.rects.get(rect).filter(|r| r.item == at) {
            let style = &self.rect_styles[r.style as usize];
            let [x, y, width, height] = r.rect;
            return Found::Rect(RectView::from_parts(
                Rect {
                    x,
                    y,
                    width,
                    height,
                },
                style.color,
                style.corner_radii,
                &style.effects,
                style.z_index,
                style.mark,
            ));
        }
        if let Some((_, found)) = self.images.get(image).filter(|(item, _)| *item == at) {
            return Found::Image(found);
        }
        Found::Glyph(at - (rect + image) as u32)
    }

    /// 項目の番号 `at` から後ろで最初の、字でない項目の番号。無ければ項目の数。
    pub(in crate::display) fn next_other(&self, at: u32) -> u32 {
        let (rect, image) = self.others_before(at);
        let rect = self.rects.get(rect).map(|r| r.item);
        let image = self.images.get(image).map(|(item, _)| *item);
        rect.into_iter()
            .chain(image)
            .min()
            .unwrap_or(self.len() as u32)
    }

    /// 項目の番号 `at` より前で最後の、字でない項目の次の番号。無ければ 0。
    pub(in crate::display) fn after_previous_other(&self, at: u32) -> u32 {
        let (rect, image) = self.others_before(at);
        let rect = rect.checked_sub(1).map(|i| self.rects[i].item);
        let image = image.checked_sub(1).map(|i| self.images[i].0);
        rect.into_iter().chain(image).max().map_or(0, |at| at + 1)
    }

    /// 字の番号 `number` のある区切り。
    pub(in crate::display) fn segment_of(&self, number: u32) -> usize {
        self.segments.partition_point(|s| s.first <= number) - 1
    }

    /// `segment` が字の番号 `number` のある区切りでなければ、そこまで進めるか戻す。
    pub(in crate::display) fn seek(&self, segment: usize, number: u32) -> usize {
        let mut segment = segment;
        while self.segments[segment].first > number {
            segment -= 1;
        }
        while self
            .segments
            .get(segment + 1)
            .is_some_and(|next| next.first <= number)
        {
            segment += 1;
        }
        segment
    }

    fn pair(&self, number: u32) -> usize {
        (self.glyphs[number as usize].packed >> PAIR_SHIFT & 1) as usize
    }

    /// 字の番号 `a`（区切り `in_a`）と `b`（区切り `in_b`）を、同じ並びにできるか。
    pub(in crate::display) fn same_run(&self, a: u32, in_a: usize, b: u32, in_b: usize) -> bool {
        let (pair_a, pair_b) = (self.pair(a), self.pair(b));
        let style = |segment: usize, pair: usize| self.segments[segment].style[pair] as usize;
        if in_a == in_b {
            return pair_a == pair_b || self.segments[in_a].flags & SAME_RUN != 0;
        }
        let (a, b) = (style(in_a, pair_a), style(in_b, pair_b));
        a == b || self.styles[a].same_run(&self.styles[b])
    }

    /// 字の番号 `number` の字。`segment` はその字のある区切り。
    pub(in crate::display) fn glyph(&self, number: u32, segment: usize) -> PackedGlyph<'_> {
        let glyph = self.glyphs[number as usize];
        let segment: &Segment = &self.segments[segment];
        let pair = (glyph.packed >> PAIR_SHIFT & 1) as usize;
        let style = &self.styles[segment.style[pair] as usize];
        let extent_index = (glyph.packed >> EXTENT_SHIFT) as usize;
        let extent = if extent_index == EXTENT_ELSEWHERE {
            let at = self
                .extent_more
                .binary_search_by_key(&number, |(g, _)| *g)
                .expect("a size for every such glyph");
            self.extent_more[at].1
        } else {
            self.extents[extent_index]
        };
        let (cross, cross_size) = (segment.cross[pair], segment.cross_size[pair]);
        let (x, y, cell_w, cell_h) = if segment.flags & VERTICAL != 0 {
            (cross, glyph.main, cross_size, extent)
        } else {
            (glyph.main, cross, extent, cross_size)
        };
        let len = (glyph.packed >> LEN_SHIFT & 7) as u16;
        let continues = if glyph.packed >> CONTINUES_SHIFT & 1 != 0 {
            CONTINUES_CLUSTER
        } else {
            0
        };
        let offset = self
            .offsets
            .binary_search_by_key(&number, |(g, _)| *g)
            .map_or([0, 0], |at| self.offsets[at].1);
        GlyphPlacement {
            font_id: style.font_id,
            effects: style.effects.as_ref(),
            x,
            y,
            cell_w,
            cell_h,
            font_size: style.font_size,
            char_offset: segment.char_base + u32::from(glyph.char_delta),
            z_index: style.z_index,
            color: style.color,
            ch: char::from_u32(glyph.packed & ((1 << LEN_SHIFT) - 1)).expect("packed from a char"),
            draw: style.draw | continues,
            offset,
            glyph_id: glyph.glyph_id,
            weight: style.weight,
            char_len: if len == LONG_LEN {
                segment.long_len
            } else {
                len
            },
            kind: style.kind,
        }
    }
}
