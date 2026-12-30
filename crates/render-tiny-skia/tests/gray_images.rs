//! A gray image is held as one byte a pixel. It draws the same bytes as the
//! same picture written with three equal colour channels, which is held as
//! RGBA.

use hayate_kumihan::display::{
    DecodedImage, ImageHandle, ImagePlacement, ImageRendering, PixelFormat, Rect, Shadow,
};
use hayate_kumihan::{
    BookBuilder, Color, Engine, FixedSpreadOptions, Format, LayoutSettings, OpenOptions, Page, Size,
};
use hayate_kumihan_render_tiny_skia::{PixelRect, RenderOptions, Renderer, RendererOptions};
use image::ImageEncoder as _;
use std::io::Write as _;

/// The two forms of one picture: a gray PNG and an RGB PNG.
fn pictures(width: u32, height: u32) -> [Vec<u8>; 2] {
    let gray: Vec<u8> = (0..height)
        .flat_map(|y| (0..width).map(move |x| ((x * 37 + y * 101 + x * y * 7) % 256) as u8))
        .collect();
    let rgb: Vec<u8> = gray.iter().flat_map(|&l| [l; 3]).collect();
    let png = |data: &[u8], form| {
        let mut out = Vec::new();
        image::codecs::png::PngEncoder::new(&mut out)
            .write_image(data, width, height, form)
            .unwrap();
        out
    };
    [
        png(&gray, image::ExtendedColorType::L8),
        png(&rgb, image::ExtendedColorType::Rgb8),
    ]
}

fn handles(width: u32, height: u32) -> [ImageHandle; 2] {
    let [gray, rgb] =
        pictures(width, height).map(|bytes| ImageHandle::from_encoded(bytes).unwrap());
    assert_eq!(gray.pixel_format(), PixelFormat::Gray8);
    assert_eq!(rgb.pixel_format(), PixelFormat::Rgba8Premultiplied);
    [gray, rgb]
}

fn draw(renderer: &mut Renderer, page: &Page, scale: f32) -> Vec<u8> {
    let rendered = renderer.render(page, &RenderOptions::new(scale)).unwrap();
    let report = rendered.report();
    assert_eq!(report.images_not_drawn(), 0, "{:?}", report);
    rendered.into_pixmap().take()
}

#[test]
fn a_placed_gray_image_draws_as_the_same_picture_in_colour() {
    // 奇数の辺の絵。箱は、元の大きさ、拡大、縮小、8 倍を超える縮小、紙の外へのはみ出し。
    let boxes = [
        Rect::new(3.0, 2.0, 131.0, 97.0),
        Rect::new(3.3, 2.7, 301.0, 211.0),
        Rect::new(0.0, 0.0, 70.0, 49.0),
        Rect::new(1.0, 1.0, 33.0, 25.0),
        Rect::new(5.0, 5.0, 11.0, 9.0),
        Rect::new(-40.0, -30.0, 131.0, 97.0),
        Rect::new(-40.5, -30.5, 260.0, 190.0),
        Rect::new(150.0, 120.0, 131.0, 97.0),
    ];
    let [gray, rgb] = handles(131, 97);
    let made = |image: &ImageHandle| {
        let pixels = image.decode().unwrap();
        ImageHandle::from_decoded(match pixels.format() {
            PixelFormat::Gray8 => {
                DecodedImage::new_gray(131, 97, pixels.pixels().to_vec()).unwrap()
            }
            _ => DecodedImage::new(131, 97, pixels.pixels().to_vec()).unwrap(),
        })
    };
    let pairs = [[gray.clone(), rgb.clone()], [made(&gray), made(&rgb)]];
    for (from, [gray, rgb]) in pairs.iter().enumerate() {
        for rect in boxes {
            for rendering in [ImageRendering::Auto, ImageRendering::Pixelated] {
                for scale in [0.5, 1.0, 2.0] {
                    let drawn = |image: &ImageHandle| {
                        let mut page = Page::new((200.0, 160.0));
                        page.push_image(
                            ImagePlacement::new(rect, image.clone())
                                .with_image_rendering(rendering),
                        );
                        draw(&mut Renderer::new(), &page, scale)
                    };
                    assert!(
                        drawn(gray) == drawn(rgb),
                        "{from} {rect:?} {rendering:?} {scale}"
                    );
                }
            }
        }
    }
}

