//! 枠も背景も無い、セルが 1 つの表を、塊の並びとして流す。
//!
//! 表の組版は行の途中でページを分けないので、本文を包むだけの表はページより高くなると紙の外に出る。
//! そのような表はセルの中身を本文と同じに組み、改ページや回り込みを効かせる。

use super::*;
use table_roles::{tag_role, TableRole};

/// 塊として流すと決めた表。
pub(super) struct Flowed {
    /// セルの要素。行の塊の字は、この要素の塊として組む。
    pub(super) cell: ElemId,
    /// 表の指定。幅と左右の寄せに使う。
    pub(super) style: Arc<ComputedStyle>,
    /// 表の親が右から左。
    pub(super) rtl: bool,
    /// 組んだ区間の範囲。
    pub(super) from: usize,
    pub(super) to: usize,
}

/// 経路のうち、いちばん内側の表の位置。
pub(super) fn innermost_table(refs: &[&ElemRef]) -> Option<usize> {
    refs.iter()
        .rposition(|e| tag_role(&e.tag) == Some(TableRole::Table))
}

/// 流せる 1 升の表の中身。
pub(super) struct OnlyCell {
    pub(super) cell: ElemId,
    /// 画像か入れ子の表がある。区間の幅を狭められないので、幅や寄せの指定があれば表の組版にする。
    pub(super) fixed_width: bool,
    /// 塊の要素。`fixed_width` の表は、どれかが寄せを持てば表の組版にする（画像の下の題などが
    /// 画像とずれないように）。
    pub(super) blocks: Vec<ElemId>,
}

