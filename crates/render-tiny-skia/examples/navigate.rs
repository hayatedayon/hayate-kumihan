//! 目次・リンク・注をたどって、行き先のページを描く。
//!
//! `cargo run -p hayate-kumihan-render-tiny-skia --example navigate -- [本] [--font 字体] [--out 書き出し先]`

pub mod sample;

use hayate_kumihan::display::LinkTarget;
use hayate_kumihan::{notes, BookPosition, CharOffset};
use hayate_kumihan_render_tiny_skia::Renderer;
use sample::{Args, Result};

pub fn run(args: &Args) -> Result<()> {
    let (engine, settings) = args.engine()?;
    let mut session = engine.session(args.open()?)?;
    let pages = session.layout(&settings)?.pages;
    let mut renderer = Renderer::new();

    // 目次。行き先の章が分かる項目は、位置にしてページを引く。
    for (i, entry) in session.book().toc().iter().enumerate() {
        let Some(chapter) = entry.chapter_index else {
            continue;
        };
        let offset = entry.char_offset.unwrap_or(CharOffset::new(0));
        let position = BookPosition::new(chapter, offset);
        let page = position.page_in(&pages).ok_or("no page")?;
        println!("{} -> page {}", entry.label, page + 1);
        if i == 1 {
            args.save(&mut renderer, &pages[page], "toc.png")?;
        }
    }

    // ページの上のリンク。画面を触った点からは `Page::link_at_point` で引く。
    for link in pages.iter().flat_map(|page| page.links()) {
        match link.target() {
            LinkTarget::Internal {
                href,
                chapter_index,
                char_offset,
            } => {
                let offset = char_offset.unwrap_or(CharOffset::new(0));
                let page = BookPosition::new(*chapter_index, offset).page_in(&pages);
                println!("link {href} -> page {:?}", page.map(|p| p + 1));
            }
            LinkTarget::External { href } => println!("link {href}"),
            _ => {}
        }
    }

    // 注。呼んでいる字と、注の本文。
    for reference in notes::note_references(session.book())? {
        if let Some(note) = reference.note {
            println!("note {} {}", reference.label, note.text);
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    run(&Args::from_env()?)
}
