//! MathML の数式を、箱の寸法を持つ `Item::Math` に組む。

use super::{Glyph, Item, RunStyle, Shaper};

// ---------- MathML typesetting ----------
//
// A small box model: every MathML node becomes a box with width,
// ascent and descent relative to its baseline. Fractions stack
// numerator over denominator with a rule, roots get a radical
// sign and overline, scripts shrink and shift. This is not a
// full TeX engine (stretchy fences are scaled glyphs, not
// OpenType MATH variants),
// but it reads as mathematics instead of flattened text. Plain
// text / offsets still come from the flattened approximation.

#[derive(Debug)]
enum MathNode {
    Text(String),
    /// Stretchy operator (`<mo stretchy="true">` or a fence
    /// character): assembled from top/extension/middle/bottom
    /// pieces to the row height.
    Stretchy(String),
    Row(Vec<MathNode>),
    Frac(Box<MathNode>, Box<MathNode>),
    Sqrt(Box<MathNode>),
    Root(Box<MathNode>, Box<MathNode>),
    Sup(Box<MathNode>, Box<MathNode>),
    Sub(Box<MathNode>, Box<MathNode>),
    SubSup(Box<MathNode>, Box<MathNode>, Box<MathNode>),
    /// Centered under/over scripts (munder/mover/munderover):
    /// large operators (sum, product, integral) and accents.
    UnderOver {
        base: Box<MathNode>,
        under: Option<Box<MathNode>>,
        over: Option<Box<MathNode>>,
    },
    /// mtable: rows of cells, grid-aligned.
    Table {
        rows: Vec<Vec<MathNode>>,
        /// Per-column alignment from `columnalign` (left/center/right).
        column_align: Vec<String>,
        /// Per-cell alignment overrides from `mtd columnalign`.
        cell_align: Vec<Vec<Option<String>>>,
    },
    Space,
}

struct MathElem {
    tag: String,
    children: Vec<MathElem>,
    text: String,
    attrs: Vec<(String, String)>,
}

