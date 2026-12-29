//! ソースの改行と字下げがあるルビが、1 行に書いたルビと同じに組まれ、同じ読みになること。

use crate::book::{BookParts, ChapterPart};
use crate::display::DisplayItem;
use crate::html::{parse_chapter, Inline};
use crate::{Engine, LayoutSettings};

fn book(body: &str, vertical: bool) -> crate::Book {
    BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        vertical,
        ..Default::default()
    }
    .into_book()
}

/// 組んだ字の、字・位置・本文の位置。
fn glyphs(body: &str, vertical: bool) -> Vec<(char, i32, i32, u32)> {
    let settings = LayoutSettings {
        page_width: 600.0,
        page_height: 600.0,
        margin: Some(40.0),
        ..LayoutSettings::default()
    };
    let pages = Engine::new()
        .session(book(body, vertical))
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    pages[0]
        .items
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) if !g.ch.is_whitespace() => Some((
                g.ch,
                (g.x * 4.0).round() as i32,
                (g.y * 4.0).round() as i32,
                g.char_offset,
            )),
            _ => None,
        })
        .collect()
}

/// (ソースに改行のある形, 1 行の形)
const CASES: &[(&str, &str)] = &[
    (
        "<ruby>\n  漢字\n  <rt>\n    かんじ\n  </rt>\n</ruby>\n  を読む",
        "<ruby>漢字<rt>かんじ</rt></ruby>を読む",
    ),
    (
        "これは\n  <ruby>\n    <rb>漢</rb>\n    <rp>(</rp>\n    <rt>かん</rt>\n    <rp>)</rp>\n    <rb>字</rb>\n    <rt>じ</rt>\n  </ruby>\n  です",
        "これは<ruby><rb>漢</rb><rp>(</rp><rt>かん</rt><rp>)</rp><rb>字</rb><rt>じ</rt></ruby>です",
    ),
    (
        "<ruby>東\r\n\t京<rt>とう\r\n\tきょう</rt></ruby>",
        "<ruby>東京<rt>とうきょう</rt></ruby>",
    ),
    (
        "<ruby>\n  <ruby>漢\n  <rt>かん\n  </rt></ruby>\n  字<rt>じ</rt>\n</ruby>",
        "<ruby><ruby>漢<rt>かん</rt></ruby>字<rt>じ</rt></ruby>",
    ),
    (
        "<ruby>New\n  York<rt>\n  new\n  york\n  </rt></ruby>",
        "<ruby>New York<rt>new york</rt></ruby>",
    ),
];

#[test]
fn line_breaks_in_a_ruby_do_not_change_the_page() {
    for vertical in [false, true] {
        for (broken, one_line) in CASES {
            // 本文の位置は、残った空白の数で違うので比べない。
            let drawn = |body: &str| -> Vec<(char, i32, i32)> {
                glyphs(&format!("<p>{body}</p>"), vertical)
                    .into_iter()
                    .map(|(ch, x, y, _)| (ch, x, y))
                    .collect()
            };
            assert_eq!(drawn(broken), drawn(one_line), "{vertical} {broken:?}");
        }
    }
}

#[test]
fn a_reading_has_no_white_space_from_the_source() {
    for (broken, one_line) in CASES {
        let readings = |body: &str| -> Vec<String> {
            parse_chapter(
                &format!("<html><body><p>{body}</p></body></html>"),
                "c.xhtml",
            )
            .blocks
            .iter()
            .flat_map(|b| &b.inlines)
            .filter_map(|inline| match inline {
                Inline::Ruby { rt, .. } => Some(rt.to_string()),
                _ => None,
            })
            .collect()
        };
        assert_eq!(readings(broken), readings(one_line), "{broken:?}");
    }
}

/// ルビの前後と中の字は、まとめて消した空白の後でも、本文の位置を持つ。
#[test]
fn glyphs_after_removed_spaces_keep_their_positions() {
    let body = "<p>あ\n  <ruby>\n  漢  字\n  <rt>かんじ</rt></ruby>\n  い</p>";
    let text: Vec<char> = crate::book::chapter_plain_text(&book(body, false).chapters[0])
        .chars()
        .collect();
    let drawn = glyphs(body, false);
    for (ch, _, _, offset) in drawn.iter().filter(|g| "あ漢字い".contains(g.0)) {
        assert_eq!(text[*offset as usize], *ch, "{ch} {offset} {text:?}");
    }
    assert_eq!(drawn.iter().filter(|g| "あ漢字い".contains(g.0)).count(), 4);
}

/// 読み上げと検索が使う読みの親の字と範囲にも、ソースの字下げは入らない。
#[test]
fn ruby_readings_cover_the_base_without_source_indentation() {
    let body = "<p>あ\n  <ruby>\n  漢字\n  <rt>\n  かんじ\n  </rt>\n</ruby>\n  い</p>";
    let book = book(body, false);
    let text: Vec<char> = crate::book::chapter_plain_text(&book.chapters[0])
        .chars()
        .collect();
    let readings = crate::assist::ruby_readings(&book, 0).unwrap();
    assert_eq!(readings.len(), 1, "{readings:?}");
    let ruby = &readings[0];
    assert_eq!(
        (ruby.base.as_str(), ruby.reading.as_str()),
        ("漢字", "かんじ")
    );
    let covered: String = text[ruby.range.range().start().get()..ruby.range.range().end().get()]
        .iter()
        .collect();
    assert_eq!(covered, ruby.base, "{text:?}");
}

