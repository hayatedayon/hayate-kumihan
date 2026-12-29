"""Build the tiny font whose glyph goes far past its cell.

Usage (see README.md):
  python3 -I build_reach.py HayateTestSerif.ttf .

HayateTestReach has U+3042 and U+222B. U+222B is a thin bar one cell wide in the
horizontal metrics that runs from five ems under the baseline to six ems over
it, so a test can look at windows that hold only its far ends. fontTools writes
the box of all the glyphs into `head`.
"""
import sys

from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont

src, outdir = sys.argv[1], sys.argv[2]
FAMILY = "HayateTestReach"

font = TTFont(src)
for tag in ("GSUB", "GPOS", "GDEF", "BASE", "vhea", "vmtx"):
    if tag in font:
        del font[tag]
em = font["head"].unitsPerEm
best = font.getBestCmap()
keep = [".notdef", best[0x3042]]

pen = TTGlyphPen(None)
x0, x1 = em * 2 // 5, em * 3 // 5
pen.moveTo((x0, -5 * em))
pen.lineTo((x0, 6 * em))
pen.lineTo((x1, 6 * em))
pen.lineTo((x1, -5 * em))
pen.closePath()

glyf, hmtx = font["glyf"], font["hmtx"]
glyf["tall"] = pen.glyph()
hmtx["tall"] = (em, x0)
order = keep + ["tall"]
font.setGlyphOrder(order)
glyf.glyphOrder = order
glyf.glyphs = {g: glyf.glyphs[g] for g in order}
hmtx.metrics = {g: hmtx.metrics[g] for g in order}
cmap = {0x3042: best[0x3042], 0x222B: "tall"}
for table in font["cmap"].tables:
    if table.isUnicode():
        table.cmap = dict(cmap)
font["cmap"].tables = [t for t in font["cmap"].tables if t.isUnicode()]
font["post"].formatType = 3.0

name = font["name"]
legal = {}
for rec in name.names:
    if rec.nameID in (0, 13, 14):
        legal[(rec.nameID, rec.platformID, rec.platEncID, rec.langID)] = rec.toUnicode()
name.names = []
for (nid, pid, eid, lid), value in legal.items():
    name.setName(value, nid, pid, eid, lid)
for nid, value in ((1, FAMILY), (2, "Regular"), (4, FAMILY), (6, FAMILY)):
    name.setName(value, nid, 3, 1, 0x409)

font.save(f"{outdir}/{FAMILY}.ttf")
