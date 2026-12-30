//! 章を組むときに、指した位置の要素のカスケードの跡を取る。

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use crate::css::explain::{rule_texts, Cancel, Part, Slot};
use crate::css::{ComputedStyle, ResolveContext, StyleSheet};
use crate::explain::{ElementStep, Folded};
use crate::html::{Block, ElemId, ElemRef, ElemTable, Inline};
use crate::ExplainOptions;

/// 跡を取る位置と、取った跡の置き場。
pub(crate) struct TraceRequest {
    chapter: usize,
    offset: usize,
    object: Option<u32>,
    options: ExplainOptions,
    /// 跡を取る照合に使う仕事量。
    work: u64,
    taken: Mutex<Option<Traced>>,
}

impl std::fmt::Debug for TraceRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TraceRequest")
            .field("chapter", &self.chapter)
            .field("offset", &self.offset)
            .field("object", &self.object)
            .finish_non_exhaustive()
    }
}

/// 章を組んで分かった、指した位置の要素。
pub(crate) enum Traced {
    /// 字の番号が章の本文の外。
    OutOfRange,
    /// 指した位置に当たる物が無い。
    NoObject,
    /// 照合の仕事量を使い切った。
    Exhausted,
    Found(Box<Folded>),
}

/// 章の組版が使うシート。
pub(crate) struct ChapterSheets<'a> {
    pub book_css: &'a str,
    pub chapter_css: Option<&'a str>,
    pub layered: bool,
    pub user_css: Option<&'a str>,
}

/// 組版がこの章に使ったシートを読み直して、跡の宣言に規則の文を付ける。
pub(crate) fn attach_texts(
    folded: &mut Folded,
    sheets: &ChapterSheets<'_>,
    cancelled: &dyn Fn() -> bool,
) {
    let mut candidates = folded.candidates_mut();
    let &ChapterSheets {
        book_css,
        chapter_css,
        layered,
        user_css,
    } = sheets;
    let main: Vec<Part<'_>> = match chapter_css {
        Some(own) if layered && own != book_css => vec![Part::Book(book_css), Part::Book(own)],
        Some(own) => vec![Part::Book(own)],
        None => vec![Part::Book(book_css)],
    };
    let user: Vec<Part<'_>> = user_css.map(Part::User).into_iter().collect();
    for (slot, parts) in [
        (Slot::Ua, &[Part::Ua][..]),
        (Slot::Main, &main[..]),
        (Slot::User, &user[..]),
    ] {
        let wanted: HashSet<usize> = candidates
            .iter()
            .filter(|candidate| candidate.slot == slot)
            .map(|candidate| candidate.order)
            .collect();
        if wanted.is_empty() || parts.is_empty() {
            continue;
        }
        let texts = rule_texts(parts, wanted, cancelled);
        for candidate in &mut candidates {
            if candidate.slot != slot {
                continue;
            }
            let Some(rule) = &candidate.rule else {
                continue;
            };
            // 読み直した結果が組版のシートと違うなら、文は付けない。
            candidate.text = texts
                .found
                .get(&candidate.order)
                .filter(|text| {
                    texts.rules == rule.sheet_rules && text.fingerprint == rule.fingerprint
                })
                .cloned();
        }
    }
}

impl TraceRequest {
    pub(crate) fn new(
        chapter: usize,
        offset: usize,
        object: Option<u32>,
        options: &ExplainOptions,
    ) -> Arc<Self> {
        Arc::new(Self {
            chapter,
            offset,
            object,
            options: options.clone(),
            work: crate::css::MAX_MATCH_WORK_PER_CHAPTER,
            taken: Mutex::new(None),
        })
    }

    /// 組んだ後に取り出す。章を組まなかったときは `None`。
    pub(crate) fn take(&self) -> Option<Traced> {
        self.taken.lock().ok()?.take()
    }

    /// `chapter` が指した章なら、跡を取る。`ctx` と `root` は、組版がその章で使う物。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn record(
        &self,
        chapter: usize,
        blocks: &[Block],
        elems: &ElemTable,
        css: &StyleSheet,
        ctx: &ResolveContext,
        root: &ComputedStyle,
        cancelled: &dyn Fn() -> bool,
    ) {
        if chapter != self.chapter {
            return;
        }
        let traced = match self.element(blocks) {
            Ok(elem) => levels(
                elems,
                elem,
                css,
                ctx,
                root,
                &self.options,
                self.work,
                cancelled,
            ),
            Err(missing) => missing,
        };
        if let Ok(mut taken) = self.taken.lock() {
            *taken = Some(traced);
        }
    }

    /// 指した位置の要素。
    fn element(&self, blocks: &[Block]) -> Result<ElemId, Traced> {
        if let Some(object) = self.object {
            return blocks
                .iter()
                .flat_map(|block| {
                    let rule = (block.tag == "hr").then(|| {
                        (
                            block.inlines.first().map_or(0, Inline::char_offset),
                            block.elem,
                        )
                    });
                    let images = block
                        .inlines
                        .iter()
                        .filter(|inline| {
                            matches!(inline, Inline::Image { .. } | Inline::Svg { .. })
                        })
                        .map(|inline| (inline.char_offset(), inline.elem()));
                    rule.into_iter().chain(images)
                })
                .filter(|&(at, _)| at == self.offset)
                .nth(object as usize)
                .map(|(_, elem)| elem)
                .ok_or(Traced::NoObject);
        }
        let mut end = 0;
        let mut before = None;
        for block in blocks {
            for (inline, range) in block.inline_ranges() {
                end = end.max(range.end().get());
                for piece in inline.pieces(range) {
                    let elem = piece.ctx.map_or_else(|| inline.elem(), |ctx| ctx.elem);
                    let (from, to) = (piece.range.start().get(), piece.range.end().get());
                    if (from..to).contains(&self.offset) {
                        return Ok(elem);
                    }
                    if from <= self.offset {
                        before = Some(elem);
                    }
                }
            }
        }
        // 塊の区切りの字は、前の行内の要素にする。
        before
            .filter(|_| self.offset < end)
            .ok_or(Traced::OutOfRange)
    }
}

/// `elem` の根からの鎖を解いて、跡を畳む。
#[allow(clippy::too_many_arguments)]
fn levels(
    elems: &ElemTable,
    elem: ElemId,
    css: &StyleSheet,
    ctx: &ResolveContext,
    root: &ComputedStyle,
    options: &ExplainOptions,
    budget: u64,
    cancelled: &dyn Fn() -> bool,
) -> Traced {
    // 跡を取る照合は、組版と別の仕事量を使う。
    let work = std::cell::Cell::new(budget);
    let ctx = ResolveContext {
        match_work: Some(&work),
        ..*ctx
    };
    let chain = elems.chain(elem);
    let refs: Vec<&ElemRef> = chain.refs().to_vec();
    let mut parent = root.clone();
    let mut folded = Folded::new(options);
    let mut fingerprints = std::collections::HashMap::new();
    for depth in 1..=refs.len() {
        // 取り消しは、この後で呼んだ側が誤りにする。
        if cancelled() {
            return Traced::Exhausted;
        }
        let (style, record) = css.resolve_step_recorded(
            &refs[..depth],
            &parent,
            &ctx,
            depth == 1,
            &mut fingerprints,
            Cancel(Some(cancelled)),
        );
        if work.get() == crate::css::MATCH_WORK_REFUSED {
            return Traced::Exhausted;
        }
        parent = style.clone();
        folded.fold(ElementStep::new(refs[depth - 1]), style, &record);
    }
    Traced::Found(Box::new(folded))
}

#[cfg(test)]
mod tests;
