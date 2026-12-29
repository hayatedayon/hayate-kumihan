//! 辞書を行があふれた所で引いても、項目を作るときに引くのと同じ行になることを、乱数の段落で比べる。

use crate::book::Inner;
use crate::book::{Book, ChapterPart};
use crate::{Engine, LayoutSettings};

/// 再現できる乱数（xorshift）。
struct Random(u64);

impl Random {
    fn next(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.next(from.len())]
    }
}

const WORDS: &[&str] = &[
    "consideration",
    "international",
    "typesetting",
    "because",
    "information",
    "incomprehensibilities",
    "responsibility",
    "a",
    "of",
    "the",
    "office",
    "well-known",
    "don’t",
    "(parenthesis),",
    "“quotation”",
    "conversation;",
    "’tis",
    "abc123",
    "1234",
    "http://example.com/path",
    "com\u{ad}munication",
    "in\u{ad}ter\u{ad}national",
    "information12",
    "12typesetting",
    "cafe\u{301}terias",
];
const JAPANESE: &[&str] = &[
    "吾輩は猫である。",
    "「そうか」と彼は言った、",
    "名前はまだ無い。",
    "（記憶している）",
    "これは",
    "の話です。",
];

fn paragraph(random: &mut Random, japanese: bool) -> String {
    let mut out = String::new();
    for _ in 0..random.next(30) + 3 {
        if japanese && random.next(2) == 0 {
            out.push_str(random.pick(JAPANESE));
        }
        let word = random.pick(WORDS).to_string();
        let word = match (random.next(10), word.get(..3), word.get(3..)) {
            (0, Some(head), Some(tail)) => format!("{head}<em>{tail}</em>"),
            (1, ..) => format!("<a href=\"#x\">{word}</a>"),
            (2, ..) => format!("{word}。"),
            (3, ..) => format!("<ruby>{word}<rt>x</rt></ruby>"),
            _ => word,
        };
        out.push_str(&word);
        // 続く空白、改行、行の頭の空白も混ぜる。
        out.push_str(if japanese && random.next(2) == 0 {
            ""
        } else {
            random.pick(&[" ", " ", " ", " ", "   ", "\n", " \n\t "])
        });
    }
    out
}

const STYLES: &[&str] = &[
    "",
    "text-align: justify",
    "text-align: justify; text-justify: inter-character",
    "text-wrap: balance",
    "hanging-punctuation: allow-end",
    "word-break: break-all",
    "overflow-wrap: anywhere",
    "text-indent: 3em",
    "letter-spacing: 0.1em",
    "word-break: keep-all",
    "line-break: loose",
    "text-transform: uppercase",
    "font-variant: small-caps",
    "hyphens: manual",
    "white-space: nowrap",
    "text-combine-upright: digits 2",
    "white-space: pre-wrap; tab-size: 4",
    "white-space: pre-line",
];

/// 式に置く長い本文の形の字。行に入らないので、代わりの字に置き換わる。
fn formula(random: &mut Random) -> String {
    let words: Vec<&str> = (0..random.next(40) + 20)
        .map(|_| random.pick(&["information", "typesetting", "because", "of", "x"]))
        .collect();
    format!("<math><mtext>{}</mtext></math>", words.join(" "))
}

/// 段落。回り込みで行の長さが途中で変わる形、頭の字の飾り、式の代わりの字も混ぜる。
fn block(random: &mut Random, japanese: bool) -> String {
    let style = random.pick(STYLES);
    let mut text = paragraph(random, japanese);
    match random.next(8) {
        0 => text.insert_str(0, "<span class=\"float\">a box</span>"),
        1 => text.push_str(&formula(random)),
        2 => {
            return format!("<p class=\"first\" style=\"{style}\">{text}</p>");
        }
        _ => {}
    }
    format!("<p style=\"{style}\">{text}</p>")
}

