//! リポジトリの基準に使う合成の本。
//!
//! 本は全部ここで作る（外の本も、OS の字体も使わない）。字体は
//! `crates/kumihan/tests/fonts/HayateTestSerif.ttf` だけで、本文の字はその字体にある字から選ぶ
//! （足りない字は `verify missing-chars` で見つける）。
//! 本ごとに「書字方向」と「組み方」（ページ割り・スクロール・固定レイアウト）が決まっていて、
//! 基準の 1 ファイルが 1 つの組に当たる。

use hayate_kumihan::Format;
use hayate_kumihan::WritingMode;
use hayate_kumihan::{LayoutSettings, LinePitchMode};

use crate::{png, stored_zip, synthetic_fixed_epub, synthetic_fixed_files, LayoutKind};

/// 基準に使う字体。
pub(crate) const TEST_FONT: &[u8] =
    include_bytes!("../../../crates/kumihan/tests/fonts/HayateTestSerif.ttf");

/// 基準の 1 つの組。
pub(crate) struct Case {
    /// 基準のファイル名の元になる名前。
    pub name: String,
    /// 見本の組。空なら最初からある本（`baseline/` の直下）、そうでなければ `baseline/<組>/`。
    pub set: &'static str,
    /// この本だけ、ページを小さくする。`None` なら基準の大きさ。
    pub page: Option<PageSize>,
    pub epub: Vec<u8>,
    pub kind: LayoutKind,
    /// 本の形式。
    pub format: Format,
    /// 行の送りの設定。
    pub pitch: Pitch,
    /// 書字方向。`None` なら本の CSS に任せる。
    pub mode: Option<WritingMode>,
}

/// 行の送りの設定。`line-height` を読むのは `Book` と `Base` だけ。
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Pitch {
    /// 基準の設定の送りで全部の行を組む。
    Fixed,
    /// 送りを指定せず、本に従う。
    Book,
    /// 基準の設定の送りを `body` の行の高さに置き換える。
    Base,
}

impl Pitch {
    pub(crate) fn apply(self, settings: &mut LayoutSettings) {
        match self {
            Pitch::Fixed => {}
            Pitch::Book => settings.line_pitch = None,
            Pitch::Base => settings.line_pitch_mode = LinePitchMode::Base,
        }
    }
}

/// 小さいページの大きさ。箱の組の本は短い文で何度もページが変わるように、小さく組む。
#[derive(Clone, Copy)]
pub(crate) struct PageSize {
    pub width: f32,
    pub height: f32,
    pub margin: f32,
}

