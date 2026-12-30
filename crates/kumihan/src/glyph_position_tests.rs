//! 組んだ字の位置と字数が、本文（`chapter_plain_text`）の位置と字数であること。

use crate::book::{BookParts, ChapterPart};
use std::collections::HashMap;

use crate::book::{chapter_plain_text, Book};
use crate::display::{DisplayItem, GlyphPlacement, Page};
use crate::location::{BookPosition, ChapterRange, CharOffset, TextRange};
use crate::test_chapters::{Rng, Spec};
use crate::{Engine, LayoutSettings};

fn book(body: &str, vertical: bool, css: &str) -> Book {
    BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        vertical,
        css: css.to_string(),
        ..Default::default()
    }
    .into_book()
}

/// ページと、その章の本文の字。
fn laid_out(body: &str, vertical: bool, css: &str) -> (Vec<Page>, Vec<char>) {
    let book = book(body, vertical, css);
    let plain = chapter_plain_text(&book.chapters[0]).chars().collect();
    let pages = Engine::new()
        .session(book)
        .unwrap()
        .layout(&LayoutSettings::default())
        .unwrap()
        .pages;
    (pages, plain)
}

fn glyphs(pages: &[Page]) -> Vec<GlyphPlacement> {
    pages
        .iter()
        .flat_map(|p| &p.items)
        .filter_map(|i| match i {
            DisplayItem::Glyph(g) if !g.annotation() => Some(g.clone()),
            _ => None,
        })
        .collect()
}

/// 字の形を変える指定（大文字と小文字、全角）を戻して比べる。
fn same_char(drawn: char, source: char) -> bool {
    // CSS で残したタブは、本文では空白 1 つの字。
    let space = |c: char| matches!(c, ' ' | '\t' | '\u{a0}' | '\u{3000}');
    let narrow = |c: char| match c {
        '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
        c => c,
    };
    let drawn = narrow(drawn);
    drawn == source
        || (space(drawn) && space(source))
        || source.to_uppercase().any(|c| c == drawn)
        || source.to_lowercase().any(|c| c == drawn)
}

/// 本文の字を持つ字形は、その位置の本文の字で、重ならず、`drawn` の字はすべて 1 度ずつ現れる。
fn check(body: &str, vertical: bool, css: &str, drawn: impl Fn(char) -> bool) {
    let (pages, plain) = laid_out(body, vertical, css);
    let what = format!("{body:?} {css} vertical={vertical}");
    let mut end = 0;
    for page in &pages {
        assert!(
            end <= page.char_start.get() && page.char_start <= page.char_end,
            "{what}: a page starts at {} after one ending at {end}",
            page.char_start.get()
        );
        end = page.char_end.get();
    }
    // 注記（ルビの読み、圏点、生成した字、印、行末のハイフン）も本文の中の範囲を持つ。
    for item in pages.iter().flat_map(|p| &p.items) {
        if let DisplayItem::Glyph(g) = item {
            let range = g.text_range();
            assert!(
                range.end().get() <= plain.len(),
                "{what}: {:?} (annotation: {}) has {range:?} past the text",
                g.ch,
                g.annotation()
            );
        }
    }
    let mut seen: HashMap<usize, char> = HashMap::new();
    for g in glyphs(&pages) {
        let start = g.char_offset as usize;
        assert!(
            start + usize::from(g.char_len) <= plain.len(),
            "{what}: {:?} at {start} is past the text",
            g.ch
        );
        if g.char_len > 0 {
            assert!(
                same_char(g.ch, plain[start]),
                "{what}: {:?} at {start}, the text has {:?}",
                g.ch,
                plain[start]
            );
        }
        for at in start..start + usize::from(g.char_len) {
            if let Some(other) = seen.insert(at, g.ch) {
                panic!("{what}: {other:?} and {:?} both cover {at}", g.ch);
            }
        }
    }
    for (at, &c) in plain.iter().enumerate() {
        if drawn(c) {
            assert!(seen.contains_key(&at), "{what}: {c:?} at {at} is not drawn");
        }
    }
}

/// 本文の字のうち、紙面に必ず出るもの（空白と、行末でだけ出る soft hyphen のほか）。
fn visible(c: char) -> bool {
    !c.is_whitespace() && c != '\u{ad}'
}

