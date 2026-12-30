# コントリビューションガイド / Contributing

hayate-kumihan に関心を持っていただき、ありがとうございます。**不具合の報告と機能の要望を歓迎します。** 日本語・英語のどちらでも構いません。

Thank you for your interest in hayate-kumihan! **Bug reports and feature requests are welcome.** Japanese or English is fine.

コードの変更（Pull Request）は、コラボレーターからのみ受け付けています。コラボレーター以外からの Pull Request は、内容にかかわらずクローズします。直し方の案や翻訳の申し出は、Issue に書いてください。

Code changes (pull requests) are accepted from collaborators only; pull requests from anyone else are closed regardless of their content. If you have an idea for a fix or would like to offer a translation, please describe it in an issue.

「開発環境」から先の節は、コラボレーター向けの手順です（ソースからビルドするときにも使えます）。

The sections from Development setup on are for collaborators, and for building from source.

- [バグ報告・機能要望 / Bugs and feature requests](#バグ報告機能要望--bugs-and-feature-requests)
- [開発環境 / Development setup](#開発環境--development-setup)
- [チェック / Checks](#チェック--checks)
- [構成 / Layout](#構成--layout)
- [CI](#ci)
- [依存の更新 / Updating dependencies](#依存の更新--updating-dependencies)
- [Pull Request / Pull requests](#pull-request)
- [リリース / Releases](#リリース--releases)
- [ライセンス / License](#ライセンス--license)

## バグ報告・機能要望 / Bugs and feature requests

[Issues](https://github.com/hayatedayon/hayate-kumihan/issues/new) から作成してください。
組版の崩れを報告する場合は、再現する本（EPUB など）か、本の作り（縦書きか、固定レイアウトか、形式、制作ツールなど）を書いてください。
Issue に添付したファイルは誰でも見られるので、添付できるのはパブリックドメインの作品や自分で作った本など、公開してよいものだけです。
購入した本は添付しないでください。

Create one from [Issues](https://github.com/hayatedayon/hayate-kumihan/issues/new). For typesetting problems, include a book (an EPUB, for example) that reproduces it, or describe how the book is built (vertical text, fixed layout, format, authoring tool). Files attached to an issue are public, so attach only books that may be shared, such as public-domain works or books you made yourself. Please do not attach books you bought.

脆弱性は公開の Issue に書かず、[SECURITY.md](SECURITY.md) の手順で報告してください。

Do not describe a vulnerability in a public issue. Report it as described in [SECURITY.md](SECURITY.md).

## 開発環境 / Development setup

| ツール / Tool | バージョン / Version |
| --- | --- |
| Rust | 1.96 以上（`rust-version`。ビルドとテストの最低の版） / 1.96 or later (`rust-version`; the minimum for building and testing) |
| Rust（stable） / Rust (stable) | clippy と rustfmt。CI も stable で動かす / clippy and rustfmt; CI runs them on stable too |
| cargo-deny | 依存の脆弱性・ライセンス・取得元の検査 / checks dependencies for advisories, licenses and sources |
| Python 3 | `tools/` の見本づくり（任意） / for the sample generators in `tools/` (optional) |

```sh
rustup toolchain install 1.96 stable
rustup component add clippy rustfmt --toolchain stable
cargo install cargo-deny --locked

git clone https://github.com/hayatedayon/hayate-kumihan.git
cd hayate-kumihan
cargo +1.96 test --workspace --locked
```

WebView も Node も要りません。
OS のフォントを使うので、組版を試すときは日本語のフォントを入れておいてください。

Neither a WebView nor Node is needed. The library uses the fonts of the OS, so install a Japanese font before you try typesetting.

## チェック / Checks

CI と同じチェックは、次のコマンドで実行できます。

Run the same checks as CI with:

```sh
cargo +stable fmt --check
cargo +stable clippy --workspace --all-targets --locked -- -D warnings
cargo +1.96 check --workspace --all-targets --locked
cargo +1.96 test --workspace --locked
cargo +1.96 test -p hayate-kumihan --locked
cargo +1.96 test -p hayate-kumihan --all-features --locked
cargo +1.96 test -p hayate-kumihan --no-default-features --locked
for feature in epub comic cb7 aozora pdf mobi kfx fb2 documents web markup svg regex serde; do
  cargo +1.96 check -p hayate-kumihan --no-default-features --features "$feature" --locked
done
tools/public-api.sh --check
RUSTDOCFLAGS="-D warnings" cargo +stable doc --workspace --no-deps --all-features --locked
cargo deny check
```

| コマンド / Command | 内容 / What it does |
| --- | --- |
| `cargo +stable fmt --check` | 書式の検査 / formatting |
| `cargo +stable clippy … -D warnings` | lint。警告も失敗にする / lint, with warnings as errors |
| `cargo +1.96 check`・`cargo +1.96 test` / `cargo +1.96 check` and `cargo +1.96 test` | 最低の Rust の版でのビルドとテスト / build and tests on the minimum Rust version |
| `cargo +1.96 test -p hayate-kumihan --no-default-features` | 形式の feature を何も有効にしない組み合わせでのテスト / tests with no format feature turned on |
| `cargo +1.96 test -p hayate-kumihan`・`cargo +1.96 test -p hayate-kumihan --all-features` | 既定の feature と、全部の feature でのテスト / tests with the default features, and with every feature |
| `cargo +1.96 check -p hayate-kumihan --no-default-features --features <name>` | feature を 1 つずつ有効にしたビルドの確認 / a build check with each feature turned on alone |
| `tools/public-api.sh --check` | 公開 API の一覧（`docs/public-api.txt`）が、今の公開 API と合っているかの検査 / a check that the public API list (`docs/public-api.txt`) matches the current public API |
| `cargo deny check` | 依存の脆弱性・ライセンス・取得元 / advisories, licenses and sources of dependencies |

確認用の CLI で、本を組んで PNG に描けます。

The checking CLI typesets a book and draws a page to a PNG.

```sh
python3 tools/make_sample_epub.py sample.epub
cargo run -p hayate-kumihan-cli -- sample.epub page.png
```

秘密情報とワークフローの検査は、CI と同じツールを、版を固定して公式のリリースから入れて動かします（[CI](#ci) の「検査のツール」）。

The secret scan and the workflow lint use the same tools as CI, installed from the official releases at pinned versions (see “Check tools” under [CI](#ci)).

### 合成の本の基準 / Baseline of the synthetic books

`tools/verify/baseline/` には合成の本をテスト用の字体だけで組んだ、ページごとの表示リストの要約が入っています。
`cargo test -p hayate-kumihan-verify` は今の組版をこの要約と比べ、違えばページと項目の差を出して失敗します（`cargo test --workspace` にも含まれます）。
組版を意図して変えたときは、`cargo run -p hayate-kumihan-verify -- baseline update` で値を書き直し、その差を同じ Pull Request に入れます。
差は 1 項目が 1 行のテキストで出るので、変わったページと項目が変えたつもりの所だけかをレビューで読めます。

`tools/verify/baseline/` holds a page-by-page summary of the display lists of the synthetic books, typeset with the test font only. `cargo test -p hayate-kumihan-verify` compares the current typesetting with this summary and fails with the differing pages and items (it is also part of `cargo test --workspace`). When you change typesetting on purpose, rewrite the values with `cargo run -p hayate-kumihan-verify -- baseline update` and include the difference in the same pull request. Each item is one line of text, so a reviewer can read whether only the pages and items you meant to change have changed.

`cargo test -p hayate-kumihan-verify` は、合成の本と乱数で作った章を、意味を変えずに書き換えても組版が変わらないことも確かめます。
違いが出ると、要らない要素を削った書き換え前後の本を、一時フォルダの `kumihan-invariant`（環境変数 `VERIFY_INVARIANT_OUT` で変更）に書き出します。
この検査は CI では Linux の Test (Rust 1.96) で動き、落ちたときは同じ例がジョブの成果物 `kumihan-invariant` に残ります。
意図して残す違いは、`tools/verify/src/invariant/` の表（`Known`）に理由と一緒に書き、直したらその行を消します。

`cargo test -p hayate-kumihan-verify` also rewrites the synthetic books and random chapters in ways that do not change their meaning, and checks that the typesetting stays the same.
When it differs, the check writes the books before and after the rewrite, with unneeded elements removed, to `kumihan-invariant` in the temporary directory (set `VERIFY_INVARIANT_OUT` to change it).
CI runs this check on Linux in Test (Rust 1.96), and a failed run keeps the same examples as the job artifact `kumihan-invariant`.
A difference you keep on purpose goes into the `Known` table under `tools/verify/src/invariant/` with its reason; remove the row once it is fixed.

合成の本は `tools/verify/src/synth.rs` が作り、`cargo run -p hayate-kumihan-verify -- synth <フォルダ>` で EPUB に書き出して、`hayate-kumihan-cli` で見られます。
本に字を足したときは、`cargo run -p hayate-kumihan-verify -- missing-chars` でテスト用の字体に無い字がないかを確かめます。

The synthetic books are made by `tools/verify/src/synth.rs`; write them out as EPUBs with `cargo run -p hayate-kumihan-verify -- synth <folder>` and view them with `hayate-kumihan-cli`. After adding characters to a book, run `cargo run -p hayate-kumihan-verify -- missing-chars` to check that the test font has them.

組版を変えないはずの変更では、`cargo run -p hayate-kumihan-verify -- firstdiff <前の実行ファイル> <後の実行ファイル> <本のファイル>` が同じ本を両方で組んで、最初に違う項目を出します。

For a change that should not alter typesetting, `cargo run -p hayate-kumihan-verify -- firstdiff <before-executable> <after-executable> <book-file>` typesets the same book with both and prints the first item that differs.

### 字形と字体の並びの記録 / Records of glyph runs and font order

`crates/kumihan/tests/golden/shaping-corpus.tsv` は入力ごとの字形の並び（字形を作る処理、つまり整形の結果）を、`crates/kumihan/src/font_order/tests.rs` の `GOLDEN_ORDERS` は字体を選ぶ優先順（字体の並び）を記録していて、どちらかが意図なく変わるとテストが落ちます。
落ちたときは、失敗の出力にある最初の数件の字形の並びを読み、変えたつもりの入力の字形だけが変わっているかを確かめてください。
意図した変更なら、`HAYATE_UPDATE_GOLDEN=1 cargo test -p hayate-kumihan --lib the_shaping_equals` で字形の記録を書き直し、その差を、理由を書いたコミットのメッセージとともに同じ Pull Request に入れてください。
字体の並びの記録は、`HAYATE_PRINT_GOLDEN=1 cargo test -p hayate-kumihan --lib font_order` が出す行を、`GOLDEN_ORDERS` に貼って直します。
字形を作る harfrust は、patch 版（x.y.Z の Z）の更新でも字形の並びが変わりうるので、Dependabot は harfrust だけを別のグループ（`.github/dependabot.yml` の `cargo-shaper-review`）にして、自動ではマージしません。
harfrust を上げるときは、字形の記録と字体の並びの記録の 2 つのテストを通し、差を読んでください。

`crates/kumihan/tests/golden/shaping-corpus.tsv` records the glyph run of each input (the result of shaping, the step that builds the glyphs), and `GOLDEN_ORDERS` in `crates/kumihan/src/font_order/tests.rs` records the font order (the order in which fonts are tried); the tests fail when either changes without intent. When one fails, read the first few glyph runs in the failure output and check that only the glyphs of the inputs you meant to change have changed. If the change is intended, rewrite the glyph record with `HAYATE_UPDATE_GOLDEN=1 cargo test -p hayate-kumihan --lib the_shaping_equals` and include the difference in the same pull request, with the reason in the commit message. For the font order, paste the lines printed by `HAYATE_PRINT_GOLDEN=1 cargo test -p hayate-kumihan --lib font_order` into `GOLDEN_ORDERS`. Even a patch update (the Z of x.y.Z) of harfrust, which builds the glyphs, can change glyph runs, so Dependabot opens harfrust alone in its own group (`cargo-shaper-review` in `.github/dependabot.yml`) and does not merge it automatically. When you update harfrust, pass both record tests (the glyph record and the font order record) and read the difference.

### fuzz

`crates/kumihan/fuzz/` に cargo-fuzz の的が 5 つ（`open_bytes`、`open_info`、`layout_html`、`shape_text`、`hyphenation`）あり、CI では動かしません。
手元では nightly の Rust と cargo-fuzz を入れ、`crates/kumihan` で、見つけた入力の置き場を先に渡して `cargo +nightly fuzz run open_bytes fuzz/corpus/open_bytes -- -max_total_time=600 -timeout=60` のように動かします。
`shape_text` には、追跡している種の置き場を後ろに足し、`cargo +nightly fuzz run shape_text fuzz/corpus/shape_text fuzz/seeds/shape_text -- -max_total_time=1200 -timeout=60` と 20 分ほど回します。
種の置き場だけを渡すと、見つけた入力がそこに書かれて、git が追跡している種が汚れるので、置き場は 2 つ渡します。
`layout_html` も、追跡している種の置き場を後ろに足して `cargo +nightly fuzz run layout_html fuzz/corpus/layout_html fuzz/seeds/layout_html -- -max_total_time=600 -timeout=60` のように回せます。
この種の先頭の 1 バイトは最下位ビットで横書きか縦書きかを選ぶためのもので、章の HTML は 2 バイト目から書きます。
落ちた入力は `crates/kumihan/fuzz/artifacts/` に残るので、自分で作った入力だけで小さなテストか種にしてから、原因を直します。

`crates/kumihan/fuzz/` holds five cargo-fuzz targets (`open_bytes`, `open_info`, `layout_html`, `shape_text` and `hyphenation`); CI does not run them. Locally, install nightly Rust and cargo-fuzz and run them in `crates/kumihan`, giving the folder for the inputs you find first: `cargo +nightly fuzz run open_bytes fuzz/corpus/open_bytes -- -max_total_time=600 -timeout=60`. For `shape_text`, add the folder of tracked seeds after it and run it for about 20 minutes: `cargo +nightly fuzz run shape_text fuzz/corpus/shape_text fuzz/seeds/shape_text -- -max_total_time=1200 -timeout=60`. If you give only the seeds folder, the inputs you find are written there and the tracked seeds are dirtied, so give two folders. `layout_html` can be run the same way with its folder of tracked seeds added: `cargo +nightly fuzz run layout_html fuzz/corpus/layout_html fuzz/seeds/layout_html -- -max_total_time=600 -timeout=60`. The first byte of these seeds chooses horizontal or vertical writing by its lowest bit, and the chapter HTML starts at the second byte. An input that crashes a target is kept in `crates/kumihan/fuzz/artifacts/`; turn it into a small test or a seed, using only inputs you made yourself, then fix the bug.

## 構成 / Layout

Cargo のワークスペースで、3 つのクレートと、見本をつくるツールがあります。

This is a Cargo workspace with three crates and some tools that make samples.

| 場所 / Location | 役割 / Role |
| --- | --- |
| `crates/kumihan`（`hayate-kumihan`） / `crates/kumihan` (`hayate-kumihan`) | ライブラリ。本を開き、縦書き・横書きに組んで、表示リストにする / The library: opens books, typesets them vertically or horizontally, and produces display lists |
| `crates/render-tiny-skia`（`hayate-kumihan-render-tiny-skia`） / `crates/render-tiny-skia` (`hayate-kumihan-render-tiny-skia`) | 表示リストを tiny-skia で描く参照の描画器 / A reference renderer that draws display lists with tiny-skia |
| `crates/cli`（`hayate-kumihan-cli`） / `crates/cli` (`hayate-kumihan-cli`) | 組版の結果を PNG にする確認用の CLI。ライブラリには含まれない / A checking CLI that draws the typeset result to a PNG; not part of the library |
| `tools/` | テストと確認に使う見本をつくるツール（`make_sample_*`）、JIS X 0213 の表を作るツール（`gen_jisx0213.py`）と、CI の検査のツールを入れるスクリプト（`install-ci-tools.sh`） / Generators for the samples used in tests and checks (`make_sample_*`), the generator of the JIS X 0213 table (`gen_jisx0213.py`), and the script that installs the CI check tools (`install-ci-tools.sh`) |
| `scripts/landing/` | 紹介のページ（`site/`）を作る `build.py` と `content.py`、hayate-shared からの写し `shared/`、写しと `site/` の検査の `check.py`、見本の画像を描く `samples.py` / `build.py` and `content.py`, which generate the project page (`site/`), `shared/`, the copy from hayate-shared, `check.py`, which checks the copy and `site/`, and `samples.py`, which draws the sample images |
| `site/` | `scripts/landing/` が作った紹介のページで、直すときは作り直す / The project page that `scripts/landing/` generated; to change it, regenerate it |
| `crates/kumihan/docs/` | セキュリティ対策（`security.md`）と EPUB の対応表（`epub-coverage.md`） / The security measures (`security.md`) and the EPUB coverage table (`epub-coverage.md`) |

ライブラリの中は、本を開くモジュール（`epub.rs`・`package.rs`・`comic.rs`・`aozora/`・`formats.rs`・`formats/`・`mobi.rs`・`kfx.rs`・`pdf.rs`・`documents.rs`）、章の HTML の解析（`html.rs`・`html/`）、CSS の解釈（`css.rs`）、組版（`layout.rs`）、表示リストの型（`display.rs`）、読書の計算（`search.rs`・`cfi.rs`・`reading.rs`・`contents.rs`・`fixed_layout.rs`・`media_overlay.rs`・`notes.rs`・`assist.rs`・`speech.rs`）、表紙の取り出し（`cover.rs`）に分かれます。
公開する型の置き場として、本のデータの `book.rs`、エラーの `error.rs`、字体の `fonts.rs`、本ごとの組版の `session.rs`、統計の `stats.rs`、文字位置の `location.rs`、色の `color.rs` があります。

Inside the library, the modules open books (`epub.rs`, `package.rs`, `comic.rs`, `aozora/`, `formats.rs`, `formats/`, `mobi.rs`, `kfx.rs`, `pdf.rs`, `documents.rs`), parse chapter HTML (`html.rs`, `html/`), interpret CSS (`css.rs`), typeset (`layout.rs`), define the display-list types (`display.rs`), provide the calculations a reading app relies on (`search.rs`, `cfi.rs`, `reading.rs`, `contents.rs`, `fixed_layout.rs`, `media_overlay.rs`, `notes.rs`, `assist.rs`, `speech.rs`), and take out covers (`cover.rs`).
The public types live in `book.rs` (book data), `error.rs` (errors), `fonts.rs` (fonts), `session.rs` (typesetting of one book), `stats.rs` (statistics), `location.rs` (text positions) and `color.rs` (colors).

本のファイルは信頼できない入力です。上限と対策は `crates/kumihan/docs/security.md` に一覧があり、変更するときは [AGENTS.md](AGENTS.md) の「必ず守ること」に従ってください。

A book file is untrusted input. The limits and measures are listed in `crates/kumihan/docs/security.md`; follow “Rules you must keep” in [AGENTS.md](AGENTS.md) when you change them.

## CI

Pull Request と `main` への push、毎週月曜の定期実行で、GitHub Actions が次のチェックを行います。

Every pull request, every push to `main` and a weekly scheduled run execute these checks on GitHub Actions.

| ジョブ / Job | 内容 / What it does |
| --- | --- |
| **Lint** | rustfmt、`clippy -D warnings`、rustdoc の警告の検査、クレートの LICENSE の写しの比較を stable で実行 / rustfmt, `clippy -D warnings`, a check for rustdoc warnings and a comparison of each crate's LICENSE copy, on stable |
| **Test (Rust 1.96)** | 最低の Rust の版（1.96）で、`cargo check` とワークスペースのテストを実行 / `cargo check` and the workspace tests on the minimum Rust version (1.96) |
| **Test features** | 最低の Rust の版（1.96）で、ライブラリのテストを、既定・全部・何も有効にしない feature の組ごとに別のジョブで実行 / the library's tests on the minimum Rust version (1.96), one job for each of the default features, every feature and no feature |
| **Test (windows-latest・macos-latest)** | 既定の feature のライブラリのテストと、`kfx` の feature の KFX のテストと、合成の本を基準と比べる検査を、Windows と macOS で動かします。 / the library tests with the default features, the KFX tests with the `kfx` feature, and the comparison of the synthetic books with the baseline, on Windows and macOS |
| **Features and public API (Rust 1.96)** | 最低の Rust の版（1.96）で、テストは動かさず、feature を 1 つずつ有効にしたビルドと、公開 API の一覧の検査を実行 / on the minimum Rust version (1.96), without running tests: a build with each feature turned on alone, and the check of the public API list |
| **WebAssembly (Rust 1.96)** | `wasm32-unknown-unknown` で feature の 3 組を型検査し、本を開いて組んで描くモジュールを Node で動かします。ブラウザでは動かしません。 / type-checks three feature sets for `wasm32-unknown-unknown` and runs a module that opens, lays out and draws a book in Node; it does not run in a browser |
| **Android and iOS type check (Rust 1.96)** | `aarch64-linux-android` と `aarch64-apple-ios` で、ライブラリと描画器を全部の feature で型検査します。リンクも実行もしません。 / type-checks the library and the renderer with every feature for `aarch64-linux-android` and `aarch64-apple-ios`; nothing is linked or run |
| **Dependencies** | [cargo-deny](https://github.com/EmbarkStudios/cargo-deny) で、勧告（`advisories`。失敗にせず警告）と、`bans`・`licenses`・`sources` を検査 / [cargo-deny](https://github.com/EmbarkStudios/cargo-deny) over advisories (a warning, not a failure) and over `bans`, `licenses` and `sources` |
| **Secret scan** | betterleaks で全履歴と作業ツリーを検査 / betterleaks over the whole history and the working tree |
| **Workflow lint** | actionlint と zizmor でワークフローを検査 / actionlint and zizmor over the workflows |
| **Dependency review** | 公開リポジトリの Pull Request で、依存の差分をレビュー / reviews the dependency changes of pull requests in a public repository |
| **Dependabot auto-merge** | Dependabot の PR のうち minor と patch だけ（名前が `-review` で終わる確認用のグループを除く）に自動マージを有効にする。マージは `CI success` が通ってから。チェックアウトしないので、更新したパッケージのコードは動かさない / enables auto-merge only for the minor and patch updates in Dependabot's pull requests (not for the groups whose name ends with `-review`); the merge waits for `CI success`. It does not check out the code, so updated packages' code never runs there |
| **Landing page series** | 紹介ページのシリーズの欄が、`scripts/landing/shared/` の写しのとおりかを検査 / checks that the series section of the project page matches the copy in `scripts/landing/shared/` |
| **Pages** | `main` で `site/` が変わると紹介のページを GitHub Pages に出し、リポジトリが非公開の間はジョブを飛ばす / Publishes the project page to GitHub Pages when `site/` changes on `main`, and skips the jobs while the repository is private |
| **CI success** | 上のジョブをまとめる必須の検査。同じ実行のジョブを 1 つずつ見て、失敗か取り消しがあれば失敗する / the single required check that aggregates the jobs above; it looks at each job of the same run and fails on a failure or a cancellation |

GitHub Actions は commit SHA で固定し、Dependabot が毎週更新を提案します。

GitHub Actions are pinned by commit SHA, and Dependabot proposes updates weekly.

### 検査のツール / Check tools

秘密情報の検査とワークフローの検査のツールは、**公式の GitHub のリリースの実行ファイル**です。
版と SHA-256 は [`tools/install-ci-tools.sh`](tools/install-ci-tools.sh) に固定してあり、CI も手元も同じ版を使います（betterleaks v1.10.0・actionlint v1.7.12・shellcheck v0.11.0・zizmor v1.32.0）。
第三者の GitHub Action は使いません。

The tools for the secret scan and the workflow lint are the executables from each tool's official GitHub release. Versions and SHA-256 sums are pinned in [`tools/install-ci-tools.sh`](tools/install-ci-tools.sh), and CI and your machine use the same ones (betterleaks v1.10.0, actionlint v1.7.12, shellcheck v0.11.0, zizmor v1.32.0). No third-party GitHub Action is used.

```sh
tools/install-ci-tools.sh betterleaks actionlint shellcheck zizmor   # .tools/bin/ に置く (linux の x86_64 のみ)
.tools/bin/betterleaks git --no-banner --redact --config .betterleaks.toml --log-opts=--all .
.tools/bin/betterleaks dir --no-banner --redact --config .betterleaks.toml .
.tools/bin/actionlint -shellcheck .tools/bin/shellcheck
GH_TOKEN=$(gh auth token) .tools/bin/zizmor --no-progress .
```

スクリプトは、公式のリリースから取った資産の SHA-256 を照合し、合わなければ置かずに失敗します。
上げるときは、版・資産の名前・SHA-256 を一緒に直します（betterleaks と actionlint はリリースの `checksums.txt`、zizmor と shellcheck は GitHub がリリースの資産に付ける digest と照合します）。
秘密情報を見つけたら、消したり履歴を書き換えたりする前に場所と種類を確かめ、本物なら失効させます（値は報告に書きません）。
許可リストは [`.betterleaks.toml`](.betterleaks.toml) にあり、秘密情報ではないと確かめたものだけを、理由つきで足します。

The script checks the SHA-256 of each asset it downloads from the official release and does not install it if the sum differs. To upgrade, change the version, asset name and SHA-256 together (check them against the release's `checksums.txt` for betterleaks and actionlint, or against the digest GitHub attaches to the release asset for zizmor and shellcheck). If something is found, identify its place and kind before touching it, and revoke it if it is real (never write the value into a report). The allowlist is in [`.betterleaks.toml`](.betterleaks.toml); add only what you have confirmed is not a secret, with the reason.

## 依存の更新 / Updating dependencies

依存は、Dependabot が毎週開く Pull Request の自動マージと、手元での更新の 2 つの方法で更新します。

Dependencies are updated in one of two ways: the pull requests Dependabot opens every week, which are merged automatically, or a local update.

**Dependabot** は、毎週月曜の 9 時（JST）に、Cargo と GitHub Actions のそれぞれについて、minor と patch の更新を 1 つの Pull Request にまとめて開きます。
メジャー更新は、同じ種類ごとに、名前が `-review` で終わるグループ（`cargo-major-review` など）の 1 つの Pull Request にまとめて開き、自動ではマージしません。
字形を作る harfrust だけは、patch 版の更新でも `cargo-shaper-review` グループの確認用の Pull Request になり、セキュリティの更新の Pull Request も、`dependabot-auto-merge.yml` が名前とコミットの本文から見分けて自動ではマージしません。

Every Monday at 09:00 JST Dependabot opens one pull request per ecosystem (Cargo and GitHub Actions) that groups the minor and patch updates. Major updates are opened as one pull request per kind of dependency, in a group whose name ends with `-review` (such as `cargo-major-review`), and are not merged automatically. Only harfrust, which builds the glyphs, is opened in the `cargo-shaper-review` group even for a patch update (x.y.Z), and `dependabot-auto-merge.yml` leaves its pull requests, security updates included, to a person by looking at the title, the branch name and the commit message.

- **Dependabot の Pull Request は、自動でマージされる。** minor と patch の更新は、`CI success` が通ると、**Dependabot auto-merge** が有効にした自動マージで `main` に入ります。落ちた Pull Request は自動ではマージされず、人が原因を調べます。リポジトリが非公開の間は、GitHub の制限でブランチ保護と自動マージを使えないため、`dependabot-auto-merge.yml` は動きません。その間は、人が `CI success` を確かめて Pull Request をマージします。 / **Dependabot pull requests are merged automatically.** Once `CI success` passes, the auto-merge enabled by **Dependabot auto-merge** brings the minor and patch updates into `main`. A pull request whose CI fails is not merged automatically, and a person investigates the cause. While the repository is private, GitHub's limits leave branch protection and auto-merge unavailable, so `dependabot-auto-merge.yml` does not run. Until then, a person checks `CI success` and merges the pull request.
- **手元で更新する。** CI の枠が無いときや、更新をまとめて確かめたいときに使います。`cargo update` で `Cargo.lock` を更新し、「チェック」のコマンドを通します。範囲の外にある新しい版は `cargo update --dry-run` の `available` の行で分かります。結果は 1 つのコミットにします。 / **Updating locally**, for when there are no CI minutes or you want to check the updates together: run `cargo update` to update `Cargo.lock` and pass the commands in “Checks.” Newer versions outside the ranges show up as the `available` lines of `cargo update --dry-run`. Commit the result as one commit.
- **メジャー更新は 1 つずつ。** Dependabot の `-review` の Pull Request は、確認のために届くもので、マージしません。変更履歴を読んで、ここで 1 つずつ上げ、上げ終えたら Pull Request を閉じます。影響の小さいものから順に、1 つ上げるごとに別のコミットにします。 / **Major updates, one at a time.** The Dependabot pull request in a `-review` group is there for review and is not merged: read the changelogs, apply the updates here one at a time, and close the pull request when you are done. Take them smallest impact first, one commit each.

- 移行の手引きと CHANGELOG を読み（このライブラリが使う機能に関わる破壊的変更だけでよい）、`Cargo.toml` の範囲を直して `cargo update -p <crate>` で上げます。 / Read the migration guide and changelog (only the breaking changes that touch what the library uses), then edit the range in `Cargo.toml` and run `cargo update -p <crate>`.
- 「チェック」のコマンドを通し、組版の結果が変わるおそれがあるものは、確認用の CLI で見本を描いて見比べます。 / Pass the commands in “Checks,” and for anything that may change the typesetting result, draw a sample with the checking CLI and compare.
- 直せない・直すのが大きすぎるときは、上げずに戻し、理由をコミットのメッセージに書きます。 / If it cannot be fixed cheaply, revert it and write the reason in the commit message.
- `zip`・`quick-xml`・`tiny-skia`・`image` はワークスペースの `[workspace.dependencies]` にあり、複数のクレートが共有します。上げるときは、全クレートでビルドとテストを通します。 / `zip`, `quick-xml`, `tiny-skia` and `image` are in `[workspace.dependencies]` and shared by several crates; when you upgrade one, build and test every crate.

新しい依存を足すときは、`cargo deny check` を通し、`deny.toml` のライセンスの許可を広げません。
ライセンスの許可が要る依存は、足す前に相談してください。

When you add a dependency, pass `cargo deny check`, and do not widen the licenses allowed in `deny.toml`. If a dependency would need a new license, discuss it before adding it.

`rust-version`（`Cargo.toml`、CI の Test ジョブ、README、CONTRIBUTING、AGENTS で揃える）は、更新に必要になったときだけ、必要な最小の値に上げます。

Raise `rust-version` (kept in step across `Cargo.toml`, CI's Test job, the READMEs, CONTRIBUTING and AGENTS) only when an update needs it, and only to the smallest value that works.

## Pull Request

Pull Request はコラボレーターからのみ受け付けています。コラボレーター以外からのものは、内容にかかわらずクローズします。新しい機能や大きな変更は、先に Issue で方針を決めてから始めます。

Pull requests are accepted from collaborators only; others are closed regardless of their content. Settle the approach for new features and larger changes in an issue first.

- `main` からブランチを作成します。 / Branch off `main`.
- 変更に合わせてテストを追加・更新します。テストは各モジュールの `#[cfg(test)]` と、`crates/kumihan/tests/` にあります。 / Add or update tests: they are in each module's `#[cfg(test)]` and in `crates/kumihan/tests/`.
- 「チェック」のコマンドが通ることを確認します。 / Make sure the commands in “Checks” pass.
- 利用者に見える変更は、README（日本語・英語の両方）も更新します。 / Update both READMEs for user-visible changes.
- コミットメッセージは [Conventional Commits](https://www.conventionalcommits.org/ja/v1.0.0/) の形式（`feat:`・`fix:`・`docs:` など）でお願いします。 / Use [Conventional Commits](https://www.conventionalcommits.org/) (`feat:`, `fix:`, `docs:` …).

`CI success` がすべてのチェックをまとめています。ブランチの保護では、このチェックだけを必須にします。

The `CI success` check aggregates every job. Branch protection requires only this check.

## 紹介のページ / Project page

`site/` は Hayate Kumihan の紹介のページで、日本語は `site/index.html`、英語は `site/en/index.html` にあり、中身は静的な HTML・CSS・画像だけです。
ページは `scripts/landing/build.py` が作り（文言は `content.py` に置きます）、作った `site/` をそのままコミットします。
`site/` の中身は、手で直さずに `build.py` で作り直します。

`site/` is the project page for Hayate Kumihan: the Japanese page is `site/index.html`, the English page is `site/en/index.html`, and it is made only of static HTML, CSS and images.
`scripts/landing/build.py` generates the page (the wording is kept in `content.py`), and the generated `site/` is committed as is.
Do not fix the contents of `site/` by hand; regenerate it with `build.py`.

シリーズの欄（ページの上の行き来と、ページの最後のカード）は、hayate-shared の `landing/` の写しが組みます。
写しは `scripts/landing/shared/` にあり、写した元のコミットを `SOURCE` に書いてあるので、手では直しません。
シリーズの一覧や印を変えるときは、hayate-shared の `main` で変えてから、そこで `python3 landing/sync.py put` に置き先として `scripts/landing/shared` を渡して写しと `SOURCE` を置き直し、`build.py` で `site/` を作り直します。
`python3 scripts/landing/check.py` は、写しが `SOURCE` の記録どおりであることと、`site/` のシリーズの欄が写しから組んだものと同じであることを確かめ、CI の **Landing page series** も同じ検査を動かします。

The series section (the row of links at the top of the page and the cards at the bottom) is built from a copy of `landing/` in hayate-shared.
The copy is in `scripts/landing/shared/`, and `SOURCE` records the commit it was copied from, so do not edit it by hand.
To change the list of products or a mark, change it on `main` in hayate-shared, run `python3 landing/sync.py put` there with `scripts/landing/shared` as the destination to put the copy and `SOURCE` again, and regenerate `site/` with `build.py`.
`python3 scripts/landing/check.py` checks that the copy is as `SOURCE` records and that the series section in `site/` is the same as the one built from the copy, and **Landing page series** in CI runs the same check.

```sh
# 見本の画像には、ビルドした CLI が要る。ImageMagick の magick も要る (リポジトリの依存ではない)
# The sample images need the built CLI, and ImageMagick's magick is needed too (it is not a dependency of the repository)
cargo build --release -p hayate-kumihan-cli
python3 scripts/landing/samples.py        # 見本の画像を docs/landing/ に描く / draws the sample images into docs/landing/
python3 scripts/landing/build.py
```

- 見本の画像は、確認用の CLI が描いた PNG（`docs/landing/`）を、`build.py` が WebP に変えて `site/` に置きます。 / The sample images are the PNGs that the CLI for checking draws (`docs/landing/`), and `build.py` converts them to WebP and places them in `site/`.
- 見本に使う本は、パブリックドメインのものに限ります。 / Use only books in the public domain as samples.
- 組版を変えたら、`samples.py` で見本を描き直してから `build.py` を動かします。 / After changing the typesetting, redraw the samples with `samples.py` and then run `build.py`.
- 文字は読書 UD で、字体のファイルは `site/` に置かず、dokusho-ud-fonts の GitHub Pages が配る CSS を読み込みます。 / The page text is Dokusho UD; the font files are not kept in `site/`, and the page loads the CSS that the GitHub Pages of dokusho-ud-fonts serves.
- ページに出る字が増えたときは、dokusho-ud-fonts の `pages.yml` を動かして塊を作り直すまで、増えた字のために余分な塊が読まれます。 / When the characters on the page increase, extra chunks are loaded for the new characters until `pages.yml` of dokusho-ud-fonts is run to rebuild the chunks.
- 字体の CSS が読めないときは、ページは代わりの字体で表示されます。 / When the font CSS cannot be loaded, the page is shown in a fallback font.
- リンクはすべて相対で、字体の CSS のほかに外から読むものは無いので、`/hayate-kumihan/` のサブパスの下でも動きます。 / Every link is relative and nothing is loaded from outside except the font CSS, so the page works under the `/hayate-kumihan/` subpath.
- 出す前に、`python3 -m http.server --bind 127.0.0.1` で `site/` を `/hayate-kumihan/` のサブパスに見立てて配り、375px・900px・1440px の幅で明・暗を見ます。 / Before publishing, serve `site/` under a `/hayate-kumihan/` subpath with `python3 -m http.server --bind 127.0.0.1` and look at it in light and dark at 375px, 900px and 1440px.
- [Pages ワークフロー](.github/workflows/pages.yml) は、ページを作り直さずに、`site/` を包んで GitHub Pages に出すだけです。 / The [Pages workflow](.github/workflows/pages.yml) does not rebuild the page; it only packages `site/` and deploys it to GitHub Pages.
- リポジトリが非公開のあいだは、ジョブがすべて飛ばされ、何も起きません。 / While the repository is private, every job is skipped and nothing happens.
- `site/` を `main` に入れる前に、Settings → Pages の Source を「GitHub Actions」にします（入れた後は、`site/` が `main` で変わるたびに動きます）。 / Before `site/` goes into `main`, set Settings → Pages → Source to "GitHub Actions" (after that it runs whenever `site/` changes on `main`).

## リリース / Releases

hayate-kumihan の版は、Hayate Reader・Hayate Library とは独立で、配布するのはタグと GitHub のリリースのノートだけです。
公開前の確認と、メンテナーの確認を取ってマージ・タグ付けする手順は、[リリースの手順](docs/RELEASING.md) を参照してください。

The version of hayate-kumihan is independent of Hayate Reader and Hayate Library, and all it distributes is a tag and the notes of a GitHub release. See the [release guide](docs/en/RELEASING.md) for the pre-release checks and for getting the maintainer's confirmation before merging and tagging.

## ライセンス / License

コラボレーターによる変更は、このプロジェクトと同じ [MIT ライセンス](LICENSE)で提供されるものとします。

Changes contributed by collaborators are licensed under the project's [MIT License](LICENSE).
