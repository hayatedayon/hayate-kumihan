//! [`BookBuilder`] で組み立てた本。

use crate::book::{BookParts, ChapterPart};
use crate::cache::book_cache_key;
use crate::{
    AnchorMatch, AnchoredPosition, Book, BookBuilder, BookPosition, BookWarningKind, CancelToken,
    ChapterRange, ChapterSpec, CharOffset, Engine, ErrorKind, LayoutSettings, LinkAction,
    LinkTarget, Metadata, PageProgressionDirection, TocItem, WritingMode,
};

const LINKED: &str = "<html><head><link rel=\"stylesheet\" href=\"s.css\"/>\
    <style>.b { text-indent: 2em }</style></head>\
    <body><p class=\"a\">一つ目の段落。</p><p class=\"b\">二つ目の段落。</p></body></html>";
const STYLED: &str = "<html><head><style>.b { text-indent: 2em }</style></head>\
    <body><p class=\"a\">一つ目の段落。</p><p class=\"b\">二つ目の段落。</p></body></html>";
const COMMON: &str = "@layer base, extra; .a { margin-left: 3em } .b { font-size: 1.5em } \
    @layer extra { p { line-height: 2 } } @layer base { p { line-height: 3 } }";
const SHEET: &str = ".b { font-size: 2em } @layer base { p { letter-spacing: 0.2em } }";

fn settings() -> LayoutSettings {
    LayoutSettings {
        user_css: Some("p.a { text-align: right }".into()),
        ..LayoutSettings::default()
    }
}

/// 章 1 つを組んだページ。画像の番号のような、本ごとに違う値を持たない章で使う。
fn pages(book: Book, chapter: usize) -> String {
    pages_with(book, chapter, &settings())
}

fn pages_with(book: Book, chapter: usize, settings: &LayoutSettings) -> String {
    let mut session = Engine::new().session(book).unwrap();
    let layout = session.layout_chapter(chapter, settings).unwrap();
    layout
        .pages
        .iter()
        .map(|page| format!("{:?}", page.items()))
        .collect()
}

#[test]
fn a_chapter_reads_the_common_css_and_then_its_own_as_if_they_were_one_sheet() {
    let built = BookBuilder::new()
        .common_css(COMMON)
        .stylesheet("s.css", SHEET)
        .chapter_html("c.xhtml", LINKED)
        .build()
        .unwrap();
    let joined = BookParts {
        chapters: vec![ChapterPart {
            href: "c.xhtml".to_string(),
            xhtml: LINKED.to_string().into(),
            linear: true,
            ..ChapterPart::default()
        }],
        css: format!("{COMMON}\n"),
        chapter_css: vec![Some(format!(
            "{COMMON}\n{SHEET}\n.b {{ text-indent: 2em }}\n"
        ))],
        ..BookParts::default()
    }
    .into_book();
    assert_eq!(pages(built, 0), pages(joined, 0));
}

#[test]
fn a_style_sheet_applies_only_to_the_chapters_that_name_it() {
    let builder = || {
        BookBuilder::new()
            .common_css(COMMON)
            .chapter_html("a.xhtml", LINKED)
            .chapter_html("b.xhtml", STYLED)
    };
    let with = builder().stylesheet("s.css", SHEET).build().unwrap();
    let without = builder().build().unwrap();
    assert!(with.warnings().is_empty());
    assert_eq!(without.warnings().len(), 1);
    assert_eq!(
        without.warnings()[0].kind,
        BookWarningKind::StyleSheetSkipped
    );
    assert_eq!(pages(with.clone(), 1), pages(without.clone(), 1));
    assert_ne!(pages(with.clone(), 0), pages(without.clone(), 0));
    // 章のシートだけが違う本は、保存したページ割りを使い回さない。
    let changed = builder().stylesheet("s.css", ".b {}").build().unwrap();
    assert_ne!(book_cache_key(&with), book_cache_key(&changed));
}

#[test]
fn a_chapter_from_text_is_typeset_as_the_book_from_the_text() {
    let text = "一行目 <そのまま>\n\n  三行目";
    let built = BookBuilder::new()
        .chapter(ChapterSpec::from_text("index.html", text))
        .build()
        .unwrap();
    assert_eq!(
        pages(built, 0),
        pages(Book::from_text(text, "").unwrap(), 0)
    );
}

/// 組み立てた本と、同じ CSS を章ごとに 1 枚へつないだ本とで、全部の章のページが同じになることを
/// 確かめる。`chapters` は章の本文と、その章が読むシートと `<style>` の中身。
fn assert_layered_as_joined(common: &str, sheet: &str, chapters: &[(&str, bool)]) {
    let mut builder = BookBuilder::new()
        .common_css(common)
        .stylesheet("s.css", sheet);
    let mut parts = BookParts {
        css: format!("{common}\n"),
        ..BookParts::default()
    };
    for (i, &(body, linked)) in chapters.iter().enumerate() {
        let link = if linked {
            "<link rel=\"stylesheet\" href=\"s.css\"/>"
        } else {
            ""
        };
        let href = format!("c{i}.xhtml");
        let xhtml = format!("<html><head>{link}</head><body>{body}</body></html>");
        builder = builder.chapter_html(href.as_str(), xhtml.as_str());
        parts.chapters.push(ChapterPart {
            href,
            xhtml: xhtml.into(),
            linear: true,
            spine_index: i,
            ..ChapterPart::default()
        });
        parts
            .chapter_css
            .push(linked.then(|| format!("{common}\n{sheet}\n")));
    }
    for settings in [settings(), LayoutSettings::default()] {
        let built = builder.clone().build().unwrap();
        let joined = parts.clone().into_book();
        for chapter in 0..chapters.len() {
            assert_eq!(
                pages_with(built.clone(), chapter, &settings),
                pages_with(joined.clone(), chapter, &settings),
                "chapter {chapter} of {common} + {sheet}"
            );
        }
    }
}

const BODY: &str = "<p class=\"a\">一つ目の段落。</p><p class=\"a b\">二つ目の段落。</p>\
    <div class=\"c\"><p>三つ目の段落。</p></div>\
    <svg:p xmlns:svg=\"urn:x\" class=\"b\">四つ目の段落。</svg:p>";

#[test]
fn layers_importance_namespaces_media_and_nesting_keep_their_order_across_the_two_parts() {
    let cases = [
        (
            "@layer one, two; @layer two { .a { font-size: 2em } } \
             @layer one { .a { font-size: 3em !important } }",
            "@layer three, one; @layer one { .a { font-size: 4em } } \
             @layer three { .a { font-size: 5em !important } } @layer two { .b { margin-left: 2em } }",
        ),
        (
            ".a { margin-left: 3em !important } .b { margin-left: 1em }",
            ".a { margin-left: 5em } .b { margin-left: 2em !important }",
        ),
        (
            "@namespace x url(urn:x); x|p { font-size: 2em } p { text-indent: 1em }",
            "@namespace y url(urn:x); y|p { margin-left: 3em } x|p { margin-top: 2em }",
        ),
        (
            "@media screen { .a { font-size: 2em } } .c { & p { margin-left: 2em } }",
            "@media print { .a { font-size: 3em } } .c { margin-left: 1em; & p { font-size: 2em } }",
        ),
    ];
    for (common, sheet) in cases {
        assert_layered_as_joined(common, sheet, &[(BODY, true)]);
    }
}

#[test]
fn a_sheet_with_the_text_of_the_common_css_is_typeset_as_the_two_joined() {
    let css = ".a { font-size: 2em } @layer l { .b { margin-left: 2em } }";
    assert_layered_as_joined(css, css, &[(BODY, true), (BODY, false)]);
}

#[test]
fn the_common_css_is_parsed_once_for_the_chapters() {
    let linked = "<html><head><link rel=\"stylesheet\" href=\"s.css\"/></head>\
        <body><p>一</p></body></html>";
    let book = BookBuilder::new()
        .common_css(COMMON)
        .stylesheet("s.css", SHEET)
        .chapter_html("a.xhtml", linked)
        .chapter_html("b.xhtml", "<html><body><p>二</p></body></html>")
        .chapter_html("c.xhtml", linked)
        .build()
        .unwrap();
    let mut session = Engine::new().session(book).unwrap();
    session.layout(&LayoutSettings::default()).unwrap();
    // 共通の CSS と、シートを読む章の分の 2 枚。
    assert_eq!(session.book().sheets.parsed(), 2);
}

