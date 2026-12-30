//! 字の出どころの表と、数えるための木が、本文の読みと合うことを確かめる。
#![allow(dead_code, reason = "章の例の表は、ほかのテストと同じファイルを読む")]

use super::*;

include!("../../tests/html-cases/cases.rs");

/// 乱数の章に並べる欠片。閉じない要素と、本文が足したり除いたりする物を混ぜる。
const PIECES: &[&str] = &[
    "<p>",
    "</p>",
    "<div>",
    "</div>",
    "<span id=\"s\">",
    "</span>",
    "<b>",
    "</b>",
    "字",
    "あい",
    "ab",
    " ",
    "\n",
    "\t",
    "&amp;",
    "&#x3000;",
    "\u{3000}",
    "😀",
    "<br/>",
    "<br>",
    "</br>",
    "<hr/>",
    "<img src=\"a.png\"/>",
    "<img/>",
    "<ruby>",
    "</ruby>",
    "<rt>",
    "</rt>",
    "<rp>",
    "<rb>",
    "<rtc>",
    "<!-- c -->",
    "<![CDATA[x<y]]>",
    "<template>",
    "</template>",
    "<q>",
    "</q>",
    "<wbr/>",
    "<input value=\"v\"/>",
    "<table>",
    "<tr>",
    "<td>",
    "</td>",
    "</tr>",
    "</table>",
    "<pre>",
    "</pre>",
    "<h1>",
    "</h1>",
    "<body>",
    "</body>",
    "<html>",
    "</html>",
    "<math><mi>x</mi></math>",
    "<svg><text>t</text></svg>",
    "<epub:switch><epub:default>d</epub:default></epub:switch>",
    "<epub:trigger/>",
    "<script>s</script>",
    "<style>p{}</style>",
    "<video poster=\"p.png\">",
    "</video>",
    "<",
    "<!DOCTYPE html>",
];

fn random_chapters(count: usize) -> impl Iterator<Item = String> {
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = move |bound: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % bound as u64) as usize
    };
    (0..count).map(move |_| {
        let body: String = (0..1 + next(16))
            .map(|_| PIECES[next(PIECES.len())])
            .collect();
        match next(4) {
            0 => body,
            1 => format!("<body>{body}</body>"),
            _ => format!("<html><head><title>t</title></head><body>{body}</body></html>"),
        }
    })
}

fn all_inputs() -> impl Iterator<Item = String> {
    cases()
        .into_iter()
        .map(|c| format!("<html><body>{}</body></html>", c.body))
        .chain(raw_cases().into_iter().map(|c| c.xhtml))
        .chain(
            SPLIT_RUBY
                .iter()
                .map(|body| format!("<html><body>{body}</body></html>")),
        )
        .chain(random_chapters(10_000))
}

/// 閉じる所でいくつもの行内に分かれるルビ。
const SPLIT_RUBY: &[&str] = &[
    "<p><ruby>漢\n<br/>\n  字</ruby>後</p>",
    "<p><ruby> 漢<br/> 字 </ruby>後</p>",
    "<p><ruby><br/>\n漢<br/><br/>\n字<br/></ruby>後</p>",
    "<p><ruby>漢\n<br/>\n  字<rt>かんじ</rt></ruby>後</p>",
    "<p><ruby>漢<span>\n\n字</span>\n体</ruby>後</p>",
];

fn traced(xhtml: &str) -> (Vec<char>, Vec<OriginRun>) {
    let mut runs = Vec::new();
    let parsed = parse_chapter_traced(
        xhtml,
        "c.xhtml",
        ParseChapterOpts {
            relations: None,
            build_plain_text: true,
            build_semantics: false,
            build_blocks: false,
            mark_headings: false,
            keep_blocks: false,
            media: None,
            mark_empty: false,
            number_elements: false,
            mark_places: false,
            all_attrs: false,
        },
        Some(&mut runs),
    );
    (parsed.plain_text.chars().collect(), runs)
}

#[test]
fn runs_cover_the_plain_text_without_overlaps() {
    for xhtml in all_inputs() {
        let (plain, runs) = traced(&xhtml);
        assert_eq!(
            plain.iter().collect::<String>(),
            plain_text_of_markup(&xhtml, "c.xhtml"),
            "{xhtml:?}"
        );
        let mut end = 0;
        for run in &runs {
            assert!(run.plain_start >= end || run.plain_len == 0, "{xhtml:?}");
            if run.plain_len > 0 {
                // 続きの間に残る字は、塊の区切りの改行だけ。
                assert!(
                    plain[end..run.plain_start].iter().all(|&c| c == '\n'),
                    "{xhtml:?} {runs:?}"
                );
                end = run.plain_start + run.plain_len;
            }
        }
        assert!(
            plain[end..].iter().all(|&c| c == '\n'),
            "{xhtml:?} {runs:?}"
        );
    }
}

