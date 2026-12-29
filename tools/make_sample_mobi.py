#!/usr/bin/env python3
"""Generate self-made MOBI/AZW3 test fixtures (no third-party
material): a PalmDOC-compressed MOBI6, a HUFF/CDIC MOBI6, a
KF8-only AZW3, a dual MOBI6+KF8 file, a KF8-only AZW3 that
is HUFF/CDIC compressed, and one with a longer table of contents
(see `main`).

Usage: python3 tools/make_sample_mobi.py [output-directory]
Writes sample.mobi, sample-huff.mobi, sample.azw3, sample-dual.azw3,
sample-huff-kf8.azw3 and sample-contents.azw3 into the directory (created if missing). Without an
argument it writes crates/kumihan/tests/fixtures/, which replaces the
fixtures the tests read.
"""
import struct
import sys
import zlib
from pathlib import Path

DEFAULT_OUT = Path(__file__).resolve().parent.parent / "crates/kumihan/tests/fixtures"


def u16(v):
    return struct.pack(">H", v)


def u32(v):
    return struct.pack(">I", v)


def palmdb(name, records):
    header = bytearray(78)
    encoded = name.encode()[:31]
    header[0 : len(encoded)] = encoded
    header[60:68] = b"BOOKMOBI"
    struct.pack_into(">H", header, 76, len(records))
    table = bytearray()
    offset = 78 + len(records) * 8 + 2
    for i, record in enumerate(records):
        table += u32(offset) + bytes([0]) + i.to_bytes(3, "big")
        offset += len(record)
    return bytes(header) + bytes(table) + b"\0\0" + b"".join(records)


def exth(records):
    body = b"".join(u32(kind) + u32(8 + len(data)) + data for kind, data in records)
    total = 12 + len(body)
    pad = (-total) % 4
    return b"EXTH" + u32(total + pad) + u32(len(records)) + body + b"\0" * pad


def record0(*, compression, text_len, text_records, version, first_image,
            exth_records, full_name, extra_flags=0, huff_offset=0xFFFFFFFF,
            huff_count=0, ncx=0xFFFFFFFF, fragment=0xFFFFFFFF,
            skeleton=0xFFFFFFFF, fdst=0xFFFFFFFF, flows=1):
    palmdoc = u16(compression) + u16(0) + u32(text_len) + u16(text_records) \
        + u16(4096) + u16(0) + u16(0)
    mobi = bytearray(264)
    mobi[0:4] = b"MOBI"
    struct.pack_into(">I", mobi, 4, 264)
    struct.pack_into(">I", mobi, 8, 2)          # book type
    struct.pack_into(">I", mobi, 12, 65001)     # UTF-8
    struct.pack_into(">I", mobi, 20, version)
    for at in range(24, 64, 4):
        struct.pack_into(">I", mobi, at, 0xFFFFFFFF)
    struct.pack_into(">I", mobi, 64, text_records + 1)
    struct.pack_into(">I", mobi, 88, version)   # min version
    struct.pack_into(">I", mobi, 92, first_image)
    struct.pack_into(">I", mobi, 96, huff_offset)
    struct.pack_into(">I", mobi, 100, huff_count)
    struct.pack_into(">I", mobi, 112, 0x50)     # EXTH present
    struct.pack_into(">I", mobi, 148, 0xFFFFFFFF)
    struct.pack_into(">I", mobi, 152, 0xFFFFFFFF)
    struct.pack_into(">I", mobi, 176, fdst)
    struct.pack_into(">I", mobi, 180, flows)
    struct.pack_into(">I", mobi, 216, 0xFFFFFFFF)
    struct.pack_into(">I", mobi, 220, 0xFFFFFFFF)
    struct.pack_into(">I", mobi, 224, extra_flags)
    struct.pack_into(">I", mobi, 228, ncx)
    struct.pack_into(">I", mobi, 232, fragment)
    struct.pack_into(">I", mobi, 236, skeleton)
    struct.pack_into(">I", mobi, 240, 0xFFFFFFFF)
    struct.pack_into(">I", mobi, 244, 0xFFFFFFFF)
    struct.pack_into(">I", mobi, 248, 0xFFFFFFFF)
    struct.pack_into(">I", mobi, 256, 0xFFFFFFFF)
    exth_data = exth(exth_records)
    name = full_name.encode()
    struct.pack_into(">I", mobi, 68, 16 + 264 + len(exth_data))
    struct.pack_into(">I", mobi, 72, len(name))
    return palmdoc + bytes(mobi) + exth_data + name


