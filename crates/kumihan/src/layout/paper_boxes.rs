//! 紙の版面で、字の区間を持たないために描かれない要素の飾りを出す。
//!
//! 固定レイアウトの本は、中身の無い箱の背景や、位置指定の字の包みの背景で紙面を作る。
//! 区間は段落からできるので、そういう要素は区間の列に現れない。大きさが CSS で決まる要素は、
//! 字の無い区間を 1 つ足して、位置指定の箱と同じ道で置く。

use super::*;

/// 章の要素のうち、どれに中身があり、どれの箱を出し終えたか。
pub(super) struct PaperBoxes {
    occupied: Vec<bool>,
    done: Vec<bool>,
    /// 中身の無い要素を、ここより前の行まで調べた。
    next: usize,
}

impl PaperBoxes {
    pub(super) fn new(blocks: &[Block], elems: &ElemTable) -> Self {
        let mut occupied = vec![false; elems.len()];
        let mut mark = |leaf: ElemId| {
            let mut id = Some(leaf);
            while let Some(at) = id {
                if std::mem::replace(&mut occupied[at.index()], true) {
                    break;
                }
                id = elems.parent(at);
            }
        };
        for block in blocks {
            mark(block.elem);
            for inline in &block.inlines {
                match inline {
                    Inline::Text { ctx, .. }
                    | Inline::Ruby { ctx, .. }
                    | Inline::Image { ctx, .. }
                    | Inline::Math { ctx, .. }
                    | Inline::Svg { ctx, .. }
                    | Inline::CellEnd { ctx, .. } => mark(ctx.elem),
                    Inline::Break { .. } => {}
                }
            }
        }
        Self {
            done: vec![false; occupied.len()],
            occupied,
            next: 0,
        }
    }

    /// `end` より前の行の、まだ調べていない中身の無い要素。文書の順。
    pub(super) fn empty_before(&mut self, end: usize, elems: &ElemTable) -> Vec<ElemId> {
        let end = end.min(self.occupied.len());
        let found = (self.next..end)
            .filter(|&i| !self.occupied[i] && !self.done[i])
            .filter_map(|i| elems.id(i))
            .collect();
        self.next = self.next.max(end);
        found
    }

    /// `id` の箱を初めて扱うなら、扱ったことにして `true`。
    pub(super) fn take(&mut self, id: ElemId) -> bool {
        self.done
            .get_mut(id.index())
            .is_some_and(|done| !std::mem::replace(done, true))
    }
}

/// 目に見える飾りがあるか。
fn is_decorated(st: &ComputedStyle) -> bool {
    st.background_color.is_some_and(|c| c[3] > 0)
        || st.background_gradient.is_some()
        || st.background_image.is_some()
        || (st.border_width > 0.0 && st.border_widths.iter().any(|width| *width > 0.0))
        || st.border_image_gradient.is_some()
        || st.border_image_source.is_some()
        || st.outline_width > 0.0
        || !st.box_shadow.is_empty()
}

/// `refs[depth]` の要素の箱を置く印。飾りが無いか、大きさが CSS で決まらなければ `None`。
/// 中身の無い静的な要素は、飾りが無くても `height` があれば、流れに場所を取る。
pub(super) fn paper_box(
    chain: &[(u32, std::sync::Arc<ComputedStyle>)],
    refs: &[&ElemRef],
    rows: &[ElemId],
    depth: usize,
    empty: bool,
    vertical: bool,
) -> Option<OutOfFlow> {
    if matches!(&*refs[depth].tag, "html" | "body" | "img" | "br" | "hr")
        || !refs[..depth].iter().any(|e| e.tag == "body")
        || refs
            .iter()
            .any(|e| &*e.tag == "svg" || tag_role(&e.tag) == Some(TableRole::Table))
        || chain[..=depth].iter().any(|(_, st)| st.display_none)
    {
        return None;
    }
    let st = &chain[depth].1;
    if st.visibility_hidden {
        return None;
    }
    let absolute = matches!(st.position, Position::Absolute | Position::Fixed);
    let [top, right, bottom, left] = st.inset;
    let (block_size, block_both) = if vertical {
        (st.width, left.is_some() && right.is_some())
    } else {
        (st.height, top.is_some() && bottom.is_some())
    };
    // 絶対配置の箱の中の静的な箱は、紙の流れの位置には置けないので描かない。
    if !absolute
        && chain[..depth].iter().zip(refs).any(|((_, a), e)| {
            !matches!(&*e.tag, "html" | "body")
                && matches!(a.position, Position::Absolute | Position::Fixed)
        })
    {
        return None;
    }
    // 流れを進めるのは、ブロックの要素だけ。
    let block = match st.display {
        Display::InlineBlock | Display::InlineFlex | Display::InlineGrid => true,
        Display::Inline => false,
        _ => crate::html::BLOCK_TAGS.contains(&&*refs[depth].tag),
    };
    let spacer = empty && !absolute && block && block_size.is_some();
    if !is_decorated(st) && !spacer {
        return None;
    }
    // 中身のある要素の大きさは中身で決まるので、指定が要る。中身の無い要素は指定が無ければ 0。
    let inline_both = if vertical {
        top.is_some() && bottom.is_some()
    } else {
        left.is_some() && right.is_some()
    };
    let inline_size = if vertical { st.height } else { st.width };
    if !empty
        && (block_size.is_none() && !(absolute && block_both)
            || inline_size.is_none() && absolute && !inline_both)
    {
        return None;
    }
    let (style, ancestors, flow) = if absolute {
        let ancestors = containing_ancestors(&chain[..=depth], &refs[..=depth], rows, depth, true)?;
        (std::sync::Arc::clone(st), ancestors, BoxFlow::Out)
    } else {
        // 流れの中の箱は、流れの今の位置に置く。`relative` のずらしは余白に足す。
        let mut own = (**st).clone();
        if matches!(st.position, Position::Relative | Position::Sticky) {
            own.margin_left += left.unwrap_or_else(|| -right.unwrap_or(0.0));
            own.margin_top += top.unwrap_or_else(|| -bottom.unwrap_or(0.0));
        }
        own.inset = [None; 4];
        let margins = if vertical {
            st.margin_left + st.margin_right
        } else {
            st.margin_top + st.margin_bottom
        };
        let flow = if empty {
            BoxFlow::Advance(margins)
        } else {
            BoxFlow::Over
        };
        (std::sync::Arc::new(own), Default::default(), flow)
    };
    Some(OutOfFlow {
        elem: rows[depth],
        style,
        inner_box: false,
        image: false,
        ancestors,
        flow,
        stack: super::stack_of(chain, rows, refs, depth),
        row: None,
    })
}

/// 字の無い区間。`mark` の箱を、位置指定の箱と同じ道で置く。
pub(super) fn box_segment(chapter: usize, mark: OutOfFlow) -> Segment {
    Segment::Text {
        items: Vec::new(),
        tall_images: false,
        align: TextAlign::Start,
        chapter,
        background: None,
        table_row: false,
        table_start: false,
        clear: Clear::None,
        columns: None,
        hanging: 0.0,
        trailing: 0.0,
        block_before: 0.0,
        block_after: 0.0,
        heading: false,
        notes: 0.0,
        height: None,
        inline_heights: false,
        radius: 0.0,
        break_inside_avoid: false,
        break_after_avoid: false,
        orphans: 0,
        widows: 0,
        container: None,
        writing_override: None,
        box_style: None,
        break_style: BreakStyle::default(),
        first_line: None,
        mark: Some(Box::new(SegmentMark::OutOfFlow(mark))),
    }
}
