#!/usr/bin/env python3
"""Generate a sample vertical-writing EPUB with self-written text only.

No third-party works are included; every sentence below was written for
this PoC. Usage: make_sample_epub.py [out.epub]
"""
import sys
import zipfile

OUT = sys.argv[1] if len(sys.argv) > 1 else "sample.epub"

CONTAINER = """<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>
"""

OPF = """<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" unique-identifier="bookid" version="3.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="bookid">urn:uuid:hayate-native-poc-sample</dc:identifier>
    <dc:title>縦書き組版の試作</dc:title>
    <dc:creator>はな</dc:creator>
    <dc:language>ja</dc:language>
    <dc:publisher>自家出版</dc:publisher>
    <dc:description>縦書き組版の確認用サンプル。</dc:description>
    <meta property="dcterms:modified">2026-12-08T00:00:00Z</meta>
  </metadata>
  <manifest>
    <item id="chap1" href="chap1.xhtml" media-type="application/xhtml+xml"/>
    <item id="chap2" href="chap2.xhtml" media-type="application/xhtml+xml"/>
    <item id="chap3" href="chap3.xhtml" media-type="application/xhtml+xml"/>
    <item id="chap4" href="chap4.xhtml" media-type="application/xhtml+xml"/>
    <item id="chap5" href="chap5.xhtml" media-type="application/xhtml+xml"/>
    <item id="style" href="style.css" media-type="text/css"/>
    <item id="img1" href="img/mountain.png" media-type="image/png" properties="cover-image"/>
    <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
    <item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>
    <item id="font1" href="fonts/sample-sans.ttf" media-type="font/ttf"/>
    <item id="font1b" href="fonts/sample-sans-bold.ttf" media-type="font/ttf"/>
    <item id="font1i" href="fonts/sample-sans-italic.ttf" media-type="font/ttf"/>
    <item id="font1bi" href="fonts/sample-sans-bolditalic.ttf" media-type="font/ttf"/>
    <item id="font2" href="fonts/sample-serif.woff" media-type="font/woff"/>
    <item id="font3" href="fonts/sample-serif.woff2" media-type="font/woff2"/>
    <item id="img2" href="img/badge.svg" media-type="image/svg+xml"/>
  </manifest>
  <spine page-progression-direction="rtl" toc="ncx">
    <itemref idref="chap1"/>
    <itemref idref="chap2"/>
    <itemref idref="chap3"/>
    <itemref idref="chap4"/>
    <itemref idref="chap5"/>
  </spine>
</package>
"""

