# 名称とロゴ / Name and logo

Hayate Kumihan のソースコードは [MIT ライセンス](LICENSE)で公開しています。
コードは自由に使い、改変し、配布できます。
ただし、**「Hayate Kumihan」などの名称、クレートの名前、ロゴは MIT ライセンスの対象ではなく、オープンソースとしては提供していません。**
改変したものを配布するときは、名称・クレートの名前・ロゴを変えてください。

The source code of Hayate Kumihan is released under the [MIT License](LICENSE). You are free to use, modify, and distribute the code. **However, names such as "Hayate Kumihan", the crate names, and the logos are not covered by the MIT License and are not offered as open source.** If you distribute a modified version, give it a different name, different crate names, and a different logo.

この方針は MIT ライセンスでコードに与えた権利を狭めるものではありません。
名称・クレートの名前・ロゴを変えれば、コードは MIT ライセンスのとおりに使えます。
このライブラリを依存として使い、自分のソフトウェアに組み込んで配布するだけなら、この方針の対象にはなりません。

This policy does not narrow the rights the MIT License grants for the code. Once the name, crate names, and logo are changed, the code can be used exactly as the MIT License allows. If you only use this library as a dependency and distribute your own software that includes it, this policy does not apply to you.

## 対象 / What this covers

- 名称: 「Hayate Kumihan」と、それと紛らわしい名称
- クレートの名前: `hayate-kumihan`・`hayate-kumihan-render-tiny-skia`・`hayate-kumihan-cli`
- ロゴ: `docs/logo.svg`・`docs/logo-dark.svg`、それらを元にした画像と、それらに似た画像

- Names: "Hayate Kumihan" and names confusingly similar to it
- Crate names: `hayate-kumihan`, `hayate-kumihan-render-tiny-skia`, and `hayate-kumihan-cli`
- Logos: `docs/logo.svg`, `docs/logo-dark.svg`, images derived from them, and images similar to them

「Hayate」は一般の語なので、それだけでは対象にしません。
この方針は「Hayate」で始まる名前をほかのソフトウェアに使うことを妨げるものでもありません。
この方針が対象にするのは、公式の Hayate Kumihan と取り違えられる使い方だけです。
ロゴの画像の著作権は hayatedayon が持ち、すべての権利を留保します。
MIT ライセンスによる許諾は、これらの画像には及びません。

"Hayate" is a common word and is not covered on its own. This policy does not object to other software whose names begin with "Hayate"; it only covers uses that could be mistaken for the official Hayate Kumihan. The logo images are copyright hayatedayon, all rights reserved. The permissions granted by the MIT License do not extend to these images.

## 許可なくしてよいこと / What you may do without asking

- 公式のリリースを、改変せずにそのまま再配布すること
- 改変していないソースに、パッケージにするための変更（ビルドの設定・ファイルの置き場所）と、不具合やセキュリティ上の問題の修正だけを加えてビルドしたもの（機能や見た目を変えないもの）を、公式のリリースと誤解させずに配布すること
- 開発や修正のために、このリポジトリをフォークして公開すること（フォークのリポジトリに名称・クレートの名前・ロゴが残っていて構いません。ビルドしたものを配布するときは、下の「許可が要ること」に従ってください）
- このライブラリを依存として使うソフトウェアを作り、配布すること（依存として `Cargo.toml` にクレートの名前を書いて構いません。そのソフトウェアには、自分の名称とロゴを使えます）
- 記事・レビュー・紹介・リンクで、このライブラリを指すために名称やクレートの名前を使い、ロゴを改変せずに載せること
- 改変版の説明に「Hayate Kumihan を元にしています」と事実を書くこと（改変版の名称の一部にはしない）
- 自分で使うために、ソースからビルドすること（改変しても、配布しない限り名称・クレートの名前・ロゴはそのままで構いません）

- Redistribute official releases unmodified
- Build unmodified source with only the changes needed for packaging (build settings, file locations) and fixes for bugs or security problems (nothing that changes features or appearance), and distribute the result, as long as it is not presented as an official release
- Fork this repository and publish the fork for development or fixes (the name, crate names, and logos may remain in the forked repository; if you distribute builds of it, follow "What needs permission" below)
- Make software that uses this library as a dependency and distribute it (you may list the crate name as a dependency in `Cargo.toml`; you may use your own name and logo for that software)
- Use the name or the crate names and show the unmodified logo to refer to this library in articles, reviews, introductions, and links
- State as a fact that a modified version is "based on Hayate Kumihan" in its description (without making it part of the modified version's name)
- Build from source for your own use (even if you modify it, you may keep the name, crate names, and logo as long as you do not distribute it)

## 許可が要ること / What needs permission

- 改変版（上の修正だけのものを除く）のソースやパッケージを、この名称・クレートの名前・ロゴのまま配布すること（crates.io に公開するときも、ほかの方法で配るときも同じです。配布するときは、名称・クレートの名前・ロゴを変えてください）
- 「Hayate Kumihan」と紛らわしい名称や、似たロゴを、ほかのソフトウェア・サービス・製品に使うこと
- 公式のもの、提携しているもの、推奨されているものと誤解させる使い方
- グッズや販促物など、このライブラリを指す以外の目的でロゴを使うこと

- Distributing the source or packages of a modified version (other than the fixes above) under this name, these crate names, or this logo (this applies both to publishing on crates.io and to any other way of distributing; if you distribute one, change the name, the crate names, and the logo)
- Using a name confusingly similar to "Hayate Kumihan", or a similar logo, for other software, services, or products
- Any use that suggests something is official, affiliated, or endorsed
- Using the logo for anything other than referring to this library, such as merchandise or promotional material

## 問い合わせ / Contact

許可が要る使い方や、許可が要るかどうか分からない使い方は、[Issues](https://github.com/hayatedayon/hayate-kumihan/issues) で相談してください。

For uses that need permission, or if you are unsure whether a use needs it, ask in [Issues](https://github.com/hayatedayon/hayate-kumihan/issues).
