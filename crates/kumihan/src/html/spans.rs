//! 開きタグに対応する閉じタグを、章を 1 度なめて表にする。開きタグごとに後ろを探し直すと、
//! 閉じていない開きタグが並ぶ章で、探す量が章の長さの何百倍にもなる。
//!
//! 表は章の長さに比例して大きくなるので、位置を `u32` で持ち、閉じるのを待つ開きタグは名前ごとに
//! `MAX_ELEMENT_DEPTH` 個までしか覚えない。

use std::collections::VecDeque;

use super::*;

/// 名前が一致しないタグの位置からも引く表（下ごしらえ）。
pub(super) struct NextTags {
    names: Vec<NextName>,
}

/// [`NextTags`] の、名前 1 つ分。
#[derive(Default)]
struct NextName {
    /// 開きタグの (`<` の位置、対応する閉じタグの後ろの位置)。対応が無ければ、後ろの位置は 0。位置の順。
    opens: Vec<(u32, u32)>,
    /// 開きタグの間（先頭の開きタグの前を含む）に閉じタグがあれば、その中で最後の `<` の位置。位置の順。
    closes: Vec<u32>,
}

/// 本文の `math`・`svg` の対応。開きタグの位置だけから引くので、対応の付いた組だけを持つ。
pub(super) struct CloseTags {
    /// (`<` の位置、対応する閉じタグの後ろの位置)。位置の順。
    names: [Vec<(u32, u32)>; 2],
}

/// 閉じていない開きタグを、後ろから `MAX_ELEMENT_DEPTH` 個まで持つ。あふれた開きタグは深さの上限を
/// 超えるので、対応が付かない。
#[derive(Default)]
struct OpenTags {
    /// (呼ぶ側が開きタグを見分ける値、中の入れ子の深さ（自分を含む）)。
    open: VecDeque<(u32, usize)>,
}

impl OpenTags {
    fn push(&mut self, key: u32) {
        self.open.push_back((key, 1));
        if self.open.len() > MAX_ELEMENT_DEPTH {
            self.open.pop_front();
        }
    }

    /// 閉じタグ 1 つ。対応の付いた開きタグの `key`。対応する開きタグが無いか、入れ子が深さの上限を
    /// 超えるときは `None`。
    fn close(&mut self) -> Option<u32> {
        let (key, height) = self.open.pop_back()?;
        if let Some(parent) = self.open.back_mut() {
            parent.1 = parent.1.max(height + 1);
        }
        (height <= MAX_ELEMENT_DEPTH).then_some(key)
    }
}

/// 位置が `u32` に収まる長さなら `src`。収まらない章は読まず、表は空になる。
fn indexable(src: &str, len: usize) -> &str {
    if u32::try_from(len).is_ok() {
        src
    } else {
        ""
    }
}

/// `src` を `rules` で区切り、`classify` が値を返すタグごとに、その値とタグの位置を渡す。
fn for_each_tag(
    src: &str,
    rules: LexRules,
    classify: impl Fn(&str) -> Option<(usize, bool)>,
    mut each: impl FnMut(usize, bool, u32, u32),
) {
    let mut lexer = Lexer::new(indexable(src, src.len()), rules);
    while let Some(lexeme) = lexer.next_lexeme() {
        if let Some((name, closing)) = lexer.body(&lexeme).and_then(&classify) {
            each(name, closing, lexeme.start as u32, lexeme.end as u32);
        }
    }
}

impl NextTags {
    /// `src` を `rules` で区切り、`classify` が名前の番号（`count` 未満）を返すタグの対応を取る。
    /// `classify` は、番号と閉じタグかどうかを返す。自己終了の開きタグには `None` を返す。
    /// 深さが `MAX_ELEMENT_DEPTH` を超える入れ子を持つ開きタグは、対応なしにする。
    pub(super) fn scan(
        src: &str,
        rules: LexRules,
        count: usize,
        classify: impl Fn(&str) -> Option<(usize, bool)>,
    ) -> Self {
        let mut names: Vec<NextName> = (0..count).map(|_| NextName::default()).collect();
        let mut open: Vec<OpenTags> = (0..count).map(|_| OpenTags::default()).collect();
        // 直前の開きタグより後ろで、最後の閉じタグ。
        let mut close = vec![None; count];
        for_each_tag(src, rules, classify, |name, closing, start, end| {
            let tags = &mut names[name];
            if closing {
                close[name] = Some(start);
                if let Some(at) = open[name].close() {
                    tags.opens[at as usize].1 = end;
                }
            } else {
                tags.closes.extend(close[name].take());
                open[name].push(tags.opens.len() as u32);
                tags.opens.push((start, 0));
            }
        });
        NextTags { names }
    }

