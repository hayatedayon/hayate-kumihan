//! Two facing pages of a reflowable book, as on a wide screen.
//! (For books with a fixed layout, see `fixed_layout`.)
//!
//! `cargo run -p hayate-kumihan-render-tiny-skia --example two_pages -- [book] [--font file] [--out folder]`

pub mod sample;

use hayate_kumihan::reading::{spread_for_page, spread_layout, SpreadOptions};
use hayate_kumihan_render_tiny_skia::{RenderOptions, Renderer};
use sample::{Args, Result};

pub fn run(args: &Args) -> Result<()> {
    let (engine, settings) = args.engine()?;
    let mut session = engine.session(args.open()?)?;
    let pages = session.layout(&settings)?.pages;

    let mut options = SpreadOptions::default();
    options.page_width = settings.page_width;
    options.page_height = settings.page_height;
    options.gutter = 24.0;
    // Which page of a pair is on the right follows the way the book turns.
    options.direction = session
        .book()
        .effective_page_progression(settings.writing_mode);
    let spreads = spread_layout(pages.len(), &options);

    // The spread that holds the page being read: here the second page.
    let index = spread_for_page(&spreads, 1.min(pages.len().saturating_sub(1)))
        .ok_or("the book has no page")?;
    let width = (options.page_width * 2.0 + options.gutter) as u32;
    let height = options.page_height as u32;
    let mut canvas = tiny_skia::Pixmap::new(width, height).ok_or("no pixmap")?;
    canvas.fill(tiny_skia::Color::from_rgba8(60, 60, 60, 255));
    let mut renderer = Renderer::new();
    for placement in &spreads[index].placements {
        let drawn = renderer.render(&pages[placement.page_index], &RenderOptions::new(1.0))?;
        canvas.draw_pixmap(
            placement.rect.x as i32,
            placement.rect.y as i32,
            drawn.pixmap().as_ref(),
            &tiny_skia::PixmapPaint::default(),
            tiny_skia::Transform::identity(),
            None,
        );
    }
    println!(
        "spread {} of {}: left {:?}, right {:?}",
        index + 1,
        spreads.len(),
        spreads[index].left_page.map(|p| p + 1),
        spreads[index].right_page.map(|p| p + 1),
    );
    std::fs::create_dir_all(&args.out)?;
    let path = args.out.join("two-pages.png");
    canvas.save_png(&path)?;
    println!("wrote {}", path.display());
    Ok(())
}

fn main() -> Result<()> {
    run(&Args::from_env()?)
}
