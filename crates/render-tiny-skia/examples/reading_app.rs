//! 読書アプリの芯。最初の章だけを組んで 1 ページ目を出し、残りの章のページを数える。
//! ページを送り、位置を EPUB CFI で控えて、字を大きくした後に同じ所を開く。
//!
//! `cargo run -p hayate-kumihan-render-tiny-skia --example reading_app -- [本] [--font 字体] [--out 書き出し先]`

pub mod sample;

use hayate_kumihan::{BookPosition, BookSession, LayoutSettings, Page};
use hayate_kumihan_render_tiny_skia::Renderer;
use sample::{Args, Result};

/// 章ごとに組んで持つ。組むのは読む章だけ。
fn chapter_pages(
    session: &mut BookSession,
    settings: &LayoutSettings,
    chapter: usize,
) -> Result<Vec<Page>> {
    Ok(session.layout_chapter(chapter, settings)?.pages)
}

pub fn run(args: &Args) -> Result<()> {
    let (engine, settings) = args.engine()?;
    let mut session = engine.session(args.open()?)?;
    let chapters = session.book().chapters().len();
    let mut renderer = Renderer::new();

    // 最初のページは、1 章目を組めば出せる。
    let first = chapter_pages(&mut session, &settings, 0)?;
    let page = first.first().ok_or("the first chapter has no page")?;
    args.save(&mut renderer, page, "first.png")?;

    // 残りの章を数える。実際のアプリでは裏のスレッドで行う。
    let mut total = first.len();
    for chapter in 1..chapters {
        total += chapter_pages(&mut session, &settings, chapter)?.len();
    }
    println!("{total} pages");

    // ページ送り。章の終わりを越えたら次の章を組む。
    let (mut chapter, mut index, mut pages) = (0, 0, first);
    for _ in 0..2 {
        if index + 1 < pages.len() {
            index += 1;
        } else if chapter + 1 < chapters {
            chapter += 1;
            pages = chapter_pages(&mut session, &settings, chapter)?;
            index = 0;
        }
    }
    args.save(&mut renderer, &pages[index], "turned.png")?;

    // 位置を控える。文字列なので、そのまま保存できる。
    let position = BookPosition::at_page(&pages, index).ok_or("no page")?;
    let saved = session
        .book()
        .cfi_for_position(position)?
        .ok_or("the position has no CFI")?;
    println!("saved {saved}");

    // 字を大きくして、控えた所を開き直す。
    let size = settings.font_size * 1.5;
    let larger = settings.with_font_size(size);
    let position = session.book().resolve_cfi(&saved)?;
    let pages = chapter_pages(&mut session, &larger, position.chapter_index)?;
    let index = position.page_in(&pages).ok_or("no page")?;
    // 画面の下に出すページ番号。渡したページの並びの中での数。
    if let Some(progress) = position.page_progress_in(&pages) {
        println!(
            "page {} of {} in this chapter",
            progress.chapter_page_index + 1,
            progress.chapter_total_pages
        );
    }
    args.save(&mut renderer, &pages[index], "larger.png")?;
    Ok(())
}

fn main() -> Result<()> {
    run(&Args::from_env()?)
}
