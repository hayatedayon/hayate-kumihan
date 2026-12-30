//! 親文字より長いルビが、重ならずに親文字の前後を空けることのテスト。
//! かなと約物には掛けてよく、漢字と隣のルビには掛けない。
//!
//! 親文字と隣の字は、テスト用の字体（`tests/fonts/HayateTestSerif.ttf`）に入っている字だけにする。
//! 入っていない字は、機械に入っている別の字体で組まれ、縦組みの高さが機械ごとに変わる。

use crate::book::{BookParts, ChapterPart};
use crate::display::{DisplayItem, GlyphPlacement};
use crate::{Engine, LayoutSettings};

const FONT: f32 = 20.0;

/// `body` を組み、1 ページ目の字を並びの順に返す。
fn glyphs(body: &str, css: &str, vertical: bool) -> Vec<GlyphPlacement> {
    let book = BookParts {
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
    .into_book();
    let settings = LayoutSettings {
        page_width: 600.0,
        page_height: 600.0,
        margin: Some(40.0),
        font_size: FONT,
        ..LayoutSettings::default()
    };
    let pages = Engine::new()
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    pages[0]
        .items
        .iter()
        .filter_map(|i| match i {
            DisplayItem::Glyph(g) => Some(g.clone()),
            _ => None,
        })
        .collect()
}

fn find(gs: &[GlyphPlacement], ch: char) -> &GlyphPlacement {
    gs.iter().find(|g| g.ch == ch).expect("字が組まれている")
}

/// 流れの向きの位置（縦組みは上端、横組みは左端）。
fn along(g: &GlyphPlacement, vertical: bool) -> f32 {
    if vertical {
        g.y
    } else {
        g.x
    }
}

/// 読みの字の、流れの向きの端（始まり、終わり）。
fn reading_extent(gs: &[GlyphPlacement], chars: &str, vertical: bool) -> (f32, f32) {
    let mut start = f32::MAX;
    let mut end = f32::MIN;
    for c in chars.chars() {
        let g = find(gs, c);
        let a = along(g, vertical);
        let len = if vertical { g.cell_h } else { g.cell_w };
        start = start.min(a);
        end = end.max(a + len);
    }
    (start, end)
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

/// 読み 6 字は、親文字 1 字より、半分の大きさの字で 3 字分長い。余る長さの半分が前後に付く。
const LONG: &str = "さしすせそた";
fn reading_len(gs: &[GlyphPlacement], vertical: bool) -> f32 {
    let (s, e) = reading_extent(gs, LONG, vertical);
    e - s
}

fn both(check: impl Fn(bool)) {
    check(true);
    check(false);
}

#[test]
fn long_reading_opens_space_beside_kanji() {
    both(|v| {
        let gs = glyphs(&format!("<p>中<ruby>漢<rt>{LONG}</rt></ruby>字</p>"), "", v);
        let half = (reading_len(&gs, v) - FONT) / 2.0;
        assert!(half > 0.0);
        let before = along(find(&gs, '漢'), v) - along(find(&gs, '中'), v);
        let after = along(find(&gs, '字'), v) - along(find(&gs, '漢'), v);
        assert!(close(before, FONT + half), "前 {before} (vertical={v})");
        assert!(close(after, FONT + half), "後 {after} (vertical={v})");
        // 読みは親文字の中心に揃う。
        let (s, e) = reading_extent(&gs, LONG, v);
        let base = along(find(&gs, '漢'), v) + FONT / 2.0;
        assert!(close((s + e) / 2.0, base), "中心 (vertical={v})");
    });
}

#[test]
fn long_reading_hangs_over_kana_neighbours_by_half_a_character() {
    both(|v| {
        let gs = glyphs(&format!("<p>あ<ruby>漢<rt>{LONG}</rt></ruby>い</p>"), "", v);
        let half = (reading_len(&gs, v) - FONT) / 2.0;
        let hang = half.min(FONT / 2.0);
        let before = along(find(&gs, '漢'), v) - along(find(&gs, 'あ'), v);
        let after = along(find(&gs, 'い'), v) - along(find(&gs, '漢'), v);
        assert!(
            close(before, FONT + half - hang),
            "前 {before} (vertical={v})"
        );
        assert!(
            close(after, FONT + half - hang),
            "後 {after} (vertical={v})"
        );
        assert!(hang > 0.0 && before < FONT + half);
    });
}

#[test]
fn long_reading_hangs_over_punctuation() {
    both(|v| {
        let gs = glyphs(&format!("<p>、<ruby>漢<rt>{LONG}</rt></ruby>。</p>"), "", v);
        let half = (reading_len(&gs, v) - FONT) / 2.0;
        let before = along(find(&gs, '漢'), v) - along(find(&gs, '、'), v);
        assert!(before < FONT + half, "約物に掛かる (vertical={v})");
    });
}

#[test]
fn ruby_overhang_none_keeps_the_reading_off_kana() {
    both(|v| {
        let gs = glyphs(
            &format!("<p>あ<ruby style=\"ruby-overhang: none\">漢<rt>{LONG}</rt></ruby>い</p>"),
            "",
            v,
        );
        let half = (reading_len(&gs, v) - FONT) / 2.0;
        let before = along(find(&gs, '漢'), v) - along(find(&gs, 'あ'), v);
        assert!(close(before, FONT + half), "前 {before} (vertical={v})");
    });
}

/// 2 つ目の読みは、テスト用の字体で組まれる字にする。前進幅が全角より短い字が別の字体で
/// 組まれると、等間隔に置いた字の枠が、隣の読みの側へ少し出る。
#[test]
fn neighbouring_long_readings_do_not_overlap() {
    both(|v| {
        let gs = glyphs(
            "<p><ruby>漢<rt>さしすせそ</rt></ruby><ruby>字<rt>なにぬねは</rt></ruby></p>",
            "",
            v,
        );
        let (_, first_end) = reading_extent(&gs, "さしすせそ", v);
        let (second_start, _) = reading_extent(&gs, "なにぬねは", v);
        assert!(
            first_end <= second_start + 0.01,
            "{first_end} > {second_start} (vertical={v})"
        );
    });
}

#[test]
fn short_reading_does_not_change_the_advance() {
    both(|v| {
        let gs = glyphs("<p>中<ruby>漢<rt>か</rt></ruby>字</p>", "", v);
        let before = along(find(&gs, '漢'), v) - along(find(&gs, '中'), v);
        let after = along(find(&gs, '字'), v) - along(find(&gs, '漢'), v);
        assert!(close(before, FONT) && close(after, FONT), "(vertical={v})");
    });
}

/// 行の端では、読みが行の外の隣の字へ掛からない（隣が無いものとして、親文字の外を空ける）。
/// 本文の長さは 600 - 80 = 520 px。字 20 px の `あ` は、1 字下げの 1 行目に 25 字入る。
const LINE_START: f32 = 40.0;
const LINE_END: f32 = 560.0;

#[test]
fn long_reading_at_a_line_start_does_not_hang_over_the_previous_line() {
    both(|v| {
        // 1 字下げの後ろの 25 字に、ルビは入りきらず、2 行目の先頭に来る。
        let body = format!("<p>{}<ruby>漢<rt>{LONG}</rt></ruby>い</p>", "あ".repeat(25));
        let gs = glyphs(&body, "", v);
        let (start, _) = reading_extent(&gs, LONG, v);
        assert!(
            start >= LINE_START - 0.01,
            "読みの始まり {start} (vertical={v})"
        );
        // 親文字の前は、読みの余りの半分が空いている。
        let half = (reading_len(&gs, v) - FONT) / 2.0;
        assert!(
            close(along(find(&gs, '漢'), v), LINE_START + half),
            "親文字 {} (vertical={v})",
            along(find(&gs, '漢'), v)
        );
    });
}

#[test]
fn long_reading_at_a_line_end_does_not_hang_over_the_next_line() {
    both(|v| {
        // 1 字下げの後ろの 23 字に、隣のかなに掛ける形のルビがちょうど入り、次のかなは入らない。
        let body = format!("<p>{}<ruby>漢<rt>{LONG}</rt></ruby>い</p>", "あ".repeat(23));
        let gs = glyphs(&body, "", v);
        let (_, end) = reading_extent(&gs, LONG, v);
        assert!(end <= LINE_END + 0.01, "読みの終わり {end} (vertical={v})");
    });
}

#[test]
fn long_reading_still_hangs_over_kana_inside_the_line() {
    both(|v| {
        // 行の端でなければ、今までどおり隣のかなに掛かる。
        let body = format!("<p>あ<ruby>漢<rt>{LONG}</rt></ruby>い</p>");
        let gs = glyphs(&body, "", v);
        let half = (reading_len(&gs, v) - FONT) / 2.0;
        let hang = half.min(FONT / 2.0);
        let before = along(find(&gs, '漢'), v) - along(find(&gs, 'あ'), v);
        assert!(close(before, FONT + half - hang), "{before} (vertical={v})");
    });
}

#[test]
fn long_reading_at_a_line_end_stays_when_the_freed_space_fits() {
    both(|v| {
        // 次のかな（大きい字）が入らない行末でも、掛けていた分を空けて入るなら、ルビは行に残る。
        let body = format!(
            "<p>{}<ruby>漢<rt>{LONG}</rt></ruby><span style=\"font-size:50px\">い</span></p>",
            "あ".repeat(22)
        );
        let gs = glyphs(&body, "", v);
        let line_of = |g: &GlyphPlacement| if v { g.x } else { g.y };
        assert_eq!(
            line_of(find(&gs, '漢')),
            line_of(find(&gs, 'あ')),
            "vertical={v}"
        );
        assert_ne!(
            line_of(find(&gs, 'い')),
            line_of(find(&gs, 'あ')),
            "vertical={v}"
        );
        let (_, end) = reading_extent(&gs, LONG, v);
        assert!(end <= LINE_END + 0.01, "読みの終わり {end} (vertical={v})");
        // 親文字の後ろは、読みの余りの半分が空いている（次の字に掛けない）。
        let half = (reading_len(&gs, v) - FONT) / 2.0;
        let base_end = along(find(&gs, '漢'), v) + FONT;
        assert!(end <= base_end + half + 0.01, "{end} {base_end} {half}");
    });
}