/// 箱の組の本を組むページの大きさ。
pub(crate) const BOX_PAGE: PageSize = PageSize {
    width: 260.0,
    height: 300.0,
    margin: 16.0,
};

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
pub(crate) fn epub(
    title: &str,
    css: &str,
    bodies: &[String],
    extra: &[(&str, Vec<u8>)],
    rtl: bool,
) -> Book {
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

// ---- 箱の組の本 ----
//
// 箱（背景・枠・余白・幅・改ページ・段組み・表・float・flex・grid・位置指定・書字方向の切り替え）の
// 組み方を見る本。組めていない形も、今の出力のまま基準にする。組み方を変える変更は、動かす本の基準を
// 取り直す。小さいページで組むので、本文は短い。

/// 箱の組の本。`body` の中身と CSS から 1 章の本を作る。
fn boxed(css: &str, body: &str) -> Book {
    epub("箱", css, &[body.to_string()], &[], false)
}

fn boxed_with_images(css: &str, body: &str) -> Book {
    let extra = [
        ("img/a.png", png(24, 32, [200, 120, 80, 255])),
        ("img/b.png", png(32, 24, [60, 120, 200, 255])),
    ];
    epub("箱", css, &[body.to_string()], &extra, false)
}

/// 余白・枠・背景を持つ `div` の入れ子と、引用の中のリスト。祖先の箱の描き方と重ね順を見る。
fn nested_boxes() -> Book {
    boxed(
        "p{margin:0}.a{padding:6px;border:2px solid #369;background:#eef}.b{padding:4px;border:1px solid #933;background:#fee}blockquote{margin:0 0 0 1em;border:1px solid #999}",
        "<div class=\"a\"><p>外の段一。</p><div class=\"b\"><p>中の二。</p><div class=\"b\"><p>内の三。</p></div></div><p>外の四。</p></div><blockquote><ul><li>一つ目</li><li>二つ目</li></ul></blockquote>",
    )
}

/// 余白・幅・`max-width`・`overflow`・`transform`・`position: relative` を持つラッパー。箱の性質を
/// 葉でなくラッパーに効かせる直しを見る。狭い箱に長い欧文の語も置く。
fn wrapper_boxes() -> Book {
    boxed(
        "p{margin:0}.m{margin:12px 20px;width:8em;background:#eef}.x{max-width:6em;overflow:hidden;border:1px solid #333}.t{transform:translate(12px,4px);background:#fee}.r{position:relative;left:10px;top:6px}",
        "<div class=\"m\"><p>横を定めた箱の中の文。</p></div><div class=\"x\"><p>internationalization の語。</p></div><div class=\"t\"><p>ずらした箱。</p></div><div class=\"r\"><p>ずらした箱。</p></div>",
    )
}

/// ラッパーの `break-inside`・`break-before`・`break-after` と、図とキャプション。改ページの指定を
/// 箱の単位で効かせる直しを見る。
fn wrapper_breaks() -> Book {
    boxed_with_images(
        "p{margin:0}.k{break-inside:avoid;border:1px solid #333}.b{break-before:page}.a{break-after:page}figure{margin:0}",
        "<p>吾輩は猫である。名前はまだ知らぬ。窓から海と船が見える。</p><div class=\"k\"><p>一つの箱の一。一つの箱の二。一つの箱の三。</p></div><section class=\"a\"><figure><img src=\"img/b.png\" alt=\"図\"/><figcaption>図の説明</figcaption></figure></section><div class=\"b\"><p>次の頁から始まる箱。</p></div>",
    )
}

/// 入れ子の `ul`（3 段）・`blockquote`・`dd`。行の向きの字下げと、入れ子の余白の積み方を見る。
fn nested_lists() -> Book {
    boxed(
        "p{margin:0}blockquote{margin-left:40px}",
        "<ul><li>一段目<ul><li>二段目<ul><li>三段目の長い項目の文。</li></ul></li></ul></li></ul><dl><dt>用語</dt><dd>用語の説明の文。</dd></dl><blockquote><p>引用の一。</p><blockquote><p>引用の二。</p></blockquote></blockquote>",
    )
}

/// `html` と `body` の余白・幅・背景。今は効かない指定を凍結する。
fn body_box() -> Book {
    boxed(
        "html{margin:10px;background:#eef}body{margin:20px;padding:10px;width:10em;background:#fee}p{margin:0}",
        "<p>本文の一段落目。</p><p>本文の二段落目。</p>",
    )
}

/// 空の `div`（改ページ・高さ・枠線）と、字の無い段落と連続する改行。空の箱の扱いを見る。
fn empty_boxes() -> Book {
    boxed(
        "p{margin:0}.p{break-before:page}.h{height:40px}.b{border-top:2px solid #333}",
        "<p>前の文。</p><div class=\"h\"></div><div class=\"b\"></div><p><br/></p><p>&#160;</p><p>　</p><br/><br/><p>後の文。</p><div class=\"p\"></div><p>次の頁の文。</p>",
    )
}

/// `display: inline` の祖先の中の段。祖先をブロックにしない組み方を見る。
fn inline_wrapper() -> Book {
    boxed(
        "p{margin:0}.i{display:inline;border:1px solid #333;background:#eef}",
        "<span class=\"i\">前の字<div>中の段。</div>後の字</span><p>次の段落。</p><div class=\"i\"><p>段落の一。</p><p>段落の二。</p></div>",
    )
}

/// 画像の float（左右）と `clear`、段組みの先頭の float。回り込みの道を見る。
fn image_float() -> Book {
    boxed_with_images(
        "p{margin:0}.l{float:left;width:48px}.r{float:right;width:48px}.c{clear:both}.m{column-count:2;column-gap:12px}",
        "<p><img class=\"l\" src=\"img/a.png\" alt=\"左\"/>左の図の横を歩む本文の長い文。吾輩は猫である。名前はまだ知らぬ。</p><p><img class=\"r\" src=\"img/b.png\" alt=\"右\"/>右の図の横を歩む本文。</p><p class=\"c\">回り込みを閉じた段落。</p><div class=\"m\"><p><img class=\"l\" src=\"img/a.png\" alt=\"左\"/>段の中の回り込みの文。</p><p>段の続きの文。</p></div>",
    )
}

/// 文字のブロックの float（ラベルと本文）と、大きな `::first-letter`。行内の小さい float の形を見る。
fn text_float() -> Book {
    boxed(
        "p{margin:0}.l{float:left;width:4em;background:#eef;border:1px solid #333}.d::first-letter{float:left;font-size:2.5em}",
        "<div class=\"l\"><p>見出し箱</p></div><p>箱の横を歩む本文の長い文。窓から海と船が見える。</p><p class=\"d\">吾輩は猫である。名前はまだ知らぬ。新しい本を開いた。</p>",
    )
}

/// 段組み（2〜3 段）、`column-span: all`、段の中の見出し。
fn columns_box() -> Book {
    boxed(
        "p{margin:0}.m{column-count:2;column-gap:12px;column-rule:1px solid #999}.n{column-count:3;column-gap:8px}h2{column-span:all;margin:4px 0}h3{margin:0}",
        "<div class=\"m\"><h2>通しの見出し</h2><h3>段の見出し</h3><p>段組みの本文。吾輩は猫である。名前はまだ知らぬ。窓から海が見える。</p></div><div class=\"n\"><p>三段の本文。新しい本を開いて、ゆっくり読んだ。</p></div>",
    )
}

/// 隣り合う 2 つの段組みと、字下げの違う段落を持つ段組み。今のまとめ方を見る。
fn adjacent_columns() -> Book {
    boxed(
        "p{margin:0}.m{column-count:2;column-gap:12px}.i{text-indent:2em}",
        "<div class=\"m\"><p>一つ目の段組みの本文の文。</p></div><div class=\"m\"><p class=\"i\">二つ目の段組みの字下げした文。</p><p>字下げしない文。</p></div>",
    )
}

/// `colspan`・`rowspan`・`caption`・枠の併合・ページをまたぐ表と、ラッパーの中の表。
fn table_box() -> Book {
    boxed(
        "p{margin:0}table{border-collapse:collapse}td,th{border:1px solid #333;padding:2px}.w{padding:4px;background:#eef}",
        "<div class=\"w\"><table><caption>表の題</caption><tr><th>甲</th><th colspan=\"2\">乙丙</th></tr><tr><td rowspan=\"2\">縦</td><td>一</td><td>二</td></tr><tr><td>三</td><td>四</td></tr><tr><td>天</td><td>地</td><td>人</td></tr><tr><td>甲</td><td>乙</td><td>丙</td></tr><tr><td>一</td><td>二</td><td>三</td></tr><tr><td>右</td><td>左</td><td>中</td></tr><tr><td>上</td><td>下</td><td>左</td></tr></table></div>",
    )
}

/// 隣り合う 2 つの表（2 列と 4 列）と、セルの中の段落とリスト。
fn adjacent_tables() -> Book {
    boxed(
        "p{margin:0}table{border-collapse:collapse}td{border:1px solid #333;padding:2px}",
        "<table><tr><td>一</td><td>二</td></tr></table><table><tr><td>三</td><td>四</td><td>五</td><td>六</td></tr></table><table><tr><td><p>段落の一</p><p>段落の二</p></td><td><ul><li>項目一</li><li>項目二</li></ul></td></tr></table>",
    )
}

/// 段落・見出し・引用・一覧の入ったセル。`colspan`・`rowspan` と空のセルを含む。
fn cell_blocks() -> Book {
    boxed(
        "p{margin:0}h3{margin:0}blockquote{margin:0}table{border-collapse:collapse}td,th{border:1px solid #333;padding:2px}",
        "<table><tr><th><h3>表の題</h3></th><th colspan=\"2\"><p>段落の一</p><p>段落の二</p></th></tr><tr><td rowspan=\"2\"><div>項目一</div></td><td><ol start=\"3\"><li>一号の項</li><li>二号の項<ul><li>中の項</li></ul></li></ol></td><td>三<div>四</div>五</td></tr><tr><td><blockquote>引用の一。</blockquote></td><td><div></div></td></tr></table><p>後の段落です。</p>",
    )
}

/// 段落を持つリストの項目と、緩いリスト。
fn loose_list() -> Book {
    boxed(
        "",
        "<ul><li><p>項目の一段落。</p><p>項目の二段落。</p></li><li><p>次の項目。</p></li></ul><ol><li>一号の項</li><li><p>二号の項</p></li></ol>",
    )
}

/// flex（行・列・折り返し）と grid（`fr`・`span`・領域）、ページいっぱいの扉の中央寄せ。
fn flex_grid() -> Book {
    boxed(
        "p{margin:0}.f{display:flex;gap:6px;border:1px solid #333}.c{display:flex;flex-direction:column}.w{display:flex;flex-wrap:wrap}.w>div{width:6em;background:#eef}.g{display:grid;grid-template-columns:1fr 2fr;gap:4px}.s{grid-column:span 2;background:#fee}.a{display:grid;grid-template-areas:\"h h\" \"m s\";grid-template-columns:1fr 1fr}.t{display:flex;align-items:center;justify-content:center;height:100%}",
        "<div class=\"f\"><div>左の箱</div><div>右の箱</div></div><div class=\"c\"><div>上の箱</div><div>下の箱</div></div><div class=\"w\"><div>折一</div><div>折二</div><div>折三</div></div><div class=\"g\"><div>一</div><div>二</div><div class=\"s\">二列</div></div><div class=\"a\"><div style=\"grid-area:h\">上</div><div style=\"grid-area:m\">中</div><div style=\"grid-area:s\">横</div></div><div class=\"t\"><p>中の題</p></div>",
    )
}

/// `orphans`・`widows`・見出しの直後の改ページ・`recto`・`verso`。
fn page_breaks() -> Book {
    boxed(
        "p{margin:0;orphans:3;widows:3}h3{margin:0;break-after:avoid}.r{break-before:recto}.v{break-before:verso}",
        "<p>吾輩は猫である。名前はまだ知らぬ。窓から海と船が見える朝であった。新しい本を開いて、ゆっくり読んだ。横に長い路を、一人で歩いて行く。</p><h3>見出しの行</h3><p>見出しの後の段落。吾輩は猫である。名前はまだ知らぬ。</p><p class=\"r\">右の頁から始まる段落。</p><p class=\"v\">左の頁から始まる段落。</p>",
    )
}

/// `position: absolute`・`fixed`・`relative`・`sticky` と `z-index`。
fn positioned_box() -> Book {
    boxed(
        "p{margin:0}.a{position:absolute;left:100px;top:20px;width:6em;background:#eef}.f{position:fixed;right:10px;bottom:10px;background:#fee}.r{position:relative;left:12px;top:4px;z-index:2;background:#efe}.s{position:sticky;top:0;background:#ffe}.n{z-index:-1;position:relative;background:#ddd}",
        "<p class=\"a\">固定の箱一。</p><p>本文の一行目の文。本文の続き。</p><p class=\"r\">ずらした箱の文。</p><p class=\"n\">後ろの箱の文。</p><p class=\"s\">下の箱。</p><p class=\"f\">固定の箱二。</p><p>本文の終わりの段落。</p>",
    )
}

/// 要素の `writing-mode`（章の向きと違う箱）。
fn writing_mode_box() -> Book {
    boxed(
        "p{margin:0}.v{writing-mode:vertical-rl;height:6em;border:1px solid #333}.h{writing-mode:horizontal-tb;width:8em;border:1px solid #933}",
        "<p>章の向きの本文の文。</p><div class=\"v\"><p>縦の箱の中の文。</p></div><div class=\"h\"><p>横の箱の中の文。</p></div><p>後の段落。</p>",
    )
}

/// ルビの `rb`・`rt` と中の `span` の `lang`。
fn ruby_lang() -> Book {
    boxed(
        "p{margin:0}",
        "<p><ruby><rb>漢字</rb><rt>かんじ</rt></ruby>と<ruby><rb><span xml:lang=\"zh\">中立</span></rb><rt><span xml:lang=\"ja\">ちゅうりつ</span></rt></ruby>の列。<ruby xml:lang=\"en\">word<rt>語</rt></ruby>の例。</p>",
    )
}

/// ルビつきの字が行の頭に来る段落と、`break-inside: avoid`・`orphans`・`widows` の行数の先読み。
fn ruby_head() -> Book {
    boxed(
        "p{margin:0}.k{break-inside:avoid;orphans:3;widows:3}",
        "<p>吾輩は猫である。名前はまだ<ruby>知<rt>し</rt></ruby>らぬ。窓から海と船が見える朝であった。</p><p class=\"k\">新しい本を開いて、ゆっくり<ruby>読<rt>よ</rt></ruby>んだ。<ruby>横<rt>よこ</rt></ruby>に長い路を、一人で歩いて行く。吾輩は猫である。<ruby>名前<rt>なまえ</rt></ruby>はまだ知らぬ。</p>",
    )
}

/// 字の長いセルを持つ表。禁則に当たる所での折り返しを見る。
fn table_wrap() -> Book {
    boxed(
        "table{border-collapse:collapse}td{border:1px solid #333;padding:2px}",
        "<table><tr><td>吾輩は猫である。名前はまだ知らぬ。「いろは」、にほへと。</td><td>短い</td></tr><tr><td>internationalization</td><td>（ちりぬる）『を』わか！？</td></tr></table>",
    )
}

/// `display: contents` の箱。
fn contents_box() -> Book {
    boxed(
        "p{margin:0}.c{display:contents;border:1px solid #333;background:#eef;margin:10px}",
        "<div class=\"c\"><p>中の段落の一。</p><p>中の段落の二。</p></div><div>前の字<span class=\"c\">中の字</span>後の字</div>",
    )
}

/// セルの縦の寄せ（`middle`・`bottom`）と、行をまたぐセル。
fn cell_valign() -> Book {
    boxed(
        "table{border-collapse:collapse}td{border:1px solid #333;padding:2px}.m{vertical-align:middle}.b{vertical-align:bottom}",
        "<table><tr><td rowspan=\"3\" class=\"m\">中寄せ</td><td>一行目</td><td rowspan=\"3\" class=\"b\">下寄せ</td></tr><tr><td>二行目</td></tr><tr><td>三行目の長い文の列。</td></tr></table>",
    )
}

/// 高さの決まった `overflow: auto`・`scroll`・`hidden` の箱。はみ出る字の扱いを見る。
fn overflow_box() -> Book {
    boxed(
        "p{margin:0}.a,.s,.h{height:40px;border:1px solid #333}.a{overflow:auto}.s{overflow:scroll}.h{overflow:hidden}",
        "<div class=\"a\"><p>自ら巻く箱の長い本文。吾輩は猫である。名前はまだ知らぬ。</p></div><div class=\"s\"><p>巻く箱の長い本文。窓から海と船が見える。</p></div><div class=\"h\"><p>隠す箱の長い本文。新しい本を開いた。</p></div><p>箱の後の文。</p>",
    )
}

/// `display: inline-block` の箱（幅・余白・枠）。
fn inline_block() -> Book {
    boxed(
        "p{margin:0}.i{display:inline-block;width:5em;padding:4px;border:1px solid #333;background:#eef}",
        "<p>前の文<span class=\"i\">囲みの字</span>後の文。<span class=\"i\">一</span><span class=\"i\">二つ目の長い囲みの字</span></p>",
    )
}

/// 段の中の `break-before: column`。
fn column_break() -> Book {
    boxed(
        "p{margin:0}.m{column-count:2;column-gap:12px}.c{break-before:column}",
        "<div class=\"m\"><p>左の段の文。</p><p class=\"c\">次の段の文。</p><p>続きの文。</p></div><p>段の後の文。</p>",
    )
}

/// 背景の画像の重ねと、繰り返し・位置の指定。
fn background_layers() -> Book {
    boxed_with_images(
        "p{margin:0}.a{background:url(img/a.png) no-repeat left top,url(img/b.png) repeat-x left bottom,#eef;padding:12px;height:90px}.b{background-image:url(img/b.png);background-size:cover;height:40px}",
        "<div class=\"a\"><p>重ねた背景の箱。</p></div><div class=\"b\"><p>背景の大きい箱。</p></div>",
    )
}

/// `border-style` の 4 種（`solid`・`dashed`・`dotted`・`double`）と太い枠・角丸。
fn border_styles() -> Book {
    boxed(
        "div{margin:4px 0;padding:2px}.a{border:3px solid #333}.b{border:3px dashed #933}.c{border:3px dotted #393}.d{border:5px double #339}.e{border-style:solid dashed dotted double;border-width:4px;border-radius:8px}",
        "<div class=\"a\">線の箱</div><div class=\"b\">長い線の箱</div><div class=\"c\">点線の箱</div><div class=\"d\">二重線の箱</div><div class=\"e\">四辺の別の箱</div>",
    )
}

/// 箱ごとの効果（`opacity`・`filter`・`clip-path`・`mask`・`mix-blend-mode`・`transform`）を、子のある箱と
/// 葉の箱と画像に掛ける。まとまりで描く組み方に変えるときに、動く所を見る。
fn box_effects() -> Book {
    boxed_with_images(
        "p{margin:0}div{margin:2px 0}.o{opacity:.5}.g{filter:grayscale(1)}.c{clip-path:circle(40%);background:#9cf}.m{-webkit-mask-image:linear-gradient(to right,#000,transparent);mask-image:linear-gradient(to right,#000,transparent)}.b{background:#fc9}.x{mix-blend-mode:multiply;background:#9fc}.t{transform:translate(8px,2px);opacity:.5;background:#eef}.r{overflow:hidden;border-radius:10px;border:1px solid #333}.d{border:2px solid #369;background:#eef}.z{position:relative;z-index:2;background:#fee}img{width:24px}",
        "<p class=\"o\">字だけのあわい段落。</p><p><img class=\"o\" src=\"img/a.png\" alt=\"図\"/></p><div class=\"o\"><p>あわい箱の字。</p><p><img src=\"img/b.png\" alt=\"図\"/></p></div><div class=\"o d\"><p>わくと地のあるあわい箱。</p></div><div class=\"o\"><p class=\"o\">あわい箱の中のあわい段落。</p></div><div class=\"g\"><p>はいいろにする箱の字。</p><p><img src=\"img/a.png\" alt=\"図\"/></p></div><p class=\"c\">まるくきる段落の字の列。</p><p class=\"m\">あわくなる段落の字の列。</p><div class=\"b\"><div class=\"x\"><p>地の上の重ねの字。</p></div></div><p class=\"t\">ずらしてあわい箱。</p><div class=\"o\"><p>ページの先まで続くあわい箱。吾輩は猫である。名前はまだ知らぬ。窓から海と船が見える朝であった。新しい本を開いて、ゆっくり読んだ。横に長い路を、一人で歩いて行く。</p></div><div class=\"r\"><p><img src=\"img/b.png\" alt=\"図\"/></p></div><div class=\"o\"><p class=\"z\">あわい箱の中の手前の字。</p></div>",
    )
}

/// `display: table`・`table-row`・`table-cell`・`table-caption`・`inline-table` の `div`。今はタグが
/// `table` の要素だけを表にする。
fn display_table() -> Book {
    boxed(
        "p{margin:0}div{margin:2px 0}.t{display:table}.i{display:inline-table}.r{display:table-row}.c{display:table-cell;border:1px solid #333;padding:2px}.h{display:table-caption}",
        "<div class=\"t\"><div class=\"h\">表の題</div><div class=\"r\"><div class=\"c\">左の列</div><div class=\"c\">右の列</div></div><div class=\"r\"><div class=\"c\">下の左</div><div class=\"c\">下の右</div></div></div><div class=\"t\"><div class=\"c\">行のない列一</div><div class=\"c\">行のない列二</div></div><p>前の字<span class=\"i\"><span class=\"c\">内の列</span></span>後の字。</p>",
    )
}

/// ラッパーの `break-inside`・`break-before`・`break-after` の `avoid`。今は段落の指定だけが効く。
fn avoid_wrapper() -> Book {
    boxed(
        "p{margin:0}.i{break-inside:avoid;border:1px solid #333}.a{break-after:avoid}.b{break-before:avoid}",
        "<p>吾輩は猫である。名前はまだ知らぬ。窓から海と船が見える朝であった。新しい本を開いて、ゆっくり読んだ。</p><p>横に長い路を歩く。</p><div class=\"i\"><p>割らない箱の一。窓から海と船が見える。</p><p>割らない箱の二。新しい本を開いた。</p></div><p>横に長い路を、一人で歩いて行く。吾輩は猫である。</p><div class=\"a\"><p>後ろと離さない箱。</p></div><p>後ろの段落。窓から海と船が見える朝であった。新しい本を開いて、ゆっくり読んだ。</p><div class=\"b\"><p>前と離さない箱。</p></div><p>後の段落。</p>",
    )
}

/// `content-visibility: hidden`・`visibility: hidden`／`collapse`・`display: none` の中身と、その後の文。
fn hidden_boxes() -> Book {
    boxed(
        "p{margin:0}div{margin:2px 0}table{border-collapse:collapse}td{border:1px solid #333;padding:2px}.c{content-visibility:hidden;border:1px solid #333}.h{visibility:hidden}.k{visibility:collapse}.n{display:none}",
        "<p>前の文。</p><div class=\"c\"><p>隠す中身の字。</p></div><p class=\"c\">段落の隠す中身。</p><div class=\"h\"><p>見えないが場ところを取る。</p></div><div class=\"k\"><p>たたむ箱の字。</p></div><table><tr><td>一行目</td></tr><tr class=\"k\"><td>たたむ行</td></tr><tr><td>三行目</td></tr></table><div class=\"n\"><p>出さない字。</p></div><p>後の文。</p>",
    )
}

/// 本文に直接書いた `svg`（行の中・塊）。置き場と代わりの文を見る。
fn written_svg() -> Book {
    let svg = |attrs: &str, content: &str| {
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 10 10\" width=\"1em\" height=\"1em\"{attrs}>{content}<circle cx=\"5\" cy=\"5\" r=\"4\"/></svg>"
        )
    };
    boxed(
        "p{margin:0}",
        &format!(
            "<p>行の中の{}絵と{}絵。</p><div>{}</div><p>後の文。</p>",
            svg(" aria-label=\"図\"", ""),
            svg("", "<title>絵</title>"),
            svg("", ""),
        ),
    )
}

