//! 右から左の合成の本（`rtl_books/`）の、行ごとの字の並びを確かめる。
//!
//! 期待値は UAX #9 と CSS の決まりどおりの正しい並びで書く。右から左の字は置き換えた字で書く
//! （[`rtl_lines::shown`]）。括弧は鏡の字形で描いても、期待値には本文の字をそのまま書くので、
//! 右から左の「(abc)」は「)abc(」になる。
//!
//! 今の組版が正しくない所には、今の値を [`Order::now`] か `KNOWN_*` に残す。
//! その印がある間は「今はこう違う」ことを確かめるので、直しが入ると印のある検査が落ちる。
//! すべて直ったら印を消す（正しい期待値はもう書いてある）。一部だけ直ったら、印の値を今の値に書き直す。
#![cfg(feature = "epub")]

mod rtl_books;
mod rtl_lines;

use hayate_kumihan::display::{GlyphOrientation, GlyphRole};
use hayate_kumihan::{
    formats::Format, DisplayItem, Engine, GlyphPlacement, LayoutSettings, Page, WritingMode,
};
use rtl_lines::Line;
use std::fmt::Write as _;
use std::sync::OnceLock;
use unicode_bidi::{BidiInfo, Level};

/// 段落がほとんど折り返さない幅。行が段落と同じになり、期待値が幅に左右されない。
const WIDE: f32 = 6000.0;
/// 段落が何行にも分かれる幅。
const NARROW: [f32; 2] = [360.0, 180.0];

struct Laid {
    chars: Vec<char>,
    pages: Vec<Page>,
}

impl Laid {
    fn lines(&self) -> Vec<Line> {
        self.pages
            .iter()
            .flat_map(|page| rtl_lines::lines(page, &self.chars))
            .collect()
    }

    fn glyphs(&self) -> impl Iterator<Item = &GlyphPlacement> {
        self.pages.iter().flat_map(|page| {
            page.items().iter().filter_map(|item| match item {
                DisplayItem::Glyph(g) => Some(g),
                _ => None,
            })
        })
    }
}

/// 合成の本の一覧。作るのに字体の圧縮があるので、1 度だけ作る。
fn books() -> &'static [rtl_books::RtlBook] {
    static BOOKS: OnceLock<Vec<rtl_books::RtlBook>> = OnceLock::new();
    BOOKS.get_or_init(rtl_books::books)
}

/// `writing_mode` が `None` なら本の指定に従う。
fn lay(name: &str, width: f32, writing_mode: Option<WritingMode>) -> Laid {
    let rtl = books()
        .iter()
        .find(|b| b.name == name)
        .unwrap_or_else(|| panic!("no book {name}"));
    let mut settings = LayoutSettings::default();
    settings.page_width = width;
    settings.page_height = 4000.0;
    settings.margin = 24.0;
    settings.font_size = 20.0;
    settings.writing_mode = writing_mode;
    let engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let book = hayate_kumihan::OpenOptions::default()
        .open_bytes(&rtl.epub, Format::Epub)
        .unwrap_or_else(|e| panic!("{name}: open: {e}"));
    let chars = rtl_lines::chapter_chars(&book);
    let laid = engine
        .session(book)
        .and_then(|mut session| session.layout(&settings))
        .unwrap_or_else(|e| panic!("{name}: layout at {width}: {e}"));
    Laid {
        chars,
        pages: laid.pages,
    }
}

fn mode(name: &str) -> Option<WritingMode> {
    Some(if name.contains("vertical") {
        WritingMode::Vertical
    } else {
        WritingMode::Horizontal
    })
}

/// 広い幅で組んだときの、行ごとの目に見える順。
struct Order {
    book: &'static str,
    /// 正しい並び。
    right: &'static [&'static str],
    /// 今の並びが違うときの、今の値。直ったら消す。
    now: Option<&'static [&'static str]>,
    /// 今の値が正しくなるのに要る対応。`now` が無ければ空。
    waits_for: &'static str,
}

/// 行の中の字を UAX #9 の順に並べ直す対応。
const REORDER: &str = "行ごとの並べ直し";
/// `unicode-bidi` と `bdo`・`bdi` の対応。
const EMBEDDING: &str = "unicode-bidi と bdo";
const TABLES: &str = "箇条書きと表";

