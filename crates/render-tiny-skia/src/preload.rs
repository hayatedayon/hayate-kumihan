//! 描画の前に画像の画素を作る。覚えを借りるのは計画を作るときと画素を入れるときだけで、
//! 展開はその外でできる。

use std::collections::HashMap;
use std::sync::Arc;

use hayate_kumihan::display::{DecodedImage, ImageHandle, ImageId};
use hayate_kumihan::{CancelToken, ErrorKind, Item, Page, Result};

use crate::images::{bytes_of_size, cost, decode, decode_cost, halved_to, take};
use crate::stopped;
use crate::{
    cache_size, catch_render, check_scale, svg_size, RenderOptions, RenderReport, Renderer,
};

/// The images of a page to decode, from
/// [`Renderer::plan_preload`]. It borrows nothing from the renderer, so it can
/// be sent to another thread and [decoded](PreloadPlan::decode) there.
/// Dropping it leaves nothing reserved in the renderer.
#[derive(Debug)]
#[must_use = "a plan decodes nothing until it is decoded"]
pub struct PreloadPlan {
    jobs: Vec<Job>,
    spend: Spend,
    batch: Batch,
    /// テストで、展開の途中で待たせるためのもの。
    #[cfg(test)]
    before_each: Option<Hook>,
}

#[cfg(test)]
struct Hook(Box<dyn FnMut() + Send>);

#[cfg(test)]
impl std::fmt::Debug for Hook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Hook")
    }
}

/// The decoded images of a [`PreloadPlan`], to hand to
/// [`Renderer::keep_preloaded`]. It holds their pixels until then.
#[derive(Debug)]
#[must_use = "the pixels are lost unless the renderer keeps them"]
pub struct Preloaded {
    made: Vec<(Job, Outcome)>,
    batch: Batch,
}

/// 1 回の先読みで、計画から画素を入れるまで持ち回る物。
#[derive(Debug)]
struct Batch {
    epoch: u64,
    /// これより後に覚えで使った画素は追い出さない。
    boundary: u64,
    report: RenderReport,
    shrunk: usize,
    left_out: Vec<(ImageId, Option<String>)>,
}

/// 展開する画像 1 つ。
#[derive(Debug)]
struct Job {
    image: ImageHandle,
    href: Option<String>,
    size: Option<(u32, u32)>,
    /// 覚えにあった大きい画素。あれば、ファイルを展開せずに段を作る。
    larger: Option<Arc<DecodedImage>>,
    /// ページに出てくる回数。報告は出てくるたびに数える。
    times: usize,
}

#[derive(Debug)]
enum Outcome {
    Made(Arc<DecodedImage>),
    /// 展開に失敗した。覚えて、2 度は試さない。
    Failed(ErrorKind),
    /// 予算が足りないなどで作らなかった。覚えない。
    Refused(ErrorKind),
}

/// 1 回の先読みで使える量の残り。
#[derive(Debug)]
struct Spend {
    budget: u64,
    left: u64,
    failed_left: u64,
    /// 追い出さない画素のほかに、覚えに足せる量。
    room: u64,
}

impl Spend {
    /// 覚えに残せない画像は、展開しても描画の前に消えるので `None`。後ろの小さい画像は、
    /// 入ることがある。
    ///
    /// 縮めている途中で取り消したときも `None`。失敗としては覚えず、予算も引かない。
    fn run(&mut self, job: &Job, cancel: Option<&CancelToken>) -> Option<Outcome> {
        if bytes_of_size(&job.image, job.size) > self.room {
            return None;
        }
        if let (Some(larger), Some(size)) = (&job.larger, job.size) {
            return Some(match halved_to(larger, size, cancel) {
                Err(ErrorKind::Cancelled) => return None,
                Ok(pixels) => {
                    let made = cost(&job.image, pixels.pixels().len() as u64);
                    self.room = self.room.saturating_sub(made);
                    Outcome::Made(pixels)
                }
                Err(kind) => Outcome::Refused(kind),
            });
        }
        let bytes = decode_cost(&job.image, job.size);
        let left = take(self.left, self.budget, bytes);
        let failed_left = take(self.failed_left, self.budget, bytes);
        let (left, failed_left) = match (left, failed_left) {
            (Ok(left), Ok(failed_left)) => (left, failed_left),
            (Err(kind), _) | (_, Err(kind)) => return Some(Outcome::Refused(kind)),
        };
        Some(match decode(&job.image, job.size, cancel) {
            Err(ErrorKind::Cancelled) => return None,
            Ok(pixels) => {
                self.left = left;
                let made = cost(&job.image, pixels.pixels().len() as u64);
                self.room = self.room.saturating_sub(made);
                Outcome::Made(pixels)
            }
            Err(kind) => {
                self.failed_left = failed_left;
                Outcome::Failed(kind)
            }
        })
    }
}

