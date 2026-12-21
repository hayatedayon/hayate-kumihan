//! 形式ごとの本の入口に、細工したバイト列を渡す。先頭の 1 バイトで形式を選び、残りを本として開く。
//! 開けたら、テスト用の字体で組むところまで進める。どの入力でも、パニックや異常終了をしないこと。

#![no_main]

use std::sync::OnceLock;

use hayate_kumihan::{Engine, Format, LayoutSettings, OpenOptions};
use libfuzzer_sys::fuzz_target;

const FORMATS: [Format; 12] = [
    Format::Epub,
    Format::Aozora,
    Format::Html,
    Format::Markdown,
    Format::Fb2,
    Format::Mobi,
    Format::Kfx,
    Format::Pdb,
    Format::Cbz,
    Format::Cbt,
    Format::Mhtml,
    Format::Fbz,
];

/// OS の字体を使わず、テスト用の字体だけを持つ。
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
    let format = FORMATS[usize::from(first) % FORMATS.len()];
    let Ok(book) = OpenOptions::default().open_bytes(rest, format) else {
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
    let _ = session.layout(&settings);
});
