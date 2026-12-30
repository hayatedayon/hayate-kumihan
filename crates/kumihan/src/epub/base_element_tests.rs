//! 章の `<base href>`。

use crate::display::DisplayItem;
use crate::html::{parse_chapter, prepare, style_refs_prepared, Base, Inline, ParsedChapter};
use crate::{Book, CharOffset, Engine, LayoutSettings};
use std::io::Write;

const INDIC: &[u8] = include_bytes!("../../tests/fonts/HayateTestIndic.ttf");

const CHAPTER: &str = "OEBPS/text/c.xhtml";

/// `OEBPS/text/c.xhtml` の 1 章に、`files` を足した EPUB。
fn epub(chapter: &str, files: &[(&str, &[u8])]) -> Book {
    epub_with(chapter, files, "")
}

/// [`epub`] の、OPF の `<metadata>` に `metadata` を足す版。
fn epub_with(chapter: &str, files: &[(&str, &[u8])], metadata: &str) -> Book {
    let mut manifest = String::new();
    for (i, (name, _)) in files.iter().enumerate() {
        let media = if name.ends_with(".css") {
            "text/css"
        } else if name.ends_with(".png") {
            "image/png"
        } else if name.ends_with("nav.xhtml") {
            "application/xhtml+xml\" properties=\"nav"
        } else if name.ends_with(".ncx") {
            "application/x-dtbncx+xml"
        } else {
            "font/ttf"
        };
        let href = name.strip_prefix("OEBPS/").unwrap();
        manifest.push_str(&format!(
            "<item id=\"f{i}\" href=\"{href}\" media-type=\"{media}\"/>"
        ));
    }
    let opf = format!(
        "<?xml version=\"1.0\"?><package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\" \
         unique-identifier=\"u\"><metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\
         <dc:identifier id=\"u\">x</dc:identifier><dc:title>t</dc:title>{metadata}</metadata>\
         <manifest><item id=\"c\" href=\"text/c.xhtml\" media-type=\"application/xhtml+xml\"/>\
         {manifest}</manifest><spine><itemref idref=\"c\"/></spine></package>"
    );
    let container = "<?xml version=\"1.0\"?><container version=\"1.0\" \
         xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\"><rootfiles>\
         <rootfile full-path=\"OEBPS/content.opf\" \
         media-type=\"application/oebps-package+xml\"/></rootfiles></container>";
    let own = [
        ("META-INF/container.xml", container.as_bytes()),
        ("OEBPS/content.opf", opf.as_bytes()),
        (CHAPTER, chapter.as_bytes()),
    ];
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let entry = zip::write::SimpleFileOptions::default();
    for (name, bytes) in own.iter().chain(files) {
        zip.start_file(*name, entry).unwrap();
        zip.write_all(bytes).unwrap();
    }
    let bytes = zip.finish().unwrap().into_inner();
    crate::OpenOptions::default()
        .open_bytes(&bytes, crate::formats::Format::Epub)
        .unwrap()
}

fn page(head: &str, body: &str) -> String {
    format!("<html><head>{head}</head><body>{body}</body></html>")
}

fn base(href: &str) -> String {
    format!("<base href=\"{href}\"/>")
}

/// 画像の参照と、本の外かの印。
fn pictures(parsed: &ParsedChapter) -> Vec<(String, bool)> {
    let inlines = parsed.blocks.iter().flat_map(|b| &b.inlines);
    inlines
        .filter_map(|inline| match inline {
            Inline::Image { src, outside, .. } => Some((src.to_string(), *outside)),
            _ => None,
        })
        .collect()
}

/// リンクの行き先。同じ行き先が続く分は 1 つ。
fn links(parsed: &ParsedChapter) -> Vec<String> {
    let inlines = parsed.blocks.iter().flat_map(|b| &b.inlines);
    let mut links: Vec<String> = inlines
        .filter_map(|inline| match inline {
            Inline::Text { ctx, .. } => ctx.link.as_deref().map(str::to_string),
            _ => None,
        })
        .collect();
    links.dedup();
    links
}

const BODY: &str = "<p><img src=\"a.png\"/><a href=\"n.xhtml#x\">L</a> \
     <a href=\"#y\">H</a></p><p><picture><source srcset=\"s.png\"/><img src=\"b.png\"/></picture>\
     <img srcset=\"w.png 1x\"/></p><video poster=\"p.png\"></video>";

