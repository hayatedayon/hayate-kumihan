//! 章の本文を、ブロックと行内へ読む。

use std::cell::{Cell, OnceCell};
use std::collections::HashMap;
use std::sync::Arc;

use std::borrow::Cow;

use super::*;
use crate::book::*;
use crate::location::CharOffset;
use crate::whitespace::{self, Carry, Mode, Next, PlainMask};

/// `<html>` を読み直すときの作り直しの予算。1 章の合計で、行の数（新しい根の行を含む）と、
/// 写す行の文字列のバイト数。ふつうの章の `<html>` は 1 度か 2 度で、深さ 256 でも 16 回ほどの
/// 作り直しが収まる大きさにしてある。小さい入力から大きな確保が起きないよう、章の節の数の上限や
/// 表の文字列の上限（`ElemTable::MAX_HEAP_BYTES`）とは別に、小さく置く。
pub(crate) const HTML_REBUILD_MAX_ROWS: usize = 4096;
pub(crate) const HTML_REBUILD_MAX_HEAP_BYTES: usize = 4 << 20;

/// 開いている要素。`id` は表の行（軽い読みでは使わない）、`tag` は閉じタグの突き合わせに使う。
struct Open<'a> {
    id: ElemId,
    tag: Cow<'a, str>,
    /// 開いたときの、組み立て中の行内の数。閉じるまでに増えなければ、字の無い要素。
    inlines: usize,
    /// 開いたときの段落の数。ブロックを包む要素は、行内の数が同じでも字が無いとは限らない。
    blocks: usize,
    /// `ruby` の中の要素なら、`ruby` の積み順と、その `marks` の番号。
    ruby_mark: Option<(usize, usize)>,
    /// `a` の要素なら、解いた行き先。中の字の並びで共有するので、初めて要るときに 1 度だけ解く。
    link: OnceCell<Option<Arc<str>>>,
}

/// `<base>` のある章では、画像と CSS の参照に当てる。`name` は読んだ属性の名前。
fn resource<'a>(base: Option<&Base>, name: &str, url: &'a str) -> Cow<'a, str> {
    match base {
        Some(base) => base.attribute(name, url, false),
        None => Cow::Borrowed(url),
    }
}

/// 要素の行の `style`。`<base>` のある章では、`url()` に土台を当てる。
#[inline]
fn based_style(base: Option<&Base>, style: Option<String>) -> Option<String> {
    match (base, style) {
        (Some(base), Some(style)) => Some(base.attribute("style", &style, false).into_owned()),
        (_, style) => style,
    }
}

/// 本の中の場所を指す先になる要素か。
fn names_a_place(elem: &ElemRef) -> bool {
    elem.id.is_some()
        || matches!(elem.tag.as_str(), "audio" | "video")
        || elem.has_epub_type("pagebreak")
        || elem
            .attr("role")
            .is_some_and(|role| role.split_whitespace().any(|w| w == "doc-pagebreak"))
        // 参照した先の名前の中で、字の位置が要る。
        || elem
            .attr("aria-label")
            .is_some_and(|label| !label.trim().is_empty())
}

/// 場所を指す先になる要素の、字の無い印。この印だけの塊も、木を作る読みでは残す。
fn is_place_mark(elems: &ElemTable, inline: &Inline) -> bool {
    matches!(inline, Inline::Text { text, ctx, .. }
        if text.is_empty() && names_a_place(elems.get(ctx.elem)))
}

/// 画像の参照を本の中の名前にする。本の外を指す URL と `data:` は、知らせる名前が
/// 崩れないように、書かれたまま残して印を付ける（読みには行かない）。
fn image_source(chapter_href: &str, base: Option<&Base>, name: &str, src: &str) -> (String, bool) {
    let src = &*resource(base, name, src);
    if is_outside_url(src) {
        (src.trim().to_string(), true)
    } else {
        (resolve(chapter_href, src), false)
    }
}

/// 画像の参照として読むか。`#` と `?` の前が空かフォルダだけの値（`src=""`・`src="#"`・
/// `src="./"` など）は、書いていないのと同じに扱う。解決すると、フォルダの名前になる。
pub(crate) fn names_an_image<S: AsRef<str>>(src: &S) -> bool {
    let path = src.as_ref().trim();
    let path = path.split(['#', '?']).next().unwrap_or("");
    path.split('/').any(|part| !matches!(part, "" | "." | ".."))
}

/// 表に行を足す。表が上限（`ElemTable::MAX_ROWS`）に届いていたら足さず、親の行をそのまま使う。
/// そのあとの要素は、親の要素の行を持つ（親のスタイルで組まれる）。`<html>` の作り直しの予算が
/// 小さいので、ふつうの章や、タグを並べただけの章（1 タグにつき行は高々 2 つ）では届かない。
fn add_row(elems: &mut ElemTable, elem: ElemRef, parent: ElemId) -> ElemId {
    if elems.is_full() {
        elems.mark_lost();
        parent
    } else {
        elems.push(elem, Some(parent))
    }
}

/// `offsets`（字の位置）のそれぞれが改行かどうか。印ごとに本文を先頭から数え直さず、位置の順に 1 度だけなめる。
fn line_breaks_at(text: &str, offsets: &[usize]) -> Vec<bool> {
    let mut order: Vec<usize> = (0..offsets.len()).collect();
    order.sort_unstable_by_key(|&i| offsets[i]);
    let mut out = vec![false; offsets.len()];
    let mut chars = text.chars();
    let mut read = 0;
    let mut last = None;
    for i in order {
        let offset = offsets[i];
        if offset >= read {
            last = chars.nth(offset - read);
            read = offset + 1;
        }
        out[i] = last == Some('\n');
    }
    out
}

/// 根の要素（`html`）が閉じたかを数える。`html` の無い章は、閉じていないものとする。
#[derive(Default)]
struct RootElement {
    seen: bool,
    /// まだ閉じていない `html` の数。
    open: usize,
}

impl RootElement {
    fn see(&mut self, name: &str, closing: bool, self_closing: bool) {
        if name != "html" {
            return;
        }
        if closing {
            self.open = self.open.saturating_sub(1);
        } else {
            self.seen = true;
            self.open += usize::from(!self_closing);
        }
    }

    fn is_open(&self) -> bool {
        !self.seen || self.open > 0
    }
}

/// HTML の決まりで、開きタグが開いたままの `p` を閉じる要素。
const P_CLOSERS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "center",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "dd",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "li",
    "listing",
    "main",
    "menu",
    "nav",
    "ol",
    "p",
    "plaintext",
    "pre",
    "search",
    "section",
    "summary",
    "table",
    "ul",
    "xmp",
];

/// 塊の始まりや終わりになり、開いたままの `ruby` の扱いを決める名前。
pub(crate) fn is_ruby_boundary(name: &str) -> bool {
    BLOCK_TAGS.contains(&name)
        || P_CLOSERS.contains(&name)
        || matches!(name, "tbody" | "thead" | "tfoot" | "td" | "th" | "body")
}

/// 塊の開きタグ `name` で、開いたままの `ruby` を閉じるか。`outer` は一番外側の `ruby` より外に開いて
/// いる要素の名前で、`has_end` はその `ruby` に `</ruby>` があるか。
///
/// `</ruby>` があるルビは、中の塊をルビの中として読む。無いルビは、次の塊の手前で閉じる。
pub(crate) fn closes_ruby_at_block<'a>(
    name: &str,
    outer: impl Iterator<Item = &'a str> + Clone,
    has_end: impl FnOnce() -> bool,
) -> bool {
    name == "body" || closes_outer_element(name, outer) || !has_end()
}

/// 開きタグ `name` が、`ruby` の外側に開いている要素（`outer`）を HTML の決まりで閉じるか。
/// 閉じるなら、中の `ruby` も一緒に閉じる。
fn closes_outer_element<'a>(name: &str, outer: impl Iterator<Item = &'a str> + Clone) -> bool {
    let open = |tags: &[&str]| outer.clone().any(|o| tags.contains(&o));
    (P_CLOSERS.contains(&name) && open(&["p"]))
        || match name {
            "li" => open(&["li"]),
            "dt" | "dd" => open(&["dt", "dd"]),
            "td" | "th" | "tr" | "tbody" | "thead" | "tfoot" => open(&["td", "th"]),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => open(&["h1", "h2", "h3", "h4", "h5", "h6"]),
            _ => false,
        }
}

/// 下ごしらえした字の `from..to`（戻した字は `text`）の出どころ。除いた所をまたぐ字は、元の章で
/// 続く範囲ごとに分ける。
fn text_parts(
    source_map: &SourceMap,
    cleaned: &str,
    from: usize,
    to: usize,
    text: &str,
) -> Vec<Part> {
    if from == to {
        return Vec::new();
    }
    let mut left = text.chars().count();
    let mut pieces = source_map.pieces(from, to).peekable();
    let mut parts = Vec::new();
    while let Some((a, b)) = pieces.next() {
        let len = if pieces.peek().is_none() {
            left
        } else {
            cleaned
                .get(a..b)
                .map_or(0, |s| decode_entities(s).chars().count().min(left))
        };
        left -= len;
        parts.push(Part {
            src: a,
            len,
            kind: OriginKind::Text,
            literal: false,
        });
    }
    parts
}

/// 先頭の改行を除いた字（`without_leading_newline`）が、下ごしらえした字の中で始まる位置。
fn past_newline(cleaned: &str, from: usize, before: &str, after: &str) -> usize {
    skip_decoded(cleaned, from, before.len() - after.len(), false)
}

/// `pre` の類の要素の中なら、整形済みの印。
fn pre_mask(stack: &[Open]) -> PlainMask {
    if stack.iter().any(|open| starts_preformatted(&open.tag)) {
        PlainMask::preformatted()
    } else {
        PlainMask::default()
    }
}

/// 字を持たないタグ。
fn is_void_tag(name: &str) -> bool {
    VOID_ELEMENTS.contains(&name)
}

/// 開いている `ruby` 1 つ。
struct OpenRuby {
    base: String,
    /// 整形済みの中かの印。
    plain: PlainMask,
    rt: Reading,
    /// `base` と `rt` の字の数。要素を開くたびに数え直さないために、足すときに数える。
    base_chars: usize,
    rt_chars: usize,
    /// 組にまだ控えていない親の字に、空白でない字があるか。空白だけ（`br` も含む）の部分は、
    /// 組の親の字の 1 つに数えず、次の親の字に含める。
    base_ink: bool,
    in_rt: bool,
    /// 開いた `rb` があれば、開いた所の親の字の数。
    open_rb: Option<usize>,
    /// `<ruby>` の所の文脈。
    ctx: InlineContext,
    /// 要素のスタックでの位置。これより外側の要素を閉じると、`ruby` も閉じる。
    depth: usize,
    /// `<ruby>` の `<` の位置。
    start: usize,
    /// まだ行内になっていない字と要素の出どころ。出どころを控える読みだけが使う。
    sources: Vec<Part>,
    /// 中の要素の範囲（[`RubyMark`]）。
    marks: Vec<RubyMark>,
    /// `marks` のうち、まだ閉じていない要素の番号。内側が末尾。
    open: Vec<usize>,
    /// 親の字を、当たる要素が変わる所で区切る。区切りの始まり（バイト位置）と、そこからの文脈。
    runs: Vec<(usize, InlineContext)>,
    /// 親の字の中の `<br>`。`base` の字の番号と、`<br>` の要素の行。
    breaks: Vec<(usize, ElemId)>,
    /// 親の字と読みの組。
    pairs: Pairing,
}

