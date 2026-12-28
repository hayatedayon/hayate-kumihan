//! `rp`・`rt`・`rb`・`rtc` の閉じタグを省いた形（HTML では省ける）で、字が欠けないこと。

use crate::book::{chapter_plain_text, Book};
use crate::html::{parse_chapter, Inline};

/// 名前・章の本文・本文の字・ルビの組（親の字, 読み）。
type Case = (
    &'static str,
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

const CASES: &[Case] = &[
    (
        "closed",
        "<p><ruby>漢<rp>(</rp><rt>かん</rt><rp>)</rp></ruby>後ろの字</p>",
        "漢後ろの字",
        &[("漢", "かん")],
    ),
    (
        "rp-open",
        "<p><ruby>漢<rp>(<rt>かん<rp>)</ruby>後ろの字</p><p>次</p>",
        "漢後ろの字\n次",
        &[("漢", "かん")],
    ),
    (
        "rt-open",
        "<p><ruby>漢<rt>かん</ruby>後ろ</p>",
        "漢後ろ",
        &[("漢", "かん")],
    ),
    (
        "rb",
        "<p><ruby><rb>漢<rt>かん<rb>字<rt>じ</ruby>後ろ</p>",
        "漢字後ろ",
        &[("漢字", "かんじ")],
    ),
    (
        "rp-then-rb",
        "<p><ruby><rb>漢<rp>(<rb>字<rt>じ</ruby>後ろ</p>",
        "漢字後ろ",
        &[("漢字", "じ")],
    ),
    (
        "rtc",
        "<p><ruby>漢<rt>かん</rt><rtc><rt>han</rt>x</rtc></ruby>後ろ</p>",
        "漢後ろ",
        &[("漢", "かん")],
    ),
    (
        "rtc-open",
        "<p><ruby>漢<rt>かん<rtc><rt>han</ruby>後ろ</p>",
        "漢後ろ",
        &[("漢", "かん")],
    ),
    (
        "nested",
        "<p><ruby><ruby>漢<rp>(<rt>かん</ruby>字<rt>じ</ruby>後ろ</p>",
        "漢字後ろ",
        &[("漢", "かん"), ("字", "じ")],
    ),
    (
        "no-ruby-end",
        "<p><ruby>漢<rp>(<rt>かん</p><p>次の段落</p>",
        "漢\n次の段落",
        &[("漢", "かん")],
    ),
    (
        "no-ruby-end-at-all",
        "<div><ruby>漢<rt>かん</div>後ろの字",
        "漢\n後ろの字",
        &[("漢", "かん")],
    ),
    (
        "no-ruby-end-in-cell",
        "<table><tr><td><ruby>漢<rp>(</td><td>次</td></tr></table>",
        "漢\u{3000}次\u{3000}",
        &[],
    ),
    (
        "ruby-to-the-end",
        "<p><ruby>漢<rp>(<rt>かん",
        "漢",
        &[("漢", "かん")],
    ),
    // `ruby` の中の要素の開きと閉じは、ルビを閉じない。
    (
        "block-inside-ruby",
        "<ruby><div>漢</div><rt>かん</rt></ruby>",
        "漢",
        &[("漢", "かん")],
    ),
    (
        "blocks-inside-ruby",
        "<ruby><div>漢</div><rt>かん</rt><div>字</div><rt>じ</rt></ruby>",
        "漢字",
        &[("漢字", "かんじ")],
    ),
    (
        "block-inside-ruby-in-a-list",
        "<ul><li><ruby><div>漢</div><rt>かん</rt></ruby></li></ul>",
        "漢",
        &[("漢", "かん")],
    ),
    (
        "block-inside-reading",
        "<ruby>漢<rt><div>かん</div></rt></ruby>後",
        "漢後",
        &[("漢", "かん")],
    ),
    (
        "inline-inside-ruby",
        "<p><ruby><span>漢</span><rt>かん</rt></ruby></p>",
        "漢",
        &[("漢", "かん")],
    ),
    // `ruby` より外の要素の閉じは、ルビも閉じる。
    (
        "inline-ancestor-end",
        "<p><span><ruby>漢<rt>かん</span>の字</p>",
        "漢の字",
        &[("漢", "かん")],
    ),
    (
        "hr",
        "<p><ruby>漢<rt>かん<hr><p>次",
        "漢\n次",
        &[("漢", "かん")],
    ),
    // `</ruby>` の無いルビは、次の塊の手前で閉じる。
    (
        "no-end-before-paragraphs",
        "<ruby>漢<rt>かん</rt><p>次の段落。</p><p>その次。</p>",
        "漢\n次の段落。\nその次。",
        &[("漢", "かん")],
    ),
    (
        "no-end-before-paragraphs-in-div",
        "<div class=\"main\"><ruby>漢<rt>かん</rt><p>次の段落。</p></div>",
        "漢\n次の段落。",
        &[("漢", "かん")],
    ),
    ("no-end-no-reading", "<ruby>漢<p>次</p>", "漢\n次", &[]),
    (
        "outer-has-no-end",
        "<ruby>漢<ruby>字<rt>じ</rt></ruby><p>次</p>",
        "漢字\n次",
        &[("字", "じ")],
    ),
    // `</ruby>` があれば、読みの字の後の塊もルビの中。
    (
        "block-after-reading-inside-ruby",
        "<ruby>漢<rt>かん<div>注</div></rt></ruby>後",
        "漢後",
        &[("漢", "かん注")],
    ),
    (
        "self-closing-ruby",
        "<p><ruby/>前</p><p>次</p>",
        "前\n次",
        &[],
    ),
    (
        "row-group-in-cell",
        "<table><tr><td><ruby>漢<rt>か</rt><tbody><tr><td>次</td></tr></table></ruby>",
        "漢\n次\u{3000}",
        &[("漢", "か")],
    ),
    (
        "ruby-inside-rtc",
        "<ruby>A<rtc><ruby>B<rt>b</rt></ruby>C</rtc></ruby>",
        "A",
        &[],
    ),
];

fn rubies(xhtml: &str) -> Vec<(String, String)> {
    parse_chapter(xhtml, "c.xhtml")
        .blocks
        .iter()
        .flat_map(|b| &b.inlines)
        .filter_map(|i| match i {
            Inline::Ruby { base, rt, .. } => Some((base.clone(), rt.to_string())),
            _ => None,
        })
        .collect()
}

#[test]
fn text_after_omitted_ruby_end_tags_is_kept() {
    let mut wrong = String::new();
    for (name, body, plain, ruby) in CASES {
        let book =
            Book::from_html(&format!("<html><body>{body}</body></html>"), "c.xhtml").unwrap();
        let got = chapter_plain_text(&book.chapters[0]);
        let got_ruby = rubies(&book.chapters[0].xhtml);
        let got_ruby: Vec<(&str, &str)> = got_ruby
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        if got != *plain || got_ruby != *ruby {
            wrong.push_str(&format!("{name}: {got:?} {got_ruby:?}\n"));
        }
    }
    assert!(wrong.is_empty(), "\n{wrong}");
}

/// 読み上げ・検索・目次の字も、本文と同じになる。
#[test]
fn speech_search_and_headings_see_the_same_text() {
    use crate::speech::SpeechOptions;
    for (name, body, plain, _) in CASES {
        let book =
            Book::from_html(&format!("<html><body>{body}</body></html>"), "c.xhtml").unwrap();
        let spoken: String = book
            .chapter(0)
            .unwrap()
            .speech_segments(&SpeechOptions::default())
            .unwrap()
            .segments
            .iter()
            .map(|s| s.text.as_str())
            .collect();
        let visible = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
        assert_eq!(visible(&spoken), visible(plain), "{name}");
        if let Some(last) = visible(plain).chars().last() {
            let hits = crate::search::search_book(&book, &last.to_string(), &Default::default())
                .unwrap()
                .hits;
            assert!(!hits.is_empty(), "{name}");
        }
    }
    // 見出しの中で閉じタグを省いても、項目名は本文の字になる。
    for (inner, label) in [
        ("<ruby>漢<rp>(<rt>かん<rp>)</ruby>の章", "漢の章"),
        ("<ruby><rb>漢<rt>かん<rb>字<rt>じ</ruby>の章", "漢字の章"),
        ("<ruby><rb>漢<rp>(<rb>字<rt>じ</ruby>の章", "漢字の章"),
        ("<ruby>漢<rt>かん<rtc><rt>han</ruby>の章", "漢の章"),
    ] {
        let book = Book::from_html(
            &format!("<html><body><h1>{inner}</h1></body></html>"),
            "c.xhtml",
        )
        .unwrap();
        assert_eq!(book.toc[0].label, label, "{inner}");
        assert_eq!(book.toc[0].char_offset.map(|o| o.get()), Some(0), "{inner}");
    }
}

/// 閉じタグを省いたルビの後ろや中にある見出しも、目次の位置が見出しの最初の字を指す。
#[test]
fn a_heading_after_omitted_ruby_end_tags_is_placed_on_its_first_character() {
    for (body, label) in [
        // 見出しの前の段落でルビを閉じていない。
        ("<p><ruby>前<rt>まえ</p><h1>章</h1><p>本文</p>", "章"),
        // ルビを閉じないまま見出しが始まる。
        ("<ruby>前<rt>まえ<h1>章</h1><p>本文</p>", "章"),
        ("<p><ruby>漢<rt>かん<h1>題</h1>", "題"),
        // 見出しの中で閉じタグを省き、同じ字が前にもある。
        (
            "<p>漢の前置き</p><h1><ruby>漢<rp>(<rt>かん<rp>)</ruby>の章</h1><p>本文</p>",
            "漢の章",
        ),
    ] {
        let html = format!("<html><body>{body}</body></html>");
        let book = crate::formats::parse_html_book(&html, "hint").unwrap();
        let entry = &book.toc[0];
        assert_eq!(entry.label, label, "{body}");
        let offset = entry.char_offset.unwrap().get();
        let plain: Vec<char> = chapter_plain_text(&book.chapters[0]).chars().collect();
        // どの例も、見出しの字の並びは本文の中でここにだけ現れる。
        let text = String::from_iter(&plain);
        assert_eq!(text.matches(label).count(), 1, "{body} {text:?}");
        let expected = text[..text.find(label).unwrap()].chars().count();
        assert_eq!(offset, expected, "{body} {text:?}");
    }
}

/// `epub:type` の印は、開いたままのルビを出した後の塊を指す。
#[test]
fn a_semantic_mark_after_an_unclosed_ruby_points_at_its_own_element() {
    let parsed = parse_chapter(
        "<html><body><ruby>漢<rt>かん<section epub:type=\"chapter\"><p>本文</p></section></body></html>",
        "c.xhtml",
    );
    assert_eq!(parsed.plain_text, "漢\n本文");
    assert_eq!(parsed.semantics[0].char_offset.get(), 2);
}

/// 見出しの中で、ルビより外の行内の要素を閉じても、項目名は本文の字になる。
#[test]
fn a_heading_label_ends_the_ruby_with_its_inline_ancestor() {
    for inner in [
        "<span><ruby>漢<rt>かん</span>の章",
        "<ruby>漢<rtc><ruby>B<rt>b</rt></ruby>C</rtc></ruby>の章",
    ] {
        let html = format!("<html><body><h1>{inner}</h1></body></html>");
        let book = crate::formats::parse_html_book(&html, "hint").unwrap();
        assert_eq!(book.toc[0].label, "漢の章", "{inner}");
        assert_eq!(chapter_plain_text(&book.chapters[0]), "漢の章", "{inner}");
    }
}

/// 閉じ忘れたルビより後ろの見出しの位置と、画像の順が変わらない。
#[test]
fn an_unclosed_ruby_keeps_headings_and_images_in_place() {
    let html = "<html><body><div><ruby>漢<rt>かん</rt><h1>題</h1><p>本文</p></div></body></html>";
    let book = crate::formats::parse_html_book(html, "hint").unwrap();
    assert_eq!(chapter_plain_text(&book.chapters[0]), "漢\n題\n本文");
    assert_eq!(book.toc[0].label, "題");
    assert_eq!(book.toc[0].char_offset.map(|o| o.get()), Some(2));

    let parsed = parse_chapter(
        "<html><body><ruby>漢<rt>かん</rt><p>次<img src=\"a.png\"/>続き</p></body></html>",
        "c.xhtml",
    );
    let order: Vec<&str> = parsed
        .blocks
        .iter()
        .flat_map(|b| &b.inlines)
        .filter_map(|i| match i {
            Inline::Ruby { .. } => Some("ruby"),
            Inline::Image { .. } => Some("image"),
            Inline::Text { .. } => Some("text"),
            _ => None,
        })
        .collect();
    assert_eq!(order, ["ruby", "text", "image", "text"]);
}

/// 対応の調べは、開いたルビの中で塊が始まったときだけ、章に 1 度。
#[test]
fn ruby_ends_are_looked_up_once_and_only_when_a_block_starts_inside_a_ruby() {
    use crate::html::take_ruby_scans;
    take_ruby_scans();
    parse_chapter(
        &"<p><ruby>漢<rt>かん</rt></ruby>字</p><div>次</div>".repeat(100),
        "c.xhtml",
    );
    assert_eq!(take_ruby_scans(), 0);
    for piece in ["<ruby>漢<rt>か</rt><p>次</p>", "<ruby><p>"] {
        parse_chapter(&piece.repeat(5_000), "c.xhtml");
        assert_eq!(take_ruby_scans(), 1, "{piece}");
    }
    // 閉じのあるルビの中に塊がいくつあっても、1 度。
    let inside = format!("<ruby>{}</ruby>", "<div>漢</div>".repeat(5_000));
    parse_chapter(&inside, "c.xhtml");
    assert_eq!(take_ruby_scans(), 1);
}

/// 目次の項目名も、本文と同じ条件でルビを終える。
#[test]
fn a_heading_label_keeps_a_closed_ruby_across_a_block() {
    let html = "<html><body><h1><ruby>漢<rt><div>かん</div></rt></ruby>の章</h1></body></html>";
    let book = crate::formats::parse_html_book(html, "hint").unwrap();
    assert_eq!(book.toc[0].label, "漢の章");
}

/// 孤立した `rp` は、塊の閉じで終わる。項目名も本文と同じ。
#[test]
fn a_stray_rp_ends_at_a_closing_block_in_a_heading_label_too() {
    let html = "<html><body><h1>一<rp>(</p>章</h1></body></html>";
    let book = crate::formats::parse_html_book(html, "hint").unwrap();
    assert_eq!(book.toc[0].label, "一 章");
    assert_eq!(chapter_plain_text(&book.chapters[0]), "一\n章");
}
