//! 本文だけを作る軽い読みと、関係の一覧を作らない読みが、全部の解析と同じ本文・アンカー・
//! 意味の印・ブロックの文字を返すことを、断片をつないだ入力で確かめる。
//! 入力の作り方は `html_test_inputs.rs` にある（決まった種の乱数なので、毎回同じ入力になる）。

use crate::book::ChapterPart;
use crate::html::{
    chapter_plain_text, parse_chapter, parse_chapter_anchors, parse_chapter_without_relations,
    Inline, ParsedChapter,
};
use crate::html_test_inputs::input;
use crate::test_chapters::Rng;

/// ブロックと行内のうち、字と位置と種類だけを文字にする（関係の一覧は比べない）。
fn shape(parsed: &ParsedChapter) -> Vec<String> {
    let mut out = Vec::new();
    let depth_of = |ctx_elem| parsed.elems.chain(ctx_elem).len();
    for block in &parsed.blocks {
        out.push(format!(
            "B {} {:?} {}",
            block.tag,
            block.class,
            depth_of(block.elem)
        ));
        for inline in &block.inlines {
            out.push(match inline {
                Inline::Text {
                    text,
                    char_offset,
                    ctx,
                    ..
                } => format!(
                    "T {char_offset} {text:?} {:?} {}",
                    ctx.link,
                    depth_of(ctx.elem)
                ),
                Inline::Ruby {
                    base,
                    rt,
                    char_offset,
                    ctx,
                    ..
                } => format!("R {char_offset} {base:?} {rt:?} {}", depth_of(ctx.elem)),
                Inline::Image {
                    src,
                    alt,
                    char_offset,
                    ctx,
                    ..
                } => format!("I {char_offset} {src:?} {alt:?} {}", depth_of(ctx.elem)),
                Inline::Math {
                    markup,
                    text,
                    char_offset,
                    ctx,
                    ..
                } => format!("M {char_offset} {markup:?} {text:?} {}", depth_of(ctx.elem)),
                Inline::Svg {
                    markup,
                    char_offset,
                    ctx,
                } => format!("S {char_offset} {markup:?} {}", depth_of(ctx.elem)),
                Inline::Break { char_offset, .. } => format!("BR {char_offset}"),
                Inline::CellEnd { char_offset, ctx } => {
                    format!("CE {char_offset} {}", depth_of(ctx.elem))
                }
            });
        }
    }
    out
}

#[test]
fn light_and_relation_free_reads_match_the_full_parse_on_random_fragments() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for case in 0..4000 {
        let xhtml = input(&mut rng);
        let chapter = ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: xhtml.clone().into(),
            ..Default::default()
        };
        let full = parse_chapter(&xhtml, &chapter.href);
        assert_eq!(
            chapter_plain_text(&chapter),
            full.plain_text,
            "case {case}: {xhtml:?}"
        );
        assert_eq!(
            parse_chapter_anchors(&xhtml, &chapter.href),
            full.anchors,
            "case {case}: {xhtml:?}"
        );
        let lean = parse_chapter_without_relations(&xhtml, &chapter.href);
        assert_eq!(lean.plain_text, full.plain_text, "case {case}: {xhtml:?}");
        assert_eq!(lean.anchors, full.anchors, "case {case}: {xhtml:?}");
        assert_eq!(lean.semantics, full.semantics, "case {case}: {xhtml:?}");
        assert_eq!(shape(&lean), shape(&full), "case {case}: {xhtml:?}");
    }
}

/// ふつうの属性を持つ入れ子の章では、ブロックと行内の経路は、祖先の全部を鎖で持つ。
#[test]
fn ordinary_attributes_keep_the_whole_ancestor_path() {
    let depth = 8;
    let mut xhtml = String::from("<html><body>");
    for level in 0..depth {
        xhtml.push_str(&format!(
            "<div class=\"section-{level}\" id=\"part-{level}\" epub:type=\"chapter\">"
        ));
    }
    for n in 0..3000 {
        xhtml.push_str(&format!("<p class=\"body\">本文<span>{n}</span></p>"));
    }
    xhtml.push_str(&"</div>".repeat(depth));
    xhtml.push_str("</body></html>");
    let parsed = parse_chapter(&xhtml, "c.xhtml");
    assert!(parsed.blocks.len() >= 3000);
    // html、body、div が 8 個、段落の 11 個。
    for block in &parsed.blocks {
        assert_eq!(parsed.elems.chain(block.elem).len(), depth + 3);
        for inline in &block.inlines {
            if let Inline::Text { ctx, .. } = inline {
                assert!(parsed.elems.chain(ctx.elem).len() >= depth + 3);
            }
        }
    }
}

