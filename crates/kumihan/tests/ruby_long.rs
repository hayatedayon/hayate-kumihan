//! 1 行より長いルビを、行ごとに分けて版面の中に置くこと。
#![cfg(feature = "epub")]

mod common;
mod items;

use common::{epub_bytes, xhtml, EpubItem};
use hayate_kumihan::{
    display::GlyphRole, formats::Format, Book, Engine, LayoutSettings, OpenOptions,
};
use items::{flat, Flat};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);

/// 版面の端（ページ 500、余白 40）。
const END: f32 = 460.5;

fn open(body: &str, vertical: bool, css: &str) -> Book {
    let mode = if vertical {
        "vertical-rl"
    } else {
        "horizontal-tb"
    };
    let head =
        format!("<style>html{{writing-mode:{mode}}} p{{text-indent:0;margin:0}}{css}</style>");
    let item = |id, href, media| EpubItem { id, href, media };
    let bytes = epub_bytes(
        "t",
        &[item("c", "c.xhtml", "application/xhtml+xml")],
        &["c"],
        &[("c.xhtml", xhtml(&head, body).into_bytes())],
    );
    OpenOptions::default()
        .open_bytes(&bytes, Format::Epub)
        .unwrap()
}

#[derive(Debug, Default)]
struct Row {
    base: String,
    reading: String,
    /// 行の向きで、字の枠がいちばん後ろへ出た位置。
    end: f32,
    at: i32,
    page: usize,
}

/// 組んだページ。
fn lay(body: &str, vertical: bool, css: &str) -> Vec<hayate_kumihan::Page> {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    settings.page_width = 500.0;
    settings.page_height = 500.0;
    settings.margin = Some(40.0);
    engine
        .session(open(body, vertical, css))
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
}

/// 行（縦組みは列）ごとの親文字と読み。
fn rows(body: &str, vertical: bool, css: &str) -> Vec<Row> {
    let pages = lay(body, vertical, css);
    let mut out: Vec<Row> = Vec::new();
    // 読みは、横組みの右ルビと縦組みの左ルビでは、親の字の行より小さい側に置かれる。
    let before = vertical == css.contains("ruby-position:under");
    for role in [GlyphRole::Base, GlyphRole::Annotation] {
        for (number, page) in pages.iter().enumerate() {
            for item in flat(page) {
                let Some(g) = item.glyph() else {
                    continue;
                };
                if g.role() != role {
                    continue;
                }
                let cell = g.cell();
                let (at, end) = if vertical {
                    (cell.x as i32, cell.y + cell.height)
                } else {
                    (cell.y as i32, cell.x + cell.width)
                };
                if role == GlyphRole::Base {
                    if !out.iter().any(|r| (r.page, r.at) == (number, at)) {
                        out.push(Row {
                            at,
                            page: number,
                            ..Row::default()
                        });
                    }
                    let row = out.iter_mut().find(|r| (r.page, r.at) == (number, at));
                    let row = row.unwrap();
                    row.base.push(g.source_char());
                    row.end = row.end.max(end);
                } else {
                    let row = out
                        .iter_mut()
                        .filter(|r| r.page == number && (r.at > at) == before)
                        .min_by_key(|r| (r.at - at).abs())
                        .unwrap_or_else(|| {
                            panic!("読みの行が無い {vertical} {at} {cell:?} {body}")
                        });
                    row.reading.push(g.source_char());
                    row.end = row.end.max(end);
                }
            }
        }
    }
    out
}

fn base(rows: &[Row]) -> String {
    rows.iter().map(|r| r.base.as_str()).collect()
}

fn reading(rows: &[Row]) -> String {
    rows.iter().map(|r| r.reading.as_str()).collect()
}

fn inside(rows: &[Row], label: &str) {
    for row in rows {
        assert!(row.end <= END, "{label}: {row:?}");
    }
}

/// 親文字は `字`、読みは `よ` を `per` 字ずつ持つ組を `pairs` 個。
fn pairs(pairs: usize, chars: usize, per: usize) -> String {
    format!("{}<rt>{}</rt>", "字".repeat(chars), "よ".repeat(per)).repeat(pairs)
}

