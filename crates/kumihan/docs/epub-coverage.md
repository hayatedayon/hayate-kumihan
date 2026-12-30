# EPUB対応表

`hayate-kumihan` のEPUB対応範囲。
EPUB 3仕様の主要機能と、読書アプリに要る機能（Hayate Reader を例にした）を突き合わせ、
対応済み／近似／未対応／対象外を明記する。未対応・対象外には
理由を付ける。この文書の「アプリ側」は、このライブラリを使うアプリ
（画面・操作・保存・音声の再生）を指す。

## 到達点

- リフロー型EPUB 3／EPUB 2、青空文庫テキスト、CBZを、
  WebViewなしで組版・検索・位置管理できる。PDF・MOBI・
  KFX・CB7や文書の形式など、そのほかの形式も同じ`Book`として
  開く（末尾の「追加形式・支援API」の表）
- 固定レイアウトはページ情報と見開き配置計算まで（画像表示はアプリ側）
- メディアオーバーレイは同期情報の解析と時刻↔位置変換まで
  （音声再生はアプリ側）
- スクリプティング（JavaScript実行）は対象外。理由は
  WebViewなし設計と両立しないため。ただしscript要素を含む
  本でも静的な本文は組版でき、script本文は表示に漏れない
  （テストで固定）
- ネットワーク通信は行わない。remote-resourcesは取得せず、
  宣言の検出（`Book::content_features`）のみ

## パッケージドキュメント（OPF）

| 機能 | 状態 | 備考 |
| --- | --- | --- |
| container.xml / rootfile | 対応済み | 複数レンディションの検出・選択含む。`rendition:media`は`OpenOptions.viewport`指定時に評価。実行中の切替はアプリ側 |
| manifest / spine / linear="no" | 対応済み | 非線形章は既定では流れ・検索から除外し、到達可能。`NonLinear::InFlow` を渡すと全章を spine の順に流れへ入れる |
| page-progression-direction | 対応済み | `Book::page_progression`、見開き・ページ送り判定 |
| fallbackチェーン | 対応済み | 循環検出・深さ上限付き |
| dc:メタデータ全般 | 対応済み | title/language/identifierは全値保持 |
| dcterms:modified | 対応済み | |
| belongs-to-collection / group-position | 対応済み | シリーズ名・巻数 |
| その他meta property | 対応済み | `meta_properties`に全件保持 |
| rendition:layout/orientation/spread/flow/viewport | 対応済み | spine itemref形式も拾う |
| アクセシビリティメタデータ | 対応済み | accessMode等一式 |
| 表紙（cover-image / meta cover） | 対応済み | |
| guide（EPUB 2） | 対応済み | |
| encryption.xml（難読化フォント） | 対応済み | IDPF・Adobe両方式 |
| manifest properties | 対応済み | nav/cover-image/scripted/mathml/svg/remote-resources等を一覧公開 |
| DRM（暗号化コンテンツ） | 対象外 | 復号鍵を持たない設計。Hayate Reader も非対応 |

## ナビゲーション

| 機能 | 状態 | 備考 |
| --- | --- | --- |
| nav目次（EPUB 3） | 対応済み | 階層・章・文字オフセット解決 |
| NCX目次（EPUB 2） | 対応済み | |
| landmarks | 対応済み | |
| page-list | 対応済み | 印刷ページ番号表示含む |
| 現在位置の目次特定 | 対応済み | `toc_entry_at` / `toc_path_at` |
| EPUB CFI | 対応済み | 生成・解決・範囲、往復テスト済み。text assertion生成（`ChapterCfi::cfi_with_text`）と、数値経路がずれた場合の主張文脈への再配置にも対応 |

## コンテンツドキュメント（XHTML）

