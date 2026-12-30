# リリースの手順

この手順は hayate-kumihan に適用します。
hayate-kumihan はライブラリなので、配布するのはタグと GitHub のリリースのノートだけです。

## 版・互換性・担当

### 版

- 版は `X.Y.Z` の semver とし、0.x の間は、公開する API か、保存した記録の意味になる計算を変えるときに Y を上げ（例 `0.1.x` → `0.2.0`）、互換を保つ機能の追加と不具合の修正は Z を上げます。
- 1.0.0 からは、互換を壊す変更で X を、機能の追加で Y を、不具合の修正で Z を上げます。
- 版は Hayate Reader・Hayate Library と独立で、同じ日に同じ版を出す決まりはありません。
- 表示リストの型など、公開する API を変えるときは、0.x の間は Y を上げ、リリースノートの「更新の前に」に、使う側の直し方を書きます。

### 保存した記録の意味になる計算

保存した記録の意味になる計算は、結果がよくなるときだけ、公開後に変えます。
アプリが保存した読書位置などが指す場所は、文字位置の数え方（章の本文を Unicode のスカラー値で数えます）、CFI の作り方と読み方（`cfi.rs`）、青空文庫の変換とタイトル・著者・識別子の読み方（`aozora/`）、章の一覧と `spine_index`、ZIP の種類の見分けで決まるので、変えると、保存した記録が別の場所を指します。
Hayate Reader が保存した記録は、この文字位置の数え方の上に Reader の `TextPositionMap` を載せて作られています。
`NonLinear::InFlow` の章とページの数え方（Hayate Reader が保存する進み具合は、`linear="no"` の章も数えた値）も、保存した記録の意味になる計算に含めます。
変えるときは、Y を上げ、前の版で保存した記録を移す手段を用意し、その記録と移したあとの記録の組を、移しの見本として足します。
書き出しの形の見本（`crates/kumihan/tests/serde-golden/<版>/`）は、公開した版のフォルダーを書き換えず、形を変えるときは新しい版のフォルダーを足します。
移す方法は、リリースノートと文書に書きます。
青空文庫の変換は、凍結した見本（`tests/aozora-reader/reader-output.json`）と 1 バイトずつ同じにします。
CFI の約束の範囲は、EPUB と青空文庫だけです。
共有の見本（`tests/vectors/` の `aozora-header.json` と `zip-kind.json`）は、変える前に、Hayate Reader・Hayate Library と同じ結果になるかを確かめます。

ページの境を保存する `PaginationCache` は、ページの境が変わる直しと、字体の環境の鍵の作り方を変える直しのたびに `PaginationCache::FORMAT` を上げ、前の版の記録は読まずに断ります。
組版の環境の鍵（`LayoutEnvironmentKey`）の字体の部分は、別の字体を見分けるためのもので、記録を書き換えた人を見つけるものではなく、システムの字体が名前・太さ・傾き・幅・面の番号を変えずに中身だけ更新されたときは見分けません。利用者が足した字体は足した順で見分けますが、本を閉じた後に足した字体は、先に足した字体より前に入ることがあり、鍵は実際の順に付きます。
システムの字体は並び順を見分けないので、並び順で代わりの字体が変わるまれな場合は、同じ鍵でもページの境が違うことがあります。

### 担当と許可

- ここでいうメンテナーはリポジトリの持ち主（hayatedayon）、利用者はこのライブラリを使う人です。
- エージェントには作業ブランチでの変更・コミット・テスト・下書きを任せられます。
- `main` とタグへの push、PR の作成とマージ、タグの操作、リリース本文の編集、リモートブランチの削除、リポジトリの設定の変更は、メンテナー自身が行うか、メンテナーがその操作を明示的に許可したときだけエージェントが行います。
- 許可は操作のたびに取り、前の許可は次の操作に使いません。
- 検査とレビューを通した変更を作業ブランチに push するとき（`--force-with-lease` で書き換える push を含む）は、操作ごとの許可が要りません。
- 公開したタグは動かしも消しもしません。

crates.io への公開は、公開すると決めたときに、この文書へ手順を足します。今は公開しておらず、手順もありません。

## リリースの流れ

### 1. 作業ブランチを作る

`main` から `work/release-X.Y.Z` を作り、変更をそのブランチにコミットします。

