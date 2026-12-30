//! 1 つの字形にまとまった何文字かを、字の間で分ける手がかり。整形のときに字の分け方と字体の合字内
//! キャレットを控え、ページが持って、キャレットや点の当たりで引く。

use skrifa::raw::tables::gdef::CaretValue;
use skrifa::raw::tables::layout::DeviceOrVariationIndex;
use skrifa::raw::tables::variations::DeltaSetIndex;
use skrifa::raw::types::GlyphId16;
use skrifa::raw::TableProvider as _;
use skrifa::{FontRef, MetadataProvider as _};
use unicode_segmentation::UnicodeSegmentation as _;

use crate::fonts::{FontId, FontWeight};

/// 分け方を引く鍵。同じ字形でも、立てた字と寝かせた字では前進の向きが違う。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Key {
    pub(crate) font: FontId,
    pub(crate) weight: FontWeight,
    pub(crate) glyph: u16,
    /// 字形が受け持つ字数。
    pub(crate) chars: u16,
    /// 縦組みで立てて置く字形か。
    pub(crate) upright: bool,
}

/// 1 つの字形の分け方。長さは em（字の大きさ 1 に対する値）なので、ページを拡げ縮めしても変わらない。
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Split {
    /// 本文の順の、部分ごとの字数。2 つ以上で、足すと [`Key::chars`]。
    pub(crate) chars: Box<[u16]>,
    /// 字間を足す前の字形の前進幅。後ろの字とのカーニングで変わる字形では、最初に見た値。
    pub(crate) advance: f32,
    /// 字形の左（寝かせた字は上）から部分の境までの長さ。無ければ前進幅を等分する。
    pub(crate) carets: Option<Box<[f32]>>,
}

/// [`Table`] の 1 件。
#[derive(Clone, Copy, PartialEq, Debug)]
struct Entry {
    chapter: u32,
    key: Key,
    /// 同じ鍵で分け方の違う字の並びがある章では、字形の本文の位置。どの位置でも同じなら `None`。
    at: Option<u32>,
    /// [`Table::splits`] の番号。
    split: u32,
}

type Order = (u32, fontdb::ID, u16, u16, u16, bool, Option<u32>);

fn order(chapter: u32, key: &Key, at: Option<u32>) -> Order {
    (
        chapter,
        key.font.0,
        key.weight.0,
        key.glyph,
        key.chars,
        key.upright,
        at,
    )
}

impl Entry {
    fn order(&self) -> Order {
        order(self.chapter, &self.key, self.at)
    }
}

/// 組版 1 回の、1 章の分け方の表。その章のページが `Arc` で分け合う。件は章の番号を持つので、章の
/// 違う表は混ぜられる。
#[derive(Clone, PartialEq, Debug, Default)]
pub(crate) struct Table {
    /// [`order`] の順。
    entries: Vec<Entry>,
    /// 違う分け方を 1 つずつ。
    splits: Vec<Split>,
    /// 合字でも分けない字形（縦中横）の章と本文の位置。昇順。
    unsplit: Vec<(u32, u32)>,
}

impl Table {
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 件を足す。足し終えたら [`Table::finish`] を呼ぶ。
    pub(crate) fn push(&mut self, chapter: u32, key: Key, at: Option<u32>, split: Split) {
        // 違う分け方は字体の合字ごとに数通りなので、端から探す。
        let split = self
            .splits
            .iter()
            .position(|held| *held == split)
            .unwrap_or_else(|| {
                self.splits.push(split);
                self.splits.len() - 1
            });
        self.entries.push(Entry {
            chapter,
            key,
            at,
            split: u32::try_from(split).unwrap_or(u32::MAX),
        });
    }

    pub(crate) fn finish(&mut self) {
        self.entries.sort_unstable_by_key(Entry::order);
        self.entries.dedup_by_key(|entry| entry.order());
        self.unsplit.sort_unstable();
        self.unsplit.dedup();
        self.entries.shrink_to_fit();
        self.splits.shrink_to_fit();
        self.unsplit.shrink_to_fit();
    }

    pub(crate) fn add_unsplit(&mut self, chapter: u32, at: u32) {
        self.unsplit.push((chapter, at));
    }

    pub(crate) fn unsplit(&self) -> &[(u32, u32)] {
        &self.unsplit
    }

    /// `other` の件を足す。章と鍵と位置が同じ件は、同じ組版の表どうしなら中身も同じ。
    pub(crate) fn merge(&mut self, other: &Table) {
        for entry in &other.entries {
            if let Some(split) = other.splits.get(entry.split as usize) {
                self.push(entry.chapter, entry.key, entry.at, split.clone());
            }
        }
        self.unsplit.extend_from_slice(&other.unsplit);
        self.finish();
    }

    /// 章 `chapter` の位置 `at` の字形の分け方。
    pub(crate) fn find(&self, chapter: u32, key: &Key, at: u32) -> Option<&Split> {
        if self.unsplit.binary_search(&(chapter, at)).is_ok() {
            return None;
        }
        let find = |at| {
            let want = order(chapter, key, at);
            self.entries.binary_search_by_key(&want, Entry::order).ok()
        };
        let held = find(None).or_else(|| find(Some(at)))?;
        self.splits.get(self.entries.get(held)?.split as usize)
    }

    /// 件の数と、違う分け方の数。
    #[cfg(test)]
    pub(crate) fn sizes(&self) -> (usize, usize) {
        (self.entries.len(), self.splits.len())
    }
}