const ORDERS: &[Order] = &[
    Order {
        book: "rtl-arabic",
        right: &["њљжщљжз жзнсњ", ".иљхкњљж іґснљж зүкск сжзкожљ иүзсщљжз исүхѕ иљњм џрџ", ".зкјљж знү ћњ ұљщ њжљуљжґ ‚нжзхљж үі иажсѕљж ћњ љњмв аүф жљ", ".˺љж˻щ ˺к˿ґ˻х˽з ˼џ˻в˻с˻ѕ ˾˻њ˼л ˻у˿с˾˻пљж ˼з˽љж˾˻чљж ˻з˻к˻ј", ".④⑤⑥ зжкјљж сщуґ １２３ кжніхљж ппщґ ０１２３４５６７８９ ікжџљж њѕс", ".иљхк‗‗‗‗њґ ипґпњњ іґснґ љүґч зжк‗‗‗‗ј"],
        now: Some(&["њснзж зжљщжљњ", "џрџ мњљи ѕхүси зжљщсзүи љжокзжс кскүз жљнсґі жљњкхљи.", "љж фүа вмњљ њћ жљѕсжаи іү жљхзжн‚ ґжљуљжњ щљұ њћ үнз жљјкз.", "˻ј˻к˻з жљ˾˻чж˽љ˼з жљ˾˻п˿с˻у ˼л˾˻њ ˻ѕ˻с˻в˼џ ˽з˻х˿ґ˺к ˻щж˺љ.", "сѕњ жљџжкі ９８７６５４３２１０ ґщпп жљхінжк ３２１ ґущс жљјкжз ⑥⑤④.", "ј‗‗‗‗кжз чґүљ ґнсґі њњпґпи ґњ‗‗‗‗кхљи."]),
        waits_for: REORDER,
    },
    Order {
        book: "rtl-hebrew",
        right: &["ξνζτ ξζνϛ", ".ϝζκϝζαε ϙδσ ϝωκδβν ϝκϙβτβ ϙψω ιφϛο ζεη", ".ϝζκϙφσζ ξκϙφσ εβϙε εβζ ,ενζδγ ϙκτ ακε ξκνϛζϙκ", ".ϙ₆φ₅ₒσ₇ₒβ ξ₈ν₉ζτ ξ₉ζν₈ₗϛ", ".δνκ δνζρ ϙδαβ β″κ λκϙαϝβ ;ξκντ ενμα ενζδγ εφϙκ′γ"],
        now: Some(&["ϛνζξ τζνξ", "ηεζ οϛφι ωψϙ βτβϙκϝ νβδκωϝ σδϙ εαζϝκζϝ.", "κϙζϛνκξ εκα τκϙ γδζνε, ζβε εϙβε σφϙκξ ζσφϙκζϝ.", "₈ₗϛν₉ζξ τ₉ζ₈νξ ₇ₒβ₅ₒσ₆φϙ.", "γ′κϙφε γδζνε αμνε τνκξ; βϝαϙκλ κ″β βαδϙ ρζνδ κνδ."]),
        waits_for: REORDER,
    },
    Order {
        book: "rtl-mixed",
        right: &[".ξνζμν ξζνϛ :љґѕү иүжџћљж үіґ ‚изкјњљж үі ϛδθ ϙφσ :ћжґћщљж", ".ιφϛοε υζσζ пүпм зжкј εκϙθαζ ϝκϙβτβ ϝϙϝζμε", "ξζνϛ жзнсњ ξζνϛ жзнсњ ξζνϛ жзнсњ", "жзнсњ ξζνϛ жзнсњ ξζνϛ"],
        now: Some(&["жљщћґжћ: σφϙ θδϛ іү жљњјкзи‚ ґіү жљћџжүи үѕґљ: ϛνζξ νμζνξ.", "εμζϝϙϝ βτβϙκϝ ζαθϙκε јкжз мпүп ζσζυ εοϛφι.", "њснзж ϛνζξ њснзж ϛνζξ њснзж ϛνζξ", "ϛνζξ њснзж ϛνζξ њснзж"]),
        waits_for: REORDER,
    },
    Order {
        book: "rtl-numbers-latin",
        right: &[".14:45 δτ 12:30‐ο δβτ GPS ϙκϛμοεζ ,ξκνωϛ 3.14 εκε ϙκθοε 2024 ϝρϛβ", ".ксџш GPS ґ HTML ињљјґ жсжљґп 3.14 сщуљж ћжј 2024 њжщ үі", "The word ξζνϛ means peace, and жзнсњ means hello (2024).", "A1B2 abc.def 100,000 $10.50 7+ 5%-"],
        now: Some(&["βϛρϝ 4202 εοθκϙ εκε 41.3 ϛωνκξ, ζεομϛκϙ SPG τβδ ο‐03:21 τδ 54:41.", "іү щжњ 4202 јжћ жљущс 41.3 пґљжсж ґјљњи LMTH ґ SPG шџск.", "The word ϛνζξ means peace, and њснзж means hello (2024).", "-5% +7 $10.50 100,000 A1B2 abc.def"]),
        waits_for: REORDER,
    },
    Order {
        book: "rtl-brackets",
        right: &[")ξζνϛ( βζϛζ )}βζι{ ]ξνζτ[ ξζνϛ(", ")зжкј(ґ )]њґүљж[ }њљжщљжз{ жзнсњ(", ".'ξνζτ'‐ζ \"ξζνϛ\" ,ξνζτ )world( ξζνϛ", "(left (ξζνϛ) right) [[жзнсњ]]", "(ϙγζσ) [λζφε] )))ωζοτ((( >γϝ<", "(a) [a] {a} <a>", "{a} (a) [a]"],
        now: Some(&["(ϛνζξ [τζνξ] {ιζβ}) ζϛζβ (ϛνζξ)", "(њснзж {зжљщжљњ} [жљүґњ]) ґ(јкжз)", "ϛνζξ (dlrow) τζνξ, \"ϛνζξ\" ζ‐'τζνξ'.", "(left (ϛνζξ) right) [[њснзж]]", "<ϝγ> (((τοζω))) ]εφζλ[ )σζγϙ(", "(a) [a] {a} <a>", "{a} (a) [a]"]),
        waits_for: REORDER,
    },
    Order {
        book: "rtl-nested",
        right: &[".υζσ English ϝκοκρφ ϝκϙβτ more ϝκϙβτ", "жзнсњ and ξζνϛ in a left-to-right paragraph.", ".λζφε 321 CBA ,νκγϙμ αβγδ", "fed 321 CBA", "υζσ abc ξνζτ ξζνϛ", "αβγ CBA 123 ξνζτ abc ξζνϛ"],
        now: Some(&["τβϙκϝ English τβϙκϝ φρκοκϝ more σζυ.", "њснзж and ϛνζξ in a left-to-right paragraph.", "αβγδ μϙγκν, ABC 123 εφζλ.", "ABC 123 def", "ϛνζξ abc τζνξ σζυ", "ϛνζξ cba τζνξ 321 ABC γβα"]),
        waits_for: EMBEDDING,
    },
    Order {
        book: "rtl-marks",
        right: &["ξ₈ν₉ζτ ξ₉ζν₈ₗϛ", "њљжщљжз ж˸з˻н˿с˻њ"],
        now: Some(&["₈ₗϛν₉ζξ τ₉ζ₈νξ", "˻њ˿с˻н˸зж зжљщжљњ"]),
        waits_for: REORDER,
    },
    Order {
        book: "rtl-hyphenated",
        right: &["3D‐ζ HTML-ν ξγζ GPS-ε 2024-β"],
        now: Some(&["β-4202 ε-SPG ζγξ ν-LMTH ζ‐D3"]),
        waits_for: REORDER,
    },
    Order {
        book: "rtl-ruby",
        right: &["υζσ ξνζτζ ξζνϛ"],
        now: Some(&["ϛνζξ ζτζνξ σζυ"]),
        waits_for: REORDER,
    },
    Order {
        book: "rtl-inline",
        right: &["υζσ 12 κϙθα ▣ κρφν"],
        now: Some(&["νφρκ ▣ αθϙκ 12 σζυ"]),
        waits_for: REORDER,
    },
    Order {
        book: "rtl-latin-dir",
        right: &[".Hello, world"],
        now: Some(&["Hello, world."]),
        waits_for: "段落の向き",
    },
    // `dir` が無くても、ヘブライ語の本の段落は右から左にする、という既定を前提にした期待値。
    // CSS の決まりだけなら左から右の段落になる。
    Order {
        book: "rtl-no-dir",
        right: &[".123 )abc( ξνζτ ,ξζνϛ"],
        now: Some(&["ϛνζξ, τζνξ (cba) 321."]),
        waits_for: "向きを書いていない本の既定",
    },
    Order {
        book: "rtl-list",
        right: &["δθα・", "ξκκϝϛ・", "ϛζνϛ.1", "τβϙα.2"],
        now: Some(&["・αθδ", "・ϛϝκκξ", "1.ϛνζϛ", "2.αϙβτ"]),
        waits_for: TABLES,
    },
    Order {
        book: "rtl-table",
        right: &["ξκκϝϛ|δθα", "abc|123"],
        now: Some(&["αθδ|ϛϝκκξ", "123|abc"]),
        waits_for: TABLES,
    },
    Order {
        book: "rtl-breaks",
        right: &["abc ξζνϛ", "def ,", "123 γβα", "456 ζεδ", "abc ξζνϛ", ", def", "abc ξζνϛ", "def ,", "abc ξνζτ ξζνϛ", "υζσ def δζτ", "ξζνϛ cba", "ξνζτ def", "abc ξζνϛ.", ".abc ξζνϛ"],
        now: Some(&["ϛνζξ cba", ", def", "αβγ 321", "δεζ 654", "ϛνζξ fed ,\u{2028}cba", "ϛνζξ fed ,\u{2029}cba", "ϛνζξ abc ξνζτ", "def δζτ σζυ", "ξζνϛ cba", "def ξνζτ", "abc ξζνϛ.", "ϛνζξ cba."]),
        waits_for: "強制の改行",
    },
    Order {
        book: "rtl-nested-wrap",
        right: &["παμ ιφϛοε υζσ a long English phrase with ϝκϙβτ inside it that goes on for several more words here εθκϝφ", "υζσ αβγδε ζηθικ μνορσ τφψωϙ ϛϝαβγ δεζηθ ικμνο ρστφψ γβα"],
        now: Some(&["φϝκθε a long English phrase with ϝκϙβτ inside it that goes on for several more words here σζυ εοϛφι μαπ", "αβγ αβγδε ζηθικ μνορσ τφψωϙ ϛϝαβγ δεζηθ ικμνο ρστφψ σζυ"]),
        waits_for: EMBEDDING,
    },
    Order {
        book: "rtl-align",
        right: &[".ϙψ δζοτβ ϝζϙζϛ εομν νψφϝϝ εϙζϛεϛ κδμ βϝμρϛ ϝκϙβτβ λζϙα ιφϛο ζεη .ϙψ δζοτβ ϝζϙζϛ εομν νψφϝϝ εϙζϛεϛ κδμ βϝμρϛ ϝκϙβτβ λζϙα ιφϛο ζεη .ϙψ δζοτβ ϝζϙζϛ εομν νψφϝϝ εϙζϛεϛ κδμ βϝμρϛ ϝκϙβτβ λζϙα ιφϛο ζεη", ".ϙψ δζοτβ ϝζϙζϛ εομν νψφϝϝ εϙζϛεϛ κδμ βϝμρϛ ϝκϙβτβ λζϙα ιφϛο ζεη .ϙψ δζοτβ ϝζϙζϛ εομν νψφϝϝ εϙζϛεϛ κδμ βϝμρϛ ϝκϙβτβ λζϙα ιφϛο ζεη .ϙψ δζοτβ ϝζϙζϛ εομν νψφϝϝ εϙζϛεϛ κδμ βϝμρϛ ϝκϙβτβ λζϙα ιφϛο ζεη", "ξζνϛ"],
        now: Some(&["ηεζ οϛφι αϙζλ βτβϙκϝ ϛρμϝβ μδκ ϛεϛζϙε ϝϝφψν νμοε ϛζϙζϝ βτοζδ ψϙ. ηεζ οϛφι αϙζλ βτβϙκϝ ϛρμϝβ μδκ ϛεϛζϙε ϝϝφψν νμοε ϛζϙζϝ βτοζδ ψϙ. ηεζ οϛφι αϙζλ βτβϙκϝ ϛρμϝβ μδκ ϛεϛζϙε ϝϝφψν νμοε ϛζϙζϝ βτοζδ ψϙ.", "ηεζ οϛφι αϙζλ βτβϙκϝ ϛρμϝβ μδκ ϛεϛζϙε ϝϝφψν νμοε ϛζϙζϝ βτοζδ ψϙ. ηεζ οϛφι αϙζλ βτβϙκϝ ϛρμϝβ μδκ ϛεϛζϙε ϝϝφψν νμοε ϛζϙζϝ βτοζδ ψϙ. ηεζ οϛφι αϙζλ βτβϙκϝ ϛρμϝβ μδκ ϛεϛζϙε ϝϝφψν νμοε ϛζϙζϝ βτοζδ ψϙ.", "ϛνζξ"]),
        waits_for: REORDER,
    },
    Order {
        book: "rtl-progression-ar",
        right: &["њљжщљжз жзнсњ"],
        now: Some(&["њснзж зжљщжљњ"]),
        waits_for: REORDER,
    },
    Order {
        book: "rtl-in-vertical-japanese",
        right: &["縦書きの本文の中に、右から左へ書く語が入る。例えば「ξζνϛ」はヘブライ語、「жзнсњ」はアラビア語である。", "数字の2024や、英語のwordsも、同じ行に入る。ϝκϙβτβϙψωιφϛοζεηが続く。", "ξζνϛ12日"],
        now: Some(&["縦書きの本文の中に、右から左へ書く語が入る。例えば「ϛνζξ」はヘブライ語、「њснзж」はアラビア語である。", "数字の2024や、英語のwordsも、同じ行に入る。ηεζοϛφιωψϙβτβϙκϝが続く。", "ϛνζξ12日"]),
        waits_for: "縦書きの中の語",
    },
    Order {
        book: "rtl-progression-ja",
        right: &["右から左にめくる日本語の本。"],
        now: None,
        waits_for: "",
    },
    Order {
        book: "rtl-progression-no-language",
        right: &["右から左にめくる本。"],
        now: None,
        waits_for: "",
    },
];

