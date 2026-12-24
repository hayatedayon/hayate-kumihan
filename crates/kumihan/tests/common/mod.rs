//! 細工した入力を使うテストの共通の道具。入力は、テストの中で小さく作る。
#![allow(dead_code)]

use hayate_kumihan::{Book, Engine, LayoutSettings, LayoutWarningKind, Page};
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

// 単体テストと同じファイル。大きさを 2 倍にした時間の比で、2 乗に増えていないことを確かめる。
#[path = "../../src/test_scaling.rs"]
pub mod scaling;

const CONTAINER: &str = r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;

pub struct EpubItem<'a> {
    pub id: &'a str,
    pub href: &'a str,
    pub media: &'a str,
}

/// `OEBPS/` の下に `files` を置いた EPUB のバイト列を作る。
/// `items` が manifest、`spine` が読む順（id）。
pub fn epub_bytes(
    title: &str,
    items: &[EpubItem],
    spine: &[&str],
    files: &[(&str, Vec<u8>)],
) -> Vec<u8> {
    let manifest: String = items
        .iter()
        .map(|i| {
            format!(
                r#"<item id="{}" href="{}" media-type="{}"/>"#,
                i.id, i.href, i.media
            )
        })
        .collect();
    let spine: String = spine
        .iter()
        .map(|id| format!(r#"<itemref idref="{id}"/>"#))
        .collect();
    let opf = format!(
        r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">x</dc:identifier><dc:title>{title}</dc:title><dc:language>ja</dc:language></metadata><manifest>{manifest}</manifest><spine>{spine}</spine></package>"#
    );
    let mut buf = Vec::new();
    {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        let deflated = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        zip.start_file("mimetype", stored).unwrap();
        zip.write_all(b"application/epub+zip").unwrap();
        zip.start_file("META-INF/container.xml", deflated).unwrap();
        zip.write_all(CONTAINER.as_bytes()).unwrap();
        zip.start_file("OEBPS/content.opf", deflated).unwrap();
        zip.write_all(opf.as_bytes()).unwrap();
        for (name, data) in files {
            zip.start_file(format!("OEBPS/{name}"), deflated).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }
    buf
}

pub fn xhtml(head: &str, body: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><head><title>t</title>{head}</head><body>{body}</body></html>"#
    )
}

/// 章 1 つだけの EPUB。
pub fn single_chapter_epub(title: &str, head: &str, body: &str) -> Vec<u8> {
    epub_bytes(
        title,
        &[EpubItem {
            id: "c1",
            href: "c1.xhtml",
            media: "application/xhtml+xml",
        }],
        &["c1"],
        &[("c1.xhtml", xhtml(head, body).into_bytes())],
    )
}

/// 一時ファイルに書き、終わったら消す。
pub struct TempBook(pub PathBuf);

impl TempBook {
    pub fn new(tag: &str, ext: &str, bytes: &[u8]) -> TempBook {
        let path =
            std::env::temp_dir().join(format!("hayate-hostile-{}-{tag}.{ext}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        TempBook(path)
    }
}

impl Drop for TempBook {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// 1 冊を開いて組む。開けないときは `Err` の文字列を返す。
pub fn open_and_layout(
    tag: &str,
    ext: &str,
    bytes: &[u8],
    settings: &LayoutSettings,
) -> (Result<Book, String>, Vec<Page>, Vec<String>, Duration) {
    let file = TempBook::new(tag, ext, bytes);
    let engine = Engine::builder().max_layout_threads(1).build();
    let start = Instant::now();
    match hayate_kumihan::open(&file.0) {
        Ok(book) => {
            let laid = engine
                .session(book.clone())
                .and_then(|mut session| session.layout(settings));
            let (pages, errors) = match laid {
                Ok(layout) => {
                    // 章の組版が落ちた知らせだけを「エラー」として返す（上限の知らせは数えない）。
                    let failed = layout
                        .warnings
                        .into_iter()
                        .filter(|w| w.kind == LayoutWarningKind::ChapterFailed)
                        .map(|w| w.message)
                        .collect();
                    (layout.pages, failed)
                }
                Err(e) => (Vec::new(), vec![e.to_string()]),
            };
            (Ok(book), pages, errors, start.elapsed())
        }
        Err(e) => (Err(e.to_string()), Vec::new(), Vec::new(), start.elapsed()),
    }
}

pub fn small_settings() -> LayoutSettings {
    let mut settings = LayoutSettings::default();
    settings.page_width = 400.0;
    settings.page_height = 600.0;
    settings.margin = Some(40.0);
    settings.font_size = 28.0;
    settings
}

/// 7z を最小の形で作る：LZMA2 の「無圧縮の塊」を 1 つだけ持つ 1 ファイルのアーカイブ。
/// `dict_prop` は LZMA2 の辞書の大きさの印（40 で 4 GiB 近く、18 で 2 MiB）。
/// 展開器が辞書を確保するかどうかを、データを展開せずに確かめるために使う。
pub fn sevenz_with_lzma2_dictionary(file_name: &str, payload: &[u8], dict_prop: u8) -> Vec<u8> {
    assert!(payload.len() < 0x80 - 5 && file_name.len() < 0x20);
    let crc = |bytes: &[u8]| {
        let mut c = flate2::Crc::new();
        c.update(bytes);
        c.sum()
    };
    // LZMA2 の塊：0x01 は辞書をリセットする無圧縮の塊、続く 2 バイトは大きさ-1。
    let mut packed = vec![0x01, 0x00, (payload.len() - 1) as u8];
    packed.extend_from_slice(payload);
    packed.push(0x00);
    let mut name_utf16: Vec<u8> = file_name
        .encode_utf16()
        .flat_map(|u| u.to_le_bytes())
        .collect();
    name_utf16.extend_from_slice(&[0, 0]);
    let mut header = vec![
        0x01, // Header
        0x04, // MainStreamsInfo
        0x06,
        0x00,
        0x01,
        0x09,
        packed.len() as u8,
        0x00, // PackInfo
        0x07,
        0x0B,
        0x01,
        0x00, // UnpackInfo / Folder / 1 folder / not external
        0x01,
        0x21,
        0x21,
        0x01,
        dict_prop, // 1 coder: LZMA2, 1 byte of properties
        0x0C,
        payload.len() as u8, // 展開後の大きさ
        0x00,                // End (UnpackInfo)
        0x08,
        0x00, // SubStreamsInfo（1 つの folder に 1 つの流れ）/ End
        0x00, // End (StreamsInfo)
        0x05,
        0x01, // FilesInfo / 1 file
        0x11,
        (name_utf16.len() + 1) as u8,
        0x00, // kName / size / not external
    ];
    header.extend_from_slice(&name_utf16);
    header.extend_from_slice(&[0x00, 0x00]); // End (FilesInfo) / End (Header)
    let mut start = Vec::new();
    start.extend_from_slice(&(packed.len() as u64).to_le_bytes());
    start.extend_from_slice(&(header.len() as u64).to_le_bytes());
    start.extend_from_slice(&crc(&header).to_le_bytes());
    let mut out = vec![b'7', b'z', 0xBC, 0xAF, 0x27, 0x1C, 0x00, 0x04];
    out.extend_from_slice(&crc(&start).to_le_bytes());
    out.extend_from_slice(&start);
    out.extend_from_slice(&packed);
    out.extend_from_slice(&header);
    out
}

/// 1 ファイルずつ名前と中身を持つ ZIP を作る（EPUB でない素の ZIP）。
pub fn zip_bytes(entries: &[(&str, Vec<u8>)], deflate: bool) -> Vec<u8> {
    let mut buf = Vec::new();
    {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
        let opts = zip::write::SimpleFileOptions::default().compression_method(if deflate {
            zip::CompressionMethod::Deflated
        } else {
            zip::CompressionMethod::Stored
        });
        for (name, data) in entries {
            zip.start_file(*name, opts).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }
    buf
}

/// 中央ディレクトリの、圧縮後と展開後の大きさの申告を `size` に書き換える
/// （実際のデータは小さいまま。申告を信用する読み方を確かめるため）。
pub fn set_declared_sizes(zip: &mut [u8], size: u32) {
    let mut at = 0;
    while at + 46 <= zip.len() {
        if zip[at..at + 4] == [0x50, 0x4b, 0x01, 0x02] {
            zip[at + 20..at + 24].copy_from_slice(&size.to_le_bytes());
            zip[at + 24..at + 28].copy_from_slice(&size.to_le_bytes());
            let name_len = u16::from_le_bytes([zip[at + 28], zip[at + 29]]) as usize;
            let extra_len = u16::from_le_bytes([zip[at + 30], zip[at + 31]]) as usize;
            let comment_len = u16::from_le_bytes([zip[at + 32], zip[at + 33]]) as usize;
            at += 46 + name_len + extra_len + comment_len;
        } else {
            at += 1;
        }
    }
}

/// 幅 × 高さの 1 ビット灰色 PNG（全面が黒）。ファイルは小さく、復号すると 4 バイト/画素になる。
pub fn png_gray1(width: u32, height: u32) -> Vec<u8> {
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let mut crc = flate2::Crc::new();
        crc.update(kind);
        crc.update(data);
        out.extend_from_slice(&crc.sum().to_be_bytes());
    }
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[1, 0, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    let row = vec![0u8; 1 + (width as usize).div_ceil(8)];
    let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    for _ in 0..height {
        enc.write_all(&row).unwrap();
    }
    chunk(&mut out, b"IDAT", &enc.finish().unwrap());
    chunk(&mut out, b"IEND", &[]);
    out
}
