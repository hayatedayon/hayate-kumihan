//! 表の中の空白と改行、処理命令の扱い。

use crate::book::{chapter_plain_text, BookParts, ChapterPart};
use crate::display::DisplayItem;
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

/// 組んだ字の、字と位置。
fn glyphs(body: &str, vertical: bool) -> Vec<(char, i32, i32)> {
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
            DisplayItem::Glyph(g) if !g.ch.is_whitespace() => {
                Some((g.ch, (g.x * 4.0).round() as i32, (g.y * 4.0).round() as i32))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn white_space_between_cells_and_rows_is_not_there() {
    let written = "<table>\n <tbody>\n  <tr>\n   <td>a</td>\n   <td>b</td>\n  </tr>\n  <tr>\n   <th>c</th>\n   <td>d</td>\n  </tr>\n </tbody>\n</table>";
    let joined =
        "<table><tbody><tr><td>a</td><td>b</td></tr><tr><th>c</th><td>d</td></tr></tbody></table>";
    assert_eq!(plain(written), plain(joined));
    for vertical in [false, true] {
        assert_eq!(glyphs(written, vertical), glyphs(joined, vertical));
    }
}

#[test]
fn a_space_at_the_end_of_a_cell_does_not_widen_its_column() {
    let spaced =
        "<table><tr><td>abc </td><td>d </td></tr><tr><td>ef <br/>g</td><td>h</td></tr></table>";
    let bare = "<table><tr><td>abc</td><td>d</td></tr><tr><td>ef<br/>g</td><td>h</td></tr></table>";
    for vertical in [false, true] {
        assert_eq!(glyphs(spaced, vertical), glyphs(bare, vertical));
    }
}

#[test]
fn a_processing_instruction_is_neither_an_element_nor_text() {
    for (with, without) in [
        ("<p>本文の<?pi a>b?>字。</p>", "<p>本文の字。</p>"),
        ("<p>a<?pi?>b</p>", "<p>ab</p>"),
        (
            "<math><mfrac><?pi?><mn>1</mn><mn>2</mn></mfrac></math>",
            "<math><mfrac><mn>1</mn><mn>2</mn></mfrac></math>",
        ),
        (
            "<math><mtable><mtr><?pi?><mtd><mn>1</mn></mtd><mtd><mn>2</mn></mtd></mtr></mtable></math>",
            "<math><mtable><mtr><mtd><mn>1</mn></mtd><mtd><mn>2</mn></mtd></mtr></mtable></math>",
        ),
    ] {
        assert_eq!(plain(with), plain(without), "{with}");
        assert_eq!(glyphs(with, false), glyphs(without, false), "{with}");
    }
}

/// 升目の中の `<br>` は、段落の中と同じく行を分ける。
#[test]
fn a_br_in_a_cell_breaks_the_line() {
    for body in [
        "<table><tr><td>あ<br/>い</td></tr></table>",
        "<table><tr><th>あ<br/>い</th></tr></table>",
        "<table><tr><td><p>あ<br/>い</p></td></tr></table>",
        "<table><tr><td>あ<br>い</td><td>う</td></tr></table>",
        "<table><tr><td><br/>あ<br/><br/>い<br/></td></tr></table>",
    ] {
        for vertical in [false, true] {
            let drawn = glyphs(body, vertical);
            let at = |ch| drawn.iter().find(|g| g.0 == ch).copied().unwrap();
            let (first, second) = (at('あ'), at('い'));
            match vertical {
                // 縦組みは、次の行が左。
                true => assert!(second.1 < first.1, "{body} {drawn:?}"),
                false => assert!(second.2 > first.2, "{body} {drawn:?}"),
            }
        }
        assert!(plain(body).contains("あ\n"), "{body} {:?}", plain(body));
    }
}
