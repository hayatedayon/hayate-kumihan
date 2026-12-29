//! MOBI / AZW3 (KF8) reading, DRM-free books only.
//!
//! Implemented from the format structure (PalmDB container,
//! PalmDOC/MOBI headers, EXTH metadata, PalmDOC LZ77 and
//! HUFF/CDIC compression, INDX indexes) without an external
//! MOBI crate: the available crates either lack KF8
//! skeleton/fragment reconstruction or pull in a large
//! dependency tree, and this core keeps its own security caps
//! and panic-free parsing on untrusted input.
//!
//! Everything converts into the same [`Book`] shape (chapters
//! of XHTML), so layout/search/CFI work unchanged.
//! DRM-encrypted books are rejected with a clear error; no
//! decryption is attempted.

use crate::book::Warnings;
use crate::book::{BookParts, ChapterPart};
use crate::book::{
    BookWarningKind, Cover, Error, Metadata, PageProgressionDirection, Result, TocEntry,
};
use crate::formats::escape_html;
use crate::location::CharOffset;
use std::borrow::Cow;
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;

pub(crate) const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_RECORDS: usize = 100_000;
const MAX_TEXT_BYTES: usize = 256 * 1024 * 1024;
const MAX_CHAPTERS: usize = 5_000;
const MAX_IMAGE_BYTES: usize = 64 * 1024 * 1024;
const MAX_TOTAL_IMAGE_BYTES: usize = 768 * 1024 * 1024;
const MAX_CSS_BYTES: usize = 16 * 1024 * 1024;
const MAX_INDX_ENTRIES: usize = 100_000;
/// The most rows of a tag table: a tag number is one byte.
const MAX_TAGX_ROWS: usize = 256;
/// The most tag values all the entries of an index hold together: 32 for each
/// of [`MAX_INDX_ENTRIES`], where an entry of a book has a few.
const MAX_INDX_VALUES: usize = 32 * MAX_INDX_ENTRIES;
const MAX_FONT_BYTES: usize = 64 * 1024 * 1024;
const MAX_TOTAL_FONT_BYTES: usize = 256 * 1024 * 1024;
const NULL_INDEX: u32 = 0xFFFF_FFFF;

fn be_u16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?))
}
fn be_u32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// The number of records the PalmDB header at the start of `head` declares.
fn record_count(head: &[u8]) -> Result<usize> {
    if head.len() < 78 || &head[60..68] != b"BOOKMOBI" {
        return Err(Error::missing("BOOKMOBI PalmDB header"));
    }
    let count = be_u16(head, 76).unwrap_or(0) as usize;
    if count == 0 || count > MAX_RECORDS {
        return Err(Error::limit_exceeded("mobi record count"));
    }
    Ok(count)
}

/// The byte range of each record of a record table (8 bytes a record) in a
/// file of `len` bytes.
fn record_ranges(table: &[u8], len: usize) -> Result<Vec<(usize, usize)>> {
    let offsets: Vec<usize> = table
        .as_chunks::<8>()
        .0
        .iter()
        .map(|row| be_u32(row, 0).unwrap_or(0) as usize)
        .collect();
    let mut records = Vec::with_capacity(offsets.len());
    for (i, &start) in offsets.iter().enumerate() {
        let end = offsets.get(i + 1).copied().unwrap_or(len);
        if start > len || end < start || end > len {
            return Err(Error::missing("mobi record range"));
        }
        records.push((start, end));
    }
    Ok(records)
}

/// PalmDB record table: record byte ranges in file order.
struct PalmDb<'a> {
    bytes: &'a [u8],
    records: Vec<(usize, usize)>,
}

impl<'a> PalmDb<'a> {
    fn parse(bytes: &'a [u8]) -> Result<Self> {
        let count = record_count(bytes)?;
        let table_end = 78 + count * 8;
        if table_end > bytes.len() {
            return Err(Error::missing("mobi record table"));
        }
        let records = record_ranges(&bytes[78..table_end], bytes.len())?;
        Ok(Self { bytes, records })
    }

    fn record(&self, index: usize) -> Option<&'a [u8]> {
        let &(start, end) = self.records.get(index)?;
        self.bytes.get(start..end)
    }

    /// [`parse_indx`] に渡す、レコードの引き方。
    fn borrowed(&self) -> impl FnMut(usize) -> Option<Cow<'a, [u8]>> + '_ {
        |index| self.record(index).map(Cow::Borrowed)
    }
}

/// PalmDOC + MOBI + EXTH headers from a record-0-like record
/// (the file's first record, or the KF8 section header record
/// in a dual MOBI6+KF8 file). Field offsets are relative to
/// the MOBI header start (byte 16 of the record).
#[derive(Default)]
struct Header {
    compression: u16,
    text_length: usize,
    record_count: usize,
    encryption: u16,
    encoding: u32,
    version: u32,
    first_image: Option<usize>,
    huff_offset: Option<usize>,
    huff_count: usize,
    extra_flags: u32,
    ncx_index: Option<usize>,
    fragment_index: Option<usize>,
    skeleton_index: Option<usize>,
    fdst_index: Option<usize>,
    full_name: String,
    exth: Vec<(u32, Vec<u8>)>,
}

impl Header {
    fn parse(record: &[u8]) -> Result<Self> {
        if record.len() < 16 + 232 || &record[16..20] != b"MOBI" {
            return Err(Error::missing("MOBI header"));
        }
        let m = &record[16..];
        let header_len = be_u32(m, 4).unwrap_or(0) as usize;
        if !(232..=4096).contains(&header_len) || 16 + header_len > record.len() {
            return Err(Error::missing("MOBI header length"));
        }
        let opt_index = |at: usize| match be_u32(m, at) {
            Some(v) if v != NULL_INDEX && v != 0 => Some(v as usize),
            _ => None,
        };
        let mut header = Header {
            compression: be_u16(record, 0).unwrap_or(0),
            text_length: be_u32(record, 4).unwrap_or(0) as usize,
            record_count: be_u16(record, 8).unwrap_or(0) as usize,
            encryption: be_u16(record, 12).unwrap_or(0),
            encoding: be_u32(m, 12).unwrap_or(65001),
            version: be_u32(m, 20).unwrap_or(0),
            first_image: opt_index(92),
            huff_offset: opt_index(96),
            huff_count: be_u32(m, 100).unwrap_or(0) as usize,
            extra_flags: be_u32(m, 224).unwrap_or(0),
            ncx_index: opt_index(228),
            fragment_index: if header_len >= 236 {
                opt_index(232)
            } else {
                None
            },
            skeleton_index: if header_len >= 240 {
                opt_index(236)
            } else {
                None
            },
            // FDST record number lives at 176 in KF8 headers
            // (the same slot is first/last content record in
            // MOBI6, so only read it for version >= 8).
            fdst_index: None,
            full_name: String::new(),
            exth: Vec::new(),
        };
        if header.version >= 8 {
            header.fdst_index = opt_index(176);
        }
        let name_offset = be_u32(m, 68).unwrap_or(0) as usize;
        let name_length = be_u32(m, 72).unwrap_or(0) as usize;
        if name_length > 0 && name_length <= 4096 {
            if let Some(raw) = record.get(name_offset..name_offset + name_length) {
                header.full_name = decode_text(raw, header.encoding);
            }
        }
        // EXTH follows the MOBI header when flag bit 0x40 is set.
        let exth_flags = be_u32(m, 112).unwrap_or(0);
        if exth_flags & 0x40 != 0 {
            let at = 16 + header_len;
            if record.get(at..at + 4) == Some(b"EXTH".as_slice()) {
                let total = be_u32(record, at + 4).unwrap_or(0) as usize;
                let count = be_u32(record, at + 8).unwrap_or(0) as usize;
                if total >= 12 && count <= 10_000 {
                    let mut pos = at + 12;
                    let end = (at + total).min(record.len());
                    for _ in 0..count {
                        let (Some(kind), Some(len)) =
                            (be_u32(record, pos), be_u32(record, pos + 4))
                        else {
                            break;
                        };
                        let len = len as usize;
                        if len < 8 || pos + len > end {
                            break;
                        }
                        header
                            .exth
                            .push((kind, record[pos + 8..pos + len].to_vec()));
                        // The length field covers the 4-byte
                        // alignment padding.
                        pos += len;
                    }
                }
            }
        }
        Ok(header)
    }

    fn exth_first(&self, kind: u32) -> Option<&[u8]> {
        self.exth
            .iter()
            .find(|(k, _)| *k == kind)
            .map(|(_, v)| v.as_slice())
    }
    fn exth_all(&self, kind: u32) -> Vec<&[u8]> {
        self.exth
            .iter()
            .filter(|(k, _)| *k == kind)
            .map(|(_, v)| v.as_slice())
            .collect()
    }
    fn exth_u32(&self, kind: u32) -> Option<u32> {
        be_u32(self.exth_first(kind)?, 0)
    }
    fn exth_text(&self, kind: u32) -> Option<String> {
        let raw = self.exth_first(kind)?;
        let text = decode_text(raw, self.encoding);
        let text = text.trim_end_matches('\0').trim().to_string();
        (!text.is_empty()).then_some(text)
    }
}

fn decode_text(raw: &[u8], encoding: u32) -> String {
    if encoding == 1252 {
        encoding_rs::WINDOWS_1252.decode(raw).0.into_owned()
    } else {
        String::from_utf8_lossy(raw).into_owned()
    }
}

/// Strip per-record trailing data (multibyte tail + TBS
/// entries) described by the MOBI extra-data flags.
fn strip_trailing(mut data: &[u8], flags: u32) -> &[u8] {
    let mut test = flags >> 1;
    while test != 0 {
        if test & 1 != 0 {
            // 末尾の項目の大きさは、末尾から後ろ向きに読む可変長の整数で、
            // 先頭のバイトだけ上位ビットが立つ。その手前の本文のバイトにも上位ビットが立つので、
            // 末尾から見て最初に上位ビットが立つバイトで止める（最大 4 バイト）。
            let mut size = 0usize;
            let mut shift = 0;
            let mut at = data.len();
            let mut found = false;
            while at > 0 && shift < 28 {
                at -= 1;
                size |= ((data[at] & 0x7F) as usize) << shift;
                shift += 7;
                if data[at] & 0x80 != 0 {
                    found = true;
                    break;
                }
            }
            if !found || size > data.len() {
                return data;
            }
            data = &data[..data.len() - size];
        }
        test >>= 1;
    }
    if flags & 1 != 0 && !data.is_empty() {
        let extra = (data[data.len() - 1] & 0x03) as usize + 1;
        if extra <= data.len() {
            data = &data[..data.len() - extra];
        }
    }
    data
}

/// PalmDOC LZ77 decompression with an output cap.
pub(crate) fn palmdoc_decompress(data: &[u8], cap: usize) -> Result<Vec<u8>> {
    let mut out: Vec<u8> = Vec::new();
    let mut i = 0;
    while i < data.len() {
        let c = data[i];
        i += 1;
        match c {
            0 => out.push(0),
            1..=8 => {
                let n = c as usize;
                let Some(literal) = data.get(i..i + n) else {
                    return Err(Error::missing("palmdoc literal run"));
                };
                out.extend_from_slice(literal);
                i += n;
            }
            9..=0x7F => out.push(c),
            0x80..=0xBF => {
                let Some(&next) = data.get(i) else {
                    return Err(Error::missing("palmdoc back-reference"));
                };
                i += 1;
                let v = ((c as usize) << 8) | next as usize;
                let distance = (v >> 3) & 0x7FF;
                let length = (v & 7) + 3;
                if distance == 0 || distance > out.len() {
                    return Err(Error::missing("palmdoc back-reference distance"));
                }
                for _ in 0..length {
                    let at = out.len() - distance;
                    let b = out[at];
                    out.push(b);
                }
            }
            _ => {
                out.push(b' ');
                out.push(c ^ 0x80);
            }
        }
        if out.len() > cap {
            return Err(Error::limit_exceeded("mobi text size"));
        }
    }
    Ok(out)
}

/// HUFF/CDIC decompressor. The HUFF record holds the code
/// dictionary; CDIC records hold dictionary phrases, some of
/// which are themselves compressed (expanded lazily, with a
/// recursion depth cap).
struct Huff {
    /// Per leading byte: (code length, terminal, max code).
    dict1: [(u32, bool, u32); 256],
    /// 長さごとの最小の符号（左に詰めた値）。表の値が大きいときも切り捨てず、64 ビットで比べる。
    min_codes: [u64; 32],
    max_codes: [u32; 32],
    phrases: Vec<(bool, Vec<u8>)>,
}

