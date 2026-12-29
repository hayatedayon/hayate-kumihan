use super::*;
use crate::css::ElementWritingMode;
use crate::html::parse_blocks_for_layout;

struct Parsed {
    tree: BoxTree,
    blocks: Vec<Block>,
    elems: ElemTable,
}

fn build(css_text: &str, body: &str) -> Parsed {
    let sheet = StyleSheet::parse(css_text);
    let xhtml = format!("<html><head></head><body>{body}</body></html>");
    let (blocks, elems, _) =
        parse_blocks_for_layout(&xhtml, "c.xhtml", sheet.selector_relations(), false);
    let ctx = ResolveContext {
        root_font_size: 16.0,
        rem_font_size: 16.0,
        page_width: 260.0,
        font_size_cap: 300.0,
        page_height: 300.0,
        line_height: 1.8,
        root_line_height: 1.8,
        abs_scale: 1.0,
        match_work: None,
        media_answers: None,
        color_scheme: crate::ColorScheme::Light,
        forced_vertical: None,
        setting_vertical: None,
        unmarked_vertical: false,
        turned: false,
    };
    let mut cache = StyleCache::new();
    let tree = build_box_tree(&mut cache, &blocks, &elems, &sheet, &ctx);
    Parsed {
        tree,
        blocks,
        elems,
    }
}

fn children(tree: &BoxTree, id: BoxId) -> Vec<BoxId> {
    let mut out = Vec::new();
    let mut next = tree.nodes[id as usize].first_child;
    while next != NO_BOX {
        out.push(next);
        next = tree.nodes[next as usize].next_sibling;
    }
    out
}

/// 木を子の並びのとおりに歩き、`(深さ, 番号)` を返す。
fn walk(tree: &BoxTree) -> Vec<(usize, BoxId)> {
    let mut out = Vec::new();
    let mut stack = vec![(0, ROOT)];
    while let Some((depth, id)) = stack.pop() {
        out.push((depth, id));
        for child in children(tree, id).into_iter().rev() {
            stack.push((depth + 1, child));
        }
    }
    out
}

/// 行の葉が指すブロック（今の葉は区間を 1 つだけ持つ）。
fn block_of(tree: &BoxTree, run: u32) -> u32 {
    let segs = &tree.runs[run as usize].segs;
    assert_eq!(segs.len(), 1);
    match tree.segs[segs.start as usize] {
        Seg::Text { block, .. } => block,
        Seg::Atom(id) => panic!("箱 {id} はまだ作らない"),
    }
}

/// 木の形を 1 行にする（葉の `L3` は 3 番目のブロック）。
fn shape(parsed: &Parsed, id: BoxId) -> String {
    let node = &parsed.tree.nodes[id as usize];
    let name = match node.kind {
        BoxKind::Lines(run) => return format!("L{}", block_of(&parsed.tree, run)),
        BoxKind::PageBreak { .. } => return "BR".into(),
        _ if id == ROOT => "root".to_string(),
        kind => format!("{}:{:?}", parsed.elems.get(node.elem).tag, kind),
    };
    let inner: Vec<String> = children(&parsed.tree, id)
        .into_iter()
        .map(|c| shape(parsed, c))
        .collect();
    format!("{name}({})", inner.join(" "))
}

/// どの入力でも成り立つ性質。
fn check(parsed: &Parsed) {
    let tree = &parsed.tree;
    let order = walk(tree);
    assert_eq!(order.len(), tree.nodes.len(), "全部の箱が根から届く");
    assert!(
        order.windows(2).all(|w| w[0].1 < w[1].1),
        "番号は前順（親は子より前）"
    );
    let mut blocks = Vec::new();
    let mut end = 0;
    for &(depth, id) in &order {
        let node = &tree.nodes[id as usize];
        assert!(depth <= crate::html::MAX_ELEMENT_DEPTH + 2, "深さ {depth}");
        assert!(node.span.0 <= node.span.1);
        if id != ROOT {
            let parent = &tree.nodes[node.parent as usize];
            assert!(parent.span.0 <= node.span.0 && node.span.1 <= parent.span.1);
        }
        if let BoxKind::Lines(run) = node.kind {
            let block = block_of(tree, run);
            blocks.push(block);
            assert!(node.span.0 >= end, "葉の範囲は重ならず順に並ぶ");
            end = node.span.1;
            let segs = &tree.runs[run as usize].segs;
            if let Seg::Text { inlines, .. } = &tree.segs[segs.start as usize] {
                assert_eq!(
                    inlines.end as usize,
                    parsed.blocks[block as usize].inlines.len()
                );
            }
        }
        if matches!(node.kind, BoxKind::Lines(_) | BoxKind::PageBreak { .. }) {
            assert_eq!(node.first_child, NO_BOX);
        }
    }
    // スタイルで消えないブロックは、ちょうど 1 つの葉になる。
    let mut sorted = blocks.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), blocks.len(), "同じブロックの葉が 2 つある");
    assert!(blocks.len() <= parsed.blocks.len());
}

