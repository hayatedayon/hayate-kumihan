//! 透明の無い大きな絵を小さく描くあいだに、全部の大きさの RGBA を作らないことを確かめる。
//! 確保の数え方が他のテストに混ざらないよう、このファイルのテストは 1 つだけにする。
//! 画像の復号器の版が上がって作業域が増えたら、内訳を測り直して境目を決め直す。

use std::alloc::{GlobalAlloc, Layout, System};
use std::io::Cursor;
use std::sync::atomic::{AtomicUsize, Ordering};

use hayate_kumihan::display::{ImageHandle, ImagePlacement, Page, Rect};
use hayate_kumihan::CancelToken;
use hayate_kumihan_render_tiny_skia::{RenderOptions, Renderer};

// No `unsafe` was added to the library itself: the `unsafe impl` below is a
// test-only allocator that counts allocated bytes, and a test binary is not
// shipped.
/// 確保しているバイト数と、その最大値を数える割り当て器。
struct Counting;

static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grew(by: usize) {
    let now = CURRENT.fetch_add(by, Ordering::Relaxed) + by;
    PEAK.fetch_max(now, Ordering::Relaxed);
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            grew(layout.size());
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        CURRENT.fetch_sub(layout.size(), Ordering::Relaxed);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new = unsafe { System.realloc(ptr, layout, new_size) };
        if !new.is_null() {
            if new_size >= layout.size() {
                grew(new_size - layout.size());
            } else {
                CURRENT.fetch_sub(layout.size() - new_size, Ordering::Relaxed);
            }
        }
        new
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[test]
fn a_large_opaque_file_drawn_small_is_not_decoded_to_its_full_size() {
    const SIDE: u32 = 2048;
    let rgb = image::RgbImage::from_fn(SIDE, SIDE, |x, y| {
        image::Rgb([(x / 8) as u8, (y / 8) as u8, 0])
    });
    let mut file = Cursor::new(Vec::new());
    rgb.write_to(&mut file, image::ImageFormat::Jpeg).unwrap();
    drop(rgb);
    let mut page = Page::new((100.0, 100.0));
    page.push_image(ImagePlacement::new(
        Rect::new(0.0, 0.0, 100.0, 100.0),
        ImageHandle::from_encoded(file.into_inner()).unwrap(),
    ));
    // 取り消しの印を渡した描画で確かめる。
    let options = RenderOptions::new(1.0).with_cancel_token(CancelToken::new());
    let mut renderer = Renderer::new();
    let before = CURRENT.load(Ordering::Relaxed);
    PEAK.store(before, Ordering::Relaxed);
    let rendered = renderer.render(&page, &options).unwrap();
    let peak = PEAK.load(Ordering::Relaxed) - before;
    assert!(rendered.report().is_clean());
    // 全部の大きさの RGBA と半分の段を同時に持つと、画素の数の 5 倍になる。ファイルから
    // 最初の半分を作ると 4 倍ほど。
    let pixels = (SIDE * SIDE) as usize;
    assert!(peak < pixels * 9 / 2, "{peak} / {pixels}");
}