fn both(body: &str, css: &str) {
    for vertical in [false, true] {
        check(body, vertical, css, visible);
    }
}

#[test]
fn newlines_and_tabs_of_preformatted_text_take_one_position_each() {
    for white_space in ["pre", "pre-wrap", "pre-line"] {
        let css = format!("p {{ white-space: {white_space}; }}");
        both("<p>\ta\nb\t\tc\r\nd\n\n</p><p>CD</p>", &css);
    }
    let (pages, plain) = laid_out("<pre>\ta\nb\n\n</pre><p>CD</p>", false, "");
    assert_eq!(plain.iter().collect::<String>(), "\ta\nb\n\n\nCD");
    let got: Vec<_> = glyphs(&pages)
        .iter()
        .map(|g| (g.ch, g.char_offset, g.char_len))
        .collect();
    // タブは空白の字形 1 つで、タブの 1 字を持つ。
    assert_eq!(
        got,
        [
            (' ', 0, 1),
            ('a', 1, 1),
            ('b', 3, 1),
            ('C', 7, 1),
            ('D', 8, 1)
        ]
    );
    assert_eq!(pages.last().unwrap().char_end.get(), 9);
    // 後ろの段落の範囲の矩形は、その段落の字の分だけ。
    let range = TextRange::new(CharOffset::new(7), CharOffset::new(9));
    let area = |rects: Vec<crate::display::Rect>| -> f32 {
        rects.iter().map(|r| r.width * r.height).sum()
    };
    let cells = glyphs(&pages)
        .iter()
        .filter(|g| "CD".contains(g.ch))
        .map(|g| g.cell())
        .collect();
    assert!(
        (area(
            pages[0].rects_for_range(ChapterRange::new(pages[0].range().chapter_index(), range))
        ) - area(cells))
        .abs()
            < 1.0
    );
}

#[test]
fn a_newline_in_a_ruby_base_takes_no_position() {
    both(
        "<p><ruby>本\n気\t度<rt>ほんきど</rt></ruby>だ</p><p>CD</p>",
        "",
    );
}

#[test]
fn generated_and_replaced_text_takes_no_chars() {
    for css in [
        "p span::before { content: 'xy'; }",
        "p span::after { content: 'xy'; }",
        "p::before { content: 'xy'; }",
        "p::after { content: 'xy'; }",
        "li::before { content: 'xy'; }",
    ] {
        both(
            "<p>ab<span>cd</span>ef</p><p><span>gh</span></p><ul><li>ij</li></ul>",
            css,
        );
    }
    for vertical in [false, true] {
        let css = ".r { content: 'xyz'; }";
        check("<p>AB</p><p class=r>cd</p><p>EF</p>", vertical, css, |c| {
            "ABEF".contains(c)
        });
    }
}

#[test]
fn a_case_change_that_adds_chars_keeps_the_positions_of_the_text() {
    for css in [
        "p { text-transform: uppercase; }",
        "p { text-transform: lowercase; }",
        "p { text-transform: capitalize; }",
        "p { text-transform: full-width; }",
        "p { font-variant: small-caps; }",
        "p { font-variant-caps: all-small-caps; }",
        "p::first-letter { font-size: 2em; }",
        "p { text-transform: uppercase; } p::first-letter { font-size: 2em; }",
    ] {
        both("<p>ßaß İst ﬁn “quoted” straße ǅ</p><p>CD</p>", css);
        both("<p>ß first</p><p>İ second</p>", css);
    }
}

#[test]
fn a_formula_and_a_replaced_quotation_mark_stay_in_their_own_range() {
    for (body, css) in [
        (
            "<p>a<math><mfrac><mn>12</mn><mi>x</mi></mfrac></math>b</p><p>CD</p>",
            "",
        ),
        (
            "<p>a<math>\n <msqrt>\n <mi>x</mi>\n </msqrt>\n </math>b</p><p>CD</p>",
            "",
        ),
        ("<p>a<q>in</q>b</p><p>CD</p>", "q { quotes: '<<' '>>'; }"),
    ] {
        for vertical in [false, true] {
            let (pages, plain) = laid_out(body, vertical, css);
            let mut covered = vec![false; plain.len()];
            for g in glyphs(&pages) {
                let start = g.char_offset as usize;
                let end = start + usize::from(g.char_len);
                assert!(end <= covered.len(), "{body}: {:?} is past the text", g.ch);
                for (at, seen) in covered.iter_mut().enumerate().take(end).skip(start) {
                    assert!(!*seen, "{body}: two glyphs cover {at}: {:?}", g.ch);
                    *seen = true;
                }
            }
            for (at, &c) in plain.iter().enumerate() {
                if "abCD".contains(c) {
                    assert!(covered[at], "{body}: {c:?} at {at}");
                }
            }
        }
    }
}

