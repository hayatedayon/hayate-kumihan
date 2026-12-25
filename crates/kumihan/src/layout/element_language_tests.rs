//! 要素の `xml:lang`・`lang` が、漢字の字形の家族を選ぶところまで届く。
//!
//! 字体が漢字の字形を持たない家族（アラビア文字の面）を指定し、表が決める家族を見る。字ごとに
//! 家族を調べるので、本文の字は互いに違う字にする。

use super::book_language_tests::{expected_family, font_system};
use crate::book::Book;
use crate::book::{BookParts, ChapterPart};
use crate::font_order::{HanForm, Os};
use crate::{LayoutSettings, WritingMode};
use std::collections::HashMap;

/// `<style>` の中身は、本の CSS として渡す（章の中の `<style>` は組版が読まない）。
pub(super) fn book_of(xhtml: &str) -> Book {
    let mut css = String::new();
    let mut body = String::new();
    let mut rest = xhtml;
    while let Some(start) = rest.find("<style>") {
        let after = &rest[start + "<style>".len()..];
        let end = after.find("</style>").expect("style が閉じている");
        body.push_str(&rest[..start]);
        css.push_str(&after[..end]);
        rest = &after[end + "</style>".len()..];
    }
    body.push_str(rest);
    BookParts {
        title: "題".into(),
        css,
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: body,
            linear: true,
            spine_index: 0,
            idref: None,
            semantic_types: Vec::new(),
            continued: false,
            itemref_id: None,
        }],
        ..BookParts::default()
    }
    .into_book()
}

/// 字（本文の字）ごとの、最初の字形の家族。
pub(super) fn families_with(
    book: &Book,
    os: Os,
    locale: &str,
    settings: LayoutSettings,
) -> HashMap<char, String> {
    let mut fs = font_system(os, locale);
    let settings = LayoutSettings {
        font_family: "Noto Sans Arabic".to_string(),
        ..settings
    };
    let plain: Vec<char> = crate::html::parse_chapter(&book.chapters[0].xhtml, "c.xhtml")
        .plain_text
        .chars()
        .collect();
    let outcome = super::layout_chapter(&mut fs, book, 0, &settings, &[]);
    let mut out = HashMap::new();
    for page in &outcome.pages {
        for item in &page.items {
            let crate::display::DisplayItem::Glyph(glyph) = item else {
                continue;
            };
            if let Some(c) = plain.get(glyph.char_offset as usize) {
                let face = fs.db().face(glyph.font_id.0).expect("面がある");
                out.entry(*c).or_insert_with(|| face.families[0].0.clone());
            }
        }
    }
    out
}

pub(super) fn families(
    xhtml: &str,
    os: Os,
    locale: &str,
    default_language: Option<&str>,
) -> HashMap<char, String> {
    families_with(
        &book_of(xhtml),
        os,
        locale,
        LayoutSettings {
            writing_mode: Some(WritingMode::Horizontal),
            default_language: default_language.map(str::to_string),
            ..LayoutSettings::default()
        },
    )
}

/// 3 つの OS で、字ごとの期待する地域を確かめる。`rest` は、言語を持たない字の地域（なければ OS の言語）。
fn assert_regions(xhtml: &str, locale: &str, default: Option<&str>, want: &[(char, HanForm)]) {
    for os in [Os::Unix, Os::Windows, Os::Macos] {
        let got = families(xhtml, os, locale, default);
        for (c, han) in want {
            assert_eq!(
                got.get(c).map(String::as_str),
                Some(expected_family(os, *han)),
                "{os:?} {locale} {default:?} {c}: {xhtml}"
            );
        }
    }
}

#[test]
fn a_span_language_decides_the_region_inside_it_only() {
    assert_regions(
        "<html><body><p>文<span lang=\"ko\">本</span>語</p></body></html>",
        "en-US",
        None,
        &[
            ('文', HanForm::Ja),
            ('本', HanForm::Ko),
            ('語', HanForm::Ja),
        ],
    );
}

#[test]
fn the_element_language_wins_over_the_book_default_and_the_system() {
    for locale in ["en-US", "zh-CN", "ko"] {
        for default in [None, Some("ko"), Some("zh-TW")] {
            assert_regions(
                "<html><body><p>文<span lang=\"zh-Hant-HK\">本</span>語<span xml:lang=\"zh-CN\">字</span></p></body></html>",
                locale,
                default,
                &[('本', HanForm::Hk), ('字', HanForm::Sc)],
            );
        }
    }
}

