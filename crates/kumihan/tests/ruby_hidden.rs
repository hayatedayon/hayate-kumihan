//! ルビの中の、画面に出ない字と読みの扱い。
#![cfg(feature = "epub")]

mod common;

use common::{epub_bytes, xhtml, EpubItem};
use hayate_kumihan::{
    assist::{A11yOptions, A11yRole},
    formats::Format,
    search::SearchOptions,
    speech::{RubyHandling, SpeechOptions},
    Book, BookSession, DisplayItem, Engine, LayoutSettings, OpenOptions,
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

/// 読み上げが読む文と、読み上げの木が読む文。
fn spoken(body: &str) -> (String, String) {
    let (mut session, settings) = session(body);
    let speech: String = session
        .speech_segments(0, &settings, &SpeechOptions::default())
        .unwrap()
        .segments
        .into_iter()
        .map(|segment| segment.spoken)
        .collect();
    let tree = session
        .accessibility_tree(0, &settings, &A11yOptions::new())
        .unwrap();
    let tree = tree.root().spoken_text(RubyHandling::Reading).to_string();
    (speech, tree)
}

#[test]
fn speech_and_the_tree_read_a_partly_hidden_base_the_same() {
    let hidden = "<span style=\"display:none\">隠</span>";
    for base in [format!("漢{hidden}字"), format!("{hidden}漢字")] {
        let body = format!("<p>前<ruby>{base}<rt>かんじ</rt></ruby>後</p>");
        let (speech, tree) = spoken(&body);
        assert_eq!(speech, "前かんじ後", "{body}");
        assert_eq!(tree, "前かんじ後", "{body}");
    }
    for base in [hidden.to_string(), format!("{hidden}<br/>")] {
        let body = format!("<p>前<ruby>{base}<rt>かんじ</rt></ruby>後</p>");
        let (speech, tree) = spoken(&body);
        assert!(!speech.contains("かんじ"), "{body}: {speech:?}");
        assert!(!tree.contains("かんじ"), "{body}: {tree:?}");
    }
}

#[test]
fn a_reading_over_a_base_that_is_all_hidden_is_not_drawn() {
    let body = "<p>前<ruby><span style=\"display:none\">隠</span><rt>かんじ</rt></ruby>後</p>";
    let (_, mut settings) = session(body);
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine
        .load_user_font_file(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fonts/HayateTestSerif.ttf"
        ))
        .unwrap();
    settings.font_family = font.families[0].clone();
    let (opened, _) = session(body);
    let page = engine
        .session(opened.book().clone())
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
        .remove(0);
    let drawn: String = page
        .items()
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) => Some(g.source_char()),
            _ => None,
        })
        .collect();
    assert_eq!(drawn, "前後");
}

#[test]
fn a_ruby_keeps_its_number_when_the_start_of_the_base_is_hidden() {
    let body =
        "<p>前<ruby><span style=\"display:none\">隠</span>漢<b>字</b><rt>かんじ</rt></ruby></p>";
    let (mut session, settings) = session(body);
    let screen = session
        .accessibility_tree(0, &settings, &A11yOptions::new())
        .unwrap();
    let book = session
        .book()
        .chapter(0)
        .unwrap()
        .accessibility_tree()
        .unwrap();
    let ruby = |tree: &hayate_kumihan::assist::A11yTree| {
        tree.nodes()
            .find(|node| node.role() == A11yRole::Ruby)
            .map(|node| node.id())
            .unwrap()
    };
    assert_eq!(ruby(&screen), ruby(&book));
}

/// 組んだ 1 ページ目に出る字。
fn drawn(body: &str) -> String {
    let (opened, mut settings) = session(body);
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let font = engine
        .load_user_font_file(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fonts/HayateTestSerif.ttf"
        ))
        .unwrap();
    settings.font_family = font.families[0].clone();
    let page = engine
        .session(opened.book().clone())
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages
        .remove(0);
    page.items()
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) => Some(g.source_char()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_hidden_base_with_only_spaces_left_has_no_reading() {
    let hidden = "<span style=\"display:none\">隠</span>";
    for base in [format!("{hidden} "), format!(" {hidden}")] {
        let body = format!("<p>前<ruby>{base}<rt>かんじ</rt></ruby>後</p>");
        let (speech, tree) = spoken(&body);
        assert!(!speech.contains("かんじ"), "{body}: {speech:?}");
        assert!(!tree.contains("かんじ"), "{body}: {tree:?}");
        assert!(!drawn(&body).contains('か'), "{body}: {}", drawn(&body));
    }
}

#[test]
fn text_added_around_a_reading_is_not_drawn_when_the_base_is_hidden() {
    let body = "<style>rt::before{content:\"（\"}rt::after{content:\"）\"}</style>\
                <p>前<ruby><span style=\"display:none\">隠</span><rt>かんじ</rt></ruby>後</p>";
    assert_eq!(drawn(body), "前後");
    let (_, tree) = spoken(body);
    assert_eq!(tree, "前後");
}

#[test]
fn a_numbered_ruby_with_generated_text_inside_keeps_its_number() {
    // 頭の区切りは CSS で落ち、空白の後と親の字の途中に生成した字が入る。
    let style = "<style>b::before{content:\"【\"}b::after{content:\"】\"}</style>";
    let hidden = "<span style=\"display:none\">隠</span>";
    for base in [
        format!("{hidden}漢 <b>字</b>"),
        format!("{hidden}<b>漢</b>字"),
        format!("{hidden}漢<b>中</b>字"),
    ] {
        let body = format!("{style}<p>前<ruby>{base}<rt>かんじ</rt></ruby>後</p>");
        let (mut session, settings) = session(&body);
        let screen = session
            .accessibility_tree(0, &settings, &A11yOptions::new())
            .unwrap();
        let book = session
            .book()
            .chapter(0)
            .unwrap()
            .accessibility_tree()
            .unwrap();
        let ruby = |tree: &hayate_kumihan::assist::A11yTree| {
            tree.nodes()
                .find(|node| node.role() == A11yRole::Ruby)
                .map(|node| node.id())
                .unwrap()
        };
        assert_eq!(ruby(&screen), ruby(&book), "{body}");
        let added: Vec<&str> = screen
            .nodes()
            .filter_map(|node| node.generated_text())
            .collect();
        assert_eq!(added, ["【", "】"], "{body}");
    }
}
