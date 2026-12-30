//! 章の `<style>` の `@font-face`。

use super::*;
use crate::display::DisplayItem;
use crate::{Book, Engine, LayoutSettings};
use std::io::Write;

/// タイの字などを持つ字体。
const INDIC: &[u8] = include_bytes!("../../tests/fonts/HayateTestIndic.ttf");
/// 欧文と和文の字を持つ字体。
const SERIF: &[u8] = include_bytes!("../../tests/fonts/HayateTestSerif.ttf");

const UID: &str = "urn:uuid:12345678-1234-1234-1234-123456789abc";

/// `OEBPS/text/` に章を、`OEBPS/fonts/` に字体を、`OEBPS/styles/` にシートを持つ EPUB。
struct Epub<'a> {
    chapters: &'a [String],
    sheet: Option<&'a str>,
    fonts: &'a [(&'a str, Vec<u8>)],
    encryption: Option<&'a str>,
}

impl Epub<'_> {
    fn open(&self) -> Book {
        self.open_with(crate::OpenOptions::default())
    }

    fn open_with(&self, options: crate::OpenOptions) -> Book {
        let mut manifest = String::new();
        let mut spine = String::new();
        for i in 0..self.chapters.len() {
            manifest.push_str(&format!(
                "<item id=\"c{i}\" href=\"text/c{i}.xhtml\" media-type=\"application/xhtml+xml\"/>"
            ));
            spine.push_str(&format!("<itemref idref=\"c{i}\"/>"));
        }
        if self.sheet.is_some() {
            manifest.push_str("<item id=\"s\" href=\"styles/s.css\" media-type=\"text/css\"/>");
        }
        for (i, (name, _)) in self.fonts.iter().enumerate() {
            manifest.push_str(&format!(
                "<item id=\"f{i}\" href=\"fonts/{name}\" media-type=\"font/ttf\"/>"
            ));
        }
        let opf = format!(
            "<?xml version=\"1.0\"?><package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\" \
             unique-identifier=\"u\"><metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\
             <dc:identifier id=\"u\">{UID}</dc:identifier><dc:title>t</dc:title></metadata>\
             <manifest>{manifest}</manifest><spine>{spine}</spine></package>"
        );
        let container = "<?xml version=\"1.0\"?><container version=\"1.0\" \
             xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\"><rootfiles>\
             <rootfile full-path=\"OEBPS/content.opf\" \
             media-type=\"application/oebps-package+xml\"/></rootfiles></container>";
        let mut files: Vec<(String, Vec<u8>)> = vec![
            ("META-INF/container.xml".into(), container.into()),
            ("OEBPS/content.opf".into(), opf.into_bytes()),
        ];
        if let Some(encryption) = self.encryption {
            files.push(("META-INF/encryption.xml".into(), encryption.into()));
        }
        for (i, chapter) in self.chapters.iter().enumerate() {
            files.push((
                format!("OEBPS/text/c{i}.xhtml"),
                chapter.clone().into_bytes(),
            ));
        }
        if let Some(sheet) = self.sheet {
            files.push(("OEBPS/styles/s.css".into(), sheet.into()));
        }
        for (name, bytes) in self.fonts {
            files.push((format!("OEBPS/fonts/{name}"), bytes.clone()));
        }
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let entry = zip::write::SimpleFileOptions::default();
        for (name, bytes) in files {
            zip.start_file(name, entry).unwrap();
            zip.write_all(&bytes).unwrap();
        }
        let bytes = zip.finish().unwrap().into_inner();
        options
            .open_bytes(&bytes, crate::formats::Format::Epub)
            .unwrap()
    }
}

fn face(family: &str, src: &str) -> String {
    format!("@font-face {{ font-family: {family}; src: url({src}); }}\n")
}

fn chapter(style: &str, body: &str) -> String {
    format!("<html><head><style>{style}</style></head><body>{body}</body></html>")
}

/// 本の字体で描いた字について、章・字・字体の PostScript 名。本の字体でない字は、名前が空。
fn drawn(engine: &Engine, book: Book) -> Vec<(usize, char, String)> {
    let mut session = engine.session(book).unwrap();
    let pages = session.layout(&LayoutSettings::default()).unwrap().pages;
    let state = engine.fonts.lock();
    let mut out = Vec::new();
    for page in &pages {
        for item in &page.items {
            let DisplayItem::Glyph(g) = item else {
                continue;
            };
            let face = state.system.db().face(g.font_id.0).unwrap();
            let name = if crate::fonts::is_book_face(face) {
                face.post_script_name.clone()
            } else {
                String::new()
            };
            out.push((page.chapter_index, g.ch, name));
        }
    }
    out
}

fn engine() -> Engine {
    Engine::builder().system_fonts(false).build()
}

#[test]
fn a_font_declared_in_a_style_element_is_registered() {
    let style = format!("{}p {{ font-family: Bk }}", face("Bk", "../fonts/i.ttf"));
    let book = Epub {
        chapters: &[chapter(&style, "<p>ก</p>"), chapter(&style, "<p>ก</p>")],
        sheet: None,
        fonts: &[("i.ttf", INDIC.to_vec())],
        encryption: None,
    }
    .open();
    // 同じ宣言は 1 つだけ持つ。
    assert_eq!(book.css_files().len(), 1);
    let engine = engine();
    let found = drawn(&engine, book.clone());
    assert_eq!(found.len(), 2);
    assert!(
        found.iter().all(|(_, _, name)| !name.is_empty()),
        "{found:?}"
    );
    let _session = engine.session(book).unwrap();
    assert_eq!(engine.stats().book_fonts, 1);
}

/// 章ごとの、字を描いた本の字体の名前。
fn names(chapters: &[String], sheet: Option<&str>) -> Vec<(usize, char, String)> {
    let book = Epub {
        chapters,
        sheet,
        fonts: &[("i.ttf", INDIC.to_vec()), ("s.ttf", SERIF.to_vec())],
        encryption: None,
    }
    .open();
    drawn(&engine(), book)
}

fn row(chapter: usize, ch: char, name: &str) -> (usize, char, String) {
    (chapter, ch, name.to_string())
}

const I: &str = "HayateTestIndic-Regular";
const S: &str = "HayateTestSerif-Regular";
const LINK: &str = "<link rel=\"stylesheet\" href=\"../styles/s.css\"/>";
const BK: &str = "p { font-family: Bk }";

/// 章ごとに持つ字の違う字体を、同じ family 名で宣言する本。どの章も自分の字体で描く。
#[test]
fn each_chapter_draws_with_the_face_it_declares() {
    let found = names(
        &[
            chapter(
                &format!("{}{BK}", face("Bk", "../fonts/i.ttf")),
                "<p>Aก</p>",
            ),
            chapter(
                &format!("{}{BK}", face("Bk", "../fonts/s.ttf")),
                "<p>Aあ</p>",
            ),
        ],
        None,
    );
    assert_eq!(
        found,
        [
            row(0, 'A', I),
            row(0, 'ก', I),
            row(1, 'A', S),
            row(1, 'あ', S)
        ]
    );
}

#[test]
fn the_later_of_two_declarations_of_a_chapter_wins() {
    let both = |first: &str, second: &str| {
        chapter(
            &format!("{}{}{BK}", face("Bk", first), face("Bk", second)),
            "<p>A</p>",
        )
    };
    let found = names(
        &[
            both("../fonts/i.ttf", "../fonts/s.ttf"),
            both("../fonts/s.ttf", "../fonts/i.ttf"),
        ],
        None,
    );
    assert_eq!(found, [row(0, 'A', S), row(1, 'A', I)]);
}

#[test]
fn a_sheet_and_a_style_element_win_by_their_order_in_the_chapter() {
    let own = format!("<style>{}</style>", face("Bk", "../fonts/i.ttf"));
    let page = |head: String| {
        format!("<html><head>{head}<style>{BK}</style></head><body><p>A</p></body></html>")
    };
    let sheet = face("Bk", "../fonts/s.ttf");
    let found = names(
        &[
            page(format!("{LINK}{own}")),
            page(format!("{own}{LINK}")),
            page(LINK.to_string()),
        ],
        Some(&sheet),
    );
    assert_eq!(found, [row(0, 'A', I), row(1, 'A', S), row(2, 'A', S)]);
}

/// `@import` した先は、した側の宣言より前。
#[test]
fn an_imported_sheet_comes_before_the_rules_that_import_it() {
    let importing = format!(
        "@import url(../styles/s.css);\n{}{BK}",
        face("Bk", "../fonts/i.ttf")
    );
    let linking =
        format!("<html><head>{LINK}<style>{BK}</style></head><body><p>A</p></body></html>");
    let sheet = face("Bk", "../fonts/s.ttf");
    let found = names(&[chapter(&importing, "<p>A</p>"), linking], Some(&sheet));
    assert_eq!(found, [row(0, 'A', I), row(1, 'A', S)]);
}

