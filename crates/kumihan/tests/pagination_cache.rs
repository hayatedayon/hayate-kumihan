//! `PaginationCache` の検査: 組んだ境から作る、章ごとに足して作る、引く、保存して読み戻す、
//! 使えるかを調べる。
use hayate_kumihan::cache::{CacheError, PaginationCache, StaleReason};
use hayate_kumihan::reading::page_labels;
use hayate_kumihan::{
    Book, BookBuilder, BookPosition, ChapterSpec, CharOffset, Color, Engine, Error, ErrorKind,
    LayoutControl, LayoutSettings, NonLinear, TocItem,
};

const SERIF: &[u8] = include_bytes!("fonts/HayateTestSerif.ttf");

/// 4 章の本。2 番目は字が無く、3 番目は本の流れの外にある。
fn book() -> Book {
    builder(4).build().unwrap()
}

/// [`book`] の初めの `chapters` 章を持つ本の作り手。
fn builder(chapters: usize) -> BookBuilder {
    let mut book = BookBuilder::new();
    for i in 0..chapters {
        let mut body: String = (0..if i == 1 { 0 } else { 20 + i * 7 })
            .map(|p| {
                format!(
                    "<p id=\"p{p}\">これは章の本文の段落で、ページを何枚か使う長さにします。</p>"
                )
            })
            .collect();
        body.insert_str(0, "<div id=\"top\"></div>");
        let xhtml = format!("<html><body>{body}</body></html>");
        let chapter = ChapterSpec::new(format!("c{i}.xhtml"), xhtml).with_linear(i != 2);
        book = book.chapter(chapter);
    }
    book
}

fn engine() -> (Engine, LayoutSettings) {
    let mut engine = Engine::builder().system_fonts(false).build();
    let font = engine.load_user_font_bytes(SERIF).unwrap();
    let mut settings = LayoutSettings::default();
    settings.page_width = 400.0;
    settings.page_height = 600.0;
    settings.font_family = font.families[0].clone();
    (engine, settings)
}

/// 本の位置を、章の外まで総当たりにする。
fn positions() -> impl Iterator<Item = BookPosition> {
    (0..6).flat_map(|chapter| {
        (0..1200).map(move |offset| BookPosition::new(chapter, CharOffset::new(offset)))
    })
}

#[test]
fn a_cache_has_the_pages_of_the_layout_it_was_made_from() {
    let (engine, settings) = engine();
    let book = book();
    let mut session = engine.session(book.clone()).unwrap();
    let layout = session.layout(&settings).unwrap();
    let paginated = session.paginate(&settings, LayoutControl::new()).unwrap();
    let cache = PaginationCache::from_pagination(&layout.pagination()).unwrap();
    assert_eq!(
        cache,
        PaginationCache::from_pagination(&paginated.pagination).unwrap()
    );
    assert_eq!(cache.page_count(), layout.pages.len());
    for (i, page) in layout.pages.iter().enumerate() {
        assert_eq!(cache.page_range(i), Some(page.range()));
    }
    assert_eq!(cache.page_range(layout.pages.len()), None);
    cache
        .check(&book, &settings, layout.layout_environment_key())
        .unwrap();

    let text = cache.to_text();
    let restored = PaginationCache::from_text(&text).unwrap();
    assert_eq!(restored, cache);
    assert_eq!(restored.to_text(), text);
}

#[test]
fn a_cache_finds_the_page_and_the_progress_that_the_pages_give() {
    let (engine, mut settings) = engine();
    for non_linear in [NonLinear::OutOfFlow, NonLinear::InFlow] {
        settings.non_linear = non_linear;
        let layout = engine.session(book()).unwrap().layout(&settings).unwrap();
        let cache = PaginationCache::from_pagination(&layout.pagination()).unwrap();
        for position in positions() {
            assert_eq!(
                cache.page_for_position(position),
                position.page_in(&layout.pages),
                "{position:?}"
            );
            assert_eq!(
                cache.page_progress(position),
                position.page_progress_in(&layout.pages),
                "{position:?}"
            );
        }
    }
}

#[test]
fn a_cache_gives_the_page_labels_of_the_pages() {
    let (engine, settings) = engine();
    let mut book = builder(4);
    for (target, label) in [
        ("c0.xhtml#p1", "iv"),
        ("c3.xhtml#top", "12"),
        ("c3.xhtml#p6", "20"),
    ] {
        book = book.page_list_entry(TocItem::new(label, target));
    }
    let book = book.build().unwrap();
    assert!(book.warnings().is_empty());
    let layout = engine
        .session(book.clone())
        .unwrap()
        .layout(&settings)
        .unwrap();
    let cache = PaginationCache::from_pagination(&layout.pagination()).unwrap();
    assert_eq!(
        cache.page_labels(&book).unwrap(),
        page_labels(&book, &layout.pages).unwrap()
    );
}

#[test]
fn chapters_pushed_in_any_order_make_the_cache_of_the_whole_book() {
    let (engine, settings) = engine();
    let book = book();
    let mut session = engine.session(book.clone()).unwrap();
    let whole = session.layout(&settings).unwrap();
    let env = whole.layout_environment_key();
    let mut builder = PaginationCache::builder(&book, &settings, env).unwrap();
    for chapter in [3, 0, 1, 0] {
        let layout = session.layout_chapter(chapter, &settings).unwrap();
        builder.push(&layout.pagination()).unwrap();
    }
    assert_eq!(
        builder.finish().unwrap(),
        PaginationCache::from_pagination(&whole.pagination()).unwrap()
    );
}

