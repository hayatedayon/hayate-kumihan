//! 大きさがそろわない親の字のルビで、読みと圏点を、行に置いた親の字のいちばん外に付けること。
#![cfg(feature = "epub")]

mod common;
mod items;

use common::{epub_bytes, xhtml, EpubItem};
use hayate_kumihan::{
    display::{GlyphRole, Rect},
    formats::Format,
    Engine, LayoutSettings, OpenOptions, Page,
};
use items::{flat, Flat};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);

/// 版面の余白。
const MARGIN: f32 = 40.0;

fn pages(body: &str, vertical: bool, css: &str) -> Vec<Page> {
    let mode = if vertical {
        "vertical-rl"
    } else {
        "horizontal-tb"
    };
    // 親の字は 20、大きい字は 40、読みは 10。
    let head = format!(
        "<style>html{{writing-mode:{mode}}} p{{text-indent:0;margin:0}} .big{{font-size:200%}} \
         rt{{font-size:50%}} .dot{{text-emphasis-style:filled dot}}{css}</style>"
    );
    let item = |id, href, media| EpubItem { id, href, media };
    let bytes = epub_bytes(
        "t",
        &[item("c", "c.xhtml", "application/xhtml+xml")],
        &["c"],
        &[("c.xhtml", xhtml(&head, body).into_bytes())],
    );
    let book = OpenOptions::default()
        .open_bytes(&bytes, Format::Epub)
        .unwrap();
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    settings.font_size = 20.0;
    settings.page_width = 500.0;
    settings.page_height = 500.0;
    settings.margin = Some(MARGIN);
    engine
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
}

/// 字の枠を、行の向きと直角の向きの範囲にした物。値が大きいほど読みを付ける側（`under` でなければ
/// 上、縦組みは右）にある。
#[derive(Debug, Clone, Copy)]
struct Span {
    low: f32,
    high: f32,
    size: f32,
    ch: char,
}

fn span(cell: Rect, size: f32, ch: char, vertical: bool, under: bool) -> Span {
    let (low, high) = if vertical {
        (cell.x, cell.x + cell.width)
    } else {
        (-(cell.y + cell.height), -cell.y)
    };
    let (low, high) = if under { (-high, -low) } else { (low, high) };
    Span {
        low,
        high,
        size,
        ch,
    }
}

/// ページの、本文の字と注記の字。
fn spans(page: &Page, vertical: bool, under: bool) -> (Vec<Span>, Vec<Span>) {
    let (mut base, mut notes) = (Vec::new(), Vec::new());
    for g in flat(page).iter().filter_map(Flat::glyph) {
        let found = span(g.cell(), g.font_size(), g.source_char(), vertical, under);
        match g.role() {
            GlyphRole::Annotation => notes.push(found),
            _ => base.push(found),
        }
    }
    (base, notes)
}

/// 本文の字を、行ごとに分ける。横組みは下の端、縦組みは中央がそろう。
fn lines(base: &[Span], vertical: bool, under: bool) -> Vec<Vec<Span>> {
    let key = |s: &Span| match (vertical, under) {
        (true, _) => (s.low + s.high) / 2.0,
        (false, false) => s.low,
        (false, true) => s.high,
    };
    let mut lines: Vec<Vec<Span>> = Vec::new();
    for s in base {
        match lines
            .iter_mut()
            .find(|line| (key(&line[0]) - key(s)).abs() < 0.1)
        {
            Some(line) => line.push(*s),
            None => lines.push(vec![*s]),
        }
    }
    lines
}

