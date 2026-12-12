//! 細工した（敵意のある）本を開く・組む・読む回帰テスト。
//! 入力はテストの中で小さく作る。落ちる・止まる・メモリを使い果たす問題が、
//! 直ったあとに戻らないことを確かめる。
mod common;

use common::*;
use hayate_kumihan::LayoutSettings;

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
    let body = "<style>".repeat(1 << 19);
    let epub = single_chapter_epub("t", "", &body);
    let file = TempBook::new("style-open", "epub", &epub);
    let started = std::time::Instant::now();
    let book = hayate_kumihan::Engine::new().open_book(&file.0);
    assert!(book.is_ok(), "{:?}", book.err());
    // 開く処理だけを測る。以前は 3.5 MiB で数分かかった。
    assert!(started.elapsed().as_secs() < 30, "{:?}", started.elapsed());
}

#[test]
fn many_closed_script_and_style_elements_are_read_in_linear_time() {
    let body = "<style></style><script></script>".repeat(1 << 16);
    let epub = single_chapter_epub("t", "", &format!("{body}<p>本文です。</p>"));
    let file = TempBook::new("style-closed", "epub", &epub);
    let book = hayate_kumihan::Engine::new()
        .open_book(&file.0)
        .expect("開ける");
    // 文字位置の数え方（保存した記録の意味）に使う関数も、閉じた script・style を線形で読む。
    let started = std::time::Instant::now();
    let text = hayate_kumihan::reader_chapter_text(&book.chapters[0]);
    assert!(text.contains("本文です。"));
    assert!(started.elapsed().as_secs() < 30, "{:?}", started.elapsed());
}
