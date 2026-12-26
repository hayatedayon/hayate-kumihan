//! `BookSession::chapter_pages` の検査。`ChapterPages` を最後まで回して集めたページは、
//! `layout_chapter` のページと同じ。
use hayate_kumihan::{
    Book, BookPosition, BookSession, CancelToken, Chapter, ChapterRange, CharOffset, Engine,
    ErrorKind, LayoutControl, LayoutSettings, Page,
};

const SERIF: &[u8] = include_bytes!("fonts/HayateTestSerif.ttf");
const MATH: &[u8] = include_bytes!("fonts/HayateTestMath.ttf");

/// 章ごとに中身の違う本。画像だけのページ、リンク、流れの外の章を含む。
fn book() -> Book {
    let body =
        "<p>これは章の本文の段落で、<a href=\"c0.xhtml\">最初の章</a>へ戻るリンクもあります。</p>"
            .repeat(70);
    let mut book = Book::default();
    let chapters = [
        format!("<h1>始め</h1>{body}"),
        "<p>短い章。</p>".to_string(),
        format!("{body}<div style=\"break-before: page\"><hr/></div><p style=\"break-before: page\">終わり</p>"),
        "<div style=\"break-after: page\"><hr/></div><p>次の頁。</p>".to_string(),
        String::new(),
    ];
    for (i, body) in chapters.into_iter().enumerate() {
        let mut chapter = Chapter::default();
        chapter.href = format!("c{i}.xhtml");
        chapter.xhtml = format!("<html><body>{body}</body></html>");
        chapter.linear = i != 2;
        book.chapters.push(chapter);
    }
    book
}

fn open(book: Book) -> (Engine, BookSession, LayoutSettings) {
    let mut engine = Engine::builder().system_fonts(false).build();
    let font = engine.load_user_font_bytes(SERIF).unwrap();
    let mut settings = LayoutSettings::default();
    settings.font_family = font.families[0].clone();
    let session = engine.session(book).unwrap();
    (engine, session, settings)
}

fn seen(pages: &[Page]) -> Vec<String> {
    pages.iter().map(|page| format!("{page:?}")).collect()
}

