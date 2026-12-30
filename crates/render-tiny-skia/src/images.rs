//! 画像の画素の覚え。組んだページは画像のファイルを持つだけなので、描くときに画素にする。

use hayate_kumihan::CancelToken;

use crate::stopped;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use hayate_kumihan::display::{DecodedImage, ImageHandle, ImageId};
use hayate_kumihan::ErrorKind;

/// 覚えの中身が入れ替わるたびの番号。別の覚えや、忘れる前の計画の画素を入れないためのもの。
static EPOCH: AtomicU64 = AtomicU64::new(0);

fn next_epoch() -> u64 {
    EPOCH.fetch_add(1, Ordering::Relaxed)
}

/// 覚えの見出し（画像の目印と大きさ）。SVG は描く大きさごとの絵で、ほかの画像は縮めた段の
/// 大きさ、元の大きさなら 0。失敗は、SVG でなければ大きさに依らないので 0 で覚える。
pub(crate) type Key = (u64, u32, u32);

/// 覚えておく失敗の数の上限。超えたら忘れて、次に出たときにもう一度試す。
const MAX_REMEMBERED_FAILURES: usize = 4096;

/// 1 つの見出しに覚える画素と失敗の数。目印が同じ別の画像が、席を奪い合わないように。
/// 同じ目印の画像が 5 枚以上あるページは、また取り合う（そう作った本だけ）。
const SLOTS: usize = 4;

/// ページをめくったと分かるように覚える、先読みの計画の数と、1 計画の見出しの数の上限。
const PLANS_REMEMBERED: usize = 4;
const KEYS_PER_PLAN: usize = 4096;

/// 先読みの計画に入っていた画像の見出し（作らなかった物も含む）。
struct Planned {
    number: u64,
    keys: HashSet<Key>,
}

struct Entry {
    /// 画素を作った画像。指紋が同じ別の画像には、この画素を出さない。
    image: ImageHandle,
    pixels: Arc<DecodedImage>,
    used_at: u64,
    /// 覚えの量に数える分（[`cost`]）。
    cost: u64,
    /// 次のページの分として先読みして、まだ描いていない。
    pending: bool,
}

pub(crate) struct ImageCache {
    /// 描いている間の、止める印。
    pub(crate) cancel: Option<CancelToken>,
    /// グラデーションの矩形を塗るときに使い回す、列ごとの位置と色。
    pub(crate) gradient_columns: (Vec<Option<f32>>, Vec<hayate_kumihan::Color>),
    /// 覚えておく画素の量の上限（バイト）。
    limit: u64,
    held: u64,
    entries: HashMap<Key, Vec<Entry>>,
    /// 使った順（古いものが先）。
    order: BTreeMap<u64, Key>,
    clock: u64,
    /// 最後の描画が始まったときの時刻。これより後に使った画素は、見せているページの物。
    drawn_after: Option<u64>,
    /// 今のページのまとまりの、最初の描画が始まったときの時刻。
    since: Option<u64>,
    /// 始めた先読みの数。
    plans: u64,
    /// 描いた画像が入っていた計画の番号の、いちばん大きいもの。
    turned: u64,
    /// 最後にページをめくったと分かったときの `plans`。
    turned_at: u64,
    /// 新しい順で後ろの、覚えている計画。
    planned: VecDeque<Planned>,
    /// 先読みで画素を入れる間は、これより後に使った画素を追い出さない。ほかでは `None`。
    keep_after: Option<u64>,
    epoch: u64,
    /// 展開できなかった画像。2 度は試さない。
    failed: HashMap<Key, Vec<(ImageHandle, ErrorKind, ImageId)>>,
    failures: usize,
    /// 1 回の描画で新しく展開してよい量（バイト）と、その残り。
    budget: u64,
    left: u64,
    /// 展開に失敗した画像に使える残り（バイト）。成功の残りと同じ大きさで、別に数える。
    failed_left: u64,
    /// 覚えに入らない大きさの画像のうち、最後に展開した 1 枚。次の描画で
    /// 使われなければ手放す。同じページを窓に分けて描くときに、展開し直さないためのもの。
    large: Option<(Key, ImageHandle, Arc<DecodedImage>)>,
    large_used: bool,
    /// この描画で、求めた大きさより小さくしか描けなかった画像の数。
    pub(crate) shrunk: usize,
    /// この描画で使った SVG の中の、描けなかった画像と、その SVG の名前。同じ画像は 1 つ。
    pub(crate) left_out: Vec<(ImageId, Option<String>)>,
    /// 先読みの結果を入れる間の、残す画素の量。画素を入れるたびに数え直すと手間が
    /// 画像の数の 2 乗になるので、1 度数えて足し引きする。`None` はまだ数えていない。
    kept: Option<u64>,
    /// テストで、残す量を数えるのに見た画素の数。
    #[cfg(test)]
    pub(crate) visited: std::cell::Cell<u64>,
    /// テストで、指紋が同じ別の画像を作るためのもの。
    #[cfg(test)]
    forced_id: Option<u64>,
}

