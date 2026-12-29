//! ページの項目を詰めて持つ形。字は 12 バイトの列にし、字ごとに同じ値は区切りと書式の表へ出す。
//! 詰めて解くと、全部の欄がビットで同じに戻る（`effects` は同じ `Arc`）。

use super::{
    ClipCoord, ClipPath, DisplayEffects, DisplayItem, FilterFn, GlyphKind, GlyphPlacement,
    Gradient, GradientKind, ImagePlacement, PaintTile, Rect, RectMark, RectPlacement, Shadow,
    TextStroke, Transform, CONTINUES_CLUSTER,
};
use crate::color::Color;
use crate::fonts::{FontId, FontWeight, GlyphFlags};
use std::collections::HashMap;
use std::hash::{BuildHasher, Hash, Hasher};
use std::sync::Arc;

/// 字 1 つ。`packed` は下の位から、字（21）、受け持つ字数（3。7 は区切りの `long_len`）、
/// 前の字の固まりの続き（1）、区切りの 2 組のどちらか（1）、行の向きの大きさの番号（6）。
#[derive(Clone, Copy)]
struct Glyph12 {
    main: f32,
    glyph_id: u16,
    char_delta: u16,
    packed: u32,
}

const LEN_SHIFT: u32 = 21;
const CONTINUES_SHIFT: u32 = 24;
const PAIR_SHIFT: u32 = 25;
const EXTENT_SHIFT: u32 = 26;
const LONG_LEN: u16 = 7;
/// `extents` に入らない大きさの番号。大きさは `extent_more` にある。
const EXTENT_ELSEWHERE: usize = 63;

/// 区切りの `flags`。
const VERTICAL: u16 = 1;
const SECOND_PAIR: u16 = 2;
/// 2 組の字を同じ並び（[`super::GlyphRun`]）にできる。
const SAME_RUN: u16 = 4;

/// 続く字のうち、書式と交わる向きの位置・大きさが高々 2 通りの区切り。
#[derive(Clone, Copy)]
struct Segment {
    first: u32,
    char_base: u32,
    cross: [f32; 2],
    cross_size: [f32; 2],
    style: [u32; 2],
    long_len: u16,
    flags: u16,
}

/// ページの中で重ならない字の書式。
#[derive(Clone)]
struct Style {
    font_id: FontId,
    effects: Option<Arc<DisplayEffects>>,
    font_size: f32,
    weight: FontWeight,
    color: Color,
    z_index: i32,
    kind: GlyphKind,
    /// `CONTINUES_CLUSTER` を除く位。
    draw: u8,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct StyleKey {
    font_id: FontId,
    effects: usize,
    font_size: u32,
    weight: FontWeight,
    color: Color,
    z_index: i32,
    kind: u8,
    draw: u8,
}

impl Style {
    fn of(g: &GlyphPlacement) -> Self {
        Self {
            font_id: g.font_id,
            effects: g.effects.clone(),
            font_size: g.font_size,
            weight: g.weight,
            color: g.color,
            z_index: g.z_index,
            kind: g.kind,
            draw: g.draw & !CONTINUES_CLUSTER,
        }
    }

    fn fits(&self, g: &GlyphPlacement) -> bool {
        self.key() == StyleKey::of(g)
    }

    fn key(&self) -> StyleKey {
        StyleKey {
            font_id: self.font_id,
            effects: address(&self.effects),
            font_size: self.font_size.to_bits(),
            weight: self.weight,
            color: self.color,
            z_index: self.z_index,
            kind: self.kind as u8,
            draw: self.draw,
        }
    }

