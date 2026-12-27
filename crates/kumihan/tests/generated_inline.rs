//! 行内の要素の `::before`・`::after`。生成した字は、本文に書いた字と同じ場所に組まれ、本文の
//! 字には数えない。
#![cfg(feature = "epub")]

use std::io::Write as _;

use hayate_kumihan::display::DisplayItem;
use hayate_kumihan::formats::Format;
use hayate_kumihan::{Book, Engine, LayoutSettings, OpenOptions, WritingMode};

const FONT: &[u8] = include_bytes!("fonts/HayateTestSerif.ttf");

fn book_with(language: &str, css: &str, body: &str) -> Book {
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
         <item id=\"c\" href=\"c.xhtml\" media-type=\"application/xhtml+xml\"/>\
         <item id=\"b\" href=\"bad.png\" media-type=\"image/png\"/></manifest>\
         <spine><itemref idref=\"c\"/></spine></package>"
    );
    let chapter = format!(
        "<?xml version=\"1.0\"?><html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>t</title>\
         <link rel=\"stylesheet\" href=\"s.css\"/></head><body>{body}</body></html>"
    );
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, body) in [
        ("mimetype", "application/epub+zip"),
        ("META-INF/container.xml", container),
        ("content.opf", opf.as_str()),
        ("s.css", css),
        ("c.xhtml", chapter.as_str()),
        ("bad.png", "not a picture"),
    ] {
        zip.start_file(name, options).unwrap();
        zip.write_all(body.as_bytes()).unwrap();
    }
    OpenOptions::default()
        .open_bytes(&zip.finish().unwrap().into_inner(), Format::Epub)
        .unwrap()
}

/// 描く字。
#[derive(Debug, Clone, PartialEq)]
struct Painted {
    c: char,
    x: f32,
    y: f32,
    size: f32,
    range: (usize, usize),
}

fn painted(css: &str, body: &str, mode: WritingMode) -> Vec<Painted> {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    engine.load_user_font_bytes(FONT).unwrap();
    let mut session = engine.session(book_with("en", css, body)).unwrap();
    let mut settings = LayoutSettings::default();
    settings.page_width = 500.0;
    settings.page_height = 600.0;
    settings.margin = Some(24.0);
    settings.font_size = 20.0;
    settings.writing_mode = Some(mode);
    let pages = session.layout(&settings).unwrap().pages;
    pages
        .iter()
        .flat_map(|p| p.items())
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) => Some(Painted {
                c: g.source_char(),
                x: g.cell().x,
                y: g.cell().y,
                size: g.font_size(),
                range: (g.text_range().start().get(), g.text_range().end().get()),
            }),
            _ => None,
        })
        .collect()
}

fn text(glyphs: &[Painted]) -> String {
    glyphs.iter().map(|g| g.c).filter(|c| *c != ' ').collect()
}

const BOTH: [WritingMode; 2] = [WritingMode::Horizontal, WritingMode::Vertical];

const NESTED: &str = "<p>ab<span class=\"x\">cd<em class=\"y\">ef</em>gh</span>ij</p>";
const NESTED_CSS: &str = "em{font-style:normal}.x::before{content:\"[\"}.x::after{content:\"]\"}\
    .y::before{content:\"(\"}.y::after{content:\")\"}";

#[test]
fn inline_generated_text_sits_where_written_text_would() {
    for mode in BOTH {
        let generated = painted(NESTED_CSS, NESTED, mode);
        assert_eq!(text(&generated), "ab[cd(ef)gh]ij");
        let written = painted(
            "em{font-style:normal}",
            "<p>ab[<span>cd(<em>ef</em>)gh</span>]ij</p>",
            mode,
        );
        let places = |g: &[Painted]| -> Vec<(char, f32, f32)> {
            g.iter().map(|g| (g.c, g.x, g.y)).collect()
        };
        assert_eq!(places(&generated), places(&written));
    }
}

#[test]
fn generated_text_takes_no_character_position() {
    for mode in BOTH {
        let plain = painted("em{font-style:normal}", NESTED, mode);
        let generated = painted(NESTED_CSS, NESTED, mode);
        let (added, kept): (Vec<_>, Vec<_>) = generated.iter().partition(|g| "[]()".contains(g.c));
        let ranges =
            |g: &mut dyn Iterator<Item = &Painted>| g.map(|g| (g.c, g.range)).collect::<Vec<_>>();
        assert_eq!(ranges(&mut kept.into_iter()), ranges(&mut plain.iter()));
        assert!(added.iter().all(|g| g.range.0 == g.range.1), "{added:?}");
    }
}

