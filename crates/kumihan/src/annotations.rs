//! Bookmarks and markers, persisted as JSON.
//!
//! Positions are stored as EPUB CFIs (the standard form), so a
//! set survives reflow and can move between readers. Colour and
//! memo ride along; markers also keep the quoted text so the
//! host can show/search them without opening the book.
//!
//! JSON is hand-written (no serde in core): the serializer
//! escapes properly, the parser is bounded (input size, depth,
//! counts, field lengths) because annotation files may come
//! from sync/import and are untrusted input.

use crate::cfi::{self, CfiRange};
use crate::epub::{self, Book};
use crate::{BookPosition, CharOffset, Color, Highlight};

/// Version written to the `version` field of the JSON of an [`AnnotationSet`].
pub const ANNOTATION_FORMAT_VERSION: u32 = 1;

const MAX_JSON_BYTES: usize = 4 * 1024 * 1024;
const MAX_JSON_DEPTH: usize = 32;
const MAX_ANNOTATIONS: usize = 10_000;
const MAX_ID_CHARS: usize = 128;
const MAX_CFI_CHARS: usize = 8192;
const MAX_LABEL_CHARS: usize = 1024;
const MAX_NOTE_CHARS: usize = 8192;
const MAX_TEXT_CHARS: usize = 8192;
const MAX_CREATED_CHARS: usize = 64;

/// A saved reading position the reader can return to: a place in the book with a label, a note and a colour. Stored as an EPUB CFI, so it survives a new layout.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Bookmark {
    /// Host-assigned stable id (UUID etc.).
    pub id: String,
    /// EPUB CFI of the position.
    pub cfi: String,
    /// Short title to show in a list.
    pub label: String,
    /// Free-text note of the reader.
    pub note: String,
    /// Colour of the bookmark, if any.
    pub color: Option<Color>,
    /// RFC 3339 timestamp string, host-assigned.
    pub created_at: String,
}

/// A highlighted span of text with an optional note. Stored as an EPUB range CFI.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Marker {
    /// Host-assigned stable id (UUID etc.).
    pub id: String,
    /// EPUB range CFI of the marked span.
    pub cfi: String,
    /// RGBA marker colour.
    pub color: Color,
    /// Free-text note of the reader.
    pub note: String,
    /// Quoted marked text (same-chapter spans).
    pub text: String,
    /// RFC 3339 timestamp string, host-assigned.
    pub created_at: String,
}

/// The bookmarks and markers of one book, saved as JSON with [`AnnotationSet::to_json`] and read back with [`AnnotationSet::from_json`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct AnnotationSet {
    /// Version of the JSON format ([`ANNOTATION_FORMAT_VERSION`] when written by this crate).
    pub version: u32,
    /// `dc:identifier` of the book the set belongs to.
    pub book_id: Option<String>,
    /// The bookmarks.
    pub bookmarks: Vec<Bookmark>,
    /// The markers.
    pub markers: Vec<Marker>,
}

/// Why annotation JSON could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum AnnotationError {
    /// Malformed JSON or schema violation (message for logs).
    Invalid(String),
    /// Format version this build does not understand.
    UnsupportedVersion(u32),
}

impl std::fmt::Display for AnnotationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AnnotationError::Invalid(msg) => write!(f, "invalid annotation data: {msg}"),
            AnnotationError::UnsupportedVersion(v) => {
                write!(f, "unsupported annotation format version {v}")
            }
        }
    }
}

impl std::error::Error for AnnotationError {}

impl Bookmark {
    /// Bookmark at a chapter + char offset; generates the CFI.
    pub fn at(
        book: &Book,
        chapter_index: usize,
        char_offset: CharOffset,
        id: impl Into<String>,
        label: impl Into<String>,
        created_at: impl Into<String>,
    ) -> Option<Bookmark> {
        Some(Bookmark {
            id: id.into(),
            cfi: cfi::cfi_for_position(book, chapter_index, char_offset)?,
            label: label.into(),
            note: String::new(),
            color: None,
            created_at: created_at.into(),
        })
    }