#[test]
fn pictures_and_links_start_from_the_base() {
    let parsed = parse_chapter(&page(&base("../images/"), BODY), CHAPTER);
    let inside = |name: &str| (format!("OEBPS/images/{name}"), false);
    assert_eq!(
        pictures(&parsed),
        ["a.png", "s.png", "w.png", "p.png"].map(inside)
    );
    // `#` だけのリンクは、同じ章の中を指す。
    assert_eq!(
        links(&parsed),
        ["OEBPS/images/n.xhtml#x", "OEBPS/text/c.xhtml#y"]
    );
}

#[test]
fn a_base_outside_the_book_makes_relative_references_urls() {
    let parsed = parse_chapter(&page(&base("https://example.com/d/p.html"), BODY), CHAPTER);
    let outside = |name: &str| (format!("https://example.com/d/{name}"), true);
    assert_eq!(
        pictures(&parsed),
        ["a.png", "s.png", "w.png", "p.png"].map(outside)
    );
    assert_eq!(
        links(&parsed),
        ["https://example.com/d/n.xhtml#x", "OEBPS/text/c.xhtml#y"]
    );
}

#[test]
fn a_base_above_the_root_stays_in_the_book() {
    let parsed = parse_chapter(
        &page(&base("../../../../images/"), "<p><img src=\"a.png\"/></p>"),
        CHAPTER,
    );
    assert_eq!(pictures(&parsed), [("images/a.png".to_string(), false)]);
}

#[test]
fn only_the_first_base_with_an_href_in_the_document_counts() {
    let body = "<p><img src=\"a.png\"/></p><base href=\"/c/\"/>";
    for (head, folder) in [
        (
            "<base target=\"_top\"/><base href=\"/a/\"/><base href=\"/b/\"/>",
            "a",
        ),
        ("", "c"),
    ] {
        let parsed = parse_chapter(&page(head, body), CHAPTER);
        assert_eq!(pictures(&parsed), [(format!("{folder}/a.png"), false)]);
    }
}

#[test]
fn the_url_of_a_style_attribute_starts_from_the_base() {
    let parsed = parse_chapter(
        &page(
            &base("../images/"),
            "<p style=\"background-image: url('m.png')\">A</p>",
        ),
        CHAPTER,
    );
    let style = parsed.elems.get(parsed.blocks[0].elem).style();
    assert_eq!(
        style,
        Some("background-image: url(\"/OEBPS/text/../images/m.png\")")
    );
}

#[test]
fn the_base_does_not_move_positions() {
    let body = "<p>いろは<a href=\"#y\">に</a></p><p id=\"y\">ほへと</p>";
    let plain = epub(&page("", body), &[]);
    let based = epub(&page(&base("../images/"), body), &[]);
    assert_eq!(
        parse_chapter(&page("", body), CHAPTER).plain_text,
        parse_chapter(&page(&base("../x/"), body), CHAPTER).plain_text
    );
    let (plain, based) = (plain.chapter_cfi(0).unwrap(), based.chapter_cfi(0).unwrap());
    for at in 0..7 {
        let cfi = plain.cfi_for(CharOffset::new(at)).unwrap();
        assert!(cfi.is_some());
        assert_eq!(cfi, based.cfi_for(CharOffset::new(at)).unwrap());
    }
}

#[test]
fn an_accessibility_link_starts_from_the_base() {
    let book = epub(
        &page(&base("../images/"), "<p><a href=\"n.xhtml\">L</a></p>"),
        &[],
    );
    let tree = crate::assist::accessibility_tree(&book, 0).unwrap();
    let found: Vec<&str> = tree.nodes().filter_map(|node| node.link()).collect();
    assert_eq!(found, ["OEBPS/images/n.xhtml"]);
}

/// 章を組んで、本の字体で描いた字があるか。
fn draws_a_book_font(book: Book) -> bool {
    let engine = Engine::builder().system_fonts(false).build();
    let mut session = engine.session(book).unwrap();
    let pages = session.layout(&LayoutSettings::default()).unwrap().pages;
    let state = engine.fonts.lock();
    let glyphs = pages.iter().flat_map(|page| &page.items);
    glyphs
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) => state.system.db().face(g.font_id.0),
            _ => None,
        })
        .any(crate::fonts::is_book_face)
}

const FACE: &str = "@font-face { font-family: Bk; src: url(i.ttf); }";
const RULE: &str = "p { font-family: Bk }";
/// 章が自分の CSS を持つようにする。持たない章には、本全体の CSS が当たる。
const OWN: &str = "<style>b { color: red }</style>";

