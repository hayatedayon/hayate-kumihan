//! 本文の字の空白が、画面に出る空白と同じになること。

use crate::book::{chapter_plain_text, BookParts, ChapterPart};
use crate::display::DisplayItem;
use crate::location::{BookPosition, BookRange, ChapterRange, CharOffset, TextRange};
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

fn plain(body: &str) -> String {
    chapter_plain_text(&book(body, false).chapters[0])
}

/// 組んだ字の、字・位置・本文の位置と長さ。
fn glyphs(body: &str, vertical: bool) -> Vec<(char, i32, i32, u32, u16)> {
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
            // 読みや圏点の字形は、本文の字ではないので比べない。
            DisplayItem::Glyph(g) if !g.annotation() => Some((
                g.ch,
                (g.x * 4.0).round() as i32,
                (g.y * 4.0).round() as i32,
                g.char_offset,
                g.char_len,
            )),
            _ => None,
        })
        .collect()
}

/// 空白でない字の形の本文の位置が、本文の同じ字を指すこと。位置は前に戻らない。
fn assert_positions(body: &str) {
    for vertical in [false, true] {
        let text: Vec<char> = plain(body).chars().collect();
        let mut previous = 0;
        for (ch, _, _, offset, len) in glyphs(body, vertical) {
            assert!(offset >= previous, "{body:?} {ch} {offset} {previous}");
            previous = offset;
            if !ch.is_whitespace() && len > 0 {
                assert_eq!(text.get(offset as usize), Some(&ch), "{body:?} {text:?}");
            }
        }
    }
}

const TEXTS: &[(&str, &str)] = &[
    ("<p>hello\nworld</p>", "hello world"),
    ("<p>hello\tworld</p>", "hello world"),
    ("<p>hello\r\n\t  world</p>", "hello world"),
    ("<p>hello\n<b>world</b></p>", "hello world"),
    ("<p><b>hello\n</b>\nworld</p>", "hello world"),
    ("<p>\n  hello  world\n  </p>", "hello world"),
    ("<p>日本\n語</p>", "日本語"),
    ("<p>日本\n<em>\n語</em></p>", "日本語"),
    ("<p>あ <em>\nい</em></p>", "あい"),
    ("<p>あ\n<em> い</em></p>", "あい"),
    ("<p>a\n<ruby>b<rt>x</rt></ruby>\nc</p>", "a b c"),
    ("<p>\n<ruby>\n  東\n  京\n<rt>x</rt></ruby>\n</p>", "東京"),
    ("<p>one<br/>\ntwo</p>", "one\ntwo"),
    ("<p>one\n<br/>two</p>", "one\ntwo"),
    ("<p dir=\"rtl\">אב\nגד</p>", "אב גד"),
    ("<pre>a\nb\tc  d</pre>", "a\nb\tc  d"),
    ("<pre>a\r\nb\rc</pre>", "a\nb\nc"),
    ("<p>a\n<img src=\"a.png\" alt=\"\"/>\nb</p>", "a  b"),
    ("<p>\u{3000}字\n　下げ</p>", "\u{3000}字　下げ"),
];

#[test]
fn the_text_has_the_spaces_the_page_shows() {
    for (body, expected) in TEXTS {
        assert_eq!(plain(body), *expected, "{body:?}");
    }
}

#[test]
fn every_glyph_points_at_its_character() {
    for (body, _) in TEXTS {
        assert_positions(body);
    }
}

#[test]
fn search_and_speech_see_the_space_between_the_words() {
    let book = book("<p>hello\nworld</p>", false);
    let hits = crate::search::search_book(&book, "hello world", &Default::default())
        .unwrap()
        .hits;
    assert_eq!(hits.len(), 1);
    let spoken: String = book
        .chapter(0)
        .unwrap()
        .speech_segments(&Default::default())
        .unwrap()
        .segments
        .into_iter()
        .map(|s| s.spoken)
        .collect();
    assert_eq!(spoken, "hello world");
}

#[test]
fn a_reading_covers_the_base_the_page_shows() {
    let book = book("<p><ruby>東\n  京<rt>とう\nきょう</rt></ruby></p>", false);
    let reading = &crate::assist::ruby_readings(&book, 0).unwrap()[0];
    assert_eq!(reading.base, "東京");
    assert_eq!(reading.range.len(), 2);
}

