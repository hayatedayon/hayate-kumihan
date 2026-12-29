//! `rt` が 2 つ以上あるルビを、行と `br` で親文字と読みの組の境に合わせて分けること。
#![cfg(feature = "epub")]

mod common;

mod items;
use common::{epub_bytes, xhtml, EpubItem};
use hayate_kumihan::{
    display::GlyphRole, formats::Format, speech::SpeechOptions, Book, Engine, LayoutSettings,
    OpenOptions, SearchOptions,
};
use items::flat;

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);

fn open(body: &str, vertical: bool) -> Book {
    let mode = if vertical {
        "vertical-rl"
    } else {
        "horizontal-tb"
    };
    let head = format!("<style>html{{writing-mode:{mode}}} p{{text-indent:0}}</style>");
    let item = |id, href, media| EpubItem { id, href, media };
    let bytes = epub_bytes(
        "t",
        &[item("c", "c.xhtml", "application/xhtml+xml")],
        &["c"],
        &[("c.xhtml", xhtml(&head, body).into_bytes())],
    );
    OpenOptions::default()
        .open_bytes(&bytes, Format::Epub)
        .unwrap()
}

fn engine() -> (Engine, LayoutSettings) {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    settings.page_width = 500.0;
    settings.page_height = 500.0;
    settings.margin = Some(40.0);
    (engine, settings)
}

/// 行（縦組みは列）ごとの親文字と読み。
fn lines(body: &str, vertical: bool) -> Vec<(String, String)> {
    let (engine, settings) = engine();
    let page = engine
        .session(open(body, vertical))
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
        .remove(0);
    let collect = |role| {
        let mut out: Vec<(i32, String)> = Vec::new();
        for item in flat(&page) {
            let Some(g) = item.glyph() else {
                continue;
            };
            if g.role() != role {
                continue;
            }
            let cell = g.cell();
            let at = if vertical { cell.x } else { cell.y } as i32;
            match out.iter_mut().find(|line| line.0 == at) {
                Some(line) => line.1.push(g.source_char()),
                None => out.push((at, g.source_char().to_string())),
            }
        }
        out.into_iter().map(|line| line.1)
    };
    collect(GlyphRole::Base)
        .zip(collect(GlyphRole::Annotation))
        .collect()
}

fn own(lines: &[(&str, &str)]) -> Vec<(String, String)> {
    lines
        .iter()
        .map(|&(base, reading)| (base.to_owned(), reading.to_owned()))
        .collect()
}

#[test]
fn a_break_between_pairs_keeps_each_reading_with_its_base() {
    // 読みの字数は親文字の数の比にならない（3 と 1）。
    for body in [
        "<p><ruby>熟<rt>じゅく</rt><br/>語<rt>ご</rt></ruby></p>",
        "<p><ruby>熟<rt>じゅく</rt>語<br/><rt>ご</rt></ruby></p>",
        "<p><ruby><rb>熟</rb><br/><rb>語</rb><rt>じゅく</rt><rt>ご</rt></ruby></p>",
    ] {
        for vertical in [false, true] {
            let expected = if body.contains("語<br/>") {
                // `br` が組の中（2 組目の終わり）にある形は、組の境で分かれる。
                own(&[("熟語", "じゅくご")])
            } else {
                own(&[("熟", "じゅく"), ("語", "ご")])
            };
            assert_eq!(lines(body, vertical), expected, "{body} {vertical}");
        }
    }
}

#[test]
fn a_line_break_between_pairs_keeps_each_reading_with_its_base() {
    // 1 行は 20 字。18 字の後ろには、熟語の 1 字目とその読み（1 字半の幅）だけが入る。
    let filler = "あ".repeat(18);
    let body = format!("<p>{filler}<ruby>熟<rt>じゅく</rt>語<rt>ご</rt></ruby></p>");
    for vertical in [false, true] {
        assert_eq!(
            lines(&body, vertical),
            own(&[(format!("{filler}熟").as_str(), "じゅく"), ("語", "ご")]),
            "{vertical}"
        );
    }
}

