//! 画面を触った点から、語と文を選ぶ。選んだ範囲に色を重ね、キャレットと EPUB CFI を出す。
//!
//! `cargo run -p hayate-kumihan-render-tiny-skia --example selection -- [本] [--font 字体] [--out 書き出し先]`

pub mod sample;

use hayate_kumihan::{Color, RectPlacement};
use hayate_kumihan_render_tiny_skia::Renderer;
use sample::{Args, Result};

pub fn run(args: &Args) -> Result<()> {
    let (engine, settings) = args.engine()?;
    let mut session = engine.session(args.open()?)?;
    let mut pages = session.layout_chapter(0, &settings)?.pages;
    let page = pages.first_mut().ok_or("the first chapter has no page")?;

    // 触った点の代わりに、ページの中ほどの行の中ほどを使う。
    let line = page.lines().get(page.lines().len() / 2);
    let at = line.ok_or("the page has no line")?.text_rect();
    let (x, y) = (at.x + at.width / 2.0, at.y + at.height / 2.0);
    let line = page.line_at_point((x, y)).ok_or("no line here")?;
    println!("line: {}", session.book().text_in(line.range())?);
    let position = page.position_at_point((x, y)).ok_or("no character here")?;

    // 長押しは語、もう 1 度の長押しは文を選ぶ。
    let word = session.book().word_range_at(position)?.ok_or("no word")?;
    println!("word: {}", session.book().text_in(word)?);
    let sentence = session
        .book()
        .sentence_range_at(position)?
        .ok_or("no sentence")?;
    println!("sentence: {}", session.book().text_in(sentence)?);

    let color = Color::rgba(0, 120, 255, 70);
    let mut rects = page.highlight_rects(sentence, color);
    // キャレットは、行の向きに直交する細い矩形。
    if let Some(caret) = page.caret_rect(position) {
        rects.push(RectPlacement::new(caret, Color::rgba(0, 90, 200, 255)));
    }
    page.insert_behind_text(rects);

    // 選んだ範囲は文字列で控えて、後で同じ所に戻せる。
    if let Some(cfi) = session.book().cfi_for_range(sentence.into())? {
        let again = session.book().resolve_cfi_range(&cfi)?;
        println!("{cfi}");
        println!("again: {}", session.book().text_in(again)?);
    }
    args.save(&mut Renderer::new(), page, "selected.png")?;
    Ok(())
}

fn main() -> Result<()> {
    run(&Args::from_env()?)
}
