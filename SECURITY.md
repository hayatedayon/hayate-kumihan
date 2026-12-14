# セキュリティポリシー / Security Policy

Hayate Kumihan と、このライブラリを使う人の安全を守るためのご協力に感謝します。

Thank you for helping keep Hayate Kumihan and the people who use this library safe.

## サポート対象のバージョン / Supported versions

セキュリティ修正は最新のリリースに対して提供します。
クレートは crates.io にまだ公開していないので、リポジトリの `main` の最新も修正の対象です。
古いバージョンをお使いの場合は、最新版でも再現するかを確認してください。

Security fixes are provided for the latest release. Because the crates are not yet published on crates.io, the latest `main` of the repository is also covered. If you are using an older version, please check whether the issue still reproduces with the latest one.

## 脆弱性の報告 / Reporting a vulnerability

脆弱性を見つけた場合は、ほかの利用者を危険にさらさないよう、公開の Issue には書かず、GitHub の [Private vulnerability reporting](https://github.com/hayatedayon/hayate-kumihan/security/advisories/new) から非公開で報告してください。
次のような情報があると確認しやすくなります。

If you find a vulnerability, please do not open a public issue, so that other users are not put at risk. Use [GitHub private vulnerability reporting](https://github.com/hayatedayon/hayate-kumihan/security/advisories/new) instead. Details that make a report easier to check:

- 影響と、想定される攻撃の流れ
- 再現手順と、可能であれば再現に使う本のファイル（EPUB・青空文庫形式のテキスト・PDF・MOBI など）かフォント
- 確認したバージョン（またはコミット）と、OS・Rust の版

- The impact and how an attacker could exploit it
- Steps to reproduce, and the book file (EPUB, Aozora Bunko text, PDF, MOBI, etc.) or font that triggers it if possible
- The version (or commit), operating system and Rust version you tested

修正版のリリース後、報告者と調整したうえで、報告された脆弱性を GitHub Security Advisory として公開します。
クレジットへの掲載を希望される場合は、報告の際にお知らせください。

Once a fixed release is available, the issue is disclosed as a GitHub Security Advisory in coordination with the reporter. If you would like to be credited, please mention it in your report.

## 設計方針 / Design goals

Hayate Kumihan は本のファイルを誰でも作れる信頼できない入力として扱い、細工された本によって次のことが起きないように設計しています。

Hayate Kumihan treats book files as untrusted input that anyone can craft, and is designed so that a crafted book cannot cause any of the following.

- 本の外にあるローカルのファイルが、SVG などから読まれる
- ネットワークへの通信が起きる、またはスクリプトが実行される
- `javascript:` など危険なスキームのリンクが呼び出し側に渡される
- メモリや CPU が尽きる
- 呼び出し側のプログラムが本を開いたときの panic で落ちる（公開の入口は panic を受け止めて `ErrorKind::Panicked` にします）

- A local file outside the book is read, for example through SVG
- Network access or script execution takes place
- A link with a dangerous scheme such as `javascript:` is passed to the caller
- Memory or CPU is exhausted
- The calling program crashes from a panic while opening a book (the public entry points catch panics and turn them into `ErrorKind::Panicked`)

アプリを `panic = "abort"` でビルドすると、panic を受け止められないので、公開の入口で panic が起きたときに、プロセスがそのまま終わります。

If your program is built with `panic = "abort"`, panics cannot be caught, so a panic at a public entry point ends the process.

ただし、画像・フォント・SVG の解析は依存クレートの堅牢性に頼っていて、展開後の大きさや画像の大きさなどに上限を置いて被害の範囲は抑えていても、依存側の脆弱性そのものは防げません。
脅威と対策の一覧は [crates/kumihan/docs/security.md](crates/kumihan/docs/security.md) にあります。

However, parsing of images, fonts and SVG relies on the robustness of the dependency crates. Limits on the size of unpacked data, the size of images and so on keep the damage contained, but vulnerabilities in the dependencies themselves cannot be prevented. The list of threats and measures is in [crates/kumihan/docs/security.md](crates/kumihan/docs/security.md).
