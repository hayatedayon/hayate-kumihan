//! The images of a page are decoded when it is drawn, kept within a bound,
//! and left out (and counted) when they cannot be decoded.

use hayate_kumihan::cache::PaginationCache;
use hayate_kumihan::{
    Book, Chapter, DisplayItem, Engine, ErrorKind, LayoutSettings, LayoutWarningKind, Page,
};
use hayate_kumihan_render_tiny_skia::{RenderOptions, Rendered, Renderer, RendererOptions};

const SIDE: u32 = 64;
/// The pixels of one test image.
const BYTES: u64 = SIDE as u64 * SIDE as u64 * 4;

fn noise_png(seed: u32) -> Vec<u8> {
    let mut state = seed.wrapping_mul(0x9e37_79b9) | 1;
    let mut pixmap = tiny_skia::Pixmap::new(SIDE, SIDE).unwrap();
    for pixel in pixmap.pixels_mut() {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        *pixel = tiny_skia::ColorU8::from_rgba(
            state as u8,
            (state >> 8) as u8,
            (state >> 16) as u8,
            255,
        )
        .premultiply();
    }
    pixmap.encode_png().unwrap()
}

/// A PNG whose header is sound and whose pixel data stops half way.
fn cut_png(seed: u32) -> Vec<u8> {
    let mut png = noise_png(seed);
    png.truncate(png.len() / 2);
    png
}

/// The pages of a chapter with `body`, in a book that has `images`, and the
/// kinds and messages of the warnings.
fn lay_out(
    images: &[(&str, Vec<u8>)],
    body: &str,
) -> (Vec<Page>, Vec<(LayoutWarningKind, String)>) {
    let mut book = Book::default();
    for (name, bytes) in images {
        book.insert_image(format!("OEBPS/{name}"), bytes.clone());
    }
    let mut chapter = Chapter::default();
    chapter.href = "OEBPS/chap1.xhtml".to_string();
    chapter.xhtml = format!("<html><body>{body}</body></html>");
    chapter.linear = true;
    book.chapters = vec![chapter];
    let mut engine = Engine::new();
    let mut settings = LayoutSettings::default();
    settings.font_family = engine
        .load_user_font_bytes(include_bytes!(
            "../../kumihan/tests/fonts/HayateTestSerif.ttf"
        ))
        .expect("test font")
        .families
        .remove(0);
    settings.page_width = 300.0;
    settings.page_height = 400.0;
    let layout = engine.session(book).unwrap().layout(&settings).unwrap();
    let warnings = layout
        .warnings
        .iter()
        .map(|w| (w.kind, w.message.clone()))
        .collect();
    (layout.pages, warnings)
}

fn images_of(page: &Page) -> usize {
    page.items()
        .iter()
        .filter(|item| matches!(item, DisplayItem::Image(_)))
        .count()
}

fn draw(renderer: &mut Renderer, page: &Page) -> Rendered {
    renderer.render(page, &RenderOptions::new(1.0)).unwrap()
}

fn img(name: &str) -> String {
    format!("<img src=\"{name}\"/>")
}

#[test]
fn pages_hold_the_files_of_raster_images() {
    let (pages, warnings) = lay_out(&[("a.png", noise_png(1))], &img("a.png"));
    assert!(warnings.is_empty(), "{warnings:?}");
    let image = pages[0]
        .items()
        .iter()
        .find_map(|item| match item {
            DisplayItem::Image(img) => Some(img.image()),
            _ => None,
        })
        .unwrap();
    assert!(!image.holds_pixels());
    assert_eq!((image.width(), image.height()), (SIDE, SIDE));
    assert_eq!(image.href(), Some("OEBPS/a.png"));
    assert_eq!(image.decode().unwrap().width(), SIDE);
}

#[test]
fn the_pixels_do_not_depend_on_what_is_kept() {
    let images = [
        ("a.png", noise_png(1)),
        ("b.png", noise_png(2)),
        ("c.png", noise_png(3)),
    ];
    let body = [img("a.png"), img("b.png"), img("c.png"), img("a.png")].concat();
    let (pages, _) = lay_out(&images, &body);
    let page = &pages[0];
    assert_eq!(images_of(page), 4);
    let expected = draw(&mut Renderer::new(), page);
    assert!(expected.report().is_clean());
    for keep in [0, BYTES - 1, BYTES, BYTES * 2] {
        let mut renderer = Renderer::with_options(RendererOptions::new().with_image_cache(keep));
        for _ in 0..3 {
            let drawn = draw(&mut renderer, page);
            assert!(drawn.report().is_clean(), "keep {keep}");
            assert_eq!(
                drawn.pixmap().data(),
                expected.pixmap().data(),
                "keep {keep}"
            );
        }
    }
}

#[test]
fn one_drawing_decodes_no_more_than_its_budget() {
    let images = [("a.png", noise_png(1)), ("b.png", noise_png(2))];
    let body = [img("a.png"), img("b.png")].concat();
    let (pages, _) = lay_out(&images, &body);
    let options = RendererOptions::new().with_decode_budget(BYTES);
    let mut renderer = Renderer::with_options(options);
    let first = draw(&mut renderer, &pages[0]);
    assert_eq!(first.report().images_not_drawn(), 1);
    let failure = &first.report().image_failures()[0];
    assert_eq!(failure.kind(), ErrorKind::LimitExceeded);
    assert_eq!(failure.href(), Some("OEBPS/b.png"));
    // The first is kept now, so the budget is enough for the second.
    assert!(draw(&mut renderer, &pages[0]).report().is_clean());
}

