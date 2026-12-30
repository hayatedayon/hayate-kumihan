//! Prints the accessibility tree of a chapter, and finds the nodes that the
//! page list and the media overlays point to.
//!
//! ```text
//! cargo run -p hayate-kumihan --example a11y_tree -- book.epub [chapter]
//! ```

use std::error::Error;

use hayate_kumihan::assist::{A11yNode, A11yTree};

fn print(node: A11yNode<'_>) {
    let mut line = format!("{}{:?}", "  ".repeat(node.depth()), node.role());
    if let Some(name) = node.label() {
        line += &format!(" name={name:?}");
    }
    if let Some(description) = node.description() {
        line += &format!(" description={description:?}");
    }
    if !node.text().is_empty() {
        line += &format!(" text={:?}", node.text());
    }
    println!("{line}");
    for child in node.children() {
        print(child);
    }
}

/// The node for the element with this `id`, which need not be a node itself.
fn node_of_fragment<'a>(tree: &'a A11yTree, fragment: &str) -> Option<A11yNode<'a>> {
    tree.node_for_range(tree.range_of_element_id(fragment)?)
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next().ok_or("usage: a11y_tree book.epub [chapter]")?;
    let index: usize = args.next().map_or(Ok(0), |n| n.parse())?;
    let book = hayate_kumihan::open(&path)?;
    let tree = book
        .chapter(index)
        .ok_or("no chapter")?
        .accessibility_tree()?;
    print(tree.root());
    for entry in book.page_list() {
        if entry.chapter_index != Some(index) {
            continue;
        }
        if let Some(node) = entry
            .fragment
            .as_deref()
            .and_then(|f| node_of_fragment(&tree, f))
        {
            println!("page {:?}: {:?}", entry.label, node.role());
        }
    }
    for overlay in book.media_overlays() {
        if overlay.chapter_index != Some(index) {
            continue;
        }
        for clip in overlay.clips() {
            if let Some(node) = clip
                .fragment
                .as_deref()
                .and_then(|f| node_of_fragment(&tree, f))
            {
                println!("clip at {} ms: {:?}", clip.clip_begin_ms, node.role());
            }
        }
    }
    if !tree.limits_reached().is_empty() {
        eprintln!("limits reached: {:?}", tree.limits_reached());
    }
    Ok(())
}