def palmdoc_compress(data):
    """Literal-only PalmDOC compression (valid, if not small)."""
    out = bytearray()
    i = 0
    while i < len(data):
        # Bytes 9..0x7F can be literal; others go in copy runs.
        if 9 <= data[i] <= 0x7F:
            out.append(data[i])
            i += 1
        else:
            run = data[i:i + 8]
            out.append(len(run))
            out += run
            i += len(run)
    return bytes(out)


def text_records(data, compression):
    records = []
    for at in range(0, max(len(data), 1), 4096):
        chunk = data[at:at + 4096]
        if compression == 2:
            records.append(palmdoc_compress(chunk))
        elif compression == 17480:
            # HUFF の符号は 1 バイトずつ。実物と同じく、終わりに詰め物の符号を 1 つ足す
            # （読む側は、データの終わりに届く符号を捨てる）。
            records.append(chunk + b"\0")
        else:
            records.append(chunk)
    return records


def make_png(width=48, height=32):
    raw = bytearray()
    for y in range(height):
        raw.append(0)
        for x in range(width):
            raw += bytes([x * 255 // width, y * 255 // height, 160, 255])

    def chunk(kind, data):
        return u32(len(data)) + kind + data + u32(zlib.crc32(kind + data) & 0xFFFFFFFF)

    ihdr = u32(width) + u32(height) + bytes([8, 6, 0, 0, 0])
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr)
            + chunk(b"IDAT", zlib.compress(bytes(raw))) + chunk(b"IEND", b""))


def vwi_inv(value):
    parts = []
    while True:
        parts.append(value & 0x7F)
        value >>= 7
        if value == 0:
            break
    parts.reverse()
    parts[-1] |= 0x80
    return bytes(parts)


class Cncx:
    def __init__(self):
        self.data = bytearray()
        self.offsets = {}

    def add(self, text):
        if text in self.offsets:
            return self.offsets[text]
        offset = len(self.data)
        encoded = text.encode()
        self.data += vwi_inv(len(encoded)) + encoded
        self.offsets[text] = offset
        return offset

    def records(self):
        return [bytes(self.data)] if self.data else []


def indx_entry(label, tag_defs, values):
    # tag_defs: [(number, values_per_entry, mask)]
    control = 0
    for (_, vpe, mask), vals in zip(tag_defs, values):
        n = len(vals) // vpe
        shift = {1: 0, 2: 1, 3: 0, 4: 2, 8: 3, 12: 2, 16: 4, 32: 5, 64: 6, 128: 7}[mask]
        control |= mask & (n << shift)
    out = bytearray([len(label)]) + label + bytes([control])
    for vals in values:
        for v in vals:
            out += vwi_inv(v)
    return bytes(out)


def indx(tag_defs, entries, cncx_count=0):
    """entries: [(label_bytes, [values per tag])]. Returns
    [primary, data] records."""
    tagx_body = b"".join(bytes([n, vpe, mask, 0]) for n, vpe, mask in tag_defs)
    tagx_body += bytes([0, 0, 0, 1])
    tagx = b"TAGX" + u32(12 + len(tagx_body)) + u32(1) + tagx_body
    tagx += b"\0" * ((-len(tagx)) % 4)

    encoded = [indx_entry(label, tag_defs, values) for label, values in entries]
    data_header = bytearray(192)
    data_header[0:4] = b"INDX"
    struct.pack_into(">I", data_header, 4, 192)
    struct.pack_into(">I", data_header, 12, 1)
    body = bytearray()
    offsets = []
    for entry in encoded:
        offsets.append(192 + len(body))
        body += entry
    body += b"\0" * ((-(192 + len(body))) % 4)
    struct.pack_into(">I", data_header, 20, 192 + len(body))
    struct.pack_into(">I", data_header, 24, len(encoded))
    data_header[28:36] = b"\xff" * 8
    idxt = b"IDXT" + b"".join(u16(o) for o in offsets)
    idxt += b"\0" * ((-len(idxt)) % 4)
    data_record = bytes(data_header) + bytes(body) + idxt

    geom = bytes([len(entries[-1][0])]) + entries[-1][0] + u16(len(entries))
    geom += b"\0" * ((-len(geom)) % 4)
    header = bytearray(192)
    header[0:4] = b"INDX"
    struct.pack_into(">I", header, 4, 192)
    struct.pack_into(">I", header, 16, 2)
    struct.pack_into(">I", header, 20, 192 + len(tagx) + len(geom))
    struct.pack_into(">I", header, 24, 1)
    struct.pack_into(">I", header, 28, 65001)
    struct.pack_into(">I", header, 32, 0xFFFFFFFF)
    struct.pack_into(">I", header, 36, len(entries))
    struct.pack_into(">I", header, 52, cncx_count)
    struct.pack_into(">I", header, 180, 192)
    primary_idxt = b"IDXT" + u16(192 + len(tagx))
    primary_idxt += b"\0" * ((-len(primary_idxt)) % 4)
    primary = bytes(header) + tagx + geom + primary_idxt
    return [primary, data_record]


