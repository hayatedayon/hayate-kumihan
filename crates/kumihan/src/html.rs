//! Chapter markup: XHTML into blocks and inlines.

mod base;
mod count_tree;
mod elem;
mod inert;
mod lex;
mod media;
mod model;
mod nodes;
mod origins;
#[cfg(test)]
mod origins_tests;
mod parse;
mod read;
mod ruby_pairs;
mod scan;
mod spans;
mod styles;
mod table;
mod table_grid;
mod tag;
#[cfg(test)]
mod time_tests;
mod tree;

pub(crate) use base::*;
pub(crate) use count_tree::*;
pub(crate) use elem::*;
pub(crate) use inert::*;
#[cfg(test)]
pub(crate) use lex::take_scanned;
pub(crate) use lex::{LexemeKind, Lexer, TagEnds};
pub(crate) use media::*;
pub use model::*;
pub(crate) use nodes::*;
pub(crate) use origins::*;
pub(crate) use parse::*;
pub use read::*;
pub(crate) use ruby_pairs::*;
pub(crate) use scan::*;
#[cfg(test)]
pub(crate) use spans::take_ruby_scans;
pub(crate) use spans::RubyEnds;
use spans::{foreign_close_tags, CloseTags, NextTags};
pub(crate) use styles::*;
pub use table::*;
pub(crate) use table_grid::*;
pub use tag::*;
pub(crate) use tree::*;

pub(crate) const BLOCK_TAGS: &[&str] = &[
    "p",
    "div",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "li",
    "blockquote",
    "section",
    "article",
    // Footnote bodies live in <aside epub:type="footnote">; treating
    // it as a block keeps its anchor on its own content.
    "aside",
    "tr",
    "dt",
    "dd",
    "figcaption",
    "pre",
    // DAISY DTBook structure.
    "level1",
    "level2",
    "level3",
    "level4",
    "level5",
    "level6",
    "sidebar",
    "note",
    "epigraph",
    "poem",
    "linegroup",
    "line",
    "list",
    "annotation",
    "author",
    "byline",
    "dateline",
    "docauthor",
    "doctitle",
    "covertitle",
    "bridgehead",
    "caption",
    "figure",
    "details",
    "summary",
    "header",
    "footer",
    "main",
    "nav",
    "address",
    "fieldset",
    "form",
    "hgroup",
    "search",
    "dl",
    "ol",
    "ul",
    "table",
    "prodnote",
    "imggroup",
];
pub(crate) const SKIP_TAGS: &[&str] = &["head", "style", "script", "title"];

/// 属性の値は、この長さで切る。要素の木と表に入り、セレクタの照合と読み上げが読む値の長さ。
pub(crate) const MAX_ATTR_VALUE_BYTES: usize = 8 * 1024;
/// 行き先として引く値（`src`・`href` など）と `style` の上限。
pub(crate) const MAX_DESTINATION_VALUE_BYTES: usize = 64 * 1024;
/// 行き先のうち `data:` の URL で始まるものと `srcset` の上限。復号して 64 MiB までの絵が、base64 で収まる。
pub(crate) const MAX_DATA_URL_VALUE_BYTES: usize = 96 * 1024 * 1024;
/// Element nesting deeper than this is flattened: every block and inline
/// walks its chain of ancestors (once per block for the style lookup and the
/// selector matching), and the open-element stack grows with the depth, so
/// unbounded depth is a CPU amplifier proportional to depth × blocks.
pub(crate) const MAX_ELEMENT_DEPTH: usize = 256;
/// 1 つのタグから読む属性の数の上限。
pub(crate) const MAX_ATTRIBUTES: usize = 32;
/// 属性と兄弟の関係を持つ要素の数の上限。
pub(crate) const MAX_META_NODES: usize = 200_000;

/// 中身を持たない要素。要素のスタックに積まない。
pub(crate) const VOID_ELEMENTS: &[&str] = &[
    "br", "img", "image", "hr", "meta", "link", "input", "source", "col", "wbr", "track", "area",
    "base",
];
/// 上限を超えたあとの表の行で、文字列がこのバイト数を超える要素は、属性を落として作る。
pub(crate) const HEAVY_ELEMENT_HEAP_BYTES: usize = 1024;
/// Blocks + inlines per chapter. A chapter of nothing but
/// `<br>` would otherwise mint millions of layout items/pages.
pub(crate) const MAX_CHAPTER_NODES: usize = 1_000_000;
pub(crate) const MAX_ANCHORS: usize = 10_000;

/// Warns about every picture a chapter shows that is not in the book. This is
/// for the formats whose pictures are all in [`Book::images`](crate::Book),
/// under the name the chapter uses. A picture named by a URL is left where it
/// is and is not warned about.
#[allow(dead_code)] // 形式の feature がどれも無いと、呼ぶ所が無い
pub(crate) fn warn_pictures_not_in_book(book: &mut crate::book::BookParts) {
    use crate::BookWarningKind::ResourceMissing;
    let mut warnings = crate::book::Warnings(std::mem::take(&mut book.warnings));
    for chapter in &book.chapters {
        if crate::cancel::is_cancelled() {
            break;
        }
        if !chapter.xhtml.contains("<img") {
            continue;
        }
        let cleaned = prepare(&chapter.xhtml);
        // `href` を持つ最初の `<base>` は画像より後ろにも書けるので、本文の読みと同じ決まりで先に選ぶ。
        let base = Base::of_cleaned(&chapter.href, &cleaned);
        let mut sources = Vec::new();
        let mut lexer = Lexer::new(&cleaned);
        while let Some(lexeme) = lexer.next_lexeme() {
            let Some(tag) = lexer.body(&lexeme) else {
                continue;
            };
            if tag.starts_with('/') {
                continue;
            }
            if tag_local_name(tag) == "img" {
                sources.extend(tag_attr(tag, "src"));
            }
        }
        for src in sources {
            let src = match &base {
                Some(base) => base.attribute("src", &src, false).into_owned(),
                None => src.into_owned(),
            };
            if src.starts_with("//") || crate::book::url_scheme(&src).is_some() {
                continue;
            }
            // The name is looked up as the typesetting does it.
            if src.is_empty() {
                warnings.push(ResourceMissing, None);
            } else if !book
                .images
                .contains_key(&crate::book::resolve(&chapter.href, &src))
            {
                warnings.push(ResourceMissing, Some(&src));
            }
        }
    }
    book.warnings = warnings.0;
}
