//! 章の HTML（と、その `<style>`）に細工した文字列を渡して組む。先頭の 1 バイトの最下位ビットで、
//! 縦書きか横書きかを選ぶ。どの入力でも、パニックや異常終了をせず、組み終わること。

#![no_main]

use std::sync::OnceLock;

use hayate_kumihan::{Book, Engine, LayoutSettings, WritingMode};
use libfuzzer_sys::fuzz_target;

fn engine() -> &'static (Engine, String) {
    static ENGINE: OnceLock<(Engine, String)> = OnceLock::new();
    ENGINE.get_or_init(|| {
        let mut engine = Engine::builder().system_fonts(false).max_layout_threads(1).build();
        let font = engine
            .load_user_font_bytes(include_bytes!("../../tests/fonts/HayateTestSerif.ttf"))
            .expect("テスト用の字体を読む");
        (engine, font.families[0].clone())
    })
}

fuzz_target!(|data: &[u8]| {
    let Some((&first, rest)) = data.split_first() else {
        return;
    };
    let html = String::from_utf8_lossy(rest);
    let Ok(book) = Book::from_html(&html, "fuzz") else {
        return;
    };
    let (engine, family) = engine();
    let Ok(mut session) = engine.session(book) else {
        return;
    };
    let mut settings = LayoutSettings::default();
    settings.font_family = family.clone();
    settings.page_width = 300.0;
    settings.page_height = 400.0;
    settings.writing_mode = Some(if first & 1 == 0 {
        WritingMode::Horizontal
    } else {
        WritingMode::Vertical
    });
    let _ = session.layout(&settings);
});
