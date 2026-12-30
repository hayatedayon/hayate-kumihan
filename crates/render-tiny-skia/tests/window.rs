//! A window has the same pixels as that part of the whole page.

use hayate_kumihan::{
    BookBuilder, Color, Engine, ErrorKind, Item, Items, LayoutSettings, Page, Rect, RectPlacement,
};
use hayate_kumihan_render_tiny_skia::{PixelRect, RenderOptions, Rendered, Renderer};

/// How many random books each test draws. A debug build draws slowly; a
/// release build (`cargo test --release`) draws many more.
const BOOKS: u64 = if cfg!(debug_assertions) { 2 } else { 60 };

/// An engine that has the test font, and settings that use it, so that the
/// tests do not depend on the fonts of the machine.
fn engine_and_settings() -> (Engine, LayoutSettings) {
    let mut engine = Engine::new();
    let mut settings = LayoutSettings::default();
    settings.font_family = engine
        .load_user_font_bytes(include_bytes!(
            "../../kumihan/tests/fonts/HayateTestSerif.ttf"
        ))
        .expect("test font")
        .families
        .remove(0);
    (engine, settings)
}

/// A small random number generator, so that a failure can be run again.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn one_in(&mut self, n: u64) -> bool {
        self.below(n) == 0
    }

    /// A length with a fraction.
    fn px(&mut self, from: f32, to: f32) -> f32 {
        from + (self.below(10_000) as f32 / 10_000.0) * (to - from)
    }
}

fn image_png(random: &mut Random) -> Vec<u8> {
    let (w, h) = (2 + random.below(30) as u32, 2 + random.below(30) as u32);
    let mut pixmap = tiny_skia::Pixmap::new(w, h).unwrap();
    for pixel in pixmap.pixels_mut() {
        let v = random.next();
        let a = if random.one_in(3) {
            (v >> 24) as u8
        } else {
            255
        };
        *pixel = tiny_skia::ColorU8::from_rgba(v as u8, (v >> 8) as u8, (v >> 16) as u8, a)
            .premultiply();
    }
    pixmap.encode_png().unwrap()
}

fn color(random: &mut Random) -> String {
    let v = random.next();
    format!(
        "rgba({},{},{},{})",
        v as u8,
        (v >> 8) as u8,
        (v >> 16) as u8,
        if random.one_in(2) { "1" } else { "0.6" }
    )
}

/// CSS that decorates a box: some of the effects, at random.
fn decoration(random: &mut Random, image: bool) -> String {
    let mut css = String::new();
    if random.one_in(3) {
        css += &format!(
            "box-shadow:{}{:.1}px {:.1}px {:.1}px {:.1}px {};",
            if random.one_in(4) { "inset " } else { "" },
            random.px(-20.0, 20.0),
            random.px(-20.0, 20.0),
            random.px(0.0, 16.0),
            random.px(0.0, 6.0),
            color(random)
        );
    }
    if random.one_in(5) {
        css += &format!(
            "transform:rotate({:.1}deg) translate({:.1}px,{:.1}px);",
            random.px(-40.0, 40.0),
            random.px(-60.0, 60.0),
            random.px(-60.0, 60.0)
        );
    }
    let mut filters = Vec::new();
    if random.one_in(6) {
        filters.push(format!("blur({:.1}px)", random.px(0.0, 9.0)));
    }
    if random.one_in(8) {
        filters.push(format!(
            "drop-shadow({:.1}px {:.1}px {:.1}px {})",
            random.px(-12.0, 12.0),
            random.px(-12.0, 12.0),
            random.px(0.0, 8.0),
            color(random)
        ));
    }
    if random.one_in(12) {
        filters.push("grayscale(0.7)".to_string());
    }
    if !filters.is_empty() {
        css += &format!("filter:{};", filters.join(" "));
    }
    if random.one_in(6) {
        css += &format!("backdrop-filter:blur({:.1}px);", random.px(0.0, 14.0));
    }
    if random.one_in(8) {
        css += "mix-blend-mode:multiply;";
    }
    if random.one_in(10) {
        css += "clip-path:circle(45%);";
    }
    if random.one_in(10) {
        css += "mask-image:url(p0.png);";
    }
    if random.one_in(10) {
        css += "mask:linear-gradient(90deg,#000,transparent);";
    }
    if random.one_in(if image { 3 } else { 5 }) {
        css += &format!("border-radius:{:.1}px;", random.px(0.0, 30.0));
    }
    css
}