impl PreloadPlan {
    /// Whether there is no image to decode, so that no thread is needed.
    /// [`Renderer::keep_preloaded`] is still how the report of the plan is
    /// had.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty()
    }

    /// Decode the images of the plan. The renderer is not needed, so it can
    /// go on drawing meanwhile. When `cancel` is cancelled, the images not yet
    /// started are left for the drawing. The one being made is finished, unless
    /// it is being shrunk, in which case it is given up and left too.
    ///
    /// Cancelling is not an error here: the images made until then are good,
    /// and [`Renderer::keep_preloaded`] keeps them.
    ///
    /// Until [`Renderer::keep_preloaded`] takes them, the pixels made here are
    /// held beside the renderer's image cache. For one plan they are about as
    /// many bytes as the [cache](crate::RendererOptions::with_image_cache) at
    /// the most; every plan held at the same time can add as much again, so
    /// hold one at a time to bound the memory. The image the cache holds when
    /// it is larger than the whole cache, and what decoding one image needs
    /// while it runs, come on top.
    #[must_use = "the pixels are lost unless the renderer keeps them"]
    pub fn decode(mut self, cancel: &CancelToken) -> Preloaded {
        let mut made = Vec::new();
        for job in self.jobs {
            if cancel.is_cancelled() {
                break;
            }
            #[cfg(test)]
            if let Some(Hook(before)) = &mut self.before_each {
                before();
            }
            let spend = &mut self.spend;
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                spend.run(&job, Some(cancel))
            }))
            .unwrap_or(Some(Outcome::Refused(ErrorKind::Panicked)));
            if let Some(outcome) = outcome {
                // 失敗の報告に使う番号はファイルを全部読むので、錠の外で作っておく。
                if !matches!(outcome, Outcome::Made(_)) {
                    let _ = job.image.id();
                }
                made.push((job, outcome));
            }
        }
        Preloaded {
            made,
            batch: self.batch,
        }
    }
}

impl Renderer {
    /// Make the pixels of the images of `page` and keep them in the [image
    /// cache](crate::RendererOptions::with_image_cache) before the page is
    /// drawn, for example while the reader is still on the page before it.
    /// `options` are the ones the page will be drawn with: an SVG is drawn
    /// here at the size it has at their scale. A window in them is not looked
    /// at: the images of the whole page are made. An image larger than the
    /// whole cache is left for the drawing.
    ///
    /// Some pixels are not pushed out of the cache: an image that would need
    /// them to be is left for the drawing, and preloading goes on with the
    /// ones after it. These are the pixels used since the last drawing began,
    /// and, newest first, those of the earlier drawings of the same page (the
    /// other page of a spread, or other windows), up to half of the cache. A
    /// page counts as turned when a drawing uses an image that one of the last
    /// preloads was asked for and that the page shown so far has not used. So
    /// a large image is not preloaded when it does not fit beside those pixels
    /// (in a book of one large image a page, give the cache room for two).
    /// Preloaded pixels that were not drawn can stay until the next page turn.
    ///
    /// The renderer notices a page turn by its drawing. So draw a page before
    /// you ask for the next one, and draw both pages of a spread before that
    /// too. When a turn is not noticed, one preload can be skipped, or the
    /// pixels of an earlier page stay a little longer. This can also happen
    /// right after a jump or a step back, and when a page draws an image that
    /// the next one uses too for the first time, or again after it was
    /// dropped. The next page turn puts it right.
    ///
    /// Of the report, only [`images_not_drawn`](RenderReport::images_not_drawn),
    /// [`image_failures`](RenderReport::image_failures) and
    /// [`images_shrunk`](RenderReport::images_shrunk) are filled in.
    ///
    /// A renderer is used by one thread at a time, and this decodes while it
    /// holds the renderer. To decode on another thread without making the
    /// drawings wait, use [`Renderer::plan_preload`],
    /// [`PreloadPlan::decode`] and [`Renderer::keep_preloaded`]. Where there
    /// are no threads, as in WebAssembly, call this after the page was shown.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when the scale is not one
    /// [`Renderer::render`] takes, and [`ErrorKind::Panicked`] when something
    /// panicked (the renderer stays usable).
    pub fn preload(&mut self, page: &Page, options: &RenderOptions) -> Result<RenderReport> {
        let PreloadPlan {
            jobs,
            mut spend,
            mut batch,
            ..
        } = self.plan_preload(page, options)?;
        catch_render(|| {
            self.resume(&mut batch);
            // 1 枚ずつ入れて、覚えの外に持つ画素を増やさない。
            for job in jobs {
                if stopped(options.cancel_token()) {
                    break;
                }
                if let Some(outcome) = spend.run(&job, options.cancel_token()) {
                    self.settle(&job, outcome, batch.boundary);
                }
            }
            Ok(())
        })?;
        let report = self.finish();
        if stopped(options.cancel_token()) {
            return Err(crate::cancelled());
        }
        Ok(report)
    }

