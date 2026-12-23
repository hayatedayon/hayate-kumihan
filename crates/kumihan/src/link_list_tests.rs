//! リンクと注の一覧の、仕事の量と結果のテスト。

use crate::book::{Book, Chapter};
use crate::contents::{book_links, external_links, LINK_WORK};
use crate::location::CharOffset;
use crate::notes::{footnotes, note_references};

/// 章の本文の並びから本を作る。章の href は `c0.xhtml` から順。
fn book(bodies: Vec<String>) -> Book {
    Book {
        chapters: bodies
            .into_iter()
            .enumerate()
            .map(|(i, body)| Chapter {
                href: format!("c{i}.xhtml"),
                xhtml: format!(
                    "<html xmlns:epub=\"http://www.idpf.org/2007/ops\"><body>{body}</body></html>"
                ),
                linear: true,
                spine_index: i,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    }
}

/// `run` の仕事の回数。
fn work(book: &Book, run: fn(&Book)) -> usize {
    LINK_WORK.with(|w| w.set(0));
    run(book);
    LINK_WORK.with(|w| w.get())
}

fn links_into_the_next_chapter(n: usize) -> Book {
    book(vec![
        (0..n)
            .map(|i| format!("<p><a href=\"c1.xhtml#t{i}\">x</a></p>"))
            .collect(),
        (0..n).map(|i| format!("<p id=\"t{i}\">本</p>")).collect(),
    ])
}

fn links_within_a_chapter(n: usize) -> Book {
    book(vec![(0..n)
        .map(|i| format!("<p><a href=\"c0.xhtml#t{i}\">x</a></p><p id=\"t{i}\">本</p>"))
        .collect()])
}

fn one_link_per_chapter(n: usize) -> Book {
    book((0..n)
        .map(|i| {
            let to = n - 1 - i;
            format!("<p><a epub:type=\"noteref\" href=\"c{to}.xhtml#t\">1</a></p><p id=\"t\">注</p>")
        })
        .collect())
}

fn untyped_targets(n: usize) -> Book {
    book(vec![(0..n)
        .map(|i| {
            format!(
                "<p><a epub:type=\"noteref\" href=\"c0.xhtml#n{i}\">1</a></p><p id=\"n{i}\">注</p>"
            )
        })
        .collect()])
}

fn plain_links_to_typed_notes(n: usize) -> Book {
    book(vec![(0..n)
        .map(|i| {
            format!("<p><a href=\"c0.xhtml#n{i}\">注へ</a></p><aside epub:type=\"footnote\" id=\"n{i}\">注</aside>")
        })
        .collect()])
}

#[test]
fn the_work_for_the_lists_grows_with_the_number_of_links_not_its_square() {
    type Case = (&'static str, fn(usize) -> Book, fn(&Book));
    let links: fn(&Book) = |b| drop(book_links(b));
    let refs: fn(&Book) = |b| drop(note_references(b));
    let notes: fn(&Book) = |b| drop(footnotes(b));
    let cases: [Case; 8] = [
        (
            "links to another chapter",
            links_into_the_next_chapter,
            links,
        ),
        ("links within a chapter", links_within_a_chapter, links),
        ("links across many chapters", one_link_per_chapter, links),
        (
            "references across many chapters",
            one_link_per_chapter,
            refs,
        ),
        ("untyped note targets", untyped_targets, notes),
        ("references to untyped targets", untyped_targets, refs),
        ("plain links to notes", plain_links_to_typed_notes, refs),
        ("external links", links_into_the_next_chapter, |b| {
            drop(external_links(b))
        }),
    ];
    let mut grown = Vec::new();
    for (name, make, run) in cases {
        let small = work(&make(500), run);
        let large = work(&make(2000), run);
        // 4 倍の数なら、仕事も 4 倍ほど。2 乗なら 16 倍になる。
        if large > small * 6 {
            grown.push(format!("{name}: {small} -> {large}"));
        }
    }
    assert!(grown.is_empty(), "{grown:#?}");
}

fn offsets(book: &Book) -> Vec<(Option<usize>, Option<usize>)> {
    book_links(book)
        .iter()
        .map(|l| (l.target_chapter, l.target_offset.map(CharOffset::get)))
        .collect()
}

#[test]
fn a_link_finds_the_first_of_a_repeated_id_and_the_first_chapter_of_a_repeated_path() {
    let mut book = book(vec![
        "<p><a href=\"c1.xhtml#a\">1</a><a href=\"c1.xhtml#A\">2</a>\
         <a href=\"c1.xhtml#none\">3</a><a href=\"c1.xhtml\">4</a>\
         <a href=\"c9.xhtml#a\">5</a><a href=\"#me\">6</a><a href=\"c1.xhtml#%E3%81%82\">7</a></p>\
         <p id=\"me\">自分</p>"
            .to_string(),
        "<p>ああ</p><p id=\"a\">い</p><p id=\"a\">う</p><p id=\"あ\">え</p>".to_string(),
        "<p id=\"a\">別の章</p>".to_string(),
    ]);
    book.chapters[2].href = "c1.xhtml".to_string();
    assert_eq!(
        offsets(&book),
        vec![
            (Some(1), Some(3)),
            (Some(1), None),
            (Some(1), None),
            (Some(1), None),
            (None, None),
            (Some(0), Some(8)),
            (Some(1), Some(7)),
        ]
    );
}

#[test]
fn the_link_list_stops_at_its_limit_with_the_targets_filled() {
    let mut first: String = (0..100_000)
        .map(|i| {
            if i % 1000 == 999 {
                "<a href=\"c1.xhtml#t\">x</a>".to_string()
            } else {
                format!("<a href=\"https://example.com/{i}\">x</a>")
            }
        })
        .collect();
    // 上限の後でも、直前と同じ行き先のリンクは最後の項目の続きになる。
    first.push_str("<a href=\"c1.xhtml#t\">続き</a><a href=\"c1.xhtml\">上限の後</a>");
    let book = book(vec![
        format!("<p>{first}</p>"),
        "<p>あ</p><p id=\"t\">い</p>".to_string(),
    ]);
    let links = book_links(&book);
    assert_eq!(links.len(), 100_000);
    let last = links.last().unwrap();
    assert_eq!(last.text, "x続き");
    assert_eq!(last.target_offset, Some(CharOffset::new(2)));
    // 外部のリンクの一覧も、内部を含めて数えた上限で止まる。
    assert_eq!(external_links(&book).len(), 99_900);
}

#[test]
fn the_outer_of_overlapping_notes_is_the_note_of_a_reference() {
    // 型の無い行き先のブロックの注が、その中の型のある注を包む。
    let book = book(vec![
        "<p><a epub:type=\"noteref\" href=\"c0.xhtml#x\">1</a>\
         <a epub:type=\"noteref\" href=\"c0.xhtml#y\">2</a></p>\
         <p>前<span id=\"x\">中</span><span epub:type=\"footnote\" id=\"y\">内</span></p>"
            .to_string(),
    ]);
    assert_eq!(footnotes(&book).len(), 2);
    let refs = note_references(&book);
    assert_eq!(refs[1].note.as_ref().unwrap().text, "前中内");
}

#[test]
fn a_note_found_for_one_reference_is_not_added_again_for_the_next() {
    // 2 つ目の参照は、1 つ目のために足した注の中を指す。
    let book = book(vec![
        "<p><a epub:type=\"noteref\" href=\"c0.xhtml#a\">1</a>\
         <a epub:type=\"noteref\" href=\"c0.xhtml#b\">2</a></p>\
         <p id=\"a\">注の前<span id=\"b\">注の後</span></p>"
            .to_string(),
    ]);
    assert_eq!(footnotes(&book).len(), 1);
    let refs = note_references(&book);
    assert_eq!(refs.len(), 2);
    assert_eq!(refs[0].note, refs[1].note);
}

#[test]
fn an_anchor_at_the_end_of_a_block_belongs_to_that_block() {
    let book = book(vec![
        "<p><a epub:type=\"noteref\" href=\"c0.xhtml#e\">1</a></p>\
         <p>前の段落<span id=\"e\"></span></p><p>次の段落</p>"
            .to_string(),
    ]);
    let refs = note_references(&book);
    assert_eq!(refs[0].note.as_ref().unwrap().text, "前の段落");
}

/// 本文の字の位置 `start` から始まるブロックを、型の無い行き先にした本。
/// 前を 4 バイトの字で埋め、行き先には 1・3・4 バイトの字と前後の空白を混ぜる。
fn target_at(start: usize) -> Book {
    let filler = "𠮷".repeat(start - 2);
    book(vec![format!(
        "<p><a epub:type=\"noteref\" href=\"c0.xhtml#n\">1</a>{filler}</p>\
         <p id=\"n\">　注a😀の本文𠮷　</p><p>後</p>"
    )])
}

#[test]
fn the_text_of_an_untyped_note_is_cut_at_the_right_chars() {
    for start in [2, 255, 256, 257, 258, 511, 512, 513, 1024] {
        let notes = footnotes(&target_at(start));
        assert_eq!(notes.len(), 1, "{start}");
        assert_eq!(notes[0].text, "注a😀の本文𠮷", "{start}");
        // 前の全角の空白の分だけ、注はブロックの始まりより後ろから始まる。
        assert_eq!(notes[0].char_start.get(), start + 1, "{start}");
        assert_eq!(notes[0].char_end.get(), start + 8, "{start}");
    }
}

#[test]
fn every_untyped_note_of_a_long_chapter_is_the_slice_of_its_plain_text() {
    let words = ["あ", "a", "𠮷", "😀", "　", " 字 "];
    let body: String = (0..400)
        .map(|i| {
            let text: String = (0..i * 7 % 23 + 1).map(|j| words[(i + j * 5) % 6]).collect();
            format!(
                "<p><a epub:type=\"noteref\" href=\"c0.xhtml#n{i}\">1</a></p><p id=\"n{i}\">本{text}</p>"
            )
        })
        .collect();
    let book = book(vec![body]);
    let plain: Vec<char> = crate::html::chapter_plain_text(&book.chapters[0])
        .chars()
        .collect();
    let notes = footnotes(&book);
    assert_eq!(notes.len(), 400);
    for note in notes {
        let slice: String = plain[note.char_start.get()..note.char_end.get()]
            .iter()
            .collect();
        assert_eq!(note.text, slice);
    }
}

#[test]
fn a_second_linked_inline_at_the_same_place_is_not_a_second_reference() {
    // 字の無いルビは、次の行内と同じ場所になる。
    let book = book(vec![
        "<p><a href=\"c0.xhtml#n\"><ruby><rt>a</rt></ruby></a><a href=\"c0.xhtml#n\">次の字</a></p>\
         <aside epub:type=\"footnote\" id=\"n\">注</aside>"
            .to_string(),
    ]);
    let refs = note_references(&book);
    assert_eq!(refs.len(), 1, "{refs:?}");
    assert_eq!(refs[0].label, "");
}
