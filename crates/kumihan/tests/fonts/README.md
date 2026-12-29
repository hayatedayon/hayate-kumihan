# Test font

`HayateTestSerif.ttf` is the font the unit tests register, so they do not depend on the fonts installed on the machine.

It is a subset of Dokusho UD Mincho Regular (`DokushoUDMincho-Regular.ttf` of release v1.1.3 of `hayatedayon/dokusho-ud-fonts`), licensed under the SIL Open Font License 1.1 (`OFL.txt`, copied unchanged from that release). The family is renamed to "HayateTestSerif" and the subset carries only the copyright and license name records. The OFL of Dokusho UD Mincho declares no Reserved Font Name, so the rename is not required. It keeps the test font apart from a real "読書 UD明朝" installed on the machine, so a test never picks up the installed font by its name.

- Source `DokushoUDMincho-Regular.ttf`: SHA-256 `396ee6029b444002a215bc93fb9ee25f8fc8fb491a7a072703741bd30cc51b84`.
- `chars.txt`: the characters used by the tests (ASCII, the non-ASCII characters in the test modules, U+00AD and U+25A1).
- `build.py`: renames the family and maps U+FFFD to the glyph of U+25A1, so the replacement-character path has a glyph. U+FFFD is not in the original font.
- Emoji and U+10FFFE are deliberately absent. `missing_glyphs_become_replacement_not_blank` relies on that.

Rebuild (needs `pyftsubset` and `fontTools` from fonttools):

```sh
pyftsubset DokushoUDMincho-Regular.ttf --text-file=chars.txt --name-IDs=0,13,14 \
    --no-hinting --output-file=subset.ttf
python3 -I build.py subset.ttf HayateTestSerif.ttf
```

`HAYATE_TEST_FONT` (a path to another font file) still registers an extra font for the tests.

## Vertical double-quotation-mark test fonts

`HayateTestQuoteVert.ttf`, `HayateTestQuoteMinute.ttf` and `HayateTestQuoteNone.ttf` are tiny fonts (U+300C, U+300D, U+3042 and the two vertical forms) cut from `HayateTestSerif.ttf`, so they carry the same license (`OFL.txt`). Only the `cmap` differs, so a test can tell whether a vertical U+201C / U+201D takes the glyph of the font's own vertical form, the vertical form of U+301D / U+301F, or is turned sideways. `build_quotes.py` documents the mapping of each font.

```sh
pyftsubset HayateTestSerif.ttf --text='「」あ' --name-IDs=0,13,14 --no-hinting \
    --layout-features=vert --output-file=sub.ttf
python3 -I build_quotes.py sub.ttf .
```

## Glyph-offset test font

`HayateTestOffsets.ttf` (U+0041, U+300C, U+3042 and U+3099, cut from `HayateTestSerif.ttf`, same license) has a `halt` adjustment on U+300C and a mark anchor for U+3099 on the same glyph, so a test can tell that a mark moves with its base. A `vhal` adjustment on U+3042 lets a test check the vertical-only features, a `halt` adjustment on U+0041 the horizontal ones in sideways runs, and a `vpal` adjustment that removes the whole advance of U+3042 a broken font. `build_offsets.py` documents it.

```sh
pyftsubset HayateTestSerif.ttf --unicodes=U+0041,U+300C,U+3042 --name-IDs=0,13,14 --no-hinting \
    --layout-features= --output-file=sub.ttf
python3 -I build_offsets.py sub.ttf HayateTestOffsets.ttf
```

## Far-reaching glyph test font

`HayateTestReach.ttf` (U+3042, and U+222B as a bar that runs five ems under and six ems over the baseline, cut from `HayateTestSerif.ttf`, same license) has a glyph that goes far past its cell, so a test can check that a window holding only the far end of it still draws it. `build_reach.py` documents it.

```sh
python3 -I build_reach.py HayateTestSerif.ttf .
```

## Decomposed-letter test fonts

`HayateTestDecomposed.ttf` ("e" and U+0301, no U+00E9, no mark anchor) and `HayateTestPrecomposed.ttf` (U+00E9) are cut from `HayateTestSerif.ttf`, same license. A test uses them to check that a letter the shaper has to split takes a font that has it whole. `build_decomposed.py` documents them.

