//! What can be done with a laid-out page through its methods alone: drawing it
//! with a renderer of your own, putting things on top of it, and marking the
//! sentence being read aloud, search hits and links.
//!
//! ```text
//! cargo run -p hayate-kumihan --example page_api -- book.epub font.ttf
//! ```

use std::error::Error;

use hayate_kumihan::display::{BlendMode, GlyphOrientation, ItemMut};
use hayate_kumihan::search::SearchOptions;
use hayate_kumihan::speech::SpeechOptions;
use hayate_kumihan::{
    Color, Engine, Fonts, GlyphImageKind, Highlight, Item, LayoutSettings, Page, Rect,
    RectPlacement,
};

/// A renderer of your own, as small as it can be: RGBA pixels, one per page unit.
struct Canvas {
    width: usize,
    height: usize,
    pixels: Vec<[u8; 4]>,
}

impl Canvas {
    fn blend(&mut self, x: i32, y: i32, [r, g, b, a]: [u8; 4]) {
        let (Ok(x), Ok(y)) = (usize::try_from(x), usize::try_from(y)) else {
            return;
        };
        if x >= self.width || y >= self.height {
            return;
        }
        if let Some(pixel) = self.pixels.get_mut(y * self.width + x) {
            let mix = |under: u8, over: u8| {
                let (under, over, a) = (u32::from(under), u32::from(over), u32::from(a));
                ((under * (255 - a) + over * a) / 255) as u8
            };
            *pixel = [mix(pixel[0], r), mix(pixel[1], g), mix(pixel[2], b), 255];
        }
    }

