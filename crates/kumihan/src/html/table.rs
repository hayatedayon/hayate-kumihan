//! 章の要素の表と、根からの鎖。

use super::*;

/// 章の要素の表の行の番号。`Block` と `InlineContext` は、祖先の経路を写さずにこの番号を持つ。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct ElemId(u32);

impl ElemId {
    pub(crate) fn index(self) -> usize {
        self.0 as usize
    }

    /// 行の番号から作る（テストが、表の全部の行を順に引く）。
    #[cfg(test)]
    pub(crate) fn from_index_for_test(i: usize) -> Self {
        ElemId(i as u32)
    }
}

/// 表の 1 行。`parent` は「この要素の前に経路にあったもの」（鎖の親）で、DOM の親とは限らない。
#[derive(Debug, Clone)]
struct Row {
    elem: ElemRef,
    /// 鎖の親の行の番号（根の行は `NO_NODE`）。
    parent: u32,
    /// 根からこの行までの鎖の長さ（この行を含む）。
    len: u32,
}

impl Row {
    fn parent(&self) -> Option<ElemId> {
        (self.parent != NO_NODE).then_some(ElemId(self.parent))
    }
}

/// 1 章の要素の表。木の要素の行のほかに、閉じタグや `q`・`video` の 2 度目の要素など、
/// 経路にだけ現れる要素の行（合成の行）を持つ。行は作った順に並び、後から消えない。
#[derive(Debug, Clone, Default)]
pub struct ElemTable {
    rows: Vec<Row>,
    /// `style` の属性で名前に置き換えた `data:` の URL。名前から引く。
    pub(crate) data_urls: std::collections::HashMap<String, std::sync::Arc<str>>,
    /// 行が持つ文字列と属性の入れ物の合計（バイト）。
    heap: usize,
    /// `ruby` の中の要素の範囲。`ruby` の行の番号で引く。`::before`・`::after` のある本の組版の
    /// 読みだけが作る。
    ruby_marks: std::collections::HashMap<u32, Vec<RubyMark>>,
    /// 要素の通し番号を控える読みだけが使う。それ以外は空で、確保しない。
    numbers: Option<Box<Numbers>>,
    /// 章の `<base href>`。
    pub(crate) base: Option<Box<super::Base>>,
    /// 章の節の数の上限で、残りを読まなかった。
    pub(crate) cut_off: bool,
}

/// `ruby` の中の要素 1 つが、親文字か読みの何字目から何字目かを占めるか。
#[derive(Debug, Clone, Copy)]
pub(crate) struct RubyMark {
    pub(crate) elem: ElemId,
    /// 読みの側か。親文字の側なら `false`。
    pub(crate) rt: bool,
    pub(crate) start: usize,
    /// 閉じるまでは `usize::MAX`。
    pub(crate) end: usize,
    /// 同じ `ruby` の中で、外にある要素の数。
    pub(crate) depth: usize,
    /// `rb` だけが持つ、開いた時までにできた組の数（その `rb` が入る組の番号）。ほかは `u32::MAX`。
    pub(crate) pair: u32,
}

/// 行ごとの要素の番号（章の開きタグの順）と、いま読んでいるタグの番号。
#[derive(Debug, Clone)]
struct Numbers {
    rows: Vec<u32>,
    current: u32,
    /// 上限で、要素か属性を読み落とした。
    lost: bool,
    /// `li`、`q`、`style` 属性の `content` を見たか。読み上げの木が、生成した字を集めるかを決める。
    seen: Seen,
}

/// 章の要素のうち、生成した字の集め方を決める物。
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Seen {
    pub(crate) li: bool,
    pub(crate) q: bool,
    pub(crate) style_content: bool,
}

/// `style` 属性が `content` を指定しうるか。名前は大文字でもよく、逆斜線で逃がして書ける。
fn may_name_content(style: &str) -> bool {
    style.contains('\\')
        || style
            .as_bytes()
            .windows(7)
            .any(|w| w.eq_ignore_ascii_case(b"content"))
}

impl ElemTable {
    /// `data:` の URL を覚えて、指す名前を返す。
    pub(crate) fn name_data_url(&mut self, url: &str) -> String {
        let name = crate::data_url::name_of(url);
        if !crate::data_url::is_name(url) {
            self.data_urls
                .entry(name.clone())
                .or_insert_with(|| url.into());
        }
        name
    }

    /// 行の数の上限。タグ 1 つにつき行は高々 2 つ（本体と合成の行）なので、
    /// 章の節の数の上限（`MAX_CHAPTER_NODES`）の 2 倍に、先頭の 2 行と置き換えの分を足した大きさ。
    pub(crate) const MAX_ROWS: usize = 2 * MAX_CHAPTER_NODES + 1024;

