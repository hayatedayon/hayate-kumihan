//! 本文に字を出さない段落（空きを作る空白だけの段落と、罫）の字が、本文の範囲にはみ出さないこと。

use crate::assist::accessibility_tree;
use crate::book::{chapter_plain_text, Book};
use crate::book::{BookParts, ChapterPart};
use crate::display::{DisplayItem, GlyphPlacement, Page};
use crate::location::{ChapterRange, CharOffset, TextRange};
use crate::test_chapters::Rng;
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

fn pages(body: &str, vertical: bool, css: &str) -> Vec<Page> {
    Engine::new()
        .session(book(body, vertical, css))
        .unwrap()
        .layout(&LayoutSettings::default())
        .unwrap()
        .pages
}

/// 本文の字（注記は除く）。
fn base_glyphs(pages: &[Page]) -> Vec<GlyphPlacement> {
    pages
        .iter()
        .flat_map(|p| &p.items)
        .filter_map(|i| match i {
            DisplayItem::Glyph(g) if !g.annotation() => Some(g.clone()),
            _ => None,
        })
        .collect()
}

/// 空白の段落の字の形を変える指定。組版の字の置き方がそれぞれ別の道を通る。
const BLANK_STYLES: [(&str, &str); 6] = [
    ("<p>{}</p>", ""),
    (
        "<p><span class=c>{}</span></p>",
        ".c { writing-mode: horizontal-tb; }",
    ),
    (
        "<p><span class=c>{}</span></p>",
        ".c { writing-mode: vertical-rl; }",
    ),
    ("<p><span class=warichu>{}</span></p>", ""),
    (
        "<p><span class=c>{}</span></p>",
        ".c::before { content: 'xy'; }",
    ),
    ("<p class=c>{}</p>", ".c { white-space: pre; }"),
];

#[test]
fn the_spaces_of_a_blank_paragraph_sit_at_the_next_text_and_cover_no_chars() {
    let spaces = "\u{3000}\u{a0}\u{3000}\u{a0}";
    for (shape, css) in BLANK_STYLES {
        for vertical in [false, true] {
            let blank = shape.replace("{}", spaces);
            let pages = pages(&format!("<p>AB</p>{blank}<p>CDEFGH</p>"), vertical, css);
            let glyphs = base_glyphs(&pages);
            let what = format!("{blank} {css} vertical={vertical}");
            for g in glyphs.iter().filter(|g| !"ABCDEFGH".contains(g.ch)) {
                assert_eq!((g.char_offset, g.char_len), (3, 0), "{what}: {:?}", g.ch);
            }
            // 次の段落の範囲の矩形は、次の段落の字の分だけ。
            let range = TextRange::new(CharOffset::new(3), CharOffset::new(9));
            let next: Vec<_> = glyphs
                .iter()
                .filter(|g| "CDEFGH".contains(g.ch))
                .map(|g| g.cell())
                .collect();
            let area = |rects: &[crate::display::Rect]| -> f32 {
                rects.iter().map(|r| r.width * r.height).sum()
            };
            let got = pages[0]
                .rects_for_range(ChapterRange::new(pages[0].range().chapter_index(), range));
            assert!(
                (area(&got) - area(&next)).abs() < 1.0,
                "{what}: {got:?} != {next:?}"
            );
            assert_eq!(pages.last().unwrap().char_end.get(), 9, "{what}");
        }
    }
}

#[test]
fn a_blank_paragraph_at_the_end_of_a_chapter_stays_inside_the_text() {
    let pages = pages("<p>AB</p><p>&#160;&#160;&#160;</p>", false, "");
    assert_eq!(pages.last().unwrap().char_end.get(), 2);
    for g in base_glyphs(&pages) {
        assert!(g.char_offset as usize + g.char_len as usize <= 2, "{g:?}");
    }
}

