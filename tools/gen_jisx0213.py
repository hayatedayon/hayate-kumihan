#!/usr/bin/env python3
"""JIS X 0213 の面区点 → Unicode の表 (crates/kumihan/src/aozora/jisx0213.rs) を作る。

青空文庫の外字の注記 `※［＃「魚＋完」、第3水準1-94-42］` の「1-94-42」(面-区-点) を字に変える
ための表。出どころは、Python の標準のコーデック `euc_jis_2004` (JIS X 0213:2004) を引いた結果で、
外部のファイルも通信も使わない。`shift_jis_2004` の 2 バイトの符号をすべて引き、2 つの
符号化が同じ字の集まりを持つことを確かめ、さらに glibc の `iconv -f EUC-JISX0213` と全面区点を
照合してから書く (食い違えば止まる。iconv が無い環境では、照合を飛ばしたと表示して続ける。`--check` も同じ)。
決めて差し替える 3 面区点は `DECIDED_DIFFERENCES` に理由つきで持つ。2 面は、規格に無い区を
除く (`euc_jis_2004` は 0x8F の列に JIS X 0212 の字も引くため)。

使い方 (リポジトリの直下で):

    python3 -I tools/gen_jisx0213.py            # 表を書き直す
    python3 -I tools/gen_jisx0213.py --check    # いまの表と同じかだけ確かめる

表は 1 面・2 面それぞれ 94 区 x 94 点。字の無い面区点は 0。1 つの面区点が 2 つの符号位置になる
もの (か゚ など。JIS X 0213 に 25 組) は、最上位ビットを立てて、組の表の添字を持つ。
"""
import shutil
import subprocess
import sys
from pathlib import Path

OUT = Path(__file__).resolve().parents[1] / "crates/kumihan/src/aozora/jisx0213.rs"
PAIR_FLAG = 0x8000_0000


# JIS X 0213 の 2 面で字がある区。ほかの区は規格に無い (Python の euc_jis_2004 は 3 バイトの
# 0x8F の列に JIS X 0212 の字も引くので、2 面は区を絞らないと別の規格の字が混ざる)。
PLANE2_ROWS = {1, 3, 4, 5, 8, 12, 13, 14, 15, *range(78, 95)}


def euc(men, ku, ten):
    head = b"" if men == 1 else b"\x8f"
    return head + bytes([0xA0 + ku, 0xA0 + ten])


def decode(codec, data):
    try:
        return data.decode(codec)
    except UnicodeDecodeError:
        return None


# Shift_JISx0213 のコーデックは、この 2 つの字だけ ASCII の \\ と ~ に引く (1-1-32 と 1-2-18。
# 規格の対応は全角の ＼ と ～)。表は euc_jis_2004 の側に合わせる。
KNOWN_SJIS_DIFFERENCES = {"\\", "~"}


# Python の `euc_jis_2004` と glibc の `iconv -f EUC-JISX0213` の食い違い (全 11,233 面区点のうち 3 つ)。
# 面区点 -> (Python の字, 表に使う字)。ここに無い食い違いは、照合で失敗にする。
#   1-1-29: Python は U+2015 (HORIZONTAL BAR)、iconv は U+2014 (EM DASH)。青空文庫の本文を CP932 で
#           読むときの ― (0x815C) は U+2015 なので、U+2015 のまま (Python の側) にそろえる。
#   1-2-54, 1-2-55: Python は U+2985・U+2986 (白丸括弧)、iconv は U+FF5F・U+FF60 (全角の白丸括弧)。
#           読書 UD は U+2985 を持たず U+FF5F・U+FF60 を持つ。日本語の入力で打つ ｟｠ も U+FF5F・U+FF60 で、
#           検索で当たる。U+FF5F・U+FF60 (iconv の側) にする。
DECIDED_DIFFERENCES = {
    (1, 1, 29): ("\u2015", "\u2015"),
    (1, 2, 54): ("\u2985", "\uff5f"),
    (1, 2, 55): ("\u2986", "\uff60"),
}