/// `cluster` を、キャレットが入れる部分に分けた字数。部分が 2 つ以上なら返す。部分は書記素ごとで、
/// 見えない字だけの書記素は前の部分（先頭なら後ろ）に入れる。
pub(crate) fn part_lengths(cluster: &str) -> Option<Box<[u16]>> {
    // 欧文の合字は ASCII の字の並びがほとんどで、1 字が 1 つの部分。
    if cluster.bytes().all(|b| b.is_ascii_graphic()) {
        return (cluster.len() >= 2).then(|| vec![1; cluster.len()].into_boxed_slice());
    }
    let mut parts: Vec<u16> = Vec::new();
    let mut leading = 0u16;
    for grapheme in cluster.graphemes(true) {
        let chars = u16::try_from(grapheme.chars().count()).unwrap_or(u16::MAX);
        if grapheme.chars().all(crate::speech::is_default_ignorable) {
            match parts.last_mut() {
                Some(last) => *last = last.saturating_add(chars),
                None => leading = leading.saturating_add(chars),
            }
        } else {
            parts.push(chars.saturating_add(leading));
            leading = 0;
        }
    }
    (parts.len() >= 2).then(|| parts.into_boxed_slice())
}

/// 字体の `GDEF` の合字内キャレット（em）を昇順に返す。`count` 個が違う値で、字形の前進幅 `advance`
/// （em）の内側にあるときだけ返す。字体が値を並べる順は決まっていない。字形の点で位置を言う書き方（format 2）は使わない。
pub(crate) fn font_carets(
    data: &[u8],
    index: u32,
    glyph: u16,
    weight: FontWeight,
    advance: f32,
    count: usize,
) -> Option<Box<[f32]>> {
    let font = FontRef::from_index(data, index).ok()?;
    let units = f32::from(font.head().ok()?.units_per_em());
    let gdef = font.gdef().ok()?;
    let list = gdef.lig_caret_list()?.ok()?;
    let at = list.coverage().ok()?.get(GlyphId16::new(glyph))?;
    let ligature = list.lig_glyphs().get(usize::from(at)).ok()?;
    if usize::from(ligature.caret_count()) != count || units <= 0.0 {
        return None;
    }
    let location = font.axes().location([("wght", f32::from(weight.0))]);
    let mut carets = Vec::with_capacity(count);
    for value in ligature.caret_values().iter() {
        let coordinate = match value.ok()? {
            CaretValue::Format1(value) => i32::from(value.coordinate()),
            CaretValue::Format2(_) => return None,
            CaretValue::Format3(value) => match value.device().ok()? {
                // 画素の大きさごとの直しは使わない。
                DeviceOrVariationIndex::Device(_) => i32::from(value.coordinate()),
                DeviceOrVariationIndex::VariationIndex(variation) => {
                    let delta = gdef
                        .item_var_store()?
                        .ok()?
                        .compute_delta(
                            DeltaSetIndex {
                                outer: variation.delta_set_outer_index(),
                                inner: variation.delta_set_inner_index(),
                            },
                            location.coords(),
                        )
                        .ok()?;
                    i32::from(value.coordinate()).saturating_add(delta)
                }
            },
        };
        let caret = coordinate as f32 / units;
        if !(caret > 0.0 && caret < advance) {
            return None;
        }
        carets.push(caret);
    }
    carets.sort_unstable_by(f32::total_cmp);
    if carets.windows(2).any(|pair| pair.first() == pair.last()) {
        return None;
    }
    Some(carets.into_boxed_slice())
}

#[cfg(test)]
mod tests {
    use super::{part_lengths, Key, Split, Table};
    use crate::fonts::{FontId, FontWeight};

    /// 章の違う表を混ぜても、章ごとの分け方が引ける。
    #[test]
    fn a_table_joined_from_two_chapters_keeps_both() {
        let key = Key {
            font: FontId(Default::default()),
            weight: FontWeight(400),
            glyph: 7,
            chars: 3,
            upright: false,
        };
        let table = |chapter, first| {
            let mut table = Table::default();
            let chars = vec![first, 3 - first].into_boxed_slice();
            table.push(
                chapter,
                key,
                None,
                Split {
                    chars,
                    advance: 1.0,
                    carets: None,
                },
            );
            table.finish();
            table
        };
        let mut joined = table(0, 1);
        joined.merge(&table(1, 2));
        let first = |chapter| joined.find(chapter, &key, 0).map(|split| split.chars[0]);
        assert_eq!((first(0), first(1), first(2)), (Some(1), Some(2), None));
    }

    fn parts(text: &str) -> Option<Vec<u16>> {
        part_lengths(text).map(|p| p.into_vec())
    }

    #[test]
    fn parts_are_graphemes() {
        assert_eq!(parts("ffi"), Some(vec![1, 1, 1]));
        // 結合文字、濁点、絵文字の ZWJ の並び、インドの文字の結合は分けない。
        assert_eq!(parts("i\u{301}"), None);
        assert_eq!(parts("か\u{3099}"), None);
        assert_eq!(parts("\u{1f468}\u{200d}\u{1f469}"), None);
        assert_eq!(parts("\u{915}\u{94d}\u{937}"), None);
        assert_eq!(parts("\u{644}\u{64e}\u{627}"), Some(vec![2, 1]));
    }

    #[test]
    fn invisible_characters_join_a_neighbor() {
        assert_eq!(parts("f\u{2060}i"), Some(vec![2, 1]));
        assert_eq!(parts("f\u{200b}i"), Some(vec![2, 1]));
        assert_eq!(parts("\u{2060}fi"), Some(vec![2, 1]));
        assert_eq!(parts("\u{ad}f"), None);
    }
}