#[test]
fn an_element_without_text_still_has_generated_content() {
    let css = ".g::before{content:\"X\"}.h::after{content:attr(data-alt)}";
    let body = "<p>a<span class=\"g\"></span>b<span class=\"g\"/>c<span class=\"h\" \
        data-alt=\"Y\"> </span>d</p>";
    assert_eq!(text(&painted(css, body, WritingMode::Vertical)), "aXbXcYd");
}

#[test]
fn counters_and_attributes_count_inline_elements() {
    let css = "p{counter-reset:n}span{counter-increment:n}\
        span::before{content:counter(n) attr(title)}";
    let body = "<p><span title=\"x\">a</span><span title=\"y\">b</span></p>";
    assert_eq!(text(&painted(css, body, WritingMode::Horizontal)), "1xa2yb");
}

#[test]
fn a_hidden_element_has_no_generated_content() {
    let css = ".x{display:none}span::before{content:\"X\"}";
    let body = "<p>a<span class=\"x\">b</span>c<span class=\"x\"/>d</p>";
    assert_eq!(text(&painted(css, body, WritingMode::Horizontal)), "acd");
}

#[test]
fn a_cell_closes_its_generated_content_before_it_ends() {
    let css = "td::before{content:\"<\"}td::after{content:\">\"}";
    let body = "<table><tr><td>a</td><td>b</td></tr></table>";
    assert_eq!(text(&painted(css, body, WritingMode::Horizontal)), "<a><b>");
}

#[test]
fn a_pseudo_element_uses_its_own_size_around_ruby() {
    let css = "ruby::before{content:\"*\";font-size:10px}";
    let body = "<p>a<ruby>b<rt>c</rt></ruby>d</p>";
    let glyphs = painted(css, body, WritingMode::Horizontal);
    let star = glyphs.iter().find(|g| g.c == '*').unwrap();
    // CSS の 16px が本文の大きさ（20）になるので、10px は 12.5。
    assert_eq!(star.size, 12.5);
    let at = |c| glyphs.iter().position(|g| g.c == c).unwrap();
    assert!(at('a') < at('*') && at('*') < at('b'), "{}", text(&glyphs));
}

#[test]
fn an_image_in_generated_content_is_placed_in_the_line() {
    // 1×1 の PNG。
    let css =
        ".g::before{content:url(data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAf\
        FcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==}";
    let body = "<p>a<span class=\"g\"></span>b</p>";
    let glyphs = painted(css, body, WritingMode::Horizontal);
    assert_eq!(text(&glyphs), "ab");
    // 画像の分だけ後ろへ送る。
    let plain = painted("", body, WritingMode::Horizontal);
    assert!(glyphs[1].x > plain[1].x + 0.5, "{glyphs:?}");
}

/// 生成した字のある組みが、本文に書いた組みと同じ場所に字を置く。
fn assert_like_written(css: &str, generated: &str, written: &str) {
    for mode in BOTH {
        let places = |g: &[Painted]| -> Vec<(char, f32, f32)> {
            g.iter()
                .filter(|g| g.c != ' ')
                .map(|g| (g.c, g.x, g.y))
                .collect()
        };
        assert_eq!(
            places(&painted(css, generated, mode)),
            places(&painted("", written, mode)),
            "{generated}"
        );
    }
}

#[test]
fn spaces_around_generated_text_stay_as_around_written_text() {
    let css = ".r::before{content:\"1\"}.b::after{content:\"!\"}";
    for (generated, written) in [
        (
            "<p>a <span class=\"r\"></span> b</p>",
            "<p>a <span>1</span> b</p>",
        ),
        (
            "<p><span class=\"r\"></span> b</p>",
            "<p><span>1</span> b</p>",
        ),
        (
            "<p>x <span class=\"b\">y </span> z</p>",
            "<p>x <span>y !</span> z</p>",
        ),
    ] {
        assert_like_written(css, generated, written);
    }
    // 生成した字の末尾が空白なら、続く空白はまとまる。
    assert_like_written("p::before{content:\"1. \"}", "<p> a</p>", "<p>1. a</p>");
}

