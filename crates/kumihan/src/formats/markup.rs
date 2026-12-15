//! Lightweight markup: reStructuredText, Org, AsciiDoc and TeX.

use super::common::*;
use super::*;

/// Which lightweight markup dialect [`parse_markup_book`]
/// should read. Only the common heading/paragraph/list/emphasis
/// core is converted; macros and includes are never executed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MarkupKind {
    /// reStructuredText.
    RestructuredText,
    /// Org mode.
    Org,
    /// AsciiDoc.
    AsciiDoc,
    /// TeX / LaTeX.
    Tex,
}

/// Open a file of the given markup dialect as a book.
pub fn open_markup(path: &Path, kind: MarkupKind) -> Result<Book> {
    crate::book::guard(|| open_markup_unguarded(path, kind))
}

pub(crate) fn open_markup_unguarded(path: &Path, kind: MarkupKind) -> Result<Book> {
    let bytes = read_capped(path)?;
    let text = decode_text_bytes(&bytes);
    Ok(parse_markup_book(&text, &title_hint(path), kind))
}

/// Convert markup text of the given dialect into a [`Book`]. `title_hint` names the book when the text has none.
pub fn parse_markup_book(text: &str, title_hint: &str, kind: MarkupKind) -> Book {
    crate::book::guarded_default(|| {
        let lines: Vec<&str> = text.lines().collect();
        let mut title = title_hint.to_string();
        let mut creators: Vec<String> = Vec::new();
        let mut body = String::new();
        let mut para: Vec<String> = Vec::new();
        let mut list_open = false;
        let mut in_literal = false;
        let flush_para = |body: &mut String, para: &mut Vec<String>| {
            if !para.is_empty() {
                body.push_str(&format!("<p>{}</p>", markup_inline(&para.join(" "), kind)));
                para.clear();
            }
        };
        let close_list = |body: &mut String, open: &mut bool| {
            if *open {
                body.push_str("</ul>");
                *open = false;
            }
        };
        let mut i = 0usize;
        while i < lines.len() {
            let raw = lines[i];
            let line = raw.trim_end();
            let trimmed = line.trim();
            i += 1;
            // Metadata headers.
            match kind {
                MarkupKind::Org if trimmed.to_ascii_lowercase().starts_with("#+title:") => {
                    title = trimmed[8..].trim().to_string();
                    continue;
                }
                MarkupKind::Org if trimmed.to_ascii_lowercase().starts_with("#+author:") => {
                    creators.push(trimmed[9..].trim().to_string());
                    continue;
                }
                MarkupKind::Tex if trimmed.starts_with("\\title{") => {
                    if let Some(inner) = tex_arg(trimmed, "title") {
                        title = inner;
                    }
                    continue;
                }
                MarkupKind::Tex if trimmed.starts_with("\\author{") => {
                    if let Some(inner) = tex_arg(trimmed, "author") {
                        creators.push(inner);
                    }
                    continue;
                }
                _ => {}
            }
            if in_literal {
                if (kind == MarkupKind::Org && trimmed.to_ascii_lowercase().starts_with("#+end_"))
                    || (kind == MarkupKind::AsciiDoc && trimmed == "....")
                    || (kind == MarkupKind::Tex && trimmed.starts_with("\\end{verbatim}"))
                {
                    body.push_str("</pre>");
                    in_literal = false;
                } else {
                    body.push_str(&escape_html(raw));
                    body.push('\n');
                }
                continue;
            }
            if (kind == MarkupKind::Org
                && (trimmed.to_ascii_lowercase().starts_with("#+begin_src")
                    || trimmed.to_ascii_lowercase().starts_with("#+begin_example")))
                || (kind == MarkupKind::AsciiDoc && trimmed == "....")
                || (kind == MarkupKind::Tex && trimmed.starts_with("\\begin{verbatim}"))
            {
                flush_para(&mut body, &mut para);
                close_list(&mut body, &mut list_open);
                body.push_str("<pre>");
                in_literal = true;
                continue;
            }
            // Comments / directives that carry no body text.
            let is_comment = match kind {
                MarkupKind::Org => trimmed.starts_with("#+") || trimmed.starts_with("# "),
                MarkupKind::AsciiDoc => trimmed.starts_with("//"),
                MarkupKind::Tex => {
                    trimmed.starts_with('%')
                        || trimmed.starts_with("\\documentclass")
                        || trimmed.starts_with("\\usepackage")
                        || trimmed.starts_with("\\begin{document}")
                        || trimmed.starts_with("\\end{document}")
                        || trimmed.starts_with("\\maketitle")
                        || trimmed.starts_with("\\tableofcontents")
                }
                MarkupKind::RestructuredText => {
                    trimmed.starts_with(".. ") && !trimmed.starts_with(".. _")
                }
            };
            if is_comment {
                continue;
            }
            // Headings.
            let heading: Option<(usize, String)> = match kind {
                MarkupKind::Org => {
                    let stars = line.chars().take_while(|c| *c == '*').count();
                    if stars >= 1 && line[stars..].starts_with(' ') && stars <= 6 {
                        Some((stars, line[stars..].trim().to_string()))
                    } else {
                        None
                    }
                }
                MarkupKind::AsciiDoc => {
                    let eqs = line.chars().take_while(|c| *c == '=').count();
                    if eqs >= 1 && line[eqs..].starts_with(' ') && eqs <= 6 {
                        Some((eqs, line[eqs..].trim().to_string()))
                    } else {
                        None
                    }
                }
                MarkupKind::Tex => ["chapter", "section", "subsection", "subsubsection"]
                    .iter()
                    .enumerate()
                    .find_map(|(level, name)| {
                        tex_arg(trimmed, name).map(|inner| (level + 1, inner))
                    }),
                MarkupKind::RestructuredText => {
                    // Underline (and optional overline) of one
                    // repeated punctuation character.
                    let next = lines.get(i).map(|l| l.trim()).unwrap_or("");
                    let level = rst_underline_level(next, trimmed.chars().count());
                    if let Some(level) = level.filter(|_| !trimmed.is_empty()) {
                        i += 1; // consume the underline
                        Some((level, trimmed.to_string()))
                    } else if rst_underline_level(trimmed, 1).is_some()
                        && lines
                            .get(i + 1)
                            .is_some_and(|l| rst_underline_level(l.trim(), 1).is_some())
                    {
                        // Overline + title + underline.
                        let label = lines[i].trim().to_string();
                        let level =
                            rst_underline_level(trimmed, label.chars().count()).unwrap_or(1);
                        i += 2;
                        Some((level, label))
                    } else {
                        None
                    }
                }
            };
            if let Some((level, label)) = heading {
                flush_para(&mut body, &mut para);
                close_list(&mut body, &mut list_open);
                let level = level.clamp(1, 6);
                if level == 1 && body.is_empty() && title == title_hint {
                    title = strip_tags(&markup_inline(&label, kind));
                }
                body.push_str(&format!(
                    "<h{level}>{}</h{level}>",
                    markup_inline(&label, kind)
                ));
                continue;
            }
            if trimmed.is_empty() {
                flush_para(&mut body, &mut para);
                close_list(&mut body, &mut list_open);
                continue;
            }
            // List items.
            let item = match kind {
                MarkupKind::Tex => trimmed.strip_prefix("\\item").map(|s| s.trim()),
                _ => ["- ", "* ", "+ "]
                    .iter()
                    .find_map(|marker| trimmed.strip_prefix(marker)),
            };
            if let Some(item) = item {
                flush_para(&mut body, &mut para);
                if !list_open {
                    body.push_str("<ul>");
                    list_open = true;
                }
                body.push_str(&format!("<li>{}</li>", markup_inline(item, kind)));
                continue;
            }
            close_list(&mut body, &mut list_open);
            para.push(trimmed.to_string());
        }
        flush_para(&mut body, &mut para);
        close_list(&mut body, &mut list_open);
        if in_literal {
            body.push_str("</pre>");
        }
        if body.is_empty() {
            body.push_str("<p></p>");
        }
        let mut book = Book {
            title: title.clone(),
            chapters: vec![chapter("index.html", wrap_xhtml(&title, &body), 0)],
            metadata: Metadata {
                titles: vec![title],
                creators,
                ..Metadata::default()
            },
            ..Book::default()
        };
        book.toc = heading_toc(&book, "index.html");
        book
    })
}