fn book(seed: u64) -> Book {
    let mut random = Random(seed);
    let japanese = seed % 2 == 0;
    let vertical = seed % 4 < 3;
    let mut body = String::new();
    for _ in 0..12 {
        body.push_str(&block(&mut random, japanese));
    }
    let columns: String = (0..3).map(|_| block(&mut random, japanese)).collect();
    body.push_str(&format!("<div style=\"column-count: 2\">{columns}</div>"));
    for _ in 0..3 {
        body.push_str(&format!(
            "<table><tr><td>{}</td><td>{}</td><td>a</td></tr></table>",
            paragraph(&mut random, japanese),
            random.pick(WORDS)
        ));
    }
    let lang = if japanese { "ja" } else { "en" };
    Inner {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html lang=\"{lang}\"><body>{body}<p id=\"x\">x</p></body></html>")
                .into(),
            linear: true,
            ..Default::default()
        }],
        vertical,
        css: "p { margin: 0 } .first::first-letter { font-size: 2em } \
              .float { float: left; width: 5em; height: 4em }"
            .to_string(),
        ..Default::default()
    }
    .into_test_book()
}

fn lay(engine: &Engine, seed: u64, size: (f32, f32), eager: bool) -> String {
    crate::layout::set_eager_hyphenation(eager);
    let settings = LayoutSettings {
        page_width: size.0,
        page_height: size.1,
        margin: Some(10.0),
        font_size: 20.0,
        ..LayoutSettings::default()
    };
    let pages = engine
        .session(book(seed))
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    crate::layout::set_eager_hyphenation(false);
    pages.iter().map(|p| format!("{:?}\n", p.items)).collect()
}

/// 数のほかは同じで、数の差が 0.01 未満か。語をまとめて数えるか断片ごとに数えるかで、和の丸めがわずかに違う。
fn close(a: &str, b: &str) -> bool {
    let split = |t: &str| -> (String, Vec<f64>) {
        let number = |c: char| c.is_ascii_digit() || c == '.';
        let mut words = String::new();
        let mut numbers = Vec::new();
        let mut rest = t;
        while let Some(c) = rest.chars().next() {
            let end = if number(c) {
                let end = rest.find(|c| !number(c)).unwrap_or(rest.len());
                numbers.push(rest.get(..end).and_then(|n| n.parse().ok()).unwrap_or(0.0));
                words.push('#');
                end
            } else {
                words.push(c);
                c.len_utf8()
            };
            rest = rest.get(end..).unwrap_or_default();
        }
        (words, numbers)
    };
    let ((a, x), (b, y)) = (split(a), split(b));
    a == b && x.len() == y.len() && x.iter().zip(&y).all(|(x, y)| (x - y).abs() < 0.01)
}

#[test]
fn hyphenating_at_the_overflow_gives_the_same_lines() {
    let engine = Engine::builder().max_layout_threads(1).build();
    let mut split = false;
    for seed in 1..=48 {
        let mut random = Random(seed * 7919);
        for _ in 0..3 {
            // 字の幅の倍数ちょうどの長さは避ける。行がちょうど埋まる境では、語をまとめて足した幅と
            // 断片ごとに足した幅の丸めの違いで、入る字の数が変わりうる。
            let size = (
                150.007 + random.next(500) as f32,
                150.007 + random.next(500) as f32,
            );
            let eager = lay(&engine, seed, size, true);
            let lazy = lay(&engine, seed, size, false);
            split |= lazy.contains("ch: '-'");
            if !close(&eager, &lazy) {
                let at = eager
                    .chars()
                    .zip(lazy.chars())
                    .take_while(|(a, b)| a == b)
                    .count();
                let cut = |t: &str| -> String {
                    t.chars().skip(at.saturating_sub(900)).take(1200).collect()
                };
                panic!(
                    "seed {seed} size {size:?}\nE: {}\nL: {}",
                    cut(&eager),
                    cut(&lazy)
                );
            }
        }
    }
    assert!(split, "辞書の切れ目で分かれた行がある");
}