#[test]
fn the_sheets_of_a_chapter_are_read_up_to_four_mebibytes() {
    let build = |tail: &str| {
        let sheet = format!("{}{tail}", " ".repeat(4 * 1024 * 1024));
        BookBuilder::new()
            .common_css(".b { margin-left: 2em }")
            .stylesheet("s.css", sheet)
            .chapter_html("c.xhtml", LINKED)
            .build()
            .unwrap()
    };
    assert_eq!(
        pages(build(".a { font-size: 3em }"), 0),
        pages(build(""), 0)
    );
}

#[test]
fn the_language_and_the_title_that_were_named_come_before_the_metadata() {
    let mut metadata = Metadata::default();
    metadata.titles.push("B".to_string());
    metadata.language = Some("ja".to_string());
    let book = BookBuilder::new()
        .title("A")
        .language("zh-TW")
        .metadata(metadata.clone())
        .build()
        .unwrap();
    assert_eq!(book.title, "A");
    assert_eq!(book.metadata.titles, ["A", "B"]);
    assert_eq!(book.metadata.language.as_deref(), Some("zh-TW"));
    assert_eq!(book.metadata.languages, ["zh-TW"]);

    let book = BookBuilder::new().metadata(metadata).build().unwrap();
    assert_eq!(book.title, "B");
    assert_eq!(book.metadata.language.as_deref(), Some("ja"));
}

#[test]
fn a_style_sheet_that_no_chapter_reads_is_reported() {
    let link = "<html><head><link rel=\"stylesheet\" href=\"css/a.css\"/></head><body/></html>";
    let book = BookBuilder::new()
        .common_css("@import url(more.css);")
        .stylesheet("css/a.css", "@import url(b.css);")
        .stylesheet(
            "css/b.css",
            "@FONT-FACE { font-family: F; src: url(../fonts/a.ttf) }",
        )
        .stylesheet("css/c.css", "p {}")
        .font("fonts/a.ttf", vec![0])
        .chapter_html("c.xhtml", link)
        .build()
        .unwrap();
    let mut warnings: Vec<_> = book
        .warnings()
        .iter()
        .map(|w| (w.kind, w.href.as_deref()))
        .collect();
    warnings.sort_by_key(|w| w.1);
    assert_eq!(
        warnings,
        [
            (BookWarningKind::UnusedResource, Some("css/c.css")),
            (BookWarningKind::StyleSheetSkipped, Some("more.css")),
        ]
    );
}

#[test]
fn an_error_names_the_path_it_is_about() {
    for builder in [
        BookBuilder::new()
            .image("dup/x", vec![0])
            .image("dup/x", vec![0]),
        BookBuilder::new()
            .font("dup/x", vec![0])
            .font("dup/x", vec![0]),
        BookBuilder::new()
            .stylesheet("dup/x", "")
            .stylesheet("dup/x", ""),
        BookBuilder::new()
            .chapter_html("dup/x", "")
            .chapter_html("dup/x", ""),
        BookBuilder::new().cover("dup/x"),
        BookBuilder::new().image_page("dup/x"),
    ] {
        let error = builder.build().unwrap_err();
        assert!(error.to_string().contains("dup/x"), "{error}");
    }
}

#[test]
fn one_image_can_be_shown_on_several_pages() {
    let book = BookBuilder::new()
        .image("blank.png", vec![0])
        .image_page("blank.png")
        .image_page("blank.png")
        .build()
        .unwrap();
    let pages: Vec<_> = book
        .fixed_layout_pages
        .iter()
        .map(|page| (page.spine_index, page.href.as_str()))
        .collect();
    assert_eq!(pages, [(0, "blank.png"), (1, "blank.png")]);
}

#[test]
fn a_font_of_another_length_changes_the_key_of_saved_pages() {
    let key =
        |bytes: Vec<u8>| book_cache_key(&BookBuilder::new().font("a.ttf", bytes).build().unwrap());
    assert_ne!(key(vec![0]), key(vec![0, 0]));
}

#[test]
fn positions_search_and_speech_work_on_a_built_book() {
    let book = BookBuilder::new()
        .language("ja")
        .chapter_html("a.xhtml", "<html><body><p>始めの章。</p></body></html>")
        .chapter(
            ChapterSpec::new(
                "b.xhtml",
                "<html><body><p>前の文。</p><p id=\"t\">探す言葉の文。</p></body></html>",
            )
            .with_idref("second"),
        )
        .toc_entry(TocItem::new("始め", "a.xhtml"))
        .toc_entry(TocItem::new("言葉", "b.xhtml#t"))
        .build()
        .unwrap();
    let hits = crate::search_book(&book, "言葉", &Default::default())
        .unwrap()
        .hits;
    assert_eq!(hits.len(), 1);
    let found = hits[0].range;
    assert_eq!(found.chapter_index(), 1);
    let at = BookPosition::new(1, found.range().start());
    assert_eq!(
        crate::contents::toc_entry_at(&book, at)
            .unwrap()
            .unwrap()
            .label,
        "言葉"
    );
    for position in [BookPosition::new(0, CharOffset::new(2)), at] {
        let cfi = book.cfi_for_position(position).unwrap().unwrap();
        assert_eq!(book.resolve_cfi(&cfi).unwrap(), position, "{cfi}");
    }
    let spoken = book
        .chapter(1)
        .unwrap()
        .speech_segments(&Default::default())
        .unwrap()
        .segments;
    assert_eq!(spoken.len(), 2);
    assert_eq!(spoken[1].language.as_deref(), Some("ja"));
}

#[test]
fn entries_lead_to_chapters_and_the_others_are_reported() {
    let book = BookBuilder::new()
        .title("題")
        .chapter_html(
            "text/1.xhtml",
            "<html><body><p>前</p><p id=\"a\">後</p></body></html>",
        )
        .toc_entry(TocItem::new("後", "text/1.xhtml#a"))
        .landmark(TocItem::new("本文", "text/1.xhtml").with_epub_type("bodymatter"))
        .page_list_entry(TocItem::new("9", "text/2.xhtml").with_level(1))
        .build()
        .unwrap();
    assert_eq!(book.toc[0].chapter_index, Some(0));
    assert!(book.toc_position(&book.toc[0]).unwrap().is_some_and(|at| at
        .position
        .char_offset
        .get()
        > 0));
    assert_eq!(book.landmarks[0].epub_type.as_deref(), Some("bodymatter"));
    assert_eq!(book.page_list[0].chapter_index, None);
    assert_eq!(book.warnings().len(), 1);
    assert_eq!(book.warnings()[0].kind, BookWarningKind::TocTargetMissing);
    assert_eq!(book.metadata.titles, ["題"]);
    assert_eq!(book.info().format(), None);
}

#[test]
fn a_font_that_no_font_face_names_is_reported() {
    let face = "@font-face { font-family: F; src: url(fonts/a.ttf) }";
    let style = format!(
        "<html><head><style>{}</style></head><body/></html>",
        face.replace("a.ttf", "b.ttf")
    );
    let book = BookBuilder::new()
        .common_css(face)
        .font("fonts/a.ttf", vec![0])
        .font("fonts/b.ttf", vec![0])
        .font("fonts/c.ttf", vec![0])
        .chapter_html("c.xhtml", style)
        .build()
        .unwrap();
    let unused: Vec<_> = book
        .warnings()
        .iter()
        .filter(|w| w.kind == BookWarningKind::UnusedResource)
        .map(|w| w.href.as_deref())
        .collect();
    assert_eq!(unused, [Some("fonts/c.ttf")]);
}

#[test]
fn a_font_face_in_a_style_element_loads_the_book_font() {
    let style = "<html><head><style>@font-face { font-family: Emb; src: url(../fonts/a.ttf) } \
        p { font-family: Emb }</style></head><body><p>あい</p></body></html>";
    let book = BookBuilder::new()
        .font("fonts/a.ttf", SERIF.to_vec())
        .chapter_html("text/c.xhtml", style)
        .chapter_html("text/d.xhtml", style)
        .build()
        .unwrap();
    assert!(book.warnings().is_empty(), "{:?}", book.warnings());
    let engine = Engine::new();
    let mut session = engine.session(book).unwrap();
    session.layout(&LayoutSettings::default()).unwrap();
    assert_eq!(engine.fonts.lock().book_fonts.len(), 1);
}

