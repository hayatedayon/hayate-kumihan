"""Hayate Kumihan の紹介ページの中身 (build.py が骨組みを作る)。文言は README.md・README.en.md と事実をそろえる。
日本語の文は tsuzuri で一文ずつ書き (記録はリポジトリの外)、英語は日本語から作った"""

import html

from build import ph, ph_html, band, series_section, story, figure

# 読書 UD の woff2 は Hayate Reader が同梱している。隣に Reader のリポジトリが無いときは `--fonts フォルダ` で指定する
FONT_DIRS = ["../hayate-reader/public/fonts/DokushoUD"]
REPOSITORY = "https://github.com/hayatedayon/hayate-kumihan"
READER = "https://hayatedayon.github.io/hayate-reader/"
LIBRARY = "https://hayatedayon.github.io/hayate-library/"
FONTS = "https://hayatedayon.github.io/dokusho-ud-fonts/"
PAGES = "https://hayatedayon.github.io/hayate-kumihan/"

APP = {
    "name": "Hayate Kumihan",
    "pages": PAGES,
    "repository": REPOSITORY,
    "releases": f"{REPOSITORY}/releases/latest",
    "icon": "scripts/landing/icons/kumihan.svg",  # 印の SVG から 32x32 の PNG を作る (build.py)
    # 「製品の画面で語る」骨組み (build.py)。差し色はロゴの紫 (文字とのコントラスト比は明暗とも 4.5:1 以上。ボタンの地と文字も)
    "layout": "showcase",
    "key": "kumihan",
    "wordmark_accent": "#7a5cff",
    "accent": {"light": {"accent": "#5b3fe0", "btn_bg": "#5b3fe0", "btn_ink": "#ffffff"},  # ロゴの暗い面の紫。和紙の地・帯・カードの上で 5.1:1 以上、白い文字は 6.5:1
               "dark": {"accent": "#9d86ff", "btn_bg": "#9d86ff", "btn_ink": "#0f0a26"}},  # ロゴの明るい面 #7a5cff より明るい。墨の地・帯・カードの上で 5.4:1 以上
    "series": [
        {"key": "reader", "icon": "series-reader.svg", "name": "Hayate Reader", "url": {"ja": READER, "en": READER + "en/"}},
        {"key": "library", "icon": "series-library.svg", "name": "Hayate Library", "url": {"ja": LIBRARY, "en": LIBRARY + "en/"}},
        {"key": "kumihan", "icon": "series-kumihan.svg", "name": "Hayate Kumihan", "url": {"ja": PAGES, "en": PAGES + "en/"}},
        {"key": "fonts", "name": {"ja": "読書 UD", "en": "Dokusho UD"}, "url": {"ja": FONTS, "en": FONTS + "en/"}},
    ],
    "crops": {},
    # ページの OGP 画像 (1200x630)。見開きの見本から切り出す
    "og": {"src": "docs/landing/sample-spread-light.png", "box": (0, 60, 2400, 1260), "name": "og.jpg",
           "alt": {"ja": "ルビの付いた『吾輩は猫である』の冒頭を、縦書きの見開きに組んだ画面。",
                   "en": "The opening of I Am a Cat with ruby, typeset as a vertical two-page spread."}},
    "image_sources": {
        # 明暗で替わる 1 組。scripts/landing/samples.py が Kumihan の確認用 CLI で描く
        "spread": {"light": "docs/landing/sample-spread-light.png", "dark": "docs/landing/sample-spread-dark.png"},
        "spread_narrow": {"light": "docs/landing/sample-spread-narrow-light.png", "dark": "docs/landing/sample-spread-narrow-dark.png"},
        "ruby": {"light": "docs/landing/sample-ruby-light.png", "dark": "docs/landing/sample-ruby-dark.png"},
        "tcy": {"light": "docs/landing/sample-tcy-light.png", "dark": "docs/landing/sample-tcy-dark.png"},
        "horizontal": {"light": "docs/landing/sample-horizontal-light.png", "dark": "docs/landing/sample-horizontal-dark.png"},
    },
    "alt": {
        "spread": {"ja": "ルビの付いた『吾輩は猫である』の冒頭を、縦書きの見開きに組んだ画面。",
                   "en": "The opening of I Am a Cat with ruby, typeset as a vertical two-page spread."},
        "spread_narrow": {"ja": "ルビの付いた『吾輩は猫である』の冒頭を、縦書きに組んだ画面。",
                          "en": "The opening of I Am a Cat with ruby, typeset as vertical text."},
        "ruby": {"ja": "漢字に読みを小さく添えた、縦書きの本文。",
                 "en": "Vertical text with small readings beside the kanji."},
        "tcy": {"ja": "縦書きの中に、一字の幅に収めた数字と、横に倒した英単語を組んだ画面。",
                "en": "Digits fitted into one character width and an English word turned sideways, set inside vertical text."},
        "horizontal": {"ja": "『不思議の国のアリス』の冒頭を、横書きに組んだ画面。",
                       "en": "The opening of Alice's Adventures in Wonderland, typeset horizontally."},
    },
    "text": {
        "ja": {
            "name": "Hayate Kumihan",
            "series_label": "Hayate シリーズ",
            "title": "Hayate Kumihan - 日本語の本を組む Rust のライブラリ",
            "description": "日本語の本を組んで、画面に描ける形にする Rust のライブラリです。EPUB・青空文庫・PDF・MOBI など、多くの形式の本を開けます。",
            "skip": "本文へ",
            "github": "GitHub のリポジトリ",
            "footer": (
                '<p>ソースコードのライセンスは <a href="' + REPOSITORY + '/blob/main/LICENSE">MIT</a> です。'
                '「Hayate Kumihan」の名称・クレートの名前・ロゴは、MIT ライセンスの対象ではありません。'
                '改変したものを配布するときは、名称・クレートの名前・ロゴを変えてください。'
                '依存として使うだけなら、変える必要はありません'
                '（<a href="' + REPOSITORY + '/blob/main/TRADEMARKS.md">TRADEMARKS.md</a>）。</p>'
                '<p>見本の本は、夏目漱石『吾輩は猫である』とルイス・キャロル『不思議の国のアリス』の冒頭で、どちらもパブリックドメインです。'
                '「縦中横と横倒し」の文は、見本のために書いたもので、本ではありません。</p>'
                '<p>このページの文字は、<a href="' + FONTS + '">読書 UD</a> で組んでいます（<a href="assets/fonts/OFL.txt">SIL Open Font License 1.1</a>）。</p>'),
        },
        "en": {
            "name": "Hayate Kumihan",
            "series_label": "The Hayate series",
            "title": "Hayate Kumihan - a Rust library that typesets Japanese books",
            "description": "A Rust library that typesets Japanese books into a form that can be drawn on a screen. It opens books in many formats, including EPUB, Aozora Bunko, PDF and MOBI.",
            "skip": "Skip to content",
            "github": "Repository on GitHub",
            "footer": (
                '<p>The source code is under the <a href="' + REPOSITORY + '/blob/main/LICENSE">MIT license</a>. '
                'The name "Hayate Kumihan", the crate names and the logo are not covered by the MIT license. '
                'If you distribute a modified version, change the name, the crate names and the logo. '
                'You do not need to change them if you only use the library as a dependency '
                '(<a href="' + REPOSITORY + '/blob/main/TRADEMARKS.md">TRADEMARKS.md</a>).</p>'
                '<p>The sample books are the openings of Natsume Soseki\'s I Am a Cat and Lewis Carroll\'s Alice\'s Adventures in Wonderland, both in the public domain. '
                'The sentences under "Digits and sideways text" were written for this sample and are not from a book.</p>'
                '<p>This page is set in <a href="' + FONTS + 'en/">Dokusho UD</a> (<a href="../assets/fonts/OFL.txt">SIL Open Font License 1.1</a>).</p>'),
        },
    },
}

