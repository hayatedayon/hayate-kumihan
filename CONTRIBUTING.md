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

脆弱性は公開の Issue に書かないでください。GitHub の Security タブの「Report a vulnerability」が使えるときはそこから報告し、使えないときは、詳細を書かずに Issue で連絡を取りたいと伝えてください。

Do not describe a vulnerability in a public issue. Report it with “Report a vulnerability” on the repository's Security tab when it is available, and otherwise open an issue that says you would like to get in touch, without the details.

## 開発環境 / Development setup

| ツール / Tool | バージョン / Version |
| --- | --- |
| Rust | 1.96 以上（`rust-version`。ビルドとテストの最低の版） / 1.96 or later (`rust-version`; the minimum for building and testing) |
| Rust（stable） / Rust (stable) | clippy と rustfmt。CI も stable で動かす / clippy and rustfmt; CI runs them on stable too |
| cargo-deny | 依存の脆弱性・ライセンス・取得元の検査 / checks dependencies for advisories, licenses and sources |
| Rust 1.100.1 以上 / Rust 1.100.1 or later | `avif` の feature を試すときだけ（任意） / only to try the `avif` feature (optional) |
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
cargo +1.96 check --workspace --all-targets --locked --no-default-features
cargo +1.96 test --workspace --locked
cargo +1.96 test --workspace --locked --no-default-features
cargo deny check
cargo deny --all-features check
```

| コマンド / Command | 内容 / What it does |
| --- | --- |
| `cargo +stable fmt --check` | 書式の検査 / formatting |
| `cargo +stable clippy … -D warnings` | lint。警告も失敗にする / lint, with warnings as errors |
| `cargo +1.96 check`・`cargo +1.96 test` / `cargo +1.96 check` and `cargo +1.96 test` | 最低の Rust の版でのビルドとテスト。既定の feature と `--no-default-features` の両方 / build and tests on the minimum Rust version, with the default features and with `--no-default-features` |
| `cargo deny check` | 依存の脆弱性・ライセンス・取得元。`--all-features` でも動かす / advisories, licenses and sources of dependencies; also run with `--all-features` |

`avif` の feature は Rust 1.100.1 以上が要るので、手元で試すときは、`cargo +1.100 clippy --workspace --all-targets --all-features --locked -- -D warnings` を使います。

The `avif` feature needs Rust 1.100.1 or later, so to try it locally use `cargo +1.100 clippy --workspace --all-targets --all-features --locked -- -D warnings`.

確認用の CLI で、本を組んで PNG に描けます。

The checking CLI typesets a book and draws a page to a PNG.

```sh
python3 tools/make_sample_epub.py sample.epub
cargo run -p hayate-kumihan-cli -- sample.epub page.png
```

秘密情報とワークフローの検査は、CI と同じツールを、版を固定して公式のリリースから入れて動かします（[CI](#ci) の「検査のツール」）。

The secret scan and the workflow lint use the same tools as CI, installed from the official releases at pinned versions (see “Check tools” under [CI](#ci)).

## 構成 / Layout

Cargo のワークスペースで、3 つのクレートと、見本をつくるツールがあります。

This is a Cargo workspace with three crates and some tools that make samples.

| 場所 / Location | 役割 / Role |
| --- | --- |
| `crates/kumihan`（`hayate-kumihan`） / `crates/kumihan` (`hayate-kumihan`) | ライブラリ。本を開き、縦書き・横書きに組んで、表示リストにする / The library: opens books, typesets them vertically or horizontally, and produces display lists |
| `crates/render-tiny-skia`（`hayate-kumihan-render-tiny-skia`） / `crates/render-tiny-skia` (`hayate-kumihan-render-tiny-skia`) | 表示リストを tiny-skia で描く参照の描画器 / A reference renderer that draws display lists with tiny-skia |
| `crates/cli`（`hayate-kumihan-cli`） / `crates/cli` (`hayate-kumihan-cli`) | 組版の結果を PNG にする確認用の CLI。ライブラリには含まれない / A checking CLI that draws the typeset result to a PNG; not part of the library |
| `tools/` | テストと確認に使う見本をつくるツール（`make_sample_*`）、JIS X 0213 の表を作るツール（`gen_jisx0213.py`）と、CI の検査のツールを入れるスクリプト（`install-ci-tools.sh`） / Generators for the samples used in tests and checks (`make_sample_*`), the generator of the JIS X 0213 table (`gen_jisx0213.py`), and the script that installs the CI check tools (`install-ci-tools.sh`) |
| `crates/kumihan/docs/` | セキュリティ対策（`security.md`）と EPUB の対応表（`epub-coverage.md`） / The security measures (`security.md`) and the EPUB coverage table (`epub-coverage.md`) |

ライブラリの中は、本を開くモジュール（`epub.rs`・`aozora/`・`formats.rs`・`mobi.rs`・`kfx.rs`・`pdf.rs`・`documents.rs`・`djvu.rs`・`calibre.rs`）、CSS の解釈（`css.rs`）、組版（`layout.rs`）、表示リストの型（`display.rs`）、読書の計算（`search.rs`・`cfi.rs`・`annotations.rs`・`compat.rs`・`shared.rs`・`reading.rs`・`catalog.rs`・`notes.rs`・`assist.rs`）、書き出し（`export.rs`）に分かれます。

Inside the library, the modules open books (`epub.rs`, `aozora/`, `formats.rs`, `mobi.rs`, `kfx.rs`, `pdf.rs`, `documents.rs`, `djvu.rs`, `calibre.rs`), interpret CSS (`css.rs`), typeset (`layout.rs`), define the display-list types (`display.rs`), provide the calculations a reading app relies on (`search.rs`, `cfi.rs`, `annotations.rs`, `compat.rs`, `shared.rs`, `reading.rs`, `catalog.rs`, `notes.rs`, `assist.rs`), and export (`export.rs`).

本のファイルは信頼できない入力です。上限と対策は `crates/kumihan/docs/security.md` に一覧があり、変更するときは [AGENTS.md](AGENTS.md) の「必ず守ること」に従ってください。

A book file is untrusted input. The limits and measures are listed in `crates/kumihan/docs/security.md`; follow “Rules you must keep” in [AGENTS.md](AGENTS.md) when you change them.

## CI

Pull Request と `main` への push、毎週月曜の定期実行で、GitHub Actions が次のチェックを行います。

Every pull request, every push to `main` and a weekly scheduled run execute these checks on GitHub Actions.

| ジョブ / Job | 内容 / What it does |
| --- | --- |
| **Lint** | rustfmt と `clippy -D warnings` を stable で実行 / rustfmt and `clippy -D warnings` on stable |
| **Test (Rust 1.96)** | 最低の Rust の版（1.96）で、`cargo check` とテストを、既定の feature と `--no-default-features` の両方で実行 / `cargo check` and the tests on the minimum Rust version (1.96), with the default features and with `--no-default-features` |
| **Clippy (all features, Rust 1.100)** | `avif` を含む全 feature の clippy を Rust 1.100 で実行 / clippy with all features, `avif` included, on Rust 1.100 |
| **Dependencies** | [cargo-deny](https://github.com/EmbarkStudios/cargo-deny) で、勧告（`advisories`。失敗にせず警告）と、`bans`・`licenses`・`sources` を `--all-features` で検査 / [cargo-deny](https://github.com/EmbarkStudios/cargo-deny) over advisories (a warning, not a failure) and over `bans`, `licenses` and `sources`, with `--all-features` |
| **Secret scan** | betterleaks で全履歴と作業ツリーを検査 / betterleaks over the whole history and the working tree |
| **Workflow lint** | actionlint と zizmor でワークフローを検査 / actionlint and zizmor over the workflows |
| **Dependency review** | 公開リポジトリの Pull Request で、依存の差分をレビュー / reviews the dependency changes of pull requests in a public repository |
| **Dependabot auto-merge** | Dependabot の PR のうち minor と patch だけ（名前が `-review` で終わる確認用のグループを除く）に自動マージを有効にする。マージは `CI success` が通ってから。チェックアウトしないので、更新したパッケージのコードは動かさない / enables auto-merge only for the minor and patch updates in Dependabot's pull requests (not for the groups whose name ends with `-review`); the merge waits for `CI success`. It does not check out the code, so updated packages' code never runs there |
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

Every Monday at 09:00 JST Dependabot opens one pull request per ecosystem (Cargo and GitHub Actions) that groups the minor and patch updates. Major updates are opened as one pull request per kind of dependency, in a group whose name ends with `-review` (such as `cargo-major-review`), and are not merged automatically.

- **Dependabot の Pull Request は、自動でマージされる。** minor と patch の更新は、`CI success` が通ると、**Dependabot auto-merge** が有効にした自動マージで `main` に入ります。落ちた Pull Request は自動ではマージされず、人が原因を調べます。リポジトリが非公開の間は、GitHub の制限でブランチ保護と自動マージを使えないため、`dependabot-auto-merge.yml` は動きません。その間は、人が `CI success` を確かめて Pull Request をマージします。 / **Dependabot pull requests are merged automatically.** Once `CI success` passes, the auto-merge enabled by **Dependabot auto-merge** brings the minor and patch updates into `main`. A pull request whose CI fails is not merged automatically, and a person investigates the cause. While the repository is private, GitHub's limits leave branch protection and auto-merge unavailable, so `dependabot-auto-merge.yml` does not run. Until then, a person checks `CI success` and merges the pull request.
- **手元で更新する。** CI の枠が無いときや、更新をまとめて確かめたいときに使います。`cargo update` で `Cargo.lock` を更新し、「チェック」のコマンドを通します。範囲の外にある新しい版は `cargo update --dry-run` の `available` の行で分かります。結果は 1 つのコミットにします。 / **Updating locally**, for when there are no CI minutes or you want to check the updates together: run `cargo update` to update `Cargo.lock` and pass the commands in “Checks.” Newer versions outside the ranges show up as the `available` lines of `cargo update --dry-run`. Commit the result as one commit.
- **メジャー更新は 1 つずつ。** Dependabot の `-review` の Pull Request は、確認のために届くもので、マージしません。変更履歴を読んで、ここで 1 つずつ上げ、上げ終えたら Pull Request を閉じます。影響の小さいものから順に、1 つ上げるごとに別のコミットにします。 / **Major updates, one at a time.** The Dependabot pull request in a `-review` group is there for review and is not merged: read the changelogs, apply the updates here one at a time, and close the pull request when you are done. Take them smallest impact first, one commit each.

- 移行の手引きと CHANGELOG を読み（このライブラリが使う機能に関わる破壊的変更だけでよい）、`Cargo.toml` の範囲を直して `cargo update -p <crate>` で上げます。 / Read the migration guide and changelog (only the breaking changes that touch what the library uses), then edit the range in `Cargo.toml` and run `cargo update -p <crate>`.
- 「チェック」のコマンドを通し、組版の結果が変わるおそれがあるものは、確認用の CLI で見本を描いて見比べます。 / Pass the commands in “Checks,” and for anything that may change the typesetting result, draw a sample with the checking CLI and compare.
- 直せない・直すのが大きすぎるときは、上げずに戻し、理由をコミットのメッセージに書きます。 / If it cannot be fixed cheaply, revert it and write the reason in the commit message.
- `zip`・`quick-xml`・`cosmic-text`・`tiny-skia`・`image` はワークスペースの `[workspace.dependencies]` にあり、複数のクレートが共有します。上げるときは、全クレートでビルドとテストを通します。 / `zip`, `quick-xml`, `cosmic-text`, `tiny-skia` and `image` are in `[workspace.dependencies]` and shared by several crates; when you upgrade one, build and test every crate.

新しい依存を足すときは、`cargo deny check` と `cargo deny --all-features check` を通し、`deny.toml` のライセンスの許可を広げません。
ライセンスの許可が要る依存は、足す前に相談してください。

When you add a dependency, pass `cargo deny check` and `cargo deny --all-features check`, and do not widen the licenses allowed in `deny.toml`. If a dependency would need a new license, discuss it before adding it.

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

## リリース / Releases

hayate-kumihan の版は、Hayate Reader・Hayate Library とは独立で、配布するのはタグと GitHub のリリースのノートだけです。
公開前の確認と、メンテナーの確認を取ってマージ・タグ付けする手順は、[リリースの手順](docs/RELEASING.md) を参照してください。

The version of hayate-kumihan is independent of Hayate Reader and Hayate Library, and all it distributes is a tag and the notes of a GitHub release. See the [release guide](docs/en/RELEASING.md) for the pre-release checks and for getting the maintainer's confirmation before merging and tagging.

## ライセンス / License

コラボレーターによる変更は、このプロジェクトと同じ [MIT ライセンス](LICENSE)で提供されるものとします。

Changes contributed by collaborators are licensed under the project's [MIT License](LICENSE).
