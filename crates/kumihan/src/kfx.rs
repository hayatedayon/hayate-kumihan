//! KFX (Kindle Format 10) reading, DRM-free books only.
//!
//! KFX is Amazon's Ion-binary ebook format: a `CONT` container
//! (little-endian header, entity index table, document symbol
//! table) holding typed entities — book metadata, reading
//! orders, sections, storylines, text content, styles,
//! navigation and resources — each wrapped in an `ENTY`
//! envelope around an Ion 1.0 binary value. This module is a
//! clean-room reader for the reflowable subset: it parses Ion
//! and the container itself and converts storylines into the
//! same [`Book`] shape (chapters of XHTML) as every other
//! format, so layout/search/CFI work unchanged.
//!
//! The available open-source KFX implementations (jhowell's
//! Calibre KFX Input/Output `kfxlib`, boko, kfxgen, deckle)
//! are all GPL-3.0, which cannot be combined with this MIT
//! core, and libmobi/KindleUnpack do not read KFX. Symbol IDs
//! below are therefore only the small set this reader needs,
//! identified from the format structure; unknown entities and
//! fields are ignored rather than guessed at.
//!
//! DRM-encrypted books (container `bcDRMScheme`, per-entity
//! DRM flags, or voucher/ProtectedData markers) are rejected
//! with a clear error; no decryption is attempted. DRM-free
//! KFX exists in the wild: Kindle Previewer / Kindle Create
//! output and Calibre KFX Output conversions of personal
//! documents, plus Amazon deliveries of DRM-free titles.
//!
//! A KFX-ZIP may also be a fragmented delivery: several
//! `CONT` containers, each holding a subset of the entities
//! and its own document symbol table, so the same local
//! symbol ID can mean different names in different fragments.
//! Fragments are merged by remapping every local symbol
//! through its name into one unified symbol table (see
//! [`merge_containers`]); shared YJ symbol IDs keep their
//! meaning, and a local ID with no name in its fragment's
//! table gets a fresh unified ID per fragment, so unnamed
//! symbols from different fragments are never conflated.

use crate::book::RenditionSpread;
use crate::book::Warnings;
use crate::book::{BookParts, ChapterPart};
use crate::book::{
    BookWarningKind, Cover, Error, FixedLayoutImage, FixedLayoutPage, Metadata,
    PageProgressionDirection, PageSpreadSide, PublicationRendition, Rendition, Result, TocEntry,
    MAX_TOC_ENTRIES,
};
use crate::formats::{escape_html, push_escaped};
use crate::formats::{KfxHeader, KFX_HEADER_BYTES};
use crate::image::image_dimensions;
use std::borrow::Cow;
use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::io::{Read, Seek};
use std::path::Path;
use std::sync::Arc;

pub(crate) const MAX_FILE_BYTES: u64 = crate::formats::MAX_KFX_BYTES;
const MAX_ENTITIES: usize = 100_000;
/// ファイルから開くとき、生のメディアの封筒を読むために先に読む大きさ。
const ENVELOPE_PEEK: usize = 4096;
const MAX_ION_NODES: usize = 2_000_000;
const MAX_ION_DEPTH: usize = 64;
const MAX_TEXT_BYTES: usize = 256 * 1024 * 1024;
const MAX_CHAPTERS: usize = 5_000;
/// The archive directory the converted chapters and images
/// live in. Chapters link to images and to each other with
/// paths relative to it.
const KFX_DIR: &str = "kfx";
const MAX_IMAGE_BYTES: usize = 64 * 1024 * 1024;
const MAX_TOTAL_IMAGE_BYTES: usize = 768 * 1024 * 1024;
/// Cap on the shared (YJ) symbol table size a container may
/// declare. The real table ends at 851; anything wildly
/// larger is a corrupt/hostile symbol table, and unified IDs
/// are allocated above this bound when merging fragments.
const MAX_SHARED_SYMBOL_ID: u64 = 1_000_000;
/// Cap on distinct symbols (named plus unnamed) in the
/// unified table built when merging fragments, aligned with
/// the per-value Ion node cap.
const MAX_SYMBOLS: usize = 2_000_000;

// Entity types (shared YJ symbol IDs).
const T_CONTENT: u64 = 145;
const T_STYLE: u64 = 157;
const T_EXTERNAL_RESOURCE: u64 = 164;
const T_METADATA: u64 = 258;
const T_STORYLINE: u64 = 259;
const T_SECTION: u64 = 260;
const T_ANCHOR: u64 = 266;
const T_RUBY_READINGS: u64 = 756;
const T_BOOK_NAVIGATION: u64 = 389;
/// A navigation container kept as an entity of its own, which the
/// navigation entity names by symbol.
const T_NAV_CONTAINER: u64 = 391;
const T_BC_RAW_MEDIA: u64 = 417;
/// bcRawFont: the bytes of an embedded font, not Ion.
const T_BC_RAW_FONT: u64 = 418;
const T_BOOK_METADATA: u64 = 490;
const T_DOCUMENT_DATA: u64 = 538;

// Field IDs.
const F_NAME: u64 = 4;
const F_FONT_FAMILY: u64 = 11;
const F_FONT_STYLE: u64 = 12;
const F_FONT_WEIGHT: u64 = 13;
const F_FONT_SIZE: u64 = 16;
const F_TEXT_COLOR: u64 = 19;
const F_MARGIN_TOP: u64 = 47;
const F_MARGIN_BOTTOM: u64 = 49;
const F_PAGE_TEMPLATES: u64 = 141;
const F_STYLE_EVENTS: u64 = 142;
const F_OFFSET: u64 = 143;
const F_LENGTH: u64 = 144;
const F_CONTENT: u64 = 145;
const F_CONTENT_LIST: u64 = 146;
const F_TABLE_COLUMN_SPAN: u64 = 148;
const F_TABLE_ROW_SPAN: u64 = 149;
const F_HEADER: u64 = 151;
const F_ID: u64 = 155;
const F_STYLE: u64 = 157;
const F_TYPE: u64 = 159;
const F_MIME: u64 = 162;
const F_LOCATION: u64 = 165;
const F_READING_ORDERS: u64 = 169;
const F_SECTIONS: u64 = 170;
const F_STYLE_NAME: u64 = 173;
const F_SECTION_NAME: u64 = 174;
const F_RESOURCE_NAME: u64 = 175;
const F_STORY_NAME: u64 = 176;
#[allow(dead_code)]
const F_READING_ORDER_NAME: u64 = 178;
const F_LINK_TO: u64 = 179;
const F_ANCHOR_NAME: u64 = 180;
const F_URI: u64 = 186;
const F_POSITION: u64 = 183;
const F_DIRECTION: u64 = 192;
const F_NAV_TYPE: u64 = 235;
const F_REPRESENTATION: u64 = 241;
const F_LABEL: u64 = 244;
const F_TARGET_POSITION: u64 = 246;
const F_ENTRIES: u64 = 247;
const F_METADATA: u64 = 258;
const F_UNIT: u64 = 306;
const F_VALUE: u64 = 307;
const F_NAV_CONTAINERS: u64 = 392;
const F_INDEX: u64 = 403;
const F_BC_COMPR_TYPE: u64 = 410;
const F_BC_DRM_SCHEME: u64 = 411;
const F_BC_INDEX_TAB_OFFSET: u64 = 413;
const F_BC_INDEX_TAB_LENGTH: u64 = 414;
const F_BC_DOC_SYMBOL_OFFSET: u64 = 415;
const F_BC_DOC_SYMBOL_LENGTH: u64 = 416;
const F_CATEGORISED_METADATA: u64 = 491;
const F_KEY: u64 = 492;
#[allow(dead_code)]
const F_CATEGORY: u64 = 495;
const F_WRITING_MODE: u64 = 560;
const F_ALT_TEXT: u64 = 584;
const F_RUBY_GROUP: u64 = 757;
const F_RUBY_INDEX: u64 = 758;
const F_RUBY_PARTS: u64 = 759;
const F_HEADING_LEVEL: u64 = 790;

// Symbol values.
const SYM_TEXT: u64 = 269;
const SYM_CONTAINER: u64 = 270;
const SYM_IMAGE: u64 = 271;
const SYM_LIST: u64 = 276;
const SYM_LIST_ITEM: u64 = 277;
const SYM_TABLE: u64 = 278;
const SYM_TABLE_ROW: u64 = 279;
const SYM_SIDEBAR: u64 = 280;
const SYM_FOOTNOTE: u64 = 281;
const SYM_FIGURE: u64 = 282;
const SYM_INLINE: u64 = 283;
const SYM_TOC: u64 = 212;
/// The page direction (field 192 of the document data) that
/// turns pages right to left. 376 turns them left to right,
/// and 377 is not read as a direction. The meaning of 375 is
/// inferred, not documented. The direction of vertical text
/// comes from the writing mode, not from this field.
const SYM_PAGE_RTL: u64 = 375;
const SYM_BOLD: u64 = 361;
const SYM_ITALIC: u64 = 362;
/// Horizontal writing (field 560); 559 is vertical writing.
const SYM_HORIZONTAL_TB: u64 = 557;
const UNIT_EM: u64 = 308;
const UNIT_REM: u64 = 505;

/// One parsed Ion 1.0 binary value. Symbols stay as IDs; the
/// document symbol table only names local symbols (section,
/// storyline, style and resource names), which is all the
/// conversion needs to resolve.
#[derive(Debug, Clone, PartialEq)]
enum Ion {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Symbol(u64),
    Str(String),
    Blob(Vec<u8>),
    List(Vec<Ion>),
    Struct(Vec<(u64, Ion)>),
    Annotated(Vec<u64>, Box<Ion>),
}

impl Ion {
    fn as_struct(&self) -> Option<&[(u64, Ion)]> {
        match self {
            Ion::Struct(fields) => Some(fields),
            Ion::Annotated(_, inner) => inner.as_struct(),
            _ => None,
        }
    }
    fn as_list(&self) -> Option<&[Ion]> {
        match self {
            Ion::List(items) => Some(items),
            Ion::Annotated(_, inner) => inner.as_list(),
            _ => None,
        }
    }
    fn as_str(&self) -> Option<&str> {
        match self {
            Ion::Str(s) => Some(s),
            _ => None,
        }
    }
    fn as_bool(&self) -> Option<bool> {
        match self {
            Ion::Bool(v) => Some(*v),
            Ion::Annotated(_, inner) => inner.as_bool(),
            _ => None,
        }
    }
    fn as_symbol(&self) -> Option<u64> {
        match self {
            Ion::Symbol(id) => Some(*id),
            _ => None,
        }
    }
    /// A symbol ID, or an integer that can be one.
    fn as_id(&self) -> Option<u64> {
        match self {
            Ion::Symbol(id) => Some(*id),
            Ion::Int(v) => u64::try_from(*v).ok(),
            _ => None,
        }
    }
    fn as_int(&self) -> Option<i64> {
        match self {
            Ion::Int(v) => Some(*v),
            Ion::Float(v) => Some(*v as i64),
            _ => None,
        }
    }
    fn as_f64(&self) -> Option<f64> {
        match self {
            Ion::Float(v) => Some(*v),
            Ion::Int(v) => Some(*v as f64),
            _ => None,
        }
    }
    fn field(&self, id: u64) -> Option<&Ion> {
        self.as_struct()?
            .iter()
            .find(|(fid, _)| *fid == id)
            .map(|(_, v)| v)
    }
}

struct IonParser<'a> {
    /// 読んだ注釈の記号の数。
    annotations: usize,
    bytes: &'a [u8],
    pos: usize,
    nodes: usize,
    /// 値と注釈の記号の数がこれを超える前にやめる。
    limit: usize,
    /// `limit` でやめた。
    over: bool,
    /// 配列と辞書の余りの確保を返す。一部読みは、覚える値の重さを抑える。
    tight: bool,
}

impl<'a> IonParser<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            pos: 0,
            nodes: 0,
            annotations: 0,
            limit: usize::MAX,
            over: false,
            tight: false,
        }
    }

    /// [`IonParser::limit`] を超えるなら、確保する前にやめる。
    fn within_limit(&mut self) -> Result<()> {
        if self.nodes + self.annotations > self.limit {
            self.over = true;
            return Err(Error::limit_exceeded("ion values"));
        }
        Ok(())
    }

    fn var_uint(&mut self, end: usize) -> Result<u64> {
        let mut value: u64 = 0;
        loop {
            let byte = *self
                .bytes
                .get(self.pos)
                .filter(|_| self.pos < end)
                .ok_or(Error::missing("ion varuint"))?;
            self.pos += 1;
            value = value
                .checked_shl(7)
                .and_then(|v| v.checked_add((byte & 0x7f) as u64))
                .ok_or(Error::limit_exceeded("ion varuint"))?;
            if byte & 0x80 != 0 {
                return Ok(value);
            }
        }
    }

    fn var_int(&mut self, end: usize) -> Result<i64> {
        let first = *self
            .bytes
            .get(self.pos)
            .filter(|_| self.pos < end)
            .ok_or(Error::missing("ion varint"))?;
        self.pos += 1;
        let negative = first & 0x40 != 0;
        let mut magnitude = (first & 0x3f) as u64;
        if first & 0x80 == 0 {
            loop {
                let byte = *self
                    .bytes
                    .get(self.pos)
                    .filter(|_| self.pos < end)
                    .ok_or(Error::missing("ion varint"))?;
                self.pos += 1;
                magnitude = magnitude
                    .checked_shl(7)
                    .and_then(|v| v.checked_add((byte & 0x7f) as u64))
                    .ok_or(Error::limit_exceeded("ion varint"))?;
                if byte & 0x80 != 0 {
                    break;
                }
            }
        }
        let value = i64::try_from(magnitude).unwrap_or(i64::MAX);
        Ok(if negative { -value } else { value })
    }

    /// Parse one value bounded by `end`. A leading Ion binary
    /// version marker is skipped.
    fn value(&mut self, end: usize, depth: usize) -> Result<Ion> {
        if depth > MAX_ION_DEPTH {
            return Err(Error::limit_exceeded("ion depth"));
        }
        self.nodes += 1;
        if self.nodes > MAX_ION_NODES {
            return Err(Error::limit_exceeded("ion node count"));
        }
        self.within_limit()?;
        if self.bytes.get(self.pos..self.pos + 4) == Some(b"\xe0\x01\x00\xea") {
            self.pos += 4;
        }
        let descriptor = *self
            .bytes
            .get(self.pos)
            .filter(|_| self.pos < end)
            .ok_or(Error::missing("ion value"))?;
        self.pos += 1;
        let typ = descriptor >> 4;
        let mut len = (descriptor & 0x0f) as usize;
        if len == 15 {
            return Ok(Ion::Null);
        }
        if typ == 1 {
            return Ok(Ion::Bool(len != 0));
        }
        if len == 14 {
            len = usize::try_from(self.var_uint(end)?)
                .map_err(|_| Error::limit_exceeded("ion length"))?;
        }
        let value_end = self
            .pos
            .checked_add(len)
            .filter(|e| *e <= end && *e <= self.bytes.len())
            .ok_or(Error::missing("ion value range"))?;
        let payload = &self.bytes[self.pos..value_end];
        let result = match typ {
            2 | 3 => {
                let magnitude = payload.iter().fold(0u64, |acc, b| (acc << 8) | *b as u64);
                let value = i64::try_from(magnitude).unwrap_or(i64::MAX);
                Ion::Int(if typ == 3 { -value } else { value })
            }
            4 => Ion::Float(match len {
                0 => 0.0,
                4 => f32::from_be_bytes(payload.try_into().unwrap_or([0; 4])) as f64,
                8 => f64::from_be_bytes(payload.try_into().unwrap_or([0; 8])),
                _ => return Err(Error::missing("ion float length")),
            }),
            // 長さ 0 の decimal は 0（指数も係数も省く）。
            5 if len == 0 => Ion::Float(0.0),
            5 => {
                // Decimal: VarInt exponent, then a signed
                // coefficient as an Int field (sign bit plus
                // big-endian magnitude) filling the rest.
                let mut sub = IonParser {
                    bytes: self.bytes,
                    pos: self.pos,
                    nodes: 0,
                    annotations: 0,
                    limit: usize::MAX,
                    over: false,
                    tight: false,
                };
                let exponent = sub.var_int(value_end)?;
                let coeff_bytes = &self.bytes[sub.pos..value_end];
                let (negative, magnitude) = match coeff_bytes.split_first() {
                    Some((first, rest)) => {
                        let mut mag = (first & 0x7f) as u64;
                        for b in rest {
                            mag = (mag << 8) | *b as u64;
                        }
                        (first & 0x80 != 0, mag)
                    }
                    None => (false, 0),
                };
                let coeff = magnitude as f64 * if negative { -1.0 } else { 1.0 };
                Ion::Float(coeff * 10f64.powi(exponent.clamp(-30, 30) as i32))
            }
            6 => Ion::Null, // timestamp: not needed for reading
            // 8 バイトを超える ID は ID として持てないので、名前なしにする。
            7 if payload.len() > 8 => Ion::Null,
            7 => Ion::Symbol(payload.iter().fold(0u64, |acc, b| (acc << 8) | *b as u64)),
            8 => Ion::Str(String::from_utf8_lossy(payload).into_owned()),
            9 | 10 => Ion::Blob(payload.to_vec()),
            11 | 12 => {
                let mut items = Vec::new();
                while self.pos < value_end {
                    items.push(self.value(value_end, depth + 1)?);
                }
                if self.tight {
                    items.shrink_to_fit();
                }
                Ion::List(items)
            }
            13 => {
                let mut fields = Vec::new();
                while self.pos < value_end {
                    let fid = self.var_uint(value_end)?;
                    let value = self.value(value_end, depth + 1)?;
                    fields.push((fid, value));
                }
                if self.tight {
                    fields.shrink_to_fit();
                }
                Ion::Struct(fields)
            }
            14 => {
                let annot_len = usize::try_from(self.var_uint(value_end)?)
                    .map_err(|_| Error::limit_exceeded("ion annotation length"))?;
                let annot_end = self
                    .pos
                    .checked_add(annot_len)
                    .filter(|e| *e <= value_end)
                    .ok_or(Error::missing("ion annotation range"))?;
                let mut annotations = Vec::new();
                while self.pos < annot_end {
                    annotations.push(self.var_uint(annot_end)?);
                    self.annotations += 1;
                    self.within_limit()?;
                }
                if self.tight {
                    annotations.shrink_to_fit();
                }
                let inner = self.value(value_end, depth + 1)?;
                Ion::Annotated(annotations, Box::new(inner))
            }
            _ => return Err(Error::unsupported("ion type")),
        };
        self.pos = value_end;
        Ok(result)
    }
}

fn parse_ion(bytes: &[u8]) -> Result<Ion> {
    let mut parser = IonParser::new(bytes);
    parser.value(bytes.len(), 0)
}

/// 一部読みで部品を読んだ結果。
enum Part<T> {
    Read(T),
    /// 大きさの上限を超えた。全部開かずに、分かることだけを答える。
    Over,
    /// ここからは読めない。
    Open,
}

/// [`parse_ion`], stopping before more than `limit` values (annotation symbols among them) are
/// built. The value comes with their number.
fn parse_ion_within(bytes: &[u8], limit: usize) -> Part<(Ion, usize)> {
    let mut parser = IonParser::new(bytes);
    parser.limit = limit;
    parser.tight = true;
    match parser.value(bytes.len(), 0) {
        Ok(value) => Part::Read((value, parser.nodes + parser.annotations)),
        Err(_) if parser.over => Part::Over,
        Err(_) => Part::Open,
    }
}

struct Entity<'a> {
    id: u64,
    typ: u64,
    /// Ion payload after the ENTY envelope (raw bytes for
    /// bcRawMedia).
    data: Payload<'a>,
}

/// 実体の中身。元のバイト列から借りるか、書き直して持つか、ファイルの範囲だけを覚える。
/// 範囲だけを覚えるのは、ファイルから開くときの生のメディア（画像）だけで、使うときに
/// [`Source::read`] で読む。本の全体の写しを、開くあいだ持たないための形。
enum Payload<'a> {
    Bytes(Cow<'a, [u8]>),
    /// ファイルの `[start, end)`。
    Range {
        start: usize,
        end: usize,
    },
}

impl Payload<'_> {
    /// 持っている列（範囲だけの中身は空）。テストが中身を確かめるために使う。
    #[cfg(test)]
    fn bytes(&self) -> &[u8] {
        match self {
            Payload::Bytes(bytes) => bytes,
            Payload::Range { .. } => &[],
        }
    }

    fn len(&self) -> usize {
        match self {
            Payload::Bytes(bytes) => bytes.len(),
            Payload::Range { start, end } => end - start,
        }
    }
}

/// 本のバイト列の持ち主。メモリにある列と、ファイルとがある。
trait Source {
    fn len(&self) -> usize;
    /// `[start, end)` を返す。範囲が `len` の内にあることは、呼ぶ側が確かめてある。
    fn read(&self, start: usize, end: usize) -> Result<Cow<'_, [u8]>>;
    /// `start` から `buffer` の長さだけを、`buffer` に読む。範囲は [`read`](Self::read) と同じ。
    fn read_into(&self, start: usize, buffer: &mut [u8]) -> Result<()>;
    /// 生のメディアを、読まずに範囲だけで持つか。
    fn lazy_media(&self) -> bool;
}

struct MemSource<'a>(&'a [u8]);

impl Source for MemSource<'_> {
    fn len(&self) -> usize {
        self.0.len()
    }
    fn read(&self, start: usize, end: usize) -> Result<Cow<'_, [u8]>> {
        self.0
            .get(start..end)
            .map(Cow::Borrowed)
            .ok_or(Error::missing("kfx byte range"))
    }
    fn read_into(&self, start: usize, buffer: &mut [u8]) -> Result<()> {
        buffer.copy_from_slice(&self.read(start, start.saturating_add(buffer.len()))?);
        Ok(())
    }
    fn lazy_media(&self) -> bool {
        false
    }
}

struct FileSource<R> {
    file: RefCell<R>,
    len: usize,
}

impl<R: Read + Seek> Source for FileSource<R> {
    fn len(&self) -> usize {
        self.len
    }
    fn read(&self, start: usize, end: usize) -> Result<Cow<'_, [u8]>> {
        crate::cancel::check()?;
        if start > end || end > self.len {
            return Err(Error::missing("kfx byte range"));
        }
        let mut buffer = vec![0u8; end - start];
        self.read_into(start, &mut buffer)?;
        Ok(Cow::Owned(buffer))
    }
    fn read_into(&self, start: usize, buffer: &mut [u8]) -> Result<()> {
        crate::cancel::check()?;
        if start
            .checked_add(buffer.len())
            .is_none_or(|end| end > self.len)
        {
            return Err(Error::missing("kfx byte range"));
        }
        let mut file = self.file.borrow_mut();
        file.seek(std::io::SeekFrom::Start(start as u64))?;
        file.read_exact(buffer)?;
        Ok(())
    }
    fn lazy_media(&self) -> bool {
        true
    }
}

/// 生のメディアが PDF の頭で始まるか。範囲だけで持つものは、頭だけを読む。
fn media_is_pdf(source: &dyn Source, media: &Payload<'_>) -> Result<bool> {
    match media {
        Payload::Bytes(bytes) => Ok(bytes.starts_with(PDF_HEAD)),
        Payload::Range { start, end } => starts_with_pdf(source, *start, *end),
    }
}

/// `[start, end)` が PDF の頭で始まるか。
fn starts_with_pdf(source: &dyn Source, start: usize, end: usize) -> Result<bool> {
    let mut head = [0u8; PDF_HEAD.len()];
    if end.saturating_sub(start) < head.len() {
        return Ok(false);
    }
    source.read_into(start, &mut head)?;
    Ok(&head == PDF_HEAD)
}

const PDF_HEAD: &[u8; 5] = b"%PDF-";

/// 生のメディアの全体を返す。範囲だけで持つものは、ここで読む。
fn media_bytes<'s>(source: &'s dyn Source, media: &'s Payload<'_>) -> Result<Cow<'s, [u8]>> {
    match media {
        Payload::Bytes(bytes) => Ok(Cow::Borrowed(bytes)),
        Payload::Range { start, end } => source.read(*start, *end),
    }
}

/// 画像を、本が持つ形で読む。ファイルにあるものは置き場へ直に読み、写しを作らない。
fn media_shared(source: &dyn Source, media: &Payload<'_>) -> Result<Arc<[u8]>> {
    match media {
        Payload::Bytes(bytes) => Ok(Arc::from(&bytes[..])),
        Payload::Range { start, end } => read_shared(source, *start, end - start),
    }
}

/// `start` から `len` バイトを、1 回の確保で読む。
fn read_shared(source: &dyn Source, start: usize, len: usize) -> Result<Arc<[u8]>> {
    let mut bytes: Arc<[u8]> = std::iter::repeat_n(0, len).collect();
    if let Some(buffer) = Arc::get_mut(&mut bytes) {
        source.read_into(start, buffer)?;
    }
    Ok(bytes)
}

/// One parsed `CONT` container: its entities, its document
/// symbol names (local symbol ID -> name), and the largest
/// shared (YJ) symbol ID its symbol table declares. IDs at
/// or below `shared_max` mean the same in every container;
/// IDs above it are local to this container and only have
/// meaning through `symbols`.
struct Container<'a> {
    entities: Vec<Entity<'a>>,
    symbols: HashMap<u64, String>,
    shared_max: u64,
}

/// The head of a CONT container: the document symbol names and where each
/// entity is. No entity is read.
struct ContainerIndex {
    symbols: HashMap<u64, String>,
    shared_max: u64,
    /// (entity ID, type, start, end) in index order.
    rows: Vec<(u64, u64, usize, usize)>,
    /// The container declares that it is encrypted.
    drm: bool,
    /// The symbol table is over the limits of a partial reading, and no name is taken from it.
    symbols_over: bool,
}

fn drm_protected() -> Error {
    Error::protected(crate::info::Protection::Drm, "DRM-protected KFX")
}

/// Read a [`ContainerIndex`]. An encrypted container is an error unless
/// `keep_drm`, which the reading of bibliographic facts asks for.
fn parse_index(source: &dyn Source, keep_drm: bool) -> Result<ContainerIndex> {
    let total = source.len();
    if total < KFX_HEADER_BYTES {
        return Err(Error::missing("KFX CONT container"));
    }
    let head = source.read(0, KFX_HEADER_BYTES)?;
    let header = KfxHeader::read(&head).ok_or(Error::missing("KFX CONT container"))?;
    if !header.fits(total as u64) {
        return Err(Error::missing("kfx container header range"));
    }
    let KfxHeader {
        header_len,
        info_offset,
        info_length,
        ..
    } = header;
    // 暗号化の本も索引を読むのは一部読みだけなので、`keep_drm` のときは一部読みの上限を掛ける。
    if keep_drm && info_length > MAX_BIBLIOGRAPHY_ENTITY_BYTES {
        return Err(Error::limit_exceeded("kfx container info"));
    }
    let info = source.read(info_offset, info_offset + info_length)?;
    // 一部読みは、値の数にも上限を掛ける。超える本は、全部開く道に任せる。
    let info = match keep_drm.then(|| parse_ion_within(&info, MAX_BIBLIOGRAPHY_ENTITY_VALUES)) {
        Some(Part::Read((value, _))) => value,
        Some(Part::Over) => return Err(Error::limit_exceeded("kfx container info")),
        Some(Part::Open) | None => parse_ion(&info)?,
    };
    let info_int = |id: u64| info.field(id).and_then(Ion::as_int).unwrap_or(0);
    let drm = info_int(F_BC_DRM_SCHEME) != 0;
    if drm && !keep_drm {
        return Err(drm_protected());
    }
    if info_int(F_BC_COMPR_TYPE) != 0 {
        return Err(Error::unsupported("compressed KFX container"));
    }
    // 負の値は、`as usize` で巨大な値になって足し算が折り返し、範囲の検査をすり抜けるので、
    // 先にエラーにする。
    let position = |id: u64| {
        usize::try_from(info_int(id)).map_err(|_| Error::missing("kfx container header range"))
    };
    let index_offset = position(F_BC_INDEX_TAB_OFFSET)?;
    let index_length = position(F_BC_INDEX_TAB_LENGTH)?;
    let symbol_offset = position(F_BC_DOC_SYMBOL_OFFSET)?;
    let symbol_length = position(F_BC_DOC_SYMBOL_LENGTH)?;
    if index_offset
        .checked_add(index_length)
        .is_none_or(|end| end > total)
        || !index_length.is_multiple_of(24)
    {
        return Err(Error::missing("kfx entity index range"));
    }
    let count = index_length / 24;
    if count == 0 || count > MAX_ENTITIES {
        return Err(Error::limit_exceeded("kfx entity count"));
    }

    // Document symbol table: an annotated struct whose field 7
    // lists local symbol names after the shared YJ table
    // (field 6 declares the shared table's max ID).
    let mut symbols: HashMap<u64, String> = HashMap::new();
    let mut shared_max: u64 = 851;
    let symbol_end = symbol_offset.checked_add(symbol_length);
    let mut symbols_over = false;
    if symbol_length > 0 && symbol_end.is_some_and(|end| end <= total) {
        if !keep_drm && symbol_length > MAX_SYMBOL_TABLE_BYTES {
            return Err(Error::limit_exceeded("kfx symbol table"));
        }
        let table = if !keep_drm {
            parse_ion(&source.read(symbol_offset, symbol_offset + symbol_length)?).ok()
        } else if symbol_length > MAX_BIBLIOGRAPHY_SYMBOL_BYTES {
            symbols_over = true;
            None
        } else {
            let bytes = source.read(symbol_offset, symbol_offset + symbol_length)?;
            match parse_ion_within(&bytes, MAX_BIBLIOGRAPHY_SYMBOL_VALUES) {
                Part::Read((table, _)) => Some(table),
                Part::Over => {
                    symbols_over = true;
                    None
                }
                Part::Open => None,
            }
        };
        if let Some(table) = table {
            // A missing or implausible shared-table size falls
            // back to the known YJ table end, like an
            // unparseable table yields no local names at all.
            shared_max = table
                .field(6)
                .and_then(Ion::as_list)
                .and_then(|imports| imports.first())
                .and_then(|import| import.field(8))
                .and_then(Ion::as_int)
                .and_then(|max| u64::try_from(max).ok())
                .filter(|max| *max <= MAX_SHARED_SYMBOL_ID)
                .unwrap_or(851);
            if let Some(names) = table.field(7).and_then(Ion::as_list) {
                for (i, name) in names.iter().enumerate() {
                    if let Some(name) = name.as_str() {
                        symbols.insert(shared_max + 1 + i as u64, name.to_string());
                    }
                }
            }
        }
    }

    let index = source.read(index_offset, index_offset + index_length)?;
    // 索引の全部の行の範囲をまず確かめ、長さの合計がコンテナの大きさを超えるものは、何も読まずに断る。
    // 本物のエンティティは重ならないので、合計はコンテナの大きさに収まる。重なる行を並べて、
    // 同じ範囲を何度も読ませる（メモリと時間を使い切らせる）細工を、ファイルとバイト列の
    // 両方の入口で同じに防ぐ。
    let mut rows = Vec::with_capacity(count);
    for i in 0..count {
        let entry = &index[i * 24..(i + 1) * 24];
        let id = u32::from_le_bytes(entry[0..4].try_into().unwrap_or([0; 4])) as u64;
        let typ = u32::from_le_bytes(entry[4..8].try_into().unwrap_or([0; 4])) as u64;
        let offset = u64::from_le_bytes(entry[8..16].try_into().unwrap_or([0; 8])) as usize;
        let length = u64::from_le_bytes(entry[16..24].try_into().unwrap_or([0; 8])) as usize;
        let start = header_len
            .checked_add(offset)
            .filter(|s| *s <= total)
            .ok_or(Error::missing("kfx entity range"))?;
        let end = start
            .checked_add(length)
            .filter(|e| *e <= total)
            .ok_or(Error::missing("kfx entity range"))?;
        rows.push((id, typ, start, end));
    }
    let mut sum = 0usize;
    for (_, _, start, end) in &rows {
        sum = sum
            .checked_add(end - start)
            .filter(|sum| *sum <= total)
            .ok_or(Error::limit_exceeded("kfx entity size"))?;
    }
    Ok(ContainerIndex {
        symbols,
        shared_max,
        rows,
        drm,
        symbols_over,
    })
}

/// The `ENTY` envelope at the head of an entity.
struct Envelope<'s> {
    /// The bytes read so far, from the start of the entity.
    raw: Cow<'s, [u8]>,
    /// The length of the envelope: the payload starts here.
    header: usize,
    drm: bool,
    compressed: bool,
}

/// Read the envelope of the entity at `[start, end)`, reading `peek` bytes of
/// it first (all of it when `peek` is `usize::MAX`).
fn read_envelope(
    source: &dyn Source,
    start: usize,
    end: usize,
    peek: usize,
) -> Result<Envelope<'_>> {
    let length = end - start;
    let mut raw = source.read(start, end.min(start.saturating_add(peek)))?;
    // ENTY envelope: magic, version u16, header length u32,
    // then an Ion struct {compression, drm} before payload.
    if length < 10 || &raw[0..4] != b"ENTY" {
        return Err(Error::missing("kfx ENTY envelope"));
    }
    let header = u32::from_le_bytes(raw[6..10].try_into().unwrap_or([0; 4])) as usize;
    if header < 10 || header > length {
        return Err(Error::missing("kfx ENTY header range"));
    }
    // 頭が先読みより長いときだけ読み直す。行の長さの合計が上の検査でコンテナの大きさに
    // 収まっているので、読み直しの量も合わせて、ファイル 1 つ分までに収まる。
    if header > raw.len() {
        raw = source.read(start, start + header)?;
    }
    let (mut drm, mut compressed) = (false, false);
    if let Ok(flags) = parse_ion(&raw[10..header]) {
        let set = |id: u64| flags.field(id).and_then(Ion::as_int).unwrap_or(0) != 0;
        drm = set(F_BC_DRM_SCHEME);
        compressed = set(F_BC_COMPR_TYPE);
    }
    Ok(Envelope {
        raw,
        header,
        drm,
        compressed,
    })
}

/// Parse a CONT container into entities plus the document
/// symbol names (local symbol ID -> name).
fn parse_container(source: &dyn Source) -> Result<Container<'_>> {
    let ContainerIndex {
        symbols,
        shared_max,
        rows,
        ..
    } = parse_index(source, false)?;
    let mut entities = Vec::with_capacity(rows.len());
    for (id, typ, start, end) in rows {
        crate::cancel::check()?;
        // 生のメディア（画像）は、ファイルから開くときは先頭の封筒だけを読み、中身は範囲で覚える。
        let lazy = source.lazy_media() && typ == T_BC_RAW_MEDIA;
        let peek = if lazy { ENVELOPE_PEEK } else { usize::MAX };
        let Envelope {
            raw,
            header,
            drm,
            compressed,
        } = read_envelope(source, start, end, peek)?;
        if drm {
            return Err(drm_protected());
        }
        if compressed {
            return Err(Error::unsupported("compressed KFX entity"));
        }
        let data = if lazy {
            Payload::Range {
                start: start + header,
                end,
            }
        } else {
            // 借りた列はそのまま切り出し、読んだ列は頭を詰めて持つ（写しを増やさない）。
            Payload::Bytes(match raw {
                Cow::Borrowed(bytes) => Cow::Borrowed(&bytes[header..]),
                Cow::Owned(mut bytes) => {
                    bytes.drain(..header);
                    Cow::Owned(bytes)
                }
            })
        };
        entities.push(Entity { id, typ, data });
    }
    Ok(Container {
        entities,
        symbols,
        shared_max,
    })
}

