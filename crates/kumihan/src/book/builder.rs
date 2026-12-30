//! ファイルを開かずに本を組み立てる。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::book::prepare::{self, may_declare_fonts, scan_epub_types, SheetRead};
use crate::book::RenditionSpread;
use crate::book::*;
use crate::chapter_fonts::DataFonts;
use crate::location::BookPosition;
use crate::WritingMode;

/// One chapter given to [`BookBuilder::chapter`]: its path inside the book and
/// its XHTML.
///
/// ```
/// use hayate_kumihan::ChapterSpec;
///
/// let notes = ChapterSpec::new("notes.xhtml", "<html><body><p>Note.</p></body></html>")
///     .with_linear(false);
/// ```
#[derive(Clone)]
pub struct ChapterSpec {
    href: String,
    xhtml: String,
    linear: bool,
    idref: Option<String>,
}

impl ChapterSpec {
    /// A chapter at `href`, a path inside the book such as `text/1.xhtml`, with
    /// the document `xhtml`. Links, images and style sheets the document names
    /// are looked up relative to `href`.
    pub fn new(href: impl Into<String>, xhtml: impl Into<String>) -> Self {
        Self {
            href: href.into(),
            xhtml: xhtml.into(),
            linear: true,
            idref: None,
        }
    }

    /// A chapter at `href` made from plain text. The text is read and typeset
    /// as by [`Book::from_text`]: neither markup nor Aozora Bunko notation is
    /// read, and a line break starts a new line.
    pub fn from_text(href: impl Into<String>, text: &str) -> Self {
        Self::new(href, crate::formats::text_xhtml("", text))
    }

    /// Whether the chapter is part of the main reading flow, as the spine
    /// `linear` attribute of an EPUB says. The default is `true`.
    pub fn with_linear(mut self, linear: bool) -> Self {
        self.linear = linear;
        self
    }

    /// The manifest id of the chapter, which [`Chapter::idref`] reports.
    pub fn with_idref(mut self, idref: impl Into<String>) -> Self {
        self.idref = Some(idref.into());
        self
    }
}

impl std::fmt::Debug for ChapterSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChapterSpec")
            .field("href", &self.href)
            .field("bytes", &self.xhtml.len())
            .field("linear", &self.linear)
            .field("idref", &self.idref)
            .finish()
    }
}

/// One entry given to [`BookBuilder::toc_entry`],
/// [`BookBuilder::landmark`] or [`BookBuilder::page_list_entry`].
#[derive(Debug, Clone)]
pub struct TocItem {
    label: String,
    href: String,
    level: usize,
    epub_type: Option<String>,
    /// [`TocItem::at`] で指した位置。
    at: Option<BookPosition>,
}

impl TocItem {
    /// An entry shown as `label` that leads to `href`: the path of a chapter,
    /// optionally followed by `#` and the `id` of an element in it.
    pub fn new(label: impl Into<String>, href: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            href: href.into(),
            level: 0,
            epub_type: None,
            at: None,
        }
    }

    /// An entry shown as `label` that leads to a place counted in the chapter's
    /// plain text, for text whose elements have no `id`.
    ///
    /// The chapters are numbered in the order they were given. A position past
    /// the last chapter is reported as [`BookWarningKind::TocTargetMissing`].
    pub fn at(label: impl Into<String>, position: BookPosition) -> Self {
        Self {
            at: Some(position),
            ..Self::new(label, "")
        }
    }

    /// The depth of the entry in the table of contents. The default is 0.
    pub fn with_level(mut self, level: usize) -> Self {
        self.level = level;
        self
    }

    /// The `epub:type` of the entry, such as `bodymatter` for a landmark.
    pub fn with_epub_type(mut self, epub_type: impl Into<String>) -> Self {
        self.epub_type = Some(epub_type.into());
        self
    }
}

