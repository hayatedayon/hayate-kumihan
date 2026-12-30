//! 元（ファイルか読み手）から zip の項目を読む。

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom, Take};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::SystemTime;

use flate2::read::DeflateDecoder;
use zip::CompressionMethod;

use crate::book::{Book, MAX_ZIP_ENTRIES};
use crate::formats::Format;
#[cfg(feature = "epub")]
use crate::resource::{after_blank, looks_plain, Held};
use crate::{Error, ErrorKind, Result};

/// 1 度に読む大きさ。
const CHUNK: usize = 64 * 1024;

trait ReadSeek: Read + Seek + Send {}
impl<T: Read + Seek + Send> ReadSeek for T {}

type Shared = Arc<Mutex<Box<dyn ReadSeek>>>;

/// ファイルの大きさと更新時刻。開いた後に変わったかを見る。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
    /// ファイルの番号。大きさと時刻が同じ別のファイルに替わったことが分かる。
    #[cfg(unix)]
    file: (u64, u64),
}

impl Stamp {
    fn of(meta: &std::fs::Metadata) -> Self {
        Self {
            len: meta.len(),
            modified: meta.modified().ok(),
            #[cfg(unix)]
            file: {
                use std::os::unix::fs::MetadataExt;
                (meta.dev(), meta.ino())
            },
        }
    }

    /// `path` を開く前の印。元を覚える形式でなければ `None`。開く前に取るので、開いている間に
    /// 変わったファイルも、後で変わったと分かる。
    pub(crate) fn before(path: &Path, format: Format) -> Option<Self> {
        if !matches!(format, Format::Epub | Format::Webpub | Format::Zip) {
            return None;
        }
        std::fs::metadata(path).ok().map(|meta| Self::of(&meta))
    }
}

enum Origin {
    Path { path: PathBuf, stamp: Stamp },
    Reader(Shared),
}

/// 本の元。本の写しは分け合う。
pub(crate) struct Source {
    origin: Origin,
    /// 初めて呼ばれたときに作る。失敗は覚えない。
    index: OnceLock<Arc<Index>>,
}

impl fmt::Debug for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Source")
    }
}

fn keeps(book: &Book) -> bool {
    matches!(book.format, Some(Format::Epub | Format::Webpub))
}

fn attach(book: &mut Book, origin: Origin) {
    book.inner_mut().source = Some(Arc::new(Source {
        origin,
        index: OnceLock::new(),
    }));
}

/// パスから開いた本に、元を覚えさせる。
pub(crate) fn keep_path(book: &mut Book, path: &Path, stamp: Option<Stamp>) {
    let Some(stamp) = stamp.filter(|_| keeps(book)) else {
        return;
    };
    // 作業ディレクトリが変わっても同じファイルを指すようにする。
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    attach(book, Origin::Path { path, stamp });
}

/// 音声・動画か録音の指定がある EPUB と Web Publication だけが、後でファイルを読む。
fn reads_later(book: &Book, media: bool) -> bool {
    keeps(book) && (media || !book.media_overlays.is_empty())
}

/// 読み手から開いた本に、読み手を覚えさせる。音声も動画も無い本は、読み手を捨てる（読み手が
/// ファイル全体をメモリに持つことがある）。
pub(crate) fn keep_reader<R: Read + Seek + Send + 'static>(
    book: &mut Book,
    reader: R,
    media: bool,
) {
    if reads_later(book, media) {
        attach(book, Origin::Reader(Arc::new(Mutex::new(Box::new(reader)))));
    }
}

/// バイト列から開いた本に、同じ条件でファイルの写しを持たせる。
pub(crate) fn keep_bytes(book: &mut Book, bytes: &[u8], media: bool) -> Result<()> {
    if reads_later(book, media) {
        let mut copy = Vec::new();
        copy.try_reserve_exact(bytes.len())
            .map_err(|_| Error::limit_exceeded("file size"))?;
        copy.extend_from_slice(bytes);
        keep_reader(book, io::Cursor::new(copy), media);
    }
    Ok(())
}

#[cfg(feature = "epub")]
/// 頭を見るために読むバイト数。
const HEAD_BYTES: u64 = 512;

#[cfg(feature = "epub")]
/// SVG の根の要素を、注釈や宣言を飛ばして探すバイト数。
const SVG_HEAD_BYTES: u64 = 64 * 1024;

#[cfg(feature = "epub")]
/// 1 冊で頭を見るために展開するバイト数の合計。一覧表の項目の上限（10,000）の全部を
/// 512 バイトずつ見ても 5,000 KiB で、収まる。
const HEADS_BYTES: u64 = 8 * 1024 * 1024;