/// 決まった順の、ばらつく数。
fn scatter(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

#[test]
fn chapter_pages_can_be_sent_to_another_thread() {
    fn send<T: Send>() {}
    send::<hayate_kumihan::ChapterPages>();
}

#[test]
fn next_page_gives_the_pages_of_layout_chapter() {
    let (_engine, mut session, settings) = open(book());
    for chapter in 0..5 {
        let layout = session.layout_chapter(chapter, &settings).unwrap();
        let mut job = session.chapter_pages(chapter, &settings).unwrap();
        assert_eq!(job.next_page_index(), 0);
        assert!(job.pagination().is_none());
        assert!(job.warnings().is_empty());
        let mut pages = Vec::new();
        while let Some(page) = job.next_page(&mut session, LayoutControl::new()).unwrap() {
            pages.push(page);
            assert_eq!(job.next_page_index(), pages.len());
            assert_eq!(
                job.pagination().is_some(),
                pages.len() == layout.pages.len(),
                "chapter {chapter}"
            );
        }
        assert_eq!(seen(&pages), seen(&layout.pages), "chapter {chapter}");
        assert_eq!(job.warnings(), layout.warnings);
        assert!(job
            .next_page(&mut session, LayoutControl::new())
            .unwrap()
            .is_none());
        assert_eq!(job.next_page_index(), layout.pages.len());

        let pagination = job.pagination().unwrap();
        assert_eq!(
            pagination.layout_environment_key(),
            layout.layout_environment_key()
        );
        assert_eq!(pagination.chapters().collect::<Vec<_>>(), [chapter]);
        let ranges: Vec<Option<ChapterRange>> = (0..=layout.pages.len())
            .map(|i| pagination.page_range(i))
            .collect();
        let expected: Vec<Option<ChapterRange>> = layout
            .pages
            .iter()
            .map(|p| Some(p.range()))
            .chain([None])
            .collect();
        assert_eq!(ranges, expected);
    }
}

#[test]
fn skipping_and_taking_pages_can_be_mixed() {
    let (_engine, mut session, settings) = open(book());
    let mut seed = 0x2545_f491_4f6c_dd1d;
    for chapter in 0..5 {
        let layout = session.layout_chapter(chapter, &settings).unwrap();
        for _ in 0..4 {
            let mut job = session.chapter_pages(chapter, &settings).unwrap();
            for (i, expected) in layout.pages.iter().enumerate() {
                if scatter(&mut seed) % 2 == 0 {
                    let range = job
                        .skip_page(&mut session, LayoutControl::new())
                        .unwrap()
                        .unwrap();
                    assert_eq!(range, expected.range(), "chapter {chapter} page {i}");
                } else {
                    let page = job
                        .next_page(&mut session, LayoutControl::new())
                        .unwrap()
                        .unwrap();
                    assert_eq!(format!("{page:?}"), format!("{expected:?}"));
                }
            }
            assert!(job
                .skip_page(&mut session, LayoutControl::new())
                .unwrap()
                .is_none());
            assert!(job.pagination().is_some());
        }
    }
}

#[test]
fn dropping_a_job_midway_leaves_the_session_usable() {
    let (_engine, mut session, settings) = open(book());
    let first = session.layout_chapter(0, &settings).unwrap();
    let second = session.layout_chapter(2, &settings).unwrap();
    let mut a = session.chapter_pages(0, &settings).unwrap();
    let mut b = session.chapter_pages(2, &settings).unwrap();
    let a0 = a.next_page(&mut session, LayoutControl::new()).unwrap();
    let between = session.layout_chapter(1, &settings).unwrap();
    assert_eq!(between.pages.len(), 1);
    let b0 = b.next_page(&mut session, LayoutControl::new()).unwrap();
    assert_eq!(
        format!("{:?}", a0.unwrap()),
        format!("{:?}", first.pages[0])
    );
    assert_eq!(
        format!("{:?}", b0.unwrap()),
        format!("{:?}", second.pages[0])
    );
    drop(a);
    assert_eq!(
        seen(&session.layout_chapter(0, &settings).unwrap().pages),
        seen(&first.pages)
    );
    let b1 = b.next_page(&mut session, LayoutControl::new()).unwrap();
    assert_eq!(
        format!("{:?}", b1.unwrap()),
        format!("{:?}", second.pages[1])
    );
}

#[test]
fn another_session_is_refused_and_ends_the_job() {
    let (engine, mut session, settings) = open(book());
    // 同じ本を同じ engine で開き直しても、別の session。
    let mut other = engine
        .session(std::sync::Arc::clone(session.book()))
        .unwrap();
    for start in [false, true] {
        let mut job = session.chapter_pages(0, &settings).unwrap();
        if start {
            job.next_page(&mut session, LayoutControl::new()).unwrap();
        }
        let error = job.next_page(&mut other, LayoutControl::new()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
        assert!(job.next_page(&mut session, LayoutControl::new()).is_err());
        assert!(job.skip_page(&mut session, LayoutControl::new()).is_err());
        assert!(job
            .skip_to(&mut session, CharOffset::new(0), LayoutControl::new())
            .is_err());
    }
}

#[test]
fn a_cancelled_job_stays_ended() {
    let (_engine, mut session, settings) = open(book());
    for start in [false, true] {
        let mut job = session.chapter_pages(0, &settings).unwrap();
        if start {
            job.next_page(&mut session, LayoutControl::new()).unwrap();
        }
        let token = CancelToken::new();
        token.cancel();
        let error = job
            .next_page(&mut session, LayoutControl::new().cancel_token(&token))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Cancelled);
        let again = job
            .next_page(&mut session, LayoutControl::new())
            .unwrap_err();
        assert_eq!(again.kind(), ErrorKind::Cancelled);
        assert!(job.pagination().is_none());
    }
}

#[test]
fn skip_to_stops_before_the_page_that_holds_the_offset() {
    let (_engine, mut session, settings) = open(book());
    for chapter in 0..5 {
        let layout = session.layout_chapter(chapter, &settings).unwrap();
        let end = layout
            .pages
            .iter()
            .map(|p| p.range().end().char_offset)
            .max()
            .unwrap();
        for offset in layout
            .pages
            .iter()
            .flat_map(|p| [p.range().start().char_offset, p.range().end().char_offset])
        {
            let holding = BookPosition::new(chapter, offset)
                .page_in(&layout.pages)
                .unwrap();
            let mut job = session.chapter_pages(chapter, &settings).unwrap();
            job.skip_to(&mut session, offset, LayoutControl::new())
                .unwrap();
            assert_eq!(
                job.next_page_index(),
                holding,
                "chapter {chapter} {offset:?}"
            );
        }
        let mut job = session.chapter_pages(chapter, &settings).unwrap();
        job.skip_to(&mut session, end + 100, LayoutControl::new())
            .unwrap();
        assert_eq!(job.next_page_index(), layout.pages.len() - 1);
        // 通り過ぎた位置へは戻らない。
        job.skip_to(&mut session, CharOffset::new(0), LayoutControl::new())
            .unwrap();
        assert_eq!(job.next_page_index(), layout.pages.len() - 1);
    }
}

#[test]
fn bad_arguments_are_refused_before_anything_is_laid_out() {
    let (_engine, mut session, mut settings) = open(book());
    let error = session.chapter_pages(5, &settings).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    settings.page_width = f32::NAN;
    let error = session.chapter_pages(0, &settings).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
}

#[test]
fn a_font_added_midway_makes_the_key_of_no_set_of_fonts() {
    let (mut engine, mut session, settings) = open(book());
    let before = session.layout_environment_key();
    let mut job = session.chapter_pages(0, &settings).unwrap();
    job.next_page(&mut session, LayoutControl::new()).unwrap();
    engine.load_user_font_bytes(MATH).unwrap();
    let after = session.layout_environment_key();
    assert_ne!(before, after);
    while job
        .skip_page(&mut session, LayoutControl::new())
        .unwrap()
        .is_some()
    {}
    let key = job.pagination().unwrap().layout_environment_key();
    assert_ne!(key, before);
    assert_ne!(key, after);
}