    /// The position the bookmark points at in `book`, or `None` when the CFI does not resolve.
    pub fn resolve(&self, book: &Book) -> Option<BookPosition> {
        cfi::resolve_cfi(book, &self.cfi)
    }
}

impl Marker {
    /// Marker over a span; generates the range CFI and quotes
    /// the marked text when the span is within one chapter.
    pub fn for_range(
        book: &Book,
        start: BookPosition,
        end: BookPosition,
        id: impl Into<String>,
        color: Color,
        created_at: impl Into<String>,
    ) -> Option<Marker> {
        let cfi = cfi::cfi_for_range(book, start, end)?;
        let text = if start.chapter_index == end.chapter_index {
            book.chapters.get(start.chapter_index).map(|chapter| {
                let plain: Vec<char> = epub::chapter_plain_text(chapter).chars().collect();
                let lo = start
                    .char_offset
                    .min(end.char_offset)
                    .get()
                    .min(plain.len());
                let hi = start
                    .char_offset
                    .max(end.char_offset)
                    .get()
                    .min(plain.len());
                plain[lo..hi].iter().collect::<String>()
            })
        } else {
            None
        }
        .unwrap_or_default();
        Some(Marker {
            id: id.into(),
            cfi,
            color,
            note: String::new(),
            text,
            created_at: created_at.into(),
        })
    }

    /// The range the marker covers in `book`, or `None` when the CFI does not resolve.
    pub fn resolve_range(&self, book: &Book) -> Option<CfiRange> {
        cfi::resolve_cfi_range(book, &self.cfi)
    }

    /// Layout highlight for this marker, when it resolves to a
    /// span inside one chapter. Cross-chapter spans return
    /// `None` here; use [`Marker::highlights`] for those.
    pub fn highlight(&self, book: &Book) -> Option<Highlight> {
        let range = self.resolve_range(book)?;
        if range.start.chapter_index != range.end.chapter_index {
            return None;
        }
        Some(Highlight {
            chapter_index: range.start.chapter_index,
            char_start: range.start.char_offset.min(range.end.char_offset),
            char_end: range.start.char_offset.max(range.end.char_offset),
            color: self.color.to_array().into(),
        })
    }

    /// Layout highlights for this marker, splitting a
    /// cross-chapter span at chapter boundaries: the first
    /// chapter from the start offset to its end, whole middle
    /// chapters, and the last chapter up to the end offset.
    /// Empty pieces are dropped; unresolvable markers yield an
    /// empty vec.
    pub fn highlights(&self, book: &Book) -> Vec<Highlight> {
        let Some(range) = self.resolve_range(book) else {
            return Vec::new();
        };
        let (start, end) = if (range.start.chapter_index, range.start.char_offset)
            <= (range.end.chapter_index, range.end.char_offset)
        {
            (range.start, range.end)
        } else {
            (range.end, range.start)
        };
        let mut out = Vec::new();
        for chapter_index in start.chapter_index..=end.chapter_index {
            let Some(chapter) = book.chapters.get(chapter_index) else {
                continue;
            };
            let chapter_len = epub::chapter_plain_text(chapter).chars().count();
            let char_start = if chapter_index == start.chapter_index {
                start.char_offset.min(CharOffset(chapter_len))
            } else {
                CharOffset(0)
            };
            let char_end = if chapter_index == end.chapter_index {
                end.char_offset.min(CharOffset(chapter_len))
            } else {
                CharOffset(chapter_len)
            };
            if char_start < char_end {
                out.push(Highlight {
                    chapter_index,
                    char_start,
                    char_end,
                    color: self.color.to_array().into(),
                });
            }
        }
        out
    }
}

impl AnnotationSet {
    /// An empty set for `book`, carrying its identifier.
    pub fn new(book: &Book) -> AnnotationSet {
        AnnotationSet {
            version: ANNOTATION_FORMAT_VERSION,
            book_id: book.metadata.identifier.clone(),
            bookmarks: Vec::new(),
            markers: Vec::new(),
        }
    }