#[test]
fn another_language_is_used_as_if_the_book_said_it() {
    let built = |language: Option<&str>| {
        let builder = BookBuilder::new().chapter_html(
            "c.xhtml",
            "<html><body><p>骨の直し方。The quick brown fox.</p></body></html>",
        );
        match language {
            Some(language) => builder.language(language),
            None => builder,
        }
        .build()
        .unwrap()
    };
    let japanese = built(Some("ja"));
    for language in [Some("ko"), Some("en-US"), None] {
        let given = match language {
            Some(language) => japanese.with_language(language),
            None => japanese.without_language(),
        };
        let said = built(language);
        assert_eq!(given.language(), language);
        assert_eq!(
            book_cache_key(&given),
            book_cache_key(&said),
            "{language:?}"
        );
        let spoken = |book: &Book| {
            book.chapter(0)
                .unwrap()
                .speech_segments(&Default::default())
                .unwrap()
                .segments
                .iter()
                .map(|segment| segment.language.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(spoken(&given), spoken(&said), "{language:?}");
        assert_eq!(pages(given, 0), pages(said, 0), "{language:?}");
    }
    // 元の本と、本に書いてある値は変わらない。
    assert_eq!(japanese.language(), Some("ja"));
    assert_eq!(
        japanese.with_language("ko").metadata().language.as_deref(),
        Some("ja")
    );
    assert_ne!(
        book_cache_key(&japanese),
        book_cache_key(&japanese.with_language("ko"))
    );
}

#[test]
fn copies_of_a_book_share_their_contents() {
    let book = BookBuilder::new()
        .chapter_html("c.xhtml", "<html><body><p>本文</p></body></html>")
        .build()
        .unwrap();
    for copy in [
        book.clone(),
        book.with_language("ko"),
        book.without_language(),
    ] {
        assert!(std::ptr::eq(&book.chapters, &copy.chapters));
    }
    let engine = Engine::new();
    let session = engine.session(&book).unwrap();
    assert!(std::ptr::eq(&book.chapters, &session.book().chapters));
}

#[test]
fn debug_output_of_a_book_does_not_hold_its_contents() {
    let book = BookBuilder::new()
        .title("題")
        .chapter_html("c.xhtml", "<html><body><p>中身の文</p></body></html>")
        .build()
        .unwrap();
    let out = format!("{book:?}");
    assert!(out.contains("題") && out.contains("chapters: 1"), "{out}");
    assert!(!out.contains("中身の文"), "{out}");
}

#[test]
fn the_writing_mode_is_read_from_the_css_unless_it_is_given() {
    let vertical = || BookBuilder::new().common_css("html { writing-mode: vertical-rl }");
    assert!(vertical().build().unwrap().vertical);
    let given = vertical()
        .writing_mode(WritingMode::Horizontal)
        .build()
        .unwrap();
    assert!(!given.vertical);
    assert!(!BookBuilder::new().build().unwrap().vertical);
}

#[test]
fn parts_that_do_not_fit_together_are_refused() {
    let page = "<html><body/></html>";
    let cases = [
        BookBuilder::new()
            .chapter_html("a", page)
            .chapter_html("./a", page),
        BookBuilder::new().image("a", vec![0]).image("a", vec![0]),
        BookBuilder::new().font("a", vec![0]).font("a", vec![0]),
        BookBuilder::new().stylesheet("a", "").stylesheet("a", ""),
        BookBuilder::new().cover("a"),
        BookBuilder::new().image_page("a"),
        BookBuilder::new()
            .chapter_html("c", page)
            .image("a", vec![0])
            .image_page("a"),
    ];
    for builder in cases {
        let described = format!("{builder:?}");
        let error = builder.build().unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput, "{described}");
    }
    let mut many = BookBuilder::new();
    for i in 0..=crate::book::MAX_CHAPTERS {
        many = many.chapter_html(format!("{i}"), "");
    }
    assert_eq!(many.build().unwrap_err().kind(), ErrorKind::LimitExceeded);
}

#[test]
fn debug_shows_sizes_and_not_contents() {
    let builder = BookBuilder::new()
        .chapter_html("c", "secret-text")
        .common_css("secret-css")
        .image("i", b"secret-image".to_vec());
    let shown = format!("{builder:?} {:?}", ChapterSpec::new("c", "secret-text"));
    assert!(!shown.contains("secret"), "{shown}");
    assert!(shown.contains("image_bytes: 12"), "{shown}");
}

#[cfg(feature = "comic")]
#[test]
fn image_pages_make_the_book_a_comic_archive_of_them_makes() {
    // 画素の数だけを読む PNG の頭。
    let png = |width: u32, height: u32| {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        bytes.extend(width.to_be_bytes());
        bytes.extend(height.to_be_bytes());
        bytes.extend([8, 2, 0, 0, 0]);
        bytes
    };
    let entries = vec![
        ("1.png".to_string(), png(60, 80)),
        ("2.png".to_string(), png(80, 60)),
        // 大きさの読めない画像も、同じようにページになる。
        ("3.png".to_string(), vec![0]),
    ];
    let mut builder = BookBuilder::new().page_progression(PageProgressionDirection::Rtl);
    for (name, bytes) in &entries {
        builder = builder.image(name.as_str(), bytes.clone()).image_page(name);
    }
    let built = builder.build().unwrap();
    let comic = crate::comic::comic_book(
        std::path::Path::new("x.cbz"),
        "application/x-cbz",
        entries
            .into_iter()
            .map(|(name, bytes)| (name, bytes.into()))
            .collect(),
        None,
        Default::default(),
    )
    .unwrap()
    .into_book();
    assert_eq!(built.fixed_layout_pages, comic.fixed_layout_pages);
    assert_eq!(built.fixed_layout, comic.fixed_layout);
    assert_eq!(built.rendition, comic.rendition);
    assert_eq!(built.cover, comic.cover);
    assert_eq!(built.vertical, comic.vertical);
    assert_eq!(built.page_progression, comic.page_progression);
}

/// タイの字などを持つ字体と、欧文と和文の字を持つ字体。どちらも `A` を持つ。
const INDIC: &[u8] = include_bytes!("../tests/fonts/HayateTestIndic.ttf");
const SERIF: &[u8] = include_bytes!("../tests/fonts/HayateTestSerif.ttf");

/// 章の番号と、その章の字を描いた本の字体の PostScript 名。
fn drawn_fonts(book: Book) -> Vec<(usize, String)> {
    let engine = Engine::builder().system_fonts(false).build();
    let mut session = engine.session(book).unwrap();
    let pages = session.layout(&LayoutSettings::default()).unwrap().pages;
    let state = engine.fonts.lock();
    let mut out = Vec::new();
    for page in &pages {
        for item in &page.items {
            let crate::display::DisplayItem::Glyph(glyph) = item else {
                continue;
            };
            let face = state.system.db().face(glyph.font_id.0).unwrap();
            out.push((page.chapter_index, face.post_script_name.clone()));
        }
    }
    out
}

fn row(chapter: usize, name: &str) -> (usize, String) {
    (chapter, name.to_string())
}

fn declaring(src: &str) -> String {
    format!("@font-face {{ font-family: Bk; src: url({src}) }}")
}

fn styled(style: &str) -> String {
    format!(
        "<html><head><style>{style} p {{ font-family: Bk }}</style></head>\
         <body><p>A</p></body></html>"
    )
}

#[test]
fn chapters_of_a_built_book_draw_with_the_font_their_style_element_declares() {
    let book = BookBuilder::new()
        .font("i.ttf", INDIC.to_vec())
        .font("s.ttf", SERIF.to_vec())
        .chapter_html("c.xhtml", styled(&declaring("i.ttf")))
        .chapter_html("d.xhtml", styled(&declaring("s.ttf")))
        .build()
        .unwrap();
    assert!(book.warnings().is_empty(), "{:?}", book.warnings());
    assert_eq!(
        drawn_fonts(book),
        [
            row(0, "HayateTestIndic-Regular"),
            row(1, "HayateTestSerif-Regular")
        ]
    );
}

#[test]
fn the_later_of_two_common_declarations_is_used() {
    let book = BookBuilder::new()
        .font("i.ttf", INDIC.to_vec())
        .font("s.ttf", SERIF.to_vec())
        .common_css(declaring("i.ttf"))
        .common_css(declaring("s.ttf"))
        .common_css("p { font-family: Bk } @font-face { font-family: O; src: url(i.ttf) }")
        .chapter_html("c.xhtml", "<html><body><p>A</p></body></html>")
        .build()
        .unwrap();
    assert_eq!(drawn_fonts(book), [row(0, "HayateTestSerif-Regular")]);
}

fn data_url(bytes: &[u8]) -> String {
    const SIGNS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::from("data:font/ttf;base64,");
    for chunk in bytes.chunks(3) {
        let mut three = [0u8; 3];
        three[..chunk.len()].copy_from_slice(chunk);
        let n = u32::from_be_bytes([0, three[0], three[1], three[2]]);
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                SIGNS[(n >> (18 - 6 * i)) as usize & 63] as char
            } else {
                '='
            });
        }
    }
    out
}

