//! 本の文字を取り出す。章の本文、ルビの読み、文書の構造、ページの行、本全体の字数。
//!
//! `cargo run -p hayate-kumihan-render-tiny-skia --example extract_text -- [本] [--font 字体]`

pub mod sample;

use hayate_kumihan::contents::book_stats;
use sample::{Args, Result};

pub fn run(args: &Args) -> Result<()> {
    let (engine, settings) = args.engine()?;
    let mut session = engine.session(args.open()?)?;
    let book = session.book();

    // 全部の章の字数。組まずに読める。
    let stats = book_stats(book)?;
    println!("{} characters", stats.total_chars);

    let chapter = book.chapter(0).ok_or("the book has no chapter")?;
    // 本文。位置と範囲の字の番号は、この文の字を数えた物。
    let text = chapter.plain_text()?;
    println!("{}", text.chars().take(60).collect::<String>());
    for ruby in chapter.ruby_readings()?.iter().take(3) {
        println!("{}（{}）", ruby.base, ruby.reading);
    }

    // 文書の構造。見出し・段落・表などを木で返す。
    let tree = chapter.accessibility_tree()?;
    for node in tree.nodes().take(8) {
        let indent = "  ".repeat(node.depth());
        let text: String = node.text().chars().take(20).collect();
        println!("{indent}{:?} {text}", node.role());
    }

    // 組んだページの行を、読む順に。
    let pages = session.layout_chapter(0, &settings)?.pages;
    let page = pages.first().ok_or("the first chapter has no page")?;
    for line in page.lines().iter().take(5) {
        println!("| {}", session.book().text_in(line.range())?);
    }
    Ok(())
}

fn main() -> Result<()> {
    run(&Args::from_env()?)
}