### 2. 利用者向けの文書を更新する

利用者に見える変更は [README.md](../README.md)・[README.en.md](../README.en.md)・`crates/kumihan/docs/` に反映し、日本語を tsuzuri で推敲してから「英語の文書」の手順に従って英語も更新します。
構成、開発コマンド、CI のジョブが変わったら [CONTRIBUTING.md](../CONTRIBUTING.md) を更新します。

### 3. 版を上げる

`Cargo.toml` の `[workspace.package]` の `version` と、`[workspace.dependencies]` でワークスペースのクレートを指す `version` を直し、`cargo check --workspace` で `Cargo.lock` にある 3 つのクレートの版をそろえて、`chore(release): バージョンを X.Y.Z に上げる` としてコミットします。

### 4. PR を開く

PR のタイトルは `chore(release): X.Y.Z を公開する` とし、本文には「コミットのメッセージ」に従って tsuzuri で書いたマージコミットと同じ本文を使います。

### 5. 公開してよい条件を確かめる

次の条件をすべて満たしてから先に進みます。

- PR の CI がすべて通り、失敗が再実行で通った場合は最初に落ちた原因を調べます。原因が分からなければ、メンテナーに伝えて判断を求めます。
- 手元で `cargo +1.96 test --workspace --locked` が通り、`cargo deny check` が通ります。
- 保存した記録の意味になる計算を変えた版は、Y が上がっていて、移行の方法がリリースノートと文書にあります。
- 公開する API を変えた版は、Y が上がっていて、リリースノートの「更新の前に」に使う側の直し方があります。
- `tools/public-api.sh --check` が通り、`docs/public-api.txt` が今の公開 API と同じです。この確認は CI でも行うので、リリースの前に手元で行うと、通らない原因を早く見つけられます。
- `cargo +1.96` が通る最低の Rust の版が、`Cargo.toml` の `rust-version`・CI・README・CONTRIBUTING・AGENTS で同じです。
- `gh workflow list --all` で定期実行が `active` かを確かめ、`disabled_inactivity` なら `gh workflow enable <ファイル名>` で戻します。公開リポジトリでは 60 日間動きがないと定期実行が停止します。

### 6. PR をマージする

メンテナーの確認を取ってから `gh pr merge --merge --subject "chore(release): X.Y.Z を公開する" --body-file …` でマージコミットを作り、`main` に入れます。
squash や rebase でマージせず、マージ後は `main` の CI が通ることを確かめます。

### 7. タグを付ける

タグを付ける直前にメンテナーの確認を取り、マージコミットに注釈付きタグ `vX.Y.Z` を付けて push します。
タグのメッセージは `hayate-kumihan X.Y.Z` です。
配布するファイルは無く、タグを push しても、公開の処理は動きません。

### 8. リリースノートを載せる

タグを push したあとに、メンテナーが `gh release create vX.Y.Z --verify-tag --title "hayate-kumihan X.Y.Z" --notes-file …` で、「リリースノート」に従って tsuzuri で書いた本文のリリースを作ります。
ファイルは添付しません。

### 9. 公開したリリースを確かめる

次の点を確かめます。

- `gh release view vX.Y.Z --json tagName,isDraft,isPrerelease` で、リリースが下書きでもプレリリースでもありません。
- `git ls-remote origin 'refs/tags/vX.Y.Z^{}'` が、マージコミットを指しています。
- ノートの文書やファイルへのリンクがすべて、該当するタグに固定されています。

### 10. 下書きと記録を残す

マージコミット、PR、リリースノートの下書きと tsuzuri の記録はリポジトリの外に残し、下書きの内容は公開した本文とそろえます。

## 公開後の問題

### 公開した後に問題が見つかったとき

1. メンテナーの確認を取ってから `gh release edit` で問題のある版のノートの先頭に日本語と英語の警告を足し、症状、影響を受ける人、避け方を書きます。修正版を出したら、警告に修正版へのリンクを足します。
2. Z を上げた修正版を早めに出し、そのノートの「修正した不具合」に問題が起きた版を書きます。
3. 保存した記録が別の場所を指すなど、利用者のデータに関わる問題の場合は `README.md` と `README.en.md` にも注意を書き、修正版を出したら外します。

## コミットのメッセージ

