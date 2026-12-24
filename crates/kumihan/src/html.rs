//! Chapter markup: XHTML into blocks and inlines.

mod elem;
mod inert;
mod lex;
mod media;
mod model;
mod nodes;
mod parse;
mod read;
mod scan;
mod spans;
mod styles;
mod table;
mod tag;
#[cfg(test)]
mod time_tests;
mod tree;

pub(crate) use elem::*;
pub(crate) use inert::*;
#[cfg(test)]
pub(crate) use lex::take_scanned;
pub(crate) use lex::{LexemeKind, Lexer, TagEnds};
pub(crate) use media::*;
pub use model::*;
pub(crate) use nodes::*;
pub(crate) use parse::*;
pub use read::*;
pub(crate) use scan::*;
#[cfg(test)]
pub(crate) use spans::take_ruby_scans;
pub(crate) use spans::RubyEnds;
use spans::{foreign_close_tags, CloseTags, NextTags};
pub(crate) use styles::*;
pub use table::*;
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

/// Attribute values longer than this are truncated (a crafted
/// 30 MiB `style`/`class` attribute must not become one huge string
/// in the element table or be re-parsed per element).
pub(crate) const MAX_ATTR_VALUE_BYTES: usize = 8192;
/// Element nesting deeper than this is flattened: every block and inline
/// walks its chain of ancestors (once per block for the style lookup and the
/// selector matching), and the open-element stack grows with the depth, so
/// unbounded depth is a CPU amplifier proportional to depth × blocks.
pub(crate) const MAX_ELEMENT_DEPTH: usize = 256;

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