```sh
pyftsubset HayateTestSerif.ttf --unicodes=U+0065 --name-IDs=0,13,14 --no-hinting \
    --layout-features= --output-file=sub.ttf
python3 -I build_decomposed.py sub.ttf .
```

## Vertical dash test font

`HayateTestDash.ttf` is a tiny font (U+3001, U+2014, U+2015, U+2026, U+2500, U+2501, U+3042 and U+3044) built from `HayateTestSerif.ttf`, so it carries the same license (`OFL.txt`). A `ccmp` rule joins two dashes into one glyph two cells long, U+2015 has a vertical form and U+2014 and U+2026 have none, so a test can tell how a vertical line of dashes is set. `build_dashes.py` draws the glyphs.

```sh
python3 -I build_dashes.py HayateTestSerif.ttf .
```

## Vertical mark test fonts

`HayateTestLocl.ttf` and `HayateTestLoclNoVert.ttf` are cut from `HayateTestSerif.ttf`, so they carry the same license (`OFL.txt`). A `locl` rule of the Latin script replaces U+2026 with dots on the baseline, as the Noto CJK fonts do, and only the first font has vertical forms, none of them for those dots. `build_locl.py` draws the other dots and bars. `HayateTestLoclContextVert.ttf` is the first font with the vertical forms of its two leaders given by contextual substitutions.

```sh
python3 -I build_locl.py HayateTestSerif.ttf .
```

## Glyph-image test fonts

`HayateTestColor.ttf`, `HayateTestColorLayers.ttf`, `HayateTestColorPaint.ttf`, `HayateTestColorVar.ttf`, `HayateTestStroke.ttf`, `HayateTestVariable.ttf`, `HayateTestBitmap.ttf`, `HayateTestCbdt.ttf`, `HayateTestHinted.ttf`, the three fonts of the kinds of index and PNG that a colour bitmap font holds, `HayateTestCbdtWide.ttf`, `HayateTestCff.otf`, `HayateTestCollection.ttc`, `HayateTestBomb.ttf`, `HayateTestBombVar.ttf`, `HayateTestBombSmall.ttf`, `HayateTestBang.ttf`, `HayateTestIvs.ttf`, `HayateTestIndic.ttf`, `HayateTestNotdef.ttf` and the three fonts built to be refused (below) are small fonts for the tests and the baseline of glyph images (`tools/verify`, `glyph-images.tsv`). All are cut from `HayateTestSerif.ttf`, so they carry the same license (`OFL.txt`).

