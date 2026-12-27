//! The facts of a PDF, from its cross reference table, its information
//! dictionary and the count of its page tree. No page is parsed, and most
//! files are read only where those are.

use std::io::{Read, Seek};
use std::path::Path;

use lopdf::{Dictionary, Document, Object};

use super::{BookInfo, Protection};
use crate::book::{Metadata, PageProgressionDirection, PublicationRendition, Result};
use crate::formats::Format;
use crate::pdf::{Lock, MAX_PAGES, MAX_PDF_BYTES};
use crate::pdf_tail::Tail;
use crate::WritingMode;

/// The facts of the file at `path`. `None` when they cannot be told from the
/// parts looked at: the full opening then says what is wrong with it.
pub(super) fn read_file(path: &Path, password: Option<&str>) -> Result<Option<BookInfo>> {
    let file = crate::cancel::Stoppable(std::fs::File::open(path)?);
    if let Some(info) = in_part(file, path, password) {
        return Ok(Some(info));
    }
    let len = std::fs::metadata(path)?.len();
    if len > MAX_PDF_BYTES {
        return Ok(None);
    }
    let bytes = crate::cancel::read_file(path)?;
    Ok(read(&bytes, path, password))
}

/// The facts of the PDF `bytes`, named after `path` when it has no title.
pub(super) fn read(bytes: &[u8], path: &Path, password: Option<&str>) -> Option<BookInfo> {
    if !bytes.starts_with(b"%PDF-") {
        return None;
    }
    // The second tries the empty password first, so one reading is enough.
    let found = match password {
        None => Document::load_metadata_mem(bytes),
        Some(password) => Document::load_metadata_mem_with_password(bytes, password),
    };
    // A file that stays locked is told apart here, without opening it.
    let locked = match &found {
        Ok(found) => found.encrypted && found.page_count == 0,
        Err(_) => true,
    };
    if locked {
        // `None` leaves it to the full opening to say what is wrong.
        let protection = match crate::pdf::lock(bytes, password)? {
            Lock::Password => Protection::PasswordRequired,
            Lock::Other => Protection::Drm,
        };
        return Some(BookInfo::closed(Format::Pdf, stem(path), protection));
    }
    let found = found.ok().filter(|found| found.page_count > 0)?;
    let pages = found.page_count as usize;
    if pages > MAX_PAGES {
        return None;
    }
    let information = Information {
        title: found.title,
        author: found.author,
        subject: found.subject,
    };
    Some(facts(information, pages, path))
}

/// [`read`] from the parts of `source` that hold the facts. `None` when that
/// cannot tell what `read` would.
pub(super) fn in_part<R: Read + Seek>(
    source: R,
    path: &Path,
    password: Option<&str>,
) -> Option<BookInfo> {
    let mut tail = Tail::open(source, MAX_PDF_BYTES)?;
    if tail.trailer().has(b"Encrypt") {
        // Only a file that stays locked is told here: one that opens is
        // decrypted by the full reading.
        let Lock::Password = crate::pdf::lock_in_part(&mut tail, password)?? else {
            return None;
        };
        return Some(BookInfo::closed(
            Format::Pdf,
            stem(path),
            Protection::PasswordRequired,
        ));
    }
    let trailer = tail.trailer().clone();
    let information = match trailer.get(b"Info") {
        Ok(Object::Reference(id)) => tail
            .object(*id)?
            .as_dict()
            .map(Information::of)
            .unwrap_or_default(),
        _ => Information::default(),
    };
    let catalog = tail.object(trailer.get(b"Root").ok()?.as_reference().ok()?)?;
    let tree = catalog.as_dict().ok()?.get(b"Pages").ok()?;
    let tree = tail.object(tree.as_reference().ok()?)?;
    let tree = tree.as_dict().ok()?;
    if tree.get_type().ok()? != b"Pages" {
        return None;
    }
    // A tree without its list of pages is one the full reading rebuilds.
    tail.resolve(tree.get(b"Kids").ok()?)?.as_array().ok()?;
    let pages = usize::try_from(tree.get(b"Count").ok()?.as_i64().ok()?).ok()?;
    if pages == 0 || pages > MAX_PAGES {
        return None;
    }
    Some(facts(information, pages, path))
}

/// The texts of the information dictionary that are facts of the book.
#[derive(Default)]
struct Information {
    title: Option<String>,
    author: Option<String>,
    subject: Option<String>,
}

