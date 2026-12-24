//! 1 字を 65,536 字形にする字体（`fonts/HayateTestBomb.ttf`）を使う本でも、章の組みの結果が、その章の
//! 中身と設定と字体だけで決まる（先に組んだ別の章・別の本、章を並べて組む作業者の数、章だけの組み直しに
//! よらない）ことを確かめる。字形を増やしすぎた整形の回数は、章ごとに数える。
use hayate_kumihan::display::DisplayItem;
use hayate_kumihan::{Book, Chapter, Engine, LayoutSettings};

const SERIF: &[u8] = include_bytes!("fonts/HayateTestSerif.ttf");
const BOMB: &[u8] = include_bytes!("fonts/HayateTestBomb.ttf");

/// 字形を増やしすぎる整形が、1 つの章で 4 回を超える章。
const MANY: &str = "<p>あ あ あ あ あ あ あ あ</p>";
/// 1 つの章で 4 回に届かない（字体を止められると、結果が変わる）章。
const PLAIN: &str = "<p>いうえ abc 吾輩 あ</p>";

fn book_of(bodies: &[&str]) -> Book {
    let mut book = Book::default();
    for (i, body) in bodies.iter().enumerate() {
        let mut chapter = Chapter::default();
        chapter.href = format!("c{i}.xhtml");
        chapter.xhtml = format!("<html><body>{body}</body></html>");
        chapter.linear = true;
        book.chapters.push(chapter);
    }
    book
}

fn engine(threads: usize) -> (Engine, LayoutSettings) {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(threads)
        .build();
    engine.load_user_font_bytes(SERIF).unwrap();
    let family = engine.load_user_font_bytes(BOMB).unwrap().families[0].clone();
    let mut settings = LayoutSettings::default();
    settings.font_family = family;
    (engine, settings)
}

/// ページの表示項目を、章の中身だけで決まる形（字形の番号・字・位置）の文字列にする。
fn items_of(layout: &hayate_kumihan::Layout) -> String {
    let mut out = String::new();
    for page in &layout.pages {
        for item in page.items() {
            if let DisplayItem::Glyph(g) = item {
                out.push_str(&format!(
                    "{} {:?} {} {:?} {:?}\n",
                    g.glyph_id(),
                    g.text_range(),
                    g.source_char(),
                    g.font(),
                    g.cell()
                ));
            }
        }
        out.push_str("--\n");
    }
    out
}

/// 同じ章の結果は、同じ `Engine` で先に別の本の章（字形を増やしすぎる章）を組んでも変わらない。
#[test]
fn a_chapter_is_the_same_after_other_books_were_typeset_by_the_same_engine() {
    let (engine, settings) = engine(1);
    let alone = {
        let mut session = engine.session(book_of(&[PLAIN])).unwrap();
        items_of(&session.layout(&settings).unwrap())
    };
    // 別の本で、字体を何度も捨てさせる。
    let mut other = engine.session(book_of(&[MANY, MANY])).unwrap();
    other.layout(&settings).unwrap();
    let after = {
        let mut session = engine.session(book_of(&[PLAIN])).unwrap();
        items_of(&session.layout(&settings).unwrap())
    };
    assert_eq!(alone, after);
}

/// 章を並べて組んでも（作業者が 1 でも 4 でも）、1 章だけ組み直しても、通しで組んだ章と同じになる。
#[test]
fn chapters_are_the_same_with_any_number_of_workers_and_when_laid_out_alone() {
    let bodies = [MANY, PLAIN, MANY, PLAIN, MANY, PLAIN, PLAIN, MANY];
    let book = book_of(&bodies);
    let (engine1, settings) = engine(1);
    let (engine4, _) = engine(4);
    let whole1 = items_of(
        &engine1
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap(),
    );
    for round in 0..3 {
        let whole4 = items_of(
            &engine4
                .session(book.clone())
                .unwrap()
                .layout(&settings)
                .unwrap(),
        );
        assert_eq!(whole1, whole4, "round {round}");
    }
    // 1 章だけを、ほかの章より先に（1 番目に）組む。字体を捨てた回数を持ち越すと、PLAIN の結果が変わる。
    let mut session = engine1.session(book.clone()).unwrap();
    session.layout_chapter(0, &settings).unwrap();
    session.layout_chapter(2, &settings).unwrap();
    for index in [1, 3, 5, 6] {
        let alone = items_of(&session.layout_chapter(index, &settings).unwrap());
        let fresh = {
            let mut s = engine4.session(book_of(&[PLAIN])).unwrap();
            items_of(&s.layout(&settings).unwrap())
        };
        assert_eq!(alone, fresh, "chapter {index}");
    }
}