pub(crate) fn rst_underline_level(line: &str, min_len: usize) -> Option<usize> {
    let mut chars = line.chars();
    let first = chars.next()?;
    if !"=-~^\"'#_*+".contains(first) || line.chars().count() < min_len.max(2) {
        return None;
    }
    if !line.chars().all(|c| c == first) {
        return None;
    }
    Some(match first {
        '=' => 1,
        '-' => 2,
        '~' => 3,
        '^' => 4,
        _ => 5,
    })
}

/// 各 `{` に対応する `}` の位置（バイト）。対応の取れない `{` は含まない。
pub(crate) fn brace_matches(text: &str) -> std::collections::HashMap<usize, usize> {
    let mut stack: Vec<usize> = Vec::new();
    let mut matches = std::collections::HashMap::new();
    for (i, b) in text.bytes().enumerate() {
        match b {
            b'{' => stack.push(i),
            b'}' => {
                if let Some(open) = stack.pop() {
                    matches.insert(open, i);
                }
            }
            _ => {}
        }
    }
    matches
}

/// `\command{…}` / `\command*{…}` の `{` の位置（`line` の先頭からのバイト数）。
pub(crate) fn tex_arg_open(line: &str, command: &str) -> Option<usize> {
    let rest = line.strip_prefix('\\')?.strip_prefix(command)?;
    let rest = rest.strip_prefix('*').unwrap_or(rest);
    rest.strip_prefix('{')?;
    Some(line.len() - rest.len())
}