#[test]
fn a_data_url_font_of_a_built_book_is_registered() {
    let common = BookBuilder::new()
        .common_css(format!(
            "{} p {{ font-family: Bk }}",
            declaring(&data_url(SERIF))
        ))
        .chapter_html("c.xhtml", "<html><body><p>A</p></body></html>")
        .build()
        .unwrap();
    let own = BookBuilder::new()
        .chapter_html("c.xhtml", styled(&declaring(&data_url(SERIF))))
        .build()
        .unwrap();
    for book in [common, own] {
        assert!(book.warnings().is_empty(), "{:?}", book.warnings());
        assert!(book.css_files().iter().all(|f| !f.1.contains("base64")));
        assert_eq!(drawn_fonts(book), [row(0, "HayateTestSerif-Regular")]);
    }
}

#[test]
fn a_chapter_handle_reads_its_chapter_and_there_is_none_past_the_last() {
    let book = BookBuilder::new()
        .chapter_html("a.xhtml", "<html><body><p>朝</p></body></html>")
        .chapter_html("b.xhtml", "<html><body><p>夕</p></body></html>")
        .toc_entry(TocItem::new("一", "b.xhtml"))
        .toc_entry(TocItem::new("二", "b.xhtml"))
        .build()
        .unwrap();
    assert!(book.chapter(2).is_none());
    assert_eq!(book.chapters().len(), 2);
    let second = book.chapter(1).unwrap();
    assert_eq!((second.index(), second.href()), (1, "b.xhtml"));
    assert_eq!(&*second.plain_text().unwrap(), "夕");
    assert!(second.xhtml().unwrap().contains("夕"));
    assert_eq!(second.title(), Some("一"));
    assert_eq!(book.chapter(0).unwrap().title(), None);
    assert!(second.in_flow(crate::NonLinear::OutOfFlow));
    assert!(second.accessibility_tree().is_ok());
    assert_eq!(
        format!("{second:?}"),
        r#"Chapter { index: 1, href: "b.xhtml", .. }"#
    );
}

#[test]
fn every_reader_of_a_chapter_reports_a_chapter_it_cannot_read() {
    use crate::book::read_fault::{arm, Part};
    let book = BookBuilder::new()
        .chapter_html(
            "fault-handle.xhtml",
            "<html><body><p>朝だ。</p></body></html>",
        )
        .build()
        .unwrap();
    let engine = Engine::builder().system_fonts(false).build();
    let mut session = engine.session(book.clone()).unwrap();
    let settings = LayoutSettings::default();
    let _armed = arm("fault-handle.xhtml", Part::Xhtml, crate::ErrorKind::Io);
    let chapter = book.chapter(0).unwrap();
    assert!(chapter.xhtml().is_err());
    assert!(chapter.plain_text().is_err());
    assert!(chapter.accessibility_tree().is_err());
    assert!(chapter.cfi().is_err());
    assert!(chapter.speech_segments(&Default::default()).is_err());
    assert!(chapter.ssml(&Default::default()).is_err());
    assert!(chapter.word_ranges().is_err());
    assert!(chapter.ruby_readings().is_err());
    assert!(chapter.is_image_only().is_err());
    assert!(session
        .speech_segments(0, &settings, &Default::default())
        .is_err());
    assert!(session
        .chapter_ssml(0, &settings, &Default::default())
        .is_err());
    assert!(session
        .accessibility_tree(0, &settings, &Default::default())
        .is_err());
    use crate::location::{BookPosition, ChapterRange, CharOffset, TextRange};
    let start = BookPosition::new(0, CharOffset::new(0));
    let all = ChapterRange::new(0, TextRange::new(CharOffset::new(0), CharOffset::new(2)));
    assert!(book.word_range_at(start).is_err());
    assert!(book.word_ranges_in(all).is_err());
    assert!(book.sentence_range_at(start).is_err());
    assert!(book.dictionary_lookup(start, 2).is_err());
    assert_eq!(book.text_in(all).unwrap_err().chapter_index(), Some(0));
    let whole = book.ssml(&Default::default()).unwrap_err();
    assert_eq!(whole.chapter_index(), Some(0));
    assert_eq!(whole.kind(), crate::ErrorKind::Io);
    assert!(session.sentence_range_at(&settings, start).is_err());
    assert!(session.word_range_at(&settings, start).is_err());
}

#[test]
fn a_chapter_whose_reading_panics_is_not_remembered_as_empty() {
    use crate::book::fault;
    let book = BookBuilder::new()
        .chapter_html("c.xhtml", "<html><body><p>朝の空。</p></body></html>")
        .build()
        .unwrap();
    let chapter = book.chapter(0).unwrap();
    fault::arm("content");
    let text = chapter.plain_text();
    let words = chapter.word_ranges();
    fault::disarm();
    assert!(text.is_err(), "{text:?}");
    assert!(words.is_err(), "{words:?}");
    let hits = crate::search::search_book(&book, "朝", &Default::default())
        .unwrap()
        .hits;
    assert_eq!(hits.len(), 1);
    assert_eq!(&*chapter.plain_text().unwrap(), "朝の空。");
}

#[test]
fn a_chapter_whose_reading_for_cfi_panics_is_not_remembered_as_empty() {
    use crate::book::fault;
    let book = BookBuilder::new()
        .chapter_html("c.xhtml", "<html><body><p>朝の空。</p></body></html>")
        .build()
        .unwrap();
    let chapter = book.chapter(0).unwrap();
    fault::arm("origins");
    let cfi = chapter.cfi();
    fault::disarm();
    assert!(cfi.is_err());
    assert_eq!(&*chapter.plain_text().unwrap(), "朝の空。");
}

#[test]
fn hidden_text_of_a_chapter_that_could_not_be_read_once_stays_hidden() {
    use crate::book::read_fault::{arm, Part};
    let book = BookBuilder::new()
        .chapter_html(
            "fault-hidden.xhtml",
            "<html><body><p>見える。</p><p style=\"display: none\">隠れる。</p></body></html>",
        )
        .build()
        .unwrap();
    let engine = Engine::builder().system_fonts(false).build();
    let mut session = engine.session(book).unwrap();
    let settings = LayoutSettings::default();
    let armed = arm("fault-hidden.xhtml", Part::Css, crate::ErrorKind::Io);
    assert!(session
        .speech_segments(0, &settings, &Default::default())
        .is_err());
    drop(armed);
    let spoken = session
        .speech_segments(0, &settings, &Default::default())
        .unwrap();
    let texts: Vec<&str> = spoken.segments.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(texts, ["見える。"]);
}

#[test]
fn a_session_refuses_a_chapter_index_past_the_end() {
    let book = BookBuilder::new()
        .chapter_html("c.xhtml", "<html><body><p>朝。</p></body></html>")
        .build()
        .unwrap();
    let engine = Engine::builder().system_fonts(false).build();
    let mut session = engine.session(book).unwrap();
    let settings = LayoutSettings::default();
    let kind = |error: crate::Error| error.kind();
    let invalid = Some(crate::ErrorKind::InvalidInput);
    let speech = session.speech_segments(1, &settings, &Default::default());
    assert_eq!(speech.err().map(kind), invalid);
    let ssml = session.chapter_ssml(1, &settings, &Default::default());
    assert_eq!(ssml.err().map(kind), invalid);
    let tree = session.accessibility_tree(1, &settings, &Default::default());
    assert_eq!(tree.err().map(kind), invalid);
}

