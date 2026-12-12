//! Calibre library (`metadata.db`) reading support.
//!
//! A small read-only SQLite table scanner written for this core
//! (no native SQLite dependency): it walks table B-trees,
//! decodes records, follows overflow pages, and applies
//! committed WAL frames when a `-wal` sidecar is supplied.
//! Only plain tables are read — Calibre's views depend on
//! custom SQL functions registered by Calibre itself, so they
//! are deliberately not used. Column positions come from
//! parsing each table's `CREATE TABLE`, so schema additions in
//! newer Calibre versions do not break reading.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

const MAX_DB_BYTES: usize = 512 * 1024 * 1024;
const MAX_ROWS: usize = 1_000_000;
const MAX_FIELD_BYTES: usize = 4 * 1024 * 1024;

/// ライブラリのフォルダーの中だけを指す相対パスか。空・絶対パス・`..`・NUL・`:`・`\` を含むものは
/// 受け付けない（`metadata.db` は他人が作ったものかもしれず、呼ぶ側はこのパスをライブラリの
/// フォルダーに足して開くため）。Calibre が作るパスは `/` 区切りで、`:` や `\` は含まない。
fn is_library_relative(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains(['\0', ':', '\\'])
        && path.split('/').all(|part| part != "..")
}

/// One file format of a Calibre book (`data` table).
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct CalibreFormat {
    /// Upper-case format name as stored (`EPUB`, `PDF`, ...).
    pub format: String,
    /// Path relative to the library root.
    pub relative_path: String,
}

/// One book of a Calibre library (`books` table with its related rows).
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct CalibreBook {
    /// Calibre's id of the book.
    pub id: i64,
    /// Title.
    pub title: String,
    /// Authors.
    pub authors: Vec<String>,
    /// Series name, if the book is in one.
    pub series: Option<String>,
    /// Position in the series.
    pub series_index: Option<f64>,
    /// Tags.
    pub tags: Vec<String>,
    /// Publisher.
    pub publisher: Option<String>,
    /// Language code.
    pub language: Option<String>,
    /// Description (comments).
    pub description: Option<String>,
    /// Identifiers as (type, value), for example (`isbn`, ...).
    pub identifiers: Vec<(String, String)>,
    /// Directory relative to the library root (`books.path`).
    pub relative_dir: String,
    /// The files of the book, one per format.
    pub formats: Vec<CalibreFormat>,
    /// `cover.jpg` relative path when `has_cover` is set.
    pub cover_relative_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
enum Value {
    Null,
    Int(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

impl Value {
    fn as_text(&self) -> Option<String> {
        match self {
            Value::Text(s) => Some(s.clone()),
            Value::Int(i) => Some(i.to_string()),
            _ => None,
        }
    }
    fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            Value::Real(r) => Some(*r as i64),
            Value::Text(s) => s.parse().ok(),
            _ => None,
        }
    }
    fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Real(r) => Some(*r),
            Value::Int(i) => Some(*i as f64),
            Value::Text(s) => s.parse().ok(),
            _ => None,
        }
    }
}

struct Sqlite {
    pages: HashMap<u32, Vec<u8>>,
    usable: usize,
}

fn varint(data: &[u8], pos: &mut usize) -> Option<u64> {
    let mut value: u64 = 0;
    for i in 0..9 {
        let byte = *data.get(*pos)?;
        *pos += 1;
        if i == 8 {
            value = (value << 8) | byte as u64;
        } else {
            value = (value << 7) | (byte & 0x7F) as u64;
            if byte & 0x80 == 0 {
                break;
            }
        }
    }
    Some(value)
}