/// Makes a [`Book`] from chapters, style sheets and resources held in memory,
/// for text that does not come from a file.
///
/// A book is either made of XHTML chapters ([`chapter`](Self::chapter)) or of
/// pages that each show one image ([`image_page`](Self::image_page)), like a
/// comic. [`build`](Self::build) checks the parts and returns the book.
///
/// ```
/// use hayate_kumihan::{BookBuilder, ChapterSpec, TocItem};
///
/// let book = BookBuilder::new()
///     .title("Guide")
///     .common_css("body { line-height: 1.8 }")
///     .stylesheet("css/notes.css", ".note { font-size: 0.8em }")
///     .chapter_html(
///         "text/1.xhtml",
///         "<html><body><h1 id=\"a\">Start</h1><p>Text.</p></body></html>",
///     )
///     .chapter(
///         ChapterSpec::new(
///             "text/notes.xhtml",
///             "<html><head><link rel=\"stylesheet\" href=\"../css/notes.css\"/></head>\
///              <body><p class=\"note\">Note.</p></body></html>",
///         )
///         .with_linear(false),
///     )
///     .toc_entry(TocItem::new("Start", "text/1.xhtml#a"))
///     .build()?;
/// assert!(book.warnings().is_empty());
/// # Ok::<(), hayate_kumihan::Error>(())
/// ```
#[derive(Clone, Default)]
pub struct BookBuilder {
    title: String,
    language: Option<String>,
    metadata: Metadata,
    chapters: Vec<ChapterSpec>,
    common_css: Vec<String>,
    stylesheets: Vec<(String, String)>,
    images: Vec<(String, Arc<[u8]>)>,
    image_pages: Vec<String>,
    fonts: Vec<(String, Vec<u8>)>,
    cover: Option<String>,
    toc: Vec<TocItem>,
    landmarks: Vec<TocItem>,
    page_list: Vec<TocItem>,
    writing_mode: Option<WritingMode>,
    page_progression: Option<PageProgressionDirection>,
}

// 別のスレッドで組み立てる使い方ができることを、コンパイル時に確かめる。
const _: fn() = || {
    fn send<T: Send>() {}
    send::<BookBuilder>();
};

impl std::fmt::Debug for BookBuilder {
    /// Leaves the contents out and shows only counts and sizes.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fn bytes<T: AsRef<[u8]>>(items: &[(String, T)]) -> usize {
            items.iter().map(|i| i.1.as_ref().len()).sum()
        }
        f.debug_struct("BookBuilder")
            .field("chapters", &self.chapters.len())
            .field("image_pages", &self.image_pages.len())
            .field("stylesheets", &self.stylesheets.len())
            .field("images", &self.images.len())
            .field("image_bytes", &bytes(&self.images))
            .field("fonts", &self.fonts.len())
            .field("font_bytes", &bytes(&self.fonts))
            .finish_non_exhaustive()
    }
}

impl BookBuilder {
    /// A builder with nothing in it.
    pub fn new() -> Self {
        Self::default()
    }

    /// The title of the book. It is the first of the titles of the book, before
    /// the ones of [`metadata`](Self::metadata).
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    /// The metadata of the book, replacing what was given here before. What
    /// [`title`](Self::title) and [`language`](Self::language) name comes before
    /// it, whichever is called first. Without [`title`](Self::title), the title
    /// of the book is the first one of the metadata.
    pub fn metadata(mut self, metadata: Metadata) -> Self {
        self.metadata = metadata;
        self
    }

    /// The language of the book, such as `ja` or `zh-TW`. It takes the place of
    /// the language and the languages of [`metadata`](Self::metadata). It
    /// decides the forms of Han characters, whether the text is read as Latin
    /// text, the writing mode when nothing else does, and the language that is
    /// read aloud.
    pub fn language(mut self, language: impl Into<String>) -> Self {
        self.language = Some(language.into());
        self
    }

    /// Adds a chapter. Chapters are read in the order they are added.
    pub fn chapter(mut self, chapter: ChapterSpec) -> Self {
        self.chapters.push(chapter);
        self
    }

    /// Adds a chapter of the main reading flow, as
    /// `chapter(ChapterSpec::new(href, xhtml))` does.
    pub fn chapter_html(self, href: impl Into<String>, xhtml: impl Into<String>) -> Self {
        self.chapter(ChapterSpec::new(href, xhtml))
    }