#[test]
fn a_page_ending_in_a_blank_paragraph_does_not_reach_into_the_next_page() {
    let blank = "\u{3000}".repeat(40);
    let body = "<p>あ</p>".repeat(3) + &format!("<p>{blank}</p>");
    let body = body.repeat(20);
    let pages = pages(&body, false, "");
    assert!(pages.len() > 2);
    for pair in pages.windows(2) {
        assert!(
            pair[0].char_end <= pair[1].char_start,
            "{:?}..{:?} then {:?}",
            pair[0].char_start,
            pair[0].char_end,
            pair[1].char_start
        );
    }
}

/// 読み上げの節の範囲が本文の中にあり、次の節の始まりを越えないこと。
fn assert_nodes_do_not_overlap(body: &str) {
    let book = book(body, false, "");
    let len = chapter_plain_text(&book.chapters[0]).chars().count();
    let tree = accessibility_tree(&book, 0).expect("chapter 0");
    let nodes: Vec<_> = tree
        .nodes()
        .filter(|n| n.children().next().is_none())
        .collect();
    for pair in nodes.windows(2) {
        assert!(
            pair[0].range().range().end() <= pair[1].range().range().start(),
            "{body}: {pair:?}"
        );
    }
    for node in &nodes {
        assert!(node.range().range().end().get() <= len, "{body}: {node:?}");
    }
}

#[test]
fn line_feeds_inside_a_paragraph_do_not_lengthen_its_accessibility_node() {
    assert_nodes_do_not_overlap("<p>a\n\r\t\n\nb</p><p>cd</p>");
    assert_nodes_do_not_overlap("<p><ruby>a\n\n<rt>x</rt></ruby></p><p>cd</p>");
    assert_nodes_do_not_overlap("<p>a\n\n\n\nb</p>");
}

#[test]
fn a_link_in_a_blank_paragraph_does_not_take_in_the_link_after_it() {
    let links = |body: &str| {
        crate::contents::book_links(&book(body, false, ""))
            .unwrap()
            .into_iter()
            .map(|l| (l.at.char_offset.get(), l.text))
            .collect::<Vec<_>>()
    };
    let blank = "<p><a href=\"#t\">\u{3000}</a></p>";
    let link = "<p><a href=\"#t\">先</a></p>";
    // 空白だけのリンクは一覧に残すが、字のあるリンクとはつなげない。
    assert_eq!(
        links(&format!("{blank}<p>あい</p>{link}")),
        [(0, "\u{3000}".to_string()), (3, "先".to_string())]
    );
    // 同じ段落のリンクは、空白だけの段落を挟むと、段落の区切りの分だけ離れる。
    let other = "<p><a href=\"#u\">\u{3000}</a></p>";
    assert_eq!(
        links(&format!("{link}{other}{link}")),
        [
            (0, "先".to_string()),
            (2, "\u{3000}".to_string()),
            (2, "先".to_string())
        ]
    );
    // 空白だけの段落を挟んでも、1 つの `<a>` が包むなら 1 つ。
    assert_eq!(
        links("<a href=\"#t\"><p>先</p><p>\u{3000}</p><p>あと</p></a>"),
        [(0, "先あと".to_string()), (2, "\u{3000}".to_string())]
    );
}

/// 字のある段落と、本文に字を出さない段落を混ぜた章。2 つ目は、後者を抜いたもの。
fn random_chapter(rng: &mut Rng) -> (String, String) {
    let (mut full, mut without) = (String::new(), String::new());
    for i in 0..3 + rng.below(12) {
        let id = if rng.below(4) == 0 {
            format!(" id=\"a{i}\"")
        } else {
            String::new()
        };
        if rng.below(5) < 2 {
            let spaces: String = (0..1 + rng.below(30))
                .map(|_| rng.pick(&["\u{3000}", "&#160;", " ", "\n"]))
                .collect();
            let blank = match rng.below(4) {
                0 => format!("<p{id}>\u{3000}{spaces}</p>"),
                1 => format!("<p{id}><span class=warichu>\u{a0}{spaces}</span></p>"),
                2 => format!("<p{id}><a href=\"#a0\">\u{3000}{spaces}</a></p>"),
                _ => "<hr/>".to_string(),
            };
            full.push_str(&blank);
            // 抜いたほうにも行き先の id は残す（空の要素は本文にも組版にも何も出さない）。
            if !id.is_empty() && !blank.starts_with("<hr") {
                without.push_str(&format!("<span{id}></span>"));
            }
            continue;
        }
        let words = ["漢字", "かな", "abc", " ", "。", "\n", "１２"];
        let text: String = (0..1 + rng.below(8)).map(|_| rng.pick(&words)).collect();
        let block = match rng.below(4) {
            0 => format!("<h2{id}>見出し{text}</h2>"),
            1 => format!("<p{id}>前<ruby>本気<rt>まじ</rt></ruby>{text}</p>"),
            2 => format!("<p{id}>前<a href=\"#a{}\">先{text}</a></p>", rng.below(8)),
            _ => format!("<p{id}>始{text}</p>"),
        };
        full.push_str(&block);
        without.push_str(&block);
    }
    (full, without)
}