| 機能 | 状態 | 備考 |
| --- | --- | --- |
| 見出し・段落・リスト・引用・表 | 対応済み | colspan/rowspan（64 まで）、セル幅配分、罫線。セルの中の段落・一覧・画像は、行を分けずに欄の中へ縦に並べる。左から右の欄では一覧の 2 行目以降が下がらず、セルの中の段落には `::first-line` も改ページの指定も効かない。右から左の欄では、余白のある塊の全部の行が右の余白の分だけ内側へ寄る。紙の版面ではセルの画像を縮めないので、欄より広い画像は欄の外へ出る。枠も背景も無い、セルが 1 つの表は、セルの中身を本文と同じに組み、改ページと行の送りは本文に従う。表の幅は指定か中身の幅にし、指定が無ければ折り返した時の最小の幅より狭くしない（題のある表、行やセルに余白や大きさの指定がある表、列に幅や背景がある表、余白や枠のある箱と回り込みや段組の中の表、表の中の 1 升の表、固定レイアウトの本の表は、表として組む。画像や入れ子の表を含む表は、幅や寄せの指定があれば表として組む）。空のページにも収まらない表の行は、セルの中の行の境でページに分ける。切れ目の側には枠も余白も角の丸みも付けず（`box-decoration-break` の `slice`。`clone` には対応しない）、分けた行は高さの指定と `vertical-align` を使わず上から置く。`rowspan` が次の行のセルのある行まで伸びる組は、組の行をまとめて 1 つの行と同じに分ける（行の境で切れる時は、ふつうの改ページと同じ。長いセルの字だけが続くページは、ページの字の範囲が空になることがある）。固定レイアウトの本の表は分けない。`display` が `table`・`table-row`・`table-cell`・`table-caption` などの要素（`div` など）も、同じ規則の表として組む。`table`・`tr` の無い升は、CSS の決まりどおり無名の行と表に入れる。`display: table-column` の列の幅と背景は、表の要素と最初の升の間に書いた物を読む。升の中に表を書くと、その後の升は下の行に出る。段落の中の要素（`span` など）に指定した表の `display` は、行の中のままで表にしない。`div` のような塊の要素の `inline-table` は、塊の表として組む。回り込みや絶対配置を指定した表と、枠も背景も無い、升が 1 つの表は、ふつうの箱として組む。`display` で作る升が 1 つの表でも、枠・背景か列の幅・背景があれば表として組み、長い時は `<table>` のように本文として流さず、行の境で分ける。 |
| ルビ（rt/rp、左ルビ） | 対応済み | `rb`/`rtc`も処理（第2注釈は本文・検索を汚さない）。読みの側は `rt` の `ruby-position` で決め（`-webkit-ruby-position` の `before`・`after` も読む）、`inter-character` は `over` として扱う。`rp` は、指定があっても出さない。`rt` が 2 つ以上あるルビは、`ruby-merge` の指定が無いか `separate` なら、親文字と読みの組ごとに置く。組の間では、本文の字と同じ所で行を分ける。`merge` は読みをつないで親文字の全体に置き、`auto` はどれかの読みが親文字より長いときだけつなぐ。`rt` が続けて 2 つ並ぶと、2 つ目は親文字の無い組になる。読みの無い組は本文の字として組む。行や `br` で分けるときは、組の境で分け、組の中で分けるときだけ読みを親文字の数の比で分ける。1 行に入らないルビは、行の頭から始まっていても行ごとに分けて組む。分ける所は組の境を先に選び、1 組が 1 行より長いときだけ組の中で分けて、行頭と行末の禁則は守れる所があれば守る。親文字を分けられないのに読みが 1 行に入らないときは、読みだけを次の行へ続ける。親文字が 1 字で読みの方が長いルビは、行の残りが親文字の 4 字分を超えれば、その行から分けて始める。次の行へ送れば分けずに収まる読みは、残りが行の半分も超えるときだけ分ける。分けた読みは、どの行にも 2 字以上を置き、親文字はその行に置いた分の読みの中央に置く。親文字と読みのうち短い方は、`ruby-align`（`start`・`center`・`space-between`・`space-around`。指定が無ければ `space-around`）で配る。読みの側は組ごとの `rt` の値を使い、親文字の側は組ごとの `rb` の値（`rb` が無ければ `ruby` の値）を使う。`merge` でつないだ読みは、どちらの側も `ruby` の値で置く。読みの方が長い時の親文字は項目の中の空きだけで配り、隣へ掛かる分は配らない。U+2E80 より前の字どうしの間（欧文など）と、結合文字の並びの中には配らず、空白のある並びでは空白の後ろに配る。配る所の無い並びは中央に置く。親文字の大きさや `vertical-align` がそろわなければ、読みは読みの側へいちばん出た字の外に付け、小さい字の圏点も読みの外に置く。表より長いルビがある欄の最小の幅は、分けた後の 1 字分で数える。`rbspan` は読まない。`ruby-overhang: none`は注釈を親文字幅へ圧縮。親文字より長い読みは隣のかなに掛けて組み、漢字と隣の読みには掛けず、行頭と行末では行の外の字にも掛けない。`rt`・`rp`・`rb`・`rtc` の閉じタグは省けて、`</ruby>` の無いルビは、次の塊が始まる所か、外側の要素を閉じる所で閉じる。ページの上の点から字を調べると、読みの上の点には、`rt` がいくつあっても `rt` ごとに分けず、その `ruby` の親文字の全体を返す |
| 脚注（noteref/footnote/aside） | 対応済み | ポップアップ用本文取得 |
| 画像（img/image、picture内img） | 対応済み | alt保持、拡大支援、float回り込み。文字のある段落の中の、floatのない1行に収まる画像は、行の中の字と字の間に置く。`display` が `inline`・`inline-block` で箱の装飾の無い画像は、1行より高くてもページに収まれば行の中に置いて行を高くし、行より長ければ縮める（固定レイアウトでは縮めず、宣言の大きさで置く）。本と違う向きの `writing-mode` を指定した箱の中では、行より高い画像は別の段になる。行の中の画像は `vertical-align` の `baseline`・`middle`・`top`・`bottom` でそろえる（縦組みは `top` が右端、`bottom` が左端で、ほかは中央）。`srcset`（w/x記述子）と`picture/source`選択に対応。`data:` の URL で書いた画像も、本のファイルの画像と同じ形式で描く。`<img>` の `src` が `data:` の URL で、`data-src` が本の中の画像を指すときは、`data-src` の画像を描く。YCCKのJPEGは、色が正しく出るかを確かめていない。 |
| インラインSVG・SVG内文字 | 対応済み | 入れ子含む。`<svg>` の中の `<image>` は、本の中の JPEG・PNG・GIF・WebP と `data:` の画像を描き、1 つの `<svg>` に 16 枚まで。本文の行の中の小さい `<svg>` は `img` と同じく行に置き、大きさも `viewBox` も無いものは行の太さの向きを字の大きさにして比を保つ。ブラウザと同じく、絵の中の字の大きさは、指定が無ければ `svg` の要素の字の大きさになる（`img` や別のファイルの SVG は本文から継がない）。根の `font-size` の `em`・`%`・語と、根の `width`・`height` の `em`・`ex`・`rem` は本の字の大きさで解き、片方の長さだけなら `viewBox` の比を保つ。中の図形の `rem` は解かない。行の中の `%` の幅は、横組みでは行の長さに、縦組みではページの内容の幅に対する割合。`currentColor` は要素の字の色（透明度を含む）になり、指定の無い絵の字は、本文の字が選ぶ家族と、要素の `font-weight`・`font-style`・`letter-spacing` を継ぐ。`svg` の字が選ぶ家族に無い字は、並びの後ろの家族、本文が漢字やそのほかの文字に使う家族、中国語・韓国語の本の地域の家族、本文の家族の順に探して描く。本の字体は、`svg` がその名前を指定したときと、本文の家族が本の字体のときに使う。本文がその字に使う家族は書記体系ごとに決まった字で選ぶので、その家族に無い字は本文と違う字体になることがある。漢字の家族を足すのは `text` の中に漢字・かな・注音か和文の約物がある絵で、かなと記号のほかの書記体系の家族は、「漢」の字を持たなければ漢字の家族の前に、持てば後ろに並べる。漢字の家族の面がハングルなども持つときは、絵のその字も漢字の家族で描くので、本文と違う字体になることがある。漢字と欧文のほかに家族を足すのはキリル・ギリシャ・アラビア・インド系などの決まった書記体系と絵文字・記号で、1 つの絵で 6 種類までである。矢印や数学記号などでは家族を足さず、並びの後ろの家族と残りの面から描く字を探す。根の属性のある性質を本の CSS が `svg` に指定していれば、CSS の値にする。代わりの文は `aria-label`、無ければ中の `title` か字（画像の一覧も同じ）。章に書いた `svg` と章になる SVG の字は、本の字体を `@font-face` の family の名前で指定でき、太さ・傾き・`unicode-range` で面を選ぶ。同じ名前のシステムの字体があっても、本の字体を使う。字体ファイルの中の名前では指定できず、`img` などが指す SVG では family の名前でも指定できない |
| MathML | 対応済み | 扱いの詳細は下の「MathML の対応」 |
| figure/figcaption、details/summary | 対応済み | 浮かせていない画像は、継いだ `text-align` の `center`・`right`（`end`）で寄せる。`display: block` の画像は、行の向きの両端の `margin` が `auto` なら中央、始まりの側だけなら終わりの側へ寄せる。画像が占める高さは行の送りの整数倍に切り上げるので、説明との間が空く |
| header/footer/main/nav/address等 | 対応済み | ブロックとして組版 |
| q（引用符）、mark、code/kbd/samp/var、dfn/cite、abbr | 対応済み | UAスタイル |
| hr、wbr、br | 対応済み | `<hr>`は本のCSSの罫線で描き（縦組みは縦の線）、本文に字を足さない |
| audio/video | 一部対応 | 要素の置き場や属性は公開しない。パスか読み手から開いた本は、中のファイルを `Book::resource`・`Book::open_resource` で読める。poster画像とフォールバック文の表示は従来どおり |
| iframe/object/embed/canvas | 対象外 | 対応しない方針。フォールバック文の表示は従来どおり |
| form/input/button | 対象外 | 方針としてデータ公開はしない。値・ラベル文の表示は従来どおり |
| script | 対象外 | 実行しない。本文は読めることを保証 |
| epub:type意味情報 | 対応済み | 章・要素・目次に保持 |
| epub:switch / epub:case / epub:default | 対応済み | 対応名前空間（XHTML/SVG/MathML/EPUB ops）の最初のcase、無ければdefaultを選択 |
| epub:trigger、template | 対応済み | 対話・スクリプト前提のため内容を表示しない（本文の流れを汚さない） |
| 章ごとのCSS（link/style） | 対応済み | 章宣言のシートを文書順に適用。`media`を評価し、`type`がCSSでない指定は読まない。コメント、`template`、選ばれない`epub:switch`の枝の中の指定と、`<?xml-stylesheet?>`の処理命令も読まない。内部`@import`を展開（循環・深さ・容量上限付き、外部URLは取得しない）。行ピッチ等の本全体設定は本全体CSS基準 |
| DAISY DTBook / OEB | 対応済み | level/sidebar/note等 |

### MathML の対応

添字と根号の指数の字の大きさ、分数の横線、分数・根号・添字・上下の添え物の位置と間、字の高さは、OpenType MATH 表を持つ字体があればその表と字形から取る。
ほかの寸法と、表の無い場合や値が範囲を外れた場合は、字の大きさに決まった比を掛けて出す。
字体は、`math` 要素の `font-family` の並びにある、MATH 表を持つ最初の字体を使う。
総称の `math` は、アプリが `LayoutSettings::generic_families` に並べた家族のうち MATH 表を持つ最初の物で、そういう家族が無ければ、Latin Modern Math や STIX Two Math などの数学用の字体を順に探す。
指定の並びから字体が決まらない式も総称の `math` で組み、式の外の本文では `math` を無い家族として扱う。
`override_css_font_family` を指定すると、`math` 要素の `font-family` は見ず、式の字体は総称の `math` で決める。
式の字はその字体で組み、`mtext` だけは `math` 要素の字体の指定のまま組む。
括弧と根号と大きな演算子は、表のある字体なら大きい版の字形か部品をつないだ字形で伸ばす。
`mover` と `munder` の横に伸びる字は基の幅に合わせ、表の無い字体では、線は矩形で描き、`→` と `←` は矩形と矢じりの字にし、ほかは字を 3.5 倍まで大きくする。
表のある字体では、1 字の基に載せるアクセントを字体の取り付け位置に合わせ、大きな演算子の添え物を斜体の補正に合わせて左右にずらす。
CFF の字体の字形は、本の字体も含め、読む字節の上限の中で解いて量る。
量れないのは、1 つの字形で 65,536、1 章で 1,048,576 字節を超える字形、辞書が 4,096 字節を超える字体の字形、CFF2 の字体の字形、壊れて解けない字形である。
字節の数には字体の辞書の読みと字形ごとの準備も入り、数式の字か約物が上限で量れないときは章に 1 回知らせる。
量れない字形は、伸ばす字形と字の高さとアクセントの位置を表の無い字体と同じにし、約物の詰めは、本の字体なら言語で決める（繁体字の本は詰めない）。
行より長い式は行に分け、行内の式は演算子の後ろで、独立した行の式は関係と二項の演算子の前で改める。
区切りの「,」と「;」の後ろでも分けられる。
括弧の中、分数・根号・添字・表の中、`mathbackground` を指定した式では分けない。
素の `mrow` が入れ子でもその中で分けるが、種類が同じ所どうしでは外側を優先する。
「/」「\」「_」の前後は、行を分ける所にしない。
独立した式の続きの行は、頭が関係の記号なら最初の関係の記号の位置から、ほかはその記号の後ろから始める。
独立した行の式を分けたときは、行ごとに中央へ寄せるのをやめて、各行の頭の位置をそろえる。
`mo` と `mspace` の `linebreak` が `newline` なら幅に関係なく行を改め、`nobreak` ならそこでは分けず、`goodbreak` と `badbreak` は同じ種類の中の順を上げ下げする。
`goodbreak` を付けた演算子と `mspace` は、関係や二項の演算子でなくても分けられる所になり、`badbreak` の所は他に収まる所が無いときに使う。
改める側は `linebreakstyle` の `before`・`after` で指定でき、独立した行の式の字下げは `math` の `indentshift` と `indentalign="left"` で変えられる。
字下げの指定のうち、`indentalign` の `right`・`center`・`id` と `indentshiftfirst`・`indentshiftlast` は使わない。
分ける所が無くて行に収まらない区間と、本文領域より高い式は、縮小する。
元の大きさの 0.3 倍より小さくしないと収まらない式は、数式として組まずに中の字を本文の字で並べ、どの字の間でも折り返せるようにする。

