//! PDF の書誌を、相互参照の表、文書の情報の辞書、ページの木の数から読む。
//! ページは解かず、ほとんどのファイルはそれらのある所だけを読む。目次を
//! 頼まれたときは、ページの木の全部とアウトラインも読む。ページの中身は
//! 読まない。

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek};
use std::path::Path;
use std::rc::Rc;

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::{BookInfo, BookNavigation, ChapterInfo, Protection};
use crate::book::{
    BookWarning, BookWarningKind, Metadata, PageProgressionDirection, PublicationRendition, Result,
};
use crate::formats::Format;
use crate::pdf::{Held, Lock, Objects, MAX_PAGES, MAX_PDF_BYTES};
use crate::pdf_tail::parsed_size;
use crate::pdf_tail::Tail;
use crate::WritingMode;

/// The facts of the file at `path`. `None` when they cannot be told from the
/// parts looked at: the full opening then says what is wrong with it.
pub(super) fn read_file<R: Read + Seek>(
    source: R,
    path: &Path,
    password: Option<&str>,
) -> Result<Option<BookInfo>> {
    let found =
        crate::cancel::watched_unbuffered(source, |file| Ok(in_part(file, path, password, false)))?;
    if found.is_some() {
        return Ok(found);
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
///
/// `navigation` なら目次と章の一覧も返す。開いた本と同じ物を作れない形なら `None`。
pub(super) fn in_part<R: Read + Seek>(
    source: R,
    path: &Path,
    password: Option<&str>,
    navigation: bool,
) -> Option<BookInfo> {
    let mut tail = Tail::open(source, MAX_PDF_BYTES)?;
    let mut known = None;
    let found = read_tail(&mut tail, path, password, navigation, &mut known);
    if found.is_some() || !tail.over_budget || tail.trailer().has(b"Encrypt") {
        return found;
    }
    // 予算で断った本は、本を開いても大きいので、開かずに警告を添えて答える。
    let mut info = match known {
        Some((information, pages)) => facts(information, pages, path),
        None => BookInfo::closed(Format::Pdf, stem(path), Protection::Unprotected),
    };
    info.warnings.push(limit_reached(crate::Limit::InfoBytes));
    Some(info)
}

fn limit_reached(limit: crate::Limit) -> BookWarning {
    BookWarning {
        kind: BookWarningKind::LimitReached(limit),
        href: None,
    }
}

/// [`in_part`] の読み。ページの数まで分かったら `known` に控える。
fn read_tail<R: Read + Seek>(
    tail: &mut Tail<R>,
    path: &Path,
    password: Option<&str>,
    navigation: bool,
    known: &mut Option<(Information, usize)>,
) -> Option<BookInfo> {
    if tail.trailer().has(b"Encrypt") {
        // Only a file that stays locked is told here: one that opens is
        // decrypted by the full reading.
        let Lock::Password = crate::pdf::lock_in_part(tail, password)?? else {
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
    let catalog = catalog.as_dict().ok()?;
    let root = catalog.get(b"Pages").ok()?.as_reference().ok()?;
    let tree = tail.object(root)?;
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
    if !navigation {
        return Some(facts(information, pages, path));
    }
    *known = Some((information.clone(), pages));
    let page_ids = page_ids(tail, tree)?;
    let page_index: HashMap<ObjectId, usize> = page_ids
        .iter()
        .enumerate()
        .map(|(index, &id)| (id, index))
        .collect();
    let mut source = Reading {
        tail,
        failed: false,
        held: HashMap::new(),
        held_size: 0,
    };
    let (toc, cut) = crate::pdf::outline_toc(&mut source, catalog, &page_index).ok()?;
    // 引けなかった物があれば、項目が欠けたかもしれない。
    if source.failed {
        return None;
    }
    let chapters = (0..page_ids.len())
        .map(|index| ChapterInfo {
            href: crate::pdf::page_href(index),
            linear: true,
            spine_index: index,
            idref: None,
        })
        .collect();
    let mut info = facts(information, page_ids.len(), path);
    if cut {
        info.warnings.push(limit_reached(crate::Limit::TocEntries));
    }
    info.navigation = Some(Box::new(BookNavigation {
        toc,
        landmarks: Vec::new(),
        page_list: Vec::new(),
        guide: Vec::new(),
        chapters,
    }));
    Some(info)
}

/// ページの木の深さの上限。これより深い木は、全部開く道に任せる。
const MAX_TREE_DEPTH: usize = 32;

/// `root` から読む順に並べたページ。開く道（lopdf）と同じ並びになると言える木だけを
/// 返し、ほかは `None`: 参照でない子、2 度現れる物、辞書でない物、`Page` でも
/// `Pages` でもない物。
fn page_ids<R: Read + Seek>(tail: &mut Tail<R>, root: &Dictionary) -> Option<Vec<ObjectId>> {
    /// `node` の子の番号。節を放してから降りるので、これだけを写す。
    fn kids<R: Read + Seek>(tail: &mut Tail<R>, node: &Dictionary) -> Option<Vec<ObjectId>> {
        tail.resolve(node.get(b"Kids").ok()?)?
            .as_array()
            .ok()?
            .iter()
            .map(|kid| kid.as_reference().ok())
            .collect()
    }
    fn walk<R: Read + Seek>(
        tail: &mut Tail<R>,
        kids_: Vec<ObjectId>,
        depth: usize,
        seen: &mut HashSet<ObjectId>,
        pages: &mut Vec<ObjectId>,
    ) -> Option<()> {
        for id in kids_ {
            if crate::cancel::check().is_err() {
                return None;
            }
            if !seen.insert(id) {
                return None;
            }
            let kid = tail.object(id)?;
            let kid = kid.as_dict().ok()?;
            match kid.get_type().ok()? {
                b"Page" if pages.len() < MAX_PAGES => pages.push(id),
                b"Pages" if depth < MAX_TREE_DEPTH => {
                    let below = kids(tail, kid)?;
                    walk(tail, below, depth + 1, seen, pages)?;
                }
                _ => return None,
            }
        }
        Some(())
    }
    let mut pages = Vec::new();
    let top = kids(tail, root)?;
    walk(tail, top, 0, &mut HashSet::new(), &mut pages)?;
    (!pages.is_empty()).then_some(pages)
}

/// 一部読みで引くオブジェクト。引けなかったことを覚える。
struct Reading<'a, R> {
    tail: &'a mut Tail<R>,
    failed: bool,
    /// 2 度目に引いた物から持つ。同じ物を何度指されても、写すのは 2 度までになる。
    /// 目次の項目のように 1 度しか引かない物は、引いた印（`None`）だけが残る。
    held: HashMap<ObjectId, Option<Rc<Object>>>,
    /// `held` に持っている物の、解析した後の大きさの見積もりの和。
    held_size: usize,
}

/// 一部読みが引いた物を持ち続ける量の上限（解析した後の大きさの見積もり）。超える分は
/// 持たずに、引かれるたびに解き直す。解き直しの量は [`Tail`] の予算が抑える。
const MAX_HELD_SIZE: usize = 16 * 1024 * 1024;

impl<R: Read + Seek> Objects for Reading<'_, R> {
    fn follow<'v>(&mut self, value: &'v Object) -> Option<Held<'v>>
    where
        Self: 'v,
    {
        if self.failed {
            return None;
        }
        let found = match value {
            Object::Reference(id) => match self.held.get(id) {
                Some(Some(object)) => Some(Held::Shared(object.clone())),
                // 参照の先が参照の形は、ここでは追わない。
                seen => {
                    let again = seen.is_some();
                    self.tail
                        .object(*id)
                        .filter(|object| !matches!(object, Object::Reference(_)))
                        .map(|object| {
                            let size = if again { parsed_size(&object) } else { 0 };
                            let object = Rc::new(object);
                            let room = self.held_size.saturating_add(size) <= MAX_HELD_SIZE;
                            if again && room {
                                self.held_size += size;
                                self.held.insert(*id, Some(object.clone()));
                            } else {
                                self.held.insert(*id, None);
                            }
                            Held::Shared(object)
                        })
                }
            },
            value => Some(Held::Borrowed(value)),
        };
        self.failed |= found.is_none();
        found
    }

    fn stopped(&self) -> bool {
        self.failed
    }
}

/// The texts of the information dictionary that are facts of the book.
#[derive(Default, Clone)]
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
        cover_read: false,
        all_warnings: false,
        navigation: None,
    }
}

