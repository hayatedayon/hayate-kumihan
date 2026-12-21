#!/usr/bin/env python3
"""VerticalOrientation.txt（UAX #50）から、縦組みで立てる字（U・Tu・Tr）の範囲の表を作る。

使い方: python3 tools/gen_vertical_orientation.py <VerticalOrientation.txt> > crates/kumihan/src/layout/vertical_orientation.rs
表に無い字は R（回す字）。ファイルの先頭の版の行を、出力の先頭のコメントにそのまま写す。
"""
import sys

path = sys.argv[1]
lines = open(path, encoding="utf-8").read().splitlines()
version = lines[0].lstrip("# ").strip()
ranges = []
for line in lines:
    line = line.split("#")[0].strip()
    if not line:
        continue
    cps, value = [x.strip() for x in line.split(";")]
    lo, hi = (int(x, 16) for x in cps.split("..")) if ".." in cps else (int(cps, 16),) * 2
    if value != "R":
        ranges.append((lo, hi))
ranges.sort()
merged = []
for lo, hi in ranges:
    if merged and lo <= merged[-1][1] + 1:
        merged[-1] = (merged[-1][0], max(merged[-1][1], hi))
    else:
        merged.append((lo, hi))
print(f"// {version}（UAX #50）から tools/gen_vertical_orientation.py で作った表。手で直さない。")
print("// Unicode のデータファイルは Unicode License v3 のもとで使える。")
print("// 縦組みで立てる字（U・Tu・Tr）の範囲。ここに無い字は R（回す字）。")
print("const UPRIGHT_RANGES: &[(u32, u32)] = &[")
for lo, hi in merged:
    print(f"    (0x{lo:04X}, 0x{hi:04X}),")
print("];")
print()
print("/// UAX #50 で `R`（縦組みで横倒しにする字）か。")
print("pub(super) fn is_rotated(c: char) -> bool {")
print("    let u = u32::from(c);")
print("    UPRIGHT_RANGES")
print("        .binary_search_by(|&(lo, hi)| {")
print("            if hi < u {")
print("                std::cmp::Ordering::Less")
print("            } else if lo > u {")
print("                std::cmp::Ordering::Greater")
print("            } else {")
print("                std::cmp::Ordering::Equal")
print("            }")
print("        })")
print("        .is_err()")
print("}")