impl ImageCache {
    pub(crate) fn new(limit: u64, budget: u64) -> Self {
        Self {
            cancel: None,
            gradient_columns: Default::default(),
            limit,
            held: 0,
            entries: HashMap::new(),
            order: BTreeMap::new(),
            clock: 0,
            drawn_after: None,
            since: None,
            plans: 0,
            turned: 0,
            turned_at: 0,
            planned: VecDeque::new(),
            keep_after: None,
            epoch: next_epoch(),
            failed: HashMap::new(),
            failures: 0,
            budget,
            left: budget,
            failed_left: budget,
            large: None,
            large_used: false,
            shrunk: 0,
            left_out: Vec::new(),
            kept: None,
            #[cfg(test)]
            visited: std::cell::Cell::new(0),
            #[cfg(test)]
            forced_id: None,
        }
    }

    /// 1 回の描画の始まり。
    pub(crate) fn begin(&mut self) {
        self.drawn_after = Some(self.clock);
        self.since.get_or_insert(self.clock);
        self.reset();
    }

    /// 1 回の先読みの始まり。追い出さない画素の境を返し、[`ImageCache::end_preload`] まで
    /// それより後に使った画素を追い出さない。
    pub(crate) fn begin_preload(&mut self) -> u64 {
        self.reset();
        let boundary = self.protected_after();
        self.plans += 1;
        self.planned.push_back(Planned {
            number: self.plans,
            keys: HashSet::new(),
        });
        if self.planned.len() > PLANS_REMEMBERED {
            self.planned.pop_front();
        }
        self.keep_after = Some(boundary);
        boundary
    }

    pub(crate) fn end_preload(&mut self) {
        self.keep_after = None;
    }

    /// 計画の結果を入れ始める。計画ごとに境が違うので、残す量は数え直す。
    pub(crate) fn resume(&mut self) {
        self.kept = None;
    }

    /// 今の計画に `image` を入れる。
    pub(crate) fn plan_image(&mut self, image: &ImageHandle, size: Option<(u32, u32)>) -> Key {
        let key = self.key(image, size);
        if let Some(plan) = self.planned.back_mut() {
            if plan.keys.len() < KEYS_PER_PLAN {
                plan.keys.insert(key);
            }
        }
        key
    }

    /// 今のまとまりで使っていない画像を描いた。それが計画に入っていれば、ページをめくった。
    /// 見開きのように、間に計画を作らずに次の計画の画像を描くのは、同じページの続き。
    fn drawn(&mut self, key: Key) {
        let found = self
            .planned
            .iter()
            .rev()
            .find(|plan| plan.keys.contains(&key));
        let Some(number) = found.map(|plan| plan.number) else {
            return;
        };
        if number > self.turned && self.plans != self.turned_at {
            self.since = self.drawn_after;
            self.turned_at = self.plans;
        }
        self.turned = self.turned.max(number);
    }

    fn entry_at(&self, used_at: u64, key: &Key) -> Option<&Entry> {
        let slots = self.entries.get(key)?;
        slots.iter().find(|entry| entry.used_at == used_at)
    }

    fn remove(&mut self, key: Key, used_at: u64) {
        self.order.remove(&used_at);
        let Some(slots) = self.entries.get_mut(&key) else {
            return;
        };
        if let Some(at) = slots.iter().position(|entry| entry.used_at == used_at) {
            self.held -= slots.remove(at).cost;
        }
        if slots.is_empty() {
            self.entries.remove(&key);
        }
    }

    /// これより後に使った画素は、見せているページの物。最後の描画の分は必ず残し、同じページの
    /// その前の描画（見開きの片側や、窓に分けた描画）の分は、新しい物から合わせて覚えの
    /// 半分まで残す。ページをめくったと分かるのは、計画に入っていた画像を描いたとき。半分に限る
    /// のは、それが分からないときに、残す量が増え続けて何も作れなくならないようにするため。
    fn protected_after(&self) -> u64 {
        // まだ描いていなければ、覚えの中はどれも先読みの画素なので、全部残す。
        let Some(last) = self.drawn_after else {
            return 0;
        };
        let since = self.since.unwrap_or(last);
        let mut held = 0_u64;
        for (&used_at, key) in self.order.range(..=last).rev() {
            if used_at <= since {
                break;
            }
            #[cfg(test)]
            self.visited.set(self.visited.get() + 1);
            // まだ描いていない先読みの画素は、今のページの分に数えない。
            let bytes = self
                .entry_at(used_at, key)
                .filter(|entry| !entry.pending)
                .map_or(0, |entry| entry.cost);
            held = held.saturating_add(bytes);
            if held > self.limit / 2 {
                return used_at;
            }
        }
        since
    }