    fn draw(page: &Page, fonts: &Fonts) -> Result<Self, Box<dyn Error>> {
        let (width, height) = (page.width() as usize, page.height() as usize);
        let background = page.background().map_or([255; 4], |color| color.to_array());
        let mut canvas = Canvas {
            width,
            height,
            pixels: vec![background; width * height],
        };
        // The items are in painting order already. Decorations (shadows,
        // transforms, clips and so on) are in `item.effects()`; they are left
        // out here.
        for item in page.items() {
            match item {
                Item::Rect(rect) => canvas.fill(rect.rect(), rect.color()),
                Item::Image(image) => {
                    let to = image.rect();
                    // Pictures far larger than the page are decoded smaller.
                    let source = image.image().decode_scaled((width as u32, height as u32))?;
                    // The crop is in pixels of the image, and the pixels decoded
                    // can be fewer (a heavy SVG).
                    let fx = source.width() as f32 / image.image().width() as f32;
                    let fy = source.height() as f32 / image.image().height() as f32;
                    let from = image.crop().map_or(
                        Rect {
                            x: 0.0,
                            y: 0.0,
                            width: source.width() as f32,
                            height: source.height() as f32,
                        },
                        |crop| Rect {
                            x: crop.x * fx,
                            y: crop.y * fy,
                            width: crop.width * fx,
                            height: crop.height * fy,
                        },
                    );
                    // For a gray image this makes a copy: once, not for every pixel.
                    let rgba = source.to_rgba();
                    for y in to.y as i32..(to.y + to.height) as i32 {
                        for x in to.x as i32..(to.x + to.width) as i32 {
                            let u = from.x + (x as f32 - to.x) / to.width * from.width;
                            let v = from.y + (y as f32 - to.y) / to.height * from.height;
                            let at = (v as usize * source.width() as usize + u as usize) * 4;
                            if let Some(&[r, g, b, a]) = rgba.get(at..at + 4) {
                                // The pixels are premultiplied by their alpha.
                                let plain = |c: u8| {
                                    (u32::from(c) * 255 / u32::from(a.max(1))).min(255) as u8
                                };
                                canvas.blend(x, y, [plain(r), plain(g), plain(b), a]);
                            }
                        }
                    }
                }
                // Glyphs that share a look come together as a run.
                Item::Glyphs(run) => {
                    for glyph in run.glyphs() {
                        let Ok(Some(bitmap)) = fonts.glyph_image(glyph, 1.0) else {
                            continue;
                        };
                        let at = glyph.image_position(&bitmap);
                        let orientation = glyph.orientation();
                        for row in 0..bitmap.height {
                            for column in 0..bitmap.width {
                                let index = (row * bitmap.width + column) as usize;
                                let color = match bitmap.kind {
                                    GlyphImageKind::Color => bitmap
                                        .data()
                                        .get(index * 4..index * 4 + 4)
                                        .and_then(|p| p.try_into().ok()),
                                    _ => bitmap.data().get(index).map(|&coverage| {
                                        let mut color = glyph.color().to_array();
                                        color[3] =
                                            (u32::from(color[3]) * u32::from(coverage) / 255) as u8;
                                        color
                                    }),
                                };
                                // A sideways or turned glyph is turned a quarter.
                                let (dx, dy) = match orientation {
                                    GlyphOrientation::Sideways | GlyphOrientation::TurnedRight => {
                                        (bitmap.height - 1 - row, column)
                                    }
                                    GlyphOrientation::TurnedLeft => {
                                        (row, bitmap.width - 1 - column)
                                    }
                                    _ => (column, row),
                                };
                                if let Some(color) = color {
                                    canvas.blend(
                                        at.x as i32 + dx as i32,
                                        at.y as i32 + dy as i32,
                                        color,
                                    );
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(canvas)
    }

    fn fill(&mut self, rect: Rect, color: Color) {
        for y in rect.y as i32..(rect.y + rect.height) as i32 {
            for x in rect.x as i32..(rect.x + rect.width) as i32 {
                self.blend(x, y, color.to_array());
            }
        }
    }

    fn inked(&self) -> usize {
        self.pixels.iter().filter(|p| p[0] < 128).count()
    }
}

/// The glyphs of a run, or 1 for a rectangle or an image.
fn count(item: Item<'_>) -> usize {
    match item {
        Item::Glyphs(run) => run.glyphs().len(),
        _ => 1,
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let (Some(book_path), Some(font_path)) = (args.next(), args.next()) else {
        return Err("usage: page_api book.epub font.ttf".into());
    };
    let mut engine = Engine::builder().system_fonts(false).build();
    let font = engine.load_user_font_file(&font_path)?;
    let family = font.families.first().ok_or("the font names no family")?;
    let settings = LayoutSettings::default().with_font_family(family.clone());
    let mut session = engine.session(hayate_kumihan::open(&book_path)?)?;
    let layout = session.layout(&settings)?;
    let mut page = layout.pages.first().ok_or("the book has no pages")?.clone();
    let chapter = page.range().chapter_index();

    // 1. Draw it yourself.
    let canvas = Canvas::draw(&page, session.fonts())?;
    println!(
        "page at {:?}, {:?}: {} items, {} dark pixels",
        page.range().start(),
        page.writing_mode(),
        page.items().map(count).sum::<usize>(),
        canvas.inked()
    );

    // 2. Mark search hits, and the sentence being read aloud, behind the text.
    let book = session.book();
    let word: String = book
        .chapter(chapter)
        .ok_or("no chapter")?
        .speech_segments(&SpeechOptions::default())
        .unwrap()
        .segments
        .first()
        .map(|sentence| sentence.text.chars().take(2).collect())
        .unwrap_or_default();
    let hits = book.search(&word, &SearchOptions::default())?.hits;
    let color = Color::rgb(255, 230, 0);
    let marks: Vec<_> = hits
        .iter()
        .map(|h| Highlight::new(h.range, color))
        .collect();
    page.apply_highlights(&marks);
    let spoken = book
        .chapter(chapter)
        .ok_or("no chapter")?
        .speech_segments(&SpeechOptions::default())
        .unwrap();
    if let Some(sentence) = spoken.segments.first() {
        let marks = page.highlight_rects(sentence.range, Color::rgb(180, 220, 255));
        println!(
            "read aloud: {:?} in {} rectangles",
            sentence.text,
            marks.len()
        );
        page.insert_behind_text(marks);
    }

    // 3. Put things of your own on top, and follow links.
    page.push_rect(RectPlacement::new(
        Rect::new(0.0, 0.0, page.width(), 4.0),
        Color::rgb(200, 0, 0),
    ));
    let first_image = page.images().next().cloned();
    if let Some(image) = first_image {
        let corner = Rect {
            x: 0.0,
            y: 4.0,
            width: 64.0,
            height: 64.0,
        };
        page.push_image(image.with_rect(corner).with_corner_radius(8.0));
    }
    // 4. Restyle what is already on the page, where it is.
    page.set_background(Some(Color::rgb(250, 248, 240)));
    page.for_each_item_mut(|item| match item {
        ItemMut::Rect(rect) => {
            let color = rect.color();
            *rect = rect
                .clone()
                .with_color(Color::rgba(color.r, color.g, color.b, color.a / 2));
        }
        ItemMut::Glyph(mut glyph) if glyph.glyph().source_char() == '朝' => {
            glyph.effects_mut().blend_mode = Some(BlendMode::Multiply);
        }
        _ => {}
    });
    for link in page.links() {
        let area = link.rect();
        let (x, y) = (area.x + area.width / 2.0, area.y + area.height / 2.0);
        if let Some(found) = page.link_at_point((x, y)) {
            println!("link at ({x:.0}, {y:.0}): {}", found.target().href());
        }
    }
    println!(
        "{} items after marking",
        page.items().map(count).sum::<usize>()
    );
    Ok(())
}
