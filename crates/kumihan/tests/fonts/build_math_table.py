"""Build the fonts with an OpenType MATH table that the MathML tests use.

Usage:
  python3 -I build_math_table.py OUTFILE good|bad|pieces|cff

The outlines are plain boxes drawn here. "good" sets every constant the tests
read to a value that differs from the fixed ratios of the typesetter, and has
larger versions and assemblies for "(", the radical and the sum sign; "bad"
sets the constants outside the accepted ranges and has none of them; "pieces"
has no MATH table and maps the three parts of a tall "(" to their code points,
for fences built without a table; "cff" is "good" with CFF outlines and also the
three parts of "(", a horizontal assembly of the
arrow and an ideographic full stop. An
existing file is never overwritten.
"""
import os
import sys

from fontTools.feaLib.builder import addOpenTypeFeaturesFromString
from fontTools.fontBuilder import FontBuilder
from fontTools.otlLib.builder import buildMathTable
from fontTools.pens.t2CharStringPen import T2CharStringPen
from fontTools.pens.ttGlyphPen import TTGlyphPen

dst, variant = sys.argv[1], sys.argv[2]
if variant not in ("good", "bad", "pieces", "cff"):
    sys.exit(f"unknown variant {variant}")
if os.path.exists(dst):
    sys.exit(f"{dst} already exists")

# Digits, a few letters and operators, and U+1D465 MATHEMATICAL ITALIC SMALL X.
CHARS = {ord(c): f"c{ord(c):x}" for c in "0123456789abxy+=()"}
CHARS[0x1D465] = "xitalic"
CHARS[0x2211] = "sum"
CHARS[0x221A] = "radical"
CHARS[0x2212] = "minus"
CHARS[0x2192] = "arrow"
# Boxes centred on the axis (name: bottom, top).
CHARS[0x5E] = "hat"
CENTRED = {"minus": (280, 360), "arrow": (250, 390), "hat": (500, 650)}
if variant == "cff":
    # An ideographic full stop that sits in the lower left, as in Japanese fonts.
    CHARS[0x3002] = "kuten"
if variant in ("pieces", "cff"):
    for code in (0x239B, 0x239C, 0x239D):
        CHARS[code] = f"u{code:x}"

# Larger versions (name: top of the box) and assembly pieces, without code points.
TALL = {"paren.1": 1200, "paren.2": 3000, "radical.1": 1500, "sum.1": 1400}
PIECES = {"paren.bottom": 600, "paren.ext": 600, "paren.top": 600}
# The script form of "2" (the "ssty" feature).
SCRIPT = {"c32.script": 700, "c32.script2": 700}


def box(width, top, bottom=0):
    pen = T2CharStringPen(width, None) if variant == "cff" else TTGlyphPen(None)
    pen.moveTo((50, bottom))
    pen.lineTo((50, top))
    pen.lineTo((width - 50, top))
    pen.lineTo((width - 50, bottom))
    pen.closePath()
    return pen.getCharString() if variant == "cff" else pen.glyph()


order = [".notdef", *CHARS.values(), *TALL, *PIECES, *SCRIPT]
fb = FontBuilder(1000, isTTF=variant != "cff")
fb.setupGlyphOrder(order)
fb.setupCharacterMap(CHARS)
WIDE = {name: 800 for name in TALL}
glyphs = {name: box(WIDE.get(name, 600), TALL.get(name, PIECES.get(name, 700))) for name in order}
for name, (bottom, top) in CENTRED.items():
    glyphs[name] = box(600, top, bottom)
if variant == "cff":
    glyphs["kuten"] = box(400, 250)
    WIDE["kuten"] = 1000
if variant != "cff":
    fb.setupGlyf(glyphs)