/// 本文の範囲を返す機能の答えを、まとめて 1 つの文字列にする。
fn ranges_of(book: &Book) -> String {
    use crate::assist::ruby_readings;
    use crate::location::BookPosition;
    let plain = chapter_plain_text(&book.chapters[0]);
    let len = plain.chars().count();
    let mut out = format!("{plain:?}\n");
    let tree = accessibility_tree(book, 0).expect("chapter 0");
    let nodes: Vec<_> = tree.nodes().filter(|n| !n.text().is_empty()).collect();
    for pair in nodes.windows(2) {
        assert!(
            pair[0].range().range().end() <= pair[1].range().range().start(),
            "{pair:?}"
        );
    }
    for node in &nodes {
        assert!(node.range().range().end().get() <= len, "{node:?}");
        out += &format!(
            "{}..{} {}\n",
            node.range().range().start().get(),
            node.range().range().end().get(),
            node.text()
        );
    }
    for ruby in ruby_readings(book, 0).unwrap() {
        assert!(ruby.range.range().end().get() <= len, "{ruby:?}");
        out += &format!("{ruby:?}\n");
    }
    let hits = crate::search::search_book(book, "かな", &Default::default())
        .unwrap()
        .hits;
    out += &format!("{hits:?}\n");
    for segment in book
        .chapter(0)
        .unwrap()
        .speech_segments(&Default::default())
        .unwrap()
        .segments
    {
        assert!(segment.range.range().end().get() <= len, "{segment:?}");
        out += &format!("{segment:?}\n");
    }
    for link in crate::contents::book_links(book).unwrap() {
        // 空白だけのリンクは、抜いたほうに無い。
        if !link.text.trim().is_empty() {
            assert!(link.at.char_offset.get() < len, "{link:?}");
            out += &format!("{link:?}\n");
        }
    }
    for at in (0..len).step_by(5) {
        let found = book
            .dictionary_lookup(BookPosition::new(0, CharOffset::new(at)), 4)
            .unwrap();
        out += &format!("{found:?}\n");
    }
    out
}

/// 組んだ字と本文の対応。空白の段落の字（長さ 0）は除く。
fn glyph_ranges(book: Book) -> Vec<(u32, u16, char)> {
    let plain: Vec<char> = chapter_plain_text(&book.chapters[0]).chars().collect();
    let pages = Engine::new()
        .session(book)
        .unwrap()
        .layout(&LayoutSettings::default())
        .unwrap()
        .pages;
    for page in &pages {
        assert!(page.char_end.get() <= plain.len());
    }
    for pair in pages.windows(2) {
        assert!(pair[0].char_end <= pair[1].char_start);
    }
    let mut out = Vec::new();
    for g in base_glyphs(&pages) {
        let (at, len) = (g.char_offset as usize, g.char_len as usize);
        assert!(at + len <= plain.len(), "{g:?}");
        assert!(!plain[at..at + len].contains(&'\n'), "{g:?}");
        if len > 0 {
            out.push((g.char_offset, g.char_len, g.ch));
        }
    }
    out
}