impl Huff {
    fn parse(records: &[&[u8]]) -> Result<Self> {
        let huff = records.first().ok_or(Error::missing("HUFF record"))?;
        if huff.len() < 16 || &huff[0..4] != b"HUFF" {
            return Err(Error::missing("HUFF record"));
        }
        let dict1_at = be_u32(huff, 8).unwrap_or(0) as usize;
        let minmax_at = be_u32(huff, 12).unwrap_or(0) as usize;
        let mut dict1 = [(0u32, false, 0u32); 256];
        for (i, entry) in dict1.iter_mut().enumerate() {
            let v = be_u32(huff, dict1_at + i * 4).ok_or(Error::missing("HUFF dictionary"))?;
            let code_len = v & 0x1F;
            if code_len == 0 || code_len > 31 {
                return Err(Error::missing("HUFF code length"));
            }
            let term = v & 0x80 != 0;
            let max_code = (((v >> 8) as u64 + 1) << (32 - code_len)) - 1;
            *entry = (code_len, term, max_code.min(0xFFFF_FFFF) as u32);
        }
        let mut min_codes = [0u64; 32];
        let mut max_codes = [0u32; 32];
        for i in 0..32 {
            let len = (i + 1) as u32;
            let min_v = be_u32(huff, minmax_at + i * 8).ok_or(Error::missing("HUFF min/max"))?;
            let max_v =
                be_u32(huff, minmax_at + i * 8 + 4).ok_or(Error::missing("HUFF min/max"))?;
            min_codes[i] = (min_v as u64) << (32 - len);
            max_codes[i] = if len >= 32 {
                0xFFFF_FFFF
            } else {
                ((((max_v as u64) + 1) << (32 - len)) - 1).min(0xFFFF_FFFF) as u32
            };
        }
        let mut phrases: Vec<(bool, Vec<u8>)> = Vec::new();
        for cdic in &records[1..] {
            if cdic.len() < 16 || &cdic[0..4] != b"CDIC" {
                return Err(Error::missing("CDIC record"));
            }
            let num_phrases = be_u32(cdic, 8).unwrap_or(0) as usize;
            let max_bits = be_u32(cdic, 12).unwrap_or(0);
            if max_bits > 24 {
                return Err(Error::limit_exceeded("CDIC phrase count"));
            }
            let available = (1usize << max_bits).min(num_phrases.saturating_sub(phrases.len()));
            if phrases.len() + available > 1_000_000 {
                return Err(Error::limit_exceeded("CDIC phrase count"));
            }
            for j in 0..available {
                // フレーズの位置は、16 バイトのヘッダの後ろからの相対（表そのものもヘッダの後ろにある）。
                let offset = 16
                    + be_u16(cdic, 16 + j * 2).ok_or(Error::missing("CDIC offset table"))? as usize;
                let head = be_u16(cdic, offset).ok_or(Error::missing("CDIC phrase"))?;
                let compressed = head & 0x8000 == 0;
                let len = (head & 0x7FFF) as usize;
                let slice = cdic
                    .get(offset + 2..offset + 2 + len)
                    .ok_or(Error::missing("CDIC phrase"))?;
                phrases.push((compressed, slice.to_vec()));
            }
        }
        Ok(Self {
            dict1,
            min_codes,
            max_codes,
            phrases,
        })
    }

    fn decompress(&mut self, data: &[u8], cap: usize) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        self.decompress_into(data, &mut out, cap, 0)?;
        Ok(out)
    }

    fn decompress_into(
        &mut self,
        data: &[u8],
        out: &mut Vec<u8>,
        cap: usize,
        depth: usize,
    ) -> Result<()> {
        if depth > 32 {
            return Err(Error::limit_exceeded("HUFF phrase recursion"));
        }
        let total_bits = data.len() * 8;
        let mut bit = 0usize;
        while bit < total_bits {
            // 32-bit window starting at `bit`, zero padded.
            let byte = bit / 8;
            let shift = bit % 8;
            let mut window = [0u8; 5];
            for (k, slot) in window.iter_mut().enumerate() {
                *slot = data.get(byte + k).copied().unwrap_or(0);
            }
            let code = if shift == 0 {
                u32::from_be_bytes(window[0..4].try_into().unwrap())
            } else {
                // 5 バイト（40 ビット）のうち、`shift` ビット目から 32 ビットを取る。
                let wide = u64::from_be_bytes([
                    0, 0, 0, window[0], window[1], window[2], window[3], window[4],
                ]);
                (wide >> (8 - shift)) as u32
            };
            let (mut code_len, term, mut max_code) = self.dict1[(code >> 24) as usize];
            if !term {
                while code_len < 32 && u64::from(code) < self.min_codes[(code_len - 1) as usize] {
                    code_len += 1;
                }
                if code_len > 31 {
                    return Err(Error::missing("HUFF code"));
                }
                max_code = self.max_codes[(code_len - 1) as usize];
            }
            // 終わりの符号は、データの終わりに届く（またはそれを越える）ものを、詰め物として捨てる。
            // 捨てないと、詰めたビットを符号として読んで、でたらめな語句を出す。
            if bit + code_len as usize >= total_bits {
                break;
            }
            if code > max_code {
                return Err(Error::missing("HUFF code"));
            }
            let index = ((max_code - code) >> (32 - code_len)) as usize;
            let (compressed, phrase) = self
                .phrases
                .get(index)
                .cloned()
                .ok_or(Error::missing("HUFF phrase index"))?;
            if compressed {
                let mut expanded = Vec::new();
                self.decompress_into(&phrase, &mut expanded, cap, depth + 1)?;
                if expanded.len() > cap {
                    return Err(Error::limit_exceeded("mobi text size"));
                }
                self.phrases[index] = (false, expanded.clone());
                out.extend_from_slice(&expanded);
            } else {
                out.extend_from_slice(&phrase);
            }
            if out.len() > cap {
                return Err(Error::limit_exceeded("mobi text size"));
            }
            bit += code_len as usize;
        }
        Ok(())
    }
}

/// FDST の流れの数の上限。固定レイアウトの KF8 は、ページごとに流れ（SVG のページなど）を持つので、
/// 流れの数はページ数に比例して増える。流れの合計の大きさは `MAX_TEXT_BYTES` が抑えるので、
/// 数を増やしてもメモリの上限は変わらない。
const MAX_FDST_FLOWS: usize = 4096;

/// KF8 の FDST（本文の流れの表）の、流れごとの (始まり, 終わり)（本文の中のバイト位置）。
/// 表が無い・壊れている・流れの数が 1〜`MAX_FDST_FLOWS` の外のときは `None`。値は信用せず、
/// 使う側が本文の大きさで切る。
fn fdst_flows(db: &PalmDb, base: usize, header: &Header) -> Option<Vec<(usize, usize)>> {
    let record = db.record(base + header.fdst_index?)?;
    if record.len() < 12 || &record[0..4] != b"FDST" {
        return None;
    }
    let flows = be_u32(record, 8)? as usize;
    if !(1..=MAX_FDST_FLOWS).contains(&flows) || record.len() < 12 + flows * 8 {
        return None;
    }
    (0..flows)
        .map(|i| {
            Some((
                be_u32(record, 12 + i * 8)? as usize,
                be_u32(record, 16 + i * 8)? as usize,
            ))
        })
        .collect()
}

/// Decompress the text flow of one section (records
/// `base+1 ..= base+record_count`).
///
/// KF8 は、PalmDOC ヘッダの本文の長さが最初の流れ（HTML）の長さだけで、後ろの流れ（CSS・SVG の
/// ページ）がその先にある。そのため KF8 は、FDST の流れの終わりまでを本文にする
/// （FDST の値は信用せず、`MAX_TEXT_BYTES` と復号の上限で抑える）。
/// MOBI 6 と、二重の本の MOBI 6 の側は、本文の長さで切る。
fn section_text(db: &PalmDb, base: usize, header: &Header) -> Result<Vec<u8>> {
    if header.text_length > MAX_TEXT_BYTES {
        return Err(Error::limit_exceeded("mobi text size"));
    }
    let text_end = if header.version >= 8 {
        fdst_flows(db, base, header)
            .and_then(|flows| flows.iter().map(|&(_, end)| end).max())
            .map_or(header.text_length, |end| {
                end.min(MAX_TEXT_BYTES).max(header.text_length)
            })
    } else {
        header.text_length
    };
    if header.record_count > MAX_RECORDS {
        return Err(Error::limit_exceeded("mobi text record count"));
    }
    let mut huff = if header.compression == 17480 {
        let start = base + header.huff_offset.ok_or(Error::missing("HUFF record"))?;
        if header.huff_count == 0 || header.huff_count > 10_000 {
            return Err(Error::limit_exceeded("HUFF record count"));
        }
        let mut records = Vec::with_capacity(header.huff_count);
        for i in 0..header.huff_count {
            records.push(db.record(start + i).ok_or(Error::missing("HUFF record"))?);
        }
        Some(Huff::parse(&records)?)
    } else {
        None
    };
    let cap = text_end.max(4096);
    // 確保は本文の長さまでにして、FDST が大きい値を言っても、先に大きく確保しない。
    let mut out: Vec<u8> = Vec::with_capacity(header.text_length.min(MAX_TEXT_BYTES));
    for i in 1..=header.record_count {
        crate::cancel::check()?;
        let raw = db
            .record(base + i)
            .ok_or(Error::missing("mobi text record"))?;
        let data = strip_trailing(raw, header.extra_flags);
        let remaining = cap.saturating_sub(out.len());
        let chunk = match header.compression {
            1 => data.to_vec(),
            2 => palmdoc_decompress(data, remaining)?,
            17480 => huff
                .as_mut()
                .expect("huff parsed above")
                .decompress(data, remaining)?,
            _ => return Err(Error::unsupported("unknown MOBI compression")),
        };
        out.extend_from_slice(&chunk);
        if out.len() > MAX_TEXT_BYTES {
            return Err(Error::limit_exceeded("mobi text size"));
        }
    }
    if text_end > 0 && out.len() > text_end {
        out.truncate(text_end);
    }
    Ok(out)
}

/// One INDX entry: label bytes plus tag values by tag number.
struct IndxEntry {
    label: Vec<u8>,
    tags: HashMap<u8, Vec<u32>>,
}

impl IndxEntry {
    fn tag(&self, number: u8) -> Option<&[u32]> {
        self.tags.get(&number).map(|v| v.as_slice())
    }
}

/// Read an inverted VWI (high bit set on the last byte).
fn read_vwi_inv(data: &[u8], pos: &mut usize) -> Option<u32> {
    let mut value: u64 = 0;
    for _ in 0..5 {
        let b = *data.get(*pos)?;
        *pos += 1;
        value = (value << 7) | (b & 0x7F) as u64;
        if b & 0x80 != 0 {
            return u32::try_from(value).ok();
        }
    }
    None
}

fn mask_shift(mask: u8) -> u32 {
    match mask {
        1 => 0,
        2 => 1,
        3 => 0,
        4 => 2,
        8 => 3,
        12 => 2,
        16 => 4,
        32 => 5,
        48 => 4,
        64 => 6,
        128 => 7,
        192 => 6,
        _ => 0,
    }
}

/// 索引の項目と、項目の名前の字の列のレコード。
type Index = (Vec<IndxEntry>, Vec<Vec<u8>>);

/// Parse an INDX index (primary record + data records).
/// Returns entries and the CNCX records that follow the index
/// (label strings), when the header declares any.
fn parse_indx<'r>(
    records: impl FnMut(usize) -> Option<Cow<'r, [u8]>>,
    primary: usize,
) -> Result<Index> {
    // 上限が無いので、超えることは無い。
    parse_indx_within(records, primary, usize::MAX)?.ok_or(Error::limit_exceeded("CNCX size"))
}

