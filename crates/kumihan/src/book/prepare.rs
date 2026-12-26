//! 章ごとの CSS と `epub:type` を、章の本文から準備する。シートの読み方は呼ぶ側が渡す。

use crate::book::*;
use crate::html::*;
use std::collections::HashMap;

/// All `epub:type` values in a document, deduplicated in
/// document order (capped). A lightweight attribute scan; the
/// full parse keeps per-element types in `ElemRef`.
pub(crate) fn scan_epub_types(xhtml: &str) -> Vec<String> {
    let mut types: Vec<String> = Vec::new();
    let mut rest = xhtml;
    while let Some(pos) = rest.find("epub:type") {
        rest = &rest[pos + "epub:type".len()..];
        let trimmed = rest.trim_start();
        let Some(after_eq) = trimmed.strip_prefix('=') else {
            continue;
        };
        let after_eq = after_eq.trim_start();
        let Some(quote) = after_eq.chars().next().filter(|c| *c == '"' || *c == '\'') else {
            continue;
        };
        let Some(end) = after_eq[1..].find(quote) else {
            break;
        };
        for value in after_eq[1..1 + end].split_whitespace() {
            if types.len() >= 256 {
                return types;
            }
            if value.len() <= 128 && !types.iter().any(|t| t == value) {
                types.push(value.to_string());
            }
        }
        rest = &after_eq[1 + end..];
    }
    types
}

/// 本の中のシートを 1 つ引いた結果。
pub(crate) enum SheetRead {
    Found(String),
    /// その名前の物が本に無い。
    Missing,
    /// あるが読めない。`kind` は読めない訳、`size` は分かる範囲の大きさ（分からなければ 0）。
    Unreadable {
        kind: BookWarningKind,
        size: u64,
    },
}

/// [`chapter_css`] の結果。
pub(crate) struct PreparedCss {
    /// 章ごとのつないだ CSS。`None` の章は本全体の CSS で組む。
    pub(crate) chapter_css: Vec<Option<String>>,
    /// どれかの章の CSS が縦書きを指すか。
    pub(crate) vertical: bool,
}

