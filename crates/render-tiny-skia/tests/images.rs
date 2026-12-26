//! The images of a page are decoded when it is drawn, kept within a bound,
//! and left out (and counted) when they cannot be decoded.

use hayate_kumihan::cache::PaginationCache;
use hayate_kumihan::{
    Book, CancelToken, Chapter, DisplayItem, Engine, ErrorKind, LayoutSettings, LayoutWarningKind,
    Limit, Page,
};
use hayate_kumihan_render_tiny_skia::{
    PixelRect, RenderOptions, Rendered, Renderer, RendererOptions,
};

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
    let at = RenderOptions::new(1.0);
    let report = renderer.preload(&pages[0], &at).unwrap();
    assert_eq!(report.images_not_drawn(), 1);
    assert_eq!(report.image_failures()[0].href(), Some("OEBPS/bad.png"));
    let expected = draw(&mut Renderer::new(), &pages[0]);
    let drawn = draw(&mut renderer, &pages[0]);
    assert_eq!(drawn.pixmap().data(), expected.pixmap().data());
    assert_eq!(drawn.report().images_not_drawn(), 1);
    renderer.clear_image_cache();
    let report = renderer.preload(&pages[0], &at).unwrap();
    assert_eq!(report.images_not_drawn(), 1);
    let error = renderer
        .preload(&pages[0], &RenderOptions::new(0.0))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
}

#[test]
fn preload_draws_an_svg_at_the_size_of_the_scale_it_is_given() {
    let other = CIRCLE.replace("#000", "#111").into_bytes();
    let images = [("a.svg", CIRCLE.as_bytes().to_vec()), ("b.svg", other)];
    let (pages, _) = lay_out(&images, &format!("{}{}", img("a.svg"), img("b.svg")));
    // 2 倍では 1 回の描画の量に 1 枚分しか入らないので、先に作った 1 枚が覚えに
    // 残っていれば、描画は 2 枚目だけを作る。
    let options = RendererOptions::new().with_decode_budget(200_000);
    let scale = RenderOptions::new(2.0);
    for (preloaded_at, left_out) in [(2.0, 0), (1.0, 1)] {
        let mut renderer = Renderer::with_options(options.clone());
        renderer
            .preload(&pages[0], &RenderOptions::new(preloaded_at))
            .unwrap();
        let drawn = renderer.render(&pages[0], &scale).unwrap();
        assert_eq!(
            drawn.report().images_not_drawn(),
            left_out,
            "{preloaded_at}"
        );
    }
}

#[test]
fn preload_stops_before_it_pushes_out_its_own_images() {
    let images = [
        ("a.png", noise_png(1)),
        ("b.png", noise_png(2)),
        ("c.png", noise_png(3)),
        ("d.png", noise_png(4)),
    ];
    let body: String = images.iter().map(|(name, _)| img(name)).collect();
    let (pages, _) = lay_out(&images, &body);
    // 覚えは 2 枚分、1 回に展開するのは 3 枚分。先読みが先頭の 2 枚を残していれば、
    // 描画は残りの 2 枚を展開するだけで足りる。
    let options = RendererOptions::new()
        .with_image_cache(BYTES * 2)
        .with_decode_budget(BYTES * 3);
    let mut renderer = Renderer::with_options(options);
    renderer
        .preload(&pages[0], &RenderOptions::new(1.0))
        .unwrap();
    assert_eq!(
        draw(&mut renderer, &pages[0]).report().images_not_drawn(),
        0
    );
}

#[test]
fn preload_keeps_the_images_of_the_page_on_show() {
    let images = [
        ("a.png", noise_png(1)),
        ("b.png", noise_png(2)),
        ("c.png", noise_png(3)),
    ];
    let (shown, _) = lay_out(&images, &[img("a.png"), img("b.png")].concat());
    let (next, _) = lay_out(&images, &img("c.png"));
    let options = RendererOptions::new()
        .with_image_cache(BYTES * 2)
        .with_decode_budget(BYTES);
    let mut renderer = Renderer::with_options(options);
    // 1 回の描画で 1 枚ずつ展開するので、2 回描くと 2 枚とも覚えに入る。
    draw(&mut renderer, &shown[0]);
    draw(&mut renderer, &shown[0]);
    renderer
        .preload(&next[0], &RenderOptions::new(1.0))
        .unwrap();
    assert_eq!(
        draw(&mut renderer, &shown[0]).report().images_not_drawn(),
        0
    );
}

#[test]
fn preload_makes_the_pixels_that_the_drawing_asks_for() {
    let other = CIRCLE.replace("#000", "#111").into_bytes();
    let images = [("a.svg", CIRCLE.as_bytes().to_vec()), ("b.svg", other)];
    let body = "<img src=\"a.svg\" style=\"width:33.3px;height:50px;object-fit:cover\"/>\
                <img src=\"b.svg\" style=\"width:77.7px\"/>";
    let (pages, _) = lay_out(&images, body);
    // 1 回の描画で 1 枚は必ず作るので、覚えに無い物が 2 枚なら 1 枚は描かれない。
    let options = RendererOptions::new().with_decode_budget(1);
    for scale in [1.25, 1.5, 3.0] {
        let at = RenderOptions::new(scale);
        let window = at.clone().with_window(PixelRect::new(0, 0, 100, 100));
        for drawn_with in [&at, &window] {
            let mut renderer = Renderer::with_options(options.clone());
            renderer.preload(&pages[0], &at).unwrap();
            // 予算 1 の先読みは 1 枚だけ作るので、もう 1 度呼んで残りを作る。
            renderer.preload(&pages[0], &at).unwrap();
            let drawn = renderer.render(&pages[0], drawn_with).unwrap();
            assert_eq!(drawn.report().images_not_drawn(), 0, "{scale}");
        }
    }
}

