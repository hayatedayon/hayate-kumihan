"""Build HayateTestOffsets.ttf: a GPOS single adjustment and a mark anchor on the same base.

Usage: python3 -I build_offsets.py SUBSET OUTPUT, where SUBSET holds U+0041, U+300C and U+3042.
The mark is U+3099 (no advance, a copy of the outline of U+300C). `halt` moves U+300C to the
left by half an em and halves its advance; `vhal` moves U+3042 up by half an em and halves its
vertical advance; `halt` also narrows U+0041; `vpal` takes away the whole vertical advance of
U+3042; `mark` puts U+3099 on an anchor of U+300C.
"""

import sys

from fontTools.feaLib.builder import addOpenTypeFeaturesFromString
from fontTools.ttLib import TTFont

font = TTFont(sys.argv[1])
cmap = font.getBestCmap()
base = cmap[0x300C]
kana = cmap[0x3042]
latin = cmap[0x41]
mark = "uni3099"
font.setGlyphOrder(font.getGlyphOrder() + [mark])
font["glyf"].glyphs[mark] = font["glyf"][base]
font["glyf"].glyphOrder = font.getGlyphOrder()
font["hmtx"][mark] = (0, font["hmtx"][base][1])
if "vmtx" in font:
    font["vmtx"][mark] = font["vmtx"][base]
for table in font["cmap"].tables:
    if table.isUnicode():
        table.cmap[0x3099] = mark
for tag in ("GPOS", "GSUB", "GDEF"):
    if tag in font:
        del font[tag]
addOpenTypeFeaturesFromString(
    font,
    f"""
    markClass {mark} <anchor 0 0> @dot;
    feature halt {{ pos {base} <-1024 0 -1024 0>; pos {latin} <0 0 -512 0>; }} halt;
    feature vhal {{ pos {kana} <0 1024 0 -1024>; }} vhal;
    feature vpal {{ pos {kana} <0 0 0 -2048>; }} vpal;
    feature mark {{ pos base {base} <anchor 1500 1200> mark @dot; }} mark;
    """,
)
for record in font["name"].names:
    if record.nameID == 0 or record.nameID >= 13:
        continue
    record.string = str(record).replace("HayateTestSerif", "HayateTestOffsets")
for name_id in (1, 4, 6):
    font["name"].setName("HayateTestOffsets", name_id, 3, 1, 0x409)
font.save(sys.argv[2])
