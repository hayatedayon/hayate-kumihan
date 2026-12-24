//! 本を開かずに書誌を読む入口に、細工したバイト列を渡す。先頭の 1 バイトで、一部だけを読む形式
//! （EPUB・CBZ・MOBI・KFX と、中身で EPUB か漫画かを見分ける .zip）を選び、残りを本として読む。どの入力でも、パニックや異常終了をしないこと。

#![no_main]

use std::io::Cursor;

use hayate_kumihan::{open_info_reader, Format};
use libfuzzer_sys::fuzz_target;

const FORMATS: [Format; 5] = [
    Format::Epub,
    Format::Cbz,
    Format::Mobi,
    Format::Kfx,
    Format::Zip,
];

fuzz_target!(|data: &[u8]| {
    let Some((&first, rest)) = data.split_first() else {
        return;
    };
    let format = FORMATS[usize::from(first) % FORMATS.len()];
    let _ = open_info_reader(Cursor::new(rest), format);
});
