"""Build HayateTestCentered.ttf: punctuation set in the middle of its box, as in Traditional Chinese fonts.

Usage:
  python3 -I build_centered.py OUTFILE

The outlines are plain boxes drawn here: U+3002 in the middle of the em
box, U+300D in the upper left, U+3042 filling it,
and U+203C with an advance narrower than the em. An existing file is
never overwritten.
"""
import os
import sys

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen

dst = sys.argv[1]
if os.path.exists(dst):
    sys.exit(f"{dst} already exists")

# (left, bottom, right, top)
BOXES = {
    ".notdef": (100, 0, 900, 700),
    "period": (350, 230, 650, 530),
    "bracket": (50, 450, 400, 800),
    "a": (100, 0, 900, 760),
    "double": (80, 0, 520, 760),
}
NARROW = {"double": 600}


def box(left, bottom, right, top):
    pen = TTGlyphPen(None)
    pen.moveTo((left, bottom))
    pen.lineTo((left, top))
    pen.lineTo((right, top))
    pen.lineTo((right, bottom))
    pen.closePath()
    return pen.glyph()


fb = FontBuilder(1000, isTTF=True)
fb.setupGlyphOrder(list(BOXES))
fb.setupCharacterMap({0x3002: "period", 0x300D: "bracket", 0x3042: "a", 0x203C: "double"})
fb.setupGlyf({name: box(*rect) for name, rect in BOXES.items()})
fb.setupHorizontalMetrics(
    {name: (NARROW.get(name, 1000), rect[0]) for name, rect in BOXES.items()}
)
fb.setupHorizontalHeader(ascent=880, descent=-120)
fb.setupNameTable(
    {"familyName": "HayateTestCentered", "styleName": "Regular", "psName": "HayateTestCentered-Regular"}
)
fb.setupOS2(sTypoAscender=880, sTypoDescender=-120, usWinAscent=880, usWinDescent=120)
fb.setupPost()
fb.save(dst)