/// 宣言を持たない章は、本のほかの宣言の字体を使う。
#[test]
fn a_chapter_without_the_declaration_takes_one_of_the_book() {
    let found = names(
        &[
            chapter(&format!("{}{BK}", face("Bk", "../fonts/s.ttf")), "<p>A</p>"),
            chapter(BK, "<p>A</p>"),
        ],
        None,
    );
    assert_eq!(found, [row(0, 'A', S), row(1, 'A', S)]);

    // 本全体のシートが同じ family を 2 度宣言するときは、後に書いた方を使う。どの章も
    // そのシートをリンクしない本でも同じ。
    let sheet = face("Bk", "../fonts/i.ttf") + &face("Bk", "../fonts/s.ttf");
    let found = names(&[chapter(BK, "<p>A</p>")], Some(&sheet));
    assert_eq!(found, [row(0, 'A', S)]);
    let linked =
        format!("<html><head>{LINK}<style>{BK}</style></head><body><p>A</p></body></html>");
    let found = names(&[linked, chapter(BK, "<p>A</p>")], Some(&sheet));
    assert_eq!(found, [row(0, 'A', S), row(1, 'A', S)]);
}

#[test]
fn the_fonts_kept_per_order_are_few_and_dropping_them_changes_nothing() {
    // 章ごとに宣言の順が違う本。控える数を超える。
    let chapters: Vec<String> = (0..12)
        .map(|i| {
            let (first, second) = if i % 2 == 0 { ("i", "s") } else { ("s", "i") };
            chapter(
                &format!(
                    "{}{}{}{BK}",
                    face(&format!("Other{i}"), "../fonts/i.ttf"),
                    face("Bk", &format!("../fonts/{first}.ttf")),
                    face("Bk", &format!("../fonts/{second}.ttf")),
                ),
                "<p>A</p>",
            )
        })
        .collect();
    let book = || {
        Epub {
            chapters: &chapters,
            sheet: None,
            fonts: &[("i.ttf", INDIC.to_vec()), ("s.ttf", SERIF.to_vec())],
            encryption: None,
        }
        .open()
    };
    let engine = engine();
    let mut session = engine.session(book()).unwrap();
    let settings = LayoutSettings::default();
    let first = session.layout(&settings).unwrap().pages;
    assert_eq!(session.kept_font_orders(), 8);
    session.release_memory();
    assert_eq!(session.kept_font_orders(), 0);
    let again = session.layout(&settings).unwrap().pages;
    assert_eq!(format!("{again:?}"), format!("{first:?}"));
    let expected: Vec<_> = (0..12)
        .map(|i| row(i, 'A', if i % 2 == 0 { S } else { I }))
        .collect();
    assert_eq!(drawn(&engine, book()), expected);
}

#[test]
fn what_is_not_a_rule_is_not_registered() {
    let comment = format!("/* {} */", face("Bk", "../fonts/i.ttf"));
    let hidden = format!(
        "<html><head><!-- <style>{}</style> --></head><body><p>a</p></body></html>",
        face("Bk", "../fonts/i.ttf")
    );
    let outside = face("Bk", "https://example.com/i.ttf");
    let book = Epub {
        chapters: &[
            chapter(&comment, "<p>a</p>"),
            hidden,
            chapter(&outside, "<p>a</p>"),
        ],
        sheet: None,
        fonts: &[("i.ttf", INDIC.to_vec())],
        encryption: None,
    }
    .open();
    let engine = engine();
    let _session = engine.session(book).unwrap();
    assert_eq!(engine.stats().book_fonts, 0);
}

#[test]
fn a_rule_under_a_condition_counts_only_where_a_screen_can_meet_it() {
    let rule = face("Bk", "../fonts/i.ttf");
    for (before, after, used) in [
        ("@media print {", "}", false),
        ("@media speech, print {", "}", false),
        ("@media not screen {", "}", false),
        ("@supports (nosuch: thing) {", "}", false),
        ("@media screen {", "}", true),
        ("@media (max-width: 1px) {", "}", true),
        ("@supports (display: block) {", "}", true),
        ("@layer a {", "}", true),
    ] {
        let style = format!("{before} {rule} {after} p {{ font-family: Bk }}");
        let book = Epub {
            chapters: &[chapter(&style, "<p>ก</p>")],
            sheet: None,
            fonts: &[("i.ttf", INDIC.to_vec())],
            encryption: None,
        }
        .open();
        let found = drawn(&engine(), book);
        assert_eq!(!found[0].2.is_empty(), used, "{before} {found:?}");
    }
}

/// 合わない `media` で読むシートと `<style>` は、後に書いても先の宣言に勝たない。
#[test]
fn a_sheet_for_print_does_not_win_on_the_screen() {
    let own = face("Bk", "../fonts/i.ttf");
    let print_link = "<link rel=\"stylesheet\" media=\"print\" href=\"../styles/s.css\"/>";
    let page = |head: String| {
        format!("<html><head><style>{own}{BK}</style>{head}</head><body><p>A</p></body></html>")
    };
    let sheet = face("Bk", "../fonts/s.ttf");
    let found = names(
        &[
            page(print_link.to_string()),
            page(format!("<style media=\"print\">{sheet}</style>")),
            page("<style>@import url(../styles/s.css) print;</style>".to_string()),
            page("<style>/* @import url(../styles/s.css); */</style>".to_string()),
        ],
        Some(&sheet),
    );
    assert_eq!(
        found,
        [
            row(0, 'A', I),
            row(1, 'A', I),
            row(2, 'A', I),
            row(3, 'A', I)
        ]
    );
}

/// 章が宣言した family は、ほかの章の太さを使わない。
#[test]
fn a_family_declared_by_a_chapter_takes_only_its_faces() {
    let regular = face("Bk", "../fonts/i.ttf");
    let bold = "@font-face { font-family: Bk; font-weight: 700; src: url(../fonts/s.ttf) }";
    let body = "<p><b>A</b></p>";
    let found = names(
        &[
            chapter(&format!("{regular}{BK}"), body),
            chapter(&format!("{regular}{bold}{BK}"), body),
            chapter(BK, body),
        ],
        None,
    );
    assert_eq!(found, [row(0, 'A', I), row(1, 'A', S), row(2, 'A', S)]);
}

#[test]
fn a_style_element_has_the_limit_of_a_sheet_on_its_rules() {
    let mut style = face("Other", "../fonts/none.ttf").repeat(1024);
    style.push_str(&face("Bk", "../fonts/i.ttf"));
    let book = Epub {
        chapters: &[chapter(&style, "<p>a</p>")],
        sheet: None,
        fonts: &[("i.ttf", INDIC.to_vec())],
        encryption: None,
    }
    .open();
    let engine = engine();
    let _session = engine.session(book).unwrap();
    assert_eq!(engine.stats().book_fonts, 0);
}

#[test]
fn an_obfuscated_font_of_a_style_element_is_restored() {
    let mut obfuscated = INDIC.to_vec();
    deobfuscate_font(&mut obfuscated, Obfuscation::Idfp, UID);
    let encryption = "<?xml version=\"1.0\"?><encryption \
         xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\" \
         xmlns:enc=\"http://www.w3.org/2001/04/xmlenc#\"><enc:EncryptedData>\
         <enc:EncryptionMethod Algorithm=\"http://www.idpf.org/2008/embedding\"/>\
         <enc:CipherData><enc:CipherReference URI=\"OEBPS/fonts/i.ttf\"/></enc:CipherData>\
         </enc:EncryptedData></encryption>";
    let style = format!("{}p {{ font-family: Bk }}", face("Bk", "../fonts/i.ttf"));
    let book = Epub {
        chapters: &[chapter(&style, "<p>ก</p>")],
        sheet: None,
        fonts: &[("i.ttf", obfuscated)],
        encryption: Some(encryption),
    }
    .open();
    let found = drawn(&engine(), book);
    assert!(!found[0].2.is_empty(), "{found:?}");
}