/// [`parse_indx`] の、CNCX のレコードの合計を `max_cncx` バイトまで持つ形。超える
/// 索引は `None`。
fn parse_indx_within<'r>(
    mut records: impl FnMut(usize) -> Option<Cow<'r, [u8]>>,
    primary: usize,
    max_cncx: usize,
) -> Result<Option<Index>> {
    let head = records(primary).ok_or(Error::missing("INDX record"))?;
    let head: &[u8] = &head;
    if head.len() < 192 || &head[0..4] != b"INDX" {
        return Err(Error::missing("INDX record"));
    }
    let data_records = be_u32(head, 24).unwrap_or(0) as usize;
    let total_entries = be_u32(head, 36).unwrap_or(0) as usize;
    let cncx_count = be_u32(head, 52).unwrap_or(0) as usize;
    let tagx_at = be_u32(head, 180).unwrap_or(192) as usize;
    if data_records > 10_000 || total_entries > MAX_INDX_ENTRIES || cncx_count > 1_000 {
        return Err(Error::limit_exceeded("INDX size"));
    }
    // TAGX section in the primary record.
    if head.get(tagx_at..tagx_at + 4) != Some(b"TAGX".as_slice()) {
        return Err(Error::missing("INDX TAGX section"));
    }
    let tagx_len = be_u32(head, tagx_at + 4).unwrap_or(0) as usize;
    let control_bytes = be_u32(head, tagx_at + 8).unwrap_or(1) as usize;
    if control_bytes == 0 || control_bytes > 4 || tagx_len < 12 || tagx_at + tagx_len > head.len() {
        return Err(Error::missing("INDX TAGX section"));
    }
    // (tag number, values per entry, mask) grouped by control byte.
    if (tagx_len - 12) / 4 > MAX_TAGX_ROWS {
        return Err(Error::limit_exceeded("INDX tag table"));
    }
    let mut groups: Vec<Vec<(u8, u8, u8)>> = vec![Vec::new()];
    let mut pos = tagx_at + 12;
    while pos + 4 <= tagx_at + tagx_len {
        let (number, vpe, mask, end) = (head[pos], head[pos + 1], head[pos + 2], head[pos + 3]);
        pos += 4;
        if end == 1 {
            if groups.len() < control_bytes {
                groups.push(Vec::new());
            } else {
                break;
            }
        } else if vpe > 0 {
            groups
                .last_mut()
                .expect("group exists")
                .push((number, vpe, mask));
        }
    }
    let mut entries = Vec::with_capacity(total_entries.min(MAX_INDX_ENTRIES));
    let mut held = 0usize;
    for r in 0..data_records {
        crate::cancel::check()?;
        let record = records(primary + 1 + r).ok_or(Error::missing("INDX data record"))?;
        let record: &[u8] = &record;
        if record.len() < 192 || &record[0..4] != b"INDX" {
            return Err(Error::missing("INDX data record"));
        }
        let idxt_at = be_u32(record, 20).unwrap_or(0) as usize;
        let count = be_u32(record, 24).unwrap_or(0) as usize;
        if count > MAX_INDX_ENTRIES || record.get(idxt_at..idxt_at + 4) != Some(b"IDXT".as_slice())
        {
            return Err(Error::missing("INDX IDXT section"));
        }
        // 項目が読んだバイトの和。普通の索引は項目が重ならないので、レコードに収まる。
        let mut read = 0usize;
        for i in 0..count {
            crate::cancel::check()?;
            let offset = be_u16(record, idxt_at + 4 + i * 2)
                .ok_or(Error::missing("INDX entry offset"))? as usize;
            let label_len = *record.get(offset).ok_or(Error::missing("INDX entry"))? as usize;
            let label = record
                .get(offset + 1..offset + 1 + label_len)
                .ok_or(Error::missing("INDX entry label"))?
                .to_vec();
            let mut pos = offset + 1 + label_len;
            let mut tags: HashMap<u8, Vec<u32>> = HashMap::new();
            for group in &groups {
                let control = *record.get(pos).ok_or(Error::missing("INDX control byte"))?;
                pos += 1;
                for &(number, vpe, mask) in group {
                    let n = ((control & mask) >> mask_shift(mask)) as usize;
                    // Mask value 3 means "present with this many
                    // groups" capped by the 2-bit field; a count
                    // of 3 in a 2-bit mask means the real count
                    // follows as a VWI (kindlegen convention).
                    let n = if mask == 3 && n == 3 {
                        read_vwi_inv(record, &mut pos).ok_or(Error::missing("INDX tag count"))?
                            as usize
                    } else {
                        n
                    };
                    if n > 10_000 {
                        return Err(Error::limit_exceeded("INDX tag values"));
                    }
                    let size = n * vpe as usize;
                    held = held.saturating_add(size);
                    if held > MAX_INDX_VALUES {
                        return Err(Error::limit_exceeded("INDX tag values"));
                    }
                    let mut values = Vec::with_capacity(size);
                    for _ in 0..size {
                        values.push(
                            read_vwi_inv(record, &mut pos)
                                .ok_or(Error::missing("INDX tag value"))?,
                        );
                    }
                    if !values.is_empty() {
                        tags.insert(number, values);
                    }
                }
            }
            read = read.saturating_add(pos - offset);
            if read > record.len() {
                return Err(Error::limit_exceeded("INDX entry bytes"));
            }
            entries.push(IndxEntry { label, tags });
            if entries.len() > MAX_INDX_ENTRIES {
                return Err(Error::limit_exceeded("INDX entries"));
            }
        }
    }
    let mut cncx = Vec::with_capacity(cncx_count);
    let mut cncx_bytes = 0usize;
    for i in 0..cncx_count {
        let record =
            records(primary + 1 + data_records + i).ok_or(Error::missing("CNCX record"))?;
        cncx_bytes = cncx_bytes.saturating_add(record.len());
        if cncx_bytes > max_cncx {
            return Ok(None);
        }
        cncx.push(record.into_owned());
    }
    Ok(Some((entries, cncx)))
}

/// 一部読みが持つ CNCX のレコードの合計の上限。超える本は全部開く道に任せる。
const MAX_PARTIAL_CNCX_BYTES: usize = 16 * 1024 * 1024;

/// 一部読みが索引から目次を引けなかった理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unlisted {
    /// 項目の名前が [`MAX_PARTIAL_CNCX_BYTES`] を超える。
    LabelsTooLarge,
    /// 索引を読めない。
    Unreadable,
}

/// Resolve a CNCX string offset (record * 0x10000 + byte).
fn cncx_string(cncx: &[Vec<u8>], offset: u32) -> Option<String> {
    let record = cncx.get((offset >> 16) as usize)?;
    let mut pos = (offset & 0xFFFF) as usize;
    let len = read_vwi_inv(record, &mut pos)? as usize;
    if len > 100_000 {
        return None;
    }
    let raw = record.get(pos..pos + len)?;
    Some(String::from_utf8_lossy(raw).into_owned())
}

fn sniff_image_ext(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8]) {
        Some("jpg")
    } else if bytes.starts_with(b"\x89PNG") {
        Some("png")
    } else if bytes.starts_with(b"GIF8") {
        Some("gif")
    } else if bytes.starts_with(b"BM") {
        Some("bmp")
    } else if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        Some("avif")
    } else {
        None
    }
}

/// Decode one KF8 FONT record into raw font bytes.
///
/// Layout (big-endian u32 fields after the `FONT` magic):
/// decoded size, flags (bit 0: zlib-compressed, bit 1:
/// XOR-obfuscated), data offset, XOR key length, XOR key
/// offset. The XOR key is stored inside the record itself and
/// scrambles only the first 1040 payload bytes; this is the
/// same class of font obfuscation EPUB uses (IDPF/Adobe),
/// meant to stop casual copying of the font file, not DRM:
/// there is no key management, device binding, or licence
/// check, and the book text is unaffected. DRM-encrypted
/// books are still rejected before this point.
fn decode_font_record(record: &[u8]) -> Option<Vec<u8>> {
    if record.len() < 24 || &record[..4] != b"FONT" {
        return None;
    }
    let decoded_size = be_u32(record, 4)? as usize;
    if decoded_size == 0 || decoded_size > MAX_FONT_BYTES {
        return None;
    }
    let flags = be_u32(record, 8)?;
    let data_offset = be_u32(record, 12)? as usize;
    let key_len = be_u32(record, 16)? as usize;
    let key_offset = be_u32(record, 20)? as usize;
    let mut data = record.get(data_offset..)?.to_vec();
    if flags & 0x2 != 0 {
        if key_len == 0 || key_len > 4096 {
            return None;
        }
        let key = record.get(key_offset..key_offset.checked_add(key_len)?)?;
        for (n, byte) in data.iter_mut().take(1040).enumerate() {
            *byte ^= key[n % key_len];
        }
    }
    let font = if flags & 0x1 != 0 {
        use std::io::Read;
        let mut out = Vec::with_capacity(decoded_size.min(MAX_FONT_BYTES));
        crate::cancel::Stoppable(flate2::read::ZlibDecoder::new(&data[..]))
            .take((MAX_FONT_BYTES + 1) as u64)
            .read_to_end(&mut out)
            .ok()?;
        out
    } else {
        data
    };
    if font.len() > MAX_FONT_BYTES || font.len() < 4 {
        return None;
    }
    // Only accept recognisable font containers.
    let magic_ok = font.starts_with(&[0x00, 0x01, 0x00, 0x00])
        || font.starts_with(b"OTTO")
        || font.starts_with(b"true")
        || font.starts_with(b"ttcf")
        || font.starts_with(b"wOFF")
        || font.starts_with(b"wOF2");
    magic_ok.then_some(font)
}

fn font_ext(font: &[u8]) -> &'static str {
    if font.starts_with(b"OTTO") {
        "otf"
    } else if font.starts_with(b"wOFF") {
        "woff"
    } else if font.starts_with(b"wOF2") {
        "woff2"
    } else {
        "ttf"
    }
}

/// Collect resource records (images and embedded fonts)
/// starting at `first_image`. Records that are neither end
/// the run, except that a few non-resource records may be
/// interleaved; stop after 8 consecutive misses once at
/// least one resource was found. `by_index` maps the
/// 1-based recindex / kindle:embed index to the archive
/// path (image or font).
type ResourceMaps = (
    HashMap<String, Arc<[u8]>>,
    HashMap<String, Arc<Vec<u8>>>,
    Vec<Option<String>>,
);

