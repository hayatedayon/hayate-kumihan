//! `svg` の字に渡す、引く字だけを持つ字体の写し。usvg は、面が持つ字はその面で描く
//! ので、範囲の外の字を文字の表から外す。

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

/// 1 つの一覧が作る写しの大きさの合計の上限。超える面は、字の無い面になる。
const MAX_RANGED_BYTES: usize = 256 * 1024 * 1024;

#[cfg(test)]
thread_local! {
    /// 上限を下げて確かめる試験の値。
    pub(crate) static RANGED_LIMIT: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}

/// 1 つの一覧が作った写しの合計と、上限で断った面があったか。
pub(super) struct Copies {
    limit: usize,
    total: AtomicUsize,
    refused: AtomicBool,
}

impl Default for Copies {
    fn default() -> Self {
        let limit = MAX_RANGED_BYTES;
        #[cfg(test)]
        let limit = RANGED_LIMIT.get().unwrap_or(limit);
        Self::new(limit)
    }
}

impl Copies {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            total: AtomicUsize::new(0),
            refused: AtomicBool::new(false),
        }
    }

    /// `bytes` が入れば合計に足す。入らなければ足さず、断ったことを控える。
    fn reserve(&self, bytes: usize) -> bool {
        let mut total = self.total.load(Ordering::Relaxed);
        while let Some(sum) = total.checked_add(bytes).filter(|&sum| sum <= self.limit) {
            match self
                .total
                .compare_exchange_weak(total, sum, Ordering::Relaxed, Ordering::Relaxed)
            {
                Ok(_) => return true,
                Err(now) => total = now,
            }
        }
        self.refused.store(true, Ordering::Relaxed);
        false
    }

    /// 合計から戻す。
    fn give_back(&self, bytes: usize) {
        self.total.fetch_sub(bytes, Ordering::Relaxed);
    }

    /// 上限で断った面があったか。
    pub(super) fn refused(&self) -> bool {
        self.refused.load(Ordering::Relaxed)
    }
}

type Data = Arc<dyn AsRef<[u8]> + Send + Sync>;

/// 字の範囲の並び。始まりの順で、重ならない。
pub(super) type Ranges = Arc<[(u32, u32)]>;

/// `ranges`（始まりと終わりの組。順も重なりも問わない）を、始まりの順で重ならない並びにする。
/// 空は空のまま。どの字も無い範囲だけなら、どの字にも当たらない並びにする（空はすべての字）。
pub(super) fn sorted(ranges: &[(u32, u32)]) -> Vec<(u32, u32)> {
    let mut all: Vec<(u32, u32)> = ranges.iter().copied().filter(|(lo, hi)| lo <= hi).collect();
    all.sort_unstable();
    let mut merged: Vec<(u32, u32)> = Vec::with_capacity(all.len());
    for (lo, hi) in all {
        match merged.last_mut() {
            Some(last) if lo <= last.1.saturating_add(1) => last.1 = last.1.max(hi),
            _ => merged.push((lo, hi)),
        }
    }
    if merged.is_empty() && !ranges.is_empty() {
        merged.push(NOTHING);
    }
    merged
}

/// どの字にも当たらない範囲。
const NOTHING: (u32, u32) = (u32::MAX, u32::MAX);

/// 始まりの順で重ならない `ranges` に `c` が入るか。
pub(super) fn contains(ranges: &[(u32, u32)], c: u32) -> bool {
    ranges
        .get(ranges.partition_point(|&(_, hi)| hi < c))
        .is_some_and(|&(lo, _)| lo <= c)
}

/// 先に引く面の範囲の和。
#[derive(Default)]
pub(super) struct Taken(BTreeMap<u32, u32>);

impl Taken {
    /// `ranges`（[`sorted`] の並び。空はすべての字）から、前に足した範囲を引いた並びを返し、和に足す。
    /// 手間は、引く並びと、そのとき和から消える区間の数に、和の大きさの対数を掛けたもの。
    pub(super) fn take(&mut self, ranges: &[(u32, u32)]) -> Vec<(u32, u32)> {
        let whole = [(0, u32::from(char::MAX))];
        let ranges = if ranges.is_empty() {
            &whole[..]
        } else {
            ranges
        };
        let mut left = Vec::new();
        for &(lo, hi) in ranges {
            // `lo` より前から始まって `lo` に届く区間。
            let mut from = match self.0.range(..=lo).next_back() {
                Some((_, &end)) if end >= lo => end.checked_add(1),
                _ => Some(lo),
            };
            let mut joined = (lo, hi);
            if let Some((&start, &end)) = self.0.range(..=lo).next_back() {
                if end >= lo.saturating_sub(1) {
                    joined = (start, hi.max(end));
                    self.0.remove(&start);
                }
            }
            while let Some((&start, &end)) = self
                .0
                .range(lo.saturating_add(1)..=hi.saturating_add(1))
                .next()
            {
                if let Some(at) = from.filter(|&at| at < start && at <= hi) {
                    left.push((at, hi.min(start - 1)));
                }
                from = end.checked_add(1);
                joined.1 = joined.1.max(end);
                self.0.remove(&start);
            }
            if let Some(at) = from.filter(|&at| at <= hi) {
                left.push((at, hi));
            }
            self.0.insert(joined.0, joined.1);
        }
        left
    }
}

