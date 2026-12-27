//! 読み上げ用の文を順に取り出し、読んでいる文に色を重ねて描く。
//!
//! `cargo run -p hayate-kumihan-render-tiny-skia --example read_aloud -- [本] [--font 字体] [--out 書き出し先]`

pub mod sample;

use hayate_kumihan::speech::SpeechOptions;
use hayate_kumihan::{Color, Highlight};
use hayate_kumihan_render_tiny_skia::Renderer;
use sample::{Args, Result};

pub fn run(args: &Args) -> Result<()> {
    let (engine, settings) = args.engine()?;
    let mut session = engine.session(args.open()?)?;
    let sentences = session
        .speech_segments(0, &settings, &SpeechOptions::default())?
        .segments;
    let pages = session.layout_chapter(0, &settings)?.pages;
    let mut renderer = Renderer::new();

    for (i, sentence) in sentences.iter().take(3).enumerate() {
        // `spoken` はルビの読みで置き換えた、音声合成に渡す文。
        println!("{}", sentence.spoken);
        let index = sentence.range.start().page_in(&pages).ok_or("no page")?;
        let rects = pages[index].rects_for_range(sentence.range);
        println!("  on page {}: {} rects", index + 1, rects.len());
        let mut page = pages[index].clone();
        let color = Color::rgba(255, 220, 0, 110);
        page.apply_highlights(&[Highlight::new(sentence.range, color)]);
        args.save(&mut renderer, &page, &format!("aloud-{}.png", i + 1))?;
    }
    Ok(())
}

fn main() -> Result<()> {
    run(&Args::from_env()?)
}