- `HayateTestColor.ttf`: U+1F600 is a colour glyph (COLR version 0: a red circle under a translucent blue star, one CPAL palette). The glyphs of the other characters are the plain outlines of the test font.
- `HayateTestColorLayers.ttf`: colour glyphs (COLR version 0) at the edges: a layer in the colour of the text, 1,025 layers with and without an outline, a blank layer, more layers than a glyph gets painted, 1,024 layers, layers that are blank or cannot be read over an outline of the glyph, and one opaque layer.
- `HayateTestColorVar.ttf`: one gradient glyph (COLR version 1) on a weight axis, whose stops meet at the heavy end.
- `HayateTestStroke.ttf`: two outlines whose lines are refused: a curve that turns back on itself, and a comb of upright edges.
- `HayateTestColorPaint.ttf`: colour glyphs (COLR version 1): gradients, a composite, transforms, the colour of the text, and glyphs that are drawn in one colour instead (over a limit, or a paint graph the crate does not draw). One more glyph clips many layers to a glyph without any line. Two glyphs have layers of version 0 as well, used when version 1 is refused. A plain glyph with many edges is too much work to draw once it is large. Two more check a sweep of no width and a clip box that is not the outermost.
- `HayateTestVariable.ttf`: has a `wght` axis from 100 to 900 (default 400). The glyph outlines widen and flatten as the weight goes up, so a different weight draws different pixels.
- `HayateTestBitmap.ttf`: colour bitmap glyphs in an `sbix` table (PNG). U+1F600 is a bitmap of 255 x 255 pixels in a strike of 1 ppem, which is small to carry and very large once scaled (a test that a glyph like this is refused before it is drawn). U+1F601 is 2 x 2 pixels in the same strike; U+1F602 is 8 x 8 pixels in a strike of 8 ppem.
- `HayateTestCbdt.ttf`: the first two bitmaps again (255 x 255 and 2 x 2 at 1 ppem), in `CBLC` and `CBDT` tables (format 17, PNG), because a font with both kinds of table uses only `sbix`.
- `HayateTestHinted.ttf`: "A" and "B" carry TrueType instructions that round every point to the pixel grid along y (the hinting of the renderer ignores moves along x), so the hinted outline differs from the one drawn with hinting disabled at most sizes.
- `HayateTestBitmapDupe.ttf`, `HayateTestCbdtIhdr.ttf` and `HayateTestCbdtDepth8.ttf` are built to be refused, and no book needs them. In the first, U+1F601 is a `dupe` of U+1F600 (255 x 255 pixels at 1 ppem), so a reader that follows a `dupe` sees a large bitmap where another sees none. In the second, the header of the PNG of U+1F601 says 4000 x 4000 pixels while the glyph metrics say 2 x 2 and the PNG holds the pixels of 2 x 2. In the third, the strike says its bit depth is 8 although its PNGs are in colour. The tests check that each is refused, or not drawn, before anything is decoded.
- `HayateTestCbdtIndex.ttf`: glyphs of 8 x 8 pixels (one colour each, bearing (1, 7), strike of 8 ppem) in every kind of `CBLC` index (formats 1 to 5) with the `CBDT` image formats 17, 18 and 19. Index format 4 lists the glyphs of a strike in pairs of (glyph, offset) and ends in a pair that is only there for the end of the data, so the last glyph of the list is the one that a reader that searches the whole list gets wrong. Index format 5 has a glyph that is not in it between two that are.
- `HayateTestBitmapPng.ttf`: one glyph of 8 x 8 pixels for each kind of PNG pixel a bitmap font may hold: RGBA, RGB and grey with alpha at 8 and 16 bits, a palette of 8 and 4 bits (with a transparent entry), and grey of 4, 8 and 16 bits (an `sbix` strike of 8 ppem).
- `HayateTestBitmapBig.ttf`: an `sbix` strike of 16 ppem with PNGs at the largest size a glyph may have (2000 x 2000 pixels, 4 Mpx), PNGs past it (a side of 2049 pixels, and 8192 x 4096), and 32 glyphs that are `dupe`s of the first one. The tests check that a glyph past the limit is refused before it is decoded and that the PNG many glyphs share is decoded once. All are filled with one colour, so the font is small.
- `HayateTestCbdtWide.ttf`: a `CBLC` of 40 strikes that all point to one array of 1000 index subtable records, of which only the last covers the glyphs (all but 0), in an index format 5 that lists 1000 glyph numbers (all 0xFFFF). No glyph is found, and the reader has to look at 40 x 2000 elements to know it. The test counts the elements seen for one glyph; no book needs this font.
- `HayateTestCff.otf`: the outlines of the test font as CFF (cubic) charstrings, in an OpenType font with no TrueType tables.
- `HayateTestBomb.ttf`: U+3042 has one glyph, but four chained `ccmp` lookups each turn it into 16 glyphs, so one character shapes to 65,536 glyphs. The tests use it to check that the shaper caps the glyphs of a word and that the cap holds the memory down.
- `HayateTestBombVar.ttf`: the same font with a `wght` axis (100 to 900) and no variation data, so each weight is a separate face of one font. The tests use it to check that what is remembered about a font that makes too many glyphs does not depend on the weight.
- `HayateTestBombSmall.ttf`: U+3042 has one glyph, and two chained `ccmp` lookups turn it into 6 x 5 = 30 glyphs, under the limit of one word. Every word is accepted, so the tests use it to check that the glyphs of a whole chapter (ruby and tate-chu-yoko included) are bounded.
- `HayateTestBang.ttf`: U+0021 and U+0020, and two chained `ccmp` lookups that turn `!` into 16 x 16 = 256 glyphs. No line-breaking rule cuts before `!`, so a long run of `!` is one word; the tests use it to check that a long word is not handed to the shaper in one piece, so what one call allocates stays bounded.
- `HayateTestNotdef.ttf`: U+0041 alone, and a `liga` rule of the script `hani` that turns two missing glyphs into the glyph of "A". The tests check that leaving out the shaping of a font without the characters of a word does not change what is drawn.
- `HayateTestIndic.ttf`: the smallest set of Thai, Lao, Devanagari, Khmer and Myanmar characters for which the shaper reorders (vowel sign I, medial RA, vowel sign E), decomposes (SARA AM into a nikhahit and SARA AA) or joins (a conjunct, a half form, a reph, a subscript RO, a kinzi through `akhn`, `half`, `rphf` and `blwf`), each with a glyph of its own width. The tests check that these scripts shape as they did before the shaper was replaced (the recorded glyph numbers and clusters are those of the earlier implementation) and that a long word of one syllable is cut only between syllables.
- `HayateTestIvs.ttf`: a `cmap` format 14 table that maps the sequence U+543E U+E0100 to the glyph of U+8F29, so the test checks that an ideographic variation sequence takes the glyph of its pair.
- `HayateTestCollection.ttc`: two faces in one collection, `HayateTestCollA` (the test outlines) and `HayateTestCollB` (the same glyphs, 1.25 times wider and 0.8 times as tall), so that the second face of a collection is drawn.
- `HayateTestCentered.ttf` (built by `build_centered.py`, outlines drawn there): U+3002 in the middle of its box, as in Traditional Chinese fonts, U+300D in the upper left, U+3042, and U+203C narrower than the em. The tests check that punctuation is not tightened where that would lay one glyph over the next.
- `HayateTestMath.ttf` (built by `build_math.py`, outlines drawn there): U+1D465 and U+1D42F and no Latin letters, so the MathML tests can tell that a letter was moved to its math alphanumeric code point.
- `HayateTestMathTable.ttf` and `HayateTestMathTableBad.ttf` (built by `build_math_table.py`, plain boxes drawn there): fonts with an OpenType `MATH` table. In the first, every constant the tests read differs from the fixed ratios of the typesetter, and it has larger versions and parts of "(", of the radical and of the sum sign, an italics correction and a kern for "a", and a script form of "2"; in the second, those constants are outside the accepted ranges, so the tests check that the fixed ratios are kept. `HayateTestMathPieces.ttf`, built by the same script, has no `MATH` table and maps the parts of a tall "(" to their code points, for fences that are built without a table. `HayateTestMathCff.otf`, also built by it, is the first font with CFF outlines, the same parts, a horizontal assembly of the arrow and an ideographic full stop, for a font of the book with CFF outlines.
- `HayateTestSerifItalic.ttf` (built by `build_italic.py`, same license as `HayateTestSerif.ttf`): the italic face of that family with U+0078 only, so the MathML tests can tell which face a letter was taken from.

