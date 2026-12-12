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
