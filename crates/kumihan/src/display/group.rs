//! 効果を 1 度に掛けるまとまり。ページは項目の列を平らに持ち、まとまりは項目の番号の範囲の
//! 表で持つ。範囲は入れ子か、離れているかのどちらかで、始まりの番号の順、同じ始まりなら外側が先。

use super::{
    move_page_clip_path, union_rect, BlendMode, ClipPath, DisplayItem, FilterFn, Gradient,
    ImageHandle, Item, Items, Rect,
};
use crate::Transform;
use std::ops::Range;
use std::sync::Arc;

/// まとまりの入れ子の段の上限。これより深い物は作らない。
pub(super) const MAX_GROUP_DEPTH: usize = 8;
/// 1 ページのまとまりの数の上限。描画器が作る層の数の上限と同じ。
const MAX_GROUPS: usize = 1024;

/// The effects a [`Layer`] applies to what is drawn in it, as a whole: first
/// `filter`, then `clip`, then `mask`, then `opacity`, then `blend_mode` onto
/// what is under it.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct GroupEffects {
    /// From 0 to 1; 1 leaves the layer as it is.
    pub opacity: f32,
    /// `filter` functions, applied in order. Their lengths are in page units.
    pub filter: Vec<FilterFn>,
    /// `clip-path`, resolved against [`Layer::frame`]. An `overflow` clip is
    /// given here too.
    pub clip: Option<ClipPath>,
    /// `mask` gradient, stretched over [`Layer::frame`].
    pub mask: Option<Gradient>,
    /// `mask-image`, stretched over [`Layer::frame`].
    pub mask_image: Option<ImageHandle>,
    /// `mask-mode: luminance`: the masks hide by their brightness as well as
    /// by their alpha. `false` hides by alpha alone, as
    /// [`DisplayEffects::mask_luminance`](crate::DisplayEffects::mask_luminance)
    /// does for an item.
    pub mask_luminance: bool,
    /// `mix-blend-mode`, when not `normal`. The layer is mixed with what the
    /// layer around it (or the page) already holds at each place; where that
    /// is nothing, the colors stay as they are.
    pub blend_mode: Option<BlendMode>,
    /// The layer is drawn by itself even with no other effect, so that the
    /// blending inside it does not reach what is under it.
    pub isolate: bool,
}

impl Default for GroupEffects {
    fn default() -> Self {
        Self {
            opacity: 1.0,
            filter: Vec::new(),
            clip: None,
            mask: None,
            mask_image: None,
            mask_luminance: false,
            blend_mode: None,
            isolate: false,
        }
    }
}

impl GroupEffects {
    /// How far past the items the filters can draw, in page units.
    fn reach(&self) -> f32 {
        self.filter
            .iter()
            .map(|filter| match filter {
                FilterFn::Blur(radius) => 2.0 * radius.abs(),
                FilterFn::DropShadow(s) => {
                    s.dx.abs().max(s.dy.abs()) + 2.0 * (s.blur.abs() + s.spread.abs())
                }
                _ => 0.0,
            })
            .sum()
    }
}

/// The start of a group of items that is drawn by itself and then put on the
/// page with [effects](Layer::effects); it ends at the matching
/// [`Item::PopLayer`]. Layers nest.
///
/// An item's own [effects](Item::effects) apply when that item is drawn into
/// the layer; the effects of the layer apply once to the result. Neither is
/// repeated in the other.
///
/// A renderer may bound how deep it makes layers, and draw a deeper one
/// without its effects.
///
/// A renderer that takes no notice of [`Item::PushLayer`] draws the items
/// without the effects of the group.
#[derive(Debug, Clone, Copy)]
pub struct Layer<'a> {
    bounds: Rect,
    // ほかは表から引く。`Item` を大きくしないため。
    group: &'a EffectGroup,
}

impl<'a> Layer<'a> {
    /// The rectangle, in page units, that drawing the layer can change: the
    /// [paint bounds](Item::paint_bounds) of the items in it and what the
    /// filters spread past them.
    ///
    /// It covers the whole page also when the layer is read for a window with
    /// [`Page::items_in`](crate::Page::items_in): it is not cut to the window.
    /// A renderer that draws a page in pieces and starts the layer at the same
    /// place in each gets the same blur in all of them.
    pub fn bounds(&self) -> Rect {
        self.bounds
    }

    /// The box the clip and the masks are resolved against, before
    /// [`Layer::transform`].
    pub fn frame(&self) -> Rect {
        self.group.frame
    }

