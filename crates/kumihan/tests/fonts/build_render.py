"""Build the fonts that the glyph-image tests draw with.

  HayateTestColor.ttf     U+1F600 is a colour glyph (COLR v0, two layers, CPAL).
  HayateTestVariable.ttf  A variable font with a `wght` axis (100 to 900, default 400);
                          the heavier the weight, the wider and the lower the glyphs.

Both are cut from HayateTestSerif.ttf, so they carry the same license (OFL.txt); only
the family name, the glyph set and the tables below differ.

Usage (needs fontTools):
  python3 -I build_render.py HayateTestSerif.ttf .
"""
import copy
import os
import sys

from fontTools import subset
from fontTools.colorLib.builder import buildCOLR, buildCPAL
from fontTools.designspaceLib import (
    AxisDescriptor,
    DesignSpaceDocument,
    SourceDescriptor,
)
from fontTools.ttLib import TTFont
from fontTools.varLib import build as build_variable

src, outdir = sys.argv[1], sys.argv[2]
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


color()
variable()