fn block(random: &mut Random, depth: u32) -> String {
    let text: String = (0..3 + random.below(30))
        .map(|_| ['縦', '組', 'の', '本', '。', 'A', 'g', 'y', ' ', 'W'][random.below(10) as usize])
        .collect();
    let mut style = format!(
        "margin:{:.1}px {:.1}px;padding:{:.1}px;",
        random.px(-6.0, 14.0),
        random.px(0.0, 14.0),
        random.px(0.0, 8.0)
    );
    if random.one_in(2) {
        style += &format!("background:{};", color(random));
    } else if random.one_in(6) {
        style += &format!(
            "background:linear-gradient({}deg,{},{});",
            random.below(360),
            color(random),
            color(random)
        );
    }
    if random.one_in(5) {
        style += &format!(
            "border:{:.1}px solid {};",
            random.px(0.5, 4.0),
            color(random)
        );
    }
    if random.one_in(10) {
        style += &format!("height:{:.1}px;overflow:hidden;", random.px(4.0, 50.0));
    }
    if random.one_in(8) {
        style += &format!(
            "text-shadow:{:.1}px {:.1}px {:.1}px {};",
            random.px(-6.0, 6.0),
            random.px(-6.0, 6.0),
            random.px(0.0, 5.0),
            color(random)
        );
    }
    style += &decoration(random, false);
    match random.below(5) {
        0 => format!(
            "<p><img src=\"p{}.png\" style=\"width:{:.1}px;height:{:.1}px;{}{}\"/></p>",
            random.below(3),
            random.px(3.0, 220.0),
            random.px(3.0, 160.0),
            if random.one_in(4) {
                "object-fit:cover;"
            } else {
                ""
            },
            decoration(random, true)
        ),
        1 if depth < 2 => format!(
            "<div style=\"{style}\">{}{}</div>",
            block(random, depth + 1),
            block(random, depth + 1)
        ),
        _ => format!(
            "<p style=\"{style}\">{text}<span style=\"{}\">{text}</span></p>",
            decoration(random, false)
        ),
    }
}

/// Pages laid out from random decorated blocks.
fn pages(seed: u64) -> (Engine, Vec<Page>) {
    let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let body: String = (0..12).map(|_| block(&mut random, 0)).collect();
    let xhtml = format!("<html><body>{body}</body></html>");
    let mut book = BookBuilder::new().chapter_html("OEBPS/chap1.xhtml", xhtml);
    for i in 0..3 {
        book = book.image(format!("OEBPS/p{i}.png"), image_png(&mut random));
    }
    let book = book.build().unwrap();
    let (engine, mut settings) = engine_and_settings();
    settings.page_width = 360.0;
    settings.page_height = 520.0;
    if random.one_in(2) {
        settings.background_color = Some(Color::rgb(250, 246, 232));
    }
    let mut pages = engine
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    pages.truncate(3);
    (engine, pages)
}

/// The pixels of `window` cut out of `whole`; transparent past its edges.
fn crop(whole: &tiny_skia::Pixmap, window: PixelRect) -> Vec<tiny_skia::PremultipliedColorU8> {
    let mut out = Vec::with_capacity((window.width * window.height) as usize);
    for y in window.y..window.y + window.height {
        for x in window.x..window.x + window.width {
            // `Pixmap::pixel` goes on into the next row past the right edge.
            let inside = x < whole.width() && y < whole.height();
            out.push(match whole.pixel(x, y) {
                Some(pixel) if inside => pixel,
                _ => tiny_skia::PremultipliedColorU8::TRANSPARENT,
            });
        }
    }
    out
}

/// `count` x `count` windows that cover a `width` x `height` page.
fn tiles(width: u32, height: u32, count: u32) -> Vec<PixelRect> {
    let (w, h) = (width.div_ceil(count), height.div_ceil(count));
    (0..count)
        .flat_map(|j| (0..count).map(move |i| PixelRect::new(i * w, j * h, w, h)))
        .collect()
}

/// Draw each window and compare it with the whole page. Returns how many
/// windows were clean, and so were compared.
fn compare(
    renderer: &mut Renderer,
    page: &Page,
    scale: f32,
    windows: &[PixelRect],
    whole: &Rendered,
    name: &str,
) -> usize {
    let mut compared = 0;
    for &window in windows {
        let part = renderer
            .render(page, &RenderOptions::new(scale).with_window(window))
            .unwrap();
        if !part.report().is_clean() {
            continue;
        }
        compared += 1;
        let expected = crop(whole.pixmap(), window);
        let differing = part
            .pixmap()
            .pixels()
            .iter()
            .zip(&expected)
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(
            differing, 0,
            "{name}, scale {scale}, {window:?}: {differing} pixels differ"
        );
    }
    compared
}

