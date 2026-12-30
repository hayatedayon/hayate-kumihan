//! 詰めた形を、開かずに項目の番号で読む。
//!
//! 項目の番号は、詰める前の列の番号。矩形と画像はそれぞれ番号の順に持ち、残りの番号が
//! 順に字になる。

use super::super::{DisplayEffects, GlyphPlacement, ImagePlacement, RectView, CONTINUES_CLUSTER};
use super::{
    Packed, Segment, CONTINUES_SHIFT, EXTENT_ELSEWHERE, EXTENT_SHIFT, LEN_SHIFT, LONG_LEN,
    PAIR_SHIFT, SAME_RUN, SECOND_PAIR, VERTICAL,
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

/// 詰めた形を順に読む時の印。どの値から始めても答えは同じで、前に読んだ所に近いほど速い。
#[derive(Clone, Copy, Default)]
pub(in crate::display) struct Cursor {
    rect: u32,
    image: u32,
    offset: u32,
    extent: u32,
    /// 前に読んだ字のある区切り。
    pub(in crate::display) segment: u32,
}

/// `list` の先頭から、`before` の成り立つ個数。`before` は先頭から途切れずに成り立つ。
/// `at` がその近くなら、その分だけ進むか戻るだけで済む。
#[inline]
fn seek_in<T>(list: &[T], at: u32, before: impl Fn(&T) -> bool) -> u32 {
    let mut at = (at as usize).min(list.len());
    for _ in 0..8 {
        if at > 0 && !before(&list[at - 1]) {
            at -= 1;
        } else if at < list.len() && before(&list[at]) {
            at += 1;
        } else {
            return at as u32;
        }
    }
    list.partition_point(before) as u32
}

impl Packed {
    /// 印を、項目の番号 `at` より前の、字でない項目の数まで動かす。
    #[inline]
    fn others_before(&self, at: u32, cursor: &mut Cursor) -> (usize, usize) {
        cursor.rect = seek_in(&self.rects, cursor.rect, |r| r.item < at);
        cursor.image = seek_in(&self.images, cursor.image, |(item, _)| *item < at);
        (cursor.rect as usize, cursor.image as usize)
    }

    /// 項目の番号 `at`（項目の数より小さい）にある物。
    pub(in crate::display) fn find(&self, at: u32, cursor: &mut Cursor) -> Found<'_> {
        let (rect, image) = self.others_before(at, cursor);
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
    pub(in crate::display) fn next_other(&self, at: u32, cursor: &mut Cursor) -> u32 {
        let (rect, image) = self.others_before(at, cursor);
        let rect = self.rects.get(rect).map(|r| r.item);
        let image = self.images.get(image).map(|(item, _)| *item);
        rect.into_iter()
            .chain(image)
            .min()
            .unwrap_or(self.len() as u32)
    }

    /// 項目の番号 `at` より前で最後の、字でない項目の次の番号。無ければ 0。
    pub(in crate::display) fn after_previous_other(&self, at: u32, cursor: &mut Cursor) -> u32 {
        let (rect, image) = self.others_before(at, cursor);
        let rect = rect.checked_sub(1).map(|i| self.rects[i].item);
        let image = image.checked_sub(1).map(|i| self.images[i].0);
        rect.into_iter().chain(image).max().map_or(0, |at| at + 1)
    }

    /// 字の番号 `number` のある区切り。印も動かす。
    #[inline]
    pub(in crate::display) fn segment_of(&self, number: u32, cursor: &mut Cursor) -> usize {
        // 続けて読む字はたいてい印の区切りにあるので、探す前に確かめる。
        let at = cursor.segment as usize;
        if let Some([here, next, ..]) = self.segments.get(at..) {
            if here.first <= number && number < next.first {
                return at;
            }
        }
        let after = seek_in(&self.segments, cursor.segment + 1, |s| s.first <= number);
        cursor.segment = after - 1;
        cursor.segment as usize
    }

    /// 区切り `segment` の字 `number` から、そのまま同じ並びにできる字の数（`limit` まで、
    /// 1 以上）。区切りの中では組が同じか、2 組が同じ並びにできれば続く。区切りの終わりで
    /// 止まるので、次の区切りへ続くかは [`Self::same_run`] で見る。
    pub(in crate::display) fn run_within(&self, number: u32, segment: usize, limit: u32) -> u32 {
        let end = self
            .segments
            .get(segment + 1)
            .map_or(self.glyphs.len() as u32, |next| next.first);
        let most = limit.min(end - number);
        let flags = self.segments[segment].flags;
        if flags & SECOND_PAIR == 0 || flags & SAME_RUN != 0 {
            return most;
        }
        let pair = self.pair(number);
        let rest = &self.glyphs[number as usize + 1..(number + most) as usize];
        let same = rest
            .iter()
            .position(|g| (g.packed >> PAIR_SHIFT & 1) as usize != pair);
        same.map_or(most, |at| at as u32 + 1)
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

    /// 字の番号 `number` の字。
    #[inline]
    pub(in crate::display) fn glyph(&self, number: u32, cursor: &mut Cursor) -> PackedGlyph<'_> {
        let segment = self.segment_of(number, cursor);
        let glyph = self.glyphs[number as usize];
        let segment: &Segment = &self.segments[segment];
        let pair = (glyph.packed >> PAIR_SHIFT & 1) as usize;
        let style = &self.styles[segment.style[pair] as usize];
        let extent_index = (glyph.packed >> EXTENT_SHIFT) as usize;
        let extent = if extent_index == EXTENT_ELSEWHERE {
            cursor.extent = seek_in(&self.extent_more, cursor.extent, |(g, _)| *g < number);
            let (found, extent) = self.extent_more[cursor.extent as usize];
            debug_assert_eq!(found, number, "a size for every such glyph");
            extent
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
        let offset = if self.offsets.is_empty() {
            [0, 0]
        } else {
            cursor.offset = seek_in(&self.offsets, cursor.offset, |(g, _)| *g < number);
            self.offsets
                .get(cursor.offset as usize)
                .filter(|(g, _)| *g == number)
                .map_or([0, 0], |(_, offset)| *offset)
        };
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