fn check_all_blocks_present(parsed: &Parsed) {
    check(parsed);
    assert_eq!(parsed.tree.runs.len(), parsed.blocks.len());
}

#[test]
fn an_element_is_one_box_even_when_its_text_is_split_by_a_child() {
    let p = build("", "<div>前<p>中</p>後</div><div>次</div>");
    check_all_blocks_present(&p);
    assert_eq!(
        shape(&p, ROOT),
        "root(body:Block(div:Block(L0 p:Block(L1) L2) div:Block(L3)))"
    );
}

#[test]
fn tables_lists_flex_grid_and_columns_get_their_own_kind() {
    let p = build(
        ".f{display:flex}.g{display:grid}.m{column-count:2}",
        "<table><tbody><tr><td><p>甲</p></td><td>乙</td></tr></tbody></table><ul><li><p>丙</p></li></ul>\
         <div class=\"f\"><div>丁</div></div><div class=\"g\"><div>戊</div></div><div class=\"m\"><p>己</p></div>",
    );
    check_all_blocks_present(&p);
    let s = shape(&p, ROOT);
    for expected in [
        "table:Table(tbody:Block(tr:TableRow(",
        "td:TableCell(p:Block(",
        "ul:Block(li:ListItem(p:Block(",
        "div:Flex(div:Block(",
        "div:Grid(div:Block(",
        "div:MultiCol(p:Block(",
    ] {
        assert!(s.contains(expected), "{expected} が {s} にない");
    }
}

#[test]
fn hidden_blocks_and_empty_elements_leave_no_box() {
    let p = build(
        ".n{display:none}",
        "<div><p class=\"n\">隠す</p></div><div></div><p>見せる</p>",
    );
    check(&p);
    assert_eq!(shape(&p, ROOT), "root(body:Block(p:Block(L1)))");
}

#[test]
fn a_hidden_wrapper_leaves_no_box_for_anything_inside() {
    for (css, body) in [
        (".n{display:none}", "<div class=\"n\"><p>中</p></div>"),
        ("", "<div hidden><div><p>中</p></div></div>"),
    ] {
        let p = build(css, body);
        check(&p);
        assert_eq!(shape(&p, ROOT), "root()", "{body}");
    }
}

#[test]
fn an_element_without_a_box_gives_its_children_to_its_parent() {
    let p = build(
        ".c{display:contents}",
        "<div><section class=\"c\">地<p>段</p></section></div>",
    );
    check_all_blocks_present(&p);
    assert_eq!(
        shape(&p, ROOT),
        "root(body:Block(div:Block(L0 p:Block(L1))))"
    );
}

#[test]
fn forced_breaks_become_leaves_around_the_block() {
    let p = build(
        ".b{break-before:page}.a{break-after:page}",
        "<p>一</p><p class=\"b\">二</p><p class=\"a\">三</p>",
    );
    check_all_blocks_present(&p);
    assert_eq!(
        shape(&p, ROOT),
        "root(body:Block(p:Block(L0) p:Block(BR L1) p:Block(L2 BR)))"
    );
}

