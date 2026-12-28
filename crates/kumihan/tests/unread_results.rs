//! 本を受ける公開の口が、読めない所を空の値にして返さないことの見張り。
//!
//! 公開 API の一覧（`docs/public-api.txt`）から、本を受けるのに `Result` を返さない口を引き、
//! 説明に理由を書いた名前だけが残ることを確かめる。新しい口を足してここに出たら、`Result` に
//! するか、理由を説明に書いて下の一覧に足す。

use std::collections::BTreeSet;

/// 本の持っている値、開いたときに決めた表、寸法の計算だけを返す口と、覚えを手放す口。
/// 章を読む口は、読めない章を空と取り違えない形のものだけ。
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
    "Book.release_memory",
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
    "BookSession.book",
    "BookSession.fonts",
    "BookSession.layout_environment_key",
    "BookSession.page_progression",
    "BookSession.release_memory",
    "BookSession.spread_direction",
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
    "ChapterCfi.chapter_index",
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

/// 本を持つ型。これらの `self` を取る口と、引数に受ける口を見る。
const HOLDING_A_BOOK: &[&str] = &["Book", "Chapter", "BookSession", "ChapterCfi"];

/// 括弧の深さが 0 の所の `) -> ` で、引数と返り値に分ける。引数の中の閉じ込みの矢印では
/// 分けない。
fn split_signature(signature: &str) -> (&str, &str) {
    let mut depth = 0usize;
    let mut split = None;
    for (at, c) in signature.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 && signature[at..].starts_with(") -> ") {
                    split = Some(at);
                }
            }
            _ => {}
        }
    }
    split.map_or((signature, ""), |at| {
        (&signature[..=at], &signature[at + 5..])
    })
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
}

/// 本を受ける（本を持つ型の口は `self` も本とみなす）のに、返り値に `Result` が無い口の名前。
/// 一覧が古いと見落とすので、一覧は `tools/public-api.sh --check` が今の API と比べる。
fn without_result(list: &str) -> BTreeSet<String> {
    let takes_book = |params: &str| words(params).any(|word| HOLDING_A_BOOK.contains(&word));
    let answers = |returned: &str| {
        returned
            .match_indices("Result<")
            .any(|(at, _)| !returned[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_'))
    };
    let mut found = BTreeSet::new();
    let mut type_name = "";
    for line in list.lines() {
        if let Some(method) = line.strip_prefix("    .") {
            let Some((name, signature)) = method.split_once(":fn") else {
                continue;
            };
            let (params, returned) = split_signature(signature);
            let of_book = HOLDING_A_BOOK.contains(&type_name) && params.contains("self:");
            if !answers(returned) && (of_book || takes_book(params)) {
                found.insert(format!("{type_name}.{name}"));
            }
        } else if let Some((name, signature)) = line.split_once(" | function | ") {
            let (params, returned) = split_signature(signature);
            if !answers(returned) && takes_book(params) {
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