独立した行の式（`display="block"` 属性か CSS の `display: block`）は前後で改行して中央寄せにし、字の並びに置き換えるときもそうする。
式の見た目に効く CSS は `math` 要素の文字サイズ、色、フォント、`display`、`visibility` で、余白と枠と背景は無視する。
表の列を割り振るために式を縮めるのは表が本文の幅を超えるときだけで、隣の字の列には 4 字ほどの幅を残す。
数式に組まないのは `alttext` が 4096 字を超える式と 256 KiB より大きい式で、本文の字には `alttext` を、無ければ中の字を置く。
こうした式を独立した行にできるのは `display="block"` 属性だけで、CSS の指定は行に効かない。
行の中に置くそうした式は `math` 要素に書いた CSS を受けず、たとえば `display: none` を書いても表示される。
それ以外の式は `alttext` があっても数式に組み、検索と読み上げと字の位置は `alttext` の字を使う。
そのため、式の一部に当たった検索も、式の全体を指す。
点や番号などの行頭の印がある項目では、頭に来る独立した行の式を印の横に続けて置き、中央には寄せない。

| 要素と属性 | 組版での扱い |
|---|---|
| `math` | 子を数式にする。`displaystyle` は `display="block"` の式で真、ほかの式で偽から始まる。`alttext` のある式も数式にする |
| `altimg` | 画像は使わず MathML を組む |
| `mi` | 1 字は斜体で、本文の字体の数学用英数字、本文の字体の斜体、ほかの字体の数学用英数字、立体の字の順に使う |
| `mn`、`mtext`、`ms` | 中の字を順に置く。`ms` の `lquote`・`rquote` を指定すると中の字の前後に置き、検索と読み上げの対象にもなる |
| `mo` | 空きと性質は MathML Core の演算子の辞書が既定で、`lspace`、`rspace`、`stretchy`、`symmetric`、`largeop`、`movablelimits`、`minsize`、`maxsize`、`form` で変えられる。大型にするのは `displaystyle` が真のとき。`mrow` の子の `()[]{}\|` は部品を重ねて高さに合わせる |
| `mrow`、一覧に無い要素 | 子を横一列にする |
| `mfrac` | `linethickness`、`bevelled`、`numalign`、`denomalign` に対応 |
| `msqrt`、`mroot` | 根号を組み、`mroot` には指数が付く |
| `msub`、`msup`、`msubsup` | 右側の下と上の添字 |
| `mmultiscripts` | `mprescripts` 以降を左の添字にし、`none` は空にする。左右それぞれ 64 組が上限 |
| `munder`、`mover`、`munderover` | 上下の添え物。`accent`・`accentunder` が真なら添え物の字を小さくしない。`displaystyle` が偽で演算子が `movablelimits` なら、添え物は右の添字になる |
| `mtable`、`mtr`、`mtd` | `columnalign`、`rowalign`、`columnspan`、`rowspan`、`columnlines`、`rowlines`、`frame`、`columnspacing`、`rowspacing`、`framespacing`、`equalrows`、`equalcolumns`、`displaystyle` が効く。欄の字は元の大きさのまま、行はベースラインでそろえる。背の高い式が次の行の字に掛かるときは、同じ行の字と式を一緒に上げ、上げ切れない分は行を広げる |
| `mstack` | 行を桁の列にそろえて積む。`mn`、`mo`、`msrow`、`msgroup`（`position`、`shift`）、`msline`（`position`、`length`、`mslinethickness`）、`mscarries`（`position`）が効く。`stackalign` の既定は `decimalpoint` で、`decimalpoint` の属性で小数点の字を変えられる。桁の中の字は右にそろえる（`charalign`、`charspacing` は読まない）。繰り上がりは小さい字で上の行に置き、`location`、`crossout` は読まない。行は 64 まで、桁は 64 まで。超える式は全体を本文の字にする |
| `mlongdiv` | `longdivstyle` は `lefttop`（既定）と `stackedrightright`。ほかの値は `lefttop`。行と桁の扱いは `mstack` と同じ |
| `mfenced` | `open`、`close`、`separators` に対応 |
| `mspace` | `width`、`height`、`depth` の分を空け、指定が無ければ 0。`width` を負にすると後ろが前に寄るが、式の頭から左へ 1em より先には出ない |
| `mphantom` | 寸法だけを持ち、字は描かない |
| `menclose` | `notation` の `box`、`roundedbox`（角は丸くならない）、`circle`、`top`、`bottom`、`left`、`right`、`longdiv`、`actuarial`、`madruwb`、`radical`、`phasorangle`、`horizontalstrike`、`verticalstrike`、`updiagonalstrike`、`downdiagonalstrike` |
| `mpadded` | `width`、`height`、`depth`、`lspace`、`voffset` に対応 |
| `semantics` | 1 番目の子を組み、`annotation` と `annotation-xml` は出さない |
| `maction` | `selection` が指す子を組む（指定が無いか範囲の外なら 1 番目）。本文の字もその子だけ |
| `mglyph` | 画像の代わりに `alt` の字を、`mi`、`mn`、`mo`、`mtext`、`ms` の中の書かれた位置に置き、本文の字にも数える。これら以外の中の `mglyph` は何も出さない |
| 要素に付ける指定 | `mathsize`、`mathcolor`、`mathbackground`、`mathvariant`、`displaystyle`、`scriptlevel`（`mstyle` でも指定できる） |
| 上限 | 要素数 2000、入れ子 32 段、表 64 行と 64 列、左右の添字各 64 組。超える式と 256 KiB を超える `math` は本文の字にする。斜めの線と円は小さい点を並べて描き、点の数が 1 つの式か章の上限を超えるときは、その線を矩形 1 個で代える。添字や `mathsize` で変わる字の大きさは、本文の字の 0.3 倍から 6 倍 |

## CSS

