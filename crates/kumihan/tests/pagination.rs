//! `BookSession::paginate` と `Layout::pagination` の検査。`paginate` の境は、同じ設定の `layout` の
//! ページの範囲の列と同じで、警告も同じ。
use hayate_kumihan::{
    Book, BookBuilder, BookPosition, BookSession, CancelToken, ChapterRange, ChapterSpec,
    CharOffset, Engine, ErrorKind, LayoutControl, LayoutSettings, Pagination,
};

const SERIF: &[u8] = include_bytes!("fonts/HayateTestSerif.ttf");

/// 章ごとに長さの違う本。並列に組む大きさにする。
fn book(chapters: usize) -> Book {
    let mut book = BookBuilder::new();
    for i in 0..chapters {
        let body =
            "<p>これは章の本文の段落で、ページを何枚か使う長さにします。</p>".repeat(60 + i * 17);
        let xhtml = format!("<html><body><h1>章{i}</h1>{body}</body></html>");
        // 3 つ目の章は、本の流れの外に置く。
        let chapter = ChapterSpec::new(format!("c{i}.xhtml"), xhtml).with_linear(i != 2);
        book = book.chapter(chapter);
    }
    book.build().unwrap()
}

fn session(threads: usize, book: Book) -> (BookSession, LayoutSettings) {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(threads)
        .build();
    let font = engine.load_user_font_bytes(SERIF).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    (engine.session(book).unwrap(), settings)
}

fn ranges(pagination: &Pagination) -> Vec<ChapterRange> {
    (0..pagination.page_count())
        .map(|i| pagination.page_range(i).unwrap())
        .collect()
}

#[test]
fn paginate_counts_the_pages_a_layout_makes() {
    for threads in [1, 4] {
        let (mut session, settings) = session(threads, book(5));
        let layout = session.layout(&settings).unwrap();
        let expected: Vec<ChapterRange> = layout.pages.iter().map(|p| p.range()).collect();
        let paginated = session.paginate(&settings, LayoutControl::new()).unwrap();
        for pagination in [&paginated.pagination, &layout.pagination()] {
            assert_eq!(ranges(pagination), expected, "threads={threads}");
            assert_eq!(pagination.page_count(), expected.len());
            assert_eq!(pagination.page_range(expected.len()), None);
            assert_eq!(pagination.chapters().collect::<Vec<_>>(), [0, 1, 3, 4]);
            for chapter in 0..5 {
                let count = expected
                    .iter()
                    .filter(|r| r.chapter_index() == chapter)
                    .count();
                let first = expected
                    .iter()
                    .filter(|r| r.chapter_index() < chapter)
                    .count();
                assert_eq!(
                    pagination.chapter_page_range(chapter),
                    (chapter != 2).then_some(first..first + count)
                );
            }
            assert_eq!(
                pagination.layout_environment_key(),
                layout.layout_environment_key()
            );
        }
        assert_eq!(paginated.warnings, layout.warnings);
    }
}

/// 字の無いページ（罫線だけのページ）が、章の初め、間、終わりにある本。
fn book_with_textless_pages() -> Book {
    let rule = "<div style=\"break-before: page; break-after: page\"><hr/></div>";
    let text = "<p>これは章の本文の段落で、ページを何枚か使う長さにします。</p>".repeat(40);
    let bodies = [
        format!("{rule}{text}{rule}{text}"),
        format!("{text}{rule}{rule}{text}{rule}"),
        format!("{rule}{rule}"),
        String::new(),
        text.clone(),
    ];
    let mut book = BookBuilder::new();
    for (i, body) in bodies.into_iter().enumerate() {
        let xhtml = format!("<html><body>{body}</body></html>");
        let chapter = ChapterSpec::new(format!("c{i}.xhtml"), xhtml).with_linear(i != 4);
        book = book.chapter(chapter);
    }
    book.build().unwrap()
}

#[test]
fn a_position_has_the_page_that_the_pages_of_a_layout_give_it() {
    let (mut session, settings) = session(1, book_with_textless_pages());
    let layout = session.layout(&settings).unwrap();
    assert!(layout.pages.iter().any(|p| !p.has_text()));
    let paginated = session.paginate(&settings, LayoutControl::new()).unwrap();
    // 本文の無い章も、ページは 1 枚ある。
    assert_eq!(
        paginated.pagination.chapter_page_range(3).map(|r| r.len()),
        Some(1)
    );
    let end = layout
        .pages
        .iter()
        .map(|p| p.range().end().char_offset)
        .max()
        .unwrap();
    for chapter in 0..6 {
        let mut offset = CharOffset::new(0);
        while offset <= end + 3 {
            let position = BookPosition::new(chapter, offset);
            assert_eq!(
                paginated.pagination.page_for_position(position),
                position.page_in(&layout.pages),
                "chapter {chapter} {offset:?}"
            );
            offset += 1;
        }
    }
}

#[test]
fn paginations_of_the_same_layout_are_equal() {
    let (mut session, mut settings) = session(1, book(3));
    let layout = session.layout(&settings).unwrap();
    let paginated = session.paginate(&settings, LayoutControl::new()).unwrap();
    assert_eq!(paginated.pagination, layout.pagination());
    settings.font_size *= 1.5;
    let larger = session.paginate(&settings, LayoutControl::new()).unwrap();
    assert_ne!(larger.pagination, paginated.pagination);
}

#[test]
fn a_layout_of_one_chapter_has_the_pagination_of_that_chapter() {
    let (mut session, settings) = session(1, book(3));
    let layout = session.layout_chapter(1, &settings).unwrap();
    let pagination = layout.pagination();
    assert_eq!(pagination.chapters().collect::<Vec<_>>(), [1]);
    assert_eq!(
        pagination.chapter_page_range(1),
        Some(0..layout.pages.len())
    );
    assert_eq!(pagination.chapter_page_range(0), None);
}

#[test]
fn paginate_reports_progress_and_can_be_cancelled() {
    for threads in [1, 4] {
        let (mut session, settings) = session(threads, book(5));
        let mut reports = Vec::new();
        let control = LayoutControl::new().on_progress(|p| reports.push((p.done, p.total)));
        session.paginate(&settings, control).unwrap();
        assert_eq!(
            reports,
            [(1, 4), (2, 4), (3, 4), (4, 4)],
            "threads={threads}"
        );

        let token = CancelToken::new();
        let stop = token.clone();
        let control = LayoutControl::new()
            .cancel_token(&token)
            .on_progress(move |_| stop.cancel());
        let error = session.paginate(&settings, control).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Cancelled, "threads={threads}");
    }
}

#[test]
fn paginate_fails_where_layout_fails() {
    let (mut session, settings) = session(1, BookBuilder::new().build().unwrap());
    let error = session
        .paginate(&settings, LayoutControl::new())
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
}

#[test]
fn a_pagination_can_be_sent_to_another_thread() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Pagination>();
}