#[test]
fn text_runs_hold_the_characters_of_their_chunk() {
    for xhtml in all_inputs() {
        let (plain, runs) = traced(&xhtml);
        let tree = CountTree::build(&xhtml);
        for run in &runs {
            match run.kind {
                OriginKind::Text => {
                    let chunk = tree.chunk_at(run.src);
                    let chunk = chunk.unwrap_or_else(|| panic!("{xhtml:?} {run:?}"));
                    // 本文の字になる改行とタブは、本文では空白か、空白を保つ要素の中ではそのまま。
                    let text: Vec<char> = tree.chunk_text(chunk, &xhtml).chars().collect();
                    let before =
                        tree.chars_before(chunk, run.src, &xhtml, &mut CharCursor::default());
                    // 区画の中の位置から取り出した字が、本文の同じ所の字と同じ。
                    let held = text.get(before..before + run.plain_len);
                    let kept = plain.get(run.plain_start..run.plain_start + run.plain_len);
                    let same = held.zip(kept).is_some_and(|(held, kept)| {
                        held.iter().zip(kept).all(|(&held, &kept)| {
                            held == kept || (kept == ' ' && "\n\r\t".contains(held))
                        })
                    });
                    assert!(same, "{xhtml:?} {run:?} {held:?} {kept:?}");
                }
                OriginKind::Added | OriginKind::Anchor => {
                    assert_eq!(
                        xhtml.as_bytes().get(run.src),
                        Some(&b'<'),
                        "{xhtml:?} {run:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn the_source_map_points_at_the_same_characters() {
    for xhtml in all_inputs() {
        let (cleaned, map) = prepare_mapped(&xhtml);
        assert_eq!(cleaned, prepare(&xhtml), "{xhtml:?}");
        for (at, byte) in cleaned.bytes().enumerate() {
            assert_eq!(xhtml.as_bytes()[map.source(at)], byte, "{xhtml:?} at {at}");
        }
    }
}

#[test]
fn elements_keep_the_order_of_their_opening_tags() {
    for xhtml in all_inputs() {
        let tree = CountTree::build(&xhtml);
        assert!(
            tree.elements[1..]
                .windows(2)
                .all(|w| w[0].open() < w[1].open()),
            "{xhtml:?}"
        );
        for (index, element) in tree.elements.iter().enumerate().skip(1) {
            assert_eq!(tree.opened_at(element.open()), Some(index), "{xhtml:?}");
            // どの要素も、根から段をたどれる。根の外の要素も、根の子として指せる。
            if index != tree.root {
                assert!(element.parent().is_some(), "{xhtml:?}");
                assert!(!tree.path(index).is_empty(), "{xhtml:?}");
            }
        }
    }
}

#[test]
fn an_unclosed_element_stays_under_the_element_that_closes() {
    let tree = CountTree::build("<html><body><p>a<span>b<b>c</p><p>d</p></body></html>");
    let steps: Vec<(&str, Vec<usize>)> = (1..tree.elements.len())
        .map(|e| {
            (
                tree.elements[e].name.as_str(),
                tree.path(e).iter().map(|s| s.0).collect(),
            )
        })
        .collect();
    assert_eq!(
        steps,
        [
            ("html", vec![]),
            ("body", vec![2]),
            ("p", vec![2, 2]),
            ("span", vec![2, 2, 2]),
            ("b", vec![2, 2, 4]),
            ("p", vec![2, 4]),
        ]
    );
}

#[test]
fn elements_outside_the_root_have_their_own_steps() {
    let xhtml = "<p>a</p>mid<p>b</p>";
    let tree = CountTree::build(xhtml);
    assert_eq!(tree.elements[tree.root].name, "p");
    let second = tree.path(2);
    let mid = (0..tree.chunks.len())
        .find(|&c| tree.chunk_text(c, xhtml) == "mid")
        .map(|c| &tree.chunks[c])
        .expect("chunk between");
    // 根の末尾の区画（段 1）の後ろに続く。
    assert_eq!(mid.step(), 3);
    assert_eq!(second, [(4, None)]);

    let tree = CountTree::build("<meta/>x<html><body/></html>");
    assert_eq!(tree.elements[tree.root].name, "html");
    assert!(tree.path(1)[0].0 >= BEFORE_ROOT_FLOOR);
}

/// 細工した章でも、字句を読む量と、字の位置を数えるために読み直す量は、章の長さに比例する。
#[test]
fn crafted_chapters_are_read_an_amount_that_grows_with_their_length() {
    type Make = fn(usize) -> String;
    let chapters: [(&str, Make); 10] = [
        ("deep", |n| "<div>字".repeat(n)),
        ("unclosed", |n| "<span>字<p>".repeat(n)),
        ("long attribute", |n| {
            format!("<p title=\"{}\">字</p>", "a".repeat(n * 8))
        }),
        ("comments", |n| "字<!-- c -->".repeat(n)),
        ("cdata", |n| "<![CDATA[x]]>&amp;".repeat(n)),
        ("comments in a quote", |n| {
            format!("<p t=\"x>{}\">y</p>", "a<!---->".repeat(n))
        }),
        ("switches", |n| {
            "字<<epub:switch><epub:default>d</epub:default></epub:switch>".repeat(n)
        }),
        ("stray closes", |n| "字</p></span>".repeat(n)),
        ("cdata with breaks", |n| {
            format!("<p><![CDATA[{}]]></p>", "和\n".repeat(n))
        }),
        ("cdata in pre", |n| {
            format!("<pre><![CDATA[{}]]></pre>", "a\r\n".repeat(n))
        }),
    ];
    for (name, make) in chapters {
        let read = |n: usize| {
            let xhtml = format!("<html><body>{}</body></html>", make(n));
            take_scanned();
            take_read();
            let (_, runs) = traced(&xhtml);
            let tree = CountTree::build(&xhtml);
            let mut cursor = CharCursor::default();
            for run in runs.iter().filter(|r| r.kind == OriginKind::Text) {
                if let Some(chunk) = tree.chunk_at(run.src) {
                    tree.chars_before(chunk, run.src, &xhtml, &mut cursor);
                }
            }
            (take_scanned() + take_read(), xhtml.len())
        };
        let (small, small_len) = read(2_000);
        let (large, large_len) = read(8_000);
        assert!(
            large * small_len <= (small + small_len) * large_len * 3 / 2,
            "{name}: {small} for {small_len}, {large} for {large_len}"
        );
    }
}