| 機能 | 状態 | 備考 |
| --- | --- | --- |
| セレクタ・詳細度・継承・!important | 対応済み | 子孫・子・カンマ列挙。`inherit` は親の値、`initial` は初期値、`unset` は継ぐプロパティなら `inherit`・継がないなら `initial`、`revert` は UA の値に戻り（`revert-layer` は `unset` と同じ）、キーワードを写す表に無いプロパティは初期値に戻る |
| HTML の見た目の属性 | 一部対応 | `align`（段落・見出し・表の行とセル）、`<font color/face/size>`、`<hr color>`、`<body text>`、`bgcolor`、`img` の `width`・`height`（片方だけを CSS が指定したときや、ページに収めるために縮めるときは、画像の比を保つ）、`<center>`、`<big>`、表の `width`・`height`・`cellpadding`・`cellspacing`・`border`・`frame`・`rules`・`valign`・`nowrap`（セルと行と列の寸法と揃えも）を、本の CSS より弱い強さで効かせる。`<center>` は直下の字を寄せない。表の `align` は回り込ませずに寄せるだけ。`img` の `align=left/right`、`hr` の `size`・`width`・`align`・`noshade`、`br clear`、`ol compact` は効かない |
| font-size/family/weight/style、@font-face | 対応済み | TTF/OTF/TTC/WOFF/WOFF2、面の選び分け。`@font-face` はリンクしたシートと章の `<style>` の中の物を読み、`src` には本の中のファイルか base64 の `data:` の URL を使える。`src` に `url()` が複数あれば先に書いた物から試し、読める字体に当たった所で止め、`local()` は使わない。同じ family、太さ、傾きを何度も宣言する本では、章ごとに、その章が読む宣言のうち後に書かれた方を使う。章の CSS が `@font-face` で宣言する family を指定した文字は、その章が読む宣言の字体で組み、本の字体に無い太さや傾きの扱いは、ほかの本の字体と変わらない。その宣言の字体が 1 つも読めないときは、ほかの章が宣言した同じ family の字体も、同じ名前の利用者の字体やシステムの字体も使わず、指定の次の family で組む。画面に合わないと決まる `@media` の種類（`print` など）と、合わない `@supports` の中の `@font-face` は使わない。幅や高さのように画面の大きさで決まる条件は本を開くときに判定しないので、その条件に合わない宣言の字体も候補になる。太字は本の字体の面を CSS の照合で選び、本の字体に太字が無く、システムや利用者の字体があるときだけ、その字体に太さ 700 で任せる。システムや利用者の字体で太字（600 以上）を組むときは、指定の家族に 600 以上の面があれば、そのうち求めた太さに近い面を使う。600 以上の面が無ければ、代わりの字体の表（OS ごとに決めた家族の一覧）にある別の家族の太字を使うので、明朝の本の太字がゴシックになることがある（太字を合成しないためである）。代わりの字体の表にも太字の面が無いときは、細い面のまま出る。600 未満を求めたときは、指定の家族に太字の面しか無くても、その家族を使う。名前で指定した等幅の家族に太字の面が無いと、太字は等幅でない家族になることがある。代わりの字体の表のどの家族にも無い字は、システムと利用者の残りの字体すべてから言語を見ずに探すので、漢字が別の地域の字形になることがある。`px`・`pt` などの字の大きさには設定の字の大きさ ÷ 16 を掛け、`xx-small` から `xxx-large` は設定の字の大きさに対する割合で、`larger`・`smaller` は親の 1.2 倍と 1/1.2 倍で読み、`<big>` は `larger`、`<font size>` の 1〜7 は `x-small` から `xxx-large` として組む。プロパティの文法に合わない値の宣言は捨て、前の有効な宣言を残す。`html` と `:root` の規則は根の要素に効き、`rem` は根の要素の字の大きさ（設定の字の大きさに `html` の `font-size` を当てた値）になる。章の CSS が宣言しない family でも、本の CSS ファイルで後に書いた宣言の面を先に選び、この順には章の `<style>` の中の宣言を数えない。`unicode-range`・太さ・傾きを書き、`src` の `url()` が 1 つの WOFF・WOFF2 の面は、その範囲の字を組むときに初めてほどく。そういう面は、総称の `monospace` の候補にならない。選んだ面がほどけないときは指定の次の family で組み、その面を使う章の組版の結果に知らせを残す |
| color/background/border/padding/margin | 対応済み | ブロック方向マージン、ページまたぎ背景・枠線。行の方向の `margin` は祖先の分を足して行の両端を内側に寄せる（背景と枠は動かない。flex・grid の項目の余白は効かない）。枠も背景も無い要素の行の方向の `padding` も同じように足す（章のページの地になる `html`・`body` は背景があっても足し、リストの既定の余白は枠や背景があっても足す）。`ul`・`ol`・`menu`・`dir` は行の始まりを 1em、`dd` は 2em、`blockquote` は行の頭と終わりを 1em、既定で空ける。`li` の中の塊の画像は、この分を字下げしない |
| text-align/indent、line-height、letter-spacing | 対応済み | 両端揃えは単語間隔・文字間調整。本文の既定は両端揃えで、`line-height`・`text-indent`・`letter-spacing`・`word-spacing` の `px` や `pt` で書いた長さにも字の大きさと同じ倍率を掛ける。字間が 0 でないとき（設定の字間を含む）は、任意の合字（`liga`・`clig`・`dlig`・`hlig`）を使わない。`font-feature-settings` の指定はそのまま効き、必須の合字とアラビア文字の連なりは変わらない。本が `text-indent` を書かないとき、1 字の字下げは中央寄せでも末尾寄せでもない `p` の 1 行目にだけ付ける。`text-indent` の `each-line` は強制改行の後の行も字下げし、`hanging` は字下げする行としない行を入れ替える。割合の `text-indent` は行の長さの割合で、割合のまま子に継ぐ（`calc()` の中の割合も行の長さで解く。`min()`・`max()`・`clamp()` で割合に比例しなくなる値は `em` で解く）。`calc()` で割合に足す長さは 0.25px 刻みで ±2047px、割合は ±327% に収める。内在の幅を量るときは 0 とする。表の列の幅を量るときは `hanging`・`each-line` を見ず、今までどおり段落の頭の字下げを数える |
| writing-mode（本全体） | 対応済み | 縦横強制切替含む |
| writing-mode（要素単位の切替） | 対応済み | ブロック単位の方向切替ボックスとインライン切替（縦書きスパン／横倒し） |
| 縦書きの引用符 | 対応済み | `“”` は、字体が `vert` で縦用に替わる字形を持てばそれで、持たなければ `〝〟` の縦用の字形で、どちらも無ければ 90 度回して描き（本文の字と文字の位置は `“”` のまま）、`‘’` は 90 度回し、`text-orientation: upright` は回さずに立てる。 |
| text-combine-upright（縦中横） | 対応済み | |
| text-emphasis（圏点）、割注（class慣習） | 対応済み | 割注の中の画像は、割注の行の高さに数えない |
| 字の縁取り（`-webkit-text-stroke`・`-webkit-text-fill-color`・`paint-order`） | 対応済み | 太さは字の大きさが上限で、角は丸くつなぐ。影は字の塗りと線の形に落ちる。`opacity` を書いた字は塗りと線を別々に薄くするので、重なる部分が濃く見える。下線と傍点は `color` で描くため、`color` が透明だと出ない（仕様のとおり）。`@supports` はこれらの指定に対応と答える。`Page::ink_bounds` の矩形は線の太さを含まない |
| float/clear、段組み | 対応済み | 縦横両方、段内float。文字のブロックのfloatは、すぐ後ろの兄弟のブロックが `overflow` を `visible` 以外にしているときだけ横に並べる（番号のラベルと本文の形）。範囲外は、後ろが `overflow: visible` の段落の回り込み、右と左のfloatの組み合わせ、floatの中のfloat、`shape-outside`、行内のfloat、段組み・表・flex・grid の中のfloat（いずれもfloatを使わず縦に積む普通のブロックと同じに組む） |
| display:none、visibility、opacity | 一部対応 | visibility:hiddenは空間を保持、collapseは詰める。opacityは字と自分の背景に掛かる。`img`には効かず、子のある箱では子の字と絵が薄くならない。背景や枠のある箱では、背景・枠・字を別々に透かす |
| text-transform、small-caps | 対応済み | 小文字を縮小した大文字で組む（all-small-caps含む） |
| white-space、word-break、hyphens | 対応済み | `hyphens: none` の本は語を分けず、`manual` の本はソフトハイフンの位置だけで分ける。`auto` の本は、設定 `LayoutSettings::hyphenation` が `Off` でなければ、綴りから推測した位置でも分ける。指定の無い本は、この設定が `Auto`（既定）のときだけ、綴りから推測した位置でも分ける。`pre` は改行で行を分け、1 行より長い語を字の間で折り返し、最初の行に本文の字下げを掛けず、`break-spaces` は `pre-wrap` と同じに読む。本文の字（検索・読み上げ・文字位置が使う字）の空白は、CSS に関わらず `white-space: normal` の画面と同じで、空きになる改行とタブの並びは空白 1 つ、和字どうしの改行と行頭・行末の空白は本文に無い。`pre`・`listing`・`textarea` の要素の中は、改行もタブも書いたとおりの 1 字（CR と LF の組は改行 1 字）で、タブは画面では `tab-size` の位置まで送る。`Book::from_text` と `Engine::layout_text` も、渡した文字列の字を同じように本文に持つ。CSS だけで `white-space: pre` にした段落は、画面では行頭の空白とタブを CSS のとおりに描くが、本文では `normal` と同じ（行頭の空白は無く、改行とタブは空白 1 つ）なので、写し取ると書いたとおりにはならない。`pre` でない本文で、行に入らない全角の空白は、縦書きでも横書きでも行の外へ出し、次の行の頭に置かない（続く字が行の頭に置けない字のときを除く）。`pre-wrap` の行に入らない半角の空白も同じで、字形は幅 0 で残し（下線と選択の矩形も幅を持たない）、行の長さに数えない。空白を行の外へ出した行はそこで閉じる |
| vertical-align（super/sub） | 対応済み | sup/subのUA既定含む |
| list-style-type | 対応済み | 十進・英字・ローマ・漢数字・かな等。番号は `ol` ごとに数え、`start`・`reversed`・`type`・`li value`・`li type` に従う。横組みでは番号と黒丸の印の後ろに空白を 1 つ置く（縦組みは空けない） |
| page-break / break-before/after/inside | 対応済み | inside avoidは可能な範囲 |
| direction: rtl | 対応済み | text-alignのstart/endを反転して配置 |
| margin・padding の割合 | 対応済み | 4 辺とも（論理の書き方を含む）、包む箱の行の方向の内容の長さが基準で、縦組みでも同じ。表の中、flex・grid の項目より内側、浮かせた要素と固定の紙面の位置指定の要素より内側、行内の要素と画像の `padding` は、字の大きさに対して解く。`calc()` の中で割合と長さを混ぜた値も字の大きさに対して解く。flex・grid の項目の `margin` の割合は置き換えない |
| min/max-width/height、width/height | 対応済み | 表・画像。セルと列の `width: 0%` は指定なしと同じ。横組みの画像の `width` と、flex の項目の `width`・`min-width`・`max-width` の割合は、包む箱の内容の幅（flex の項目は版面の行の長さ）が基準。縦組みの幅の割合は紙の幅に対して解く。高さの割合は紙の高さに対して解く。画像の `min-*`・`max-*` は、大きさを片方だけ指定したときは比を保ってもう片方を出し直し、両方指定した箱は辺ごとに切り、下限が上限より大きければ下限が勝つ。HTML の属性だけの大きさは、下限で広げる時も上限で縮める時も比を保つ。`max-width`・`min-width` の割合は `width` と同じ基準で、`max-height`・`min-height` の割合は紙の高さが基準。表は、表の行の説明のとおり |
| border-radius、text-decoration-style、object-fit | 対応済み | 角丸描画、波線・破線・点線・二重線と装飾色・太さ、object-fit/positionの切り抜き・レターボックス。`text-decoration` の一括指定は、線の有無・種類・色・太さを読み、書かなかった欄を初期値に戻す（ほかの一括指定も同じ） |
| @media / @supports | 対応済み | ページ寸法・向き・縦横比・解像度等で評価。`prefers-color-scheme` は `LayoutSettings::color_scheme`（既定は light）で答える。色の `light-dark()` と画像の `picture/source`（`media`）も、この配色に従う。`light-dark()` は配色の設定の側を取る。`html` より内側の要素に `color-scheme: light`・`dark` を書くと、その要素と中身はその側になる。紙の地はアプリが塗るので、`html` 要素の `color-scheme` と `<meta name="color-scheme">` は読まない。CSS の仕様では指定の無い要素は明るい側になるが、ここでは設定に合わせる。色を書けない性質の `light-dark()` は、宣言ごと捨てる。`picture` の `source` の `media` は組版だけが評価し（`Book::chapter_images`・検索・読み上げは `media` の無い候補を使う）、SVG の中の色と `<style>` には配色の置き換えをしない。supportsは実装済みプロパティで判定 |
| @import・外部url() | 対象外 | 外部取得をしない設計。内部参照のみ |
| アニメーション/トランジション | 対象外 | 方針としてデータ公開はしない。静的組版では最終状態で表示 |
| flex/gridレイアウト | 対応済み | flex方向・折り返し・justify/align・grow/shrink・order・gap、gridのfr/%/auto/repeat/minmax・span。縦書き本では軸を転置。縦組みの flex の項目の `height` の割合と、行に並べる flex の `flex-basis` と、`column-gap`・`gap` の列の間の割合は、入れ物の行の方向の長さが基準。縦組みの行に並べる flex は、主の向きの下限と上限に `min-height`・`max-height` を使う。段組み（`column-count`・`column-width`）の段の間の割合は、段を持つ箱の行の方向の内容の長さが基準。`row-gap`・`gap` の行の間の割合は、入れ物の積む向きの大きさを長さで指定したときはその内容の長さが基準で、指定が無いか割合なら 0 にする（grid は、0 で置いて出した高さに割合を掛けて並べ直し、入れ物の高さは変えない）。入れ物は自分と外の箱の余白を当てないので、その長さは版面の行の長さ |

