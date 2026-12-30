//! 組版が足す、本文でない字（`::before`・`::after`、`content` の置き換え、行頭の印、引用符）を、
//! 字を組まずに章の順で集める。
//!
//! 字を作る決まりは組版の関数をそのまま呼ぶ。たどる順（どの塊を飛ばすか、counter をいつ進めるか）
//! だけを組版（`chapter_segments`）と合わせて書いてあるので、そちらを変える時はここも変える。
//! 組版の字形と同じになることは、くじで作った章のテストで確かめる。
// 組版の箱の木が入ったら、箱と字をたどる形に置き換える。木の側は、この入り口の返す並びだけを読む。

use super::*;

/// 生成した字の置き場（[`Collected::text`]）の中の範囲。
pub(crate) type Span = (u32, u32);

/// 章の生成した字。字は 1 本の置き場に入れ、1 つ分は範囲だけを持つ。
#[derive(Default)]
pub(crate) struct Collected {
    /// 章の順の並び。[`CHUNK`] 個ごとに分け、使う側が前から手放せるようにする。
    pub(crate) pieces: Vec<Vec<Generated>>,
    pub(crate) text: String,
}

/// [`Collected::pieces`] の 1 つに入れる数。
const CHUNK: usize = 4096;

/// 生成した字の 1 つ分。`block` 番目の塊の、`inline` 番目の行内の前に置く（`inline` が塊の行内の
/// 数なら、塊の終わり）。
pub(crate) struct Generated {
    pub(crate) block: u32,
    pub(crate) inline: u32,
    /// `inline` 番目のルビの親の字の中の物。`piece` の `at` が、ルビの中の位置。
    pub(crate) in_ruby: bool,
    pub(crate) piece: Piece,
}

/// 生成した字の種類。`at` は本文の字の位置。
pub(crate) enum Piece {
    /// `elem` の生成した字。
    Text {
        elem: ElemId,
        at: u32,
        text: Span,
        /// `content` の `/` の後ろの、読み上げる代わりの文。空は、読まない飾り。
        alt: Option<Span>,
        invisible: bool,
    },
    /// 擬似要素の `content` の、画面に絵の出る `url()`。
    Picture {
        elem: ElemId,
        at: u32,
        alt: Option<Span>,
        invisible: bool,
    },
    /// 項目（`li`）の印と番号。`alt` は印の `content` の代わりの文。
    Item {
        elem: ElemId,
        at: u32,
        marker: Option<Span>,
        number: Option<i64>,
        alt: Option<Span>,
    },
    /// 次の行内の字（読み取りが `q` に置いた「」）は、画面では出ない。
    Replaced,
}

/// 置き場の `from` から終わりまでの範囲。置き場は字の上限の内なので、`u32` に収まる。
fn span_from(text: &str, from: usize) -> Span {
    (from as u32, text.len() as u32)
}

fn span_str(text: &str, (from, to): Span) -> &str {
    &text[from as usize..to as usize]
}

/// `value` を置き場に足して、その範囲を返す。
fn keep(text: &mut String, value: &str) -> Span {
    let from = text.len();
    text.push_str(value);
    span_from(text, from)
}