#[test]
fn a_window_of_a_decorated_page_is_that_part_of_the_page() {
    let mut renderer = Renderer::new();
    let mut compared = 0;
    let mut backdrops = 0;
    let mut skipped = 0;
    for seed in 0..BOOKS {
        let (_engine, pages) = pages(seed);
        let mut random = Random(seed + 1);
        for (n, page) in pages.iter().enumerate() {
            backdrops += page
                .items()
                .filter(|item| !item.effects().backdrop_filter.is_empty())
                .count();
            let scale = [1.0, 1.7, 0.6, 2.0][random.below(4) as usize];
            let whole = renderer.render(page, &RenderOptions::new(scale)).unwrap();
            let (width, height) = (whole.pixmap().width(), whole.pixmap().height());
            let mut windows = tiles(width, height, 2);
            if !cfg!(debug_assertions) {
                windows.extend(tiles(width, height, 3));
            }
            for _ in 0..if cfg!(debug_assertions) { 2 } else { 8 } {
                windows.push(PixelRect::new(
                    random.below(u64::from(width)) as u32,
                    random.below(u64::from(height)) as u32,
                    1 + random.below(200) as u32,
                    1 + random.below(200) as u32,
                ));
            }
            let name = format!("seed {seed} page {n}");
            compared += compare(&mut renderer, page, scale, &windows, &whole, &name);
            let corner = renderer
                .render(
                    page,
                    &RenderOptions::new(scale).with_window(PixelRect::new(0, 0, 40, 40)),
                )
                .unwrap();
            skipped += corner.report().items_skipped();
        }
    }
    let books = BOOKS as usize;
    assert!(compared > books * 10, "only {compared} windows compared");
    assert!(backdrops > 0, "only {backdrops} backdrop filters");
    assert!(skipped > books * 10, "only {skipped} items skipped");
}

/// Effects that read far from the pixel they make, seen through windows
/// much smaller than their reach.
#[test]
fn a_small_window_of_far_reaching_effects_is_that_part_of_the_page() {
    let boxes: String = [
        "box-shadow:0 0 60px #000",
        "box-shadow:inset 30px 10px 20px 4px #06c,5px 5px 10px #000,inset -8px -8px 12px red",
        "box-shadow:0 0 0 25px #333",
        "box-shadow:90px -40px 6px #070",
        "filter:blur(40px)",
        "filter:drop-shadow(20px 30px 15px #000) blur(7px)",
        "transform:rotate(30deg);box-shadow:25px 15px 18px #000",
        "transform:scale(0.4) rotate(-70deg);filter:blur(9px)",
        "margin-top:-30px;backdrop-filter:blur(30px)",
        "text-shadow:40px 20px 16px red",
    ]
    .iter()
    .map(|css| {
        format!(
            "<div style=\"margin:40px 60px;padding:8px;background:rgba(200,120,40,0.7);{css}\">\
             <p style=\"margin:0\">縦組の本。Agy</p></div>"
        )
    })
    .collect();
    let book = BookBuilder::new()
        .chapter_html("chap1.xhtml", format!("<html><body>{boxes}</body></html>"))
        .build()
        .unwrap();
    let (engine, mut settings) = engine_and_settings();
    settings.page_width = 360.0;
    settings.page_height = 520.0;
    let pages = engine
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    let mut renderer = Renderer::new();
    let mut compared = 0;
    for (n, page) in pages.iter().take(2).enumerate() {
        for scale in [1.0, 1.7] {
            let whole = renderer.render(page, &RenderOptions::new(scale)).unwrap();
            let (width, height) = (whole.pixmap().width(), whole.pixmap().height());
            let mut windows = tiles(width, height, if cfg!(debug_assertions) { 3 } else { 9 });
            let mut random = Random(n as u64 + 7);
            for _ in 0..if cfg!(debug_assertions) { 4 } else { 60 } {
                windows.push(PixelRect::new(
                    random.below(u64::from(width)) as u32,
                    random.below(u64::from(height)) as u32,
                    1 + random.below(24) as u32,
                    1 + random.below(24) as u32,
                ));
            }
            let name = format!("page {n}");
            compared += compare(&mut renderer, page, scale, &windows, &whole, &name);
        }
    }
    assert!(compared > 20, "only {compared} windows compared");
}