/// 整形済みの指定と、字を変える指定と、行内の箱を混ぜた章。
const CHAPTERS: Spec = Spec {
    pieces: &[
        "a",
        "b",
        "word",
        "Extraordinarily",
        "ß",
        "İ",
        "本",
        "語",
        "。",
        "、",
        "1",
        "23",
        "“",
        "(",
        " ",
        "  ",
        "\n",
        "\t",
        "&#13;",
        "\u{3000}",
        "&#xa0;",
        "\u{ad}",
        "ｶﾞ",
        "e\u{301}",
        "regular&#xad;ly",
    ],
    pieces_max: 12,
    inlines: &[
        "<ruby>{pick:本気|本\n気|\t字}<rt>よみ</rt></ruby>",
        "<span class=warichu>{text}</span>",
        "<span class=tcy>{pick:12|ab|!?}</span>",
        "<span class=h>{text}</span>",
        "<span class=g>{text}</span>",
        "<span class=t>{text}</span>",
        "<br/>",
        "<span class=e>{text}</span>",
        "<span class=a>{text}</span>",
        "{text}",
        "{text}",
    ],
    inlines_max: 5,
    blocks: &[
        "<pre>{body}</pre>",
        "<ul><li class=\"{class}\">{body}</li></ul>",
        "<table><tr><td class=\"{class}\">{body}</td><td>{body}</td></tr></table>",
        "<p class=\"{class}\">{body}</p>",
        "<p class=\"{class}\">{body}</p>",
        "<p class=\"{class}\">{body}</p>",
    ],
    blocks_max: 4,
    classes: &["", "n", "w", "l", "p", "q", "u", "s", "f"],
};

#[test]
fn glyph_positions_match_the_text_in_random_chapters() {
    let css = ".n { white-space: nowrap; } .w { white-space: pre-wrap; } \
               .l { white-space: pre-line; } .p { white-space: pre; } \
               .q { text-transform: uppercase; } .u { text-transform: capitalize; } \
               .s { font-variant: small-caps; } .f::first-letter { font-size: 2em; } \
               .tcy { text-combine-upright: all; } .h { writing-mode: horizontal-tb; } \
               .g::before { content: 'xy'; } .t { text-transform: lowercase; tab-size: 3; } \
               .e { text-emphasis: filled sesame; } p.a::before { content: 'z'; } \
               .n::after { content: 'w'; }";
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for _ in 0..600 {
        let body = CHAPTERS.body(&mut rng);
        check(&body, rng.below(2) == 0, css, visible);
    }
}

