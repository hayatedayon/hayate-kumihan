//! 整形の呼び出しをまたぐ所の約物の詰め。
//!
//! 約物の詰めは整形の呼び出しの中の字形の列に掛かるので、要素の境などで呼び出しが分かれると、境の前後の
//! 2 字は組にならない。境ごとに、前の呼び出しの末の字と次の呼び出しの頭の字を組にして掛け直す。

use super::shaper::narrowed_by_font;
use super::{narrowed_pair, yakumono_pair, Item, RunStyle, Shaper};
use crate::css::ComputedStyle;
use crate::html::{ElemId, ElemTable};

#[cfg(test)]
thread_local! {
    /// 境の前後の字を探して見た項目と字形の数の合計（テストだけ）。
    pub(super) static SEAM_VISITED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// 境の字を探して 1 つ見たことを数える（テストだけ）。
fn visited() {
    #[cfg(test)]
    SEAM_VISITED.with(|v| v.set(v.get() + 1));
}

/// 字を組んだ指定のうち、詰めに効く分。
#[derive(Clone, Copy)]
pub(super) struct Trim {
    trim: bool,
    by_font_upright: bool,
    by_font_sideways: bool,
    spacing: f32,
    baseline: f32,
}

impl Trim {
    pub(super) fn of(style: &RunStyle, vertical: bool) -> Self {
        Self {
            trim: style.shape.spacing_trim,
            by_font_upright: narrowed_by_font(&style.shape, vertical),
            by_font_sideways: narrowed_by_font(&style.shape, false),
            spacing: style.shape.letter_spacing,
            baseline: style.shape.baseline_shift,
        }
    }
}

/// 直前に本文の項目を足した所。
#[derive(Clone, Copy)]
pub(super) struct Tail {
    /// 足し終えたときの項目の数。ほかの項目が後ろに足されていたら、組にしない。
    len: usize,
    elem: ElemId,
    trim: Trim,
    /// 要素の辺を見ずに組にしない（辺のある生成内容）。
    edged: bool,
}

/// 行内の向きの辺に、余白・枠・詰めがあるか。
pub(super) fn has_inline_edge(style: &ComputedStyle, vertical: bool) -> bool {
    let (margins, sides) = if vertical {
        ([style.margin_top, style.margin_bottom], [0, 2])
    } else {
        ([style.margin_left, style.margin_right], [3, 1])
    };
    margins.iter().any(|&m| m != 0.0)
        || sides
            .iter()
            .any(|&i| style.padding_sides[i] > 0.0 || style.border_widths[i] > 0.0)
}

/// 項目の境の前後を組にする。
pub(super) struct Seam<'a> {
    pub(super) vertical: bool,
    pub(super) elems: &'a ElemTable,
}

