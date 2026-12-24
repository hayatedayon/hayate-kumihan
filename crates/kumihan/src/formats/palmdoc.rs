//! PalmDOC (PDB) books.

use super::common::*;
use super::*;
use crate::book::BookParts;

/// Open a PalmDOC PDB (`TEXtREAd`). A PDB carrying MOBI
/// (`BOOKMOBI`) is handed to the MOBI reader; DRM-free eReader
/// (`PNRdPPrs`) is read as PML; other Palm database types are
/// reported unsupported rather than guessed at.
pub(crate) fn open_pdb(path: &Path) -> Result<BookParts> {
    crate::book::guard(|| open_pdb_unguarded(path))
}

pub(crate) fn open_pdb_unguarded(path: &Path) -> Result<BookParts> {
    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_PDB_FILE_BYTES {
        return Err(Error::limit_exceeded("pdb file size"));
    }
    let bytes = crate::cancel::read_file(path)?;
    if bytes.len() as u64 > MAX_PDB_FILE_BYTES {
        return Err(Error::limit_exceeded("pdb file size"));
    }
    parse_pdb_book(&bytes, &title_hint(path))
}

/// Convert a PalmDOC (PDB) file held in memory into a [`Book`]. `title_hint` names the book when the file has none.
pub(crate) fn parse_pdb_book(bytes: &[u8], title_hint: &str) -> Result<BookParts> {
    crate::book::guard(|| parse_pdb_book_unguarded(bytes, title_hint))
}

pub(crate) fn parse_pdb_book_unguarded(bytes: &[u8], title_hint: &str) -> Result<BookParts> {
    const MAX_PDB_TEXT_BYTES: usize = 64 * 1024 * 1024;
    const MAX_PDB_RECORDS: usize = 100_000;
    if bytes.len() < 78 {
        return Err(Error::missing("pdb header"));
    }
    let kind = &bytes[60..68];
    if kind == b"BOOKMOBI" {
        return crate::mobi::parse_mobi_book(bytes, title_hint);
    }
    if kind == b"PNRdPPrs" {
        // eReader: record table first, then the PML reader.
        let be_u16 = |at: usize| -> Option<u16> {
            Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
        };
        let be_u32 = |at: usize| -> Option<u32> {
            Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
        };
        let record_count = be_u16(76).unwrap_or(0) as usize;
        if record_count == 0 || record_count > MAX_PDB_RECORDS {
            return Err(Error::limit_exceeded("pdb record count"));
        }
        if 78usize
            .checked_add(record_count * 8)
            .is_none_or(|end| end > bytes.len())
        {
            return Err(Error::missing("pdb record table"));
        }
        let mut offsets = Vec::with_capacity(record_count);
        for i in 0..record_count {
            offsets.push(be_u32(78 + i * 8).ok_or(Error::missing("pdb record offset"))? as usize);
        }
        return parse_ereader_book(bytes, &offsets, title_hint);
    }
    if kind != b"TEXtREAd" {
        return Err(Error::unsupported("pdb database type"));
    }
    let be_u16 = |at: usize| -> Option<u16> {
        Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
    };
    let be_u32 = |at: usize| -> Option<u32> {
        Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    };
    let record_count = be_u16(76).unwrap_or(0) as usize;
    if record_count == 0 || record_count > MAX_PDB_RECORDS {
        return Err(Error::limit_exceeded("pdb record count"));
    }
    let table_end = 78usize
        .checked_add(record_count * 8)
        .ok_or(Error::limit_exceeded("pdb record table"))?;
    if table_end > bytes.len() {
        return Err(Error::missing("pdb record table"));
    }
    let mut offsets = Vec::with_capacity(record_count);
    for i in 0..record_count {
        offsets.push(be_u32(78 + i * 8).ok_or(Error::missing("pdb record offset"))? as usize);
    }
    let record = |index: usize| -> Option<&[u8]> {
        let start = *offsets.get(index)?;
        let end = offsets.get(index + 1).copied().unwrap_or(bytes.len());
        if start > end || end > bytes.len() {
            return None;
        }
        bytes.get(start..end)
    };
    let header = record(0).ok_or(Error::missing("palmdoc header record"))?;
    if header.len() < 16 {
        return Err(Error::missing("palmdoc header record"));
    }
    let h_u16 = |at: usize| u16::from_be_bytes([header[at], header[at + 1]]);
    let h_u32 = |at: usize| {
        u32::from_be_bytes([header[at], header[at + 1], header[at + 2], header[at + 3]])
    };
    let compression = h_u16(0);
    let text_len = h_u32(4) as usize;
    let text_records = h_u16(8) as usize;
    if text_len > MAX_PDB_TEXT_BYTES {
        return Err(Error::limit_exceeded("palmdoc text size"));
    }
    if text_records == 0 || text_records + 1 > record_count {
        return Err(Error::missing("palmdoc text records"));
    }
    let mut raw = Vec::with_capacity(text_len);
    for i in 1..=text_records {
        crate::cancel::check()?;
        let data = record(i).ok_or(Error::missing("palmdoc text record"))?;
        let remaining = MAX_PDB_TEXT_BYTES - raw.len();
        let chunk = match compression {
            1 => {
                if data.len() > remaining {
                    return Err(Error::limit_exceeded("palmdoc text size"));
                }
                data.to_vec()
            }
            2 => crate::mobi::palmdoc_decompress(data, remaining)?,
            _ => return Err(Error::unsupported("palmdoc compression")),
        };
        raw.extend(chunk);
    }
    if text_len > 0 {
        raw.truncate(text_len);
    }
    // PalmDOC declares no encoding. UTF-8/UTF-16/Shift_JIS are
    // detected by the shared decoder; plain 8-bit text that is
    // not valid UTF-8 and carries no Japanese escapes is
    // Windows-1252 in practice, so prefer that over Shift_JIS
    // mojibake when no high Japanese byte pattern is present.
    let text = if std::str::from_utf8(&raw).is_ok()
        || raw.starts_with(&[0xFF, 0xFE])
        || raw.starts_with(&[0xFE, 0xFF])
        || raw
            .windows(3)
            .any(|w| w == [0x1B, b'$', b'B'] || w == [0x1B, b'$', b'@'])
        || raw.iter().any(|b| (0x81..=0x9F).contains(b))
    {
        decode_text_bytes(&raw)
    } else {
        encoding_rs::WINDOWS_1252.decode(&raw).0.into_owned()
    };
    let db_name = bytes[..32]
        .split(|b| *b == 0)
        .next()
        .map(|name| decode_text_bytes(name).trim().to_string())
        .filter(|name| !name.is_empty());
    let title = db_name.unwrap_or_else(|| title_hint.to_string());
    let mut body = String::new();
    for para in text.split("\r\n") {
        for para in para.split('\n') {
            crate::cancel::check()?;
            let para = para.trim_end_matches('\r');
            if para.trim().is_empty() {
                continue;
            }
            body.push_str(&format!("<p>{}</p>", escape_html(para)));
            if body.len() > MAX_PDB_TEXT_BYTES * 2 {
                return Err(Error::limit_exceeded("palmdoc text size"));
            }
        }
    }
    if body.is_empty() {
        return Err(Error::missing("palmdoc text"));
    }
    Ok(BookParts {
        title: title.clone(),
        chapters: vec![chapter("index.html", wrap_xhtml(&title, &body), 0)],
        metadata: Metadata {
            titles: vec![title],
            ..Metadata::default()
        },
        ..BookParts::default()
    })
}
