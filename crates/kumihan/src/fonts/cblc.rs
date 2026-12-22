//! `CBLC`/`CBDT`（色のビットマップ）から、字形の PNG を自分で見つける。
//!
//! 字体の読み取りの部品（skrifa が使う read-fonts）は、索引の副表の形式 4 で、末尾の 1 組
//! （字形の番号が 0 の、データの終わりを示す組）を字形の番号の並びに含めて二分探索するので、
//! 副表の最後の字形が見つからないことがある。swash は形式 4 の組を置き場所の違う所から読み、
//! 探索が終わらなくなることもある。そこで、索引は表のバイト列から直接、範囲を確かめながら読む。
//!
//! 読むのは、字形を探す strike の選び（[`Strike`]）と、PNG の形式（17・18・19）の画像だけ。
//! 色のビットマップでないもの（ビット深度が 32 でない strike、PNG でない形式）は見つからないものとする。
//! どの読み出しも、表の大きさの内側の範囲だけを、検査してから使い、位置の足し算と掛け算は
//! 桁あふれを検査する（32 ビットの機械でも別の位置を読まない）。
//!
//! 探す手間にも上限を置く。strike・副表の組・形式 4 と 5 の並びは入れ子で、表の長さまでの数が
//! 掛け合わさると 2 乗の手間になるので、strike は [`MAX_STRIKES`] 個、組と並びは
//! [`MAX_ELEMENTS`] 個までにし、字形 1 つを探すあいだに見る要素の合計も [`MAX_STEPS`] までにする。
//! 合計を使い切ったら、その字形は無いものとする（輪郭を描く）。正直な字体は、これよりずっと小さい。

/// 表のバイト列から値を読む。範囲の外なら `None`。
struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn u8(&self, at: usize) -> Option<u8> {
        self.0.get(at).copied()
    }

    fn i8(&self, at: usize) -> Option<i8> {
        self.u8(at).map(|v| v as i8)
    }

    fn u16(&self, at: usize) -> Option<u16> {
        Some(u16::from_be_bytes(
            self.0.get(at..at.checked_add(2)?)?.try_into().ok()?,
        ))
    }

    fn u32(&self, at: usize) -> Option<u32> {
        Some(u32::from_be_bytes(
            self.0.get(at..at.checked_add(4)?)?.try_into().ok()?,
        ))
    }
}

/// 見つかった字形の PNG と、置き場所（基準線の上、左端）。
pub(super) struct Found<'a> {
    pub png: &'a [u8],
    pub left: i32,
    pub top: i32,
}

const BITMAP_SIZE_LEN: usize = 48;
/// 色のビットマップのビット深度（PNG のとき）。
const COLOR_DEPTH: u8 = 32;
/// 見る strike の数の上限（`ppem` は 1 バイトなので、これより多い strike は要らない）。
const MAX_STRIKES: usize = 256;
/// 見る副表の組と、形式 4・5 の字形の並びの長さの上限（字形の番号は 16 ビット）。
const MAX_ELEMENTS: usize = 65_536;
/// 字形 1 つを探すあいだに見る要素（strike・副表の組・形式 4 と 5 の並びの 1 つ）の合計の上限。
pub(super) const MAX_STEPS: usize = 200_000;

/// 字形 1 つを探すあいだに見た要素の数。上限を超えたら探すのをやめる。
struct Budget {
    used: usize,
    limit: usize,
}

impl Budget {
    /// 要素を 1 つ見る。上限を超えたら `None`。
    fn spend(&mut self) -> Option<()> {
        self.used += 1;
        (self.used <= self.limit).then_some(())
    }

    fn spent_out(&self) -> bool {
        self.used > self.limit
    }
}

/// `base + n * step + add`（桁あふれなら `None`）。
fn position(base: usize, n: usize, step: usize, add: usize) -> Option<usize> {
    base.checked_add(n.checked_mul(step)?)?.checked_add(add)
}