/// Remaps one container's symbol IDs into the unified
/// table built by [`merge_containers`]. Shared IDs (at or
/// below the container's `shared_max`) pass through; named
/// local IDs map through their name; unnamed local IDs get
/// a fresh unified ID, remembered per container so repeated
/// references stay equal within the fragment while the same
/// unnamed ID in another fragment maps elsewhere.
struct SymbolRemapper<'a> {
    shared_max: u64,
    named: HashMap<u64, u64>,
    unnamed: HashMap<u64, u64>,
    next_id: &'a mut u64,
    /// Distinct unified symbols assigned so far (named plus
    /// unnamed across all fragments), capped by
    /// [`MAX_SYMBOLS`].
    assigned: &'a mut usize,
}

impl SymbolRemapper<'_> {
    fn remap(&mut self, id: u64) -> Result<u64> {
        if id <= self.shared_max {
            return Ok(id);
        }
        if let Some(unified) = self.named.get(&id).or_else(|| self.unnamed.get(&id)) {
            return Ok(*unified);
        }
        if *self.assigned >= MAX_SYMBOLS {
            return Err(Error::limit_exceeded("kfx symbol count"));
        }
        let unified = *self.next_id;
        *self.next_id = unified
            .checked_add(1)
            .ok_or(Error::limit_exceeded("kfx symbol count"))?;
        *self.assigned += 1;
        self.unnamed.insert(id, unified);
        Ok(unified)
    }
}

/// Rewrite every symbol reference in an Ion value: symbol
/// values, struct field names, and annotations, at any
/// nesting depth. The match is exhaustive so a future
/// [`Ion`] variant cannot silently skip remapping.
fn remap_ion(value: &mut Ion, remapper: &mut SymbolRemapper<'_>) -> Result<()> {
    match value {
        Ion::Null | Ion::Bool(_) | Ion::Int(_) | Ion::Float(_) | Ion::Str(_) | Ion::Blob(_) => {}
        Ion::Symbol(id) => *id = remapper.remap(*id)?,
        Ion::List(items) => {
            for item in items {
                remap_ion(item, remapper)?;
            }
        }
        Ion::Struct(fields) => {
            for (field_id, field_value) in fields {
                *field_id = remapper.remap(*field_id)?;
                remap_ion(field_value, remapper)?;
            }
        }
        Ion::Annotated(annotations, inner) => {
            for annotation in annotations.iter_mut() {
                *annotation = remapper.remap(*annotation)?;
            }
            remap_ion(inner, remapper)?;
        }
    }
    Ok(())
}

fn var_uint_len(value: u64) -> usize {
    let bits = 64 - value.leading_zeros() as usize;
    bits.div_ceil(7).max(1)
}

fn write_var_uint(out: &mut Vec<u8>, value: u64) {
    let mut groups = [(value & 0x7f) as u8; 10];
    let mut count = 1;
    let mut rest = value >> 7;
    while rest > 0 {
        groups[count] = (rest & 0x7f) as u8;
        count += 1;
        rest >>= 7;
    }
    for i in (0..count).rev() {
        let mut byte = groups[i];
        if i == 0 {
            byte |= 0x80;
        }
        out.push(byte);
    }
}

/// Byte count of the trimmed big-endian magnitude of
/// `value` (0 encodes as an empty payload).
fn magnitude_len(value: u64) -> usize {
    let bits = 64 - value.leading_zeros() as usize;
    bits.div_ceil(8)
}

fn write_magnitude(out: &mut Vec<u8>, value: u64) {
    let bytes = value.to_be_bytes();
    out.extend_from_slice(&bytes[8 - magnitude_len(value)..]);
}

/// Floats that round-trip through `f32` keep the short
/// 4-byte form, so rewriting an entity does not grow it
/// just for passing through the merger.
fn float_payload_len(value: f64) -> usize {
    if (value as f32) as f64 == value {
        4
    } else {
        8
    }
}

fn ion_header_len(payload_len: usize) -> usize {
    if payload_len <= 13 {
        1
    } else {
        1 + var_uint_len(payload_len as u64)
    }
}

fn ion_encoded_len(value: &Ion) -> usize {
    let payload_len = match value {
        Ion::Null | Ion::Bool(_) => return 1,
        Ion::Int(v) => magnitude_len(v.unsigned_abs()),
        Ion::Float(v) => float_payload_len(*v),
        Ion::Symbol(id) => magnitude_len(*id),
        Ion::Str(s) => s.len(),
        Ion::Blob(b) => b.len(),
        Ion::List(items) => items.iter().map(ion_encoded_len).sum(),
        Ion::Struct(fields) => fields
            .iter()
            .map(|(field_id, field_value)| var_uint_len(*field_id) + ion_encoded_len(field_value))
            .sum(),
        Ion::Annotated(annotations, inner) => {
            let annotations_len: usize = annotations.iter().map(|a| var_uint_len(*a)).sum();
            var_uint_len(annotations_len as u64) + annotations_len + ion_encoded_len(inner)
        }
    };
    ion_header_len(payload_len) + payload_len
}

fn write_ion_header(out: &mut Vec<u8>, typ: u8, payload_len: usize) {
    if payload_len <= 13 {
        out.push((typ << 4) | payload_len as u8);
    } else {
        out.push((typ << 4) | 14);
        write_var_uint(out, payload_len as u64);
    }
}

/// Serialize a parsed Ion value back to Ion 1.0 binary, so
/// a remapped entity can go through the same `build_book`
/// path as an unmerged one. Values the parser already
/// reduced (decimals to floats, timestamps to null, clobs
/// to blobs) stay reduced; nothing `build_book` reads is
/// lost by the round trip.
fn write_ion(out: &mut Vec<u8>, value: &Ion) {
    match value {
        Ion::Null => out.push(0x0f),
        Ion::Bool(v) => out.push(if *v { 0x11 } else { 0x10 }),
        Ion::Int(v) => {
            write_ion_header(
                out,
                if *v < 0 { 3 } else { 2 },
                magnitude_len(v.unsigned_abs()),
            );
            write_magnitude(out, v.unsigned_abs());
        }
        Ion::Float(v) => {
            if float_payload_len(*v) == 4 {
                write_ion_header(out, 4, 4);
                out.extend_from_slice(&(*v as f32).to_be_bytes());
            } else {
                write_ion_header(out, 4, 8);
                out.extend_from_slice(&v.to_be_bytes());
            }
        }
        Ion::Symbol(id) => {
            write_ion_header(out, 7, magnitude_len(*id));
            write_magnitude(out, *id);
        }
        Ion::Str(s) => {
            write_ion_header(out, 8, s.len());
            out.extend_from_slice(s.as_bytes());
        }
        Ion::Blob(b) => {
            write_ion_header(out, 10, b.len());
            out.extend_from_slice(b);
        }
        Ion::List(items) => {
            let payload_len: usize = items.iter().map(ion_encoded_len).sum();
            write_ion_header(out, 11, payload_len);
            for item in items {
                write_ion(out, item);
            }
        }
        Ion::Struct(fields) => {
            let payload_len: usize = fields
                .iter()
                .map(|(field_id, field_value)| {
                    var_uint_len(*field_id) + ion_encoded_len(field_value)
                })
                .sum();
            write_ion_header(out, 13, payload_len);
            for (field_id, field_value) in fields {
                write_var_uint(out, *field_id);
                write_ion(out, field_value);
            }
        }
        Ion::Annotated(annotations, inner) => {
            let annotations_len: usize = annotations.iter().map(|a| var_uint_len(*a)).sum();
            let payload_len =
                var_uint_len(annotations_len as u64) + annotations_len + ion_encoded_len(inner);
            write_ion_header(out, 14, payload_len);
            write_var_uint(out, annotations_len as u64);
            for annotation in annotations {
                write_var_uint(out, *annotation);
            }
            write_ion(out, inner);
        }
    }
}

/// Merge the fragments of a fragmented KFX-ZIP into one
/// entity list plus one symbol table for [`build_book`].
///
/// Each fragment's local symbols are unified by name: the
/// same name in two fragments is the same symbol and gets
/// one unified ID (allocated in fragment order, then
/// ascending local ID, above every fragment's shared-table
/// end and above the known YJ table end 851, so unified IDs
/// never collide with shared IDs). A local ID with no name
/// in its fragment's table cannot be matched across
/// fragments, so it gets a fresh unified ID per
/// (fragment, local ID) pair: references within the
/// fragment stay equal, and unnamed symbols from different
/// fragments are never conflated, at the cost of not
/// resolving a cross-fragment reference that only an
/// unnamed ID could express. Duplicate names inside one
/// table merge into the one unified ID.
///
/// Entity IDs and types are remapped through the same
/// table as the symbol references inside each entity's Ion
/// payload (symbol values, struct field names, and
/// annotations). Raw-media payloads are not Ion and pass
/// through untouched; a payload that does not parse as Ion
/// is kept as-is, so `build_book` skips it exactly as it
/// would in a single container; trailing bytes after the
/// first Ion value are dropped, as `build_book` ignores
/// them. Entities keep fragment
/// order (zip entry order, then index order), so a named
/// definition repeated across fragments resolves the same
/// way a repeated definition inside one container does.
///
/// A single container is the identity merge: its entities
/// and symbol table pass through byte for byte. The caps
/// that bound a single container bound the merge as a
/// whole: at most [`MAX_ENTITIES`] entities and
/// [`MAX_FILE_BYTES`] of entity payload across all
/// fragments, and at most [`MAX_SYMBOLS`] distinct unified
/// symbols.
fn merge_containers(
    containers: Vec<Container<'_>>,
) -> Result<(Vec<Entity<'_>>, HashMap<u64, String>)> {
    let mut containers = containers;
    if containers.len() == 1 {
        let container = containers.pop().ok_or(Error::missing("kfx container"))?;
        return Ok((container.entities, container.symbols));
    }
    let total_entities = containers
        .iter()
        .fold(0usize, |total, c| total.saturating_add(c.entities.len()));
    if total_entities > MAX_ENTITIES {
        return Err(Error::limit_exceeded("kfx entity count"));
    }
    // Unified IDs start above every declared shared table
    // and above the known YJ table, so they cannot collide
    // with a shared ID even if a fragment declares a
    // smaller shared table than the real one.
    let base = containers
        .iter()
        .map(|c| c.shared_max)
        .max()
        .unwrap_or(851)
        .max(851);
    let mut next_id = base
        .checked_add(1)
        .ok_or(Error::limit_exceeded("kfx symbol count"))?;
    // Pre-assign every named symbol before any unnamed one,
    // so assignment is deterministic and unnamed IDs never
    // interleave with named ones.
    let mut by_name: HashMap<String, u64> = HashMap::new();
    let mut unified_symbols: HashMap<u64, String> = HashMap::new();
    for container in &containers {
        let mut local: Vec<(&u64, &String)> = container.symbols.iter().collect();
        local.sort_by_key(|(id, _)| **id);
        for (_, name) in local {
            if !by_name.contains_key(name) {
                if by_name.len() >= MAX_SYMBOLS {
                    return Err(Error::limit_exceeded("kfx symbol count"));
                }
                by_name.insert(name.clone(), next_id);
                unified_symbols.insert(next_id, name.clone());
                next_id = next_id
                    .checked_add(1)
                    .ok_or(Error::limit_exceeded("kfx symbol count"))?;
            }
        }
    }
    let mut assigned = by_name.len();
    let mut entities = Vec::with_capacity(total_entities);
    let mut total_bytes = 0usize;
    for container in containers {
        let named: HashMap<u64, u64> = container
            .symbols
            .iter()
            .map(|(id, name)| (*id, by_name[name]))
            .collect();
        let mut remapper = SymbolRemapper {
            shared_max: container.shared_max,
            named,
            unnamed: HashMap::new(),
            next_id: &mut next_id,
            assigned: &mut assigned,
        };
        for entity in container.entities {
            crate::cancel::check()?;
            // Raw media is recognised by the shared type ID;
            // a local ID that merely equals it numerically
            // (declared shared table ending below it) is a
            // local symbol like any other.
            let raw_media = entity.typ == T_BC_RAW_MEDIA && entity.typ <= container.shared_max;
            let id = remapper.remap(entity.id)?;
            let typ = remapper.remap(entity.typ)?;
            let data = match entity.data {
                // 借りたままの中身は、写さずに渡す。
                data if raw_media => data,
                Payload::Bytes(bytes) => match parse_ion(&bytes) {
                    Ok(mut value) => {
                        remap_ion(&mut value, &mut remapper)?;
                        let mut rewritten = Vec::with_capacity(bytes.len());
                        write_ion(&mut rewritten, &value);
                        Payload::Bytes(Cow::Owned(rewritten))
                    }
                    Err(_) => Payload::Bytes(bytes),
                },
                // 範囲だけの中身は生のメディアに限られ、そのまま渡す。
                data @ Payload::Range { .. } => data,
            };
            total_bytes = total_bytes
                .checked_add(data.len())
                .filter(|total| *total as u64 <= MAX_FILE_BYTES)
                .ok_or(Error::limit_exceeded("kfx merged entity size"))?;
            entities.push(Entity { id, typ, data });
        }
    }
    Ok((entities, unified_symbols))
}

/// A style entity reduced to the CSS this core can apply.
#[derive(Default, Clone)]
struct KfxStyle {
    /// 書式の `font-family` が等幅（`monospace` か、等幅として知られた名前）か。
    /// ほかの字体の名前は読まない。
    monospace: bool,
    bold: bool,
    italic: bool,
    font_size_em: Option<f64>,
    color: Option<u32>,
    margin_top_em: Option<f64>,
    margin_bottom_em: Option<f64>,
}

impl KfxStyle {
    fn to_css(&self) -> String {
        let mut css = String::new();
        if self.monospace {
            // CSS の `font-family: monospace` と同じ扱いにする。`font-size` はそのまま出し、
            // 等幅だからと変えない（EPUB の CSS と同じ規則）。
            css.push_str("font-family:monospace;");
        }
        if self.bold {
            css.push_str("font-weight:bold;");
        }
        if self.italic {
            css.push_str("font-style:italic;");
        }
        if let Some(size) = self.font_size_em {
            if size.is_finite() && size > 0.0 {
                css.push_str(&format!("font-size:{size:.3}em;"));
            }
        }
        if let Some(color) = self.color {
            css.push_str(&format!("color:#{:06x};", color & 0x00ff_ffff));
        }
        if let Some(margin) = self.margin_top_em {
            if margin.is_finite() {
                css.push_str(&format!("margin-top:{margin:.3}em;"));
            }
        }
        if let Some(margin) = self.margin_bottom_em {
            if margin.is_finite() {
                css.push_str(&format!("margin-bottom:{margin:.3}em;"));
            }
        }
        css
    }
}

/// 等幅として知られた字体の名前か。`font-family` の並びの先頭の名前が当たれば真。大文字小文字、
/// 前後の空白、引用符は見ない。
fn is_monospace_family(list: &str) -> bool {
    const KNOWN: &[&str] = &[
        "monospace",
        "monospaced",
        "mono",
        "courier",
        "courier new",
        "couriernew",
        "consolas",
        "menlo",
        "monaco",
        "lucida console",
        "andale mono",
        "dejavu sans mono",
        "liberation mono",
        "source code pro",
        "inconsolata",
        "fira code",
        "fira mono",
        "roboto mono",
        "ubuntu mono",
        "noto sans mono",
        "cascadia code",
        "cascadia mono",
        "sf mono",
        "ibm plex mono",
    ];
    // CSS は並びの先頭の字体があればそれで組むので、先頭の名前だけで決める。
    // `serif, monospace` のように、等幅より前に別の名前がある並びは等幅にしない。
    list.split(',')
        .map(|name| name.trim().trim_matches(['"', '\'']).trim())
        .find(|name| !name.is_empty())
        .is_some_and(|name| KNOWN.contains(&name.to_ascii_lowercase().as_str()))
}

fn length_em(value: &Ion) -> Option<f64> {
    let amount = value.field(F_VALUE)?.as_f64()?;
    match value.field(F_UNIT).and_then(Ion::as_symbol) {
        Some(UNIT_EM) | Some(UNIT_REM) => Some(amount),
        // lh and other units: approximate as em for margins.
        Some(_) => Some(amount),
        None => None,
    }
}

/// Open a KFX file from disk.
pub(crate) fn open_kfx(path: &Path, positions: bool) -> Result<BookParts> {
    crate::book::guard(|| open_kfx_unguarded(path, positions))
}

fn open_kfx_unguarded(path: &Path, positions: bool) -> Result<BookParts> {
    let mut file = std::fs::File::open(path)?;
    // 長さは、開いたファイルから取る（開く前に取ると、差し替えられたファイルの長さになりうる）。
    let file_len = file.metadata()?.len();
    if file_len > MAX_FILE_BYTES {
        return Err(Error::limit_exceeded("kfx file size"));
    }
    // KFX-ZIP は展開して使うので、全体を読む。CONT は本文だけを読み、画像は使うときに範囲を読む。
    let mut magic = [0u8; 4];
    let is_zip = file.read(&mut magic)? == 4 && magic.starts_with(b"PK\x03\x04");
    if is_zip {
        file.seek(std::io::SeekFrom::Start(0))?;
        let mut bytes = Vec::with_capacity(file_len as usize);
        // 読んでいる最中に伸びるファイルでも、上限を超えて読まない。
        crate::cancel::Stoppable(file.by_ref())
            .take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut bytes)?;
        return parse_kfx_book(&bytes, positions);
    }
    let source = FileSource {
        file: RefCell::new(file),
        len: file_len as usize,
    };
    parse_kfx_source(&source, positions)
}

/// Print Replica に埋め込まれた PDF を、PDF の読み手で本にする。読み手が無い構成（feature `pdf` が無効）では `Unsupported` で断る。
#[cfg(feature = "pdf")]
fn print_replica_pdf(pdf: &[u8], positions: bool) -> Result<BookParts> {
    crate::formats::parse_pdf_book(pdf, Path::new("print-replica.pdf"), None, positions)
}

#[cfg(not(feature = "pdf"))]
fn print_replica_pdf(_pdf: &[u8], _positions: bool) -> Result<BookParts> {
    Err(Error::unsupported("pdf (feature `pdf` is disabled)"))
}

/// Parse DRM-free KFX bytes (a CONT container, or a
/// KFX-ZIP wrapping one or more CONT fragments) into a
/// [`Book`].
pub(crate) fn parse_kfx_book(bytes: &[u8], positions: bool) -> Result<BookParts> {
    crate::book::guard(|| parse_kfx_book_unguarded(bytes, positions))
}

fn parse_kfx_book_unguarded(bytes: &[u8], positions: bool) -> Result<BookParts> {
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(Error::limit_exceeded("kfx file size"));
    }
    let source = MemSource(bytes);
    check_drm_markers(&source)?;
    if bytes.starts_with(b"PK\x03\x04") {
        let container_bytes = extract_kfx_zip(bytes)?;
        let sources: Vec<MemSource<'_>> = container_bytes
            .iter()
            .map(|fragment| MemSource(fragment))
            .collect();
        let containers = sources
            .iter()
            .map(|fragment| parse_container(fragment))
            .collect::<Result<Vec<_>>>()?;
        let (entities, symbols) = merge_containers(containers)?;
        return build_book(&source, &entities, &symbols, positions);
    }
    let (entities, symbols) = merge_containers(vec![parse_container(&source)?])?;
    build_book(&source, &entities, &symbols, positions)
}

/// CONT の本を読む。ファイルでもメモリでも、ここから先は同じ。
fn parse_kfx_source(source: &dyn Source, positions: bool) -> Result<BookParts> {
    if source.len() as u64 > MAX_FILE_BYTES {
        return Err(Error::limit_exceeded("kfx file size"));
    }
    check_drm_markers(source)?;
    let (entities, symbols) = merge_containers(vec![parse_container(source)?])?;
    build_book(source, &entities, &symbols, positions)
}

/// Voucher-based DRM markers anywhere in the head of the
/// file: reject before trying to interpret ciphertext.
fn check_drm_markers(source: &dyn Source) -> Result<()> {
    let head = source.read(0, source.len().min(64 * 1024))?;
    if head.windows(13).any(|w| w == b"ProtectedData")
        || head.windows(11).any(|w| w == b"drm-voucher")
    {
        return Err(Error::protected(
            crate::info::Protection::Drm,
            "DRM-protected KFX",
        ));
    }
    Ok(())
}

/// KFX-ZIP: a zip wrapping CONT containers (personal-
/// document deliveries, or a fragmented delivery split
/// over several containers). Every CONT entry is returned
/// in zip entry order for [`merge_containers`]; no fragment
/// is silently dropped. Voucher/ProtectedData markers in
/// any entry reject the whole book. Total expanded size is
/// capped and each entry is read through a bounded reader.
fn extract_kfx_zip(bytes: &[u8]) -> Result<Vec<Vec<u8>>> {
    use std::io::Read as _;
    let cursor = std::io::Cursor::new(bytes);
    let mut zip = zip::ZipArchive::new(cursor).map_err(Error::zip)?;
    if zip.len() > 10_000 {
        return Err(Error::limit_exceeded("kfx-zip entry count"));
    }
    let mut containers: Vec<Vec<u8>> = Vec::new();
    let mut total = 0usize;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(Error::zip)?;
        let name = entry.name().map_err(Error::zip)?.to_ascii_lowercase();
        if name.contains("drm-voucher") || name.ends_with(".voucher") {
            return Err(Error::protected(
                crate::info::Protection::Drm,
                "DRM-protected KFX",
            ));
        }
        if entry.size() > MAX_FILE_BYTES {
            return Err(Error::limit_exceeded("kfx-zip entry size"));
        }
        let mut data = Vec::new();
        crate::cancel::Stoppable(entry.by_ref())
            .take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut data)?;
        if data.len() as u64 > MAX_FILE_BYTES {
            return Err(Error::limit_exceeded("kfx-zip entry size"));
        }
        total = total.saturating_add(data.len());
        if total as u64 > MAX_FILE_BYTES {
            return Err(Error::limit_exceeded("kfx-zip expanded size"));
        }
        if data.windows(13).any(|w| w == b"ProtectedData")
            || data.windows(11).any(|w| w == b"drm-voucher")
        {
            return Err(Error::protected(
                crate::info::Protection::Drm,
                "DRM-protected KFX",
            ));
        }
        if data.starts_with(b"CONT") {
            containers.push(data);
        }
    }
    if containers.is_empty() {
        return Err(Error::unsupported(
            "KFX-ZIP without a CONT container (fragment delivery)",
        ));
    }
    Ok(containers)
}

fn ion_contains_string(value: &Ion, needle: &str, depth: usize) -> bool {
    if depth > 64 {
        return false;
    }
    match value {
        Ion::Str(s) => s.contains(needle),
        Ion::List(items) => items
            .iter()
            .any(|item| ion_contains_string(item, needle, depth + 1)),
        Ion::Struct(fields) => fields
            .iter()
            .any(|(_, item)| ion_contains_string(item, needle, depth + 1)),
        Ion::Annotated(_, inner) => ion_contains_string(inner, needle, depth + 1),
        _ => false,
    }
}

/// The file extension for an image whose MIME type is
/// missing or unknown, from its first bytes (`bin` when it is
/// none of the formats the viewer decodes).
fn sniffed_image_extension(payload: &[u8]) -> &'static str {
    if payload.starts_with(b"\x89PNG\r\n\x1a\n") {
        "png"
    } else if payload.starts_with(&[0xff, 0xd8, 0xff]) {
        "jpg"
    } else if payload.starts_with(b"GIF8") {
        "gif"
    } else if payload.len() >= 12 && payload.starts_with(b"RIFF") && &payload[8..12] == b"WEBP" {
        "webp"
    } else {
        "bin"
    }
}

/// The key a resource's bytes are stored under in
/// [`Book::images`]. It follows the resource's `location`
/// when that is a plain relative path (letters, digits,
/// `_`, `-`, `.` and `/`, no empty or dot segments), so the
/// key survives the layout's percent-decoding and `..`
/// handling unchanged; any other name gets a key made from
/// the resource's symbol ID instead.
fn image_path(location: &str, name: u64, ext: &str) -> String {
    if plain_path(location) {
        format!("{KFX_DIR}/{location}.{ext}")
    } else {
        format!("{KFX_DIR}/resource/r{name}.{ext}")
    }
}

/// True for a relative path made only of letters, digits,
/// `_`, `-` and `.`, in non-empty segments that are not `.`
/// or `..`: the layout's resolution of it (percent-decoding,
/// dot segments) gives the same path back.
fn plain_path(path: &str) -> bool {
    !path.is_empty()
        && path.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        })
}

/// The media type of an image stored under `path`, by the
/// extension [`image_path`] gave it.
fn image_media_type(path: &str) -> &'static str {
    if path.ends_with(".jpg") {
        "image/jpeg"
    } else if path.ends_with(".gif") {
        "image/gif"
    } else if path.ends_with(".webp") {
        "image/webp"
    } else {
        "image/png"
    }
}

/// A symbol name that can be a chapter's file name as it is.
fn plain_name(name: &str) -> bool {
    !name.contains('/') && plain_path(name)
}

/// What the book metadata entities say.
#[derive(Default)]
struct KfxFacts {
    title: String,
    metadata: Metadata,
    /// The name (a symbol's text) of the cover image's resource.
    cover_name: Option<String>,
    fixed_layout: bool,
    /// Set when the metadata says the book is laid out in spreads.
    double_page_spread: bool,
}

impl KfxFacts {
    fn take_metadata(&mut self, value: &Ion) {
        let Some(categories) = value.field(F_CATEGORISED_METADATA).and_then(Ion::as_list) else {
            return;
        };
        for category in categories {
            let Some(entries) = category.field(F_METADATA).and_then(Ion::as_list) else {
                continue;
            };
            for entry in entries {
                let (Some(key), Some(val)) = (
                    entry.field(F_KEY).and_then(Ion::as_str),
                    entry.field(F_VALUE),
                ) else {
                    continue;
                };
                let is_set = || {
                    val.as_bool().unwrap_or(false)
                        || val.as_int().is_some_and(|n| n != 0)
                        || val
                            .as_str()
                            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                };
                if (key.contains("yj_fixed_layout")
                    || key.contains("yj_pdf_support")
                    || key.contains("yj_textbook"))
                    && is_set()
                {
                    self.fixed_layout = true;
                }
                if key.contains("yj_double_page_spread") && is_set() {
                    self.double_page_spread = true;
                }
                let Some(text) = val.as_str() else { continue };
                let metadata = &mut self.metadata;
                match key {
                    "title" => {
                        self.title = text.to_string();
                        metadata.titles.push(text.to_string());
                    }
                    "author" => metadata.creators.push(text.to_string()),
                    "language" => {
                        metadata.language = Some(text.to_string());
                        metadata.languages.push(text.to_string());
                    }
                    "cover_image" => self.cover_name = Some(text.to_string()),
                    "issue_date" => {
                        if metadata.date.is_none() {
                            metadata.date = Some(text.to_string());
                        }
                    }
                    "publisher" => metadata.publisher = Some(text.to_string()),
                    "description" => metadata.description = Some(text.to_string()),
                    "ASIN" | "content_id" => {
                        if metadata.identifier.is_none() {
                            metadata.identifier = Some(text.to_string());
                        }
                        metadata.identifiers.push(text.to_string());
                    }
                    _ => {}
                }
            }
        }
    }
}

/// What the document data says: (pages turn right to left, vertical writing).
fn document_direction(value: &Ion) -> (bool, bool) {
    (
        value.field(F_DIRECTION).and_then(Ion::as_symbol) == Some(SYM_PAGE_RTL),
        value
            .field(F_WRITING_MODE)
            .and_then(Ion::as_symbol)
            .is_some_and(|mode| mode != SYM_HORIZONTAL_TB),
    )
}

/// An external resource: its name, location and MIME type.
fn external_resource(value: &Ion) -> Option<(u64, Option<&str>, Option<&str>)> {
    let name = value.field(F_RESOURCE_NAME).and_then(Ion::as_symbol)?;
    let text = |id: u64| value.field(id).and_then(Ion::as_str);
    Some((name, text(F_LOCATION), text(F_MIME)))
}

/// The symbol ID of each name; the lowest when a name has several.
fn symbol_ids(symbols: &HashMap<u64, String>) -> HashMap<&str, u64> {
    let mut ids: HashMap<&str, u64> = HashMap::new();
    for (id, name) in symbols {
        ids.entry(name.as_str())
            .and_modify(|current| *current = (*current).min(*id))
            .or_insert(*id);
    }
    ids
}

/// The file extension of an image of `mime`, or else of these first bytes.
fn image_extension(mime: Option<&str>, payload: &[u8]) -> &'static str {
    match mime {
        Some("image/png") => "png",
        Some("image/jpeg" | "image/jpg") => "jpg",
        Some("image/gif") => "gif",
        Some("image/webp") => "webp",
        _ => sniffed_image_extension(payload),
    }
}

/// The one rendition of a fixed-layout KFX book.
fn fixed_rendition() -> PublicationRendition {
    PublicationRendition {
        index: 0,
        media_type: "application/vnd.amazon.ebook".to_string(),
        layout: Some("pre-paginated".to_string()),
        selected: true,
        ..PublicationRendition::default()
    }
}

/// The limits of the bibliographic reading. A book over one of them is not opened for that: the
/// facts that could not be told are left out and [`KfxBibliography::over_limit`] is set.
///
/// The largest entity it parses.
const MAX_BIBLIOGRAPHY_ENTITY_BYTES: usize = 1024 * 1024;
/// The bytes of the storylines it parses, and of the sections, over all of them together.
const MAX_BIBLIOGRAPHY_TYPE_BYTES: usize = 16 * 1024 * 1024;
/// The Ion values (annotation symbols among them) of one entity that is parsed and dropped.
const MAX_BIBLIOGRAPHY_ENTITY_VALUES: usize = 200_000;
/// The values and the bytes of the entities whose values are kept: the metadata, the document
/// data, the resources and the navigation.
const MAX_BIBLIOGRAPHY_KEPT_VALUES: usize = 100_000;
const MAX_BIBLIOGRAPHY_KEPT_BYTES: usize = 4 * 1024 * 1024;
/// The document symbol table.
const MAX_BIBLIOGRAPHY_SYMBOL_BYTES: usize = 1024 * 1024;
const MAX_BIBLIOGRAPHY_SYMBOL_VALUES: usize = 100_000;
/// The largest document symbol table that opening reads. A book with a larger one is
/// not opened.
const MAX_SYMBOL_TABLE_BYTES: usize = 16 * 1024 * 1024;

/// 覚える値の残り。
struct Kept {
    values: usize,
    bytes: usize,
}

impl Kept {
    /// 覚える実体を 1 つ解く。
    fn parse(&mut self, ion: &[u8], entity: usize) -> Part<Ion> {
        if entity > MAX_BIBLIOGRAPHY_ENTITY_BYTES || entity > self.bytes {
            return Part::Over;
        }
        match parse_ion_within(ion, self.values) {
            Part::Read((value, values)) => {
                self.values -= values;
                self.bytes -= entity;
                Part::Read(value)
            }
            Part::Over => Part::Over,
            Part::Open => Part::Open,
        }
    }

    /// `wanted` の型の実体の値。解けない物と暗号化された物は飛ばす。
    fn values(
        &mut self,
        source: &dyn Source,
        index: &ContainerIndex,
        wanted: u64,
        drm: &mut bool,
    ) -> Result<Part<Vec<Ion>>> {
        let mut values = Vec::new();
        for &(_, typ, start, end) in &index.rows {
            if typ != wanted {
                continue;
            }
            if end - start > MAX_BIBLIOGRAPHY_ENTITY_BYTES {
                return Ok(Part::Over);
            }
            let envelope = read_envelope(source, start, end, usize::MAX)?;
            *drm |= envelope.drm;
            if envelope.drm || envelope.compressed {
                continue;
            }
            match self.parse(&envelope.raw[envelope.header..], end - start) {
                Part::Read(value) => values.push(value),
                Part::Over => return Ok(Part::Over),
                Part::Open => {}
            }
        }
        Ok(Part::Read(values))
    }
}