    /// 行の文字列と属性の入れ物の合計の上限（バイト）。ふつうの要素（class・`id`・`epub:type` を
    /// 数個持つ）なら、行の数の上限（`MAX_ROWS`）のほうが先に当たる大きさ。超えたあとは、文字列が
    /// `HEAVY_ELEMENT_HEAP_BYTES` を超える要素の行は、属性を落とし、class と `id` を短くして作る。
    /// 行の数だけでは、属性の多い要素を並べた章で、行の大きさが入力の何倍にもなりうる。
    pub(crate) const MAX_HEAP_BYTES: usize = 3 << 27;

    /// 鎖の親の行。根の行には無い。
    pub(crate) fn parent(&self, id: ElemId) -> Option<ElemId> {
        self.rows[id.index()].parent()
    }

    /// 行の番号 `row` の親の行の番号。
    pub(crate) fn parent_index(&self, row: usize) -> Option<usize> {
        self.rows[row].parent().map(ElemId::index)
    }

    pub(crate) fn push(&mut self, elem: ElemRef, parent: Option<ElemId>) -> ElemId {
        self.push_within(elem, parent, Self::MAX_HEAP_BYTES)
    }

    #[cfg(test)]
    pub(crate) fn push_within_for_test(
        &mut self,
        elem: ElemRef,
        parent: Option<ElemId>,
        budget: usize,
    ) -> ElemId {
        self.push_within(elem, parent, budget)
    }

    /// `push`。文字列の合計の上限を引数で渡す（テストが小さい上限で確かめる）。
    fn push_within(&mut self, mut elem: ElemRef, parent: Option<ElemId>, budget: usize) -> ElemId {
        let mut heap = elem.heap_bytes();
        if heap > HEAVY_ELEMENT_HEAP_BYTES && self.heap + heap > budget {
            elem = elem.slimmed();
            self.mark_lost();
            heap = elem.heap_bytes();
        }
        self.heap += heap;
        let len = parent.map_or(1, |p| self.rows[p.index()].len + 1);
        let id = ElemId(self.rows.len() as u32);
        if let Some(numbers) = &mut self.numbers {
            numbers.rows.push(numbers.current);
            match elem.tag.as_str() {
                "li" => numbers.seen.li = true,
                "q" => numbers.seen.q = true,
                _ => {}
            }
            numbers.seen.style_content |= elem.style().is_some_and(may_name_content);
        }
        self.rows.push(Row {
            elem,
            parent: parent.map_or(NO_NODE, |p| p.0),
            len,
        });
        id
    }

    /// 全部の行の番号を、作った順に返す。
    pub(crate) fn rows_in_order(&self) -> impl Iterator<Item = ElemId> {
        (0..self.len()).map(|i| ElemId(i as u32))
    }

    /// ここから足す行に、要素の番号を控える。行を足す前（空の表）に呼ぶ。
    pub(super) fn keep_numbers(&mut self) {
        debug_assert!(self.rows.is_empty());
        self.numbers = Some(Box::new(Numbers {
            rows: Vec::new(),
            current: NO_NODE,
            lost: false,
            seen: Seen::default(),
        }));
    }

    /// 要素か属性を読み落としたことを控える。番号を控える読みのほかは、何もしない。
    pub(super) fn mark_lost(&mut self) {
        if let Some(numbers) = &mut self.numbers {
            numbers.lost = true;
        }
    }

    pub(super) fn keeps_numbers(&self) -> bool {
        self.numbers.is_some()
    }

    /// 上限で要素か属性を読み落としたか。番号を控える読みだけが答える。
    pub(crate) fn lost(&self) -> bool {
        self.numbers.as_deref().is_some_and(|n| n.lost)
    }

    /// 次に足す行の要素の番号。閉じタグのように要素を開かないタグは `None`。
    pub(super) fn set_number(&mut self, number: Option<usize>) {
        if let Some(numbers) = &mut self.numbers {
            numbers.current = number
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(NO_NODE);
        }
    }

    /// 行の番号 `index` の ID。`index` は、この表の `ElemId` から取った番号。
    pub(crate) fn id_at(&self, index: u32) -> ElemId {
        debug_assert!((index as usize) < self.len());
        ElemId(index)
    }

    /// 行の要素の番号。同じ要素から足した行（`img` の 2 行目など）は同じ番号を持つ。要素を開く
    /// タグから作っていない行と、番号を控えない読みの行は `None`。
    #[cfg_attr(not(test), allow(dead_code, reason = "読み上げの木が使う"))]
    pub(crate) fn number(&self, id: ElemId) -> Option<u32> {
        let number = *self.numbers.as_deref()?.rows.get(id.index())?;
        (number != NO_NODE).then_some(number)
    }