/// `wanted` の大きさに合う strike から、`glyph` の PNG を探す。見つかった strike の大きさ（`ppem`）と
/// PNG を返す。`wanted` 以上の大きさの strike で最初に見つかったものを使い、無ければ見つかった最後のもの。
/// 上限（[`MAX_STEPS`]）を使い切ったら、見つからないものとする。
pub(super) fn locate<'a>(
    cblc: &'a [u8],
    cbdt: &'a [u8],
    glyph: u16,
    wanted: u16,
) -> Option<(u16, Found<'a>)> {
    locate_within(cblc, cbdt, glyph, wanted, MAX_STEPS).0
}

/// [`locate`] を、見る要素の合計の上限を指定して行い、実際に見た数も返す。
fn locate_within<'a>(
    cblc: &'a [u8],
    cbdt: &'a [u8],
    glyph: u16,
    wanted: u16,
    limit: usize,
) -> (Option<(u16, Found<'a>)>, usize) {
    let mut budget = Budget { used: 0, limit };
    let found = locate_with(cblc, cbdt, glyph, wanted, &mut budget);
    // 使い切ったときは、途中まで見つけたものも使わない。
    let found = if budget.spent_out() { None } else { found };
    (found, budget.used.min(limit))
}

fn locate_with<'a>(
    cblc: &'a [u8],
    cbdt: &'a [u8],
    glyph: u16,
    wanted: u16,
    budget: &mut Budget,
) -> Option<(u16, Found<'a>)> {
    let d = Bytes(cblc);
    // 数が表の長さに収まらない値は、読める分だけを数える。
    let room = cblc.len().saturating_sub(8) / BITMAP_SIZE_LEN;
    let count = (d.u32(4)? as usize).min(room).min(MAX_STRIKES);
    let mut chosen = None;
    for i in 0..count {
        budget.spend()?;
        let base = position(8, i, BITMAP_SIZE_LEN, 0)?;
        // swash と同じに、縦の大きさ（`ppemY`）を strike の大きさとする。
        let ppem = u16::from(d.u8(base + 45)?);
        if d.u8(base + 46)? != COLOR_DEPTH {
            continue;
        }
        let strike = Strike { cblc, cbdt, base };
        let Some(found) = strike.find(glyph, budget) else {
            if budget.spent_out() {
                return None;
            }
            continue;
        };
        chosen = Some((ppem, found));
        if ppem >= wanted {
            break;
        }
    }
    chosen
}

/// `CBLC` の strike（大きさごとの字形の集まり）。
struct Strike<'a> {
    cblc: &'a [u8],
    cbdt: &'a [u8],
    /// `CBLC` の中の、この strike の `BitmapSize` の位置。
    base: usize,
}