#[test]
fn preload_makes_the_pixels_of_a_mask() {
    let images = [("m.png", noise_png(1)), ("a.png", noise_png(2))];
    let body = "<div style=\"width:100px;height:60px;background:#369;\
                mask-image:url(m.png)\">あ</div><img src=\"a.png\"/>";
    let (pages, _) = lay_out(&images, body);
    let options = RendererOptions::new().with_decode_budget(1);
    let mut renderer = Renderer::with_options(options);
    let at = RenderOptions::new(1.0);
    renderer.preload(&pages[0], &at).unwrap();
    renderer.preload(&pages[0], &at).unwrap();
    let drawn = renderer.render(&pages[0], &at).unwrap();
    assert_eq!(drawn.report().images_not_drawn(), 0);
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

/// A circle and a frame: edges that show the size it was drawn at.
const CIRCLE: &str = "<svg xmlns='http://www.w3.org/2000/svg' width='100' height='100' viewBox='0 0 100 100'><rect width='100' height='100' fill='#fff'/><circle cx='50' cy='50' r='40' fill='#000'/></svg>";

fn drawn_at(page: &Page, scale: f32) -> Rendered {
    let drawn = Renderer::new()
        .render(page, &RenderOptions::new(scale))
        .unwrap();
    assert!(drawn.report().is_clean(), "scale {scale}");
    drawn
}

/// The pixels that are neither black nor white: the soft edges.
fn soft_pixels(drawn: &Rendered) -> usize {
    drawn
        .pixmap()
        .pixels()
        .iter()
        .filter(|p| p.red() > 16 && p.red() < 239)
        .count()
}

#[test]
fn an_svg_is_drawn_at_the_size_at_which_it_shows() {
    let images = [("a.svg", CIRCLE.as_bytes().to_vec())];
    let (pages, warnings) = lay_out(&images, &img("a.svg"));
    assert!(warnings.is_empty(), "{warnings:?}");
    let one = soft_pixels(&drawn_at(&pages[0], 1.0));
    let two = soft_pixels(&drawn_at(&pages[0], 2.0));
    let three = soft_pixels(&drawn_at(&pages[0], 3.0));
    // The soft edge is as long as the outline, not as wide as the scale times
    // itself: drawn once and stretched it would grow with the square.
    assert!(one > 0, "{one}");
    assert!(two < one * 3, "{one} {two}");
    assert!(three < one * 9 / 2, "{one} {three}");
}

#[test]
fn the_pixels_of_an_svg_do_not_depend_on_what_is_kept() {
    let images = [("a.svg", CIRCLE.as_bytes().to_vec())];
    let (pages, _) = lay_out(&images, &img("a.svg"));
    let page = &pages[0];
    for scale in [1.0, 2.5] {
        let expected = drawn_at(page, scale);
        let mut renderer = Renderer::with_options(RendererOptions::new().with_image_cache(0));
        let mut kept = Renderer::new();
        for _ in 0..2 {
            for renderer in [&mut renderer, &mut kept] {
                let drawn = renderer.render(page, &RenderOptions::new(scale)).unwrap();
                assert_eq!(drawn.pixmap().data(), expected.pixmap().data());
            }
        }
    }
}

#[test]
fn an_image_inside_an_svg_that_cannot_be_used_is_reported_at_layout() {
    // It refers to a file that is not an image, and to an SVG.
    let outer = "<svg xmlns='http://www.w3.org/2000/svg' xmlns:xlink='http://www.w3.org/1999/xlink' width='40' height='40'><rect width='40' height='40' fill='#369'/><image xlink:href='bad.png' width='20' height='20'/><image xlink:href='outer.svg' width='20' height='20'/></svg>";
    let images = [
        ("bad.png", b"not an image".to_vec()),
        ("outer.svg", outer.as_bytes().to_vec()),
    ];
    let (pages, warnings) = lay_out(&images, outer);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!(warnings[0].0, LayoutWarningKind::ImageUnreadable);
    let drawn = draw(&mut Renderer::new(), &pages[0]);
    assert!(drawn.report().is_clean());
    let painted = drawn
        .pixmap()
        .pixels()
        .iter()
        .filter(|p| (p.red(), p.green(), p.blue()) == (0x33, 0x66, 0x99))
        .count();
    assert!(painted >= 1500, "{painted}");
}

#[test]
fn an_svg_counts_the_pixels_it_is_drawn_at_against_the_budget() {
    let other = CIRCLE.replace("#000", "#111").into_bytes();
    let images = [("a.svg", CIRCLE.as_bytes().to_vec()), ("b.svg", other)];
    let (pages, _) = lay_out(&images, &format!("{}{}", img("a.svg"), img("b.svg")));
    // Enough for both at scale 1 (at least 64 KiB each), not at scale 2 (160 kB
    // of pixels each).
    let options = RendererOptions::new().with_decode_budget(200_000);
    let mut renderer = Renderer::with_options(options);
    let large = renderer
        .render(&pages[0], &RenderOptions::new(2.0))
        .unwrap();
    assert_eq!(large.report().images_not_drawn(), 1);
    assert_eq!(
        large.report().image_failures()[0].kind(),
        ErrorKind::LimitExceeded
    );
    assert!(draw(&mut renderer, &pages[0]).report().is_clean());
}

/// An `<svg>` of 40 x 40 with a blue square and an `<image>` for each of `hrefs`.
fn svg_referring_to(hrefs: &[&str]) -> String {
    use std::fmt::Write as _;
    let mut svg = String::from(
        "<svg xmlns='http://www.w3.org/2000/svg' xmlns:xlink='http://www.w3.org/1999/xlink' width='40' height='40'><rect width='40' height='40' fill='#369'/>",
    );
    for href in hrefs {
        write!(svg, "<image xlink:href='{href}' width='20' height='20'/>").unwrap();
    }
    svg.push_str("</svg>");
    svg
}

#[test]
fn a_damaged_image_inside_an_svg_is_reported_once_by_every_drawing() {
    let images = [("cut.png", cut_png(1))];
    let body = svg_referring_to(&["cut.png", "cut.png"]).repeat(2);
    let (pages, warnings) = lay_out(&images, &body);
    // The header is sound, so the layout cannot tell.
    assert!(warnings.is_empty(), "{warnings:?}");
    let mut renderer = Renderer::new();
    for _ in 0..2 {
        let drawn = draw(&mut renderer, &pages[0]);
        assert_eq!(drawn.report().images_not_drawn(), 1);
        assert_eq!(
            drawn.report().image_failures()[0].kind(),
            ErrorKind::Corrupt
        );
        assert!(drawn.report().items_drawn() >= 2);
    }
}

#[test]
fn an_image_that_an_svg_names_and_cannot_find_is_reported_at_layout() {
    for href in ["gone.png", "../../out.png", "https://example.com/a.png"] {
        let (pages, warnings) = lay_out(&[], &svg_referring_to(&[href, href]));
        assert_eq!(warnings.len(), 1, "{href}: {warnings:?}");
        assert_eq!(warnings[0].0, LayoutWarningKind::ImageUnreadable);
        assert!(draw(&mut Renderer::new(), &pages[0]).report().is_clean());
    }
}

#[test]
fn an_svg_file_that_names_another_file_is_reported_at_layout() {
    let images = [
        ("a.svg", svg_referring_to(&["a.png"]).into_bytes()),
        ("a.png", noise_png(1)),
    ];
    let (_, warnings) = lay_out(&images, &img("a.svg"));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].1.contains("an image inside"), "{warnings:?}");
}