## 固定レイアウト・コミック

| 機能 | 状態 | 備考 |
| --- | --- | --- |
| pre-paginated検出 | 対応済み | 全体・spine項目単位 |
| ページ寸法・画像参照・見開き左右 | 対応済み | |
| 見開き配置計算 | 対応済み | `fixed_layout_spreads`、center単独、右綴じ |
| CBZ取り込み | 対応済み | 自然順、ComicInfo題名・右開き |
| 画像ページの表示リスト化 | 対応済み | `fixed_layout_spread_page`／`fixed_layout_spread_pages`／`fixed_layout_single_page`。リフローと同じ `Page`（`ImagePlacement`）を `FixedPageLayout` の `page` に入れ、描けなかった物は `warnings` で返す。復号は組版と同じ経路・同じセキュリティ上限（SVG含む）。復号の合計が上限に届くと、`fixed_layout_spread_pages` は空の見開きを返さず、`ErrorKind::LimitExceeded` を返す。`href`・`alt`・intrinsic寸法保持 |
| 画像のない固定ページ／復号失敗 | 対応済み | 基本の表示リスト化では空ページ（反対側と全体は失敗しない）。`BookSession::fixed_layout_spread_page_typeset`／`fixed_layout_single_page_typeset` ではテキストのみ章を宣言寸法で組版して配置へ拡大縮小しリンクも載せる。元の固定配置そのものの再現ではない |

## メディアオーバーレイ

| 機能 | 状態 | 備考 |
| --- | --- | --- |
| SMIL解析 | 対応済み | クリップ・断片・文字オフセット・音声パス |
| 時刻→区切り | 対応済み | `Book::overlay_clip_at_time` |
| 位置→区切り | 対応済み | `Book::overlay_clip_at_position` |
| 次の区切り・前の区切り | 対応済み | `Book::next_overlay_clip`・`previous_overlay_clip` |
| 最初の区切り | 対応済み | `Book::first_overlay_clip` |
| 位置より後の区切り | 対応済み | `Book::overlay_clip_from_position` |
| 音声再生・ハイライト追従UI | アプリ側 | このライブラリは変換APIまで |

## 読書アプリの機能との突き合わせ（Hayate Reader を例に）

| アプリの機能 | このライブラリの支援 | 状態 |
| --- | --- | --- |
| 縦書き・右綴じ自動判定 | vertical＋page_progression | 対応済み |
| 縦横切替（本ごと） | writing_mode強制 | 対応済み |
| 文字サイズ・行間・余白・文字間 | LayoutSettings | 対応済み |
| フォント選択（同梱・端末） | ユーザーフォント読み込み＋一覧、欧文の字体（`latin_font_family`）、本の字体指定の置き換え（`override_css_font_family`） | 対応済み |
| ルビ表示/非表示 | `ruby_visible` 設定 | 対応済み |
| テーマ（ライト/ダーク/セピア/カスタム） | LayoutSettings の色（`background_color`・`override_css_color` など）と利用者のスタイルシート（`user_css`） | 対応済み |
| 見開き/1ページ、中央余白 | spread_layout | 対応済み |
| 目次の現在章印 | toc_entry_at | 対応済み |
| 位置スライダー・残りページ・% | reading_progress＋page_progress_in＋組版キャッシュ | 対応済み |
| 本文検索 | 正規化・正規表現・ルビの読み含む | 対応済み。章範囲・件数上限・ストリーミング（`search_each`、途中停止可）。`readings` でルビの読みでも探し、当たりの範囲は親の字の全体になる。`fold_kana` はひらがなとカタカナを同じに見る指定で、本文と読みの両方に効く。点だけの読み、`rtc` の第 2 の読み、片方の親の字と別の読みをまたぐ語は探せない。`fold_diacritics` は記号付きの字を基の字と同じに見る指定で、アラビア文字とヘブライ文字の母音記号は付いていなくても当たり、日本語の濁点と半濁点は区別する。`whole_words` は UAX #29 の語の境で始まって終わる当たりだけを返す指定で、漢字とひらがなは 1 字ずつを語と見る。読めなかった章があるか途中で打ち切ったときは、当たりが無くても本に無いとは限らないので、結果の `unread` と `stopped` を確かめる。打ち切った続きは、最後の当たりの範囲を `after` に入れて探し直すと取れる。 |
| 開かずに読む書誌 | 対応済み | `open_info`（EPUBはcontainer/OPFと表紙、画像のzipは目録・ComicInfo・1ページ目）。`OpenOptions::with_navigation` で目次と章の一覧も返す |
| 著者役割・表示 | 対応済み | opf:role／refining meta（refines優先・最後優先・不正値は役割除去）、shared-format規則で正規化 |
| 表示設定（辺別余白・最大行長） | 対応済み | `margin_top`等、`max_line_length`（超過分は両側余白へ）。綴じ側の余白は辺別余白とページの平行移動で広げる |
| 注ポップアップ | footnotes API | 対応済み |
| リンク・注のキー選択 | LinkArea＋リンク一覧 | 対応済み |
| 画像拡大 | image_at_point＋原寸情報 | 対応済み |
| コミック右開き・方向切替 | page_progression＋見開き配置 | 対応済み |
| 読書記録・同期 | CFI＋注釈JSON＋キャッシュ | 対応済み |
| 読み上げ | `speech_segments`（文の範囲を返し、`from`・`to` に本の中の位置を渡して読む範囲を選べる） | 対応済み |
| 辞書引き | Book::dictionary_context | 対応済み |
| 見開きを1ページずらす・綴じ方向切替（本ごと） | `FixedSpreadOptions`（shifted／direction上書き、宣言済みpage-spread左右の反転含む） | 対応済み |
| 固定レイアウト表示（窓に収める／幅に合わせる／縦に続ける） | `fixed_layout_spreads`・`fixed_layout_width_placement`・`fixed_layout_scroll_placements` | 対応済み（配置計算まで。表示の切り替え、見開きにするかの判断（`Rendition::spread`）、拡大カメラ・パン操作はアプリ側） |
| しおりの抜き書き・見出し | `Book::text_in`＋`Book::heading_at`（番号だけの見出しに上位を添える） | 対応済み |
| キーボード/スワイプ/フルスクリーン | UI操作 | アプリ側 |
| ファイル関連付け・ウィンドウ復元 | OS連携 | アプリ側 |

## CSS対応の内訳

EPUB CSSプロファイルと電子書籍で使われるCSSを棚卸しし、
穴を埋めた結果。近似は理由と範囲を明記する。