#[test]
fn the_language_is_inherited_and_a_nested_one_wins() {
    assert_regions(
        "<html><body><div lang=\"ko\"><p>文<em>本</em><span lang=\"zh-TW\">語</span>字</p></div></body></html>",
        "en-US",
        None,
        &[
            ('文', HanForm::Ko),
            ('本', HanForm::Ko),
            ('語', HanForm::Tc),
            ('字', HanForm::Ko),
        ],
    );
}

#[test]
fn a_language_without_a_han_form_and_an_empty_one_leave_it_to_the_outer_element() {
    assert_regions(
        "<html><body><div lang=\"ko\"><p>文<span lang=\"en\">本</span><span lang=\"\">語</span><span lang=\"xx\">字</span></p></div></body></html>",
        "en-US",
        None,
        &[
            ('文', HanForm::Ko),
            ('本', HanForm::Ko),
            ('語', HanForm::Ko),
            ('字', HanForm::Ko),
        ],
    );
}

#[test]
fn xml_lang_is_read_before_lang_on_the_same_element() {
    assert_regions(
        "<html><body><p>文<span lang=\"ko\" xml:lang=\"zh-TW\">本</span></p></body></html>",
        "en-US",
        None,
        &[('本', HanForm::Tc)],
    );
}

#[test]
fn all_does_not_erase_the_language() {
    for all in ["initial", "unset", "inherit"] {
        let xhtml = format!(
            "<html><head><style>span {{ all: {all}; }}</style></head><body><p>文<span lang=\"ko\">本</span><span>語</span></p></body></html>"
        );
        assert_regions(
            &xhtml,
            "en-US",
            None,
            &[('本', HanForm::Ko), ('語', HanForm::Ja)],
        );
    }
    // 親の言語は、`all` をかけた子にも届く。
    assert_regions(
        "<html><head><style>span { all: unset; }</style></head><body><p lang=\"ko\">文<span>本</span></p></body></html>",
        "en-US",
        None,
        &[('文', HanForm::Ko), ('本', HanForm::Ko)],
    );
}

#[test]
fn html_and_body_language_reach_the_text() {
    assert_regions(
        "<html lang=\"ko\"><body><p>文本</p></body></html>",
        "en-US",
        None,
        &[('文', HanForm::Ko)],
    );
    assert_regions(
        "<html><body lang=\"zh-TW\"><p>文本</p></body></html>",
        "en-US",
        None,
        &[('文', HanForm::Tc)],
    );
}

/// 組まれた字形すべての家族（注釈の字形も含む）。
fn all_families(xhtml: &str, os: Os, locale: &str) -> Vec<String> {
    let book = book_of(xhtml);
    let mut fs = font_system(os, locale);
    let settings = LayoutSettings {
        font_family: "Noto Sans Arabic".to_string(),
        writing_mode: Some(WritingMode::Horizontal),
        ..LayoutSettings::default()
    };
    let outcome = super::layout_chapter(&mut fs, &book, 0, &settings, &[]);
    let mut out: Vec<String> = Vec::new();
    for page in &outcome.pages {
        for item in &page.items {
            if let crate::display::DisplayItem::Glyph(glyph) = item {
                let face = fs.db().face(glyph.font_id.0).expect("面がある");
                let name = face.families[0].0.clone();
                if !out.contains(&name) {
                    out.push(name);
                }
            }
        }
    }
    out.sort();
    out
}

/// 3 つの OS で、組まれた字形の家族の集まりが `want` になる（注釈・記号の字形も含む）。
fn assert_all_families(xhtml: &str, locale: &str, want: &[HanForm], not: &[HanForm]) {
    for os in [Os::Unix, Os::Windows, Os::Macos] {
        let got = all_families(xhtml, os, locale);
        for han in want {
            assert!(
                got.iter().any(|f| f == expected_family(os, *han)),
                "{os:?} {han:?} が無い: {got:?}: {xhtml}"
            );
        }
        for han in not {
            assert!(
                !got.iter().any(|f| f == expected_family(os, *han)),
                "{os:?} {han:?} がある: {got:?}: {xhtml}"
            );
        }
    }
}