/// Path and media type of a cover, and its bytes when within the limit.
pub(crate) type KfxCover = (String, &'static str, Option<Arc<[u8]>>);

/// What [`read_bibliography`] reads of a KFX book.
pub(crate) struct KfxBibliography {
    pub(crate) title: String,
    pub(crate) metadata: Metadata,
    pub(crate) cover: Option<KfxCover>,
    /// `None` when the document data could not be read.
    pub(crate) vertical: Option<bool>,
    pub(crate) page_progression: Option<PageProgressionDirection>,
    pub(crate) rendition: Option<PublicationRendition>,
    pub(crate) drm: bool,
    /// Something was left out at a limit of this reading.
    pub(crate) over_limit: bool,
    /// Whether the book has a cover could not be told.
    pub(crate) cover_unknown: bool,
    /// Whether the book is fixed layout could not be told.
    pub(crate) layout_unknown: bool,
    /// The chapters' paths and the table of contents, when asked for and told.
    pub(crate) contents: Option<(Vec<String>, Vec<TocEntry>)>,
}

/// Read the facts of a KFX book from the head of a CONT container: its index,
/// the metadata, the document data, the resource list and the cover. The text
/// is not read.
///
/// A cover the metadata does not name is the one the chapters show first, which
/// takes the sections and the storylines too.
///
/// `None` means that these cannot say what opening the book would say, and the
/// book is to be opened in full: a KFX-ZIP, a book without storylines (a Print
/// Replica), parts that are compressed or not laid out as expected, book
/// metadata over the limits. Other parts over the limits leave out what they
/// would tell (see [`KfxBibliography::over_limit`]).
///
/// Of an encrypted book the entities that are not encrypted are read; nothing is
/// decrypted.
pub(crate) fn read_bibliography<R: Read + Seek>(
    reader: R,
    max_cover_bytes: u64,
    navigation: bool,
) -> Result<Option<KfxBibliography>> {
    match read_head(reader, max_cover_bytes, navigation) {
        // A book these parts cannot be read from is the full opening's to judge:
        // it says what is wrong, or that the book is protected.
        Err(error) if error.kind() != crate::ErrorKind::Io => Ok(None),
        found => found,
    }
}

fn read_head<R: Read + Seek>(
    mut reader: R,
    max_cover_bytes: u64,
    navigation: bool,
) -> Result<Option<KfxBibliography>> {
    let len = reader.seek(std::io::SeekFrom::End(0))?;
    if len > MAX_FILE_BYTES {
        return Err(Error::limit_exceeded("kfx file size"));
    }
    let source = FileSource {
        file: RefCell::new(reader),
        len: len as usize,
    };
    if source.len < 4 || source.read(0, 4)?.as_ref() != b"CONT" {
        return Ok(None);
    }
    let mut drm = match check_drm_markers(&source) {
        Ok(()) => false,
        Err(error) if error.protection().is_some() => true,
        Err(error) => return Err(error),
    };
    let index = parse_index(&source, true)?;
    drm |= index.drm;

    // The envelope of the first entity of each type says whether that type is
    // encrypted or compressed.
    let mut seen: HashSet<u64> = HashSet::new();
    for &(_, typ, start, end) in &index.rows {
        if seen.insert(typ) {
            let envelope = read_envelope(&source, start, end, 64)?;
            drm |= envelope.drm;
            if envelope.compressed && !drm {
                return Ok(None);
            }
        }
    }
    if !drm && !(seen.contains(&T_SECTION) && seen.contains(&T_STORYLINE)) {
        return Ok(None);
    }

    let mut kept = Kept {
        values: MAX_BIBLIOGRAPHY_KEPT_VALUES,
        bytes: MAX_BIBLIOGRAPHY_KEPT_BYTES,
    };
    let mut over = index.symbols_over;
    let mut layout_unknown = false;
    let mut cover_unknown = false;

    let mut facts = KfxFacts::default();
    // 題の無い答えは返せないので、書誌の実体が上限を超える本は開く。
    let Part::Read(entries) = kept.values(&source, &index, T_BOOK_METADATA, &mut drm)? else {
        return Ok(None);
    };
    for value in &entries {
        facts.take_metadata(value);
    }
    drop(entries);
    let has_resources = index.rows.iter().any(|row| row.1 == T_EXTERNAL_RESOURCE);
    let mut direction = None;
    match kept.values(&source, &index, T_DOCUMENT_DATA, &mut drm)? {
        Part::Read(document) => {
            if !drm || !document.is_empty() {
                direction = Some(document.iter().fold((false, false), |found, value| {
                    let read = document_direction(value);
                    (found.0 | read.0, found.1 | read.1)
                }));
            }
        }
        _ => over = true,
    }

    // The full opening also takes the mark of fixed layout from entities of
    // other types, and from a PDF among the resources.
    if !drm && !facts.fixed_layout {
        let mut total = 0usize;
        for &(_, typ, start, end) in &index.rows {
            if TYPES_WITHOUT_LAYOUT_MARK.contains(&typ) {
                continue;
            }
            total = total.saturating_add(end - start);
            if end - start > MAX_BIBLIOGRAPHY_ENTITY_BYTES || total > MAX_BIBLIOGRAPHY_TYPE_BYTES {
                (over, layout_unknown) = (true, true);
                break;
            }
            let envelope = read_envelope(&source, start, end, usize::MAX)?;
            if envelope.drm || envelope.compressed {
                return Ok(None);
            }
            let ion = &envelope.raw[envelope.header..];
            if may_mark_fixed_layout(ion) {
                match parse_ion_within(ion, MAX_BIBLIOGRAPHY_ENTITY_VALUES) {
                    Part::Read((value, _)) => facts.fixed_layout |= marks_fixed_layout(&value),
                    Part::Over => (over, layout_unknown) = (true, true),
                    Part::Open => {}
                }
            }
        }
    }

    if navigation && drm {
        return Ok(None);
    }
    // 章の並びは、目次と名前の無い表紙に要る。どちらも要らなければ、章の無い本（開くと誤り）を
    // 見分けるために、章が 1 つあることだけを確かめる。名前の表が無いと、章の名前が開いた本と違う。
    let mut chapters = None;
    let mut chapters_over = index.symbols_over;
    if !drm && !index.symbols_over {
        if navigation || facts.cover_name.is_none() {
            match chapters_from_parts(&source, &index, navigation, &mut kept)? {
                Part::Read(found) => chapters = Some(found),
                Part::Over => chapters_over = true,
                Part::Open => return Ok(None),
            }
        } else {
            match has_chapter(&source, &index)? {
                Part::Read(()) => {}
                Part::Over => chapters_over = true,
                Part::Open => return Ok(None),
            }
        }
    }
    over |= navigation && chapters_over;

    let ids = symbol_ids(&index.symbols);
    let media = raw_media_rows(&index);
    let mut resources = Vec::new();
    let mut cover = None;
    // 名前の表紙が無いとき、章が最初に見せる画像を探す相手。
    let mut images = None;
    if has_resources {
        let read = match index.symbols_over {
            true => Part::Over,
            false => kept.values(&source, &index, T_EXTERNAL_RESOURCE, &mut drm)?,
        };
        if let Part::Read(read) = read {
            resources = read;
            if let Some(&name) = facts.cover_name.as_deref().and_then(|name| ids.get(name)) {
                cover =
                    cover_of_resource(&source, &ids, &media, &resources, name, max_cover_bytes)?;
            }
            // Without a named cover the full opening takes the first image the
            // chapters show, and failing that one of the resources.
            let wants_images = cover.is_none() && !drm;
            let wants_pdf = !drm && !facts.fixed_layout;
            if wants_images || wants_pdf {
                let survey = survey_resources(&source, &ids, &media, &resources, wants_images)?;
                // 画像の合計が上限を超える本は開けないので、ここで分かれば答えず、全部開く道に
                // 誤りを返させる。固定レイアウトで表紙に名前がある本は画像を調べないので、
                // 表紙を答える。
                if matches!(survey.images, Part::Over) {
                    return Ok(None);
                }
                if wants_pdf {
                    facts.fixed_layout = survey.holds_pdf;
                }
                if wants_images {
                    // 名前の表紙が画像でなかった本は、ここで章の並びを読む。
                    if chapters.is_none() && !chapters_over {
                        match chapters_from_parts(&source, &index, navigation, &mut kept)? {
                            Part::Read(found) => chapters = Some(found),
                            Part::Over => chapters_over = true,
                            Part::Open => return Ok(None),
                        }
                    }
                    match survey.images {
                        Part::Read(shown) if !chapters_over => images = Some(shown),
                        Part::Read(_) | Part::Over => (over, cover_unknown) = (true, true),
                        Part::Open => return Ok(None),
                    }
                }
            }
        } else {
            (over, cover_unknown) = (true, true);
            layout_unknown |= !facts.fixed_layout;
        }
    }

    let mut contents = None;
    if let Some(chapters) = chapters.filter(|_| navigation || images.is_some()) {
        let targets = navigation
            .then(|| toc_target_ids(chapters.navigation.as_ref(), &chapters.nav_containers));
        let walked = walk_storylines(&source, &chapters, targets.as_ref(), images.as_ref())?;
        let complete = match walked.read {
            Part::Read(()) => true,
            Part::Over => false,
            Part::Open => return Ok(None),
        };
        if navigation {
            if complete {
                match contents_from_parts(&chapters, &walked.element_chapter, &walked.leading) {
                    Some(read) => contents = Some(read),
                    None => return Ok(None),
                }
            } else {
                over = true;
            }
        }
        if let Some(images) = images {
            // 上限に当たる前に見つかった画像は、本の最初の画像。
            let first = match walked.first_image {
                Some(name) => Some(name),
                None if complete => images.keys().copied().min(),
                None => {
                    (over, cover_unknown) = (true, true);
                    None
                }
            };
            if let Some(name) = first {
                let Some(found) =
                    cover_of_resource(&source, &ids, &media, &resources, name, max_cover_bytes)?
                else {
                    return Ok(None);
                };
                cover = Some(found);
            }
        }
    }
    // 表紙を読む途中で保護が分かった本は、目次を返さない。
    if navigation && drm {
        return Ok(None);
    }
    Ok(Some(KfxBibliography {
        contents,
        title: facts.title,
        metadata: facts.metadata,
        cover,
        vertical: direction.map(|(_, vertical)| vertical),
        page_progression: direction.map(|(rtl, vertical)| {
            if rtl || vertical {
                PageProgressionDirection::Rtl
            } else {
                PageProgressionDirection::Ltr
            }
        }),
        rendition: facts.fixed_layout.then(fixed_rendition),
        drm,
        over_limit: over,
        cover_unknown,
        layout_unknown,
    }))
}

/// The entity types whose content does not mark the book fixed layout: those
/// [`build_book`] reads for something else.
const TYPES_WITHOUT_LAYOUT_MARK: [u64; 14] = [
    T_BC_RAW_MEDIA,
    T_BC_RAW_FONT,
    T_BOOK_METADATA,
    T_METADATA,
    T_DOCUMENT_DATA,
    T_BOOK_NAVIGATION,
    T_NAV_CONTAINER,
    T_SECTION,
    T_STORYLINE,
    T_CONTENT,
    T_RUBY_READINGS,
    T_STYLE,
    T_ANCHOR,
    T_EXTERNAL_RESOURCE,
];

/// Whether an entity of these Ion bytes may hold a mark of fixed layout. The
/// marks are looked for in string values, which hold their UTF-8 bytes as
/// written, so without `yj_` in the bytes there is no need to build the value.
fn may_mark_fixed_layout(ion: &[u8]) -> bool {
    ion.windows(3).any(|window| window == b"yj_")
}

/// Whether an entity of another type says the book is fixed layout.
fn marks_fixed_layout(value: &Ion) -> bool {
    ion_contains_string(value, "yj_fixed_layout", 0)
        || ion_contains_string(value, "yj_pdf_support", 0)
}

/// What the heads of the resources say.
struct Survey {
    /// A resource is a PDF, which makes the full opening call the book fixed
    /// layout.
    holds_pdf: bool,
    /// The resources the full opening would show as images, each under its
    /// name's symbol, to the short key [`walk_storylines`] knows them by.
    /// `Open` when the book is to be opened to tell, `Over` when their images
    /// are more than opening takes.
    images: Part<HashMap<u64, String>>,
}

/// Only the first bytes of each resource are read, once.
fn survey_resources(
    source: &dyn Source,
    ids: &HashMap<&str, u64>,
    media: &HashMap<u64, (usize, usize)>,
    resources: &[Ion],
    wants_images: bool,
) -> Result<Survey> {
    let named: HashMap<u64, (Option<&str>, Option<&str>)> = resources
        .iter()
        .filter_map(external_resource)
        .map(|(name, location, mime)| (name, (location, mime)))
        .collect();
    let mut holds_pdf = false;
    let mut images = HashMap::new();
    let mut opened = false;
    let mut total = 0usize;
    for (name, (location, mime)) in named {
        let Some(&(start, end)) = location
            .and_then(|location| ids.get(location))
            .and_then(|id| media.get(id))
        else {
            continue;
        };
        let envelope = read_envelope(source, start, end, 64)?;
        let at = start + envelope.header;
        let size = end - at;
        let pdf = mime == Some("application/pdf") || starts_with_pdf(source, at, end)?;
        holds_pdf |= pdf;
        opened |= envelope.drm || envelope.compressed;
        if !pdf && size <= MAX_IMAGE_BYTES {
            total = total.saturating_add(size);
            if wants_images && total <= MAX_TOTAL_IMAGE_BYTES {
                images.insert(name, name.to_string());
            }
        }
    }
    let images = match () {
        () if opened => Part::Open,
        () if total > MAX_TOTAL_IMAGE_BYTES => Part::Over,
        () => Part::Read(images),
    };
    Ok(Survey { holds_pdf, images })
}

/// The row of each raw media entity; the last one when an ID has several.
fn raw_media_rows(index: &ContainerIndex) -> HashMap<u64, (usize, usize)> {
    index
        .rows
        .iter()
        .filter(|row| row.1 == T_BC_RAW_MEDIA)
        .map(|&(id, _, start, end)| (id, (start, end)))
        .collect()
}

/// The image resource `name` as a cover; `None` when it is not an image the
/// head of the container gives.
fn cover_of_resource(
    source: &dyn Source,
    ids: &HashMap<&str, u64>,
    media: &HashMap<u64, (usize, usize)>,
    resources: &[Ion],
    name: u64,
    max_cover_bytes: u64,
) -> Result<Option<KfxCover>> {
    let Some((_, Some(location), mime)) = resources
        .iter()
        .rev()
        .filter_map(external_resource)
        .find(|resource| resource.0 == name)
    else {
        return Ok(None);
    };
    let Some(&(start, end)) = ids.get(location).and_then(|id| media.get(id)) else {
        return Ok(None);
    };
    let envelope = read_envelope(source, start, end, 64)?;
    let at = start + envelope.header;
    let size = end - at;
    if envelope.drm || envelope.compressed || size > MAX_IMAGE_BYTES {
        return Ok(None);
    }
    let head = source.read(at, end.min(at + 16))?;
    if head.starts_with(b"%PDF-") || mime == Some("application/pdf") {
        return Ok(None);
    }
    let path = image_path(location, name, image_extension(mime, &head));
    let bytes = if max_cover_bytes > 0 && size as u64 <= max_cover_bytes {
        Some(read_shared(source, at, size)?)
    } else {
        None
    };
    let media_type = image_media_type(&path);
    Ok(Some((path, media_type, bytes)))
}

/// The sections of `value`'s first reading order that names any, into
/// `reading_order` unless it has one.
fn take_reading_order(value: &Ion, reading_order: &mut Vec<u64>) {
    let Some(orders) = value.field(F_READING_ORDERS).and_then(Ion::as_list) else {
        return;
    };
    for order in orders {
        if let Some(list) = order.field(F_SECTIONS).and_then(Ion::as_list) {
            let names: Vec<u64> = list.iter().filter_map(Ion::as_symbol).collect();
            if reading_order.is_empty() && !names.is_empty() {
                *reading_order = names;
            }
        }
    }
}

/// The storyline a section shows, under the section's name.
fn take_section(value: &Ion, sections: &mut HashMap<u64, u64>) {
    let Some(name) = value.field(F_SECTION_NAME).and_then(Ion::as_symbol) else {
        return;
    };
    let story = value
        .field(F_PAGE_TEMPLATES)
        .and_then(Ion::as_list)
        .and_then(|templates| templates.first())
        .and_then(|template| template.field(F_STORY_NAME))
        .and_then(Ion::as_symbol);
    if let Some(story) = story {
        sections.insert(name, story);
    }
}

/// The chapters, in reading order, as storyline and file name; sections
/// without a storyline leave none. Without a reading order the sections are
/// taken in the order of their names.
fn chapter_plan<'a, S>(
    reading_order: Vec<u64>,
    sections: &HashMap<u64, u64>,
    storylines: &'a HashMap<u64, S>,
    symbols: &HashMap<u64, String>,
    warnings: &mut Warnings,
) -> Result<Vec<(&'a S, String)>> {
    let section_order: Vec<u64> = if reading_order.is_empty() {
        let mut names: Vec<u64> = sections.keys().copied().collect();
        names.sort_unstable();
        names
    } else {
        reading_order
    };
    if section_order.len() > MAX_CHAPTERS {
        return Err(Error::limit_exceeded("kfx chapter count"));
    }
    let mut plan: Vec<(&S, String)> = Vec::new();
    for (section_index, section_name) in section_order.iter().enumerate() {
        let Some(storyline) = sections
            .get(section_name)
            .and_then(|story| storylines.get(story))
        else {
            let name = symbols.get(section_name).map(String::as_str);
            warnings.push(BookWarningKind::ChapterMissing, name);
            continue;
        };
        let name = symbols
            .get(section_name)
            .filter(|name| plain_name(name))
            .cloned()
            .unwrap_or_else(|| format!("section{section_index}"));
        plan.push((storyline, format!("{name}.xhtml")));
    }
    Ok(plan)
}

/// The table of contents of the book's navigation entity.
fn navigation_toc(
    navigation: Option<&Ion>,
    nav_containers: &HashMap<u64, Ion>,
    element_chapter: &HashMap<i64, usize>,
    leading: &HashSet<i64>,
    hrefs: &[String],
    warnings: &mut Warnings,
) -> Vec<TocEntry> {
    let mut toc = Vec::new();
    let Some(orders) = navigation.and_then(Ion::as_list) else {
        return toc;
    };
    for order in orders {
        let Some(containers) = order.field(F_NAV_CONTAINERS).and_then(Ion::as_list) else {
            continue;
        };
        for container in containers {
            // A container is either written out in place or
            // named by the symbol of its own entity.
            let container = match container.as_symbol() {
                Some(id) => match nav_containers.get(&id) {
                    Some(found) => found,
                    None => {
                        warnings.push(BookWarningKind::TocUnreadable, None);
                        continue;
                    }
                },
                None => container,
            };
            if container.field(F_NAV_TYPE).and_then(Ion::as_symbol) != Some(SYM_TOC) {
                continue;
            }
            if let Some(entries) = container.field(F_ENTRIES).and_then(Ion::as_list) {
                read_toc_entries(entries, 0, element_chapter, leading, hrefs, &mut toc);
            }
        }
    }
    toc
}

/// The reading order of a book and what its navigation says, from the entities
/// that say them. The storylines are only located: each is read again when it
/// is used, so that no more than one is held.
struct PartChapters {
    /// (storyline row, file name) of each chapter, in reading order.
    plan: Vec<((usize, usize), String)>,
    navigation: Option<Ion>,
    nav_containers: HashMap<u64, Ion>,
}

/// An entity of a partial reading that is dropped after use, with its values.
fn part_value(source: &dyn Source, start: usize, end: usize) -> Result<Part<Ion>> {
    if end - start > MAX_BIBLIOGRAPHY_ENTITY_BYTES {
        return Ok(Part::Over);
    }
    let envelope = read_envelope(source, start, end, usize::MAX)?;
    if envelope.drm || envelope.compressed {
        return Ok(Part::Open);
    }
    let ion = &envelope.raw[envelope.header..];
    Ok(
        match parse_ion_within(ion, MAX_BIBLIOGRAPHY_ENTITY_VALUES) {
            Part::Read((value, _)) => Part::Read(value),
            Part::Over => Part::Over,
            Part::Open => Part::Open,
        },
    )
}

/// The type of the Ion value at `at`, and where its content starts and ends; `None` when it is
/// not a value that ends by `end`. A leading version marker is skipped.
fn ion_head(source: &dyn Source, mut at: usize, end: usize) -> Result<Option<(u8, usize, usize)>> {
    let mut head = source.read(at, end.min(at.saturating_add(16)))?;
    if head.starts_with(b"\xe0\x01\x00\xea") {
        at += 4;
        head = source.read(at, end.min(at.saturating_add(16)))?;
    }
    let Some(&descriptor) = head.first() else {
        return Ok(None);
    };
    let typ = descriptor >> 4;
    let mut len = usize::from(descriptor & 0x0f);
    let mut start = at + 1;
    // 長さ 15 はどの型でも null。ほかに型 0 と 15 は、解く器が読まない。
    if len != 15 && matches!(typ, 0 | 15) {
        return Ok(None);
    }
    if len == 15 || typ == 1 {
        len = 0;
    } else if len == 14 {
        let mut parser = IonParser::new(head.get(1..).unwrap_or_default());
        let room = parser.bytes.len();
        let Some(read) = parser
            .var_uint(room)
            .ok()
            .and_then(|len| usize::try_from(len).ok())
        else {
            return Ok(None);
        };
        len = read;
        start += parser.pos;
    }
    Ok(start
        .checked_add(len)
        .filter(|value_end| *value_end <= end)
        .map(|value_end| (typ, start, value_end)))
}

/// The number at `at` in the variable length form, and where it ends.
fn ion_number(source: &dyn Source, at: usize, end: usize) -> Result<Option<(u64, usize)>> {
    let bytes = source.read(at, end.min(at.saturating_add(10)))?;
    let mut parser = IonParser::new(&bytes);
    Ok(parser
        .var_uint(bytes.len())
        .ok()
        .map(|number| (number, at + parser.pos)))
}

/// The fields a storyline's name is looked for among.
const MAX_STORYLINE_FIELDS: usize = 1000;
/// What is read of a storyline at once, to look for its name.
const STORYLINE_HEAD_BYTES: usize = 4096;

/// A source with the bytes from `start` already read.
struct Window<'a> {
    source: &'a dyn Source,
    start: usize,
    bytes: Cow<'a, [u8]>,
}

impl Source for Window<'_> {
    fn len(&self) -> usize {
        self.source.len()
    }
    fn read(&self, start: usize, end: usize) -> Result<Cow<'_, [u8]>> {
        let held = start
            .checked_sub(self.start)
            .zip(end.checked_sub(self.start))
            .and_then(|(from, to)| self.bytes.get(from..to));
        match held {
            Some(bytes) => Ok(Cow::Borrowed(bytes)),
            None => self.source.read(start, end),
        }
    }
    fn read_into(&self, start: usize, buffer: &mut [u8]) -> Result<()> {
        self.source.read_into(start, buffer)
    }
    fn lazy_media(&self) -> bool {
        self.source.lazy_media()
    }
}

/// The name of the storyline at `[start, end)`. Only the heads of its fields are read, so that a
/// storyline of any size is placed among the chapters.
fn story_name(source: &dyn Source, start: usize, end: usize) -> Result<Part<Option<u64>>> {
    // 欄の頭を 1 つずつ読みに行かないよう、実体の先頭をまとめて読んでおく。
    let source = &Window {
        source,
        start,
        bytes: source.read(start, end.min(start.saturating_add(STORYLINE_HEAD_BYTES)))?,
    };
    let envelope = read_envelope(source, start, end, 64)?;
    if envelope.drm || envelope.compressed {
        return Ok(Part::Open);
    }
    let Some(mut head) = ion_head(source, start + envelope.header, end)? else {
        return Ok(Part::Open);
    };
    // 注釈は飛ばす。
    for _ in 0..MAX_ION_DEPTH {
        if head.0 != 14 {
            break;
        }
        let Some((length, at)) = ion_number(source, head.1, head.2)? else {
            return Ok(Part::Open);
        };
        let Some(inner) = usize::try_from(length)
            .ok()
            .and_then(|length| at.checked_add(length))
        else {
            return Ok(Part::Open);
        };
        let Some(next) = ion_head(source, inner, head.2)? else {
            return Ok(Part::Open);
        };
        head = next;
    }
    match head.0 {
        13 => {}
        14 => return Ok(Part::Open),
        _ => return Ok(Part::Read(None)),
    }
    let (mut at, struct_end) = (head.1, head.2);
    for _ in 0..MAX_STORYLINE_FIELDS {
        if at >= struct_end {
            return Ok(Part::Read(None));
        }
        let Some((field, value_at)) = ion_number(source, at, struct_end)? else {
            return Ok(Part::Open);
        };
        let Some((typ, value_start, value_end)) = ion_head(source, value_at, struct_end)? else {
            return Ok(Part::Open);
        };
        if field == F_STORY_NAME {
            // `0x7f` は null のシンボルで、名前ではない。
            let null = value_start == value_end
                && source.read(value_start - 1, value_start)?.as_ref() == [0x7f];
            if typ != 7 || value_end - value_start > 8 || null {
                return Ok(Part::Read(None));
            }
            let name = source.read(value_start, value_end)?;
            let name = name.iter().fold(0u64, |acc, &b| (acc << 8) | u64::from(b));
            return Ok(Part::Read(Some(name)));
        }
        at = value_end;
    }
    Ok(Part::Open)
}

/// The navigation is read only when `navigation` asks for it.
fn chapters_from_parts(
    source: &dyn Source,
    index: &ContainerIndex,
    navigation: bool,
    kept: &mut Kept,
) -> Result<Part<PartChapters>> {
    let mut reading_order = Vec::new();
    let mut sections = HashMap::new();
    let mut storylines = HashMap::new();
    let mut book_navigation = None;
    let mut nav_containers = HashMap::new();
    let mut total = 0usize;
    for &(id, typ, start, end) in &index.rows {
        let wanted = match typ {
            T_METADATA | T_DOCUMENT_DATA | T_SECTION | T_STORYLINE => true,
            T_BOOK_NAVIGATION | T_NAV_CONTAINER => navigation,
            _ => false,
        };
        if !wanted {
            continue;
        }
        crate::cancel::check()?;
        if typ == T_STORYLINE {
            match story_name(source, start, end)? {
                Part::Read(Some(name)) => {
                    storylines.insert(name, (start, end));
                }
                Part::Read(None) => {}
                Part::Over => return Ok(Part::Over),
                Part::Open => return Ok(Part::Open),
            }
            continue;
        }
        if matches!(typ, T_BOOK_NAVIGATION | T_NAV_CONTAINER) {
            if end - start > MAX_BIBLIOGRAPHY_ENTITY_BYTES {
                return Ok(Part::Over);
            }
            let envelope = read_envelope(source, start, end, usize::MAX)?;
            if envelope.drm || envelope.compressed {
                return Ok(Part::Open);
            }
            let value = match kept.parse(&envelope.raw[envelope.header..], end - start) {
                Part::Read(value) => value,
                Part::Over => return Ok(Part::Over),
                Part::Open => return Ok(Part::Open),
            };
            if typ == T_NAV_CONTAINER {
                nav_containers.insert(id, value);
            } else {
                book_navigation = Some(value);
            }
            continue;
        }
        total = total.saturating_add(end - start);
        if total > MAX_BIBLIOGRAPHY_TYPE_BYTES {
            return Ok(Part::Over);
        }
        let value = match part_value(source, start, end)? {
            Part::Read(value) => value,
            Part::Over => return Ok(Part::Over),
            Part::Open => return Ok(Part::Open),
        };
        if typ == T_SECTION {
            take_section(&value, &mut sections);
        } else {
            take_reading_order(&value, &mut reading_order);
        }
    }
    let mut warnings = Warnings::default();
    let plan: Vec<_> = chapter_plan(
        reading_order,
        &sections,
        &storylines,
        &index.symbols,
        &mut warnings,
    )?
    .into_iter()
    .map(|(row, file)| (*row, file))
    .collect();
    if plan.is_empty() {
        return Ok(Part::Open);
    }
    Ok(Part::Read(PartChapters {
        plan,
        navigation: book_navigation,
        nav_containers,
    }))
}

/// Whether the book has a chapter. The sections are read one at a time, and the
/// storylines' names only as far as the one a section shows.
fn has_chapter(source: &dyn Source, index: &ContainerIndex) -> Result<Part<()>> {
    let mut reading_order = Vec::new();
    let mut total = 0usize;
    let rows = |wanted: &'static [u64]| {
        index
            .rows
            .iter()
            .filter(move |row| wanted.contains(&row.1))
            .map(|&(_, _, start, end)| (start, end))
    };
    for (start, end) in rows(&[T_METADATA, T_DOCUMENT_DATA]) {
        crate::cancel::check()?;
        total = total.saturating_add(end - start);
        if total > MAX_BIBLIOGRAPHY_TYPE_BYTES {
            return Ok(Part::Over);
        }
        match part_value(source, start, end)? {
            Part::Read(value) => take_reading_order(&value, &mut reading_order),
            Part::Over => return Ok(Part::Over),
            Part::Open => return Ok(Part::Open),
        }
    }
    // 章が多すぎる本の誤りは、全部開く道が返す。
    let chapters = match reading_order.len() {
        0 => rows(&[T_SECTION]).count(),
        listed => listed,
    };
    if chapters > MAX_CHAPTERS {
        return Ok(Part::Open);
    }
    let listed: HashSet<u64> = reading_order.into_iter().collect();
    let mut storyline_rows = rows(&[T_STORYLINE]);
    let mut storylines = HashSet::new();
    for (start, end) in rows(&[T_SECTION]) {
        crate::cancel::check()?;
        total = total.saturating_add(end - start);
        if total > MAX_BIBLIOGRAPHY_TYPE_BYTES {
            return Ok(Part::Over);
        }
        let value = match part_value(source, start, end)? {
            Part::Read(value) => value,
            Part::Over => return Ok(Part::Over),
            Part::Open => return Ok(Part::Open),
        };
        let mut section = HashMap::new();
        take_section(&value, &mut section);
        for (name, story) in section {
            if !listed.is_empty() && !listed.contains(&name) {
                continue;
            }
            while !storylines.contains(&story) {
                let Some((start, end)) = storyline_rows.next() else {
                    break;
                };
                crate::cancel::check()?;
                match story_name(source, start, end)? {
                    Part::Read(found) => storylines.extend(found),
                    Part::Over => return Ok(Part::Over),
                    Part::Open => return Ok(Part::Open),
                }
            }
            if storylines.contains(&story) {
                return Ok(Part::Read(()));
            }
        }
    }
    Ok(Part::Open)
}

/// Each storyline the chapters show, once, with the index of the first chapter
/// that shows it, until `take` says to stop.
fn each_storyline(
    source: &dyn Source,
    chapters: &PartChapters,
    mut take: impl FnMut(usize, &Ion) -> Result<bool>,
) -> Result<Part<()>> {
    let mut seen = HashSet::new();
    let mut total = 0usize;
    for (chapter_index, &(row, _)) in chapters.plan.iter().enumerate() {
        if !seen.insert(row) {
            continue;
        }
        crate::cancel::check()?;
        total = total.saturating_add(row.1 - row.0);
        if total > MAX_BIBLIOGRAPHY_TYPE_BYTES {
            return Ok(Part::Over);
        }
        let storyline = match part_value(source, row.0, row.1)? {
            Part::Read(storyline) => storyline,
            Part::Over => return Ok(Part::Over),
            Part::Open => return Ok(Part::Open),
        };
        if !take(chapter_index, &storyline)? {
            break;
        }
    }
    Ok(Part::Read(()))
}

/// What one walk through the storylines finds.
struct Walked {
    /// Whether the walk reached where it was to stop.
    read: Part<()>,
    /// The chapter of each position of `targets`.
    element_chapter: HashMap<i64, usize>,
    /// The elements at the start of a chapter.
    leading: HashSet<i64>,
    /// The name of the first image the chapters show.
    first_image: Option<u64>,
}

/// Walk the storylines once for the positions the contents point to and for the
/// first image shown, found by the same walk that renders the chapters.
fn walk_storylines(
    source: &dyn Source,
    chapters: &PartChapters,
    targets: Option<&HashSet<i64>>,
    images: Option<&HashMap<u64, String>>,
) -> Result<Walked> {
    let (contents, anchors, rubies) = (HashMap::new(), HashMap::new(), HashMap::new());
    let no_targets = HashSet::new();
    let chapter_files: Vec<String> = chapters.plan.iter().map(|(_, file)| file.clone()).collect();
    let mut element_chapter = HashMap::new();
    let mut leading = HashSet::new();
    let mut first_image = None;
    let read = each_storyline(source, chapters, |chapter_index, storyline| {
        if let Some(targets) = targets {
            let mut here = HashMap::new();
            collect_element_ids(storyline, 0, chapter_index, &mut here);
            leading_ids(storyline, &mut leading);
            for (id, chapter) in here {
                if targets.contains(&id) {
                    element_chapter.entry(id).or_insert(chapter);
                }
            }
        }
        if let Some(images) = images.filter(|_| first_image.is_none()) {
            let mut shown = HashMap::new();
            let mut render = ChapterRender {
                contents: &contents,
                anchors: &anchors,
                targets: &no_targets,
                chapter_files: &chapter_files,
                rubies: &rubies,
                resource_paths: images,
                element_chapter: &mut shown,
                chapter_index,
                images: Vec::new(),
                text_bytes: 0,
                text_limit: MAX_TEXT_BYTES,
                exceeded: false,
            };
            let mut body = String::new();
            if let Some(list) = storyline.field(F_CONTENT_LIST).and_then(Ion::as_list) {
                for item in list {
                    crate::cancel::check()?;
                    body.clear();
                    render.item(item, 0, &mut body);
                    if let Some(key) = render.images.first() {
                        first_image = key.parse().ok();
                        break;
                    }
                }
            }
        }
        Ok(targets.is_some() || (images.is_some() && first_image.is_none()))
    })?;
    Ok(Walked {
        read,
        element_chapter,
        leading,
        first_image,
    })
}

/// The positions the entries of the table of contents point to.
fn toc_targets(entries: &[Ion], level: usize, targets: &mut HashSet<i64>) {
    if level >= MAX_TOC_DEPTH {
        return;
    }
    for entry in entries {
        if let Some(id) = entry
            .field(F_TARGET_POSITION)
            .and_then(|pos| pos.field(F_ID))
            .and_then(Ion::as_int)
        {
            targets.insert(id);
        }
        if let Some(children) = entry.field(F_ENTRIES).and_then(Ion::as_list) {
            // 名前の無い項目は深さを増やさないので、深さは値の入れ子で抑える。
            toc_targets(children, level + 1, targets);
        }
    }
}

/// The positions the table of contents points to. Only these are remembered: all
/// the positions of a book grow with its length.
fn toc_target_ids(navigation: Option<&Ion>, nav_containers: &HashMap<u64, Ion>) -> HashSet<i64> {
    let mut targets = HashSet::new();
    let orders = navigation.and_then(Ion::as_list);
    for order in orders.unwrap_or_default() {
        let containers = order.field(F_NAV_CONTAINERS).and_then(Ion::as_list);
        for container in containers.unwrap_or_default() {
            let container = container
                .as_symbol()
                .and_then(|id| nav_containers.get(&id))
                .unwrap_or(container);
            if let Some(entries) = container.field(F_ENTRIES).and_then(Ion::as_list) {
                toc_targets(entries, 0, &mut targets);
            }
        }
    }
    targets
}

/// The chapters' paths and the table of contents, or `None` when the book is to
/// be opened to tell. The text is not read.
fn contents_from_parts(
    chapters: &PartChapters,
    element_chapter: &HashMap<i64, usize>,
    leading: &HashSet<i64>,
) -> Option<(Vec<String>, Vec<TocEntry>)> {
    let hrefs: Vec<String> = chapters
        .plan
        .iter()
        .map(|(_, file)| format!("{KFX_DIR}/{file}"))
        .collect();
    // 章が欠ける警告は目次の警告ではない。目次が欠けるときは、開いて確かめる。
    let mut toc_warnings = Warnings::default();
    let toc = navigation_toc(
        chapters.navigation.as_ref(),
        &chapters.nav_containers,
        element_chapter,
        leading,
        &hrefs,
        &mut toc_warnings,
    );
    toc_warnings.0.is_empty().then_some((hrefs, toc))
}

