"""Build the fonts that the glyph-image tests draw with.

  HayateTestColor.ttf     U+1F600 is a colour glyph (COLR v0, two layers, CPAL).
  HayateTestColorLayers.ttf  Colour glyphs (COLR v0) at the edges, each with the star as its own outline
                          unless said: U+1F600 has a layer in the colour of the text (0xFFFF), U+1F601
                          1025 layers, U+1F602 1025 layers and no outline of its own, U+1F603 one layer
                          that is blank (and no outline), U+1F604 600 layers (more painting than a glyph
                          gets), U+1F605 1024 layers, U+1F606 a blank layer over an outline of its
                          own, U+1F607 a layer record that points past the layers, over an outline
                          of its own, U+1F608 one opaque layer.
  HayateTestColorPaint.ttf  Colour glyphs (COLR v1) with gradients, a composite, transforms and the
                          colour of the text, and glyphs that are drawn in one colour instead (over a
                          limit, or a paint graph the crate does not draw). See `color_paint`.
  HayateTestVariable.ttf  A variable font with a `wght` axis (100 to 900, default 400);
                          the heavier the weight, the wider and the lower the glyphs.
  HayateTestBitmap.ttf    Colour bitmap glyphs (sbix, PNG): U+1F600 is a bitmap of 255 x 255
                          pixels in a strike of 1 ppem (small to carry, large once scaled),
                          U+1F601 is one of 2 x 2 pixels, U+1F602 is one of 8 x 8 pixels in a
                          strike of 8 ppem (an exact fit).
  HayateTestCbdt.ttf      The same two bitmaps as the first two of HayateTestBitmap.ttf, in CBLC and
                          CBDT tables (format 17, PNG): U+1F600 is 255 x 255, U+1F601 is 2 x 2.
  HayateTestCff.otf       The outlines of the test font as CFF (cubic) charstrings, no instructions.
  HayateTestCollection.ttc  Two faces in one collection: "HayateTestCollA" (the test outlines) and
                          "HayateTestCollB" (the same glyphs, wider and flatter), so the second
                          face of a collection is drawn.
  HayateTestHinted.ttf    TrueType glyphs with instructions: every point of "A" and "B" is
                          rounded to the pixel grid, so the hinted outline differs from the
                          unhinted one at most sizes.
  HayateTestBitmapDupe.ttf  Like HayateTestBitmap.ttf, but U+1F601 is a `dupe` of U+1F600 (the
                          glyph of 255 x 255 pixels in a strike of 1 ppem).
  HayateTestCbdtIhdr.ttf  Like HayateTestCbdt.ttf, but the PNG of U+1F601 says in its header that
                          it is 4000 x 4000 pixels (the glyph metrics say 2 x 2, and the PNG
                          holds the pixels of 2 x 2).
  HayateTestCbdtDepth8.ttf  Like HayateTestCbdt.ttf, but the strike says its bit depth is 8 (its
                          PNGs are in colour).
  The last three are made to be refused; no book needs them.
  HayateTestCbdtIndex.ttf  Glyphs of 8 x 8 pixels (a colour of its own each, bearing (1, 7)) in a strike
                          of 8 ppem, in every kind of CBLC index (1 to 5) with the CBDT formats 17,
                          18 and 19. Index 4 holds the glyphs of one strike in pairs of (glyph, offset)
                          and ends in a pair that is only there for the end of the data; index 5 has
                          a glyph that is not in it between two that are.
  HayateTestBitmapPng.ttf  One glyph of 8 x 8 pixels for each kind of PNG pixel that a bitmap font may
                          hold (RGBA, RGB and grey with alpha at 8 and 16 bits, a palette of 8 and 4
                          bits with a transparent entry, grey of 4, 8 and 16 bits), in an `sbix` strike
                          of 8 ppem.
  HayateTestBitmapBig.ttf  PNGs of the largest size that a glyph may have (2000 x 2000 pixels, 4 Mpx)
                          and past it (a side of 2049, and 8192 x 4096), and 32 glyphs that are
                          `dupe`s of the first, in an `sbix` strike of 16 ppem. Made to test that a
                          glyph past the limit is refused and that a PNG that many glyphs share is
                          decoded once.

  HayateTestBomb.ttf      U+3042 only, and a `ccmp` feature that turns it into 65,536 glyphs (four stacked
                          lookups of 16 each). Made to test that the number of glyphs is bounded.
  HayateTestBombVar.ttf   The same font with a `wght` axis (100 to 900) and no variation data. Made to test that
                          what is remembered about a font that makes too many glyphs does not depend on the weight.
  HayateTestBombSmall.ttf U+3042 only, and a `ccmp` feature that turns it into 30 glyphs (under the limit of one word).
                          Made to test that the glyphs of a whole chapter are bounded.
  HayateTestBang.ttf      U+0021 and U+0020, and a `ccmp` feature that turns U+0021 into 256 glyphs. Made to test that
                          a long word is not shaped in one piece.
  HayateTestIndic.ttf     The smallest set of Thai, Lao, Devanagari, Khmer and Myanmar characters for which the shaper
                          reorders, decomposes (SARA AM) or joins, a glyph of its own width for each, and the `GSUB`
                          for a conjunct, a half form, a reph, a subscript and a kinzi. Made to test that these
                          scripts shape as before and that a long word is cut where none of them is broken.
  HayateTestIvs.ttf       The test glyphs and one pair of a `cmap` subtable of format 14: U+543E and the
                          variation selector U+E0100 have the glyph of U+8F29.

  HayateTestCbdtWide.ttf   A `CBLC` of 40 strikes that all point to one array of 1000 index subtable
                          records, of which only the last covers the glyphs (all but 0), in an index
                          format 5 that lists 1000 glyph numbers (all 0xFFFF). No glyph is found, and
                          the reader has to look at 40 x 2000 elements to know it. Made to test that the number
                          of elements seen for one glyph is bounded; no book needs it.

  HayateTestNotdef.ttf    U+0041 alone, and a `liga` rule of the script `hani` that turns two missing
                          glyphs into the glyph of "A". Made to test that leaving out the shaping of
                          a font without the characters of a word does not change what is drawn.

All are cut from HayateTestSerif.ttf, so they carry the same license (OFL.txt); only
the family name, the glyph set and the tables below differ.

The fonts are written to a temporary folder first and moved to the output folder at the end.
A font that is already in the output folder is never overwritten: the script stops before it
builds anything. Name the fonts to build (color, variable, bitmap, cbdt, hinted, bitmap-dupe,
cbdt-ihdr, cbdt-depth, cbdt-index, bitmap-png, bitmap-big, cbdt-wide, cff, collection, bomb, bomb-variable, bomb-small, bang, ivs, indic, notdef, color-layers, color-paint, color-var)
to build only those; without names it builds all twenty-five.

fontTools 4.61.1 built the fonts in the repository (a rebuild does not give the same bytes:
fontTools writes the time into `head`; the tests compare pixels, not bytes).

Usage (needs fontTools):
  python3 -I build_render.py HayateTestSerif.ttf OUTDIR [color] [variable] [bitmap] [cbdt] [hinted]
                          [bitmap-dupe] [cbdt-ihdr] [cbdt-depth] [cbdt-index] [bitmap-png]
                          [bitmap-big] [cbdt-wide] [cff] [collection] [bomb] [bomb-variable] [bomb-small] [bang] [ivs] [indic] [notdef] [color-layers] [color-paint] [color-var]
"""
import copy
import os
import shutil
import struct
import sys
import tempfile
import zlib

