//! ブラウザなら出る章の字が、本文から消えないこと。

use hayate_kumihan::{Book, BookBuilder};

/// `body` の中身を読んだ本文。
fn plain(body: &str) -> String {
    let html = format!("<html><head><title>t</title></head><body>{body}</body></html>");
    let book = Book::from_html(&html, "c.xhtml").unwrap();
    book.chapter(0).unwrap().plain_text().unwrap().to_string()
}

fn check(cases: &[(&str, &str)]) {
    let wrong: Vec<String> = cases
        .iter()
        .filter(|(body, expected)| plain(body) != *expected)
        .map(|(body, expected)| format!("{body:?}: {:?}, not {expected:?}", plain(body)))
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_br_with_a_close_tag_is_one_break() {
    check(&[
        ("<p>一<br></br>二</p>", "一\n二"),
        ("<p>一<br> </br>二</p>", "一\n二"),
        ("<p>一<br></BR >二</p>", "一\n二"),
        // 単独の閉じタグと、間に字のある形は、そのまま。
        ("<p>一</br>二</p>", "一\n二"),
        ("<p>一<br/></br>二</p>", "一\n\n二"),
        ("<p>一<br>x</br>二</p>", "一\nx\n二"),
    ]);
}

#[test]
fn a_break_in_a_ruby_reading_is_not_a_character_of_the_text() {
    check(&[
        ("<p><ruby>漢<rt>か<br/>ん</rt></ruby>字</p>", "漢字"),
        (
            "<p><ruby>漢<rtc><rt>か<br></br>ん</rt></rtc></ruby>字</p>",
            "漢字",
        ),
        // 親文字の中の改行は、書いた位置の本文の改行。
        ("<p><ruby>漢<br/><rt>かん</rt></ruby></p>", "漢\n"),
    ]);
}

#[test]
fn a_cdata_section_is_text() {
    check(&[
        ("<p>前<![CDATA[a<b]]>後</p>", "前a<b後"),
        ("<p><![CDATA[a > b &amp; <p>]]></p>", "a > b &amp; <p>"),
        (
            "<p><![CDATA[<template>x</template>]]></p>",
            "<template>x</template>",
        ),
        ("<p><math><mi><![CDATA[x<y]]></mi></math></p>", "x<y"),
        // 閉じない区画は、最初の `>` まで。後ろは読む。
        ("<p><![CDATA[abc</p><p>次</p>", "次"),
    ]);
}

#[test]
fn a_greater_than_in_an_attribute_value_does_not_end_the_tag() {
    check(&[
        (
            "<p title=\"a>b\">本文<span title='c>d'>続</span></p>",
            "本文続",
        ),
        ("<p title=\"a<b>c\">本文</p>", "本文"),
        ("<p title=\"a<b>c\" hidden>x</p>", "x"),
        ("<input title=\"a<b>c\" disabled><p>x</p>", "x"),
        ("<p><a title=\"x><template>y</template>\">z</a></p>", "z"),
        ("<p><math><mi title=\"a>b\">x</mi></math></p>", "x"),
    ]);
}

#[test]
fn an_unclosed_quote_does_not_take_the_rest_of_the_chapter() {
    check(&[
        ("<p title=\"a>b</p><p>次</p>", "b\n次"),
        ("<p title=\"a>b</p><p class=\"c\">次</p>", "b\n次"),
        ("<p title=\"a>b</p><p class=\" c\">次</p>", "b\n次"),
        ("<p title=\"a>b</p><p><a href=\"/c\">次</a></p>", "b\n次"),
        ("<p title='x>y</p>z<p>次</p>", "y\nz\n次"),
        (
            r#"<p t="x> 本文 <!-- 5" --> 後</p><p>次</p>"#,
            "本文 後\n次",
        ),
    ]);
}

#[test]
fn a_less_than_in_a_script_or_style_is_not_a_tag() {
    check(&[
        ("<script>if (a < b) {}</script><p>後</p>", "後"),
        ("<script>var a = \"<!--\";</script><p>x</p>", "x"),
        (
            "<style>p::after { content: \"<p>\" }</style><p>後</p>",
            "後",
        ),
        ("<script><![CDATA[a</script>]]></script><p>後</p>", "後"),
    ]);
}

#[test]
fn a_less_than_that_starts_no_tag_is_text() {
    check(&[
        ("<p>a < b</p><p>次</p>", "a < b\n次"),
        ("<p>1<2 <=3</p>", "1<2 <=3"),
        ("<p><漢字></p>", "<漢字>"),
        ("<p>a <</p>", "a <"),
    ]);
    // 章が `<` で終わる形と、`<` の後ろに `>` の無い形。
    for (xhtml, expected) in [
        ("<p>前</p><p>a < b", "前\na < b"),
        ("<p>a<", "a<"),
        ("<p>a < b <c", "a < b"),
    ] {
        let book = BookBuilder::new()
            .chapter_html("c.xhtml", xhtml)
            .build()
            .unwrap();
        assert_eq!(
            book.chapter(0).unwrap().plain_text().unwrap(),
            expected.into(),
            "{xhtml:?}"
        );
    }
}

#[test]
fn text_after_the_last_tag_is_read_while_the_root_is_open() {
    for (xhtml, expected) in [
        ("hello", "hello"),
        ("<p>abc", "abc"),
        ("hello <b>w</b> tail", "hello w tail"),
        ("<div><div>a</div>tail", "a\ntail"),
        ("<html><body><p>a</p>後", "a\n後"),
        ("<html><body><pre>\nabc", "abc"),
        // `html` が閉じた後ろの字と、空白だけの後ろは、本文にしない。
        ("<html><body><p>x</p></body></html>junk", "x"),
        ("<p>x</p>junk", "x\njunk"),
        ("<br/>junk", "\njunk"),
        ("<html><body><p>a</p>\n  ", "a"),
    ] {
        let book = BookBuilder::new()
            .chapter_html("c.xhtml", xhtml)
            .build()
            .unwrap();
        assert_eq!(
            book.chapter(0).unwrap().plain_text().unwrap(),
            expected.into(),
            "{xhtml:?}"
        );
    }
}