/// 1 つの `ruby` で範囲を控える要素の上限。超えた要素の `::before`・`::after` は出さない。
const MAX_RUBY_MARKS: usize = 1000;

impl OpenRuby {
    /// いまの読みの字の終わりから、文脈を `ctx` にする。
    fn rt_run(&mut self, ctx: InlineContext) {
        self.rt.run(ctx);
    }

    /// いまの親の字の終わりから、文脈を `ctx` にする。
    fn run(&mut self, ctx: InlineContext) {
        if self.runs.last().map_or(&self.ctx, |r| &r.1) != &ctx {
            self.runs.push((self.base.len(), ctx));
        }
    }

    /// 控えた区切りで、親の字を行内にする。字の無い区切りは、`mark_empty` のときだけ、生成した
    /// 内容を出せるように空の字を置く。
    fn push_base(&mut self, current: &mut Vec<Inline>, mark_empty: bool) {
        let base = std::mem::take(&mut self.base);
        self.base_chars = 0;
        self.base_ink = false;
        self.open_rb = None;
        // 行内にした親の字は、もう組にならない。
        self.pairs = Pairing::default();
        // `<br>` は、区切りの中でも改行の行内にする。字の番号は増える順なので、親の字は 1 回だけたどる。
        let mut chars = base.char_indices();
        let mut passed = 0;
        let breaks: Vec<(usize, ElemId)> = std::mem::take(&mut self.breaks)
            .into_iter()
            .map(|(at, elem)| {
                let byte = chars.nth(at - passed).map_or(base.len(), |c| c.0);
                passed = at + 1;
                (byte, elem)
            })
            .collect();
        let mut breaks = breaks.into_iter().peekable();
        let mut start = 0;
        let mut ctx = self.ctx.clone();
        for (end, next) in std::mem::take(&mut self.runs)
            .into_iter()
            .map(|(end, next)| (end, Some(next)))
            .chain([(base.len(), None)])
        {
            let text = |from: usize, to: usize| Inline::Text {
                plain: self.plain.clone(),
                text: base[from..to].to_owned(),
                ctx: ctx.clone(),
                char_offset: 0,
            };
            let mut broke = false;
            while let Some((at, elem)) = breaks.next_if(|b| b.0 < end) {
                if at > start {
                    current.push(text(start, at));
                }
                current.push(Inline::Break {
                    elem,
                    char_offset: 0,
                });
                start = at + 1;
                broke = true;
            }
            if end > start || (!broke && mark_empty && ctx.elem != self.ctx.elem) {
                current.push(text(start, end));
            }
            start = start.max(end);
            if let Some(next) = next {
                ctx = next;
            }
        }
    }

    /// 控えた区切りを、読みの付くルビの親の字の区切りにする。親の字の全部が `ruby` の文脈なら空。
    fn take_base_runs(&mut self) -> Vec<BaseRun> {
        let mut out: Vec<BaseRun> = Vec::new();
        let mut starts = vec![(0, self.ctx.clone())];
        starts.append(&mut self.runs);
        let mut chars = 0;
        let mut byte = 0;
        let mut starts = starts.into_iter().peekable();
        while let Some((from, ctx)) = starts.next() {
            let to = starts.peek().map_or(self.base.len(), |next| next.0);
            if to == from {
                continue;
            }
            chars += self.base[byte..from].chars().count();
            byte = from;
            if out.last().is_none_or(|last| last.ctx != ctx) {
                out.push(BaseRun { start: chars, ctx });
            }
        }
        if let [only] = out.as_slice() {
            if only.ctx == self.ctx {
                out.clear();
            }
        }
        out
    }

    /// いま字を足している側の字の数。
    fn len(&self, rt: bool) -> usize {
        if rt {
            self.rt_chars
        } else {
            self.base_chars
        }
    }

    /// 字を、いま足している側へ足す。
    fn push(&mut self, text: &str) {
        let chars = text.chars().count();
        if self.in_rt {
            self.rt.push_str(text);
            self.rt_chars += chars;
        } else {
            self.base.push_str(text);
            self.base_chars += chars;
            if !self.base_ink {
                self.base_ink = text.bytes().any(|b| !b.is_ascii_whitespace());
            }
        }
    }

    /// 親の字の中の `<br>` を、本文の改行の字にする。
    fn base_break(&mut self, elem: ElemId) {
        self.breaks.push((self.base_chars, elem));
        self.base.push('\n');
        self.base_chars += 1;
    }

    /// 読みの中の `<br>` を、読みの字の改行にする。
    fn line_break(&mut self) {
        self.rt.line_break();
        self.rt_chars += 1;
    }

    /// `rt`・`rb`・`rtc`・`rp` のタグの所で、そこまでの読みか親の字を組の片方にする。呼ぶ前に
    /// 読みの区間を閉じる。
    fn end_part(&mut self) {
        let open_rb = self.open_rb.take();
        if self.in_rt {
            self.pairs.reading(self.rt.done.len());
        } else if std::mem::take(&mut self.base_ink) {
            self.pairs.base(self.base_chars);
        } else if open_rb == Some(self.base_chars) {
            self.pairs.empty_base();
        }
    }

    /// 組を閉じて取り出す。組が 1 つまでのルビは空。
    #[inline]
    fn take_pairs(&mut self) -> Vec<RubyPair> {
        // ほとんどのルビは読みが 1 つで、組は 1 つしかできない。
        // 末尾の空白だけの部分は、組の親の字にしない。
        let base = if self.base_ink { self.base_chars } else { 0 };
        if self.pairs.is_single(base, self.in_rt) {
            return Vec::new();
        }
        self.rt.flush();
        if self.in_rt {
            self.end_part();
        }
        std::mem::take(&mut self.pairs).finish(base, self.rt.done.len())
    }

    /// 要素の範囲を控える。`element.end` が `usize::MAX` なら、開いたままの要素として、その番号を返す。
    fn mark(&mut self, elem: ElemId, rt: bool, start: usize, end: usize) -> Option<usize> {
        if self.marks.len() >= MAX_RUBY_MARKS {
            return None;
        }
        let index = self.marks.len();
        self.marks.push(RubyMark {
            elem,
            rt,
            start,
            end,
            depth: self.open.len(),
            pair: u32::MAX,
        });
        if end == usize::MAX {
            self.open.push(index);
        }
        Some(index)
    }

    /// `mark` 番目の要素と、その中で開いたままの要素を、いまの所で閉じる。閉じていれば何もしない。
    fn close_mark(&mut self, mark: usize) {
        if !self.marks.get(mark).is_some_and(|m| m.end == usize::MAX) {
            return;
        }
        while let Some(top) = self.open.pop() {
            self.marks[top].end = self.len(self.marks[top].rt);
            if top == mark {
                break;
            }
        }
    }

    /// 閉じていない要素を全部閉じる。
    fn close_marks(&mut self) {
        while let Some(top) = self.open.pop() {
            self.marks[top].end = self.len(self.marks[top].rt);
        }
    }

    fn clear_marks(&mut self) {
        self.marks.clear();
        self.open.clear();
    }
}

/// 集めている読み。ソースの改行と字下げは、本文と同じ決まりでまとめて除く。
#[derive(Default)]
struct Reading {
    /// まとめ終えた読み。
    done: String,
    /// `done` の字の数。
    done_chars: usize,
    /// `done` の区切り。
    runs: Vec<BaseRun>,
    /// 読みのタグや `<br>` で区切られていない、今の区間の字。
    pending: String,
    /// `pending` の区切り。始まり（`pending` のバイト位置）と、そこからの文脈。
    pending_runs: Vec<(usize, InlineContext)>,
}

impl Reading {
    fn push_str(&mut self, text: &str) {
        self.pending.push_str(text);
    }

    /// 次に足す字からの文脈を `ctx` にする。
    fn run(&mut self, ctx: InlineContext) {
        if self.pending_runs.last().is_none_or(|last| last.1 != ctx) {
            self.pending_runs.push((self.pending.len(), ctx));
        }
    }

    /// 区間の字の空白をまとめ、頭と終わりの空白を落として足す。
    fn flush(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        // 空白が無く、文脈が 1 つの区間（ほとんどの読み）は、そのまま足す。
        if let [(0, ctx)] = self.pending_runs.as_slice() {
            if !self.pending.bytes().any(|b| b.is_ascii_whitespace()) {
                if self.runs.last().is_none_or(|last| &last.ctx != ctx) {
                    self.runs.reserve_exact(1);
                    self.runs.push(BaseRun {
                        start: self.done_chars,
                        ctx: ctx.clone(),
                    });
                }
                self.done.reserve_exact(self.pending.len());
                self.done.push_str(&self.pending);
                self.done_chars += self.pending.chars().count();
                self.pending.clear();
                self.pending_runs.clear();
                return;
            }
        }
        let mut carry = Carry::LINE_START;
        let mut chars: Vec<(char, usize)> = Vec::new();
        for run in whitespace::process(&self.pending, Mode::Collapse, 0, &mut carry, Next::LineEnd)
        {
            chars.extend(run.text.chars().zip(run.raws()));
        }
        let from = chars.iter().position(|c| c.0 != ' ').unwrap_or(chars.len());
        let to = chars
            .iter()
            .rposition(|c| c.0 != ' ')
            .map_or(from, |i| i + 1);
        // 区切りの始まりを、区間の字の番号にする。
        let mut byte = 0;
        let mut at = 0;
        let starts: Vec<(usize, InlineContext)> = std::mem::take(&mut self.pending_runs)
            .into_iter()
            .map(|(start, ctx)| {
                at += self.pending[byte..start].chars().count();
                byte = start;
                (at, ctx)
            })
            .collect();
        let mut next = 0;
        for &(c, raw) in &chars[from..to] {
            while starts.get(next + 1).is_some_and(|s| s.0 <= raw) {
                next += 1;
            }
            if let Some((_, ctx)) = starts.get(next) {
                if self.runs.last().is_none_or(|last| &last.ctx != ctx) {
                    self.runs.push(BaseRun {
                        start: self.done_chars,
                        ctx: ctx.clone(),
                    });
                }
            }
            self.done.push(c);
            self.done_chars += 1;
        }
        self.pending.clear();
    }

    fn line_break(&mut self) {
        self.flush();
        self.done.push('\n');
        self.done_chars += 1;
    }

    fn finish(mut self) -> (String, Vec<BaseRun>) {
        self.flush();
        (self.done, self.runs)
    }
}