def iconv_decode(data_list):
    """`iconv -f EUC-JISX0213 -t UTF-8` で 1 つずつ引く。引けないものは None。"""
    out = []
    for data in data_list:
        r = subprocess.run(["iconv", "-f", "EUC-JISX0213", "-t", "UTF-8"], input=data, capture_output=True)
        out.append(r.stdout.decode("utf-8") if r.returncode == 0 else None)
    return out


def check_against_iconv(python_cells):
    """全面区点を glibc の iconv で引き、Python の結果と比べる。`DECIDED_DIFFERENCES` 以外の違いは止まる。

    iconv が無い (または EUC-JISX0213 を持たない) 環境では、照合を飛ばしたことを表示して続ける。
    `--check` でも同じで、失敗にはしない (表そのものの最新かどうかは、いつもどおり調べる)。
    python_cells: {(面, 区, 点): 字 (Python の euc_jis_2004 が引けたものだけ)}
    """
    if shutil.which("iconv") is None or iconv_decode([b"\xa1\xa1"]) != ["\u3000"]:
        print("SKIPPED the iconv cross-check: iconv (with EUC-JISX0213) is not available", file=sys.stderr)
        return
    keys = list(python_cells)
    got = iconv_decode([euc(*k) for k in keys])
    differences = {}
    for key, other in zip(keys, got):
        if python_cells[key] != other:
            differences[key] = (python_cells[key], other)
    unexpected = {k: v for k, v in differences.items() if k not in DECIDED_DIFFERENCES}
    if unexpected:
        shown = [f"{m}-{k}-{t}: python {[hex(ord(c)) for c in a]} iconv {None if b is None else [hex(ord(c)) for c in b]}" for (m, k, t), (a, b) in sorted(unexpected.items())[:10]]
        sys.exit(f"python and iconv differ at {len(unexpected)} cells beyond the decided ones: {shown}")
    for key, (python_char, _) in DECIDED_DIFFERENCES.items():
        if python_cells.get(key) != python_char:
            sys.exit(f"the decided difference at {key} no longer matches python's {python_cells.get(key)!r}")
    print(f"cross-checked {len(keys)} cells against iconv: {len(keys) - len(differences)} match, {len(differences)} differ (all decided)", file=sys.stderr)


def check_against_shift_jis(planes, pairs):
    """Shift_JISx0213 の 2 バイトの符号をすべて引き、表にある字の集まりと同じことを確かめる。

    面区点を符号に直す式を使わずに、2 つのコーデックが同じ字の集まりを持つことで照合する。
    """
    table = set()
    for cells in planes:
        for cell in cells:
            if cell == 0:
                continue
            if cell & PAIR_FLAG:
                a, b = pairs[cell & ~PAIR_FLAG]
                table.add(chr(a) + chr(b))
            else:
                table.add(chr(cell))
    other = set()
    for lead in [*range(0x81, 0xA0), *range(0xE0, 0xFD)]:
        for trail in range(0x40, 0xFD):
            text = decode("shift_jis_2004", bytes([lead, trail]))
            if text is not None and len(text) >= 1 and not (len(text) == 1 and ord(text) < 0x80 and text not in KNOWN_SJIS_DIFFERENCES):
                other.add(text)
    other -= KNOWN_SJIS_DIFFERENCES
    table -= {"\uff3c", "\uff5e"}
    # 1 バイトの片仮名 (半角) などは 2 バイトの列としては出ない。出るのは 2 バイトの符号の字だけ
    only_sjis = other - table
    only_table = table - other
    if only_sjis or only_table:
        sys.exit(f"the two codecs differ: only in shift_jis_2004 {sorted(only_sjis)[:10]}, only in euc_jis_2004 {sorted(only_table)[:10]}")
    print(f"cross-checked {len(table)} characters against shift_jis_2004", file=sys.stderr)