    /// Adds CSS that applies to every chapter. It comes before the style sheets
    /// of a chapter, so a chapter overrides it, and several calls add up, the
    /// later one winning. A `url()` in it is looked up from the root of the
    /// book. `@import` in it is not followed, and is listed in
    /// [`Book::warnings`].
    pub fn common_css(mut self, css: impl Into<String>) -> Self {
        self.common_css.push(css.into());
        self
    }

    /// Adds a style sheet at `path`. It applies only to the chapters that name
    /// `path` with `<link>` or `@import`.
    pub fn stylesheet(mut self, path: impl Into<String>, css: impl Into<String>) -> Self {
        self.stylesheets.push((path.into(), css.into()));
        self
    }

    /// Adds an image at `href`, the path chapters refer to it by.
    pub fn image(mut self, href: impl Into<String>, bytes: impl Into<Arc<[u8]>>) -> Self {
        self.images.push((href.into(), bytes.into()));
        self
    }

    /// Adds a page that shows the image at `href`, which is given to
    /// [`image`](Self::image). The book is then a fixed-layout book like a
    /// comic archive, its pages in the order they are added, and it cannot also
    /// have chapters. One image can be shown on several pages.
    ///
    /// A comic archive turns its pages from right to left unless its
    /// `ComicInfo.xml` says otherwise. This builder turns them from left to
    /// right unless [`page_progression`](Self::page_progression) is called.
    pub fn image_page(mut self, href: impl Into<String>) -> Self {
        self.image_pages.push(href.into());
        self
    }

    /// Adds a font file at `href`. It is used by the text that asks for the
    /// family of an `@font-face` rule whose `src` names it, in
    /// [`common_css`](Self::common_css), in a style sheet that a chapter links
    /// or in a `<style>` element of a chapter.
    pub fn font(mut self, href: impl Into<String>, bytes: impl Into<Vec<u8>>) -> Self {
        self.fonts.push((href.into(), bytes.into()));
        self
    }

    /// Makes the image at `href`, which is given to [`image`](Self::image), the
    /// cover. A book of image pages takes its first page when this is not
    /// called.
    pub fn cover(mut self, href: impl Into<String>) -> Self {
        self.cover = Some(href.into());
        self
    }

    /// Adds an entry to the table of contents.
    pub fn toc_entry(mut self, item: TocItem) -> Self {
        self.toc.push(item);
        self
    }

    /// Adds an entry to the landmarks.
    pub fn landmark(mut self, item: TocItem) -> Self {
        self.landmarks.push(item);
        self
    }

    /// Adds an entry to the page list, the page numbers of a printed edition.
    pub fn page_list_entry(mut self, item: TocItem) -> Self {
        self.page_list.push(item);
        self
    }

    /// The writing mode of the book. When it is not set, it is decided as for
    /// an EPUB, from the `writing-mode` of the CSS, the page progression and the
    /// language; a book of image pages is vertical when its pages go from right
    /// to left, and [`WritingMode::Vertical`] in turn makes the pages of such a
    /// book turn from right to left.
    pub fn writing_mode(mut self, mode: WritingMode) -> Self {
        self.writing_mode = Some(mode);
        self
    }

    /// The direction in which pages turn. The default is left to right.
    pub fn page_progression(mut self, direction: PageProgressionDirection) -> Self {
        self.page_progression = Some(direction);
        self
    }

    /// The book. It has no [format](crate::BookInfo::format) and its rendition
    /// names no spread.
    ///
    /// Something that is left out without stopping the book is listed in
    /// [`Book::warnings`]: an entry of the contents that leads to no chapter, a
    /// style sheet that is named but was not given, an `@import` in the common
    /// CSS, a style sheet that no chapter reads and a font that no `@font-face`
    /// rule names.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput) when two
    /// chapters, style sheets, images, fonts or image pages have the same path,
    /// when the cover or an image page names an image that was not given, or
    /// when there are both chapters and image pages.
    /// [`ErrorKind::LimitExceeded`](crate::ErrorKind::LimitExceeded) when
    /// there are more than 5,000 chapters or image pages, a chapter or a style
    /// sheet is over 32 MiB, the chapters are over 256 MiB together, an image is
    /// over 64 MiB, the images are over 768 MiB together, the fonts are over
    /// 128 MiB together or the common CSS is over 16 MiB; and when the table of
    /// contents, the landmarks or the page list has more than 10,000 entries,
    /// or a list of the metadata more than 256.
    ///
    /// Of the common CSS and of the style sheets of a chapter, the first 4 MiB
    /// of each are read.
    pub fn build(self) -> Result<Book> {
        crate::book::guard(|| self.build_unguarded())
    }

