//! 本の言語（と設定の既定の言語）が、組版で漢字の代わりの字体を選ぶところまで届く試験の道具と試験。
//!
//! 道具の `assert_reaches_layout` は、どの入口から開いた本にも使う。OS の言語が日本語でない
//! 機械（`en-US`・`zh-CN`・`ko`）で、3 つの OS の表のそれぞれで、本が決めた地域の家族が漢字に
//! 選ばれることを確かめる。

use crate::book::Book;
use crate::book::{BookParts, ChapterPart};
use crate::font_order::{HanForm, Os};
use crate::fonts::FontSystem;
use crate::{LayoutSettings, WritingMode};
use fontdb::{Database, Language, Weight};
use unicode_script::{Script, UnicodeScript};

/// 3 つの OS の表が漢字に選ぶ家族（字体が漢字の字形を全部は持たないときに、表が決めるもの）。
pub(crate) fn expected_family(os: Os, han: HanForm) -> &'static str {
    match (os, han) {
        (Os::Unix, HanForm::Ja) => "Noto Sans CJK JP",
        (Os::Unix, HanForm::Ko) => "Noto Sans CJK KR",
        (Os::Unix, HanForm::Sc) => "Noto Sans CJK SC",
        (Os::Unix, HanForm::Tc) => "Noto Sans CJK TC",
        (Os::Unix, HanForm::Hk) => "Noto Sans CJK HK",
        (Os::Windows, HanForm::Ja) => "Yu Gothic",
        (Os::Windows, HanForm::Ko) => "Malgun Gothic",
        (Os::Windows, HanForm::Sc) => "Microsoft YaHei UI",
        (Os::Windows, HanForm::Tc) => "Microsoft JhengHei UI",
        (Os::Windows, HanForm::Hk) => "MingLiU_HKSCS",
        (Os::Macos, HanForm::Ja) => "Hiragino Sans",
        (Os::Macos, HanForm::Ko) => "Apple SD Gothic Neo",
        (Os::Macos, HanForm::Sc) => "PingFang SC",
        (Os::Macos, HanForm::Tc) => "PingFang TC",
        (Os::Macos, HanForm::Hk) => "PingFang HK",
    }
}

/// 合成の面に、表が漢字に選ぶ家族（`FACES` に無いもの）を足した字体の一覧。足す面は、`FACES` の最初の面を
/// 写して家族名だけを変える（字形は同じで、どの家族が選ばれたかだけが違う）。
fn database() -> Database {
    let mut db = Database::new();
    let ids = crate::test_faces::install(&mut db);
    let template = db.face(ids[0]).expect("面がある").clone();
    for os in [Os::Unix, Os::Windows, Os::Macos] {
        for han in [
            HanForm::Ja,
            HanForm::Ko,
            HanForm::Sc,
            HanForm::Tc,
            HanForm::Hk,
        ] {
            let family = expected_family(os, han);
            let known = db
                .faces()
                .any(|f| f.families.iter().any(|(n, _)| n == family) && f.weight == Weight(400));
            if known {
                continue;
            }
            let mut info = template.clone();
            info.families = vec![(family.to_string(), Language::English_UnitedStates)];
            info.post_script_name = format!("{family}-400");
            info.weight = Weight(400);
            db.push_face_info(info);
        }
    }
    db
}

pub(crate) fn font_system(os: Os, locale: &str) -> FontSystem {
    crate::fonts::new_font_system(locale.to_string(), database()).with_os(os)
}

