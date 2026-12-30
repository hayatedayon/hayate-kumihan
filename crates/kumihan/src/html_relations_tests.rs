//! 要素の関係の一覧（前・次・後ろの兄弟、子、子孫）を、親の子の並びの範囲として引く読みの確かめ。
//! 一覧の長さの上限（前・次・子は 64、子孫・後ろは 128、子孫を歩くときの待ちは 256）と、
//! 要素の等しさ（スタイルの覚えが、どの要素を同じとみなすか）を、小さい入力で確かめる。

use crate::css::SelectorRelations;
use crate::html::{parse_blocks_for_layout, ElemId, ElemRef, ElemTable};

fn read(xhtml: &str, rel: SelectorRelations) -> ElemTable {
    let (_, elems, _) = parse_blocks_for_layout(xhtml, "c.xhtml", rel, false);
    elems
}

fn rows(elems: &ElemTable, tag: &str) -> Vec<ElemRef> {
    elems
        .ids_for_test(tag)
        .into_iter()
        .map(|id: ElemId| elems.get(id).clone())
        .collect()
}

fn prev_next() -> SelectorRelations {
    SelectorRelations {
        prev_siblings: true,
        next_siblings: true,
        has_tree: false,
        br_order: false,
        positional: false,
        table_display: false,
    }
}

fn hash_of(e: &ElemRef) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    e.hash(&mut h);
    h.finish()
}

/// 前・次・子の一覧は 64 個まで。前の一覧は、自分に近いほうの 64 個。
#[test]
fn sibling_and_child_lists_are_capped_at_64() {
    let items = "<li>a</li>".repeat(100);
    let elems = read(&format!("<ul>{items}</ul>"), SelectorRelations::all());
    let lis = rows(&elems, "li");
    assert_eq!(lis.len(), 100);
    // [前, 次, 子, 子孫, 後ろ]
    assert_eq!(lis[0].relation_lens(), [0, 64, 0, 0, 99]);
    assert_eq!(lis[10].relation_lens(), [10, 64, 0, 0, 89]);
    assert_eq!(lis[70].relation_lens(), [64, 29, 0, 0, 29]);
    assert_eq!(lis[99].relation_lens(), [64, 0, 0, 0, 0]);
    let ul = &rows(&elems, "ul")[0];
    assert_eq!(ul.relation_lens(), [0, 0, 64, 100, 0]);
    // 前の一覧は、直前の 64 個（古いほうから）。
    let (_, tree, lists) = lis[70].relation_lists().unwrap();
    let positions: Vec<String> = lists[0].iter().map(|&n| tree.summary_line(n)).collect();
    assert!(positions[0].contains("|7/100|"), "{}", positions[0]);
    assert!(positions[63].contains("|70/100|"), "{}", positions[63]);
}

/// 子孫は深さ優先で文書順に 128 個まで。
#[test]
fn descendants_are_depth_first_and_capped_at_128() {
    let items = "<li><b>x</b></li>".repeat(100);
    let elems = read(&format!("<ul>{items}</ul>"), SelectorRelations::all());
    let ul = &rows(&elems, "ul")[0];
    let (_, tree, lists) = ul.relation_lists().unwrap();
    assert_eq!(lists[3].len(), 128);
    let tags: Vec<String> = lists[3]
        .iter()
        .map(|&n| tree.summary_line(n).split('|').next().unwrap().to_string())
        .collect();
    // li, b, li, b, ... の順（子の下の子孫が、次の兄弟より先に来る）。
    assert_eq!(&tags[..4], ["li", "b", "li", "b"]);
}

/// 待っている要素が 256 個に届いたあいだは、その先の子を足さない。子が 300 個の親では、
/// 45 個目の子から先（待ちが 255 個に減ってから）の子孫を足す。
#[test]
fn descendants_stop_expanding_while_256_are_pending() {
    let items = "<li><b>x</b></li>".repeat(300);
    let elems = read(&format!("<ul>{items}</ul>"), SelectorRelations::all());
    let ul = &rows(&elems, "ul")[0];
    let (_, tree, lists) = ul.relation_lists().unwrap();
    assert_eq!(lists[3].len(), 128);
    let tags: Vec<String> = lists[3]
        .iter()
        .map(|&n| tree.summary_line(n).split('|').next().unwrap().to_string())
        .collect();
    // 45 個目の子（li）までは子孫を足さず、その次から li の下の b が入る。
    assert!(tags[..45].iter().all(|t| t == "li"), "{tags:?}");
    assert_eq!(&tags[45..48], ["b", "li", "b"]);
}

/// 後ろの兄弟は、兄弟とその子孫を文書順に、合わせて 128 個まで。
#[test]
fn following_is_siblings_with_their_descendants_capped_at_128() {
    let items = "<li><b>x</b></li>".repeat(100);
    let elems = read(&format!("<ul>{items}</ul>"), SelectorRelations::all());
    let first = &rows(&elems, "li")[0];
    let (_, tree, lists) = first.relation_lists().unwrap();
    assert_eq!(lists[4].len(), 128);
    let tags: Vec<String> = lists[4]
        .iter()
        .take(4)
        .map(|&n| tree.summary_line(n).split('|').next().unwrap().to_string())
        .collect();
    assert_eq!(tags, ["li", "b", "li", "b"]);
}