pub(super) fn data_url(bytes: &[u8]) -> String {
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

/// 章が読む CSS に、base64 の字が残っていない。
fn carries_no_base64(book: &Book) -> bool {
    !book.css.contains("base64")
        && book
            .css_files()
            .iter()
            .all(|(_, css)| !css.contains("base64"))
        && book
            .chapters()
            .all(|c| c.css().unwrap().is_none_or(|css| !css.contains("base64")))
}

#[test]
fn a_font_written_in_the_css_as_a_data_url_is_registered() {
    let sheet = face("Bk", &data_url(INDIC));
    let style = format!("{}{BK}", face("Own", &data_url(SERIF)));
    let chapters = [
        format!("<html><head>{LINK}<style>{BK}</style></head><body><p>A</p></body></html>"),
        format!("<html><head><style>{style}p {{ font-family: Own }}</style></head><body><p>A</p></body></html>"),
        format!("<html><head><style>{style}p {{ font-family: Own }}</style></head><body><p>A</p></body></html>"),
    ];
    let book = Epub {
        chapters: &chapters,
        sheet: Some(&sheet),
        fonts: &[],
        encryption: None,
    }
    .open();
    assert!(carries_no_base64(&book));
    assert_eq!(
        drawn(&engine(), book),
        [row(0, 'A', I), row(1, 'A', S), row(2, 'A', S)]
    );
}

#[cfg(feature = "web")]
#[test]
fn a_font_of_a_single_html_document_written_as_a_data_url_is_registered() {
    let html = format!(
        "<html><head><style>{}{BK}</style></head><body><p>A</p></body></html>",
        face("Bk", &data_url(SERIF))
    );
    let book = crate::OpenOptions::default()
        .open_bytes(html.as_bytes(), crate::formats::Format::Html)
        .unwrap();
    assert!(carries_no_base64(&book));
    assert_eq!(drawn(&engine(), book), [row(0, 'A', S)]);
}

/// 1 つの HTML の本でも、下げた字体の上限が効く。
#[cfg(feature = "web")]
#[test]
fn a_data_url_font_of_a_single_html_document_past_a_lowered_limit_is_left_out() {
    let html = format!(
        "<html><head><style>{}{BK}</style></head><body><p>A</p></body></html>",
        face("Bk", &data_url(SERIF))
    );
    let book = crate::OpenOptions::default()
        .with_max_total_font_bytes(SERIF.len() as u64 - 1)
        .open_bytes(html.as_bytes(), crate::formats::Format::Html)
        .unwrap();
    assert_eq!(book.font_hrefs().count(), 0);
    assert_eq!(
        kinds(&book),
        [crate::BookWarningKind::LimitReached(
            crate::Limit::FontBytes
        )]
    );
}

fn kinds(book: &Book) -> Vec<crate::BookWarningKind> {
    book.warnings().iter().map(|w| w.kind).collect()
}

/// 字体の合計の上限を超える字体は、登録せずに知らせる。
#[test]
fn a_data_url_font_past_the_limit_of_fonts_is_told_and_left_out() {
    let style = format!("{}{BK}", face("Bk", &data_url(SERIF)));
    let epub = Epub {
        chapters: &[chapter(&style, "<p>A</p>")],
        sheet: None,
        fonts: &[],
        encryption: None,
    };
    let options = crate::OpenOptions::default().with_max_total_font_bytes(SERIF.len() as u64 - 1);
    let book = epub.open_with(options);
    assert_eq!(book.font_hrefs().count(), 0);
    assert!(kinds(&book).contains(&crate::BookWarningKind::LimitReached(
        crate::Limit::FontBytes
    )));
}

/// CSS の大きさの上限で切れる字体は、登録せずに知らせる。上限の手前の字体は使う。
#[test]
fn the_limit_of_css_is_counted_without_the_fonts_written_in_it() {
    let filler = "/* f */".repeat((crate::css::MAX_CSS_BYTES - 1000) / 7);
    let sheet = format!(
        "{}{filler}{}p {{ font-family: Bk }}",
        face("Early", &data_url(INDIC)),
        face("Bk", &data_url(SERIF))
    );
    let book = Epub {
        chapters: &[format!(
            "<html><head>{LINK}</head><body><p>A</p></body></html>"
        )],
        sheet: Some(&sheet),
        fonts: &[],
        encryption: None,
    }
    .open();
    assert_eq!(book.font_hrefs().count(), 2);
    assert_eq!(kinds(&book), []);
    let found = drawn(&engine(), book);
    assert_eq!(found, [row(0, 'A', S)]);
}

#[test]
fn a_second_layout_does_not_parse_the_css_again() {
    let style = face("f", "../fonts/a.ttf") + &face("f", "../fonts/b.ttf");
    let chapters = [chapter(&style, "<p style=\"font-family: f\">a</p>")];
    let fonts = [("a.ttf", SERIF.to_vec()), ("b.ttf", INDIC.to_vec())];
    let book = Epub {
        chapters: &chapters,
        sheet: None,
        fonts: &fonts,
        encryption: None,
    }
    .open();
    let engine = engine();
    let mut session = engine.session(book).unwrap();
    let mut settings = LayoutSettings::default();
    session.layout(&settings).unwrap();
    crate::css::SHEET_PARSES.with(|count| count.set(0));
    settings.font_size += 4.0;
    session.layout(&settings).unwrap();
    assert_eq!(crate::css::SHEET_PARSES.with(std::cell::Cell::get), 0);
}

#[test]
fn the_urls_of_a_src_are_tried_in_the_order_written() {
    for src in [
        "url(../fonts/none.ttf), url(../fonts/i.ttf)",
        "url(../fonts/broken.ttf) format(\"truetype\"), url(../fonts/i.ttf)",
        "local(Nosuch), URL('../fonts/i.ttf'), url(../fonts/s.ttf)",
    ] {
        let style = format!("@font-face {{ font-family: Bk; src: {src} }} {BK}");
        let book = Epub {
            chapters: &[chapter(&style, "<p>A</p>")],
            sheet: None,
            fonts: &[
                ("i.ttf", INDIC.to_vec()),
                ("s.ttf", SERIF.to_vec()),
                ("broken.ttf", b"not a font".to_vec()),
            ],
            encryption: None,
        }
        .open();
        assert_eq!(drawn(&engine(), book), [row(0, 'A', I)], "{src}");
    }
}

/// 画面の大きさの条件は本を開くときに分からないので、合わない条件の中の宣言も候補に残る。
/// 合う宣言より前にあれば、後の合う宣言が選ばれる。
#[test]
fn a_rule_for_another_size_of_screen_loses_to_a_later_rule() {
    let narrow = format!(
        "@media (max-width: 1px) {{ {} }}",
        face("Bk", "../fonts/i.ttf")
    );
    let style = format!("{narrow} {}{BK}", face("Bk", "../fonts/s.ttf"));
    let found = names(&[chapter(&style, "<p>A</p>")], None);
    assert_eq!(found, [row(0, 'A', S)]);
}

/// 章が宣言した family の字体が読めないときは、ほかの章の同じ family の面でなく、次の family で組む。
#[test]
fn a_family_whose_font_cannot_be_read_falls_to_the_next_family() {
    let rule = "p { font-family: Bk, Se }";
    let next = face("Se", "../fonts/s.ttf");
    let found = names(
        &[
            chapter(
                &format!("{}{next}{rule}", face("Bk", "../fonts/missing.ttf")),
                "<p>A</p>",
            ),
            chapter(
                &format!("{}{rule}", face("Bk", "../fonts/i.ttf")),
                "<p>A</p>",
            ),
        ],
        None,
    );
    assert_eq!(found, [row(0, 'A', S), row(1, 'A', I)]);
}

/// `data:` の字体の数の上限は、シートと章の `<style>` を合わせた 1 冊で数える。
#[test]
fn data_fonts_of_sheets_and_style_elements_share_one_limit() {
    let faces = |from: usize| -> String {
        (from..from + 600)
            .map(|i| face("Bk", &format!("'data:,{i}'")))
            .collect()
    };
    let book = Epub {
        chapters: &[chapter(&faces(600), "<p>A</p>")],
        sheet: Some(&faces(0)),
        fonts: &[],
        encryption: None,
    }
    .open();
    let over = BookWarningKind::LimitReached(crate::Limit::DataFonts);
    let told = book.warnings().iter().filter(|w| w.kind == over).count();
    assert_eq!(told, 1);
}

/// 章が宣言した family の字体が読めないときは、同じ名前の利用者の字体にも進まない。
#[test]
fn a_family_whose_font_cannot_be_read_does_not_take_a_font_of_the_same_name() {
    let style = format!(
        "{}{}p {{ font-family: HayateTestSerif, Ind }}",
        face("HayateTestSerif", "../fonts/missing.ttf"),
        face("Ind", "../fonts/i.ttf"),
    );
    let book = Epub {
        chapters: &[chapter(&style, "<p>A</p>")],
        sheet: None,
        fonts: &[("i.ttf", INDIC.to_vec())],
        encryption: None,
    }
    .open();
    let mut engine = engine();
    engine.load_user_font_bytes(SERIF).unwrap();
    assert_eq!(drawn(&engine, book), [row(0, 'A', I)]);
}

/// 章が宣言していない family の名前は、ほかの章が宣言していても、利用者の字体を引く。
#[test]
fn a_family_declared_only_by_another_chapter_keeps_the_fallback_to_other_fonts() {
    let style = "p { font-family: HayateTestSerif, Ind }";
    let first = format!(
        "{}{}{style}",
        face("HayateTestSerif", "../fonts/missing.ttf"),
        face("Ind", "../fonts/i.ttf")
    );
    let second = format!("{}{style}", face("Ind", "../fonts/i.ttf"));
    let book = Epub {
        chapters: &[chapter(&first, "<p>A</p>"), chapter(&second, "<p>A</p>")],
        sheet: None,
        fonts: &[("i.ttf", INDIC.to_vec())],
        encryption: None,
    }
    .open();
    let mut engine = engine();
    engine.load_user_font_bytes(SERIF).unwrap();
    assert_eq!(drawn(&engine, book), [row(0, 'A', I), row(1, 'A', "")]);
}

/// `<base>` の違う 2 つの章が同じ宣言を持つと、それぞれの土台の字体を使う。
#[test]
fn the_same_declaration_under_two_bases_draws_two_fonts() {
    let style = format!("{}{BK}", face("Bk", "f.ttf"));
    let based = |base: &str| {
        format!(
            "<html><head><base href=\"{base}\"/><style>{style}</style></head>\
             <body><p>A</p></body></html>"
        )
    };
    let book = Epub {
        chapters: &[based("../fonts/a/"), based("../fonts/b/")],
        sheet: None,
        fonts: &[("a/f.ttf", INDIC.to_vec()), ("b/f.ttf", SERIF.to_vec())],
        encryption: None,
    }
    .open();
    assert_eq!(drawn(&engine(), book), [row(0, 'A', I), row(1, 'A', S)]);
}

/// 1 つの HTML の本で字体が 1 つも読めなくても、宣言した family は無い family になる。
#[test]
fn a_single_html_document_does_not_take_a_font_of_the_same_name_either() {
    let html = format!(
        "<html><head><style>{}p {{ font-family: HayateTestSerif, HayateTestIndic }}</style></head>\
         <body><p>A</p></body></html>",
        face("HayateTestSerif", "'data:font/ttf;base64,!'")
    );
    let book = Book::from_html(&html, "").unwrap();
    let mut engine = engine();
    engine.load_user_font_bytes(SERIF).unwrap();
    engine.load_user_font_bytes(INDIC).unwrap();
    let mut session = engine.session(book).unwrap();
    let pages = session.layout(&LayoutSettings::default()).unwrap().pages;
    let state = engine.fonts.lock();
    let drawn_by: Vec<&str> = pages[0]
        .items
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) => Some(g.font_id.0),
            _ => None,
        })
        .map(|id| {
            state
                .system
                .db()
                .face(id)
                .unwrap()
                .post_script_name
                .as_str()
        })
        .collect();
    assert_eq!(drawn_by, [I]);
}