/// A page longer than a pixmap can be is drawn a window at a time. Its
/// windows are close to those of the same content on a page that fits.
#[test]
fn a_page_longer_than_a_pixmap_is_drawn_in_windows() {
    let scroll = |paragraphs: usize| {
        let body: String = (0..paragraphs)
            .map(|i| match i % 5 {
                0 => {
                    "<div style=\"height:30px;overflow:hidden;background:#cde;\
                    box-shadow:4px 4px 3px #000\"><p style=\"margin:0\">本の字の行。</p>\
                    <p>隠れた行。</p></div>"
                }
                1 => "<p style=\"text-shadow:3px 3px 2px red\">影のある行。</p>",
                _ => "<p>本の字の行。</p>",
            })
            .collect();
        let book = BookBuilder::new()
            .chapter_html("chap1.xhtml", format!("<html><body>{body}</body></html>"))
            .build()
            .unwrap();
        let (engine, mut settings) = engine_and_settings();
        settings.page_width = 300.0;
        settings.page_height = 600.0;
        settings.writing_mode = Some(hayate_kumihan::WritingMode::Horizontal);
        engine
            .session(book)
            .unwrap()
            .layout_chapter_scroll(0, &settings, hayate_kumihan::ScrollMode::Flow)
            .unwrap()
            .page
    };
    let count = |height: f32| {
        let probe = scroll(100).height() / 100.0;
        (height / probe) as usize
    };
    // Twice over: a glyph moves in page units, its clip in device pixels.
    for scale in [1.0f32, 2.0] {
        let (fits, longer) = (
            scroll(count(15500.0 / scale)),
            scroll(count(20000.0 / scale)),
        );
        assert!(
            fits.height() * scale > 15200.0
                && fits.height() * scale < 16384.0
                && longer.height() * scale > 16384.0,
            "{} {}",
            fits.height(),
            longer.height()
        );
        let mut renderer = Renderer::new();
        let error = renderer
            .render(&longer, &RenderOptions::new(scale))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::LimitExceeded);
        let window = PixelRect::new(0, 14800, 300, 200);
        let options = RenderOptions::new(scale).with_window(window);
        let a = renderer.render(&fits, &options).unwrap();
        let b = renderer.render(&longer, &options).unwrap();
        assert!(b.report().is_clean() && b.report().items_drawn() > 5);
        let far = a
            .pixmap()
            .data()
            .iter()
            .zip(b.pixmap().data())
            .filter(|(a, b)| a.abs_diff(**b) > 8)
            .count();
        assert!(far < 100, "{far} bytes are far apart at {scale}");
    }
}

/// Sizes that cannot be drawn are errors, and nothing panics.
#[test]
fn sizes_that_cannot_be_drawn_are_errors() {
    let mut renderer = Renderer::new();
    let page = Page::new((100.0, 100.0));
    let kind = |renderer: &mut Renderer, page: &Page, options: RenderOptions| {
        renderer
            .render(page, &options)
            .map(|_| ())
            .map_err(|e| e.kind())
    };
    for scale in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1.0, 0.0, 1.0e9] {
        assert_eq!(
            kind(&mut renderer, &page, RenderOptions::new(scale)),
            Err(ErrorKind::InvalidInput),
            "{scale}"
        );
    }
    let window = |w: PixelRect| RenderOptions::new(1.0).with_window(w);
    for empty in [PixelRect::new(0, 0, 0, 10), PixelRect::new(0, 0, 10, 0)] {
        assert_eq!(
            kind(&mut renderer, &page, window(empty)),
            Err(ErrorKind::InvalidInput)
        );
    }
    for large in [
        PixelRect::new(0, 0, 16385, 1),
        PixelRect::new(0, 0, 1, u32::MAX),
        PixelRect::new(0, 0, u32::MAX, u32::MAX),
        PixelRect::new(0, 0, 16384, 16384),
    ] {
        assert_eq!(
            kind(&mut renderer, &page, window(large)),
            Err(ErrorKind::LimitExceeded),
            "{large:?}"
        );
    }
    // A window far outside the page is drawn, and is transparent.
    let far = renderer
        .render(&page, &window(PixelRect::new(u32::MAX, u32::MAX, 3, 3)))
        .unwrap();
    assert!(far.pixmap().data().iter().all(|&b| b == 0));
    assert_eq!(
        kind(
            &mut renderer,
            &Page::new((f32::NAN, 10.0)),
            RenderOptions::new(1.0)
        ),
        Err(ErrorKind::InvalidInput)
    );
    for side in [16385.0, 1.0e30, f32::INFINITY] {
        assert_eq!(
            kind(
                &mut renderer,
                &Page::new((side, 10.0)),
                RenderOptions::new(1.0)
            ),
            Err(ErrorKind::LimitExceeded),
            "{side}"
        );
    }
    // Items with sizes that are not numbers, or past any page.
    let mut odd = Page::new((100.0, 100.0));
    for v in [
        f32::NAN,
        f32::INFINITY,
        -f32::INFINITY,
        1.0e30,
        -1.0e30,
        0.0,
    ] {
        for rect in [
            Rect::new(v, 1.0, 10.0, 10.0),
            Rect::new(1.0, 1.0, v, 10.0),
            Rect::new(1.0, v, 10.0, v),
        ] {
            odd.push_rect(RectPlacement::new(rect, Color::rgb(1, 2, 3)));
            odd.push_rect(RectPlacement::new(rect, Color::rgb(1, 2, 3)).rounded(v));
        }
    }
    assert!(kind(&mut renderer, &odd, RenderOptions::new(1.0)).is_ok());
    assert!(kind(&mut renderer, &odd, window(PixelRect::new(3, 3, 20, 20))).is_ok());

    let mut small = tiny_skia::Pixmap::new(99, 100).unwrap();
    let error = renderer
        .render_into(&page, &mut small.as_mut(), &RenderOptions::new(1.0))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert!(
        small.data().iter().all(|&b| b == 0),
        "the buffer is not touched"
    );
}

