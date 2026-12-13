//! 細工した（敵意のある）本を開く・組む・読む回帰テスト。
//! 入力はテストの中で小さく作る。落ちる・止まる・メモリを使い果たす問題が、
//! 直ったあとに戻らないことを確かめる。
mod common;

use common::*;
use hayate_kumihan::{LayoutSettings, WritingMode};

/// 文字の途中（バイト列の上限をまたぐ位置）で上限に当たる、多バイト文字だけの文字列。
fn multibyte(unit: &str, bytes: usize) -> String {
    unit.repeat(bytes / unit.len() + 1)
}

fn ok_and_laid_out(tag: &str, bytes: &[u8]) {
    let (book, pages, errors, _) = open_and_layout(tag, "epub", bytes, &small_settings());
    assert!(book.is_ok(), "{tag}: {:?}", book.err());
    assert!(!pages.is_empty(), "{tag}: 0 ページ（{errors:?}）");
    assert!(errors.is_empty(), "{tag}: {errors:?}");
}

#[test]
fn metadata_longer_than_the_cap_is_cut_at_a_char_boundary() {
    // 64 KiB の上限が、3 バイト文字の途中に当たる長さ。
    let title = format!("aa{}", multibyte("あ", 70_000));
    let epub = single_chapter_epub(&title, "", "<p>本文です。</p>");
    ok_and_laid_out("title", &epub);
}

#[test]
fn attribute_longer_than_the_cap_is_cut_at_a_char_boundary() {
    let body = format!("<p title=\"a{}\">本文です。</p>", multibyte("あ", 9_000));
    ok_and_laid_out("attr", &single_chapter_epub("t", "", &body));
}

#[test]
fn percent_sign_before_a_multibyte_char_does_not_panic() {
    // 本文のリンク・画像と、manifest の href の両方。
    let body = r#"<p><a href="%aé">x</a><img src="%aé" alt="y"/></p><p>本文です。</p>"#;
    ok_and_laid_out("pct-body", &single_chapter_epub("t", "", body));
    let epub = epub_bytes(
        "t",
        &[
            EpubItem {
                id: "c1",
                href: "c1.xhtml",
                media: "application/xhtml+xml",
            },
            EpubItem {
                id: "i",
                href: "%aé",
                media: "image/png",
            },
        ],
        &["c1"],
        &[("c1.xhtml", xhtml("", "<p>本文です。</p>").into_bytes())],
    );
    ok_and_laid_out("pct-manifest", &epub);
}

#[test]
fn markdown_link_with_percent_and_multibyte_does_not_panic() {
    let md = "# 題\n\n[x](%aé)\n\n![y](%aé)\n\n本文です。\n";
    let settings = LayoutSettings {
        max_layout_threads: 1,
        ..small_settings()
    };
    let (book, pages, errors, _) = open_and_layout("md", "md", md.as_bytes(), &settings);
    assert!(book.is_ok());
    assert!(!pages.is_empty(), "{errors:?}");
}

/// 目次の項目が、自分を `/First` と `/Next` の両方で指す PDF（題の有無は問わない）。
fn pdf_with_outline(outline_items: &str) -> Vec<u8> {
    format!(
        "%PDF-1.4\n\
1 0 obj\n<< /Type /Catalog /Pages 2 0 R /Outlines 7 0 R >>\nendobj\n\
2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n\
3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 5 0 R >> >> /Contents 6 0 R >>\nendobj\n\
5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>\nendobj\n\
6 0 obj\n<< /Length 36 >>\nstream\nBT /F1 24 Tf 72 720 Td (Hello) Tj ET\nendstream\nendobj\n\
7 0 obj\n<< /Type /Outlines /First 8 0 R >>\nendobj\n\
{outline_items}\
trailer\n<< /Size 20 /Root 1 0 R >>\n%%EOF\n"
    )
    .into_bytes()
}

