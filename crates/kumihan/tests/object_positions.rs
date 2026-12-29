//! 画像などを指す位置（`BookPosition::object_index`）の比べ方と、字だけを見る口。

use hayate_kumihan::cache::PaginationCache;
use hayate_kumihan::{
    contents, media_overlay, reading, A11yTextUnit, BookBuilder, BookPosition, BookRange,
    ChapterRange, ChapterSpec, CharOffset, Engine, LayoutSettings, NonLinear, SpeechOptions,
    TextRange, TocItem,
};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fonts/HayateTestSerif.ttf"
);

fn at(offset: usize) -> BookPosition {
    BookPosition::new(0, CharOffset::new(offset))
}

#[test]
fn an_object_comes_before_the_text_at_its_offset() {
    let ordered = [
        at(3),
        at(4).with_object(0),
        at(4).with_object(1),
        at(4),
        at(5).with_object(0),
        BookPosition::new(1, CharOffset::new(0)),
    ];
    for (i, a) in ordered.iter().enumerate() {
        for (j, b) in ordered.iter().enumerate() {
            assert_eq!(a.cmp(b), i.cmp(&j), "{a:?} {b:?}");
            assert_eq!(a == b, i == j, "{a:?} {b:?}");
        }
    }
    assert_eq!(at(4).with_object(1).text(), at(4));
}

#[test]
#[cfg(target_pointer_width = "64")]
fn the_object_index_costs_one_word() {
    assert_eq!(std::mem::size_of::<BookPosition>(), 24);
    assert_eq!(std::mem::size_of::<Option<BookPosition>>(), 24);
}

#[test]
fn a_range_holds_the_text_positions_of_its_ends() {
    let range = BookRange::new(at(4).with_object(1), at(4));
    assert_eq!((range.start(), range.end()), (at(4), at(4)));
    assert!(range.is_empty());
    assert_eq!(
        BookRange::from(at(4).with_object(0)),
        BookRange::from(at(4))
    );
}

#[test]
fn a_position_on_an_object_answers_as_the_text_position_does() {
    let xhtml = "<html><body><h1 id=\"a\">一章</h1><p>最初の文。次の文。</p>\
                 <h2 id=\"b\"><img src=\"i.png\"/>二の節</h2><p>本文です。</p></body></html>";
    let book = BookBuilder::new()
        .chapter(ChapterSpec::new("c.xhtml", xhtml))
        .toc_entry(TocItem::new("一", "c.xhtml#a"))
        .toc_entry(TocItem::new("二", "c.xhtml#b").with_level(1))
        .build()
        .unwrap();
    let offset = book
        .toc_position(&book.toc()[1])
        .unwrap()
        .unwrap()
        .position
        .char_offset
        .get();
    let (text, object) = (at(offset), at(offset).with_object(0));

    let index_at = |at| contents::toc_entry_index_at(&book, at).unwrap();
    assert_eq!(index_at(object), Some(1));
    assert_eq!(index_at(text), Some(1));
    let label_at = |at| {
        contents::toc_entry_at(&book, at)
            .unwrap()
            .map(|e| e.label.clone())
    };
    assert_eq!(label_at(object), label_at(text));
    assert_eq!(contents::toc_path_at(&book, object).unwrap().len(), 2);
    assert_eq!(
        reading::reading_progress(&book, object).unwrap(),
        reading::reading_progress(&book, text).unwrap()
    );
    assert_eq!(
        reading::bookmark_heading(&book, object).unwrap(),
        reading::bookmark_heading(&book, text).unwrap()
    );
    assert_eq!(
        media_overlay::overlay_time_for_offset(&book, object).unwrap(),
        media_overlay::overlay_time_for_offset(&book, text).unwrap()
    );
    assert_eq!(
        book.sentence_range_at(object).unwrap(),
        book.sentence_range_at(text).unwrap()
    );
    assert_eq!(
        book.word_range_at(object).unwrap(),
        book.word_range_at(text).unwrap()
    );
    let range = ChapterRange::new(
        0,
        TextRange::new(CharOffset::new(offset), CharOffset::new(offset + 1)),
    );
    assert!(range.contains(object) && range.contains(text));

    let chapter = book.chapter(0).unwrap();
    let spoken = |from: BookPosition, to: BookPosition| {
        let options = SpeechOptions::default().with_from(from).with_to(to);
        format!("{:?}", chapter.speech_segments(&options).unwrap())
    };
    let end = at(offset + 2);
    assert_eq!(spoken(object, end), spoken(text, end));
    assert_eq!(spoken(at(0), object), spoken(at(0), text));

    let tree = chapter.accessibility_tree().unwrap();
    let body = tree.root().visible_text();
    assert_eq!(
        body.offset_of(object, A11yTextUnit::Char),
        body.offset_of(text, A11yTextUnit::Char)
    );
    assert_eq!(
        format!("{:?}", tree.node_at(object)),
        format!("{:?}", tree.node_at(text))
    );

    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine.load_user_font_file(FONT).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    let layout = engine
        .session(book.clone())
        .unwrap()
        .layout(&settings)
        .unwrap();
    let pages = &layout.pages;
    assert_eq!(object.page_in(pages), text.page_in(pages));
    let pagination = layout.pagination();
    assert_eq!(
        pagination.page_for_position(object),
        pagination.page_for_position(text)
    );
    let cache = PaginationCache::from_pagination(&pagination).unwrap();
    assert_eq!(
        cache.page_for_position(object),
        cache.page_for_position(text)
    );
    assert_eq!(object.page_progress_in(pages), text.page_progress_in(pages));
    assert_eq!(
        reading::reading_progress_with(&book, object, NonLinear::InFlow).unwrap(),
        reading::reading_progress_with(&book, text, NonLinear::InFlow).unwrap()
    );
    assert_eq!(
        book.cfi_for_position(object).unwrap(),
        book.cfi_for_position(text).unwrap()
    );
    let page = &pages[text.page_in(pages).unwrap()];
    let line = page.line_of(text).unwrap();
    assert_eq!(page.line_index_of(object), page.line_index_of(text));
    assert_eq!(page.caret_rect(object), page.caret_rect(text));
    assert_eq!(
        page.caret_rect_on(line, object),
        page.caret_rect_on(line, text)
    );
}