CSS = """html {
  writing-mode: vertical-rl;
  -epub-writing-mode: vertical-rl;
}
body { font-family: serif; line-height: 1.8; }
h1 { font-size: 1.6em; }
p { text-indent: 1em; }
.lead { text-indent: 2em; }
.small { font-size: 0.8em; }
.tcy { text-combine-upright: all; }
.center { text-align: center; text-indent: 0; }
.end { text-align: end; text-indent: 0; }
.justify { text-align: justify; }
div.note { color: #555555; font-size: 0.85em; }
div.note p { text-indent: 0; }
.note .strong { color: #b03030; font-weight: bold; }
@font-face {
  font-family: "SampleSans";
  src: url("fonts/sample-sans.ttf");
}
@font-face {
  font-family: "SampleSans";
  src: url("fonts/sample-sans-bold.ttf");
  font-weight: bold;
}
@font-face {
  font-family: "SampleSans";
  src: url("fonts/sample-sans-italic.ttf");
  font-style: italic;
}
@font-face {
  font-family: "SampleSans";
  src: url("fonts/sample-sans-bolditalic.ttf");
  font-weight: bold;
  font-style: italic;
}
.latin { font-family: "SampleSans", sans-serif; text-indent: 0; }
@font-face {
  font-family: "SampleSerifWoff";
  src: url("fonts/sample-serif.woff");
}
.woff { font-family: "SampleSerifWoff", serif; text-indent: 0; }
@font-face {
  font-family: "SampleSerifWoff2";
  src: url("fonts/sample-serif.woff2");
}
.woff2 { font-family: "SampleSerifWoff2", serif; text-indent: 0; }
.emph { text-emphasis: filled sesame; -webkit-text-emphasis: filled sesame; }
.float-r { float: right; width: 300px; }
.float-l { float: left; width: 260px; }
.float-badge { float: right; width: 240px; }
.clear { clear: both; }
.cols { column-count: 2; column-gap: 48px; }
.svg-img { width: 340px; }
blockquote { color: #444444; font-size: 0.92em; background-color: #f5f0e6; border: 2px solid #b58900; }
.u { text-decoration: underline; }
.o { text-decoration: overline; }
.bg { background-color: #fff3b0; }
table { font-size: 0.85em; }
th, td { border: 1px solid #999999; padding: 6px; }
th { background-color: #eeeeee; }
.footnote { font-size: 0.8em; color: #555555; }
.flex-row { display: flex; flex-direction: row; gap: 24px; justify-content: space-between; }
.flex-row p { background-color: #e8f0e8; border: 2px solid #4a7a4a; border-radius: 18px; text-indent: 0; padding: 0.6em; }
.flex-col { display: flex; flex-direction: column; gap: 16px; }
.flex-col p { background-color: #f0e8f5; text-indent: 0; }
.grid { display: grid; grid-template-columns: 1fr 2fr 1fr; gap: 20px; }
.grid p { background-color: #fdf3e0; border: 2px solid #b58900; text-indent: 0; padding: 0.6em; }
.grid .wide { grid-column: span 2; background-color: #e0f0fd; }
.hbox { writing-mode: horizontal-tb; background-color: #eef4fb; border: 2px solid #268bd2; border-radius: 16px; padding: 0.7em; }
.hbox p { text-indent: 0; }
.smallcaps { font-variant: small-caps; }
.wavy { text-decoration: underline; text-decoration-style: wavy; text-decoration-color: #c03030; }
.dashed { text-decoration: underline; text-decoration-style: dashed; }
.hidden-space { visibility: hidden; }
@media (max-width: 600px) { .media-check { color: #ff0000; } }
@media (min-width: 600px) { .media-check { color: #206020; } }
@supports (display: grid) { .supports-check { color: #206020; } }
@supports (display: made-up-value) { .supports-check { color: #ff0000; } }
.cover-img { width: 320px; height: 320px; object-fit: cover; }
.contain-img { width: 320px; height: 320px; object-fit: contain; background-color: #eeeeee; }
/* --- Chapter 5: CSS coverage checks (self-written) --- */
:root { --accent: #b03060; --pad: calc(0.4em + 6px); }
.sel-demo p:first-child { color: #206020; }
.sel-demo p:last-child { color: #b03060; }
.sel-demo p:nth-child(2) { background-color: #fff3b0; }
.sel-demo p[data-kind="note"] { border-left: 6px solid var(--accent); padding-left: var(--pad); }
.sel-demo p + p { text-indent: 0; }
.sel-demo p ~ p { font-size: 0.95em; }
.sel-demo p:not(.keep) { letter-spacing: 0.02em; }
.grad { background: linear-gradient(135deg, #f6d365, #fda085); padding: 0.8em; border-radius: 20px; box-shadow: 8px 10px 18px rgba(0,0,0,0.35); text-indent: 0; }
.grad2 { background: radial-gradient(circle at 30% 30%, #a8e063, #56ab2f); padding: 0.8em; border-radius: 20px; text-indent: 0; color: white; text-shadow: 2px 2px 4px rgba(0,0,0,0.6); }
.conic { background: conic-gradient(from 45deg, #ff9a9e, #fecfef, #a18cd1, #ff9a9e); padding: 0.8em; text-indent: 0; }
.shadow-box { background-color: #ffffff; border: 2px solid #888; padding: 0.8em; box-shadow: inset 0 0 24px rgba(38,139,210,0.55), 6px 6px 0 #268bd2; text-indent: 0; }
.rel { position: relative; left: 30px; top: 12px; background-color: #e0f0fd; padding: 0.5em; text-indent: 0; }
.rot { transform: rotate(-4deg); background-color: #fdf3e0; border: 2px dashed #b58900; padding: 0.6em; text-indent: 0; }
.scaled { transform: scale(0.92) translate(20px, 0); background-color: #e8f0e8; padding: 0.6em; text-indent: 0; }
.clip-demo { clip-path: polygon(0 0, 100% 8%, 92% 100%, 4% 92%); background-color: #f0e8f5; padding: 1em; text-indent: 0; }
.filter-demo { filter: sepia(0.7) contrast(1.1); background-color: #fdf3e0; padding: 0.6em; text-indent: 0; }
.blur-demo { filter: blur(2px); text-indent: 0; }
.outline-demo { outline: 4px solid var(--accent); outline-offset: 8px; padding: 0.6em; text-indent: 0; }
.counter-demo { counter-reset: item; }
.counter-demo p { counter-increment: item; text-indent: 0; }
.counter-demo p::before { content: "第" counter(item) "項　"; color: var(--accent); font-weight: bold; }
.attr-demo::after { content: "（" attr(data-note) "）"; color: #666; font-size: 0.85em; }
.first-letter::first-letter { font-size: 1.8em; color: var(--accent); font-weight: bold; }
.first-line::first-line { color: #206020; font-weight: bold; }
q { quotes: "「" "」" "『" "』"; }
.calc-demo { width: calc(100% - 120px); padding: min(1em, 30px); background-color: color-mix(in srgb, #268bd2 30%, white); text-indent: 0; box-sizing: border-box; }
.color-demo { color: oklch(0.55 0.18 20); text-indent: 0; }
.color-demo2 { color: hsl(210 80% 40%); background-color: hwb(45 20% 10%); padding: 0.4em; text-indent: 0; }
.areas { display: grid; grid-template-areas: "head head" "side main"; gap: 16px; }
.areas p { padding: 0.5em; text-indent: 0; border: 2px solid #4a7a4a; background-color: #e8f0e8; }
.areas .a-head { grid-area: head; }
.areas .a-side { grid-area: side; }
.areas .a-main { grid-area: main; }
@counter-style circled { system: cyclic; symbols: "①" "②" "③" "④" "⑤"; suffix: " "; }
ol.circled { list-style-type: circled; }
.abs-wrap { position: relative; }
.abs-box { position: absolute; top: 10px; right: 10px; width: 300px; background-color: rgba(176,48,96,0.88); color: white; padding: 0.6em; text-indent: 0; border-radius: 14px; }
.ellipsis { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; text-indent: 0; }

"""