impl<'a> Strike<'a> {
    /// この strike にある `glyph` の PNG。PNG でない形式、位置が表の外にあるもの、見つからないものは `None`。
    fn find(&self, glyph: u16, budget: &mut Budget) -> Option<Found<'a>> {
        let d = Bytes(self.cblc);
        if glyph < d.u16(self.base + 40)? || glyph > d.u16(self.base + 42)? {
            return None;
        }
        let array = d.u32(self.base)? as usize;
        let count = d.u32(self.base + 8)? as usize;
        // 副表の組（最初の字形、最後の字形、副表の位置）は 8 バイトで、表に収まる数だけを見る。
        let count = count
            .min(self.cblc.len().saturating_sub(array) / 8)
            .min(MAX_ELEMENTS);
        for i in 0..count {
            budget.spend()?;
            let record = position(array, i, 8, 0)?;
            let (first, last) = (d.u16(record)?, d.u16(record + 2)?);
            if glyph < first || glyph > last {
                continue;
            }
            let table = array.checked_add(d.u32(position(record, 0, 0, 4)?)? as usize)?;
            // 範囲の合う副表で見つからなければ、その字形はこの strike に無い。
            return self.find_in(table, glyph, first, budget);
        }
        None
    }

    fn find_in(
        &self,
        table: usize,
        glyph: u16,
        first: u16,
        budget: &mut Budget,
    ) -> Option<Found<'a>> {
        let d = Bytes(self.cblc);
        let index_format = d.u16(table)?;
        let image_format = d.u16(position(table, 0, 0, 2)?)?;
        if !(17..=19).contains(&image_format) {
            return None;
        }
        let data = d.u32(position(table, 0, 0, 4)?)? as usize;
        let at = |offset: u32| data.checked_add(offset as usize);
        let rank = usize::from(glyph - first);
        // 副表が言う、字形のデータの始まりと終わり（`CBDT` の先頭から）と、形式 19 のための大きさ。
        let (start, end, index_metrics) = match index_format {
            1 | 3 => {
                let step = if index_format == 1 { 4 } else { 2 };
                let read = |n: usize| {
                    let at = position(table, n, step, 8)?;
                    if index_format == 1 {
                        d.u32(at)
                    } else {
                        d.u16(at).map(u32::from)
                    }
                };
                (at(read(rank)?)?, at(read(rank.checked_add(1)?)?)?, None)
            }
            2 => {
                let size = d.u32(position(table, 0, 0, 8)?)? as usize;
                let start = data.checked_add(size.checked_mul(rank)?)?;
                (start, start.checked_add(size)?, big_metrics(&d, table))
            }
            4 => {
                let count = d.u32(position(table, 0, 0, 8)?)? as usize;
                // 組は（字形の番号、位置）で、数より 1 つ多い。最後の組は終わりの位置のためだけにあり、
                // 字形の番号の探索には入れない。
                let room = self.cblc.len().saturating_sub(table.saturating_add(12)) / 4;
                let count = count.min(room.saturating_sub(1)).min(MAX_ELEMENTS);
                let at_pair = |n: usize| position(table, n, 4, 12);
                let mut found = None;
                for n in 0..count {
                    budget.spend()?;
                    if d.u16(at_pair(n)?) == Some(glyph) {
                        found = Some(n);
                        break;
                    }
                }
                let n = found?;
                (
                    at(u32::from(d.u16(position(at_pair(n)?, 0, 0, 2)?)?))?,
                    at(u32::from(d.u16(position(
                        at_pair(n.checked_add(1)?)?,
                        0,
                        0,
                        2,
                    )?)?))?,
                    None,
                )
            }
            5 => {
                let size = d.u32(position(table, 0, 0, 8)?)? as usize;
                let count = d.u32(position(table, 0, 0, 20)?)? as usize;
                let room = self.cblc.len().saturating_sub(table.saturating_add(24)) / 2;
                let count = count.min(room).min(MAX_ELEMENTS);
                let mut found = None;
                for n in 0..count {
                    budget.spend()?;
                    if d.u16(position(table, n, 2, 24)?) == Some(glyph) {
                        found = Some(n);
                        break;
                    }
                }
                let n = found?;
                let start = data.checked_add(size.checked_mul(n)?)?;
                (start, start.checked_add(size)?, big_metrics(&d, table))
            }
            _ => return None,
        };
        if end <= start {
            return None;
        }
        self.image(image_format, self.cbdt.get(start..end)?, index_metrics)
    }

    /// `CBDT` の字形のデータ（`record`）から PNG と置き場所を取り出す。
    fn image(
        &self,
        format: u16,
        record: &'a [u8],
        index_metrics: Option<(i8, i8)>,
    ) -> Option<Found<'a>> {
        let d = Bytes(record);
        // 形式 17 は小さな値の組（5 バイト）、18 は大きな値の組（8 バイト）、19 は索引の副表にある。
        let ((left, top), length_at) = match format {
            17 => ((d.i8(2)?, d.i8(3)?), 5),
            18 => ((d.i8(2)?, d.i8(3)?), 8),
            19 => (index_metrics?, 0),
            _ => return None,
        };
        let length = d.u32(length_at)? as usize;
        let from = length_at + 4;
        let png = record.get(from..from.checked_add(length)?)?;
        Some(Found {
            png,
            left: i32::from(left),
            top: i32::from(top),
        })
    }
}

