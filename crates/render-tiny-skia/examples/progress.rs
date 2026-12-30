//! Reading progress: jump with a slider, and show how far along the reader is.
//!
//! `cargo run -p hayate-kumihan-render-tiny-skia --example progress -- [book] [--font file] [--out folder]`

pub mod sample;

use hayate_kumihan::NonLinear;
use hayate_kumihan_render_tiny_skia::Renderer;
use sample::{Args, Result};

/// Characters a reader gets through in a minute, for the time left.
const CHARS_PER_MINUTE: usize = 500;

pub fn run(args: &Args) -> Result<()> {
    let (engine, settings) = args.engine()?;
    let mut session = engine.session(args.open()?)?;
    let mut renderer = Renderer::new();

    // A slider gives a number from 0 to 1. It maps to a place in the book
    // without laying out anything, by counting characters.
    for (name, fraction) in [("start", 0.0), ("middle", 0.5)] {
        let position = session
            .book()
            .position_at_fraction(fraction, NonLinear::default())?
            .position;
        // Only the chapter that holds the place has to be laid out.
        let pages = session
            .layout_chapter(position.chapter_index, &settings)?
            .pages;
        let index = position.page_in(&pages).ok_or("no page")?;

        let progress = session
            .book()
            .reading_progress(position, NonLinear::default())?;
        println!(
            "{:.0}% of the book, {:.0}% of chapter {}, about {} min left",
            progress.book_fraction * 100.0,
            progress.chapter_fraction * 100.0,
            position.chapter_index + 1,
            progress.remaining_chars.div_ceil(CHARS_PER_MINUTE),
        );
        args.save(&mut renderer, &pages[index], &format!("slider-{name}.png"))?;
    }
    Ok(())
}

fn main() -> Result<()> {
    run(&Args::from_env()?)
}