pub(crate) fn tex_arg(line: &str, command: &str) -> Option<String> {
    let rest = line.strip_prefix(&format!("\\{command}"))?;
    let rest = rest.strip_prefix('*').unwrap_or(rest);
    let inner = rest.strip_prefix('{')?;
    let end = inner.rfind('}')?;
    Some(inner[..end].trim().to_string())
}

/// 入れ子の `\textbf{…}` などを読む深さの上限。超えた分は、文字としてそのまま出す。
pub(crate) const MAX_MARKUP_DEPTH: usize = 16;
/// 行内記法の変換（再帰を含む 1 回分）の作業量の上限。`steps` は読んだ位置の数で、入力の長さに
/// 「入力の長さの半分 + 32 Ki」を足した量（最大でも 4 Mi）。`bytes` は出す文字列の量で、
/// 入力の長さの 2 倍 + 32 Ki。普通の段落が数回の命令を含むときの読み直しや、記法の印は
/// これより十分に小さい。超えたら、深い所は残りを捨て、いちばん外側は残りを文字として出す。
pub(crate) const MAX_MARKUP_STEPS: usize = 4 * 1024 * 1024;

pub(crate) struct MarkupBudget {
    steps: usize,
    bytes: usize,
}

impl MarkupBudget {
    fn spent(&self) -> bool {
        self.steps == 0 || self.bytes == 0
    }

    /// `n` バイトを出す分を数える。足りなければ使い切って `false`。
    fn charge(&mut self, n: usize) -> bool {
        if n > self.bytes {
            self.bytes = 0;
            false
        } else {
            self.bytes -= n;
            true
        }
    }
}