#[test]
fn one_svg_at_many_sizes_stops_at_the_budget() {
    let body: String = (1..=40)
        .map(|side| format!("<div style='width:{side}px;height:{side}px'><img src='a.svg' style='width:{side}px;height:{side}px'/></div>"))
        .collect();
    let images = [("a.svg", CIRCLE.as_bytes().to_vec())];
    let (pages, _) = lay_out(&images, &body);
    let page = &pages[0];
    assert!(images_of(page) > 5, "{}", images_of(page));
    // Each drawing of the SVG takes at least 64 KiB.
    let options = RendererOptions::new().with_decode_budget(5 * 64 * 1024);
    let drawn = draw(&mut Renderer::with_options(options), page);
    assert_eq!(drawn.report().images_not_drawn(), images_of(page) - 5);
}

#[test]
fn shapes_that_paint_too_much_are_drawn_smaller() {
    use std::fmt::Write as _;
    let mut svg = String::from(
        "<svg xmlns='http://www.w3.org/2000/svg' width='100' height='100' viewBox='0 0 100 100'>",
    );
    for i in 0..1000 {
        write!(
            svg,
            "<rect width='100' height='100' fill='#{:03x}'/>",
            i % 4096
        )
        .unwrap();
    }
    svg.push_str("</svg>");
    let images = [("a.svg", svg.into_bytes())];
    let (pages, warnings) = lay_out(&images, &img("a.svg"));
    assert!(warnings.is_empty(), "{warnings:?}");
    // At 20 times the size, 1000 full squares are 4 Gpx of painting.
    let drawn = Renderer::new()
        .render(&pages[0], &RenderOptions::new(20.0))
        .unwrap();
    assert_eq!(drawn.report().images_shrunk(), 1);
    assert_eq!(drawn.report().effects_dropped(), 0);
}

/// The first image of the pages of a chapter that shows `svg`, and the warnings.
fn lay_out_svg(svg: &str) -> (Option<hayate_kumihan::display::ImageHandle>, usize) {
    let images = [("a.svg", svg.as_bytes().to_vec())];
    let (pages, warnings) = lay_out(&images, &img("a.svg"));
    let image = pages
        .iter()
        .flat_map(|page| page.items())
        .find_map(|item| match item {
            DisplayItem::Image(image) => Some(image.image().clone()),
            _ => None,
        });
    (image, warnings.len())
}

fn svg_with(body: &str) -> String {
    format!("<svg xmlns='http://www.w3.org/2000/svg' width='400' height='400'>{body}</svg>")
}

#[test]
fn a_pattern_cell_much_larger_than_the_picture_is_left_out() {
    let pattern = |side: u32| {
        format!(
            "<pattern id='p' patternUnits='userSpaceOnUse' width='{side}' height='{side}'>\
             <path d='M0 0L4 4' stroke='black'/></pattern>"
        )
    };
    for shape in [
        "<rect width='9' height='9' fill='url(#p)'/>",
        "<path d='M0 0L9 9' fill='none' stroke='url(#p)'/>",
        "<text y='9' fill='url(#p)'>a</text>",
    ] {
        let (image, warnings) = lay_out_svg(&svg_with(&(pattern(100_000) + shape)));
        assert!(image.is_none(), "{shape}");
        assert_eq!(warnings, 1, "{shape}");
    }
    // 網掛けのような小さい升は、図形が多くても描く。
    let hatched = "<rect width='20' height='20' fill='url(#p)'/>".repeat(2_000);
    let (image, warnings) = lay_out_svg(&svg_with(&(pattern(8) + &hatched)));
    assert!(image.is_some());
    assert_eq!(warnings, 0);
}

#[test]
fn the_cost_of_an_svg_counts_its_text_its_shapes_and_its_dashes() {
    let cost = |body: &str| {
        let (image, warnings) = lay_out_svg(&svg_with(body));
        assert_eq!(warnings, 0, "{body:.60}");
        image.expect("the SVG is placed").decode_cost(16, 16)
    };
    // 1,000 letters: 12 KiB each, and not only the 16 bytes a byte of the file.
    let text = format!("<text y='20' font-size='4'>{}</text>", "a".repeat(1000));
    assert!(cost(&text) >= 1000 * 12 * 1024, "{}", cost(&text));
    // 10,000 shapes from a file of a few hundred bytes.
    let mut tree = String::from("<defs><rect id='l0' width='1' height='1'/>");
    for level in 1..=4 {
        let uses = format!("<use href='#l{}'/>", level - 1).repeat(10);
        tree += &format!("<g id='l{level}'>{uses}</g>");
    }
    tree += "</defs><use href='#l4'/>";
    assert!(tree.len() < 1000, "{}", tree.len());
    assert!(cost(&tree) >= 10_000 * 2 * 1024, "{}", cost(&tree));
    // A line of 100,000 dashes.
    let dashed = "<path d='M0 9h100' stroke='#000' stroke-dasharray='0.001'/>";
    assert!(cost(dashed) >= 40_000 * 16, "{}", cost(dashed));
    assert!(cost(dashed) > cost("<path d='M0 9h100' stroke='#000'/>"));
}

