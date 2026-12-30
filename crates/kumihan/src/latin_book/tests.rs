use super::is_latin;
use crate::book::{BookParts, ChapterPart};
use crate::{Book, LayoutSettings};

fn chapter(body: &str, linear: bool) -> ChapterPart {
    ChapterPart {
        href: "c.xhtml".into(),
        xhtml: format!("<html><body>{body}</body></html>").into(),
        linear,
        spine_index: 0,
        idref: None,
        semantic_types: Default::default(),
        continued: false,
        itemref_id: None,
        marks: Default::default(),
    }
}

fn book(language: Option<&str>, languages: &[&str], chapters: Vec<ChapterPart>) -> Book {
    let mut book = BookParts {
        chapters,
        ..BookParts::default()
    };
    book.metadata.language = language.map(str::to_string);
    book.metadata.languages = languages.iter().map(|s| (*s).to_string()).collect();
    book.into_book()
}

fn english(body: &str) -> Book {
    book(Some("en"), &[], vec![chapter(body, true)])
}

fn settings(default_language: Option<&str>) -> LayoutSettings {
    LayoutSettings {
        default_language: default_language.map(str::to_string),
        ..LayoutSettings::default()
    }
}

#[test]
fn the_language_of_the_book_decides_then_the_default_language() {
    let text = vec![chapter("<p>Call me Ishmael.</p>", true)];
    let latin = |language: Option<&str>, languages: &[&str], default: Option<&str>| {
        is_latin(&book(language, languages, text.clone()), &settings(default))
    };
    for tag in ["en", "en-US", "fr", "ru", "ar"] {
        assert!(latin(Some(tag), &[], None), "{tag}");
        assert!(latin(Some(tag), &[], Some("ja")), "{tag}");
        assert!(latin(None, &[tag], None), "{tag}");
    }
    for tag in ["ja", "zh-CN", "ko"] {
        assert!(!latin(Some(tag), &[], Some("en")), "{tag}");
        // 漢字の地域を決める言語が 1 つでもあれば、欧文の本にしない。
        assert!(!latin(Some("en"), &["en", tag], None), "{tag}");
        assert!(!latin(None, &["en", tag], None), "{tag}");
    }
    // 言語を書いていないのと同じ値。
    for tag in ["", "und", "zxx", "mul", "not a tag"] {
        assert!(!latin(Some(tag), &[], None), "{tag:?}");
        assert!(latin(Some(tag), &[], Some("en")), "{tag:?}");
        assert!(!latin(Some(tag), &[], Some("ja")), "{tag:?}");
    }
    assert!(!latin(None, &[], None));
    assert!(latin(None, &[], Some("en")));
    assert!(!latin(None, &[], Some("ja")));
}

#[test]
fn a_book_whose_text_is_mostly_kanji_kana_or_hangul_is_not_latin() {
    let en = |body: &str| is_latin(&english(body), &settings(None));
    assert!(!en("<p>これは日本語の本です。</p>"));
    assert!(!en("<p>コーヒー</p>"));
    assert!(!en("<p>한국어</p>"));
    // ちょうど 2 割は欧文の本、超えたら違う。約物・数字・空白は数えない。
    assert!(en("<p>abcdefgh 漢字 1234567890 。、…「」</p>"));
    assert!(!en("<p>abcdefg 漢字</p>"));
    // ルビの読みは数えない。
    assert!(en(
        "<p>abcdefgh<ruby>漢<rt>かんかんかんかん</rt></ruby>字</p>"
    ));
    // 字が無い本は、言語のとおり。
    assert!(en("<p>— 1 —</p>"));
    assert!(en(""));
}

#[test]
fn the_sample_is_the_head_of_the_linear_chapters() {
    let japanese = "<p>日本語の章</p>";
    let latin =
        |chapters: Vec<ChapterPart>| is_latin(&book(Some("en"), &[], chapters), &settings(None));
    assert!(!latin(vec![chapter(japanese, true)]));
    assert!(latin(vec![
        chapter(japanese, false),
        chapter("<p>abc</p>", true)
    ]));
    // 見本が埋まったら、残りの章は見ない。16 章は 1 つおきに読み、先の 8 章で埋まる。
    let part = "a".repeat(super::CHAPTER_LETTERS);
    let kanji = "漢".repeat(5_000);
    let full = super::SAMPLE_LETTERS / super::CHAPTER_LETTERS;
    let alternate = |latin_chapters: usize| {
        (0..2 * full)
            .map(|i| {
                let text = if i % 2 == 0 && i / 2 < latin_chapters {
                    &part
                } else {
                    &kanji
                };
                chapter(&format!("<p>{text}</p>"), true)
            })
            .collect::<Vec<ChapterPart>>()
    };
    assert!(latin(alternate(full)));
    assert!(!latin(alternate(full - 2)));
}

/// 欧文の長い前付けがあっても、後ろの章が見本に入る。
#[test]
fn a_long_latin_front_matter_does_not_hide_the_japanese_chapters() {
    let front = chapter(&format!("<p>{}</p>", "a".repeat(20_000)), true);
    let body = chapter(&format!("<p>{}</p>", "漢".repeat(2_000)), true);
    assert!(!is_latin(
        &book(Some("en"), &[], vec![front, body]),
        &settings(None)
    ));
}

/// 頭の大きな `<style>` があっても、本文を読む。
#[test]
fn the_sample_starts_at_the_body() {
    let style = "p { color: black } ".repeat(super::CHAPTER_BYTES / 10);
    for body_tag in ["<body>", "<BODY class='x'>"] {
        let mut page = chapter("", true);
        page.xhtml = format!(
            "<html><head><style>{style}</style></head>{body_tag}<p>日本語の本文</p></body></html>"
        )
        .into();
        assert!(
            !is_latin(&book(Some("en"), &[], vec![page]), &settings(None)),
            "{body_tag}"
        );
    }
}

