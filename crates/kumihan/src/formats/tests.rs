// ---- markup_inline: 深さと作業量の上限を置く前の実装と、普通の入力で同じ出力になること ----

/// 一時のフォルダ。テストが終わる（落ちたときも）と中身ごと消す。名前に実行の番号を入れるので、
/// 同時に走るテストや前の実行の残りと混ざらない。
struct TestDir(std::path::PathBuf);

impl TestDir {
    fn new(tag: &str) -> TestDir {
        let dir = std::env::temp_dir().join(format!("hayate-formats-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        TestDir(dir)
    }
}

impl std::ops::Deref for TestDir {
    type Target = std::path::Path;
    fn deref(&self) -> &std::path::Path {
        &self.0
    }
}

impl AsRef<std::path::Path> for TestDir {
    fn as_ref(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(feature = "markup")]
fn markup_inline_reference(text: &str, kind: MarkupKind) -> String {
    let mut out = String::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let rest: String = chars[i..].iter().collect();
        let mut handled = false;
        if kind == MarkupKind::Tex && chars[i] == '\\' {
            for (command, tag) in [
                ("textbf", "strong"),
                ("emph", "em"),
                ("textit", "em"),
                ("texttt", "code"),
                ("underline", "u"),
            ] {
                if let Some(inner) = tex_arg(&rest, command) {
                    let consumed = rest.find('}').map(|p| p + 1).unwrap_or(rest.len());
                    out.push_str(&format!(
                        "<{tag}>{}</{tag}>",
                        markup_inline_reference(&inner, kind)
                    ));
                    i += rest[..consumed].chars().count();
                    handled = true;
                    break;
                }
            }
            if handled {
                continue;
            }
            // Unknown command: drop the command name, keep a
            // braced argument as plain text.
            let name_len = rest[1..]
                .chars()
                .take_while(|c| c.is_ascii_alphabetic())
                .count();
            if name_len > 0 {
                let after: String = rest.chars().skip(1 + name_len).collect();
                if let Some(inner) = after
                    .strip_prefix('{')
                    .and_then(|s| s.rfind('}').map(|end| s[..end].to_string()))
                {
                    out.push_str(&markup_inline_reference(&inner, kind));
                    i += 1 + name_len + inner.chars().count() + 2;
                } else {
                    i += 1 + name_len;
                }
                continue;
            }
        }
        for (marker, tag) in [("**", "strong"), ("``", "code"), ("*", "em")] {
            let found = rest
                .strip_prefix(marker)
                .and_then(|tail| tail.find(marker).filter(|end| *end > 0));
            if let Some(end) = found {
                let inner = &rest[marker.len()..marker.len() + end];
                if !inner.contains('\n') {
                    out.push_str(&format!("<{tag}>{}</{tag}>", escape_html(inner)));
                    i += marker.len() + inner.chars().count() + marker.len();
                    handled = true;
                    break;
                }
            }
        }
        if handled {
            continue;
        }
        out.push_str(&escape_html(&chars[i].to_string()));
        i += 1;
    }
    out
}

#[cfg(feature = "markup")]
#[test]
fn markup_inline_matches_the_reference_on_small_inputs() {
    // 記号の組み合わせを総当たりする（長さ 8 まで、約 8 万通り）。
    let alphabet = ['\\', '{', '}', '*', 'a', ' ', 'é', '`'];
    let mut count = 0usize;
    let mut buf = Vec::new();
    fn go(buf: &mut Vec<usize>, alphabet: &[char], left: usize, count: &mut usize) {
        let text: String = buf.iter().map(|&i| alphabet[i]).collect();
        // 変更前は、`{` と `}` の対応を取らず、1 行に `}` が 2 つ以上あると同じ文字列を
        // 繰り返し出した（直した）。突き合わせるのは、`{…}` が高々 1 組で対応の取れた入力と、
        // TeX 以外の記法。
        let pairs = brace_matches(&text).len();
        let braces_agree =
            pairs <= 1 && text.matches('{').count() == pairs && text.matches('}').count() == pairs;
        for kind in [MarkupKind::Tex, MarkupKind::Org] {
            if kind == MarkupKind::Tex && !braces_agree {
                continue;
            }
            assert_eq!(
                markup_inline(&text, kind),
                markup_inline_reference(&text, kind),
                "{text:?} {kind:?}"
            );
        }
        *count += 1;
        if left == 0 {
            return;
        }
        for i in 0..alphabet.len() {
            buf.push(i);
            go(buf, alphabet, left - 1, count);
            buf.pop();
        }
    }
    go(&mut buf, &alphabet, 6, &mut count);
    assert!(count > 100_000);
    for text in [
        r"\textbf{太字} です。",
        r"\section{見出し} 本文 *em* **strong** ``code``",
        "日本語の *強調* と **太字** と ``等幅`` の段落。",
    ] {
        for kind in [MarkupKind::Tex, MarkupKind::Org] {
            assert_eq!(
                markup_inline(text, kind),
                markup_inline_reference(text, kind)
            );
        }
    }
}

#[cfg(feature = "markup")]
#[test]
fn tex_commands_use_the_matching_brace() {
    let tex = |t: &str| markup_inline(t, MarkupKind::Tex);
    assert_eq!(
        tex(r"\textbf{太字} と \emph{強調} と \texttt{code} です。"),
        "<strong>太字</strong> と <em>強調</em> と <code>code</code> です。"
    );
    assert_eq!(
        tex(r"\textbf{a \textit{b} c} d"),
        "<strong>a <em>b</em> c</strong> d"
    );
    assert_eq!(tex(r"\unknown{引数} と \other{x}"), "引数 と x");
    assert_eq!(tex(r"\textbf{閉じない"), "{閉じない");
}

#[cfg(feature = "markup")]
#[test]
fn nested_tex_commands_stay_linear() {
    crate::test_scaling::assert_not_quadratic("入れ子の TeX の命令", 10_000, |depth| {
        let text = format!("{}x{}", "\\textbf{".repeat(depth), "}".repeat(depth));
        let start = crate::test_scaling::Stopwatch::start();
        let out = markup_inline(&text, MarkupKind::Tex);
        let took = start.elapsed();
        assert!(out.len() < text.len() * 8, "{} バイト", out.len());
        took
    });
    let begins = "\\begin{".repeat(60_000);
    let out = markup_inline(&begins, MarkupKind::Tex);
    assert!(out.len() < begins.len() * 8, "{} バイト", out.len());
}

#[cfg(feature = "mobi")]
#[test]
fn pml_meta_value_cut_inside_a_multibyte_char_does_not_panic() {
    // 8192 バイトの上限が 3 バイト文字の途中に当たる。
    let pml = format!("{}title=\"題\"", "あ".repeat(2731));
    assert!(super::pml_meta_value(&pml, "title").is_none());
    assert_eq!(
        super::pml_meta_value("title=\"題\"", "title").as_deref(),
        Some("題")
    );
}

#[cfg(feature = "comic")]
#[test]
fn cbt_tar_comic_and_gzip() {
    // Self-generated tar with ComicInfo + two pages.
    fn tar_entry(name: &str, data: &[u8]) -> Vec<u8> {
        let mut header = vec![0u8; 512];
        header[..name.len()].copy_from_slice(name.as_bytes());
        header[100..108].copy_from_slice(b"0000644\0");
        header[108..116].copy_from_slice(b"0000000\0");
        header[116..124].copy_from_slice(b"0000000\0");
        header[124..136].copy_from_slice(format!("{:011o}\0", data.len()).as_bytes());
        header[136..148].copy_from_slice(b"00000000000\0");
        header[156] = b'0';
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        for b in &mut header[148..156] {
            *b = b' ';
        }
        let sum: u32 = header.iter().map(|b| u32::from(*b)).sum();
        header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        let mut out = header;
        out.extend_from_slice(data);
        out.resize(out.len().div_ceil(512) * 512, 0);
        out
    }
    let png = b"\x89PNG\r\n\x1a\n";
    let mut tar = Vec::new();
    tar.extend(tar_entry(
        "ComicInfo.xml",
        "<ComicInfo><Title>自前漫画</Title><Manga>No</Manga></ComicInfo>".as_bytes(),
    ));
    tar.extend(tar_entry("p2.webp", png));
    tar.extend(tar_entry("p1.avif", png));
    tar.extend(vec![0u8; 1024]);
    let book = parse_cbt_book(&tar, Path::new("comic.cbt")).unwrap();
    assert_eq!(book.title, "自前漫画");
    assert!(book.fixed_layout);
    assert_eq!(book.fixed_layout_pages.len(), 2);
    assert_eq!(book.fixed_layout_pages[0].href, "p1.avif");
    assert_eq!(
        book.page_progression,
        crate::book::PageProgressionDirection::Ltr
    );
    // Gzip variant.
    use std::io::Write as _;
    let mut gz = Vec::new();
    flate2::write::GzEncoder::new(&mut gz, flate2::Compression::default())
        .write_all(&tar)
        .unwrap();
    let book = parse_cbt_book(&gz, Path::new("comic.cbt.gz")).unwrap();
    assert_eq!(book.fixed_layout_pages.len(), 2);
    assert!(parse_cbt_book(b"not a tar", Path::new("x.cbt")).is_err());
}

#[cfg(feature = "mobi")]
#[test]
fn ereader_pdb_pml_book() {
    // Self-generated DRM-free eReader PDB: zlib PML text,
    // one PNG image record, metadata + footnote records.
    use std::io::Write as _;
    let zlib = |data: &[u8]| -> Vec<u8> {
        let mut out = Vec::new();
        flate2::write::ZlibEncoder::new(&mut out, flate2::Compression::default())
            .write_all(data)
            .unwrap();
        out
    };
    let pml = "\\vTITLE=\"自前eReader\" AUTHOR=\"自前 太郎\"\\v\n\
               \\x第一章\\x\n朝が\\B来た\\B。\\Fn=\"n1\"1\\Fn\n\n\
               \\m=\"cover.png\"\n\\x第二章\\x\n海が\\i見えた\\i。\n";
    let png = b"\x89PNG\r\n\x1a\n";
    let mut image_record = Vec::new();
    image_record.extend_from_slice(b"PNG ");
    let mut name = b"cover.png".to_vec();
    name.resize(32, 0);
    image_record.extend_from_slice(&name);
    image_record.resize(58, 0);
    image_record.extend_from_slice(&1u16.to_be_bytes());
    image_record.extend_from_slice(&1u16.to_be_bytes());
    image_record.extend_from_slice(png);
    // Records: 0 header, 1 text, 2 image, 3 metadata,
    // 4 MeTaInFo, 5 footnote ids, 6 footnote text.
    let mut header = vec![0u8; 132];
    let put = |header: &mut Vec<u8>, at: usize, v: u16| {
        header[at..at + 2].copy_from_slice(&v.to_be_bytes());
    };
    put(&mut header, 0, 10); // zlib
    put(&mut header, 6, 2515);
    put(&mut header, 12, 2); // first non-text record
    put(&mut header, 20, 1); // images
    put(&mut header, 24, 1); // metadata present
    put(&mut header, 28, 1); // footnotes
    put(&mut header, 34, 2560);
    put(&mut header, 40, 2); // image start
    put(&mut header, 44, 3); // metadata start
    put(&mut header, 48, 5); // footnote start
    put(&mut header, 50, 7); // sidebar start (none)
    put(&mut header, 52, 6); // last data record
    let metadata = "自前eReader\0自前 太郎\0\0自前出版\0isbn-1\0".as_bytes();
    let records: Vec<Vec<u8>> = vec![
        header,
        zlib(pml.as_bytes()),
        image_record,
        metadata.to_vec(),
        b"MeTaInFo\0".to_vec(),
        b"n1\0".to_vec(),
        zlib("注の本文です。".as_bytes()),
    ];
    let mut out = vec![0u8; 78];
    out[60..68].copy_from_slice(b"PNRdPPrs");
    out[76..78].copy_from_slice(&(records.len() as u16).to_be_bytes());
    let mut offset = 78 + records.len() * 8 + 2;
    for record in &records {
        out.extend((offset as u32).to_be_bytes());
        out.extend([0, 0, 0, 1]);
        offset += record.len();
    }
    out.extend([0, 0]);
    for record in &records {
        out.extend(record);
    }
    let book = parse_pdb_book(&out, "hint").unwrap();
    assert_eq!(book.title, "自前eReader");
    assert_eq!(book.metadata.creators, vec!["自前 太郎"]);
    assert_eq!(book.metadata.publisher.as_deref(), Some("自前出版"));
    assert_eq!(book.chapters.len(), 2);
    assert_eq!(book.toc.len(), 2);
    assert!(book.chapters[0].xhtml.contains("<strong>来た</strong>"));
    assert!(book.chapters[0].xhtml.contains("cover.png"));
    assert!(book.cover.is_some());
    assert!(book.chapters[1].xhtml.contains("注の本文です。"));
    // DRM variant is rejected.
    let mut drm = out.clone();
    let header_at = 78 + records.len() * 8 + 2;
    drm[header_at..header_at + 2].copy_from_slice(&260u16.to_be_bytes());
    assert!(parse_pdb_book(&drm, "hint").is_err());
}

#[cfg(feature = "fb2")]
#[test]
fn fbz_book() {
    let dir = TestDir::new("fbz");
    // FBZ: zip holding one .fb2.
    let fbz = dir.join("book.fbz");
    write_zip(
        &fbz,
        &[(
            "book.fb2",
            "<FictionBook><description><title-info><book-title>自前FBZ</book-title></title-info></description><body><section><p>本文です。</p></section></body></FictionBook>".as_bytes(),
        )],
    );
    let book = open_fbz(&fbz).unwrap();
    assert_eq!(book.title, "自前FBZ");
}

#[cfg(feature = "web")]
#[test]
fn a_picture_in_the_webpub_reading_order_is_a_chapter_without_text() {
    let dir = TestDir::new("webpub-picture");
    let manifest = br#"{"metadata":{"title":"w"},"readingOrder":[{"href":"a.xhtml","type":"application/xhtml+xml"},{"href":"img/1.png","type":"image/png"},{"href":"2.jpg"}]}"#;
    let webpub = dir.join("book.webpub");
    write_zip(
        &webpub,
        &[
            ("manifest.json", manifest.as_slice()),
            ("a.xhtml", b"<html><body><p>x</p></body></html>"),
            ("img/1.png", b"\x89PNG-1"),
            ("2.jpg", b"\xff\xd8-2"),
        ],
    );
    let book = open_webpub(&webpub).unwrap();
    assert_eq!(book.chapters.len(), 3);
    for chapter in &book.chapters[1..] {
        assert!(chapter.marks.picture);
        assert_eq!(chapter.marks.added_in, 0);
        assert!(chapter.xhtml.starts_with("<html><body><img src="));
        assert!(book.images.contains_key(&chapter.href), "{}", chapter.href);
    }
}

#[cfg(feature = "web")]
#[test]
fn webpub_book() {
    let dir = TestDir::new("webpub");

    // WebPub: manifest + XHTML chapter + cover.
    let webpub = dir.join("book.webpub");
    write_zip(
        &webpub,
        &[
            (
                "manifest.json",
                r#"{"metadata":{"title":"自前WebPub","author":"自前 太郎","language":"ja","readingProgression":"rtl"},"readingOrder":[{"href":"c1.xhtml","type":"application/xhtml+xml","title":"第一章"}],"resources":[{"href":"cover.png","type":"image/png","rel":"cover"}],"toc":[{"title":"第一章","href":"c1.xhtml"}]}"#.as_bytes(),
            ),
            (
                "c1.xhtml",
                "<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><h1>第一章</h1><p>朝が来た。</p></body></html>".as_bytes(),
            ),
            ("cover.png", b"\x89PNG\r\n\x1a\n"),
        ],
    );
    let book = open_webpub(&webpub).unwrap();
    assert_eq!(book.title, "自前WebPub");
    assert_eq!(book.metadata.creators, vec!["自前 太郎"]);
    assert!(book.vertical);
    assert_eq!(book.toc.len(), 1);
    assert!(book.cover.is_some());
}

#[cfg(feature = "web")]
#[test]
fn a_right_to_left_webpub_follows_the_direction_rule() {
    let dir = TestDir::new("webpub-direction");
    for (i, (language, css, vertical)) in [
        ("ar", "", false),
        ("ja", "", true),
        ("ar", "body { writing-mode: vertical-rl; }", true),
    ]
    .into_iter()
    .enumerate()
    {
        let webpub = dir.join(format!("{i}.webpub"));
        let manifest = format!(
            r#"{{"metadata":{{"title":"x","language":"{language}","readingProgression":"rtl"}},"readingOrder":[{{"href":"c1.xhtml","type":"application/xhtml+xml"}}],"resources":[{{"href":"a.css","type":"text/css"}}]}}"#
        );
        write_zip(
            &webpub,
            &[
                ("manifest.json", manifest.as_bytes()),
                ("c1.xhtml", b"<html><body><p>a</p></body></html>"),
                ("a.css", css.as_bytes()),
            ],
        );
        let book = open_webpub(&webpub).unwrap();
        assert_eq!(book.vertical, vertical, "{i}");
        assert!(book.page_progression.is_rtl(), "{i}");
    }
}

#[cfg(feature = "markup")]
#[test]
fn lightweight_markup_books() {
    // Lightweight markup dialects.
    let rst = parse_markup_book(
        "題名\n====\n\n第一章\n------\n\n本文**太字**です。\n\n- 一つ\n- 二つ\n",
        "hint",
        MarkupKind::RestructuredText,
    )
    .unwrap();
    assert_eq!(rst.title, "題名");
    assert!(rst.chapters[0].xhtml.contains("<strong>太字</strong>"));
    assert!(rst.chapters[0].xhtml.contains("<li>一つ</li>"));
    let org = parse_markup_book(
        "#+TITLE: Org題\n#+AUTHOR: 著者\n* 第一章\n本文です。\n",
        "hint",
        MarkupKind::Org,
    )
    .unwrap();
    assert_eq!(org.title, "Org題");
    assert_eq!(org.metadata.creators, vec!["著者"]);
    let adoc = parse_markup_book(
        "= 題\n\n== 節\n\n本文です。\n",
        "hint",
        MarkupKind::AsciiDoc,
    )
    .unwrap();
    assert_eq!(adoc.title, "題");
    assert!(adoc.chapters[0].xhtml.contains("<h2>節</h2>"));
    let tex = parse_markup_book(
        "\\title{TeX題}\n\\author{著者}\n\\begin{document}\n\\chapter{第一章}\n本文\\textbf{太字}です。\n\\end{document}\n",
        "hint",
        MarkupKind::Tex,
    ).unwrap();
    assert_eq!(tex.title, "TeX題");
    assert!(tex.chapters[0].xhtml.contains("<strong>太字</strong>"));
}

use super::*;
use crate::book::{BookParts, ChapterPart};

#[test]
fn open_bytes_reads_each_format_from_memory() {
    #[cfg(feature = "markup")]
    {
        let md = open_bytes(b"# Heading\n\nBody.", Format::Markdown).unwrap();
        assert!(!md.chapters.is_empty());
    }
    #[cfg(feature = "web")]
    {
        let html = open_bytes(
            "<html><body><p>本文</p></body></html>".as_bytes(),
            Format::Html,
        )
        .unwrap();
        assert!(html.chapters[0].xhtml.contains("本文"));
    }
    #[cfg(feature = "aozora")]
    {
        let aozora = open_bytes("題名\n著者\n\n本文です。".as_bytes(), Format::Aozora).unwrap();
        assert!(!aozora.chapters.is_empty());
    }
    #[cfg(feature = "mobi")]
    {
        let mobi = include_bytes!("../../tests/fixtures/sample.mobi");
        let from_memory = open_bytes(mobi, Format::Mobi).unwrap();
        assert!(!from_memory.chapters.is_empty());
    }
    // Wrong format for the bytes: an error, not a panic.
    assert!(open_bytes(b"plain text", Format::Mobi).is_err());
    assert!(open_bytes(b"plain text", Format::Epub).is_err());
    assert!(open_bytes(b"plain text", Format::Pdf).is_err());
    assert!(open_bytes(b"plain text", Format::Pdb).is_err());
    assert!(open_bytes(b"plain text", Format::Kfx).is_err());
}
use std::io::Write;

#[test]
fn heading_toc_keeps_its_offsets() {
    let html =
        "<html><body><h1>第一章</h1><p>はじめ。</p><h2><ruby>節<rt>ふ</rt></ruby></h2><p>つづき。</p>\
<h2>さいご</h2><p>おわり。</p><h3>第一章</h3><h2></h2><h4>見出しでない</h4></body></html>";
    let book = parse_html_book(html, "hint").unwrap();
    let got: Vec<(&str, usize, Option<usize>)> = book
        .toc
        .iter()
        .map(|e| (e.label.as_str(), e.level, e.at.map(|o| o.get())))
        .collect();
    // ルビの読みは項目名にも本文にも入らない。
    assert_eq!(
        got,
        vec![
            ("第一章", 0, Some(0)),
            ("節", 1, Some(9)),
            ("さいご", 1, Some(16)),
            ("第一章", 2, Some(25)),
        ]
    );
}

#[test]
fn html_book_title_style_toc() {
    let book = parse_html_book(
        "<html><head><title>題名</title><style>p{color:red}</style></head>\
<body><h1>第一章</h1><p>本文です。</p><h2>節</h2><p>続き。</p></body></html>",
        "hint",
    )
    .unwrap();
    assert_eq!(book.title, "題名");
    assert!(book.css.contains("color:red"));
    assert_eq!(book.toc.len(), 2);
    assert_eq!(book.toc[0].label, "第一章");
    assert_eq!(book.toc[0].at, Some(CharOffset::new(0)));
    assert!(book.toc[1].at.unwrap() > CharOffset::new(0));
}

#[cfg(feature = "markup")]
#[test]
fn markdown_book_blocks_and_inline() {
    let book = parse_markdown_book(
"---\ntitle: 題\nauthor: 著者\n---\n# 見出し\n\n**太字**と[リンク](https://example.com)と`code`。\n\n- 一つ\n- 二つ\n\n| 列 | 値 |\n|---|---|\n| a | 1 |\n",
"hint",
).unwrap();
    assert_eq!(book.title, "題");
    assert_eq!(book.metadata.creators, vec!["著者"]);
    let xhtml = &book.chapters[0].xhtml;
    assert!(xhtml.contains("<strong>太字</strong>"));
    assert!(xhtml.contains("<a href=\"https://example.com\">リンク</a>"));
    assert!(xhtml.contains("<li>一つ</li>"));
    assert!(xhtml.contains("<th>列</th>"));
    assert_eq!(book.toc[0].label, "見出し");
}

/// 章の本文を組み、`<hr>` の罫線（細い長方形）の数と、本文の文字を返す。
#[cfg(any(feature = "markup", feature = "mobi"))]
fn rules_and_text(book: &Book) -> (usize, String) {
    let pages = crate::Engine::new()
        .session(book.clone())
        .unwrap()
        .layout(&crate::LayoutSettings::default())
        .unwrap()
        .pages;
    let rules = pages
        .iter()
        .flat_map(|p| &p.items)
        .filter(|i| matches!(i, crate::DisplayItem::Rect(r) if r.rect.height <= 1.0 || r.rect.width <= 1.0))
        .count();
    let text = pages
        .iter()
        .flat_map(|p| &p.items)
        .filter_map(|i| match i {
            crate::DisplayItem::Glyph(g) if !g.annotation() => Some(g.ch),
            _ => None,
        })
        .collect();
    (rules, text)
}

#[cfg(feature = "markup")]
#[test]
fn markdown_thematic_breaks_are_rules_that_add_no_characters() {
    for rule in ["---", "***", "___"] {
        let book = parse_markdown_book(&format!("前の段落\n\n{rule}\n\n後の段落\n"), "hint")
            .unwrap()
            .into_book();
        let xhtml = &book.chapters[0].xhtml;
        assert!(xhtml.contains("<hr/>"), "{rule}: {xhtml}");
        assert_eq!(
            crate::book::chapter_plain_text(&book.chapters[0]),
            "前の段落\n後の段落",
            "{rule}"
        );
        assert_eq!(rules_and_text(&book), (1, "前の段落後の段落".to_string()));
    }
}

#[cfg(feature = "mobi")]
#[test]
fn pml_rule_commands_are_rules_that_add_no_characters() {
    for command in ["\\p", "\\w=\"50%\""] {
        let html = pml_body_html(&format!("前の段落\n\n{command}\n後の段落\n"));
        assert!(html.contains("<hr/>"), "{command}: {html}");
        let book = BookParts {
            chapters: vec![ChapterPart {
                href: "c.xhtml".to_string(),
                xhtml: format!("<html><body>{html}</body></html>").into(),
                linear: true,
                ..Default::default()
            }],
            ..Default::default()
        }
        .into_book();
        assert_eq!(
            crate::book::chapter_plain_text(&book.chapters[0]),
            "前の段落\n後の段落",
            "{command}"
        );
        assert_eq!(rules_and_text(&book), (1, "前の段落後の段落".to_string()));
    }
}

#[cfg(feature = "fb2")]
#[test]
fn fb2_book_sections_and_metadata() {
    let xml = r##"<?xml version="1.0" encoding="utf-8"?>
<FictionBook><description><title-info>
<author><first-name>太郎</first-name><last-name>山田</last-name></author>
<book-title>題名</book-title><lang>ja</lang>
<coverpage><image l:href="#cover.jpg"/></coverpage>
</title-info></description>
<body><section><title><p>第一章</p></title><p>本文<emphasis>強調</emphasis>です。</p></section>
<section><title><p>第二章</p></title><p>続き。</p></section></body>
<binary id="cover.jpg" content-type="image/jpeg">/9j/2Q==</binary>
</FictionBook>"##;
    let book = parse_fb2_book(xml, "hint").unwrap();
    assert_eq!(book.title, "題名");
    assert_eq!(book.metadata.creators, vec!["太郎 山田"]);
    assert_eq!(book.chapters.len(), 2);
    assert_eq!(book.toc.len(), 2);
    assert!(book.chapters[0].xhtml.contains("<em>強調</em>"));
    assert!(book.cover.is_some());
    assert!(book.images.contains_key("cover.jpg"));
}

#[cfg(feature = "mobi")]
#[test]
fn palmdoc_pdb_book() {
    // Self-generated PalmDOC PDB: uncompressed and
    // PalmDOC-compressed variants of the same text.
    let build = |compression: u16, record: &[u8]| -> Vec<u8> {
        let text = "第一段落です。\nSecond paragraph.\n";
        let mut header = vec![0u8; 16];
        header[0..2].copy_from_slice(&compression.to_be_bytes());
        header[4..8].copy_from_slice(&(text.len() as u32).to_be_bytes());
        header[8..10].copy_from_slice(&1u16.to_be_bytes());
        header[10..12].copy_from_slice(&4096u16.to_be_bytes());
        let records: Vec<&[u8]> = vec![&header, record];
        let mut out = vec![0u8; 78];
        out[..9].copy_from_slice("自前PDB".as_bytes());
        out[60..68].copy_from_slice(b"TEXtREAd");
        out[76..78].copy_from_slice(&2u16.to_be_bytes());
        let mut offset = 78 + records.len() * 8 + 2;
        for record in &records {
            out.extend((offset as u32).to_be_bytes());
            out.extend([0, 0, 0, 1]);
            offset += record.len();
        }
        out.extend([0, 0]);
        for record in records {
            out.extend(record);
        }
        out
    };
    let text = "第一段落です。\nSecond paragraph.\n";
    let book = parse_pdb_book(&build(1, text.as_bytes()), "hint").unwrap();
    assert_eq!(book.title, "自前PDB");
    assert!(book.chapters[0].xhtml.contains("第一段落です。"));
    assert!(book.chapters[0].xhtml.contains("Second paragraph."));
    // PalmDOC literal run: length byte then raw bytes.
    let mut compressed = Vec::new();
    for chunk in text.as_bytes().chunks(8) {
        compressed.push(chunk.len() as u8);
        compressed.extend(chunk);
    }
    let book = parse_pdb_book(&build(2, &compressed), "hint").unwrap();
    assert!(book.chapters[0].xhtml.contains("第一段落です。"));
    // Unknown Palm database types error, never panic.
    let mut other = build(1, text.as_bytes());
    other[60..68].copy_from_slice(b"PNRdPPrs");
    assert!(parse_pdb_book(&other, "hint").is_err());
    assert!(parse_pdb_book(b"tiny", "hint").is_err());
}

fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
    let file = std::fs::File::create(path).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    for (name, bytes) in entries {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
}

#[cfg(all(feature = "aozora", feature = "comic"))]
#[test]
fn zip_aozora_with_illustration_and_comic_fallback() {
    let dir = TestDir::new("aozora-comic");
    let aozora = "題名\n著者\n-------------------------------------------------------\n\n-------------------------------------------------------\n本文です。\n［＃挿絵（fig01.png）入る］\n底本：「本」\n入力：誰か\n";
    let path = dir.join("aozora.zip");
    write_zip(
        &path,
        &[
            ("book.txt", aozora.as_bytes()),
            ("fig01.png", b"\x89PNG\r\n\x1a\nbody"),
        ],
    );
    let book = open_zip_book(&path).unwrap();
    assert_eq!(book.title, "題名");
    assert!(book.images.contains_key("fig01.png"));
    // 章の中の画像の URL は、項目の名前をパーセント符号化した相対の参照
    assert!(book.chapters[0].xhtml.contains("src=\"fig01%2Epng\""));

    let comic = dir.join("comic.zip");
    write_zip(&comic, &[("p1.png", b"\x89PNG"), ("p2.png", b"\x89PNG")]);
    let book = open_zip_book(&comic).unwrap();
    assert!(book.fixed_layout);
    assert_eq!(book.fixed_layout_pages.len(), 2);

    let ambiguous = dir.join("ambiguous.zip");
    write_zip(
        &ambiguous,
        &[
            ("a.txt", "ただの文".as_bytes()),
            ("b.txt", "別の文".as_bytes()),
        ],
    );
    assert!(open_zip_book(&ambiguous).is_err());
}

/// `.zip` の見分けは、Hayate Reader・Hayate Library と共有する見本
/// (`tests/vectors/zip-kind.json`) どおり。
#[cfg(feature = "aozora")]
#[test]
fn a_zip_is_told_apart_the_shared_way() {
    use crate::test_vectors::{array, string, vectors, zip_entries};
    let file = vectors("zip-kind");
    let cases = array(&file["cases"], "cases");
    assert!(cases.len() >= 57);
    let dir = std::env::temp_dir().join(format!("hayate-zip-kind-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for case in cases {
        let name = string(&case["name"], "name");
        let path = dir.join("a.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        for (entry, data) in zip_entries(case) {
            if entry.ends_with('/') {
                zip.add_directory(entry.as_str(), options).unwrap();
            } else {
                zip.start_file(entry.as_str(), options).unwrap();
                zip.write_all(&data).unwrap();
            }
        }
        zip.finish().unwrap();
        let label = format!("zip-kind.json: {name}");
        let mut archive =
            zip::ZipArchive::new(std::io::BufReader::new(std::fs::File::open(&path).unwrap()))
                .unwrap();
        let kind = classify_zip(&mut archive).unwrap();
        let expected = &case["reader"];
        match string(&expected["kind"], "kind") {
            "aozora" => {
                assert!(matches!(kind, ZipKind::Aozora(..)), "{label}: {kind:?}");
                let book = open_zip_book(&path).unwrap();
                assert_eq!(book.title, string(&expected["title"], "title"), "{label}");
            }
            "text" => assert!(matches!(kind, ZipKind::Text(..)), "{label}: {kind:?}"),
            "comic" => assert_eq!(kind, ZipKind::Comic, "{label}"),
            "none" => {
                let want = match string(&expected["error"], "error") {
                    "manyTexts" => ZipKind::ManyTexts,
                    "noBook" => ZipKind::NoBook,
                    other => panic!("{label}: 知らない error {other}"),
                };
                assert_eq!(kind, want, "{label}");
                assert!(open_zip_book(&path).is_err(), "{label}");
            }
            other => panic!("{label}: 知らない kind {other}"),
        }
    }
    std::fs::remove_file(dir.join("a.zip")).unwrap();
    std::fs::remove_dir(&dir).unwrap();
}

#[cfg(feature = "web")]
#[test]
fn mhtml_and_warc_parse() {
    let dir = TestDir::new("mhtml-warc");
    // 1x1 PNG, base64.
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    let mhtml = format!(
        "MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=\"BOUNDARY\"\r\n\r\n--BOUNDARY\r\nContent-Type: text/html; charset=\"utf-8\"\r\nContent-Location: https://example.invalid/index.html\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n<html><head><title>=E8=87=AA=E5=89=8D=E3=81=AE=E9=A0=81</title></head><body><h1>=E8=87=AA=E5=89=8D=E3=81=AE=E9=A0=81</h1><p>=E6=9C=9D=E3=81=8C=E6=9D=A5=E3=81=9F=E3=80=82</p><img src=3D\"https://example.invalid/pic.png\"/></body></html>\r\n--BOUNDARY\r\nContent-Type: image/png\r\nContent-Location: https://example.invalid/pic.png\r\nContent-Transfer-Encoding: base64\r\n\r\n{png_b64}\r\n--BOUNDARY--\r\n"
    );
    let path = dir.join("sample.mhtml");
    std::fs::write(&path, &mhtml).unwrap();
    let book = open_mhtml(&path).unwrap();
    assert_eq!(book.title, "自前の頁");
    assert!(book.images.contains_key("pic.png"));
    assert!(book.chapters[0].xhtml.contains("pic.png"));
    assert!(!book.chapters[0].xhtml.contains("example.invalid/pic.png"));
    assert!(crate::book::chapter_plain_text(&book.chapters[0]).contains("朝が来た"));

    let html = "<html><head><title>WARCの頁</title></head><body><p>海が見えた。</p></body></html>";
    let http = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\r\n{html}",
        html.len()
    );
    let warc = format!(
        "WARC/1.0\r\nWARC-Type: warcinfo\r\nContent-Type: application/warc-fields\r\nContent-Length: 4\r\n\r\ninfo\r\n\r\nWARC/1.0\r\nWARC-Type: response\r\nWARC-Target-URI: https://example.invalid/\r\nContent-Type: application/http; msgtype=response\r\nContent-Length: {}\r\n\r\n{http}\r\n\r\n",
        http.len()
    );
    let path = dir.join("sample.warc");
    std::fs::write(&path, &warc).unwrap();
    let book = open_warc(&path).unwrap();
    assert_eq!(book.title, "WARCの頁");
    assert!(crate::book::chapter_plain_text(&book.chapters[0]).contains("海が見えた"));

    // Broken archives error, never panic.
    let path = dir.join("broken.mhtml");
    std::fs::write(&path, b"not mime at all").unwrap();
    assert!(open_mhtml(&path).is_err());
    let path = dir.join("broken.warc");
    std::fs::write(&path, b"WARC/1.0\r\nContent-Length: 999999\r\n\r\nshort").unwrap();
    assert!(open_warc(&path).is_err());
}

// ---- Format::from_path / from_extension ----

#[test]
fn a_format_comes_from_the_extension_and_the_name_without_reading_the_file() {
    // None of these files exist: the name is all that is looked at.
    for (name, format) in [
        ("a.epub", Format::Epub),
        ("a.EPUB", Format::Epub),
        ("a.kepub", Format::Epub),
        ("a.txt", Format::Aozora),
        ("a.html", Format::Html),
        ("a.md", Format::Markdown),
        ("a.fb2", Format::Fb2),
        ("a.fbz", Format::Fbz),
        ("a.azw3", Format::Mobi),
        ("a.kfx", Format::Kfx),
        ("a.pdb", Format::Pdb),
        ("a.pdf", Format::Pdf),
        ("a.cbz", Format::Cbz),
        ("a.7z", Format::Cb7),
        ("a.cbt", Format::Cbt),
        ("a.tar.gz", Format::Cbt),
        ("a.mhtml", Format::Mhtml),
        ("a.warc", Format::Warc),
        ("a.WARC.GZ", Format::Warc),
        ("a.webpub", Format::Webpub),
        ("a.rst", Format::Rst),
        ("a.org", Format::Org),
        ("a.adoc", Format::AsciiDoc),
        ("a.tex", Format::Tex),
        ("a.rtf", Format::Rtf),
        ("a.docx", Format::Docx),
        ("a.odt", Format::Odt),
        ("a.oxps", Format::Xps),
        ("a.zip", Format::Zip),
        ("dir.with.dots/a.pdf", Format::Pdf),
    ] {
        assert_eq!(
            Format::from_path(Path::new(name)).unwrap(),
            format,
            "{name}"
        );
    }
    assert_eq!(Format::from_extension(".EPUB").unwrap(), Format::Epub);
    assert_eq!(Format::from_extension("md").unwrap(), Format::Markdown);
}

#[test]
fn an_unknown_or_unsupported_extension_is_unsupported_and_never_an_epub() {
    use crate::error::ErrorKind;
    for name in [
        "book",
        "book.unknown",
        "book.gz",
        "book.djvu",
        "book.cbr",
        "book.chm",
        "book.lit",
        "book.iba",
        "book.azw4",
        ".hidden",
    ] {
        let error = Format::from_path(Path::new(name)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Unsupported, "{name}");
    }
    // Opening a file with an unknown extension fails the same way, even
    // when its content is an EPUB.
    let dir = std::env::temp_dir().join(format!("hayate-format-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("book.unknown");
    std::fs::write(&path, b"PK\x03\x04").unwrap();
    let error = crate::open(&path).err().unwrap();
    assert_eq!(error.kind(), ErrorKind::Unsupported);
    let _ = std::fs::remove_dir_all(&dir);
}

fn zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn every_format_opens_from_bytes_the_way_it_opens_from_a_path() {
    let dir = TestDir::new("bytes");
    let fb2 = "<FictionBook><description><title-info><book-title>自前FBZ</book-title></title-info></description><body><section><p>本文です。</p></section></body></FictionBook>";
    let manifest = r#"{"metadata":{"title":"自前WebPub","language":"ja"},"readingOrder":[{"href":"c1.xhtml","type":"application/xhtml+xml","title":"第一章"}]}"#;
    let chapter = "<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><h1>第一章</h1><p>朝が来た。</p></body></html>";
    let html = "<html><head><title>WARCの頁</title></head><body><p>海が見えた。</p></body></html>";
    let http = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\r\n{html}",
        html.len()
    );
    let warc = format!(
        "WARC/1.0\r\nWARC-Type: response\r\nWARC-Target-URI: https://example.invalid/\r\nContent-Type: application/http; msgtype=response\r\nContent-Length: {}\r\n\r\n{http}\r\n\r\n",
        http.len()
    );
    let mhtml = "MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=\"B\"\r\n\r\n--B\r\nContent-Type: text/html; charset=\"utf-8\"\r\nContent-Location: https://example.invalid/index.html\r\n\r\n<html><head><title>MHTMLの頁</title></head><body><p>朝が来た。</p></body></html>\r\n--B--\r\n";
    let rtf = r"{\rtf1\ansi{\info{\title 自前の文書}}\pard 朝が来た。\par}";
    let docx = zip_bytes(&[(
        "word/document.xml",
        r#"<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>朝が来た</w:t></w:r></w:p></w:body></w:document>"#.as_bytes(),
    )]);
    let odt = zip_bytes(&[(
        "content.xml",
        r#"<?xml version="1.0"?><office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:body><office:text><text:p>朝が来た。</text:p></office:text></office:body></office:document-content>"#.as_bytes(),
    )]);
    let xps = zip_bytes(&[
        ("FixedDocumentSequence.fdseq", br#"<?xml version="1.0"?><FixedDocumentSequence xmlns="http://schemas.microsoft.com/xps/2005/06"><DocumentReference Source="/Documents/1/FixedDocument.fdoc"/></FixedDocumentSequence>"#),
        ("Documents/1/FixedDocument.fdoc", br#"<?xml version="1.0"?><FixedDocument xmlns="http://schemas.microsoft.com/xps/2005/06"><PageContent Source="Pages/1.fpage"/></FixedDocument>"#),
        ("Documents/1/Pages/1.fpage", "<?xml version=\"1.0\"?><FixedPage xmlns=\"http://schemas.microsoft.com/xps/2005/06\" Width=\"816\" Height=\"1056\"><Canvas><Glyphs UnicodeString=\"朝が来た。\"/></Canvas></FixedPage>".as_bytes()),
    ]);
    let cbz = zip_bytes(&[("p1.png", b"\x89PNG"), ("p2.png", b"\x89PNG")]);
    let aozora_zip = zip_bytes(&[("book.txt", "題名\n著者\n\n本文です。\n".as_bytes())]);
    let cases: Vec<(&str, Format, Vec<u8>)> = vec![
        ("a.cbz", Format::Cbz, cbz.clone()),
        (
            "a.fbz",
            Format::Fbz,
            zip_bytes(&[("book.fb2", fb2.as_bytes())]),
        ),
        (
            "a.webpub",
            Format::Webpub,
            zip_bytes(&[
                ("manifest.json", manifest.as_bytes()),
                ("c1.xhtml", chapter.as_bytes()),
            ]),
        ),
        ("a.mhtml", Format::Mhtml, mhtml.as_bytes().to_vec()),
        ("a.warc", Format::Warc, warc.into_bytes()),
        (
            "a.rst",
            Format::Rst,
            "題名\n====\n\n本文です。\n".as_bytes().to_vec(),
        ),
        (
            "a.org",
            Format::Org,
            "#+TITLE: Org題\n* 章\n本文です。\n".as_bytes().to_vec(),
        ),
        (
            "a.adoc",
            Format::AsciiDoc,
            "= 題\n\n== 節\n\n本文です。\n".as_bytes().to_vec(),
        ),
        (
            "a.tex",
            Format::Tex,
            "\\title{TeX題}\n\\begin{document}\n本文です。\n\\end{document}\n"
                .as_bytes()
                .to_vec(),
        ),
        ("a.rtf", Format::Rtf, rtf.as_bytes().to_vec()),
        ("a.docx", Format::Docx, docx),
        ("a.odt", Format::Odt, odt),
        ("a.xps", Format::Xps, xps),
        ("a.zip", Format::Zip, aozora_zip),
        ("b.zip", Format::Zip, cbz),
    ];
    // A format whose feature is off is `Unsupported`, which `a_disabled_format_is_unsupported` checks.
    #[allow(clippy::match_like_matches_macro)]
    // each arm is a different feature, and with none on they all read false
    let on = |format: Format| match format {
        Format::Cbz | Format::Cbt => cfg!(feature = "comic"),
        Format::Cb7 => cfg!(feature = "cb7"),
        Format::Mhtml | Format::Warc | Format::Webpub => cfg!(feature = "web"),
        Format::Fbz => cfg!(feature = "fb2"),
        Format::Rst | Format::Org | Format::AsciiDoc | Format::Tex => cfg!(feature = "markup"),
        Format::Rtf | Format::Docx | Format::Odt | Format::Xps => cfg!(feature = "documents"),
        Format::Zip => cfg!(feature = "aozora"),
        _ => true,
    };
    for (name, format, bytes) in cases
        .into_iter()
        .filter(|(name, format, _)| on(*format) && (*name != "b.zip" || cfg!(feature = "comic")))
    {
        let path = dir.join(name);
        std::fs::write(&path, &bytes).unwrap();
        let from_path = open_path(&path, format, &Default::default()).unwrap();
        let from_bytes = open_bytes(&bytes, format).unwrap();
        assert_eq!(
            from_bytes.chapters.len(),
            from_path.chapters.len(),
            "{name}"
        );
        assert_eq!(
            from_bytes.fixed_layout_pages.len(),
            from_path.fixed_layout_pages.len(),
            "{name}"
        );
        assert!(
            !from_bytes.chapters.is_empty() || !from_bytes.fixed_layout_pages.is_empty(),
            "{name}"
        );
        crate::info::tests::assert_info_matches(&path, format, &bytes);
        // Bytes carry no file name, so a title that came from the name differs.
        if !from_path.title.is_empty() && from_path.title != "a" && from_path.title != "b" {
            assert_eq!(from_bytes.title, from_path.title, "{name}");
        }
    }
    // Wrong bytes for a format are an error, never a panic.
    for format in [
        Format::Cbz,
        Format::Cb7,
        Format::Cbt,
        Format::Fbz,
        Format::Webpub,
        Format::Docx,
        Format::Odt,
        Format::Xps,
        Format::Zip,
        Format::Warc,
        Format::Mhtml,
    ] {
        assert!(open_bytes(b"not an archive", format).is_err(), "{format:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_book_comes_from_one_html_document_without_any_feature() {
    let book = Book::from_html(
        "<html><head><title>題</title><style>p{color:red}</style></head><body><h1>見出し</h1><p>本文。</p></body></html>",
        "hint",
    )
    .unwrap();
    assert_eq!(book.title, "題");
    assert!(book.css.contains("color:red"));
    assert_eq!(book.chapters.len(), 1);
    assert_eq!(book.toc.len(), 1);
    // A document with no title takes the hint.
    assert_eq!(
        Book::from_html("<p>本文</p>", "hint").unwrap().title,
        "hint"
    );
}

/// A format whose feature is off keeps its `Format` variant and its functions,
/// and says in the error which feature to turn on.
#[test]
fn a_format_whose_feature_is_off_is_unsupported_and_names_the_feature() {
    use crate::ErrorKind;
    let cases: Vec<(Format, bool, &str)> = vec![
        (Format::Pdf, cfg!(feature = "pdf"), "pdf"),
        (Format::Mobi, cfg!(feature = "mobi"), "mobi"),
        (Format::Pdb, cfg!(feature = "mobi"), "mobi"),
        (Format::Kfx, cfg!(feature = "kfx"), "kfx"),
        (Format::Fb2, cfg!(feature = "fb2"), "fb2"),
        (Format::Fbz, cfg!(feature = "fb2"), "fb2"),
        (Format::Docx, cfg!(feature = "documents"), "documents"),
        (Format::Rtf, cfg!(feature = "documents"), "documents"),
        (Format::Html, cfg!(feature = "web"), "web"),
        (Format::Warc, cfg!(feature = "web"), "web"),
        (Format::Markdown, cfg!(feature = "markup"), "markup"),
        (Format::Tex, cfg!(feature = "markup"), "markup"),
    ];
    let dir = TestDir::new("disabled");
    for (format, enabled, feature) in cases {
        if enabled {
            continue;
        }
        let error = open_bytes(b"x", format).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Unsupported, "{format:?}");
        assert!(error.to_string().contains(feature), "{format:?}: {error}");
        let path = dir.join("book.bin");
        std::fs::write(&path, b"x").unwrap();
        let error = open_path(&path, format, &Default::default()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Unsupported, "{format:?}");
        assert!(error.to_string().contains(feature), "{format:?}: {error}");
    }
    let _ = std::fs::remove_dir_all(&dir);
    #[cfg(not(feature = "markup"))]
    assert_eq!(
        open_bytes(b"# a", Format::Markdown).unwrap_err().kind(),
        ErrorKind::Unsupported
    );
    #[cfg(not(feature = "mobi"))]
    assert_eq!(
        open_bytes(b"x", Format::Mobi).unwrap_err().kind(),
        ErrorKind::Unsupported
    );
}

use crate::ErrorKind;

// ---- 入口: `max_text_bytes` と、`open_bytes` が `parse_*` と同じ本を作ること ----

/// 単一ファイルのテキストの本になる形式のうち、feature が有効なもの。
#[allow(clippy::vec_init_then_push)]
fn text_formats() -> Vec<(Format, &'static str)> {
    #[allow(unused_mut)]
    let mut formats = Vec::new();
    #[cfg(feature = "aozora")]
    formats.push((Format::Aozora, "txt"));
    #[cfg(feature = "web")]
    formats.push((Format::Html, "html"));
    #[cfg(feature = "markup")]
    formats.push((Format::Markdown, "md"));
    formats
}

fn a_text_book(format: Format, body: &str) -> String {
    match format {
        Format::Html => format!("<html><body><p>{body}</p></body></html>"),
        _ => format!("題名\n著者\n\n{body}\n"),
    }
}

/// 試験用のフォルダに本を書いて、そのパスを返す。
fn write_book(
    name: &str,
    extension: &str,
    bytes: &[u8],
) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "hayate-formats-entry-{name}-{}-{extension}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("book.{extension}"));
    std::fs::write(&path, bytes).unwrap();
    (dir, path)
}

#[test]
fn max_text_bytes_lowers_the_limit_for_bytes_and_for_paths() {
    for (format, extension) in text_formats() {
        let text = a_text_book(format, "本文です。");
        let bytes = text.as_bytes();
        let mut options = OpenOptions {
            max_text_bytes: Some(bytes.len() as u64 - 1),
            ..Default::default()
        };
        let error = options.open_bytes(bytes, format).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::LimitExceeded, "{format:?} bytes");
        let (dir, path) = write_book("lower", extension, bytes);
        let error = options.open(&path).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::LimitExceeded, "{format:?} path");
        // ちょうど入る大きさなら開ける。
        options.max_text_bytes = Some(bytes.len() as u64);
        assert!(
            options.open_bytes(bytes, format).is_ok(),
            "{format:?} bytes"
        );
        assert!(options.open(&path).is_ok(), "{format:?} path");
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn max_text_bytes_never_raises_the_fixed_limit() {
    let Some((format, extension)) = text_formats().into_iter().next() else {
        return;
    };
    let mut text = a_text_book(format, "本文です。");
    let padding = MAX_FILE_BYTES as usize + 1 - text.len();
    text.push_str(&" ".repeat(padding));
    assert_eq!(text.len() as u64, MAX_FILE_BYTES + 1);
    for limit in [
        None,
        Some(MAX_FILE_BYTES),
        Some(MAX_FILE_BYTES + 1),
        Some(u64::MAX),
    ] {
        let options = OpenOptions {
            max_text_bytes: limit,
            ..Default::default()
        };
        let error = options.open_bytes(text.as_bytes(), format).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::LimitExceeded, "{limit:?} bytes");
    }
    let (dir, path) = write_book("raise", extension, text.as_bytes());
    let options = OpenOptions {
        max_text_bytes: Some(u64::MAX),
        ..Default::default()
    };
    assert_eq!(
        options.open(&path).unwrap_err().kind(),
        ErrorKind::LimitExceeded
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_default_options_refuse_no_text_book() {
    assert_eq!(OpenOptions::default().max_text_bytes, None);
    for (format, extension) in text_formats() {
        let text = a_text_book(format, "本文です。");
        assert!(
            OpenOptions::default()
                .open_bytes(text.as_bytes(), format)
                .is_ok(),
            "{format:?} bytes"
        );
        let (dir, path) = write_book("default", extension, text.as_bytes());
        assert!(crate::open(&path).is_ok(), "{format:?} path");
        assert!(
            OpenOptions::default().open(&path).is_ok(),
            "{format:?} path"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn max_text_bytes_leaves_the_other_formats_alone() {
    #[cfg(feature = "mobi")]
    {
        let options = OpenOptions {
            max_text_bytes: Some(1),
            ..Default::default()
        };
        let mobi = include_bytes!("../../tests/fixtures/sample.mobi");
        assert!(options.open_bytes(mobi, Format::Mobi).is_ok());
    }
}

/// UTF-8 のバイト列は、文字コードの見分けを通っても、そのまま読まれる。
#[test]
fn utf8_text_is_not_mistaken_for_another_encoding() {
    // Shift_JIS や EUC-JP として読むと化ける、仮名・漢字・記号・絵文字を含む。
    let body = "吾輩は猫である。名前はまだ無い。ｱｲｳ ①②③ 髙﨑 😀";
    for (format, _) in text_formats() {
        let text = a_text_book(format, body);
        let book = crate::open_bytes(text.as_bytes(), format).unwrap();
        let all: String = book.chapters.iter().map(|c| c.xhtml.as_str()).collect();
        assert!(all.contains(body), "{format:?}: {all}");
    }
}

/// `open_bytes` が内部で渡す題名の既定は、`NO_TITLE`。
#[test]
fn open_bytes_builds_the_same_book_as_the_parsers() {
    fn same(a: &Book, b: &Book, what: &str) {
        assert_eq!(a.title, b.title, "{what}");
        assert_eq!(a.chapters.len(), b.chapters.len(), "{what}");
        for (x, y) in a.chapters.iter().zip(&b.chapters) {
            assert_eq!(x.xhtml, y.xhtml, "{what}");
        }
    }
    #[allow(unused_variables)]
    let body = "本文です。";
    #[cfg(feature = "aozora")]
    {
        let text = a_text_book(Format::Aozora, body);
        let by_bytes = crate::open_bytes(text.as_bytes(), Format::Aozora).unwrap();
        same(
            &by_bytes,
            &parse_aozora_text(&text, None).unwrap().into_book(),
            "aozora",
        );
    }
    #[cfg(feature = "web")]
    {
        let text = a_text_book(Format::Html, body);
        let by_bytes = crate::open_bytes(text.as_bytes(), Format::Html).unwrap();
        same(
            &by_bytes,
            &parse_html_book(&text, NO_TITLE).unwrap().into_book(),
            "html",
        );
    }
    #[cfg(feature = "markup")]
    {
        let text = format!("# 見出し\n\n{body}\n");
        let by_bytes = crate::open_bytes(text.as_bytes(), Format::Markdown).unwrap();
        same(
            &by_bytes,
            &parse_markdown_book(&text, NO_TITLE).unwrap().into_book(),
            "markdown",
        );
        let by_bytes = crate::open_bytes(text.as_bytes(), Format::Rst).unwrap();
        same(
            &by_bytes,
            &parse_markup_book(&text, NO_TITLE, MarkupKind::RestructuredText)
                .unwrap()
                .into_book(),
            "rst",
        );
    }
    #[cfg(feature = "fb2")]
    {
        let xml = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><FictionBook xmlns=\"http://www.gribuser.ru/xml/fictionbook/2.0\"><description><title-info><book-title>題</book-title></title-info></description><body><section><p>本文です。</p></section></body></FictionBook>";
        let by_bytes = crate::open_bytes(xml.as_bytes(), Format::Fb2).unwrap();
        same(
            &by_bytes,
            &parse_fb2_book(xml, NO_TITLE).unwrap().into_book(),
            "fb2",
        );
    }
    #[cfg(feature = "mobi")]
    {
        let mobi = include_bytes!("../../tests/fixtures/sample.mobi");
        let by_bytes = crate::open_bytes(mobi, Format::Mobi).unwrap();
        same(
            &by_bytes,
            &parse_mobi_book(mobi, NO_TITLE).unwrap().into_book(),
            "mobi",
        );
    }
}

/// どの入口も、壊れた本を `Err` にして、落ちない。
#[test]
fn every_entry_returns_an_error_for_a_broken_book() {
    let options = OpenOptions {
        max_text_bytes: Some(8),
        ..Default::default()
    };
    assert!(crate::open_bytes(b"not a book", Format::Epub).is_err());
    assert!(options.open_bytes(b"not a book", Format::Epub).is_err());
    assert!(crate::open("/nonexistent/book.epub").is_err());
    assert!(options.open("/nonexistent/book.epub").is_err());
    assert_eq!(
        crate::open("book-without-an-extension").unwrap_err().kind(),
        ErrorKind::Unsupported
    );
}

/// 単体 HTML の題・CSS・本文・言語は、本文と同じ区切り方で取り出す。
#[test]
fn a_single_html_file_is_split_like_its_text() {
    let book = |html: &str| parse_html_book(html, "hint").unwrap();
    for (html, title) in [
        ("<!-- <title>旧</title> --><title>題</title>", "題"),
        (
            "<head><script>'<title>x</title>'</script><title>題</title></head>",
            "題",
        ),
        ("<titles>x</titles><title>題</title>", "題"),
        ("<title data-x=\"a>b\">題</title>", "題"),
        ("<title>\n 長い\n 題 </title >", "長い 題"),
        ("<title>a &lt;b<![CDATA[<c>]]></title>", "a <b<c>"),
        ("<svg><title>図</title></svg><title>題</title>", "題"),
        ("<svg><title>図</title></svg>", "hint"),
        ("<template><title>雛形</title></template>", "hint"),
        ("<title>閉じない", "hint"),
    ] {
        assert_eq!(book(html).title, title, "{html}");
    }
    for (html, css) in [
        ("<style>a{}</style><p/><STYLE>b{}</STYLE >", "a{}\nb{}\n"),
        ("<!-- <style>a{}</style> --><style>b{}</style>", "b{}\n"),
        ("<script>\"<style>a{}</style>\"</script>", ""),
        ("<template><style>a{}</style></template>", ""),
        (
            "<style media=\"print\">a{}</style>",
            "@media print {\na{}\n}\n",
        ),
        ("<style type=\"text/x-other\">a{}</style>", ""),
        ("<style><![CDATA[a{}]]></style>", "a{}\n"),
    ] {
        assert_eq!(book(html).css, css, "{html}");
    }
    let many = "<style>a{}</style>".repeat(100);
    assert_eq!(book(&many).css.len(), 4 * 100);
    for (html, text) in [
        (
            "<head><!-- <body>x --></head><body><p>本文</p></body>",
            "本文",
        ),
        ("<body title=\"a>b\"><p>本文</p></body>", "本文"),
        ("<body><script>'</body>'</script><p>本文</p></body>", "本文"),
        ("<body><p>a</p><!-- </body> --><p>b</p></body>", "a\nb"),
    ] {
        let book = book(html);
        assert_eq!(
            crate::book::chapter_plain_text(&book.chapters[0]),
            text,
            "{html}"
        );
    }
    let xhtml =
        &book("<script>'<body lang=\"xx\">'</script><body lang=\"ko\">x</body>").chapters[0].xhtml;
    assert!(xhtml.contains("<body lang=\"ko\">"), "{xhtml}");
}

/// 単体 HTML を開いて読む量は、壊れた形を並べても長さに比例する。時間は測らない。
#[test]
fn a_single_html_file_of_broken_tags_is_read_in_proportion_to_its_length() {
    for piece in [
        "<title>",
        "<svg><title></svg>",
        "<body>",
        "<style></p>",
        "<style media=x>",
        "<a t=\">",
        "<!--",
        "<![CDATA[",
        "<script><body></script>",
        "<template><body>",
        "<h1>",
        "<h1>a</h2>",
        "<h1/>",
        "<h1><img alt=\"a\">",
        "<h1><math>",
        "<h1 t=\">",
    ] {
        let html = piece.repeat(2_000);
        crate::html::take_scanned();
        parse_html_book(&html, "hint").unwrap();
        let work = crate::html::take_scanned();
        eprintln!("{piece}: {}", work as f64 / html.len() as f64);
        assert!(work <= MAX_READS * html.len(), "{piece}: {work}");
    }
}

/// 読む量の上限（長さの何倍か）。開く間に文書を何回かなぞるので、その回数を含む。
const MAX_READS: usize = 30;

/// 見出しの目次は、本文と同じ区切り方で読み、本文と同じ字で位置を探す。
#[test]
fn headings_are_read_like_the_text() {
    for (body, expected) in [
        ("<h1>一章</h1>", vec![(0, "一章", Some(0))]),
        ("<p>a</p><H2 >節</H2 >", vec![(1, "節", Some(2))]),
        (
            "<!-- <h1>旧</h1> --><h1>一章</h1>",
            vec![(0, "一章", Some(0))],
        ),
        (
            "<template><h1>雛形</h1></template><h1>一章</h1>",
            vec![(0, "一章", Some(0))],
        ),
        (
            "<script>'<h1>x</h1>'</script><h3>項</h3>",
            vec![(2, "項", Some(0))],
        ),
        ("<h1 title=\"a>b\">一章</h1>", vec![(0, "一章", Some(0))]),
        (
            "<h1><ruby>漢<rp>(</rp><rt>かん</rt></ruby>字</h1>",
            vec![(0, "漢字", Some(0))],
        ),
        (
            "<h1>第一章<br/>始まり</h1>",
            vec![(0, "第一章 始まり", Some(0))],
        ),
        (
            "<h1>第一章<br></br>始まり</h1>",
            vec![(0, "第一章 始まり", Some(0))],
        ),
        (
            "<h1>第一章\n始まり</h1>",
            vec![(0, "第一章 始まり", Some(0))],
        ),
        ("<h1><![CDATA[a<b]]></h1>", vec![(0, "a<b", Some(0))]),
        (
            "<h1><img src=\"t.png\" alt=\"扉\"/></h1><p>扉</p>",
            vec![(0, "扉", Some(0))],
        ),
        ("<h1/><p>a</p><h1>一章</h1>", vec![(0, "一章", Some(2))]),
        (
            "<h1>第一章<div> </div><div>はじめに</div></h1>",
            vec![(0, "第一章 はじめに", Some(0))],
        ),
        (
            "<h1><svg><title>図</title></svg>章</h1>",
            vec![(0, "図章", Some(0))],
        ),
        (
            "<h1>式<math><mi>x</mi><mo>&lt;</mo></math></h1>",
            vec![(0, "式x<", Some(0))],
        ),
        (
            "<h1><ruby>字<rtc><rt>a</rt>b</rtc></ruby>の章</h1>",
            vec![(0, "字の章", Some(0))],
        ),
        ("<h1>一<br><i></i></br>二</h1>", vec![(0, "一 二", Some(0))]),
        ("<h1>題<p>本文</p><p>続き</p>", vec![(0, "題", Some(0))]),
        ("<h1><p>題</p><p>本文</p>", vec![(0, "題", Some(0))]),
        (
            "<h1>一<br><div>二</div></h1>",
            vec![(0, "一 二", Some(0))],
        ),
        (
            "<p>a</p><h1>一<div><br></div>二</h1>",
            vec![(0, "一 二", Some(2))],
        ),
        (
            "<h1>式<math><semantics><mi>x</mi><annotation-xml><math><ci>x</ci></math>後</annotation-xml></semantics></math></h1>",
            vec![(0, "式x", Some(0))],
        ),
        ("<h10>x</h10><h4>y</h4><head1>z</head1>", vec![]),
        (
            "<h1>閉じない<h2>節</h2>",
            vec![(0, "閉じない", Some(0)), (1, "節", Some(5))],
        ),
        (
            "<h2>一<h2>二</h2>",
            vec![(1, "一", Some(0)), (1, "二", Some(2))],
        ),
        ("<h1>一</h2><p>x</p>", vec![(0, "一", Some(0))]),
        ("<h1>一<h4>y</h4>", vec![(0, "一", Some(0))]),
        ("<h3>終わりまで", vec![(2, "終わりまで", Some(0))]),
    ] {
        let book = parse_html_book(&format!("<html><body>{body}</body></html>"), "hint").unwrap();
        let toc: Vec<_> = book
            .toc
            .iter()
            .map(|e| (e.level, e.label.as_str(), e.at.map(|o| o.get())))
            .collect();
        assert_eq!(toc, expected, "{body}");
    }
}

/// 閉じない見出しが集める字は、決まった数で切る。
#[test]
fn an_unclosed_heading_is_cut() {
    let html = format!("<html><body><h1>{}</body></html>", "あ".repeat(5_000));
    let book = parse_html_book(&html, "hint").unwrap();
    assert_eq!(book.toc.len(), 1);
    assert_eq!(book.toc[0].label.chars().count(), 1_000);
    assert_eq!(book.toc[0].at.map(|o| o.get()), Some(0));
}

/// 読まない所（`template`）の中の `body` は本文にせず、閉じタグを省いた `body` は終わりまで読む。
#[test]
fn the_body_of_a_single_html_file_is_found_in_what_is_read() {
    for (html, text, lang) in [
        (
            "<html><template><body lang=\"en\">雛形</body></template><body>本文</body></html>",
            "本文",
            false,
        ),
        (
            "<html><head><title>t</title></head><body lang=\"ja\"><p>本文</p>",
            "本文",
            true,
        ),
        (
            "<html><head><title>t</title></head><body><p>本文</p></html>",
            "本文",
            false,
        ),
    ] {
        let book = parse_html_book(html, "hint").unwrap();
        assert_eq!(
            crate::book::chapter_plain_text(&book.chapters[0]),
            text,
            "{html}"
        );
        assert_eq!(book.chapters[0].xhtml.contains("lang="), lang, "{html}");
    }
}

/// 閉じタグを省いた `body` は、script やコメントの中の `</body>` の字で切らない。
/// 閉じた `template` は、閉じない `template` があっても読まない。
#[test]
fn a_body_end_tag_in_a_script_or_comment_does_not_cut_the_body() {
    for (html, text) in [
        (
            "<html><body><p>前</p><script>var s=\"</body>\";</script><p>後</p></html>",
            "前\n後",
        ),
        ("<html><body><p>前</p><!-- </body> --><p>後</p>", "前\n後"),
        (
            "<html><head><template><body></template></head><body>本文<template>閉じない</body></html>",
            "本文閉じない",
        ),
    ] {
        let book = parse_html_book(html, "hint").unwrap();
        assert_eq!(crate::book::chapter_plain_text(&book.chapters[0]), text, "{html}");
    }
}

#[test]
fn the_first_bytes_say_the_format() {
    let with = |from: usize, mark: &[u8]| {
        let mut bytes = vec![0; from];
        bytes.extend_from_slice(mark);
        bytes
    };
    let zip = |name: &[u8]| {
        let mut bytes = with(0, b"PK\x03\x04");
        bytes.resize(30, 0);
        bytes.extend_from_slice(name);
        bytes
    };
    for (bytes, want) in [
        (zip(b"mimetypeapplication/epub+zip"), Some(Format::Epub)),
        (
            zip(b"mimetypeapplication/vnd.oasis.opendocument.text"),
            Some(Format::Odt),
        ),
        (zip(b"page001.png"), Some(Format::Zip)),
        (b"%PDF-1.7".to_vec(), Some(Format::Pdf)),
        (with(60, b"BOOKMOBI"), Some(Format::Mobi)),
        (with(60, b"TEXtREAd"), Some(Format::Pdb)),
        // 版 2、頭の長さ 100、情報の欄は 18 バイト目から 40 バイト。
        (
            b"CONT\x02\x00\x64\0\0\0\x12\0\0\0\x28\0\0\0".to_vec(),
            Some(Format::Kfx),
        ),
        // `CONT` で始まる文章。
        (b"CONT".to_vec(), None),
        (b"CONTENTS\n1. The first part\n".to_vec(), None),
        (
            b"CONTRIBUTING\n\nThank you for reading this.".to_vec(),
            None,
        ),
        (b"CONTENT-TYPE: text/plain\r\n\r\nbody".to_vec(), None),
        (b"%PDF-like text".to_vec(), None),
        (b"WARC/ARC files are archives.".to_vec(), None),
        (with(256, b"mustard and cress"), None),
        (with(0, b"7z\xbc\xaf\x27\x1c"), Some(Format::Cb7)),
        (with(257, b"ustar\0"), Some(Format::Cbt)),
        (b"{\\rtf1\\ansi".to_vec(), Some(Format::Rtf)),
        (b"WARC/1.0\r\n".to_vec(), Some(Format::Warc)),
        (
            b"\xef\xbb\xbf<?xml version=\"1.0\"?>\n<FictionBook>".to_vec(),
            Some(Format::Fb2),
        ),
        (b"  <!DOCTYPE HTML><p>x".to_vec(), Some(Format::Html)),
        (
            b"<?xml version=\"1.0\"?><html xmlns=\"x\">".to_vec(),
            Some(Format::Html),
        ),
        (
            b"MIME-Version: 1.0\r\nContent-Type: multipart/related; x".to_vec(),
            Some(Format::Mhtml),
        ),
        (b"<?xml version=\"1.0\"?><package>".to_vec(), None),
        (b"# Title\n".to_vec(), None),
        (b"\x1f\x8b\x08".to_vec(), None),
        (b"PK".to_vec(), None),
        (Vec::new(), None),
    ] {
        assert_eq!(Format::sniff(&bytes), want, "{bytes:?}");
    }
}

#[cfg(feature = "aozora")]
#[test]
fn a_zip_without_an_extension_is_told_apart_by_its_entries() {
    let detect = |entries: &[(&str, &[u8])]| {
        let bytes = zip_bytes(entries);
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        classify_archive(&mut zip).unwrap()
    };
    let packaged = |entries: &[(&str, &[u8])]| match detect(entries) {
        ArchiveKind::Packaged(format) => Some(format),
        _ => None,
    };
    let png: &[u8] = b"\x89PNG";
    let pages: Vec<(String, &[u8])> = (0..MIN_PAGES_WITH_TEXT)
        .map(|n| (format!("p{n}.png"), png))
        .collect();
    let with = |extra: &[(&str, &[u8])]| {
        let mut entries: Vec<(&str, &[u8])> = pages.iter().map(|(n, b)| (&**n, *b)).collect();
        entries.extend_from_slice(extra);
        detect(&entries)
    };

    assert_eq!(
        packaged(&[("word/document.xml", b"<w/>"), ("word/media/a.png", png)]),
        Some(Format::Docx)
    );
    assert_eq!(
        packaged(&[
            ("[Content_Types].xml", b"<x/>"),
            ("Documents/1/Pages/1.fpage", b"<x/>"),
        ]),
        Some(Format::Xps)
    );
    assert_eq!(
        packaged(&[("FixedDocSeq.fdseq", b"<x/>"), ("a.png", png)]),
        Some(Format::Xps)
    );
    let odt_type: &[u8] = b"application/vnd.oasis.opendocument.text";
    assert_eq!(
        packaged(&[("mimetype", odt_type), ("content.xml", b"<x/>")]),
        Some(Format::Odt)
    );
    let ods_type: &[u8] = b"application/vnd.oasis.opendocument.spreadsheet";
    assert_eq!(
        packaged(&[("mimetype", ods_type), ("content.xml", b"<x/>")]),
        None
    );
    assert_eq!(packaged(&[("book.fb2", b"<x/>")]), Some(Format::Fbz));
    let publication: &[u8] =
        br#"{"metadata":{},"readingOrder":[{"href":"c.xhtml","type":"application/xhtml+xml"}]}"#;
    assert_eq!(
        packaged(&[("manifest.json", publication), ("c.xhtml", b"<p/>")]),
        Some(Format::Webpub)
    );
    // 版 2、頭の長さ 18、見出しは頭の直後で長さ 0 の、CONT の入れ物の頭。
    let cont: &[u8] = b"CONT\x02\x00\x12\0\0\0\x12\0\0\0\0\0\0\0";
    assert_eq!(packaged(&[("book.kfx", cont)]), Some(Format::Kfx));
    assert_eq!(
        packaged(&[("a.azw", cont), ("a.res", cont)]),
        Some(Format::Kfx)
    );
    let voucher: (&str, &[u8]) = ("amzn1.drm-voucher.v1.a.voucher", b"x");
    assert_eq!(
        packaged(&[voucher, ("a.azw", b"encrypted")]),
        Some(Format::Kfx)
    );
    assert_eq!(
        packaged(&[("book.kfx", b"not a container"), ("a.png", png)]),
        None
    );

    // 今コミックや青空文庫として開く本は、そのまま。
    let pictures_only: &[u8] = br#"{"readingOrder":[{"href":"p0.png","type":"image/png"}]}"#;
    let comic = ArchiveKind::Zip(ZipKind::Comic);
    assert_eq!(with(&[("manifest.json", pictures_only)]), comic);
    assert_eq!(with(&[("manifest.json", b"{}")]), comic);
    assert_eq!(with(&[("book.fb2", b"<x/>")]), comic);
    assert_eq!(with(&[("content.xml", b"<x/>")]), comic);
    // `CONT` は英単語の始まりでもある。
    let readme: (&str, &[u8]) = ("README.md", b"CONTENTS\n\nThe pictures of the trip.\n");
    assert_eq!(with(&[readme]), comic);
    assert!(matches!(
        detect(&[readme, ("book.txt", b"a\n")]),
        ArchiveKind::Zip(ZipKind::Text(..))
    ));
    // voucher の名前の項目だけでは、KFX にしない。
    assert_eq!(with(&[voucher, readme]), comic);
    assert!(matches!(
        detect(&[voucher, ("book.txt", b"a\n")]),
        ArchiveKind::Zip(ZipKind::Text(..))
    ));
    assert_eq!(detect(&[("p.png", png), ("book.fb2", b"<x/>")]), comic);
    assert!(matches!(
        detect(&[("book.txt", b"a\n"), ("book.fb2", b"<x/>")]),
        ArchiveKind::Zip(ZipKind::Text(..))
    ));
    assert_eq!(
        detect(&[
            ("META-INF/container.xml", b"<x/>"),
            ("manifest.json", publication)
        ]),
        ArchiveKind::Epub
    );
}

#[cfg(all(
    feature = "aozora",
    feature = "documents",
    feature = "fb2",
    feature = "web"
))]
#[test]
fn a_packaged_zip_opens_as_zip_the_way_it_opens_by_its_name() {
    let docx = r#"<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>朝が来た</w:t></w:r></w:p></w:body></w:document>"#;
    let odt = r#"<?xml version="1.0"?><office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:body><office:text><text:p>朝が来た。</text:p></office:text></office:body></office:document-content>"#;
    let fb2 = "<FictionBook><description><title-info><book-title>自前FBZ</book-title></title-info></description><body><section><p>本文です。</p></section></body></FictionBook>";
    let manifest = r#"{"metadata":{"title":"自前WebPub"},"readingOrder":[{"href":"c1.xhtml","type":"application/xhtml+xml"}]}"#;
    let chapter =
        "<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>朝が来た。</p></body></html>";
    let cases = [
        (
            Format::Docx,
            zip_bytes(&[("word/document.xml", docx.as_bytes())]),
        ),
        (
            Format::Odt,
            zip_bytes(&[
                ("mimetype", b"application/vnd.oasis.opendocument.text"),
                ("content.xml", odt.as_bytes()),
            ]),
        ),
        (Format::Fbz, zip_bytes(&[("book.fb2", fb2.as_bytes())])),
        (
            Format::Webpub,
            zip_bytes(&[
                ("manifest.json", manifest.as_bytes()),
                ("c1.xhtml", chapter.as_bytes()),
            ]),
        ),
    ];
    let dir = TestDir::new("packaged");
    for (format, bytes) in cases {
        let named = open_bytes(&bytes, format).unwrap();
        let told = open_bytes(&bytes, Format::Zip).unwrap();
        assert_eq!(told.format, Some(format), "{format:?}");
        assert_eq!(told.chapters.len(), named.chapters.len(), "{format:?}");
        assert_eq!(
            told.chapters[0].xhtml, named.chapters[0].xhtml,
            "{format:?}"
        );

        // ファイル名が同じなら題も同じになるので、拡張子だけを変えて比べる。
        let open_path = |extension: &str| {
            let path = dir.join(format!("{format:?}.{extension}"));
            std::fs::write(&path, &bytes).unwrap();
            crate::open(&path).unwrap()
        };
        let by_name = open_path(&format!("{format:?}").to_ascii_lowercase());
        let from_path = open_path("zip");
        assert_eq!(from_path.format, Some(format), "{format:?}");
        assert_eq!(
            from_path.chapters[0].xhtml, by_name.chapters[0].xhtml,
            "{format:?}"
        );
    }
}

#[cfg(all(feature = "aozora", not(feature = "documents")))]
#[test]
fn a_packaged_zip_without_its_feature_says_which_format_it_is() {
    let bytes = zip_bytes(&[("word/document.xml", b"<w/>")]);
    let error = open_bytes(&bytes, Format::Zip).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unsupported);
    assert!(
        error.to_string().contains("docx (feature `documents`"),
        "{error}"
    );
}
