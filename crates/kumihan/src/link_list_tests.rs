//! リンクと注の一覧の、仕事の量と結果のテスト。

use crate::book::Book;
use crate::book::{BookParts, ChapterPart};
use crate::contents::LINK_WORK;
use crate::location::CharOffset;

/// 章の本文の並びから本を作る。章の href は `c0.xhtml` から順。
fn book(bodies: Vec<String>) -> Book {
    BookParts {
        chapters: bodies
            .into_iter()
            .enumerate()
            .map(|(i, body)| ChapterPart {
                href: format!("c{i}.xhtml"),
                xhtml: format!(
                    "<html xmlns:epub=\"http://www.idpf.org/2007/ops\"><body>{body}</body></html>"
                )
                .into(),
                linear: true,
                spine_index: i,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    }
    .into_book()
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
    let links: fn(&Book) = |b| drop(b.links().unwrap());
    let refs: fn(&Book) = |b| drop(b.note_references().unwrap().references);
    let notes: fn(&Book) = |b| drop(b.footnotes().unwrap().notes);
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
            drop(b.external_links().unwrap())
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
    book.links()
        .unwrap()
        .iter()
        .map(|l| {
            (
                l.target.map(|t| t.chapter_index),
                l.target.map(|t| t.char_offset).map(CharOffset::get),
            )
        })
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
            (Some(1), Some(0)),
            (Some(1), Some(0)),
            (Some(1), Some(0)),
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
    let links = book.links().unwrap();
    assert_eq!(links.len(), 100_000);
    let last = links.last().unwrap();
    assert_eq!(last.text, "x続き");
    assert_eq!(last.target.map(|t| t.char_offset), Some(CharOffset::new(2)));
    // 外部のリンクの一覧も、内部を含めて数えた上限で止まる。
    assert_eq!(book.external_links().unwrap().len(), 99_900);
}

#[test]
fn overlapping_notes_are_told_apart_by_the_id_the_reference_names() {
    // 型の無い行き先のブロックの注が、その中の型のある注を包む。
    let book = book(vec![
        "<p><a epub:type=\"noteref\" href=\"c0.xhtml#x\">1</a>\
         <a epub:type=\"noteref\" href=\"c0.xhtml#y\">2</a></p>\
         <p>前<span id=\"x\">中</span><span epub:type=\"footnote\" id=\"y\">内</span></p>"
            .to_string(),
    ]);
    assert_eq!(book.footnotes().unwrap().notes.len(), 2);
    let refs = book.note_references().unwrap().references;
    assert_eq!(refs[0].note.as_ref().unwrap().text, "前中内");
    assert_eq!(refs[1].note.as_ref().unwrap().text, "内");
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
    assert_eq!(book.footnotes().unwrap().notes.len(), 1);
    let refs = book.note_references().unwrap().references;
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
    let refs = book.note_references().unwrap().references;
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
        let notes = target_at(start).footnotes().unwrap().notes;
        assert_eq!(notes.len(), 1, "{start}");
        assert_eq!(notes[0].text, "注a😀の本文𠮷", "{start}");
        // 前の全角の空白の分だけ、注はブロックの始まりより後ろから始まる。
        assert_eq!(notes[0].range.range().start().get(), start + 1, "{start}");
        assert_eq!(notes[0].range.range().end().get(), start + 8, "{start}");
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
    let notes = book.footnotes().unwrap().notes;
    assert_eq!(notes.len(), 400);
    for note in notes {
        let slice: String = plain[note.range.range().start().get()..note.range.range().end().get()]
            .iter()
            .collect();
        assert_eq!(note.text, slice);
    }
}

/// `#n` を指す `links` だけの段落と、その注を持つ本の参照のラベル。
fn labels_of(links: &str) -> Vec<String> {
    let book = book(vec![format!(
        "<p>{links}</p><aside epub:type=\"footnote\" id=\"n\">注</aside>"
    )]);
    book.note_references()
        .unwrap()
        .references
        .into_iter()
        .map(|r| r.label)
        .collect()
}

// 字の無いルビは、次の行内と同じ場所になる。
const NO_CHARS: &str = "<a href=\"c0.xhtml#n\"><ruby><rt>a</rt></ruby></a>";

#[test]
fn a_second_linked_inline_at_the_same_place_is_not_a_second_reference() {
    assert_eq!(labels_of(&format!("{NO_CHARS}{NO_CHARS}次の字")), [""]);
}

#[test]
fn a_link_without_chars_does_not_hide_the_link_after_it() {
    let links = format!("{NO_CHARS}<a href=\"c0.xhtml#n\">次の字</a>");
    assert_eq!(labels_of(&links), ["", "次の字"]);
}

#[test]
fn a_typed_reference_without_chars_in_a_paragraph_with_text_is_listed_once() {
    let typed = "<a role=\"doc-noteref\" href=\"c0.xhtml#n\"><ruby><rt>a</rt></ruby></a>";
    assert_eq!(labels_of(&format!("本文{typed}の続き")), [""]);
}

const NOTEREF: &str = "<a epub:type=\"noteref\" href=\"c0.xhtml#n\">1</a>";

/// 型のある参照 2 つと型の無いリンク 1 つが `#n` を指し、その後ろに `target` を置いた本。
fn pointing_at(target: &str) -> Book {
    book(vec![format!(
        "<p>あ{NOTEREF}い{NOTEREF}う<a href=\"c0.xhtml#n\">長いリンクの文字列です</a></p>{target}<p>後の段落</p>"
    )])
}

/// 注は `text` の 1 つだけで、3 つの関数がどれも同じ注を答える。
fn assert_one_note(target: &str, text: &str) {
    let book = pointing_at(target);
    let notes = book.footnotes().unwrap().notes;
    assert_eq!(notes.len(), 1, "{target}: {notes:?}");
    assert_eq!(notes[0].text, text, "{target}");
    let refs = book.note_references().unwrap().references;
    assert_eq!(refs.len(), 3, "{target}: {refs:?}");
    for reference in &refs {
        assert_eq!(reference.note.as_ref(), Some(&notes[0]), "{target}");
    }
    let popup = book.footnote_for_href("c0.xhtml#n").unwrap();
    assert_eq!(popup.as_ref(), Some(&notes[0]), "{target}");
}

#[test]
fn a_note_that_begins_or_ends_with_blank_chars_is_one_note_that_every_reference_finds() {
    for (target, text) in [
        ("<p id=\"n\">　注の本文</p>", "注の本文"),
        ("<p id=\"n\">　　注　</p>", "注"),
        ("<p id=\"n\">&#160;注の本文</p>", "注の本文"),
        ("<p id=\"n\"><br/>注の本文</p>", "注の本文"),
        ("<p>注の本文　<span id=\"n\"></span>　</p>", "注の本文"),
        ("<p>　<span id=\"n\"></span>　注の本文</p>", "注の本文"),
    ] {
        assert_one_note(target, text);
    }
}

#[test]
fn a_typed_note_that_begins_with_blank_chars_does_not_get_an_untyped_twin() {
    for target in [
        "<aside epub:type=\"footnote\" id=\"n\">　注の本文</aside>",
        "<aside epub:type=\"footnote\" id=\"n\"><p>　注の本文</p></aside>",
        "<p id=\"n\">　<span epub:type=\"footnote\">注の本文</span></p>",
        "<p id=\"n\"><span epub:type=\"footnote\">注の本文</span>　</p>",
    ] {
        assert_one_note(target, "注の本文");
    }
}

#[test]
fn a_note_without_visible_text_is_not_listed() {
    for target in [
        "<p id=\"n\"><br/><br/></p>",
        "<aside epub:type=\"footnote\" id=\"n\">&#160;</aside>",
        "<aside epub:type=\"footnote\" id=\"n\"><p>　</p></aside>",
        "<aside epub:type=\"footnote\" id=\"n\"><p><br/></p></aside>",
        "<p><span epub:type=\"footnote\" id=\"n\">　　</span></p>",
    ] {
        let book = pointing_at(target);
        assert_eq!(book.footnotes().unwrap().notes, [], "{target}");
        assert_eq!(
            book.footnote_for_href("c0.xhtml#n").unwrap(),
            None,
            "{target}"
        );
        for reference in book.note_references().unwrap().references {
            assert_eq!(reference.note, None, "{target}");
        }
    }
}

#[test]
fn nested_notes_that_begin_with_blank_chars_are_found_by_their_own_references() {
    let book = book(vec![
        "<p>あ<a epub:type=\"noteref\" href=\"c0.xhtml#o\">1</a>い\
         <a epub:type=\"noteref\" href=\"c0.xhtml#i\">2</a></p>\
         <aside epub:type=\"footnote\" id=\"o\">　外<aside epub:type=\"endnote\" id=\"i\">　内</aside>後</aside>"
            .to_string(),
    ]);
    let texts: Vec<String> = book
        .footnotes()
        .unwrap()
        .notes
        .into_iter()
        .map(|n| n.text)
        .collect();
    assert_eq!(texts, ["外", "内", "後"]);
    let found: Vec<Option<String>> = book
        .note_references()
        .unwrap()
        .references
        .into_iter()
        .map(|r| r.note.map(|n| n.text))
        .collect();
    assert_eq!(found, [Some("外".to_string()), Some("内".to_string())]);
}

#[test]
fn a_block_named_by_two_ids_keeps_the_id_of_the_first_reference() {
    for (first, second) in [("a", "b"), ("b", "a")] {
        let book = book(vec![format!(
            "<p>あ<a epub:type=\"noteref\" href=\"c0.xhtml#{first}\">1</a>\
             い<a epub:type=\"noteref\" href=\"c0.xhtml#{second}\">2</a></p>\
             <p id=\"a\">　前<span id=\"b\">後</span></p>"
        )]);
        let notes = book.footnotes().unwrap().notes;
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert_eq!(notes[0].id.as_deref(), Some(first));
        for reference in book.note_references().unwrap().references {
            assert_eq!(reference.note.as_ref(), Some(&notes[0]));
        }
    }
}

#[test]
fn many_references_to_one_blank_led_block_do_not_read_the_block_each_time() {
    let long = "字".repeat(20_000);
    let make = |references: usize| {
        let links: String = (0..references).map(|_| format!("あ{NOTEREF}")).collect();
        book(vec![format!("<p>{links}</p><p id=\"n\">　{long}</p>")])
    };
    let refs: fn(&Book) = |b| drop(b.note_references().unwrap().references);
    let one = work(&make(1), refs);
    let many = work(&make(500), refs);
    // 参照を足した分は、1 つにつき数回。ブロックの長さは掛からない。
    assert!(many < one + 500 * 20, "{one} -> {many}");
}

#[test]
fn an_anchor_on_blank_chars_inside_a_block_finds_the_note_after_them() {
    assert_one_note(
        "<p>前の文<span id=\"n\">　</span><span epub:type=\"footnote\">注の本文</span></p>",
        "注の本文",
    );
}

#[test]
fn an_anchor_after_the_trailing_blank_chars_of_the_last_block_finds_the_note() {
    let book = book(vec![format!(
        "<p>あ{NOTEREF}</p><p>注の本文　　<span id=\"n\"></span></p>"
    )]);
    let notes = book.footnotes().unwrap().notes;
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(
        book.note_references().unwrap().references[0].note.as_ref(),
        Some(&notes[0])
    );
    let popup = book.footnote_for_href("c0.xhtml#n").unwrap();
    assert_eq!(popup.as_ref(), Some(&notes[0]));
}

/// 注の要素が 1 つなら注も 1 つで、3 つの関数がどれも同じ注を答える。
/// 本文は空白を除いて比べる。
fn assert_one_element_note(target: &str, text: &str) {
    let book = pointing_at(target);
    let notes = book.footnotes().unwrap().notes;
    assert_eq!(notes.len(), 1, "{target}: {notes:?}");
    let compact: String = notes[0]
        .text
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    assert_eq!(compact, text, "{target}");
    let refs = book.note_references().unwrap().references;
    assert_eq!(refs.len(), 3, "{target}: {refs:?}");
    for reference in &refs {
        assert_eq!(reference.note.as_ref(), Some(&notes[0]), "{target}");
    }
    let popup = book.footnote_for_href("c0.xhtml#n").unwrap();
    assert_eq!(popup.as_ref(), Some(&notes[0]), "{target}");
}

#[test]
fn one_note_element_makes_one_note_whatever_it_holds() {
    for (inner, text) in [
        ("<p>一</p><p><br/>二</p>", "一二"),
        (
            "<p>　一</p><p>　二</p><p><br/>三</p><p>&#160;四</p>",
            "一二三四",
        ),
        ("一<br/>二", "一二"),
        ("一<br/><br/><br/>二", "一二"),
        ("<p>一</p><p><br/></p><p>二</p>", "一二"),
        ("<p><br/></p><p>一</p>", "一"),
        ("<p>一</p><p></p><p>　</p><p>二</p>", "一二"),
        ("<p>一</p><hr/><p><br/>二</p>", "一二"),
        (
            "<p>一</p><table><tr><td><br/>二</td><td>三</td></tr></table><p>四</p>",
            "一二三四",
        ),
        ("<ul><li>一</li><li><br/>二</li></ul>", "一二"),
        (
            "<p>一</p><p><img src=\"a.png\" alt=\"\"/></p><p><br/>二</p>",
            "一二",
        ),
        ("<p>一</p><p><br/><ruby>二<rt>に</rt></ruby></p>", "一二"),
    ] {
        for kind in ["footnote", "endnote", "rearnote"] {
            assert_one_element_note(
                &format!("<aside epub:type=\"{kind}\" id=\"n\">{inner}</aside>"),
                text,
            );
        }
    }
}

#[test]
fn adjacent_note_elements_stay_separate_notes() {
    for (body, texts) in [
        (
            "<p><span epub:type=\"footnote\">一</span><span epub:type=\"footnote\">二</span></p>",
            ["一", "二"],
        ),
        (
            "<aside epub:type=\"footnote\">一</aside><aside epub:type=\"footnote\"><br/>二</aside>",
            ["一", "二"],
        ),
        (
            "<section epub:type=\"rearnotes\"><ol>\
             <li epub:type=\"rearnote\" id=\"a\"><p>一</p></li>\
             <li epub:type=\"rearnote\" id=\"b\"><p>二</p></li></ol></section>",
            ["一", "二"],
        ),
        (
            "<div epub:type=\"endnotes\"><div epub:type=\"endnote\">一</div>\
             <div epub:type=\"endnote\">二</div></div>",
            ["一", "二"],
        ),
    ] {
        let found: Vec<String> = book(vec![body.to_string()])
            .footnotes()
            .unwrap()
            .notes
            .into_iter()
            .map(|n| n.text)
            .collect();
        assert_eq!(found, texts, "{body}");
    }
}

#[test]
fn notes_with_many_paragraphs_are_listed_in_linear_work() {
    let make = |paragraphs: usize| {
        let body = "<p><br/>字</p>".repeat(paragraphs);
        book(vec![format!(
            "<p>あ{NOTEREF}</p><aside epub:type=\"footnote\" id=\"n\">{body}</aside>"
        )])
    };
    let list: fn(&Book) = |b| drop(b.note_references().unwrap().references);
    let small = work(&make(200), list);
    let large = work(&make(2000), list);
    assert!(large < small * 20, "{small} -> {large}");
}

#[test]
fn adjacent_note_elements_with_no_id_or_the_same_id_are_separate_notes() {
    for id in ["", " id=\"n\""] {
        for between in ["", " ", "　", "<br/>"] {
            for tag in ["span", "aside"] {
                let body = format!(
                    "<p><{tag} epub:type=\"footnote\"{id}>一</{tag}>{between}\
                     <{tag} epub:type=\"footnote\"{id}>二</{tag}></p>"
                );
                let found: Vec<String> = book(vec![body.clone()])
                    .footnotes()
                    .unwrap()
                    .notes
                    .into_iter()
                    .map(|n| n.text)
                    .collect();
                assert_eq!(found, ["一", "二"], "{body}");
            }
        }
    }
}

#[test]
fn notes_nested_in_a_note_of_the_same_kind_and_id_stay_one_note() {
    for (inner, text) in [
        ("外<span epub:type=\"footnote\">内</span>後", "外内後"),
        (
            "<span epub:type=\"footnote\">一</span><span epub:type=\"footnote\">二</span>",
            "一二",
        ),
    ] {
        let body = format!("<aside epub:type=\"footnote\">{inner}</aside>");
        let found: Vec<String> = book(vec![body.clone()])
            .footnotes()
            .unwrap()
            .notes
            .into_iter()
            .map(|n| n.text)
            .collect();
        assert_eq!(found, [text], "{body}");
    }
}

/// `body` の後ろに `ids` を指す参照を置き、参照と `footnote_for_href` が答える注の本文を返す。
fn answers(body: &str, ids: &[&str]) -> Vec<Option<String>> {
    let links: String = ids
        .iter()
        .map(|id| format!("あ<a epub:type=\"noteref\" href=\"c0.xhtml#{id}\">1</a>"))
        .collect();
    let book = book(vec![format!("{body}<p>{links}</p>")]);
    let found: Vec<Option<String>> = book
        .note_references()
        .unwrap()
        .references
        .into_iter()
        .map(|r| r.note.map(|n| n.text))
        .collect();
    for (id, text) in ids.iter().zip(&found) {
        let popup = book
            .footnote_for_href(&format!("c0.xhtml#{id}"))
            .unwrap()
            .map(|n| n.text);
        assert_eq!(&popup, text, "{body} #{id}");
    }
    found
}

fn texts(expected: &[&str]) -> Vec<Option<String>> {
    expected.iter().map(|t| Some(t.to_string())).collect()
}

#[test]
fn a_reference_to_the_second_of_two_touching_notes_gets_the_second() {
    for between in ["", "<br/>"] {
        let body = format!(
            "<p><span epub:type=\"footnote\" id=\"a\">甲</span>{between}\
             <span epub:type=\"footnote\" id=\"b\">乙</span></p>"
        );
        assert_eq!(answers(&body, &["a", "b"]), texts(&["甲", "乙"]), "{body}");
    }
}

#[test]
fn an_anchor_between_two_touching_notes_belongs_to_the_one_that_starts_there() {
    let body = "<p><span epub:type=\"footnote\">甲</span><span id=\"x\"></span>\
                <span epub:type=\"footnote\">乙</span></p>";
    assert_eq!(answers(body, &["x"]), texts(&["乙"]));
}

#[test]
fn a_reference_to_a_note_id_gets_that_note_even_when_a_nested_note_comes_first() {
    let body = "<aside epub:type=\"footnote\" id=\"o\">\
                <aside epub:type=\"endnote\" id=\"i\">内</aside>後</aside>";
    assert_eq!(answers(body, &["o", "i"]), texts(&["後", "内"]));
}

#[test]
fn a_blank_line_paragraph_takes_no_chars_from_the_note_after_it() {
    for blank in [
        "<p>&#160;</p>",
        "<p>　　　</p>",
        "<hr/>",
        "<p>　</p><hr/><p>&#160;</p>",
    ] {
        for note in [
            "<p id=\"n\">注の文です</p>",
            "<aside epub:type=\"footnote\" id=\"n\">注の文です</aside>",
        ] {
            assert_one_note(&format!("{blank}{note}"), "注の文です");
        }
    }
}

#[test]
fn a_blank_line_paragraph_in_a_typed_note_keeps_the_whole_note() {
    for inner in [
        "<p>　</p><p>一</p><p>二</p>",
        "<p>一</p><p>　</p><p>二</p>",
        "<p>一</p><p>二</p><p>　　　　</p>",
        "<p>一</p><hr/><p>二</p><hr/>",
    ] {
        assert_one_element_note(
            &format!("<aside epub:type=\"footnote\" id=\"n\">{inner}</aside>"),
            "一二",
        );
    }
}

#[test]
fn a_reference_to_a_blank_line_paragraph_gets_the_next_paragraph() {
    for target in [
        "<p id=\"n\">&#160;</p>",
        "<p id=\"n\">　　</p>",
        "<hr id=\"n\"/>",
    ] {
        assert_one_note(&format!("{target}<p>次の段落</p>"), "次の段落");
    }
}

#[test]
fn a_blank_line_paragraph_before_a_short_last_paragraph_does_not_repeat_the_note() {
    let book = book(vec![format!(
        "<p>あ{NOTEREF}い{NOTEREF}う{NOTEREF}</p><p>　　　</p><p>注　<span id=\"n\"></span></p>"
    )]);
    let notes = book.footnotes().unwrap().notes;
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(notes[0].text, "注");
    for reference in book.note_references().unwrap().references {
        assert_eq!(reference.note.as_ref(), Some(&notes[0]));
    }
}

#[test]
fn links_to_chapters_without_notes_do_not_build_tables_for_them() {
    let make = |chars: usize| {
        book(vec![
            format!(
                "<p><a href=\"c2.xhtml#t\">目次の長いリンク</a>あ{NOTEREF}</p><p id=\"n\">注</p>"
            ),
            "<p>あ</p>".to_string(),
            format!("<p>あ</p><p id=\"t\">{}</p>", "a ".repeat(chars)),
        ])
    };
    let list: fn(&Book) = |b| drop(b.note_references().unwrap().references);
    assert_eq!(work(&make(10), list), work(&make(10_000), list));
}

#[test]
fn a_note_that_holds_only_something_to_see_is_listed_with_no_text() {
    for seen in [
        "<img src=\"a.png\" alt=\"\"/>",
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"9\" height=\"9\"><rect width=\"9\" height=\"9\"/></svg>",
    ] {
        for target in [
            format!("<p id=\"n\">{seen}</p>"),
            format!("<p id=\"n\">　{seen}　</p>"),
            format!("<aside epub:type=\"footnote\" id=\"n\">{seen}</aside>"),
            format!("<aside epub:type=\"footnote\" id=\"n\"><p>{seen}</p></aside>"),
        ] {
            assert_one_note(&target, "");
        }
    }
}

#[test]
fn a_reference_to_a_note_with_nothing_to_see_does_not_get_the_note_beside_it() {
    let book = pointing_at(
        "<p><span epub:type=\"footnote\">甲</span>\
         <span epub:type=\"footnote\" id=\"n\">　</span></p>",
    );
    assert_eq!(book.footnotes().unwrap().notes.len(), 1);
    assert_eq!(book.footnote_for_href("c0.xhtml#n").unwrap(), None);
    for reference in book.note_references().unwrap().references {
        assert_eq!(reference.note, None);
    }
}

#[test]
fn a_note_of_only_a_picture_does_not_answer_for_other_targets_in_a_paragraph_with_text() {
    for (target, text) in [
        (
            "<p>x<span epub:type=\"footnote\" id=\"e\"><img src=\"a.png\" alt=\"\"/></span>\
             <span id=\"n\">　</span>字</p>",
            "x　字",
        ),
        (
            "<p id=\"n\"><br/><span epub:type=\"footnote\"><img src=\"a.png\" alt=\"\"/>\
             <span id=\"c\"></span> </span>x字</p>",
            "x字",
        ),
    ] {
        let book = pointing_at(target);
        let popup = book
            .footnote_for_href("c0.xhtml#n")
            .unwrap()
            .map(|n| n.text);
        assert_eq!(popup.as_deref(), Some(text), "{target}");
        for reference in book.note_references().unwrap().references {
            assert_eq!(reference.note.map(|n| n.text), popup, "{target}");
        }
        assert_eq!(book.footnotes().unwrap().notes.len(), 2, "{target}");
    }
}

#[test]
fn a_note_of_only_a_picture_answers_a_target_in_a_block_with_no_text_once() {
    let picture = "<img src=\"a.png\" alt=\"\"/>";
    for target in [
        format!("<p id=\"n\"><span epub:type=\"footnote\">{picture}</span></p>"),
        format!("<p><a id=\"n\"></a></p><aside epub:type=\"footnote\">{picture}</aside>"),
        format!("<aside epub:type=\"footnote\">{picture}<span id=\"n\"></span></aside>"),
        format!("<p id=\"n\">　<span epub:type=\"footnote\">{picture}</span>　</p>"),
    ] {
        assert_one_note(&target, "");
    }
}

#[test]
fn a_link_in_a_paragraph_of_only_blanks_covers_no_chars() {
    let typed = "<p><a epub:type=\"noteref\" href=\"c0.xhtml#n\">&#x3000;</a></p>";
    let plain = "<p><a href=\"c0.xhtml#n\">&#x3000;</a></p>";
    let note = "<aside epub:type=\"footnote\" id=\"n\"><p>注</p></aside>";
    for link in [typed, plain] {
        let refs = book(vec![format!("<p>あ</p>{link}<p>い</p>{note}")])
            .note_references()
            .unwrap()
            .references;
        let ranges: Vec<_> = refs
            .iter()
            .map(|r| (r.range.range().start().get(), r.range.range().end().get()))
            .collect();
        assert_eq!(ranges, [(2, 2)], "{link}");
    }
    // 空白だけの段落の参照は、次の段落の同じ行き先の参照とまとめない。
    let refs = book(vec![format!("{typed}<p>{NOTEREF}</p>{note}")])
        .note_references()
        .unwrap()
        .references;
    let labels: Vec<_> = refs.iter().map(|r| r.label.as_str()).collect();
    assert_eq!(labels, ["\u{3000}", "1"]);
}