#[test]
fn render_into_a_window_is_the_same_as_render() {
    let (_engine, pages) = pages(7);
    let options = RenderOptions::new(1.3).with_window(PixelRect::new(20, 30, 333, 222));
    let mut renderer = Renderer::new();
    let drawn = renderer.render(&pages[0], &options).unwrap();
    let mut buffer = tiny_skia::Pixmap::new(333, 222).unwrap();
    buffer.fill(tiny_skia::Color::from_rgba8(255, 0, 0, 255));
    let report = renderer
        .render_into(&pages[0], &mut buffer.as_mut(), &options)
        .unwrap();
    assert_eq!(buffer.data(), drawn.pixmap().data());
    assert_eq!(report.items_drawn(), drawn.report().items_drawn());
}

/// A page keeps the fonts it is drawn with; a page without fonts says that
/// its glyphs were not drawn.
#[test]
fn a_page_is_drawn_after_its_engine_is_dropped() {
    let (engine, pages) = pages(3);
    let mut renderer = Renderer::new();
    let options = RenderOptions::new(1.0);
    let before = renderer.render(&pages[0], &options).unwrap();
    drop(engine);
    let after = renderer.render(&pages[0], &options).unwrap();
    assert!(after.report().is_clean());
    assert_eq!(after.report().items_skipped(), 0);
    assert_eq!(before.into_pixmap(), after.into_pixmap());
    assert!(Page::new((10.0, 10.0)).fonts().is_none());
}

