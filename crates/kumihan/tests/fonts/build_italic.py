"""Build HayateTestSerifItalic.ttf: the italic face of the family of HayateTestSerif.ttf.

Usage:
  python3 -I build_italic.py SUBSET OUTFILE, where SUBSET holds U+0078 of HayateTestSerif.ttf.

The outline is the upright one; only the style bits and the names say italic, so a test can
tell which face a letter was taken from. An existing file is never overwritten.
"""
import os
import sys

from fontTools.ttLib import TTFont

src, dst = sys.argv[1:3]
if os.path.exists(dst):
    sys.exit(f"{dst} already exists")
font = TTFont(src)
font["head"].macStyle |= 0x2
font["OS/2"].fsSelection = (font["OS/2"].fsSelection & ~0x40) | 0x1
font["post"].italicAngle = -12
family = font["name"].getDebugName(1)
font["name"].setName("Italic", 2, 3, 1, 0x409)
font["name"].setName(f"{family} Italic", 4, 3, 1, 0x409)
font["name"].setName("HayateTestSerif-Italic", 6, 3, 1, 0x409)
font.save(dst)
