//! ページの項目の持ち方。組んでいる間と書き換える間は開いた列、出来たページは詰めた形。

use super::packed::Packed;
use super::view::Source;
use super::{
    DisplayEffects, DisplayItem, ImagePlacement, Rect, RectMark, RectPlacement, Transform,
};
use crate::css::ComputedStyle;
use crate::layout;
use std::sync::Arc;

impl Closed {
    // 書き換える詰めた形。ほかのページと分け合っていれば写す。
    fn change(&mut self) -> &mut Packed {
        #[cfg(test)]
        {
            *self.listed = std::sync::OnceLock::new();
        }
        Arc::make_mut(&mut self.packed)
    }
}

#[derive(Clone)]
pub(crate) enum PageItems {
    Open(Vec<DisplayItem>),
    Packed(Closed),
}

// 写したページは、書き換えるまで同じ詰めた形を分け合う。
#[derive(Clone)]
pub(crate) struct Closed {
    packed: Arc<Packed>,
    // 試験が列として読むための写し。試験の外では列を作らない。
    #[cfg(test)]
    listed: Box<std::sync::OnceLock<Vec<DisplayItem>>>,
}

/// [`ItemMut`](super::ItemMut) で変えられる欄の値。直す前と後で違えば、直した項目。
/// 飾りは番地で比べる（詰めた形と分け合っている飾りは、書き換える時に写るので番地が変わる）。
#[derive(PartialEq)]
enum Mark {
    // 字は飾りだけを変えられる。
    Glyph(usize),
    Rect([u32; 8], crate::Color, i32, (u8, [u32; 3]), usize),
    Image(String),
}

impl Mark {
    fn of(item: &DisplayItem) -> Self {
        let address = |effects: &Option<Arc<DisplayEffects>>| {
            effects.as_ref().map_or(0, |e| Arc::as_ptr(e) as usize)
        };
        match item {
            DisplayItem::Glyph(glyph) => Self::Glyph(address(&glyph.effects)),
            DisplayItem::Rect(r) => {
                let [a, b, c, d] = r.corner_radii.map(f32::to_bits);
                let Rect {
                    x,
                    y,
                    width,
                    height,
                } = r.rect;
                let [x, y, width, height] = [x, y, width, height].map(f32::to_bits);
                Self::Rect(
                    [x, y, width, height, a, b, c, d],
                    r.color,
                    r.z_index,
                    match r.mark {
                        RectMark::Plain => (0, [0; 3]),
                        RectMark::Glyph(at) => (1, at.map(f32::to_bits)),
                        RectMark::Added => (2, [0; 3]),
                    },
                    address(&r.effects),
                )
            }
            // 画像は少ないので、文字列にして全部の欄を比べる。
            DisplayItem::Image(image) => Self::Image(format!("{image:?}")),
        }
    }
}

// ページは別のスレッドへ渡せる。
const _: () = {
    const fn shared<T: Send + Sync>() {}
    shared::<PageItems>();
};

impl From<Vec<DisplayItem>> for PageItems {
    fn from(items: Vec<DisplayItem>) -> Self {
        Self::Open(items)
    }
}

// 持ち方に依らず、項目の列と同じ文字列にする。
impl std::fmt::Debug for PageItems {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Open(items) => items.fmt(f),
            Self::Packed(closed) => f.debug_list().entries(closed.packed.items()).finish(),
        }
    }
}

impl PageItems {
    /// 開いた列にして取り出す。
    pub(crate) fn into_vec(mut self) -> Vec<DisplayItem> {
        std::mem::take(self.open())
    }

    pub(super) fn source(&self) -> Source<'_> {
        match self {
            Self::Open(items) => Source::Open(items),
            Self::Packed(closed) => Source::Packed(&closed.packed),
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.source().len()
    }