    /// The first of the three steps of a preload that decodes outside the
    /// renderer: look at which images of `page` the [image
    /// cache](crate::RendererOptions::with_image_cache) lacks. It decodes
    /// nothing and returns at once. See [`Renderer::preload`] for `options`
    /// and for what stays in the cache.
    ///
    /// ```
    /// use std::sync::{Arc, Mutex};
    ///
    /// use hayate_kumihan::display::Page;
    /// use hayate_kumihan::CancelToken;
    /// use hayate_kumihan_render_tiny_skia::{RenderOptions, Renderer};
    ///
    /// # fn main() -> hayate_kumihan::Result<()> {
    /// let next = Page::new((100.0, 100.0));
    /// let options = RenderOptions::new(2.0);
    /// let renderer = Arc::new(Mutex::new(Renderer::new()));
    ///
    /// // The lock is held only for the first and the last step.
    /// let plan = renderer.lock().unwrap().plan_preload(&next, &options)?;
    /// let cancel = CancelToken::new();
    /// let token = cancel.clone();
    /// let worker = std::thread::spawn(move || plan.decode(&token));
    /// // ...drawing goes on here; `cancel.cancel()` when the reader jumps away.
    /// let made = worker.join().unwrap();
    /// let report = renderer.lock().unwrap().keep_preloaded(made)?;
    /// assert_eq!(report.images_not_drawn(), 0);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// As [`Renderer::preload`].
    #[must_use = "a plan decodes nothing until it is decoded"]
    pub fn plan_preload(&mut self, page: &Page, options: &RenderOptions) -> Result<PreloadPlan> {
        check_scale(options.scale())?;
        catch_render(|| Ok(self.plan_images(page, options.scale())))
    }

    /// The last step: put the pixels that [`PreloadPlan::decode`] made into
    /// the image cache, and report as [`Renderer::preload`] does. Images that
    /// do not fit any more, because of what was drawn or preloaded since the
    /// plan was made, are dropped. Nothing is kept, and the report is empty,
    /// when the plan is another renderer's or [`Renderer::clear_image_cache`]
    /// was called since it was made.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Panicked`] when something panicked (the renderer stays
    /// usable).
    pub fn keep_preloaded(&mut self, preloaded: Preloaded) -> Result<RenderReport> {
        let Preloaded { made, mut batch } = preloaded;
        if batch.epoch != self.images.epoch() {
            return Ok(RenderReport::default());
        }
        catch_render(|| {
            self.resume(&mut batch);
            for (job, outcome) in made {
                self.settle(&job, outcome, batch.boundary);
            }
            Ok(())
        })?;
        Ok(self.finish())
    }