/// 今の制限: ルビの字は、`<ruby>` 要素の言語で組む。`<rt>` 自身の言語は読まない（ルビの字は `<ruby>` の
/// 文脈で 1 つの文字列として集める）。
#[test]
fn ruby_text_follows_the_ruby_element() {
    assert_all_families(
        "<p><ruby lang=\"ko\">文<rt>字</rt></ruby></p>",
        "en-US",
        &[HanForm::Ko],
        &[HanForm::Ja],
    );
    assert_all_families(
        "<p><ruby>文<rt lang=\"zh-TW\">字</rt></ruby></p>",
        "en-US",
        &[HanForm::Ja],
        &[HanForm::Tc],
    );
}

/// 今の制限: ルビの中の要素（`rb`、親文字の `span`、`rt` の中の `span`）に付いた言語は読まない。
/// ルビの字は `<ruby>` の文脈で 1 つの文字列として集めるので、`<ruby>` とその外側の言語で組む。
/// 要素の木を作り替えて直すときは、この期待を替える。
#[test]
fn a_language_on_an_rb_or_a_span_inside_ruby_is_not_read_yet() {
    for xhtml in [
        "<p><ruby><rb lang=\"ko\">文</rb><rt>字</rt></ruby></p>",
        "<p><ruby><span lang=\"ko\">文</span><rt>字</rt></ruby></p>",
    ] {
        assert_all_families(xhtml, "en-US", &[HanForm::Ja], &[HanForm::Ko]);
    }
}

/// 今の制限: `<rt>` の中の `span` に付いた言語も読まない（`rt` 自身の言語と同じ）。
#[test]
fn a_language_on_a_span_inside_rt_is_not_read_yet() {
    assert_all_families(
        "<p><ruby>文<rt><span lang=\"ko\">字</span></rt></ruby></p>",
        "en-US",
        &[HanForm::Ja],
        &[HanForm::Ko],
    );
}

/// 見出し・表・注・段落の頭の字・生成した内容・箇条書きの印は、要素の言語を引き継ぐ。
#[test]
fn headings_tables_notes_and_generated_content_follow_the_element_language() {
    let ko_only = |xhtml: &str| assert_all_families(xhtml, "en-US", &[HanForm::Ko], &[HanForm::Ja]);
    ko_only("<h1 lang=\"ko\" style=\"font-weight:400\">本語</h1>");
    ko_only("<div lang=\"ko\"><h2 style=\"font-weight:400\">本語</h2></div>");
    ko_only("<table lang=\"ko\"><tr><td>本</td><td>語</td></tr></table>");
    ko_only("<table><caption lang=\"ko\">本</caption><tr><td lang=\"ko\">語</td></tr></table>");
    ko_only("<aside epub:type=\"footnote\" lang=\"ko\">本語</aside>");
    ko_only("<p lang=\"ko\"><a epub:type=\"noteref\" href=\"#n\">本</a></p>");
    ko_only("<style>p::first-letter{color:red}</style><p lang=\"ko\">本x</p>");
    // 生成した内容と箇条書きの印は、`x` だけの本文に、言語の地域の字を足す。
    ko_only("<style>p::before{content:\"字\"}</style><p lang=\"ko\">x</p>");
    ko_only("<style>p::after{content:\"字\"}</style><p lang=\"ko\">x</p>");
    ko_only("<ol lang=\"ko\" style=\"list-style-type: cjk-ideographic\"><li>x</li></ol>");
    // 親の言語でない要素の内側（言語を持たない要素）は、本の・OS の地域のまま。
    assert_all_families(
        "<style>p::before{content:\"字\"}</style><p>x<span lang=\"ko\"></span></p>",
        "en-US",
        &[HanForm::Ja],
        &[HanForm::Ko],
    );
}

/// 縦書きでも、要素の言語は同じに効く。
#[test]
fn vertical_text_follows_the_element_language() {
    for os in [Os::Unix, Os::Windows, Os::Macos] {
        let book = book_of("<html><body><p>文<span lang=\"ko\">本</span></p></body></html>");
        let got = families_with(
            &book,
            os,
            "en-US",
            LayoutSettings {
                writing_mode: Some(WritingMode::Vertical),
                ..LayoutSettings::default()
            },
        );
        assert_eq!(got[&'文'], expected_family(os, HanForm::Ja));
        assert_eq!(got[&'本'], expected_family(os, HanForm::Ko));
    }
}

