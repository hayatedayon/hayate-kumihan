//! `serde` で書き出す形のうち、型の欄のままにしない物。
//!
//! 範囲は、章の番号と始まり・終わりの字の位置で書く。読むときは `new` を通すので、逆向きの値は
//! 入れ替わる。書誌を読むときは、知らない種類の警告を落とす。

use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use serde::de::{self, IgnoredAny, IntoDeserializer as _, MapAccess, SeqAccess, Visitor};
use serde::ser::SerializeStruct as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::assist::{A11yNode, A11yNodeId};
use crate::book::{BookWarning, BookWarningKind, Cover};
use crate::{
    BookInfo, BookNavigation, BookPosition, BookRange, ChapterRange, CharOffset, Error, Format,
    Limit, Metadata, PageProgressionDirection, Protection, PublicationRendition, TextRange,
    WritingMode,
};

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

/// 書き出した [`BookInfo`] を読む形。欄の名前は書き出しと同じ。
#[derive(Deserialize)]
pub(crate) struct BookInfoShape {
    format: Option<Format>,
    title: String,
    metadata: Metadata,
    cover: Option<Cover>,
    writing_mode: Option<WritingMode>,
    page_progression: Option<PageProgressionDirection>,
    fixed_layout: Option<bool>,
    chapter_count: Option<usize>,
    protection: Protection,
    #[serde(deserialize_with = "at_most::<_, _, { crate::book::MAX_RENDITIONS }>")]
    renditions: Vec<PublicationRendition>,
    #[serde(deserialize_with = "at_most::<_, _, { crate::book::MAX_KEPT_WARNINGS }>")]
    warnings: Vec<WarningShape>,
    cover_known: bool,
    all_warnings: bool,
    navigation: Option<Box<BookNavigation>>,
}

impl From<BookInfoShape> for BookInfo {
    fn from(shape: BookInfoShape) -> Self {
        let written = shape.warnings.len();
        let warnings: Vec<BookWarning> = shape
            .warnings
            .into_iter()
            .filter_map(|warning| {
                Some(BookWarning {
                    kind: warning.kind.0?,
                    href: warning.href,
                })
            })
            .collect();
        Self {
            format: shape.format,
            title: shape.title,
            metadata: shape.metadata,
            cover: shape.cover,
            writing_mode: shape.writing_mode,
            page_progression: shape.page_progression,
            fixed_layout: shape.fixed_layout,
            chapter_count: shape.chapter_count,
            protection: shape.protection,
            renditions: shape.renditions,
            all_warnings: shape.all_warnings && warnings.len() == written,
            warnings,
            cover_read: shape.cover_known,
            navigation: shape.navigation,
        }
    }
}

#[derive(Deserialize)]
struct WarningShape {
    kind: KnownKind,
    href: Option<String>,
}

/// 警告の種類。知らない名前なら `None`。形が壊れていれば誤り。
struct KnownKind(Option<BookWarningKind>);

/// 名前を読めなかった理由が、知らない名前だったかを見分ける誤り。
#[derive(Debug)]
struct Unread {
    unknown: bool,
}

impl fmt::Display for Unread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("unread name")
    }
}

impl std::error::Error for Unread {}

impl de::Error for Unread {
    fn custom<T: fmt::Display>(_: T) -> Self {
        Self { unknown: false }
    }

    fn unknown_variant(_: &str, _: &'static [&'static str]) -> Self {
        Self { unknown: true }
    }
}

/// 名前だけで書く値を読む。
fn named<'de, T: Deserialize<'de>>(name: &str) -> Result<T, Unread> {
    T::deserialize(name.into_deserializer())
}

impl<'de> Deserialize<'de> for KnownKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(KindVisitor)
    }
}

struct KindVisitor;

