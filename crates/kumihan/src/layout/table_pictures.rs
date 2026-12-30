//! 表・列・行・升の背景の絵（`url()` とグラデーション）。
//!
//! 絵を置く基準は要素の箱（行と列は CSS Tables 3 の行と列の箱）で、切るのは升。ページで分けた
//! 要素は、切れる前の箱の中の位置で置き、表を置き終えて長さが決まってから解き直す。

use super::*;

/// 1 つの表で絵を置く表示項目の手間の上限。行と列の絵は升ごとに切るので、層の数と升の数の積で増える。
/// 止まりの多いグラデーションは項目ごとに写すので、16 個を 1 項目に数える。
pub(super) const MAX_TABLE_PICTURE_COST: usize = 1 << 17;
const STOPS_PER_COST: usize = 16;

/// 背景の絵を持つ要素の指定。表の絵は色の矩形と同じように敷くので、絵を置くのに使う欄だけを
/// 持つ。重なり順、変形、切り抜き、マスクなど、要素の中身に掛かる指定は持たない。
#[derive(Debug, Clone)]
pub(super) struct Picture(Arc<ComputedStyle>);

impl PartialEq for Picture {
    /// [`Picture::of`] が写す欄を比べる。
    fn eq(&self, other: &Self) -> bool {
        let (a, b) = (&self.0, &other.0);
        a.backgrounds == b.backgrounds
            && a.images == b.images
            && a.border_widths == b.border_widths
            && a.border_styles == b.border_styles
            && a.padding_sides == b.padding_sides
            && a.decoration_clone == b.decoration_clone
            && a.opacity == b.opacity
    }
}

impl Picture {
    fn of(style: &ComputedStyle) -> Self {
        let kept = ComputedStyle {
            backgrounds: style.backgrounds.clone(),
            images: style.images,
            border_widths: style.border_widths,
            border_styles: style.border_styles,
            padding_sides: style.padding_sides,
            decoration_clone: style.decoration_clone,
            opacity: style.opacity,
            ..ComputedStyle::default()
        };
        Picture(Arc::new(kept))
    }
}

/// 升と表の絵の指定。`background-origin`・`background-clip` は自分の枠と余白で解く。
pub(super) fn picture_of(style: &ComputedStyle) -> Option<Picture> {
    if !style.has_background_picture() {
        return None;
    }
    let mut picture = Picture::of(style);
    // `collapse` の枠は、となりと半分ずつ持つ。
    if style.border_collapse && style.border_width > 0.0 {
        let kept = Arc::make_mut(&mut picture.0);
        kept.border_widths = kept.border_widths.map(|w| w / 2.0);
    }
    Some(picture)
}

/// 行・行の集まり・列・列の集まりの絵の指定。これらは枠も余白も箱の内側に持たない。
pub(super) fn line_picture_of(style: &ComputedStyle) -> Option<Picture> {
    if !style.has_background_picture() {
        return None;
    }
    let mut picture = Picture::of(style);
    let kept = Arc::make_mut(&mut picture.0);
    kept.border_widths = [0.0; 4];
    kept.padding_sides = [0.0; 4];
    Some(picture)
}

/// 絵の濃さに、色の矩形と同じく要素の `opacity` を掛ける。
fn fade_picture(items: &mut [DisplayItem], opacity: f32) {
    if opacity >= 1.0 {
        return;
    }
    let opacity = opacity.max(0.0);
    for item in &mut *items {
        if let DisplayItem::Rect(rect) = item {
            if let Some(gradient) = &mut rect.effects_mut().gradient {
                for (_, color) in &mut gradient.stops {
                    color.a = (f32::from(color.a) * opacity) as u8;
                }
            }
        }
    }
    fade(items, opacity);
}

/// 長さを別々に数える要素。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Part {
    Table,
    /// 列と列の集まりは、表の行の全部に掛かる。
    Rows,
    RowGroup(u32),
    Row(usize),
    Cell(usize),
}