#[test]
fn style_sheets_and_their_fonts_start_from_the_base() {
    let body = "<p>ก</p>";
    let sheet = format!("{FACE}{RULE}");
    let linked: [(&str, &[u8]); 2] = [
        ("OEBPS/shared/s.css", sheet.as_bytes()),
        ("OEBPS/shared/i.ttf", INDIC),
    ];
    let font: [(&str, &[u8]); 1] = [("OEBPS/shared/i.ttf", INDIC)];
    // `<base>` が無ければ、どれも章の隣に無い。
    for (head, files) in [
        (
            format!("{OWN}<link rel=\"stylesheet\" href=\"s.css\"/>"),
            &linked[..],
        ),
        (
            format!("{OWN}<style>@import \"s.css\";</style>"),
            &linked[..],
        ),
        (
            format!("{OWN}<style>@import url(s.css);</style>"),
            &linked[..],
        ),
        (format!("<style>{FACE}{RULE}</style>"), &font[..]),
    ] {
        let with = format!("{}{head}", base("../shared/"));
        assert!(draws_a_book_font(epub(&page(&with, body), files)), "{head}");
        assert!(
            !draws_a_book_font(epub(&page(&head, body), files)),
            "{head}"
        );
    }
}

#[test]
fn the_urls_of_a_linked_sheet_start_from_the_sheet() {
    let sheet = "@font-face { font-family: Bk; src: url(i.ttf); }";
    let files: [(&str, &[u8]); 2] = [
        ("OEBPS/styles/s.css", sheet.as_bytes()),
        ("OEBPS/styles/i.ttf", INDIC),
    ];
    let head = format!(
        "{}<link rel=\"stylesheet\" href=\"/OEBPS/styles/s.css\"/>",
        base("../images/")
    );
    let chapter = page(&head, "<p style=\"font-family: Bk\">ก</p>");
    assert!(draws_a_book_font(epub(&chapter, &files)));
}

#[test]
fn a_sheet_under_a_base_outside_the_book_is_not_read() {
    let sheet = format!("{FACE}{RULE}");
    let files: [(&str, &[u8]); 2] = [
        ("OEBPS/text/s.css", sheet.as_bytes()),
        ("OEBPS/text/i.ttf", INDIC),
    ];
    let head = format!("{OWN}<link rel=\"stylesheet\" href=\"s.css\"/>");
    assert!(draws_a_book_font(epub(&page(&head, "<p>ก</p>"), &files)));
    let with = format!("{}{head}", base("https://example.com/"));
    assert!(!draws_a_book_font(epub(&page(&with, "<p>ก</p>"), &files)));
}

#[cfg(feature = "web")]
#[test]
fn a_single_html_document_uses_a_base_outside_only_for_links() {
    let html = page(&base("https://example.com/d/"), BODY);
    let book = crate::formats::parse_html_book(&html, "t").unwrap();
    let chapter = &book.chapters[0];
    let parsed = parse_chapter(&chapter.xhtml, &chapter.href);
    assert!(
        pictures(&parsed).iter().all(|(_, outside)| !outside),
        "{:?}",
        pictures(&parsed)
    );
    assert_eq!(
        links(&parsed),
        ["https://example.com/d/n.xhtml#x", "index.html#y"]
    );
}

#[cfg(feature = "web")]
#[test]
fn a_single_html_document_keeps_a_base_inside() {
    let html = page(&base("assets/"), "<p><img src=\"a.png\"/></p>");
    let book = crate::formats::parse_html_book(&html, "t").unwrap();
    let chapter = &book.chapters[0];
    let parsed = parse_chapter(&chapter.xhtml, &chapter.href);
    assert_eq!(pictures(&parsed), [("assets/a.png".to_string(), false)]);
}

/// 大文字と接頭辞つきの `<base>` も、画像・リンク・`<link>`・`<style>` で同じ土台になる。
#[test]
fn a_base_written_in_capitals_or_with_a_prefix_is_the_same_base_everywhere() {
    let sheet = format!("{FACE}{RULE}");
    let files: [(&str, &[u8]); 2] = [
        ("OEBPS/shared/s.css", sheet.as_bytes()),
        ("OEBPS/shared/i.ttf", INDIC),
    ];
    for base in [
        "<BASE HREF=\"../shared/\"/>",
        "<h:base href=\"../shared/\"/>",
    ] {
        for sheets in [
            "<link rel=\"stylesheet\" href=\"s.css\"/>",
            "<style>@import \"s.css\";</style>",
        ] {
            let head = format!("{base}{OWN}{sheets}");
            let body = "<p>ก<img src=\"a.png\"/><a href=\"n.xhtml\">L</a></p>";
            let chapter = page(&head, body);
            let parsed = parse_chapter(&chapter, CHAPTER);
            assert_eq!(
                pictures(&parsed),
                [("OEBPS/shared/a.png".to_string(), false)],
                "{base}"
            );
            assert_eq!(links(&parsed), ["OEBPS/shared/n.xhtml"], "{base}");
            assert!(draws_a_book_font(epub(&chapter, &files)), "{base} {sheets}");
        }
    }
}