impl Sqlite {
    fn open(bytes: &[u8], wal: Option<&[u8]>) -> Result<Sqlite, String> {
        if bytes.len() > MAX_DB_BYTES || bytes.len() < 100 {
            return Err("calibre db size".to_string());
        }
        if &bytes[..16] != b"SQLite format 3\0" {
            return Err("not a sqlite database".to_string());
        }
        let page_size = match u16::from_be_bytes([bytes[16], bytes[17]]) {
            1 => 65_536,
            n if n.is_power_of_two() && (512..=32_768).contains(&n) => n as usize,
            _ => return Err("sqlite page size".to_string()),
        };
        let reserved = bytes[20] as usize;
        let encoding = u32::from_be_bytes([bytes[56], bytes[57], bytes[58], bytes[59]]);
        if encoding != 1 {
            return Err("sqlite encoding is not utf-8".to_string());
        }
        let mut pages: HashMap<u32, Vec<u8>> = HashMap::new();
        for (i, chunk) in bytes.chunks(page_size).enumerate() {
            let mut page = chunk.to_vec();
            page.resize(page_size, 0);
            pages.insert(i as u32 + 1, page);
        }
        // Apply committed WAL frames in order.
        if let Some(wal) = wal {
            if wal.len() >= 32 && wal.len() <= MAX_DB_BYTES {
                let wal_page_size = u32::from_be_bytes([wal[8], wal[9], wal[10], wal[11]]) as usize;
                if wal_page_size == page_size {
                    let frame_size = 24 + page_size;
                    let mut pending: Vec<(u32, Vec<u8>)> = Vec::new();
                    let mut pos = 32;
                    while pos + frame_size <= wal.len() {
                        let page_no = u32::from_be_bytes([
                            wal[pos],
                            wal[pos + 1],
                            wal[pos + 2],
                            wal[pos + 3],
                        ]);
                        let commit_size = u32::from_be_bytes([
                            wal[pos + 4],
                            wal[pos + 5],
                            wal[pos + 6],
                            wal[pos + 7],
                        ]);
                        pending.push((page_no, wal[pos + 24..pos + frame_size].to_vec()));
                        if commit_size > 0 {
                            for (no, page) in pending.drain(..) {
                                pages.insert(no, page);
                            }
                        }
                        pos += frame_size;
                    }
                }
            }
        }
        Ok(Sqlite {
            pages,
            usable: page_size - reserved,
        })
    }

    fn page(&self, no: u32) -> Option<&[u8]> {
        self.pages.get(&no).map(|p| p.as_slice())
    }

    /// All rows of a table B-tree: (rowid, values).
    fn scan_table(&self, root: u32) -> Result<Vec<(i64, Vec<Value>)>, String> {
        let mut rows = Vec::new();
        let mut stack = vec![(root, 0usize)];
        let mut visited = 0usize;
        while let Some((page_no, depth)) = stack.pop() {
            if depth > 64 {
                return Err("sqlite btree depth".to_string());
            }
            visited += 1;
            if visited > self.pages.len() + 1 {
                return Err("sqlite btree cycle".to_string());
            }
            let page = self.page(page_no).ok_or("sqlite page missing")?;
            let header_at = if page_no == 1 { 100 } else { 0 };
            let kind = *page.get(header_at).ok_or("sqlite page short")?;
            let cell_count = u16::from_be_bytes([
                *page.get(header_at + 3).ok_or("sqlite page short")?,
                *page.get(header_at + 4).ok_or("sqlite page short")?,
            ]) as usize;
            let header_len = match kind {
                0x05 => 12,
                0x0D => 8,
                _ => return Err("sqlite page is not a table btree".to_string()),
            };
            let ptr_array = header_at + header_len;
            for i in 0..cell_count {
                let at = ptr_array + i * 2;
                let cell_at = u16::from_be_bytes([
                    *page.get(at).ok_or("sqlite cell ptr")?,
                    *page.get(at + 1).ok_or("sqlite cell ptr")?,
                ]) as usize;
                // Offset 0 means 65536 for 64K pages.
                let cell_at = if cell_at == 0 { 65_536 } else { cell_at };
                let mut pos = cell_at;
                match kind {
                    0x05 => {
                        let child = u32::from_be_bytes([
                            *page.get(pos).ok_or("sqlite cell")?,
                            *page.get(pos + 1).ok_or("sqlite cell")?,
                            *page.get(pos + 2).ok_or("sqlite cell")?,
                            *page.get(pos + 3).ok_or("sqlite cell")?,
                        ]);
                        stack.push((child, depth + 1));
                    }
                    _ => {
                        let payload_len = varint(page, &mut pos).ok_or("sqlite varint")? as usize;
                        let rowid = varint(page, &mut pos).ok_or("sqlite varint")? as i64;
                        let payload = self.read_payload(page, pos, payload_len)?;
                        let values = decode_record(&payload)?;
                        rows.push((rowid, values));
                        if rows.len() > MAX_ROWS {
                            return Err("calibre row count".to_string());
                        }
                    }
                }
            }
            if kind == 0x05 {
                let right = u32::from_be_bytes([
                    *page.get(header_at + 8).ok_or("sqlite page short")?,
                    *page.get(header_at + 9).ok_or("sqlite page short")?,
                    *page.get(header_at + 10).ok_or("sqlite page short")?,
                    *page.get(header_at + 11).ok_or("sqlite page short")?,
                ]);
                stack.push((right, depth + 1));
            }
        }
        Ok(rows)
    }