#[test]
fn html_is_the_root_box_and_body_is_its_child() {
    let p = build(
        "html{background:#888}body{column-count:2;writing-mode:vertical-rl}",
        "地の字<p>段</p>",
    );
    check_all_blocks_present(&p);
    assert_eq!(shape(&p, ROOT), "root(body:MultiCol(L0 p:Block(L1)))");
    let root = &p.tree.nodes[0];
    assert_eq!(p.elems.get(root.elem).tag.as_ref() as &str, "html");
    assert_eq!(root.style.background_color, Some([0x88, 0x88, 0x88, 255]));
    assert_eq!(root.style.writing_mode, None::<ElementWritingMode>);
}

/// 種を固定した線形合同の列。
struct Seq(u64);

impl Seq {
    fn next(&mut self, n: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) % n
    }
}

fn random_body(seq: &mut Seq, depth: u32, out: &mut String) {
    let siblings = 1 + seq.next(4);
    for _ in 0..siblings {
        let (tag, class) = match seq.next(9) {
            0 => ("div", ""),
            1 => ("p", ""),
            2 => ("ul", ""),
            3 => ("li", ""),
            4 => ("table", ""),
            5 => ("tr", ""),
            6 => ("td", ""),
            7 => ("span", ""),
            _ => ("div", " class=\"n\""),
        };
        out.push_str(&format!("<{tag}{class}>"));
        if seq.next(3) == 0 {
            out.push('字');
        }
        if depth < 8 && seq.next(2) == 0 {
            random_body(seq, depth + 1, out);
        }
        if seq.next(3) == 0 {
            out.push_str("尾<br/>");
        }
        // ときどき閉じ忘れる。
        if seq.next(10) != 0 {
            out.push_str(&format!("</{tag}>"));
        }
    }
}

#[test]
fn random_nestings_keep_the_properties() {
    let mut seq = Seq(20260101);
    for _ in 0..300 {
        let mut body = String::new();
        random_body(&mut seq, 0, &mut body);
        let p = build(".n{display:none}p{break-before:page}", &body);
        check(&p);
    }
}

#[test]
fn deep_and_wide_input_takes_linear_work() {
    let (depth, leaves) = (200, 2000);
    let body = format!(
        "{}{}{}",
        "<div>".repeat(depth),
        "<p>字</p>".repeat(leaves),
        "</div>".repeat(depth)
    );
    let p = build("", &body);
    check_all_blocks_present(&p);
    // 祖先をたどる段と、作る箱。深さと段落の数の積（40 万）にはならない。
    let bound = 4 * (depth + leaves) as u64;
    assert!(p.tree.work <= bound, "{} > {bound}", p.tree.work);
}

#[test]
fn nesting_beyond_the_parser_limit_stays_bounded() {
    let depth = crate::html::MAX_ELEMENT_DEPTH * 3;
    let body = format!("{}字{}", "<div>".repeat(depth), "</div>".repeat(depth));
    check(&build("", &body));
}

#[test]
fn box_node_stays_small() {
    assert_eq!(std::mem::size_of::<BoxNode>(), 48);
}

#[test]
fn content_hidden_elements_leave_no_box_for_their_contents() {
    let p = build(
        ".h{content-visibility:hidden}",
        "<div class=\"h\">地<p>中</p></div><p class=\"h\">段</p><p>後</p>",
    );
    check(&p);
    assert_eq!(shape(&p, ROOT), "root(body:Block(p:Block(L3)))");
}

#[test]
fn a_display_table_element_gets_the_table_kind() {
    let p = build(".t{display:table}", "<div class=\"t\"><p>中</p></div>");
    check_all_blocks_present(&p);
    assert_eq!(shape(&p, ROOT), "root(body:Block(div:Table(p:Block(L0))))");
}

#[test]
fn a_table_row_is_one_leaf_for_all_its_cells() {
    let p = build("", "<table><tr><td>甲<br/>乙</td><td>丙</td></tr></table>");
    check_all_blocks_present(&p);
    assert_eq!(
        shape(&p, ROOT),
        "root(body:Block(table:Table(tr:TableRow(L0))))"
    );
}

#[test]
fn boxes_made_from_elements_are_not_anonymous() {
    let p = build(
        ".t{display:table}",
        "<div class=\"t\"><p>中</p></div><ul><li>項</li></ul>",
    );
    assert!(p.tree.nodes.iter().all(|node| !node.anonymous));
}