#[test]
fn a_reading_with_a_newline_is_found_with_a_space() {
    let book = book("<p><ruby>紐育<rt>New\nYork</rt></ruby></p>", false);
    let options = crate::search::SearchOptions {
        readings: true,
        ..Default::default()
    };
    let hits = crate::search::search_book(&book, "New York", &options)
        .unwrap()
        .hits;
    assert_eq!(hits.len(), 1);
}

/// 画面に出ない字が間にあっても、画面の字の間の空きは変わらない。
#[test]
fn hidden_text_does_not_change_the_spaces_on_the_page() {
    let hidden = "<p>漢\n<span style=\"display:none\">x</span>字</p>";
    let drawn = |body: &str| -> Vec<(char, i32, i32)> {
        glyphs(body, false)
            .into_iter()
            .map(|g| (g.0, g.1, g.2))
            .collect()
    };
    assert_eq!(drawn(hidden), drawn("<p>漢字</p>"));
    assert_positions(hidden);
}

/// 本文の空白はスタイルで変わらない。CSS で空白を残す文章と、まとめる `pre` は、描く字が
/// 本文の字とずれても、位置は同じ字を指す。
#[test]
fn styles_do_not_change_the_text() {
    let kept = "<p style=\"white-space:pre-wrap\">ab\n  cd\t ef\n</p>";
    let line = "<p style=\"white-space:pre-line\">ab  \n  cd</p>";
    let collapsed = "<pre style=\"white-space:normal\">ab\n  cd</pre>";
    assert_eq!(plain(kept), "ab cd ef");
    assert_eq!(plain(line), "ab cd");
    assert_eq!(plain(collapsed), "ab\n  cd");
    for body in [kept, line, collapsed] {
        assert_positions(body);
    }
}

const CFI_BODY: &str =
    "<p>hello\nworld <b>x\ny</b> 和\r\n和 <ruby>\n漢<rt>k</rt>\n</ruby>\nend\n</p><p>\n  next</p>";

/// 改行を本文から落としていたころに作った CFI（直す前の版の出力）と、その指す字。
const OLD_CFIS: &[(char, &str)] = &[
    ('h', "epubcfi(/6/2!/2/2/1:0[,helloworld xy 和和])"),
    ('w', "epubcfi(/6/2!/2/2/1:5[hello,world xy 和和 漢end])"),
    ('o', "epubcfi(/6/2!/2/2/1:7[hellow,orld xy 和和 漢end])"),
    ('x', "epubcfi(/6/2!/2/2/2/1:0[helloworld ,xy 和和 漢end])"),
    ('y', "epubcfi(/6/2!/2/2/2/1:1[helloworld x,y 和和 漢end])"),
    ('和', "epubcfi(/6/2!/2/2/3:2[helloworld xy 和,和 漢end])"),
    ('漢', "epubcfi(/6/2!/2/2/4/1:0[elloworld xy 和和 ,漢end])"),
    ('e', "epubcfi(/6/2!/2/2/5:0[lloworld xy 和和 漢,end])"),
    ('n', "epubcfi(/6/2!/2/2/5:2[loworld xy 和和 漢e,nd])"),
    ('t', "epubcfi(/6/2!/2/4/1:6[xy 和和 漢end\n  nex,t])"),
];

#[test]
fn cfis_written_before_lead_to_the_same_characters() {
    let book = book(CFI_BODY, false);
    let text: Vec<char> = chapter_plain_text(&book.chapters[0]).chars().collect();
    for (expected, cfi) in OLD_CFIS {
        let position = book.resolve_cfi(cfi).unwrap();
        assert_eq!(
            text.get(position.char_offset.get()),
            Some(expected),
            "{cfi} {text:?}"
        );
    }
}

/// 今の版が作る CFI は、空白の位置も字の位置も、同じ所に解ける。
#[test]
fn every_position_comes_back_from_its_cfi() {
    let book = book(CFI_BODY, false);
    let length = chapter_plain_text(&book.chapters[0]).chars().count();
    for offset in 0..length {
        let position = BookPosition::new(0, CharOffset::new(offset));
        let cfi = book.cfi_for_position(position).unwrap().unwrap();
        assert_eq!(book.resolve_cfi(&cfi).unwrap(), position, "{cfi}");
    }
}