    /// テストで、次の先読みが覚えに足せる量を見る。
    #[cfg(test)]
    pub(crate) fn free_for_a_preload(&self) -> u64 {
        self.room_after(self.protected_after())
    }

    /// `boundary` より後に使った画素を残すときに、覚えに足せる量。
    pub(crate) fn room_after(&self, boundary: u64) -> u64 {
        let kept: u64 = self
            .order
            .range(boundary.saturating_add(1)..)
            .filter_map(|(&used_at, key)| self.entry_at(used_at, key))
            .inspect(|_| {
                #[cfg(test)]
                self.visited.set(self.visited.get() + 1);
            })
            .map(|entry| entry.cost)
            .sum();
        self.limit.saturating_sub(kept)
    }

    /// テストで、覚えている失敗の数を見る。
    #[cfg(test)]
    pub(crate) fn failures(&self) -> usize {
        self.failures
    }

    pub(crate) fn epoch(&self) -> u64 {
        self.epoch
    }

    pub(crate) fn budget(&self) -> u64 {
        self.budget
    }

    fn reset(&mut self) {
        self.keep_after = None;
        self.left = self.budget;
        self.failed_left = self.budget;
        self.large_used = false;
        self.shrunk = 0;
        self.left_out.clear();
        self.kept = None;
    }

    /// 1 回の描画の終わり。覚えに入らない画像は、この描画で使わなければ手放す。
    /// 先読みは描画ではないので、呼ばない。
    pub(crate) fn end(&mut self) {
        if !self.large_used {
            self.large = None;
        }
    }

    pub(crate) fn clear(&mut self) {
        self.held = 0;
        self.entries.clear();
        self.order.clear();
        self.failed.clear();
        self.failures = 0;
        self.planned.clear();
        self.large = None;
        self.since = None;
        self.kept = None;
        self.turned = self.plans;
        self.turned_at = self.plans;
        self.epoch = next_epoch();
    }

    /// 先読みで画素にしても覚えに残らない画像。
    pub(crate) fn too_large_to_keep(&self, image: &ImageHandle, size: Option<(u32, u32)>) -> bool {
        bytes_of_size(image, size) > self.limit
    }

    /// `image` の画素。覚えに無ければ展開する。SVG の中の描けない画像は
    /// [`ImageCache::left_out`] に控える。`size` は SVG を描く大きさか、ほかの画像を縮める
    /// 段の大きさで、`None` なら元の大きさ。
    pub(crate) fn get(
        &mut self,
        image: &ImageHandle,
        size: Option<(u32, u32)>,
    ) -> Result<Arc<DecodedImage>, ErrorKind> {
        let pixels = self.pixels(image, size)?;
        self.note_left_out(image, &pixels);
        Ok(pixels)
    }

    /// `pixels`（`image` の画素）で描けなかった中の画像を控える。
    pub(crate) fn note_left_out(&mut self, image: &ImageHandle, pixels: &DecodedImage) {
        for inner in pixels.images_left_out() {
            if !self.left_out.iter().any(|(seen, _)| *seen == inner.id) {
                // 名前の無い中の画像は、SVG の名前で知らせる。
                let href = inner.href.clone();
                let href = href.or_else(|| image.href().map(str::to_string));
                self.left_out.push((inner.id, href));
            }
        }
    }

    fn pixels(
        &mut self,
        image: &ImageHandle,
        size: Option<(u32, u32)>,
    ) -> Result<Arc<DecodedImage>, ErrorKind> {
        // 画素を持つ画像は、覚えにも展開の量にも数えない。
        if image.holds_pixels() {
            return image.decode().map_err(|error| error.kind());
        }
        let key = self.key(image, size);
        if let Some(found) = self.lookup(key, image) {
            return found.map_err(|(kind, _)| kind);
        }
        self.drawn(key);
        // 大きい段か元の画素が残っていれば、ファイルを展開せずに作る。
        if let Some(pixels) = self.halve_from_larger(image, size) {
            self.keep(key, image, &pixels);
            return Ok(pixels);
        }
        if stopped(self.cancel.as_ref()) {
            return Err(ErrorKind::Cancelled);
        }
        let bytes = decode_cost(image, size);
        let left = take(self.left, self.budget, bytes)?;
        // 失敗が分かるまでに展開の仕事を全部することがあるので、失敗の残りが足りなければ
        // 試さない（覚えもしない）。
        let failed_left = take(self.failed_left, self.budget, bytes)?;
        if bytes_of_size(image, size) > self.limit {
            // 2 枚の大きい画像を同時に持たないように、先に手放す。
            self.large = None;
        }
        match decode(image, size, self.cancel.as_ref()) {
            Ok(pixels) => {
                self.left = left;
                self.keep(key, image, &pixels);
                Ok(pixels)
            }
            // 途中でやめたのは画像の失敗ではないので、覚えない。
            Err(ErrorKind::Cancelled) => Err(ErrorKind::Cancelled),
            // 展開できなかった画像は、成功の残りでなく失敗の残りから引く。
            Err(kind) => {
                self.failed_left = failed_left;
                self.remember_failure(key, image, kind);
                Err(kind)
            }
        }
    }

