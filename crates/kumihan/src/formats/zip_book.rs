//! A plain `.zip`: Aozora text with illustrations, comic images, or one text file.

use super::*;

/// `.zip` が青空文庫・コミック・単独のテキストのどれか、開けないか。
///
/// 規則は Hayate Reader・Hayate Library と同じで、`tests/vectors/zip-kind.json` が見本。
/// 隠しファイル (名前のどこかの部分が `.` で始まる、`__MACOSX` の下) とフォルダは数えない。
/// `.txt` が 1 つで青空文庫形式なら青空文庫。複数の `.txt` のどれかが青空文庫形式なら、ほかが
/// 説明か別作品かを決められないので開かない。それ以外は、画像が 10 枚以上、または `.txt` が
/// 無く画像が 1 枚以上ならコミック。残る `.txt` が 1 つなら直接の `.txt` と同じ経路でテキストと
/// して開き、複数なら開かない。テキストも画像も無ければ本ではない。
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ZipKind {
    /// 青空文庫のテキスト (項目の名前と中身)
    Aozora(String, Vec<u8>),
    /// 青空文庫形式ではない単独のテキスト (`.txt` と同じ経路で開く)
    Text(String, Vec<u8>),
    Comic,
    /// `.txt` が複数あり、青空文庫形式の作品を含むか、コミックにする画像が足りない
    ManyTexts,
    /// `.txt` も画像も無い
    NoBook,
}

/// `.txt` がどれも青空文庫の形式ではないときに、コミックとみなす画像の最少の数
pub(crate) const MIN_PAGES_WITH_TEXT: usize = 10;
/// zip 1 つの項目の数の上限。細工した zip に、項目の一覧を際限なく作らせない。Hayate Library の
/// `MAX_ENTRIES` と同じ
pub(crate) const MAX_ZIP_KIND_ENTRIES: usize = 20_000;
/// zip 1 つの `.txt` の数の上限。ふつうは作品 1 つ (説明が付いても数個)。Library の
/// `MAX_TEXT_ENTRIES` と同じ
pub(crate) const MAX_ZIP_TEXT_ENTRIES: usize = 256;
/// zip 1 つで `.txt` を実際に展開してよい量の合計の上限。項目 1 つの上限 ([`MAX_FILE_BYTES`]) の
/// 2 つ分。Library の `MAX_TOTAL_TEXT_BYTES` と同じ
pub(crate) const MAX_ZIP_TOTAL_TEXT_BYTES: u64 = 2 * MAX_FILE_BYTES;
/// コミックとして数える画像の数の上限
pub(crate) const MAX_ZIP_PAGES: usize = 10_000;

/// 数える `.txt` の項目か。名前は信頼できないので、見分けにだけ使い、パスとしては使わない
pub(crate) fn is_zip_text_entry(name: &str) -> bool {
    !name.ends_with('/')
        && !name
            .split(['/', '\\'])
            .any(|part| part.starts_with('.') || part == "__MACOSX")
        && Path::new(name)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("txt"))
}

