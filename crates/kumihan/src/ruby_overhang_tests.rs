//! 親文字より長いルビが、重ならずに親文字の前後を空けることのテスト。
//! かなと約物には掛けてよく、漢字と隣のルビには掛けない。

use crate::book::{Book, Chapter};
use crate::display::{DisplayItem, GlyphPlacement};
use crate::{Engine, LayoutSettings};

const FONT: f32 = 20.0;

/// `body` を組み、1 ページ目の字を並びの順に返す。
fn glyphs(body: &str, css: &str, vertical: bool) -> Vec<GlyphPlacement> {
    let book = Book {
        chapters: vec![Chapter {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>"),
            linear: true,
            ..Default::default()
        }],
        vertical,
        css: css.to_string(),
        ..Default::default()
    };
    let settings = LayoutSettings {
        page_width: 600.0,
        page_height: 600.0,
        margin: 40.0,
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
        let gs = glyphs(&format!("<p>亜<ruby>漢<rt>{LONG}</rt></ruby>字</p>"), "", v);
        let half = (reading_len(&gs, v) - FONT) / 2.0;
        assert!(half > 0.0);
        let before = along(find(&gs, '漢'), v) - along(find(&gs, '亜'), v);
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

#[test]
fn neighbouring_long_readings_do_not_overlap() {
    both(|v| {
        let gs = glyphs(
            "<p><ruby>漢<rt>さしすせそ</rt></ruby><ruby>字<rt>なにぬねの</rt></ruby></p>",
            "",
            v,
        );
        let (_, first_end) = reading_extent(&gs, "さしすせそ", v);
        let (second_start, _) = reading_extent(&gs, "なにぬねの", v);
        assert!(
            first_end <= second_start + 0.01,
            "{first_end} > {second_start} (vertical={v})"
        );
    });
}

#[test]
fn short_reading_does_not_change_the_advance() {
    both(|v| {
        let gs = glyphs("<p>亜<ruby>漢<rt>か</rt></ruby>字</p>", "", v);
        let before = along(find(&gs, '漢'), v) - along(find(&gs, '亜'), v);
        let after = along(find(&gs, '字'), v) - along(find(&gs, '漢'), v);
        assert!(close(before, FONT) && close(after, FONT), "(vertical={v})");
    });
}
