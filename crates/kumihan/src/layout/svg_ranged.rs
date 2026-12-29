//! `svg` の字に渡す、引く字だけを持つ字体の写し。usvg は、面が持つ字はその面で描く
//! ので、範囲の外の字を文字の表から外す。

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

/// 1 つの一覧が作る写しの大きさの合計の上限。超える面は、字の無い面になる。
const MAX_RANGED_BYTES: usize = 256 * 1024 * 1024;

type Data = Arc<dyn AsRef<[u8]> + Send + Sync>;

/// 初めて読むときに、引く字だけの文字の表を付けた写しを作る字体。
pub(super) struct Ranged {
    inner: Data,
    index: u32,
    /// 持つ字の範囲。空はすべての字。
    ranges: Arc<[(u32, u32)]>,
    /// 範囲の中でも持たない字。
    except: Vec<(u32, u32)>,
    /// この一覧が作った写しの合計。
    total: Arc<AtomicUsize>,
    made: OnceLock<Vec<u8>>,
}

impl Ranged {
    pub(super) fn new(
        inner: Data,
        index: u32,
        ranges: Arc<[(u32, u32)]>,
        except: Vec<(u32, u32)>,
        total: Arc<AtomicUsize>,
    ) -> Self {
        Self {
            inner,
            index,
            ranges,
            except,
            total,
            made: OnceLock::new(),
        }
    }
}

impl AsRef<[u8]> for Ranged {
    fn as_ref(&self) -> &[u8] {
        self.made.get_or_init(|| {
            let data: &[u8] = (*self.inner).as_ref();
            let before = self.total.fetch_add(data.len(), Ordering::Relaxed);
            if before.saturating_add(data.len()) > MAX_RANGED_BYTES {
                return Vec::new();
            }
            with_ranges(data, self.index, &self.ranges, &self.except).unwrap_or_default()
        })
    }
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

/// `data` の `index` 番の面の文字の表を、`ranges` にあり `except` に無い字だけの表にした写し。表は末尾に足し、表の目録の
/// 位置と長さだけを書き換える。異体字の選択子の表は持たない。
fn with_ranges(
    data: &[u8],
    index: u32,
    ranges: &[(u32, u32)],
    except: &[(u32, u32)],
) -> Option<Vec<u8>> {
    use skrifa::MetadataProvider as _;
    let within = |list: &[(u32, u32)], c: u32| list.iter().any(|&(lo, hi)| (lo..=hi).contains(&c));
    let font = skrifa::FontRef::from_index(data, index).ok()?;
    let mut mapped: Vec<(u32, u32)> = font
        .charmap()
        .mappings()
        .filter(|&(c, _)| (ranges.is_empty() || within(ranges, c)) && !within(except, c))
        .map(|(c, glyph)| (c, glyph.to_u32()))
        .collect();
    mapped.sort_unstable();
    // 続く字と字形は 1 つにまとめる。
    let mut groups: Vec<(u32, u32, u32)> = Vec::new();
    for (c, glyph) in mapped {
        match groups.last_mut() {
            Some(&mut (start, ref mut end, first))
                if c == *end + 1 && glyph == first + (c - start) =>
            {
                *end = c
            }
            _ => groups.push((c, c, glyph)),
        }
    }
    let directory = if data.starts_with(b"ttcf") {
        usize::try_from(be32(data, 12 + 4 * usize::try_from(index).ok()?)?).ok()?
    } else {
        0
    };
    let tables = u16::from_be_bytes(data.get(directory + 4..directory + 6)?.try_into().ok()?);
    let record = (0..usize::from(tables))
        .map(|i| directory + 12 + 16 * i)
        .find(|&at| data.get(at..at + 4) == Some(b"cmap"))?;
    let mut out = data.to_vec();
    out.resize(out.len().next_multiple_of(4), 0);
    let at = u32::try_from(out.len()).ok()?;
    let count = u32::try_from(groups.len()).ok()?;
    // 表の頭（版 0、下の表 1 つ: Windows の全 Unicode）と、形式 12 の下の表。
    for word in [0x0000_0001_u32, 0x0003_000A, 12, 0x000C_0000] {
        out.extend_from_slice(&word.to_be_bytes());
    }
    let length = 16 + 12 * count;
    for word in [length, 0, count] {
        out.extend_from_slice(&word.to_be_bytes());
    }
    for (start, end, glyph) in groups {
        for word in [start, end, glyph] {
            out.extend_from_slice(&word.to_be_bytes());
        }
    }
    let size = u32::try_from(out.len()).ok()? - at;
    out.get_mut(record + 8..record + 12)?
        .copy_from_slice(&at.to_be_bytes());
    out.get_mut(record + 12..record + 16)?
        .copy_from_slice(&size.to_be_bytes());
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use skrifa::MetadataProvider as _;

    #[test]
    fn only_the_characters_of_the_ranges_keep_their_glyphs() {
        let data = include_bytes!("../../tests/fonts/HayateTestSerif.ttf");
        let made = with_ranges(data, 0, &[(0x41, 0x43), (0x61, 0x61)], &[]).unwrap();
        let whole = skrifa::FontRef::new(data).unwrap().charmap();
        let font = skrifa::FontRef::new(&made).unwrap();
        for c in ['A', 'B', 'C', 'a'] {
            assert_eq!(font.charmap().map(c), whole.map(c), "{c}");
            assert!(whole.map(c).is_some());
        }
        assert_eq!(font.charmap().map('D'), None);
        assert_eq!(font.charmap().map(' '), None);
        // 範囲が空の面はすべての字を持ち、外す字だけを持たない。
        let made = with_ranges(data, 0, &[], &[(0x42, 0x42)]).unwrap();
        let font = skrifa::FontRef::new(&made).unwrap();
        assert_eq!(font.charmap().map('B'), None);
        assert_eq!(font.charmap().map('D'), whole.map('D'));
        assert_eq!(font.charmap().map(' '), whole.map(' '));
    }
}