/// 大きな値の組（8 バイト、副表の 12 バイト目から）のうち、横組みの字形の左と上の値。
fn big_metrics(d: &Bytes<'_>, table: usize) -> Option<(i8, i8)> {
    let at = position(table, 0, 0, 12)?;
    Some((d.i8(at.checked_add(2)?)?, d.i8(at.checked_add(3)?)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `CBLC` の表。strike を `strikes` 個、どれも同じ副表の組の並び（`records` 個。字形 5 に合う組は最後の
    /// 1 つだけ）を指し、その副表は形式 5 で `ids` 個の字形の番号（どれも 0xFFFF）を並べる。
    /// 字形 5 を探すと、strike ごとに組と番号の並びを全部見るので、素直に数えると
    /// `strikes × (records + ids)` の手間になる。
    fn crossing_table(strikes: usize, records: usize, ids: usize) -> Vec<u8> {
        let array = 8 + strikes * BITMAP_SIZE_LEN;
        let sub = array + records * 8;
        let mut t = vec![0, 3, 0, 0];
        t.extend((strikes as u32).to_be_bytes());
        for _ in 0..strikes {
            let mut s = [0u8; BITMAP_SIZE_LEN];
            s[0..4].copy_from_slice(&(array as u32).to_be_bytes());
            s[8..12].copy_from_slice(&(records as u32).to_be_bytes());
            s[42..44].copy_from_slice(&0xFFFFu16.to_be_bytes());
            s[45] = 8;
            s[46] = COLOR_DEPTH;
            t.extend(s);
        }
        for i in 0..records {
            // 最後の 1 つ以外は字形 0 だけの範囲で、字形 5 には合わない。
            let last_record = i + 1 == records;
            let (last, offset) = if last_record {
                (0xFFFF, (sub - array) as u32)
            } else {
                (0, 0)
            };
            t.extend(0u16.to_be_bytes());
            t.extend(u16::to_be_bytes(last));
            t.extend(offset.to_be_bytes());
        }
        t.extend(5u16.to_be_bytes()); // 索引の形式
        t.extend(17u16.to_be_bytes()); // 画像の形式
        t.extend(0u32.to_be_bytes()); // データの位置
        t.extend(4u32.to_be_bytes()); // 字形 1 つの大きさ
        t.extend([0u8; 8]); // 大きな値の組
        t.extend((ids as u32).to_be_bytes());
        for _ in 0..ids {
            t.extend(0xFFFFu16.to_be_bytes());
        }
        t
    }

    #[test]
    fn the_elements_seen_for_a_glyph_have_a_total_limit() {
        // 1000 strike × (65,536 組 + 65,536 個) は、素直に数えると 1.3 億回になる。
        let table = crossing_table(1000, MAX_ELEMENTS, MAX_ELEMENTS);
        let (found, used) = locate_within(&table, &[], 5, 8, MAX_STEPS);
        assert!(found.is_none());
        assert_eq!(
            used, MAX_STEPS,
            "the whole of the allowance is used, and no more"
        );
    }

    #[test]
    fn the_number_of_strikes_records_and_ids_each_has_a_limit() {
        // 合計の上限を外しても、strike は 256 個まで、組と番号の並びは 65,536 個までしか見ない。
        let table = crossing_table(1000, MAX_ELEMENTS + 100, MAX_ELEMENTS + 100);
        let (found, used) = locate_within(&table, &[], 5, 8, usize::MAX);
        assert!(found.is_none());
        assert!(
            used <= MAX_STRIKES * (1 + 2 * MAX_ELEMENTS),
            "{used} elements seen"
        );
    }

    #[test]
    fn a_position_that_overflows_is_not_read() {
        assert_eq!(position(usize::MAX, 0, 0, 1), None);
        assert_eq!(position(8, usize::MAX, 48, 0), None);
        assert_eq!(position(8, 2, 48, 4), Some(108));
    }
}
