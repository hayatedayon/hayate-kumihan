#!/usr/bin/env python3
"""East Asian Width（UAX #11）の「あいまい（A）」と「広い・全角（W・F）」の範囲の表を作る。

使い方: python3 tools/gen_east_asian_width.py > crates/kumihan/src/layout/east_asian_width.rs
Python の unicodedata を使う。表の版は、その Python が持つ Unicode の版（出力の先頭に書く）。
割り当ての無い符号位置は表に入れない。
"""
import unicodedata


def ranges(wanted):
    out = []
    for cp in range(0x110000):
        c = chr(cp)
        if unicodedata.category(c) in ("Cn", "Co", "Cs") or unicodedata.east_asian_width(c) not in wanted:
            continue
        if out and out[-1][1] + 1 == cp:
            out[-1][1] = cp
        else:
            out.append([cp, cp])
    return out


print(f"// East Asian Width（UAX #11、Unicode {unicodedata.unidata_version}）から tools/gen_east_asian_width.py で作った表。手で直さない。")
print("// Unicode のデータファイルは Unicode License v3 のもとで使える。")
for name, wanted in (("AMBIGUOUS", ("A",)), ("WIDE", ("W", "F"))):
    print(f"const {name}: &[(u32, u32)] = &[")
    for lo, hi in ranges(wanted):
        print(f"    (0x{lo:04X}, 0x{hi:04X}),")
    print("];")
    print()
print("""/// 字の幅の性質。`Narrow` は「狭い・中立・半角」。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Width {
    Narrow,
    Ambiguous,
    Wide,
}

fn within(table: &[(u32, u32)], u: u32) -> bool {
    table
        .binary_search_by(|&(lo, hi)| {
            if hi < u {
                std::cmp::Ordering::Less
            } else if lo > u {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

pub(super) fn width(c: char) -> Width {
    let u = u32::from(c);
    if within(AMBIGUOUS, u) {
        Width::Ambiguous
    } else if within(WIDE, u) {
        Width::Wide
    } else {
        Width::Narrow
    }
}""")
