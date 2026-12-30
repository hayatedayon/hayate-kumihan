//! 章のブロックを、流し込みが読む区間の列にする。

#[cfg(test)]
use super::boxtree::{build_box_tree, BoxKind, BoxTree, Seg, NO_BOX, ROOT};
use super::*;

// 塊を飛ばす条件や counter の順を変える時は、`generated.rs`（読み上げの木）も同じに変える。
#[allow(clippy::too_many_arguments)]
pub(super) fn chapter_segments(
    shaper: &mut Shaper,
    chapter: usize,
    // 区間にし終えたブロックから手放すので、値で受け取る（章の終わりまで持たない）。
    blocks: Vec<Block>,
    elems: &ElemTable,
    book: &Book,
    run: LayoutRun,
    css: &StyleSheet,
    resolve_ctx: &ResolveContext,
    font_aliases: &FontTable,
    vertical: bool,
    image_cache: &mut ImageCache,
    svg_fonts: &mut SvgFontCache,
    frames: &mut PageFrames,
    pitch: f32,
    height_scale: f32,
    // 紙の版面の流れの中の要素と、その始まりの区間の番号。区間の順。
    flow_marks: &mut Vec<(usize, ElemId)>,
) -> Vec<Segment> {
    #[cfg(test)]
    box_trees::record(&blocks, elems, css, resolve_ctx);
    let settings = run.settings;
    // 式の点と部品の上限は章ごと。まとめて組んでも、章ごとに組んでも、同じ結果にする。
    shaper.math_dots = shaper::MAX_CHAPTER_DOTS;
    shaper.math_pieces = shaper::MAX_CHAPTER_PIECES;
    shaper.forget_measures();
    shaper.line_heights_seen = false;
    shaper.pairs_seen = false;
    // 中で `run` は行内の組み方の名前に使うので、止める印は別の名前で持つ。
    let run_shared = run.shared;
    // `rem` は根の要素（`html`）の字の大きさ。章ごとに根の要素の属性が違うので、章の最初の経路から決める。
    let rooted_ctx = blocks
        .first()
        .map(|b| css.with_root_rem(elems.chain(b.elem).root(), resolve_ctx));
    let resolve_ctx = rooted_ctx.as_ref().unwrap_or(resolve_ctx);
    let page_name = 0u16;
    let geometry = frames.section(run.state, page_name);
    let line = line_extent(geometry, pitch, vertical);
    let (page_w, page_h) = (settings.page_width, settings.page_height);
    let (line_len, page_extent) = if vertical {
        (page_h, page_w)
    } else {
        (page_w, page_h)
    };
    let mut walk = ChapterWalk {
        chapter,
        elems,
        book,
        run,
        css,
        resolve_ctx,
        font_aliases,
        vertical,
        pitch,
        height_scale,
        settings,
        run_shared,
        named: run.shared.reads_page_selectors(),
        shaper,
        image_cache,
        svg_fonts,
        frames,
        flow_marks,
        root_default: Arc::new(ComputedStyle {
            font_size: resolve_ctx.root_font_size,
            text_align: if run_shared.paper {
                TextAlign::Start
            } else {
                TextAlign::Justify
            },
            ..ComputedStyle::default()
        }),
        has_warichu: warichu::any_in(elems),
        has_marker: css.has_pseudo("marker"),
        has_first_line: css.has_pseudo("first-line"),
        has_first_letter: css.has_pseudo("first-letter"),
        has_before: css.has_pseudo("before"),
        has_after: css.has_pseudo("after"),
        line_len,
        first_page: run.shared.first_page_only.then_some(page_extent * 2.0),
        page_name,
        geometry,
        line,
        segments: Vec::new(),
        style_cache: StyleCache::new(),
        marker_cache: PseudoCache::new(),
        first_line_cache: PseudoCache::new(),
        first_letter_cache: PseudoCache::new(),
        float_cx: TextFloatCx {
            #[cfg(test)]
            off: run.shared.limits.text_float_off,
            vertical,
            line_len: line.length,
            font_size: settings.font_size,
        },
        float_planner: TextFloatPlanner::new(),
        without_background: [None, None],
        list_numbers: Default::default(),
        prev_container_key: None,
        counters: HashMap::new(),
        quotes_open: 0,
        counter_applied: Default::default(),
        deferred_caption: Vec::new(),
        stripped: None,
        row_table: None,
        deferred_table: None,
        open_row: None,
        filled: 0.0,
        paper_boxes: run_shared
            .paper
            .then(|| paper_boxes::PaperBoxes::new(&blocks, elems)),
        marked: Default::default(),
        last_table: None,
        table_specs: Default::default(),
        row_group: None,
        last_row_spec: None,
        open_tables: Vec::new(),
        prev_elem: None,
        cell_spec: None,
        cell_style: None,
        overlay_boxes: Default::default(),
        percent_memo: PercentMemos::default(),
        flowed: Default::default(),
        flowed_order: Vec::new(),
        virtual_tables: virtual_table::VirtualTables::new(
            css.selector_relations().table_display
                || elems.any(|e| e.style().is_some_and(virtual_table::may_name_table)),
        ),
    };
    if let Some(trace) = &run_shared.trace {
        trace.record(
            chapter,
            &blocks,
            elems,
            css,
            walk.resolve_ctx,
            &walk.root_default,
            &|| run_shared.cancelled(),
        );
    }
    #[cfg(test)]
    if segment_compare::by_tree() {
        // 木の値は、この輪と同じ控えで引く。
        let cache = &mut walk.style_cache;
        let tree = build_box_tree(cache, &blocks, elems, css, walk.resolve_ctx);
        walk.with_tree_values(&tree, blocks);
        return walk.finish();
    }
    let mut blocks = blocks.into_iter();
    while let Some(block) = blocks.next() {
        if walk.stops() {
            break;
        }
        walk.block(block, blocks.as_slice(), Source::Style);
    }
    walk.finish()
}

/// 章のブロックを 1 つずつ区間にする間の状態。
struct ChapterWalk<'a, 's, 'c> {
    // 章の間は変わらない物。
    chapter: usize,
    elems: &'a ElemTable,
    book: &'a Book,
    run: LayoutRun<'a>,
    css: &'a StyleSheet,
    resolve_ctx: &'a ResolveContext<'a>,
    font_aliases: &'a FontTable,
    vertical: bool,
    pitch: f32,
    height_scale: f32,
    settings: &'a LayoutSettings,
    /// 中で `run` は行内の組み方の名前に使うので、止める印は別の名前で持つ。
    run_shared: &'a RunShared,
    named: bool,
    shaper: &'a mut Shaper<'s>,
    image_cache: &'a mut ImageCache<'c>,
    svg_fonts: &'a mut SvgFontCache,
    frames: &'a mut PageFrames,
    /// 紙の版面の流れの中の要素と、その始まりの区間の番号。
    flow_marks: &'a mut Vec<(usize, ElemId)>,
    root_default: Arc<ComputedStyle>,
    // スタイルシートに該当の擬似要素ルールが無ければ解決自体を省く。
    has_warichu: bool,
    has_marker: bool,
    has_first_line: bool,
    has_first_letter: bool,
    has_before: bool,
    has_after: bool,
    /// ページの行の長さ。1 ページ目の見積もりに使う。
    line_len: f32,
    /// 1 ページ目だけ要るときの、行を積む向きの長さの 2 倍。
    first_page: Option<f32>,

    // ブロックを進むごとに変わる物。
    /// 行の長さは、ブロックのページの名前で変わる。
    page_name: u16,
    geometry: PageGeometry,
    line: LineExtent,
    segments: Vec<Segment>,
    /// 計算済みスタイルは Arc で共有し、ヒット時のパス複製と構造体複製を避ける。
    style_cache: StyleCache,
    /// ::marker・::first-line・::first-letter はパスごとに控える。経路の値が等しいものは、
    /// スタイルの木の同じ節に集まるので、節の番号で引く。
    marker_cache: PseudoCache,
    first_line_cache: PseudoCache,
    first_letter_cache: PseudoCache,
    float_cx: TextFloatCx,
    float_planner: TextFloatPlanner,
    /// 背景を外した `html` と `body` のスタイル（元のスタイルと組）。ブロックごとに写さない。
    without_background: [Option<(Arc<ComputedStyle>, Arc<ComputedStyle>)>; 2],
    list_numbers: list_numbers::ListNumbers,
    prev_container_key: Option<String>,
    /// CSS counters: name -> stack of values (nested scopes).
    counters: HashMap<String, Vec<i64>>,
    /// `open-quote` が開いて閉じていない数。
    quotes_open: usize,
    /// counter を適用済みの要素（スタイルの木の節の番号）。経路を複写して覚えない。
    counter_applied: std::collections::HashSet<u32>,
    /// Caption deferred for `caption-side: bottom`.
    deferred_caption: Vec<Segment>,
    /// 下の題から外した箱の余白と線と、直近の行の表。行の無い表なら、題に戻す。
    stripped: Option<StrippedCaption>,
    row_table: Option<u32>,
    /// 下の題を持つ表。
    deferred_table: Option<ElemId>,
    /// 直前の表の行と、その区間の番号。
    open_row: Option<OpenRow>,
    /// 1 ページ目だけ要るときに、そこまでに確かに積んだ長さ。
    filled: f32,
    paper_boxes: Option<paper_boxes::PaperBoxes>,
    marked: std::collections::HashSet<ElemId>,
    /// 直前の表の行の指定と要素。指定が替わり、入れ子でもなければ、次の行は別の表。
    last_table: Option<(Arc<TableSpec>, ElemId)>,
    /// 表の番号ごとの指定。入れ子の表の行は外の表の行と交互に来るので、直前の 1 つでは足りない。
    table_specs: HashMap<u32, Arc<TableSpec>>,
    /// 表の行の集まりとセルの指定は、同じものを続けて作らず共に持つ。
    row_group: Option<Arc<RowGroup>>,
    last_row_spec: Option<Arc<RowSpec>>,
    /// 直前のブロックの祖先の番号と、組んでいる表。表の前後に同じ箱のブロックがあるかを見る。
    /// 包む箱（余白や枠を持つ祖先）のある表を、行の来た順に積む。表の外のブロックが来たら下ろす。
    open_tables: Vec<Arc<table::TableSpec>>,
    prev_elem: Option<ElemId>,
    cell_spec: Option<Arc<CellSpec>>,
    /// 直前のセルを作ったスタイルと結合の数。同じなら指定を作り直さない。
    cell_style: Option<(Arc<ComputedStyle>, (usize, usize))>,
    overlay_boxes: OverlayBoxes,
    percent_memo: PercentMemos,
    /// 表ごとの、塊として流すかの判定。
    flowed: HashMap<ElemId, Option<flow_table::Flowed>>,
    /// 流すと決めた順。寄せはこの順に当てる。
    flowed_order: Vec<ElemId>,
    /// `display` で作る表の状態。
    virtual_tables: virtual_table::VirtualTables,
}

/// 擬似要素のスタイルを、経路の節の番号で控える。
type PseudoCache = HashMap<u32, Option<Arc<ComputedStyle>>>;