/// 傍点の印・数字・画像と図形（SVG）の中の字は、漢字の字形の地域を持たないので、要素の言語に
/// 左右されない（印は漢字でなく、画像と図形の中の字は字形として組まれない）。
#[test]
fn marks_digits_images_and_svg_text_do_not_take_a_han_form() {
    assert_all_families(
        "<p><span lang=\"ko\" style=\"text-emphasis: sesame\">x</span></p>",
        "en-US",
        &[],
        &[HanForm::Ko, HanForm::Ja],
    );
    for xhtml in [
        "<div lang=\"ko\"><svg xmlns=\"http://www.w3.org/2000/svg\" width=\"100\" height=\"50\"><text x=\"0\" y=\"20\">本語</text></svg></div>",
        "<p lang=\"ko\"><img src=\"a.png\" alt=\"本語\"/></p>",
    ] {
        assert_eq!(
            all_families(&format!("<html><body>{xhtml}</body></html>"), Os::Unix, "en-US"),
            Vec::<String>::new(),
            "{xhtml}"
        );
    }
}

/// 言語が変わる境目（語の途中の `<span lang>`）で、語の切れ目・行の分け方・字間は、言語を持たない
/// `<span>` のときと変わらない。漢字を持つ字体で組み、同じ字体が選ばれる設定にして、組んだ結果
/// そのものを比べる。
#[test]
fn a_language_change_in_the_middle_of_a_word_does_not_change_the_layout() {
    let words = "漢字と文字 hello world 本語 compatibility international 読書 ";
    let plain = |lang_a: &str, lang_b: &str| {
        let mut s =
            String::from("<html><body><p style=\"text-align: justify; letter-spacing: 0.05em\">");
        for _ in 0..6 {
            s.push_str(&format!(
                "漢<span{lang_a}>字</span>と文字 hel<span{lang_b}>lo</span> wor<span{lang_a}>ld</span> compat<span{lang_b}>ibility</span> inter<span{lang_a}>national</span> 本語読書 "
            ));
        }
        s.push_str(words);
        s.push_str("</p></body></html>");
        s
    };
    let render = |xhtml: &str, vertical: bool| {
        let book = book_of(xhtml);
        let mut fs = font_system(Os::Unix, "en-US");
        let settings = LayoutSettings {
            font_family: "DejaVu Sans".to_string(),
            page_width: 220.0,
            page_height: 400.0,
            writing_mode: Some(if vertical {
                WritingMode::Vertical
            } else {
                WritingMode::Horizontal
            }),
            ..LayoutSettings::default()
        };
        let outcome = super::layout_chapter(&mut fs, &book, 0, &settings, &[]);
        let mut seen: Vec<String> = Vec::new();
        for page in &outcome.pages {
            for item in &page.items {
                if let crate::display::DisplayItem::Glyph(g) = item {
                    let face = fs.db().face(g.font_id.0).expect("面がある");
                    seen.push(format!(
                        "{} {} {:.3} {:.3} {:.3} {:.3} {}",
                        g.char_offset, face.families[0].0, g.x, g.y, g.cell_w, g.cell_h, g.glyph_id
                    ));
                }
            }
        }
        assert!(seen.len() > 100, "{}", seen.len());
        (outcome.pages.len(), seen)
    };
    for vertical in [false, true] {
        let none = render(&plain("", ""), vertical);
        // 同じ字体が選ばれる言語（字体が漢字を持つので、地域で家族は変わらない）の境目。
        let ko = render(&plain(" lang=\"ko\"", " lang=\"zh-TW\""), vertical);
        let en = render(&plain(" lang=\"en\"", " lang=\"\""), vertical);
        assert_eq!(none, ko, "vertical={vertical}");
        assert_eq!(none, en, "vertical={vertical}");
    }
}

#[cfg(feature = "web")]
mod single_html {
    use super::*;
    use crate::formats::Format;