| 領域 | 対応 | 備考 |
| --- | --- | --- |
| セレクタ（属性 = ~= \|= ^= $= *=、i/s修飾子） | 対応済み | 要素メタデータ事前走査（属性32・ノード20万上限） |
| 疑似クラス（first/last/only-child・of-type、nth-* と of S、empty、root、link、not/is/where/has） | 対応済み | :has複合セレクタは後続兄弟・子孫候補の祖先経路を復元して判定（候補内の入れ子:hasは近似） |
| 疑似クラス `:lang()` | 対応済み | いちばん近い言語の属性（自分から根へ向かって最初に `xml:lang`・`lang` を持つ要素）との前方一致で決める。同じ要素では `xml:lang` が先。その要素の値が合わなければ、外側の要素は見ない。`lang=""` は言語が不明の印で、どの `:lang()` にも合わない（漢字の字形では、空の値は外側の要素に任せるので、扱いが違う）。`:lang(a, b)` と `*-` の形は未対応 |
| 要素の言語（`xml:lang`・`lang`） | 対応済み | 漢字の代わりの字体の地域（日本・韓国・簡体字・繁体字・香港）を要素ごとに決め、子へ引き継ぐ。本の言語と設定の既定の言語に勝つ。同じ要素では `xml:lang` が先。`en` のように地域を決めない値と空の値は、漢字の地域では外側の要素のままにする。地域を決める言語の中でも、`en` など別の言語だと分かる要素の中では、欧文と共用の約物（`…`・`—`・引用符）だけの語を地域の家族で組まず、欧文の約物のまま組む（空の値、読めない値、`und` などは何も言わない）。言語の付いていない英語の文は、外側が日本語などの本の中では、欧文と共用の約物だけの語（単独の `—` や `…`）が全角の字形になることがあり、これは残る制限である。`all` では消えない。章の根の `<html>` と `<body>` の言語も読む。ルビの中（`rb`・`rt`・その中の要素）に付いた言語は、それぞれの字に効く。KFX・FB2・Markdown は章に要素の言語を出さないので、本の言語で決まる |
| 兄弟結合子（+、~）、名前空間接頭辞 | 対応済み | 要素・属性とも名前空間URIで一致判定（`*|`・`|`・既定`@namespace`含む） |
| 疑似要素（::before/::after content、::first-line、::first-letter、::marker） | 対応済み | 生成文字は注釈扱いで文字範囲・検索を汚さない |
| content（文字列・counter/counters・attr・open/close-quote） | 対応済み | @counter-style含む。`content: url(...) / "alt"`はalt文を表示し、代替テキスト部は描画しない。擬似要素でない要素の`content: url()`は絵にせず、代わりの字を字として組む。`image-set()` も `url()` と同じく絵として扱う |
| 値・関数（calc/min/max/clamp、varとカスタムプロパティ） | 対応済み | var再帰は深さ上限つき |
| 色関数（rgb/hsl/hwb/lab/lch/oklab/oklch/color/color-mix、名前付き148色） | 対応済み | Lab/LCHはD50→Bradford適応→D65で変換 |
| 単位（vw/vh/vmin/vmax、sv*/lv*/dv*、ch/ex/cap/ic/lh/rlh） | 対応済み | lh/rlhは行高から解決。ch/ex/cap/icはCSS解決時点で字形計量を持たないため比率近似（0.5/0.5/0.7/1.0em） |
| 配置（position relative/absolute/fixed/sticky、inset、z-index） | 対応済み | 絶対配置はページ箱基準（包含ブロック近似）。stickyはスクロールのないページ組版では静的配置が正しい挙動 |
| transform（translate/rotate/scale/skew/matrix）とorigin | 対応済み | rotateX/rotateY/rotate3d/matrix3dは正射影（短縮）で近似。perspective・preserve-3d・backface-visibilityは未対応。インラインは字形セル単位 |
| 描画（box/text/drop-shadow、linear/radial/conicグラデーション） | 対応済み | |
| background-image（内部参照・data URI）とsize/position/repeat | 対応済み | 外部URLは取得しない。data URIは64MiB上限。コンマで重ねた背景は、書いた順を上からの順にして 16 枚まで描く。16 枚より下の層があるときは、章ごとに 1 回、警告で知らせる。1 つのグラデーションの色の止まりは 1,024 個までを使い、超えた分は最後の 1 つを残して省き、章ごとに 1 回、警告で知らせる。大きさ、位置、繰り返し、混ぜ方の値が層より少なければ、先頭から繰り返して当てる。グラデーションの層も大きさ、位置、繰り返しに従い、書かない辺は箱の辺に合わせる。背景色とグラデーションを両方書くと、色の上にグラデーションを重ねる。`background-clip` と `background-origin` は層ごとに従い、`background-attachment` はどの値も `scroll` として扱う。`clip-path` を指定した箱でも `background-clip` は内側の箱で切り、切り抜きの形は枠の外側の箱を基準にする。ページや段で切れた箱の背景は切れ目をまたいで模様を続け、`box-decoration-break: clone` を指定した箱では断片ごとに描く。`background-clip` の `text`（`-webkit-background-clip` を含む）は字の形に切らずに箱全体を塗り、字を透明にする指定があっても字を見せる。透明な `color` を親から継いだだけの要素にこの指定を書いた場合は、字は透明のままになる。`background-repeat` の `space` は端の 1 枚を箱の端にそろえて間を空け、`round` は整数の枚数がちょうど入る大きさに直す。読めない値を書いた背景の宣言は捨てて、前の宣言の値を使う。表、行の集まり、行、列の集まり、列、マスの背景は、`url()` の絵とグラデーションも描く。行と行の集まりの絵は行の箱、列と列の集まりの絵は列の箱を基準に置き、マスごとに切って描く。表の絵は、1 つの表で 131,072 個の項目までを描き（止まりの多いグラデーションは 16 個を 1 個に数える）、超えた分は省いて、章ごとに 1 回、警告で知らせる。ただし、表を囲む箱の背景の絵はまだ出ない。`image-set()`（`-webkit-image-set()`）は、2 倍を上限に一番高い解像度の候補を使う。読めない `type()` を書いた候補と画像でない候補は飛ばし、`<img>` には効かない。0 以下の解像度か読めない字句を書いた `image-set()` の宣言は読まず、前の宣言の値を使う。使える候補が無ければ、`content` は代わりの文を出し、背景などには画像が出ない。候補は先頭の 32 個までを読んで後ろは誤りも見ず、`image-set()` の中の勾配は描かない |
| border-image、outline（offset含む）、border各辺・角丸各角 | 対応済み | border-imageは9スライス（slice割合・repeat/roundの辺タイル、中央は描かない）。border-image-width と outset は指定どおりに置き、幅を書かない箱では枠の幅を使う。グラデーションの枠の画像も画像と同じように 9 つに切り、単位の無い切り幅は画像の画素の数として読む。破線・点線・二重線は近似描画 |
| filter（blur/brightness/contrast/grayscale/sepia/opacity/drop-shadow等）、backdrop-filter、mix-blend-mode、mask、clip-path基本形、isolation | 一部対応 | 切り抜き合成で実装。maskはグラデーションとmask-imageに対応し、不透明度で隠す（mask-mode: luminanceと書くと明るさも掛ける。重ねた指定は1枚目の値を使う）。画像は箱全体へ伸縮。mask-size/repeat/position・mask-border、文字へのmask-imageは未対応。clip-pathのinset()のroundは、4隅と縦横が同じ長さのときだけ角を丸める（隅ごとの違う値、/で分けた楕円の角、%は直角になる）。rect()のroundとxywh()は読まない。子のある箱では、filterは字にだけ掛かり子の絵と背景に掛からない。字のある箱のclip-pathとmaskは字1つずつの欄の形で掛かる。mix-blend-modeは背景と絵だけを混ぜ、重なる子は子ごとに混ざる |
| テキスト（text-overflow、overflow-wrap、line-break、text-justify、text-align-last、hanging-punctuation、word-spacing、quotes、unicode-bidi、text-orientation） | 対応済み | hanging-punctuationは、`first` がブロックの最初の整形行の頭の始め括弧・引用符（一般カテゴリが Ps・Pi・Pf の字と `'`・`"`）を行の外へ出し（`::first-letter`・`initial-letter` の字は出さない。行頭の字下げに使う本があるので全角の空白は出さない）、`force-end`・`allow-end`・`last` が行末の句読点のぶら下げ。`first` だけを書くと行末はぶら下げない（以前は `none` 以外の値がすべて行末のぶら下げになった）。読めない値の宣言は捨てる。表のセルの中では、`first` と `text-indent` の `hanging`・`each-line`・割合は、セルの要素（`td`・`th`）の値（継いだ値を含む）に従い、行末のぶら下げは今までどおり効かない。line-break: looseは小書き仮名・長音等の行頭を許容。`line-break: anywhere` は、禁則や `word-break: keep-all` より優先して、字のまとまりの間のどこでも折り返す。幅のある字が 32 字を超えて続くまとまりは、32 字ごとに分ける。text-spacing-trim（space-all/space-firstで約物詰め無効化）・約物詰め（太字・色・リンクなど要素の境をまたいで詰める。余白・枠・詰めのある行内の要素の辺、ルビ・割注・縦中横との境は詰めない）・text-autospace（no-autospace）和欧間隔・text-wrap（nowrap/balance/pretty）・tab-size・orphans/widows・initial-letter（字形拡大のみ、回り込みなし）に対応。`line-break`・`hanging-punctuation`・`text-align-last`・`white-space: nowrap`・`text-wrap`・`overflow-wrap` は飾りの無い段落にも効き、行頭禁則の表には `‼ ⁇ ⁈ ⁉ 〃 ゟ` とハイフン類が入っている。`text-orientation` の `upright`・`sideways`・`mixed` は縦書きの字の向きに使い、見出しは次のブロックの先頭の行と同じページに置く |
| フォント（font-variant系、font-feature-settings、font-kerning、font-stretch、font-variation-settings、@font-feature-values） | 対応済み | featureはOpenTypeタグへ写像。variationは登録軸を写像、カスタム軸は字形の整形に渡す経路がなく落とす。@font-face unicode-range（範囲外はfont-family次候補へ。文法に合わない項目が1つでもあれば記述子を無いものにする）。同じ family の面は、後の宣言から順に、字ごとに範囲に入る面を選び、範囲に入っても字形が無ければ同じ family の次の面へ進む。太さと傾きの指定が同じ面の中に範囲の無い面があると、それより前に宣言した面は引かない。空白も範囲を見て面を選ぶ。範囲の中の字で始まる合字は、後ろの字が範囲の外でも、その面の合字のまま出る。範囲は、基の字と結合文字のような字形のまとまりごとに最初の字で見るので、結合文字だけが範囲の外でも、前の字と同じ面で組む。システムや利用者の字体があるときの太字は、並びの中の太字の無い本の家族を後に回して、先にそれらの太字で組む。斜体を頼む字を本の字体の面で傾けて見せるかは、その面の `@font-face` の `font-style` で決め、`font-style` の無い宣言では字体の中身に従う。ほかに font-display（同期読込のため全値block相当）・font-stretch記述子（解析のみ、面選択には未使用）に対応。font-familyは、先頭の字体が実行環境に無いとき、後ろの指定から最初にある字体か総称（serif・sans-serif・monospace）を使う。引用符の無い `ui-serif`・`fangsong` は serif、`system-ui`・`ui-sans-serif`・`ui-rounded` は sans-serif、`ui-monospace` は monospace として読み、`math`・`emoji` は飛ばす（本が同じ名前の字体を持ち読める場合は、その字体を使う）。font-paletteの字形パレット選択は描画経路がなく未対応 |
| ボックス（box-sizing、overflow切り抜き、aspect-ratio、padding各辺） | 対応済み | flex/grid・方向切替・通常ブロックすべて内側余白を適用 |
| flex/grid細部（align-content、place-items、grid-area、grid-template-areas、auto-flow dense/column、明示配置） | 対応済み | |
| 表（table-layout、border-collapse/spacing、caption-side、empty-cells） | 対応済み | |
| @page（margin・マージンボックス）、@namespace、@property、@layer、@container、@scope | 対応済み | @page四辺marginを辺別に適用し、設定の余白があればそちらを使う（名前付き@page・`page:`指定・:firstに対応し、:left・:rightは`first_page_side`を指定したときだけ当てる。:blankは未適用）。@layerは宣言順・無名層・入れ子・!important反転まで、@scopeはルート/リミット/近接度まで、CSSネスト（&・暗黙子孫・入れ子at規則）に対応。@containerサイズはページ箱で評価（要素箱ではない）、style()クエリは継承カスタムプロパティで評価 |
| font-size-adjust | 対応済み | `none`、数、`from-font` と、量の `ex-height`（既定。表に x の高さが無い字体は「x」の字の囲みから量る）・`cap-height`・`ch-width`（「0」の送り）・`ic-width`（「水」の送り）・`ic-height`（「水」の縦の送り）。字ごとに選んだ字体の量で大きさと送りを掛け直し、量れない字体の字はそのままにする（量と字の大きさの比が 0.05 未満の字体も量れない扱い）。掛け直した大きさは 1px から `font-size` の上限に収め、値が 0 でも字は 1px で描く。`from-font` を継いだ子は、指定した要素の字体の並びの最初の面で量った数を使う。`em` などの長さと `line-height` は指定の大きさで解く。ルビの大きさは親文字の指定の大きさから決め、ルビの字も同じ指定で掛け直す。`svg` の中の字には、この指定は効かない |
| hyphenate-limit-lines | 対応済み | `no-limit` か整数。ハイフンで終わる行が続けてこの数になったら、次の行では語を分けずに送る（行が 1 語だけのときは分ける）。`U+00AD` の分割も数える。段落が変われば数え直し、段やページをまたいでも続けて数える |
| list-style（position・image）、accent/caret-color、text-underline-offset、text-underline-position | 対応済み | `text-underline-offset` の長さは、横書きでは字のベースラインから、`text-underline-position: under` と縦書きでは字の箱の端から下線まで。`auto` は今までどおり字の大きさの 0.1 の隙間。割合は要素の字の大きさに対して解いた長さで子に継ぐ。長さは 0.25px 刻みで ±2047px に収める。`left` は縦書きの側線を左に置き、`from-font` は `auto` と同じ。リンクの下線にも効く（リンクの最初の字の値を使う）。`left` の側線があるときは、上線を右に引く。縦書きの `auto` は、要素の言語（`lang`）が中国語なら左、ほかは右に引く（仕様の参考の既定のスタイルに合わせる）。`right`・`left`・`under` の指定があればそちらに従う。list-style-imageはインライン画像マーカー（読めなければ記号）で、`ul`・`ol` の指定を項目が継ぐ。文字列マーカー・symbols()にも対応 |
| EPUB CSSプロファイル別名・論理プロパティ | 対応済み | `-epub-`等の接頭辞を正規化（-epub-text-orientation等）。inline-size/block-size・border-inline/block・float/clear: inline-start/endを書き方向で解決。text-emphasis詳細（記号・色・位置）・full-width変換・column-span/rule・hyphenate-character/limit-chars・break recto/verso（白ページ挿入）に対応。break: columnの段内適用は未対応 |
| @keyframes / アニメーション | 対象外 | 対応しない方針。静止状態で表示 |
| 外部接続を要する値（外部url取得） | 対象外 | ネットワーク通信をしない設計。内部参照のみ解決 |