/// 章の `<link>`・`<style>`・`@import` をたどり、章ごとの CSS をつなぐ。
///
/// `read` は本の中のパスのシートを引くだけで、同じパスには 1 度しか呼ばない。読んだシートは
/// `css_files` に足す（`@font-face` の解決で使う）。`css_files` にもうあるシートは引かない。
/// 合計の上限と、読めなかったシートの知らせはここで扱う。
pub(crate) fn chapter_css(
    chapters: &[ChapterPart],
    css_files: &mut Vec<(String, String)>,
    warnings: &mut Warnings,
    read: &mut dyn FnMut(&str) -> SheetRead,
) -> Result<PreparedCss> {
    let mut chapter_css: Vec<Option<String>> = Vec::with_capacity(chapters.len());
    let mut vertical = false;
    // 引いたシート。取れなかった物は、知らせの種類を覚える。
    let mut raw_cache: HashMap<String, std::result::Result<String, BookWarningKind>> = css_files
        .iter()
        .map(|(href, css)| (href.clone(), Ok(css.clone())))
        .collect();
    // 章が読む CSS の合計（異なるファイルごとに 1 回数える）と、章ごとにつないだ
    // CSS の合計。どちらも上限を超えたら、それ以降の章は本全体の CSS だけで組む。
    let mut linked_css_bytes = 0usize;
    let mut chapter_css_bytes = 0usize;
    // 同じ参照の並びを持つ章は、つないだ CSS も同じになる。全部の章が同じ大きな CSS を
    // `<link>` する本で、章ごとに読み直し・つなぎ直し・空白の除去を繰り返さないよう、
    // 1 度つないだ結果を覚えておく。
    let mut joined_cache: HashMap<(Option<String>, Vec<StyleRef>), JoinedChapterCss> =
        HashMap::new();
    for (chapter_index, chapter) in chapters.iter().enumerate() {
        crate::cancel::check()?;
        // 1 つ多く読んで、上限で切ったかを知る。
        let mut refs = style_refs(&chapter.xhtml, MAX_CHAPTER_STYLE_REFS + 1);
        let too_many = BookWarningKind::LimitReached(crate::Limit::StyleSheets);
        if refs.len() > MAX_CHAPTER_STYLE_REFS {
            refs.truncate(MAX_CHAPTER_STYLE_REFS);
            warnings.push(too_many, Some(&chapter.href));
        }
        let past_budget = BookWarningKind::LimitReached(crate::Limit::CssBytes);
        if refs.is_empty() || chapter_css_bytes >= MAX_TOTAL_CHAPTER_CSS_BYTES {
            if !refs.is_empty() {
                warnings.push(past_budget, Some(&chapter.href));
            }
            chapter_css.push(None);
            continue;
        }
        // 相対の指し先は章のあるフォルダから解く。`<style>` の中の `@import` は、
        // 読み込みの循環を見分けるために章のファイル名そのものも使う。
        let scope = if refs.iter().any(|r| matches!(r, StyleRef::Inline { .. })) {
            Some(chapter.href.clone())
        } else {
            chapter
                .href
                .rfind('/')
                .map(|pos| chapter.href[..pos].to_string())
        };
        let cache_key = (scope, refs);
        if let Some(known) = joined_cache.get(&cache_key) {
            vertical |= known.vertical;
            if known.too_deep {
                warnings.push(too_many, Some(&chapter.href));
            }
            match known.source {
                Some(source)
                    if chapter_css_bytes.saturating_add(known.len)
                        <= MAX_TOTAL_CHAPTER_CSS_BYTES =>
                {
                    chapter_css_bytes += known.len;
                    let copy = chapter_css[source].clone();
                    chapter_css.push(copy);
                }
                _ => {
                    warnings.push(past_budget, Some(&chapter.href));
                    chapter_css.push(None);
                }
            }
            continue;
        }
        let refs = &cache_key.1;
        let mut joined = String::new();
        let mut too_deep = false;
        for style_ref in refs {
            let (css_text, base_href, media) = match style_ref {
                StyleRef::Inline { css, media } => {
                    (css.clone(), chapter.href.clone(), media.clone())
                }
                StyleRef::Link { href, media } => {
                    if is_external_sheet(href) {
                        continue;
                    }
                    let media = media.clone();
                    let full = resolve(&chapter.href, href);
                    let text = load_sheet(
                        read,
                        &mut raw_cache,
                        css_files,
                        &mut linked_css_bytes,
                        &full,
                    );
                    match text {
                        Some(css) => (css, full, media),
                        None => continue,
                    }
                }
            };
            let mut load = |href: &str| -> Option<String> {
                load_sheet(read, &mut raw_cache, css_files, &mut linked_css_bytes, href)
            };
            let mut visited = vec![base_href.clone()];
            let expanded = expand_css_imports(
                &css_text,
                &base_href,
                0,
                &mut visited,
                &mut load,
                &mut too_deep,
            );
            match media {
                Some(media) if !media.trim().is_empty() => {
                    joined.push_str(&format!("@media {} {{\n{}\n}}\n", media.trim(), expanded));
                }
                _ => {
                    joined.push_str(&expanded);
                    joined.push('\n');
                }
            }
            if joined.len() > MAX_TOTAL_CSS_BYTES {
                warnings.push(past_budget, Some(&chapter.href));
                truncate_to_char_boundary(&mut joined, MAX_TOTAL_CSS_BYTES);
                break;
            }
        }
        if too_deep {
            warnings.push(too_many, Some(&chapter.href));
        }
        let vertical_here = crate::direction::declares_vertical(&joined);
        vertical |= vertical_here;
        let len = joined.len();
        // 章ごとの写しは章の数だけ持つので、合計が上限を超える章は持たない。
        if chapter_css_bytes.saturating_add(len) > MAX_TOTAL_CHAPTER_CSS_BYTES {
            warnings.push(past_budget, Some(&chapter.href));
            chapter_css.push(None);
            joined_cache.insert(
                cache_key,
                JoinedChapterCss {
                    len,
                    vertical: vertical_here,
                    too_deep,
                    source: None,
                },
            );
            continue;
        }
        chapter_css_bytes += len;
        chapter_css.push(Some(joined));
        joined_cache.insert(
            cache_key,
            JoinedChapterCss {
                len,
                vertical: vertical_here,
                too_deep,
                source: Some(chapter_index),
            },
        );
    }

    // リンクか `@import` が指していて、取れなかったシート。
    let mut skipped: Vec<(String, BookWarningKind)> = raw_cache
        .into_iter()
        .filter_map(|(href, sheet)| Some((href, sheet.err()?)))
        .collect();
    skipped.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    for (href, kind) in &skipped {
        warnings.push(*kind, Some(href));
    }
    Ok(PreparedCss {
        chapter_css,
        vertical,
    })
}