#[test]
fn a_reading_that_panics_is_an_error_and_not_an_empty_answer() {
    use crate::book::fault;
    use crate::location::{BookPosition, CharOffset};
    let book = BookBuilder::new()
        .chapter_html("c.xhtml", "<html><body><p>朝の空。</p></body></html>")
        .build()
        .unwrap();
    let chapter = book.chapter(0).unwrap();
    let start = BookPosition::new(0, CharOffset::new(0));
    fault::arm("content");
    let spoken = chapter.speech_segments(&Default::default());
    let rubies = chapter.ruby_readings();
    let images = chapter.is_image_only();
    let sentence = book.sentence_range_at(start);
    fault::disarm();
    assert!(spoken.is_err());
    assert!(rubies.is_err());
    assert!(images.is_err());
    assert!(sentence.is_err());
}

fn three_chapters(middle: &str) -> crate::Book {
    let page = |text: &str| format!("<html><body><p>{text}</p></body></html>");
    BookBuilder::new()
        .chapter_html("a.xhtml", page("朝の鳥。"))
        .chapter_html(middle, page("昼の鳥。"))
        .chapter_html("c.xhtml", page("夕の鳥。"))
        .build()
        .unwrap()
}

#[test]
fn a_search_lists_the_chapters_it_cannot_read() {
    use crate::book::read_fault::{arm, Part};
    let book = three_chapters("fault-search.xhtml");
    let engine = Engine::builder().system_fonts(false).build();
    let mut session = engine.session(book.clone()).unwrap();
    let settings = LayoutSettings::default();
    let options = crate::search::SearchOptions::default();
    let readings = crate::search::SearchOptions {
        readings: true,
        ..Default::default()
    };
    let _armed = arm("fault-search.xhtml", Part::Xhtml, crate::ErrorKind::Io);
    for found in [
        crate::search::search_book(&book, "鳥", &options).unwrap(),
        crate::search::search_book(&book, "鳥", &readings).unwrap(),
        session.search(&settings, "鳥", &options).unwrap(),
    ] {
        let hits: Vec<usize> = found
            .hits
            .iter()
            .map(|hit| hit.range.chapter_index())
            .collect();
        assert_eq!(hits, [0, 2]);
        let unread: Vec<usize> = found.unread.iter().map(|u| u.chapter_index).collect();
        assert_eq!(unread, [1]);
        assert_eq!(found.unread[0].error.kind(), crate::ErrorKind::Io);
        assert_eq!(found.unread[0].error.chapter_index(), Some(1));
        assert!(!found.stopped);
    }
    let summary = crate::search::search_book_each(&book, "鳥", &options, &mut |_| true).unwrap();
    assert_eq!(
        (summary.hits, summary.unread.len(), summary.stopped),
        (2, 1, false)
    );
}

#[test]
fn a_search_does_not_show_hidden_text_it_cannot_tell() {
    use crate::book::read_fault::{arm, Part};
    let book = three_chapters("fault-style.xhtml");
    let engine = Engine::builder().system_fonts(false).build();
    let mut session = engine.session(book).unwrap();
    let settings = LayoutSettings::default();
    let options = crate::search::SearchOptions {
        skip_hidden: true,
        ..Default::default()
    };
    let armed = arm("fault-style.xhtml", Part::Css, crate::ErrorKind::Io);
    let found = session.search(&settings, "鳥", &options).unwrap();
    assert_eq!(found.hits.len(), 2);
    assert_eq!(found.unread[0].chapter_index, 1);
    drop(armed);
    let found = session.search(&settings, "鳥", &options).unwrap();
    assert_eq!((found.hits.len(), found.unread.len()), (3, 0));
}

#[test]
fn a_search_says_when_it_stopped_early() {
    let book = three_chapters("b.xhtml");
    let mut options = crate::search::SearchOptions::default();
    assert!(
        !crate::search::search_book(&book, "鳥", &options)
            .unwrap()
            .stopped
    );
    options.max_hits = 2;
    let found = crate::search::search_book(&book, "鳥", &options).unwrap();
    assert_eq!((found.hits.len(), found.stopped), (2, true));
    options.max_hits = 0;
    let summary = crate::search::search_book_each(&book, "鳥", &options, &mut |_| false).unwrap();
    assert_eq!((summary.hits, summary.stopped), (1, true));
}

#[test]
fn a_panic_of_the_hit_function_reaches_the_caller() {
    let book = three_chapters("b.xhtml");
    let options = crate::search::SearchOptions::default();
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::search::search_book_each(&book, "鳥", &options, &mut |_| panic!("from the host"))
    }));
    assert!(unwound.is_err());
    let engine = Engine::builder().system_fonts(false).build();
    let mut session = engine.session(book).unwrap();
    let settings = LayoutSettings::default();
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        session.search_each(&settings, "鳥", &options, &mut |_| panic!("from the host"))
    }));
    assert!(unwound.is_err());
    assert_eq!(
        session
            .search(&settings, "鳥", &options)
            .unwrap()
            .hits
            .len(),
        3
    );
}

#[test]
fn a_search_of_a_book_that_cannot_be_read_stays_small() {
    use crate::book::read_fault::{arm, Part};
    let mut builder = BookBuilder::new();
    let body = format!("<html><body><p>{}</p></body></html>", "鳥".repeat(10_000));
    for index in 0..50 {
        builder = builder.chapter_html(format!("fault-all-{index}.xhtml"), body.clone());
    }
    let book = builder.build().unwrap();
    let _armed: Vec<_> = (0..50)
        .map(|index| {
            let href = format!("fault-all-{index}.xhtml");
            arm(&href, Part::Xhtml, crate::ErrorKind::Io)
        })
        .collect();
    let found = crate::search::search_book(&book, "鳥", &Default::default()).unwrap();
    assert!(found.hits.is_empty());
    assert_eq!(found.unread.len(), 50);
    let chapters: Vec<usize> = found.unread.iter().map(|u| u.chapter_index).collect();
    assert!(chapters.is_sorted());
    for unread in &found.unread {
        assert!(unread.error.to_string().len() < 200, "{}", unread.error);
    }
}

#[test]
fn a_chapter_that_fails_after_a_hit_keeps_that_hit_and_is_listed() {
    use crate::book::fault;
    let book = BookBuilder::new()
        .chapter_html("c.xhtml", "<html><body><p>鳥と鳥と鳥。</p></body></html>")
        .build()
        .unwrap();
    let options = crate::search::SearchOptions::default();
    let mut seen = 0;
    let summary = crate::search::search_book_each(&book, "鳥", &options, &mut |_| {
        seen += 1;
        fault::arm("hit");
        true
    })
    .unwrap();
    fault::disarm();
    assert_eq!((seen, summary.hits), (1, 1));
    assert_eq!(summary.unread[0].chapter_index, 0);
    assert_eq!(summary.unread[0].error.chapter_index(), Some(0));
}

#[test]
fn a_search_that_panics_before_the_chapters_is_an_error() {
    use crate::book::fault;
    let book = three_chapters("b.xhtml");
    let options = crate::search::SearchOptions::default();
    fault::arm("query");
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::search::search_book_each(&book, "鳥", &options, &mut |_| true)
    }));
    fault::disarm();
    let kind = failed.unwrap().unwrap_err().kind();
    assert_eq!(kind, crate::ErrorKind::Panicked);
}

#[test]
fn a_chapter_tree_that_panics_is_reported_as_a_panic() {
    use crate::book::fault;
    let book = three_chapters("b.xhtml");
    fault::arm("content");
    let tree = book.chapter(0).unwrap().accessibility_tree();
    fault::disarm();
    assert_eq!(tree.unwrap_err().kind(), crate::ErrorKind::Panicked);
}