/// ルビの読みの並び（`rtl-ruby`。左の語の読みから順）。
const RUBY_RIGHT: &str = "ξνζτpeace";
/// 今の値。直ったら消す。
const RUBY_NOW: Option<&str> = Some("peaceτζνξ");

#[test]
fn every_line_shows_its_characters_in_the_expected_order() {
    let mut wrong = Vec::new();
    for order in ORDERS {
        let name = order.book;
        let got: Vec<String> = lay(name, WIDE, mode(name))
            .lines()
            .into_iter()
            .map(|l| l.visual)
            .collect();
        let want = order.now.unwrap_or(order.right);
        if got != want {
            wrong.push(format!(
                "{name} ({}):\n  got  {got:?}\n  want {want:?}",
                order.waits_for
            ));
        }
        assert_eq!(order.now.is_none(), order.waits_for.is_empty(), "{name}");
        assert_ne!(
            order.now,
            Some(order.right),
            "{name}: the mark is not needed"
        );
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn ruby_readings_follow_their_base_words() {
    let lines = lay("rtl-ruby", WIDE, mode("rtl-ruby")).lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].ruby, RUBY_NOW.unwrap_or(RUBY_RIGHT));
    assert_ne!(RUBY_NOW, Some(RUBY_RIGHT));
}

