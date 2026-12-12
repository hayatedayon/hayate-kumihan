# セキュリティ対策

EPUB は信頼できない入力として扱う。悪意ある本を開いても、
ローカルファイルの読み取り・外部通信・危険な URL の受け渡し・
メモリ/CPU の枯渇が起きないことを目標とする。

## 脅威と対策の対応表

| 脅威 | 対策 | 場所 |
|---|---|---|
| SVG `<image href>` によるローカルファイル読み取り（usvg 既定リゾルバは href をファイルパスとして開く） | 文字列 href（パス・`file://`・`http://`・アーカイブ相対）を一切解決しない。`data:` はラスタ画像のみ許可し、入れ子 SVG は拒否 | `layout.rs` `decode_svg` |
| SVG script / イベント属性 / foreignObject | usvg は実行・描画しない（テストで固定） | `layout.rs` |
| 巨大 SVG・要素数爆発・深い入れ子 | 8 MiB・要素 10 万・深さ 256 で打ち切り。`clip-path`・`mask` が別の `clip-path`・`mask` を指す鎖は 8 段まで、フィルターは「項目の重み × 掛ける領域の画素数」の合計が 4×10⁸ まで（最適化したビルドで 1 秒ほど）、タグの外の文字は空白を除いて 2 万バイトまでで、超える SVG は描かずに代わりの枠にする | `layout.rs` |
| 画像デコンプレッションボム（小さい PNG がギガピクセルに展開） | デコーダ上限: 辺 8192px・確保 128 MiB。1 章の組版で復号する画素データ（RGBA）の合計は 512 MiB までで、超えた画像は描かずに、その画像を除いて章を組む（手元の見本 12 冊で、1 冊全体の復号後の合計は最大 439 MiB） | `layout.rs` `decode_image` |
| zip 爆弾（単体） | エントリ展開上限（本文系 32 MiB / リソース 64 MiB）。申告サイズで事前拒否し、`take` で実展開も制限 | `epub.rs` `read_entry` / `read_resource` |
| zip 爆弾（集計・増幅） | エントリ数 1 万、manifest 1 万、spine 5000、章 5000、章合計 256 MiB、CSS 合計 16 MiB、フォント合計 128 MiB、画像合計 768 MiB。同一 href の再読込なし。章ごとにつないだ CSS の写しと、章が読む CSS ファイルは、それぞれ合計 64 MiB までで、超えた章は本全体の CSS で組む（手元の見本 12 冊の章ごとの CSS は合計で最大 1.6 MB） | `epub.rs` `open` |
| パストラバーサル（`../`・絶対パス・`\`・パーセント符号化） | アーカイブ内名前引きのみ。`..` はルートで止め、絶対 href はアーカイブルート基準。ファイルシステムへは一切展開しない（シンボリックリンクも無害） | `epub.rs` `resolve` |
| XXE（外部実体） | quick-xml は外部実体を解決しない。自前の実体展開は定義済み5種と数値参照のみで、DOCTYPE 定義の実体は字面のまま | `epub.rs` `decode_entities` |
| 実体展開（billion laughs） | 上記のとおり展開しない。`&` 走査は窓付きで線形時間 | `epub.rs` `decode_entities` |
| 深い入れ子（要素スタック） | 祖先パスは深さ 256 で平坦化。インラインごとにパスを複写するため二次増幅を防ぐ | `epub.rs` `parse_chapter` |
| 要素・属性の洪水 | 章あたりノード 100 万、アンカー 1 万、属性値 8 KiB で打ち切り | `epub.rs` |
| 危険リンクスキーム（`javascript:` 等） | 許可は http/https/mailto/tel のみ。大文字化・タブ混入・先行制御文字の偽装も正規化して判定し、危険なものはリンク自体を落とす。目次も同様 | `epub.rs` `resolve_link` / `load_toc` |
| 外部通信 | ネットワーク API を一切持たない。CSS `@import`・`url()` 外部参照、フォント `src` の外部 URL は追わない | `css.rs` / `lib.rs` |
| CSS 規則・セレクタ爆発 | CSS 4 MiB、規則 1 万、セレクタ/規則 64、セレクタ部品 32、宣言/規則 256、`@font-face` 128。`@media` 入れ子深さ 16。`:not(`・`:is(`・`:has(` などの括弧の入れ子は 16 段までで、超えたセレクタは捨てる（解析と照合の再帰があふれないための上限） | `css.rs` |
| 極端な長さ・文字サイズ・行送り | 非有限値と 10 万 px 超を拒否。文字サイズはページ寸法以下、行送りは 0.5〜10 倍に制限 | `css.rs` |
| フォント展開爆弾（WOFF/WOFF2） | 展開後 64 MiB 上限。WOFF は目録の申告長で事前判定し、zlib 展開も `take` で制限。WOFF2 はヘッダの申告サイズで事前拒否。壊れたフォントは panic せずフォールバック（WOFF2 は `catch_unwind`） | `lib.rs` |
| 検索ヒット洪水 | ヒット 1 万件・検索語 256 文字まで | `search.rs` `search_book` |
| ページ数爆発 | 10 万ページで打ち切り | `layout.rs` |
| RTF・DOCX・ODT・XPS/OXPS | ファイル256MiB、zip項目1万、項目64MiB・展開後合計512MiB、章5000、画像1万枚・合計768MiB。マクロは実行せず、外部参照は取得しない。入口は `epub::guard` で panic を `Error::Panicked` にする。CHMは対応せずエラー | `documents.rs` |
| 暗号化 zip | 展開に失敗してエラーになる（復号は試みない） | `epub.rs` |
| CBZ（コミックzip） | EPUBと同じエントリ数・ページ数・画像総量の上限。画像以外は読まない。項目に申告された大きさの合計とページ数は、読み始める前に上限と照らして断り、読んだ実際の量でも合計を数えて、超えた時点でやめる | `epub.rs` `open_cbz` |
| PalmDOC PDB | ファイル128MiB、レコード10万、本文64MiB。未知のPalm DB種別はエラー | `formats.rs` `parse_pdb_book` |
| MOBI/AZW3 | ファイル512MiB、レコード10万、本文256MiB、章5000、画像64MiB/枚・合計768MiB、埋め込みフォント64MiB/件・合計256MiB、CSS16MiB、INDX項目10万。FONTのXOR鍵はレコード内蔵の難読化であり、DRM復号はしない。DRM付きは復号せずエラー。壊れたレコード・索引は panic せずエラー | `mobi.rs` |
| DjVu | ファイル512MiB、5000ページ、1ページ8192px四方・総画素1G、総画像768MiB、総テキスト64M字。djvu-rsのResourceLimitsにも同じ上限を渡す。間接DJVMの部品ファイルは、索引と同じフォルダの単純なファイル名だけを読み、1万件まで。バイト列だけの`parse_djvu_book`は隣のファイルを読まない。`djvu` feature は既定で有効で、外すと開けずにエラーになる | `djvu.rs` |
| PDF | ファイル512MiB、5000ページ、コンテンツ32MiB/ページ（Form・パターン再帰を含め合計64MiB）、総テキスト64M字、画像総量768MiB・8192px四方。ベクタは演算子10万・点20万・パス2万・SVG8MiB・クリップ64・SVG定義4096・Form深さ8／1024回・パターン256回で打ち切り。パスワード付きは復号せずエラー | `pdf.rs` |
| CB7 | エントリ1万、ページ5000、総画像768MiB。申告サイズを信用せず制限付きリーダで読む。暗号化はエラー。展開器が使うメモリ（LZMA2 の辞書・PPMd のモデル・ヘッダーの buffer）は 256 MiB までで、超える申告は展開の前に断る（7-Zip の既定から最大圧縮までの辞書は 16〜64 MiB） | `epub.rs` `open_cb7` |
| CBR | ファイル1GiB、エントリ1万、ページ5000、総画像768MiB。展開前に申告サイズを累計上限と照合し、暗号化・分割・サイズ不明エントリはエラー | `epub.rs` `open_cbr` |
| KFX | ファイル512MiB、エンティティ10万、Ionノード200万・深さ64、本文256MiB、章5000、画像64MiB/枚・合計768MiB、表4096行・1024列、要素入れ子深さ64、KFX-ZIP展開後合計512MiB。複数CONT断片はシンボル名で再マッピングして統合し、エンティティ総数・総バイト・統一シンボル総数にも上限を適用。voucherはエラー。DRM付き（bcDRMScheme・voucher）は復号せずエラー。壊れたコンテナ・Ionは panic せずエラー | `kfx.rs` |
| AVIF復号 | `avif` feature（既定は無効。Rust 1.100.1 以上が要る）を有効にしたときだけ復号する。他のラスタ画像と同じ上限（1辺8192px、確保128MiB）を av1oxide の設定と復号後の再確認の両方で適用。スレッド数は1に固定。無効のときも寸法は読める | `layout.rs` `decode_avif` |
| MathML行列の巨大化 | `mtable` は64行×64列で打ち切り | `layout.rs` |
| 青空文庫のテキスト | 1ファイル32MiB（zipの中も）。章は5000で止めて超えた分は最後の章につなげ、目次は2000項目まで。本文は必ずエスケープし、未知の注記は捨てる。挿絵は注記が指した項目だけを、先頭のバイトで画像と確かめてから、1枚64MiB・合計768MiBまで読む | `aozora/` |
| 素のZIPの見分け | 項目2万、`.txt` 256、`.txt` を展開する合計64MiB・1つ32MiB。申告された大きさを信じず、読む量で止める | `formats.rs` `classify_zip` |
| 組版結果の巨大化 | 1 回の組版が出す表示リストの要素を 200 万で打ち切る（超えた分の章は落とし、そこまでのページを返す）。ページ数は 10 万。描画のページ Pixmap は 64 Mpx、効果用レイヤは 16 Mpx まで（超えたらページは 1x1 の白、効果は付けずに描く） | `layout.rs` `max_display_items` / `render-tiny-skia` |
| 解析器・組版・描画での panic | 本を開く公開関数（`open_*`・`parse_*_book`・`list_renditions`・`open_book_info`・`load_book_resource`）は panic を `Error::Panicked`（メッセージ付き）にする。`Engine` の組版の入口は panic を受けて空のページ（固定レイアウトは空の 1 ページ）を返し、メッセージは `take_layout_errors` で取る。`Renderer::render` は 1x1 の白を返す。外部の解析器（lopdf・djvu-rs・rar-codec・sevenz-rust2・av1oxide）にも効く | `epub.rs` `guard` / `lib.rs` `catch_panic` |
| Calibre の `metadata.db` | DB 512MiB、行100万、項目4MiB。読み取り専用の自前スキャナで、SQLite 本体もビューの関数も使わない。WAL は確定済みのフレームだけ当てる | `calibre.rs` |
| OPDS の目録・書き出し | OPDS 1.x と 2.0 は、バイト列で受け取るだけで取得しない。目録16MiB、項目1万、1欄8192文字まで。EPUB・CBZ・DOCX・MOBI・PDF などへの書き出しはメモリ上に作るだけ | `export.rs` |
| 壊れた書籍ファイル全般 | 自前生成シード（MOBI/AZW3/CB7/HTML/Markdown/FB2/青空文庫/PDF/KFX/CBZ/CBR/DjVu/PDB/LIT/RTF/DOCX/ODT/XPS/MHTML/WARC/CHM）を切り捨て・変異させて開き、開けたものは組版まで行う回帰テストを常設。panic・無制限の章／ページ生成を検出する | `lib.rs` `mutated_book_formats_never_panic` |

## 依存クレート

- 自クレート内の `unsafe` は1件のみ。SVG内文字用に
  システムフォントファイルを mmap する箇所で、本が制御する
  内容ではなくローカルのフォントファイルが対象
  （fontdb 自身の mmap 読み込みと同じ前提）。
- 依存クレートの脆弱性・ライセンス・取得元は、`cargo deny check` と
  `cargo deny --all-features check` で確かめる。CI でも動かす。
  設定は `deny.toml`。
- 保守が止まったクレートは、このワークスペースが直接頼るものだけ
  知らせる設定にしている。間接の依存（cosmic-text → fontdb 経由の
  ttf-parser など）は、ここから置き換えられないので知らせない。
- 依存を更新するたびに、`cargo deny check` をやり直す。

## 残るリスク

- 画像・フォント・SVG のパースは依存クレート（image / fontdb /
  cosmic-text / resvg / wuff）の堅牢性に依存する。上限で被害範囲は
  抑えているが、依存側の脆弱性そのものは防げない。
- WOFF2 展開は申告サイズで事前拒否するが、申告と実展開が食い違う
  入力では wuff 内部の確保までは制御できない。
- 上限値は「正規の本を壊さない」側に寄せてある。画像合計 768 MiB
  などは、メモリの少ない端末では依然として大きい。このコアを使う
  アプリ側で、章単位の組版と組み合わせる前提。