#[test]
fn a_deferred_picture_and_media_sources_start_from_the_base() {
    let body = "<p><img src=\"data:image/gif;base64,R0lGODlh\" data-src=\"d.png\"/></p>\
         <audio src=\"a.mp3\"><p>A</p></audio><video src=\"v.mp4\"><p>V</p></video>";
    let chapter = page(&base("../media/"), body);
    let deferred: Vec<String> = parse_chapter(&chapter, CHAPTER)
        .blocks
        .iter()
        .flat_map(|b| &b.inlines)
        .filter_map(|inline| match inline {
            Inline::Image { deferred, .. } => deferred.as_deref().map(str::to_string),
            _ => None,
        })
        .collect();
    assert_eq!(deferred, ["OEBPS/media/d.png"]);
    let book = epub(&chapter, &[]);
    let tree = crate::assist::accessibility_tree(&book, 0).unwrap();
    let sources: Vec<&str> = tree.nodes().filter_map(|n| n.media_source()).collect();
    assert_eq!(sources, ["OEBPS/media/a.mp3", "OEBPS/media/v.mp4"]);
}

#[test]
fn the_picture_of_a_fixed_layout_page_starts_from_the_base() {
    let png: &[u8] = b"\x89PNG\r\n\x1a\n";
    let chapter = page(&base("../images/"), "<p><img src=\"a.png\"/></p>");
    let book = epub_with(
        &chapter,
        &[("OEBPS/images/a.png", png)],
        "<meta property=\"rendition:layout\">pre-paginated</meta>",
    );
    let image = book.fixed_layout_pages()[0].image.as_ref().unwrap();
    assert_eq!(image.href, "OEBPS/images/a.png");
}

#[test]
fn a_table_of_contents_starts_from_the_base_of_its_document() {
    let nav = page(
        &base("text/"),
        "<nav xmlns:epub=\"http://www.idpf.org/2007/ops\" epub:type=\"toc\">\
         <ol><li><a href=\"c.xhtml\">One</a></li></ol></nav>",
    );
    let chapter = page("", "<p>A</p>");
    let book = epub(&chapter, &[("OEBPS/nav.xhtml", nav.as_bytes())]);
    assert_eq!(book.toc()[0].href, CHAPTER);
    // NCX は HTML でないので、`base` の名前の要素があっても使わない。
    let ncx = "<ncx><head><base href=\"elsewhere/\"/></head><navMap><navPoint><navLabel>\
         <text>One</text></navLabel><content src=\"text/c.xhtml\"/></navPoint></navMap></ncx>";
    let book = epub(&chapter, &[("OEBPS/toc.ncx", ncx.as_bytes())]);
    assert_eq!(book.toc()[0].href, CHAPTER);
}

/// 保存した頁の本の外を指す `<base>` は、`<head>` の `<style>` の参照も書き換えない。
#[cfg(feature = "web")]
#[test]
fn a_saved_page_keeps_the_urls_of_its_style_under_a_base_outside() {
    let html = page(
        &format!(
            "{}<style>@import \"m.css\"; @font-face {{ font-family: Bk; src: url(i.ttf) }} \
             body {{ background-image: url(bg.png) }}</style>",
            base("https://example.com/d/")
        ),
        "<p><a href=\"n.html\">L</a><a href=n2.html>M</a><img src=\"a.png\"/></p>\
         <base href=\"https://example.com/e/\"/>",
    );
    let mhtml = format!(
        "MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=\"b\"\r\n\r\n\
         --b\r\nContent-Type: text/html; charset=utf-8\r\n\r\n{html}\r\n--b--\r\n"
    );
    let saved = crate::OpenOptions::default()
        .open_bytes(mhtml.as_bytes(), crate::formats::Format::Mhtml)
        .unwrap();
    let single = crate::formats::parse_html_book(&html, "t").unwrap();
    for (css, chapter) in [
        (single.css.as_str(), &single.chapters[0]),
        (saved.book_css(), &saved.chapters[0]),
    ] {
        for kept in ["@import \"m.css\"", "url(i.ttf)", "url(bg.png)"] {
            assert!(css.contains(kept), "{css}");
        }
        let parsed = parse_chapter(&chapter.xhtml, &chapter.href);
        assert_eq!(pictures(&parsed), [("a.png".to_string(), false)]);
        assert_eq!(
            links(&parsed),
            [
                "https://example.com/d/n.html",
                "https://example.com/d/n2.html"
            ]
        );
        assert!(!chapter.xhtml.contains("<base"), "{}", chapter.xhtml);
    }
}