impl<'de> Visitor<'de> for KindVisitor {
    type Value = KnownKind;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the kind of a warning")
    }

    fn visit_str<E: de::Error>(self, name: &str) -> Result<KnownKind, E> {
        match named(name) {
            Ok(kind) => Ok(KnownKind(Some(kind))),
            Err(Unread { unknown: true }) => Ok(KnownKind(None)),
            Err(_) => Err(E::custom(format_args!("`{name}` needs a value"))),
        }
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<KnownKind, A::Error> {
        let name: String = map
            .next_key()?
            .ok_or_else(|| de::Error::invalid_length(0, &self))?;
        let kind = match named::<BookWarningKind>(&name) {
            Err(Unread { unknown: true }) => {
                map.next_value::<IgnoredAny>()?;
                None
            }
            // 値を持つ種類は、上限で落とした物だけ。
            Err(_) if name == "limit-reached" => map
                .next_value::<KnownLimit>()?
                .0
                .map(BookWarningKind::LimitReached),
            Err(_) => return Err(de::Error::invalid_type(de::Unexpected::Map, &self)),
            Ok(kind) => {
                map.next_value::<()>()?;
                Some(kind)
            }
        };
        if map.next_key::<IgnoredAny>()?.is_some() {
            return Err(de::Error::invalid_length(2, &self));
        }
        Ok(KnownKind(kind))
    }
}

/// 上限の名前。知らない名前なら `None`。
struct KnownLimit(Option<Limit>);

impl<'de> Deserialize<'de> for KnownLimit {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(LimitVisitor)
    }
}

struct LimitVisitor;

impl<'de> Visitor<'de> for LimitVisitor {
    type Value = KnownLimit;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the name of a limit")
    }

    fn visit_str<E: de::Error>(self, name: &str) -> Result<KnownLimit, E> {
        match named(name) {
            Ok(limit) => Ok(KnownLimit(Some(limit))),
            Err(Unread { unknown: true }) => Ok(KnownLimit(None)),
            Err(_) => Err(E::custom(format_args!("`{name}` is not a limit"))),
        }
    }

    // 後の版の上限が値を持つ形。
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<KnownLimit, A::Error> {
        let name: String = map
            .next_key()?
            .ok_or_else(|| de::Error::invalid_length(0, &self))?;
        match named::<Limit>(&name) {
            Err(Unread { unknown: true }) => {
                map.next_value::<IgnoredAny>()?;
                if map.next_key::<IgnoredAny>()?.is_some() {
                    return Err(de::Error::invalid_length(2, &self));
                }
                Ok(KnownLimit(None))
            }
            _ => Err(de::Error::invalid_type(de::Unexpected::Map, &self)),
        }
    }
}

/// 多くても `N` 件の並びを読む。超えた所で誤りにして、残りは読まない。開く時の上限と同じ数を
/// 渡す。
pub(crate) fn at_most<'de, D, T, const N: usize>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct List<T, const N: usize>(PhantomData<T>);

    impl<'de, T: Deserialize<'de>, const N: usize> Visitor<'de> for List<T, N> {
        type Value = Vec<T>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "a list of at most {N} entries")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
            // 入力の言う件数は信じずに、読んだ分だけ伸ばす。
            let mut out = Vec::new();
            while let Some(value) = seq.next_element()? {
                if out.len() == N {
                    return Err(de::Error::invalid_length(N + 1, &self));
                }
                out.push(value);
            }
            Ok(out)
        }
    }

    deserializer.deserialize_seq(List::<T, N>(PhantomData))
}

/// 名前の組の並び。組の数も、1 つの組の名前の数も、書誌の並びの上限まで。
pub(crate) fn sets_at_most<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<Vec<String>>, D::Error> {
    #[derive(Deserialize)]
    struct Set(
        #[serde(deserialize_with = "at_most::<_, _, { crate::book::MAX_METADATA_VALUES }>")]
        Vec<String>,
    );
    let sets = at_most::<_, Set, { crate::book::MAX_METADATA_VALUES }>(deserializer)?;
    Ok(sets.into_iter().map(|set| set.0).collect())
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