    /// 覚えにある、`size` の段より大きい画素。ラスター画像の段を作る元になる。
    pub(crate) fn larger(
        &self,
        image: &ImageHandle,
        size: Option<(u32, u32)>,
    ) -> Option<Arc<DecodedImage>> {
        let (width, _) = size.filter(|_| !image.is_scalable())?;
        let found = |size: (u32, u32)| {
            let key = (self.id_of(image), size.0, size.1);
            let slots = self.entries.get(&key);
            let entry = slots.and_then(|slots| slots.iter().find(|e| e.image.same_image(image)));
            let large = self.large.as_ref().filter(|(large_key, large, _)| {
                (large_key.1, large_key.2) == size && large.same_image(image)
            });
            entry
                .map(|entry| Arc::clone(&entry.pixels))
                .or_else(|| large.map(|(.., pixels)| Arc::clone(pixels)))
        };
        // 近い段から。
        (1..=SMALLEST_STEP)
            .rev()
            .map(|step| step_size(image, step))
            .filter(|step| step.0 > width)
            .find_map(found)
            .or_else(|| found((0, 0)))
    }

    fn halve_from_larger(
        &self,
        image: &ImageHandle,
        size: Option<(u32, u32)>,
    ) -> Option<Arc<DecodedImage>> {
        let from = self.larger(image, size)?;
        halved_to(&from, size?, self.cancel.as_ref()).ok()
    }

    /// 覚えにある画素か失敗。画素は使ったことにする。失敗には、覚えたときの画像の番号を付ける。
    pub(crate) fn lookup(
        &mut self,
        key: Key,
        image: &ImageHandle,
    ) -> Option<Result<Arc<DecodedImage>, (ErrorKind, ImageId)>> {
        let drawing = self.keep_after.is_none();
        let since = self.since.unwrap_or(0);
        let slots = self.entries.get_mut(&key);
        if let Some(entry) =
            slots.and_then(|slots| slots.iter_mut().find(|entry| entry.image.same_image(image)))
        {
            // 次からは指し先の比べで済むように、新しいほうの handle を持つ。
            entry.image = image.clone();
            // 先読みの計画で、見せているページの物でなければ、次のページの分。
            if self.keep_after.is_some_and(|after| entry.used_at <= after) {
                entry.pending = true;
            }
            let fresh = drawing && (entry.pending || entry.used_at <= since);
            if drawing {
                entry.pending = false;
            }
            self.clock += 1;
            self.order.remove(&entry.used_at);
            self.order.insert(self.clock, key);
            entry.used_at = self.clock;
            let pixels = Arc::clone(&entry.pixels);
            self.kept = None;
            if fresh {
                self.drawn(key);
            }
            return Some(Ok(pixels));
        }
        if let Some((large_key, large, pixels)) = &mut self.large {
            if (large_key.1, large_key.2) == (key.1, key.2) && large.same_image(image) {
                *large = image.clone();
                self.large_used = true;
                let pixels = Arc::clone(pixels);
                if drawing {
                    self.drawn(key);
                }
                return Some(Ok(pixels));
            }
        }
        let slots = self.failed.get_mut(&failure_key(key, image))?;
        let (failed, kind, id) = slots
            .iter_mut()
            .find(|(failed, ..)| failed.same_image(image))?;
        *failed = image.clone();
        let found = (*kind, *id);
        if drawing {
            self.drawn(key);
        }
        Some(Err(found))
    }