/// 本の最初の漢字の字形が、どの家族の面で組まれたか。漢字の字形を持たない家族（アラビア文字の面）を指定して、表に頼る設定で組む。
pub(crate) fn first_han_family(
    book: &Book,
    os: Os,
    locale: &str,
    default_language: Option<&str>,
) -> String {
    let mut fs = font_system(os, locale);
    let settings = LayoutSettings {
        font_family: "Noto Sans Arabic".to_string(),
        writing_mode: Some(WritingMode::Horizontal),
        default_language: default_language.map(str::to_string),
        ..LayoutSettings::default()
    };
    for (index, chapter) in book.chapters.iter().enumerate() {
        let plain: Vec<char> = crate::html::parse_chapter(&chapter.xhtml, &chapter.href)
            .plain_text
            .chars()
            .collect();
        let outcome = super::layout_chapter(&mut fs, book, index, &settings, &[]);
        for page in &outcome.pages {
            for item in &page.items {
                let crate::display::DisplayItem::Glyph(glyph) = item else {
                    continue;
                };
                if plain
                    .get(glyph.char_offset as usize)
                    .is_some_and(|c| is_han(*c))
                {
                    let face = fs.db().face(glyph.font_id.0).expect("面がある");
                    return face.families[0].0.clone();
                }
            }
        }
    }
    panic!("漢字の字形が組まれていない: {:?}", fs.db().faces().count());
}

fn is_han(c: char) -> bool {
    c.script() == Script::Han
}

/// OS の言語が日本語でない機械で、3 つの OS の表のそれぞれで、本の言語が決める地域の家族で漢字が
/// 組まれる。同じ本を地域の違う設定の既定の言語で組んでも、本の言語が勝つ。
pub(crate) fn assert_reaches_layout(book: &Book, want: HanForm) {
    for os in [Os::Unix, Os::Windows, Os::Macos] {
        for locale in ["en-US", "zh-CN", "ko"] {
            for default in [None, Some("ko"), Some("zh-TW")] {
                assert_eq!(
                    first_han_family(book, os, locale, default),
                    expected_family(os, want),
                    "{os:?} {locale} {default:?}"
                );
            }
        }
    }
}

/// 入口で開いた本のメタデータ（言語）が、組版で漢字の字体を選ぶところまで届く。本そのものは、
/// 本が名指しする字体や書き方で組みが変わりうるので、同じメタデータを持つ素朴な本で確かめる。
pub(crate) fn assert_metadata_reaches_layout(opened: &Book, want: HanForm) {
    assert_eq!(opened.han_form(), Some(want));
    let mut plain = BookParts {
        title: "題".into(),
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: "<html><body><p>漢字の本文です。</p></body></html>"
                .to_string()
                .into(),
            linear: true,
            spine_index: 0,
            idref: None,
            semantic_types: Vec::new(),
            continued: false,
            itemref_id: None,
            marks: Default::default(),
        }],
        ..BookParts::default()
    };
    plain.metadata = opened.metadata.clone();
    let plain = plain.into_book();
    assert_reaches_layout(&plain, want);
}

/// 字体が表の家族の合成の面だけの `Engine`（システムの字体は読まない）。`BookSession` を通る道を、
/// `layout_chapter` を直接呼ぶ試験と同じ字体で確かめるために使う。
#[cfg(test)]
pub(crate) fn engine_with_table_fonts() -> crate::Engine {
    let engine = crate::Engine::builder()
        .system_fonts(false)
        .max_layout_threads(4)
        .build();
    {
        let mut state = engine.fonts.lock();
        for face in database().faces() {
            state.system.db_mut().push_face_info(face.clone());
        }
        state.refresh_environment_key();
    }
    engine
}

