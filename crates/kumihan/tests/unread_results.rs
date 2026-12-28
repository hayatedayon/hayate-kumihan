//! 本を受ける公開の口が、読めない所を空の値にして返さないことの見張り。
//!
//! 公開 API の一覧（`docs/public-api.txt`）から、本を受けるのに `Result` を返さない口を引き、
//! 説明に理由を書いた名前だけが残ることを確かめる。新しい口を足してここに出たら、`Result` に
//! するか、理由を説明に書いて下の一覧に足す。

use std::collections::BTreeSet;

/// 本の持っている値、開いたときに決めた表、寸法の計算だけを返す口。章を読む口は、
/// 読めない章を空と取り違えない形のものだけ。
const WITHOUT_RESULT: &[&str] = &[
    "Book.chapter",
    "Book.chapters",
    "Book.content_features",
    "Book.cover",
    "Book.cover_bytes",
    "Book.fixed_layout_pages",
    "Book.guide",
    "Book.image",
    "Book.image_hrefs",
    "Book.image_info",
    "Book.image_infos",
    "Book.info",
    "Book.is_fixed_layout",
    "Book.landmarks",
    "Book.language",
    "Book.media_overlays",
    "Book.metadata",
    "Book.page_list",
    "Book.page_progression",
    "Book.rendition",
    "Book.renditions",
    "Book.selected_rendition",
    "Book.shares_content_with",
    "Book.spine_cfi_step",
    "Book.title",
    "Book.toc",
    "Book.warnings",
    "Book.with_language",
    "Book.without_language",
    "Book.writing_mode",
    "Chapter.href",
    "Chapter.idref",
    "Chapter.in_flow",
    "Chapter.index",
    "Chapter.itemref_id",
    "Chapter.linear",
    "Chapter.overlay_position_at",
    "Chapter.semantic_types",
    "Chapter.spine_index",
    "Chapter.title",
    "PaginationCache.builder",
    "PaginationCache.page_labels",
    "contents::effective_page_progression",
    "contents::spread_direction_for_book",
    "contents::toc_entry_at",
    "contents::toc_entry_index_at",
    "contents::toc_path_at",
    "cover::cover_image",
    "fixed_layout::can_choose_fixed_view",
    "fixed_layout::can_shift_fixed_spread",
    "fixed_layout::fixed_layout_scroll_placements",
    "fixed_layout::fixed_layout_spreads",
    "fixed_layout::fixed_layout_spreads_with_options",
    "fixed_layout::fixed_layout_width_placement",
    "fixed_layout::should_show_spread",
    "media_overlay::overlay_time_for_offset",
    "media_overlay::overlay_total_duration_ms",
    "reading::bookmark_heading",
    "reading::page_labels",
];

/// 引数に本を受ける（`Book` と `Chapter` の口は `self` も本とみなす）のに、返り値に
/// `Result` が無い口の名前。
fn without_result(list: &str) -> BTreeSet<String> {
    let takes_book = |params: &str| {
        params
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .any(|word| word == "Book")
    };
    let answers = |signature: &str| match signature.split_once(") -> ") {
        Some((params, returned)) => (params.to_string(), returned.contains("Result<")),
        None => (signature.to_string(), false),
    };
    let mut found = BTreeSet::new();
    let mut type_name = "";
    for line in list.lines() {
        if let Some(method) = line.strip_prefix("    .") {
            let Some((name, signature)) = method.split_once(":fn") else {
                continue;
            };
            let (params, result) = answers(signature);
            let of_book = matches!(type_name, "Book" | "Chapter") && params.contains("self:");
            if !result && (of_book || takes_book(&params)) {
                found.insert(format!("{type_name}.{name}"));
            }
        } else if let Some((name, signature)) = line.split_once(" | function | ") {
            let (params, result) = answers(signature);
            if !result && takes_book(&params) {
                found.insert(name.to_string());
            }
        } else if !line.starts_with(' ') {
            let full = line.split(" |").next().unwrap_or_default();
            type_name = full.rsplit("::").next().unwrap_or_default();
        }
    }
    found
}

#[test]
fn only_the_documented_functions_that_take_a_book_return_no_result() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/public-api.txt");
    let list = std::fs::read_to_string(path).expect("the public API list");
    let found = without_result(&list);
    let expected: BTreeSet<String> = WITHOUT_RESULT.iter().map(|s| s.to_string()).collect();
    let added: Vec<_> = found.difference(&expected).collect();
    let gone: Vec<_> = expected.difference(&found).collect();
    assert!(
        added.is_empty() && gone.is_empty(),
        "new without a Result: {added:?}; listed but gone: {gone:?}"
    );
}