/// 1 つのシートの宣言や 1 つの宣言の範囲が上限を超える本は、超えた分を使わず、組版の知らせで伝える。
#[test]
fn font_faces_past_the_limits_are_left_out_and_told() {
    let told = |style: String| {
        let book = Epub {
            chapters: &[chapter(&style, "<p>A</p>")],
            sheet: None,
            fonts: &[("i.ttf", INDIC.to_vec())],
            encryption: None,
        }
        .open();
        let layout = engine()
            .session(book)
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap();
        let kind = crate::LayoutWarningKind::LimitReached(crate::Limit::FontFaces);
        let told: Vec<_> = layout.warnings.iter().filter(|w| w.kind == kind).collect();
        // 知らせは、どのシートの宣言かを言う。
        assert!(
            told.iter().all(|w| w.message.contains(".xhtml")),
            "{told:?}"
        );
        told.len()
    };
    // 範囲の数は 1 冊の合計にも上限がある。
    let wide = |faces: u32| -> String {
        (0..faces)
            .map(|face| {
                let items: Vec<String> = (0..4096)
                    .map(|i| format!("U+{:X}", face * 4096 + i))
                    .collect();
                format!(
                    "@font-face {{ font-family: Bk; src: url(../fonts/i.ttf); unicode-range: {}; }}\n",
                    items.join(",")
                )
            })
            .collect()
    };
    assert_eq!(told(wide(64)), 0);
    assert_eq!(told(wide(65)), 1);
    let faces = |count: u32| -> String {
        (0..count)
            .map(|i| {
                format!(
                    "@font-face {{ font-family: Bk; src: url(../fonts/i.ttf); unicode-range: U+{:X}; }}\n",
                    0x4E00 + i
                )
            })
            .collect()
    };
    let ranges = |count: u32| -> String {
        let list: Vec<String> = (0..count).map(|i| format!("U+{:X}", 0x4E00 + i)).collect();
        format!(
            "@font-face {{ font-family: Bk; src: url(../fonts/i.ttf); unicode-range: {}; }}",
            list.join(",")
        )
    };
    assert_eq!(told(faces(1024)), 0);
    assert_eq!(told(faces(1025)), 1);
    assert_eq!(told(ranges(4096)), 0);
    assert_eq!(told(ranges(4097)), 1);
}

