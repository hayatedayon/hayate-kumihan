//! `serde` で書き出す形のうち、型の欄のままにしない物。
//!
//! 範囲は、章の番号と始まり・終わりの字の位置で書く。読むときは `new` を通すので、逆向きの値は
//! 入れ替わる。

use std::sync::Arc;

use serde::ser::SerializeStruct as _;
use serde::{Deserialize, Serialize, Serializer};

use crate::assist::{A11yNode, A11yNodeId};
use crate::{BookPosition, BookRange, ChapterRange, CharOffset, Error, TextRange};

#[derive(Deserialize)]
pub(crate) struct TextRangeShape {
    start: CharOffset,
    end: CharOffset,
}

impl From<TextRangeShape> for TextRange {
    fn from(shape: TextRangeShape) -> Self {
        Self::new(shape.start, shape.end)
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct ChapterRangeShape {
    chapter: usize,
    start: CharOffset,
    end: CharOffset,
}

impl From<ChapterRange> for ChapterRangeShape {
    fn from(range: ChapterRange) -> Self {
        Self {
            chapter: range.chapter_index(),
            start: range.start().char_offset,
            end: range.end().char_offset,
        }
    }
}

impl From<ChapterRangeShape> for ChapterRange {
    fn from(shape: ChapterRangeShape) -> Self {
        Self::new(shape.chapter, TextRange::new(shape.start, shape.end))
    }
}

#[derive(Deserialize)]
pub(crate) struct BookRangeShape {
    start: BookPosition,
    end: BookPosition,
}

impl From<BookRangeShape> for BookRange {
    fn from(shape: BookRangeShape) -> Self {
        Self::new(shape.start, shape.end)
    }
}

pub(crate) fn arc_str<S: Serializer>(value: &Arc<str>, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(value)
}

/// 誤りは、種類と言葉で書く。
pub(crate) fn error<S: Serializer>(value: &Error, serializer: S) -> Result<S::Ok, S::Error> {
    let mut out = serializer.serialize_struct("Error", 2)?;
    out.serialize_field("kind", &value.kind())?;
    out.serialize_field("message", &value.to_string())?;
    out.end()
}

/// 節の番号は、JavaScript の数の範囲を超えうるので、16 進の文字列で書く。
impl Serialize for A11yNodeId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&format!("{:x}", self.get()))
    }
}

#[derive(Serialize)]
struct SetPosition {
    index: usize,
    size: usize,
}

#[derive(Serialize)]
struct Table {
    rows: usize,
    columns: usize,
}

#[derive(Serialize)]
struct Cell {
    row: usize,
    column: usize,
    row_span: usize,
    column_span: usize,
}

/// 節と、その下の節の全部。欄の名前は読み出し口の名前。
impl Serialize for A11yNode<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let node = *self;
        let mut out = serializer.serialize_struct("A11yNode", 30)?;
        out.serialize_field("id", &node.id())?;
        out.serialize_field("role", &node.role())?;
        out.serialize_field("range", &node.range())?;
        out.serialize_field("text", node.text())?;
        out.serialize_field("generated_text", &node.generated_text())?;
        out.serialize_field("marker_label", &node.marker_label())?;
        out.serialize_field("marker", &node.marker())?;
        out.serialize_field("label", &node.label())?;
        out.serialize_field("description", &node.description())?;
        out.serialize_field("language", &node.language())?;
        out.serialize_field("direction", &node.direction())?;
        out.serialize_field("heading_level", &node.heading_level())?;
        out.serialize_field("list_depth", &node.list_depth())?;
        out.serialize_field("row_index", &node.row_index())?;
        out.serialize_field("ordinal", &node.ordinal())?;
        let set = node.set_position().map(|set| SetPosition {
            index: set.index(),
            size: set.size(),
        });
        out.serialize_field("set_position", &set)?;
        let table = node.table().map(|table| Table {
            rows: table.rows(),
            columns: table.columns(),
        });
        out.serialize_field("table", &table)?;
        let cell = node.cell().map(|cell| Cell {
            row: cell.row(),
            column: cell.column(),
            row_span: cell.row_span(),
            column_span: cell.column_span(),
        });
        out.serialize_field("cell", &cell)?;
        out.serialize_field("is_hidden", &node.is_hidden())?;
        out.serialize_field("link", &node.link())?;
        out.serialize_field("link_position", &node.link_position())?;
        out.serialize_field("reading", &node.reading())?;
        out.serialize_field("is_reading_hidden", &node.is_reading_hidden())?;
        out.serialize_field("media_source", &node.media_source())?;
        out.serialize_field("media_sources", &node.media_sources().collect::<Vec<_>>())?;
        out.serialize_field("math_markup", &node.math_markup())?;
        out.serialize_field("element_name", &node.element_name())?;
        out.serialize_field("element_id", &node.element_id())?;
        out.serialize_field("epub_types", &node.epub_types().collect::<Vec<_>>())?;
        out.serialize_field("aria_role", &node.aria_role())?;
        out.serialize_field("children", &node.children().collect::<Vec<_>>())?;
        out.end()
    }
}

impl Serialize for crate::assist::A11yMediaSource {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = serializer.serialize_struct("A11yMediaSource", 3)?;
        out.serialize_field("src", self.src())?;
        out.serialize_field("media_type", &self.media_type())?;
        out.serialize_field("media", &self.media())?;
        out.end()
    }
}