/// 箱の組の本の一覧。
fn box_books() -> Vec<(&'static str, Book)> {
    vec![
        ("nested-1", nested_boxes()),
        ("nested-2", wrapper_boxes()),
        ("nested-3", wrapper_breaks()),
        ("nested-4", nested_lists()),
        ("body-1", body_box()),
        ("empty-1", empty_boxes()),
        ("inline-wrap-1", inline_wrapper()),
        ("float-1", image_float()),
        ("float-2", text_float()),
        ("multicol-1", columns_box()),
        ("multicol-2", adjacent_columns()),
        ("table-1", table_box()),
        ("table-2", adjacent_tables()),
        ("list-1", loose_list()),
        ("flex-grid-1", flex_grid()),
        ("break-1", page_breaks()),
        ("abs-1", positioned_box()),
        ("wm-1", writing_mode_box()),
        ("ruby-lang-1", ruby_lang()),
        ("ruby-head-1", ruby_head()),
        ("table-wrap-1", table_wrap()),
        ("contents-1", contents_box()),
        ("cell-valign-1", cell_valign()),
        ("cell-blocks-1", cell_blocks()),
        ("overflow-1", overflow_box()),
        ("inline-block-1", inline_block()),
        ("column-break-1", column_break()),
        ("background-layers-1", background_layers()),
        ("border-style-1", border_styles()),
        ("math-1", math_box()),
        ("effects-1", box_effects()),
        ("display-table-1", display_table()),
        ("avoid-wrap-1", avoid_wrapper()),
        ("hidden-1", hidden_boxes()),
        ("svg-1", written_svg()),
    ]
}