TITLE = "サンプル物語"
AUTHOR = "はな"
PNG = make_png()

MOBI6_HTML = f"""<html><head><title>{TITLE}</title></head><body>
<h1>第一章　はじまり</h1>
<p>これは自前で生成したMOBIの確認用本文だ。列車は海岸沿いを走っていた。</p>
<p><img recindex="00001" alt="グラデーションの絵"/></p>
<p><a filepos="0000000000">最初へ戻る</a></p>
<mbp:pagebreak/>
<h1>第二章　つづき</h1>
<p>第二章の本文。彼女は文庫本を開いたまま、しばらく海を眺めていた。</p>
</body></html>"""


def mobi6_records(compression):
    html = MOBI6_HTML.encode()
    texts = text_records(html, compression)
    records = [None] + texts
    huff_offset = 0xFFFFFFFF
    huff_count = 0
    if compression == 17480:
        huff_offset = len(records)
        records += huff_records()
        huff_count = 2
    first_image = len(records)
    records.append(PNG)
    # NCX: chapter offsets in the flow.
    second = MOBI6_HTML.encode().index("<h1>第二章".encode())
    cncx = Cncx()
    entries = [
        (b"0", [[0], [second], [cncx.add("第一章　はじまり")], [0], [0, 0]]),
        (b"1", [[second], [len(html) - second], [cncx.add("第二章　つづき")], [0], [1, 0]]),
    ]
    tag_defs = [(1, 1, 1), (2, 1, 2), (3, 1, 4), (4, 1, 8), (6, 2, 16)]
    ncx_at = len(records)
    records += indx(tag_defs, entries, cncx_count=1)
    records += cncx.records()
    records[0] = record0(
        compression=compression, text_len=len(html), text_records=len(texts),
        version=6, first_image=first_image, full_name=TITLE,
        huff_offset=huff_offset, huff_count=huff_count, ncx=ncx_at,
        exth_records=[
            (100, AUTHOR.encode()),
            (101, "自前出版".encode()),
            (201, u32(0)),
            (524, b"ja"),
        ],
    )
    return records


def huff_records():
    """HUFF/CDIC where every phrase is one literal byte and
    every code is 8 bits: compressed data equals plain data."""
    dict1 = bytearray()
    for b in range(256):
        # code_len=8, term=1, max_code_value=255 ->
        # phrase index == 255 - b (indices count down from
        # the maximum code, as in real HUFF tables)
        dict1 += u32((255 << 8) | 0x80 | 8)
    minmax = bytearray()
    for length in range(1, 33):
        minmax += u32(0) + u32((1 << length) - 1)
    huff = b"HUFF" + u32(0x18) + u32(16) + u32(16 + len(dict1)) + bytes(dict1) + bytes(minmax)
    offsets = []
    phrases = bytearray()
    # The offsets count from the end of the 16-byte CDIC header, so
    # the first phrase (right after the 256 offsets) is at 256 * 2.
    base = 256 * 2
    for b in range(256):
        offsets.append(base + len(phrases))
        phrases += u16(0x8000 | 1) + bytes([255 - b])
    cdic = b"CDIC" + u32(0x10) + u32(256) + u32(8)
    cdic += b"".join(u16(o) for o in offsets) + bytes(phrases)
    return [huff, cdic]