    /// 行の数の上限。テストは、小さい上限に替えて、上限に届いたあとの動きを小さい入力で確かめる。
    pub(crate) fn max_rows() -> usize {
        #[cfg(test)]
        {
            if let Some(n) = TEST_MAX_ROWS.with(|c| c.get()) {
                return n;
            }
        }
        Self::MAX_ROWS
    }

    #[cfg(test)]
    pub(crate) fn with_max_rows_for_test<R>(n: usize, f: impl FnOnce() -> R) -> R {
        TEST_MAX_ROWS.with(|c| c.set(Some(n)));
        let out = f();
        TEST_MAX_ROWS.with(|c| c.set(None));
        out
    }

    pub(crate) fn is_full(&self) -> bool {
        self.rows.len() >= Self::max_rows()
    }

    pub(crate) fn len(&self) -> usize {
        self.rows.len()
    }

    /// 根からこの行までの行の数（根の行は 1）。
    pub(crate) fn chain_len(&self, id: ElemId) -> usize {
        self.rows[id.index()].len as usize
    }

    /// 表の 1 行と、木の 1 要素の大きさ（バイト）。型の大きさのテストが読む。
    #[cfg(test)]
    pub(crate) fn row_and_tree_node_sizes_for_test() -> (usize, usize) {
        (std::mem::size_of::<Row>(), std::mem::size_of::<TreeNode>())
    }

    /// タグが `tag` の行の番号（作った順）。テストが、読んだ章の要素を取り出す。
    #[cfg(test)]
    pub(crate) fn ids_for_test(&self, tag: &str) -> Vec<ElemId> {
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, r)| r.elem.tag == tag)
            .map(|(i, _)| ElemId(i as u32))
            .collect()
    }

    /// 最初に見つかる、タグが `tag` の要素（テストが、読んだ章の要素を取り出す）。
    #[cfg(test)]
    pub(crate) fn find_for_test(&self, tag: &str) -> Option<ElemRef> {
        self.rows
            .iter()
            .map(|r| &r.elem)
            .find(|e| e.tag == tag)
            .cloned()
    }

    /// `ruby` の行の中の要素の範囲。要素の現れた順。
    pub(crate) fn ruby_marks(&self, ruby: ElemId) -> &[RubyMark] {
        self.ruby_marks.get(&ruby.0).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn set_ruby_marks(&mut self, ruby: ElemId, marks: Vec<RubyMark>) {
        if !marks.is_empty() {
            self.ruby_marks.insert(ruby.0, marks);
        }
    }

    /// 表のどれかの行の要素が `f` に当たるか。
    pub(crate) fn any(&self, f: impl Fn(&ElemRef) -> bool) -> bool {
        self.rows.iter().any(|r| f(&r.elem))
    }

    /// 作った順で `index` 番目の行の番号。文書の順に要素をたどる。
    pub(crate) fn id(&self, index: usize) -> Option<ElemId> {
        (index < self.rows.len()).then_some(ElemId(index as u32))
    }

    pub(crate) fn get(&self, id: ElemId) -> &ElemRef {
        &self.rows[id.index()].elem
    }

    /// 要素そのものの書き方で本文が隠れうる行があるか（`hidden` 属性、`template`、
    /// `style` 属性の `display`・`visibility`）。
    pub(crate) fn may_hide(&self) -> bool {
        self.rows.iter().any(|row| may_hide_element(&row.elem))
    }

    /// 木を返した後に読まないものを手放す。兄弟や子の関係の木と、`keep` に無い属性、`class`・
    /// `style`、番号とルビの控え。
    pub(crate) fn keep_only(&mut self, keep: &[&str]) {
        // 関係の木は行の属性を分け合うので、先に全部の行から外す。
        for row in &mut self.rows {
            row.elem.drop_relations();
        }
        for row in &mut self.rows {
            row.elem.keep_attrs(keep);
        }
        self.ruby_marks = Default::default();
        self.numbers = None;
        self.rows.shrink_to_fit();
    }

    /// [`Seen`]。番号を控えない読みでは、全部偽。
    pub(crate) fn seen(&self) -> Seen {
        self.numbers.as_ref().map_or_else(Seen::default, |n| n.seen)
    }

    /// タグが `tag` の、最後に作った行。
    pub(crate) fn last_with_tag(&self, tag: &str) -> Option<ElemId> {
        self.rows
            .iter()
            .rposition(|r| r.elem.tag == tag)
            .map(|i| ElemId(i as u32))
    }

    /// 行 `leaf` までの鎖。
    /// `leaf` と、鎖の親を末尾から根へ順に並べる（確保しない）。
    pub(crate) fn up(&self, leaf: ElemId) -> impl Iterator<Item = ElemId> + '_ {
        std::iter::successors(Some(leaf), |id| self.rows[id.index()].parent())
    }

    pub(crate) fn chain(&self, leaf: ElemId) -> ElemChain<'_> {
        ElemChain { table: self, leaf }
    }

    /// 表が確保する文字列と属性の入れ物のおよその大きさ（バイト）。
    #[cfg(test)]
    pub(crate) fn heap_bytes(&self) -> usize {
        self.heap
    }
}