/// `line-height` を書かない本。
fn lh_none() -> Book {
    boxed(
        "p{margin:0}h2{margin:0;font-size:1.5em}.b{font-size:2em}td{border:1px solid #333}",
        "<h2>本のままの見出し</h2><p>朝の光で<span class=\"b\">大きい字</span>を見ていた。<ruby>車<rt>くるま</rt></ruby>は海から来た。</p><p style=\"-webkit-text-emphasis:dot\">港の船の音が町に寄る。</p><table><tr><td>朝</td><td>光と音</td></tr></table><p>新しい本を開いて、ゆっくり読んだ。横に長い路を、一人で歩いて行く。窓から海が見える朝であった。</p>",
    )
}

/// `body` の指定、切り上げの止まる見出し、大きさの混ざる行、長さと数の指定、`sup`。
fn lh_body(body: &str) -> Book {
    let css = format!(
        "body{{line-height:{body}}}p{{margin:0}}h1,h2,h3{{margin:0}}.b{{font-size:2em}}.px{{line-height:24px}}.n{{line-height:1.1}}sup{{line-height:0}}"
    );
    boxed(
        &css,
        "<h1>大見出し</h1><h2>中見出し</h2><h3>小見出し</h3><p>地の文に<big>大きな字</big>と<span class=\"b\">二倍の字</span>を入れる。</p><p class=\"px\">長さで書いた段落。<span class=\"b\">大きい字</span>の後も続く。</p><p class=\"n\">数で書いた段落。<span class=\"b\">大きい字</span>の後も続く。</p><p>注の号<sup>1</sup>のある段落。風は海から来て、港の船の音がゆっくりと町に寄る。新しい本を開いて、ゆっくり読んだ。</p><p>横に長い路を、一人で歩いて行く。窓から海が見える朝であった。</p>",
    )
}

