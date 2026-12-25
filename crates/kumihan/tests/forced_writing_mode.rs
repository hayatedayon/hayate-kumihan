//! 設定の向きが本の向きを上書きしたときの組み。向きを回した本は、はじめからその向きで
//! 書いた本と同じに組まれる。
#![cfg(feature = "epub")]

use std::io::Write as _;

use hayate_kumihan::book::PageProgressionDirection;
use hayate_kumihan::contents::{effective_page_progression, spread_direction_for_book};
use hayate_kumihan::formats::Format;
use hayate_kumihan::reading::SpreadDirection;
use hayate_kumihan::{Book, Engine, LayoutSettings, OpenOptions, ScrollMode, WritingMode};

const FONT: &[u8] = include_bytes!("fonts/HayateTestSerif.ttf");
const HORIZONTAL: Option<WritingMode> = Some(WritingMode::Horizontal);
const VERTICAL: Option<WritingMode> = Some(WritingMode::Vertical);

const BODY: &str =
    "<p>地の段落です。長い文章を折り返すまで続けて書きます。長い文章を続けます。</p>\
    <p class=\"q\">指定のある段落です。<span class=\"s\">向きの違う指定の字</span>もあります。\
    長い文章を折り返すまで続けて書きます。</p>\
    <div class=\"k\">箱の中の字</div><p class=\"a\">絶対の指定。</p><p>最後の段落です。</p>";

fn book(language: &str, css: &str) -> Book {
    book_with(language, css, BODY)
}

fn book_with(language: &str, css: &str, body: &str) -> Book {
    book_with_body_attribute(language, css, "", body)
}

fn book_with_body_attribute(language: &str, css: &str, attribute: &str, body: &str) -> Book {
    let container = "<?xml version=\"1.0\"?><container version=\"1.0\" \
        xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\"><rootfiles><rootfile \
        full-path=\"content.opf\" media-type=\"application/oebps-package+xml\"/></rootfiles>\
        </container>";
    let opf = format!(
        "<?xml version=\"1.0\"?><package xmlns=\"http://www.idpf.org/2007/opf\" \
         unique-identifier=\"i\" version=\"3.0\"><metadata \
         xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:identifier id=\"i\">x</dc:identifier>\
         <dc:title>t</dc:title><dc:language>{language}</dc:language></metadata><manifest>\
         <item id=\"s\" href=\"s.css\" media-type=\"text/css\"/>\
         <item id=\"c\" href=\"c.xhtml\" media-type=\"application/xhtml+xml\"/></manifest>\
         <spine><itemref idref=\"c\"/></spine></package>"
    );
    let chapter = format!(
        "<?xml version=\"1.0\"?><html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>t</title>\
         <link rel=\"stylesheet\" href=\"s.css\"/></head><body{attribute}>{body}</body></html>"
    );
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, body) in [
        ("mimetype", "application/epub+zip"),
        ("META-INF/container.xml", container),
        ("content.opf", opf.as_str()),
        ("s.css", css),
        ("c.xhtml", chapter.as_str()),
    ] {
        zip.start_file(name, options).unwrap();
        zip.write_all(body.as_bytes()).unwrap();
    }
    OpenOptions::default()
        .open_bytes(&zip.finish().unwrap().into_inner(), Format::Epub)
        .unwrap()
}

fn lay(book: Book, modes: &[Option<WritingMode>]) -> Vec<String> {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    engine.load_user_font_bytes(FONT).unwrap();
    let mut session = engine.session(book).unwrap();
    modes
        .iter()
        .map(|&mode| {
            let mut settings = LayoutSettings::default();
            settings.page_width = 500.0;
            settings.page_height = 600.0;
            settings.margin = Some(24.0);
            settings.font_size = 20.0;
            settings.writing_mode = mode;
            let pages = session.layout(&settings).unwrap().pages;
            assert!(!pages.is_empty());
            pages
                .iter()
                .map(|p| format!("{:?} {:?}", p.writing_mode(), p.items()))
                .collect()
        })
        .collect()
}

fn one(css: &str, mode: Option<WritingMode>) -> String {
    lay(book("ja", css), &[mode]).remove(0)
}