    fn read_payload(
        &self,
        page: &[u8],
        start: usize,
        payload_len: usize,
    ) -> Result<Vec<u8>, String> {
        if payload_len > MAX_FIELD_BYTES * 16 {
            return Err("sqlite payload size".to_string());
        }
        // Local payload amount for table B-tree leaves.
        let usable = self.usable;
        let max_local = usable - 35;
        let local = if payload_len <= max_local {
            payload_len
        } else {
            let min_local = ((usable - 12) * 32 / 255) - 23;
            let k = min_local + (payload_len - min_local) % (usable - 4);
            if k <= max_local {
                k
            } else {
                min_local
            }
        };
        let mut out = Vec::with_capacity(payload_len);
        let end = start.saturating_add(local).min(page.len());
        out.extend_from_slice(&page[start.min(page.len())..end]);
        if payload_len > local {
            let overflow_at = start + local;
            let mut next = u32::from_be_bytes([
                *page.get(overflow_at).ok_or("sqlite overflow ptr")?,
                *page.get(overflow_at + 1).ok_or("sqlite overflow ptr")?,
                *page.get(overflow_at + 2).ok_or("sqlite overflow ptr")?,
                *page.get(overflow_at + 3).ok_or("sqlite overflow ptr")?,
            ]);
            let mut guard = 0usize;
            while next != 0 && out.len() < payload_len {
                guard += 1;
                if guard > self.pages.len() + 1 {
                    return Err("sqlite overflow cycle".to_string());
                }
                let opage = self.page(next).ok_or("sqlite overflow page")?;
                let following = u32::from_be_bytes([opage[0], opage[1], opage[2], opage[3]]);
                let take = (payload_len - out.len()).min(usable - 4);
                out.extend_from_slice(&opage[4..4 + take]);
                next = following;
            }
        }
        out.truncate(payload_len);
        Ok(out)
    }
}