from fontTools import subset
from fontTools.colorLib.builder import buildCOLR, buildCPAL
from fontTools.designspaceLib import (
    AxisDescriptor,
    DesignSpaceDocument,
    SourceDescriptor,
)
from fontTools.ttLib import TTFont
from fontTools.varLib import build as build_variable

src, final_dir = sys.argv[1], sys.argv[2]
NAMES = {
    "color": "HayateTestColor.ttf",
    "color-layers": "HayateTestColorLayers.ttf",
    "color-paint": "HayateTestColorPaint.ttf",
    "color-var": "HayateTestColorVar.ttf",
    "stroke": "HayateTestStroke.ttf",
    "variable": "HayateTestVariable.ttf",
    "bitmap": "HayateTestBitmap.ttf",
    "cbdt": "HayateTestCbdt.ttf",
    "hinted": "HayateTestHinted.ttf",
    "bitmap-dupe": "HayateTestBitmapDupe.ttf",
    "cbdt-ihdr": "HayateTestCbdtIhdr.ttf",
    "cbdt-depth": "HayateTestCbdtDepth8.ttf",
    "cbdt-index": "HayateTestCbdtIndex.ttf",
    "bitmap-png": "HayateTestBitmapPng.ttf",
    "bitmap-big": "HayateTestBitmapBig.ttf",
    "cbdt-wide": "HayateTestCbdtWide.ttf",
    "cff": "HayateTestCff.otf",
    "collection": "HayateTestCollection.ttc",
    "bomb": "HayateTestBomb.ttf",
    "bomb-variable": "HayateTestBombVar.ttf",
    "bomb-small": "HayateTestBombSmall.ttf",
    "bang": "HayateTestBang.ttf",
    "ivs": "HayateTestIvs.ttf",
    "indic": "HayateTestIndic.ttf",
    "notdef": "HayateTestNotdef.ttf",
}
wanted = sys.argv[3:] or list(NAMES)
for name in wanted:
    if name not in NAMES:
        sys.exit("unknown font: %s (choose from %s)" % (name, ", ".join(NAMES)))
    target = os.path.join(final_dir, NAMES[name])
    if os.path.exists(target):
        sys.exit("%s already exists; refusing to overwrite it" % target)
# Everything is written here first (including the masters of the variable font).
outdir = tempfile.mkdtemp(prefix="hayate-fonts-")
TEXT = "あいう吾輩猫ABCabc0123○★ "


def cut(text):
    options = subset.Options()
    options.name_IDs = [0, 13, 14]
    options.hinting = False
    options.layout_features = []
    font = TTFont(src)
    subsetter = subset.Subsetter(options)
    subsetter.populate(text=text)
    subsetter.subset(font)
    return font


def rename(font, family, style="Regular"):
    name = font["name"]
    keep = {
        (r.nameID, r.platformID, r.platEncID, r.langID): r.toUnicode()
        for r in name.names
        if r.nameID in (0, 13, 14)
    }
    name.names = []
    for (nid, pid, eid, lid), text in keep.items():
        name.setName(text, nid, pid, eid, lid)
    for nid, text in (
        (1, family),
        (2, style),
        (3, family + "-" + style + ";test"),
        (4, family + " " + style),
        (5, "Version 1.000"),
        (6, family + "-" + style),
    ):
        name.setName(text, nid, 3, 1, 0x409)
        name.setName(text, nid, 1, 0, 0)


def color():
    font = cut(TEXT)
    cmap = font.getBestCmap()
    circle, star = cmap[0x25CB], cmap[0x2605]
    order = font.getGlyphOrder() + ["emoji"]
    font.setGlyphOrder(order)
    glyf = font["glyf"]
    from fontTools.ttLib.tables._g_l_y_f import Glyph

    glyf["emoji"] = Glyph()
    font["hmtx"].metrics["emoji"] = (1000, 0)
    if "vmtx" in font:
        font["vmtx"].metrics["emoji"] = (1000, 0)
    font["maxp"].numGlyphs = len(order)
    from fontTools.ttLib.tables._c_m_a_p import CmapSubtable

    wide = CmapSubtable.newSubtable(12)
    wide.platformID, wide.platEncID, wide.language = 3, 10, 0
    wide.cmap = dict(cmap)
    wide.cmap[0x1F600] = "emoji"
    font["cmap"].tables = [wide]
    font["COLR"] = buildCOLR({"emoji": [(circle, 0), (star, 1)]}, version=0)
    font["CPAL"] = buildCPAL([[(0.9, 0.2, 0.1, 1.0), (0.1, 0.3, 0.9, 0.8)]])
    rename(font, "HayateTestColor")
    font.save(os.path.join(outdir, "HayateTestColor.ttf"))


def color_layers():
    from fontTools.ttLib.tables._c_m_a_p import CmapSubtable
    from fontTools.ttLib.tables._g_l_y_f import Glyph

    font = cut(TEXT)
    cmap = font.getBestCmap()
    circle, star, space = cmap[0x25CB], cmap[0x2605], cmap[0x20]
    glyf = font["glyf"]
    names = ["fg", "over", "overblank", "blank", "heavy", "full", "blankown", "broken", "single"]
    order = font.getGlyphOrder() + names
    font.setGlyphOrder(order)
    for name in names:
        if name in ("overblank", "blank"):
            glyf[name] = Glyph()
            font["hmtx"].metrics[name] = (1000, 0)
        else:
            glyf[name] = copy.deepcopy(glyf[star])
            font["hmtx"].metrics[name] = font["hmtx"].metrics[star]
        if "vmtx" in font:
            font["vmtx"].metrics[name] = font["vmtx"].metrics[star]
    font["maxp"].numGlyphs = len(order)
    wide = CmapSubtable.newSubtable(12)
    wide.platformID, wide.platEncID, wide.language = 3, 10, 0
    wide.cmap = dict(cmap)
    for i, name in enumerate(names):
        wide.cmap[0x1F600 + i] = name
    font["cmap"].tables = [wide]
    font["COLR"] = buildCOLR(
        {
            "fg": [(circle, 0xFFFF), (star, 0)],
            "over": [(circle, 0)] * 1025,
            "overblank": [(circle, 0)] * 1025,
            "blank": [(space, 0)],
            "heavy": [(circle, 0)] * 600,
            "full": [(circle, 0)] * 1024,
            "blankown": [(space, 0)],
            "broken": [(circle, 0)],
            "single": [(circle, 0)],
        },
        version=0,
    )
    font["CPAL"] = buildCPAL([[(0.9, 0.2, 0.1, 1.0)]])
    rename(font, "HayateTestColorLayers")
    font.save(os.path.join(outdir, "HayateTestColorLayers.ttf"))
    # fontTools only writes layer records that exist, so the last glyph's count is changed in
    # the saved file.
    path = os.path.join(outdir, "HayateTestColorLayers.ttf")
    saved = TTFont(path)
    gid = order.index("broken")
    table = saved.reader.tables["COLR"].offset
    saved.close()
    with open(path, "rb") as f:
        data = bytearray(f.read())
    count, records = struct.unpack_from(">HI", data, table + 2)
    for i in range(count):
        at = table + records + 6 * i
        if struct.unpack_from(">H", data, at)[0] == gid:
            struct.pack_into(">H", data, at + 4, 60000)
    with open(path, "wb") as f:
        f.write(data)


