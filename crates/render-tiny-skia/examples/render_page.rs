//! 本を開いて、1 ページ目を横組みと縦組みの PNG にする。
//!
//! `cargo run -p hayate-kumihan-render-tiny-skia --example render_page -- [本] [--font 字体] [--out 書き出し先]`

pub mod sample;

use hayate_kumihan::WritingMode;
use hayate_kumihan_render_tiny_skia::Renderer;
use sample::{Args, Result};

pub fn run(args: &Args) -> Result<()> {
    let (engine, settings) = args.engine()?;
    let mut session = engine.session(args.open()?)?;
    let mut renderer = Renderer::new();
    for (mode, name) in [
        (WritingMode::Horizontal, "horizontal.png"),
        (WritingMode::Vertical, "vertical.png"),
    ] {
        let settings = settings.clone().with_writing_mode(mode);
        let layout = session.layout(&settings)?;
        let page = layout.pages.first().ok_or("the book has no page")?;
        args.save(&mut renderer, page, name)?;
    }
    Ok(())
}

fn main() -> Result<()> {
    run(&Args::from_env()?)
}