/// 章の生成した字を、章の順に返す。`blocks` と `elems` は、同じ章の読み取りの結果。`styles` の
/// 解いたスタイルと照合の仕事の残りを使うので、表示の判定と同じ解き方になる。2 つ目は、超えて
/// 落とした物のある上限。
pub(crate) fn generated_of(
    book: &Book,
    blocks: &[Block],
    elems: &ElemTable,
    styles: &mut HiddenStyles,
    settings: &LayoutSettings,
    shared: &RunShared,
) -> (Collected, Vec<Limit>) {
    let state = RunState::new(&shared.limits);
    if let Some(first) = blocks.first() {
        styles.ensure_root(elems, first.elem);
    }
    let resolve_ctx = styles.context(&styles.state);
    let css = &*styles.css;
    let root_default = std::sync::Arc::clone(&styles.root_default);
    let mut walk = Walk {
        book,
        elems,
        css,
        resolve_ctx: &resolve_ctx,
        root_default,
        cache: &mut styles.cache,
        image_cache: ImageCache::new(&state.reads, shared),
        has_before: css.has_pseudo("before"),
        has_after: css.has_pseudo("after"),
        has_marker: css.has_pseudo("marker"),
        ruby_visible: settings.ruby_visible,
        list_numbers: list_numbers::ListNumbers::default(),
        counters: HashMap::new(),
        quotes_open: 0,
        counter_applied: std::collections::HashSet::new(),
        out: Vec::new(),
        text: String::new(),
        kept: 0,
        budget: shared.limits.items,
        over: false,
        pending_mark: false,
        block: 0,
        in_ruby: false,
        rows: Vec::new(),
        refs: Vec::new(),
    };
    // 字も擬似要素も無ければ、項目のある塊だけを見ればよい。
    let every_block = walk.has_before
        || walk.has_after
        || walk.has_marker
        || css.replaces_content()
        // `q` は行内なので、塊の鎖には現れない。
        || elems.seen().q
        || elems.seen().style_content;
    for (index, block) in blocks.iter().enumerate() {
        if shared.cancelled() {
            break;
        }
        // 字の上限に届いた後は、項目の番号だけを数え続ける。1 つの一覧で番号の決まりを変えない。
        if (!every_block || walk.over) && !elems.chain(block.elem).any(|e| e.tag == "li") {
            continue;
        }
        walk.block = index as u32;
        if walk.over {
            walk.number_only(block);
        } else {
            walk.block(block);
        }
    }
    let mut limits = Vec::new();
    if walk.over {
        limits.push(Limit::GeneratedText);
    }
    if counter_names_left_out(&walk.counters) {
        limits.push(Limit::CounterNames);
    }
    let collected = Collected {
        pieces: walk.out,
        text: walk.text,
    };
    (collected, limits)
}

/// 字を置く場所。塊の `inline` 番目の行内の前で、本文の位置は `at`。
#[derive(Clone, Copy)]
struct Spot {
    inline: usize,
    at: usize,
}

struct Walk<'a, 'r> {
    book: &'a Book,
    elems: &'a ElemTable,
    css: &'a StyleSheet,
    resolve_ctx: &'a ResolveContext<'r>,
    root_default: std::sync::Arc<ComputedStyle>,
    cache: &'a mut StyleCache,
    image_cache: ImageCache<'a>,
    has_before: bool,
    has_after: bool,
    has_marker: bool,
    ruby_visible: bool,
    list_numbers: list_numbers::ListNumbers,
    counters: HashMap<String, Vec<i64>>,
    quotes_open: usize,
    counter_applied: std::collections::HashSet<u32>,
    out: Vec<Vec<Generated>>,
    /// 生成した字の置き場。
    text: String,
    /// 置き場のうち、置いた 1 つ分が使う所の終わり。
    kept: usize,
    /// 生成した字の残りの上限（字の数に、字の 1 つ分ごとの 1 を足したもの）。
    budget: usize,
    /// 上限を超える 1 つ分が来て、生成をやめたか。
    over: bool,
    /// かぎを置き換える `q::before`・`q::after` の字を、まだ置いていない。
    pending_mark: bool,
    block: u32,
    in_ruby: bool,
    /// 塊の鎖の行と要素。塊ごとに確保し直さない。
    rows: Vec<ElemId>,
    refs: Vec<&'a ElemRef>,
}

/// 塊の中の開いた行内の要素。
struct Opened {
    id: ElemId,
    style: std::sync::Arc<ComputedStyle>,
    hidden: bool,
    counters: CounterDepths,
}