/// Pairs of a gray picture and the same picture in colour, in the forms a
/// gray file comes in.
fn forms(width: u32, height: u32) -> [(&'static str, [Vec<u8>; 2]); 3] {
    let value = |x: u32, y: u32| x * 2311 + y * 4513 + x * y * 97;
    let deep = image::ImageBuffer::from_fn(width, height, |x, y| image::Luma([value(x, y) as u16]));
    let smooth = image::GrayImage::from_fn(width, height, |x, y| {
        image::Luma([((x + y) * 2 + (x * y) % 7) as u8])
    });
    let png = |picture: image::DynamicImage, format| {
        let mut out = std::io::Cursor::new(Vec::new());
        picture.write_to(&mut out, format).unwrap();
        out.into_inner()
    };
    let in_colour = |file: &[u8]| {
        // 16 bit は、8 bit の色の絵に丸めた値で比べる。
        let gray = image::load_from_memory(file).unwrap().into_luma8();
        let rgb = image::DynamicImage::ImageLuma8(gray).into_rgb8();
        png(rgb.into(), image::ImageFormat::Png)
    };
    let pair = |file: Vec<u8>| {
        let colour = in_colour(&file);
        [file, colour]
    };
    [
        ("8 bits", pictures(width, height)),
        ("16 bits", pair(png(deep.into(), image::ImageFormat::Png))),
        ("jpeg", pair(png(smooth.into(), image::ImageFormat::Jpeg))),
    ]
}

/// A page with `image` in two boxes, the second with a mask of the same
/// picture that reaches past its box.
fn page_of(image: &ImageHandle) -> Page {
    let mut page = Page::new((200.0, 120.0));
    page.push_image(ImagePlacement::new(
        Rect::new(2.0, 3.0, 67.0, 45.0),
        image.clone(),
    ));
    let mut masked = ImagePlacement::new(Rect::new(90.0, 10.0, 61.0, 41.0), image.clone())
        .with_image_rendering(ImageRendering::Pixelated);
    masked.effects_mut().mask_image = Some(image.clone());
    masked.effects_mut().shadow.push(Shadow {
        dx: 7.0,
        dy: 5.0,
        blur: 3.0,
        spread: 0.0,
        color: Color::rgba(0, 0, 0, 128),
        inset: false,
    });
    page.push_image(masked);
    page
}

/// A comic of two pictures, each shown as a page of a spread, drawn.
fn spread(image: &[u8]) -> Vec<Vec<u8>> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(&mut bytes);
    for name in ["1.png", "2.png", "3.png"] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(image).unwrap();
    }
    zip.finish().unwrap();
    let book = OpenOptions::default()
        .open_bytes(bytes.get_ref(), Format::Cbz)
        .unwrap();
    let pages = book
        .fixed_layout_spread_pages(Size::new(400.0, 300.0), &FixedSpreadOptions::default())
        .unwrap();
    let mut renderer = Renderer::new();
    pages
        .iter()
        .map(|layout| draw(&mut renderer, &layout.page, 1.0))
        .collect()
}

#[test]
fn every_way_of_drawing_gives_the_same_bytes_for_both_forms() {
    for (name, [gray, colour]) in forms(131, 97) {
        let drawn = |bytes: &[u8]| {
            let image = ImageHandle::from_encoded(bytes.to_vec()).unwrap();
            let page = page_of(&image);
            let options = RenderOptions::new(1.0);
            let whole = draw(&mut Renderer::new(), &page, 1.0);
            let mut all = vec![whole];
            // 先読みしてから描く。
            let mut renderer = Renderer::new();
            renderer.preload(&page, &options).unwrap();
            all.push(draw(&mut renderer, &page, 1.0));
            // 窓に分けて描く。覚えが無い描画器も。
            let small = RendererOptions::new().with_image_cache(0);
            for mut renderer in [Renderer::new(), Renderer::with_options(small)] {
                for (x, y) in [(0, 0), (31, 17), (101, 9)] {
                    let window = PixelRect::new(x, y, 77, 53);
                    let options = RenderOptions::new(1.0).with_window(window);
                    let rendered = renderer.render(&page, &options).unwrap();
                    assert_eq!(rendered.report().images_not_drawn(), 0);
                    all.push(rendered.into_pixmap().take());
                }
            }
            all
        };
        assert!(drawn(&gray) == drawn(&colour), "{name}");
        let spreads = spread(&gray);
        assert!(spreads.len() >= 2, "{name}");
        assert!(spreads == spread(&colour), "{name}: spread");
    }
}