/// 1 つの欠片に置く、要素の絵。長さは行を積む向き、位置は論理の向き。
#[derive(Debug, Clone, Copy)]
pub(super) struct Placed {
    pub(super) part: Part,
    /// 要素の箱の、列の向きの始めと長さ。
    pub(super) across: (f32, f32),
    /// 要素の、この欠片の中の始めと長さ。
    pub(super) along: (f32, f32),
    /// 切れる前の長さの見込み。
    pub(super) expected: f32,
    /// 箱が `along` の前と後ろに広がる幅（`collapse` の枠の半分）。
    pub(super) bands: (f32, f32),
    /// 切る箱（列の始め、行の前、列の向きの長さ、行の向きの長さ）。
    pub(super) piece: (f32, f32, f32, f32),
    /// `background-clip` を要素の箱で解く。行と列は、升で切るだけ。
    pub(super) own_box: bool,
    pub(super) radius: [f32; 4],
}

struct Record {
    placed: Placed,
    /// 前の欠片までに置いた長さ。
    before: f32,
    /// 置いた時に使った、要素の箱の長さ。
    used: f32,
    /// この欠片で要素を置いた長さ。欠片の終わりに決まる。
    piece_length: f32,
    picture: Picture,
    page: usize,
    /// `page` の項目の中の位置。表の後ろに敷く分は、差し込む前は並びの中の位置。
    at: usize,
    len: usize,
    behind: bool,
}

/// 表を置く間の、絵の控え。
pub(super) struct Pictures<'b, 'c> {
    book: &'b Book,
    cache: &'b mut ImageCache<'c>,
    done: HashMap<Part, f32>,
    /// この欠片で置いた長さ。
    pending: HashMap<Part, f32>,
    records: Vec<Record>,
    /// この欠片の控えの始め。
    fragment_from: usize,
    spent: usize,
    /// 指定ごとに 1 回だけ引いた背景の画像。
    images: HashMap<usize, Vec<Option<ImageHandle>>>,
    /// 行の集まりの、始めと終わりの行。
    pub(super) row_groups: HashMap<u32, (usize, usize)>,
    /// 列の集まりの、始めと終わりの列。
    pub(super) column_groups: HashMap<u32, (usize, usize)>,
}

impl<'b, 'c> Pictures<'b, 'c> {
    pub(super) fn new(book: &'b Book, cache: &'b mut ImageCache<'c>) -> Self {
        Pictures {
            book,
            cache,
            done: HashMap::new(),
            pending: HashMap::new(),
            records: Vec::new(),
            fragment_from: 0,
            spent: 0,
            images: HashMap::new(),
            row_groups: HashMap::new(),
            column_groups: HashMap::new(),
        }
    }

    /// `placed` の絵を `out` に足す。`rect` は論理の四角を紙の四角にする。`behind` は、`out` が
    /// 後で表の後ろに差し込む並び。
    pub(super) fn paint(
        &mut self,
        out: &mut Vec<DisplayItem>,
        picture: &Picture,
        placed: Placed,
        (page, base, behind): (usize, usize, bool),
        rect: impl Fn(f32, f32, f32, f32) -> (f32, f32, f32, f32),
    ) {
        let clone = picture.0.decoration_clone;
        let before = if clone {
            0.0
        } else {
            self.done.get(&placed.part).copied().unwrap_or(0.0)
        };
        if self.spent >= MAX_TABLE_PICTURE_COST {
            self.cache.reads.borrow_mut().background_layers_left_out = true;
            return;
        }
        // `clone` の行と列は、欠片の長さが欠片の終わりに決まるので、見込みで置く。
        let length = if !clone {
            placed.expected.max(before + placed.along.1)
        } else if placed.along.1 > 0.0 {
            placed.along.1
        } else {
            placed.expected
        };
        let fresh = self.items(picture, &placed, before, length, &rect);
        if fresh.is_empty() {
            // 何も置かない層も、手間は数える。
            self.spent += 1;
            return;
        }
        for item in &fresh {
            let stops = match item {
                DisplayItem::Rect(r) => r
                    .effects
                    .as_ref()
                    .and_then(|e| e.gradient.as_ref())
                    .map_or(0, |g| g.stops.len()),
                _ => 0,
            };
            self.spent += 1 + stops / STOPS_PER_COST;
        }
        self.records.push(Record {
            placed,
            before,
            used: length,
            piece_length: 0.0,
            picture: picture.clone(),
            page,
            at: base + out.len(),
            len: fresh.len(),
            behind,
        });
        out.extend(fresh);
    }