/// What the walk over the resource records finds in one of them.
enum Resource {
    Image(&'static str),
    Font,
    /// A record that ends a run of resources.
    Structure,
    Other,
}

/// Which record ends the run of resources: they follow one another, with a few
/// other records among them.
#[derive(Default)]
struct ResourceRun {
    found: bool,
    misses: usize,
}

impl ResourceRun {
    /// Whether the walk goes on after a record that is `resource`.
    fn next(&mut self, resource: &Resource) -> bool {
        match resource {
            Resource::Image(_) | Resource::Font => {
                self.found = true;
                self.misses = 0;
                true
            }
            // Structural records end the resource run
            // (a dual file's second section must not be
            // scanned for more resources).
            Resource::Structure if self.found => false,
            Resource::Structure | Resource::Other => {
                self.misses += 1;
                !(self.misses >= 8 && self.found) && self.misses < 64
            }
        }
    }
}

/// What a record that is not a resource is, from its first bytes.
fn other_record(head: &[u8]) -> Resource {
    match head.get(..4) {
        Some(b"INDX" | b"FLIS" | b"FCIS" | b"FDST" | b"BOUN" | b"HUFF" | b"CDIC") => {
            Resource::Structure
        }
        _ => Resource::Other,
    }
}

fn collect_resources(
    db: &PalmDb,
    first_image: Option<usize>,
    warnings: &mut Warnings,
) -> ResourceMaps {
    let mut images = HashMap::new();
    let mut fonts = HashMap::new();
    let mut by_index: Vec<Option<String>> = Vec::new();
    let Some(start) = first_image else {
        return (images, fonts, by_index);
    };
    let mut total_images = 0usize;
    let mut total_fonts = 0usize;
    let mut run = ResourceRun::default();
    let mut index = 0usize;
    while start + index < db.records.len() && index < 100_000 {
        let record = db.record(start + index).unwrap_or(&[]);
        let image = sniff_image_ext(record).filter(|_| record.len() <= MAX_IMAGE_BYTES);
        let font = if image.is_none() {
            decode_font_record(record)
        } else {
            None
        };
        if image.is_none() && sniff_image_ext(record).is_some() {
            warnings.push(
                BookWarningKind::LimitReached(crate::Limit::EntryBytes),
                Some(&resource_image_href(index, "img")),
            );
        }
        if image.is_none() && font.is_none() && record.starts_with(b"FONT") {
            warnings.push(BookWarningKind::ResourceUnreadable, None);
        }
        let resource = if let Some(ext) = image {
            total_images += record.len();
            if total_images > MAX_TOTAL_IMAGE_BYTES {
                warnings.push(
                    BookWarningKind::LimitReached(crate::Limit::ImageBytes),
                    Some(&resource_image_href(index, ext)),
                );
                break;
            }
            // recindex / kindle:embed indices are 1-based.
            let href = resource_image_href(index, ext);
            images.insert(href.clone(), record.into());
            by_index.push(Some(href));
            Resource::Image(ext)
        } else if let Some(font) = font {
            total_fonts += font.len();
            // 超えた字体は持たない。後ろの画像は、表紙を読むだけの道と同じに数える。
            if total_fonts > MAX_TOTAL_FONT_BYTES {
                warnings.push(BookWarningKind::LimitReached(crate::Limit::FontBytes), None);
                by_index.push(None);
            } else {
                let href = format!("fonts/font{:05}.{}", index + 1, font_ext(&font));
                fonts.insert(href.clone(), Arc::new(font));
                by_index.push(Some(href));
            }
            Resource::Font
        } else {
            by_index.push(None);
            // 解けない字体も、資源の並びは続いている。
            match record.starts_with(b"FONT") {
                true => Resource::Font,
                false => other_record(record),
            }
        };
        if !run.next(&resource) {
            break;
        }
        index += 1;
    }
    (images, fonts, by_index)
}

/// The path an image is stored under: the record `index` after the first image.
fn resource_image_href(index: usize, ext: &str) -> String {
    format!("images/img{:05}.{ext}", index + 1)
}

fn base32_value(s: &str) -> Option<usize> {
    let mut value = 0usize;
    for c in s.chars() {
        let digit = match c {
            '0'..='9' => c as usize - '0' as usize,
            'A'..='V' => c as usize - 'A' as usize + 10,
            'a'..='v' => c as usize - 'a' as usize + 10,
            _ => return None,
        };
        value = value.checked_mul(32)?.checked_add(digit)?;
    }
    Some(value)
}

/// Rewrite MOBI image/link references in one chapter's HTML
/// to the archive paths used in [`Book::images`] /
/// [`Book::chapters`]. `chapter_for_offset` maps a byte offset
/// in the text flow to a chapter index (MOBI6 filepos links);
/// `chapter_for_fragment` maps a KF8 fragment sequence number.
fn rewrite_refs(
    html: &str,
    images_by_index: &[Option<String>],
    chapter_for_offset: &dyn Fn(usize) -> Option<usize>,
    chapter_for_fragment: &dyn Fn(usize) -> Option<usize>,
) -> String {
    let mut out = String::with_capacity(html.len());
    let lower = html.to_ascii_lowercase();
    let mut pos = 0usize;
    while pos < html.len() {
        // Find the next reference we know how to rewrite.
        let candidates = [
            lower[pos..].find("recindex=").map(|r| (r, 0)),
            lower[pos..].find("kindle:embed:").map(|r| (r, 1)),
            lower[pos..].find("kindle:pos:fid:").map(|r| (r, 2)),
            lower[pos..].find("filepos=").map(|r| (r, 3)),
            lower[pos..].find("kindle:flow:").map(|r| (r, 4)),
        ];
        let Some((rel, kind)) = candidates.into_iter().flatten().min() else {
            out.push_str(&html[pos..]);
            break;
        };
        let at = pos + rel;
        match kind {
            0 => {
                // recindex="00001" -> src="images/img00001.jpg"
                let rest = &html[at + 9..];
                let rest = rest.trim_start_matches(['"', '\'']);
                let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                let index = digits.parse::<usize>().unwrap_or(0);
                out.push_str(&html[pos..at]);
                match index
                    .checked_sub(1)
                    .and_then(|i| images_by_index.get(i))
                    .and_then(|h| h.as_ref())
                {
                    Some(href) => {
                        out.push_str(&format!("src=\"{href}\""));
                        pos = at + 9 + (html[at + 9..].len() - rest.len()) + digits.len();
                        // Skip a closing quote left behind.
                        if html[pos..].starts_with(['"', '\'']) {
                            pos += 1;
                        }
                    }
                    None => {
                        out.push_str("src=\"\"");
                        pos = at + 9;
                    }
                }
            }
            1 => {
                // kindle:embed:0001?mime=image/jpg
                let rest = &html[at + 13..];
                let code: String = rest.chars().take(4).collect();
                let index = base32_value(&code).unwrap_or(0);
                out.push_str(&html[pos..at]);
                match index
                    .checked_sub(1)
                    .and_then(|i| images_by_index.get(i))
                    .and_then(|h| h.as_ref())
                {
                    Some(href) => out.push_str(href),
                    None => out.push_str("images/missing.jpg"),
                }
                pos = at + 13 + code.len();
                // Skip ?mime=... up to the closing quote.
                if html[pos..].starts_with('?') {
                    let end = html[pos..]
                        .find(['"', '\'', ' ', ')'])
                        .map(|e| pos + e)
                        .unwrap_or(html.len());
                    pos = end;
                }
            }
            2 => {
                // kindle:pos:fid:0001:off:0000000000
                let rest = &html[at + 15..];
                let code: String = rest.chars().take(4).collect();
                let fid = base32_value(&code).unwrap_or(0);
                out.push_str(&html[pos..at]);
                match chapter_for_fragment(fid) {
                    Some(chapter) => out.push_str(&format!("chapter{chapter}.xhtml")),
                    None => out.push('#'),
                }
                pos = at + 15 + code.len();
                if html[pos..].starts_with(":off:") {
                    let digits = html[pos + 5..]
                        .chars()
                        .take_while(|c| c.is_ascii_digit())
                        .count();
                    pos += 5 + digits;
                }
            }
            3 => {
                // filepos=0000123456
                let rest = &html[at + 8..];
                let rest = rest.trim_start_matches(['"', '\'']);
                let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                let offset = digits.parse::<usize>().unwrap_or(0);
                out.push_str(&html[pos..at]);
                match chapter_for_offset(offset) {
                    Some(chapter) => out.push_str(&format!("href=\"chapter{chapter}.xhtml\"")),
                    None => out.push_str("href=\"#\""),
                }
                pos = at + 8 + (html[at + 8..].len() - rest.len()) + digits.len();
                if html[pos..].starts_with(['"', '\'']) {
                    pos += 1;
                }
            }
            _ => {
                // kindle:flow:0001?mime=text/css -- the CSS is
                // already in Book::css; drop the reference.
                out.push_str(&html[pos..at]);
                out.push_str("about:blank");
                let rest = &html[at + 12..];
                let code_len = rest.chars().take(4).count();
                pos = at + 12 + code_len;
                if html[pos..].starts_with('?') {
                    let end = html[pos..]
                        .find(['"', '\'', ' ', ')'])
                        .map(|e| pos + e)
                        .unwrap_or(html.len());
                    pos = end;
                }
            }
        }
    }
    out
}

fn wrap_chapter(title: &str, body_html: &str) -> String {
    if body_html.to_ascii_lowercase().contains("<html") {
        body_html.to_string()
    } else {
        format!(
            "<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>{}</title></head><body>{}</body></html>",
            escape_html(title),
            body_html
        )
    }
}

fn make_chapter(index: usize, xhtml: String) -> ChapterPart {
    ChapterPart {
        href: format!("chapter{index}.xhtml"),
        xhtml: xhtml.into(),
        linear: true,
        spine_index: index,
        idref: None,
        semantic_types: Vec::new(),
        continued: false,
        itemref_id: None,
        marks: Default::default(),
    }
}

/// TOC entries from an NCX INDX, with no character offsets. `chapter_for_offset`
/// maps a flow byte offset to the index of its chapter.
fn ncx_entries(
    entries: &[IndxEntry],
    cncx: &[Vec<u8>],
    chapter_for_offset: &dyn Fn(usize) -> Option<usize>,
) -> Vec<TocEntry> {
    let mut toc = Vec::new();
    for entry in entries {
        let Some(&offset) = entry.tag(1).and_then(|v| v.first()) else {
            continue;
        };
        let label = entry
            .tag(3)
            .and_then(|v| v.first())
            .and_then(|&o| cncx_string(cncx, o))
            .unwrap_or_default();
        if label.trim().is_empty() {
            continue;
        }
        let depth = entry.tag(4).and_then(|v| v.first()).copied().unwrap_or(0) as usize;
        let chapter_index = chapter_for_offset(offset as usize);
        toc.push(TocEntry {
            label: label.trim().to_string(),
            href: chapter_index.map(chapter_href).unwrap_or_default(),
            fragment: None,
            level: depth,
            chapter_index,
            at: None,
            epub_type: None,
        });
        // 上限より 1 件多く持つ。切ったことは、本を作る所が知らせる。
        if toc.len() > crate::book::MAX_TOC_ENTRIES {
            break;
        }
    }
    toc
}

/// [`ncx_entries`] of an open book: each label is looked up in the text of its
/// chapter for a character offset.
fn ncx_toc(
    db: &PalmDb,
    primary: usize,
    chapters: &[ChapterPart],
    chapter_for_offset: &dyn Fn(usize) -> Option<usize>,
) -> Vec<TocEntry> {
    let Ok((entries, cncx)) = parse_indx(db.borrowed(), primary) else {
        return Vec::new();
    };
    let mut toc = ncx_entries(&entries, &cncx, chapter_for_offset);
    for entry in &mut toc {
        entry.at = entry.chapter_index.and_then(|ci| {
            let plain = crate::book::chapter_plain_text(chapters.get(ci)?);
            let label_chars: Vec<char> = entry.label.chars().collect();
            let plain_chars: Vec<char> = plain.chars().collect();
            if label_chars.is_empty() || label_chars.len() > plain_chars.len() {
                return None;
            }
            (0..=plain_chars.len() - label_chars.len())
                .find(|&i| plain_chars[i..i + label_chars.len()] == label_chars[..])
                .map(CharOffset::new)
        });
    }
    toc
}

/// 章の番号から作る、章の名前。
pub(crate) fn chapter_href(index: usize) -> String {
    format!("chapter{index}.xhtml")
}

/// KF8 の章の区切りの索引にある、各章の頭の位置。
fn skeleton_starts(entries: &[IndxEntry]) -> Vec<usize> {
    entries
        .iter()
        .take(MAX_CHAPTERS)
        .map(|entry| entry.tag(6).and_then(|v| v.first()).copied().unwrap_or(0) as usize)
        .collect()
}

/// 頭の位置が `starts` の章のうち、位置を含む章を引く関数。頭の位置が小さい順なら
/// 二分して探す。そうでない索引は、後ろから探す。答えは同じになる。
fn chapter_finder(starts: &[usize]) -> impl Fn(usize) -> Option<usize> + '_ {
    let sorted = starts.is_sorted();
    move |offset| {
        let found = match sorted {
            true => starts.partition_point(|&s| s <= offset).checked_sub(1),
            false => starts.iter().rposition(|&s| s <= offset),
        };
        found.or(Some(0))
    }
}

/// What a KF8 book's indexes say of its contents: the number of chapters and
/// the table of contents, without the text. `Err` when an index cannot be read
/// or its labels are over [`MAX_PARTIAL_CNCX_BYTES`].
fn contents_from_indexes<'r>(
    header: &Header,
    base: usize,
    mut records: impl FnMut(usize) -> Option<Cow<'r, [u8]>>,
) -> std::result::Result<(usize, Vec<TocEntry>), Unlisted> {
    let mut index = |at: usize| {
        parse_indx_within(&mut records, base + at, MAX_PARTIAL_CNCX_BYTES)
            .map_err(|_| Unlisted::Unreadable)?
            .ok_or(Unlisted::LabelsTooLarge)
    };
    let mut starts = match header.skeleton_index {
        Some(at) => skeleton_starts(&index(at)?.0),
        None => Vec::new(),
    };
    if starts.is_empty() {
        starts.push(0);
    }
    let toc = match header.ncx_index {
        Some(at) => {
            let (entries, cncx) = index(at)?;
            ncx_entries(&entries, &cncx, &chapter_finder(&starts))
        }
        None => Vec::new(),
    };
    Ok((starts.len(), toc))
}