KF8_CHAPTERS = [
    ("第一章　はじまり",
     "<h1>第一章　はじまり</h1><p>これは自前で生成したAZW3の確認用本文だ。</p>"
     '<p><img src="kindle:embed:0001?mime=image/png" alt="グラデーションの絵"/></p>'
     '<p><a href="kindle:pos:fid:0001:off:0000000000">第二章へ</a></p>'),
    ("第二章　つづき",
     "<h1>第二章　つづき</h1><p>第二章の本文。縦書きで組まれるはずだ。</p>"),
]
KF8_CSS = "body { writing-mode: vertical-rl; } p { text-indent: 1em; }"


def kf8_section(compression=2, first_flow_text_len=False,
                chapters=KF8_CHAPTERS, contents=None):
    """Returns (records, info) for a KF8 section whose header
    record is records[0]; index fields are section-relative.
    `first_flow_text_len` puts only the HTML flow in the PalmDOC text
    length, as real KF8 files do (the CSS flow comes after it and is
    found through FDST). `contents` replaces the one entry a chapter of
    the table of contents with (label, chapter or None, depth) rows."""
    flow = bytearray()
    skeletons = []
    fragments = []
    frag_cncx = Cncx()
    for i, (_, body) in enumerate(chapters):
        shell = (f'<html xmlns="http://www.w3.org/1999/xhtml"><head>'
                 f"<title>{TITLE}</title>"
                 f'<link href="kindle:flow:0001?mime=text/css" rel="stylesheet"/>'
                 f'</head><body aid="{i}"></body></html>')
        insert_at = len(shell[:shell.index("</body>")].encode())
        skel_start = len(flow)
        flow += shell.encode()
        frag_start = len(flow)
        flow += body.encode()
        skeletons.append((skel_start, len(shell.encode()), 1))
        fragments.append({
            "insert": skel_start + insert_at,
            "selector": frag_cncx.add(f"P-//*[@aid='{i}']"),
            "file": i,
            "seq": i,
            "start": frag_start,
            "length": len(body.encode()),
        })
    html_len = len(flow)
    flow += KF8_CSS.encode()
    texts = text_records(bytes(flow), compression)
    records = [None] + texts
    huff_offset = 0xFFFFFFFF
    huff_count = 0
    if compression == 17480:
        huff_offset = len(records)
        records += huff_records()
        huff_count = 2
    first_image = len(records)
    records.append(PNG)
    fragment_at = len(records)
    frag_entries = [
        (f"{f['insert']:010d}".encode(),
         [[f["selector"]], [f["file"]], [f["seq"]], [f["start"], f["length"]]])
        for f in fragments
    ]
    records += indx([(2, 1, 1), (3, 1, 2), (4, 1, 4), (6, 2, 8)],
                    frag_entries, cncx_count=1)
    records += frag_cncx.records()
    skeleton_at = len(records)
    skel_entries = [
        (f"SKEL{i:010d}".encode(), [[count, count], [start, length, start, length]])
        for i, (start, length, count) in enumerate(skeletons)
    ]
    records += indx([(1, 1, 3), (6, 2, 12)], skel_entries)
    ncx_cncx = Cncx()
    ncx_entries = []
    if contents is None:
        contents = [(label, i, 0) for i, (label, _) in enumerate(chapters)]
    for i, (label, chapter, depth) in enumerate(contents):
        position, length = [], []
        if chapter is not None:
            start = skeletons[chapter][0]
            end = skeletons[chapter + 1][0] if chapter + 1 < len(skeletons) else html_len
            position, length = [start], [end - start]
        ncx_entries.append(
            (f"{i:03d}".encode() if len(contents) > 2 else str(i).encode(),
             [position, length, [ncx_cncx.add(label)], [depth], [i, 0]]))
    ncx_at = len(records)
    records += indx([(1, 1, 1), (2, 1, 2), (3, 1, 4), (4, 1, 8), (6, 2, 16)],
                    ncx_entries, cncx_count=1)
    records += ncx_cncx.records()
    fdst_at = len(records)
    records.append(b"FDST" + u32(12) + u32(2)
                   + u32(0) + u32(html_len)
                   + u32(html_len) + u32(len(flow)))
    info = {
        "text_len": html_len if first_flow_text_len else len(flow),
        "text_records": len(texts), "compression": compression,
        "huff_offset": huff_offset, "huff_count": huff_count,
        "first_image": first_image, "fragment": fragment_at,
        "skeleton": skeleton_at, "ncx": ncx_at, "fdst": fdst_at,
    }
    return records, info