const VERTICAL_ROOT: &str = "html{writing-mode:vertical-rl}";

/// 縦書きの本の物理の指定と、それを横へ回した指定。
const PHYSICAL: [&str; 2] = [
    ".a{border-top:3px solid red}.q{padding-top:40px;padding-right:12px;border-top:4px solid red;border-right:2px solid blue}\
     .k{width:80px;height:240px;border:1px solid blue}",
    ".a{border-left:3px solid red}.q{padding-left:40px;padding-top:12px;border-left:4px solid red;border-top:2px solid blue}\
     .k{height:80px;width:240px;border:1px solid blue}",
];

#[test]
fn a_vertical_book_forced_horizontal_reads_like_a_horizontal_book() {
    let forced = one(&format!("{VERTICAL_ROOT}{}", PHYSICAL[0]), HORIZONTAL);
    assert_eq!(forced, one(PHYSICAL[1], None));
}

#[test]
fn a_horizontal_book_forced_vertical_reads_like_a_vertical_book() {
    let forced = one(PHYSICAL[1], VERTICAL);
    assert_eq!(
        forced,
        one(&format!("{VERTICAL_ROOT}{}", PHYSICAL[0]), None)
    );
}

#[test]
fn logical_properties_follow_the_laid_direction() {
    let logical = ".q{padding-block:12px 4px;padding-inline-start:40px;\
        border-block-start:2px solid blue;border-inline-start:4px solid red}\
        .k{inline-size:240px;block-size:80px;border:1px solid blue}";
    let vertical = format!("{VERTICAL_ROOT}{logical}");
    assert_eq!(one(&vertical, HORIZONTAL), one(logical, None));
    // 本の向きで組む縦書きの本も、積む向きの指定は左右の辺になる。
    // 横書きの本を縦にしたときも同じ。
    let physical = ".q{padding-right:12px;padding-left:4px;padding-inline-start:40px;\
        border-right:2px solid blue;border-top:4px solid red}\
        .k{width:80px;height:240px;border:1px solid blue}";
    assert_eq!(
        one(logical, VERTICAL),
        one(&format!("{VERTICAL_ROOT}{physical}"), None)
    );
    assert_eq!(
        one(&vertical, None),
        one(&format!("{VERTICAL_ROOT}{physical}"), None)
    );
}

/// 本の向きと違う向きを書いた要素も、上書きした向きで組む。
#[test]
fn elements_of_the_other_direction_join_the_flow() {
    let plain = one("", None);
    let css = format!("{VERTICAL_ROOT}.s,.k{{writing-mode:horizontal-tb}}");
    assert_eq!(one(&css, HORIZONTAL), plain);
}

#[test]
fn absolute_boxes_are_laid_in_the_flow() {
    let css = format!("{VERTICAL_ROOT}.a{{position:absolute;left:10px;top:20px;z-index:5}}");
    assert_eq!(one(&css, HORIZONTAL), one("", None));
}

#[test]
fn a_setting_equal_to_the_book_changes_nothing() {
    let vertical = format!(
        "{VERTICAL_ROOT}{}.s{{writing-mode:horizontal-tb}}",
        PHYSICAL[0]
    );
    assert_eq!(one(&vertical, VERTICAL), one(&vertical, None));
    assert_eq!(one(PHYSICAL[1], HORIZONTAL), one(PHYSICAL[1], None));
    let lr = "html{writing-mode:vertical-lr}";
    assert_eq!(one(lr, VERTICAL), one(lr, None));
}

#[test]
fn switching_back_and_forth_gives_the_first_result_again() {
    let css = format!("{VERTICAL_ROOT}{}", PHYSICAL[0]);
    let laid = lay(book("ja", &css), &[None, HORIZONTAL, None, HORIZONTAL]);
    assert_eq!(laid[0], laid[2]);
    assert_eq!(laid[1], laid[3]);
    assert_ne!(laid[0], laid[1]);
}

