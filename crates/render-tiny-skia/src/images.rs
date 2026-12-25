//! 画像の画素の覚え。組んだページは画像のファイルを持つだけなので、描くときに画素にする。

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use hayate_kumihan::display::{DecodedImage, ImageHandle, ImageId};
use hayate_kumihan::ErrorKind;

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
    entries: HashMap<ImageId, Entry>,
    /// 使った順（古いものが先）。
    order: BTreeMap<u64, ImageId>,
    clock: u64,
    /// 展開できなかった画像。2 度は試さない。
    failed: HashMap<ImageId, (ImageHandle, ErrorKind)>,
    /// 1 回の描画で新しく展開してよい量（バイト）と、その残り。
    budget: u64,
    left: u64,
    /// 展開に失敗した画像に使える残り（バイト）。成功の残りと同じ大きさで、別に数える。
    failed_left: u64,
    /// 覚えに入らない大きさの画像のうち、最後に展開した 1 枚。次の描画で
    /// 使われなければ手放す。同じページを窓に分けて描くときに、展開し直さないためのもの。
    large: Option<(ImageHandle, Arc<DecodedImage>)>,
    large_used: bool,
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
            failed: HashMap::new(),
            budget,
            left: budget,
            failed_left: budget,
            large: None,
            large_used: false,
            #[cfg(test)]
            forced_id: None,
        }
    }

    /// 1 回の描画（か先読み）の始まり。
    pub(crate) fn begin(&mut self) {
        self.left = self.budget;
        self.failed_left = self.budget;
        self.large_used = false;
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
    pub(crate) fn too_large_to_keep(&self, image: &ImageHandle) -> bool {
        bytes_of(image) > self.limit
    }

    /// `image` の画素。覚えに無ければ展開する。
    pub(crate) fn get(&mut self, image: &ImageHandle) -> Result<Arc<DecodedImage>, ErrorKind> {
        // 画素を持つ画像は、覚えにも展開の量にも数えない。
        if image.holds_pixels() {
            return image.decode().map_err(|error| error.kind());
        }
        let id = self.id_of(image);
        if let Some(entry) = self.entries.get_mut(&id) {
            if entry.image.same_image(image) {
                // 次からは指し先の比べで済むように、新しいほうの handle を持つ。
                entry.image = image.clone();
                self.clock += 1;
                self.order.remove(&entry.used_at);
                self.order.insert(self.clock, id);
                entry.used_at = self.clock;
                return Ok(Arc::clone(&entry.pixels));
            }
        }
        if let Some((large, pixels)) = &mut self.large {
            if large.same_image(image) {
                *large = image.clone();
                self.large_used = true;
                return Ok(Arc::clone(pixels));
            }
        }
        if let Some((failed, kind)) = self.failed.get_mut(&id) {
            if failed.same_image(image) {
                *failed = image.clone();
                return Err(*kind);
            }
        }
        let bytes = bytes_of(image);
        let left = self
            .left
            .checked_sub(bytes)
            .ok_or(ErrorKind::LimitExceeded)?;
        // 失敗が分かるまでに展開の仕事を全部することがあるので、失敗の残りが足りなければ
        // 試さない（覚えもしない）。
        let failed_left = self
            .failed_left
            .checked_sub(bytes)
            .ok_or(ErrorKind::LimitExceeded)?;
        if bytes > self.limit {
            // 2 枚の大きい画像を同時に持たないように、先に手放す。
            self.large = None;
        }
        match image.decode() {
            Ok(pixels) => {
                self.left = left;
                self.keep(id, image, &pixels);
                Ok(pixels)
            }
            // 展開できなかった画像は、成功の残りでなく失敗の残りから引く。
            Err(error) => {
                self.failed_left = failed_left;
                if self.failed.len() >= MAX_REMEMBERED_FAILURES {
                    self.failed.clear();
                }
                self.failed.insert(id, (image.clone(), error.kind()));
                Err(error.kind())
            }
        }
    }

    fn id_of(&self, image: &ImageHandle) -> ImageId {
        #[cfg(test)]
        if let Some(id) = self.forced_id {
            return id;
        }
        image.id()
    }

    fn keep(&mut self, id: ImageId, image: &ImageHandle, pixels: &Arc<DecodedImage>) {
        let bytes = pixels.rgba().len() as u64;
        if bytes > self.limit {
            self.large = Some((image.clone(), Arc::clone(pixels)));
            self.large_used = true;
            return;
        }
        // 指紋が同じ別の画像の画素があれば、置き換える。
        if let Some(entry) = self.entries.remove(&id) {
            self.order.remove(&entry.used_at);
            self.held -= entry.pixels.rgba().len() as u64;
        }
        while self.held + bytes > self.limit {
            let Some((_, oldest)) = self.order.pop_first() else {
                break;
            };
            if let Some(entry) = self.entries.remove(&oldest) {
                self.held -= entry.pixels.rgba().len() as u64;
            }
        }
        self.clock += 1;
        self.held += bytes;
        self.order.insert(self.clock, id);
        self.entries.insert(
            id,
            Entry {
                image: image.clone(),
                pixels: Arc::clone(pixels),
                used_at: self.clock,
            },
        );
    }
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
                assert_eq!(cache.get(image).unwrap().rgba()[0], shade, "limit {limit}");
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
            let pixels = image.map(|image| cache.get(image).unwrap());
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