CHAP1 = """<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
<head><title>第一章</title><link rel="stylesheet" href="style.css"/></head>
<body>
<h1>第一章　はじまりの朝</h1>
<p>朝の光が<ruby>窓辺<rt>まどべ</rt></ruby>に差し込むころ、<ruby>彼女<rt>かのじょ</rt></ruby>はまだ眠っていた。遠くで鳥の声がする。今日は長い旅の始まりの日だ。</p>
<p>「おはよう」と<ruby>声<rt>こえ</rt></ruby>をかけても、返事はない。布団の中から小さな寝息だけが聞こえてくる。やれやれ、と<ruby>彼<rt>かれ</rt></ruby>は苦笑いした。</p>
<p>台所では湯が沸いている。コーヒーの香りが部屋いっぱいに広がって、ようやく<ruby>彼女<rt>かのじょ</rt></ruby>が目を覚ました。「もう朝？　本当！」と眠そうに言う。</p>
<p>支度は昨日のうちに済ませてある。鞄の中には地図と水筒、それに小さな<ruby>懐中電灯<rt>かいちゅうでんとう</rt></ruby>。忘れ物はないはずだった。</p>
<p>これは<span class="emph">圏点の確認</span>で、こちらは割注<span class="warichu">（二行に割って入る注釈の例）</span>の確認だ。</p>
<p>駅までの道は、まだ人通りが少ない。先の<a href="chap2.xhtml#sea">海の場面</a>と、<a href="https://example.com/">外部のページ</a>へのリンク確認用だ。商店街のシャッターが一枚、また一枚と開いていく。パン屋の前を通ると、焼きたての匂いがした。</p>
</body>
</html>
"""