/// 改行、タブ、続く空白、要素の境、ルビ、`pre`、章の頭と終わりを持つ小さい章。
const ROUND_TRIP_BODY: &str = "<p>\nhello\nworld\t<b>b\nc</b>\n<i>d</i>  e</p>\
    <p><ruby>漢\n字<rt>かん\nじ</rt></ruby>\n和\n和 a\r\nb\t\tf</p>\
    <pre>x\n  y\tz\n</pre><p>g<br/>\nh\n</p>";

/// どの書き口で書いた CFI も、本文のすべての位置と、範囲の始まりと終わりで元の所に戻る。
#[test]
fn every_cfi_writer_comes_back_to_the_same_positions() {
    let book = book(ROUND_TRIP_BODY, false);
    let chapter = book.chapter_cfi(0).unwrap();
    let length = chapter_plain_text(&book.chapters[0]).chars().count();
    let at = CharOffset::new;
    let here = |o| BookPosition::new(0, at(o));
    let offset_of = |cfi: &str| book.resolve_cfi(cfi).unwrap().char_offset.get();
    for offset in 0..=length {
        for cfi in [
            chapter.cfi_for(at(offset)).unwrap(),
            chapter.cfi_with_text(at(offset), 16).unwrap(),
            chapter.cfi_with_text(at(offset), 0).unwrap(),
            book.cfi_for_position(here(offset)).unwrap(),
        ] {
            let cfi = cfi.unwrap();
            assert_eq!(offset_of(&cfi), offset, "{cfi}");
        }
    }
    for start in 0..=length {
        for end in start..=length {
            let range = TextRange::new(at(start), at(end));
            let in_book = BookRange::new(here(start), here(end));
            let in_chapter = ChapterRange::new(0, range);
            for cfi in [
                chapter.cfi_for_range(range).unwrap(),
                chapter.cfi_for_range_with_text(range, 16).unwrap(),
                chapter.cfi_for_range_with_text(range, 0).unwrap(),
                book.cfi_for_range(in_book).unwrap(),
                book.cfi_for_chapter_range(in_chapter).unwrap(),
            ] {
                let cfi = cfi.unwrap();
                let got = book.resolve_cfi_range(&cfi).unwrap();
                let ends = (got.start().char_offset.get(), got.end().char_offset.get());
                assert_eq!(ends, (start, end), "{cfi}");
            }
        }
    }
}

/// 独自のパラメータは、数える改行やタブを指す所にだけ付く。番号は元の文書の数え方のままで、
/// パラメータを知らない読み手も改行の字の手前と読める。
#[test]
fn only_a_counted_break_carries_the_parameter() {
    let book = book("<p>hello\nworld</p>", false);
    let chapter = book.chapter_cfi(0).unwrap();
    let written: Vec<String> = [4, 5, 6]
        .map(|o| chapter.cfi_for(CharOffset::new(o)).unwrap().unwrap())
        .into();
    assert_eq!(
        written,
        [
            "epubcfi(/6/2!/2/2/1:4)",
            "epubcfi(/6/2!/2/2/1:5[;vnd.hayate.ws=1])",
            "epubcfi(/6/2!/2/2/1:6)",
        ]
    );
    let range = TextRange::new(CharOffset::new(5), CharOffset::new(8));
    assert_eq!(
        chapter.cfi_for_range(range).unwrap().unwrap(),
        "epubcfi(/6/2!/2/2/1,:5[;vnd.hayate.ws=1],:8)"
    );
    for (inside, at) in [
        ("[;vnd.hayate.ws=2]", 5),
        ("[;vnd.other.thing=x]", 5),
        ("[;s=b]", 5),
        ("[hello, world;vnd.hayate.ws=1]", 5),
        ("[hello, world;s=a]", 5),
        // 中身もパラメータも無いかっこは、素の番号と同じ。
        ("[,]", 6),
        ("", 6),
    ] {
        let cfi = format!("epubcfi(/6/2!/2/2/1:5{inside})");
        let position = book.resolve_cfi(&cfi).unwrap();
        assert_eq!(position.char_offset.get(), at, "{cfi}");
    }
}

