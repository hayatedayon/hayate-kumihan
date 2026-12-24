"""Build HayateTestDecomposed.ttf and HayateTestPrecomposed.ttf.

Usage: python3 -I build_decomposed.py SUBSET OUTDIR, where SUBSET holds U+0065.
The first font has "e" and U+0301 (no advance, a copy of the outline of "e") but not U+00E9, and a
GPOS table without a mark anchor, so the shaper splits U+00E9 and cannot place the mark. The second
font has U+00E9 (a copy of the outline of "e").
"""

import os
import sys

from fontTools.feaLib.builder import addOpenTypeFeaturesFromString
from fontTools.ttLib import TTFont


def build(subset, family, code, advance, gpos):
    font = TTFont(subset)
    base = font.getBestCmap()[0x65]
    name = f"uni{code:04X}"
    font.setGlyphOrder(font.getGlyphOrder() + [name])
    font["glyf"].glyphs[name] = font["glyf"][base]
    font["glyf"].glyphOrder = font.getGlyphOrder()
    font["hmtx"][name] = (font["hmtx"][base][0] if advance else 0, font["hmtx"][base][1])
    if "vmtx" in font:
        font["vmtx"][name] = font["vmtx"][base]
    for table in font["cmap"].tables:
        if table.isUnicode():
            table.cmap[code] = name
    for tag in ("GPOS", "GSUB", "GDEF"):
        if tag in font:
            del font[tag]
    if gpos:
        addOpenTypeFeaturesFromString(font, f"feature kern {{ pos {base} {base} -1; }} kern;")
    for record in font["name"].names:
        if record.nameID == 0 or record.nameID >= 13:
            continue
        record.string = str(record).replace("HayateTestSerif", family)
    for name_id in (1, 4, 6):
        font["name"].setName(family, name_id, 3, 1, 0x409)
    return font


subset, outdir = sys.argv[1], sys.argv[2]
for family, code, advance, gpos in [
    ("HayateTestDecomposed", 0x301, False, True),
    ("HayateTestPrecomposed", 0xE9, True, False),
]:
    path = os.path.join(outdir, f"{family}.ttf")
    if os.path.exists(path):
        sys.exit(f"{path} exists")
    build(subset, family, code, advance, gpos).save(path)
