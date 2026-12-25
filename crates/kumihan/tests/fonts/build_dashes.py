"""Build the tiny font the vertical dash and leader tests register.

Usage (see README.md):
  python3 -I build_dashes.py HayateTestSerif.ttf .

HayateTestDash has U+3042, U+3044, U+3001, U+2014, U+2015, U+2026, U+2500 and U+2501.
The dashes are plain bars:

- a `ccmp` rule joins two U+2014 (or two U+2015) into one glyph, two cells long,
- a `vert` rule gives U+2015 and the joined U+2015 glyph a vertical bar, one cell
  wide in the horizontal metrics (like the Noto CJK fonts),
- U+2014, its joined glyph, U+2026 and the rules U+2500 and U+2501 have no vertical form.
"""
import sys

from fontTools.feaLib.builder import addOpenTypeFeaturesFromString
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont

src, outdir = sys.argv[1], sys.argv[2]
FAMILY = "HayateTestDash"

font = TTFont(src)
for tag in ("GSUB", "GPOS", "GDEF", "BASE", "vhea", "vmtx"):
    if tag in font:
        del font[tag]
best = font.getBestCmap()
keep = [".notdef", best[0x3042], best[0x3044], best[0x3001], best[0x2026]]


def bar(x0, y0, x1, y1):
    pen = TTGlyphPen(None)
    pen.moveTo((x0, y0))
    pen.lineTo((x0, y1))
    pen.lineTo((x1, y1))
    pen.lineTo((x1, y0))
    pen.closePath()
    return pen.glyph()


# 名前: (横の送り, 長方形)。U+2014 は欧文の字のように低く、U+2015 は枠の中央に置く。
new = {
    "dash": (1824, (88, 500, 1736, 600)),
    "dash2": (3648, (88, 500, 3560, 600)),
    "bar": (2048, (144, 728, 1904, 828)),
    "bar2": (4096, (144, 728, 3952, 828)),
    "rule": (2048, (0, 728, 2048, 828)),
    "heavy": (2048, (0, 678, 2048, 878)),
    "bar.vert": (2048, (974, 0, 1074, 1556)),
    "bar2.vert": (2048, (974, -1024, 1074, 2580)),
}
glyf, hmtx = font["glyf"], font["hmtx"]
for gname, (advance, box) in new.items():
    glyf[gname] = bar(*box)
    hmtx[gname] = (advance, box[0])
order = keep + list(new)
font.setGlyphOrder(order)
glyf.glyphOrder = order
glyf.glyphs = {g: glyf.glyphs[g] for g in order}
hmtx.metrics = {g: hmtx.metrics[g] for g in order}
cmap = {0x3042: best[0x3042], 0x3044: best[0x3044], 0x3001: best[0x3001],
        0x2014: "dash", 0x2015: "bar", 0x2026: best[0x2026],
        0x2500: "rule", 0x2501: "heavy"}
for table in font["cmap"].tables:
    if table.isUnicode():
        table.cmap = dict(cmap)
font["cmap"].tables = [t for t in font["cmap"].tables if t.isUnicode()]
font["post"].formatType = 3.0

addOpenTypeFeaturesFromString(font, """
languagesystem DFLT dflt;
feature ccmp { sub dash dash by dash2; sub bar bar by bar2; } ccmp;
feature vert { sub bar by bar.vert; sub bar2 by bar2.vert; } vert;
""")

name = font["name"]
legal = {}
for rec in name.names:
    if rec.nameID in (0, 13, 14):
        legal[(rec.nameID, rec.platformID, rec.platEncID, rec.langID)] = rec.toUnicode()
name.names = []
for (nid, pid, eid, lid), text in legal.items():
    name.setName(text, nid, pid, eid, lid)
for nid, text in (
    (1, FAMILY),
    (2, "Regular"),
    (3, FAMILY + "-Regular;test subset"),
    (4, FAMILY + " Regular"),
    (5, "Version 1.000"),
    (6, FAMILY + "-Regular"),
):
    name.setName(text, nid, 3, 1, 0x409)
    name.setName(text, nid, 1, 0, 0)
font.save(f"{outdir}/{FAMILY}.ttf")
