//! 1 行に入らない長い欧文の語（URL やハッシュ）は、紙の外へ出さない。URL は `/` の後で折り返し、
//! 切れる所の無い語は字の間で分ける。
#![cfg(feature = "epub")]

mod common;

use common::{epub_bytes, png_gray1, xhtml, EpubItem};
use hayate_kumihan::{
    formats::Format, DisplayItem, Engine, GlyphPlacement, LayoutSettings, OpenOptions, Page,
};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);

const PAGE: f32 = 260.0;

fn lay(body: &str, vertical: bool) -> Vec<Page> {
    let head = if vertical {
        "<style>html{writing-mode:vertical-rl}</style>"
    } else {
        ""
    };
    let bytes = epub_bytes(
        "t",
        &[
            EpubItem {
                id: "c",
                href: "c.xhtml",
                media: "application/xhtml+xml",
            },
            EpubItem {
                id: "f",
                href: "f.png",
                media: "image/png",
            },
        ],
        &["c"],
        &[
            ("c.xhtml", xhtml(head, body).into_bytes()),
            ("f.png", png_gray1(120, 50)),
        ],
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
    settings.page_width = PAGE;
    settings.page_height = PAGE;
    settings.margin = Some(10.0);
    let mut session = engine.session(book).unwrap();
    session.layout(&settings).unwrap().pages
}

fn glyphs(page: &Page) -> impl Iterator<Item = &GlyphPlacement> {
    page.items().iter().filter_map(|i| match i {
        DisplayItem::Glyph(g) => Some(g),
        _ => None,
    })
}

/// 行（縦組みは列）ごとの字。空白は落とす。
fn lines(pages: &[Page], vertical: bool) -> Vec<String> {
    let mut out = Vec::new();
    for page in pages {
        let mut lines: Vec<(i64, Vec<(f32, char)>)> = Vec::new();
        for g in glyphs(page) {
            let cell = g.cell();
            // 縦組みは列の中心、横組みは行の下端。縦中横の数字は列の中で横に並ぶので、近いものは同じ列にする。
            let (key, at) = if vertical {
                (-((cell.x + cell.width / 2.0).round() as i64), cell.y)
            } else {
                ((cell.y + cell.height).round() as i64, cell.x)
            };
            match lines.iter_mut().find(|l| (l.0 - key).abs() < 14) {
                Some(l) => l.1.push((at, g.source_char())),
                None => lines.push((key, vec![(at, g.source_char())])),
            }
        }
        lines.sort_by_key(|l| l.0);
        for (_, mut line) in lines {
            line.sort_by(|a, b| a.0.total_cmp(&b.0));
            out.push(
                line.into_iter()
                    .map(|c| c.1)
                    .filter(|&c| c != ' ')
                    .collect(),
            );
        }
    }
    out
}

fn assert_on_paper(pages: &[Page]) {
    for page in pages {
        for g in glyphs(page) {
            let cell = g.cell();
            assert!(
                cell.x >= 0.0 && cell.x + cell.width <= PAGE + 0.5,
                "x of {:?}: {cell:?}",
                g.source_char()
            );
            assert!(
                cell.y >= 0.0 && cell.y + cell.height <= PAGE + 0.5,
                "y of {:?}: {cell:?}",
                g.source_char()
            );
        }
    }
}

const URL: &str = "https://example.com/a/very/long/path/that/must/be/broken/somewhere.html";

#[test]
fn a_url_breaks_after_a_slash() {
    for vertical in [false, true] {
        let pages = lay(&format!("<p>{URL}</p>"), vertical);
        assert_on_paper(&pages);
        let lines = lines(&pages, vertical);
        assert_eq!(lines.concat(), URL);
        assert!(lines.len() > 1);
        for line in &lines[..lines.len() - 1] {
            assert!(line.ends_with('/'), "{vertical}: {lines:?}");
        }
    }
}

#[test]
fn a_slash_before_a_digit_is_not_a_break() {
    for vertical in [false, true] {
        // 空きの量を変えて、`/` が行の末尾に来る位置を通る。
        for lead in 1..12 {
            let body = format!("<p>{} 2026/12/31 1/2</p>", "あ".repeat(lead));
            let lines = lines(&lay(&body, vertical), vertical);
            assert!(
                lines.iter().any(|l| l.contains("2026/12/31")),
                "{vertical} {lead}: {lines:?}"
            );
            assert!(
                lines.iter().any(|l| l.contains("1/2")),
                "{vertical} {lead}: {lines:?}"
            );
        }
    }
}

#[test]
fn a_word_longer_than_the_line_stays_on_the_paper() {
    let hash = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
    let split = format!("{}<em>{}</em>{}", &hash[..20], &hash[20..40], &hash[40..]);
    for style in ["", "overflow-wrap: normal", "text-align: justify"] {
        for word in [hash, split.as_str()] {
            for vertical in [false, true] {
                let body = format!("<p style=\"{style}\">値は {word} です。</p>");
                let pages = lay(&body, vertical);
                assert_on_paper(&pages);
                let lines = lines(&pages, vertical);
                assert_eq!(lines.concat(), format!("値は{hash}です。"), "{style}");
            }
        }
    }
}

#[test]
fn justification_does_not_open_a_url() {
    let body = format!("<p style=\"text-align: justify\">詳しくは {URL} を読んでください。</p>");
    let pages = lay(&body, false);
    assert_on_paper(&pages);
    for page in &pages {
        let cells: Vec<_> = glyphs(page)
            .filter(|g| g.source_char().is_ascii_graphic())
            .map(|g| g.cell())
            .collect();
        for pair in cells.windows(2) {
            if (pair[0].y - pair[1].y).abs() < 1.0 {
                let gap = pair[1].x - (pair[0].x + pair[0].width);
                assert!(gap.abs() < 0.5, "{gap}: {pair:?}");
            }
        }
    }
}

#[test]
fn a_url_breaks_after_a_slash_only_before_a_letter() {
    // `/` の後ろが閉じ括弧や記号の所は切らない。
    for body in [
        "<p>aaaaaaaaaa/).bbbbbbbbbbbbbbbbbbbb</p>",
        "<p>aaaaaaaaaa/~bbbbbbbbbbbbbbbbbbbb</p>",
    ] {
        for vertical in [false, true] {
            let pages = lay(body, vertical);
            assert_on_paper(&pages);
            let lines = lines(&pages, vertical);
            for line in &lines[1..] {
                assert!(!line.starts_with([')', '.', '~']), "{vertical}: {lines:?}");
            }
        }
    }
}

#[test]
fn a_table_column_counts_the_breaks_after_slashes() {
    // URL の列は、`/` で切った断片の幅があれば足りるので、隣の列に幅が残る。
    let body = "<table style=\"width: 100%; border-spacing: 0\"><tr>\
                <td style=\"padding: 0\">aaaaaa/bbbbbb/cccccc/dddddd</td>\
                <td style=\"padding: 0\">ああああああ</td></tr></table>";
    let lines = lines(&lay(body, false), false);
    assert!(lines.iter().any(|l| l.ends_with("ああ")), "{lines:?}");
}

#[test]
fn a_long_word_fills_lines_of_different_lengths() {
    // 回り込みの画像の横の行は短い。その下の行は、行の長さまで詰まる。
    let word = "a".repeat(120);
    let body = format!(
        "<div><img style=\"float: left\" src=\"f.png\" alt=\"\"/></div>\
         <p style=\"text-indent: 0\">{word}</p>"
    );
    let lines: Vec<String> = lines(&lay(&body, false), false)
        .iter()
        .map(|l| l.chars().filter(|&c| c == 'a').collect::<String>())
        .filter(|l| !l.is_empty())
        .collect();
    assert_eq!(lines.concat(), word);
    let longest = lines.iter().map(String::len).max().unwrap_or(0);
    assert!(lines[0].len() < longest, "{lines:?}");
    // 回り込みの無い段落の行と同じだけ入る。
    let plain = self::lines(
        &lay(&format!("<p style=\"text-indent: 0\">{word}</p>"), false),
        false,
    );
    assert_eq!(longest, plain[0].len(), "{lines:?}");
    let first_full = lines.iter().position(|l| l.len() == longest).unwrap();
    for line in &lines[first_full..lines.len() - 1] {
        assert_eq!(line.len(), longest, "{lines:?}");
    }
}