/// The image of a chapter that holds `svg` as a file, and the warnings.
fn lay_out_svg_told(svg: &str) -> (bool, Vec<(LayoutWarningKind, String)>) {
    let (pages, warnings) = lay_out(&[("a.svg", svg.as_bytes().to_vec())], &img("a.svg"));
    (pages.iter().any(|page| images_of(page) > 0), warnings)
}

#[test]
fn an_svg_over_a_limit_is_left_out_and_told_as_a_limit() {
    let dashed: String = (0..200)
        .map(|y| format!("<path d='M0 {y}h1000' stroke='#000' stroke-dasharray='0.001'/>"))
        .collect();
    let uses = |of: &str| format!("<use href='#{of}'/>").repeat(100);
    let tree = format!(
        "<defs><g id='a'><rect width='1' height='1'/></g><g id='b'>{}</g>\
         <g id='c'>{}</g><g id='d'>{}</g></defs><use href='#d'/>",
        uses("a"),
        uses("b"),
        uses("c")
    );
    let points = "1 1 ".repeat(3000);
    let marked = format!(
        "<defs><marker id='m'>{}</marker></defs>\
         <polyline points='{points}' marker-mid='url(#m)'/>",
        "<rect width='1' height='1'/>".repeat(200)
    );
    let looped = "<g id='a'><use href='#b'/></g><g id='b'><use href='#a'/></g>".to_string();
    for body in [dashed, tree, marked, looped] {
        let (placed, warnings) = lay_out_svg_told(&svg_with(&body));
        assert!(!placed, "{body:.60}");
        assert_eq!(warnings.len(), 1, "{body:.60} {warnings:?}");
        assert_eq!(warnings[0].0, LayoutWarningKind::LimitReached(Limit::Svg));
        assert!(warnings[0].1.contains("a.svg"), "{}", warnings[0].1);
    }
}

#[test]
fn loops_that_the_svg_parser_cuts_leave_the_rest_drawn() {
    for body in [
        "<g id='a'><use href='#a'/><rect width='9' height='9'/></g>",
        "<use id='a' href='#b'/><use id='b' href='#a'/><rect width='9' height='9'/>",
        "<clipPath id='c' clipPathUnits='objectBoundingBox'><rect width='1' height='1' clip-path='url(#c)'/></clipPath>\
         <rect width='9' height='9' clip-path='url(#c)'/>",
        "<pattern id='p' width='4' height='4'><rect width='4' height='4' fill='url(#q)'/></pattern>\
         <pattern id='q' width='4' height='4'><rect width='4' height='4' fill='url(#p)'/></pattern>\
         <rect width='9' height='9' fill='url(#p)'/>",
        "<marker id='m'><path d='M0 0L1 1' stroke='#000' marker-end='url(#m)'/></marker>\
         <path d='M0 0L9 9' stroke='#000' marker-end='url(#m)'/>",
        "<mask id='k'><rect width='9' height='9' fill='#fff' mask='url(#k)'/></mask>\
         <rect width='9' height='9' mask='url(#k)'/>",
        // 種類の違う参照先をまたぐ循環。
        "<filter id='f'><feImage href='#g'/></filter><g id='g'><rect width='9' height='9' filter='url(#f)'/></g>",
        "<filter id='f'><feImage href='#e'/></filter><rect id='e' width='9' height='9' filter='url(#f)'/>",
        "<mask id='k'><rect width='9' height='9' fill='url(#p)'/></mask>\
         <pattern id='p' width='4' height='4'><rect width='4' height='4' mask='url(#k)'/></pattern>\
         <rect width='9' height='9' mask='url(#k)'/>",
        "<pattern id='p' width='4' height='4'><path d='M0 0L4 4' stroke='#000' marker-end='url(#m)'/></pattern>\
         <marker id='m'><rect width='1' height='1' fill='url(#p)'/></marker>\
         <rect width='9' height='9' fill='url(#p)'/>",
        "<clipPath id='c'><path d='M0 0L9 9L0 9z' clip-path='url(#d)'/></clipPath>\
         <clipPath id='d'><rect width='9' height='9' clip-path='url(#c)'/></clipPath>\
         <rect width='9' height='9' clip-path='url(#c)'/>",
        "<pattern id='p' width='4' height='4'><rect width='4' height='4' stroke='url(#p)' clip-path='url(#c)'/></pattern>\
         <clipPath id='c'><rect width='9' height='9' fill='url(#p)'/></clipPath>\
         <rect width='9' height='9' fill='url(#p)'/>",
        "<pattern id='p' width='4' height='4' href='#q'/><pattern id='q' width='4' height='4' href='#p'/>\
         <rect width='9' height='9' fill='url(#p)'/>",
        "<g id='g' filter='url(#f)'><rect width='9' height='9'/></g><filter id='f'><feImage href='#g'/></filter>",
    ] {
        let (placed, warnings) = lay_out_svg_told(&svg_with(body));
        assert!(placed, "{body:.60}");
        assert!(warnings.is_empty(), "{body:.60} {warnings:?}");
    }
}

#[test]
fn an_svg_that_grows_while_it_is_read_is_left_out() {
    // 宣言は、`<svg` がファイルの先頭 1024 バイトに入る長さにする。
    let entities = format!(
        "<!DOCTYPE svg [<!ENTITY a '{}'>]>{}",
        "<g/>".repeat(200),
        svg_with(&"&a;".repeat(60_000))
    );
    let nested = format!(
        "<!DOCTYPE svg [<!ENTITY a '{}'><!ENTITY b '{}'>]>{}",
        "x".repeat(500),
        "&a;".repeat(100),
        svg_with(&"<rect id='&b;'/>".repeat(700))
    );
    let classes: String = (0..3000)
        .map(|i| format!(".c{i} {{ fill: red }}"))
        .collect();
    let styled = format!("<style>{classes}</style>{}", "<g/>".repeat(30_000));
    for svg in [entities, nested, svg_with(&styled)] {
        let (placed, warnings) = lay_out_svg_told(&svg);
        assert!(!placed, "{svg:.60}");
        assert_eq!(warnings.len(), 1, "{svg:.60} {warnings:?}");
        assert_eq!(warnings[0].0, LayoutWarningKind::LimitReached(Limit::Svg));
    }
}

