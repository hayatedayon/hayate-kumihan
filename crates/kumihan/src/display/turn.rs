//! ページを丸ごと 90 度回す、左右を反転する。
//!
//! 項目が持つ幾何の値（矩形、角の丸み、影のずれ、グラデーションの向き、切り抜きの形、
//! `transform`、字と一緒に描く四角の字の位置）を全部同じ変換に通す。次の欄は変えないので、
//! 画像や左右の反転をページの組版から使うには、先にここを扱う。
//!
//! - 画像の画素と `mask-image` の画素、`ImagePlacement` の元の大きさ、`ImageMeta` の `crop`。
//! - 字形の `offset`（左右の反転では、字の枠の中での墨の寄りが反対にならない）。
//! - `Page::flow_used`（スクロールの帯をつなぐ長さ。回すのは帯につないだ後のページにする）。

use std::collections::HashMap;
use std::sync::Arc;

use super::view::Entry;
use super::{
    ClipCoord, ClipPath, DisplayEffects, DisplayItem, FilterFn, FlowDirection, Gradient,
    GradientKind, LineBox, Page, PageFlow, Rect, RectMark, Shadow, Transform, LINE_REVERSED,
    LINE_VERTICAL, SIDEWAYS, TURNED,
};

/// ページの回し方。
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PageTurn {
    /// 右へ 90 度（時計回り）。ページの幅と高さが入れ替わる。
    Right,
    /// 左へ 90 度（反時計回り）。ページの幅と高さが入れ替わる。
    Left,
    /// 左右を反転する。字の形は反転せず、置く場所だけを移す。
    Mirror,
}

impl PageTurn {
    /// 長さと向きを持つ量を回す。
    pub(super) fn vector(self, x: f32, y: f32) -> (f32, f32) {
        match self {
            PageTurn::Right => (-y, x),
            PageTurn::Left => (y, -x),
            PageTurn::Mirror => (-x, y),
        }
    }

    fn inverse(self) -> Self {
        match self {
            PageTurn::Right => PageTurn::Left,
            PageTurn::Left => PageTurn::Right,
            PageTurn::Mirror => PageTurn::Mirror,
        }
    }

    /// 読み進む向きや、行の進む向きを回す。
    fn flow(self, direction: FlowDirection) -> FlowDirection {
        use FlowDirection::{BottomToTop, LeftToRight, RightToLeft, TopToBottom};
        let (x, y) = match direction {
            LeftToRight => (1.0, 0.0),
            RightToLeft => (-1.0, 0.0),
            TopToBottom => (0.0, 1.0),
            BottomToTop => (0.0, -1.0),
        };
        let (x, y) = self.vector(x, y);
        if x > 0.5 {
            LeftToRight
        } else if x < -0.5 {
            RightToLeft
        } else if y > 0.5 {
            TopToBottom
        } else {
            BottomToTop
        }
    }

    fn size(self, width: f32, height: f32) -> (f32, f32) {
        match self {
            PageTurn::Mirror => (width, height),
            _ => (height, width),
        }
    }

    /// 大きさ `width` x `height` の箱の中の矩形を、回した箱の中の矩形にする。
    pub(super) fn rect(self, r: Rect, width: f32, height: f32) -> Rect {
        match self {
            PageTurn::Right => Rect::new(height - r.y - r.height, r.x, r.height, r.width),
            PageTurn::Left => Rect::new(r.y, width - r.x - r.width, r.height, r.width),
            PageTurn::Mirror => Rect::new(width - r.x - r.width, r.y, r.width, r.height),
        }
    }

    /// 左上・右上・右下・左下の順の値を、回した箱の順にする。
    fn corners(self, [tl, tr, br, bl]: [f32; 4]) -> [f32; 4] {
        match self {
            PageTurn::Right => [bl, tl, tr, br],
            PageTurn::Left => [tr, br, bl, tl],
            PageTurn::Mirror => [tr, tl, bl, br],
        }
    }

