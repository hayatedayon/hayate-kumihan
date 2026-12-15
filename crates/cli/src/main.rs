//! PNG-output CLI for checking hayate-kumihan layout.
//! Usage: `hayate-kumihan-cli <epub> <out.png> [page] [--horizontal|--vertical] [--threads N]`
//! With `--fixed`, `page` selects a fixed-layout spread
//! (cover alone, then pairs) rendered from the display list
//! `fixed_layout_spread_page` builds for that one spread, at twice the page width.

use hayate_kumihan::catalog::{fixed_layout_spread_page, fixed_layout_spreads};
use hayate_kumihan::reading::{ThemePreset, TypographyPreset};
use hayate_kumihan::search::search_book;
use hayate_kumihan::{Color, Engine, Highlight, LayoutSettings, SearchOptions, WritingMode};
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

    let threads: Option<usize> = args
        .iter()
        .position(|a| a == "--threads")
        .and_then(|pos| args.get(pos + 1))
        .and_then(|v| v.parse().ok());
    let mut engine = Engine::builder()
        .max_layout_threads(threads.unwrap_or(0))
        .build();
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
    let mut settings = LayoutSettings::default();
    settings.writing_mode = writing_mode;
    let mut highlights: Vec<Highlight> = Vec::new();
    if let Some(pos) = args.iter().position(|a| a == "--highlight") {
        if let Some(query) = args.get(pos + 1) {
            highlights = search_book(&book, query, &SearchOptions::default())
                .unwrap_or_default()
                .iter()
                .map(|h| {
                    Highlight::new(
                        h.chapter_index,
                        h.char_offset,
                        h.char_offset + h.char_len,
                        Color::rgba(255, 235, 120, 255),
                    )
                })
                .collect();
            println!("highlights={}", highlights.len());
        }
    }
    if args.iter().any(|a| a == "--dark") {
        ThemePreset::Dark.theme().apply(&mut settings);
    }
    if let Some(pos) = args.iter().position(|a| a == "--theme") {
        if let Some(name) = args.get(pos + 1) {
            match ThemePreset::from_name(name) {
                Some(preset) => preset.theme().apply(&mut settings),
                None => eprintln!("unknown theme {name:?} (white/sepia/dark/black)"),
            }
        }
    }
    if let Some(pos) = args.iter().position(|a| a == "--preset") {
        if let Some(name) = args.get(pos + 1) {
            match TypographyPreset::from_name(name) {
                Some(preset) => preset.typography().apply(&mut settings),
                None => eprintln!("unknown preset {name:?} (small/standard/large/extra-large)"),
            }
        }
    }
    // `--fixed` は、選んだ見開き 1 つだけを作る（全部を作ると、画像を全部持ち続ける）。
    // そのとき `pages` は選んだ見開き 1 つだけで、番号は `first_index` から数える。
    let (mut pages, first_index) = if args.iter().any(|a| a == "--fixed") {
        let (width, height) = (settings.page_width * 2.0, settings.page_height);
        let spreads = fixed_layout_spreads(&book, width, height, true);
        println!("fixed_spreads={}", spreads.len());
        let spread = spreads
            .get(page)
            .ok_or_else(|| format!("page {page} out of range ({} spreads)", spreads.len()))?;
        (
            vec![fixed_layout_spread_page(&book, spread, width, height)],
            page,
        )
    } else {
        let pages = engine.layout(&book, &settings).unwrap_or_else(|e| {
            eprintln!("layout failed: {e}");
            std::process::exit(1);
        });
        (pages, 0)
    };
    for page in &mut pages {
        page.apply_highlights(&highlights);
    }
    println!("pages={}", pages.len());
    for (i, p) in pages.iter().enumerate() {
        println!(
            "page {} chapter={} chars={}..{}",
            first_index + i,
            p.chapter_index,
            p.char_start,
            p.char_end
        );
    }
    if let Some(pos) = args.iter().position(|a| a == "--search") {
        if let Some(query) = args.get(pos + 1) {
            let mut options = SearchOptions::default();
            options.case_sensitive = !args.iter().any(|a| a == "--search-ignore-case");
            options.normalize_width = args.iter().any(|a| a == "--search-normalize-width");
            options.regex = args.iter().any(|a| a == "--search-regex");
            match search_book(&book, query, &options) {
                Ok(hits) => {
                    for hit in hits {
                        println!(
                            "hit chapter={} offset={} len={} {:?}",
                            hit.chapter_index, hit.char_offset, hit.char_len, hit.snippet
                        );
                    }
                }
                Err(e) => eprintln!("search error: {e}"),
            }
        }
    }
    let page_data = pages
        .get(page - first_index)
        .ok_or_else(|| format!("page {page} out of range ({} pages)", pages.len()))?;
    println!("page {} items={}", page, page_data.items.len());
    for link in &page_data.links {
        println!(
            "link ({:.0},{:.0} {:.0}x{:.0}) -> {} chapter={:?} offset={:?}",
            link.x, link.y, link.w, link.h, link.href, link.chapter_index, link.char_offset
        );
    }

    let mut renderer = Renderer::new();
    let pixmap = renderer.render(page_data, engine.fonts())?;
    pixmap.save_png(&out_path)?;
    println!("wrote {}", out_path.display());
    Ok(())
}