#[test]
fn an_element_wrapping_blocks_does_not_mark_the_text_after_it() {
    let css = ".x::before{content:\"[\"}.x::after{content:\"]\"}";
    let body = "<div><span class=\"x\"><p>a</p></span>b</div>";
    assert_eq!(text(&painted(css, body, WritingMode::Horizontal)), "ab");
}

#[test]
fn counters_reset_on_sibling_elements_do_not_nest() {
    let css = "span{counter-reset:n;counter-increment:n}span::before{content:counters(n,\".\")}";
    let body = "<p><span>a</span><span>b</span><span>c<span>d</span></span></p>";
    assert_eq!(
        text(&painted(css, body, WritingMode::Horizontal)),
        "1a1b1c1.1d"
    );
}

#[test]
fn open_quotes_go_deeper_as_they_nest() {
    let css = ".o{quotes:\"<\" \">\" \"{\" \"}\"}\
        .o::before{content:open-quote}.o::after{content:close-quote}";
    let body = "<p><span class=\"o\">a<span class=\"o\">b</span></span></p>";
    assert_eq!(text(&painted(css, body, WritingMode::Horizontal)), "<a{b}>");
}

#[test]
fn a_quotation_with_its_own_generated_quotes_has_no_default_ones() {
    let css = "q::before{content:\"(\"}q::after{content:\")\"}";
    let body = "<p>a<q>x</q>b</p>";
    assert_eq!(text(&painted(css, body, WritingMode::Vertical)), "a(x)b");
}

#[test]
fn generated_text_inside_a_split_note_goes_into_its_two_rows() {
    let css = ".x::before{content:\"[\"}.x::after{content:\"]\"}";
    let body = "<p>a<span class=\"warichu\">b<span class=\"x\">cd</span>e</span>f</p>";
    for mode in BOTH {
        let glyphs = painted(css, body, mode);
        assert_eq!(text(&glyphs), "ab[cd]ef", "{mode:?}");
        let note = |c| glyphs.iter().find(|g| g.c == c).unwrap().size;
        assert_eq!(note('['), note('c'), "{mode:?}");
        assert_eq!(note(']'), note('c'), "{mode:?}");
        assert_eq!(note('a'), note('f'), "{mode:?}");
    }
}

#[test]
fn a_link_stays_on_its_own_element() {
    let css = ".x::before{content:\"[\"}";
    let body = "<p><span class=\"x\"><a href=\"https://example.com/\">1</a></span></p>";
    let mut engine = Engine::builder().system_fonts(false).build();
    engine.load_user_font_bytes(FONT).unwrap();
    let mut session = engine.session(book_with("en", css, body)).unwrap();
    let pages = session.layout(&LayoutSettings::default()).unwrap().pages;
    let glyph_x = |c: char| {
        pages[0]
            .items()
            .iter()
            .find_map(|i| match i {
                DisplayItem::Glyph(g) if g.source_char() == c => Some(g.cell().x),
                _ => None,
            })
            .unwrap()
    };
    let links = pages[0].links();
    assert!(!links.is_empty());
    assert!(links.iter().all(|l| l.rect().x >= glyph_x('1') - 0.5));
}

#[test]
fn an_unreadable_generated_image_is_reported() {
    let css = "p::before{content:url(missing.png) / \"*\"}";
    let mut engine = Engine::builder().system_fonts(false).build();
    engine.load_user_font_bytes(FONT).unwrap();
    let mut session = engine.session(book_with("en", css, "<p>a</p>")).unwrap();
    let layout = session.layout(&LayoutSettings::default()).unwrap();
    assert!(
        layout
            .warnings
            .iter()
            .any(|w| w.kind == hayate_kumihan::LayoutWarningKind::ResourceFailed),
        "{:?}",
        layout.warnings
    );
}

#[test]
fn elements_in_a_ruby_base_and_reading_have_generated_content() {
    let css = ".k::before{content:\"x\"}.y::after{content:\"y\"}";
    for (generated, written) in [
        (
            "<p><ruby><span class=\"k\">b</span><rt>c</rt></ruby>d</p>",
            "<p><ruby><span>xb</span><rt>c</rt></ruby>d</p>",
        ),
        (
            "<p><ruby>b<rt><span class=\"y\">c</span></rt></ruby>d</p>",
            "<p><ruby>b<rt><span>cy</span></rt></ruby>d</p>",
        ),
    ] {
        assert_like_written(css, generated, written);
    }
}