    /// 要素の箱（`width` x `height`）の左上を原点にした行列を、回した箱の左上を原点にした
    /// 行列にする（`T·M·T⁻¹`）。
    fn matrix(
        self,
        Transform([a, b, c, d, e, f]): Transform,
        width: f32,
        height: f32,
    ) -> Transform {
        let linear = |x: f32, y: f32| (a * x + c * y, b * x + d * y);
        let turned = |x: f32, y: f32| {
            let (x, y) = self.inverse().vector(x, y);
            let (x, y) = linear(x, y);
            self.vector(x, y)
        };
        let (a2, b2) = turned(1.0, 0.0);
        let (c2, d2) = turned(0.0, 1.0);
        // 元の左上が、回した箱の左上から見てどこに来るか。
        let (dx, dy) = match self {
            PageTurn::Right => (height, 0.0),
            PageTurn::Left => (0.0, width),
            PageTurn::Mirror => (width, 0.0),
        };
        let (e2, f2) = self.vector(e, f);
        Transform([
            a2,
            b2,
            c2,
            d2,
            e2 + dx - (a2 * dx + c2 * dy),
            f2 + dy - (b2 * dx + d2 * dy),
        ])
    }

    fn shadow(self, shadow: &mut Shadow) {
        (shadow.dx, shadow.dy) = self.vector(shadow.dx, shadow.dy);
    }

    fn gradient(self, gradient: &mut Gradient) {
        // 位置は箱に対する割合。
        let point = |x: f32, y: f32| match self {
            PageTurn::Right => (1.0 - y, x),
            PageTurn::Left => (y, 1.0 - x),
            PageTurn::Mirror => (1.0 - x, y),
        };
        let angle = |deg: f32| match self {
            PageTurn::Right => deg + 90.0,
            PageTurn::Left => deg - 90.0,
            PageTurn::Mirror => -deg,
        };
        match &mut gradient.kind {
            GradientKind::Linear { angle_deg } => *angle_deg = angle(*angle_deg),
            GradientKind::Radial { cx, cy, .. } => (*cx, *cy) = point(*cx, *cy),
            GradientKind::Conic { cx, cy, from_deg } => {
                (*cx, *cy) = point(*cx, *cy);
                *from_deg = angle(*from_deg);
                // 反転すると色が逆回りになるので、色の並びも逆にする。
                if self == PageTurn::Mirror {
                    gradient.stops.reverse();
                    for stop in &mut gradient.stops {
                        stop.0 = 1.0 - stop.0;
                    }
                }
            }
        }
    }

    /// `width` x `height` の箱に重ねる切り抜きの形を回す。`page` はページの大きさ。
    fn clip(self, clip: &mut ClipPath, (width, height): (f32, f32), page: (f32, f32)) {
        // 反対の辺から測った位置。
        let from_end = |c: ClipCoord, side: f32| ClipCoord {
            value: if c.percent { 100.0 } else { side } - c.value,
            percent: c.percent,
        };
        let point = |x: ClipCoord, y: ClipCoord| match self {
            PageTurn::Right => (from_end(y, height), x),
            PageTurn::Left => (y, from_end(x, width)),
            PageTurn::Mirror => (from_end(x, width), y),
        };
        match clip {
            ClipPath::Inset {
                top,
                right,
                bottom,
                left,
                ..
            } => {
                (*top, *right, *bottom, *left) = match self {
                    PageTurn::Right => (*left, *top, *right, *bottom),
                    PageTurn::Left => (*right, *bottom, *left, *top),
                    PageTurn::Mirror => (*top, *left, *bottom, *right),
                };
            }
            ClipPath::Circle { cx, cy, .. } => (*cx, *cy) = point(*cx, *cy),
            ClipPath::Ellipse { rx, ry, cx, cy } => {
                (*cx, *cy) = point(*cx, *cy);
                if self != PageTurn::Mirror {
                    std::mem::swap(rx, ry);
                }
            }
            ClipPath::Polygon(points) | ClipPath::EvenOddPolygon(points) => {
                for (x, y) in points {
                    (*x, *y) = point(*x, *y);
                }
            }
            ClipPath::PageRect { x, y, w, h } => {
                let r = self.rect(Rect::new(*x, *y, *w, *h), page.0, page.1);
                (*x, *y, *w, *h) = (r.x, r.y, r.width, r.height);
            }
        }
    }