impl ChapterWalk<'_, '_, '_> {
    /// ブロック 1 つを区間にして書き足す。`rest` はこの後のブロック。
    fn block(&mut self, mut block: Block, rest: &[Block], source: Source) {
        let Self {
            shaper,
            chapter,
            elems,
            book,
            run,
            css,
            resolve_ctx,
            font_aliases,
            vertical,
            image_cache,
            svg_fonts,
            frames,
            pitch,
            height_scale,
            flow_marks,
            settings,
            run_shared,
            named,
            page_name,
            geometry,
            line,
            segments,
            style_cache,
            root_default,
            has_warichu,
            has_marker,
            has_first_line,
            has_first_letter,
            has_before,
            has_after,
            marker_cache,
            first_line_cache,
            first_letter_cache,
            float_cx,
            float_planner,
            without_background,
            list_numbers,
            prev_container_key,
            counters,
            quotes_open,
            counter_applied,
            deferred_caption,
            stripped,
            row_table,
            deferred_table,
            open_row,
            line_len,
            first_page,
            filled,
            paper_boxes,
            marked,
            last_table,
            table_specs,
            row_group,
            last_row_spec,
            open_tables,
            prev_elem,
            cell_spec,
            cell_style,
            overlay_boxes,
            percent_memo,
            flowed,
            flowed_order,
            virtual_tables,
        } = self;
        let chapter = *chapter;
        let elems = *elems;
        let book = *book;
        let run = *run;
        let css = *css;
        let resolve_ctx = *resolve_ctx;
        let font_aliases = *font_aliases;
        let vertical = *vertical;
        let pitch = *pitch;
        let height_scale = *height_scale;
        let settings = *settings;
        let run_shared = *run_shared;
        let named = *named;
        let has_warichu = *has_warichu;
        let has_marker = *has_marker;
        let has_first_line = *has_first_line;
        let has_first_letter = *has_first_letter;
        let has_before = *has_before;
        let has_after = *has_after;
        let line_len = *line_len;
        let first_page = *first_page;
        // 祖先から要素までの各深さのスタイル（1 回の走査で全部の深さを取る）。
        // 根から末尾への行の番号と要素の参照を、ブロックごとに 1 度だけ広げる。
        let mut block_rows = elems.chain(block.elem).ids();
        let mut block_refs: Vec<&ElemRef> = block_rows.iter().map(|&id| elems.get(id)).collect();
        // いちばん内側の表が、塊として流す表か。
        let flow = flow_table::innermost_table(&block_refs)
            .filter(|_| !run.shared.paper && !book.fixed_layout)
            .and_then(|at| {
                let id = block_rows[at];
                let decided = flowed.entry(id).or_insert_with(|| {
                    if block_refs[..at]
                        .iter()
                        .any(|e| tag_role(&e.tag) == Some(TableRole::Cell))
                    {
                        return None;
                    }
                    let flow_table::OnlyCell {
                        cell,
                        fixed_width,
                        blocks: inner,
                    } = flow_table::only_cell(id, &block, rest, elems)?;
                    let path = elems.chain(cell).ids();
                    let refs: Vec<&ElemRef> = path.iter().map(|&id| elems.get(id)).collect();
                    let chain = resolve_chain(
                        &mut *style_cache,
                        elems,
                        css,
                        resolve_ctx,
                        root_default,
                        &path,
                        &refs,
                    );
                    // 行などの `::before`・`::after` は、表の組版の扱いのままにする。
                    let generated = (has_before || has_after)
                        && (at..path.len() - 1).any(|i| {
                            ["before", "after"].iter().any(|pseudo| {
                                css.resolve_pseudo_with_parent(
                                    &refs[..=i],
                                    &chain[i].1,
                                    resolve_ctx,
                                    pseudo,
                                )
                                .is_some()
                            })
                        });
                    let left = |chain: &[(u32, Arc<ComputedStyle>)]| {
                        chain.last().is_some_and(|(_, st)| {
                            matches!(st.text_align, TextAlign::Start | TextAlign::Justify)
                        })
                    };
                    let plain = !generated
                        && flow_table::is_plain(&chain, at, vertical)
                        && (!fixed_width
                            || !flow_table::sized(&chain[at].1, vertical)
                                && left(&chain)
                                && inner.iter().all(|&block| {
                                    let path = elems.chain(block).ids();
                                    let refs: Vec<&ElemRef> =
                                        path.iter().map(|&id| elems.get(id)).collect();
                                    left(&resolve_chain(
                                        &mut *style_cache,
                                        elems,
                                        css,
                                        resolve_ctx,
                                        root_default,
                                        &path,
                                        &refs,
                                    ))
                                }))
                        // 幅や背景のある列は、表の組版が使う。
                        && column_specs(&refs[..=at], &chain[at].1, css, resolve_ctx)
                            .iter()
                            .all(|c| {
                                c.sizes == Default::default()
                                    && c.edges == [None; 4]
                                    && c.background.is_none()
                                    && c.picture.is_none()
                                    && c.group.as_ref().is_none_or(|g| {
                                        g.edges == [None; 4]
                                            && g.background.is_none()
                                            && g.picture.is_none()
                                    })
                            })
                        && chain
                            .last()
                            .is_some_and(|(_, st)| st.orthogonal(vertical, resolve_ctx).is_none());
                    plain.then(|| flow_table::Flowed {
                        cell,
                        rtl: at > 0 && chain[at - 1].1.direction_rtl,
                        style: Arc::clone(&chain[at].1),
                        from: segments.len(),
                        to: segments.len(),
                    })
                });
                if decided.is_some() && flowed_order.last() != Some(&id) {
                    flowed_order.push(id);
                }
                decided.as_ref().map(|t| (id, t.cell))
            });
        // 流す表の行の塊は、セルの要素の塊として組む。
        let mut flowed_row = false;
        if let Some((_, cell)) = flow {
            if tag_role(&block.tag) == Some(TableRole::Row) {
                block.tag = "div".into();
                block.elem = cell;
                flowed_row = true;
                block_rows = elems.chain(cell).ids();
                block_refs = block_rows.iter().map(|&id| elems.get(id)).collect();
            }
        }
        let mut chain = resolve_chain(
            &mut *style_cache,
            elems,
            css,
            resolve_ctx,
            root_default,
            &block_rows,
            &block_refs,
        );
        chain = source.chain(chain, style_cache, elems, &block_rows, flowed_row);
        // 紙の版面の `html` と `body` の `transform` は、組み終えた紙の全体に当てる
        // （[`transform_sheet`]）。ここで箱や字に持たせると 2 度当たる。
        if run.shared.paper {
            for ((_, st), elem) in chain.iter_mut().zip(&block_refs).take(2) {
                if matches!(&*elem.tag, "html" | "body") && !st.transform.is_empty() {
                    std::sync::Arc::make_mut(st).transform.clear();
                }
            }
        }
        // `display` で作る表は、経路の名前を役の名前に替えてから組む。
        let spliced = virtual_tables.splice(
            &mut chain,
            &block_rows,
            &block_refs,
            &block,
            rest,
            elems,
            &mut |leaf| {
                let rows = elems.chain(leaf).ids();
                let refs: Vec<&ElemRef> = rows.iter().map(|&id| elems.get(id)).collect();
                resolve_chain(
                    &mut *style_cache,
                    elems,
                    css,
                    resolve_ctx,
                    root_default,
                    &rows,
                    &refs,
                )
            },
            &|| run_shared.cancelled(),
        );
        let spliced = match spliced {
            virtual_table::Splice::Skip => return,
            virtual_table::Splice::Plain => None,
            virtual_table::Splice::Table(spliced) => Some(spliced),
        };
        // CSS の照合は元の経路で、並びの位置を使う所は差し込んだ経路で読む。
        let (css_refs, block_refs): (_, Vec<&ElemRef>) = match &spliced {
            Some(spliced) => {
                block_rows.clone_from(&spliced.rows);
                (Some(block_refs), spliced.refs.iter().collect())
            }
            None => (None, block_refs),
        };
        let css_refs: &[&ElemRef] = css_refs.as_deref().unwrap_or(&block_refs);
        if let Some(leaf) = block_refs.last().filter(|_| spliced.is_some()) {
            if tag_role(&leaf.tag).is_some() {
                block.tag = leaf.tag.to_string();
            }
        }
        let block_len = block_rows.len();
        let content_length = resolve_percent_boxes(
            &mut chain,
            vertical,
            line.length,
            run_shared.paper,
            &mut *percent_memo,
            |depth, node, style| {
                let row = block_rows[depth];
                // 空白でない字を直に持つ箱は、中身が流れの中にある。
                !overlay_boxes.has_text(row, std::iter::once(&block).chain(rest))
                    && overlay_boxes.holds(row, style, elems, |child| {
                        let mut refs = block_refs[..=depth].to_vec();
                        refs.push(elems.get(child));
                        let parent = std::sync::Arc::clone(style_cache.style(node));
                        let position_free = css.selector_relations().position_free();
                        let id = style_cache.child(elems, node, child, position_free, || {
                            css.resolve_step(&refs, &parent, resolve_ctx, false)
                        });
                        std::sync::Arc::clone(style_cache.style(id))
                    })
            },
        );
        // 一覧の項目の番号。隠れた項目も、位置を数えるためにここで見る。
        let item_numbers = if block_refs.iter().any(|e| e.tag == "li") {
            let styles: Vec<&ComputedStyle> = chain.iter().map(|(_, st)| &**st).collect();
            list_numbers.number(&block_rows, &block_refs, &styles)
        } else {
            Vec::new()
        };
        let item_numbers = source.item_numbers(item_numbers);
        // 経路の値が決まる節の番号（スタイルの木の節は、経路の値が等しければ同じ）。
        let block_node = chain.last().map_or(u32::MAX, |(id, _)| *id);
        let block_style = match chain.last() {
            Some((_, st)) => std::sync::Arc::clone(st),
            None => std::sync::Arc::clone(root_default),
        };
        // 中身を飛ばす要素の塊は、中身の無い要素と同じで何も出さない。
        let skipped = block_style.display_none
            || block_style.content_hidden
            || (block_style.visibility_hidden && block_style.visibility_collapse);
        if source.skips(skipped, flowed_row) {
            return;
        }
        if first_page.is_some() {
            #[cfg(test)]
            FIRST_PAGE_BLOCKS.with(|w| w.set(w.get() + 1));
            *filled += least_block_extent(&block, &chain, &block_refs, line_len);
        }
        // `display: none` の `<br>` は改行しない。本文の字の位置はそのまま。
        if block
            .inlines
            .iter()
            .any(|i| matches!(i, Inline::Break { .. }))
        {
            block.inlines.retain(|inline| match inline {
                Inline::Break { elem, .. } => {
                    !resolve_cached(
                        &mut *style_cache,
                        elems,
                        css,
                        resolve_ctx,
                        root_default,
                        *elem,
                    )
                    .display_none
                }
                _ => true,
            });
        }
        if run_shared.paper {
            for (((_, st), elem), &row) in chain.iter().zip(&block_refs).zip(&block_rows) {
                // 絶対配置の箱の中は、紙の流れの位置を持たない。
                if matches!(st.position, Position::Absolute | Position::Fixed) {
                    break;
                }
                let holds = matches!(st.position, Position::Relative | Position::Sticky)
                    || !st.transform.is_empty();
                if holds && !matches!(&*elem.tag, "html" | "body") && marked.insert(row) {
                    flow_marks.push((segments.len(), row));
                }
            }
        }
        if let Some(boxes) = paper_boxes.as_mut() {
            for row in boxes.empty_before(block.elem.index(), elems) {
                if boxes.take(row) {
                    segments.extend(paper_box_segment(
                        row,
                        true,
                        BoxSource {
                            cache: &mut *style_cache,
                            root_default,
                            elems,
                            css,
                            resolve_ctx,
                            vertical,
                            chapter,
                        },
                    ));
                }
            }
            // 段落の区間が飾りを描く要素は、位置指定の箱と、いちばん内の飾りの要素。
            let positioned = out_of_flow_at(&chain, &block_refs, &block_rows, true).map(|(k, _)| k);
            let boxed = chain.iter().rposition(|(_, st)| style_has_box(st));
            for (depth, &row) in block_rows.iter().enumerate() {
                if boxes.take(row) && Some(depth) != positioned && Some(depth) != boxed {
                    segments.extend(paper_box_segment(
                        row,
                        false,
                        BoxSource {
                            cache: &mut *style_cache,
                            root_default,
                            elems,
                            css,
                            resolve_ctx,
                            vertical,
                            chapter,
                        },
                    ));
                }
            }
        }
        // セルの中の段落・見出し・一覧は、行の区間にまとめて欄の中に並べる。flex・grid・位置指定・
        // 向きの違う箱は、今の組み方のままにする。
        let cell = cell_place(&block_rows, &block_refs).filter(|_| {
            flow.is_none()
                && block_style.orthogonal(vertical, resolve_ctx).is_none()
                && chain.iter().all(|(_, st)| {
                    !matches!(st.position, Position::Absolute | Position::Fixed)
                        && !matches!(
                            st.display,
                            Display::Flex
                                | Display::InlineFlex
                                | Display::Grid
                                | Display::InlineGrid
                        )
                })
        });
        // 行の途中ではページを分けられないので、セルの中の改ページと名前付きページは読まない。
        let in_cell = cell.is_some() && tag_role(&block.tag) != Some(TableRole::Row);
        let named_depth = cell
            .filter(|_| in_cell)
            .map_or(block_refs.len(), |c| c.row_depth);
        // A deferred bottom caption flushes when the table ends.
        // 続けて並ぶ次の表の行や題が来たときも、表は終わっている。
        if !deferred_caption.is_empty()
            && (deferred_table.is_some_and(|table| !block_rows.contains(&table))
                || (!matches!(
                    tag_role(&block.tag),
                    Some(TableRole::Caption | TableRole::Row)
                ) && cell.is_none()))
        {
            restore_caption_box(&mut *deferred_caption, stripped.take());
            segments.append(&mut *deferred_caption);
            *deferred_table = None;
        }
        let block_segments_start = segments.len();
        let name = if named {
            let used = block_page_name(
                block_refs[..named_depth]
                    .iter()
                    .zip(&chain)
                    .map(|(elem, (_, style))| (elem.tag.as_ref(), &**style)),
            );
            frames.names.id(used)
        } else {
            0
        };
        let renamed = (name != *page_name).then_some(name);
        if renamed.is_some() {
            *page_name = name;
            *geometry = frames.section(run.state, name);
            *line = line_extent(*geometry, pitch, vertical);
            float_cx.line_len = line.length;
        }
        // 前のブロックの後の改ページと名前の変わり目は、1 つの区間にまとめる（空きページより先に
        // 名前を切り替える）。
        let (before, after) = source.breaks(&block_style);
        let break_before = before.is_some() && !in_cell;
        match segments.last_mut() {
            Some(Segment::PageBreak(parity, last)) if renamed.is_some() => {
                *last = renamed;
                if break_before {
                    *parity = before.flatten().or(*parity);
                }
            }
            _ if break_before || renamed.is_some() => {
                let parity = before.flatten().filter(|_| break_before);
                segments.push(Segment::PageBreak(parity, renamed));
            }
            _ => {}
        }
        // Counter reset/set/increment on ancestors and the block
        // itself, once per element instance.
        for (id, st) in &chain {
            if counter_applied.insert(*id)
                && (!st.counter_reset.is_empty()
                    || !st.counter_set.is_empty()
                    || !st.counter_increment.is_empty())
            {
                apply_counters(st, &mut *counters);
            }
        }
        if item_numbers.is_empty() {
            counters.remove("list-item");
        } else {
            counters.insert("list-item".to_string(), item_numbers.clone());
        }
        let in_row = tag_role(&block.tag) == Some(TableRole::Row) || cell.is_some();
        // 行の箱の飾りは、行の要素までから取る。
        let box_len = cell.map_or(block_len, |c| c.row_depth);
        let mut items: Vec<Item> = Vec::new();
        // `items` に送りより背の高い画像を入れたら立てる。区間へ移すときに取る。
        let tall_images = std::cell::Cell::new(false);
        // Default first-line indent: 1em for paragraphs that are not
        // centred or end aligned, unless CSS sets text-indent
        // (an inherited value counts as set, even when it is zero).
        let indent = if let Some(px) = block_style.text_indent {
            // 割合は行分けが解く。ここで足すのは、長さの分だけ。
            if block_style.edges.has(EdgeRules::INDENT_PERCENT) {
                unpack_indent(px).1
            } else {
                px
            }
        } else if !run_shared.paper
            && block.tag == "p"
            && !in_row
            && flow.is_none()
            && !matches!(block_style.text_align, TextAlign::Center | TextAlign::End)
        {
            block_style.font_size
        } else {
            0.0
        };
        // セルの中の一覧などの入れ子の余白と `padding` は、行の頭の空きにする。ぶら下げは、
        // その空きより外へ出さない。
        // 右から左の横組みの欄は、行の始まりが右なので、空きは行の終わりの側の指定にする。
        let mut end_inset = 0.0;
        let indent = match cell {
            Some(cell) if in_cell => {
                let lead = cell_lead(
                    &chain[cell.cell_depth.min(chain.len())..],
                    vertical,
                    line.length,
                    run_shared.paper,
                );
                if block_style.direction_rtl && !vertical {
                    end_inset = lead;
                    indent.max(0.0)
                } else {
                    (lead + indent).max(0.0)
                }
            }
            _ => indent,
        };
        if indent != 0.0 {
            // Negative text-indent is the hanging-indent form:
            // first line starts before the wrapped lines.
            items.push(Item::Indent(indent));
        }
        // 行頭の印の項目の数。
        let mut marker_items = 0;
        if block.tag == "li" && block_style.display != Display::Contents {
            // List marker (not part of plain text / search).
            let marker_style = if !has_marker {
                None
            } else if let Some(cached) = marker_cache.get(&block_node) {
                cached.clone()
            } else {
                let resolved = css
                    .resolve_pseudo_with_parent(css_refs, &block_style, resolve_ctx, "marker")
                    .map(std::sync::Arc::new);
                marker_cache.insert(block_node, resolved.clone());
                resolved
            };
            let effective: &ComputedStyle = marker_style.as_deref().unwrap_or(block_style.as_ref());
            let mut run = RunStyle::from_computed(effective, settings, font_aliases);
            run.share_line_height(effective, &block_style);
            let ordered = block_refs
                .iter()
                .rev()
                .find(|e| matches!(e.tag.as_ref(), "ol" | "ul" | "menu"))
                .is_some_and(|e| e.tag == "ol");
            let number = item_numbers.last().copied().unwrap_or(1);
            // 読めない絵の印は、`list-style-type` の印に戻る。
            let marker_image = block_style.list_style_image.as_deref().and_then(|url| {
                resolve_image_url(url, !block_style.images.as_stored(), book, image_cache)
            });
            let marker = marker_text(
                css,
                &block_style,
                effective,
                elems.get(block.elem),
                counters,
                ordered,
                number,
                marker_image.is_some(),
            );
            if let Some(image) = marker_image {
                // 高さは 0.9em、幅は絵の比から。横に長い絵は 2em に収める。縦書きでも絵は回さない。
                let ratio = image.width() as f32 / image.height().max(1) as f32;
                let mut height = block_style.font_size * 0.9;
                let width = (height * ratio).min(block_style.font_size * 2.0);
                height = height.min(width / ratio);
                let (advance, cross) = if vertical {
                    (height, width)
                } else {
                    (width, height)
                };
                let rendering = block_style.images.rendering();
                let meta = (rendering != Default::default()).then(|| {
                    Box::new(ImageMeta {
                        rendering,
                        ..Default::default()
                    })
                });
                items.push(Item::InlineImage {
                    image,
                    width,
                    height,
                    advance: advance + block_style.font_size * 0.18,
                    cross,
                    hidden: block_style.visibility_hidden,
                    lift: None,
                    valign: BoxAlign::Baseline,
                    font: 0.0,
                    at: u32::MAX,
                    meta,
                });
            } else if vertical && marker.len() > 1 {
                let mut item = shaper.shape_tcy(&marker, block_style.font_size, &run, 0);
                if let Item::Tcy { glyphs, .. } = &mut item {
                    for g in glyphs {
                        g.marks.set_annotation(true);
                    }
                }
                items.push(item);
            } else {
                // 番号と黒丸の印は、横組みでは後ろを空ける。本が字で指定した印には足さない。
                let written = effective.content.is_some()
                    || block_style.list_style_type.as_deref().is_some_and(|t| {
                        let t = t.trim_start();
                        t.starts_with(['"', '\'']) || t.starts_with("symbols(")
                    });
                let mut marker = marker;
                if !vertical && !written && marker.ends_with(['.', '•', '○', '■']) {
                    marker.push(' ');
                }
                for mut g in shaper.shape(&marker, block_style.font_size, vertical, &run, 0) {
                    g.marks.set_annotation(true);
                    items.push(Item::Glyph(g));
                }
            }
            marker_items = items.len();
        }

        // 表の行の枠と背景は、行の指定として持ち、区間の箱にはしない。
        let known_tables = table_specs.len();
        // 位置指定や直交の中の行はセルの中の塊をまとめないが、行の指定は持つ。
        let row_depth = cell
            .map(|cell| cell.row_depth)
            .or_else(|| (tag_role(&block.tag) == Some(TableRole::Row)).then_some(chain.len()));
        let row_spec = row_depth.map(|row_depth| {
            let spec = row_spec_of(
                &chain[..row_depth],
                &block_refs[..row_depth],
                settings,
                css,
                resolve_ctx,
                &mut *table_specs,
                &mut *row_group,
                (vertical, line.length, run.shared.paper),
            );
            shared_row_spec(&mut *last_row_spec, spec)
        });
        table::mark_box_sides(
            &mut *open_tables,
            table::BlockPlace {
                row: row_spec.as_deref(),
                chain: &chain,
                block_rows: &block_rows,
                previous: prev_elem.map(|prev| elems.chain(prev)),
                new_table: table_specs.len() > known_tables,
                caption_waiting: !deferred_caption.is_empty(),
            },
        );
        // 下の題は表の後ろに置くので、後ろの行の前にある中身に数えない。
        if !(tag_role(&block.tag) == Some(TableRole::Caption)
            && block_style.caption_side == CaptionSide::Bottom)
        {
            *prev_elem = Some(block.elem);
        }
        // 表の指定が替わり、入れ子でもなければ、この行は前の行と別の表の始まり。
        let starts_table = row_spec.as_ref().is_some_and(|row| {
            let Some((last, last_elem)) = &last_table else {
                return false;
            };
            if last.id == row.table.id {
                return false;
            }
            // 中の表に入る行は前の表が経路にあり、中の表から戻る行は前の行の経路に今の表がある。
            let nested = chain.iter().any(|(node, _)| *node == last.id)
                || chain
                    .iter()
                    .position(|(node, _)| *node == row.table.id)
                    .is_some_and(|depth| {
                        elems.chain(*last_elem).ids().contains(&block_rows[depth])
                    });
            !nested
        });
        if let Some(row) = &row_spec {
            *last_table = Some((Arc::clone(&row.table), block.elem));
            *row_table = Some(row.table.id);
            *stripped = stripped
                .take()
                .filter(|caption| caption.table != row.table.id);
        }
        let site = BlockSite {
            block: &block,
            chain: &chain,
            block_refs: &block_refs,
            css_refs,
            block_rows: &block_rows,
            block_style: &block_style,
            cell,
        };
        let BlockBox {
            background: block_background,
            columns: block_columns,
            radius: block_radius,
            style: box_style,
            boxed,
            depth: box_depth,
            out_of_flow_depth,
        } = block_box(
            &BlockPath { site, box_len },
            run_shared.paper,
            settings,
            &mut *without_background,
            row_spec.is_some(),
        );
        // 表を囲む箱の下の題は、箱の中で表の後ろに続くので、始めの側の余白と線を持たない。
        let bottom_caption = tag_role(&block.tag) == Some(TableRole::Caption)
            && block_style.caption_side == CaptionSide::Bottom;
        let box_style = match box_style {
            Some(mut st) if bottom_caption => {
                let table = block_refs
                    .iter()
                    .rposition(|e| tag_role(&e.tag) == Some(TableRole::Table));
                if let Some(table) = table.filter(|&at| boxed.is_some_and(|depth| at > depth)) {
                    let side = usize::from(vertical);
                    let id = chain[table].0;
                    if *row_table != Some(id) {
                        *stripped = Some(StrippedCaption {
                            table: id,
                            from: deferred_caption.len(),
                            side,
                            padding: st.padding_sides[side],
                            border: st.border_widths[side],
                        });
                    }
                    st.padding_sides[side] = 0.0;
                    st.border_widths[side] = 0.0;
                }
                Some(st)
            }
            other => other,
        };
        let out_of_flow = || {
            out_of_flow_depth.as_ref().map(|(k, ancestors)| {
                Box::new(OutOfFlow {
                    elem: block_rows[*k],
                    style: std::sync::Arc::clone(&chain[*k].1),
                    inner_box: box_depth.is_some_and(|d| d > *k),
                    image: false,
                    ancestors: ancestors.clone(),
                    flow: BoxFlow::Out,
                    stack: if run_shared.paper {
                        stack_of(&chain, &block_rows, &block_refs, *k)
                    } else {
                        Default::default()
                    },
                    row: row_spec.clone(),
                })
            })
        };
        let first_line_style = if !has_first_line {
            None
        } else if let Some(cached) = first_line_cache.get(&block_node) {
            cached.as_deref().cloned().map(Box::new)
        } else {
            let resolved = css
                .resolve_pseudo_with_parent(css_refs, &block_style, resolve_ctx, "first-line")
                .map(|style| declared_first_line(style, &block_style, settings))
                .map(std::sync::Arc::new);
            first_line_cache.insert(block_node, resolved.clone());
            resolved.as_deref().cloned().map(Box::new)
        };
        let first_letter_cached = if !has_first_letter {
            None
        } else if let Some(cached) = first_letter_cache.get(&block_node) {
            cached.clone()
        } else {
            let resolved = css
                .resolve_pseudo_with_parent(css_refs, &block_style, resolve_ctx, "first-letter")
                .map(std::sync::Arc::new);
            first_letter_cache.insert(block_node, resolved.clone());
            resolved
        };
        let first_letter_style = first_letter_cached.as_deref().cloned().or_else(|| {
            // `initial-letter: N` without ::first-letter:
            // enlarge the first character to N lines
            // (drop-cap wrapping of following lines is
            // approximated by the inline enlargement).
            block_style.initial_letter.map(|lines| {
                let mut st = (*block_style).clone();
                st.font_size = (st.font_size * lines).min(st.font_size * 4.0);
                st
            })
        });
        // Block-direction margins for this writing mode; applied
        // once per block (first flush carries `before`, the
        // final flush carries `after` via the segment order).
        // 紙の版面の `body` の余白は版面を寄せて取るので、`body` 直下の字には足さない。
        let (margin_before, margin_after) = if in_row || (run_shared.paper && block.tag == "body") {
            (0.0, 0.0)
        } else if vertical {
            (block_style.margin_right, block_style.margin_left)
        } else {
            (block_style.margin_top, block_style.margin_bottom)
        };
        let container_tag = container_tag_of(
            chapter,
            &chain,
            &block_refs,
            &block_style,
            prev_container_key.as_deref(),
        );
        *prev_container_key = container_tag.as_ref().map(|t| t.key.clone());
        // Element-level writing-mode differing from the book flow.
        // flex・grid の中の段落は入れ物が組むので、向きの違う箱にせず、行内の切り替えにする。
        // 紙の版面の位置指定の箱は、入れ物の中でも箱の向きで整形する。
        let writing_override = block_style.orthogonal(vertical, resolve_ctx).filter(|_| {
            container_tag.is_none() || (run_shared.paper && out_of_flow_depth.is_some())
        });
        // 表の行と flex・grid の項目の余白は、入れ物の組み方が決める。
        // `li` などの中の塊の画像と表は、ここで決める行の空きを読まないので、祖先の余白や `padding`
        // の分だけ下がらない。箱の木が入ったら外す。
        let line_margins = if in_row || container_tag.is_some() {
            (0.0, 0.0)
        } else {
            block_line_margins(
                &chain,
                &block_refs,
                writing_override.unwrap_or(vertical),
                line.length,
                boxed,
                run_shared.paper,
                settings,
            )
        };
        // 本と向きの違う段落は、中の字をその段落の向きで整形する。行内の切り替えの扱いにすると、
        // 段落の字が 1 つのかたまりになって、折り返せない。
        let page_vertical = vertical;
        let vertical = writing_override.unwrap_or(vertical);
        // 区間の行を分けるときに使う指定の要素。セルの中はセルの要素、flex・grid の中は項目の
        // 要素、ほかは段落の要素。
        let breaker_style: &ComputedStyle = match (cell, container_tag.as_ref()) {
            (Some(c), _) if in_cell => &chain[c.cell_depth.min(chain.len()) - 1].1,
            (_, Some(tag)) => &tag.item,
            _ => &block_style,
        };
        // その行分けが字下げの語か割合を持つと、続きの区間にも字下げの長さを渡す。
        let continued = breaker_style.edges.has(EdgeRules::INDENT_HANGING)
            || breaker_style.edges.has(EdgeRules::INDENT_EACH_LINE)
            || breaker_style.edges.has(EdgeRules::INDENT_PERCENT);
        // A block of only no-break or ideographic spaces (and `<br/>`) is a blank line. In
        // vertical text those spaces are `Item::Space`, which has no glyph to make it count.
        let blank_text_block = block
            .inlines
            .iter()
            .any(|i| matches!(i, Inline::Text { .. }))
            && block.inlines.iter().all(|i| match i {
                Inline::Text { text, .. } => text
                    .chars()
                    .all(|c| c.is_ascii_whitespace() || matches!(c, '\u{a0}' | '\u{3000}')),
                Inline::Break { .. } => true,
                _ => false,
            });
        // その空白は本文に字を出さないので、字形はどれも次の字の位置に置き、長さを持たせない。
        // 組版は字の数だけ位置を進めるので、ここでそろえないと次の段落の字の位置に重なる。
        let blank_at = crate::html::is_blank_line_block(&block.inlines)
            .then(|| block.inlines.first().map(Inline::char_offset))
            .flatten()
            .map(|at| u32::try_from(at).unwrap_or(u32::MAX));
        let mut word_runs: Vec<word_runs::WordRun> = Vec::new();
        // セルの中の塊の寄せは、欄の中の指定にする（行の区間の寄せは 1 つしか持てない）。
        let cell_align = Some(flow_align(&block_style, vertical)).filter(|&align| {
            align != TextAlign::Start && cell.is_some_and(|c| block_refs.len() > c.cell_depth)
        });
        // 辞書で語に分ける文字の区切りは、要素の境をまたいで段落の画面の字から引く。
        #[cfg(feature = "complex-scripts")]
        let dictionary_words = complex::DisplayWords::of(&block.inlines);
        let graphemes = graphemes::DisplayGraphemes::of(&block.inlines);
        let mut flush = BlockFlush {
            at: FlushAt {
                site,
                book,
                chapter,
                settings,
                paper: run_shared.paper,
                height_scale,
                in_cell,
                in_row,
                flowed: flow.is_some(),
                end_inset,
                cell_align,
                blank_at,
                blank_text_block,
                block_background,
                block_columns: &block_columns,
                block_radius,
                line_margins,
                margin_before,
                margin_after,
                container_tag: &container_tag,
                writing_override,
                box_style: &box_style,
                first_line_style: &first_line_style,
                out_of_flow: &out_of_flow,
                indent,
                continued,
                no_first_letter: first_letter_style.is_none(),
                tall_images: &tall_images,
                row_spec: &row_spec,
            },
            after_marker: (in_cell && marker_items > 0).then_some(marker_items),
            flushed: 0,
            own_flushed: 0,
            detached: false,
            starts_table,
        };

        let inline_boxes = block_items(InlineStage {
            site,
            block_node,
            chapter,
            page_vertical,
            vertical,
            in_row,
            flowed: flow.is_some(),
            marker_items,
            first_letter_style: &first_letter_style,
            container_tag: &container_tag,
            out_of_flow: &out_of_flow,
            has_before,
            has_after,
            has_warichu,
            book,
            elems,
            css,
            resolve_ctx,
            root_default,
            font_aliases,
            settings,
            run,
            run_shared,
            line: *line,
            content_length,
            geometry: *geometry,
            shaper,
            image_cache,
            svg_fonts,
            style_cache: &mut *style_cache,
            counters: &mut *counters,
            quotes_open: &mut *quotes_open,
            items: &mut items,
            segments: &mut *segments,
            word_runs: &mut word_runs,
            flush: &mut flush,
            graphemes: &graphemes,
            #[cfg(feature = "complex-scripts")]
            dictionary_words: &dictionary_words,
            writing_override,
            tall_images: &tall_images,
            indent,
            cell_spec: &mut *cell_spec,
            cell_style: &mut *cell_style,
        });
        // `display` で作るセルは解析が区切りを作らないので、塊の終わりに足す。同じセルが次の塊へ
        // 続くときは、`join_row` が取り除く。
        if let (Some(_), Some(cell)) = (spliced.as_ref().filter(|s| s.end_cell), cell) {
            if let Some((_, style)) = chain.get(cell.cell_depth - 1) {
                let spec = cell_spec_of(style, (1, 1), vertical, run_shared.paper);
                let spec = shared_cell_spec(cell_spec, spec);
                *cell_style = None;
                items.push(Item::CellEnd { spec });
            }
        }
        items.push(Item::Break(NO_BREAK_OFFSET));
        if tag_role(&block.tag) == Some(TableRole::Caption)
            && block_style.caption_side == CaptionSide::Bottom
        {
            // いちばん外の表が終わるまで持つ。入れ子の表のすぐ下に置くのは、箱の木で直す。
            // 箱の木が入ったら外す。
            *deferred_table = block_refs
                .iter()
                .zip(&block_rows)
                .find(|(elem, _)| tag_role(&elem.tag) == Some(TableRole::Table))
                .map(|(_, &id)| id);
            if let Some((lo, hi)) = text_extent(&mut items) {
                run.state
                    .bottom_captions
                    .borrow_mut()
                    .push((chapter, lo, hi));
            }
            flush.flush(
                &mut *deferred_caption,
                &mut items,
                shaper,
                &mut word_runs,
                vertical,
            );
        } else {
            flush.flush(&mut *segments, &mut items, shaper, &mut word_runs, vertical);
        }
        if !inline_boxes.is_empty() {
            let mut boxed = Vec::new();
            for mut inline_box in inline_boxes {
                let mut carry = whitespace::Carry::LINE_START;
                inline_box.swap(&mut items, &mut *segments, &mut carry);
                items.push(Item::Break(NO_BREAK_OFFSET));
                flush.detached = true;
                flush.flush(
                    &mut *segments,
                    &mut items,
                    shaper,
                    &mut word_runs,
                    inline_box.vertical,
                );
                inline_box.swap(&mut items, &mut *segments, &mut carry);
                let mut own = std::mem::take(&mut inline_box.segments);
                own.iter_mut().for_each(|s| inline_box.restyle(s));
                boxed.append(&mut own);
            }
            // 静的な位置は段落の頭にする。位置指定の箱の中の段落では、外の箱の後ろに置く。
            let at = if out_of_flow_depth.is_some() {
                segments.len()
            } else {
                block_segments_start
            };
            segments.splice(at..at, boxed);
        }
        if let Some(parity) = after.filter(|_| !in_cell) {
            segments.push(Segment::PageBreak(parity, None));
        }
        float_planner.observe(
            &chain,
            &block_refs,
            block_segments_start..segments.len(),
            &mut *segments,
            *float_cx,
        );
        if let Some(table) = flow.and_then(|(id, _)| flowed.get_mut(&id)?.as_mut()) {
            table.to = segments.len();
        }
        let row = match &spliced {
            Some(s) => s.row.map(RowId::Box),
            None => cell
                .map(|c| c.row)
                .or((tag_role(&block.tag) == Some(TableRole::Row)).then_some(block.elem))
                .map(RowId::Elem),
        };
        match row {
            Some(row) => {
                let cell = spliced.as_ref().and_then(|s| s.cell);
                join_row(
                    &mut *segments,
                    block_segments_start,
                    &mut *open_row,
                    row,
                    cell,
                );
            }
            None if segments.len() > block_segments_start => *open_row = None,
            None => {}
        }
    }

    /// 残りのブロックを区間にしないでやめるか。
    fn stops(&self) -> bool {
        // 1 ページ目だけ要るときは、確かに 1 ページを超えた所で区間を作るのをやめる。
        self.run.shared.cancelled() || self.first_page.is_some_and(|room| self.filled > room)
    }

    /// ブロックの順に区間にしながら、箱の木の行の葉の値を使う。葉の順がブロックの順と同じことも
    /// 確かめる。飛ばすかどうか、改ページ、一覧の番号、葉と祖先の
    /// スタイルは木から取り、この輪が決めた値と比べる。木に入らないブロックも、流す表を決めるために番号の順で渡し、
    /// 何も書き出さないことを確かめる。
    #[cfg(test)]
    fn with_tree_values(&mut self, tree: &BoxTree, blocks: Vec<Block>) {
        let mut leaves = leaf_blocks(tree).into_iter().peekable();
        let mut blocks = blocks.into_iter();
        let mut index = 0u32;
        while let Some(block) = blocks.next() {
            if self.stops() {
                return;
            }
            let leaf = leaves.next_if(|(at, _)| *at == index).map(|(_, leaf)| leaf);
            let numbers = self
                .elems
                .chain(block.elem)
                .ids()
                .into_iter()
                .filter_map(|id| tree.list_numbers.of(id))
                .collect();
            let in_tree = leaf.is_some();
            let written = self.segments.len() + self.deferred_caption.len();
            self.block(block, blocks.as_slice(), Source::Tree(leaf, numbers));
            assert!(
                in_tree || written == self.segments.len() + self.deferred_caption.len(),
                "block {index} is not in the tree but made segments"
            );
            index += 1;
        }
        assert!(
            leaves.next().is_none(),
            "the leaves are not in the order of the blocks"
        );
    }

    /// 後ろに回した物を足して、章の区間の列を返す。
    fn finish(self) -> Vec<Segment> {
        let Self {
            chapter,
            elems,
            css,
            resolve_ctx,
            vertical,
            run,
            run_shared,
            mut segments,
            mut style_cache,
            root_default,
            mut paper_boxes,
            mut float_planner,
            float_cx,
            mut deferred_caption,
            stripped,
            counters,
            flowed,
            flowed_order,
            line,
            ..
        } = self;
        if let Some(boxes) = paper_boxes.as_mut() {
            for row in boxes.empty_before(elems.len(), elems) {
                if boxes.take(row) {
                    segments.extend(paper_box_segment(
                        row,
                        true,
                        BoxSource {
                            cache: &mut style_cache,
                            root_default: &root_default,
                            elems,
                            css,
                            resolve_ctx,
                            vertical,
                            chapter,
                        },
                    ));
                }
            }
        }
        for table in flowed_order.iter().filter_map(|id| flowed[id].as_ref()) {
            flow_table::narrow(&mut segments, table, vertical, line.length);
        }
        float_planner.finish(&mut segments, float_cx);
        restore_caption_box(&mut deferred_caption, stripped);
        segments.append(&mut deferred_caption);
        if run_shared.paper {
            gather_boxes(&mut segments, elems, run_shared);
        }
        if counter_names_left_out(&counters) {
            run.state.counter_names_left_out.set(true);
        }
        segments
    }
}