/// 本文の順が行の順にならない本と幅と、その行の数。`br` などの強制の改行と行ごとの並べ直しが直ったら消す。
const KNOWN_LOGICAL: &[(&str, f32, usize)] = &[
    ("rtl-arabic", 180.0, 1),
    ("rtl-nested", 180.0, 1),
    ("rtl-breaks", 180.0, 3),
    ("rtl-nested-wrap", 180.0, 1),
];

/// 行の字は、上の行から順に読むと本文の順になる。
#[test]
fn lines_cover_the_chapter_text_in_order() {
    let without_space = |s: &str| -> String { s.split_whitespace().collect() };
    let mut found = Vec::new();
    for book in books() {
        for width in [WIDE, NARROW[0], NARROW[1]] {
            // 表は欄ごとに折り返すので、行の順が本文の順にならない。
            if book.name == "rtl-table" && width != WIDE {
                continue;
            }
            let laid = lay(book.name, width, mode(book.name));
            let lines = laid.lines();
            let mut end = 0;
            let mut back = 0;
            for line in &lines {
                if line.range.0 < end {
                    back += 1;
                }
                end = end.max(line.range.1);
            }
            if back > 0 {
                println!(
                    "{} at {width}: {:?}",
                    book.name,
                    lines
                        .iter()
                        .map(|l| (l.range, &l.visual))
                        .collect::<Vec<_>>()
                );
                found.push((book.name, width, back));
            } else {
                let got: String = lines.into_iter().map(|l| l.logical).collect();
                let want = rtl_lines::shown(&laid.chars.iter().collect::<String>());
                assert_eq!(
                    without_space(&got),
                    without_space(&want),
                    "{} at {width}",
                    book.name
                );
            }
        }
    }
    assert_eq!(found, KNOWN_LOGICAL);
}

/// 本の段落の向きと、並べ直しに使う字。`l`・`r` は左から右・右から左、`a` は最初の強い字で決める。
enum Paragraphs {
    /// 本文の段落（改行で区切る）の字をそのまま使う。1 字が 1 段落の向き。
    Lines(&'static str),
    /// CSS と `dir` が開く向きの制御文字を足した字を、bidi の段落ごとに書く。
    Each(&'static [(char, &'static str)]),
}

use Paragraphs::{Each, Lines};