fn over_limit(book: &Book) -> bool {
    let kind = crate::BookWarningKind::LimitReached(crate::Limit::BaseReferences);
    book.warnings().iter().any(|warning| warning.kind == kind)
}

/// 長さの上限を超える土台は、書いていないのと同じに読んで知らせる。
#[test]
fn a_base_longer_than_the_limit_is_not_used() {
    let long = format!("{}/", "d".repeat(1100));
    let chapter = page(&base(&long), BODY);
    let book = epub(&chapter, &[]);
    assert!(over_limit(&book));
    let parsed = parse_chapter(&chapter, CHAPTER);
    assert_eq!(pictures(&parsed)[0].0, "OEBPS/text/a.png");
    assert!(!over_limit(&epub(&page(&base("d/"), BODY), &[])));
}

/// 本文の参照が上限より多く増える章は、どの読み方でも土台を使わない。
#[test]
fn a_chapter_past_the_limit_reads_the_same_in_every_way() {
    let long = format!("{}/", "d".repeat(1000));
    for (count, used) in [(100, true), (3000, false)] {
        let body = format!("<p>{}</p>", "<a href=\"n.xhtml\">L</a> ".repeat(count));
        let chapter = page(&base(&long), &body);
        let target = if used {
            format!("OEBPS/text/{long}n.xhtml")
        } else {
            "OEBPS/text/n.xhtml".to_string()
        };
        let parsed = parse_chapter(&chapter, CHAPTER);
        assert_eq!(links(&parsed), std::slice::from_ref(&target));
        let tree = crate::assist::accessibility_tree(&epub(&chapter, &[]), 0).unwrap();
        assert!(tree.nodes().filter_map(|n| n.link()).all(|l| l == target));
        let full = parsed.elems.base.as_deref();
        assert_eq!(
            Base::of_chapter(CHAPTER, &chapter).as_ref(),
            full,
            "{count}"
        );
        assert_eq!(full == Some(&Base::LeftOut), !used);
    }
}

/// 短い参照を並べても、書き換えた結果は「元の長さ + 1 MiB」に収まる。
#[test]
fn rewritten_references_grow_within_the_limit() {
    let long = format!("{}/", "d".repeat(1000));
    let limit = |source: &str| 2 * source.len() + (1 << 20);
    let style = format!("<style>{}</style>", "p{background:url(a)}".repeat(3000));
    let chapter = page(&format!("{}{style}", base(&long)), "<p>A</p>");
    let book = epub(&chapter, &[]);
    assert!(over_limit(&book));
    assert!(book.chapter(0).unwrap().css().unwrap().unwrap().len() <= limit(&chapter));

    let attributes = "<p style=\"background:url(a)\"><img src=\"a\"/></p>".repeat(3000);
    let chapter = page(&base(&long), &attributes);
    let parsed = parse_chapter(&chapter, CHAPTER);
    assert!(pictures(&parsed).iter().map(|p| p.0.len()).sum::<usize>() <= limit(&chapter));

    let items = "<li><a href=\"c.xhtml\">x</a></li>".repeat(2000);
    let nav = page(
        &base(&long),
        &format!(
            "<nav xmlns:epub=\"http://www.idpf.org/2007/ops\" epub:type=\"toc\"><ol>{items}</ol></nav>"
        ),
    );
    let book = epub(
        &page("", "<p>A</p>"),
        &[("OEBPS/nav.xhtml", nav.as_bytes())],
    );
    assert!(over_limit(&book));
    let total: usize = book.toc().iter().map(|entry| entry.href.len()).sum();
    assert!(total <= limit(&nav), "{total}");
}

#[cfg(feature = "web")]
#[test]
fn a_single_html_document_grows_within_the_limit() {
    let long = format!("https://example.com/{}/", "d".repeat(980));
    let html = page(
        &base(&long),
        &format!("<p>{}</p>", "<a href=a>x</a>".repeat(3000)),
    );
    let book = crate::formats::parse_html_book(&html, "t").unwrap();
    assert!(book.chapters[0].xhtml.len() <= 2 * html.len() + (1 << 20) + 1024);
    let kind = crate::BookWarningKind::LimitReached(crate::Limit::BaseReferences);
    assert!(book.warnings.iter().any(|warning| warning.kind == kind));
}

/// 土台の制御文字は除き、制御文字のある参照は書き換えない。
#[test]
fn control_characters_are_not_copied_into_references() {
    let parsed = parse_chapter(
        &page(&base("d&#12;/"), "<p><img src=\"a.png\"/></p>"),
        CHAPTER,
    );
    assert_eq!(pictures(&parsed)[0].0, "OEBPS/text/d/a.png");
    let base = Base::new(CHAPTER, "d/").unwrap();
    assert_eq!(base.attribute("src", "a\nb", false), "a\nb");
}

