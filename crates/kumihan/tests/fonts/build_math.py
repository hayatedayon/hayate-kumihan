"""Build HayateTestMath.ttf: the few math alphanumeric letters the MathML tests use.

Usage:
  python3 -I build_math.py OUTFILE

The outlines are plain boxes drawn here. The font has no Latin letters,
so the tests can tell a mapped letter from the original one. An existing
file is never overwritten.
"""
import os
import sys

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen

dst = sys.argv[1]
if os.path.exists(dst):
    sys.exit(f"{dst} already exists")

# MATHEMATICAL ITALIC SMALL X and MATHEMATICAL BOLD SMALL V.
CHARS = {0x1D465: "xitalic", 0x1D42F: "vbold"}


def box(width):
    pen = TTGlyphPen(None)
    pen.moveTo((50, 0))
    pen.lineTo((50, 500))
    pen.lineTo((width - 50, 500))
    pen.lineTo((width - 50, 0))
    pen.closePath()
    return pen.glyph()


order = [".notdef", *CHARS.values()]
fb = FontBuilder(1000, isTTF=True)
fb.setupGlyphOrder(order)
fb.setupCharacterMap(CHARS)
fb.setupGlyf({name: box(700) for name in order})
fb.setupHorizontalMetrics({name: (700, 50) for name in order})
fb.setupHorizontalHeader(ascent=880, descent=-120)
fb.setupNameTable({"familyName": "HayateTestMath", "styleName": "Regular", "psName": "HayateTestMath-Regular"})
fb.setupOS2(sTypoAscender=880, sTypoDescender=-120, usWinAscent=880, usWinDescent=120)
fb.setupPost()
fb.save(dst)