fn decode_record(payload: &[u8]) -> Result<Vec<Value>, String> {
    let mut pos = 0usize;
    let header_len = varint(payload, &mut pos).ok_or("sqlite record header")? as usize;
    if header_len > payload.len() || header_len > MAX_FIELD_BYTES {
        return Err("sqlite record header size".to_string());
    }
    let mut serials = Vec::new();
    while pos < header_len {
        serials.push(varint(payload, &mut pos).ok_or("sqlite serial type")?);
        if serials.len() > 1024 {
            return Err("sqlite column count".to_string());
        }
    }
    let mut at = header_len;
    let mut values = Vec::with_capacity(serials.len());
    for serial in serials {
        let (len, value) = match serial {
            0 => (0, Value::Null),
            1 => (1, Value::Int(read_int(payload, at, 1))),
            2 => (2, Value::Int(read_int(payload, at, 2))),
            3 => (3, Value::Int(read_int(payload, at, 3))),
            4 => (4, Value::Int(read_int(payload, at, 4))),
            5 => (6, Value::Int(read_int(payload, at, 6))),
            6 => (8, Value::Int(read_int(payload, at, 8))),
            7 => {
                let mut buf = [0u8; 8];
                let end = (at + 8).min(payload.len());
                buf[..end.saturating_sub(at)].copy_from_slice(&payload[at.min(payload.len())..end]);
                (8, Value::Real(f64::from_be_bytes(buf)))
            }
            8 => (0, Value::Int(0)),
            9 => (0, Value::Int(1)),
            n if n >= 12 && n % 2 == 0 => {
                let len = ((n - 12) / 2) as usize;
                (len, Value::Blob(take_bytes(payload, at, len)))
            }
            n if n >= 13 => {
                let len = ((n - 13) / 2) as usize;
                (
                    len,
                    Value::Text(
                        String::from_utf8_lossy(&take_bytes(payload, at, len)).into_owned(),
                    ),
                )
            }
            _ => return Err("sqlite serial type".to_string()),
        };
        if len > MAX_FIELD_BYTES {
            return Err("sqlite field size".to_string());
        }
        at += len;
        values.push(value);
    }
    Ok(values)
}

fn take_bytes(payload: &[u8], at: usize, len: usize) -> Vec<u8> {
    let start = at.min(payload.len());
    let end = at.saturating_add(len).min(payload.len());
    payload[start..end].to_vec()
}

fn read_int(payload: &[u8], at: usize, len: usize) -> i64 {
    let mut value: i64 = 0;
    for i in 0..len {
        value = (value << 8) | *payload.get(at + i).unwrap_or(&0) as i64;
    }
    // Sign-extend.
    let shift = 64 - len * 8;
    (value << shift) >> shift
}

/// Column names from a CREATE TABLE statement, in order.
fn parse_columns(sql: &str) -> Vec<String> {
    let Some(open) = sql.find('(') else {
        return Vec::new();
    };
    let body = &sql[open + 1..];
    let mut parts: Vec<String> = Vec::new();
    let mut depth = 0i32;
    let mut current = String::new();
    let mut in_quote: Option<char> = None;
    for c in body.chars() {
        match in_quote {
            Some(q) => {
                current.push(c);
                if c == q {
                    in_quote = None;
                }
            }
            None => match c {
                '\'' | '"' | '`' => {
                    in_quote = Some(c);
                    current.push(c);
                }
                '(' => {
                    depth += 1;
                    current.push(c);
                }
                ')' => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                    current.push(c);
                }
                ',' if depth == 0 => {
                    parts.push(std::mem::take(&mut current));
                }
                c => current.push(c),
            },
        }
    }
    if !current.trim().is_empty() {
        parts.push(current);
    }
    let mut columns = Vec::new();
    for part in parts {
        let part = part.trim();
        let first = part
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim_matches(|c| matches!(c, '"' | '`' | '[' | ']'));
        let upper = first.to_ascii_uppercase();
        if matches!(
            upper.as_str(),
            "PRIMARY" | "FOREIGN" | "UNIQUE" | "CHECK" | "CONSTRAINT" | "KEY"
        ) || first.is_empty()
        {
            continue;
        }
        columns.push(first.to_string());
    }
    columns
}

struct Table {
    columns: Vec<String>,
    rows: Vec<(i64, Vec<Value>)>,
}

impl Table {
    fn get<'a>(&'a self, row: &'a (i64, Vec<Value>), column: &str) -> Option<&'a Value> {
        let idx = self.columns.iter().position(|c| c == column)?;
        // INTEGER PRIMARY KEY columns are stored as NULL; the
        // rowid carries the value.
        match row.1.get(idx) {
            Some(Value::Null) if column == "id" => None,
            other => other,
        }
    }
    fn id_of(&self, row: &(i64, Vec<Value>)) -> i64 {
        self.get(row, "id")
            .and_then(|v| v.as_i64())
            .unwrap_or(row.0)
    }
    fn text(&self, row: &(i64, Vec<Value>), column: &str) -> Option<String> {
        self.get(row, column).and_then(|v| v.as_text())
    }
}

