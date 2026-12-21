"""Build the three tiny fonts the vertical double-quotation-mark tests register.

Usage (see README.md):
  pyftsubset HayateTestSerif.ttf --text='「」あ' --name-IDs=0,13,14 --no-hinting \
      --layout-features=vert --output-file=sub.ttf
  python3 -I build_quotes.py sub.ttf .

`sub.ttf` has the glyphs of U+300C, U+300D and U+3042 and a `vert` feature that
replaces U+300C and U+300D with their vertical forms. This script only changes the
`cmap` and renames the family, so the tests can tell which glyph a vertical
U+201C / U+201D takes:

- HayateTestQuoteVert: U+201C and U+201D map to the glyphs of U+300C and U+300D, so
  `vert` replaces them (the font has a vertical form of the double quotation marks).
- HayateTestQuoteMinute: U+201C and U+201D map to the glyph of U+3042 (no vertical
  form), and U+301D and U+301F map to U+300C and U+300D, so `vert` replaces them.
- HayateTestQuoteNone: U+201C, U+201D, U+301D and U+301F all map to the glyph of
  U+3042 (no vertical form anywhere).
"""
import sys

from fontTools.ttLib import TTFont

src, outdir = sys.argv[1], sys.argv[2]

VARIANTS = {
    "HayateTestQuoteVert": {0x201C: 0x300C, 0x201D: 0x300D},
    "HayateTestQuoteMinute": {0x201C: 0x3042, 0x201D: 0x3042, 0x301D: 0x300C, 0x301F: 0x300D},
    "HayateTestQuoteNone": {0x201C: 0x3042, 0x201D: 0x3042, 0x301D: 0x3042, 0x301F: 0x3042},
}

for family, mapping in VARIANTS.items():
    font = TTFont(src)
    best = font.getBestCmap()
    for table in font["cmap"].tables:
        if table.isUnicode():
            for code, like in mapping.items():
                table.cmap[code] = best[like]
    name = font["name"]
    keep = {}
    for rec in name.names:
        if rec.nameID in (0, 13, 14):
            keep[(rec.nameID, rec.platformID, rec.platEncID, rec.langID)] = rec.toUnicode()
    name.names = []
    for (nid, pid, eid, lid), text in keep.items():
        name.setName(text, nid, pid, eid, lid)
    for nid, text in (
        (1, family),
        (2, "Regular"),
        (3, family + "-Regular;test subset"),
        (4, family + " Regular"),
        (5, "Version 1.000"),
        (6, family + "-Regular"),
    ):
        name.setName(text, nid, 3, 1, 0x409)
        name.setName(text, nid, 1, 0, 0)
    font.save(f"{outdir}/{family}.ttf")
