// 合成の章の一覧。`tests/cfi_position_table.rs`（CFI の表）と `src/html_structure_tests.rs`
// （HTML の読みの出力）が `include!` で共有する。章を足したら、両方の基準のファイルを書き直す。
use std::fmt::Write as _;

pub struct Case {
    pub name: &'static str,
    pub body: String,
    /// CFI の数え方が、本文に足す字とずれている入力。往復の検査から外す。
    pub known_drift: bool,
    /// 寄る幅の検査を外す入力（セルの中にブロックがある表・数式）。
    pub wide_shift: bool,
    /// 今の動きが不具合だと分かっている入力の、今の値の説明。表に `note` の行として残し、
    /// 直したときに表が変わる行だと分かるようにする。
    pub note: &'static str,
}

fn case(name: &'static str, body: &str) -> Case {
    Case {
        name,
        body: body.to_string(),
        known_drift: false,
        wide_shift: false,
        note: "",
    }
}

/// 今の値が不具合だと分かっている入力。往復の検査は外し、表にだけ今の値を残す。
fn known(name: &'static str, note: &'static str, body: &str) -> Case {
    Case {
        known_drift: true,
        note,
        ..case(name, body)
    }
}

/// 往復の検査は通るが、今の値を変える予定がある入力。表に今の値の説明を残す。
fn noted(name: &'static str, note: &'static str, body: &str) -> Case {
    Case {
        note,
        ..case(name, body)
    }
}

/// `html` と `body` を含む文書全体の XHTML。`Book::from_html` を通さず、章にそのまま入れて読む。
pub struct RawCase {
    pub name: &'static str,
    pub xhtml: String,
    pub note: &'static str,
}

fn raw(name: &'static str, xhtml: &str) -> RawCase {
    RawCase {
        name,
        xhtml: xhtml.to_string(),
        note: "",
    }
}

fn raw_noted(name: &'static str, note: &'static str, xhtml: &str) -> RawCase {
    RawCase {
        note,
        ..raw(name, xhtml)
    }
}

/// 深さ `depth` のブロック（段落）と、その後ろの空の要素（`hr`）。
/// `html` と `body` が深さ 0 と 1 なので、`div` を `depth - 2` 個重ねる。
fn deep_block(depth: usize) -> String {
    let mut s = String::new();
    for _ in 0..depth.saturating_sub(2) {
        s.push_str("<div>");
    }
    s.push_str("<p>前<br/>後</p><hr/>");
    for _ in 0..depth.saturating_sub(2) {
        s.push_str("</div>");
    }
    s
}

/// 兄弟を `n` 個持つ `ul`。関係の一覧の上限（64）の境を見る。
fn siblings(n: usize) -> String {
    let mut s = String::from("<ul>");
    for i in 0..n {
        write!(s, "<li>{i}</li>").unwrap();
    }
    s.push_str("</ul><p>後</p>");
    s
}

/// 子孫を `n` 個持つ `div`。関係の一覧の上限（128）の境を見る。
fn descendants(n: usize) -> String {
    let mut s = String::from("<div>");
    for i in 0..n {
        write!(s, "<span>{i}</span>").unwrap();
    }
    s.push_str("</div><p>後</p>");
    s
}

fn drift(name: &'static str, body: &str) -> Case {
    Case {
        known_drift: true,
        note: "今の値: 位置を CFI にして戻すと、本文の位置から外れる",
        ..case(name, body)
    }
}

fn wide(name: &'static str, body: &str) -> Case {
    Case {
        wide_shift: true,
        ..case(name, body)
    }
}

fn nested(tag: &str, depth: usize, text_every: usize) -> String {
    let mut s = String::new();
    for i in 0..depth {
        write!(s, "<{tag}>").unwrap();
        if i % text_every == 0 {
            write!(s, "層{i}").unwrap();
        }
    }
    s.push('底');
    for _ in 0..depth {
        write!(s, "</{tag}>").unwrap();
    }
    s
}