impl MathElem {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// Parse attributes out of a raw MathML tag body.
fn math_attrs(tag: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = tag;
    // Skip the element name.
    if let Some(pos) = rest.find(char::is_whitespace) {
        rest = &rest[pos..];
    } else {
        return out;
    }
    while let Some(eq) = rest.find('=') {
        let name = rest[..eq]
            .split_whitespace()
            .last()
            .unwrap_or("")
            .to_ascii_lowercase();
        let after = rest[eq + 1..].trim_start();
        let mut chars = after.chars();
        let Some(quote) = chars.next() else { break };
        if quote != '"' && quote != '\'' {
            break;
        }
        let Some(end) = after[1..].find(quote) else {
            break;
        };
        let value = &after[1..1 + end];
        if !name.is_empty() && out.len() < 32 {
            out.push((name, crate::html::decode_entities(value)));
        }
        rest = &after[1 + end + 1..];
    }
    out
}

/// Parse MathML markup into a shallow element tree. Bounded:
/// node count and depth are capped, malformed markup degrades
/// to whatever was parsed.
fn parse_math_elems(markup: &str) -> Option<MathElem> {
    const MAX_NODES: usize = 2000;
    const MAX_DEPTH: usize = 32;
    let mut nodes = 0usize;
    let mut stack: Vec<MathElem> = vec![MathElem {
        tag: "math".to_string(),
        children: Vec::new(),
        text: String::new(),
        attrs: Vec::new(),
    }];
    // 本文と同じ区切り方で読む。
    let mut lexer = crate::html::Lexer::new(markup);
    while let Some(lexeme) = lexer.next_lexeme() {
        if let Some(top) = stack.last_mut() {
            top.text
                .push_str(&crate::html::decode_entities(lexeme.text));
            if let Some(literal) = lexer.literal(&lexeme) {
                top.text.push_str(literal);
                continue;
            }
        }
        let Some(tag) = lexer.body(&lexeme) else {
            break;
        };
        let closing = tag.starts_with('/');
        let self_closing = tag.ends_with('/');
        let name = crate::html::tag_local_name(tag);
        if name.is_empty() || name == "math" && !closing {
            continue;
        }
        if closing {
            if stack.len() > 1 {
                if let Some(pos) = stack.iter().rposition(|e| e.tag == name) {
                    while stack.len() > pos {
                        let done = stack.pop().unwrap();
                        if let Some(parent) = stack.last_mut() {
                            parent.children.push(done);
                        }
                    }
                }
            }
            continue;
        }
        nodes += 1;
        if nodes > MAX_NODES {
            break;
        }
        let elem = MathElem {
            tag: name,
            children: Vec::new(),
            text: String::new(),
            attrs: math_attrs(tag),
        };
        if self_closing || stack.len() >= MAX_DEPTH {
            if let Some(parent) = stack.last_mut() {
                parent.children.push(elem);
            }
        } else {
            stack.push(elem);
        }
    }
    while stack.len() > 1 {
        let done = stack.pop().unwrap();
        if let Some(parent) = stack.last_mut() {
            parent.children.push(done);
        }
    }
    stack.pop()
}

fn math_node(elem: &MathElem) -> MathNode {
    let kids: Vec<MathNode> = elem.children.iter().map(math_node).collect();
    let take2 = |kids: Vec<MathNode>| -> (MathNode, MathNode) {
        let mut it = kids.into_iter();
        (
            it.next().unwrap_or(MathNode::Space),
            it.next().unwrap_or(MathNode::Space),
        )
    };
    match elem.tag.as_str() {
        "mi" | "mn" | "mo" | "mtext" | "ms" | "mchar" => {
            let text = if elem.text.trim().is_empty() && !kids.is_empty() {
                return MathNode::Row(kids);
            } else {
                elem.text.trim().to_string()
            };
            let stretchy = elem.tag == "mo"
                && elem.attr("stretchy").is_none_or(|v| v != "false")
                && text.chars().count() == 1
                && "()[]{}|‖⟨⟩⌈⌉⌊⌋".contains(text.chars().next().unwrap_or(' '));
            if stretchy {
                MathNode::Stretchy(text)
            } else {
                MathNode::Text(text)
            }
        }
        "mfrac" => {
            let (a, b) = take2(kids);
            MathNode::Frac(Box::new(a), Box::new(b))
        }
        "msqrt" => MathNode::Sqrt(Box::new(MathNode::Row(kids))),
        "mroot" => {
            let (a, b) = take2(kids);
            MathNode::Root(Box::new(a), Box::new(b))
        }
        "msup" => {
            let (a, b) = take2(kids);
            MathNode::Sup(Box::new(a), Box::new(b))
        }
        "msub" => {
            let (a, b) = take2(kids);
            MathNode::Sub(Box::new(a), Box::new(b))
        }
        "msubsup" => {
            let mut it = kids.into_iter();
            MathNode::SubSup(
                Box::new(it.next().unwrap_or(MathNode::Space)),
                Box::new(it.next().unwrap_or(MathNode::Space)),
                Box::new(it.next().unwrap_or(MathNode::Space)),
            )
        }
        "mover" => {
            let (a, b) = take2(kids);
            MathNode::UnderOver {
                base: Box::new(a),
                under: None,
                over: Some(Box::new(b)),
            }
        }
        "munder" => {
            let (a, b) = take2(kids);
            MathNode::UnderOver {
                base: Box::new(a),
                under: Some(Box::new(b)),
                over: None,
            }
        }
        "munderover" => {
            let mut it = kids.into_iter();
            MathNode::UnderOver {
                base: Box::new(it.next().unwrap_or(MathNode::Space)),
                under: Some(Box::new(it.next().unwrap_or(MathNode::Space))),
                over: Some(Box::new(it.next().unwrap_or(MathNode::Space))),
            }
        }
        "mtable" => {
            // Rows are mtr/mlabeledtr children (already mapped to
            // Row nodes of cells); cap the grid so a hostile
            // table cannot explode layout work.
            let rows: Vec<Vec<MathNode>> = elem
                .children
                .iter()
                .filter(|row| row.tag == "mtr" || row.tag == "mlabeledtr")
                .take(64)
                .map(|row| {
                    row.children
                        .iter()
                        .filter(|cell| cell.tag == "mtd")
                        .take(64)
                        .map(math_node)
                        .collect()
                })
                .collect();
            if rows.is_empty() {
                MathNode::Row(kids)
            } else {
                let column_align: Vec<String> = elem
                    .attr("columnalign")
                    .map(|v| {
                        v.split_whitespace()
                            .take(64)
                            .map(|a| a.to_ascii_lowercase())
                            .collect()
                    })
                    .unwrap_or_default();
                let cell_align: Vec<Vec<Option<String>>> = elem
                    .children
                    .iter()
                    .filter(|row| row.tag == "mtr" || row.tag == "mlabeledtr")
                    .take(64)
                    .map(|row| {
                        row.children
                            .iter()
                            .filter(|cell| cell.tag == "mtd")
                            .take(64)
                            .map(|cell| {
                                cell.attr("columnalign")
                                    .map(|a| a.trim().to_ascii_lowercase())
                            })
                            .collect()
                    })
                    .collect();
                MathNode::Table {
                    rows,
                    column_align,
                    cell_align,
                }
            }
        }
        "mspace" => MathNode::Space,
        "mfenced" => {
            let open = elem.attr("open").unwrap_or("(").to_string();
            let close = elem.attr("close").unwrap_or(")").to_string();
            let separators: Vec<char> = elem
                .attr("separators")
                .unwrap_or(",")
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            let mut row = vec![MathNode::Stretchy(open)];
            for (i, kid) in kids.into_iter().enumerate() {
                if i > 0 && !separators.is_empty() {
                    let sep = separators[(i - 1).min(separators.len() - 1)];
                    row.push(MathNode::Text(sep.to_string()));
                }
                row.push(kid);
            }
            row.push(MathNode::Stretchy(close));
            MathNode::Row(row)
        }
        "semantics" => kids.into_iter().next().unwrap_or(MathNode::Space),
        "annotation" | "annotation-xml" => MathNode::Space,
        // mrow, mstyle, merror, mtable/mtr/mtd (flattened),
        // and anything unknown: sequence of children, or its
        // own text when it has no element children.
        _ => {
            if kids.is_empty() {
                let text = elem.text.trim().to_string();
                if text.is_empty() {
                    MathNode::Space
                } else {
                    MathNode::Text(text)
                }
            } else {
                MathNode::Row(kids)
            }
        }
    }
}

/// A laid-out math box: glyphs and rules positioned relative to
/// the box's left edge and baseline (y down, so glyph tops are
/// negative).
struct MathBox {
    glyphs: Vec<(Glyph, f32, f32)>,
    rects: Vec<(f32, f32, f32, f32)>,
    width: f32,
    ascent: f32,
    descent: f32,
}

impl MathBox {
    fn empty() -> Self {
        MathBox {
            glyphs: Vec::new(),
            rects: Vec::new(),
            width: 0.0,
            ascent: 0.0,
            descent: 0.0,
        }
    }
    fn shift(&mut self, dx: f32, dy: f32) {
        for (_, x, y) in &mut self.glyphs {
            *x += dx;
            *y += dy;
        }
        for (x, y, _, _) in &mut self.rects {
            *x += dx;
            *y += dy;
        }
    }
    fn absorb(&mut self, mut other: MathBox, dx: f32, dy: f32) {
        other.shift(dx, dy);
        self.glyphs.extend(other.glyphs);
        self.rects.extend(other.rects);
    }
    fn scale(&mut self, factor: f32) {
        for (g, x, y) in &mut self.glyphs {
            *x *= factor;
            *y *= factor;
            g.font_size *= factor;
            g.advance *= factor;
        }
        for (x, y, w, h) in &mut self.rects {
            *x *= factor;
            *y *= factor;
            *w *= factor;
            *h *= factor;
        }
        self.width *= factor;
        self.ascent *= factor;
        self.descent *= factor;
    }
}

fn layout_math(
    node: &MathNode,
    size: f32,
    shaper: &mut Shaper,
    style: &RunStyle,
    offset: &mut usize,
) -> MathBox {
    match node {
        MathNode::Space => MathBox {
            width: size * 0.25,
            ascent: size * 0.8,
            descent: size * 0.2,
            ..MathBox::empty()
        },
        MathNode::Text(text) | MathNode::Stretchy(text) => {
            if text.is_empty() {
                return MathBox::empty();
            }
            let glyphs = shaper.shape(text, size, false, style, *offset);
            *offset += text.chars().count();
            let width: f32 = glyphs.iter().map(|g| g.advance).sum();
            let mut bx = MathBox {
                width,
                ascent: size * 0.8,
                descent: size * 0.2,
                ..MathBox::empty()
            };
            let mut x = 0.0;
            for g in glyphs {
                let advance = g.advance;
                bx.glyphs.push((g, x, -size * 0.8));
                x += advance;
            }
            bx
        }
        MathNode::Row(children) => {
            let mut bx = MathBox::empty();
            for child in children {
                let child_box = layout_math(child, size, shaper, style, offset);
                bx.ascent = bx.ascent.max(child_box.ascent);
                bx.descent = bx.descent.max(child_box.descent);
                let dx = bx.width;
                bx.width += child_box.width;
                bx.absorb(child_box, dx, 0.0);
            }
            if bx.ascent == 0.0 && bx.descent == 0.0 {
                bx.ascent = size * 0.8;
                bx.descent = size * 0.2;
            }
            // Stretchy fences: brackets around a tall row
            // (matrix, fraction) are assembled from
            // top/extension/middle/bottom pieces (⎛⎜⎝ etc.)
            // stacked to the row height — the OpenType MATH
            // glyph-assembly approach, without needing a MATH
            // table in the font. Fences without pieces fall
            // back to a scaled glyph.
            let height = bx.ascent + bx.descent;
            if height > size * 1.25 {
                fn pieces(ch: char) -> Option<(char, char, Option<char>, char)> {
                    // (top, extension, middle, bottom)
                    Some(match ch {
                        '(' => ('\u{239b}', '\u{239c}', None, '\u{239d}'),
                        ')' => ('\u{239e}', '\u{239f}', None, '\u{23a0}'),
                        '[' => ('\u{23a1}', '\u{23a2}', None, '\u{23a3}'),
                        ']' => ('\u{23a4}', '\u{23a5}', None, '\u{23a6}'),
                        '{' => ('\u{23a7}', '\u{23aa}', Some('\u{23a8}'), '\u{23a9}'),
                        '}' => ('\u{23ab}', '\u{23aa}', Some('\u{23ac}'), '\u{23ad}'),
                        '|' => ('\u{2502}', '\u{2502}', None, '\u{2502}'),
                        _ => return None,
                    })
                }
                let mut assembled: Vec<(Glyph, f32, f32)> = Vec::new();
                for (g, x, y) in bx.glyphs.drain(..) {
                    let is_fence = matches!(g.ch, '(' | ')' | '[' | ']' | '{' | '}' | '|')
                        && (g.font_size - size).abs() < 0.01;
                    if !is_fence {
                        assembled.push((g, x, y));
                        continue;
                    }
                    match pieces(g.ch) {
                        Some((top, ext, mid, bottom)) => {
                            let count = ((height / (size * 0.85)).ceil() as usize).clamp(2, 24);
                            let step = height / count as f32;
                            for i in 0..count {
                                let ch = if i == 0 {
                                    top
                                } else if i == count - 1 {
                                    bottom
                                } else if i == count / 2 {
                                    mid.unwrap_or(ext)
                                } else {
                                    ext
                                };
                                let mut piece_style = style.clone();
                                piece_style.emphasis = false;
                                if let Some(mut pg) = shaper
                                    .shape(&ch.to_string(), size, false, &piece_style, 0)
                                    .into_iter()
                                    .next()
                                    .filter(|pg| pg.glyph_id != 0)
                                {
                                    pg.annotation = true;
                                    pg.char_offset = g.char_offset;
                                    pg.char_len = 0;
                                    assembled.push((pg, x, -bx.ascent + step * i as f32));
                                } else {
                                    // Font lacks the piece: scaled
                                    // original glyph, once.
                                    if i == 0 {
                                        let mut scaled = g.clone();
                                        let factor = (height / size).min(3.5);
                                        scaled.font_size *= factor;
                                        scaled.advance *= factor;
                                        assembled.push((
                                            scaled,
                                            x,
                                            -bx.ascent + (height - size * factor * 0.8) / 2.0,
                                        ));
                                    }
                                    break;
                                }
                            }
                        }
                        None => assembled.push((g, x, y)),
                    }
                }
                bx.glyphs = assembled;
            }
            bx
        }
        MathNode::Frac(num, den) => {
            let small = size * 0.72;
            let num_box = layout_math(num, small, shaper, style, offset);
            let den_box = layout_math(den, small, shaper, style, offset);
            let pad = size * 0.18;
            let width = num_box.width.max(den_box.width) + pad * 2.0;
            let rule_y = -size * 0.28;
            let gap = size * 0.12;
            let rule_h = (size * 0.045).max(1.0);
            let num_baseline = rule_y - gap - num_box.descent;
            let den_baseline = rule_y + rule_h + gap + den_box.ascent;
            let mut bx = MathBox {
                width,
                ascent: -(num_baseline - num_box.ascent),
                descent: den_baseline + den_box.descent,
                ..MathBox::empty()
            };
            let num_dx = (width - num_box.width) / 2.0;
            bx.absorb(num_box, num_dx, num_baseline);
            bx.rects.push((0.0, rule_y, width, rule_h));
            let den_dx = (width - den_box.width) / 2.0;
            bx.absorb(den_box, den_dx, den_baseline);
            bx
        }
        MathNode::Sqrt(inner) | MathNode::Root(inner, _) => {
            let index = match node {
                MathNode::Root(_, index) => {
                    Some(layout_math(index, size * 0.55, shaper, style, offset))
                }
                _ => None,
            };
            let inner_box = layout_math(inner, size, shaper, style, offset);
            let radical = shaper.shape("√", size, false, style, *offset);
            let rad_w = radical.first().map(|g| g.advance).unwrap_or(size * 0.6);
            let index_w = index.as_ref().map(|b| b.width * 0.7).unwrap_or(0.0);
            let gap = size * 0.1;
            let rule_h = (size * 0.045).max(1.0);
            let mut bx = MathBox {
                width: index_w + rad_w + inner_box.width + gap,
                ascent: inner_box.ascent + gap + rule_h,
                descent: inner_box.descent,
                ..MathBox::empty()
            };
            if let Some(index_box) = index {
                let dy = -inner_box.ascent * 0.55;
                bx.absorb(index_box, 0.0, dy);
            }
            for g in radical {
                bx.glyphs.push((g, index_w, -inner_box.ascent));
            }
            let inner_dx = index_w + rad_w;
            bx.rects.push((
                inner_dx,
                -(inner_box.ascent + gap),
                inner_box.width + gap,
                rule_h,
            ));
            bx.absorb(inner_box, inner_dx, 0.0);
            bx
        }
        MathNode::Sup(base, sup) => {
            let base_box = layout_math(base, size, shaper, style, offset);
            let sup_box = layout_math(sup, size * 0.7, shaper, style, offset);
            let raise = size * 0.45;
            let mut bx = MathBox {
                width: base_box.width + sup_box.width,
                ascent: base_box.ascent.max(raise + sup_box.ascent),
                descent: base_box.descent,
                ..MathBox::empty()
            };
            let dx = base_box.width;
            bx.absorb(base_box, 0.0, 0.0);
            bx.absorb(sup_box, dx, -raise);
            bx
        }
        MathNode::Sub(base, sub) => {
            let base_box = layout_math(base, size, shaper, style, offset);
            let sub_box = layout_math(sub, size * 0.7, shaper, style, offset);
            let lower = size * 0.25;
            let mut bx = MathBox {
                width: base_box.width + sub_box.width,
                ascent: base_box.ascent,
                descent: base_box.descent.max(lower + sub_box.descent),
                ..MathBox::empty()
            };
            let dx = base_box.width;
            bx.absorb(base_box, 0.0, 0.0);
            bx.absorb(sub_box, dx, lower);
            bx
        }
        MathNode::SubSup(base, sub, sup) => {
            let base_box = layout_math(base, size, shaper, style, offset);
            let sub_box = layout_math(sub, size * 0.7, shaper, style, offset);
            let sup_box = layout_math(sup, size * 0.7, shaper, style, offset);
            let raise = size * 0.45;
            let lower = size * 0.25;
            let script_w = sub_box.width.max(sup_box.width);
            let mut bx = MathBox {
                width: base_box.width + script_w,
                ascent: base_box.ascent.max(raise + sup_box.ascent),
                descent: base_box.descent.max(lower + sub_box.descent),
                ..MathBox::empty()
            };
            let dx = base_box.width;
            bx.absorb(base_box, 0.0, 0.0);
            bx.absorb(sup_box, dx, -raise);
            bx.absorb(sub_box, dx, lower);
            bx
        }
        MathNode::UnderOver { base, under, over } => {
            // Large operators get a bigger base glyph; scripts
            // centre over/under it instead of sitting at the
            // upper/lower right like msup/msub.
            let base_text = match base.as_ref() {
                MathNode::Text(t) => t.trim().to_string(),
                _ => String::new(),
            };
            let large_op = base_text.chars().count() == 1
                && base_text
                    .chars()
                    .next()
                    .is_some_and(|c| "∑∏∫∮∬∭⋃⋂⨁⨂".contains(c));
            let base_size = if large_op { size * 1.35 } else { size };
            let base_box = layout_math(base, base_size, shaper, style, offset);
            let under_box = under
                .as_ref()
                .map(|n| layout_math(n, size * 0.7, shaper, style, offset));
            let over_box = over
                .as_ref()
                .map(|n| layout_math(n, size * 0.7, shaper, style, offset));
            let width = base_box
                .width
                .max(under_box.as_ref().map(|b| b.width).unwrap_or(0.0))
                .max(over_box.as_ref().map(|b| b.width).unwrap_or(0.0));
            let gap = size * 0.08;
            let over_h = over_box
                .as_ref()
                .map(|b| b.ascent + b.descent + gap)
                .unwrap_or(0.0);
            let under_h = under_box
                .as_ref()
                .map(|b| b.ascent + b.descent + gap)
                .unwrap_or(0.0);
            let mut bx = MathBox {
                width,
                ascent: base_box.ascent + over_h,
                descent: base_box.descent + under_h,
                ..MathBox::empty()
            };
            if let Some(over_box) = over_box {
                let dx = (width - over_box.width) / 2.0;
                let dy = -(base_box.ascent + gap + over_box.descent);
                bx.absorb(over_box, dx, dy);
            }
            let base_dx = (width - base_box.width) / 2.0;
            bx.absorb(base_box, base_dx, 0.0);
            if let Some(under_box) = under_box {
                let dx = (width - under_box.width) / 2.0;
                // Base descent is not in scope after absorb; use
                // the box descent minus the under script height.
                let dy = bx.descent - under_h + gap + under_box.ascent;
                bx.absorb(under_box, dx, dy);
            }
            bx
        }
        MathNode::Table {
            rows,
            column_align,
            cell_align,
        } => {
            let cell_size = size * 0.85;
            let mut grid: Vec<Vec<MathBox>> = rows
                .iter()
                .map(|row| {
                    row.iter()
                        .map(|cell| layout_math(cell, cell_size, shaper, style, offset))
                        .collect()
                })
                .collect();
            let cols = grid.iter().map(|r| r.len()).max().unwrap_or(0);
            let col_w: Vec<f32> = (0..cols)
                .map(|c| {
                    grid.iter()
                        .filter_map(|r| r.get(c))
                        .map(|b| b.width)
                        .fold(0.0f32, f32::max)
                })
                .collect();
            let row_h: Vec<f32> = grid
                .iter()
                .map(|r| {
                    r.iter()
                        .map(|b| b.ascent + b.descent)
                        .fold(cell_size, f32::max)
                })
                .collect();
            let col_gap = size * 0.45;
            let row_gap = size * 0.18;
            let width: f32 = col_w.iter().sum::<f32>() + col_gap * cols.saturating_sub(1) as f32;
            let height: f32 =
                row_h.iter().sum::<f32>() + row_gap * grid.len().saturating_sub(1) as f32;
            // Baseline through the vertical centre, like a
            // bracketed matrix in running text.
            let ascent = height / 2.0 + size * 0.3;
            let mut bx = MathBox {
                width,
                ascent,
                descent: height - ascent + size * 0.6,
                ..MathBox::empty()
            };
            let mut y_top = -ascent;
            for (r, row) in grid.iter_mut().enumerate() {
                let mut x = 0.0;
                for (c, cell) in row.iter_mut().enumerate() {
                    let cell = std::mem::replace(cell, MathBox::empty());
                    let align = cell_align
                        .get(r)
                        .and_then(|row| row.get(c))
                        .and_then(|a| a.as_deref())
                        .or_else(|| column_align.get(c).map(|a| a.as_str()))
                        .unwrap_or("center");
                    let dx = x + match align {
                        "left" => 0.0,
                        "right" => (col_w[c] - cell.width).max(0.0),
                        _ => (col_w[c] - cell.width) / 2.0,
                    };
                    let dy = y_top + (row_h[r] - (cell.ascent + cell.descent)) / 2.0 + cell.ascent;
                    bx.absorb(cell, dx, dy);
                    x += col_w[c] + col_gap;
                }
                y_top += row_h[r] + row_gap;
            }
            bx
        }
    }
}

/// Typeset a `<math>` element into an item. Falls back to the
/// flattened text when the markup yields no glyphs.
pub(super) fn math_item(
    markup: &str,
    size: f32,
    vertical: bool,
    max_width: f32,
    shaper: &mut Shaper,
    style: &RunStyle,
    base_offset: usize,
) -> Option<Item> {
    let root = parse_math_elems(markup)?;
    let node = math_node(&root);
    let mut offset = base_offset;
    let mut bx = layout_math(&node, size, shaper, style, &mut offset);
    if bx.glyphs.is_empty() || bx.width <= 0.0 {
        return None;
    }
    // A formula too wide for a vertical column is set sideways
    // (rotated), like a long Latin run, instead of shrinking to
    // illegibility. Otherwise keep it inside the page by
    // shrinking uniformly.
    let sideways = vertical && bx.width > size * 1.7;
    if !sideways && bx.width > max_width && max_width > 0.0 {
        bx.scale(max_width / bx.width);
    }
    let height = bx.ascent + bx.descent;
    let (advance, cross) = if sideways {
        (bx.width, height)
    } else if vertical {
        (height, bx.width)
    } else {
        (bx.width, height)
    };
    Some(Item::Math {
        glyphs: bx.glyphs,
        rects: bx.rects,
        width: bx.width,
        ascent: bx.ascent,
        height,
        advance,
        cross,
        sideways,
        color: style.color,
    })
}

#[cfg(test)]
mod reading_tests {
    use super::*;

    /// 式の組版の読みも、本文と同じ区切り方で読む。
    #[test]
    fn attribute_values_cdata_and_a_lone_less_than_are_read_as_in_the_body() {
        let root = parse_math_elems(
            "<math><mi title=\"a>b\">x</mi><mo><![CDATA[<]]></mo><mn>1<2</mn></math>",
        )
        .expect("a math tree");
        let texts: Vec<&str> = root.children.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["x", "<", "1<2"]);
    }
}
