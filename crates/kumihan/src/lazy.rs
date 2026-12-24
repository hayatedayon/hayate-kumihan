//! Lazy book opening: metadata and structure without reading
//! chapter bodies or images.
//!
//! [`open_book_info`] reads only the container/OPF (EPUB) or
//! the archive directory plus ComicInfo (CBZ), so a host can
//! populate a bookshelf or show a table of contents for a
//! large book without paying the full [`crate::OpenOptions::open`]
//! cost. Chapter XHTML and resources are then fetched one at
//! a time with [`load_book_resource`] /
//! [`BookInfo::load_chapter_xhtml`], each bounded. Full
//! typesetting still goes through [`crate::open`] and a
//! [`BookSession`](crate::BookSession), which lays the chapters out afresh
//! each time it is asked.
//!
//! The package (container, OPF, manifest, spine, writing direction and the
//! table of contents from the nav or the NCX) is read by the functions in
//! `crate::package`, the same ones the full opening uses, so a book gives
//! the same title, metadata, reading order and table of contents either way.
//! Only what needs a chapter's text is left out: a table-of-contents entry
//! that points to a fragment has no character offset, and a stylesheet that
//! only a chapter links to does not set [`BookInfo::vertical`].
//!
//! The types here will change shape with the lazy-loading work that is
//! still to come, so do not build on their fields yet.

use crate::book::{Error, Metadata, Result, TocEntry};
use std::path::Path;

#[cfg(feature = "epub")]
mod imp;

/// One chapter's identity, without its body.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ChapterInfo {
    /// Archive path of the chapter document.
    pub href: String,
    /// Whether the chapter is in the main reading flow.
    pub linear: bool,
    /// Zero-based position in the spine once `itemref`s that name no
    /// manifest item are left out, the same value as
    /// [`crate::book::Chapter::spine_index`]. For a book with no such
    /// `itemref`, this is the position in the OPF `<spine>`. The spine
    /// step of an EPUB CFI is built from this value, not from the
    /// chapter index. Comic archives number their pages in order.
    pub spine_index: usize,
    /// Manifest id from the spine itemref.
    pub idref: Option<String>,
}

/// Book structure read without chapter bodies or images.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct BookInfo {
    /// Title of the book.
    pub title: String,
    /// Metadata of the package document.
    pub metadata: Metadata,
    /// The table of contents.
    pub toc: Vec<TocEntry>,
    /// The chapters in reading order, without their text.
    pub chapters: Vec<ChapterInfo>,
    /// Whether the book is fixed-layout.
    pub fixed_layout: bool,
    /// Right-to-left page progression declared in the spine.
    pub rtl: bool,
    /// Whether the book is set vertically: a right-to-left spine in a book
    /// whose language is not written right to left, or a stylesheet in the
    /// manifest with a vertical `writing-mode`. A
    /// stylesheet that only a chapter links to is not looked at without
    /// opening the chapter.
    pub vertical: bool,
    /// Archive path of the cover image, if declared.
    pub cover_href: Option<String>,
    /// Archive entry count (EPUB/CBZ).
    pub entry_count: usize,
}

impl BookInfo {
    /// Fetch one chapter's XHTML from the archive, bounded.
    pub fn load_chapter_xhtml(&self, path: &Path, chapter_index: usize) -> Result<String> {
        crate::book::guard(|| {
            let chapter = self
                .chapters
                .get(chapter_index)
                .ok_or(Error::missing("chapter index out of range"))?;
            let bytes = load_book_resource(path, &chapter.href)?;
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        })
    }
}

/// Read one archive entry by name (EPUB/CBZ/ZIP), bounded to
/// 64 MiB. The name must match an entry exactly; no path
/// traversal is possible because nothing is extracted.
///
/// Without the `epub` feature this always returns `Unsupported`.
pub fn load_book_resource(path: &Path, href: &str) -> Result<Vec<u8>> {
    #[cfg(feature = "epub")]
    return crate::book::guard(|| imp::load_book_resource_unguarded(path, href));
    #[cfg(not(feature = "epub"))]
    {
        let _ = (path, href);
        Err(Error::unsupported("epub (feature `epub` is disabled)"))
    }
}

/// Open book structure lazily. EPUB and CBZ/ZIP archives are
/// supported; other formats return an error (open them fully
/// with [`crate::open`]).
///
/// Without the `epub` feature this always returns `Unsupported`.
pub fn open_book_info(path: &Path) -> Result<BookInfo> {
    #[cfg(feature = "epub")]
    return crate::book::guard(|| imp::open_book_info_unguarded(path));
    #[cfg(not(feature = "epub"))]
    {
        let _ = path;
        Err(Error::unsupported("epub (feature `epub` is disabled)"))
    }
}

#[cfg(all(test, not(feature = "epub")))]
mod disabled_tests {
    use super::*;
    use crate::ErrorKind;

    #[test]
    fn the_functions_are_present_and_say_unsupported_without_epub() {
        let path = Path::new("none.epub");
        assert_eq!(
            open_book_info(path).unwrap_err().kind(),
            ErrorKind::Unsupported
        );
        assert_eq!(
            load_book_resource(path, "a.xhtml").unwrap_err().kind(),
            ErrorKind::Unsupported
        );
        let info = BookInfo {
            chapters: vec![ChapterInfo {
                href: "a.xhtml".into(),
                linear: true,
                spine_index: 0,
                idref: None,
            }],
            ..Default::default()
        };
        assert_eq!(
            info.load_chapter_xhtml(path, 0).unwrap_err().kind(),
            ErrorKind::Unsupported
        );
    }
}