The seeds of the fuzz target `shape_text` (`crates/kumihan/fuzz/seeds/shape_text/`) each hold a copy of one of these fonts (or of the font of a test of the shaper), after four bytes and before the text, so they are under the same license (`OFL.txt`, in this folder). The name records for the copyright and the license (0, 13 and 14) are kept in every font here, and so in the seeds.

`build_render.py` writes the fonts to a temporary folder and moves them into the output folder at the end. It never overwrites a font that is already there: it stops before it builds anything. Name the fonts to build (`color`, `variable`, `bitmap`, `cbdt`, `hinted`, `bitmap-dupe`, `cbdt-ihdr`, `cbdt-depth`, `cbdt-index`, `bitmap-png`, `bitmap-big`, `cbdt-wide`, `cff`, `collection`, `bomb`, `bomb-variable`, `bomb-small`, `bang`, `ivs`, `indic`, `notdef`), or none for all twenty-one. The fonts in this folder were built with fontTools 4.61.1; a rebuild does not give the same bytes (fontTools writes the time into `head`), and the tests compare pixels, not bytes.

```sh
python3 -I build_render.py HayateTestSerif.ttf OUTDIR [color] [variable] [bitmap] [cbdt] [hinted] \
    [bitmap-dupe] [cbdt-ihdr] [cbdt-depth] [cbdt-index] [bitmap-png] [bitmap-big] [cbdt-wide] [cff] [collection] [bomb] [bomb-variable] [bomb-small] [bang] [ivs] [indic] [notdef]
```

## Ligature test fonts

`HayateTestLigatures.ttf` and the other `HayateTestLigatures*.ttf` hold only a few letters drawn as plain boxes by `build_ligatures.py`, so they contain no outline of another font. They ligate "fi", "ffi", the Arabic lam-alef and two em dashes, with caret positions inside the ligatures in `GDEF`, without them, with one that moves with a `wght` axis, with the positions listed from the right, and with "fi" coming out as a mark glyph followed by the ligature.

```sh
python3 -I build_ligatures.py OUTDIR
```