    fn build_unguarded(self) -> Result<Book> {
        let Self {
            mut title,
            language,
            mut metadata,
            chapters,
            common_css,
            stylesheets,
            images,
            image_pages,
            fonts,
            cover,
            toc,
            landmarks,
            page_list,
            writing_mode,
            page_progression,
        } = self;
        if !chapters.is_empty() && !image_pages.is_empty() {
            return Err(Error::invalid_input("both chapters and image pages"));
        }
        if !title.is_empty() {
            metadata.titles.retain(|other| *other != title);
            metadata.titles.insert(0, title.clone());
        } else if let Some(first) = metadata.titles.first() {
            title.clone_from(first);
        }
        if let Some(language) = language {
            metadata.languages = vec![language.clone()];
            metadata.language = Some(language);
        }
        if chapters.len() > MAX_CHAPTERS {
            return Err(Error::limit_exceeded("chapter count"));
        }
        // 渡した物は黙って減らさず、誤りにする。
        for (name, count) in [
            ("table of contents", toc.len()),
            ("landmarks", landmarks.len()),
            ("page list", page_list.len()),
        ] {
            if count > MAX_TOC_ENTRIES {
                return Err(too_many(name, count, MAX_TOC_ENTRIES));
            }
        }
        let accessibility = &metadata.accessibility;
        for (name, count) in [
            ("creators", metadata.creators.len()),
            ("creator details", metadata.creator_details.len()),
            ("contributors", metadata.contributors.len()),
            ("contributor details", metadata.contributor_details.len()),
            ("subjects", metadata.subjects.len()),
            ("titles", metadata.titles.len()),
            ("languages", metadata.languages.len()),
            ("identifiers", metadata.identifiers.len()),
            ("meta properties", metadata.meta_properties.len()),
            ("access modes", accessibility.access_modes.len()),
            (
                "sets of sufficient access modes",
                accessibility.access_mode_sufficient.len(),
            ),
            (
                "access modes in one set",
                accessibility
                    .access_mode_sufficient
                    .iter()
                    .map(Vec::len)
                    .max()
                    .unwrap_or(0),
            ),
            ("accessibility features", accessibility.features.len()),
            ("accessibility hazards", accessibility.hazards.len()),
            ("conformance claims", accessibility.conforms_to.len()),
        ] {
            if count > MAX_METADATA_VALUES {
                return Err(too_many(name, count, MAX_METADATA_VALUES));
            }
        }
        let mut parts = BookParts {
            title,
            layered_css: true,
            page_progression: page_progression.unwrap_or(PageProgressionDirection::Ltr),
            ..BookParts::default()
        };

        let mut total_images = 0usize;
        for (href, bytes) in images {
            if bytes.len() as u64 > MAX_RESOURCE_BYTES {
                return Err(too_large("image size", &href));
            }
            total_images = total_images.saturating_add(bytes.len());
            if total_images > MAX_TOTAL_IMAGE_BYTES {
                return Err(Error::limit_exceeded("total image bytes"));
            }
            if parts.images.insert(normalize_str(&href), bytes).is_some() {
                return Err(refused("two images with the same path", &href));
            }
        }
        let mut total_fonts = 0usize;
        for (href, bytes) in fonts {
            total_fonts = total_fonts.saturating_add(bytes.len());
            if total_fonts > MAX_TOTAL_FONT_BYTES {
                return Err(Error::limit_exceeded("total font bytes"));
            }
            let bytes = Arc::new(bytes);
            if parts.fonts.insert(normalize_str(&href), bytes).is_some() {
                return Err(refused("two fonts with the same path", &href));
            }
        }

        let mut total_chapters = 0usize;
        let mut hrefs = HashSet::new();
        for (spine_index, spec) in chapters.into_iter().enumerate() {
            total_chapters = total_chapters.saturating_add(spec.xhtml.len());
            if spec.xhtml.len() as u64 > MAX_ENTRY_BYTES || total_chapters > MAX_TOTAL_CHAPTER_BYTES
            {
                return Err(too_large("chapter bytes", &spec.href));
            }
            let href = normalize_str(&spec.href);
            if !hrefs.insert(href.clone()) {
                return Err(refused("two chapters with the same path", &href));
            }
            let mut chapter = crate::formats::chapter(&href, spec.xhtml, spine_index);
            chapter.linear = spec.linear;
            chapter.idref = spec.idref;
            let (semantic_types, types_left_out) = scan_epub_types(&chapter.xhtml);
            chapter.semantic_types = semantic_types;
            if types_left_out {
                parts.warn(
                    BookWarningKind::LimitReached(crate::Limit::MetadataEntries),
                    None,
                );
            }
            parts.chapters.push(chapter);
        }

        // 全部の章に掛かる CSS は本全体の CSS にし、章の分はその上に重ねて解析する。
        if common_css.iter().map(String::len).sum::<usize>() > MAX_TOTAL_CSS_BYTES {
            return Err(Error::limit_exceeded("common CSS bytes"));
        }
        let mut common_css = common_css;
        let mut data_fonts = DataFonts::new(total_fonts, MAX_TOTAL_FONT_BYTES);
        for css in &mut common_css {
            data_fonts.take("", css);
            parts.css.push_str(css);
            parts.css.push('\n');
            parts.css_files.push((String::new(), css.clone()));
        }
        let mut sheets = HashMap::new();
        for (path, css) in stylesheets {
            if css.len() as u64 > MAX_ENTRY_BYTES {
                return Err(too_large("style sheet size", &path));
            }
            if sheets.insert(normalize_str(&path), css).is_some() {
                return Err(refused("two style sheets with the same path", &path));
            }
        }
        let mut warnings = Warnings::default();
        // 共通の CSS の `@import` は読まない。指した先を知らせる。
        for css in &common_css {
            let mut lost = |href: &str| {
                warnings.push(BookWarningKind::StyleSheetSkipped, Some(href));
                None
            };
            prepare::expand_css_imports(
                css,
                "",
                0,
                &mut Vec::new(),
                &mut lost,
                &mut false,
                &mut |_, _, _| {},
            );
        }
        let prepared = prepare::chapter_css(
            &parts.chapters,
            &mut parts.css_files,
            &mut data_fonts,
            &mut warnings,
            &mut |path| match sheets.get(path) {
                Some(css) => SheetRead::Found(css.clone()),
                None => SheetRead::Missing,
            },
            false,
        )?;
        parts.chapter_css = prepared.chapter_css;
        parts.font_orders = prepared.font_orders;
        data_fonts.add_to(&mut parts.fonts, &mut warnings);
        parts.warnings = warnings.0;
        let read: HashSet<&str> = parts.css_files.iter().map(|f| f.0.as_str()).collect();
        let mut unread: Vec<String> = sheets
            .keys()
            .filter(|path| !read.contains(path.as_str()))
            .cloned()
            .collect();
        unread.sort_unstable();
        for path in unread {
            parts.warn(BookWarningKind::UnusedResource, Some(&path));
        }

        // どの `@font-face` も指さない字体は、登録されない。
        if !parts.fonts.is_empty() {
            let mut named = HashSet::new();
            for (css_href, css) in &parts.css_files {
                if !may_declare_fonts(css) {
                    continue;
                }
                for face in &crate::css::StyleSheet::font_faces_of(css) {
                    for src in std::iter::once(&face.src).chain(&face.other_srcs) {
                        named.insert(resolve(css_href, src));
                    }
                }
            }
            let mut unused: Vec<String> = parts
                .fonts
                .keys()
                // `data:` の字体は、渡された物ではなく宣言そのもの。
                .filter(|href| !named.contains(*href) && !crate::data_url::is_name(href))
                .cloned()
                .collect();
            unused.sort_unstable();
            for href in unused {
                parts.warn(BookWarningKind::UnusedResource, Some(&href));
            }
        }

        for (items, target) in [
            (toc, &mut parts.toc),
            (landmarks, &mut parts.landmarks),
            (page_list, &mut parts.page_list),
        ] {
            let places: Vec<Option<BookPosition>> = items.iter().map(|item| item.at).collect();
            let raw = items
                .into_iter()
                .map(|item| (item.label, item.href, item.level, item.epub_type))
                .collect();
            *target = resolve_toc_entries(raw, &parts.chapters);
            for (entry, place) in target.iter_mut().zip(places) {
                let Some(place) = place else {
                    continue;
                };
                if let Some(chapter) = parts.chapters.get(place.chapter_index) {
                    entry.href.clone_from(&chapter.href);
                    entry.chapter_index = Some(place.chapter_index);
                    entry.at = Some(place.char_offset);
                }
            }
        }
        let lost: Vec<String> = [&parts.toc, &parts.landmarks, &parts.page_list]
            .into_iter()
            .flatten()
            .filter(|entry| entry.chapter_index.is_none())
            .map(|entry| entry.href.clone())
            .collect();
        for href in lost {
            parts.warn(BookWarningKind::TocTargetMissing, Some(&href));
        }

        for (spine_index, href) in image_pages.into_iter().enumerate() {
            let href = normalize_str(&href);
            let Some(bytes) = parts.images.get(&href) else {
                return Err(refused("an image page without its image", &href));
            };
            if spine_index >= MAX_SPINE_ITEMS {
                return Err(Error::limit_exceeded("page count"));
            }
            parts
                .fixed_layout_pages
                .push(image_page(spine_index, href, bytes));
        }
        let comic = !parts.fixed_layout_pages.is_empty();
        if comic {
            parts.fixed_layout = true;
            parts.rendition = Rendition {
                layout: Some("pre-paginated".to_string()),
                spread: Some(RenditionSpread::Auto),
                ..Rendition::default()
            };
        }

        let cover = match cover {
            Some(href) => Some(normalize_str(&href)),
            None => parts
                .fixed_layout_pages
                .first()
                .map(|page| page.href.clone()),
        };
        if let Some(href) = cover {
            let Some(bytes) = parts.images.get(&href) else {
                return Err(refused("a cover without its image", &href));
            };
            let media_type = crate::image::guess_image_media_type(&href, bytes);
            parts.cover = Some(Cover::new(href, media_type));
        }

        let rtl = parts.page_progression.is_rtl();
        parts.vertical = match writing_mode {
            Some(mode) => mode == WritingMode::Vertical,
            None if comic => rtl,
            None => {
                let declared = prepared.vertical || crate::direction::declares_vertical(&parts.css);
                crate::direction::is_vertical(declared, rtl, metadata.language.as_deref())
            }
        };
        parts.metadata = metadata;
        Ok(parts.into_book())
    }
}

