#!/usr/bin/env python3
"""紹介ページの見本の画像を、Kumihan の確認用 CLI (crates/cli) で描く。

    cargo build --release -p hayate-kumihan-cli
    python3 scripts/landing/samples.py [--cli target/release/hayate-kumihan-cli]

見本の EPUB を一時のフォルダに作り、CLI で明るい画面と暗い画面の PNG に描き、見開きと切り出しにして
docs/landing/ に書く (build.py が WebP にして site/ に置く)。標準ライブラリと ImageMagick (`magick`) だけで動く。

使う文:
- 夏目漱石『吾輩は猫である』の冒頭 (青空文庫、パブリックドメイン)
- ルイス・キャロル『不思議の国のアリス』の冒頭 (パブリックドメイン)
- 縦中横・横倒し・ルビを見せる短い文 (Kumihan の見本のために書いたもの。本ではない)
"""

import argparse
import re
import subprocess
import tempfile
import zipfile
from pathlib import Path
from xml.sax.saxutils import escape

ROOT = Path(__file__).resolve().parent.parent.parent
OUT = ROOT / "docs" / "landing"

NEKO = [
    "吾輩《わがはい》は猫《ねこ》である。名前はまだ無い。",
    "どこで生れたかとんと見当《けんとう》がつかぬ。何でも薄暗いじめじめした所でニャーニャー泣いていた事だけは記憶している。吾輩はここで始めて人間というものを見た。しかもあとで聞くとそれは書生《しょせい》という人間中で一番獰悪《どうあく》な種族であったそうだ。この書生というのは時々我々を捕《つかま》えて煮《に》て食うという話である。しかしその当時は何という考《かんがえ》もなかったから別段恐しいとも思わなかった。ただ彼の掌《てのひら》に載せられてスーと持ち上げられた時何だかフワフワした感じがあったばかりである。掌の上で少し落ちついて書生の顔を見たのがいわゆる人間というものの見始《みはじめ》であろう。この時妙なものだと思った感じが今でも残っている。第一毛をもって装飾《そうしょく》されべきはずの顔がつるつるしてまるで薬缶《やかん》だ。その後《ご》猫にもだいぶ逢《あ》ったがこんな片輪《かたわ》には一度も出会《でく》わした事がない。のみならず顔の真中があまりに突起している。そうしてその穴の中から時々ぷうぷうと煙《けむり》を吹く。どうも咽《む》せぽくて実に弱った。これが人間の飲む煙草《たばこ》というものである事はようやくこの頃知った。",
    "この書生の掌の裏《うち》でしばらくはよい心持に坐っておったが、しばらくすると非常な速力で運転し始めた。書生が動くのか自分だけが動くのか分らないが無暗《むやみ》に眼が廻る。胸が悪くなる。到底《とうてい》助からないと思っていると、どさりと音がして眼から火が出た。それまでは記憶しているがあとは何の事やらいくら考え出そうとしても分らない。",
    "ふと気が付いて見ると書生はいない。たくさんおった兄弟が一疋《ぴき》も見えぬ。肝心《かんじん》の母親さえ姿を隠してしまった。その上今までの所とは違って無暗に明るい。眼を明いていられぬくらいだ。はてな何でも容子《ようす》がおかしいと、のそのそ這《は》い出して見ると非常に痛い。吾輩は藁《わら》の上から急に笹原の中へ棄てられたのである。",
    "ようやくの思いで笹原を這い出すと向うに大きな池がある。吾輩は池の前に坐ってどうしたらよかろうと考えて見た。別にこれという分別《ふんべつ》も出ない。しばらくして泣いたら書生がまた迎に来てくれるかと考え付いた。ニャー、ニャーと試みにやって見たが誰も来ない。そのうち池の上をさらさらと風が渡って日が暮れかかる。腹が非常に減って来た。泣きたくても声が出ない。仕方がない、何でもよいから食物《くいもの》のある所まであるこうと決心をしてそろりそろりと池を左《ひだ》りに廻り始めた。",
    "どうも非常に苦しい。そこを我慢して無理やりに這って行くとようやくの事で何となく人間臭い所へ出た。ここへ這入ったら、どうにかなると思って竹垣の崩れた穴から、とある邸内にもぐり込んだ。縁は不思議なもので、もしこの竹垣が破れていなかったなら、吾輩はついに路傍に餓死したかも知れんのである。一樹《いちじゅ》の蔭《かげ》とはよく云ったものだ。この垣根の穴は今日に至るまで吾輩が隣家の三毛《みけ》を訪問する時の通路になっている。",
    "さて邸《やしき》へは忍び込んだもののこれから先どうして善いか分らない。そのうちに暗くなる、腹は減る、寒さは寒し、雨が降って来るという始末でもう一刻の猶予《ゆうよ》が出来なくなった。仕方がないからとにかく明るくて暖かそうな方へ方へとあるいて行く。今から考えるとその時はすでに家の内に這入っておったのだ。ここで吾輩は彼《か》の書生以外の人間を再び見るべき機会に遭遇したのである。第一に逢ったのがおさんである。",
]