コミットメッセージは [Conventional Commits 1.0.0](https://www.conventionalcommits.org/ja/v1.0.0/) に従います。

| 型 | 使うとき |
| --- | --- |
| `feat` | ライブラリの利用者ができることが増える・変わる |
| `fix` | 不具合を直す |
| `perf` | 速さ・メモリを改善する |
| `refactor` | 挙動を変えずにコードを整理する |
| `test` | テストだけを変える |
| `docs` | 文書だけを変える |
| `build` | 依存・ビルドの設定を変える（Dependabot も） |
| `ci` | ワークフローを変える |
| `chore(release)` | 版を上げる、リリースをまとめる |
| `chore` | ライブラリにも CI にも入らない道具・テンプレート（`tools/` の道具は `chore(tools)`、issue のテンプレートは `chore(github)` など） |

- scope は `kumihan`、`render`、`cli`、`epub`、`layout`、`search`、`formats`、`tools` など変更の範囲を表し、範囲が広いときは省きます。
- 件名は日本語の常体で「〜する」のように言い切る動詞で終え、句点は付けません（例 `fix(epub): 壊れた目次を開いても落ちないようにする`）。ただし Dependabot のコミットと自動マージのコミットの件名は、Dependabot が作る英語です（「Dependabot の PR」）。
- 本文は常体で、何が問題だったか（原因）、どう変えたか、何で確かめたか（テストの種類と件数）を書きます。
- 公開する API や保存した記録の意味を変えるなどの破壊的変更には型の後に `!` を付け、`BREAKING CHANGE:` のフッターを書きます。
- マージコミットのメッセージは tsuzuri で書いて記録をリポジトリの外に残しますが、作業ブランチのコミットメッセージは tsuzuri で書かなくてかまいません。ただし自動マージのコミットは、「Dependabot の PR」の例外です。
- fixup など手元だけの一時的なコミットは push の前にまとめます。
- リリースのマージコミットの本文は 2 段落にし、1 段落目に主な変更とその理由、2 段落目に確かめた Rust の版とテストの件数を書きます。
- 公開するメッセージや文書から、作業ブランチにしかないコミットや非公開の記録は参照しません。

### エージェントの共著者表記

エージェントが書いたコミットには、メッセージの最後に空行を 1 行挟んで共著者の行を付け、実際に使ったモデルの名前を入れます。
複数のエージェントが関わった場合は、それぞれの行を並べます。
Claude の共著行には、`Claude Opus 5.5` のように先頭が `Claude` のモデル名をそのまま入れます。

| エージェント | 共著者の行 | モデル名の例 |
| --- | --- | --- |
| Claude（Claude Code） | `Co-Authored-By: <モデル名> <noreply@anthropic.com>` | `Claude Opus 5.5` |
| Codex | `Co-Authored-By: <モデル名> (Codex) <noreply@openai.com>` | `GPT-6.2-Sol` |
| Antigravity | `Co-Authored-By: <モデル名> (Antigravity) <noreply@google.com>` | `Gemini 4 Neon` |
| OpenCode | `Co-Authored-By: <モデル名> (OpenCode) <noreply@opencode.ai>` | `Qwen3.8-Flash-Next` |

## リリースノート

ノートは日本語、`---`、英語の順に並べ、両言語で同じ内容と条件を敬体の短い段落と箇条書きで伝えます。
実装上の用語で説明する代わりに、ライブラリを使う人にとって何が変わるかを書きます。

### 節の構成

表の上から順に書き、「あるときだけ」の節は該当する項目がなければ省きます。

| 節 | 書くこと | 元になるもの |
| --- | --- | --- |
| 冒頭の 1 文 | 版と、いちばん大きな変更 | — |
| 更新の前に（あるときだけ） | 公開する API を変えたときの使う側の直し方、保存した記録の移し方、最低の Rust の版が上がったこと | 互換性に関わる変更 |
| セキュリティ（あるときだけ） | 直した脆弱性と影響。CVE を含む依存の更新もここ | `fix`・`build` |
| 新しい機能（あるときだけ） | 使う人ができるようになったこと | `feat` |
| 改善（あるときだけ） | 速さ・メモリ・組版の結果の変化 | `perf`、挙動を変える `feat` |
| 修正した不具合（あるときだけ） | 「修正した不具合の書き方」を参照 | `fix` |
| 既知の問題（あるときだけ） | 残っている不具合と避け方 | — |
| 全変更へのリンク | 「ノートの突き合わせとリンク」を参照 | — |

### 0.2.0 の「更新の前に」に書く直し方

この一覧は本を開く入口、`BookSession`、字体、`PaginationCache` の変更の分だけなので、ほかの変更は別に拾い、0.2.0 を公開したらこの節を消します。

- `Engine::open_book`・`open_bytes`・`open_book_with_options` は、ルートの `open`・`open_bytes` と、`OpenOptions::open`・`OpenOptions::open_bytes` に移りました。
- `formats::parse_*`・`formats::open_bytes`・`formats::open_with_options`・`formats::open_epub_bytes` と `formats::MarkupKind` は非公開になり、ファイルやバイト列から本を開く入口は、ルートの `open`・`open_bytes` と `OpenOptions` のメソッドです。
- `formats::parse_html_book` を使っていた所は `Book::from_html` に移ります。
- `Limits`・`EngineBuilder::limits`・`Engine::limits`・`Engine::cached_chapter_count`・`Engine::clear_layout_cache` は無くなり、章のキャッシュをやめたので、`with_max_cached_chapters` と `with_max_cached_pages` に代わるものはありません。
- 単一ファイルの本の大きさの上限は `OpenOptions::max_text_bytes` で下げます。
- `Engine::layout` などの組版は、`Engine::session` が作る `BookSession` のメソッドに移り、本を引数に取らず、`Layout` や `PageLayout` を返します。
- 組んだページは `Layout::pages` と `PageLayout::page` で取り出し、`fixed_layout_single_page_typeset` は `PageLayout` を返し、固定ページの外の番号と空の窓は `ErrorKind::InvalidInput` のエラーです。
- `Engine::take_layout_warnings` は無くなり、警告は `Layout::warnings` と `PageLayout::warnings` で受け取ります。
- `LayoutWarningKind::LimitReached` は、届いた上限を `Limit` で持つ `LimitReached(Limit)` になりました。
- `EngineStats::embedded_fonts` は `user_fonts` と `book_fonts` に分かれ、章のキャッシュの欄は無くなりました。
- `PaginationCache::from_pages` を呼んでいた所は、本全体の `Pagination` を `from_pagination` に渡すか、章ごとの `Pagination` を `builder` に `push` する形に直します。
- 記録が使えるかは `matches` に代わる `check` に本・設定・字体の環境の鍵を渡して調べ、どれかが違えば違うものを持つ `CacheError::Stale` を受け取ります。
- ページの数と範囲を欄や `CachedPage` 型から読んでいた所は、`page_count` と `page_range` に直します。
- 設定の鍵は `cache::settings_cache_key` の代わりに色を含まない `LayoutSettings::pagination_key` で作り、本の鍵を作る `cache::book_cache_key` は公開をやめました。
- 20 万を超えるページは切り捨てず、記録を作るときと読むときの両方で `CacheError::TooManyPages` になります。
- 前に保存した版 11 以前の記録は読めないので、版 12 の記録を組み直して作ります。

### 修正した不具合の書き方

- どんな条件で何が起きていたかを使う人の言葉で書き、内部の原因はコミットメッセージに記録します。
- 特定の形式や特定の本の作りだけで起きた不具合は、その条件を書きます。
- 保存した記録の消失や、別の場所を指す不具合などデータに関わるものは必ず節の先頭に置き、使う側に確認や再設定などを頼む場合はその操作を書きます。
- 同じ版の中で入って直した不具合と、`fix(ci)`、`test` など使う人に見えない修正は省きます。
- 1 項目には 1 つの症状を書き、同じ症状を直す複数のコミットはまとめ、1 つのコミットで直した複数の症状は分けます。
- 対応する issue があればリンクを付けます。

### 依存の更新（リリースノート）

- ノートの対象は、ライブラリの利用者に届く依存の更新（公開する API の型に出る依存や、最低の Rust の版を上げる更新）で、GitHub Actions などワークフロー内だけで使うツールの更新は省きます。
- CVE などセキュリティの修正を含む更新は「セキュリティ」に書きます。
- 組版の結果や開ける形式が変わる更新は、その変化を「改善」か「修正した不具合」に書きます。
- それ以外の依存の更新は省きます。

### ノートの突き合わせとリンク

- ノートを書く前に、前の版のタグからの全コミットを `git log vPrev..HEAD` で調べ、表に並べます。
- 各コミットについて、ノートの掲載先か、CI だけ・同じ版で入って直した・使う人に見えないなどの掲載しない理由を表に書き、表はノートの下書きと一緒にリポジトリの外に残します。
- 文書やファイルへのリンクはすべて該当するタグに固定します（例 `blob/vX.Y.Z/…`）。
- 両言語の末尾には前の版からの比較リンクを同じ形で置きます（例 `**[0.1.0 からの全変更](…/compare/v0.1.0...v0.1.1)**` と `**[All changes since 0.1.0](…/compare/v0.1.0...v0.1.1)**`）。
- 英語のノートは次の「英語の文書」に従って書きます。

## 英語の文書

リリースノートの英語部分と、`README.en.md`、`docs/en/`、`CONTRIBUTING.md` の英語の段落などに、この手順を適用します。

1. 日本語が固まってから英語を書き、節・項目・条件を日本語とそろえ、日本語にない内容は加えません。
2. 日本語を直したら、同じコミットと PR で英語も直します。
3. 文脈を渡さない読み手（Sonnet や Qwen など）に、両言語の条件、数字、版、リンク、手順を突き合わせてもらい、食い違いを直します。突き合わせの結果はリポジトリの外に残します。

## Dependabot の PR

- Dependabot は毎週月曜の 9 時（JST）に、`.github/dependabot.yml` にある依存の種類（Cargo と GitHub Actions）ごとに minor と patch の更新を 1 つの PR にまとめて開き、公開から 7 日たった版だけを提案します。
- `CI success` が通ると、`dependabot-auto-merge.yml` が有効にした自動マージで、PR がマージコミットとして `main` に入ります。
- リポジトリが非公開の間は、GitHub の制限でブランチ保護と自動マージを使えないため、`dependabot-auto-merge.yml` は動きません。その間は、人が `CI success` を確かめて PR をマージします。
- マージコミットの件名は PR のタイトル（Dependabot が作る英語の `build(deps): …`）、本文は空です。
- Dependabot のコミットと自動マージのコミットは、「コミットのメッセージ」の日本語の件名と tsuzuri の決まりの例外です。
- 人が Dependabot のブランチに足すコミットは、ほかのコミットと同じ決まりで書きます。
- CI が落ちた PR は、自動ではマージされず、人が原因を調べます。
- メジャー更新などの確認が要る更新は、依存の種類ごとに、名前が `-review` で終わるグループの 1 つの PR にまとめて届き、自動ではマージされません。
- 字形を作る harfrust だけは、patch 版の更新でも `cargo-shaper-review` グループの確認用の PR になり、セキュリティの更新の PR も、`dependabot-auto-merge.yml` が名前とコミットの本文から見分けて自動ではマージしません。
- 人が変更履歴と破壊的変更を読み、`cargo update --dry-run` の `available` の一覧も使って、作業ブランチで 1 つずつ上げ、上げ終えたら PR を閉じます。
- 更新ごとに PR を立てると、そのたびに CI がまるごと動くので、依存の種類ごとにまとめます。
- セキュリティの修正を含む更新は、待たずに Z を上げた版で出します。
- 自動マージのコミットはワークフローのトークンで作られるため、マージ後の `main` では CI が自動では動きません（GitHub の仕様）が、PR の CI で確かめてあり、リリースのマージコミットの push でも CI がまるごと動きます。
- リリースノートの突き合わせ表には、Dependabot のコミットとマージコミットも並べ、ノートに書くかは「リリースノート」の「依存の更新（リリースノート）」に従います。

## 規則の置き場所

- 規則の本体はこの `docs/RELEASING.md` に置き、英語版は `docs/en/RELEASING.md` に置きます。
- `AGENTS.md` では、リリース、コミットメッセージ、リリースノートの作業の前に、この文書を読むよう案内します。
- `CONTRIBUTING.md` の「リリース」では、要点とこの文書へのリンクを案内します。
- コミットのメッセージ、共著者の表、Dependabot の PR、英語の文書は、Hayate Reader・Hayate Library の `docs/RELEASING.md` と同じ考えで書いてあり、片方を変えたときはもう片方も見直します。
- リリースノートは、リポジトリの外で下書きして載せます。
