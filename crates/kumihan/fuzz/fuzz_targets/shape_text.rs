//! 字体のバイト列と文字列の両方に細工した入力で、組んで、字形の画像を描くところまで通す。先頭の
//! 1 バイトの最下位ビットで縦組みか横組みかを、次のビットで描く倍率（1 か 2）を、続く 3 バイトで字体の
//! バイト列の長さを決め、字体を読んだ Engine に、残りの文字列を本文として組ませる。組んだ最初のページの
//! 字形すべてについて字形の画像を求める。字体は、読めなければ捨てて、テスト用の字体だけで組む。
//! どの入力でも、パニックや異常終了をせず、終わること。
//!
//! 種は `fuzz/seeds/shape_text/` に置いてある（色・可変・ビットマップ・命令を持つ字体、色のビットマップの索引と PNG の種類を揃えた字体と、色のビットマップの
//! 読み方を食い違わせて作った字体 3 つ、字形の番号が 16 ビットを超える字体、1 字を何万もの字形にする字体、異体字セレクタを持つ字体、太さの軸の最小が最大より大きい字体）。動かすときは、見つけた入力の書き込み先に `fuzz/corpus/shape_text`
//! を先に、種の置き場を後に渡す。
//! `cargo +nightly fuzz run shape_text fuzz/corpus/shape_text fuzz/seeds/shape_text`
//! 置き場を種の 1 つだけ渡すと、そこに新しい入力が書かれ、追跡している種の置き場が汚れる。

#![no_main]

use hayate_kumihan::display::DisplayItem;
use hayate_kumihan::{Book, Engine, LayoutSettings, WritingMode};
use libfuzzer_sys::fuzz_target;

const TEST_FONT: &[u8] = include_bytes!("../../tests/fonts/HayateTestSerif.ttf");

fuzz_target!(|data: &[u8]| {
    let Some((&first, rest)) = data.split_first() else {
        return;
    };
    let [a, b, c, rest @ ..] = rest else {
        return;
    };
    let font_len = (usize::from(*a) << 16 | usize::from(*b) << 8 | usize::from(*c)).min(rest.len());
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
    let Ok(laid) = session.layout(&settings) else {
        return;
    };
    let scale = if first & 2 == 0 { 1.0 } else { 2.0 };
    let Some(page) = laid.pages.first() else {
        return;
    };
    let fonts = session.fonts();
    for item in page.items() {
        if let DisplayItem::Glyph(glyph) = item {
            let _ = fonts.glyph_image(glyph, scale);
        }
    }
});