    /// `GlyphRun` の切れ目にしないか。見る欄は `view::same_style` と同じ。
    fn same_run(&self, other: &Self) -> bool {
        let flags = |s: &Self| GlyphFlags::from_bits_truncate(u32::from(s.draw));
        address(&self.effects) == address(&other.effects)
            && self.font_id == other.font_id
            && self.font_size.to_bits() == other.font_size.to_bits()
            && self.weight == other.weight
            && flags(self) == flags(other)
            && self.color == other.color
    }
}

impl StyleKey {
    fn of(g: &GlyphPlacement) -> Self {
        Self {
            font_id: g.font_id,
            effects: address(&g.effects),
            font_size: g.font_size.to_bits(),
            weight: g.weight,
            color: g.color,
            z_index: g.z_index,
            kind: g.kind as u8,
            draw: g.draw & !CONTINUES_CLUSTER,
        }
    }
}

fn address(effects: &Option<Arc<DisplayEffects>>) -> usize {
    effects.as_ref().map_or(0, |e| Arc::as_ptr(e) as usize)
}

/// 矩形の項目。`item` は項目の番号。
#[derive(Clone, Copy)]
struct PackedRect {
    item: u32,
    rect: [f32; 4],
    style: u32,
}

/// 矩形の、位置と大きさのほかの欄。
#[derive(Clone)]
struct RectStyle {
    color: Color,
    corner_radii: [f32; 4],
    effects: Option<Arc<DisplayEffects>>,
    z_index: i32,
    mark: RectMark,
}

impl RectStyle {
    fn of(r: &RectPlacement) -> Self {
        Self {
            color: r.color,
            corner_radii: r.corner_radii,
            effects: r.effects.clone(),
            z_index: r.z_index,
            mark: r.mark,
        }
    }

    fn key(&self) -> RectKey {
        RectKey::new(self.color, self.corner_radii, self.z_index, self.mark)
    }
}

/// 値の欄のビット。`effects` の中身のハッシュと合わせて、重なる書式を引く鍵。
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct RectKey {
    color: Color,
    corner_radii: [u32; 4],
    z_index: i32,
    mark: (u8, [u32; 3]),
}

impl RectKey {
    fn of(r: &RectPlacement) -> Self {
        Self::new(r.color, r.corner_radii, r.z_index, r.mark)
    }

    fn new(color: Color, corner_radii: [f32; 4], z_index: i32, mark: RectMark) -> Self {
        Self {
            color,
            corner_radii: corner_radii.map(f32::to_bits),
            z_index,
            mark: match mark {
                RectMark::Plain => (0, [0; 3]),
                RectMark::Glyph(at) => (1, at.map(f32::to_bits)),
                RectMark::Added => (2, [0; 3]),
            },
        }
    }
}

/// 詰めたページの項目。
#[derive(Clone)]
pub(super) struct Packed {
    glyphs: Vec<Glyph12>,
    segments: Vec<Segment>,
    styles: Vec<Style>,
    /// 行の向きの枠の大きさ。
    extents: Vec<f32>,
    /// 表に入らない大きさ（字の番号の順）。
    extent_more: Vec<(u32, f32)>,
    /// `offset` が 0 でない字だけ（字の番号の順）。
    offsets: Vec<(u32, [i16; 2])>,
    rects: Vec<PackedRect>,
    rect_styles: Vec<RectStyle>,
    images: Vec<(u32, ImagePlacement)>,
}

/// 詰めている間の引き方と、今の区切り。
#[derive(Default)]
struct Packer {
    styles: HashMap<StyleKey, u32, foldhash::fast::RandomState>,
    /// 鍵の 2 つ目は `effects` の中身のハッシュ。違う中身がぶつかった分だけ列に並ぶ。
    rect_styles: HashMap<(RectKey, u64), Vec<u32>, foldhash::fast::RandomState>,
    /// 今の区切りの字の番号。`char_delta` は区切りを閉じる時に書く。
    open: Vec<u32>,
    min: u32,
    max: u32,
}

impl Packed {
    /// `items` を詰める。向きは `vertical`（行の向きを縦にする）。番号が `u32` に収まらない
    /// ページは詰められないので、`items` を返す。
    pub(super) fn pack(items: Vec<DisplayItem>, vertical: bool) -> Result<Self, Vec<DisplayItem>> {
        if u32::try_from(items.len()).is_err() {
            return Err(items);
        }
        let count = items
            .iter()
            .filter(|i| matches!(i, DisplayItem::Glyph(_)))
            .count();
        let mut out = Self {
            glyphs: Vec::with_capacity(count),
            segments: Vec::new(),
            styles: Vec::new(),
            extents: Vec::new(),
            extent_more: Vec::new(),
            offsets: Vec::new(),
            rects: Vec::new(),
            rect_styles: Vec::new(),
            images: Vec::new(),
        };
        let mut packer = Packer::default();
        for (at, item) in items.into_iter().enumerate() {
            let at = at as u32;
            match item {
                DisplayItem::Glyph(g) => out.push_glyph(&mut packer, &g, vertical),
                DisplayItem::Rect(r) => out.push_rect_item(&mut packer, at, r),
                DisplayItem::Image(image) => out.images.push((at, image)),
            }
        }
        out.close(&mut packer);
        out.segments.shrink_to_fit();
        out.styles.shrink_to_fit();
        out.extents.shrink_to_fit();
        out.extent_more.shrink_to_fit();
        out.offsets.shrink_to_fit();
        out.rects.shrink_to_fit();
        out.rect_styles.shrink_to_fit();
        out.images.shrink_to_fit();
        Ok(out)
    }