    /// All markers as layout highlights. Cross-chapter markers
    /// are split at chapter boundaries; unresolvable markers
    /// are skipped.
    pub fn highlights(&self, book: &Book) -> Vec<Highlight> {
        self.markers
            .iter()
            .flat_map(|m| m.highlights(book))
            .collect()
    }

    /// Export bookmarks and markers as Markdown for reading
    /// notes: quoted marker text as blockquotes, memos below,
    /// CFI kept in an HTML comment so the export stays
    /// machine-traceable. When `book` is given, entries are
    /// grouped under the governing table-of-contents label.
    pub fn to_markdown(&self, book_title: &str, book: Option<&Book>) -> String {
        fn esc(s: &str) -> String {
            // `<`・`>`・`&` は実体参照にする（Markdown を HTML として表示するアプリで、
            // 他人が作ったしおりの文字がタグとして効かないように）。
            s.replace('\\', "\\\\")
                .replace('[', "\\[")
                .replace(']', "\\]")
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
        }
        // HTML コメントの中に入れる位置情報。`--` があるとコメントが閉じてしまうので、
        // 続く `-` を 1 つにまとめ、位置情報に現れない `<`・`>` は外す。
        fn comment_safe(cfi: &str) -> String {
            let mut s = cfi.replace(['<', '>'], "");
            while s.contains("--") {
                s = s.replace("--", "-");
            }
            s
        }
        let chapter_label = |cfi: &str| -> Option<String> {
            let book = book?;
            let pos = cfi::resolve_cfi(book, cfi)
                .or_else(|| cfi::resolve_cfi_range(book, cfi).map(|r| r.start))?;
            crate::catalog::toc_entry_at(book, pos.chapter_index, pos.char_offset)
                .map(|e| e.label.clone())
        };
        let mut out = String::new();
        out.push_str(&format!("# {}\n\n", esc(book_title)));
        if !self.markers.is_empty() {
            out.push_str("## マーカー\n\n");
            let mut last_label: Option<String> = None;
            for m in &self.markers {
                if let Some(label) = chapter_label(&m.cfi) {
                    if last_label.as_deref() != Some(&label) {
                        out.push_str(&format!("### {}\n\n", esc(&label)));
                        last_label = Some(label);
                    }
                }
                for line in m.text.lines() {
                    out.push_str(&format!("> {}\n", esc(line)));
                }
                if !m.note.is_empty() {
                    out.push_str(&format!("\n{}\n", esc(&m.note)));
                }
                out.push_str(&format!("\n<!-- {} -->\n\n", comment_safe(&m.cfi)));
            }
        }
        if !self.bookmarks.is_empty() {
            out.push_str("## しおり\n\n");
            for b in &self.bookmarks {
                let label = if b.label.is_empty() {
                    chapter_label(&b.cfi).unwrap_or_else(|| "しおり".to_string())
                } else {
                    b.label.clone()
                };
                out.push_str(&format!("- {}", esc(&label)));
                if !b.note.is_empty() {
                    out.push_str(&format!(": {}", esc(&b.note)));
                }
                out.push_str(&format!(" <!-- {} -->\n", comment_safe(&b.cfi)));
            }
            out.push('\n');
        }
        out
    }