#[cfg(feature = "serde")]
mod saved {
    use super::at;
    use hayate_kumihan::{BookPosition, CharOffset};

    #[test]
    fn json_names_the_object_only_when_there_is_one() {
        let text = serde_json::to_string(&at(4)).unwrap();
        assert_eq!(text, r#"{"chapter":0,"offset":4}"#);
        let object = serde_json::to_string(&at(4).with_object(2)).unwrap();
        assert_eq!(object, r#"{"chapter":0,"offset":4,"object":2}"#);
        for position in [at(4), at(4).with_object(2)] {
            let written = serde_json::to_string(&position).unwrap();
            let read: BookPosition = serde_json::from_str(&written).unwrap();
            assert_eq!(read, position);
        }
    }

    /// 欄の名前を持たない形式は欄を順に読む。2 つ続けて書いて読み戻せれば、`None` でも欄の数が
    /// 変わらないことになる。
    #[test]
    fn a_format_read_by_the_order_of_the_fields_reads_back() {
        for first in [at(4), at(4).with_object(2)] {
            let pair = [first, BookPosition::new(1, CharOffset::new(7))];
            let mut bytes = Vec::new();
            for position in &pair {
                serde::Serialize::serialize(position, positional::Writer(&mut bytes)).unwrap();
            }
            let mut reader = positional::Reader(&bytes);
            for position in pair {
                let read: BookPosition = serde::Deserialize::deserialize(&mut reader).unwrap();
                assert_eq!(read, position);
            }
            assert!(reader.0.is_empty(), "{first:?}");
        }
    }

    /// 欄の名前を書かない 2 進の形。数は 8 byte、`Option` は 1 byte の印と中身。
    mod positional {
        use serde::de::{self, DeserializeSeed, SeqAccess, Visitor};
        use serde::ser::{self, Impossible, Serialize, SerializeStruct};

        #[derive(Debug)]
        pub struct Error;

        impl std::fmt::Display for Error {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("not a part of this format")
            }
        }

        impl std::error::Error for Error {}

        impl ser::Error for Error {
            fn custom<T: std::fmt::Display>(_: T) -> Self {
                Self
            }
        }

        impl de::Error for Error {
            fn custom<T: std::fmt::Display>(_: T) -> Self {
                Self
            }
        }

        pub struct Writer<'a>(pub &'a mut Vec<u8>);

        impl Writer<'_> {
            fn number(self, n: u64) -> Result<(), Error> {
                self.0.extend_from_slice(&n.to_le_bytes());
                Ok(())
            }
        }