/// Inline markup for the lightweight dialects: `**bold**`,
/// `*italic*` / `/italic/` (Org), ``code``, and TeX
/// `\textbf{}` / `\emph{}` / `\texttt{}`. Everything else is
/// escaped; no macro expansion beyond these.
pub(crate) fn markup_inline(text: &str, kind: MarkupKind) -> String {
    let mut budget = MarkupBudget {
        steps: text
            .len()
            .saturating_add(text.len() / 2)
            .saturating_add(32 * 1024)
            .min(MAX_MARKUP_STEPS),
        bytes: text.len().saturating_mul(2).saturating_add(32 * 1024),
    };
    markup_inline_bounded(text, kind, 0, &mut budget)
}

pub(crate) fn markup_inline_bounded(
    text: &str,
    kind: MarkupKind,
    depth: usize,
    budget: &mut MarkupBudget,
) -> String {
    if depth > MAX_MARKUP_DEPTH {
        // 深すぎる入れ子は読まずに文字として出す。出す量も、作業量として数える。
        budget.steps = budget.steps.saturating_sub(text.len());
        return if budget.charge(text.len()) {
            escape_html(text)
        } else {
            String::new()
        };
    }
    let mut out = String::new();
    // 残りの文字列は、毎回コピーせず、位置（バイト）で持つ。
    let mut pos = 0usize;
    // `{` と `}` の対応は、1 回だけ調べる。
    let matches = if kind == MarkupKind::Tex {
        brace_matches(text)
    } else {
        Default::default()
    };
    while pos < text.len() {
        if budget.spent() {
            // 作業量の上限に達したら、いちばん外側だけが、残りを文字として出す。
            if depth == 0 {
                out.push_str(&escape_html(&text[pos..]));
            }
            break;
        }
        budget.steps -= 1;
        let rest = &text[pos..];
        let first = rest.chars().next().unwrap_or(' ');
        let mut handled = false;
        if kind == MarkupKind::Tex && first == '\\' {
            for (command, tag) in [
                ("textbf", "strong"),
                ("emph", "em"),
                ("textit", "em"),
                ("texttt", "code"),
                ("underline", "u"),
            ] {
                // 引数は、対応する `}` までを 1 つとして読む（以前は、最後の `}` までを内側とし、
                // 読み進める量は最初の `}` で決めていたので、1 行に命令が 2 つ以上あると、
                // 同じ文字列を何度も出した）。
                let Some(open) = tex_arg_open(rest, command) else {
                    continue;
                };
                let Some(&close) = matches.get(&(pos + open)) else {
                    continue;
                };
                let inner = text[pos + open + 1..close].trim();
                budget.charge(2 * tag.len() + 5);
                let inner = markup_inline_bounded(inner, kind, depth + 1, budget);
                out.push_str(&format!("<{tag}>{inner}</{tag}>"));
                pos = close + 1;
                handled = true;
                break;
            }
            if handled {
                continue;
            }
            // Unknown command: drop the command name, keep a
            // braced argument as plain text.
            let name_len = rest[1..]
                .bytes()
                .take_while(|c| c.is_ascii_alphabetic())
                .count();
            if name_len > 0 {
                let open = pos + 1 + name_len;
                if let Some(&close) = matches.get(&open) {
                    out.push_str(&markup_inline_bounded(
                        &text[open + 1..close],
                        kind,
                        depth + 1,
                        budget,
                    ));
                    pos = close + 1;
                    continue;
                }
                pos += 1 + name_len;
                continue;
            }
        }
        for (marker, tag) in [("**", "strong"), ("``", "code"), ("*", "em")] {
            let found = rest
                .strip_prefix(marker)
                .and_then(|tail| tail.find(marker).filter(|end| *end > 0));
            if let Some(end) = found {
                let inner = &rest[marker.len()..marker.len() + end];
                if !inner.contains('\n') {
                    budget.charge(inner.len() + 2 * tag.len() + 5);
                    out.push_str(&format!("<{tag}>{}</{tag}>", escape_html(inner)));
                    pos += marker.len() + inner.len() + marker.len();
                    handled = true;
                    break;
                }
            }
        }
        if handled {
            continue;
        }
        budget.charge(first.len_utf8());
        out.push_str(&escape_html(&first.to_string()));
        pos += first.len_utf8();
    }
    out
}