/// `sfnt` の表を並べた WOFF。`zeros` が 0 でなければ、その長さの 0 の表を足して、どの表も
/// 圧縮する（小さいファイルが大きくほどける字体になる）。
fn woff(sfnt: &[u8], zeros: usize) -> Vec<u8> {
    use std::io::Write as _;
    let be16 = |at: usize| u16::from_be_bytes([sfnt[at], sfnt[at + 1]]) as usize;
    let be32 = |at: usize| u32::from_be_bytes(sfnt[at..at + 4].try_into().unwrap()) as usize;
    let mut tables: Vec<([u8; 4], Vec<u8>)> = (0..be16(4))
        .map(|i| {
            let at = 12 + i * 16;
            let (offset, length) = (be32(at + 8), be32(at + 12));
            let tag = sfnt[at..at + 4].try_into().unwrap();
            (tag, sfnt[offset..offset + length].to_vec())
        })
        .collect();
    if zeros > 0 {
        tables.push((*b"zzzz", vec![0; zeros]));
    }
    let packed: Vec<Vec<u8>> = tables
        .iter()
        .map(|(_, data)| {
            let level = flate2::Compression::best();
            let mut to = flate2::write::ZlibEncoder::new(Vec::new(), level);
            to.write_all(data).unwrap();
            let packed = to.finish().unwrap();
            if zeros > 0 && packed.len() < data.len() {
                packed
            } else {
                data.clone()
            }
        })
        .collect();
    let mut out = b"wOFF".to_vec();
    out.extend_from_slice(&sfnt[..4]);
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&(tables.len() as u16).to_be_bytes());
    out.resize(44, 0);
    let mut at = 44 + tables.len() * 20;
    for ((tag, data), packed) in tables.iter().zip(&packed) {
        out.extend_from_slice(tag);
        out.extend_from_slice(&(at as u32).to_be_bytes());
        out.extend_from_slice(&(packed.len() as u32).to_be_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(&[0; 4]);
        at += packed.len().next_multiple_of(4);
    }
    for packed in &packed {
        out.extend_from_slice(packed);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    out
}

/// 目録は読めるのに、ほどくと失敗する WOFF。
fn broken_woff() -> Vec<u8> {
    let mut font = woff(SERIF, 0);
    let length = u32::from_be_bytes(font[56..60].try_into().unwrap()) + 4;
    font[56..60].copy_from_slice(&length.to_be_bytes());
    font
}

/// 範囲、太さ、傾きを書いた面。
fn part(family: &str, file: &str, range: &str) -> String {
    format!(
        "@font-face {{ font-family: {family}; src: url(../fonts/{file}); \
         font-weight: 400; font-style: normal; unicode-range: {range}; }}\n"
    )
}

#[test]
fn a_face_with_a_range_is_expanded_only_when_it_is_used() {
    let fonts = [("s.woff", woff(SERIF, 0)), ("i.woff", woff(INDIC, 0))];
    let used = part("Bk", "s.woff", "U+0-FF");
    let unused = part("Other", "i.woff", "U+0E00-0E7F");
    let style = format!("{used}{unused}{BK}");
    let chapters = [chapter(&style, "<p>A</p>")];
    let book = || {
        Epub {
            chapters: &chapters,
            sheet: None,
            fonts: &fonts,
            encryption: None,
        }
        .open()
    };
    let engine = engine();
    let mut session = engine.session(book()).unwrap();
    assert_eq!(engine.fonts.lazy_fonts(), (0, 2));
    session.layout(&LayoutSettings::default()).unwrap();
    assert_eq!(engine.fonts.lazy_fonts(), (1, 2));
    // 開くときに読まない面の PostScript 名は、内部の名前。
    let found = drawn(&engine, book());
    assert!(found[0].2.contains("kumihan-book-"), "{found:?}");

    // 範囲の無い面と、太さや傾きを書かない面は、開くときにほどく。
    let whole = face("Bk", "../fonts/s.woff");
    let ranged = "@font-face { font-family: Other; src: url(../fonts/i.woff); \
                  unicode-range: U+0E00-0E7F; }\n";
    let style = format!("{whole}{ranged}{BK}");
    let engine = self::engine();
    let _session = engine
        .session(
            Epub {
                chapters: &[chapter(&style, "<p>A</p>")],
                sheet: None,
                fonts: &fonts,
                encryption: None,
            }
            .open(),
        )
        .unwrap();
    assert_eq!(engine.fonts.lazy_fonts(), (0, 0));
}

#[test]
fn a_face_that_cannot_be_expanded_is_skipped_and_told_in_every_chapter_that_uses_it() {
    let fonts = [("bad.woff", broken_woff()), ("s.ttf", SERIF.to_vec())];
    let style = format!(
        "{}{}p {{ font-family: Bad, Ok }}",
        part("Bad", "bad.woff", "U+0-FF"),
        face("Ok", "../fonts/s.ttf")
    );
    let chapters = [
        chapter(&style, "<p>A</p>"),
        chapter(&style, "<p>A</p>"),
        chapter(&style, "<p>漢</p>"),
    ];
    let book = || {
        Epub {
            chapters: &chapters,
            sheet: None,
            fonts: &fonts,
            encryption: None,
        }
        .open()
    };
    let told = |warnings: &[crate::LayoutWarning]| {
        warnings
            .iter()
            .filter(|w| w.kind == crate::LayoutWarningKind::ResourceFailed)
            .map(|w| w.chapter_index)
            .collect::<Vec<_>>()
    };
    let engine = engine();
    let mut session = engine.session(book()).unwrap();
    let settings = LayoutSettings::default();
    let all = session.layout(&settings).unwrap();
    // 範囲の外の字の章は、面を引かない。
    assert_eq!(told(&all.warnings), [Some(0), Some(1)]);
    // 後ろの章から 1 章ずつ組んでも同じ。
    let mut session = engine.session(book()).unwrap();
    for (chapter, expected) in [(2, vec![]), (1, vec![Some(1)]), (0, vec![Some(0)])] {
        let laid = session.layout_chapter(chapter, &settings).unwrap();
        assert_eq!(told(&laid.warnings), expected, "chapter {chapter}");
    }
    let found = drawn(&engine, book());
    assert_eq!(found[..2], [row(0, 'A', S), row(1, 'A', S)]);
    // ページ割りの控えを戻しただけでは何も引かず、知らせは組んだ章に出る。
    let cache = crate::cache::PaginationCache::from_pages(
        &book(),
        &settings,
        all.layout_environment_key(),
        &all.pages,
    );
    let restored = crate::cache::PaginationCache::from_text(&cache.to_text()).unwrap();
    let engine = self::engine();
    let mut session = engine.session(book()).unwrap();
    restored
        .check(&book(), &settings, session.layout_environment_key())
        .unwrap();
    assert_eq!(engine.fonts.lazy_fonts(), (0, 1));
    let laid = session.layout_chapter(1, &settings).unwrap();
    assert_eq!(told(&laid.warnings), [Some(1)]);
}

#[test]
fn a_bold_request_leaves_a_face_outside_its_range_packed() {
    let fonts = [("s.woff", woff(SERIF, 0))];
    let style = format!("{}{BK}", part("Bk", "s.woff", "U+4E00-9FFF"));
    let chapters = [chapter(&style, "<p><b>A</b></p>")];
    let book = Epub {
        chapters: &chapters,
        sheet: None,
        fonts: &fonts,
        encryption: None,
    }
    .open();
    let engine = engine();
    let mut session = engine.session(book).unwrap();
    session.layout(&LayoutSettings::default()).unwrap();
    assert_eq!(engine.fonts.lazy_fonts(), (0, 1));
}

#[test]
fn fonts_past_the_limit_on_expanded_size_are_left_out_and_told() {
    let big = |font: &[u8]| woff(font, 400_000);
    let fonts = [("a.woff", big(SERIF)), ("b.woff", big(INDIC))];
    let style = format!(
        "{}{}p {{ font-family: A }}",
        face("A", "../fonts/a.woff"),
        face("B", "../fonts/b.woff")
    );
    let chapters = [chapter(&style, "<p>A</p>")];
    let warned = |limit: Option<u64>| {
        let book = Epub {
            chapters: &chapters,
            sheet: None,
            fonts: &fonts,
            encryption: None,
        }
        .open_with(crate::OpenOptions::default().with_max_total_font_bytes(limit));
        let engine = engine();
        let mut session = engine.session(book).unwrap();
        let layout = session.layout(&LayoutSettings::default()).unwrap();
        let kind = crate::LayoutWarningKind::LimitReached(crate::Limit::FontBytes);
        let told = layout.warnings.iter().filter(|w| w.kind == kind).count();
        (engine.stats().book_fonts, told)
    };
    assert_eq!(warned(None), (2, 0));
    // ファイルの合計は上限の中でも、ほどいた後の合計が上限の 2 倍を超える。
    assert_eq!(warned(Some(300_000)), (1, 1));
}

/// `svg` の字を持つ章の本を開いて組み、SVG の画素と、ほどいた字体の数を答える。
#[cfg(feature = "svg")]
fn svg_picture(
    engine: &Engine,
    fonts: &[(&str, Vec<u8>)],
    style: &str,
    family: &str,
    text: &str,
) -> (Vec<u8>, (usize, usize)) {
    let body = format!(
        "<p>A</p><svg xmlns=\"http://www.w3.org/2000/svg\" width=\"100\" height=\"40\">\
         <text x=\"0\" y=\"30\" font-family=\"{family}\" font-size=\"20\">{text}</text></svg>"
    );
    let book = Epub {
        chapters: &[chapter(style, &body)],
        sheet: None,
        fonts,
        encryption: None,
    }
    .open();
    let mut session = engine.session(book).unwrap();
    let layout = session.layout(&LayoutSettings::default()).unwrap();
    let pixels = layout
        .pages
        .iter()
        .flat_map(|page| &page.items)
        .find_map(|item| match item {
            crate::DisplayItem::Image(image) => Some(image.image.decode().unwrap().data.clone()),
            _ => None,
        })
        .expect("the SVG is an image");
    (pixels, engine.fonts.lazy_fonts())
}

/// `svg` の字の字体は、書かれた字を受け持つ面だけをほどく。名前が書かれていても、字が無ければ
/// ほどかない。
#[cfg(feature = "svg")]
#[test]
fn faces_an_svg_does_not_use_stay_packed() {
    let fonts = [("s.woff", woff(SERIF, 0)), ("i.woff", woff(INDIC, 0))];
    let style = format!(
        "{}{}{BK}",
        part("Bk", "s.woff", "U+0-FF"),
        part("Other", "i.woff", "U+0E00-0E7F")
    );
    let expanded = |family: &str, text: &str| {
        let engine = engine();
        svg_picture(&engine, &fonts, &style, family, text).1
    };
    assert_eq!(expanded("Bk", "A"), (1, 2));
    // 本文が使う面のほかは、名指ししただけではほどかない。
    assert_eq!(expanded("Other", "A"), (1, 2));
    assert_eq!(expanded("Other, Bk", "A"), (1, 2));
    assert_eq!(expanded("Other", "ก"), (2, 2));
}

/// `svg` の字の絵は、面を後でほどくかと、本を開いた順で変わらない。字体の中の名前では引けない。
#[cfg(feature = "svg")]
#[test]
fn an_svg_does_not_change_with_when_a_face_is_expanded() {
    let packed = [("s.f", woff(SERIF, 0)), ("i.f", woff(INDIC, 0))];
    let plain = [("s.f", SERIF.to_vec()), ("i.f", INDIC.to_vec())];
    let style = format!(
        "{}{}{BK}",
        part("Bk", "s.f", "U+0-10FFFF"),
        part("Bk", "i.f", "U+0E00-0E7F")
    );
    for family in ["Bk", "HayateTestSerif", "NoSuchFamily"] {
        let of = |engine: &Engine, fonts: &[(&str, Vec<u8>)]| {
            svg_picture(engine, fonts, &style, family, "Aก").0
        };
        let fresh = of(&engine(), &plain);
        assert_eq!(of(&engine(), &packed), fresh, "{family}");
        let shared = engine();
        assert_eq!(of(&shared, &packed), fresh, "{family}");
        assert_eq!(of(&shared, &plain), fresh, "{family}");
        let shared = engine();
        assert_eq!(of(&shared, &plain), fresh, "{family}");
        assert_eq!(of(&shared, &packed), fresh, "{family}");
    }
}

/// `SERIF` の写しで、字体が名乗る太さと傾きだけを替えた物。
fn serif_named_as(weight: u16, italic: bool) -> Vec<u8> {
    let mut font = SERIF.to_vec();
    let tables = usize::from(u16::from_be_bytes([font[4], font[5]]));
    let os2 = (0..tables)
        .map(|i| 12 + 16 * i)
        .find(|&at| &font[at..at + 4] == b"OS/2")
        .map(|at| u32::from_be_bytes(font[at + 8..at + 12].try_into().unwrap()) as usize)
        .unwrap();
    font[os2 + 4..os2 + 6].copy_from_slice(&weight.to_be_bytes());
    // fsSelection の ITALIC（1）と REGULAR（64）。
    let selection: u16 = if italic { 1 } else { 64 };
    font[os2 + 62..os2 + 64].copy_from_slice(&selection.to_be_bytes());
    font
}

/// 字ごとの、傾けて見せるかと太さと、公開の口が答える太さと傾き。
fn traits_of(engine: &Engine, style: &str, body: &str) -> Vec<(bool, u16, u16, bool)> {
    let fonts = [("a.woff", woff(&serif_named_as(500, true), 0))];
    let chapters = [chapter(&format!("{style}{BK}"), body)];
    let book = Epub {
        chapters: &chapters,
        sheet: None,
        fonts: &fonts,
        encryption: None,
    }
    .open();
    let mut session = engine.session(book).unwrap();
    let pages = session.layout(&LayoutSettings::default()).unwrap().pages;
    pages
        .iter()
        .flat_map(|page| &page.items)
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) => Some(g),
            _ => None,
        })
        .map(|g| {
            let info = engine.fonts.face_info(g.font_id).unwrap();
            (
                g.flags().contains(crate::fonts::GlyphFlags::FAKE_ITALIC),
                g.weight.0,
                info.weight().0,
                info.is_italic(),
            )
        })
        .collect()
}