/// 並びが上限を超えた誤り。どの並びが何件かと、上限を言う。
fn too_many(name: &str, count: usize, max: usize) -> Error {
    Error::new(
        ErrorKind::LimitExceeded,
        format!("limit exceeded: {count} entries in the {name}, more than {max}"),
    )
}

/// どのパスについての話かを添えた、断りのエラー。
fn refused(what: &str, path: &str) -> Error {
    Error::new(ErrorKind::InvalidInput, format!("{what}: {path}"))
}

/// どのパスについての話かを添えた、上限のエラー。
fn too_large(what: &str, path: &str) -> Error {
    let message = format!("limit exceeded: {what}: {path}");
    Error::new(ErrorKind::LimitExceeded, message)
}

/// 画像 1 枚のページ。
fn image_page(spine_index: usize, href: String, bytes: &[u8]) -> FixedLayoutPage {
    let size =
        crate::image::image_dimensions(bytes).or_else(|| crate::image::svg_dimensions(bytes));
    let (width, height) = (size.map(|s| s.0), size.map(|s| s.1));
    let media_type = crate::image::guess_image_media_type(&href, bytes);
    FixedLayoutPage {
        spine_index,
        chapter_index: None,
        href: href.clone(),
        idref: None,
        linear: true,
        width,
        height,
        image: Some(FixedLayoutImage {
            href,
            media_type,
            width,
            height,
        }),
        page_spread: None,
        text_map: None,
        has_more_than_image: false,
        reflowable: false,
        stretched: Default::default(),
    }
}