/// ブロックの前後の改ページ。`None` は改ページ無し、中の値はページの左右の指定。
type Breaks = (Option<Option<PageParity>>, Option<Option<PageParity>>);

/// ブロックを飛ばすか、その前後の改ページ、一覧の番号、経路のスタイルを、どこから取るか。
enum Source {
    /// ブロックのスタイルと、数えている一覧の番号。
    Style,
    /// 箱の木。行の葉（木に無いブロックは `None`）と、一覧の番号。この輪が決めた値と違えば止まる。
    #[cfg(test)]
    Tree(Option<Leaf>, Vec<i64>),
}

/// 箱の木の行の葉から読んだ値。
#[cfg(test)]
struct Leaf {
    breaks: Breaks,
    /// 葉のスタイルの節の番号。
    style_node: u32,
    /// 葉と祖先の箱の（要素、節の番号、スタイル）。
    boxes: Vec<(ElemId, u32, std::sync::Arc<ComputedStyle>)>,
}

type Chain = Vec<(u32, std::sync::Arc<ComputedStyle>)>;

impl Source {
    /// 経路の値。`resolved` は要素の鎖をたどって引いた値。流す表の行は、木の葉（行）より下の
    /// セルの要素を `resolved` から取る。
    fn chain(
        &self,
        resolved: Chain,
        #[cfg_attr(not(test), allow(unused_variables))] cache: &StyleCache,
        #[cfg_attr(not(test), allow(unused_variables))] elems: &ElemTable,
        #[cfg_attr(not(test), allow(unused_variables))] rows: &[ElemId],
        #[cfg_attr(not(test), allow(unused_variables))] flowed_row: bool,
    ) -> Chain {
        match self {
            Self::Style => resolved,
            #[cfg(test)]
            Self::Tree(None, _) => resolved,
            #[cfg(test)]
            Self::Tree(Some(leaf), _) => {
                let mut chain = Chain::new();
                let mut at = leaf.style_node;
                while at != u32::MAX {
                    let (parent, _, style) = &cache.nodes[at as usize];
                    chain.push((at, std::sync::Arc::clone(style)));
                    at = *parent;
                }
                chain.reverse();
                assert!(
                    chain.len() == resolved.len() || flowed_row && chain.len() < resolved.len()
                );
                for ((node, style), (old_node, old_style)) in chain.iter().zip(&resolved) {
                    assert_eq!(node, old_node, "style nodes in the tree");
                    assert!(
                        std::sync::Arc::ptr_eq(style, old_style),
                        "styles in the tree"
                    );
                }
                for (row, node, style) in &leaf.boxes {
                    let depth = elems.chain(*row).len() - 1;
                    assert_eq!(rows[depth], *row, "a box outside the path of the leaf");
                    assert_eq!(chain[depth].0, *node, "the style node of a box");
                    assert!(
                        std::sync::Arc::ptr_eq(&chain[depth].1, style),
                        "the style of a box"
                    );
                }
                let have = chain.len();
                chain.extend(resolved.into_iter().skip(have));
                chain
            }
        }
    }

    fn item_numbers(&self, counted: Vec<i64>) -> Vec<i64> {
        match self {
            Self::Style => counted,
            #[cfg(test)]
            Self::Tree(_, numbers) => {
                assert_eq!(numbers, &counted, "list numbers in the tree");
                numbers.clone()
            }
        }
    }

    /// 流す表の行は、セルの指定で飛ばすことがある（木の葉は行のもの）。
    fn skips(
        &self,
        by_style: bool,
        #[cfg_attr(not(test), allow(unused_variables))] flowed_row: bool,
    ) -> bool {
        match self {
            Self::Style => by_style,
            #[cfg(test)]
            Self::Tree(leaf, _) => {
                if flowed_row && by_style {
                    return true;
                }
                assert_eq!(leaf.is_none(), by_style, "skipped blocks in the tree");
                leaf.is_none()
            }
        }
    }

    /// 飛ばさないブロックの前後の改ページ。
    fn breaks(&self, style: &ComputedStyle) -> Breaks {
        let by_style = (
            style.page_break_before.then_some(style.break_before_parity),
            style.page_break_after.then_some(style.break_after_parity),
        );
        match self {
            Self::Style => by_style,
            #[cfg(test)]
            Self::Tree(leaf, _) => {
                let breaks = leaf.as_ref().map(|leaf| leaf.breaks);
                assert_eq!(breaks, Some(by_style), "page breaks in the tree");
                breaks.unwrap_or_default()
            }
        }
    }
}

/// 箱の木の行の葉が指すブロックの番号と、その前後の改ページを、木を前から歩いた順に返す。
#[cfg(test)]
fn leaf_blocks(tree: &BoxTree) -> Vec<(u32, Leaf)> {
    let mut found: Vec<(u32, Leaf)> = Vec::new();
    let mut before = None;
    let mut at = ROOT;
    loop {
        let node = &tree.nodes[at as usize];
        match node.kind {
            BoxKind::Lines(run) => {
                let segs = tree.runs[run as usize].segs.clone();
                for seg in &tree.segs[segs.start as usize..segs.end as usize] {
                    if let Seg::Text { block, .. } = seg {
                        let leaf = Leaf {
                            breaks: (before.take(), None),
                            style_node: node.style_node,
                            boxes: boxes_to(tree, at),
                        };
                        found.push((*block, leaf));
                    }
                }
            }
            BoxKind::PageBreak {
                parity,
                after: false,
            } => before = Some(parity),
            BoxKind::PageBreak {
                parity,
                after: true,
            } => {
                if let Some((_, leaf)) = found.last_mut() {
                    leaf.breaks.1 = Some(parity);
                }
            }
            _ => {}
        }
        if node.first_child != NO_BOX {
            at = node.first_child;
            continue;
        }
        loop {
            let node = &tree.nodes[at as usize];
            if node.next_sibling != NO_BOX {
                at = node.next_sibling;
                break;
            }
            if node.parent == NO_BOX {
                return found;
            }
            at = node.parent;
        }
    }
}

/// 箱 `at` と祖先の箱の（要素、節の番号、スタイル）。根の箱は、根の要素が何度も現れる本では
/// 最後の 1 つの値を持つので、入れない（根の値は節の親をたどって取る）。
#[cfg(test)]
fn boxes_to(tree: &BoxTree, mut at: u32) -> Vec<(ElemId, u32, std::sync::Arc<ComputedStyle>)> {
    let mut boxes = Vec::new();
    while at != ROOT && at != NO_BOX {
        let node = &tree.nodes[at as usize];
        if node.style_node != u32::MAX {
            boxes.push((
                node.elem,
                node.style_node,
                std::sync::Arc::clone(&node.style),
            ));
        }
        at = node.parent;
    }
    boxes
}

/// 紙の版面の要素の箱を区間にするのに読む値。
struct BoxSource<'a> {
    cache: &'a mut StyleCache,
    root_default: &'a Arc<ComputedStyle>,
    elems: &'a ElemTable,
    css: &'a StyleSheet,
    resolve_ctx: &'a ResolveContext<'a>,
    vertical: bool,
    chapter: usize,
}

/// `row` の要素の箱を区間にする。`empty` は中身が無いか。
fn paper_box_segment(row: ElemId, empty: bool, source: BoxSource<'_>) -> Option<Segment> {
    let BoxSource {
        cache,
        root_default,
        elems,
        css,
        resolve_ctx,
        vertical,
        chapter,
    } = source;
    let element = elems.chain(row);
    let rows = element.ids();
    let refs: Vec<&ElemRef> = rows.iter().map(|&id| elems.get(id)).collect();
    let chain = resolve_chain(cache, elems, css, resolve_ctx, root_default, &rows, &refs);
    paper_boxes::paper_box(
        &chain,
        &refs,
        &rows,
        element.len().checked_sub(1)?,
        empty,
        vertical,
    )
    .map(|mark| paper_boxes::box_segment(chapter, mark))
}

/// ページの寸法から決まる、行の長さと送り。
fn line_extent(geometry: PageGeometry, pitch: f32, vertical: bool) -> LineExtent {
    LineExtent {
        pitch,
        length: if vertical {
            geometry.content_height()
        } else {
            geometry.content_width()
        },
        cross: if vertical {
            geometry.content_width()
        } else {
            geometry.content_height()
        },
    }
}

/// [`block_items`] が読む値と、書き足す物。
struct InlineStage<'a, 's, 'c, 'f> {
    site: BlockSite<'a>,
    block_node: u32,
    chapter: usize,
    page_vertical: bool,
    vertical: bool,
    in_row: bool,
    /// 塊として流す表の中。
    flowed: bool,
    marker_items: usize,
    first_letter_style: &'a Option<ComputedStyle>,
    container_tag: &'a Option<Box<ContainerTag>>,
    out_of_flow: &'a dyn Fn() -> Option<Box<OutOfFlow>>,
    has_before: bool,
    has_after: bool,
    has_warichu: bool,
    book: &'a Book,
    elems: &'a ElemTable,
    css: &'a StyleSheet,
    resolve_ctx: &'a ResolveContext<'a>,
    root_default: &'a Arc<ComputedStyle>,
    font_aliases: &'a FontTable,
    settings: &'a LayoutSettings,
    run: LayoutRun<'a>,
    run_shared: &'a RunShared,
    line: LineExtent,
    /// `%` の大きさの基準になる、包む箱の内容の行方向の長さ。
    content_length: Option<f32>,
    geometry: PageGeometry,
    shaper: &'a mut Shaper<'s>,
    image_cache: &'a mut ImageCache<'c>,
    svg_fonts: &'a mut SvgFontCache,
    style_cache: &'a mut StyleCache,
    counters: &'a mut HashMap<String, Vec<i64>>,
    quotes_open: &'a mut usize,
    items: &'a mut Vec<Item>,
    segments: &'a mut Vec<Segment>,
    word_runs: &'a mut Vec<word_runs::WordRun>,
    flush: &'a mut BlockFlush<'f>,
    graphemes: &'a Option<graphemes::DisplayGraphemes>,
    #[cfg(feature = "complex-scripts")]
    dictionary_words: &'a Option<complex::DisplayWords>,
    writing_override: Option<bool>,
    tall_images: &'a std::cell::Cell<bool>,
    indent: f32,
    /// 直前のセルの指定と、それを作ったスタイルと結合の数。
    cell_spec: &'a mut Option<Arc<CellSpec>>,
    cell_style: &'a mut Option<(Arc<ComputedStyle>, (usize, usize))>,
}