#[test]
fn a_reading_has_its_own_generated_content_at_its_size() {
    let css = "rt::before{content:\"x\"}rp::before{content:\"z\"}";
    let body = "<p><ruby>b<rp>(</rp><rt>c</rt><rp>)</rp></ruby>d</p>";
    for mode in BOTH {
        let glyphs = painted(css, body, mode);
        let of = |c| glyphs.iter().find(|g| g.c == c);
        let x = of('x').expect("rt::before");
        assert_eq!(x.size, of('c').unwrap().size);
        assert!(of('z').is_none(), "{}", text(&glyphs));
    }
}

#[test]
fn generated_content_in_ruby_takes_no_character_position() {
    let css = ".k::before{content:\"x\"}";
    let body = "<p><ruby><span class=\"k\">b</span><rt><span class=\"k\">c</span></rt></ruby>d</p>";
    for mode in BOTH {
        let ranges = |css: &str| -> Vec<(char, (usize, usize))> {
            painted(css, body, mode)
                .iter()
                .filter(|g| g.c != 'x')
                .map(|g| (g.c, g.range))
                .collect()
        };
        assert_eq!(ranges(css), ranges(""));
    }
}

#[test]
fn a_generated_image_that_is_not_a_picture_is_reported_once() {
    // 本にその道の画像が無ければ、同じ名前の画像を使う。それも画像にできなければ 1 回知らせる。
    for url in ["bad.png", "other/bad.png", "data:image/png;base64,AAAA"] {
        let css = format!("p::before{{content:url(\"{url}\") / \"*\"}}");
        let mut engine = Engine::builder().system_fonts(false).build();
        engine.load_user_font_bytes(FONT).unwrap();
        let book = book_with("en", &css, "<p>a</p>");
        let mut session = engine.session(book).unwrap();
        let layout = session.layout(&LayoutSettings::default()).unwrap();
        let kinds: Vec<_> = layout.warnings.iter().map(|w| w.kind).collect();
        assert_eq!(
            kinds,
            [hayate_kumihan::LayoutWarningKind::ImageUnreadable],
            "{url}"
        );
    }
}

/// 生成した字も、隣の要素の約物と、本文に書いた約物と同じに詰める。
#[test]
fn generated_punctuation_is_set_like_written_punctuation_across_elements() {
    assert_like_written(
        ".g::before{content:\"（\"}",
        "<p>あ。<span class=\"g\">い</span>う</p>",
        "<p>あ。（いう</p>",
    );
    assert_like_written(
        ".h::after{content:\"）\"}",
        "<p><span class=\"h\">あ</span>。い</p>",
        "<p>あ）。い</p>",
    );
    assert_like_written(
        ".g::before{content:\"「\"}.g::after{content:\"」\"}",
        "<p>あ、<span class=\"g\">い</span><span class=\"g\">う</span>。</p>",
        "<p>あ、「い」「う」。</p>",
    );
}

#[test]
fn a_line_break_in_the_source_does_not_move_the_place_of_generated_content() {
    let css = "em::before{content:\"*\"}em{font-style:normal}";
    for body in [
        "<p>a\n<ruby>b\n<em>c</em><rt>x</rt></ruby>d</p>",
        "<p>a\n<em></em>\nb</p>",
    ] {
        let glyphs = painted(css, body, WritingMode::Horizontal);
        let at = |c| glyphs.iter().find(|g| g.c == c).unwrap().range;
        let after = if body.contains("ruby") { 'c' } else { 'b' };
        assert_eq!(at('*').0, at(after).0, "{body:?} {glyphs:?}");
        assert_eq!(at('*').0, at('*').1, "{body:?}");
    }
}

#[test]
fn superscript_and_subscript_move_sideways_in_a_vertical_column() {
    let css = ".s{vertical-align:super;font-size:.5em}.t{vertical-align:sub;font-size:.5em}\
        .p{font-size:.5em}";
    let body = "<p>a<span class=\"p\">p</span><span class=\"s\">s</span>\
        <span class=\"t\">t</span></p>";
    let glyphs = painted(css, body, WritingMode::Vertical);
    let x = |c| glyphs.iter().find(|g| g.c == c).unwrap().x;
    assert!(x('s') > x('p') && x('t') < x('p'), "{glyphs:?}");
}