#[test]
fn drawings_as_editors_write_them_are_drawn() {
    // 名前空間を短い実体で書く形。
    let entities = format!(
        "<?xml version='1.0'?><!DOCTYPE svg PUBLIC '-//W3C//DTD SVG 1.1//EN' \
         'http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd' [\
         <!ENTITY ns_svg 'http://www.w3.org/2000/svg'><!ENTITY ns_xlink 'http://www.w3.org/1999/xlink'>]>\
         <svg xmlns='&ns_svg;' xmlns:xlink='&ns_xlink;' width='400' height='400'>\
         <defs><rect id='r' width='9' height='9'/></defs>{}</svg>",
        "<use xlink:href='#r'/>".repeat(500)
    );
    // 図形の多い、グラデーションで塗った図。
    let filled = svg_with(&format!(
        "<defs><linearGradient id='g'><stop offset='0'/><stop offset='1' stop-color='#fff'/></linearGradient></defs>{}",
        "<rect width='9' height='9' fill='url(#g)'/>".repeat(60_000)
    ));
    // 動きを書いた図。
    let animated = svg_with(
        "<path id='way' d='M0 0L9 9'/><rect width='9' height='9'>\
         <animate href='#way' attributeName='x' to='9'/><set href='#way' attributeName='y' to='9'/>\
         <animateMotion><mpath href='#way'/></animateMotion></rect>",
    );
    for svg in [entities, filled, animated] {
        let (placed, warnings) = lay_out_svg_told(&svg);
        assert!(placed, "{svg:.60}");
        assert!(warnings.is_empty(), "{svg:.60} {warnings:?}");
    }
}

#[test]
fn drawings_with_every_kind_of_reference_are_drawn() {
    // 長い注釈と、実体を 12 個宣言した DOCTYPE の後に `<svg` がある。
    let names: String = (0..12)
        .map(|i| format!("<!ENTITY ns{i} 'http://www.w3.org/{i}'>"))
        .collect();
    let prolog = format!(
        "<?xml version='1.0'?><!--{}--><!DOCTYPE svg [{names}<!ENTITY ns_svg 'http://www.w3.org/2000/svg'>]>\
         <svg xmlns='&ns_svg;' width='400' height='400'><rect width='9' height='9'/></svg>",
        "x".repeat(4096)
    );
    let classes: String = (0..400)
        .map(|i| format!(".st{i},.sh{i}{{fill:rgb(1,2,3);stroke:#000}}"))
        .collect();
    let used = format!(
        "<style>{classes}svg g path{{stroke-linecap:round}}</style>\
         <symbol id='s' viewBox='0 0 9 9'><path class='st1' d='M0 0L9 9'/></symbol>\
         <clipPath id='c'><rect width='9' height='9'/></clipPath>\
         <mask id='k'><rect width='9' height='9' fill='#fff'/></mask>\
         <filter id='f'><feGaussianBlur stdDeviation='1'/></filter>\
         <pattern id='p' width='4' height='4'><rect width='2' height='2'/></pattern>\
         <marker id='m' markerWidth='4' markerHeight='4'><path d='M0 0L4 2L0 4z'/></marker>\
         <g>{}{}</g><rect width='9' height='9' filter='url(#f)' mask='url(#k)'/>",
        "<use href='#s' width='9' height='9' clip-path='url(#c)'/>".repeat(200),
        "<path class='sh2' d='M0 0L9 9' fill='url(#p)' marker-end='url(#m)'/>".repeat(2000),
    );
    for svg in [prolog, svg_with(&used)] {
        let (placed, warnings) = lay_out_svg_told(&svg);
        assert!(placed, "{svg:.60}");
        assert!(warnings.is_empty(), "{svg:.60} {warnings:?}");
    }
}

#[test]
fn an_svg_with_too_many_letters_is_drawn_without_them() {
    let letters = "a".repeat(1000);
    let points = "1 1 ".repeat(30_000);
    let bodies = [
        // 1,000 letters in the file, 100,000 to draw.
        format!(
            "<defs><text id='t' y='20'>{letters}</text></defs>{}",
            "<use href='#t'/>".repeat(100)
        ),
        // A letter at every point of a line.
        format!(
            "<defs><marker id='m'><text>a</text></marker></defs>\
             <polyline points='{points}' marker-mid='url(#m)'/>"
        ),
    ];
    for body in bodies {
        let body = format!("<rect width='400' height='400' fill='#000'/>{body}");
        let (placed, warnings) = lay_out_svg_told(&svg_with(&body));
        assert!(placed, "{body:.60}");
        assert_eq!(warnings.len(), 1, "{body:.60} {warnings:?}");
        assert_eq!(
            warnings[0].0,
            LayoutWarningKind::LimitReached(Limit::SvgText)
        );
        assert!(warnings[0].1.contains("the text of"), "{}", warnings[0].1);
    }
}

#[test]
fn ordinary_diagrams_are_within_every_limit() {
    // A map: many dashed lines and arrows, styles by class, gradients, and a lot
    // of bytes that are not drawn as letters.
    let mut map = format!(
        "<metadata>{}</metadata><title>{}</title><style>/*{}*/\
         .road {{ stroke: url(#g); stroke-dasharray: 4 2; fill: none }}\
         .way {{ marker-start: url(#a); marker-end: url(#a) }}</style>\
         <defs><linearGradient id='g'><stop offset='0'/><stop offset='1'/></linearGradient>\
         <marker id='a'><path d='M0 0L4 2L0 4z'/></marker></defs>",
        "data ".repeat(20_000),
        "name ".repeat(5_000),
        "x".repeat(100_000),
    );
    for i in 0..3000 {
        let y = i % 400;
        map += &format!("<path class='road way' d='M0 {y}L10 {y}L20 {y}L30 {y}'/>");
    }
    // A page of Japanese text.
    let page: String = (0..40)
        .map(|line| {
            let y = 10 + line * 9;
            format!("<text y='{y}' font-size='8'>{}</text>", "あ".repeat(40))
        })
        .collect();
    for body in [map, page] {
        let (placed, warnings) = lay_out_svg_told(&svg_with(&body));
        assert!(placed, "{body:.60}");
        assert!(warnings.is_empty(), "{body:.60} {warnings:?}");
    }
}