    /// `size` は `transform` の原点を取る箱、`clip` は切り抜きを当てる箱の大きさ。
    fn effects(
        self,
        effects: &mut DisplayEffects,
        size: (f32, f32),
        clip_size: (f32, f32),
        page: (f32, f32),
    ) {
        for shadow in &mut effects.shadow {
            self.shadow(shadow);
        }
        for filter in effects
            .filter
            .iter_mut()
            .chain(&mut effects.backdrop_filter)
        {
            if let FilterFn::DropShadow(shadow) = filter {
                self.shadow(shadow);
            }
        }
        if let Some(matrix) = &mut effects.transform {
            *matrix = self.matrix(*matrix, size.0, size.1);
        }
        // 切り抜きは、基準の箱があればその大きさで回す。
        let clip_size = effects
            .reference_box
            .map_or(clip_size, |r| (r.width, r.height));
        if let Some(clip) = &mut effects.clip {
            self.clip(clip, clip_size, page);
        }
        if let Some(r) = &mut effects.reference_box {
            *r = self.rect(*r, size.0, size.1);
        }
        // 敷き詰めは両方の向きに並ぶので、1 枚を回せば残りもそろう。
        if let Some(tile) = &mut effects.tile {
            tile.rect = self.rect(tile.rect, size.0, size.1);
            if self != PageTurn::Mirror {
                std::mem::swap(&mut tile.step_x, &mut tile.step_y);
            }
        }
        for gradient in [&mut effects.mask, &mut effects.gradient]
            .into_iter()
            .flatten()
        {
            self.gradient(gradient);
        }
    }

    fn line(self, line: &mut LineBox, page: (f32, f32)) {
        let direction = self.flow(line.inline_direction());
        line.rect = self.rect(line.rect, page.0, page.1);
        line.text = self.rect(line.text, page.0, page.1);
        line.flags &= !(LINE_VERTICAL | LINE_REVERSED);
        if direction.is_vertical() {
            line.flags |= LINE_VERTICAL;
        }
        if direction.is_reversed() {
            line.flags |= LINE_REVERSED;
        }
    }
}

/// 飾りが箱の大きさで変わるか。割合でない長さは、反対の辺から測り直すときに箱の大きさを使う。
fn depends_on_size(effects: &DisplayEffects) -> bool {
    let length = |c: &ClipCoord| !c.percent;
    effects.transform.is_some()
        || effects.tile.is_some()
        || effects.reference_box.is_some()
        || match &effects.clip {
            None | Some(ClipPath::Inset { .. } | ClipPath::PageRect { .. }) => false,
            Some(ClipPath::Circle { cx, cy, .. } | ClipPath::Ellipse { cx, cy, .. }) => {
                length(cx) || length(cy)
            }
            Some(ClipPath::Polygon(points) | ClipPath::EvenOddPolygon(points)) => {
                points.iter().any(|(x, y)| length(x) || length(y))
            }
        }
}

/// 回した飾り。同じ飾りを持つ項目は、回した後も 1 つを分け合う。大きさで変わる飾りは、大きさも
/// 鍵にする。鍵の番地が使い回されないように、元の飾りも持つ。
type Turned = HashMap<(usize, Option<[u32; 4]>), (Arc<DisplayEffects>, Arc<DisplayEffects>)>;

fn turn_effects(
    turn: PageTurn,
    effects: &mut Option<Arc<DisplayEffects>>,
    size: (f32, f32),
    clip_size: (f32, f32),
    page: (f32, f32),
    done: &mut Turned,
) {
    let Some(from) = effects.take() else {
        return;
    };
    let key = (
        Arc::as_ptr(&from) as usize,
        depends_on_size(&from)
            .then(|| [size.0, size.1, clip_size.0, clip_size.1].map(f32::to_bits)),
    );
    let (_, to) = done.entry(key).or_insert_with(|| {
        let mut turned = (*from).clone();
        turn.effects(&mut turned, size, clip_size, page);
        (from, Arc::new(turned))
    });
    *effects = Some(Arc::clone(to));
}