    pub(crate) fn is_packed(&self) -> bool {
        matches!(self, Self::Packed(_))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 開いた列。詰めてあれば開く。開く間は字 1 つが `DisplayItem` の 1 つになる。
    /// 組版はこれを直に呼ばず、下の名前の付いた操作を使う。
    #[inline]
    pub(in crate::display) fn open(&mut self) -> &mut Vec<DisplayItem> {
        if let Self::Packed(closed) = self {
            #[cfg(test)]
            OPENED.with(|n| n.set(n.get() + 1));
            *self = Self::Open(closed.packed.unpack());
        }
        match self {
            Self::Open(items) => items,
            Self::Packed(_) => unreachable!("opened just above"),
        }
    }

    /// 項目を 1 つずつ `change` に直させる。詰めてあれば、直した項目があった時だけ
    /// 詰め直す（向きは `vertical`）。
    pub(super) fn change_each(&mut self, vertical: bool, mut change: impl FnMut(&mut DisplayItem)) {
        let Self::Packed(closed) = self else {
            self.open().iter_mut().for_each(change);
            return;
        };
        let mut changed = false;
        let items: Vec<DisplayItem> = closed
            .packed
            .items()
            .map(|mut item| {
                let before = (!changed).then(|| Mark::of(&item));
                change(&mut item);
                changed |= before.is_some_and(|before| before != Mark::of(&item));
                item
            })
            .collect();
        if changed {
            *self = Self::Open(items);
            self.pack(vertical);
        }
    }

    /// 項目の番号 `at` の所に矩形を入れる（`at` が項目の数なら末尾）。詰めた形は開かない。
    pub(crate) fn insert_rect(&mut self, at: usize, rect: RectPlacement) {
        match self {
            Self::Open(items) => items.insert(at.min(items.len()), DisplayItem::Rect(rect)),
            Self::Packed(closed) => closed.change().insert_rect(at, rect),
        }
    }

    pub(crate) fn push_rect(&mut self, rect: RectPlacement) {
        let at = self.len();
        self.insert_rect(at, rect);
    }

    pub(crate) fn push_image(&mut self, image: ImagePlacement) {
        match self {
            Self::Open(items) => items.push(DisplayItem::Image(image)),
            Self::Packed(closed) => closed.change().push_image(image),
        }
    }

    /// 項目の番号 `from` より後の項目をずらす。全部をずらす時は、詰めた形を開かない。
    pub(crate) fn translate(&mut self, from: usize, dx: f32, dy: f32) {
        match self {
            Self::Packed(closed) if from == 0 => closed.change().translate(dx, dy),
            _ => {
                for item in self.open().get_mut(from..).unwrap_or_default() {
                    item.translate(dx, dy);
                }
            }
        }
    }

    pub(crate) fn has_added_rects(&self) -> bool {
        match self {
            Self::Open(items) => items.iter().any(
                |item| matches!(item, DisplayItem::Rect(r) if matches!(r.mark, RectMark::Added)),
            ),
            Self::Packed(closed) => closed.packed.has_added_rects(),
        }
    }

    /// `apply_highlights` と `insert_behind_text` が足した矩形を除く。詰めた形は開かない。
    pub(crate) fn remove_added_rects(&mut self) {
        // 除く物が無ければ、分け合っている形も写さない。
        if !self.has_added_rects() {
            return;
        }
        match self {
            Self::Open(items) => items.retain(
                |item| !matches!(item, DisplayItem::Rect(r) if matches!(r.mark, RectMark::Added)),
            ),
            Self::Packed(closed) => closed.change().remove_added_rects(),
        }
    }

    /// 開いた形のままのページ（組んでいる間）の列。
    ///
    /// # Panics
    ///
    /// 詰めたページで呼んだとき。
    #[inline]
    pub(in crate::display) fn opened(&self) -> &[DisplayItem] {
        match self {
            Self::Open(items) => items,
            Self::Packed(_) => panic!("the page is still being laid out"),
        }
    }

    // ここから下は、組んでいる間のページを直す操作と読む口。項目の番号の範囲は、開いた列の
    // 添字と同じ扱いで、外れれば panic する。

    /// 項目を末尾に足す。
    #[inline]
    pub(crate) fn push(&mut self, item: DisplayItem) {
        self.open().push(item);
    }

    /// 項目を末尾にまとめて足す。
    #[inline]
    pub(crate) fn extend(&mut self, items: impl IntoIterator<Item = DisplayItem>) {
        self.open().extend(items);
    }

    /// 項目の番号 `at` の所に `items` を差し込む。
    #[inline]
    pub(crate) fn insert_behind(&mut self, at: usize, items: Vec<DisplayItem>) {
        self.open().splice(at..at, items);
    }

    /// 表を置き終えて決まった長さで解き直した絵 `fresh` を、`at` から置いた絵と替える。
    /// 同じ数で同じ種類の並びだけを替える。
    pub(crate) fn replace_table_pictures(&mut self, at: usize, fresh: Vec<DisplayItem>) {
        let placed = &mut self.open()[at..at + fresh.len()];
        let kind = std::mem::discriminant::<DisplayItem>;
        let same = placed
            .iter()
            .zip(&fresh)
            .all(|(old, new)| kind(old) == kind(new));
        debug_assert!(same, "not the pictures that were placed");
        if same {
            for (old, new) in placed.iter_mut().zip(fresh) {
                *old = new;
            }
        }
    }

    /// 全部の項目を取り出して空にする。並べ替える時と作り直す時に使う。
    #[inline]
    pub(crate) fn take_all(&mut self) -> Vec<DisplayItem> {
        std::mem::take(self.open())
    }

    /// 項目の番号 `len` より後を捨てる。
    #[inline]
    pub(crate) fn truncate(&mut self, len: usize) {
        self.open().truncate(len);
    }

    /// 開いた列の余った容量を返す。
    #[inline]
    pub(crate) fn shrink_to_fit(&mut self) {
        self.open().shrink_to_fit();
    }

    /// 範囲の項目の重なり順を `z_index` にする。
    #[inline]
    pub(crate) fn set_layer<R>(&mut self, range: R, z_index: i32)
    where
        R: std::slice::SliceIndex<[DisplayItem], Output = [DisplayItem]>,
    {
        for item in &mut self.open()[range] {
            *item.z_index_mut() = z_index;
        }
    }

    /// 項目の番号 `from` より後を、重なり順 `z_index` の位置指定の箱のものにする。
    #[inline]
    pub(crate) fn raise_positioned(&mut self, from: usize, z_index: i32) {
        for item in &mut self.open()[from..] {
            let z = item.z_index_mut();
            *z = super::mark_positioned(*z, z_index);
        }
    }

    /// 項目の番号 `from` より後の色に `opacity` を掛ける。
    #[inline]
    pub(crate) fn fade_from(&mut self, from: usize, opacity: f32) {
        layout::fade(&mut self.open()[from..], opacity);
    }

    /// 範囲の項目に、箱の塗りの指定（変形・切り抜き・重なり順など）を掛ける。
    #[inline]
    pub(crate) fn paint_block_in<R>(
        &mut self,
        range: R,
        style: &ComputedStyle,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
    ) where
        R: std::slice::SliceIndex<[DisplayItem], Output = [DisplayItem]>,
    {
        layout::apply_block_paint(&mut self.open()[range], style, x, y, width, height);
    }

    /// 範囲の字に、箱の字の塗りの指定を掛ける。
    #[inline]
    pub(crate) fn paint_glyphs_in<R>(
        &mut self,
        range: R,
        style: &ComputedStyle,
        rect: (f32, f32, f32, f32),
        replace_own: bool,
    ) where
        R: std::slice::SliceIndex<[DisplayItem], Output = [DisplayItem]>,
    {
        layout::paint_glyphs(&mut self.open()[range], style, rect, replace_own);
    }

    /// 範囲の画像と矩形に、箱の変形を掛ける。
    #[inline]
    pub(crate) fn transform_boxes_in<R>(
        &mut self,
        range: R,
        style: &ComputedStyle,
        rect: (f32, f32, f32, f32),
    ) where
        R: std::slice::SliceIndex<[DisplayItem], Output = [DisplayItem]>,
    {
        layout::transform_boxes(&mut self.open()[range], style, rect);
    }

    /// 範囲の字に `::first-line` の指定を掛ける。
    #[inline]
    pub(crate) fn apply_first_line_in<R>(&mut self, range: R, style: &ComputedStyle)
    where
        R: std::slice::SliceIndex<[DisplayItem], Output = [DisplayItem]>,
    {
        layout::apply_first_line(&mut self.open()[range], style);
    }

    /// 項目の番号 `from` より後の矩形を、変形した字に付いて動くようにする。
    #[inline]
    pub(crate) fn follow_glyph_rects(
        &mut self,
        from: usize,
        cell: (f32, f32),
        font_size: f32,
        transform: Option<Transform>,
    ) {
        for item in &mut self.open()[from..] {
            if let DisplayItem::Rect(r) = item {
                layout::follow_glyph(r, cell, font_size, transform);
            }
        }
    }

    /// 前に敷いた背景 `placed` を `fresh` に置き換える。
    #[inline]
    pub(crate) fn refit_backgrounds(&mut self, placed: &[DisplayItem], fresh: &[DisplayItem]) {
        layout::refit_backgrounds(self.open(), placed, fresh);
    }

    // 章の後の直しは、直しごとの口で全部の項目を回る。`&mut DisplayItem` を順に渡すので、
    // 組んでいる間のほかの直しには使わず、直しを増やす時はここに口を足す。

    /// 章の後の、切り抜きとグラデーションの中心を箱の大きさに合わせる直し専用。
    #[inline]
    pub(crate) fn items_to_settle_centers(&mut self) -> std::slice::IterMut<'_, DisplayItem> {
        self.open().iter_mut()
    }

