//! 番号の付く一覧の項目（`li`）の番号。
//!
//! `ol`・`ul`・`menu` ごとに数え直し、入れ子から戻ったら外の一覧の番号を続ける。`ol` の `start`・
//! `reversed`、`li` の `value`、`list-item` の counter（`counter-reset`・`counter-increment`・
//! `counter-set`）を読む。

use std::borrow::Borrow;
use std::collections::HashMap;

use crate::css::ComputedStyle;
use crate::html::{ElemId, ElemRef};

/// 一覧 1 つの数え方。
struct List {
    /// 直前の項目の番号。
    value: i64,
    /// 1 つ進むごとに足す値（`reversed` は -1）。
    step: i64,
    /// 直前に見た `li` の、同じ親の `li` の中の位置。
    last_index: u32,
}

/// 章の中の、番号を付け終えた項目。
#[derive(Default)]
pub(super) struct ListNumbers {
    lists: HashMap<ElemId, List>,
    items: HashMap<ElemId, Option<i64>>,
}

/// 一覧の要素か。
fn is_list(elem: &ElemRef) -> bool {
    matches!(elem.tag.as_ref(), "ol" | "ul" | "menu")
}

/// HTML の整数の読み方。前の空白と符号を読み、数字が続く所までを使う。
fn integer(value: &str) -> Option<i64> {
    let value = value.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let (sign, digits) = match value.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, value.strip_prefix('+').unwrap_or(value)),
    };
    let end = digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len());
    let number: i64 = digits.get(..end).filter(|d| !d.is_empty())?.parse().ok()?;
    Some(sign * number.min(i64::from(i32::MAX)))
}

/// `list-item` の counter の指定のうち、最後のものの値。
fn list_item(values: &[(String, i32)]) -> Option<i64> {
    values
        .iter()
        .rev()
        .find(|(name, _)| name == "list-item")
        .map(|(_, value)| i64::from(*value))
}

/// 本文の無い項目の `value` を読むのに、前の兄弟を引く必要がある章か。
pub(super) fn needs_siblings(xhtml: &str) -> bool {
    // `li` の開始タグの中の `value` だけを見る。引用符の中の `>` ではタグは終わらない。
    xhtml.split("<li").skip(1).any(|rest| {
        let mut quote = None;
        rest.starts_with(|c: char| c.is_ascii_whitespace())
            && rest
                .split(|c| match quote {
                    Some(open) => {
                        if c == open {
                            quote = None;
                        }
                        false
                    }
                    None => {
                        quote = matches!(c, '"' | '\'').then_some(c);
                        c == '>'
                    }
                })
                .next()
                .is_some_and(|tag| tag.contains("value"))
    })
}

/// 本文が無くて組みに現れなかった項目の分を数える。`value` 属性は効く（CSS の counter の指定は、
/// これらの項目の様式を解かないので読まない）。
fn pass_skipped_items(state: &mut List, item: &ElemRef, skipped: u32) {
    let mut values = Vec::new();
    if let Some((tree, ids, start)) = item.prev_window() {
        // 新しい方からさかのぼり、数え終えた項目で止める。
        for &id in ids.iter().rev() {
            let previous = tree.candidate(id, Some(start));
            if previous.tag != "li" {
                continue;
            }
            if previous.type_index <= state.last_index {
                break;
            }
            values.push(previous.attr("value").and_then(integer));
        }
    }
    if values.len() == skipped as usize {
        for value in values.into_iter().rev() {
            state.value = value.unwrap_or_else(|| state.value.saturating_add(state.step));
        }
    } else {
        state.value = state
            .value
            .saturating_add(state.step.saturating_mul(i64::from(skipped)));
    }
}

impl ListNumbers {
    /// 番号を付け終えた項目の番号。
    #[cfg(test)]
    pub(super) fn of(&self, id: ElemId) -> Option<i64> {
        self.items.get(&id).copied().flatten()
    }

    /// `chain`（根から要素まで）の中の、まだ番号の無い `li` に番号を付ける。
    /// 返り値は、外側から内側の順の `li` の番号（`counters(list-item)` の値）。
    pub(super) fn number(
        &mut self,
        ids: &[ElemId],
        elems: &[&ElemRef],
        styles: &[&ComputedStyle],
    ) -> Vec<i64> {
        let mut numbers = Vec::new();
        self.count(ids, elems, styles, |number| numbers.push(number));
        numbers
    }

    /// [`ListNumbers::number`] の、返り値を作らない形。番号を外側から順に `found` に渡す。
    pub(super) fn count(
        &mut self,
        ids: &[ElemId],
        elems: &[&ElemRef],
        styles: &[impl Borrow<ComputedStyle>],
        mut found: impl FnMut(i64),
    ) {
        let mut hidden = false;
        for (depth, ((&id, &elem), style)) in ids.iter().zip(elems).zip(styles).enumerate() {
            let style: &ComputedStyle = style.borrow();
            hidden |= style.display_none;
            if elem.tag != "li" {
                continue;
            }
            let number = match self.items.get(&id) {
                Some(&known) => known,
                None => {
                    // 一番近い一覧。無ければ親を一覧とみなす。
                    let at = elems[..depth]
                        .iter()
                        .rposition(|e| is_list(e))
                        .or_else(|| depth.checked_sub(1));
                    let number = at.and_then(|at| {
                        self.next(ids[at], elems[at], styles[at].borrow(), elem, style, hidden)
                    });
                    self.items.insert(id, number);
                    number
                }
            };
            if let Some(number) = number {
                found(number);
            }
        }
    }

    /// 一覧 `list` の次の項目 `item` の番号。隠れた項目は数えない。
    fn next(
        &mut self,
        list_id: ElemId,
        list: &ElemRef,
        list_style: &ComputedStyle,
        item: &ElemRef,
        style: &ComputedStyle,
        hidden: bool,
    ) -> Option<i64> {
        let state = self.lists.entry(list_id).or_insert_with(|| {
            let ordered = list.tag == "ol";
            let reversed = ordered && list.attr("reversed").is_some();
            let step = if reversed { -1 } else { 1 };
            let value = if let Some(reset) = list_item(&list_style.counter_reset) {
                reset
            } else if let Some(start) = list.attr("start").filter(|_| ordered).and_then(integer) {
                start - step
            } else if reversed {
                i64::from(item.type_count) + 1
            } else {
                0
            };
            List {
                value,
                step,
                last_index: 0,
            }
        });
        // 本文の無い項目は組みに現れないので、飛んだ位置の分を数える。
        let skipped = item
            .type_index
            .saturating_sub(state.last_index)
            .saturating_sub(1);
        if skipped > 0 {
            pass_skipped_items(state, item, skipped);
        }
        state.last_index = item.type_index;
        if hidden {
            return None;
        }
        let mut number = state
            .value
            .saturating_add(list_item(&style.counter_increment).unwrap_or(state.step));
        if let Some(value) = item.attr("value").and_then(integer) {
            number = value;
        }
        if let Some(set) = list_item(&style.counter_set) {
            number = set;
        }
        state.value = number;
        Some(number)
    }
}