#[test]
fn a_face_read_late_is_drawn_with_the_traits_of_its_file() {
    // 宣言は立体の 400、字体は斜体の 500。範囲のある面は後でほどき、無い面は開くときにほどく。
    // どちらも太さと傾きは字体の中身を答え、合成の傾きは宣言の `font-style` で決まる。
    let late = part("Bk", "a.woff", "U+0-10FFFF");
    let early = late.replace("unicode-range: U+0-10FFFF;", "");
    let body = "<p><em>A</em></p>";
    let want = traits_of(&engine(), &early, body);
    assert_eq!(want, [(true, 500, 500, true)]);
    let undeclared = face("Early", "../fonts/a.woff");
    for style in [
        late.clone(),
        format!("{late}{early}"),
        format!("{early}{late}"),
        format!("{undeclared}{late}"),
    ] {
        assert_eq!(traits_of(&engine(), &style, body), want, "{style}");
    }
    // 同じエンジンで、先にすぐほどく形の本を開いても、後でほどく形の本を開いても同じ。
    for first in [&early, &late] {
        let engine = engine();
        let fonts = [("a.woff", woff(&serif_named_as(500, true), 0))];
        let chapters = [chapter(&format!("{first}{BK}"), body)];
        let _held = engine
            .session(
                Epub {
                    chapters: &chapters,
                    sheet: None,
                    fonts: &fonts,
                    encryption: None,
                }
                .open(),
            )
            .unwrap();
        assert_eq!(traits_of(&engine, &late, body), want, "{first}");
    }
}

#[test]
fn the_declared_style_decides_whether_the_slant_is_made() {
    let slanted = |font_style: &str, range: &str, italic_file: bool| {
        let style = format!(
            "@font-face {{ font-family: Bk; src: url(../fonts/a.woff); {font_style} {range} }}\n"
        );
        let fonts = [("a.woff", woff(&serif_named_as(400, italic_file), 0))];
        let chapters = [chapter(&format!("{style}{BK}"), "<p>A<em>A</em></p>")];
        let book = Epub {
            chapters: &chapters,
            sheet: None,
            fonts: &fonts,
            encryption: None,
        }
        .open();
        let mut session = engine().session(book).unwrap();
        let pages = session.layout(&LayoutSettings::default()).unwrap().pages;
        pages
            .iter()
            .flat_map(|page| &page.items)
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) => {
                    Some(g.flags().contains(crate::fonts::GlyphFlags::FAKE_ITALIC))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    for range in ["", "unicode-range: U+41;"] {
        // 斜体と宣言した面は、字体が立体でも傾けない。
        assert_eq!(
            slanted("font-style: italic;", range, false),
            [false, false],
            "{range}"
        );
        // 立体と宣言した面は、字体が斜体でも、斜体を頼む字を傾ける。
        assert_eq!(
            slanted("font-style: normal;", range, true),
            [false, true],
            "{range}"
        );
        // 宣言が無ければ字体の中身に従う。
        assert_eq!(slanted("", range, true), [false, false], "{range}");
        assert_eq!(slanted("", range, false), [false, true], "{range}");
    }
}

#[test]
fn the_same_file_declared_upright_and_italic_takes_each_slant_from_its_declaration() {
    let of = |family: &str, font_style: &str| {
        format!(
            "@font-face {{ font-family: {family}; src: url(../fonts/a.woff); \
             font-style: {font_style}; }}\n"
        )
    };
    let style = format!(
        "{}{}em.i {{ font-family: It }}",
        of("Bk", "normal"),
        of("It", "italic")
    );
    let fonts = [("a.woff", woff(&serif_named_as(400, false), 0))];
    let chapters = [chapter(
        &format!("{style}{BK}"),
        "<p><em>A</em><em class=\"i\">A</em></p>",
    )];
    let book = Epub {
        chapters: &chapters,
        sheet: None,
        fonts: &fonts,
        encryption: None,
    }
    .open();
    let mut session = engine().session(book).unwrap();
    let pages = session.layout(&LayoutSettings::default()).unwrap().pages;
    let slanted: Vec<bool> = pages
        .iter()
        .flat_map(|page| &page.items)
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) => {
                Some(g.flags().contains(crate::fonts::GlyphFlags::FAKE_ITALIC))
            }
            _ => None,
        })
        .collect();
    assert_eq!(slanted, [true, false]);
}

#[test]
fn a_font_that_cannot_be_read_at_once_is_told_too() {
    let fonts = [("x.woff", broken_woff())];
    let chapters = [chapter(
        &format!("{}{BK}", face("Bk", "../fonts/x.woff")),
        "<p>A</p>",
    )];
    let book = Epub {
        chapters: &chapters,
        sheet: None,
        fonts: &fonts,
        encryption: None,
    }
    .open();
    let mut session = engine().session(book).unwrap();
    let warnings = session.layout(&LayoutSettings::default()).unwrap().warnings;
    assert!(
        warnings
            .iter()
            .any(|w| w.kind == crate::LayoutWarningKind::ResourceFailed),
        "{warnings:?}"
    );
}

/// 描いた字と、その字の本の字体の内部の家族名。本の字体でない字は、名前が空。
fn faces_of(fonts: &[(&str, Vec<u8>)], style: &str, body: &str) -> Vec<(char, String)> {
    let chapters = [chapter(&format!("{style}{BK}"), body)];
    let book = Epub {
        chapters: &chapters,
        sheet: None,
        fonts,
        encryption: None,
    }
    .open();
    let engine = engine();
    let mut session = engine.session(book).unwrap();
    let pages = session.layout(&LayoutSettings::default()).unwrap().pages;
    let state = engine.fonts.lock();
    pages
        .iter()
        .flat_map(|page| &page.items)
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) => Some(g),
            _ => None,
        })
        .map(|g| {
            let face = state.system.db().face(g.font_id.0).unwrap();
            let name = if crate::fonts::is_book_face(face) {
                face.families[0].0.clone()
            } else {
                String::new()
            };
            (g.ch, name)
        })
        .collect()
}