/// 参照より後ろに書いた `<base>` も、前の参照に当たる。
#[test]
fn a_base_written_after_references_applies_to_them() {
    let body = format!(
        "<p><img src=\"a.png\"/></p>{}<p><img src=\"b.png\"/></p>",
        base("d/")
    );
    let parsed = parse_chapter(&page("", &body), CHAPTER);
    let found: Vec<String> = pictures(&parsed).into_iter().map(|p| p.0).collect();
    assert_eq!(found, ["OEBPS/text/d/a.png", "OEBPS/text/d/b.png"]);
}

/// 本の外を指す目次の文書の `<base>` は、項目を外の URL の項目にする。
#[test]
fn a_table_of_contents_under_a_base_outside_names_urls() {
    let entries = |head: &str, href: &str| {
        let nav = page(
            head,
            &format!(
                "<nav xmlns:epub=\"http://www.idpf.org/2007/ops\" epub:type=\"toc\">\
                 <ol><li><a href=\"{href}\">One</a></li></ol></nav>"
            ),
        );
        let book = epub(
            &page("", "<p>A</p>"),
            &[("OEBPS/nav.xhtml", nav.as_bytes())],
        );
        let entries: Vec<_> = book
            .toc()
            .iter()
            .map(|e| (e.href.clone(), e.chapter_index))
            .collect();
        (entries, book.warnings().len())
    };
    let written = entries("", "https://example.com/d/c.xhtml");
    assert_eq!(entries(&base("https://example.com/d/"), "c.xhtml"), written);
}

/// 固定レイアウトの頁の画像は、本の外を指す参照を飛ばす。
#[test]
fn the_picture_of_a_fixed_layout_page_is_one_in_the_book() {
    let png: &[u8] = b"\x89PNG\r\n\x1a\n";
    let chapter = page(
        "",
        "<p><img src=\"https://example.com/x.png\"/><img src=\"../images/a.png\"/></p>",
    );
    let book = epub_with(
        &chapter,
        &[("OEBPS/images/a.png", png)],
        "<meta property=\"rendition:layout\">pre-paginated</meta>",
    );
    let image = book.fixed_layout_pages()[0].image.as_ref().unwrap();
    assert_eq!(image.href, "OEBPS/images/a.png");
}

/// 保存した頁の `<base>` が本の中を指していても、保存した画像は引ける。
#[cfg(feature = "web")]
#[test]
fn a_saved_picture_is_found_under_a_base() {
    for href in ["/d/", "https://example.com/d/"] {
        let html = page(
            &base(href),
            "<p><img src=\"https://example.com/d/a.png\"/></p>",
        );
        let mhtml = format!(
            "MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=\"b\"\r\n\r\n\
             --b\r\nContent-Type: text/html; charset=utf-8\r\n\r\n{html}\r\n--b\r\n\
             Content-Type: image/png\r\nContent-Location: https://example.com/d/a.png\r\n\r\n\
             x\r\n--b--\r\n"
        );
        let book = crate::OpenOptions::default()
            .open_bytes(mhtml.as_bytes(), crate::formats::Format::Mhtml)
            .unwrap();
        let chapter = &book.chapters[0];
        let parsed = parse_chapter(&chapter.xhtml, &chapter.href);
        assert_eq!(pictures(&parsed), [("a.png".to_string(), false)], "{href}");
    }
}

/// 本文のどのタグに書いた `style` も数え、解析の後の要素の表は「元の長さ + 1 MiB」を超えて増えない。
#[test]
fn every_style_attribute_of_the_text_is_within_the_limit() {
    let long = format!("{}/", "d".repeat(1000));
    let imports = "@import 'a';".repeat(600);
    let urls = "a:url(a);".repeat(600);
    for element in [
        format!("<p style=\"{imports}\">x</p>"),
        format!("<p><link style=\"{urls}\"/>x</p>"),
        format!("<p><q>x</q style=\"{urls}\"></p>"),
    ] {
        let body = element.repeat(100);
        let chapter = page(&base(&long), &body);
        let with = parse_chapter(&chapter, CHAPTER);
        let without = parse_chapter(&page("", &body), CHAPTER);
        let added = with
            .elems
            .heap_bytes()
            .saturating_sub(without.elems.heap_bytes());
        assert!(added <= chapter.len() + (1 << 20), "{added} {element:.60}");
        // 行が残らないタグの `style` の `url()` も数える。`@import` は書き換えないので数えない。
        let left_out = with.elems.base.as_deref() == Some(&Base::LeftOut);
        assert_eq!(left_out, element.contains("url("), "{element:.60}");
    }
}

