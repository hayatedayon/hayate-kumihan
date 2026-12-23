//! 開きタグに対応する閉じタグを、章を 1 度なめて表にする。開きタグごとに後ろを探し直すと、
//! 閉じていない開きタグが並ぶ章で、探す量が章の長さの何百倍にもなる。
//!
//! 表は章の長さに比例して大きくなるので、位置を `u32` で持ち、閉じるのを待つ開きタグは名前ごとに
//! `MAX_ELEMENT_DEPTH` 個までしか覚えない。

use std::collections::VecDeque;

use super::*;

/// 名前ごとのタグの表。位置の順。
pub(super) struct CloseTags {
    /// (`<` の位置、対応する閉じタグの後ろの位置)。対応が無いことを表す項目は、後ろの位置が 0。
    names: Vec<Vec<(u32, u32)>>,
}

/// 閉じていない開きタグ。
struct Open {
    /// 表の作り方が `Every` なら表の項目の番号、`Matched` なら `<` の位置。
    at: u32,
    /// 中の入れ子の深さ（自分を含む）。
    height: usize,
}

/// 表を作る途中の、名前 1 つ分。
#[derive(Default)]
struct Pending {
    entries: Vec<(u32, u32)>,
    /// 後ろから `MAX_ELEMENT_DEPTH` 個まで。あふれた開きタグは深さの上限を超えるので、対応が付かない。
    open: VecDeque<Open>,
}

/// 表に何を残すか。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Keep {
    /// 名前が一致しないタグの位置からも引く（[`CloseTags::end_after`]）。開きタグを全部と、
    /// 引いた答えを変える閉じタグを残す。
    Every,
    /// 開きタグの位置だけから引く（[`CloseTags::end_at`]）。対応の付いた組だけを残す。
    Matched,
}

/// 対応の無い項目を足す。対応の無い項目が続くと、引いた答えはどれも「無し」なので、最後の 1 つだけを持つ。
/// 呼ぶときに、表の最後の項目が閉じるのを待っていないこと。
fn push_unmatched(entries: &mut Vec<(u32, u32)>, pos: u32) {
    match entries.last_mut() {
        Some(last) if last.1 == 0 => last.0 = pos,
        _ => entries.push((pos, 0)),
    }
}

impl CloseTags {
    /// [`foreign_close_tags`] の表の番号。
    pub(super) const MATH: usize = 0;
    pub(super) const SVG: usize = 1;

    /// `src` を `rules` で区切り、`classify` が名前の番号（`count` 未満）を返すタグの対応を取る。
    /// `classify` は、番号と閉じタグかどうかを返す。自己終了の開きタグには `None` を返す。
    /// 深さが `MAX_ELEMENT_DEPTH` を超える入れ子を持つ開きタグは、対応なしにする。
    pub(super) fn scan(
        src: &str,
        rules: LexRules,
        count: usize,
        classify: impl Fn(&str) -> Option<(usize, bool)>,
    ) -> Self {
        Self::build(src, rules, count, Keep::Every, classify)
    }