/// ブロックの行内（生成した内容を含む）を項目にする。途中で区間を切る物があれば、そこまでを
/// 書き出す。返すのは行内の箱。
fn block_items(cx: InlineStage<'_, '_, '_, '_>) -> Vec<InlineBox> {
    let InlineStage {
        site,
        block_node,
        chapter,
        page_vertical,
        vertical,
        in_row,
        flowed,
        marker_items,
        first_letter_style,
        container_tag,
        out_of_flow,
        has_before,
        has_after,
        has_warichu,
        book,
        elems,
        css,
        resolve_ctx,
        root_default,
        font_aliases,
        settings,
        run,
        run_shared,
        line,
        content_length,
        geometry,
        shaper,
        image_cache,
        svg_fonts,
        style_cache,
        counters,
        quotes_open,
        items,
        segments,
        word_runs,
        flush,
        graphemes,
        #[cfg(feature = "complex-scripts")]
        dictionary_words,
        writing_override,
        tall_images,
        indent,
        cell_spec,
        cell_style,
    } = cx;
    let BlockSite {
        block,
        block_refs,
        css_refs,
        block_style,
        ..
    } = site;
    let block_len = block_refs.len();
    // 前の段落の字を、この段落の生成した内容の前後の字にしない。
    shaper.block_chars.clear();
    let seam = seams::Seam { vertical, elems };
    let mut tail = None;
    // このブロックの中の行内の要素が作る counter は、ブロックの終わりで下ろす。
    let block_counters = counter_depths(counters, &None);
    let mut before_carry = None;
    // ::before generated content.
    if has_before {
        if let Some(before) =
            css.resolve_pseudo_with_parent(css_refs, block_style, resolve_ctx, "before")
        {
            let from = items.len();
            let mut generator = Generator {
                book,
                css,
                settings,
                font_aliases,
                vertical,
                line,
                shaper,
                image_cache,
            };
            before_carry = generator.push(
                &before,
                elems.get(block.elem),
                counters,
                Quotes {
                    open: &mut *quotes_open,
                    q: 0,
                },
                None,
                0,
                &mut *items,
            );
            generator.join(
                &seam,
                &mut tail,
                &mut *items,
                from,
                block.elem,
                &before,
                &mut |_| false,
            );
        }
    }
    // `content` on the element itself replaces its children.
    let content_replacement = block_style.content.as_ref().and_then(|content| {
        if replaces_children(content) {
            Some(generated_content(
                content,
                Some(elems.get(block.elem)),
                counters,
                css,
                block_style,
                Quotes {
                    open: &mut *quotes_open,
                    q: 0,
                },
                None,
            ))
        } else {
            None
        }
    });
    let mut first_letter_done = false;
    // 開いている行内の要素（外から内へ）と、そのスタイル。`::before`・`::after` を出入りで出す。
    let mut open: Vec<OpenInline> = Vec::new();
    let mut generated_end = block_start_of(block);
    // ここまでの字形は段落の印と前の生成した字で、段落の最初の字の位置にあって字を持たない。
    let block_start = block_start_of(block);
    place_without_chars(&mut *items, block_start);
    if let Some(text) = &content_replacement {
        if !text.is_empty() {
            let mut run = RunStyle::from_computed(block_style, settings, font_aliases);
            run.share_line_height(block_style, block_style);
            let from = items.len();
            if vertical {
                push_vertical_text(shaper, text, block_style.font_size, &run, 0, &mut *items);
            } else {
                push_horizontal_text(shaper, text, block_style.font_size, &run, 0, &mut *items);
            }
            // 置き換えた内容は本文の字ではない。位置は段落の最初の字。
            place_without_chars(&mut items[from..], block_start);
        }
    }
    // 空白の処理を、同じブロックの前の本文から引き継ぐ（行の初めは空白を消す）。
    let mut ws_carry = before_carry.unwrap_or(whitespace::Carry::LINE_START);
    // 1 つのブロックが作る項目の数にも、表示項目の上限と同じ値を置く（組版の呼び出し全体の
    // 上限は、ブロックの間でしか調べないので、1 つの段落の中では効かない）。
    // 上限がごく小さくても、字下げのような字でない項目の後ろに最初の字が作れる数は残す。
    // 残った分は、組み終えた後の `keep_within_ceilings` が落とす。
    let block_item_limit = run.shared.limits.items.max(16);
    // 文字のある段落の中の小さい画像は、行の中に置く。
    let block_has_text = block.inlines.iter().any(|i| match i {
        Inline::Text { text, .. } => !text.trim().is_empty(),
        Inline::Ruby { .. } | Inline::Math { .. } => true,
        _ => false,
    });
    // 欧文の中の省略記号とダッシュは、書式の区切りをまたいで前後の字を見る。
    let marks = vertical
        && block.inlines.iter().any(|i| match i {
            Inline::Text { text, .. } => has_mark_to_place(text),
            _ => false,
        });
    if marks {
        body_chars(&block.inlines, &mut shaper.block_chars);
    }
    // 次の字は、画面に出る行内から探す。整形済みの行内の空白と改行は、まとめない字。
    let next_chars = next_hints(&block.inlines, |inline| {
        #[cfg(test)]
        NEXT_VISITED.with(|c| c.set(c.get() + 1));
        let (Inline::Text { ctx, .. }
        | Inline::Ruby { ctx, .. }
        | Inline::Math { ctx, .. }
        | Inline::Image { ctx, .. }
        | Inline::Svg { ctx, .. }
        | Inline::CellEnd { ctx, .. }) = inline
        else {
            return Look::Normal;
        };
        let style = resolve_cached(
            &mut *style_cache,
            elems,
            css,
            resolve_ctx,
            root_default,
            ctx.elem,
        );
        if style.display_none
            || style.content_hidden
            || (style.visibility_hidden && style.visibility_collapse)
        {
            Look::Hidden
        } else if matches!(inline, Inline::Text { .. } | Inline::Ruby { .. })
            && matches!(
                style.white_space,
                crate::css::WhiteSpace::Pre
                    | crate::css::WhiteSpace::PreWrap
                    | crate::css::WhiteSpace::PreLine
            )
        {
            Look::Preserved
        } else {
            Look::Normal
        }
    });
    // 開いている割注（要素と、その中身の始まりの項目の番号）。
    let mut open_warichu: Option<warichu::Open> = None;
    // 1 つの項目にまとめた分（割注と式の字形）の数。1 ブロックの項目の上限には、中身の数で数える。
    let mut folded = 0;
    let mut inline_boxes: Vec<InlineBox> = Vec::new();
    let mut in_box: Option<usize> = None;
    // 要素から箱を引く表と、組み立て中でない並びが持つ項目の数。
    let mut box_of_row: HashMap<ElemId, usize> = HashMap::new();
    let mut parked = 0usize;
    // 直前に調べた行内の要素と、それが入る箱。
    let mut last_box: Option<(ElemId, Option<usize>)> = None;
    let block_vertical = vertical;
    for (inline_index, (inline, range)) in block.inline_ranges().enumerate() {
        if content_replacement.is_some() {
            break;
        }
        if run.shared.cancelled() {
            break;
        }
        let element = if has_warichu {
            warichu::element_of(elems, inline)
        } else {
            None
        };
        if items.len() + folded + parked >= block_item_limit {
            run.state
                .note_cut(LayoutCeiling::BlockItems(run.shared.limits.items));
            break;
        }
        // この行内の要素が入る箱。
        let mut box_target = in_box;
        if run_shared.paper {
            // 改行は `<br>` を囲む要素の中にある。
            let at = match inline.context() {
                Some(ctx) => Some(ctx.elem),
                None => elems.parent(inline.elem()),
            };
            let target = match (at, last_box) {
                (None, _) => None,
                (Some(at), Some((elem, found))) if elem == at => found,
                (Some(at), _) => {
                    let found = (|| {
                        let chain = elems.chain(at);
                        let rows = chain.ids();
                        if rows.len() <= block_len {
                            return None;
                        }
                        let refs: Vec<&ElemRef> = rows.iter().map(|&id| elems.get(id)).collect();
                        let styles = resolve_chain(
                            &mut *style_cache,
                            elems,
                            css,
                            resolve_ctx,
                            root_default,
                            &rows,
                            &refs,
                        );
                        let k = styles.iter().rposition(|(_, st)| {
                            matches!(st.position, Position::Absolute | Position::Fixed)
                        })?;
                        // ブロック自身の指定と、位置指定の画像そのものは、別の所で扱う。
                        let image = matches!(inline, Inline::Image { .. } | Inline::Svg { .. });
                        if k < block_len || (image && k + 1 == styles.len()) {
                            return None;
                        }
                        if let Some(&at) = box_of_row.get(&rows[k]) {
                            return Some(at);
                        }
                        let ancestors = containing_ancestors(&styles, &refs, &rows, k, true)?;
                        box_of_row.insert(rows[k], inline_boxes.len());
                        let own = match styles[k].1.writing_mode {
                            Some(ElementWritingMode::Other) | None => vertical,
                            Some(mode) => mode.is_vertical(),
                        };
                        inline_boxes.push(InlineBox {
                            row: rows[k],
                            style: std::sync::Arc::clone(&styles[k].1),
                            ancestors,
                            stack: stack_of(&styles, &rows, &refs, k),
                            vertical: own,
                            writing_override: (own != page_vertical).then_some(own),
                            items: Vec::new(),
                            segments: Vec::new(),
                            carry: whitespace::Carry::LINE_START,
                        });
                        Some(inline_boxes.len() - 1)
                    })();
                    last_box = Some((at, found));
                    found
                }
            };
            box_target = target;
        }
        let mut vertical = in_box.map_or(block_vertical, |at| inline_boxes[at].vertical);
        if box_target == in_box {
            ws_carry_update(&mut ws_carry, inline);
        }
        // `<hr>`: 前までの本文を 1 つの区間にして、罫線だけの区間を足す。
        // 閉じる要素の `::after` は元の並びに入れるので、並びを入れ替えるのは閉じた後。
        macro_rules! enter_box {
            () => {
                if box_target != in_box {
                    parked += items.len();
                    if let Some(at) = in_box {
                        inline_boxes[at].swap(&mut *items, &mut *segments, &mut ws_carry);
                    }
                    if let Some(at) = box_target {
                        inline_boxes[at].swap(&mut *items, &mut *segments, &mut ws_carry);
                    }
                    parked = parked.saturating_sub(items.len());
                    in_box = box_target;
                    flush.detached = in_box.is_some();
                    tail = None;
                    vertical = in_box.map_or(block_vertical, |at| inline_boxes[at].vertical);
                }
            };
        }
        if crate::html::is_rule_mark(elems, inline) {
            enter_box!();
            ws_carry = whitespace::Carry::LINE_START;
            if let Inline::Text { ctx, .. } = inline {
                let rule_style = resolve_cached(
                    &mut *style_cache,
                    elems,
                    css,
                    resolve_ctx,
                    root_default,
                    ctx.elem,
                );
                if !(rule_style.display_none || rule_style.visibility_hidden) {
                    flush.flush(
                        &mut *segments,
                        &mut *items,
                        shaper,
                        &mut *word_runs,
                        vertical,
                    );
                    items.extend(rule_item(&rule_style, settings, font_aliases, vertical));
                    items.push(Item::Break(NO_BREAK_OFFSET));
                    flush.flush(
                        &mut *segments,
                        &mut *items,
                        shaper,
                        &mut *word_runs,
                        vertical,
                    );
                }
            }
            continue;
        }
        macro_rules! generator {
            () => {
                Generator {
                    book,
                    css,
                    settings,
                    font_aliases,
                    vertical,
                    line,
                    shaper: &mut *shaper,
                    image_cache: &mut *image_cache,
                }
            };
        }
        macro_rules! around {
            ($at:expr) => {
                Around {
                    elems,
                    resolve_ctx,
                    counters: &mut *counters,
                    quotes_open: &mut *quotes_open,
                    ws_carry: &mut ws_carry,
                    warichu: &open_warichu,
                    at: $at,
                    items: &mut *items,
                    seam: &seam,
                    tail: &mut tail,
                    edge: &mut |id| {
                        let style = resolve_cached(
                            &mut *style_cache,
                            elems,
                            css,
                            resolve_ctx,
                            &root_default,
                            id,
                        );
                        seams::has_inline_edge(&style, vertical)
                    },
                }
            };
        }
        // 割注の要素とその中の要素の生成した内容は、割注の中に入れる。割注の外の要素を閉じる
        // 前には割注をまとめ、割注の要素は、その `::before` の前で開く。
        macro_rules! close_inline {
            ($closed:expr, $at:expr) => {{
                let closed = $closed;
                let outside = open_warichu
                    .as_ref()
                    .is_some_and(|w| !elems.chain(closed.id).ids().contains(&w.element));
                if outside {
                    if let Some(open) = open_warichu.take() {
                        folded += open.close(&mut *items, &mut *word_runs);
                        tail = None;
                    }
                }
                closed.after(&mut generator!(), &mut around!($at));
            }};
        }
        macro_rules! open_warichu_for {
            ($element:expr) => {{
                let mut style_of = |id| {
                    resolve_cached(
                        &mut *style_cache,
                        elems,
                        css,
                        resolve_ctx,
                        &root_default,
                        id,
                    )
                };
                tail = None;
                open_warichu = Some(warichu::Open::new(
                    elems,
                    $element,
                    items.len(),
                    &mut style_of,
                ));
            }};
        }
        let leaf = (has_before || has_after)
            .then(|| generated_leaf(elems, inline))
            .flatten();
        let ids = leaf.map_or_else(Vec::new, |leaf| elems.chain(leaf).ids());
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
                close_inline!(closed, generated_end);
            }
        }
        if open_warichu.as_ref().map(|w| w.element) != element {
            if let Some(open) = open_warichu.take() {
                folded += open.close(&mut *items, &mut *word_runs);
                // まとめた割注の中の字は、外の字と詰めない。
                tail = None;
            }
        }
        if box_target != in_box {
            enter_box!();
            ws_carry_update(&mut ws_carry, inline);
        }
        // これから開く要素の中に割注の要素があれば、外の要素の `::before` の後で開く。
        let mut pending = element.filter(|_| open_warichu.is_none());
        if leaf.is_some() {
            for &id in &inner[common..] {
                let style =
                    resolve_cached(&mut *style_cache, elems, css, resolve_ctx, root_default, id);
                if pending == Some(id) {
                    pending = None;
                    open_warichu_for!(id);
                }
                let hidden = open.last().is_some_and(|o| o.hidden) || style.display_none;
                let outer = open.last().map_or(&block_counters, |o| &o.counters);
                if !hidden {
                    apply_inline_counters(&style, &mut *counters, outer);
                }
                let linked = elems
                    .chain(id)
                    .ids()
                    .iter()
                    .any(|&e| elems.get(e).tag == "a");
                let mut opened = OpenInline {
                    id,
                    style,
                    hidden,
                    link: linked.then(|| inline_link(inline)).flatten(),
                    counters: outer.clone(),
                };
                if has_before {
                    opened.before(&mut generator!(), &mut around!(inline.char_offset()));
                } else {
                    opened.counters = counter_depths(counters, &opened.counters);
                }
                open.push(opened);
            }
            // セルの終わりの前に、セル自身の `::after` まで出す。
            if matches!(inline, Inline::CellEnd { .. }) {
                while let Some(closed) = open.pop() {
                    close_inline!(closed, range.end().get());
                }
            }
            generated_end = range.end().get();
        }
        if let Some(element) = pending {
            open_warichu_for!(element);
        }
        // 隠した要素の字でないものも組まない（字は下の腕で見る）。
        if let Inline::Ruby { ctx, .. }
        | Inline::Math { ctx, .. }
        | Inline::Image { ctx, .. }
        | Inline::Svg { ctx, .. }
        | Inline::CellEnd { ctx, .. } = inline
        {
            let style = resolve_cached(
                &mut *style_cache,
                elems,
                css,
                resolve_ctx,
                root_default,
                ctx.elem,
            );
            // 画像などの置換要素は、`display: contents` でも出ない。
            // 中身を飛ばすセルは、区切りだけを残して列の場所を保つ。
            if style.display_none
                || (style.content_hidden && !matches!(inline, Inline::CellEnd { .. }))
                || (style.display == Display::Contents
                    && matches!(inline, Inline::Image { .. } | Inline::Svg { .. }))
            {
                continue;
            }
        }
        ws_carry_update(&mut ws_carry, inline);
        match inline {
            Inline::Text {
                text,
                ctx,
                plain,
                char_offset,
            } => {
                let before = PlainBefore::new(plain, text);
                // 項目は 1 文字に 1 つ以上できるので、残りの項目の数より長い本文は、
                // その長さ（バイト）で切る。
                let room = block_item_limit.saturating_sub(items.len() + folded + parked);
                let keep = text.floor_char_boundary(room);
                if keep < text.len() {
                    run.state
                        .note_cut(LayoutCeiling::BlockItems(run.shared.limits.items));
                }
                let text = &text[..keep];
                let style = resolve_cached(
                    &mut *style_cache,
                    elems,
                    css,
                    resolve_ctx,
                    root_default,
                    ctx.elem,
                );
                if style.display_none
                    || style.content_hidden
                    || (style.visibility_hidden && style.visibility_collapse)
                {
                    continue;
                }
                let style = warichu::scaled(&open_warichu, style);
                let ctx_node = style_cache.node_of(ctx.elem);
                let mut run = RunStyle::from_computed(&style, settings, font_aliases);
                run.share_line_height(&style, block_style);
                let own_box = in_box.map(|at| &inline_boxes[at]);
                // 紙の版面の字は、自分を囲む箱と同じ指定なら値を持たない。
                if let Some(own) = own_box.filter(|_| run_shared.paper) {
                    run.share_line_height(&style, &own.style);
                }
                // セルの背景は表が塗るので、セルの字の後ろにも塗らない。
                if ctx_node == block_node
                    || own_box.is_some_and(|b| b.row == ctx.elem)
                    || (in_row && tag_role(&elems.get(ctx.elem).tag) == Some(TableRole::Cell))
                {
                    // Block background paints as a box; the
                    // inline run must not paint it again
                    // behind each glyph.
                    run.paint.background = None;
                }
                // 見えない字は押せないようにする。
                run.paint.link = ctx
                    .link
                    .as_ref()
                    .filter(|_| !style.visibility_hidden)
                    .cloned();
                // 本に `q::before`・`q::after` の内容があれば、読み取りが置いた「」は重ねない。
                if (has_before || has_after)
                    && q_mark_is_replaced(css, elems, ctx.elem, text, &style, resolve_ctx)
                {
                    continue;
                }
                let substituted = q_quote_by_depth(elems, ctx.elem, text, &style);
                let text = substituted.as_deref().unwrap_or(text);
                let pre = matches!(
                    style.white_space,
                    crate::css::WhiteSpace::Pre | crate::css::WhiteSpace::PreWrap
                );
                let tab_width = (style.tab_size.round() as usize).clamp(1, 32);
                let next_hint = next_chars[inline_index];
                // 改行・タブ・続いた空白は CSS Text 3 の決まりで処理する。
                // 字の位置は、本文の字の印（[`PlainBefore`]）から引く。
                let ws_runs: Vec<whitespace::Run> = if pre {
                    let mut raw = String::with_capacity(text.len());
                    // 組む字が、行内の何字目から来たか。
                    let mut raws = Vec::with_capacity(text.len());
                    for (index, c) in text.chars().enumerate() {
                        raw.push(if c == '\t' { ' ' } else { c });
                        raws.push(index);
                    }
                    if !raw.is_empty() {
                        ws_carry = whitespace::Carry {
                            at_space: false,
                            prev: raw.chars().last(),
                            broke: false,
                        };
                    }
                    vec![whitespace::Run::from_raws(raw, &raws)]
                } else {
                    let mode = if style.white_space == crate::css::WhiteSpace::PreLine {
                        whitespace::Mode::PreLine
                    } else {
                        whitespace::Mode::Collapse
                    };
                    whitespace::process(text, mode, tab_width, &mut ws_carry, next_hint)
                };
                // `pre` 系では本文の改行を行の区切りにする。改行は本文の字に数えない。
                let keeps_newlines = matches!(
                    style.white_space,
                    crate::css::WhiteSpace::Pre
                        | crate::css::WhiteSpace::PreWrap
                        | crate::css::WhiteSpace::PreLine
                );
                let ws_runs = if keeps_newlines {
                    split_runs_at_newlines(ws_runs)
                } else {
                    ws_runs
                };
                let inline_from = items.len();
                shaper.keep_blanks = pre;
                for ws_run in ws_runs {
                    if run_shared.cancelled() {
                        break;
                    }
                    if keeps_newlines && ws_run.text == "\n" {
                        // 本文の字に数える改行はその位置を、数えない改行は次の字の位置に印を付けて渡す。
                        let at = *char_offset + before.at(ws_run.offset) as usize;
                        let uncounted = !before.is_counted(ws_run.offset);
                        // 位置が範囲に入らない（章が 20 億字を超える）改行は、ブロックの境と
                        // 区別せず、字下げを段落の頭から数え直す。`br` も同じ。
                        items.push(Item::Break(
                            u32::try_from(at)
                                .ok()
                                .filter(|&at| at < UNCOUNTED_BREAK)
                                .map_or(NO_BREAK_OFFSET, |at| {
                                    if uncounted {
                                        at | UNCOUNTED_BREAK
                                    } else {
                                        at
                                    }
                                }),
                        ));
                        continue;
                    }
                    let raw: std::borrow::Cow<'_, str> =
                        if style.white_space == crate::css::WhiteSpace::Nowrap {
                            ws_run.text.replace(' ', "\u{00a0}").into()
                        } else {
                            ws_run.text.as_str().into()
                        };
                    let char_offset = &(*char_offset + before.at(ws_run.offset) as usize);
                    let items_before = items.len();
                    // 約物の詰めを掛ける境。頭の 1 字の指定が分かれると、その後ろへ進める。
                    let mut join_from = items_before;
                    let t = apply_text_transform(&raw, &style);
                    // 組む文字列の番号が本文の位置とずれるときの、各字の出どころ。
                    let changes_length =
                        style.small_caps || style.text_transform != crate::css::TextTransform::None;
                    let flags = (changes_length || before.0.is_some() || !ws_run.is_contiguous())
                        .then(|| {
                            let flags = before.positions(ws_run.raws());
                            if changes_length {
                                expand_flags(&flags, transformed_char_counts(&raw, &style))
                            } else {
                                flags
                            }
                        });
                    if marks {
                        shaper.plain = flags
                            .as_ref()
                            .map(|flags| PlainPositions::new(*char_offset, flags));
                    }
                    // 小型大文字を大文字で組んだか（割注などの先に決まる組み方は、そのまま組む）。
                    let mut upper_cased = false;
                    #[allow(clippy::unnecessary_unwrap)]
                    if !first_letter_done
                        && first_letter_style.is_some()
                        && t.chars().next().is_some_and(|c| !c.is_whitespace())
                    {
                        let fl = first_letter_style.as_ref().expect("checked");
                        first_letter_done = true;
                        let mut fl_run = RunStyle::from_computed(fl, settings, font_aliases);
                        fl_run.share_line_height(fl, block_style);
                        let first: String = t.chars().take(1).collect();
                        let rest: String = t.chars().skip(1).collect();
                        if vertical {
                            push_vertical_text(
                                shaper,
                                &first,
                                fl.font_size,
                                &fl_run,
                                *char_offset,
                                &mut *items,
                            );
                            seam.join(
                                &mut tail,
                                shaper,
                                &mut *items,
                                join_from,
                                ctx.elem,
                                seams::Trim::of(&fl_run, vertical),
                                false,
                                |id| {
                                    let style = resolve_cached(
                                        &mut *style_cache,
                                        elems,
                                        css,
                                        resolve_ctx,
                                        root_default,
                                        id,
                                    );
                                    seams::has_inline_edge(&style, vertical)
                                },
                            );
                            join_from = items.len();
                            push_vertical_text(
                                shaper,
                                &rest,
                                style.font_size,
                                &run,
                                *char_offset + 1,
                                &mut *items,
                            );
                        } else {
                            push_horizontal_text(
                                shaper,
                                &first,
                                fl.font_size,
                                &fl_run,
                                *char_offset,
                                &mut *items,
                            );
                            seam.join(
                                &mut tail,
                                shaper,
                                &mut *items,
                                join_from,
                                ctx.elem,
                                seams::Trim::of(&fl_run, vertical),
                                false,
                                |id| {
                                    let style = resolve_cached(
                                        &mut *style_cache,
                                        elems,
                                        css,
                                        resolve_ctx,
                                        root_default,
                                        id,
                                    );
                                    seams::has_inline_edge(&style, vertical)
                                },
                            );
                            join_from = items.len();
                            push_horizontal_text(
                                shaper,
                                &rest,
                                style.font_size,
                                &run,
                                *char_offset + 1,
                                &mut *items,
                            );
                        }
                    } else if vertical
                        && style.text_combine_upright
                        && tcy_applies(&t, style.text_combine_max_digits)
                    {
                        items.push(shaper.shape_tcy(&t, style.font_size, &run, *char_offset));
                    } else if style.orthogonal(vertical, resolve_ctx).is_some() {
                        // Inline writing-mode switch.
                        if vertical {
                            // Horizontal span in vertical text:
                            // sideways run.
                            items.push(Item::Sideways(
                                shaper.shape(&t, style.font_size, false, &run, *char_offset),
                                None,
                            ));
                        } else {
                            items.push(Item::VerticalRun(shaper.shape(
                                &t,
                                style.font_size,
                                true,
                                &run,
                                *char_offset,
                            )));
                        }
                    } else if style.small_caps {
                        upper_cased = true;
                        // 大文字にすると字が増えることがあるので、この道では直し方も広げる。
                        if let (true, Some(flags)) = (marks, flags.as_ref()) {
                            let counts = t.chars().map(|c| c.to_uppercase().count());
                            let flags = expand_flags(flags, counts);
                            shaper.plain = Some(PlainPositions::new(*char_offset, &flags));
                        }
                        // Small capitals: originally-lowercase
                        // letters become capitals at 80% size
                        // (all-small-caps also shrinks capitals).
                        let mut offset = *char_offset;
                        let mut run_text = String::new();
                        let mut run_small: Option<bool> = None;
                        let flush = |shaper: &mut Shaper,
                                     text: &mut String,
                                     small: bool,
                                     offset: usize,
                                     items: &mut Vec<Item>| {
                            if text.is_empty() {
                                return;
                            }
                            let size = if small {
                                style.font_size * 0.8
                            } else {
                                style.font_size
                            };
                            let upper = text.to_uppercase();
                            if vertical {
                                push_vertical_text(shaper, &upper, size, &run, offset, items);
                            } else {
                                push_horizontal_text(shaper, &upper, size, &run, offset, items);
                            }
                            text.clear();
                        };
                        for c in t.chars() {
                            let small =
                                c.is_lowercase() || (style.all_small_caps && c.is_uppercase());
                            if run_small == Some(small) {
                                run_text.push(c);
                            } else {
                                if let Some(prev) = run_small {
                                    // 大文字にすると字が増えることがある（ß は SS）。
                                    let len = run_text.to_uppercase().chars().count();
                                    flush(shaper, &mut run_text, prev, offset, &mut *items);
                                    offset += len;
                                }
                                run_small = Some(small);
                                run_text.push(c);
                            }
                        }
                        if let Some(prev) = run_small {
                            flush(shaper, &mut run_text, prev, offset, &mut *items);
                        }
                    } else if vertical {
                        push_vertical_text(
                            shaper,
                            &t,
                            style.font_size,
                            &run,
                            *char_offset,
                            &mut *items,
                        );
                    } else {
                        push_horizontal_text(
                            shaper,
                            &t,
                            style.font_size,
                            &run,
                            *char_offset,
                            &mut *items,
                        );
                    }
                    #[cfg(feature = "complex-scripts")]
                    if let Some(words) = &dictionary_words {
                        let raws: Vec<usize> = ws_run.raws().collect();
                        words.mark(
                            &mut items[items_before..],
                            inline_index,
                            &raws,
                            *char_offset,
                        );
                    }
                    if let Some(graphemes) = &graphemes {
                        let raws: Vec<usize> = ws_run.raws().collect();
                        graphemes.mark(
                            &mut items[items_before..],
                            inline_index,
                            &raws,
                            *char_offset,
                        );
                    }
                    // 組んだ文字列の番号で付いた位置を、本文の位置へ直す。
                    shaper.plain = None;
                    if let Some(mut flags) = flags {
                        if upper_cased {
                            flags =
                                expand_flags(&flags, t.chars().map(|c| c.to_uppercase().count()));
                        }
                        to_plain_positions(&mut items[items_before..], *char_offset, &flags);
                    }
                    seam.join(
                        &mut tail,
                        shaper,
                        &mut *items,
                        join_from,
                        ctx.elem,
                        seams::Trim::of(&run, vertical),
                        false,
                        |id| {
                            let style = resolve_cached(
                                &mut *style_cache,
                                elems,
                                css,
                                resolve_ctx,
                                root_default,
                                id,
                            );
                            seams::has_inline_edge(&style, vertical)
                        },
                    );
                    // 語が項目をまたぐときに辞書を引き直せるように、本文の字を覚える。
                    let word_lang = run.shape.word_lang.or(shaper.word_lang());
                    if word_lang.is_some_and(|lang| {
                        shaper.dictionaries().of(lang).is_some()
                            && (lang != hyphenate::WordLang::CJK
                                || raw.bytes().any(|b| b.is_ascii_graphic()))
                    }) {
                        let chars = if before.0.is_some() || !ws_run.is_contiguous() {
                            plain_chars(&raw, &before.positions(ws_run.raws()))
                        } else {
                            raw.chars().collect()
                        };
                        let mut entry = word_runs::WordRun {
                            items: items_before..items.len(),
                            base: *char_offset,
                            chars,
                            style: run.clone(),
                            lazy: None,
                        };
                        if vertical {
                            entry.lazy = word_runs::mark(
                                shaper,
                                &mut items[items_before..],
                                &entry,
                                raw.contains('\u{ad}'),
                            );
                        }
                        word_runs.push(entry);
                    }
                }
                keep_within(&mut items[inline_from..], *char_offset, range.end().get());
                shaper.keep_blanks = false;
                if pre {
                    keep_spaces(&mut items[inline_from..], text, style.tab_size);
                }
            }
            Inline::Ruby {
                base,
                rt,
                ctx,
                runs: ruby_runs,
                plain,
                char_offset,
            } => {
                let before = PlainBefore::new(plain, base);
                let style = resolve_cached(
                    &mut *style_cache,
                    elems,
                    css,
                    resolve_ctx,
                    root_default,
                    ctx.elem,
                );
                let style = style_cache.in_warichu(&open_warichu, style);
                let mut run = style_cache.look(&style, block_style, settings, font_aliases);
                // 見えない字は押せないようにする。
                run.paint.link = ctx
                    .link
                    .as_ref()
                    .filter(|_| !style.visibility_hidden)
                    .cloned();
                // 読みの大きさは `rt` の指定に、読み手の読みの大きさを掛ける（既定の指定は
                // 親の半分）。
                let reading_scale = settings.ruby_scale / 0.5;
                let mut rt_glyphs = Vec::new();
                // 読みを置く側は、読みの指定で決める（継承するので、`ruby` に書いた指定も届く）。
                let mut under = None;
                let mut merge = None;
                // `ruby-align` の値の切り替わり。読みは字の番号、親の字は `br` も数える字の番号。
                // 親の字は `ruby` の値、読みは最初の読みの値から始め、変わる所だけを控える（ほとんどの
                // ルビでは何も確保しない）。
                let mut first_reading_align = None;
                let mut reading_aligns: Vec<(usize, RubyAlign)> = Vec::new();
                let mut base_aligns: Vec<(usize, RubyAlign)> = Vec::new();
                if settings.ruby_visible {
                    // 読みの全部が 1 つの要素の中にある形は、区切りを持たず要素だけを持つ。
                    let only;
                    let reading = ruby_runs.reading();
                    let rt_runs = match reading {
                        Some(elem) => {
                            only = [crate::html::BaseRun {
                                start: 0,
                                ctx: crate::html::InlineContext { elem, link: None },
                            }];
                            &only[..]
                        }
                        None => ruby_runs.rt(),
                    };
                    if rt_runs.is_empty() {
                        rt_glyphs = shaper.shape(
                            rt,
                            style.font_size * settings.ruby_scale,
                            vertical,
                            &run,
                            *char_offset,
                        );
                    }
                    let mut from = 0;
                    // 区切りの始まりは増える順なので、読みの字は 1 回だけたどる。
                    let mut chars = rt.char_indices();
                    let mut passed = 0;
                    let mut read = 0;
                    for (i, rt_run) in rt_runs.iter().enumerate() {
                        let to = rt_runs.get(i + 1).map_or(rt.len(), |next| {
                            let byte = chars.nth(next.start - passed).map(|c| c.0);
                            passed = next.start + 1;
                            byte.unwrap_or(rt.len())
                        });
                        let text = &rt[from..to];
                        from = to;
                        // 字形は読みの中の字の番号を持つ（組の境と、要素の足す字を置く所に使う）。
                        let read_from = read;
                        let at = *char_offset + read;
                        if rt_runs.len() > 1 {
                            read += text.chars().count();
                        }
                        let own = resolve_in_ruby(
                            &mut *style_cache,
                            elems,
                            css,
                            resolve_ctx,
                            root_default,
                            rt_run.ctx.elem,
                            ctx.elem,
                            style.opacity,
                        );
                        if own.display_none {
                            continue;
                        }
                        under.get_or_insert(own.ruby_under);
                        merge.get_or_insert(own.ruby_merge);
                        let first = *first_reading_align.get_or_insert(own.ruby_align);
                        if own.ruby_align != reading_aligns.last().map_or(first, |c| c.1) {
                            reading_aligns.push((read_from, own.ruby_align));
                        }
                        let own = style_cache.in_warichu(&open_warichu, own);
                        let mut look = style_cache.look(&own, &own, settings, font_aliases);
                        // 読みの中だけのリンクは、読みの字に付ける。ほかはルビのリンク。
                        look.paint.link = if reading.is_some() || rt_run.ctx.link == ctx.link {
                            run.paint.link.clone()
                        } else {
                            rt_run
                                .ctx
                                .link
                                .as_ref()
                                .filter(|_| !own.visibility_hidden)
                                .cloned()
                        };
                        rt_glyphs.append(&mut shaper.shape(
                            text,
                            own.font_size * reading_scale,
                            vertical,
                            &look,
                            at,
                        ));
                    }
                }
                // 親の字の空白と改行は、本文と同じ決まりでまとめる。整形済みはそのまま組む。
                // 親の字の中の `<br>` の番号を、行を改める物と `display: none` の物に分ける。
                let (mut shown_breaks, mut hidden_breaks) = (Vec::new(), Vec::new());
                for &(at, elem) in ruby_runs.breaks() {
                    let own = resolve_cached(
                        &mut *style_cache,
                        elems,
                        css,
                        resolve_ctx,
                        root_default,
                        elem,
                    );
                    if own.display_none {
                        hidden_breaks.push(at);
                    } else {
                        shown_breaks.push(at);
                    }
                }
                let runs = if matches!(
                    style.white_space,
                    crate::css::WhiteSpace::Pre
                        | crate::css::WhiteSpace::PreWrap
                        | crate::css::WhiteSpace::PreLine
                ) {
                    ws_carry = whitespace::Carry {
                        at_space: false,
                        prev: base.chars().last(),
                        broke: false,
                    };
                    let raws: Vec<usize> = (0..base.chars().count()).collect();
                    vec![whitespace::Run::from_raws(base.clone(), &raws)]
                } else {
                    process_ruby_base(
                        base,
                        &shown_breaks,
                        &hidden_breaks,
                        &mut ws_carry,
                        next_chars[inline_index],
                    )
                };
                // 親の字の終わりの空白（`<rt>` や `</ruby>` の前の改行と字下げ）は、ルビの箱の外の
                // 本文として後ろに置く。
                let (runs, tail) = if matches!(
                    style.white_space,
                    crate::css::WhiteSpace::Pre
                        | crate::css::WhiteSpace::PreWrap
                        | crate::css::WhiteSpace::PreLine
                ) {
                    (runs, Vec::new())
                } else {
                    split_trailing_spaces(runs)
                };
                // 外に置いた空白の分は、読みが持つ親の字の範囲に入れない。
                let outside = tail
                    .iter()
                    .flat_map(whitespace::Run::raws)
                    .filter(|&raw| before.is_counted(raw))
                    .count();
                // 親の字の途中で要素が変わる所は、要素ごとの指定とリンクで整形する。
                let base_runs = ruby_runs.base();
                let looks: Vec<_> = base_runs
                    .iter()
                    .map(|base_run| {
                        let style = resolve_in_ruby(
                            &mut *style_cache,
                            elems,
                            css,
                            resolve_ctx,
                            root_default,
                            base_run.ctx.elem,
                            ctx.elem,
                            style.opacity,
                        );
                        let style = style_cache.in_warichu(&open_warichu, style);
                        let mut run = style_cache.look(&style, block_style, settings, font_aliases);
                        run.paint.link = base_run
                            .ctx
                            .link
                            .as_ref()
                            .filter(|_| !style.visibility_hidden)
                            .cloned();
                        (style, run)
                    })
                    .collect();
                // 親の字の側の `ruby-align` は、`rb` があればその値、無ければ `ruby` の値。
                for base_run in base_runs {
                    let mut child = base_run.ctx.elem;
                    while let Some(parent) = elems.parent(child).filter(|&p| p != ctx.elem) {
                        child = parent;
                    }
                    let value = if child != ctx.elem && elems.get(child).tag == "rb" {
                        let rb = resolve_in_ruby(
                            &mut *style_cache,
                            elems,
                            css,
                            resolve_ctx,
                            root_default,
                            child,
                            ctx.elem,
                            style.opacity,
                        );
                        rb.ruby_align
                    } else {
                        style.ruby_align
                    };
                    if value != base_aligns.last().map_or(style.ruby_align, |c| c.1) {
                        base_aligns.push((base_run.start, value));
                    }
                }
                // 要素ごとに整形する親の字は、本文と同じく境の約物を詰める。
                // 1 続きだけの親の字は、隣と組む字が無いので、そのまま親の字にする。
                let parts = split_by_base_runs(runs, base_runs);
                let alone = parts.len() == 1;
                let mut base_glyphs: Vec<Glyph> = Vec::new();
                let mut joined = Vec::new();
                let mut base_tail = None;
                let mut done = 0;
                let mut breaks_ahead = ruby_runs.breaks();
                let mut hidden_part = false;
                for (part, look) in parts {
                    let (style, run) = look.map_or((&style, &run), |i| {
                        let (style, run) = &looks[i];
                        (style, run)
                    });
                    // 改行をはさむ 2 字は組にしない。
                    let end = part.offset + part.text.chars().count();
                    while breaks_ahead.first().is_some_and(|b| b.0 < done) {
                        breaks_ahead = &breaks_ahead[1..];
                    }
                    if breaks_ahead.first().is_some_and(|b| b.0 <= part.offset) {
                        base_tail = None;
                    }
                    done = end;
                    if style.display_none {
                        hidden_part = true;
                        continue;
                    }
                    let changes_length = style.text_transform != crate::css::TextTransform::None;
                    let at = *char_offset + before.at(part.offset) as usize;
                    let drawn = apply_text_transform(&part.text, style);
                    let mut glyphs = shaper.shape(&drawn, style.font_size, vertical, run, at);
                    if changes_length || before.0.is_some() || !part.is_contiguous() {
                        let mut flags = before.positions(part.raws());
                        if changes_length {
                            flags =
                                expand_flags(&flags, transformed_char_counts(&part.text, style));
                        }
                        if let Some(place) = plain_placer(at, &flags) {
                            glyphs.iter_mut().for_each(place);
                        };
                    }
                    if alone {
                        base_glyphs = glyphs;
                        continue;
                    }
                    let from = joined.len();
                    joined.extend(glyphs.into_iter().map(Item::Glyph));
                    let elem = look.map_or(ctx.elem, |i| base_runs[i].ctx.elem);
                    seam.join(
                        &mut base_tail,
                        shaper,
                        &mut joined,
                        from,
                        elem,
                        seams::Trim::of(run, vertical),
                        false,
                        |id| {
                            let style = resolve_cached(
                                &mut *style_cache,
                                elems,
                                css,
                                resolve_ctx,
                                root_default,
                                id,
                            );
                            seams::has_inline_edge(&style, vertical)
                        },
                    );
                }
                if !alone {
                    base_glyphs = joined
                        .into_iter()
                        .filter_map(|item| match item {
                            Item::Glyph(g) => Some(g),
                            _ => None,
                        })
                        .collect();
                }
                // 親の字が全部消えたか空白だけが残るルビは、読みも組まない（読み上げと木も
                // 読まない）。
                let reading_dropped =
                    hidden_part && base_glyphs.iter().all(|g| g.ch.is_whitespace());
                if reading_dropped {
                    rt_glyphs.clear();
                }
                // 読みの字のまとまりは、本文と同じ基準で分けない。
                graphemes::mark_reading(&mut rt_glyphs, rt, *char_offset);
                // 整形で 1 まとまりになった読みの字形は、分けない。読みの字の番号はこの後で
                // ルビの範囲に置き換わるので、ここで印を付ける。
                for i in 1..rt_glyphs.len() {
                    if rt_glyphs[i].char_offset == rt_glyphs[i - 1].char_offset {
                        rt_glyphs[i].flags.set_held();
                    }
                }
                let mut shapes = if ruby_runs.pairs().is_empty() {
                    Vec::new()
                } else {
                    // 読みを出さないルビは、分けない。
                    let merge = if rt_glyphs.is_empty() {
                        RubyMerge::Merge
                    } else {
                        merge.unwrap_or(style.ruby_merge)
                    };
                    plan_ruby_pairs(
                        &mut base_glyphs,
                        &mut rt_glyphs,
                        ruby_runs.pairs(),
                        rt,
                        *char_offset,
                        |at| *char_offset + before.at(at) as usize,
                        merge,
                    )
                };
                // 組の読みを 1 つにまとめた読みは、どの `rt` や `rb` のものでもないので、`ruby` の
                // 値で置く。
                let merged = shapes.is_empty() && !ruby_runs.pairs().is_empty();
                // 組ごとの値が無い所の値（親の字の側、読みの側）。
                let start = [
                    style.ruby_align,
                    first_reading_align.unwrap_or(style.ruby_align),
                ];
                let align = if merged {
                    [style.ruby_align; 2]
                } else {
                    let base = base_aligns.first().filter(|c| c.0 == 0);
                    [base.map_or(start[0], |c| c.1), start[1]]
                };
                let mut aligns = if shapes.is_empty() {
                    Vec::new()
                } else {
                    let changes = (&base_aligns[..], &reading_aligns[..]);
                    pair_aligns(ruby_runs.pairs(), rt, changes, start, align)
                };
                let marks = elems.ruby_marks(ctx.elem);
                if (has_before || has_after) && !marks.is_empty() {
                    for (rt_side, glyphs) in [(false, &mut base_glyphs), (true, &mut rt_glyphs)] {
                        if rt_side && (reading_dropped || !settings.ruby_visible) {
                            continue;
                        }
                        let mut generator = Generator {
                            book,
                            css,
                            settings,
                            font_aliases,
                            vertical,
                            line,
                            shaper: &mut *shaper,
                            image_cache: &mut *image_cache,
                        };
                        // 字を足した、親の字の無い組の番号。
                        let mut filled = None;
                        // 印は読む順に並ぶので、字の列を前から 1 回だけ進めて差し込む。
                        let mut rest = std::mem::take(glyphs).into_iter().peekable();
                        for (mark, entering) in ruby_events(marks, rt_side) {
                            let own = resolve_cached(
                                &mut *style_cache,
                                elems,
                                css,
                                resolve_ctx,
                                root_default,
                                mark.elem,
                            );
                            if own.display_none {
                                continue;
                            }
                            if entering {
                                apply_counters(&own, &mut *counters);
                            }
                            let name = if entering { "before" } else { "after" };
                            if !css.has_pseudo(name) {
                                continue;
                            }
                            // 読みの側の要素は、読みの字の大きさを継ぐ。
                            let own = if rt_side {
                                let mut own = (*own).clone();
                                own.font_size *= reading_scale;
                                std::sync::Arc::new(own)
                            } else {
                                own
                            };
                            let refs = elems.chain(mark.elem).refs();
                            let Some(pseudo) =
                                css.resolve_pseudo_with_parent(&refs, &own, resolve_ctx, name)
                            else {
                                continue;
                            };
                            apply_counters(&pseudo, &mut *counters);
                            let pseudo =
                                warichu::scaled(&open_warichu, std::sync::Arc::new(pseudo));
                            // 親の字は本文の位置、読みの字は読みの中の番号で持つ。
                            let inside = if entering { mark.start } else { mark.end };
                            let at = *char_offset
                                + if rt_side {
                                    inside
                                } else {
                                    before.at(inside) as usize
                                };
                            // 親の字の中の要素が足す字は、その位置の字のリンクを持つ。
                            let edge = if entering {
                                mark.start
                            } else {
                                mark.end.saturating_sub(1)
                            };
                            let link = base_runs[..base_runs.partition_point(|r| r.start <= edge)]
                                .last()
                                .filter(|_| !rt_side)
                                .map_or(&ctx.link, |r| &r.ctx.link);
                            let mut added = generator.ruby_glyphs(
                                &pseudo,
                                elems.get(mark.elem),
                                counters,
                                &mut *quotes_open,
                                link.as_ref(),
                                at,
                            );
                            let at = u32::try_from(at).unwrap_or(u32::MAX);
                            while let Some(g) =
                                rest.next_if(|g| g.marks.annotation() || g.char_offset < at)
                            {
                                glyphs.push(g);
                            }
                            let own_pair = (!rt_side && !added.is_empty())
                                .then(|| baseless_pair(ruby_runs.pairs(), &shapes, &mark))
                                .flatten();
                            if let Some((pair, shape)) = own_pair {
                                // 中身の無い `rb` の字は、その `rb` の組の親の字にする。
                                shapes[shape].has_base = true;
                                if own.ruby_align != align[0] || !aligns.is_empty() {
                                    if aligns.is_empty() {
                                        aligns = vec![align; ruby_runs.pairs().len()];
                                    }
                                    aligns[pair][0] = own.ruby_align;
                                }
                                if filled.replace(pair) != Some(pair) {
                                    if let Some(first) = added.first_mut() {
                                        first.marks.set_pair_start();
                                    }
                                }
                                if let Some(next) = rest.peek_mut() {
                                    next.marks.set_pair_start();
                                }
                            } else if let (true, Some(next), Some(first)) =
                                (entering, rest.peek_mut(), added.first_mut())
                            {
                                // 組の頭の前に足す字は、その組の字にする（印を移す）。
                                next.marks.move_pair_marks(&mut first.marks);
                            }
                            glyphs.extend(added);
                        }
                        glyphs.extend(rest);
                    }
                }
                // 読みは、親文字の範囲を持つ。
                let base_len =
                    u16::try_from(range.len().saturating_sub(outside)).unwrap_or(u16::MAX);
                for g in &mut rt_glyphs {
                    g.marks.set_annotation(true);
                    g.flags.set_of_base();
                    g.char_offset = u32::try_from(*char_offset).unwrap_or(u32::MAX);
                    g.char_len = base_len;
                }
                #[cfg(feature = "complex-scripts")]
                if let Some(words) = &dictionary_words {
                    words.mark_base(&mut base_glyphs, inline_index);
                }
                if let Some(graphemes) = &graphemes {
                    graphemes.mark_base(&mut base_glyphs, inline_index);
                }
                let (left, overhang) = (
                    under.unwrap_or(style.ruby_under),
                    style.ruby_overhang != RubyOverhang::None,
                );
                // 親の字の中の、行を改める `<br>` の位置。
                let breaks: Vec<u32> = shown_breaks
                    .iter()
                    .map(|&at| {
                        let at = *char_offset + before.at(at) as usize;
                        u32::try_from(at).unwrap_or(u32::MAX)
                    })
                    .collect();
                if shapes.is_empty() {
                    let ruby = Item::Ruby {
                        base: base_glyphs.into(),
                        rt: rt_glyphs.into(),
                        left,
                        overhang,
                        align,
                        hang: [0.0; 2],
                    };
                    push_broken_ruby(ruby, &breaks, &mut *items);
                } else {
                    let ruby = PairedRuby {
                        base: base_glyphs,
                        rt: rt_glyphs,
                        left,
                        overhang,
                        align,
                        pair_aligns: aligns,
                        hang: [0.0; 2],
                    };
                    let room = block_item_limit.saturating_sub(items.len() + folded + parked);
                    push_separate_ruby(ruby, &shapes, &breaks, vertical, room, &mut *items);
                    shaper.pairs_seen = true;
                }
                for part in tail {
                    let at = *char_offset + before.at(part.offset) as usize;
                    let spaces = if style.white_space == crate::css::WhiteSpace::Nowrap {
                        part.text.replace(' ', "\u{00a0}")
                    } else {
                        part.text.clone()
                    };
                    let from = items.len();
                    if vertical {
                        push_vertical_text(shaper, &spaces, style.font_size, &run, at, &mut *items);
                    } else {
                        push_horizontal_text(
                            shaper,
                            &spaces,
                            style.font_size,
                            &run,
                            at,
                            &mut *items,
                        );
                    }
                    let flags = before.positions(part.raws());
                    to_plain_positions(&mut items[from..], at, &flags);
                }
            }
            Inline::Math {
                markup,
                text,
                ctx,
                elem,
                plain: mask,
                char_offset,
            } => {
                let mut style = resolve_cached(
                    &mut *style_cache,
                    elems,
                    css,
                    resolve_ctx,
                    root_default,
                    ctx.elem,
                );
                let lift = style.baseline_shift * style.font_size;
                // `math` 要素の指定で読むのは、字の大きさ・色・字体・表示するかどうかだけ。
                // 余白・枠・背景などは読まない。
                let mut block_set = false;
                if let Some(elem) = elem {
                    let own = resolve_cached(
                        &mut *style_cache,
                        elems,
                        css,
                        resolve_ctx,
                        root_default,
                        *elem,
                    );
                    if formula_is_removed(&own) {
                        continue;
                    }
                    block_set = own.display.is_block_like();
                    let mut merged = (*style).clone();
                    merged.font_size = own.font_size;
                    merged.font_family = own.font_family.clone();
                    merged.color = own.color;
                    merged.color_set = own.color_set;
                    merged.visibility_hidden = own.visibility_hidden;
                    style = merged.into();
                }
                let style = warichu::scaled(&open_warichu, style);
                let mut run = RunStyle::from_computed(&style, settings, font_aliases);
                run.share_line_height(&style, block_style);
                // 見えない字は押せないようにする。
                run.paint.link = ctx
                    .link
                    .as_ref()
                    .filter(|_| !style.visibility_hidden)
                    .cloned();
                // 行の長さ。縦組みで横倒しにする式は、この長さに収める。
                let line = if vertical {
                    geometry.content_height()
                } else {
                    geometry.content_width()
                };
                let max_length = line.max(style.font_size);
                // 行を重ねる向きの、ページの本文の長さ。
                let across = if vertical {
                    geometry.content_width()
                } else {
                    geometry.content_height()
                };
                let max_block = across.max(style.font_size);
                // `display="block"` の式は、前後で行を改めて、中央に置く。
                let mut beside_marker = false;
                let block_math = block_set || crate::html::math_is_block(markup);
                if block_math {
                    let start = items
                        .iter()
                        .rposition(|i| matches!(i, Item::Break(_)))
                        .map_or(0, |p| p + 1);
                    let text_before = items[start..].iter().any(shows_something);
                    // 箇条書きの行頭の印だけが前にある式は、行を改めずに印の横に置く。
                    // `list-style: none` で印の字が無ければ、中央に置く。
                    beside_marker = start == 0
                        && items[..marker_items].iter().any(shows_something)
                        && items[marker_items..].iter().all(|i| !shows_something(i));
                    // 段落の頭の式には、字下げを掛けない。
                    if !text_before {
                        let mut i = 0;
                        items.retain(|item| {
                            i += 1;
                            i <= start || !matches!(item, Item::Indent(_))
                        });
                    }
                    if !beside_marker {
                        items.push(Item::AlignChange(TextAlign::Center, true));
                    }
                }
                let from = items.len();
                // 式を組めないときと、行に入らないときは、本文の形の字を置く。
                let mut plain = Vec::new();
                // 式の本文の形は空白の無い長い語になるので、どこでも折り返せるようにする。
                let mut wrapping = run.clone();
                let replaced = crate::html::is_replaced_math(markup);
                // 本文が `alttext` の式は、著者の書いた文なので、本文と同じに折り返す。
                let described = replaced || crate::html::math_alttext(markup).is_some();
                if !described {
                    std::sync::Arc::make_mut(&mut wrapping.shape).overflow_wrap =
                        crate::css::OverflowWrap::Anywhere;
                }
                // `alttext` の改行とタブは、空白として置く。本文の位置は元の字で数える。
                let shown = match described && text.contains(is_dropped_from_plain) {
                    true => Cow::Owned(text.replace(is_dropped_from_plain, " ")),
                    false => Cow::Borrowed(text.as_str()),
                };
                if vertical {
                    push_vertical_text(
                        shaper,
                        &shown,
                        style.font_size,
                        &wrapping,
                        *char_offset,
                        &mut plain,
                    );
                } else {
                    push_horizontal_text(
                        shaper,
                        &shown,
                        style.font_size,
                        &wrapping,
                        *char_offset,
                        &mut plain,
                    );
                }
                let before = PlainBefore::new(mask, text);
                if before.0.is_some() {
                    let flags = before.positions(0..text.chars().count());
                    to_plain_positions(&mut plain, *char_offset, &flags);
                }
                // 字で置くと決まっている式は、組まない。
                let formula = (!crate::html::is_replaced_math(markup)).then_some(markup);
                match formula.and_then(|markup| {
                    math_item(
                        markup,
                        style.font_size,
                        vertical,
                        (max_length, max_block),
                        shaper,
                        (
                            &run,
                            if style.visibility_hidden {
                                0.0
                            } else {
                                style.opacity.clamp(0.0, 1.0)
                            },
                        ),
                        (*char_offset, &before),
                    )
                }) {
                    Some(mut item) => {
                        if let Item::Math { glyphs, extra, .. } = &mut item {
                            extra.fallback = plain;
                            extra.lift = lift;
                            // 字形は `alttext` の字と対応しないので、どれも全体を指す。区切りを
                            // ページに分けると同じ範囲が 2 つのページに出るため、分けない。
                            if described {
                                // 本文に入る alttext の字の数。畳まれる空白などは数えない。
                                let count = mask.count(text);
                                let count = u16::try_from(count).unwrap_or(u16::MAX);
                                for (glyph, ..) in glyphs {
                                    glyph.char_offset =
                                        u32::try_from(*char_offset).unwrap_or(u32::MAX);
                                    // 伸ばした括弧の部品や斜線のような飾りは、字数を持たない。
                                    glyph.char_len =
                                        if glyph.marks.annotation() { 0 } else { count };
                                }
                                extra.whole_page = true;
                                extra.described = true;
                            }
                        }
                        if let Item::Math { glyphs, .. } = &item {
                            folded += glyphs.len().saturating_sub(1);
                        }
                        items.push(item);
                    }
                    None => items.append(&mut plain),
                }
                // 数式の組みは、本文の形（`(a)/(b)` など）と字の数が違うことがある。
                keep_within(&mut items[from..], *char_offset, range.end().get());
                if block_math {
                    let flow = flow_align(block_style, vertical);
                    if beside_marker {
                        // 前で改めていないので、式の後ろで改めるための区切りを置く。
                        items.push(Item::AlignChange(flow, true));
                    }
                    items.push(Item::AlignChange(flow, false));
                }
            }
            Inline::Image { .. } | Inline::Svg { .. } => {
                let (src, outside, deferred, alt, ctx) = match inline {
                    Inline::Image {
                        src,
                        outside,
                        deferred,
                        alt,
                        ctx,
                        ..
                    } => (src, *outside, deferred.as_deref(), alt.clone(), ctx),
                    // `svg` の代わりの文は、置くときに作る。
                    Inline::Svg { markup, ctx, .. } => (markup, false, None, String::new(), ctx),
                    _ => unreachable!(),
                };
                let is_svg_markup = matches!(inline, Inline::Svg { .. });
                let shown;
                let (src, outside) = match book.shown_image(src, outside, deferred) {
                    Some(name) => {
                        shown = name;
                        (&shown, false)
                    }
                    None => (src, outside),
                };
                let chapter_href = book.chapter(chapter).map(|c| c.href()).unwrap_or_default();
                // 本文の `svg` は要素の字を継ぐので、覚えの鍵は元の字と、そのうち絵が使う値で作る。
                let inherited = is_svg_markup.then(|| {
                    use std::hash::{Hash, Hasher};
                    let mut hasher = std::collections::hash_map::DefaultHasher::new();
                    src.hash(&mut hasher);
                    let source = hasher.finish();
                    let uses = *image_cache
                        .svg_uses
                        .entry(source)
                        .or_insert_with(|| SvgUses::of(src));
                    let style = resolve_cached(
                        &mut *style_cache,
                        elems,
                        css,
                        resolve_ctx,
                        root_default,
                        ctx.elem,
                    );
                    // 根に属性のある性質だけ、CSS が `svg` の要素に指定したかを調べる。
                    let declared = match elems.parent(ctx.elem) {
                        Some(parent) if uses.root != 0 => {
                            let parent = resolve_cached(
                                &mut *style_cache,
                                elems,
                                css,
                                resolve_ctx,
                                root_default,
                                parent,
                            );
                            css.declared(
                                &elems.chain(ctx.elem).refs(),
                                &parent,
                                resolve_ctx,
                                &SVG_ROOT_PROPERTIES,
                            )
                        }
                        _ => 0,
                    };
                    // 字の色は、字と同じ決まり（利用者の色が勝つ条件も）。
                    let color = match settings.text_color {
                        Some(theme) if settings.override_css_color || !style.color_set => {
                            theme.to_array()
                        }
                        _ => style.color,
                    };
                    let mut hasher = std::collections::hash_map::DefaultHasher::new();
                    // 中の `<image>` の参照は章の場所が基準なので、章の名前もキーに入れる。
                    chapter_href.hash(&mut hasher);
                    elems.base.hash(&mut hasher);
                    source.hash(&mut hasher);
                    style.font_size.to_bits().hash(&mut hasher);
                    resolve_ctx.rem_font_size.to_bits().hash(&mut hasher);
                    declared.hash(&mut hasher);
                    if uses.color {
                        color.hash(&mut hasher);
                    }
                    if uses.text {
                        // 字の家族と太さを決めるもの。
                        style.font_family.hash(&mut hasher);
                        // 漢字などの家族は、要素の言語の地域でも変わる。欧文だけの絵には要らない。
                        if uses.wide {
                            style.han.hash(&mut hasher);
                        }
                        style.user_font_family.hash(&mut hasher);
                        style.font_weight.hash(&mut hasher);
                        style.italic.hash(&mut hasher);
                        style.letter_spacing.to_bits().hash(&mut hasher);
                        for (axis, value) in &style.font_variation_settings {
                            axis.hash(&mut hasher);
                            value.to_bits().hash(&mut hasher);
                        }
                    }
                    let key = format!("inline-svg:{:x}", hasher.finish());
                    (key, style, color, uses, declared)
                });
                let from_image = !resolve_cached(
                    &mut *style_cache,
                    elems,
                    css,
                    resolve_ctx,
                    root_default,
                    ctx.elem,
                )
                .images
                .as_stored();
                let cache_key = if let Some((key, ..)) = &inherited {
                    key.clone()
                } else if outside {
                    // 同じ文字列の本の中の名前と、覚えを分ける。
                    format!("\u{1}{from_image}{src}")
                } else if from_image {
                    src.clone()
                } else {
                    format!("\0{src}")
                };
                if !image_cache.found.contains_key(&cache_key) {
                    // 字を持つ絵に足した家族の名前と、太さ・斜体。面を写すのに使う。
                    let mut svg_families = Vec::new();
                    let mut emphasis = (false, false);
                    let written =
                        inherited
                            .as_ref()
                            .and_then(|(_, style, color, uses, declared)| {
                                let run_style = uses.text.then(|| {
                                    RunStyle::from_computed(style, settings, font_aliases)
                                });
                                let shape = run_style.as_ref().map(|run| &run.shape);
                                let mut families = shape
                                    .map(|shape| shaper.svg_family_names(shape))
                                    .unwrap_or_default();
                                if let Some(shape) = shape.filter(|_| uses.wide) {
                                    add_svg_script_families(&mut families, shaper, shape, uses);
                                }
                                let (weight, italic, letter_spacing) = shape
                                    .map_or((400, false, 0.0), |shape| {
                                        (shape.weight, shape.italic, shape.letter_spacing)
                                    });
                                // 太さと斜体を実際に足すときだけ、その面を写す。
                                let adds = |property: u8| {
                                    uses.text
                                        && (uses.root & property == 0 || declared & property != 0)
                                };
                                emphasis =
                                    (weight >= 600 && adds(SVG_WEIGHT), italic && adds(SVG_STYLE));
                                let written = sized_svg(
                                    src,
                                    *uses,
                                    SvgContext {
                                        font: style.font_size,
                                        resolve: resolve_ctx,
                                        color: *color,
                                        families: &families,
                                        weight,
                                        italic,
                                        letter_spacing,
                                        declared: *declared,
                                    },
                                );
                                if written.is_some() {
                                    svg_families = families;
                                }
                                written
                            });
                    let stored = if is_svg_markup {
                        None
                    } else {
                        image_cache.bytes_or_note(book, src, outside)
                    };
                    let bytes: Option<&[u8]> = if is_svg_markup {
                        Some(written.as_deref().unwrap_or(src.as_bytes()))
                    } else {
                        stored.as_deref()
                    };
                    let mut read_failed = false;
                    // SVG を数えて解析する段の間で、取り消しを見る。
                    let _watch = crate::cancel::watch(image_cache.shared.cancel.as_ref());
                    // 紙の版面の行内の SVG が画像を置くだけなら、画像ごとの位置と中身。
                    let mut pictures = None;
                    let decoded = bytes.map(|b| {
                        if cfg!(feature = "svg") && svg_has_text(b) {
                            let mut families = svg_font_families(b);
                            // 足した名前は、実体参照を戻さない字面からは読まない。
                            families
                                .extend(svg_families.iter().map(|name| name.to_ascii_lowercase()));
                            families.extend(svg_setting_families(
                                &settings.font_family,
                                shaper.svg_serif(),
                                shaper.chose_generic(crate::GenericFamily::Fantasy),
                            ));
                            // 作り直しても一覧が変わらない名前（入っていない名前）は数えない。
                            // 作り直しは、総称の語と、入っている家族か本の家族が初めて名指しされた
                            // ときと、太字・斜体が初めて要るときだけ。
                            families.retain(|name| {
                                is_generic_word(name)
                                    || shaper.is_installed(name)
                                    || font_aliases.family(name).next().is_some()
                                    || font_aliases.iter().any(|alias| {
                                        super::svg::written_family(&alias.actual)
                                            .eq_ignore_ascii_case(name)
                                    })
                            });
                            let (bold, italic) = svg_font_emphasis(b);
                            let (bold, italic) = (bold || emphasis.0, italic || emphasis.1);
                            let known = svg_fonts
                                .as_ref()
                                .map(|(_, known, kb, ki, table)| {
                                    families.is_subset(known)
                                        && (!bold || *kb)
                                        && (!italic || *ki)
                                        && table.is_same(font_aliases)
                                })
                                .unwrap_or(false);
                            if !known {
                                let (mut all, kb, ki) = svg_fonts
                                    .take()
                                    .map(|(_, known, kb, ki, _)| (known, kb, ki))
                                    .unwrap_or_default();
                                all.extend(families);
                                let (bold, italic) = (bold || kb, italic || ki);
                                let body = shaper.svg_body();
                                let han = shaper.book_han();
                                let generics = shaper.chosen_generics().clone();
                                let db = build_svg_font_db(
                                    &mut *shaper.fs,
                                    font_aliases,
                                    &all,
                                    bold,
                                    italic,
                                    body.as_ref().map(|(name, covers_cjk)| SvgPreferred {
                                        name,
                                        covers_cjk: *covers_cjk,
                                    }),
                                    han,
                                    &generics,
                                );
                                *svg_fonts = Some((db, all, bold, italic, font_aliases.clone()));
                            }
                        }
                        let fonts = svg_fonts.as_ref().map(|(db, ..)| db);
                        if is_svg_markup {
                            // SVG の中の画像を引く関数は `Send` と `Sync` が要るので、控えは Mutex に取る。
                            let reads = std::sync::Mutex::new(ReadNotes::default());
                            let markup: Arc<[u8]> = written.clone().unwrap_or_else(|| b.into());
                            // `a` の無い `svg` は、印も矩形も作らない。
                            #[cfg(all(feature = "svg", feature = "epub"))]
                            let mut linked = None;
                            #[cfg(all(feature = "svg", feature = "epub"))]
                            let anchored = anchored_text(&markup).map(|text| {
                                let (marked, texts) = crate::fixed_links::mark_texts(text);
                                linked = Some(texts);
                                match marked {
                                    std::borrow::Cow::Borrowed(_) => markup.clone(),
                                    std::borrow::Cow::Owned(marked) => marked.into_bytes().into(),
                                }
                            });
                            #[cfg(all(feature = "svg", feature = "epub"))]
                            let markup = anchored.clone().unwrap_or(markup);
                            let mut drawn = SvgDrawn::default();
                            #[cfg(all(feature = "svg", feature = "epub"))]
                            {
                                drawn.linked = linked.unwrap_or_default();
                            }
                            // `a` の無い `svg` では、何も集めない。
                            #[cfg(all(feature = "svg", feature = "epub"))]
                            let wants_drawn = anchored.is_some();
                            #[cfg(not(all(feature = "svg", feature = "epub")))]
                            let wants_drawn = false;
                            let handle = decode_inline_svg(
                                markup,
                                fonts,
                                &SvgBookImages {
                                    images: &|name| {
                                        let mut reads = reads
                                            .lock()
                                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                                        reads.take(book.image_bytes(name))
                                    },
                                    chapter_href,
                                    base: elems.base.as_deref(),
                                },
                                run.shared.paper.then_some(&mut pictures),
                                wants_drawn.then_some(&mut drawn),
                            );
                            #[cfg(all(feature = "svg", feature = "epub"))]
                            if let Some(text) = anchored
                                .as_deref()
                                .and_then(|bytes| std::str::from_utf8(bytes).ok())
                            {
                                let areas = crate::fixed_links::inline_links(text, &drawn);
                                if !areas.is_empty() {
                                    image_cache.areas.insert(cache_key.clone(), areas);
                                }
                            }
                            let reads = reads
                                .into_inner()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            // 読めなかった画像は読みの失敗で知らせるので、重ねて知らせない。
                            read_failed |= reads.broken;
                            run.state.reads.borrow_mut().merge(reads);
                            handle
                        } else {
                            let bytes = stored.clone().unwrap_or_default();
                            image_handle(bytes, Some(src), from_image, fonts)
                        }
                    });
                    let decoded = match decoded {
                        Some(decoded) if !(read_failed && is_svg_markup) => {
                            let name = if is_svg_markup { "an inline svg" } else { src };
                            image_cache.note_unreadable(decoded, name)
                        }
                        other => other.and_then(std::result::Result::ok),
                    };
                    #[cfg(feature = "svg")]
                    if let (Some(handle), Some(pictures)) = (&decoded, pictures) {
                        image_cache.opened.push((handle.id(), pictures));
                    }
                    image_cache.found.insert(cache_key.clone(), decoded);
                }
                let decoded = image_cache.found.get(&cache_key).cloned().flatten();
                if let Some(img) = decoded {
                    #[cfg(all(feature = "svg", feature = "epub"))]
                    if let Some(areas) = Some(&image_cache.areas)
                        .filter(|areas| !areas.is_empty())
                        .and_then(|areas| areas.get(&cache_key))
                    {
                        image_cache
                            .linked
                            .entry((chapter, img.id()))
                            .or_insert_with(|| {
                                let base = elems.base.as_deref();
                                areas
                                    .iter()
                                    .filter_map(|area| {
                                        crate::fixed_links::resolve_area(area, chapter_href, base)
                                    })
                                    .map(|link| (link.area, link.href.into()))
                                    .collect()
                            });
                    }
                    let img_style = resolve_cached(
                        &mut *style_cache,
                        elems,
                        css,
                        resolve_ctx,
                        root_default,
                        ctx.elem,
                    );
                    let float = if img_style.float != Float::None {
                        img_style.float
                    } else {
                        block_style.float
                    };
                    let fits = float == Float::None;
                    // 代わりの文は、読み上げの木の名前と同じ。中の字から作る名前は、同じ絵で
                    // 1 度だけ作る。
                    let alt = match inline {
                        Inline::Svg { markup, .. } => {
                            match elems
                                .get(ctx.elem)
                                .attr("aria-label")
                                .filter(|label| !label.trim().is_empty())
                            {
                                Some(label) => svg_name(Some(label), markup)
                                    .map(String::from)
                                    .unwrap_or_default(),
                                None => image_cache
                                    .names
                                    .entry(cache_key)
                                    .or_insert_with(|| {
                                        svg_name(None, markup).map(String::from).unwrap_or_default()
                                    })
                                    .clone(),
                            }
                        }
                        _ => alt,
                    };
                    // 字のある段落の中の、大きさの指定の無い `svg` は、行と欄で同じ大きさにする。
                    // `%` の幅は包む箱の内容の幅が基準。縦組みの幅は積む向きで、包む箱の
                    // 幅が決まらないので、紙の幅に対して解いた値のままにする。
                    // `min-width`・`max-width` の割合も、幅と同じく包む箱の長さに掛ける。
                    let limits = ImageLimits::of(&img_style, content_length, vertical);
                    let solve_limits = |style: &mut ComputedStyle| limits.write(style);
                    let percent_limits = img_style.size_pct[2] != 0 || img_style.size_pct[4] != 0;
                    let mut size = (img_style.width, img_style.height);
                    if let Some(base) = content_length {
                        size.0 = width_px(size.0, img_style.size_pct[0], base, vertical);
                    }
                    if is_svg_markup && block_has_text && size == (None, None) {
                        // 大きさの決まらない絵は、行を分けないように、行の太さの向きを字の大きさに
                        // する。もう片方は絵の比で決まる。`%` の幅は行の長さに対する割合で、縦組みは
                        // ページの内容の幅に対する割合。
                        if svg_has_no_size(src) {
                            let font = Some(img_style.font_size);
                            size = match vertical {
                                true => (font, None),
                                false => (None, font),
                            };
                        } else if let Some(part) = svg_percent_width(src) {
                            let width = match vertical {
                                true => geometry.content_width(),
                                false => line.length,
                            };
                            size.0 = Some(width * part);
                        }
                    }
                    // 表の行の中では、字の無いブロックの画像も行の中に置く。
                    let in_line = (fits && (block_has_text || in_row))
                        .then(|| {
                            // 向きを変えた箱は行を送りで積むので、背の高い画像は入れない。
                            let tall = writing_override.is_none();
                            small_inline_image(
                                &img, &img_style, size, vertical, line, tall, &limits,
                            )
                        })
                        .flatten()
                        .or_else(|| {
                            (in_row && fits)
                                .then(|| {
                                    let across = match vertical {
                                        true => geometry.content_width(),
                                        false => geometry.content_height(),
                                    };
                                    cell_image(
                                        &img,
                                        &img_style,
                                        size,
                                        vertical,
                                        (line.length, across),
                                        run_shared.paper,
                                        &limits,
                                    )
                                })
                                .flatten()
                        });
                    if let Some((width, height, rise)) = in_line {
                        let cross = if vertical { width } else { height };
                        tall_images.set(tall_images.get() || cross > line.pitch);
                        items.push(Item::InlineImage {
                            image: img,
                            width,
                            height,
                            advance: if vertical { height } else { width },
                            cross,
                            hidden: img_style.visibility_hidden,
                            lift: Some(rise),
                            valign: img_style.box_align(),
                            font: img_style.font_size,
                            at: u32::try_from(inline.char_offset()).unwrap_or(u32::MAX),
                            meta: Some(Box::new(ImageMeta {
                                href: (!is_svg_markup).then(|| src.clone()),
                                alt,
                                crop: None,
                                link: ctx
                                    .link
                                    .as_ref()
                                    .filter(|_| !img_style.visibility_hidden)
                                    .cloned(),
                                rendering: img_style.images.rendering(),
                                chapter: None,
                                corners: None,
                            })),
                        });
                        continue;
                    }
                    flush.flush(
                        &mut *segments,
                        &mut *items,
                        shaper,
                        &mut *word_runs,
                        vertical,
                    );
                    segments.push(Segment::Image {
                        image: img,
                        chapter,
                        char_offset: inline.char_offset(),
                        float,
                        width: size.0,
                        height: img_style.height,
                        href: if is_svg_markup {
                            None
                        } else {
                            Some(src.clone())
                        },
                        alt,
                        link: ctx
                            .link
                            .as_ref()
                            .filter(|_| !img_style.visibility_hidden)
                            .cloned(),
                        object_fit: img_style.object_fit,
                        object_position: img_style.object_position,
                        container: container_tag.clone(),
                        style: Some(Box::new({
                            let mut placed = (*img_style).clone();
                            if percent_limits {
                                solve_limits(&mut placed);
                            }
                            placed
                        })),
                        out_of_flow: out_of_flow().or_else(|| {
                            if !matches!(img_style.position, Position::Absolute | Position::Fixed) {
                                return None;
                            }
                            // 画像の祖先は、ブロックより内側の行内の要素も見る。
                            let inline_chain = elems.chain(ctx.elem);
                            let rows = inline_chain.ids();
                            let refs: Vec<&ElemRef> =
                                rows.iter().map(|&id| elems.get(id)).collect();
                            let styles = resolve_chain(
                                &mut *style_cache,
                                elems,
                                css,
                                resolve_ctx,
                                root_default,
                                &rows,
                                &refs,
                            );
                            let own = styles.len().checked_sub(1)?;
                            containing_ancestors(&styles, &refs, &rows, own, run.shared.paper).map(
                                |ancestors| {
                                    Box::new(OutOfFlow {
                                        elem: ctx.elem,
                                        style: {
                                            let mut placed = img_style.clone();
                                            if percent_limits {
                                                solve_limits(std::sync::Arc::make_mut(&mut placed));
                                            }
                                            placed
                                        },
                                        inner_box: false,
                                        image: true,
                                        ancestors,
                                        flow: BoxFlow::Out,
                                        stack: if run.shared.paper {
                                            stack_of(&styles, &rows, &refs, own)
                                        } else {
                                            Default::default()
                                        },
                                        row: None,
                                    })
                                },
                            )
                        }),
                    });
                }
            }
            Inline::Break { char_offset, .. } => items.push(Item::Break(
                u32::try_from(*char_offset).unwrap_or(NO_BREAK_OFFSET),
            )),
            // 流す表のセルの区切りは、描かず、行も分けない。
            Inline::CellEnd { .. } if flowed => {}
            Inline::CellEnd { ctx, .. } => {
                let style = resolve_cached(
                    &mut *style_cache,
                    elems,
                    css,
                    resolve_ctx,
                    root_default,
                    ctx.elem,
                );
                let cell_elem = Some(elems.get(ctx.elem));
                let spans = (
                    cell_elem.map(|e| usize::from(e.colspan)).unwrap_or(1),
                    cell_elem.map(|e| usize::from(e.rowspan)).unwrap_or(1),
                );
                let same = cell_style
                    .as_ref()
                    .is_some_and(|(st, was)| Arc::ptr_eq(st, &style) && *was == spans);
                let spec = match &*cell_spec {
                    Some(spec) if same => Arc::clone(spec),
                    _ => {
                        *cell_style = Some((Arc::clone(&style), spans));
                        shared_cell_spec(
                            cell_spec,
                            cell_spec_of(&style, spans, vertical, run.shared.paper),
                        )
                    }
                };
                items.push(Item::CellEnd { spec });
            }
        }
    }
    while let Some(closed) = open.pop() {
        let outside = open_warichu
            .as_ref()
            .is_some_and(|w| !elems.chain(closed.id).ids().contains(&w.element));
        if outside {
            if let Some(open) = open_warichu.take() {
                open.close(&mut *items, &mut *word_runs);
                tail = None;
            }
        }
        let mut generator = Generator {
            book,
            css,
            settings,
            font_aliases,
            vertical,
            line,
            shaper,
            image_cache,
        };
        closed.after(
            &mut generator,
            &mut Around {
                elems,
                resolve_ctx,
                counters: &mut *counters,
                quotes_open: &mut *quotes_open,
                ws_carry: &mut ws_carry,
                warichu: &open_warichu,
                at: generated_end,
                items: &mut *items,
                seam: &seam,
                tail: &mut tail,
                edge: &mut |id| {
                    let style = resolve_cached(
                        &mut *style_cache,
                        elems,
                        css,
                        resolve_ctx,
                        root_default,
                        id,
                    );
                    seams::has_inline_edge(&style, vertical)
                },
            },
        );
    }
    truncate_counters(&mut *counters, &block_counters);
    if let Some(open) = open_warichu.take() {
        open.close(&mut *items, &mut *word_runs);
        tail = None;
    }
    if let Some(at) = in_box {
        inline_boxes[at].swap(&mut *items, &mut *segments, &mut ws_carry);
    }
    flush.detached = false;
    // ::after generated content.
    if has_after {
        if let Some(after) =
            css.resolve_pseudo_with_parent(css_refs, block_style, resolve_ctx, "after")
        {
            // 段落の終わりにあって字を持たない。
            let end = block.inline_ranges().map(|(_, r)| r.end().get()).max();
            let from = items.len();
            let mut generator = Generator {
                book,
                css,
                settings,
                font_aliases,
                vertical,
                line,
                shaper,
                image_cache,
            };
            generator.push(
                &after,
                elems.get(block.elem),
                counters,
                Quotes {
                    open: &mut *quotes_open,
                    q: 0,
                },
                None,
                end.unwrap_or(0),
                &mut *items,
            );
            generator.join(
                &seam,
                &mut tail,
                &mut *items,
                from,
                block.elem,
                &after,
                &mut |_| false,
            );
        }
    }
    if block_style.text_indent.is_none() && indent != 0.0 {
        drop_default_indent(&mut *items);
    }
    inline_boxes
}