CHAP2 = """<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
<head><title>第二章</title><link rel="stylesheet" href="style.css"/></head>
<body>
<h1>第二章　列車の窓から</h1>
<p>列車はゆっくりと速度を上げた。窓の外では、田んぼと小さな集落が交互に現れては消えていく。空は高く、雲は薄かった。</p>
<p>「あの山、名前なんていうんだろう」彼女が指を差す。地図を広げて確かめると、<ruby>霧島山<rt>きりしまやま</rt></ruby>と書いてあった。標高は千七百メートルほどだという。</p>
<p class="lead">出発は12月8日の朝7時、到着は21時29分、<span class="tcy">AB</span>ホームの予定だった。2026年の冬は、例年より少し暖かい。</p>
<p><img src="img/mountain.png" alt="山と太陽の絵"/></p>
<p><img class="float-r" src="img/mountain.png" alt="山の絵（回り込み）"/>回り込みの確認用の段落だ。画像の横に本文が流れて、画像の下まで来たら通常の列の長さに戻るはずだ。列車は海岸沿いを走り続け、窓の外では波が寄せては返していた。彼女は文庫本を開いたまま、しばらく海を眺めていた。やがて列車はトンネルに入り、窓は暗くなった。</p>
<p><img class="float-r" src="img/mountain.png" alt="山の絵（回り込み1）"/><img class="float-badge" src="img/badge.svg" alt="バッジの絵（回り込み2）"/>二つの画像が続く段落だ。最初の画像の列ではその下に本文が流れ、次の画像は重ならない列に置かれて、やはりその下に本文が続くはずだ。列車はトンネルを抜けて、明るい海辺へ戻ってきた。彼女は窓に額を寄せて、遠くの船を数えている。</p>
<p class="clear">ここはclearの確認用の段落で、回り込み画像の列を過ぎてから始まるはずだ。</p>
<p id="sea">昼過ぎには海が見えた。水平線の向こうに、島影がかすんでいる。潮の香りが、開いた窓から流れ込んできた。</p>
<p class="small">（この段落は小さい文字の確認用だ）</p>
<p>旅はまだ始まったばかりだ。この先に何が待っているのか、誰にも分からない。けれど、それでいいのだと彼は思った。</p>
<p class="center">＊　＊　＊</p>
<p class="justify">両端揃えの確認用の段落だ。列の終わりまで文字が均等に広がって、次の列へと続いていく。禁則処理とぶつからない範囲で、行の長さが揃うはずだ。もう少し長く書いて、二列にまたがらせる。</p>
<div class="note"><p>注釈の段落は子孫セレクタで色と大きさが変わる。<span class="strong">大事なところ</span>は赤く太くなる。</p></div>
<p><img class="svg-img" src="img/badge.svg" alt="SVGの絵"/></p>
<p class="latin">Embedded font check: SampleSans 1234567890</p>
<p class="latin">Faces: regular, <b>bold face</b>, <i>italic face</i>, <b><i>bold italic</i></b> end.</p>
<p class="woff">WOFF font check: SampleSerif 1234567890</p>
<p class="woff2">WOFF2 font check: SampleSerif 1234567890</p>
<p class="latin justify">The harbour town woke before dawn, and the market voices carried across the quiet water while the fishing boats slipped out with the tide toward the island. Gulls circled above the pier, and the smell of grilled fish drifted through the narrow lanes of the old town.</p>
<p class="latin justify">Hyphenation check: international conservative typesetting organisations considered the extraordinarily complicated question of whether hyphenation improves justification in narrow columns.</p>
<p>記号と絵文字の確認だ。★☆♪♨☀☁☂⚓🚢🐱😀🎉①②③㊿〒§¶†‡※→←↑↓</p>
<p class="end">（第二章おわり）</p>
</body>
</html>
"""

