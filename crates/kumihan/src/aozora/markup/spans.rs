//! 1 行を組み立てる道具。指示や注記の数が多い行でも、行の長さに比例する時間で済むようにする。

use std::cell::OnceCell;
use std::collections::{BTreeMap, HashMap};

use super::{kind_of, named_targets, Kind, Style};

/// 指す字を、行の終わりからこの数の位置までは索引を使わずに探す。ふつうの本の指示は直前の字を指す。
const NEAR: usize = 64;
/// 包み始める位置が `html` の終わりからこのバイト数までなら、その場で差し込む。
/// 後ろを動かす量がこれより多くならないので、何度包んでも行の長さに比例する時間で済む。
const INSERT_NEAR: usize = 256;

/// ここまでに書いた文字。マークアップとただの文字を足並みをそろえて持ち、
/// 書き終えた範囲をまだ包めるようにする。
///
/// 包む要素は、書いたばかりの文字を包むなら `html` に差し込む。それより前から包むと後ろをすべて
/// 動かすことになるので、「どの文字の前と後ろに置くか」で持ち、[`into_html`](Self::into_html) で
/// まとめて並べる。
pub(super) struct Builder<'a> {
    /// 読んでいる行。指示が名指しする字の索引を作るときに読み直す。
    line: &'a [char],
    /// 文字と、文字ではないマークアップと、差し込んだ要素。
    html: String,
    plain: Vec<char>,
    /// 文字 i が `html` で始まる位置と終わる位置 (バイト)。
    starts: Vec<usize>,
    ends: Vec<usize>,
    /// まとめて並べる開くタグ (文字 i, タグ)。同じ文字なら、あとから足したものが外になる。
    opens: Vec<(usize, String)>,
    /// まとめて並べる閉じるタグ (文字 i, タグ)。同じ文字なら、あとから足したものが外になる。
    closes: Vec<(usize, String)>,
    /// まとめて並べるタグがある、いちばん後ろの文字。これより前から包むときは差し込まない
    /// (差し込んだ要素は、先に包んだ要素の内側になってしまう)。
    deferred_to: Option<usize>,
    /// ルビの親文字の範囲 (始まりと終わり)。重なるものは 1 つにまとめる。
    /// 範囲を調べるのは名指しのルビだけなので、調べるまでは `new_ruby` に置く。
    ruby: BTreeMap<usize, usize>,
    new_ruby: Vec<(usize, usize)>,
    /// 前にルビの親文字の始まりを調べたときの、文字の数と、末尾の同じ種類の並びの始まり。
    run: (usize, usize),
    index: Option<Box<TargetIndex>>,
    /// [`NEAR`] と [`INSERT_NEAR`]。テストは小さくして、遠い側の道を短い行で通す。
    near: usize,
    insert_near: usize,
    /// 見えるものを何か書いたか
    filled: bool,
}

impl<'a> Builder<'a> {
    pub(super) fn new(line: &'a [char]) -> Self {
        let bytes = utf8_len(line);
        Builder {
            line,
            // 伸ばし直さないように、行の字のバイト数で先に取る (本文の字は、行の字より多くならない
            // ことが多い)。組版まで持つので、字数の 3 倍のように余らせない。
            html: String::with_capacity(bytes),
            plain: Vec::with_capacity(line.len()),
            starts: Vec::with_capacity(line.len()),
            ends: Vec::with_capacity(line.len()),
            opens: Vec::new(),
            closes: Vec::new(),
            deferred_to: None,
            ruby: BTreeMap::new(),
            new_ruby: Vec::new(),
            run: (0, 0),
            index: None,
            near: NEAR,
            insert_near: INSERT_NEAR,
            filled: false,
        }
    }

    /// 書いた文字の数。
    pub(super) fn len(&self) -> usize {
        self.plain.len()
    }

    pub(super) fn filled(&self) -> bool {
        self.filled
    }

    pub(super) fn plain_text(&self) -> String {
        let mut text = String::with_capacity(utf8_len(&self.plain));
        text.extend(&self.plain);
        text
    }