    fn build(
        src: &str,
        rules: LexRules,
        count: usize,
        keep: Keep,
        classify: impl Fn(&str) -> Option<(usize, bool)>,
    ) -> Self {
        let mut names: Vec<Pending> = (0..count).map(|_| Pending::default()).collect();
        // 位置が `u32` に収まらない章では、表を空のままにする。
        let fits = u32::try_from(src.len()).is_ok();
        let mut lexer = Lexer::new(if fits { src } else { "" }, rules);
        while let Some(lexeme) = lexer.next_lexeme() {
            let Some((name, closing)) = lexer.body(&lexeme).and_then(&classify) else {
                continue;
            };
            let (start, end) = (lexeme.start as u32, lexeme.end as u32);
            let pending = &mut names[name];
            let entries = &mut pending.entries;
            if !closing {
                let at = match keep {
                    Keep::Every => {
                        entries.push((start, 0));
                        (entries.len() - 1) as u32
                    }
                    Keep::Matched => start,
                };
                pending.open.push_back(Open { at, height: 1 });
                if pending.open.len() > MAX_ELEMENT_DEPTH {
                    pending.open.pop_front();
                }
                continue;
            }
            let Some(opened) = pending.open.pop_back() else {
                if keep == Keep::Every {
                    push_unmatched(entries, start);
                }
                continue;
            };
            let matched = opened.height <= MAX_ELEMENT_DEPTH;
            if let Some(parent) = pending.open.back_mut() {
                parent.height = parent.height.max(opened.height + 1);
            }
            match keep {
                Keep::Every => {
                    let at = opened.at as usize;
                    if matched {
                        entries[at].1 = end;
                    }
                    // 開きタグが表の最後の項目なら、中に表のタグが無い組で、閉じタグを残さなくても
                    // 引いた答えは変わらない（`end_after`）。
                    if at + 1 != entries.len() {
                        push_unmatched(entries, start);
                    }
                }
                Keep::Matched if matched => entries.push((opened.at, end)),
                Keep::Matched => {}
            }
        }
        let names = names
            .into_iter()
            .map(|p| {
                let mut entries = p.entries;
                if keep == Keep::Matched {
                    entries.sort_unstable();
                }
                entries
            })
            .collect();
        CloseTags { names }
    }

    /// `pos`（タグの `<`）以降で最初の名前 `name` のタグが開きタグなら、対応する閉じタグの後ろの位置。
    /// [`CloseTags::scan`] で作った表だけで使う。
    pub(super) fn end_after(&self, name: usize, pos: usize) -> Option<usize> {
        let entries = &self.names[name];
        let at = entries.partition_point(|&(start, _)| (start as usize) < pos);
        let &(start, end) = entries.get(at)?;
        // `pos` が、中に表のタグが無い組の中にあるなら、次の `name` のタグは、省いた閉じタグ。
        if at > 0 {
            let before = entries[at - 1].1;
            if before as usize > pos && start >= before {
                return None;
            }
        }
        (end > 0).then_some(end as usize)
    }

    /// `pos` が名前 `name` の開きタグの `<` で、対応があれば、閉じタグの後ろの位置。
    pub(super) fn end_at(&self, name: usize, pos: usize) -> Option<usize> {
        let entries = &self.names[name];
        let at = entries
            .binary_search_by_key(&pos, |&(start, _)| start as usize)
            .ok()?;
        let end = entries[at].1;
        (end > 0).then_some(end as usize)
    }
}