#[test]
fn rotated_superscript_letters_move_sideways_too() {
    let css = ".s{vertical-align:super;font-size:.5em}.p{font-size:.5em}";
    let body = "<p>a<span class=\"p\">pq</span><span class=\"s\">st</span></p>";
    let glyphs = painted(css, body, WritingMode::Vertical);
    let x = |c| glyphs.iter().find(|g| g.c == c).unwrap().x;
    assert!(x('s') > x('p'), "{glyphs:?}");
}

#[test]
fn emphasis_marks_follow_a_raised_character_in_vertical_text() {
    let css = "p{text-emphasis:filled dot}.s{vertical-align:super}";
    let glyphs = painted(
        css,
        "<p>あ<span class=\"s\">い</span></p>",
        WritingMode::Vertical,
    );
    for c in ['あ', 'い'] {
        let base = glyphs.iter().find(|g| g.c == c).unwrap();
        // 圏点は、字の右の端から 2px。
        assert!(
            glyphs
                .iter()
                .any(|m| m.size < base.size && (m.x - (base.x + base.size + 2.0)).abs() < 0.1),
            "{c}: {glyphs:?}"
        );
    }
}

#[test]
fn a_line_beside_raised_combined_digits_moves_with_them() {
    let beside = |shift: &str| {
        let css = format!(
            ".s{{text-combine-upright:all;text-decoration:underline;vertical-align:{shift}}}"
        );
        let mut engine = Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        engine.load_user_font_bytes(FONT).unwrap();
        let body = "<p>あ<span class=\"s\">12</span></p>";
        let mut session = engine.session(book_with("en", &css, body)).unwrap();
        let mut settings = LayoutSettings::default();
        settings.writing_mode = Some(WritingMode::Vertical);
        let pages = session.layout(&settings).unwrap().pages;
        let items = pages[0].items();
        let line = items
            .iter()
            .find_map(|i| match i {
                DisplayItem::Rect(r) => Some(r.rect().x),
                _ => None,
            })
            .unwrap();
        let digit = items
            .iter()
            .find_map(|i| match i {
                DisplayItem::Glyph(g) if g.source_char() == '1' => Some(g.cell().x),
                _ => None,
            })
            .unwrap();
        line - digit
    };
    assert!((beside("super") - beside("baseline")).abs() < 0.1);
}

#[test]
fn a_ruby_reading_does_not_hang_over_a_raised_character() {
    let css = ".s{vertical-align:super}";
    let body = "<p><ruby>漢<rt>ああああ</rt></ruby><span class=\"s\">の</span></p>";
    for mode in [WritingMode::Horizontal, WritingMode::Vertical] {
        let glyphs = painted(css, body, mode);
        let next = glyphs.iter().find(|g| g.c == 'の').unwrap();
        let along = |g: &Painted| match mode {
            WritingMode::Vertical => g.y,
            _ => g.x,
        };
        for reading in glyphs.iter().filter(|g| g.c == 'あ') {
            assert!(
                along(reading) + reading.size <= along(next) + 0.1,
                "{mode:?}: {glyphs:?}"
            );
        }
    }
}

#[test]
fn a_ruby_without_a_reading_keeps_the_styles_of_its_elements() {
    let css = ".x{font-size:200%}.x::before{content:\"[\"}.e::before{content:\"*\"}";
    let body = "<p>あ<ruby><span class=\"e\"></span><span class=\"x\">漢</span>字</ruby></p>";
    let glyphs = painted(css, body, WritingMode::Horizontal);
    let text: String = glyphs.iter().map(|g| g.c).collect();
    assert_eq!(text, "あ*[漢字", "{glyphs:?}");
    let size = |c: char| glyphs.iter().find(|g| g.c == c).unwrap().size;
    assert_eq!(size('漢'), size('あ') * 2.0);
    assert_eq!(size('字'), size('あ'));
}

#[test]
fn the_text_before_a_nested_ruby_keeps_the_styles_of_its_elements() {
    let css = ".x{font-size:200%}.x::before{content:\"[\"}";
    let body = "<p>あ<ruby><span class=\"x\">前</span><ruby>漢<rt>かん</rt></ruby></ruby></p>";
    let glyphs = painted(css, body, WritingMode::Horizontal);
    let size = |c: char| glyphs.iter().find(|g| g.c == c).unwrap().size;
    assert_eq!(size('前'), size('あ') * 2.0, "{glyphs:?}");
    assert!(glyphs.iter().any(|g| g.c == '['), "{glyphs:?}");
}