    /// 先読みで覚えの外で展開した結果を入れる。`boundary` より後に使った画素は追い出さず、
    /// 入りきらなければ捨てる。先に描画が作っていれば、それを残す。
    pub(crate) fn put(
        &mut self,
        image: &ImageHandle,
        size: Option<(u32, u32)>,
        made: Result<&Arc<DecodedImage>, ErrorKind>,
        boundary: u64,
    ) {
        let key = self.key(image, size);
        match made {
            Ok(pixels) => {
                let held = self.entries.get(&key);
                if held.is_some_and(|slots| slots.iter().any(|e| e.image.same_image(image))) {
                    return;
                }
                self.keep_after = Some(boundary);
                self.keep(key, image, pixels);
                self.keep_after = None;
                let clock = self.clock;
                let slots = self.entries.get_mut(&key);
                let added = slots.and_then(|slots| slots.iter_mut().find(|e| e.used_at == clock));
                if let Some(entry) = added.filter(|entry| entry.image.same_image(image)) {
                    entry.pending = true;
                }
            }
            Err(kind) => self.remember_failure(key, image, kind),
        }
    }

    fn remember_failure(&mut self, key: Key, image: &ImageHandle, kind: ErrorKind) {
        if self.failures >= MAX_REMEMBERED_FAILURES {
            self.failed.clear();
            self.failures = 0;
        }
        let slots = self.failed.entry(failure_key(key, image)).or_default();
        if slots.len() >= SLOTS {
            slots.remove(0);
            self.failures -= 1;
        }
        slots.push((image.clone(), kind, image.id()));
        self.failures += 1;
    }

    pub(crate) fn key(&self, image: &ImageHandle, size: Option<(u32, u32)>) -> Key {
        let (width, height) = size.unwrap_or((0, 0));
        (self.id_of(image), width, height)
    }

    fn id_of(&self, image: &ImageHandle) -> u64 {
        #[cfg(test)]
        if let Some(id) = self.forced_id {
            return id;
        }
        fingerprint(image)
    }

    fn keep(&mut self, key: Key, image: &ImageHandle, pixels: &Arc<DecodedImage>) {
        let bytes = cost(image, pixels.pixels().len() as u64);
        if bytes > self.limit {
            // 見積もりより大きく出来た画素で、見せているページの大きい画像を手放さない。
            if self.keep_after.is_some() {
                return;
            }
            self.large = Some((key, image.clone(), Arc::clone(pixels)));
            self.large_used = true;
            return;
        }
        // 先読みでは、残す画素を除いて全部出しても入らなければ、何も追い出さない。
        // 目印が同じ別の画像で席が埋まっていれば、いちばん古い物と入れ替える。
        let crowded = self
            .entries
            .get(&key)
            .filter(|slots| slots.len() >= SLOTS)
            .and_then(|slots| slots.iter().map(|entry| entry.used_at).min());
        // 入れた画素は境より後に使ったことになるので、残す量に足す。
        // 先読みでは、残す画素を除いて全部出しても入らなければ、何も追い出さない。
        if let Some(after) = self.keep_after {
            if crowded.is_some_and(|used_at| used_at > after) {
                return;
            }
            let kept = match self.kept {
                Some(kept) => kept,
                None => self.limit - self.room_after(after),
            };
            if kept.saturating_add(bytes) > self.limit {
                return;
            }
            self.kept = Some(kept + bytes);
        }
        if let Some(used_at) = crowded {
            self.remove(key, used_at);
        }
        while self.held + bytes > self.limit {
            let Some((&used_at, &oldest)) = self.order.first_key_value() else {
                break;
            };
            if self.keep_after.is_some_and(|after| used_at > after) {
                return;
            }
            self.remove(oldest, used_at);
        }
        self.clock += 1;
        self.held += bytes;
        self.order.insert(self.clock, key);
        self.entries.entry(key).or_default().push(Entry {
            image: image.clone(),
            pixels: Arc::clone(pixels),
            used_at: self.clock,
            cost: bytes,
            pending: false,
        });
    }
}

/// 段にした画素の、いちばん小さい段。元の大きさの 1/8。
pub(crate) const SMALLEST_STEP: u32 = 3;

/// `step` 回半分にした大きさ。
pub(crate) fn step_size(image: &ImageHandle, step: u32) -> (u32, u32) {
    (
        image.width().div_ceil(1 << step),
        image.height().div_ceil(1 << step),
    )
}

/// `pixels` がラスター画像の段の画素なら、元の 1 画素がその何画素にあたるか。
pub(crate) fn step_of(image: &ImageHandle, pixels: &DecodedImage) -> Option<f32> {
    if image.is_scalable() {
        return None;
    }
    let made = (pixels.width(), pixels.height());
    (0..=SMALLEST_STEP)
        .find(|&step| step_size(image, step) == made)
        .map(|step| 1.0 / (1 << step) as f32)
}

