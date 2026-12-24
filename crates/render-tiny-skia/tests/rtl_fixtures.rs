//! 右から左の合成の本（`kumihan/tests/rtl_books/`）が、描けて落ちないこと。
//!
//! 並びの正しさは確かめない（今は右から左の段落が行ごとに鏡に映して描かれる）。
//! `RTL_SHOTS_DIR` を決めると、各本の最初のページを PNG で書き出す。

#[path = "../../kumihan/tests/rtl_books/mod.rs"]
mod rtl_books;

use hayate_kumihan::{formats::Format, Engine, LayoutSettings, WritingMode};
use hayate_kumihan_render_tiny_skia::{RenderOptions, Renderer};

#[test]
fn every_rtl_book_renders_a_page_with_ink() {
    let shots = std::env::var_os("RTL_SHOTS_DIR").map(std::path::PathBuf::from);
    if let Some(dir) = &shots {
        std::fs::create_dir_all(dir).unwrap();
    }
    for rtl in rtl_books::books() {
        let engine = Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        let book = hayate_kumihan::OpenOptions::default()
            .open_bytes(&rtl.epub, Format::Epub)
            .unwrap_or_else(|e| panic!("{}: open: {e}", rtl.name));
        let mut settings = LayoutSettings::default();
        settings.page_width = 360.0;
        settings.page_height = 480.0;
        settings.margin = Some(24.0);
        settings.font_size = 20.0;
        settings.writing_mode = Some(if rtl.name.contains("vertical") {
            WritingMode::Vertical
        } else {
            WritingMode::Horizontal
        });
        let laid = engine
            .session(book)
            .and_then(|mut session| session.layout(&settings))
            .unwrap_or_else(|e| panic!("{}: layout: {e}", rtl.name));
        let page = laid
            .pages
            .first()
            .unwrap_or_else(|| panic!("{}: no page", rtl.name));
        let pixmap = Renderer::new()
            .render(page, &RenderOptions::new(1.0))
            .unwrap_or_else(|e| panic!("{}: render: {e}", rtl.name))
            .into_pixmap();
        assert!(pixmap.width() > 0 && pixmap.height() > 0, "{}", rtl.name);
        // 白い紙に、字の分だけ白でない画素がある。
        let inked = pixmap
            .pixels()
            .iter()
            .filter(|p| p.red() < 200 || p.green() < 200 || p.blue() < 200)
            .count();
        assert!(inked > 100, "{}: only {inked} inked pixels", rtl.name);
        if let Some(dir) = &shots {
            pixmap
                .save_png(dir.join(format!("{}.png", rtl.name)))
                .unwrap();
        }
    }
}