CHAP3 = """<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<head><title>第三章</title><link rel="stylesheet" href="style.css"/></head>
<body>
<h1>第三章　港町にて</h1>
<h2>朝市</h2>
<p>港に着いたのは、まだ薄暗いうちだった。市場では魚の競りが始まっていて、威勢のいい声が飛び交っている<a epub:type="noteref" href="#fn1">※1</a>。</p>
<h3>買い物リスト</h3>
<ul>
<li>干物（あじ）</li>
<li>海苔と昆布</li>
<li>みかん一袋</li>
</ul>
<ol>
<li>宿に荷物を置く</li>
<li>灯台まで歩く</li>
<li>夕方の船に乗る</li>
</ol>
<blockquote><p>海の近くに住む人は、天気の変わり目を匂いで知るという。祖母の言葉を思い出した。</p></blockquote>
<table>
<tr><th>時刻</th><th>行き先</th><th>備考</th></tr>
<tr><td>7時30分</td><td>島行き</td><td>欠航のこともある</td></tr>
<tr><td>17時5分</td><td>本土行き</td><td>最終便</td></tr>
</table>
<table>
<tr><th colspan="2">船の便</th><th>備考</th></tr>
<tr><td rowspan="2">島行き</td><td>7時30分</td><td>朝の便</td></tr>
<tr><td>17時5分</td><td>夕方の便</td></tr>
</table>
<p><img src="img/mountain.png" alt="山の絵"/></p>
<p><img class="svg-img" src="img/badge.svg" alt="SVGの絵"/></p>
<p><svg class="svg-img" xmlns="http://www.w3.org/2000/svg" width="340" height="160" viewBox="0 0 340 160"><rect x="4" y="4" width="332" height="152" rx="14" fill="#eef4fb" stroke="#268bd2" stroke-width="5"/><text x="170" y="92" font-size="44" text-anchor="middle" fill="#1a4a6b">港の看板</text><svg x="250" y="100" width="70" height="44" viewBox="0 0 70 44"><circle cx="20" cy="22" r="16" fill="#cb4b16"/><text x="48" y="30" font-size="20" text-anchor="middle" fill="#333333">内</text></svg></svg></p>
<p>装飾の確認だ。<span class="u">右の傍線</span>と<span class="o">左の傍線</span>と<span class="bg">背景色の部分</span>と<u>u要素</u>がある。</p>
<blockquote><p>海の近くに住む人は、天気の変わり目を匂いで知るという。祖母の言葉を思い出した。港の朝は早く、市場の声は暗いうちから響いている。船は潮の満ち引きに合わせて出入りし、人々はその時刻を体で覚えている。長い引用がページをまたいでも、背景と枠線が続くことの確認用だ。海の近くに住む人は、天気の変わり目を匂いで知るという。祖母の言葉を思い出した。港の朝は早く、市場の声は暗いうちから響いている。船は潮の満ち引きに合わせて出入りし、人々はその時刻を体で覚えている。長い引用がページをまたいでも、背景と枠線が続くことの確認用だ。海の近くに住む人は、天気の変わり目を匂いで知るという。祖母の言葉を思い出した。港の朝は早く、市場の声は暗いうちから響いている。船は潮の満ち引きに合わせて出入りし、人々はその時刻を体で覚えている。長い引用がページをまたいでも、背景と枠線が続くことの確認用だ。</p></blockquote>
<p><img class="float-r" src="img/mountain.png" alt="山の絵（段組みへの回り込み）"/></p>
<div class="cols"><p>段組みの確認用の文章だ。港町の路地を歩く場面を重ねていく。猫が塀の上で昼寝をしていた。洗濯物が風に揺れ、どこかで味噌汁の匂いがした。彼女は地図を閉じて、気の向くままに歩くことにした。</p><p>二つ目の段落も同じ段組みの中を流れる。港町の路地を歩く場面を重ねていく。猫が塀の上で昼寝をしていた。洗濯物が風に揺れ、どこかで味噌汁の匂いがした。</p><p class="center">＊　段組みの中の中央揃え　＊</p><p>三つ目の段落だ。彼女は地図を閉じて、気の向くままに歩くことにした。段組みの確認用の文章だ。港町の路地を歩く場面を重ねていく。猫が塀の上で昼寝をしていた。</p></div>
<aside epub:type="footnote" id="fn1"><p class="footnote">※1　競りの声は独特の節回しで、慣れないと何を言っているか分からない。</p></aside>
<p>数式の確認だ。<math xmlns="http://www.w3.org/1998/Math/MathML"><mfrac><mi>a</mi><mi>b</mi></mfrac><mo>+</mo><msup><mi>x</mi><mn>2</mn></msup><mo>+</mo><msqrt><mi>y</mi><mo>+</mo><mn>1</mn></msqrt><mo>+</mo><msubsup><mi>z</mi><mn>0</mn><mi>n</mi></msubsup></math>と続く。</p>
<p>行列と和の確認だ。<math xmlns="http://www.w3.org/1998/Math/MathML"><mo>(</mo><mtable><mtr><mtd><mn>1</mn></mtd><mtd><mn>2</mn></mtd></mtr><mtr><mtd><mn>3</mn></mtd><mtd><mn>4</mn></mtd></mtr></mtable><mo>)</mo><mo>+</mo><munderover><mo>∑</mo><mrow><mi>i</mi><mo>=</mo><mn>1</mn></mrow><mi>n</mi></munderover><msub><mi>a</mi><mi>i</mi></msub></math>と続く。</p>
<p>灯台の明かりは、霧の日でも届くという<a epub:type="noteref" href="#fn2">※2</a>。</p>
<aside epub:type="footnote" id="fn2"><p class="footnote">※2　霧笛も合わせて鳴らす決まりになっている。</p></aside>
""" + "".join(
    f"<p>長い章の確認用に、港町の路地を歩く場面を重ねていく。{i}つ目の路地では、猫が塀の上で昼寝をしていた。洗濯物が風に揺れ、どこかで味噌汁の匂いがした。彼女は地図を閉じて、気の向くままに歩くことにした。</p>\n"
    for i in range(1, 13)
) + """</body>
</html>
"""