#[test]
fn pdf_outline_that_points_at_itself_finishes_quickly() {
    // 題の無い項目が自分を指す。項目は 1 つも足されないので、深さと兄弟の上限だけでは止まらなかった。
    let cases = [
        "8 0 obj\n<< /First 8 0 R /Next 8 0 R >>\nendobj\n",
        // 題があっても、2 つの項目が互いを指す循環は止まる。
        "8 0 obj\n<< /Title (a) /Next 9 0 R /First 9 0 R >>\nendobj\n9 0 obj\n<< /Title (b) /Next 8 0 R /First 8 0 R >>\nendobj\n",
    ];
    for (n, items) in cases.iter().enumerate() {
        let started = std::time::Instant::now();
        let (book, _, _, _) = open_and_layout(
            &format!("outline-{n}"),
            "pdf",
            &pdf_with_outline(items),
            &small_settings(),
        );
        let book = book.expect("開ける");
        assert!(book.toc.len() <= 2, "{}", book.toc.len());
        assert!(
            started.elapsed().as_secs() < 20,
            "{n}: {:?}",
            started.elapsed()
        );
    }
}

#[test]
fn chapter_full_of_unclosed_style_tags_opens_in_linear_time() {
    // 閉じない `<style>` の繰り返し。ZIP の中では小さいが、章は数 MiB になる。
    // 以前は、見つかるたびに残り全体を複写して探したので、二次時間になった。
    scaling::assert_not_quadratic("閉じない style の数（開く）", 1 << 18, |count| {
        let body = "<style>".repeat(count);
        let epub = single_chapter_epub("t", "", &body);
        let file = TempBook::new("style-open", "epub", &epub);
        // 開く処理だけを測る。小さい方の測定が手元のデバッグビルドで 100 ミリ秒ほどになる回数だけ開く。
        scaling::repeat_timed(3, || {
            let started = std::time::Instant::now();
            let book = hayate_kumihan::Engine::new().open_book(&file.0);
            let took = started.elapsed();
            assert!(book.is_ok(), "{:?}", book.err());
            took
        })
    });
}

#[test]
fn many_closed_script_and_style_elements_are_read_in_linear_time() {
    // 文字位置の数え方（保存した記録の意味）に使う関数も、閉じた script・style を線形で読む。
    scaling::assert_not_quadratic("閉じた script・style の数", 1 << 14, |pairs| {
        let body = "<style></style><script></script>".repeat(pairs);
        let epub = single_chapter_epub("t", "", &format!("{body}<p>本文です。</p>"));
        let file = TempBook::new("style-closed", "epub", &epub);
        let book = hayate_kumihan::Engine::new()
            .open_book(&file.0)
            .expect("開ける");
        // 小さい方の測定が手元のデバッグビルドで 100 ミリ秒ほどになる回数だけ読む。
        scaling::repeat_timed(2, || {
            let started = std::time::Instant::now();
            let text = hayate_kumihan::reader_chapter_text(&book.chapters[0]);
            let took = started.elapsed();
            assert!(text.contains("本文です。"));
            took
        })
    });
}

#[test]
fn cb7_asking_for_a_huge_lzma2_dictionary_is_refused_before_allocating() {
    // ヘッダーが LZMA2 の辞書を 4 GiB 近くと申告する 7z。展開の前に断る。
    let png = b"\x89PNG\r\n\x1a\n-----";
    let huge = sevenz_with_lzma2_dictionary("page.png", png, 40);
    let (book, _, _, _) = open_and_layout("cb7-huge", "cb7", &huge, &small_settings());
    assert!(book.is_err(), "4 GiB の辞書の 7z が開けてしまった");
    // 同じ作りで辞書が小さければ、普通に開く（作りが壊れていないことの対照）。
    let ok = sevenz_with_lzma2_dictionary("page.png", png, 18);
    let file = TempBook::new("cb7-ok", "cb7", &ok);
    let book = hayate_kumihan::Engine::new().open_book(&file.0);
    assert!(book.is_ok(), "{:?}", book.err());
}