/// 組んでいるブロックと、根からの経路。区間を作る各段が同じ物を読む。
#[derive(Clone, Copy)]
struct BlockSite<'a> {
    block: &'a Block,
    chain: &'a [(u32, Arc<ComputedStyle>)],
    block_refs: &'a [&'a ElemRef],
    /// CSS の照合に使う経路。`display` で作る表でなければ `block_refs` と同じ。
    css_refs: &'a [&'a ElemRef],
    block_rows: &'a [ElemId],
    block_style: &'a Arc<ComputedStyle>,
    cell: Option<CellPlace>,
}

/// 箱を決めるのに読む値。
struct BlockPath<'a> {
    site: BlockSite<'a>,
    /// 箱の飾りを取る深さ。セルの中の塊は行の要素まで。
    box_len: usize,
}

/// ブロックの区間が持つ箱の指定。
struct BlockBox {
    background: Option<[u8; 4]>,
    columns: Option<Box<MultiColumn>>,
    radius: f32,
    style: Option<Box<ComputedStyle>>,
    /// 箱の余白を持つ要素の、経路の中の番号。
    boxed: Option<usize>,
    /// 箱の飾りを持つ要素の、経路の中の番号。
    depth: Option<usize>,
    /// 流れから外す要素の、経路の中の番号と祖先。
    out_of_flow_depth: Option<(usize, Ancestors)>,
}