CHAP4 = """<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
<head><title>第四章</title><link rel="stylesheet" href="style.css"/></head>
<body>
<h1>第四章　レイアウトの確認</h1>
<p>flexの横並び（縦書きでは上から下へ）の確認だ。</p>
<div class="flex-row"><p>一つ目の箱。短い文。</p><p>二つ目の箱。少し長く書いて、箱の中で列が折り返すか確かめる。</p><p>三つ目の箱。</p></div>
<p>flexの縦積みの確認だ。</p>
<div class="flex-col"><p>積み重ねの一つ目。</p><p>積み重ねの二つ目。</p></div>
<p>gridの確認だ。</p>
<div class="grid"><p>左のセル</p><p>中央の広いセル。文章を長くして折り返しを見る。</p><p>右のセル</p><p class="wide">二列にまたがるセル</p><p>最後のセル</p></div>
<p>横書きボックスの確認だ。</p>
<div class="hbox"><p>Horizontal box inside vertical text. This paragraph reads left to right.</p><p>二段落目も横書きで続く。</p></div>
<p>装飾の確認だ。<span class="wavy">波線の下線</span>と<span class="dashed">破線の下線</span>と<span class="smallcaps">Small Caps Text</span>がある。</p>
<p>見えない文字の確認だ。ここに<span class="hidden-space">隠れた文字</span>があって、場所だけ残る。</p>
<p class="media-check">メディアクエリの確認文（緑なら正しい）。</p>
<p class="supports-check">supportsの確認文（緑なら正しい）。</p>
<p><img class="cover-img" src="img/mountain.png" alt="coverで切り抜く山の絵"/></p>
<p><img class="contain-img" src="img/mountain.png" alt="containで収める山の絵"/></p>
<p>数式の列揃えの確認だ。<math xmlns="http://www.w3.org/1998/Math/MathML"><mo>(</mo><mtable columnalign="right center left"><mtr><mtd><mn>1</mn></mtd><mtd><mi>x</mi></mtd><mtd><mn>100</mn></mtd></mtr><mtr><mtd><mn>200</mn></mtd><mtd><mi>y</mi></mtd><mtd><mn>3</mn></mtd></mtr></mtable><mo>)</mo></math>と続く。</p>
<p>伸縮する括弧の確認だ。<math xmlns="http://www.w3.org/1998/Math/MathML"><mo>{</mo><mtable><mtr><mtd><mi>a</mi></mtd></mtr><mtr><mtd><mi>b</mi></mtd></mtr><mtr><mtd><mi>c</mi></mtd></mtr><mtr><mtd><mi>d</mi></mtd></mtr></mtable><mo>|</mo><mfrac><mi>x</mi><mi>y</mi></mfrac><mo>}</mo></math>と続く。</p>
</body>
</html>
"""


