//! `EngineBuilder` が下げる、組むときの上限。

use crate::book::Inner;
use crate::book::{Book, ChapterPart};
use crate::{Engine, LayoutSettings, LayoutWarningKind, Limit};

const SERIF: &[u8] = include_bytes!("../../tests/fonts/HayateTestSerif.ttf");

fn book() -> Book {
    Inner {
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: format!(
                "<html><body>{}</body></html>",
                "<p>あいうえお</p>".repeat(200)
            )
            .into(),
            linear: true,
            ..Default::default()
        }],
        ..Default::default()
    }
    .into_test_book()
}

fn laid(engine: &Engine) -> (usize, Vec<LayoutWarningKind>) {
    let layout = engine
        .session(book())
        .unwrap()
        .layout(&LayoutSettings::default())
        .unwrap();
    (
        layout.pages.len(),
        layout.warnings.iter().map(|w| w.kind).collect(),
    )
}

#[test]
fn a_lowered_limit_cuts_the_chapter_and_warns() {
    let whole = laid(&Engine::new());
    assert!(whole.0 > 2 && whole.1.is_empty(), "{whole:?}");

    let pages = laid(&Engine::builder().max_pages(2).build());
    assert_eq!(pages.0, 2, "{pages:?}");
    assert_eq!(pages.1, [LayoutWarningKind::LimitReached(Limit::Pages)]);

    let items = laid(&Engine::builder().max_display_items(100).build());
    assert!(items.0 < whole.0, "{items:?}");
    assert_eq!(
        items.1,
        [LayoutWarningKind::LimitReached(Limit::DisplayItems)]
    );
}

#[test]
fn a_lowered_limit_changes_the_environment_key_and_a_raised_one_does_not() {
    let key = Engine::new().layout_environment_key();
    let raised = Engine::builder()
        .max_pages(usize::MAX)
        .max_display_items(usize::MAX)
        .max_user_font_bytes(u64::MAX)
        .build();
    assert_eq!(raised.layout_environment_key(), key);
    let pages = Engine::builder().max_pages(2).build();
    let items = Engine::builder().max_display_items(2).build();
    assert_ne!(pages.layout_environment_key(), key);
    assert_ne!(
        items.layout_environment_key(),
        pages.layout_environment_key()
    );
    let session = pages.session(book()).unwrap();
    assert_eq!(
        session.layout_environment_key(),
        pages.layout_environment_key()
    );
    let mut session = session;
    let layout = session.layout(&LayoutSettings::default()).unwrap();
    assert_eq!(
        layout.layout_environment_key(),
        pages.layout_environment_key()
    );
}

#[test]
fn a_user_font_over_the_lowered_size_is_refused() {
    let size = SERIF.len() as u64;
    let mut small = Engine::builder().max_user_font_bytes(size - 1).build();
    let error = small.load_user_font_bytes(SERIF).unwrap_err();
    assert_eq!(error.kind(), crate::ErrorKind::LimitExceeded);
    let dir = std::env::temp_dir().join(format!("kumihan-ceiling-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("f.ttf");
    std::fs::write(&path, SERIF).unwrap();
    let error = small.load_user_font_file(&path).unwrap_err();
    assert_eq!(error.kind(), crate::ErrorKind::LimitExceeded);
    let mut exact = Engine::builder().max_user_font_bytes(size).build();
    exact.load_user_font_file(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir(&dir).unwrap();
}

/// 1 つの段落が何ページにもなる本でも、区間の途中で止まり、上限を超えない。
#[test]
fn one_long_paragraph_is_cut_at_the_limits() {
    let mut long = book();
    long.chapters[0].xhtml =
        format!("<html><body><p>{}</p></body></html>", "あ".repeat(20_000)).into();
    let cut = |engine: Engine| {
        let layout = engine
            .session(long.clone())
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap();
        let items: usize = layout.pages.iter().map(|p| p.items.len()).sum();
        let kinds: Vec<_> = layout.warnings.iter().map(|w| w.kind).collect();
        (layout.pages.len(), items, kinds)
    };
    let pages = cut(Engine::builder().max_pages(3).build());
    assert_eq!(pages.0, 3, "{pages:?}");
    assert_eq!(pages.2, [LayoutWarningKind::LimitReached(Limit::Pages)]);

    // 1 つの段落の項目は、ブロックの上限でも切れる。どちらの知らせでも、項目は上限を超えない。
    for limit in [100, 1000] {
        let items = cut(Engine::builder().max_display_items(limit).build());
        assert!(items.1 > 0 && items.1 <= limit, "{limit}: {items:?}");
        assert!(!items.2.is_empty(), "{limit}: {items:?}");
    }
}

/// 項目の上限で 1 ページ目を切ったときは、落とした字のリンクの矩形も残さず、欄外の字も
/// 上限を超えない。
#[test]
fn a_cut_page_keeps_no_link_or_margin_box_past_the_limit() {
    let mut linked = book();
    linked.chapters[0].xhtml = "<html><body><p><ruby>あ<rt>いいいいいいいい</rt></ruby>\
        <a href=\"https://example.com/\">う</a></p></body></html>"
        .to_string()
        .into();
    let css = "@page { @bottom-center { content: \"うううううううう\" } }".to_string();
    linked.css_files = vec![("style.css".to_string(), css.clone())];
    linked.css = css;
    let lay = |limit: usize| {
        let layout = Engine::builder()
            .max_display_items(limit)
            .build()
            .session(linked.clone())
            .unwrap()
            .layout(&LayoutSettings::default())
            .unwrap();
        let items: usize = layout.pages.iter().map(|p| p.items.len()).sum();
        let links: usize = layout.pages.iter().map(|p| p.links().len()).sum();
        let kinds: Vec<_> = layout.warnings.iter().map(|w| w.kind).collect();
        (items, links, kinds)
    };
    let whole = lay(1000);
    assert!(
        whole.0 > 12 && whole.1 == 1 && whole.2.is_empty(),
        "{whole:?}"
    );
    // ルビの字で、リンクより前に上限を超える。
    let cut = lay(5);
    // 上限は項目と行を合わせて数えるので、残るのは項目 4 つと行 1 つ。
    assert_eq!((cut.0, cut.1), (4, 0), "{cut:?}");
    assert_eq!(
        cut.2,
        [LayoutWarningKind::LimitReached(Limit::DisplayItems)]
    );
    // 本文は入り、欄外の字で超える。
    let margin = lay(whole.0 - 3);
    assert!(margin.0 <= whole.0 - 3, "{margin:?}");
    assert_eq!(
        margin.2,
        [LayoutWarningKind::LimitReached(Limit::DisplayItems)]
    );
}