impl Information {
    fn of(dictionary: &Dictionary) -> Self {
        let text = |key: &[u8]| match dictionary.get(key) {
            Ok(value @ Object::String(..)) => lopdf::decode_text_string(value).ok(),
            _ => None,
        };
        Self {
            title: text(b"Title"),
            author: text(b"Author"),
            subject: text(b"Subject"),
        }
    }
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The facts of a PDF that is not shut.
fn facts(information: Information, pages: usize, path: &Path) -> BookInfo {
    let text = |value: Option<String>| {
        value
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    };
    let title = text(information.title).unwrap_or_else(|| stem(path));
    let metadata = Metadata {
        titles: vec![title.clone()],
        creators: text(information.author).into_iter().collect(),
        description: text(information.subject),
        ..Metadata::default()
    };
    BookInfo {
        format: Some(Format::Pdf),
        title,
        metadata,
        // The cover is the picture of the first page, which is not read.
        cover: None,
        writing_mode: Some(WritingMode::Horizontal),
        page_progression: Some(PageProgressionDirection::Ltr),
        // A PDF whose every page is a picture is fixed layout; the pages are
        // not read to tell.
        fixed_layout: None,
        chapter_count: Some(pages),
        protection: Protection::Unprotected,
        renditions: vec![PublicationRendition {
            media_type: "application/pdf".to_string(),
            selected: true,
            ..PublicationRendition::default()
        }],
        warnings: Vec::new(),
        navigation: None,
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use lopdf::{dictionary, SaveOptions, Stream};

    use super::*;
    use crate::pdf::tests::encrypted_pdf;

    /// A book of two pages with a title, saved with a cross reference table or
    /// with streams of objects and of cross references.
    fn saved(modern: bool, padding: usize) -> Vec<u8> {
        let mut doc = Document::with_version("1.7");
        let tree = doc.new_object_id();
        doc.add_object(Stream::new(Dictionary::new(), vec![b'x'; padding]));
        let pages: Vec<Object> = (0..2)
            .map(|_| {
                let page = dictionary! { "Type" => "Page", "Parent" => tree };
                Object::Reference(doc.add_object(page))
            })
            .collect();
        doc.objects.insert(
            tree,
            Object::Dictionary(dictionary! {
                "Type" => "Pages", "Count" => 2, "Kids" => pages,
            }),
        );
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => tree });
        let information = doc.add_object(dictionary! {
            "Title" => lopdf::text_string(" 題名 "),
            "Author" => Object::string_literal("A. (Writer)"),
            "Subject" => Object::string_literal("s"),
        });
        doc.trailer.set("Root", catalog);
        doc.trailer.set("Info", information);
        let mut bytes = Vec::new();
        if modern {
            let options = SaveOptions::builder()
                .use_object_streams(true)
                .use_xref_streams(true)
                .build();
            doc.save_with_options(&mut bytes, options).unwrap();
        } else {
            doc.save_to(&mut bytes).unwrap();
        }
        bytes
    }

    /// The objects `bodies`, numbered from 1, then `rest`, which is given
    /// where each object starts and where it starts itself.
    fn assembled(bodies: &[&[u8]], rest: impl FnOnce(&[usize], usize) -> Vec<u8>) -> Vec<u8> {
        let mut file = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (index, body) in bodies.iter().enumerate() {
            offsets.push(file.len());
            file.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
            file.extend_from_slice(body);
            file.extend_from_slice(b"\nendobj\n");
        }
        let at = file.len();
        let rest = rest(&offsets, at);
        file.extend_from_slice(&rest);
        file
    }

    const CATALOG: &[u8] = b"<</Type/Catalog/Pages 2 0 R>>";
    const TREE: &[u8] = b"<</Type/Pages/Count 1/Kids[3 0 R]>>";
    const PAGE: &[u8] = b"<</Type/Page/Parent 2 0 R>>";

    fn line(offset: usize) -> String {
        format!("{offset:010} 00000 n \n")
    }

    /// A table that leaves the information dictionary to a stream of cross
    /// references, which finds it in a stream of objects.
    fn hybrid() -> Vec<u8> {
        let inside =
            b"<</Type/ObjStm/N 1/First 4/Length 17>>\nstream\n4 0 <</Title(H)>>\nendstream";
        // Object 6: object 4 is the first of stream 5.
        let mut entries = b"<</Type/XRef/Size 7/W[1 4 2]/Index[4 1]/Length 7>>\nstream\n".to_vec();
        entries.extend_from_slice(&[2, 0, 0, 0, 5, 0, 0]);
        entries.extend_from_slice(b"\nendstream");
        let free: &[u8] = b"null";
        assembled(&[CATALOG, TREE, PAGE, free, inside, &entries], |at, end| {
            let mut table = "xref\n0 7\n0000000000 65535 f \n".to_string();
            for (index, &offset) in at.iter().enumerate() {
                match index {
                    3 => table.push_str("0000000000 00000 f \n"),
                    _ => table.push_str(&line(offset)),
                }
            }
            table.push_str(&format!(
                "trailer\n<</Size 7/Root 1 0 R/Info 4 0 R/XRefStm {}>>\nstartxref\n{end}\n%%EOF\n",
                at[5]
            ));
            table.into_bytes()
        })
    }

