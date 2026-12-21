# Right-to-left test fonts

`HayateTestArabic.ttf` and `HayateTestHebrew.ttf` are the fonts that the right-to-left test books (`tests/rtl_books/`) embed, so the tests do not depend on the fonts installed on the machine.

They are small subsets of Noto Sans Arabic and Noto Sans Hebrew, licensed under the SIL Open Font License 1.1. Each font comes with its own license text, copied unchanged from the source: `OFL-NotoSansArabic.txt` and `OFL-NotoSansHebrew.txt`. Neither declares a Reserved Font Name. The families are renamed to "HayateTestArabic" and "HayateTestHebrew" so that a test never picks up a real Noto Sans installed on the machine, and the fonts carry only the copyright and license name records.

| Font | Size | Source (variable font in `google/fonts`) | SHA-256 of the source |
| --- | --- | --- | --- |
| `HayateTestArabic.ttf` | 38,168 bytes | `ofl/notosansarabic/NotoSansArabic[wdth,wght].ttf` | `63111b5b2e074dd48cc67692e0a2726d86ee94c1c37fe8598257b7b4e87e869e` |
| `HayateTestHebrew.ttf` | 20,664 bytes | `ofl/notosanshebrew/NotoSansHebrew[wdth,wght].ttf` | `7ef36a2c3593758cdb622e1bdef4f84523e92fbc3ccc667438dd80ff54c2de88` |

- `build.py` pins the variable font to wght=400 and wdth=100 (the Hebrew source's own default is wght=100), keeps the glyphs of the characters in the chars file plus no-break space, ZWNJ, ZWJ, LRM and RLM, and keeps all layout features, so joining, ligatures and the marks still work. Hinting is dropped.
- `chars-arabic.txt`: ASCII, the Arabic letters U+0621–U+0652 and tatweel, the Arabic-Indic and extended Arabic-Indic digits, the Arabic punctuation, and the Persian letters پ چ ژ گ ک ی.
- `chars-hebrew.txt`: ASCII, the Hebrew letters, the points U+05B0–U+05BC, maqaf, sin and shin dots, geresh and gershayim, and the Yiddish ligatures. The characters were chosen as a basic set, not only the ones the books use, so adding text to a book rarely needs a rebuild.
- The Arabic font has no glyph for Hebrew and the Hebrew font has none for Arabic. A book font list only applies its first family to the body, so the books pick a font for each run with `class="ar"` and `class="he"`.

Rebuild (needs `fontTools` from fonttools, and the two source fonts at the paths above):

```sh
python3 -I build.py "NotoSansArabic[wdth,wght].ttf" chars-arabic.txt HayateTestArabic HayateTestArabic.ttf
python3 -I build.py "NotoSansHebrew[wdth,wght].ttf" chars-hebrew.txt HayateTestHebrew HayateTestHebrew.ttf
```
