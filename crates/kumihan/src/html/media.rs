//! 画像の候補の選び方と、式・SVG の扱い。

use super::*;

/// Pick an image URL from a `srcset` value: the widest `w`
/// candidate, else the densest `x` candidate (capped at 2x so
/// a 4x asset does not crowd out the page), else the first.
/// Data URIs (which contain commas) are kept whole.
pub(crate) fn srcset_pick(srcset: &str) -> Option<String> {
    let mut best: Option<(f64, String)> = None;
    let mut rest = srcset.trim();
    while !rest.is_empty() {
        // URL: up to whitespace. A trailing comma on a bare URL
        // (no descriptors) is the candidate separator.
        let url_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let mut url = &rest[..url_end];
        let mut after = &rest[url_end..];
        let mut score = 1.0f64;
        if let Some(stripped) = url.strip_suffix(',') {
            if !url.starts_with("data:") {
                url = stripped;
            }
        } else {
            // Descriptors up to the next comma.
            let desc_end = after.find(',').unwrap_or(after.len());
            for token in after[..desc_end].split_whitespace() {
                if let Some(w) = token.strip_suffix('w') {
                    if let Ok(w) = w.parse::<f64>() {
                        score = w;
                    }
                } else if let Some(x) = token.strip_suffix('x') {
                    if let Ok(x) = x.parse::<f64>() {
                        score = x.min(2.0) * 1000.0;
                    }
                }
            }
            after = &after[desc_end..];
        }
        if !url.is_empty() && best.as_ref().is_none_or(|(s, _)| score > *s) {
            best = Some((score, url.to_string()));
        }
        rest = after.trim_start_matches([',', ' ', '\t', '\n', '\r']);
    }
    best.map(|(_, url)| url)
}

/// Byte index just past the closing tag matching the element
/// that starts at `tail[0]` (`<name ...>`), counting nested
/// elements of the same name. Nested `<svg>` (a badge inside a
/// figure) and `<math>` inside annotation-xml used to end the
/// capture at the inner close tag, truncating the markup and
/// leaking the remainder into the body text. Depth is capped;
/// unbalanced markup returns None.
pub(crate) fn element_end(tail: &str, name: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut pos = 0usize;
    while let Some(lt) = tail[pos..].find('<') {
        let lt = pos + lt;
        let gt = tail[lt..].find('>')? + lt;
        let tag = &tail[lt + 1..gt];
        let closing = tag.starts_with('/');
        let self_closing = tag.ends_with('/');
        if tag_local_name(tag) == name {
            if closing {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(gt + 1);
                }
            } else if !self_closing {
                depth += 1;
                if depth > MAX_ELEMENT_DEPTH {
                    return None;
                }
            }
        }
        pos = gt + 1;
    }
    None
}

/// Flatten MathML to a text approximation so formulae are not
/// dropped: `alttext` wins when present; otherwise text nodes in
/// document order with `/` for fractions, `^`/`_` for super/
/// subscripts and `√` for roots. This is deliberately not a
/// math typesetter (see README).
pub(crate) fn mathml_to_text(markup: &str) -> String {
    if let Some(alt) = tag_attr(markup, "alttext") {
        if !alt.trim().is_empty() {
            return alt;
        }
    }
    let mut out = String::new();
    // (tag, element children seen)
    let mut stack: Vec<(String, usize, String)> = Vec::new();
    // Inside mphantom / annotation / annotation-xml the content
    // is not rendered (phantom reserves space only; annotations
    // duplicate the presentation), so it must not enter the
    // plain text either.
    let mut hidden_depth = 0usize;
    let mut rest = markup;
    while let Some(lt) = rest.find('<') {
        let (text, tail) = rest.split_at(lt);
        if hidden_depth == 0 {
            let text = decode_entities(text);
            if !text.trim().is_empty() {
                out.push_str(text.trim());
            }
        }
        let Some(gt) = tail.find('>') else { break };
        let tag = &tail[1..gt];
        rest = &tail[gt + 1..];
        let closing = tag.starts_with('/');
        let self_closing = tag.ends_with('/');
        let name = tag_local_name(tag);
        if closing {
            if matches!(name.as_str(), "mphantom" | "annotation" | "annotation-xml")
                && hidden_depth > 0
            {
                hidden_depth -= 1;
            }
            let close_text = stack
                .iter()
                .rposition(|(t, _, _)| *t == name)
                .map(|pos| stack[pos].2.clone());
            if let Some(pos) = stack.iter().rposition(|(t, _, _)| *t == name) {
                stack.truncate(pos);
            }
            if hidden_depth == 0 {
                match name.as_str() {
                    "msqrt" | "mroot" => out.push(')'),
                    "mfenced" => out.push_str(close_text.as_deref().unwrap_or(")")),
                    "mtable" => out.push(']'),
                    "mtr" | "mlabeledtr" => out.push(';'),
                    _ => {}
                }
            }
            continue;
        }
        if matches!(name.as_str(), "mphantom" | "annotation" | "annotation-xml") && !self_closing {
            hidden_depth += 1;
        }
        if hidden_depth > 0 {
            if !self_closing && stack.len() < MAX_ELEMENT_DEPTH {
                stack.push((name, 0, String::new()));
            }
            continue;
        }
        // Separators before the 2nd/3rd element child of the
        // script/fraction/table constructs, so the flattened
        // text keeps the structure searchable: a/b, x^2, x_i,
        // x_i^2, sum_(i=0)^(n), matrix cells a,b;c,d.
        if let Some((parent, count, _)) = stack.last_mut() {
            if *count >= 1 {
                match (parent.as_str(), *count) {
                    ("mfrac", 1) => out.push('/'),
                    ("msup" | "mover", 1) => out.push('^'),
                    ("msub" | "munder", 1) => out.push('_'),
                    ("msubsup" | "munderover", 1) => out.push('_'),
                    ("msubsup" | "munderover", 2) => out.push('^'),
                    ("mroot", 1) => out.push_str(")^("),
                    ("mtd", _) => {}
                    ("mtr" | "mlabeledtr", _) => out.push(','),
                    _ => {}
                }
            }
            *count += 1;
        }
        let mut close_text = String::new();
        match name.as_str() {
            "msqrt" | "mroot" => out.push_str("√("),
            "mfenced" => {
                let open = tag_attr(tag, "open").unwrap_or_else(|| "(".to_string());
                close_text = tag_attr(tag, "close").unwrap_or_else(|| match open.as_str() {
                    "[" => "]".to_string(),
                    "{" => "}".to_string(),
                    _ => ")".to_string(),
                });
                out.push_str(&open);
            }
            "mtable" => out.push('['),
            "mspace" => out.push(' '),
            _ => {}
        }
        if name == "mfenced" && self_closing {
            out.push_str(&close_text);
        }
        if !self_closing && stack.len() < MAX_ELEMENT_DEPTH {
            stack.push((name, 0, close_text));
        }
        if out.len() > 64 * 1024 {
            break;
        }
    }
    out
}