/// 字の左上の位置の鍵。
fn corner_key(x: f32, y: f32) -> (i64, i64) {
    ((x * 16.0).round() as i64, (y * 16.0).round() as i64)
}

impl Page {
    /// ページの中身を丸ごと回す。横に組んだページを回すと行は縦になり、左へ回した行は
    /// 下から上へ読む。向きが回せる字は、まっすぐな字と 90 度回した字で、180 度回した字は
    /// 無いので、同じ向きへ 2 回は回せない。
    ///
    /// これは試験のための入り口で、使い方も名前も互換を保たない。ライブラリのふだんの処理は
    /// ここを呼ばない。
    ///
    /// # Errors
    ///
    /// 絵が崩れる組み合わせは、ページを変えずに誤りにする。向きを回せない字（同じ向きへの 2 回目、
    /// 縦組みの横倒しの字）のあるページ、画像や `mask-image` のあるページ、横に組んだページの
    /// 左右の反転。
    #[doc(hidden)]
    pub fn turn_for_tests(&mut self, turn: PageTurn) -> Result<(), &'static str> {
        if turn == PageTurn::Mirror && !self.vertical {
            return Err("a horizontal page cannot be mirrored");
        }
        for item in self.items.source().entries() {
            match item {
                Entry::Image(_) => return Err("images cannot be turned"),
                Entry::Rect(rect) if rect.effects().mask_image.is_some() => {
                    return Err("images cannot be turned");
                }
                Entry::Glyph(g) if g.effects().mask_image.is_some() => {
                    return Err("images cannot be turned");
                }
                Entry::Glyph(g) if g.turned_bits(turn).is_none() => {
                    return Err("a glyph cannot be turned this way");
                }
                _ => {}
            }
        }
        self.edit(|page| page.turn(turn));
        Ok(())
    }

    /// 回せない字は向きを変えずに、場所だけを移す。
    pub(crate) fn turn(&mut self, turn: PageTurn) {
        let page = (self.width, self.height);
        let flow = self.flow();
        // 字と一緒に描く四角は、字の枠の左上を四角からの位置で持つ。回した後の左上は、その字の
        // 枠の大きさから分かる。
        let mut cells = HashMap::new();
        // 下の読みは開いた列を読む。
        self.items.open();
        if self
            .items
            .opened()
            .iter()
            .any(|i| matches!(i, DisplayItem::Rect(r) if matches!(r.mark, RectMark::Glyph(_))))
        {
            for item in self.items.opened() {
                if let DisplayItem::Glyph(g) = item {
                    cells.insert(corner_key(g.x, g.y), (g.cell_w, g.cell_h));
                }
            }
        }
        let mut done = Turned::new();
        for item in self.items.open() {
            match item {
                DisplayItem::Glyph(g) => {
                    let cell = g.cell();
                    let size = (cell.width, cell.height);
                    // 切り抜きは、描く側が字の大きさまで広げた箱に当てる。
                    let em = g.font_size;
                    let drawn = (cell.width.max(em), cell.height.max(em));
                    turn_effects(turn, &mut g.effects, size, drawn, page, &mut done);
                    let bits = g.turned_bits(turn);
                    let cell = turn.rect(cell, page.0, page.1);
                    (g.x, g.y, g.cell_w, g.cell_h) = (cell.x, cell.y, cell.width, cell.height);
                    if let Some(bits) = bits {
                        g.draw = g.draw & !(SIDEWAYS | TURNED) | bits;
                    }
                }
                DisplayItem::Rect(r) => {
                    let size = (r.rect.width, r.rect.height);
                    turn_effects(turn, &mut r.effects, size, size, page, &mut done);
                    let from = r.rect;
                    r.rect = turn.rect(from, page.0, page.1);
                    r.corner_radii = turn.corners(r.corner_radii);
                    if let RectMark::Glyph([dx, dy, font_size]) = &mut r.mark {
                        // 大きさ 0 は、字に合わせない四角（行をまとめて引く線）。
                        if *font_size > 0.0 {
                            let (x, y) = (from.x + *dx, from.y + *dy);
                            let (width, height) = cells
                                .get(&corner_key(x, y))
                                .copied()
                                .unwrap_or((*font_size, *font_size));
                            let cell = turn.rect(Rect::new(x, y, width, height), page.0, page.1);
                            (*dx, *dy) = (cell.x - r.rect.x, cell.y - r.rect.y);
                        }
                    }
                }
                DisplayItem::Image(img) => {
                    let size = (img.rect.width, img.rect.height);
                    turn_effects(turn, &mut img.effects, size, size, page, &mut done);
                    img.rect = turn.rect(img.rect, page.0, page.1);
                    if let Some(meta) = &mut img.meta {
                        meta.corners = meta.corners.map(|corners| turn.corners(corners));
                    }
                }
            }
        }
        for link in &mut self.links {
            link.rect = turn.rect(link.rect, page.0, page.1);
        }
        for line in &mut self.lines {
            turn.line(line, page);
        }
        for layer in &mut self.text_layers {
            layer.turn(turn, page);
        }
        for part in &mut self.spread_pages {
            part.inline = turn.flow(part.inline);
        }
        self.content = turn.rect(self.content, page.0, page.1);
        (self.width, self.height) = turn.size(page.0, page.1);
        self.set_flow(PageFlow {
            lines: turn.flow(flow.lines),
            inline: turn.flow(flow.inline),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::LineLookup;
    use crate::{Book, Engine, GlyphFlags, GlyphOrientation, GlyphPlacement, LayoutSettings};

    fn page(css: &str, body: &str) -> Page {
        let book = Book::from_html(
            &format!("<html><head><style>{css}</style></head><body>{body}</body></html>"),
            "t",
        )
        .unwrap();
        let settings = LayoutSettings {
            page_width: 300.0,
            page_height: 200.0,
            ..LayoutSettings::default()
        };
        Engine::new()
            .session(book)
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages
            .remove(0)
    }

    /// 字と一緒に描く四角が指す字の左上は、どれも字の左上か。
    fn anchored(page: &Page) -> usize {
        let mut count = 0;
        for item in &page.items {
            let DisplayItem::Rect(r) = item else {
                continue;
            };
            let RectMark::Glyph([dx, dy, size]) = r.mark else {
                continue;
            };
            if size == 0.0 {
                continue;
            }
            let (x, y) = (r.rect.x + dx, r.rect.y + dy);
            assert!(
                page.items.iter().any(|i| matches!(i, DisplayItem::Glyph(g)
                    if (g.x - x).abs() < 0.05 && (g.y - y).abs() < 0.05)),
                "no glyph at {x} {y}"
            );
            count += 1;
        }
        count
    }

    #[test]
    fn rects_drawn_with_a_glyph_keep_pointing_at_it() {
        let original = page(
            "span { background: #ff0; text-decoration: underline; font-size: 30px }",
            "<p>ab<span>Wg 永</span>cd</p>",
        );
        let count = anchored(&original);
        assert!(count > 0);
        for turn in [PageTurn::Right, PageTurn::Left] {
            let mut page = original.clone();
            page.turn(turn);
            assert_eq!(anchored(&page), count, "{turn:?}");
        }
    }

    #[test]
    fn glyphs_that_cannot_turn_come_back_after_a_round_trip() {
        // 縦組みの横倒しの欧文は向きが回せないので、場所だけが行き来する。
        let original = page("html { writing-mode: vertical-rl }", "<p>永 Ag 永</p>");
        for (there, back) in [
            (PageTurn::Right, PageTurn::Left),
            (PageTurn::Left, PageTurn::Right),
        ] {
            let mut page = original.clone();
            page.turn(there);
            page.turn(back);
            assert_eq!(format!("{original:?}"), format!("{page:?}"));
        }
    }

    #[test]
    fn scaling_a_turned_page_matches_turning_a_scaled_one() {
        let original = page("p { background: #ff0 }", "<p>永遠の本文</p>");
        let (scale, dx, dy) = (1.5, 7.0, 3.0);
        let mut before = original.clone();
        before.scale_translate(scale, dx, dy);
        before.turn(PageTurn::Right);
        let mut after = original.clone();
        after.turn(PageTurn::Right);
        after.scale_translate(scale, original.height * (1.0 - scale) - dy, dx);
        for (a, b) in before.items.iter().zip(&after.items) {
            let (a, b) = (a.paint_bounds(), b.paint_bounds());
            assert!(
                (a.x - b.x).abs() < 0.01 && (a.y - b.y).abs() < 0.01,
                "{a:?} {b:?}"
            );
        }
    }

    #[test]
    fn the_bit_of_a_turned_glyph_does_not_come_from_the_flags_of_shaping() {
        let original = page("", "<p>永</p>");
        let mut glyph = original
            .items
            .iter()
            .find_map(|i| match i {
                DisplayItem::Glyph(g) => Some(g.clone()),
                _ => None,
            })
            .unwrap();
        glyph.draw = GlyphPlacement::draw_bits(GlyphFlags::HELD, false);
        assert_eq!(glyph.orientation(), GlyphOrientation::Upright);
    }

    #[test]
    fn a_clip_of_a_narrow_glyph_is_measured_in_the_box_it_is_drawn_in() {
        // 欧文の狭い字は、描く箱の幅が字の大きさまで広がる。
        let mut original = page("", "<p>i</p>");
        let at = ClipCoord {
            value: 3.0,
            percent: false,
        };
        let DisplayItem::Glyph(g) = &mut original.items[0] else {
            panic!("字が無い");
        };
        let (width, em) = (g.cell_w, g.font_size);
        assert!(width < em, "{width} {em}");
        g.effects_mut().clip = Some(ClipPath::Circle {
            cx: at,
            cy: at,
            radius: at,
        });
        let mut turned = original.clone();
        turned.turn(PageTurn::Left);
        let DisplayItem::Glyph(g) = &turned.items[0] else {
            panic!("字が無い");
        };
        let Some(ClipPath::Circle { cx, cy, .. }) = &g.effects().clip else {
            panic!("切り抜きが無い");
        };
        assert_eq!((cx.value, cy.value), (3.0, em - 3.0));
    }

    #[test]
    fn the_line_of_a_glyph_is_found_in_the_list_by_its_characters() {
        let mut original = page(
            "td { border: 1px solid } body { font-size: 8px }",
            "<p>abc def</p><table><tr><td>ghij klmn opqr stuv</td><td>w</td></tr></table>\
             <p><ruby>永<rt>えい</rt></ruby>遠</p>",
        );
        original.turn(PageTurn::Right);
        let lines = LineLookup::new(original.lines());
        let mut found = 0;
        for item in &original.items {
            if let DisplayItem::Glyph(g) = item {
                let expected = original.line_holding(&g.borrowed());
                assert_eq!(
                    lines.holding(&g.borrowed(), None),
                    expected,
                    "{:?}",
                    g.source_char()
                );
                found += usize::from(expected.is_some());
            }
        }
        assert!(found > 10, "{found} {:?}", original.lines());
    }

    /// 章の違う見開きでは、相手のページの行の箱が字を囲んでいても、字の章の行を引く。
    #[test]
    fn a_line_lookup_of_a_mixed_spread_keeps_to_the_chapter_of_the_glyph() {
        let left = page("", "<p>あい</p><p>う</p>");
        let mut right = page("", "<p>か</p><p>きく</p>");
        right.chapter_index = 1;
        for line in &mut right.lines {
            line.chapter = 1;
        }
        right.translate(300.0, 0.0);
        let mut spread = Page::new((600.0, 200.0));
        spread.append_spread_page(left);
        spread.append_spread_page(right);
        let everywhere = Rect::new(0.0, 0.0, 600.0, 200.0);
        for line in spread.lines.iter_mut().filter(|l| l.chapter == 1) {
            (line.rect, line.text) = (everywhere, everywhere);
        }
        let lines = LineLookup::new(spread.lines());
        let mut seen = 0;
        for g in spread
            .shown_glyphs()
            .filter(|g| spread.placement_chapter(g) == 0)
        {
            let line = spread.line_from(&lines, &g).unwrap();
            assert_eq!(line.range().chapter_index(), 0, "{:?}", g.source_char());
            seen += 1;
        }
        assert_eq!(seen, 3);
    }
}
