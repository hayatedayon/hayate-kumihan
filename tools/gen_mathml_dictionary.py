#!/usr/bin/env python3
"""MathML Core の付録 B.1 の図から、演算子の辞書の表を作る。

使い方: python3 tools/gen_mathml_dictionary.py <保存した仕様の頁.html> > crates/kumihan/src/layout/math_dict/table.rs
頁（https://www.w3.org/TR/mathml-core/）は先に保存しておく。この道具は通信しない。
図に書かれた字の数と、読み取った字の数が合わなければ止まる。
"""
import re, sys, html
s = open(sys.argv[1], encoding='utf-8').read()

def figure(name):
    i = s.index('<figure id="%s">' % name)
    return s[i:s.index('</figure>', i)]

def cells(row):
    return [c for c in re.findall(r'<t[dh][^>]*>(.*?)</t[dh]>', row, re.S)]

def rows(name):
    return [cells(r) for r in re.findall(r'<tr[^>]*>(.*?)</tr>', figure(name), re.S)][1:]

def plain(x):
    return html.unescape(re.sub(r'<[^>]*>', '', x))

def ranges(text):
    out = []
    for m in re.finditer(r'\[U\+([0-9A-F]{4,6})[–-]U\+([0-9A-F]{4,6})\]|\{?U\+([0-9A-F]{4,6})\}?', text):
        if m.group(1):
            out.append((int(m.group(1), 16), int(m.group(2), 16)))
        else:
            out.append((int(m.group(3), 16),) * 2)
    return out

table = []
for row in rows('operator-dictionary-category-table'):
    keys, category = plain(row[0]), plain(row[1]).strip()
    head, _, body = keys.partition(' form:')
    count = int(re.match(r'\s*(\d+) entries', head).group(1))
    form = re.search(r'in (infix|prefix|postfix)', head).group(1)
    rs = ranges(body)
    assert sum(b - a + 1 for a, b in rs) == count, (category, count)
    table.append((category, form, count, rs))

ascii2 = fence = separator = None
for row in rows('operator-dictionary-compact-special-tables'):
    name, body = plain(row[0]).strip(), plain(row[1])
    if name == 'Operators_2_ascii_chars':
        ascii2 = re.findall(r"'([^']*)'", body)
        assert len(ascii2) == int(re.match(r'\s*(\d+) entries', body).group(1))
    else:
        head, _, rest = body.partition(':')
        rs = ranges(rest)
        assert sum(b - a + 1 for a, b in rs) == int(re.match(r'\s*(\d+) entries', head).group(1)), name
        if name == 'Operators_fence': fence = rs
        else: separator = rs

values = {}
for row in rows('operator-dictionary-categories-values'):
    c = [plain(x).strip() for x in row]
    values[c[0]] = (c[3], c[4], c[5].split() if c[5] != 'N/A' else [])

def em(v):
    # 仕様の値は 1/18 em の整数倍。
    x = float(v.replace('em', ''))
    n = round(x * 18)
    assert abs(x * 18 - n) < 1e-9
    return n

def pairs(rs):
    return ''.join('    (0x%04X, 0x%04X),\n' % r for r in rs)

forms = {'infix': 'Infix', 'prefix': 'Prefix', 'postfix': 'Postfix'}
out = []
out.append('''// MathML Core（W3C Candidate Recommendation Snapshot、2025-06-24）の付録 B.1 の
// 演算子の辞書の表（図 24〜26・28）から生成した。手で直さない。
// Copyright © 2025 World Wide Web Consortium. W3C Software and Document License（2023）:
// https://www.w3.org/copyright/software-license-2023/

use super::{Category, Form};
''')
for c, v in values.items():
    if c not in ('Default', 'ForceDefault'):
        pass
order = list(values)
out.append('\n/// 分類ごとの値（図 26）。空きは 1/18 em。\n')
out.append('#[rustfmt::skip]\npub(super) const CATEGORIES: &[(Category, u8, u8, &[&str])] = &[\n')
for c in order:
    l, r, p = values[c]
    out.append('    (Category::%s, %d, %d, &[%s]),\n' % (c, em(l), em(r), ', '.join('"%s"' % x for x in p)))
out.append('];\n')
for c, form, count, rs in table:
    out.append('\n/// 図 25 の分類 %s（%s、%d 字）。\npub(super) const %s: &[(u32, u32)] = &[\n%s];\n' % (c, form, count, c, pairs(rs)))
out.append('\n/// (形, 分類, 字の範囲, 字の数)。\ntype FormGroup = (Form, Category, &\'static [(u32, u32)], usize);\n\n#[rustfmt::skip]\npub(super) const BY_FORM: &[FormGroup] = &[\n')
for c, form, count, rs in table:
    out.append('    (Form::%s, Category::%s, %s, %d),\n' % (forms[form], c, c, count))
out.append('];\n')
out.append('\n/// 図 24 の 2 字の ASCII の演算子。順番が U+0320 からの番号になる。\n#[rustfmt::skip]\npub(super) const TWO_ASCII: &[&str] = &[\n')
for a in ascii2:
    out.append('    "%s",\n' % a.replace('\\', '\\\\').replace('"', '\\"'))
out.append('];\n')
out.append('\n/// 図 24 の囲みの字（%d 字）。\n#[cfg(test)]\npub(super) const FENCE: &[(u32, u32)] = &[\n%s];\n' % (sum(b-a+1 for a,b in fence), pairs(fence)))
out.append('\n/// 図 24 の区切りの字。\n#[cfg(test)]\npub(super) const SEPARATOR: &[(u32, u32)] = &[\n%s];\n' % pairs(separator))
block = figure('inline-stretch-axis')
axis = sorted(int(x, 16) for x in re.findall(r'U\+([0-9A-F]{4,6})', block.split('<figcaption')[0]))
assert len(axis) == len(set(axis)) == int(re.search(r'Total size: (\d+) entries', plain(block)).group(1))
rs = []
for c in axis:
    if rs and rs[-1][1] + 1 == c: rs[-1][1] = c
    else: rs.append([c, c])
out.append('\n/// 付録 B.1 の、伸びる向きが行の向きの字（%d 字）。\npub(super) const INLINE_AXIS: &[(u32, u32)] = &[\n%s];\n' % (len(axis), pairs(map(tuple, rs))))
sys.stdout.write(''.join(out))