    fn items(
        &mut self,
        Picture(style): &Picture,
        placed: &Placed,
        before: f32,
        length: f32,
        rect: &impl Fn(f32, f32, f32, f32) -> (f32, f32, f32, f32),
    ) -> Vec<DisplayItem> {
        let images = self
            .images
            .entry(Arc::as_ptr(style) as usize)
            .or_insert_with(|| resolve_bg_images(style, self.book, self.cache));
        let (lead, tail) = placed.bands;
        let (inline, block, ilen, blen) = placed.piece;
        let piece = rect(inline, block, ilen, blen);
        let whole = rect(
            placed.across.0,
            placed.along.0 - before - lead,
            placed.across.1,
            lead + length + tail,
        );
        let mut items = Vec::new();
        if piece.2 > 0.0 && piece.3 > 0.0 {
            let clip = if placed.own_box { whole } else { piece };
            background_layers(
                &mut items,
                style,
                piece,
                (whole, clip),
                placed.radius,
                images,
                None,
                false,
            );
        }
        fade_picture(&mut items, style.opacity);
        items
    }

    /// この欠片で、`part` を `length` だけ置く。
    pub(super) fn add(&mut self, part: Part, length: f32) {
        self.pending.insert(part, length);
    }

    /// 欠片を置き終えた。表の後ろに敷いた分は、`behind_at` に差し込んだ。
    pub(super) fn end_fragment(&mut self, behind_at: usize, behind_len: usize) {
        for record in &mut self.records[self.fragment_from..] {
            if record.behind {
                record.at += behind_at;
            } else if record.at >= behind_at {
                record.at += behind_len;
            }
            record.behind = false;
            // 伸びた升の続きの欠片には始まりの行が無く、長さの控えも無い。
            record.piece_length = self
                .pending
                .get(&record.placed.part)
                .copied()
                .unwrap_or(record.used);
        }
        self.fragment_from = self.records.len();
        for (part, length) in self.pending.drain() {
            *self.done.entry(part).or_insert(0.0) += length;
        }
    }

    /// 表を置き終えて決まった長さで、見込みと違った要素の絵を解き直す。`clone` の要素は、
    /// 欠片ごとの長さで解く。
    pub(super) fn settle(
        mut self,
        pages: &mut [Page],
        current: &mut Page,
        rect: impl Fn(f32, f32, f32, f32) -> (f32, f32, f32, f32),
    ) {
        for record in std::mem::take(&mut self.records) {
            let Record {
                placed,
                before,
                used,
                piece_length,
                picture,
                page,
                at,
                len,
                ..
            } = record;
            let (before, length) = if picture.0.decoration_clone {
                (0.0, piece_length)
            } else {
                let done = self.done.get(&placed.part).copied().unwrap_or(0.0);
                (before, done)
            };
            // 長さの無い欠片は何も見せないので、置いた絵のままにする。
            if (length - used).abs() < 0.01 || length <= 0.0 {
                continue;
            }
            let fresh = self.items(&picture, &placed, before, length, &rect);
            let page = pages.get_mut(page).unwrap_or(current);
            // 長さで置く領域が無くなる層があると、項目の数が変わる。その解き直しは当てない。
            if fresh.len() == len && at + len <= page.items.len() {
                page.items.replace_table_pictures(at, fresh);
            }
        }
    }
}