    fn plan_images(&mut self, page: &Page, scale: f32) -> PreloadPlan {
        self.report = RenderReport::default();
        let boundary = self.images.begin_preload();
        let mut jobs: Vec<Job> = Vec::new();
        let mut planned = HashMap::new();
        for item in page.items() {
            let placed = match item {
                // 切り抜きが空の画像は描かないので、作らない。
                Item::Image(img) => svg_size(img, scale)
                    .is_some()
                    .then(|| (img.image(), img.href(), cache_size(img, scale))),
                _ => None,
            };
            let mask = item.effects().mask_image.as_ref();
            let mask = mask.map(|mask| (mask, mask.href(), None));
            for (image, href, size) in placed.into_iter().chain(mask) {
                if image.holds_pixels() {
                    continue;
                }
                let key = self.images.plan_image(image, size);
                if self.images.too_large_to_keep(image, size) {
                    continue;
                }
                match self.images.lookup(key, image) {
                    Some(Ok(pixels)) => self.note_made(image, size, &pixels, 1),
                    Some(Err((kind, id))) => self.report.image_failed(id, href, kind),
                    None => {
                        let at_key: &mut Vec<usize> = planned.entry(key).or_default();
                        let same = at_key
                            .iter()
                            .copied()
                            .find(|&at| jobs[at].image.same_image(image));
                        match same {
                            Some(at) => jobs[at].times += 1,
                            None => {
                                // 目印が同じ別の画像は少ない。多ければ、後の物は重ねて作る。
                                if at_key.len() < 4 {
                                    at_key.push(jobs.len());
                                }
                                jobs.push(Job {
                                    image: image.clone(),
                                    href: href.map(str::to_string),
                                    size,
                                    larger: self.images.larger(image, size),
                                    times: 1,
                                });
                            }
                        }
                    }
                }
            }
        }
        self.images.end_preload();
        let spend = Spend {
            budget: self.images.budget(),
            left: self.images.budget(),
            failed_left: self.images.budget(),
            // 覚えにある分を使ったことにしてから数える。
            room: self.images.room_after(boundary),
        };
        let batch = Batch {
            epoch: self.images.epoch(),
            boundary,
            report: std::mem::take(&mut self.report),
            shrunk: std::mem::take(&mut self.images.shrunk),
            left_out: std::mem::take(&mut self.images.left_out),
        };
        PreloadPlan {
            jobs,
            spend,
            batch,
            #[cfg(test)]
            before_each: None,
        }
    }

    /// 計画のときに控えた報告の続きから始める。
    fn resume(&mut self, batch: &mut Batch) {
        self.report = std::mem::take(&mut batch.report);
        self.images.shrunk = batch.shrunk;
        self.images.left_out = std::mem::take(&mut batch.left_out);
        self.images.resume();
    }

    fn settle(&mut self, job: &Job, outcome: Outcome, boundary: u64) {
        let failed = match outcome {
            Outcome::Made(pixels) => {
                self.images.put(&job.image, job.size, Ok(&pixels), boundary);
                self.note_made(&job.image, job.size, &pixels, job.times);
                return;
            }
            Outcome::Failed(kind) => {
                self.images.put(&job.image, job.size, Err(kind), boundary);
                kind
            }
            Outcome::Refused(kind) => kind,
        };
        for _ in 0..job.times {
            self.report
                .image_failed(job.image.id(), job.href.as_deref(), failed);
        }
    }

    fn note_made(
        &mut self,
        image: &ImageHandle,
        size: Option<(u32, u32)>,
        pixels: &DecodedImage,
        times: usize,
    ) {
        self.images.note_left_out(image, pixels);
        // SVG でない画像の大きさは覚えの段で、小さくしか描けなかったことではない。
        if size.is_some() && !image.is_scalable() {
            return;
        }
        // マスクは大きさを頼まないので、画像の大きさと比べる。
        let (w, h) = size.unwrap_or((image.width(), image.height()));
        if pixels.width() < w || pixels.height() < h {
            self.images.shrunk += times;
        }
    }