#[test]
fn pages_and_spreads_turn_the_way_the_laid_text_reads() {
    use PageProgressionDirection::{Ltr, Rtl};
    for (language, css, mode, expected) in [
        ("ja", VERTICAL_ROOT, None, Rtl),
        ("ja", VERTICAL_ROOT, HORIZONTAL, Ltr),
        ("ar", VERTICAL_ROOT, HORIZONTAL, Rtl),
        ("ja", "", None, Ltr),
        ("ja", "", VERTICAL, Rtl),
    ] {
        let book = book(language, css);
        assert_eq!(effective_page_progression(&book, mode), expected);
        let spread = match expected {
            Rtl => SpreadDirection::RightToLeft,
            _ => SpreadDirection::LeftToRight,
        };
        assert_eq!(spread_direction_for_book(&book, mode), spread);
        let engine = Engine::builder().system_fonts(false).build();
        let session = engine.session(book).unwrap();
        let mut settings = LayoutSettings::default();
        settings.writing_mode = mode;
        assert_eq!(session.page_progression(&settings), expected);
        assert_eq!(session.spread_direction(&settings), spread);
    }
}

/// 使っていない指定に縦書きの字があるだけの横書きの本は、指定なしでは縦に組まれる。
/// 横の設定で読み直すと、書いたとおりの横書きの指定で組まれる。
#[test]
fn a_book_wrongly_taken_as_vertical_reads_as_written_when_forced_horizontal() {
    let css = ".unused{writing-mode:vertical-rl}\
        .q{padding-left:2em;border-left:3px solid red}.k{width:80%;height:3em;border:1px solid blue}";
    let plain = ".q{padding-left:2em;border-left:3px solid red}\
        .k{width:80%;height:3em;border:1px solid blue}";
    assert_eq!(one(css, HORIZONTAL), one(plain, None));
}

/// 縦書きの本の指定 `vertical` を横に上書きすると、横書きの本の指定 `horizontal` と同じになる。
fn assert_turns_into(vertical: &str, horizontal: &str) {
    let vertical = format!("{VERTICAL_ROOT}{vertical}");
    assert_eq!(
        one(&vertical, HORIZONTAL),
        one(horizontal, None),
        "{vertical}"
    );
}

#[test]
fn inline_padding_and_viewport_units_turn_with_the_box() {
    assert_turns_into(".q{padding-inline:40px 8px}", ".q{padding-inline:40px 8px}");
    assert_turns_into(
        ".k{height:80vh;width:10vw;border:1px solid blue}",
        ".k{width:80vw;height:10vh;border:1px solid blue}",
    );
    assert_turns_into(
        ".k{height:50%;width:10%;border:1px solid blue}",
        ".k{width:50%;height:10%;border:1px solid blue}",
    );
}

#[test]
fn a_box_showing_a_background_picture_keeps_its_size() {
    let css = ".k{width:300px;height:200px;background-image:url(none.png);background-repeat:no-repeat;border:1px solid blue}";
    assert_turns_into(css, css);
}

#[test]
fn a_box_with_a_tiled_background_turns() {
    assert_turns_into(
        ".k{height:200px;width:100px;background-image:url(none.png);border:1px solid blue}",
        ".k{width:200px;height:100px;background-image:url(none.png);border:1px solid blue}",
    );
}

/// `vertical-lr` は左から行を積むので、左の辺が段落の前になる。
#[test]
fn a_left_to_right_vertical_book_turns_its_left_side_to_the_top() {
    let css = "html{writing-mode:vertical-lr}\
        .q{padding-left:40px;border-left:3px solid red;padding-right:8px}";
    assert_eq!(
        one(css, HORIZONTAL),
        one(
            ".q{padding-top:40px;border-top:3px solid red;padding-bottom:8px}",
            None
        )
    );
}

#[test]
fn a_right_to_left_line_start_turns_to_the_top() {
    let css = ".q{direction:rtl;border-right:3px solid red}";
    assert_eq!(
        one(css, VERTICAL),
        one(
            &format!("{VERTICAL_ROOT}.q{{direction:rtl;border-top:3px solid red}}"),
            None
        )
    );
}