/// 章が読む CSS を、同じファイルは 1 度だけ読んで返す。読んだ量の合計が
/// `MAX_TOTAL_CHAPTER_CSS_BYTES` を超えるファイルは、無いものとして扱う。
fn load_sheet(
    read: &mut dyn FnMut(&str) -> SheetRead,
    raw_cache: &mut HashMap<String, std::result::Result<String, BookWarningKind>>,
    css_files: &mut Vec<(String, String)>,
    linked_bytes: &mut usize,
    href: &str,
) -> Option<String> {
    if let Some(cached) = raw_cache.get(href) {
        return cached.clone().ok();
    }
    let past_budget = BookWarningKind::LimitReached(crate::Limit::CssBytes);
    let over = |bytes: u64| {
        (*linked_bytes as u64).saturating_add(bytes) > MAX_TOTAL_CHAPTER_CSS_BYTES as u64
    };
    let loaded = match read(href) {
        SheetRead::Found(css) if over(css.len() as u64) => Err(past_budget),
        SheetRead::Found(css) => Ok(css),
        SheetRead::Unreadable {
            kind: BookWarningKind::ResourceUnreadable,
            size,
        } if over(size) => Err(past_budget),
        SheetRead::Unreadable {
            kind: kind @ BookWarningKind::LimitReached(_),
            ..
        } => Err(kind),
        SheetRead::Missing | SheetRead::Unreadable { .. } => {
            Err(BookWarningKind::StyleSheetSkipped)
        }
    };
    if let Ok(css) = &loaded {
        *linked_bytes += css.len();
        if !css_files.iter().any(|(h, _)| h == href) {
            css_files.push((href.to_string(), css.clone()));
        }
    }
    raw_cache.insert(href.to_string(), loaded.clone());
    loaded.ok()
}

/// 1 つの章から読むスタイルの指定の数の上限。
const MAX_CHAPTER_STYLE_REFS: usize = 64;

/// 章の参照の並びをつないだ結果のうち、同じ並びの章が使い回す分。
struct JoinedChapterCss {
    /// つないだ CSS のバイト数。
    len: usize,
    /// `writing-mode: vertical` を含むか。
    vertical: bool,
    /// `@import` を深さの上限で切ったか。
    too_deep: bool,
    /// つないだ CSS を持つ章の番号。上限で持てなかったときは `None`。
    source: Option<usize>,
}

/// Whether a style sheet is named by a URL that leads out of the book. Such a
/// sheet is never fetched, and is not something the book left out.
fn is_external_sheet(href: &str) -> bool {
    href.contains("://") || href.starts_with("//") || href.starts_with("data:")
}

/// Expand internal `@import` statements in a stylesheet.
/// External imports are dropped (no network); cycles and
/// depth are capped; a media query on the import wraps the
/// expanded sheet in `@media`. `load` fetches a sheet by
/// archive path.
pub(super) fn expand_css_imports(
    css: &str,
    base_href: &str,
    depth: usize,
    visited: &mut Vec<String>,
    load: &mut dyn FnMut(&str) -> Option<String>,
    too_deep: &mut bool,
) -> String {
    if !css.contains("@import") {
        return css.to_string();
    }
    if depth > 8 {
        *too_deep = true;
        return css.to_string();
    }
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(pos) = rest.find("@import") {
        out.push_str(&rest[..pos]);
        let stmt = &rest[pos..];
        let Some(semi) = stmt.find(';') else {
            out.push_str(stmt);
            return out;
        };
        let statement = &stmt[..semi];
        rest = &stmt[semi + 1..];
        // Target: url(...) or a quoted string.
        let target = extract_css_url(statement).or_else(|| {
            let q = statement.find(['"', '\''])?;
            let quote = statement.as_bytes()[q] as char;
            let tail = &statement[q + 1..];
            let end = tail.find(quote)?;
            Some(tail[..end].to_string())
        });
        let Some(target) = target else { continue };
        if is_external_sheet(&target) {
            continue;
        }
        let href = resolve(base_href, &target);
        if visited.contains(&href) {
            continue;
        }
        let Some(sheet) = load(&href) else { continue };
        visited.push(href.clone());
        let expanded = expand_css_imports(&sheet, &href, depth + 1, visited, load, too_deep);
        visited.pop();
        // Trailing conditions: drop `layer [name]` and
        // `supports(...)`; what remains is a media query.
        let after = statement
            .split_once(')')
            .map(|(_, a)| a)
            .unwrap_or("")
            .trim();
        let mut media = after.to_string();
        if let Some(stripped) = media.strip_prefix("layer") {
            media = stripped
                .trim()
                .split_once(char::is_whitespace)
                .map(|(_, m)| m.trim().to_string())
                .unwrap_or_default();
        }
        if media.is_empty() {
            out.push_str(&expanded);
        } else {
            out.push_str(&format!("@media {media} {{\n{expanded}\n}}"));
        }
        out.push('\n');
        if out.len() > MAX_TOTAL_CSS_BYTES {
            break;
        }
    }
    out.push_str(rest);
    out
}

fn extract_css_url(statement: &str) -> Option<String> {
    let start = statement.find("url(")? + 4;
    let rest = &statement[start..];
    let end = rest.find(')')?;
    let url = rest[..end].trim().trim_matches(['"', '\'']);
    if url.is_empty() {
        None
    } else {
        Some(url.to_string())
    }
}
