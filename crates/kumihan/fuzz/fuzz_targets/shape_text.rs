//! 字体のバイト列と文字列の両方に細工した入力で組む。先頭の 1 バイトの最下位ビットで縦組みか横組みかを、
//! 続く 2 バイトで字体のバイト列の長さを決め、字体を読んだ Engine に、残りの文字列を本文として組ませる。
//! 字体は、読めなければ捨てて、テスト用の字体だけで組む。どの入力でも、パニックや異常終了をせず、
//! 組み終わること。

#![no_main]

use hayate_kumihan::{Book, Engine, LayoutSettings, WritingMode};
use libfuzzer_sys::fuzz_target;

const TEST_FONT: &[u8] = include_bytes!("../../tests/fonts/HayateTestSerif.ttf");

fuzz_target!(|data: &[u8]| {
    let Some((&first, rest)) = data.split_first() else {
        return;
    };
    let (Some(&hi), Some(&lo)) = (rest.first(), rest.get(1)) else {
        return;
    };
    let rest = &rest[2..];
    let font_len = (usize::from(hi) << 8 | usize::from(lo)).min(rest.len());
    let (font, text) = rest.split_at(font_len);
    let mut engine = Engine::builder().system_fonts(false).max_layout_threads(1).build();
    let test = engine
        .load_user_font_bytes(TEST_FONT)
        .expect("テスト用の字体を読む");
    let family = match engine.load_user_font_bytes(font) {
        Ok(loaded) if !loaded.families.is_empty() => loaded.families[0].clone(),
        _ => test.families[0].clone(),
    };
    let body = String::from_utf8_lossy(text);
    let html = format!("<p>{body}</p><p style=\"font-weight:700;font-style:italic\">{body}</p>");
    let Ok(book) = Book::from_html(&html, "fuzz") else {
        return;
    };
    let Ok(mut session) = engine.session(book) else {
        return;
    };
    let mut settings = LayoutSettings::default();
    settings.font_family = family;
    settings.page_width = 300.0;
    settings.page_height = 400.0;
    settings.writing_mode = Some(if first & 1 == 0 {
        WritingMode::Horizontal
    } else {
        WritingMode::Vertical
    });
    let _ = session.layout(&settings);
});
