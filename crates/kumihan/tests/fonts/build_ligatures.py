"""Build the ligature test fonts: HayateTestLigatures.ttf and its variants.

Usage:
  python3 -I build_ligatures.py OUTDIR

The outlines are plain boxes drawn here. The fonts ligate "fi", "ffi",
the Arabic lam-alef (keeping a fatha on it as a separate mark) and two em
dashes, whose ligature is two ems tall so that it can stand upright in
vertical writing. An existing
file is never overwritten.

  HayateTestLigatures.ttf          GDEF has caret positions inside each ligature
  HayateTestLigaturesPlain.ttf     no caret positions
  HayateTestLigaturesVariable.ttf  a wght axis; the caret in "fi" moves with it
  HayateTestLigaturesDescending.ttf  the carets of a ligature listed from the right
  HayateTestLigaturesMarkFirst.ttf   "fi" comes out as a mark glyph, then the ligature
"""
import os
import sys

from fontTools.feaLib.builder import addOpenTypeFeaturesFromString
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib.tables import otTables as ot
from fontTools.varLib.builder import buildVarData, buildVarRegionList, buildVarStore

CHARS = {
    0x20: "space",
    0x61: "a",
    0x66: "f",
    0x69: "i",
    0x6C: "l",
    0x0627: "alef",
    0x0644: "lam",
    0x064E: "fatha",
    0x2014: "dash",
}
# Advances. A ligature is not as wide as the letters it replaces.
ADVANCES = {
    ".notdef": 500,
    "space": 300,
    "a": 500,
    "f": 500,
    "i": 300,
    "l": 300,
    "alef": 300,
    "lam": 500,
    "fatha": 0,
    "f_i": 900,
    "f_f_i": 1300,
    "lam_alef": 800,
    "dash": 1000,
    "dash_dash": 2000,
}
FEATURES = """
languagesystem DFLT dflt;
languagesystem latn dflt;
languagesystem arab dflt;
@bases = [a f i l alef lam dash];
@ligatures = [f_i f_f_i lam_alef dash_dash];
@marks = [fatha];
feature liga {
    sub f f i by f_f_i;
    sub f i by f_i;
} liga;
feature rlig {
    lookupflag IgnoreMarks;
    sub lam alef by lam_alef;
    lookupflag 0;
    sub dash dash by dash_dash;
} rlig;
table GDEF {
    GlyphClassDef @bases, @ligatures, @marks, ;
%s} GDEF;
"""
# Far from the equal split, so a test can tell which one was used.
CARETS = """    LigatureCaretByPos f_i 600;
    LigatureCaretByPos f_f_i 400 800;
    LigatureCaretByPos lam_alef 200;
"""


def box(width):
    pen = TTGlyphPen(None)
    if width:
        pen.moveTo((20, 0))
        pen.lineTo((20, 500))
        pen.lineTo((width - 20, 500))
        pen.lineTo((width - 20, 0))
        pen.closePath()
    else:
        pen.moveTo((-200, 600))
        pen.lineTo((-200, 700))
        pen.lineTo((-100, 700))
        pen.lineTo((-100, 600))
        pen.closePath()
    return pen.glyph()


def add_variable_caret(font):
    """Add a wght axis and make the caret of f_i 100 units later at the heaviest weight."""
    gdef = font["GDEF"].table
    carets = gdef.LigCaretList
    glyph = carets.LigGlyph[carets.Coverage.glyphs.index("f_i")]
    value = ot.CaretValue()
    value.Format = 3
    value.Coordinate = 600
    value.DeviceTable = ot.Device()
    # A variation index: outer 0, inner 0.
    value.DeviceTable.StartSize = 0
    value.DeviceTable.EndSize = 0
    value.DeviceTable.DeltaFormat = 0x8000
    glyph.CaretValue = [value]
    regions = buildVarRegionList([{"wght": (0.0, 1.0, 1.0)}], ["wght"])
    gdef.VarStore = buildVarStore(regions, [buildVarData([0], [[100]], optimize=False)])
    gdef.Version = 0x00010003


# Takes the place of "fi" in one cluster: the mark first.
MARK_FIRST = """feature clig {
    sub f_i by fatha f_i;
} clig;
"""


def build(path, carets, variable=False, descending=False, mark_first=False):
    if os.path.exists(path):
        sys.exit(f"{path} already exists")
    name = os.path.splitext(os.path.basename(path))[0]
    order = list(ADVANCES)
    fb = FontBuilder(1000, isTTF=True)
    fb.setupGlyphOrder(order)
    fb.setupCharacterMap(CHARS)
    fb.setupGlyf({glyph: box(ADVANCES[glyph]) for glyph in order})
    fb.setupHorizontalMetrics(
        {glyph: (ADVANCES[glyph], 20 if ADVANCES[glyph] else -200) for glyph in order}
    )
    fb.setupHorizontalHeader(ascent=880, descent=-120)
    fb.setupVerticalMetrics(
        {glyph: (2000 if glyph == "dash_dash" else 1000, 0) for glyph in order}
    )
    fb.setupVerticalHeader(ascent=500, descent=-500)
    fb.setupNameTable(
        {"familyName": name, "styleName": "Regular", "psName": f"{name}-Regular"}
    )
    fb.setupOS2(sTypoAscender=880, sTypoDescender=-120, usWinAscent=880, usWinDescent=120)
    fb.setupPost()
    if variable:
        fb.setupFvar([("wght", 100, 400, 900, "Weight")], [])
    features = FEATURES % (CARETS if carets else "")
    if mark_first:
        features += MARK_FIRST
    addOpenTypeFeaturesFromString(fb.font, features)
    if descending:
        for glyph in fb.font["GDEF"].table.LigCaretList.LigGlyph:
            glyph.CaretValue.reverse()
    if variable:
        add_variable_caret(fb.font)
    fb.save(path)


out = sys.argv[1]
build(os.path.join(out, "HayateTestLigatures.ttf"), carets=True)
build(os.path.join(out, "HayateTestLigaturesPlain.ttf"), carets=False)
build(os.path.join(out, "HayateTestLigaturesVariable.ttf"), carets=True, variable=True)
build(os.path.join(out, "HayateTestLigaturesDescending.ttf"), carets=True, descending=True)
build(os.path.join(out, "HayateTestLigaturesMarkFirst.ttf"), carets=True, mark_first=True)
