//! 合成の本が使う字のうち、字体が持っていない字を見つける補助。
//!
//! 字体に無い字は代わりの字形で組まれるので、基準が「ある字」の組み方を確かめなくなる。
//! 本に字を足したときに、字体の作り直し（`crates/kumihan/tests/fonts/README.md`）が要る字を知るために使う。

use std::collections::BTreeSet;

use crate::synth::{used_chars, TEST_FONT};

fn be16(b: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?) as usize)
}

fn be32(b: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize)
}

/// 字体（TTF・OTF）の cmap（形式 4 と 12）が持つ字の集合。読めなければ `None`。
pub(crate) fn font_chars(font: &[u8]) -> Option<BTreeSet<char>> {
    let count = be16(font, 4)?;
    let cmap = (0..count).find_map(|i| {
        let rec = 12 + 16 * i;
        (font.get(rec..rec + 4)? == b"cmap").then(|| be32(font, rec + 8))?
    })?;
    let tables = be16(font, cmap + 2)?;
    let mut set = BTreeSet::new();
    for i in 0..tables {
        let rec = cmap + 4 + 8 * i;
        let (platform, encoding) = (be16(font, rec)?, be16(font, rec + 2)?);
        // Unicode の表だけを読む（Windows の 1・10、Unicode の各種）。
        if !(platform == 0 || (platform == 3 && (encoding == 1 || encoding == 10))) {
            continue;
        }
        let sub = cmap + be32(font, rec + 4)?;
        match be16(font, sub)? {
            4 => read_format4(font, sub, &mut set)?,
            12 => read_format12(font, sub, &mut set)?,
            _ => {}
        }
    }
    Some(set)
}

fn read_format4(font: &[u8], sub: usize, set: &mut BTreeSet<char>) -> Option<()> {
    let segs = be16(font, sub + 6)? / 2;
    let ends = sub + 14;
    let starts = ends + 2 * segs + 2;
    let deltas = starts + 2 * segs;
    let offsets = deltas + 2 * segs;
    for i in 0..segs {
        let (end, start) = (be16(font, ends + 2 * i)?, be16(font, starts + 2 * i)?);
        let delta = be16(font, deltas + 2 * i)?;
        let offset = be16(font, offsets + 2 * i)?;
        for code in start..=end {
            if code == 0xffff {
                continue;
            }
            let glyph = if offset == 0 {
                (code + delta) & 0xffff
            } else {
                let at = offsets + 2 * i + offset + 2 * (code - start);
                match be16(font, at)? {
                    0 => 0,
                    g => (g + delta) & 0xffff,
                }
            };
            if glyph != 0 {
                set.extend(char::from_u32(code as u32));
            }
        }
    }
    Some(())
}

fn read_format12(font: &[u8], sub: usize, set: &mut BTreeSet<char>) -> Option<()> {
    let groups = be32(font, sub + 12)?;
    for i in 0..groups {
        let at = sub + 16 + 12 * i;
        let (start, end, glyph) = (be32(font, at)?, be32(font, at + 4)?, be32(font, at + 8)?);
        for code in start..=end {
            if glyph + (code - start) != 0 {
                set.extend(char::from_u32(code as u32));
            }
        }
    }
    Some(())
}

/// 合成の本が使う字のうち、`font` に無い字（空白と制御文字は除く）。
pub(crate) fn missing_chars(font: &[u8]) -> Option<Vec<char>> {
    let have = font_chars(font)?;
    Some(
        used_chars()
            .into_iter()
            .filter(|c| !c.is_whitespace() && !have.contains(c))
            .collect(),
    )
}

/// `verify synth-chars`: 合成の本が使う字を書く。
pub(crate) fn print_used() {
    let text: String = used_chars().into_iter().collect();
    println!("{text}");
}

/// `verify missing-chars [字体のファイル]`: 足りない字を、字と符号位置で書く。足りなければ終了コード 1。
pub(crate) fn print_missing(font_path: Option<&str>) {
    let owned;
    let font: &[u8] = match font_path {
        Some(path) => {
            owned = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
            &owned
        }
        None => TEST_FONT,
    };
    let Some(missing) = missing_chars(font) else {
        eprintln!("字体の cmap を読めない");
        std::process::exit(2);
    };
    for c in &missing {
        println!("{c}\tU+{:04X}", *c as u32);
    }
    println!("# 足りない字: {} 字", missing.len());
    if !missing.is_empty() {
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_test_font_has_the_ascii_letters_and_kana() {
        let have = font_chars(TEST_FONT).expect("cmap を読む");
        assert!(have.contains(&'A') && have.contains(&'あ') && have.contains(&'猫'));
        assert!(!have.contains(&'🎉'));
    }

    /// 合成の本は、字体にある字だけで書く（足りない字を使うと、代わりの字形の組み方を基準にしてしまう）。
    #[test]
    fn the_synthetic_books_use_only_characters_the_test_font_has() {
        assert_eq!(
            missing_chars(TEST_FONT).expect("cmap を読む"),
            Vec::<char>::new()
        );
    }
}