CHAP5 = """<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
<head><title>第五章</title><link rel="stylesheet" href="style.css"/></head>
<body>
<h1>第五章　CSSの確認</h1>
<div class="sel-demo">
<p>セレクタ確認の一つ目（緑のはず）。</p>
<p>二つ目は背景が黄色のはず。</p>
<p data-kind="note">属性セレクタで左に線が付くはずの注記。</p>
<p class="keep">最後は赤いはず。</p>
</div>
<p class="grad">線形グラデーションと影の箱。文字は枠から離れているはずだ。</p>
<p class="grad2">放射グラデーションと文字の影。</p>
<p class="conic">円錐グラデーションの箱。</p>
<p class="shadow-box">内側の影とずれた影の箱。</p>
<p class="rel">相対配置で少しずれた段落。</p>
<p class="rot">回転した箱。枠も一緒に傾くはずだ。</p>
<p class="scaled">縮小と移動の変形をした箱。</p>
<p class="clip-demo">クリップパスで角を落とした箱。</p>
<p class="filter-demo">セピアのフィルタがかかった箱。</p>
<p class="blur-demo">ぼかしのフィルタがかかった文。</p>
<p class="outline-demo">アウトラインの付いた箱。</p>
<div class="counter-demo">
<p>カウンタ確認の項目。</p>
<p>カウンタ確認の項目。</p>
<p>カウンタ確認の項目。</p>
</div>
<p class="attr-demo" data-note="属性の注記">attr()の確認文。</p>
<p class="first-letter">最初の文字だけ大きく赤くなるはずの段落だ。続く文章は通常の大きさで流れる。</p>
<p class="first-line">最初の一列だけ緑で太くなるはずの段落だ。列が折り返した後も、通常の色に戻っているか確かめるために長く書く。</p>
<p>引用の確認だ。<q>外側の引用の中に<q>内側の引用</q>がある</q>という形。</p>
<p class="calc-demo">calcとminとcolor-mixの箱。幅は全体から少し引いた大きさのはずだ。</p>
<p class="color-demo">oklchの色の文。</p>
<p class="color-demo2">hslとhwbの色の箱。</p>
<div class="areas"><p class="a-head">見出しの領域</p><p class="a-side">脇の領域</p><p class="a-main">本文の領域。grid-template-areasで配置される。</p></div>
<ol class="circled"><li>丸数字の一つ目</li><li>丸数字の二つ目</li><li>丸数字の三つ目</li></ol>
<div class="abs-wrap"><p>絶対配置の箱が右上に重なるはずの段落だ。本文の流れには影響しない。港町の朝の場面を重ねて、箱の下にも文章が続くように長く書く。猫が塀の上で昼寝をしていた。</p><p class="abs-box">絶対配置の箱</p></div>
<p class="ellipsis">省略記号の確認用に、列の長さを超える長い文を一列に収めようとする。あいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほまみむめもやゆよらりるれろわをん。</p>
</body>
</html>
"""


NAV = """<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<head><title>目次</title></head>
<body>
<nav epub:type="toc">
<ol>
<li><a href="chap1.xhtml">第一章　はじまりの朝</a></li>
<li><a href="chap2.xhtml">第二章　列車の窓から</a>
<ol>
<li><a href="chap2.xhtml#sea">海が見えた</a></li>
</ol>
</li>
</ol>
</nav>
<nav epub:type="landmarks">
<ol><li><a epub:type="bodymatter" href="chap1.xhtml">本文</a></li></ol>
</nav>
</body>
</html>
"""

NCX = """<?xml version="1.0" encoding="UTF-8"?>
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1">
<head><meta name="dtb:uid" content="urn:uuid:hayate-native-poc-sample"/></head>
<docTitle><text>縦書き組版の試作</text></docTitle>
<navMap>
<navPoint id="n1" playOrder="1">
<navLabel><text>第一章　はじまりの朝</text></navLabel>
<content src="chap1.xhtml"/>
</navPoint>
<navPoint id="n2" playOrder="2">
<navLabel><text>第二章　列車の窓から</text></navLabel>
<content src="chap2.xhtml"/>
<navPoint id="n3" playOrder="3">
<navLabel><text>海が見えた</text></navLabel>
<content src="chap2.xhtml#sea"/>
</navPoint>
</navPoint>
</navMap>
</ncx>
"""

def make_image_png():
    """Draw a simple mountain-and-sun picture (self-made test material)."""
    import io
    from PIL import Image, ImageDraw
    img = Image.new("RGB", (640, 420), (220, 235, 245))
    d = ImageDraw.Draw(img)
    d.ellipse([480, 40, 580, 140], fill=(245, 180, 60))
    d.polygon([(40, 420), (260, 140), (480, 420)], fill=(90, 130, 110))
    d.polygon([(300, 420), (470, 200), (640, 420)], fill=(70, 110, 95))
    d.polygon([(225, 185), (260, 140), (295, 185), (275, 200), (260, 188), (245, 200)],
              fill=(250, 250, 250))
    buf = io.BytesIO()
    img.save(buf, format="PNG")
    return buf.getvalue()