/// 中身の違う、同じ字を持つ 2 つの字体。
fn twins() -> [(&'static str, Vec<u8>); 2] {
    let mut other = SERIF.to_vec();
    other.extend_from_slice(&[0; 4]);
    [("a.ttf", SERIF.to_vec()), ("b.ttf", other)]
}

#[test]
fn each_character_takes_the_face_of_its_range() {
    let style = format!(
        "{}{}",
        part("Bk", "a.ttf", "U+41"),
        part("Bk", "b.ttf", "U+42")
    );
    let drawn = faces_of(&twins(), &style, "<p>ABAB</p>");
    assert_eq!(drawn.len(), 4, "{drawn:?}");
    assert!(drawn.iter().all(|(_, face)| !face.is_empty()), "{drawn:?}");
    assert_eq!(drawn[0].1, drawn[2].1);
    assert_eq!(drawn[1].1, drawn[3].1);
    assert_ne!(drawn[0].1, drawn[1].1);
}

#[test]
fn the_face_declared_later_takes_the_characters_two_ranges_share() {
    let style = format!(
        "{}{}",
        part("Bk", "a.ttf", "U+41-42"),
        part("Bk", "b.ttf", "U+42")
    );
    let drawn = faces_of(&twins(), &style, "<p>AB</p>");
    assert!(drawn.iter().all(|(_, face)| !face.is_empty()), "{drawn:?}");
    assert_ne!(drawn[0].1, drawn[1].1);
}

#[test]
fn a_character_its_face_has_no_glyph_for_takes_the_next_face_of_the_family() {
    let fonts = [("i.ttf", INDIC.to_vec()), ("s.ttf", SERIF.to_vec())];
    let style = format!(
        "{}{}",
        part("Bk", "i.ttf", "U+0-10FFFF"),
        part("Bk", "s.ttf", "U+0-10FFFF")
    );
    let drawn = faces_of(&fonts, &style, "<p>Aก</p>");
    assert!(drawn.iter().all(|(_, face)| !face.is_empty()), "{drawn:?}");
    assert_ne!(drawn[0].1, drawn[1].1);
}

#[test]
fn a_variation_selector_or_a_joiner_outside_the_range_keeps_the_book_face() {
    let style = part("Bk", "a.ttf", "U+41-42");
    let fonts = twins();
    for body in ["<p>A\u{E0100}</p>", "<p>A\u{200D}B</p>"] {
        let drawn = faces_of(&fonts, &style, body);
        assert!(
            drawn.iter().all(|(_, face)| !face.is_empty()),
            "{body:?} {drawn:?}"
        );
    }
}

const BOMB: &[u8] = include_bytes!("../../tests/fonts/HayateTestBomb.ttf");
const ARABIC: &[u8] = include_bytes!("../../tests/fonts/rtl/HayateTestArabic.ttf");

/// 本の字体の面の内部の名前を、描いた字の並びの順に重ねず答える。
fn used(drawn: &[(char, String)]) -> Vec<&str> {
    let mut used: Vec<&str> = Vec::new();
    for (_, face) in drawn {
        if !used.contains(&face.as_str()) {
            used.push(face);
        }
    }
    used
}

#[test]
fn a_word_longer_than_a_part_keeps_changing_faces() {
    let style = format!(
        "{}{}",
        part("Bk", "a.ttf", "U+41"),
        part("Bk", "b.ttf", "U+42")
    );
    let body = format!("<p>{}</p>", "AB".repeat(1500));
    let drawn = faces_of(&twins(), &style, &body);
    assert_eq!(drawn.len(), 3000);
    assert_eq!(used(&drawn).len(), 2);
    assert!(drawn
        .iter()
        .enumerate()
        .all(|(i, (_, face))| !face.is_empty() && *face == drawn[i % 2].1));
}

#[test]
fn a_face_that_shapes_to_too_many_glyphs_gives_way_to_the_next_of_the_family() {
    let fonts = [("s.ttf", SERIF.to_vec()), ("b.ttf", BOMB.to_vec())];
    let style = format!(
        "{}{}",
        part("Bk", "s.ttf", "U+0-10FFFF"),
        part("Bk", "b.ttf", "U+3042")
    );
    let drawn = faces_of(&fonts, &style, "<p>Aあ</p>");
    assert_eq!(drawn.len(), 2, "{}", drawn.len());
    assert!(drawn.iter().all(|(_, face)| !face.is_empty()), "{drawn:?}");
    assert_eq!(drawn[0].1, drawn[1].1);
}

#[test]
fn a_file_declared_with_a_range_and_without_draws_both() {
    let style = format!(
        "{}{}",
        part("Bk", "a.ttf", "U+0-10FFFF"),
        part("Bk", "a.ttf", "U+42")
    ) + "@font-face { font-family: Whole; src: url(../fonts/a.ttf) } \
         span { font-family: Whole }";
    let drawn = faces_of(&twins(), &style, "<p>AB<span>AB</span></p>");
    assert_eq!(drawn.len(), 4, "{drawn:?}");
    assert!(drawn.iter().all(|(_, face)| !face.is_empty()), "{drawn:?}");
}

#[test]
fn an_arabic_word_takes_the_face_of_the_range_of_each_character() {
    let mut other = ARABIC.to_vec();
    other.extend_from_slice(&[0; 4]);
    let fonts = [("a.ttf", ARABIC.to_vec()), ("b.ttf", other)];
    let style = format!(
        "{}{}",
        part("Bk", "a.ttf", "U+0-10FFFF"),
        part("Bk", "b.ttf", "U+628")
    );
    let drawn = faces_of(&fonts, &style, "<p dir=\"rtl\">\u{633}\u{628}\u{633}</p>");
    assert!(drawn.iter().all(|(_, face)| !face.is_empty()), "{drawn:?}");
    assert_eq!(used(&drawn).len(), 2, "{drawn:?}");
}

#[test]
fn digits_of_another_face_in_a_right_to_left_line_keep_their_face() {
    let fonts = [("a.ttf", ARABIC.to_vec()), ("d.ttf", SERIF.to_vec())];
    let style = format!(
        "{}{}",
        part("Bk", "a.ttf", "U+600-6FF, U+20"),
        part("Bk", "d.ttf", "U+30-39")
    );
    let body = "<p dir=\"rtl\">\u{633}\u{628} 12 \u{633}\u{628}</p>";
    let drawn = faces_of(&fonts, &style, body);
    assert!(drawn.iter().all(|(_, face)| !face.is_empty()), "{drawn:?}");
    let face = |wanted: char| drawn.iter().find(|(c, _)| *c == wanted).unwrap().1.clone();
    assert_eq!(face('1'), face('2'));
    assert_ne!(face('1'), face('\u{633}'));
}

#[test]
fn upright_characters_of_a_vertical_line_take_the_face_of_their_range() {
    let style = format!(
        "html {{ writing-mode: vertical-rl }} p {{ text-orientation: upright }} {}{}",
        part("Bk", "a.ttf", "U+41"),
        part("Bk", "b.ttf", "U+42")
    );
    let drawn = faces_of(&twins(), &style, "<p>ABAB</p>");
    assert_eq!(drawn.len(), 4, "{drawn:?}");
    assert!(drawn.iter().all(|(_, face)| !face.is_empty()), "{drawn:?}");
    assert_eq!(used(&drawn).len(), 2, "{drawn:?}");
}

#[test]
fn looking_at_a_pair_of_punctuation_leaves_the_other_faces_packed() {
    let fonts = [("s.woff", woff(SERIF, 0)), ("i.woff", woff(INDIC, 0))];
    let style = format!(
        "{}{}{BK}",
        part("Bk", "s.woff", "U+0-10FFFF"),
        part("Bk", "i.woff", "U+0E00-0E7F")
    );
    let book = Epub {
        chapters: &[chapter(&style, "<p>A.) (.B \"C\",</p>")],
        sheet: None,
        fonts: &fonts,
        encryption: None,
    }
    .open();
    let engine = engine();
    let mut session = engine.session(book).unwrap();
    session.layout(&LayoutSettings::default()).unwrap();
    assert_eq!(engine.fonts.lazy_fonts(), (1, 2));
}

/// 空白も範囲を見る。前の字の面の範囲に無い空白は、範囲に持つ同じ家族の面で組む。
#[test]
fn a_space_takes_the_face_whose_range_has_it() {
    let style = format!(
        "{}{}",
        part("Bk", "a.ttf", "U+41"),
        part("Bk", "b.ttf", "U+20")
    );
    let drawn = faces_of(&twins(), &style, "<p>A A</p>");
    assert!(drawn.iter().all(|(_, face)| !face.is_empty()), "{drawn:?}");
    let spaces: Vec<_> = drawn.iter().filter(|(c, _)| *c == ' ').collect();
    assert!(
        spaces.iter().all(|(_, face)| *face != drawn[0].1),
        "{drawn:?}"
    );
}

/// 同じ家族の面がほどけないときは、次の家族でなく同じ組の次の面で組み、知らせを残す。
#[test]
fn a_face_that_cannot_be_expanded_gives_way_to_the_next_face_of_the_family() {
    let fonts = [("s.ttf", SERIF.to_vec()), ("bad.woff", broken_woff())];
    let style = format!(
        "{}{}{BK}",
        part("Bk", "s.ttf", "U+0-10FFFF"),
        part("Bk", "bad.woff", "U+0-FF")
    );
    let book = Epub {
        chapters: &[chapter(&style, "<p>A</p>")],
        sheet: None,
        fonts: &fonts,
        encryption: None,
    }
    .open();
    let engine = engine();
    let mut session = engine.session(book).unwrap();
    let layout = session.layout(&LayoutSettings::default()).unwrap();
    assert!(layout
        .warnings
        .iter()
        .any(|w| w.kind == crate::LayoutWarningKind::ResourceFailed));
    let glyph = layout
        .pages
        .iter()
        .flat_map(|page| &page.items)
        .find_map(|item| match item {
            DisplayItem::Glyph(g) => Some(g),
            _ => None,
        })
        .expect("a glyph");
    assert_ne!(glyph.glyph_id, 0);
    let state = engine.fonts.lock();
    let face = state.system.db().face(glyph.font_id.0).unwrap();
    assert!(crate::fonts::is_book_face(face));
}

/// 描いた字を左から順に並べた列と、字ごとの本の字体の面の名前と太さ。
fn placed(fonts: &[(&str, Vec<u8>)], style: &str, body: &str) -> Vec<(char, String, u16)> {
    let chapters = [chapter(style, body)];
    let book = Epub {
        chapters: &chapters,
        sheet: None,
        fonts,
        encryption: None,
    }
    .open();
    let engine = engine();
    let mut session = engine.session(book).unwrap();
    let pages = session.layout(&LayoutSettings::default()).unwrap().pages;
    let state = engine.fonts.lock();
    let mut glyphs: Vec<_> = pages
        .iter()
        .flat_map(|page| &page.items)
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) => Some(g),
            _ => None,
        })
        .collect();
    glyphs.sort_by(|a, b| (a.y, a.x).partial_cmp(&(b.y, b.x)).unwrap());
    glyphs
        .iter()
        .map(|g| {
            let face = state.system.db().face(g.font_id.0).unwrap();
            let name = if crate::fonts::is_book_face(face) {
                face.families[0].0.clone()
            } else {
                String::new()
            };
            (g.ch, name, g.weight.0)
        })
        .collect()
}

