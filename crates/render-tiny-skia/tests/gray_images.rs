//! A gray image is held as one byte a pixel. It draws the same bytes as the
//! same picture written with three equal colour channels, which is held as
//! RGBA.

use hayate_kumihan::display::{
    DecodedImage, ImageHandle, ImagePlacement, ImageRendering, PixelFormat, Rect,
};
use hayate_kumihan::{BookBuilder, Engine, LayoutSettings, Page};
use hayate_kumihan_render_tiny_skia::{RenderOptions, Renderer};
use image::ImageEncoder as _;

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
                        let mut page = Page::new(200.0, 160.0);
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