#[test]
fn a_long_message_of_an_unread_chapter_is_cut_between_characters() {
    let long = crate::Error::panicked("鳥".repeat(1000));
    let message = long.shortened(512).to_string();
    assert!(
        message.len() <= 512 && message.len() > 500,
        "{}",
        message.len()
    );
    assert!(message.ends_with("鳥…"), "{message}");
    let other = crate::Error::new(crate::ErrorKind::Corrupt, "short").in_chapter(3);
    assert_eq!(other.to_string(), "short");
}

#[test]
fn a_chapter_that_panics_is_not_remembered_as_having_no_characters() {
    use crate::book::fault;
    let book = BookBuilder::new()
        .chapter_html("c.xhtml", "<html><body><p>朝の空。</p></body></html>")
        .build()
        .unwrap();
    fault::arm("content");
    let during = book.chapter_chars(0);
    fault::disarm();
    assert_eq!(during.unwrap_err().chapter_index(), Some(0));
    assert_eq!(book.chapter_chars(0).unwrap(), 4);
}

#[test]
fn every_function_that_reads_chapters_fails_on_one_that_cannot_be_read() {
    use crate::book::read_fault::{arm, Part};
    use crate::location::{BookRange, ChapterRange, TextRange};
    use crate::{contents, notes, reading};
    let page = |body: &str| format!("<html><body>{body}</body></html>");
    let middle = "fault-every-reader.xhtml";
    let book = BookBuilder::new()
        .chapter_html(
            "a.xhtml",
            page("<p>朝の鳥。<a href=\"fault-every-reader.xhtml#n\">※1</a></p>"),
        )
        .chapter_html(
            middle,
            page("<p id=\"n\">昼の鳥。<img src=\"data:image/png;base64,AAAA\"/></p>"),
        )
        .chapter_html("c.xhtml", page("<p>夕の鳥。</p>"))
        .build()
        .unwrap();
    // 絵の一覧は、読めるうちに作る。
    let images = contents::book_images(&book).unwrap();
    let at = |chapter, offset| BookPosition::new(chapter, CharOffset::new(offset));
    let range = |from, to| TextRange::new(CharOffset::new(from), CharOffset::new(to));
    let _armed = arm(middle, Part::Xhtml, ErrorKind::Io);

    let of_the_book = [
        ("book_stats", contents::book_stats(&book).err()),
        ("book_links", contents::book_links(&book).err()),
        ("external_links", contents::external_links(&book).err()),
        ("book_images", contents::book_images(&book).err()),
        ("footnotes", notes::footnotes(&book).err()),
        ("note_references", notes::note_references(&book).err()),
        (
            "footnote_for_href",
            notes::footnote_for_href(&book, "a.xhtml").err(),
        ),
        (
            "reading_progress",
            reading::reading_progress(&book, at(2, 0)).err(),
        ),
        ("position_at_fraction", book.position_at_fraction(0.9).err()),
        (
            "chapter_ranges",
            BookRange::new(at(0, 0), at(2, 1))
                .chapter_ranges(&book)
                .err(),
        ),
        (
            "cfi_for_range",
            book.cfi_for_range(BookRange::new(at(0, 0), at(1, 1))).err(),
        ),
    ];
    for (name, error) in of_the_book {
        let error = error.unwrap_or_else(|| panic!("{name} answered"));
        assert_eq!(error.kind(), ErrorKind::Io, "{name}");
        assert_eq!(error.chapter_index(), Some(1), "{name}");
    }

    let of_one_chapter = [
        (
            "dictionary_context",
            book.dictionary_context(ChapterRange::new(1, range(0, 1)), 3)
                .err(),
        ),
        ("cfi_for_position", book.cfi_for_position(at(1, 0)).err()),
        (
            "cfi_for_chapter_range",
            book.cfi_for_chapter_range(ChapterRange::new(1, range(0, 1)))
                .err(),
        ),
        ("ChapterImage::bytes", images[0].bytes(&book).err()),
    ];
    for (name, error) in of_one_chapter {
        let error = error.unwrap_or_else(|| panic!("{name} answered"));
        assert_eq!(error.kind(), ErrorKind::Io, "{name}");
    }
}

/// 読み直しても読めない章は 0 字と数え、数えなかった章として返す。読み直せる失敗はエラー。
#[test]
fn a_broken_chapter_is_left_out_of_the_counts_and_named() {
    use crate::book::read_fault::{arm, Part};
    use crate::location::BookRange;
    use crate::{contents, reading};
    let middle = "fault-left-out.xhtml";
    let page = |body: &str| format!("<html><body><p>{body}</p></body></html>");
    let book = BookBuilder::new()
        .chapter_html("a.xhtml", page("朝の鳥"))
        .chapter_html(middle, page("昼の鳥が鳴く"))
        .chapter_html("c.xhtml", page("夕の鳥"))
        .build()
        .unwrap();
    let at = |chapter, offset| BookPosition::new(chapter, CharOffset::new(offset));
    let _armed = arm(middle, Part::Xhtml, ErrorKind::Corrupt);
    let left_out = |unread: &[crate::UnreadChapter]| {
        assert_eq!(unread.len(), 1);
        assert_eq!(unread[0].chapter_index, 1);
        assert_eq!(unread[0].error.kind(), ErrorKind::Corrupt);
    };

    let progress = reading::reading_progress(&book, at(2, 1)).unwrap();
    assert_eq!((progress.chars_before, progress.total_chars), (4, 6));
    left_out(&progress.unread);
    assert_eq!(progress, progress.clone());
    let found = book.position_at_fraction(0.5).unwrap();
    assert_eq!(found.position, at(2, 0));
    left_out(&found.unread);
    let stats = contents::book_stats(&book).unwrap();
    assert_eq!((stats.total_chars, stats.chapters.len()), (6, 3));
    assert_eq!(stats.chapters[1].chars, 0);
    left_out(&stats.unread);
    let ranges = BookRange::new(at(0, 1), at(2, 2))
        .chapter_ranges(&book)
        .unwrap();
    let chapters: Vec<usize> = ranges.ranges.iter().map(|r| r.chapter_index()).collect();
    assert_eq!(chapters, [0, 2]);
    left_out(&ranges.unread);
}

#[test]
fn a_pagination_cache_is_not_made_while_a_chapter_may_be_read_later() {
    use crate::book::read_fault::{arm, Part};
    use crate::cache::PaginationCache;
    use crate::fonts::LayoutEnvironmentKey;
    let book = BookBuilder::new()
        .chapter_html("fault-cache.xhtml", "<html><body><p>朝</p></body></html>")
        .build()
        .unwrap();
    let settings = crate::LayoutSettings::default();
    let make = || PaginationCache::builder(&book, &settings, LayoutEnvironmentKey(0)).err();
    let armed = arm("fault-cache.xhtml", Part::Xhtml, ErrorKind::Io);
    assert_eq!(make().unwrap().kind(), ErrorKind::Io);
    drop(armed);
    let _broken = arm("fault-cache.xhtml", Part::Xhtml, ErrorKind::Corrupt);
    assert!(make().is_none());
}

#[test]
fn a_lookup_tells_a_chapter_to_be_read_again_from_a_broken_one() {
    use crate::book::read_fault::{arm, Part};
    let build = || {
        BookBuilder::new()
            .title("題")
            .chapter_html("a.xhtml", "<html><body><p>前</p></body></html>")
            .chapter_html(
                "fault-lookup.xhtml",
                "<html><body><p>前</p><p id=\"a\">後</p></body></html>",
            )
            .toc_entry(TocItem::new("後", "fault-lookup.xhtml#a"))
            .build()
            .unwrap()
    };
    let at = |offset, anchor| {
        Some(AnchoredPosition {
            position: BookPosition::new(1, CharOffset::new(offset)),
            anchor,
        })
    };
    let book = build();
    let end = BookPosition::new(1, CharOffset::new(3));

    let armed = arm("fault-lookup.xhtml", Part::Xhtml, crate::ErrorKind::Io);
    for error in [
        book.position_for_href("fault-lookup.xhtml", Some("a"))
            .unwrap_err(),
        book.toc_position(&book.toc()[0]).unwrap_err(),
        crate::contents::toc_entry_index_at(&book, end).unwrap_err(),
    ] {
        assert_eq!(error.kind(), crate::ErrorKind::Io);
        assert_eq!(error.chapter_index(), Some(1));
    }
    // `#` の無い行き先は、章を読まずに答える。
    assert_eq!(
        book.position_for_href("fault-lookup.xhtml", None).unwrap(),
        at(0, AnchorMatch::Matched)
    );
    drop(armed);
    let there = book.toc_position(&book.toc()[0]).unwrap();
    let there = there.unwrap();
    assert!(
        there.anchor.is_matched() && there.position.char_offset.get() > 0,
        "{there:?}"
    );
    // 無い `id` は章の先頭で、見つからないと分かる。空の `#` は章の初め。
    let missing = book.position_for_href("fault-lookup.xhtml", Some("none"));
    assert_eq!(missing.unwrap(), at(0, AnchorMatch::MissingId));
    let empty = book.position_for_href("fault-lookup.xhtml", Some(""));
    assert_eq!(empty.unwrap(), at(0, AnchorMatch::Matched));
    assert_eq!(book.position_for_href("none.xhtml", None).unwrap(), None);

    let book = build();
    let armed = arm("fault-lookup.xhtml", Part::Xhtml, crate::ErrorKind::Corrupt);
    let broken = at(0, AnchorMatch::UnreadableChapter);
    assert_eq!(book.toc_position(&book.toc()[0]).unwrap(), broken);
    drop(armed);
    // 壊れた章は覚えて、読み直さない。
    assert_eq!(book.toc_position(&book.toc()[0]).unwrap(), broken);
}