/// Parse a Calibre `metadata.db` (and optional `-wal` bytes)
/// into books with formats and cover paths relative to the
/// library root.
pub fn parse_calibre_library(db: &[u8], wal: Option<&[u8]>) -> crate::Result<Vec<CalibreBook>> {
    crate::epub::guard_text(|| {
        let sqlite = Sqlite::open(db, wal)?;
        let schema = sqlite.scan_table(1)?;
        let mut tables: HashMap<String, Table> = HashMap::new();
        for (_, values) in &schema {
            let kind = values.first().and_then(|v| v.as_text()).unwrap_or_default();
            let name = values.get(1).and_then(|v| v.as_text()).unwrap_or_default();
            let root = values.get(3).and_then(|v| v.as_i64()).unwrap_or(0);
            let sql = values.get(4).and_then(|v| v.as_text()).unwrap_or_default();
            if kind != "table" || root <= 0 || name.starts_with("sqlite_") {
                continue;
            }
            let rows = sqlite.scan_table(root as u32)?;
            tables.insert(
                name,
                Table {
                    columns: parse_columns(&sql),
                    rows,
                },
            );
        }
        let books_table = tables.get("books").ok_or("calibre books table")?;

        // Lookup helpers over link tables.
        let names_by_id = |table: &str, column: &str| -> HashMap<i64, String> {
            let mut map = HashMap::new();
            if let Some(t) = tables.get(table) {
                for row in &t.rows {
                    if let Some(name) = t.text(row, column) {
                        map.insert(t.id_of(row), name);
                    }
                }
            }
            map
        };
        let authors = names_by_id("authors", "name");
        let series_names = names_by_id("series", "name");
        let tag_names = names_by_id("tags", "name");
        let publisher_names = names_by_id("publishers", "name");
        let language_names = names_by_id("languages", "lang_code");

        let linked = |table: &str, value_column: &str| -> HashMap<i64, Vec<i64>> {
            let mut map: HashMap<i64, Vec<i64>> = HashMap::new();
            if let Some(t) = tables.get(table) {
                for row in &t.rows {
                    if let (Some(book), Some(value)) = (
                        t.get(row, "book").and_then(|v| v.as_i64()),
                        t.get(row, value_column).and_then(|v| v.as_i64()),
                    ) {
                        map.entry(book).or_default().push(value);
                    }
                }
            }
            map
        };
        let book_authors = linked("books_authors_link", "author");
        let book_series = linked("books_series_link", "series");
        let book_tags = linked("books_tags_link", "tag");
        let book_publishers = linked("books_publishers_link", "publisher");
        let book_languages = linked("books_languages_link", "lang_code");

        let mut descriptions: HashMap<i64, String> = HashMap::new();
        if let Some(t) = tables.get("comments") {
            for row in &t.rows {
                if let (Some(book), Some(text)) = (
                    t.get(row, "book").and_then(|v| v.as_i64()),
                    t.text(row, "text"),
                ) {
                    descriptions.insert(book, text);
                }
            }
        }
        let mut identifiers: HashMap<i64, Vec<(String, String)>> = HashMap::new();
        if let Some(t) = tables.get("identifiers") {
            for row in &t.rows {
                if let (Some(book), Some(kind), Some(value)) = (
                    t.get(row, "book").and_then(|v| v.as_i64()),
                    t.text(row, "type"),
                    t.text(row, "val"),
                ) {
                    identifiers.entry(book).or_default().push((kind, value));
                }
            }
        }
        let mut formats: HashMap<i64, Vec<(String, String)>> = HashMap::new();
        if let Some(t) = tables.get("data") {
            for row in &t.rows {
                if let (Some(book), Some(format), Some(name)) = (
                    t.get(row, "book").and_then(|v| v.as_i64()),
                    t.text(row, "format"),
                    t.text(row, "name"),
                ) {
                    formats.entry(book).or_default().push((format, name));
                }
            }
        }

        let resolve = |ids: Option<&Vec<i64>>, names: &HashMap<i64, String>| -> Vec<String> {
            ids.map(|ids| ids.iter().filter_map(|id| names.get(id).cloned()).collect())
                .unwrap_or_default()
        };

        let mut books = Vec::new();
        for row in &books_table.rows {
            let id = books_table.id_of(row);
            let relative_dir = books_table.text(row, "path").unwrap_or_default();
            // フォルダーの外を指す行は、本として返さない。
            if !is_library_relative(&relative_dir) {
                continue;
            }
            let book_formats = formats
                .get(&id)
                .map(|list| {
                    list.iter()
                        .map(|(format, name)| CalibreFormat {
                            format: format.clone(),
                            relative_path: format!(
                                "{relative_dir}/{name}.{}",
                                format.to_ascii_lowercase()
                            ),
                        })
                        .filter(|f| is_library_relative(&f.relative_path))
                        .collect()
                })
                .unwrap_or_default();
            let has_cover = books_table
                .get(row, "has_cover")
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
                != 0;
            books.push(CalibreBook {
                id,
                title: books_table.text(row, "title").unwrap_or_default(),
                // Calibre escapes commas in author names as '|'.
                authors: resolve(book_authors.get(&id), &authors)
                    .into_iter()
                    .map(|a| a.replace('|', ","))
                    .collect(),
                series: resolve(book_series.get(&id), &series_names)
                    .into_iter()
                    .next(),
                series_index: books_table
                    .get(row, "series_index")
                    .and_then(|v| v.as_f64()),
                tags: resolve(book_tags.get(&id), &tag_names),
                publisher: resolve(book_publishers.get(&id), &publisher_names)
                    .into_iter()
                    .next(),
                language: resolve(book_languages.get(&id), &language_names)
                    .into_iter()
                    .next(),
                description: descriptions.get(&id).cloned(),
                identifiers: identifiers.get(&id).cloned().unwrap_or_default(),
                cover_relative_path: has_cover.then(|| format!("{relative_dir}/cover.jpg")),
                relative_dir,
                formats: book_formats,
            });
            if books.len() > MAX_ROWS {
                return Err("calibre book count".to_string());
            }
        }
        books.sort_by_key(|b| b.id);
        Ok(books)
    })
}

