//! 章を読む入口。

use std::collections::HashMap;

use super::*;
use crate::book::*;

/// 章の本文。決まりは [`Chapter::plain_text`] の説明。
pub(crate) fn chapter_plain_text(chapter: &ChapterPart) -> String {
    crate::book::guarded_default(|| plain_text_of_markup(&chapter.xhtml, &chapter.href))
}

/// `chapter_plain_text` と同じ読み。章の一部（頭の何バイトか）も読める。
/// 本文と、字の出どころ。本文の読みと同じ読み方で、同じ字を数える。
///
/// 覚えに入る読みなので、解析が落ちたら空にせず、呼ぶ側の守りまで伝える。
pub(crate) fn trace_origins(xhtml: &str, chapter_href: &str) -> (String, Vec<OriginRun>) {
    #[cfg(test)]
    fault::check("origins");
    let mut runs = Vec::new();
    let parsed = parse_chapter_traced(
        xhtml,
        chapter_href,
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
    (parsed.plain_text, runs)
}

/// 塊を作らない読み（[`trace_origins`] の設定）。`traced` で出どころも控える。
#[cfg(test)]
pub(crate) fn parse_chapter_light(xhtml: &str, chapter_href: &str, traced: bool) -> ParsedChapter {
    let mut runs = Vec::new();
    parse_chapter_traced(
        xhtml,
        chapter_href,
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
        traced.then_some(&mut runs),
    )
}

pub(crate) fn plain_text_of_markup(xhtml: &str, href: &str) -> String {
    plain_text_of_markup_limited(xhtml, href, None)
}

/// [`plain_text_of_markup`] のうち、先頭の字（`char::is_alphabetic`）`letters` 個までが要るときの読み。
/// その数がたまった所で読むのをやめるので、返る本文は短いことがある。
pub(crate) fn plain_text_of_markup_letters(xhtml: &str, href: &str, letters: usize) -> String {
    plain_text_of_markup_limited(xhtml, href, Some(letters))
}

fn plain_text_of_markup_limited(xhtml: &str, href: &str, letters: Option<usize>) -> String {
    crate::book::guarded_default(|| parse_plain_text(xhtml, href, letters))
}

/// 章の本文。解析が落ちたら `Err`。覚えに入れる読みは、空の字にしないようにこちらを使う。
pub(crate) fn try_chapter_plain_text(xhtml: &str, href: &str) -> crate::Result<String> {
    crate::book::guard(|| Ok(parse_plain_text(xhtml, href, None)))
}

fn parse_plain_text(xhtml: &str, href: &str, letters: Option<usize>) -> String {
    #[cfg(test)]
    fault::check("content");
    parse_chapter_limited(
        xhtml,
        href,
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
        None,
        letters,
    )
    .plain_text
}

/// `chapter_plain_text` の本文と、その字の位置が指す行内の並び。要素の表と意味の情報は作らない。
pub(crate) fn plain_text_and_blocks(xhtml: &str, href: &str) -> (String, Vec<Block>) {
    let parsed = parse_chapter_inner(
        xhtml,
        href,
        ParseChapterOpts {
            relations: None,
            build_plain_text: true,
            build_semantics: false,
            build_blocks: false,
            mark_headings: false,
            keep_blocks: true,
            media: None,
            mark_empty: false,
            number_elements: false,
            mark_places: false,
            all_attrs: false,
        },
    );
    (parsed.plain_text, parsed.blocks)
}

/// Extract blocks of inline content (text, ruby, images) from an XHTML
/// document. `chapter_href` is the archive path of the document, used to
/// resolve relative image sources. Deliberately minimal: no nested-block
/// layout; block tags simply delimit blocks and carry tag/class for CSS.
#[cfg(test)]
pub fn parse_blocks(xhtml: &str, chapter_href: &str) -> Vec<Block> {
    crate::book::guarded_default(|| parse_chapter(xhtml, chapter_href).blocks)
}
#[derive(Clone, Copy)]
pub(crate) struct ParseChapterOpts {
    pub(super) relations: Option<crate::css::SelectorRelations>,
    pub(super) build_plain_text: bool,
    pub(super) build_semantics: bool,
    pub(super) build_blocks: bool,
    /// 見出し（`h1`〜`h3`）の位置を控える。見出しから目次を作る読みだけが使う。
    pub(super) mark_headings: bool,
    /// `build_blocks` が false でも、行内の並びを持つ塊を返す（要素の表と文脈は作らない）。
    pub(super) keep_blocks: bool,
    /// 字の無い行内の要素の場所にも、空の字の行を置く（`::before`・`::after` のある本の組版）。
    pub(super) mark_empty: bool,
    /// `<picture>` の `source` の `media` を評価する画面。`None` は、`media` のある
    /// `source` を選ばない。
    pub(super) media: Option<MediaTarget>,
    /// 要素の表の行に、章の開きタグの順の番号を控える。
    pub(super) number_elements: bool,
    /// `id` か改ページの印を持つ字の無い要素にも、行と空の字を置く（木を作る読み）。本の中の
    /// 場所を指す先になる。
    pub(super) mark_places: bool,
    /// `number_elements` でも、要素の属性を全部残す（CSS を照合する呼び手）。
    pub(super) all_attrs: bool,
}

/// `media` を評価する画面の大きさと配色。
#[derive(Clone, Copy)]
pub(crate) struct MediaTarget {
    pub(crate) width: f32,
    pub(crate) height: f32,
    pub(crate) color_scheme: crate::ColorScheme,
}

impl MediaTarget {
    pub(super) fn matches(self, query: &str) -> bool {
        crate::css::eval_media_in(query, self.width, self.height, self.color_scheme)
    }
}

/// 見出し（`h1`〜`h3`）の開きタグごとの、下ごしらえした字の中のバイト位置と、その見出しの
/// 最初の見える字の文字位置。バイト位置の順に並ぶ。
pub(crate) fn heading_positions(xhtml: &str, chapter_href: &str) -> Vec<(usize, usize)> {
    crate::book::guarded_default(|| {
        parse_chapter_inner(
            xhtml,
            chapter_href,
            ParseChapterOpts {
                relations: None,
                build_plain_text: false,
                build_semantics: false,
                build_blocks: false,
                mark_headings: true,
                keep_blocks: false,
                media: None,
                mark_empty: false,
                number_elements: false,
                mark_places: false,
                all_attrs: false,
            },
        )
        .headings
    })
}

/// [`parse_blocks_for_screen`] の、画面を指定しない形。
#[cfg(test)]
pub(crate) fn parse_blocks_for_layout(
    xhtml: &str,
    chapter_href: &str,
    relations: crate::css::SelectorRelations,
    mark_empty: bool,
) -> (Vec<Block>, ElemTable, HashMap<String, usize>) {
    parse_blocks_for_screen(xhtml, chapter_href, relations, None, mark_empty)
}

/// 組版用にブロックと章内アンカーだけを抽出する。
/// スタイルシートが要求する要素関係だけを構築し、本文文字列や意味情報の生成を省く。
/// `<picture>` の `source` の `media` は `media` の画面で選ぶ。
pub(crate) fn parse_blocks_for_screen(
    xhtml: &str,
    chapter_href: &str,
    relations: crate::css::SelectorRelations,
    media: Option<MediaTarget>,
    mark_empty: bool,
) -> (Vec<Block>, ElemTable, HashMap<String, usize>) {
    let parsed = parse_chapter_inner(
        xhtml,
        chapter_href,
        ParseChapterOpts {
            relations: Some(relations),
            build_plain_text: false,
            build_semantics: false,
            build_blocks: true,
            mark_headings: false,
            keep_blocks: false,
            media,
            mark_empty,
            number_elements: false,
            mark_places: false,
            all_attrs: false,
        },
    );
    (parsed.blocks, parsed.elems, parsed.anchors)
}

/// 章内の `id -> 文字位置` 対応だけを抽出する。
/// 要素の親子・兄弟メタデータやインライン経路の複製を省き、リンク先の解決
/// （組版の章内リンク、本を開くときの目次とメディアオーバーレイ）を高速化する。
/// 返す文字位置は `parse_chapter` の `anchors` と同じ。
pub(crate) fn parse_chapter_anchors(xhtml: &str, chapter_href: &str) -> HashMap<String, usize> {
    parse_chapter_inner(
        xhtml,
        chapter_href,
        ParseChapterOpts {
            relations: None,
            build_plain_text: false,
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
    )
    .anchors
}

/// Like [`parse_blocks`], plus plain text and `id` anchors.
#[cfg_attr(
    not(test),
    allow(
        dead_code,
        reason = "呼び手は関係なしの読みに替えた。全部の関係を作る読みはテストが使う"
    )
)]
pub fn parse_chapter(xhtml: &str, chapter_href: &str) -> ParsedChapter {
    crate::book::guarded(
        || ParsedChapter {
            blocks: Vec::new(),
            elems: ElemTable::default(),
            plain_text: String::new(),
            anchors: HashMap::new(),
            semantics: Vec::new(),
            headings: Vec::new(),
            objects: Vec::new(),
            places: Vec::new(),
            has_ids: false,
            has_references: false,
        },
        || {
            parse_chapter_inner(
                xhtml,
                chapter_href,
                ParseChapterOpts {
                    relations: Some(crate::css::SelectorRelations::all()),
                    build_plain_text: true,
                    build_semantics: true,
                    build_blocks: true,
                    mark_headings: false,
                    keep_blocks: false,
                    media: None,
                    mark_empty: false,
                    number_elements: false,
                    mark_places: false,
                    all_attrs: false,
                },
            )
        },
    )
}

