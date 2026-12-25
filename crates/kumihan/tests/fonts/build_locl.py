"""Build the tiny fonts the vertical mark tests register.

Usage (see README.md):
  python3 -I build_locl.py HayateTestSerif.ttf .

HayateTestLocl has Latin letters and digits, a few kana and Japanese marks, and
U+2025, U+2026, U+22EF, U+FF1B and U+FF1D with dots and bars drawn here:

- a `locl` rule of the Latin script replaces U+2026 with dots on the baseline,
  as the Noto CJK fonts do,
- a `vert` rule gives the marks their vertical forms, and none to the dots the
  `locl` rule makes,
- a `vert` rule of the Chinese language gives U+FF1B a form that other
  languages do not use, as the Noto CJK fonts do.

HayateTestLoclNoVert is the same font without the `vert` rule.
HayateTestLoclContextVert gives the vertical forms of the two leaders by
contextual substitutions and the others by single ones.
"""
import sys

from fontTools import subset
from fontTools.feaLib.builder import addOpenTypeFeaturesFromString
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont

src, outdir = sys.argv[1], sys.argv[2]

TEXT = (
    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789 ."
    "あいうえそして\u3001\u3002\u300c\u300d\uff08\uff09\u30fc\uff1a\u2026"
)


def boxes(*rects):
    pen = TTGlyphPen(None)
    for x0, y0, x1, y1 in rects:
        pen.moveTo((x0, y0))
        pen.lineTo((x0, y1))
        pen.lineTo((x1, y1))
        pen.lineTo((x1, y0))
        pen.closePath()
    return pen.glyph()


def dots(xs, ys):
    return boxes(*[(x, y, x + 200, y + 200) for x in xs for y in ys])


def build(family, vertical, contextual=False):
    font = TTFont(src)
    options = subset.Options()
    options.name_IDs = [0, 13, 14]
    options.layout_features = ["vert"]
    options.hinting = False
    options.glyph_names = True
    cutter = subset.Subsetter(options)
    cutter.populate(text=TEXT)
    cutter.subset(font)
    cmap = font.getBestCmap()
    # 元の字体の `vert` の置き換えを読んでから、表を作り直す。
    pairs = {}
    if "GSUB" in font:
        for lookup in font["GSUB"].table.LookupList.Lookup:
            for table in lookup.SubTable:
                pairs.update(getattr(getattr(table, "ExtSubTable", table), "mapping", {}))
    for tag in ("GSUB", "GPOS", "GDEF", "BASE", "vhea", "vmtx"):
        if tag in font:
            del font[tag]

    ellipsis = cmap[0x2026]
    # 名前: (横の送り, 字形)。縦用の点は、縦の 1 列に並べる。
    new = {
        "leader2": (2048, dots((460, 1388), (680,))),
        "semicolon": (2048, dots((924,), (200, 900))),
        "equal": (2048, boxes((300, 500, 1750, 600), (300, 900, 1750, 1000))),
        "ellipsis.latin": (1800, dots((200, 800, 1400), (0,))),
        "ellipsis.vert": (2048, dots((924,), (100, 680, 1260))),
        "leader2.vert": (2048, dots((924,), (216, 1144))),
        "equal.vert": (2048, boxes((774, -100, 874, 1350), (1174, -100, 1274, 1350))),
        "semicolon.zh": (2048, dots((924,), (200, 900))),
    }
    order = font.getGlyphOrder() + list(new)
    glyf, hmtx = font["glyf"], font["hmtx"]
    for name, (advance, glyph) in new.items():
        glyf[name] = glyph
        glyph.recalcBounds(glyf)
        hmtx[name] = (advance, glyph.xMin)
    font.setGlyphOrder(order)
    glyf.glyphOrder = order
    for table in font["cmap"].tables:
        if table.isUnicode():
            table.cmap.update({0x2025: "leader2", 0x22EF: ellipsis, 0xFF1B: "semicolon", 0xFF1D: "equal"})
    font["cmap"].tables = [t for t in font["cmap"].tables if t.isUnicode()]
    font["post"].formatType = 3.0

    rules = [f"sub {a} by {b};" for a, b in pairs.items() if a in order and b in order and a != ellipsis]
    rules += [
        f"sub {ellipsis} by ellipsis.vert;",
        "sub leader2 by leader2.vert;",
        "sub equal by equal.vert;",
    ]
    if contextual:
        rules = [
            rule.replace(" by ", "' by ") if rule.startswith((f"sub {ellipsis} ", "sub leader2 ")) else rule
            for rule in rules
        ]
    features = f"""
languagesystem DFLT dflt;
languagesystem latn dflt;
languagesystem kana dflt;
languagesystem hani dflt;
languagesystem hani ZHS;
feature locl {{ script latn; sub {ellipsis} by ellipsis.latin; }} locl;
"""
    if vertical:
        features += (
            "feature vert { "
            + " ".join(rules)
            + ("" if contextual else " script hani; language ZHS exclude_dflt; sub semicolon by semicolon.zh;")
            + " } vert;\n"
        )
    addOpenTypeFeaturesFromString(font, features)

    name = font["name"]
    legal = {
        (r.nameID, r.platformID, r.platEncID, r.langID): r.toUnicode()
        for r in name.names
        if r.nameID in (0, 13, 14)
    }
    name.names = []
    for (nid, pid, eid, lid), text in legal.items():
        name.setName(text, nid, pid, eid, lid)
    for nid, text in (
        (1, family),
        (2, "Regular"),
        (3, family + "-Regular;test subset"),
        (4, family + " Regular"),
        (5, "Version 1.000"),
        (6, family + "-Regular"),
    ):
        name.setName(text, nid, 3, 1, 0x409)
        name.setName(text, nid, 1, 0, 0)
    font.save(f"{outdir}/{family}.ttf")


build("HayateTestLocl", True)
build("HayateTestLoclNoVert", False)
build("HayateTestLoclContextVert", True, contextual=True)