/// いろいろな属性を混ぜた章を全部書き換えても、増える量は数えた量を超えない。
#[test]
fn rewriting_adds_no_more_than_what_is_counted() {
    let folder = format!("{}/", "d".repeat(100));
    let body = "<p style='background:url(a)' data-src=\"z\"><a href=\"n.xhtml#f\">L</a>\
         <img src=\"a.png\" srcset=\"b.png 1x, c.png 2x\"/></p>\
         <p style=\"a:URL(&quot;b&quot;);b:url('c\\\"d');@import 'e'\"><q>x</q></p>\
         <video poster=\"p.png\" src=\"v.mp4\"></video><p><img data-src=\"l.png\"/></p>"
        .repeat(20);
    let chapter = page(&base(&folder), &body);
    let with = parse_chapter(&chapter, CHAPTER);
    let without = parse_chapter(&page("", &body), CHAPTER);
    assert_ne!(with.elems.base.as_deref(), Some(&Base::LeftOut));
    let (refs, styles) = crate::html::references(&chapter);
    let plain = folder.len() + "/OEBPS/text/".len() + 2;
    let counted = refs * plain + styles * 2 * plain + body.len();
    let size = |parsed: &ParsedChapter| {
        parsed.elems.heap_bytes()
            + links(parsed).iter().map(String::len).sum::<usize>()
            + pictures(parsed).iter().map(|p| p.0.len()).sum::<usize>()
    };
    let added = size(&with).saturating_sub(size(&without));
    assert!(added > 0 && added <= counted, "{added} {counted}");
}

/// 本文の参照が上限より多く増える章は、本を開くときに知らせ、`<style>` にも土台を当てない。
#[test]
fn a_chapter_that_leaves_out_its_base_leaves_it_out_of_its_sheets_too() {
    let long = format!("{}/", "d".repeat(1000));
    let head = format!(
        "{}<style>p {{ background: url(a.png) }}</style>",
        base(&long)
    );
    let body = "<img src=\"a\"/>".repeat(3000);
    let book = epub(&page(&head, &body), &[]);
    assert!(over_limit(&book));
    let css = book.chapter(0).unwrap().css().unwrap().unwrap();
    assert!(css.contains("url(a.png)"));
}

/// `data:` の字体は、土台を使わない章でも、使う章と同じに読む。
#[test]
fn a_data_font_is_read_the_same_with_and_without_the_base() {
    let face = format!(
        "@font-face {{ font-family: Bk; src: url({}); }}{RULE}",
        super::style_font_tests::data_url(INDIC)
    );
    let long = format!("{}/", "d".repeat(1000));
    for images in [1, 3000] {
        let body = format!("<p>ก</p>{}", "<img src=\"a\"/>".repeat(images));
        let head = format!("{}<style>{face}</style>", base(&long));
        let book = epub(&page(&head, &body), &[]);
        assert_eq!(over_limit(&book), images > 1);
        assert!(draws_a_book_font(book), "{images}");
    }
}

/// 行内の `svg`・`math` の中の `base` は、どの読み方でも土台にしない。後ろの本物の `<base>` を使う。
#[test]
fn a_base_inside_svg_or_math_is_not_the_base() {
    for foreign in ["svg", "math"] {
        let inner = format!("<{foreign}><base href=\"x/\"/></{foreign}>");
        let without = page("", &format!("{inner}<p><img src=\"a.png\"/></p>"));
        assert_eq!(Base::of_chapter(CHAPTER, &without), None, "{foreign}");
        let parsed = parse_chapter(&without, CHAPTER);
        assert_eq!(pictures(&parsed).last().unwrap().0, "OEBPS/text/a.png");

        let with = page(
            "",
            &format!("{inner}<base href=\"y/\"/><p><img src=\"a.png\"/></p>"),
        );
        assert_eq!(
            Base::of_chapter(CHAPTER, &with),
            Some(Base::Inside("/OEBPS/text/y/".into())),
            "{foreign}"
        );
        let parsed = parse_chapter(&with, CHAPTER);
        assert_eq!(pictures(&parsed).last().unwrap().0, "OEBPS/text/y/a.png");

        // シートも章の場所から引く。
        let head = "<link rel=\"stylesheet\" href=\"s.css\"/>";
        let sheet = format!("{FACE}{RULE}");
        let files: [(&str, &[u8]); 2] = [
            ("OEBPS/text/s.css", sheet.as_bytes()),
            ("OEBPS/text/i.ttf", INDIC),
        ];
        let body = format!("{inner}<p>ก</p>");
        assert!(
            draws_a_book_font(epub(&page(head, &body), &files)),
            "{foreign}"
        );
    }
}