/// 行の文字列の合計が上限を超えたあとの、文字列の大きい要素の行は、属性を落として作る。
/// 小さい要素の行と、タグ・class・`id` の頭は変わらない。
#[test]
fn rows_over_the_heap_budget_drop_the_attributes_of_heavy_elements() {
    use crate::html::{ElemRef, ElemTable};
    let heavy = |tag: &str| {
        let mut e = ElemRef::new(tag);
        e.class = Some("c".repeat(4000).into());
        e.set_attrs(vec![("a".to_string(), "v".repeat(4000))]);
        e
    };
    let mut table = ElemTable::default();
    let root = table.push(ElemRef::new("html"), None);
    let budget = 20_000;
    let mut rows = Vec::new();
    for _ in 0..10 {
        rows.push(table.push_within_for_test(heavy("div"), Some(root), budget));
    }
    // 先の数行は、そのまま入る。
    assert_eq!(table.get(rows[0]).attrs().len(), 1);
    // 上限を超えたあとの行は、属性が落ち、class は 256 バイトに切られる。
    let last = table.get(*rows.last().unwrap());
    assert!(last.attrs().is_empty());
    assert_eq!(last.class.as_deref().map(str::len), Some(256));
    assert_eq!(last.tag, "div");
    // 表の大きさは、上限のあとは行が 1 つ増えるごとに、小さい分だけ増える。
    assert!(table.heap_bytes() < budget + 2 * 8200 + 10 * 400);
    // 小さい要素の行は、上限を超えたあとも、そのまま入る。
    let small = table.push_within_for_test(ElemRef::new("span"), Some(root), budget);
    assert_eq!(table.get(small).tag, "span");
}

/// 開いている要素ごとの class を持つ入れ子の章を作り、`<html class="r{i}">` を `count` 個、
/// 本文の途中に置いて、最後の段落のブロックを返す。
fn parse_with_html_tags(count: usize, open: &str, attrs: &str) -> ParsedChapter {
    let mut xhtml = String::from("<html><body>");
    xhtml.push_str(open);
    for i in 0..count {
        xhtml.push_str(&format!("<html class=\"r{i}\"{attrs}>"));
    }
    xhtml.push_str("<p>本文</p></body></html>");
    parse_chapter(&xhtml, "c.xhtml")
}

fn last_root_class(parsed: &ParsedChapter) -> Option<String> {
    let block = parsed.blocks.last().expect("a block");
    parsed
        .elems
        .chain(block.elem)
        .root()
        .class
        .as_ref()
        .map(|c| c.as_str().to_string())
}

/// 開いている要素が `html` と `body` だけなら、1 回の作り直しは根の行を含めて 2 行。
/// 予算は `HTML_REBUILD_MAX_ROWS` で、最後の 1 回までは効き、その先の `<html>` は無視される。
#[test]
fn html_rebuild_budget_counts_rows_including_the_root() {
    use crate::html::HTML_REBUILD_MAX_ROWS;
    // 初めの行は html、body、`<body>` タグの 3 行。
    let fits = HTML_REBUILD_MAX_ROWS / 2;
    // 予算にちょうど収まる数。最後の `<html>` まで効く。
    let parsed = parse_with_html_tags(fits, "", "");
    assert_eq!(last_root_class(&parsed), Some(format!("r{}", fits - 1)));
    assert_eq!(parsed.elems.len(), 3 + 2 * fits + 1);
    // 1 つ多くても、表は増えず、最後の 1 つが無視される。
    let parsed = parse_with_html_tags(fits + 1, "", "");
    assert_eq!(last_root_class(&parsed), Some(format!("r{}", fits - 1)));
    assert_eq!(parsed.elems.len(), 3 + 2 * fits + 1);
    // 予算を使い切ったあとに何個重ねても、表は増えない。
    let parsed = parse_with_html_tags(fits * 5, "", "");
    assert_eq!(last_root_class(&parsed), Some(format!("r{}", fits - 1)));
    assert_eq!(parsed.elems.len(), 3 + 2 * fits + 1);
}

/// 開いている要素が深いと、1 回の作り直しの行が増え、同じ予算で作り直せる回数が減る。
#[test]
fn html_rebuild_budget_is_spent_by_the_number_of_open_elements() {
    use crate::html::HTML_REBUILD_MAX_ROWS;
    let open = "<div>".repeat(8);
    // html、body、div 8 個で 1 回 10 行。
    let fits = HTML_REBUILD_MAX_ROWS / 10;
    let parsed = parse_with_html_tags(fits + 50, &open, "");
    assert_eq!(last_root_class(&parsed), Some(format!("r{}", fits - 1)));
    assert_eq!(parsed.elems.len(), 3 + 8 + 10 * fits + 1);
}