def main():
    planes = []
    pairs = []
    python_cells = {}
    for men in (1, 2):
        cells = []
        for ku in range(1, 95):
            for ten in range(1, 95):
                text = decode("euc_jis_2004", euc(men, ku, ten)) if men == 1 or ku in PLANE2_ROWS else None
                if text is not None and not (1 <= len(text) <= 2):
                    sys.exit(f"unexpected length at {men}-{ku}-{ten}: {text!r}")
                if text is not None:
                    python_cells[(men, ku, ten)] = text
                if text is None:
                    cells.append(0)
                elif len(text) == 1:
                    cells.append(ord(text))
                else:
                    pair = (ord(text[0]), ord(text[1]))
                    if pair not in pairs:
                        pairs.append(pair)
                    cells.append(PAIR_FLAG | pairs.index(pair))
        planes.append(cells)
    check_against_shift_jis(planes, pairs)
    check_against_iconv(python_cells)
    # 決めた値に差し替える (照合のあと。shift_jis_2004 との照合は Python の字のままの表で行う)
    for (men, ku, ten), (_, chosen) in DECIDED_DIFFERENCES.items():
        planes[men - 1][(ku - 1) * 94 + (ten - 1)] = ord(chosen)

    lines = [
        "// このファイルは tools/gen_jisx0213.py が作る。手で直さない。",
        "//",
        "// JIS X 0213:2004 の面区点 → Unicode の対応表。出どころは Python の標準のコーデック",
        "// `euc_jis_2004` (面区点が 1 面なら 2 バイト、2 面なら 0x8F を前に付けた 3 バイトを引いた結果)",
        "// で、`shift_jis_2004` の 2 バイトの符号をすべて引いた字の集まりと一致することと、glibc の `iconv` との照合を確かめてある",
        "// (違うのは 3 面区点で、決めた値を使う。gen_jisx0213.py の `DECIDED_DIFFERENCES`)。字の対応という事実の表で、",
        "// ほかのソフトウェアのコードは含まない。",
        "// 並びは (区 - 1) * 94 + (点 - 1)。字の無い面区点は 0。最上位ビットを立てたものは、",
        "// 2 つの符号位置になる字 (か゚ など) で、下の `PAIRS` の添字を持つ。",
        "",
        f"pub(super) const PAIR_FLAG: u32 = 0x{PAIR_FLAG:08X};",
        "",
        "/// 1 つの面区点が 2 つの符号位置になるもの (基底の字と結合文字)。",
        f"pub(super) static PAIRS: [[u32; 2]; {len(pairs)}] = [",
    ]
    for a, b in pairs:
        lines.append(f"    [0x{a:X}, 0x{b:X}],")
    lines.append("];")
    for name, cells in (("PLANE1", planes[0]), ("PLANE2", planes[1])):
        lines += ["", f"pub(super) static {name}: [u32; {len(cells)}] = ["]
        for ku in range(94):
            row = cells[ku * 94:(ku + 1) * 94]
            lines.append("    " + " ".join(f"0x{c:X}," for c in row))
        lines.append("];")
    text = "\n".join(lines) + "\n"
    # リポジトリの `cargo fmt --check` に通る形にそろえる (Rust の道具一式の rustfmt。新しい依存ではない)
    formatted = subprocess.run(["rustfmt", "--edition", "2021", "--emit", "stdout"], input=text, capture_output=True, text=True)
    if formatted.returncode != 0:
        sys.exit(f"rustfmt failed: {formatted.stderr.strip()}")
    text = formatted.stdout
    assigned = [sum(1 for c in cells if c) for cells in planes]
    print(f"plane1 {assigned[0]} cells, plane2 {assigned[1]} cells, {len(pairs)} pairs", file=sys.stderr)
    if "--check" in sys.argv:
        if OUT.read_text() != text:
            sys.exit("the table is out of date")
        return
    OUT.write_text(text)


main()