    fn push_glyph(&mut self, packer: &mut Packer, g: &GlyphPlacement, vertical: bool) {
        let number = self.glyphs.len() as u32;
        let (main, cross, extent, cross_size) = if vertical {
            (g.y, g.x, g.cell_h, g.cell_w)
        } else {
            (g.x, g.y, g.cell_w, g.cell_h)
        };
        let len = g.char_len.min(LONG_LEN);
        let pair = match self.join(packer, g, cross, cross_size) {
            Some(pair) => pair,
            None => {
                self.close(packer);
                let style = self.style(packer, g);
                self.segments.push(Segment {
                    first: number,
                    char_base: 0,
                    cross: [cross, 0.0],
                    cross_size: [cross_size, 0.0],
                    style: [style, 0],
                    long_len: 0,
                    flags: if vertical { VERTICAL } else { 0 },
                });
                packer.min = g.char_offset;
                packer.max = g.char_offset;
                0
            }
        };
        if len == LONG_LEN {
            if let Some(segment) = self.segments.last_mut() {
                segment.long_len = g.char_len;
            }
        }
        packer.min = packer.min.min(g.char_offset);
        packer.max = packer.max.max(g.char_offset);
        packer.open.push(g.char_offset);
        let extent_index = match self
            .extents
            .iter()
            .position(|e| e.to_bits() == extent.to_bits())
        {
            Some(i) => i,
            None if self.extents.len() < EXTENT_ELSEWHERE => {
                self.extents.push(extent);
                self.extents.len() - 1
            }
            None => {
                self.extent_more.push((number, extent));
                EXTENT_ELSEWHERE
            }
        };
        if g.offset != [0, 0] {
            self.offsets.push((number, g.offset));
        }
        self.glyphs.push(Glyph12 {
            main,
            glyph_id: g.glyph_id,
            char_delta: 0,
            packed: u32::from(g.ch)
                | u32::from(len) << LEN_SHIFT
                | u32::from(g.draw & CONTINUES_CLUSTER != 0) << CONTINUES_SHIFT
                | u32::from(pair) << PAIR_SHIFT
                | (extent_index as u32) << EXTENT_SHIFT,
        });
    }

    /// `g` を今の区切りに足せれば、使う組の番号。2 組目が空いていれば入れる。
    fn join(
        &mut self,
        packer: &mut Packer,
        g: &GlyphPlacement,
        cross: f32,
        cross_size: f32,
    ) -> Option<u8> {
        let segment = *self.segments.last()?;
        let len = g.char_len.min(LONG_LEN);
        if len == LONG_LEN && segment.long_len != 0 && segment.long_len != g.char_len {
            return None;
        }
        if packer.max.max(g.char_offset) - packer.min.min(g.char_offset) > u32::from(u16::MAX) {
            return None;
        }
        let same = |pair: usize| {
            segment.cross[pair].to_bits() == cross.to_bits()
                && segment.cross_size[pair].to_bits() == cross_size.to_bits()
                && self.styles[segment.style[pair] as usize].fits(g)
        };
        if same(0) {
            return Some(0);
        }
        if segment.flags & SECOND_PAIR != 0 {
            return same(1).then_some(1);
        }
        let style = self.style(packer, g);
        let same_run =
            self.styles[segment.style[0] as usize].same_run(&self.styles[style as usize]);
        let segment = self.segments.last_mut()?;
        segment.cross[1] = cross;
        segment.cross_size[1] = cross_size;
        segment.style[1] = style;
        segment.flags |= SECOND_PAIR | if same_run { SAME_RUN } else { 0 };
        Some(1)
    }

