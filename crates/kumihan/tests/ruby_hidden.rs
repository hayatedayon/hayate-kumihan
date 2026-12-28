//! ルビの中の、画面に出ない字と読みの扱い。
#![cfg(feature = "epub")]

mod common;

use common::{epub_bytes, xhtml, EpubItem};
use hayate_kumihan::{
    assist::{A11yOptions, A11yRole},
    formats::Format,
    search::SearchOptions,
    speech::{RubyHandling, SpeechOptions},
    Book, BookSession, Engine, LayoutSettings, OpenOptions,
};

fn session(body: &str) -> (BookSession, LayoutSettings) {
    let item = |id, href, media| EpubItem { id, href, media };
    let bytes = epub_bytes(
        "t",
        &[item("c", "c.xhtml", "application/xhtml+xml")],
        &["c"],
        &[("c.xhtml", xhtml("", body).into_bytes())],
    );
    let book: Book = OpenOptions::default()
        .open_bytes(&bytes, Format::Epub)
        .unwrap();
    let engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    (engine.session(book).unwrap(), LayoutSettings::default())
}

/// 検索に当たった数、読み上げの文、読み上げの木の見える字。
fn found(body: &str, query: &str) -> (usize, String, String) {
    let (mut session, settings) = session(body);
    let mut options = SearchOptions::default();
    options.skip_hidden = true;
    let hits = session.search(&settings, query, &options).unwrap().hits;
    let spoken: String = session
        .speech_segments(0, &settings, &SpeechOptions::default())
        .unwrap()
        .segments
        .into_iter()
        .map(|segment| segment.text)
        .collect();
    let tree = session
        .accessibility_tree(0, &settings, &A11yOptions::new())
        .unwrap();
    let visible = tree.root().visible_text().to_string();
    (hits.len(), spoken, visible)
}

#[test]
fn a_hidden_element_in_the_base_is_not_searched_or_spoken() {
    for hidden in [
        "<span style=\"display:none\">隠</span>",
        "<span hidden=\"\">隠</span>",
        "<span style=\"visibility:hidden\">隠</span>",
    ] {
        for rt in ["<rt>かんじ</rt>", ""] {
            let body = format!("<p>前<ruby>漢{hidden}字{rt}</ruby>後</p>");
            let (hits, spoken, visible) = found(&body, "隠");
            assert_eq!(hits, 0, "{body}");
            assert!(!spoken.contains('隠'), "{body}: {spoken}");
            assert!(!visible.contains('隠'), "{body}: {visible}");
            assert!(
                visible.contains('漢') && visible.contains('字'),
                "{body}: {visible}"
            );
        }
    }
}

/// ルビの節の（読み、読みが画面に出ていないか）。
fn readings(body: &str, ruby_visible: bool) -> Vec<(Option<String>, bool)> {
    let (mut session, mut settings) = session(body);
    settings.ruby_visible = ruby_visible;
    let tree = session
        .accessibility_tree(0, &settings, &A11yOptions::new())
        .unwrap();
    assert!(tree
        .root()
        .spoken_text(RubyHandling::Reading)
        .to_string()
        .contains("かんじ"));
    tree.nodes()
        .filter(|node| node.role() == A11yRole::Ruby)
        .map(|node| (node.reading().map(str::to_string), node.is_reading_hidden()))
        .collect()
}

#[test]
fn a_reading_that_is_not_drawn_says_so() {
    let kept = |hidden| vec![(Some("かんじ".to_string()), hidden)];
    let ruby = |rt: &str| format!("<p><ruby>漢字{rt}</ruby></p>");
    let plain = ruby("<rt>かんじ</rt>");
    assert_eq!(readings(&plain, true), kept(false));
    assert_eq!(readings(&plain, false), kept(true));
    for rt in [
        "<rt style=\"display:none\">かんじ</rt>",
        "<rt hidden=\"\">かんじ</rt>",
        "<rt style=\"visibility:hidden\">かんじ</rt>",
        "<rt><span style=\"display:none\">かんじ</span></rt>",
    ] {
        assert_eq!(readings(&ruby(rt), true), kept(true), "{rt}");
    }
    // 一部でも出ていれば、読みは画面にある。
    let part = ruby("<rt>かん<span style=\"display:none\">じ</span></rt>");
    assert_eq!(readings(&part, true), kept(false));
    // 本だけの木は画面を知らない。
    let (session, _) = session(&ruby("<rt hidden=\"\">かんじ</rt>"));
    let tree = session
        .book()
        .chapter(0)
        .unwrap()
        .accessibility_tree()
        .unwrap();
    assert!(tree.nodes().all(|node| !node.is_reading_hidden()));
}
