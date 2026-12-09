#!/usr/bin/env python3
"""Self-generated sample PDF (text + ToUnicode CID + outline + vectors).

With --advanced, write a one-page file exercising clipping,
transparency, dash state, a tiling pattern, an axial shading,
and a Form XObject. With --encrypted, write the same kind of
file under Standard
security handler V2/R3 (RC4-128) with an empty user password
and a set owner password (permissions-only encryption), which
readers open without prompting. The Rust test fixture in
crates/kumihan/src/pdf.rs generates the same shape.
"""
import hashlib
import struct
import sys


def stream(c):
    if isinstance(c, str):
        c = c.encode()
    return b"<< /Length %d >>\nstream\n" % len(c) + c + b"\nendstream"


def assemble(objects, trailer):
    out = bytearray(b"%PDF-1.4\n")
    offsets = []
    for i, obj in enumerate(objects, 1):
        if isinstance(obj, str):
            obj = obj.encode()
        offsets.append(len(out))
        out += b"%d 0 obj\n" % i + obj + b"\nendobj\n"
    xref = len(out)
    out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objects) + 1)
    for off in offsets:
        out += b"%010d 00000 n \n" % off
    out += b"trailer\n<< /Size %d %s >>\nstartxref\n%d\n%%%%EOF\n" % (
        len(objects) + 1, trailer.encode(), xref)
    return bytes(out)


def plain_pdf():
    objects = [
        "<< /Type /Catalog /Pages 2 0 R /Outlines 9 0 R >>",
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 5 0 R >> >> /Contents 6 0 R >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F2 7 0 R >> >> /Contents 8 0 R >>",
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
        stream(
            "BT /F1 24 Tf 72 720 Td (Hello PDF) Tj T* "
            "(Second line from a self made file) Tj ET "
            "1 0 0 rg 72 600 200 80 re f "
            "0 0 1 RG 3 w 72 560 m 272 560 l S "
            "0 0.6 0 rg 72 400 m 172 500 272 300 372 400 c h f"),
        "<< /Type /Font /Subtype /Type0 /BaseFont /FakeCID /Encoding /Identity-H /DescendantFonts [10 0 R] /ToUnicode 11 0 R >>",
        stream("BT /F2 24 Tf 72 720 Td <00010002> Tj ET"),
        "<< /Type /Outlines /First 12 0 R /Last 12 0 R /Count 1 >>",
        "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /FakeCID /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> >>",
        stream("/CIDInit /ProcSet findresource begin 12 dict begin begincmap 1 begincodespacerange <0000> <FFFF> endcodespacerange 2 beginbfchar <0001> <671D> <0002> <304C> endbfchar endcmap CMapName currentdict /CMap defineresource pop end end"),
        "<< /Title (Chapter One) /Parent 9 0 R /Dest [3 0 R /XYZ 0 842 0] >>",
        "<< /Title (Self Made PDF) /Author (Self Author) >>",
    ]
    return assemble(objects, "/Root 1 0 R /Info 13 0 R")


def advanced_pdf():
    pattern_content = b"1 0 0 rg 0 0 10 20 re f"
    pattern = (b"<< /Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 "
               b"/BBox [0 0 20 20] /XStep 20 /YStep 20 /Resources << >> "
               b"/Length %d >>\nstream\n%s\nendstream"
               % (len(pattern_content), pattern_content))
    form_content = (b"0 0 1 rg 0 0 50 50 re f "
                    b"BT /F1 12 Tf 0 60 Td (Form Text) Tj ET")
    form = (b"<< /Type /XObject /Subtype /Form /BBox [0 0 100 100] "
            b"/Matrix [1 0 0 1 20 20] "
            b"/Resources << /Font << /F1 5 0 R >> >> "
            b"/Length %d >>\nstream\n%s\nendstream"
            % (len(form_content), form_content))
    content = (
        "q 10 10 80 80 re W n /GS1 gs 1 0 0 rg 0 0 100 100 re f Q "
        "[6 3] 1 d 1 J 2 j 0 0 0 RG 4 w 10 120 m 110 120 l S "
        "/Pattern cs /P1 scn 10 140 100 40 re f "
        "q 10 200 100 40 re W n /Sh1 sh Q /Fm1 Do")
    objects = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        ("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] "
         "/Resources << /Font << /F1 5 0 R >> "
         "/ExtGState << /GS1 6 0 R >> /Pattern << /P1 7 0 R >> "
         "/Shading << /Sh1 8 0 R >> /XObject << /Fm1 9 0 R >> >> "
         "/Contents 4 0 R >>"),
        stream(content),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
        "<< /Type /ExtGState /ca 0.5 /CA 0.25 >>",
        pattern,
        ("<< /ShadingType 2 /ColorSpace /DeviceRGB "
         "/Coords [10 200 110 200] /Function << /FunctionType 2 "
         "/Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> "
         "/Extend [true true] >>"),
        form,
    ]
    return assemble(objects, "/Root 1 0 R")


