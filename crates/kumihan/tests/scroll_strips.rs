//! スクロール表示で帯をつないだ後、後ろの帯の中身が前の帯の中身に重ならないこと。
#![cfg(feature = "epub")]

mod items;
use items::{flat, Flat};
mod common;

use common::{epub_bytes, png_gray1, xhtml, EpubItem};
use hayate_kumihan::{
    formats::Format, CharOffset, Engine, LayoutSettings, OpenOptions, Page, Rect, ScrollMode,
    WritingMode,
};

const SERIF: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);

const WIDTH: f32 = 400.0;
const HEIGHT: f32 = 300.0;

fn scroll(body: &str, vertical: bool, mode: ScrollMode, margin: f32) -> Page {
    scroll_on(body, vertical, mode, margin, [WIDTH, HEIGHT])
}

fn scroll_on(
    body: &str,
    vertical: bool,
    mode: ScrollMode,
    margin: f32,
    [width, height]: [f32; 2],
) -> Page {
    let css = "p, div, table { margin: 0 } img { width: 100px; height: 100px }";
    let head = format!("<style>{css}</style>");
    let bytes = epub_bytes(
        "t",
        &[
            EpubItem {
                id: "c1",
                href: "c1.xhtml",
                media: "application/xhtml+xml",
            },
            EpubItem {
                id: "p",
                href: "p.png",
                media: "image/png",
            },
        ],
        &["c1"],
        &[
            ("c1.xhtml", xhtml(&head, body).into_bytes()),
            ("p.png", png_gray1(100, 100)),
        ],
    );
    let book = OpenOptions::default()
        .open_bytes(&bytes, Format::Epub)
        .unwrap();
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(SERIF).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    settings.page_width = width;
    settings.page_height = height;
    settings.margin = Some(margin);
    settings.writing_mode = Some(if vertical {
        WritingMode::Vertical
    } else {
        WritingMode::Horizontal
    });
    let mut session = engine.session(book).unwrap();
    session
        .layout_chapter_scroll(0, &settings, mode)
        .unwrap()
        .page
}

/// 描く中身の矩形を、本文の字の番号で前後に分ける。
fn boxes(page: &Page) -> Vec<(Option<CharOffset>, Rect)> {
    flat(page)
        .into_iter()
        .filter_map(|item| match item {
            Flat::Glyph(g) => Some((Some(g.text_range().start()), g.cell())),
            Flat::Image(image) => Some((None, image.rect())),
            _ => None,
        })
        .collect()
}

/// 流れの方向の、矩形の始まりと終わり。縦の流しは右から左へ進む。
fn along(rect: Rect, turned: bool) -> (f32, f32) {
    if turned {
        (-(rect.x + rect.width), -rect.x)
    } else {
        (rect.y, rect.y + rect.height)
    }
}

/// `split` 字目より前の本文、後の本文、画像の矩形が互いに重ならないことを確かめる。
/// 流しのスクロールでは、後の本文が前の本文より流れの先にあることも確かめる。
fn assert_apart(page: &Page, split: usize, flow: bool, turned: bool, label: &str) {
    let all = boxes(page);
    let part = |at: Option<CharOffset>| at.map(|at| at.get() < split);
    for (i, &(a, r)) in all.iter().enumerate() {
        for &(b, q) in &all[i + 1..] {
            if part(a) == part(b) {
                continue;
            }
            let w = (r.x + r.width).min(q.x + q.width) - r.x.max(q.x);
            let h = (r.y + r.height).min(q.y + q.height) - r.y.max(q.y);
            assert!(
                w <= 0.5 || h <= 0.5,
                "{label}: {a:?} {r:?} over {b:?} {q:?}"
            );
        }
    }
    let ends = |before: bool| {
        all.iter()
            .filter(move |(at, _)| part(*at) == Some(before))
            .map(|&(_, r)| along(r, turned))
    };
    let end = ends(true).map(|e| e.1).fold(f32::NEG_INFINITY, f32::max);
    let start = ends(false).map(|e| e.0).fold(f32::INFINITY, f32::min);
    assert!(
        end.is_finite() && start.is_finite(),
        "{label}: {end} {start}"
    );
    if flow {
        assert!(start >= end - 0.5, "{label}: {end} then {start}");
    }
}

const LINE: &str = "あいうえおかきくけこ";

