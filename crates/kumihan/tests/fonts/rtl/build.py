"""Build HayateTestArabic.ttf and HayateTestHebrew.ttf, the right-to-left fonts the tests register.

Usage (see README.md):
  python3 -I build.py NotoSansArabic[wdth,wght].ttf chars-arabic.txt HayateTestArabic HayateTestArabic.ttf
  python3 -I build.py NotoSansHebrew[wdth,wght].ttf chars-hebrew.txt HayateTestHebrew HayateTestHebrew.ttf

The sources are variable fonts. The script pins them to wght=400 and wdth=100
(the Hebrew font's own default is wght=100), keeps only the glyphs for the
characters in the chars file plus the few invisible ones listed below, and keeps
all layout features (GSUB and GPOS) so that joining, ligatures and mirrored
punctuation still work. It renames the family so that the subset is not mixed
up with a Noto Sans installed on the machine, and keeps only the copyright and
license name records.
"""
import sys

from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

# NO-BREAK SPACE, ZWNJ, ZWJ, LRM, RLM: invisible, so they are not written in the chars file.
INVISIBLE = [0x00A0, 0x200C, 0x200D, 0x200E, 0x200F]

src, chars_file, family, dst = sys.argv[1:5]

font = TTFont(src)
font = instancer.instantiateVariableFont(font, {"wght": 400, "wdth": 100})

with open(chars_file, encoding="utf-8") as f:
    unicodes = {ord(c) for c in f.read() if c != "\n"} | set(INVISIBLE)

options = subset.Options()
options.layout_features = ["*"]
options.name_IDs = [0, 13, 14]
options.hinting = False
options.notdef_outline = True
options.glyph_names = False
subsetter = subset.Subsetter(options)
subsetter.populate(unicodes=unicodes)
subsetter.subset(font)

keep = {}
for rec in font["name"].names:
    if rec.nameID in (0, 13, 14):  # copyright, license, license URL
        keep[(rec.nameID, rec.platformID, rec.platEncID, rec.langID)] = rec.toUnicode()
name = font["name"]
name.names = []
for (nid, pid, eid, lid), text in keep.items():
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

# Make the style fields agree with a regular face (the Hebrew source is a Thin default).
font["OS/2"].usWeightClass = 400
font["OS/2"].usWidthClass = 5
if "STAT" in font:
    del font["STAT"]
font.save(dst)
