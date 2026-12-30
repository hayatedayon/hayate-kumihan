//! フォルダの本を、本文を組まずにまとめて調べる。本棚を作るときの読み方。
//!
//! `cargo run -p hayate-kumihan-render-tiny-skia --example library_scan -- [フォルダ] [--out 書き出し先]`
//!
//! `--features serde` を付けると、調べた書誌を書き出し先の `books.json` にも書き、読み戻して題を
//! 表示する。

pub mod sample;

use std::path::{Path, PathBuf};

#[cfg(feature = "serde")]
use hayate_kumihan::BOOK_INFO_FORMAT;
use hayate_kumihan::{BookInfo, CancelToken, OpenOptions, Protection, Size};
use sample::{Args, Result};

/// 1 冊ずつ別のスレッドで読む数。
const AT_ONCE: usize = 4;

fn scan(options: &OpenOptions, path: &Path) -> hayate_kumihan::Result<(BookInfo, Option<Vec<u8>>)> {
    let info = options.open_info(path)?;
    let thumbnail = info.cover_thumbnail_png(Size::new(200, 280))?;
    Ok((info, thumbnail))
}

pub fn run(args: &Args) -> Result<()> {
    let folder = match &args.book {
        Some(folder) => folder.clone(),
        None => sample_library(&args.out)?,
    };
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&folder)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<std::io::Result<_>>()?;
    paths.retain(|path| path.is_file());
    paths.sort();

    // 別のスレッドから `cancel()` を呼ぶと、読んでいる途中の本もやめる。
    let cancel = CancelToken::new();
    let options = OpenOptions::default()
        .with_max_cover_bytes(8 * 1024 * 1024)
        .with_cancel_token(cancel.clone());
    std::fs::create_dir_all(&args.out)?;
    // 本棚に保存する形。表紙のバイト列は入らない。
    #[cfg(feature = "serde")]
    let mut shelf = Vec::new();
    for group in paths.chunks(AT_ONCE) {
        let found = std::thread::scope(|scope| {
            let handles: Vec<_> = group
                .iter()
                .map(|path| scope.spawn(|| scan(&options, path)))
                .collect();
            handles.into_iter().map(|h| h.join()).collect::<Vec<_>>()
        });
        for (path, found) in group.iter().zip(found) {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            // 開けない本があっても、残りは続ける。
            let (info, thumbnail) = match found.map_err(|_| "a scan thread panicked")? {
                Ok(found) => found,
                Err(error) => {
                    println!("{name}: skipped ({error})");
                    continue;
                }
            };
            let lock = match info.protection() {
                Protection::Unprotected => "",
                Protection::Drm => " [DRM]",
                Protection::PasswordRequired => " [password]",
                _ => " [protected]",
            };
            println!(
                "{name}: {} / {}{lock}",
                info.title(),
                info.metadata().creators.join(", ")
            );
            if let Some(thumbnail) = thumbnail {
                let file = args.out.join(format!("{name}.cover.png"));
                std::fs::write(file, thumbnail)?;
            }
            #[cfg(feature = "serde")]
            shelf.push(serde_json::json!({ "file": name, "info": info }));
        }
    }
    #[cfg(feature = "serde")]
    save_and_load(&args.out.join("books.json"), shelf, &folder, &options)?;
    Ok(())
}

/// 書誌を番号と一緒に保存し、読み戻す。次に起動した時は、本を開かずに本棚を並べられる。
#[cfg(feature = "serde")]
fn save_and_load(
    file: &Path,
    books: Vec<serde_json::Value>,
    folder: &Path,
    options: &OpenOptions,
) -> Result<()> {
    let shelf = serde_json::json!({ "format": BOOK_INFO_FORMAT, "books": books });
    std::fs::write(file, serde_json::to_string_pretty(&shelf)?)?;

    let shelf: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(file)?)?;
    // 番号が違えば、保存した書誌の欄の意味が違う。
    let same_format = shelf["format"] == BOOK_INFO_FORMAT;
    for book in shelf["books"].as_array().into_iter().flatten() {
        let name = book["file"].as_str().unwrap_or_default();
        let saved = serde_json::from_value::<BookInfo>(book["info"].clone());
        let info = match saved {
            Ok(info) if same_format => info,
            // 読めない記録は、本のファイルから読み直す。
            _ => options.open_info(folder.join(name))?,
        };
        println!("saved: {}", info.title());
    }
    Ok(())
}

/// 引数が無いときに調べるフォルダ。開ける本と、壊れた本を 1 つずつ置く。
fn sample_library(out: &Path) -> Result<PathBuf> {
    let folder = out.join("library");
    std::fs::create_dir_all(&folder)?;
    std::fs::write(folder.join("sample.epub"), sample::epub()?)?;
    std::fs::write(folder.join("broken.epub"), b"not a book")?;
    Ok(folder)
}

fn main() -> Result<()> {
    run(&Args::from_env()?)
}