#[test]
fn a_first_pair_that_does_not_fit_moves_to_the_next_line_whole() {
    // 1 組目が 2 字で、行には 1 字分しか残らない。
    let filler = "あ".repeat(19);
    let body = format!("<p>{filler}<ruby>一昨<rt>おととい</rt>日<rt>ひ</rt></ruby></p>");
    for vertical in [false, true] {
        let found = lines(&body, vertical);
        assert_eq!(found.len(), 1, "{found:?} {vertical}");
        assert_eq!(found[0].1, "おとといひ", "{vertical}");
        let (engine, settings) = engine();
        let page = engine
            .session(open(&body, vertical))
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages
            .remove(0);
        let at = |c: char| {
            flat(&page)
                .iter()
                .filter_map(|item| item.glyph())
                .find(|g| g.source_char() == c)
                .map(|g| {
                    let cell = g.cell();
                    (if vertical { cell.x } else { cell.y }) as i32
                })
                .unwrap()
        };
        assert_ne!(at('あ'), at('一'), "{vertical}");
        assert_eq!(at('一'), at('日'), "{vertical}");
    }
}

#[test]
fn two_readings_in_a_row_keep_their_order() {
    let body = "<p><ruby>漢字<rt>かん</rt><rt>じ</rt></ruby></p>";
    let book = open(body, false);
    assert_eq!(
        book.chapter(0).unwrap().plain_text().unwrap().to_string(),
        "漢字"
    );
    assert_eq!(
        book.search("漢字", &SearchOptions::default())
            .unwrap()
            .hits
            .len(),
        1
    );
    let readings = book.chapter(0).unwrap().ruby_readings().unwrap();
    assert_eq!(readings.len(), 1);
    assert_eq!(readings[0].reading, "かんじ");
    let (engine, settings) = engine();
    let mut session = engine.session(open(body, false)).unwrap();
    let spoken: String = session
        .speech_segments(0, &settings, &SpeechOptions::default())
        .unwrap()
        .segments
        .iter()
        .map(|segment| segment.spoken.as_str())
        .collect();
    assert_eq!(spoken, "かんじ");
}

#[test]
fn generated_characters_of_each_reading_go_before_that_reading() {
    let body = "<style>rt::before{content:\"（\"}</style>\
                <p><ruby>熟<rt>じゅく</rt>語<rt>ご</rt></ruby></p>";
    for vertical in [false, true] {
        assert_eq!(
            lines(body, vertical),
            own(&[("熟語", "（じゅく（ご")]),
            "{vertical}"
        );
    }
}

#[test]
fn generated_characters_stay_with_their_reading_across_a_break() {
    let body = "<style>rt::before{content:\"（\"} rt::after{content:\"）\"}</style>\
                <p><ruby>熟<rt>じゅく</rt><br/>語<rt>ご</rt></ruby></p>";
    for vertical in [false, true] {
        assert_eq!(
            lines(body, vertical),
            own(&[("熟", "（じゅく）"), ("語", "（ご）")]),
            "{vertical}"
        );
    }
}

#[test]
fn a_pair_without_a_reading_keeps_the_next_reading_with_its_own_base() {
    // 2 組目の読みが空。3 組目の読みは、空の組の親文字へ移らない。
    let ruby = |first: &str, second: &str| {
        format!(
            "<p><ruby><rb>熟</rb>{first}<rb>中</rb>{second}<rb>語</rb>\
             <rt>じゅく</rt><rt></rt><rt>ご</rt></ruby></p>"
        )
    };
    for vertical in [false, true] {
        assert_eq!(
            lines(&ruby("", "<br/>"), vertical),
            own(&[("熟中", "じゅく"), ("語", "ご")]),
            "{vertical}"
        );
        assert_eq!(
            lines(&ruby("<br/>", ""), vertical),
            own(&[("熟", "じゅく"), ("中語", "ご")]),
            "{vertical}"
        );
    }
}