fn build_book(
    source: &dyn Source,
    entities: &[Entity<'_>],
    symbols: &HashMap<u64, String>,
    positions: bool,
) -> Result<BookParts> {
    let mut book = BookParts::default();
    let mut facts = KfxFacts::default();

    // Content entities: name symbol -> text strings.
    let mut contents: HashMap<u64, Vec<String>> = HashMap::new();
    // Ruby readings by group symbol -> reading index -> text.
    let mut rubies: HashMap<u64, HashMap<i64, String>> = HashMap::new();
    // Styles by name symbol.
    let mut styles: HashMap<u64, KfxStyle> = HashMap::new();
    // Storylines by story name symbol.
    let mut storylines: HashMap<u64, Ion> = HashMap::new();
    // Sections by section name symbol -> story name symbol.
    let mut sections: HashMap<u64, u64> = HashMap::new();
    // Anchors by anchor name symbol -> where they lead.
    let mut anchors: HashMap<u64, Anchor> = HashMap::new();
    // External resources by resource name symbol -> (location, MIME type).
    let mut resources: HashMap<u64, (Option<String>, Option<String>)> = HashMap::new();
    // Raw media payloads by entity ID.
    let mut raw_media: HashMap<u64, &Payload<'_>> = HashMap::new();
    let mut reading_order: Vec<u64> = Vec::new();
    let mut navigation: Option<Ion> = None;
    let mut nav_containers: HashMap<u64, Ion> = HashMap::new();
    let mut total_text = 0usize;
    let mut warnings = Warnings::default();

    for entity in entities {
        if entity.typ == T_BC_RAW_MEDIA {
            raw_media.insert(entity.id, &entity.data);
            continue;
        }
        // Embedded fonts are not used yet; their bytes are not Ion.
        if entity.typ == T_BC_RAW_FONT {
            continue;
        }
        let Payload::Bytes(data) = &entity.data else {
            continue;
        };
        let Ok(value) = parse_ion(data) else {
            warnings.push(BookWarningKind::ResourceUnreadable, None);
            continue;
        };
        match entity.typ {
            T_BOOK_METADATA => facts.take_metadata(&value),
            T_METADATA | T_DOCUMENT_DATA => {
                take_reading_order(&value, &mut reading_order);
                if entity.typ == T_DOCUMENT_DATA {
                    let (rtl, vertical) = document_direction(&value);
                    if rtl || vertical {
                        book.page_progression = PageProgressionDirection::Rtl;
                    }
                    book.vertical |= vertical;
                }
            }
            T_BOOK_NAVIGATION => navigation = Some(value),
            T_NAV_CONTAINER => {
                nav_containers.insert(entity.id, value);
            }
            T_SECTION => take_section(&value, &mut sections),
            T_STORYLINE => {
                if let Some(name) = value.field(F_STORY_NAME).and_then(Ion::as_symbol) {
                    storylines.insert(name, value);
                }
            }
            T_CONTENT => {
                if let Some(name) = value.field(F_NAME).and_then(Ion::as_symbol) {
                    let mut texts = Vec::new();
                    if let Some(list) = value.field(F_CONTENT_LIST).and_then(Ion::as_list) {
                        for item in list {
                            if let Some(text) = item.as_str() {
                                total_text += text.len();
                                if total_text > MAX_TEXT_BYTES {
                                    return Err(Error::limit_exceeded("kfx text size"));
                                }
                                texts.push(text.to_string());
                            }
                        }
                    }
                    contents.insert(name, texts);
                }
            }
            T_RUBY_READINGS => {
                let Some(group) = value.field(F_RUBY_GROUP).and_then(Ion::as_id) else {
                    continue;
                };
                let readings = rubies.entry(group).or_default();
                if let Some(list) = value.field(F_CONTENT_LIST).and_then(Ion::as_list) {
                    for item in list {
                        let (Some(index), Some(text)) = (
                            item.field(F_RUBY_INDEX).and_then(Ion::as_int),
                            item.field(F_CONTENT).and_then(Ion::as_str),
                        ) else {
                            continue;
                        };
                        total_text += text.len();
                        if total_text > MAX_TEXT_BYTES {
                            return Err(Error::limit_exceeded("kfx text size"));
                        }
                        readings.insert(index, text.to_string());
                    }
                }
            }
            T_STYLE => {
                if let Some(name) = value.field(F_STYLE_NAME).and_then(Ion::as_symbol) {
                    let family = value.field(F_FONT_FAMILY).and_then(|family| {
                        family
                            .as_str()
                            .map(str::to_string)
                            .or_else(|| family.as_symbol().and_then(|id| symbols.get(&id).cloned()))
                    });
                    let style = KfxStyle {
                        monospace: family.as_deref().is_some_and(is_monospace_family),
                        bold: value.field(F_FONT_WEIGHT).and_then(Ion::as_symbol) == Some(SYM_BOLD),
                        italic: value.field(F_FONT_STYLE).and_then(Ion::as_symbol)
                            == Some(SYM_ITALIC),
                        font_size_em: value.field(F_FONT_SIZE).and_then(length_em),
                        color: value
                            .field(F_TEXT_COLOR)
                            .and_then(Ion::as_int)
                            .map(|c| c as u32),
                        margin_top_em: value.field(F_MARGIN_TOP).and_then(length_em),
                        margin_bottom_em: value.field(F_MARGIN_BOTTOM).and_then(length_em),
                    };
                    styles.insert(name, style);
                }
            }
            T_ANCHOR => {
                let Some(name) = value.field(F_ANCHOR_NAME).and_then(Ion::as_symbol) else {
                    continue;
                };
                if let Some(uri) = value.field(F_URI).and_then(Ion::as_str) {
                    anchors.insert(name, Anchor::External(uri.to_string()));
                } else if let Some(element) = value
                    .field(F_POSITION)
                    .and_then(|position| position.field(F_ID))
                    .and_then(Ion::as_int)
                {
                    anchors.insert(name, Anchor::Element(element));
                }
            }
            T_EXTERNAL_RESOURCE => {
                if let Some((name, location, mime)) = external_resource(&value) {
                    let owned = |text: Option<&str>| text.map(str::to_string);
                    resources.insert(name, (owned(location), owned(mime)));
                }
            }
            _ => {
                if marks_fixed_layout(&value) {
                    facts.fixed_layout = true;
                }
            }
        }
    }

    // Pair each external resource with its raw media payload.
    // The resource's `location` is the name of a symbol, and
    // the raw media entity carries that symbol's ID as its
    // entity ID. A resource with no such entity is not used:
    // the two lists are never paired by position, because
    // nothing makes their orders agree. `symbols` is already
    // the unified table when fragments were merged, and the
    // entity IDs were remapped with it.
    let KfxFacts {
        title,
        metadata: mut found_metadata,
        cover_name,
        mut fixed_layout,
        double_page_spread,
    } = facts;
    book.title = title;
    let symbol_ids = symbol_ids(symbols);
    let mut resource_paths: HashMap<u64, String> = HashMap::new();
    // 使う PDF の候補（いちばん長いもの）。読むのは、使うと決まってから 1 回だけ。
    let mut pdf_candidate: Option<&Payload<'_>> = None;
    let mut total_image = 0usize;
    let mut resource_names: Vec<u64> = resources.keys().copied().collect();
    resource_names.sort_unstable();
    for name in &resource_names {
        let (location, mime) = &resources[name];
        let Some(location) = location else {
            continue;
        };
        let Some(media) = symbol_ids
            .get(location.as_str())
            .and_then(|id| raw_media.get(id))
            .copied()
        else {
            warnings.push(BookWarningKind::ResourceMissing, Some(location));
            continue;
        };
        if media_is_pdf(source, media)? || mime.as_deref() == Some("application/pdf") {
            // Print Replica: the embedded PDF is the book.
            if pdf_candidate.is_none_or(|current| media.len() > current.len()) {
                pdf_candidate = Some(media);
            }
            fixed_layout = true;
            continue;
        }
        if media.len() > MAX_IMAGE_BYTES {
            warnings.push(
                BookWarningKind::LimitReached(crate::Limit::EntryBytes),
                Some(location),
            );
            continue;
        }
        total_image += media.len();
        if total_image > MAX_TOTAL_IMAGE_BYTES {
            return Err(Error::limit_exceeded("kfx image size"));
        }
        // 画像は、ここで 1 枚ずつ読み、本に写したら手放す。
        let payload = media_shared(source, media)?;
        let ext = image_extension(mime.as_deref(), &payload);
        let path = image_path(location, *name, ext);
        book.insert_image(path.clone(), payload);
        resource_paths.insert(*name, path);
    }
    // Print Replica with no usable storyline: hand the
    // embedded PDF to the PDF reader, keeping KFX metadata.
    if let Some(media) = pdf_candidate {
        if storylines.is_empty() {
            let pdf = media_bytes(source, media)?;
            let mut pdf_book = print_replica_pdf(&pdf, positions)?;
            if !book.title.is_empty() {
                pdf_book.title = book.title.clone();
                found_metadata.titles = vec![book.title.clone()];
            }
            if !found_metadata.creators.is_empty() {
                pdf_book.metadata.creators = found_metadata.creators.clone();
            }
            pdf_book.metadata.titles = found_metadata.titles.clone();
            pdf_book.fixed_layout = true;
            return Ok(pdf_book);
        }
    }

    // CSS classes for named styles.
    let mut css = String::new();
    if book.vertical {
        css.push_str("body{writing-mode:vertical-rl;}\n");
    }
    for (name, style) in &styles {
        let declarations = style.to_css();
        if !declarations.is_empty() {
            css.push_str(&format!(".kfx-s{name}{{{declarations}}}\n"));
        }
    }
    book.css = css;

    let plan = chapter_plan(
        reading_order,
        &sections,
        &storylines,
        symbols,
        &mut warnings,
    )?;
    // Element ID -> chapter index, for navigation targets and
    // links (which may lead forward).
    let mut element_chapter: HashMap<i64, usize> = HashMap::new();
    for (chapter_index, (storyline, _)) in plan.iter().enumerate() {
        collect_element_ids(storyline, 0, chapter_index, &mut element_chapter);
    }
    let chapter_files: Vec<String> = plan.iter().map(|(_, file)| file.clone()).collect();
    // The elements links and the table of contents lead to get an `id`.
    let mut targets: HashSet<i64> = anchors
        .values()
        .filter_map(|anchor| match anchor {
            Anchor::Element(id) => Some(*id),
            Anchor::External(_) => None,
        })
        .collect();
    targets.extend(toc_target_ids(navigation.as_ref(), &nav_containers));
    let mut leading = HashSet::new();
    for (storyline, _) in &plan {
        leading_ids(storyline, &mut leading);
    }
    // (chapter index, image key) of every image shown, in
    // reading order, for the fixed-layout pages.
    let mut shown_images: Vec<(usize, String)> = Vec::new();
    for (chapter_index, (storyline, file)) in plan.iter().enumerate() {
        crate::cancel::check()?;
        let mut body = String::new();
        let mut render = ChapterRender {
            contents: &contents,
            anchors: &anchors,
            targets: &targets,
            chapter_files: &chapter_files,
            rubies: &rubies,
            resource_paths: &resource_paths,
            element_chapter: &mut element_chapter,
            chapter_index,
            images: Vec::new(),
            text_bytes: total_text,
            text_limit: MAX_TEXT_BYTES,
            exceeded: false,
        };
        if let Some(list) = storyline.field(F_CONTENT_LIST).and_then(Ion::as_list) {
            for item in list {
                render.item(item, 0, &mut body);
            }
        }
        if render.exceeded {
            return Err(Error::limit_exceeded("kfx text size"));
        }
        total_text = render.text_bytes;
        shown_images.extend(render.images.into_iter().map(|key| (chapter_index, key)));
        book.chapters.push(ChapterPart {
            href: format!("{KFX_DIR}/{file}"),
            xhtml: format!(
                "<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>{}</title></head><body>{body}</body></html>",
                escape_html(&book.title)
            ).into(),
            linear: true,
            spine_index: chapter_index,
            idref: None,
            semantic_types: Vec::new(),
            continued: false,
            itemref_id: None,
            marks: Default::default(),
        });
    }
    // The cover: the resource the metadata names. Without one,
    // the first image the chapters show, and failing that the
    // image whose resource name has the lowest symbol ID, so the
    // choice never depends on map order.
    let cover_path = cover_name
        .as_deref()
        .and_then(|name| symbol_ids.get(name))
        .and_then(|name| resource_paths.get(name))
        .or_else(|| shown_images.first().map(|(_, key)| key))
        .or_else(|| {
            resource_names
                .iter()
                .find_map(|name| resource_paths.get(name))
        });
    if let Some(path) = cover_path {
        book.cover = Some(Cover::new(path.clone(), image_media_type(path)));
    }
    if book.chapters.is_empty() {
        return Err(Error::missing("kfx storyline content"));
    }

    // Table of contents from the navigation entity.
    let hrefs: Vec<String> = book.chapters.iter().map(|c| c.href.clone()).collect();
    let toc = navigation_toc(
        navigation.as_ref(),
        &nav_containers,
        &element_chapter,
        &leading,
        &hrefs,
        &mut warnings,
    );
    book.toc = toc;
    book.warnings = warnings.0;

    if fixed_layout {
        book.fixed_layout = true;
        book.rendition = Rendition {
            layout: Some("pre-paginated".to_string()),
            spread: Some(RenditionSpread::Auto),
            ..Rendition::default()
        };
        book.renditions = vec![fixed_rendition()];
        // Page images in reading order become fixed-layout
        // pages; text chapters stay for search/read-aloud.
        let mut pages = Vec::new();
        for (chapter_index, href) in &shown_images {
            let Some(bytes) = book.images.get(href) else {
                continue;
            };
            let (width, height) = match image_dimensions(bytes) {
                Some((w, h)) => (Some(w), Some(h)),
                None => (None, None),
            };
            let media_type = image_media_type(href);
            pages.push(FixedLayoutPage {
                has_more_than_image: false,
                reflowable: false,
                stretched: Default::default(),
                spine_index: pages.len(),
                chapter_index: Some(*chapter_index),
                href: href.clone(),
                idref: None,
                linear: true,
                width,
                height,
                image: Some(FixedLayoutImage {
                    href: href.clone(),
                    media_type: media_type.to_string(),
                    width,
                    height,
                }),
                page_spread: None,
                text_map: None,
            });
            if pages.len() > MAX_CHAPTERS {
                return Err(Error::limit_exceeded("kfx fixed page count"));
            }
        }
        if double_page_spread {
            assign_page_sides(&mut pages, book.page_progression);
        }
        book.fixed_layout_pages = pages;
    }
    book.metadata = found_metadata;
    if book.title.is_empty() {
        book.title = "KFX".to_string();
    }
    Ok(book)
}

/// An item's inline content as positions: each character of
/// its text takes one, and so does each inline child (an
/// image, or a nested text item), whose XHTML is kept in
/// `children` under its position (the slot in `chars` holds a
/// placeholder). Style events count these positions.
#[derive(Default)]
struct Inline {
    chars: Vec<char>,
    /// (position, XHTML), in position order.
    children: Vec<(usize, String)>,
}

impl Inline {
    fn push_text(&mut self, text: &str) {
        self.chars.extend(text.chars());
    }

    fn push_child(&mut self, html: String) {
        self.children.push((self.chars.len(), html));
        self.chars.push('\u{fffc}');
    }

    fn len(&self) -> usize {
        self.chars.len()
    }

    /// The XHTML of positions `from..to`: text escaped, child
    /// XHTML as it is.
    fn html(&self, from: usize, to: usize) -> String {
        let first = self.children.partition_point(|(at, _)| *at < from);
        let mut out = String::new();
        let mut pos = from;
        for (at, html) in self.children[first..].iter().take_while(|(at, _)| *at < to) {
            out.push_str(&escape_html(
                &self.chars[pos..*at].iter().collect::<String>(),
            ));
            out.push_str(html);
            pos = at + 1;
        }
        out.push_str(&escape_html(
            &self.chars[pos..to].iter().collect::<String>(),
        ));
        out
    }
}

/// What a style event puts on its range of positions.
#[derive(Clone)]
enum Mark {
    /// A link, as an `<a href>`.
    Link(String),
    /// A style class, as a `<span>`.
    Style(u64),
    /// A reading over the range, as `<ruby>`.
    Ruby(String),
}

impl Mark {
    /// Outer to inner: a link wraps a style, which wraps a
    /// ruby when they start together.
    fn rank(&self) -> u8 {
        match self {
            Mark::Link(_) => 0,
            Mark::Style(_) => 1,
            Mark::Ruby(_) => 2,
        }
    }

    fn open(&self) -> String {
        match self {
            Mark::Link(uri) => format!("<a href=\"{}\">", escape_html(uri)),
            Mark::Style(style) => format!("<span class=\"kfx-s{style}\">"),
            Mark::Ruby(_) => "<ruby>".to_string(),
        }
    }

    fn close(&self) -> String {
        match self {
            Mark::Link(_) => "</a>".to_string(),
            Mark::Style(_) => "</span>".to_string(),
            Mark::Ruby(reading) => format!("<rt>{}</rt></ruby>", escape_html(reading)),
        }
    }
}

/// A style event: a range of positions and what it puts there.
struct Event {
    offset: usize,
    length: usize,
    mark: Mark,
}

/// The XHTML of one item's own inline content, and whether it
/// already includes the item's children (an item whose child
/// list mixes text and inline children shows them in place,
/// so they must not be rendered a second time).
struct Text {
    html: String,
    children_done: bool,
}

/// Where an anchor (a link target) leads.
enum Anchor {
    /// An address outside the book, used as it is.
    External(String),
    /// A content element of the book, by its ID.
    Element(i64),
}

/// What rendering one chapter's storyline needs, and what it
/// finds: the text, link and image tables are read-only, the
/// element IDs seen are recorded for navigation targets, and
/// the images shown are listed in document order.
struct ChapterRender<'a> {
    contents: &'a HashMap<u64, Vec<String>>,
    anchors: &'a HashMap<u64, Anchor>,
    /// Element IDs that links lead to: these get an `id`.
    targets: &'a HashSet<i64>,
    /// File name of each chapter, from the chapter directory.
    chapter_files: &'a [String],
    /// Ruby readings: group symbol -> reading index -> text.
    rubies: &'a HashMap<u64, HashMap<i64, String>>,
    resource_paths: &'a HashMap<u64, String>,
    element_chapter: &'a mut HashMap<i64, usize>,
    chapter_index: usize,
    /// Keys (in [`Book::images`]) of the images the chapter
    /// shows, in document order.
    images: Vec<String>,
    /// Bytes of text taken so far: the text entities already
    /// stored, plus every piece of text a chapter puts on its
    /// pages (a text entity referred to many times counts each
    /// time).
    text_bytes: usize,
    text_limit: usize,
    /// Set when `text_bytes` went over `text_limit`; the text
    /// that would have gone over is left out.
    exceeded: bool,
}

/// Which side of a spread each page is on, in a book laid out
/// in spreads. The pages themselves carry no side: a section
/// that shows two pages is one spread, whose first page is on
/// the right when pages turn right to left and on the left
/// otherwise. A section with a single page is not part of a
/// spread, and its page is left without a side.
fn assign_page_sides(pages: &mut [FixedLayoutPage], direction: PageProgressionDirection) {
    let (first, second) = if direction == PageProgressionDirection::Rtl {
        (PageSpreadSide::Right, PageSpreadSide::Left)
    } else {
        (PageSpreadSide::Left, PageSpreadSide::Right)
    };
    let mut start = 0;
    while start < pages.len() {
        let chapter = pages[start].chapter_index;
        let end = pages[start..]
            .iter()
            .position(|page| page.chapter_index != chapter)
            .map_or(pages.len(), |len| start + len);
        if end - start == 2 {
            pages[start].page_spread = Some(first);
            pages[start + 1].page_spread = Some(second);
        }
        start = end;
    }
}

/// How deep table of contents entries may nest.
const MAX_TOC_DEPTH: usize = 64;

/// Read `entries` and the entries nested in them, in order,
/// each after its parent. `level` is the nesting depth of
/// `entries`; at most [`MAX_TOC_ENTRIES`] are kept, and
/// entries nested deeper than [`MAX_TOC_DEPTH`] are left out.
fn read_toc_entries(
    entries: &[Ion],
    level: usize,
    element_chapter: &HashMap<i64, usize>,
    leading: &HashSet<i64>,
    hrefs: &[String],
    toc: &mut Vec<TocEntry>,
) {
    if level >= MAX_TOC_DEPTH {
        return;
    }
    for entry in entries {
        // 上限より 1 件多く持つ。切ったことは、本を作る所が知らせる。
        if toc.len() > MAX_TOC_ENTRIES {
            return;
        }
        let label = entry
            .field(F_REPRESENTATION)
            .and_then(|rep| rep.field(F_LABEL))
            .and_then(Ion::as_str)
            .unwrap_or("")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let target_id = entry
            .field(F_TARGET_POSITION)
            .and_then(|pos| pos.field(F_ID))
            .and_then(Ion::as_int);
        let chapter_index = target_id
            .and_then(|id| element_chapter.get(&id).copied())
            .unwrap_or(0);
        // An entry with no label is left out, and the entries
        // inside it stay at its level.
        let child_level = if label.is_empty() {
            level
        } else {
            toc.push(TocEntry {
                label,
                href: hrefs.get(chapter_index).cloned().unwrap_or_default(),
                // The start of a chapter is reached without a fragment, so
                // that finding it reads no chapter.
                fragment: target_id
                    .filter(|id| {
                        *id >= 0 && element_chapter.contains_key(id) && !leading.contains(id)
                    })
                    .map(element_id),
                level,
                chapter_index: Some(chapter_index),
                at: None,
                epub_type: None,
            });
            level + 1
        };
        if let Some(children) = entry.field(F_ENTRIES).and_then(Ion::as_list) {
            read_toc_entries(children, child_level, element_chapter, leading, hrefs, toc);
        }
    }
}

/// The `id` attribute value of the content element `element`.
fn element_id(element: i64) -> String {
    format!("kfx-{element}")
}

/// Record the elements nothing of their chapter comes before: the first item of
/// the storyline, then its first child, and so on while the item has no text of
/// its own.
fn leading_ids(storyline: &Ion, ids: &mut HashSet<i64>) {
    let mut item = storyline;
    for _ in 0..=64 {
        let Some(first) = item
            .field(F_CONTENT_LIST)
            .and_then(Ion::as_list)
            .and_then(<[Ion]>::first)
        else {
            return;
        };
        if let Some(id) = first.field(F_ID).and_then(Ion::as_int) {
            ids.insert(id);
        }
        if first.field(F_CONTENT).is_some() {
            return;
        }
        item = first;
    }
}

/// Record the chapter of `item` and of everything inside it.
fn collect_element_ids(item: &Ion, depth: usize, chapter: usize, ids: &mut HashMap<i64, usize>) {
    if depth > 64 {
        return;
    }
    if let Some(id) = item.field(F_ID).and_then(Ion::as_int) {
        ids.entry(id).or_insert(chapter);
    }
    if let Some(children) = item.field(F_CONTENT_LIST).and_then(Ion::as_list) {
        for child in children {
            collect_element_ids(child, depth + 1, chapter, ids);
        }
    }
}

/// `path` (an archive path under [`KFX_DIR`]) as a reference
/// from a chapter, which lives in the same directory: the
/// layout resolves it against the chapter's own path.
fn chapter_relative(path: &str) -> &str {
    path.strip_prefix(KFX_DIR)
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(path)
}

/// How many elements one text may have open at once.
const MAX_EVENT_DEPTH: usize = 64;

/// A range of positions that is still to be opened.
struct Span {
    start: usize,
    end: usize,
    mark: Mark,
}

impl Span {
    /// The order of opening: earlier first, then the longer
    /// (the one that contains the other), then outer marks
    /// before inner ones.
    fn order(&self) -> (usize, usize, u8) {
        (self.start, usize::MAX - self.end, self.mark.rank())
    }
}

/// The spans still to be opened, in the order of [`Span::order`]; of equal ones,
/// the one put in first. A heap, as the events of one item can be many and in
/// any order.
#[derive(Default)]
struct Pending {
    spans: BinaryHeap<Reverse<Queued>>,
    put: usize,
}

struct Queued {
    key: ((usize, usize, u8), usize),
    span: Span,
}

impl PartialEq for Queued {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Eq for Queued {}

impl PartialOrd for Queued {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Queued {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.key.cmp(&other.key)
    }
}

impl Pending {
    fn put(&mut self, span: Span) {
        let key = (span.order(), self.put);
        self.put += 1;
        self.spans.push(Reverse(Queued { key, span }));
    }

    fn next(&mut self) -> Option<Span> {
        self.spans.pop().map(|Reverse(queued)| queued.span)
    }
}

/// `inline` with the style events applied as nested links,
/// spans and ruby. Events whose ranges cross are cut where
/// the inner one ends so the markup stays nested: a link or
/// style is cut around a ruby (a reading is never split), and
/// of two crossing ruby the later one stops where the earlier
/// ends.
fn apply_events(inline: &Inline, events: Vec<Event>) -> String {
    let len = inline.len();
    let mut pending = Pending::default();
    for event in events {
        if event.offset < len {
            let end = event.offset.saturating_add(event.length).min(len);
            pending.put(Span {
                start: event.offset,
                end,
                mark: event.mark,
            });
        }
    }
    if pending.spans.is_empty() {
        return inline.html(0, len);
    }
    // Opened elements and where each closes, innermost last.
    let mut open: Vec<Span> = Vec::new();
    // Cuts make more spans; this keeps the work in proportion
    // to the events given.
    let mut budget = pending.spans.len().saturating_mul(4).saturating_add(64);
    let mut out = String::new();
    let mut pos = 0usize;
    // Close what ends at or before `at`.
    fn close_until(
        inline: &Inline,
        open: &mut Vec<Span>,
        out: &mut String,
        pos: &mut usize,
        at: usize,
    ) {
        while let Some(top) = open.last() {
            if top.end > at {
                break;
            }
            out.push_str(&inline.html(*pos, top.end));
            *pos = top.end;
            out.push_str(&top.mark.close());
            open.pop();
        }
    }
    while let Some(mut span) = pending.next() {
        close_until(inline, &mut open, &mut out, &mut pos, span.start);
        if span.end <= span.start {
            continue;
        }
        if open.len() >= MAX_EVENT_DEPTH || budget == 0 {
            continue;
        }
        // The elements still open end inside `span` when they
        // end before it does.
        while let Some(top) = open.last() {
            if top.end >= span.end {
                break;
            }
            let is_ruby = matches!(span.mark, Mark::Ruby(_));
            let top_is_ruby = matches!(top.mark, Mark::Ruby(_));
            if is_ruby && !top_is_ruby {
                // Close the link or style where the ruby
                // starts and open its rest inside the ruby.
                out.push_str(&inline.html(pos, span.start));
                pos = span.start;
                let Some(top) = open.pop() else { break };
                out.push_str(&top.mark.close());
                pending.put(Span {
                    start: span.start,
                    end: top.end,
                    mark: top.mark,
                });
            } else if is_ruby {
                span.end = top.end;
                break;
            } else {
                let rest = Span {
                    start: top.end,
                    end: span.end,
                    mark: span.mark.clone(),
                };
                span.end = top.end;
                pending.put(rest);
                break;
            }
        }
        if span.end <= span.start {
            continue;
        }
        budget -= 1;
        out.push_str(&inline.html(pos, span.start));
        pos = span.start;
        out.push_str(&span.mark.open());
        open.push(span);
    }
    close_until(inline, &mut open, &mut out, &mut pos, usize::MAX);
    out.push_str(&inline.html(pos, len));
    out
}

impl ChapterRender<'_> {
    /// Count `bytes` of text against the limit; false once it
    /// is over, and the text must be left out.
    fn take(&mut self, bytes: usize) -> bool {
        self.text_bytes = self.text_bytes.saturating_add(bytes);
        if self.text_bytes > self.text_limit {
            self.exceeded = true;
        }
        !self.exceeded
    }

    /// The `href` of a link to `anchor`: an outside address as
    /// it is, an element of the book as the file name of its
    /// chapter and the `id` the element is given. None when the
    /// element is in no chapter.
    fn link(&self, anchor: u64) -> Option<String> {
        match self.anchors.get(&anchor)? {
            Anchor::External(uri) => Some(uri.clone()),
            Anchor::Element(element) => {
                let chapter = self.element_chapter.get(element)?;
                let file = self.chapter_files.get(*chapter)?;
                Some(format!("{file}#{}", element_id(*element)))
            }
        }
    }

    /// The style events of an item. A ruby reading is text
    /// the page shows, so it counts toward the text limit; one
    /// that would go over is left out.
    fn events(&mut self, item: &Ion) -> Vec<Event> {
        let mut events = Vec::new();
        let Some(list) = item.field(F_STYLE_EVENTS).and_then(Ion::as_list) else {
            return events;
        };
        for event in list {
            let offset = event.field(F_OFFSET).and_then(Ion::as_int).unwrap_or(0);
            let length = event.field(F_LENGTH).and_then(Ion::as_int).unwrap_or(0);
            if offset < 0 || length <= 0 {
                continue;
            }
            let (offset, length) = (offset as usize, length as usize);
            if let Some(uri) = event
                .field(F_LINK_TO)
                .and_then(Ion::as_symbol)
                .and_then(|anchor| self.link(anchor))
            {
                events.push(Event {
                    offset,
                    length,
                    mark: Mark::Link(uri),
                });
            }
            if let Some(style) = event.field(F_STYLE).and_then(Ion::as_symbol) {
                events.push(Event {
                    offset,
                    length,
                    mark: Mark::Style(style),
                });
            }
            let Some(readings) = event
                .field(F_RUBY_GROUP)
                .and_then(Ion::as_id)
                .and_then(|group| self.rubies.get(&group))
            else {
                continue;
            };
            // One reading for the whole range, or one for each
            // part of it (a part's offset counts from the
            // start of the range).
            let mut wanted: Vec<(usize, usize, &String)> = Vec::new();
            if let Some(parts) = event.field(F_RUBY_PARTS).and_then(Ion::as_list) {
                for part in parts {
                    let (Some(at), Some(len), Some(reading)) = (
                        part.field(F_OFFSET).and_then(Ion::as_int),
                        part.field(F_LENGTH).and_then(Ion::as_int),
                        part.field(F_RUBY_INDEX)
                            .and_then(Ion::as_int)
                            .and_then(|index| readings.get(&index)),
                    ) else {
                        continue;
                    };
                    if at < 0 || len <= 0 {
                        continue;
                    }
                    wanted.push((offset.saturating_add(at as usize), len as usize, reading));
                }
            } else if let Some(reading) = event
                .field(F_RUBY_INDEX)
                .and_then(Ion::as_int)
                .and_then(|index| readings.get(&index))
            {
                wanted.push((offset, length, reading));
            }
            for (offset, length, reading) in wanted {
                self.text_bytes = self.text_bytes.saturating_add(reading.len());
                if self.text_bytes > self.text_limit {
                    self.exceeded = true;
                    return events;
                }
                events.push(Event {
                    offset,
                    length,
                    mark: Mark::Ruby(reading.clone()),
                });
            }
        }
        events
    }

    /// The text `content` (field 145) of an item: a reference
    /// to a string of a text entity, or the string itself.
    fn own_text(&self, item: &Ion) -> Option<String> {
        let content = item.field(F_CONTENT)?;
        if let Some(text) = content.as_str() {
            return Some(text.to_string());
        }
        let name = content.field(F_NAME).and_then(Ion::as_symbol)?;
        let index = usize::try_from(content.field(F_INDEX).and_then(Ion::as_int)?).ok()?;
        self.contents.get(&name)?.get(index).cloned()
    }

    /// Own inline content of an item, with its style events
    /// applied.
    fn text(&mut self, item: &Ion, depth: usize) -> Text {
        let mixed = item
            .field(F_CONTENT_LIST)
            .and_then(Ion::as_list)
            .filter(|list| list.iter().any(|entry| entry.as_str().is_some()));
        let mut inline = Inline::default();
        let children_done = if let Some(list) = mixed {
            // A child list that mixes strings and inline
            // children: the strings are text, and each child
            // takes one position in place.
            for entry in list {
                match entry.as_str() {
                    Some(text) => {
                        if !self.take(text.len()) {
                            break;
                        }
                        inline.push_text(text);
                    }
                    None => inline.push_child(self.inline_child(entry, depth + 1)),
                }
            }
            true
        } else {
            if let Some(text) = self.own_text(item) {
                if self.take(text.len()) {
                    inline.push_text(&text);
                }
            }
            false
        };
        Text {
            html: apply_events(&inline, self.events(item)),
            children_done,
        }
    }

    /// An inline child of a text item, as XHTML for the middle
    /// of a line.
    fn inline_child(&mut self, child: &Ion, depth: usize) -> String {
        if depth > 64 {
            return String::new();
        }
        if let Some(id) = child.field(F_ID).and_then(Ion::as_int) {
            self.element_chapter.entry(id).or_insert(self.chapter_index);
        }
        match child.field(F_TYPE).and_then(Ion::as_symbol) {
            Some(SYM_IMAGE) => {
                let mut out = String::new();
                self.image(child, "", false, &mut out);
                out
            }
            Some(SYM_TEXT) | Some(SYM_INLINE) | None => {
                let class = self.attributes(child);
                let text = self.text(child, depth);
                let mut inner = text.html;
                if !text.children_done {
                    self.children(child, depth, &mut inner);
                }
                format!("<span{class}>{inner}</span>")
            }
            Some(_) => {
                let mut out = String::new();
                self.item(child, depth, &mut out);
                out
            }
        }
    }

    /// Append an image item to `out` as `<img>`, wrapped in a
    /// paragraph with the item's style class unless it is inline.
    /// Nothing when the resource is not in the book.
    fn image(&mut self, item: &Ion, class: &str, block: bool, out: &mut String) {
        let alt = item.field(F_ALT_TEXT).and_then(Ion::as_str).unwrap_or("");
        let Some(path) = item
            .field(F_RESOURCE_NAME)
            .and_then(Ion::as_symbol)
            .and_then(|name| self.resource_paths.get(&name))
        else {
            // Nothing to show, but a link may lead here.
            if class.contains(" id=") {
                out.push_str(&format!("<span{class}></span>"));
            }
            return;
        };
        if block {
            out.push_str("<p");
            out.push_str(class);
            out.push('>');
        }
        out.push_str("<img src=\"");
        chapter_relative(path)
            .chars()
            .for_each(|c| push_escaped(out, c));
        out.push_str("\" alt=\"");
        alt.chars().for_each(|c| push_escaped(out, c));
        out.push_str("\"/>");
        if block {
            out.push_str("</p>");
        }
        self.images.push(path.clone());
    }

    fn children(&mut self, item: &Ion, depth: usize, out: &mut String) {
        if let Some(children) = item.field(F_CONTENT_LIST).and_then(Ion::as_list) {
            for child in children {
                self.item(child, depth + 1, out);
            }
        }
    }

    /// The children of `item` after its own text, unless the
    /// text already showed them.
    fn children_after(&mut self, item: &Ion, depth: usize, text: &Text, out: &mut String) {
        if !text.children_done {
            self.children(item, depth, out);
        }
    }

    /// The `class` and `id` attributes of an item's element: the
    /// class of its style, and an `id` when a link leads to it.
    fn attributes(&self, item: &Ion) -> String {
        let mut attrs = String::new();
        if let Some(style) = item.field(F_STYLE).and_then(Ion::as_symbol) {
            attrs.push_str(&format!(" class=\"kfx-s{style}\""));
        }
        attrs.push_str(&self.id_attribute(item));
        attrs
    }

    /// The `id` attribute of an item's element, when a link leads to it.
    fn id_attribute(&self, item: &Ion) -> String {
        item.field(F_ID)
            .and_then(Ion::as_int)
            .filter(|id| *id >= 0 && self.targets.contains(id))
            .map(|id| format!(" id=\"{}\"", element_id(id)))
            .unwrap_or_default()
    }