/// 整形の後で字の位置が直る並び（タブの展開、生成した字）でも、後から引く形は先に引く形と同じ行になる。
#[test]
fn words_are_split_after_their_positions_move() {
    let engine = Engine::builder().max_layout_threads(1).build();
    let word = "consideration";
    for (css, body) in [
        (
            "",
            format!("<p style=\"white-space: pre-wrap; tab-size: 4\">\n\t responsibility office {word}</p>"),
        ),
        (
            "p::before { content: \"incomprehensibilities \" }",
            format!("<p>{word}</p>"),
        ),
    ] {
        let book = Inner {
            chapters: vec![ChapterPart {
                href: "OEBPS/c.xhtml".to_string(),
                xhtml: format!("<html lang=\"en\"><body>{body}</body></html>").into(),
                linear: true,
                ..Default::default()
            }],
            css: format!("p {{ margin: 0 }} {css}"),
            ..Default::default()
        }.into_test_book();
        for width in 130..260 {
            let lay = |eager: bool| {
                crate::layout::set_eager_hyphenation(eager);
                let settings = LayoutSettings {
                    page_width: width as f32 + 0.007,
                    page_height: 800.0,
                    margin: Some(10.0),
                    font_size: 20.0,
                    ..LayoutSettings::default()
                };
                let pages = engine
                    .session(book.clone())
                    .unwrap()
                    .layout(&settings)
                    .unwrap()
                    .pages;
                crate::layout::set_eager_hyphenation(false);
                pages.iter().map(|p| format!("{:?}\n", p.items)).collect::<String>()
            };
            assert!(close(&lay(true), &lay(false)), "{body} {width}");
        }
    }
}

/// 章の本文を 1 度組むのにかかる時間。
fn time(engine: &Engine, body: &str, vertical: bool) -> std::time::Duration {
    let book = Inner {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html lang=\"en\"><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        vertical,
        ..Default::default()
    }
    .into_test_book();
    let settings = LayoutSettings::default();
    let mut session = engine.session(book).unwrap();
    let started = std::time::Instant::now();
    session.layout(&settings).unwrap();
    started.elapsed()
}

fn engine() -> Engine {
    Engine::builder().max_layout_threads(1).build()
}

#[test]
fn the_time_for_soft_hyphens_in_vertical_text_is_not_quadratic() {
    let engine = engine();
    crate::test_scaling::assert_not_quadratic("soft hyphens", 4000, |n| {
        time(&engine, &format!("<p>{}</p>", "ab\u{ad}".repeat(n)), true)
    });
}

#[test]
fn the_time_for_words_split_by_elements_is_not_quadratic() {
    let engine = engine();
    crate::test_scaling::assert_not_quadratic("split words", 4000, |n| {
        let words = "inter<em>national</em> ".repeat(n);
        time(&engine, &format!("<p>{words}</p>"), false)
    });
}

#[test]
fn the_time_for_a_vertical_cell_of_words_is_not_quadratic() {
    let engine = engine();
    crate::test_scaling::assert_not_quadratic("cell of words", 2000, |n| {
        let words = "international ".repeat(n);
        time(
            &engine,
            &format!("<table><tr><td>{words}</td></tr></table>"),
            true,
        )
    });
}

#[test]
fn a_vertical_word_longer_than_a_line_takes_linear_time() {
    let engine = engine();
    crate::test_scaling::assert_not_quadratic("縦組みの長い語", 4000, |n| {
        let body = format!("<p>{}</p>", "ab".repeat(n));
        time(&engine, &body, true)
    });
}

/// 本文の字と組んだ字の数が違っても（`ß` は大文字で 2 字）、後から引く道と先に引く道は同じになる。
#[cfg(feature = "hyphenation-en")]
#[test]
fn hyphenating_uppercased_letters_at_the_overflow_gives_the_same_lines() {
    let engine = engine();
    let body = "<p style=\"text-transform: uppercase\">straße straßenbahn information \
        großzügig incomprehensibilities responsibility</p>"
        .repeat(3);
    let book = || {
        Inner {
            chapters: vec![ChapterPart {
                href: "OEBPS/c.xhtml".to_string(),
                xhtml: format!("<html lang=\"ja\"><body>{body}</body></html>").into(),
                linear: true,
                ..Default::default()
            }],
            vertical: true,
            ..Default::default()
        }
        .into_test_book()
    };
    let mut split = false;
    for height in (150..600).step_by(11) {
        let settings = LayoutSettings {
            page_height: height as f32,
            margin: Some(10.0),
            font_size: 20.0,
            ..LayoutSettings::default()
        };
        let lay = |eager| {
            crate::layout::set_eager_hyphenation(eager);
            let pages = engine
                .session(book())
                .unwrap()
                .layout(&settings)
                .unwrap()
                .pages;
            crate::layout::set_eager_hyphenation(false);
            pages
                .iter()
                .map(|p| format!("{:?}\n", p.items))
                .collect::<String>()
        };
        let (eager, lazy) = (lay(true), lay(false));
        split |= lazy.contains("ch: '-'");
        assert!(close(&eager, &lazy), "height {height}");
    }
    assert!(split);
}