#[cfg(test)]
mod tests {
    use crate::book::BookWarningKind;
    use std::io::Cursor;

    use lopdf::{dictionary, SaveOptions, Stream};

    use super::super::BookNavigation;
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
        in_part(Cursor::new(bytes), Path::new("name.pdf"), password, false)
    }

    fn whole(bytes: &[u8], password: Option<&str>) -> Option<BookInfo> {
        read(bytes, Path::new("name.pdf"), password)
    }

    /// 全部読んだ文書の物を 1 つずつ引き、同じ物が返ることを確かめる。
    fn same_objects_as_lopdf(bytes: &[u8]) -> usize {
        let document = Document::load_mem(bytes).unwrap();
        let mut tail = Tail::open(Cursor::new(bytes), MAX_PDF_BYTES).unwrap();
        let mut compared = 0;
        for (&id, object) in &document.objects {
            // 一部読みは、相互参照とオブジェクトのストリームを物としては引かない。
            if let Object::Stream(stream) = object {
                if stream.dict.has_type(b"XRef") || stream.dict.has_type(b"ObjStm") {
                    continue;
                }
            }
            assert_eq!(tail.object(id).as_ref(), Some(object), "{id:?}");
            compared += 1;
        }
        compared
    }

    #[test]
    fn the_objects_of_the_samples_are_the_ones_lopdf_reads() {
        for bytes in samples() {
            assert!(same_objects_as_lopdf(&bytes) > 3);
        }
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
        // PDF の書誌は表紙を読まないので、無いとは言えない。
        let info = part(&saved(false, 8), None).unwrap();
        assert!(!info.is_cover_known() && !info.has_all_warnings());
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
            assert!(in_part(source, Path::new("name.pdf"), None, false).is_some());
            assert!(read.get() < 64 * 1024, "{} bytes read", read.get());
        }
    }

    /// 目次を持つ本。章が 4 ページで、項目は入れ子になり、行き先の順は
    /// ページの順と違い、行き先の無い行と題の無い行がある。
    fn outlined(modern: bool, pages: usize) -> Vec<u8> {
        let mut doc = Document::with_version("1.7");
        let tree = doc.new_object_id();
        let ids: Vec<_> = (0..pages)
            .map(|_| doc.add_object(dictionary! { "Type" => "Page", "Parent" => tree }))
            .collect();
        // ページの木は 2 段にする。
        let halves: Vec<Object> = ids
            .chunks(pages.div_ceil(2))
            .map(|half| {
                let kids: Vec<Object> = half.iter().map(|&id| id.into()).collect();
                let count = kids.len() as i64;
                Object::Reference(doc.add_object(
                    dictionary! { "Type" => "Pages", "Parent" => tree, "Count" => count, "Kids" => kids },
                ))
            })
            .collect();
        doc.objects.insert(
            tree,
            Object::Dictionary(dictionary! {
                "Type" => "Pages", "Count" => pages as i64, "Kids" => halves,
            }),
        );
        let dest = |page: usize| Object::Array(vec![ids[page].into(), "Fit".into()]);
        let outlines = doc.new_object_id();
        let items: Vec<_> = (0..4).map(|_| doc.new_object_id()).collect();
        let child = doc.new_object_id();
        let action = doc.add_object(dictionary! { "S" => "GoTo", "D" => dest(1) });
        let title = |text: &str| lopdf::text_string(text);
        let set = |doc: &mut Document, id, dictionary: Dictionary| {
            doc.objects.insert(id, Object::Dictionary(dictionary));
        };
        set(
            &mut doc,
            items[0],
            dictionary! {
                "Title" => title("後ろの章"), "Dest" => dest(pages - 1), "Next" => items[1],
                "First" => child,
            },
        );
        set(
            &mut doc,
            child,
            dictionary! { "Title" => title("その節"), "A" => action },
        );
        set(
            &mut doc,
            items[1],
            dictionary! {
                "Title" => title("行き先の無い行"), "Next" => items[2],
            },
        );
        set(
            &mut doc,
            items[2],
            dictionary! {
                "Title" => title(""), "Dest" => dest(0), "Next" => items[3],
            },
        );
        set(
            &mut doc,
            items[3],
            dictionary! { "Title" => title("初めの章"), "Dest" => dest(0) },
        );
        set(
            &mut doc,
            outlines,
            dictionary! { "Type" => "Outlines", "First" => items[0] },
        );
        let catalog = doc.add_object(dictionary! {
            "Type" => "Catalog", "Pages" => tree, "Outlines" => outlines,
        });
        doc.trailer.set("Root", catalog);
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

    /// 開いた本の目次と章の一覧。
    fn opened_navigation(bytes: &[u8]) -> Option<BookNavigation> {
        let book = crate::OpenOptions::default()
            .with_page_text_positions(false)
            .open_bytes(bytes, Format::Pdf)
            .ok()?;
        Some(BookNavigation::of_book(&book))
    }

    /// 目次の行き先を名前で書いた 4 ページの本。名前は、カタログの `/Dests` の辞書
    /// （名前の物）と、`/Names` の木（文字列）の両方にある。木には循環がある。
    fn named_book(modern: bool) -> Vec<u8> {
        let mut doc = Document::with_version("1.7");
        let tree = doc.new_object_id();
        let pages: Vec<_> = (0..4)
            .map(|_| doc.add_object(dictionary! { "Type" => "Page", "Parent" => tree }))
            .collect();
        let kids: Vec<Object> = pages.iter().map(|&id| id.into()).collect();
        doc.objects.insert(
            tree,
            Object::Dictionary(dictionary! { "Type" => "Pages", "Count" => 4, "Kids" => kids }),
        );
        let to = |page: usize| -> Vec<Object> { vec![pages[page].into(), "Fit".into()] };
        let text = |name: &str| Object::string_literal(name);

        let second = doc.add_object(dictionary! { "D" => to(2) });
        let old = doc.add_object(dictionary! { "one" => to(1), "two" => second });
        let fourth = doc.add_object(to(3));
        let long = "n".repeat(2000);
        let names = doc.new_object_id();
        let leaf = doc.add_object(dictionary! { "Names" => vec![
            text("c"), fourth.into(),
            text("d"), Object::Dictionary(dictionary! { "D" => to(0) }),
            text(&long), fourth.into(),
        ] });
        let again = doc.add_object(dictionary! { "Kids" => vec![names.into()] });
        doc.objects.insert(
            names,
            Object::Dictionary(dictionary! { "Kids" => vec![leaf.into(), again.into()] }),
        );

        let outlines = doc.new_object_id();
        let destinations: Vec<Object> = vec![
            "one".into(),
            "two".into(),
            text("c"),
            text("d"),
            text("missing"),
            text(&long),
        ];
        let count = destinations.len() + 3;
        let ids: Vec<_> = (0..count).map(|_| doc.new_object_id()).collect();
        for (index, &id) in ids.iter().enumerate() {
            let mut item = dictionary! {
                "Parent" => outlines,
                "Title" => text(&format!("item {index}")),
            };
            // 末尾の 3 つは動作。ほかの文書へ飛ぶ動作の名前は、この本の名前ではない。
            match destinations.get(index) {
                Some(destination) => item.set("Dest", destination.clone()),
                None => {
                    let kind = ["GoTo", "GoToR", "GoToE"][index - destinations.len()];
                    item.set("A", dictionary! { "S" => kind, "D" => text("c") });
                }
            }
            if let Some(&next) = ids.get(index + 1) {
                item.set("Next", next);
            }
            doc.objects.insert(id, Object::Dictionary(item));
        }
        doc.objects.insert(
            outlines,
            Object::Dictionary(dictionary! { "Type" => "Outlines", "First" => ids[0] }),
        );
        let catalog = doc.add_object(dictionary! {
            "Type" => "Catalog", "Pages" => tree, "Outlines" => outlines,
            "Dests" => old,
            "Names" => dictionary! { "Dests" => names },
        });
        doc.trailer.set("Root", catalog);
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

    /// 1 ページの本。目次は `count` 項目で、`nested` なら 1 つずつ下の項目になる。
    fn long_outline(count: usize, nested: bool) -> Vec<u8> {
        let mut doc = Document::with_version("1.7");
        let tree = doc.new_object_id();
        let page = doc.add_object(dictionary! { "Type" => "Page", "Parent" => tree });
        doc.objects.insert(
            tree,
            Object::Dictionary(dictionary! {
                "Type" => "Pages", "Count" => 1, "Kids" => vec![Object::Reference(page)],
            }),
        );
        let ids: Vec<_> = (0..count).map(|_| doc.new_object_id()).collect();
        for (index, &id) in ids.iter().enumerate() {
            let mut item = dictionary! { "Title" => lopdf::text_string(&format!("e{index}")) };
            if let Some(&next) = ids.get(index + 1) {
                item.set(if nested { "First" } else { "Next" }, next);
            }
            doc.objects.insert(id, Object::Dictionary(item));
        }
        let outlines = doc.add_object(dictionary! { "Type" => "Outlines", "First" => ids[0] });
        let catalog = doc.add_object(dictionary! {
            "Type" => "Catalog", "Pages" => tree, "Outlines" => outlines,
        });
        doc.trailer.set("Root", catalog);
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();
        bytes
    }

    #[test]
    fn an_outline_past_its_limits_is_told_and_keeps_what_it_can() {
        let limit = BookWarningKind::LimitReached(crate::Limit::TocEntries);
        let max = crate::book::MAX_TOC_ENTRIES;
        // 段は浅くして全部残す。深さの分だけ呼び出しを重ねることもしない。
        for (count, nested, kept, told) in [
            (crate::book::MAX_TOC_LEVEL + 1, true, 33, false),
            (crate::book::MAX_TOC_LEVEL + 4, true, 36, true),
            (max, true, max, true),
            (max, false, max, false),
            (max + 1, false, max, true),
        ] {
            let bytes = long_outline(count, nested);
            let book = crate::OpenOptions::default()
                .with_page_text_positions(false)
                .open_bytes(&bytes, Format::Pdf)
                .unwrap();
            assert_eq!(book.toc().len(), kept, "{count} {nested}");
            let said = book.warnings().iter().any(|w| w.kind == limit);
            assert_eq!(said, told, "{count} {nested}");
            let deepest = if nested { count - 1 } else { 0 };
            assert_eq!(
                book.toc().last().map(|e| e.level),
                Some(deepest.min(crate::book::MAX_TOC_LEVEL))
            );
        }
    }

    #[test]
    fn destinations_written_as_names_lead_to_their_pages() {
        let expected = [
            Some(1),
            Some(2),
            Some(3),
            Some(0),
            None,
            None,
            Some(3),
            None,
            None,
        ];
        for modern in [false, true] {
            let bytes = named_book(modern);
            let chapters = |navigation: &BookNavigation| -> Vec<Option<usize>> {
                navigation.toc().iter().map(|e| e.chapter_index).collect()
            };
            let opened = opened_navigation(&bytes).unwrap();
            assert_eq!(chapters(&opened), expected, "modern={modern}");
            let part = contents_in_part(&bytes).expect("read in part");
            assert_eq!(part.navigation(), Some(&opened), "modern={modern}");
        }
    }

    /// 型がオブジェクトストリームでないストリームの中の物は、全部読むと現れない。
    /// 一部読みも取り出さない。
    #[test]
    fn objects_are_taken_only_from_object_streams() {
        let mut bytes = outlined(true, 4);
        let mut changed = 0;
        for at in 0..bytes.len() - 7 {
            if &bytes[at..at + 7] == b"/ObjStm" {
                bytes[at + 6] = b'n';
                changed += 1;
            }
        }
        assert!(changed > 0);
        let part = contents_in_part(&bytes);
        assert!(part.is_none(), "{part:?}");
    }

    /// どの確認の所で取り消しても、取り消しの誤りになる。
    #[test]
    fn cancelling_while_a_pdf_is_read_in_part_is_an_error() {
        let bytes = named_book(true);
        let read = |at: usize| {
            let token = crate::CancelToken::new();
            let options = crate::OpenOptions::default()
                .with_navigation(true)
                .with_cancel_token(token);
            crate::cancel::tests::cancelling_at(at, || {
                options.open_info_reader(std::io::Cursor::new(&bytes), crate::Format::Pdf)
            })
        };
        let (whole, looks) = read(usize::MAX);
        assert!(whole.unwrap().navigation().is_some());
        for at in 1..=looks {
            let error = read(at).0.expect_err("cancelled");
            assert_eq!(error.kind(), crate::ErrorKind::Cancelled, "at look {at}");
        }
    }

    /// 一部読みが持つ量の上限を超える本は、開かずに、目次なしと警告で答える。
    /// 目次の項目が、大きい配列を 2 度ずつ指す。
    #[test]
    fn a_book_that_would_make_a_partial_reading_hold_too_much_has_no_contents() {
        let mut doc = Document::with_version("1.7");
        let tree = doc.new_object_id();
        let page = doc.add_object(dictionary! { "Type" => "Page", "Parent" => tree });
        doc.objects.insert(
            tree,
            Object::Dictionary(dictionary! {
                "Type" => "Pages", "Count" => 1, "Kids" => vec![page.into()],
            }),
        );
        // 空の配列の並びは、解析すると 1 つ 3 バイトの字句が数百バイトになる。
        let large: Vec<_> = (0..3)
            .map(|_| doc.add_object(vec![Object::Array(Vec::new()); 200_000]))
            .collect();
        let outlines = doc.new_object_id();
        let ids: Vec<_> = (0..large.len() * 2).map(|_| doc.new_object_id()).collect();
        for (index, &id) in ids.iter().enumerate() {
            let mut item = dictionary! {
                "Parent" => outlines,
                "Title" => Object::string_literal("t"),
                "Dest" => large[index / 2],
            };
            if let Some(&next) = ids.get(index + 1) {
                item.set("Next", next);
            }
            doc.objects.insert(id, Object::Dictionary(item));
        }
        doc.objects.insert(
            outlines,
            Object::Dictionary(dictionary! { "Type" => "Outlines", "First" => ids[0] }),
        );
        let catalog = doc.add_object(dictionary! {
            "Type" => "Catalog", "Pages" => tree, "Outlines" => outlines,
        });
        doc.trailer.set("Root", catalog);
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();

        let info = contents_in_part(&bytes).unwrap();
        assert!(info.navigation().is_none() && !info.has_all_warnings());
        assert_eq!(info.chapter_count(), Some(1));
        let kinds: Vec<_> = info.warnings().iter().map(|warning| warning.kind).collect();
        assert_eq!(
            kinds,
            [BookWarningKind::LimitReached(crate::Limit::InfoBytes)]
        );
    }

    fn contents_in_part(bytes: &[u8]) -> Option<BookInfo> {
        in_part(Cursor::new(bytes), Path::new("name.pdf"), None, true)
    }

    #[test]
    fn contents_read_in_part_are_those_of_the_opened_book() {
        let mut samples = samples();
        for modern in [false, true] {
            for pages in [4, 600] {
                samples.push(outlined(modern, pages));
            }
        }
        for (index, bytes) in samples.iter().enumerate() {
            let found = contents_in_part(bytes);
            let found = found.unwrap_or_else(|| panic!("sample {index} is not read in part"));
            assert_eq!(
                found.navigation(),
                opened_navigation(bytes).as_ref(),
                "sample {index}"
            );
            let chapters = found.navigation().unwrap().chapters().len();
            assert_eq!(found.chapter_count(), Some(chapters), "sample {index}");
        }
        let found = contents_in_part(&outlined(false, 4)).unwrap();
        let labels: Vec<_> = found
            .navigation()
            .unwrap()
            .toc()
            .iter()
            .map(|entry| (entry.label.as_str(), entry.level, entry.chapter_index))
            .collect();
        assert_eq!(
            labels,
            [
                ("後ろの章", 0, Some(3)),
                ("その節", 1, Some(1)),
                ("行き先の無い行", 0, None),
                ("初めの章", 0, Some(0)),
            ]
        );
    }

    #[test]
    fn contents_of_a_large_file_are_read_without_its_pages_content() {
        for modern in [false, true] {
            let mut doc = Document::load_mem(&outlined(modern, 40)).unwrap();
            doc.add_object(Stream::new(Dictionary::new(), vec![b'x'; 4 * 1024 * 1024]));
            let mut bytes = Vec::new();
            doc.save_to(&mut bytes).unwrap();
            let read = std::cell::Cell::new(0);
            let source = Counted(Cursor::new(&bytes), &read);
            assert!(in_part(source, Path::new("name.pdf"), None, true).is_some());
            assert!(read.get() < 128 * 1024, "{} bytes read", read.get());
        }
    }

    #[test]
    fn damaged_contents_are_never_read_in_part_as_something_else() {
        for modern in [false, true] {
            let bytes = outlined(modern, 4);
            let check = |damaged: &[u8], what: &str| {
                let found = std::panic::catch_unwind(|| contents_in_part(damaged));
                let Ok(found) = found else {
                    panic!("{what}");
                };
                let Some(found) = found else {
                    return;
                };
                // 開く道が失敗する壊れ方なら、突き合わせる相手が無い。
                let Ok(Some(all)) = std::panic::catch_unwind(|| opened_navigation(damaged)) else {
                    return;
                };
                assert_eq!(found.navigation(), Some(&all), "{what}");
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
    /// 開く道と同じ並びになると言えないページの木は、一部読みにしない。
    #[test]
    fn a_page_tree_that_is_not_plain_is_left_to_the_full_opening() {
        let tree_of = |edit: &dyn Fn(&mut Document, ObjectId)| {
            let mut doc = Document::load_mem(&outlined(false, 4)).unwrap();
            let catalog = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
            let root = doc.get_dictionary(catalog).unwrap();
            let root = root.get(b"Pages").unwrap().as_reference().unwrap();
            edit(&mut doc, root);
            let mut bytes = Vec::new();
            doc.save_to(&mut bytes).unwrap();
            bytes
        };
        let kids = |doc: &mut Document, node: ObjectId, kids: Vec<Object>| {
            let node = doc.get_dictionary_mut(node).unwrap();
            node.set("Kids", kids);
        };
        // 自分を子にする木と、深すぎる木。
        let itself = tree_of(&|doc, root| kids(doc, root, vec![root.into()]));
        let deep = tree_of(&|doc, root| {
            let mut inner = doc.add_object(dictionary! { "Type" => "Page" });
            for _ in 0..100 {
                let below = vec![Object::Reference(inner)];
                inner = doc.add_object(dictionary! { "Type" => "Pages", "Kids" => below });
            }
            kids(doc, root, vec![inner.into()]);
        });
        for bytes in [itself, deep] {
            assert_eq!(contents_in_part(&bytes), None);
        }
    }

    #[test]
    fn asking_for_contents_does_not_open_the_book() {
        let info = crate::OpenOptions::default()
            .with_navigation(true)
            .open_info_reader(Cursor::new(outlined(false, 4)), Format::Pdf)
            .unwrap();
        assert!(info.navigation().is_some());
        // 開いた本は、固定レイアウトかどうかを答える。一部読みは答えない。
        assert_eq!(info.is_fixed_layout(), None);
    }
}
