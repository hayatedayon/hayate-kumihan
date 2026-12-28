//! 合成の本の全部のページで、行の箱と字の欄がずれていないことを確かめる。
//! 置いた後に項目だけを動かして行を置き去りにすると、ここで見つかる。

use crate::items::{flat, Flat};
use hayate_kumihan::display::GlyphRole;
use hayate_kumihan::Glyph;
use hayate_kumihan::{CharOffset, Engine, LineBox, OpenOptions, Page, WritingMode};

use crate::synth::{cases, TEST_FONT};
use crate::{base_settings, layout_pages};

/// 本文の字で、欄に大きさがあり、描く所が変形されていないもの。
fn placed_glyphs(page: &Page) -> impl Iterator<Item = Glyph<'_>> {
    flat(page).into_iter().filter_map(|item| match item {
        Flat::Glyph(g)
            if g.role() == GlyphRole::Base
                && !g.text_range().is_empty()
                && g.cell().width > 0.0
                && g.cell().height > 0.0
                && g.effects().transform.is_none() =>
        {
            Some(g)
        }
        _ => None,
    })
}

fn holds(line: &LineBox, offset: CharOffset) -> bool {
    let range = line.range().range();
    range.start() <= offset && offset < range.end()
}

fn check_page(name: &str, index: usize, page: &Page, problems: &mut Vec<String>) {
    let at = format!("{name} のページ {index}");
    let whole = page.range().range();
    for line in page.lines() {
        let range = line.range();
        if !whole.is_empty()
            && (range.chapter_index() != page.range().chapter_index()
                || range.range().start() < whole.start()
                || range.range().end() > whole.end())
        {
            problems.push(format!("{at}: 行の範囲 {range:?} がページ {whole:?} の外"));
        }
    }
    for pair in page.lines().windows(2) {
        let (a, b) = (pair[0].rect(), pair[1].rect());
        let across = |start_a: f32, len_a: f32, start_b: f32, len_b: f32| {
            (start_a + len_a).min(start_b + len_b) - start_a.max(start_b)
        };
        let overlap_x = across(a.x, a.width, b.x, b.width);
        let overlap_y = across(a.y, a.height, b.y, b.height);
        // 絶対配置の箱などは段落の途中に重ねて置くので、同じ幅の箱の中の続く行だけを見る。
        let same_box = if pair[0].writing_mode() == WritingMode::Vertical {
            a.y == b.y && a.height == b.height
        } else {
            a.x == b.x && a.width == b.width
        };
        if same_box && !pair[0].ends_paragraph() && overlap_x > 0.5 && overlap_y > 0.5 {
            problems.push(format!("{at}: 同じ段落の続く 2 行が重なる {a:?} {b:?}"));
        }
    }
    for g in placed_glyphs(page) {
        let cell = g.cell();
        let (x, y) = (cell.x + cell.width / 2.0, cell.y + cell.height / 2.0);
        let start = g.text_range().start();
        let found = page.lines().iter().any(|line| {
            let r = line.rect();
            holds(line, start)
                && x >= r.x - 0.01
                && x <= r.x + r.width + 0.01
                && y >= r.y - 0.01
                && y <= r.y + r.height + 0.01
        });
        if !found {
            problems.push(format!(
                "{at}: 字 {:?}（{start:?}、{cell:?}）を含む行が無い",
                g.source_char()
            ));
        }
        // 固定レイアウトの見開きは、ページの範囲を持たない（章が混ざる）ので、キャレットは無い。
        if page.range().range().is_empty() {
            continue;
        }
        // 向きの違う箱があるページは、点から位置を引く向きがページの向きなので比べない。
        let vertical = page
            .lines()
            .iter()
            .any(|l| l.writing_mode() == WritingMode::Vertical);
        if page
            .lines()
            .iter()
            .any(|l| (l.writing_mode() == WritingMode::Vertical) != vertical)
        {
            continue;
        }
        // 欄の前の寄りと後ろの寄りの点から引いた位置は、キャレットの矩形の中心から引き直しても同じ。
        for part in [0.25, 0.75] {
            let (px, py) = if vertical {
                (x, cell.y + cell.height * part)
            } else {
                (cell.x + cell.width * part, y)
            };
            let Some(position) = page.position_at_point(px, py) else {
                continue;
            };
            let offset = position.char_offset;
            let Some(caret) = page.caret_rect(position) else {
                problems.push(format!("{at}: 位置 {offset:?} にキャレットが無い"));
                continue;
            };
            let center = (caret.x + caret.width / 2.0, caret.y + caret.height / 2.0);
            // 字の欄が重なる所の点は、どちらの字とも取れる。
            let cells_there = placed_glyphs(page)
                .filter(|o| {
                    let c = o.cell();
                    (c.x..=c.x + c.width).contains(&center.0)
                        && (c.y..=c.y + c.height).contains(&center.1)
                })
                .count();
            let again = page.position_at_point(center.0, center.1);
            if cells_there < 2 && again != Some(position) {
                problems.push(format!(
                    "{at}: 字 {:?} の位置 {offset:?} が、キャレット {caret:?} からは {again:?}",
                    g.source_char()
                ));
            }
        }
    }
}

#[test]
fn every_glyph_of_the_synthetic_books_is_on_a_line() {
    let mut problems = Vec::new();
    for case in cases() {
        let mut engine = Engine::builder().system_fonts(false).build();
        let font = engine.load_user_font_bytes(TEST_FONT).expect("字体を読む");
        let book = OpenOptions::default()
            .open_bytes(&case.epub, case.format)
            .expect("本を開ける");
        let mut session = engine.session(book).expect("本を開ける");
        let mut settings = base_settings(case.mode);
        if let Some(page) = case.page {
            settings.page_width = page.width;
            settings.page_height = page.height;
            settings.margin = Some(page.margin);
        }
        settings.font_family = font.families[0].clone();
        case.pitch.apply(&mut settings);
        let pages = layout_pages(&mut session, &settings, case.kind).expect("組む");
        for (index, page) in pages.iter().enumerate() {
            check_page(&case.name, index, page, &mut problems);
        }
    }
    assert!(
        problems.is_empty(),
        "{} 件:\n{}",
        problems.len(),
        problems
            .iter()
            .take(30)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