/// 整形済みの本文の中と、その後ろの段落で、検索の当たりの矩形・指した位置・選んだ文・
/// ページの先頭から引いた本文が、紙面の字と合う。
#[test]
fn hits_points_selections_and_page_text_agree_with_the_page_after_preformatted_text() {
    let lines: String = (0..40).map(|i| format!("\tline{i}\t\tq{i}x\n\n")).collect();
    let body = format!("<pre>{lines}\tneedle\n</pre><p>あとの needle です。</p>");
    for vertical in [false, true] {
        let book = book(&body, vertical, "");
        let (pages, plain) = laid_out(&body, vertical, "");
        assert!(pages.len() > 1, "the text should not fit on one page");
        for page in &pages {
            let first = page
                .items
                .iter()
                .find_map(|i| match i {
                    DisplayItem::Glyph(g)
                        if !g.annotation() && g.char_len > 0 && !g.ch.is_whitespace() =>
                    {
                        Some(g)
                    }
                    _ => None,
                })
                .unwrap();
            let start = page.char_start;
            let text = book
                .text_in(crate::location::ChapterRange::new(
                    0,
                    crate::location::TextRange::new(
                        start,
                        crate::location::CharOffset::new(usize::MAX),
                    ),
                ))
                .unwrap();
            let text = text.trim_start();
            assert!(text.starts_with(first.ch), "{text:?} {:?}", first.ch);
        }
        let needle: Vec<char> = "needle".chars().collect();
        let hits: Vec<usize> = plain
            .windows(needle.len())
            .enumerate()
            .filter_map(|(at, w)| (w == needle).then_some(at))
            .collect();
        assert_eq!(hits.len(), 2);
        for at in hits {
            let range = TextRange::new(CharOffset::new(at), CharOffset::new(at + needle.len()));
            assert_eq!(book.text_in(ChapterRange::new(0, range)).unwrap(), "needle");
            let page = pages
                .iter()
                .find(|p| p.char_start.get() <= at && at < p.char_end.get())
                .unwrap();
            let rects =
                page.rects_for_range(ChapterRange::new(page.range().chapter_index(), range));
            let inside = |g: &GlyphPlacement| {
                let cell = g.cell();
                let (x, y) = (cell.x + cell.width / 2.0, cell.y + cell.height / 2.0);
                rects
                    .iter()
                    .any(|r| x >= r.x && x <= r.x + r.width && y >= r.y && y <= r.y + r.height)
            };
            let covered: String = glyphs(std::slice::from_ref(page))
                .iter()
                .filter(|g| inside(g))
                .map(|g| g.ch)
                .collect();
            assert_eq!(covered, "needle", "vertical={vertical}");
            for g in glyphs(std::slice::from_ref(page))
                .iter()
                .filter(|g| g.char_len > 0)
            {
                let cell = g.cell();
                let (x, y) = if vertical {
                    (cell.x + cell.width / 2.0, cell.y + cell.height / 4.0)
                } else {
                    (cell.x + cell.width / 4.0, cell.y + cell.height / 2.0)
                };
                let start = g.char_offset as usize;
                assert_eq!(
                    page.position_at_point((x, y)),
                    Some(BookPosition::new(0, CharOffset::new(start)))
                );
                let range = TextRange::new(CharOffset::new(start), CharOffset::new(start + 1));
                let text = book.text_in(ChapterRange::new(0, range)).unwrap();
                // タブは空白の字形で描く。
                let drawn = if text == "\t" { " " } else { &text };
                assert_eq!(drawn, g.ch.to_string());
            }
        }
    }
}

