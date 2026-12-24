//! 見出しから作る目次が、控え（`tests/heading-table/table.txt`）と同じであること。
//! 書き直しは `UPDATE_HEADING_TABLE=1` を付ける。

use std::path::PathBuf;

/// 単体 HTML の `<body>` の中身。
const CASES: &[(&str, &str)] = &[
    ("same-text-before", "<p>序を読む前に、1 を見る。</p><h1>序</h1><p>本文</p><h2>1</h2><p>本文</p>"),
    ("same-heading-twice", "<h1>章</h1><p>章の一</p><h1>章</h1><p>章の二</p><h1>章</h1>"),
    ("missed-then-found", "<h1><img src=\"a.png\" alt=\"扉\"/>章</h1><p>章</p><h2>節</h2>"),
    ("image-only", "<p>前</p><h1><img src=\"t.png\" alt=\"扉\"/></h1><p>扉の後</p>"),
    ("image-only-at-end", "<p>前</p><h1><img src=\"t.png\" alt=\"扉\"/></h1>"),
    ("div-inside", "<p>第一章</p><h1>第一章<div>はじめに</div></h1><p>本文</p>"),
    ("div-first", "<h1>\n  <div>\n    <span>第一章</span>\n  </div>\n</h1><p>本文</p>"),
    ("leading-space", "<p>前</p><h1> \u{3000}章 </h1>"),
    ("unclosed", "<p>前</p><h1>一章<p>本文一</p><p>本文二</p>"),
    ("unclosed-then-next", "<h1>一章<p>本文一</p><h2>節</h2><p>本文二</p>"),
    ("mismatched-close", "<h1>一章</h2><p>本文</p><h2>節</h3><p>本文</p>"),
    ("close-of-lower-level", "<h1>一<h4>小</h4>二</h1><p>本文</p>"),
    ("in-template", "<template><h1>雛形</h1></template><p>前</p><h1>章</h1>"),
    ("in-switch", "<epub:switch><epub:case required-namespace=\"urn:x\"><h1>枝</h1></epub:case><epub:default><h1>既定</h1></epub:default></epub:switch>"),
    ("in-comment", "<!-- <h1>旧</h1> --><p>旧</p><h1>章</h1>"),
    ("empty", "<p>前</p><h1></h1><h2> </h2><h1/><h2>章</h2>"),
    ("note-mark", "<p>章1</p><h1>章<sup><a href=\"#n\">1</a></sup></h1><p>本文</p>"),
    ("ruby", "<p>漢字</p><h1><ruby>漢<rp>(</rp><rt>かん</rt><rp>)</rp></ruby>字</h1>"),
    ("br", "<p>第一章</p><h1>第一章<br/>始まり</h1>"),
    ("math", "<p>式x</p><h1>式<math><mi>x</mi></math></h1>"),
    ("math-alttext", "<h1><math alttext=\"E=mc2\"><mi>E</mi></math>の話</h1>"),
    ("svg", "<p>章</p><h1><svg><text>図</text></svg>章</h1>"),
    ("svg-only", "<p>前</p><h1><svg><title>図の題</title></svg></h1><p>後</p>"),
    ("heading-inside-svg", "<svg><foreignObject><h1>図の中</h1></foreignObject></svg><h1>章</h1>"),
    ("prefixed", "<p>章</p><h:h1>章</h:h1>"),
    ("in-rule-and-table", "<hr/><table><tr><td><h2>表の中</h2></td></tr></table><hr/><h3>後</h3>"),
    ("cdata", "<p>a</p><h1><![CDATA[a<b]]></h1>"),
];

#[test]
fn the_heading_toc_does_not_change() {
    let mut actual = String::new();
    for (name, body) in CASES {
        let html = format!("<html><body>{body}</body></html>");
        let book = crate::formats::parse_html_book(&html, "hint").unwrap();
        let plain: Vec<char> = crate::book::chapter_plain_text(&book.chapters[0])
            .chars()
            .collect();
        actual.push_str(&format!(
            "## {name}\n  本文 {:?}\n",
            String::from_iter(&plain)
        ));
        for entry in &book.toc {
            let at = entry.char_offset.map(|o| {
                let start = o.get().min(plain.len());
                let end = (start + 4).min(plain.len());
                format!("{} {:?}", o.get(), String::from_iter(&plain[start..end]))
            });
            actual.push_str(&format!(
                "  {} {:?} {}\n",
                entry.level,
                entry.label,
                at.as_deref().unwrap_or("-")
            ));
        }
    }
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/heading-table/table.txt");
    if std::env::var_os("UPDATE_HEADING_TABLE").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &actual).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path).expect("the baseline table exists");
    assert_eq!(
        actual, expected,
        "the heading table differs from the baseline"
    );
}

/// 本文の読みと目次の読みは、同じ下ごしらえ済みの字の同じバイト位置を数える。
#[test]
fn both_readings_count_the_same_bytes() {
    use crate::html::{heading_positions, parse_chapter, prepare, Node, Nodes};
    for (name, body) in CASES {
        // 除かれるコメントと `template` を前に置いて、位置がずれた字でも合うことを見る。
        let xhtml =
            format!("<html><body><!-- x --><template><p>t</p></template>{body}</body></html>");
        let cleaned = prepare(&xhtml);
        let starts: Vec<usize> = Nodes::new(&cleaned)
            .filter_map(|node| match node {
                Node::Open(open)
                    if matches!(open.local(), "h1" | "h2" | "h3") && !open.self_closing =>
                {
                    Some(open.start)
                }
                _ => None,
            })
            .collect();
        for (tag, _) in heading_positions(&xhtml, "c.xhtml") {
            assert!(starts.contains(&tag), "{name}: {tag} {starts:?}");
        }
        // 本文だけの読みは、見出しの位置を控えない。
        assert!(
            parse_chapter(&xhtml, "c.xhtml").headings.is_empty(),
            "{name}"
        );
    }
}