    fn style(&mut self, packer: &mut Packer, g: &GlyphPlacement) -> u32 {
        *packer.styles.entry(StyleKey::of(g)).or_insert_with(|| {
            self.styles.push(Style::of(g));
            (self.styles.len() - 1) as u32
        })
    }

    /// 今の区切りの `char_base` と、字の `char_delta` を書く。
    fn close(&mut self, packer: &mut Packer) {
        let Some(segment) = self.segments.last_mut() else {
            return;
        };
        segment.char_base = packer.min;
        let first = segment.first as usize;
        for (glyph, offset) in self.glyphs[first..].iter_mut().zip(packer.open.drain(..)) {
            glyph.char_delta = (offset - packer.min) as u16;
        }
    }

    fn push_rect_item(&mut self, packer: &mut Packer, item: u32, r: RectPlacement) {
        let effects = r.effects.as_deref().map_or(0, |e| {
            let mut hasher = packer.rect_styles.hasher().build_hasher();
            hash_bits(e, &mut hasher);
            hasher.finish()
        });
        let found = packer
            .rect_styles
            .entry((RectKey::of(&r), effects))
            .or_default();
        let style = found
            .iter()
            .copied()
            .find(|&i| same_effects(&self.rect_styles[i as usize].effects, &r.effects))
            .unwrap_or_else(|| {
                let style = self.rect_styles.len() as u32;
                self.rect_styles.push(RectStyle::of(&r));
                found.push(style);
                style
            });
        let Rect {
            x,
            y,
            width,
            height,
        } = r.rect;
        self.rects.push(PackedRect {
            item,
            rect: [x, y, width, height],
            style,
        });
    }

    /// 項目の数。
    pub(super) fn len(&self) -> usize {
        self.glyphs.len() + self.rects.len() + self.images.len()
    }

    /// 項目の番号 `at` の所に矩形を入れる（`at` が項目の数なら末尾）。書式は表の末尾と
    /// だけ比べるので、書式の数に依らず償却定数で、ほかは矩形と画像の数に比例する。
    pub(super) fn insert_rect(&mut self, at: usize, r: RectPlacement) {
        let at = u32::try_from(at.min(self.len())).expect("item numbers fit in u32");
        let style = match self.rect_styles.last() {
            Some(last)
                if last.key() == RectKey::of(&r) && same_effects(&last.effects, &r.effects) =>
            {
                self.rect_styles.len() - 1
            }
            _ => {
                self.rect_styles.push(RectStyle::of(&r));
                self.rect_styles.len() - 1
            }
        };
        let style = u32::try_from(style).expect("style numbers fit in u32");
        let Rect {
            x,
            y,
            width,
            height,
        } = r.rect;
        let place = self.rects.partition_point(|r| r.item < at);
        for r in &mut self.rects[place..] {
            r.item += 1;
        }
        let images = self.images.partition_point(|(item, _)| *item < at);
        for (item, _) in &mut self.images[images..] {
            *item += 1;
        }
        self.rects.insert(
            place,
            PackedRect {
                item: at,
                rect: [x, y, width, height],
                style,
            },
        );
    }

    /// 末尾に画像を足す。
    pub(super) fn push_image(&mut self, image: ImagePlacement) {
        let at = u32::try_from(self.len()).expect("item numbers fit in u32");
        self.images.push((at, image));
    }

    /// `Added` の矩形を除き、使わなくなった書式を表から除く。除く物が無ければ何も
    /// 書き換えない。
    pub(super) fn remove_added_rects(&mut self) {
        let added = |styles: &[RectStyle], r: &PackedRect| {
            matches!(styles[r.style as usize].mark, RectMark::Added)
        };
        let gone: Vec<u32> = self
            .rects
            .iter()
            .filter(|r| added(&self.rect_styles, r))
            .map(|r| r.item)
            .collect();
        if gone.is_empty() {
            return;
        }
        let before = |item: u32| gone.partition_point(|&g| g < item) as u32;
        let styles = &self.rect_styles;
        self.rects.retain(|r| !added(styles, r));
        for r in &mut self.rects {
            r.item -= before(r.item);
        }
        for (item, _) in &mut self.images {
            *item -= before(*item);
        }
        let mut number = vec![u32::MAX; self.rect_styles.len()];
        let mut kept = Vec::new();
        for r in &mut self.rects {
            let new = &mut number[r.style as usize];
            if *new == u32::MAX {
                *new = kept.len() as u32;
                kept.push(self.rect_styles[r.style as usize].clone());
            }
            r.style = *new;
        }
        self.rect_styles = kept;
    }