#[test]
fn ruby_emphasis_combined_digits_tables_and_flex_boxes_match() {
    let body = "<p><ruby>漢字<rt>かんじ</rt></ruby>と<span class=\"e\">傍点</span>と\
        <span class=\"t\">12</span>月。</p><table><tr><td>表の一</td><td>表の二</td></tr></table>\
        <div class=\"f\"><div>箱の一</div><div>箱の二</div></div>";
    let common = ".e{text-emphasis:filled dot}.t{text-combine-upright:all}.f{display:flex}";
    let vertical = format!(
        "{VERTICAL_ROOT}{common}table{{height:100%}}td{{height:30%;border:1px solid black}}"
    );
    let horizontal = format!("{common}table{{width:100%}}td{{width:30%;border:1px solid black}}");
    let lay_body = |css: &str, mode| lay(book_with("ja", css, body), &[mode]).remove(0);
    assert_eq!(lay_body(&vertical, HORIZONTAL), lay_body(&horizontal, None));
    assert_eq!(lay_body(&horizontal, VERTICAL), lay_body(&vertical, None));
}

/// 利用者のスタイルシートの左右上下は画面の辺を指すので、本の指定と一緒には回さない。
#[test]
fn the_sides_of_the_user_stylesheet_are_the_sides_of_the_screen() {
    let first = |css: &str, user: &str, mode: Option<WritingMode>| {
        let mut engine = Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        engine.load_user_font_bytes(FONT).unwrap();
        let mut session = engine.session(book_with("ja", css, "<p>字</p>")).unwrap();
        let mut settings = LayoutSettings::default().with_user_css(user);
        settings.margin = Some(24.0);
        settings.writing_mode = mode;
        let pages = session.layout(&settings).unwrap().pages;
        pages[0]
            .items()
            .iter()
            .find_map(|item| match item {
                hayate_kumihan::display::DisplayItem::Glyph(g) => Some((g.cell().x, g.cell().y)),
                _ => None,
            })
            .unwrap()
    };
    let horizontal = "p { text-indent: 0 }".to_owned();
    let vertical = format!("{VERTICAL_ROOT}p {{ text-indent: 0 }}");
    // 横書きの本を縦書きで読むと上の余白は下へ、右の余白は左へ、縦書きの本を横書きで読むと
    // 上の余白は下へ、左の余白は右へ字を動かす。
    for important in ["", " !important"] {
        let base = first(&horizontal, "", VERTICAL);
        let user = format!("p {{ padding-top: 60px{important} }}");
        let top = first(&horizontal, &user, VERTICAL);
        assert!(
            top.1 > base.1 + 50.0 && (top.0 - base.0).abs() < 1.0,
            "{important}: {base:?} {top:?}"
        );
        let user = format!("p {{ padding-right: 60px{important} }}");
        let right = first(&horizontal, &user, VERTICAL);
        assert!(
            right.0 < base.0 - 50.0 && (right.1 - base.1).abs() < 1.0,
            "{important}: {base:?} {right:?}"
        );

        let base = first(&vertical, "", HORIZONTAL);
        let user = format!("p {{ padding-top: 60px{important} }}");
        let top = first(&vertical, &user, HORIZONTAL);
        assert!(
            top.1 > base.1 + 50.0 && (top.0 - base.0).abs() < 1.0,
            "{important}: {base:?} {top:?}"
        );
        let user = format!("p {{ padding-left: 60px{important} }}");
        let left = first(&vertical, &user, HORIZONTAL);
        assert!(
            left.0 > base.0 + 50.0 && (left.1 - base.1).abs() < 1.0,
            "{important}: {base:?} {left:?}"
        );
    }
    // 利用者の `writing-mode` は、本の指定の回し方を変えない。
    for (css, mode) in [
        (
            "p { text-indent: 0; padding-top: 60px }".to_owned(),
            VERTICAL,
        ),
        (
            format!("{VERTICAL_ROOT}p {{ text-indent: 0; padding-top: 60px }}"),
            HORIZONTAL,
        ),
    ] {
        let kept = first(&css, "", mode);
        for user in ["vertical-rl", "horizontal-tb"] {
            for important in ["", " !important"] {
                let user = format!("p {{ writing-mode: {user}{important} }}");
                assert_eq!(first(&css, &user, mode), kept, "{user}");
            }
        }
    }
}