#[test]
fn blank_paragraphs_and_rules_leave_every_text_range_as_it_is_without_them() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for i in 0..100 {
        let (full, without) = random_chapter(&mut rng);
        let vertical = i % 2 == 0;
        let full_book = book(&full, vertical, "");
        let without_book = book(&without, vertical, "");
        assert_eq!(ranges_of(&full_book), ranges_of(&without_book), "{full}");
        assert_eq!(
            glyph_ranges(full_book),
            glyph_ranges(without_book),
            "{full}"
        );
    }
}

/// 空白だけの行内が大量に並ぶ段落でも、段落の種類を行内ごとに決め直さないこと。
/// 決め直すと行内の数の 2 乗になる。時間でなく、判定に渡した行内の数で確かめる。
fn assert_blank_check_is_not_repeated(label: &str, work: impl Fn(Book)) {
    const N: usize = 2_000;
    let inlines = "<a href=\"#t\">\u{3000}</a><b>\u{3000}</b>".repeat(N / 2);
    let book = book(&format!("<p>{inlines}</p><p>x</p>"), false, "");
    crate::html::BLANK_CHECKED.with(|c| c.set(0));
    work(book);
    let checked = crate::html::BLANK_CHECKED.with(std::cell::Cell::get);
    assert!(
        (N..=N * 20).contains(&checked),
        "{label}: {checked} for {N} inlines"
    );
}

#[test]
fn a_long_blank_paragraph_is_checked_once_for_accessibility() {
    assert_blank_check_is_not_repeated("accessibility_tree", |book| {
        accessibility_tree(&book, 0);
    });
}

#[test]
fn a_long_blank_paragraph_is_checked_a_few_times_when_listed_and_laid_out() {
    assert_blank_check_is_not_repeated("book_links", |book| {
        crate::contents::book_links(&book).unwrap();
    });
    assert_blank_check_is_not_repeated("layout", |book| {
        Engine::new()
            .session(book)
            .unwrap()
            .layout_chapter(0, &LayoutSettings::default())
            .unwrap();
    });
}

fn link_list(body: &str) -> Vec<(usize, String)> {
    crate::contents::book_links(&book(body, false, ""))
        .unwrap()
        .into_iter()
        .map(|l| (l.at.char_offset.get(), l.text))
        .collect()
}

#[test]
fn links_to_one_place_are_joined_only_when_their_chars_are_next_to_each_other() {
    let a = "<a href=\"#t\">あ</a>";
    let b = "<a href=\"#t\">い</a>";
    let two =
        |first: usize, second: usize| vec![(first, "あ".to_string()), (second, "い".to_string())];
    let one = |at: usize| vec![(at, "あい".to_string())];
    assert_eq!(link_list(&format!("<p>{a}{b}</p>")), one(0));
    // 字の無い印と画像は挟まってもよい。
    let between = "<span id=\"x\"></span><img src=\"i.png\"/>";
    assert_eq!(link_list(&format!("<p>{a}{between}{b}</p>")), one(0));
    // 画面で空きになる改行は、本文でも空白の字なので分ける。和字どうしの改行は空きにならない。
    assert_eq!(link_list(&format!("<p>{a}{between}\n{b}</p>")), two(0, 2));
    assert_eq!(link_list(&format!("<p>{a}\n{b}</p>")), one(0));
    // 字や段落の区切りが挟まれば分ける。
    assert_eq!(link_list(&format!("<p>{a} {b}</p>")), two(0, 2));
    assert_eq!(link_list(&format!("<p>{a}と{b}</p>")), two(0, 2));
    assert_eq!(link_list(&format!("<p>{a}</p><p>{b}</p>")), two(0, 2));
    assert_eq!(
        link_list(&format!("<p>{a}</p><p>間</p><p>{b}</p>")),
        two(0, 4)
    );
    // 1 つの `<a>` は、段落や改行をまたいでも 1 つ。
    assert_eq!(link_list("<a href=\"#t\"><p>あ</p><p>い</p></a>"), one(0));
    assert_eq!(link_list("<p><a href=\"#t\">あ<br/>い</a></p>"), one(0));
}