    /// 章の後の、`html` と `body` の箱の変形を各項目に重ねる直し専用。
    #[inline]
    pub(crate) fn items_to_apply_root_transform(&mut self) -> std::slice::IterMut<'_, DisplayItem> {
        self.open().iter_mut()
    }

    /// 章の後の、`::first-line` の控えを字から消す直し専用。
    #[inline]
    pub(crate) fn items_to_clear_paint_marks(&mut self) -> std::slice::IterMut<'_, DisplayItem> {
        self.open().iter_mut()
    }

    /// 組んでいる間のページの、範囲の項目を読む。
    ///
    /// # Panics
    ///
    /// 詰めたページで呼んだとき。
    #[inline]
    pub(crate) fn read<R>(&self, range: R) -> &[DisplayItem]
    where
        R: std::slice::SliceIndex<[DisplayItem], Output = [DisplayItem]>,
    {
        &self.opened()[range]
    }

    /// [`Self::read`] で、範囲が外れていれば空。
    #[inline]
    pub(crate) fn read_or_empty(&self, range: std::ops::Range<usize>) -> &[DisplayItem] {
        self.opened().get(range).unwrap_or_default()
    }

    /// 詰める。`vertical` は行の向き。詰められないページは開いたまま。
    pub(crate) fn pack(&mut self, vertical: bool) {
        let Self::Open(items) = self else {
            return;
        };
        *self = match Packed::pack(std::mem::take(items), vertical) {
            Ok(packed) => Self::Packed(Closed {
                packed: Arc::new(packed),
                #[cfg(test)]
                listed: Box::default(),
            }),
            Err(items) => Self::Open(items),
        };
    }
}

