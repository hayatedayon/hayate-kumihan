//! 固定レイアウトの本を、見開きと幅合わせで表示する。
//!
//! `cargo run -p hayate-kumihan-render-tiny-skia --example fixed_layout -- [本] [--font 字体] [--out 書き出し先]`

pub mod sample;

use hayate_kumihan::fixed_layout::{
    fixed_layout_scroll_placements, fixed_layout_spread_page, fixed_layout_spreads_with_options,
    fixed_layout_width_placement, FixedSpreadOptions,
};
use hayate_kumihan::{open_bytes, Format};
use hayate_kumihan_render_tiny_skia::Renderer;
use sample::{Args, Result};

/// 表示する画面の大きさ。
const WIDTH: f32 = 800.0;
const HEIGHT: f32 = 600.0;

pub fn run(args: &Args) -> Result<()> {
    let (engine, settings) = args.engine()?;
    let book = match &args.book {
        Some(_) => args.open()?,
        None => open_bytes(&epub()?, Format::Epub)?,
    };
    if !book.is_fixed_layout() {
        println!("not a fixed-layout book");
        return Ok(());
    }
    for page in book.fixed_layout_pages() {
        println!("{} {:?}x{:?}", page.href, page.width, page.height);
    }
    let mut session = engine.session(book)?;
    let mut renderer = Renderer::new();

    // 見開き。表紙は 1 枚で出す。
    let options = FixedSpreadOptions::default().with_cover_alone(true);
    let spreads = fixed_layout_spreads_with_options(session.book(), WIDTH, HEIGHT, &options);
    println!("{} spreads", spreads.len());
    let first = spreads.first().ok_or("the book has no page")?;
    // 画像だけのページは、組版なしで作れる。
    let drawn = fixed_layout_spread_page(session.book(), first, WIDTH, HEIGHT)?;
    args.save(&mut renderer, &drawn.page, "spread.png")?;
    // 字を持つページは、セッションで組む。
    let second = spreads.get(1).unwrap_or(first);
    let typeset = session.fixed_layout_spread_page_typeset(second, WIDTH, HEIGHT, &settings)?;
    args.save(&mut renderer, &typeset.page, "spread-typeset.png")?;

    // 幅合わせと 1.5 倍、縦に並べて送る表示。
    if let Some(placement) = fixed_layout_width_placement(session.book(), 0, WIDTH, 1.5) {
        println!("page 1 at {:?}, scale {}", placement.rect, placement.scale);
    }
    let column = fixed_layout_scroll_placements(session.book(), WIDTH, 1.0);
    // 読んでいるページは、窓の中ほどの線が当たるページ。
    let middle = HEIGHT * 1.5 + HEIGHT / 2.0;
    let seen = column
        .iter()
        .find(|page| middle < page.rect.y + page.rect.height)
        .or(column.last())
        .map(|page| page.page_index);
    println!("after scrolling: page {:?}", seen.map(|i| i + 1));
    Ok(())
}

/// 3 ページの固定レイアウトの本。1 枚は表紙の絵、残りは字を持つページ。
fn epub() -> Result<Vec<u8>> {
    let container = r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="book.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
    let opf = r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">urn:example:fixed</dc:identifier><dc:title>見本の絵本</dc:title><dc:language>ja</dc:language><meta property="rendition:layout">pre-paginated</meta></metadata><manifest><item id="art" href="art.png" media-type="image/png"/><item id="p1" href="p1.xhtml" media-type="application/xhtml+xml"/><item id="p2" href="p2.xhtml" media-type="application/xhtml+xml"/><item id="p3" href="p3.xhtml" media-type="application/xhtml+xml"/></manifest><spine page-progression-direction="rtl"><itemref idref="p1"/><itemref idref="p2"/><itemref idref="p3"/></spine></package>"#;
    let page = |body: &str| {
        format!(
            r#"<html xmlns="http://www.w3.org/1999/xhtml" xml:lang="ja"><head><title>t</title><meta name="viewport" content="width=600, height=800"/></head><body style="margin: 0">{body}</body></html>"#
        )
        .into_bytes()
    };
    let mut art = tiny_skia::Pixmap::new(60, 80).ok_or("no pixmap")?;
    art.fill(tiny_skia::Color::from_rgba8(40, 110, 90, 255));
    let files: [(&str, Vec<u8>); 7] = [
        ("mimetype", b"application/epub+zip".to_vec()),
        ("META-INF/container.xml", container.into()),
        ("book.opf", opf.into()),
        ("art.png", art.encode_png()?),
        (
            "p1.xhtml",
            page(r#"<img src="art.png" style="width: 600px; height: 800px"/>"#),
        ),
        (
            "p2.xhtml",
            page(r#"<p style="font-size: 48px; margin: 60px">朝の空。</p>"#),
        ),
        (
            "p3.xhtml",
            page(r#"<p style="font-size: 48px; margin: 60px">夕の山。</p>"#),
        ),
    ];
    sample::zip_epub(&files)
}

fn main() -> Result<()> {
    run(&Args::from_env()?)
}