    /// 全部の項目と、書式の中のページ座標の切り抜きを (`dx`, `dy`) だけ動かす。開いた
    /// 項目に [`DisplayItem::translate`] を順に呼んだのと、値は同じになる。
    /// 分け合う飾りは 1 度だけ動かし、分け合ったままにする。
    pub(super) fn translate(&mut self, dx: f32, dy: f32) {
        for segment in &mut self.segments {
            let across = if segment.flags & VERTICAL != 0 {
                dx
            } else {
                dy
            };
            for cross in &mut segment.cross {
                *cross += across;
            }
        }
        let mut segments = self.segments.iter().peekable();
        let mut along = dx;
        for (number, glyph) in self.glyphs.iter_mut().enumerate() {
            if let Some(segment) = segments.next_if(|s| s.first as usize == number) {
                along = if segment.flags & VERTICAL != 0 {
                    dy
                } else {
                    dx
                };
            }
            glyph.main += along;
        }
        for r in &mut self.rects {
            r.rect[0] += dx;
            r.rect[1] += dy;
        }
        // 元の飾りの番地から、動かした飾りへ。元は終わりまで持っておき、番地が使い回される
        // のを避ける。
        let mut moved = HashMap::<usize, [Option<Arc<DisplayEffects>>; 2]>::new();
        let mut shift = |effects: &mut Option<Arc<DisplayEffects>>| {
            let [_, new] = moved.entry(address(effects)).or_insert_with(|| {
                let mut new = effects.clone();
                super::move_page_clip(&mut new, 1.0, dx, dy);
                [effects.clone(), new]
            });
            effects.clone_from(new);
        };
        for style in &mut self.styles {
            shift(&mut style.effects);
        }
        for style in &mut self.rect_styles {
            shift(&mut style.effects);
        }
        for (_, image) in &mut self.images {
            image.rect.x += dx;
            image.rect.y += dy;
            shift(&mut image.effects);
        }
    }

    /// 詰める前の項目の列。
    pub(super) fn unpack(&self) -> Vec<DisplayItem> {
        let total = self.glyphs.len() + self.rects.len() + self.images.len();
        let mut out = Vec::with_capacity(total);
        let mut rects = self.rects.iter().peekable();
        let mut images = self.images.iter().peekable();
        let mut segments = self.segments.iter().peekable();
        let mut segment = None;
        let mut offsets = self.offsets.iter().peekable();
        let mut extent_more = self.extent_more.iter();
        let mut number = 0;
        for at in 0..total as u32 {
            if let Some(r) = rects.next_if(|r| r.item == at) {
                out.push(DisplayItem::Rect(self.rect(r)));
                continue;
            }
            if let Some((_, image)) = images.next_if(|(item, _)| *item == at) {
                out.push(DisplayItem::Image(image.clone()));
                continue;
            }
            let glyph = self.glyphs[number as usize];
            if let Some(next) = segments.next_if(|s| s.first == number) {
                segment = Some(next);
            }
            let segment: &Segment = segment.expect("the first glyph starts a segment");
            let pair = (glyph.packed >> PAIR_SHIFT & 1) as usize;
            let style = &self.styles[segment.style[pair] as usize];
            let extent_index = (glyph.packed >> EXTENT_SHIFT) as usize;
            let extent = if extent_index == EXTENT_ELSEWHERE {
                extent_more.next().expect("a size for every such glyph").1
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
            out.push(DisplayItem::Glyph(GlyphPlacement {
                font_id: style.font_id,
                effects: style.effects.clone(),
                x,
                y,
                cell_w,
                cell_h,
                font_size: style.font_size,
                char_offset: segment.char_base + u32::from(glyph.char_delta),
                z_index: style.z_index,
                color: style.color,
                ch: char::from_u32(glyph.packed & ((1 << LEN_SHIFT) - 1))
                    .expect("packed from a char"),
                draw: style.draw | continues,
                offset: offsets
                    .next_if(|(g, _)| *g == number)
                    .map_or([0, 0], |(_, offset)| *offset),
                glyph_id: glyph.glyph_id,
                weight: style.weight,
                char_len: if len == LONG_LEN {
                    segment.long_len
                } else {
                    len
                },
                kind: style.kind,
            }));
            number += 1;
        }
        out
    }

    fn rect(&self, r: &PackedRect) -> RectPlacement {
        let style = &self.rect_styles[r.style as usize];
        let [x, y, width, height] = r.rect;
        RectPlacement {
            rect: Rect {
                x,
                y,
                width,
                height,
            },
            color: style.color,
            corner_radii: style.corner_radii,
            effects: style.effects.clone(),
            z_index: style.z_index,
            mark: style.mark,
        }
    }
}

/// 矩形の書式を重ねてよい飾りか。同じ `Arc` か、中身が欄ごとにビットで同じ。
fn same_effects(a: &Option<Arc<DisplayEffects>>, b: &Option<Arc<DisplayEffects>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => Arc::ptr_eq(a, b) || same_bits(a, b),
        _ => false,
    }
}

fn bits<const N: usize>(a: [f32; N], b: [f32; N]) -> bool {
    a.map(f32::to_bits) == b.map(f32::to_bits)
}

fn all<T>(a: &[T], b: &[T], same: impl Fn(&T, &T) -> bool) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
}