def color_paint():
    from fontTools.ttLib.tables import otTables as ot
    from fontTools.ttLib.tables._c_m_a_p import CmapSubtable
    from fontTools.ttLib.tables import ttProgram
    from fontTools.ttLib.tables._g_l_y_f import Glyph, GlyphCoordinates

    font = cut(TEXT)
    cmap = font.getBestCmap()
    circle, star = cmap[0x25CB], cmap[0x2605]
    glyf = font["glyf"]
    F = ot.PaintFormat

    def solid(index, alpha=1.0):
        return {"Format": F.PaintSolid, "PaletteIndex": index, "Alpha": alpha}

    def clip(glyph, paint):
        return {"Format": F.PaintGlyph, "Glyph": glyph, "Paint": paint}

    def layers(*paints):
        return {"Format": F.PaintColrLayers, "Layers": list(paints)}

    def ref(name):
        return {"Format": F.PaintColrGlyph, "Glyph": name}

    def over(source, mode, backdrop):
        return {"Format": F.PaintComposite, "SourcePaint": source, "CompositeMode": mode,
                "BackdropPaint": backdrop}

    def line(stops, extend="pad"):
        return {"Extend": extend, "ColorStop": [
            {"StopOffset": o, "PaletteIndex": i, "Alpha": a} for o, i, a in stops]}

    def linear(stops, extend="pad"):
        return {"Format": F.PaintLinearGradient, "ColorLine": line(stops, extend),
                "x0": 0, "y0": 0, "x1": 1000, "y1": 0, "x2": 0, "y2": 1000}

    def radial(stops, r0, r1, extend="pad"):
        return {"Format": F.PaintRadialGradient, "ColorLine": line(stops, extend),
                "x0": 500, "y0": 350, "r0": r0, "x1": 500, "y1": 350, "r1": r1}

    def sweep(stops, start, end):
        return {"Format": F.PaintSweepGradient, "ColorLine": line(stops),
                "centerX": 500, "centerY": 350, "startAngle": start, "endAngle": end}

    red_blue = [(0.0, 0, 1.0), (1.0, 1, 1.0)]
    base = {
        # The characters U+1F600 and on, in this order.
        "linear": clip(circle, linear(red_blue)),
        "radial": clip(circle, radial([(0.0, 0, 1.0), (1.0, 1, 0.25)], 0, 500)),
        "sweep": clip(circle, sweep(red_blue, 0, 180)),
        "composite": over(clip(star, solid(0)), "src_in", clip(circle, solid(1, 0.5))),
        "turned": {"Format": F.PaintRotateAroundCenter, "angle": 90, "centerX": 500,
                   "centerY": 350, "Paint": clip(star, {"Format": F.PaintTranslate, "dx": 0,
                                                        "dy": 0, "Paint": linear(red_blue)})},
        "ink": layers(clip(circle, solid(0xFFFF)),
                      clip(star, linear([(0.0, 0xFFFF, 0.5), (1.0, 1, 1.0)]))),
        "stacked": clip(circle, linear([(0.5, 0, 1.0), (0.5, 1, 1.0)])),
        "negative": clip(circle, radial([(0.5, 0, 1.0), (1.5, 1, 1.0)], 0, 200, "repeat")),
        # Drawn in one colour: more to walk than a glyph gets.
        "wide": layers(ref("wide1"), ref("wide1")),
        "nested": clip(circle, ref("nest1")),
        "cycle": clip(circle, ref("cycle")),
        "deep": ref("deep1"),
        "loose": clip(circle, layers(solid(0), clip(star, solid(1)))),
        "blankwide": layers(ref("wide1"), ref("wide1")),
        # One glyph without any line, used as a clip many times, then one that draws.
        "dots": layers(*([clip("dot", solid(0))] * 200 + [clip(circle, solid(1))])),
        # These two also have layers of version 0: the walk of the first is refused,
        # and the second costs too much to draw once it is large.
        "olderwalk": layers(ref("wide1"), ref("wide1")),
        "olderdraw": layers(*([clip(circle, solid(0))] * 600)),
        # A sweep of no width before one whose stops are all at one place.
        "flat": layers(clip(circle, sweep(red_blue, 90, 90)),
                       clip(circle, sweep([(0.5, 0, 1.0), (0.5, 1, 1.0)], 0, 180))),
        # No clip box of its own, and a first layer that has one.
        "boxless": layers(ref("boxed"), clip(star, solid(1))),
        "boxed": clip(circle, solid(0)),
    }
    for i in range(1, 20):
        base["wide%d" % i] = layers(ref("wide%d" % (i + 1)), ref("wide%d" % (i + 1)))
        base["nest%d" % i] = clip(circle, ref("nest%d" % (i + 1)))
    base["wide20"] = clip(circle, solid(0))
    base["nest20"] = clip(circle, solid(0))
    for i in range(1, 70):
        base["deep%d" % i] = {"Format": F.PaintTranslate, "dx": 1, "dy": 0,
                              "Paint": ref("deep%d" % (i + 1))}
    base["deep70"] = clip(circle, solid(0))

    order = font.getGlyphOrder() + list(base) + ["dot", "comb"]
    font.setGlyphOrder(order)
    # One contour of one point.
    dot = Glyph()
    dot.numberOfContours = 1
    dot.coordinates = GlyphCoordinates([(500, 500)])
    dot.endPtsOfContours, dot.flags = [0], bytearray([1])
    dot.program = ttProgram.Program()
    dot.program.fromBytecode(b"")
    glyf["dot"] = dot
    font["hmtx"].metrics["dot"] = (1000, 500)
    # One contour that goes up and down 400 times: cheap when small, too much work when large.
    comb = Glyph()
    comb.numberOfContours = 1
    comb.coordinates = GlyphCoordinates([(i * 5 // 2, 700 * (i % 2)) for i in range(800)])
    comb.endPtsOfContours, comb.flags = [799], bytearray([1] * 800)
    comb.program = dot.program
    glyf["comb"] = comb
    font["hmtx"].metrics["comb"] = (1000, 0)
    if "vmtx" in font:
        font["vmtx"].metrics["dot"] = font["vmtx"].metrics[star]
        font["vmtx"].metrics["comb"] = font["vmtx"].metrics[star]
    for name in base:
        if name == "blankwide":
            glyf[name] = Glyph()
            font["hmtx"].metrics[name] = (1000, 0)
        else:
            glyf[name] = copy.deepcopy(glyf[star])
            font["hmtx"].metrics[name] = font["hmtx"].metrics[star]
        if "vmtx" in font:
            font["vmtx"].metrics[name] = font["vmtx"].metrics[star]
    font["maxp"].numGlyphs = len(order)
    wide = CmapSubtable.newSubtable(12)
    wide.platformID, wide.platEncID, wide.language = 3, 10, 0
    wide.cmap = dict(cmap)
    wide.cmap[0x1F611] = "comb"
    mapped = ["linear", "radial", "sweep", "composite", "turned", "ink", "stacked", "negative",
              "wide", "nested", "cycle", "deep", "loose", "blankwide",
              "dots", "olderwalk", "olderdraw"]
    after = {0x1F612: "flat", 0x1F613: "boxless"}
    wide.cmap.update(after)
    for i, name in enumerate(mapped):
        wide.cmap[0x1F600 + i] = name
    font["cmap"].tables = [wide]
    font["COLR"] = buildCOLR(base, version=1, glyphMap=font.getReverseGlyphMap(),
                             # The first box holds its glyph; the second cuts it.
                              clipBoxes={"linear": (0, -200, 2048, 1800),
                                         "radial": (0, -100, 1000, 800),
                                         "boxed": (0, 0, 100, 100)})
    table = font["COLR"].table
    table.BaseGlyphRecordArray = ot.BaseGlyphRecordArray()
    table.LayerRecordArray = ot.LayerRecordArray()
    bases, records = [], []
    for name in sorted(["olderwalk", "olderdraw"], key=font.getGlyphID):
        record, layer = ot.BaseGlyphRecord(), ot.LayerRecord()
        record.BaseGlyph, record.FirstLayerIndex, record.NumLayers = name, len(records), 1
        layer.LayerGlyph, layer.PaletteIndex = circle, 1
        bases.append(record)
        records.append(layer)
    table.BaseGlyphRecordArray.BaseGlyphRecord = bases
    table.BaseGlyphRecordCount = len(bases)
    table.LayerRecordArray.LayerRecord = records
    table.LayerRecordCount = len(records)
    font["CPAL"] = buildCPAL([[(1.0, 0.0, 0.0, 1.0), (0.0, 0.0, 1.0, 1.0)]])
    rename(font, "HayateTestColorPaint")
    font.save(os.path.join(outdir, "HayateTestColorPaint.ttf"))


def color_var():
    """U+1F600 is a gradient with two stops (COLR version 1) on a `wght` axis (100 to 900, default
    400). At 900 the second stop has moved onto the first: a gradient whose stops are apart at the
    default and all at one place at the other end of the axis."""
    from fontTools.ttLib import newTable
    from fontTools.ttLib.tables import otTables as ot
    from fontTools.ttLib.tables._f_v_a_r import Axis
    from fontTools.varLib import builder as var_builder

    font = cut(TEXT)
    cmap = font.getBestCmap()
    circle, star = cmap[0x25CB], cmap[0x2605]
    glyf = font["glyf"]
    order = font.getGlyphOrder() + ["fade"]
    font.setGlyphOrder(order)
    glyf["fade"] = copy.deepcopy(glyf[star])
    font["hmtx"].metrics["fade"] = font["hmtx"].metrics[star]
    if "vmtx" in font:
        font["vmtx"].metrics["fade"] = font["vmtx"].metrics[star]
    font["maxp"].numGlyphs = len(order)
    wide_cmap(font, {0x1F600: "fade"})

    axis = Axis()
    axis.axisTag = "wght"
    axis.minValue, axis.defaultValue, axis.maxValue = 100, 400, 900
    axis.axisNameID = 256
    font["name"].setName("Weight", 256, 3, 1, 0x409)
    fvar = newTable("fvar")
    fvar.axes = [axis]
    fvar.instances = []
    font["fvar"] = fvar

    regions = var_builder.buildVarRegionList([{"wght": (0.0, 1.0, 1.0)}], ["wght"])
    # The offset and the alpha of the second stop: -0.5 (F2DOT14) and nothing.
    data = var_builder.buildVarData([0], [[-8192], [0]], optimize=False)
    store = var_builder.buildVarStore(regions, [data])
    none = 0xFFFFFFFF
    stops = [
        {"StopOffset": 0.5, "PaletteIndex": 0, "Alpha": 1.0, "VarIndexBase": none},
        {"StopOffset": 1.0, "PaletteIndex": 1, "Alpha": 1.0, "VarIndexBase": 0},
    ]
    gradient = {"Format": ot.PaintFormat.PaintVarLinearGradient,
                "ColorLine": {"Extend": "pad", "ColorStop": stops},
                "x0": 0, "y0": 0, "x1": 1000, "y1": 0, "x2": 0, "y2": 1000, "VarIndexBase": none}
    font["COLR"] = buildCOLR(
        {"fade": {"Format": ot.PaintFormat.PaintGlyph, "Glyph": circle, "Paint": gradient}},
        version=1, glyphMap=font.getReverseGlyphMap(), varStore=store)
    font["CPAL"] = buildCPAL([[(1.0, 0.0, 0.0, 1.0), (0.0, 0.0, 1.0, 1.0)]])
    rename(font, "HayateTestColorVar")
    font.save(os.path.join(outdir, "HayateTestColorVar.ttf"))


def stroke():
    """Two outlines whose lines (`-webkit-text-stroke`) are refused: U+25CB, a curve that turns
    back on itself along one line, whose line has points far outside it, and U+2605, a comb of
    many upright edges, whose line costs more to paint than a glyph gets while its fill does
    not."""
    from fontTools.pens.ttGlyphPen import TTGlyphPen

    font = cut(TEXT)
    cmap = font.getBestCmap()

    def draw(name, pen):
        font["glyf"][name] = pen.glyph()
        font["glyf"][name].recalcBounds(font["glyf"])
        font["hmtx"][name] = (font["head"].unitsPerEm, font["glyf"][name].xMin)

    back = TTGlyphPen(None)
    back.moveTo((120, 120))
    back.qCurveTo((215, 216), (211, 212))
    back.lineTo((41, 42))
    back.closePath()
    draw(cmap[0x25CB], back)

    comb, count, em = TTGlyphPen(None), 200, font["head"].unitsPerEm
    comb.moveTo((0, 0))
    for i in range(1, count):
        comb.lineTo((i * em // count, em if i % 2 else 0))
    comb.closePath()
    draw(cmap[0x2605], comb)
    rename(font, "HayateTestStroke")
    font.save(os.path.join(outdir, "HayateTestStroke.ttf"))


def variable():
    base = cut(TEXT)
    rename(base, "HayateTestVariable")
    doc = DesignSpaceDocument()
    axis = AxisDescriptor()
    axis.name, axis.tag = "Weight", "wght"
    axis.minimum, axis.default, axis.maximum = 100, 400, 900
    doc.addAxis(axis)
    tmp = []
    for weight, factor in ((100, 0.85), (400, 1.0), (900, 1.25)):
        font = copy.deepcopy(base)
        glyf = font["glyf"]
        for gname in font.getGlyphOrder():
            glyph = glyf[gname]
            if glyph.isComposite() or glyph.numberOfContours == 0:
                continue
            coords = glyph.coordinates
            for i in range(len(coords)):
                x, y = coords[i]
                coords[i] = (round(x * factor), round(y * (2 - factor) * 0.5 + y * 0.5))
        # 縦組みの表は変えない（太さの軸の動きは横の幅と字の形で確かめる）。
        for gname, (adv, lsb) in list(font["hmtx"].metrics.items()):
            font["hmtx"].metrics[gname] = (round(adv * factor), round(lsb * factor))
        path = os.path.join(outdir, "master-%d.ttf" % weight)
        font.save(path)
        tmp.append(path)
        source = SourceDescriptor()
        source.path = path
        source.location = {"Weight": weight}
        doc.addSource(source)
    variable_font, _, _ = build_variable(doc)
    variable_font.save(os.path.join(outdir, "HayateTestVariable.ttf"))
    for path in tmp:
        os.remove(path)



def wide_cmap(font, extra):
    from fontTools.ttLib.tables._c_m_a_p import CmapSubtable

    cmap = font.getBestCmap()
    wide = CmapSubtable.newSubtable(12)
    wide.platformID, wide.platEncID, wide.language = 3, 10, 0
    wide.cmap = dict(cmap)
    wide.cmap.update(extra)
    font["cmap"].tables = [wide]


def add_empty_glyphs(font, names):
    from fontTools.ttLib.tables._g_l_y_f import Glyph

    order = font.getGlyphOrder() + list(names)
    font.setGlyphOrder(order)
    for name in names:
        font["glyf"][name] = Glyph()
        font["hmtx"].metrics[name] = (1000, 0)
        if "vmtx" in font:
            font["vmtx"].metrics[name] = (1000, 0)
    font["maxp"].numGlyphs = len(order)


def png(width, height, rgba, claimed=None):
    """A PNG of one colour. `claimed` is the size the header says (not the size of the pixels)."""

    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    row = b"\x00" + bytes(rgba) * width
    claimed_width, claimed_height = claimed or (width, height)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", claimed_width, claimed_height, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(row * height))
        + chunk(b"IEND", b"")
    )


def png_of(width, height, color_type, depth, row, palette=None, alpha=None):
    """A PNG whose every row is `row` (the bytes of one row, without the filter byte).

    `color_type` and `depth` are the ones of the PNG header (6 is RGBA, 3 is a palette, 0 is grey,
    4 is grey with alpha, 2 is RGB). `palette` is a list of (r, g, b), and `alpha` the values of
    the `tRNS` chunk of a palette.
    """

    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    out = b"\x89PNG\r\n\x1a\n"
    out += chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, depth, color_type, 0, 0, 0))
    if palette is not None:
        out += chunk(b"PLTE", b"".join(bytes(c) for c in palette))
    if alpha is not None:
        out += chunk(b"tRNS", bytes(alpha))
    out += chunk(b"IDAT", zlib.compress((b"\x00" + bytes(row)) * height))
    return out + chunk(b"IEND", b"")


def bitmap(dupe=False):
    from fontTools.ttLib import newTable
    from fontTools.ttLib.tables.sbixGlyph import Glyph as SbixGlyph
    from fontTools.ttLib.tables.sbixStrike import Strike

    font = cut(TEXT)
    names = ["big", "small", "exact"]
    add_empty_glyphs(font, names)
    wide_cmap(font, {0x1F600: "big", 0x1F601: "small", 0x1F602: "exact"})
    images = {
        1: {"big": png(255, 255, (200, 30, 30, 255)), "small": png(2, 2, (30, 30, 200, 255))},
        8: {"exact": png(8, 8, (30, 160, 60, 255))},
    }
    sbix = newTable("sbix")
    sbix.version, sbix.flags, sbix.strikes = 1, 1, {}
    for ppem, glyphs in images.items():
        strike = Strike(ppem=ppem, resolution=72)
        for name in font.getGlyphOrder():
            if dupe and ppem == 1 and name == "small":
                strike.glyphs[name] = SbixGlyph(
                    glyphName=name, graphicType="dupe", referenceGlyphName="big"
                )
            elif name in glyphs:
                strike.glyphs[name] = SbixGlyph(
                    glyphName=name, graphicType="png ", imageData=glyphs[name]
                )
            else:
                strike.glyphs[name] = SbixGlyph(glyphName=name)
        sbix.strikes[ppem] = strike
    font["sbix"] = sbix
    family = "HayateTestBitmapDupe" if dupe else "HayateTestBitmap"
    rename(font, family)
    font.save(os.path.join(outdir, family + ".ttf"))


def cbdt(family="HayateTestCbdt", claimed=None, depth=32):
    import io

    font = cut(TEXT)
    names = ["big", "small"]
    add_empty_glyphs(font, names)
    wide_cmap(font, {0x1F600: "big", 0x1F601: "small"})
    images = {"big": (255, png(255, 255, (200, 30, 30, 255))), "small": (2, png(2, 2, (30, 30, 200, 255), claimed))}
    order = font.getGlyphOrder()
    first, last = order.index("big"), order.index("small")

    def metrics(tag):
        values = dict(ascender=0, descender=0, widthMax=255, caretSlopeNumerator=0,
                      caretSlopeDenominator=0, caretOffset=0, minOriginSB=0, minAdvanceSB=0,
                      maxBeforeBL=0, minAfterBL=0, pad1=0, pad2=0)
        body = "".join('<%s value="%d"/>' % kv for kv in values.items())
        return '<sbitLineMetrics direction="%s">%s</sbitLineMetrics>' % (tag, body)

    glyph_locs = "".join('<glyphLoc name="%s"/>' % n for n in order[first:last + 1])
    data = ""
    for name, (size, image) in images.items():
        data += (
            '<cbdt_bitmap_format_17 name="%s"><SmallGlyphMetrics>'
            '<height value="%d"/><width value="%d"/><BearingX value="0"/><BearingY value="0"/>'
            '<Advance value="%d"/></SmallGlyphMetrics><rawimagedata>%s</rawimagedata>'
            "</cbdt_bitmap_format_17>" % (name, size, size, size, image.hex())
        )
    # The glyphs between "big" and "small" are only the two of them (they are added in a row).
    assert last == first + 1
    xml = (
        '<ttFont><CBLC><header version="3.0"/><strike index="0"><bitmapSizeTable>'
        + metrics("hori") + metrics("vert")
        + '<colorRef value="0"/><startGlyphIndex value="%d"/><endGlyphIndex value="%d"/>' % (first, last)
        + '<ppemX value="1"/><ppemY value="1"/><bitDepth value="%d"/><flags value="1"/>' % depth
        + "</bitmapSizeTable>"
        + '<eblc_index_sub_table_1 imageFormat="17" firstGlyphIndex="%d" lastGlyphIndex="%d">' % (first, last)
        + glyph_locs + "</eblc_index_sub_table_1></strike></CBLC>"
        + '<CBDT><header version="3.0"/><strikedata index="0">' + data + "</strikedata></CBDT></ttFont>"
    )
    font.importXML(io.StringIO(xml))
    rename(font, family)
    font.save(os.path.join(outdir, family + ".ttf"))


def sbix_font(family, names, strikes):
    """A font with an `sbix` table. `strikes` is {ppem: {glyph name: PNG bytes or ("dupe", name)}}."""
    from fontTools.ttLib import newTable
    from fontTools.ttLib.tables.sbixGlyph import Glyph as SbixGlyph
    from fontTools.ttLib.tables.sbixStrike import Strike

    font = cut(TEXT)
    add_empty_glyphs(font, names)
    wide_cmap(font, {0x1F600 + n: name for n, name in enumerate(names)})
    sbix = newTable("sbix")
    sbix.version, sbix.flags, sbix.strikes = 1, 1, {}
    for ppem, glyphs in strikes.items():
        strike = Strike(ppem=ppem, resolution=72)
        for name in font.getGlyphOrder():
            value = glyphs.get(name)
            if isinstance(value, tuple):
                strike.glyphs[name] = SbixGlyph(
                    glyphName=name, graphicType="dupe", referenceGlyphName=value[1]
                )
            elif value is not None:
                strike.glyphs[name] = SbixGlyph(
                    glyphName=name, graphicType="png ", imageData=value
                )
            else:
                strike.glyphs[name] = SbixGlyph(glyphName=name)
        sbix.strikes[ppem] = strike
    font["sbix"] = sbix
    rename(font, family)
    font.save(os.path.join(outdir, family + ".ttf"))


def bitmap_png():
    """Glyphs of 8 x 8 pixels in PNGs of every kind of pixel, each one colour, at 8 ppem."""
    pixels = {
        # name: (colour type, bit depth, one row of 8 pixels, palette, alpha)
        "rgba8": (6, 8, bytes((200, 30, 30, 255)) * 8, None, None),
        "rgba16": (6, 16, struct.pack(">4H", 200 * 257, 30 * 257, 30 * 257, 255 * 257) * 8, None, None),
        "rgb8": (2, 8, bytes((10, 200, 60)) * 8, None, None),
        "rgb16": (2, 16, struct.pack(">3H", 10 * 257, 200 * 257, 60 * 257) * 8, None, None),
        "palette8": (3, 8, bytes((1,)) * 8, [(200, 30, 30), (30, 30, 200)], [255, 128]),
        "palette4": (3, 4, bytes((0x11,)) * 4, [(200, 30, 30), (30, 30, 200)], None),
        "grey8": (0, 8, bytes((120,)) * 8, None, None),
        "grey4": (0, 4, bytes((0x88,)) * 4, None, None),
        "grey16": (0, 16, struct.pack(">H", 120 * 257) * 8, None, None),
        "grey-alpha8": (4, 8, bytes((90, 200)) * 8, None, None),
        "grey-alpha16": (4, 16, struct.pack(">2H", 90 * 257, 200 * 257) * 8, None, None),
    }
    glyphs = {
        name: png_of(8, 8, kind, depth, row, palette, alpha)
        for name, (kind, depth, row, palette, alpha) in pixels.items()
    }
    sbix_font("HayateTestBitmapPng", list(pixels), {8: glyphs})


def bitmap_big():
    """Glyphs whose PNGs are as large as the glyph images may be, and larger, at 16 ppem.

    `limit` is 2000 x 2000 pixels (4 Mpx) and `d00` to `d31` are `dupe`s of it. `wide` is 2049 x 8
    (a side past 2048), `tall` is 8 x 2049, and `huge` is 8192 x 4096 (33 Mpx). All are filled
    with one colour, so they take a few kilobytes.
    """
    def solid(width, height):
        return png_of(width, height, 6, 8, bytes((200, 30, 30, 255)) * width)

    names = ["limit", "wide", "tall", "huge"] + ["d%02d" % n for n in range(32)]
    glyphs = {
        "limit": solid(2000, 2000),
        "wide": solid(2049, 8),
        "tall": solid(8, 2049),
        "huge": solid(8192, 4096),
    }
    glyphs.update({"d%02d" % n: ("dupe", "limit") for n in range(32)})
    sbix_font("HayateTestBitmapBig", names, {16: glyphs})


def cbdt_index():
    """Glyphs in every kind of CBLC index (1 to 5) with the CBDT formats 17, 18 and 19, at 8 ppem.

    Each glyph is a bitmap of 8 x 8 pixels in a colour of its own, with a bearing of (1, 7).
    Format 17 has small metrics in CBDT, 18 big metrics in CBDT, and 19 has the metrics in the
    index (so only the indices 2 and 5, which have one set of metrics for all glyphs, hold it).
    """
    import io

    # (index format, image format, glyph names). The names are in the order of the glyphs.
    groups = [
        (1, 17, ["i1f17a", "i1f17b"]),
        (1, 18, ["i1f18"]),
        (2, 19, ["i2f19a", "i2f19b"]),
        (3, 17, ["i3f17"]),
        (3, 18, ["i3f18"]),
        (4, 17, ["i4f17a", "i4f17b"]),
        (4, 18, ["i4f18"]),
        (5, 19, ["i5f19a", "i5gap", "i5f19b"]),
    ]
    names = [n for _, _, g in groups for n in g]
    font = cut(TEXT)
    add_empty_glyphs(font, names)
    wide_cmap(font, {0x1F610 + n: name for n, name in enumerate(names) if name != "i5gap"})
    order = font.getGlyphOrder()
    colour = {}
    for n, name in enumerate(names):
        colour[name] = (40 + 17 * n % 200, 220 - 11 * n % 200, 30 + 53 * n % 220, 255)
    image = {name: png(8, 8, colour[name]) for name in names}

    def metrics(tag):
        values = dict(ascender=0, descender=0, widthMax=8, caretSlopeNumerator=0,
                      caretSlopeDenominator=0, caretOffset=0, minOriginSB=0, minAdvanceSB=0,
                      maxBeforeBL=0, minAfterBL=0, pad1=0, pad2=0)
        body = "".join('<%s value="%d"/>' % kv for kv in values.items())
        return '<sbitLineMetrics direction="%s">%s</sbitLineMetrics>' % (tag, body)

    def small():
        return ('<SmallGlyphMetrics><height value="8"/><width value="8"/><BearingX value="1"/>'
                '<BearingY value="7"/><Advance value="8"/></SmallGlyphMetrics>')

    def big():
        return ('<BigGlyphMetrics><height value="8"/><width value="8"/>'
                '<horiBearingX value="1"/><horiBearingY value="7"/><horiAdvance value="8"/>'
                '<vertBearingX value="1"/><vertBearingY value="7"/><vertAdvance value="8"/>'
                "</BigGlyphMetrics>")

    index = ""
    data = ""
    for index_format, image_format, group in groups:
        ids = [order.index(n) for n in group]
        index += '<eblc_index_sub_table_%d imageFormat="%d" firstGlyphIndex="%d" lastGlyphIndex="%d">' % (
            index_format, image_format, ids[0], ids[-1])
        if index_format in (2, 5):
            size = max(len(image[n]) for n in group) + 4
            index += '<imageSize value="%d"/>' % size + big()
        index += "".join('<glyphLoc name="%s"/>' % n for n in group if n != "i5gap")
        index += "</eblc_index_sub_table_%d>" % index_format
        for name in group:
            if name == "i5gap":
                continue
            if image_format == 17:
                data += ('<cbdt_bitmap_format_17 name="%s">%s<rawimagedata>%s</rawimagedata>'
                         "</cbdt_bitmap_format_17>" % (name, small(), image[name].hex()))
            elif image_format == 18:
                data += ('<cbdt_bitmap_format_18 name="%s">%s<rawimagedata>%s</rawimagedata>'
                         "</cbdt_bitmap_format_18>" % (name, big(), image[name].hex()))
            else:
                data += ('<cbdt_bitmap_format_19 name="%s"><rawimagedata>%s</rawimagedata>'
                         "</cbdt_bitmap_format_19>" % (name, image[name].hex()))
    first, last = order.index(names[0]), order.index(names[-1])
    xml = (
        '<ttFont><CBLC><header version="3.0"/><strike index="0"><bitmapSizeTable>'
        + metrics("hori") + metrics("vert")
        + '<colorRef value="0"/><startGlyphIndex value="%d"/><endGlyphIndex value="%d"/>' % (first, last)
        + '<ppemX value="8"/><ppemY value="8"/><bitDepth value="32"/><flags value="1"/>'
        + "</bitmapSizeTable>" + index + "</strike></CBLC>"
        + '<CBDT><header version="3.0"/><strikedata index="0">' + data + "</strikedata></CBDT></ttFont>"
    )
    font.importXML(io.StringIO(xml))
    rename(font, "HayateTestCbdtIndex")
    font.save(os.path.join(outdir, "HayateTestCbdtIndex.ttf"))


def cbdt_wide():
    """HayateTestCbdt with a `CBLC` of many strikes that cross: every strike points to one array of
    index subtable records, and only the last record covers the glyphs (in an index format 5 whose
    list of glyph numbers is long and never holds them)."""
    import struct
    from fontTools.ttLib.tables.DefaultTable import DefaultTable

    cbdt("HayateTestCbdtWide")
    path = os.path.join(outdir, "HayateTestCbdtWide.ttf")
    font = TTFont(path)
    strikes, records, ids = 40, 1000, 1000
    array = 8 + strikes * 48
    sub = array + records * 8
    table = struct.pack(">HHI", 3, 0, strikes)
    for _ in range(strikes):
        bitmap_size = bytearray(48)
        struct.pack_into(">II", bitmap_size, 0, array, 0)
        struct.pack_into(">I", bitmap_size, 8, records)
        struct.pack_into(">HH", bitmap_size, 40, 0, 0xFFFF)
        bitmap_size[45], bitmap_size[46] = 8, 32
        table += bytes(bitmap_size)
    for i in range(records):
        last = i + 1 == records
        table += struct.pack(">HHI", 0, 0xFFFF if last else 0, sub - array if last else 0)
    table += struct.pack(">HHIIxxxxxxxxI", 5, 17, 0, 4, ids) + b"\xff\xff" * ids
    raw = DefaultTable("CBLC")
    raw.data = table
    font["CBLC"] = raw
    font.save(path)


def hinted():
    from fontTools.ttLib.tables import ttProgram

    font = cut(TEXT)
    cmap = font.getBestCmap()
    glyf = font["glyf"]
    most = 0
    for ch in "AB":
        glyph = glyf[cmap[ord(ch)]]
        glyph.expand(glyf)
        points = len(glyph.coordinates)
        program = ttProgram.Program()
        # Hinting is vertical only (the smooth mode ignores moves along x): set the y axis,
        # push the number of every point, then round each one to the grid (MDAP[1]).
        lines = ["SVTCA[0]", "NPUSHW[ ]", str(points)] + [str(n) for n in range(points)]
        lines += ["MDAP[1]"] * points
        program.fromAssembly(lines)
        glyph.program = program
        most = max(most, points)
    maxp = font["maxp"]
    maxp.maxStackElements = max(maxp.maxStackElements, most + 8)
    maxp.maxSizeOfInstructions = max(maxp.maxSizeOfInstructions, 2 * most + 16)
    rename(font, "HayateTestHinted")
    font.save(os.path.join(outdir, "HayateTestHinted.ttf"))


def cff():
    from fontTools.fontBuilder import FontBuilder
    from fontTools.pens.t2CharStringPen import T2CharStringPen

    src_font = cut(TEXT)
    order = src_font.getGlyphOrder()
    glyph_set = src_font.getGlyphSet()
    upem = src_font["head"].unitsPerEm
    charstrings = {}
    for name in order:
        pen = T2CharStringPen(src_font["hmtx"][name][0], glyph_set)
        glyph_set[name].draw(pen)
        charstrings[name] = pen.getCharString()
    fb = FontBuilder(upem, isTTF=False)
    fb.setupGlyphOrder(order)
    fb.setupCharacterMap(src_font.getBestCmap())
    fb.setupCFF("HayateTestCff-Regular", {"FullName": "HayateTestCff Regular"}, charstrings, {})
    fb.setupHorizontalMetrics({n: src_font["hmtx"][n] for n in order})
    hhea = src_font["hhea"]
    fb.setupHorizontalHeader(ascent=hhea.ascent, descent=hhea.descent)
    fb.setupNameTable(
        {
            "familyName": "HayateTestCff",
            "styleName": "Regular",
            "psName": "HayateTestCff-Regular",
            "fullName": "HayateTestCff Regular",
            "version": "Version 1.000",
        }
    )
    fb.setupOS2(sTypoAscender=hhea.ascent, sTypoDescender=hhea.descent, usWinAscent=hhea.ascent,
                usWinDescent=-hhea.descent)
    fb.setupPost()
    font = fb.font
    # Keep the license names of the source (name IDs 0, 13 and 14).
    for r in src_font["name"].names:
        if r.nameID in (0, 13, 14):
            font["name"].setName(r.toUnicode(), r.nameID, r.platformID, r.platEncID, r.langID)
    font.save(os.path.join(outdir, "HayateTestCff.otf"))


def collection():
    from fontTools.ttLib import TTCollection

    first = cut(TEXT)
    rename(first, "HayateTestCollA")
    second = cut(TEXT)
    glyf = second["glyf"]
    for gname in second.getGlyphOrder():
        glyph = glyf[gname]
        if glyph.isComposite() or glyph.numberOfContours == 0:
            continue
        coords = glyph.coordinates
        for i in range(len(coords)):
            x, y = coords[i]
            coords[i] = (round(x * 1.25), round(y * 0.8))
    for gname, (adv, lsb) in list(second["hmtx"].metrics.items()):
        second["hmtx"].metrics[gname] = (round(adv * 1.25), round(lsb * 1.25))
    rename(second, "HayateTestCollB")
    ttc = TTCollection()
    ttc.fonts = [first, second]
    ttc.save(os.path.join(outdir, "HayateTestCollection.ttc"))


def bomb():
    """One character (U+3042) that four stacked `ccmp` lookups turn into 16 x 16 x 16 x 16 glyphs.

    The shaper stops at 65,536 glyphs for one run, so one character of this font makes that many,
    and a paragraph of them makes far more than a book may hold. Made to test that the number of
    glyphs a text makes is bounded; no book needs it."""
    from fontTools.feaLib.builder import addOpenTypeFeaturesFromString

    font = cut("\u3042")
    glyph = font.getBestCmap()[0x3042]
    fea = "languagesystem DFLT dflt;\nlanguagesystem kana dflt;\n"
    for i in range(4):
        fea += "lookup l%d { sub %s by %s; } l%d;\n" % (i, glyph, " ".join([glyph] * 16), i)
    fea += "feature ccmp {\n" + "".join(" lookup l%d;\n" % i for i in range(4)) + "} ccmp;\n"
    addOpenTypeFeaturesFromString(font, fea)
    rename(font, "HayateTestBomb")
    font.save(os.path.join(outdir, "HayateTestBomb.ttf"))


def bomb_small():
    """One character (U+3042) that two stacked `ccmp` lookups turn into 6 x 5 = 30 glyphs: under the
    limit of one word (8 glyphs a character and 32 more), so every word is accepted, and a text made of
    it makes thirty times as many glyphs as characters. Made to test that the glyphs of a whole chapter
    (ruby, tate-chu-yoko and all) are bounded."""
    from fontTools.feaLib.builder import addOpenTypeFeaturesFromString

    font = cut("\u3042")
    glyph = font.getBestCmap()[0x3042]
    fea = "languagesystem DFLT dflt;\nlanguagesystem kana dflt;\n"
    fea += "lookup l0 { sub %s by %s; } l0;\n" % (glyph, " ".join([glyph] * 6))
    fea += "lookup l1 { sub %s by %s; } l1;\n" % (glyph, " ".join([glyph] * 5))
    fea += "feature ccmp {\n lookup l0;\n lookup l1;\n} ccmp;\n"
    addOpenTypeFeaturesFromString(font, fea)
    rename(font, "HayateTestBombSmall")
    font.save(os.path.join(outdir, "HayateTestBombSmall.ttf"))


def bang():
    """U+0021 and U+0020, and a `ccmp` feature that turns U+0021 into 16 x 16 = 256 glyphs.

    A word is cut only before and after what the line-breaking rules allow, and no rule allows a cut
    before `!`, so a long run of `!` (with or without spaces) is one word, and the shaper makes 256
    glyphs of each character. Made to test that the shaper does not take a long word in one piece, so
    what it allocates for one call stays bounded."""
    from fontTools.feaLib.builder import addOpenTypeFeaturesFromString

    font = cut("! ")
    glyph = font.getBestCmap()[0x21]
    fea = "languagesystem DFLT dflt;\nlanguagesystem latn dflt;\n"
    for i in range(2):
        fea += "lookup l%d { sub %s by %s; } l%d;\n" % (i, glyph, " ".join([glyph] * 16), i)
    fea += "feature ccmp {\n lookup l0;\n lookup l1;\n} ccmp;\n"
    addOpenTypeFeaturesFromString(font, fea)
    rename(font, "HayateTestBang")
    font.save(os.path.join(outdir, "HayateTestBang.ttf"))


def notdef_rules():
    """U+0041 alone, and a `liga` rule of the script `hani` that turns two missing glyphs (`.notdef`)
    into the glyph of "A".

    Every other character is missing from this font, and how such a run is shaped depends on the script
    the shaper picks for it. Made to test that leaving out the shaping of a font without the
    characters of a word does not change what is drawn."""
    from fontTools.feaLib.builder import addOpenTypeFeaturesFromString

    font = cut("A")
    glyph = font.getBestCmap()[0x41]
    fea = "languagesystem DFLT dflt;\nlanguagesystem latn dflt;\nlanguagesystem hani dflt;\n"
    fea += "feature liga {\n script hani;\n sub .notdef .notdef by %s;\n} liga;\n" % glyph
    addOpenTypeFeaturesFromString(font, fea)
    rename(font, "HayateTestNotdef")
    font.save(os.path.join(outdir, "HayateTestNotdef.ttf"))


def bomb_variable():
    """The same font as `bomb`, with a `wght` axis (100 to 900) and no variation data. A request for
    a different weight makes a different face of the same font, so a test can check that what is
    remembered about a font that makes too many glyphs does not depend on the weight."""
    from fontTools.ttLib import newTable
    from fontTools.ttLib.tables._f_v_a_r import Axis

    bomb()
    path = os.path.join(outdir, "HayateTestBomb.ttf")
    font = TTFont(path)
    os.remove(path)
    axis = Axis()
    axis.axisTag = "wght"
    axis.minValue, axis.defaultValue, axis.maxValue = 100, 400, 900
    axis.axisNameID = 256
    font["name"].setName("Weight", 256, 3, 1, 0x409)
    fvar = newTable("fvar")
    fvar.axes = [axis]
    fvar.instances = []
    font["fvar"] = fvar
    rename(font, "HayateTestBombVar")
    font.save(os.path.join(outdir, "HayateTestBombVar.ttf"))


def ivs():
    """U+543E followed by the variation selector U+E0100 has the glyph of U+8F29 (a different glyph
    from the one of U+543E on its own): one pair of a `cmap` subtable of format 14."""
    from fontTools.ttLib.tables._c_m_a_p import CmapSubtable

    font = cut(TEXT)
    cmap = font.getBestCmap()
    table = CmapSubtable.newSubtable(14)
    table.platformID, table.platEncID, table.language = 0, 5, 0
    table.cmap = {}
    table.uvsDict = {0xE0100: [(0x543E, cmap[0x8F29])]}
    font["cmap"].tables.append(table)
    rename(font, "HayateTestIvs")
    font.save(os.path.join(outdir, "HayateTestIvs.ttf"))


def indic():
    """The smallest set of characters for which the shaper reorders, decomposes or joins in Thai, Lao,
    Devanagari, Khmer and Myanmar, each with a glyph of its own width (so a test can tell glyphs
    apart by their advance), and the `GSUB` that makes a conjunct, a reph, a subscript or a kinzi.

    Thai/Lao: a consonant, a tone mark, SARA AM (which the shaper splits into a nikhahit and SARA AA and
    moves the nikhahit before the tone mark), and the marks around them. Devanagari: consonants, the
    virama (`akhn` makes KSSA, `half` a half form, `rphf` a reph), the vowel sign I (which moves before
    its consonant). Khmer: the coeng (`blwf` makes a subscript RO) and the vowel sign E (before its
    consonant). Myanmar: the medial RA (before its consonant) and the kinzi (`rphf`). Made to test that
    a long word is cut where none of these is broken, and that these scripts shape as they did before the
    shaper was replaced; no book needs it."""
    import copy

    from fontTools.feaLib.builder import addOpenTypeFeaturesFromString
    from fontTools.ttLib.tables._c_m_a_p import CmapSubtable

    font = cut("A ")
    base = font["glyf"]["A"]
    chars = [
        0x0E01, 0x0E02, 0x0E32, 0x0E33, 0x0E34, 0x0E40, 0x0E48, 0x0E4D,
        0x0E81, 0x0EB2, 0x0EB3, 0x0EB4, 0x0EC9, 0x0ECD,
        0x0915, 0x0937, 0x0930, 0x092F, 0x093E, 0x093F, 0x094D, 0x093C, 0x0902,
        0x1780, 0x179A, 0x17D2, 0x17C1, 0x17B6, 0x17C6,
        0x1000, 0x1004, 0x103A, 0x1039, 0x103B, 0x103C, 0x102D, 0x1031,
        0x200C, 0x200D,
    ]
    extra = ["ksha", "ka_half", "reph", "ro_sub", "kinzi"]
    names = {c: "ind%04X" % c for c in chars}
    new = list(names.values()) + extra
    order = font.getGlyphOrder() + new
    font.setGlyphOrder(order)
    for i, name in enumerate(new):
        font["glyf"][name] = copy.deepcopy(base)
        font["hmtx"].metrics[name] = (400 + 7 * i, 0)
        if "vmtx" in font:
            font["vmtx"].metrics[name] = (1000, 0)
    font["maxp"].numGlyphs = len(order)
    wide = CmapSubtable.newSubtable(12)
    wide.platformID, wide.platEncID, wide.language = 3, 10, 0
    wide.cmap = dict(font.getBestCmap())
    wide.cmap.update({c: n for c, n in names.items()})
    font["cmap"].tables = [wide]
    fea = "languagesystem DFLT dflt;\n"
    for tag in ("deva", "dev2", "khmr", "mym2", "thai", "lao "):
        fea += "languagesystem %s dflt;\n" % tag
    fea += "feature akhn { sub ind0915 ind094D ind0937 by ksha; } akhn;\n"
    fea += "feature half { sub ind0915 ind094D by ka_half; } half;\n"
    fea += "feature rphf { sub ind0930 ind094D by reph; sub ind1004 ind103A ind1039 by kinzi; } rphf;\n"
    fea += "feature blwf { sub ind17D2 ind179A by ro_sub; } blwf;\n"
    addOpenTypeFeaturesFromString(font, fea)
    rename(font, "HayateTestIndic")
    font.save(os.path.join(outdir, "HayateTestIndic.ttf"))


BUILDERS = {
    "color": color,
    "color-layers": color_layers,
    "color-paint": color_paint,
    "color-var": color_var,
    "stroke": stroke,
    "variable": variable,
    "bitmap": bitmap,
    "cbdt": cbdt,
    "hinted": hinted,
    "bitmap-dupe": lambda: bitmap(dupe=True),
    "cbdt-ihdr": lambda: cbdt("HayateTestCbdtIhdr", claimed=(4000, 4000)),
    "cbdt-depth": lambda: cbdt("HayateTestCbdtDepth8", depth=8),
    "cbdt-index": cbdt_index,
    "bitmap-png": bitmap_png,
    "bitmap-big": bitmap_big,
    "cbdt-wide": cbdt_wide,
    "cff": cff,
    "collection": collection,
    "bomb": bomb,
    "bomb-variable": bomb_variable,
    "bomb-small": bomb_small,
    "bang": bang,
    "ivs": ivs,
    "indic": indic,
    "notdef": notdef_rules,
}
try:
    for name in wanted:
        BUILDERS[name]()
    for name in wanted:
        shutil.move(os.path.join(outdir, NAMES[name]), os.path.join(final_dir, NAMES[name]))
finally:
    shutil.rmtree(outdir, ignore_errors=True)