    /// Annotations as a standalone HTML document (markers as
    /// blockquotes, bookmarks as a list), for sharing outside
    /// the reader. All text is escaped.
    pub fn to_html(&self, book_title: &str) -> String {
        fn esc(s: &str) -> String {
            s.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('"', "&quot;")
        }
        let mut out = String::new();
        out.push_str("<!DOCTYPE html>\n<html lang=\"ja\"><head><meta charset=\"utf-8\">");
        out.push_str(&format!(
            "<title>{}</title></head><body>\n",
            esc(book_title)
        ));
        out.push_str(&format!("<h1>{}</h1>\n", esc(book_title)));
        if !self.markers.is_empty() {
            out.push_str("<h2>マーカー</h2>\n");
            for m in &self.markers {
                out.push_str(&format!("<blockquote data-cfi=\"{}\">", esc(&m.cfi)));
                for line in m.text.lines() {
                    out.push_str(&format!("<p>{}</p>", esc(line)));
                }
                if !m.note.is_empty() {
                    out.push_str(&format!("<p class=\"note\">{}</p>", esc(&m.note)));
                }
                out.push_str("</blockquote>\n");
            }
        }
        if !self.bookmarks.is_empty() {
            out.push_str("<h2>しおり</h2>\n<ul>\n");
            for b in &self.bookmarks {
                let label = if b.label.is_empty() {
                    "しおり"
                } else {
                    &b.label
                };
                out.push_str(&format!(
                    "<li data-cfi=\"{}\">{}</li>\n",
                    esc(&b.cfi),
                    esc(label)
                ));
                if !b.note.is_empty() {
                    out.push_str(&format!("<p class=\"note\">{}</p>\n", esc(&b.note)));
                }
            }
            out.push_str("</ul>\n");
        }
        out.push_str("</body></html>\n");
        out
    }

    /// Annotations as CSV (type,id,cfi,label,text,note,color,
    /// created_at), RFC 4180 quoting, for spreadsheets and
    /// other tools.
    pub fn to_csv(&self) -> String {
        fn field(s: &str) -> String {
            // 表計算ソフトで開いたときに式として解釈される欄（`=`・`+`・`-`・`@`・タブ・復帰で
            // 始まるもの）は、先頭に `'` を足して文字列にする。
            let s = if s.starts_with(['=', '+', '-', '@', '\t', '\r']) {
                format!("'{s}")
            } else {
                s.to_string()
            };
            if s.contains([',', '"', '\n', '\r']) {
                format!("\"{}\"", s.replace('"', "\"\""))
            } else {
                s
            }
        }
        fn color(c: Color) -> String {
            format!("#{:02x}{:02x}{:02x}{:02x}", c.r, c.g, c.b, c.a)
        }
        let mut out = String::from("type,id,cfi,label,text,note,color,created_at\r\n");
        for m in &self.markers {
            out.push_str(&format!(
                "marker,{},{},,{},{},{},{}\r\n",
                field(&m.id),
                field(&m.cfi),
                field(&m.text),
                field(&m.note),
                color(m.color),
                field(&m.created_at)
            ));
        }
        for b in &self.bookmarks {
            out.push_str(&format!(
                "bookmark,{},{},{},,{},{},{}\r\n",
                field(&b.id),
                field(&b.cfi),
                field(&b.label),
                field(&b.note),
                b.color.map(color).unwrap_or_default(),
                field(&b.created_at)
            ));
        }
        out
    }