/// ページの全部の字形を、(字, 位置, 字数) で。`annotation` で注記か本文の字かを選ぶ。
fn ranges(pages: &[Page], annotation: bool) -> Vec<(char, usize, usize)> {
    pages
        .iter()
        .flat_map(|p| &p.items)
        .filter_map(|i| match i {
            DisplayItem::Glyph(g) if g.annotation() == annotation => {
                Some((g.ch, g.char_offset as usize, usize::from(g.char_len)))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn a_soft_hyphen_mark_sits_between_the_chars_around_it() {
    // 辞書が分けない綴りにして、行末の印を soft hyphen のものだけにする。
    let body = "<p>\t\tqqqq\u{ad}qqqq\t\nzzzz\u{ad}zzzz</p>";
    for white_space in ["pre-wrap", "pre-line", "normal"] {
        let css = format!("p {{ white-space: {white_space}; }}");
        let (pages, plain) = laid_out(body, false, &css);
        let soft: Vec<usize> = plain
            .iter()
            .enumerate()
            .filter_map(|(at, &c)| (c == '\u{ad}').then_some(at))
            .collect();
        // 幅の狭い版面で、soft hyphen のところで行を分ける。印は次の字の位置にある。
        // 分かれる幅は字体の字の幅で変わるので、幅を変えて組む。
        let marks: Vec<_> = [80.0, 100.0, 120.0, 140.0]
            .into_iter()
            .flat_map(|page_width| {
                let settings = LayoutSettings {
                    page_width,
                    margin: Some(10.0),
                    ..LayoutSettings::default()
                };
                let narrow = Engine::new()
                    .session(book(body, false, &css))
                    .unwrap()
                    .layout(&settings)
                    .unwrap()
                    .pages;
                ranges(&narrow, true)
            })
            .collect();
        assert!(!marks.is_empty(), "{white_space}: no hyphen was drawn");
        for (ch, at, len) in marks {
            assert!(
                ch == '-' && soft.contains(&(at - 1)) && len == 0,
                "{ch:?} {at} {len}"
            );
        }
        assert!(ranges(&pages, true)
            .iter()
            .all(|m| soft.contains(&(m.1 - 1))));
    }
}

#[test]
fn readings_and_marks_cover_their_base_and_generated_text_covers_nothing() {
    for vertical in [false, true] {
        let (pages, plain) = laid_out(
            "<p>あ<ruby>本気<rt>ほんきのきもち</rt></ruby><em>だよ</em></p><p class=b>CD</p>\
             <ul><li>ef</li></ul>",
            vertical,
            "em { text-emphasis: filled sesame; } .b::before { content: 'x'; } \
             .b::after { content: 'y'; }",
        );
        assert_eq!(plain.iter().collect::<String>(), "あ本気だよ\nCD\nef");
        let marks = ranges(&pages, true);
        let of = |ch: char| {
            marks
                .iter()
                .filter(|m| m.0 == ch)
                .map(|m| (m.1, m.2))
                .collect::<Vec<_>>()
        };
        // ルビの読みは親文字の範囲。
        assert!("ほんきのきもち"
            .chars()
            .all(|c| of(c).iter().all(|&r| r == (1, 2))));
        // 圏点は付いている字。
        assert_eq!(of('﹅'), [(3, 1), (4, 1)], "{marks:?}");
        // 前の生成は段落の最初の字、後ろの生成は段落の終わり。
        assert_eq!(of('x'), [(6, 0)]);
        assert_eq!(of('y'), [(8, 0)]);
        // 箇条書きの印は項目の最初の字。
        assert_eq!(of('・'), [(9, 0)], "{marks:?}");
    }
}

#[test]
fn a_cluster_drawn_with_two_glyphs_covers_its_chars_once() {
    for vertical in [false, true] {
        for body in ["<p>aｶﾞb</p><p>CD</p>", "<p>aİb</p><p>CD</p>"] {
            check(body, vertical, "p { text-transform: lowercase; }", visible);
        }
        // 2 つ目の字形の前でページが切れても、範囲が前後しない。
        let body = format!("<p>{}</p>", "ｶﾞ".repeat(400));
        check(&body, vertical, "", visible);
        // まとまりを選ぶと、その字形がすべて塗られ、隣の字を選んでも塗られない。
        let (pages, _) = laid_out("<p>aｶﾞb</p>", vertical, "");
        let area = |rects: Vec<crate::display::Rect>| -> f32 {
            rects.iter().map(|r| r.width * r.height).sum()
        };
        let cells = |chars: &[char]| {
            let cells = glyphs(&pages)
                .iter()
                .filter(|g| chars.contains(&g.ch))
                .map(|g| g.cell())
                .collect();
            area(cells)
        };
        let parts: [(usize, usize, &[char]); 3] =
            [(0, 1, &['a']), (1, 3, &['ｶ', '\u{ff9e}']), (3, 4, &['b'])];
        for (start, end, chars) in parts {
            let range = TextRange::new(CharOffset::new(start), CharOffset::new(end));
            let got = area(
                pages[0]
                    .rects_for_range(ChapterRange::new(pages[0].range().chapter_index(), range)),
            );
            assert!(
                (got - cells(chars)).abs() < 1.0,
                "vertical={vertical} {chars:?}: {got} != {}",
                cells(chars)
            );
        }
    }
}

#[test]
fn annotations_change_no_range_of_the_page_or_of_a_selection() {
    let marked = "<p><ruby>本<rt>ほん</rt></ruby>を<em>読む</em></p><ul><li>次</li></ul>";
    let plain_body = "<p>本を読む</p><ul><li>次</li></ul>";
    let css = "em { text-emphasis: filled sesame; } p::before { content: 'x'; }";
    for vertical in [false, true] {
        let (pages, plain) = laid_out(marked, vertical, css);
        let (bare, _) = laid_out(plain_body, vertical, "li { list-style-type: none; }");
        for (page, other) in pages.iter().zip(&bare) {
            assert_eq!(page.char_start, other.char_start);
            assert_eq!(page.char_end, other.char_end);
            for start in 0..plain.len() {
                let range = TextRange::new(CharOffset::new(start), CharOffset::new(start + 1));
                // 注記の字形は、選んだ範囲の矩形に数えない。
                assert_eq!(
                    page.rects_for_range(ChapterRange::new(page.range().chapter_index(), range))
                        .len(),
                    other
                        .rects_for_range(ChapterRange::new(other.range().chapter_index(), range))
                        .len()
                );
            }
        }
    }
}

/// まとまりの 2 つ目かどうかの印は、字形の画像を分けない。
#[test]
fn a_glyph_drawn_in_a_cluster_and_alone_shares_its_image() {
    let engine = Engine::new();
    let pages = engine
        .session(book("<p>ｶﾞ</p><p>ﾞ</p>", false, ""))
        .unwrap()
        .layout(&LayoutSettings::default())
        .unwrap()
        .pages;
    let fonts = engine.fonts().clone();
    let drawn = glyphs(&pages);
    assert_eq!(drawn.len(), 3, "{drawn:?}");
    for glyph in &drawn {
        assert!(fonts
            .glyph_image(crate::Glyph::new(glyph), 1.0)
            .ok()
            .flatten()
            .is_some());
    }
    assert_eq!(engine.stats().glyph_cache_images, 2);
}

/// 大文字にして 2 字になる字（ß は SS）は、選ぶと 2 字とも塗られる。
#[test]
fn a_char_that_grows_into_two_glyphs_is_selected_whole() {
    let css = "p { text-transform: uppercase; }";
    for vertical in [false, true] {
        let (pages, _) = laid_out("<p>aßb</p>", vertical, css);
        let area = |rects: Vec<crate::display::Rect>| -> f32 {
            rects.iter().map(|r| r.width * r.height).sum()
        };
        let drawn = glyphs(&pages);
        for (start, chars) in [(0, &drawn[0..1]), (1, &drawn[1..3]), (2, &drawn[3..4])] {
            let range = TextRange::new(CharOffset::new(start), CharOffset::new(start + 1));
            let got = area(
                pages[0]
                    .rects_for_range(ChapterRange::new(pages[0].range().chapter_index(), range)),
            );
            let want = area(chars.iter().map(|g| g.cell()).collect());
            assert!(
                (got - want).abs() < 1.0,
                "vertical={vertical} {start}: {got} != {want}"
            );
        }
        check("<p>aßb</p><p>CD</p>", vertical, css, visible);
    }
}

/// 本文の `at` の字だけを選ぶと、`glyphs` の字形の枠がちょうど塗られる（1 ページ目）。
fn selects(page: &Page, at: usize, glyphs: &[GlyphPlacement], what: &str) {
    let area = |rects: Vec<crate::display::Rect>| -> f32 {
        rects.iter().map(|r| r.width * r.height).sum()
    };
    let range = TextRange::new(CharOffset::new(at), CharOffset::new(at + 1));
    let got = area(page.rects_for_range(ChapterRange::new(page.range().chapter_index(), range)));
    let want = area(glyphs.iter().map(|g| g.cell()).collect());
    assert!((got - want).abs() < 1.0, "{what} {at}: {got} != {want}");
}

fn chars(glyphs: &[GlyphPlacement]) -> String {
    glyphs.iter().map(|g| g.ch).collect()
}

#[test]
fn a_char_that_grows_in_a_ruby_base_is_selected_whole() {
    let body = "<p>a<ruby>aßb<rt>よみ</rt></ruby>c</p><p>CD</p>";
    let css = "p { text-transform: uppercase; }";
    for vertical in [false, true] {
        let (pages, _) = laid_out(body, vertical, css);
        let drawn = glyphs(&pages);
        assert_eq!(chars(&drawn[..6]), "AASSBC", "vertical={vertical}");
        selects(&pages[0], 2, &drawn[2..4], "ruby base");
        selects(&pages[0], 3, &drawn[4..5], "ruby base");
        check(body, vertical, css, visible);
    }
}

#[test]
fn a_char_that_grows_is_selected_whole_across_a_line_break() {
    // 両端そろえが字の間を広げないよう、左にそろえる。
    let css = "p { text-transform: uppercase; word-break: break-all; text-align: left; }";
    for vertical in [false, true] {
        // 頭に同じ幅の S を 1 つ足すと、1 行目の終わりに来るのが 2 字形の前か後ろかが必ず入れ替わる。
        // 違う字を足すと、字体の幅しだいで、どちらも行の切れ目が 2 字形の間に来ないことがある。
        let mut split = 0;
        for head in ["", "s"] {
            let body = format!("<p>{head}{}</p>", "ß".repeat(150));
            let (pages, _) = laid_out(&body, vertical, css);
            let drawn = glyphs(&pages);
            let what = format!("head={head:?} vertical={vertical}");
            for (i, pair) in drawn[head.len()..].chunks(2).enumerate() {
                if !pages[0]
                    .items
                    .iter()
                    .any(|item| matches!(item, DisplayItem::Glyph(g) if g.cell() == pair[1].cell()))
                {
                    break;
                }
                let (a, b) = (pair[0].cell(), pair[1].cell());
                let next_line = if vertical {
                    (a.x - b.x).abs() > 1.0
                } else {
                    (a.y - b.y).abs() > 1.0
                };
                split += usize::from(next_line);
                selects(&pages[0], head.len() + i, pair, &what);
            }
            check(&body, vertical, css, visible);
        }
        assert!(
            split > 0,
            "vertical={vertical}: no line breaks inside a pair"
        );
    }
}

#[test]
fn a_first_letter_that_grows_is_selected_whole() {
    for css in [
        "p { text-transform: uppercase; } p::first-letter { font-size: 3em; }",
        "p { text-transform: capitalize; } p::first-letter { font-size: 3em; }",
    ] {
        for vertical in [false, true] {
            let body = "<p>ßab</p><p>CD</p>";
            let (pages, _) = laid_out(body, vertical, css);
            let drawn = glyphs(&pages);
            let what = format!("{css} vertical={vertical}");
            assert!(
                chars(&drawn[..2]).eq_ignore_ascii_case("ss"),
                "{what}: {drawn:?}"
            );
            selects(&pages[0], 0, &drawn[0..2], &what);
            selects(&pages[0], 1, &drawn[2..3], &what);
            check(body, vertical, css, visible);
        }
    }
}

/// 整形済みの文章の空行は、行ごとに別の位置を持ち、キャレットも別の行に立つ。
#[test]
fn every_empty_line_of_preformatted_text_has_its_own_caret() {
    for vertical in [false, true] {
        let (pages, plain) = laid_out("<pre>a\n\n\nb</pre>", vertical, "");
        assert_eq!(plain.iter().collect::<String>(), "a\n\n\nb");
        // 1 は `a` の行の終わり、2 と 3 は空行、4 は `b`。
        let lines: Vec<f32> = (1..=4)
            .map(|at| {
                let at = crate::location::BookPosition::new(0, CharOffset::new(at));
                let rect = pages[0].caret_rect(at).unwrap();
                if vertical {
                    rect.x
                } else {
                    rect.y
                }
            })
            .collect();
        for (i, line) in lines.iter().enumerate() {
            assert!(
                !lines[i + 1..].contains(line),
                "vertical={vertical} {lines:?}"
            );
        }
    }
}

/// `alttext` の式は全部の字形が式全体を指すので、1 つの大きな字として、点から位置、キャレット、
/// 選択の矩形を扱う。
#[test]
fn a_described_formula_is_one_character_for_the_caret_and_selection() {
    let formula = "<math alttext=\"one over two\"><mn>1</mn><mo>+</mo><mn>234567</mn></math>";
    for (body, vertical) in [
        (format!("<p>ab{formula}</p>"), false),
        (format!("<p>ab{formula}</p><p>cd</p>"), false),
        (format!("<p>ab{formula}</p>"), true),
        (format!("<p dir=\"rtl\">{formula}</p>"), false),
    ] {
        let (pages, _) = laid_out(&body, vertical, "");
        let page = &pages[0];
        let all: Vec<GlyphPlacement> = glyphs(&pages)
            .into_iter()
            .filter(|g| g.char_len > 1)
            .collect();
        assert!(all.len() > 2, "{body}");
        let start = all[0].char_offset as usize;
        let end = start + usize::from(all[0].char_len);
        let lead = |r: crate::Rect| if vertical { r.y } else { r.x };
        let trail = |r: crate::Rect| {
            if vertical {
                r.y + r.height
            } else {
                r.x + r.width
            }
        };
        let from = all.iter().map(|g| lead(g.cell())).fold(f32::MAX, f32::min);
        let to = all.iter().map(|g| trail(g.cell())).fold(f32::MIN, f32::max);
        let across = all[0].cell();
        let at = |part: f32| {
            let along = from + (to - from) * part;
            let position = if vertical {
                page.position_at_point((across.x + across.width / 2.0, along))
            } else {
                page.position_at_point((along, across.y + across.height / 2.0))
            };
            position.unwrap().char_offset.get()
        };
        assert_eq!((at(0.2), at(0.8)), (start, end), "{body} {vertical}");
        let position = |offset| BookPosition::new(0, CharOffset::new(offset));
        for (offset, edge) in [(start, from), (end, to)] {
            let line = page.line_of(position(offset)).unwrap();
            for caret in [
                page.caret_rect(position(offset)),
                page.caret_rect_on(line, position(offset)),
            ] {
                let caret = caret.unwrap();
                // 次の行の頭に送る位置は、式の後ろではない。
                if offset == end && body.contains("cd") && lead(caret) < from {
                    continue;
                }
                assert!(
                    (lead(caret) - edge).abs() < 1.0,
                    "{body} {vertical} {offset}: {caret:?} {edge}"
                );
            }
        }
        let range = TextRange::new(CharOffset::new(start), CharOffset::new(end));
        let rects = page.rects_for_range(ChapterRange::new(0, range));
        assert_eq!(rects.len(), 1, "{body} {vertical}: {rects:?}");
        assert!(
            lead(rects[0]) <= from + 0.1 && trail(rects[0]) >= to - 0.1,
            "{body} {vertical}: {rects:?} {from} {to}"
        );
    }
}

/// 式の字形の、描く字と、指す本文の字。
fn formula_spans(math: &str) -> (Vec<(char, String)>, String) {
    let (pages, plain) = laid_out(&format!("<p>a<math>{math}</math>b</p>"), false, "");
    let text: String = plain.iter().collect();
    let spans = glyphs(&pages)
        .iter()
        .filter(|g| g.ch != 'a' && g.ch != 'b')
        .map(|g| {
            let at = g.char_offset as usize;
            let span = plain[at..at + usize::from(g.char_len)].iter().collect();
            (g.ch, span)
        })
        .collect();
    (spans, text)
}

/// 式の字形は、本文の形で足した字（`/` や括弧）を数に入れた位置を指し、足した字は前の字形が持つ。
#[test]
fn a_formula_glyph_points_at_the_character_it_came_from() {
    let span = |ch: char, s: &str| (ch, s.to_string());
    let cases: [(&str, Vec<(char, String)>); 6] = [
        (
            "<mi mathvariant=\"normal\">y</mi><mo>=</mo><mfrac><mn>1</mn><mn>2</mn></mfrac>",
            vec![
                span('y', "y"),
                span('=', "="),
                span('1', "1/"),
                span('2', "2"),
            ],
        ),
        (
            "<mroot><mn>8</mn><mn>3</mn></mroot><mn>5</mn>",
            vec![
                span('3', "3)"),
                span('√', "√("),
                span('8', "8)^("),
                span('5', "5"),
            ],
        ),
        (
            "<mfenced><mn>1</mn><mn>2</mn></mfenced>",
            vec![
                span('(', "("),
                span('1', "1"),
                span(',', ""),
                span('2', "2"),
                span(')', ")"),
            ],
        ),
        (
            "<ms lquote=\"'\" rquote=\"'\">q</ms><mn>7</mn>",
            vec![
                span('\'', "'"),
                span('q', "q"),
                span('\'', "'"),
                span('7', "7"),
            ],
        ),
        (
            "<mtable><mtr><mtd><mn>1</mn></mtd><mtd><mn>2</mn></mtd></mtr></mtable>",
            vec![span('1', "1,"), span('2', "2;]")],
        ),
        (
            "<maction selection=\"2\"><mn>1</mn><mn>2</mn></maction><mtext>x\n y</mtext>",
            vec![],
        ),
    ];
    for (math, expected) in cases {
        let (spans, text) = formula_spans(math);
        if expected.is_empty() {
            for (ch, span) in &spans {
                assert!(
                    span.is_empty() || span.starts_with(*ch),
                    "{math}: {ch:?} points at {span:?} of {text:?}"
                );
            }
        } else {
            assert_eq!(spans, expected, "{math}: {text:?}");
        }
    }
}