fn metadata_from(header: &Header, fallback: Option<&Header>) -> Metadata {
    let pick = |kind: u32| {
        header
            .exth_text(kind)
            .or_else(|| fallback.and_then(|f| f.exth_text(kind)))
    };
    let creators: Vec<String> = header
        .exth_all(100)
        .iter()
        .map(|raw| {
            decode_text(raw, header.encoding)
                .trim_end_matches('\0')
                .trim()
                .to_string()
        })
        .filter(|s| !s.is_empty())
        .collect();
    let creators = if creators.is_empty() {
        fallback
            .map(|f| {
                f.exth_all(100)
                    .iter()
                    .map(|raw| {
                        decode_text(raw, f.encoding)
                            .trim_end_matches('\0')
                            .trim()
                            .to_string()
                    })
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    } else {
        creators
    };
    Metadata {
        creators,
        language: pick(524),
        identifier: pick(104).or_else(|| pick(113)),
        publisher: pick(101),
        description: pick(103),
        date: pick(106),
        subjects: header
            .exth_all(105)
            .iter()
            .map(|raw| {
                decode_text(raw, header.encoding)
                    .trim_end_matches('\0')
                    .trim()
                    .to_string()
            })
            .filter(|s| !s.is_empty())
            .collect(),
        contributors: header
            .exth_all(108)
            .iter()
            .map(|raw| {
                decode_text(raw, header.encoding)
                    .trim_end_matches('\0')
                    .trim()
                    .to_string()
            })
            .filter(|s| !s.is_empty())
            .collect(),
        ..Default::default()
    }
}

/// The record of the KF8 header of a dual MOBI6+KF8 file: EXTH 121 in record 0
/// points at it. KF8-only files have the KF8 header at record 0, and some of
/// them carry an EXTH 121 too, naming a record that is not a KF8 header (an
/// image, for example). So 121 counts only when the record before it is the
/// BOUNDARY marker and the record itself holds a MOBI header (at byte 16).
/// `head` gives the first 20 bytes of a record.
fn kf8_boundary(
    header0: &Header,
    records: usize,
    mut head: impl FnMut(usize) -> Result<Vec<u8>>,
) -> Result<Option<usize>> {
    let Some(at) = header0
        .exth_u32(121)
        .map(|v| v as usize)
        .filter(|&b| b > 0 && b < records)
    else {
        return Ok(None);
    };
    let is_boundary =
        head(at - 1)?.starts_with(b"BOUNDARY") && head(at)?.get(16..20) == Some(b"MOBI".as_slice());
    Ok(is_boundary.then_some(at))
}

/// What the headers say about a book: `header` is the one that describes the
/// text, `fallback` the first one of a dual file.
struct Facts {
    title: String,
    metadata: Metadata,
    /// The cover, as a record number counted from the first image.
    cover_offset: Option<usize>,
    first_image: Option<usize>,
    fixed_layout: bool,
    /// The declared page progression (`rtl`).
    progression: Option<String>,
    /// The declared writing mode: `horizontal-lr`, `horizontal-rl`,
    /// `vertical-lr` or `vertical-rl`, in lower case.
    writing_mode: String,
}

impl Facts {
    fn of(header: &Header, fallback: Option<&Header>, title_hint: &str) -> Self {
        let named = |h: &Header| {
            let name = h.full_name.trim();
            (!name.is_empty()).then(|| name.to_string())
        };
        let text = |kind: u32| {
            header
                .exth_text(kind)
                .or_else(|| fallback.and_then(|f| f.exth_text(kind)))
        };
        Self {
            title: named(header)
                .or_else(|| fallback.and_then(named))
                .unwrap_or_else(|| title_hint.to_string()),
            metadata: metadata_from(header, fallback),
            // Cover: EXTH 201 is a 0-based offset from first_image.
            cover_offset: header
                .exth_u32(201)
                .or_else(|| fallback.and_then(|f| f.exth_u32(201)))
                .map(|offset| offset as usize),
            first_image: fallback.and_then(|f| f.first_image).or(header.first_image),
            fixed_layout: text(122).is_some_and(|v| v.eq_ignore_ascii_case("true")),
            progression: text(527),
            writing_mode: text(525).unwrap_or_default().to_ascii_lowercase(),
        }
    }

    /// Whether the header says the lines run downward. A book it says nothing
    /// of may still be vertical by its stylesheets.
    fn vertical(&self) -> bool {
        self.writing_mode.starts_with("vertical")
    }

    /// Which way the header says the pages are turned: its page progression,
    /// or else the end of its writing mode.
    fn declared_progression(&self) -> Option<PageProgressionDirection> {
        let (rtl, ltr) = (PageProgressionDirection::Rtl, PageProgressionDirection::Ltr);
        match self.progression.as_deref() {
            Some("rtl") => Some(rtl),
            Some("ltr") => Some(ltr),
            // 知らない値は、何も言っていないと扱う。
            _ if self.writing_mode.ends_with("-rl") => Some(rtl),
            _ if self.writing_mode.ends_with("-lr") => Some(ltr),
            _ => None,
        }
    }

    fn page_progression(&self) -> PageProgressionDirection {
        self.declared_progression()
            .unwrap_or(PageProgressionDirection::Ltr)
    }
}

/// The largest header record the bibliographic reading takes: 256 EXTH values
/// of 64 KiB.
const MAX_HEADER_RECORD_BYTES: usize = 16 * 1024 * 1024;

/// Path and media type of a cover, and its bytes when within the limit.
pub(crate) type MobiCover = (String, String, Option<Arc<[u8]>>);

/// What [`read_bibliography`] reads of a MOBI book.
pub(crate) struct MobiBibliography {
    /// The number of chapters and the table of contents, when they were asked
    /// for and could be told without the text.
    pub(crate) contents: Option<(usize, Vec<TocEntry>)>,
    /// The contents were asked for and are too large to read, so there are none.
    pub(crate) contents_over_budget: bool,
    pub(crate) title: String,
    pub(crate) metadata: Metadata,
    /// Path and media type of the cover, and its bytes when within the limit.
    pub(crate) cover: Option<MobiCover>,
    /// `None` when the header gives none: the stylesheets then decide.
    pub(crate) page_progression: Option<PageProgressionDirection>,
    /// The header says the book is vertical.
    pub(crate) vertical: bool,
    pub(crate) fixed_layout: bool,
    /// The text is encrypted. Headers and images are not.
    pub(crate) drm: bool,
}

/// Read the facts of a MOBI/AZW3 book from the PalmDB header, the record table,
/// the header records and the cover, without reading the text. A cover larger
/// than `max_cover_bytes` is named but not read.
pub(crate) fn read_bibliography<R: Read + Seek>(
    mut source: R,
    title_hint: &str,
    max_cover_bytes: u64,
    navigation: bool,
) -> Result<MobiBibliography> {
    let len = source.seek(SeekFrom::End(0))?;
    if len > MAX_FILE_BYTES {
        return Err(Error::limit_exceeded("mobi file size"));
    }
    let len = len as usize;
    let mut read = |start: usize, n: usize| -> Result<Vec<u8>> {
        source.seek(SeekFrom::Start(start as u64))?;
        let mut bytes = vec![0; n];
        source.read_exact(&mut bytes)?;
        Ok(bytes)
    };
    let head = read(0, len.min(78))?;
    let count = record_count(&head)?;
    if 78 + count * 8 > len {
        return Err(Error::missing("mobi record table"));
    }
    let records = record_ranges(&read(78, count * 8)?, len)?;
    let mut record = |index: usize, at_most: usize| -> Result<Vec<u8>> {
        let &(start, end) = records.get(index).ok_or(Error::missing("mobi record"))?;
        read(start, (end - start).min(at_most))
    };
    let header_record = |index: usize, record: &mut dyn FnMut(usize, usize) -> Result<Vec<u8>>| {
        let &(start, end) = records.get(index).ok_or(Error::missing("mobi record"))?;
        if end - start > MAX_HEADER_RECORD_BYTES {
            return Err(Error::limit_exceeded("mobi header record"));
        }
        Header::parse(&record(index, end - start)?)
    };
    let header0 = header_record(0, &mut record)?;
    let boundary = kf8_boundary(&header0, records.len(), |i| record(i, 20))?;
    let (header, fallback) = match boundary {
        Some(b) => (header_record(b, &mut record)?, Some(header0)),
        None => (header0, None),
    };
    let drm = header.encryption != 0 || fallback.as_ref().is_some_and(|f| f.encryption != 0);
    let facts = Facts::of(&header, fallback.as_ref(), title_hint);
    let page_progression = facts.declared_progression();
    let vertical = facts.vertical();

    // MOBI6 の章の区切りは本文の中にあるので、ここでは KF8 だけを読む。
    let kf8 = header.version >= 8 || header.skeleton_index.is_some();
    let contents = (navigation && kf8 && !drm).then(|| {
        contents_from_indexes(&header, boundary.unwrap_or(0), |index| {
            let bytes = record(index, MAX_HEADER_RECORD_BYTES + 1).ok()?;
            (bytes.len() <= MAX_HEADER_RECORD_BYTES).then_some(Cow::Owned(bytes))
        })
    });
    let contents_over_budget = matches!(contents, Some(Err(Unlisted::LabelsTooLarge)));
    let contents = contents.and_then(std::result::Result::ok);
    // 目次を引けなければ本を開くので、ここで表紙の画像は読まない。
    let max_cover_bytes = match navigation && contents.is_none() && !contents_over_budget {
        true => 0,
        false => max_cover_bytes,
    };

    // Walk the resource records up to the cover's, reading their first bytes.
    let mut cover = None;
    if let (Some(offset), Some(first)) = (facts.cover_offset, facts.first_image) {
        let mut run = ResourceRun::default();
        let mut total = 0usize;
        for index in 0..=offset.min(99_999) {
            let Some(&(start, end)) = records.get(first.saturating_add(index)) else {
                break;
            };
            let size = end - start;
            let head = record(first + index, 16)?;
            let resource = match sniff_image_ext(&head).filter(|_| size <= MAX_IMAGE_BYTES) {
                Some(ext) => Resource::Image(ext),
                None if head.starts_with(b"FONT") => Resource::Font,
                None => other_record(&head),
            };
            if let Resource::Image(ext) = resource {
                total = total.saturating_add(size);
                if total > MAX_TOTAL_IMAGE_BYTES {
                    break;
                }
                if index == offset {
                    let wanted = max_cover_bytes > 0 && size as u64 <= max_cover_bytes;
                    cover = Some((
                        resource_image_href(index, ext),
                        format!("image/{ext}"),
                        wanted.then_some((start, size)),
                    ));
                }
            }
            if !run.next(&resource) {
                break;
            }
        }
    }
    // 表紙の大きさの確保は 1 回で、写しを作らない。
    let cover = match cover {
        Some((href, media_type, Some((start, size)))) => {
            let mut bytes: Arc<[u8]> = std::iter::repeat_n(0, size).collect();
            if let Some(buffer) = Arc::get_mut(&mut bytes) {
                source.seek(SeekFrom::Start(start as u64))?;
                source.read_exact(buffer)?;
            }
            Some((href, media_type, Some(bytes)))
        }
        Some((href, media_type, None)) => Some((href, media_type, None)),
        None => None,
    };
    Ok(MobiBibliography {
        contents,
        contents_over_budget,
        title: facts.title,
        metadata: facts.metadata,
        cover,
        page_progression,
        vertical,
        fixed_layout: facts.fixed_layout,
        drm,
    })
}

/// Open a MOBI/AZW3 file by path.
pub(crate) fn open_mobi(path: &Path) -> Result<BookParts> {
    crate::book::guard(|| open_mobi_unguarded(path))
}

fn open_mobi_unguarded(path: &Path) -> Result<BookParts> {
    let metadata = std::fs::metadata(path)?;
    if metadata.len() > MAX_FILE_BYTES {
        return Err(Error::limit_exceeded("mobi file size"));
    }
    let bytes = crate::cancel::read_file(path)?;
    let hint = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "無題".to_string());
    parse_mobi_book(&bytes, &hint)
}

/// Parse MOBI/AZW3 bytes into a [`Book`]. DRM-encrypted
/// books return [`ErrorKind::Unsupported`](crate::ErrorKind::Unsupported).
pub(crate) fn parse_mobi_book(bytes: &[u8], title_hint: &str) -> Result<BookParts> {
    crate::book::guard(|| parse_mobi_book_unguarded(bytes, title_hint))
}

fn parse_mobi_book_unguarded(bytes: &[u8], title_hint: &str) -> Result<BookParts> {
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(Error::limit_exceeded("mobi file size"));
    }
    let db = PalmDb::parse(bytes)?;
    let header0 = Header::parse(db.record(0).ok_or(Error::missing("mobi record 0"))?)?;
    if header0.encryption != 0 {
        return Err(Error::protected(
            crate::info::Protection::Drm,
            "DRM付きMOBI/AZW3",
        ));
    }
    // Dual MOBI6+KF8 (see `kf8_boundary`): its index fields are relative to the
    // KF8 section header record, while image resources live in the MOBI6 section.
    let boundary = kf8_boundary(&header0, db.records.len(), |i| {
        let record = db.record(i).unwrap_or(&[]);
        Ok(record[..record.len().min(20)].to_vec())
    })?;
    let (base, header, fallback) = match boundary {
        Some(b) => {
            let kf8 = Header::parse(db.record(b).ok_or(Error::missing("KF8 header record"))?)?;
            if kf8.encryption != 0 {
                return Err(Error::protected(
                    crate::info::Protection::Drm,
                    "DRM付きMOBI/AZW3",
                ));
            }
            (b, kf8, Some(header0))
        }
        None => (0, header0, None),
    };
    let is_kf8 = header.version >= 8 || header.skeleton_index.is_some();
    let facts = Facts::of(&header, fallback.as_ref(), title_hint);
    let mut warnings = Warnings::default();
    let (images, fonts, images_by_index) = collect_resources(&db, facts.first_image, &mut warnings);
    let flow = section_text(&db, base, &header)?;
    let mut book = BookParts {
        title: facts.title.clone(),
        metadata: facts.metadata.clone(),
        images,
        fonts,
        page_progression: facts.page_progression(),
        fixed_layout: facts.fixed_layout,
        warnings: warnings.0,
        ..Default::default()
    };
    if let Some(Some(href)) = facts
        .cover_offset
        .and_then(|offset| images_by_index.get(offset))
        .filter(|href| {
            href.as_ref()
                .is_some_and(|href| book.images.contains_key(href))
        })
    {
        let ext = href.rsplit('.').next().unwrap_or("jpg");
        book.cover = Some(Cover::new(href.clone(), format!("image/{ext}")));
    }

    if is_kf8 {
        build_kf8(&db, base, &header, &flow, &images_by_index, &mut book)?;
    } else {
        build_mobi6(&db, base, &header, &flow, &images_by_index, &mut book)?;
    }
    if book.chapters.is_empty() {
        return Err(Error::missing("mobi chapters"));
    }
    crate::html::warn_pictures_not_in_book(&mut book);
    if facts.vertical()
        || book.css.to_ascii_lowercase().contains("vertical-rl")
        || book.css.to_ascii_lowercase().contains("vertical-lr")
    {
        book.vertical = true;
        if facts.declared_progression().is_none() {
            book.page_progression = PageProgressionDirection::Rtl;
        }
    }
    Ok(book)
}

fn build_mobi6(
    db: &PalmDb,
    base: usize,
    header: &Header,
    flow: &[u8],
    images_by_index: &[Option<String>],
    book: &mut BookParts,
) -> Result<()> {
    let html = decode_text(flow, header.encoding);
    // Split chapters at <mbp:pagebreak> markers, remembering
    // each chapter's byte offset in the flow for filepos links
    // and the NCX.
    let lower = html.to_ascii_lowercase();
    let mut starts: Vec<usize> = vec![0];
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find("<mbp:pagebreak") {
        let at = pos + rel;
        let end = lower[at..]
            .find('>')
            .map(|e| at + e + 1)
            .unwrap_or(html.len());
        // 上限を超える改ページは、最後の章の中に残る。本文は落ちないので知らせない。
        if end < html.len() && starts.len() < MAX_CHAPTERS {
            starts.push(end);
        }
        pos = end;
    }
    let chapter_for_offset = |offset: usize| -> Option<usize> {
        // filepos counts bytes in the original encoding; with
        // UTF-8 that matches `html` byte offsets closely
        // enough to land in the right chapter.
        starts
            .iter()
            .rposition(|&s| s <= offset)
            .filter(|&i| i < starts.len())
    };
    let no_fragment = |_: usize| -> Option<usize> { None };
    for (i, &start) in starts.iter().enumerate() {
        crate::cancel::check()?;
        let end = starts.get(i + 1).copied().unwrap_or(html.len());
        let part = &html[start..end];
        if part.trim().is_empty() && starts.len() > 1 {
            continue;
        }
        let rewritten = rewrite_refs(part, images_by_index, &chapter_for_offset, &no_fragment);
        let index = book.chapters.len();
        let mut chapter = make_chapter(index, wrap_chapter(&book.title, &rewritten));
        // 1 つの HTML を改ページの印で分けている。
        chapter.continued = index > 0;
        book.chapters.push(chapter);
    }
    if let Some(ncx) = header.ncx_index {
        if parse_indx(db.borrowed(), base + ncx).is_err() {
            book.warn(BookWarningKind::TocUnreadable, None);
        }
        book.toc = ncx_toc(db, base + ncx, &book.chapters, &chapter_for_offset);
    }
    Ok(())
}