#[test]
fn a_mask_of_an_svg_takes_its_cost_from_the_budget() {
    // Three boxes, each with its own SVG mask of one pixel.
    let svg = |fill: &str| {
        format!("<svg xmlns='http://www.w3.org/2000/svg' width='1' height='1'><rect width='1' height='1' fill='{fill}'/></svg>")
            .into_bytes()
    };
    let images = [
        ("a.svg", svg("#000")),
        ("b.svg", svg("#111")),
        ("c.svg", svg("#222")),
    ];
    let body: String = ["a", "b", "c"]
        .iter()
        .map(|name| format!("<div style='width:40px;height:40px;background:#369;mask-image:url({name}.svg)'>x</div>"))
        .collect();
    let (pages, _) = lay_out(&images, &body);
    let masks = pages[0]
        .items()
        .iter()
        .filter(|item| item.effects().mask_image.is_some())
        .count();
    assert_eq!(masks, 3);
    let options = RendererOptions::new().with_decode_budget(2 * 64 * 1024);
    let drawn = draw(&mut Renderer::with_options(options), &pages[0]);
    assert_eq!(drawn.report().images_not_drawn(), 1);
}

#[test]
fn an_svg_heavier_than_the_whole_budget_is_drawn_when_it_is_the_first() {
    let other = CIRCLE
        .replace("#f00", "#0f0")
        .replace("<circle", "<circle id='b'");
    let images = [
        ("a.svg", CIRCLE.as_bytes().to_vec()),
        ("b.svg", other.into_bytes()),
    ];
    let (pages, _) = lay_out(&images, &format!("{}{}", img("a.svg"), img("b.svg")));
    let options = RendererOptions::new().with_decode_budget(1);
    let mut renderer = Renderer::with_options(options);
    let page = &pages[0];
    assert_eq!(images_of(page), 2);
    // One in a drawing; the other comes with the next, when the first is kept.
    assert_eq!(draw(&mut renderer, page).report().images_not_drawn(), 1);
    assert_eq!(draw(&mut renderer, page).report().images_not_drawn(), 0);
}

#[test]
fn an_image_inside_an_svg_is_named_in_the_notices() {
    let images = [("cut.png", cut_png(3))];
    let (pages, warnings) = lay_out(&images, &svg_referring_to(&["cut.png", "gone.png"]));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].1.contains("(gone.png)"), "{warnings:?}");
    let drawn = draw(&mut Renderer::new(), &pages[0]);
    let failures = drawn.report().image_failures();
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(
        failures[0]
            .href()
            .is_some_and(|href| href.ends_with("cut.png")),
        "{failures:?}"
    );
}

#[test]
fn preload_goes_on_past_an_image_it_has_no_room_for() {
    let large = CIRCLE
        .replace("width='100'", "width='90'")
        .replace("height='100'", "height='90'");
    let images = [
        ("a.png", noise_png(1)),
        ("large.svg", large.into_bytes()),
        ("b.png", noise_png(2)),
        ("c.png", noise_png(3)),
    ];
    let (shown, _) = lay_out(&images, &img("a.png"));
    let (next, _) = lay_out(&images, &[img("large.svg"), img("b.png")].concat());
    let (after, _) = lay_out(&images, &[img("c.png"), img("b.png")].concat());
    let options = RendererOptions::new()
        .with_image_cache(BYTES * 2)
        .with_decode_budget(1);
    let mut renderer = Renderer::with_options(options);
    draw(&mut renderer, &shown[0]);
    renderer
        .preload(&next[0], &RenderOptions::new(1.0))
        .unwrap();
    // 予算 1 では 1 回の描画で 1 枚しか展開しないので、b は先読みが作った物。
    assert_eq!(
        draw(&mut renderer, &after[0]).report().images_not_drawn(),
        0
    );
}

#[test]
fn preload_before_any_drawing_keeps_the_images_of_the_preload_before_it() {
    let images = [
        ("a.png", noise_png(1)),
        ("b.png", noise_png(2)),
        ("c.png", noise_png(3)),
    ];
    let (first, _) = lay_out(&images, &[img("a.png"), img("b.png")].concat());
    let (second, _) = lay_out(&images, &img("c.png"));
    let (both, _) = lay_out(&images, &["a.png", "b.png", "c.png"].map(img).concat());
    let options = RendererOptions::new()
        .with_image_cache(BYTES * 2)
        .with_decode_budget(BYTES);
    let mut renderer = Renderer::with_options(options);
    let scale = RenderOptions::new(1.0);
    // 1 回の先読みで 1 枚ずつ作る。
    renderer.preload(&first[0], &scale).unwrap();
    renderer.preload(&first[0], &scale).unwrap();
    renderer.preload(&second[0], &scale).unwrap();
    assert_eq!(draw(&mut renderer, &both[0]).report().images_not_drawn(), 0);
}

#[test]
fn preload_counts_the_images_it_made_smaller() {
    let svg = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='100' height='100' viewBox='0 0 100 100'>{}</svg>",
        "<rect width='100' height='100' fill='#000'/>".repeat(1000)
    );
    let images = [("a.svg", svg.into_bytes())];
    let (pages, _) = lay_out(&images, &img("a.svg"));
    let report = Renderer::new()
        .preload(&pages[0], &RenderOptions::new(20.0))
        .unwrap();
    assert_eq!(report.images_shrunk(), 1);
}