/// 暗号の一覧に載る項目の頭を見る。同じ項目は 1 度だけ読み、合計の上限を超えた後は、
/// 平文でないと答える。
#[cfg(feature = "epub")]
pub(crate) struct Heads {
    left: u64,
    seen: HashMap<(Box<str>, Held), Option<bool>>,
}

#[cfg(feature = "epub")]
impl Heads {
    pub(crate) fn new() -> Self {
        Self::within(HEADS_BYTES)
    }

    pub(super) fn within(left: u64) -> Self {
        Self {
            left,
            seen: HashMap::new(),
        }
    }

    /// 項目 `name` の頭が [`looks_plain`] か。読めなければ `None`。
    pub(crate) fn plain<R: Read + Seek>(
        &mut self,
        zip: &mut zip::ZipArchive<R>,
        name: &str,
        kind: Held,
    ) -> Option<bool> {
        let key = (Box::from(name), kind);
        if let Some(&answer) = self.seen.get(&key) {
            return answer;
        }
        let answer = self.read(zip, name, kind);
        self.seen.insert(key, answer);
        answer
    }

    fn read<R: Read + Seek>(
        &mut self,
        zip: &mut zip::ZipArchive<R>,
        name: &str,
        kind: Held,
    ) -> Option<bool> {
        if self.left == 0 {
            return Some(false);
        }
        let mut entry = zip.by_name(name).ok()?;
        let cap = match kind {
            Held::Image => SVG_HEAD_BYTES,
            Held::Font | Held::Document => HEAD_BYTES,
        };
        let mut head = Vec::new();
        let mut step = HEAD_BYTES;
        loop {
            let before = head.len() as u64;
            let take = step.min(self.left).min(cap - before);
            let read = (&mut entry).take(take).read_to_end(&mut head);
            let got = head.len() as u64 - before;
            self.left -= got;
            read.ok()?;
            // 画像の先は、SVG の根の要素がまだ入っていないときだけ読む。
            let more = take > 0
                && got == take
                && matches!(kind, Held::Image)
                && after_blank(&head).starts_with(b"<")
                && !crate::image::has_root_name(&head);
            if !more {
                break;
            }
            step = head.len() as u64;
        }
        Some(looks_plain(&head, kind))
    }
}

/// 元の上の読み手。位置は読み手ごとに持つ。
enum Handle {
    File(File, Stamp),
    Shared { reader: Shared, pos: u64 },
}

/// 元の読み手と、その読みが失敗したかの印。
struct Watched {
    handle: Handle,
    failed: Option<io::ErrorKind>,
}

impl Watched {
    fn changed(&self) -> bool {
        match &self.handle {
            Handle::File(file, stamp) => {
                file.metadata().is_ok_and(|meta| Stamp::of(&meta) != *stamp)
            }
            Handle::Shared { .. } => false,
        }
    }

    /// 読みの途中の失敗 `what` を、原因で分ける。
    fn blame(&self, what: impl fmt::Display) -> Error {
        if self.changed() {
            changed()
        } else if let Some(kind) = self.failed {
            Error::io(io::Error::new(kind, what.to_string()))
        } else {
            Error::corrupt(format!("resource: {what}"))
        }
    }

    fn keep<T>(&mut self, result: io::Result<T>) -> io::Result<T> {
        result.inspect_err(|error| {
            // 壊れた本の位置が、頭より前を指すことがある。読み手の失敗ではない。
            if !matches!(
                error.kind(),
                io::ErrorKind::Interrupted | io::ErrorKind::InvalidInput
            ) {
                self.failed = Some(error.kind());
            }
        })
    }
}

impl Read for Watched {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let result = match &mut self.handle {
            Handle::File(file, _) => file.read(buf),
            Handle::Shared { reader, pos } => {
                let mut reader = reader.lock().unwrap_or_else(PoisonError::into_inner);
                reader.seek(SeekFrom::Start(*pos)).and_then(|_| {
                    let read = reader.read(buf)?;
                    *pos += read as u64;
                    Ok(read)
                })
            }
        };
        self.keep(result)
    }
}

impl Seek for Watched {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let result = match &mut self.handle {
            Handle::File(file, _) => file.seek(to),
            Handle::Shared { reader, pos } => {
                let at = match to {
                    SeekFrom::Start(at) => Ok(at),
                    SeekFrom::Current(by) => pos.checked_add_signed(by).ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidInput, "seek before the beginning")
                    }),
                    SeekFrom::End(_) => reader
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .seek(to),
                };
                at.inspect(|&at| *pos = at)
            }
        };
        self.keep(result)
    }
}