    /// 1 つの HTML は、本文だけを取り出して包み直す。`<html>`・`<body>` の言語は、包み直した後の
    /// 要素に付け直す。本の言語（メタデータ）は持たないので、要素の言語が設定の既定・OS に勝つ。
    #[test]
    fn html_and_body_language_survive_the_rewrap() {
        for (html, want) in [
            (
                "<html lang=\"ko\"><body><p>漢字本文</p></body></html>",
                HanForm::Ko,
            ),
            (
                "<HTML XML:LANG=\"zh-TW\"><BODY><p>漢字本文</p></BODY></HTML>",
                HanForm::Tc,
            ),
            (
                "<html><body lang=\"zh-CN\"><p>漢字本文</p></body></html>",
                HanForm::Sc,
            ),
            (
                "<html lang=\"ko\"><body lang=\"zh-Hant-HK\"><p>漢字本文</p></body></html>",
                HanForm::Hk,
            ),
            // 言語が地域を決めない `body` は、外側の `html` のまま。
            (
                "<html lang=\"ko\"><body lang=\"en\"><p>漢字本文</p></body></html>",
                HanForm::Ko,
            ),
        ] {
            let book = crate::open_bytes(html.as_bytes(), Format::Html).unwrap();
            assert_eq!(book.metadata.han_form(), None);
            for default in [None, Some("ja"), Some("zh-TW")] {
                assert_regions(&book.chapters[0].xhtml, "en-US", default, &[('漢', want)]);
            }
        }
    }

    /// 実際に開いて包み直す道で、値の逃がしが効く。引用符を含む値で別の属性を差し込めない。
    #[test]
    fn an_escaped_language_value_cannot_add_attributes_when_the_html_is_opened() {
        let html = "<html lang=\"ko&quot; style=&quot;color:red\"><body lang=\"zh-TW&quot;&gt;&lt;b&gt;\"><p>漢字本文</p></body></html>";
        let book = crate::open_bytes(html.as_bytes(), Format::Html).unwrap();
        let xhtml = &book.chapters[0].xhtml;
        assert!(!xhtml.contains(" style=\""), "{xhtml}");
        assert!(!xhtml.contains("<b>"), "{xhtml}");
        let parsed = crate::html::parse_chapter(xhtml, "index.html");
        assert_eq!(parsed.plain_text, "漢字本文");
    }

    /// `<bodyx>` のような名前の違う要素の属性を、`<body>` の言語に取り違えない。
    #[test]
    fn a_look_alike_element_is_not_the_body() {
        let html = "<html><bodyx lang=\"ko\"></bodyx><body><p>漢字本文</p></body></html>";
        let book = crate::open_bytes(html.as_bytes(), Format::Html).unwrap();
        assert_regions(
            &book.chapters[0].xhtml,
            "en-US",
            None,
            &[('漢', HanForm::Ja)],
        );
    }
}

/// 言語を何度も切り替える章と、長い・壊れた `lang` の章は、言語を持たない同じ形の章と同じ程度の時間で組める。
/// 言語を持たない章を物差しにして比べる（言語ごとの作業が字数以上に増えると破れる。測り方は `test_scaling.rs`）。
#[test]
fn many_language_switches_and_odd_values_stay_cheap() {
    let langs: Vec<String> = (0..300)
        .map(|i| match i % 6 {
            0 => format!("zh-Hant-x-{i}"),
            1 => format!("ko-KR-u-{i}"),
            2 => format!("en-{i}"),
            3 => format!("zh_TW.UTF-8@{i}"),
            4 => String::new(),
            _ => format!("x{i}-{}", "a".repeat(i)),
        })
        .collect();
    let build = |attr: &str| {
        let mut s = String::from("<html><body><p>");
        for i in 0..6000 {
            let lang = &langs[i % langs.len()];
            s.push_str(&format!("<span {attr}=\"{lang}\">漢字本文</span>"));
            if i % 7 == 0 {
                s.push_str("</p><p>");
            }
        }
        // 長い値（8 KiB を超える）、閉じない引用符、値の無い属性、重複した属性。
        s.push_str(&format!("<span lang=\"{}\">漢</span>", "a".repeat(20_000)));
        s.push_str("<span lang=\"ko>字</span>");
        s.push_str("<span lang>字</span><span lang= xml:lang=\"zh-TW\" lang=\"ko\">本</span>");
        s.push_str("</p></body></html>");
        s
    };
    let time = |xhtml: &str| {
        let started = crate::test_scaling::Stopwatch::start();
        let got = families(xhtml, Os::Unix, "en-US", None);
        let took = started.elapsed();
        assert!(!got.is_empty());
        took
    };
    let (plain, with_lang) = (build("data-x"), build("lang"));
    crate::test_scaling::assert_within_factor(
        "言語を持つ章と、持たない章",
        5.0,
        || time(&with_lang),
        || time(&plain),
    );
}
