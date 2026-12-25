//! `wasm32-unknown-unknown` で実際に本を開いて組み、描くための小さいモジュール。
//! `tools/wasm-smoke.mjs` が読み込んで呼ぶ。
//!
//! 字体はリポジトリのテスト用の物を埋め込み、本（EPUB）はこの中で組み立てる。

use std::io::Write as _;
use std::sync::Mutex;

use hayate_kumihan::{open_bytes, Engine, Format, LayoutSettings};
use hayate_kumihan_render_tiny_skia::{RenderOptions, Renderer};

static MESSAGE: Mutex<String> = Mutex::new(String::new());

/// The start of the message of the last [`run`].
#[no_mangle]
pub extern "C" fn message_ptr() -> *const u8 {
    MESSAGE.lock().map_or(std::ptr::null(), |m| m.as_ptr())
}

/// The length in bytes of the message of the last [`run`].
#[no_mangle]
pub extern "C" fn message_len() -> usize {
    MESSAGE.lock().map_or(0, |m| m.len())
}

fn set_message(text: String) {
    if let Ok(mut message) = MESSAGE.lock() {
        *message = text;
    }
}

/// Opens a book, lays it out with at most `threads` threads (0 leaves the
/// default) and draws every page. Returns 1 when the text and the three
/// pictures were drawn.
#[no_mangle]
pub extern "C" fn run(threads: usize) -> u32 {
    std::panic::set_hook(Box::new(|info| set_message(format!("panic: {info}"))));
    match smoke(threads) {
        Ok(message) => {
            set_message(message);
            1
        }
        Err(message) => {
            set_message(message.to_string());
            0
        }
    }
}

/// 章の数。並列の組版が使うスレッドは章の数までなので、2 つより多くする。
const CHAPTERS: usize = 8;

/// 描いた画素のうち、色がほぼ同じ画素の数を調べる 4 色。順に、本文の黒、PNG の赤、章の中の SVG の緑、
/// SVG のファイルの青。
const COLOURS: [(&str, [u8; 3]); 4] = [
    ("text", [0, 0, 0]),
    ("png", [220, 0, 0]),
    ("inline svg", [0, 160, 0]),
    ("svg file", [0, 0, 220]),
];

fn smoke(threads: usize) -> Result<String, Box<dyn std::error::Error>> {
    let mut builder = Engine::builder().system_fonts(false);
    if threads > 0 {
        builder = builder.max_layout_threads(threads);
    }
    let mut engine = builder.build();
    engine.load_user_font_bytes(include_bytes!(
        "../../kumihan/tests/fonts/HayateTestSerif.ttf"
    ))?;
    let book = open_bytes(&epub()?, Format::Epub)?;
    let mut session = engine.session(book)?;
    let layout = session.layout(&LayoutSettings::default())?;
    let mut renderer = Renderer::new();
    let mut counts = [0usize; COLOURS.len()];
    for page in &layout.pages {
        let drawn = renderer.render(page, &RenderOptions::new(1.0))?;
        for pixel in drawn.pixmap().data().as_chunks::<4>().0 {
            for (count, (_, colour)) in counts.iter_mut().zip(COLOURS) {
                if pixel[..3]
                    .iter()
                    .zip(colour)
                    .all(|(&a, b)| a.abs_diff(b) < 40)
                    && pixel[3] == 255
                {
                    *count += 1;
                }
            }
        }
    }
    let summary = COLOURS
        .iter()
        .zip(counts)
        .map(|((name, _), count)| format!("{name}={count}"))
        .collect::<Vec<_>>()
        .join(" ");
    let message = format!(
        "pages={} warnings={} {summary}",
        layout.pages.len(),
        layout.warnings.len()
    );
    if layout.pages.len() < CHAPTERS || counts.iter().any(|&count| count < 100) {
        return Err(message.into());
    }
    Ok(message)
}

/// 縦書きの短い章を並べた EPUB。1 章目に、PNG、章の中の SVG、SVG のファイルを置く。
fn epub() -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut red = tiny_skia::Pixmap::new(40, 40).ok_or("no pixmap")?;
    red.fill(tiny_skia::Color::from_rgba8(220, 0, 0, 255));
    let mut manifest = String::from(
        r#"<item id="png" href="red.png" media-type="image/png"/><item id="svg" href="blue.svg" media-type="image/svg+xml"/><item id="css" href="book.css" media-type="text/css"/>"#,
    );
    let mut spine = String::new();
    let mut files: Vec<(String, Vec<u8>)> = vec![
        ("red.png".into(), red.encode_png()?),
        (
            "blue.svg".into(),
            br##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect width="40" height="40" fill="#0000dc"/></svg>"##.to_vec(),
        ),
        (
            "book.css".into(),
            b"html { writing-mode: vertical-rl; color: #000000; }".to_vec(),
        ),
    ];
    for i in 0..CHAPTERS {
        let pictures = if i == 0 {
            r##"<p><img src="red.png" alt=""/></p><p><svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect width="40" height="40" fill="#00a000"/></svg></p><p><img src="blue.svg" alt=""/></p>"##
        } else {
            ""
        };
        // 並列に組むのは、本文の合計が 16 KiB 以上の本。
        let body = "<p>あいうえお、かきくけこ。</p>".repeat(100);
        files.push((
            format!("c{i}.xhtml"),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml" xml:lang="ja"><head><title>t</title><link rel="stylesheet" href="book.css"/></head><body>{body}{pictures}</body></html>"#
            )
            .into_bytes(),
        ));
        manifest.push_str(&format!(
            r#"<item id="c{i}" href="c{i}.xhtml" media-type="application/xhtml+xml"/>"#
        ));
        spine.push_str(&format!(r#"<itemref idref="c{i}"/>"#));
    }
    files.push((
        "book.opf".into(),
        format!(
            r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">smoke</dc:identifier><dc:title>t</dc:title><dc:language>ja</dc:language></metadata><manifest>{manifest}</manifest><spine>{spine}</spine></package>"#
        )
        .into_bytes(),
    ));

    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("mimetype", stored)?;
    zip.write_all(b"application/epub+zip")?;
    zip.start_file("META-INF/container.xml", stored)?;
    zip.write_all(br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="book.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#)?;
    for (name, bytes) in files {
        zip.start_file(name, stored)?;
        zip.write_all(&bytes)?;
    }
    Ok(zip.finish()?.into_inner())
}