# そのアプリだけの CSS: 一覧と、コマンドの囲み
APP["extra_css"] = """
.plain{list-style:none;margin:0;padding:0;border-bottom:1px solid var(--rule)}
.plain li{padding:1rem 0;border-top:1px solid var(--rule);line-height:1.9;max-width:44em}
.plain code,.prose code{white-space:normal}
.cmd{margin:1rem 0;padding:1rem 1.25rem;background:var(--card);border:1px solid var(--rule);border-radius:4px;overflow-x:auto;max-width:100%}
.cmd code{background:none;padding:0;font-size:.9rem;line-height:1.7;white-space:pre}
@media (max-width:40rem){.cmd code{white-space:pre-wrap;overflow-wrap:anywhere}}
.wrap>.prose{max-width:44em}
.hero-band .sub{max-width:40em}
.hero-band .sub.kind{margin-bottom:.5rem}
@media (min-width:52.01rem){.sxs{grid-template-columns:repeat(2,minmax(0,1fr))}}
@media (min-width:64rem){.sxs{grid-template-columns:repeat(4,minmax(0,1fr))}}
.hero-band .points{margin-top:1rem}
"""

TEXT = {
    "ja": {
        "h1": "<span>日本語の本を、|縦書きでも|横書きでも|組む。</span>",
        "kind": "日本語の本を組んで、画面に描ける形にする Rust のライブラリです。",
        "sub": "EPUB・青空文庫・PDF・MOBI など、多くの形式の本を開けます。",
        "points": ["縦書きの文章を、|ルビを付けて|組めます。", "WebView は使わず、|ネットワークにも|出ません。", "MIT ライセンスで|使えます。"],
        "note": "crates.io にはまだ公開していないので、Git から入れます。",
        "note_api": "公開 API は、0.2.0 を公開するまで変わります。",
        "install_link": "Git から入れる",
        "samples_h": "組版の|見本",
        "ruby_h": "縦書きとルビ",
        "ruby_line": "縦書きの本文に、|ルビを付けて|組みます。",
        "ruby_detail": "縦書きと横書き、禁則、ルビ、縦中横、傍点、段組み、表、flex と grid、MathML、SVG を組めます。",
        "tcy_h": "縦中横と横倒し",
        "tcy_line": "縦書きの中の|短い数字は|1 字の幅に収め、|英単語は|横に倒して|並べます。",
        "horizontal_h": "横書きも",
        "horizontal_line": "横書きの本も、|縦書きと同じように|ページへ組みます。",
        "cli_note": "見本の画像は、同梱の確認用 CLI で描きました。",
        "calc_h": "読書アプリのための|計算",
        "calc": ["組んだ結果は、文字・矩形・画像・リンクの当たり判定を並べた表示リストで、描き方には依りません。",
                 "全文検索、見開きと進み具合の計算、EPUB CFI で位置を表せることなど、読書アプリが頼る機能を備えます。",
                 "表示リストを描く参照の描画器（tiny-skia）と、確認用の CLI も同梱しています。"],
        "formats_h": "開ける|形式",
        "formats": ["EPUB 2 と 3（固定レイアウトと複数のレンディションを含む）と、青空文庫形式のテキスト。",
                    "MOBI・AZW・AZW3・PRC・PalmDOC の PDB と、DRM のない KFX。",
                    "HTML・Markdown・FB2・reStructuredText・Org・AsciiDoc・TeX。",
                    "PDF（文字の抽出と、画像とベクタの描画）、RTF・DOCX・ODT・XPS。",
                    "コミックの CBZ・CB7。"],
        "drm": "DRM のある本は、復号せずにエラーにします。",
        "reader_h": "Hayate Reader との|関係",
        "reader": ["青空文庫形式のテキスト（<code>.txt</code>、またはテキスト 1 つと挿絵を入れた <code>.zip</code>）は、Hayate Reader と同じ変換で読みます。",
                   "ルビ・見出し・字下げ・字詰め・傍点と傍線・縦中横・割り注・罫囲み・返り点と送り仮名・外字・挿絵の注記を使えます。"],
        "install_h": "Git から|入れる",
        "install": ["Rust のプロジェクトで、GitHub のリポジトリを指して <code>cargo add</code> を実行します。",
                    "PDF や MOBI など、既定では開けない形式は、<code>features</code> に feature を足して開けるようにします。",
                    "必要な Rust は 1.96 以上です。", "フォントは OS のものを使い、<code>load_user_font_file</code> で足せます。",
                    "確認用の CLI は、リポジトリを取ってきて、次のように動かします。"],
        "series_h": "Hayate シリーズ",
    },
    "en": {
        "h1": "<span>Typeset Japanese books,</span> <span>vertical or horizontal.</span>",
        "kind": "A Rust library that typesets Japanese books into a form that can be drawn on a screen.",
        "sub": "It opens books in many formats, including EPUB, Aozora Bunko, PDF and MOBI.",
        "points": ["Typesets vertical text and ruby.", "Uses no WebView and makes no network connections.", "Free to use under the MIT license."],
        "note": "It is not on crates.io yet, so install it from Git.",
        "note_api": "The public API will change until 0.2.0 is released.",
        "install_link": "Install from Git",
        "samples_h": "Typesetting samples",
        "ruby_h": "Vertical text and ruby",
        "ruby_line": "Vertical text is typeset with ruby.",
        "ruby_detail": "It typesets vertical and horizontal text, line-breaking rules (kinsoku), ruby, tate-chu-yoko, emphasis dots, multiple columns, tables, flex and grid, MathML and SVG.",
        "tcy_h": "Digits and sideways text",
        "tcy_line": "Short numbers inside vertical text fit into one character width, and English words are turned sideways.",
        "horizontal_h": "Horizontal text too",
        "horizontal_line": "Horizontal books are typeset into pages in the same way.",
        "cli_note": "The sample images were drawn with the bundled checking CLI.",
        "calc_h": "Calculations for reading apps",
        "calc": ["The result is a display list of glyphs, rectangles, images and link hit areas, and it does not depend on how you draw it.",
                 "It provides the features a reading app relies on, such as full-text search, spread and progress calculations, and the ability to express a position with an EPUB CFI.",
                 "It also ships a reference renderer that draws display lists (tiny-skia) and a CLI for checking."],
        "formats_h": "Supported formats",
        "formats": ["EPUB 2 and 3 (including fixed layout and multiple renditions), and Aozora Bunko text.",
                    "MOBI, AZW, AZW3, PRC, PalmDOC PDB, and DRM-free KFX.",
                    "HTML, Markdown, FB2, reStructuredText, Org, AsciiDoc and TeX.",
                    "PDF (text extraction, and drawing of images and vector graphics), RTF, DOCX, ODT and XPS.",
                    "CBZ and CB7 comics."],
        "drm": "A book with DRM is rejected with an error, without being decrypted.",
        "reader_h": "Relation to Hayate Reader",
        "reader": ["Aozora Bunko text (a <code>.txt</code>, or a <code>.zip</code> holding one text and its illustrations) is read with the same conversion as Hayate Reader.",
                   "You can use notes for ruby, headings, indentation, line measure, emphasis dots and rules, tate-chu-yoko, warichu, framed blocks, kaeri-ten and okurigana, gaiji and illustrations."],
        "install_h": "Install from Git",
        "install": ["In a Rust project, run <code>cargo add</code> with the GitHub repository.",
                    "To open a format that is not enabled by default, such as PDF or MOBI, add its feature to <code>features</code>.",
                    "Rust 1.96 or later is required.", "The library uses the fonts of the OS, and you can add more with <code>load_user_font_file</code>.",
                    "To run the checking CLI, get the repository and run it like this."],
        "series_h": "The Hayate series",
    },
}

