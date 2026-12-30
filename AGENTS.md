# AGENTS.md — hayate-kumihan

日本語の本を組んで、画面に描ける形（表示リスト）にする Rust のライブラリ。
EPUB・青空文庫・PDF・MOBI・KFX・DOCX・CBZ などを開き、縦書きと横書きに組む。WebView は使わず、ネットワークにも出ない。
このファイルはエージェント向けの要点だけをまとめたものです。利用者向けの説明は [README.md](README.md)、人向けの開発手順は [CONTRIBUTING.md](CONTRIBUTING.md) にあります。

## 構成

| 場所 | 役割 |
| --- | --- |
| `crates/kumihan`（`hayate-kumihan`） | ライブラリ本体。本を開き、組み、表示リストにする。検索・文字位置・CFI・読書の計算も持つ |
| `crates/kumihan/src/book.rs`・`html.rs`・`html/`・`epub.rs`・`package.rs`・`comic.rs`・`css.rs`・`layout.rs` | 本の型と上限、章の HTML の解析、EPUB と CBZ・CB7・CBT を開く処理、CSS の解釈、縦書き・横書きの組版 |
| `crates/kumihan/src/display.rs` | 表示リストの型。公開する API の中心 |
| `crates/kumihan/src/session.rs`・`fonts.rs` | 本ごとの組版の入口（`BookSession`）と、本の字体の持ち主と、字体の環境の鍵を持つ |
| `crates/kumihan/src/aozora/`・`formats.rs`・`mobi.rs`・`kfx.rs`・`pdf.rs`・`documents.rs` | EPUB 以外の形式を開く処理。結果は同じ `Book` の形（章の並び）にして、同じ経路で組む |
| `crates/kumihan/src/cfi.rs`・`search.rs`・`reading.rs`・`contents.rs`・`fixed_layout.rs`・`media_overlay.rs`・`speech.rs` | 保存する記録に関わる計算と、読書の計算と、読み上げの文の切り分け |
| `crates/kumihan/src/cover.rs` | 表紙と PNG のサムネイルを取り出す処理 |
| `crates/kumihan/docs/` | セキュリティ対策の一覧（`security.md`）と EPUB の対応表（`epub-coverage.md`） |
| `crates/render-tiny-skia`（`hayate-kumihan-render-tiny-skia`） | 表示リストを tiny-skia で描く参照の描画器 |
| `crates/cli`（`hayate-kumihan-cli`） | 組版の結果を PNG にする確認用の CLI。ライブラリには含まれない |
| `tools/` | テストと確認に使う見本をつくるツールと、CI の検査のツールを入れるスクリプト |
| `scripts/landing/` | 紹介のページ（`site/`）を作る `build.py` と `content.py`、hayate-shared からの写し `shared/`、写しと `site/` の検査の `check.py`、見本の画像を描く `samples.py` |
| `site/` | `scripts/landing/` が作った紹介のページで、直すときは作り直す |

## コマンド

```sh
cargo +1.96 check --workspace --locked --all-targets
cargo +1.96 test --workspace --locked
cargo +stable clippy --workspace --all-targets --locked -- -D warnings
cargo +stable fmt --check
RUSTDOCFLAGS="-D warnings" cargo +stable doc --workspace --no-deps --all-features --locked
cargo deny check
```

- 変更したら、上のコマンドをすべて通すこと（CI と同じ）。
- clippy は stable で動かす。ビルドとテストは最低の Rust の版（1.96）で動かす。
- feature の組み合わせも確かめる。何も有効にしない組は `cargo +1.96 test -p hayate-kumihan --no-default-features --locked`、既定の組は `cargo +1.96 test -p hayate-kumihan --locked`、全部の組は `--all-features` を付けて、feature を 1 つずつ有効にした組は `cargo +1.96 check -p hayate-kumihan --no-default-features --features <名前> --locked` で確かめる。
- `--workspace` の検査は、確認用の CLI が `full` を有効にするので `full` の組で動き、既定の組は `-p hayate-kumihan` で別に確かめる。
- 確認用の CLI は `python3 tools/make_sample_epub.py sample.epub` で作った EPUB を、`cargo run -p hayate-kumihan-cli -- sample.epub page.png` で組んで PNG にする。組版を変えたら、見本を描いて目で見る。
- 組版の結果を意図して変えたら、`cargo run -p hayate-kumihan-verify -- baseline update` で基準を書き直し、差が変えた所だけかを確かめてください。
- 検査のツール（betterleaks・actionlint・shellcheck・zizmor）は `tools/install-ci-tools.sh` が、版を固定して公式のリリースから SHA-256 を照合して入れる。上げるときは版・資産の名前・SHA-256 を一緒に直す。GitHub Actions は commit SHA で固定する。`dtolnay/rust-toolchain` だけはタグが無く `@stable` のブランチは書き換えられるので、master のコミットで固定して `toolchain:` を入力で渡す。
- 依存の更新は Dependabot が毎週で、minor と patch は CI が通ると自動でマージされる（コミットの決まりの例外は docs/RELEASING.md の「Dependabot の PR」）。メジャー更新は `-review` で終わるグループの確認用の PR（自動ではマージされない）として届くので、変更履歴を読んで手で 1 つずつ上げ、PR は閉じる。字形を作る harfrust だけは、patch 版の更新でも `cargo-shaper-review` グループの確認用の PR になり、セキュリティの更新の PR も自動ではマージされない。
- 生成物には触らない。`target/`・`.tools/` は Git に入れない。
- `scripts/landing/shared/` は hayate-shared の `landing/` の写しなので、手で直さず、元で直して置き直す。

