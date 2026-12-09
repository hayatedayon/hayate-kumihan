//! PNG-output CLI for checking hayate-kumihan layout.
//! Usage: hayate-kumihan-cli <epub> <out.png> [page] [--horizontal|--vertical] [--threads N]

use hayate_kumihan::{Engine, LayoutSettings, WritingMode};
use hayate_kumihan_render_tiny_skia::Renderer;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let epub_path = PathBuf::from(
        args.get(1)
            .ok_or("usage: hayate-kumihan-cli <epub> <out.png> [page] [--horizontal|--vertical]")?,
    );
    let out_path = PathBuf::from(args.get(2).ok_or("missing output path")?);
    let page: usize = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(0);
    let writing_mode = if args.iter().any(|a| a == "--horizontal") {
        Some(WritingMode::Horizontal)
    } else if args.iter().any(|a| a == "--vertical") {
        Some(WritingMode::Vertical)
    } else {
        None
    };

    let mut engine = Engine::new();
    let book = engine.open_book(&epub_path)?;
    println!(
        "title={:?} chapters={} vertical={} fixed_layout={}",
        book.title,
        book.chapters.len(),
        book.vertical,
        book.fixed_layout
    );
    println!(
        "creators={:?} language={:?} publisher={:?} cover={:?} cover_bytes={}",
        book.metadata.creators,
        book.metadata.language,
        book.metadata.publisher,
        book.cover.as_ref().map(|c| c.href.as_str()),
        book.cover_bytes().map(|b| b.len()).unwrap_or(0)
    );
    for entry in &book.toc {
        println!(
            "toc {}{:?} -> {} chapter={:?} offset={:?}",
            "  ".repeat(entry.level),
            entry.label,
            entry.href,
            entry.chapter_index,
            entry.char_offset
        );
    }
    let mut settings = LayoutSettings {
        writing_mode,
        ..LayoutSettings::default()
    };
    if let Some(pos) = args.iter().position(|a| a == "--threads") {
        if let Some(n) = args.get(pos + 1).and_then(|v| v.parse().ok()) {
            settings.max_layout_threads = n;
        }
    }
    let pages = engine.layout(&book, &settings);
    println!("pages={}", pages.len());
    for (i, p) in pages.iter().enumerate() {
        println!(
            "page {} chapter={} chars={}..{}",
            i, p.chapter_index, p.char_start, p.char_end
        );
    }
    let page_data = pages
        .get(page)
        .ok_or_else(|| format!("page {page} out of range ({} pages)", pages.len()))?;
    println!("page {} items={}", page, page_data.items.len());
    for link in &page_data.links {
        println!(
            "link ({:.0},{:.0} {:.0}x{:.0}) -> {} chapter={:?} offset={:?}",
            link.x, link.y, link.w, link.h, link.href, link.chapter_index, link.char_offset
        );
    }

    let mut renderer = Renderer::new();
    let pixmap = renderer.render(engine.font_system_mut(), page_data);
    pixmap.save_png(&out_path)?;
    println!("wrote {}", out_path.display());
    Ok(())
}