/// 開いたままの `ruby` のうち `from` 番目から内側を、外側から順に本文へ出す。
fn close_ruby(
    ruby: &mut Vec<OpenRuby>,
    from: usize,
    current: &mut Vec<Inline>,
    block: usize,
    origins: &mut Origins,
    elems: &mut ElemTable,
    mark_empty: bool,
) {
    for mut open in ruby.drain(from..) {
        open.close_marks();
        origins.append(block, current.len(), &mut open.sources);
        let pairs = open.take_pairs();
        let (rt, rt_runs) = std::mem::take(&mut open.rt).finish();
        if rt.is_empty() {
            open.push_base(current, mark_empty);
            continue;
        }
        let divisions = RubyDivisions {
            base: open.take_base_runs(),
            rt: rt_runs,
            breaks: std::mem::take(&mut open.breaks),
            pairs,
        };
        let runs = RubyRuns::new(divisions, open.ctx.link.as_deref());
        let OpenRuby {
            base,
            plain,
            ctx,
            marks,
            ..
        } = open;
        elems.set_ruby_marks(ctx.elem, marks);
        current.push(Inline::Ruby {
            base,
            plain,
            rt: rt.into_boxed_str(),
            ctx,
            runs,
            char_offset: 0,
        });
    }
}

/// 章の `html` と `body` の要素。開きタグの `class`・`id`・`style`・`epub:type` と、`html` の言語を持つ。
/// 書いていない要素は、属性の無い要素になる。本文は読まず、`body` の開きタグで終わる。
pub(crate) fn root_elements(xhtml: &str) -> [ElemRef; 2] {
    let cleaned = prepare(xhtml);
    let mut interner = Interner::default();
    let mut elements = [ElemRef::new("html"), ElemRef::new("body")];
    let mut lexer = Lexer::new(&cleaned);
    while let Some(lexeme) = lexer.next_lexeme() {
        let Some(tag) = lexer.body(&lexeme) else {
            continue;
        };
        if tag.starts_with('/') {
            continue;
        }
        let name = tag_local_name(tag);
        let at = match &*name {
            "html" => 0,
            "body" => 1,
            _ => continue,
        };
        let attrs = ElemAttrs::read(tag);
        let mut element = ElemRef::new(&name);
        element.set_own(
            interner.opt(attrs.class()),
            attrs.id().map(|v| Tag::from(v.as_ref())),
            OwnData {
                style: attrs.style(&mut HashMap::new()),
                epub_type: attrs.epub_type().map(Cow::into_owned),
                href: None,
                ..OwnData::default()
            },
            1,
            1,
        );
        if at == 0 {
            let language = root_language_attrs(tag);
            if !language.is_empty() {
                element.set_attrs(language);
            }
        }
        elements[at] = element;
        if at == 1 {
            break;
        }
    }
    elements
}

pub(crate) fn parse_chapter_inner(
    xhtml: &str,
    chapter_href: &str,
    opts: ParseChapterOpts,
) -> ParsedChapter {
    parse_chapter_traced(xhtml, chapter_href, opts, None)
}

/// [`BookPosition::object_index`](crate::BookPosition::object_index) が数える要素。
/// `svg` と `math` の中は読まないので数えない。
///
/// 後から要素を足すと、同じ字の位置でその後ろにある物の番号がずれ、保存した位置が別の物を指す。
fn counts_as_object(name: &str) -> bool {
    matches!(
        name,
        "img"
            | "image"
            | "svg"
            | "hr"
            | "video"
            | "audio"
            | "object"
            | "embed"
            | "iframe"
            | "canvas"
    )
}