/// The pages of a chapter that places `image` in many ways, drawn.
fn book(image: &[u8], scale: f32) -> Vec<Vec<u8>> {
    let style = "div{width:180px;height:60px}img{display:block}";
    let body = r#"
        <img src="a.png" alt="" />
        <img src="a.png" alt="" style="width:90px;height:90px;object-fit:cover"/>
        <img src="a.png" alt="" style="width:120px;height:40px;object-fit:none;object-position:right bottom"/>
        <img src="a.png" alt="" style="width:33px;height:25px;image-rendering:pixelated"/>
        <img src="a.png" alt="" style="width:100px;opacity:0.5"/>
        <img src="a.png" alt="" style="width:100px;filter:invert(1) brightness(0.8)"/>
        <img src="a.png" alt="" style="width:100px;border-radius:20px;transform:rotate(20deg)"/>
        <div style="background-color:#c08040"><img src="a.png" alt="" style="width:100px;mix-blend-mode:multiply"/></div>
        <div style="background-color:#204080;mask-image:url(a.png)">mask</div>
        <div style="background-image:url(a.png);background-size:50px 37px"></div>
        <div style="background-image:url(a.png)"></div>
        <img src="a.png" alt="" style="width:31px;height:29px;object-fit:cover;object-position:right bottom"/>
    "#;
    let built = BookBuilder::new()
        .image("OEBPS/a.png", image.to_vec())
        .chapter_html(
            "OEBPS/chap1.xhtml",
            format!("<html><head><style>{style}</style></head><body>{body}</body></html>"),
        )
        .build()
        .unwrap();
    let pages = Engine::new()
        .session(built)
        .unwrap()
        .layout(&LayoutSettings::default())
        .unwrap()
        .pages;
    let mut renderer = Renderer::new();
    pages
        .iter()
        .map(|page| draw(&mut renderer, page, scale))
        .collect()
}

#[test]
fn a_chapter_with_a_gray_image_draws_as_with_the_same_picture_in_colour() {
    let [gray, rgb] = pictures(131, 97);
    for scale in [0.5, 1.0, 2.0] {
        let drawn = book(&gray, scale);
        assert!(!drawn.is_empty());
        assert!(drawn == book(&rgb, scale), "{scale}");
    }
}

#[test]
fn a_turned_gray_image_inside_an_svg_draws_as_in_colour() {
    // TIFF の見出しと 1 つの項目（向き 0x0112、short、6）。
    let exif = vec![
        b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
    ];
    let turned = |data: &[u8], form| {
        let mut out = Vec::new();
        let mut encoder = image::codecs::png::PngEncoder::new(&mut out);
        encoder.set_exif_metadata(exif.clone()).unwrap();
        encoder.write_image(data, 8, 4, form).unwrap();
        out
    };
    let gray: Vec<u8> = (0..32).map(|i| i * 8).collect();
    let rgb: Vec<u8> = gray.iter().flat_map(|&l| [l; 3]).collect();
    let drawn = |image: Vec<u8>| {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 4 8" width="120" height="240">
            <image href="a.png" width="4" height="8"/></svg>"#;
        let built = BookBuilder::new()
            .image("OEBPS/a.png", image)
            .chapter_html(
                "OEBPS/chap1.xhtml",
                format!("<html><body>{svg}</body></html>"),
            )
            .build()
            .unwrap();
        let pages = Engine::new()
            .session(built)
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap()
            .pages;
        let mut renderer = Renderer::new();
        draw(&mut renderer, &pages[0], 1.0)
    };
    let in_gray = drawn(turned(&gray, image::ExtendedColorType::L8));
    // 絵が描かれていなければ、比べても意味が無い。
    assert!(in_gray.chunks(4).any(|p| p[0] > 0 && p[0] < 250));
    assert!(in_gray == drawn(turned(&rgb, image::ExtendedColorType::Rgb8)));
}