/// 詰めた段落の、左右のルビと両側の圏点。ページの頭と終わりに来る。
fn lh_ruby() -> Book {
    boxed(
        "p{margin:0;line-height:1.2}.l ruby{ruby-position:under}.e{-webkit-text-emphasis:dot}.u{-webkit-text-emphasis:dot;text-emphasis-position:under}",
        "<p><ruby>朝<rt>あさ</rt></ruby>の<ruby>光<rt>ひかり</rt></ruby>が差し込み、本の上の紙を白く見せていた。</p><p class=\"l\"><ruby>車<rt>くるま</rt></ruby>は<ruby>海<rt>うみ</rt></ruby>から来て、港の船の音がゆっくりと町に寄る。</p><p><span class=\"e\">上の点</span>と<span class=\"u\">下の点</span>を置く段落。新しい本を開いて、ゆっくり読んだ。</p><p>横に長い路を、一人で歩いて行く。<ruby>窓<rt>まど</rt></ruby>から海が見える朝であった。名前はまだ知らぬ。</p><p><ruby>船<rt>ふね</rt></ruby>が出る。<span class=\"u\">下の点</span>がページの終わりに来る。</p>",
    )
}

/// 段組みの中の、高さの違う段落。ページをまたぐ長さにする。
fn lh_columns() -> Book {
    let pair = "<p class=\"a\">詰めた段落。吾輩は猫である。名前はまだ知らぬ。窓から海と船が見える朝であった。</p><p class=\"c\">空きのある段落。新しい本を開いて、ゆっくり読んだ。</p>";
    boxed(
        "p{margin:0}.m{column-count:2;column-gap:12px}.a{line-height:1}.c{line-height:3}",
        &format!(
            "<div class=\"m\">{}</div><p>段の後の段落。</p>",
            pair.repeat(4)
        ),
    )
}

