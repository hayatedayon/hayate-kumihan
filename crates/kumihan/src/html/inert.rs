//! コメントと、読まない所（`epub:switch` の使われない枝・`epub:trigger`・`<template>`）を取り除く。

use super::*;

/// Drop HTML comments so that a `>` inside one cannot end a
/// "tag" early and leak the rest of the comment into the text.
/// Text inside `script` / `style` and CDATA sections is left as
/// it is, because `<!--` there is not a comment start for the
/// scanners that skip them.
pub(crate) fn strip_html_comments(xhtml: &str) -> std::borrow::Cow<'_, str> {
    if !xhtml.contains("<!--") {
        return std::borrow::Cow::Borrowed(xhtml);
    }
    let mut out = String::with_capacity(xhtml.len());
    let mut rest = xhtml;
    while let Some(lt) = rest.find('<') {
        out.push_str(&rest[..lt]);
        let tail = &rest[lt..];
        if let Some(len) = html_comment_len(tail) {
            rest = &tail[len..];
            continue;
        }
        if tail.starts_with("<![CDATA[") {
            let end = tail.find("]]>").map_or(tail.len(), |e| e + 3);
            out.push_str(&tail[..end]);
            rest = &tail[end..];
            continue;
        }
        let starts_tag = tail[1..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?'));
        if !starts_tag {
            out.push('<');
            rest = &tail[1..];
            continue;
        }
        let Some(gt) = tag_end(tail) else {
            out.push_str(tail);
            return std::borrow::Cow::Owned(out);
        };
        out.push_str(&tail[..=gt]);
        rest = &tail[gt + 1..];
        let tag = &tail[1..gt];
        let raw = ["script", "style"].into_iter().find(|name| {
            !tag.ends_with('/')
                && tag.len() >= name.len()
                && tag.as_bytes()[..name.len()].eq_ignore_ascii_case(name.as_bytes())
                && tag[name.len()..]
                    .chars()
                    .next()
                    .is_none_or(|c| c.is_ascii_whitespace())
        });
        if let Some(name) = raw {
            let end = find_ascii_ci(rest, &format!("</{name}")).unwrap_or(rest.len());
            out.push_str(&rest[..end]);
            rest = &rest[end..];
        }
    }
    out.push_str(rest);
    std::borrow::Cow::Owned(out)
}

/// Span (start, end) of the element whose opening tag is at
/// `tail[0]`, counting nested elements with the same qualified
/// name. `None` when unbalanced or deeper than the cap.
pub(crate) fn qname_element_span(tail: &str, qname: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut pos = 0usize;
    while let Some(lt) = tail[pos..].find('<') {
        let lt = pos + lt;
        let gt = lt + tag_end(&tail[lt..])?;
        let tag = &tail[lt + 1..gt];
        let closing = tag.starts_with('/');
        let self_closing = tag.trim_end().ends_with('/');
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
            .collect::<String>()
            .to_ascii_lowercase();
        if name == qname {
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

/// Inner content of the element spanning `markup` (opening tag
/// through its matching close tag).
pub(crate) fn element_inner(markup: &str) -> &str {
    let Some(gt) = tag_end(markup) else {
        return "";
    };
    let inner = &markup[gt + 1..];
    match inner.rfind("</") {
        Some(pos) => &inner[..pos],
        None => inner,
    }
}

/// Choose the branch of an `epub:switch`: the first
/// `epub:case` whose `required-namespace` this core supports,
/// else the `epub:default` content, else nothing. Returns the
/// chosen inner markup (the case/default wrapper is dropped).
pub(crate) fn switch_branch(markup: &str) -> String {
    let inner = element_inner(markup);
    let mut default: Option<String> = None;
    let mut rest = inner;
    while let Some(lt) = rest.find('<') {
        let tail = &rest[lt..];
        let Some(gt) = tag_end(tail) else { break };
        let tag = &tail[1..gt];
        let (prefix, local) = tag_qname(tag);
        let is_epub = prefix.as_deref() == Some("epub");
        if is_epub && (local == "case" || local == "default") && !tag.starts_with('/') {
            let qname = format!("epub:{local}");
            let Some(span) = qname_element_span(tail, &qname) else {
                break;
            };
            let branch = &tail[..span];
            if local == "default" {
                if default.is_none() {
                    default = Some(element_inner(branch).to_string());
                }
            } else {
                let required = tag_attr(tag, "required-namespace")
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if SUPPORTED_SWITCH_NS.contains(&required.trim()) {
                    return element_inner(branch).to_string();
                }
            }
            rest = &tail[span..];
        } else {
            rest = &tail[gt + 1..];
        }
    }
    default.unwrap_or_default()
}

/// Remove inert / conditional markup before parsing, so the
/// metadata pre-scan and the main parser see the same tree:
/// `epub:switch` is replaced by its chosen branch,
/// `epub:trigger` (deprecated media control; playback is out
/// of scope) and `<template>` contents are dropped. Nested
/// switches inside a chosen branch are resolved recursively.
pub(crate) fn strip_inert_markup(xhtml: &str, depth: usize) -> String {
    if depth > 8
        || (!xhtml.contains("switch") && !xhtml.contains("template") && !xhtml.contains("trigger"))
    {
        return xhtml.to_string();
    }
    let mut out = String::with_capacity(xhtml.len());
    let mut rest = xhtml;
    while let Some(lt) = rest.find('<') {
        out.push_str(&rest[..lt]);
        let tail = &rest[lt..];
        let Some(gt) = tag_end(tail) else {
            out.push_str(tail);
            return out;
        };
        let tag = &tail[1..gt];
        let (prefix, local) = tag_qname(tag);
        let closing = tag.starts_with('/');
        let self_closing = tag.trim_end().ends_with('/');
        let epub = prefix.as_deref() == Some("epub");
        if !closing && !self_closing && ((epub && local == "switch") || local == "template") {
            let qname = if epub {
                format!("epub:{local}")
            } else {
                local.clone()
            };
            if let Some(span) = qname_element_span(tail, &qname) {
                if epub {
                    let branch = switch_branch(&tail[..span]);
                    out.push_str(&strip_inert_markup(&branch, depth + 1));
                }
                // <template> content is inert: dropped whole.
                rest = &tail[span..];
                continue;
            }
        }
        if epub && local == "trigger" {
            if !closing && !self_closing {
                if let Some(span) = qname_element_span(tail, "epub:trigger") {
                    rest = &tail[span..];
                    continue;
                }
            }
            rest = &tail[gt + 1..];
            continue;
        }
        out.push_str(&tail[..=gt]);
        rest = &tail[gt + 1..];
    }
    out.push_str(rest);
    out
}
