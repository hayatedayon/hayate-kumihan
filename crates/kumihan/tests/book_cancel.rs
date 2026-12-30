//! 本全体を読む `_with` の取り消し。

use hayate_kumihan::{
    Book, BookBuilder, BookPosition, CancelToken, CharOffset, Engine, ErrorKind, LayoutControl,
    LayoutSettings, NonLinear, SearchOptions, SsmlOptions,
};

fn book() -> Book {
    let page = |body: &str| format!("<html><body><p>{body}</p></body></html>");
    BookBuilder::new()
        .chapter_html("a.xhtml", page("朝の鳥。<a href=\"b.xhtml#n\">注</a>"))
        .chapter_html("b.xhtml", page("夜の鳥。<span id=\"n\">おわり</span>"))
        .build()
        .unwrap()
}

/// 取り消した印では `Err(Cancelled)`、取り消していない印では `_with` の無い口と同じ結果。
macro_rules! check {
    ($book:ident, $name:ident, $with:ident $(, $arg:expr)*) => {{
        let cancelled = CancelToken::new();
        cancelled.cancel();
        let error = $book.$with($($arg,)* &cancelled).err();
        assert_eq!(
            error.map(|e| e.kind()),
            Some(ErrorKind::Cancelled),
            stringify!($name)
        );
        let plain = $book.$name($($arg),*).unwrap();
        let with = $book.$with($($arg,)* &CancelToken::new()).unwrap();
        assert_eq!(format!("{plain:?}"), format!("{with:?}"), stringify!($name));
    }};
}

#[test]
fn a_cancelled_token_stops_each_read_of_the_whole_book() {
    let book = book();
    let options = SearchOptions::default();
    let position = BookPosition::new(1, CharOffset::new(1));
    check!(book, search, search_with, "鳥", &options);
    check!(book, stats, stats_with);
    check!(book, links, links_with);
    check!(book, external_links, external_links_with);
    check!(book, chapter_images, chapter_images_with);
    check!(book, footnotes, footnotes_with);
    check!(book, note_references, note_references_with);
    check!(
        book,
        reading_progress,
        reading_progress_with,
        position,
        NonLinear::OutOfFlow
    );
    check!(
        book,
        position_at_fraction,
        position_at_fraction_with,
        0.5,
        NonLinear::OutOfFlow
    );
}

#[test]
fn a_search_cancelled_by_its_own_hit_stops() {
    let book = book();
    let cancel = CancelToken::new();
    let mut hits = 0;
    let result = book.search_each_with(
        "鳥",
        &SearchOptions::default(),
        &mut |_| {
            hits += 1;
            cancel.cancel();
            true
        },
        &cancel,
    );
    assert_eq!(result.err().map(|e| e.kind()), Some(ErrorKind::Cancelled));
    assert_eq!(hits, 1);
}

#[test]
fn cancelled_cfis_are_each_answered() {
    let book = book();
    let cancel = CancelToken::new();
    cancel.cancel();
    let answers = book.resolve_cfis_with(&["epubcfi(/6/2!/4/2/1:0)"; 3], &cancel);
    assert_eq!(answers.len(), 3);
    for answer in answers {
        assert_eq!(answer.err().map(|e| e.kind()), Some(ErrorKind::Cancelled));
    }
}

fn engine() -> Engine {
    let mut engine = Engine::builder().system_fonts(false).build();
    engine
        .load_user_font_bytes(include_bytes!("fonts/HayateTestSerif.ttf"))
        .unwrap();
    engine
}

#[test]
fn a_session_search_reports_each_chapter_and_can_be_cancelled() {
    let book = book();
    let mut session = engine().session(&book).unwrap();
    let settings = LayoutSettings::default();
    let options = SearchOptions::default();

    let mut seen = Vec::new();
    let control = LayoutControl::new().on_progress(|p| seen.push((p.done, p.total)));
    let found = session
        .search_with("鳥", &settings, &options, control)
        .unwrap();
    assert_eq!(seen, [(1, 2), (2, 2)]);
    let plain = session.search("鳥", &settings, &options).unwrap();
    assert_eq!(format!("{found:?}"), format!("{plain:?}"));

    let cancel = CancelToken::new();
    let for_progress = cancel.clone();
    let control = LayoutControl::new()
        .cancel_token(&cancel)
        .on_progress(move |_| for_progress.cancel());
    let mut hits = 0;
    let result = session.search_each_with(
        "鳥",
        &settings,
        &options,
        &mut |_| {
            hits += 1;
            true
        },
        control,
    );
    assert_eq!(result.err().map(|e| e.kind()), Some(ErrorKind::Cancelled));
    assert_eq!(hits, 1);

    let cancel = CancelToken::new();
    let mut hits = 0;
    let result = session.search_each_with(
        "鳥",
        &settings,
        &options,
        &mut |_| {
            hits += 1;
            cancel.cancel();
            true
        },
        &cancel,
    );
    assert_eq!(result.err().map(|e| e.kind()), Some(ErrorKind::Cancelled));
    assert_eq!(hits, 1);

    let ssml = session.ssml_with(&settings, &SsmlOptions::default(), &cancel);
    assert_eq!(ssml.err().map(|e| e.kind()), Some(ErrorKind::Cancelled));
}
