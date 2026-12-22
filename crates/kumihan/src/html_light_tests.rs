//! 本文だけを作る軽い読みと、関係の一覧を作らない読みが、全部の解析と同じ本文・アンカー・
//! 意味の印・ブロックの文字を返すことを、断片をつないだ入力で確かめる。
//! 入力の作り方は `html_test_inputs.rs` にある（決まった種の乱数なので、毎回同じ入力になる）。

use crate::book::Chapter;
use crate::html::{
    chapter_plain_text, parse_chapter, parse_chapter_anchors, parse_chapter_without_relations,
    Block, ElemRef, Inline, MAX_PATH_ELEMENTS_PER_CHAPTER, MAX_PATH_HEAP_BYTES_PER_CHAPTER,
};
use crate::html_test_inputs::{input, Xorshift};

/// ブロックと行内のうち、字と位置と種類だけを文字にする（関係の一覧は比べない）。
fn shape(blocks: &[Block]) -> Vec<String> {
    let mut out = Vec::new();
    for block in blocks {
        out.push(format!(
            "B {} {:?} {}",
            block.tag,
            block.class,
            block.path.len()
        ));
        for inline in &block.inlines {
            out.push(match inline {
                Inline::Text {
                    text,
                    char_offset,
                    ctx,
                } => format!("T {char_offset} {text:?} {:?} {}", ctx.link, ctx.path.len()),
                Inline::Ruby {
                    base,
                    rt,
                    char_offset,
                    ctx,
                } => format!("R {char_offset} {base:?} {rt:?} {}", ctx.path.len()),
                Inline::Image {
                    src,
                    alt,
                    char_offset,
                    ctx,
                } => format!("I {char_offset} {src:?} {alt:?} {}", ctx.path.len()),
                Inline::Math {
                    markup,
                    text,
                    char_offset,
                    ctx,
                } => format!("M {char_offset} {markup:?} {text:?} {}", ctx.path.len()),
                Inline::Svg {
                    markup,
                    char_offset,
                    ctx,
                } => format!("S {char_offset} {markup:?} {}", ctx.path.len()),
                Inline::Break { char_offset } => format!("BR {char_offset}"),
                Inline::CellEnd { char_offset, ctx } => {
                    format!("CE {char_offset} {}", ctx.path.len())
                }
            });
        }
    }
    out
}

#[test]
fn light_and_relation_free_reads_match_the_full_parse_on_random_fragments() {
    let mut rng = Xorshift(0x9E37_79B9_7F4A_7C15);
    for case in 0..4000 {
        let xhtml = input(&mut rng);
        let chapter = Chapter {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: xhtml.clone(),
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
        assert_eq!(
            shape(&lean.blocks),
            shape(&full.blocks),
            "case {case}: {xhtml:?}"
        );
    }
}

/// ふつうの属性を持つ入れ子の章では、ブロックと行内の経路は、要素の数の上限にも、
/// バイト数の上限にも当たらず、祖先の全部を写す。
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
        assert_eq!(block.path.len(), depth + 3);
        for inline in &block.inlines {
            if let Inline::Text { ctx, .. } = inline {
                assert!(ctx.path.len() >= depth + 3);
            }
        }
    }
}

/// class・id・epub:type を持つ要素が、要素の数の上限まで並んでも、バイト数の上限より先に
/// 要素の数の上限に当たる。数え方と定数を変えたときに、この関係が崩れないことを確かめる。
#[test]
fn element_count_limit_is_reached_before_the_byte_limit_for_ordinary_elements() {
    let mut element = ElemRef::new("section");
    element.class = Some("c".repeat(32));
    element.id = Some("i".repeat(32));
    element.epub_type = Some("e".repeat(32));
    let per_element = element.heap_bytes();
    assert!(
        per_element * MAX_PATH_ELEMENTS_PER_CHAPTER <= MAX_PATH_HEAP_BYTES_PER_CHAPTER,
        "{per_element} bytes per element"
    );
    // 空の値の属性は、値の確保がなくても、1 組ごとに入れ物の分だけ数える。
    let mut plain = ElemRef::new("div");
    let before = plain.heap_bytes();
    plain.attrs.push(("a".to_string(), String::new()));
    assert!(plain.heap_bytes() >= before + 48);
}