#[test]
fn ranges_do_not_reorder_a_right_to_left_line_with_other_characters() {
    let fonts = [("a.ttf", ARABIC.to_vec()), ("s.ttf", SERIF.to_vec())];
    let body = "<p dir=\"rtl\">\u{633}\u{628} ab, 12 (cd) \u{633}\u{628}</p>";
    let ranged = format!(
        "{}{}{BK}",
        part("Bk", "a.ttf", "U+600-6FF"),
        part("Latin", "s.ttf", "U+0-7F")
    );
    let ranged = ranged.replace(BK, "p { font-family: Bk, Latin }");
    // 本の面の `ب` は字形が 2 つになるので、続く同じ字は 1 つに数える。
    let order = |style: &str| -> Vec<char> {
        let mut chars: Vec<char> = placed(&fonts, style, body).iter().map(|g| g.0).collect();
        chars.dedup();
        chars
    };
    assert_eq!(order(&ranged), order(""));
}

#[test]
fn a_space_after_a_character_outside_every_range_takes_the_face_of_its_range() {
    let style = format!(
        "{}{}{BK}",
        part("Bk", "a.ttf", "U+41"),
        part("Bk", "b.ttf", "U+20")
    );
    let drawn = placed(&twins(), &style, "<p>A x y</p>");
    let spaces: Vec<&str> = drawn
        .iter()
        .filter(|g| g.0 == ' ')
        .map(|g| g.1.as_str())
        .collect();
    let a = drawn.iter().find(|g| g.0 == 'A').unwrap().1.as_str();
    assert_eq!(spaces.len(), 2, "{drawn:?}");
    assert!(
        spaces.iter().all(|face| !face.is_empty() && *face != a),
        "{drawn:?}"
    );
}

#[test]
fn a_range_of_a_later_name_of_the_list_is_followed() {
    let style = format!(
        "{}{}{}p {{ font-family: First, Second, Third }}",
        part("First", "a.ttf", "U+41"),
        part("Second", "a.ttf", "U+42"),
        part("Third", "b.ttf", "U+43"),
    );
    let drawn = placed(&twins(), &style, "<p>ABC</p>");
    assert!(drawn.iter().all(|g| !g.1.is_empty()), "{drawn:?}");
    assert_eq!(drawn[0].1, drawn[1].1, "{drawn:?}");
    assert_ne!(drawn[0].1, drawn[2].1, "{drawn:?}");
}

#[test]
fn each_face_of_the_list_is_drawn_with_its_own_weight() {
    let fonts = [
        ("m.ttf", serif_named_as(500, false)),
        ("r.ttf", SERIF.to_vec()),
    ];
    let face = |family: &str, file: &str, range: &str| {
        format!(
            "@font-face {{ font-family: {family}; src: url(../fonts/{file}); \
             font-weight: 400; unicode-range: {range}; }}\n"
        )
    };
    // 同じ family の面でも、太さは面ごと。
    let style = format!(
        "{}{}{BK}",
        face("Bk", "m.ttf", "U+41"),
        face("Bk", "r.ttf", "U+42")
    );
    let drawn = placed(&fonts, &style, "<p>ABAB</p>");
    let weights: Vec<u16> = drawn.iter().map(|g| g.2).collect();
    assert_eq!(weights, [500, 400, 500, 400], "{drawn:?}");
}

#[test]
fn a_right_to_left_word_takes_single_characters_from_a_later_face_in_order() {
    let mut other = ARABIC.to_vec();
    other.extend_from_slice(&[0; 4]);
    let fonts = [("a.ttf", ARABIC.to_vec()), ("b.ttf", other)];
    // 後の宣言の面が `ب` を受け持ち、`س` はその範囲の外なので前の宣言の面に差し替わる。
    let style = format!(
        "{}{}{BK}",
        part("Bk", "a.ttf", "U+600-6FF"),
        part("Bk", "b.ttf", "U+628")
    );
    let body = "<p dir=\"rtl\">\u{633}\u{628}\u{633}</p>";
    let one = format!("{}{BK}", part("Bk", "a.ttf", "U+600-6FF"));
    let drawn = placed(&fonts, &style, body);
    let order = |drawn: &[(char, String, u16)]| -> Vec<char> {
        let mut chars: Vec<char> = drawn.iter().map(|g| g.0).collect();
        chars.dedup();
        chars
    };
    assert_eq!(order(&drawn), order(&placed(&fonts, &one, body)));
    let faces = |wanted: char| -> Vec<&str> {
        drawn
            .iter()
            .filter(|g| g.0 == wanted)
            .map(|g| g.1.as_str())
            .collect()
    };
    let (s, b) = (faces('\u{633}'), faces('\u{628}'));
    assert!(
        s.iter().all(|face| !face.is_empty() && *face == s[0]),
        "{drawn:?}"
    );
    assert!(
        b.iter().all(|face| !face.is_empty() && *face != s[0]),
        "{drawn:?}"
    );
}

#[test]
fn a_short_japanese_word_keeps_to_the_range_of_each_face() {
    let mut other = SERIF.to_vec();
    other.extend_from_slice(&[0; 4]);
    let fonts = [
        ("a.ttf", ARABIC.to_vec()),
        ("b.ttf", SERIF.to_vec()),
        ("c.ttf", other),
    ];
    // 先の面はかなを持たず、次の面は中身には全部の字があるが、範囲は「た」だけ。
    let style = format!(
        "{}{}{}p {{ font-family: A, B, C }}",
        part("A", "a.ttf", "U+0-10FFFF"),
        part("B", "b.ttf", "U+305F"),
        part("C", "c.ttf", "U+0-10FFFF"),
    );
    for word in ["た。", "たた。", "たたた。", "た。。"] {
        let drawn = placed(&fonts, &style, &format!("<p>{word}</p>"));
        let face_of = |wanted: char| -> Vec<&str> {
            drawn
                .iter()
                .filter(|g| g.0 == wanted)
                .map(|g| g.1.as_str())
                .collect()
        };
        let (ta, stop) = (face_of('た'), face_of('。'));
        assert!(!ta.is_empty() && !stop.is_empty(), "{drawn:?}");
        assert!(
            stop.iter().all(|face| !ta.contains(face)),
            "{word}: {drawn:?}"
        );
    }
}

#[test]
fn a_ruby_reading_follows_the_ranges_of_a_face_list() {
    let mut other = SERIF.to_vec();
    other.extend_from_slice(&[0; 4]);
    let fonts = [("a.ttf", SERIF.to_vec()), ("b.ttf", other)];
    let style = format!(
        "{}{}p {{ font-family: A, B }}",
        part("A", "a.ttf", "U+305F"),
        part("B", "b.ttf", "U+0-10FFFF"),
    );
    let drawn = placed(&fonts, &style, "<p><ruby>漢<rt>たか</rt></ruby></p>");
    let face_of = |wanted: char| {
        drawn
            .iter()
            .find(|g| g.0 == wanted)
            .map(|g| g.1.clone())
            .unwrap_or_else(|| panic!("{drawn:?}"))
    };
    assert_ne!(face_of('た'), face_of('か'), "{drawn:?}");
    assert_eq!(face_of('か'), face_of('漢'), "{drawn:?}");
}