#[test]
fn a_damaged_image_is_tried_once_and_counted_every_time() {
    let images = [
        ("bad.png", cut_png(1)),
        ("good.png", noise_png(2)),
        ("more.png", noise_png(3)),
    ];
    let body = [img("bad.png"), img("good.png"), img("more.png")].concat();
    let (pages, warnings) = lay_out(&images, &body);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(images_of(&pages[0]), 3);
    // A budget for the two sound images: the damaged one takes nothing from it,
    // neither the first time nor once it is known to be damaged.
    let options = RendererOptions::new().with_decode_budget(2 * BYTES);
    let mut renderer = Renderer::with_options(options);
    let first = draw(&mut renderer, &pages[0]);
    assert_eq!(first.report().images_not_drawn(), 1);
    for _ in 0..2 {
        let again = draw(&mut renderer, &pages[0]);
        assert_eq!(again.report().images_not_drawn(), 1);
        let failure = &again.report().image_failures()[0];
        assert_eq!(failure.kind(), ErrorKind::Corrupt);
        assert_eq!(failure.href(), Some("OEBPS/bad.png"));
    }
}

#[test]
fn damaged_images_stop_being_tried_when_their_allowance_is_spent() {
    let names: Vec<String> = (0..10).map(|i| format!("bad{i}.png")).collect();
    let images: Vec<_> = names
        .iter()
        .zip(1..)
        .map(|(name, seed)| (name.as_str(), cut_png(seed)))
        .collect();
    let body: String = names.iter().map(|name| img(name)).collect();
    let (pages, _) = lay_out(&images, &body);
    let options = RendererOptions::new().with_decode_budget(3 * BYTES);
    let drawn = draw(&mut Renderer::with_options(options), &pages[0]);
    let kinds: Vec<_> = drawn
        .report()
        .image_failures()
        .iter()
        .map(|failure| failure.kind())
        .collect();
    let tried = kinds.iter().filter(|&&k| k == ErrorKind::Corrupt).count();
    assert_eq!(tried, 3, "{kinds:?}");
    assert!(
        kinds[3..].iter().all(|&k| k == ErrorKind::LimitExceeded),
        "{kinds:?}"
    );
}

#[test]
fn an_image_whose_header_cannot_be_read_is_left_out_of_the_layout() {
    let images = [("bad.png", b"not an image".to_vec())];
    let (pages, warnings) = lay_out(&images, &img("bad.png"));
    assert_eq!(pages.iter().map(images_of).sum::<usize>(), 0);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!(warnings[0].0, LayoutWarningKind::ImageUnreadable);
    assert!(warnings[0].1.contains("OEBPS/bad.png"), "{}", warnings[0].1);
}

#[test]
fn preload_decodes_ahead_of_the_drawing() {
    let images = [("a.png", noise_png(1)), ("bad.png", cut_png(2))];
    let body = [img("a.png"), img("bad.png")].concat();
    let (pages, _) = lay_out(&images, &body);
    let mut renderer = Renderer::new();
    let report = renderer.preload(&pages[0]);
    assert_eq!(report.images_not_drawn(), 1);
    assert_eq!(report.image_failures()[0].href(), Some("OEBPS/bad.png"));
    let expected = draw(&mut Renderer::new(), &pages[0]);
    let drawn = draw(&mut renderer, &pages[0]);
    assert_eq!(drawn.pixmap().data(), expected.pixmap().data());
    assert_eq!(drawn.report().images_not_drawn(), 1);
    renderer.clear_image_cache();
    assert_eq!(renderer.preload(&pages[0]).images_not_drawn(), 1);
}

#[test]
fn a_damaged_mask_is_counted_and_the_box_is_drawn() {
    let images = [("bad.png", cut_png(1))];
    let body = |mask: &str| {
        format!("<div style=\"width:100px;height:60px;background:#369;{mask}\">あ</div>")
    };
    let (pages, _) = lay_out(&images, &body("mask-image:url(bad.png)"));
    let drawn = draw(&mut Renderer::new(), &pages[0]);
    assert_eq!(drawn.report().images_not_drawn(), 1);
    assert_eq!(
        drawn.report().image_failures()[0].href(),
        Some("OEBPS/bad.png")
    );
    // Most of the 100 x 60 box keeps its colour.
    let painted = drawn
        .pixmap()
        .pixels()
        .iter()
        .filter(|p| (p.red(), p.green(), p.blue()) == (0x33, 0x66, 0x99))
        .count();
    assert!(painted > 4000, "{painted}");
}

#[test]
fn a_chapter_typeset_from_a_saved_pagination_warns_again() {
    let mut book = Book::default();
    book.insert_image("OEBPS/bad.png".to_string(), b"not an image".to_vec());
    let mut chapter = Chapter::default();
    chapter.href = "OEBPS/chap1.xhtml".to_string();
    chapter.xhtml = "<html><body><p>a</p><img src=\"bad.png\"/></body></html>".to_string();
    chapter.linear = true;
    book.chapters = vec![chapter];
    let engine = Engine::new();
    let settings = LayoutSettings::default();
    let mut session = engine.session(book.clone()).unwrap();
    let pages = session.layout(&settings).unwrap().pages;
    let saved =
        PaginationCache::from_pages(&book, &settings, session.layout_environment_key(), &pages)
            .to_text();
    let restored = PaginationCache::from_text(&saved).unwrap();
    assert!(restored.matches(&book, &settings, session.layout_environment_key()));
    let chapter = engine
        .session(book)
        .unwrap()
        .layout_chapter(0, &settings)
        .unwrap();
    assert!(chapter
        .warnings
        .iter()
        .any(|w| w.kind == LayoutWarningKind::ImageUnreadable));
}
