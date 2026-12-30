//! Follow a recorded narration (EPUB media overlays): highlight the sentence
//! being spoken, seek by tapping a sentence, and read the audio out of the
//! book. Playing the sound is up to the application.
//!
//! `cargo run -p hayate-kumihan-render-tiny-skia --example narration -- [book] [--font file] [--out folder]`

pub mod sample;

use std::io::Read as _;
use std::path::{Path, PathBuf};

use hayate_kumihan::{Color, Highlight};
use hayate_kumihan_render_tiny_skia::Renderer;
use sample::{Args, Result};

pub fn run(args: &Args) -> Result<()> {
    let (engine, settings) = args.engine()?;
    let book = match &args.book {
        Some(_) => args.open()?,
        // Opened by its path: `open_resource` reads the file again, so it
        // does not work on a book opened from bytes.
        None => hayate_kumihan::open(narrated_book(&args.out)?)?,
    };
    let mut session = engine.session(book)?;
    let chapter_index = session
        .book()
        .media_overlays()
        .iter()
        .find_map(|overlay| overlay.chapter_index)
        .ok_or("the book has no narration")?;
    let pages = session.layout_chapter(chapter_index, &settings)?.pages;
    println!(
        "{} ms of narration",
        session.book().overlay_total_duration_ms()
    );

    // While the sound plays, ask where the voice is at the current time.
    let mut renderer = Renderer::new();
    let mut last = None;
    for (i, time_ms) in [500, 3500].into_iter().enumerate() {
        let chapter = session.book().chapter(chapter_index).ok_or("no chapter")?;
        let at = chapter
            .overlay_position_at(time_ms)?
            .ok_or("no clip at this time")?;
        // A clip marks an element. Highlight the sentence that starts there.
        let sentence = session
            .book()
            .sentence_range_at(at.position)?
            .ok_or("no sentence")?;
        let index = at.position.page_in(&pages).ok_or("no page")?;
        let mut page = pages[index].clone();
        page.apply_highlights(&[Highlight::new(sentence, Color::rgba(255, 220, 0, 110))]);
        println!(
            "{time_ms} ms: clip {} of {}, {} ms in, page {}",
            at.clip_index + 1,
            at.audio_href,
            at.clip_elapsed_ms,
            index + 1
        );
        args.save(&mut renderer, &page, &format!("narration-{}.png", i + 1))?;
        last = Some(at);
    }
    let last = last.ok_or("no clip")?;

    // Tap a sentence to play from there: the position gives the time to seek to.
    if let Some(time_ms) = session.book().overlay_time_for_offset(last.position)? {
        println!("seek to {time_ms} ms");
    }

    // The audio comes out of the book as a stream; hand it to a player.
    let mut audio = session.book().open_resource(&last.audio_href)?;
    let mut bytes = Vec::new();
    audio.read_to_end(&mut bytes)?;
    println!(
        "{}: {} bytes, {}",
        last.audio_href,
        bytes.len(),
        audio.media_type().unwrap_or("unknown type")
    );
    Ok(())
}

const PACKAGE: &str = r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">urn:example:narration</dc:identifier><dc:title>Narration sample</dc:title><dc:language>ja</dc:language></metadata><manifest><item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/><item id="c1" href="c1.xhtml" media-type="application/xhtml+xml" media-overlay="o1"/><item id="o1" href="c1.smil" media-type="application/smil+xml"/><item id="a1" href="c1.mp3" media-type="audio/mpeg"/></manifest><spine><itemref idref="c1"/></spine></package>"#;

const CONTAINER: &str = r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="book.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;

const NAV: &str = r#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><head><title>toc</title></head><body><nav epub:type="toc"><ol><li><a href="c1.xhtml">朝</a></li></ol></nav></body></html>"#;

const CHAPTER: &str = r#"<html xmlns="http://www.w3.org/1999/xhtml" xml:lang="ja"><head><title>t</title></head><body><p id="s1">朝の空に鳥が来た。</p><p id="s2">長く鳴いてから、山へ行った。</p></body></html>"#;

const SMIL: &str = r#"<smil xmlns="http://www.w3.org/ns/SMIL" version="3.0"><body><par><text src="c1.xhtml#s1"/><audio src="c1.mp3" clipBegin="0s" clipEnd="3s"/></par><par><text src="c1.xhtml#s2"/><audio src="c1.mp3" clipBegin="3s" clipEnd="7s"/></par></body></smil>"#;

/// Write a short book with a narration. The audio file holds placeholder
/// bytes, not real sound.
fn narrated_book(out: &Path) -> Result<PathBuf> {
    let files: [(&str, Vec<u8>); 7] = [
        ("mimetype", b"application/epub+zip".to_vec()),
        ("META-INF/container.xml", CONTAINER.into()),
        ("book.opf", PACKAGE.into()),
        ("nav.xhtml", NAV.into()),
        ("c1.xhtml", CHAPTER.into()),
        ("c1.smil", SMIL.into()),
        ("c1.mp3", vec![0; 4096]),
    ];
    std::fs::create_dir_all(out)?;
    let path = out.join("narration.epub");
    std::fs::write(&path, sample::zip_epub(&files)?)?;
    Ok(path)
}

fn main() -> Result<()> {
    run(&Args::from_env()?)
}