#[test]
fn the_sample_reads_within_its_limits() {
    let latin =
        |chapters: Vec<ChapterPart>| is_latin(&book(Some("en"), &[], chapters), &settings(None));
    // 読む量の上限は、字の途中でも切れる。
    for pad in 0..4 {
        let body = format!(
            "<p>{}{}</p>",
            "a".repeat(pad),
            "é".repeat(super::CHAPTER_BYTES)
        );
        assert!(latin(vec![chapter(&body, true)]), "{pad}");
    }
    // 本全体で読む量を超えた章は見ない。`<body` を探した分も数える。
    let mut heavy = chapter("<p>abc</p>", true);
    heavy.xhtml = format!(
        "<html><head><!--{}--></head><body><p>abc</p></body></html>",
        "x".repeat(super::BOOK_BYTES)
    )
    .into();
    assert!(is_latin(
        &book(
            Some("en"),
            &[],
            vec![
                heavy,
                chapter(&format!("<p>{}</p>", "漢".repeat(100)), true)
            ]
        ),
        &settings(None)
    ));
}

/// コメント・`script`・`style` の中の `<body` は、本文の始まりにしない。
#[test]
fn a_body_tag_inside_a_comment_or_a_script_is_not_the_body() {
    let big = "p { color: black } ".repeat(super::CHAPTER_BYTES / 10);
    for head in [
        format!("<!-- <body> --><style>{big}</style>"),
        format!("<script>var s = '<body>';</script><style>{big}</style>"),
        format!("<style>/* <body> */ {big}</style>"),
    ] {
        let mut page = chapter("", true);
        page.xhtml =
            format!("<html><head>{head}</head><body><p>日本語の本文</p></body></html>").into();
        assert!(
            !is_latin(&book(Some("en"), &[], vec![page]), &settings(None)),
            "{}",
            &head[..20]
        );
    }
}

fn parts(count: usize, letter: char) -> Vec<ChapterPart> {
    let text = letter.to_string().repeat(super::CHAPTER_LETTERS);
    (0..count)
        .map(|_| chapter(&format!("<p>{text}</p>"), true))
        .collect()
}

/// 欧文の章が先に続いても、本全体に散らした見本が後ろの日本語の章を見る。日本語の章が少しある欧文の本は、
/// 欧文の本のまま。
#[test]
fn the_sample_is_spread_over_the_book() {
    let mut late = parts(10, 'a');
    late.extend(parts(10, '漢'));
    assert!(!is_latin(&book(Some("en"), &[], late), &settings(None)));
    let mut few = parts(10, 'a');
    few.extend(parts(2, '漢'));
    few.extend(parts(28, 'a'));
    assert!(is_latin(&book(Some("en"), &[], few), &settings(None)));
}

/// 読む章の数には上限がある。字の無い章も数える。
#[test]
fn the_sample_reads_a_limited_number_of_chapters() {
    let empty = (0..20_000).map(|_| chapter("<img/>", true)).collect();
    let read = super::sample(&book(Some("en"), &[], empty)).unwrap();
    assert_eq!((read.chapters, read.letters), (super::MAX_CHAPTERS, 0));
}

#[test]
fn the_sample_reads_only_as_far_as_the_letters_it_takes() {
    let body = "<p>abcdefghij</p>".repeat(3_000);
    let book = english(&body);
    crate::html::take_scanned();
    assert!(!super::mostly_cjk(&book).unwrap());
    let work = crate::html::take_scanned();
    // 1 章から取るのは 500 字で、本文は 5 万バイトある。
    assert!(work < body.len() / 20, "{work} / {}", body.len());
}

#[test]
fn stopping_early_takes_the_same_letters_wherever_the_chapter_is_cut() {
    let xhtml = concat!(
        "<?xml version=\"1.0\"?><html xmlns:epub=\"http://www.idpf.org/2007/ops\"><head><title>t</title>",
        "<style>p{}</style></head><body><h1>Ti&#x74;le</h1>\n<p>ab <em>cd</em>&amp;ef&#28450;gh</p>",
        "<!-- note --><p>ij<![CDATA[kl<m>]]>no<br/></br>pq</p><pre>\nrs  t</pre>",
        "<p><ruby>漢<rp>(</rp><rt>かん</rt><rp>)</rp>字<rt>じ</rt></ruby>uv<ruby>w<ruby>x<rt>y</rt></ruby></ruby></p>",
        "<template><p>no</p></template><epub:switch><epub:case required-namespace=\"urn:x\">no</epub:case>",
        "<epub:default>zz</epub:default></epub:switch><table><caption>ca</caption><tr><td>da</td></tr></table>",
        "<math alttext=\"e\"><mi>f</mi></math><svg><text>g</text></svg><script>var h;</script>",
        "<hr/><ul><li>li</li></ul><html lang=\"en\"><div>mm <img alt=\"n\" src=\"a.png\"/> oo</div>",
        "</body></html>after<p>tail",
    );
    let letters = |text: String, n: usize| -> String {
        text.chars().filter(|c| c.is_alphabetic()).take(n).collect()
    };
    let cuts = xhtml.char_indices().map(|(at, _)| at).chain([xhtml.len()]);
    for cut in cuts {
        let head = &xhtml[..cut];
        let whole = crate::html::plain_text_of_markup(head, "c.xhtml");
        let total = whole.chars().filter(|c| c.is_alphabetic()).count();
        for n in 0..=total + 1 {
            let short = crate::html::plain_text_of_markup_letters(head, "c.xhtml", n);
            assert_eq!(
                letters(short, n),
                letters(whole.clone(), n),
                "{n} 字、{head:?}"
            );
        }
    }
}