    /// The transform of the box, in page coordinates. The items in the layer
    /// carry their own transforms; this one is for the clip and the masks.
    pub fn transform(&self) -> Option<Transform> {
        self.group.matrix
    }

    /// The effects applied to the layer.
    pub fn effects(&self) -> &'a GroupEffects {
        &self.group.effects
    }
}

/// 1 つのまとまり。
#[derive(Debug, Clone)]
pub(crate) struct EffectGroup {
    /// まとまりに入る項目の番号（半開）。
    items: Range<u32>,
    frame: Rect,
    matrix: Option<Transform>,
    effects: Arc<GroupEffects>,
}

/// まとまりの表。ページに 1 つも無いあいだは確保しない。
pub(crate) type Groups = Option<Box<Vec<EffectGroup>>>;

/// `items` の範囲 `range` のまとまりを足す。ほかのまとまりと一部だけ重なる範囲、空の範囲、
/// 深すぎる入れ子は断る。
pub(super) fn add(
    groups: &mut Groups,
    len: usize,
    range: Range<usize>,
    frame: Rect,
    matrix: Option<Transform>,
    effects: GroupEffects,
) -> Result<(), &'static str> {
    if range.start >= range.end || range.end > len {
        return Err("the range of a layer must be inside the items and not empty");
    }
    let (start, end) = (
        u32::try_from(range.start).map_err(|_| "too many items")?,
        u32::try_from(range.end).map_err(|_| "too many items")?,
    );
    let table = groups.get_or_insert_with(Box::default);
    // 足すたびに表を全部見るので、数の上限が無いと足す側が数の 2 乗になる。
    if table.len() >= MAX_GROUPS {
        return Err("too many layers on the page");
    }
    let mut depth = 1;
    for other in table.iter() {
        let (a, b) = (other.items.start, other.items.end);
        let disjoint = end <= a || b <= start;
        let inside = a <= start && end <= b;
        let around = start <= a && b <= end;
        if !(disjoint || inside || around) {
            return Err("layers must nest or stay apart");
        }
        depth += usize::from(inside);
    }
    if depth > MAX_GROUP_DEPTH {
        return Err("layers are nested too deep");
    }
    // 外側が先。同じ範囲なら、先に足した方を外側にする。
    let at = table.partition_point(|g| {
        g.items.start < start || (g.items.start == start && g.items.end >= end)
    });
    table.insert(
        at,
        EffectGroup {
            items: start..end,
            frame,
            matrix,
            effects: Arc::new(effects),
        },
    );
    Ok(())
}

/// 項目を `kept` に残った物だけにしたあとの番号に直し、空になったまとまりを捨てる。
/// `kept[i]` は、もとの `i` 番目より前に残った項目の数（長さは項目の数 + 1）。
pub(super) fn renumber(groups: &mut Groups, kept: &[u32]) {
    let Some(table) = groups else {
        return;
    };
    let new = |i: u32| kept.get(i as usize).copied().unwrap_or(0);
    for group in table.iter_mut() {
        group.items = new(group.items.start)..new(group.items.end);
    }
    table.retain(|g| !g.items.is_empty());
    if table.is_empty() {
        *groups = None;
    }
}

/// 番号 `at` に項目を 1 つ差し込む前に呼ぶ。差し込む項目は、今 `at` にある項目を含むまとまりに
/// 入る（その項目のすぐ下に敷く矩形が、同じ効果を受けるように）。末尾に差し込む項目は外に置く。
pub(super) fn inserted(groups: &mut Groups, at: usize) {
    let Some(table) = groups else {
        return;
    };
    let at = u32::try_from(at).unwrap_or(u32::MAX);
    for group in table.iter_mut() {
        if group.items.start > at {
            group.items = group.items.start + 1..group.items.end + 1;
        } else if group.items.end > at {
            group.items.end += 1;
        }
    }
}

/// どのまとまりにも入らない項目を、番号 `at` の項目の下に差し込む前に呼び、差し込む番号を返す。
/// その項目がまとまりの中にあれば、いちばん外のまとまりの前になる。
pub(super) fn inserted_outside(groups: &mut Groups, at: usize) -> usize {
    let Some(table) = groups else {
        return at;
    };
    let here = u32::try_from(at).unwrap_or(u32::MAX);
    let start = table
        .iter()
        .filter(|g| g.items.contains(&here))
        .map(|g| g.items.start)
        .min()
        .unwrap_or(here);
    for group in table.iter_mut() {
        if group.items.start >= start {
            group.items = group.items.start + 1..group.items.end + 1;
        }
    }
    start as usize
}

