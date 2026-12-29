//! 目次・リンク・注をたどって、行き先のページを描く。
//!
//! `cargo run -p hayate-kumihan-render-tiny-skia --example navigate -- [本] [--font 字体] [--out 書き出し先]`

pub mod sample;

use hayate_kumihan::{notes, LinkAction};
use hayate_kumihan_render_tiny_skia::Renderer;
use sample::{Args, Result};

pub fn run(args: &Args) -> Result<()> {
    let (engine, settings) = args.engine()?;
    let mut session = engine.session(args.open()?)?;
    let pages = session.layout(&settings)?.pages;
    let mut renderer = Renderer::new();

    // 目次。行き先の章が分かる項目は、位置にしてページを引く。
    for (i, entry) in session.book().toc().iter().enumerate() {
        let Some(position) = session.book().toc_position(entry)? else {
            continue;
        };
        let page = position.position.page_in(&pages).ok_or("no page")?;
        println!("{} -> page {}", entry.label, page + 1);
        if i == 1 {
            args.save(&mut renderer, &pages[page], "toc.png")?;
        }
    }

    // ページの上のリンク。画面を触った点からは `Page::link_at_point` で引く。
    // `link_action` は、注を開く・飛ぶ・外へ出る、のどれにするかまで決めて返す。
    for link in pages.iter().flat_map(|page| page.links()) {
        match session.book().link_action(link.target())? {
            LinkAction::Note(note) => println!("show a note: {}", note.text),
            LinkAction::Jump(at) => {
                let page = at.position.page_in(&pages);
                println!("jump -> page {:?}", page.map(|p| p + 1));
            }
            LinkAction::External(href) => println!("open {href}"),
            _ => {}
        }
    }

    // 注。呼んでいる字と、注の本文。
    for reference in notes::note_references(session.book())?.references {
        if let Some(note) = reference.note {
            println!("note {} {}", reference.label, note.text);
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    run(&Args::from_env()?)
}