/// スタイルシートが要る関係だけを引く。要らないものは、長さ 0。
#[test]
fn only_the_needed_relations_are_available() {
    let xhtml = "<ul><li>a</li><li>b</li><li>c</li></ul>";
    let none = read(xhtml, SelectorRelations::default());
    assert!(rows(&none, "li")
        .iter()
        .all(|e| e.relation_lens() == [0; 5]));
    let prev_only = SelectorRelations {
        prev_siblings: true,
        ..Default::default()
    };
    let elems = read(xhtml, prev_only);
    let lis = rows(&elems, "li");
    assert_eq!(lis[1].relation_lens(), [1, 0, 0, 0, 0]);
    assert_eq!(lis[2].relation_lens(), [2, 0, 0, 0, 0]);
    let next_only = SelectorRelations {
        next_siblings: true,
        ..Default::default()
    };
    let elems = read(xhtml, next_only);
    assert_eq!(rows(&elems, "li")[0].relation_lens(), [0, 2, 0, 0, 0]);
}

/// 前の兄弟だけが違う要素は、位置・数・種類が同じでも、等しくない。
#[test]
fn elements_that_differ_only_in_the_previous_sibling_are_not_equal() {
    let elems = read(
        "<div><h1>a</h1><p>x</p></div><div><h2>a</h2><p>x</p></div>",
        prev_next(),
    );
    let ps = rows(&elems, "p");
    assert_eq!(ps[0].relation_lens(), ps[1].relation_lens());
    assert_ne!(ps[0], ps[1]);
}

/// 次の兄弟だけが違う要素も、等しくない。
#[test]
fn elements_that_differ_only_in_the_next_sibling_are_not_equal() {
    let elems = read(
        "<div><p>x</p><b>a</b></div><div><p>x</p><i>a</i></div>",
        prev_next(),
    );
    let ps = rows(&elems, "p");
    assert_eq!(ps[0].relation_lens(), ps[1].relation_lens());
    assert_ne!(ps[0], ps[1]);
}

/// 前の兄弟の並びだけが違う要素も、等しくない。
#[test]
fn elements_that_differ_only_in_the_order_of_siblings_are_not_equal() {
    let elems = read(
        "<div><h1>a</h1><h2>a</h2><p>x</p></div><div><h2>a</h2><h1>a</h1><p>x</p></div>",
        prev_next(),
    );
    let ps = rows(&elems, "p");
    assert_eq!(ps[0].relation_lens(), ps[1].relation_lens());
    assert_ne!(ps[0], ps[1]);
}

/// `:has()` が読む子だけが違う要素は、等しくない。
#[test]
fn elements_that_differ_only_in_the_children_are_not_equal() {
    let elems = read(
        "<div><p><b>x</b></p></div><div><p><i>x</i></p></div>",
        SelectorRelations::all(),
    );
    let ps = rows(&elems, "p");
    assert_eq!(ps[0].relation_lens(), ps[1].relation_lens());
    assert_ne!(ps[0], ps[1]);
}

/// `:nth-last-child` が読む、兄弟の数だけが違う要素は、等しくない。
#[test]
fn elements_that_differ_only_in_the_number_of_siblings_are_not_equal() {
    let elems = read(
        "<div><p>a</p><p>b</p></div><div><p>a</p><p>b</p><p>c</p></div>",
        SelectorRelations::default(),
    );
    let ps = rows(&elems, "p");
    assert_ne!(ps[0], ps[2]);
}

/// 関係を使うスタイルシートでも、前の兄弟が「別の親の下の、先頭の同じ要素」なら、等しい
/// （スタイルの覚えが、同じ見た目の要素で節を共有できる）。
#[test]
fn lookalike_elements_with_equal_relations_are_equal_and_hash_alike() {
    // 前の兄弟が、別の親の下の、浅く等しい要素（どちらも先頭）のときは等しい。
    let elems = read(
        "<div><h1>a</h1><p>x</p></div><div><h1>a</h1><p>x</p></div>",
        prev_next(),
    );
    let ps = rows(&elems, "p");
    assert_eq!(ps[0], ps[1]);
    assert_eq!(hash_of(&ps[0]), hash_of(&ps[1]));
}

/// 別々の章から読んだ、同じ形の要素は等しい（`:has()` を使わない関係のとき）。
#[test]
fn elements_read_from_different_chapters_are_equal_when_they_look_alike() {
    let a = read("<h1>t</h1><p>x</p>", prev_next());
    let b = read("<h1>t</h1><p>x</p>", prev_next());
    let (pa, pb) = (&rows(&a, "p")[0], &rows(&b, "p")[0]);
    assert_eq!(pa, pb);
    assert_eq!(hash_of(pa), hash_of(pb));
}

/// 一覧を持たない要素（関係が要らないスタイルシート）は、章が違っても等しい。
#[test]
fn elements_without_relations_are_equal_across_chapters() {
    let a = read("<div><p>x</p></div>", SelectorRelations::default());
    let b = read("<div><p>x</p></div>", SelectorRelations::default());
    assert_eq!(rows(&a, "p")[0], rows(&b, "p")[0]);
}
