//! リポジトリの基準に使う合成の本。
//!
//! 本は全部ここで作る（外の本も、OS の字体も使わない）。字体は
//! `crates/kumihan/tests/fonts/HayateTestSerif.ttf` だけで、本文の字はその字体にある字から選ぶ
//! （足りない字は `verify missing-chars` で見つける）。
//! 本ごとに「書字方向」と「組み方」（ページ割り・スクロール・固定レイアウト）が決まっていて、
//! 基準の 1 ファイルが 1 つの組に当たる。

use hayate_kumihan::WritingMode;

use crate::{png, stored_zip, synthetic_fixed_epub, synthetic_fixed_files, LayoutKind};

/// 基準に使う字体。
pub(crate) const TEST_FONT: &[u8] =
    include_bytes!("../../../crates/kumihan/tests/fonts/HayateTestSerif.ttf");

/// 基準の 1 つの組。
pub(crate) struct Case {
    /// 基準のファイル名の元になる名前。
    pub name: &'static str,
    pub epub: Vec<u8>,
    pub kind: LayoutKind,
    /// 書字方向。`None` なら本の CSS に任せる。
    pub mode: Option<WritingMode>,
}

/// 章の本文に使う文字（XHTML に書いた全部）。字体に足りない字を探すために使う。
pub(crate) struct Book {
    pub epub: Vec<u8>,
    pub text: String,
}

const CONTAINER: &str = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;