        pub struct Fields<'a>(&'a mut Vec<u8>);

        impl SerializeStruct for Fields<'_> {
            type Ok = ();
            type Error = Error;

            fn serialize_field<T: Serialize + ?Sized>(
                &mut self,
                _: &'static str,
                value: &T,
            ) -> Result<(), Error> {
                value.serialize(Writer(self.0))
            }

            fn end(self) -> Result<(), Error> {
                Ok(())
            }
        }

        macro_rules! refuse {
            ($($name:ident($($arg:ty),*) -> $ok:ty;)*) => {
                $(fn $name(self, $(_: $arg),*) -> Result<$ok, Error> {
                    Err(Error)
                })*
            };
        }

        impl<'a> ser::Serializer for Writer<'a> {
            type Ok = ();
            type Error = Error;
            type SerializeSeq = Impossible<(), Error>;
            type SerializeTuple = Impossible<(), Error>;
            type SerializeTupleStruct = Impossible<(), Error>;
            type SerializeTupleVariant = Impossible<(), Error>;
            type SerializeMap = Impossible<(), Error>;
            type SerializeStruct = Fields<'a>;
            type SerializeStructVariant = Impossible<(), Error>;

            fn is_human_readable(&self) -> bool {
                false
            }

            fn serialize_struct(self, _: &'static str, _: usize) -> Result<Fields<'a>, Error> {
                Ok(Fields(self.0))
            }

            fn serialize_u32(self, v: u32) -> Result<(), Error> {
                self.number(v.into())
            }

            fn serialize_u64(self, v: u64) -> Result<(), Error> {
                self.number(v)
            }

            fn serialize_none(self) -> Result<(), Error> {
                self.0.push(0);
                Ok(())
            }

            fn serialize_some<T: Serialize + ?Sized>(self, v: &T) -> Result<(), Error> {
                self.0.push(1);
                v.serialize(self)
            }

            fn serialize_newtype_struct<T: Serialize + ?Sized>(
                self,
                _: &'static str,
                v: &T,
            ) -> Result<(), Error> {
                v.serialize(self)
            }

            refuse! {
                serialize_bool(bool) -> ();
                serialize_i8(i8) -> ();
                serialize_i16(i16) -> ();
                serialize_i32(i32) -> ();
                serialize_i64(i64) -> ();
                serialize_u8(u8) -> ();
                serialize_u16(u16) -> ();
                serialize_f32(f32) -> ();
                serialize_f64(f64) -> ();
                serialize_char(char) -> ();
                serialize_str(&str) -> ();
                serialize_bytes(&[u8]) -> ();
                serialize_unit() -> ();
                serialize_unit_struct(&'static str) -> ();
                serialize_unit_variant(&'static str, u32, &'static str) -> ();
                serialize_seq(Option<usize>) -> Self::SerializeSeq;
                serialize_tuple(usize) -> Self::SerializeTuple;
                serialize_tuple_struct(&'static str, usize) -> Self::SerializeTupleStruct;
                serialize_tuple_variant(&'static str, u32, &'static str, usize)
                    -> Self::SerializeTupleVariant;
                serialize_map(Option<usize>) -> Self::SerializeMap;
                serialize_struct_variant(&'static str, u32, &'static str, usize)
                    -> Self::SerializeStructVariant;
            }

            fn serialize_newtype_variant<T: Serialize + ?Sized>(
                self,
                _: &'static str,
                _: u32,
                _: &'static str,
                _: &T,
            ) -> Result<(), Error> {
                Err(Error)
            }
        }

        pub struct Reader<'a>(pub &'a [u8]);

        impl Reader<'_> {
            fn take<const N: usize>(&mut self) -> Result<[u8; N], Error> {
                let (head, rest) = self.0.split_first_chunk::<N>().ok_or(Error)?;
                self.0 = rest;
                Ok(*head)
            }
        }

        impl<'de> de::Deserializer<'de> for &mut Reader<'_> {
            type Error = Error;

            fn is_human_readable(&self) -> bool {
                false
            }

            fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Error> {
                Err(Error)
            }

            fn deserialize_struct<V: Visitor<'de>>(
                self,
                _: &'static str,
                fields: &'static [&'static str],
                visitor: V,
            ) -> Result<V::Value, Error> {
                visitor.visit_seq(Sequence {
                    reader: self,
                    left: fields.len(),
                })
            }

            fn deserialize_u32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
                let n = u64::from_le_bytes(self.take()?);
                visitor.visit_u32(u32::try_from(n).map_err(|_| Error)?)
            }

            fn deserialize_u64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
                visitor.visit_u64(u64::from_le_bytes(self.take()?))
            }

            fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
                match self.take::<1>()? {
                    [0] => visitor.visit_none(),
                    [1] => visitor.visit_some(self),
                    _ => Err(Error),
                }
            }

            fn deserialize_newtype_struct<V: Visitor<'de>>(
                self,
                _: &'static str,
                visitor: V,
            ) -> Result<V::Value, Error> {
                visitor.visit_newtype_struct(self)
            }

            serde::forward_to_deserialize_any! {
                bool i8 i16 i32 i64 u8 u16 f32 f64 char str string bytes byte_buf unit
                unit_struct seq tuple tuple_struct map enum identifier ignored_any
            }
        }

        struct Sequence<'r, 'a> {
            reader: &'r mut Reader<'a>,
            left: usize,
        }

        impl<'de> SeqAccess<'de> for Sequence<'_, '_> {
            type Error = Error;

            fn next_element_seed<T: DeserializeSeed<'de>>(
                &mut self,
                seed: T,
            ) -> Result<Option<T::Value>, Error> {
                if self.left == 0 {
                    return Ok(None);
                }
                self.left -= 1;
                seed.deserialize(&mut *self.reader).map(Some)
            }
        }
    }
}