ALICE = [
    "Alice was beginning to get very tired of sitting by her sister on the bank, and of having nothing to do: once or twice she had peeped into the book her sister was reading, but it had no pictures or conversations in it, “and what is the use of a book,” thought Alice “without pictures or conversations?”",
    "So she was considering in her own mind (as well as she could, for the hot day made her feel very sleepy and stupid), whether the pleasure of making a daisy-chain would be worth the trouble of getting up and picking the daisies, when suddenly a White Rabbit with pink eyes ran close by her.",
    "There was nothing so very remarkable in that; nor did Alice think it so very much out of the way to hear the Rabbit say to itself, “Oh dear! Oh dear! I shall be late!” (when she thought it over afterwards, it occurred to her that she ought to have wondered at this, but at the time it all seemed quite natural); but when the Rabbit actually took a watch out of its waistcoat-pocket, and looked at it, and then hurried on, Alice started to her feet, for it flashed across her mind that she had never before seen a rabbit with either a waistcoat-pocket, or a watch to take out of it, and burning with curiosity, she ran across the field after it, and fortunately was just in time to see it pop down a large rabbit-hole under the hedge.",
]

VERT = "html { writing-mode: vertical-rl; -epub-writing-mode: vertical-rl; -webkit-writing-mode: vertical-rl; }\n"
DEMO_CSS = VERT + ".tcy { text-combine-upright: all; -epub-text-combine: horizontal; }\n.side { text-orientation: sideways; }\n"

TCY = lambda n: f'<span class="tcy">{n}</span>'
DEMO = [
    "<h2>組版の見本</h2>",
    f"<p>\u3000{TCY(12)}月{TCY(13)}日、第{TCY(10)}章を読む。</p>",
    f"<p>\u3000{TCY(3)}人が{TCY(20)}冊の本を運ぶ。</p>",
    '<p>\u3000横に倒した <span class="side">Hayate Kumihan</span> の字。</p>',
    "<p>\u3000<ruby>疾風<rt>はやて</rt></ruby>のように読む。</p>",
]


def ruby(text: str) -> str:
    return re.sub(r"([一-鿿々〆ヶ]+)《([^》]+)》", r"<ruby>\1<rt>\2</rt></ruby>", escape(text))