## 必ず守ること

1. **本のファイルは信頼できない入力。** 細工された本を開いても、ローカルファイルの読み取り・外部通信・メモリや CPU の枯渇・パニックによる異常終了が起きないようにする。展開する大きさには上限を設け（`book.rs` の `MAX_ENTRY_BYTES`・`MAX_RESOURCE_BYTES`・`MAX_ZIP_ENTRIES` など。申告された大きさで先に断り、実際の展開も `take` で制限する）、XML の実体は定義済みの 5 つと数値参照だけを解いて、DOCTYPE で宣言された実体は展開しない（`html.rs` の `decode_entities`）。表示項目は 1 回の組版で 200 万（`layout.rs` の `MAX_DISPLAY_ITEMS`）、ページは 10 万、画像は 1 辺 8192px と確保 128 MiB で打ち切る（`layout.rs` の `decode_image`）。形式を足すときは、同じ種類の上限を置き、`security.md` の表に行を足し、壊した本を開いても落ちないことを確かめるテスト（`lib.rs` の `mutated_book_formats_never_panic`）の元になる自前のシードにも足す。上限を緩めるときは、理由を `security.md` に書く。
2. **公開の入口は、パニックで落ちず、失敗を `Error` の `Err` で返す。** 本を開く公開関数（`open`・`open_bytes`・`OpenOptions::open`・`OpenOptions::open_bytes`・`list_epub_renditions`）と `Engine::session` は `catch_unwind` で受けて `ErrorKind::Panicked` の `Err` にする（`book.rs` の `guard`）。`BookSession` の組版のメソッド（`layout` など）も panic を受けて `Err` にし、使えるフォントが無いときは `ErrorKind::NoFonts` にする（`session.rs` の `catch_panic`）。ただし 1 つの章の組版が落ちたときは、本全体を失敗にせず、その章だけを代わりの 1 ページに置き換えて残りの章を組み、種類が `ChapterFailed` の知らせを残す。`Renderer::render` も `Result` を返し、大きすぎるページや panic は `Err` にして、空の画像や 1x1 の白は返さない。組版が一部を落としたときの知らせ（章の置き換えと、上限で章が途中までになったこと）は、失敗ではないので `Err` にせず、組んだ結果（`Layout`・`PageLayout`）の `warnings` に入れる。新しい公開関数は、本を開くものなら `guard`、`BookSession` の組版のメソッドなら `catch_panic`、描画なら `render-tiny-skia` の `catch_render` を通し、入力から届く場所に、`unwrap`・`expect`・範囲外になりうる添字を置かない。
3. **ネットワークに出ず、本の外のファイルを読まず、スクリプトを実行しない。** ネットワークの API を持たない。CSS の `@import`・`url()`、フォントの外部 URL、SVG の `href`（パス・`file://`・`http://`）は解決しない。ただし、章の本文に書かれた `<svg>` の `<image>` だけは、本の中の JPEG・PNG・GIF・WebP の画像を、アーカイブの中の名前で引ける（条件は `crates/kumihan/docs/security.md`）。リンクは `http`・`https`・`mailto`・`tel` だけを残し、`javascript:` など危険なスキームはリンクごと落とす。このクレートのライブラリ本体の `unsafe` は、システムフォントのファイルを mmap する 1 つの関数（`crates/kumihan/src/fonts/system.rs`）だけで、増やさない。この関数は、字形の整形に使う字体と SVG 内の文字の字体の両方が通る。確保を数えるテスト（`crates/kumihan/tests/speech_memory.rs`）の割り当て器は出荷しないので、この 1 か所に数えない。
4. **保存した記録の意味になる計算は、結果がよくなるときだけ変え、変えるなら保存した記録を移す手段を用意する。** アプリが保存した読書位置などが指す場所は、文字位置の数え方、CFI の作り方と読み方（`cfi.rs`）、青空文庫の変換とタイトル・著者・識別子の読み方（`aozora/`）、`NonLinear::InFlow` の章とページの数え方、章の一覧と `spine_index`、ZIP の種類の見分けで決まる。文字位置は、章の本文を Unicode のスカラー値で数える。Hayate Reader が保存した記録は、この数え方の上に Reader の `TextPositionMap` を載せて作られている。変えるときは、Y を上げ、前の版で保存した記録を移す手段を用意し、その記録と移したあとの記録の組を、移しの見本として足す（docs/RELEASING.md の「保存した記録の意味になる計算」）。青空文庫の変換は、凍結した見本（`tests/aozora-reader/reader-output.json`）と 1 バイトずつ同じにし、変える前に `tests/aozora_reader.rs` で確かめる。CFI の約束の範囲は、EPUB と青空文庫だけにする。`tests/vectors/` の見本（`aozora-header.json`・`zip-kind.json`）は、Hayate Reader・Hayate Library と同じ結果になるかを、変える前に確かめる。
5. **公開する API を変えるときは、使う側への影響を書く。** 表示リストの型（`display.rs`）・`Engine`・`BookSession`・`LayoutSettings`・`Book` など、公開している型と関数を変えると、使うアプリが壊れる。0.x の間は Y を上げ、リリースノートの「更新の前に」に直し方を書く（docs/RELEASING.md）。変えたら、同じワークスペースの `render-tiny-skia`・`cli` と、README の使い方の例を直し、3 つのクレートがビルドできることを確かめる。公開 API を変えたら、`tools/public-api.sh` で `docs/public-api.txt` を作り直し、差が意図した変更だけかを確かめる。
6. **最低の Rust の版は 1.96。** `Cargo.toml` の `rust-version`、CI の Test ジョブ、README、CONTRIBUTING、AGENTS で揃える。上げるのは、依存の更新に必要になったときだけで、必要な最小の値にする。
7. **依存を足すときは `cargo deny` を通す。** `cargo deny check` を通し、`deny.toml` のライセンスの許可を広げない。許可しているのは MIT で再配布できるものだけで、強いコピーレフトや、UnRAR のような OSI でないライセンスを持ち込む依存は足さない。足した理由は `Cargo.toml` のコメントに書く。