/// 先頭に項目を 1 つ足す前に呼ぶ。その項目はどのまとまりにも入らない。
pub(super) fn shift_all(groups: &mut Groups) {
    for group in groups.iter_mut().flat_map(|table| table.iter_mut()) {
        group.items = group.items.start + 1..group.items.end + 1;
    }
}

/// `other` のまとまりを、項目を `offset` 個持つページの後ろに足す。
pub(super) fn append(groups: &mut Groups, other: Groups, offset: usize) {
    let Some(other) = other else {
        return;
    };
    let offset = u32::try_from(offset).unwrap_or(u32::MAX);
    let table = groups.get_or_insert_with(Box::default);
    table.extend(other.into_iter().map(|mut group| {
        group.items =
            group.items.start.saturating_add(offset)..group.items.end.saturating_add(offset);
        group
    }));
}

/// 番号 `from` から後ろの項目のまとまりを、拡大率 `scale` と移動 (`dx`, `dy`) で動かす。
pub(super) fn place(groups: &mut Groups, from: usize, scale: f32, dx: f32, dy: f32) {
    let Some(table) = groups else {
        return;
    };
    for group in table.iter_mut() {
        if (group.items.start as usize) < from {
            // ずらす所をまたぐまとまりは、枠をどちらに合わせるか決まらない。
            debug_assert!(group.items.end as usize <= from);
            continue;
        }
        let f = group.frame;
        group.frame = Rect::new(
            f.x * scale + dx,
            f.y * scale + dy,
            f.width * scale,
            f.height * scale,
        );
        if let Some(Transform([a, b, c, d, e, f])) = &mut group.matrix {
            // ページを写してから行列を掛けた形が、掛けてから写した形と同じになるように直す。
            *e = *e * scale + dx - (*a * dx + *c * dy);
            *f = *f * scale + dy - (*b * dx + *d * dy);
        }
        let effects = &group.effects;
        let lengths = scale != 1.0 && !effects.filter.is_empty();
        let page_clip = matches!(effects.clip, Some(ClipPath::PageRect { .. }));
        if lengths || page_clip {
            let effects = Arc::make_mut(&mut group.effects);
            move_page_clip_path(&mut effects.clip, scale, dx, dy);
            for filter in &mut effects.filter {
                match filter {
                    FilterFn::Blur(radius) => *radius *= scale,
                    FilterFn::DropShadow(s) => {
                        s.dx *= scale;
                        s.dy *= scale;
                        s.blur *= scale;
                        s.spread *= scale;
                    }
                    _ => {}
                }
            }
        }
    }
}

/// まとまりのあるページの項目を、`PushLayer`・`PopLayer` を挟んで並べる。`within` があれば、
/// それに掛かる項目と、その項目を含むまとまりだけにする。
pub(super) fn listed<'a>(
    items: &'a [DisplayItem],
    groups: &'a [EffectGroup],
    within: Option<Rect>,
) -> Vec<Item<'a>> {
    let mut out = Vec::new();
    let mut next = 0;
    let covered = covered(items, groups);
    walk(
        items,
        (groups, &covered),
        &mut next,
        0..items.len(),
        within,
        &mut out,
    );
    out
}

fn walk<'a>(
    items: &'a [DisplayItem],
    (groups, covers): (&'a [EffectGroup], &[Rect]),
    next: &mut usize,
    range: Range<usize>,
    within: Option<Rect>,
    out: &mut Vec<Item<'a>>,
) {
    let mut at = range.start;
    while at < range.end {
        let group = groups.get(*next);
        match group {
            Some(group) if group.items.start as usize <= at => {
                *next += 1;
                let end = (group.items.end as usize).min(range.end);
                let reach = group.effects.reach();
                let bounds = grown(covers[*next - 1], reach);
                // このまとまりのフィルターは、中の項目を矩形の中まで広げうる。
                let within = within.map(|rect| grown(rect, reach));
                let opened = out.len();
                out.push(Item::PushLayer(Layer { bounds, group }));
                walk(items, (groups, covers), next, at..end, within, out);
                if out.len() == opened + 1 {
                    out.pop();
                } else {
                    out.push(Item::PopLayer);
                }
                at = end;
            }
            _ => {
                let end = group.map_or(range.end, |g| (g.items.start as usize).min(range.end));
                out.extend(Items::flat(&items[at..end], within));
                at = end;
            }
        }
    }
}

