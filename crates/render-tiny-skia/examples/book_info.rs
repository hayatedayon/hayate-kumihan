//! 本を組まずに、書誌と表紙を読む。本棚に並べるときの読み方。
//!
//! `cargo run -p hayate-kumihan-render-tiny-skia --example book_info -- [本] [--out 書き出し先]`

pub mod sample;

use hayate_kumihan::cover::image_thumbnail_png;
use sample::{Args, Result};

pub fn run(args: &Args) -> Result<()> {
    // ファイルは `open_info` で、本文を読まずに済む。
    let info = match &args.book {
        Some(path) => hayate_kumihan::open_info(path)?,
        None => args.open()?.info(),
    };
    println!("title: {}", info.title());
    println!("authors: {}", info.metadata().creators.join(", "));
    println!("language: {:?}", info.metadata().language);

    let Some(bytes) = info.cover().and_then(|cover| cover.bytes()) else {
        println!("no cover");
        return Ok(());
    };
    let thumbnail = image_thumbnail_png(bytes, 200, 280).ok_or("the cover does not decode")?;
    std::fs::create_dir_all(&args.out)?;
    let path = args.out.join("cover.png");
    std::fs::write(&path, thumbnail)?;
    println!("wrote {}", path.display());
    Ok(())
}

fn main() -> Result<()> {
    run(&Args::from_env()?)
}