fn changed() -> Error {
    Error::new(
        ErrorKind::SourceChanged,
        "the file of the book changed after it was opened",
    )
}

/// zip の項目の、読むのに要る事。
#[derive(Clone, Copy)]
struct Item {
    header_start: u64,
    compressed: u64,
    size: u64,
    crc: u32,
    method: Method,
    encrypted: bool,
}

/// 項目の圧縮。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Method {
    Stored,
    Deflated,
    Other,
}

impl From<CompressionMethod> for Method {
    fn from(method: CompressionMethod) -> Self {
        match method {
            CompressionMethod::Stored => Self::Stored,
            CompressionMethod::Deflated => Self::Deflated,
            _ => Self::Other,
        }
    }
}

#[cfg(feature = "epub")]
use crate::epub::ObfuscationKey as Key;
#[cfg(not(feature = "epub"))]
type Key = (Arc<[u8]>, u64);

/// zip の項目の表と、本の一覧表が言う事。
#[derive(Default)]
struct Index {
    items: HashMap<Box<str>, Item>,
    /// 暗号化されていて、渡さない項目。
    sealed: HashSet<String>,
    /// 難読化した項目の鍵。
    keys: HashMap<String, Key>,
    types: HashMap<String, String>,
}

impl Source {
    fn handle(&self) -> Result<Watched> {
        let handle = match &self.origin {
            Origin::Path { path, stamp } => {
                let file = File::open(path)?;
                if Stamp::of(&file.metadata()?) != *stamp {
                    return Err(changed());
                }
                Handle::File(file, *stamp)
            }
            Origin::Reader(reader) => Handle::Shared {
                reader: Arc::clone(reader),
                pos: 0,
            },
        };
        Ok(Watched {
            handle,
            failed: None,
        })
    }

    fn index(&self, book: &Book) -> Result<Arc<Index>> {
        if let Some(index) = self.index.get() {
            return Ok(Arc::clone(index));
        }
        let mut handle = self.handle()?;
        let made = build(book, &mut handle);
        // 読めない理由が元の側にあれば、そちらを返す。
        if handle.changed() {
            return Err(changed());
        }
        if let Some(kind) = handle.failed {
            return Err(Error::io(io::Error::new(kind, "cannot read the book")));
        }
        let index = Arc::new(made?);
        Ok(Arc::clone(self.index.get_or_init(|| index)))
    }

    /// `name` の項目を読む形にする。
    fn find(&self, book: &Book, name: &str) -> Result<(Arc<Index>, String, Item)> {
        let index = self.index(book)?;
        let name = super::name_of(name, |name| index.items.contains_key(name)).to_string();
        let Some(&item) = index.items.get(name.as_str()) else {
            return Err(Error::not_found("no such resource in the book"));
        };
        if item.encrypted || index.sealed.contains(&name) {
            return Err(Error::unsupported("an encrypted resource"));
        }
        Ok((index, name, item))
    }

    /// `name` の項目の読み手と、一覧表の言う種類。
    pub(super) fn entry(&self, book: &Book, name: &str) -> Result<(Entry, Option<String>)> {
        let (index, name, item) = self.find(book, name)?;
        let deflated = match item.method {
            Method::Stored => false,
            Method::Deflated => true,
            Method::Other => return Err(Error::unsupported("the compression of this resource")),
        };
        if !deflated && item.compressed != item.size {
            return Err(Error::corrupt(
                "resource: the sizes of a stored entry differ",
            ));
        }
        let mut handle = self.handle()?;
        let start = data_start(&mut handle, item.header_start)?;
        let data = if deflated {
            Data::Deflated {
                decoder: Some(Box::new(expand(handle, start, item.compressed)?)),
                done: 0,
            }
        } else {
            Data::Stored(handle)
        };
        let entry = Entry {
            data,
            start,
            compressed: item.compressed,
            len: item.size,
            want: item.crc,
            crc: flate2::Crc::new(),
            covered: 0,
            broken: false,
            key: index.keys.get(&name).cloned(),
        };
        Ok((entry, index.types.get(&name).cloned()))
    }