    /// 作品の文字を 1 つ足す。
    #[inline]
    pub(super) fn text(&mut self, ch: char) {
        self.filled = self.filled || !(ch.is_whitespace() || ch == '\u{3000}');
        self.starts.push(self.html.len());
        self.plain.push(ch);
        match ch {
            '&' => self.html.push_str("&amp;"),
            '<' => self.html.push_str("&lt;"),
            '>' => self.html.push_str("&gt;"),
            _ => self.html.push(ch),
        }
        self.ends.push(self.html.len());
    }

    /// 文字ではないマークアップを足す。
    pub(super) fn raw(&mut self, html: &str) {
        self.html.push_str(html);
    }

    /// 文字の代わりになるマークアップを足す。符号化の外の文字か改行。ただの文字には入らない
    /// (注記の対象にはできない) が、これがあれば行は空ではない。
    pub(super) fn content(&mut self, html: &str) {
        self.filled = true;
        self.html.push_str(html);
    }

    /// Where the base of a ruby annotation starts when the text did not say.
    /// It is the run of characters of the same kind at the end of the line:
    /// `その日本語《にほんご》` annotates `日本語`, not `その日本語`.
    pub(super) fn ruby_base_start(&mut self) -> usize {
        let Some(&last) = self.plain.last() else {
            return 0;
        };
        let kind = kind_of(last);
        if kind == Kind::Other {
            return self.plain.len() - 1;
        }
        // 前に調べた所まで戻ったら、その先は読み直さずに前の答えを使う。
        let (seen, seen_start) = self.run;
        let mut from = self.plain.len();
        while from > seen && kind_of(self.plain[from - 1]) == kind {
            from -= 1;
        }
        if from == seen && seen > 0 && kind_of(self.plain[seen - 1]) == kind {
            from = seen_start;
        }
        self.run = (self.plain.len(), from);
        from
    }

    /// 文字 `from..to` を要素で包む。
    ///
    /// それらの文字がすでに持つマークアップは、その内側に残る。同じ範囲のルビと傍点は、
    /// 片方の中にもう片方が入った 1 組にしなければならない。交差した 2 組は、
    /// ブラウザがどちらの指示も求めていない形に直してしまう。
    pub(super) fn wrap(&mut self, from: usize, to: usize, open: &str, close: &str) {
        if from >= to || to > self.plain.len() {
            return;
        }
        let start = self.starts[from];
        if self.html.len() - start <= self.insert_near
            && self.deferred_to.is_none_or(|at| at < from)
        {
            self.insert(from, to, open, close);
        } else {
            self.deferred_to = self.deferred_to.max(Some(to - 1));
            self.opens.push((from, open.to_string()));
            self.closes.push((to - 1, close.to_string()));
        }
    }

    /// [`wrap`](Self::wrap) で、ルビの要素を置く。親文字の範囲を控える。
    pub(super) fn wrap_ruby(&mut self, from: usize, to: usize, open: &str, close: &str) {
        if from < to && to <= self.plain.len() {
            self.new_ruby.push((from, to));
            self.wrap(from, to, open, close);
        }
    }

    fn insert(&mut self, from: usize, to: usize, open: &str, close: &str) {
        let (opened, closed) = (open.len(), close.len());
        let start = self.starts[from];
        let end = self.ends[to - 1];
        self.html.insert_str(end, close);
        self.html.insert_str(start, open);
        for position in &mut self.starts[from + 1..to] {
            *position += opened;
        }
        for position in &mut self.starts[to..] {
            *position += opened + closed;
        }
        for position in &mut self.ends[from..to - 1] {
            *position += opened;
        }
        for position in &mut self.ends[to - 1..] {
            *position += opened + closed;
        }
    }

    fn add_ruby(&mut self, mut from: usize, mut to: usize) {
        while let Some((&start, &end)) = self.ruby.range(..to).next_back() {
            if end <= from {
                break;
            }
            from = from.min(start);
            to = to.max(end);
            self.ruby.remove(&start);
        }
        self.ruby.insert(from, to);
    }

    /// 文字 `from..to` が、すでにルビの親文字に含まれる (範囲がルビを含む・ルビの中にある) か。
    pub(super) fn is_in_ruby(&mut self, from: usize, to: usize) -> bool {
        for (start, end) in std::mem::take(&mut self.new_ruby) {
            self.add_ruby(start, end);
        }
        self.ruby
            .range(..to)
            .next_back()
            .is_some_and(|(_, &end)| end > from)
    }