/// 章の中の数を `u32` にする。章の原文は 32 MiB までなので、収まる。
fn narrow(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// 数える要素の印を、字の位置と、その位置の中の番号にする。`moved[塊]` は、字の無い塊の中の物を
/// 置く位置（次の字のある塊の始まり。無ければ章の終わり）。字の無い塊を残す読みと残さない読みで、
/// 同じ位置にするため。
fn object_places(
    marks: &[(u32, u32)],
    pos_at: &[Vec<usize>],
    moved: &[Option<usize>],
    end: usize,
) -> Vec<ObjectPlace> {
    // 字も項目も持たない塊の位置は前の塊の終わりになり、罫線で次の字へ送った物より手前に戻り
    // うる。位置は原文の順に戻さない。
    let mut offset = 0;
    let mut index = 0u32;
    let mut places: Vec<ObjectPlace> = Vec::with_capacity(marks.len());
    for &(block_idx, inline_idx) in marks {
        let (block_idx, inline_idx) = (block_idx as usize, inline_idx as usize);
        let found = moved
            .get(block_idx)
            .copied()
            .flatten()
            .or_else(|| {
                let positions = pos_at.get(block_idx)?;
                positions
                    .get(inline_idx)
                    .copied()
                    .or_else(|| positions.last().copied())
            })
            .unwrap_or(end);
        if places.is_empty() || found > offset {
            offset = found.max(offset);
            index = 0;
        } else {
            index = index.saturating_add(1);
        }
        places.push(ObjectPlace {
            char_offset: narrow(offset),
            index,
        });
    }
    places
}

/// [`parse_chapter_inner`] と同じ読み。`trace` があれば、本文の字の出どころを本文の順に入れる。
pub(crate) fn parse_chapter_traced(
    xhtml: &str,
    chapter_href: &str,
    opts: ParseChapterOpts,
    trace: Option<&mut Vec<OriginRun>>,
) -> ParsedChapter {
    parse_chapter_limited(xhtml, chapter_href, opts, trace, None)
}

/// [`parse_chapter_traced`] と同じ読み。`letters` があれば、本文の字（`char::is_alphabetic`）が
/// その数たまった所で、ルビの外なら読むのをやめる。先頭からその数までの字は、全部読んだときと同じになる
/// （本文の字は文書の順に足すだけで、後から消したり並べ替えたりしない）。
pub(super) fn parse_chapter_limited(
    xhtml: &str,
    chapter_href: &str,
    opts: ParseChapterOpts,
    trace: Option<&mut Vec<OriginRun>>,
    mut letters: Option<usize>,
) -> ParsedChapter {
    #[cfg(test)]
    fault::check("content");
    // epub:switch branch selection, epub:trigger and
    // <template> removal happen before both passes so their
    // element sequences stay aligned.
    let (cleaned, source_map) = match trace {
        Some(_) => prepare_mapped(xhtml),
        None => (prepare(xhtml), SourceMap::default()),
    };
    let xhtml: &str = &cleaned;
    let mut origins = Origins::new(trace.is_some());
    let mut blocks: Vec<Block> = Vec::new();
    // <picture><source srcset> candidate for the next <img>.
    // 値と、それを読んだ属性の名前。
    let mut picture_source: Option<(&str, String)> = None;
    // `media` の無い最初の `source`。画像があるかは、どの画面の読みでもこちらで決める。
    let mut picture_plain: Option<(&str, String)> = None;
    let mut cur_tag = Cow::Borrowed("body");
    let mut cur_class: Option<String> = None;
    // 経路の要素は章の表（`elems`）の行で持つ。`html` と `body` はいつも先頭の 2 行。
    // 軽い読み（ブロックを作らない設定）は、行を作らず、開いている要素のタグだけを覚える。
    let mut elems = ElemTable::default();
    if opts.number_elements && opts.build_blocks {
        elems.keep_numbers();
    }
    let (html_row, body_row) = if opts.build_blocks {
        let html = elems.push(ElemRef::new("html"), None);
        let body = elems.push(ElemRef::new("body"), Some(html));
        (html, body)
    } else {
        (ElemId::default(), ElemId::default())
    };
    let mut cur_elem: ElemId = body_row;
    let mut current: Vec<Inline> = Vec::new();
    // 字の無い印を 1 つでも置いたか。
    let mut empty_marks = false;
    let mut skip_depth = 0usize;
    // Open `<ruby>` elements, innermost last. The converter for Aozora Bunko emits nested `<ruby>` when
    // readings follow one another, so this is a stack.
    let mut ruby: Vec<OpenRuby> = Vec::new();
    let mut parts = RubyParts::default();
    let ruby_ends = RubyEnds::new(xhtml);
    // Open elements, from the root element (`html`) down. `html` and `body` are always the first
    // two: a document that does not write them gets plain ones, so a rule for the root element
    // (`html`, `:root`) has an element to match and `rem` has a root to follow.
    // 鎖の親は 1 つ下の要素の行で、ブロックと行内の文脈は、その時の末尾の行の番号だけを持つ（経路を写さない）。
    let mut stack: Vec<Open> = vec![
        Open {
            id: html_row,
            tag: Cow::Borrowed("html"),
            inlines: 0,
            blocks: 0,
            ruby_mark: None,
            link: OnceCell::new(),
        },
        Open {
            id: body_row,
            tag: Cow::Borrowed("body"),
            inlines: 0,
            blocks: 0,
            ruby_mark: None,
            link: OnceCell::new(),
        },
    ];
    // `<html>` が今の根と違う値を持つたびに、開いている要素の行を作り直す。その作り直しの予算
    // （行の数と、写す文字列のバイト数。根の行も数える）。使い切ったら、以後の `<html>` は無視する。
    let mut html_rebuild_rows_left = HTML_REBUILD_MAX_ROWS;
    let mut html_rebuild_heap_left = HTML_REBUILD_MAX_HEAP_BYTES;
    // Anchors as (block index, inline index) at encounter time; resolved
    // to char offsets after offsets are assigned.
    let mut anchor_marks: Vec<(String, usize, usize)> = Vec::new();
    // 数える要素（[`counts_as_object`]）の開きタグの (塊の番号, 行内の番号)。原文の順。
    let mut object_marks: Vec<(u32, u32)> = Vec::new();
    // 見出しの (開きタグのバイト位置, 塊の番号)。開きタグから塊が始まる。
    let mut heading_marks: Vec<(usize, usize)> = Vec::new();
    // (types, tag, id, block index, inline index)
    type SemanticMark = (Vec<String>, String, Option<String>, usize, usize);
    let mut semantic_marks: Vec<SemanticMark> = Vec::new();
    // Blocks that hold only an `<hr>` mark, in order.
    let mut rule_blocks: Vec<usize> = Vec::new();
    // `<hr>` が分けただけで、次の塊と同じ字の続きにある塊。出どころを控える読みだけが使う。
    let mut split_by_rule: Vec<usize> = Vec::new();
    // 塊の要素の開きと閉じで字の続きが切れた所（その後ろで最初に作る塊の番号）。
    let mut block_edges: Vec<usize> = Vec::new();

    // `current` の先頭から続く、空白だけの字の行内の数。`<hr>` のたびに先頭から数え直さないために覚える。
    let blank_prefix = Cell::new(0usize);

    let flush = |blocks: &mut Vec<Block>,
                 tag: &str,
                 class: &Option<String>,
                 elem: ElemId,
                 current: &mut Vec<Inline>| {
        if !current.is_empty() {
            blank_prefix.set(0);
            blocks.push(Block {
                tag: if opts.build_blocks {
                    tag.to_string()
                } else {
                    String::new()
                },
                class: if opts.build_blocks {
                    class.clone()
                } else {
                    None
                },
                elem: if opts.build_blocks {
                    elem
                } else {
                    ElemId::default()
                },
                inlines: std::mem::take(current),
            });
        }
    };

    let context = |elems: &ElemTable, stack: &[Open], chapter_href: &str| -> InlineContext {
        if !opts.build_blocks {
            return InlineContext::default();
        }
        let link = stack.iter().rev().find_map(|open| {
            if open.tag == "a" {
                open.link
                    .get_or_init(|| {
                        elems
                            .get(open.id)
                            .href()
                            .map(|href| match &elems.base {
                                Some(base) => {
                                    resolve_link(chapter_href, &base.attribute("href", href, true))
                                }
                                None => resolve_link(chapter_href, href),
                            })
                            .filter(|href| !href.is_empty())
                            .map(Arc::from)
                    })
                    .clone()
            } else {
                None
            }
        });
        InlineContext {
            elem: stack.last().map_or(ElemId::default(), |o| o.id),
            link,
        }
    };

    let mut interner = Interner::default();
    // `math`・`svg` の閉じタグの対応。どちらかの開きタグがある章だけで作り、2 つの読みで共有する。
    let foreign: OnceCell<CloseTags> = OnceCell::new();
    // 1 つ目の読みが作る木。要素の行は、この木の要素の番号を持ち、関係の一覧を木から引く。
    let tree: Option<Arc<ElemTree>> = opts.relations.map(|rel| {
        element_tree(
            xhtml,
            rel,
            opts.number_elements && !opts.all_attrs,
            opts.number_elements,
            &mut interner,
            &foreign,
        )
    });
    let tree_elem = |seq: Option<usize>| -> ElemRef {
        match (&tree, seq) {
            (Some(t), Some(s)) => t.elem(s),
            _ => ElemRef::default(),
        }
    };
    let mut elem_seq = 0usize;
    // The tag just read opens `pre` / `textarea` / `listing`: a browser
    // drops one newline that comes right after it.
    let mut after_pre_start = false;
    // CDATA の区画で区切れた字。次のタグの前の字とつないで、1 つの字の並びにする。
    let mut pending = String::new();
    // 直前のタグが `<br>`。すぐ後ろの `</br>` は、同じ 1 つの改行。
    let mut after_br = false;
    // 属性の無い `<br>` の行は、同じ親の下で使い回す（タグも親も同じなので、行を分けても
    // 指定の当たり方はほぼ変わらない。兄弟の順番を見るセレクタだけは、最初の `<br>` の順番になる）。
    // 1 行ごとに `<br>` で改行する章で、要素の表が `<br>` の数だけ大きくならないようにする。
    let mut bare_br_rows: std::collections::HashMap<ElemId, ElemId> = Default::default();
    let mut root = RootElement::default();
    let mut root_has_id = false;
    // `<base>` は、後ろに書いた物も章の全部の参照に効くので、読む前に決める。決め方は、本を開くときに
    // 読む所と同じ 1 つ。
    elems.base = Base::of_cleaned(chapter_href, xhtml).map(Box::new);
    let mut lexer = Lexer::new(xhtml);
    let mut node_count = 0usize;
    let mut truncated = false;
    // `letters` の数がたまって、残りを読まなかった。
    let mut enough = false;
    loop {
        if letters == Some(0) && ruby.is_empty() && pending.is_empty() && skip_depth == 0 {
            enough = true;
            break;
        }
        let Some(lexeme) = lexer.next_lexeme() else {
            break;
        };
        node_count += 1;
        if node_count > MAX_CHAPTER_NODES {
            truncated = true;
            elems.cut_off = true;
            break;
        }
        let text = lexeme.text;
        if let Some(literal) = lexer.literal(&lexeme) {
            if skip_depth == 0 && !parts.hidden() {
                let mut text = decode_entities(text);
                let mut from = lexeme.start - lexeme.text.len();
                if after_pre_start {
                    let stripped = without_leading_newline(text.clone());
                    from = past_newline(xhtml, from, &text, &stripped);
                    text = stripped;
                }
                after_pre_start &= text.is_empty() && literal.is_empty();
                if origins.is_on() {
                    for part in text_parts(&source_map, xhtml, from, lexeme.start, &text) {
                        origins.wait(part);
                    }
                    if !literal.is_empty() {
                        origins.wait(Part {
                            src: lexeme.start + super::lex::CDATA_OPEN.len(),
                            len: literal.chars().count(),
                            kind: OriginKind::Text,
                            literal: true,
                        });
                    }
                }
                pending.push_str(&text);
                pending.push_str(literal);
            }
            continue;
        }
        let after_pre = std::mem::take(&mut after_pre_start);
        let closes_br = std::mem::take(&mut after_br)
            && pending.is_empty()
            && text.bytes().all(|b| b.is_ascii_whitespace());
        if skip_depth == 0 && !parts.hidden() {
            let mut text = decode_entities(text);
            let mut from = lexeme.start - lexeme.text.len();
            if after_pre {
                let stripped = without_leading_newline(text.clone());
                from = past_newline(xhtml, from, &text, &stripped);
                text = stripped;
            }
            let mut sources = if origins.is_on() {
                origins.take_waiting(text_parts(&source_map, xhtml, from, lexeme.start, &text))
            } else {
                Vec::new()
            };
            if !pending.is_empty() {
                pending.push_str(&text);
                text = std::mem::take(&mut pending);
            }
            // 表・行の組・行の直下の空白は、無いものとする（CSS 2.1 §17.2.1）。
            if ruby.is_empty()
                && stack.last().is_some_and(|open| {
                    matches!(
                        open.tag.as_ref(),
                        "table" | "thead" | "tbody" | "tfoot" | "tr"
                    )
                })
                && text.bytes().all(|b| b.is_ascii_whitespace())
            {
                text.clear();
            }
            if !text.is_empty() {
                if let Some(open) = ruby.last_mut() {
                    let ctx = context(&elems, &stack, chapter_href);
                    if open.in_rt {
                        open.rt_run(ctx);
                    } else {
                        open.run(ctx);
                    }
                    open.push(&text);
                    if !open.in_rt {
                        open.sources.append(&mut sources);
                    }
                } else {
                    origins.append(blocks.len(), current.len(), &mut sources);
                    // ここで数えない字（ルビの親文字や代わりの字）の分は、多めに読むだけになる。
                    if let Some(left) = &mut letters {
                        let found = text.chars().filter(|c| c.is_alphabetic()).count();
                        *left = left.saturating_sub(found);
                    }
                    current.push(Inline::Text {
                        plain: pre_mask(&stack),
                        text,
                        ctx: context(&elems, &stack, chapter_href),
                        char_offset: 0,
                    });
                }
            }
        }
        let Some(tag) = lexer.body(&lexeme) else {
            break;
        };

        let closing = tag.starts_with('/');
        let self_closing = tag.ends_with('/');
        let name = tag_local_name(tag);
        if name.is_empty() {
            continue;
        }
        root.see(&name, closing, self_closing);
        let attrs = ElemAttrs::read(tag);
        if name == "html" {
            // 根の `id` は位置の表に入らないので、ここで控える。
            root_has_id |= !closing && attrs.id().is_some();
            // The root element keeps its place at the bottom of the stack; only its attributes
            // (`class`, `id`, `style`) are read, for the rules that match it.
            if !closing && opts.build_blocks && html_rebuild_rows_left > 0 {
                let mut root = ElemRef::new("html");
                root.set_own(
                    interner.opt(attrs.class()),
                    attrs.id().map(|v| Tag::from(v.as_ref())),
                    OwnData {
                        style: based_style(
                            elems.base.as_deref(),
                            attrs.style(&mut elems.data_urls),
                        ),
                        epub_type: attrs.epub_type().map(Cow::into_owned),
                        href: None,
                        ..OwnData::default()
                    },
                    1,
                    1,
                );
                let language = root_language_attrs(tag);
                if !language.is_empty() {
                    root.set_attrs(language);
                }
                // 根の値が今の根と同じなら何もしない（同じ `<html>` を繰り返しても行は増えない）。
                // 比べるのは `ElemRef` の `PartialEq` で、レイアウトが読む欄（関係の一覧を含む）の全部。
                if elems.get(stack[0].id) != &root {
                    // 新しい根の行を作り、開いている要素の行を新しい根の下に作り直す。作り直しは
                    // 「全部写すか、何もしないか」のどちらか。始める前に、行（根の行を含む）と文字列の
                    // 両方が予算と表の上限に収まるかを見る。収まらないとき、予算は使い切ったことにして、
                    // 以後の `<html>` は無視する（根の行も足さない）。
                    let rows = stack.len();
                    let heap = root.heap_bytes()
                        + stack
                            .iter()
                            .skip(1)
                            .map(|o| elems.get(o.id).heap_bytes())
                            .sum::<usize>();
                    if rows <= html_rebuild_rows_left
                        && heap <= html_rebuild_heap_left
                        && elems.len() + rows <= ElemTable::max_rows()
                    {
                        html_rebuild_rows_left -= rows;
                        html_rebuild_heap_left -= heap;
                        let mut parent = elems.push(root, None);
                        stack[0].id = parent;
                        for open in stack.iter_mut().skip(1) {
                            let copy = elems.get(open.id).clone();
                            parent = add_row(&mut elems, copy, parent);
                            open.id = parent;
                        }
                    } else {
                        html_rebuild_rows_left = 0;
                    }
                }
            }
            continue;
        }
        if SKIP_TAGS.contains(&&*name) {
            if closing {
                skip_depth = skip_depth.saturating_sub(1);
            } else if !self_closing {
                skip_depth += 1;
            }
            continue;
        }
        if skip_depth > 0 {
            continue;
        }
        after_pre_start = !closing && !self_closing && starts_preformatted(&name);
        let cur_seq = if closing {
            None
        } else {
            let s = elem_seq;
            elem_seq += 1;
            Some(s)
        };
        elems.set_number(cur_seq);
        // 読み上げの木は、隠す指定の属性を読み落とした章を、欠けているとする。
        if elems.keeps_numbers()
            && !closing
            && (attributes(tag).nth(MAX_ATTRIBUTES).is_some()
                || cur_seq.is_some_and(|s| s >= MAX_META_NODES))
        {
            elems.mark_lost();
        }
        // 閉じない `ruby` が後ろの塊を親の字に抱えないように、次の塊が始まる所でも閉じる。
        // 塊の番号を取る印より前に置く（印は `current` が空かを見る）。
        if is_ruby_boundary(&name) {
            if let Some(outermost) = ruby.first() {
                let outer = &stack[..outermost.depth.min(stack.len())];
                if !closing
                    && closes_ruby_at_block(&name, outer.iter().map(|o| &*o.tag), || {
                        ruby_ends.has_end(outermost.start)
                    })
                {
                    close_ruby(
                        &mut ruby,
                        0,
                        &mut current,
                        blocks.len(),
                        &mut origins,
                        &mut elems,
                        opts.mark_empty,
                    );
                    parts = RubyParts::default();
                }
            } else {
                parts = RubyParts::default();
            }
        }

        if opts.build_semantics && !closing && semantic_marks.len() < MAX_ANCHORS {
            if let Some(epub_type) = attrs.epub_type() {
                let types: Vec<String> = epub_type
                    .split_whitespace()
                    .take(16)
                    .map(|t| t.to_string())
                    .collect();
                if !types.is_empty() {
                    let (block_idx, inline_idx) = if BLOCK_TAGS.contains(&&*name) {
                        (blocks.len() + usize::from(!current.is_empty()), 0)
                    } else {
                        (blocks.len(), current.len())
                    };
                    semantic_marks.push((
                        types,
                        name.to_string(),
                        attrs.id().map(Cow::into_owned),
                        block_idx,
                        inline_idx,
                    ));
                }
            }
        }
        if opts.mark_headings
            && !closing
            && !self_closing
            && matches!(&*name, "h1" | "h2" | "h3")
            && heading_marks.len() < MAX_ANCHORS
        {
            heading_marks.push((
                lexeme.start,
                blocks.len() + usize::from(!current.is_empty()),
            ));
        }

        if !closing && anchor_marks.len() < MAX_ANCHORS {
            if let Some(id) = attrs.id().map(Cow::into_owned) {
                if BLOCK_TAGS.contains(&&*name) {
                    // The id is on the block being opened; the pending
                    // inlines still belong to the previous block, which
                    // flushes first when non-empty.
                    let block_idx = blocks.len() + usize::from(!current.is_empty());
                    anchor_marks.push((id, block_idx, 0));
                } else {
                    anchor_marks.push((id, blocks.len(), current.len()));
                }
            }
        }

        // 項目を作るかどうかに関係なく控えるので、番号は読み方で変わらない。
        // 本文だけの読み（塊も出どころも作らない）は使わないので控えない。閉じない `svg` を並べた章の
        // 読みで、場所を取らないため。
        if !closing && (opts.build_blocks || origins.is_on()) && counts_as_object(&name) {
            let (block, inline) = if BLOCK_TAGS.contains(&&*name) {
                (blocks.len() + usize::from(!current.is_empty()), 0)
            } else {
                (blocks.len(), current.len())
            };
            object_marks.push((narrow(block), narrow(inline)));
        }

        // MathML: keep the markup for typesetting, with the
        // flattened text approximation as the plain-text form.
        // Author-supplied alttext is that plain-text form.
        if name == "math" && !closing && !self_closing {
            let spans = foreign.get_or_init(|| foreign_close_tags(xhtml));
            if let Some(end) = spans.end_at(CloseTags::MATH, lexeme.start) {
                let markup = &xhtml[lexeme.start..end];
                lexer.seek(end);
                let text = mathml_to_text(markup);
                origins.push(
                    blocks.len(),
                    current.len(),
                    Part {
                        src: lexeme.start,
                        len: text.chars().count(),
                        kind: OriginKind::Added,
                        literal: false,
                    },
                );
                // 字の無い式でも、`mphantom` と `mspace` は場所を空ける。
                // 接頭辞の付いた名前（`<m:mphantom`）も数える。
                let has = |name: &str| {
                    markup
                        .match_indices(name)
                        .any(|(at, _)| matches!(markup.as_bytes()[..at].last(), Some(b'<' | b':')))
                };
                if !text.is_empty() || has("mphantom") || has("mspace") {
                    let ctx = context(&elems, &stack, chapter_href);
                    // `alttext` が長すぎる式と大きすぎる式は、組まずに中の字を置く。独立した行の式は、
                    // 行の置き方を組む式とそろえるため、式の項目にする。
                    let replaced = math_alttext(markup)
                        .is_some_and(|a| a.chars().count() > MAX_TYPESET_ALTTEXT)
                        || markup.len() > 256 * 1024;
                    if replaced && tag_attr(tag, "display").is_none_or(|v| v != "block") {
                        current.push(Inline::Text {
                            plain: pre_mask(&stack),
                            text,
                            ctx,
                            char_offset: 0,
                        });
                    } else {
                        let elem = opts.build_blocks.then(|| {
                            let mut math = tree_elem(cur_seq);
                            math.tag = interner.tag("math");
                            math.set_own(
                                interner.opt(attrs.class()),
                                attrs.id().map(|v| Tag::from(v.as_ref())),
                                OwnData {
                                    style: based_style(
                                        elems.base.as_deref(),
                                        attrs.style(&mut elems.data_urls),
                                    ),
                                    epub_type: attrs.epub_type().map(Cow::into_owned),
                                    href: None,
                                    ..OwnData::default()
                                },
                                1,
                                1,
                            );
                            add_row(&mut elems, math, ctx.elem)
                        });
                        let markup = if replaced {
                            REPLACED_BLOCK_MATH
                        } else {
                            markup
                        };
                        current.push(Inline::Math {
                            plain: pre_mask(&stack),
                            markup: markup.to_string(),
                            text,
                            ctx,
                            elem,
                            char_offset: 0,
                        });
                    }
                }
                continue;
            }
        }

        // Inline SVG: capture the raw markup as one inline and
        // skip its children (their text is SVG text, not body text).
        if name == "svg" && !closing && !self_closing {
            let spans = foreign.get_or_init(|| foreign_close_tags(xhtml));
            if let Some(end) = spans.end_at(CloseTags::SVG, lexeme.start) {
                lexer.seek(end);
                origins.push(blocks.len(), current.len(), Part::anchor(lexeme.start));
                if end - lexeme.start > 8 * 1024 * 1024 {
                    // Oversized inline SVG: skip it entirely
                    // (decode_svg enforces the same cap).
                    continue;
                }
                let markup = if opts.build_blocks {
                    xhtml[lexeme.start..end].to_string()
                } else {
                    String::new()
                };
                let mut ctx = context(&elems, &stack, chapter_href);
                if opts.build_blocks {
                    let mut svg = tree_elem(cur_seq);
                    svg.tag = interner.tag("svg");
                    svg.set_own(
                        interner.opt(attrs.class()),
                        attrs.id().map(|v| Tag::from(v.as_ref())),
                        OwnData {
                            style: based_style(
                                elems.base.as_deref(),
                                attrs.style(&mut elems.data_urls),
                            ),
                            epub_type: attrs.epub_type().map(Cow::into_owned),
                            href: None,
                            ..OwnData::default()
                        },
                        1,
                        1,
                    );
                    ctx.elem = add_row(&mut elems, svg, ctx.elem);
                }
                current.push(Inline::Svg {
                    markup,
                    ctx,
                    char_offset: 0,
                });
                continue;
            }
        }

        let mut elem = if opts.build_blocks {
            let mut e = tree_elem(cur_seq);
            e.tag = interner.tag(&name);
            e.set_own(
                interner.opt(attrs.class()),
                attrs.id().map(|v| Tag::from(v.as_ref())),
                OwnData {
                    // 閉じタグの属性は使わないので、書き換えない。
                    style: based_style(
                        elems.base.as_deref().filter(|_| !closing),
                        attrs.style(&mut elems.data_urls),
                    ),
                    epub_type: attrs.epub_type().map(Cow::into_owned),
                    href: if name == "a" { attrs.href() } else { None },
                    ..OwnData::default()
                },
                attrs.colspan(),
                attrs.rowspan(),
            );
            e
        } else {
            ElemRef {
                tag: interner.tag(&name),
                ..ElemRef::default()
            }
        };
        // 要素の木の値は短く切るので、長い `src` を持つ音声・映像は、行き先の全部を別に持つ。
        if opts.build_blocks && !closing && matches!(&*name, "audio" | "video" | "source") {
            if let Some(src) = media_attr(tag, "src").filter(|src| src.len() > MAX_ATTR_VALUE_BYTES)
            {
                elem.set_media_src(Arc::from(&*src));
            }
        }
        let is_void = VOID_ELEMENTS.contains(&&*name) || self_closing;

        // 閉じタグが指す、開いていた要素の行（`td`・`th` の閉じタグだけが使う）。
        let popped = if closing && opts.build_blocks {
            stack.iter().rev().find(|o| o.tag == name).map(|o| o.id)
        } else {
            None
        };
        // 行内の文脈に、いまの鎖の末尾の次の要素として足す行（`q`・`video`・`img` など）が要るタグ。
        // 開いた要素は、積む行のほかに、同じ中身のもう 1 行を鎖の末尾に足す。
        let adds_row = matches!(
            &*name,
            "img" | "image" | "hr" | "wbr" | "q" | "video" | "input"
        ) || (closing && matches!(&*name, "td" | "th"));
        // 字の無い行内の要素は行内に何も残さないので、生成した内容を出せるように、空の字を置く。
        let wanted = opts.mark_empty
            || opts.mark_places
                && if closing {
                    // 中身の無い要素だけ調べる。
                    stack.last().is_some_and(|o| {
                        o.inlines == current.len()
                            && o.blocks == blocks.len()
                            && o.tag == name
                            && names_a_place(elems.get(o.id))
                    })
                } else {
                    self_closing && names_a_place(&elem)
                };
        let marks_empty = wanted
            && ruby.is_empty()
            // `video` は `poster` の無いとき何も足さないので、節にするために印を置く。
            && (!adds_row || opts.mark_places && name == "video")
            && !is_void_tag(&name)
            && !BLOCK_TAGS.contains(&&*name)
            && !matches!(&*name, "ruby" | "rt" | "rp" | "rtc" | "html" | "body")
            && stack.get(1).is_some_and(|o| o.tag == "body");
        if marks_empty && closing {
            if let Some(open) = stack.last().filter(|o| o.tag == name) {
                if open.inlines == current.len() && open.blocks == blocks.len() {
                    empty_marks = true;
                    current.push(Inline::Text {
                        text: String::new(),
                        plain: pre_mask(&stack),
                        ctx: context(&elems, &stack, chapter_href),
                        char_offset: 0,
                    });
                }
            }
        } else if marks_empty && self_closing && opts.build_blocks {
            let mut ctx = context(&elems, &stack, chapter_href);
            ctx.elem = add_row(&mut elems, elem.clone(), ctx.elem);
            empty_marks = true;
            current.push(Inline::Text {
                text: String::new(),
                plain: pre_mask(&stack),
                ctx,
                char_offset: 0,
            });
        }
        if opts.mark_empty && opts.build_blocks && self_closing && !is_void_tag(&name) {
            if let Some(open) = ruby.last_mut() {
                if !matches!(&*name, "ruby" | "rt" | "rp" | "rtc" | "rb") {
                    let rt = open.in_rt;
                    let at = open.len(rt);
                    let ctx = context(&elems, &stack, chapter_href);
                    let id = add_row(&mut elems, elem.clone(), ctx.elem);
                    open.mark(id, rt, at, at);
                    if !rt {
                        open.run(InlineContext {
                            elem: id,
                            link: ctx.link.clone(),
                        });
                        open.run(ctx);
                    }
                }
            }
        }
        if closing {
            // Pop up to and including the matching open element.
            if let Some(pos) = stack.iter().rposition(|o| o.tag == name) {
                for open in &stack[pos.max(2).min(stack.len())..] {
                    if let Some((at, mark)) = open.ruby_mark {
                        if let Some(r) = ruby.get_mut(at) {
                            r.close_mark(mark);
                        }
                    }
                }
                // `ruby` より外側の要素を閉じるときは、中の `ruby` も閉じる。
                if let Some(from) = ruby.iter().position(|r| r.depth > pos) {
                    for _ in from..ruby.len() {
                        parts.see("ruby", true, false);
                    }
                    close_ruby(
                        &mut ruby,
                        from,
                        &mut current,
                        blocks.len(),
                        &mut origins,
                        &mut elems,
                        opts.mark_empty,
                    );
                }
                // `html` and `body` stay: text after `</body>` still has a root and a body.
                stack.truncate(pos.max(2));
            }
            // ブロックを包んでいた行内の要素を閉じたら、その後の字は外の要素の段落にする。閉じた
            // 要素の指定と `::before`・`::after` を、後ろの字に当てないため。
            if current.is_empty()
                && popped == Some(cur_elem)
                && !BLOCK_TAGS.contains(&&*name)
                && !matches!(&*name, "td" | "th" | "tbody" | "thead" | "tfoot")
            {
                cur_elem = stack.last().map_or(html_row, |o| o.id);
            }
        } else if name == "body" && stack.len() >= 2 && stack[1].tag == "body" {
            // `<body>` fills the place kept for it (it does not open a second one).
            stack.truncate(2);
            if opts.build_blocks {
                let row = if adds_row {
                    elem.clone()
                } else {
                    std::mem::take(&mut elem)
                };
                let placeholder = stack[1].id;
                stack[1].id = add_row(&mut elems, row, stack[0].id);
                // 本文の直下の字も、控えではなく `<body>` の行（クラスや属性を持つ）を指す。
                if cur_elem == placeholder {
                    cur_elem = stack[1].id;
                }
            }
        } else if !is_void && stack.len() < MAX_ELEMENT_DEPTH {
            let id = if opts.build_blocks {
                let row = if adds_row {
                    elem.clone()
                } else {
                    std::mem::take(&mut elem)
                };
                add_row(&mut elems, row, stack.last().map_or(html_row, |o| o.id))
            } else {
                ElemId::default()
            };
            let mut ruby_mark = None;
            if opts.mark_empty && opts.build_blocks && !matches!(&*name, "ruby" | "rp" | "rtc") {
                let at = ruby.len().saturating_sub(1);
                if let Some(open) = ruby.last_mut() {
                    let starts_part = matches!(&*name, "rt" | "rb");
                    // `rt`・`rb` は、前の `rt`・`rb` の終わりのタグを省ける。
                    if starts_part {
                        open.close_marks();
                    }
                    let rt = name == "rt" || (open.in_rt && name != "rb");
                    let start = open.len(rt);
                    ruby_mark = open.mark(id, rt, start, usize::MAX).map(|mark| (at, mark));
                }
            }
            stack.push(Open {
                id,
                tag: name.clone(),
                inlines: current.len(),
                blocks: blocks.len(),
                ruby_mark,
                link: OnceCell::new(),
            });
            if ruby_mark.is_some() {
                if let Some(open) = ruby.last_mut().filter(|r| !r.in_rt) {
                    if !matches!(&*name, "rt" | "rb") {
                        open.run(context(&elems, &stack, chapter_href));
                    }
                }
            }
        }

        match &*name {
            "ruby" => {
                parts.see(&name, closing, self_closing);
                if closing {
                    if let Some(mut open) = ruby.pop() {
                        open.close_marks();
                        origins.append(blocks.len(), current.len(), &mut open.sources);
                        let pairs = open.take_pairs();
                        let (rt, rt_runs) = std::mem::take(&mut open.rt).finish();
                        if rt.is_empty() {
                            let from = current.len();
                            open.push_base(&mut current, opts.mark_empty);
                            if current.len() == from {
                                current.push(Inline::Text {
                                    plain: open.plain,
                                    text: String::new(),
                                    ctx: open.ctx,
                                    char_offset: 0,
                                });
                            }
                        } else {
                            let divisions = RubyDivisions {
                                base: open.take_base_runs(),
                                rt: rt_runs,
                                breaks: std::mem::take(&mut open.breaks),
                                pairs,
                            };
                            let runs = RubyRuns::new(divisions, open.ctx.link.as_deref());
                            let OpenRuby {
                                base,
                                plain,
                                ctx,
                                marks,
                                ..
                            } = open;
                            elems.set_ruby_marks(ctx.elem, marks);
                            current.push(Inline::Ruby {
                                plain,
                                base,
                                rt: rt.into_boxed_str(),
                                ctx,
                                runs,
                                char_offset: 0,
                            });
                        }
                    }
                } else if !self_closing && ruby.len() < MAX_ELEMENT_DEPTH {
                    // 外側の親の字を先に行内にするときは、その出どころも先に移す。
                    if let Some(outer) = ruby.last_mut().filter(|r| !r.in_rt) {
                        origins.append(blocks.len(), current.len(), &mut outer.sources);
                    }
                    // A ruby opened inside another one: the text the outer
                    // one collected so far stays in front of it, as plain
                    // text, so the reading order is kept and the outer
                    // reading only covers the text after the inner ruby.
                    if let Some(outer) = ruby.last_mut().filter(|r| !r.in_rt) {
                        // 前の字を出すので、控えた範囲は合わなくなる。
                        outer.clear_marks();
                        if !outer.base.is_empty() {
                            outer.push_base(&mut current, opts.mark_empty);
                        }
                    }
                    // 積めた `ruby` の要素はスタックの末尾。深さの上限で積めなければ、その上。
                    let depth =
                        stack.len() - usize::from(stack.last().is_some_and(|o| o.tag == "ruby"));
                    ruby.push(OpenRuby {
                        base: String::new(),
                        plain: pre_mask(&stack),
                        rt: Reading::default(),
                        base_chars: 0,
                        base_ink: false,
                        rt_chars: 0,
                        in_rt: false,
                        open_rb: None,
                        ctx: context(&elems, &stack, chapter_href),
                        depth,
                        start: lexeme.start,
                        sources: Vec::new(),
                        marks: Vec::new(),
                        open: Vec::new(),
                        runs: Vec::new(),
                        breaks: Vec::new(),
                        pairs: Pairing::default(),
                    });
                    // ルビの印は、中の画像や改行より前に置く。親の字は、後で `ruby` の行内に付く。
                    origins.push(blocks.len(), current.len(), Part::anchor(lexeme.start));
                } else {
                    origins.push(blocks.len(), current.len(), Part::anchor(lexeme.start));
                }
            }
            "rt" | "rp" | "rtc" | "rb" => {
                // rp: fallback parentheses. rtc: a second ruby
                // annotation (e.g. romaji) — the core renders
                // one reading, and the extra annotation must
                // not pollute the base text / plain text.
                parts.see(&name, closing, self_closing);
                if let Some(open) = ruby.last_mut() {
                    // 読みの区間はタグで区切れる（`<rt>` ごとの前後の空白を落とす）。
                    open.rt.flush();
                    open.end_part();
                    open.in_rt = parts.rt;
                    // 前の `rt` を閉じた後に、この `rb` の入る組の番号が決まる。
                    if &*name == "rb" && !closing {
                        open.open_rb = Some(open.base_chars);
                        let pair = open.pairs.next_base();
                        let mark = stack
                            .last()
                            .filter(|o| o.tag == name)
                            .and_then(|o| o.ruby_mark);
                        if let Some(mark) = mark.and_then(|(_, at)| open.marks.get_mut(at)) {
                            mark.pair = pair;
                        }
                    }
                }
            }
            "picture" => {
                if closing {
                    picture_source = None;
                    picture_plain = None;
                }
            }
            "source" => {
                // 読み上げの木は、`audio`・`video` の直下の `source` の行を読む。
                if !closing
                    && opts.mark_places
                    && opts.build_blocks
                    && stack
                        .last()
                        .is_some_and(|o| matches!(&*o.tag, "audio" | "video"))
                {
                    let parent = context(&elems, &stack, chapter_href).elem;
                    add_row(&mut elems, elem.clone(), parent);
                }
                // `<picture>` の中の、読める種類で `media` の合う最初の `source` を選ぶ。
                if !closing && picture_plain.is_none() && stack.iter().any(|o| o.tag == "picture") {
                    // `media` のある `source` は、評価できる読み（組版）でだけ選べる。
                    let media = tag_attr(tag, "media");
                    let media_ok = media
                        .as_deref()
                        .is_none_or(|query| opts.media.is_some_and(|screen| screen.matches(query)));
                    let type_ok =
                        tag_attr(tag, "type").is_none_or(|t| crate::css::supported_image_type(&t));
                    if type_ok {
                        let candidate = media_attr(tag, "srcset")
                            .and_then(|set| srcset_pick(&set))
                            .filter(names_an_image)
                            .map(|url| ("srcset", url))
                            .or_else(|| {
                                media_attr(tag, "src")
                                    .filter(names_an_image)
                                    .map(|url| ("src", url.into_owned()))
                            });
                        if media_ok && picture_source.is_none() {
                            picture_source.clone_from(&candidate);
                        }
                        if media.is_none() {
                            picture_plain = candidate;
                        }
                    }
                }
            }
            "img" | "image" => {
                if !closing {
                    origins.push(blocks.len(), current.len(), Part::anchor(lexeme.start));
                    let attr = |name| {
                        media_attr(tag, name)
                            .filter(names_an_image)
                            .map(Cow::into_owned)
                    };
                    // `media` のある `source` は、ほかに行き先があるときの差し替えだけにする。
                    // 画像があるかどうか（本文の字の位置）が、読み方で変わらないようにする。
                    // 閉じない `picture` で選んだものを、その外の `img` に持ち越さない。
                    let in_picture = stack.iter().any(|o| o.tag == "picture");
                    let chosen = picture_source.take().filter(|_| in_picture);
                    if let Some((attribute, src)) = picture_plain
                        .take()
                        .filter(|_| in_picture)
                        .or_else(|| {
                            media_attr(tag, "srcset")
                                .and_then(|set| srcset_pick(&set))
                                .filter(names_an_image)
                                .map(|url| ("srcset", url))
                        })
                        .or_else(|| attr("src").map(|url| ("src", url)))
                        .or_else(|| attr("xlink:href").map(|url| ("href", url)))
                        .or_else(|| attr("href").map(|url| ("href", url)))
                        // 読み込みを遅らせる書き方の画像。ほかの行き先が無いときだけ引く。
                        .or_else(|| attr("data-src").map(|url| ("data-src", url)))
                        .map(|plain| chosen.unwrap_or(plain))
                    {
                        let mut ctx = context(&elems, &stack, chapter_href);
                        if opts.build_blocks {
                            ctx.elem = add_row(&mut elems, elem.clone(), ctx.elem);
                        }
                        let (src, outside) = if opts.build_blocks {
                            image_source(chapter_href, elems.base.as_deref(), attribute, &src)
                        } else {
                            (String::new(), false)
                        };
                        let data = outside && is_data_url(&src);
                        // `data:` は読んだ時に短い名前にする。URL は要素の表が持つ。
                        let src = if data { elems.name_data_url(&src) } else { src };
                        let deferred = data
                            .then(|| attr("data-src"))
                            .flatten()
                            .map(|value| {
                                resource(elems.base.as_deref(), "data-src", &value).into_owned()
                            })
                            .filter(|value| !is_outside_url(value))
                            .map(|value| resolve(chapter_href, &value).into_boxed_str());
                        current.push(Inline::Image {
                            src,
                            outside,
                            deferred,
                            alt: if opts.build_blocks {
                                tag_attr(tag, "alt").unwrap_or_default().into_owned()
                            } else {
                                String::new()
                            },
                            ctx,
                            char_offset: 0,
                        });
                    }
                }
            }
            "br" => {
                if !(closing && closes_br) {
                    // ルビの読みの中の改行は、読みの字にして、本文の字に数えない。
                    if let Some(open) = ruby.last_mut().filter(|open| open.in_rt) {
                        open.line_break();
                    } else {
                        let mut elem_row = context(&elems, &stack, chapter_href).elem;
                        if opts.build_blocks {
                            // 兄弟の並びで `<br>` を選ぶ指定があれば、行を使い回さない。
                            let bare = tag.trim_end_matches('/').split_whitespace().count() == 1
                                && !opts.relations.is_some_and(|rel| rel.br_order);
                            let parent = elem_row;
                            elem_row = match bare_br_rows.get(&parent) {
                                Some(&row) if bare => row,
                                _ => {
                                    let row = add_row(&mut elems, elem.clone(), parent);
                                    if bare && row != parent {
                                        bare_br_rows.insert(parent, row);
                                    }
                                    row
                                }
                            };
                        }
                        if let Some(open) = ruby.last_mut() {
                            if origins.is_on() {
                                open.sources.push(Part::added(lexeme.start, 1));
                            }
                            open.base_break(elem_row);
                        } else {
                            origins.push(blocks.len(), current.len(), Part::added(lexeme.start, 1));
                            current.push(Inline::Break {
                                elem: elem_row,
                                char_offset: 0,
                            });
                        }
                    }
                }
                after_br = !closing && !self_closing;
            }
            "hr" => {
                // Thematic break. The inline is an empty text that marks the
                // place: the layout draws the rule from the element's style,
                // and it adds no character (not even a block separator) to
                // the chapter text, so offsets are the same with or without
                // it. Between blocks the mark gets a block of its own, so the
                // rule takes the element's margins; inside running text it
                // stays in the block, so the text around it is not split.
                let known = blank_prefix.get();
                let blank = known
                    + current[known..]
                        .iter()
                        .take_while(|i| is_blank_text(i))
                        .count();
                blank_prefix.set(blank);
                let alone = blank == current.len();
                if alone {
                    let before = blocks.len();
                    flush(&mut blocks, &cur_tag, &cur_class, cur_elem, &mut current);
                    if origins.is_on() && blocks.len() > before {
                        split_by_rule.push(before);
                    }
                }
                let mut ctx = context(&elems, &stack, chapter_href);
                if opts.build_blocks {
                    ctx.elem = add_row(&mut elems, elem.clone(), ctx.elem);
                }
                let rule_elem = ctx.elem;
                current.push(Inline::Text {
                    plain: pre_mask(&stack),
                    text: String::new(),
                    ctx,
                    char_offset: 0,
                });
                if alone {
                    // The element's own `id` points at its block, not at the
                    // blank text before it.
                    if let (Some(id), Some(mark)) =
                        (attrs.id().map(Cow::into_owned), anchor_marks.last_mut())
                    {
                        if mark.0 == id {
                            *mark = (id, blocks.len(), 0);
                        }
                    }
                    // 閉じタグ（`</hr>`）は印を足していないので、前の物の印を動かさない。
                    if let Some(mark) = object_marks.last_mut().filter(|_| !closing) {
                        *mark = (narrow(blocks.len()), 0);
                    }
                    rule_blocks.push(blocks.len());
                    if origins.is_on() {
                        split_by_rule.push(blocks.len());
                    }
                    flush(
                        &mut blocks,
                        "hr",
                        &attrs.class().map(Cow::into_owned),
                        rule_elem,
                        &mut current,
                    );
                }
            }
            "wbr" => {
                // Break opportunity: zero-width space, which the
                // line breaker may split at without painting.
                let mut ctx = context(&elems, &stack, chapter_href);
                if opts.build_blocks {
                    ctx.elem = add_row(&mut elems, elem.clone(), ctx.elem);
                }
                origins.push(blocks.len(), current.len(), Part::added(lexeme.start, 1));
                current.push(Inline::Text {
                    plain: pre_mask(&stack),
                    text: "\u{200b}".to_string(),
                    ctx,
                    char_offset: 0,
                });
            }
            "q" => {
                // Inline quotation: paint the quote marks the
                // element implies (CSS `quotes` customisation is
                // approximated with Japanese corner brackets in
                // vertical text via vert glyphs, curly otherwise
                // is not distinguished here).
                let mut ctx = context(&elems, &stack, chapter_href);
                if opts.build_blocks {
                    ctx.elem = add_row(&mut elems, elem.clone(), ctx.elem);
                }
                origins.push(blocks.len(), current.len(), Part::added(lexeme.start, 1));
                current.push(Inline::Text {
                    plain: pre_mask(&stack),
                    text: if closing { "」" } else { "「" }.to_string(),
                    ctx,
                    char_offset: 0,
                });
            }
            "video" if !closing => {
                // No playback in this core; the poster frame is
                // the readable stand-in, fallback text follows
                // as normal inlines.
                if let Some(poster) = media_attr(tag, "poster").filter(names_an_image) {
                    let mut ctx = context(&elems, &stack, chapter_href);
                    if opts.build_blocks {
                        ctx.elem = add_row(&mut elems, elem.clone(), ctx.elem);
                    }
                    let (mut src, outside) = if opts.build_blocks {
                        image_source(chapter_href, elems.base.as_deref(), "poster", &poster)
                    } else {
                        (String::new(), false)
                    };
                    if outside && is_data_url(&src) {
                        src = elems.name_data_url(&src);
                    }
                    current.push(Inline::Image {
                        src,
                        outside,
                        deferred: None,
                        alt: if opts.build_blocks {
                            tag_attr(tag, "aria-label")
                                .filter(|label| !label.trim().is_empty())
                                .unwrap_or_default()
                                .into_owned()
                        } else {
                            String::new()
                        },
                        ctx,
                        char_offset: 0,
                    });
                }
            }
            "input" if !closing => {
                // Form controls are not interactive here; show
                // the value/placeholder so the text is not lost.
                // Hidden inputs carry no reader-visible text.
                let hidden =
                    tag_attr(tag, "type").is_some_and(|t| t.eq_ignore_ascii_case("hidden"));
                if !hidden {
                    if let Some(value) =
                        tag_attr(tag, "value").or_else(|| tag_attr(tag, "placeholder"))
                    {
                        if !value.is_empty() {
                            let mut ctx = context(&elems, &stack, chapter_href);
                            if opts.build_blocks {
                                ctx.elem = add_row(&mut elems, elem.clone(), ctx.elem);
                            }
                            origins.push(
                                blocks.len(),
                                current.len(),
                                Part::added(lexeme.start, value.chars().count()),
                            );
                            current.push(Inline::Text {
                                plain: pre_mask(&stack),
                                text: value.into_owned(),
                                ctx,
                                char_offset: 0,
                            });
                        }
                    }
                }
            }
            // Table cells: separate with a full-width space so cell
            // text does not run together (rows are blocks).
            "td" | "th" if closing => {
                // Cell context must include the cell element itself
                // for its border/background; the stack has already
                // popped it, so append it back.
                let mut ctx = context(&elems, &stack, chapter_href);
                if opts.build_blocks {
                    // The closing tag carries no attributes; use the
                    // opening element so colspan/rowspan survive. 開いていた行は、閉じたあとの
                    // 鎖の末尾の子なので、そのまま鎖の末尾にできる。
                    ctx.elem = match popped {
                        Some(open) => open,
                        None => add_row(&mut elems, elem.clone(), ctx.elem),
                    };
                }
                origins.push(blocks.len(), current.len(), Part::added(lexeme.start, 1));
                current.push(Inline::CellEnd {
                    ctx,
                    char_offset: 0,
                });
            }
            _ if BLOCK_TAGS.contains(&&*name) => {
                flush(&mut blocks, &cur_tag, &cur_class, cur_elem, &mut current);
                if origins.is_on() {
                    block_edges.push(blocks.len());
                }
                if opts.build_blocks {
                    if closing {
                        cur_tag = Cow::Borrowed("body");
                        cur_class = None;
                        cur_elem = stack.last().map_or(html_row, |o| o.id);
                    } else {
                        cur_tag = name.clone();
                        cur_class = attrs.class().map(Cow::into_owned);
                        cur_elem = stack.last().map_or(html_row, |o| o.id);
                    }
                }
            }
            _ => {}
        }
    }
    // 最後のタグの後ろの字は、根の要素がまだ閉じていないとき（章が途中で終わっている）は本文にする。
    // 根が閉じた後ろの字と、空白だけの字は、`<` を含むか、前に CDATA の区画の字があるときだけ。
    let mut rest = Cow::Borrowed(lexer.rest());
    let cut_off = root.is_open() && !rest.bytes().all(|b| b.is_ascii_whitespace());
    if !truncated
        && !enough
        && skip_depth == 0
        && !parts.hidden()
        && (cut_off || !pending.is_empty() || rest.contains('<'))
    {
        let mut from = xhtml.len() - lexer.rest().len();
        if after_pre_start && pending.is_empty() {
            let stripped = without_leading_newline(rest.to_string());
            from = past_newline(xhtml, from, &rest, &stripped);
            rest = Cow::Owned(stripped);
        }
        let rest = decode_entities(&rest);
        let mut sources = if origins.is_on() {
            origins.take_waiting(text_parts(&source_map, xhtml, from, xhtml.len(), &rest))
        } else {
            Vec::new()
        };
        pending.push_str(&rest);
        if let Some(open) = ruby.last_mut() {
            let ctx = context(&elems, &stack, chapter_href);
            if open.in_rt {
                open.rt_run(ctx);
            } else {
                open.run(ctx);
            }
            open.push(&pending);
            if !open.in_rt {
                open.sources.append(&mut sources);
            }
        } else {
            origins.append(blocks.len(), current.len(), &mut sources);
            current.push(Inline::Text {
                plain: pre_mask(&stack),
                text: pending,
                ctx: context(&elems, &stack, chapter_href),
                char_offset: 0,
            });
        }
    }
    close_ruby(
        &mut ruby,
        0,
        &mut current,
        blocks.len(),
        &mut origins,
        &mut elems,
        opts.mark_empty,
    );
    flush(&mut blocks, &cur_tag, &cur_class, cur_elem, &mut current);

    // Assign char offsets and build plain text. Blocks without
    // countable content (whitespace-only) neither emit a separator nor
    // advance the offset; they are dropped afterwards.
    let has_content = |b: &Block| {
        !is_blank_line_block(&b.inlines)
            && b.inlines.iter().any(|i| match i {
                // 空白を保つ要素の中の空白は字。
                Inline::Text { text, plain, .. } => {
                    !is_collapsible_blank(text) || (plain.is_preformatted() && !text.is_empty())
                }
                Inline::Ruby { .. }
                | Inline::Break { .. }
                | Inline::Image { .. }
                | Inline::Math { .. }
                | Inline::Svg { .. }
                | Inline::CellEnd { .. } => true,
            })
    };
    let mut plain_text = String::new();
    let mut pos = 0usize;
    let mut first = true;
    let mut hints = Vec::new();
    // 本文の印は、塊を返す読みと、見出しの位置や出どころを調べる読みだけが後で使う。
    let keep_masks =
        opts.keep_blocks || opts.build_blocks || !heading_marks.is_empty() || origins.is_on();
    // pos_at[block][inline] = char offset; extra slot for end-of-block.
    let mut pos_at: Vec<Vec<usize>> = Vec::with_capacity(blocks.len());
    for block in &mut blocks {
        let mut positions = Vec::with_capacity(block.inlines.len() + 1);
        if has_content(block) {
            if !first {
                if opts.build_plain_text {
                    plain_text.push('\n');
                }
                pos += 1;
            }
            first = false;
            let out = opts.build_plain_text.then_some(&mut plain_text);
            mask_block(
                &mut block.inlines,
                &mut hints,
                keep_masks,
                out,
                |out, inline, count| {
                    positions.push(pos);
                    match inline {
                        Inline::Text { char_offset, .. }
                        | Inline::Ruby { char_offset, .. }
                        | Inline::Math { char_offset, .. } => {
                            *char_offset = pos;
                            pos += count;
                        }
                        Inline::Image { char_offset, .. } | Inline::Svg { char_offset, .. } => {
                            *char_offset = pos
                        }
                        Inline::Break { char_offset, .. } => {
                            *char_offset = pos;
                            if let Some(out) = out {
                                out.push('\n');
                            }
                            pos += 1;
                        }
                        Inline::CellEnd { char_offset, .. } => {
                            *char_offset = pos;
                            if let Some(out) = out {
                                out.push('\u{3000}');
                            }
                            pos += 1;
                        }
                    }
                },
            );
        } else {
            for inline in &mut block.inlines {
                positions.push(pos);
                match inline {
                    Inline::Text { char_offset, .. }
                    | Inline::Ruby { char_offset, .. }
                    | Inline::Image { char_offset, .. }
                    | Inline::Math { char_offset, .. }
                    | Inline::Svg { char_offset, .. }
                    | Inline::Break { char_offset, .. }
                    | Inline::CellEnd { char_offset, .. } => *char_offset = pos,
                }
            }
        }
        positions.push(pos);
        pos_at.push(positions);
    }

    // A rule between blocks has no character of its own: a position on it
    // is where the text after it starts, as for the rule's own place on the
    // page. (With nothing after it, it stays at the end.)
    {
        let mut pending = rule_blocks.iter().rev().peekable();
        let mut next_start: Option<usize> = None;
        for idx in (0..blocks.len()).rev() {
            if has_content(&blocks[idx]) {
                next_start = pos_at[idx].first().copied();
            } else if pending.peek().is_some_and(|&&b| b == idx)
                || is_blank_line_block(&blocks[idx].inlines)
                || opts.mark_places
                    && empty_marks
                    && blocks[idx].inlines.iter().any(|i| is_place_mark(&elems, i))
            {
                if pending.peek().is_some_and(|&&b| b == idx) {
                    pending.next();
                }
                if let Some(start) = next_start {
                    pos_at[idx].iter_mut().for_each(|p| *p = start);
                    for inline in &mut blocks[idx].inlines {
                        if let Inline::Text { char_offset, .. } = inline {
                            *char_offset = start;
                        }
                    }
                }
            }
        }
    }

    let mut moved = Vec::new();
    if !object_marks.is_empty() {
        moved.resize(blocks.len(), None);
        let mut next_start = pos;
        for (idx, block) in blocks.iter().enumerate().rev() {
            if has_content(block) {
                next_start = pos_at[idx].first().copied().unwrap_or(next_start);
            } else {
                moved[idx] = Some(next_start);
            }
        }
    }
    let objects = object_places(&object_marks, &pos_at, &moved, pos);

    let mut anchors = HashMap::new();
    for (id, block_idx, inline_idx) in anchor_marks {
        let offset = pos_at
            .get(block_idx)
            .and_then(|positions| {
                positions
                    .get(inline_idx)
                    .copied()
                    .or_else(|| positions.last().copied())
            })
            .unwrap_or(pos);
        anchors.entry(id).or_insert(offset);
    }

    let semantics = if opts.build_semantics {
        let offsets: Vec<usize> = semantic_marks
            .iter()
            .map(|&(_, _, _, block_idx, inline_idx)| {
                pos_at
                    .get(block_idx)
                    .and_then(|positions| {
                        positions
                            .get(inline_idx)
                            .copied()
                            .or_else(|| positions.last().copied())
                    })
                    .unwrap_or(pos)
            })
            .collect();
        // A mark on a container element can land on the
        // block separator before its first content; step
        // over it so the offset points at the content.
        let on_break = line_breaks_at(&plain_text, &offsets);
        semantic_marks
            .into_iter()
            .zip(offsets.into_iter().zip(on_break))
            .map(
                |((types, tag, id, _, _), (offset, on_break))| SemanticEntry {
                    types,
                    tag,
                    id,
                    char_offset: CharOffset::new(offset + usize::from(on_break)),
                },
            )
            .collect()
    } else {
        Vec::new()
    };

    if let Some(trace) = trace {
        let content: Vec<bool> = blocks.iter().map(has_content).collect();
        // `<hr>` で分かれただけの塊は、続きの塊が数えられるなら、同じ続きとして位置の手がかりに使う。
        // 位置は続きの塊の始まり。
        let mut near_content = content.clone();
        let mut near_positions = pos_at.clone();
        for &block in split_by_rule.iter().rev() {
            let next = block + 1;
            if near_content.get(next) == Some(&true)
                && !content[block]
                && block_edges.binary_search(&next).is_err()
            {
                near_content[block] = true;
                let start = near_positions[next].first().copied().unwrap_or(pos);
                near_positions[block].iter_mut().for_each(|p| *p = start);
            }
        }
        *trace = origins.finish(
            &blocks,
            xhtml,
            &near_positions,
            &content,
            &near_content,
            pos,
        );
        for run in trace.iter_mut() {
            run.src = source_map.source(run.src);
        }
    }

    let headings = heading_offsets(&heading_marks, &blocks, pos);

    let mut places = Vec::new();
    if opts.build_blocks {
        let mut kept = 0;
        blocks.retain(|b| {
            let keep = has_content(b)
                || is_blank_line_block(&b.inlines)
                || b.inlines.iter().any(|i| is_rule_mark(&elems, i));
            if keep {
                kept += 1;
            } else if opts.mark_places {
                for inline in &b.inlines {
                    if let Inline::Text {
                        ctx, char_offset, ..
                    } = inline
                    {
                        if is_place_mark(&elems, inline) {
                            places.push((kept, ctx.elem, *char_offset as u32));
                        }
                    }
                }
            }
            keep
        });
    } else if !opts.keep_blocks {
        blocks.clear();
    }
    ParsedChapter {
        has_ids: root_has_id || !anchors.is_empty(),
        has_references: tree.as_ref().is_some_and(|tree| tree.has_references),
        places,
        objects,
        blocks,
        elems,
        plain_text,
        anchors,
        semantics,
        headings,
    }
}

/// 見出しの印を、そこから後ろの最初の見える字の文字位置にする。見える字が無ければ章の終わり。
///
/// 後ろの印から順に、次の印の塊の手前までを読むので、時間は塊と印の数に比例する。
fn heading_offsets(marks: &[(usize, usize)], blocks: &[Block], end: usize) -> Vec<(usize, usize)> {
    let mut offsets = vec![(0, end); marks.len()];
    let mut next = (blocks.len(), end);
    for (index, &(tag, block)) in marks.iter().enumerate().rev() {
        let until = next.0.min(blocks.len());
        let found = blocks
            .get(block..until)
            .into_iter()
            .flatten()
            .flat_map(|b| &b.inlines)
            .find_map(first_visible);
        let offset = found.unwrap_or(next.1);
        offsets[index] = (tag, offset);
        next = (block, offset);
    }
    offsets
}

/// 行内の最初の見える字の文字位置。画像と式は、その位置。
fn first_visible(inline: &Inline) -> Option<usize> {
    let after_blank = |text: &str, plain: &PlainMask, offset: usize| {
        let rest = text.trim_start();
        (!rest.is_empty()).then(|| {
            let blank = text[..text.len() - rest.len()].chars().count();
            offset + plain.counted(text).take(blank).filter(|&c| c).count()
        })
    };
    match inline {
        Inline::Text {
            text,
            plain,
            char_offset,
            ..
        } => after_blank(text, plain, *char_offset),
        Inline::Ruby {
            base,
            plain,
            char_offset,
            ..
        } => after_blank(base, plain, *char_offset),
        Inline::Image { char_offset, .. }
        | Inline::Math { char_offset, .. }
        | Inline::Svg { char_offset, .. } => Some(*char_offset),
        Inline::Break { .. } | Inline::CellEnd { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_breaks_at_answers_in_the_order_asked() {
        let text = "あ\nい\n";
        assert_eq!(
            line_breaks_at(text, &[3, 1, 1, 0, 4, 2, 99]),
            [true, true, true, false, false, false, false]
        );
        assert!(line_breaks_at(text, &[]).is_empty());
        assert_eq!(line_breaks_at("", &[0]), [false]);
    }

    /// 大きい `colspan`・`rowspan` は、0 に回り込まず、64 と 65,534 に切る。
    #[test]
    fn a_large_span_is_cut_and_does_not_wrap_around() {
        for span in [65, 256, 512, 100_000] {
            let xhtml = format!(
                "<html><body><table><tr><td colspan=\"{span}\" rowspan=\"{span}\">a</td></tr></table></body></html>"
            );
            let (_, elems, _) = crate::html::parse_blocks_for_layout(
                &xhtml,
                "a.xhtml",
                crate::css::SelectorRelations::default(),
                false,
            );
            let cell = elems.last_with_tag("td").expect("a cell");
            let cell = *elems.chain(cell).refs().last().expect("the cell itself");
            let rows = u16::try_from(span.min(65_534)).unwrap();
            assert_eq!((cell.colspan, cell.rowspan), (64, rows), "{span}");
        }
    }
}