/// 初めて読むときに、引く字だけの文字の表を付けた写しを作る字体。
pub(super) struct Ranged {
    inner: Data,
    index: u32,
    /// 持つ字の範囲（[`sorted`] の並び）。
    ranges: Ranges,
    /// この一覧が作った写しの合計。
    copies: Arc<Copies>,
    made: OnceLock<Vec<u8>>,
}

impl Ranged {
    pub(super) fn new(inner: Data, index: u32, ranges: Ranges, copies: Arc<Copies>) -> Self {
        Self {
            inner,
            index,
            ranges,
            copies,
            made: OnceLock::new(),
        }
    }
}

impl AsRef<[u8]> for Ranged {
    fn as_ref(&self) -> &[u8] {
        // 取り消された呼び出しでは作らず、覚えもしない（次の呼び出しが作る）。
        if self.made.get().is_none() && crate::cancel::is_cancelled() {
            return &[];
        }
        self.made.get_or_init(|| {
            let data: &[u8] = (*self.inner).as_ref();
            if !self.copies.reserve(data.len()) {
                return Vec::new();
            }
            let made = with_ranges(data, self.index, &self.ranges).unwrap_or_default();
            // 足した文字の表の分も数える。
            if !self.copies.reserve(made.len().saturating_sub(data.len())) {
                self.copies.give_back(data.len());
                return Vec::new();
            }
            made
        })
    }
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

/// `data` の `index` 番の面の文字の表を、`ranges`（[`sorted`] の並び）の字だけの表にした写し。表は末尾に足し、表の目録の
/// 位置と長さだけを書き換える。異体字の選択子の表は持たない。
fn with_ranges(data: &[u8], index: u32, ranges: &[(u32, u32)]) -> Option<Vec<u8>> {
    use skrifa::MetadataProvider as _;
    let font = skrifa::FontRef::from_index(data, index).ok()?;
    let mut mapped: Vec<(u32, u32)> = font
        .charmap()
        .mappings()
        .filter(|&(c, _)| contains(ranges, c))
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

    /// 字の集まりで確かめる素朴な形と、同じ答えになる。
    #[test]
    fn what_earlier_faces_cover_is_taken_away() {
        let mut seed = 0x2545_f491_u32;
        let mut next = move |below: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed % below
        };
        for _ in 0..2_000 {
            let mut taken = Taken::default();
            let mut held = std::collections::BTreeSet::new();
            for _ in 0..6 {
                let ranges: Vec<(u32, u32)> = (0..1 + next(4))
                    .map(|_| {
                        let lo = next(60);
                        (lo, lo + next(8))
                    })
                    .collect();
                let ranges = sorted(&ranges);
                let left = taken.take(&ranges);
                assert!(left.windows(2).all(|w| w[0].1 < w[1].0), "{left:?}");
                for c in 0..80 {
                    let asked = contains(&ranges, c);
                    let expected = asked && !held.contains(&c);
                    assert_eq!(contains(&left, c), expected, "{c} {ranges:?} {left:?}");
                    if asked {
                        held.insert(c);
                    }
                }
            }
        }
    }

    #[test]
    fn only_the_characters_of_the_ranges_keep_their_glyphs() {
        let data = include_bytes!("../../tests/fonts/HayateTestSerif.ttf");
        let made = with_ranges(data, 0, &[(0x41, 0x43), (0x61, 0x61)]).unwrap();
        let whole = skrifa::FontRef::new(data).unwrap().charmap();
        let font = skrifa::FontRef::new(&made).unwrap();
        for c in ['A', 'B', 'C', 'a'] {
            assert_eq!(font.charmap().map(c), whole.map(c), "{c}");
            assert!(whole.map(c).is_some());
        }
        assert_eq!(font.charmap().map('D'), None);
        assert_eq!(font.charmap().map(' '), None);
        // 先の面の範囲を引いた並びは、その字だけを持たない。
        let mut taken = Taken::default();
        taken.take(&[(0x42, 0x42)]);
        let made = with_ranges(data, 0, &taken.take(&[])).unwrap();
        let font = skrifa::FontRef::new(&made).unwrap();
        assert_eq!(font.charmap().map('B'), None);
        assert_eq!(font.charmap().map('D'), whole.map('D'));
        assert_eq!(font.charmap().map(' '), whole.map(' '));
    }

    /// 断った写しは合計に足さないので、後の小さい面は使える。
    #[test]
    fn a_refused_copy_leaves_room_for_a_smaller_one() {
        let small: &'static [u8] = include_bytes!("../../tests/fonts/HayateTestSerif.ttf");
        let mut large = small.to_vec();
        large.resize(small.len() * 4, 0);
        let copies = Arc::new(Copies::new(small.len() * 3));
        let ranged = |data: Data| Ranged::new(data, 0, [(0x41, 0x43)].into(), Arc::clone(&copies));
        assert!(!copies.refused());
        assert!(ranged(Arc::new(large)).as_ref().is_empty());
        assert!(copies.refused());
        assert!(!ranged(Arc::new(small)).as_ref().is_empty());
    }
}