    /// 書いたものの中の、`target` の最後の出現の範囲。
    pub(super) fn find_last(&mut self, target: &str) -> Option<(usize, usize)> {
        let needle: Vec<char> = target.chars().collect();
        if needle.is_empty() || needle.len() > self.plain.len() {
            return None;
        }
        let last = self.plain.len() - needle.len();
        let near = last.saturating_sub(self.near);
        let plain = &self.plain;
        let is_at = |from: &usize| plain[*from..*from + needle.len()] == needle[..];
        if let Some(from) = (near..=last).rev().find(is_at) {
            return Some((from, from + needle.len()));
        }
        if near == 0 {
            return None;
        }
        let line = self.line;
        let index = self
            .index
            .get_or_insert_with(|| Box::new(TargetIndex::new(named_targets(line))));
        // `target` は行の指示が名指しした字で、索引は同じ取り出し方 (`named_target`) で作る。
        let end = index.last_end(&self.plain, &needle);
        debug_assert!(end.is_some(), "索引に無い字: {target}");
        match end {
            Some(end) => end.map(|end| (end - needle.len(), end)),
            None => (0..near)
                .rev()
                .find(is_at)
                .map(|from| (from, from + needle.len())),
        }
    }

    /// 書いたものの中の、`target` の最後の出現を包む。
    pub(super) fn wrap_last(&mut self, target: &str, open: &str, close: &str) {
        if let Some((from, to)) = self.find_last(target) {
            self.wrap(from, to, open, close);
        }
    }

    /// 包む要素を並べた、行の XHTML。
    pub(super) fn into_html(mut self) -> String {
        if self.opens.is_empty() {
            return self.html;
        }
        // 安定な並べ替えなので、開くタグは逆順にしてから並べると、あとから足したものが先になる。
        self.opens.reverse();
        self.opens.sort_by_key(|&(at, _)| at);
        self.closes.sort_by_key(|&(at, _)| at);
        let added: usize = self
            .opens
            .iter()
            .chain(&self.closes)
            .map(|(_, tag)| tag.len())
            .sum();
        let mut out = String::with_capacity(self.html.len() + added);
        let mut done = 0;
        let mut opens = self.opens.iter().peekable();
        let mut closes = self.closes.iter().peekable();
        // 開くタグの文字は閉じるタグの文字より後ろにならないので、位置の順に 2 つを合わせる。
        loop {
            let open_at = opens.peek().map(|(at, _)| self.starts[*at]);
            let close_at = closes.peek().map(|(at, _)| self.ends[*at]);
            let (at, tag) = match (open_at, close_at) {
                (Some(open), Some(close)) if open < close => (open, opens.next()),
                (_, Some(close)) => (close, closes.next()),
                (Some(open), None) => (open, opens.next()),
                (None, None) => break,
            };
            out.push_str(&self.html[done..at]);
            done = at;
            if let Some((_, tag)) = tag {
                out.push_str(tag);
            }
        }
        out.push_str(&self.html[done..]);
        out
    }
}

/// 指示が名指しする字を、書いた文字の中から探すための索引 (Aho-Corasick 法)。
///
/// 文字を足すたびに、その位置で終わる最も長い名指しの節点に「ここで終わった」と書く。
/// ある字の最後の出現は、失敗のリンクの木でその節点の下にある値の最大なので、
/// 木を一列に並べて区間の最大を引く。
struct TargetIndex {
    /// (節点, 次の字) から子の節点。節点ごとに表を持つと、節点が多いときにメモリを使う。
    children: HashMap<(usize, char), usize>,
    fail: Vec<usize>,
    /// 失敗のリンクの木を行きがけ順に並べたときの、節点の部分木の範囲。
    range: Vec<(usize, usize)>,
    /// 区間の最大を引く木。葉は並べた順で、値は出現が終わる位置 (無ければ 0)。
    max: Vec<usize>,
    state: usize,
    fed: usize,
}

