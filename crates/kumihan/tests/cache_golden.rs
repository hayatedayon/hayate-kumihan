//! 保存の形の見本。決めた 2 冊の本を決めた設定で組み、`to_text` の出力が
//! `tests/cache-golden/v{版}.txt` と同じかを調べる。本・設定・環境の鍵の 3 行は比べない。
//! 保存の形かページの切れ目を変えるときは、版を上げて新しい版の見本を足す。
mod common;

use common::png_gray1;
use hayate_kumihan::cache::PaginationCache;
use hayate_kumihan::{Book, Chapter, Engine, LayoutSettings, LayoutWarningKind, WritingMode};

const SERIF: &[u8] = include_bytes!("fonts/HayateTestSerif.ttf");

/// 画像だけのページ、字の無いページ、`pre`、ルビ、表を持つ本。
fn book() -> Book {
    let mut book = Book::default();
    let bodies = [
        "<p>これは章の本文の段落で、ページを何枚か使う長さにします。</p>".repeat(30),
        "<p><img src=\"p.png\" style=\"width:100%;height:100%\"/></p>".to_string(),
        String::new(),
        format!(
            "<pre>{}</pre><p><ruby>漢字<rt>かんじ</rt></ruby>の読み。</p>{}",
            "let answer = 42;\n".repeat(50),
            "<p><ruby>東京<rt>とうきょう</rt></ruby>へ行く。</p>".repeat(30),
        ),
        format!(
            "<table>{}</table><p>表のあとの本文です。</p>",
            "<tr><td>左の欄</td><td>右の欄の文章</td></tr>".repeat(40),
        ),
    ];
    for (i, body) in bodies.iter().enumerate() {
        let mut chapter = Chapter::default();
        chapter.href = format!("c{i}.xhtml");
        chapter.xhtml = format!("<html><body>{body}</body></html>");
        chapter.linear = true;
        book.chapters.push(chapter);
    }
    book.insert_image("p.png", png_gray1(300, 400));
    book
}

/// 2 冊分（横組みと縦組み）の、鍵の 3 行を除いた保存の形。
fn saved_forms() -> String {
    let mut engine = Engine::builder().system_fonts(false).build();
    let font = engine.load_user_font_bytes(SERIF).unwrap();
    let mut out = String::new();
    for mode in [WritingMode::Horizontal, WritingMode::Vertical] {
        let mut settings = LayoutSettings::default();
        settings.page_width = 400.0;
        settings.page_height = 600.0;
        settings.margin = Some(30.0);
        settings.font_size = 20.0;
        settings.font_family = font.families[0].clone();
        settings.writing_mode = Some(mode);
        let book = book();
        let mut session = engine.session(book.clone()).unwrap();
        let layout = session.layout(&settings).unwrap();
        // テスト用の字体に無い漢字があるので、その知らせだけは出る。
        assert!(layout
            .warnings
            .iter()
            .all(|w| w.kind == LayoutWarningKind::GlyphsMissing));
        let text = PaginationCache::from_pagination(&layout.pagination())
            .unwrap()
            .to_text();
        for line in text.lines().filter(|line| {
            !["book ", "settings ", "fonts "]
                .iter()
                .any(|key| line.starts_with(key))
        }) {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

#[test]
fn the_saved_form_is_the_one_of_this_version() {
    let path = format!(
        "{}/tests/cache-golden/v{}.txt",
        env!("CARGO_MANIFEST_DIR"),
        PaginationCache::FORMAT
    );
    let actual = saved_forms();
    if std::env::var_os("UPDATE_CACHE_GOLDEN").is_some() {
        std::fs::write(&path, &actual).unwrap();
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(actual, expected, "{path}");
}