/// `head` や `title` の中の `svg`・`math` も同じで、本文の読みと [`Base::find`] が同じ土台を選ぶ。
#[test]
fn a_base_inside_svg_or_math_in_the_head_is_not_the_base() {
    for foreign in ["svg", "math"] {
        let inner = format!("<{foreign}><base href=\"x/\"/></{foreign}>");
        for head in [inner.clone(), format!("<title>{inner}</title>")] {
            let without = page(&head, "<p><img src=\"a.png\"/></p>");
            assert_eq!(Base::of_chapter(CHAPTER, &without), None, "{head}");
            let parsed = parse_chapter(&without, CHAPTER);
            assert_eq!(pictures(&parsed).last().unwrap().0, "OEBPS/text/a.png");

            let real = format!("{head}<base href=\"y/\"/>");
            let with = page(&real, "<p><img src=\"a.png\"/></p>");
            assert_eq!(
                Base::of_chapter(CHAPTER, &with),
                Some(Base::Inside("/OEBPS/text/y/".into())),
                "{head}"
            );
            let parsed = parse_chapter(&with, CHAPTER);
            assert_eq!(pictures(&parsed).last().unwrap().0, "OEBPS/text/y/a.png");
        }
    }
}

/// `head` の中の閉じていない `svg` が本文の `</svg>` と組になる章も、本文は消えず、間の `base` は
/// 土台にしない。
#[test]
fn an_unclosed_svg_in_the_head_keeps_the_body_and_hides_the_base() {
    let chapter = page(
        "<svg>",
        "<base href=\"x/\"/><p><img src=\"a.png\"/></p></svg>",
    );
    assert_eq!(Base::of_chapter(CHAPTER, &chapter), None);
    let parsed = parse_chapter(&chapter, CHAPTER);
    assert_eq!(pictures(&parsed).last().unwrap().0, "OEBPS/text/a.png");
}

/// くじで並べたタグの章でも、本文の読みの土台は [`Base::of_chapter`] の答えと同じ。
#[test]
fn the_parse_takes_the_base_that_base_find_takes() {
    const PIECES: [&str; 20] = [
        "<head>",
        "</head>",
        "<title>",
        "</title>",
        "<svg>",
        "</svg>",
        "<math>",
        "</math>",
        "<base href=\"x/\"/>",
        "<base href=\"y/\"/>",
        "<p>",
        "</p>",
        "<!--",
        "-->",
        "<![CDATA[",
        "]]>",
        "<script>",
        "</script>",
        "<style>",
        "</style>",
    ];
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut draw = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    let mut found = 0;
    for round in 0..200_000 {
        // 半分の回は、始めの 9 つ（`head`・`title`・`svg`・`math`・`base`）だけを長めに並べる。
        let pieces = if round % 2 == 0 {
            &PIECES[..9]
        } else {
            &PIECES[..]
        };
        let body: String = (0..1 + draw(14))
            .map(|_| pieces[draw(pieces.len())])
            .collect();
        let chapter = format!("<html><body>{body}</body></html>");
        let parsed = parse_chapter(&chapter, CHAPTER);
        let base = Base::of_chapter(CHAPTER, &chapter);
        assert_eq!(parsed.elems.base.as_deref(), base.as_ref(), "{chapter}");
        // 本を開くときの読みも、同じ土台を返す。
        let cleaned = prepare(&chapter);
        let opened = style_refs_prepared(CHAPTER, &cleaned, 8).base;
        assert_eq!(opened, Base::find(CHAPTER, &cleaned), "{chapter}");
        found += usize::from(base.is_some());
    }
    assert!(found > 1000, "{found}");
}

/// `<base>` より前に書いた参照にも土台が当たり、`#` だけのリンクは章の中を指したまま。
#[test]
fn a_base_applies_to_the_references_written_before_it() {
    let chapter = page(
        "",
        "<p><a href=\"#a\">s</a><a href=\"http://h/\">t</a><a href=\"b.xhtml\">u</a>\
         <img src=\"a.png\"/></p><base href=\"d/\"/>",
    );
    let parsed = parse_chapter(&chapter, CHAPTER);
    assert_eq!(pictures(&parsed).last().unwrap().0, "OEBPS/text/d/a.png");
    let links: Vec<String> = parsed
        .blocks
        .iter()
        .flat_map(|block| block.inline_ranges())
        .filter_map(|(inline, range)| inline.pieces(range).next()?.ctx?.link.clone())
        .map(|link| link.to_string())
        .collect();
    assert_eq!(
        links,
        ["OEBPS/text/c.xhtml#a", "http://h/", "OEBPS/text/d/b.xhtml"]
    );
}