fn maybe<T>(a: &Option<T>, b: &Option<T>, same: impl Fn(&T, &T) -> bool) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => same(a, b),
        _ => false,
    }
}

// 欄を足した時にコンパイルで気付くように、下の関数は `..` を使わずに欄を全部名指しする。

fn rect_values(rect: Rect) -> [f32; 4] {
    let Rect {
        x,
        y,
        width,
        height,
    } = rect;
    [x, y, width, height]
}

fn same_tile(a: &PaintTile, b: &PaintTile) -> bool {
    let PaintTile {
        rect,
        step_x,
        step_y,
    } = *a;
    bits(rect_values(rect), rect_values(b.rect))
        && step_x.map(f32::to_bits) == b.step_x.map(f32::to_bits)
        && step_y.map(f32::to_bits) == b.step_y.map(f32::to_bits)
}

fn same_bits(a: &DisplayEffects, b: &DisplayEffects) -> bool {
    let DisplayEffects {
        shadow,
        transform,
        clip,
        filter,
        mask,
        mask_image,
        mask_luminance,
        gradient,
        blend_mode,
        backdrop_filter,
        stroke,
        paint_marks,
        paint_faded,
        spread_page,
        clip_center_px,
        tile,
        reference_box,
    } = a;
    all(shadow, &b.shadow, same_shadow)
        && maybe(transform, &b.transform, |&Transform(a), &Transform(b)| {
            bits(a, b)
        })
        && maybe(clip, &b.clip, same_clip)
        && all(filter, &b.filter, same_filter)
        && maybe(mask, &b.mask, same_gradient)
        // 画像は中身でなく、同じ物か。
        && maybe(mask_image, &b.mask_image, |a, b| Arc::ptr_eq(&a.inner, &b.inner))
        && *mask_luminance == b.mask_luminance
        && maybe(gradient, &b.gradient, same_gradient)
        && *blend_mode == b.blend_mode
        && all(backdrop_filter, &b.backdrop_filter, same_filter)
        && maybe(stroke, &b.stroke, |a, b| {
            let TextStroke {
                width,
                color,
                order,
            } = *a;
            width.to_bits() == b.width.to_bits() && color == b.color && order == b.order
        })
        && *paint_marks == b.paint_marks
        && *paint_faded == b.paint_faded
        && *spread_page == b.spread_page
        && bits(
            [clip_center_px.0, clip_center_px.1],
            [b.clip_center_px.0, b.clip_center_px.1],
        )
        && maybe(tile, &b.tile, same_tile)
        && maybe(reference_box, &b.reference_box, |a, b| {
            bits(rect_values(*a), rect_values(*b))
        })
}

fn same_shadow(a: &Shadow, b: &Shadow) -> bool {
    let Shadow {
        dx,
        dy,
        blur,
        spread,
        color,
        inset,
    } = *a;
    bits([dx, dy, blur, spread], [b.dx, b.dy, b.blur, b.spread])
        && color == b.color
        && inset == b.inset
}

/// 関数の引数。`drop-shadow()` は影、ほかは 1 つの値。
enum FilterValue {
    One(f32),
    Shadow(Shadow),
}