const DIRECTIONS: &[(&str, Paragraphs)] = &[
    ("rtl-arabic", Lines("rrrrrr")),
    ("rtl-hebrew", Lines("rrrrr")),
    ("rtl-mixed", Lines("rraa")),
    ("rtl-numbers-latin", Lines("rrlr")),
    ("rtl-brackets", Lines("rrrlrll")),
    ("rtl-wrap", Lines("rrr")),
    ("rtl-marks", Lines("rr")),
    ("rtl-hyphenated", Lines("r")),
    ("rtl-latin-dir", Lines("r")),
    ("rtl-no-dir", Lines("r")),
    ("rtl-align", Lines("rrr")),
    (
        "rtl-nested",
        Each(&[
            ('r', "עברית \u{2066}English \u{2067}עברית פנימית\u{2069} more\u{2069} סוף."),
            ('l', "\u{2068}مرحبا\u{2069} and \u{2068}שלום\u{2069} in a left-to-right paragraph."),
            ('r', "\u{2066}\u{202D}אבגד\u{202C}\u{2069} כרגיל, \u{2067}\u{202E}ABC 123\u{202C}\u{2069} הפוך."),
            ('r', "\u{202E}ABC 123 def\u{202C}"),
            ('r', "שלום \u{202A}abc \u{2067}עולם\u{2069}\u{202C} סוף"),
            ('r', "\u{202B}שלום abc\u{202C} \u{2067}עולם 123\u{2069} \u{202E}ABC\u{202C} \u{202D}אבג\u{202C}"),
        ]),
    ),
    (
        "rtl-nested-wrap",
        Each(&[
            ('r', "פתיחה \u{2066}a long English phrase with עברית inside it that goes on for several more words here\u{2069} סוף המשפט כאן"),
            ('r', "אבג \u{2066}\u{202D}אבגדה וזחטי כלמנס עפצקר שתאבג דהוזח טיכלמ נסעפצ\u{202C}\u{2069} סוף"),
        ]),
    ),
    (
        "rtl-breaks",
        Each(&[
            ('r', "שלום abc"),
            ('r', ", def"),
            ('r', "אבג 123"),
            ('r', "דהו 456"),
            ('r', "שלום abc\u{2028}, def"),
            ('r', "שלום abc\u{2029}"),
            ('r', ", def"),
            ('r', "שלום \u{2066}abc עולם\u{2069}"),
            ('r', "\u{2066}def עוד\u{2069} סוף"),
            ('r', "\u{202E}abc שלום"),
            ('r', "def עולם"),
            ('a', "abc שלום."),
            ('a', "שלום abc."),
        ]),
    ),
];

/// bidi の段落 1 つ。
struct Paragraph {
    dir: char,
    /// 並べ直しに使う字（向きの制御文字を含む）。
    text: Vec<char>,
    /// この段落の本文の字が始まる位置。
    start: usize,
    /// 本文の字（`start` から順）が `text` の何番目か。
    at: Vec<usize>,
}

fn paragraphs(chars: &[char], spec: &Paragraphs) -> Vec<Paragraph> {
    match spec {
        Lines(dirs) => {
            let mut start = 0;
            let parts: Vec<&[char]> = chars.split(|&c| c == '\n').collect();
            assert_eq!(parts.len(), dirs.chars().count(), "{chars:?}");
            parts
                .into_iter()
                .zip(dirs.chars())
                .map(|(text, dir)| {
                    let paragraph = Paragraph {
                        dir,
                        text: text.to_vec(),
                        start,
                        at: (0..text.len()).collect(),
                    };
                    start += text.len() + 1;
                    paragraph
                })
                .collect()
        }
        Each(list) => {
            let mut next = 0;
            let out: Vec<Paragraph> = list
                .iter()
                .map(|&(dir, text)| {
                    while chars.get(next) == Some(&'\n') {
                        next += 1;
                    }
                    let start = next;
                    let mut at = Vec::new();
                    for (i, c) in text.chars().enumerate() {
                        if chars.get(next) == Some(&c) {
                            at.push(i);
                            next += 1;
                        } else {
                            assert!(
                                matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'),
                                "{c:?} of {text:?} is not in the chapter"
                            );
                        }
                    }
                    Paragraph {
                        dir,
                        text: text.chars().collect(),
                        start,
                        at,
                    }
                })
                .collect();
            assert!(chars[next..].iter().all(|&c| c == '\n'), "{chars:?}");
            out
        }
    }
}

/// `text[start..end]`（段落の中の 1 行）を、段落の段で目に見える順に並べた字。
fn reordered(text: &[char], dir: char, start: usize, end: usize) -> String {
    let joined: String = text.iter().collect();
    let base = match dir {
        'l' => Some(Level::ltr()),
        'r' => Some(Level::rtl()),
        _ => None,
    };
    let info = BidiInfo::new(&joined, base);
    let byte = |i: usize| text[..i].iter().map(|c| c.len_utf8()).sum::<usize>();
    let para = &info.paragraphs[0];
    let levels = info.reordered_levels_per_char(para, byte(start)..byte(end));
    let order = BidiInfo::reorder_visual(&levels[start..end]);
    let line: String = order.iter().map(|&i| text[start + i]).collect();
    rtl_lines::shown(line.trim())
}

/// [`ORDERS`] の正しい並びは、段落を U+2028 で行に分けて並べ直した結果と同じになる。
#[test]
fn expected_orders_follow_the_paragraph_directions() {
    for (name, spec) in DIRECTIONS {
        let Some(order) = ORDERS.iter().find(|o| o.book == *name) else {
            continue;
        };
        let laid = lay(name, WIDE, mode(name));
        let mut want = Vec::new();
        for p in paragraphs(&laid.chars, spec) {
            let mut start = 0;
            for line in p.text.split(|&c| c == '\u{2028}') {
                want.push(reordered(&p.text, p.dir, start, start + line.len()));
                start += line.len() + 1;
            }
        }
        assert_eq!(order.right, want, "{name}");
    }
}