/// 主張の無い古い CFI（改行とタブを本文に数えなかった版の書いた物）。番号の指す改行やタブが
/// 今の本文で空白 1 字になっていればその 1 字を送り、そうでなければ解いた字のままにする。
#[test]
fn an_old_cfi_without_an_assertion_stays_on_the_same_character() {
    for (body, cfi, at) in [
        ("<p>hello\nworld</p>", "epubcfi(/6/2!/2/2/1:5)", 6),
        ("<p>hello\tworld</p>", "epubcfi(/6/2!/2/2/1:5)", 6),
        ("<p>hello\r\nworld</p>", "epubcfi(/6/2!/2/2/1:5)", 6),
        ("<p>a\t\tb</p>", "epubcfi(/6/2!/2/2/1:1)", 2),
        ("<p>和\n和</p>", "epubcfi(/6/2!/2/2/1:1)", 1),
        // 前の版で 1 つ目の空白を指していた物。
        ("<p>hello\n    world</p>", "epubcfi(/6/2!/2/2/1:5)", 5),
        // `pre` の字下げの 1 つ目の空白を指していた物。今の本文は改行も数えるので、1 字後ろ。
        ("<pre>a\n  b</pre>", "epubcfi(/6/2!/2/2/1:1)", 2),
    ] {
        let position = book(body, false).resolve_cfi(cfi).unwrap();
        assert_eq!(position.char_offset.get(), at, "{body:?}");
    }
}

/// 横書きの、字ごとの左端。
fn lefts(body: &str) -> Vec<(char, i32)> {
    glyphs(body, false)
        .into_iter()
        .filter(|g| !g.0.is_whitespace())
        .map(|g| (g.0, g.1))
        .collect()
}

#[test]
fn kept_spaces_and_tabs_at_the_start_of_a_line_are_drawn() {
    for (open, close) in [
        ("<pre>", "</pre>"),
        ("<p style=\"white-space:pre;text-indent:0\">", "</p>"),
    ] {
        let at = |text: &str| lefts(&format!("{open}{text}{close}"));
        let bare = at("a");
        let two = at("  a");
        let four = at("    a");
        let step = two[0].1 - bare[0].1;
        assert!(step > 0, "{open} {two:?}");
        // `lefts` は位置を丸めるので、丸めの差を許す。
        assert!(
            (four[0].1 - two[0].1 - step).abs() <= 1,
            "{open} {two:?} {four:?}"
        );
        // 改行の後ろの行の頭も同じ。
        assert!((at("x<br/>  a")[1].1 - two[0].1).abs() <= 1, "{open}");
    }
}

/// タブは、タブの幅の間隔で並ぶ次の位置まで送る。
#[test]
fn a_tab_goes_to_the_next_tab_stop() {
    let at = |text: &str| lefts(&format!("<pre style=\"tab-size:4\">{text}</pre>"));
    let start = at("a")[0].1;
    let stop = at("\ta")[0].1 - start;
    assert!(stop > 0);
    assert_eq!(at("    a")[0].1 - start, stop);
    for text in [" \ta", "  \ta", "   \ta"] {
        assert_eq!(at(text)[0].1 - start, stop, "{text:?}");
    }
    // `lefts` は位置を丸めるので、足し合わせた丸めの差を許す。
    assert!((at("\t\ta")[0].1 - start - stop * 2).abs() <= 1);
}

/// 縦書きでも、整形済みの文章の行の頭の空白とタブを描く。
#[test]
fn kept_spaces_and_tabs_are_drawn_in_vertical_text() {
    let top = |text: &str| {
        glyphs(&format!("<pre style=\"tab-size:4\">{text}</pre>"), true)
            .into_iter()
            .find(|g| !g.0.is_whitespace())
            .unwrap()
            .2
    };
    let bare = top("a");
    let two = top("  a");
    let step = two - bare;
    assert!(step > 0, "{bare} {two}");
    assert!((top("    a") - two - step).abs() <= 1);
    assert!((top("\ta") - top("    a")).abs() <= 1);
    assert!(top("\u{3000}a") > two);
    // ルビの無い欧文の字は、横倒しでも立てても同じ。
    let upright = |text: &str| {
        glyphs(
            &format!("<pre style=\"text-orientation:upright\">{text}</pre>"),
            true,
        )
        .into_iter()
        .find(|g| !g.0.is_whitespace())
        .unwrap()
        .2
    };
    assert!(upright("  a") > upright("a"));
}