    /// The set as JSON, with the keys in a fixed order.
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        out.push_str("{\n  \"version\": ");
        out.push_str(&self.version.to_string());
        out.push_str(",\n  \"book_id\": ");
        match &self.book_id {
            Some(id) => push_json_string(&mut out, id),
            None => out.push_str("null"),
        }
        out.push_str(",\n  \"bookmarks\": [");
        for (i, b) in self.bookmarks.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str("\n    {\"id\": ");
            push_json_string(&mut out, &b.id);
            out.push_str(", \"cfi\": ");
            push_json_string(&mut out, &b.cfi);
            out.push_str(", \"label\": ");
            push_json_string(&mut out, &b.label);
            out.push_str(", \"note\": ");
            push_json_string(&mut out, &b.note);
            out.push_str(", \"color\": ");
            match b.color {
                Some(c) => push_json_color(&mut out, c),
                None => out.push_str("null"),
            }
            out.push_str(", \"created_at\": ");
            push_json_string(&mut out, &b.created_at);
            out.push('}');
        }
        if !self.bookmarks.is_empty() {
            out.push_str("\n  ");
        }
        out.push_str("],\n  \"markers\": [");
        for (i, m) in self.markers.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str("\n    {\"id\": ");
            push_json_string(&mut out, &m.id);
            out.push_str(", \"cfi\": ");
            push_json_string(&mut out, &m.cfi);
            out.push_str(", \"color\": ");
            push_json_color(&mut out, m.color);
            out.push_str(", \"note\": ");
            push_json_string(&mut out, &m.note);
            out.push_str(", \"text\": ");
            push_json_string(&mut out, &m.text);
            out.push_str(", \"created_at\": ");
            push_json_string(&mut out, &m.created_at);
            out.push('}');
        }
        if !self.markers.is_empty() {
            out.push_str("\n  ");
        }
        out.push_str("]\n}\n");
        out
    }

    /// Read a set from JSON. The input is untrusted: its size, depth, counts and field lengths are bounded, and a violation is an [`AnnotationError`].
    pub fn from_json(json: &str) -> Result<AnnotationSet, AnnotationError> {
        if json.len() > MAX_JSON_BYTES {
            return Err(AnnotationError::Invalid("input too large".to_string()));
        }
        let value = JsonParser::new(json).parse()?;
        let obj = as_object(&value)?;
        let version = get(obj, "version")
            .and_then(as_u32)
            .ok_or_else(|| invalid("missing version"))?;
        if version != ANNOTATION_FORMAT_VERSION {
            return Err(AnnotationError::UnsupportedVersion(version));
        }
        let book_id = match get(obj, "book_id") {
            None | Some(Json::Null) => None,
            Some(v) => Some(check_len(as_string(v)?, MAX_CFI_CHARS, "book_id")?),
        };
        let mut bookmarks = Vec::new();
        if let Some(items) = get(obj, "bookmarks") {
            for item in as_array(items)? {
                if bookmarks.len() >= MAX_ANNOTATIONS {
                    return Err(invalid("too many bookmarks"));
                }
                let o = as_object(item)?;
                bookmarks.push(Bookmark {
                    id: check_len(req_string(o, "id")?, MAX_ID_CHARS, "id")?,
                    cfi: check_len(req_string(o, "cfi")?, MAX_CFI_CHARS, "cfi")?,
                    label: check_len(opt_string(o, "label")?, MAX_LABEL_CHARS, "label")?,
                    note: check_len(opt_string(o, "note")?, MAX_NOTE_CHARS, "note")?,
                    color: match get(o, "color") {
                        None | Some(Json::Null) => None,
                        Some(v) => Some(as_color(v)?),
                    },
                    created_at: check_len(
                        opt_string(o, "created_at")?,
                        MAX_CREATED_CHARS,
                        "created_at",
                    )?,
                });
            }
        }
        let mut markers = Vec::new();
        if let Some(items) = get(obj, "markers") {
            for item in as_array(items)? {
                if markers.len() >= MAX_ANNOTATIONS {
                    return Err(invalid("too many markers"));
                }
                let o = as_object(item)?;
                markers.push(Marker {
                    id: check_len(req_string(o, "id")?, MAX_ID_CHARS, "id")?,
                    cfi: check_len(req_string(o, "cfi")?, MAX_CFI_CHARS, "cfi")?,
                    color: match get(o, "color") {
                        Some(v) => as_color(v)?,
                        None => Color::rgba(255, 235, 120, 255),
                    },
                    note: check_len(opt_string(o, "note")?, MAX_NOTE_CHARS, "note")?,
                    text: check_len(opt_string(o, "text")?, MAX_TEXT_CHARS, "text")?,
                    created_at: check_len(
                        opt_string(o, "created_at")?,
                        MAX_CREATED_CHARS,
                        "created_at",
                    )?,
                });
            }
        }
        Ok(AnnotationSet {
            version,
            book_id,
            bookmarks,
            markers,
        })
    }
}

fn invalid(msg: &str) -> AnnotationError {
    AnnotationError::Invalid(msg.to_string())
}

fn check_len(s: String, max_chars: usize, field: &str) -> Result<String, AnnotationError> {
    if s.chars().count() > max_chars {
        return Err(invalid(&format!("{field} too long")));
    }
    Ok(s)
}