fb.setupHorizontalMetrics({name: (WIDE.get(name, 600), 50) for name in order})
fb.setupHorizontalHeader(ascent=880, descent=-120)
family = {
    "good": "HayateTestMathTable",
    "bad": "HayateTestMathTableBad",
    "pieces": "HayateTestMathPieces",
    "cff": "HayateTestMathCff",
}[variant]
fb.setupNameTable({"familyName": family, "styleName": "Regular", "psName": f"{family}-Regular"})
fb.setupOS2(sTypoAscender=880, sTypoDescender=-120, usWinAscent=880, usWinDescent=120)
fb.setupPost()
if variant == "cff":
    fb.setupCFF(f"{family}-Regular", {}, glyphs, {})

GOOD = {
    "ScriptPercentScaleDown": 60,
    "ScriptScriptPercentScaleDown": 40,
    "AxisHeight": 320,
    "FractionRuleThickness": 80,
    "SuperscriptShiftUp": 500,
    "SubscriptShiftDown": 300,
    "FractionNumeratorShiftUp": 700,
    "FractionDenominatorShiftDown": 650,
    "FractionNumeratorGapMin": 150,
    "FractionDenominatorGapMin": 160,
    "RadicalVerticalGap": 200,
    "RadicalRuleThickness": 90,
    "RadicalExtraAscender": 50,
    "RadicalKernBeforeDegree": 100,
    "RadicalKernAfterDegree": -200,
    "RadicalDegreeBottomRaisePercent": 60,
    "SuperscriptBottomMin": 200,
    "SubSuperscriptGapMin": 300,
    "SuperscriptBottomMaxWithSubscript": 400,
    "SpaceAfterScript": 50,
    "FractionNumeratorDisplayStyleShiftUp": 900,
    "FractionDenominatorDisplayStyleShiftDown": 800,
    "FractionNumDisplayStyleGapMin": 150,
    "FractionDenomDisplayStyleGapMin": 160,
    "RadicalDisplayStyleVerticalGap": 250,
    "SuperscriptBaselineDropMax": 200,
    "SubscriptTopMax": 400,
    "SubscriptBaselineDropMin": 50,
    "UpperLimitGapMin": 100,
    "LowerLimitGapMin": 120,
    "DisplayOperatorMinHeight": 1300,
    "AccentBaseHeight": 450,
}
BAD = {
    "ScriptPercentScaleDown": 10,
    "ScriptScriptPercentScaleDown": 200,
    "AxisHeight": 2000,
    "FractionRuleThickness": 0,
    "SuperscriptShiftUp": -5,
    "SubscriptShiftDown": 3000,
}
if variant in ("good", "cff"):
    paren = CHARS[ord("(")]
    buildMathTable(
        fb.font,
        constants=GOOD,
        minConnectorOverlap=100,
        vertGlyphVariants={
            paren: [("paren.1", 1200), ("paren.2", 3000)],
            "radical": [("radical.1", 1500)],
            "sum": [("sum.1", 1400)],
        },
        italicsCorrections={CHARS[ord("a")]: 100, "sum.1": 200},
        topAccentAttachments={CHARS[ord("x")]: 400, "hat": 200},
        mathKerns={CHARS[ord("a")]: {"TopRight": ([], [-50])}},
        horizGlyphAssembly=(
            {
                "arrow": (
                    [
                        ("arrow", 0, 0, 200, 600),
                        ("arrow", 1, 200, 200, 600),
                        ("arrow", 0, 200, 0, 600),
                    ],
                    0,
                )
            }
            if variant == "cff"
            else {}
        ),
        vertGlyphAssembly={
            paren: (
                [
                    ("paren.bottom", 0, 0, 200, 600),
                    ("paren.ext", 1, 200, 200, 600),
                    ("paren.top", 0, 200, 0, 600),
                ],
                0,
            ),
        },
    )
    addOpenTypeFeaturesFromString(
        fb.font, "feature ssty { sub c32 from [c32.script c32.script2]; } ssty;"
    )
elif variant == "bad":
    buildMathTable(fb.font, constants=BAD)
fb.save(dst)