def kf8_header(info, exth_records):
    return record0(
        compression=info.get("compression", 2),
        huff_offset=info.get("huff_offset", 0xFFFFFFFF),
        huff_count=info.get("huff_count", 0), text_len=info["text_len"],
        text_records=info["text_records"], version=8,
        first_image=info["first_image"], full_name=TITLE,
        ncx=info["ncx"], fragment=info["fragment"],
        skeleton=info["skeleton"], fdst=info["fdst"], flows=2,
        exth_records=exth_records,
    )


def main(out_dir):
    out = Path(out_dir)
    out.mkdir(parents=True, exist_ok=True)
    (out / "sample.mobi").write_bytes(palmdb(TITLE, mobi6_records(2)))
    (out / "sample-huff.mobi").write_bytes(palmdb(TITLE, mobi6_records(17480)))

    records, info = kf8_section()
    records[0] = kf8_header(info, [
        (100, AUTHOR.encode()), (201, u32(0)), (524, b"ja"), (527, b"rtl"),
    ])
    (out / "sample.azw3").write_bytes(palmdb(TITLE, records))

    # Dual MOBI6+KF8: MOBI6 section, BOUNDARY, KF8 section.
    mobi6 = mobi6_records(2)
    kf8_records, info = kf8_section()
    boundary = len(mobi6) + 1  # KF8 header record index
    # Rebuild the MOBI6 header with EXTH 121 -> KF8 header.
    html = MOBI6_HTML.encode()
    texts = text_records(html, 2)
    mobi6[0] = record0(
        compression=2, text_len=len(html), text_records=len(texts),
        version=6, first_image=1 + len(texts), full_name=TITLE,
        exth_records=[
            (100, AUTHOR.encode()), (121, u32(boundary)), (125, u32(1)),
            (201, u32(0)), (524, b"ja"), (527, b"rtl"),
        ],
    )
    kf8_records[0] = kf8_header(info, [
        (100, AUTHOR.encode()), (201, u32(0)), (524, b"ja"), (527, b"rtl"),
    ])
    dual = mobi6 + [b"BOUNDARY"] + kf8_records
    (out / "sample-dual.azw3").write_bytes(palmdb(TITLE, dual))
    # KF8-only, HUFF/CDIC compressed, as the books Kindle sells are: the
    # PalmDOC text length covers only the HTML flow (the CSS flow follows
    # it), and EXTH 121 is present but names a record that is not a KF8
    # header (here the first image), so it must not be read as one.
    records, info = kf8_section(17480, first_flow_text_len=True)
    records[0] = kf8_header(info, [
        (100, AUTHOR.encode()), (121, u32(info["first_image"])),
        (201, u32(0)), (524, b"ja"), (527, b"rtl"),
    ])
    (out / "sample-huff-kf8.azw3").write_bytes(palmdb(TITLE, records))
    # KF8 with many chapters and a table of contents that nests, goes back
    # and forth, and has a row without a position and one without a label.
    chapters = [(f"第{i + 1}章", f"<h1>第{i + 1}章</h1><p>本文。</p>") for i in range(40)]
    contents = [("後ろの章", 39, 0), ("その節", 20, 1), ("深い行", 21, 12),
                ("位置の無い行", None, 0), ("", 3, 0), ("初めの章", 0, 0)]
    contents += [(label, i, 0) for i, (label, _) in enumerate(chapters)]
    records, info = kf8_section(chapters=chapters, contents=contents)
    records[0] = kf8_header(info, [(100, AUTHOR.encode()), (524, b"ja")])
    (out / "sample-contents.azw3").write_bytes(palmdb(TITLE, records))
    print("wrote", sorted(p.name for p in out.glob("sample*")))


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else DEFAULT_OUT)