    /// `name` の項目を全部読む。`limit` を超える物は読まない。
    pub(super) fn read_whole(&self, book: &Book, name: &str, limit: u64) -> Result<Arc<[u8]>> {
        let (index, found, item) = self.find(book, name)?;
        if item.size > limit {
            return Err(Error::limit_exceeded("resource size"));
        }
        if item.method == Method::Other {
            let mut bytes = self.read_by_zip(&found, limit)?;
            if let Some((key, count)) = index.keys.get(&found) {
                restore(&mut bytes, 0, key, *count);
            }
            return Ok(bytes.into());
        }
        let (mut entry, _) = self.entry(book, name)?;
        // 申告の大きさを先に取らず、読めた分だけ伸ばす。
        let mut bytes = Vec::new();
        let mut chunk = vec![0; CHUNK];
        loop {
            crate::cancel::check()?;
            let read = entry
                .read_at(bytes.len() as u64, &mut chunk)
                .map_err(library_error)?;
            if read == 0 {
                break;
            }
            bytes.extend_from_slice(&chunk[..read]);
        }
        Ok(bytes.into())
    }

    /// ほかの圧縮の項目は、zip の読み手で読む。
    fn read_by_zip(&self, name: &str, limit: u64) -> Result<Vec<u8>> {
        let mut handle = self.handle()?;
        let read = (|| {
            let mut zip = zip::ZipArchive::new(BufReader::new(&mut handle)).map_err(Error::zip)?;
            let file = zip.by_name(name).map_err(Error::zip)?;
            let mut bytes = Vec::new();
            crate::cancel::Stoppable(file)
                .take(limit + 1)
                .read_to_end(&mut bytes)
                .map_err(|error| Error::corrupt(format!("resource: {error}")))?;
            if bytes.len() as u64 > limit {
                return Err(Error::limit_exceeded("resource size"));
            }
            Ok(bytes)
        })();
        read.map_err(|error| {
            if handle.changed() || handle.failed.is_some() {
                handle.blame(&error)
            } else {
                error
            }
        })
    }
}

/// `read` の誤りに入れたライブラリの誤り。
fn library_error(error: io::Error) -> Error {
    let kind = error.kind();
    match error.into_inner().map(|inner| inner.downcast::<Error>()) {
        Some(Ok(error)) => *error,
        _ => Error::io(io::Error::from(kind)),
    }
}

/// ライブラリの誤りを `read` の誤りにする。
fn read_error(error: Error) -> io::Error {
    let kind = match error.kind() {
        ErrorKind::Corrupt => io::ErrorKind::InvalidData,
        _ => error.io_error_kind().unwrap_or(io::ErrorKind::Other),
    };
    io::Error::new(kind, error)
}

/// 項目の中身の始まり。
fn data_start(handle: &mut Watched, header_start: u64) -> Result<u64> {
    let mut header = [0u8; 30];
    let read = handle
        .seek(SeekFrom::Start(header_start))
        .and_then(|_| handle.read_exact(&mut header));
    if let Err(error) = read {
        return Err(handle.blame(error));
    }
    if header[..4] != [b'P', b'K', 3, 4] {
        return Err(handle.blame("a damaged zip entry"));
    }
    let name = u16::from_le_bytes([header[26], header[27]]);
    let extra = u16::from_le_bytes([header[28], header[29]]);
    header_start
        .checked_add(30 + u64::from(name) + u64::from(extra))
        .ok_or_else(|| Error::corrupt("resource: a damaged zip entry"))
}

type Decoder = DeflateDecoder<BufReader<Take<Watched>>>;

fn expand(mut handle: Watched, start: u64, compressed: u64) -> Result<Decoder> {
    if let Err(error) = handle.seek(SeekFrom::Start(start)) {
        return Err(handle.blame(error));
    }
    Ok(DeflateDecoder::new(BufReader::with_capacity(
        CHUNK,
        handle.take(compressed),
    )))
}

enum Data {
    Stored(Watched),
    /// `done` は展開した所。`decoder` は、作り直しに失敗したときだけ `None`。
    Deflated {
        decoder: Option<Box<Decoder>>,
        done: u64,
    },
}

/// zip の項目 1 つの読み手。
pub(super) struct Entry {
    data: Data,
    start: u64,
    compressed: u64,
    len: u64,
    want: u32,
    /// 頭から `covered` バイトまでの照合の値。
    crc: flate2::Crc,
    covered: u64,
    /// 中身が申告と違うと分かった。
    broken: bool,
    key: Option<Key>,
}

/// 難読化を解く。`bytes` は項目の `from` バイト目から。
fn restore(bytes: &mut [u8], from: u64, key: &[u8], count: u64) {
    for (at, byte) in (from..count).zip(bytes) {
        *byte ^= key[(at % key.len() as u64) as usize];
    }
}

impl Entry {
    pub(super) fn len(&self) -> u64 {
        self.len
    }

