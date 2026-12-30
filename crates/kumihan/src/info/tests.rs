use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::path::Path;

use super::*;
use crate::{open_bytes, ErrorKind};

/// `open_info` says what opening the book says. The differences are a writing
/// direction that `open_info` leaves unknown, the chapters of a MOBI or KFX
/// book, which only the conversion counts, and the warnings of an opening,
/// which a reading in part does not come to.
pub(crate) fn assert_same_facts(fast: &BookInfo, opened: &BookInfo, what: &str) {
    let mut fast = fast.clone();
    // What the fast reading does not know is left out; what it says must agree.
    if fast.writing_mode.is_none() {
        fast.writing_mode = opened.writing_mode;
    }
    if fast.page_progression.is_none() {
        fast.page_progression = opened.page_progression;
    }
    if matches!(fast.format, Some(Format::Mobi | Format::Kfx)) && fast.chapter_count.is_none() {
        fast.chapter_count = opened.chapter_count;
    }
    if fast.warnings.is_empty() {
        fast.warnings = opened.warnings.clone();
    }
    // Whether something was looked for is the fast reading's own to say; what
    // it gives is compared above and below.
    fast.cover_read = opened.cover_read;
    fast.all_warnings = opened.all_warnings;
    assert_eq!(&fast, opened, "{what}");
}

pub(crate) fn assert_info_matches(path: &Path, format: Format, bytes: &[u8]) {
    let name = path.display().to_string();
    let book = crate::formats::open_path(path, format, &Default::default()).unwrap();
    assert_same_facts(&open_info(path).unwrap(), &book.info(), &name);
    let book = open_bytes(bytes, format).unwrap();
    let info = open_info_reader(Cursor::new(bytes), format).unwrap();
    assert_same_facts(&info, &book.info(), &name);

    // 目次を頼むと、開いた本の目次が返る。
    let asked = OpenOptions::default().with_navigation(true);
    let info = asked.open_info_reader(Cursor::new(bytes), format).unwrap();
    let navigation = info.navigation().expect(&name);
    assert_eq!(navigation.toc().len(), book.toc().len(), "{name}");
    for (read, opened) in navigation.toc().iter().zip(book.toc()) {
        assert_eq!(
            (&read.label, &read.href, &read.fragment, read.chapter_index),
            (
                &opened.label,
                &opened.href,
                &opened.fragment,
                opened.chapter_index
            ),
            "{name}"
        );
    }
    if let Some(count) = info.chapter_count() {
        assert_eq!(navigation.chapters().len(), count, "{name}");
    }
}

#[test]
fn the_facts_do_not_depend_on_layout_sessions_or_fonts() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/info");
    let mut seen = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.ends_with("tests.rs") {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        for line in source
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
        {
            for word in [
                "layout::",
                "session::",
                "fonts::",
                "BookSession",
                "Engine",
                "use crate::{",
            ] {
                assert!(!line.contains(word), "{}: {line}", path.display());
            }
        }
        seen += 1;
    }
    assert!(seen >= 3);
}

/// A book of `len` bytes that begins with `head` and is zero after it, which
/// counts the bytes that are read.
pub(crate) struct Counting<'a> {
    head: &'a [u8],
    len: u64,
    at: u64,
    read: &'a mut u64,
}

impl<'a> Counting<'a> {
    pub(crate) fn new(head: &'a [u8], len: u64, read: &'a mut u64) -> Self {
        Self {
            head,
            len,
            at: 0,
            read,
        }
    }
}

impl Read for Counting<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = (buf.len() as u64).min(self.len.saturating_sub(self.at)) as usize;
        for (i, out) in buf[..n].iter_mut().enumerate() {
            let at = self.at as usize + i;
            *out = self.head.get(at).copied().unwrap_or(0);
        }
        self.at += n as u64;
        *self.read += n as u64;
        Ok(n)
    }
}

impl Seek for Counting<'_> {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        let at = match pos {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(n) => self.len.checked_add_signed(n),
            SeekFrom::Current(n) => self.at.checked_add_signed(n),
        };
        self.at = at.ok_or(std::io::ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}