    /// Render one storyline content item (paragraph, heading,
    /// image, list, table, footnote, or nested container) as
    /// XHTML. Unknown element types keep their text and
    /// children rather than dropping content.
    fn item(&mut self, item: &Ion, depth: usize, out: &mut String) {
        if depth > 64 {
            return;
        }
        if let Some(id) = item.field(F_ID).and_then(Ion::as_int) {
            self.element_chapter.entry(id).or_insert(self.chapter_index);
        }
        let typ = item.field(F_TYPE).and_then(Ion::as_symbol);
        let attrs = self.attributes(item);
        match typ {
            Some(SYM_IMAGE) => self.image(item, &attrs, true, out),
            Some(SYM_LIST) => {
                out.push_str(&format!("<ul{attrs}>"));
                self.children(item, depth, out);
                out.push_str("</ul>");
            }
            Some(SYM_LIST_ITEM) => {
                out.push_str(&format!("<li{attrs}>"));
                let text = self.text(item, depth);
                out.push_str(&text.html);
                self.children_after(item, depth, &text, out);
                out.push_str("</li>");
            }
            Some(SYM_TABLE) => {
                out.push_str(&format!("<table{attrs}>"));
                if let Some(rows) = item.field(F_CONTENT_LIST).and_then(Ion::as_list) {
                    for row in rows.iter().take(4096) {
                        self.table_row(row, depth, out);
                    }
                }
                out.push_str("</table>");
            }
            Some(SYM_TABLE_ROW) => self.table_row(item, depth, out),
            Some(SYM_FOOTNOTE) => {
                out.push_str(&format!("<aside{attrs} epub:type=\"footnote\">"));
                let text = self.text(item, depth);
                if !text.html.is_empty() {
                    out.push_str(&format!("<p>{}</p>", text.html));
                }
                self.children_after(item, depth, &text, out);
                out.push_str("</aside>");
            }
            Some(SYM_SIDEBAR) | Some(SYM_FIGURE) | Some(SYM_CONTAINER) => {
                let tag = match typ {
                    Some(SYM_SIDEBAR) => "aside",
                    Some(SYM_FIGURE) => "figure",
                    _ => "div",
                };
                out.push_str(&format!("<{tag}{attrs}>"));
                let text = self.text(item, depth);
                if !text.html.is_empty() {
                    out.push_str(&format!("<p>{}</p>", text.html));
                }
                self.children_after(item, depth, &text, out);
                out.push_str(&format!("</{tag}>"));
            }
            Some(SYM_INLINE) => {
                out.push_str(&format!("<span{attrs}>"));
                let text = self.text(item, depth);
                out.push_str(&text.html);
                self.children_after(item, depth, &text, out);
                out.push_str("</span>");
            }
            Some(SYM_TEXT) | None => {
                let heading = item
                    .field(F_HEADING_LEVEL)
                    .and_then(Ion::as_int)
                    .filter(|level| (1..=6).contains(level));
                let text = self.text(item, depth);
                if text.html.is_empty() {
                    // Nothing to show, but a link may lead here.
                    if attrs.contains(" id=") {
                        out.push_str(&format!("<span{attrs}></span>"));
                    }
                    self.children_after(item, depth, &text, out);
                    return;
                }
                match heading {
                    Some(level) => {
                        out.push_str(&format!("<h{level}{attrs}>{}</h{level}>", text.html));
                    }
                    None => out.push_str(&format!("<p{attrs}>{}</p>", text.html)),
                }
                self.children_after(item, depth, &text, out);
            }
            _ => {
                let text = self.text(item, depth);
                if !text.html.is_empty() {
                    out.push_str(&format!("<p{attrs}>{}</p>", text.html));
                }
                self.children_after(item, depth, &text, out);
            }
        }
    }