#[test]
fn preload_does_not_make_an_svg_of_which_nothing_is_shown() {
    let images = [
        ("a.svg", CIRCLE.as_bytes().to_vec()),
        ("b.png", noise_png(2)),
        ("c.png", noise_png(3)),
    ];
    let body =
        "<img src=\"a.svg\" style=\"width:0px;height:50px;object-fit:none\"/><img src=\"b.png\"/>";
    let (pages, _) = lay_out(&images, body);
    // 幅 0 の画像も表示リストには入り、切り抜きが空になる。
    assert_eq!(images_of(&pages[0]), 2);
    let (after, _) = lay_out(&images, &[img("c.png"), img("b.png")].concat());
    let options = RendererOptions::new().with_decode_budget(1);
    let mut renderer = Renderer::with_options(options);
    let scale = RenderOptions::new(1.0);
    renderer.preload(&pages[0], &scale).unwrap();
    // 予算 1 の先読みは 1 枚だけ作るので、b があれば、何も見えない SVG は作っていない。
    assert_eq!(
        draw(&mut renderer, &after[0]).report().images_not_drawn(),
        0
    );
}

#[test]
fn preload_makes_the_image_a_picture_with_media_shows() {
    let mut book = Book::default();
    book.insert_image("OEBPS/light.png", noise_png(1));
    // 暗い画面の絵は壊しておく。先読みが読もうとすれば、知らせに名前が出る。
    book.insert_image("OEBPS/dark.png", cut_png(2));
    let mut chapter = Chapter::default();
    chapter.href = "OEBPS/chap1.xhtml".to_string();
    chapter.xhtml = "<html><body><picture>\
        <source srcset=\"dark.png\" media=\"(prefers-color-scheme: dark)\"/>\
        <img src=\"light.png\" alt=\"\"/></picture></body></html>"
        .to_string();
    chapter.linear = true;
    book.chapters = vec![chapter];
    for (scheme, failed) in [
        (hayate_kumihan::ColorScheme::Light, None),
        (hayate_kumihan::ColorScheme::Dark, Some("OEBPS/dark.png")),
    ] {
        let mut settings = LayoutSettings::default();
        settings.color_scheme = scheme;
        let layout = Engine::new()
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap();
        assert_eq!(layout.pages.iter().map(images_of).sum::<usize>(), 1);
        let report = Renderer::new()
            .preload(&layout.pages[0], &RenderOptions::new(1.0))
            .unwrap();
        let name = report.image_failures().first().and_then(|f| f.href());
        assert_eq!(name, failed, "{scheme:?}");
    }
}

/// 64 画素四方の画像を並べたページ。
fn pages_of(names: &[&str]) -> Vec<Page> {
    let images: Vec<(&str, Vec<u8>)> = ["a.png", "b.png", "c.png", "d.png", "e.png"]
        .into_iter()
        .zip((1..).map(noise_png))
        .collect();
    let body: String = names.iter().map(|name| img(name)).collect();
    lay_out(&images, &body).0
}

/// 1 回の描画で 1 枚しか展開しないので、描けなかった数が「覚えに無い数 - 1」になる。
fn one_at_a_time(kept: u64) -> Renderer {
    let options = RendererOptions::new()
        .with_image_cache(BYTES * kept)
        .with_decode_budget(1);
    Renderer::with_options(options)
}

fn left_out(renderer: &mut Renderer, page: &Page) -> usize {
    draw(renderer, page).report().images_not_drawn()
}

/// 3 段の先読みを 1 回する。予算に入らなかった画像は、`preload` と同じく数える。
fn three_steps(renderer: &mut Renderer, page: &Page) -> usize {
    let plan = renderer
        .plan_preload(page, &RenderOptions::new(1.0))
        .unwrap();
    let made = std::thread::spawn(move || plan.decode(&CancelToken::new()))
        .join()
        .unwrap();
    renderer.keep_preloaded(made).unwrap().images_not_drawn()
}

#[test]
fn a_preload_in_three_steps_makes_what_the_drawing_asks_for() {
    let pages = pages_of(&["a.png", "b.png", "a.png"]);
    let mut renderer = one_at_a_time(4);
    // 予算 1 の先読みは 1 枚だけ作る。
    // a は 2 回出るので、1 回目に残るのは b の 1 つ。
    assert_eq!(three_steps(&mut renderer, &pages[0]), 1);
    assert_eq!(three_steps(&mut renderer, &pages[0]), 0);
    let drawn = draw(&mut renderer, &pages[0]);
    assert!(drawn.report().is_clean());
    let expected = draw(&mut Renderer::new(), &pages[0]);
    assert_eq!(drawn.pixmap().data(), expected.pixmap().data());
}

#[test]
fn a_plan_that_is_dropped_or_cancelled_reserves_nothing() {
    let pages = pages_of(&["a.png", "b.png"]);
    let at = RenderOptions::new(1.0);
    let mut renderer = one_at_a_time(2);
    drop(renderer.plan_preload(&pages[0], &at).unwrap());
    let token = CancelToken::new();
    token.cancel();
    let plan = renderer.plan_preload(&pages[0], &at).unwrap();
    assert!(renderer
        .keep_preloaded(plan.decode(&token))
        .unwrap()
        .is_clean());
    // 何も作っていないので、描画は 1 枚を作り、1 枚を残す。次の先読みで残りを作れる。
    assert_eq!(left_out(&mut renderer, &pages[0]), 1);
    three_steps(&mut renderer, &pages[0]);
    assert_eq!(left_out(&mut renderer, &pages[0]), 0);
}

#[test]
fn two_plans_made_together_do_not_push_out_what_is_protected() {
    let shown = pages_of(&["a.png"]);
    let first = pages_of(&["b.png"]);
    let second = pages_of(&["c.png"]);
    let both = pages_of(&["a.png", "b.png", "c.png"]);
    let at = RenderOptions::new(1.0);
    // 覚えは 2 枚分で、見せているページの 1 枚のほかに、空きは 1 枚。
    let mut renderer = one_at_a_time(2);
    draw(&mut renderer, &shown[0]);
    let one = renderer.plan_preload(&first[0], &at).unwrap();
    let two = renderer.plan_preload(&second[0], &at).unwrap();
    let one = one.decode(&CancelToken::new());
    let two = two.decode(&CancelToken::new());
    renderer.keep_preloaded(one).unwrap();
    renderer.keep_preloaded(two).unwrap();
    // 見せている a と先に入れた b が残り、無いのは c だけ。
    assert_eq!(left_out(&mut renderer, &both[0]), 0);
}

