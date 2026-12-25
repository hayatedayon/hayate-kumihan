//! 画像の画素の覚え。組んだページは画像のファイルを持つだけなので、描くときに画素にする。

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use hayate_kumihan::display::{DecodedImage, ImageHandle, ImageId};
use hayate_kumihan::ErrorKind;

/// 覚えの見出し。SVG は描く大きさごとの絵で、ほかの画像は大きさを 0 とする。
type Key = (ImageId, u32, u32);

/// 覚えておく失敗の数の上限。超えたら忘れて、次に出たときにもう一度試す。
const MAX_REMEMBERED_FAILURES: usize = 4096;

struct Entry {
    /// 画素を作った画像。指紋が同じ別の画像には、この画素を出さない。
    image: ImageHandle,
    pixels: Arc<DecodedImage>,
    used_at: u64,
}

pub(crate) struct ImageCache {
    /// 覚えておく画素の量の上限（バイト）。
    limit: u64,
    held: u64,
    entries: HashMap<Key, Entry>,
    /// 使った順（古いものが先）。
    order: BTreeMap<u64, Key>,
    clock: u64,
    /// 最後の描画が始まったときの時刻。これより後に使った画素は、見せているページの物。
    drawn_after: Option<u64>,
    /// 先読みの間は、これより後に使った画素を追い出さない。描画の間は `None`。
    keep_after: Option<u64>,
    /// 先読みの間の、追い出さない画素の量。画像ごとに覚えの全部を数え直さないように持つ。
    kept: u64,
    /// 展開できなかった画像。2 度は試さない。
    failed: HashMap<Key, (ImageHandle, ErrorKind)>,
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
    /// テストで、指紋が同じ別の画像を作るためのもの。
    #[cfg(test)]
    forced_id: Option<ImageId>,
}

impl ImageCache {
    pub(crate) fn new(limit: u64, budget: u64) -> Self {
        Self {
            limit,
            held: 0,
            entries: HashMap::new(),
            order: BTreeMap::new(),
            clock: 0,
            drawn_after: None,
            keep_after: None,
            kept: 0,
            failed: HashMap::new(),
            budget,
            left: budget,
            failed_left: budget,
            large: None,
            large_used: false,
            shrunk: 0,
            left_out: Vec::new(),
            #[cfg(test)]
            forced_id: None,
        }
    }

    /// 1 回の描画の始まり。
    pub(crate) fn begin(&mut self) {
        self.drawn_after = Some(self.clock);
        self.reset();
    }

    /// 1 回の先読みの始まり。最後の描画で使った画素と、この先読みで使った画素は追い出さない。
    pub(crate) fn begin_preload(&mut self) {
        self.reset();
        // まだ描いていなければ、覚えの中はどれも先読みの画素なので、全部残す。
        let after = self.drawn_after.unwrap_or(0);
        self.keep_after = Some(after);
        self.kept = self
            .entries
            .values()
            .filter(|entry| entry.used_at > after)
            .map(|entry| entry.pixels.rgba().len() as u64)
            .sum();
    }

    fn reset(&mut self) {
        self.keep_after = None;
        self.left = self.budget;
        self.failed_left = self.budget;
        self.large_used = false;
        self.shrunk = 0;
        self.left_out.clear();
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
        self.large = None;
    }

    /// 先読みで画素にしても覚えに残らない画像。
    pub(crate) fn too_large_to_keep(&self, image: &ImageHandle, size: Option<(u32, u32)>) -> bool {
        bytes_of_size(image, size.filter(|_| image.is_scalable())) > self.limit
    }

    /// 先読みで、追い出さずに `image` を覚えに足せるか（もう持っている画像は足せる）。
    pub(crate) fn has_room(&self, image: &ImageHandle, size: Option<(u32, u32)>) -> bool {
        if self.keep_after.is_none() {
            return true;
        }
        let size = size.filter(|_| image.is_scalable());
        let (width, height) = size.unwrap_or((0, 0));
        let held = self.entries.get(&(self.id_of(image), width, height));
        if held.is_some_and(|entry| entry.image.same_image(image)) {
            return true;
        }
        self.kept.saturating_add(bytes_of_size(image, size)) <= self.limit
    }