/// [`parse_chapter_without_relations`] と同じ読みで、要素の番号も控える
/// （[`ElemTable::number`]）。
#[cfg_attr(not(test), allow(dead_code, reason = "読み上げの木が使う"))]
pub(crate) fn parse_chapter_numbered(xhtml: &str, chapter_href: &str) -> ParsedChapter {
    parse_numbered(xhtml, chapter_href, true)
}

/// 読み上げる字を作る読み。[`parse_chapter_numbered`] の、字の無い要素の行を足さない物。
pub(crate) fn parse_chapter_numbered_for_speech(xhtml: &str, chapter_href: &str) -> ParsedChapter {
    parse_numbered(xhtml, chapter_href, false)
}

fn parse_numbered(xhtml: &str, chapter_href: &str, mark_places: bool) -> ParsedChapter {
    parse_chapter_inner(
        xhtml,
        chapter_href,
        ParseChapterOpts {
            // 属性は要素の木を作る読みでしか入らない。関係の一覧は要らない。
            relations: Some(crate::css::SelectorRelations {
                prev_siblings: false,
                next_siblings: false,
                has_tree: false,
                br_order: false,
                positional: false,
                table_display: false,
            }),
            build_plain_text: true,
            build_semantics: false,
            build_blocks: true,
            mark_headings: false,
            keep_blocks: false,
            media: None,
            mark_empty: false,
            number_elements: true,
            mark_places,
            all_attrs: false,
        },
    )
}