with zipfile.ZipFile(OUT, "w") as z:
    # mimetype must be first and uncompressed
    z.writestr(zipfile.ZipInfo("mimetype"), "application/epub+zip",
               compress_type=zipfile.ZIP_STORED)
    for name, data in [
        ("META-INF/container.xml", CONTAINER),
        ("OEBPS/content.opf", OPF),
        ("OEBPS/style.css", CSS),
        ("OEBPS/chap1.xhtml", CHAP1),
        ("OEBPS/chap2.xhtml", CHAP2),
        ("OEBPS/chap3.xhtml", CHAP3),
        ("OEBPS/chap4.xhtml", CHAP4),
        ("OEBPS/chap5.xhtml", CHAP5),
        ("OEBPS/nav.xhtml", NAV),
        ("OEBPS/toc.ncx", NCX),
    ]:
        z.writestr(name, data, compress_type=zipfile.ZIP_DEFLATED)
    z.writestr("OEBPS/img/mountain.png", make_image_png(),
               compress_type=zipfile.ZIP_DEFLATED)
    # Self-made SVG badge (shapes plus a text element).
    svg = """<svg xmlns="http://www.w3.org/2000/svg" width="340" height="220" viewBox="0 0 340 220">
<rect x="4" y="4" width="332" height="212" rx="18" fill="#fdf6e3" stroke="#b58900" stroke-width="6"/>
<circle cx="90" cy="80" r="42" fill="#268bd2"/>
<polygon points="150,170 230,60 310,170" fill="#859900"/>
<rect x="40" y="160" width="120" height="24" rx="12" fill="#cb4b16"/>
<text x="230" y="205" font-size="30" text-anchor="middle" fill="#333333">バッジ</text>
</svg>
"""
    z.writestr("OEBPS/img/badge.svg", svg, compress_type=zipfile.ZIP_DEFLATED)
    # Embedded-font sample: Liberation Sans (SIL OFL 1.1, redistributable)
    # from the system font directory. The @font-face family name
    # "SampleSans" deliberately differs from the font's internal family
    # ("Liberation Sans") to exercise alias resolution.
    import os
    for src_name, dst_name in [
        ("LiberationSans-Regular.ttf", "sample-sans.ttf"),
        ("LiberationSans-Bold.ttf", "sample-sans-bold.ttf"),
        ("LiberationSans-Italic.ttf", "sample-sans-italic.ttf"),
        ("LiberationSans-BoldItalic.ttf", "sample-sans-bolditalic.ttf"),
    ]:
        font_path = f"/usr/share/fonts/truetype/liberation/{src_name}"
        if os.path.exists(font_path):
            with open(font_path, "rb") as f:
                z.writestr(f"OEBPS/fonts/{dst_name}", f.read(),
                           compress_type=zipfile.ZIP_DEFLATED)
        else:
            print(f"warning: {font_path} not found; sample EPUB lacks {dst_name}")
    # WOFF (v1) embedded-font sample: Liberation Serif converted
    # with fontTools when available.
    serif_path = "/usr/share/fonts/truetype/liberation/LiberationSerif-Regular.ttf"
    if os.path.exists(serif_path):
        try:
            import io as _io
            from fontTools.ttLib import TTFont
            font = TTFont(serif_path)
            font.flavor = "woff"
            buf = _io.BytesIO()
            font.save(buf)
            z.writestr("OEBPS/fonts/sample-serif.woff", buf.getvalue(),
                       compress_type=zipfile.ZIP_DEFLATED)
        except Exception as e:
            print(f"warning: WOFF sample not generated: {e}")
        try:
            font = TTFont(serif_path)
            font.flavor = "woff2"
            buf = _io.BytesIO()
            font.save(buf)
            z.writestr("OEBPS/fonts/sample-serif.woff2", buf.getvalue(),
                       compress_type=zipfile.ZIP_DEFLATED)
        except Exception as e:
            print(f"warning: WOFF2 sample not generated: {e}")

print(f"wrote {OUT}")
