//! 本を検索して、当たった所に色を重ねて描く。2 点の間を選んだ字と矩形も出す。
//!
//! `cargo run -p hayate-kumihan-render-tiny-skia --example search_and_select -- [本] [--font 字体] [--out 書き出し先]`

pub mod sample;

use hayate_kumihan::search::SearchOptions;
use hayate_kumihan::{BookRange, Color, Highlight};
use hayate_kumihan_render_tiny_skia::Renderer;
use sample::{Args, Result};

/// 引数が無いときの本にある語。
const QUERY: &str = "鳥";

pub fn run(args: &Args) -> Result<()> {
    let (engine, settings) = args.engine()?;
    let mut session = engine.session(args.open()?)?;
    let hits = session
        .search(&settings, QUERY, &SearchOptions::default())?
        .hits;
    println!("{} hits", hits.len());
    for hit in hits.iter().take(3) {
        // 当たった字は `snippet_match` で切り分ける。一覧ではここを太字にする。
        let (before, rest) = hit.snippet.split_at(hit.snippet_match.start);
        let (found, after) = rest.split_at(hit.snippet_match.len());
        println!("  {before}[{found}]{after}");
    }

    let mut pages = session.layout(&settings)?.pages;
    let mut renderer = Renderer::new();
    if let Some(hit) = hits.first() {
        let index = hit.position().page_in(&pages).ok_or("no page")?;
        let color = Color::rgba(255, 220, 0, 110);
        let highlights: Vec<_> = hits
            .iter()
            .map(|h| Highlight::new(h.range, color))
            .collect();
        pages[index].apply_highlights(&highlights);
        args.save(&mut renderer, &pages[index], "search.png")?;
    }

    // 指で 2 点をなぞったとする。画面の座標から本の中の範囲を作る。
    let page = pages.first_mut().ok_or("the book has no page")?;
    let text = page.items().iter().map(|item| item.bounds());
    let ends: Vec<_> = text.filter(|r| r.width > 0.0 && r.height > 0.0).collect();
    let (Some(from), Some(to)) = (ends.get(ends.len() / 4), ends.get(ends.len() / 2)) else {
        return Ok(());
    };
    let at = |x: f32, y: f32| page.position_at_point(x, y);
    let (Some(a), Some(b)) = (
        at(from.x + 1.0, from.y + from.height / 2.0),
        at(to.x + to.width - 1.0, to.y + to.height / 2.0),
    ) else {
        return Ok(());
    };
    let range = BookRange::new(a, b);
    println!("selected: {}", session.book().text_in(range)?);
    for rect in page.rects_for_range(range) {
        println!("  {rect:?}");
    }
    let color = Color::rgba(0, 120, 255, 70);
    let rects = page.highlight_rects(range, color);
    page.insert_behind_text(rects);
    args.save(&mut renderer, page, "selection.png")?;
    Ok(())
}

fn main() -> Result<()> {
    run(&Args::from_env()?)
}