fn filter_value(f: FilterFn) -> FilterValue {
    use FilterFn as F;
    match f {
        F::Blur(v)
        | F::Brightness(v)
        | F::Contrast(v)
        | F::Grayscale(v)
        | F::Sepia(v)
        | F::Saturate(v)
        | F::HueRotate(v)
        | F::Invert(v)
        | F::Opacity(v) => FilterValue::One(v),
        F::DropShadow(shadow) => FilterValue::Shadow(shadow),
    }
}

fn same_filter(a: &FilterFn, b: &FilterFn) -> bool {
    std::mem::discriminant(a) == std::mem::discriminant(b)
        && match (filter_value(*a), filter_value(*b)) {
            (FilterValue::One(a), FilterValue::One(b)) => a.to_bits() == b.to_bits(),
            (FilterValue::Shadow(a), FilterValue::Shadow(b)) => same_shadow(&a, &b),
            _ => false,
        }
}

fn same_gradient(a: &Gradient, b: &Gradient) -> bool {
    let Gradient {
        kind,
        stops,
        repeating,
        center_px,
    } = a;
    use GradientKind as K;
    let kind = match (*kind, b.kind) {
        (K::Linear { angle_deg }, K::Linear { angle_deg: other }) => {
            angle_deg.to_bits() == other.to_bits()
        }
        (
            K::Radial { cx, cy, radius },
            K::Radial {
                cx: bx,
                cy: by,
                radius: br,
            },
        ) => bits([cx, cy, radius], [bx, by, br]),
        (
            K::Conic { cx, cy, from_deg },
            K::Conic {
                cx: bx,
                cy: by,
                from_deg: bf,
            },
        ) => bits([cx, cy, from_deg], [bx, by, bf]),
        _ => false,
    };
    kind && all(stops, &b.stops, |a, b| {
        a.0.to_bits() == b.0.to_bits() && a.1 == b.1
    }) && *repeating == b.repeating
        && bits([center_px.0, center_px.1], [b.center_px.0, b.center_px.1])
}

fn same_clip(a: &ClipPath, b: &ClipPath) -> bool {
    use ClipPath as C;
    let coord = |a: &ClipCoord, b: &ClipCoord| {
        let ClipCoord { value, percent } = *a;
        value.to_bits() == b.value.to_bits() && percent == b.percent
    };
    let point = |a: &(ClipCoord, ClipCoord), b: &(ClipCoord, ClipCoord)| {
        coord(&a.0, &b.0) && coord(&a.1, &b.1)
    };
    match (a, b) {
        (
            C::Inset {
                top,
                right,
                bottom,
                left,
                radius,
            },
            C::Inset {
                top: t,
                right: r,
                bottom: m,
                left: l,
                radius: other,
            },
        ) => {
            coord(top, t)
                && coord(right, r)
                && coord(bottom, m)
                && coord(left, l)
                && radius.to_bits() == other.to_bits()
        }
        (
            C::Circle { radius, cx, cy },
            C::Circle {
                radius: r,
                cx: x,
                cy: y,
            },
        ) => coord(radius, r) && coord(cx, x) && coord(cy, y),
        (
            C::Ellipse { rx, ry, cx, cy },
            C::Ellipse {
                rx: a,
                ry: b,
                cx: x,
                cy: y,
            },
        ) => coord(rx, a) && coord(ry, b) && coord(cx, x) && coord(cy, y),
        (C::Polygon(a), C::Polygon(b)) | (C::EvenOddPolygon(a), C::EvenOddPolygon(b)) => {
            all(a, b, point)
        }
        (
            C::PageRect { x, y, w, h },
            C::PageRect {
                x: bx,
                y: by,
                w: bw,
                h: bh,
            },
        ) => bits([*x, *y, *w, *h], [*bx, *by, *bw, *bh]),
        _ => false,
    }
}

