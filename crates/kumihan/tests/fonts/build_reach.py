"""Build the tiny font whose glyph goes far past its cell.

Usage (see README.md):
  python3 -I build_reach.py HayateTestSerif.ttf .

HayateTestReach has U+3042 and three glyphs that are one cell wide in the
horizontal metrics and go far past it:

- U+222B, a thin bar from five ems under the baseline to six ems over it;
- U+222E, a small square ten ems right of the origin and ten ems up;
- U+2231, the same square, which shaping (GPOS `kern`) moves ten ems up.

So a test can look at windows that hold only the far ends. fontTools writes the
box of all the glyphs into `head`.
"""
import sys

from fontTools.feaLib.builder import addOpenTypeFeaturesFromString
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
near, far = em * 48 // 5, 10 * em
for name in ("corner", "moved"):
    pen = TTGlyphPen(None)
    pen.moveTo((near, near))
    pen.lineTo((near, far))
    pen.lineTo((far, far))
    pen.lineTo((far, near))
    pen.closePath()
    glyf[name] = pen.glyph()
    hmtx[name] = (em, near)
order = keep + ["tall", "corner", "moved"]
font.setGlyphOrder(order)
glyf.glyphOrder = order
glyf.glyphs = {g: glyf.glyphs[g] for g in order}
hmtx.metrics = {g: hmtx.metrics[g] for g in order}
cmap = {0x3042: best[0x3042], 0x222B: "tall", 0x222E: "corner", 0x2231: "moved"}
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

addOpenTypeFeaturesFromString(
    font,
    "languagesystem DFLT dflt;\n"
    f"feature kern {{ pos moved <0 {10 * em} 0 0>; }} kern;\n",
)

font.save(f"{outdir}/{FAMILY}.ttf")