impl<'a> Walk<'a, '_> {
    fn style(&mut self, id: ElemId) -> std::sync::Arc<ComputedStyle> {
        resolve_cached(
            self.cache,
            self.elems,
            self.css,
            self.resolve_ctx,
            &self.root_default,
            id,
        )
    }

    fn push(&mut self, inline: usize, mut piece: Piece) {
        let chars = |span: Span| span_str(&self.text, span).chars().count();
        let alt_cost = |alt: &Option<Span>| alt.map_or(0, |a| 1 + chars(a));
        // 上限に届いた後の範囲は、消した字を指しうるので数えない。
        let cost = (!self.over).then(|| match &piece {
            Piece::Text { text, alt, .. } => 1 + chars(*text) + alt_cost(alt),
            Piece::Picture { alt, .. } => 1 + alt_cost(alt),
            Piece::Item {
                marker: Some(marker),
                alt,
                ..
            } => 1 + chars(*marker) + alt_cost(alt),
            Piece::Item { marker: None, .. } | Piece::Replaced => 0,
        });
        match cost.and_then(|cost| Some((cost, self.budget.checked_sub(cost)?))) {
            Some((cost, left)) => {
                self.budget = left;
                self.kept = self.text.len();
                if cost > 0 {
                    self.pending_mark = false;
                }
            }
            None => {
                // 代わりの字が入らないかぎは、本の字を残す。
                if self.pending_mark && !self.over {
                    if let Some(last) = self.out.last_mut() {
                        if matches!(
                            last.last(),
                            Some(Generated {
                                piece: Piece::Replaced,
                                ..
                            })
                        ) {
                            last.pop();
                        }
                    }
                }
                self.over = true;
                // 落とした字を置き場に残さない。1 つの塊の残りで際限なく伸びうる。
                self.text.truncate(self.kept);
                // 字は落とすが、項目の番号は渡す。
                let Piece::Item { marker, alt, .. } = &mut piece else {
                    return;
                };
                *marker = None;
                *alt = None;
            }
        }
        if self.out.last().is_none_or(|last| last.len() >= CHUNK) {
            self.out.push(Vec::new());
        }
        if let Some(last) = self.out.last_mut() {
            last.push(Generated {
                block: self.block,
                inline: inline as u32,
                in_ruby: self.in_ruby,
                piece,
            });
        }
    }

    /// `content` の字を置く。`display: none` の擬似要素と、値の無いものは何も出さない。
    fn content(&mut self, style: &ComputedStyle, elem: ElemId, q: usize, spot: Spot) {
        let Some(content) = style
            .content
            .as_deref()
            .filter(|c| *c != "normal" && *c != "none")
        else {
            return;
        };
        if style.display_none {
            return;
        }
        let alt = content_alt(
            &mut self.text,
            content,
            self.elems.get(elem),
            &self.counters,
            self.css,
            style,
        );
        let mut alt = AltOnce::new(alt);
        let mut images = Vec::new();
        let from = self.text.len();
        generated_content_into(
            &mut self.text,
            content,
            Some(self.elems.get(elem)),
            &self.counters,
            self.css,
            style,
            Quotes {
                open: &mut self.quotes_open,
                q,
            },
            Some(&mut images),
        );
        if images.is_empty() {
            let drawn = span_from(&self.text, from);
            self.piece_of_text(elem, spot, drawn, alt.take(), style.visibility_hidden);
            return;
        }
        let text = self.text.split_off(from);
        // 読める絵は `Image` の節にし、読めない絵は画面と同じく代わりの字を字に混ぜる。
        let mut drawn = String::new();
        let mut done = 0;
        for (pos, url, image_alt) in images {
            drawn.push_str(&text[done..pos]);
            done = pos;
            let readable = resolve_image_url(
                &url,
                !style.images.as_stored(),
                self.book,
                &mut self.image_cache,
            )
            .is_some();
            if readable {
                if !drawn.is_empty() {
                    self.string(elem, spot, &drawn, alt.take(), style.visibility_hidden);
                    drawn.clear();
                }
                let alt = alt
                    .take()
                    .or_else(|| (!image_alt.is_empty()).then(|| keep(&mut self.text, &image_alt)));
                self.push(
                    spot.inline,
                    Piece::Picture {
                        elem,
                        at: spot.at as u32,
                        alt,
                        invisible: style.visibility_hidden,
                    },
                );
            } else {
                drawn.push_str(&image_alt);
            }
        }
        drawn.push_str(&text[done..]);
        self.string(elem, spot, &drawn, alt.take(), style.visibility_hidden);
    }

    fn string(&mut self, elem: ElemId, spot: Spot, text: &str, alt: Option<Span>, invisible: bool) {
        let text = keep(&mut self.text, text);
        self.piece_of_text(elem, spot, text, alt, invisible);
    }

    /// 置き場の `text` の範囲を、字の 1 つ分にする。
    fn piece_of_text(
        &mut self,
        elem: ElemId,
        spot: Spot,
        text: Span,
        alt: Option<Span>,
        invisible: bool,
    ) {
        let Spot { inline, at } = spot;
        // 画面に字の無い `content` でも、代わりの文があれば読み上げる物。
        if text.0 < text.1 || alt.is_some_and(|(from, to)| from < to) {
            self.push(
                inline,
                Piece::Text {
                    elem,
                    at: at as u32,
                    text,
                    alt,
                    invisible,
                },
            );
        }
    }

    /// 行内の要素の擬似要素。
    fn pseudo(&mut self, opened: &Opened, name: &str, inline: usize, at: usize) {
        if opened.hidden || !self.css.has_pseudo(name) {
            return;
        }
        let Some((style, q)) = inline_pseudo(
            self.css,
            self.elems,
            opened.id,
            &opened.style,
            self.resolve_ctx,
            &mut self.counters,
            name,
        ) else {
            return;
        };
        self.content(&style, opened.id, q, Spot { inline, at });
    }

    fn close(&mut self, opened: Opened, inline: usize, at: usize) {
        truncate_counters(&mut self.counters, &opened.counters);
        self.pseudo(&opened, "after", inline, at);
        truncate_counters(&mut self.counters, &opened.counters);
    }

    fn block(&mut self, block: &Block) {
        self.with_chain(block, Walk::block_in);
    }

    /// 塊の鎖の行と要素を並べて `run` に渡す。並びは使い回す。
    fn with_chain(&mut self, block: &Block, run: fn(&mut Self, &Block, &[ElemId], &[&'a ElemRef])) {
        let elems = self.elems;
        let mut rows = std::mem::take(&mut self.rows);
        let mut refs = std::mem::take(&mut self.refs);
        rows.clear();
        rows.extend(std::iter::successors(Some(block.elem), |&id| {
            elems.parent(id)
        }));
        rows.reverse();
        refs.clear();
        refs.extend(rows.iter().map(|&id| elems.get(id)));
        run(self, block, &rows, &refs);
        self.rows = rows;
        self.refs = refs;
    }

    fn block_in(&mut self, block: &Block, rows: &[ElemId], refs: &[&'a ElemRef]) {
        let block_len = rows.len();
        let chain = resolve_chain(
            self.cache,
            self.elems,
            self.css,
            self.resolve_ctx,
            &self.root_default,
            rows,
            refs,
        );
        let item_numbers = if refs.iter().any(|e| e.tag == "li") {
            let styles: Vec<&ComputedStyle> = chain.iter().map(|(_, st)| &**st).collect();
            self.list_numbers.number(rows, refs, &styles)
        } else {
            Vec::new()
        };
        let block_style = match chain.last() {
            Some((_, st)) => std::sync::Arc::clone(st),
            None => std::sync::Arc::clone(&self.root_default),
        };
        if takes_no_room(&block_style) {
            return;
        }
        for (id, st) in &chain {
            if self.counter_applied.insert(*id)
                && (!st.counter_reset.is_empty()
                    || !st.counter_set.is_empty()
                    || !st.counter_increment.is_empty())
            {
                apply_counters(st, &mut self.counters);
            }
        }
        if item_numbers.is_empty() {
            self.counters.remove("list-item");
        } else if let Some(stack) = self.counters.get_mut("list-item") {
            stack.clone_from(&item_numbers);
        } else {
            self.counters
                .insert("list-item".to_string(), item_numbers.clone());
        }
        let start = block_start_of(block);
        if block.tag == "li" && block_style.display != Display::Contents {
            self.item(block, refs, &block_style, &item_numbers);
        }
        // 行内の要素が counter を積むのは、擬似要素のある章だけ。無ければ段を控えない。
        let pseudo = self.has_before || self.has_after;
        let block_counters = if pseudo {
            counter_depths(&self.counters, &None)
        } else {
            None
        };
        if self.has_before {
            if let Some(before) =
                self.css
                    .resolve_pseudo_with_parent(refs, &block_style, self.resolve_ctx, "before")
            {
                self.content(
                    &before,
                    block.elem,
                    0,
                    Spot {
                        inline: 0,
                        at: start,
                    },
                );
            }
        }
        let replacement = block_style
            .content
            .as_ref()
            .filter(|c| replaces_children(c));
        if let Some(content) = replacement {
            self.replacement(block, content, &block_style, start);
        }
        let inline_count = block.inlines.len();
        let mut open: Vec<Opened> = Vec::new();
        let mut generated_end = start;
        for (index, (inline, range)) in block.inline_ranges().enumerate() {
            if replacement.is_some() || self.over {
                break;
            }
            let leaf = (self.has_before || self.has_after)
                .then(|| generated_leaf(self.elems, inline))
                .flatten();
            let ids = leaf.map_or_else(Vec::new, |leaf| self.elems.chain(leaf).ids());
            let inner = ids.get(block_len..).unwrap_or_default();
            let common = match leaf {
                Some(_) => open
                    .iter()
                    .zip(inner)
                    .take_while(|(o, id)| o.id == **id)
                    .count(),
                None => open.len(),
            };
            while open.len() > common {
                if let Some(closed) = open.pop() {
                    self.close(closed, index, generated_end);
                }
            }
            if leaf.is_some() {
                for &id in &inner[common..] {
                    let style = self.style(id);
                    let hidden = open.last().is_some_and(|o| o.hidden) || style.display_none;
                    let outer = open.last().map_or(&block_counters, |o| &o.counters);
                    if !hidden {
                        apply_inline_counters(&style, &mut self.counters, outer);
                    }
                    let mut opened = Opened {
                        id,
                        style,
                        hidden,
                        counters: outer.clone(),
                    };
                    if self.has_before {
                        self.pseudo(&opened, "before", index, inline.char_offset());
                    }
                    opened.counters = counter_depths(&self.counters, &opened.counters);
                    open.push(opened);
                }
                if matches!(inline, Inline::CellEnd { .. }) {
                    while let Some(closed) = open.pop() {
                        self.close(closed, index, range.end().get());
                    }
                }
                generated_end = range.end().get();
            }
            match inline {
                Inline::Text { text, ctx, .. } => {
                    let style = self.style(ctx.elem);
                    if takes_no_room(&style) {
                        continue;
                    }
                    if q_mark_is_replaced(
                        self.css,
                        self.elems,
                        ctx.elem,
                        text,
                        &style,
                        self.resolve_ctx,
                    ) {
                        self.push(index, Piece::Replaced);
                        self.pending_mark = true;
                    } else if let Some(quote) = q_quote_by_depth(self.elems, ctx.elem, text, &style)
                    {
                        // 引用符の字が入らないなら、本の字を残す。
                        if quote.chars().count() < self.budget {
                            self.push(index, Piece::Replaced);
                        }
                        let spot = Spot {
                            inline: index,
                            at: inline.char_offset(),
                        };
                        self.string(ctx.elem, spot, &quote, None, style.visibility_hidden);
                    }
                }
                Inline::Ruby {
                    ctx, base, plain, ..
                } => {
                    let style = self.style(ctx.elem);
                    if !(style.display_none || style.content_hidden) {
                        // 親の字の中の番号は、組版と同じく空白を畳んだ後の番号に直す。
                        self.ruby_marks(ctx.elem, index, range, &PlainBefore::new(plain, base));
                    }
                }
                _ => {}
            }
        }
        while let Some(closed) = open.pop() {
            self.close(closed, inline_count, generated_end);
        }
        if pseudo {
            truncate_counters(&mut self.counters, &block_counters);
        }
        if self.has_after {
            if let Some(after) =
                self.css
                    .resolve_pseudo_with_parent(refs, &block_style, self.resolve_ctx, "after")
            {
                let end = block.inline_ranges().map(|(_, r)| r.end().get()).max();
                let spot = Spot {
                    inline: inline_count,
                    at: end.unwrap_or(0),
                };
                self.content(&after, block.elem, 0, spot);
            }
        }
    }

    /// 要素の `content` の置き換え。画面は、絵を描かず代わりの字を字として組むので、木も字にする。
    fn replacement(&mut self, block: &Block, content: &str, style: &ComputedStyle, at: usize) {
        let elem = self.elems.get(block.elem);
        let alt = content_alt(
            &mut self.text,
            content,
            elem,
            &self.counters,
            self.css,
            style,
        );
        let from = self.text.len();
        generated_content_into(
            &mut self.text,
            content,
            Some(elem),
            &self.counters,
            self.css,
            style,
            Quotes {
                open: &mut self.quotes_open,
                q: 0,
            },
            None,
        );
        let text = span_from(&self.text, from);
        let spot = Spot { inline: 0, at };
        self.piece_of_text(block.elem, spot, text, alt, style.visibility_hidden);
    }

    /// 親の字の中の要素の擬似要素。読みの側は字を出さず、counter と引用符だけを進める。
    fn ruby_marks(&mut self, ruby: ElemId, index: usize, range: TextRange, before: &PlainBefore) {
        let marks = self.elems.ruby_marks(ruby);
        if !(self.has_before || self.has_after) || marks.is_empty() {
            return;
        }
        for rt_side in [false, true] {
            if rt_side && !self.ruby_visible {
                continue;
            }
            for (mark, entering) in ruby_events(marks, rt_side) {
                let own = self.style(mark.elem);
                if own.display_none {
                    continue;
                }
                if entering {
                    apply_counters(&own, &mut self.counters);
                }
                let name = if entering { "before" } else { "after" };
                if !self.css.has_pseudo(name) {
                    continue;
                }
                let refs = self.elems.chain(mark.elem).refs();
                let Some(pseudo) =
                    self.css
                        .resolve_pseudo_with_parent(&refs, &own, self.resolve_ctx, name)
                else {
                    continue;
                };
                apply_counters(&pseudo, &mut self.counters);
                let Some(content) = pseudo
                    .content
                    .as_deref()
                    .filter(|c| *c != "normal" && *c != "none")
                else {
                    continue;
                };
                if pseudo.display_none {
                    continue;
                }
                // 読みの側は字を出さないが、引用符は進むので作って捨てる。
                let from = self.text.len();
                generated_content_into(
                    &mut self.text,
                    content,
                    Some(self.elems.get(mark.elem)),
                    &self.counters,
                    self.css,
                    &pseudo,
                    Quotes {
                        open: &mut self.quotes_open,
                        q: 0,
                    },
                    None,
                );
                if rt_side {
                    self.text.truncate(from);
                    continue;
                }
                let text = span_from(&self.text, from);
                let offset = if entering { mark.start } else { mark.end };
                let at = range
                    .start()
                    .get()
                    .saturating_add(before.at(offset) as usize)
                    .min(range.end().get());
                let spot = Spot { inline: index, at };
                let alt = content_alt(
                    &mut self.text,
                    content,
                    self.elems.get(mark.elem),
                    &self.counters,
                    self.css,
                    &pseudo,
                );
                self.in_ruby = true;
                self.piece_of_text(mark.elem, spot, text, alt, pseudo.visibility_hidden);
                self.in_ruby = false;
            }
        }
    }

    /// 字の上限に届いた後の塊。項目の番号だけを渡す。
    fn number_only(&mut self, block: &Block) {
        self.with_chain(block, Walk::number_only_in);
    }

    fn number_only_in(&mut self, block: &Block, rows: &[ElemId], refs: &[&'a ElemRef]) {
        let chain = resolve_chain(
            self.cache,
            self.elems,
            self.css,
            self.resolve_ctx,
            &self.root_default,
            rows,
            refs,
        );
        let styles: Vec<&ComputedStyle> = chain.iter().map(|(_, st)| &**st).collect();
        let numbers = self.list_numbers.number(rows, refs, &styles);
        let Some(&block_style) = styles.last() else {
            return;
        };
        if block.tag == "li"
            && block_style.display != Display::Contents
            && !takes_no_room(block_style)
        {
            self.push(
                0,
                Piece::Item {
                    elem: block.elem,
                    at: block_start_of(block) as u32,
                    marker: None,
                    number: numbers.last().copied(),
                    alt: None,
                },
            );
        }
    }

    /// 項目の印と番号。
    fn item(
        &mut self,
        block: &Block,
        refs: &[&ElemRef],
        block_style: &ComputedStyle,
        numbers: &[i64],
    ) {
        let marker_style = self.has_marker.then(|| {
            self.css
                .resolve_pseudo_with_parent(refs, block_style, self.resolve_ctx, "marker")
        });
        let marker_style = marker_style.flatten();
        let effective = marker_style.as_ref().unwrap_or(block_style);
        let ordered = refs
            .iter()
            .rev()
            .find(|e| matches!(e.tag.as_ref(), "ol" | "ul" | "menu"))
            .is_some_and(|e| e.tag == "ol");
        let number = numbers.last().copied();
        let has_image = block_style.list_style_image.as_deref().is_some_and(|url| {
            resolve_image_url(
                url,
                !block_style.images.as_stored(),
                self.book,
                &mut self.image_cache,
            )
            .is_some()
        });
        let text = marker_text(
            self.css,
            block_style,
            effective,
            self.elems.get(block.elem),
            &self.counters,
            ordered,
            number.unwrap_or(1),
            has_image,
        );
        let shown = !text.is_empty() && !has_image && !block_style.visibility_hidden;
        let alt = marker_style.as_ref().filter(|_| shown).and_then(|style| {
            let content = style.content.as_deref()?;
            let elem = self.elems.get(block.elem);
            content_alt(
                &mut self.text,
                content,
                elem,
                &self.counters,
                self.css,
                style,
            )
        });
        let marker = shown.then(|| keep(&mut self.text, &text));
        self.push(
            0,
            Piece::Item {
                elem: block.elem,
                at: block_start_of(block) as u32,
                marker,
                number,
                alt,
            },
        );
    }
}

/// 代わりの文は `content` 全体に 1 つなので、最初の節にだけ渡し、残りの節は読まない飾りにする。
struct AltOnce {
    first: Option<Span>,
    given: bool,
}

impl AltOnce {
    fn new(first: Option<Span>) -> Self {
        Self {
            first,
            given: false,
        }
    }

    fn take(&mut self) -> Option<Span> {
        if self.given {
            return Some((0, 0));
        }
        let first = self.first.take();
        self.given = first.is_some();
        first
    }
}

/// `content` の `/` の後ろの代わりの文を置き場に足す。無ければ `None`。空の字は、読み上げない飾り。
fn content_alt(
    into: &mut String,
    content: &str,
    elem: &ElemRef,
    counters: &HashMap<String, Vec<i64>>,
    css: &StyleSheet,
    style: &ComputedStyle,
) -> Option<Span> {
    if !content.contains('/') {
        return None;
    }
    let tokens = crate::css::split_value_tokens_pub(content);
    // CSS では、`url()` の直後の `/` も `content` 全体の代わりの文の始まり。
    let at = tokens.iter().position(|t| t == "/")?;
    let rest = tokens[at + 1..].join(" ");
    let mut depth = 0;
    let quotes = Quotes {
        open: &mut depth,
        q: 0,
    };
    let from = into.len();
    generated_content_into(into, &rest, Some(elem), counters, css, style, quotes, None);
    Some(span_from(into, from))
}