/// `elem` が、シートの指定が無くても表示から消えうるか（`hidden`・`style` 属性か、UA の指定）。
pub(crate) fn may_hide_element(elem: &ElemRef) -> bool {
    elem.tag == "template"
        || elem.tag == "rp"
        || elem.attrs().iter().any(|(name, _)| *name == "hidden")
        || elem.style().is_some_and(|style| {
            let style = style.to_ascii_lowercase();
            ["display", "visibility", "content", "\\"]
                .iter()
                .any(|word| style.contains(word))
        })
}

#[cfg(test)]
thread_local! {
    static TEST_MAX_ROWS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// 根から `leaf` までの要素の鎖（`leaf` を含む）。
#[derive(Clone, Copy)]
pub struct ElemChain<'a> {
    table: &'a ElemTable,
    leaf: ElemId,
}

impl<'a> ElemChain<'a> {
    pub(crate) fn len(&self) -> usize {
        self.table.rows[self.leaf.index()].len as usize
    }

    /// 根から末尾へ、行の番号を並べる。
    pub(crate) fn ids(&self) -> Vec<ElemId> {
        let mut out = vec![self.leaf; self.len()];
        let mut id = self.leaf;
        for slot in out.iter_mut().rev() {
            *slot = id;
            match self.table.rows[id.index()].parent() {
                Some(p) => id = p,
                None => break,
            }
        }
        out
    }

    /// 根から末尾へ、要素を並べる。照合の関数が取る形。呼び出しごとに 1 度だけ広げる。
    pub(crate) fn refs(&self) -> Vec<&'a ElemRef> {
        let table: &'a ElemTable = self.table;
        let mut out = vec![&table.rows[self.leaf.index()].elem; self.len()];
        let mut id = self.leaf;
        for slot in out.iter_mut().rev() {
            *slot = &table.rows[id.index()].elem;
            match table.rows[id.index()].parent() {
                Some(p) => id = p,
                None => break,
            }
        }
        out
    }

    /// 末尾から根へ向かって、`f` が真になる最初の要素の行の番号。
    pub(crate) fn nearest(&self, mut f: impl FnMut(&ElemRef) -> bool) -> Option<ElemId> {
        let mut id = Some(self.leaf);
        while let Some(i) = id {
            let row = &self.table.rows[i.index()];
            if f(&row.elem) {
                return Some(i);
            }
            id = row.parent();
        }
        None
    }

    pub(crate) fn any(&self, mut f: impl FnMut(&ElemRef) -> bool) -> bool {
        let mut id = Some(self.leaf);
        while let Some(i) = id {
            let row = &self.table.rows[i.index()];
            if f(&row.elem) {
                return true;
            }
            id = row.parent();
        }
        false
    }

    pub(crate) fn root(&self) -> &'a ElemRef {
        let mut id = self.leaf;
        while let Some(p) = self.table.rows[id.index()].parent() {
            id = p;
        }
        &self.table.rows[id.index()].elem
    }

    #[cfg(test)]
    pub(crate) fn to_vec(self) -> Vec<ElemRef> {
        self.refs().into_iter().cloned().collect()
    }
}

#[cfg(test)]
mod number_tests {
    use crate::html::parse_chapter_numbered;

    /// 同じ要素から足した行は同じ番号を持ち、違う要素は違う番号を持つ。閉じタグだけの行は
    /// 番号を持たない。
    #[test]
    fn rows_of_one_element_share_its_number() {
        let parsed = parse_chapter_numbered(
            "<html><body><p class=\"a\">x<img src=\"i.png\"/><em>y<br/>z</em></p>\
             <table><tr><td>1</td><td>2</td></tr></table></td><p>w</p></body></html>",
            "c.xhtml",
        );
        let numbered: Vec<(&str, u32)> = parsed
            .elems
            .rows_in_order()
            .filter_map(|id| Some((parsed.elems.get(id).tag.as_str(), parsed.elems.number(id)?)))
            .collect();
        let mut by_number = std::collections::BTreeMap::new();
        for (tag, number) in &numbered {
            assert_eq!(
                *by_number.entry(*number).or_insert(*tag),
                *tag,
                "{numbered:?}"
            );
        }
        let tags: Vec<&str> = by_number.values().copied().collect();
        assert_eq!(
            tags,
            ["body", "p", "img", "em", "br", "table", "tr", "td", "td", "p"],
            "{numbered:?}"
        );
    }
}
