# Test font

`HayateTestSerif.ttf` is the font the unit tests register, so they do not depend on the fonts installed on the machine.

It is a subset of Dokusho UD Mincho Regular (`DokushoUDMincho-Regular.ttf` of release v1.1.3 of `hayatedayon/dokusho-ud-fonts`), licensed under the SIL Open Font License 1.1 (`OFL.txt`, copied unchanged from that release). The family is renamed to "HayateTestSerif" and the subset carries only the copyright and license name records. The OFL of Dokusho UD Mincho declares no Reserved Font Name, so the rename is not required. It keeps the test font apart from a real "読書 UD明朝" installed on the machine, so a test never picks up the installed font by its name.

- Source `DokushoUDMincho-Regular.ttf`: SHA-256 `396ee6029b444002a215bc93fb9ee25f8fc8fb491a7a072703741bd30cc51b84`.
- `chars.txt`: the characters used by the tests (ASCII, the non-ASCII characters in the test modules, U+00AD and U+25A1).
- `build.py`: renames the family and maps U+FFFD to the glyph of U+25A1, so the replacement-character path has a glyph. U+FFFD is not in the original font.
- Emoji and U+10FFFE are deliberately absent. `missing_glyphs_become_replacement_not_blank` relies on that.

Rebuild (needs `pyftsubset` and `fontTools` from fonttools):

```sh
pyftsubset DokushoUDMincho-Regular.ttf --text-file=chars.txt --name-IDs=0,13,14 \
    --no-hinting --output-file=subset.ttf
python3 -I build.py subset.ttf HayateTestSerif.ttf
```

`HAYATE_TEST_FONT` (a path to another font file) still registers an extra font for the tests.

## Vertical double-quotation-mark test fonts

`HayateTestQuoteVert.ttf`, `HayateTestQuoteMinute.ttf` and `HayateTestQuoteNone.ttf` are tiny fonts (U+300C, U+300D, U+3042 and the two vertical forms) cut from `HayateTestSerif.ttf`, so they carry the same license (`OFL.txt`). Only the `cmap` differs, so a test can tell whether a vertical U+201C / U+201D takes the glyph of the font's own vertical form, the vertical form of U+301D / U+301F, or is turned sideways. `build_quotes.py` documents the mapping of each font.

```sh
pyftsubset HayateTestSerif.ttf --text='「」あ' --name-IDs=0,13,14 --no-hinting \
    --layout-features=vert --output-file=sub.ttf
python3 -I build_quotes.py sub.ttf .
```

## Glyph-image test fonts

`HayateTestColor.ttf` and `HayateTestVariable.ttf` are small fonts for the tests and the baseline of glyph images (`tools/verify`, `glyph-images.tsv`). Both are cut from `HayateTestSerif.ttf`, so they carry the same license (`OFL.txt`).

- `HayateTestColor.ttf`: U+1F600 is a colour glyph (COLR version 0: a red circle under a translucent blue star, one CPAL palette). The glyphs of the other characters are the plain outlines of the test font.
- `HayateTestVariable.ttf`: has a `wght` axis from 100 to 900 (default 400). The glyph outlines widen and flatten as the weight goes up, so a different weight draws different pixels.

```sh
python3 -I build_render.py HayateTestSerif.ttf .
```