    pub(super) fn read_at(&mut self, at: u64, buf: &mut [u8]) -> io::Result<usize> {
        if self.broken {
            return Err(read_error(Error::corrupt("resource: damaged")));
        }
        if at >= self.len || buf.is_empty() {
            return Ok(0);
        }
        crate::cancel::check().map_err(read_error)?;
        let room = usize::try_from(self.len - at).map_or(CHUNK, |left| left.min(CHUNK));
        let want = buf.len().min(room);
        let buf = &mut buf[..want];
        let read = match &mut self.data {
            Data::Stored(handle) => {
                if handle.changed() {
                    return Err(read_error(changed()));
                }
                let Some(from) = self.start.checked_add(at) else {
                    return Err(read_error(Error::corrupt("resource: a damaged zip entry")));
                };
                let read = handle
                    .seek(SeekFrom::Start(from))
                    .and_then(|_| handle.read(buf));
                match read {
                    Ok(0) => return Err(read_error(handle.blame("shorter than declared"))),
                    Ok(read) => read,
                    Err(error) => return Err(read_error(handle.blame(error))),
                }
            }
            Data::Deflated { decoder, done } => {
                if *done > at {
                    // 戻るには頭から展開し直す。
                    let Some(old) = decoder.take() else {
                        return Err(read_error(Error::corrupt("resource: damaged")));
                    };
                    let handle = (*old).into_inner().into_inner().into_inner();
                    *decoder = Some(Box::new(
                        expand(handle, self.start, self.compressed).map_err(read_error)?,
                    ));
                    *done = 0;
                }
                let Some(decoder) = decoder else {
                    return Err(read_error(Error::corrupt("resource: damaged")));
                };
                let mut skip = [0u8; 8 * 1024];
                while *done < at {
                    crate::cancel::check().map_err(read_error)?;
                    let step =
                        usize::try_from(at - *done).map_or(skip.len(), |n| n.min(skip.len()));
                    *done += expanded(decoder, &mut skip[..step])? as u64;
                }
                let read = expanded(decoder, buf)?;
                *done += read as u64;
                // 申告より長い項目は、最後で分かる。
                if *done == self.len && matches!(decoder.read(&mut [0]), Ok(1..)) {
                    self.broken = true;
                    return Err(read_error(Error::corrupt("resource: longer than declared")));
                }
                read
            }
        };
        if at == self.covered {
            self.crc.update(&buf[..read]);
            self.covered += read as u64;
            if self.covered == self.len && self.crc.sum() != self.want {
                self.broken = true;
                return Err(read_error(Error::corrupt("resource: check value differs")));
            }
        }
        if let Some((key, count)) = &self.key {
            restore(&mut buf[..read], at, key, *count);
        }
        Ok(read)
    }
}

/// 展開した続きを 1 バイト以上読む。
fn expanded(decoder: &mut Decoder, buf: &mut [u8]) -> io::Result<usize> {
    let handle = decoder.get_ref().get_ref().get_ref();
    if handle.changed() {
        return Err(read_error(changed()));
    }
    match decoder.read(buf) {
        Ok(read) if read > 0 => Ok(read),
        other => {
            let handle = decoder.get_ref().get_ref().get_ref();
            let what = other.map_or_else(|e| e.to_string(), |_| "shorter than declared".into());
            Err(read_error(handle.blame(what)))
        }
    }
}

/// zip の項目の表を作り、本の一覧表を読み直す。
fn build(book: &Book, handle: &mut Watched) -> Result<Index> {
    let mut zip = zip::ZipArchive::new(BufReader::new(handle)).map_err(Error::zip)?;
    if zip.len() > MAX_ZIP_ENTRIES {
        return Err(Error::limit_exceeded("zip entry count"));
    }
    let mut index = Index::default();
    for i in 0..zip.len() {
        crate::cancel::check()?;
        let entry = zip.by_index_data(i).map_err(Error::zip)?;
        let Ok(name) = entry.name() else { continue };
        index.items.insert(
            name.into(),
            Item {
                header_start: entry.header_start(),
                compressed: entry.compressed_size(),
                size: entry.size(),
                crc: entry.crc32(),
                method: entry.compression().into(),
                encrypted: entry.encrypted(),
            },
        );
    }
    match book.format {
        #[cfg(feature = "epub")]
        Some(Format::Epub) => {
            let Some(rendition) = book.renditions.get(book.selected_rendition) else {
                return Err(Error::missing("package document"));
            };
            let package = crate::epub::resource_facts(&mut zip, &rendition.package_href)?;
            index.sealed = package.sealed;
            index.types = package.types;
            index.keys = package.keys;
        }
        #[cfg(feature = "web")]
        Some(Format::Webpub) => {
            (index.types, index.sealed) = crate::formats::webpub_resource_facts(&mut zip)?;
        }
        _ => {}
    }
    Ok(index)
}