#[test]
fn a_forced_break_does_not_lay_the_next_strip_over_the_last_one() {
    let long = LINE.repeat(40);
    let split = long.chars().count();
    let brk = "style=\"break-before: page\"";
    let cases = [
        (
            "text",
            format!("<p>{long}</p>"),
            format!("<p {brk}>{long}</p>"),
        ),
        (
            "image",
            format!("<p>{long}</p><div><img src=\"p.png\"/></div>"),
            format!("<p {brk}>{long}</p>"),
        ),
        (
            "table",
            format!("<p>{long}</p>"),
            format!("<table {brk}><tr><td>{long}</td></tr></table>"),
        ),
    ];
    for (name, first, second) in &cases {
        let body = format!("{first}{second}");
        for vertical in [false, true] {
            for mode in [ScrollMode::Flow, ScrollMode::Stacked] {
                for margin in [0.0, 20.0] {
                    let page = scroll(&body, vertical, mode, margin);
                    let turned = vertical && mode == ScrollMode::Flow;
                    let label = format!("{name} vertical={vertical} {mode:?} margin={margin}");
                    assert_apart(&page, split, mode == ScrollMode::Flow, turned, &label);
                    let length = if turned { page.width() } else { page.height() };
                    for (_, rect) in boxes(&page) {
                        let end = if turned {
                            rect.x + rect.width
                        } else {
                            rect.y + rect.height
                        };
                        assert!(end <= length - margin + 0.5, "{label}: {end} {length}");
                    }
                }
            }
        }
    }
}

#[test]
fn backgrounds_and_links_of_a_later_strip_stay_with_its_text() {
    let long = LINE.repeat(40);
    let split = long.chars().count();
    let body = format!(
        "<style>body {{ background: #fee }}</style><div style=\"background: #eee; border: 2px solid\"><p>{long}</p>\
         <p style=\"break-before: page\"><a href=\"https://example.com/\">{long}</a></p></div>"
    );
    for vertical in [false, true] {
        for mode in [ScrollMode::Flow, ScrollMode::Stacked] {
            let page = scroll(&body, vertical, mode, 20.0);
            let turned = vertical && mode == ScrollMode::Flow;
            let label = format!("vertical={vertical} {mode:?}");
            assert_apart(&page, split, mode == ScrollMode::Flow, turned, &label);
            // 全長は、中身の量に見合う (帯の長さの 200 万 px にはならない)。
            assert!(
                page.width() < 20_000.0 && page.height() < 20_000.0,
                "{label}"
            );
            for link in page.links() {
                let rect = link.rect();
                // リンクの矩形は、後の帯の本文の字に重なる。
                assert!(
                    boxes(&page).iter().any(|&(at, r)| {
                        at.is_some_and(|at| at.get() >= split)
                            && r.x < rect.x + rect.width
                            && rect.x < r.x + r.width
                            && r.y < rect.y + rect.height
                            && rect.y < r.y + r.height
                    }),
                    "{label}: {rect:?}"
                );
            }
        }
    }
}

#[test]
fn a_chapter_longer_than_one_strip_keeps_its_line_pitch() {
    // 帯の長い軸は 200 万 px。600 px の字を 1 行に 1 字ずつ 3,000 行置くと、2 本の帯になる。
    let body = format!(
        "<p style=\"font-size: 600px; margin: 0; text-indent: 0\">{}</p>",
        "あ".repeat(3000)
    );
    for vertical in [false, true] {
        let page = scroll_on(&body, vertical, ScrollMode::Flow, 0.0, [600.0, 600.0]);
        let starts: Vec<f32> = boxes(&page)
            .iter()
            .map(|&(_, rect)| along(rect, vertical).0)
            .collect();
        assert_eq!(starts.len(), 3000);
        let first = starts[1] - starts[0];
        assert!(first >= 600.0, "vertical={vertical}: {first}");
        for (i, pair) in starts.windows(2).enumerate() {
            let pitch = pair[1] - pair[0];
            assert!(
                (pitch - first).abs() < 1.0,
                "vertical={vertical} line {i}: {pitch}"
            );
        }
        let length = if vertical {
            page.width()
        } else {
            page.height()
        };
        assert!(
            (length - 3000.0 * first).abs() < first,
            "vertical={vertical}: {length}"
        );
        // 行も帯と一緒に動く。1 行に 1 字なので、行 i の箱に字 i が入る。
        assert_eq!(page.lines().len(), 3000);
        for (i, (line, (_, cell))) in page.lines().iter().zip(boxes(&page)).enumerate() {
            let rect = line.rect();
            let (x, y) = (cell.x + cell.width / 2.0, cell.y + cell.height / 2.0);
            assert!(
                (rect.x..=rect.x + rect.width).contains(&x)
                    && (rect.y..=rect.y + rect.height).contains(&y),
                "vertical={vertical} line {i}: {rect:?} {cell:?}"
            );
        }
    }
}
