//! A card, a caption and a text clamped to a number of lines, drawn without a
//! book: HTML or plain text is laid out as one page, and the picture is cut to
//! what the page holds.
//!
//! Only the font given on the command line is used, so the pictures are the
//! same on every machine.
//!
//! ```text
//! cargo run -p hayate-kumihan-render-tiny-skia --example html_card -- font.ttf [output-dir]
//! ```

use std::error::Error;
use std::path::{Path, PathBuf};

use hayate_kumihan::{Engine, LayoutSettings, Page, PageLayout};
use hayate_kumihan_render_tiny_skia::{PixelRect, RenderOptions, Renderer};

/// Pixels for one CSS px.
const SCALE: f32 = 2.0;

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let font = args
        .next()
        .ok_or("usage: html_card font.ttf [output-dir]")?;
    let output = args
        .next()
        .map_or_else(|| PathBuf::from("."), PathBuf::from);

    let mut engine = Engine::builder().system_fonts(false).build();
    let loaded = engine.load_user_font_bytes(&std::fs::read(font)?)?;
    let family = loaded.families.first().ok_or("the font names no family")?;

    let mut settings = LayoutSettings::default();
    settings.font_family.clone_from(family);
    // The default is the margin of a book page; a card draws its own edges.
    settings.margin = Some(0.0);
    let mut renderer = Renderer::new();

    // The page is as wide as the settings say, and as high as its content.
    settings.page_width = 320.0;
    let card = engine.layout_html(
        "<p style=\"border: 2px solid #345; padding: 16px; margin: 0; text-indent: 0\">\
         <b style=\"font-size: 1.4em\">吾輩は猫である</b><br>\
         名前はまだない。どこでうまれたかも、とんとわからぬ。\
         </p>",
        &settings,
    )?;
    save(&mut renderer, &card.page, &output.join("card.png"))?;

    // A width no line reaches: the text keeps to one line, and its own width is
    // read from the page.
    settings.page_width = 10_000.0;
    let caption = engine.layout_text("名前はまだない。", &settings)?;
    save(&mut renderer, &caption.page, &output.join("caption.png"))?;

    // No more than two lines, the last one ending in an ellipsis.
    settings.page_width = 320.0;
    let text = "吾輩は猫である。名前はまだない。どこでうまれたかも、とんとわからぬ。\
                何でも薄暗いじめじめした所で泣いていた事だけは記憶している。";
    let clamped = clamp_lines(&engine, text, &settings, 2)?;
    save(&mut renderer, &clamped.page, &output.join("clamped.png"))?;
    Ok(())
}

/// Lay out plain text in at most `max` lines. A longer text is cut and ends in
/// an ellipsis.
///
/// The text is laid out again for each cut that is tried: the ellipsis needs
/// room of its own, and a line may not begin with it, so the characters before
/// it can move to the next line.
pub fn clamp_lines(
    engine: &Engine,
    text: &str,
    settings: &LayoutSettings,
    max: usize,
) -> Result<PageLayout, Box<dyn Error>> {
    // The line ranges of the page count characters in the text with `\n` line
    // breaks.
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let whole = engine.layout_text(&text, settings)?;
    let lines = whole.page.lines();
    if lines.len() <= max {
        return Ok(whole);
    }
    let last = max.checked_sub(1).ok_or("no line to keep")?;
    let end = lines[last].range().end().char_offset.get();
    // This cuts between characters; a text with combining marks or emoji
    // sequences is better cut between grapheme clusters.
    let mut kept: Vec<char> = text.chars().take(end).collect();
    loop {
        while kept.last().is_some_and(|c| c.is_whitespace()) {
            kept.pop();
        }
        let cut: String = kept.iter().copied().chain(['…']).collect();
        let layout = engine.layout_text(&cut, settings)?;
        if layout.page.lines().len() <= max {
            return Ok(layout);
        }
        kept.pop()
            .ok_or("the lines are too short for an ellipsis")?;
    }
}

/// Draw the part of the page that holds something.
fn save(renderer: &mut Renderer, page: &Page, path: &Path) -> Result<(), Box<dyn Error>> {
    let ink = page.ink_bounds().ok_or("nothing to draw")?;
    let left = (ink.x * SCALE).floor().max(0.0);
    let top = (ink.y * SCALE).floor().max(0.0);
    let right = ((ink.x + ink.width) * SCALE).ceil();
    let bottom = ((ink.y + ink.height) * SCALE).ceil();
    // Blank text alone can give bounds with no width or height.
    if right <= left || bottom <= top {
        return Err("nothing to draw".into());
    }
    let window = PixelRect::new(
        left as u32,
        top as u32,
        (right - left) as u32,
        (bottom - top) as u32,
    );
    let options = RenderOptions::new(SCALE).with_window(window);
    let drawn = renderer.render(page, &options)?;
    drawn.pixmap().save_png(path)?;
    println!(
        "{}: {} x {}",
        path.display(),
        drawn.pixmap().width(),
        drawn.pixmap().height()
    );
    Ok(())
}
