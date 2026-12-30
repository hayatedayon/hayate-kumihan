//! Layout benchmark: sample EPUB (with SVG text), a long
//! self-generated Aozora text, and page rendering.
//! Run: cargo run --release --example bench -- sample.epub

use hayate_kumihan::{BookSession, Engine, LayoutSettings};
use hayate_kumihan_render_tiny_skia::{RenderOptions, Renderer};
use std::time::Instant;

fn rss_mib() -> f64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmHWM:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse::<f64>().ok())
        })
        .map(|kb| kb / 1024.0)
        .unwrap_or(0.0)
}

/// The glyphs, rectangles and images of a page.
fn drawn(page: &hayate_kumihan::Page) -> usize {
    page.items()
        .map(|item| match item {
            hayate_kumihan::Item::Glyphs(run) => run.glyphs().len(),
            _ => 1,
        })
        .sum()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let sample = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "sample.epub".into());
    let settings = LayoutSettings::default();

    let t = Instant::now();
    let engine = Engine::new();
    println!(
        "engine_new={:.3}s rss={:.1}MiB",
        t.elapsed().as_secs_f64(),
        rss_mib()
    );

    let t = Instant::now();
    let book = hayate_kumihan::open(&sample)?;
    println!(
        "open_sample={:.3}s chapters={} rss={:.1}MiB",
        t.elapsed().as_secs_f64(),
        book.chapters().len(),
        rss_mib()
    );

    let mut session = engine.session(book.clone()).expect("session");
    for i in 0..3 {
        let t = Instant::now();
        let pages = session.layout(&settings).expect("layout").pages;
        println!(
            "layout_sample[{i}]={:.3}s pages={} rss={:.1}MiB",
            t.elapsed().as_secs_f64(),
            pages.len(),
            rss_mib()
        );
        if i == 0 {
            let mut renderer = Renderer::new();
            let t = Instant::now();
            let pixmap = renderer
                .render(&pages[0], &RenderOptions::new(1.0))
                .unwrap()
                .into_pixmap();
            println!(
                "render_page0={:.3}s {}x{} rss={:.1}MiB",
                t.elapsed().as_secs_f64(),
                pixmap.width(),
                pixmap.height(),
                rss_mib()
            );
        }
    }

    // Long chapter: ~60k chars of self-written repeated prose.
    let para = "　朝の光が窓から差し込み、机の上の本の背表紙を静かに照らしていた。彼は湯気の立つ茶碗を両手で包み、今日の予定を頭の中で確かめた。駅までの道は昨日の雨で少し濡れていて、足音だけがやけに大きく響いた。\n";
    let mut text = String::from("長い章の確認\n自前生成\n\n");
    while text.chars().count() < 60_000 {
        text.push_str(para);
    }
    let path = std::env::temp_dir().join("hayate-bench-long.txt");
    std::fs::write(&path, &text)?;
    let t = Instant::now();
    let long_book = hayate_kumihan::open(&path)?;
    println!(
        "open_long={:.3}s chars={} rss={:.1}MiB",
        t.elapsed().as_secs_f64(),
        text.chars().count(),
        rss_mib()
    );
    let mut session = engine.session(long_book).expect("session");
    for i in 0..3 {
        let t = Instant::now();
        let pages = session.layout(&settings).expect("layout").pages;
        println!(
            "layout_long[{i}]={:.3}s pages={} rss={:.1}MiB",
            t.elapsed().as_secs_f64(),
            pages.len(),
            rss_mib()
        );
        println!("items={}", pages.iter().map(drawn).sum::<usize>());
    }

    // Many chapters: parallel whole-book layout vs serial.
    // 30 chapters of ~4k chars each (self-written prose).
    let mut many = String::from("多章の確認\n自前生成\n\n");
    for i in 1..=30 {
        many.push_str(&format!(
            "第{i}章　港\u{3000}［＃「第{i}章　港」は大見出し］\n"
        ));
        let mut chars = 0;
        while chars < 4_000 {
            many.push_str(para);
            chars += para.chars().count();
        }
    }
    let many_path = std::env::temp_dir().join("hayate-bench-many.txt");
    std::fs::write(&many_path, &many)?;
    let many_book = hayate_kumihan::open(&many_path)?;
    println!(
        "open_many={} chapters chars={}",
        many_book.chapters().len(),
        many.chars().count()
    );
    let mut by_threads: std::collections::HashMap<usize, Engine> = std::collections::HashMap::new();
    let mut many_sessions: std::collections::HashMap<usize, BookSession> =
        std::collections::HashMap::new();
    for threads in [1usize, 4, 4] {
        let engine = by_threads
            .entry(threads)
            .or_insert_with(|| Engine::builder().max_layout_threads(threads).build());
        let session = many_sessions
            .entry(threads)
            .or_insert_with(|| engine.session(many_book.clone()).expect("session"));
        let t = Instant::now();
        let pages = session.layout(&settings).expect("layout").pages;
        println!(
            "layout_many[threads={threads}]={:.3}s pages={} rss={:.1}MiB",
            t.elapsed().as_secs_f64(),
            pages.len(),
            rss_mib()
        );
    }
    // Sample book serial vs parallel.
    let mut sample_sessions: std::collections::HashMap<usize, BookSession> =
        std::collections::HashMap::new();
    for threads in [1usize, 4, 4] {
        let engine = by_threads
            .entry(threads)
            .or_insert_with(|| Engine::builder().max_layout_threads(threads).build());
        let session = sample_sessions
            .entry(threads)
            .or_insert_with(|| engine.session(book.clone()).expect("session"));
        let t = Instant::now();
        let pages = session.layout(&settings).expect("layout").pages;
        println!(
            "layout_sample[threads={threads}]={:.3}s pages={} rss={:.1}MiB",
            t.elapsed().as_secs_f64(),
            pages.len(),
            rss_mib()
        );
    }
    Ok(())
}