/// `from`（元の画素か段の画素）を `size` の段まで半分にする。半分を重ねるので、どの段から
/// 作っても同じ画素になる。
pub(crate) fn halved_to(
    from: &Arc<DecodedImage>,
    size: (u32, u32),
    cancel: Option<&CancelToken>,
) -> Result<Arc<DecodedImage>, ErrorKind> {
    let mut pixels = Arc::clone(from);
    while pixels.width() > size.0 || pixels.height() > size.1 {
        if stopped(cancel) {
            return Err(ErrorKind::Cancelled);
        }
        pixels = Arc::new(pixels.halved().map_err(|error| error.kind())?);
    }
    Ok(pixels)
}

/// 失敗を覚える見出し。ラスター画像の展開の失敗は、どの段でも同じ。
fn failure_key(key: Key, image: &ImageHandle) -> Key {
    if image.is_scalable() {
        key
    } else {
        (key.0, 0, 0)
    }
}

/// 覚えの見出しに使う目印。[`ImageHandle::id`] はラスター画像の中身を全部読むので、描画器の
/// 錠の中で呼ばないように、長さと所々のバイトから作る。同じ目印の別の画像は
/// [`ImageHandle::same_image`] で分ける。
fn fingerprint(image: &ImageHandle) -> u64 {
    const PIECES: usize = 8;
    const PIECE: usize = 32;
    // SVG と、画素を持つ画像の番号は、作るときに決まっている。
    let file = match image.encoded() {
        Ok(Some(file)) if !image.is_scalable() => file,
        _ => return image.cache_key().get(),
    };
    let bytes = file.bytes;
    let step = (bytes.len() / PIECES).max(PIECE);
    let sampled = bytes
        .chunks(step)
        .map(|chunk| &chunk[..chunk.len().min(PIECE)])
        .chain([&bytes[bytes.len().saturating_sub(PIECE)..]]);
    let head = (bytes.len() as u64) << 8 | u64::from(file.exif_orientation);
    let mut hash = head ^ 0xcbf2_9ce4_8422_2325;
    for chunk in sampled {
        // 引くたびに作るので、8 バイトずつ混ぜる。
        for word in chunk.chunks(8) {
            let mut bytes = [0; 8];
            bytes[..word.len()].copy_from_slice(word);
            hash = (hash ^ u64::from_le_bytes(bytes))
                .wrapping_mul(0x0000_0100_0000_01b3)
                .rotate_left(29);
        }
    }
    hash
}

/// 展開に引く量。SVG は出来上がりの画素でなく、描く仕事の見積もりを引く。
pub(crate) fn decode_cost(image: &ImageHandle, size: Option<(u32, u32)>) -> u64 {
    match size {
        Some((width, height)) => image.decode_cost((width, height)),
        None => image.decode_cost((image.width(), image.height())),
    }
}

/// `left` から `bytes` を引いた残り。予算の全部より重い画像も、まだ何も引いていなければ
/// 1 つは試す。そうしないと、いつまでも描かれない。
pub(crate) fn take(left: u64, budget: u64, bytes: u64) -> Result<u64, ErrorKind> {
    left.checked_sub(bytes)
        .or_else(|| (left == budget && budget > 0).then_some(0))
        .ok_or(ErrorKind::LimitExceeded)
}

pub(crate) fn decode(
    image: &ImageHandle,
    size: Option<(u32, u32)>,
    cancel: Option<&CancelToken>,
) -> Result<Arc<DecodedImage>, ErrorKind> {
    match size {
        Some((width, height)) if image.is_scalable() => image.decode_at((width, height)),
        // 最初の半分だけは、ファイルから読む所で作る（全部の大きさの RGBA を作らない）。残りの
        // 段は、取り消しを見ながら描画器で作る。復号は途中で止まらないので、前後で見る。
        Some(size) => {
            if stopped(cancel) {
                return Err(ErrorKind::Cancelled);
            }
            let first = (
                image.width().div_ceil(2).max(size.0),
                image.height().div_ceil(2).max(size.1),
            );
            let pixels = image
                .decode_halved((first.0, first.1))
                .map_err(|error| error.kind())?;
            if stopped(cancel) {
                return Err(ErrorKind::Cancelled);
            }
            return halved_to(&pixels, size, cancel);
        }
        None => image.decode(),
    }
    .map_err(|error| error.kind())
}

/// 覚えの 1 件として数える量の下限。画素が小さくても、管理の分と画像の分は持つ。
pub(crate) const ENTRY_FLOOR: u64 = 256;

/// 覚えと先読みの部屋で数える量。画素の量と、画像が持つファイルの量の、大きいほう。
/// 少なくとも [`ENTRY_FLOOR`]。
pub(crate) fn cost(image: &ImageHandle, pixel_bytes: u64) -> u64 {
    let file = image.encoded().ok().flatten();
    let file = file.map_or(0, |file| file.bytes.len() as u64);
    pixel_bytes.max(file).max(ENTRY_FLOOR)
}