/// 型の無い注、型のある注、ふつうのリンク、外へのリンクを持つ本。`c3` の `n` は型の無い注で、
/// `c1` の noteref があるので注になる。
fn linked_notes(note: &str) -> Book {
    let page = |body: &str| {
        format!("<html xmlns:epub=\"http://www.idpf.org/2007/ops\"><body>{body}</body></html>")
    };
    BookBuilder::new()
        .title("題")
        .chapter_html(
            "c1.xhtml",
            page(&format!(
                "<p>本文<a epub:type=\"noteref\" href=\"{note}#n\">1</a></p>"
            )),
        )
        .chapter_html(
            "c2.xhtml",
            page(&format!(
                "<p><a href=\"{note}#n\">こちら</a><a href=\"{note}#far\">先</a>\
                 <a href=\"c4.xhtml#typed\">型</a><a href=\"c4.xhtml\">章</a>\
                 <a href=\"c4.xhtml#none\">無</a><a href=\"https://example.com/#x\">外</a></p>"
            )),
        )
        .chapter_html(
            note,
            page("<p id=\"n\">型の無い注の本体。</p><p>間。</p><p id=\"far\">ただの段落。</p>"),
        )
        .chapter_html(
            "c4.xhtml",
            page("<aside epub:type=\"footnote\" id=\"typed\"><p>型のある注。</p></aside>"),
        )
        .build()
        .unwrap()
}

/// 本の中のリンクを組んだページから取り出す。
fn links_of(book: &Book, chapter: usize) -> Vec<LinkTarget> {
    let engine = Engine::builder().system_fonts(false).build();
    let mut session = engine.session(book).unwrap();
    let layout = session
        .layout_chapter(chapter, &LayoutSettings::default())
        .unwrap();
    layout
        .pages
        .iter()
        .flat_map(|page| page.links().iter().map(|link| link.target().clone()))
        .collect()
}

#[test]
fn following_a_link_shows_the_note_that_footnote_for_href_finds() {
    let book = linked_notes("fault-note-follow.xhtml");
    let links = links_of(&book, 1);
    assert_eq!(links.len(), 6, "{links:?}");
    let mut notes = 0;
    for target in &links {
        let action = book.link_action(target).unwrap();
        let LinkTarget::Internal { href, .. } = target else {
            assert_eq!(action, LinkAction::External(target.href()));
            continue;
        };
        // `#` の無いリンクは、注を調べずに章の初めへ進む。
        let note = match href.contains('#') {
            true => crate::notes::footnote_for_href(&book, href).unwrap(),
            false => None,
        };
        match note {
            Some(note) => {
                notes += 1;
                assert_eq!(action, LinkAction::Note(Box::new(note)), "{href}");
            }
            None => {
                let at = book.link_position(target).unwrap().unwrap();
                assert_eq!(action, LinkAction::Jump(at), "{href}");
                assert_eq!(at.anchor.is_matched(), !href.ends_with("#none"), "{href}");
            }
        }
    }
    // 型の無い注は、リンクのある章と行き先の章だけでは注と分からない形。
    assert_eq!(notes, 2);
    let gone = LinkTarget::Internal {
        href: "c9.xhtml#a".into(),
        chapter_index: 9,
    };
    assert_eq!(book.link_action(&gone).unwrap(), LinkAction::Unknown);
}

#[test]
fn a_note_that_cannot_be_looked_for_does_not_stop_the_link() {
    use crate::book::read_fault::{arm, Part};
    let book = linked_notes("fault-note-stop.xhtml");
    let targets = links_of(&book, 1);
    let typed = &targets[2];
    assert!(matches!(book.link_action(typed), Ok(LinkAction::Note(_))));
    book.release_memory();
    // 読み直せる失敗と取り消しは Err で、覚えない。
    for kind in [ErrorKind::Io, ErrorKind::Cancelled] {
        let armed = arm("fault-note-stop.xhtml", Part::Xhtml, kind);
        assert_eq!(book.link_action(typed).unwrap_err().kind(), kind);
        drop(armed);
    }
    assert!(matches!(book.link_action(typed), Ok(LinkAction::Note(_))));
}

#[test]
fn a_broken_chapter_leaves_the_notes_of_the_other_chapters() {
    use crate::book::read_fault::{arm, Part};
    let book = linked_notes("fault-note-broken.xhtml");
    let targets = links_of(&book, 1);
    let _broken = arm("fault-note-broken.xhtml", Part::Xhtml, ErrorKind::Corrupt);
    let ready = book.prepare_links(&CancelToken::new()).unwrap();
    assert!(!ready.truncated);
    let unread: Vec<_> = ready.unread.iter().map(|u| u.chapter_index).collect();
    assert_eq!(unread, [2]);
    assert!(matches!(
        book.link_action(&targets[2]),
        Ok(LinkAction::Note(_))
    ));
    for target in &targets[..2] {
        let at = book.link_position(target).unwrap().unwrap();
        assert_eq!(at.anchor, AnchorMatch::UnreadableChapter);
        assert_eq!(book.link_action(target).unwrap(), LinkAction::Jump(at));
    }
    // 章が欠けた一覧から、全部の注の一覧は返さない。
    let error = crate::notes::footnotes(&book).unwrap_err();
    assert_eq!(error.chapter_index(), Some(2));
}

#[test]
fn preparing_the_links_can_be_stopped_and_spares_the_later_calls_the_reading() {
    use crate::book::read_fault::{arm, Part};
    let book = linked_notes("fault-note-prepare.xhtml");
    let targets = links_of(&book, 1);
    let cancelled = CancelToken::new();
    cancelled.cancel();
    let error = book.prepare_links(&cancelled).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Cancelled);
    let armed = arm("fault-note-prepare.xhtml", Part::Xhtml, ErrorKind::Io);
    let error = book.prepare_links(&CancelToken::new()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Io);
    drop(armed);
    assert!(book
        .prepare_links(&CancelToken::new())
        .unwrap()
        .unread
        .is_empty());
    // 一覧を覚えた後は、ほかの章を読まない。
    let _armed = arm("fault-note-prepare.xhtml", Part::Xhtml, ErrorKind::Io);
    assert!(book
        .prepare_links(&CancelToken::new())
        .unwrap()
        .unread
        .is_empty());
    assert!(matches!(
        book.link_action(&targets[2]),
        Ok(LinkAction::Note(_))
    ));
}

#[test]
fn the_kept_list_of_notes_gives_the_same_notes() {
    let fresh = crate::notes::footnotes(&linked_notes("fault-note-kept.xhtml")).unwrap();
    assert!(!fresh.truncated);
    assert!(fresh.notes.len() > 1 && fresh.notes.iter().all(|note| !note.text.is_empty()));
    let book = linked_notes("fault-note-kept.xhtml");
    book.prepare_links(&CancelToken::new()).unwrap();
    assert_eq!(crate::notes::footnotes(&book).unwrap(), fresh);
    let book = linked_notes("fault-note-kept.xhtml");
    assert_eq!(crate::notes::footnotes(&book).unwrap(), fresh);
    assert_eq!(crate::notes::footnotes(&book).unwrap(), fresh);
}

