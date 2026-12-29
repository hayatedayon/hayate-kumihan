//! 読み上げ用の文を順に取り出し、読んでいる文に色を重ねて描く。SSML と、本が持つ録音の
//! 指定（メディアオーバーレイ）も読む。
//!
//! `cargo run -p hayate-kumihan-render-tiny-skia --example read_aloud -- [本] [--font 字体] [--out 書き出し先]`

pub mod sample;

use hayate_kumihan::speech::{SpeechOptions, SsmlOptions};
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
        // `language` は文の言語。声を選ぶのに使う。
        println!("{:?} {}", sentence.language, sentence.spoken);
        let index = sentence.range.start().page_in(&pages).ok_or("no page")?;
        let rects = pages[index].rects_for_range(sentence.range);
        println!("  on page {}: {} rects", index + 1, rects.len());
        // 画面の下に隠れないように、読んでいる行の位置へ送るときに使う。
        if let Some(line) = pages[index].line_of(sentence.range.start()) {
            println!("  line at {:?}", line.rect());
        }
        let mut page = pages[index].clone();
        let color = Color::rgba(255, 220, 0, 110);
        page.apply_highlights(&[Highlight::new(sentence.range, color)]);
        args.save(&mut renderer, &page, &format!("aloud-{}.png", i + 1))?;
    }

    // SSML を読める音声合成には、章を 1 つの文書で渡せる。`marks` は本の中の範囲に戻すための印。
    let ssml = session.chapter_ssml(0, &settings, &SsmlOptions::default())?;
    println!(
        "{} bytes of SSML, {} marks",
        ssml.text.len(),
        ssml.marks.len()
    );

    // 本に録音があれば、時刻から本の中の位置を引ける。音声の再生は呼ぶ側で行う。
    for chapter in session.book().chapters() {
        if let Some(at) = chapter.overlay_position_at(1000)? {
            println!(
                "chapter {}: at 1s of {} is {:?}",
                chapter.index() + 1,
                at.audio_href,
                at.position
            );
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    run(&Args::from_env()?)
}