impl TargetIndex {
    fn new(targets: impl Iterator<Item = String>) -> Self {
        let mut children: HashMap<(usize, char), usize> = HashMap::new();
        // 深さごとの枝 (親, 字, 子)。浅い順にたどれば、失敗のリンクの先は先に決まっている。
        let mut levels: Vec<Vec<(usize, char, usize)>> = Vec::new();
        for target in targets {
            let mut node = 0;
            for (depth, ch) in target.chars().enumerate() {
                let fresh = children.len() + 1;
                let child = *children.entry((node, ch)).or_insert(fresh);
                if child == fresh {
                    if levels.len() == depth {
                        levels.push(Vec::new());
                    }
                    levels[depth].push((node, ch, child));
                }
                node = child;
            }
        }
        let count = children.len() + 1;
        let mut fail = vec![0; count];
        let mut order = Vec::with_capacity(count);
        order.push(0);
        for &(node, ch, child) in levels.iter().flatten() {
            if node != 0 {
                let mut back = fail[node];
                while back != 0 && !children.contains_key(&(back, ch)) {
                    back = fail[back];
                }
                fail[child] = children.get(&(back, ch)).copied().unwrap_or(0);
            }
            order.push(child);
        }
        // 部分木の大きさを下から数え、親の範囲を子に順に分ける。
        let mut size = vec![1; count];
        for &node in order.iter().skip(1).rev() {
            size[fail[node]] += size[node];
        }
        let mut range = vec![(0, count); count];
        let mut next = vec![1; count];
        for &node in order.iter().skip(1) {
            let parent = fail[node];
            let first = next[parent];
            next[parent] += size[node];
            next[node] = first + 1;
            range[node] = (first, first + size[node]);
        }
        TargetIndex {
            children,
            fail,
            range,
            max: vec![0; count * 2],
            state: 0,
            fed: 0,
        }
    }

    /// `plain` の中の `needle` の最後の出現が終わる位置。`needle` が索引に無ければ外側が `None`。
    /// `plain` は、前に渡したものの後ろに文字を足したものにする。
    fn last_end(&mut self, plain: &[char], needle: &[char]) -> Option<Option<usize>> {
        let mut node = 0;
        for ch in needle {
            node = *self.children.get(&(node, *ch))?;
        }
        while self.fed < plain.len() {
            let ch = plain[self.fed];
            while self.state != 0 && !self.children.contains_key(&(self.state, ch)) {
                self.state = self.fail[self.state];
            }
            self.state = self.children.get(&(self.state, ch)).copied().unwrap_or(0);
            self.fed += 1;
            let mut at = self.range[self.state].0 + self.fail.len();
            while at > 0 {
                self.max[at] = self.fed;
                at /= 2;
            }
        }
        let (mut from, mut to) = self.range[node];
        from += self.fail.len();
        to += self.fail.len();
        let mut end = 0;
        while from < to {
            if from % 2 == 1 {
                end = end.max(self.max[from]);
                from += 1;
            }
            if to % 2 == 1 {
                to -= 1;
                end = end.max(self.max[to]);
            }
            from /= 2;
            to /= 2;
        }
        Some((end > 0).then_some(end))
    }
}

/// 行の途中で開いて、まだ閉じていない範囲。開いた順に持ち、閉じる指示は同じ種類の最後のものを引く。
#[derive(Default)]
pub(super) struct OpenRanges {
    opened: Vec<Option<(Style, usize)>>,
    /// `opened` の先頭のうち、前の行から引き継いだものの数。
    carried: usize,
    /// 種類ごとの、`opened` の中の位置。種類は数十しかない。
    by_kind: Vec<(Style, Vec<usize>)>,
}

impl OpenRanges {
    pub(super) fn push(&mut self, style: Style, from: usize) {
        let at = self.opened.len();
        match self.of_kind(style) {
            Some(places) => places.push(at),
            None => self.by_kind.push((style.kind(), vec![at])),
        }
        self.opened.push(Some((style, from)));
    }

    fn of_kind(&mut self, style: Style) -> Option<&mut Vec<usize>> {
        self.by_kind
            .iter_mut()
            .find(|(kind, _)| *kind == style.kind())
            .map(|(_, places)| places)
    }

    /// ここまでに足したものは、前の行から引き継いだもの。
    pub(super) fn end_carried(&mut self) {
        self.carried = self.opened.len();
    }