/// 経路から、ブロックの背景・枠・段組み・角の丸みと、箱を持つ要素を決める。
fn block_box(
    path: &BlockPath<'_>,
    paper: bool,
    settings: &LayoutSettings,
    // 背景を外した `html` と `body` のスタイル（元のスタイルと組）。
    without_background: &mut [Option<(Arc<ComputedStyle>, Arc<ComputedStyle>)>; 2],
    // 表の行は、枠と背景を行の指定として持ち、区間の箱にはしない。
    row: bool,
) -> BlockBox {
    let &BlockPath { site, box_len } = path;
    let BlockSite {
        block,
        chain,
        block_refs,
        block_rows,
        block_style,
        cell,
        ..
    } = site;
    let block_len = block_refs.len();
    // Background/border do not inherit in CSS, but a blockquote
    // or note div paints behind its child paragraphs; take the
    // nearest ancestor (including the block itself) that sets
    // each one.
    let mut block_background = None;
    let mut block_columns = None;
    let mut block_radius = 0.0f32;
    let mut box_style_rc: Option<Arc<ComputedStyle>> = None;
    let mut box_depth = None;
    // セルの中の塊の区間は行にまとめるので、流れから外す印も行の要素までで決める。
    let out_of_flow_depth = out_of_flow_at(
        &chain[..box_len],
        &block_refs[..box_len],
        &block_rows[..box_len],
        paper,
    );
    for depth in 1..=box_len {
        if row {
            break;
        }
        // A rule draws its own border and background as the line.
        if block.tag == "hr" && depth == block_len {
            break;
        }
        // 表の題は表の箱の外なので、表の枠と背景を題の後ろには塗らない。
        if tag_role(&block_refs[depth - 1].tag) == Some(TableRole::Table)
            && block_refs[depth..block_len]
                .iter()
                .any(|e| tag_role(&e.tag) == Some(TableRole::Caption))
        {
            continue;
        }
        let mut st = Arc::clone(&chain[depth - 1].1);
        // 根の要素の背景はページの地なので、箱には塗らない。利用者が背景色を選んでいるときは、
        // ページの地と同じに扱う `body` の背景も塗らない。
        let ground = depth == 1
            || (depth == 2
                && (paper || settings.background_color.is_some())
                && block_refs[1].tag == "body");
        if ground && has_background(&st) {
            let kept = &mut without_background[depth - 1];
            st = match kept {
                Some((from, bare)) if Arc::ptr_eq(from, &st) => Arc::clone(bare),
                _ => {
                    let mut bare = (*st).clone();
                    bare.background_color = None;
                    bare.backgrounds = None;
                    let bare = Arc::new(bare);
                    *kept = Some((Arc::clone(&st), Arc::clone(&bare)));
                    bare
                }
            };
        }
        if st.background_color.is_some() {
            block_background = st.background_color;
        }
        if st.column_count.is_some() || st.column_width.is_some() {
            block_columns = Some(Box::new(MultiColumn::of(&st)));
        }
        if st.border_radius > 0.0 {
            block_radius = st.border_radius;
        }
        if style_has_box(&st) {
            box_style_rc = Some(st);
            box_depth = Some(depth - 1);
        }
    }
    let box_style: Option<Box<ComputedStyle>> =
        box_style_rc.map(|st| Box::new((*st).clone())).or_else(|| {
            let own = if paper && block.tag == "body" {
                stripped_of_background(block_style)
            } else {
                Arc::clone(match cell {
                    Some(c) => &chain[c.row_depth - 1].1,
                    None => block_style,
                })
            };
            (block.tag != "hr" && !row && style_has_box(&own)).then(|| Box::new((*own).clone()))
        });
    // 箱の余白を持つ要素。`hr` の線の余白は、線の置き方が持つ。
    let boxed = box_depth.or((block.tag == "hr").then(|| box_len.saturating_sub(1)));
    let box_depth = box_depth.or((block.tag != "hr").then(|| box_len.saturating_sub(1)));
    BlockBox {
        background: block_background,
        columns: block_columns,
        radius: block_radius,
        style: box_style,
        boxed,
        depth: box_depth,
        out_of_flow_depth,
    }
}