def epub(path: Path, title: str, author: str, lang: str, rtl: bool, css: str, body: str) -> None:
    with zipfile.ZipFile(path, "w") as z:
        z.writestr(zipfile.ZipInfo("mimetype"), "application/epub+zip", compress_type=zipfile.ZIP_STORED)
        z.writestr("META-INF/container.xml", '<?xml version="1.0" encoding="UTF-8"?>\n<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>', compress_type=zipfile.ZIP_DEFLATED)
        z.writestr("OEBPS/content.opf", f'''<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="bookid">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="bookid">urn:uuid:kumihan-landing-{path.stem}</dc:identifier><dc:title>{escape(title)}</dc:title><dc:creator>{escape(author)}</dc:creator><dc:language>{lang}</dc:language><meta property="dcterms:modified">2026-01-01T00:00:00Z</meta></metadata>
<manifest><item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/><item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/><item id="css" href="style.css" media-type="text/css"/></manifest>
<spine{' page-progression-direction="rtl"' if rtl else ''}><itemref idref="ch1"/></spine></package>''', compress_type=zipfile.ZIP_DEFLATED)
        z.writestr("OEBPS/nav.xhtml", f'<?xml version="1.0" encoding="UTF-8"?>\n<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><head><title>{escape(title)}</title></head><body><nav epub:type="toc"><ol><li><a href="ch1.xhtml">{escape(title)}</a></li></ol></nav></body></html>', compress_type=zipfile.ZIP_DEFLATED)
        z.writestr("OEBPS/style.css", css, compress_type=zipfile.ZIP_DEFLATED)
        z.writestr("OEBPS/ch1.xhtml", f'<?xml version="1.0" encoding="UTF-8"?>\n<html xmlns="http://www.w3.org/1999/xhtml" xml:lang="{lang}"><head><title>{escape(title)}</title><link rel="stylesheet" type="text/css" href="style.css"/></head><body>{body}</body></html>', compress_type=zipfile.ZIP_DEFLATED)


def magick(*args: object) -> None:
    subprocess.run(["magick", *map(str, args)], check=True)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--cli", type=Path, default=ROOT / "target/release/hayate-kumihan-cli")
    args = parser.parse_args()
    OUT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        epub(tmp / "neko.epub", "吾輩は猫である", "夏目漱石", "ja", True, VERT,
             "<h2>吾輩は猫である</h2>\n" + "\n".join(f"<p>\u3000{ruby(p)}</p>" for p in NEKO))
        epub(tmp / "alice.epub", "Alice’s Adventures in Wonderland", "Lewis Carroll", "en", False, "",
             "<h2>Chapter I.<br/>Down the Rabbit-Hole</h2>\n" + "\n".join(f"<p>{escape(p)}</p>" for p in ALICE))
        epub(tmp / "demo.epub", "組版の見本", "Hayate Kumihan", "ja", True, DEMO_CSS, "\n".join(DEMO))

        def draw(book: str, page: int, theme: str) -> Path:
            png = tmp / f"{book}-{page}-{theme}.png"
            # 組版は CSS の px（既定は 600x800）で、`--scale 2` で 1200x1600 の画像にする
            cmd = [str(args.cli), str(tmp / f"{book}.epub"), str(png), str(page), "--scale", "2"] + (["--dark"] if theme == "dark" else [])
            subprocess.run(cmd, check=True, stdout=subprocess.DEVNULL)
            return png

        for theme in ("light", "dark"):
            # 見開き: 右綴じなので、1 ページ目を右に置く。ページは 1200x1600 で、上下の余白を切る
            magick(draw("neko", 1, theme), draw("neko", 0, theme), "+append", "-crop", "2400x1480+0+50", "+repage", OUT / f"sample-spread-{theme}.png")
            # 狭い画面では、見開きの右のページだけを見せる
            magick(draw("neko", 0, theme), "-crop", "1200x1000+0+60", "+repage", OUT / f"sample-spread-narrow-{theme}.png")
            magick(draw("neko", 0, theme), "-crop", "700x600+500+60", "+repage", OUT / f"sample-ruby-{theme}.png")
            magick(draw("demo", 0, theme), "-crop", "720x860+470+40", "+repage", OUT / f"sample-tcy-{theme}.png")
            magick(draw("alice", 0, theme), "-crop", "1100x500+50+60", "+repage", OUT / f"sample-horizontal-{theme}.png")
    for p in sorted(OUT.glob("sample-*.png")):
        print(p.relative_to(ROOT), p.stat().st_size)


if __name__ == "__main__":
    main()
