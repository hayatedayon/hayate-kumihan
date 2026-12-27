//! 目次（EPUB 3 の nav と EPUB 2 の NCX）の読みが、控え（`tests/toc-table/table.txt`）と同じであること。
//! 壊れた形も含む。書き直しは `UPDATE_TOC_TABLE=1` を付ける。

use std::path::PathBuf;

use crate::package::{parse_nav_document, parse_ncx};

type Entries = Vec<(String, String, usize, Option<String>)>;

/// nav の章。`body` を `<body>` の中身にする。
const NAV: &[(&str, &str)] = &[
    ("nested", r#"<nav epub:type="toc"><ol><li><a href="a.xhtml">一章</a><ol><li><a href="a.xhtml#s">節</a></li></ol></li><li><a href="b.xhtml">二章</a></li></ol></nav>"#),
    ("typed", r#"<nav epub:type="landmarks"><ol><li><a epub:type="bodymatter" href="a.xhtml">本文</a></li></ol></nav><nav epub:type="page-list"><ol><li><a href="a.xhtml#p1">1</a></li></ol></nav><nav epub:type="toc"><ol><li><a href="a.xhtml">一章</a></li></ol></nav>"#),
    ("untyped-nav", r#"<p><a href="x.xhtml">外</a></p><nav><ol><li><a href="a.xhtml">一章</a></li></ol></nav>"#),
    ("no-nav", r#"<ul><li><a href="a.xhtml">一章</a></li></ul>"#),
    ("no-list", r#"<nav epub:type="toc"><a href="a.xhtml">一章</a></nav>"#),
    ("comment-item", r#"<nav epub:type="toc"><ol><!-- <li><a href="old.xhtml">消した章</a></li> --><li><a href="a.xhtml">一章</a></li></ol></nav>"#),
    ("comment-close-nav", r#"<nav epub:type="toc"><ol><!-- </nav> --><li><a href="a.xhtml">一章</a></li></ol></nav>"#),
    ("comment-nav-before", r#"<!-- <nav epub:type="toc"><a href="old.xhtml">古い</a></nav> --><nav epub:type="toc"><ol><li><a href="a.xhtml">一章</a></li></ol></nav>"#),
    ("attr-gt", r#"<nav epub:type="toc"><ol><li><a title="a>b" href="a.xhtml">一章</a></li></ol></nav>"#),
    ("attr-gt-nav", r#"<nav title="a>b" epub:type="toc"><ol><li><a href="a.xhtml">一章</a></li></ol></nav>"#),
    ("ruby", r#"<nav epub:type="toc"><ol><li><a href="a.xhtml"><ruby>漢<rp>(</rp><rt>かん</rt><rp>)</rp></ruby>字の章</a></li></ol></nav>"#),
    ("image-only", r#"<nav epub:type="toc"><ol><li><a href="a.xhtml"><img src="t.png" alt="扉"/></a></li></ol></nav>"#),
    ("image-and-text", r#"<nav epub:type="toc"><ol><li><a href="a.xhtml">第<img src="1.png" alt="一"/>章</a></li></ol></nav>"#),
    ("br", r#"<nav epub:type="toc"><ol><li><a href="a.xhtml">第一章<br/>始まり</a></li></ol></nav>"#),
    ("spaces", "<nav epub:type=\"toc\"><ol><li><a href=\"a.xhtml\">\n  第一章\u{3000}<span>始まり</span>\n </a></li></ol></nav>"),
    ("entities", r#"<nav epub:type="toc"><ol><li><a href="a.xhtml?x=1&amp;y=2">A &amp; B &#x4E00;</a></li></ol></nav>"#),
    ("cdata", r#"<nav epub:type="toc"><ol><li><a href="a.xhtml">前<![CDATA[<中>]]>後</a></li></ol></nav>"#),
    ("script-in-link", r#"<nav epub:type="toc"><ol><li><a href="a.xhtml">一章<script>var x = "<b>";</script></a></li></ol></nav>"#),
    ("template", r#"<nav epub:type="toc"><ol><template><li><a href="t.xhtml">雛形</a></li></template><li><a href="a.xhtml">一章</a></li></ol></nav>"#),
    ("uppercase", r#"<NAV EPUB:TYPE="toc"><OL><LI><A HREF="a.xhtml">一章</A></LI></OL></NAV>"#),
    ("close-with-space", r#"<nav epub:type="toc"><ol><li><a href="a.xhtml">一章</a ></li></ol ></nav >"#),
    ("unclosed-a", r#"<nav epub:type="toc"><ol><li><a href="a.xhtml">一章</li><li><a href="b.xhtml">二章</a></li></ol></nav>"#),
    ("self-closing-a", r#"<nav epub:type="toc"><ol><li><a href="a.xhtml"/>字<a href="b.xhtml">二章</a></li></ol></nav>"#),
    ("a-without-href", r#"<nav epub:type="toc"><ol><li><a>見出し</a><ol><li><a href="a.xhtml">節</a></li></ol></li></ol></nav>"#),
    ("empty-label", r#"<nav epub:type="toc"><ol><li><a href="a.xhtml"> </a></li><li><a href="">空</a></li></ol></nav>"#),
    ("unclosed-nav", r#"<nav epub:type="toc"><ol><li><a href="a.xhtml">一章</a></li>"#),
    ("after-toc", r#"<nav epub:type="toc"><ol><li><a href="a.xhtml">一章</a></li></ol></nav><p><a href="x.xhtml">外</a></p>"#),
    ("lone-lt", r#"<nav epub:type="toc"><ol><li><a href="a.xhtml">a < b の章</a></li></ol></nav>"#),
    ("unclosed-quote", r#"<nav epub:type="toc"><ol><li><a class="x href="a.xhtml">一章</a></li><li><a href="b.xhtml">二章</a></li></ol></nav>"#),
    ("prefixed", r#"<h:nav epub:type="toc"><h:ol><h:li><h:a href="a.xhtml"><h:ruby>漢<h:rt>かん</h:rt></h:ruby>字<h:br/>の章<h:img src="t.png" alt="扉"/></h:a></h:li></h:ol></h:nav>"#),
    ("alt-entities", r#"<nav epub:type="toc"><ol><li><a href="a.xhtml"><img src="t.png" alt="a &amp;amp; &amp;lt;b"/></a></li></ol></nav>"#),
    ("unclosed-a-before-list", r#"<nav epub:type="toc"><ol><li><a href="1">一<ol><li><a href="2">二</a></li></ol></li></ol></nav>"#),
];

/// NCX。`navMap` の中身にする。
const NCX: &[(&str, &str)] = &[
    ("nested", r#"<navPoint><navLabel><text>一章</text></navLabel><content src="a.html"/><navPoint><navLabel><text>節</text></navLabel><content src="a.html#s"/></navPoint></navPoint><navPoint><navLabel><text>二章</text></navLabel><content src="b.html"/></navPoint>"#),
    ("comment", r#"<!-- <navPoint><navLabel><text>消した章</text></navLabel><content src="old.html"/></navPoint> --><navPoint><navLabel><text>一章</text></navLabel><content src="a.html"/></navPoint>"#),
    ("comment-in-text", r#"<navPoint><navLabel><text>一<!-- a>b -->章</text></navLabel><content src="a.html"/></navPoint>"#),
    ("cdata", r#"<navPoint><navLabel><text><![CDATA[A & B <1>]]></text></navLabel><content src="a.html"/></navPoint>"#),
    ("attr-gt", r#"<navPoint id="a>b"><navLabel><text>一章</text></navLabel><content id="c>d" src="a.html"/></navPoint>"#),
    ("entities", r#"<navPoint><navLabel><text>A &amp; B &#19968;</text></navLabel><content src="a.html?x=1&amp;y=2"/></navPoint>"#),
    ("tags-in-text", r#"<navPoint><navLabel><text>第<b>一</b>章</text></navLabel><content src="a.html"/></navPoint>"#),
    ("no-content", r#"<navPoint><navLabel><text>一章</text></navLabel><navPoint><navLabel><text>節</text></navLabel><content src="a.html"/></navPoint></navPoint>"#),
    ("no-text", r#"<navPoint><content src="a.html"/></navPoint>"#),
    ("self-closing", r#"<navPoint/><navPoint><navLabel><text/><text>一章</text></navLabel><content src="a.html"/></navPoint>"#),
    ("unclosed-point", r#"<navPoint><navLabel><text>一章</text></navLabel><content src="a.html"/><navPoint><navLabel><text>二章</text></navLabel><content src="b.html"/></navPoint>"#),
    ("uppercase", r#"<NAVPOINT><NAVLABEL><TEXT>一章</TEXT></NAVLABEL><CONTENT SRC="a.html"/></NAVPOINT>"#),
    ("bad-characters", "<navPoint><navLabel><text>a < b &nope; & c</text></navLabel><content src=\"a.html\"></navPoint>"),
    ("prefixed", r#"<ncx:navPoint><ncx:navLabel><ncx:text>一章</ncx:text></ncx:navLabel><ncx:content src="a.html"/><ncx:navPoint><ncx:navLabel><ncx:text>節</ncx:text></ncx:navLabel><ncx:content src="a.html#s"/></ncx:navPoint></ncx:navPoint>"#),
];

fn lines(out: &mut String, entries: &Entries) {
    for (label, href, level, epub_type) in entries {
        out.push_str(&format!("  {level} {label:?} {href:?}"));
        if let Some(t) = epub_type {
            out.push_str(&format!(" type={t:?}"));
        }
        out.push('\n');
    }
}

#[test]
fn the_table_of_contents_reading_does_not_change() {
    let mut actual = String::new();
    for (name, body) in NAV {
        let nav = format!(
            "<?xml version=\"1.0\"?><html xmlns:epub=\"http://www.idpf.org/2007/ops\"><head><title>t</title></head><body>{body}</body></html>"
        );
        actual.push_str(&format!("## nav {name}\n"));
        let lists = parse_nav_document(&nav);
        lines(&mut actual, &lists.toc);
        for (kind, entries) in [
            ("landmarks", lists.landmarks),
            ("page-list", lists.page_list),
        ] {
            if !entries.is_empty() {
                actual.push_str(&format!(" {kind}\n"));
                lines(&mut actual, &entries);
            }
        }
    }
    for (name, map) in NCX {
        let ncx = format!(
            "<?xml version=\"1.0\"?><ncx><docTitle><text>本の題</text></docTitle><navMap>{map}</navMap></ncx>"
        );
        actual.push_str(&format!("## ncx {name}\n"));
        lines(&mut actual, &parse_ncx(&ncx));
    }
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/toc-table/table.txt");
    if std::env::var_os("UPDATE_TOC_TABLE").is_some() {
        std::fs::write(&path, &actual).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path).expect("the baseline file exists");
    assert_eq!(
        actual, expected,
        "the table of contents differs from the baseline"
    );
}

/// 壊れた形を並べた目次も、読む量は長さに比例する。時間は測らない。
#[test]
fn a_table_of_contents_of_broken_tags_is_read_in_proportion_to_its_length() {
    for piece in [
        "<nav>",
        "<nav epub:type=\"toc\">",
        "<nav><ol><li><a href=\"x\">a",
        "<a href=\"x\"><img alt=\"a\">",
        "<a t=\">",
        "<!--",
        "<![CDATA[",
        "<template>",
        "<navPoint><text>",
        "<navPoint></text>a",
        "<content src=x>",
    ] {
        let src = piece.repeat(2_000);
        crate::html::take_scanned();
        parse_nav_document(&src);
        parse_ncx(&src);
        let work = crate::html::take_scanned();
        assert!(work <= 30 * src.len(), "{piece}: {work}");
    }
}