impl Seam<'_> {
    /// `items[from..]` を `elem` の字として足した直後に呼ぶ。直前の項目も本文の字なら、境の 2 字を
    /// 組にする。`edged` は、要素の指定でなく生成内容の指定に辺があるとき。`edge` は要素の指定に辺が
    /// あるかを返す。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn join(
        &self,
        tail: &mut Option<Tail>,
        shaper: &mut Shaper,
        items: &mut [Item],
        from: usize,
        elem: ElemId,
        trim: Trim,
        edged: bool,
        mut edge: impl FnMut(ElemId) -> bool,
    ) {
        if items.len() <= from {
            return;
        }
        if let Some(before) = tail.filter(|t| t.len == from && !t.edged && !edged) {
            // 分ける位置の印や送りの無い字だけなら、直前の字は変わらない。辺があれば、間に辺がある。
            if items[from..].iter().all(is_invisible) {
                *tail = (!self.crosses_an_edge(before.elem, elem, &mut edge)).then_some(Tail {
                    len: items.len(),
                    ..before
                });
                return;
            }
            self.tighten(shaper, items, from, before, trim, elem, &mut edge);
        }
        *tail = Some(Tail {
            len: items.len(),
            elem,
            trim,
            edged,
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn tighten(
        &self,
        shaper: &mut Shaper,
        items: &mut [Item],
        from: usize,
        before: Tail,
        after: Trim,
        elem: ElemId,
        edge: &mut impl FnMut(ElemId) -> bool,
    ) {
        let elems = self;
        narrow(
            shaper,
            items,
            from,
            before.trim,
            after,
            self.vertical,
            || elems.crosses_an_edge(before.elem, elem, edge),
        );
    }

    /// 2 つの要素の字の間に、余白・枠・詰めのある要素の辺があるか。共通の祖先の辺は、間に無い。
    fn crosses_an_edge(&self, a: ElemId, b: ElemId, edge: &mut impl FnMut(ElemId) -> bool) -> bool {
        // 深い方を同じ深さまで上げてから、両方を親へたどる。出会う前に通る要素が、間の辺を持ちうる。
        let depth = |id| std::iter::successors(Some(id), |&id| self.elems.parent(id)).count();
        let (mut a, mut b) = (Some(a), Some(b));
        let (mut deep_a, mut deep_b) = (a.map_or(0, depth), b.map_or(0, depth));
        while a != b {
            let (id, depth) = if deep_a >= deep_b {
                (&mut a, &mut deep_a)
            } else {
                (&mut b, &mut deep_b)
            };
            let Some(at) = *id else {
                return false;
            };
            if edge(at) {
                return true;
            }
            *id = self.elems.parent(at);
            *depth -= 1;
        }
        false
    }
}

/// 字の無い項目か、送りの無い字だけの項目。
fn is_invisible(item: &Item) -> bool {
    match item {
        Item::Hyphen { active, .. } => !active,
        Item::Glyph(g) => g.advance <= 0.0,
        _ => false,
    }
}

/// `items[..from]` の末の字と `items[from..]` の頭の字を組にして詰める。分ける位置の印と送りの無い字は、
/// 無いものとして越える。`crosses` は、組になる 2 字の間に要素の辺があるかを返す。
pub(super) fn narrow(
    shaper: &mut Shaper,
    items: &mut [Item],
    from: usize,
    before: Trim,
    after: Trim,
    vertical: bool,
    mut crosses: impl FnMut() -> bool,
) {
    if !before.trim || before.baseline != after.baseline {
        return;
    }
    let (head, rest) = items.split_at_mut(from);
    let Some(next) = rest
        .iter()
        .map_while(|item| match item {
            Item::Glyph(g) => Some(std::slice::from_ref(g)),
            Item::Hyphen { active: false, .. } => Some(&[][..]),
            Item::Sideways(glyphs) => Some(glyphs.as_slice()),
            _ => None,
        })
        .flatten()
        .inspect(|_| visited())
        .find(|g| g.advance > 0.0)
    else {
        return;
    };
    // 前の呼び出しの末の字と、その後ろに付いた記号。
    let mut start = head.len();
    let mut sideways = false;
    let found = loop {
        let Some(at) = start.checked_sub(1) else {
            return;
        };
        start = at;
        visited();
        match &head[at] {
            Item::Glyph(g) if g.advance > 0.0 => break g,
            Item::Glyph(_) | Item::Hyphen { active: false, .. } => {}
            Item::Sideways(glyphs) => {
                sideways = true;
                match glyphs.iter().rev().find(|g| g.advance > 0.0) {
                    Some(g) => break g,
                    None => return,
                }
            }
            _ => return,
        }
    };
    if !yakumono_pair(found.ch, next.ch) || crosses() {
        return;
    }
    let upright = vertical && !sideways && !found.rotated_in_vertical();
    let by_font = if vertical && !sideways {
        before.by_font_upright
    } else {
        before.by_font_sideways
    };
    let front = |g: &super::Glyph| shaper.ink_in_front(g, upright);
    let Some((advance, back)) =
        narrowed_pair(found, next, before.spacing, after.spacing, by_font, front)
    else {
        return;
    };
    // 末の前進幅のある字形を狭める。記号のずれは親の字の後ろから測るので、後ろの記号は詰めた分を
    // 送る向きの成分に戻す。
    let axis = usize::from(upright);
    let mut seen = false;
    for item in head[start..].iter_mut().rev() {
        let glyphs = match item {
            Item::Glyph(g) => std::slice::from_mut(g),
            Item::Sideways(glyphs) => glyphs.as_mut_slice(),
            _ => continue,
        };
        for g in glyphs.iter_mut().rev() {
            if seen {
                return;
            }
            if g.advance > 0.0 {
                g.advance = advance;
                seen = true;
            } else {
                g.offset[axis] = g.offset[axis].saturating_add(back);
            }
        }
    }
}