/// 折り返した行の並びが今は違う本と幅と、その行の数。行ごとの並べ直しが直ったら消す。
const KNOWN_REORDER: &[(&str, f32, usize)] = &[
    ("rtl-arabic", 360.0, 16),
    ("rtl-arabic", 180.0, 34),
    ("rtl-hebrew", 360.0, 9),
    ("rtl-hebrew", 180.0, 16),
    ("rtl-mixed", 360.0, 8),
    ("rtl-mixed", 180.0, 17),
    ("rtl-numbers-latin", 360.0, 9),
    ("rtl-numbers-latin", 180.0, 16),
    ("rtl-brackets", 360.0, 7),
    ("rtl-brackets", 180.0, 14),
    ("rtl-wrap", 360.0, 85),
    ("rtl-wrap", 180.0, 202),
    ("rtl-marks", 360.0, 2),
    ("rtl-marks", 180.0, 4),
    ("rtl-hyphenated", 360.0, 1),
    ("rtl-hyphenated", 180.0, 3),
    ("rtl-latin-dir", 360.0, 1),
    ("rtl-latin-dir", 180.0, 1),
    ("rtl-no-dir", 360.0, 1),
    ("rtl-no-dir", 180.0, 2),
    ("rtl-align", 360.0, 15),
    ("rtl-align", 180.0, 32),
    ("rtl-nested", 360.0, 8),
    ("rtl-nested", 180.0, 16),
    ("rtl-nested-wrap", 360.0, 5),
    ("rtl-nested-wrap", 180.0, 7),
    ("rtl-breaks", 360.0, 10),
    ("rtl-breaks", 180.0, 12),
];

#[test]
fn wrapped_lines_are_reordered_line_by_line() {
    let mut found = Vec::new();
    for (name, spec) in DIRECTIONS {
        for width in NARROW {
            let laid = lay(name, width, mode(name));
            let paragraphs = paragraphs(&laid.chars, spec);
            let wrong: Vec<String> = laid
                .lines()
                .iter()
                .filter_map(|line| {
                    let (start, end) = line.range;
                    let Some(p) = paragraphs
                        .iter()
                        .find(|p| start >= p.start && end <= p.start + p.at.len())
                    else {
                        return Some(format!("{:?} spans paragraphs", line.visual));
                    };
                    let from = p.at[start - p.start];
                    let to = p.at[end - 1 - p.start] + 1;
                    let want = reordered(&p.text, p.dir, from, to);
                    (line.visual != want).then(|| format!("got {:?} want {want:?}", line.visual))
                })
                .collect();
            if let Some(first) = wrong.first() {
                println!(
                    "{name} at {width}: {} wrong lines, e.g. {first}",
                    wrong.len()
                );
                found.push((*name, width, wrong.len()));
            }
        }
    }
    assert_eq!(found, KNOWN_REORDER);
}

/// 語の途中で折り返す本と幅と、その行の数。右から左の語を 1 つのまとまりにする対応が入ったら消す。
const KNOWN_SPLIT_WORDS: &[(&str, f32, usize)] = &[
    ("rtl-arabic", 360.0, 7),
    ("rtl-arabic", 180.0, 16),
    ("rtl-hebrew", 360.0, 3),
    ("rtl-hebrew", 180.0, 7),
    ("rtl-mixed", 360.0, 3),
    ("rtl-mixed", 180.0, 8),
    ("rtl-numbers-latin", 360.0, 2),
    ("rtl-numbers-latin", 180.0, 6),
    ("rtl-brackets", 360.0, 2),
    ("rtl-brackets", 180.0, 5),
    ("rtl-wrap", 360.0, 49),
    ("rtl-wrap", 180.0, 141),
    ("rtl-marks", 180.0, 1),
    ("rtl-align", 360.0, 8),
    ("rtl-align", 180.0, 15),
    ("rtl-nested", 180.0, 2),
    ("rtl-nested-wrap", 360.0, 1),
    ("rtl-nested-wrap", 180.0, 4),
    ("rtl-breaks", 180.0, 1),
];

/// 右から左の字の語は、切れ目（空白かハイフンの後）でだけ折り返す。
#[test]
fn right_to_left_words_wrap_only_between_words() {
    let mut found = Vec::new();
    for (name, _) in DIRECTIONS {
        for width in NARROW {
            let laid = lay(name, width, mode(name));
            let split: Vec<String> = laid
                .lines()
                .iter()
                .filter_map(|line| {
                    let end = line.range.1;
                    let (before, after) =
                        (*laid.chars.get(end.checked_sub(1)?)?, *laid.chars.get(end)?);
                    let inside = rtl_lines::is_rtl_letter(before)
                        && (rtl_lines::is_rtl_letter(after) || rtl_lines::is_mark(after))
                        && before != '\u{5BE}';
                    inside.then(|| format!("{:?}", line.visual))
                })
                .collect();
            if let Some(first) = split.first() {
                println!(
                    "{name} at {width}: {} split words, e.g. {first}",
                    split.len()
                );
                found.push((*name, width, split.len()));
            }
        }
    }
    assert_eq!(found, KNOWN_SPLIT_WORDS);
}

/// 記号の字形に送りがある本と、その字形の数。記号の送りを無くす対応が入ったら消す。
const KNOWN_MARK_ADVANCE: &[(&str, usize)] = &[
    ("rtl-arabic", 83),
    ("rtl-hebrew", 10),
    ("rtl-mixed", 23),
    ("rtl-numbers-latin", 7),
    ("rtl-brackets", 6),
    ("rtl-nested", 1),
    ("rtl-wrap", 248),
    ("rtl-in-vertical-japanese", 1),
    ("rtl-marks", 11),
    ("rtl-progression-ar", 2),
];