/// `size` の画素を作って覚えるときに数える量（[`cost`]）。灰の画素は 1 画素 1 バイト。
pub(crate) fn bytes_of_size(image: &ImageHandle, size: Option<(u32, u32)>) -> u64 {
    let (width, height) = size.unwrap_or((image.width(), image.height()));
    let pixel = image.pixel_format().bytes_per_pixel() as u64;
    cost(image, u64::from(width) * u64::from(height) * pixel)
}

impl std::fmt::Debug for ImageCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageCache")
            .field("images", &self.order.len())
            .field("bytes", &self.held)
            .field("limit", &self.limit)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(shade: u8) -> ImageHandle {
        let mut pixmap = tiny_skia::Pixmap::new(4, 4).unwrap();
        pixmap.fill(tiny_skia::Color::from_rgba8(shade, shade, shade, 255));
        ImageHandle::from_encoded(pixmap.encode_png().unwrap()).unwrap()
    }

    #[test]
    fn images_with_the_same_fingerprint_keep_their_own_pixels() {
        let (dark, light) = (png(10), png(200));
        // 覚えに入る大きさと、入らない大きさ。
        for limit in [1024, 0] {
            let mut cache = ImageCache::new(limit, 1024);
            cache.forced_id = Some(1);
            cache.begin();
            for (image, shade) in [(&dark, 10), (&light, 200), (&dark, 10)] {
                assert_eq!(
                    cache.get(image, None).unwrap().pixels()[0],
                    shade,
                    "limit {limit}"
                );
            }
            cache.end();
        }
    }

    #[test]
    fn images_with_the_same_fingerprint_are_not_decoded_again() {
        let (dark, light) = (png(10), png(200));
        // 1 回の描画では 1 枚しか展開できない。
        let mut cache = ImageCache::new(1024, 1);
        cache.forced_id = Some(1);
        cache.begin();
        let first = cache.get(&dark, None).unwrap();
        assert!(cache.get(&light, None).is_err());
        cache.end();
        cache.begin();
        assert!(Arc::ptr_eq(&first, &cache.get(&dark, None).unwrap()));
        let second = cache.get(&light, None).unwrap();
        cache.end();
        cache.begin();
        assert!(Arc::ptr_eq(&first, &cache.get(&dark, None).unwrap()));
        assert!(Arc::ptr_eq(&second, &cache.get(&light, None).unwrap()));
        cache.end();
        // 先読みで入れた同じ目印の画像は、見せている画素を外さない。
        let third = png(100);
        let boundary = cache.begin_preload();
        cache.end_preload();
        cache.put(&third, None, Ok(&third.decode().unwrap()), boundary);
        cache.begin();
        assert!(Arc::ptr_eq(&first, &cache.get(&dark, None).unwrap()));
        assert!(Arc::ptr_eq(&second, &cache.get(&light, None).unwrap()));
        cache.end();
    }

    #[test]
    fn failures_of_images_with_the_same_fingerprint_are_all_remembered() {
        // 頭だけ読める PNG を、色を変えて 4 つ。
        let broken: Vec<_> = [10, 80, 150, 220]
            .into_iter()
            .map(|shade| {
                let file = png(shade).encoded().unwrap().unwrap().bytes;
                ImageHandle::from_encoded(file[..file.len() - 20].to_vec()).unwrap()
            })
            .collect();
        let mut cache = ImageCache::new(1024, 1024);
        cache.forced_id = Some(1);
        cache.begin();
        for image in &broken {
            assert!(cache.get(image, None).is_err());
        }
        cache.end();
        cache.begin();
        for image in &broken {
            let key = cache.key(image, None);
            assert!(matches!(cache.lookup(key, image), Some(Err(_))));
        }
        cache.end();
    }

    #[test]
    fn an_image_too_large_to_keep_stays_while_drawings_use_it() {
        let large = png(1);
        let mut cache = ImageCache::new(0, 64);
        let draw = |cache: &mut ImageCache, image: Option<&ImageHandle>| {
            cache.begin();
            let pixels = image.map(|image| cache.get(image, None).unwrap());
            cache.end();
            pixels
        };
        let first = draw(&mut cache, Some(&large)).unwrap();
        let second = draw(&mut cache, Some(&large)).unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        draw(&mut cache, None);
        let third = draw(&mut cache, Some(&large)).unwrap();
        assert!(!Arc::ptr_eq(&first, &third));
    }

    #[test]
    fn a_step_made_from_larger_pixels_is_the_same_as_from_the_file() {
        let mut pixmap = tiny_skia::Pixmap::new(37, 23).unwrap();
        for (i, byte) in pixmap.data_mut().iter_mut().enumerate() {
            *byte = if i % 4 == 3 {
                255
            } else {
                (i * 31 % 251) as u8
            };
        }
        let image = ImageHandle::from_encoded(pixmap.encode_png().unwrap()).unwrap();
        let size = |step| (step > 0).then(|| step_size(&image, step));
        for step in 1..=SMALLEST_STEP {
            let from_file = decode(&image, size(step), None).unwrap();
            // 元の画素と、途中の段の、どれを覚えていても。
            for larger in 0..step {
                let mut cache = ImageCache::new(1 << 20, 1 << 20);
                cache.begin();
                cache.get(&image, size(larger)).unwrap();
                // 展開の量を使い切っていても作れる。
                cache.left = 0;
                cache.failed_left = 0;
                let made = cache.get(&image, size(step)).unwrap();
                cache.end();
                assert_eq!(made.pixels(), from_file.pixels(), "{step} from {larger}");
                assert_eq!(
                    (made.width(), made.height()),
                    step_size(&image, step),
                    "{step} from {larger}"
                );
            }
        }
    }

    #[test]
    fn a_gray_image_takes_one_byte_a_pixel_of_the_cache() {
        let file = |shade| {
            let mut bytes = std::io::Cursor::new(Vec::new());
            image::GrayImage::from_pixel(32, 32, image::Luma([shade]))
                .write_to(&mut bytes, image::ImageFormat::Png)
                .unwrap();
            ImageHandle::from_encoded(bytes.into_inner()).unwrap()
        };
        let gray = file(90);
        // 1024 バイトの覚えに、32 × 32 の灰はちょうど入る。
        let mut cache = ImageCache::new(1024, 1 << 20);
        assert!(!cache.too_large_to_keep(&gray, None));
        assert!(!cache.too_large_to_keep(&gray, Some((32, 32))));
        cache.begin();
        cache.get(&gray, None).unwrap();
        cache.end();
        assert_eq!(cache.held, 1024);
        assert_eq!(bytes_of_size(&gray, Some((24, 24))), 576);
        // 復号の予算（仕事の量）は、形に関わらず画素の数の 4 倍。
        assert_eq!(gray.decode_cost((32, 32)), 4096);
        // 2 枚で 8192。8191 では 2 枚目を復号しない。
        let mut cache = ImageCache::new(1024, 8191);
        cache.begin();
        cache.get(&gray, None).unwrap();
        assert!(matches!(
            cache.get(&file(91), None),
            Err(ErrorKind::LimitExceeded)
        ));
    }

    #[test]
    fn the_room_counted_before_decoding_is_that_of_the_pixels_made() {
        let file = |picture: image::DynamicImage| {
            let mut bytes = std::io::Cursor::new(Vec::new());
            picture
                .write_to(&mut bytes, image::ImageFormat::Png)
                .unwrap();
            ImageHandle::from_encoded(bytes.into_inner()).unwrap()
        };
        let gray = file(image::GrayImage::new(33, 17).into());
        let color = file(image::RgbImage::new(33, 17).into());
        for image in [gray, color] {
            // 元の大きさと、半分と 1/4 の段。
            for size in [None, Some((17, 9)), Some((9, 5))] {
                let made = decode(&image, size, None).unwrap();
                let made = cost(&image, made.pixels().len() as u64);
                assert_eq!(bytes_of_size(&image, size), made);
            }
        }
    }

    #[test]
    fn a_kept_image_counts_more_than_its_pixels() {
        let dot = |shade| {
            let mut bytes = std::io::Cursor::new(Vec::new());
            image::GrayImage::from_pixel(1, 1, image::Luma([shade]))
                .write_to(&mut bytes, image::ImageFormat::Png)
                .unwrap();
            ImageHandle::from_encoded(bytes.into_inner()).unwrap()
        };
        let mut cache = ImageCache::new(1 << 20, 1 << 20);
        cache.begin();
        cache.get(&dot(1), None).unwrap();
        cache.get(&dot(2), None).unwrap();
        cache.end();
        // 画素は 1 バイトずつ。覚えの 1 件ごとの管理の分も数える。
        assert!(cache.held >= 2 * 256, "{}", cache.held);
        // 覚えに入る件数は、量の上限で決まる。
        let mut cache = ImageCache::new(1024, 1 << 20);
        cache.begin();
        for shade in 0..16 {
            cache.get(&dot(shade), None).unwrap();
        }
        cache.end();
        assert!(cache.order.len() <= 4, "{}", cache.order.len());
    }
}