#[test]
fn cbz_declaring_more_than_the_total_image_limit_is_refused_before_reading() {
    // 中央ディレクトリが、63 MiB の「画像」を合計の上限（768 MiB）を超える数だけ申告する CBZ。
    // 以前は、読めた項目をすべてメモリに持ってから合計を調べた（申告どおりの本物なら数 GB）。
    let entries: Vec<(String, Vec<u8>)> = (0..14)
        .map(|i| (format!("{i:03}.png"), vec![0u8; 16]))
        .collect();
    let refs: Vec<(&str, Vec<u8>)> = entries
        .iter()
        .map(|(n, d)| (n.as_str(), d.clone()))
        .collect();
    let mut cbz = zip_bytes(&refs, false);
    set_declared_sizes(&mut cbz, 63 * 1024 * 1024);
    let file = TempBook::new("cbz-over", "cbz", &cbz);
    let err = hayate_kumihan::Engine::new().open_book(&file.0).err();
    assert!(
        err.as_ref()
            .is_some_and(|e| e.to_string().contains("total image bytes")),
        "合計の上限で断られるはず: {err:?}"
    );
}

#[test]
fn chapter_css_copies_are_capped_when_every_chapter_links_a_huge_sheet() {
    // 15 MiB の空白だけの CSS を、30 の章がすべて `<link>` する。章ごとに写しを持つので、
    // 以前は章の数 × 15 MiB を確保した（章は 5000 まで許される）。
    let sheet = vec![b' '; 15 * 1024 * 1024];
    let chapters = 30;
    let mut items = Vec::new();
    let mut files: Vec<(String, Vec<u8>)> = vec![("s.css".to_string(), sheet)];
    for i in 0..chapters {
        items.push((format!("c{i}"), format!("c{i}.xhtml")));
        files.push((
            format!("c{i}.xhtml"),
            xhtml(
                r#"<link rel="stylesheet" type="text/css" href="s.css"/>"#,
                &format!("<p>章 {i}</p>"),
            )
            .into_bytes(),
        ));
    }
    let manifest: Vec<EpubItem> = items
        .iter()
        .map(|(id, href)| EpubItem {
            id,
            href,
            media: "application/xhtml+xml",
        })
        .collect();
    let spine: Vec<&str> = items.iter().map(|(id, _)| id.as_str()).collect();
    let refs: Vec<(&str, Vec<u8>)> = files.iter().map(|(n, d)| (n.as_str(), d.clone())).collect();
    let epub = epub_bytes("t", &manifest, &spine, &refs);
    let file = TempBook::new("chapter-css", "epub", &epub);
    let book = hayate_kumihan::Engine::new()
        .open_book(&file.0)
        .expect("開ける");
    assert_eq!(book.chapters.len(), chapters);
    let copies = book.chapter_css.iter().filter(|c| c.is_some()).count();
    let bytes: usize = book.chapter_css.iter().flatten().map(|c| c.len()).sum();
    assert!(copies >= 1, "上限の内側の章は、自分の CSS を持つ");
    assert!(
        bytes <= 64 * 1024 * 1024 + 16,
        "{bytes} バイトの写しを持った"
    );
}