/// [`parse_chapter_numbered`] を、CSS の照合にも使える形で読む。要素の関係と属性を残し、
/// `<picture>` の `source` は `media` の画面で選ぶ。
pub(crate) fn parse_chapter_numbered_for_screen(
    xhtml: &str,
    chapter_href: &str,
    relations: crate::css::SelectorRelations,
    media: Option<MediaTarget>,
    mark_empty: bool,
) -> ParsedChapter {
    parse_chapter_inner(
        xhtml,
        chapter_href,
        ParseChapterOpts {
            relations: Some(relations),
            build_plain_text: true,
            build_semantics: false,
            build_blocks: true,
            mark_headings: false,
            keep_blocks: false,
            media,
            mark_empty,
            number_elements: true,
            mark_places: true,
            all_attrs: true,
        },
    )
}

/// 兄弟・子孫の一覧を作らない `parse_chapter`。
/// 本文・ブロック・意味の印・アンカーは `parse_chapter` と同じで、要素の関係
/// （前・次の兄弟、子、子孫、後ろの兄弟）だけが引けなくなる。CSS を照合しない呼び手が使う。
#[cfg(test)]
pub(crate) fn parse_chapter_without_relations(xhtml: &str, chapter_href: &str) -> ParsedChapter {
    crate::book::guarded(
        || ParsedChapter {
            blocks: Vec::new(),
            elems: ElemTable::default(),
            plain_text: String::new(),
            anchors: HashMap::new(),
            semantics: Vec::new(),
            headings: Vec::new(),
            objects: Vec::new(),
            places: Vec::new(),
            has_ids: false,
            has_references: false,
        },
        || parse_chapter_to_report(xhtml, chapter_href),
    )
}

/// [`parse_chapter_without_relations`] と同じ読み。解析が落ちたら空にせず、呼ぶ側の守りまで伝える。
/// `Result` を返す口が使う。
pub(crate) fn parse_chapter_to_report(xhtml: &str, chapter_href: &str) -> ParsedChapter {
    parse_chapter_inner(
        xhtml,
        chapter_href,
        ParseChapterOpts {
            relations: Some(crate::css::SelectorRelations::default()),
            build_plain_text: true,
            build_semantics: true,
            build_blocks: true,
            mark_headings: false,
            keep_blocks: false,
            media: None,
            mark_empty: false,
            number_elements: false,
            mark_places: false,
            all_attrs: false,
        },
    )
}

/// Resolve an `<a href>` against the chapter: in-book targets become
/// archive paths with the fragment kept; allowed external URLs
/// (http/https/mailto/tel) stay raw. Dangerous schemes
/// (`javascript:`, `data:`, `file:`, `vbscript:`, obfuscated
/// variants included) resolve to an empty string, which callers
/// treat as "no link".
pub fn resolve_link(chapter_href: &str, href: &str) -> String {
    let href = href.trim();
    match url_scheme(href) {
        Some(scheme) if scheme_allowed(&scheme) => return href.to_string(),
        Some(_) => return String::new(),
        None => {}
    }
    match href.split_once('#') {
        Some((path, frag)) if !path.is_empty() => {
            format!("{}#{}", resolve(chapter_href, path), percent_decode(frag))
        }
        Some((_, frag)) => format!("{}#{}", chapter_href, percent_decode(frag)),
        None => resolve(chapter_href, href),
    }
}
