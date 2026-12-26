//! 画像の候補の選び方と、式・SVG の扱い。

use super::*;
use std::borrow::Cow;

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

/// これより長い `alttext`（字の数）の式と、大きすぎる式は、組まずに本文の字で置く。
pub(crate) const MAX_TYPESET_ALTTEXT: usize = 4096;

/// `display="block"` の式で、組まずに本文の字で置くもの（長すぎる `alttext` の式と大きすぎる式）の、
/// 本文に残す印。行の置き方と `math` 要素の指定は、組む式と同じに扱う。
/// `markup` を読む所を足すときは、この印を先に見る。
pub(crate) const REPLACED_BLOCK_MATH: &str = "<math display=\"block\"/>";

/// 組まずに本文の字で置く式か。
pub(crate) fn is_replaced_math(markup: &str) -> bool {
    markup == REPLACED_BLOCK_MATH
}

/// Flatten MathML to a text approximation so formulae are not
/// dropped: `alttext` wins when present; otherwise text nodes in
/// document order with `/` for fractions, `^`/`_` for super/
/// subscripts and `√` for roots. This is deliberately not a
/// math typesetter (see README).
pub(crate) fn math_is_block(markup: &str) -> bool {
    let end = TagEnds::default()
        .end(markup, 0)
        .map_or(markup.len(), |end| end - 1);
    tag_attr(&markup[..end], "display").is_some_and(|v| v == "block")
}

/// `math` の開きタグの、空でない `alttext`。
pub(crate) fn math_alttext(markup: &str) -> Option<Cow<'_, str>> {
    let root_end = TagEnds::default()
        .end(markup, 0)
        .map_or(markup.len(), |end| end - 1);
    tag_attr(&markup[..root_end], "alttext").filter(|alt| !alt.trim().is_empty())
}

pub(crate) fn mathml_to_text(markup: &str) -> String {
    mathml_to_text_traced(markup).0
}

/// 本文の形の字が、式のどの要素のどの部分から来たか。
#[derive(Debug)]
pub(crate) struct MathTrace {
    /// 要素の開きタグが、式の何番目のタグか（`math` が 0）。
    pub(crate) at: u32,
    pub(crate) part: MathPart,
    /// [`mathml_to_text`] の中のバイトの位置。
    pub(crate) from: usize,
    pub(crate) to: usize,
}

/// 要素が本文に出す字の部分。`/` のように、要素の間に足す字はどれでもない。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum MathPart {
    /// 要素の中の字（`mglyph` の `alt` を含む）。
    Content,
    /// 開きの括弧や引用符。
    Open,
    /// 閉じの括弧や引用符。
    Close,
}