CARGO_ADD = "cargo add --git https://github.com/hayatedayon/hayate-kumihan hayate-kumihan"
CLI_RUN = "cargo run -p hayate-kumihan-cli -- book.epub page.png"


def cmd(text: str) -> str:
    return f'<pre class="cmd"><code>{html.escape(text)}</code></pre>'


def plain(items: list[str]) -> str:
    return '<ul class="plain">' + "".join(f"<li>{x}</li>" for x in items) + "</ul>"


def main_showcase(lang: str, imgs: dict) -> str:
    ja = lang == "ja"
    T = TEXT[lang]
    t = APP["text"][lang]
    base = "" if ja else "../"

    points = '<ul class="points">' + "".join(f"<li>{ph(x)}</li>" for x in T["points"]) + "</ul>"
    actions = (f'<div class="actions"><a class="btn dl-default" href="#install">{T["install_link"]}</a>'
               f'<a href="{REPOSITORY}">{t["github"]}</a></div><p class="dl-note">{ph(T["note"])}</p><p class="dl-note">{ph(T["note_api"])}</p>')
    hero = (f'<section class="band hero-band"><div class="wrap"><p class="eyebrow"><img src="{{base}}assets/series-kumihan.svg" width="112" height="112" alt="">'
            f'<span>Hayate <span class="wordmark-accent">Kumihan</span></span></p>'
            f'<h1>{ph_html(T["h1"])}</h1><p class="sub kind">{ph(T["kind"])}</p><p class="sub">{ph(T["sub"])}</p>{points}{actions}'
            f'{figure(imgs["spread"], "", "hero-shot", lazy=False, narrow=imgs["spread_narrow"])}</div></section>')

    def shot(key: str) -> str:
        return figure(imgs[key], "", "", lazy=True)

    stories = (story(T["ruby_h"], T["ruby_line"], shot("ruby"), f'<p class="note">{ph(T["ruby_detail"])}</p>' if ja else f'<p class="note">{T["ruby_detail"]}</p>', False)
               + story(T["tcy_h"], T["tcy_line"], shot("tcy"), "", True)
               + story(T["horizontal_h"], T["horizontal_line"], shot("horizontal"), "", False))
    samples = band(T["samples_h"], stories + f'<p class="note">{T["cli_note"]}</p>', "samples", sub="Samples")
    calc = band(T["calc_h"], plain(T["calc"]), "calc", alt=True, sub="Reading apps")
    formats = band(T["formats_h"], plain(T["formats"]) + f'<p class="note">{T["drm"]}</p>', "formats", sub="Formats")
    reader_link = f'<p><a href="{READER if ja else READER + "en/"}">Hayate Reader</a></p>'
    reader = band(T["reader_h"], '<div class="prose">' + "".join(f"<p>{x}</p>" for x in T["reader"]) + reader_link + "</div>", "reader", alt=True, sub="With Reader")
    i = T["install"]
    install = band(T["install_h"], f'<div class="prose"><p>{i[0]}</p>{cmd(CARGO_ADD)}<p>{i[1]}</p><p>{i[2]}</p><p>{i[3]}</p>{cmd(CLI_RUN)}</div>',
                   "install", sub="Install")
    gh = f'<p class="note"><a href="{REPOSITORY}">{t["github"]}</a></p>'
    series = band(T["series_h"], series_section(APP["series"], "kumihan", lang, base) + gh, alt=True, sub="The series")
    return hero + samples + calc + formats + reader + install + series