/// 章（本文の XHTML の `<body>` の中身）と、足すファイルから EPUB を作る。
fn epub(title: &str, css: &str, bodies: &[String], extra: &[(&str, Vec<u8>)], rtl: bool) -> Book {
    let mut items = String::from(r#"<item id="css" href="style.css" media-type="text/css"/>"#);
    let mut spine = String::new();
    for i in 0..bodies.len() {
        items.push_str(&format!(
            r#"<item id="c{i}" href="c{i}.xhtml" media-type="application/xhtml+xml"/>"#
        ));
        spine.push_str(&format!(r#"<itemref idref="c{i}"/>"#));
    }
    for (name, _) in extra {
        let media = if name.ends_with(".png") {
            "image/png"
        } else {
            "font/ttf"
        };
        items.push_str(&format!(
            r#"<item id="x{}" href="{name}" media-type="{media}"/>"#,
            name.replace(['/', '.'], "-")
        ));
    }
    let direction = if rtl {
        r#" page-progression-direction="rtl""#
    } else {
        ""
    };
    let opf = format!(
        r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">synthetic</dc:identifier><dc:title>{title}</dc:title><dc:language>ja</dc:language></metadata>
<manifest>{items}</manifest>
<spine{direction}>{spine}</spine>
</package>"#
    );
    let mut files: Vec<(String, Vec<u8>)> = vec![
        ("mimetype".into(), b"application/epub+zip".to_vec()),
        (
            "META-INF/container.xml".into(),
            CONTAINER.as_bytes().to_vec(),
        ),
        ("content.opf".into(), opf.into_bytes()),
        ("style.css".into(), css.as_bytes().to_vec()),
    ];
    let mut text = String::from(css);
    for (i, body) in bodies.iter().enumerate() {
        let xhtml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml" xml:lang="ja"><head><title>t</title><link rel="stylesheet" type="text/css" href="style.css"/></head><body>{body}</body></html>"#
        );
        text.push_str(body);
        files.push((format!("c{i}.xhtml"), xhtml.into_bytes()));
    }
    for (name, data) in extra {
        files.push(((*name).to_string(), data.clone()));
    }
    let refs: Vec<(&str, Vec<u8>)> = files.iter().map(|(n, d)| (n.as_str(), d.clone())).collect();
    Book {
        epub: stored_zip(&refs),
        text,
    }
}

/// 本文のつなぎに使う、字体にある字だけの文。
const SENTENCES: [&str; 4] = [
    "吾輩は猫である。名前はまだ知らぬ。",
    "窓から海と船が見える朝であった。",
    "新しい本を開いて、ゆっくり読んだ。",
    "横に長い路を、一人で歩いて行く。",
];

/// `n` 文ぶんの本文（文を順に回す）。
fn prose(n: usize, offset: usize) -> String {
    (0..n)
        .map(|i| SENTENCES[(i + offset) % SENTENCES.len()])
        .collect()
}

fn paragraphs(count: usize, sentences: usize) -> String {
    (0..count)
        .map(|i| format!("<p>{}</p>", prose(sentences, i)))
        .collect()
}

fn ruby_emphasis() -> Book {
    let css = r#"p { margin: 0; text-indent: 1em; }
.s { text-emphasis: filled sesame; }
.d { text-emphasis-style: dot; text-emphasis-position: over right; }
.c { text-emphasis: open circle #c00; }
.big { font-size: 1.5em; }
"#;
    let mut body = String::new();
    for i in 0..4 {
        body.push_str(&format!(
            "<p><ruby>吾輩<rt>わがはい</rt></ruby>は<ruby>猫<rt>ねこ</rt></ruby>である。<ruby>名前<rt>なまえ</rt></ruby>はまだ知らぬ。{}</p>",
            prose(2, i)
        ));
        // 親文字より長いルビ（前後を空ける）。
        body.push_str("<p>長い<ruby>猫<rt>ながいるびのれいです</rt></ruby>の例と、続く<ruby>文字<rt>もじ</rt></ruby>の列。</p>");
        // 圏点と、圏点とルビの重なり。
        body.push_str(&format!(
            "<p><em class=\"s\">ゆっくり読んだ</em>。<span class=\"d\">横に長い路</span>を<span class=\"c\">一人で歩</span>く。<em class=\"s\"><ruby>新<rt>しん</rt></ruby>しい本</em>を開く。{}</p>",
            prose(1, i)
        ));
        // 大きい字と、ルビ付きの行の間。
        body.push_str("<p>前の字<span class=\"big\"><ruby>海<rt>うみ</rt></ruby>と<ruby>船<rt>ふね</rt></ruby></span>後の字が続く。</p>");
    }
    epub("ルビと圏点", css, &[body], &[], true)
}

fn kinsoku_tcy() -> Book {
    let css = r#"p { margin: 0; }
.t { text-combine-upright: all; }
.u { text-combine-upright: digits 2; }
.h { hanging-punctuation: allow-end; }
"#;
    let mut body = String::new();
    // 行の長さが 35 字ほどなので、字数を少しずつ変えて、約物が行の頭・末に来る場合を並べる。
    for k in 26..=40 {
        body.push_str(&format!(
            "<p>{}「いろは」、にほへと。（ちりぬる）『を』わか！？</p>",
            "あ".repeat(k)
        ));
    }
    for k in [29, 33, 35] {
        body.push_str(&format!(
            "<p class=\"h\">{}、。」』）ー…</p>",
            "い".repeat(k)
        ));
    }
    // 縦中横と、横に倒す字。
    body.push_str("<p>二〇二六年<span class=\"t\">12</span>の<span class=\"t\">31</span>の<span class=\"u\">2026</span>年の<span class=\"t\">!?</span>。</p>");
    body.push_str("<p>横に置くＡＢＣと ABC と abc の例、数 123 と 45 の例。</p>");
    body.push_str(&paragraphs(3, 3));
    epub("禁則と縦中横", css, &[body], &[], true)
}

fn table_float() -> Book {
    let css = r#"p { margin: 0 0 0.5em; }
table { border-collapse: collapse; margin: 8px 0; }
td, th { border: 1px solid #333; padding: 4px; }
th { background: #ddd; }
.l { float: left; margin: 4px 8px 4px 0; }
.r { float: right; margin: 4px 0 4px 8px; }
.box { border: 2px solid #369; background: #eef; padding: 8px; margin: 8px; }
.clear { clear: both; }
"#;
    let body = format!(
        r#"<h1>表と回り込み</h1>
<table>
<tr><th>見出し</th><th colspan="2">二列の見出し</th></tr>
<tr><td rowspan="2">縦に二行</td><td>一</td><td>二</td></tr>
<tr><td>三</td><td>四</td></tr>
<tr><td>天</td><td>地</td><td>人</td></tr>
</table>
<p><img class="l" src="img/a.png" style="width:60px;height:80px" alt="左"/>{}</p>
<p>{}</p>
<p class="clear"><img class="r" src="img/b.png" style="width:90px;height:60px" alt="右"/>{}</p>
<div class="box"><p>線のある箱の中の本文。</p><p>{}</p></div>
<hr/>
<ul><li>一つ目の項目</li><li>二つ目の項目</li></ul>
<blockquote><p>{}</p></blockquote>
<p>{}</p>"#,
        prose(3, 0),
        prose(3, 1),
        prose(3, 2),
        prose(2, 3),
        prose(2, 1),
        prose(4, 0),
    );
    let extra = [
        ("img/a.png", png(24, 32, [200, 120, 80, 255])),
        ("img/b.png", png(36, 24, [60, 120, 200, 255])),
    ];
    epub("表と回り込み", css, &[body], &extra, false)
}

fn columns() -> Book {
    let css = r#"body { column-count: 2; column-gap: 24px; }
p { margin: 0 0 0.5em; }
h1 { column-span: all; }
"#;
    let body = format!("<h1>段組み</h1>{}", paragraphs(6, 4));
    epub("段組み", css, &[body], &[], false)
}

fn font_face() -> Book {
    let css = r#"@font-face { font-family: "Alt Face"; src: url(fonts/alt.ttf); }
p { margin: 0 0 0.5em; }
.a { font-family: "Alt Face"; }
.m { font-family: "Missing Face", "Alt Face", serif; }
.b { font-weight: bold; }
.i { font-style: italic; }
"#;
    let body = format!(
        r#"<p class="a">{}</p><p class="m">{}</p><p class="a b">{}</p><p class="a i">{}</p><p>{}</p>"#,
        prose(3, 0),
        prose(3, 1),
        prose(2, 2),
        prose(2, 3),
        prose(3, 2),
    );
    epub(
        "字体の埋め込み",
        css,
        &[body],
        &[("fonts/alt.ttf", TEST_FONT.to_vec())],
        false,
    )
}

fn bidi() -> Book {
    let css = "p { margin: 0 0 0.5em; }\n.o { direction: rtl; unicode-bidi: bidi-override; }\n";
    let body = format!(
        r#"<p dir="rtl">Hello world 123 abc.</p>
<p class="o">override text 456</p>
<p>{} and English words in the line, then {}</p>
<p dir="rtl">{} right to left</p>
<p>mixed <bdo dir="rtl">abc def</bdo> and <bdi>xyz</bdi> end.</p>"#,
        prose(1, 0),
        prose(1, 1),
        prose(1, 2),
    );
    epub("右から左の欧文", css, &[body], &[], false)
}

fn long_horizontal() -> Book {
    let css = "p { margin: 0; text-indent: 1em; }\n";
    let body = paragraphs(14, 4);
    epub("横書きの長い本", css, &[body], &[], false)
}

/// 等幅（`monospace`）の指定が多い本。等幅の面を集める道と、欧文と和文が混ざる行を通す。
fn monospace_mix() -> Book {
    let css = "p { margin: 0 0 0.5em; }\npre, code { font-family: monospace; }\n.k { font-family: monospace, serif; font-weight: bold; }\n";
    let body = format!(
        r#"<p>{} <code>let x = 10;</code> と書いて、<code>fn main() {{}}</code> を見る。</p>
<pre>fn add(a: i32, b: i32) -> i32 {{
    a + b
}}
{}</pre>
<p class="k">{} <code>abc_123</code></p>
<p style="font-family: monospace">{} and 123 mixed.</p>"#,
        prose(1, 0),
        prose(1, 1),
        prose(1, 2),
        prose(1, 3),
    );
    epub("等幅の多い本", css, &[body], &[], false)
}

/// スクロール表示の合成の本。`z-index` の違う段落が章をまたいで並ぶ。
pub(crate) fn scroll_book(paragraphs: usize) -> Book {
    let chapter = |tag: &str| {
        let mut body = String::new();
        for i in 0..paragraphs {
            let z = [5, -2, 0, 3, 1][i % 5];
            let color = ["#fdd", "#dfd", "#ddf", "#ffd", "#dff"][i % 5];
            body.push_str(&format!(
                r#"<p style="position:relative;z-index:{z};background:{color}">{tag}の{i}回目の段落です。重なりを確かめるために、長めの文を置いておきます。</p>"#
            ));
        }
        body
    };
    epub(
        "スクロールの確かめ",
        "",
        &[chapter("前の章"), chapter("後の章")],
        &[],
        false,
    )
}

/// 基準に使う本の一覧（名前順ではなく、足した順）。
pub(crate) fn cases() -> Vec<Case> {
    let case = |name, book: Book, kind, mode| Case {
        name,
        epub: book.epub,
        kind,
        mode,
    };
    let v = Some(WritingMode::Vertical);
    let h = Some(WritingMode::Horizontal);
    vec![
        case("v-ruby-emphasis", ruby_emphasis(), LayoutKind::Pages, v),
        case("v-kinsoku-tcy", kinsoku_tcy(), LayoutKind::Pages, v),
        case("h-table-float", table_float(), LayoutKind::Pages, h),
        case("h-columns", columns(), LayoutKind::Pages, h),
        case("h-font-face", font_face(), LayoutKind::Pages, h),
        case("h-bidi", bidi(), LayoutKind::Pages, h),
        case("h-long", long_horizontal(), LayoutKind::Pages, h),
        case("h-monospace", monospace_mix(), LayoutKind::Pages, h),
        case("v-monospace", monospace_mix(), LayoutKind::Pages, v),
        Case {
            name: "fixed-layout",
            epub: synthetic_fixed_epub(),
            kind: LayoutKind::Fixed,
            mode: h,
        },
        Case {
            name: "scroll-flow",
            epub: scroll_book(5).epub,
            kind: LayoutKind::Flow,
            mode: h,
        },
        Case {
            name: "scroll-stacked",
            epub: scroll_book(5).epub,
            kind: LayoutKind::Stacked,
            mode: v,
        },
    ]
}

/// 合成の本が使う字（本文・CSS・固定レイアウトの本の文）。
pub(crate) fn used_chars() -> std::collections::BTreeSet<char> {
    let mut set = std::collections::BTreeSet::new();
    let books = [
        ruby_emphasis(),
        kinsoku_tcy(),
        table_float(),
        columns(),
        font_face(),
        bidi(),
        long_horizontal(),
        monospace_mix(),
    ];
    for book in &books {
        set.extend(book.text.chars());
    }
    set.extend(scroll_book(5).text.chars());
    // 固定レイアウトの本は、文字のファイルだけを読む（画像は読まない）。
    for (name, data) in synthetic_fixed_files() {
        if !name.ends_with(".png") {
            set.extend(String::from_utf8_lossy(&data).chars());
        }
    }
    set.retain(|c| !c.is_control());
    set
}

/// `verify synth <dir>`: 合成の本を EPUB にして書く（`hayate-kumihan-cli` などで目で見るため）。
pub(crate) fn write_all(dir: &std::path::Path) {
    std::fs::create_dir_all(dir).expect("フォルダを作る");
    for case in cases() {
        std::fs::write(dir.join(format!("{}.epub", case.name)), case.epub).expect("本を書く");
    }
}