/// コミックのページとして数える項目か (jpg・jpeg・png・gif・webp)
pub(crate) fn is_zip_page_entry(name: &str) -> bool {
    !name.ends_with('/')
        && Path::new(name).extension().is_some_and(|extension| {
            ["jpg", "jpeg", "png", "gif", "webp"]
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
        && !name
            .split('/')
            .any(|part| part.starts_with('.') || part == "__MACOSX")
}

/// 項目の `.txt` を読む。大きさは、宣言を信じず、読み出す量で止める
pub(crate) fn read_zip_text<R: Read + std::io::Seek>(
    zip: &mut zip::ZipArchive<R>,
    index: usize,
    budget: &mut u64,
) -> Result<Vec<u8>> {
    let entry = zip.by_index(index).map_err(Error::zip)?;
    if entry.size() > MAX_FILE_BYTES {
        return Err(Error::limit_exceeded("zip text entry size"));
    }
    let limit = MAX_FILE_BYTES.min(*budget);
    let cap = entry.size().min(limit).min(4 * 1024 * 1024) as usize;
    let mut bytes = Vec::with_capacity(cap);
    crate::cancel::Stoppable(entry)
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    let read = bytes.len() as u64;
    if read > MAX_FILE_BYTES || read > *budget {
        return Err(Error::limit_exceeded("zip text entry size"));
    }
    *budget -= read;
    Ok(bytes)
}

pub(crate) fn classify_zip<R: Read + std::io::Seek>(
    zip: &mut zip::ZipArchive<R>,
) -> Result<ZipKind> {
    if zip.len() > MAX_ZIP_KIND_ENTRIES {
        return Err(Error::limit_exceeded("zip entry count"));
    }
    let mut texts: Vec<usize> = Vec::new();
    let mut pictures = 0usize;
    for index in 0..zip.len() {
        crate::cancel::check()?;
        // 名前が UTF-8 でも CP437 でも読めない項目は、名前で見分けられないので数えない
        let Some(Ok(name)) = zip.name_for_index(index) else {
            continue;
        };
        if is_zip_text_entry(&name) {
            texts.push(index);
        } else if pictures < MAX_ZIP_PAGES && is_zip_page_entry(&name) {
            pictures += 1;
        }
    }
    if texts.len() > MAX_ZIP_TEXT_ENTRIES {
        return Err(Error::limit_exceeded("zip text entry count"));
    }
    let mut budget = MAX_ZIP_TOTAL_TEXT_BYTES;
    let mut single_text = None;
    for &index in &texts {
        crate::cancel::check()?;
        let bytes = read_zip_text(zip, index, &mut budget)?;
        let name = zip
            .name_for_index(index)
            .and_then(std::result::Result::ok)
            .ok_or(Error::missing("zip text entry name"))?
            .into_owned();
        if crate::aozora::looks_like_aozora(&bytes) {
            // 凡例や底本の無い短い作品もある。残りを説明と決めて黙って捨てない。
            return Ok(if texts.len() == 1 {
                ZipKind::Aozora(name, bytes)
            } else {
                ZipKind::ManyTexts
            });
        }
        if texts.len() == 1 {
            single_text = Some((name, bytes));
        }
    }
    Ok(
        if pictures >= MIN_PAGES_WITH_TEXT || (texts.is_empty() && pictures > 0) {
            ZipKind::Comic
        } else if let Some((name, bytes)) = single_text {
            ZipKind::Text(name, bytes)
        } else if texts.len() > 1 {
            ZipKind::ManyTexts
        } else {
            ZipKind::NoBook
        },
    )
}

/// What an archive on disk is: an EPUB (it has `META-INF/container.xml`,
/// whatever its extension) or one of the plain-ZIP kinds. Both the full
/// opening and the lazy opening ask this one question, so a `.zip` is never
/// an EPUB for one and a comic for the other.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ArchiveKind {
    Epub,
    Zip(ZipKind),
}

pub(crate) fn classify_archive<R: Read + std::io::Seek>(
    zip: &mut zip::ZipArchive<R>,
) -> Result<ArchiveKind> {
    if zip.by_name("META-INF/container.xml").is_ok() {
        return Ok(ArchiveKind::Epub);
    }
    classify_zip(zip).map(ArchiveKind::Zip)
}

/// Open a plain `.zip` with the same discrimination as Hayate
/// Reader. An EPUB inside is handled by the caller; here a
/// single Aozora text (with its illustrations) wins over
/// images, many images make a comic, and an ambiguous archive
/// is an error rather than a guess.
pub(crate) fn open_zip_book(path: &Path) -> Result<BookParts> {
    crate::book::guard(|| open_zip_book_unguarded(path))
}

pub(crate) fn open_zip_book_unguarded(path: &Path) -> Result<BookParts> {
    crate::cancel::watched(std::fs::File::open(path)?, |file| {
        let mut zip = zip::ZipArchive::new(file).map_err(Error::zip)?;
        let kind = classify_zip(&mut zip)?;
        open_zip_kind(
            path,
            zip,
            kind,
            crate::OpenOptions::default().image_byte_limit(),
        )
    })
}

/// Open a `.zip` held in memory, telling an EPUB from the plain-ZIP kinds the
/// same way as a file ([`classify_archive`]).
#[cfg_attr(not(feature = "epub"), allow(unused_variables))]
pub(crate) fn open_zip_bytes(bytes: &[u8], options: &crate::OpenOptions) -> Result<BookParts> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(Error::zip)?;
    let no_title = Path::new(super::NO_TITLE);
    match classify_archive(&mut zip)? {
        #[cfg(feature = "epub")]
        ArchiveKind::Epub => crate::epub::open_epub_bytes(bytes, options),
        #[cfg(not(feature = "epub"))]
        ArchiveKind::Epub => Err(super::stub::disabled!("epub")),
        ArchiveKind::Zip(ZipKind::Aozora(name, text) | ZipKind::Text(name, text)) => {
            Ok(crate::aozora::open_zip_text(no_title, &text, &name, zip))
        }
        #[cfg(feature = "comic")]
        ArchiveKind::Zip(ZipKind::Comic) => crate::comic::open_cbz_reader(
            std::io::Cursor::new(bytes),
            no_title,
            options.image_byte_limit(),
        ),
        #[cfg(not(feature = "comic"))]
        ArchiveKind::Zip(ZipKind::Comic) => Err(super::stub::disabled!("comic")),
        ArchiveKind::Zip(ZipKind::ManyTexts) => Err(Error::missing("a single text in the zip")),
        ArchiveKind::Zip(ZipKind::NoBook) => Err(Error::missing("zip book contents")),
    }
}

/// Open a plain `.zip` whose kind is already known.
#[cfg_attr(not(feature = "comic"), allow(unused_variables))] // 画像の上限は漫画の zip だけ
pub(crate) fn open_zip_kind<R: Read + std::io::Seek>(
    path: &Path,
    zip: zip::ZipArchive<R>,
    kind: ZipKind,
    max_image_bytes: usize,
) -> Result<BookParts> {
    match kind {
        ZipKind::Aozora(name, bytes) | ZipKind::Text(name, bytes) => {
            Ok(crate::aozora::open_zip_text(path, &bytes, &name, zip))
        }
        #[cfg(feature = "comic")]
        ZipKind::Comic => crate::comic::open_cbz(path, max_image_bytes),
        #[cfg(not(feature = "comic"))]
        ZipKind::Comic => Err(super::stub::disabled!("comic")),
        ZipKind::ManyTexts => Err(Error::missing("a single text in the zip")),
        ZipKind::NoBook => Err(Error::missing("zip book contents")),
    }
}