fn push_json_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn push_json_color(out: &mut String, color: Color) {
    out.push_str(&format!(
        "[{}, {}, {}, {}]",
        color.r, color.g, color.b, color.a
    ));
}

// ---------- minimal bounded JSON parser ----------

#[derive(Debug)]
#[allow(dead_code)] // Bool payload is parsed for validity, not read
enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(input: &'a str) -> Self {
        JsonParser {
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    fn parse(mut self) -> Result<Json, AnnotationError> {
        let value = self.value(0)?;
        self.skip_ws();
        if self.pos != self.bytes.len() {
            return Err(invalid("trailing data"));
        }
        Ok(value)
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len()
            && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\n' | b'\r')
        {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Result<u8, AnnotationError> {
        self.skip_ws();
        self.bytes
            .get(self.pos)
            .copied()
            .ok_or_else(|| invalid("unexpected end"))
    }

    fn expect(&mut self, byte: u8) -> Result<(), AnnotationError> {
        if self.peek()? == byte {
            self.pos += 1;
            Ok(())
        } else {
            Err(invalid("unexpected character"))
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json, AnnotationError> {
        if depth > MAX_JSON_DEPTH {
            return Err(invalid("nesting too deep"));
        }
        match self.peek()? {
            b'{' => {
                self.pos += 1;
                let mut obj = Vec::new();
                if self.peek()? == b'}' {
                    self.pos += 1;
                    return Ok(Json::Obj(obj));
                }
                loop {
                    let key = match self.value(depth + 1)? {
                        Json::Str(s) => s,
                        _ => return Err(invalid("object key must be string")),
                    };
                    self.expect(b':')?;
                    let val = self.value(depth + 1)?;
                    obj.push((key, val));
                    match self.peek()? {
                        b',' => self.pos += 1,
                        b'}' => {
                            self.pos += 1;
                            return Ok(Json::Obj(obj));
                        }
                        _ => return Err(invalid("expected , or }")),
                    }
                }
            }
            b'[' => {
                self.pos += 1;
                let mut arr = Vec::new();
                if self.peek()? == b']' {
                    self.pos += 1;
                    return Ok(Json::Arr(arr));
                }
                loop {
                    arr.push(self.value(depth + 1)?);
                    if arr.len() > MAX_ANNOTATIONS + 16 {
                        return Err(invalid("array too large"));
                    }
                    match self.peek()? {
                        b',' => self.pos += 1,
                        b']' => {
                            self.pos += 1;
                            return Ok(Json::Arr(arr));
                        }
                        _ => return Err(invalid("expected , or ]")),
                    }
                }
            }
            b'"' => Ok(Json::Str(self.string()?)),
            b't' => self.literal("true", Json::Bool(true)),
            b'f' => self.literal("false", Json::Bool(false)),
            b'n' => self.literal("null", Json::Null),
            _ => self.number(),
        }
    }

    fn literal(&mut self, word: &str, value: Json) -> Result<Json, AnnotationError> {
        if self.bytes[self.pos..].starts_with(word.as_bytes()) {
            self.pos += word.len();
            Ok(value)
        } else {
            Err(invalid("bad literal"))
        }
    }

    fn number(&mut self) -> Result<Json, AnnotationError> {
        let start = self.pos;
        while self.pos < self.bytes.len()
            && matches!(
                self.bytes[self.pos],
                b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E'
            )
        {
            self.pos += 1;
        }
        let text =
            std::str::from_utf8(&self.bytes[start..self.pos]).map_err(|_| invalid("bad number"))?;
        text.parse::<f64>()
            .map(Json::Num)
            .map_err(|_| invalid("bad number"))
    }

    fn string(&mut self) -> Result<String, AnnotationError> {
        self.expect(b'"')?;
        let mut out = String::new();
        loop {
            let byte = *self
                .bytes
                .get(self.pos)
                .ok_or_else(|| invalid("unterminated string"))?;
            match byte {
                b'"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                b'\\' => {
                    self.pos += 1;
                    let esc = *self
                        .bytes
                        .get(self.pos)
                        .ok_or_else(|| invalid("unterminated escape"))?;
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let cp = self.hex4()?;
                            if (0xD800..0xDC00).contains(&cp) {
                                // Surrogate pair.
                                if self.bytes[self.pos..].starts_with(b"\\u") {
                                    self.pos += 2;
                                    let lo = self.hex4()?;
                                    let combined =
                                        0x10000 + ((cp - 0xD800) << 10) + lo.saturating_sub(0xDC00);
                                    out.push(char::from_u32(combined).unwrap_or('\u{fffd}'));
                                } else {
                                    out.push('\u{fffd}');
                                }
                            } else {
                                out.push(char::from_u32(cp).unwrap_or('\u{fffd}'));
                            }
                        }
                        _ => return Err(invalid("bad escape")),
                    }
                }
                _ => {
                    // Copy one UTF-8 char.
                    let rest = std::str::from_utf8(&self.bytes[self.pos..])
                        .map_err(|_| invalid("bad utf-8"))?;
                    let c = rest.chars().next().ok_or_else(|| invalid("bad utf-8"))?;
                    if (c as u32) < 0x20 {
                        return Err(invalid("control char in string"));
                    }
                    out.push(c);
                    self.pos += c.len_utf8();
                }
            }
            if out.len() > MAX_JSON_BYTES {
                return Err(invalid("string too large"));
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, AnnotationError> {
        let text = self
            .bytes
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| invalid("bad \\u escape"))?;
        let text = std::str::from_utf8(text).map_err(|_| invalid("bad \\u escape"))?;
        self.pos += 4;
        u32::from_str_radix(text, 16).map_err(|_| invalid("bad \\u escape"))
    }
}

fn as_object(value: &Json) -> Result<&[(String, Json)], AnnotationError> {
    match value {
        Json::Obj(obj) => Ok(obj),
        _ => Err(invalid("expected object")),
    }
}

fn as_array(value: &Json) -> Result<&[Json], AnnotationError> {
    match value {
        Json::Arr(arr) => Ok(arr),
        _ => Err(invalid("expected array")),
    }
}

fn as_string(value: &Json) -> Result<String, AnnotationError> {
    match value {
        Json::Str(s) => Ok(s.clone()),
        _ => Err(invalid("expected string")),
    }
}

fn as_u32(value: &Json) -> Option<u32> {
    match value {
        Json::Num(n) if *n >= 0.0 && *n <= u32::MAX as f64 && n.fract() == 0.0 => Some(*n as u32),
        _ => None,
    }
}

fn as_color(value: &Json) -> Result<Color, AnnotationError> {
    let arr = as_array(value)?;
    if arr.len() != 4 {
        return Err(invalid("color must have 4 channels"));
    }
    let mut color = [0u8; 4];
    for (i, channel) in arr.iter().enumerate() {
        let n = as_u32(channel).ok_or_else(|| invalid("bad color channel"))?;
        if n > 255 {
            return Err(invalid("color channel out of range"));
        }
        color[i] = n as u8;
    }
    Ok(Color::from(color))
}

fn get<'a>(obj: &'a [(String, Json)], key: &str) -> Option<&'a Json> {
    obj.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn req_string(obj: &[(String, Json)], key: &str) -> Result<String, AnnotationError> {
    get(obj, key)
        .ok_or_else(|| invalid(&format!("missing {key}")))
        .and_then(as_string)
}

fn opt_string(obj: &[(String, Json)], key: &str) -> Result<String, AnnotationError> {
    match get(obj, key) {
        None | Some(Json::Null) => Ok(String::new()),
        Some(v) => as_string(v),
    }
}

#[cfg(test)]
mod export_tests {
    use super::*;

    #[test]
    fn html_and_csv_export() {
        let set = AnnotationSet {
            version: 1,
            book_id: None,
            bookmarks: vec![Bookmark {
                id: "b1".to_string(),
                cfi: "epubcfi(/6/2!/4/2)".to_string(),
                label: "しおり<1>".to_string(),
                note: String::new(),
                color: None,
                created_at: "2026-12-09T00:00:00Z".to_string(),
            }],
            markers: vec![Marker {
                id: "m1".to_string(),
                cfi: "epubcfi(/6/2!/4/2,/1:0,/1:3)".to_string(),
                color: Color::rgba(255, 255, 0, 128),
                note: "メモ,あり".to_string(),
                text: "朝が来た".to_string(),
                created_at: "2026-12-09T00:00:00Z".to_string(),
            }],
        };
        let html = set.to_html("自前の本");
        assert!(html.contains("<blockquote"));
        assert!(html.contains("朝が来た"));
        assert!(html.contains("しおり&lt;1&gt;"));
        let csv = set.to_csv();
        assert!(csv.starts_with("type,id,cfi,"));
        assert!(csv.contains("marker,m1,"));
        assert!(csv.contains("\"メモ,あり\""));
        assert!(csv.contains("#ffff0080"));
        assert!(csv.contains("bookmark,b1,"));
    }

    fn hostile_set() -> AnnotationSet {
        AnnotationSet {
            version: 1,
            book_id: None,
            bookmarks: vec![Bookmark {
                id: "b1".to_string(),
                cfi: "epubcfi(/6/2) --><script>alert(1)</script><!--".to_string(),
                label: "=HYPERLINK(\"http://x\")".to_string(),
                note: "@SUM(A1)".to_string(),
                color: None,
                created_at: "2026-12-09T00:00:00Z".to_string(),
            }],
            markers: vec![Marker {
                id: "m1".to_string(),
                cfi: "epubcfi(/6/2!/4/2) --> <b>x</b>".to_string(),
                color: [255, 255, 0, 128].into(),
                note: "<img src=x onerror=alert(1)>".to_string(),
                text: "+cmd|' /C calc'!A0 & <script>".to_string(),
                created_at: "2026-12-09T00:00:00Z".to_string(),
            }],
        }
    }

    #[test]
    fn markdown_export_does_not_let_markers_become_html() {
        let md = hostile_set().to_markdown("本 <b>x</b> & y", None);
        for tag in ["<script", "<img", "<b>", "</script"] {
            assert!(!md.contains(tag), "{tag} in {md}");
        }
        assert!(md.contains("&lt;img src=x onerror=alert(1)&gt;"));
        assert!(md.contains("&amp;"));
        // HTML コメントは、位置情報の中の `-->` で閉じられない（コメントの終わりは出力の行ごとに 1 つ）。
        for line in md.lines().filter(|l| l.contains("<!--")) {
            assert_eq!(line.matches("-->").count(), 1, "{line}");
            assert!(line.trim_end().ends_with("-->"), "{line}");
        }
        // ふつうの位置情報は変わらない。
        let plain = AnnotationSet {
            markers: vec![Marker {
                id: "m".to_string(),
                cfi: "epubcfi(/6/2!/4/2,/1:0,/1:3)".to_string(),
                color: [0, 0, 0, 255].into(),
                note: String::new(),
                text: "朝が来た".to_string(),
                created_at: String::new(),
            }],
            ..hostile_set()
        }
        .to_markdown("本", None);
        assert!(plain.contains("<!-- epubcfi(/6/2!/4/2,/1:0,/1:3) -->"));
    }

    #[test]
    fn csv_export_does_not_let_a_cell_become_a_formula() {
        let csv = hostile_set().to_csv();
        for cell in ["=HYPERLINK", "@SUM", "+cmd"] {
            assert!(!csv.contains(&format!(",{cell}")), "{cell} in {csv}");
            assert!(!csv.contains(&format!(",\"{cell}")), "{cell} in {csv}");
            assert!(csv.contains(&format!("'{cell}")), "{cell} in {csv}");
        }
        // 日付や位置情報のようなふつうの欄には、`'` を足さない。
        assert!(csv.contains(",2026-12-09T00:00:00Z"));
        assert!(!csv.contains("'2026"));
    }
}