/// 字より低い行の下線・縁取り・行内の式。
fn lh_tight() -> Book {
    boxed(
        "p{margin:0;line-height:0.5}.u{text-decoration:underline}.s{-webkit-text-stroke:1px #c00}",
        "<p><span class=\"u\">下線のある詰めた行。吾輩は猫である。</span></p><p class=\"s\">線のある詰めた行。名前はまだ知らぬ。</p><p>式<math xmlns=\"http://www.w3.org/1998/Math/MathML\"><mfrac><mi>a</mi><mi>b</mi></mfrac></math>のある行。窓から海と船が見える朝であった。新しい本を開いて、ゆっくり読んだ。</p>",
    )
}

/// 青空文庫の本文。注記の行内の `line-height: 0` を通る。
fn lh_aozora() -> Book {
    let text = "自作の本\n自作の著者\n\n朝の光《ひかり》が差し込み、本の上の紙を白く見せていた。\n［＃「大きな字」は２段階大きな文字］大きな字の行と、［＃「小さな字」は１段階小さな文字］小さな字の行。\n風は海から来て、港の船の音がゆっくりと町に寄る。\n新しい本を開いて、ゆっくり読んだ。\n";
    Book {
        epub: text.as_bytes().to_vec(),
        // 注記はページに出ないので、字体に要る字に数えない。
        text: "自作の本自作の著者朝の光ひかりが差し込み、本の上の紙を白く見せていた。大きな字の行と、小さな字の行。風は海から来て、港の船の音がゆっくりと町に寄る。新しい本を開いて、ゆっくり読んだ。".to_string(),
    }
}