/// 本文の `math`・`svg` の対応。接頭辞は見ない（`m:math` も `math`）。
/// 引くのはこの 2 つの開きタグの位置だけ（[`CloseTags::end_at`]）。
pub(super) fn foreign_close_tags(src: &str) -> CloseTags {
    CloseTags::build(src, BODY, 2, Keep::Matched, |tag| {
        let closing = tag.starts_with('/');
        if !closing && tag.ends_with('/') {
            return None;
        }
        let local = local_name_slice(tag);
        [("math", CloseTags::MATH), ("svg", CloseTags::SVG)]
            .into_iter()
            .find(|(name, _)| local.eq_ignore_ascii_case(name))
            .map(|(_, id)| (id, closing))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 名前 `a`（番号 0）の表。`x:a` は表に載せず、引く位置にだけ使う。
    fn every(src: &str) -> CloseTags {
        CloseTags::scan(src, INERT, 1, |tag| {
            let closing = tag.starts_with('/');
            if !closing && tag.ends_with('/') {
                return None;
            }
            (qname_slice(tag) == "a").then_some((0, closing))
        })
    }

    /// `src` の中の `mark` の位置から引いた、閉じタグまでの文字。
    fn from<'a>(src: &'a str, table: &CloseTags, mark: &str) -> Option<&'a str> {
        let pos = src.find(mark).expect("the mark is in the source");
        table.end_after(0, pos).map(|end| &src[pos..end])
    }

    #[test]
    fn a_tag_of_another_name_finds_the_next_element() {
        let src = "<x:a 1><a>p</a><x:a 2></a><x:a 3><a>q</a>";
        let table = every(src);
        assert_eq!(from(src, &table, "<x:a 1>"), Some("<x:a 1><a>p</a>"));
        // 次の `a` のタグが閉じタグなら、対応は無い。
        assert_eq!(from(src, &table, "<x:a 2>"), None);
        assert_eq!(from(src, &table, "<x:a 3>"), Some("<x:a 3><a>q</a>"));
        // 対応の無い閉じタグは最後の 1 つだけを持つ。その手前から引いても、対応は無い。
        let src = "</a></a><x:a 1></a><a>q</a>";
        assert_eq!(from(src, &every(src), "<x:a 1>"), None);
    }

    #[test]
    fn a_tag_inside_an_element_stops_at_its_close_tag() {
        // 中に `a` の無い組は、閉じタグを表に残さない。
        let src = "<a><x:a 1></a><a>p</a>";
        let table = every(src);
        assert_eq!(from(src, &table, "<x:a 1>"), None);
        // 中に `a` がある組。
        let src = "<a><x:a 1><a>p</a><x:a 2></a><a>q</a>";
        let table = every(src);
        assert_eq!(from(src, &table, "<x:a 1>"), Some("<x:a 1><a>p</a>"));
        assert_eq!(from(src, &table, "<x:a 2>"), None);
    }

    #[test]
    fn elements_nested_past_the_limit_have_no_match() {
        for depth in [
            MAX_ELEMENT_DEPTH,
            MAX_ELEMENT_DEPTH + 1,
            MAX_ELEMENT_DEPTH + 3,
        ] {
            let src = format!("{}{}<a>x</a>", "<a>".repeat(depth), "</a>".repeat(depth));
            let every = every(&src);
            let matched = foreign_close_tags(&src.replace("a>", "svg>"));
            let over = depth - MAX_ELEMENT_DEPTH.min(depth);
            for nth in 0..depth {
                let pos = nth * "<a>".len();
                assert_eq!(
                    every.end_after(0, pos).is_some(),
                    nth >= over,
                    "{depth} {nth}"
                );
                let pos = nth * "<svg>".len();
                assert_eq!(
                    matched.end_at(CloseTags::SVG, pos).is_some(),
                    nth >= over,
                    "{depth} {nth}"
                );
            }
            // 後ろの組の対応は、前の深い入れ子に左右されない。
            assert_eq!(every.end_after(0, src.len() - 8), Some(src.len()));
        }
    }

    #[test]
    fn foreign_matches_are_found_only_at_their_own_open_tag() {
        let src = "<svg><m:math></math></svg><svg><svg/></svg><svg>";
        let table = foreign_close_tags(src);
        let at = |name, mark: &str| table.end_at(name, src.find(mark).expect("mark"));
        assert_eq!(
            at(CloseTags::SVG, "<svg><m"),
            Some("<svg><m:math></math></svg>".len())
        );
        assert_eq!(
            at(CloseTags::MATH, "<m:math"),
            Some("<svg><m:math></math>".len())
        );
        assert_eq!(
            at(CloseTags::SVG, "<svg><svg/>"),
            Some(src.len() - "<svg>".len())
        );
        assert_eq!(at(CloseTags::SVG, "<svg/>"), None);
        assert_eq!(
            table.end_at(CloseTags::SVG, src.len() - "<svg>".len()),
            None
        );
    }

    /// 表の大きさ。閉じないタグや、対応の無いタグを並べても、項目は増えない。
    #[test]
    fn the_table_does_not_grow_with_tags_that_cannot_match() {
        let len = |table: &CloseTags, name: usize| table.names[name].len();
        let open = foreign_close_tags(&"<svg>".repeat(10_000));
        assert_eq!(len(&open, CloseTags::SVG), 0);
        let close = foreign_close_tags(&"</svg>".repeat(10_000));
        assert_eq!(len(&close, CloseTags::SVG), 0);
        let pairs = foreign_close_tags(&"<svg></svg>".repeat(10_000));
        assert_eq!(len(&pairs, CloseTags::SVG), 10_000);
        assert_eq!(len(&every(&"</a>".repeat(10_000)), 0), 1);
        assert_eq!(len(&every(&"<a></a>".repeat(10_000)), 0), 10_000);
    }
}