PADDING = bytes([
    0x28, 0xBF, 0x4E, 0x5E, 0x4E, 0x75, 0x8A, 0x41, 0x64, 0x00, 0x4E, 0x56,
    0xFF, 0xFA, 0x01, 0x08, 0x2E, 0x2E, 0x00, 0xB6, 0xD0, 0x68, 0x3E, 0x80,
    0x2F, 0x0C, 0xA9, 0xFE, 0x64, 0x53, 0x69, 0x7A])


def rc4(key, data):
    s = list(range(256))
    j = 0
    for i in range(256):
        j = (j + s[i] + key[i % len(key)]) & 0xFF
        s[i], s[j] = s[j], s[i]
    out = bytearray()
    i = j = 0
    for b in data:
        i = (i + 1) & 0xFF
        j = (j + s[i]) & 0xFF
        s[i], s[j] = s[j], s[i]
        out.append(b ^ s[(s[i] + s[j]) & 0xFF])
    return bytes(out)


def encrypted_pdf(user_password=b"", owner_password=b"owner-secret"):
    """V2/R3 RC4-128. Default: empty user password."""
    pad = lambda pw: (pw[:32] + PADDING)[:32]  # noqa: E731
    file_id = bytes(range(16))
    permissions = -3904
    digest = hashlib.md5(pad(owner_password)).digest()
    for _ in range(50):
        digest = hashlib.md5(digest).digest()
    o_value = rc4(digest, pad(user_password))
    for i in range(1, 20):
        o_value = rc4(bytes(b ^ i for b in digest), o_value)
    seed = pad(user_password) + o_value + struct.pack("<i", permissions) + file_id
    key = hashlib.md5(seed).digest()
    for _ in range(50):
        key = hashlib.md5(key).digest()
    u_value = rc4(key, hashlib.md5(PADDING + file_id).digest())
    for i in range(1, 20):
        u_value = rc4(bytes(b ^ i for b in key), u_value)
    u_value += b"\x00" * 16

    def crypt(obj_num, data):
        seed = key + struct.pack("<I", obj_num)[:3] + b"\x00\x00"
        return rc4(hashlib.md5(seed).digest(), data)

    hexs = lambda b: "<" + b.hex().upper() + ">"  # noqa: E731
    content = crypt(6, b"BT /F1 24 Tf 72 720 Td (Encrypted Hello) Tj ET "
                       b"1 0 0 rg 72 600 200 80 re f")
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 5 0 R >> >> /Contents 6 0 R >>",
        ("<< /Filter /Standard /V 2 /R 3 /Length 128 /P %d /O %s /U %s >>"
         % (permissions, hexs(o_value), hexs(u_value))).encode(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
        stream(content),
        ("<< /Title %s >>" % hexs(crypt(7, b"Empty Password PDF"))).encode(),
    ]
    trailer = ("/Root 1 0 R /Info 7 0 R /Encrypt 4 0 R /ID [%s %s]"
               % (hexs(file_id), hexs(file_id)))
    return assemble(objects, trailer)


if __name__ == "__main__":
    args = [a for a in sys.argv[1:] if a not in ("--encrypted", "--advanced")]
    if "--encrypted" in sys.argv:
        data = encrypted_pdf()
    elif "--advanced" in sys.argv:
        data = advanced_pdf()
    else:
        data = plain_pdf()
    open(args[0] if args else "sample.pdf", "wb").write(data)