/// Read a Calibre library directory (`metadata.db` plus its
/// `-wal` sidecar when present).
pub fn open_calibre_library(dir: &Path) -> crate::Result<Vec<CalibreBook>> {
    crate::epub::guard(|| {
        let db_path: PathBuf = dir.join("metadata.db");
        // 読む前に大きさを確かめる（巨大なファイルを丸ごとメモリに読まない）。
        let too_big =
            |path: &Path| std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_DB_BYTES as u64);
        if too_big(&db_path) {
            return Err(crate::Error::from_text(
                "calibre metadata.db: too large".to_string(),
            ));
        }
        let db = std::fs::read(&db_path)
            .map_err(|e| crate::Error::from_text(format!("calibre metadata.db: {e}")))?;
        let wal_path = dir.join("metadata.db-wal");
        let wal = if too_big(&wal_path) {
            None
        } else {
            std::fs::read(wal_path).ok()
        };
        parse_calibre_library(&db, wal.as_deref())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a minimal SQLite database by hand: page size 512,
    /// schema + books/authors/link/data tables. This keeps the
    /// fixture self-generated without a SQLite tool.
    fn build_db() -> Vec<u8> {
        build_db_with("Author/Self Book (1)", "Self Book - Author")
    }

    fn build_db_with(path: &str, format_name: &str) -> Vec<u8> {
        // We instead generate with a tiny writer below.
        let mut db = DbBuilder::new(4096);
        db.add_table(
            "books",
            "CREATE TABLE books (id INTEGER PRIMARY KEY, title TEXT, path TEXT, series_index REAL, has_cover INTEGER)",
            vec![
                vec![Value::Null, text("自前の本"), text(path), Value::Real(1.0), Value::Int(1)],
            ],
        );
        db.add_table(
            "authors",
            "CREATE TABLE authors (id INTEGER PRIMARY KEY, name TEXT)",
            vec![vec![Value::Null, text("自前| 太郎")]],
        );
        db.add_table(
            "books_authors_link",
            "CREATE TABLE books_authors_link (id INTEGER PRIMARY KEY, book INTEGER, author INTEGER)",
            vec![vec![Value::Null, Value::Int(1), Value::Int(1)]],
        );
        db.add_table(
            "data",
            "CREATE TABLE data (id INTEGER PRIMARY KEY, book INTEGER, format TEXT, name TEXT)",
            vec![
                vec![Value::Null, Value::Int(1), text("EPUB"), text(format_name)],
                vec![Value::Null, Value::Int(1), text("PDF"), text(format_name)],
            ],
        );
        db.finish()
    }

    fn text(s: &str) -> Value {
        Value::Text(s.to_string())
    }

    struct DbBuilder {
        page_size: usize,
        tables: Vec<(String, String, Vec<Vec<Value>>)>,
    }

    impl DbBuilder {
        fn new(page_size: usize) -> Self {
            DbBuilder {
                page_size,
                tables: Vec::new(),
            }
        }
        fn add_table(&mut self, name: &str, sql: &str, rows: Vec<Vec<Value>>) {
            self.tables.push((name.to_string(), sql.to_string(), rows));
        }
        fn finish(self) -> Vec<u8> {
            // Page 1 = schema, then one leaf page per table.
            let page_size = self.page_size;
            let page_count = 1 + self.tables.len();
            let mut db = vec![0u8; page_size * page_count];
            db[..16].copy_from_slice(b"SQLite format 3\0");
            db[16..18].copy_from_slice(&(page_size as u16).to_be_bytes());
            db[18] = 1;
            db[19] = 1;
            db[21] = 64;
            db[22] = 32;
            db[23] = 32;
            db[28..32].copy_from_slice(&(page_count as u32).to_be_bytes());
            db[56..60].copy_from_slice(&1u32.to_be_bytes());
            // Schema rows.
            let schema_rows: Vec<Vec<Value>> = self
                .tables
                .iter()
                .enumerate()
                .map(|(i, (name, sql, _))| {
                    vec![
                        text("table"),
                        text(name),
                        text(name),
                        Value::Int(i as i64 + 2),
                        text(sql),
                    ]
                })
                .collect();
            write_leaf(&mut db, page_size, 1, 100, &schema_rows);
            for (i, (_, _, rows)) in self.tables.iter().enumerate() {
                write_leaf(&mut db, page_size, i + 2, 0, rows);
            }
            db
        }
    }

    fn write_leaf(
        db: &mut [u8],
        page_size: usize,
        page_no: usize,
        header_at: usize,
        rows: &[Vec<Value>],
    ) {
        let base = (page_no - 1) * page_size;
        let page = &mut db[base..base + page_size];
        page[header_at] = 0x0D;
        page[header_at + 3..header_at + 5].copy_from_slice(&(rows.len() as u16).to_be_bytes());
        let mut content_at = page_size;
        let mut ptrs = Vec::new();
        for (rowid, values) in rows.iter().enumerate() {
            let record = encode_record(values);
            let mut cell = Vec::new();
            write_varint(&mut cell, record.len() as u64);
            write_varint(&mut cell, rowid as u64 + 1);
            cell.extend_from_slice(&record);
            content_at -= cell.len();
            page[content_at..content_at + cell.len()].copy_from_slice(&cell);
            ptrs.push(content_at as u16);
        }
        page[header_at + 5..header_at + 7].copy_from_slice(&(content_at as u16).to_be_bytes());
        for (i, ptr) in ptrs.iter().enumerate() {
            let at = header_at + 8 + i * 2;
            page[at..at + 2].copy_from_slice(&ptr.to_be_bytes());
        }
    }

    fn write_varint(out: &mut Vec<u8>, mut value: u64) {
        let mut tmp = Vec::new();
        loop {
            tmp.push((value & 0x7F) as u8);
            value >>= 7;
            if value == 0 {
                break;
            }
        }
        tmp.reverse();
        for (i, b) in tmp.iter().enumerate() {
            out.push(if i + 1 < tmp.len() { b | 0x80 } else { *b });
        }
    }

    fn encode_record(values: &[Value]) -> Vec<u8> {
        let mut serials = Vec::new();
        let mut body = Vec::new();
        for value in values {
            match value {
                Value::Null => serials.push(0),
                Value::Int(i) => {
                    serials.push(4);
                    body.extend_from_slice(&(*i as i32).to_be_bytes());
                }
                Value::Real(r) => {
                    serials.push(7);
                    body.extend_from_slice(&r.to_be_bytes());
                }
                Value::Text(s) => {
                    serials.push(13 + s.len() as u64 * 2);
                    body.extend_from_slice(s.as_bytes());
                }
                Value::Blob(b) => {
                    serials.push(12 + b.len() as u64 * 2);
                    body.extend_from_slice(b);
                }
            }
        }
        let mut header = Vec::new();
        for serial in &serials {
            write_varint(&mut header, *serial);
        }
        let mut out = Vec::new();
        write_varint(&mut out, (header.len() + 1) as u64);
        out.extend_from_slice(&header);
        out.extend_from_slice(&body);
        out
    }

    #[test]
    fn calibre_library_parses() {
        let books = parse_calibre_library(&build_db(), None).unwrap();
        assert_eq!(books.len(), 1);
        let book = &books[0];
        assert_eq!(book.title, "自前の本");
        assert_eq!(book.authors, vec!["自前, 太郎"]);
        assert_eq!(book.formats.len(), 2);
        assert_eq!(
            book.formats[0].relative_path,
            "Author/Self Book (1)/Self Book - Author.epub"
        );
        assert_eq!(
            book.cover_relative_path.as_deref(),
            Some("Author/Self Book (1)/cover.jpg")
        );
        assert!(parse_calibre_library(b"garbage", None).is_err());
    }

    #[test]
    fn paths_that_leave_the_library_folder_are_not_returned() {
        for path in [
            "../../etc",
            "Author/../../x",
            "/etc",
            "",
            "C:Users/x",
            "a\\b",
            "a/b:stream",
            "a\0b",
        ] {
            let books =
                parse_calibre_library(&build_db_with(path, "Self Book - Author"), None).unwrap();
            assert!(books.is_empty(), "{path:?} was returned: {books:?}");
        }
        // 本のフォルダーは安全でも、形式のファイル名がフォルダーの外を指すなら、その形式だけを外す。
        let books = parse_calibre_library(
            &build_db_with("Author/Self Book (1)", "../../../outside"),
            None,
        )
        .unwrap();
        assert_eq!(books.len(), 1);
        assert!(books[0].formats.is_empty());
        // ふつうのパスは今までどおり返る。
        assert_eq!(
            parse_calibre_library(&build_db(), None).unwrap()[0]
                .formats
                .len(),
            2
        );
    }

    #[test]
    fn a_library_folder_with_a_huge_metadata_db_is_refused_before_it_is_read() {
        let dir = std::env::temp_dir().join(format!("hayate-calibre-big-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("metadata.db");
        let file = std::fs::File::create(&db).unwrap();
        // 疎なファイルで、読むと 512 MiB を超えるが、ディスクはほとんど使わない。
        file.set_len(MAX_DB_BYTES as u64 + 1).unwrap();
        drop(file);
        let err = open_calibre_library(&dir).unwrap_err();
        std::fs::remove_dir_all(&dir).ok();
        assert!(err.to_string().contains("too large"), "{err}");
    }
}