/// 記号（母音記号、2 つの字形で描く字の 2 つ目）は送りを持たない。
#[test]
fn marks_take_no_advance() {
    let mut found = Vec::new();
    for book in books() {
        let laid = lay(book.name, WIDE, mode(book.name));
        let spaced = laid
            .glyphs()
            .filter(|g| g.role() == GlyphRole::Base)
            .filter(|g| {
                let c = g.source_char();
                let range = g.text_range();
                rtl_lines::is_mark(c) || (range.start == range.end && rtl_lines::is_rtl_letter(c))
            })
            .filter(|g| {
                // 横倒しの区間では、行の進む向きの大きさは高さ。
                let cell = g.cell();
                if book.name.contains("vertical") {
                    cell.height > 0.0
                } else {
                    cell.width > 0.0
                }
            })
            .count();
        if spaced > 0 {
            println!("{}: {spaced} marks with an advance", book.name);
            found.push((book.name, spaced));
        }
    }
    assert_eq!(found, KNOWN_MARK_ADVANCE);
}

/// 本文の `at` 番目の字を描く字形の番号。
fn glyph_id_at(laid: &Laid, at: usize) -> u16 {
    laid.glyphs()
        .find(|g| g.text_range().start.get() == at)
        .unwrap_or_else(|| panic!("no glyph at {at}"))
        .glyph_id()
}

/// 鏡の字形が今は違う括弧の数。行ごとの並べ直しが直ったら 0 にする。
const KNOWN_WRONG_BRACKETS: usize = 3;

/// 右から左の段落の括弧は鏡の字形で描き、左から右の段落の括弧は鏡に映さない。字は本文のまま持つ。
#[test]
fn brackets_are_mirrored_only_in_right_to_left_text() {
    const PAIRS: [(char, char); 4] = [('(', ')'), ('[', ']'), ('{', '}'), ('<', '>')];
    let laid = lay("rtl-brackets", WIDE, mode("rtl-brackets"));
    let mut start = 0;
    let paragraphs: Vec<(usize, &[char])> = laid
        .chars
        .split(|&c| c == '\n')
        .map(|p| {
            let at = start;
            start += p.len() + 1;
            (at, p)
        })
        .collect();
    let positions = |paragraph: usize, c: char| -> Vec<usize> {
        let (at, p) = paragraphs[paragraph];
        (0..p.len())
            .filter(|&i| p[i] == c)
            .map(|i| at + i)
            .collect()
    };
    // 左から右の段落の字形を基準にする。5 はヘブライ文字の字体、6 はアラビア文字の字体。
    let base = |reference: usize, c: char| glyph_id_at(&laid, positions(reference, c)[0]);
    let mirror = |c: char| {
        PAIRS
            .iter()
            .find_map(|&(a, b)| (c == a).then_some(b).or((c == b).then_some(a)))
            .unwrap()
    };
    let mut checks: Vec<(usize, usize, char, bool)> = Vec::new();
    for (paragraph, reference, brackets) in [(0, 5, "()[]{}"), (1, 6, "()[]{}"), (4, 5, "()[]<>")] {
        for c in brackets.chars() {
            assert_ne!(base(reference, c), base(reference, mirror(c)), "{c}");
            let found = positions(paragraph, c);
            assert!(!found.is_empty(), "{paragraph}: no {c}");
            checks.extend(found.into_iter().map(|at| (at, reference, c, true)));
        }
    }
    // 左から右の段落の、ヘブライ文字の字体で描く内側の括弧。
    checks.push((positions(3, '(')[1], 5, '(', false));
    checks.push((positions(3, ')')[0], 5, ')', false));
    let wrong = checks
        .iter()
        .filter(|&&(at, reference, c, mirrored)| {
            let want = if mirrored { mirror(c) } else { c };
            glyph_id_at(&laid, at) != base(reference, want)
        })
        .count();
    assert_eq!(wrong, KNOWN_WRONG_BRACKETS);
}

/// 行の端が今は違う行の数。段落の揃えの対応が入ったら 0 にする。
const KNOWN_EDGES: usize = 3;

/// 右から左の段落は、行を右に揃え、字下げを右に取り、両端揃えの最後の行を右に寄せる。
#[test]
fn right_to_left_paragraphs_align_to_the_right() {
    let width = NARROW[0];
    // 余白 24、字下げ 2em = 40。
    let (left, right, indent) = (24.0, width - 24.0, 40.0);
    let laid = lay("rtl-align", width, mode("rtl-align"));
    let lines = laid.lines();
    let paragraphs = paragraphs(&laid.chars, &Lines("rrr"));
    let mut wrong = 0;
    for (i, p) in paragraphs.iter().enumerate() {
        let mine: Vec<&Line> = lines
            .iter()
            .filter(|l| l.range.0 >= p.start && l.range.1 <= p.start + p.at.len())
            .collect();
        assert!(i == 2 || mine.len() > 2, "{i}: {mine:?}");
        for (row, line) in mine.iter().enumerate() {
            let want_right = if i == 0 && row == 0 {
                right - indent
            } else {
                right
            };
            let justified = i == 1 && row + 1 < mine.len();
            let off = (line.extent.1 - want_right).abs() > 0.5
                || (justified && (line.extent.0 - left).abs() > 0.5);
            if off {
                println!("paragraph {i} row {row}: {:?}", line.extent);
                wrong += 1;
            }
        }
    }
    assert_eq!(wrong, KNOWN_EDGES);
}

/// 置き換えた字は元の字ごとに違い、右から左の字が残らない。
#[test]
fn shown_keeps_characters_apart() {
    let mut chars: Vec<char> = books()
        .iter()
        .flat_map(|b| lay(b.name, WIDE, mode(b.name)).chars)
        .chain('\u{5B0}'..='\u{5C7}')
        .chain('\u{5D0}'..='\u{5EA}')
        .chain('\u{621}'..='\u{652}')
        .chain('\u{660}'..='\u{669}')
        .chain('\u{6F0}'..='\u{6F9}')
        .collect();
    chars.sort_unstable();
    chars.dedup();
    let mut seen = std::collections::HashMap::new();
    for c in chars {
        let out = rtl_lines::shown(&c.to_string());
        if out.is_empty() {
            continue;
        }
        assert_eq!(out.chars().count(), 1, "{c:?} -> {out:?}");
        assert!(
            !out.chars().any(rtl_lines::is_rtl_letter),
            "{c:?} -> {out:?}"
        );
        if let Some(other) = seen.insert(out.clone(), c) {
            panic!("{other:?} and {c:?} are both {out:?}");
        }
    }
}