/// ブロックを項目に持つ flex・grid の入れ物。経路のいちばん深い物（名前の無い文字はブロック自身も）。
fn container_tag_of(
    chapter: usize,
    chain: &[(u32, Arc<ComputedStyle>)],
    block_refs: &[&ElemRef],
    block_style: &Arc<ComputedStyle>,
    prev_container_key: Option<&str>,
) -> Option<Box<ContainerTag>> {
    let block_len = block_refs.len();
    let mut found = None;
    for depth in 1..=block_len {
        let st = Arc::clone(&chain[depth - 1].1);
        if matches!(
            st.display,
            Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
        ) {
            let key = container_key_for(chapter, &block_refs[..depth]);
            // `display: contents` の包みは項目にならず、その中の要素が項目になる。
            let item_depth = (depth..block_len)
                .find(|&k| chain[k].1.display != Display::Contents)
                .unwrap_or(block_len);
            let item = if item_depth < block_len {
                (*chain[item_depth].1).clone()
            } else {
                (**block_style).clone()
            };
            let new_item = block_len <= item_depth + 1 || prev_container_key != Some(key.as_str());
            found = Some(Box::new(ContainerTag {
                key,
                container: (*st).clone(),
                item,
                new_item,
            }));
        }
    }
    found
}

/// セルのスタイルと結合の数から作る指定。
fn cell_spec_of(
    style: &ComputedStyle,
    (colspan, rowspan): (usize, usize),
    vertical: bool,
    paper: bool,
) -> CellSpec {
    CellSpec {
        sizes: table_widths::Sizes::of(style),
        valign: style.cell_valign,
        nowrap: matches!(
            style.white_space,
            crate::css::WhiteSpace::Nowrap | crate::css::WhiteSpace::Pre
        ) || style.text_wrap == TextWrap::Nowrap,
        colspan,
        rowspan,
        background: faded(style.background_color, style.opacity),
        picture: table_pictures::picture_of(style),
        edges: table_borders::edges_of(style),
        padding: style.padding_sides.map(Some),
        align: line_align(style, vertical),
        radius: radii_of(style),
        height: paper.then(|| BlockHeight::paper(style)),
        line_style: BreakStyle::of_cell(style),
    }
}