/// [`same_bits`] が同じと言う 2 つの飾りに、同じ値を入れる。
fn hash_bits<H: Hasher>(e: &DisplayEffects, h: &mut H) {
    let DisplayEffects {
        shadow,
        transform,
        clip,
        filter,
        mask,
        mask_image,
        mask_luminance,
        gradient,
        blend_mode,
        backdrop_filter,
        stroke,
        paint_marks,
        paint_faded,
        spread_page,
        clip_center_px,
        tile,
        reference_box,
    } = e;
    shadow.len().hash(h);
    for &shadow in shadow {
        hash_shadow(shadow, h);
    }
    transform.map(|Transform(t)| t.map(f32::to_bits)).hash(h);
    clip.is_some().hash(h);
    if let Some(clip) = clip {
        hash_clip(clip, h);
    }
    for filters in [filter, backdrop_filter] {
        filters.len().hash(h);
        for &f in filters {
            hash_filter(f, h);
        }
    }
    for gradient in [mask, gradient] {
        gradient.is_some().hash(h);
        if let Some(gradient) = gradient {
            hash_gradient(gradient, h);
        }
    }
    mask_image
        .as_ref()
        .map(|image| Arc::as_ptr(&image.inner).cast::<()>() as usize)
        .hash(h);
    mask_luminance.hash(h);
    blend_mode.hash(h);
    stroke.is_some().hash(h);
    if let Some(TextStroke {
        width,
        color,
        order,
    }) = *stroke
    {
        (width.to_bits(), color, order as u8).hash(h);
    }
    (paint_marks, paint_faded, spread_page).hash(h);
    hash_floats([clip_center_px.0, clip_center_px.1], h);
    tile.is_some().hash(h);
    if let Some(PaintTile {
        rect,
        step_x,
        step_y,
    }) = *tile
    {
        hash_floats(rect_values(rect), h);
        (step_x.map(f32::to_bits), step_y.map(f32::to_bits)).hash(h);
    }
    reference_box
        .map(|rect| rect_values(rect).map(f32::to_bits))
        .hash(h);
}

fn hash_floats<const N: usize, H: Hasher>(values: [f32; N], h: &mut H) {
    values.map(f32::to_bits).hash(h);
}

fn hash_shadow<H: Hasher>(shadow: Shadow, h: &mut H) {
    let Shadow {
        dx,
        dy,
        blur,
        spread,
        color,
        inset,
    } = shadow;
    hash_floats([dx, dy, blur, spread], h);
    (color, inset).hash(h);
}

fn hash_filter<H: Hasher>(f: FilterFn, h: &mut H) {
    std::mem::discriminant(&f).hash(h);
    match filter_value(f) {
        FilterValue::One(v) => v.to_bits().hash(h),
        FilterValue::Shadow(shadow) => hash_shadow(shadow, h),
    }
}

fn hash_gradient<H: Hasher>(g: &Gradient, h: &mut H) {
    let Gradient {
        kind,
        stops,
        repeating,
        center_px,
    } = g;
    std::mem::discriminant(kind).hash(h);
    match *kind {
        GradientKind::Linear { angle_deg } => hash_floats([angle_deg], h),
        GradientKind::Radial { cx, cy, radius } => hash_floats([cx, cy, radius], h),
        GradientKind::Conic { cx, cy, from_deg } => hash_floats([cx, cy, from_deg], h),
    }
    stops.len().hash(h);
    for &(at, color) in stops {
        (at.to_bits(), color).hash(h);
    }
    repeating.hash(h);
    hash_floats([center_px.0, center_px.1], h);
}

fn hash_clip<H: Hasher>(clip: &ClipPath, h: &mut H) {
    let coord = |c: ClipCoord, h: &mut H| {
        let ClipCoord { value, percent } = c;
        (value.to_bits(), percent).hash(h);
    };
    std::mem::discriminant(clip).hash(h);
    match clip {
        &ClipPath::Inset {
            top,
            right,
            bottom,
            left,
            radius,
        } => {
            for c in [top, right, bottom, left] {
                coord(c, h);
            }
            radius.to_bits().hash(h);
        }
        &ClipPath::Circle { radius, cx, cy } => {
            for c in [radius, cx, cy] {
                coord(c, h);
            }
        }
        &ClipPath::Ellipse { rx, ry, cx, cy } => {
            for c in [rx, ry, cx, cy] {
                coord(c, h);
            }
        }
        ClipPath::Polygon(points) | ClipPath::EvenOddPolygon(points) => {
            points.len().hash(h);
            for &(x, y) in points {
                coord(x, h);
                coord(y, h);
            }
        }
        &ClipPath::PageRect { x, y, w, h: height } => hash_floats([x, y, w, height], h),
    }
}

#[cfg(test)]
mod tests;