fn build_kf8(
    db: &PalmDb,
    base: usize,
    header: &Header,
    flow: &[u8],
    images_by_index: &[Option<String>],
    book: &mut BookParts,
) -> Result<()> {
    // FDST splits the flow into HTML (flow 0) and CSS flows.
    let mut html_end = flow.len();
    let mut css = String::new();
    let mut css_left_out = false;
    if let Some(flows) = fdst_flows(db, base, header) {
        let ranges: Vec<(usize, usize)> = flows
            .iter()
            .map(|&(start, end)| (start.min(flow.len()), end.min(flow.len())))
            .collect();
        if let Some(&(_, end)) = ranges.first() {
            html_end = end;
        }
        // 2 つ目以降の流れは CSS として読む。SVG のページの流れ（`kindle:flow:` の参照）は
        // まだ描かない。
        for &(start, end) in &ranges[1..] {
            if end > start && css.len() >= MAX_CSS_BYTES {
                css_left_out = true;
            } else if end > start {
                css.push_str(&decode_text(&flow[start..end], header.encoding));
                css.push('\n');
            }
        }
    }
    if css_left_out || css.len() > MAX_CSS_BYTES {
        book.warn(BookWarningKind::LimitReached(crate::Limit::CssBytes), None);
    }
    crate::book::truncate_to_char_boundary(&mut css, MAX_CSS_BYTES);
    // @font-face sources reference FONT records through
    // kindle:embed; point them at the collected fonts.
    let no_chapter = |_: usize| -> Option<usize> { None };
    let css = rewrite_refs(&css, images_by_index, &no_chapter, &no_chapter);
    book.css_files = vec![("style.css".to_string(), css.clone())];
    book.css = css;
    let html_flow = &flow[..html_end];

    // Skeleton + fragment reconstruction. Fragments physically
    // follow their skeleton in the flow in sequence order;
    // each fragment's label is the absolute insert position.
    let skeletons = match header.skeleton_index {
        Some(at) => parse_indx(db.borrowed(), base + at)?.0,
        None => Vec::new(),
    };
    let fragments = match header.fragment_index {
        Some(at) => parse_indx(db.borrowed(), base + at)?.0,
        None => Vec::new(),
    };
    struct Frag {
        insert: usize,
        file_number: usize,
        sequence: usize,
        length: usize,
    }
    let mut frags: Vec<Frag> = Vec::new();
    for entry in &fragments {
        let insert = std::str::from_utf8(&entry.label)
            .ok()
            .and_then(|s| s.trim().parse::<usize>().ok())
            .unwrap_or(0);
        let file_number = entry.tag(3).and_then(|v| v.first()).copied().unwrap_or(0) as usize;
        let sequence = entry.tag(4).and_then(|v| v.first()).copied().unwrap_or(0) as usize;
        let length = entry.tag(6).and_then(|v| v.get(1)).copied().unwrap_or(0) as usize;
        frags.push(Frag {
            insert,
            file_number,
            sequence,
            length,
        });
    }
    frags.sort_by_key(|f| f.sequence);
    let chapter_for_fragment = |fid: usize| -> Option<usize> {
        frags
            .iter()
            .find(|f| f.sequence == fid)
            .map(|f| f.file_number)
            .filter(|&n| n < MAX_CHAPTERS)
    };

    let mut skeleton_starts: Vec<usize> = Vec::new();
    if skeletons.is_empty() {
        // No index: treat the whole HTML flow as one chapter.
        let html = decode_text(html_flow, header.encoding);
        let no_offset = |_: usize| -> Option<usize> { Some(0) };
        let rewritten = rewrite_refs(&html, images_by_index, &no_offset, &chapter_for_fragment);
        book.chapters
            .push(make_chapter(0, wrap_chapter(&book.title, &rewritten)));
        skeleton_starts.push(0);
    } else {
        if skeletons.len() > MAX_CHAPTERS {
            book.warn(BookWarningKind::LimitReached(crate::Limit::Chapters), None);
        }
        for (skel_index, entry) in skeletons.iter().enumerate().take(MAX_CHAPTERS) {
            crate::cancel::check()?;
            let geom = entry.tag(6).unwrap_or(&[]);
            let start = geom.first().copied().unwrap_or(0) as usize;
            let length = geom.get(1).copied().unwrap_or(0) as usize;
            skeleton_starts.push(start);
            let skeleton = html_flow
                .get(start..start.saturating_add(length).min(html_flow.len()))
                .unwrap_or(&[]);
            // Fragment payloads follow the skeleton in order.
            let mut payload_at = start + length;
            let mut inserts: Vec<(usize, Vec<u8>)> = Vec::new();
            for frag in frags.iter().filter(|f| f.file_number == skel_index) {
                let payload = html_flow
                    .get(payload_at..payload_at.saturating_add(frag.length).min(html_flow.len()))
                    .unwrap_or(&[]);
                payload_at += frag.length;
                let at = frag.insert.saturating_sub(start).min(skeleton.len());
                inserts.push((at, payload.to_vec()));
            }
            inserts.sort_by_key(|(at, _)| *at);
            let mut assembled: Vec<u8> = Vec::with_capacity(skeleton.len());
            let mut cursor = 0usize;
            for (at, payload) in &inserts {
                let at = (*at).max(cursor).min(skeleton.len());
                assembled.extend_from_slice(&skeleton[cursor..at]);
                assembled.extend_from_slice(payload);
                cursor = at;
            }
            assembled.extend_from_slice(&skeleton[cursor..]);
            let html = decode_text(&assembled, header.encoding);
            let chapter_for_offset = |offset: usize| -> Option<usize> {
                skeleton_starts
                    .iter()
                    .rposition(|&s| s <= offset)
                    .or(Some(0))
            };
            let rewritten = rewrite_refs(
                &html,
                images_by_index,
                &chapter_for_offset,
                &chapter_for_fragment,
            );
            let index = book.chapters.len();
            book.chapters
                .push(make_chapter(index, wrap_chapter(&book.title, &rewritten)));
        }
    }
    if let Some(ncx) = header.ncx_index {
        let chapter_for_offset = chapter_finder(&skeleton_starts);
        if parse_indx(db.borrowed(), base + ncx).is_err() {
            book.warn(BookWarningKind::TocUnreadable, None);
        }
        book.toc = ncx_toc(db, base + ncx, &book.chapters, &chapter_for_offset);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_record_decodes() {
        use std::io::Write;
        // Self-made fake TTF payload, zlib + XOR obfuscated.
        let mut font = vec![0x00, 0x01, 0x00, 0x00];
        font.extend((0..2000u32).map(|i| (i % 251) as u8));
        let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        enc.write_all(&font).unwrap();
        let mut payload = enc.finish().unwrap();
        let key = b"secret-key";
        for (n, b) in payload.iter_mut().take(1040).enumerate() {
            *b ^= key[n % key.len()];
        }
        let mut record = Vec::new();
        record.extend_from_slice(b"FONT");
        record.extend_from_slice(&(font.len() as u32).to_be_bytes());
        record.extend_from_slice(&3u32.to_be_bytes()); // zlib + xor
        let data_offset = 24 + key.len();
        record.extend_from_slice(&(data_offset as u32).to_be_bytes());
        record.extend_from_slice(&(key.len() as u32).to_be_bytes());
        record.extend_from_slice(&24u32.to_be_bytes());
        record.extend_from_slice(key);
        record.extend_from_slice(&payload);
        assert_eq!(decode_font_record(&record).unwrap(), font);
        // Plain (no flags) and garbage cases.
        let mut plain = Vec::new();
        plain.extend_from_slice(b"FONT");
        plain.extend_from_slice(&(font.len() as u32).to_be_bytes());
        plain.extend_from_slice(&0u32.to_be_bytes());
        plain.extend_from_slice(&24u32.to_be_bytes());
        plain.extend_from_slice(&0u32.to_be_bytes());
        plain.extend_from_slice(&0u32.to_be_bytes());
        plain.extend_from_slice(&font);
        assert_eq!(decode_font_record(&plain).unwrap(), font);
        assert!(decode_font_record(b"FONTgarbage").is_none());
        assert!(decode_font_record(&record[..20]).is_none());
    }

    #[test]
    fn palmdoc_roundtrip_cases() {
        // Literal run, space+char, back-reference.
        let data = [3, b'a', b'b', b'c', 0xE1, 0x80, 0x0C];
        // 0xE1 -> " a"; 0x800C: distance=(0x800C>>3)&0x7FF=1, len=7
        let out = palmdoc_decompress(&data, 1024).unwrap();
        assert_eq!(&out, b"abc aaaaaaaa");
        assert!(palmdoc_decompress(&[0x80, 0x00], 1024).is_err());
        assert!(palmdoc_decompress(&[8, 1, 2], 1024).is_err());
    }

    #[test]
    fn trailing_strip() {
        // flags=1: multibyte tail of (last&3)+1 bytes.
        assert_eq!(strip_trailing(b"hello\x00", 1), b"hello");
        // flags=2: one TBS entry, size VWI at end (0x83 = 3).
        assert_eq!(strip_trailing(b"helloXY\x83", 2), b"hello");
        assert_eq!(strip_trailing(b"hello", 0), b"hello");
        // 項目の手前の本文のバイトにも上位ビットが立っているときは、末尾から見て最初に立つバイトまでが大きさ。
        assert_eq!(
            strip_trailing(&[b'a', 0x90, 0x91, b'X', b'Y', 0x83], 2),
            [b'a', 0x90, 0x91]
        );
        // 大きさが 2 バイトの項目: 0x81 0x03 は 1 << 7 | 3 = 131。
        let mut long = vec![b'z'; 140];
        long.extend_from_slice(&[0x81, 0x03]);
        assert_eq!(strip_trailing(&long, 2).len(), 142 - 131);
    }

    #[test]
    fn mobi6_fixture_opens() {
        // Self-generated fixture (tools/make_sample_mobi.py).
        let book = parse_mobi_book(include_bytes!("../tests/fixtures/sample.mobi"), "x")
            .expect("mobi6 opens")
            .into_book();
        assert_eq!(book.title, "サンプル物語");
        assert_eq!(book.metadata.creators, ["はな"]);
        assert_eq!(book.chapters.len(), 2);
        assert!(book.chapters[0].xhtml.contains("第一章"));
        assert!(book.chapters[0].xhtml.contains("images/img00001.png"));
        assert!(book.chapters[1].xhtml.contains("第二章"));
        assert_eq!(book.toc.len(), 2);
        assert_eq!(book.toc[1].chapter_index, Some(1));
        assert!(book.cover.is_some());
        assert_eq!(book.images.len(), 1);
        // 本の言語（`ja`）が、漢字の代わりの字体を選ぶところまで届く。
        assert_eq!(book.metadata.language.as_deref(), Some("ja"));
        crate::layout::book_language_tests::assert_metadata_reaches_layout(
            &book,
            crate::font_order::HanForm::Ja,
        );
    }

    #[test]
    fn huff_fixture_opens() {
        let book = parse_mobi_book(include_bytes!("../tests/fixtures/sample-huff.mobi"), "x")
            .expect("huff mobi opens");
        assert_eq!(book.chapters.len(), 2);
        assert!(book.chapters[0].xhtml.contains("列車は海岸沿い"));
    }

    #[test]
    fn azw3_fixture_opens() {
        let book = parse_mobi_book(include_bytes!("../tests/fixtures/sample.azw3"), "x")
            .expect("azw3 opens");
        assert_eq!(book.chapters.len(), 2);
        // Fragment body spliced into the skeleton shell.
        assert!(book.chapters[0].xhtml.contains("AZW3の確認用本文"));
        assert!(book.chapters[0].xhtml.contains("images/img00001.png"));
        assert!(book.chapters[0].xhtml.contains("chapter1.xhtml"));
        assert!(book.chapters[1].xhtml.contains("縦書きで組まれる"));
        assert!(book.css.contains("vertical-rl"));
        assert!(book.vertical);
        assert_eq!(book.page_progression, PageProgressionDirection::Rtl);
        assert_eq!(book.toc.len(), 2);
        assert_eq!(book.toc[0].label, "第一章　はじまり");
    }

    #[test]
    fn dual_fixture_opens_kf8_section() {
        let book = parse_mobi_book(include_bytes!("../tests/fixtures/sample-dual.azw3"), "x")
            .expect("dual azw3 opens");
        assert_eq!(book.chapters.len(), 2);
        assert!(book.chapters[0].xhtml.contains("AZW3の確認用本文"));
        assert_eq!(book.images.len(), 1);
    }

    /// 見本のバイト列で、`marker` が最初に現れる位置（無ければ panic）。
    fn find_at(bytes: &[u8], marker: &[u8]) -> usize {
        bytes
            .windows(marker.len())
            .position(|w| w == marker)
            .expect("marker in the fixture")
    }

    #[test]
    fn huff_cdic_phrase_offsets_count_from_after_the_header() {
        // 見本の CDIC のフレーズの位置は、16 バイトのヘッダの後ろからの相対で書いてある。
        // 位置をレコードの先頭からと読むと、フレーズの頭（長さ 1 の文字 = 0x8001）に当たらない。
        let bytes = include_bytes!("../tests/fixtures/sample-huff.mobi");
        let db = PalmDb::parse(bytes).unwrap();
        let cdic = (0..db.records.len())
            .filter_map(|i| db.record(i))
            .find(|r| r.starts_with(b"CDIC"))
            .expect("CDIC record");
        let phrases = be_u32(cdic, 8).unwrap() as usize;
        assert_eq!(phrases, 256);
        let (mut right, mut old) = (0, 0);
        for j in 0..phrases {
            let offset = be_u16(cdic, 16 + j * 2).unwrap() as usize;
            if be_u16(cdic, 16 + offset) == Some(0x8001) {
                right += 1;
            }
            if be_u16(cdic, offset) == Some(0x8001) {
                old += 1;
            }
        }
        assert_eq!(right, phrases);
        assert_eq!(old, 0);
    }

    #[test]
    fn huff_drops_the_code_that_reaches_the_end_of_the_data() {
        // 終わりに届く符号は詰め物として捨てる。見本の符号は 1 バイトずつなので、
        // 「ab」の後ろに詰め物を 1 バイト足すと「ab」になり、足さなければ最後の「b」が捨てられる。
        let bytes = include_bytes!("../tests/fixtures/sample-huff.mobi");
        let db = PalmDb::parse(bytes).unwrap();
        let header0 = Header::parse(db.record(0).unwrap()).unwrap();
        let first = header0.huff_offset.expect("huff index");
        let records: Vec<&[u8]> = (first..first + header0.huff_count)
            .map(|i| db.record(i).unwrap())
            .collect();
        let mut huff = Huff::parse(&records).unwrap();
        assert_eq!(huff.decompress(b"ab\0", 1 << 20).unwrap(), b"ab");
        assert_eq!(huff.decompress(b"ab", 1 << 20).unwrap(), b"a");
    }

    #[test]
    fn huff_reads_codes_that_do_not_start_on_a_byte_boundary() {
        // 符号が全部 4 ビットの表。符号 15-i が語句 i（'a' + i）。奇数番目の符号は、
        // バイトの途中から始まる。
        let mut huff = Huff {
            dict1: [(4, true, 0xFFFF_FFFF); 256],
            min_codes: [0; 32],
            max_codes: [0; 32],
            phrases: (0..16).map(|i| (false, vec![b'a' + i])).collect(),
        };
        // 'a' 'b' 'c' = 15 14 13、続く 0 は詰め物。
        assert_eq!(huff.decompress(&[0xFE, 0xD0], 1 << 20).unwrap(), b"abc");
        // 'a'..'e' = 15 14 13 12 11、続く 0 は詰め物。
        assert_eq!(
            huff.decompress(&[0xFE, 0xDC, 0xB0], 1 << 20).unwrap(),
            b"abcde"
        );
    }

    #[test]
    fn huff_kf8_fixture_opens_with_its_css_flow() {
        // KF8 だけの本（EXTH 121 は画像のレコードを指す）で、HUFF/CDIC 圧縮、PalmDOC の本文の長さは
        // HTML の流れだけ。CSS の流れは FDST から読む。
        let bytes = include_bytes!("../tests/fixtures/sample-huff-kf8.azw3");
        let db = PalmDb::parse(bytes).unwrap();
        let header0 = Header::parse(db.record(0).unwrap()).unwrap();
        assert_eq!(header0.compression, 17480);
        let fdst = &db.record(header0.fdst_index.unwrap()).unwrap();
        let html_len = be_u32(fdst, 16).unwrap() as usize;
        assert_eq!(header0.text_length, html_len);
        assert!(html_len < be_u32(fdst, 24).unwrap() as usize);
        let image = header0.exth_u32(121).unwrap() as usize;
        assert!(db.record(image).unwrap().starts_with(b"\x89PNG"));

        let book = parse_mobi_book(bytes, "x").expect("huff kf8 opens");
        assert_eq!(book.title, "サンプル物語");
        assert_eq!(book.chapters.len(), 2);
        assert!(book.chapters[0].xhtml.contains("AZW3の確認用本文"));
        assert!(book.chapters[1].xhtml.contains("縦書きで組まれる"));
        assert!(book.css.contains("vertical-rl"));
        assert!(book.vertical);
        assert_eq!(book.toc.len(), 2);
        assert_eq!(book.images.len(), 1);
    }

    #[test]
    fn kf8_text_is_read_to_the_end_of_the_fdst_flows() {
        // PalmDOC の本文の長さを HTML の流れだけにしても、CSS の流れ（FDST の 2 つ目）は読める。
        let mut bytes = include_bytes!("../tests/fixtures/sample.azw3").to_vec();
        let fdst_at = find_at(&bytes, b"FDST");
        let html_len = be_u32(&bytes, fdst_at + 16).unwrap();
        let record0_at = be_u32(&bytes, 78).unwrap() as usize;
        assert!(html_len < be_u32(&bytes, record0_at + 4).unwrap());
        bytes[record0_at + 4..record0_at + 8].copy_from_slice(&html_len.to_be_bytes());
        let book = parse_mobi_book(&bytes, "x").expect("opens");
        assert!(book.css.contains("vertical-rl"));
        assert!(book.vertical);
        // FDST が無い（壊れている）ときは、これまでどおり本文の長さで切り、CSS は無い。
        bytes[fdst_at..fdst_at + 4].copy_from_slice(b"XXXX");
        let book = parse_mobi_book(&bytes, "x").expect("opens");
        assert!(book.css.is_empty());
        assert!(!book.vertical);
    }

    #[test]
    fn exth_121_counts_only_when_it_names_a_kf8_header_after_a_boundary() {
        let dual = include_bytes!("../tests/fixtures/sample-dual.azw3");
        let db = PalmDb::parse(dual).unwrap();
        let header0 = Header::parse(db.record(0).unwrap()).unwrap();
        let boundary = header0.exth_u32(121).unwrap() as usize;
        assert!(db.record(boundary - 1).unwrap().starts_with(b"BOUNDARY"));
        // 見本の 121 は KF8 のヘッダを指すので、KF8 の章が読める（`dual_fixture_opens_kf8_section`）。
        // 121 を、BOUNDARY の次の（MOBI のヘッダでない）レコードに向けると、KF8 のヘッダとして
        // 読まず、record 0（MOBI 6）の本を開く。
        for wrong in [boundary + 1, boundary - 1, boundary + 2] {
            let mut bytes = dual.to_vec();
            let at = find_at(&bytes, &[0, 0, 0, 121, 0, 0, 0, 12]) + 8;
            bytes[at..at + 4].copy_from_slice(&(wrong as u32).to_be_bytes());
            let book = parse_mobi_book(&bytes, "x").expect("opens");
            assert!(
                book.chapters[0].xhtml.contains("MOBIの確認用本文"),
                "121 = {wrong}"
            );
        }
        // 範囲の外の 121 も同じ。
        let mut bytes = dual.to_vec();
        let at = find_at(&bytes, &[0, 0, 0, 121, 0, 0, 0, 12]) + 8;
        bytes[at..at + 4].copy_from_slice(&u32::MAX.to_be_bytes());
        let book = parse_mobi_book(&bytes, "x").expect("opens");
        assert!(book.chapters[0].xhtml.contains("MOBIの確認用本文"));
    }

    /// 与えたレコードを持つ PalmDB（`PalmDb::parse` が読める最小の形）。
    fn palmdb_with(records: &[&[u8]]) -> Vec<u8> {
        let mut out = vec![0u8; 78];
        out[60..68].copy_from_slice(b"BOOKMOBI");
        out[76..78].copy_from_slice(&(records.len() as u16).to_be_bytes());
        let mut offset = 78 + records.len() * 8 + 2;
        for record in records {
            out.extend_from_slice(&(offset as u32).to_be_bytes());
            out.extend_from_slice(&[0; 4]);
            offset += record.len();
        }
        out.extend_from_slice(&[0, 0]);
        for record in records {
            out.extend_from_slice(record);
        }
        out
    }

    /// 索引の頭のレコードと、データのレコード 1 つ。`rows` は
    /// （タグ、値の組の大きさ、ビット）の表で、`entries` は項目の中身、
    /// `offsets` は位置の表に書く、項目の番号の並び。
    fn index_with(rows: &[(u8, u8, u8)], entries: &[Vec<u8>], offsets: &[usize]) -> Vec<u8> {
        let (primary, data) = index_parts(rows, entries, offsets, 1);
        palmdb_with(&[&primary, &data])
    }

    /// [`index_with`] の 2 つのレコード。頭はデータのレコードを `records` 個と言う。
    fn index_parts(
        rows: &[(u8, u8, u8)],
        entries: &[Vec<u8>],
        offsets: &[usize],
        records: u32,
    ) -> (Vec<u8>, Vec<u8>) {
        let mut primary = vec![0u8; 192];
        primary[..4].copy_from_slice(b"INDX");
        primary[24..28].copy_from_slice(&records.to_be_bytes());
        primary[36..40].copy_from_slice(&(offsets.len() as u32).to_be_bytes());
        primary[180..184].copy_from_slice(&192u32.to_be_bytes());
        primary.extend_from_slice(b"TAGX");
        primary.extend_from_slice(&(12 + 4 * rows.len() as u32).to_be_bytes());
        primary.extend_from_slice(&1u32.to_be_bytes());
        for &(number, size, mask) in rows {
            primary.extend_from_slice(&[number, size, mask, 0]);
        }
        let mut data = vec![0u8; 192];
        data[..4].copy_from_slice(b"INDX");
        let at: Vec<usize> = entries
            .iter()
            .map(|entry| {
                let at = data.len();
                data.extend_from_slice(entry);
                at
            })
            .collect();
        let idxt = data.len() as u32;
        data[20..24].copy_from_slice(&idxt.to_be_bytes());
        data[24..28].copy_from_slice(&(offsets.len() as u32).to_be_bytes());
        data.extend_from_slice(b"IDXT");
        for &entry in offsets {
            data.extend_from_slice(&(at[entry] as u16).to_be_bytes());
        }
        (primary, data)
    }

    /// 見本の本に、目次の索引を足した本。索引のデータのレコードを `records` 回並べ、
    /// 1 つのレコードには、段が `depths` の項目を入れる。
    fn with_contents(depths: &[u8], records: usize) -> Vec<u8> {
        let entries: Vec<Vec<u8>> = depths
            .iter()
            // 名前、持つタグの印、本文の位置、題の位置、段。
            .map(|&depth| vec![1, b'a', 7, 0x80, 0x80, 0x80 | depth])
            .collect();
        let offsets: Vec<usize> = (0..entries.len()).collect();
        let rows = [(1, 1, 1), (3, 1, 2), (4, 1, 4)];
        let (mut primary, data) = index_parts(&rows, &entries, &offsets, records as u32);
        primary[52..56].copy_from_slice(&1u32.to_be_bytes());
        let db = PalmDb::parse(include_bytes!("../tests/fixtures/sample.mobi")).unwrap();
        let mut all: Vec<Vec<u8>> = (0..db.records.len())
            .map(|index| db.record(index).unwrap().to_vec())
            .collect();
        let at = all.len() as u32;
        all[0][16 + 228..16 + 232].copy_from_slice(&at.to_be_bytes());
        all.push(primary);
        all.extend(std::iter::repeat_n(data, records));
        all.push(vec![0x81, b'e']);
        let all: Vec<&[u8]> = all.iter().map(Vec::as_slice).collect();
        palmdb_with(&all)
    }

    #[test]
    fn contents_past_their_limits_are_told() {
        use crate::{BookWarningKind, Limit};
        let limit = BookWarningKind::LimitReached(Limit::TocEntries);
        let open = |bytes: &[u8]| parse_mobi_book(bytes, "x").unwrap().into_book();
        let told = |book: &crate::Book| book.warnings().iter().any(|w| w.kind == limit);
        let deepest = crate::book::MAX_TOC_LEVEL as u8;
        for (depth, past) in [(deepest, false), (deepest + 1, true)] {
            let book = open(&with_contents(&[0, depth], 1));
            let levels: Vec<usize> = book.toc.iter().map(|e| e.level).collect();
            assert_eq!(levels, [0, usize::from(deepest)]);
            assert_eq!(told(&book), past, "{depth}");
        }
        for (records, past) in [(5, false), (6, true)] {
            let book = open(&with_contents(&[0; 2000], records));
            assert_eq!(book.toc.len(), crate::book::MAX_TOC_ENTRIES);
            assert_eq!(told(&book), past, "{records}");
        }
    }

    /// 名前が "a" で、値が `count` 個の項目。
    fn entry_with(count: u32) -> Vec<u8> {
        let mut entry = vec![1, b'a', 3];
        let mut digits = vec![(count & 0x7f) as u8 | 0x80];
        let mut rest = count >> 7;
        while rest > 0 {
            digits.push((rest & 0x7f) as u8);
            rest >>= 7;
        }
        digits.reverse();
        entry.extend(digits);
        entry.extend(std::iter::repeat_n(0x81, count as usize));
        entry
    }

    fn indexed(bytes: &[u8]) -> Result<usize> {
        let db = PalmDb::parse(bytes)?;
        parse_indx(db.borrowed(), 0).map(|(entries, _)| entries.len())
    }

    #[test]
    fn an_index_is_read_within_its_limits() {
        let entries = [entry_with(4), entry_with(4)];
        let plain = index_with(&[(1, 1, 3)], &entries, &[0, 1]);
        assert_eq!(indexed(&plain).unwrap(), 2);

        let over = |bytes: &[u8]| indexed(bytes).map_err(|error| error.kind());
        // 項目が読む量の和は、レコードの長さまで。
        let shared = index_with(&[(1, 1, 3)], &[entry_with(100)], &[0; 50]);
        assert_eq!(over(&shared), Err(crate::ErrorKind::LimitExceeded));
        // タグの表の行。
        let rows = vec![(1, 1, 0); MAX_TAGX_ROWS + 1];
        let rows = index_with(&rows, &[vec![1, b'a', 0]], &[0]);
        assert_eq!(over(&rows), Err(crate::ErrorKind::LimitExceeded));
        // 値の数の和。どのレコードも、項目の読む量はレコードに収まる。
        let mut entry = entry_with(10_000);
        entry.extend(std::iter::repeat_n(0x81, 10_000 * 199));
        let (primary, data) = index_parts(&[(1, 200, 3)], &[entry], &[0], 2);
        let many = palmdb_with(&[&primary, &data, &data]);
        assert_eq!(over(&many), Err(crate::ErrorKind::LimitExceeded));
    }

    #[test]
    fn reading_an_index_stops_between_its_entries_when_cancelled() {
        let entries = vec![entry_with(1); 500];
        let offsets: Vec<usize> = (0..entries.len()).collect();
        let bytes = index_with(&[(1, 1, 3)], &entries, &offsets);
        let token = crate::CancelToken::new();
        let (found, looks) = crate::cancel::tests::cancelling_at(100, || {
            crate::cancel::scope(Some(&token), || indexed(&bytes))
        });
        assert_eq!(
            found.map_err(|e| e.kind()),
            Err(crate::ErrorKind::Cancelled)
        );
        // 100 回目で取り消し、その次は呼び元が終わりに見る 1 回だけである。
        assert_eq!(looks, 101);
    }

    /// `bytes` の見出しから欄 `without` を除き、書字方向の欄（525）を `value` にした本。
    fn with_writing_mode(bytes: &[u8], without: u32, value: &str) -> Vec<u8> {
        with_exth(bytes, without, 525, value)
    }

    /// `bytes` の見出しから欄 `without` を除き、欄 `kind` に `value` を足した本。
    fn with_exth(bytes: &[u8], without: u32, kind: u32, value: &str) -> Vec<u8> {
        let db = PalmDb::parse(bytes).unwrap();
        let records: Vec<Vec<u8>> = (0..db.records.len())
            .map(|index| {
                let mut record = db.record(index).unwrap().to_vec();
                if record.get(16..20) != Some(b"MOBI".as_slice()) {
                    return record;
                }
                let at = record.windows(4).position(|w| w == b"EXTH").unwrap();
                let (length, count) = (
                    be_u32(&record, at + 4).unwrap(),
                    be_u32(&record, at + 8).unwrap(),
                );
                let mut next = at + 12;
                for _ in 0..count {
                    if be_u32(&record, next).unwrap() == without {
                        record[next..next + 4].copy_from_slice(&999u32.to_be_bytes());
                    }
                    next += be_u32(&record, next + 4).unwrap() as usize;
                }
                let mut added = kind.to_be_bytes().to_vec();
                added.extend_from_slice(&(8 + value.len() as u32).to_be_bytes());
                added.extend_from_slice(value.as_bytes());
                // 書名は見出しの欄より後ろにあるので、位置もずらす。
                let name = be_u32(&record, 84).unwrap();
                record[84..88].copy_from_slice(&(name + added.len() as u32).to_be_bytes());
                record[at + 4..at + 8]
                    .copy_from_slice(&(length + added.len() as u32).to_be_bytes());
                record[at + 8..at + 12].copy_from_slice(&(count + 1).to_be_bytes());
                record.splice(at + 12..at + 12, added);
                record
            })
            .collect();
        let records: Vec<&[u8]> = records.iter().map(Vec::as_slice).collect();
        palmdb_with(&records)
    }

    #[test]
    fn the_writing_mode_of_the_header_decides_before_the_stylesheets() {
        use crate::WritingMode::Vertical;
        use PageProgressionDirection::{Ltr, Rtl};
        let across = include_bytes!("../tests/fixtures/sample.mobi");
        let down = include_bytes!("../tests/fixtures/sample.azw3");
        // （本、除く欄、書字方向の欄、開いた本の向き、頁の送り、開かずに分かる向き）
        type Case = (
            &'static [u8],
            u32,
            &'static str,
            bool,
            PageProgressionDirection,
            bool,
        );
        let cases: [Case; 5] = [
            (across, 0, "vertical-rl", true, Rtl, true),
            (across, 0, "Vertical-LR", true, Ltr, true),
            (across, 0, "horizontal-rl", false, Rtl, false),
            (down, 527, "horizontal-lr", true, Ltr, false),
            (down, 0, "horizontal-lr", true, Rtl, false),
        ];
        for (bytes, without, value, vertical, progression, told) in cases {
            let bytes = with_writing_mode(bytes, without, value);
            let book = parse_mobi_book(&bytes, "x").unwrap();
            let what = format!("{value}, without {without}");
            assert_eq!(book.vertical, vertical, "{what}");
            assert_eq!(book.page_progression, progression, "{what}");
            let info = crate::OpenOptions::default()
                .open_info_reader(std::io::Cursor::new(&bytes), crate::Format::Mobi)
                .unwrap();
            assert_eq!(info.writing_mode(), told.then_some(Vertical), "{what}");
            assert_eq!(info.page_progression(), Some(progression), "{what}");
        }
    }

    #[test]
    fn an_unknown_page_progression_leaves_it_to_the_writing_mode() {
        let down = include_bytes!("../tests/fixtures/sample.azw3");
        let bytes = with_writing_mode(down, 527, "vertical-rl");
        for value in ["default", ""] {
            let bytes = with_exth(&bytes, 0, 527, value);
            let book = parse_mobi_book(&bytes, "x").unwrap();
            assert_eq!(
                book.page_progression,
                PageProgressionDirection::Rtl,
                "{value:?}"
            );
            let info =
                crate::open_info_reader(std::io::Cursor::new(&bytes), crate::Format::Mobi).unwrap();
            assert_eq!(
                info.page_progression(),
                Some(PageProgressionDirection::Rtl),
                "{value:?}"
            );
        }
    }

    /// 表紙の欄が画像でない記録を指す本は、どちらの道でも表紙が無い。
    #[test]
    fn a_cover_record_that_is_not_an_image_is_no_cover_either_way() {
        let bytes = include_bytes!("../tests/fixtures/sample.azw3");
        let db = PalmDb::parse(bytes).unwrap();
        let header = Header::parse(db.record(0).unwrap()).unwrap();
        let cover = header.first_image.unwrap() + header.exth_u32(201).unwrap() as usize;
        let mut font = b"FONT".to_vec();
        for value in [4u32, 0, 24, 0, 0] {
            font.extend_from_slice(&value.to_be_bytes());
        }
        font.extend_from_slice(b"OTTO");
        let records: Vec<&[u8]> = (0..db.records.len())
            .map(|index| match index == cover {
                true => font.as_slice(),
                false => db.record(index).unwrap(),
            })
            .collect();
        let bytes = palmdb_with(&records);
        let book = parse_mobi_book(&bytes, "x").unwrap();
        assert!(book.cover.is_none(), "{:?}", book.cover);
        let info =
            crate::open_info_reader(std::io::Cursor::new(&bytes), crate::Format::Mobi).unwrap();
        assert!(info.cover().is_none() && info.is_cover_known());
    }

    #[test]
    fn labels_over_the_limit_of_a_partial_reading_are_left_to_the_full_one() {
        let (primary, data) = index_parts(&[(1, 1, 3)], &[entry_with(1)], &[0], 1);
        let header = Header {
            ncx_index: Some(0),
            ..Default::default()
        };
        // 題の字のレコードは 1 つ 1 MiB。
        let read = |count: u32| {
            let mut primary = primary.clone();
            primary[52..56].copy_from_slice(&count.to_be_bytes());
            contents_from_indexes(&header, 0, |index| {
                Some(match index {
                    0 => primary.clone().into(),
                    1 => data.clone().into(),
                    _ => vec![0u8; 1 << 20].into(),
                })
            })
        };
        assert!(read(16).is_ok());
        assert_eq!(read(17), Err(super::Unlisted::LabelsTooLarge));
    }

    #[test]
    fn chapters_are_found_the_same_whether_their_starts_are_in_order() {
        for starts in [vec![0, 10, 10, 30], vec![5, 30, 10, 0], vec![7, 9], vec![]] {
            let find = chapter_finder(&starts);
            for offset in 0..40 {
                let expected = starts.iter().rposition(|&s| s <= offset).or(Some(0));
                assert_eq!(find(offset), expected, "{starts:?} {offset}");
            }
        }
    }

    fn fdst_record(flows: usize, declared: u32) -> Vec<u8> {
        let mut record = b"FDST".to_vec();
        record.extend_from_slice(&12u32.to_be_bytes());
        record.extend_from_slice(&declared.to_be_bytes());
        for i in 0..flows as u32 {
            record.extend_from_slice(&(i * 10).to_be_bytes());
            record.extend_from_slice(&(i * 10 + 10).to_be_bytes());
        }
        record
    }

    #[test]
    fn fdst_reads_the_flows_of_a_fixed_layout_book() {
        let header = Header {
            version: 8,
            fdst_index: Some(1),
            ..Default::default()
        };
        // 固定レイアウトの KF8 は、ページごとに流れを持つので、数百ページの本では流れも数百になる。
        // 100 は、上限を上げる前の値。
        for flows in [1, 100, 101, 800, MAX_FDST_FLOWS] {
            let bytes = palmdb_with(&[b"x", &fdst_record(flows, flows as u32)]);
            let db = PalmDb::parse(&bytes).unwrap();
            let got = fdst_flows(&db, 0, &header).expect("flows");
            assert_eq!(got.len(), flows);
            assert_eq!(got.last(), Some(&((flows - 1) * 10, flows * 10)));
        }
        // 数が 0・上限より多い・record の大きさに足りない・印が違うものは読まない。
        for record in [
            fdst_record(1, 0),
            fdst_record(MAX_FDST_FLOWS + 1, (MAX_FDST_FLOWS + 1) as u32),
            fdst_record(2, 3),
            fdst_record(2, u32::MAX),
            b"FDST".to_vec(),
            [b"XXXX".as_slice(), &fdst_record(2, 2)[4..]].concat(),
        ] {
            let bytes = palmdb_with(&[b"x", &record]);
            let db = PalmDb::parse(&bytes).unwrap();
            assert!(fdst_flows(&db, 0, &header).is_none());
        }
    }

    #[test]
    fn drm_and_garbage_are_rejected() {
        let mut bytes = include_bytes!("../tests/fixtures/sample.mobi").to_vec();
        // Encryption field in record 0 (PalmDOC header +12).
        let record0_at = be_u32(&bytes, 78).unwrap() as usize;
        bytes[record0_at + 12] = 0;
        bytes[record0_at + 13] = 2;
        assert!(matches!(
            parse_mobi_book(&bytes, "x"),
            Err(e) if e.kind() == crate::ErrorKind::Unsupported
        ));
        let info = crate::open_info_reader(std::io::Cursor::new(&bytes), crate::Format::Mobi);
        assert_eq!(info.unwrap().protection(), crate::Protection::Drm);
        assert!(parse_mobi_book(b"not a mobi file at all", "x").is_err());
        assert!(parse_mobi_book(&[], "x").is_err());
        // Truncations must error, not panic.
        let full = include_bytes!("../tests/fixtures/sample.azw3");
        for cut in [10, 78, 200, full.len() / 2, full.len() - 1] {
            let _ = parse_mobi_book(&full[..cut], "x");
        }
    }

    #[test]
    fn base32_embed_index() {
        assert_eq!(base32_value("0001"), Some(1));
        assert_eq!(base32_value("000V"), Some(31));
        assert_eq!(base32_value("0010"), Some(32));
        assert_eq!(base32_value("00W0"), None);
    }
}
