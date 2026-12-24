//! 切れ目の型と語に細工した入力を与えて、型を読み、語の切れ目を引く。入力は `\0` で、型、例外の語、
//! 語に区切る。全体は `\patterns{…}` を持つ TeX のファイルとしても読み、同梱の英語の型でも語を引く。
//! どの入力でも、パニックや異常終了をせず、終わり、切れ目は語の中に小さい順で並ぶこと。
//! `cargo +nightly fuzz run hyphenation`

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    hayate_kumihan::fuzz_hyphenation(data);
});
