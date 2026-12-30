<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/logo-dark.svg">
    <img src="docs/logo.svg" height="88" alt="Hayate Kumihan">
  </picture>
</h1>

hayate-kumihan は、日本語の本を組んで、画面に描ける形にする Rust のライブラリです。
EPUB・青空文庫・PDF・MOBI など多くの形式を開き、縦書きと横書きのページに組みます。
組んだ結果は、文字・矩形・画像・リンクの当たり判定を並べた表示リストで、描画の方法には依りません。
WebView は使わず、ネットワークにも出ません。

公開 API は、0.2.0 を公開するまで変わります。

**日本語** | [English](https://github.com/hayatedayon/hayate-kumihan/blob/main/README.en.md)

[特徴](#特徴) · [開ける形式](#開ける形式) · [使い方](#使い方) · [紹介ページ](https://hayatedayon.github.io/hayate-kumihan/) · [開発](#開発)

## 特徴

- 縦書きと横書き、禁則、ルビ、縦中横、傍点、段組み、表、flex と grid、MathML、SVG を組めます。行より長い数式は、演算子の所で分けて折り返します。
- 縦書きの中の英単語を、横に倒して組めます（横倒し）。
- 欧文の長い語は本の CSS の `hyphens` に従って行末で分けられます。自動で分けるのは同梱の英語（米）の辞書が当たる語（英語の本の語と、日本語・中国語・韓国語の本の中の ASCII の語）で、指定の無い本の扱いは `LayoutSettings` の `hyphenation` で選べます。
- ほかの言語の語は、TeX 形式の切れ目の型と例外の語から作る `HyphenationPatterns` を `Engine::set_hyphenation` に渡せば分けられます（同梱の英語の辞書は feature `hyphenation-en` を切ると外せます）。
- タイ語・ラオ語・クメール語・ビルマ語は、feature `complex-scripts` を足すと辞書の語の区切りで折り返します（足さないビルドでは、字のまとまりの間ならどこでも折り返します）。
- 本に CSS の `line-break: anywhere` があると、字のまとまりを崩さない限り、行はどの字の間でも切れます。
- 1 行に入らない欧文の語（URL やハッシュ値など）は紙の外へ出さず、`/` の後で折り返すか、字の間で分けます（`white-space: nowrap` などの折り返さない指定は除きます）。
- 両端揃え（`text-align: justify`）の行は端まで揃え、語が少ない行では空きが広くなります（段落の最後の行と改行の前の行は `text-align-last` か `justify-all` の指定があるときだけ揃え、空きを入れる所の無い、1 語だけの行などは広げません）。
- しおりや注釈を保存する鍵には、本を開かずにファイルの中身から作る `BookFingerprint` を使えます（ファイルを書き換えると値も変わることがあります）。
- 全文検索、見開きと進み具合の計算、EPUB CFI で位置を表せることなど、読書アプリが頼る機能を備えます。検索で `SearchOptions` の `readings` を有効にすると、ルビの読みでも本を探せます。
- 組版は別のスレッドから取り消せて、章ごとの進み具合も受け取れます（`layout_with` などの `_with` の付くメソッド）。
- 描画も、`RenderOptions::with_cancel_token` に渡した印で別のスレッドから取り消せます。
- 総ページ数や各ページの本文の範囲だけが要るときは、`BookSession::paginate` を呼ぶと、ページの中身を手元に残さずに求められます。
- 章を順に表示するときは、`BookSession::chapter_pages` で章のページを 1 枚ずつ受け取れます。ただし今は最初の呼び出しで章を全部組むので、章 1 つ分の時間とメモリがかかります。
- `linear="no"` の章（注釈など）は、既定では本の流れと検索から外します。`LayoutSettings` と `SearchOptions` の `non_linear` に `NonLinear::InFlow` を渡すと、全章を spine の順に流れへ入れ、検索の対象にも含めます。
- 表示リストを描く参照の描画器（tiny-skia）と、確認用の CLI も同梱しています。

## 開ける形式

- EPUB 2 と 3（固定レイアウトと複数のレンディションを含む）と、青空文庫形式のテキスト。
  青空文庫形式のテキスト（`.txt`、またはテキスト 1 つと挿絵を入れた `.zip`）は、Hayate Reader と同じ変換で読みます。ルビ・見出し・字下げ・字詰め・傍点と傍線・縦中横・割り注・罫囲み・返り点と送り仮名・外字・挿絵の注記を使えます。
- MOBI・AZW・AZW3・PRC・PalmDOC の PDB と、DRM のない KFX。
- HTML・Markdown・FB2・reStructuredText・Org・AsciiDoc・TeX。
- PDF（文字の抽出と、画像とベクタの描画）、RTF・DOCX・ODT・XPS。
- コミックの CBZ・CB7。

DRM のある本は、復号せずにエラーにします。
CBR と DjVu は開けず、対応していない形式のエラーにします。
EPUB などの中の AVIF の画像は、大きさだけを読み、描きません。
`<img>` の行き先が `http:`・`file:`・`tel:` などの知っているスキームか `//` で始まると、本の外の URL として扱い、本に同じ名前のファイルがあっても描きません。
`<img>` や CSS の背景などでは、`data:` の URL で書いた画像も、本のファイルの画像と同じ形式と上限で描きます。
1 つの本の `data:` の画像は展開した大きさの合計が 256 MiB までで、超えた画像は描かず `warnings` で知らせます。
`<img>` の `src` が `data:` の URL で、`data-src` が本の中の画像を指すときは、`data-src` の画像を描きます。
`Book::chapter_images` が返す画像の中身は、`ChapterImage::bytes` で取り出せます。
自前で描くときは、`ImageHandle::encoded` で画像の元のファイルを、`ImageHandle::decode_scaled` で指定の大きさに収まる画素を取り出せます。
使えない画像があるときは、組んだ結果の `warnings` に `ImageUnreadable` が入ります。
上限を超えた SVG を描かないときは `LimitReached(Limit::Svg)`、字だけを描かないときは `LimitReached(Limit::SvgText)` が `warnings` に入ります。

## 使い方

本を開いてページに組み、1 ページを PNG に描く例です。

```rust
use hayate_kumihan::{Engine, LayoutSettings};
use hayate_kumihan_render_tiny_skia::{RenderOptions, Renderer};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("{}", hayate_kumihan::BookFingerprint::of_path("book.epub")?);
    let book = hayate_kumihan::open("book.epub")?;
    println!("{} ({} chapters)", book.title(), book.chapters().len());

    let engine = Engine::new();
    let mut session = engine.session(&book)?;
    let pages = session.layout(&LayoutSettings::default())?.pages;
    let mut renderer = Renderer::new();
    let drawn = renderer.render(&pages[0], &RenderOptions::new(1.0))?;
    drawn.pixmap().save_png("page.png")?;
    Ok(())
}
```

例の `RenderOptions::new(1.0)` の `1.0` は倍率で、CSS の 1 px を画像の何画素にするかを指定します。
`LayoutSettings` の長さはどの画面でも CSS の px のままで、画素の多い画面では、この倍率だけを上げて、設定の長さには掛けません。

使い方ごとの見本は `crates/render-tiny-skia/examples/` に置いてあり、たとえば `cargo run -p hayate-kumihan-render-tiny-skia --example render_page` で実行できます。
本を読む見本は 14 本です。
画面に出す使い方では、横組みと縦組みの描画が `render_page`、ページ送りと読む位置の保存が `reading_app`、検索と範囲の選択が `search_and_select`、画面の点から語や文を選ぶ操作が `selection`、目次・リンク・注が `navigate`、固定レイアウトの表示が `fixed_layout` です。
ほかに、書誌と表紙は `book_info`、フォルダの本の一括の調査は `library_scan`、本文の文字の取り出しは `extract_text`、読み上げは `read_aloud`、SVG への書き出しは `export_svg` が扱います。
読み進んだ割合の表示とつまみでの移動は `progress`、流し込みの本の見開きは `two_pages`、録音の読み上げに合わせた表示は `narration` が扱います。
引数を付けなければ、これらは見本の中で組み立てる短い本で動きます。
手元の本で試すときは、`--` の後に EPUB などのファイル（`library_scan` は本の入ったフォルダ）を指定してください。
本を使わず HTML や文字列を 1 枚の絵にする見本は `html_card` で、`--` の後の `--font` で組む字体のファイルを指定できます。

既定の設定は、ページが 600×800、字の大きさが 21、余白の指定はありません。指定が無い辺は本の `@page` の余白で組み、本にも無ければ 45 にします。`LayoutSettings::margin` や辺ごとの欄で指定した余白は、`@page` より優先します。`page` プロパティと名前付きの `@page`、`:first` で指定した余白にも対応します。`:left` と `:right` は、`LayoutSettings::first_page_side` で章の 1 ページ目の側を指定したときに効きます。見開きの綴じ側だけを広げるときは、左右の余白を広げて組み、`Page::translate` で外側へ寄せます。
`LayoutSettings` は欄への代入のほか `with_*` の関数をつないで組み立てられ、範囲の外の値が実際にいくつで使われるかは `normalized` で分かります。
段落の間を広げる、背景を消すといった読み手の好みは、利用者のスタイルシートとして `LayoutSettings::user_css` に CSS で指定できます。`!important` を付けない宣言は本の CSS が指定していない所にだけ効くので、本の指定より優先したい宣言には付けてください。このシートの `@import`・`@font-face`・`@page`、`page` プロパティ、`url()` を含む宣言は読まず、256 KiB を超えるシートは `validate` がエラーにします。
行の高さは、本の要素ごとの `line-height` に従います。指定の無い所は `body` の指定か、指定が無ければ字の大きさの 1.8 倍（縦組みは 1.9 倍）を送りにします。
`LayoutSettings::line_pitch` を指定すると全部の行がその送りになり、`line_pitch_mode` を `LinePitchMode::Base` にすると、`body` の行の高さだけを置き換えて、ほかの要素は `body` との比を保ちます。
表のセルと回り込みの箱の中の行は、まだ要素の `line-height` を読みません。
`LayoutSettings::color_scheme` を `ColorScheme::Dark` にすると、本やスタイルシートが `@media (prefers-color-scheme: dark)` に用意した暗い配色で組みます。本が `light-dark()` で指定した色や、`picture` の `source` の `media` で用意した画像も、この設定に従って切り替わります。dark の指定が無い本を暗くするには、`background_color` と、`override_css_color` を `true` にした `text_color` で色を指定してください（指定した色は本の色より優先します）。
`LayoutSettings::latin_font_family` に字体の名前を指定すると、本が字体を書いていないか `serif` を指定した所で、欧文の字と数字をその字体で組めます。`override_css_font_family` を `true` にすると本の字体指定の代わりに設定の字体で組めますが、利用者のスタイルシートの字体指定と等幅の指定は残り、本に埋め込んだ字体は設定の字体に無い字にだけ使います。
メモリの少ない端末では、`EngineBuilder` の `max_pages`・`max_display_items`・`max_user_font_bytes` で、組むときの上限を下げられます。
字の大きさは CSS の `medium` にあたり、本が `px` や `pt` で書いた字の大きさ・行送り・字下げ・字間には、この値を 16 で割った倍率が掛かります。
`em`・`rem`・`%` で書いた長さと、余白・幅・枠・画像の長さには、この倍率は掛かりません。
画像は SVG も含めて、組むときではなく描くときに画素にします。
描画器を自分で書くときは、SVG の画素は `decode_at` に表示の大きさを渡して作り、`cache_key` と大きさを鍵にして使い回してください。
本のラスター画像の `ImageHandle::decode` も呼ぶたびに画素を作るので、同じように覚えてください。
返る画素は頼んだ大きさより小さいことがあるので、返った大きさを読んでください。
字を画素ではなく道形で描く描画器は、`Fonts::glyph_outline` で字形の輪郭を取り、`Glyph::outline_transform` でページの位置へ移して塗ります。
色の層や画像でできた字形には輪郭が無く `GlyphError::NoOutline` が返るので、`Fonts::glyph_image` の画素で描いてください。
色の層の字形も道と塗りで描くときは、`Fonts::glyph_paint` が返す切り抜きと塗りの手順を使い、`Glyph::paint_transform` でページの位置へ移してください。
参照の描画器は画素を覚えるので、本を閉じるときは `clear_image_cache` で空にできます。
次のページの画像は、`preload` を呼ぶと描画の前に作れます。
描画を待たせずに別のスレッドで作るときは、`plan_preload`、`PreloadPlan::decode`、`keep_preloaded` の順に呼びます。
1 回の描画の上限を超えて出なかった画像は、次の描画で出ることがあります。
図形や字の多い SVG も、この上限で次の描画に回ることがあります。
SVG は大きさごとに画素を覚えるので、指でつまんで拡大する間は前の絵を引き伸ばしてください。
元の大きさの半分以下で表示するラスター画像は、縮めた画素にして覚えます。
拡大して大きい画素が要る表示になると、画像を展開し直すので時間がかかります。
参照の描画器は、画像を縮めて描くときも大きく描くときも、画素を混ぜて滑らかに描きます。
CSS の `image-rendering` で `pixelated` か `crisp-edges` を指定した画像は、拡大するときだけ、画素の形を保って描きます。
向きの情報（EXIF）を持つ写真はその向きで置き、CSS の `image-orientation: none` を指定した所ではファイルの画素のまま置きます。
クレートはまだ crates.io に公開していないので、`cargo add` では入りません。
フォントは OS のものを使い、`load_user_font_file` で足せます。
フォントが 1 つも無い環境では、組版に入らず、`layout` が `ErrorKind::NoFonts` のエラーを返します。
数式の寸法は使える数学用の字体で変わるため、同じ本でも環境によってページの分け目が変わることがあります。
使えるフォントのどれにも無い字がある章は、`warnings` の `GlyphsMissing` で分かります。
本を開く前に、OS と利用者のフォントに字があるかを確かめるには、`Engine::covers` を使います。
形式ごとに Cargo の feature があり、既定で有効なのは、EPUB の `epub`、青空文庫のテキストと `.zip` の見分けの `aozora`、コミックの CBZ と CBT の `comic`、SVG の `svg`、検索の正規表現の `regex` です。
色の層の字形（`COLR` の版 0 と版 1）を `glyph_image` が色のまま描く `color-glyphs` の feature は、既定で有効です。
この feature を切ると、色の層の字形は単色の輪郭で描き、輪郭の無い字形は描けません。
`color-glyphs` は描画に `tiny-skia` を使うので、`svg` を切っても、この feature が有効なら `tiny-skia` が依存に入ります。
MOBI の `mobi`・KFX の `kfx`・FB2 の `fb2`・PDF の `pdf`・CB7 の `cb7`・DOCX などの `documents`・HTML のファイルなどの `web`・Markdown などの `markup` は、`Cargo.toml` の `features` に足すと開けるようになり、`full` を足すと全部の形式を開けます。
feature を足していない形式を開こうとすると、feature の名前が入った、対応していない形式のエラー（`ErrorKind::Unsupported`）になります。
組版の設定や本の中の位置は、`serde` の feature を有効にすると、JSON などで保存して読み込めます。
書誌（`BookInfo`）や強調（`Highlight`）も同じように保存して読み込め、検索の結果や注、読み進みなどは書き出しだけができます。
見本の `library_scan` を `--features serde` を付けて実行すると、調べた書誌を JSON に書き出して読み戻します。
保存する形はライブラリの版が上がると変わる場合がありますが、前の版で保存した内容は引き続き読み込めます。
ライブラリが本の中の文字を数える方法が変わると、位置の番号が指す場所はずれることがあるので、長く残すしおりには `Book::cfi_for_position` で作る EPUB CFI が向いています。
`cfi`・`notes`・`media_overlay` は `epub` を有効にしなくても使えるので、`aozora` だけを有効にしたビルドでも EPUB CFI があります。
確認用の CLI は、`cargo run -p hayate-kumihan-cli -- book.epub page.png` で動かせます。
確認用の CLI は `full` を有効にしているので、全部の形式を開けます。

HTML や普通の文字列を 1 枚に組むだけなら、本を開かずに `Engine::layout_html` か `Engine::layout_text` を呼べます。
返るページはどの本にも属さないので、選択や位置の扱いが要るときは、これまでどおり本とセッションを作ってください。

ファイルを開かずに、章の XHTML や画像のページから本を作るときは、`BookBuilder` を使います。
`common_css` で渡した CSS は全部の章に掛かり、`stylesheet` で足した CSS は、そのパスを読み込む章にだけ掛かります。

```rust
use hayate_kumihan::{BookBuilder, Engine, LayoutSettings, TocItem};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let chapter = "<html><body><h1 id=\"start\">はじめに</h1><p>本文です。</p></body></html>";
    let book = BookBuilder::new()
        .title("手引き")
        .language("ja")
        .common_css("body { line-height: 1.8 }")
        .chapter_html("1.xhtml", chapter)
        .toc_entry(TocItem::new("はじめに", "1.xhtml#start"))
        .build()?;
    let mut session = Engine::new().session(&book)?;
    let pages = session.layout(&LayoutSettings::default())?.pages;
    println!("{} pages", pages.len());
    Ok(())
}
```

組んだページの行は `Page::lines` で順に読め、点や本の中の位置からは `line_at_point`・`line_of` で行を、`caret_rect` でキャレットを描く場所を引けます。
`fi` のような合字の中でも、字の間にキャレットが立ち、点の下の字や選んだ範囲は 1 字ずつ扱えます。
これらは読む画面のための口で、文章を編集する機能（字の挿入や削除、直した所だけの組み直し）はありません。

### 版を上げるときの手直し

要素の `line-height` が行の高さに効くようになったので、`line_pitch` を指定しない設定では、指定のある本の行の高さとページの切れ目が変わります。
今までの詰め方にするには `line_pitch` を指定してください。
表示リストを自分で描く場合は、字の縁の線 `Glyph::effects().stroke` も描いてください（描かないと、塗りが透明な字が見えない本があります）。
線の画素は `Fonts::glyph_stroke_image` で作れ、道形で描く場合は `Fonts::glyph_outline` の輪郭を太さ `stroke.width` の角の丸い線にして `stroke.color` で描き、塗りとの前後は `stroke.order` に従います。
読み上げは、既定で `aria-hidden="true"` の下の字を読まなくなりました。
読むには、足した `SpeechOptions::include_aria_hidden` を真にしてください。

## 対応する環境

環境ごとに、CI で確かめている範囲と使い方が次のように違います。

| 環境 | CI で確かめている範囲 | 字体 | 本の開き方 | 組版のスレッド |
| --- | --- | --- | --- | --- |
| Linux | テスト | OS の字体と、足した字体 | `open` か `open_bytes` | 複数 |
| Windows・macOS | ライブラリのテストと、基準との比較 | OS の字体と、足した字体 | `open` か `open_bytes` | 複数 |
| `wasm32-unknown-unknown` | 型検査と、Node で本を組んで描く試し走り | `load_user_font_bytes` でバイト列から足した字体だけ | `open_bytes` | 呼んだスレッドだけ |
| Android・iOS | 型検査だけで、動作は確かめていない | | | |

ブラウザでの動作は確かめていません。
`wasm32-unknown-unknown` のモジュールは依存を通じて `wasm-bindgen` の関数を取り込むので、`wasm-bindgen` でビルドするか、呼ばれると失敗する関数を渡して読み込んでください。
OS の言語も読めないので、言語の指定が無い日本語以外の本には、`LayoutSettings` の `default_language` に言語を指定してください。
C や Swift などの呼び出し口は、0.2.0 にはありません。

## クレートの構成

- `hayate-kumihan`（`crates/kumihan`）は、本を開いて組むライブラリ本体です。
- `hayate-kumihan-render-tiny-skia`（`crates/render-tiny-skia`）は、表示リストを tiny-skia で描く参照の描画器です。
  公開する型に tiny-skia の型が出るので、tiny-skia の大きい版上げはこのクレートの壊す変更になります（画素はバイト列でも受け取れます）。
- `hayate-kumihan-cli`（`crates/cli`）は、組版の結果を PNG にする確認用の CLI で、ライブラリには含まれません。

## Rust の版

必要な Rust は 1.96 以上です。

## 安全のための対策

本は信頼できない入力として扱います。
細工された本に備え、zip の項目数、章の数、展開後の大きさ、画像の大きさ、組版の要素数などに上限を置き、超えた分は打ち切るか、エラーにします。
公開の入口では panic を受け止めて `ErrorKind::Panicked` のエラーにし、呼び出し側へ unwind させません。
アプリを `panic = "abort"` でビルドすると、panic を受け止められないので、公開の入口で panic が起きたときに、プロセスがそのまま終わります。
ネットワークには出ず、SVG などから本の外のファイルを読むこともなく、スクリプトも実行しません。
脅威と対策の一覧は [crates/kumihan/docs/security.md](https://github.com/hayatedayon/hayate-kumihan/blob/main/crates/kumihan/docs/security.md) に、EPUB の対応範囲の一覧は [crates/kumihan/docs/epub-coverage.md](https://github.com/hayatedayon/hayate-kumihan/blob/main/crates/kumihan/docs/epub-coverage.md) にあります。

## 開発

ソースからのビルド、チェックのコマンド、クレートの構成、CI のジョブ、紹介ページ（`site/`）の作り方は [CONTRIBUTING.md](https://github.com/hayatedayon/hayate-kumihan/blob/main/CONTRIBUTING.md) にまとめています。
エージェント向けの規則は [AGENTS.md](https://github.com/hayatedayon/hayate-kumihan/blob/main/AGENTS.md) に、リリースとコミットの手順は [リリースの手順](https://github.com/hayatedayon/hayate-kumihan/blob/main/docs/RELEASING.md) にあります。

## コントリビューション

不具合の報告や機能の要望は、[Issues](https://github.com/hayatedayon/hayate-kumihan/issues/new) からお寄せください。
組版が崩れる本の情報も歓迎します。
コード変更のプルリクエストは、コラボレーターからのみ受け付けています。
詳しくは [CONTRIBUTING.md](https://github.com/hayatedayon/hayate-kumihan/blob/main/CONTRIBUTING.md) をご覧ください。

## ライセンス

MIT ライセンスです。条文は [LICENSE](https://github.com/hayatedayon/hayate-kumihan/blob/main/LICENSE) にあります。

`hayate-kumihan` はアメリカ英語のハイフネーションのパターンを同梱しており、著作権表示と利用条件は [THIRD-PARTY-NOTICES.md](https://github.com/hayatedayon/hayate-kumihan/blob/main/crates/kumihan/THIRD-PARTY-NOTICES.md) にあります。

Hayate Kumihan の名称・クレートの名前・ロゴは、MIT ライセンスの対象外です。
改変したものを配布するときは、名称・クレートの名前・ロゴを変えてください。
このライブラリを依存として使うだけなら、変える必要はありません。
詳しい条件は [TRADEMARKS.md](https://github.com/hayatedayon/hayate-kumihan/blob/main/TRADEMARKS.md) にあります。