/// [`mathml_to_text`] と、その字の出どころ。`alttext` の式は出どころを持たない。
pub(crate) fn mathml_to_text_traced(markup: &str) -> (String, Vec<MathTrace>) {
    if let Some(alt) = math_alttext(markup) {
        return (alt.into_owned(), Vec::new());
    }
    let mut out = String::new();
    let mut trace = Vec::new();
    let mut tags = 0u32;
    // (tag, element children seen, 閉じるときに出す字, 開きタグの番号)
    let mut stack: Vec<(Cow<'_, str>, usize, String, u32)> = Vec::new();
    // Inside mphantom / annotation / annotation-xml the content
    // is not rendered (phantom reserves space only; annotations
    // duplicate the presentation), so it must not enter the
    // plain text either.
    let mut hidden_depth = 0usize;
    // CDATA の区画で区切れた字。
    let mut pending = String::new();
    let mut lexer = Lexer::new(markup);
    // 開いている `maction`。出す字は、選ばれた子の分だけ。
    let mut actions: Vec<Action> = Vec::new();
    while let Some(lexeme) = lexer.next_lexeme() {
        if hidden_depth == 0 {
            pending.push_str(&decode_entities(lexeme.text));
        }
        if let Some(literal) = lexer.literal(&lexeme) {
            if hidden_depth == 0 {
                pending.push_str(literal);
            }
            continue;
        }
        push_traced(
            &mut out,
            &mut trace,
            pending.trim(),
            stack.last().map_or(0, |e| e.3),
            MathPart::Content,
        );
        pending.clear();
        let Some(tag) = lexer.body(&lexeme) else {
            break;
        };
        let number = tags;
        tags = tags.saturating_add(1);
        let closing = tag.starts_with('/');
        let self_closing = tag.ends_with('/');
        let name = tag_local_name(tag);
        // `maction` の子の始まり（隠す要素も数える）。
        if !closing {
            if let Some(action) = actions.last_mut() {
                if action.depth == stack.len() {
                    action.children.push(out.len());
                }
            }
        }
        if closing {
            if matches!(&*name, "mphantom" | "annotation" | "annotation-xml") && hidden_depth > 0 {
                hidden_depth -= 1;
            }
            let close_text = stack
                .iter()
                .rposition(|(t, ..)| *t == name)
                .map(|pos| (stack[pos].2.clone(), stack[pos].3));
            if let Some(pos) = stack.iter().rposition(|(t, ..)| *t == name) {
                stack.truncate(pos);
                while actions.last().is_some_and(|a| a.depth > pos) {
                    if let Some(action) = actions.pop() {
                        action.keep_selected(&mut out, &mut trace);
                    }
                }
            }
            if hidden_depth == 0 {
                let at = close_text.as_ref().map_or(number, |c| c.1);
                let close_text = close_text.as_ref().map(|c| c.0.as_str());
                let close = match &*name {
                    "msqrt" | "mroot" => ")",
                    "mfenced" => close_text.unwrap_or(")"),
                    "ms" => close_text.unwrap_or(""),
                    "mtable" => "]",
                    "mtr" | "mlabeledtr" => ";",
                    _ => "",
                };
                push_traced(&mut out, &mut trace, close, at, MathPart::Close);
            }
            continue;
        }
        if matches!(&*name, "mphantom" | "annotation" | "annotation-xml") && !self_closing {
            hidden_depth += 1;
        }
        if hidden_depth > 0 {
            if !self_closing && stack.len() < MAX_ELEMENT_DEPTH {
                stack.push((name, 0, String::new(), number));
            }
            continue;
        }
        // Separators before the 2nd/3rd element child of the
        // script/fraction/table constructs, so the flattened
        // text keeps the structure searchable: a/b, x^2, x_i,
        // x_i^2, sum_(i=0)^(n), matrix cells a,b;c,d.
        if let Some((parent, count, ..)) = stack.last_mut() {
            if *count >= 1 {
                match (&**parent, *count) {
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
        match &*name {
            "msqrt" | "mroot" => push_traced(&mut out, &mut trace, "√(", number, MathPart::Open),
            "mfenced" => {
                let open =
                    tag_attr(tag, "open").map_or_else(|| "(".to_string(), |v| v.into_owned());
                close_text = tag_attr(tag, "close").map_or_else(
                    || match open.as_str() {
                        "[" => "]".to_string(),
                        "{" => "}".to_string(),
                        _ => ")".to_string(),
                    },
                    |v| v.into_owned(),
                );
                push_traced(&mut out, &mut trace, &open, number, MathPart::Open);
            }
            "mtable" => push_traced(&mut out, &mut trace, "[", number, MathPart::Open),
            "mspace" => out.push(' '),
            // 画像の字形は使わず、`alt` の字を出す。字を持つ要素の外では、組まないので出さない。
            "mglyph" if stack.last().is_some_and(|(t, ..)| is_math_token(t)) => {
                let alt = tag_attr(tag, "alt");
                let at = stack.last().map_or(number, |e| e.3);
                let alt = alt.as_deref().unwrap_or("");
                push_traced(&mut out, &mut trace, alt, at, MathPart::Content);
            }
            // `ms` の引用符は、指定があるときだけ出す。
            "ms" => {
                let quote = tag_attr(tag, "lquote");
                let quote = quote.as_deref().unwrap_or("");
                push_traced(&mut out, &mut trace, quote, number, MathPart::Open);
                close_text = tag_attr(tag, "rquote").map_or_else(String::new, |v| v.into_owned());
            }
            _ => {}
        }
        if matches!(&*name, "mfenced" | "ms") && self_closing {
            push_traced(&mut out, &mut trace, &close_text, number, MathPart::Close);
        }
        if !self_closing && stack.len() < MAX_ELEMENT_DEPTH {
            if name == "maction" {
                actions.push(Action {
                    depth: stack.len() + 1,
                    selection: tag_attr(tag, "selection").and_then(|v| v.trim().parse().ok()),
                    start: out.len(),
                    children: Vec::new(),
                });
            }
            stack.push((name, 0, close_text, number));
        }
        if out.len() > 64 * 1024 {
            break;
        }
    }
    while let Some(action) = actions.pop() {
        action.keep_selected(&mut out, &mut trace);
    }
    (out, trace)
}

/// `text` を足して、出どころを控える。
fn push_traced(out: &mut String, trace: &mut Vec<MathTrace>, text: &str, at: u32, part: MathPart) {
    if text.is_empty() {
        return;
    }
    let from = out.len();
    out.push_str(text);
    trace.push(MathTrace {
        at,
        part,
        from,
        to: out.len(),
    });
}

/// 字を持つ MathML の要素か。
pub(crate) fn is_math_token(name: &str) -> bool {
    matches!(name, "mi" | "mn" | "mo" | "mtext" | "ms" | "mchar")
}

/// 開いている `maction` の、出した字の中の位置。
struct Action {
    /// 子の要素を数える、要素の入れ子の深さ。
    depth: usize,
    selection: Option<usize>,
    /// `maction` の中の字の始まり。
    start: usize,
    /// 子の要素ごとの、字の始まり。
    children: Vec<usize>,
}

impl Action {
    /// 中の字を、選ばれた子（1 始まり。無いか範囲の外なら 1 つ目）の字だけにする。
    fn keep_selected(self, out: &mut String, trace: &mut Vec<MathTrace>) {
        let index = self
            .selection
            .filter(|&n| n >= 1 && n <= self.children.len())
            .unwrap_or(1)
            - 1;
        let from = self.children.get(index).copied().unwrap_or(out.len());
        let to = self.children.get(index + 1).copied().unwrap_or(out.len());
        let kept = out[from..to].to_string();
        // 出どころは前から順に並ぶので、`maction` より後ろの分だけを直す。
        let first = trace.partition_point(|t| t.from < self.start);
        let inner: Vec<MathTrace> = trace.drain(first..).collect();
        trace.extend(
            inner
                .into_iter()
                .filter(|t| t.from >= from && t.to <= to)
                .map(|t| MathTrace {
                    from: t.from - from + self.start,
                    to: t.to - from + self.start,
                    ..t
                }),
        );
        out.truncate(self.start);
        out.push_str(&kept);
    }
}