/// `line_pitch` を指定しない設定と `Base` で組む本。
fn line_height_cases() -> Vec<Case> {
    let (h, v) = (Some(WritingMode::Horizontal), Some(WritingMode::Vertical));
    let case = |name: &str, book: Book, pitch, mode| Case {
        name: name.into(),
        set: "line-height",
        page: Some(BOX_PAGE),
        epub: book.epub,
        kind: LayoutKind::Pages,
        format: Format::Epub,
        pitch,
        mode,
    };
    let mut list = vec![
        case("h-lh-none", lh_none(), Pitch::Book, h),
        case("v-lh-none", lh_none(), Pitch::Book, v),
        case("h-lh-body", lh_body("1.6"), Pitch::Book, h),
        case("v-lh-ruby", lh_ruby(), Pitch::Book, v),
        case("h-lh-columns", lh_columns(), Pitch::Book, h),
        case("h-lh-base", lh_body("3"), Pitch::Base, h),
        case("h-lh-base-zero", lh_body("0"), Pitch::Base, h),
        case("v-lh-base", lh_ruby(), Pitch::Base, v),
        case("h-lh-tight", lh_tight(), Pitch::Book, h),
    ];
    list.push(Case {
        format: Format::Aozora,
        ..case("h-lh-aozora", lh_aozora(), Pitch::Book, h)
    });
    list
}