#[test]
fn the_links_of_the_reading_tree_lead_where_the_book_says() {
    use crate::book::read_fault::{arm, Part};
    let book = || {
        BookBuilder::new()
            .title("題")
            .chapter_html(
                "c1.xhtml",
                "<html><body><p id=\"here\"><a href=\"#here\">同</a><a href=\"#\">空</a>\
                 <a href=\"#none\">無</a><a href=\"fault-tree.xhtml\">章</a>\
                 <a href=\"fault-tree.xhtml#to\">先</a><a href=\"fault-tree.xhtml#none\">無</a>\
                 <a href=\"c9.xhtml#to\">外</a></p></body></html>",
            )
            .chapter_html(
                "fault-tree.xhtml",
                "<html><body><p>前</p><p id=\"to\">後</p></body></html>",
            )
            .build()
            .unwrap()
    };
    for kind in [None, Some(ErrorKind::Corrupt)] {
        let book = book();
        let _armed = kind.map(|kind| arm("fault-tree.xhtml", Part::Xhtml, kind));
        let tree = book.chapter(0).unwrap().accessibility_tree().unwrap();
        let mut links = 0;
        for node in tree.nodes() {
            let Some(link) = node.link() else { continue };
            let (path, fragment) = match link.split_once('#') {
                Some((path, fragment)) => (path, Some(fragment)),
                None => (link, None),
            };
            let there = book.position_for_href(path, fragment).unwrap();
            assert_eq!(node.link_position(), there, "{link}");
            links += 1;
        }
        assert_eq!(links, 7);
    }
}

#[test]
fn releasing_the_memory_of_a_book_lets_go_of_the_places_of_the_ids() {
    let book = linked_notes("fault-note-release.xhtml");
    let parses = || {
        book.anchors
            .parses
            .load(std::sync::atomic::Ordering::Relaxed)
    };
    for _ in 0..2 {
        assert!(book
            .position_for_href("c4.xhtml", Some("typed"))
            .unwrap()
            .is_some());
    }
    assert_eq!(parses(), 1);
    book.release_memory();
    assert!(book
        .position_for_href("c4.xhtml", Some("typed"))
        .unwrap()
        .is_some());
    assert_eq!(parses(), 2);
}

#[test]
fn a_page_of_no_book_tells_where_its_links_lead() {
    let engine = Engine::builder().system_fonts(false).build();
    let html = "<p><a href=\"#to\">先へ</a><a href=\"#none\">無</a><a href=\"#\">初め</a>\
                <a href=\"https://example.com/\">外</a></p><p id=\"to\">行き先</p>";
    let layout = engine
        .layout_html(html, &LayoutSettings::default())
        .unwrap();
    let found: Vec<_> = layout
        .page
        .links()
        .iter()
        .map(|link| {
            layout.link_position(link.target()).map(|at| {
                assert_eq!(at.position.chapter_index, ChapterRange::DETACHED);
                (at.position.char_offset.get(), at.anchor)
            })
        })
        .collect();
    let [Some((to, AnchorMatch::Matched)), Some((0, AnchorMatch::MissingId)), Some((0, AnchorMatch::Matched)), None] =
        found[..]
    else {
        panic!("{found:?}");
    };
    assert!(to > 0);
}

/// 注が一覧の上限を超える本は、打ち切ったことを返す。
#[test]
fn a_list_of_notes_cut_at_the_limit_says_so() {
    let typed = |count: usize| {
        let asides: String = (0..count)
            .map(|i| format!("<aside epub:type=\"footnote\" id=\"n{i}\"><p>注</p></aside>"))
            .collect();
        format!("<html xmlns:epub=\"http://www.idpf.org/2007/ops\"><body>{asides}</body></html>")
    };
    for (counts, truncated) in [
        (&[10_000][..], false),
        (&[10_001], true),
        (&[10_000, 1], true),
    ] {
        let mut builder = BookBuilder::new().title("題");
        for (i, &count) in counts.iter().enumerate() {
            builder = builder.chapter_html(format!("c{i}.xhtml"), typed(count));
        }
        let book = builder.build().unwrap();
        let fresh = crate::notes::footnotes(&book).unwrap();
        assert_eq!((fresh.notes.len(), fresh.truncated), (10_000, truncated));
        // 覚えた一覧も同じことを返す。
        assert_eq!(crate::notes::footnotes(&book).unwrap(), fresh);
        let ready = book.prepare_links(&CancelToken::new()).unwrap();
        assert_eq!(ready.truncated, truncated);
    }
}

/// 参照が一覧の上限を超える本は、打ち切ったことを返す。
#[test]
fn a_list_of_note_references_cut_at_the_limit_says_so() {
    for (count, truncated) in [(10_000, false), (10_001, true)] {
        let references = "<a epub:type=\"noteref\" href=\"#n\">1</a>あ".repeat(count);
        let book = BookBuilder::new()
            .title("題")
            .chapter_html(
                "c.xhtml",
                format!(
                    "<html xmlns:epub=\"http://www.idpf.org/2007/ops\"><body><p>{references}</p>\
                     <aside epub:type=\"footnote\" id=\"n\"><p>注</p></aside></body></html>"
                ),
            )
            .build()
            .unwrap();
        let found = crate::notes::note_references(&book).unwrap();
        assert_eq!(
            (found.references.len(), found.truncated),
            (10_000, truncated)
        );
    }
}

/// 注の一覧が切れた本でも、切れた所より後ろの章を読み、読めない章を知らせて、`id` の表を残す。
#[test]
fn a_cut_list_of_notes_still_reads_the_later_chapters() {
    use crate::book::read_fault::{arm, Part};
    let asides: String = (0..10_001)
        .map(|i| format!("<aside epub:type=\"footnote\" id=\"n{i}\"><p>注</p></aside>"))
        .collect();
    let page = |body: &str| {
        format!("<html xmlns:epub=\"http://www.idpf.org/2007/ops\"><body>{body}</body></html>")
    };
    let book = BookBuilder::new()
        .title("題")
        .chapter_html(
            "c0.xhtml",
            page(&format!("<p><a href=\"c2.xhtml#to\">先へ</a></p>{asides}")),
        )
        .chapter_html("fault-past-the-cut.xhtml", page("<p>欠</p>"))
        .chapter_html("c2.xhtml", page("<p>前</p><p id=\"to\">行き先</p>"))
        .build()
        .unwrap();
    let targets = links_of(&book, 0);
    let _broken = arm("fault-past-the-cut.xhtml", Part::Xhtml, ErrorKind::Corrupt);
    let ready = book.prepare_links(&CancelToken::new()).unwrap();
    assert!(ready.truncated);
    let unread: Vec<_> = ready.unread.iter().map(|u| u.chapter_index).collect();
    assert_eq!(unread, [1]);
    let parses = || {
        book.anchors
            .parses
            .load(std::sync::atomic::Ordering::Relaxed)
    };
    let before = parses();
    let at = book.link_position(&targets[0]).unwrap().unwrap();
    assert_eq!(
        (at.position.chapter_index, at.anchor),
        (2, AnchorMatch::Matched)
    );
    assert_eq!(parses(), before);
    let error = crate::notes::footnotes(&book).unwrap_err();
    assert_eq!(error.chapter_index(), Some(1));
}

/// 一覧を作る 2 度目の読みで読めなくなった章は、読めない章として知らせ、表もそろえる。
#[test]
fn a_chapter_lost_between_the_two_readings_counts_as_unread() {
    use crate::book::read_fault::{arm_after, Part};
    let book = linked_notes("fault-note-lost.xhtml");
    let targets = links_of(&book, 1);
    let _broken = arm_after("fault-note-lost.xhtml", Part::Xhtml, ErrorKind::Corrupt, 1);
    let ready = book.prepare_links(&CancelToken::new()).unwrap();
    let unread: Vec<_> = ready.unread.iter().map(|u| u.chapter_index).collect();
    assert_eq!(unread, [2]);
    let at = book.link_position(&targets[0]).unwrap().unwrap();
    assert_eq!(at.anchor, AnchorMatch::UnreadableChapter);
}