#[test]
fn what_was_planned_before_the_cache_was_cleared_is_not_kept() {
    let pages = pages_of(&["a.png", "b.png"]);
    let at = RenderOptions::new(1.0);
    let mut renderer = one_at_a_time(4);
    let plan = renderer.plan_preload(&pages[0], &at).unwrap();
    let made = plan.decode(&CancelToken::new());
    renderer.clear_image_cache();
    renderer.keep_preloaded(made).unwrap();
    // ほかの描画器の計画の画素も、入れない。
    let plan = one_at_a_time(4).plan_preload(&pages[0], &at).unwrap();
    renderer
        .keep_preloaded(plan.decode(&CancelToken::new()))
        .unwrap();
    assert_eq!(left_out(&mut renderer, &pages[0]), 1);
}

#[test]
fn preload_keeps_both_pages_of_a_spread() {
    let left = pages_of(&["a.png"]);
    let right = pages_of(&["b.png"]);
    let next = pages_of(&["c.png", "d.png", "e.png"]);
    let mut renderer = one_at_a_time(4);
    draw(&mut renderer, &left[0]);
    draw(&mut renderer, &right[0]);
    for _ in 0..3 {
        three_steps(&mut renderer, &next[0]);
    }
    // 空きは 2 枚で、c と d を作る。a と b は追い出さない。
    let cd = pages_of(&["a.png", "b.png", "c.png", "d.png"]);
    assert_eq!(left_out(&mut renderer, &cd[0]), 0);
}

#[test]
fn the_drawings_before_the_last_are_protected_up_to_half_of_the_cache() {
    let names = ["a.png", "b.png", "c.png", "d.png"];
    let mut renderer = one_at_a_time(4);
    for name in names {
        draw(&mut renderer, &pages_of(&[name])[0]);
    }
    // 最後の d と、その前の半分の c と b を残す。いちばん古い a の場所に e が入る。
    renderer
        .preload(&pages_of(&["e.png"])[0], &RenderOptions::new(1.0))
        .unwrap();
    let kept = pages_of(&["b.png", "c.png", "d.png", "e.png"]);
    assert_eq!(left_out(&mut renderer, &kept[0]), 0);
}

#[test]
fn a_damaged_image_is_counted_each_time_it_is_shown() {
    let (pages, _) = lay_out(
        &[("bad.png", cut_png(1))],
        &[img("bad.png"), img("bad.png")].concat(),
    );
    let at = RenderOptions::new(1.0);
    let mut renderer = Renderer::new();
    let report = renderer.preload(&pages[0], &at).unwrap();
    assert_eq!(report.images_not_drawn(), 2);
    let report = renderer.preload(&pages[0], &at).unwrap();
    assert_eq!(report.images_not_drawn(), 2);
}

#[test]
fn a_drawing_between_the_plan_and_the_keeping_is_not_pushed_out() {
    let next = pages_of(&["a.png", "b.png"]);
    let between = pages_of(&["c.png", "d.png"]);
    let at = RenderOptions::new(1.0);
    let mut renderer = one_at_a_time(2);
    let plan = renderer.plan_preload(&next[0], &at).unwrap();
    let made = plan.decode(&CancelToken::new());
    // 間の描画が 2 回で覚えを埋める。
    draw(&mut renderer, &between[0]);
    draw(&mut renderer, &between[0]);
    renderer.keep_preloaded(made).unwrap();
    assert_eq!(left_out(&mut renderer, &between[0]), 0);
}

#[test]
fn a_drawing_that_made_the_same_image_first_is_not_doubled() {
    let pages = pages_of(&["a.png"]);
    let at = RenderOptions::new(1.0);
    let mut renderer = one_at_a_time(2);
    let plan = renderer.plan_preload(&pages[0], &at).unwrap();
    let made = plan.decode(&CancelToken::new());
    draw(&mut renderer, &pages[0]);
    assert!(renderer.keep_preloaded(made).unwrap().is_clean());
    // 覚えは 2 枚分で、2 重に入っていなければ、もう 1 枚入る。
    three_steps(&mut renderer, &pages_of(&["b.png"])[0]);
    let both = pages_of(&["a.png", "b.png", "c.png"]);
    assert_eq!(left_out(&mut renderer, &both[0]), 0);
}

#[test]
fn drawing_one_page_of_a_spread_again_keeps_the_other() {
    let left = pages_of(&["a.png"]);
    let right = pages_of(&["b.png"]);
    let mut renderer = one_at_a_time(4);
    let at = RenderOptions::new(1.0);
    draw(&mut renderer, &left[0]);
    draw(&mut renderer, &right[0]);
    let next = pages_of(&["c.png", "d.png"]);
    renderer.preload(&next[0], &at).unwrap();
    renderer.preload(&next[0], &at).unwrap();
    draw(&mut renderer, &left[0]);
    renderer.preload(&pages_of(&["e.png"])[0], &at).unwrap();
    let both = pages_of(&["a.png", "b.png", "c.png", "d.png"]);
    assert_eq!(left_out(&mut renderer, &both[0]), 0);
}

#[test]
fn pages_without_preloaded_images_stay_protected_only_up_to_half() {
    let none = Page::new(10.0, 10.0);
    let mut renderer = one_at_a_time(4);
    let at = RenderOptions::new(1.0);
    assert!(renderer.plan_preload(&none, &at).unwrap().is_empty());
    for name in ["a.png", "b.png", "c.png", "d.png"] {
        draw(&mut renderer, &pages_of(&[name])[0]);
        renderer.preload(&none, &at).unwrap();
    }
    renderer.preload(&pages_of(&["e.png"])[0], &at).unwrap();
    let kept = pages_of(&["b.png", "c.png", "d.png", "e.png"]);
    assert_eq!(left_out(&mut renderer, &kept[0]), 0);
}