/// 素朴な本（漢字だけの章を持つ。かなは表のほかの行を通るので、地域で家族が変わる漢字だけにする）。
#[cfg(test)]
pub(crate) fn plain_book(language: Option<&str>, chapters: usize) -> Book {
    let mut book = BookParts {
        title: "題".into(),
        chapters: (0..chapters)
            .map(|spine_index| ChapterPart {
                href: format!("c{spine_index}.xhtml"),
                // 並行の組版になる大きさ（章の合計が 16 KiB 以上）にする。
                xhtml: format!(
                    "<html><body><p>{}</p></body></html>",
                    "漢字本文".repeat(400)
                )
                .into(),
                linear: true,
                spine_index,
                idref: None,
                semantic_types: Vec::new(),
                continued: false,
                itemref_id: None,
                marks: Default::default(),
            })
            .collect(),
        ..BookParts::default()
    };
    book.metadata.language = language.map(str::to_string);
    book.into_book()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::Format;
    use std::io::Write;

    const HAN_TEXT: &str = "漢字の本文です。";
    /// 青空文庫の形（題、作者、空行、本文）。
    const AOZORA: &str = "題\n作者\n\n漢字の本文です。\n";

    fn zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, bytes) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn the_tables_agree_with_the_expected_families() {
        // 道具の表が、字体の順の表（`font_order`）と食い違うと、ほかの試験が意味を失う。
        let db = database();
        for os in [Os::Unix, Os::Windows, Os::Macos] {
            for han in [
                HanForm::Ja,
                HanForm::Ko,
                HanForm::Sc,
                HanForm::Tc,
                HanForm::Hk,
            ] {
                let request = crate::font_order::Request {
                    family: fontdb::Family::Name("Nosuch"),
                    monospace: false,
                    mincho: false,
                    weight: Weight(400),
                    stretch: fontdb::Stretch::Normal,
                    style: fontdb::Style::Normal,
                };
                let order = crate::font_order::candidates(
                    &db,
                    os,
                    &[crate::fonts::BOOK_FAMILY_MARKER],
                    han,
                    &request,
                    &[Script::Han],
                    "見",
                );
                let first = db.face(*order.first().unwrap()).unwrap();
                assert_eq!(
                    first.families[0].0,
                    expected_family(os, han),
                    "{os:?} {han:?}"
                );
            }
        }
    }

    #[cfg(feature = "aozora")]
    #[test]
    fn text_reaches_layout() {
        let book = crate::open_bytes(AOZORA.as_bytes(), Format::Aozora).unwrap();
        assert_eq!(book.han_form(), Some(HanForm::Ja));
        assert_reaches_layout(&book, HanForm::Ja);
    }

    /// EPUB は `dc:language` を `language` と `languages` に入れる。最初のものが地域を決めなくても、
    /// 次のものが決める。
    #[cfg(feature = "epub")]
    #[test]
    fn epub_reaches_layout() {
        let opf = |languages: &str| {
            format!(
                r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">urn:x</dc:identifier><dc:title>題</dc:title>{languages}</metadata><manifest><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c"/></spine></package>"#
            )
        };
        let chapter = format!(
            r#"<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml"><body><p>{HAN_TEXT}</p></body></html>"#
        );
        for (languages, want) in [
            ("<dc:language>ko</dc:language>", HanForm::Ko),
            (
                "<dc:language>en</dc:language><dc:language>zh-Hans</dc:language>",
                HanForm::Sc,
            ),
        ] {
            let opf = opf(languages);
            let bytes = zip_bytes(&[
                ("mimetype", b"application/epub+zip"),
                (
                    "META-INF/container.xml",
                    br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="o.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
                ),
                ("o.opf", opf.as_bytes()),
                ("c.xhtml", chapter.as_bytes()),
            ]);
            let book = crate::open_bytes(&bytes, Format::Epub).unwrap();
            assert_eq!(book.han_form(), Some(want), "{languages}");
            assert_reaches_layout(&book, want);
        }
    }

    /// コミックは `ComicInfo.xml` の `LanguageISO` を本の言語にする。コミックの本は画像のページで字を
    /// 組まないので、開いた本の言語が組版の選びまで届くことは、素朴な本に写して確かめる。
    #[cfg(feature = "comic")]
    #[test]
    fn comic_reaches_layout() {
        let bytes = zip_bytes(&[
            (
                "ComicInfo.xml",
                b"<ComicInfo><Title>t</Title><LanguageISO>zh-TW</LanguageISO></ComicInfo>",
            ),
            ("1.png", b"\x89PNG\r\n\x1a\n"),
        ]);
        let book = crate::open_bytes(&bytes, Format::Cbz).unwrap();
        assert_eq!(book.han_form(), Some(HanForm::Tc));
        assert_metadata_reaches_layout(&book, HanForm::Tc);
    }

    #[cfg(feature = "fb2")]
    #[test]
    fn fb2_reaches_layout() {
        let fb2 = format!(
            "<FictionBook><description><title-info><book-title>題</book-title><lang>ko</lang></title-info></description><body><section><p>{HAN_TEXT}</p></section></body></FictionBook>"
        );
        let book = crate::open_bytes(fb2.as_bytes(), Format::Fb2).unwrap();
        assert_eq!(book.han_form(), Some(HanForm::Ko));
        assert_reaches_layout(&book, HanForm::Ko);
    }

    #[cfg(feature = "web")]
    #[test]
    fn webpub_reaches_layout() {
        let manifest = r#"{"metadata":{"title":"題","language":"zh-Hant"},"readingOrder":[{"href":"c1.xhtml","type":"application/xhtml+xml","title":"一"}]}"#;
        let chapter = format!(
            "<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>{HAN_TEXT}</p></body></html>"
        );
        let bytes = zip_bytes(&[
            ("manifest.json", manifest.as_bytes()),
            ("c1.xhtml", chapter.as_bytes()),
        ]);
        let book = crate::open_bytes(&bytes, Format::Webpub).unwrap();
        assert_eq!(book.han_form(), Some(HanForm::Tc));
        assert_reaches_layout(&book, HanForm::Tc);
    }

    /// 言語を持たない入口（HTML・Markdown）では、設定の既定の言語が使われる。持たなければ OS の言語。
    /// 章の中の `lang`（`<html lang>` を含む）は本の言語（メタデータ）にならない。要素の言語は、章の
    /// 中の字にだけ効く（`element_language_tests` で確かめる）。
    #[cfg(all(feature = "web", feature = "markup"))]
    #[test]
    fn html_and_markdown_use_the_default_language_then_the_system() {
        let html = format!("<html><body><p>{HAN_TEXT}</p></body></html>");
        let markdown = format!("{HAN_TEXT}\n");
        for book in [
            crate::open_bytes(html.as_bytes(), Format::Html).unwrap(),
            crate::open_bytes(markdown.as_bytes(), Format::Markdown).unwrap(),
        ] {
            assert_eq!(book.han_form(), None);
            for os in [Os::Unix, Os::Windows, Os::Macos] {
                // 既定の言語が無ければ、OS の言語。
                assert_eq!(
                    first_han_family(&book, os, "zh-CN", None),
                    expected_family(os, HanForm::Sc)
                );
                assert_eq!(
                    first_han_family(&book, os, "en-US", None),
                    expected_family(os, HanForm::Ja)
                );
                // 既定の言語は、OS の言語に勝つ。決められない既定の言語は、無いのと同じ。
                assert_eq!(
                    first_han_family(&book, os, "zh-CN", Some("ko")),
                    expected_family(os, HanForm::Ko)
                );
                assert_eq!(
                    first_han_family(&book, os, "zh-CN", Some("xx")),
                    expected_family(os, HanForm::Sc)
                );
            }
        }
    }

    /// 本の言語は、既定の言語にも OS の言語にも勝つ。`languages` は `language` が決めないときだけ見る。
    #[test]
    fn the_book_language_wins_and_languages_is_read_after_language() {
        // 章の中の `lang` を持たない本で確かめる（青空文庫の章は `<html lang="ja">` を持ち、
        // 要素の言語が本の言語に勝つ）。
        let mut book = plain_book(None, 1);
        book.metadata.language = Some("zh-TW".to_string());
        assert_reaches_layout(&book, HanForm::Tc);
        // 地域を決めない言語は飛ばし、次の言語を見る。
        book.metadata.language = Some("en".to_string());
        book.metadata.languages = vec!["en".to_string(), "ko".to_string(), "ja".to_string()];
        assert_eq!(book.han_form(), Some(HanForm::Ko));
        assert_reaches_layout(&book, HanForm::Ko);
        // `language` が決めるなら、`languages` は見ない。
        book.metadata.language = Some("ja".to_string());
        assert_eq!(book.han_form(), Some(HanForm::Ja));
        // どれも決めなければ、本の言語は無いのと同じ。
        book.metadata.language = None;
        book.metadata.languages = vec!["en".to_string(), "".to_string()];
        assert_eq!(book.han_form(), None);
    }

    /// 言語の無い本で、設定の既定の言語が OS の言語に勝つ。決められない既定の言語は無いのと同じで、
    /// OS の言語も決めなければ日本。入口の feature によらず、いつも走る。
    #[test]
    fn the_default_language_decides_when_the_book_has_none() {
        let book = plain_book(None, 1);
        for os in [Os::Unix, Os::Windows, Os::Macos] {
            for (locale, default, want) in [
                ("en-US", None, HanForm::Ja),
                ("zh-CN", None, HanForm::Sc),
                ("ko", None, HanForm::Ko),
                ("zh-CN", Some("ko"), HanForm::Ko),
                ("en-US", Some("zh-TW"), HanForm::Tc),
                ("en-US", Some("zh-Hant-HK"), HanForm::Hk),
                // 決められない既定の言語は無いのと同じ。
                ("zh-CN", Some("xx"), HanForm::Sc),
                ("zh-CN", Some("en"), HanForm::Sc),
                ("zh-CN", Some(""), HanForm::Sc),
                ("en-US", Some("not a tag"), HanForm::Ja),
            ] {
                assert_eq!(
                    first_han_family(&book, os, locale, default),
                    expected_family(os, want),
                    "{os:?} {locale} {default:?}"
                );
            }
        }
        // 本が地域を決めない言語（`en`）しか持たなくても、既定の言語が使われる。
        let english = plain_book(Some("en"), 1);
        assert_eq!(
            first_han_family(&english, Os::Unix, "zh-CN", Some("ko")),
            expected_family(Os::Unix, HanForm::Ko)
        );
    }

    /// `BookSession`（本全体の並行の組版・1 章の組版）と `layout_chapter` を直接呼ぶ道が、同じ字体を選ぶ。
    /// 並行の組版は、作業用の字体の一覧を作って組む。
    #[test]
    fn the_session_paths_choose_the_same_family() {
        let engine = engine_with_table_fonts();
        let family_of = |pages: &[crate::Page]| -> Vec<String> {
            let state = engine.fonts.lock();
            let mut out = Vec::new();
            for page in pages {
                for item in &page.items {
                    if let crate::display::DisplayItem::Glyph(g) = item {
                        let face = state.system.db().face(g.font_id.0).expect("面がある");
                        let name = face.families[0].0.clone();
                        if !out.contains(&name) {
                            out.push(name);
                        }
                    }
                }
            }
            out
        };
        for (language, default, want) in [
            (Some("ko"), None, HanForm::Ko),
            (Some("zh-TW"), Some("ko"), HanForm::Tc),
            (None, Some("ko"), HanForm::Ko),
            (None, Some("zh-Hans"), HanForm::Sc),
            (None, None, HanForm::Ja),
        ] {
            // 章が複数あると、並行の組版になる。
            let book = std::sync::Arc::new(plain_book(language, 6));
            let settings = LayoutSettings {
                font_family: "Noto Sans Arabic".to_string(),
                writing_mode: Some(WritingMode::Horizontal),
                default_language: default.map(str::to_string),
                ..LayoutSettings::default()
            };
            let mut session = engine.session(book).unwrap();
            let whole = session.layout(&settings).unwrap();
            assert!(
                session.has_workers(),
                "並行の組版の作業用の字体の一覧が残る"
            );
            let one = session.layout_chapter(3, &settings).unwrap();
            let expected = vec![expected_family(Os::HOST, want).to_string()];
            assert_eq!(
                family_of(&whole.pages),
                expected,
                "{language:?} {default:?}"
            );
            assert_eq!(family_of(&one.pages), expected, "{language:?} {default:?}");
        }
    }

    /// `languages` は先頭の 16 個までしか読まない。決める言語が 17 番目にあっても、決まらない。
    #[test]
    fn only_the_first_sixteen_languages_are_read() {
        let mut book = plain_book(None, 1);
        book.metadata.languages = (0..16).map(|_| "en".to_string()).collect();
        book.metadata.languages.push("ko".to_string());
        assert_eq!(book.han_form(), None);
        book.metadata.languages[15] = "ko".to_string();
        assert_eq!(book.han_form(), Some(HanForm::Ko));
        // 読まない言語は、組版にも鍵にも効かない。
        book.metadata.languages[15] = "en".to_string();
        assert_eq!(
            first_han_family(&book, Os::Unix, "zh-CN", None),
            expected_family(Os::Unix, HanForm::Sc)
        );
    }
}