/// 設定の向きで組んだページと帯の中身。
fn set_to(book: Book, mode: Option<WritingMode>, user: Option<&str>) -> (Vec<String>, Vec<String>) {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    engine.load_user_font_bytes(FONT).unwrap();
    let mut session = engine.session(book).unwrap();
    let mut settings = LayoutSettings::default();
    if let Some(user) = user {
        settings = settings.with_user_css(user);
    }
    settings.page_width = 500.0;
    settings.page_height = 600.0;
    settings.margin = Some(24.0);
    settings.font_size = 20.0;
    settings.writing_mode = mode;
    let read = |p: &hayate_kumihan::Page| format!("{:?} {:?}", p.writing_mode(), p.items());
    let pages = session.layout(&settings).unwrap().pages;
    let pages = pages.iter().map(read).collect();
    let strip = session
        .layout_chapter_scroll(0, &settings, ScrollMode::Flow)
        .unwrap();
    (pages, vec![read(&strip.page)])
}

#[test]
fn the_setting_wins_over_the_direction_written_on_the_root() {
    for (mode, other) in [(HORIZONTAL, "vertical-rl"), (VERTICAL, "horizontal-tb")] {
        for base in ["", "html{writing-mode:vertical-rl}"] {
            let want = set_to(book("ja", base), mode, None);
            // 本の向きは、本の CSS が縦書きを言うかで決まる。設定が本と同じ向きのときは、
            // 本の指定は設定の無いときのとおりに効く。
            let vertical = |css: &str| css.contains("vertical");
            for target in ["html", "body"] {
                for important in ["", "!important"] {
                    let rule = format!("{target}{{writing-mode:{other} {important}}}");
                    let css = format!("{base}{rule}");
                    let got = set_to(book("ja", &css), mode, None);
                    if vertical(&css) == (mode == VERTICAL) {
                        assert_eq!(got, set_to(book("ja", &css), None, None), "book {css}");
                    } else {
                        assert_eq!(got, want, "book {css}");
                    }
                    let got = set_to(book("ja", base), mode, Some(&rule));
                    assert_eq!(got, want, "user {rule} on {base:?}");
                }
            }
            for important in ["", "!important"] {
                let rule = format!("p{{writing-mode:{other} {important}}}");
                let got = set_to(book("ja", base), mode, Some(&rule));
                assert_eq!(got, want, "user {rule} on {base:?}");
            }
            let attribute = format!(" style=\"writing-mode:{other}\"");
            let styled = || book_with_body_attribute("ja", base, &attribute, BODY);
            let got = set_to(styled(), mode, None);
            if vertical(base) == (mode == VERTICAL) {
                assert_eq!(got, set_to(styled(), None, None), "{attribute} on {base:?}");
            } else {
                assert_eq!(got, want, "{attribute} on {base:?}");
            }
        }
    }
}

#[test]
fn a_horizontal_chapter_of_a_vertical_book_stays_horizontal_when_set_vertical() {
    let css = "html{writing-mode:vertical-rl}html.yoko,body.yoko{writing-mode:horizontal-tb}\
               .q{margin-left:40px;border-left:3px solid red}";
    let chapter = || book_with_body_attribute("ja", css, " class=\"yoko\"", BODY);
    assert_eq!(
        set_to(chapter(), VERTICAL, None),
        set_to(chapter(), None, None)
    );
}

#[test]
fn a_logical_side_of_the_user_stylesheet_follows_the_setting() {
    for (mode, other, side) in [
        (HORIZONTAL, "vertical-rl", "margin-top"),
        (VERTICAL, "horizontal-tb", "margin-right"),
    ] {
        for base in ["", "html{writing-mode:vertical-rl}"] {
            let physical = format!("p{{{side}:48px}}");
            let logical = format!("p{{writing-mode:{other} !important;margin-block-start:48px}}");
            let want = set_to(book("ja", base), mode, Some(&physical));
            let got = set_to(book("ja", base), mode, Some(&logical));
            assert_eq!(got, want, "{logical} on {base:?}");
        }
    }
}

