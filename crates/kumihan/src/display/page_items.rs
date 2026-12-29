//! ページの項目の持ち方。組んでいる間と書き換える間は開いた列、出来たページは詰めた形。

use super::packed::Packed;
use super::view::Source;
use super::{DisplayItem, ImagePlacement, RectMark, RectPlacement};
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
    #[inline]
    pub(crate) fn open(&mut self) -> &mut Vec<DisplayItem> {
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
    pub(crate) fn opened(&self) -> &[DisplayItem] {
        match self {
            Self::Open(items) => items,
            Self::Packed(_) => panic!("the page is still being laid out"),
        }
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
    use super::OPENED;
    use crate::display::GroupEffects;
    use crate::{Book, Color, Engine, Highlight, LayoutSettings, Page, Rect, RectPlacement};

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
            page.position_at_point(40.0, 40.0),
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