#[test]
fn a_reading_that_starts_with_a_zero_width_character_stays_with_its_base() {
    let body = "<p><ruby>熟<rt>じゅく</rt><br/>中<rt>\u{200b}ちゅう</rt><br/>\
                語<rt>ご</rt></ruby></p>";
    let filler = "あ".repeat(18);
    let wrapped = format!(
        "<p>{filler}<ruby>熟<rt>じゅく</rt>中<rt>\u{200b}ちゅう</rt>語<rt>ご</rt></ruby></p>"
    );
    for vertical in [false, true] {
        let drawn = |body: &str| -> Vec<(String, String)> {
            let mut rows = lines(body, vertical);
            for row in &mut rows {
                row.1.retain(|c| c != '\u{200b}');
            }
            rows
        };
        assert_eq!(
            drawn(body),
            own(&[("熟", "じゅく"), ("中", "ちゅう"), ("語", "ご")]),
            "{vertical}"
        );
        assert_eq!(
            drawn(&wrapped),
            own(&[
                (format!("{filler}熟").as_str(), "じゅく"),
                ("中語", "ちゅうご")
            ]),
            "{vertical}"
        );
    }
}

#[test]
fn a_single_reading_stays_with_its_base_when_more_base_follows() {
    // `rt` の後ろに続く親文字は読みの無い組で、行が分かれても読みは前の字に残る。
    let body = "<p><ruby>漢<rt>かんじ</rt><br/>字</ruby></p>";
    for vertical in [false, true] {
        let rows = lines(body, vertical);
        assert_eq!(rows.first(), Some(&own(&[("漢", "かんじ")])[0]), "{rows:?}");
    }
}

#[test]
fn a_reading_in_a_second_annotation_does_not_add_a_pair() {
    let body = "<p><ruby>漢<br/>字<rt>かんじ</rt><rtc><rt>a</rt><rt>b</rt></rtc></ruby></p>";
    for vertical in [false, true] {
        assert_eq!(
            lines(body, vertical),
            own(&[("漢", "かん"), ("字", "じ")]),
            "{vertical}"
        );
    }
}

#[test]
fn a_break_between_pairs_of_a_right_to_left_base_keeps_each_reading() {
    for (first, second) in [("אב", "גד"), ("اب", "تث")] {
        let body =
            format!("<p dir=\"rtl\"><ruby>{first}<rt>x</rt><br/>{second}<rt>yyyyy</rt></ruby></p>");
        let rows = lines(&body, false);
        let sorted: Vec<(String, String)> = rows
            .into_iter()
            .map(|(base, reading)| {
                let mut chars: Vec<char> = base.chars().collect();
                chars.sort_unstable();
                (chars.into_iter().collect(), reading)
            })
            .collect();
        assert_eq!(sorted, own(&[(first, "x"), (second, "yyyyy")]), "{body}");
    }
}

/// 字下げや改行で整えたソースの空白は、組の親文字に数えない。
#[test]
fn white_space_in_the_source_does_not_shift_the_pairs() {
    let formatted =
        "<ruby>\n  <rb>熟</rb>\n  <rt>じゅく</rt>\n  <rb>語</rb>\n  <rt>ご</rt>\n</ruby>";
    let compact = "<ruby><rb>熟</rb><rt>じゅく</rt><rb>語</rb><rt>ご</rt></ruby>";
    for filler in [17, 18, 19] {
        let filler = "あ".repeat(filler);
        for vertical in [false, true] {
            let of = |ruby: &str| lines(&format!("<p>{filler}{ruby}</p>"), vertical);
            assert_eq!(of(formatted), of(compact), "{vertical} {}", filler.len());
        }
    }
}