#[test]
fn a_cache_is_not_made_from_part_of_a_book() {
    let (engine, settings) = engine();
    let book = book();
    let mut session = engine.session(book.clone()).unwrap();
    let first = session.layout_chapter(0, &settings).unwrap();
    assert_eq!(
        PaginationCache::from_pagination(&first.pagination()),
        Err(CacheError::Incomplete)
    );
    let mut builder =
        PaginationCache::builder(&book, &settings, first.layout_environment_key()).unwrap();
    builder.push(&first.pagination()).unwrap();
    assert_eq!(builder.finish(), Err(CacheError::Incomplete));
}

#[test]
fn a_layout_of_one_chapter_goes_to_a_builder_even_when_it_is_the_only_chapter() {
    let (engine, settings) = engine();
    let book = builder(1).build().unwrap();
    let layout = engine
        .session(book.clone())
        .unwrap()
        .layout_chapter(0, &settings)
        .unwrap();
    assert_eq!(
        PaginationCache::from_pagination(&layout.pagination()),
        Err(CacheError::Incomplete)
    );
    let mut builder =
        PaginationCache::builder(&book, &settings, layout.layout_environment_key()).unwrap();
    builder.push(&layout.pagination()).unwrap();
    assert_eq!(builder.finish().unwrap().page_count(), layout.pages.len());
}

#[test]
fn the_builder_refuses_pages_of_another_book_other_settings_or_other_fonts() {
    let (mut engine, settings) = engine();
    let book = book();
    let mut session = engine.session(book.clone()).unwrap();
    let layout = session.layout_chapter(0, &settings).unwrap();
    let env = layout.layout_environment_key();

    let other_book = builder(3).build().unwrap();
    let mut larger = settings.clone();
    larger.font_size += 1.0;
    for (book, settings, reason) in [
        (&other_book, &settings, StaleReason::Book),
        (&book, &larger, StaleReason::Settings),
    ] {
        let mut builder = PaginationCache::builder(book, settings, env).unwrap();
        assert_eq!(
            builder.push(&layout.pagination()),
            Err(CacheError::Stale(reason))
        );
    }

    engine
        .load_user_font_bytes(include_bytes!("fonts/HayateTestDash.ttf"))
        .unwrap();
    let mut builder =
        PaginationCache::builder(&book, &settings, engine.layout_environment_key()).unwrap();
    assert_eq!(
        builder.push(&layout.pagination()),
        Err(CacheError::Stale(StaleReason::Environment))
    );

    // 本の流れの外の章は足せない。
    let outside = session.layout_chapter(2, &settings).unwrap();
    let mut builder =
        PaginationCache::builder(&book, &settings, outside.layout_environment_key()).unwrap();
    assert_eq!(
        builder.push(&outside.pagination()),
        Err(CacheError::ChapterOutOfRange(2))
    );
}

#[test]
fn check_says_why_a_cache_cannot_be_used() {
    let (engine, settings) = engine();
    let book = book();
    let layout = engine
        .session(book.clone())
        .unwrap()
        .layout(&settings)
        .unwrap();
    let env = layout.layout_environment_key();
    let cache = PaginationCache::from_pagination(&layout.pagination()).unwrap();

    let other_book = builder(3).build().unwrap();
    assert_eq!(
        cache.check(&other_book, &settings, env),
        Err(CacheError::Stale(StaleReason::Book))
    );
    let mut larger = settings.clone();
    larger.font_size += 1.0;
    assert_eq!(
        cache.check(&book, &larger, env),
        Err(CacheError::Stale(StaleReason::Settings))
    );
    let other_env = Engine::builder()
        .system_fonts(false)
        .build()
        .layout_environment_key();
    assert_eq!(
        cache.check(&book, &settings, other_env),
        Err(CacheError::Stale(StaleReason::Environment))
    );
}

#[test]
fn colours_do_not_change_the_pages_or_the_key_of_the_settings() {
    let (engine, settings) = engine();
    let coloured = settings
        .clone()
        .with_text_color(Color::rgb(1, 2, 3))
        .with_background_color(Color::rgb(4, 5, 6))
        .with_override_css_color(true);
    assert_eq!(settings.pagination_key(), coloured.pagination_key());
    let mut session = engine.session(book()).unwrap();
    assert_eq!(
        session
            .paginate(&settings, LayoutControl::new())
            .unwrap()
            .pagination
            .page_count(),
        session
            .paginate(&coloured, LayoutControl::new())
            .unwrap()
            .pagination
            .page_count()
    );
    let plain = session.layout(&settings).unwrap();
    let painted = session.layout(&coloured).unwrap();
    assert_eq!(
        PaginationCache::from_pagination(&plain.pagination()).unwrap(),
        PaginationCache::from_pagination(&painted.pagination()).unwrap()
    );
}

#[test]
fn a_cache_error_is_an_error_of_the_library() {
    let too_many = Error::from(CacheError::TooManyPages);
    assert_eq!(too_many.kind(), ErrorKind::LimitExceeded);
    let stale = Error::from(CacheError::Stale(StaleReason::Book));
    assert_eq!(stale.kind(), ErrorKind::InvalidInput);
    assert_eq!(
        std::error::Error::source(&stale).and_then(|e| e.downcast_ref::<CacheError>()),
        Some(&CacheError::Stale(StaleReason::Book))
    );
    let text = "hayate-pagination-cache 13\nbook 0\nsettings 0\nfonts 0\npages 200001\n";
    assert_eq!(
        PaginationCache::from_text(text),
        Err(CacheError::TooManyPages)
    );
}