/// Every glyph, rectangle and image of `items`, one at a time, as its debug
/// form and its paint bounds.
fn one_by_one(items: Items<'_>) -> impl Iterator<Item = (String, Rect)> + '_ {
    items.flat_map(|item| match item {
        Item::Glyphs(run) => run
            .glyphs()
            .map(|glyph| (format!("{glyph:?}"), glyph.paint_bounds()))
            .collect(),
        Item::Rect(rect) => vec![(format!("{rect:?}"), item.paint_bounds())],
        Item::Image(image) => vec![(format!("{image:?}"), item.paint_bounds())],
        _ => Vec::new(),
    })
}

/// `items_in` gives the items whose paint bounds meet the rectangle.
#[test]
fn items_in_is_the_items_whose_paint_bounds_meet() {
    let (_engine, pages) = pages(11);
    let page = &pages[0];
    let mut random = Random(5);
    let meets = |a: Rect, b: Rect| {
        a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
    };
    for _ in 0..200 {
        let rect = Rect::new(
            random.px(-50.0, 360.0),
            random.px(-50.0, 520.0),
            random.px(1.0, 120.0),
            random.px(1.0, 120.0),
        );
        let found: Vec<_> = one_by_one(page.items_in(rect))
            .map(|(item, _)| item)
            .collect();
        let expected: Vec<_> = one_by_one(page.items())
            .filter(|(_, bounds)| meets(*bounds, rect))
            .map(|(item, _)| item)
            .collect();
        assert_eq!(found, expected);
    }
    assert_eq!(page.items_in(Rect::new(10.0, 10.0, 0.0, 10.0)).count(), 0);
}

/// What the renderer draws stays inside `paint_bounds`: each item of a page,
/// drawn alone, leaves no pixel outside them.
#[test]
fn paint_bounds_is_not_narrower_than_what_is_drawn() {
    let mut renderer = Renderer::new();
    let mut checked = 0;
    for seed in 0..BOOKS.min(12) {
        let (_engine, pages) = pages(seed);
        let page = &pages[0];
        let count = one_by_one(page.items()).count();
        for index in (0..count).step_by(1 + count / 60) {
            let mut alone = page.clone();
            let mut at = 0;
            alone.retain_items(|_| {
                at += 1;
                at - 1 == index
            });
            alone.set_background(Some(Color::TRANSPARENT));
            for scale in [1.0f32, 2.0] {
                let drawn = renderer.render(&alone, &RenderOptions::new(scale)).unwrap();
                let only = alone.items().next().expect("one item");
                let bounds = only.paint_bounds();
                let width = drawn.pixmap().width();
                for (i, pixel) in drawn.pixmap().pixels().iter().enumerate() {
                    if pixel.alpha() == 0 {
                        continue;
                    }
                    let (x, y) = ((i as u32 % width) as f32, (i as u32 / width) as f32);
                    assert!(
                        (x + 1.0) / scale > bounds.x
                            && x / scale < bounds.x + bounds.width
                            && (y + 1.0) / scale > bounds.y
                            && y / scale < bounds.y + bounds.height,
                        "seed {seed} item {index} at {scale}: ({x}, {y}) is outside {bounds:?}: {:?}",
                        only.bounds()
                    );
                }
                checked += 1;
            }
        }
    }
    assert!(checked > BOOKS.min(12) as usize * 30, "only {checked}");
}

/// One chapter of horizontal text on a narrow page, laid out as pages or,
/// with `flow`, as one long page.
fn boxes_page(body: &str, flow: bool) -> Page {
    let book = BookBuilder::new()
        .chapter_html("chap1.xhtml", format!("<html><body>{body}</body></html>"))
        .build()
        .unwrap();
    let (engine, mut settings) = engine_and_settings();
    settings.page_width = 300.0;
    settings.page_height = 600.0;
    settings.writing_mode = Some(hayate_kumihan::WritingMode::Horizontal);
    let mut session = engine.session(book).unwrap();
    if flow {
        session
            .layout_chapter_scroll(0, &settings, hayate_kumihan::ScrollMode::Flow)
            .unwrap()
            .page
    } else {
        session.layout(&settings).unwrap().pages.remove(0)
    }
}

fn styled_boxes(styles: &[&str]) -> String {
    styles
        .iter()
        .map(|css| {
            format!(
                "<div style=\"margin:20px 40px;padding:8px;background:rgba(200,120,40,0.7);{css}\">\
                 <p style=\"margin:0\">本の字の行。Agy</p></div>"
            )
        })
        .collect()
}

fn lines_of_text(lines: usize) -> String {
    "<p>本の字の行。</p>".repeat(lines)
}

/// How many lines make a page about `height` long, given the height of one
/// with that many lines.
fn lines_for(height: f32, of: impl Fn(usize) -> f32) -> usize {
    (height / ((of(200) - of(100)) / 100.0)) as usize
}

/// Small windows of `page`, each compared with the whole.
fn small_windows_agree(page: &Page, name: &str, rows: std::ops::Range<u32>) {
    let mut renderer = Renderer::new();
    let whole = renderer.render(page, &RenderOptions::new(1.0)).unwrap();
    assert!(whole.report().is_clean(), "{name}: {:?}", whole.report());
    let width = whole.pixmap().width();
    let mut random = Random(11);
    let windows: Vec<PixelRect> = (0..if cfg!(debug_assertions) { 12 } else { 80 })
        .map(|_| {
            PixelRect::new(
                random.below(u64::from(width)) as u32,
                rows.start + random.below(u64::from(rows.end - rows.start)) as u32,
                1 + random.below(40) as u32,
                1 + random.below(40) as u32,
            )
        })
        .collect();
    let compared = compare(&mut renderer, page, 1.0, &windows, &whole, name);
    assert_eq!(compared, windows.len(), "{name}");
}

/// A transform with a clip or a mask and no shadow or blur: a window reads
/// exactly the pixels its own pixels show.
#[test]
fn a_window_of_transformed_and_clipped_boxes_is_that_part_of_the_page() {
    let body = styled_boxes(&[
        "transform:rotate(20deg);clip-path:circle(45%)",
        "transform:scale(1.3) rotate(-8deg);mask:linear-gradient(90deg,#000,transparent)",
        "transform:rotate(-35deg)",
        "transform:translate(20.5px,3.3px);clip-path:inset(5px)",
    ]);
    let page = boxes_page(&body, false);
    small_windows_agree(&page, "transforms", 0..300);
}

/// Glyphs far from a window are passed over; the ones whose ink or stroke
/// reaches into it are not.
#[test]
fn a_window_of_large_text_with_wide_lines_is_that_part_of_the_page() {
    let body = "<p style=\"font-size:48px;-webkit-text-stroke:12px red\">永Agy永Agy永Agy</p>\
                <p style=\"font-size:12px\">本の字の行。Agy本の字の行。</p>";
    let page = boxes_page(body, false);
    small_windows_agree(&page, "wide lines", 0..300);
}

/// Draw a page of the test font whose glyphs go far past their cells, and
/// compare every strip of it, two pixels wide or high, with the whole page.
fn far_ends_agree(writing: hayate_kumihan::WritingMode, css: &str, text: &str, name: &str) {
    let mut engine = Engine::new();
    let mut settings = LayoutSettings::default();
    settings.font_family = engine
        .load_user_font_bytes(include_bytes!(
            "../../kumihan/tests/fonts/HayateTestReach.ttf"
        ))
        .expect("test font")
        .families
        .remove(0);
    settings.page_width = 600.0;
    settings.page_height = 1000.0;
    settings.writing_mode = Some(writing);
    // Lines of text before, so that there is room on every side of the last
    // one: the far ends go up, down, right and left of it.
    let room = "あ<br/>".repeat(10);
    let body = format!(
        "<div style=\"margin:0 150px\">\
         <p style=\"margin:0;text-indent:0;font-size:12px\">{room}</p>\
         <p style=\"margin:0;text-indent:0;font-size:12px;{css}\">{text}</p></div>"
    );
    let book = BookBuilder::new()
        .chapter_html("chap1.xhtml", format!("<html><body>{body}</body></html>"))
        .build()
        .unwrap();
    let mut session = engine.session(book).unwrap();
    let page = session.layout(&settings).unwrap().pages.remove(0);

    let mut renderer = Renderer::new();
    for scale in [0.5f32, 1.0, 2.0] {
        let whole = renderer.render(&page, &RenderOptions::new(scale)).unwrap();
        assert!(whole.report().is_clean(), "{name}: {:?}", whole.report());
        let (width, height) = (whole.pixmap().width(), whole.pixmap().height());
        let windows: Vec<PixelRect> = (0..width / 2)
            .map(|x| PixelRect::new(x * 2, 0, 2, height))
            .chain((0..height / 2).map(|y| PixelRect::new(0, y * 2, width, 2)))
            .collect();
        let compared = compare(&mut renderer, &page, scale, &windows, &whole, name);
        assert_eq!(compared, windows.len(), "{name}");
    }
}

/// A window holding only the far end of a glyph draws it, since the reach is
/// read from the box the font states: upright, slanted, lined, moved by
/// shaping, and turned in vertical text.
#[test]
fn a_window_holding_the_far_end_of_a_glyph_draws_it() {
    use hayate_kumihan::WritingMode::{Horizontal, Vertical};
    const ALL: &str = "ああ\u{222b}あ\u{222e}あ\u{2231}ああ";
    far_ends_agree(Horizontal, "", ALL, "upright");
    far_ends_agree(
        Horizontal,
        "font-style:italic",
        "ああ\u{222e}ああ",
        "slanted",
    );
    far_ends_agree(
        Horizontal,
        "-webkit-text-stroke:6em red",
        "ああ\u{222b}ああ",
        "lined",
    );
    for orientation in ["mixed", "upright", "sideways"] {
        let css = format!("text-orientation:{orientation}");
        far_ends_agree(Vertical, &css, ALL, orientation);
    }
}

#[test]
fn a_window_of_two_overlapping_backdrop_filters_is_that_part_of_the_page() {
    let body = format!(
        "<p style=\"font-size:40px\">下の大きな字の行。</p>{}",
        styled_boxes(&[
            "margin-top:-70px;background:rgba(255,255,255,0.3);backdrop-filter:blur(20px)",
            "margin-top:-50px;background:rgba(255,255,255,0.3);backdrop-filter:blur(16px)",
        ])
    );
    let page = boxes_page(&body, false);
    small_windows_agree(&page, "backdrops", 0..180);
}

/// A layer is at most 8192 pixels long: a box longer than that has its
/// shadow cut there, the same in a window as in the whole page.
#[test]
fn a_window_of_a_box_longer_than_its_layer_is_that_part_of_the_page() {
    let boxed = |lines: usize| {
        boxes_page(
            &format!(
                "<div style=\"margin:20px 40px;background:#ccc;box-shadow:20px 30px 40px #000\">\
                 {}</div>",
                lines_of_text(lines)
            ),
            true,
        )
    };
    let page = boxed(lines_for(9000.0, |n| boxed(n).height()));
    let height = page.height();
    assert!(height > 8500.0 && height < 16384.0, "{height}");
    small_windows_agree(&page, "top", 0..80);
    small_windows_agree(&page, "the end of the layer", 8100..8300);
    let bottom = height as u32;
    small_windows_agree(&page, "bottom", bottom - 80..bottom);
}

/// A page too long for one pixmap has no whole drawing to compare with, and
/// its windows are drawn on a sheet that starts near them: two windows that
/// overlap have the same pixels there.
#[test]
fn overlapping_windows_of_a_page_longer_than_a_pixmap_agree() {
    let boxes = styled_boxes(&[
        "box-shadow:0 0 40px #000",
        "filter:blur(12px)",
        "margin-top:-30px;backdrop-filter:blur(20px)",
        "transform:rotate(15deg);box-shadow:25px 15px 18px #000",
    ]);
    let after = |lines: usize| {
        let body = format!("{}{boxes}{}", lines_of_text(lines), lines_of_text(10));
        boxes_page(&body, true)
    };
    let lines = lines_for(16500.0, |n| after(n).height());
    let page = after(lines);
    // Where the boxes start: under the lines before them.
    let top = (lines as f32 * (after(200).height() - after(100).height()) / 100.0) as u32;
    assert!(page.height() > 16384.0, "{}", page.height());
    let mut renderer = Renderer::new();
    let mut draw = |window: PixelRect| {
        let drawn = renderer
            .render(&page, &RenderOptions::new(1.0).with_window(window))
            .unwrap();
        assert!(drawn.report().is_clean(), "{:?}", drawn.report());
        drawn.into_pixmap()
    };
    let first = PixelRect::new(0, top, 300, 160);
    let a = draw(first);
    for (dx, dy) in [(0, 40), (37, 90), (150, 130)] {
        let second = PixelRect::new(dx, first.y + dy, 300 - dx, 200);
        let b = draw(second);
        for y in 0..first.height - dy {
            for x in 0..second.width {
                assert_eq!(
                    a.pixel(x + dx, y + dy),
                    b.pixel(x, y),
                    "{second:?} at ({x}, {y})"
                );
            }
        }
    }
}

/// What cannot be drawn is counted, and the drawing is still `Ok`.
#[test]
fn what_is_left_out_is_counted() {
    let page = |xhtml: &str, font_size: f32| {
        let book = BookBuilder::new()
            .chapter_html("chap1.xhtml", format!("<html><body>{xhtml}</body></html>"))
            .build()
            .unwrap();
        let (engine, mut settings) = engine_and_settings();
        settings.font_size = font_size;
        engine
            .session(book)
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages
            .remove(0)
    };
    let mut renderer = Renderer::new();
    // A glyph of 512 px at 64 times is too large to draw.
    let large = page("<p>字</p>", 512.0);
    let corner = PixelRect::new(0, 0, 16384, 4096);
    let drawn = renderer
        .render(&large, &RenderOptions::new(64.0).with_window(corner))
        .unwrap();
    assert!(
        drawn.report().glyphs_not_drawn() >= 1,
        "{:?}",
        drawn.report()
    );
    assert!(!drawn.report().is_clean());
    let shadows = ["1px 1px red"; 9].join(",");
    let many = page(&format!("<p style=\"box-shadow:{shadows}\">影</p>"), 16.0);
    let drawn = renderer.render(&many, &RenderOptions::new(1.0)).unwrap();
    assert_eq!(drawn.report().effects_dropped(), 1, "{:?}", drawn.report());
    assert!(!drawn.report().is_clean());
}
