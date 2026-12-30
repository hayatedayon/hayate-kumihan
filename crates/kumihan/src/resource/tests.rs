use std::io::{Cursor, Read, Seek, SeekFrom, Write};

use crate::formats::Format;
use crate::{open, open_bytes, open_reader, Book, CancelToken, ErrorKind};

const CONTAINER: &str = r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="p.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;

const SMIL: &str = r#"<smil xmlns="http://www.w3.org/ns/SMIL" version="3.0"><body>
<par><text src="c.xhtml#a"/><audio src="a.mp3"/></par>
<par><text src="c.xhtml#a"/><audio src="https://example.com/x/../b.mp3?v=1"/></par>
</body></smil>"#;

fn sample(seed: u8, len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| (i.wrapping_mul(31) / 7) as u8 ^ seed)
        .collect()
}

fn audio() -> Vec<u8> {
    sample(1, 200_000)
}

fn video() -> Vec<u8> {
    sample(2, 300_000)
}

/// 音声（無圧縮）と動画（deflate）を持つ本。`media` が偽なら、どちらも一覧に無い。
fn epub(media: bool, encryption: Option<&str>, extra: &[(&str, &[u8], bool)]) -> Vec<u8> {
    let items = if media {
        r#"<item id="a" href="a.mp3" media-type="audio/mpeg"/><item id="v" href="v.mp4" media-type="video/mp4"/><item id="s" href="s.smil" media-type="application/smil+xml"/>"#
    } else {
        ""
    };
    let overlay = if media { r#" media-overlay="s""# } else { "" };
    let opf = format!(
        r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>t</dc:title><dc:identifier id="id">urn:uuid:00112233-4455-6677-8899-aabbccddeeff</dc:identifier></metadata><manifest><item id="c" href="c.xhtml" media-type="application/xhtml+xml"{overlay}/><item id="i" href="i.png" media-type="image/png"/>{items}</manifest><spine><itemref idref="c"/></spine></package>"#
    );
    let audio = audio();
    let video = video();
    let mut entries: Vec<(&str, &[u8], bool)> = vec![
        ("META-INF/container.xml", CONTAINER.as_bytes(), true),
        ("p.opf", opf.as_bytes(), true),
        (
            "c.xhtml",
            b"<html><body><p id=\"a\">text</p></body></html>",
            true,
        ),
        ("i.png", b"picture", false),
        ("s.smil", SMIL.as_bytes(), true),
        ("a.mp3", &audio, false),
        ("v.mp4", &video, true),
    ];
    if let Some(xml) = encryption {
        entries.push(("META-INF/encryption.xml", xml.as_bytes(), true));
    }
    entries.extend_from_slice(extra);
    zip_of(&entries)
}

fn zip_of(entries: &[(&str, &[u8], bool)]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes, deflate) in entries {
        let method = if *deflate {
            zip::CompressionMethod::Deflated
        } else {
            zip::CompressionMethod::Stored
        };
        let options = zip::write::SimpleFileOptions::default().compression_method(method);
        zip.start_file(*name, options).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// テストの後で消すファイル。
struct File(std::path::PathBuf);

impl File {
    fn new(name: &str, bytes: &[u8]) -> Self {
        let path =
            std::env::temp_dir().join(format!("kumihan-resource-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        Self(path)
    }
}

impl Drop for File {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn all(book: &Book, name: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    book.open_resource(name)
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    bytes
}

fn whole(book: &Book, name: &str) -> crate::Result<std::sync::Arc<[u8]>> {
    book.resource(name, &CancelToken::new())
}

fn kind_of(error: std::io::Error) -> ErrorKind {
    error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<crate::Error>())
        .unwrap_or_else(|| panic!("{error}"))
        .kind()
}

#[test]
fn a_book_that_keeps_its_file_gives_what_is_not_in_memory() {
    let bytes = epub(true, None, &[]);
    let file = File::new("plain.epub", &bytes);
    let by_path = open(&file.0).unwrap();
    let by_reader = open_reader(Cursor::new(bytes), Format::Epub).unwrap();
    for book in [&by_path, &by_reader, &by_path.clone()] {
        for (name, expected) in [("a.mp3", audio()), ("v.mp4", video())] {
            assert_eq!(*whole(book, name).unwrap(), expected[..]);
            assert_eq!(all(book, name), expected);
            assert_eq!(
                book.open_resource(name).unwrap().len(),
                expected.len() as u64
            );
        }
        assert_eq!(
            book.open_resource("a.mp3").unwrap().media_type(),
            Some("audio/mpeg")
        );
        assert_eq!(*whole(book, "a.mp3#t=1").unwrap(), audio()[..]);
        assert_eq!(*whole(book, "i.png").unwrap(), b"picture"[..]);
        assert_eq!(*whole(book, "p.opf").unwrap().first().unwrap(), b'<');
        for name in ["none", "", "https://example.com/a.mp3"] {
            assert_eq!(whole(book, name).unwrap_err().kind(), ErrorKind::NotFound);
        }
    }
}

#[test]
fn a_book_with_sound_opened_from_bytes_keeps_a_copy() {
    let mut bytes = epub(true, None, &[]);
    let book = open_bytes(&bytes, Format::Epub).unwrap();
    // 呼ぶ側のバイト列には頼らない。
    bytes.fill(0);
    drop(bytes);
    book.release_memory();
    for book in [&book, &book.clone()] {
        for (name, expected) in [("a.mp3", audio()), ("v.mp4", video())] {
            assert_eq!(*whole(book, name).unwrap(), expected[..]);
            assert_eq!(all(book, name), expected);
        }
    }
}

#[test]
fn a_reader_of_a_resource_can_seek() {
    let file = File::new("seek.epub", &epub(true, None, &[]));
    let book = open(&file.0).unwrap();
    for (name, expected) in [("a.mp3", audio()), ("v.mp4", video())] {
        let mut reader = book.open_resource(name).unwrap();
        let mut part = [0; 1000];
        for at in [150_000, 10, 70_000, 0, 199_000] {
            reader.seek(SeekFrom::Start(at)).unwrap();
            reader.read_exact(&mut part).unwrap();
            let at = at as usize;
            assert_eq!(part[..], expected[at..at + 1000], "{name} {at}");
        }
        reader.seek(SeekFrom::End(-10)).unwrap();
        let mut end = Vec::new();
        reader.read_to_end(&mut end).unwrap();
        assert_eq!(end[..], expected[expected.len() - 10..]);
        reader.seek(SeekFrom::End(10)).unwrap();
        assert_eq!(reader.read(&mut part).unwrap(), 0);
        assert!(reader.seek(SeekFrom::Current(-1_000_000_000)).is_err());
    }
}

#[test]
fn a_book_that_keeps_no_file_says_so() {
    // 音声も動画も無い本は、写しを作らず、読み手を捨てる。
    let by_bytes = open_bytes(&epub(false, None, &[]), Format::Epub).unwrap();
    let by_reader = open_reader(Cursor::new(epub(false, None, &[])), Format::Epub).unwrap();
    for book in [&by_bytes, &by_reader] {
        assert!(book.source.is_none());
        assert_eq!(*whole(book, "i.png").unwrap(), b"picture"[..]);
        let error = whole(book, "a.mp3").unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Unsupported);
        assert_eq!(
            book.open_resource("a.mp3").unwrap_err().kind(),
            ErrorKind::Unsupported
        );
    }
    let text = open_bytes(b"text", Format::Aozora).unwrap();
    assert_eq!(
        whole(&text, "a.mp3").unwrap_err().kind(),
        ErrorKind::NotFound
    );
}

#[test]
fn nothing_encrypted_is_given() {
    let encryption = r#"<encryption xmlns="urn:oasis:names:tc:opendocument:xmlns:container" xmlns:enc="http://www.w3.org/2001/04/xmlenc#"><enc:EncryptedData><enc:EncryptionMethod Algorithm="http://www.w3.org/2001/04/xmlenc#aes256-cbc"/><enc:CipherData><enc:CipherReference URI="a.mp3"/></enc:CipherData></enc:EncryptedData><enc:EncryptedData><enc:EncryptionMethod Algorithm="http://www.w3.org/2001/04/xmlenc#aes256-cbc"/><enc:CipherData><enc:CipherReference URI="i.png"/></enc:CipherData></enc:EncryptedData><enc:EncryptedData><enc:EncryptionMethod Algorithm="http://ns.adobe.com/pdf/enc#RC"/><enc:CipherData><enc:CipherReference URI="v.mp4"/></enc:CipherData></enc:EncryptedData></encryption>"#;
    let bytes = epub(true, Some(encryption), &[]);
    let file = File::new("sealed.epub", &bytes);
    let by_path = open(&file.0).unwrap();
    let by_bytes = open_bytes(&bytes, Format::Epub).unwrap();
    for book in [&by_path, &by_bytes] {
        assert_eq!(book.image("i.png"), None);
        for name in ["a.mp3", "i.png"] {
            assert_eq!(
                whole(book, name).unwrap_err().kind(),
                ErrorKind::Unsupported
            );
        }
    }
    // 難読化は、頭の 1024 バイトを解いて渡す。
    let key = [
        0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee,
        0xff,
    ];
    let mut expected = video();
    for (at, byte) in expected.iter_mut().take(1024).enumerate() {
        *byte ^= key[at % key.len()];
    }
    assert_eq!(*whole(&by_path, "v.mp4").unwrap(), expected[..]);
    let mut reader = by_path.open_resource("v.mp4").unwrap();
    reader.seek(SeekFrom::Start(1000)).unwrap();
    let mut part = [0; 100];
    reader.read_exact(&mut part).unwrap();
    assert_eq!(part[..], expected[1000..1100]);
}

#[test]
fn a_file_changed_after_the_book_was_opened_is_told() {
    let bytes = epub(true, None, &[]);
    let file = File::new("changed.epub", &bytes);
    let book = open(&file.0).unwrap();
    let mut reader = book.open_resource("a.mp3").unwrap();
    let mut longer = bytes;
    longer.push(0);
    std::fs::write(&file.0, longer).unwrap();
    assert_eq!(
        whole(&book, "a.mp3").unwrap_err().kind(),
        ErrorKind::SourceChanged
    );
    assert_eq!(
        kind_of(reader.read(&mut [0; 10]).unwrap_err()),
        ErrorKind::SourceChanged
    );
    assert_eq!(*whole(&book, "i.png").unwrap(), b"picture"[..]);
    std::fs::remove_file(&file.0).unwrap();
    assert_eq!(whole(&book, "a.mp3").unwrap_err().kind(), ErrorKind::Io);
}

/// `name` の中央の目録の、展開した大きさを `size` にする。
fn declare(bytes: &mut [u8], name: &str, size: u32) {
    let at = (0..bytes.len() - 46)
        .find(|&at| {
            bytes[at..].starts_with(b"PK\x01\x02") && bytes[at + 46..].starts_with(name.as_bytes())
        })
        .unwrap();
    bytes[at + 24..at + 28].copy_from_slice(&size.to_le_bytes());
}

#[test]
fn a_damaged_resource_is_not_given_as_whole() {
    let mut bytes = epub(true, None, &[]);
    let audio = audio();
    let at = bytes
        .windows(64)
        .position(|window| window == &audio[..64])
        .unwrap();
    bytes[at + 100] ^= 1;
    let book = open_reader(Cursor::new(bytes), Format::Epub).unwrap();
    assert_eq!(
        whole(&book, "a.mp3").unwrap_err().kind(),
        ErrorKind::Corrupt
    );
    let mut reader = book.open_resource("a.mp3").unwrap();
    assert_eq!(
        kind_of(reader.read_to_end(&mut Vec::new()).unwrap_err()),
        ErrorKind::Corrupt
    );
}

#[test]
fn a_declared_size_is_not_trusted() {
    for (size, kind) in [
        (1000, ErrorKind::Corrupt),
        (400_000, ErrorKind::Corrupt),
        (64 * 1024 * 1024 + 1, ErrorKind::LimitExceeded),
    ] {
        let mut bytes = epub(true, None, &[]);
        declare(&mut bytes, "v.mp4", size);
        let book = open_reader(Cursor::new(bytes), Format::Epub).unwrap();
        assert_eq!(whole(&book, "v.mp4").unwrap_err().kind(), kind, "{size}");
        let mut given = Vec::new();
        let read = book.open_resource("v.mp4").unwrap().read_to_end(&mut given);
        assert!(read.is_err(), "{size}");
        assert!(given.len() <= size as usize);
    }
}

#[test]
fn reading_a_resource_can_be_stopped() {
    let file = File::new("stopped.epub", &epub(true, None, &[]));
    let book = open(&file.0).unwrap();
    let cancel = CancelToken::new();
    cancel.cancel();
    let error = book.resource("a.mp3", &cancel).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Cancelled);
    assert_eq!(*whole(&book, "a.mp3").unwrap(), audio()[..]);
}

#[test]
fn many_threads_read_one_reader_of_a_book() {
    let book = open_reader(Cursor::new(epub(true, None, &[])), Format::Epub).unwrap();
    std::thread::scope(|scope| {
        for i in 0..8 {
            let book = &book;
            scope.spawn(move || {
                let (name, expected) = if i % 2 == 0 {
                    ("a.mp3", audio())
                } else {
                    ("v.mp4", video())
                };
                assert_eq!(all(book, name), expected);
            });
        }
    });
}

#[test]
fn an_overlay_keeps_an_address_outside_the_book_as_written() {
    let book = open_bytes(&epub(true, None, &[]), Format::Epub).unwrap();
    let clips: Vec<_> = book.media_overlays()[0].clips().collect();
    assert_eq!(&*clips[0].audio_href, "a.mp3");
    assert_eq!(&*clips[1].audio_href, "https://example.com/x/../b.mp3?v=1");
    assert_eq!(
        whole(&book, &clips[1].audio_href).unwrap_err().kind(),
        ErrorKind::NotFound
    );
}

#[cfg(feature = "web")]
#[test]
fn a_web_publication_gives_its_audio() {
    let manifest = br#"{"metadata":{"title":"t"},"readingOrder":[{"href":"c.html","type":"text/html"}],"resources":[{"href":"a.mp3","type":"audio/mpeg"},{"href":"e.mp3","type":"audio/mpeg","properties":{"encrypted":{"algorithm":"x"}}}]}"#;
    let audio = audio();
    let bytes = zip_of(&[
        ("manifest.json", manifest, true),
        ("c.html", b"<html><body><p>text</p></body></html>", true),
        ("a.mp3", &audio, false),
        ("e.mp3", b"sealed", false),
    ]);
    let file = File::new("pub.webpub", &bytes);
    for book in [
        open(&file.0).unwrap(),
        open_reader(Cursor::new(bytes), Format::Webpub).unwrap(),
    ] {
        assert_eq!(*whole(&book, "a.mp3").unwrap(), audio[..]);
        assert_eq!(
            book.open_resource("a.mp3").unwrap().media_type(),
            Some("audio/mpeg")
        );
        assert_eq!(
            whole(&book, "e.mp3").unwrap_err().kind(),
            ErrorKind::Unsupported
        );
    }
}

/// `names` を暗号の一覧に載せた本の一覧。
fn listed(names: &[&str]) -> String {
    let data: String = names
        .iter()
        .map(|name| {
            format!(
                r#"<enc:EncryptedData><enc:EncryptionMethod Algorithm="http://www.w3.org/2001/04/xmlenc#aes256-cbc"/><enc:CipherData><enc:CipherReference URI="{name}"/></enc:CipherData></enc:EncryptedData>"#
            )
        })
        .collect();
    format!(
        r#"<encryption xmlns="urn:oasis:names:tc:opendocument:xmlns:container" xmlns:enc="http://www.w3.org/2001/04/xmlenc#">{data}</encryption>"#
    )
}

#[test]
fn what_is_listed_as_encrypted_but_is_not_is_held() {
    let long_comment = format!("<!--{}--><svg/>", "x".repeat(2000));
    let held: [(&str, &str, &[u8]); 4] = [
        ("p.png", "image/png", b"\x89PNG\r\n\x1a\nrest"),
        ("j.jpg", "image/jpeg", b"\xff\xd8\xff\xe0rest"),
        ("s.svg", "image/svg+xml", long_comment.as_bytes()),
        ("f.otf", "font/otf", b"OTTOrest"),
    ];
    let sealed: [(&str, &str, &[u8]); 3] = [
        ("x.png", "image/png", b"\x13\x37sealed"),
        ("y.svg", "image/svg+xml", b"<sealed, not markup"),
        ("z.otf", "font/otf", b"\x13\x37sealed"),
    ];
    let items: String = held
        .iter()
        .chain(&sealed)
        .enumerate()
        .map(|(i, (name, media, _))| {
            format!(r#"<item id="r{i}" href="{name}" media-type="{media}"/>"#)
        })
        .collect();
    let opf = format!(
        r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>t</dc:title></metadata><manifest><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/>{items}</manifest><spine><itemref idref="c"/></spine></package>"#
    );
    let names: Vec<&str> = held.iter().chain(&sealed).map(|(name, ..)| *name).collect();
    let encryption = listed(&names);
    let mut entries: Vec<(&str, &[u8], bool)> = vec![
        ("META-INF/container.xml", CONTAINER.as_bytes(), true),
        ("META-INF/encryption.xml", encryption.as_bytes(), true),
        ("p.opf", opf.as_bytes(), true),
        ("c.xhtml", b"<html><body><p>text</p></body></html>", true),
    ];
    entries.extend(
        held.iter()
            .chain(&sealed)
            .map(|(name, _, bytes)| (*name, *bytes, true)),
    );
    let book = open_bytes(&zip_of(&entries), Format::Epub).unwrap();
    for (name, _, bytes) in held {
        assert_eq!(*whole(&book, name).unwrap(), *bytes, "{name}");
    }
    for (name, ..) in sealed {
        assert_eq!(
            whole(&book, name).unwrap_err().kind(),
            ErrorKind::Unsupported,
            "{name}"
        );
        assert!(
            book.warnings()
                .iter()
                .any(|warning| warning.href.as_deref() == Some(name)),
            "{name}"
        );
    }
}

#[test]
fn a_percent_encoded_name_in_an_overlay_reads_its_file() {
    let smil = r#"<smil xmlns="http://www.w3.org/ns/SMIL" version="3.0"><body><par><text src="c.xhtml#a"/><audio src="a%20b.mp3"/></par></body></smil>"#;
    let opf = r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>t</dc:title></metadata><manifest><item id="c" href="c.xhtml" media-type="application/xhtml+xml" media-overlay="s"/><item id="s" href="s.smil" media-type="application/smil+xml"/></manifest><spine><itemref idref="c"/></spine></package>"#;
    let bytes = zip_of(&[
        ("META-INF/container.xml", CONTAINER.as_bytes(), true),
        ("p.opf", opf.as_bytes(), true),
        (
            "c.xhtml",
            b"<html><body><p id=\"a\">text</p></body></html>",
            true,
        ),
        ("s.smil", smil.as_bytes(), true),
        ("a b.mp3", b"sound", false),
    ]);
    let book = open_reader(Cursor::new(bytes), Format::Epub).unwrap();
    let href = book.media_overlays()[0].clips().next().unwrap().audio_href;
    assert_eq!(*whole(&book, &href).unwrap(), b"sound"[..]);
}

#[test]
fn a_reader_can_be_stopped() {
    let file = File::new("reader.epub", &epub(true, None, &[]));
    let book = open(&file.0).unwrap();
    for name in ["a.mp3", "v.mp4", "i.png"] {
        let cancel = CancelToken::new();
        let mut reader = book
            .open_resource(name)
            .unwrap()
            .with_cancel(cancel.clone());
        reader.seek(SeekFrom::Start(3)).unwrap();
        cancel.cancel();
        let error = reader.read(&mut [0; 4]).unwrap_err();
        assert_eq!(
            crate::Error::in_io(&error).map(crate::Error::kind),
            Some(ErrorKind::Cancelled),
            "{name}"
        );
        let mut reader = reader.with_cancel(CancelToken::new());
        assert_eq!(reader.read(&mut [0; 4]).unwrap(), 4, "{name}");
    }
}

/// 同じ名前の項目が 2 つある zip でも、開く道と同じ項目を読む。
#[test]
fn a_name_given_twice_reads_what_opening_reads() {
    let mut bytes = epub(
        true,
        None,
        &[("w.xhtml", b"<html><body><p>second</p></body></html>", false)],
    );
    let mut renamed = 0;
    for at in 0..bytes.len() - 7 {
        if bytes[at..].starts_with(b"w.xhtml") {
            bytes[at] = b'c';
            renamed += 1;
        }
    }
    assert_eq!(renamed, 2);
    let book = open_reader(Cursor::new(bytes), Format::Epub).unwrap();
    let read = whole(&book, "c.xhtml").unwrap();
    let read = String::from_utf8_lossy(&read);
    assert_eq!(
        read.contains("second"),
        book.chapter(0).unwrap().xhtml().unwrap().contains("second")
    );
}

/// 大きさと時刻が同じ別のファイルに替わっても分かる。
#[cfg(unix)]
#[test]
fn a_file_replaced_by_one_of_the_same_size_and_time_is_told() {
    let bytes = epub(true, None, &[]);
    let file = File::new("replaced.epub", &bytes);
    let book = open(&file.0).unwrap();
    let time = std::fs::metadata(&file.0).unwrap().modified().unwrap();
    let other = File::new("replacing.epub", &bytes);
    std::fs::File::options()
        .write(true)
        .open(&other.0)
        .unwrap()
        .set_modified(time)
        .unwrap();
    std::fs::rename(&other.0, &file.0).unwrap();
    assert_eq!(
        whole(&book, "a.mp3").unwrap_err().kind(),
        ErrorKind::SourceChanged
    );
}

/// spine に直に置いた絵が暗号のままでも、章は残り、章の番号は変わらない。
#[test]
fn a_sealed_picture_in_the_spine_keeps_its_chapter() {
    let opf = r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>t</dc:title></metadata><manifest><item id="x" href="x.png" media-type="image/png"/><item id="p" href="p.png" media-type="image/png"/><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="x"/><itemref idref="p"/><itemref idref="c"/></spine></package>"#;
    let encryption = listed(&["x.png", "p.png"]);
    let bytes = zip_of(&[
        ("META-INF/container.xml", CONTAINER.as_bytes(), true),
        ("META-INF/encryption.xml", encryption.as_bytes(), true),
        ("p.opf", opf.as_bytes(), true),
        ("c.xhtml", b"<html><body><p>text</p></body></html>", true),
        ("x.png", b"\x13\x37sealed", true),
        ("p.png", b"\x89PNG\r\n\x1a\nrest", true),
    ]);
    let book = open_bytes(&bytes, Format::Epub).unwrap();
    assert_eq!(book.chapters().count(), 3);
    assert_eq!(book.image("x.png"), None);
    assert!(book.image("p.png").is_some());
    assert!(book.chapter(0).unwrap().xhtml().unwrap().contains("x.png"));
}

#[test]
fn a_reader_that_panicked_is_not_read_again() {
    let book = open_bytes(&epub(true, None, &[]), Format::Epub).unwrap();
    let mut reader = book.open_resource("i.png").unwrap();
    let panicked = reader.guard::<()>(|_| panic!("in the middle of a read"));
    let kind = |error: std::io::Error| crate::Error::in_io(&error).map(crate::Error::kind);
    assert_eq!(panicked.map_err(kind), Err(Some(ErrorKind::Panicked)));
    assert!(reader.read(&mut [0; 4]).is_err());
    assert!(reader.seek(SeekFrom::Start(0)).is_err());
}

/// 一覧に載る章の文書と表紙は、中身が読める物なら、暗号とは言わない。
#[test]
fn a_listed_but_plain_chapter_and_cover_are_not_protected() {
    let opf = r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>t</dc:title></metadata><manifest><item id="p" href="p.png" media-type="image/png" properties="cover-image"/><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c"/></spine></package>"#;
    let encryption = listed(&["c.xhtml", "p.png"]);
    let plain: &[u8] = b"<?xml version=\"1.0\"?><html><body><p>text</p></body></html>";
    for (chapter, picture, protection, shown) in [
        (
            plain,
            &b"\x89PNG\r\n\x1a\nrest"[..],
            crate::Protection::Unprotected,
            true,
        ),
        (
            &b"<\x13sealed"[..],
            &b"\x13\x37sealed"[..],
            crate::Protection::Drm,
            false,
        ),
    ] {
        let bytes = zip_of(&[
            ("META-INF/container.xml", CONTAINER.as_bytes(), true),
            ("META-INF/encryption.xml", encryption.as_bytes(), true),
            ("p.opf", opf.as_bytes(), true),
            ("c.xhtml", chapter, true),
            ("p.png", picture, true),
        ]);
        let book = open_bytes(&bytes, Format::Epub).unwrap();
        let read = crate::open_info_reader(Cursor::new(&bytes), Format::Epub).unwrap();
        for info in [book.info(), read] {
            assert_eq!(info.protection(), protection);
            let cover = info.cover().unwrap();
            assert_eq!(cover.encrypted, !shown);
            assert_eq!(cover.bytes().is_some(), shown);
        }
    }
}

#[cfg(feature = "web")]
#[test]
fn a_web_publication_does_not_give_an_encrypted_picture() {
    let manifest = br#"{"metadata":{"title":"t"},"readingOrder":[{"href":"c.html","type":"text/html"},{"href":"s.png","type":"image/png","properties":{"encrypted":{}}}],"resources":[{"href":"p.png","type":"image/png","properties":{"encrypted":{}}},{"href":"q.jpg","rel":"cover","properties":{"encrypted":{}}}]}"#;
    let bytes = zip_of(&[
        ("manifest.json", manifest, true),
        ("c.html", b"<html><body><p>text</p></body></html>", true),
        ("s.png", b"\x13\x37sealed", true),
        ("p.png", b"\x89PNG\r\n\x1a\nrest", true),
        ("q.jpg", b"\x13\x37sealed", true),
    ]);
    let file = File::new("sealed.webpub", &bytes);
    let book = open(&file.0).unwrap();
    assert_eq!(book.chapters().count(), 2);
    assert!(book.image("p.png").is_some());
    assert_eq!(
        *whole(&book, "p.png").unwrap(),
        b"\x89PNG\r\n\x1a\nrest"[..]
    );
    for name in ["s.png", "q.jpg"] {
        assert_eq!(book.image(name), None, "{name}");
        assert_eq!(
            whole(&book, name).unwrap_err().kind(),
            ErrorKind::Unsupported,
            "{name}"
        );
    }
    let info = book.info();
    let cover = info.cover().unwrap();
    assert!(cover.encrypted);
    assert_eq!(cover.media_type, "image/jpeg");
}

/// 開く道と書誌の道の、保護の答え。
fn protections(bytes: &[u8]) -> [crate::Protection; 2] {
    let book = open_bytes(bytes, Format::Epub).unwrap();
    let read = crate::open_info_reader(Cursor::new(bytes), Format::Epub).unwrap();
    [book.info().protection(), read.protection()]
}

#[test]
fn each_listed_chapter_is_judged_by_its_start() {
    let opf = r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>t</dc:title></metadata><manifest><item id="a" href="a.xhtml" media-type="application/xhtml+xml"/><item id="b" href="b.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="a"/><itemref idref="b"/></spine></package>"#;
    let encryption = listed(&["a.xhtml", "b.xhtml"]);
    let plain: &[u8] = b"<html><body><p>text</p></body></html>";
    let utf16: Vec<u8> = [0xff, 0xfe]
        .into_iter()
        .chain("<html/>".encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    use crate::Protection::{Drm, Unprotected};
    for (second, expected) in [
        (Some(plain), Unprotected),
        (Some(&b"\xef\xbb\xbf \r\n<html/>"[..]), Unprotected),
        (
            Some(&b"<h:html xmlns:h=\"http://www.w3.org/1999/xhtml\"/>"[..]),
            Unprotected,
        ),
        (Some(&utf16[..]), Unprotected),
        (Some(&b"\xff\xfe\x13\x37sealed"[..]), Drm),
        (Some(&b"\x13\x37sealed"[..]), Drm),
        // 一覧に載っていて、zip に無い。
        (None, Drm),
    ] {
        let mut entries: Vec<(&str, &[u8], bool)> = vec![
            ("META-INF/container.xml", CONTAINER.as_bytes(), true),
            ("META-INF/encryption.xml", encryption.as_bytes(), true),
            ("p.opf", opf.as_bytes(), true),
            ("a.xhtml", plain, true),
        ];
        entries.extend(second.map(|bytes| ("b.xhtml", bytes, true)));
        assert_eq!(protections(&zip_of(&entries)), [expected; 2], "{second:?}");
    }
}

#[test]
fn a_plain_cover_that_is_not_held_is_not_called_encrypted() {
    let opf = r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>t</dc:title></metadata><manifest><item id="p" href="p.png" media-type="image/png" properties="cover-image"/><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c"/></spine></package>"#;
    let encryption = listed(&["p.png"]);
    let mut bytes = zip_of(&[
        ("META-INF/container.xml", CONTAINER.as_bytes(), true),
        ("META-INF/encryption.xml", encryption.as_bytes(), true),
        ("p.opf", opf.as_bytes(), true),
        ("c.xhtml", b"<html><body><p>text</p></body></html>", true),
        ("p.png", b"\x89PNG\r\n\x1a\nrest", true),
    ]);
    declare(&mut bytes, "p.png", 0x7000_0000);
    let book = open_bytes(&bytes, Format::Epub).unwrap();
    let read = crate::open_info_reader(Cursor::new(&bytes), Format::Epub).unwrap();
    assert_eq!(book.image("p.png"), None);
    for info in [book.info(), read] {
        assert!(!info.cover().unwrap().encrypted);
    }
}

#[test]
fn looking_at_listed_items_has_a_limit() {
    use super::{Heads, Held};
    let svg = format!("<!--{}--><svg/>{}", "x".repeat(2000), " ".repeat(60_000));
    let bytes = zip_of(&[
        ("s.svg", svg.as_bytes(), true),
        ("a", b"<html></html>", false),
        ("b", b"<html></html>", false),
        ("c", b"<html></html>", false),
    ]);
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    // SVG は、根の要素の名前が入った所で読むのをやめる。
    let mut heads = Heads::within(2048 + 16);
    assert_eq!(heads.plain(&mut zip, "s.svg", Held::Image), Some(true));
    assert_eq!(heads.plain(&mut zip, "a", Held::Document), Some(true));
    // 同じ項目は、覚えた答えを返す。
    assert_eq!(heads.plain(&mut zip, "a", Held::Document), Some(true));
    // 残りの 3 バイトでは分からず、その後は何も読まない。
    assert_eq!(heads.plain(&mut zip, "b", Held::Document), Some(false));
    assert_eq!(heads.plain(&mut zip, "c", Held::Document), Some(false));
}