    /// `pos`（タグの `<`）以降で最初の名前 `name` のタグが開きタグなら、対応する閉じタグの後ろの位置。
    pub(super) fn end_after(&self, name: usize, pos: usize) -> Option<usize> {
        let tags = &self.names[name];
        let at = tags
            .opens
            .partition_point(|&(start, _)| (start as usize) < pos);
        let &(start, end) = tags.opens.get(at)?;
        // `pos` から次の開きタグまでに閉じタグがあれば、次の `name` のタグは閉じタグ。
        let close = tags.closes.partition_point(|&close| (close as usize) < pos);
        if tags.closes.get(close).is_some_and(|&close| close < start) {
            return None;
        }
        (end > 0).then_some(end as usize)
    }
}

impl CloseTags {
    /// [`foreign_close_tags`] の表の番号。
    pub(super) const MATH: usize = 0;
    pub(super) const SVG: usize = 1;

    /// `pos` が名前 `name` の開きタグの `<` で、対応があれば、閉じタグの後ろの位置。
    pub(super) fn end_at(&self, name: usize, pos: usize) -> Option<usize> {
        let entries = &self.names[name];
        let at = entries
            .binary_search_by_key(&pos, |&(start, _)| start as usize)
            .ok()?;
        Some(entries[at].1 as usize)
    }
}

/// 本文の `math`・`svg` の対応。接頭辞は見ない（`m:math` も `math`）。
/// 深さが `MAX_ELEMENT_DEPTH` を超える入れ子を持つ開きタグは、対応なしにする。
pub(super) fn foreign_close_tags(src: &str) -> CloseTags {
    let classify = |tag: &str| {
        let closing = tag.starts_with('/');
        if !closing && tag.ends_with('/') {
            return None;
        }
        let local = local_name_slice(tag);
        [("math", CloseTags::MATH), ("svg", CloseTags::SVG)]
            .into_iter()
            .find(|(name, _)| local.eq_ignore_ascii_case(name))
            .map(|(_, id)| (id, closing))
    };
    let mut names: [Vec<(u32, u32)>; 2] = Default::default();
    let mut open: [OpenTags; 2] = Default::default();
    for_each_tag(src, BODY, classify, |name, closing, start, end| {
        if !closing {
            open[name].push(start);
        } else if let Some(start) = open[name].close() {
            names[name].push((start, end));
        }
    });
    for entries in &mut names {
        entries.sort_unstable();
    }
    CloseTags { names }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 名前 `a`（番号 0）の表。`x:a` は表に載せず、引く位置にだけ使う。
    fn every(src: &str) -> NextTags {
        NextTags::scan(src, INERT, 1, |tag| {
            let closing = tag.starts_with('/');
            if !closing && tag.ends_with('/') {
                return None;
            }
            (qname_slice(tag) == "a").then_some((0, closing))
        })
    }

    /// `src` の中の `mark` の位置から引いた、閉じタグまでの文字。
    fn from<'a>(src: &'a str, table: &NextTags, mark: &str) -> Option<&'a str> {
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
        // 開きタグより前の閉じタグより手前から引いても、対応は無い。
        let src = "</a></a><x:a 1></a><a>q</a>";
        assert_eq!(from(src, &every(src), "<x:a 1>"), None);
    }

    #[test]
    fn a_tag_inside_an_element_stops_at_its_close_tag() {
        // 中に `a` の無い組。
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

    /// 表の大きさ。`math`・`svg` の表は対応の付いた組だけを持つ。下ごしらえの表は開きタグを持ち、
    /// 閉じタグは開きタグの前の 1 つだけを持つ。
    #[test]
    fn the_tables_hold_only_what_they_are_asked_for() {
        let len = |table: &CloseTags| table.names[CloseTags::SVG].len();
        assert_eq!(len(&foreign_close_tags(&"<svg>".repeat(10_000))), 0);
        assert_eq!(len(&foreign_close_tags(&"</svg>".repeat(10_000))), 0);
        assert_eq!(
            len(&foreign_close_tags(&"<svg></svg>".repeat(10_000))),
            10_000
        );
        let sizes = |src: String| {
            let table = every(&src);
            (table.names[0].opens.len(), table.names[0].closes.len())
        };
        assert_eq!(sizes("</a>".repeat(10_000)), (0, 0));
        assert_eq!(sizes("<a>".repeat(10_000)), (10_000, 0));
        assert_eq!(sizes("<a></a>".repeat(10_000)), (10_000, 9_999));
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn a_chapter_too_long_for_the_positions_is_not_read() {
        let limit = u32::MAX as usize;
        assert_eq!(indexable("<a></a>", limit), "<a></a>");
        assert_eq!(indexable("<a></a>", limit + 1), "");
    }
}