#[cfg(feature = "mobi")]
mod mobi {
    use super::*;

    const SAMPLES: [(&str, &[u8]); 5] = [
        (
            "sample.mobi",
            include_bytes!("../../tests/fixtures/sample.mobi"),
        ),
        (
            "sample.azw3",
            include_bytes!("../../tests/fixtures/sample.azw3"),
        ),
        (
            "sample-dual.azw3",
            include_bytes!("../../tests/fixtures/sample-dual.azw3"),
        ),
        (
            "sample-huff.mobi",
            include_bytes!("../../tests/fixtures/sample-huff.mobi"),
        ),
        (
            "sample-huff-kf8.azw3",
            include_bytes!("../../tests/fixtures/sample-huff-kf8.azw3"),
        ),
    ];

    #[test]
    fn a_mobi_book_gives_the_facts_of_the_opened_book() {
        for (name, bytes) in SAMPLES {
            let info = open_info_reader(Cursor::new(bytes), Format::Mobi).unwrap();
            let opened = open_bytes(bytes, Format::Mobi).unwrap().info();
            assert_same_facts(&info, &opened, name);
            assert_eq!(info.chapter_count(), None, "{name}");
        }
    }

    /// The size of a book on disk does not decide how much is read.
    #[test]
    fn a_large_mobi_is_not_read_whole() {
        for (name, bytes) in SAMPLES {
            let len = 287 * 1024 * 1024;
            let mut read = 0;
            let info =
                open_info_reader(Counting::new(bytes, len, &mut read), Format::Mobi).unwrap();
            assert!(!info.title().is_empty(), "{name}");
            // This one's header gives no direction.
            if name == "sample.mobi" {
                assert_eq!(info.page_progression(), None, "{name}");
            }
            assert!(read < bytes.len() as u64, "{name}: {read}");
        }
    }

    #[test]
    fn an_encrypted_mobi_still_names_itself() {
        let (_, clear) = SAMPLES[0];
        let mut bytes = clear.to_vec();
        let record0 = u32::from_be_bytes(bytes[78..82].try_into().unwrap()) as usize;
        bytes[record0 + 12..record0 + 14].copy_from_slice(&2u16.to_be_bytes());
        let info = open_info_reader(Cursor::new(&bytes), Format::Mobi).unwrap();
        let opened = open_bytes(clear, Format::Mobi).unwrap().info();
        assert_eq!(info.protection(), Protection::Drm);
        assert_eq!(info.title(), opened.title());
        assert_eq!(info.metadata(), opened.metadata());
        assert_eq!(info.cover(), opened.cover());
        assert_eq!(info.chapter_count(), None);
        assert!(open_bytes(&bytes, Format::Mobi).is_err());
    }

    #[test]
    fn broken_mobi_headers_are_errors() {
        let (_, bytes) = SAMPLES[0];
        // Cut in the header, the record table and the records.
        for cut in [0, 10, 77, 80, 200] {
            let cut = &bytes[..cut.min(bytes.len())];
            assert!(open_info_reader(Cursor::new(cut), Format::Mobi).is_err());
        }
        // A record offset past the end of the file.
        let mut wild = bytes.to_vec();
        wild[78 + 8..78 + 12].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(open_info_reader(Cursor::new(&wild), Format::Mobi).is_err());
        // Every header byte of record 0 changed, one at a time: no panic.
        let record0 = u32::from_be_bytes(bytes[78..82].try_into().unwrap()) as usize;
        for at in record0..(record0 + 600).min(bytes.len()) {
            let mut changed = bytes.to_vec();
            changed[at] ^= 0xFF;
            let _ = open_info_reader(Cursor::new(&changed), Format::Mobi);
        }
    }
}

#[cfg(all(feature = "epub", feature = "comic"))]
mod zips {
    use super::*;
    use crate::OpenOptions;

    const CONTAINER: &str = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;