    fn table_row(&mut self, row: &Ion, depth: usize, out: &mut String) {
        if depth > 64 {
            return;
        }
        if let Some(id) = row.field(F_ID).and_then(Ion::as_int) {
            self.element_chapter.entry(id).or_insert(self.chapter_index);
        }
        let attrs = self.id_attribute(row);
        out.push_str(&format!("<tr{attrs}>"));
        if let Some(cells) = row.field(F_CONTENT_LIST).and_then(Ion::as_list) {
            for cell in cells.iter().take(1024) {
                if let Some(id) = cell.field(F_ID).and_then(Ion::as_int) {
                    self.element_chapter.entry(id).or_insert(self.chapter_index);
                }
                let header = cell.field(F_HEADER).is_some_and(|v| {
                    v.as_bool().unwrap_or(false) || v.as_int().is_some_and(|n| n != 0)
                });
                let tag = if header { "th" } else { "td" };
                let class = cell
                    .field(F_STYLE)
                    .and_then(Ion::as_symbol)
                    .map(|style| format!(" class=\"kfx-s{style}\""))
                    .unwrap_or_default();
                let mut attrs = self.id_attribute(cell);
                if let Some(span) = cell
                    .field(F_TABLE_COLUMN_SPAN)
                    .and_then(Ion::as_int)
                    .filter(|span| (2..=64).contains(span))
                {
                    attrs.push_str(&format!(" colspan=\"{span}\""));
                }
                if let Some(span) = cell
                    .field(F_TABLE_ROW_SPAN)
                    .and_then(Ion::as_int)
                    .filter(|span| (2..=64).contains(span))
                {
                    attrs.push_str(&format!(" rowspan=\"{span}\""));
                }
                out.push_str(&format!("<{tag}{class}{attrs}>"));
                let text = self.text(cell, depth + 1);
                out.push_str(&text.html);
                self.children_after(cell, depth + 1, &text, out);
                out.push_str(&format!("</{tag}>"));
            }
        }
        out.push_str("</tr>");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::Book;
    use crate::book::{BookParts, ChapterPart};

    /// The parser under test, for every book these tests make: what
    /// `open_info` says of it is also what opening it says.
    fn parse_kfx_book(bytes: &[u8]) -> Result<Book> {
        let opened = super::parse_kfx_book(bytes, true).map(crate::book::BookParts::into_book);
        let info = crate::open_info_reader(std::io::Cursor::new(bytes), crate::Format::Kfx);
        match &opened {
            Ok(_) => {
                let book = crate::open_bytes(bytes, crate::Format::Kfx).unwrap();
                let info =
                    info.unwrap_or_else(|e| panic!("{e:?} {:?}", &bytes[..40.min(bytes.len())]));
                crate::info::tests::assert_same_facts(&info, &book.info(), "kfx");
                let asked = crate::OpenOptions::default().with_navigation(true);
                let info = asked
                    .open_info_reader(std::io::Cursor::new(bytes), crate::Format::Kfx)
                    .unwrap();
                if let Some(navigation) = info.navigation() {
                    assert_eq!(navigation.toc(), book.toc());
                    let read: Vec<_> = navigation.chapters().iter().map(|c| c.href()).collect();
                    let opened: Vec<_> = book.chapters().map(|c| c.href()).collect();
                    assert_eq!(read, opened);
                } else {
                    assert_ne!(info.protection(), crate::Protection::Unprotected);
                }
            }
            Err(error) if error.protection().is_some() => {
                assert_eq!(info.unwrap().protection(), error.protection().unwrap());
            }
            Err(_) => {}
        }
        opened
    }

    // Minimal Ion writer for fixtures (self-generated).
    fn var_uint(mut value: u64) -> Vec<u8> {
        let mut groups = vec![(value & 0x7f) as u8];
        value >>= 7;
        while value > 0 {
            groups.push((value & 0x7f) as u8);
            value >>= 7;
        }
        groups.reverse();
        let last = groups.len() - 1;
        groups[last] |= 0x80;
        groups
    }
    fn typed(typ: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        if payload.len() <= 13 {
            out.push((typ << 4) | payload.len() as u8);
        } else {
            out.push((typ << 4) | 14);
            out.extend(var_uint(payload.len() as u64));
        }
        out.extend(payload);
        out
    }
    fn ion_str(s: &str) -> Vec<u8> {
        typed(8, s.as_bytes())
    }
    fn ion_sym(id: u64) -> Vec<u8> {
        let bytes = id.to_be_bytes();
        let first = bytes.iter().position(|b| *b != 0).unwrap_or(7);
        typed(7, &bytes[first..])
    }
    fn ion_bool(v: bool) -> Vec<u8> {
        vec![if v { 0x11 } else { 0x10 }]
    }
    fn ion_int(v: i64) -> Vec<u8> {
        if v == 0 {
            return vec![0x20];
        }
        let bytes = v.unsigned_abs().to_be_bytes();
        let first = bytes.iter().position(|b| *b != 0).unwrap_or(7);
        typed(if v < 0 { 3 } else { 2 }, &bytes[first..])
    }
    fn ion_list(items: &[Vec<u8>]) -> Vec<u8> {
        typed(11, &items.concat())
    }
    fn ion_struct(fields: &[(u64, Vec<u8>)]) -> Vec<u8> {
        let mut payload = Vec::new();
        for (fid, value) in fields {
            payload.extend(var_uint(*fid));
            payload.extend(value);
        }
        typed(13, &payload)
    }
    fn ion_annotated(annotations: &[u64], payload: Vec<u8>) -> Vec<u8> {
        let annot: Vec<u8> = annotations.iter().flat_map(|a| var_uint(*a)).collect();
        let mut inner = var_uint(annot.len() as u64);
        inner.extend(annot);
        inner.extend(payload);
        typed(14, &inner)
    }
    fn make_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        use std::io::Write as _;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, bytes) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }
    fn entity(id: u64, typ: u64, payload: Vec<u8>) -> (u64, u64, Vec<u8>) {
        let mut data = b"ENTY".to_vec();
        data.extend(1u16.to_le_bytes());
        data.extend(21u32.to_le_bytes());
        data.extend(b"\xe0\x01\x00\xea");
        data.extend(ion_struct(&[(410, ion_int(0)), (411, ion_int(0))]));
        assert_eq!(data.len(), 21);
        data.extend(b"\xe0\x01\x00\xea");
        data.extend(payload);
        (id, typ, data)
    }

    /// Assemble a CONT container whose local symbols are
    /// `symbols` in order, starting at 852.
    fn container(symbols: &[&str], entities: Vec<(u64, u64, Vec<u8>)>, drm: bool) -> Vec<u8> {
        let doc_symbols = {
            let mut payload = ion_struct(&[
                (
                    6,
                    ion_list(&[ion_struct(&[
                        (4, ion_str("YJ_symbols")),
                        (5, ion_int(10)),
                        (8, ion_int(851)),
                    ])]),
                ),
                (
                    7,
                    ion_list(&symbols.iter().map(|name| ion_str(name)).collect::<Vec<_>>()),
                ),
            ]);
            // Annotation wrapper $3 (symbol table).
            let annot = var_uint(3);
            let mut inner = var_uint(annot.len() as u64);
            inner.extend(annot);
            inner.append(&mut payload);
            let mut out = b"\xe0\x01\x00\xea".to_vec();
            out.extend(typed(14, &inner));
            out
        };
        let index_len = entities.len() * 24;
        let info_offset = 18 + index_len + doc_symbols.len();
        let info = {
            let mut out = b"\xe0\x01\x00\xea".to_vec();
            out.extend(ion_struct(&[
                (409, ion_str("CR!TEST")),
                (F_BC_COMPR_TYPE, ion_int(0)),
                (F_BC_DRM_SCHEME, ion_int(if drm { 1 } else { 0 })),
                (412, ion_int(4096)),
                (F_BC_INDEX_TAB_OFFSET, ion_int(18)),
                (F_BC_INDEX_TAB_LENGTH, ion_int(index_len as i64)),
                (F_BC_DOC_SYMBOL_OFFSET, ion_int((18 + index_len) as i64)),
                (F_BC_DOC_SYMBOL_LENGTH, ion_int(doc_symbols.len() as i64)),
            ]));
            out
        };
        let header_len = info_offset + info.len();
        let mut out = b"CONT".to_vec();
        out.extend(2u16.to_le_bytes());
        out.extend((header_len as u32).to_le_bytes());
        out.extend((info_offset as u32).to_le_bytes());
        out.extend((info.len() as u32).to_le_bytes());
        let mut offset = 0usize;
        for (id, typ, data) in &entities {
            out.extend((*id as u32).to_le_bytes());
            out.extend((*typ as u32).to_le_bytes());
            out.extend((offset as u64).to_le_bytes());
            out.extend((data.len() as u64).to_le_bytes());
            offset += data.len();
        }
        out.extend(&doc_symbols);
        out.extend(&info);
        assert_eq!(out.len(), header_len);
        for (_, _, data) in &entities {
            out.extend(data);
        }
        out
    }

    fn fixture(drm: bool) -> Vec<u8> {
        fixture_with(drm, Vec::new())
    }

    fn fixture_with(drm: bool, extra: Vec<(u64, u64, Vec<u8>)>) -> Vec<u8> {
        // Local symbols from 852: c0, story_c0, content_1, s1.
        let mut entities = vec![
            entity(
                348,
                T_BOOK_METADATA,
                ion_struct(&[(
                    F_CATEGORISED_METADATA,
                    ion_list(&[ion_struct(&[
                        (F_CATEGORY, ion_str("kindle_title_metadata")),
                        (
                            F_METADATA,
                            ion_list(&[
                                ion_struct(&[
                                    (F_KEY, ion_str("title")),
                                    (F_VALUE, ion_str("確認本")),
                                ]),
                                ion_struct(&[
                                    (F_KEY, ion_str("author")),
                                    (F_VALUE, ion_str("著者")),
                                ]),
                                ion_struct(&[
                                    (F_KEY, ion_str("language")),
                                    (F_VALUE, ion_str("ja")),
                                ]),
                            ]),
                        ),
                    ])]),
                )]),
            ),
            entity(
                348,
                T_METADATA,
                ion_struct(&[(
                    F_READING_ORDERS,
                    ion_list(&[ion_struct(&[
                        (F_READING_ORDER_NAME, ion_sym(351)),
                        (F_SECTIONS, ion_list(&[ion_sym(852)])),
                    ])]),
                )]),
            ),
            entity(
                852,
                T_SECTION,
                ion_struct(&[
                    (F_SECTION_NAME, ion_sym(852)),
                    (
                        F_PAGE_TEMPLATES,
                        ion_list(&[ion_struct(&[
                            (F_ID, ion_int(900)),
                            (F_STORY_NAME, ion_sym(853)),
                            (F_TYPE, ion_sym(SYM_TEXT)),
                        ])]),
                    ),
                ]),
            ),
            entity(
                853,
                T_STORYLINE,
                ion_struct(&[
                    (F_STORY_NAME, ion_sym(853)),
                    (
                        F_CONTENT_LIST,
                        ion_list(&[
                            ion_struct(&[
                                (F_ID, ion_int(901)),
                                (F_STYLE, ion_sym(855)),
                                (F_TYPE, ion_sym(SYM_TEXT)),
                                (F_HEADING_LEVEL, ion_int(1)),
                                (
                                    F_CONTENT,
                                    ion_struct(&[(F_NAME, ion_sym(854)), (F_INDEX, ion_int(0))]),
                                ),
                            ]),
                            ion_struct(&[
                                (F_ID, ion_int(902)),
                                (F_TYPE, ion_sym(SYM_TEXT)),
                                (
                                    F_CONTENT,
                                    ion_struct(&[(F_NAME, ion_sym(854)), (F_INDEX, ion_int(1))]),
                                ),
                                (
                                    F_STYLE_EVENTS,
                                    ion_list(&[ion_struct(&[
                                        (F_OFFSET, ion_int(2)),
                                        (F_LENGTH, ion_int(2)),
                                        (F_STYLE, ion_sym(855)),
                                    ])]),
                                ),
                            ]),
                            ion_struct(&[
                                (F_ID, ion_int(903)),
                                (F_TYPE, ion_sym(SYM_TABLE)),
                                (
                                    F_CONTENT_LIST,
                                    ion_list(&[
                                        ion_struct(&[
                                            (F_TYPE, ion_sym(SYM_TABLE_ROW)),
                                            (
                                                F_CONTENT_LIST,
                                                ion_list(&[
                                                    ion_struct(&[
                                                        (F_TYPE, ion_sym(SYM_TEXT)),
                                                        (F_HEADER, ion_bool(true)),
                                                        (F_TABLE_COLUMN_SPAN, ion_int(2)),
                                                        (
                                                            F_CONTENT,
                                                            ion_struct(&[
                                                                (F_NAME, ion_sym(854)),
                                                                (F_INDEX, ion_int(2)),
                                                            ]),
                                                        ),
                                                    ]),
                                                    ion_struct(&[
                                                        (F_TYPE, ion_sym(SYM_TEXT)),
                                                        (
                                                            F_CONTENT,
                                                            ion_struct(&[
                                                                (F_NAME, ion_sym(854)),
                                                                (F_INDEX, ion_int(3)),
                                                            ]),
                                                        ),
                                                    ]),
                                                ]),
                                            ),
                                        ]),
                                        ion_struct(&[
                                            (F_TYPE, ion_sym(SYM_TABLE_ROW)),
                                            (
                                                F_CONTENT_LIST,
                                                ion_list(&[ion_struct(&[
                                                    (F_TYPE, ion_sym(SYM_TEXT)),
                                                    (F_TABLE_ROW_SPAN, ion_int(2)),
                                                    (
                                                        F_CONTENT,
                                                        ion_struct(&[
                                                            (F_NAME, ion_sym(854)),
                                                            (F_INDEX, ion_int(4)),
                                                        ]),
                                                    ),
                                                ])]),
                                            ),
                                        ]),
                                    ]),
                                ),
                            ]),
                            ion_struct(&[
                                (F_ID, ion_int(904)),
                                (F_TYPE, ion_sym(SYM_FOOTNOTE)),
                                (
                                    F_CONTENT,
                                    ion_struct(&[(F_NAME, ion_sym(854)), (F_INDEX, ion_int(5))]),
                                ),
                            ]),
                            ion_struct(&[
                                (F_ID, ion_int(905)),
                                (F_TYPE, ion_sym(SYM_INLINE)),
                                (
                                    F_CONTENT,
                                    ion_struct(&[(F_NAME, ion_sym(854)), (F_INDEX, ion_int(6))]),
                                ),
                            ]),
                        ]),
                    ),
                ]),
            ),
            entity(
                854,
                T_CONTENT,
                ion_struct(&[
                    (F_NAME, ion_sym(854)),
                    (
                        F_CONTENT_LIST,
                        ion_list(&[
                            ion_str("見出し"),
                            ion_str("本文です。"),
                            ion_str("見出しセル"),
                            ion_str("セル"),
                            ion_str("縦結合"),
                            ion_str("脚注です。"),
                            ion_str("行内"),
                        ]),
                    ),
                ]),
            ),
            entity(
                855,
                T_STYLE,
                ion_struct(&[
                    (F_STYLE_NAME, ion_sym(855)),
                    (F_FONT_WEIGHT, ion_sym(SYM_BOLD)),
                ]),
            ),
        ];
        entities.extend(extra);
        container(&["c0", "story_c0", "content_1", "s1"], entities, drm)
    }

    /// 書式の `font-family` の等幅が、CSS の `font-family: monospace` と同じに組まれること。
    /// コードの段落（等幅と `font-size`）と、行内の等幅と、等幅でない字体の名前を確かめる。
    #[test]
    fn a_monospace_font_family_is_set_as_css_monospace() {
        use crate::{DisplayItem, Engine, LayoutSettings};
        let test_font: &[u8] = include_bytes!("../tests/fonts/HayateTestSerif.ttf");
        // 同じ字体を、別の家族名で足し、総称の `monospace` が引く字体にする。
        let mut mono = test_font.to_vec();
        let (old, new) = ("HayateTestSerif", "HayateTestMonoXY");
        assert_eq!(old.len() + 1, new.len());
        let new = &new[..old.len()];
        for (from, to) in [
            (old.as_bytes().to_vec(), new.as_bytes().to_vec()),
            (
                old.encode_utf16()
                    .flat_map(u16::to_be_bytes)
                    .collect::<Vec<u8>>(),
                new.encode_utf16()
                    .flat_map(u16::to_be_bytes)
                    .collect::<Vec<u8>>(),
            ),
        ] {
            let mut at = 0;
            while let Some(found) = mono[at..].windows(from.len()).position(|w| w == from) {
                mono[at + found..at + found + from.len()].copy_from_slice(&to);
                at += found + from.len();
            }
        }
        let ion_float = |v: f64| typed(4, &v.to_be_bytes());
        let size = |em: f64| ion_struct(&[(F_VALUE, ion_float(em)), (F_UNIT, ion_sym(UNIT_EM))]);
        let paragraph = |id: i64, index: i64, style: Option<u64>, events: Vec<Vec<u8>>| {
            let mut fields = vec![
                (F_ID, ion_int(id)),
                (F_TYPE, ion_sym(SYM_TEXT)),
                (
                    F_CONTENT,
                    ion_struct(&[(F_NAME, ion_sym(854)), (F_INDEX, ion_int(index))]),
                ),
            ];
            if let Some(style) = style {
                fields.push((F_STYLE, ion_sym(style)));
            }
            if !events.is_empty() {
                fields.push((F_STYLE_EVENTS, ion_list(&events)));
            }
            ion_struct(&fields)
        };
        let style = |name: u64, family: Option<&str>, size_em: Option<f64>| {
            let mut fields = vec![(F_STYLE_NAME, ion_sym(name))];
            if let Some(family) = family {
                fields.push((F_FONT_FAMILY, ion_str(family)));
            }
            if let Some(em) = size_em {
                fields.push((F_FONT_SIZE, size(em)));
            }
            entity(name, T_STYLE, ion_struct(&fields))
        };
        let entities = vec![
            entity(
                348,
                T_METADATA,
                ion_struct(&[(
                    F_READING_ORDERS,
                    ion_list(&[ion_struct(&[(F_SECTIONS, ion_list(&[ion_sym(852)]))])]),
                )]),
            ),
            entity(
                852,
                T_SECTION,
                ion_struct(&[
                    (F_SECTION_NAME, ion_sym(852)),
                    (
                        F_PAGE_TEMPLATES,
                        ion_list(&[ion_struct(&[
                            (F_ID, ion_int(900)),
                            (F_STORY_NAME, ion_sym(853)),
                            (F_TYPE, ion_sym(SYM_TEXT)),
                        ])]),
                    ),
                ]),
            ),
            entity(
                853,
                T_STORYLINE,
                ion_struct(&[
                    (F_STORY_NAME, ion_sym(853)),
                    (
                        F_CONTENT_LIST,
                        ion_list(&[
                            // コードの段落: 等幅と、小さい字。
                            paragraph(901, 0, Some(855), vec![]),
                            // 行内の等幅。
                            paragraph(
                                902,
                                1,
                                None,
                                vec![ion_struct(&[
                                    (F_OFFSET, ion_int(6)),
                                    (F_LENGTH, ion_int(2)),
                                    (F_STYLE, ion_sym(856)),
                                ])],
                            ),
                            // 等幅でない名前は、読まない。
                            paragraph(903, 2, Some(857), vec![]),
                        ]),
                    ),
                ]),
            ),
            entity(
                854,
                T_CONTENT,
                ion_struct(&[
                    (F_NAME, ion_sym(854)),
                    (
                        F_CONTENT_LIST,
                        ion_list(&[
                            ion_str("XQZW"),
                            ion_str("plain mm plain"),
                            ion_str("GEORGIA"),
                        ]),
                    ),
                ]),
            ),
            style(855, Some("Courier New"), Some(0.8)),
            style(856, Some("monospace"), None),
            style(857, Some("Georgia"), None),
            // 局所の記号（名前が `monospace`）で書いた値。
            entity(
                858,
                T_STYLE,
                ion_struct(&[(F_STYLE_NAME, ion_sym(858)), (F_FONT_FAMILY, ion_sym(856))]),
            ),
        ];
        let kfx = container(
            &["c0", "story_c0", "content_1", "s1", "monospace"],
            entities,
            false,
        );
        let book = parse_kfx_book(&kfx).unwrap();
        assert!(book
            .css
            .contains(".kfx-s855{font-family:monospace;font-size:0.800em;}"));
        assert!(book.css.contains(".kfx-s856{font-family:monospace;}"));
        assert!(book.css.contains(".kfx-s858{font-family:monospace;}"));
        assert!(!book.css.contains("Georgia") && !book.css.contains(".kfx-s857"));

        // EPUB の CSS で同じに書いた本。
        let epub_like = BookParts {
            title: "t".to_string(),
            chapters: vec![ChapterPart {
                href: "c.xhtml".to_string(),
                xhtml: "<html><body><p class=\"k\">XQZW</p>\
                        <p>plain <span class=\"m\">mm</span> plain</p>\
                        <p>GEORGIA</p></body></html>"
                    .to_string()
                    .into(),
                linear: true,
                ..Default::default()
            }],
            css: ".k{font-family:monospace;font-size:0.8em}.m{font-family:monospace}".to_string(),
            ..Default::default()
        }
        .into_book();

        let glyphs = |book: Book| {
            let mut engine = Engine::builder()
                .system_fonts(false)
                .max_layout_threads(1)
                .build();
            engine.load_user_font_bytes(test_font).unwrap();
            engine.load_user_font_bytes(&mono).unwrap();
            {
                // 総称の `monospace` が引く先を、足した等幅の字体にする。
                let mut state = engine.fonts.lock();
                state.system.db_mut().set_monospace_family(new);
                state.refresh_environment_key();
            }
            let mut session = engine.session(book).unwrap();
            let settings = LayoutSettings {
                page_width: 600.0,
                page_height: 800.0,
                margin: Some(50.0),
                font_size: 40.0,
                ..LayoutSettings::default()
            };
            let layout = session.layout(&settings).unwrap();
            let state = engine.fonts.lock();
            let mut out = Vec::new();
            for page in &layout.pages {
                for item in &page.items {
                    if let DisplayItem::Glyph(glyph) = item {
                        let family = state
                            .system
                            .db()
                            .face(glyph.font_id.0)
                            .map(|face| face.families[0].0.clone())
                            .unwrap();
                        out.push((glyph.ch, family, glyph.font_size));
                    }
                }
            }
            out
        };
        let from_kfx = glyphs(book);
        let from_css = glyphs(epub_like);
        assert_eq!(from_kfx, from_css);
        // コードの段落は等幅の字体で、小さい。
        let code: Vec<_> = from_kfx
            .iter()
            .filter(|(ch, _, _)| "XQZW".contains(*ch))
            .collect();
        assert!(code
            .iter()
            .all(|(_, family, size)| family == new && *size < 40.0));
        // 行内の `mm` だけが等幅で、まわりはふつうの字体。
        let inline: Vec<_> = from_kfx.iter().filter(|(ch, _, _)| *ch == 'm').collect();
        assert_eq!(inline.len(), 2);
        assert!(inline.iter().all(|(_, family, _)| family == new));
        assert!(from_kfx
            .iter()
            .filter(|(ch, _, _)| "plain".contains(*ch) && *ch != 'm')
            .all(|(_, family, _)| family == old));
        // 等幅でない名前の段落は、字体を変えない。
        assert!(from_kfx
            .iter()
            .filter(|(ch, _, _)| "GEORI".contains(*ch))
            .all(|(_, family, _)| family == old));
    }

    /// ファイルから開く道（本文だけを読み、画像は使うときに範囲を読む）が、バイト列から
    /// 開く道と同じ本を作り、同じ失敗をすること。
    #[test]
    fn opening_from_a_file_matches_opening_from_bytes() {
        let dir = TempDir::new("kumihan-kfx-file");
        let open_file = |name: &str, bytes: &[u8]| {
            let path = dir.0.join(name);
            std::fs::write(&path, bytes).unwrap();
            open_kfx(&path, true).map(crate::book::BookParts::into_book)
        };
        for (name, bytes) in [
            ("text.kfx", fixture(false)),
            ("images.kfx", image_fixture()),
        ] {
            let from_file = open_file(name, &bytes).unwrap();
            let from_bytes = parse_kfx_book(&bytes).unwrap();
            assert_eq!(from_file.title, from_bytes.title);
            assert_eq!(from_file.css, from_bytes.css);
            assert_eq!(from_file.chapters.len(), from_bytes.chapters.len());
            for (a, b) in from_file.chapters.iter().zip(&from_bytes.chapters) {
                assert_eq!(a.xhtml, b.xhtml);
            }
            let mut a: Vec<_> = from_file.images.iter().collect();
            let mut b: Vec<_> = from_bytes.images.iter().collect();
            a.sort();
            b.sort();
            assert_eq!(a, b);
        }
        // DRM と、途中で切れたファイルは、同じように断る。
        assert!(matches!(
            open_file("drm.kfx", &fixture(true)),
            Err(e) if e.kind() == crate::ErrorKind::Unsupported
        ));
        let info = crate::open_info_reader(std::io::Cursor::new(fixture(true)), crate::Format::Kfx);
        assert_eq!(info.unwrap().protection(), crate::Protection::Drm);
        let whole = image_fixture();
        for cut in [10, 17, 100, whole.len() - 3] {
            assert_eq!(
                open_file("cut.kfx", &whole[..cut]).is_err(),
                parse_kfx_book(&whole[..cut]).is_err(),
                "cut at {cut}"
            );
        }
        // KFX-ZIP も同じ本になる。
        let zip = make_zip(&[("book.kfx", &image_fixture())]);
        assert_eq!(
            open_file("zip.kfx", &zip).unwrap().images.len(),
            parse_kfx_book(&zip).unwrap().images.len()
        );
    }

    /// テストが落ちても消える、一時のフォルダ。
    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// 索引の行が同じ範囲を重ねて指す細工は、中身を読む前に、ファイルでもバイト列でも
    /// 同じ `LimitExceeded` で断る。行の長さの合計は、コンテナの大きさに収まるはず。
    #[test]
    fn overlapping_entity_ranges_are_refused_by_both_entrances() {
        let rows = 600;
        let mut entities = vec![entity(852, T_CONTENT, vec![0x20; 1024])];
        entities.extend((1..rows).map(|i| entity(852 + i as u64, T_CONTENT, Vec::new())));
        let mut bytes = container(&[], entities, false);
        // 2 行目からを、1 行目の範囲（位置と長さ）に向ける。
        let first: Vec<u8> = bytes[18 + 8..18 + 24].to_vec();
        for row in 1..rows {
            let at = 18 + row * 24 + 8;
            bytes[at..at + 16].copy_from_slice(&first);
        }
        assert!(bytes.len() < rows * 1024 / 4);
        let refused = |result: Result<Book>| matches!(&result, Err(e) if e.kind() == crate::ErrorKind::LimitExceeded);
        assert!(refused(parse_kfx_book(&bytes)));
        let dir = TempDir::new("kumihan-kfx-overlap");
        let path = dir.0.join("overlap.kfx");
        std::fs::write(&path, &bytes).unwrap();
        assert!(refused(
            open_kfx(&path, true).map(crate::book::BookParts::into_book)
        ));
        // 重ならない本は、これまでどおり開く。
        assert!(parse_kfx_book(&fixture(false)).is_ok());
    }

    #[test]
    fn only_the_first_family_name_decides_monospace() {
        for yes in [
            "monospace",
            "Courier New",
            "\"Courier New\", serif",
            "'Consolas'",
            "  MONOSPACE , sans-serif",
            "Courier New, monospace",
        ] {
            assert!(is_monospace_family(yes), "{yes}");
        }
        for no in [
            "",
            "Georgia",
            "serif, monospace",
            "sans-serif, mono",
            "Georgia, monospace",
            ", Courier New",
        ] {
            // 空の名前は読み飛ばすので、最後の例だけは先頭が `Courier New` として真になる。
            assert_eq!(is_monospace_family(no), no == ", Courier New", "{no}");
        }
    }

    #[test]
    fn parses_drm_free_kfx() {
        let book = parse_kfx_book(&fixture(false)).unwrap();
        assert_eq!(book.title, "確認本");
        assert_eq!(book.metadata.creators, vec!["著者"]);
        assert_eq!(book.metadata.language.as_deref(), Some("ja"));
        // 本の言語（`ja`）が、漢字の代わりの字体を選ぶところまで届く。
        crate::layout::book_language_tests::assert_metadata_reaches_layout(
            &book,
            crate::font_order::HanForm::Ja,
        );
        assert_eq!(book.chapters.len(), 1);
        assert!(book.chapters[0].xhtml.contains("<h1"));
        assert!(book.chapters[0].xhtml.contains("見出し"));
        assert!(book.chapters[0].xhtml.contains("kfx-s855"));
        assert!(book.css.contains("font-weight:bold"));
        assert!(book.chapters[0]
            .xhtml
            .contains("<th colspan=\"2\">見出しセル</th>"));
        assert!(book.chapters[0].xhtml.contains("<td>セル</td>"));
        assert!(book.chapters[0]
            .xhtml
            .contains("<td rowspan=\"2\">縦結合</td>"));
        assert!(book.chapters[0].xhtml.contains("epub:type=\"footnote\""));
        assert!(book.chapters[0].xhtml.contains("脚注です。"));
        assert!(book.chapters[0].xhtml.contains("<span>行内</span>"));
    }

    #[test]
    fn rejects_drm_kfx() {
        assert!(matches!(
            parse_kfx_book(&fixture(true)),
            Err(e) if e.kind() == crate::ErrorKind::Unsupported
        ));
    }

    #[test]
    fn kfx_zip_single_and_voucher() {
        let single = make_zip(&[("book.kfx", &fixture(false))]);
        assert_eq!(parse_kfx_book(&single).unwrap().title, "確認本");
        let voucher = make_zip(&[
            ("book.kfx", &fixture(false)),
            ("amzn1.drm-voucher.v1.voucher", b"secret"),
        ]);
        assert!(matches!(
            parse_kfx_book(&voucher),
            Err(e) if e.kind() == crate::ErrorKind::Unsupported
        ));
        let no_container = make_zip(&[("readme.txt", b"hello")]);
        assert!(matches!(
            parse_kfx_book(&no_container),
            Err(e) if e.kind() == crate::ErrorKind::Unsupported
        ));
    }

    /// One book split over two CONT fragments whose local
    /// symbol tables disagree: 852 is the section `c0` in
    /// the first fragment but the style `s1` in the second,
    /// and `story_c0` is 853 in one and 854 in the other.
    /// Merging by raw ID would cross-wire section and style
    /// and lose the storyline; merging by name opens the
    /// book whole.
    fn fragmented_fixture() -> (Vec<u8>, Vec<u8>) {
        let head = container(
            &["c0", "story_c0"],
            vec![
                entity(
                    348,
                    T_BOOK_METADATA,
                    ion_struct(&[(
                        F_CATEGORISED_METADATA,
                        ion_list(&[ion_struct(&[
                            (F_CATEGORY, ion_str("kindle_title_metadata")),
                            (
                                F_METADATA,
                                ion_list(&[
                                    ion_struct(&[
                                        (F_KEY, ion_str("title")),
                                        (F_VALUE, ion_str("断片本")),
                                    ]),
                                    ion_struct(&[
                                        (F_KEY, ion_str("author")),
                                        (F_VALUE, ion_str("著者")),
                                    ]),
                                ]),
                            ),
                        ])]),
                    )]),
                ),
                entity(
                    348,
                    T_METADATA,
                    ion_struct(&[(
                        F_READING_ORDERS,
                        ion_list(&[ion_struct(&[(F_SECTIONS, ion_list(&[ion_sym(852)]))])]),
                    )]),
                ),
                entity(
                    852,
                    T_SECTION,
                    ion_struct(&[
                        (F_SECTION_NAME, ion_sym(852)),
                        (
                            F_PAGE_TEMPLATES,
                            ion_list(&[ion_struct(&[
                                (F_ID, ion_int(900)),
                                (F_STORY_NAME, ion_sym(853)),
                                (F_TYPE, ion_sym(SYM_TEXT)),
                            ])]),
                        ),
                    ]),
                ),
            ],
            false,
        );
        let body = container(
            &["s1", "content_1", "story_c0"],
            vec![
                entity(
                    854,
                    T_STORYLINE,
                    ion_struct(&[
                        (F_STORY_NAME, ion_sym(854)),
                        (
                            F_CONTENT_LIST,
                            ion_list(&[
                                ion_struct(&[
                                    (F_ID, ion_int(901)),
                                    (F_STYLE, ion_sym(852)),
                                    (F_TYPE, ion_sym(SYM_TEXT)),
                                    (F_HEADING_LEVEL, ion_int(1)),
                                    (
                                        F_CONTENT,
                                        ion_struct(&[
                                            (F_NAME, ion_sym(853)),
                                            (F_INDEX, ion_int(0)),
                                        ]),
                                    ),
                                ]),
                                ion_struct(&[
                                    (F_ID, ion_int(902)),
                                    (F_TYPE, ion_sym(SYM_TEXT)),
                                    (
                                        F_CONTENT,
                                        ion_struct(&[
                                            (F_NAME, ion_sym(853)),
                                            (F_INDEX, ion_int(1)),
                                        ]),
                                    ),
                                    (
                                        F_STYLE_EVENTS,
                                        ion_list(&[ion_struct(&[
                                            (F_OFFSET, ion_int(0)),
                                            (F_LENGTH, ion_int(2)),
                                            (F_STYLE, ion_sym(852)),
                                        ])]),
                                    ),
                                ]),
                            ]),
                        ),
                    ]),
                ),
                entity(
                    853,
                    T_CONTENT,
                    ion_struct(&[
                        (F_NAME, ion_sym(853)),
                        (
                            F_CONTENT_LIST,
                            ion_list(&[ion_str("断片の見出し"), ion_str("断片の本文です。")]),
                        ),
                    ]),
                ),
                entity(
                    852,
                    T_STYLE,
                    ion_struct(&[
                        (F_STYLE_NAME, ion_sym(852)),
                        (F_FONT_WEIGHT, ion_sym(SYM_BOLD)),
                    ]),
                ),
            ],
            false,
        );
        (head, body)
    }

    #[test]
    fn kfx_zip_fragmented_merges_by_symbol_name() {
        let (head, body) = fragmented_fixture();
        let zip = make_zip(&[("book.kfx", &head), ("body.kfx", &body)]);
        let book = parse_kfx_book(&zip).unwrap();
        assert_eq!(book.title, "断片本");
        assert_eq!(book.metadata.creators, vec!["著者"]);
        assert_eq!(book.chapters.len(), 1);
        assert_eq!(book.chapters[0].href, "kfx/c0.xhtml");
        let xhtml = &book.chapters[0].xhtml;
        assert!(xhtml.contains("断片の見出し"), "{xhtml}");
        assert!(xhtml.contains("の本文です。"), "{xhtml}");
        // Unified IDs: c0=852, story_c0=853 from the first
        // fragment, then s1=854 and content_1=855 from the
        // second. The style class must be the unified s1,
        // not the second fragment's local 852 (which is c0
        // in the unified table).
        assert!(xhtml.contains("kfx-s854"), "{xhtml}");
        assert!(!xhtml.contains("kfx-s852"), "{xhtml}");
        assert!(
            book.css.contains(".kfx-s854{font-weight:bold;}"),
            "{}",
            book.css
        );

        // Fragment order in the zip does not matter for
        // opening the book.
        let reversed = make_zip(&[("body.kfx", &body), ("book.kfx", &head)]);
        let book = parse_kfx_book(&reversed).unwrap();
        assert_eq!(book.title, "断片本");
        assert_eq!(book.chapters.len(), 1);
        assert!(book.chapters[0].xhtml.contains("の本文です。"));

        // The same fragment twice merges by name instead of
        // duplicating chapters.
        let duplicated = make_zip(&[
            ("book.kfx", &fixture(false)),
            ("metadata.kfx", &fixture(false)),
        ]);
        let book = parse_kfx_book(&duplicated).unwrap();
        assert_eq!(book.title, "確認本");
        assert_eq!(book.chapters.len(), 1);

        // DRM markers anywhere reject the whole fragmented
        // book: a voucher entry, a ProtectedData entry, and
        // a DRM-flagged fragment.
        let voucher = make_zip(&[
            ("book.kfx", &head),
            ("body.kfx", &body),
            ("amzn1.drm-voucher.v1.voucher", b"secret"),
        ]);
        assert!(matches!(
            parse_kfx_book(&voucher),
            Err(e) if e.kind() == crate::ErrorKind::Unsupported
        ));
        let protected = make_zip(&[
            ("book.kfx", &head),
            ("body.kfx", &body),
            ("protected.bin", b"xxProtectedDataxx"),
        ]);
        assert!(matches!(
            parse_kfx_book(&protected),
            Err(e) if e.kind() == crate::ErrorKind::Unsupported
        ));
        let drm_fragment = make_zip(&[("book.kfx", &head), ("body.kfx", &fixture(true))]);
        assert!(matches!(
            parse_kfx_book(&drm_fragment),
            Err(e) if e.kind() == crate::ErrorKind::Unsupported
        ));

        // A broken fragment is an error, not a silently
        // shortened book.
        let mut broken = body.clone();
        broken.truncate(broken.len() / 2);
        let broken_zip = make_zip(&[("book.kfx", &head), ("body.kfx", &broken)]);
        assert!(parse_kfx_book(&broken_zip).is_err());
    }

    fn owned(bytes: Vec<u8>) -> Payload<'static> {
        Payload::Bytes(Cow::Owned(bytes))
    }

    fn synthetic_container(
        symbols: &[(u64, &str)],
        entities: Vec<Entity<'static>>,
    ) -> Container<'static> {
        Container {
            entities,
            symbols: symbols
                .iter()
                .map(|(id, name)| (*id, name.to_string()))
                .collect(),
            shared_max: 851,
        }
    }

    #[test]
    fn merge_remaps_every_symbol_position() {
        // The two fragments assign 852/853 to opposite
        // names, and both use the unnamed local ID 999.
        let first = synthetic_container(
            &[(852, "a"), (853, "b")],
            vec![
                Entity {
                    id: 852,
                    typ: T_CONTENT,
                    data: owned(ion_annotated(
                        &[852, 999],
                        ion_struct(&[
                            (
                                853,
                                ion_list(&[ion_sym(852), ion_sym(999), ion_sym(T_CONTENT)]),
                            ),
                            (999, ion_str("x")),
                        ]),
                    )),
                },
                Entity {
                    id: 0,
                    typ: T_CONTENT,
                    // Does not parse as Ion: kept as-is for
                    // build_book to skip, as in one container.
                    data: owned(vec![0x8e]),
                },
            ],
        );
        let raw = b"raw media bytes".to_vec();
        let second = synthetic_container(
            &[(852, "b"), (853, "a")],
            vec![
                Entity {
                    id: 853,
                    typ: T_CONTENT,
                    data: owned(ion_struct(&[(852, ion_sym(999)), (853, ion_sym(852))])),
                },
                Entity {
                    id: 0,
                    typ: T_BC_RAW_MEDIA,
                    data: owned(raw.clone()),
                },
            ],
        );
        let (entities, symbols) = merge_containers(vec![first, second]).unwrap();
        // a=852 and b=853 unified; unnamed 999 gets 854 in
        // the first fragment and a distinct 855 in the
        // second; shared IDs pass through.
        assert_eq!(symbols.get(&852).map(String::as_str), Some("a"));
        assert_eq!(symbols.get(&853).map(String::as_str), Some("b"));
        assert_eq!(entities[0].id, 852);
        assert_eq!(
            parse_ion(entities[0].data.bytes()).unwrap(),
            Ion::Annotated(
                vec![852, 854],
                Box::new(Ion::Struct(vec![
                    (
                        853,
                        Ion::List(vec![
                            Ion::Symbol(852),
                            Ion::Symbol(854),
                            Ion::Symbol(T_CONTENT),
                        ]),
                    ),
                    (854, Ion::Str("x".to_string())),
                ])),
            )
        );
        assert_eq!(entities[1].data.bytes(), [0x8e]);
        assert_eq!(entities[2].id, 852);
        assert_eq!(
            parse_ion(entities[2].data.bytes()).unwrap(),
            Ion::Struct(vec![(853, Ion::Symbol(855)), (852, Ion::Symbol(853))])
        );
        // Raw media payloads are not Ion and stay untouched.
        assert_eq!(entities[3].typ, T_BC_RAW_MEDIA);
        assert_eq!(entities[3].data.bytes(), raw);
    }

    #[test]
    fn merge_caps_total_entities() {
        let fragment = |count: usize| {
            synthetic_container(
                &[],
                (0..count)
                    .map(|_| Entity {
                        id: 0,
                        typ: T_BC_RAW_MEDIA,
                        data: owned(Vec::new()),
                    })
                    .collect(),
            )
        };
        let half = MAX_ENTITIES / 2 + 1;
        assert!(matches!(
            merge_containers(vec![fragment(half), fragment(half)]),
            Err(e) if e.kind() == crate::ErrorKind::LimitExceeded
        ));
    }

    #[test]
    fn ion_write_round_trips() {
        let value = Ion::Annotated(
            vec![3, 852],
            Box::new(Ion::Struct(vec![
                (4, Ion::Null),
                (5, Ion::Bool(true)),
                (6, Ion::Int(0)),
                (7, Ion::Int(-123_456)),
                (8, Ion::Float(1.5)),
                (9, Ion::Float(std::f64::consts::PI)),
                (10, Ion::Symbol(0)),
                (11, Ion::Symbol(123_456)),
                (12, Ion::Str("a longer string value".to_string())),
                (13, Ion::Str(String::new())),
                (14, Ion::Blob(vec![0, 1, 2, 255])),
                (
                    15,
                    Ion::List(vec![
                        Ion::Int(1),
                        Ion::List(Vec::new()),
                        Ion::Struct(Vec::new()),
                    ]),
                ),
            ])),
        );
        let mut bytes = Vec::new();
        write_ion(&mut bytes, &value);
        assert_eq!(parse_ion(&bytes).unwrap(), value);
    }

    /// A raw media entity (`bcRawMedia`): the ENTY envelope
    /// followed by the payload bytes, with no Ion in it.
    fn raw_entity(id: u64, payload: &[u8]) -> (u64, u64, Vec<u8>) {
        let (id, typ, mut data) = entity(id, T_BC_RAW_MEDIA, Vec::new());
        data.truncate(21);
        data.extend(payload);
        (id, typ, data)
    }

    /// Two sections of one line each in the reading order, the second
    /// without a storyline, with `extra` entities.
    fn book_that_drops(extra: Vec<(u64, u64, Vec<u8>)>) -> Vec<u8> {
        let mut entities = vec![
            entity(
                348,
                T_METADATA,
                ion_struct(&[(
                    F_READING_ORDERS,
                    ion_list(&[ion_struct(&[(
                        F_SECTIONS,
                        ion_list(&[ion_sym(852), ion_sym(856)]),
                    )])]),
                )]),
            ),
            entity(
                852,
                T_SECTION,
                ion_struct(&[
                    (F_SECTION_NAME, ion_sym(852)),
                    (
                        F_PAGE_TEMPLATES,
                        ion_list(&[ion_struct(&[(F_STORY_NAME, ion_sym(853))])]),
                    ),
                ]),
            ),
            entity(
                853,
                T_STORYLINE,
                ion_struct(&[
                    (F_STORY_NAME, ion_sym(853)),
                    (
                        F_CONTENT_LIST,
                        ion_list(&[ion_struct(&[
                            (F_TYPE, ion_sym(SYM_TEXT)),
                            (
                                F_CONTENT,
                                ion_struct(&[(F_NAME, ion_sym(854)), (F_INDEX, ion_int(0))]),
                            ),
                        ])]),
                    ),
                ]),
            ),
            entity(
                854,
                T_CONTENT,
                ion_struct(&[
                    (F_NAME, ion_sym(854)),
                    (F_CONTENT_LIST, ion_list(&[ion_str("本文")])),
                ]),
            ),
        ];
        entities.extend(extra);
        container(
            &["c0", "story_c0", "content_1", "s1", "c1"],
            entities,
            false,
        )
    }

    fn warned(book: &Book) -> Vec<(BookWarningKind, Option<&str>)> {
        book.warnings()
            .iter()
            .map(|warning| (warning.kind, warning.href.as_deref()))
            .collect()
    }

    #[test]
    fn the_contents_of_a_kfx_book_are_read_without_opening_it() {
        // 開くと、章が欠けるという警告が付く本。一部読みは警告を付けない。
        let bytes = book_that_drops(Vec::new());
        let info = crate::OpenOptions::default()
            .with_navigation(true)
            .open_info_reader(std::io::Cursor::new(bytes), crate::Format::Kfx)
            .unwrap();
        assert!(info.warnings().is_empty());
        assert_eq!(info.navigation().unwrap().chapters().len(), 1);
        assert_eq!(info.chapter_count(), Some(1));
    }

    #[test]
    fn what_a_kfx_book_does_not_hold_is_told() {
        let (id, _, mut unreadable) = entity(857, T_STYLE, Vec::new());
        unreadable.truncate(21);
        unreadable.extend([0xde, 0x99]);
        let book = parse_kfx_book(&book_that_drops(vec![
            (id, T_STYLE, unreadable),
            resource_entity(858, "no-such-media", "image/png"),
            entity(
                348,
                T_BOOK_NAVIGATION,
                ion_list(&[ion_struct(&[(F_NAV_CONTAINERS, ion_list(&[ion_sym(859)]))])]),
            ),
        ]))
        .unwrap();
        assert_eq!(
            warned(&book),
            [
                (BookWarningKind::ResourceUnreadable, None),
                (BookWarningKind::ResourceMissing, Some("no-such-media")),
                (BookWarningKind::ChapterMissing, Some("c1")),
                (BookWarningKind::TocUnreadable, None),
            ]
        );
    }

    #[test]
    fn the_bytes_of_an_embedded_font_are_not_warned_about() {
        let (id, _, mut font) = entity(857, T_BC_RAW_FONT, Vec::new());
        font.truncate(21);
        font.extend(*b"OTTO\0\x01\0\0");
        let book = parse_kfx_book(&book_that_drops(vec![(id, T_BC_RAW_FONT, font)])).unwrap();
        assert_eq!(
            warned(&book),
            [(BookWarningKind::ChapterMissing, Some("c1"))]
        );
    }

    #[test]
    fn a_decimal_of_no_bytes_is_zero() {
        assert_eq!(parse_ion(&[0x50]).unwrap(), Ion::Float(0.0));
    }

    /// A real, decodable PNG of the given size, so a size
    /// identifies it and the layout can draw it.
    fn png_bytes(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        image::RgbImage::from_pixel(width, height, image::Rgb([200, 30, 30]))
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        bytes
    }

    /// An external-resource entity: the name symbol the
    /// storyline refers to, the `location` string that names
    /// the raw media's symbol, and a MIME type.
    fn resource_entity(name: u64, location: &str, mime: &str) -> (u64, u64, Vec<u8>) {
        entity(
            name,
            T_EXTERNAL_RESOURCE,
            ion_struct(&[
                (F_RESOURCE_NAME, ion_sym(name)),
                (F_LOCATION, ion_str(location)),
                (F_MIME, ion_str(mime)),
            ]),
        )
    }

    fn image_item(id: i64, resource: u64) -> Vec<u8> {
        ion_struct(&[
            (F_ID, ion_int(id)),
            (F_TYPE, ion_sym(SYM_IMAGE)),
            (F_RESOURCE_NAME, ion_sym(resource)),
        ])
    }

    /// Entities of a one-section book whose storyline shows
    /// the resources `img_a` (852+3) and `img_b` (852+4).
    fn image_book_entities() -> Vec<(u64, u64, Vec<u8>)> {
        vec![
            entity(
                348,
                T_METADATA,
                ion_struct(&[(
                    F_READING_ORDERS,
                    ion_list(&[ion_struct(&[(F_SECTIONS, ion_list(&[ion_sym(852)]))])]),
                )]),
            ),
            entity(
                852,
                T_SECTION,
                ion_struct(&[
                    (F_SECTION_NAME, ion_sym(852)),
                    (
                        F_PAGE_TEMPLATES,
                        ion_list(&[ion_struct(&[
                            (F_ID, ion_int(900)),
                            (F_STORY_NAME, ion_sym(853)),
                            (F_TYPE, ion_sym(SYM_TEXT)),
                        ])]),
                    ),
                ]),
            ),
            entity(
                853,
                T_STORYLINE,
                ion_struct(&[
                    (F_STORY_NAME, ion_sym(853)),
                    (
                        F_CONTENT_LIST,
                        ion_list(&[image_item(901, 855), image_item(902, 856)]),
                    ),
                ]),
            ),
        ]
    }

    /// Resources whose names sort in the opposite order to
    /// their raw media in the file: pairing by position would
    /// swap the two images.
    fn image_fixture() -> Vec<u8> {
        let mut entities = image_book_entities();
        entities.extend([
            resource_entity(855, "resource/rsrc1", "image/jpg"),
            resource_entity(856, "resource/rsrc2", "image/png"),
            // A resource with no raw media entity is not used.
            resource_entity(857, "resource/rsrc9", "image/png"),
            // Raw media listed in the opposite order.
            raw_entity(859, &png_bytes(3, 4)),
            raw_entity(858, &png_bytes(1, 2)),
            // Raw media with no resource name is not used.
            raw_entity(860, &png_bytes(5, 6)),
        ]);
        container(
            &[
                "c0",
                "story_c0",
                "content_1",
                "img_a",
                "img_b",
                "img_c",
                "resource/rsrc1",
                "resource/rsrc2",
                "resource/rsrc8",
            ],
            entities,
            false,
        )
    }

    fn image_size(book: &Book, href: &str) -> Option<(u32, u32)> {
        book.image(href).and_then(|bytes| image_dimensions(&bytes))
    }

    /// The mark of fixed layout in an entity of another type is found too.
    #[test]
    fn a_fixed_layout_mark_outside_the_metadata_is_not_missed() {
        let feature = entity(585, 585, ion_struct(&[(F_KEY, ion_str("yj_fixed_layout"))]));
        let bytes = fixture_with(false, vec![feature]);
        assert!(parse_kfx_book(&bytes).unwrap().fixed_layout);
        let info =
            crate::open_info_reader(std::io::Cursor::new(&bytes), crate::Format::Kfx).unwrap();
        assert_eq!(info.chapter_count(), None, "read in part");
        assert_eq!(info.is_fixed_layout(), Some(true));
    }

    /// A resource that is a PDF makes the book fixed layout, also in part.
    #[test]
    fn a_pdf_among_the_resources_is_fixed_layout() {
        let bytes = fixture_with(
            false,
            vec![
                // The media is found by the symbol its location names.
                resource_entity(860, "content_1", "application/pdf"),
                raw_entity(854, b"%PDF-1.4"),
            ],
        );
        assert!(parse_kfx_book(&bytes).unwrap().fixed_layout);
        let info =
            crate::open_info_reader(std::io::Cursor::new(&bytes), crate::Format::Kfx).unwrap();
        assert_eq!(info.is_fixed_layout(), Some(true));
    }

    #[test]
    fn a_large_kfx_is_not_read_whole() {
        // The text and the pictures of the book are not read: the file may be
        // far larger than what is taken from it.
        let bytes = cover_fixture(Some("img_b"));
        let mut read = 0;
        let counting = crate::info::tests::Counting::new(&bytes, 287 * 1024 * 1024, &mut read);
        let info = crate::open_info_reader(counting, crate::Format::Kfx).unwrap();
        assert_eq!(info.chapter_count(), None, "read in full");
        assert!(info.cover().unwrap().bytes().is_some());
        // The head that is searched for DRM markers is 64 KiB.
        assert!(read < 64 * 1024 + 2 * bytes.len() as u64, "{read}");
    }

    #[test]
    fn an_encrypted_kfx_still_names_itself() {
        let info = crate::open_info_reader(std::io::Cursor::new(fixture(true)), crate::Format::Kfx)
            .unwrap();
        assert_eq!(info.protection(), crate::Protection::Drm);
        assert_eq!(info.title(), "確認本");
        assert_eq!(info.metadata().creators, ["著者"]);
        assert_eq!(info.chapter_count(), None);
        // What marks fixed layout may be among the encrypted parts.
        assert_eq!(info.is_fixed_layout(), None);
    }

    #[test]
    fn images_pair_by_location_symbol_not_by_position() {
        let book = parse_kfx_book(&image_fixture()).unwrap();
        // `resource/rsrc1` is the symbol 852+6 and `rsrc2` is
        // 852+7; the raw media entities carry those IDs even
        // though rsrc2's comes first in the file.
        assert_eq!(image_size(&book, "kfx/resource/rsrc1.jpg"), Some((1, 2)));
        assert_eq!(image_size(&book, "kfx/resource/rsrc2.png"), Some((3, 4)));
        // No payload for rsrc9, and rsrc8's payload has no name.
        assert_eq!(
            book.image_hrefs().collect::<Vec<_>>(),
            vec!["kfx/resource/rsrc1.jpg", "kfx/resource/rsrc2.png"]
        );
    }

    /// The same two images in two fragments whose local symbol
    /// tables disagree: the merge renumbers the symbols, so
    /// the raw media IDs have to be compared after that.
    #[test]
    fn images_pair_after_fragments_are_merged() {
        let mut head_entities = image_book_entities();
        head_entities.extend([
            resource_entity(855, "resource/rsrc1", "image/jpg"),
            resource_entity(856, "resource/rsrc2", "image/png"),
        ]);
        // Here 852 is the section and 856, 857 are image names.
        let head = container(
            &["c0", "story_c0", "content_1", "img_a", "img_b"],
            head_entities,
            false,
        );
        // Here 852 and 853 are the raw media's own symbols, in
        // the opposite order to the names in the first.
        let media = container(
            &["resource/rsrc2", "resource/rsrc1"],
            vec![
                raw_entity(852, &png_bytes(3, 4)),
                raw_entity(853, &png_bytes(1, 2)),
            ],
            false,
        );
        for fragments in [[&head, &media], [&media, &head]] {
            let zip = make_zip(&[("a.kfx", fragments[0]), ("b.kfx", fragments[1])]);
            let book = parse_kfx_book(&zip).unwrap();
            assert_eq!(image_size(&book, "kfx/resource/rsrc1.jpg"), Some((1, 2)));
            assert_eq!(image_size(&book, "kfx/resource/rsrc2.png"), Some((3, 4)));
            assert_eq!(book.image_hrefs().count(), 2);
        }
    }

    #[test]
    fn chapter_images_resolve_against_the_chapter() {
        let book = parse_kfx_book(&image_fixture()).unwrap();
        let chapter = &book.chapters[0];
        assert_eq!(chapter.href, "kfx/c0.xhtml");
        for (src, key) in [
            ("resource/rsrc1.jpg", "kfx/resource/rsrc1.jpg"),
            ("resource/rsrc2.png", "kfx/resource/rsrc2.png"),
        ] {
            assert!(chapter.xhtml.contains(&format!("src=\"{src}\"")), "{src}");
            // What the layout does with the `src`.
            let resolved = crate::book::resolve_href(&chapter.href, src);
            assert_eq!(resolved, key);
            assert!(book.image(&resolved).is_some());
        }
    }

    #[test]
    fn reflowable_chapter_images_are_drawn() {
        let book = parse_kfx_book(&image_fixture()).unwrap();
        let engine = crate::Engine::new();
        let pages = engine
            .session(book)
            .unwrap()
            .layout(&crate::LayoutSettings::default())
            .unwrap()
            .pages;
        let drawn = pages
            .iter()
            .flat_map(|page| &page.items)
            .filter(|item| matches!(item, crate::DisplayItem::Image(_)))
            .count();
        assert_eq!(drawn, 2);
    }

    /// An image item shown in the middle of a line.
    fn inline_image_item(resource: u64) -> Vec<u8> {
        ion_struct(&[
            (F_TYPE, ion_sym(SYM_IMAGE)),
            (F_RESOURCE_NAME, ion_sym(resource)),
            (601, ion_sym(SYM_INLINE)),
        ])
    }

    fn event(offset: i64, length: i64, style: u64) -> Vec<u8> {
        ion_struct(&[
            (F_OFFSET, ion_int(offset)),
            (F_LENGTH, ion_int(length)),
            (F_STYLE, ion_sym(style)),
        ])
    }

    /// A book whose text items carry their text in the child
    /// list or in `content` itself, next to inline images.
    fn mixed_text_fixture() -> Vec<u8> {
        let mixed = |id: i64, parts: Vec<Vec<u8>>, events: Vec<Vec<u8>>| {
            let mut fields = vec![
                (F_ID, ion_int(id)),
                (F_TYPE, ion_sym(SYM_TEXT)),
                (F_CONTENT_LIST, ion_list(&parts)),
            ];
            if !events.is_empty() {
                fields.push((F_STYLE_EVENTS, ion_list(&events)));
            }
            ion_struct(&fields)
        };
        let items = vec![
            // 前 [image] 後です。 with 後で styled: the image
            // takes position 1, so the style starts at 2.
            mixed(
                901,
                vec![ion_str("前"), inline_image_item(855), ion_str("後です。")],
                vec![event(2, 2, 857)],
            ),
            // The same line with a style over the image too.
            mixed(
                902,
                vec![ion_str("前"), inline_image_item(855), ion_str("後です。")],
                vec![event(0, 3, 857)],
            ),
            // A nested inline text item with its own text.
            mixed(
                903,
                vec![
                    ion_str("見出し"),
                    ion_struct(&[
                        (F_TYPE, ion_sym(SYM_TEXT)),
                        (601, ion_sym(SYM_INLINE)),
                        (
                            F_CONTENT,
                            ion_struct(&[(F_NAME, ion_sym(854)), (F_INDEX, ion_int(0))]),
                        ),
                    ]),
                ],
                Vec::new(),
            ),
            // `content` is the string itself.
            ion_struct(&[
                (F_ID, ion_int(904)),
                (F_TYPE, ion_sym(SYM_TEXT)),
                (F_CONTENT, ion_str("直接の文字列")),
            ]),
        ];
        let mut entities = image_book_entities();
        entities[2] = entity(
            853,
            T_STORYLINE,
            ion_struct(&[
                (F_STORY_NAME, ion_sym(853)),
                (F_CONTENT_LIST, ion_list(&items)),
            ]),
        );
        entities.extend([
            entity(
                854,
                T_CONTENT,
                ion_struct(&[
                    (F_NAME, ion_sym(854)),
                    (F_CONTENT_LIST, ion_list(&[ion_str("12")])),
                ]),
            ),
            resource_entity(855, "resource/rsrc1", "image/png"),
            raw_entity(858, &png_bytes(1, 2)),
        ]);
        container(
            &[
                "c0",
                "story_c0",
                "content_1",
                "img_a",
                "img_b",
                "img_c",
                "resource/rsrc1",
            ],
            entities,
            false,
        )
    }

    #[test]
    fn child_list_text_and_inline_children_keep_their_positions() {
        let book = parse_kfx_book(&mixed_text_fixture()).unwrap();
        let xhtml = &book.chapters[0].xhtml;
        let img = "<img src=\"resource/rsrc1.png\" alt=\"\"/>";
        // Style events count the image as one position.
        assert!(
            xhtml.contains(&format!(
                "<p>前{img}<span class=\"kfx-s857\">後で</span>す。</p>"
            )),
            "{xhtml}"
        );
        assert!(
            xhtml.contains(&format!(
                "<p><span class=\"kfx-s857\">前{img}後</span>です。</p>"
            )),
            "{xhtml}"
        );
        // The nested inline text is shown once, in line.
        assert!(xhtml.contains("<p>見出し<span>12</span></p>"), "{xhtml}");
        assert_eq!(xhtml.matches("12").count(), 1);
        // `content` given as the string itself.
        assert!(xhtml.contains("<p>直接の文字列</p>"), "{xhtml}");
        // Images in the middle of a line are listed for the
        // pages like any other.
        assert_eq!(xhtml.matches("<img").count(), 2);
        let text = crate::book::chapter_plain_text(&book.chapters[0]);
        assert!(text.contains("前後です。"), "{text}");
        assert!(text.contains("見出し12"), "{text}");
        assert!(text.contains("直接の文字列"), "{text}");
    }

    fn ruby_event(offset: i64, length: i64, index: Option<i64>) -> Vec<u8> {
        let mut fields = vec![
            (F_OFFSET, ion_int(offset)),
            (F_LENGTH, ion_int(length)),
            (F_RUBY_GROUP, ion_sym(855)),
        ];
        if let Some(index) = index {
            fields.push((F_RUBY_INDEX, ion_int(index)));
        }
        ion_struct(&fields)
    }

    fn link_event(offset: i64, length: i64) -> Vec<u8> {
        ion_struct(&[
            (F_OFFSET, ion_int(offset)),
            (F_LENGTH, ion_int(length)),
            (F_LINK_TO, ion_sym(856)),
        ])
    }

    fn ruby_fixture() -> Vec<u8> {
        let paragraph = |id: i64, text: &str, events: Vec<Vec<u8>>| {
            ion_struct(&[
                (F_ID, ion_int(id)),
                (F_TYPE, ion_sym(SYM_TEXT)),
                (F_CONTENT, ion_str(text)),
                (F_STYLE_EVENTS, ion_list(&events)),
            ])
        };
        let part = |offset: i64, length: i64, index: i64| {
            ion_struct(&[
                (F_OFFSET, ion_int(offset)),
                (F_LENGTH, ion_int(length)),
                (F_RUBY_INDEX, ion_int(index)),
            ])
        };
        // A ruby event with a reading for each part: the part
        // offsets count from the start of the event's range.
        let parted = ion_struct(&[
            (F_OFFSET, ion_int(0)),
            (F_LENGTH, ion_int(3)),
            (F_RUBY_GROUP, ion_sym(855)),
            (F_RUBY_PARTS, ion_list(&[part(0, 1, 2), part(1, 2, 3)])),
        ]);
        let styled = ion_struct(&[
            (F_OFFSET, ion_int(0)),
            (F_LENGTH, ion_int(2)),
            (F_STYLE, ion_sym(857)),
            (F_RUBY_GROUP, ion_sym(855)),
            (F_RUBY_INDEX, ion_int(1)),
        ]);
        let items = vec![
            // One reading over the whole range.
            paragraph(901, "漢字を読む", vec![ruby_event(0, 2, Some(1))]),
            // One reading for each part of the range.
            paragraph(902, "東京都へ", vec![parted]),
            // A style and a reading on one range.
            paragraph(903, "漢字を読む", vec![styled]),
            // A reading inside a link.
            paragraph(
                904,
                "漢字を読む",
                vec![link_event(0, 4), ruby_event(0, 2, Some(1))],
            ),
            // A link that ends inside a reading, and a link that
            // starts inside one.
            paragraph(
                905,
                "あいうえおか",
                vec![link_event(0, 3), ruby_event(1, 4, Some(1))],
            ),
            paragraph(
                906,
                "あいうえおか",
                vec![ruby_event(0, 3, Some(1)), link_event(2, 3)],
            ),
            // A reading with markup characters.
            paragraph(907, "文字", vec![ruby_event(0, 2, Some(4))]),
            // A reading that is not in the book, a range past the
            // end, and a range of no length.
            paragraph(
                908,
                "読み",
                vec![
                    ruby_event(0, 1, Some(99)),
                    ruby_event(5, 2, Some(1)),
                    ruby_event(0, 0, Some(1)),
                ],
            ),
        ];
        let mut entities = image_book_entities();
        entities[2] = entity(
            853,
            T_STORYLINE,
            ion_struct(&[
                (F_STORY_NAME, ion_sym(853)),
                (F_CONTENT_LIST, ion_list(&items)),
            ]),
        );
        let reading = |index: i64, text: &str| {
            ion_struct(&[
                (F_ID, ion_int(900 + index)),
                (F_TYPE, ion_sym(SYM_TEXT)),
                (F_RUBY_INDEX, ion_int(index)),
                (F_CONTENT, ion_str(text)),
            ])
        };
        entities.extend([
            entity(
                855,
                T_RUBY_READINGS,
                ion_struct(&[
                    (F_RUBY_GROUP, ion_sym(855)),
                    (
                        F_CONTENT_LIST,
                        ion_list(&[
                            reading(1, "かんじ"),
                            reading(2, "と"),
                            reading(3, "きょうと"),
                            reading(4, "<&>"),
                        ]),
                    ),
                ]),
            ),
            entity(
                856,
                T_ANCHOR,
                ion_struct(&[
                    (F_ANCHOR_NAME, ion_sym(856)),
                    (F_URI, ion_str("https://example.com/")),
                ]),
            ),
        ]);
        container(
            &["c0", "story_c0", "content_1", "ruby_1", "anchor_1"],
            entities,
            false,
        )
    }

    fn link_fixture() -> Vec<u8> {
        let link = |offset: i64, length: i64, anchor: u64| {
            ion_struct(&[
                (F_OFFSET, ion_int(offset)),
                (F_LENGTH, ion_int(length)),
                (F_LINK_TO, ion_sym(anchor)),
            ])
        };
        let paragraph = |id: i64, text: Option<&str>, events: Vec<Vec<u8>>| {
            let mut fields = vec![(F_ID, ion_int(id)), (F_TYPE, ion_sym(SYM_TEXT))];
            if let Some(text) = text {
                fields.push((F_CONTENT, ion_str(text)));
            }
            if !events.is_empty() {
                fields.push((F_STYLE_EVENTS, ion_list(&events)));
            }
            ion_struct(&fields)
        };
        let section = |name: u64, story: u64| {
            entity(
                name,
                T_SECTION,
                ion_struct(&[
                    (F_SECTION_NAME, ion_sym(name)),
                    (
                        F_PAGE_TEMPLATES,
                        ion_list(&[ion_struct(&[(F_STORY_NAME, ion_sym(story))])]),
                    ),
                ]),
            )
        };
        let story = |name: u64, items: Vec<Vec<u8>>| {
            entity(
                name,
                T_STORYLINE,
                ion_struct(&[
                    (F_STORY_NAME, ion_sym(name)),
                    (F_CONTENT_LIST, ion_list(&items)),
                ]),
            )
        };
        let element_anchor = |name: u64, element: i64| {
            entity(
                name,
                T_ANCHOR,
                ion_struct(&[
                    (F_ANCHOR_NAME, ion_sym(name)),
                    (
                        F_POSITION,
                        ion_struct(&[(F_ID, ion_int(element)), (F_OFFSET, ion_int(0))]),
                    ),
                ]),
            )
        };
        let entities = vec![
            entity(
                348,
                T_METADATA,
                ion_struct(&[(
                    F_READING_ORDERS,
                    ion_list(&[ion_struct(&[(
                        F_SECTIONS,
                        ion_list(&[ion_sym(852), ion_sym(857)]),
                    )])]),
                )]),
            ),
            section(852, 853),
            section(857, 858),
            story(
                853,
                vec![
                    // To the next chapter.
                    paragraph(940, Some("次の章へ"), vec![link(0, 2, 854)]),
                    // To an element of this chapter.
                    paragraph(941, Some("同じ章へ"), vec![link(0, 3, 855)]),
                    paragraph(951, Some("同じ章の行き先"), Vec::new()),
                    // To an element that is in no chapter.
                    paragraph(942, Some("消えた先へ"), vec![link(0, 2, 856)]),
                    // To an address outside the book.
                    paragraph(943, Some("外へ"), vec![link(0, 1, 859)]),
                    // To an element with nothing to show.
                    paragraph(944, Some("空へ"), vec![link(0, 1, 860)]),
                ],
            ),
            story(
                858,
                vec![
                    paragraph(950, Some("次の章の行き先"), Vec::new()),
                    paragraph(953, None, Vec::new()),
                    // Back to the first chapter.
                    paragraph(954, Some("戻る"), vec![link(0, 2, 861)]),
                ],
            ),
            element_anchor(854, 950),
            element_anchor(855, 951),
            element_anchor(856, 9999),
            entity(
                859,
                T_ANCHOR,
                ion_struct(&[
                    (F_ANCHOR_NAME, ion_sym(859)),
                    (F_URI, ion_str("https://example.com/?a=1&b=2")),
                ]),
            ),
            element_anchor(860, 953),
            element_anchor(861, 940),
        ];
        container(
            &[
                "c0", "story_c0", "a_1", "a_2", "a_3", "c1", "story_c1", "a_4", "a_5", "a_6",
            ],
            entities,
            false,
        )
    }

    #[test]
    fn internal_links_lead_to_ids_in_the_chapters() {
        let book = parse_kfx_book(&link_fixture()).unwrap();
        let first = &book.chapters[0].xhtml;
        let second = &book.chapters[1].xhtml;
        assert_eq!(book.chapters[1].href, "kfx/c1.xhtml");
        // Forward, within the chapter, and to an outside address.
        assert!(
            first.contains("<a href=\"c1.xhtml#kfx-950\">次の</a>章へ</p>"),
            "{first}"
        );
        assert!(
            first.contains("<p><a href=\"c0.xhtml#kfx-951\">同じ章</a>へ</p>"),
            "{first}"
        );
        assert!(
            first.contains("<a href=\"https://example.com/?a=1&amp;b=2\">外</a>"),
            "{first}"
        );
        // An element in no chapter gives no link.
        assert!(first.contains("<p>消えた先へ</p>"), "{first}");
        // The elements links lead to carry the `id`; the others
        // do not.
        assert!(
            first.contains("<p id=\"kfx-951\">同じ章の行き先</p>"),
            "{first}"
        );
        assert!(
            second.contains("<p id=\"kfx-950\">次の章の行き先</p>"),
            "{second}"
        );
        assert!(!first.contains("kfx-941"), "{first}");
        assert!(!first.contains("kfx-9999"), "{first}");
        // A target with nothing to show still has its `id`.
        assert!(
            first.contains("<a href=\"c1.xhtml#kfx-953\">空</a>へ"),
            "{first}"
        );
        assert!(second.contains("<span id=\"kfx-953\"></span>"), "{second}");
        // A link back to an earlier chapter.
        assert!(
            second.contains("<a href=\"c0.xhtml#kfx-940\">戻る</a>"),
            "{second}"
        );
        assert!(first.contains("<p id=\"kfx-940\">"), "{first}");
        // The layout finds every one of these.
        let chapter_anchors = crate::html::parse_chapter_anchors(second, &book.chapters[1].href);
        assert!(
            chapter_anchors.contains_key("kfx-950"),
            "{chapter_anchors:?}"
        );
    }

    /// A book whose document data has the page direction
    /// `direction` and the writing mode `mode`.
    fn direction_book(direction: u64, mode: u64) -> Book {
        let mut entities = image_book_entities();
        entities.push(entity(
            880,
            T_DOCUMENT_DATA,
            ion_struct(&[
                (F_DIRECTION, ion_sym(direction)),
                (F_WRITING_MODE, ion_sym(mode)),
            ]),
        ));
        let data = container(
            &["c0", "story_c0", "content_1", "img_a", "img_b", "img_c"],
            entities,
            false,
        );
        parse_kfx_book(&data).unwrap()
    }

    #[test]
    fn page_direction_follows_the_document_data() {
        // 375 turns pages right to left even with horizontal text.
        let book = direction_book(375, 557);
        assert_eq!(book.page_progression, PageProgressionDirection::Rtl);
        assert!(!book.vertical);
        // 376 with horizontal text turns them left to right.
        let book = direction_book(376, 557);
        assert_eq!(book.page_progression, PageProgressionDirection::Ltr);
        // Vertical text turns right to left whatever the
        // direction says.
        let book = direction_book(376, 559);
        assert_eq!(book.page_progression, PageProgressionDirection::Rtl);
        assert!(book.vertical);
        // 377 is not read as a direction.
        let book = direction_book(377, 557);
        assert_eq!(book.page_progression, PageProgressionDirection::Ltr);
    }

    /// The image book with `cover` as the metadata's cover
    /// image name, if given.
    fn cover_book(cover: Option<&str>) -> Book {
        parse_kfx_book(&cover_fixture(cover)).unwrap()
    }

    fn cover_fixture(cover: Option<&str>) -> Vec<u8> {
        let mut entities = image_book_entities();
        if let Some(cover) = cover {
            entities.push(entity(
                881,
                T_BOOK_METADATA,
                ion_struct(&[(
                    F_CATEGORISED_METADATA,
                    ion_list(&[ion_struct(&[(
                        F_METADATA,
                        ion_list(&[ion_struct(&[
                            (F_KEY, ion_str("cover_image")),
                            (F_VALUE, ion_str(cover)),
                        ])]),
                    )])]),
                )]),
            ));
        }
        entities.extend([
            resource_entity(855, "resource/rsrc1", "image/jpg"),
            resource_entity(856, "resource/rsrc2", "image/png"),
            // A resource with no raw media entity is not used.
            resource_entity(857, "resource/rsrc9", "image/png"),
            raw_entity(859, &png_bytes(3, 4)),
            raw_entity(858, &png_bytes(1, 2)),
        ]);
        container(
            &[
                "c0",
                "story_c0",
                "content_1",
                "img_a",
                "img_b",
                "img_c",
                "resource/rsrc1",
                "resource/rsrc2",
                "resource/rsrc9",
            ],
            entities,
            false,
        )
    }

    #[test]
    fn the_cover_is_the_image_the_metadata_names() {
        // The second image, not the first the book happens to list.
        let book = cover_book(Some("img_b"));
        let cover = book.cover.as_ref().unwrap();
        assert_eq!(cover.href, "kfx/resource/rsrc2.png");
        assert_eq!(cover.media_type, "image/png");
        assert!(book.image(&cover.href).is_some());
        let book = cover_book(Some("img_a"));
        assert_eq!(book.cover.as_ref().unwrap().href, "kfx/resource/rsrc1.jpg");
        // No name, an unknown name, and the name of a resource
        // with no image all give the first image the chapters
        // show.
        for name in [None, Some("nothing"), Some("img_c")] {
            let book = cover_book(name);
            let cover = book.cover.as_ref().unwrap();
            assert_eq!(cover.href, "kfx/resource/rsrc1.jpg");
            assert_eq!(cover.media_type, "image/jpeg");
        }
    }

    #[test]
    fn facts_of_a_kfx_book_from_a_path_that_fails_once() {
        let bytes = toc_book_bytes(vec![toc_entry("一", 1, Vec::new())]);
        crate::open_reader_tests::every_failed_read_fails_the_path_facts(
            &bytes,
            "kfx",
            crate::formats::Format::Kfx,
        );
    }

    fn toc_entry(label: &str, element: i64, children: Vec<Vec<u8>>) -> Vec<u8> {
        let mut fields = vec![
            (F_REPRESENTATION, ion_struct(&[(F_LABEL, ion_str(label))])),
            (F_TARGET_POSITION, ion_struct(&[(F_ID, ion_int(element))])),
        ];
        if !children.is_empty() {
            fields.push((F_ENTRIES, ion_list(&children)));
        }
        ion_struct(&fields)
    }

    fn toc_book(entries: Vec<Vec<u8>>) -> Book {
        parse_kfx_book(&toc_book_bytes(entries)).unwrap()
    }

    fn toc_book_bytes(entries: Vec<Vec<u8>>) -> Vec<u8> {
        let mut entities = image_book_entities();
        entities.push(entity(
            882,
            T_BOOK_NAVIGATION,
            ion_list(&[ion_struct(&[(
                F_NAV_CONTAINERS,
                ion_list(&[ion_struct(&[
                    (F_NAV_TYPE, ion_sym(SYM_TOC)),
                    (F_ENTRIES, ion_list(&entries)),
                ])]),
            )])]),
        ));
        container(
            &["c0", "story_c0", "content_1", "img_a", "img_b", "img_c"],
            entities,
            false,
        )
    }

    /// 章の途中を指す目次の項目は、その要素の字の位置へ着く。章の初めの要素を指す項目は
    /// `fragment` を持たない。
    #[test]
    fn a_table_of_contents_entry_leads_into_the_middle_of_a_chapter() {
        let line = |id: i64| {
            ion_struct(&[
                (F_ID, ion_int(id)),
                (F_TYPE, ion_sym(SYM_TEXT)),
                (F_CONTENT_LIST, ion_list(&[ion_str("本文")])),
            ])
        };
        let story = |first: i64| {
            vec![
                line(first),
                line(first + 1),
                image_item(first + 2, 856),
                ion_struct(&[
                    (F_ID, ion_int(first + 3)),
                    (F_TYPE, ion_sym(SYM_CONTAINER)),
                    (F_CONTENT_LIST, ion_list(&[line(first + 4)])),
                ]),
            ]
        };
        let entries = [("初め", 1000), ("次", 1001), ("図", 1002), ("入れ子", 1004)]
            .map(|(label, element)| toc_entry(label, element, Vec::new()));
        let navigation = entity(
            882,
            T_BOOK_NAVIGATION,
            ion_list(&[ion_struct(&[(
                F_NAV_CONTAINERS,
                ion_list(&[ion_struct(&[
                    (F_NAV_TYPE, ion_sym(SYM_TOC)),
                    (F_ENTRIES, ion_list(&entries)),
                ])]),
            )])]),
        );
        let book = parse_kfx_book(&shown_book(&[story(1000)], vec![navigation])).unwrap();

        let fragments: Vec<_> = book.toc().iter().map(|e| e.fragment.as_deref()).collect();
        assert_eq!(
            fragments,
            [None, Some("kfx-1001"), Some("kfx-1002"), Some("kfx-1004")]
        );
        let offsets: Vec<_> = book
            .toc()
            .iter()
            .map(|entry| {
                let at = book.toc_position(entry).unwrap().unwrap();
                assert_eq!(at.anchor, crate::AnchorMatch::Matched, "{}", entry.label);
                at.position.char_offset.get()
            })
            .collect();
        assert!(
            offsets.windows(2).all(|pair| pair[0] < pair[1]),
            "{offsets:?}"
        );
    }

    /// 同じ名前の部品が 2 つある本でも、一部読みは開いた本と同じ目次を返す。
    #[test]
    fn parts_of_the_same_name_are_taken_as_the_opened_book_takes_them() {
        let mut entities = image_book_entities();
        entities.push(entity(
            883,
            T_STORYLINE,
            ion_struct(&[
                (F_STORY_NAME, ion_sym(853)),
                (F_CONTENT_LIST, ion_list(&[image_item(903, 855)])),
            ]),
        ));
        let entries = [("一", 901), ("三", 903)]
            .map(|(label, element)| toc_entry(label, element, Vec::new()));
        entities.push(entity(
            882,
            T_BOOK_NAVIGATION,
            ion_list(&[ion_struct(&[(
                F_NAV_CONTAINERS,
                ion_list(&[ion_struct(&[
                    (F_NAV_TYPE, ion_sym(SYM_TOC)),
                    (F_ENTRIES, ion_list(&entries)),
                ])]),
            )])]),
        ));
        let bytes = container(
            &["c0", "story_c0", "content_1", "img_a", "img_b", "img_c"],
            entities,
            false,
        );
        let info = crate::OpenOptions::default()
            .with_navigation(true)
            .open_info_reader(std::io::Cursor::new(&bytes), crate::Format::Kfx)
            .unwrap();
        let book = crate::open_bytes(&bytes, crate::Format::Kfx).unwrap();
        assert_eq!(info.navigation().unwrap().toc(), book.toc());
    }

    #[test]
    fn the_cover_of_a_protected_book_is_not_known() {
        let info =
            crate::open_info_reader(std::io::Cursor::new(&fixture(true)), crate::Format::Kfx)
                .unwrap();
        assert_eq!(info.protection(), crate::Protection::Drm);
        assert!(!info.is_cover_known() && !info.has_all_warnings());
    }

    /// Images 855 (`rsrc1.jpg`) and 856 (`rsrc2.png`) in a book whose chapters
    /// show `stories`, in this reading order, with `extra` entities. No cover is
    /// named unless `extra` names one.
    fn shown_book(stories: &[Vec<Vec<u8>>], extra: Vec<(u64, u64, Vec<u8>)>) -> Vec<u8> {
        // Sections from 870, storylines from 890, stored last chapter first.
        let sections: Vec<u64> = (0..stories.len() as u64).map(|i| 870 + i).collect();
        let mut entities = vec![entity(
            348,
            T_METADATA,
            ion_struct(&[(
                F_READING_ORDERS,
                ion_list(&[ion_struct(&[(
                    F_SECTIONS,
                    ion_list(&sections.iter().map(|&id| ion_sym(id)).collect::<Vec<_>>()),
                )])]),
            )]),
        )];
        for (i, items) in stories.iter().enumerate().rev() {
            let (section, story) = (870 + i as u64, 890 + i as u64);
            entities.push(entity(
                section,
                T_SECTION,
                ion_struct(&[
                    (F_SECTION_NAME, ion_sym(section)),
                    (
                        F_PAGE_TEMPLATES,
                        ion_list(&[ion_struct(&[(F_STORY_NAME, ion_sym(story))])]),
                    ),
                ]),
            ));
            entities.push(entity(
                story,
                T_STORYLINE,
                ion_struct(&[
                    (F_STORY_NAME, ion_sym(story)),
                    (F_CONTENT_LIST, ion_list(items)),
                ]),
            ));
        }
        entities.extend([
            resource_entity(855, "resource/rsrc1", "image/jpg"),
            resource_entity(856, "resource/rsrc2", "image/png"),
            raw_entity(859, &png_bytes(3, 4)),
        ]);
        let replaced = extra.iter().any(|entity| entity.0 == 858);
        entities.extend(extra);
        if !replaced {
            entities.push(raw_entity(858, &png_bytes(1, 2)));
        }
        container(
            &[
                "c0",
                "story_c0",
                "content_1",
                "img_a",
                "img_b",
                "img_c",
                "resource/rsrc1",
                "resource/rsrc2",
            ],
            entities,
            false,
        )
    }

    /// The cover `open_info` gives, and whether it opened the book to give it.
    /// The other facts are compared with the opened book by the helper.
    fn cover_read(bytes: &[u8]) -> (String, bool) {
        let book = parse_kfx_book(bytes).unwrap();
        let info =
            crate::open_info_reader(std::io::Cursor::new(bytes), crate::Format::Kfx).unwrap();
        let cover = info.cover().unwrap();
        assert_eq!(
            Some(cover.href()),
            book.cover.as_ref().map(|c| c.href.as_str())
        );
        (cover.href().to_string(), info.has_all_warnings())
    }

    #[test]
    fn a_cover_the_metadata_does_not_name_is_read_without_opening_the_book() {
        const FIRST: &str = "kfx/resource/rsrc1.jpg";
        const SECOND: &str = "kfx/resource/rsrc2.png";
        let text = || ion_struct(&[(F_ID, ion_int(1))]);
        let in_line = ion_struct(&[(
            F_CONTENT_LIST,
            ion_list(&[ion_str("前"), inline_image_item(856)]),
        )]);
        let holding = |item: Vec<u8>| ion_struct(&[(F_CONTENT_LIST, ion_list(&[item]))]);
        let in_table = ion_struct(&[
            (F_TYPE, ion_sym(SYM_TABLE)),
            (
                F_CONTENT_LIST,
                ion_list(&[holding(holding(image_item(1, 856)))]),
            ),
        ]);
        /// 章ごとの項目の並び。
        type Chapters = Vec<Vec<Vec<u8>>>;
        let cases: [(&str, Chapters, &str); 6] = [
            (
                "block",
                vec![vec![image_item(1, 856), image_item(2, 855)]],
                SECOND,
            ),
            ("inline", vec![vec![in_line, image_item(2, 855)]], SECOND),
            ("table", vec![vec![in_table, image_item(2, 855)]], SECOND),
            (
                "second chapter",
                vec![vec![text()], vec![image_item(2, 856)]],
                SECOND,
            ),
            (
                "reading order",
                vec![vec![image_item(1, 856)], vec![image_item(2, 855)]],
                SECOND,
            ),
            ("no image shown", vec![vec![text()]], FIRST),
        ];
        for (what, stories, expected) in cases {
            let found = cover_read(&shown_book(&stories, Vec::new()));
            assert_eq!(found, (expected.to_string(), false), "{what}");
        }
    }

    /// `cover` を表紙の名前にする書誌の実体。
    fn names_cover(cover: &str) -> (u64, u64, Vec<u8>) {
        let entry = ion_struct(&[(F_KEY, ion_str("cover_image")), (F_VALUE, ion_str(cover))]);
        let categories = ion_list(&[ion_struct(&[(F_METADATA, ion_list(&[entry]))])]);
        entity(
            881,
            T_BOOK_METADATA,
            ion_struct(&[(F_CATEGORISED_METADATA, categories)]),
        )
    }

    /// 同じ名前や ID の物がいくつもある本でも、一部読みは開いた本と同じ表紙を答える。
    #[test]
    fn a_cover_read_in_part_follows_what_opening_takes_of_two() {
        let story = entity(
            899,
            T_STORYLINE,
            ion_struct(&[
                (F_STORY_NAME, ion_sym(890)),
                (F_CONTENT_LIST, ion_list(&[image_item(1, 856)])),
            ]),
        );
        let pdf = resource_entity(856, "resource/rsrc2", "application/pdf");
        let nowhere = entity(
            857,
            T_EXTERNAL_RESOURCE,
            ion_struct(&[(F_RESOURCE_NAME, ion_sym(857))]),
        );
        let cases = [
            ("storyline", vec![story], 855, "rsrc2.png"),
            (
                "resource",
                vec![resource_entity(856, "resource/rsrc1", "image/jpg")],
                856,
                "rsrc1.jpg",
            ),
            (
                "raw media",
                vec![raw_entity(859, &png_bytes(7, 7))],
                856,
                "rsrc2.png",
            ),
            (
                "named PDF",
                vec![pdf, names_cover("img_b")],
                855,
                "rsrc1.jpg",
            ),
            (
                "named nowhere",
                vec![nowhere, names_cover("img_c")],
                855,
                "rsrc1.jpg",
            ),
        ];
        for (what, extra, shown, expected) in cases {
            let bytes = shown_book(&[vec![image_item(1, shown)]], extra);
            parse_kfx_book(&bytes).unwrap();
            let (cover, _) = cover_read(&bytes);
            assert_eq!(cover, format!("kfx/resource/{expected}"), "{what}");
        }
    }

    /// 表紙に名前がある本は、章が 1 つあれば足り、ほかの章は読まない。
    #[test]
    fn a_named_cover_needs_no_more_than_one_chapter() {
        let other = entity(898, T_SECTION, b"\xb1".to_vec());
        let bytes = shown_book(
            &[vec![image_item(1, 856)]],
            vec![
                other,
                resource_entity(856, "resource/rsrc1", "image/jpg"),
                names_cover("img_b"),
            ],
        );
        let info =
            crate::open_info_reader(std::io::Cursor::new(&bytes), crate::Format::Kfx).unwrap();
        assert_eq!(info.chapter_count(), None, "read in part");
        assert!(info.cover().is_some());
    }

    /// 画像が先頭の封筒だけを持ち、残りは 0 の並びになる、大きさだけの本。
    struct Hollow(Vec<u8>);

    impl Source for Hollow {
        fn len(&self) -> usize {
            usize::MAX
        }
        fn read(&self, start: usize, end: usize) -> Result<Cow<'_, [u8]>> {
            let mut bytes = if start.is_multiple_of(MAX_IMAGE_BYTES) {
                self.0.clone()
            } else {
                Vec::new()
            };
            bytes.resize(end - start, 0);
            Ok(Cow::Owned(bytes))
        }
        fn read_into(&self, start: usize, buffer: &mut [u8]) -> Result<()> {
            buffer.copy_from_slice(&self.read(start, start + buffer.len())?);
            Ok(())
        }
        fn lazy_media(&self) -> bool {
            true
        }
    }

    /// 画像の合計が上限を超えることは、画像を読まずに分かる。表紙を選ばないときも同じ。
    #[test]
    fn images_over_the_total_limit_are_seen_without_reading_them() {
        let count = MAX_TOTAL_IMAGE_BYTES / MAX_IMAGE_BYTES + 2;
        let locations: Vec<String> = (0..count).map(|i| format!("loc{i}")).collect();
        let ids: HashMap<&str, u64> = locations.iter().map(String::as_str).zip(0..).collect();
        let media = (0..count)
            .map(|i| (i as u64, (i * MAX_IMAGE_BYTES, (i + 1) * MAX_IMAGE_BYTES)))
            .collect();
        let resources: Vec<Ion> = (0..count)
            .map(|i| {
                let (_, _, data) = resource_entity(i as u64, &locations[i], "image/png");
                parse_ion(&data[21..]).unwrap()
            })
            .collect();
        let source = Hollow(raw_entity(0, &[]).2);
        for wants_images in [false, true] {
            let survey = survey_resources(&source, &ids, &media, &resources, wants_images).unwrap();
            assert!(matches!(survey.images, Part::Over), "{wants_images}");
        }
    }

    /// ルビの多い章は、段落の数より先に値の数で上限に当たる。1 段落にルビ 10 個なら、
    /// 3,000 段落は読めて、4,000 段落は超える。
    #[test]
    fn a_ruby_heavy_chapter_is_bounded_by_its_values() {
        let paragraph = ion_struct(&[
            (F_ID, ion_int(900)),
            (F_TYPE, ion_sym(SYM_TEXT)),
            (F_CONTENT, ion_str(&"字".repeat(20))),
            (
                F_STYLE_EVENTS,
                ion_list(&vec![ruby_event(0, 1, Some(1)); 10]),
            ),
        ]);
        let chapter = |paragraphs: usize| {
            ion_struct(&[
                (F_STORY_NAME, ion_sym(853)),
                (
                    F_CONTENT_LIST,
                    ion_list(&vec![paragraph.clone(); paragraphs]),
                ),
            ])
        };
        let read = |paragraphs| {
            let bytes = chapter(paragraphs);
            assert!(
                bytes.len() < MAX_BIBLIOGRAPHY_ENTITY_BYTES,
                "{}",
                bytes.len()
            );
            parse_ion_within(&bytes, MAX_BIBLIOGRAPHY_ENTITY_VALUES)
        };
        assert!(matches!(read(3_000), Part::Read(_)));
        assert!(matches!(read(4_000), Part::Over));
    }

    /// 頭の並びの後ろが 0 で、`stamps` の位置にだけ中身がある、大きさだけの本のファイル。
    struct Sparse {
        stamps: Vec<(u64, Vec<u8>)>,
        length: u64,
        at: u64,
    }

    impl std::io::Read for Sparse {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let left = self.length.saturating_sub(self.at);
            let count = buffer
                .len()
                .min(usize::try_from(left).unwrap_or(usize::MAX));
            let buffer = &mut buffer[..count];
            buffer.fill(0);
            for (start, bytes) in &self.stamps {
                for (i, &byte) in bytes.iter().enumerate() {
                    let offset = (start + i as u64).checked_sub(self.at);
                    if let Some(to) = offset.and_then(|at| buffer.get_mut(at as usize)) {
                        *to = byte;
                    }
                }
            }
            self.at += count as u64;
            Ok(count)
        }
    }

    impl std::io::Seek for Sparse {
        fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
            self.at = match to {
                std::io::SeekFrom::Start(at) => at,
                std::io::SeekFrom::End(by) => self.length.saturating_add_signed(by),
                std::io::SeekFrom::Current(by) => self.at.saturating_add_signed(by),
            };
            Ok(self.at)
        }
    }

    /// 画像の合計が上限を超える、表紙に名前がある本。大きな画像 1 枚を多くの資源が指すので、
    /// ファイルは上限の内に収まる。`extra` は実体の足し分。
    fn oversized_book(extra: Vec<(u64, u64, Vec<u8>)>) -> Sparse {
        let count = MAX_TOTAL_IMAGE_BYTES / MAX_IMAGE_BYTES + 2;
        let symbols = [
            "c0",
            "story_c0",
            "content_1",
            "img_a",
            "img_b",
            "img_c",
            "resource/rsrc1",
            "resource/big",
        ];
        let mut entities = image_book_entities();
        entities.push(names_cover("img_b"));
        entities.push(resource_entity(856, "resource/rsrc1", "image/png"));
        entities.push(raw_entity(858, &png_bytes(1, 2)));
        entities.extend(extra);
        for i in 0..count as u64 {
            entities.push(resource_entity(1000 + i, "resource/big", "image/png"));
        }
        let big = entities.len();
        entities.push(raw_entity(859, &[]));
        let mut bytes = container(&symbols, entities, false);
        let header = KfxHeader::read(&bytes).unwrap();
        let start = bytes.len();
        let row = 18 + big * 24 + 8;
        let offset = (start - header.header_len) as u64;
        bytes[row..row + 8].copy_from_slice(&offset.to_le_bytes());
        bytes[row + 8..row + 16].copy_from_slice(&(MAX_IMAGE_BYTES as u64).to_le_bytes());
        Sparse {
            stamps: vec![(start as u64, raw_entity(0, &[]).2), (0, bytes)],
            length: (start + MAX_IMAGE_BYTES) as u64,
            at: 0,
        }
    }

    /// 画像の合計が上限を超える本は、表紙に名前があっても一部読みで答えない。固定レイアウトの
    /// 本は画像を調べないので、名前の表紙を答える。
    #[test]
    fn a_named_cover_answers_over_the_image_total_only_in_fixed_layout() {
        let read = |extra| read_bibliography(oversized_book(extra), 1 << 20, false).unwrap();

        assert!(read(Vec::new()).is_none());
        let mark = entity(585, 585, ion_struct(&[(F_KEY, ion_str("yj_fixed_layout"))]));
        let facts = read(vec![mark]).unwrap();
        assert_eq!(facts.cover.unwrap().0, "kfx/resource/rsrc1.png");
        // 全部開くと、この形の本も画像の合計の上限で誤りになる。
        let book = oversized_book(Vec::new());
        let source = FileSource {
            len: book.length as usize,
            file: RefCell::new(book),
        };
        let error = parse_kfx_source(&source, false).map(drop).unwrap_err();
        assert_eq!(error.kind(), crate::ErrorKind::LimitExceeded);
    }

    /// 値が多すぎるコンテナの情報は、一部読みでは解かない。
    #[test]
    fn a_container_info_of_too_many_values_is_not_read_in_part() {
        let mut bytes = image_fixture();
        let header = KfxHeader::read(&bytes).unwrap();
        let info = &bytes[header.info_offset..header.info_offset + header.info_length];
        let Ion::Struct(fields) = parse_ion(info).unwrap() else {
            panic!("the container info is a struct");
        };
        let mut fields: Vec<(u64, Vec<u8>)> = fields
            .iter()
            .filter_map(|(id, value)| Some((*id, ion_int(value.as_int()?))))
            .collect();
        let many = vec![ion_int(0); MAX_BIBLIOGRAPHY_ENTITY_VALUES];
        fields.push((9, ion_list(&many)));
        let info = ion_struct(&fields);
        let at = u32::try_from(bytes.len() - header.info_offset).unwrap();
        // 末尾に置き直して、ヘッダーの位置と長さを差し替える。
        let offset = header.info_offset + at as usize;
        bytes.extend(&info);
        bytes[10..14].copy_from_slice(&u32::try_from(offset).unwrap().to_le_bytes());
        bytes[14..18].copy_from_slice(&u32::try_from(info.len()).unwrap().to_le_bytes());
        assert!(parse_index(&MemSource(&bytes), false).is_ok());
        assert!(parse_index(&MemSource(&bytes), true).is_err());
    }

    /// null のシンボルと 8 バイトを超えるシンボルは、章の名前にも、解いた値の名前にもならない。
    #[test]
    fn a_null_or_oversized_symbol_names_no_storyline() {
        let long = typed(7, &[1; 9]);
        assert!(parse_ion(&long).unwrap().as_symbol().is_none());
        for name in [vec![0x7f], long] {
            let (_, _, bytes) = entity(899, T_STORYLINE, ion_struct(&[(F_STORY_NAME, name)]));
            let read = story_name(&MemSource(&bytes), 0, bytes.len()).unwrap();
            assert!(matches!(read, Part::Read(None)));
        }
    }

    /// 章の無い本は開けないので、表紙の名前があっても書誌を答えない。
    #[test]
    fn a_book_without_chapters_has_no_facts() {
        let mut entities = image_book_entities();
        entities.retain(|entity| entity.1 != T_SECTION);
        entities.push(entity(
            852,
            T_SECTION,
            ion_struct(&[(F_SECTION_NAME, ion_sym(852))]),
        ));
        entities.push(names_cover("img_b"));
        entities.push(resource_entity(856, "resource/rsrc2", "image/png"));
        entities.push(raw_entity(859, &png_bytes(3, 4)));
        let bytes = container(
            &[
                "c0",
                "story_c0",
                "content_1",
                "img_a",
                "img_b",
                "img_c",
                "resource/rsrc1",
                "resource/rsrc2",
            ],
            entities,
            false,
        );
        let opened = crate::open_bytes(&bytes, crate::Format::Kfx).unwrap_err();
        let info = crate::open_info_reader(std::io::Cursor::new(&bytes), crate::Format::Kfx);
        assert_eq!(info.unwrap_err().kind(), opened.kind());
    }

    /// 記号の表が大きすぎる本は、開かない。
    #[test]
    fn a_symbol_table_over_the_limit_is_refused() {
        let book = |name: &str| {
            let symbols = [
                "c0",
                "story_c0",
                "content_1",
                "img_a",
                "img_b",
                "img_c",
                "resource/rsrc1",
                "resource/rsrc2",
                name,
            ];
            let mut entities = image_book_entities();
            entities.extend([
                resource_entity(855, "resource/rsrc1", "image/jpg"),
                raw_entity(858, &png_bytes(1, 2)),
            ]);
            crate::open_bytes(&container(&symbols, entities, false), crate::Format::Kfx)
        };
        assert!(book("x").unwrap().image("kfx/resource/rsrc1.jpg").is_some());
        let large = "x".repeat(MAX_SYMBOL_TABLE_BYTES);
        let error = book(&large).map(|_| ()).unwrap_err();
        assert_eq!(error.kind(), crate::ErrorKind::LimitExceeded);
    }

    /// 同じ範囲の書式は、先に書いた物が外側になる。
    #[test]
    fn events_of_the_same_range_nest_in_their_order() {
        let mut inline = Inline::default();
        inline.push_text("abcd");
        let style = |id, offset| Event {
            offset,
            length: 2,
            mark: Mark::Style(id),
        };
        let html = apply_events(&inline, vec![style(2, 2), style(7, 0), style(3, 0)]);
        let (seven, three) = (Mark::Style(7), Mark::Style(3));
        let two = Mark::Style(2);
        assert_eq!(
            html,
            format!(
                "{}{}ab{}{}{}cd{}",
                seven.open(),
                three.open(),
                three.close(),
                seven.close(),
                two.open(),
                two.close()
            )
        );
    }

    /// ルビと飾りの付いた段落。本文は文章の部品を指す。
    fn paragraph(id: i64) -> Vec<u8> {
        ion_struct(&[
            (F_ID, ion_int(id)),
            (F_TYPE, ion_sym(SYM_TEXT)),
            (
                F_CONTENT,
                ion_struct(&[(4, ion_sym(857)), (403, ion_int(id % 1000))]),
            ),
            (
                F_STYLE_EVENTS,
                ion_list(&[event(0, 4, 856), ruby_event(5, 2, Some(id % 100))]),
            ),
        ])
    }

    /// 段落が多いだけの長い本は、上限に当たらない。1 章に段落が偏り、その章の部品が大きさの
    /// 上限を超える本は当たる。
    #[test]
    fn a_long_book_is_read_in_part_within_the_limits() {
        // 章ごとの段落の数。画像は最後の章の終わりにあるので、表紙を探すと全部の章を読む。
        let book = |chapters: &[i64]| {
            let mut id = 1000;
            let mut stories: Vec<Vec<Vec<u8>>> = chapters
                .iter()
                .map(|&count| {
                    id += count;
                    (id - count..id).map(paragraph).collect()
                })
                .collect();
            stories.last_mut().unwrap().push(image_item(1, 856));
            shown_book(&stories, Vec::new())
        };
        let read = |bytes: &[u8]| {
            crate::OpenOptions::default()
                .with_navigation(true)
                .open_info_reader(std::io::Cursor::new(bytes), crate::Format::Kfx)
                .unwrap()
        };
        let even = read(&book(&[5_000; 20]));
        assert!(even.warnings().is_empty(), "{:?}", even.warnings());
        assert_eq!(even.chapter_count(), Some(20));
        assert_eq!(even.cover().unwrap().href(), "kfx/resource/rsrc2.png");
        let mut skewed = vec![3_684; 19];
        skewed.insert(0, 30_000);
        let skewed = read(&book(&skewed));
        assert_eq!(skewed.warnings().len(), 1);
        assert!(!skewed.is_cover_known());
    }

    /// Books whose parts are too much for a partial reading are not opened for
    /// that: they come with a warning, and say what could not be told as unknown.
    #[test]
    fn a_book_too_much_to_read_in_part_comes_with_a_warning() {
        let text = |len: usize| ion_list(&[ion_str(&"a".repeat(len))]);
        // 画像より前の章が大きいと、最初の画像は分からない。
        let large = || vec![ion_str(&"a".repeat(MAX_BIBLIOGRAPHY_ENTITY_BYTES))];
        let values = || vec![ion_int(0); MAX_BIBLIOGRAPHY_ENTITY_VALUES];
        for (what, first) in [("bytes", large()), ("values", values())] {
            let bytes = shown_book(&[first, vec![image_item(1, 856)]], Vec::new());
            let opened = crate::open_bytes(&bytes, crate::Format::Kfx).unwrap();
            for navigation in [false, true] {
                let info = crate::OpenOptions::default()
                    .with_navigation(navigation)
                    .open_info_reader(std::io::Cursor::new(&bytes), crate::Format::Kfx)
                    .unwrap();
                let warned: Vec<_> = info.warnings().iter().map(|w| w.kind).collect();
                assert_eq!(
                    warned,
                    [BookWarningKind::LimitReached(crate::Limit::InfoBytes)],
                    "{what}"
                );
                assert!(info.cover().is_none(), "{what}");
                assert!(!info.is_cover_known(), "{what}");
                assert!(info.navigation().is_none(), "{what}");
                assert_eq!(info.chapter_count(), None, "{what}");
                assert_eq!(info.title(), opened.title, "{what}");
            }
        }
        // 大きい章の前に画像があれば、表紙は分かる。
        let bytes = shown_book(&[vec![image_item(1, 856)], large()], Vec::new());
        let info =
            crate::open_info_reader(std::io::Cursor::new(&bytes), crate::Format::Kfx).unwrap();
        assert_eq!(info.cover().unwrap().href(), "kfx/resource/rsrc2.png");
        assert!(info.warnings().is_empty());
        // 書誌の実体が大きいと、題も読めないので開く。
        let metadata = entity(899, T_BOOK_METADATA, text(MAX_BIBLIOGRAPHY_ENTITY_BYTES));
        let bytes = shown_book(&[vec![image_item(1, 856)]], vec![metadata]);
        let info =
            crate::open_info_reader(std::io::Cursor::new(&bytes), crate::Format::Kfx).unwrap();
        assert!(info.has_all_warnings() && info.cover().is_some());
    }

    /// A part that cannot be read, or a book without chapters, fails or opens
    /// the same way both ways.
    #[test]
    fn a_book_that_cannot_be_read_in_part_answers_as_opening_it_does() {
        // 封筒に圧縮の印を付けた実体。
        let marked = |(id, typ, mut data): (u64, u64, Vec<u8>)| {
            let flags = ion_struct(&[(410, ion_int(1)), (411, ion_int(0))]);
            data.splice(14..21, flags.iter().copied());
            data[6..10].copy_from_slice(&(14 + flags.len() as u32).to_le_bytes());
            (id, typ, data)
        };
        let compressed = marked(entity(900, T_STORYLINE, ion_list(&[])));
        let image = marked(raw_entity(858, &png_bytes(1, 2)));
        let unreadable = entity(900, T_STORYLINE, vec![0xf0, 0xff]);
        let books = [
            (
                "compressed",
                shown_book(&[vec![image_item(1, 856)]], vec![compressed]),
            ),
            (
                "compressed image",
                shown_book(&[vec![image_item(1, 856)]], vec![image]),
            ),
            (
                "unreadable",
                shown_book(&[vec![image_item(1, 856)]], vec![unreadable]),
            ),
            ("no chapters", shown_book(&[], Vec::new())),
        ];
        for (what, bytes) in books {
            let info = crate::open_info_reader(std::io::Cursor::new(&bytes), crate::Format::Kfx);
            match crate::open_bytes(&bytes, crate::Format::Kfx) {
                Ok(book) => {
                    let info = info.unwrap();
                    assert!(info.has_all_warnings(), "{what}");
                    assert_eq!(info, book.info(), "{what}");
                }
                Err(error) => assert_eq!(info.unwrap_err().kind(), error.kind(), "{what}"),
            }
        }
    }

    /// 全部開く道へ回った後でも、取り消しは効く。
    #[test]
    fn cancelling_while_a_kfx_that_is_opened_in_full_is_read_is_an_error() {
        let unreadable = entity(900, T_STORYLINE, vec![0xf0, 0xff]);
        let bytes = shown_book(&[vec![image_item(1, 856)]], vec![unreadable]);
        let read = |at: usize| {
            let token = crate::CancelToken::new();
            let options = crate::OpenOptions::default().with_cancel_token(token);
            crate::cancel::tests::cancelling_at(at, || {
                options.open_info_reader(std::io::Cursor::new(&bytes), crate::Format::Kfx)
            })
        };
        let (whole, looks) = read(usize::MAX);
        assert!(whole.unwrap().has_all_warnings());
        for at in 1..=looks {
            let error = read(at).0.expect_err("cancelled");
            assert_eq!(error.kind(), crate::ErrorKind::Cancelled, "at look {at}");
        }
    }

    /// どの確認の所で取り消しても、取り消しの誤りになる。
    #[test]
    fn cancelling_while_kfx_is_read_in_part_is_an_error() {
        let bytes = toc_book_bytes(vec![toc_entry("先", 901, Vec::new())]);
        let read = |at: usize| {
            let token = crate::CancelToken::new();
            let options = crate::OpenOptions::default()
                .with_navigation(true)
                .with_cancel_token(token);
            crate::cancel::tests::cancelling_at(at, || {
                options.open_info_reader(std::io::Cursor::new(&bytes), crate::Format::Kfx)
            })
        };
        let (whole, looks) = read(usize::MAX);
        assert!(whole.unwrap().navigation().is_some());
        for at in 1..=looks {
            let error = read(at).0.expect_err("cancelled");
            assert_eq!(error.kind(), crate::ErrorKind::Cancelled, "at look {at}");
        }
    }

    #[test]
    fn contents_of_a_damaged_book_are_those_of_the_opened_book_or_none() {
        let clear = toc_book_bytes(vec![
            toc_entry("後", 902, vec![toc_entry("節", 901, Vec::new())]),
            toc_entry("行き先の無い行", 5, Vec::new()),
            toc_entry("先", 901, Vec::new()),
        ]);
        let asked = crate::OpenOptions::default().with_navigation(true);
        let check = |damaged: &[u8], what: &str| {
            let found = std::panic::catch_unwind(|| {
                asked.open_info_reader(std::io::Cursor::new(damaged), crate::Format::Kfx)
            });
            let Ok(found) = found else {
                panic!("{what}");
            };
            let Some(navigation) = found.ok().and_then(|info| info.navigation().cloned()) else {
                return;
            };
            // 開くと失敗する壊れ方なら、突き合わせる相手が無い。
            let Ok(Ok(book)) =
                std::panic::catch_unwind(|| crate::open_bytes(damaged, crate::Format::Kfx))
            else {
                return;
            };
            assert_eq!(navigation.toc(), book.toc(), "{what}");
            assert_eq!(navigation.chapters().len(), book.chapters().len(), "{what}");
        };
        for length in 0..clear.len() {
            check(&clear[..length], &format!("cut at {length}"));
        }
        for at in 0..clear.len() {
            for byte in [0, 1, 0x80, 0xff] {
                let mut damaged = clear.clone();
                damaged[at] = byte;
                check(&damaged, &format!("{byte} at {at}"));
            }
        }
    }

    #[test]
    fn a_container_named_by_symbol_is_read_from_its_entity() {
        // The navigation entity lists the containers by the
        // symbols of their own entities (883 and 884).
        let mut entities = image_book_entities();
        entities.push(entity(
            882,
            T_BOOK_NAVIGATION,
            ion_list(&[ion_struct(&[(
                F_NAV_CONTAINERS,
                ion_list(&[ion_sym(884), ion_sym(883), ion_sym(885)]),
            )])]),
        ));
        entities.push(entity(
            883,
            T_NAV_CONTAINER,
            ion_struct(&[
                (F_NAV_TYPE, ion_sym(SYM_TOC)),
                (
                    F_ENTRIES,
                    ion_list(&[
                        toc_entry("表紙", 901, Vec::new()),
                        toc_entry("本文", 902, Vec::new()),
                    ]),
                ),
            ]),
        ));
        // Another kind of container, which is left out.
        entities.push(entity(
            884,
            T_NAV_CONTAINER,
            ion_struct(&[
                (F_NAV_TYPE, ion_sym(SYM_TOC + 1)),
                (
                    F_ENTRIES,
                    ion_list(&[toc_entry("別の目次", 901, Vec::new())]),
                ),
            ]),
        ));
        let data = container(
            &["c0", "story_c0", "content_1", "img_a", "img_b", "img_c"],
            entities,
            false,
        );
        let book = parse_kfx_book(&data).unwrap();
        let labels: Vec<&str> = book.toc.iter().map(|e| e.label.as_str()).collect();
        // 885 names no entity and is skipped.
        assert_eq!(labels, ["表紙", "本文"]);
    }

    #[test]
    fn contents_nested_too_deep_are_not_left_out_without_a_word() {
        // 深すぎる目次は、目次ごと読めないものとして知らせる（値の入れ子の上限）。
        for levels in [20, 40, 80] {
            let mut entry = toc_entry("e", 901, Vec::new());
            for _ in 1..levels {
                entry = toc_entry("e", 901, vec![entry]);
            }
            let book = toc_book(vec![entry]);
            let said: Vec<_> = book.warnings().iter().map(|w| w.kind).collect();
            assert!(
                book.toc().len() == levels || !said.is_empty(),
                "{levels}: {} entries and no warning",
                book.toc().len()
            );
        }
    }

    #[test]
    fn nested_toc_entries_keep_their_levels() {
        // Element 901 is in the first chapter (see the image
        // book's storyline).
        let book = toc_book(vec![
            toc_entry(
                "第一部",
                901,
                vec![
                    toc_entry("第一章", 901, vec![toc_entry("第一節", 902, Vec::new())]),
                    // No label: left out, its children stay at its level.
                    toc_entry("", 901, vec![toc_entry("無名の子", 901, Vec::new())]),
                    toc_entry("第二章", 902, Vec::new()),
                ],
            ),
            toc_entry("あとがき", 902, Vec::new()),
        ]);
        let got: Vec<(&str, usize)> = book
            .toc
            .iter()
            .map(|entry| (entry.label.as_str(), entry.level))
            .collect();
        assert_eq!(
            got,
            [
                ("第一部", 0),
                ("第一章", 1),
                ("第一節", 2),
                ("無名の子", 1),
                ("第二章", 1),
                ("あとがき", 0),
            ]
        );
    }

    #[test]
    fn toc_labels_have_their_spaces_trimmed_and_collapsed() {
        let book = toc_book(vec![
            toc_entry("  第一章\u{3000}はじめに ", 901, Vec::new()),
            toc_entry("第二章   の  続き", 902, Vec::new()),
            // Only spaces: no label, so the entry is left out.
            toc_entry(" \u{3000} ", 902, Vec::new()),
        ]);
        let labels: Vec<&str> = book.toc.iter().map(|e| e.label.as_str()).collect();
        assert_eq!(labels, ["第一章 はじめに", "第二章 の 続き"]);
    }

    #[test]
    fn toc_nesting_and_size_are_limited() {
        // Nested 100 deep, built as values since the Ion reader
        // stops short of that itself: the entries past the depth
        // limit are left out.
        let mut entry = Ion::Struct(vec![(
            F_REPRESENTATION,
            Ion::Struct(vec![(F_LABEL, Ion::Str("深い".to_string()))]),
        )]);
        for _ in 0..100 {
            entry = Ion::Struct(vec![
                (
                    F_REPRESENTATION,
                    Ion::Struct(vec![(F_LABEL, Ion::Str("深い".to_string()))]),
                ),
                (F_ENTRIES, Ion::List(vec![entry])),
            ]);
        }
        let mut toc = Vec::new();
        read_toc_entries(&[entry], 0, &HashMap::new(), &HashSet::new(), &[], &mut toc);
        assert_eq!(toc.len(), MAX_TOC_DEPTH);
        assert_eq!(toc.iter().map(|e| e.level).max(), Some(MAX_TOC_DEPTH - 1));
        // Far more entries than the limit: the first ones stay.
        let many: Vec<Vec<u8>> = (0..MAX_TOC_ENTRIES + 500)
            .map(|i| toc_entry(&format!("項{i}"), 901, Vec::new()))
            .collect();
        let book = toc_book(many);
        assert_eq!(book.toc.len(), MAX_TOC_ENTRIES);
        assert_eq!(book.toc[0].label, "項0");
    }

    #[test]
    fn the_issue_date_is_the_publication_date() {
        let mut entities = image_book_entities();
        entities.push(entity(
            883,
            T_BOOK_METADATA,
            ion_struct(&[(
                F_CATEGORISED_METADATA,
                ion_list(&[ion_struct(&[(
                    F_METADATA,
                    ion_list(&[
                        ion_struct(&[
                            (F_KEY, ion_str("issue_date")),
                            (F_VALUE, ion_str("2015-03-10")),
                        ]),
                        // Only the first is kept.
                        ion_struct(&[
                            (F_KEY, ion_str("issue_date")),
                            (F_VALUE, ion_str("2020-01-01")),
                        ]),
                    ]),
                )])]),
            )]),
        ));
        let data = container(
            &["c0", "story_c0", "content_1", "img_a", "img_b", "img_c"],
            entities,
            false,
        );
        let book = parse_kfx_book(&data).unwrap();
        assert_eq!(book.metadata.date.as_deref(), Some("2015-03-10"));
        // No date in a book without the key.
        assert_eq!(cover_book(None).metadata.date, None);
    }

    /// A fixed-layout book of two sections: one with a single
    /// image, one with two. `spreads` is whether the metadata
    /// says the book is laid out in spreads, and `direction` is
    /// the page direction symbol.
    fn spread_book(spreads: bool, direction: u64) -> Book {
        let flag = |key: &str| ion_struct(&[(F_KEY, ion_str(key)), (F_VALUE, ion_int(1))]);
        let mut flags = vec![flag("yj_fixed_layout")];
        if spreads {
            flags.push(flag("yj_double_page_spread"));
        }
        let section = |name: u64, story: u64| {
            entity(
                name,
                T_SECTION,
                ion_struct(&[
                    (F_SECTION_NAME, ion_sym(name)),
                    (
                        F_PAGE_TEMPLATES,
                        ion_list(&[ion_struct(&[(F_STORY_NAME, ion_sym(story))])]),
                    ),
                ]),
            )
        };
        let story = |name: u64, items: Vec<Vec<u8>>| {
            entity(
                name,
                T_STORYLINE,
                ion_struct(&[
                    (F_STORY_NAME, ion_sym(name)),
                    (F_CONTENT_LIST, ion_list(&items)),
                ]),
            )
        };
        let entities = vec![
            entity(
                881,
                T_BOOK_METADATA,
                ion_struct(&[(
                    F_CATEGORISED_METADATA,
                    ion_list(&[ion_struct(&[(F_METADATA, ion_list(&flags))])]),
                )]),
            ),
            entity(
                348,
                T_METADATA,
                ion_struct(&[(
                    F_READING_ORDERS,
                    ion_list(&[ion_struct(&[(
                        F_SECTIONS,
                        ion_list(&[ion_sym(852), ion_sym(858)]),
                    )])]),
                )]),
            ),
            entity(
                880,
                T_DOCUMENT_DATA,
                ion_struct(&[
                    (F_DIRECTION, ion_sym(direction)),
                    (F_WRITING_MODE, ion_sym(557)),
                ]),
            ),
            section(852, 853),
            section(858, 859),
            story(853, vec![image_item(901, 854)]),
            story(859, vec![image_item(902, 854), image_item(903, 855)]),
            resource_entity(854, "resource/rsrc1", "image/jpg"),
            resource_entity(855, "resource/rsrc2", "image/png"),
            raw_entity(856, &png_bytes(1, 2)),
            raw_entity(857, &png_bytes(3, 4)),
        ];
        let data = container(
            &[
                "c0",
                "story_c0",
                "img_a",
                "img_b",
                "resource/rsrc1",
                "resource/rsrc2",
                "c1",
                "story_c1",
            ],
            entities,
            false,
        );
        parse_kfx_book(&data).unwrap()
    }

    #[test]
    fn spread_sides_follow_the_page_direction() {
        let sides = |book: &Book| -> Vec<Option<PageSpreadSide>> {
            book.fixed_layout_pages
                .iter()
                .map(|page| page.page_spread)
                .collect()
        };
        // Right to left: a spread's first page is on the right.
        let book = spread_book(true, 375);
        assert_eq!(
            sides(&book),
            [
                None,
                Some(PageSpreadSide::Right),
                Some(PageSpreadSide::Left)
            ]
        );
        // Left to right: the other way round.
        let book = spread_book(true, 376);
        assert_eq!(
            sides(&book),
            [
                None,
                Some(PageSpreadSide::Left),
                Some(PageSpreadSide::Right)
            ]
        );
        // Without the metadata saying so, no side is set.
        let book = spread_book(false, 375);
        assert_eq!(sides(&book), [None, None, None]);
    }

    #[test]
    fn ruby_readings_become_ruby_elements() {
        let book = parse_kfx_book(&ruby_fixture()).unwrap();
        let xhtml = &book.chapters[0].xhtml;
        let link = "<a href=\"https://example.com/\">";
        // The reading over the whole range.
        assert!(
            xhtml.contains("<p><ruby>漢字<rt>かんじ</rt></ruby>を読む</p>"),
            "{xhtml}"
        );
        // A reading for each part.
        assert!(
            xhtml.contains("<p><ruby>東<rt>と</rt></ruby><ruby>京都<rt>きょうと</rt></ruby>へ</p>"),
            "{xhtml}"
        );
        // A style and a reading on the same range: the style
        // wraps the reading.
        assert!(
            xhtml.contains(
                "<p><span class=\"kfx-s857\"><ruby>漢字<rt>かんじ</rt></ruby></span>を読む</p>"
            ),
            "{xhtml}"
        );
        // A reading inside a link.
        assert!(
            xhtml.contains(&format!(
                "<p>{link}<ruby>漢字<rt>かんじ</rt></ruby>を読</a>む</p>"
            )),
            "{xhtml}"
        );
        // A link that ends inside the reading is cut around it:
        // the reading is whole, the link is on both sides.
        assert!(
            xhtml.contains(&format!(
                "<p>{link}あ</a><ruby>{link}いう</a>えお<rt>かんじ</rt></ruby>か</p>"
            )),
            "{xhtml}"
        );
        assert!(
            xhtml.contains(&format!(
                "<p><ruby>あい{link}う</a><rt>かんじ</rt></ruby>{link}えお</a>か</p>"
            )),
            "{xhtml}"
        );
        // Markup in a reading is escaped.
        assert!(
            xhtml.contains("<p><ruby>文字<rt>&lt;&amp;&gt;</rt></ruby></p>"),
            "{xhtml}"
        );
        // Unknown readings, a range past the end and a range of
        // no length leave the text as it is.
        assert!(xhtml.contains("<p>読み</p>"), "{xhtml}");
        // The readings are not text of the line.
        let text = crate::book::chapter_plain_text(&book.chapters[0]);
        assert!(text.contains("漢字を読む"), "{text}");
        assert!(!text.contains("かんじ"), "{text}");
    }

    #[test]
    fn crossing_events_always_nest() {
        // Every pair of ranges over six characters, as a link
        // and a style and a reading: the markup must stay
        // balanced and keep the text in order.
        let inline = {
            let mut inline = Inline::default();
            inline.push_text("あいうえおか");
            inline
        };
        let mark = |kind: u8| match kind {
            0 => Mark::Link("x".to_string()),
            1 => Mark::Style(1),
            _ => Mark::Ruby("r".to_string()),
        };
        for a in 0..3u8 {
            for b in 0..3u8 {
                for (s1, l1) in [(0, 3), (1, 3), (2, 4), (0, 6)] {
                    for (s2, l2) in [(0, 2), (1, 4), (2, 3), (3, 3), (5, 1)] {
                        let html = apply_events(
                            &inline,
                            vec![
                                Event {
                                    offset: s1,
                                    length: l1,
                                    mark: mark(a),
                                },
                                Event {
                                    offset: s2,
                                    length: l2,
                                    mark: mark(b),
                                },
                            ],
                        );
                        let plain = html
                            .replace("<rt>r</rt>", "")
                            .replace("<a href=\"x\">", "")
                            .replace("</a>", "")
                            .replace("<span class=\"kfx-s1\">", "")
                            .replace("</span>", "")
                            .replace("<ruby>", "")
                            .replace("</ruby>", "");
                        assert_eq!(plain, "あいうえおか", "{html}");
                        let mut depth: Vec<&str> = Vec::new();
                        let mut rest = html.as_str();
                        while let Some(at) = rest.find('<') {
                            let tag_end = rest[at..].find('>').unwrap() + at;
                            let tag = &rest[at + 1..tag_end];
                            rest = &rest[tag_end + 1..];
                            if tag == "rt" || tag == "/rt" {
                                continue;
                            }
                            if let Some(name) = tag.strip_prefix('/') {
                                assert_eq!(depth.pop(), Some(name), "{html}");
                            } else {
                                depth.push(tag.split(' ').next().unwrap());
                            }
                        }
                        assert!(depth.is_empty(), "{html}");
                    }
                }
            }
        }
    }

    #[test]
    fn many_crossing_events_stay_bounded() {
        let mut inline = Inline::default();
        inline.push_text(&"あ".repeat(2_000));
        let events: Vec<Event> = (0..20_000usize)
            .map(|i| Event {
                offset: i % 1_900,
                length: 1 + (i * 7) % 900,
                mark: match i % 3 {
                    0 => Mark::Link("x".to_string()),
                    1 => Mark::Style(1),
                    _ => Mark::Ruby("r".to_string()),
                },
            })
            .collect();
        let count = events.len();
        let html = apply_events(&inline, events);
        // The text is all there, and the markup is a few times
        // the events at most (the work is capped), not their
        // square.
        assert_eq!(html.matches('あ').count(), 2_000);
        assert!(
            html.matches("</").count() <= count * 4 + 64 + 2_000,
            "{}",
            html.len()
        );
    }

    #[test]
    fn ruby_readings_are_counted_against_the_limit() {
        let contents = HashMap::new();
        let anchors = HashMap::new();
        let targets = HashSet::new();
        let rubies = HashMap::from([(855u64, HashMap::from([(1i64, "かんじ".to_string())]))]);
        let resources = HashMap::new();
        let mut element_chapter = HashMap::new();
        let item = parse_ion(&ion_struct(&[
            (F_TYPE, ion_sym(SYM_TEXT)),
            (F_CONTENT, ion_str("漢字")),
            (F_STYLE_EVENTS, ion_list(&[ruby_event(0, 2, Some(1))])),
        ]))
        .unwrap();
        // The text takes 6 bytes and a reading 9: room for two
        // lines but not a third.
        let mut render = ChapterRender {
            contents: &contents,
            anchors: &anchors,
            targets: &targets,
            chapter_files: &[],
            rubies: &rubies,
            resource_paths: &resources,
            element_chapter: &mut element_chapter,
            chapter_index: 0,
            images: Vec::new(),
            text_bytes: 0,
            text_limit: 40,
            exceeded: false,
        };
        let mut out = String::new();
        for _ in 0..2 {
            render.item(&item, 0, &mut out);
        }
        assert!(!render.exceeded);
        assert_eq!(out.matches("<rt>").count(), 2);
        render.item(&item, 0, &mut out);
        assert!(render.exceeded);
        assert_eq!(out.matches("<rt>").count(), 2);
    }

    #[test]
    fn text_is_counted_against_the_limit_every_time_it_is_shown() {
        let contents: HashMap<u64, Vec<String>> =
            HashMap::from([(854, vec!["あいうえお".to_string()])]);
        let anchors = HashMap::new();
        let targets = HashSet::new();
        let rubies = HashMap::new();
        let resources = HashMap::new();
        let mut element_chapter = HashMap::new();
        let item = ion_struct(&[
            (F_TYPE, ion_sym(SYM_TEXT)),
            (
                F_CONTENT,
                ion_struct(&[(F_NAME, ion_sym(854)), (F_INDEX, ion_int(0))]),
            ),
        ]);
        let item = parse_ion(&item).unwrap();
        // 15 bytes a time against a limit of 40.
        let mut render = ChapterRender {
            contents: &contents,
            anchors: &anchors,
            targets: &targets,
            chapter_files: &[],
            rubies: &rubies,
            resource_paths: &resources,
            element_chapter: &mut element_chapter,
            chapter_index: 0,
            images: Vec::new(),
            text_bytes: 0,
            text_limit: 40,
            exceeded: false,
        };
        let mut out = String::new();
        for _ in 0..2 {
            render.item(&item, 0, &mut out);
        }
        assert!(!render.exceeded);
        assert_eq!(out.matches("あいうえお").count(), 2);
        render.item(&item, 0, &mut out);
        assert!(render.exceeded);
        assert_eq!(out.matches("あいうえお").count(), 2);
    }

    /// A fixed-layout book of two images in two sections, with
    /// a section with no storyline between them.
    fn fixed_layout_fixture() -> Vec<u8> {
        let mut entities = vec![
            entity(
                348,
                T_BOOK_METADATA,
                ion_struct(&[(
                    F_CATEGORISED_METADATA,
                    ion_list(&[ion_struct(&[(
                        F_METADATA,
                        ion_list(&[ion_struct(&[
                            (F_KEY, ion_str("yj_fixed_layout")),
                            (F_VALUE, ion_int(1)),
                        ])]),
                    )])]),
                )]),
            ),
            entity(
                348,
                T_METADATA,
                ion_struct(&[(
                    F_READING_ORDERS,
                    ion_list(&[ion_struct(&[(
                        F_SECTIONS,
                        ion_list(&[ion_sym(852), ion_sym(870), ion_sym(871)]),
                    )])]),
                )]),
            ),
        ];
        for (section, story, resource) in [(852, 853, 855), (871, 872, 856)] {
            entities.push(entity(
                section,
                T_SECTION,
                ion_struct(&[
                    (F_SECTION_NAME, ion_sym(section)),
                    (
                        F_PAGE_TEMPLATES,
                        ion_list(&[ion_struct(&[(F_STORY_NAME, ion_sym(story))])]),
                    ),
                ]),
            ));
            entities.push(entity(
                story,
                T_STORYLINE,
                ion_struct(&[
                    (F_STORY_NAME, ion_sym(story)),
                    (
                        F_CONTENT_LIST,
                        ion_list(&[image_item(900 + resource as i64, resource)]),
                    ),
                ]),
            ));
        }
        // Section 870 points at a storyline that is not there.
        entities.push(entity(
            870,
            T_SECTION,
            ion_struct(&[
                (F_SECTION_NAME, ion_sym(870)),
                (
                    F_PAGE_TEMPLATES,
                    ion_list(&[ion_struct(&[(F_STORY_NAME, ion_sym(879))])]),
                ),
            ]),
        ));
        entities.extend([
            resource_entity(855, "resource/rsrc1", "image/jpg"),
            resource_entity(856, "resource/rsrc2", "image/png"),
            raw_entity(859, &png_bytes(3, 4)),
            raw_entity(858, &png_bytes(1, 2)),
        ]);
        container(
            &[
                "c0",
                "story_c0",
                "content_1",
                "img_a",
                "img_b",
                "img_c",
                "resource/rsrc1",
                "resource/rsrc2",
            ],
            entities,
            false,
        )
    }

    #[test]
    fn fixed_layout_pages_follow_the_images_in_reading_order() {
        let book = parse_kfx_book(&fixed_layout_fixture()).unwrap();
        assert!(book.fixed_layout);
        // The section with no storyline leaves no chapter, and
        // the chapter numbers count the chapters that exist.
        assert_eq!(book.chapters.len(), 2);
        assert_eq!(book.chapters[1].spine_index, 1);
        let pages = &book.fixed_layout_pages;
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0].href, "kfx/resource/rsrc1.jpg");
        assert_eq!((pages[0].width, pages[0].height), (Some(1), Some(2)));
        assert_eq!(pages[0].chapter_index, Some(0));
        assert_eq!(pages[1].href, "kfx/resource/rsrc2.png");
        assert_eq!((pages[1].width, pages[1].height), (Some(3), Some(4)));
        assert_eq!(pages[1].chapter_index, Some(1));
        assert_eq!(
            pages[1].image.as_ref().map(|i| i.media_type.as_str()),
            Some("image/png")
        );
        assert!(book.image(&pages[1].href).is_some());
    }

    /// Print Replica: the embedded PDF is found through the
    /// same name-to-symbol pairing as an image, and a
    /// resource that is only an image next to it stays out.
    #[cfg(feature = "pdf")]
    #[test]
    fn print_replica_pdf_is_found_by_location_symbol() {
        let pdf = b"%PDF-1.4\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>\nendobj\n4 0 obj\n<< /Length 31 >>\nstream\nBT 72 720 Td (Hello) Tj ET\nendstream\nendobj\ntrailer\n<< /Root 1 0 R >>\n%%EOF\n";
        let entities = vec![
            entity(
                348,
                T_BOOK_METADATA,
                ion_struct(&[(
                    F_CATEGORISED_METADATA,
                    ion_list(&[ion_struct(&[(
                        F_METADATA,
                        ion_list(&[ion_struct(&[
                            (F_KEY, ion_str("title")),
                            (F_VALUE, ion_str("複製本")),
                        ])]),
                    )])]),
                )]),
            ),
            resource_entity(853, "resource/rsrc1", "application/pdf"),
            resource_entity(854, "resource/rsrc2", "image/png"),
            // The PDF's raw media comes after the image's.
            raw_entity(856, &png_bytes(1, 2)),
            raw_entity(855, pdf),
        ];
        let bytes = container(
            &["name_pdf", "name_png", "resource/rsrc1", "resource/rsrc2"],
            entities,
            false,
        );
        let book = parse_kfx_book(&bytes).unwrap();
        assert!(book.fixed_layout);
        assert_eq!(book.title, "複製本");
        assert!(!book.chapters.is_empty());
    }

    /// 中の PDF の字の位置は、開くときの指定に従う。
    #[cfg(feature = "pdf")]
    #[test]
    fn print_replica_takes_the_choice_about_text_positions() {
        let pdf = b"%PDF-1.4\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 400] /Resources << /XObject << /Im 5 0 R >> >> /Contents 4 0 R >>\nendobj\n4 0 obj\n<< /Length 66 >>\nstream\nq 200 0 0 400 0 0 cm /Im Do Q BT /F1 10 Tf 20 300 Td (Hello) Tj ET\nendstream\nendobj\n5 0 obj\n<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length 1 >>\nstream\n0\nendstream\nendobj\ntrailer\n<< /Root 1 0 R >>\n%%EOF\n";
        let bytes = container(
            &["name_pdf", "name_png", "resource/rsrc1", "resource/rsrc2"],
            vec![
                resource_entity(853, "resource/rsrc1", "application/pdf"),
                resource_entity(854, "resource/rsrc2", "image/png"),
                raw_entity(856, &png_bytes(1, 2)),
                raw_entity(855, pdf),
            ],
            false,
        );
        let open = |positions| {
            super::parse_kfx_book(&bytes, positions)
                .unwrap()
                .into_book()
        };
        let (on, off) = (open(true), open(false));
        assert!(on.fixed_layout_pages[0].has_text_positions());
        assert!(!off.fixed_layout_pages[0].has_text_positions());
        assert_eq!(on.chapters[0].xhtml, off.chapters[0].xhtml);
    }

    /// 中の PDF の JPEG は、Exif の向きで回らない。
    #[cfg(feature = "pdf")]
    #[test]
    fn print_replica_picture_is_not_turned_by_its_exif() {
        let pdf = crate::pdf::upright::tests::turned_pdf();
        let bytes = container(
            &["name_pdf", "name_png", "resource/rsrc1", "resource/rsrc2"],
            vec![
                resource_entity(853, "resource/rsrc1", "application/pdf"),
                resource_entity(854, "resource/rsrc2", "image/png"),
                raw_entity(856, &png_bytes(1, 2)),
                raw_entity(855, &pdf),
            ],
            false,
        );
        let book = super::parse_kfx_book(&bytes, true).unwrap().into_book();
        let stored = book
            .image(&book.fixed_layout_pages[0].image.as_ref().unwrap().href)
            .unwrap();
        assert_eq!(
            crate::layout::raster_size(&stored, true).unwrap(),
            (16, 8, image::metadata::Orientation::NoTransforms)
        );
        assert!(book.fixed_layout_pages[0].has_text_positions());
    }

    /// Print Replica は、候補のうちいちばん長い PDF を、本の組み立てのあとで 1 回だけ読んで
    /// 使う。ファイルから開く道（範囲を読む）とバイト列から開く道で、同じ本になること。
    /// 短い候補は PDF として読めない中身にしてあり、取り違えれば失敗する。
    #[cfg(feature = "pdf")]
    #[test]
    fn print_replica_reads_the_longest_pdf_the_same_from_a_file_and_from_bytes() {
        let body = "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>\nendobj\n4 0 obj\n<< /Length 31 >>\nstream\nBT 72 720 Td (Hello) Tj ET\nendstream\nendobj\n";
        let long_pdf = format!("%PDF-1.4\n{body}trailer\n<< /Root 1 0 R >>\n%%EOF\n");
        let short_junk = b"%PDF-1.4\nnot a document";
        let entities = vec![
            entity(
                348,
                T_BOOK_METADATA,
                ion_struct(&[(
                    F_CATEGORISED_METADATA,
                    ion_list(&[ion_struct(&[(
                        F_METADATA,
                        ion_list(&[ion_struct(&[
                            (F_KEY, ion_str("title")),
                            (F_VALUE, ion_str("複製本")),
                        ])]),
                    )])]),
                )]),
            ),
            resource_entity(853, "resource/rsrc1", "application/pdf"),
            resource_entity(854, "resource/rsrc2", "application/pdf"),
            raw_entity(854, short_junk),
            raw_entity(855, long_pdf.as_bytes()),
        ];
        let bytes = container(
            &[
                "name_short",
                "name_long",
                "resource/rsrc1",
                "resource/rsrc2",
            ],
            entities,
            false,
        );
        let from_bytes = parse_kfx_book(&bytes).unwrap();
        let dir = TempDir::new("kumihan-kfx-pdf");
        let path = dir.0.join("replica.kfx");
        std::fs::write(&path, &bytes).unwrap();
        let from_file = open_kfx(&path, true).unwrap().into_book();
        for book in [&from_bytes, &from_file] {
            assert!(book.fixed_layout);
            assert_eq!(book.title, "複製本");
            assert!(!book.chapters.is_empty());
        }
        assert_eq!(from_file.chapters.len(), from_bytes.chapters.len());
    }

    #[test]
    fn image_keys_survive_odd_locations() {
        assert_eq!(
            image_path("resource/a-b_c.1", 7, "png"),
            "kfx/resource/a-b_c.1.png"
        );
        for odd in [
            "",
            "resource/../x",
            "/abs",
            "a%20b",
            "a b",
            "a//b",
            "résumé",
            "./x",
        ] {
            assert_eq!(image_path(odd, 7, "png"), "kfx/resource/r7.png", "{odd:?}");
        }
        assert_eq!(sniffed_image_extension(&png_bytes(1, 1)), "png");
        assert_eq!(sniffed_image_extension(&[0xff, 0xd8, 0xff, 0xe0]), "jpg");
        assert_eq!(sniffed_image_extension(b"GIF89a"), "gif");
        assert_eq!(sniffed_image_extension(b"RIFF\0\0\0\0WEBPVP8 "), "webp");
        assert_eq!(sniffed_image_extension(b"junk"), "bin");
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_kfx_book(b"not a book").is_err());
        assert!(parse_kfx_book(&[]).is_err());
        let mut broken = fixture(false);
        broken.truncate(broken.len() / 2);
        assert!(parse_kfx_book(&broken).is_err());
    }

    /// 壊した KFX を開いても、panic せずにエラーか本になる。`parse_kfx_book` は panic を
    /// `Error::Panicked` にして返すので、それを検出する（ヘッダーの位置や長さが負の値だと、
    /// 範囲の検査をすり抜けて切り出しで落ちていた）。
    #[test]
    fn mutated_kfx_is_never_a_panic() {
        let seeds = [
            fixture(false),
            image_fixture(),
            fixed_layout_fixture(),
            mixed_text_fixture(),
            ruby_fixture(),
            link_fixture(),
        ];
        let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for round in 0..20_000usize {
            let mut data = seeds[round % seeds.len()].clone();
            for _ in 0..1 + (next() % 6) {
                let at = (next() as usize) % data.len();
                match next() % 5 {
                    0 => data[at] = next() as u8,
                    1 => data[at] ^= 1 << (next() % 8),
                    2 => {
                        let len = (next() % 64) as usize;
                        data.drain(at..(at + len).min(data.len()));
                        if data.is_empty() {
                            data.push(0);
                        }
                    }
                    3 => {
                        let byte = next() as u8;
                        for _ in 0..next() % 16 {
                            data.insert(at, byte);
                        }
                    }
                    _ => {
                        let at = at.min(data.len().saturating_sub(4));
                        let value =
                            [0u32, 0xffff_ffff, 0x7fff_ffff, 1 << 24][(next() % 4) as usize];
                        data[at..at + 4].copy_from_slice(&value.to_le_bytes());
                    }
                }
            }
            if let Err(error) = parse_kfx_book(&data) {
                assert_ne!(
                    error.kind(),
                    crate::ErrorKind::Panicked,
                    "round {round}: {error}"
                );
            }
        }
    }

    #[test]
    fn a_kfx_book_is_stopped() {
        let bytes = fixture(false);
        crate::open_cancel_tests::looks("Kfx", |options| {
            options
                .open_bytes(&bytes, crate::formats::Format::Kfx)
                .map(|_| ())
        });
    }
}