## 残る対象外・未対応の理由

- 固定レイアウト元の固定配置再現: テキストページは宣言寸法で
  組版して拡大縮小する。要素ごとの絶対配置再現は組版モデル全体の
  変更になるため未対応
- 段より広いfloat・横書き右floatの段組み割り込み: floatの下から
  段組みを始める近似のまま
- 英文ハイフネーション辞書: 辞書なし保守規則＋ソフトハイフン。
  辞書同梱は容量とライセンスの判断が要るため未対応
- MathML近似テキスト: 表示はボックス組版、検索・位置用テキストは
  `a/b`・`x^2`形式の近似（alttext優先、mphantom/annotation非表示）
- `col`/`colgroup`の列幅指定、text-box-trim/edge、
  color-scheme/forced-color-adjust:
  電子書籍での使用頻度と組版モデルへの影響から未対応
- details/dialogの閉状態: 本として読めるよう内容を表示する
- エスケープを含めて書いた at-rule の名前（`@\66 ont-face` など）は認識せず、その規則は無いものになる
- `<base>` は章の中の `href` を持つ最初の 1 つ（`<head>` の外に書いた物も含む）を使い、画像、リンク、スタイルシート、字体の相対の参照をそこからたどる。目次の文書の `<base>` はその文書のリンクに効く（NCX には無い）。本の外を指す `<base>` のとき、相対の参照は外の URL になり、画像と CSS は読まない。1 つの HTML の本と Web の保存では、外を指す `<base>` はリンクにだけ使い、章の XHTML には書き換えた後のリンクを持つ（`<base>` は残さない）。`#` だけのリンクは、`<base>` があっても同じ章の中を指す。土台は章のフォルダを付けた後で 1,024 バイトまで、書き換えで増える量は元の文書の長さに 1 MiB を足した量まで。長すぎる土台は使わない。本文の参照が上限より多く増える章は、本文も `<link>` と `<style>` も `<base>` なしで読む。それ以外のスタイルシート、目次、1 つの HTML の本は上限に届くまで書き換える。どれも `LimitReached(Limit::BaseReferences)` で知らせる。

- スクリプティング: WebViewなし設計と両立しない。本文可読性は保証
- DRM: 復号鍵を持たない
- 外部リソース取得: ネットワーク通信をしない設計
- アニメーション、audio/video/formのデータ公開:
  方針として対象外（フォールバック文・poster・値の
  表示は従来どおり）。再生・対話そのものはアプリ側の仕事で、
  音声と動画のファイルは `Book::resource`・`Book::open_resource` で読める

## 追加形式・支援API（2026-12-08、2026-12-09最終監査で更新）

形式の解析器は、形式ごとの Cargo の feature が有効なときだけビルドに入り、無効な形式を開こうとすると、feature の名前を入れた `Unsupported` を返す。
`cfi`・`notes`・`media_overlay` は `epub` を有効にしなくても使えるので、`aozora` だけを有効にしたビルドでも EPUB CFI がある。