/// `id` が `n` 番目の属性になる要素。属性の数の上限の違いが、`id` の読みに出るかを固める。
fn many_attrs(n: usize) -> String {
    let mut s = String::from("<p");
    for i in 1..n {
        write!(s, " a{i}=\"v\"").unwrap();
    }
    s.push_str(" id=\"last\">本文</p><p>次</p>");
    s
}

const UNCLOSED_SIBLING: &str =
    "今の値: 閉じない要素が親の兄弟になる。数えるための木を作り直すと変わる";

pub fn cases() -> Vec<Case> {
    vec![
        case("plain", "<h1>第一章</h1><p>彼は書いた。</p><p>海が見えた。</p>"),
        case("ids", r#"<h1 id="h">題</h1><p id="p1">本<span id="s1">文</span>です</p>"#),
        case("whitespace", "<div>\n  <p>一</p>\n  <p>二\n三</p>\n</div>\n<p>   </p><p>四</p>"),
        case("inline-space", "<p>あ<span> </span>い <b>う</b> え</p>"),
        case("entities", "<p>a&amp;b&lt;c&#x3042;&#12354;&nbsp;d</p>"),
        case("surrogate-pairs", "<p>前😀中😀😀後𠮷野家</p>"),
        case("comments", "<p>前<!-- 注釈 -->後<!--x-->ろ</p><!-- c --><p>次</p>"),
        case("br", "<p>一<br/>二<br />三</p><p><br/>先頭</p>"),
        case("img-svg", r#"<p>前<img src="a.png" alt="画"/>中<svg width="1" height="1"><rect/></svg>後</p>"#),
        case("hr", "<p>前</p><hr/><p>後</p><div>あ<hr/>い</div>"),
        case("lists", "<ul><li>一</li><li>二<ul><li>入れ子</li></ul></li></ul><ol><li>三</li></ol>"),
        case("dl", "<dl><dt>語</dt><dd>意味</dd><dt>語2</dt><dd>意味2</dd></dl>"),
        case("pre", "<pre>一行目\n  二行目\n\t三行目</pre><p>後</p>"),
        case("textarea-select", "<p>前<textarea>入力\n欄</textarea><select><option>甲</option><option>乙</option></select>後</p>"),
        case("ruby", "<p>彼は<ruby>漢字<rt>かんじ</rt></ruby>を<ruby>書<rp>(</rp><rt>か</rt><rp>)</rp></ruby>いた</p>"),
        case("ruby-nested", "<p><ruby>東<rt>とう</rt>京<rt>きょう</rt></ruby>と<ruby><ruby>漢<rt>かん</rt></ruby>字<rt>じ</rt></ruby></p>"),
        case("ruby-empty", "<p>前<ruby></ruby>後</p>"),
        wide(
            "math-alttext",
            r#"<p>式<math alttext="x+y"><mi>x</mi><mo>+</mo><mi>y</mi></math>後</p>"#,
        ),
        wide(
            "math-structure",
            "<p>前<math><mfrac><mi>a</mi><mi>b</mi></mfrac><msup><mi>x</mi><mn>2</mn></msup><msqrt><mi>z</mi></msqrt></math>後</p>",
        ),
        case(
            "table",
            "<table><tr><th>見出し</th><th>値</th></tr><tr><td>甲</td><td>乙</td></tr></table><p>後</p>",
        ),
        wide(
            "table-block-in-cell",
            "<table><tr><td><p>甲</p><p>乙</p></td><td>丙</td></tr></table><p>後</p>",
        ),
        case("namespaces", r#"<p xmlns:x="urn:x"><x:b>名</x:b>前<svg:g xmlns:svg="urn:s">空間</svg:g></p>"#),
        case("sections", "<section><h2>節</h2><p>一</p></section><section><p>二</p><aside><p>注</p></aside></section>"),
        case("blank-blocks", "<p></p><p>  </p><div></div><p>一</p><p> </p><p>二</p>"),
        case("loose-text", "前置き<p>段落</p>後ろ書き<span>行内</span>"),
        case("deep-40", &nested("div", 40, 3)),
        case("deep-inline-40", &nested("span", 40, 2)),
        case("deep-300", &nested("div", 300, 50)),
        case(
            "attrs",
            r#"<p class="a b" style="color:red" title='x' data-x=1 hidden>属性<a href="x.xhtml#a">リンク</a></p>"#,
        ),
        case("attrs-odd", r#"<p =x id="a">本文</p><p a=1 =2 id="b">次</p>"#),
        case("attrs-40", &many_attrs(40)),
        case("attrs-130", &many_attrs(130)),
        drift("q", "<p>前<q>引用<q>入れ子</q></q>後<q/>末</p><p><q>二段落</q></p>"),
        drift("wbr", "<p>あ<wbr/>い<wbr/><wbr/>う</p>"),
        drift("input", r#"<p>前<input type="text" value="値です"/>中<input placeholder="案内"/><input type="hidden" value="隠"/>後</p>"#),
        drift("pre-crlf", "<pre>一\r\n二\r\n三</pre><p>後</p>"),
        drift("crlf-text", "<p>一行目\r\n二行目\r\n三行目</p><p>後</p>"),
        drift("td-self-closing", "<table><tr><td>甲</td><td/><td>丙</td></tr></table><p>後</p>"),
        case("br-close-tag", "<p>一<br></br>二</p>"),
        case("br-in-rt", "<p><ruby>漢<rt>か<br/>ん</rt></ruby>字</p>"),
        case("cdata", "<p>前<![CDATA[a<b]]>後</p><p>次</p>"),
        case("attr-gt", r#"<p title="a>b">本文<span title="c>d">続</span>後</p>"#),
        drift("template", "<p>前<template><p>隠れた段落</p><span>字</span></template>後</p><p>次</p>"),
        drift(
            "epub-switch",
            r#"<p>前</p><epub:switch xmlns:epub="http://www.idpf.org/2007/ops"><epub:case required-namespace="http://www.w3.org/1998/Math/MathML"><p>数式の枝</p></epub:case><epub:default><p>既定の枝</p></epub:default></epub:switch><p>後</p>"#,
        ),
        drift(
            "mixed",
            r#"<h1 id="t">題</h1><p>前<q>引用</q>あ<wbr/>い<input value="値"/><br/>次</p><table><tr><td>甲</td><td/></tr></table><pre>x
y</pre><p>彼は<ruby>漢字<rt>かんじ</rt></ruby>後<template><p>隠</p></template>末</p>"#,
        ),
        // 深さ 254〜258 のブロックと、その中の空の要素。深さは 256 で平らにされる。
        case("depth-254", &deep_block(254)),
        case("depth-255", &deep_block(255)),
        case("depth-256", &deep_block(256)),
        case("depth-257", &deep_block(257)),
        case("depth-258", &deep_block(258)),
        // 関係の一覧の上限の境。
        case("siblings-64", &siblings(64)),
        case("siblings-65", &siblings(65)),
        case("descendants-128", &descendants(128)),
        case("descendants-129", &descendants(129)),
        // 経路に合成の行が要る形。
        known("q-twice-in-path", "今の値: 位置を CFI にして戻すと、本文の位置から外れる（入れ子の `q`）", "<p>前<q>外<q>内</q>外</q>後</p><q><q><p>段落</p></q></q>"),
        known("q-wraps-block", "今の値: 位置を CFI にして戻すと、本文の位置から外れる（ブロックを囲む `q`）", "<q><p>引用の段落</p></q><p>後</p>"),
        case("video-with-fallback", r#"<p>前<video src="a.mp4"><source src="b.webm"/>代替</video>後</p>"#),
        case("video-block", r#"<video controls><p>中の段落</p></video><p>後</p>"#),
        case("hr-close-tag", "<p>前</p></hr><p>後</p>"),
        case("hr-open-close", "<p>前</p><hr></hr><p>後</p>"),
        case("self-closing-blocks", "<div/>前<p/>中<h1/>見出し<section/>後"),
        case("self-closing-list", "<ul/><li>項目</li><p>後</p>"),
        known("second-body", "今の値: 位置を CFI にして戻すと、本文の位置から外れる（2 つ目の `body`）", "前<body>中<p>a</p></body>後"),
        case("body-with-attrs-inside", r#"<body class="x"><p>a</p></body><p>b</p>"#),
        case("html-inside-body", r#"<html class="inner"><p>a</p></html><p>b</p>"#),
        // 字句の癖: 属性値の `>`、コメント、閉じない引用符、`script`。
        case("attr-gt-and-comment", r#"<p title="a>b"><!-- c -->x</p>"#),
        case("comment-start-in-attr", r#"<p title="<!--">x</p>-->y"#),
        case("template-attr-gt", r#"<template><p title="a>b"></template>x<p>y</p>"#),
        case("unclosed-quote", r#"<p title="a>b</p><p>次</p>"#),
        case("unclosed-single-quote", "<p title='x>y</p>z<p>次</p>"),
        known("unclosed-quote-comment", "今の値: 位置を CFI にして戻すと、本文の位置から外れる（閉じない引用符の中のコメント）", r#"<p t="x>本文<!-- c -->続き"です>後</p><p>次</p>"#),
        noted("unclosed-quote-at-end", "今の値: 閉じない引用符が `</body>` を飲み、どの位置の CFI も章の根になる", r#"<p>前</p><p class=""#),
        case("script-comment-start", "<script>var a = \"<!--\";</script><p>x</p>"),
        case("script-with-lt", "<script>if (a < b) {}</script><p>後</p><p>末</p>"),
        // 章の字が消えないこと: 字の `<`、閉じない CDATA、引用符の中の `<`。
        case("lone-lt", "<p>a < b</p><p>1<2 <漢></p>"),
        noted("lone-lt-tail", UNCLOSED_SIBLING, "<p>前</p><p>a < b"),
        noted(
            "unclosed-cdata",
            UNCLOSED_SIBLING,
            "<p><![CDATA[abc</p><p>次</p>",
        ),
        case("attr-lt-gt", r#"<p title="a<b>c">本文</p>"#),
        noted("br-blank-close-tag", "今の値: `</br>` の改行が CFI の木に無く、後ろの字が 1 字ずれる", "<p>一<br>\n </br>二</br>三</p>"),
        case("style-block", "<style>p { color: red }</style><p>本文</p>"),
        // `tag_attr` の癖。
        case("attr-data-id", r#"<p data-id="x" id="real">a</p><p data-id="y">b</p>"#),
        case("attr-uppercase", r#"<p ID="UP" CLASS="K">a</p>"#),
        case("attr-spaces-around-eq", r#"<p id = "sp" class = 'c'>a</p>"#),
        case("attr-unquoted", "<p id=unq class=k>a</p>"),
        case("attr-single-quoted", "<p id='single'>a</p><a href = \"x.xhtml#y\">リンク</a>"),
        // 閉じ忘れと食い違う閉じ。
        case("close-mismatch-div-p", "<div><p>a</div>b"),
        case("close-mismatch-inline", "<b><i>x</b>y</i>z"),
        case("implied-p", "<p>a<p>b<p>c"),
        case("implied-li", "<ul><li>a<li>b</ul>後"),
        case("stray-close", "</div>a</span>b"),
        case("close-p-in-span", "<span>a</p>b</span>"),
        // 本文と CFI の食い違いが出る欠片。
        case("ruby-rtc", "<p><ruby>漢<rb>x</rb><rt>か</rt><rtc><rt>ん</rt></rtc></ruby>後</p>"),
        known("rt-outside-ruby", "今の値: 位置を CFI にして戻すと、本文の位置から外れる（`ruby` の外の `rt`）", "<p>前<rt>読み</rt>後</p>"),
        known("em-space", "今の値: 位置を CFI にして戻すと、本文の位置から外れる（U+2003）", "<p>前\u{2003}後</p><p>\u{2003}\u{2003}</p>"),
        case("math-empty", "<p>前<math></math>後</p>"),
        known("math-annotation", "今の値: 位置を CFI にして戻すと、本文の位置から外れる（`annotation` のある式）", r#"<p>前<math><semantics><mi>x</mi><annotation encoding="TeX">x^2</annotation></semantics></math>後</p>"#),
    ]
}

/// 文書全体の章。XML 宣言・DOCTYPE・`html` と `body` の属性・`head` の中身・`</body>` の後ろ・`html` と `body` のない章を見る。
pub fn raw_cases() -> Vec<RawCase> {
    let shell = |head: &str, body: &str| {
        format!("<html xmlns=\"http://www.w3.org/1999/xhtml\">{head}{body}</html>")
    };
    vec![
        raw("raw-plain", &shell("<head><title>t</title></head>", "<body><p>本文</p></body>")),
        raw(
            "raw-xml-decl",
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>t</title></head><body><p>本文</p></body></html>",
        ),
        raw(
            "raw-doctype",
            "<!DOCTYPE html PUBLIC \"-//W3C//DTD XHTML 1.1//EN\" \"http://www.w3.org/TR/xhtml11/DTD/xhtml11.dtd\"><html><head><title>t</title></head><body><p>本文</p></body></html>",
        ),
        raw_noted(
            "raw-doctype-subset",
            "今の値: DOCTYPE の内部サブセットの終わり ` ]>` が本文に出る",
            "<!DOCTYPE html [ <!ENTITY x \"y\"> ]><html><head><title>t</title></head><body><p>本文</p></body></html>",
        ),
        raw(
            "raw-html-body-attrs",
            "<html xmlns=\"http://www.w3.org/1999/xhtml\" xml:lang=\"ja\" lang=\"ja\" class=\"h\" id=\"root\"><head><title>t</title></head><body class=\"b\" id=\"top\" epub:type=\"bodymatter\"><p>本文</p></body></html>",
        ),
        raw(
            "raw-head-content",
            &shell(
                "<head><meta charset=\"utf-8\"/><link rel=\"stylesheet\" href=\"a.css\"/><style>p { color: red }</style><title>題</title><script>var a = 1;</script></head>",
                "<body><p>本文</p></body>",
            ),
        ),
        raw("raw-no-head", "<html><body><p>本文</p></body></html>"),
        // 根の要素が閉じないまま章が終わる形。最後のタグの後ろの字も本文にする。
        raw("raw-cut-off", "<html><head><title>t</title></head><body><p>a</p>後"),
        raw("raw-cut-off-fragment", "<p>abc"),
        raw_noted(
            "raw-after-body",
            "今の値: `</body>` の後ろの要素と文字も、本文に入る",
            "<html><head><title>t</title></head><body><p>a</p></body><p>後ろ</p>tail</html>",
        ),
        raw_noted(
            "raw-before-body",
            "今の値: `<body>` の前の要素も、本文に入る",
            "<html><head><title>t</title></head><span>前</span><body><p>a</p></body></html>",
        ),
        raw("raw-second-body", "<html><body><p>a</p></body><body><p>b</p></body></html>"),
        raw("raw-uppercase", "<HTML><BODY><P>a</P></BODY></HTML>"),
        raw("raw-no-shell-text", "abc"),
        raw_noted(
            "raw-no-shell-tail",
            "今の値: `html` の無い章では、最初の要素の外の字を CFI で指せない",
            "<p>a</p>tail",
        ),
        raw_noted(
            "raw-no-shell-paragraphs",
            "今の値: `html` の無い章では、最初の要素の外の字を CFI で指せない",
            "<p>a</p><p>b</p>",
        ),
        raw("raw-script-lt", "<html><body><script>if (a < b) {}</script><p>後</p></body></html>"),
        raw("raw-script-cdata", "<html><body><script><![CDATA[a</script>]]></script><p>後</p></body></html>"),
        raw("raw-cdata", "<html><body><p>前<![CDATA[a<b]]>後</p></body></html>"),
        raw("raw-comment-in-head", "<html><head><!-- c --><title>t</title></head><body><p>a</p></body></html>"),
        raw("raw-epub-namespace", "<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\"><body><section epub:type=\"chapter\" id=\"c1\"><p>本文</p></section></body></html>"),
    ]
}