/// 改行が要素の境をまたいで続いても、和字どうしの間には空きを残さない。
#[test]
fn line_breaks_on_both_sides_of_a_tag_leave_no_space() {
    for vertical in [false, true] {
        assert_eq!(
            glyphs("<p>漢\n<em>\n字</em></p>", vertical)
                .into_iter()
                .map(|(ch, x, y, _)| (ch, x, y))
                .collect::<Vec<_>>(),
            glyphs("<p>漢<em>字</em></p>", vertical)
                .into_iter()
                .map(|(ch, x, y, _)| (ch, x, y))
                .collect::<Vec<_>>(),
        );
    }
}

/// 親の字の終わりの改行は、後ろが欧文・数字・画像でも、ルビの中の空きにしない。
#[test]
fn white_space_at_the_end_of_a_base_stays_outside_the_ruby() {
    const CASES: &[(&str, &str)] = &[
        (
            "<ruby>\n  漢字\n  <rt>かんじ</rt>\n</ruby>\n  2 人",
            "<ruby>漢字<rt>かんじ</rt></ruby> 2 人",
        ),
        (
            "<ruby>\n  漢字\n  <rt>かんじ</rt>\n</ruby>\n  word",
            "<ruby>漢字<rt>かんじ</rt></ruby> word",
        ),
        (
            "<ruby>漢字\n  <rt>かんじ</rt></ruby><img src=\"a.png\" alt=\"\"/>",
            "<ruby>漢字<rt>かんじ</rt></ruby> <img src=\"a.png\" alt=\"\"/>",
        ),
    ];
    for vertical in [false, true] {
        for (broken, one_line) in CASES {
            let drawn = |body: &str| -> Vec<(char, i32, i32)> {
                glyphs(&format!("<p>{body}</p>"), vertical)
                    .into_iter()
                    .map(|(ch, x, y, _)| (ch, x, y))
                    .collect()
            };
            assert_eq!(drawn(broken), drawn(one_line), "{vertical} {broken:?}");
        }
    }
}

/// 右から左の親の字は、改行で分けて書いても、語の並びが 1 行の形と同じ。
#[test]
fn a_right_to_left_base_keeps_its_word_order() {
    let order = |body: &str| -> String {
        let mut drawn = glyphs(&format!("<p>{body}</p>"), false);
        drawn.retain(|g| "אבגדהו".contains(g.0));
        drawn.sort_by_key(|g| g.1);
        drawn.into_iter().map(|g| g.0).collect()
    };
    let one_line = order("<ruby>אבג דהו<rt>x</rt></ruby>");
    assert_eq!(order("<ruby>אבג\n  דהו<rt>x</rt></ruby>"), one_line);
    assert_eq!(order("<ruby>אבג  דהו<rt>x</rt></ruby>"), one_line);
}

/// 親の字が空白だけのルビは、読みの一覧に入れない。
#[test]
fn a_ruby_with_a_blank_base_is_not_a_reading() {
    for base in [" ", "\n  "] {
        let book = book(&format!("<p>あ<ruby>{base}<rt>x</rt></ruby>い</p>"), false);
        assert_eq!(
            crate::assist::ruby_readings(&book, 0).unwrap(),
            Vec::new(),
            "{base:?}"
        );
    }
}

/// `pre` の中のルビの親の字は、書いたとおりに組む。
#[test]
fn a_ruby_in_preformatted_text_keeps_its_base() {
    let drawn = glyphs("<pre><ruby>漢  字<rt>x</rt></ruby></pre>", false);
    let apart = glyphs("<pre><ruby>漢字<rt>x</rt></ruby></pre>", false);
    let x = |drawn: &[(char, i32, i32, u32)]| drawn.iter().find(|g| g.0 == '字').unwrap().1;
    assert!(x(&drawn) > x(&apart), "{drawn:?} {apart:?}");
}

/// 読みは `rt`・`rp`・`rb`・`rtc` のタグでだけ区切る。中の行内の要素の前後の空白は残る。
#[test]
fn inline_elements_in_a_reading_keep_its_spaces() {
    let book = book(
        "<p><ruby>漢字<rt>か<span>ん</span> じ</rt></ruby></p>",
        false,
    );
    assert_eq!(
        crate::assist::ruby_readings(&book, 0).unwrap()[0].reading,
        "かん じ"
    );
}

/// 空白だけの要素が続いても、次の字を探して見る行内の数は、行内の数に比例する。
#[test]
fn looking_for_the_next_character_is_linear() {
    let count = 2000;
    let body = format!("<p>あ{}い</p>", "<i>\n</i>".repeat(count));
    crate::layout::NEXT_VISITED.with(|c| c.set(0));
    glyphs(&body, false);
    let visited = crate::layout::NEXT_VISITED.with(std::cell::Cell::get);
    assert!(visited > 0 && visited <= count * 4, "{visited}");
}