/// 今の根と同じ値の `<html>` は、何度重ねても行を足さない。
#[test]
fn identical_html_roots_add_no_rows() {
    let mut xhtml = String::from("<html class=\"x\"><body><div>");
    xhtml.push_str(&"<html class=\"x\">".repeat(50_000));
    xhtml.push_str("<p>本文</p></body></html>");
    let parsed = parse_chapter(&xhtml, "c.xhtml");
    // 最初の `<html class="x">` は、初めの根（属性なし）と違うので作り直す。そのあとは足さない。
    // html、body、div の 3 行、作り直しの 3 行、段落の 1 行。
    assert_eq!(parsed.elems.len(), 3 + 3 + 1);
    assert_eq!(last_root_class(&parsed).as_deref(), Some("x"));
    // 同じ値の `<html>` を属性なしで足しても、同じ。
    let plain = parse_chapter("<html><body><html><html><p>a</p></body></html>", "c.xhtml");
    // html、body、`<body>` タグの行、段落の 4 行。
    assert_eq!(plain.elems.len(), 4);
}

/// 写す文字列にも予算があり、1 回の作り直しは「全部写す」か「何もしない」のどちらかになる。
#[test]
fn html_rebuild_budget_limits_the_strings_it_copies_all_or_nothing() {
    use crate::html::HTML_REBUILD_MAX_HEAP_BYTES;
    let long = "k".repeat(8000);
    let open = format!("<div class=\"{long}\"><div class=\"{long}\"><div class=\"{long}\">");
    let parsed = parse_with_html_tags(1000, &open, "");
    let class = last_root_class(&parsed).expect("a root class");
    let applied: usize = class[1..].parse().expect("r{i}");
    // 行の数ではなく文字列の予算が先に当たり、全部の `<html>` は効かない。
    assert!(applied > 0 && applied < 999, "applied {applied}");
    // 表の文字列の合計は、初めの要素と作り直しの分で、予算を大きくは超えない。
    assert!(
        parsed.elems.heap_bytes() <= HTML_REBUILD_MAX_HEAP_BYTES + 100_000,
        "{}",
        parsed.elems.heap_bytes()
    );
    // 最後の段落の鎖は、根・body・div 3 つ・段落の 6 行で、1 回の作り直しで作った行が続く
    // （途中まで写した鎖ではない）。3 つの div の class は全部残っている。
    let block = parsed.blocks.last().expect("a block");
    let ids = parsed.elems.chain(block.elem).ids();
    assert_eq!(ids.len(), 6);
    for pair in ids[..5].windows(2) {
        assert_eq!(pair[1].index(), pair[0].index() + 1);
    }
    for id in &ids[2..5] {
        assert_eq!(parsed.elems.get(*id).class.as_deref(), Some(long.as_str()));
    }
    // 文字列が収まる分の作り直しは、`<html>` の数が多くても、そこで止まる。
    let more = parse_with_html_tags(5000, &open, "");
    assert_eq!(last_root_class(&more), last_root_class(&parsed));
}

/// 表が行の数の上限に届いたあとは、行を足さず、子の要素は親の行を持つ。後ろの `<html>` は無視される。
#[test]
fn after_the_row_limit_children_carry_the_parent_row_and_html_is_ignored() {
    use crate::html::ElemTable;
    let mut xhtml = String::from("<html><body>");
    for i in 0..30 {
        xhtml.push_str(&format!("<div class=\"d{i}\"><p>段落 {i}</p></div>"));
    }
    xhtml.push_str("<html class=\"late\"><p>最後</p></body></html>");
    let limit = 20;
    let parsed = ElemTable::with_max_rows_for_test(limit, || parse_chapter(&xhtml, "c.xhtml"));
    // 行は上限で止まり、落ちない。
    assert_eq!(parsed.elems.len(), limit);
    // 上限のあとの段落（と最後の段落）は、div の行を持つ（段落自身の行は作られない）。
    let after = parsed.blocks.last().expect("a block");
    let chain = parsed.elems.chain(after.elem);
    assert_eq!(chain.to_vec().last().expect("leaf").tag, "body");
    assert_eq!(chain.len(), 2);
    // 後ろの `<html class="late">` は無視される。
    assert_eq!(chain.root().class, None);
    // 上限より前の段落は、段落の行を持つ。
    let first = &parsed.blocks[0];
    assert_eq!(
        parsed.elems.chain(first.elem).to_vec().last().unwrap().tag,
        "p"
    );
}