#[test]
fn a_ruby_longer_than_a_line_wraps_wherever_it_starts() {
    let long = "字".repeat(100);
    let yomi = "よみ".repeat(60);
    let filler = "あ".repeat(5);
    for vertical in [false, true] {
        for (css, label) in [("", "右"), ("ruby{ruby-position:under}", "左")] {
            for (before, label2) in [("", "行の頭"), (filler.as_str(), "行の途中")] {
                let body = format!("<p>{before}<ruby>{long}<rt>{yomi}</rt></ruby>後</p>");
                let label = format!("{label} {label2} {vertical}");
                let rows = rows(&body, vertical, css);
                assert!(rows.len() >= 6, "{label}: {rows:?}");
                inside(&rows, &label);
                assert_eq!(base(&rows), format!("{before}{long}後"), "{label}");
                assert_eq!(reading(&rows), yomi, "{label}");
                // 読みは親の字の比で分かれる。
                for row in &rows[1..rows.len() - 1] {
                    let chars = row.base.chars().count();
                    let expected = chars * 120 / 100;
                    assert!(
                        row.reading.chars().count().abs_diff(expected) <= 1,
                        "{label}: {row:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_long_ruby_of_many_pairs_keeps_each_reading_with_its_base() {
    for (css, label) in [
        ("", "そのまま"),
        ("p{text-indent:2em}", "字下げ"),
        ("p{text-align:justify}", "両端そろえ"),
    ] {
        for vertical in [false, true] {
            // 組は親文字 3 字に読み 2 字で、行は組の境で分かれる。
            let body = format!("<p><ruby>{}</ruby></p>", pairs(40, 3, 2));
            let rows = rows(&body, vertical, css);
            let label = format!("{label} {vertical}");
            inside(&rows, &label);
            assert_eq!(base(&rows), "字".repeat(120), "{label}");
            assert_eq!(reading(&rows), "よ".repeat(80), "{label}");
            for row in &rows {
                let chars = row.base.chars().count();
                assert_eq!(chars % 3, 0, "{label}: {row:?}");
                assert_eq!(
                    row.reading.chars().count() * 3,
                    chars * 2,
                    "{label}: {row:?}"
                );
            }
        }
    }
}

#[test]
fn a_reading_longer_than_its_base_counts_for_the_line() {
    let body = format!("<p><ruby>{}</ruby></p>", pairs(6, 4, 14));
    let filler = format!("<p>{}<ruby>{}</ruby></p>", "あ".repeat(16), pairs(1, 8, 24));
    for vertical in [false, true] {
        for (body, chars, readings) in [(&body, 24, 84), (&filler, 24, 24)] {
            let rows = rows(body, vertical, "");
            inside(&rows, body);
            assert_eq!(base(&rows).chars().count(), chars, "{vertical}: {rows:?}");
            assert_eq!(
                reading(&rows).chars().count(),
                readings,
                "{vertical}: {rows:?}"
            );
        }
    }
}

#[test]
fn a_long_ruby_keeps_prohibited_characters_off_the_line_edges() {
    // 組の中で分けるとき、行の頭に小書きの仮名と読点を置かない。
    let long = "漢字ゃ、".repeat(30);
    for vertical in [false, true] {
        let body = format!("<p><ruby>{long}<rt>よみ</rt></ruby></p>");
        let rows = rows(&body, vertical, "");
        inside(&rows, "禁則");
        assert_eq!(base(&rows), long);
        for row in &rows {
            assert!(!row.base.starts_with(['ゃ', '、']), "{rows:?}");
        }
    }
}

/// ページの字を 1 つ。
#[derive(Debug)]
struct Cell {
    ch: char,
    reading: bool,
    page: usize,
    /// 行を重ねる向きの位置（横組みは上端、縦組みは左端）。
    line: i32,
    /// 行の向きの、字の枠の頭。
    head: f32,
}

/// 組んだ字を表示の順に返す。全部の字がページの中にあり、互いに重ならないことも確かめる。
fn placed(body: &str, vertical: bool, label: &str) -> Vec<Cell> {
    let pages = lay(body, vertical, "");
    let (mut out, mut cells) = (Vec::new(), Vec::new());
    for (number, page) in pages.iter().enumerate() {
        for item in flat(page) {
            let Some(g) = item.glyph() else {
                continue;
            };
            let c = g.cell();
            // 行の向きでは版面の中、積む向きではページの中。
            let (along, across) = if vertical {
                (c.y + c.height, c.x + c.width)
            } else {
                (c.x + c.width, c.y + c.height)
            };
            assert!(along <= END && across <= 500.0, "{label}: {c:?}");
            assert!(c.x >= 0.0 && c.y >= 0.0, "{label}: {c:?}");
            out.push(Cell {
                ch: g.source_char(),
                reading: g.role() == GlyphRole::Annotation,
                page: number,
                line: if vertical { c.x as i32 } else { c.y as i32 },
                head: if vertical { c.y } else { c.x },
            });
            cells.push((number, c.x, c.y, c.width, c.height));
        }
    }
    // 読みだけの行も、前後の行と重ならない。結合した字は同じ枠でよい。
    for (i, a) in cells.iter().enumerate() {
        for (j, b) in cells.iter().enumerate().skip(i + 1) {
            let x = (a.1 + a.3).min(b.1 + b.3) - a.1.max(b.1);
            let y = (a.2 + a.4).min(b.2 + b.4) - a.2.max(b.2);
            let same = out[i].ch == out[j].ch && a == b;
            assert!(
                a.0 != b.0 || x <= 0.5 || y <= 0.5 || same,
                "{label}: {a:?} {b:?}"
            );
        }
    }
    out
}

fn text_of(cells: &[Cell], reading: bool) -> String {
    let same = cells.iter().filter(|c| c.reading == reading);
    same.map(|c| c.ch).collect()
}

#[test]
fn a_reading_longer_than_a_line_over_one_character_continues() {
    let yomi = "よ".repeat(100);
    let filler = "あ".repeat(5);
    for vertical in [false, true] {
        // 後ろが仮名のときは、読みがその字へ掛かる分も数える。
        for (before, after, count) in [
            ("", "後", 100),
            (filler.as_str(), "後", 100),
            ("", "の後", 44),
            (filler.as_str(), "の後", 44),
        ] {
            let yomi = &yomi[..count * "よ".len()];
            let body =
                format!("<p>{before}<ruby>字<rt>{yomi}</rt></ruby>{after}</p><p>次の段落</p>");
            let label = format!("{vertical} {before} {after}");
            let cells = placed(&body, vertical, &label);
            assert_eq!(
                text_of(&cells, false),
                format!("{before}字{after}次の段落"),
                "{label}"
            );
            assert_eq!(text_of(&cells, true), yomi, "{label}");
        }
    }
}

#[test]
fn a_long_reading_over_one_of_several_characters_continues() {
    let (yo, ra) = ("よ".repeat(100), "ら".repeat(100));
    for vertical in [false, true] {
        for (body, base, reading) in [
            (
                format!("<p><ruby>漢字<rt>{yo}{ra}</rt></ruby>後</p>"),
                "漢字後",
                format!("{yo}{ra}"),
            ),
            (
                format!("<p><ruby>漢字字<rt>{yo}{ra}{ra}</rt></ruby>後</p>"),
                "漢字字後",
                format!("{yo}{ra}{ra}"),
            ),
            (
                format!("<p><ruby>漢<rt>{yo}</rt>字<rt>{ra}</rt></ruby>後</p>"),
                "漢字後",
                format!("{yo}{ra}"),
            ),
            (
                format!("<p>あ<ruby>漢<rt>{yo}</rt>字<rt>{ra}</rt>漢<rt>{yo}</rt></ruby></p>"),
                "あ漢字漢",
                format!("{yo}{ra}{yo}"),
            ),
        ] {
            let label = format!("{vertical} {base}");
            let cells = placed(&body, vertical, &label);
            assert_eq!(text_of(&cells, false), base, "{label}");
            assert_eq!(text_of(&cells, true), reading, "{label}");
            // 読みだけの行に置く幅の無い字は、描かない。
            let drawn = base.chars().count() + reading.chars().count();
            assert_eq!(cells.len(), drawn, "{label}");
            // まとめた読みは、1 つの親文字の分と次の親文字の分が同じ行に混ざらない。組ごとに置く
            // 読みは 1 字ずつのルビなので、次の組が行の途中から始まれば同じ行に並ぶ。
            if !body.contains("</rt>字<rt>") {
                let line = |c: &Cell| (c.page, c.line);
                let of = |ch| cells.iter().filter(move |c| c.reading && c.ch == ch);
                assert!(
                    of('よ').all(|a| of('ら').all(|b| line(a) != line(b))),
                    "{label}"
                );
            }
        }
    }
}

/// 読みの 2 字で 1 まとまりの字（地域の旗）は、行の分け目で離さない。
#[test]
fn a_long_reading_never_splits_a_grapheme() {
    let flag = "\u{1f1ef}\u{1f1f5}";
    for vertical in [false, true] {
        for before in ["", "あ", "ああ", "あああ"] {
            let body = format!(
                "<p>{before}<ruby>字<rt>よ{}</rt></ruby></p>",
                flag.repeat(60)
            );
            let cells = placed(&body, vertical, "旗");
            let mut lines: Vec<(usize, i32, usize)> = Vec::new();
            for c in cells.iter().filter(|c| c.reading && c.ch != 'よ') {
                match lines.iter_mut().find(|l| (l.0, l.1) == (c.page, c.line)) {
                    Some(line) => line.2 += 1,
                    None => lines.push((c.page, c.line, 1)),
                }
            }
            assert!(lines.len() > 1, "{lines:?}");
            assert!(lines.iter().all(|l| l.2 % 2 == 0), "{vertical} {lines:?}");
        }
    }
}

#[test]
fn a_very_narrow_line_still_takes_one_character_at_a_time() {
    let body = "<p style=\"width:1px\"><ruby>熟<rt>じゅく</rt>語<rt>ご</rt></ruby></p>";
    for vertical in [false, true] {
        let css = if vertical { "p{height:1px}" } else { "" };
        let rows = rows(body, vertical, css);
        assert_eq!(base(&rows), "熟語", "{vertical}: {rows:?}");
        assert_eq!(reading(&rows), "じゅくご", "{vertical}: {rows:?}");
    }
}

/// 読みだけの行しか無いページが続いても、位置からページを引ける。
#[test]
fn pages_holding_only_a_reading_keep_positions_in_order() {
    let body = format!(
        "<p><ruby>字<rt>{}</rt></ruby></p><p>次の段落</p>",
        "よ".repeat(3_000)
    );
    for vertical in [false, true] {
        let mut engine = Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        let font = engine.load_user_font_file(FONT).unwrap();
        let mut settings = LayoutSettings::default();
        settings.font_family = font.families[0].clone();
        settings.page_width = 500.0;
        settings.page_height = 500.0;
        settings.margin = Some(40.0);
        let mut session = engine.session(open(&body, vertical, "")).unwrap();
        let pages = session.layout(&settings).unwrap().pages;
        let paginated = session.paginate(&settings).unwrap();
        // 本文の字が無いページがある。
        let only_reading = pages.iter().filter(|p| {
            flat(p).iter().all(|i| match i {
                Flat::Glyph(g) => g.role() == GlyphRole::Annotation,
                _ => true,
            })
        });
        assert!(only_reading.count() > 0, "{vertical}");
        assert_eq!(paginated.pagination.page_count(), pages.len(), "{vertical}");
        let end = pages
            .iter()
            .map(|p| p.range().end().char_offset)
            .max()
            .unwrap();
        let mut last = 0;
        let mut offset = hayate_kumihan::CharOffset::new(0);
        while offset <= end {
            let position = hayate_kumihan::BookPosition::new(0, offset);
            let page = position.page_in(&pages).unwrap();
            assert_eq!(
                paginated.pagination.page_for_position(position),
                Some(page),
                "{vertical} {offset:?}"
            );
            assert!(page >= last, "{vertical} {offset:?}: {last} -> {page}");
            last = page;
            offset += 1;
        }
    }
}

/// 回り込みの横は狭く、その下は広く分ける。字は回り込みに重ならない。
#[test]
fn a_long_ruby_beside_a_float_stays_clear_of_it() {
    let long = pairs(40, 2, 3);
    let body = format!(
        "<div style=\"float:left;width:8em;height:6em\">浮</div><p><ruby>{long}</ruby></p>"
    );
    for vertical in [false, true] {
        let cells = placed(&body, vertical, &format!("回り込み {vertical}"));
        let base = text_of(&cells, false);
        assert_eq!(base.replace('浮', ""), "字".repeat(80), "{vertical}");
        assert_eq!(text_of(&cells, true), "よ".repeat(120), "{vertical}");
    }
}

/// 右から左の親文字を分けた各行は、ルビの無い本文と同じ向きに並ぶ。試験用の字体には
/// ヘブライ文字が無いので、画面で右から左へ進むことまでは確かめない。
#[test]
fn each_line_of_a_right_to_left_ruby_keeps_the_direction_of_the_text() {
    let word = "אבגדה".repeat(20);
    // 行ごとの字を、行の順、左からの順に返す。
    let lines = |body: &str| {
        let mut placed: Vec<(usize, i32, i32, char)> = Vec::new();
        for (number, page) in lay(body, false, "").iter().enumerate() {
            for item in flat(page) {
                if let Some(g) = item.glyph() {
                    if g.role() == GlyphRole::Base {
                        let c = g.cell();
                        placed.push((number, c.y as i32, c.x as i32, g.source_char()));
                    }
                }
            }
        }
        placed.sort_by_key(|&(page, line, x, _)| (page, line, x));
        placed
            .chunk_by(|a, b| (a.0, a.1) == (b.0, b.1))
            .map(|line| line.iter().map(|p| p.3).collect::<String>())
            .collect::<Vec<_>>()
    };
    let plain = lines(&format!("<p dir=\"rtl\">{word}</p>"));
    let leftward = !word.starts_with(&plain[0]);
    let ruby = lines(&format!(
        "<p dir=\"rtl\"><ruby>{word}<rt>{}</rt></ruby></p>",
        "よ".repeat(20)
    ));
    assert!(ruby.len() > 1, "{ruby:?}");
    let read: String = ruby
        .iter()
        .map(|line| {
            if leftward {
                line.chars().rev().collect()
            } else {
                line.clone()
            }
        })
        .collect::<String>();
    assert_eq!(read, word, "{ruby:?}");
}

#[test]
fn a_long_right_to_left_ruby_wraps() {
    let word = "אבגדה".repeat(20);
    let body = format!(
        "<p dir=\"rtl\"><ruby>{word}<rt>{}</rt></ruby></p>",
        "xy".repeat(20)
    );
    let rows = rows(&body, false, "");
    assert!(rows.len() >= 2, "{rows:?}");
    inside(&rows, "右から左");
    assert_eq!(base(&rows).chars().count(), 100);
    assert_eq!(reading(&rows).chars().count(), 40);
}

#[test]
fn a_long_ruby_in_a_table_cell_and_in_columns_stays_inside() {
    let long = format!("<ruby>{}<rt>よみ</rt></ruby>", "字".repeat(100));
    let table = format!(
        "<table><tr><td>{long}</td><td>{}</td></tr></table>",
        "右".repeat(8)
    );
    let columns = format!("<div style=\"column-count:2\"><p>{long}</p></div>");
    for vertical in [false, true] {
        for body in [&table, &columns] {
            let rows = rows(body, vertical, "td{padding:0}");
            inside(&rows, body);
            let all = base(&rows);
            assert_eq!(all.matches('字').count(), 100, "{vertical} {body}");
            assert_eq!(reading(&rows), "よみ", "{vertical} {body}");
        }
        // 欄の幅の分け方は、同じ字数の本文の欄と同じになる。
        let plain = table.replace(&long, &"字".repeat(100));
        let text = |body: &str| -> Vec<String> {
            let rows = rows(body, vertical, "td{padding:0}");
            rows.into_iter().map(|r| r.base).collect()
        };
        assert_eq!(text(&table), text(&plain), "{vertical}");
    }
}

#[test]
fn a_long_ruby_never_splits_a_combined_character() {
    // 濁点を足した字は、親文字でも読みでも 1 まとまりで、2 つの字形が行を分かれない。
    let (ji, yo) = ("字\u{3099}", "よ\u{3099}");
    let one = |base: usize, reading: usize| {
        format!(
            "<p><ruby>{}<rt>{}</rt></ruby></p>",
            ji.repeat(base),
            yo.repeat(reading)
        )
    };
    let many = format!(
        "<p>あ<ruby>{}</ruby></p>",
        format!("{}<rt>{}</rt>", ji.repeat(3), yo.repeat(7)).repeat(20)
    );
    for vertical in [false, true] {
        for (body, chars, readings) in [
            (one(100, 100), 100, 100),
            (one(100, 300), 100, 300),
            (one(2, 200), 2, 200),
            (one(1, 100), 1, 100),
            // 親文字の数の比で読みを分けると、まとまりの途中が境になる数。
            (one(100, 33), 100, 33),
            (one(100, 51), 100, 51),
            (one(70, 13), 70, 13),
            (
                format!(
                    "<p>{}{}</p>",
                    "あ".repeat(12),
                    &one(30, 7)[3..one(30, 7).len() - 4]
                ),
                30,
                7,
            ),
            (many.clone(), 60, 140),
        ] {
            let cells = placed(&body, vertical, "結合した字");
            for (reading, ch, count) in [(false, '字', chars), (true, 'よ', readings)] {
                // 濁点の字形も、元の字を返す。
                let found: Vec<_> = cells
                    .iter()
                    .filter(|c| c.reading == reading && c.ch == ch)
                    .collect();
                assert_eq!(found.len(), count * 2, "{vertical} {ch}");
                for pair in found.chunks(2) {
                    assert_eq!(
                        (pair[0].page, pair[0].line),
                        (pair[1].page, pair[1].line),
                        "{vertical} {ch} {chars} {readings}: {pair:?}"
                    );
                }
            }
        }
        // まとまりが行より広くても、1 まとまりずつ進む。
        let css = if vertical {
            "p{height:1px}"
        } else {
            "p{width:1px}"
        };
        let rows = rows(&one(3, 6), vertical, css);
        assert_eq!(base(&rows), "字".repeat(6), "{vertical}: {rows:?}");
        assert_eq!(reading(&rows), "よ".repeat(12), "{vertical}: {rows:?}");
        for row in &rows {
            assert_eq!(row.base.chars().count() % 2, 0, "{vertical}: {row:?}");
            assert_eq!(row.reading.chars().count() % 2, 0, "{vertical}: {row:?}");
        }
    }
}

/// 長いルビの行は、両端ぞろえの段落では行末がそろう。段落の最後の行は詰めたまま。
#[test]
fn justified_lines_of_a_long_ruby_reach_the_end() {
    // 行の長さを字の大きさの整数倍にしないので、字の間を配らない行は短くなる。
    let css = "p{margin-right:10px;margin-bottom:10px;text-align:justify}";
    let body = format!("<p><ruby>{}</ruby></p>", pairs(40, 2, 3));
    for vertical in [false, true] {
        let ends = |css: &str| {
            rows(&body, vertical, css)
                .iter()
                .map(|r| r.end)
                .collect::<Vec<_>>()
        };
        let measure = END - 10.0;
        let justified = ends(css);
        assert!(justified.len() > 2, "{vertical}: {justified:?}");
        for &end in &justified[..justified.len() - 1] {
            assert!((end - measure).abs() < 1.0, "{vertical}: {justified:?}");
        }
        let started = ends(&css.replace("justify", "start"));
        assert!(started[0] < measure - 1.0, "{vertical}: {started:?}");
        let cells = placed(&body, vertical, "両端ぞろえ");
        assert_eq!(text_of(&cells, false), "字".repeat(80), "{vertical}");
        assert_eq!(text_of(&cells, true), "よ".repeat(120), "{vertical}");
    }
}

/// 読みの方が長い親文字、語の間に空白のある欧文の親文字、回り込みの横でも、長いルビの行は
/// 行末がそろい、版面の中に収まる。
#[test]
fn justified_long_ruby_lines_with_other_shapes_reach_the_end() {
    let css = "p{margin-right:10px;margin-bottom:10px;text-align:justify}\
               .f{float:left;width:105px;height:105px}";
    let long_reading = format!(
        "<p><ruby>{}<rt>{}</rt></ruby></p>",
        "字".repeat(60),
        "よ".repeat(150)
    );
    let latin = format!(
        "<p><ruby>{}<rt>{}</rt></ruby></p>",
        "alpha beta gamma ".repeat(8),
        "よ".repeat(20)
    );
    let floated = format!(
        "<div class=\"f\"></div><p><ruby>{}</ruby></p>",
        pairs(40, 2, 3)
    );
    // 欧文は横組みだけで確かめる（縦組みでは横倒しの 1 続きになる）。
    for (body, vertical) in [
        (&long_reading, false),
        (&long_reading, true),
        (&latin, false),
        (&floated, false),
        (&floated, true),
    ] {
        let ends: Vec<f32> = rows(body, vertical, css).iter().map(|r| r.end).collect();
        assert!(ends.len() > 2, "{vertical} {body}: {ends:?}");
        for &end in &ends[..ends.len() - 1] {
            assert!(
                (end - (END - 10.0)).abs() < 1.0,
                "{vertical} {body}: {ends:?}"
            );
        }
        placed(body, vertical, "両端ぞろえの形");
    }
}

/// 読みを後ろの仮名へ掛けて入る残りは、その仮名が同じ行に入らないときに外へ出ない。
#[test]
fn a_remainder_does_not_hang_a_reading_past_the_line() {
    for vertical in [false, true] {
        for (base, reading) in [(40, 81), (40, 82), (20, 41)] {
            let body = format!(
                "<p><ruby>{}<rt>{}</rt></ruby>の。あ</p>",
                "字".repeat(base),
                "よ".repeat(reading)
            );
            let cells = placed(
                &body,
                vertical,
                &format!("掛け {vertical} {base} {reading}"),
            );
            assert_eq!(
                text_of(&cells, false),
                format!("{}の。あ", "字".repeat(base))
            );
            // 後ろが別の長いルビでも、外へ出ない。
            let body = body.replace(
                "の。あ",
                &format!("<ruby>後<rt>{}</rt></ruby>。", "あ".repeat(60)),
            );
            let cells = placed(&body, vertical, "長いルビが続く");
            assert_eq!(text_of(&cells, false), format!("{}後。", "字".repeat(base)));
        }
    }
}

/// 行（縦組みは列）の順の、読みの字数と、親の字 `鐘` があるか。
fn reading_lines(body: &str, vertical: bool) -> Vec<(usize, bool)> {
    let cells = placed(body, vertical, "行の途中");
    let mut lines: Vec<((usize, i32), usize, bool)> = Vec::new();
    for c in cells.iter().filter(|c| c.ch == 'よ' || c.ch == '鐘') {
        // 親の字と読みは、行をまたぐ向きの位置が違うので、読みの順にまとめる。
        let key = (c.page, c.line);
        if c.reading {
            match lines.iter_mut().find(|l| l.0 == key) {
                Some(line) => line.1 += 1,
                None => lines.push((key, 1, false)),
            }
        }
    }
    let base = cells.iter().find(|c| c.ch == '鐘').unwrap();
    // 読みは親の字の上（縦組みは右）に付くので、その側でいちばん近い行。
    let near = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.0 .0 == base.page)
        .map(|(i, l)| {
            let side = l.0 .1 - base.line;
            (i, if vertical { side } else { -side })
        })
        .filter(|&(_, d)| d >= 0)
        .min_by_key(|&(_, d)| d);
    if let Some((at, _)) = near {
        lines[at].2 = true;
    }
    lines.into_iter().map(|l| (l.1, l.2)).collect()
}

/// 1 行は親の字 20 字（読み 40 字）。`filler` 字の後ろに、読み `reading` 字の 1 字のルビ。
fn after(filler: usize, base: &str, reading: usize) -> String {
    format!(
        "<p>{}<ruby>{base}<rt>{}</rt></ruby>後</p>",
        "山".repeat(filler),
        "よ".repeat(reading)
    )
}

#[test]
fn a_reading_longer_than_a_line_starts_mid_line_past_four_characters() {
    for vertical in [false, true] {
        let lines = |filler, reading| reading_lines(&after(filler, "鐘", reading), vertical);
        // 残り 5 字分: その行から分ける。
        assert_eq!(lines(15, 100)[0], (10, true), "{vertical}");
        // 残りがちょうど 4 字分: 次の行へ送る。
        assert_eq!(lines(16, 100)[0], (40, true), "{vertical}");
    }
}

#[test]
fn a_reading_that_fits_a_line_starts_mid_line_only_past_half_a_line() {
    for vertical in [false, true] {
        let lines = |filler| reading_lines(&after(filler, "鐘", 30), vertical);
        // 残り 11 字分は行の半分を超える。
        assert_eq!(lines(9), [(22, true), (8, false)], "{vertical}");
        // 残りがちょうど半分なら、分けずに次の行へ送る。
        assert_eq!(lines(10), [(30, true)], "{vertical}");
    }
}

#[test]
fn a_split_reading_leaves_no_single_character_alone() {
    for vertical in [false, true] {
        let lines = |filler, reading| {
            reading_lines(&after(filler, "鐘", reading), vertical)
                .iter()
                .map(|l| l.0)
                .collect::<Vec<_>>()
        };
        // 行の頭から、行の途中から、続きの行のどれでも、1 字だけは残さない。
        assert_eq!(lines(0, 41), [39, 2], "{vertical}");
        assert_eq!(lines(9, 23), [21, 2], "{vertical}");
        assert_eq!(lines(15, 51), [10, 39, 2], "{vertical}");
    }
}

/// 親の字が 2 字以上のルビは、1 字のルビの決まりが当たらず、行ごとの読みの字数が変わらない。
#[test]
fn a_ruby_over_two_characters_is_not_affected_by_the_single_character_rule() {
    for vertical in [false, true] {
        let counts: Vec<_> = reading_lines(&after(15, "鐘楼", 100), vertical)
            .iter()
            .map(|l| l.0)
            .collect();
        assert_eq!(counts, [40, 10, 40, 10], "{vertical}");
    }
}

/// 行の途中から分ける形でも、後ろの句読点は行の頭に来ない。折り返さない指定、両端ぞろえ、
/// 回り込みの横、表のセルの中でも、字は落ちず版面の中に収まる。
#[test]
fn a_mid_line_split_keeps_inside_the_page_in_other_shapes() {
    let ruby = |filler: usize| {
        format!(
            "{}<ruby>鐘<rt>{}</rt></ruby>。後",
            "山".repeat(filler),
            "よ".repeat(60)
        )
    };
    let shapes = [
        format!("<p>{}</p>", ruby(15)),
        format!("<p style=\"white-space:nowrap\">{}</p>", ruby(3)),
        format!("<p style=\"text-align:justify\">{}</p>", ruby(15)),
        format!(
            "<div style=\"float:left;width:4em;height:4em\">浮</div><p>{}</p>",
            ruby(9)
        ),
        format!("<table><tr><td>{}</td></tr></table>", ruby(15)),
    ];
    for vertical in [false, true] {
        for body in &shapes {
            // 折り返さない指定は、分けずに版面の外へ出るので、字が落ちないことだけを見る。
            if body.contains("nowrap") {
                let pages = lay(body, vertical, "");
                let count = pages
                    .iter()
                    .flat_map(flat)
                    .filter_map(|item| item.glyph())
                    .filter(|g| g.role() == GlyphRole::Annotation)
                    .count();
                assert_eq!(count, 60, "{vertical}");
                continue;
            }
            let cells = placed(body, vertical, body);
            assert_eq!(text_of(&cells, true), "よ".repeat(60), "{vertical} {body}");
            let stop = cells.iter().find(|c| c.ch == '。').unwrap();
            // 読みは親の字の行の脇にあるので、行の近さで同じ行と見る。
            let before = cells.iter().any(|c| {
                c.ch != '浮'
                    && c.page == stop.page
                    && (c.line - stop.line).abs() <= 25
                    && c.head < stop.head - 0.5
            });
            assert!(before, "{vertical} {body}: {cells:?}");
        }
    }
}

/// 読みの字を大きくしたルビの、最初のまとまりが行の残りより広いときは、行の途中から分けない。
#[test]
fn a_wide_first_cluster_is_not_split_off_mid_line() {
    let flags = "\u{1F1EF}\u{1F1F5}";
    let body = format!(
        "<p>{}<ruby>鐘<rt>{}</rt></ruby>後</p>",
        "山".repeat(15),
        flags.repeat(8)
    );
    for vertical in [false, true] {
        placed(&body, vertical, "大きい読み");
        let pages = lay(&body, vertical, "rt{font-size:700%}");
        for item in pages.iter().flat_map(flat) {
            let Some(g) = item.glyph() else {
                continue;
            };
            let c = g.cell();
            let along = if vertical {
                c.y + c.height
            } else {
                c.x + c.width
            };
            assert!(along <= END, "{vertical}: {c:?}");
        }
    }
}