| 機能 | 状態 | 備考 |
| --- | --- | --- |
| 単体HTML | 対応済み | title/style/見出し目次 |
| Markdown | 対応済み | front matter・表・コード・リスト |
| FB2 | 対応済み | 章・著者・表紙・埋め込み画像 |
| RTF | 対応済み | 段落・太字・斜体・Unicode／コードページエスケープ・題名／著者・表（セル幅・見出し行・横／縦結合）・PNG/JPEG画像（shppict/nonshppict重複除去）。EMF/WMFメタファイルは主要レコード（図形・パス・テキスト・DIB・ペン／ブラシ／フォント・変換）をSVG化。未対応レコードは読み飛ばす |
| DOCX | 対応済み | 見出し・太字・斜体・リンク・表・画像・題名／著者。マクロ・外部参照は実行／取得しない |
| ODT | 対応済み | 見出し・リスト・表・リンク・画像・題名／著者 |
| XPS/OXPS | 対応済み | FixedDocumentSequence順のFixedPage章、Glyphs本文、画像、Pathベクタ描画（略記ジオメトリ・単色／グラデーションブラシ・変換）のSVG化 |
| MHTML | 対応済み | multipart/relatedのHTML・画像・CSS。Content-Location／cid参照を格納名へ書き換え、外部参照は取得しない |
| WARC | 対応済み | response/resourceレコードのHTTP応答（chunked・gzip本文、.warc.gz含む）を章・画像化。外部参照は取得しない |
| CHM | 未対応 | ITSF＋LZX圧縮HTML。MIT表示の純Rust実装libchmはあるが、旧版がLGPLのchmlib Cソースを同梱し、純Rust版も「port artifacts」「reference decoder」等のコメントから翻訳由来の可能性を排除できないため採用しない。lzxd（MIT/Apache）＋自前ITSFの道は残るが、検証用CHMの自前生成手段が未確保のため明示エラー |
| PalmDOC PDB | 対応済み | `TEXtREAd`の無圧縮/PalmDOC圧縮。BOOKMOBI入りはMOBIとして開く |
| eReader PDB | 対応済み | `PNRdPPrs`、DRMなしのみ（DRM版は明示エラー）。無圧縮/PalmDOC/zlib、PML（章・太字／斜体・脚注・サイドバー・リンク・画像）、PNG画像レコード、メタデータレコード |
| DjVu | 未対応 | 対応しない。解析器が1.0の候補版のまま版を重ねており、保守の状況を見通せないため、対応を外した。`.djvu`・`.djv` は、対応していない形式のエラー（`ErrorKind::Unsupported`）にする |
| PDF | 対応済み（抽出型） | lopdf（MIT）オブジェクト層＋自前抽出。ToUnicode対応テキスト、目次、メタデータ、埋め込み画像（DCT/Flate）を固定レイアウトページ化。ベクタ描画（m/l/c/v/y/h/re、S/s/f/f*/B/B*/b/b*/n、rg/RG/g/G/k/K、w、cm、q/Q、W/W*クリッピング、gs透明度、d破線、J/j/M線端・結合、cs/CS/sc/scn色空間、sh軸方向・放射シェーディング、タイル／シェーディングパターン、Form XObject再帰）はページごとSVG化して章に掲載（演算子・点・パス数・SVG容量・クリップ数・定義数・Form深さ／回数・パターン回数に上限、超過分は切り捨て）。ソフトマスク（SMask、Alpha/Luminosity）、ブレンドモード（BM）、メッシュシェーディング（ShadingType 4-7。Coons／テンソルパッチは双三次曲面を細分し角色を補間、辺再利用フラグ1〜3にも対応）にも対応。空パスワード暗号化は開ける（テスト固定）、実パスワード付きはエラー、DRM解除なし |
| CB7（7zコミック） | 対応済み | sevenz-rust2（Apache-2.0）でLZMA/LZMA2/Copy。ComicInfo（題名・シリーズ巻数・著者・言語・既定右綴じ、Manga=Noで左綴じ）・自然順・上限はCBZと同じ。暗号化はエラー |
| CBR（RARコミック） | 未対応 | 対応しない。解析器の保守の状況と、細工した書庫で最大1GiBの確保が起きる上限の問題から、対応を外した。`.cbr`・`.rar` は、対応していない形式のエラー（`ErrorKind::Unsupported`）にする |
| 素のZIP | 対応済み | Hayate Readerと同じ見分け方（見本は `tests/vectors/zip-kind.json`）。青空文庫のテキスト1つ（挿絵つき）・単独のテキスト・コミックを開き、複数のテキストで決められないzipと中身のないzipはエラー |
| 青空文庫の変換 | 対応済み | Hayate Readerの変換を移したもの。章のHTML・題名・著者・識別子・目次が、Readerの出力と1バイトずつ一致することを `tests/aozora_reader.rs` で確かめる。ルビ・見出し・字下げ・字詰め・地付き・地から上げ・傍点と傍線・縦中横・上付き下付き・割り注・罫囲み・返り点と送り仮名・同行見出しと窓見出し・JIS X 0213の外字・横組み・写真とキャプションを扱い、未知の注記は本文に出さず捨てる。既定のスタイルのうち `box-decoration-break` は背景の模様にだけ解釈し、`text-underline-position`・`inline-size: fit-content` は解釈しない |
| 青空文庫の挿絵注記 | 対応済み | 注記が指したZIP内の画像だけを、テキストと同じフォルダから読む。先頭のバイトでpng・jpeg・gif・webpと確かめ、1枚64MiB・合計768MiBまで。章の中の参照は項目の名前をパーセント符号化したもの |
| WebP/GIF/BMP/SVGZ描画 | 対応済み | GIFは先頭フレーム（アニメーションは対象外）。CBZ/CBT/CB7内のWebP・SVG・SVGZページも同じ経路 |
| AVIF | 未対応 | 縦横のみ読む。画素は復号せず、画像は描かない（組版は画像だけを捨て、ページと本は残る）。縦横は`ispe`の箱から読む（HEIFも同じ）。復号器の公開から日が浅く、動かすのに新しいRustが要るため、復号を外した |
| MOBI/AZW3 | 対応済み | DRMなしのみ（DRM付きはエラー）。PalmDOC/HUFF圧縮、EXTH、NCX、KF8再構成、二重形式。FONTレコード対応（zlib＋先頭1040バイトXOR難読化。鍵はレコード内蔵でDRMではない）。`kindle:flow:` が指す SVG のページに入った絵は、描かない |
| KFX (Kindle Format 10) | 対応済み | DRMなしのみ（DRM付きはエラー）。Ionバイナリ＋CONTコンテナ自前実装。メタデータ・読み順・ストーリーライン（表・脚注・サイドバー・図・行内）・スタイル・目次・画像。固定レイアウト検出とページ画像化、印刷レプリカの埋め込みPDF経路に対応。辞書は対象外。断片形式KFX-ZIP（複数CONT）はローカルシンボルを名前で統一して統合（名前の無いものはCONTごとに別ID）。ルビは、読みだけを持つ別のエンティティを、本文の位置の範囲から引いて `<ruby>` に再構成する。リンクや書式の範囲がルビと交わるときは、ルビを割らずに、リンクと書式をルビの外側で切って入れ子にする。内部リンクは、章のファイル名と要素の ID で結び、リンク先の要素の中の位置は使わずに要素の先頭へ飛ぶ。ページの向きは記号 375 を右から左として読み、表紙はメタデータが名指しする画像にする。固定レイアウトの見開きの本では、メタデータの `yj_double_page_spread` が立ち、章が 2 ページを出すときに、ページの向きから左右を決めて入れる。目次は項目の深さを `level` にして入れ子のまま読み、出版日はメタデータの `issue_date` から読む。既存実装はGPL-3.0のため不採用 |
| アクセシビリティツリー | 対応済み | 役割・見出しレベル・ルビ読み・画像alt |
| 辞書引き | 対応済み | 単語境界＋原形候補（形態素解析はアプリ側） |
| 検索ハイライト一括・文脈 | 対応済み | |
| SSML書き出し | 対応済み | 章単位・全編。文ごとに SSML の`<mark>`（文の位置の目印）・`<s>`・break を出し、ルビは`<sub alias>`で読みに置き換え、括弧の中の句点では文を切らない |
| LIT（Microsoft Reader） | 対象外 | 対応しない（方針）。明示エラーにする。ITOL/ITLS＋LZX＋バイナリHTML、販売本はDES DRM、通常の無料・自作本もDESで封印（sealed、鍵はファイル内蔵）。2012年終了形式 |
| CBT（tarコミック） | 対応済み | `.cbt`／`.tar`／gzip版。ustar・GNUロングネーム・pax path、チェックサム検証、ComicInfo、自然順、上限はCBZと同じ |
| FBZ | 対応済み | ZIP内のFB2を開く |
| Readium WebPub | 対応済み | `.webpub`（manifest.json＋読み順XHTML/HTML/TXT、目次、表紙、RTL）。外部URLの章は取得せず除外 |
| 軽量マークアップ | 対応済み | reStructuredText（`.rst`）・Org（`.org`）・AsciiDoc（`.adoc`）・TeX（`.tex`）。見出し・リスト・強調・等幅ブロック・題名／著者。includeやマクロは実行しない |
| Apple Books `.ibooks` | 対応済み | EPUB互換ZIP（mimetype `application/x-ibooks+zip`）としてEPUB経路で開く。iBooks Author作業ファイル`.iba`は独自レイアウト形式のため明示エラー |
| Google Play Books | 対応済み（整理） | 固有の読書形式はなく、取り込み・配布はEPUB/PDF等。このライブラリのEPUB/PDF経路で扱う |
| 表紙抽出・サムネイル | 対応済み | `cover_image`（寸法・メディア型・バイト列）、表紙／ページ／任意画像のPNGサムネイル（拡大なし、組版と同じ復号経路と上限） |
| DRM・独自形式の明示エラー | 対象外 | `.azw4`（PDFラッパーDRM）・`.azw1`/`.tpz`/`.topaz`（Topaz DRM）・`.acsm`（Adobe DRMトークン）・`.lrf`（Sony BBeB）・`.cba`/`.cbc`（ACE/ComicBookCollection独自コンテナ）・`.iba`。DRMなしの読書経路が無いため明示エラー |
| KFX辞書 | 対象外 | SQLite＋暗号化断片で、DRMなし読書経路として実装できない |
| Amazon生成KFXの実ファイル検証 | 未実施 | サンプル素材は自前生成のみの方針のため、Amazon生成の実ファイルでの検証は行っていない。自前生成Ionでのテストのみ |