    /// `image` の画素。覚えに無ければ展開する。SVG の中の描けない画像は
    /// [`ImageCache::left_out`] に控える。`size` は SVG を描く大きさで、
    /// `None` なら元の大きさ。ほかの画像では使わない。
    pub(crate) fn get(
        &mut self,
        image: &ImageHandle,
        size: Option<(u32, u32)>,
    ) -> Result<Arc<DecodedImage>, ErrorKind> {
        let pixels = self.pixels(image, size)?;
        for inner in pixels.images_left_out() {
            if !self.left_out.iter().any(|(seen, _)| *seen == inner.id) {
                // 名前の無い中の画像は、SVG の名前で知らせる。
                let href = inner.href.clone();
                let href = href.or_else(|| image.href().map(str::to_string));
                self.left_out.push((inner.id, href));
            }
        }
        Ok(pixels)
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
        let size = size.filter(|_| image.is_scalable());
        let (width, height) = size.unwrap_or((0, 0));
        let key = (self.id_of(image), width, height);
        if let Some(entry) = self.entries.get_mut(&key) {
            if entry.image.same_image(image) {
                if self.keep_after.is_some_and(|after| entry.used_at <= after) {
                    self.kept += entry.pixels.rgba().len() as u64;
                }
                // 次からは指し先の比べで済むように、新しいほうの handle を持つ。
                entry.image = image.clone();
                self.clock += 1;
                self.order.remove(&entry.used_at);
                self.order.insert(self.clock, key);
                entry.used_at = self.clock;
                return Ok(Arc::clone(&entry.pixels));
            }
        }
        if let Some((large_key, large, pixels)) = &mut self.large {
            if (large_key.1, large_key.2) == (width, height) && large.same_image(image) {
                *large = image.clone();
                self.large_used = true;
                return Ok(Arc::clone(pixels));
            }
        }
        if let Some((failed, kind)) = self.failed.get_mut(&key) {
            if failed.same_image(image) {
                *failed = image.clone();
                return Err(*kind);
            }
        }
        // SVG は出来上がりの画素でなく、描く仕事の見積もりを引く。
        let bytes = match size {
            Some((width, height)) => image.decode_cost(width, height),
            None => image.decode_cost(image.width(), image.height()),
        };
        // 予算の全部より重い画像も、まだ何も引いていなければ 1 つは試す。そうしないと、
        // いつまでも描かれない。
        let take = |left: u64, budget: u64| {
            left.checked_sub(bytes)
                .or_else(|| (left == budget && budget > 0).then_some(0))
                .ok_or(ErrorKind::LimitExceeded)
        };
        let left = take(self.left, self.budget)?;
        // 失敗が分かるまでに展開の仕事を全部することがあるので、失敗の残りが足りなければ
        // 試さない（覚えもしない）。
        let failed_left = take(self.failed_left, self.budget)?;
        if bytes_of_size(image, size) > self.limit {
            // 2 枚の大きい画像を同時に持たないように、先に手放す。
            self.large = None;
        }
        let decoded = match size {
            Some((width, height)) => image.decode_at(width, height),
            None => image.decode(),
        };
        match decoded {
            Ok(pixels) => {
                self.left = left;
                self.keep(key, image, &pixels);
                Ok(pixels)
            }
            // 展開できなかった画像は、成功の残りでなく失敗の残りから引く。
            Err(error) => {
                self.failed_left = failed_left;
                if self.failed.len() >= MAX_REMEMBERED_FAILURES {
                    self.failed.clear();
                }
                self.failed.insert(key, (image.clone(), error.kind()));
                Err(error.kind())
            }
        }
    }

    fn id_of(&self, image: &ImageHandle) -> ImageId {
        #[cfg(test)]
        if let Some(id) = self.forced_id {
            return id;
        }
        image.cache_key()
    }

    fn keep(&mut self, key: Key, image: &ImageHandle, pixels: &Arc<DecodedImage>) {
        let bytes = pixels.rgba().len() as u64;
        if bytes > self.limit {
            // 見積もりより大きく出来た画素で、見せているページの大きい画像を手放さない。
            if self.keep_after.is_some() {
                return;
            }
            self.large = Some((key, image.clone(), Arc::clone(pixels)));
            self.large_used = true;
            return;
        }
        // 指紋が同じ別の画像の画素があれば、置き換える。
        if let Some(entry) = self.entries.remove(&key) {
            self.order.remove(&entry.used_at);
            self.held -= entry.pixels.rgba().len() as u64;
            if self.keep_after.is_some_and(|after| entry.used_at > after) {
                self.kept -= entry.pixels.rgba().len() as u64;
            }
        }
        while self.held + bytes > self.limit {
            let Some((&used_at, _)) = self.order.first_key_value() else {
                break;
            };
            if self.keep_after.is_some_and(|after| used_at > after) {
                return;
            }
            let Some((_, oldest)) = self.order.pop_first() else {
                break;
            };
            if let Some(entry) = self.entries.remove(&oldest) {
                self.held -= entry.pixels.rgba().len() as u64;
            }
        }
        if self.keep_after.is_some() {
            self.kept += bytes;
        }
        self.clock += 1;
        self.held += bytes;
        self.order.insert(self.clock, key);
        self.entries.insert(
            key,
            Entry {
                image: image.clone(),
                pixels: Arc::clone(pixels),
                used_at: self.clock,
            },
        );
    }
}

/// 出来上がりの画素のバイト数。
fn bytes_of_size(image: &ImageHandle, size: Option<(u32, u32)>) -> u64 {
    size.map_or_else(
        || bytes_of(image),
        |(width, height)| u64::from(width) * u64::from(height) * 4,
    )
}

fn bytes_of(image: &ImageHandle) -> u64 {
    u64::from(image.width()) * u64::from(image.height()) * 4
}

impl std::fmt::Debug for ImageCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageCache")
            .field("images", &self.entries.len())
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
            cache.forced_id = Some(dark.id());
            cache.begin();
            for (image, shade) in [(&dark, 10), (&light, 200), (&dark, 10)] {
                assert_eq!(
                    cache.get(image, None).unwrap().rgba()[0],
                    shade,
                    "limit {limit}"
                );
            }
            cache.end();
        }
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
}