/// 基準に使う本の一覧（名前順ではなく、足した順）。
pub(crate) fn cases() -> Vec<Case> {
    let case = |name: &str, book: Book, kind, mode| Case {
        name: name.into(),
        set: "",
        page: None,
        epub: book.epub,
        kind,
        format: Format::Epub,
        pitch: Pitch::Fixed,
        mode,
    };
    let v = Some(WritingMode::Vertical);
    let h = Some(WritingMode::Horizontal);
    let mut list = vec![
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
            set: "",
            page: None,
            name: "fixed-layout".into(),
            epub: synthetic_fixed_epub(),
            kind: LayoutKind::Fixed,
            format: Format::Epub,
            pitch: Pitch::Fixed,
            mode: h,
        },
        Case {
            set: "",
            page: None,
            name: "scroll-flow".into(),
            epub: scroll_book(5).epub,
            kind: LayoutKind::Flow,
            format: Format::Epub,
            pitch: Pitch::Fixed,
            mode: h,
        },
        Case {
            set: "",
            page: None,
            name: "scroll-stacked".into(),
            epub: scroll_book(5).epub,
            kind: LayoutKind::Stacked,
            format: Format::Epub,
            pitch: Pitch::Fixed,
            mode: v,
        },
    ];
    for (name, book) in box_books() {
        for (prefix, mode) in [("h", h), ("v", v)] {
            list.push(Case {
                name: format!("{prefix}-{name}"),
                set: "boxes",
                page: Some(BOX_PAGE),
                epub: book.epub.clone(),
                kind: LayoutKind::Pages,
                format: Format::Epub,
                pitch: Pitch::Fixed,
                mode,
            });
        }
    }
    list.extend(line_height_cases());
    list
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
        lh_none(),
        lh_body("1.6"),
        lh_ruby(),
        lh_columns(),
        lh_tight(),
        lh_aozora(),
    ];
    for book in &books {
        set.extend(book.text.chars());
    }
    set.extend(scroll_book(5).text.chars());
    for (_, book) in box_books() {
        set.extend(book.text.chars());
    }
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

/// 数式: 行内、独立した行、番号の付いた式、表の欄の式、行に入らず本文の字で置く式。
fn math_box() -> Book {
    let math = |attrs: &str, inner: &str| {
        format!("<math xmlns=\"http://www.w3.org/1998/Math/MathML\"{attrs}>{inner}</math>")
    };
    let sum = "<mi>y</mi><mo>=</mo><mfrac><mn>1</mn><mn>2</mn></mfrac><mo>+</mo>\
               <msqrt><mi>x</mi></msqrt>";
    let numbered = "<mtable><mtr><mtd><mi>a</mi><mo>=</mo><mn>1</mn></mtd>\
                    <mtd><mtext>(1)</mtext></mtd></mtr></mtable>";
    let long = "<mn>1</mn><mo>+</mo>".repeat(120);
    boxed(
        "p{margin:0}table{border-collapse:collapse}td{border:1px solid #333;padding:2px}",
        &format!(
            "<p>本文の中の式{}は行の中に置く。</p><p>前の文。{}後の文。</p>{}\
             <table><tr><td>{}</td><td>表の文章が続く。</td></tr></table><p>長い式{}の後。</p>",
            math("", sum),
            math(" display=\"block\"", sum),
            math(" display=\"block\"", numbered),
            math("", sum),
            math("", &long),
        ),
    )
}