#[test]
fn ordinary_shared_stylesheet_is_kept_for_every_chapter() {
    let files: Vec<(String, Vec<u8>)> =
        std::iter::once(("s.css".to_string(), b"p { color: red; }".to_vec()))
            .chain((0..40).map(|i| {
                (
                    format!("c{i}.xhtml"),
                    xhtml(r#"<link rel="stylesheet" href="s.css"/>"#, "<p>本文</p>").into_bytes(),
                )
            }))
            .collect();
    let ids: Vec<(String, String)> = (0..40)
        .map(|i| (format!("c{i}"), format!("c{i}.xhtml")))
        .collect();
    let manifest: Vec<EpubItem> = ids
        .iter()
        .map(|(id, href)| EpubItem {
            id,
            href,
            media: "application/xhtml+xml",
        })
        .collect();
    let spine: Vec<&str> = ids.iter().map(|(id, _)| id.as_str()).collect();
    let refs: Vec<(&str, Vec<u8>)> = files.iter().map(|(n, d)| (n.as_str(), d.clone())).collect();
    let epub = epub_bytes("t", &manifest, &spine, &refs);
    let file = TempBook::new("chapter-css-ok", "epub", &epub);
    let book = hayate_kumihan::Engine::new()
        .open_book(&file.0)
        .expect("開ける");
    assert_eq!(book.chapter_css.len(), 40);
    assert!(book
        .chapter_css
        .iter()
        .all(|c| c.as_deref().is_some_and(|c| c.contains("color: red"))));
}

#[test]
fn decoded_images_in_one_chapter_are_capped_in_total() {
    // 8000×4000 の 1 ビット PNG は、ファイルが小さいのに、復号すると 128 MB になる。
    // 1 枚ごとの上限（128 MiB）には収まるので、20 枚並べると合計は 2.5 GB を超える。
    let png = png_gray1(8000, 4000);
    let count = 20;
    let names: Vec<String> = (0..count).map(|i| format!("i{i}.png")).collect();
    let body: String = names
        .iter()
        .map(|n| format!(r#"<p><img src="{n}" alt="図"/></p>"#))
        .collect();
    let mut items = vec![EpubItem {
        id: "c1",
        href: "c1.xhtml",
        media: "application/xhtml+xml",
    }];
    let ids: Vec<String> = (0..count).map(|i| format!("i{i}")).collect();
    for (id, n) in ids.iter().zip(&names) {
        items.push(EpubItem {
            id,
            href: n,
            media: "image/png",
        });
    }
    let mut files: Vec<(&str, Vec<u8>)> = vec![("c1.xhtml", xhtml("", &body).into_bytes())];
    for n in &names {
        files.push((n, png.clone()));
    }
    let epub = epub_bytes("t", &items, &["c1"], &files);
    let (book, pages, errors, _) =
        open_and_layout("decoded-images", "epub", &epub, &small_settings());
    assert!(book.is_ok(), "{:?}", book.err());
    assert!(errors.is_empty(), "{errors:?}");
    let drawn = pages
        .iter()
        .flat_map(|p| &p.items)
        .filter(|i| matches!(i, hayate_kumihan::DisplayItem::Image(_)))
        .count();
    assert!(
        (1..count).contains(&drawn),
        "合計の上限で一部だけが描かれるはず: {drawn} / {count}"
    );
}

#[test]
fn ordinary_images_are_all_drawn() {
    let png = png_gray1(300, 200);
    let names: Vec<String> = (0..12).map(|i| format!("i{i}.png")).collect();
    let body: String = names
        .iter()
        .map(|n| format!(r#"<p><img src="{n}" alt="図"/></p>"#))
        .collect();
    let mut items = vec![EpubItem {
        id: "c1",
        href: "c1.xhtml",
        media: "application/xhtml+xml",
    }];
    let ids: Vec<String> = (0..12).map(|i| format!("i{i}")).collect();
    for (id, n) in ids.iter().zip(&names) {
        items.push(EpubItem {
            id,
            href: n,
            media: "image/png",
        });
    }
    let mut files: Vec<(&str, Vec<u8>)> = vec![("c1.xhtml", xhtml("", &body).into_bytes())];
    for n in &names {
        files.push((n, png.clone()));
    }
    let epub = epub_bytes("t", &items, &["c1"], &files);
    let (book, pages, _, _) = open_and_layout("ordinary-images", "epub", &epub, &small_settings());
    assert!(book.is_ok());
    let drawn = pages
        .iter()
        .flat_map(|p| &p.items)
        .filter(|i| matches!(i, hayate_kumihan::DisplayItem::Image(_)))
        .count();
    assert_eq!(drawn, 12);
}

/// SVG を 1 枚だけ置いた本を組み、描かれた画像の数と、かかった時間を返す。
fn drawn_svgs(tag: &str, svg: &str) -> (usize, std::time::Duration) {
    let epub = epub_bytes(
        "t",
        &[
            EpubItem {
                id: "c1",
                href: "c1.xhtml",
                media: "application/xhtml+xml",
            },
            EpubItem {
                id: "i",
                href: "i.svg",
                media: "image/svg+xml",
            },
        ],
        &["c1"],
        &[
            (
                "c1.xhtml",
                xhtml("", r#"<p><img src="i.svg"/></p>"#).into_bytes(),
            ),
            ("i.svg", svg.as_bytes().to_vec()),
        ],
    );
    let (book, pages, errors, elapsed) = open_and_layout(tag, "epub", &epub, &small_settings());
    assert!(book.is_ok(), "{tag}: {:?}", book.err());
    assert!(errors.is_empty(), "{tag}: {errors:?}");
    let drawn = pages
        .iter()
        .flat_map(|p| &p.items)
        .filter(|i| matches!(i, hayate_kumihan::DisplayItem::Image(_)))
        .count();
    (drawn, elapsed)
}

const SVG_HEAD: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="1600" height="1600">"#;

fn clip_chain_svg(depth: usize) -> String {
    let mut svg =
        format!("{SVG_HEAD}<defs><clipPath id='m0'><rect width='1600' height='1600'/></clipPath>");
    for i in 1..depth {
        svg += &format!(
            "<clipPath id='m{i}' clip-path='url(#m{})'><rect width='1600' height='1600'/></clipPath>",
            i - 1
        );
    }
    svg += &format!(
        "</defs><rect width='1600' height='1600' clip-path='url(#m{})'/></svg>",
        depth - 1
    );
    svg
}

#[test]
fn svg_with_a_deep_clip_path_chain_is_not_drawn() {
    // 1 段ごとに、画像と同じ大きさのマスクを 1 枚確保する。100 段で 1 GB を超えた。
    let (drawn, elapsed) = drawn_svgs("svg-clip-100", &clip_chain_svg(100));
    assert_eq!(drawn, 0, "深い鎖の SVG は、代わりの枠になるはず");
    assert!(elapsed.as_secs() < 20, "{elapsed:?}");
}

#[test]
fn svg_with_a_few_clip_paths_filters_and_text_is_drawn() {
    let svg = format!(
        "{SVG_HEAD}<defs>\
         <clipPath id='a'><rect width='1600' height='1600'/></clipPath>\
         <clipPath id='b' clip-path='url(#a)'><rect width='800' height='800'/></clipPath>\
         <filter id='blur'><feGaussianBlur stdDeviation='4'/></filter>\
         <filter id='noise'><feTurbulence baseFrequency='0.02' numOctaves='3'/></filter>\
         </defs>\
         <rect width='1600' height='1600' fill='#ccc' clip-path='url(#b)' filter='url(#blur)'/>\
         <rect width='400' height='400' filter='url(#noise)'/>\
         <text x='10' y='100' font-size='40'>図 1 普通の見出しです</text></svg>"
    );
    let (drawn, _) = drawn_svgs("svg-ordinary", &svg);
    assert_eq!(drawn, 1);
}

#[test]
fn svg_with_filters_costing_too_much_is_not_drawn() {
    let heavy = format!(
        "{SVG_HEAD}<defs><filter id='f'><feTurbulence baseFrequency='0.9' numOctaves='100000'/></filter></defs>\
         <rect width='1600' height='1600' filter='url(#f)'/></svg>"
    );
    let (drawn, elapsed) = drawn_svgs("svg-turbulence", &heavy);
    assert_eq!(drawn, 0);
    assert!(elapsed.as_secs() < 20, "{elapsed:?}");
    let kernel = vec!["1"; 1600].join(" ");
    let convolve = format!(
        "{SVG_HEAD}<defs><filter id='f'><feConvolveMatrix order='40' kernelMatrix='{kernel}'/></filter></defs>\
         <rect width='1600' height='1600' filter='url(#f)'/></svg>"
    );
    let (drawn, elapsed) = drawn_svgs("svg-convolve", &convolve);
    assert_eq!(drawn, 0);
    assert!(elapsed.as_secs() < 20, "{elapsed:?}");
    let morph = format!(
        "{SVG_HEAD}<defs><filter id='f'><feMorphology radius='800'/></filter></defs>\
         <rect width='1600' height='1600' filter='url(#f)'/></svg>"
    );
    assert_eq!(drawn_svgs("svg-morph", &morph).0, 0);
}

#[test]
fn svg_with_a_huge_text_is_not_drawn() {
    let svg = format!(
        "{SVG_HEAD}<text x='10' y='100' font-size='20'>{}</text></svg>",
        "あ".repeat(100_000)
    );
    let (drawn, elapsed) = drawn_svgs("svg-text", &svg);
    assert_eq!(drawn, 0);
    assert!(elapsed.as_secs() < 20, "{elapsed:?}");
}

fn laid_out_at(tag: &str, body: &str, page: f32) -> (usize, Vec<String>) {
    let epub = single_chapter_epub("t", "", body);
    let settings = LayoutSettings {
        page_width: page,
        page_height: page,
        max_layout_threads: 1,
        ..LayoutSettings::default()
    };
    let (book, pages, errors, _) = open_and_layout(tag, "epub", &epub, &settings);
    assert!(book.is_ok(), "{tag}: {:?}", book.err());
    (pages.len(), errors)
}

#[test]
fn box_whose_page_break_leaves_an_empty_page_is_laid_out() {
    // 小さいページで、箱の途中で改ページしたとき、まだ何も置かれていないページを指していた。
    let body = r#"<mark><figure><hr hidden="hidden"/>한</figure></mark>"#;
    let (pages, errors) = laid_out_at("frag-empty", body, 300.0);
    assert!(errors.is_empty(), "{errors:?}");
    assert!(pages > 0, "0 ページ");
}

#[test]
fn paragraph_separators_between_directions_do_not_stop_the_layout() {
    // U+2029・U+0085 をはさむ、右から左の文字とラテン文字。
    for body in [
        "<p>x&#x2029;ا</p>",
        "<p>ا&#x2029;x</p>",
        "<p>ا&#x85;x</p>",
        "<p>x&#x2028;ا&#x85;x&#x2029;ب</p>",
        "<p>עברית&#x2029;english</p>",
        // 制御文字の U+001C〜U+001E も段落の区切りとして扱われる。
        "<p>x\u{1c}ا</p>",
        "<p>ا\u{1d}x</p>",
        "<p>ߵ\u{1e}tf1</p>",
    ] {
        let (pages, errors) = laid_out_at("sep", body, 400.0);
        assert!(errors.is_empty(), "{body}: {errors:?}");
        assert!(pages > 0, "{body}: 0 ページ");
    }
}

#[test]
fn paragraph_separators_in_plain_text_formats_do_not_stop_the_layout() {
    let text = "x\u{2029}ا\n\nا\u{85}x\n\nا\u{1e}x\n";
    for ext in ["md", "txt", "rst", "org", "adoc", "tex"] {
        let (book, pages, errors, _) =
            open_and_layout("sep-text", ext, text.as_bytes(), &small_settings());
        assert!(book.is_ok(), "{ext}: {:?}", book.err());
        assert!(errors.is_empty(), "{ext}: {errors:?}");
        assert!(!pages.is_empty(), "{ext}: 0 ページ");
    }
}

/// 本を開いて組み、組めたことを確かめて、かかった時間を返す。
fn timed_layout(
    tag: &str,
    body: &str,
    head: &str,
    settings: &LayoutSettings,
) -> std::time::Duration {
    let epub = single_chapter_epub("t", head, body);
    let (book, pages, errors, took) = open_and_layout(tag, "epub", &epub, settings);
    assert!(book.is_ok(), "{tag}: {:?}", book.err());
    assert!(errors.is_empty(), "{tag}: {errors:?}");
    assert!(!pages.is_empty(), "{tag}: 0 ページ");
    took
}

/// 行の多い表の組版にかかる時間が、行の数の 2 乗で増えない（行ごとに全部のセルを調べ直さない）。
/// 行の数を 2 倍にしたときの時間の比で確かめる（`test_scaling.rs`）。
#[test]
fn a_table_with_many_rows_is_laid_out_in_reasonable_time() {
    for (writing, settings) in [
        ("horizontal", small_settings()),
        (
            "vertical",
            LayoutSettings {
                writing_mode: Some(WritingMode::Vertical),
                ..small_settings()
            },
        ),
    ] {
        scaling::assert_not_quadratic(&format!("表の行数（{writing}）"), 8_000, |rows| {
            let body = format!(
                "<table>{}</table>",
                "<tr><td>x</td><td>y</td></tr>".repeat(rows)
            );
            timed_layout("many-rows", &body, "", &settings)
        });
    }
}

/// colspan のセルが多い、列の非常に多い表が、列の数 × セルの数の時間にならない。
#[test]
fn a_table_with_very_many_columns_is_laid_out_in_reasonable_time() {
    scaling::assert_not_quadratic(
        "表の列数（colspan=64 のセルの数）",
        1_000,
        |cells| {
            let cells = "<td colspan=\"64\">x</td>".repeat(cells);
            let body = format!("<table><tr>{cells}</tr></table>");
            timed_layout("many-columns", &body, "", &small_settings())
        },
    );
}

fn nested(open: &str, close: &str, depth: usize) -> String {
    format!("{}x{}", open.repeat(depth), close.repeat(depth))
}

/// 入れ子の箱を深く重ねても、章の組版にかかる時間が、同じ数の箱を平らに並べた章の 30 倍を超えない。
/// 祖先の経路は 256 要素までしか数えないので、深さを 2 倍にして比べる方法では、直す前の遅さ
/// （`dl` 300 段が平らな章の約 280 倍、`details` 800 段が約 410 倍）が見えない。同じ数の箱を平らに並べた章を物差しにする。
/// 直した後の比は、`dl` が約 7 倍、`details` が約 8 倍。
#[test]
fn deeply_nested_definition_lists_are_laid_out_in_reasonable_time() {
    scaling::assert_within_factor(
        "dl 300 段と、平らな dl 300 個",
        30.0,
        || {
            let body = nested("<dl><dt>x</dt><dd>", "</dd></dl>", 300);
            timed_layout("nested-dl", &body, "", &small_settings())
        },
        || {
            let body = "<dl><dt>x</dt><dd>x</dd></dl>".repeat(300);
            timed_layout("flat-dl", &body, "", &small_settings())
        },
    );
}

#[test]
fn deeply_nested_details_are_laid_out_in_reasonable_time() {
    scaling::assert_within_factor(
        "details 800 段と、平らな details 800 個",
        30.0,
        || {
            let body = nested("<details><summary>x</summary>", "</details>", 800);
            timed_layout("nested-details", &body, "", &small_settings())
        },
        || {
            let body = "<details><summary>x</summary>x</details>".repeat(800);
            timed_layout("flat-details", &body, "", &small_settings())
        },
    );
}

/// 入れ子の深い章でも、ブロックと行内の文脈が写す祖先の経路の要素の数は、
/// ブロックの数 × 深さにならず、1 章で上限（約 210 万）までに収まる。
#[test]
fn ancestor_paths_copied_for_a_deeply_nested_chapter_stay_bounded() {
    let xhtml = format!(
        "<html><body>{}</body></html>",
        nested("<dl><dt>x</dt><dd>", "</dd></dl>", 13_000)
    );
    let blocks = hayate_kumihan::parse_chapter(&xhtml, "c.xhtml").blocks;
    assert!(blocks.len() > 10_000, "{}", blocks.len());
    let copied: usize = blocks
        .iter()
        .map(|b| {
            b.path.len()
                + b.inlines
                    .iter()
                    .map(|i| match i {
                        hayate_kumihan::Inline::Text { ctx, .. } => ctx.path.len(),
                        _ => 0,
                    })
                    .sum::<usize>()
        })
        .sum();
    assert!(
        copied < 2_500_000,
        "経路の写しが {copied} 要素ある（ブロック {}）",
        blocks.len()
    );
}

/// `:nth-child(… of S)` の規則を多く書いても、兄弟の多い章の組版が止まらない。
#[test]
fn many_nth_child_of_rules_are_matched_in_reasonable_time() {
    let css = "p:nth-child(2n+1 of .a){color:red}".repeat(300);
    let body = "<p class=\"a\">x</p>".repeat(150);
    let epub = single_chapter_epub("t", &format!("<style>{css}</style>"), &body);
    let (book, pages, errors, took) = open_and_layout("nth-of", "epub", &epub, &small_settings());
    assert!(book.is_ok());
    assert!(errors.is_empty(), "{errors:?}");
    assert!(!pages.is_empty());
    // 兄弟の数の 2 乗は数えるものの性質で、2 倍にした時間の比では確かめられない。
    // 止まらないことは、1 章の照合の仕事量の上限（`MAX_MATCH_WORK_PER_CHAPTER`）が受け持つ。
    // 手元のデバッグビルドで 1.5 秒かかるので、遅い CI でも落ちない上限にする。
    assert!(
        took < std::time::Duration::from_secs(30),
        "300 規則・兄弟 150 に {took:?} かかった"
    );
    eprintln!("nth-of: {took:?}");
}