    /// A file whose title a later update replaces. `back` is where the update
    /// says the older section is, from where that one is.
    fn updated(back: impl FnOnce(usize, usize) -> usize) -> Vec<u8> {
        let old: &[u8] = b"<</Title(Old)>>";
        let mut file = assembled(&[CATALOG, TREE, PAGE, old], |at, end| {
            let lines: String = at.iter().map(|&offset| line(offset)).collect();
            format!(
                "xref\n0 5\n0000000000 65535 f \n{lines}\
                 trailer\n<</Size 5/Root 1 0 R/Info 4 0 R>>\nstartxref\n{end}\n%%EOF\n"
            )
            .into_bytes()
        });
        let older = file.windows(5).position(|w| w == b"\nxref").unwrap() + 1;
        let new = file.len();
        file.extend_from_slice(b"4 0 obj\n<</Title(New)>>\nendobj\n");
        let section = file.len();
        let previous = back(older, section);
        file.extend_from_slice(
            format!(
                "xref\n4 1\n{}trailer\n<</Size 5/Root 1 0 R/Info 4 0 R/Prev {previous}>>\n\
                 startxref\n{section}\n%%EOF\n",
                line(new)
            )
            .as_bytes(),
        );
        file
    }

    fn part(bytes: &[u8], password: Option<&str>) -> Option<BookInfo> {
        in_part(Cursor::new(bytes), Path::new("name.pdf"), password)
    }

    fn whole(bytes: &[u8], password: Option<&str>) -> Option<BookInfo> {
        read(bytes, Path::new("name.pdf"), password)
    }

    fn samples() -> Vec<Vec<u8>> {
        vec![
            saved(false, 8),
            saved(true, 8),
            hybrid(),
            updated(|older, _| older),
        ]
    }

    #[test]
    fn facts_read_in_part_are_those_of_the_whole_file() {
        for (index, bytes) in samples().iter().enumerate() {
            let found = part(bytes, None);
            assert!(found.is_some(), "sample {index} is not read in part");
            assert_eq!(found, whole(bytes, None), "sample {index}");
            assert_eq!(found, part(bytes, Some("unused")), "sample {index}");
        }
        assert_eq!(part(&saved(false, 8), None).unwrap().title(), "題名");
        assert_eq!(part(&hybrid(), None).unwrap().title(), "H");
        let update = updated(|older, _| older);
        assert_eq!(part(&update, None).unwrap().title(), "New");
    }

    #[test]
    fn a_locked_file_is_told_from_its_end() {
        let locked = encrypted_pdf(b"sesame");
        for password in [None, Some("guess")] {
            let found = part(&locked, password).unwrap();
            assert_eq!(found.protection(), Protection::PasswordRequired);
            assert_eq!(Some(found), whole(&locked, password));
        }
        // One that opens is left to the whole reading, which decrypts it.
        assert_eq!(part(&locked, Some("sesame")), None);
        assert_eq!(part(&encrypted_pdf(b""), None), None);
    }

    /// A damaged file is either not read in part or read as the whole is.
    #[test]
    fn a_damaged_file_is_never_read_in_part_as_something_else() {
        let mut samples = samples();
        samples.push(encrypted_pdf(b"sesame"));
        for (index, bytes) in samples.iter().enumerate() {
            let check = |damaged: &[u8], what: &str| {
                let found = std::panic::catch_unwind(|| part(damaged, None));
                let Ok(Some(found)) = found else {
                    return;
                };
                let all = std::panic::catch_unwind(|| whole(damaged, None));
                assert_eq!(Some(found), all.ok().flatten(), "sample {index}: {what}");
            };
            for length in 0..bytes.len() {
                check(&bytes[..length], &format!("cut at {length}"));
            }
            for at in 0..bytes.len() {
                for byte in *b"019 /<>R\0" {
                    let mut damaged = bytes.clone();
                    damaged[at] = byte;
                    check(&damaged, &format!("{byte} at {at}"));
                }
            }
        }
    }

    #[test]
    fn a_chain_of_sections_that_leads_back_ends() {
        // The older objects are lost with the section that is not reached.
        let looped = updated(|_, itself| itself);
        assert_eq!(part(&looped, None), None);
    }

    #[test]
    fn huge_numbers_are_refused_without_the_work_they_ask_for() {
        let numbers = "99999999999999999999";
        for huge in [numbers, "4294967295", "1000001"] {
            let file = assembled(&[CATALOG, TREE, PAGE], |_, end| {
                format!(
                    "xref\n0 {huge}\n0000000000 65535 f \n\
                     trailer\n<</Size {huge}/Root 1 0 R>>\nstartxref\n{end}\n%%EOF\n"
                )
                .into_bytes()
            });
            assert_eq!(part(&file, None), None, "{huge}");
        }
    }

    /// Counts the bytes handed out.
    struct Counted<'a>(Cursor<&'a [u8]>, &'a std::cell::Cell<usize>);

    impl Read for Counted<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let len = self.0.read(buf)?;
            self.1.set(self.1.get() + len);
            Ok(len)
        }
    }

    impl Seek for Counted<'_> {
        fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
            self.0.seek(to)
        }
    }

    #[test]
    fn a_large_file_is_read_only_where_its_facts_are() {
        for modern in [false, true] {
            let bytes = saved(modern, 4 * 1024 * 1024);
            let read = std::cell::Cell::new(0);
            let source = Counted(Cursor::new(&bytes), &read);
            assert!(in_part(source, Path::new("name.pdf"), None).is_some());
            assert!(read.get() < 64 * 1024, "{} bytes read", read.get());
        }
    }
}