#[cfg(test)]
thread_local! {
    /// このスレッドで詰めた形を開いた回数。
    static OPENED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
impl std::ops::Deref for PageItems {
    type Target = Vec<DisplayItem>;

    fn deref(&self) -> &Vec<DisplayItem> {
        match self {
            Self::Open(items) => items,
            Self::Packed(closed) => closed.listed.get_or_init(|| closed.packed.unpack()),
        }
    }
}

#[cfg(test)]
impl std::ops::DerefMut for PageItems {
    fn deref_mut(&mut self) -> &mut Vec<DisplayItem> {
        self.open()
    }
}

#[cfg(test)]
impl<'a> IntoIterator for &'a PageItems {
    type Item = &'a DisplayItem;
    type IntoIter = std::slice::Iter<'a, DisplayItem>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

#[cfg(test)]
impl<'a> IntoIterator for &'a mut PageItems {
    type Item = &'a mut DisplayItem;
    type IntoIter = std::slice::IterMut<'a, DisplayItem>;

    fn into_iter(self) -> Self::IntoIter {
        self.open().iter_mut()
    }
}

#[cfg(test)]
mod tests {
    use super::{PageItems, OPENED};
    use crate::display::{GroupEffects, ItemMut};
    use crate::{Book, Color, Engine, Highlight, LayoutSettings, Page, Rect, RectPlacement};
    use std::sync::Arc;

    fn opened() -> usize {
        OPENED.with(std::cell::Cell::get)
    }

    fn highlight(page: &mut Page) {
        let range = page.range();
        page.apply_highlights(&[Highlight::new(range, Color::rgb(255, 235, 120))]);
    }

    fn box_at(x: f32) -> RectPlacement {
        RectPlacement::new(Rect::new(x, 2.0, 30.0, 40.0), Color::rgb(0, 0, 0))
    }

    // 公開の読む口の答え。
    fn read(page: &Page) -> String {
        let within = Rect::new(0.0, 0.0, 150.0, 100.0);
        format!(
            "{:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?}",
            page.items().collect::<Vec<_>>(),
            page.items().rev().collect::<Vec<_>>(),
            page.items_in(within).collect::<Vec<_>>(),
            page.ink_bounds(),
            page.has_text(),
            page.has_backdrop_filters(),
            page.images().collect::<Vec<_>>(),
            page.position_at_point((40.0, 40.0)),
        )
    }

    fn page() -> Page {
        let book = Book::from_html(
            "<html><body><p>吾輩は猫である。名前はまだ無い。</p></body></html>",
            "t",
        )
        .expect("a small book");
        let settings = LayoutSettings {
            page_width: 300.0,
            page_height: 200.0,
            ..LayoutSettings::default()
        };
        Engine::new()
            .session(book)
            .expect("fonts")
            .layout(&settings)
            .expect("a layout")
            .pages
            .remove(0)
    }

    #[test]
    fn a_page_stays_packed_through_the_changes_of_a_reader() {
        let mut page = page();
        assert!(page.items.is_packed(), "as the engine hands it out");
        let laid_out = format!("{page:?}");

        let before = opened();
        highlight(&mut page);
        assert!(page.items.is_packed());
        page.clear_highlights();
        assert!(page.items.is_packed());
        assert_eq!(format!("{page:?}"), laid_out);

        let rect = RectPlacement::new(Rect::new(1.0, 2.0, 3.0, 4.0), Color::rgb(0, 0, 0));
        page.push_rect(rect);
        page.translate(1.0, 2.0);
        assert!(page.items.is_packed());
        assert_eq!(opened(), before, "none of them opens the packed form");

        let before = format!("{page:?}");
        page.for_each_item_mut(|_| {});
        page.retain_items(|_| true);
        assert!(page.items.is_packed(), "packed again after being opened");
        assert_eq!(format!("{page:?}"), before);
    }

    #[test]
    fn a_packed_page_and_an_open_one_read_and_change_alike() {
        let mut packed = page();
        let count = packed.items.len();
        let frame = Rect::new(0.0, 0.0, 100.0, 100.0);
        for range in [1..count - 1, 3..6] {
            packed
                .layer_for_tests(range, frame, None, GroupEffects::default())
                .expect("nested ranges");
        }
        let mut open = packed.clone();
        open.items.open();
        for page in [&mut packed, &mut open] {
            page.push_rect(box_at(1.0));
        }
        assert_eq!(read(&packed), read(&open));
        for page in [&mut packed, &mut open] {
            highlight(page);
            page.insert_behind_text(vec![box_at(20.0)]);
        }
        assert_eq!(read(&packed), read(&open));
        for page in [&mut packed, &mut open] {
            page.clear_highlights();
        }
        assert_eq!(read(&packed), read(&open));
        assert!(packed.items.is_packed());
        assert!(!open.items.is_packed());
    }

    #[test]
    fn a_change_that_changes_nothing_keeps_the_packed_form() {
        let mut page = page();
        page.push_rect(box_at(1.0));
        let shared = page.clone();
        let same_form = |page: &Page| match (&page.items, &shared.items) {
            (PageItems::Packed(a), PageItems::Packed(b)) => Arc::ptr_eq(&a.packed, &b.packed),
            _ => false,
        };
        let before = opened();
        page.retain_items(|_| true);
        assert_eq!(opened(), before);
        page.for_each_item_mut(|item| {
            if let ItemMut::Glyph(glyph) = item {
                let _ = glyph.glyph();
            }
        });
        assert!(same_form(&page), "not packed again");
        page.for_each_item_mut(|item| {
            if let ItemMut::Rect(rect) = item {
                *rect = rect.clone().with_color(Color::rgb(1, 2, 3));
            }
        });
        assert!(page.items.is_packed());
        assert!(!same_form(&page));
    }

    #[test]
    fn a_packed_page_out_of_painting_order_is_sorted_like_an_open_one() {
        let mut packed = page();
        let mut behind = box_at(1.0);
        behind.z_index = -1;
        packed.push_rect(behind);
        let mut open = packed.clone();
        open.items.open();
        packed.sort_by_paint_order();
        open.sort_by_paint_order();
        assert_eq!(read(&packed), read(&open));
        assert!(packed.items.is_packed());
        let sorted = opened();
        packed.sort_by_paint_order();
        assert_eq!(opened(), sorted);
    }

    #[test]
    fn changing_a_copy_leaves_the_page_it_shares_its_items_with() {
        let original = page();
        let laid_out = read(&original);
        let mut copy = original.clone();
        copy.push_rect(box_at(1.0));
        highlight(&mut copy);
        copy.translate(1.0, 2.0);
        assert_eq!(read(&original), laid_out);
        assert_ne!(read(&copy), laid_out);
    }
}