/// `page-progression-direction="rtl"` で CSS に `writing-mode` の無い本が、縦書きになるか。
#[test]
fn right_to_left_progression_keeps_arabic_books_horizontal() {
    // （本, 正しい値, 今の値。直ったら `None` にする）
    let cases: &[(&str, bool, Option<bool>)] = &[
        ("rtl-progression-ar", false, Some(true)),
        ("rtl-progression-ja", true, None),
        ("rtl-progression-no-language", true, None),
    ];
    for &(name, right, now) in cases {
        let laid = lay(name, WIDE, None);
        let vertical = laid.pages[0].writing_mode() == WritingMode::Vertical;
        assert_eq!(vertical, now.unwrap_or(right), "{name}");
        assert_ne!(now, Some(right), "{name}");
    }
}

/// 今の組版を写したもの。組版を変える変更の前後を比べるための控えで、正しい並びではない。
const FROZEN: &str = include_str!("rtl_frozen.txt");

/// 表示項目の字形の番号と位置から作る指紋（FNV-1a）。位置は 1/10 画素に丸める。
/// 指紋にした値は、項目ごとに 1 行にして `detail` へ足す。
fn digest(page: &Page, detail: &mut String) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let mut put = |values: &[i64]| {
        writeln!(detail, "{values:?}").unwrap();
        for value in values {
            for byte in value.to_le_bytes() {
                hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
        }
    };
    let tenth = |v: f32| (v * 10.0).round() as i64;
    for item in page.items() {
        match item {
            DisplayItem::Glyph(g) => {
                let cell = g.cell();
                let range = g.text_range();
                put(&[
                    1,
                    i64::from(g.glyph_id()),
                    range.start.get() as i64,
                    range.end.get() as i64,
                    tenth(cell.x),
                    tenth(cell.y),
                    tenth(cell.width),
                    tenth(cell.height),
                    i64::from(g.orientation() == GlyphOrientation::Sideways),
                ]);
            }
            DisplayItem::Rect(r) => {
                let rect = r.rect();
                put(&[
                    2,
                    tenth(rect.x),
                    tenth(rect.y),
                    tenth(rect.width),
                    tenth(rect.height),
                ]);
            }
            DisplayItem::Image(i) => {
                let rect = i.rect();
                put(&[
                    3,
                    tenth(rect.x),
                    tenth(rect.y),
                    tenth(rect.width),
                    tenth(rect.height),
                ]);
            }
            _ => put(&[0]),
        }
    }
    hash
}

/// 控えの中身と、指紋にした値の一覧。
fn snapshot() -> (String, String) {
    let mut out = String::from(
        "# Current layout of the right-to-left test books: one `== book width` block, then per page\n\
         # a digest of the display items and the lines in visual order. Not the correct order.\n\
         # Regenerate with: RTL_FROZEN_UPDATE=1 cargo test -p hayate-kumihan --test rtl_order frozen\n\
         # Every layout change rewrites the digests. When two branches conflict here, do not merge\n\
         # the lines by hand: rebase first, then regenerate.\n",
    );
    let mut detail = String::new();
    for book in books() {
        // 右から左にめくる本は、書字方向を指定せず、本の指定で組む。
        let writing_mode = if book.name.starts_with("rtl-progression") {
            None
        } else {
            mode(book.name)
        };
        for width in NARROW {
            let laid = lay(book.name, width, writing_mode);
            writeln!(out, "== {} {width}", book.name).unwrap();
            for page in &laid.pages {
                writeln!(detail, "== {} {width}", book.name).unwrap();
                let hash = digest(page, &mut detail);
                let vertical = page.writing_mode() == WritingMode::Vertical;
                writeln!(out, "page vertical={vertical} {hash:016x}").unwrap();
                for line in rtl_lines::lines(page, &laid.chars) {
                    writeln!(out, "{}", line.visual).unwrap();
                    if !line.ruby.is_empty() {
                        writeln!(out, "  ruby {}", line.ruby).unwrap();
                    }
                }
            }
        }
    }
    (out, detail)
}

#[test]
fn current_layout_matches_the_frozen_copy() {
    let (got, detail) = snapshot();
    let temporary = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"));
    // 指紋が合わないときは、指紋にした値を書き出して、合う側の値と比べる。
    if std::env::var_os("RTL_FROZEN_DETAIL").is_some() {
        let path = temporary.join("rtl_frozen_detail.txt");
        std::fs::write(&path, detail).unwrap();
        println!("{}", path.display());
    }
    if std::env::var_os("RTL_FROZEN_UPDATE").is_some() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/rtl_frozen.txt");
        std::fs::write(path, &got).unwrap();
        return;
    }
    let frozen = FROZEN.replace("\r\n", "\n");
    let first = got
        .lines()
        .zip(frozen.lines())
        .position(|(a, b)| a != b)
        .unwrap_or_else(|| got.lines().count().min(frozen.lines().count()));
    let block = got
        .lines()
        .take(first + 1)
        .filter(|l| l.starts_with("== "))
        .last()
        .unwrap_or("");
    let actual = temporary.join("rtl_frozen_actual.txt");
    if got != frozen {
        std::fs::write(&actual, &got).unwrap();
    }
    assert!(
        got == frozen,
        "layout changed at line {} ({block}), written to {}:\n  got    {:?}\n  frozen {:?}",
        first + 1,
        actual.display(),
        got.lines().nth(first),
        frozen.lines().nth(first),
    );
}
