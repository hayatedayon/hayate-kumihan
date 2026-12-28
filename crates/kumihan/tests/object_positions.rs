//! 画像などを指す位置（`BookPosition::object_index`）の比べ方と、字だけを見る口。

use hayate_kumihan::{
    contents, media_overlay, reading, A11yTextUnit, BookBuilder, BookPosition, BookRange,
    ChapterRange, ChapterSpec, CharOffset, Engine, LayoutSettings, SpeechOptions, TextRange,
    TocItem,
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
    let offset = book.toc()[1].char_offset.unwrap().get();
    let (text, object) = (at(offset), at(offset).with_object(0));

    assert_eq!(contents::toc_entry_index_at(&book, object), Some(1));
    assert_eq!(contents::toc_entry_index_at(&book, text), Some(1));
    assert_eq!(
        contents::toc_entry_at(&book, object).map(|e| &e.label),
        contents::toc_entry_at(&book, text).map(|e| &e.label)
    );
    assert_eq!(contents::toc_path_at(&book, object).len(), 2);
    assert_eq!(
        reading::reading_progress(&book, object),
        reading::reading_progress(&book, text)
    );
    assert_eq!(
        reading::bookmark_heading(&book, object),
        reading::bookmark_heading(&book, text)
    );
    assert_eq!(
        media_overlay::overlay_time_for_offset(&book, object),
        media_overlay::overlay_time_for_offset(&book, text)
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
    let pages = engine
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    let page = &pages[text.page_in(&pages).unwrap()];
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
    use hayate_kumihan::BookPosition;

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

    /// 欄の名前を持たない形式は欄を順に読むので、`None` でも欄の数が変わらない。
    #[test]
    fn a_format_without_field_names_always_holds_the_object() {
        for position in [at(4), at(4).with_object(2)] {
            let fields = serde::Serialize::serialize(&position, compact::Fields).unwrap();
            assert_eq!(fields, ["chapter", "offset", "object"], "{position:?}");
        }
    }

    /// 人が読める形でない書き出し先。書かれた欄の名前を集める。
    mod compact {
        use serde::ser::{self, Impossible, Serialize, SerializeStruct};

        #[derive(Debug)]
        pub struct Error;

        impl std::fmt::Display for Error {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("only a struct is written")
            }
        }

        impl std::error::Error for Error {}

        impl ser::Error for Error {
            fn custom<T: std::fmt::Display>(_: T) -> Self {
                Self
            }
        }

        pub struct Fields;

        pub struct Named(Vec<&'static str>);

        impl SerializeStruct for Named {
            type Ok = Vec<&'static str>;
            type Error = Error;

            fn serialize_field<T: Serialize + ?Sized>(
                &mut self,
                key: &'static str,
                _: &T,
            ) -> Result<(), Error> {
                self.0.push(key);
                Ok(())
            }

            fn end(self) -> Result<Self::Ok, Error> {
                Ok(self.0)
            }
        }

        macro_rules! refuse {
            ($($name:ident($($arg:ty),*) -> $ok:ty;)*) => {
                $(fn $name(self, $(_: $arg),*) -> Result<$ok, Error> {
                    Err(Error)
                })*
            };
        }

        impl ser::Serializer for Fields {
            type Ok = Vec<&'static str>;
            type Error = Error;
            type SerializeSeq = Impossible<Self::Ok, Error>;
            type SerializeTuple = Impossible<Self::Ok, Error>;
            type SerializeTupleStruct = Impossible<Self::Ok, Error>;
            type SerializeTupleVariant = Impossible<Self::Ok, Error>;
            type SerializeMap = Impossible<Self::Ok, Error>;
            type SerializeStruct = Named;
            type SerializeStructVariant = Impossible<Self::Ok, Error>;

            fn is_human_readable(&self) -> bool {
                false
            }

            fn serialize_struct(self, _: &'static str, _: usize) -> Result<Named, Error> {
                Ok(Named(Vec::new()))
            }

            refuse! {
                serialize_bool(bool) -> Self::Ok;
                serialize_i8(i8) -> Self::Ok;
                serialize_i16(i16) -> Self::Ok;
                serialize_i32(i32) -> Self::Ok;
                serialize_i64(i64) -> Self::Ok;
                serialize_u8(u8) -> Self::Ok;
                serialize_u16(u16) -> Self::Ok;
                serialize_u32(u32) -> Self::Ok;
                serialize_u64(u64) -> Self::Ok;
                serialize_f32(f32) -> Self::Ok;
                serialize_f64(f64) -> Self::Ok;
                serialize_char(char) -> Self::Ok;
                serialize_str(&str) -> Self::Ok;
                serialize_bytes(&[u8]) -> Self::Ok;
                serialize_none() -> Self::Ok;
                serialize_unit() -> Self::Ok;
                serialize_unit_struct(&'static str) -> Self::Ok;
                serialize_unit_variant(&'static str, u32, &'static str) -> Self::Ok;
                serialize_seq(Option<usize>) -> Self::SerializeSeq;
                serialize_tuple(usize) -> Self::SerializeTuple;
                serialize_tuple_struct(&'static str, usize) -> Self::SerializeTupleStruct;
                serialize_tuple_variant(&'static str, u32, &'static str, usize)
                    -> Self::SerializeTupleVariant;
                serialize_map(Option<usize>) -> Self::SerializeMap;
                serialize_struct_variant(&'static str, u32, &'static str, usize)
                    -> Self::SerializeStructVariant;
            }

            fn serialize_some<T: Serialize + ?Sized>(self, _: &T) -> Result<Self::Ok, Error> {
                Err(Error)
            }

            fn serialize_newtype_struct<T: Serialize + ?Sized>(
                self,
                _: &'static str,
                _: &T,
            ) -> Result<Self::Ok, Error> {
                Err(Error)
            }

            fn serialize_newtype_variant<T: Serialize + ?Sized>(
                self,
                _: &'static str,
                _: u32,
                _: &'static str,
                _: &T,
            ) -> Result<Self::Ok, Error> {
                Err(Error)
            }
        }
    }
}