/// 読みがどれも、その行の親の字のいちばん外の端から、いちばん大きい字の 1 割を空けて付く。
/// 戻り値は読みのある行の数。
fn check(body: &str, vertical: bool, css: &str, label: &str) -> usize {
    let under = css.contains("ruby-position:under");
    let mut with_reading = 0;
    for page in &pages(body, vertical, css) {
        let (base, notes) = spans(page, vertical, under);
        let lines = lines(&base, vertical, under);
        let readings: Vec<_> = notes.iter().filter(|n| "あいう".contains(n.ch)).collect();
        let mut used = vec![false; lines.len()];
        for reading in &readings {
            // 読みのすぐ内側の行。
            let (index, line) = lines
                .iter()
                .enumerate()
                .filter(|(_, line)| line[0].low < reading.low)
                .max_by(|a, b| a.1[0].low.total_cmp(&b.1[0].low))
                .unwrap_or_else(|| panic!("{label}: {reading:?}"));
            used[index] = true;
            let outer = line.iter().map(|s| s.high).fold(f32::MIN, f32::max);
            let size = line.iter().map(|s| s.size).fold(0.0, f32::max);
            assert!(
                (reading.low - outer - size * 0.1).abs() < 0.01,
                "{label} vertical={vertical}: {reading:?} over {line:?}"
            );
        }
        with_reading += used.iter().filter(|&&u| u).count();
        // 圏点は読みの外に置く。
        for mark in notes.iter().filter(|n| !"あいう".contains(n.ch)) {
            for reading in &readings {
                assert!(
                    mark.low >= reading.high - 0.01 || mark.high <= reading.low + 0.01,
                    "{label} vertical={vertical}: {mark:?} on {reading:?}"
                );
            }
        }
    }
    with_reading
}

const BIG: &str = r#"<span class="big">字</span>"#;

#[test]
fn a_reading_goes_outside_the_largest_base_letter_wherever_it_is() {
    for base in [
        format!("{BIG}親文"),
        format!("親{BIG}文"),
        format!("親文{BIG}"),
    ] {
        let body = format!("<p>列<ruby>{base}<rt>あいうあいう</rt></ruby>列</p>");
        for vertical in [false, true] {
            for css in ["", "ruby{ruby-position:under}"] {
                assert_eq!(check(&body, vertical, css, &base), 1);
            }
        }
    }
}

#[test]
fn a_reading_in_a_right_to_left_paragraph_goes_outside_the_largest_base_letter() {
    let body = format!("<p>列<ruby>親{BIG}文<rt>あい</rt></ruby>列</p>");
    for css in [
        "p{direction:rtl}",
        "p{direction:rtl}ruby{ruby-position:under}",
    ] {
        assert_eq!(check(&body, false, css, css), 1);
    }
}

/// 分けた行の読みは、その行に置いた親の字だけに合わせる。
#[test]
fn each_line_of_a_split_ruby_follows_its_own_letters() {
    let group = format!(
        "{}{BIG}{}<rt>{}</rt>",
        "親".repeat(40),
        "文".repeat(40),
        "あ".repeat(100)
    );
    let body = format!("<p><ruby>{group}</ruby></p>");
    for vertical in [false, true] {
        for css in ["", "ruby{ruby-position:under}"] {
            assert!(check(&body, vertical, css, "split") >= 4);
        }
    }
}

/// 組ごとに置くルビの読みは、同じ行に大きい字があっても、自分の組の字に付く。
#[test]
fn a_reading_of_a_pair_follows_the_letters_of_its_pair() {
    let plain: String = "親<rt>あ</rt>".repeat(30);
    let body = format!("<p><ruby>{plain}{BIG}<rt>い</rt>{plain}</ruby></p>");
    for vertical in [false, true] {
        let pages = pages(&body, vertical, "");
        let (base, notes) = spans(&pages[0], vertical, false);
        for (ch, size) in [('あ', 20.0), ('い', 40.0)] {
            let letter = base.iter().find(|s| s.size == size).unwrap();
            let half = if vertical { size / 2.0 } else { size };
            let found: Vec<_> = notes.iter().filter(|n| n.ch == ch).collect();
            assert!(!found.is_empty());
            for reading in found {
                // 同じ行の字の下の端か中央からの距離。
                let origin = lines(&base, vertical, false)
                    .iter()
                    .map(|line| match vertical {
                        true => (line[0].low + line[0].high) / 2.0,
                        false => line[0].low,
                    })
                    .filter(|&origin| origin < reading.low)
                    .fold(f32::MIN, f32::max);
                let distance = reading.low - origin;
                assert!(
                    (distance - half - letter.size * 0.1).abs() < 0.01,
                    "vertical={vertical} {ch}: {distance}"
                );
            }
        }
    }
}

/// 小さい字の圏点は、大きい字の上の読みを越える。
#[test]
fn a_mark_over_a_small_letter_clears_the_reading_of_a_large_one() {
    let body =
        format!(r#"<p><ruby><span class="dot">親</span>{BIG}<rt>あいうあい</rt></ruby></p>"#);
    for vertical in [false, true] {
        assert_eq!(check(&body, vertical, "", "mark"), 1);
    }
}