    fn zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        bytes.extend(width.to_be_bytes());
        bytes.extend(height.to_be_bytes());
        bytes.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
        bytes
    }

    fn opf(spine_attributes: &str) -> String {
        format!(
            r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>棚の本</dc:title><dc:creator>著者</dc:creator><dc:language>ja</dc:language>
</metadata>
<manifest>
<item id="cov" href="cover.png" media-type="image/png" properties="cover-image"/>
<item id="css" href="style.css" media-type="text/css"/>
<item id="c1" href="c1.xhtml" media-type="application/xhtml+xml"/>
<item id="c2" href="c2.xhtml" media-type="application/xhtml+xml"/>
<item id="gone" href="gone.xhtml" media-type="application/xhtml+xml"/>
</manifest>
<spine{spine_attributes}><itemref idref="c1"/><itemref idref="gone"/><itemref idref="c2"/></spine>
</package>"#
        )
    }

    /// An EPUB with a 3 by 4 cover, vertical by its stylesheet, plus `extra`.
    fn epub(spine_attributes: &str, extra: &[(&str, &[u8])]) -> Vec<u8> {
        epub_with(&opf(spine_attributes), extra)
    }

    /// [`epub`] with the given package document.
    fn epub_with(opf: &str, extra: &[(&str, &[u8])]) -> Vec<u8> {
        let cover = png(3, 4);
        let page = "<html><body><p>本文</p></body></html>".as_bytes();
        let mut entries: Vec<(&str, &[u8])> = vec![
            ("META-INF/container.xml", CONTAINER.as_bytes()),
            ("OEBPS/content.opf", opf.as_bytes()),
            ("OEBPS/cover.png", &cover),
            ("OEBPS/style.css", b"html { writing-mode: vertical-rl; }"),
            ("OEBPS/c1.xhtml", page),
            ("OEBPS/c2.xhtml", page),
        ];
        // `extra` の同じ名前の項目は、元の中身の代わりになる。
        entries.retain(|(name, _)| extra.iter().all(|(other, _)| other != name));
        entries.extend_from_slice(extra);
        zip_bytes(&entries)
    }

    fn over<T: std::fmt::Debug>(result: crate::book::Result<T>, what: &str) {
        assert_eq!(
            result.expect_err(what).kind(),
            ErrorKind::LimitExceeded,
            "{what}"
        );
    }

    /// The options that ask for at most `limit` of one thing a book holds.
    fn limited(limit: u64) -> [(&'static str, OpenOptions); 4] {
        let options = OpenOptions::default;
        [
            (
                "chapters",
                options().with_max_chapters(Some(limit as usize)),
            ),
            (
                "chapter bytes",
                options().with_max_total_chapter_bytes(Some(limit)),
            ),
            (
                "image bytes",
                options().with_max_total_image_bytes(Some(limit)),
            ),
            (
                "font bytes",
                options().with_max_total_font_bytes(Some(limit)),
            ),
        ]
    }

    #[test]
    fn each_limit_refuses_an_epub_over_it() {
        let opf = opf("").replace(
            "</manifest>",
            r#"<item id="f" href="f.ttf" media-type="font/ttf"/></manifest>"#,
        );
        let bytes = epub_with(&opf, &[("OEBPS/f.ttf", &[0u8; 100])]);
        let [chapters, chapter_bytes, image_bytes, (_, font_bytes)] = limited(1);
        for (what, options) in [chapters, chapter_bytes, image_bytes] {
            over(options.open_bytes(&bytes, Format::Epub), what);
        }
        // A font past its limit is left out; the book opens without it.
        let book = font_bytes.open_bytes(&bytes, Format::Epub).unwrap();
        assert!(book.fonts.is_empty());
        assert_eq!(
            book.warnings()[0].kind,
            crate::BookWarningKind::LimitReached(crate::Limit::FontBytes)
        );
        for (what, options) in limited(u64::MAX) {
            let book = options.open_bytes(&bytes, Format::Epub).expect(what);
            assert_eq!(book.chapters.len(), 3, "{what}");
        }
    }

    #[test]
    fn limits_refuse_the_other_formats_too() {
        let comic = zip_bytes(&[("1.png", &png(1, 1)), ("2.png", &png(1, 1))]);
        let html = "<html><body><h1>一</h1><p>本文</p></body></html>".as_bytes();
        let [chapters, chapter_bytes, image_bytes, _] = limited(1);
        for (what, options) in [chapters.clone(), image_bytes] {
            over(options.open_bytes(&comic, Format::Cbz), what);
        }
        // HTML needs its feature; an EPUB, above, holds this limit without it.
        if cfg!(feature = "web") {
            over(chapter_bytes.1.open_bytes(html, Format::Html), "html");
        }
        over(
            chapters
                .1
                .open_info_reader(Cursor::new(&comic), Format::Cbz),
            "comic facts",
        );
        let two = OpenOptions::default().with_max_chapters(Some(2));
        assert!(two.open_bytes(&comic, Format::Cbz).is_ok());
    }

    #[test]
    fn the_options_reach_the_facts_read_without_opening() {
        let bytes = epub("", &[]);
        let one = OpenOptions::default().with_max_chapters(Some(1));
        over(
            one.open_info_reader(Cursor::new(&bytes), Format::Epub),
            "chapter count",
        );
        let second = OpenOptions::default().with_rendition_index(Some(1));
        assert!(second
            .open_info_reader(Cursor::new(&bytes), Format::Epub)
            .is_err());
    }

    fn info_of(bytes: &[u8], format: Format) -> BookInfo {
        open_info_reader(Cursor::new(bytes), format).unwrap()
    }

    #[test]
    fn an_epub_is_read_without_its_stylesheets_and_chapters() {
        let bytes = epub("", &[]);
        let info = info_of(&bytes, Format::Epub);
        assert_eq!(info.title(), "棚の本");
        assert_eq!(info.metadata().creators, ["著者"]);
        assert_eq!(info.chapter_count(), Some(3));
        assert_eq!(info.writing_mode(), None);
        // The spine gives no direction.
        assert_eq!(info.page_progression(), None);
        assert_eq!(info.protection(), Protection::Unprotected);
        let cover = info.cover().unwrap();
        assert_eq!(cover.href(), "OEBPS/cover.png");
        assert_eq!((cover.width(), cover.height()), (Some(3), Some(4)));
        assert_eq!(cover.bytes().unwrap().as_ref(), png(3, 4));
        let book = open_bytes(&bytes, Format::Epub).unwrap();
        assert_eq!(book.info().writing_mode(), Some(WritingMode::Vertical));
        assert_same_facts(&info, &book.info(), "epub");
        // The same book named `.zip` is read the same way.
        assert_eq!(info_of(&bytes, Format::Zip), info);
    }

    #[test]
    fn a_right_to_left_spine_says_the_writing_mode() {
        let bytes = epub(r#" page-progression-direction="rtl""#, &[]);
        let info = info_of(&bytes, Format::Epub);
        assert_eq!(info.writing_mode(), Some(WritingMode::Vertical));
        assert_eq!(info.page_progression(), Some(PageProgressionDirection::Rtl));
        assert_same_facts(
            &info,
            &open_bytes(&bytes, Format::Epub).unwrap().info(),
            "rtl",
        );
    }

    #[test]
    fn a_right_to_left_book_of_a_language_written_across_is_left_unknown() {
        let opf = opf(r#" page-progression-direction="rtl""#).replace(">ja<", ">ar<");
        let bytes = epub("", &[]);
        let mut zip = zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
        let mut entries = Vec::new();
        for index in 0..zip.len() {
            let mut entry = zip.by_index(index).unwrap();
            let name = entry.name().unwrap().into_owned();
            let mut content = Vec::new();
            entry.read_to_end(&mut content).unwrap();
            if name == "OEBPS/content.opf" {
                content = opf.clone().into_bytes();
            }
            entries.push((name, content));
        }
        let entries: Vec<(&str, &[u8])> = entries
            .iter()
            .map(|(name, content)| (name.as_str(), content.as_slice()))
            .collect();
        let info = info_of(&zip_bytes(&entries), Format::Epub);
        assert_eq!(info.writing_mode(), None);
        assert_eq!(info.page_progression(), Some(PageProgressionDirection::Rtl));
    }

    /// The `.zip` name leads to the same answer for a locked comic or EPUB.
    #[cfg(feature = "aozora")]
    #[test]
    fn a_locked_zip_says_so_under_the_zip_name() {
        let page = png(5, 7);
        let comic = lock(
            zip_bytes(&[("p1.png", &page), ("p2.png", &page)]),
            &["p1.png"],
        );
        let info = info_of(&comic, Format::Zip);
        assert_eq!(info.protection(), Protection::PasswordRequired);
        assert_eq!(info.chapter_count(), None);
        let dir = std::env::temp_dir().join(format!("kumihan-locked-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("locked.zip");
        std::fs::write(&path, &comic).unwrap();
        let from_path = open_info(&path);
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir(&dir).unwrap();
        assert_eq!(
            from_path.unwrap().protection(),
            Protection::PasswordRequired
        );
    }

    /// The direction of a comic whose `ComicInfo.xml` is locked is unknown.
    #[test]
    fn a_locked_comic_info_leaves_the_direction_unknown() {
        let page = png(5, 7);
        let comic = zip_bytes(&[
            ("p1.png", &page),
            (
                "ComicInfo.xml",
                b"<ComicInfo><Manga>YesAndRightToLeft</Manga></ComicInfo>",
            ),
        ]);
        let info = info_of(&lock(comic, &["ComicInfo.xml"]), Format::Cbz);
        assert_eq!(info.protection(), Protection::PasswordRequired);
        assert_eq!(info.writing_mode(), None);
        assert_eq!(info.page_progression(), None);
    }

    #[test]
    fn an_identifier_of_metadata_xml_is_read() {
        let bytes = epub(
            "",
            &[(
                "META-INF/metadata.xml",
                b"<metadata><identifier>urn:x:1</identifier></metadata>",
            )],
        );
        let info = info_of(&bytes, Format::Epub);
        assert_eq!(info.metadata().identifier.as_deref(), Some("urn:x:1"));
        assert_same_facts(
            &info,
            &open_bytes(&bytes, Format::Epub).unwrap().info(),
            "identifier",
        );
    }

    fn encryption(uri: &str, algorithm: &str) -> String {
        format!(
            r#"<?xml version="1.0"?>
<encryption xmlns="urn:oasis:names:tc:opendocument:xmlns:container" xmlns:enc="http://www.w3.org/2001/04/xmlenc#">
<enc:EncryptedData><enc:EncryptionMethod Algorithm="{algorithm}"/>
<enc:CipherData><enc:CipherReference URI="{uri}"/></enc:CipherData></enc:EncryptedData>
</encryption>"#
        )
    }

    #[test]
    fn encrypted_chapters_are_drm_and_obfuscated_fonts_are_not() {
        for (uri, algorithm, expected) in [
            (
                "OEBPS/c1.xhtml",
                "http://www.w3.org/2001/04/xmlenc#aes128-cbc",
                Protection::Drm,
            ),
            (
                "OEBPS/font.otf",
                "http://www.idpf.org/2008/embedding",
                Protection::Unprotected,
            ),
        ] {
            let xml = encryption(uri, algorithm);
            let bytes = epub(
                "",
                &[
                    ("META-INF/encryption.xml", xml.as_bytes()),
                    (uri, b"\x13\x37sealed"),
                ],
            );
            let info = info_of(&bytes, Format::Epub);
            assert_eq!(info.protection(), expected, "{uri}");
            let opened = open_bytes(&bytes, Format::Epub).unwrap().info();
            assert_eq!(opened.protection(), expected, "{uri}");
        }
    }

    /// The zip with its entries of these names marked as encrypted.
    fn lock(mut zip: Vec<u8>, names: &[&str]) -> Vec<u8> {
        // (signature, offset of the flags, offset of the name length, of the name)
        for (signature, flags, length, name) in
            [(b"PK\x03\x04", 6, 26, 30), (b"PK\x01\x02", 8, 28, 46)]
        {
            for at in 0..zip.len().saturating_sub(name) {
                if &zip[at..at + 4] != signature {
                    continue;
                }
                let size = u16::from_le_bytes([zip[at + length], zip[at + length + 1]]);
                let entry = &zip[at + name..at + name + usize::from(size)];
                if names.iter().any(|name| name.as_bytes() == entry) {
                    zip[at + flags] |= 1;
                }
            }
        }
        zip
    }

    #[test]
    fn a_comic_locked_with_a_password_says_so() {
        let page = png(5, 7);
        let comic = zip_bytes(&[("p1.png", &page), ("p2.png", &page)]);
        let locked = lock(comic.clone(), &["p1.png", "p2.png"]);
        let info = info_of(&locked, Format::Cbz);
        assert_eq!(info.protection(), Protection::PasswordRequired);
        assert_eq!(info.chapter_count(), None);
        assert_eq!(info.cover(), None);
        // 鍵の掛かった表紙は、読んでいない。
        assert!(!info.is_cover_known() && !info.has_all_warnings());
        assert!(open_bytes(&locked, Format::Cbz).is_err());
        // One encrypted page is enough for opening to fail.
        let partly = lock(comic, &["p1.png"]);
        let info = info_of(&partly, Format::Cbz);
        assert_eq!(info.protection(), Protection::PasswordRequired);
        assert!(open_bytes(&partly, Format::Cbz).is_err());
    }

    #[test]
    fn an_encrypted_cover_is_named_but_not_given() {
        let xml = encryption(
            "OEBPS/cover.png",
            "http://www.w3.org/2001/04/xmlenc#aes128-cbc",
        );
        let bytes = epub(
            "",
            &[
                ("META-INF/encryption.xml", xml.as_bytes()),
                ("OEBPS/cover.png", b"\x13\x37sealed"),
            ],
        );
        let book = open_bytes(&bytes, Format::Epub).unwrap();
        for info in [info_of(&bytes, Format::Epub), book.info()] {
            let cover = info.cover().unwrap();
            assert_eq!(cover.href(), "OEBPS/cover.png");
            assert_eq!(cover.bytes(), None);
            assert_eq!(cover.width(), None);
        }
    }

    #[test]
    fn a_cover_over_the_limit_is_named_but_not_read() {
        let bytes = epub("", &[]);
        let size = png(3, 4).len() as u64;
        for (limit, read) in [(0, false), (size - 1, false), (size, true)] {
            let options = OpenOptions::default().with_max_cover_bytes(Some(limit));
            let info = options
                .open_info_reader(Cursor::new(&bytes), Format::Epub)
                .unwrap();
            let cover = info.cover().unwrap();
            assert_eq!(cover.href(), "OEBPS/cover.png");
            assert_eq!(cover.bytes().is_some(), read, "{limit}");
            assert_eq!(cover.width().is_some(), read, "{limit}");
            let book = open_bytes(&bytes, Format::Epub).unwrap();
            assert_eq!(
                BookInfo::of_book_with(&book, Limits::of(&options)).cover(),
                Some(cover)
            );
        }
    }

    #[test]
    fn a_comic_gives_the_facts_of_the_opened_comic() {
        let comic_info = "<ComicInfo><Series>連作</Series><Number>3</Number><Writer>甲, 乙</Writer><Manga>No</Manga><Genre>SF</Genre></ComicInfo>";
        let first = png(5, 7);
        let bytes = zip_bytes(&[
            ("p10.png", &png(1, 1)),
            ("ComicInfo.xml", comic_info.as_bytes()),
            ("p2.png", &first),
            (".hidden.png", b"x"),
        ]);
        let info = info_of(&bytes, Format::Cbz);
        assert_eq!(info.title(), "連作 3");
        assert_eq!(info.chapter_count(), Some(2));
        assert_eq!(info.writing_mode(), Some(WritingMode::Horizontal));
        assert_eq!(info.cover().unwrap().href(), "p2.png");
        assert_eq!(info.cover().unwrap().width(), Some(5));
        let opened = open_bytes(&bytes, Format::Cbz).unwrap().info();
        assert!(opened.is_cover_known() && opened.has_all_warnings());
        assert!(info.is_cover_known() && !info.has_all_warnings());
        let mut opened = opened;
        opened.all_warnings = false;
        assert_eq!(info, opened);
        assert_eq!(info, info_of(&bytes, Format::Zip));
    }

    #[test]
    fn broken_books_are_errors() {
        for (bytes, format) in [
            (b"not a zip".to_vec(), Format::Epub),
            (b"not a zip".to_vec(), Format::Cbz),
            (zip_bytes(&[("a.txt", b"x")]), Format::Epub),
            (zip_bytes(&[("a.txt", b"x")]), Format::Cbz),
        ] {
            let error = open_info_reader(Cursor::new(&bytes), format).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Corrupt, "{format:?}");
        }
    }

    /// Chapters and pages that are large are not read.
    #[test]
    fn only_the_entries_that_hold_the_facts_are_read() {
        // Stored, so that an entry that is read counts in full.
        let big = vec![b'a'; 200_000];
        let stored = |entries: &[(&str, &[u8])]| {
            let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            for (name, bytes) in entries {
                zip.start_file(*name, options).unwrap();
                zip.write_all(bytes).unwrap();
            }
            zip.finish().unwrap().into_inner()
        };
        let opf = opf("");
        let cover = png(3, 4);
        let epub = stored(&[
            ("META-INF/container.xml", CONTAINER.as_bytes()),
            ("OEBPS/content.opf", opf.as_bytes()),
            ("OEBPS/cover.png", &cover),
            ("OEBPS/style.css", &big),
            ("OEBPS/c1.xhtml", &big),
            ("OEBPS/c2.xhtml", &big),
        ]);
        let comic = stored(&[("p1.png", &cover), ("p2.png", &big), ("p3.png", &big)]);
        for (bytes, format) in [(epub, Format::Epub), (comic, Format::Cbz)] {
            let mut read = 0;
            let counting = Counting::new(&bytes, bytes.len() as u64, &mut read);
            open_info_reader(counting, format).unwrap();
            assert!(read < 20_000, "{format:?}: {read} of {}", bytes.len());
        }
    }
}

/// A reader takes a book opened in full up to the limit its format's own
/// reader has: one byte more must be refused by the format.
#[test]
fn the_reader_limit_is_not_below_the_format_limit() {
    let formats = [
        Format::Aozora,
        Format::Pdb,
        #[cfg(feature = "markup")]
        Format::Markdown,
        #[cfg(feature = "web")]
        Format::Html,
        #[cfg(feature = "web")]
        Format::Mhtml,
        #[cfg(feature = "documents")]
        Format::Docx,
        #[cfg(feature = "mobi")]
        Format::Mobi,
        #[cfg(feature = "kfx")]
        Format::Kfx,
        #[cfg(feature = "pdf")]
        Format::Pdf,
        #[cfg(feature = "comic")]
        Format::Cbt,
    ];
    for format in formats {
        if !is_built(format) {
            continue;
        }
        // Zeroed and never written, so no memory is used.
        let bytes = vec![0; reader_cap(format) as usize + 1];
        let error = open_bytes(&bytes, format).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::LimitExceeded, "{format:?}");
    }
}

#[cfg(any(feature = "epub", feature = "comic"))]
#[test]
fn cover_bytes_are_those_read_even_when_the_stated_size_is_wrong() {
    let data: &[u8] = b"cover";
    for stated in [0, 2, 5, 9] {
        let read = crate::book::read_sized(data, stated, 5);
        assert_eq!(read.as_deref(), Some(data), "stated size {stated}");
    }
    assert!(crate::book::read_sized(data, 2, 4).is_none());
}

#[cfg(any(feature = "epub", feature = "comic"))]
#[test]
fn a_resource_is_the_same_whether_its_size_is_reserved_at_once_or_not() {
    let data: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file("a", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(&data).unwrap();
    let mut zip = zip::ZipArchive::new(zip.finish().unwrap()).unwrap();
    // 書庫の長さ 0 と言えば、書かれた大きさは先に取らない。
    for holds in [0, data.len() as u64] {
        let mut reserve = u64::MAX;
        let read = crate::book::read_resource_shared(&mut zip, "a", holds, &mut reserve);
        assert_eq!(read.as_deref(), Some(&data[..]), "{holds}");
    }
}