/// まとまりごとの、中の項目の描きうる範囲（そのまとまり自身のフィルターの広がりは足さない）。
/// 内側のまとまりの広がりは段ごとに重ねる。どの項目も 1 回だけ読む。
fn covered(items: &[DisplayItem], groups: &[EffectGroup]) -> Vec<Rect> {
    let mut covers = vec![Rect::new(0.0, 0.0, 0.0, 0.0); groups.len()];
    let mut next = 0;
    while next < groups.len() {
        (_, next) = cover(items, groups, next, &mut covers);
    }
    covers
}

/// `at` 番目のまとまりの範囲を `covers` に入れ、その範囲と、次のまとまりの番号を返す。
/// 深さは [`MAX_GROUP_DEPTH`] までなので、呼び合いも同じ深さで止まる。
fn cover(
    items: &[DisplayItem],
    groups: &[EffectGroup],
    at: usize,
    covers: &mut [Rect],
) -> (Option<Rect>, usize) {
    let own = |from: u32, to: u32| {
        items
            .get(from as usize..to as usize)
            .unwrap_or(&[])
            .iter()
            .map(DisplayItem::paint_bounds)
            .reduce(union_rect)
    };
    let join = |a: Option<Rect>, b: Option<Rect>| match (a, b) {
        (Some(a), Some(b)) => Some(union_rect(a, b)),
        (a, b) => a.or(b),
    };
    let range = groups[at].items.clone();
    let mut bounds = None;
    let mut from = range.start;
    let mut next = at + 1;
    while let Some(child) = groups.get(next).filter(|g| g.items.start < range.end) {
        bounds = join(bounds, own(from, child.items.start));
        from = child.items.end;
        let reach = child.effects.reach();
        let inner;
        (inner, next) = cover(items, groups, next, covers);
        bounds = join(bounds, inner.map(|rect| grown(rect, reach)));
    }
    bounds = join(bounds, own(from, range.end));
    covers[at] = bounds.unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0));
    (bounds, next)
}

fn grown(rect: Rect, by: f32) -> Rect {
    if by > 0.0 {
        Rect::new(
            rect.x - by,
            rect.y - by,
            rect.width + by * 2.0,
            rect.height + by * 2.0,
        )
    } else {
        rect
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_put_under_another_joins_its_groups() {
        let mut groups = None;
        let frame = Rect::new(0.0, 0.0, 1.0, 1.0);
        for range in [1..3, 1..2, 0..1] {
            add(&mut groups, 4, range, frame, None, GroupEffects::default()).unwrap();
        }
        inserted(&mut groups, 1);
        let ranges: Vec<_> = groups
            .iter()
            .flat_map(|t| t.iter())
            .map(|g| g.items.clone())
            .collect();
        assert!(ranges.contains(&(1..4)), "{ranges:?}");
        assert!(ranges.contains(&(1..3)), "{ranges:?}");
        assert!(ranges.contains(&(0..1)), "{ranges:?}");
    }

    #[test]
    fn an_item_laid_under_the_page_stays_out_of_its_groups() {
        let mut groups = None;
        let frame = Rect::new(0.0, 0.0, 1.0, 1.0);
        add(&mut groups, 2, 0..2, frame, None, GroupEffects::default()).unwrap();
        shift_all(&mut groups);
        let ranges: Vec<_> = groups
            .iter()
            .flat_map(|t| t.iter())
            .map(|g| g.items.clone())
            .collect();
        assert_eq!(ranges.first(), Some(&(1..3)));
        assert_eq!(ranges.len(), 1);
    }

    #[test]
    fn an_item_put_outside_goes_before_the_outermost_group() {
        let mut groups = None;
        let frame = Rect::new(0.0, 0.0, 1.0, 1.0);
        for range in [1..4, 2..3] {
            add(&mut groups, 5, range, frame, None, GroupEffects::default()).unwrap();
        }
        assert_eq!(inserted_outside(&mut groups, 2), 1);
        let starts: Vec<_> = groups
            .iter()
            .flat_map(|t| t.iter())
            .map(|g| g.items.start)
            .collect();
        assert_eq!(starts, [2, 3]);
        // 末尾と、まとまりの外の番号はそのまま。
        assert_eq!(inserted_outside(&mut groups, 6), 6);
        assert_eq!(inserted_outside(&mut groups, 0), 0);
    }
}