    fn finish(&mut self) -> RenderReport {
        self.take_image_notes();
        std::mem::take(&mut self.report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_and_its_pixels_can_be_sent_to_another_thread() {
        fn check<T: Send + 'static>() {}
        check::<PreloadPlan>();
        check::<Preloaded>();
    }

    /// `count` 枚の違う小さい画像のページを先読みして、残す量を数えるのに見た画素の数。
    fn visited_by_preloading(count: u16) -> u64 {
        use hayate_kumihan::display::{ImagePlacement, Rect};

        let mut page = Page::new((10.0, 10.0));
        for n in 0..count {
            let [low, high] = n.to_le_bytes();
            let mut pixel = tiny_skia::Pixmap::new(1, 1).unwrap();
            pixel.data_mut().copy_from_slice(&[low, high, 0, 255]);
            let file = pixel.encode_png().unwrap();
            page.push_image(ImagePlacement::new(
                Rect::new(0.0, 0.0, 10.0, 10.0),
                ImageHandle::from_encoded(file).unwrap(),
            ));
        }
        let mut renderer = Renderer::new();
        let report = renderer.preload(&page, &RenderOptions::new(1.0)).unwrap();
        assert!(report.is_clean());
        renderer.images.visited.get()
    }

    #[test]
    fn preloading_twice_the_images_takes_twice_the_work() {
        let (some, twice) = (visited_by_preloading(100), visited_by_preloading(200));
        assert!(twice <= 2 * some + 2, "{some} then {twice}");
    }

    /// 1 枚で覚えの [`ENTRY_FLOOR`] バイトを使う、`n` で違う画像のページ。
    fn pixel_page(n: &[u16]) -> Page {
        use hayate_kumihan::display::{ImagePlacement, Rect};

        let mut page = Page::new((10.0, 10.0));
        for n in n {
            let [low, high] = n.to_le_bytes();
            let mut pixel = tiny_skia::Pixmap::new(1, 1).unwrap();
            pixel.data_mut().copy_from_slice(&[low, high, 0, 255]);
            let file = pixel.encode_png().unwrap();
            page.push_image(ImagePlacement::new(
                Rect::new(0.0, 0.0, 10.0, 10.0),
                ImageHandle::from_encoded(file).unwrap(),
            ));
        }
        page
    }

    use crate::images::ENTRY_FLOOR;

    /// `pages` 枚の画像が入る覚え。
    struct Small(Renderer);

    impl Small {
        fn new(pages: u64) -> Self {
            let options = crate::RendererOptions::new().with_image_cache(ENTRY_FLOOR * pages);
            Self(Renderer::with_options(options))
        }

        fn draw(&mut self, n: &[u16]) {
            let drawn = self.0.render(&pixel_page(n), &RenderOptions::new(1.0));
            assert!(drawn.unwrap().report().is_clean());
        }

        fn preload(&mut self, n: &[u16]) {
            let report = self.0.preload(&pixel_page(n), &RenderOptions::new(1.0));
            assert!(report.unwrap().is_clean());
        }

        /// 計画だけして、展開を入れない（間に合わない・取り消し）。
        fn plan(&mut self, n: &[u16]) {
            let plan = self
                .0
                .plan_preload(&pixel_page(n), &RenderOptions::new(1.0));
            drop(plan.unwrap());
        }

        /// 次の先読みで作れる画像の数。
        fn free(&self) -> u64 {
            self.0.images.free_for_a_preload() / ENTRY_FLOOR
        }
    }

    #[test]
    fn a_page_whose_preload_was_late_counts_as_turned_to() {
        let mut two = Small::new(2);
        two.draw(&[1]);
        for page in [2, 3, 4] {
            two.plan(&[page]);
            two.draw(&[page]);
            assert_eq!(two.free(), 1, "page {page}");
        }
    }

    #[test]
    fn preloading_goes_on_after_a_jump() {
        let mut two = Small::new(2);
        two.draw(&[1]);
        two.preload(&[2]);
        // 目次で飛び、そのページの次は先読みが入らないことがある。
        two.draw(&[10]);
        two.preload(&[11]);
        two.draw(&[11]);
        assert_eq!(two.free(), 1);
    }

    #[test]
    fn a_plan_made_before_the_drawing_does_not_hide_a_turn() {
        let mut four = Small::new(4);
        four.draw(&[1]);
        four.preload(&[2]);
        // ページをめくる操作を受けて、次の計画を作ってから今のページを描く。
        four.preload(&[3]);
        four.draw(&[2]);
        four.preload(&[4]);
        four.draw(&[3]);
        assert_eq!(four.free(), 3);
    }

    #[test]
    fn a_spread_made_by_two_plans_stays_whichever_side_is_drawn_first() {
        for [first, second] in [[3, 4], [4, 3]] {
            let mut four = Small::new(4);
            four.draw(&[1]);
            four.draw(&[2]);
            four.preload(&[3]);
            four.preload(&[4]);
            four.draw(&[first]);
            four.draw(&[second]);
            assert_eq!(four.free(), 2, "{first} first");
        }
    }

    #[test]
    fn going_back_counts_as_a_turn_from_the_second_step() {
        let mut four = Small::new(4);
        four.draw(&[1]);
        four.preload(&[2]);
        four.draw(&[2]);
        four.preload(&[3]);
        four.draw(&[3]);
        // 1 歩戻った所は、まだ前のページの続き。
        four.draw(&[2]);
        assert_eq!(four.free(), 2);
        four.preload(&[1]);
        four.draw(&[1]);
        assert_eq!(four.free(), 3);
    }

    #[test]
    fn a_plan_after_two_drawings_without_one_is_followed() {
        let mut four = Small::new(4);
        four.draw(&[1]);
        four.preload(&[2]);
        four.draw(&[10]);
        four.draw(&[11]);
        four.preload(&[12]);
        four.draw(&[12]);
        assert_eq!(four.free(), 3);
    }

    #[test]
    fn redrawing_a_page_with_an_image_the_next_one_shares_is_not_a_turn() {
        let mut four = Small::new(4);
        four.draw(&[1]);
        four.draw(&[2]);
        four.preload(&[1, 3]);
        four.draw(&[1]);
        assert_eq!(four.free(), 1);
    }

    #[test]
    fn an_image_given_up_partway_is_left_for_the_drawing() {
        use hayate_kumihan::display::{ImagePlacement, Rect};

        let file = tiny_skia::Pixmap::new(64, 64)
            .unwrap()
            .encode_png()
            .unwrap();
        let mut page = Page::new((10.0, 10.0));
        page.push_image(ImagePlacement::new(
            Rect::new(0.0, 0.0, 10.0, 10.0),
            ImageHandle::from_encoded(file).unwrap(),
        ));
        let options = RenderOptions::new(1.0);
        let mut renderer = Renderer::new();
        let mut plan = renderer.plan_preload(&page, &options).unwrap();
        let token = CancelToken::new();
        let cancel = token.clone();
        // 展開に入ってから印を立てる。
        plan.before_each = Some(Hook(Box::new(move || cancel.cancel())));
        let made = plan.decode(&token);
        assert!(made.made.is_empty());
        assert!(renderer.keep_preloaded(made).unwrap().is_clean());
        assert!(renderer
            .render(&page, &options)
            .unwrap()
            .report()
            .is_clean());
    }

    #[test]
    fn a_drawing_does_not_wait_for_the_decoding() {
        use std::sync::mpsc;

        use hayate_kumihan::display::{DecodedImage, ImagePlacement, Rect};

        let pixels = DecodedImage::new(1, 1, vec![255; 4]).unwrap();
        let file = tiny_skia::Pixmap::new(4, 4).unwrap().encode_png().unwrap();
        let mut next = Page::new((10.0, 10.0));
        next.push_image(ImagePlacement::new(
            Rect::new(0.0, 0.0, 10.0, 10.0),
            ImageHandle::from_encoded(file).unwrap(),
        ));
        let mut shown = Page::new((10.0, 10.0));
        shown.push_image(ImagePlacement::new(
            Rect::new(0.0, 0.0, 10.0, 10.0),
            ImageHandle::from_decoded(pixels),
        ));
        let options = RenderOptions::new(1.0);
        let mut renderer = Renderer::new();
        let mut plan = renderer.plan_preload(&next, &options).unwrap();
        let (started, has_started) = mpsc::channel();
        let (go_on, may_go_on) = mpsc::channel();
        plan.before_each = Some(Hook(Box::new(move || {
            started.send(()).unwrap();
            may_go_on.recv().unwrap();
        })));
        let worker = std::thread::spawn(move || plan.decode(&CancelToken::new()));
        has_started.recv().unwrap();
        // 展開は止まったまま。描画は終わる。
        assert!(renderer
            .render(&shown, &options)
            .unwrap()
            .report()
            .is_clean());
        go_on.send(()).unwrap();
        let made = worker.join().unwrap();
        assert!(renderer.keep_preloaded(made).unwrap().is_clean());
    }
}
