"""Build HayateTestSerif.ttf, the font the tests register.

Usage (see README.md):
  pyftsubset DokushoUDMincho-Regular.ttf --text-file=chars.txt --name-IDs=0,13,14 \
      --no-hinting --output-file=subset.ttf
  python3 -I build.py subset.ttf HayateTestSerif.ttf

The subset is a modified version of the OFL font. This script renames
the family to HayateTestSerif, so that it does not clash with the real
Dokusho UD Mincho a user may have installed, and keeps only the
copyright and license name records. It also maps U+FFFD to the glyph
of U+25A1 so that the replacement-character path of the layout engine
has a glyph to use.
"""
import sys

from fontTools.ttLib import TTFont

src, dst = sys.argv[1], sys.argv[2]
font = TTFont(src)

cmap_glyph = font.getBestCmap()[0x25A1]
for table in font["cmap"].tables:
    if table.isUnicode():
        table.cmap[0xFFFD] = cmap_glyph

family = "HayateTestSerif"
keep = {}
old = font["name"] if "name" in font else None
if old is not None:
    for rec in old.names:
        if rec.nameID in (0, 13, 14):  # copyright, license, license URL
            keep[(rec.nameID, rec.platformID, rec.platEncID, rec.langID)] = rec.toUnicode()
name = font["name"]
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
font.save(dst)
