//! PNG-output CLI for checking hayate-kumihan layout.
//! Usage: `hayate-kumihan-cli <epub> <out.png> [page] [--horizontal|--vertical] [--threads N] [--scale S]`
//! With `--fixed`, `page` selects a fixed-layout spread
//! (cover alone, then pairs) rendered from the display list
//! `BookSession::fixed_layout_spread_page_typeset` builds for that one spread, at
//! twice the page width.
//!
//! The layout is in CSS pixels: the page, the font size and the margin are the
//! library's defaults (or the sizes of `--preset`), whatever `--scale` is.
//! `--scale S` (default 1) is the number of device pixels for one CSS pixel
//! that the PNG is drawn at, so `--scale 2` writes a PNG twice as wide and as
//! high as the default, with the same page breaks.

use hayate_kumihan::{
    Color, Engine, FixedSpreadOptions, Highlight, LayoutSettings, SearchOptions, Size,
    UnreadChapter, WritingMode,
};
use hayate_kumihan_render_tiny_skia::{RenderOptions, Renderer};
use std::path::PathBuf;

fn report_unread(unread: &[UnreadChapter]) {
    for chapter in unread {
        eprintln!(
            "chapter {} was not searched: {}",
            chapter.chapter_index, chapter.error
        );
    }
}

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
    let engine = Engine::builder()
        .max_layout_threads(threads.unwrap_or(0))
        .build();
    let book = hayate_kumihan::open(&epub_path)?;
    println!(
        "title={:?} chapters={} vertical={} fixed_layout={}",
        book.title(),
        book.chapters().len(),
        book.writing_mode() == WritingMode::Vertical,
        book.is_fixed_layout()
    );
    println!(
        "creators={:?} language={:?} publisher={:?} cover={:?} cover_bytes={}",
        book.metadata().creators,
        book.metadata().language,
        book.metadata().publisher,
        book.cover().map(|c| c.href()),
        book.cover_bytes().map(|b| b.len()).unwrap_or(0)
    );
    for entry in book.toc() {
        println!(
            "toc {}{:?} -> {} chapter={:?} offset={:?}",
            "  ".repeat(entry.level),
            entry.label,
            entry.href,
            entry.chapter_index,
            book.toc_position(entry)?.map(|at| at.position.char_offset)
        );
    }
    let scale: f32 = match args.iter().position(|a| a == "--scale") {
        Some(pos) => args
            .get(pos + 1)
            .and_then(|v| v.parse().ok())
            .ok_or("--scale needs a number, such as 1.5")?,
        None => 1.0,
    };
    let mut settings = LayoutSettings::default();
    settings.writing_mode = writing_mode;
    let mut highlights: Vec<Highlight> = Vec::new();
    if let Some(pos) = args.iter().position(|a| a == "--highlight") {
        if let Some(query) = args.get(pos + 1) {
            let found = match book.search(query, &SearchOptions::default()) {
                Ok(found) => found,
                Err(error) => {
                    eprintln!("search failed: {error}");
                    Default::default()
                }
            };
            report_unread(&found.unread);
            let hits = found.hits;
            let color = Color::rgba(255, 235, 120, 255);
            highlights = hits
                .iter()
                .map(|h| Highlight::new(h.range, color))
                .collect();
            println!("highlights={}", highlights.len());
        }
    }
    if args.iter().any(|a| a == "--dark") {
        apply_theme("dark", &mut settings);
    }
    if let Some(pos) = args.iter().position(|a| a == "--theme") {
        if let Some(name) = args.get(pos + 1) {
            if !apply_theme(name, &mut settings) {
                eprintln!("unknown theme {name:?} (white/sepia/dark/black)");
            }
        }
    }
    if let Some(pos) = args.iter().position(|a| a == "--preset") {
        if let Some(name) = args.get(pos + 1) {
            if !apply_typography(name, &mut settings) {
                eprintln!("unknown preset {name:?} (small/standard/large/extra-large)");
            }
        }
    }
    // `--fixed` は、選んだ見開き 1 つだけを作る（全部を作ると、画像を全部持ち続ける）。
    // そのとき `pages` は選んだ見開き 1 つだけで、番号は `first_index` から数える。
    let (mut pages, first_index) = if args.iter().any(|a| a == "--fixed") {
        let (width, height) = (settings.page_width * 2.0, settings.page_height);
        let spreads =
            book.fixed_layout_spreads(Size::new(width, height), &FixedSpreadOptions::default());
        println!("fixed_spreads={}", spreads.len());
        let spread = spreads
            .get(page)
            .ok_or_else(|| format!("page {page} out of range ({} spreads)", spreads.len()))?;
        // 字のページも組むので、`settings` の字体で session から作る。
        let sheet = engine
            .session(book.clone())
            .and_then(|mut session| {
                session.fixed_layout_spread_page_typeset(
                    spread,
                    Size::new(width, height),
                    &settings,
                )
            })
            .unwrap_or_else(|e| {
                eprintln!("layout failed: {e}");
                std::process::exit(1);
            });
        for warning in &sheet.warnings {
            eprintln!("{}", warning.message);
        }
        (vec![sheet.page], page)
    } else {
        let laid = engine
            .session(book.clone())
            .and_then(|mut session| session.layout(&settings))
            .unwrap_or_else(|e| {
                eprintln!("layout failed: {e}");
                std::process::exit(1);
            });
        (laid.pages, 0)
    };
    for page in &mut pages {
        page.apply_highlights(&highlights);
    }
    println!("pages={}", pages.len());
    for (i, p) in pages.iter().enumerate() {
        println!(
            "page {} chapter={} chars={}..{}",
            first_index + i,
            p.range().chapter_index(),
            p.range().range().start(),
            p.range().range().end()
        );
    }
    if let Some(pos) = args.iter().position(|a| a == "--search") {
        if let Some(query) = args.get(pos + 1) {
            let mut options = SearchOptions::default();
            options.case_sensitive = !args.iter().any(|a| a == "--search-ignore-case");
            options.normalize_width = args.iter().any(|a| a == "--search-normalize-width");
            options.regex = args.iter().any(|a| a == "--search-regex");
            match book.search(query, &options) {
                Ok(found) => {
                    report_unread(&found.unread);
                    for hit in found.hits {
                        println!(
                            "hit chapter={} offset={} len={} {:?}",
                            hit.position().chapter_index,
                            hit.position().char_offset,
                            hit.range.len(),
                            hit.snippet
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
    let items: usize = page_data
        .items()
        .map(|item| match item {
            hayate_kumihan::Item::Glyphs(run) => run.glyphs().len(),
            _ => 1,
        })
        .sum();
    println!("page {page} items={items}");
    for link in page_data.links() {
        let rect = link.rect();
        let (chapter, offset) = match link.target() {
            hayate_kumihan::display::LinkTarget::Internal { chapter_index, .. } => (
                Some(*chapter_index),
                book.link_position(link.target())?
                    .map(|at| at.position.char_offset),
            ),
            _ => (None, None),
        };
        println!(
            "link ({:.0},{:.0} {:.0}x{:.0}) -> {} chapter={:?} offset={:?}",
            rect.x,
            rect.y,
            rect.width,
            rect.height,
            link.target().href(),
            chapter,
            offset
        );
    }

    let mut renderer = Renderer::new();
    let pixmap = renderer
        .render(page_data, &RenderOptions::new(scale))?
        .into_pixmap();
    pixmap.save_png(&out_path)?;
    println!("wrote {}", out_path.display());
    Ok(())
}

/// Colour sets for `--theme` and `--dark`: name, text colour and page background (RGB).
const THEMES: [(&str, [u8; 3], [u8; 3]); 4] = [
    ("white", [26, 26, 26], [255, 255, 255]),
    ("sepia", [62, 47, 35], [244, 236, 216]),
    ("dark", [232, 232, 232], [26, 26, 30]),
    ("black", [204, 204, 204], [0, 0, 0]),
];

/// Size sets for `--preset`: name, font size in CSS pixels, line pitch as a
/// multiple of the font size, and margin in CSS pixels. `standard` is the
/// library's default, which leaves the margin to the book's `@page`.
const TYPOGRAPHY: [(&str, f32, f32, Option<f32>); 4] = [
    ("small", 17.0, 1.8, Some(36.0)),
    ("standard", 21.0, 1.9, None),
    ("large", 26.0, 1.9, Some(48.0)),
    ("extra-large", 32.0, 2.0, Some(54.0)),
];

/// Apply the theme called `name` (case-insensitive), overriding the book's own
/// colours. Returns `false` when there is no such theme.
fn apply_theme(name: &str, settings: &mut LayoutSettings) -> bool {
    let name = name.to_ascii_lowercase();
    let Some((_, text, background)) = THEMES.iter().find(|(n, _, _)| *n == name) else {
        return false;
    };
    let rgba = |c: &[u8; 3]| Color::rgba(c[0], c[1], c[2], 255).to_array().into();
    settings.text_color = Some(rgba(text));
    settings.background_color = Some(rgba(background));
    settings.override_css_color = true;
    true
}

/// Apply the size set called `name` (case-insensitive). The lengths are CSS
/// pixels and do not depend on the page width or on `--scale`. Returns `false`
/// when there is no such set.
fn apply_typography(name: &str, settings: &mut LayoutSettings) -> bool {
    let name = name.to_ascii_lowercase();
    let Some(&(_, font_size, line_pitch_ratio, margin)) =
        TYPOGRAPHY.iter().find(|(n, _, _, _)| *n == name)
    else {
        return false;
    };
    settings.font_size = font_size;
    settings.line_pitch = Some(font_size * line_pitch_ratio);
    settings.margin = margin;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_names_and_colours_are_the_documented_ones() {
        let applied = |name: &str| {
            let mut settings = LayoutSettings::default();
            assert!(apply_theme(name, &mut settings), "{name}");
            assert!(settings.override_css_color);
            (settings.text_color, settings.background_color)
        };
        let color = |r, g, b| Some(Color::rgba(r, g, b, 255).to_array().into());
        assert_eq!(applied("white"), (color(26, 26, 26), color(255, 255, 255)));
        assert_eq!(applied("Sepia"), (color(62, 47, 35), color(244, 236, 216)));
        assert_eq!(applied("DARK"), (color(232, 232, 232), color(26, 26, 30)));
        assert_eq!(applied("black"), (color(204, 204, 204), color(0, 0, 0)));
        let mut untouched = LayoutSettings::default();
        assert!(!apply_theme("blue", &mut untouched));
        assert!(!untouched.override_css_color);
    }

    #[test]
    fn size_names_and_values_are_css_pixels() {
        let mut settings = LayoutSettings::default();
        assert!(apply_typography("Extra-Large", &mut settings));
        assert_eq!(settings.font_size, 32.0);
        assert_eq!(settings.line_pitch, Some(64.0));
        assert_eq!(settings.margin, Some(54.0));
        assert!(apply_typography("small", &mut settings));
        assert_eq!(settings.font_size, 17.0);
        assert_eq!(settings.line_pitch, Some(17.0 * 1.8));
        assert_eq!(settings.margin, Some(36.0));
        // The page width does not change them.
        settings.page_width = 100.0;
        assert!(apply_typography("large", &mut settings));
        assert_eq!(settings.font_size, 26.0);
        assert_eq!(settings.margin, Some(48.0));
        // `standard` is the library's default.
        let mut standard = LayoutSettings::default();
        assert!(apply_typography("standard", &mut standard));
        assert_eq!(standard.font_size, LayoutSettings::default().font_size);
        assert_eq!(standard.margin, LayoutSettings::default().margin);
        let before = settings.font_size;
        assert!(!apply_typography("huge", &mut settings));
        assert_eq!(settings.font_size, before);
    }
}