    /// `style` が閉じる範囲が、この行で開いたものか。
    pub(super) fn opened_in_line(&self, style: Style) -> bool {
        self.by_kind
            .iter()
            .find(|(kind, _)| *kind == style.kind())
            .and_then(|(_, places)| places.last())
            .is_some_and(|&at| at >= self.carried)
    }

    /// `style` が閉じる範囲を取り除いて、始まりの文字を返す。
    pub(super) fn close(&mut self, style: Style) -> Option<usize> {
        let at = self.of_kind(style)?.pop()?;
        self.opened[at].take().map(|(_, from)| from)
    }

    /// まだ閉じていないものを開いた順に並べ、そのうち引き継いだものの数を添える。
    pub(super) fn into_vec(self) -> (Vec<(Style, usize)>, usize) {
        let carried = self.opened[..self.carried].iter().flatten().count();
        (self.opened.into_iter().flatten().collect(), carried)
    }
}

/// これより短い字の中は、索引を作らずに探す。
const SHORT_TEXT: usize = 1024;
/// 索引を作る前にじかに探してよい量は、字のバイト数のこの倍 × (バイト数の 2 の対数)²。
/// 索引を作る手間は 1 回の探し (字を端まで読む) の数千から数万回分なので、それだけ探してから作れば、
/// 全体の時間は、じかに探し続けた場合の数倍を超えない。
const SEARCHES_PER_SQUARED_LOG: u64 = 64;

/// 1 つの字の中を何度も探すときの索引 (接尾辞配列)。長い行を指す指示が多くても、そのたびに行を読み直さない。
pub(super) struct Substrings {
    /// じかに探して読んだバイト数の合計。
    scanned: u64,
    /// [`SEARCHES_PER_SQUARED_LOG`]。テストは小さくして、索引を使う道を通す。
    factor: u64,
    index: OnceCell<(Vec<char>, Vec<usize>)>,
}

impl Default for Substrings {
    fn default() -> Self {
        Substrings {
            scanned: 0,
            factor: SEARCHES_PER_SQUARED_LOG,
            index: OnceCell::new(),
        }
    }
}

impl Substrings {
    /// `text.contains(target)` と同じ。`default` を作り直すまで、`text` は変えない。
    pub(super) fn contains(&mut self, text: &str, target: &str) -> bool {
        if text.len() <= SHORT_TEXT {
            return text.contains(target);
        }
        let log = u64::from(text.len().ilog2());
        let budget = (text.len() as u64).saturating_mul(self.factor * log * log);
        if self.index.get().is_none() && self.scanned <= budget {
            let found = text.find(target);
            // 見つかれば、そこまでしか読んでいない。
            self.scanned += found.map_or(text.len(), |at| at + target.len()) as u64;
            return found.is_some();
        }
        let (chars, order) = self.index.get_or_init(|| suffix_array(text));
        let needle: Vec<char> = target.chars().collect();
        let at = order.partition_point(|&from| chars[from..] < needle[..]);
        order
            .get(at)
            .is_some_and(|&from| chars[from..].starts_with(&needle))
    }
}

/// 字と、その接尾辞の始まりを辞書の順に並べたもの。
fn suffix_array(text: &str) -> (Vec<char>, Vec<usize>) {
    let chars: Vec<char> = text.chars().collect();
    let count = chars.len();
    let mut rank: Vec<usize> = chars.iter().map(|&c| c as usize + 1).collect();
    let mut order: Vec<usize> = (0..count).collect();
    let mut width = 1;
    // 先頭の `width` 字の順位から、`width * 2` 字の順位を作る。
    loop {
        let key = |i: usize| (rank[i], rank.get(i + width).copied().unwrap_or(0));
        order.sort_unstable_by_key(|&i| key(i));
        let mut next = vec![0; count];
        let mut current = 0;
        let mut previous = None;
        for &i in &order {
            if previous != Some(key(i)) {
                previous = Some(key(i));
                current += 1;
            }
            next[i] = current;
        }
        rank = next;
        if current >= count {
            return (chars, order);
        }
        width *= 2;
    }
}

/// `chars` を UTF-8 で書いたときのバイト数。
fn utf8_len(chars: &[char]) -> usize {
    chars.iter().map(|c| c.len_utf8()).sum()
}

#[cfg(test)]
mod reference;