#[cfg(test)]
thread_local!(pub(super) static BLOCKS_SEEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

/// `id` から根へたどって、最初の表かセル。
fn nearest(id: ElemId, elems: &ElemTable) -> Option<(ElemId, TableRole)> {
    elems
        .up(id)
        .find_map(|id| match tag_role(&elems.get(id).tag) {
            Some(role @ (TableRole::Table | TableRole::Cell)) => Some((id, role)),
            _ => None,
        })
}

fn nearest_table(id: ElemId, elems: &ElemTable) -> Option<ElemId> {
    elems
        .up(id)
        .find(|&id| tag_role(&elems.get(id).tag) == Some(TableRole::Table))
}

/// `table` の直下のセルが 1 つで、題も、セルの外の字も無ければ、そのセルの中身。
///
/// `first` は表の最初の塊で、`rest` は続きの塊。表を出るか 2 つ目のセルが出た所で読むのをやめる。
/// 表の外にセルがある表では呼ばない（入れ子の分だけ同じ塊を読み直さないように）。
pub(super) fn only_cell(
    table: ElemId,
    first: &Block,
    rest: &[Block],
    elems: &ElemTable,
) -> Option<OnlyCell> {
    let mut found = None;
    let mut fixed_width = false;
    let mut seen = 0;
    // 直前に調べた要素と、セルの中かどうか。続く字は同じ要素が多い。
    let mut last: Option<(ElemId, bool)> = None;
    for block in std::iter::once(first).chain(rest) {
        #[cfg(test)]
        BLOCKS_SEEN.set(BLOCKS_SEEN.get() + 1);
        let mut inner = None;
        let mut inside = false;
        for id in elems.up(block.elem) {
            if tag_role(&elems.get(id).tag) == Some(TableRole::Table) {
                inner.get_or_insert(id);
                if id == table {
                    inside = true;
                    break;
                }
            }
        }
        if !inside {
            break;
        }
        seen += 1;
        // 内側の表の塊は、自分のセルの終わりも題も持たない。
        if inner != Some(table) {
            fixed_width = true;
            continue;
        }
        if tag_role(&block.tag) == Some(TableRole::Caption) {
            return None;
        }
        for inline in &block.inlines {
            let at = match inline {
                Inline::CellEnd { ctx, .. } => {
                    if nearest_table(ctx.elem, elems) == Some(table)
                        && found.replace(ctx.elem).is_some()
                    {
                        return None;
                    }
                    continue;
                }
                Inline::Image { .. } | Inline::Svg { .. } => {
                    fixed_width = true;
                    inline.context().map(|ctx| ctx.elem)
                }
                Inline::Break { elem, .. } => Some(*elem),
                // 行に直接書いた空白は見ない。
                Inline::Text { text, .. } if text.trim().is_empty() => None,
                _ => inline.context().map(|ctx| ctx.elem),
            };
            let Some(at) = at else { continue };
            let in_cell = match last {
                Some((id, in_cell)) if id == at => in_cell,
                _ => {
                    let in_cell = !matches!(
                        nearest(at, elems),
                        Some((id, TableRole::Table)) if id == table
                    );
                    last = Some((at, in_cell));
                    in_cell
                }
            };
            // 行に直接書いた字は、表の組版の置き方にする。
            if !in_cell {
                return None;
            }
        }
    }
    found.map(|cell| {
        // 塊の要素の並びは、使う表だけ作る。
        let mut blocks = Vec::new();
        if fixed_width {
            blocks.extend(
                std::iter::once(first)
                    .chain(rest)
                    .take(seen)
                    .map(|b| b.elem),
            );
            blocks.dedup();
        }
        OnlyCell {
            cell,
            fixed_width,
            blocks,
        }
    })
}

/// 表・行の集まり・行・セルと、その外の箱が、塊として流して見た目を変えない指定か。
///
/// `chain` は根からセルまでで、`table` は表の位置。
pub(super) fn is_plain(chain: &[(u32, Arc<ComputedStyle>)], table: usize, vertical: bool) -> bool {
    // 塊の道は、包む箱を塊ごとに分ける。`html` と `body` はページの地。
    chain[..table].iter().enumerate().all(|(depth, (_, st))| {
        !matches!(st.position, Position::Absolute | Position::Fixed)
            && (depth < 2 || !style_has_box(st))
            && st.float == Float::None
            && st.column_count.is_none()
            && st.column_width.is_none()
            && !matches!(
                st.display,
                Display::Flex
                    | Display::InlineFlex
                    | Display::Grid
                    | Display::InlineGrid
                    | Display::InlineBlock
                    | Display::TableCell
            )
    }) && chain[table + 1..].iter().all(|(_, st)| {
        // 行とセルの大きさ・余白・改ページは、表の組版と塊の組版で効き方が違う。
        !style_has_box(st)
            && st.min_width.is_none()
            && st.max_width.is_none()
            && st.min_height.is_none()
            && [
                st.margin_top,
                st.margin_right,
                st.margin_bottom,
                st.margin_left,
            ] == [0.0; 4]
            && st.margin_pct == [crate::css::NOT_PERCENT; 4]
            && !st.page_break_before
            && !st.page_break_after
    }) && chain[table..=table].iter().all(|(_, st)| {
        !st.page_break_before
            && !st.page_break_after
            && st.background_color.is_none()
            && !st.has_background_picture()
            && st.border_width <= 0.0
            && st.border_image_source.is_none()
            && st.border_image_gradient.is_none()
            && st.outline_width <= 0.0
            && st.box_shadow.is_empty()
            // 積む向きの大きさ。行の向きの大きさは [`narrow`] が使う。
            && table_widths::Sizes::of(st).block(vertical).is_none()
            && st.border_spacing.0 <= 2.0
            && st.border_spacing.1 <= 2.0
            // どれも塊ごとに分けると見た目が変わる。
            && st.transform.is_empty()
            && st.float == Float::None
            && st.position == Position::Static
            && st.clip_path.is_none()
            && st.filter.is_empty()
            && st.backdrop_filter.is_empty()
            && st.mask_image.is_none()
            && st.mask_gradient.is_none()
            && st.mix_blend_mode.is_none()
            && st.opacity >= 1.0
            && st.overflow_x == Overflow::Visible
            && st.overflow_y == Overflow::Visible
            && st.z_index == 0
            && !st.break_inside_avoid
    })
}

/// 表の行の向きの大きさの指定か `auto` の余白があるか。区間の幅を狭められない表は、これがあれば流さない。
pub(super) fn sized(st: &ComputedStyle, vertical: bool) -> bool {
    let (size, min, max) = table_widths::Sizes::of(st).inline(vertical);
    size.is_some() || min.is_some() || max.is_some() || st.margin_auto != 0
}

/// 流した表の区間を、表の幅にして左右の寄せを当てる。画像や入れ子の表のある区間は、行の幅のまま。
pub(super) fn narrow(segments: &mut [Segment], table: &Flowed, vertical: bool, length: f32) {
    let segments = &mut segments[table.from..table.to];
    // 1 行に並べた幅と、折り返した時の最小の幅。
    let (mut content, mut least) = (0.0f32, 0.0f32);
    for segment in segments.iter() {
        match segment {
            Segment::PageBreak(..) => {}
            Segment::Text {
                items,
                hanging,
                trailing,
                table_row: false,
                ..
            } => {
                let beside = hanging + trailing;
                content = content.max(beside + table::content_len(items));
                least = least.max(beside + table::min_content_len(items, length).1);
            }
            _ => return,
        }
    }
    let (size, min, max) = table_widths::Sizes::of(&table.style).inline(vertical);
    let mut width = size.map_or(content.min(length), |len| len.resolve(length));
    if let Some(len) = max {
        width = width.min(len.resolve(length));
    }
    if let Some(len) = min {
        width = width.max(len.resolve(length));
    }
    // 端数で折り返さないように切り上げる。
    let spare = length - width.max(least).ceil();
    if spare <= 0.0 {
        return;
    }
    // 行の始まりと終わりの辺。上 0・右 1・下 2・左 3。
    let (start, end) = if vertical { (0, 2) } else { (3, 1) };
    let auto = |side: usize| table.style.margin_auto & (1 << side) != 0;
    let before = match (auto(start), auto(end)) {
        (true, true) => spare / 2.0,
        (true, false) => spare,
        (false, true) => 0.0,
        // 右から左の横組みは、行の始まりが右。寄せる側は表の親の向きで決まる。
        (false, false) if table.rtl && !vertical => spare,
        (false, false) => 0.0,
    };
    for segment in segments {
        if let Segment::Text {
            hanging, trailing, ..
        } = segment
        {
            *hanging += before;
            *trailing += spare - before;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{BookParts, ChapterPart};
    use crate::{Engine, LayoutSettings};

    /// 入れ子の表でも、読み直す塊の数は塊の数の定数倍で止まる。
    #[test]
    fn nested_tables_are_read_once() {
        let paragraphs: String = (0..200).map(|i| format!("<p>{i}</p>")).collect();
        let depth = 80;
        let body = format!(
            "{}{paragraphs}{}",
            "<table><tr><td>".repeat(depth),
            "</td></tr></table>".repeat(depth)
        );
        let book = BookParts {
            chapters: vec![ChapterPart {
                href: "c.xhtml".to_string(),
                xhtml: format!("<html><body>{body}</body></html>").into(),
                linear: true,
                ..Default::default()
            }],
            ..Default::default()
        }
        .into_book();
        BLOCKS_SEEN.set(0);
        let mut session = Engine::new().session(book).unwrap();
        session.layout(&LayoutSettings::default()).unwrap();
        let seen = BLOCKS_SEEN.get();
        assert!(
            seen > 0 && seen <= 2 * (paragraphs.len() + 4 * depth),
            "{seen}"
        );
        assert!(seen <= 1000, "{seen}");
    }
}