/// 独立した行の式は、向きを回した本でも、はじめからその向きの本と同じページと帯になる。
#[test]
fn a_display_formula_turns_with_its_lines() {
    let body = "<p>前の段落です。</p>\
        <p><math display=\"block\" xmlns=\"http://www.w3.org/1998/Math/MathML\">\
        <mfrac><mn>123</mn><mn>45</mn></mfrac></math></p><p>後の段落です。</p>";
    for (mode, from, to) in [
        (HORIZONTAL, VERTICAL_ROOT, ""),
        (VERTICAL, "", VERTICAL_ROOT),
    ] {
        assert_eq!(
            set_to(book_with("ja", from, body), mode, None),
            set_to(book_with("ja", to, body), None, None),
            "{from:?}"
        );
    }
}

/// 論理の指定の余白・線・位置は、本の向きで組むときも、要素の向きの辺に入る。
#[test]
fn a_vertical_book_reads_logical_properties_in_its_own_direction() {
    for (logical, physical) in [
        (
            ".q{margin-block:30px 6px;margin-block-end:9px}",
            ".q{margin-right:30px;margin-left:9px}",
        ),
        (
            ".q{padding-inline:40px 8px}",
            ".q{padding-top:40px;padding-bottom:8px;padding-inline-start:40px}",
        ),
        (
            ".q{position:relative;inset-block-start:5px;inset-inline-start:7px}",
            ".q{position:relative;right:5px;top:7px}",
        ),
        (
            ".s{writing-mode:horizontal-tb}.q{border-block-start:3px solid red}",
            ".s{writing-mode:horizontal-tb}.q{border-right:3px solid red}",
        ),
    ] {
        let of = |css: &str| one(&format!("{VERTICAL_ROOT}{css}"), None);
        assert_eq!(of(logical), of(physical), "{logical}");
    }
}

/// 指定の無い縦書きの本で、論理の指定 `logical` が物理の指定 `physical` と同じになる。
fn assert_logical(logical: &str, physical: &str) {
    assert_eq!(
        one(&format!("{VERTICAL_ROOT}{logical}"), None),
        one(&format!("{VERTICAL_ROOT}{physical}"), None),
        "{logical}"
    );
}

#[test]
fn logical_line_longhands_corners_and_margins_name_physical_sides() {
    let cases = [
        (
            ".q{border:1px solid blue;border-block-start-width:5px;border-block-start-color:red}",
            ".q{border:1px solid blue;border-right-width:5px;border-right-color:red}",
        ),
        (
            ".q{border:1px solid blue;border-inline-width:5px;border-inline-style:dashed}",
            ".q{border:1px solid blue;border-top-width:5px;border-bottom-width:5px;\
             border-top-style:dashed;border-bottom-style:dashed}",
        ),
        (
            ".q{background-color:red;border-start-start-radius:9px;border-end-end-radius:5px}",
            ".q{background-color:red;border-top-right-radius:9px;border-bottom-left-radius:5px}",
        ),
        (
            ".q{border:1px solid red;margin-inline-end:80px}",
            ".q{border:1px solid red;margin-bottom:80px}",
        ),
        (
            ".q{border:1px solid red;margin-inline:2em 80px}",
            ".q{border:1px solid red;margin-inline-start:2em;margin-top:2em;margin-bottom:80px}",
        ),
    ];
    for (n, (logical, physical)) in cases.into_iter().enumerate() {
        assert_logical(logical, physical);
        // 線と角は、指定が効いていない組みどうしを比べていないことを確かめる。行の向きの余白は、
        // 物理の指定も組みに出ないことがある。
        if n < 3 {
            let base = physical.split(';').next().unwrap();
            assert_ne!(
                one(&format!("{VERTICAL_ROOT}{physical}"), None),
                one(&format!("{VERTICAL_ROOT}{base}}}"), None),
                "{physical}"
            );
        }
    }
}

#[test]
fn an_initial_writing_mode_reads_logical_sides_as_horizontal() {
    assert_logical(
        ".q{writing-mode:initial;border:1px solid red;margin-block-end:80px}",
        ".q{writing-mode:initial;border:1px solid red;margin-bottom:80px}",
    );
}

#[test]
fn a_later_padding_inline_replaces_the_indent() {
    assert_logical(
        ".q{padding-inline-start:3em}.q{padding-inline:0}",
        ".q{padding-inline:0}",
    );
}