## 書き方

- インデントは 4、UTF-8 / LF。`cargo +stable fmt` に従う。
- 公開する項目の doc コメント（rustdoc）は、使う人が読むので英語で書き、`#![warn(missing_docs)]` で書き漏れを警告にする。公開しない項目のコメントと doc コメントは、これまでどおり日本語で、なぜそう書いたかを短く説明する。型の注釈・URL・識別子はそのまま書く。取り込んだ英語のコメントは、その箇所を大きく直すときに日本語にし、小さな直しでは周りに合わせて英語のままでよい。
- テストは各モジュールの `#[cfg(test)]` と `crates/kumihan/tests/`。変更に合わせて追加・更新する。テストが使うフォントは `crates/kumihan/tests/fonts/` の `HayateTestSerif.ttf` と、右から左の本が埋め込む `crates/kumihan/tests/fonts/rtl/` の `HayateTestArabic.ttf`・`HayateTestHebrew.ttf` で、OS のフォントに頼らない。
- 日本語の文書（`README.md`・`CONTRIBUTING.md`・`docs/*.md` など）を書く・直すときは [tsuzuri](https://github.com/MaryCache/tsuzuri)（スキル）で行う。新しく書く文章は「書く」、既存の文章の直しは「人の文を読む」の手順に従う。文をまとめて書いてから記録せず、一文ずつ執筆意図を先に決める。言い回しの硬さは読み手で決める（README のような利用者向けは「読める」「使える」のような平易な言い方、仕様や手順は正確さを優先。一律に「〜することができる」「使用できる」にそろえない）。言い回しの推敲（yomiyasu）は tsuzuri の手順の中で行い、yomiyasu だけで済ませない。tsuzuri の記録（`*.tsuzuri/`）はコミットしない。
- 英語の文書は日本語が固まってから書き、節・項目・条件をそろえ、両言語を同じ変更で更新する。突き合わせの手順は [リリースの手順](docs/RELEASING.md) の「英語の文書」に従う。
- 利用者に見える変更を含む PR では、`README.md` と `README.en.md` の両方を更新する。
- 構成、開発コマンド、CI のジョブを変えたら、[CONTRIBUTING.md](CONTRIBUTING.md) を更新する。

## リリースとコミット

- リリース、コミットメッセージ、リリースノートの作業の前に [リリースの手順](docs/RELEASING.md) を読む。
- PR の本文、マージコミットのメッセージ、リリースノートは tsuzuri で書いて記録をリポジトリの外に残すが、作業ブランチのコミットメッセージは tsuzuri で書かなくてよい（自動マージのコミットは、docs/RELEASING.md の「Dependabot の PR」の例外）。
- `main` とタグへの push、PR の作成とマージ、タグの操作、リリース本文の編集、リモートブランチの削除、リポジトリの設定の変更は、メンテナーの許可を操作のたびに取る。
- 検査とレビューを通した変更を作業ブランチに push するときは、許可を取らなくてよい（`--force-with-lease` で書き換える push も同じ）。