/// ブロックの行の前後に足す、祖先の余白と `padding`。
fn block_line_margins(
    chain: &[(u32, Arc<ComputedStyle>)],
    block_refs: &[&ElemRef],
    vertical: bool,
    length: f32,
    boxed: Option<usize>,
    paper: bool,
    settings: &LayoutSettings,
) -> (f32, f32) {
    // 紙の版面は、4 辺のそろった `body` の余白をページの余白にするので、足さない。
    let page_margin = (paper
        && block_refs.get(1).is_some_and(|e| e.tag == "body")
        && chain
            .get(1)
            .is_some_and(|(_, st)| even_margin(st).is_some()))
    .then_some(1);
    line_margins(
        chain,
        vertical,
        length,
        page_margin,
        paper,
        boxed,
        true,
        chain.first().is_some_and(|(_, html)| {
            body_is_ground(
                block_refs.get(1).is_some_and(|e| e.tag == "body"),
                html,
                paper || settings.background_color.is_some(),
            )
        }),
    )
}

/// 1 つのブロックの区間を閉じるときに読む値。
#[derive(Clone, Copy)]
struct FlushAt<'a> {
    site: BlockSite<'a>,
    book: &'a Book,
    chapter: usize,
    settings: &'a LayoutSettings,
    paper: bool,
    height_scale: f32,
    in_cell: bool,
    in_row: bool,
    /// 塊として流す表の中。
    flowed: bool,
    end_inset: f32,
    cell_align: Option<TextAlign>,
    blank_at: Option<u32>,
    blank_text_block: bool,
    block_background: Option<[u8; 4]>,
    block_columns: &'a Option<Box<MultiColumn>>,
    block_radius: f32,
    line_margins: (f32, f32),
    margin_before: f32,
    margin_after: f32,
    container_tag: &'a Option<Box<ContainerTag>>,
    writing_override: Option<bool>,
    box_style: &'a Option<Box<ComputedStyle>>,
    first_line_style: &'a Option<Box<ComputedStyle>>,
    out_of_flow: &'a dyn Fn() -> Option<Box<OutOfFlow>>,
    indent: f32,
    /// 行分けが字下げを足すブロックの、続きの区間にも字下げの長さを渡すか。
    continued: bool,
    no_first_letter: bool,
    tall_images: &'a std::cell::Cell<bool>,
    row_spec: &'a Option<Arc<RowSpec>>,
}

/// 1 つのブロックの項目を、区間にして書き出す。
struct BlockFlush<'a> {
    at: FlushAt<'a>,
    /// 欄の中の行頭の印の項目の数。欄が狭くても、印は本文の最初の字から離さない。最初に書き出す
    /// 項目にだけ当てはまる。
    after_marker: Option<usize>,
    /// このブロックから書き出した区間の数。
    flushed: usize,
    /// 段落の後ろに回す行内の箱の区間を除いた、この段落の区間の数。
    own_flushed: usize,
    /// 行内の箱の中身を組んでいる間は立てる。箱は別のブロックで、段落の字下げを持たない。
    detached: bool,
    /// 次に書き出す区間が、別の表の始まりか。
    starts_table: bool,
}

impl BlockFlush<'_> {
    /// `items` が中身を持てば、区間にして `segments` に足す。`items` と `runs` は空にする。
    fn flush(
        &mut self,
        segments: &mut Vec<Segment>,
        items: &mut Vec<Item>,
        shaper: &mut Shaper,
        runs: &mut Vec<word_runs::WordRun>,
        vertical: bool,
    ) {
        let FlushAt {
            site,
            book,
            chapter,
            settings,
            paper,
            height_scale,
            in_cell,
            in_row,
            flowed,
            end_inset,
            cell_align,
            blank_at,
            blank_text_block,
            block_background,
            block_columns,
            block_radius,
            line_margins,
            margin_before,
            margin_after,
            container_tag,
            writing_override,
            box_style,
            first_line_style,
            out_of_flow,
            indent,
            continued,
            no_first_letter,
            tall_images,
            row_spec,
        } = self.at;
        let BlockSite {
            block,
            chain,
            block_refs,
            block_style,
            cell,
            ..
        } = site;
        let Self {
            after_marker,
            flushed,
            own_flushed,
            detached,
            starts_table,
            ..
        } = self;
        let detached = *detached;
        if let Some(after) = after_marker.filter(|_| !items.is_empty()) {
            *after_marker = None;
            let after = after.min(items.len());
            let next = items[after..]
                .iter_mut()
                .find(|item| !matches!(item, Item::Indent(_) | Item::Space(..)));
            if let Some(glyph) = next.and_then(Item::first_glyph_mut) {
                glyph.marks.set_joined(true);
            }
        }
        if end_inset > 0.0 && items.iter().any(shows_something) {
            items.insert(0, Item::EndInset(end_inset));
            let end = match items.last() {
                Some(Item::Break(NO_BREAK_OFFSET)) => items.len() - 1,
                _ => items.len(),
            };
            items.insert(end, Item::EndInset(0.0));
        }
        if let Some(align) = cell_align.filter(|_| items.iter().any(shows_something)) {
            items.insert(0, Item::AlignChange(align, false));
            let end = match items.last() {
                Some(Item::Break(NO_BREAK_OFFSET)) => items.len() - 1,
                _ => items.len(),
            };
            items.insert(end, Item::AlignChange(TextAlign::Start, false));
        }
        if let Some(at) = blank_at {
            for item in items.iter_mut() {
                item.for_each_glyph_mut(|glyph| {
                    if !glyph.marks.annotation() {
                        glyph.char_offset = at;
                        glyph.char_len = 0;
                    }
                });
            }
        }
        word_joins::join_across_items(items, vertical);
        word_runs::split_joined_words(shaper, items, runs, vertical);
        // 先に引く形と比べるテストでは、語も先にすべて断片に割っておく。
        #[cfg(test)]
        if word_runs::eager_for_test() {
            split_each_word(items, split_at_points);
        }
        runs.clear();
        settle_ranges(items);
        settle_ruby_hang(items);
        // Indent/margin alone (e.g. before a floated image)
        // must not consume a column.
        let has_text = items.iter().any(|i| {
            matches!(
                i,
                Item::Glyph(_)
                    | Item::Ruby { .. }
                    | Item::Tcy { .. }
                    | Item::Sideways(..)
                    | Item::VerticalRun(_)
                    | Item::Warichu { .. }
                    | Item::Math { .. }
                    | Item::InlineImage { .. }
                    | Item::CellEnd { .. }
                    | Item::Rule { .. }
            )
        });
        // In vertical text a no-break or ideographic space is an `Item::Space`, which has no
        // glyph to make the line count: a block of only those gets a forced break instead.
        if !has_text && blank_text_block && items.iter().any(|i| matches!(i, Item::Space(..))) {
            if let Some(last) = items.len().checked_sub(1) {
                items.insert(last, Item::Break(NO_BREAK_OFFSET));
            }
        }
        // A forced break (`<br/>`) before the block's closing break is a blank line of its own.
        let meaningful = has_text
            || items
                .split_last()
                .is_some_and(|(_, rest)| rest.iter().any(|i| matches!(i, Item::Break(_))));
        if meaningful {
            // 注記の下限は、指定のあるブロックと `Base` でしか使わない。
            let wants_notes = (height_scale > 0.0 && block_style.line_height.is_some())
                || (settings.line_pitch.is_some()
                    && settings.line_pitch_mode == LinePitchMode::Base);
            let notes = if wants_notes {
                note_floor(items, vertical)
            } else {
                0.0
            };
            // セルの中の塊の区間は行にまとめるので、区間の欄は行の要素の物にする。箱の木が入ったら外す。
            let segment_style = match cell {
                Some(c) if in_cell => &chain[c.row_depth - 1].1,
                _ => block_style,
            };
            // 紙の版面の行の高さはブロックが持つので、まとめる前に字へ持たせる。
            // 行の要素と同じ指定の塊は、行の区間の高さで足りる。
            // 箱の木が入ったら外す。
            if in_cell
                && paper
                && (block_style.line_height != segment_style.line_height
                    || block_style.font_size != segment_style.font_size)
            {
                keep_line_height(items, Some(BlockHeight::paper(block_style)));
                shaper.line_heights_seen = true;
            }
            // 行分けが字下げを足すブロックの続きの区間にも、字下げの長さを渡す。
            if !detached && *own_flushed > 0 && continued && indent != 0.0 {
                items.insert(0, Item::Indent(indent));
            }
            // セルの中は、区間が欄の項目にまとまり、区切りの改行の後は段落の頭になる。
            if !detached && *own_flushed > 0 && in_cell {
                items.insert(0, Item::Continued);
            }
            // 組ごとに置いたルビは項目が多く、倍に広げた余りが章を組む間ずっと残るので返す。
            if std::mem::take(&mut shaper.pairs_seen)
                && items.capacity() - items.len() > items.len() / 4
            {
                items.shrink_to_fit();
            }
            segments.push(Segment::Text {
                inline_heights: {
                    let seen = std::mem::take(&mut shaper.line_heights_seen);
                    debug_assert!(seen || items.iter().all(no_line_height), "印の無い指定");
                    seen
                },
                tall_images: tall_images.take(),
                items: std::mem::take(items),
                align: flow_align(block_style, vertical),
                chapter,
                background: block_background,
                table_row: in_row,
                table_start: std::mem::take(starts_table),
                clear: segment_style.clear,
                columns: if block_style.column_span_all {
                    None
                } else {
                    block_columns.clone()
                },
                hanging: line_margins.0,
                trailing: line_margins.1,
                block_before: if *flushed == 0 {
                    margin_before.clamp(0.0, 10_000.0)
                } else {
                    0.0
                },
                block_after: margin_after.clamp(0.0, 10_000.0),
                heading: block.is_heading() && !in_cell,
                notes,
                height: if paper {
                    Some(BlockHeight::paper(segment_style))
                } else {
                    segment_style
                        .line_height
                        .filter(|_| height_scale > 0.0)
                        .map(|lh| {
                            let font = segment_style.font_size;
                            BlockHeight::new(lh, font, height_scale, notes)
                        })
                },
                radius: block_radius,
                break_inside_avoid: segment_style.break_inside_avoid,
                break_after_avoid: segment_style.break_after_avoid,
                orphans: segment_style.orphans,
                widows: segment_style.widows,
                container: container_tag.clone().map(|mut tag| {
                    if *flushed > 0 {
                        tag.new_item = false;
                    }
                    tag
                }),
                writing_override,
                box_style: box_style.clone(),
                break_style: {
                    // `auto`・`scroll` の箱の中の折り返さない行は、紙の版面で折り返す。
                    // 表の幅の決め方は変えない。
                    let mut style = BreakStyle::of(block_style);
                    // 最初の整形行だけ。`::first-letter` と `initial-letter` の字は出さない。
                    if block_style.edges.has(EdgeRules::HANG_FIRST)
                        && !detached
                        && *own_flushed == 0
                        && no_first_letter
                    {
                        style.flags |= BreakStyle::HANG_FIRST;
                    }
                    if !detached && *own_flushed > 0 && continued {
                        style.flags |= BreakStyle::CONTINUED;
                    }
                    if !book.fixed_layout
                        && !in_row
                        && !flowed
                        && chain.iter().zip(block_refs).any(|((_, st), elem)| {
                            !matches!(elem.tag.as_str(), "html" | "body") && scrolls(st)
                        })
                    {
                        style.flags &= !BreakStyle::NOWRAP;
                    }
                    style
                },
                first_line: first_line_style.clone().filter(|_| !in_cell),
                mark: out_of_flow()
                    .map(|o| Box::new(SegmentMark::OutOfFlow(*o)))
                    .or_else(|| {
                        row_spec
                            .clone()
                            .map(|spec| Box::new(SegmentMark::TableRow(spec)))
                    }),
            });
            *flushed += 1;
            *own_flushed += usize::from(!detached);
        }
    }
}

/// 区間を作るのと同じ入力から作った箱の木を、テストが受け取る口。箱の木を区間の列に直した物と、
/// 今の区間の列を突き合わせるために使う。
#[cfg(test)]
pub(super) mod box_trees {
    use super::super::boxtree::{build_box_tree, BoxTree};
    use super::{Block, ElemTable, ResolveContext, StyleCache, StyleSheet};
    use std::cell::RefCell;

    thread_local! {
        static TREES: RefCell<Option<Vec<BoxTree>>> = const { RefCell::new(None) };
    }

    /// `layout` がこのスレッドで区間を作った章の箱の木を、作った順に返す。区間のほうと同じ
    /// ブロックと指定から作るが、スタイルは別に解く。
    pub(in crate::layout) fn collect(layout: impl FnOnce()) -> Vec<BoxTree> {
        TREES.set(Some(Vec::new()));
        layout();
        TREES.take().unwrap_or_default()
    }

    /// 区間の側とは別の控えでスタイルを解いて、木を作る。
    fn build(
        blocks: &[Block],
        elems: &ElemTable,
        css: &StyleSheet,
        resolve_ctx: &ResolveContext,
    ) -> BoxTree {
        build_box_tree(&mut StyleCache::new(), blocks, elems, css, resolve_ctx)
    }

    pub(super) fn record(
        blocks: &[Block],
        elems: &ElemTable,
        css: &StyleSheet,
        resolve_ctx: &ResolveContext,
    ) {
        TREES.with_borrow_mut(|trees| {
            if let Some(trees) = trees {
                trees.push(build(blocks, elems, css, resolve_ctx));
            }
        });
    }

    #[test]
    fn a_laid_out_chapter_gives_its_box_tree() {
        use super::super::book_language_tests::{font_system, plain_book};
        use crate::font_order::Os;

        let mut fs = font_system(Os::Unix, "ja");
        let book = plain_book(None, 1);
        let trees = collect(|| {
            super::super::layout_chapter_of(
                &mut fs,
                &book,
                0,
                &crate::LayoutSettings::default(),
                &Default::default(),
                false,
                &super::super::RunShared::for_call(None, Default::default()),
            );
        });
        assert_eq!(trees.len(), 1);
        assert!(!trees[0].runs.is_empty());
    }
}
